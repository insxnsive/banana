// The packaged layout of the helper: scripts/stage.mjs.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { APP_FILES, PROGRAM, brandHelper, copyHelper, listHelper } from '../scripts/stage.mjs';

const require = createRequire(import.meta.url);
const { buildManifest } = require('../lib/dist-manifest.js');
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function scratch(t, files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'apple-stage-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  for (const [rel, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
    fs.writeFileSync(path.join(dir, rel), text);
  }
  return dir;
}

test('every file the helper loads is packaged, and no other', () => {
  const wanted = new Set(['package.json', 'preload.js', 'popup-preload.js']);
  const follow = (file) => {
    if (wanted.has(file)) return;
    wanted.add(file);
    const source = fs.readFileSync(path.join(root, file), 'utf8');
    for (const [, target] of source.matchAll(/require\('(\.[^']+)'\)/g)) {
      const next = path.posix.join(path.posix.dirname(file), target);
      follow(path.posix.extname(next) ? next : `${next}.js`);
    }
  };
  follow('main.js');
  for (const file of fs.readdirSync(path.join(root, 'web'))) wanted.add(`web/${file}`);
  assert.deepEqual([...APP_FILES].sort(), [...wanted].sort());
});

const sha256 = (text) => createHash('sha256').update(text).digest('hex');
const pinned = { rceditSha256: sha256('tool'), electronExeSha256: sha256('exe') };

test('copy, brand and list lay out the renamed Electron build with the app beside it and name every file with its hash', (t) => {
  // The shader compiler is part of the build that is compared with the manifest, and is left out after that.
  const dist = scratch(t, { 'electron.exe': 'exe', 'dxcompiler.dll': 'shaders', 'resources/default_app.asar': 'asar' });
  const target = path.join(scratch(t, {}), 'apple-player');
  copyHelper(target, dist, buildManifest(dist));
  assert.throws(() => listHelper(target), /BananaMusicPlayer\.exe is missing/, 'an unbranded folder is not packaged');
  const rcedit = path.join(scratch(t, { 'rcedit.exe': 'tool' }), 'rcedit.exe');
  brandHelper(target, rcedit, { pinned, run: (_, [exe]) => (fs.writeFileSync(exe, 'branded'), { status: 0 }) });
  const lines = listHelper(target).trimEnd().split('\n').map((line) => line.split(' '));
  assert.deepEqual(lines.map(([, file]) => file).sort(), [PROGRAM, 'resources/default_app.asar', ...APP_FILES.map((f) => `app/${f}`)].sort());
  assert.equal(lines.find(([, file]) => file === PROGRAM)[0], sha256('branded'));
  assert.throws(() => copyHelper(target, dist, buildManifest(dist)), /already exists/);
});

test('only the pinned program is branded, only by the pinned rcedit, and a failure leaves no renamed program', (t) => {
  const rcedit = path.join(scratch(t, { 'rcedit.exe': 'tool' }), 'rcedit.exe');
  const folder = scratch(t, { 'electron.exe': 'exe' });
  let runs = 0;
  const run = () => (runs++, { status: 1 });
  assert.throws(() => brandHelper(folder, rcedit, { run, pinned: { ...pinned, rceditSha256: sha256('x') } }), /rcedit is not the pinned one/);
  assert.throws(() => brandHelper(folder, rcedit, { run, pinned: { ...pinned, electronExeSha256: sha256('x') } }), /electron\.exe is not the pinned one/);
  assert.equal(runs, 0, 'nothing runs before both files are checked');
  assert.throws(() => brandHelper(folder, rcedit, { run, pinned }), /rcedit failed \(1\)/);
  assert.deepEqual(fs.readdirSync(folder), ['electron.exe']);
});

test('a build that is not the pinned one, or that carries Apple or Widevine files, is not packaged', (t) => {
  const dist = scratch(t, { 'electron.exe': 'exe' });
  const manifest = buildManifest(dist);
  fs.writeFileSync(path.join(dist, 'electron.exe'), 'other');
  assert.throws(() => copyHelper(path.join(scratch(t, {}), 'out'), dist, manifest), /pinned manifest/);
  for (const foreign of ['app/web/musickit.js', 'WidevineCdm/manifest.json', 'widevinecdm.dll']) {
    const folder = scratch(t, { [PROGRAM]: 'exe', 'app/main.js': 'x', [foreign]: 'x' });
    assert.throws(() => listHelper(folder), /must not be shipped/, foreign);
  }
  assert.throws(() => listHelper(scratch(t, { [PROGRAM]: 'exe' })), /app\/main\.js is missing/);
});
