import { BrowserWindow, Menu, app, session } from 'electron';
import { existsSync, statSync } from 'node:fs';
import path from 'node:path';
import { DISABLE_FEATURES, ENTRY_URL, UI_PARTITION, WEB_PREFERENCES } from './config.mjs';
import { hardenContents, hardenSession } from './hardening.mjs';
import { installAppProtocol, registerAppScheme } from './protocol.mjs';

const log = message => console.log(`[shell] ${message}`);

// 1 to 3: run before app is ready.
app.enableSandbox();
app.commandLine.appendSwitch('disable-features', DISABLE_FEATURES);
registerAppScheme();

// 4: test isolation, dev only. The only environment input the shell reads.
const userDataOverride = process.env.BANANA_SHELL_USER_DATA;
if (!app.isPackaged && userDataOverride && path.isAbsolute(userDataOverride)
    && existsSync(userDataOverride) && statSync(userDataOverride).isDirectory()) {
  app.setPath('userData', userDataOverride);
}

let mainWindow = null;
let lastCrashAt = 0;

function focusMainWindow() {
  if (!mainWindow || mainWindow.isDestroyed()) return;
  if (mainWindow.isMinimized()) mainWindow.restore();
  mainWindow.show();
  mainWindow.focus();
}

function createMainWindow() {
  const window = new BrowserWindow({
    width: 1280,
    height: 800,
    minWidth: 360,
    minHeight: 560,
    show: false,
    backgroundColor: '#101012',
    title: 'Banana',
    autoHideMenuBar: true,
    webPreferences: { ...WEB_PREFERENCES(!app.isPackaged) },
  });
  mainWindow = window;
  window.once('ready-to-show', () => window.show());
  window.on('closed', () => {
    if (mainWindow === window) mainWindow = null;
  });
  window.webContents.on('render-process-gone', (_event, details) => {
    if (details.reason === 'clean-exit') return;
    log(`renderer gone: ${details.reason}`);
    const now = Date.now();
    if (lastCrashAt && now - lastCrashAt < 60_000) {
      log('second renderer crash within 60 s; exiting');
      app.exit(1);
      return;
    }
    lastCrashAt = now;
    window.webContents.reload();
  });
  window.loadURL(ENTRY_URL);
  return window;
}

async function start() {
  Menu.setApplicationMenu(null);
  // Nothing uses the default session, so it blocks everything.
  hardenSession(session.defaultSession, { allowAppScheme: false });
  // No "persist:" prefix: in memory, nothing written to disk.
  const ui = session.fromPartition(UI_PARTITION);
  hardenSession(ui, { allowAppScheme: true });
  await installAppProtocol(ui);
  createMainWindow();
}

// 5: single-instance lock, no additionalData.
const primary = app.requestSingleInstanceLock();
log(`start electron ${process.versions.electron}; lock ${primary ? 'acquired' : 'held elsewhere'}`);

if (!primary) {
  app.quit();
} else {
  // 6: handlers. second-instance ignores argv, workingDirectory and additionalData.
  app.on('second-instance', () => focusMainWindow());
  app.on('web-contents-created', (_event, contents) => hardenContents(contents));
  app.on('window-all-closed', () => app.quit());
  app.on('quit', () => log('quit'));
  // 7
  app.whenReady().then(start).catch(error => {
    console.error(`[shell] start failed: ${error?.message ?? error}`);
    app.exit(2);
  });
}
