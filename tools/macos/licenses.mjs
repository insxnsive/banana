// Collects the licence texts of everything built into Banana.app, as tools/windows/licenses.mjs does for the installer.
//   cargo metadata --format-version 1 --locked --filter-platform host-tuple > <json>
//   node tools/macos/licenses.mjs <json> <output>
import fs from 'node:fs';
import { FONTS, collect, render } from '../windows/licenses.mjs';

const EXTRA = [
  { name: 'objc2, objc2-encode, objc2-foundation, block2', license: 'MIT', source: 'https://github.com/madsmtm/objc2', files: ['tools/macos/licenses/objc2.txt'] },
  { name: 'malloc_buf', license: 'MIT', source: 'https://github.com/SSheldon/malloc_buf', files: ['tools/macos/licenses/malloc_buf.txt'] },
  // These two name their licence and have its text nowhere. This one comes from objc, a crate of the same author.
  { name: 'block, dispatch', license: 'MIT', source: 'https://github.com/SSheldon/rust-block, https://github.com/SSheldon/rust-dispatch', files: ['tools/macos/licenses/objc.txt'] },
  ...FONTS,
];

const [input, output] = process.argv.slice(2);
const parts = collect(JSON.parse(fs.readFileSync(input, 'utf8')), 'banana-desktop', EXTRA);
fs.writeFileSync(output, render(parts, 'Banana.app', ''));
console.log(`licences: ${parts.length} parts`);
