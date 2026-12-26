'use strict';
// Banana Apple player helper (castLabs ECS). Hidden window, MusicKit JS, controlled over stdio NDJSON.
//   stdin   host -> helper commands, one JSON line each
//   stdout  helper -> host events, one JSON line each (nothing else is ever written to stdout)
//   stderr  short diagnostics: codes and host names only, never tokens, headers, URLs with query or storage
const path = require('node:path');
const fs = require('node:fs');
const { app, BrowserWindow, components, ipcMain, nativeImage, protocol, session } = require('electron');

const pkg = require('./package.json');
const policy = require('./lib/allowlist');
const guard = require('./lib/guard');
const switches = require('./lib/switches');
const proto = require('./lib/protocol');
const { LineSplitter } = require('./lib/ndjson');
const { RateLimiter } = require('./lib/ratelimit');
const { waitForCdm } = require('./lib/cdm');
const { TokenKeeper } = require('./lib/webtoken');

const WEB_DIR = path.join(__dirname, 'web');
const POPUP_MAX_MS = 10 * 60 * 1000;
const MAX_BLOCKED_REPORTS = 50;

// Data dir: --data-dir=<abs path> or BANANA_APPLE_DATA_DIR, default %LOCALAPPDATA%\Banana\apple-player.
function argValue(name) {
  const prefix = `--${name}=`;
  const hit = process.argv.find((a) => a.startsWith(prefix));
  return hit ? hit.slice(prefix.length) : undefined;
}
function resolveDataDir() {
  const given = argValue('data-dir') || process.env.BANANA_APPLE_DATA_DIR;
  const dir = given || path.join(process.env.LOCALAPPDATA || '', 'Banana', 'apple-player');
  return path.isAbsolute(dir) ? dir : null;
}
const dataDir = resolveDataDir();
if (!dataDir) {
  process.stderr.write('apple-player: data dir must be an absolute path\n');
  process.exit(4);
}
fs.mkdirSync(dataDir, { recursive: true });
app.setPath('userData', dataDir);

const MUTED = process.env.BANANA_APPLE_MUTE === '1'; // tests and live checks only
const KEEP_ALIVE = process.argv.includes('--no-exit-on-stdin-close');

// No crash uploads: the crash reporter is never started, and breakpad is switched off as well.
app.commandLine.appendSwitch('disable-breakpad');
// No Windows media session or hardware media keys: Banana's own pipeline owns them. Set before the app is ready.
app.commandLine.appendSwitch('disable-features', switches.DISABLE_FEATURES);
// The player's window is never shown and Apple's sign-in page draws without a graphics card too. So the graphics process
// stays small and doesn't load the driver. Also before the app is ready.
app.disableHardwareAcceleration();

protocol.registerSchemesAsPrivileged([
  { scheme: policy.SCHEME, privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true, stream: true } },
]);

const slog = (...parts) => process.stderr.write(`apple-player: ${parts.join(' ')}\n`);

// ---------- host channel ----------
function writeLine(line) {
  process.stdout.write(line + '\n');
}
function emit(op, payload, replyTo) {
  const r = proto.encodeEvent(op, payload, replyTo);
  if (r.ok) {
    if (r.withheld) slog('left out', String(r.withheld), 'item(s) that looked like a credential');
    return writeLine(r.line);
  }
  slog('dropped event', op, r.code);
  const keepCode = r.code === 'response-too-large' || r.code === 'response-filtered';
  const fallback = proto.encodeEvent('error', { code: keepCode ? r.code : 'bad-event', message: `event ${op} dropped` }, replyTo);
  if (fallback.ok) writeLine(fallback.line);
}
const emitError = (code, message, replyTo) => emit('error', { code, message }, replyTo);

// ---------- state ----------
const state = {
  cdm: { cdm: 'unavailable', reason: 'timeout' },
  cdmChecked: false,
  musickit: 'loading',
  musickitVersion: undefined,
  pageLoaded: false,
};
let ses = null;
let playerWin = null;
let popupWin = null;
let popupTimer = null;
let crashes = 0;
let tokens = null; // the TokenKeeper, once the app is ready
let configureSeq = 0;
let signingOut = false;
let signInWindows = 0; // allowed and not closed yet
let signOutId; // the newest signOut command
let clearing; // the sign out's storage clear, under way or done
const blockedSeen = new Set();

