// Tests for scripts/mint-token.mjs. Every key here is generated for the test; no real Apple key or token is used.
import test from 'node:test';
import assert from 'node:assert/strict';
import { generateKeyPairSync, verify } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  mintToken,
  unsafePlace,
  importToken,
  defaultImporter,
  resolveImporter,
  main,
  MintError,
  MAX_TTL_SECONDS,
  SKEW_MARGIN_SECONDS,
  MIN_TTL_SECONDS,
  DEFAULT_DAYS,
} from '../scripts/mint-token.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const cli = path.join(here, '..', 'scripts', 'mint-token.mjs');
const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
const pem = privateKey.export({ type: 'pkcs8', format: 'pem' });
const TEAM = 'ABCDE12345';
const KEY = 'KEYID12345';
const NOW = Date.UTC(2026, 11, 17, 12, 0, 0);

const decode = (part) => JSON.parse(Buffer.from(part, 'base64url').toString());

/** A private temp folder outside any git tree, removed after the test. */
function privateDir(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mint-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  assert.equal(unsafePlace(path.join(dir, 'k.p8')), null, 'the temp folder must count as private');
  return dir;
}

/** A fake importer: a node script that reads stdin and records what it got, standing in for banana-musickit-token. */
function fakeImporter(dir, { status = 0 } = {}) {
  const got = path.join(dir, 'got.txt');
  const script = path.join(dir, 'importer.cjs');
  fs.writeFileSync(
    script,
    `let s='';process.stdin.on('data',d=>s+=d);process.stdin.on('end',()=>{require('fs').writeFileSync(${JSON.stringify(got)},s);` +
      `process.stdout.write(${status} === 0 ? 'stored, expires 2027-01-16 12:00 UTC\\n' : '');` +
      `if (${status} !== 0) process.stderr.write('banana-musickit-token: not stored: test\\n');process.exit(${status});});`,
  );
  return { importer: { command: process.execPath, args: [script] }, got };
}

test('claims follow Apple with no origin: alg ES256, kid, iss, iat, exp only', () => {
  const { token } = mintToken({ p8Pem: pem, teamId: TEAM, keyId: KEY, now: NOW, origin: 'ignored' });
  const [h, p] = token.split('.').slice(0, 2).map(decode);
  assert.deepEqual(h, { alg: 'ES256', kid: KEY });
  assert.deepEqual(Object.keys(p), ['iss', 'iat', 'exp']);
  assert.equal(p.iss, TEAM);
  assert.equal(p.iat, Math.floor(NOW / 1000));
  assert.ok(!('origin' in p));
});

test('the default lifetime is 30 days', () => {
  assert.equal(DEFAULT_DAYS, 30);
  const { token } = mintToken({ p8Pem: pem, teamId: TEAM, keyId: KEY, now: NOW });
  const p = decode(token.split('.')[1]);
  assert.equal(p.exp - p.iat, 30 * 86400);
});

test('the signature is a 64 byte ES256 value that verifies with the public key', () => {
  const { token } = mintToken({ p8Pem: pem, teamId: TEAM, keyId: KEY, now: NOW });
  const [a, b, sig] = token.split('.');
  const raw = Buffer.from(sig, 'base64url');
  assert.equal(raw.length, 64);
  assert.equal(verify('sha256', Buffer.from(`${a}.${b}`), { key: publicKey, dsaEncoding: 'ieee-p1363' }, raw), true);
});

test('the lifetime stays between 3 hours and Apple\'s maximum with a clock margin', () => {
  const max = MAX_TTL_SECONDS - SKEW_MARGIN_SECONDS;
  assert.doesNotThrow(() => mintToken({ p8Pem: pem, teamId: TEAM, keyId: KEY, ttlSeconds: max }));
  assert.doesNotThrow(() => mintToken({ p8Pem: pem, teamId: TEAM, keyId: KEY, ttlSeconds: MIN_TTL_SECONDS }));
  for (const ttl of [MAX_TTL_SECONDS, max + 1, MIN_TTL_SECONDS - 1, 60, 0, -5, 1.5, NaN]) {
    assert.throws(() => mintToken({ p8Pem: pem, teamId: TEAM, keyId: KEY, ttlSeconds: ttl }), MintError, String(ttl));
  }
});

