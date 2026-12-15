import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtemp, rm, stat } from 'node:fs/promises';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { _electron } from 'playwright';
import { CSP_HEADER } from '../config.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const electronBinary = createRequire(import.meta.url)('electron');
// CI-only escape hatch (spec 5.4): extra Electron args such as --disable-gpu, set by the test runner.
const extraArgs = (process.env.BANANA_SMOKE_ARGS ?? '').split(' ').filter(Boolean);

describe('Electron shell smoke', { concurrency: false }, () => {
  let userData;
  let app;
  let page;
  let exited = null;
  const pageErrors = [];
  const consoleErrors = [];

  before(async () => {
    userData = await mkdtemp(path.join(os.tmpdir(), 'banana-shell-'));
    app = await _electron.launch({
      args: [...extraArgs, '.'],
      cwd: repoRoot,
      env: { ...process.env, BANANA_SHELL_USER_DATA: userData },
      timeout: 60_000,
    });
    app.process().once('exit', code => { exited = code ?? -1; });
    page = await app.firstWindow();
    page.on('pageerror', error => pageErrors.push(error.message));
    page.on('console', message => { if (message.type() === 'error') consoleErrors.push(message.text()); });
    await page.waitForLoadState('load');
  });

  after(async () => {
    if (app && exited === null) await app.close().catch(() => {});
    if (userData) await rm(userData, { recursive: true, force: true, maxRetries: 5 });
  });

  const inMain = (fn, arg) => app.evaluate(fn, arg);

  test('S1 loads the Silent Demo from app://banana/', async () => {
    assert.equal(page.url(), 'app://banana/');
    assert.equal(await inMain(({ BrowserWindow }) => BrowserWindow.getAllWindows().length), 1);
    await page.getByText('Low Tide').first().waitFor({ state: 'visible', timeout: 10_000 });
    assert.equal(await page.evaluate(() => document.readyState), 'complete');
  });

  test('S2 webPreferences are hardened', async () => {
    const prefs = await inMain(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].webContents.getLastWebPreferences());
    for (const key of ['sandbox', 'contextIsolation', 'webSecurity']) assert.equal(prefs[key], true, key);
    for (const key of ['nodeIntegration', 'nodeIntegrationInWorker', 'nodeIntegrationInSubFrames',
      'allowRunningInsecureContent', 'webviewTag', 'navigateOnDragDrop', 'spellcheck', 'plugins']) {
      // getLastWebPreferences omits some keys when they are false (observed on Electron 45.7.0).
      assert.ok(!prefs[key], key);
    }
    assert.ok(!prefs.preload);
    // getLastWebPreferences does not report the partition, so check the session identity instead.
    const inUiPartition = await inMain(({ BrowserWindow, session }) =>
      BrowserWindow.getAllWindows()[0].webContents.session === session.fromPartition('banana-ui'));
    assert.equal(inUiPartition, true);
  });

  test('S3 the page sees no Node or bridge globals', async () => {
    const types = await page.evaluate(() => [typeof require, typeof process, typeof module, typeof window.banana]);
    assert.deepEqual(types, ['undefined', 'undefined', 'undefined', 'undefined']);
  });

  test('S4 the protocol serves the entry with security headers', async () => {
    const result = await inMain(async ({ session }) => {
      const response = await session.fromPartition('banana-ui').fetch('app://banana/');
      const body = await response.arrayBuffer();
      return {
        status: response.status,
        csp: response.headers.get('content-security-policy'),
        nosniff: response.headers.get('x-content-type-options'),
        length: body.byteLength,
      };
    });
    assert.equal(result.status, 200);
    assert.equal(result.csp, CSP_HEADER);
    assert.equal(result.nosniff, 'nosniff');
    assert.equal(result.length, (await stat(path.join(repoRoot, 'ui', 'Banana-07.html'))).size);
  });

  test('S5 eval, remote fetch and remote images are blocked', async () => {
    // The debugger lets eval through while its own evaluate call is on the stack
    // (allowUnsafeEvalBlockedByCSP), so the eval probes run from a page timer, which the CSP governs.
    await page.evaluate(() => {
      const probe = document.createElement('script');
      probe.textContent = `window.__evalProbe = {};
        setTimeout(() => {
          try { eval('1'); window.__evalProbe.eval = 'ran'; } catch { window.__evalProbe.eval = 'blocked'; }
          try { new Function('return 1')(); window.__evalProbe.fn = 'ran'; } catch { window.__evalProbe.fn = 'blocked'; }
        }, 0);`;
      document.head.append(probe);
      probe.remove();
    });
    await page.waitForFunction(() => window.__evalProbe.fn !== undefined, null, { timeout: 5000 });
    const result = await page.evaluate(async () => {
      const out = { ...window.__evalProbe };
      try { await fetch('https://example.com/'); out.fetch = 'ok'; } catch { out.fetch = 'rejected'; }
      out.image = await new Promise(resolve => {
        const image = new Image();
        image.onerror = () => resolve('error');
        image.onload = () => resolve('load');
        setTimeout(() => resolve('timeout'), 5000);
        image.src = 'https://example.com/x.png';
      });
      return out;
    });
    assert.deepEqual(result, { eval: 'blocked', fn: 'blocked', fetch: 'rejected', image: 'error' });
  });

  test('S6 navigation and window.open are refused', async () => {
    await page.evaluate(() => { location.href = 'https://example.com/'; });
    await page.waitForTimeout(1000);
    assert.equal(page.url(), 'app://banana/');
    const opened = await page.evaluate(() => [window.open('https://example.com/'), window.open('app://banana/')]
      .map(value => value === null));
    assert.deepEqual(opened, [true, true]);
    assert.equal(await inMain(({ BrowserWindow }) => BrowserWindow.getAllWindows().length), 1);
  });

  test('S7 permissions are denied', async () => {
    const result = await page.evaluate(async () => {
      const out = {};
      out.notification = await Notification.requestPermission();
      try { await navigator.mediaDevices.getUserMedia({ audio: true }); out.media = 'granted'; } catch { out.media = 'rejected'; }
      try { out.camera = (await navigator.permissions.query({ name: 'camera' })).state; } catch (error) { out.camera = `error: ${error.name}`; }
      out.geolocation = await new Promise(resolve => {
        setTimeout(() => resolve('timeout'), 5000);
        navigator.geolocation.getCurrentPosition(() => resolve('granted'), () => resolve('error'));
      });
      return out;
    });
    assert.deepEqual(result, { notification: 'denied', media: 'rejected', camera: 'denied', geolocation: 'error' });
  });

  test('S8 webview tags create no webview contents', async () => {
    await page.evaluate(() => {
      const view = document.createElement('webview');
      view.setAttribute('src', 'https://example.com/');
      document.body.append(view);
    });
    await page.waitForTimeout(500);
    const types = await inMain(({ webContents }) => webContents.getAllWebContents().map(contents => contents.getType()));
    assert.ok(!types.includes('webview'), types.join(','));
  });

  test('S9 the protocol refuses every other path and method', async () => {
    const results = await inMain(async ({ session }) => {
      const ses = session.fromPartition('banana-ui');
      const out = [];
      for (const [url, method] of [
        ['app://banana/Banana-07.html', 'GET'],
        ['app://banana/%2e%2e/package.json', 'GET'],
        ['app://banana/', 'POST'],
      ]) {
        const response = await ses.fetch(url, { method });
        out.push({ status: response.status, leaked: (await response.text()).includes('"name": "banana"') });
      }
      return out;
    });
    assert.deepEqual(results, [
      { status: 404, leaked: false }, { status: 404, leaked: false }, { status: 405, leaked: false },
    ]);
  });

  test('S10 media key features are disabled and the app is unpackaged', async () => {
    const result = await inMain(({ app: electronApp }) => ({
      features: electronApp.commandLine.getSwitchValue('disable-features'),
      packaged: electronApp.isPackaged,
    }));
    assert.deepEqual(result, { features: 'HardwareMediaKeyHandling,MediaSessionService', packaged: false });
  });

  test('S11 a second instance exits and focuses the first window', async () => {
    await inMain(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].minimize());
    assert.equal(await inMain(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].isMinimized()), true);
    const code = await new Promise((resolve, reject) => {
      const second = spawn(electronBinary, [...extraArgs, '.'], {
        cwd: repoRoot,
        env: { ...process.env, BANANA_SHELL_USER_DATA: userData },
        stdio: 'ignore',
        windowsHide: true,
      });
      const timer = setTimeout(() => { second.kill(); reject(new Error('second instance did not exit in 15 s')); }, 15_000);
      second.once('error', reject);
      second.once('exit', exitCode => { clearTimeout(timer); resolve(exitCode); });
    });
    assert.equal(code, 0);
    const deadline = Date.now() + 5000;
    let state;
    do {
      state = await inMain(({ BrowserWindow }) => {
        const window = BrowserWindow.getAllWindows()[0];
        return { minimized: window.isMinimized(), visible: window.isVisible(), count: BrowserWindow.getAllWindows().length };
      });
      if (!state.minimized && state.visible) break;
      await new Promise(resolve => setTimeout(resolve, 100));
    } while (Date.now() < deadline);
    assert.deepEqual(state, { minimized: false, visible: true, count: 1 });
  });

  test('S12 the page logged no errors', () => {
    // S5 and S7 deliberately trigger blocked actions, and Chromium reports each block as a
    // console error. Those exact reports are expected; anything else is a real error.
    const expectedBlock = /violates the following Content Security Policy|Refused to connect because it violates|Permissions policy violation/;
    assert.deepEqual(pageErrors, []);
    assert.deepEqual(consoleErrors.filter(text => !expectedBlock.test(text)), []);
  });

  test('S13 closing the window quits the app with code 0', async () => {
    await inMain(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].close());
    const deadline = Date.now() + 10_000;
    while (exited === null && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 100));
    assert.equal(exited, 0);
  });
});