function emitReady() {
  if (!state.cdmChecked) return;
  const p = {
    cdm: state.cdm.cdm,
    helperVersion: pkg.version,
    electron: process.versions.electron,
    musickit: state.musickit,
  };
  if (state.cdm.reason) p.reason = state.cdm.reason;
  if (state.cdm.version) p.cdmVersion = state.cdm.version;
  if (state.musickitVersion) p.musickitVersion = state.musickitVersion;
  emit('ready', p);
  reportSignInWindow();
}

// The account can change while Apple's sign-in window is open, whoever opened it, and MusicKit does not always say so. The host
// hears of every window before anything in it can happen, and of its end. A window that was allowed but never made stays open
// here, which only keeps the host careful.
function reportSignInWindow() {
  emit('signInWindow', { state: signInWindows > 0 ? 'open' : 'closed' });
}

async function checkCdm() {
  const result = await waitForCdm({ components });
  state.cdm = result;
  state.cdmChecked = true;
  emitReady();
  if (result.late) {
    // The install finished after the timeout: report the recovery instead of staying unavailable.
    result.late.then((r) => {
      if (r.ok) return waitForCdm({ components, timeoutMs: 2000 }).then((again) => {
        state.cdm = again;
        emitReady();
      });
      return undefined;
    });
  }
}

// ---------- developer token ----------
// The token session: in memory, no window ever uses it, and only the requests of lib/webtoken.js pass.
function createTokenKeeper() {
  const s = session.fromPartition(policy.TOKEN_PARTITION);
  // Set only by a Banana build made with a backup token server.
  const given = argValue('token-server');
  const server = policy.tokenServer(given);
  if (given && !server) slog('token server address ignored');
  s.webRequest.onBeforeRequest((details, callback) => {
    callback({ cancel: !policy.decideTokenRequest({ url: details.url, fromPage: !!details.webContentsId, server }).allow });
  });
  guard.denyDownloads(s, () => slog('download cancelled'));
  return new TokenKeeper({ server, fetch: (url, options) => s.fetch(url, { ...options, credentials: 'omit', cache: 'no-store' }) });
}

// Configures the page with the web player's token, or else the token server's or the host's (lib/webtoken.js). The token
// passes through here inside the payload; it is not kept or logged by this file.
async function configurePlayer(cmd) {
  const seq = ++configureSeq;
  const win = playerWin;
  const prepared = await tokens.prepare(cmd.payload);
  // A newer configure, or a page that went away meanwhile: the host waits for the new page and configures that one.
  if (seq !== configureSeq || win !== playerWin || win.isDestroyed()) return;
  if (!prepared) {
    slog('no developer token: none from the web player and none stored');
    emitError('no-token', 'no developer token', cmd.id);
    return;
  }
  slog('developer token:', prepared.info.source);
  emit('token', prepared.info);
  win.webContents.send('banana:command', JSON.stringify({ id: cmd.id, op: cmd.op, payload: prepared.payload }));
}

// An Apple API answer of 401 or 403 to the player may mean that Apple dropped the token. The host is told only when Apple
// refuses the token by itself, and then renews it by restarting the helper at a quiet moment.
function watchTokenRefusals(s) {
  s.webRequest.onCompleted((details) => {
    if (details.statusCode !== 401 && details.statusCode !== 403) return;
    if (!isPlayerRequest(details) || !policy.isApiUrl(details.url)) return;
    tokens.onRefusal().then((refused) => {
      if (refused) emitError('token-rejected', 'Apple refused the developer token');
    });
  });
}

// MusicKit files the sign in under the issuer of the developer token, so a sign in made with the other token can be left over.
// A sign out clears cookies and local storage for every origin in the shared player and popup session.
function forgetOtherSignIns() {
  return ses.clearStorageData({ storages: ['cookies', 'localstorage'] });
}

// ---------- web player origin ----------
// One guard for both listeners: only requests of the hidden player window, never a frame navigation, and nothing when the
// web contents id is missing. The sign in popup is a different web contents, so its pages and fetches pass through unchanged.
function isPlayerRequest(details) {
  return !!playerWin && !playerWin.isDestroyed() && Number.isInteger(details.webContentsId)
    && details.webContentsId === playerWin.webContents.id;
}
function rewriteWebOrigin(details) {
  return policy.wantsWebOrigin(details.url, details.resourceType, isPlayerRequest(details));
}