test('team and key ids must be 10 capital letters or digits', () => {
  for (const bad of ['', 'abcde12345', 'ABCDE1234', 'ABCDE123456', 'ABCDE-2345', undefined, 5]) {
    assert.throws(() => mintToken({ p8Pem: pem, teamId: bad, keyId: KEY }), MintError);
    assert.throws(() => mintToken({ p8Pem: pem, teamId: TEAM, keyId: bad }), MintError);
  }
});

test('wrong keys are refused without leaking key text', () => {
  const rsa = generateKeyPairSync('rsa', { modulusLength: 2048 }).privateKey.export({ type: 'pkcs8', format: 'pem' });
  const p384 = generateKeyPairSync('ec', { namedCurve: 'secp384r1' }).privateKey.export({ type: 'pkcs8', format: 'pem' });
  for (const bad of [rsa, p384, 'not a key', pem.slice(0, 80)]) {
    try {
      mintToken({ p8Pem: bad, teamId: TEAM, keyId: KEY });
      assert.fail('should throw');
    } catch (e) {
      assert.ok(e instanceof MintError);
      assert.ok(!e.message.includes('BEGIN'));
      assert.ok(!e.message.includes(pem.split('\n')[1]));
    }
  }
});

test('unsafePlace flags git trees, worktrees and the shared agent folders', (t) => {
  assert.match(unsafePlace('C:/Users/x/OpenBot/Shared/keys/AuthKey.p8'), /shared/);
  assert.match(unsafePlace('C:/Users/x/OpenBot/Agents/a/AuthKey.p8'), /shared/);
  assert.ok(unsafePlace(path.join(here, 'AuthKey.p8')), 'inside this repo');
  const dir = privateDir(t);
  fs.mkdirSync(path.join(dir, 'repo', 'sub'), { recursive: true });
  fs.mkdirSync(path.join(dir, 'repo', '.git'));
  assert.equal(unsafePlace(path.join(dir, 'repo', 'sub', 'k.p8')), 'a git working tree');
  fs.mkdirSync(path.join(dir, 'wt'));
  fs.writeFileSync(path.join(dir, 'wt', '.git'), 'gitdir: elsewhere\n');
  assert.equal(unsafePlace(path.join(dir, 'wt', 'k.p8')), 'a git working tree');
});

test('the token reaches the importer on stdin only, and the console shows only the importer line', (t) => {
  const dir = privateDir(t);
  const p8 = path.join(dir, 'AuthKey_TEST.p8');
  fs.writeFileSync(p8, pem);
  const { importer, got } = fakeImporter(dir);
  let out = '';
  let err = '';
  const code = main(['--p8', p8, '--team-id', TEAM, '--key-id', KEY, '--days', '45'], {
    importer,
    env: {},
    write: (s) => (out += s),
    writeErr: (s) => (err += s),
  });
  assert.equal(code, 0);
  const token = fs.readFileSync(got, 'utf8').trim();
  assert.equal(token.split('.').length, 3);
  const p = decode(token.split('.')[1]);
  assert.equal(p.exp - p.iat, 45 * 86400);
  assert.equal(out, 'stored, expires 2027-01-16 12:00 UTC\n');
  assert.equal(err, '');
  for (const part of token.split('.')) {
    assert.ok(!out.includes(part) && !err.includes(part));
  }
  assert.ok(!importer.args.some((arg) => arg.includes(token)), 'never on the command line');
});

test('an importer failure is reported with its own text and a non-zero exit', (t) => {
  const dir = privateDir(t);
  const p8 = path.join(dir, 'AuthKey_TEST.p8');
  fs.writeFileSync(p8, pem);
  const { importer } = fakeImporter(dir, { status: 2 });
  let err = '';
  const code = main(['--p8', p8, '--team-id', TEAM, '--key-id', KEY], { importer, env: {}, write: () => {}, writeErr: (s) => (err += s) });
  assert.equal(code, 3);
  assert.match(err, /not stored/);
});

test('importToken scrubs the token if an importer ever echoed it', (t) => {
  const dir = privateDir(t);
  const script = path.join(dir, 'echo.cjs');
  fs.writeFileSync(script, "process.stdin.pipe(process.stdout);");
  const r = importToken('aaa.bbb.ccc', { command: process.execPath, args: [script] });
  assert.equal(r.stdout.trim(), '[token]');
});

