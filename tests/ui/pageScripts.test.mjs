// The page scripts the desktop app adds (crates/banana-desktop/assets) reach into Banana's own page modules by name. Their
// tests hand them stand-ins, so here every module and name they use is looked up in the real ones: after a rename the
// script would break in the app while those tests still pass.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { installEnv } from './env.mjs';

installEnv();

// `Promise.all([import(a), import(b)]).then(([x, y]) => …)`: which module each name stands for.
const LOADER = /Promise\.all\(\[([^\]]*?import\([^\]]*?)\]\)\s*\.then\(\(\[([^\]]+)\]\)/g;
const IMPORT = /import\("(\/js\/[^"]+)"\)/g;

/* Every [module, name] the script reads. `bare` are module names the script also uses without `m.` in front. */
function uses(source, bare) {
 const modules = new Map(), found = new Map();
 const use = (path, name) => found.set(path + ' ' + name, [path, name]);
 for (const [, imports, names] of source.matchAll(LOADER)) {
  const paths = [...imports.matchAll(IMPORT)].map(x => x[1]);
  names.split(',').forEach((name, i) => modules.set(name.trim(), paths[i]));
 }
 for (const [alias, path] of modules) {
  const before = bare.includes(alias) ? '(?<![\\w./])(?:[mM]\\.)?' : '(?<![\\w.])[mM]\\.';
  for (const [, name] of source.matchAll(new RegExp(before + alias + '\\.([A-Za-z_]\\w*)', 'g'))) use(path, name);
  for (const [, names] of source.matchAll(new RegExp('const \\{([^}]*)\\} = [mM]\\.' + alias + '\\b', 'g'))) {
   for (const name of names.split(',')) use(path, name.trim());
  }
 }
 // `import(a).then((m) => m.name(…))`
 for (const [, path, name] of source.matchAll(/import\("(\/js\/[^"]+)"\)\.then\(\(m\) => m\.(\w+)/g)) use(path, name);
 return { paths: [...source.matchAll(IMPORT)].map(x => x[1]), found: [...found.values()] };
}

for (const [script, bare, atLeast] of [['account/account.js', ['state', 'actions'], 20], ['listen/panel.js', [], 8]]) {
 test(script + ' only uses modules and names the page has', async () => {
  const source = readFileSync(new URL('../../crates/banana-desktop/assets/' + script, import.meta.url), 'utf8');
  const { paths, found } = uses(source, bare);
  // The script changed how it loads or names things when this finds little: then the patterns above need the new way.
  assert.ok(found.length >= atLeast, 'found only ' + found.length);
  for (const path of paths) await import('../../ui' + path);
  if (process.env.SHOW) console.log(found.map(x => x.join(' ')).join("\n"));
  const missing = [];
  for (const [path, name] of found) if (!(name in await import('../../ui' + path))) missing.push(path + ' ' + name);
  assert.deepEqual(missing, []);
 });
}
