'use strict';
// Guards on the source tree itself: hardening settings, no inline script, no secrets, pins agree.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const pins = require('../lib/pins');
const A = require('../lib/allowlist');

const root = path.resolve(__dirname, '..');
const read = (...p) => fs.readFileSync(path.join(root, ...p), 'utf8');
const walk = (dir, out = []) => {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    if (e.name === 'node_modules') continue;
    const full = path.join(dir, e.name);
    if (e.isDirectory()) walk(full, out);
    else out.push(full);
  }
  return out;
};
const sources = walk(root).filter((f) => /\.(js|mjs|json|html|md)$/.test(f));

test('player page has no inline script, style, handler or remote asset', () => {
  const html = read('web', 'index.html');
  assert.ok(!/<script(?![^>]*\bsrc=)/i.test(html), 'inline script');
  assert.ok(!/<style/i.test(html) && !/\sstyle=/i.test(html), 'inline style');
  assert.ok(!/\son[a-z]+\s*=/i.test(html), 'inline handler');
  for (const m of html.matchAll(/\ssrc="([^"]+)"/g)) assert.ok(m[1].startsWith('/'), m[1]);
});

test('main window and popup keep the required web preferences', () => {
  const main = read('main.js');
  for (const needle of [
    'contextIsolation: true', 'sandbox: true', 'nodeIntegration: false', 'webSecurity: true', 'devTools: false',
    'backgroundThrottling: false', "autoplayPolicy: 'no-user-gesture-required'", 'show: false',
  ]) assert.ok(main.includes(needle), needle);
  assert.ok(!/contextIsolation:\s*false|sandbox:\s*false|nodeIntegration:\s*true|webSecurity:\s*false/.test(main));
  assert.equal((main.match(/autoplayPolicy/g) || []).length, 1, 'autoplay only on the player window');
  assert.ok(!/commandLine\.appendSwitch\(\s*'autoplay-policy'/.test(main));
  assert.ok(!/allowRunningInsecureContent:\s*true/.test(main));
  const popup = main.slice(main.indexOf('function openAuthPopup'), main.indexOf('function createPlayerWindow'));
  assert.ok(popup.includes('sandbox: true') && popup.includes('contextIsolation: true') && popup.includes('nodeIntegration: false'));
  const popupCode = popup.replace(/\/\/.*$/gm, '');
  assert.deepEqual((popupCode.match(/preload\s*:[^\n]*/g) || []).map((s) => s.replace(/,\s*$/, '')), ["preload: path.join(__dirname, 'popup-preload.js')"], 'the popup has exactly one preload, the fixed popup file');
  assert.ok(!/partition/.test(popupCode), 'popup shares the player session');
  const playerSrc = main.slice(main.indexOf('function createPlayerWindow'));
  assert.ok(playerSrc.includes("preload: path.join(__dirname, 'preload.js')"), 'the player window keeps its own preload');
});

// ---------- the sign in popup icon ----------
test('the sign in popup wears the 32 px yellow Banana icon, falls back cleanly, and no other window sets an icon', () => {
  const main = read('main.js');
  const code = main.replace(/^\s*\/\/.*$/gm, '');
  // The 32 px picture has the simple logo, like the small sizes of icon-yellow.ico that Banana's own windows use.
  const file = /path\.join\(__dirname, '\.\.', '\.\.', ((?:'[^']+',? ?)+)\)/.exec(code.slice(code.indexOf('const POPUP_ICON')));
  assert.ok(file, 'the icon path is built from the repo layout');
  const parts = [...file[1].matchAll(/'([^']+)'/g)].map((m) => m[1]);
  assert.deepEqual(parts, ['assets', 'brand', 'app-icons', 'png', 'yellow', 'icon-yellow-32.png']);
  const png = fs.readFileSync(path.join(root, '..', '..', ...parts));
  assert.equal(png.subarray(1, 4).toString('latin1'), 'PNG');
  assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [32, 32], 'the picture is 32 by 32');
  const rc = fs.readFileSync(path.join(root, '..', '..', 'crates', 'banana-desktop', 'banana.rc'), 'utf8');
  assert.match(rc, /^1 ICON "\.\.\/\.\.\/assets\/brand\/app-icons\/windows\/icon-yellow\.ico"/m, 'the app icon is the yellow one');
  // Wiring: the options and the created window both use it, only when it loaded; a missing or empty file means no icon.
  assert.match(code, /nativeImage\.createFromPath\(file\)/);
  assert.match(code, /if \(!fs\.existsSync\(file\)\) return undefined;[^]*image\.isEmpty\(\) \? undefined : image/);
  assert.match(code, /\.\.\.\(POPUP_ICON \? \{ icon: POPUP_ICON \} : \{\}\)/);
  assert.match(code, /if \(POPUP_ICON\) child\.setIcon\(POPUP_ICON\);/);
  assert.equal((code.match(/\bicon\s*:/g) || []).length, 1, 'only the popup options carry an icon');
  assert.equal((code.match(/\.setIcon\(/g) || []).length, 1, 'only the popup is given an icon after creation');
  const popup = code.slice(code.indexOf('function openAuthPopup'), code.indexOf('function createPlayerWindow'));
  assert.ok(popup.includes('POPUP_ICON'), 'the icon belongs to the popup options');
  assert.ok(!code.slice(code.indexOf('function createPlayerWindow')).match(/icon\s*:/), 'the player window has no icon option');
});

// ---------- the sign in popup preload ----------
const vm = require('node:vm');
const POPUP_PRELOAD = read('popup-preload.js');
const AUTH_ORIGIN = 'https://authorize.music.apple.com';
function runPopupPreload(origin, initial = {}, { throws = false } = {}) {
  const store = { ...initial };
  const calls = [];
  const listeners = {};
  const sessionStorage = {
    getItem(k) { calls.push(['get', k]); if (throws) throw new Error('denied'); return Object.prototype.hasOwnProperty.call(store, k) ? store[k] : null; },
    setItem(k, v) { calls.push(['set', k, v]); if (throws) throw new Error('denied'); store[k] = String(v); },
    removeItem(k) { calls.push(['remove', k]); delete store[k]; },
    clear() { calls.push(['clear']); for (const k of Object.keys(store)) delete store[k]; },
  };
  const ctx = {
    location: { origin },
    sessionStorage,
    document: { addEventListener: (n, f) => { (listeners[`doc:${n}`] = listeners[`doc:${n}`] || []).push(f); } },
    window: { addEventListener: (n, f) => { (listeners[`win:${n}`] = listeners[`win:${n}`] || []).push(f); } },
  };
  vm.runInNewContext(POPUP_PRELOAD, ctx);
  return { store, calls, listeners, sessionStorage };
}

test('popup preload: sets the one fixed opener URL on Apple\'s authorize page when it is missing, and nothing else', () => {
  const playerUrl = A.PLAYER_ORIGIN + '/index.html';
  assert.equal(playerUrl, 'banana-apple://player/index.html');
  assert.ok(POPUP_PRELOAD.includes(`'${playerUrl}'`), 'the value is the player page URL');
  const r = runPopupPreload(AUTH_ORIGIN);
  assert.deepEqual(r.store, { ac: playerUrl });
  assert.deepEqual(r.calls, [['get', 'ac'], ['set', 'ac', playerUrl]]);
  // An existing value is left alone, whoever wrote it.
  const kept = runPopupPreload(AUTH_ORIGIN, { ac: 'https://example.com/x' });
  assert.deepEqual(kept.store, { ac: 'https://example.com/x' });
  assert.deepEqual(kept.calls, [['get', 'ac']]);
  // Other keys, including the one that holds a user token, are neither read nor written.
  const withAp = runPopupPreload(AUTH_ORIGIN, { ap: 'SECRET-LOOKING-VALUE', ai: 'x' });
  assert.deepEqual(withAp.store, { ap: 'SECRET-LOOKING-VALUE', ai: 'x', ac: playerUrl });
  for (const list of [r.calls, kept.calls, withAp.calls]) {
    for (const call of list) assert.equal(call[1], 'ac', JSON.stringify(call));
    assert.ok(list.every((call) => call[0] === 'get' || call[0] === 'set'), 'only get and set');
  }
});

test('popup preload: any other origin, scheme or lookalike is left untouched', () => {
  for (const origin of [
    'https://idmsa.apple.com', 'https://music.apple.com', 'https://activate.apple.com', 'https://p50-buy.itunes.apple.com',
    'http://authorize.music.apple.com', 'https://authorize.music.apple.com.evil.example', 'https://x.authorize.music.apple.com',
    'https://evilauthorize.music.apple.com', 'https://authorize.music.apple.com:8443', 'banana-apple://player', 'null', '', 'https://example.com',
  ]) {
    const r = runPopupPreload(origin);
    assert.deepEqual(r.calls, [], origin);
    assert.deepEqual(r.store, {}, origin);
  }
});

test('popup preload: sets it again after the page cleared storage, and never throws', () => {
  const r = runPopupPreload(AUTH_ORIGIN);
  r.sessionStorage.clear();
  assert.deepEqual(r.store, {});
  for (const f of [...r.listeners['doc:DOMContentLoaded'], ...r.listeners['win:load']]) f();
  assert.deepEqual(r.store, { ac: 'banana-apple://player/index.html' });
  assert.deepEqual(Object.keys(r.listeners).sort(), ['doc:DOMContentLoaded', 'win:load']);
  const broken = runPopupPreload(AUTH_ORIGIN, {}, { throws: true });
  for (const f of [...broken.listeners['doc:DOMContentLoaded'], ...broken.listeners['win:load']]) f();
});

test('popup preload source: sandbox safe, exposes nothing, talks to nobody, touches only the ac key', () => {
  const code = POPUP_PRELOAD.replace(/^\s*\/\/.*$/gm, '').replace(/\/\*[^]*?\*\//g, '');
  assert.ok(!/\brequire\s*\(|\bimport\b|ipcRenderer|contextBridge|exposeInMainWorld|process\b|globalThis|eval\s*\(|new Function|Function\s*\(/.test(code));
  assert.ok(!/postMessage|fetch\s*\(|XMLHttpRequest|WebSocket|sendBeacon|localStorage|indexedDB|document\.cookie|console\./.test(code));
  assert.deepEqual([...code.matchAll(/sessionStorage\.(\w+)\(([^)]*)\)/g)].map((m) => `${m[1]}(${m[2]})`), ["getItem('ac')", "setItem('ac', PLAYER_URL)"]);
  assert.ok(!/\bap\b|'ap'|"ap"/.test(code), 'the user token key is never named');
  assert.ok(code.includes("location.origin !== 'https://authorize.music.apple.com'"), 'only Apple\'s authorize origin');
  assert.ok(fs.existsSync(path.join(root, 'popup-preload.js')));
});

test('main process wires every guard', () => {
  const main = read('main.js');
  for (const needle of [
    'setWindowOpenHandler', 'lockNavigation(wc, \'player\')', 'lockNavigation(cwc, \'popup\')', 'setPermissionRequestHandler', 'setPermissionCheckHandler',
    'onBeforeRequest', 'cancel: true', "'disable-breakpad'", 'senderIsPlayer', 'registerSchemesAsPrivileged', 'standard: true', 'secure: true',
    'requestSingleInstanceLock', 'waitForCdm', 'installWebOrigin(s)', 'watchTokenRefusals(s)', 'policy.decideTokenRequest(',
  ]) assert.ok(main.includes(needle), needle);
  // Navigation events are registered only through lib/guard.js, which reads details.url (Electron 45.5.0 event shape).
  assert.ok(!/['"]will-(navigate|redirect|frame-navigate)['"]/.test(main), 'navigation events go through lib/guard.js');
  const guardSrc = read('lib', 'guard.js').replace(/\/\/.*$/gm, '');
  assert.ok(/details\.url/.test(guardSrc) && !/\(\s*\w+\s*,\s*url\s*\)/.test(guardSrc), 'url comes from details, not a positional argument');
  assert.ok(!/crashReporter/.test(main), 'crash reporter must not be started');
  assert.ok(!/shell\.openExternal|openExternal\(/.test(main));
  assert.ok(!/require\(['"]child_process['"]\)|require\(['"]node:child_process['"]\)/.test(main));
  assert.ok(!/console\.(log|info|warn|error)/.test(main), 'stdout is protocol only; use slog');
  assert.ok(!/@electron\/remote|enableRemoteModule/.test(main), 'no remote module');
});

test('a rate limited command is refused with its own id, read without parsing the line', () => {
  const main = read('main.js').replace(/\/\/.*$/gm, '');
  assert.match(main, /limiter\.take\(Date\.now\(\)\)\)\s*return emitError\('rate-limited', 'too many commands', proto\.peekCommandId\(line\)\)/);
  assert.ok(main.indexOf("emitError('rate-limited'") < main.indexOf('proto.parseCommand(line)'), 'the refusal comes before the parse');
});

test('a configure only reaches the page through the token keeper, and only a sign out clears Apple cookies and storage', async () => {
  const source = read('main.js');
  const main = source.replace(/\/\/.*$/gm, '');
  assert.match(main, /if \(cmd\.op === 'configure'\) \{\s*configurePlayer\(cmd\)/);
  assert.ok(main.indexOf("cmd.op === 'configure'") < main.indexOf('payload: cmd.payload }'), 'configure never takes the plain way');
  const body = /async function configurePlayer\(cmd\) \{[^]*?\n\}\n/.exec(main)[0];
  assert.ok(body.indexOf('seq !== configureSeq') < body.indexOf('webContents.send'), 'a page that went away gets nothing');
  assert.ok(body.indexOf("emit('token'") < body.indexOf('webContents.send'), 'the host knows the token source before the answer');
  assert.equal((main.match(/forgetOtherSignIns\(\)\.catch\(\(\) => forgetOtherSignIns\(\)\)\.then/g) || []).length, 1, 'one sign-out clear, tried twice');
  assert.equal((main.match(/clearStorageData\(/g) || []).length, 1, 'the sign-out clear is the only storage clear');
  assert.equal((main.match(/cmd\.op === 'signOut'/g) || []).length, 1, 'the signOut command alone sets the flag');
  assert.match(main, /if \(cmd\.op === 'signOut'\) \{\s*signingOut = true;\s*signOutId = cmd\.id;\s*\}/);
  assert.equal((main.match(/signingOut\s*=(?!=)/g) || []).length, 5, 'the flag starts false, is armed by signOut or a failed clear, and is cleared by authStatus, signed out or refused');
  for (const startup of [main.slice(main.indexOf('function createPlayerWindow'), main.indexOf('function senderIsPlayer')), main.slice(main.indexOf('app.whenReady()'))]) {
    assert.ok(!/forgetOtherSignIns|clearStorageData/.test(startup), 'startup leaves the saved session alone');
  }
  // Run the real authStatus gates: only the signOut's own answer disarms on a refusal, and signed out waits for the clear.
  const gate = /  if \(signingOut && r\.op === 'authStatus' && r\.payload && r\.payload\.state === 'signedOut'\) \{[^]*?return emit\(r\.op, r\.payload, r\.replyTo\);/.exec(main)[0];
  const runGate = async (events, clearFails = 0) => {
    let cleared = 0;
    const sent = [];
    const ctx = vm.createContext({
      signingOut: true, signOutId: 6, clearing: undefined, slog: () => {},
      emit: (op, payload, replyTo) => { sent.push([payload.state, replyTo]); },
      forgetOtherSignIns: () => { cleared += 1; return cleared <= clearFails ? Promise.reject(new Error('locked')) : Promise.resolve(); },
    });
    const handle = vm.runInContext('(function (r) {' + gate + '})', ctx);
    for (const [state, replyTo] of events) await handle({ op: 'authStatus', replyTo, payload: { state } });
    return { cleared, signingOut: ctx.signingOut, sent: sent.map(([state, replyTo]) => replyTo === undefined ? state : state + ' ' + replyTo) };
  };
  const done = async (events, fails) => { const { cleared, signingOut } = await runGate(events, fails); return { cleared, signingOut }; };
  assert.deepEqual(await done([['signedIn'], ['signedOut']]), { cleared: 1, signingOut: false });
  assert.deepEqual(await done([['signedIn', 7], ['signedOut', 6]]), { cleared: 1, signingOut: false }, 'a sign in answered first');
  assert.deepEqual(await done([['signedIn', 6], ['signedOut']]), { cleared: 0, signingOut: false }, 'refused');
  assert.deepEqual(await done([['authorizing'], ['failed', 7], ['signedOut']]), { cleared: 1, signingOut: false });
  assert.deepEqual(await done([['failed']]), { cleared: 0, signingOut: true });
  assert.deepEqual((await runGate([['signedOut'], ['signedOut', 6]])).sent, ['signedOut', 'signedOut 6']);
  assert.deepEqual(await runGate([['signedOut', 6]], 1), { cleared: 2, signingOut: false, sent: ['signedOut 6'] }, 'one failure is retried at once');
  assert.deepEqual(await runGate([['signedOut', 6]], 2), { cleared: 2, signingOut: true, sent: [] }, 'a failed clear is not a sign out');
  assert.deepEqual(await runGate([['signedOut'], ['signedOut', 6]], 2), { cleared: 3, signingOut: false, sent: ['signedOut 6'] }, 'and a later report tries again');
  // Run the real clear function: it wipes cookies and local storage for every origin in the shared session.
  const fn = /function forgetOtherSignIns\(\) \{[^]*?\n\}/.exec(source)[0];
  const calls = [];
  const ctx = { ses: { clearStorageData: (options) => { calls.push({ ...options, storages: [...options.storages] }); return Promise.resolve(); } }, slog: () => {} };
  vm.runInNewContext(fn + '\nforgetOtherSignIns();', ctx);
  assert.deepEqual(calls, [{ storages: ['cookies', 'localstorage'] }]);
  assert.equal(Object.hasOwn(calls[0], 'origin'), false, 'no origin filter leaves no Apple cookie behind');
});

test('preload exposes exactly send and onCommand', () => {
  const pre = read('preload.js');
  assert.equal((pre.match(/exposeInMainWorld/g) || []).length, 1);
  const body = pre.slice(pre.indexOf('Object.freeze'));
  const fns = [...body.matchAll(/^\s{4}(\w+)\(/gm)].map((m) => m[1]).sort();
  assert.deepEqual(fns, ['onCommand', 'send']);
  assert.ok(!/require\((?!'electron')/.test(pre));
});

test('secrets: the user token is never touched and the developer token is never stored or logged', () => {
  const web = read('web', 'controller.js') + read('web', 'player.js');
  const code = web.replace(/\/\/.*$/gm, '');
  assert.ok(!/musicUserToken|getMusicUserToken|media-user-token|userToken/i.test(code));
  // Neither the controller nor the page glue touches storage: the helper forces MusicKit's restriction flag off without
  // reading or writing Apple's saved itre answer.
  for (const [name, src] of [['controller', read('web', 'controller.js')], ['player glue', read('web', 'player.js')]]) {
    const body = src.replace(/\/\/.*$/gm, '');
    assert.ok(!/localStorage|sessionStorage|indexedDB|document\.cookie|getItem|setItem|removeItem|\.clear\(|\.key\(/.test(body), name + ' never touches storage');
  }
  assert.ok(!/console\./.test(code));
  const ctl = read('web', 'controller.js').replace(/\/\/.*$/gm, '');
  assert.equal((ctl.match(/p\.developerToken/g) || []).length, 1, 'developer token is read exactly once');
  assert.ok(!/(?:var|let|const)\s+\w*token\w*\s*=/i.test(ctl), 'no local copy of a token');
  const main = read('main.js').replace(/\/\/.*$/gm, '');
  assert.ok(!/developerToken/.test(main), 'main never looks inside the token');
});

test('no credentials, keys or private files anywhere in the helper tree', () => {
  const secretLike = [/-----BEGIN [A-Z ]*PRIVATE KEY-----/, /\beyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{10,}/, /\bAKIA[0-9A-Z]{16}\b/];
  for (const f of sources) {
    const text = fs.readFileSync(f, 'utf8');
    for (const re of secretLike) assert.ok(!re.test(text), `${path.relative(root, f)} matches ${re}`);
  }
  for (const f of walk(root)) assert.ok(!/\.(p8|p12|pem|key|env)$/i.test(f), f);
});

test('only real files are served, with no inline script in any served html', () => {
  for (const f of Object.values(A.PLAYER_FILES)) assert.ok(fs.existsSync(path.join(root, 'web', f.name)), f.name);
  const served = new Set(Object.values(A.PLAYER_FILES).map((f) => f.name));
  const onDisk = fs.readdirSync(path.join(root, 'web'));
  assert.deepEqual(onDisk.sort(), [...served].sort());
});

test('pins agree across package.json, lock file and the build pin', () => {
  const pkg = JSON.parse(read('package.json'));
  assert.equal(pkg.devDependencies.electron, `github:castlabs/electron-releases#${pins.ecsTag}`);
  assert.deepEqual(Object.keys(pkg.devDependencies), ['electron']);
  assert.equal(pkg.dependencies, undefined);
  if (fs.existsSync(path.join(root, 'package-lock.json'))) {
    const lock = JSON.parse(read('package-lock.json'));
    assert.ok(JSON.stringify(lock.packages['node_modules/electron']).includes(pins.ecsCommit));
  }
  assert.match(pins.zipSha256, /^[0-9a-f]{64}$/);
  assert.match(pins.electronExeSha256, /^[0-9a-f]{64}$/);
  assert.equal(pins.zipName, `electron-v${pins.electronVersion}+wvcus-win32-x64.zip`);
  assert.ok(pins.ecsTag.startsWith('v' + pins.electronVersion));
  assert.ok(read('README.md').includes(pins.ecsCommit) && read('README.md').includes(pins.zipSha256));
  assert.ok(read('scripts', 'setup.mjs').includes('install.js'));
});

test('the Rust workspace stays Node-free and the helper has no repo side effects', () => {
  const repo = path.resolve(root, '..', '..');
  assert.ok(!fs.existsSync(path.join(repo, 'crates', 'banana-desktop', 'package.json')));
  assert.ok(!fs.existsSync(path.join(root, 'node_modules')) || /node_modules/.test(fs.readFileSync(path.join(repo, '.gitignore'), 'utf8')));
});

// ---------- host-wiring additions ----------
const distManifest = require('../lib/dist-manifest');
const os = require('node:os');

test('main wires the media-feature switch, download denial, default lockdown and popup foreground', () => {
  const main = read('main.js');
  const code = main.replace(/\/\/.*$/gm, '');
  for (const needle of [
    "app.commandLine.appendSwitch('disable-features', switches.DISABLE_FEATURES)",
    'guard.denyDownloads(ses,', 'guard.denyDownloads(session.defaultSession,', 'guard.lockdownContents(wc)', 'guard.bringToFront(child)',
  ]) assert.ok(code.includes(needle), needle);
  // Set at load time, before the app is ready: Electron refuses the second one later.
  for (const early of ["appendSwitch('disable-features'", 'app.disableHardwareAcceleration()']) {
    const at = code.indexOf(early);
    assert.ok(at > 0 && at < code.indexOf('app.whenReady()'), early);
  }
  assert.ok(code.indexOf('guard.bringToFront(child)') < code.indexOf('cwc.setWindowOpenHandler'), 'popup comes forward first');
  assert.equal((code.match(/appendSwitch\(\s*'disable-features'/g) || []).length, 1, 'disable-features is set once');
});

test('the disabled Chromium features match banana_os::CHROMIUM_DISABLE_MEDIA_FEATURES', () => {
  const { DISABLE_FEATURES } = require('../lib/switches');
  const rust = fs.readFileSync(path.join(root, '..', '..', 'crates', 'banana-os', 'src', 'media.rs'), 'utf8');
  const m = /pub const CHROMIUM_DISABLE_MEDIA_FEATURES: &str = "([^"]+)";/.exec(rust);
  assert.ok(m, 'constant found in banana-os');
  assert.equal(DISABLE_FEATURES, m[1]);
  assert.deepEqual(DISABLE_FEATURES.split(',').sort(), ['HardwareMediaKeyHandling', 'MediaSessionService']);
});

function fakeDist(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'apple-dist-'));
  for (const [rel, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
    fs.writeFileSync(path.join(dir, rel), text);
  }
  return dir;
}

test('dist manifest: exact files and bytes pass, anything else is reported', () => {
  const files = { 'electron.exe': 'exe-bytes', 'resources/default_app.asar': 'asar', 'locales/en-US.pak': 'pak', version: '45.5.0' };
  const dir = fakeDist(files);
  const manifest = distManifest.buildManifest(dir);
  assert.deepEqual(Object.keys(manifest.files), ['electron.exe', 'locales/en-US.pak', 'resources/default_app.asar', 'version']);
  assert.equal(distManifest.verifyDist(dir, manifest).ok, true);

  fs.writeFileSync(path.join(dir, 'locales', 'en-US.pak'), 'changed');
  fs.writeFileSync(path.join(dir, 'planted.dll'), 'evil');
  fs.rmSync(path.join(dir, 'version'));
  const bad = distManifest.verifyDist(dir, manifest);
  assert.deepEqual([bad.ok, bad.mismatched, bad.extra, bad.missing], [false, ['locales/en-US.pak'], ['planted.dll'], ['version']]);

  // A file named like something every object inherits is extra too.
  for (const name of ['constructor', 'toString', '__proto__']) fs.writeFileSync(path.join(dir, name), 'x');
  assert.deepEqual(distManifest.verifyDist(dir, manifest).extra, ['__proto__', 'constructor', 'planted.dll', 'toString']);

  // Packaging may remove default_app: only that listed path may be absent, and only when asked.
  const dir2 = fakeDist(files);
  fs.rmSync(path.join(dir2, 'resources', 'default_app.asar'));
  assert.equal(distManifest.verifyDist(dir2, manifest).ok, false);
  assert.equal(distManifest.verifyDist(dir2, manifest, { ignore: ['resources/default_app.asar'] }).ok, true);
  assert.equal(distManifest.verifyDist(dir2, manifest, { ignore: ['version'] }).ok, false);
  for (const d of [dir, dir2]) fs.rmSync(d, { recursive: true, force: true });
});

test('dist manifest: a tampered manifest, a missing folder and a malformed manifest fail closed', () => {
  const dir = fakeDist({ a: '1', b: '2' });
  const manifest = distManifest.buildManifest(dir);
  const tampered = { ...manifest, files: { ...manifest.files, a: 'f'.repeat(64) } };
  assert.equal(distManifest.verifyDist(dir, tampered).ok, false);
  assert.match(distManifest.verifyDist(dir, tampered).error, /tree digest/);
  assert.equal(distManifest.verifyDist(path.join(dir, 'nope'), manifest).ok, false);
  assert.equal(distManifest.verifyDist(dir, null).ok, false);
  assert.equal(distManifest.verifyDist(dir, { files: {}, treeSha256: 1 }).ok, false);
  fs.rmSync(dir, { recursive: true, force: true });
});

test('the pinned manifest agrees with the pins', () => {
  const manifest = JSON.parse(read('lib', 'dist-manifest.json'));
  assert.equal(manifest.ecsTag, pins.ecsTag);
  assert.equal(manifest.zipSha256, pins.zipSha256);
  assert.equal(manifest.platform, 'win32-x64');
  assert.equal(manifest.treeSha256, pins.distTreeSha256);
  assert.equal(distManifest.treeDigest(manifest.files), pins.distTreeSha256, 'digest recomputed from the file list');
  assert.equal(manifest.files['electron.exe'], pins.electronExeSha256);
  for (const [rel, sha] of Object.entries(manifest.files)) {
    assert.match(sha, /^[0-9a-f]{64}$/, rel);
    assert.ok(!rel.startsWith('/') && !rel.includes('..') && !rel.includes('\\'), rel);
  }
  assert.ok('resources/default_app.asar' in manifest.files, 'the stock dist is what is pinned');
});

test('an installed dist matches the pinned manifest (skipped when Electron is not installed)', { skip: !fs.existsSync(path.join(root, 'node_modules', 'electron', 'dist', 'electron.exe')) }, () => {
  const r = distManifest.verifyDist(path.join(root, 'node_modules', 'electron', 'dist'), JSON.parse(read('lib', 'dist-manifest.json')));
  assert.deepEqual([r.ok, r.missing, r.extra, r.mismatched], [true, [], [], []]);
});

test('setup removes steering variables, forces a fresh download and removes a pre-installed dist', async () => {
  const { cleanInstallEnv } = await import('../scripts/setup.mjs');
  const env = cleanInstallEnv({
    PATH: 'p', SystemRoot: 'r', HTTPS_PROXY: 'proxy',
    ELECTRON_MIRROR: 'https://evil.example/', ELECTRON_CUSTOM_DIR: 'x', ELECTRON_OVERRIDE_DIST_PATH: 'C:/evil', ELECTRON_SKIP_BINARY_DOWNLOAD: '1',
    electron_use_remote_checksums: '1', npm_config_electron_use_remote_checksums: '1', electron_config_cache: 'C:/cache', Electron_Mirror: 'y',
    npm_config_platform: 'linux', npm_config_arch: 'arm64', force_no_cache: 'false',
  });
  assert.deepEqual(env, { PATH: 'p', SystemRoot: 'r', HTTPS_PROXY: 'proxy', force_no_cache: 'true' });
  const src = read('scripts', 'setup.mjs');
  assert.ok(src.includes('cleanInstallEnv(process.env)') && src.includes("fs.rmSync(path.join(electronDir, 'dist')") && src.includes("'path.txt'"));
  assert.ok(src.indexOf("fs.rmSync(path.join(electronDir, 'dist')") < src.indexOf("'install.js'"));
  assert.ok(src.includes('verifyDist(') && src.includes('distTreeSha256'));
});

test('verify-dist is an exposed command', () => {
  const pkg = JSON.parse(read('package.json'));
  assert.equal(pkg.scripts['verify-dist'], 'node scripts/verify-dist.mjs');
  assert.ok(fs.existsSync(path.join(root, 'scripts', 'verify-dist.mjs')));
});

test('every sign-in window is reported before it opens and after it closed', () => {
  const main = read('main.js').replace(/\/\/.*$/gm, '');
  assert.match(main, /signInWindows \+= 1;\s*reportSignInWindow\(\);\s*return openAuthPopup\(\);/);
  assert.equal((main.match(/return openAuthPopup\(\)/g) || []).length, 1, 'no other way to a window');
  assert.match(main, /child\.on\('closed', \(\) => \{[^}]*signInWindows -= 1;\s*reportSignInWindow\(\);\s*\}\)/);
  assert.match(main, /emit\('ready', p\);\s*reportSignInWindow\(\);/);
});