test('CLI refusals: no key, a key inside the repo, unknown options, never printing a token', (t) => {
  const run = (args) => spawnSync(process.execPath, [cli, ...args], { encoding: 'utf8', env: { PATH: process.env.PATH } });
  let r = run(['--team-id', TEAM, '--key-id', KEY]);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /missing --p8/);

  const inRepo = path.join(here, 'AuthKey_INREPO.p8');
  r = run(['--p8', inRepo, '--team-id', TEAM, '--key-id', KEY]);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /inside a (git working tree|folder shared)/);
  assert.ok(!fs.existsSync(inRepo));

  r = run(['--out', 'x.txt']);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /unknown option --out/);

  const dir = privateDir(t);
  const p8 = path.join(dir, 'AuthKey_TEST.p8');
  fs.writeFileSync(p8, pem);
  r = run(['--p8', p8, '--team-id', TEAM, '--key-id', KEY, '--importer', path.join(dir, 'missing.exe')]);
  assert.equal(r.status, 2);
  assert.match(r.stderr, /--importer is refused: it is a path that cannot be resolved to a real file/);
  assert.equal(r.stdout, '');
  assert.ok(!/eyJ/.test(r.stdout + r.stderr), 'nothing token-shaped is printed');
});

const EXE = process.platform === 'win32' ? 'banana-musickit-token.exe' : 'banana-musickit-token';

function fakeBuild(root) {
  fs.mkdirSync(path.join(root, 'target', 'debug'), { recursive: true });
  fs.writeFileSync(path.join(root, 'target', 'debug', EXE), '');
  return path.join(root, 'target', 'debug', EXE);
}

test('the default importer is looked up only in this repo\'s target folders', (t) => {
  const dir = privateDir(t);
  assert.equal(defaultImporter(dir), null);
  const exe = fakeBuild(dir);
  assert.deepEqual(defaultImporter(dir), { command: fs.realpathSync.native(exe) });
});

/**
 * Windows refuses native file symlinks on an ordinary account, so a file symlink is simulated: while `fn` runs, resolving
 * `alias` (and only that file) yields `target`. Everything else goes to the real resolver. The script calls
 * `fs.realpathSync.native` at the moment it checks, so it sees the simulated link.
 */
function withFileLink(alias, target, fn) {
  const original = fs.realpathSync.native;
  const key = path.resolve(alias).toLowerCase();
  fs.realpathSync.native = (p, ...rest) => {
    if (path.resolve(String(p)).toLowerCase() === key) {
      if (target instanceof Error) throw target;
      return target;
    }
    return original(p, ...rest);
  };
  try {
    return fn();
  } finally {
    fs.realpathSync.native = original;
  }
}

test('a key file that is a link into a git tree is judged by its target', (t) => {
  const dir = privateDir(t);
  const real = path.join(dir, 'repo', 'keys', 'AuthKey.p8');
  fs.mkdirSync(path.dirname(real), { recursive: true });
  fs.mkdirSync(path.join(dir, 'repo', '.git'));
  fs.writeFileSync(real, pem);
  const alias = path.join(dir, 'private', 'alias.p8');
  fs.mkdirSync(path.dirname(alias));
  fs.writeFileSync(alias, 'stand-in for a file symlink');
  withFileLink(alias, real, () => {
    assert.equal(unsafePlace(alias), 'a git working tree');
    assert.throws(() => main(['--p8', alias, '--team-id', TEAM, '--key-id', KEY], { env: {} }), /inside a git working tree/);
  });
  // A link to a key in a shared folder is refused the same way.
  const shared = path.join(dir, 'x', 'OpenBot', 'Shared', 'AuthKey.p8');
  fs.mkdirSync(path.dirname(shared), { recursive: true });
  fs.writeFileSync(shared, pem);
  withFileLink(alias, shared, () => assert.equal(unsafePlace(alias), 'a folder shared with other agents'));
});

test('a default importer that is a link into a shared folder is refused', (t) => {
  const dir = privateDir(t);
  const exe = fakeBuild(dir);
  const shared = path.join(dir, 'x', 'OpenBot', 'Shared', EXE);
  fs.mkdirSync(path.dirname(shared), { recursive: true });
  fs.writeFileSync(shared, '');
  withFileLink(exe, shared, () => assert.deepEqual(defaultImporter(dir), { refused: 'a folder shared with other agents' }));
});

