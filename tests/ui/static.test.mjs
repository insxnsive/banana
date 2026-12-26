// Static rules for the shipped page files under ui/. The desktop serves them with
// script-src 'self' and style-src 'self', so nothing inline may appear, and the page never
// changes its own URL (the desktop only accepts the root of its own origin, UI_ORIGIN in
// crates/banana-ipc/src/bridge.rs).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, existsSync } from 'node:fs';
import { join, dirname, extname, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const UI = resolve(dirname(fileURLToPath(import.meta.url)), '../../ui');
const files = [];
(function walk(d) { for (const e of readdirSync(d, { withFileTypes: true })) { const p = join(d, e.name); if (e.isDirectory()) walk(p); else files.push(p); } })(UI);
const rel = p => relative(UI, p).split(sep).join('/');
const text = files.filter(p => ['.html', '.js', '.css'].includes(extname(p))).map(p => [rel(p), readFileSync(p, 'utf8')]);

const BANNED = [
  [/\bstyle\s*=/i, 'style attribute'],
  [/<style\b/i, '<style> element'],
  [/\son[a-z]+\s*=/i, 'inline event handler'],
  [/javascript:/i, 'javascript: URL'],
  [/setAttribute\(\s*['"`]style['"`]/, "setAttribute('style')"],
  [/\beval\s*\(/, 'eval'],
  [/\bnew\s+Function\b/, 'new Function'],
  [/\bimport\s*\(/, 'dynamic import'],
  [/\bset(?:Timeout|Interval)\(\s*['"`]/, 'string timer'],
  [/\b(?:pushState|replaceState)\b/, 'History API'],
  [/\blocation\s*(?:\.\s*(?:hash|href|assign|replace|search|pathname|reload)\b|=)/, 'location write'],
  [/document\.write/, 'document.write'],
  [/<(?:iframe|object|embed|base)\b/i, 'embedding element']
];

test('the page files contain no inline code, style attributes or navigation', () => {
  assert.ok(text.length > 30, 'page files found');
  const hits = [];
  for (const [name, src] of text) for (const [re, what] of BANNED) { const m = re.exec(src); if (m) hits.push(name + ': ' + what + ' near "' + src.slice(Math.max(0, m.index - 30), m.index + 30) + '"'); }
  assert.deepEqual(hits, []);
});

test('index.html loads one module script and only local stylesheets, with no CSP meta tag', () => {
  const html = readFileSync(join(UI, 'index.html'), 'utf8');
  assert.deepEqual(html.match(/<script\b[^>]*>/g), ['<script type="module" src="/js/main.js">']);
  assert.match(html, /<script type="module" src="\/js\/main\.js"><\/script>/, 'the module script has no inline body');
  assert.equal(text.filter(([n, s]) => n !== 'index.html' && /<script\b/i.test(s)).length, 0, 'no other file builds a script tag');
  assert.doesNotMatch(html, /http-equiv/i, 'the desktop CSP header is the only policy');
  const links = [...html.matchAll(/<link\b([^>]*)>/g)].map(m => m[1]);
  assert.ok(links.length >= 1);
  const preloaded = [];
  for (const l of links) {
    const href = /href="([^"]+)"/.exec(l)[1];
    assert.match(l, /^ rel="(stylesheet" href="\/styles\/[a-z-]+\.css|modulepreload" href="\/js\/[a-zA-Z/]+\.js)"$/, l);
    assert.ok(existsSync(join(UI, href)), href + ' exists');
    if (l.includes('modulepreload')) preloaded.push(href);
  }
  assert.ok(existsSync(join(UI, 'js/main.js')));
  // The whole module graph is preloaded so it loads in parallel; the entry comes from the script tag.
  const modules = text.filter(([n]) => n.endsWith('.js') && n !== 'js/main.js').map(([n]) => '/' + n).sort();
  assert.deepEqual(preloaded.slice().sort(), modules);
  assert.equal(new Set(preloaded).size, preloaded.length, 'no duplicate preloads');
});

test('only host.js talks to the desktop bridge', () => {
  const users = text.filter(([n, s]) => n.endsWith('.js') && /window\s*\.\s*banana\b|\bwindow\s*\[\s*['"]banana/.test(s)).map(([n]) => n);
  assert.deepEqual(users, ['js/host.js']);
});

test('the shell stays hidden until main.js has built the page, with a timed fallback', () => {
  const layout = readFileSync(join(UI, 'styles/layout.css'), 'utf8');
  assert.match(layout, /html:not\(\.ready\) #app\{visibility:hidden;animation:boot-reveal 0s 3s forwards!important\}/);
  assert.match(layout, /@keyframes boot-reveal\{to\{visibility:visible\}\}/);
  const main = readFileSync(join(UI, 'js/main.js'), 'utf8');
  assert.match(main, /\} finally \{\n[^\n]*\n document\.documentElement\.classList\.add\('ready'\);\n\}\n$/, 'ready is set last, even if starting fails');
});

test('every import is a static relative path to a page module that exists', () => {
  for (const [name, src] of text.filter(([n]) => n.endsWith('.js'))) {
    assert.ok(name.startsWith('js/'), name + ' lives under js/');
    for (const line of src.split('\n').filter(l => /^\s*(import|export\s+\{[^}]*\}\s+from|export\s+\*)\b/.test(l))) {
      const m = /^import \{[\w$, ]+\} from '(\.\.?\/[\w./-]+\.js)';$/.exec(line);
      assert.ok(m, name + ': unexpected import form: ' + line);
      const target = resolve(dirname(join(UI, name)), m[1]);
      assert.ok(target.startsWith(join(UI, 'js') + sep) && existsSync(target), name + ': ' + m[1] + ' resolves inside ui/js');
    }
  }
});

test('stylesheets only load the bundled fonts, the GTA logo mask and the Christmas pictures, by absolute path', () => {
  for (const [name, src] of text.filter(([n]) => n.endsWith('.css'))) {
    for (const m of src.matchAll(/url\(([^)]*)\)/g)) {
      assert.match(m[1], /^\/(fonts\/[a-z-]+\.woff2|img\/gta-logo-mask\.svg|img\/christmas-(?:snow|snow-edge|holly)\.svg)$/, name + ': ' + m[1]);
      assert.ok(existsSync(join(UI, m[1])), m[1] + ' exists');
    }
    assert.doesNotMatch(src, /@import/, name + ': no @import');
  }
});

test('only the expected kinds of files ship under ui/', () => {
  const odd = files.map(rel).filter(n => !/^(index\.html|js\/.+\.js|styles\/[a-z-]+\.css|fonts\/[a-z-]+\.woff2|fonts\/OFL-[A-Za-z]+\.txt|img\/soundcloud-logo-(?:white|black)\.png|img\/gta-logo(?:-mask)?\.svg|img\/christmas-(?:snow|snow-edge|holly)\.svg)$/.test(n));
  assert.deepEqual(odd, []);
  // The Christmas theme's snow and holly are plain shapes with no script or link in them.
  for (const name of ['snow', 'snow-edge', 'holly']) assert.doesNotMatch(readFileSync(join(UI, 'img/christmas-' + name + '.svg'), 'utf8'), /<script|href|url\(|on[a-z]+=/i, name);
  // Besides the GTA VI and Christmas pictures, the only images are SoundCloud's own attribution logos, unaltered PNGs, used where its items show.
  for (const name of ['white', 'black']) {
    const png = readFileSync(join(UI, 'img/soundcloud-logo-' + name + '.png'));
    assert.equal(png.subarray(0, 8).toString('hex'), '89504e470d0a1a0a', name + ' logo is a PNG');
    assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], [200, 24], name + ' logo is the large official asset');
  }
  assert.ok(!existsSync(join(UI, 'banana.html')), 'the single-file page is gone');
});