// Replaces the named headers whatever their letter case, so there is never a second copy.
function withHeaders(headers, replacements) {
  const drop = new Set(Object.keys(replacements).map((k) => k.toLowerCase()));
  const out = {};
  for (const [name, value] of Object.entries(headers || {})) {
    if (!drop.has(name.toLowerCase())) out[name] = value;
  }
  return { ...out, ...replacements };
}

function installWebOrigin(s) {
  s.webRequest.onBeforeSendHeaders((details, callback) => {
    if (!rewriteWebOrigin(details)) return callback({ requestHeaders: details.requestHeaders });
    // The token server's token is an official one: the player's requests keep their real Origin and Referer.
    if (tokens && tokens.inUse && tokens.inUse.source === 'server') return callback({ requestHeaders: details.requestHeaders });
    return callback({
      requestHeaders: withHeaders(details.requestHeaders, { Origin: policy.WEB_PLAYER_ORIGIN, Referer: `${policy.WEB_PLAYER_ORIGIN}/` }),
    });
  });
  s.webRequest.onHeadersReceived((details, callback) => {
    if (!rewriteWebOrigin(details)) return callback({ responseHeaders: details.responseHeaders });
    return callback({
      responseHeaders: withHeaders(details.responseHeaders, {
        'access-control-allow-origin': [policy.PLAYER_ORIGIN],
        'access-control-allow-credentials': ['true'],
      }),
    });
  });
}

// ---------- session policy ----------
function installSessionPolicy(s) {
  installWebOrigin(s);
  watchTokenRefusals(s);
  s.webRequest.onBeforeRequest((details, callback) => {
    const decision = policy.decideRequest({
      url: details.url,
      resourceType: details.resourceType,
      fromPage: !!details.webContentsId,
    });
    if (decision.allow) return callback({});
    const key = `${decision.host || decision.reason}|${details.resourceType}`;
    if (!blockedSeen.has(key) && blockedSeen.size < MAX_BLOCKED_REPORTS) {
      blockedSeen.add(key);
      emitError('request-blocked', `${decision.host || '(no host)'} ${details.resourceType} ${decision.reason}`);
    }
    return callback({ cancel: true });
  });
  s.setPermissionRequestHandler((_wc, permission, callback, details) => {
    callback(policy.decidePermission({ permission, requestingUrl: (details && details.requestingUrl) || '' }).allow);
  });
  s.setPermissionCheckHandler((_wc, permission, requestingOrigin, details) => {
    const url = (details && details.requestingUrl) || requestingOrigin || '';
    return policy.decidePermission({ permission, requestingUrl: url }).allow;
  });
  s.setDevicePermissionHandler(() => false);
  s.setSpellCheckerEnabled(false);

  s.protocol.handle(policy.SCHEME, (req) => {
    const u = new URL(req.url);
    const file = req.method === 'GET' && u.host === policy.PLAYER_HOST && !u.username && !u.password && u.port === ''
      ? policy.PLAYER_FILES[u.pathname === '/' ? '/index.html' : u.pathname]
      : null;
    if (!file) return new Response('not found', { status: 404 });
    const headers = {
      'content-type': file.type,
      'x-content-type-options': 'nosniff',
      'cache-control': 'no-store',
    };
    if (file.html) headers['content-security-policy'] = policy.buildCsp();
    return new Response(fs.readFileSync(path.join(WEB_DIR, file.name)), { status: 200, headers });
  });
}

// ---------- windows ----------
function lockNavigation(wc, role) {
  guard.lockNavigation(wc, role, { onDeny: (r) => slog('navigation denied', r) });
}

// The sign in popup wears Banana's own icon (the yellow one the desktop app uses, banana.rc resource 1) instead of Electron's.
// It is the 32 px picture, which has the same simple logo as Banana's own window in the title bar and on the taskbar.
// Resolved from the repo layout; a helper without the repo assets keeps the default icon.
const POPUP_ICON = (() => {
  const file = path.join(__dirname, '..', '..', 'assets', 'brand', 'app-icons', 'png', 'yellow', 'icon-yellow-32.png');
  try {
    if (!fs.existsSync(file)) return undefined;
    const image = nativeImage.createFromPath(file);
    return image.isEmpty() ? undefined : image;
  } catch (_) {
    return undefined;
  }
})();