test('an existing file that cannot be resolved is refused (fail closed)', (t) => {
  const dir = privateDir(t);
  const key = path.join(dir, 'AuthKey.p8');
  fs.writeFileSync(key, pem);
  const exe = fakeBuild(dir);
  withFileLink(key, new Error('cannot resolve'), () => assert.match(String(unsafePlace(key)), /cannot be resolved/));
  withFileLink(exe, new Error('cannot resolve'), () => assert.match(String(defaultImporter(dir).refused), /cannot be resolved/));
});

test('a hard-linked key file or importer is refused', (t) => {
  const dir = privateDir(t);
  const inRepo = path.join(dir, 'repo', 'AuthKey.p8');
  fs.mkdirSync(path.dirname(inRepo), { recursive: true });
  fs.mkdirSync(path.join(dir, 'repo', '.git'));
  fs.writeFileSync(inRepo, pem);
  const alias = path.join(dir, 'private', 'AuthKey.p8');
  fs.mkdirSync(path.dirname(alias));
  fs.linkSync(inRepo, alias);
  assert.match(String(unsafePlace(alias)), /hard links/);
  assert.throws(() => main(['--p8', alias, '--team-id', TEAM, '--key-id', KEY], { env: {} }), /refused: it is a file that has other names/);

  const root = path.join(dir, 'build');
  const exe = fakeBuild(root);
  fs.linkSync(exe, path.join(dir, 'x-shared-copy.exe'));
  assert.match(String(defaultImporter(root).refused), /hard links/);
});

test('the resolved key file is the one that is read, and the resolved importer the one that runs', (t) => {
  const dir = privateDir(t);
  const real = path.join(dir, 'keys', 'AuthKey.p8');
  fs.mkdirSync(path.dirname(real));
  fs.writeFileSync(real, pem);
  const alias = path.join(dir, 'alias.p8');
  fs.writeFileSync(alias, 'not a key: reading this would fail');
  const { importer, got } = fakeImporter(dir);
  const code = withFileLink(alias, real, () =>
    main(['--p8', alias, '--team-id', TEAM, '--key-id', KEY], { importer, env: {}, write: () => {}, writeErr: () => {} }),
  );
  assert.equal(code, 0);
  assert.equal(fs.readFileSync(got, 'utf8').trim().split('.').length, 3);

  const root = path.join(dir, 'build');
  const exe = fakeBuild(root);
  const realExe = path.join(dir, 'bin', EXE);
  fs.mkdirSync(path.dirname(realExe));
  fs.writeFileSync(realExe, '');
  withFileLink(exe, realExe, () => assert.deepEqual(defaultImporter(root), { command: realExe }));
});

test('a default importer in a folder other agents can write is refused, also behind a junction', (t) => {
  const dir = privateDir(t);
  const shared = path.join(dir, 'x', 'OpenBot', 'Shared', 'repo');
  fakeBuild(shared);
  assert.deepEqual(defaultImporter(shared), { refused: 'a folder shared with other agents' });
  const link = path.join(dir, 'plain-looking');
  fs.symlinkSync(shared, link, 'junction');
  assert.deepEqual(defaultImporter(link), { refused: 'a folder shared with other agents' });
});

test('main refuses a shared default importer and asks for --importer', (t) => {
  const dir = privateDir(t);
  const p8 = path.join(dir, 'AuthKey_TEST.p8');
  fs.writeFileSync(p8, pem);
  // The repo under test lives in a shared folder on the machines that run this suite, or has no build at all: either
  // way, without --importer the default is never used from there.
  const found = defaultImporter();
  if (found && found.command) return t.skip('this checkout is private and has a build');
  assert.throws(() => main(['--p8', p8, '--team-id', TEAM, '--key-id', KEY], { env: {} }), /(--importer)/);
});

test('a key reached through a junction into a git tree is refused', (t) => {
  const dir = privateDir(t);
  const inside = path.join(dir, 'repo', 'keys');
  fs.mkdirSync(inside, { recursive: true });
  fs.mkdirSync(path.join(dir, 'repo', '.git'));
  const link = path.join(dir, 'looks-private');
  fs.symlinkSync(inside, link, 'junction');
  assert.equal(unsafePlace(path.join(link, 'AuthKey.p8')), 'a git working tree');
  const sharedInside = path.join(dir, 'y', 'OpenBot', 'Agents', 'a');
  fs.mkdirSync(sharedInside, { recursive: true });
  const link2 = path.join(dir, 'also-private');
  fs.symlinkSync(sharedInside, link2, 'junction');
  assert.equal(unsafePlace(path.join(link2, 'AuthKey.p8')), 'a folder shared with other agents');
});

