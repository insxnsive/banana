// Banana.app for macOS: tools/macos/package.sh. Running the script needs a Mac with Apple silicon, and CI checks the rest on Windows.
import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { inflateSync } from 'node:zlib';

const root = fileURLToPath(new URL('../../', import.meta.url));
const read = (file) => fs.readFileSync(path.join(root, file), 'utf8').replaceAll('\r\n', '\n');
const identifier = 'io.github.banana-music.banana';
const legal = ['LICENSE', 'THIRD-PARTY-NOTICES.md', 'PRIVACY.md', 'TERMS.md', 'THIRD-PARTY-LICENSES.txt'];
/** The names that give away a program with Banana accounts or Listen together. Both are off in public builds. */
const markers = ['Banana.Account.v1', 'listenTogether'];
const refused = (marker) => new RegExp(`^package\\.sh: .* was built with a feature that is off in public builds \\(${marker.replaceAll('.', '\\.')}\\)\\.$`, 'm');

/** What `cargo metadata` says about a Banana that links the crate `a`, which comes with its own licence text. */
function metadata(dir) {
  fs.mkdirSync(path.join(dir, 'a'));
  fs.writeFileSync(path.join(dir, 'a/LICENSE'), 'Text of a');
  const app = { id: 'app', name: 'banana-desktop', source: null, manifest_path: path.join(dir, 'Cargo.toml') };
  const a = { id: 'a', name: 'a', version: '1.0.0', license: 'MIT', source: 'registry', manifest_path: path.join(dir, 'a/Cargo.toml') };
  return JSON.stringify({ packages: [app, a], resolve: { nodes: [{ id: 'app', deps: [{ pkg: 'a', dep_kinds: [{ kind: null }] }] }, { id: 'a', deps: [] }] } });
}

test('the Mac app carries the same legal files as the Windows installer', () => {
  const [windows, mac] = [read('tools/windows/package.ps1'), read('tools/macos/package.sh')];
  const collected = (script) => /node tools\/\w+\/licenses\.mjs .*?([A-Z-]+\.txt)/.exec(script)[1];
  const expected = [.../Copy-Item (LICENSE, .*) \$stage/.exec(windows)[1].split(', '), collected(windows)];
  assert.deepEqual([.../cp -X (LICENSE .*) "\$contents\/Resources\/"/.exec(mac)[1].split(' '), collected(mac)], expected);
  assert.deepEqual(expected, legal);
});