function openAuthPopup() {
  return {
    action: 'allow',
    overrideBrowserWindowOptions: {
      ...(POPUP_ICON ? { icon: POPUP_ICON } : {}),
      show: true,
      width: 520,
      height: 760,
      title: 'Apple Music sign-in',
      autoHideMenuBar: true,
      skipTaskbar: false,
      webPreferences: {
        sandbox: true,
        contextIsolation: true,
        nodeIntegration: false,
        nodeIntegrationInSubFrames: false,
        nodeIntegrationInWorker: false,
        webSecurity: true,
        allowRunningInsecureContent: false,
        devTools: false,
        webviewTag: false,
        enableWebSQL: false,
        navigateOnDragDrop: false,
        // Only popup-preload.js (it exposes nothing and sets one sessionStorage key on Apple's authorize page), and no
        // partition: the popup shares the player's persistent session.
        preload: path.join(__dirname, 'popup-preload.js'),
      },
    },
  };
}

function createPlayerWindow() {
  state.pageLoaded = false;
  state.musickit = 'loading';
  playerWin = new BrowserWindow({
    show: false,
    width: 480,
    height: 360,
    skipTaskbar: true,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      partition: policy.PARTITION,
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      nodeIntegrationInSubFrames: false,
      nodeIntegrationInWorker: false,
      webSecurity: true,
      allowRunningInsecureContent: false,
      devTools: false,
      webviewTag: false,
      spellcheck: false,
      enableWebSQL: false,
      navigateOnDragDrop: false,
      backgroundThrottling: false,
      autoplayPolicy: 'no-user-gesture-required', // helper only; the Banana UI never sets this
    },
  });
  const wc = playerWin.webContents;
  if (MUTED) wc.setAudioMuted(true);
  lockNavigation(wc, 'player');

  wc.setWindowOpenHandler((details) => {
    const decision = policy.decideWindowOpen({
      url: details.url,
      openerUrl: wc.getURL(),
      popupOpen: !!popupWin && !popupWin.isDestroyed(),
    });
    if (!decision.allow) {
      slog('window.open denied', decision.reason);
      return { action: 'deny' };
    }
    signInWindows += 1;
    reportSignInWindow();
    return openAuthPopup();
  });
  wc.on('did-create-window', (child) => {
    popupWin = child;
    if (POPUP_ICON) child.setIcon(POPUP_ICON);
    guard.bringToFront(child);
    const cwc = child.webContents;
    cwc.setWindowOpenHandler(() => ({ action: 'deny' }));
    lockNavigation(cwc, 'popup');
    if (MUTED) cwc.setAudioMuted(true);
    clearTimeout(popupTimer);
    popupTimer = setTimeout(() => {
      if (popupWin && !popupWin.isDestroyed()) popupWin.close();
    }, POPUP_MAX_MS);
    child.on('closed', () => {
      clearTimeout(popupTimer);
      popupWin = null;
      signInWindows -= 1;
      reportSignInWindow();
    });
  });

  wc.on('did-finish-load', () => {
    state.pageLoaded = true;
    emitReady();
  });
  wc.on('did-fail-load', (_e, code, _desc, _url, isMainFrame) => {
    if (isMainFrame) emitError('player-load-failed', `load failed ${code}`);
  });
  wc.on('render-process-gone', (_e, details) => {
    emitError('player-crashed', `renderer gone: ${details.reason}`);
    crashes += 1;
    if (crashes <= 3 && playerWin && !playerWin.isDestroyed()) {
      playerWin.destroy();
      createPlayerWindow();
    }
  });

  playerWin.loadURL(`${policy.PLAYER_ORIGIN}/index.html`);
}

function senderIsPlayer(event) {
  return !!playerWin && !playerWin.isDestroyed() && event.sender === playerWin.webContents &&
    !!event.senderFrame && policy.isPlayerUrl(event.senderFrame.url);
}