test('stray arguments are refused without echoing them', () => {
  const pasted = 'eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJYIn0.c2ln';
  for (const argv of [[pasted], ['--p8', 'k.p8', pasted], [`--${pasted}`]]) {
    try {
      main(argv, { env: {} });
      assert.fail('should throw');
    } catch (e) {
      assert.ok(e instanceof MintError);
      assert.ok(!e.message.includes(pasted) && !e.message.includes('eyJ'), e.message);
    }
  }
  const r = spawnSync(process.execPath, [cli, pasted], { encoding: 'utf8', env: { PATH: process.env.PATH } });
  assert.equal(r.status, 2);
  assert.ok(!r.stderr.includes(pasted) && !r.stdout.includes(pasted));
});

// Cargo writes a binary to target/<profile>/deps/ and hard-links it to target/<profile>/<name>. On Windows (MSVC) the deps
// copy has no hash in its name; elsewhere it is <crate>-<16 hex>.
const TWIN = process.platform === 'win32' ? 'banana_musickit_token.exe' : 'banana_musickit_token';
const HASHED_TWIN = process.platform === 'win32' ? 'banana_musickit_token-0123456789abcdef.exe' : 'banana_musickit_token-0123456789abcdef';

/** A build whose importer is hard-linked into deps/ under `twin`, as cargo does. Returns the importer path. */
function cargoBuild(root, twin = TWIN) {
  const exe = fakeBuild(root);
  const deps = path.join(root, 'target', 'debug', 'deps');
  fs.mkdirSync(deps, { recursive: true });
  fs.linkSync(exe, path.join(deps, twin));
  return exe;
}

test('a cargo-style importer, hard-linked once into its own deps folder, is accepted', (t) => {
  const dir = privateDir(t);
  for (const twin of [TWIN, HASHED_TWIN]) {
    const root = path.join(dir, twin);
    const exe = cargoBuild(root, twin);
    assert.equal(fs.statSync(exe).nlink, 2);
    assert.deepEqual(defaultImporter(root), { command: fs.realpathSync.native(exe) }, twin);
    assert.deepEqual(resolveImporter(exe), { command: fs.realpathSync.native(exe) }, twin);
  }
});

test('an importer with two names but no matching deps twin is refused', (t) => {
  const dir = privateDir(t);
  // The second name sits next to it, not in deps/.
  const a = path.join(dir, 'a');
  const exeA = fakeBuild(a);
  fs.mkdirSync(path.join(a, 'target', 'debug', 'deps'));
  fs.linkSync(exeA, path.join(a, 'target', 'debug', 'copy.exe'));
  assert.match(String(defaultImporter(a).refused), /hard links/);
  // The second name is in deps/ but not under the binary's own name.
  const b = path.join(dir, 'b');
  const exeB = fakeBuild(b);
  fs.mkdirSync(path.join(b, 'target', 'debug', 'deps'));
  fs.linkSync(exeB, path.join(b, 'target', 'debug', 'deps', 'other.exe'));
  assert.match(String(defaultImporter(b).refused), /hard links/);
  // The second name is in some other build's deps/ folder.
  const c = path.join(dir, 'c');
  const exeC = fakeBuild(c);
  const otherDeps = path.join(dir, 'elsewhere', 'target', 'debug', 'deps');
  fs.mkdirSync(otherDeps, { recursive: true });
  fs.linkSync(exeC, path.join(otherDeps, TWIN));
  assert.match(String(defaultImporter(c).refused), /hard links/);
});

test('an importer with three names is refused even with a deps twin', (t) => {
  const dir = privateDir(t);
  const exe = cargoBuild(dir);
  fs.linkSync(exe, path.join(dir, 'third-name.exe'));
  assert.equal(fs.statSync(exe).nlink, 3);
  assert.match(String(defaultImporter(dir).refused), /hard links/);
});

