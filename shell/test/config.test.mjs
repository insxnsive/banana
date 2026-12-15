import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { readFile, readdir } from 'node:fs/promises';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import {
  CSP_HEADER, DISABLE_FEATURES, WEB_PREFERENCES, isAllowedRequest, resolveRequest,
} from '../config.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const readJson = async file => JSON.parse(await readFile(path.join(repoRoot, file), 'utf8'));

test('CSP header is exact and has no remote sources', () => {
  assert.equal(CSP_HEADER,
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'none'; font-src 'none'; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; child-src 'none'; worker-src 'none'; manifest-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'");
  const directives = CSP_HEADER.split(';').map(part => part.trim().split(/\s+/));
  const names = directives.map(([name]) => name);
  assert.equal(new Set(names).size, names.length, 'duplicate directive');
  assert.ok(names.includes('frame-ancestors'));
  assert.ok(directives.find(([name]) => name === 'frame-ancestors').includes("'none'"));
  for (const [name, ...sources] of directives) {
    for (const source of sources) {
      assert.ok(source.startsWith("'") && source.endsWith("'"),
        `${name} has a non-keyword source: ${source}`);
      assert.notEqual(source, '*');
    }
  }
});

test('WEB_PREFERENCES matches the spec and is frozen', () => {
  const prefs = WEB_PREFERENCES(false);
  assert.deepEqual(prefs, {
    partition: 'banana-ui',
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
    devTools: false,
  });
  assert.ok(Object.isFrozen(prefs));
  assert.ok(!('preload' in prefs));
  assert.equal(WEB_PREFERENCES(true).devTools, true);
});

test('DISABLE_FEATURES matches banana-os', async t => {
  assert.equal(DISABLE_FEATURES, 'HardwareMediaKeyHandling,MediaSessionService');
  const osSrc = path.join(repoRoot, 'crates', 'banana-os', 'src');
  if (!existsSync(osSrc)) {
    t.skip('banana-os not on this branch');
    return;
  }
  const pattern = /pub const CHROMIUM_DISABLE_MEDIA_FEATURES: &str = "([^"]*)";/;
  let found = null;
  for (const entry of await readdir(osSrc, { recursive: true })) {
    if (!entry.endsWith('.rs')) continue;
    const match = pattern.exec(await readFile(path.join(osSrc, entry), 'utf8'));
    if (match) found = match[1];
  }
  if (found === null) {
    // The banana-os stub exists on main, but the constant arrives with its own PR.
    t.skip('banana-os does not define CHROMIUM_DISABLE_MEDIA_FEATURES on this branch yet');
    return;
  }
  assert.equal(DISABLE_FEATURES, found);
});

test('resolveRequest table', () => {
  const entry = { status: 200, body: 'entry' };
  const notFound = { status: 404, body: null };
  const rows = [
    ['GET', 'app://banana/', entry],
    ['GET', 'app://banana/x/../', entry],
    ['GET', 'app://banana/Banana-07.html', notFound],
    ['GET', 'app://banana/%2e%2e/package.json', notFound],
    ['GET', 'app://banana//etc', notFound],
    ['GET', 'app://banana/%5c..%5cpackage.json', notFound],
    ['GET', 'app://banana/?a=1', notFound],
    ['GET', 'app://evil/', notFound],
    ['GET', 'app://banana:8080/', notFound],
    ['GET', 'app://u@banana/', notFound],
    ['GET', 'https://banana/', notFound],
    ['GET', 'not a url', notFound],
    ['POST', 'app://banana/', { status: 405, body: null }],
  ];
  for (const [method, url, expected] of rows) {
    assert.deepEqual(resolveRequest(method, url), expected, `${method} ${url}`);
  }
});

test('isAllowedRequest table', () => {
  const on = { allowAppScheme: true, allowDevtools: false };
  for (const url of ['app://banana/', 'app://banana/missing']) {
    assert.equal(isAllowedRequest(url, on), true, url);
  }
  for (const url of [
    'app://other/', 'https://example.com/', 'http://127.0.0.1:1/', 'ws://127.0.0.1/',
    'file:///C:/Windows/win.ini', 'data:text/html,x', 'blob:app://banana/x', 'devtools://devtools/x',
  ]) {
    assert.equal(isAllowedRequest(url, on), false, url);
  }
  assert.equal(isAllowedRequest('app://banana/', { allowAppScheme: false, allowDevtools: false }), false);
  assert.equal(isAllowedRequest('devtools://devtools/x', { allowAppScheme: true, allowDevtools: true }), true);
});

test('runtime shell files import only electron, node builtins or local files', async () => {
  const shellDir = path.join(repoRoot, 'shell');
  const files = (await readdir(shellDir, { recursive: true }))
    .filter(file => file.endsWith('.mjs'))
    .filter(file => !file.split(path.sep).includes('test'));
  assert.ok(files.length >= 4);
  const importPattern = /(?:^|\n)\s*import\s+(?:[^'"]*?\s+from\s+)?['"]([^'"]+)['"]/g;
  for (const file of files) {
    const source = await readFile(path.join(shellDir, file), 'utf8');
    for (const [, specifier] of source.matchAll(importPattern)) {
      if (specifier === 'electron' || specifier.startsWith('node:')) continue;
      if (specifier.startsWith('./') || specifier.startsWith('../')) {
        const resolved = path.resolve(shellDir, path.dirname(file), specifier);
        assert.ok(resolved.startsWith(shellDir + path.sep), `${file} imports outside shell/: ${specifier}`);
        continue;
      }
      assert.fail(`${file} imports ${specifier}`);
    }
  }
  const config = await readFile(path.join(shellDir, 'config.mjs'), 'utf8');
  assert.ok(!/from\s+['"]electron['"]/.test(config), 'config.mjs imports electron');
});

test('package.json is pinned and script-free', async () => {
  const pkg = await readJson('package.json');
  assert.equal(pkg.main, 'shell/main.mjs');
  for (const [name, version] of Object.entries(pkg.devDependencies)) {
    assert.match(version, /^\d+\.\d+\.\d+$/, name);
  }
  assert.ok(!pkg.dependencies || Object.keys(pkg.dependencies).length === 0);
  for (const hook of ['preinstall', 'install', 'postinstall', 'prepare']) {
    assert.ok(!(pkg.scripts && hook in pkg.scripts), hook);
  }
});

test('.npmrc disables install scripts', async () => {
  const text = await readFile(path.join(repoRoot, '.npmrc'), 'utf8');
  assert.ok(text.split(/\r?\n/).includes('ignore-scripts=true'));
});

test('package-lock.json is registry-only with sha512 integrity', async () => {
  const lock = await readJson('package-lock.json');
  const pkg = await readJson('package.json');
  assert.equal(lock.lockfileVersion, 3);
  for (const [name, entry] of Object.entries(lock.packages)) {
    if (!entry.resolved) continue;
    assert.ok(entry.resolved.startsWith('https://registry.npmjs.org/'), `${name}: ${entry.resolved}`);
    assert.ok(entry.integrity?.startsWith('sha512-'), `${name} integrity`);
  }
  assert.deepEqual(lock.packages[''].devDependencies, pkg.devDependencies);
});