// ---------- page -> host ----------
ipcMain.on('banana:event', (event, json) => {
  if (!senderIsPlayer(event)) return;
  const r = proto.parsePageEvent(json);
  if (!r.ok) return emitError(r.code === 'too-large' ? 'too-large' : 'bad-event', 'page event rejected');
  if (r.op === 'musickit') {
    state.musickit = r.payload.state;
    state.musickitVersion = r.payload.version;
    return emitReady();
  }
  if (signingOut && r.op === 'authStatus' && r.payload && r.payload.state === 'signedOut') {
    signingOut = false;
    // Tried twice here: the command's own answer usually arrives while this runs, so no later report would try again.
    clearing = forgetOtherSignIns().catch(() => forgetOtherSignIns()).then(() => true, () => {
      slog('storage not cleared');
      signingOut = true; // the next signed out report tries again
      clearing = undefined;
      return false;
    });
  }
  // Still signed in after the command: the sign out was refused, so a later signed out report is not its doing.
  if (r.op === 'authStatus' && r.replyTo === signOutId && r.payload && r.payload.state === 'signedIn') signingOut = false;
  // Signed out ends the host's sign out, so it waits for the clear. A failed clear holds it back and the sign out stays owed.
  if (clearing && r.op === 'authStatus' && r.payload && r.payload.state === 'signedOut') {
    return clearing.then((cleared) => { if (cleared) emit(r.op, r.payload, r.replyTo); });
  }
  return emit(r.op, r.payload, r.replyTo);
});

// ---------- host -> helper ----------
const limiter = new RateLimiter();
const NEEDS_CDM = new Set(['configure', 'authorize', 'setQueue', 'play']);

function handleLine(line) {
  // A refused command is not parsed (that is the point of the limit), but its id is read from the fixed start of the line so the
  // refusal reaches the request it belongs to instead of leaving it to time out.
  if (!limiter.take(Date.now())) return emitError('rate-limited', 'too many commands', proto.peekCommandId(line));
  const cmd = proto.parseCommand(line);
  if (!cmd.ok) return emitError(cmd.code, 'command rejected', cmd.id);
  if (cmd.op === 'retryCdm') {
    checkCdm();
    return undefined;
  }
  if (NEEDS_CDM.has(cmd.op) && state.cdm.cdm !== 'ready') {
    return emitError('cdm-unavailable', 'Widevine is not ready', cmd.id);
  }
  if (!playerWin || playerWin.isDestroyed() || !state.pageLoaded) {
    return emitError('player-not-ready', 'player page is not loaded', cmd.id);
  }
  if (cmd.op === 'configure') {
    configurePlayer(cmd).catch(() => emitError('internal', 'configure failed', cmd.id));
    return undefined;
  }
  if (cmd.op === 'signOut') {
    signingOut = true;
    signOutId = cmd.id;
  }
  playerWin.webContents.send('banana:command', JSON.stringify({ id: cmd.id, op: cmd.op, payload: cmd.payload }));
  return undefined;
}

function startStdin() {
  const splitter = new LineSplitter({ maxBytes: proto.MAX_COMMAND_BYTES });
  // process.stdin reports end at once in a Windows GUI-subsystem Electron process (measured), so read fd 0 directly.
  const input = fs.createReadStream(null, { fd: 0, autoClose: false });
  const finish = () => {
    // The host closing our stdin is the shutdown signal. exit() rather than quit(): a pending read must not delay it.
    if (!KEEP_ALIVE) app.exit(0);
  };
  input.on('data', (chunk) => {
    for (const item of splitter.push(chunk)) {
      if (item.overflow) emitError('too-large', 'command line too long');
      else handleLine(item.line);
    }
  });
  input.on('end', finish);
  input.on('error', finish);
}

// ---------- lifecycle ----------
process.on('uncaughtException', (e) => {
  slog('uncaught', e && e.name ? e.name : 'error');
  try {
    emitError('internal', 'unexpected error');
  } catch (_) {
    /* nothing left to do */
  }
});

if (!app.requestSingleInstanceLock()) app.exit(5);

app.on('window-all-closed', () => {});
app.on('web-contents-created', (_e, wc) => {
  // Every web contents starts locked: no webviews, no window.open. The player and the sign-in popup set their own handlers after this.
  guard.lockdownContents(wc);
});

app.whenReady().then(async () => {
  tokens = createTokenKeeper();
  tokens.prefetch();
  ses = session.fromPartition(policy.PARTITION);
  installSessionPolicy(ses);
  // The helper has no download feature: cancel every download, on its own session and on the default one.
  guard.denyDownloads(ses, () => slog('download cancelled'));
  guard.denyDownloads(session.defaultSession, () => slog('download cancelled'));
  createPlayerWindow();
  startStdin();
  await checkCdm();
});
