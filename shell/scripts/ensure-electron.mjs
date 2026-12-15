// Explicit, checked Electron binary install. Runs from `npm start` and `npm test` because
// .npmrc disables every lifecycle script, including Electron's own postinstall.
//
// Verified against electron@45.7.0: install.js passes the checksums.json shipped inside the npm
// package to @electron/get, which checks the downloaded zip's SHA-256 before extraction. If
// electron_use_remote_checksums is set, @electron/get checks against the release's own
// checksum file instead; either way the downloaded bytes are verified.
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';

const ELECTRON_VERSION = '45.7.0';
const MIN_NODE = [22, 12, 0];

function nodeIsNewEnough(version) {
  const parts = version.split('.').map(Number);
  for (let i = 0; i < MIN_NODE.length; i++) {
    const have = parts[i] ?? 0;
    if (have !== MIN_NODE[i]) return have > MIN_NODE[i];
  }
  return true;
}

function fail(message) {
  console.error(message);
  process.exit(2);
}

if (!nodeIsNewEnough(process.versions.node)) {
  fail(`Node ${MIN_NODE.join('.')} or newer is required; found ${process.versions.node}.`);
}

const require = createRequire(import.meta.url);
let packageJsonPath;
try {
  packageJsonPath = require.resolve('electron/package.json');
} catch {
  fail('The electron package is not installed. Run npm ci at the repository root.');
}
const electronDir = path.dirname(packageJsonPath);
const installed = JSON.parse(readFileSync(packageJsonPath, 'utf8')).version;
if (installed !== ELECTRON_VERSION) {
  fail(`Electron package version mismatch: expected ${ELECTRON_VERSION}, found ${installed}. Run npm ci at the repository root.`);
}

function binaryExists() {
  try {
    const relative = readFileSync(path.join(electronDir, 'path.txt'), 'utf8');
    return existsSync(path.join(electronDir, 'dist', relative));
  } catch {
    return false;
  }
}

if (process.env.ELECTRON_MIRROR || process.env.ELECTRON_CUSTOM_DIR) {
  console.warn('Warning: ELECTRON_MIRROR or ELECTRON_CUSTOM_DIR is set; checksum verification still guards the bytes.');
}

if (binaryExists()) {
  console.log(`Electron ${ELECTRON_VERSION} ready.`);
  process.exit(0);
}

console.log(`Downloading Electron ${ELECTRON_VERSION} (one-time, verified against the package checksums).`);
const result = spawnSync(process.execPath, [path.join(electronDir, 'install.js')], {
  stdio: 'inherit',
  shell: false,
  env: process.env,
});
if (result.error) fail(`Could not run the Electron installer: ${result.error.message}`);
if (result.status !== 0) process.exit(result.status ?? 2);

if (!binaryExists()) fail('The Electron installer finished but the binary is missing.');
console.log(`Electron ${ELECTRON_VERSION} ready.`);