test('a deps file with the right name but a different file id does not vouch for a second name', (t) => {
  const dir = privateDir(t);
  const exe = fakeBuild(dir);
  const deps = path.join(dir, 'target', 'debug', 'deps');
  fs.mkdirSync(deps);
  fs.copyFileSync(exe, path.join(deps, TWIN));
  fs.linkSync(exe, path.join(dir, 'hidden-second-name.exe'));
  const a = fs.statSync(exe, { bigint: true });
  const b = fs.statSync(path.join(deps, TWIN), { bigint: true });
  assert.notEqual(a.ino, b.ino);
  assert.match(String(defaultImporter(dir).refused), /hard links/);
});

test('a deps folder that is a junction to somewhere else does not vouch for a second name', (t) => {
  const dir = privateDir(t);
  const exe = fakeBuild(dir);
  const away = path.join(dir, 'away');
  fs.mkdirSync(away);
  fs.linkSync(exe, path.join(away, TWIN));
  fs.symlinkSync(away, path.join(dir, 'target', 'debug', 'deps'), 'junction');
  assert.match(String(defaultImporter(dir).refused), /hard links/);
});

test('a key file keeps the strict rule: a cargo-style deps twin does not make it acceptable', (t) => {
  const dir = privateDir(t);
  const keyDir = path.join(dir, 'keys');
  fs.mkdirSync(path.join(keyDir, 'deps'), { recursive: true });
  const key = path.join(keyDir, 'AuthKey.p8');
  fs.writeFileSync(key, pem);
  fs.linkSync(key, path.join(keyDir, 'deps', TWIN));
  assert.match(String(unsafePlace(key)), /hard links/);
});

test('an explicit --importer gets the same place checks as the default', (t) => {
  const dir = privateDir(t);
  const p8 = path.join(dir, 'AuthKey_TEST.p8');
  fs.writeFileSync(p8, pem);
  const args = (imp) => ['--p8', p8, '--team-id', TEAM, '--key-id', KEY, '--importer', imp];

  // In a shared folder, as written or behind a junction.
  const shared = path.join(dir, 'x', 'OpenBot', 'Shared', 'bin');
  fs.mkdirSync(shared, { recursive: true });
  const sharedExe = path.join(shared, EXE);
  fs.writeFileSync(sharedExe, '');
  assert.deepEqual(resolveImporter(sharedExe), { refused: 'a folder shared with other agents' });
  assert.throws(() => main(args(sharedExe), { env: {} }), /--importer is refused: it sits in a folder shared/);
  const link = path.join(dir, 'plain-bin');
  fs.symlinkSync(shared, link, 'junction');
  assert.throws(() => main(args(path.join(link, EXE)), { env: {} }), /--importer is refused: it sits in a folder shared/);

  // A stray second name.
  const lone = path.join(dir, 'lone', EXE);
  fs.mkdirSync(path.dirname(lone));
  fs.writeFileSync(lone, '');
  fs.linkSync(lone, path.join(dir, 'second.exe'));
  assert.throws(() => main(args(lone), { env: {} }), /--importer is refused: it is a file that has other names/);

  // A file link is judged and launched by its target.
  const realExe = path.join(dir, 'real-bin', EXE);
  fs.mkdirSync(path.dirname(realExe));
  fs.writeFileSync(realExe, '');
  const alias = path.join(dir, 'alias.exe');
  fs.writeFileSync(alias, '');
  withFileLink(alias, realExe, () => assert.deepEqual(resolveImporter(alias), { command: realExe }));
  withFileLink(alias, sharedExe, () => assert.deepEqual(resolveImporter(alias), { refused: 'a folder shared with other agents' }));
  withFileLink(alias, new Error('cannot resolve'), () => assert.match(String(resolveImporter(alias).refused), /cannot be resolved/));
});

