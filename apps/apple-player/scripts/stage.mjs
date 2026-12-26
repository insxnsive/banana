// Packaging: lay out the helper the way an installed Banana expects it, and list its files for the check at startup.
//   node scripts/stage.mjs copy <folder>         the verified Electron build in <folder>, this app in <folder>/app
//   node scripts/stage.mjs brand <folder> <rcedit>  electron.exe in <folder> becomes BananaMusicPlayer.exe, with that name and icon
//   node scripts/stage.mjs list <folder> <file>  one "<sha256> <path>" line per file, which Banana is then built with
// Sign between the last two steps: signing changes files, and the list must describe what ships. See docs/windows-installer.md.
import { spawnSync } from 'node:child_process';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const { sha256File, listFiles, verifyDist } = require('../lib/dist-manifest.js');
const pins = require('../lib/pins.js');
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

/** What the helper needs to run, and nothing else: no tests, scripts, node_modules or developer notes. */
export const APP_FILES = [
  'main.js', 'preload.js', 'popup-preload.js', 'package.json',
  'lib/allowlist.js', 'lib/cdm.js', 'lib/guard.js', 'lib/ndjson.js', 'lib/protocol.js', 'lib/ratelimit.js', 'lib/switches.js', 'lib/webtoken.js',
  'web/controller.js', 'web/equalizer.js', 'web/index.html', 'web/output.js', 'web/player.js',
];
/** The packaged program. `PROGRAM` in crates/banana-apple/src/integrity.rs is the same name. */
export const PROGRAM = 'BananaMusicPlayer.exe';
const PROGRAM_NAME = 'Banana Music Player';
const ICON = path.join(root, '..', '..', 'assets', 'brand', 'app-icons', 'windows', 'icon-yellow.ico');
/** Apple's script and Google's Widevine component load at runtime from their owners. Neither may be shipped. */
const NOT_OURS = /musickit|widevine/i;
/** Compiles shaders for WebGPU, which neither window of the helper uses. 26 MB. */
const UNUSED = 'dxcompiler.dll';

function refuseForeign(folder) {
  const { files, symlinks } = listFiles(folder);
  if (symlinks.length) throw new Error(`the helper folder contains links: ${symlinks.join(', ')}`);
  const foreign = files.filter((file) => NOT_OURS.test(file));
  if (foreign.length) throw new Error(`these files must not be shipped: ${foreign.join(', ')}`);
  return files;
}

export function copyHelper(target, dist, manifest) {
  if (fs.existsSync(target)) throw new Error(`${target} already exists`);
  fs.cpSync(dist, target, { recursive: true });
  // Checked after the copy, so what was verified is what gets packaged.
  const result = verifyDist(target, manifest);
  if (!result.ok) throw new Error(`the Electron build does not match the pinned manifest${result.error ? `: ${result.error}` : ''}`);
  fs.rmSync(path.join(target, UNUSED));
  for (const file of APP_FILES) {
    const to = path.join(target, 'app', ...file.split('/'));
    fs.mkdirSync(path.dirname(to), { recursive: true });
    fs.copyFileSync(path.join(root, ...file.split('/')), to);
  }
  refuseForeign(target);
}

/** Task Manager and Windows' own messages read the name and icon from the file. Its version and Electron's copyright stay. */
export function brandHelper(folder, rcedit, { pinned = pins, run = spawnSync } = {}) {
  const electron = path.join(folder, 'electron.exe');
  if (sha256File(rcedit) !== pinned.rceditSha256) throw new Error('rcedit is not the pinned one');
  if (sha256File(electron) !== pinned.electronExeSha256) throw new Error('electron.exe is not the pinned one');
  const text = { FileDescription: PROGRAM_NAME, ProductName: PROGRAM_NAME, InternalName: PROGRAM, OriginalFilename: PROGRAM };
  const strings = Object.entries(text).flatMap(([name, value]) => ['--set-version-string', name, value]);
  const { status, error } = run(rcedit, [electron, '--set-icon', ICON, ...strings], { stdio: 'inherit' });
  if (status !== 0) throw new Error(`rcedit failed (${error ? error.message : status})`);
  fs.renameSync(electron, path.join(folder, PROGRAM));
}

export function listHelper(folder) {
  const files = refuseForeign(folder);
  for (const needed of [PROGRAM, 'app/main.js']) if (!files.includes(needed)) throw new Error(`${needed} is missing`);
  return files.map((file) => `${sha256File(path.join(folder, ...file.split('/')))} ${file}\n`).join('');
}

function main([step, folder, out]) {
  if (step === 'copy' && folder && !out) {
    copyHelper(path.resolve(folder), path.join(root, 'node_modules', 'electron', 'dist'), JSON.parse(fs.readFileSync(path.join(root, 'lib', 'dist-manifest.json'), 'utf8')));
  } else if (step === 'brand' && folder && out) brandHelper(path.resolve(folder), path.resolve(out));
  else if (step === 'list' && folder && out) fs.writeFileSync(out, listHelper(path.resolve(folder)));
  else throw new Error('usage: stage.mjs copy <folder> | brand <folder> <rcedit> | list <folder> <file>');
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(`stage: ${e.message}`);
    process.exit(1);
  }
}
