// Collects the licence texts of everything built into Banana (BananaMusic.exe), for the installer.
//   cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc --features <those in package.ps1> > <json>
//   node tools/windows/licenses.mjs <json> <output>
// Electron brings its own texts (apple-player/LICENSE and LICENSES.chromium.html).
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const LICENSE_NAME = /^(licen[sc]es?|copying|notice|unlicense|copyright)([.-].*)?$/i;

/** The page's fonts, which every build has. */
export const FONTS = [
  { name: 'Inter', license: 'OFL-1.1', source: 'https://github.com/rsms/inter', files: ['ui/fonts/OFL-Inter.txt'] },
  { name: 'Space Grotesk', license: 'OFL-1.1', source: 'https://github.com/floriankarsten/space-grotesk', files: ['ui/fonts/OFL-SpaceGrotesk.txt'] },
];

/** Parts that are not crates, or crates published without the text their licence asks for. */
const EXTRA = [
  { name: 'webview2-com, webview2-com-sys, webview2-com-macros', license: 'MIT', source: 'https://github.com/wravery/webview2-rs', files: ['tools/windows/licenses/webview2-rs.txt'] },
  { name: 'Microsoft WebView2 loader', license: 'BSD-3-Clause', source: 'https://www.nuget.org/packages/Microsoft.Web.WebView2', files: ['tools/windows/licenses/webview2-loader.txt'] },
  ...FONTS,
];

/** A published crate that Banana carries a changed copy of, under vendor/. */
const changed = (p) => !p.source && path.basename(path.dirname(path.dirname(p.manifest_path))) === 'vendor';

/** The published crates that `start` links, following normal dependencies only. */
export function linkedCrates(metadata, start) {
  const packages = new Map(metadata.packages.map((p) => [p.id, p]));
  const nodes = new Map(metadata.resolve.nodes.map((n) => [n.id, n]));
  const seen = new Set();
  const queue = [metadata.packages.find((p) => p.name === start && !p.source).id];
  while (queue.length) {
    const id = queue.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    for (const dep of nodes.get(id).deps) if (dep.dep_kinds.some((k) => k.kind === null)) queue.push(dep.pkg);
  }
  return [...seen].map((id) => packages.get(id)).filter((p) => p.source || changed(p)).sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

function textsIn(folder) {
  const out = [];
  for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
    if (!LICENSE_NAME.test(entry.name)) continue;
    const full = path.join(folder, entry.name);
    if (entry.isFile()) out.push(full);
    else if (entry.isDirectory()) out.push(...fs.readdirSync(full).map((f) => path.join(full, f)).filter((f) => fs.statSync(f).isFile()));
  }
  return out.sort();
}

/** `extra` has the parts that `metadata` doesn't name, and the crates in it that ship no licence text. */
export function collect(metadata, start, extra = EXTRA) {
  const covered = new Set(extra.flatMap((e) => e.name.split(', ')));
  const parts = extra.map((e) => ({ ...e, files: e.files.map((f) => path.join(root, f)) }));
  for (const crate of linkedCrates(metadata, start)) {
    if (covered.has(crate.name)) continue;
    const source = changed(crate)
      ? `https://github.com/banana-music/banana/tree/main/vendor/${crate.name}`
      : `https://crates.io/crates/${crate.name}/${crate.version}`;
    const files = textsIn(path.dirname(crate.manifest_path));
    if (!files.length) {
      // Banana's own LICENSE file is the Apache text, so a crate that offers Apache-2.0 is covered by it.
      if (!/(^|OR )Apache-2\.0( OR|$)/.test(crate.license || '')) throw new Error(`${crate.name} ${crate.version} (${crate.license}) ships no licence text. Add it to EXTRA.`);
      files.push(path.join(root, 'LICENSE'));
    }
    parts.push({ name: `${crate.name} ${crate.version}${changed(crate) ? ' (changed)' : ''}`, license: crate.license || 'see the text', source, files });
  }
  return parts;
}

/** One entry per part, and every distinct text once. */
export function render(parts, program = 'BananaMusic.exe', note = 'The Apple Music helper has its own notices in the apple-player folder.\n') {
  const texts = new Map();
  const entries = parts.map((part) => {
    const numbers = part.files.map((file) => {
      const text = fs.readFileSync(file, 'utf8').replace(/\r\n?/g, '\n').trim();
      if (!texts.has(text)) texts.set(text, texts.size + 1);
      return texts.get(text);
    });
    return `${part.name}\n  Licence: ${part.license}\n  Source: ${part.source}\n  Text: ${[...new Set(numbers)].join(', ')}\n`;
  });
  return [
    `Third-party software in ${program}\n`,
    `Banana uses these parts unmodified, except those marked as changed. The numbers point to the texts below. The Rust standard library is included under Apache-2.0.\n${note}`,
    ...entries,
    ...[...texts].map(([text, n]) => `${'='.repeat(80)}\nText ${n}\n${'='.repeat(80)}\n\n${text}\n`),
  ].join('\n');
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [input, output] = process.argv.slice(2);
  const parts = collect(JSON.parse(fs.readFileSync(input, 'utf8').replace(/^\uFEFF/, '')), 'banana-desktop');
  fs.writeFileSync(output, render(parts));
  console.log(`licences: ${parts.length} parts`);
}