test('an --importer that is not an existing regular file is refused, so no extension is guessed', (t) => {
  const dir = privateDir(t);
  const p8 = path.join(dir, 'AuthKey_TEST.p8');
  fs.writeFileSync(p8, pem);
  const args = (imp) => ['--p8', p8, '--team-id', TEAM, '--key-id', KEY, '--importer', imp];
  const unresolved = /--importer is refused: it is a path that cannot be resolved to a real file/;

  // Windows would complete an extensionless path to .com or .exe at launch; here the .exe is hard-linked elsewhere, so
  // naming it directly is refused, and naming it without the extension must be refused too.
  const priv = path.join(dir, 'private');
  fs.mkdirSync(priv);
  fs.writeFileSync(path.join(priv, 'imp.exe'), '');
  fs.linkSync(path.join(priv, 'imp.exe'), path.join(dir, 'elsewhere.exe'));
  assert.match(String(resolveImporter(path.join(priv, 'imp.exe')).refused), /hard links/);
  assert.match(String(resolveImporter(path.join(priv, 'imp')).refused), /cannot be resolved/);
  assert.throws(() => main(args(path.join(priv, 'imp')), { env: {} }), unresolved);

  // A path that does not exist, in a private folder or in a folder that does not exist.
  for (const missing of [path.join(dir, 'missing.exe'), path.join(dir, 'no-such-folder', EXE)]) {
    assert.match(String(resolveImporter(missing).refused), /cannot be resolved/, missing);
    assert.throws(() => main(args(missing), { env: {} }), unresolved);
  }

  // A folder, also one named like the importer. On macOS and Linux a folder has several links by nature, its own "." is one,
  // so there it can be refused for those first.
  const folder = path.join(dir, EXE);
  fs.mkdirSync(folder);
  const [why, said] = process.platform === 'win32'
    ? [/cannot be resolved/, unresolved]
    : [/cannot be resolved|hard links/, /--importer is refused: it is a (path that cannot be resolved|file that has other names)/];
  for (const d of [priv, folder]) {
    assert.match(String(resolveImporter(d).refused), why, d);
    assert.throws(() => main(args(d), { env: {} }), said);
  }
});

test('on Windows the importer must resolve to a .exe, so the launcher never swaps in a .com or .exe beside it', (t) => {
  if (process.platform !== 'win32') return t.skip('extension completion is a Windows launch rule');
  const dir = privateDir(t);
  const p8 = path.join(dir, 'AuthKey_TEST.p8');
  fs.writeFileSync(p8, pem);
  const args = (imp) => ['--p8', p8, '--team-id', TEAM, '--key-id', KEY, '--importer', imp];
  const notExe = /--importer is refused: it is a file without the \.exe extension/;

  // An existing extensionless file beside a hard-linked imp.exe: launching "imp" would run imp.exe.
  const priv = path.join(dir, 'private');
  fs.mkdirSync(priv);
  fs.writeFileSync(path.join(priv, 'imp'), '');
  fs.writeFileSync(path.join(priv, 'imp.exe'), '');
  fs.linkSync(path.join(priv, 'imp.exe'), path.join(dir, 'elsewhere.exe'));
  assert.match(String(resolveImporter(path.join(priv, 'imp')).refused), /without the \.exe extension/);
  assert.throws(() => main(args(path.join(priv, 'imp')), { env: {} }), notExe);
  // Other extensions are refused too.
  for (const name of ['imp.com', 'imp.cmd', 'imp.exe.txt']) {
    fs.writeFileSync(path.join(priv, name), '');
    assert.match(String(resolveImporter(path.join(priv, name)).refused), /without the \.exe extension/, name);
  }
  // A file link is judged by its target's extension.
  const alias = path.join(dir, 'alias.exe');
  fs.writeFileSync(alias, '');
  withFileLink(alias, path.join(priv, 'imp'), () => assert.match(String(resolveImporter(alias).refused), /without the \.exe extension/));
  // The default build is held to the same rule.
  const root = path.join(dir, 'build');
  const exe = fakeBuild(root);
  withFileLink(exe, path.join(priv, 'imp'), () => assert.match(String(defaultImporter(root).refused), /without the \.exe extension/));

  // An uppercase extension is still a .exe.
  const upper = path.join(dir, 'upper', 'IMPORTER.EXE');
  fs.mkdirSync(path.dirname(upper));
  fs.writeFileSync(upper, '');
  assert.deepEqual(resolveImporter(upper), { command: fs.realpathSync.native(upper) });
});

test('a refused --importer is not echoed back', (t) => {
  const dir = privateDir(t);
  const p8 = path.join(dir, 'AuthKey_TEST.p8');
  fs.writeFileSync(p8, pem);
  const pasted = path.join(dir, 'x', 'OpenBot', 'Shared', 'eyJhbGciOiJFUzI1NiJ9.eyJpc3MiOiJYIn0.c2ln');
  try {
    main(['--p8', p8, '--team-id', TEAM, '--key-id', KEY, '--importer', pasted], { env: {} });
    assert.fail('should throw');
  } catch (e) {
    assert.ok(e instanceof MintError);
    assert.ok(!e.message.includes('eyJ'), e.message);
  }
});
