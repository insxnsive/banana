import { app } from 'electron';
import { isAllowedRequest } from './config.mjs';

// Applied to every session. allowAppScheme is false for the unused default session.
export function hardenSession(ses, { allowAppScheme }) {
  ses.setPermissionRequestHandler((_webContents, _permission, callback) => callback(false));
  ses.setPermissionCheckHandler(() => false);
  ses.setDevicePermissionHandler(() => false);
  // No display-media handler and no select-hid/serial/usb/bluetooth listeners:
  // Electron denies or cancels those by default, so nothing here may grant them.
  ses.on('will-download', event => event.preventDefault());
  ses.setSpellCheckerEnabled(false);
  ses.webRequest.onBeforeRequest({ urls: ['<all_urls>'] }, (details, callback) => {
    callback({
      cancel: !isAllowedRequest(details.url, { allowAppScheme, allowDevtools: !app.isPackaged }),
    });
  });
}

// Runs for every webContents, including any created later.
export function hardenContents(contents) {
  contents.setWindowOpenHandler(() => ({ action: 'deny' }));
  contents.on('will-navigate', event => event.preventDefault());
  contents.on('will-frame-navigate', event => event.preventDefault());
  contents.on('will-redirect', event => event.preventDefault());
  contents.on('will-attach-webview', event => event.preventDefault());
  contents.on('devtools-opened', () => {
    if (app.isPackaged) contents.closeDevTools();
  });
}