test('the Mac app refuses the same features as the Windows installer', () => {
  const [windows, mac] = [read('tools/windows/package.ps1'), read('tools/macos/package.sh')];
  assert.deepEqual(/foreach \(\$marker in (.+)\) \{/.exec(windows)[1].split(', '), markers.map((marker) => `'${marker}'`));
  assert.deepEqual(/for marker in (.+); do/.exec(mac)[1].split(' '), markers);
});

test('the licence texts of the Mac app cover its crates and fonts, and nothing that only Windows has', (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'banana-licences-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const [json, output] = ['metadata.json', 'licences.txt'].map((name) => path.join(dir, name));
  fs.writeFileSync(json, metadata(dir));
  const made = spawnSync(process.execPath, [path.join(root, 'tools/macos/licenses.mjs'), json, output], { encoding: 'utf8' });
  assert.equal(made.status, 0, made.stderr);
  const text = fs.readFileSync(output, 'utf8');
  for (const expected of ['Third-party software in Banana.app\n', '\na 1.0.0\n', 'Text of a', 'Mads Marquart', 'Steven Sheldon', 'SIL OPEN FONT LICENSE']) assert.ok(text.includes(expected), expected);
  assert.doesNotMatch(text, /BananaMusic|WebView2|apple-player/);
});

test('the Mac app asks only for places that hold music, and macOS does not end it without a word', () => {
  const keys = [...read('tools/macos/package.sh').matchAll(/<key>(NS\w+)<\/key>\n\t<(?:true\/|string>Banana finds and plays the music you keep .+\.<\/string)>/g)];
  // With NSSupportsSuddenTermination, macOS could end Banana before its last save.
  assert.deepEqual(keys.map((m) => m[1]), [
    'NSHighResolutionCapable',
    'NSDesktopFolderUsageDescription',
    'NSDocumentsFolderUsageDescription',
    'NSDownloadsFolderUsageDescription',
    'NSRemovableVolumesUsageDescription',
    'NSNetworkVolumesUsageDescription',
    'NSFileProviderDomainUsageDescription',
  ]);
  assert.equal(read('tools/macos/package.sh').match(/<key>NS/g).length, keys.length);
});

if (process.platform === 'darwin' && process.arch === 'arm64') {
  const run = (command, args, env = {}, cwd = root) => spawnSync(command, args, { encoding: 'utf8', cwd, env: { ...process.env, BANANA_SIGN_IDENTITY: '', ...env } });
  const pack = (args, env, cwd) => run('/bin/sh', [path.join(root, 'tools/macos/package.sh'), ...args], env, cwd);
  /** Banana.app is not for Macs with this processor. A program for it is refused, alone or next to one for Apple silicon. */
  const otherArch = 'x86_64';
  const refusedArch = (file, archs) => new RegExp(`^package\\.sh: Banana\\.app is only for Macs with Apple silicon, .*/${file} is ${archs}\\.$`, 'm');
  const version = /^\[workspace\.package\]\nversion = "(.+)"$/m.exec(read('Cargo.toml'))[1];
  const diskImage = `Banana-${version}-arm64.dmg`;

  /** C for a small program with a text in it, a name that only strip takes out and one name from macOS. */
  const source = (text) => `extern int optind;\nconst char text[] = ${text};\n__attribute__((used)) static int local_name;\nint main(void) { return !optind; }\n`;

  /** Compiles a small C file that has the name of a `folder` in it. */
  function compile(file, { arch = 'arm64', folder = '/Users/Shared/', options = [] } = {}) {
    fs.writeFileSync(`${file}.c`, source(`"${folder}main.rs"`));
    const cc = run('cc', ['-arch', arch, '-mmacosx-version-min=15.0', ...options, '-o', file, `${file}.c`]);
    assert.equal(cc.status, 0, cc.stderr);
    return file;
  }

  /** Moves the symbol names of a program from `compile` 4 bytes back, to where the tool that Rust strips with puts them. */
  function misalign(file) {
    const bytes = fs.readFileSync(file);
    // The load commands follow a header of 32 bytes. LC_SYMTAB, number 2, has the place of the names at 16 and their size at 20.
    let at = 32;
    while (bytes.readUInt32LE(at) !== 2) at += bytes.readUInt32LE(at + 4);
    const [start, size] = [bytes.readUInt32LE(at + 16), bytes.readUInt32LE(at + 20)];
    bytes.copyWithin(start - 4, start, start + size);
    bytes.writeUInt32LE(start - 4, at + 16);
    bytes.writeUInt32LE(size + 4, at + 20);
    fs.writeFileSync(file, bytes);
    return file;
  }

  /** A new folder with a small program that stands in for Banana. */
  function standIn(t) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'banana-app-'));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    return { dir, program: compile(path.join(dir, 'program')), out: path.join(dir, 'new apps') };
  }

  /** Puts a Banana.app with this identifier in a new folder. */
  function oldApp(folder, id) {
    fs.mkdirSync(path.join(folder, 'Banana.app/Contents'), { recursive: true });
    fs.writeFileSync(path.join(folder, 'Banana.app/Contents/Info.plist'), `<plist><dict><key>CFBundleIdentifier</key><string>${id}</string></dict></plist>`);
  }

  /** A PATH where a shell script stands in for `command`. */
  function fake(dir, command, script, rest = process.env.PATH) {
    const bin = fs.mkdtempSync(path.join(dir, 'bin-'));
    // macOS checks every new program before it runs, and that takes a while. So the stand-ins of a test are links to one program.
    const one = path.join(dir, 'stand-in');
    if (!fs.existsSync(one)) fs.writeFileSync(one, '#!/bin/sh\n. "$0.sh"\n', { mode: 0o755 });
    fs.symlinkSync(one, path.join(bin, command));
    fs.writeFileSync(path.join(bin, `${command}.sh`), script);
    return { PATH: `${bin}:${rest}` };
  }

  /** How many rows of a PNG are empty, counted from the top, and the color in the middle of the next one. */
  function topEdge(png) {
    const data = [];
    for (let at = 8; at < png.length; at += 12 + png.readUInt32BE(at)) {
      if (png.toString('latin1', at + 4, at + 8) === 'IDAT') data.push(png.subarray(at + 8, at + 8 + png.readUInt32BE(at)));
    }
    // A row starts with the number of its filter and has four bytes for each pixel.
    const row = 1 + 4 * png.readUInt32BE(16);
    const pixels = inflateSync(Buffer.concat(data));
    const empty = Math.floor(pixels.findIndex((byte, i) => byte && i % row) / row);
    const [filter, ...line] = pixels.subarray(empty * row, (empty + 1) * row);
    // The filters build on the pixels to the left and above. Above this row everything is 0.
    const left = [0, 1, 0, 0.5, 1][filter];
    for (let i = 4; i < line.length; i++) line[i] = (line[i] + Math.floor(left * line[i - 4])) % 256;
    const middle = 4 * Math.floor(line.length / 8);
    return `margin ${empty}, color ${line.slice(middle, middle + 3)}`;
  }

  /**
   * Everything in a folder: the permissions, the name and, for a file, the hash of its bytes. It doesn't follow links, as Node's
   * `recursive` does: the one in a disk image goes to every app on this Mac.
   */
  const contents = (folder, inside = '') => fs.readdirSync(path.join(folder, inside)).sort().flatMap((entry) => {
    const name = path.join(inside, entry);
    const file = path.join(folder, name);
    const stat = fs.lstatSync(file);
    const hash = stat.isFile() && createHash('sha256').update(fs.readFileSync(file)).digest('hex');
    return [[(stat.mode & 0o777).toString(8), name, hash], ...(stat.isDirectory() ? contents(folder, name) : [])];
  });

  /** Checks that the signature of an app is valid and asks macOS for no special right. */
  function checkSignature(app) {
    const signature = run('codesign', ['--verify', '--strict', '--verbose=2', app]);
    assert.equal(signature.status, 0, signature.stderr);
    assert.equal(run('codesign', ['--display', '--entitlements', '-', '--xml', app]).stdout, '');
  }

  test('package.sh makes a signed app with every icon size, and the same bytes the second time', (t) => {
    const { dir, program, out } = standIn(t);
    const app = path.join(out, 'Banana.app');
    fs.chmodSync(program, 0o644); // A download can lose the permission to run.
    const first = pack(['--binary', program, '--out', out]);
    assert.equal(first.status, 0, first.stderr);
    assert.match(first.stdout, /^The signature is temporary/m);
    assert.match(first.stderr, /^Warning: the app has no THIRD-PARTY-LICENSES\.txt/m);
    assert.doesNotMatch(first.stderr, /folder names|misaligned/); // /Users/Shared belongs to everyone.
    const files = contents(out);
    // Every account on the Mac can open the app, and only one can change it.
    assert.deepEqual(files.map(([mode, name]) => `${mode} ${name}`), [
      '755 Banana.app',
      '755 Banana.app/Contents',
      '644 Banana.app/Contents/Info.plist',
      '755 Banana.app/Contents/MacOS',
      '755 Banana.app/Contents/MacOS/Banana',
      '755 Banana.app/Contents/Resources',
      '644 Banana.app/Contents/Resources/Banana.icns',
      '644 Banana.app/Contents/Resources/LICENSE',
      '644 Banana.app/Contents/Resources/PRIVACY.md',
      '644 Banana.app/Contents/Resources/TERMS.md',
      '644 Banana.app/Contents/Resources/THIRD-PARTY-NOTICES.md',
      '755 Banana.app/Contents/_CodeSignature',
      '644 Banana.app/Contents/_CodeSignature/CodeResources',
    ]);

    // Now over an old app, with relative paths, and with legal files that only their owner can read.
    fs.writeFileSync(path.join(app, 'Contents/Resources/old.txt'), '');
    const strict = fake(dir, 'cp', 'umask 077; exec /bin/cp "$@"');
    const spacing = fake(dir, 'lipo', 'names=$(/usr/bin/lipo "$@") && printf "%s \\n" "$names"', strict.PATH);
    const second = pack(['--binary', 'program', '--out', path.basename(out)], spacing, dir);
    assert.equal(second.status, 0, second.stderr);
    assert.deepEqual(contents(out), files);

    const info = JSON.parse(run('plutil', ['-convert', 'json', '-o', '-', path.join(app, 'Contents/Info.plist')]).stdout);
    const music = (place) => `Banana finds and plays the music you keep ${place}.`;
    assert.deepEqual(info, {
      CFBundleDevelopmentRegion: 'en',
      CFBundleExecutable: 'Banana',
      CFBundleIconFile: 'Banana',
      CFBundleIdentifier: identifier,
      CFBundleInfoDictionaryVersion: '6.0',
      CFBundleName: 'Banana',
      CFBundlePackageType: 'APPL',
      CFBundleShortVersionString: version,
      CFBundleVersion: version,
      LSApplicationCategoryType: 'public.app-category.music',
      LSMinimumSystemVersion: '15.0',
      NSHighResolutionCapable: true,
      NSDesktopFolderUsageDescription: music('on your Desktop'),
      NSDocumentsFolderUsageDescription: music('in your Documents folder'),
      NSDownloadsFolderUsageDescription: music('in your Downloads folder'),
      NSRemovableVolumesUsageDescription: music('on external drives'),
      NSNetworkVolumesUsageDescription: music('on network drives'),
      NSFileProviderDomainUsageDescription: music('in iCloud Drive or another cloud folder'),
    });
    // macOS starts the app by running this file. The test doesn't, because macOS would list this app as installed.
    const packed = path.join(app, 'Contents/MacOS', info.CFBundleExecutable);
    assert.ok(fs.readFileSync(packed).includes('local_name')); // Someone else's program goes in as it is.
    checkSignature(app);

    const icons = path.join(dir, 'check.iconset');
    run('iconutil', ['-c', 'iconset', '-o', icons, path.join(app, 'Contents/Resources', `${info.CFBundleIconFile}.icns`)]);
    // Bytes 16 to 23 of a PNG are its width and height.
    const sizes = Object.fromEntries(fs.readdirSync(icons).map((name) => {
      const png = fs.readFileSync(path.join(icons, name));
      return [name, `${png.readUInt32BE(16)}x${png.readUInt32BE(20)}, ${topEdge(png)}`];
    }));
    const picture = (size) => `${size}x${size}, margin ${Math.floor(size * 100 / 1024)}, color 255,210,63`;
    assert.deepEqual(sizes, Object.fromEntries([16, 32, 128, 256, 512].flatMap((size) => [
      [`icon_${size}x${size}.png`, picture(size)],
      [`icon_${size}x${size}@2x.png`, picture(size * 2)],
    ])));
  });

  test('package.sh keeps the old app when it cannot finish the new one', (t) => {
    const { dir, program, out } = standIn(t);
    oldApp(out, identifier);
    fs.writeFileSync(path.join(out, diskImage), 'old image');
    const files = contents(out);
    const fail = (binary, command, script, { args = [], ...env } = {}) => {
      const result = pack(['--binary', binary, '--out', out, ...args], { ...env, ...fake(dir, command, script, env.PATH) });
      assert.equal(result.status, 1, command);
      assert.deepEqual(contents(out), files, command);
      return result.stderr;
    };

    // The real sips skips a picture it can't use and still ends well. This one makes only the smallest.
    assert.match(fail(program, 'sips', 'case $* in *icon_16x16.png*) exec /usr/bin/sips "$@" ;; esac'), /The icon does not have all 10 sizes/);

    for (const marker of markers) {
      const banned = compile(path.join(dir, marker), { folder: marker });
      for (const args of [[], ['--dmg']]) assert.match(fail(banned, 'codesign', '', { args }), refused(marker));
    }
    // A search that fails says nothing about the program.
    assert.match(fail(program, 'grep', 'case $* in *listenTogether*) exit 2 ;; esac; exec /usr/bin/grep "$@"'), /^package\.sh: Can't look for listenTogether in /m);

    // This codesign writes down what it is asked, and then finds the signature not valid.
    const [asked, certificate] = [path.join(dir, 'asked'), 'Developer ID Application: Nobody (TEAM)'];
    fail(program, 'codesign', `printf '%s\\n' "$@" >>'${asked}'; [ "$1" != --verify ]`, { BANANA_SIGN_IDENTITY: certificate });
    assert.deepEqual(fs.readFileSync(asked, 'utf8').trim().split('\n').map((line) => path.basename(line)),
      ['--force', '--sign', certificate, '--options', 'runtime', '--timestamp', 'Banana.app', '--verify', '--strict', 'Banana.app']);

    // By the time this mv fails, the script has moved the old app away and has a new disk image.
    // It packs a program that names someone's folder and has misaligned names. Both only bring a warning.
    const foreign = misalign(compile(path.join(dir, 'foreign'), { folder: '/Users/someone/' }));
    const imaging = fake(dir, 'hdiutil', '', fake(dir, 'diskutil', 'for file; do :; done; echo image >"$file"').PATH);
    const warnings = fail(foreign, 'mv', 'case $1 in */.banana.*/Banana.app) exit 1 ;; esac; exec /bin/mv "$@"', { args: ['--dmg'], ...imaging });
    // The new app is in and its disk image is not when someone stops the script, and then stops it again at each step of the way back.
    fail(program, 'mv', '/bin/mv "$@"; case $2 in */old.app) ;; *) kill "$PPID" ;; esac', { args: ['--dmg'], ...imaging });
    // Ctrl+C also reaches the command that runs. On the way back, no mv may stop before it has moved the app.
    const pressed = 'case $1 in */disk/Banana.app) /bin/mv "$@"; kill -INT "$PPID"; exit ;; esac; case $2 in */old.app) ;; *) kill -INT $$ ;; esac; exec /bin/mv "$@"';
    fail(program, 'mv', pressed, { args: ['--dmg'], ...imaging });
    assert.match(warnings, /^Warning: .*foreign contains folder names of the Mac that built it/m);
    assert.match(warnings, /^Warning: the symbol names in .*foreign are misaligned/m);
  });

  test('package.sh --dmg puts the app and a link to Applications in a compressed disk image', (t) => {
    const { dir, program, out } = standIn(t);
    oldApp(out, identifier);
    fs.writeFileSync(path.join(out, diskImage), 'old image');
    const made = pack(['--dmg', '--binary', program, '--out', out]);
    assert.equal(made.status, 0, made.stderr);
    const [app, image] = ['Banana.app', diskImage].map((name) => path.join(out, name));
    assert.ok(made.stdout.startsWith(`Banana ${version} (arm64): ${app}\nDisk image: ${image}\nThe signature is temporary`), made.stdout);
    assert.match(made.stderr, /Don't share this app\.$/m);
    assert.deepEqual(fs.readdirSync(out).sort(), [diskImage, 'Banana.app']);
    assert.equal(fs.statSync(image).mode & 0o777, 0o644);
    assert.equal(run('hdiutil', ['imageinfo', '-format', image]).stdout.trim(), 'UDZO');
    assert.match(run('codesign', ['--verify', image]).stderr, /not signed at all/);

    const disk = path.join(dir, 'disk');
    fs.mkdirSync(disk);
    // With -nobrowse, neither the Finder nor the person at this Mac sees the disk.
    const attached = run('hdiutil', ['attach', '-nobrowse', '-readonly', '-mountpoint', disk, image]);
    assert.equal(attached.status, 0, attached.stderr);
    try {
      assert.match(run('diskutil', ['info', '-plist', disk]).stdout, /<key>VolumeName<\/key>\s*<string>Banana<\/string>/);
      // Nothing else is on the disk, not even hidden. Only macOS itself may keep a list of changes there.
      assert.deepEqual(fs.readdirSync(disk).filter((name) => name !== '.fseventsd').sort(), ['Applications', 'Banana.app']);
      assert.equal(fs.readlinkSync(path.join(disk, 'Applications')), '/Applications');
      assert.deepEqual(contents(path.join(disk, 'Banana.app')), contents(app));
      assert.ok(contents(app).every(([mode]) => mode === '755' || mode === '644'));
      checkSignature(path.join(disk, 'Banana.app'));
    } finally {
      run('hdiutil', ['detach', '-force', disk]);
    }

    const before = fs.readFileSync(image);
    assert.equal(pack(['--binary', program, '--out', out]).status, 0);
    assert.deepEqual(fs.readFileSync(image), before, 'without --dmg the image from an earlier run stays');
  });

  test('package.sh --help names --dmg', () => assert.match(pack(['--help']).stdout, /^ {2}--dmg /m));

  test('package.sh --dmg tries again when macOS is busy, and keeps the old app and disk image when it cannot finish', (t) => {
    const { dir, program, out } = standIn(t);
    const asked = path.join(dir, 'asked');
    oldApp(out, identifier);
    fs.writeFileSync(path.join(out, diskImage), 'old image');
    let files = contents(out);
    const write = 'for file; do :; done; echo image >"$file"';
    /** Runs package.sh with these commands instead of the real ones. Gives what it asked of them, and its messages. */
    const fail = (commands, env) => {
      fs.writeFileSync(asked, '');
      const standIns = (rest, [command, script]) => fake(dir, command, `printf '%s\\n' ${command} "$@" >>'${asked}'\n${script}`, rest.PATH);
      const { PATH } = Object.entries(commands).reduce(standIns, process.env);
      const result = pack(['--binary', program, '--out', out, '--dmg'], { PATH, ...env });
      assert.equal(result.status, 1);
      assert.deepEqual(contents(out), files);
      return [fs.readFileSync(asked, 'utf8').trim().split('\n').map((line) => path.basename(line)).join(' '), result.stderr];
    };
    const diskutil = 'diskutil image create from --format UDZO --volumeName Banana disk Banana.dmg';
    const hdiutil = 'hdiutil create -srcfolder disk -volname Banana -format UDZO -ov Banana.dmg';
    const busy = 'echo "create failed - Resource busy" >&2; exit 1';

    const [gaveUp, reason] = fail({ diskutil: busy, hdiutil: busy, sleep: '' });
    assert.equal(gaveUp, [diskutil, hdiutil, 'sleep 5', diskutil, hdiutil, 'sleep 5', diskutil, hdiutil].join(' '));
    assert.match(reason, /Resource busy\npackage\.sh: macOS can't make the disk image/);

    // The second try works. Then the new app goes in, and the last step fails.
    const second = `[ "$1" != create ] || { [ "$(grep -c '^create$' '${asked}')" -gt 3 ] || exit 1; ${write}; }`;
    const lastStep = `case $* in *${diskImage}) exit 1 ;; esac; exec /bin/mv "$@"`;
    const [retried] = fail({ diskutil: 'exit 1', hdiutil: second, sleep: '', mv: lastStep });
    assert.match(retried, new RegExp(`^${[diskutil, hdiutil, 'sleep 5', diskutil, hdiutil, 'hdiutil verify -quiet Banana.dmg', 'mv '].join(' ')}`));

    // This image is signed and no disk image at all. Only the real hdiutil notices.
    const certificate = 'Developer ID Application: Nobody (TEAM)';
    const [signed, damaged] = fail({ diskutil: write, codesign: '' }, { BANANA_SIGN_IDENTITY: certificate });
    assert.ok(signed.endsWith(`${diskutil} codesign --sign ${certificate} --timestamp --identifier ${identifier}.dmg Banana.dmg codesign --verify --strict Banana.dmg`), signed);
    assert.match(damaged, /The disk image is damaged/);

    // With no old app in the folder, the new one doesn't stay behind either.
    fs.rmSync(path.join(out, 'Banana.app'), { recursive: true });
    files = contents(out);
    fail({ diskutil: write, hdiutil: '', mv: lastStep });
  });

  test('package.sh says what is wrong and leaves nothing behind', (t) => {
    const { dir, program, out } = standIn(t);
    const [other, both, object, library, archive] = ['other', 'both', 'part.o', 'library.dylib', 'library.a'].map((name) => path.join(dir, name));
    compile(other, { arch: otherArch });
    assert.equal(run('lipo', ['-create', '-output', both, program, other]).status, 0);
    compile(object, { options: ['-c'] });
    compile(library, { options: ['-dynamiclib'] });
    assert.equal(run('ar', ['rcs', archive, object]).status, 0);
    const locked = path.join(dir, 'locked');
    fs.mkdirSync(locked, { mode: 0o555 });
    const [taken, bare, folder] = ['taken', 'bare', 'folder'].map((name) => path.join(dir, name));
    oldApp(taken, `${identifier}.other`);
    fs.mkdirSync(path.join(bare, 'Banana.app'), { recursive: true });
    fs.mkdirSync(path.join(folder, diskImage), { recursive: true });
    const theirs = contents(taken);
    const system = '/usr/bin:/bin:/usr/sbin:/sbin';
    for (const [args, message, env] of [
      [['--binary', path.join(dir, 'missing'), '--out', out], /There is no program at .*missing/],
      [['--binary', path.join(dir, 'program.c'), '--out', out], /program\.c is not a macOS program/],
      [['--binary', other, '--out', out], refusedArch('other', otherArch)],
      [['--binary', both, '--out', out], refusedArch('both', `.*${otherArch}.*`)],
      [['--binary', program, '--out', out], /^package\.sh: Banana\.app can only be built on a Mac with Apple silicon\. .* put "arch -arm64" in front of the command\.$/m, fake(dir, 'uname', '[ "$1" = -s ] && echo Darwin || echo another')],
      [['--binary', object, '--out', out], /part\.o is not a finished program/],
      [['--binary', library, '--out', out], /library\.dylib is not a finished program/],
      [['--binary', archive, '--out', out], /library\.a is not a finished program/],
      [['--binary', program, '--out', out], /Can't tell which macOS .*program needs/, fake(dir, 'vtool', 'exit 1')],
      [['--binary', program, '--out', out], /program needs macOS 15\.1, but Banana\.app has to open on macOS 15\.0/, fake(dir, 'vtool', 'echo "  version 15.1"')],
      [['--binary', program, '--out', locked], /Can't write to the folder .*locked/],
      [['--binary', program, '--out', taken], /Banana\.app is a different app/],
      [['--binary', program, '--out', bare], /Banana\.app is a different app/],
      [['--binary', program, '--out', folder, '--dmg'], /-arm64\.dmg is a folder/],
      [['--out', out], /cargo is not on the PATH/, { PATH: system }],
      [['--out', out], /node is not on the PATH/, fake(dir, 'cargo', 'exit 1', system)],
      [['--binary'], /--binary needs a file/],
      [['--bin', program], /Unknown option: --bin/],
    ]) {
      const result = pack(args, env);
      assert.equal(result.status, 1, args.join(' '));
      assert.match(result.stderr, message);
    }
    assert.deepEqual(contents(taken), theirs);
    assert.deepEqual([out, locked, bare, folder, path.join(folder, diskImage)].map((place) => fs.readdirSync(place)), [[], [], ['Banana.app'], [diskImage], []]);
  });

  test('package.sh builds for the oldest macOS in Info.plist and keeps the folders of this Mac out of the program', (t) => {
    const { dir, out } = standIn(t);
    const [target, library] = ['target', '.cargo/library.c'].map((name) => path.join(dir, name));
    fs.mkdirSync(path.dirname(library));
    fs.writeFileSync(path.join(dir, 'metadata.json'), metadata(dir));
    // Stands in for cargo: writes down what it was asked and compiles C from Cargo's folder, as the real one does for Opus. With -g, the
    // linker puts the folder of library.o among the symbol names, as it does with the folder of Rust's standard library.
    const cargo = fake(dir, 'cargo', `printf '%s\\n' "$*" "$CARGO_ENCODED_RUSTFLAGS" "$CARGO_PROFILE_RELEASE_STRIP" >"${dir}/asked-$1"
[ "$1" != metadata ] || exec cat '${dir}/metadata.json'
[ -z "$ELSEWHERE" ] || exit 0
mkdir -p '${target}/release'
cc -g $CPPFLAGS -c -o '${dir}/library.o' '${library}'
cc -o '${target}/release/banana' '${dir}/library.o'`);
    const build = (text, env) => {
      fs.writeFileSync(library, source(text));
      return pack(['--out', out], { HOME: dir, CARGO_HOME: '', CARGO_TARGET_DIR: target, ...cargo, ...env });
    };

    const built = build('__FILE__');
    assert.equal(built.status, 0, built.stderr);
    checkSignature(path.join(out, 'Banana.app'));
    const names = (program) => ['/cargo/library.c', '_main', 'local_name', dir].filter((name) => fs.readFileSync(program).includes(name));
    assert.deepEqual(names(path.join(target, 'release/banana')), ['/cargo/library.c', '_main', 'local_name', dir]);
    assert.deepEqual(names(path.join(out, 'Banana.app/Contents/MacOS/Banana')), ['/cargo/library.c', '_main']);
    const [command, flags, strip] = fs.readFileSync(path.join(dir, 'asked-build'), 'utf8').split('\n');
    assert.equal(command, `build -p banana-desktop --release --locked --bin banana --target-dir ${target}`);
    assert.deepEqual(flags.split('\x1f'), [[path.dirname(library), '/cargo'], [fs.realpathSync(root), '/banana'], [target, '/banana/target']]
      .map(([from, to]) => `--remap-path-prefix=${from}=${to}`));
    // Without this, macOS 27 refuses to load parts of the compiler and the real build stops. Banana's own symbol names would be misaligned too.
    assert.equal(strip, 'none');
    assert.match(fs.readFileSync(path.join(dir, 'asked-metadata'), 'utf8'), /^metadata --format-version 1 --locked --filter-platform host-tuple\n/);
    const resources = path.join(out, 'Banana.app/Contents/Resources');
    assert.deepEqual(fs.readdirSync(resources).sort(), ['Banana.icns', ...legal].sort());
    assert.match(fs.readFileSync(path.join(resources, 'THIRD-PARTY-LICENSES.txt'), 'utf8'), /^Third-party software in Banana\.app\n[^]*Text of a/);
    assert.doesNotMatch(built.stderr, /Warning/);

    fs.rmSync(path.join(dir, 'a/LICENSE'));
    const files = contents(path.join(out, 'Banana.app'));
    const unlicensed = build('__FILE__');
    assert.equal(unlicensed.status, 1);
    assert.match(unlicensed.stderr, /a 1\.0\.0 \(MIT\) ships no licence text/);
    assert.deepEqual(contents(path.join(out, 'Banana.app')), files);

    // Cargo settings can put the program in another folder. The one from an earlier build must not pass for it.
    const elsewhere = build('__FILE__', { ELSEWHERE: 'yes' });
    assert.equal(elsewhere.status, 1);
    assert.match(elsewhere.stderr, /There is no program at .*release\/banana/);

    fs.rmSync(out, { recursive: true });
    const misaligned = misalign(compile(path.join(dir, 'misaligned')));
    for (const [text, message, env] of [
      [`"${dir}/main.rs"`, /^package\.sh: The program contains folder names of the Mac that built it/m],
      ['"/Users/someone/main.rs"', /^package\.sh: The program contains folder names of the Mac that built it/m],
      ...markers.map((marker) => [`"${marker}"`, refused(marker)]),
      ['__FILE__', refusedArch('release/banana', otherArch), fake(dir, 'lipo', `echo ${otherArch}`, cargo.PATH)],
      ['__FILE__', /^package\.sh: The symbol names in the program are misaligned/m, fake(dir, 'xcrun', `cp '${misaligned}' "$3"`, cargo.PATH)],
      ['__FILE__', /^package\.sh: The symbol names in the program are misaligned/m, fake(dir, 'otool', '[ "$1" = -hv ] && exec /usr/bin/otool "$@"', cargo.PATH)],
    ]) {
      const result = build(text, env);
      assert.equal(result.status, 1);
      assert.match(result.stderr, message);
      assert.deepEqual(fs.readdirSync(out), []);
    }
  });
}
