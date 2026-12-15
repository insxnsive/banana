// Pure constants and pure functions for the Banana shell. MUST NOT import electron,
// so the unit tests run under plain Node.

export const APP_SCHEME = 'app';
export const APP_HOST = 'banana';
export const ENTRY_URL = 'app://banana/';
export const UI_PARTITION = 'banana-ui';
export const ENTRY_FILE = 'Banana-07.html';

// Must equal banana-os CHROMIUM_DISABLE_MEDIA_FEATURES. Exactly one disable-features append.
export const DISABLE_FEATURES = 'HardwareMediaKeyHandling,MediaSessionService';

export const CSP_HEADER = [
  "default-src 'none'",
  "script-src 'unsafe-inline'",
  "style-src 'unsafe-inline'",
  "img-src 'none'",
  "font-src 'none'",
  "connect-src 'none'",
  "media-src 'none'",
  "object-src 'none'",
  "frame-src 'none'",
  "child-src 'none'",
  "worker-src 'none'",
  "manifest-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
  "frame-ancestors 'none'",
].join('; ');

export const SECURITY_HEADERS = Object.freeze({
  'Content-Security-Policy': CSP_HEADER,
  'X-Content-Type-Options': 'nosniff',
  'Cross-Origin-Opener-Policy': 'same-origin',
  'Cross-Origin-Resource-Policy': 'same-origin',
  'Referrer-Policy': 'no-referrer',
  'Permissions-Policy': 'camera=(), microphone=(), geolocation=(), usb=(), serial=(), hid=(), bluetooth=(), payment=(), display-capture=(), midi=()',
  'Cache-Control': 'no-store',
});

export const PRIVILEGED_SCHEMES = Object.freeze([
  Object.freeze({
    scheme: APP_SCHEME,
    privileges: Object.freeze({
      standard: true,
      secure: true,
      supportFetchAPI: false,
      corsEnabled: false,
      bypassCSP: false,
      allowServiceWorkers: false,
      stream: false,
      codeCache: false,
    }),
  }),
]);

// Factory so main can pass !app.isPackaged for devTools. The result is frozen.
export function WEB_PREFERENCES(devTools) {
  return Object.freeze({
    partition: UI_PARTITION,
    sandbox: true,
    contextIsolation: true,
    nodeIntegration: false,
    nodeIntegrationInWorker: false,
    nodeIntegrationInSubFrames: false,
    webSecurity: true,
    allowRunningInsecureContent: false,
    experimentalFeatures: false,
    webviewTag: false,
    plugins: false,
    webgl: false,
    navigateOnDragDrop: false,
    spellcheck: false,
    safeDialogs: true,
    disableDialogs: true,
    autoplayPolicy: 'document-user-activation-required',
    devTools: Boolean(devTools),
  });
}

function parseAppUrl(url) {
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  if (parsed.protocol !== `${APP_SCHEME}:` || parsed.hostname !== APP_HOST) return null;
  if (parsed.username || parsed.password || parsed.port) return null;
  return parsed;
}

// Returns { status, body }, where body is 'entry' or null.
export function resolveRequest(method, url) {
  if (method !== 'GET') return { status: 405, body: null };
  const parsed = parseAppUrl(url);
  if (!parsed) return { status: 404, body: null };
  if (parsed.search !== '') return { status: 404, body: null };
  if (parsed.pathname === '/') return { status: 200, body: 'entry' };
  return { status: 404, body: null };
}

export function isAllowedRequest(url, { allowAppScheme, allowDevtools }) {
  let parsed;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  if (parsed.protocol === `${APP_SCHEME}:`) {
    if (parsed.hostname !== APP_HOST || parsed.username || parsed.password || parsed.port) return false;
    return Boolean(allowAppScheme);
  }
  if (parsed.protocol === 'devtools:') return Boolean(allowDevtools);
  return false;
}
