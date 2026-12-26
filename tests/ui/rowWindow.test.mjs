import {test} from 'node:test';
import assert from 'node:assert/strict';
import {installEnv, localId, localLibrary} from './env.mjs';

const env = installEnv();
const {BLOCK, LONG, forgetRows, listOf, rowDepths, rowElement, rowEntry, tableRows, useRowDepths} = await import('../../ui/js/logic/rowWindow.js');
const {Lib, S, loadLibrary, song, store} = await import('../../ui/js/state.js');
const {ctxs, trackTable} = await import('../../ui/js/views/shared.js');
const {viewAlbum} = await import('../../ui/js/views/album.js');
const selection = await import('../../ui/js/selection.js');
const batch = await import('../../ui/js/batch.js');
const {rowTypeAheadKey} = await import('../../ui/js/listActions.js');
const {normalizeListValue, typeAhead} = await import('../../ui/js/logic/listTools.js');
const {LIST_PAGE, listTargetIndex} = await import('../../ui/js/shortcuts.js');
const {initListRows, rowsDrawn, settleRows} = await import('../../ui/js/listRows.js');
const {dropTrack} = await import('../../ui/js/reorder.js');
const {setRoute} = await import('../../ui/js/router.js');
const {AB, purgeLeftSongs, purgeSongs} = await import('../../ui/js/browse/collections.js');
const {appendAppleRows, appleTableHtml} = await import('../../ui/js/views/appleBrowse.js');

// Keep the rows used for long jumps and drops in the fixture when the drawing threshold changes.
const TOTAL = 1010, ROW = 64;
loadLibrary(localLibrary([{id: 'al.long', size: TOTAL}]));
const ids = Array.from({length: TOTAL}, (_, i) => localId(i + 1));
const rowsIn = html => [...html.matchAll(/<tr[^>]* data-song="[^"]+" data-i="(\d+)"/g)].map(m => +m[1]);
const blocksIn = html => [...html.matchAll(/<tbody data-block="(\d+)">/g)].map(m => +m[1]);
const table = (list = ids, opts = {}) => trackTable(list, {key: 'library', ids: list, src: null}, {label: 'Library', ...opts});
const held = () => listOf({dataset: {long: '', ctx: 'library'}});

/* ---------- A page with one long table ----------
   Rows have the height and place the real page gives them, so scrolling and focus can be followed. */
const main = env.el('#main'), view = env.el('#view');
main.scrollTop = 0; main.handlers = [];
main.addEventListener = (type, f) => { if (type === 'scroll') main.handlers.push(f); };
main.getBoundingClientRect = () => ({top: 0, bottom: 900, left: 0, right: 1000});
globalThis.ResizeObserver = class { observe() {} };
globalThis.innerHeight = 900;
const kebab = {playlistIndex: 'data-playlist-index', unavailable: 'data-unavailable', song: 'data-song', i: 'data-i', ai: 'data-ai', fk: 'data-fk'};
function show(html, long = listOf({dataset: {long: '', ctx: html.match(/data-ctx="([^"]+)"/)[1]}})) {
 const list = {dataset: {long: '', ctx: long.ctx}, tBodies: []};
 const body = html => {
  const part = html.slice(html.indexOf('<tbody'));
  const b = {dataset: {block: part.match(/data-block="(\d+)"/)[1]}, style: {getPropertyValue: () => '', setProperty: (k, v) => { b[k] = parseFloat(v); }}, remove() { list.tBodies.splice(list.tBodies.indexOf(b), 1); }};
  const rowsOf = html => [...html.matchAll(/<tr[^>]*>/g)].map(([tag]) => {
   const marks = new Set(), dataset = {};
   for (const [k, a] of Object.entries(kebab)) { const m = tag.match(new RegExp(' ' + a + '="([^"]*)"')); if (m) dataset[k] = m[1]; }
   const row = {
    tag, dataset, marks, parentElement: b, tagName: 'TR',
    classList: {toggle: (c, on) => { if (on) marks.add(c); else marks.delete(c); }, contains: c => marks.has(c), add: c => marks.add(c), remove: c => marks.delete(c)},
    setAttribute() {}, removeAttribute() {}, querySelector: () => null, matches: sel => sel === '.tt tbody tr',
    closest: sel => /tr/.test(sel) ? row : /table|\.tt/.test(sel) ? list : null,
    getBoundingClientRect: () => { const top = place(row); return {top, bottom: top + ROW}; },
    focus: () => { document.activeElement = row; const top = place(row); if (top < 0 || top + ROW > 900) scroll(main.scrollTop + top - 400); }
   };
   return row;
  });
  b.rows = rowsOf(part);
  b.closest = () => list;
  b.children = b.rows;
  b.insertAdjacentHTML = (where, h) => { if (where === 'beforeend') b.rows.push(...rowsOf(h)); else add(list.tBodies.indexOf(b) + 1, h); };
  Object.defineProperty(b, 'nextElementSibling', {get: () => list.tBodies[list.tBodies.indexOf(b) + 1]});
  return b;
 };
 const add = (at, h) => list.tBodies.splice(at, 0, ...h.split('</tbody>').filter(p => p.includes('<tbody')).map(body));
 // The place of a row from the gaps and rows before it, as the page lays it out.
 const place = row => {
  let y = 200 - main.scrollTop;
  for (const b of list.tBodies) { y += b['--gap'] || 0; for (const r of b.rows) { if (r === row) return y; y += ROW; } y += b['--rest'] || 0; }
  throw new Error('the row left the page');
 };
 list.tHead = {getBoundingClientRect: () => ({bottom: 200 - main.scrollTop}), insertAdjacentHTML: (_, h) => add(0, h), get nextElementSibling() { return list.tBodies[0]; }};
 const drawn = () => list.tBodies.flatMap(b => b.rows);
 list.querySelectorAll = sel => /expanded/.test(sel) ? [] : drawn();
 list.querySelector = sel => drawn().find(r => r.dataset.i === sel.match(/data-i="(\d+)"/)?.[1]) || null;
 list.contains = el => drawn().includes(el);
 view.querySelectorAll = sel => /data-song/.test(sel) ? drawn() : [];
 document.querySelectorAll = sel => sel.includes('data-long') ? [list] : [];
 document.activeElement = null;
 add(0, html);
 const scroll = y => { main.scrollTop = Math.max(0, y); for (const f of main.handlers) f(); };
 main.scrollTop = 0; settleRows(true);
 const rows = () => drawn().map(r => +r.dataset.i);
 const height = () => list.tBodies.reduce((h, b) => h + b['--gap'] + b.rows.length * ROW + b['--rest'], 0);
 return {list, long, drawn, rows, scroll, height, place, row: i => list.querySelector('data-i="' + i + '"')};
}
initListRows();

test('a short list is all there; a long one has the rows near the window, while the rest of the page knows every row', () => {
 const short = table(ids.slice(0, LONG));
 assert.equal(rowsIn(short).length, LONG);
 assert.doesNotMatch(short, /data-long|aria-row|data-block/);
 assert.equal(held(), null);
 assert.equal(rowsIn(table(ids.slice(0, LONG + 1))).length, BLOCK * 3);
 assert.equal(held().total, LONG + 1);
 const html = table();
 assert.deepEqual(rowsIn(html), Array.from({length: BLOCK * 3}, (_, i) => i));
 assert.equal(ctxs.get('library').ids.length, TOTAL, 'Play covers every song');
 assert.equal(held().rows.length, TOTAL);
 assert.deepEqual({...held().rows[TOTAL - 1].dataset}, {song: ids[TOTAL - 1], i: String(TOTAL - 1)});
 // A screen reader counts the header as the first row.
 assert.match(html, new RegExp('aria-rowcount="' + (TOTAL + 1) + '"'));
 assert.match(html, /<thead><tr aria-rowindex="1">/);
 assert.match(html, /<tr aria-rowindex="2"[^>]* data-i="0"/);
});

test('the jump by letters reads the same words as the row shows', () => {
 const [a, b, c] = [song(ids[0]), song(ids[1]), song(ids[2])];
 Object.assign(a, {title: 'Ünder  the Bridge', service: 'spotify'});
 Object.assign(b, {unplayable: 'opusSurround', performer: 'Guest'}); c.sc = {link: 'https://soundcloud.com/x/y'};
 try {
  for (const opts of [{serviceLogos: true, unavailable: [a.id]}, {covers: false}]) {
   const html = table(ids, opts), text = h => h?.replace(/<[^>]*>/g, '') ?? '';
   html.match(/<tr aria-rowindex="\d+" .*?<\/tr>/g).slice(0, 4).forEach((row, i) => {
    const title = text(row.match(/<div class="tl ellipsis">(.*?)<\/div>/)[1]), artist = text(row.match(/<div class="ar [a-z]+">(.*?)<\/div>/)?.[1]);
    assert.equal(held().labels[i], normalizeListValue(title + ' ' + artist));
    assert.equal(held().rows[i].dataset.unavailable === 'true', row.includes('data-unavailable="true"'));
   });
  }
 } finally { loadLibrary(localLibrary([{id: 'al.long', size: TOTAL}])); }
});

test('a long list goes when its page is left', () => {
 const p = show(table());
 assert.equal(listOf(p.list), p.long);
 assert.equal(held().rows.length, TOTAL);
 settleRows(true);
 assert.ok(held(), 'a redraw keeps it');
 document.querySelectorAll = () => [];
 settleRows(false);
 assert.equal(held(), null);
});

test('a redraw has the same rows, Back finds them again and a forgotten list starts over', () => {
 table();
 held().setDrawn([20, 21]);
 assert.deepEqual(blocksIn(table()), [20, 21]);
 const saved = rowDepths();
 useRowDepths();
 assert.deepEqual(blocksIn(table()), [0, 1, 2], 'a page opened anew');
 useRowDepths(saved);
 assert.deepEqual(blocksIn(table()), [20, 21]);
 assert.deepEqual(blocksIn(table(ids.slice(0, BLOCK * 21 - 5))), [20], 'a list that got shorter');
 forgetRows('library');
 assert.deepEqual(blocksIn(table()), [0, 1, 2]);
});

test('scrolling draws what comes near and drops what is far, and the list never changes its height or a row its place', () => {
 forgetRows('library');
 const p = show(table());
 const full = TOTAL * ROW;
 assert.equal(p.height(), full);
 for (const y of [0, 900, 5000, 5100, 40000, 39000, full, 300]) {
  p.scroll(y);
  const near = p.drawn().filter(r => p.place(r) < 900 + 1900 && p.place(r) > -1900).map(r => +r.dataset.i);
  const first = Math.max(0, Math.ceil((y - 200 - 1900) / ROW)), last = Math.min(TOTAL - 1, Math.floor((y - 200 + 900 + 1900) / ROW) - 1);
  assert.ok(near.includes(first) && near.includes(last) || first > last, 'rows ' + first + ' to ' + last + ' at ' + y);
  assert.ok(p.rows().length <= 200, p.rows().length + ' rows at ' + y);
  assert.equal(p.height(), full);
  for (const r of p.drawn()) assert.equal(p.place(r), 200 - y + r.dataset.i * ROW);
  assert.deepEqual(p.rows(), p.rows().slice().sort((a, b) => a - b));
 }
 // The stripes follow :nth-child(odd), so each block starts with an even row.
 assert.equal(BLOCK % 2, 0);
 // Going back and forth a little draws nothing new.
 p.scroll(20000); let fresh = 0; const count = () => { fresh++; }; rowsDrawn.add(count);
 for (const y of [20400, 20000, 19600, 20000]) p.scroll(y);
 fresh = 0; for (const y of [20400, 20000, 19600, 20000]) p.scroll(y);
 rowsDrawn.delete(count); assert.equal(fresh, 0);
});

test('a block with taller rows keeps its height when it leaves, also over a redraw', () => {
 forgetRows('library'); table();
 const list = held(), full = list.top(list.blocks);
 assert.equal(list.measured(2, BLOCK * ROW), false);
 assert.equal(list.measured(2, BLOCK * ROW + 12), true);
 assert.equal(list.top(2), 2 * BLOCK * ROW); assert.equal(list.top(3), 3 * BLOCK * ROW + 12); assert.equal(list.top(list.blocks), full + 12);
 list.setDrawn([0, 1, 2]); table();
 assert.equal(held().top(list.blocks), full + 12);
 assert.equal(held().blockAt(3 * BLOCK * ROW + 11), 2); assert.equal(held().blockAt(3 * BLOCK * ROW + 12), 3);
 forgetRows('library');
});

test('the row with the keyboard stays while the list scrolls away, and the arrow keys go on from it', () => {
 forgetRows('library');
 const p = show(table());
 const press = key => { const rows = tableRows(p.list), at = rows.indexOf(rowEntry(document.activeElement)); rowElement(rows[listTargetIndex(at, rows.length, key, LIST_PAGE)]).focus(); return +document.activeElement.dataset.i; };
 p.row(3).focus();
 p.scroll(50000);
 assert.ok(p.rows().includes(3) && p.rows().includes(4), 'its neighbours stay too, for Tab');
 assert.ok(!p.rows().includes(BLOCK * 3));
 assert.equal(press('ArrowDown'), 4);
 assert.ok(main.scrollTop < 1000, 'the window went back to it');
 assert.equal(press('End'), TOTAL - 1);
 assert.ok(p.rows().length <= 200, 'End draws the end of the list, not all of it');
 assert.equal(press('ArrowUp'), TOTAL - 2);
 assert.equal(press('PageUp'), TOTAL - 2 - LIST_PAGE);
 assert.equal(press('Home'), 0);
 assert.equal(press('PageDown'), LIST_PAGE);
});

test('Ctrl+A, a Shift range and Shift+Arrow take rows that are not drawn, and a row that comes back is still marked', () => {
 forgetRows('library'); setRoute({name: 'library', source: 'pc'}); selection.clearSel();
 const p = show(table());
 selection.afterRender({name: 'library', source: 'pc'});
 const e = {key: 'a', ctrlKey: true, target: p.row(0), preventDefault() {}};
 assert.equal(batch.batchKeys(e), true);
 assert.equal(selection.count(), TOTAL);
 assert.deepEqual(batch.selectionInfo().ids, ids);
 assert.ok(p.rows().length <= 200);
 selection.selectRow(p.row(5), {});
 p.scroll(600 * ROW);
 selection.selectRow(p.row(600), {shift: true});
 assert.deepEqual(selection.selectedIds(), ids.slice(5, 601));
 p.scroll(0);
 assert.deepEqual([4, 5, 6].map(i => p.row(i).marks.has('selected')), [false, true, true]);
 // From the last drawn row on.
 const last = p.rows().at(-1);
 selection.selectRow(p.row(last), {});
 assert.equal(selection.extendFrom(p.row(last), 1), true);
 assert.equal(+document.activeElement.dataset.i, last + 1);
 assert.deepEqual(selection.selectedIds(), [ids[last], ids[last + 1]]);
 selection.clearSel();
});

test('typing a letter jumps to a song that is not drawn', () => {
 const far = song(ids[700]), was = far.title;
 far.title = 'Zebra';
 try {
  forgetRows('library');
  const p = show(table());
  p.row(0).focus(); typeAhead.reset();
  assert.equal(rowTypeAheadKey(p.row(0), {key: 'z', preventDefault() {}}), true);
  assert.equal(document.activeElement.dataset.i, '700');
  assert.ok(p.rows().length <= 200);
 } finally { far.title = was; typeAhead.reset(); }
});

test('a song dropped far from the drawn rows lands there, alone or with the others that are selected', () => {
 const p = {id: 'local.pl.far', title: 'Mine', source: 'banana', cover: ['orb', '#111', '#222', '#333'], songIds: ids.slice()};
 store.playlists.push(p); loadLibrary(localLibrary([{id: 'al.long', size: TOTAL}]));
 setRoute({name: 'playlist', id: p.id});
 const draw = () => { const list = store.playlists.find(x => x.id === p.id).songIds; return show(trackTable(list, {key: 'playlist:' + p.id, ids: list, src: null}, {playlistEdit: {id: p.id, title: p.title}})); };
 const now = () => store.playlists.find(x => x.id === p.id).songIds;
 try {
  selection.clearSel();
  let page = draw();
  dropTrack(page.row(2).parentElement, {from: 2, to: 900, id: '2'});
  assert.equal(now()[900], ids[2]); assert.equal(now()[2], ids[3]); assert.equal(now().length, TOTAL);
  page = draw();
  const before = now().slice();
  selection.selectRow(page.row(1), {});
  page.scroll(500 * ROW); selection.selectRow(page.row(500), {ctrl: true});
  page.scroll(0);
  dropTrack(page.row(1).parentElement, {from: 1, to: 800, id: '1'});
  assert.deepEqual(now().slice(799, 801), [before[1], before[500]]);
  assert.match(env.el('#announce').textContent, new RegExp('2 songs moved to position 800 of ' + TOTAL));
 } finally { selection.clearSel(); store.playlists.pop(); setRoute({name: 'home'}); loadLibrary(localLibrary([{id: 'al.long', size: TOTAL}])); }
});

/* ---------- Apple Music's library and favorites ----------
   They come in pages of 25, up to 2,000 songs. Every seventeenth song can't play. */
const NAME = 'apple:librarySongs';
const appleEntry = (n, extra = {}) => ({key: 'librarySongs', view: 'librarySongs', total: null, cursor: 'c' + n, more: 'idle', items: [], songs: new Set(), ...extra, ...appleItems(n)});
function appleItems(n) {
 const items = Array.from({length: n}, (_, i) => ({kind: 'song', occurrenceKey: 'o' + i, position: i, availability: i % 17 === 16 ? 'unavailable' : 'playable', sid: 'apw' + i, track: {identity: {catalog: 'w' + i}, title: 'Apple ' + (i + 1), artist: 'Artist ' + i, album: 'Album', durationMs: 1000}}));
 for (const it of items) { Lib.songs.set(it.sid, {id: it.sid, title: it.track.title, apple: true, transient: true, performer: it.track.artist, identity: it.track.identity}); AB.songs.add(it.sid); }
 return {items};
}
const appleTable = entry => appleTableHtml(entry, 'Songs', 'Songs').match(/<table[^]*/)[0];
const appleList = () => listOf({dataset: {long: NAME}});
const dropApple = () => { for (const id of [...AB.songs]) if (id.startsWith('apw')) { AB.songs.delete(id); Lib.songs.delete(id); } };

test('a long Apple Music list has the rows near the window, and says a total only when it is known', () => {
 try {
  const short = appleTable(appleEntry(LONG));
  assert.equal(short.match(/<tr [^>]*data-song/g).length, LONG);
  assert.doesNotMatch(short, /data-long|aria-row|data-i=/);
  assert.equal(appleList(), null);
  const entry = appleEntry(LONG + 25), html = appleTable(entry), rows = appleList().rows;
  assert.equal(html.match(/<tr [^>]*data-song/g).length, BLOCK * 3);
  assert.equal(rows.length, LONG + 25);
  html.match(/<tr aria-rowindex="\d+" .*?<\/tr>/g).forEach((row, i) => {
   const attr = Object.fromEntries([...row.match(/<tr[^>]*>/)[0].matchAll(/data-(\w+)="([^"]*)"/g)].map(([, k, v]) => [k, v]));
   assert.deepEqual(attr, {...rows[i].dataset}, 'an undrawn row says the same as a drawn one');
   assert.equal(rows[i].off, / class="off"/.test(row));
   assert.match(row, new RegExp('^<tr aria-rowindex="' + (i + 2) + '"'));
   const text = c => row.match(new RegExp('<div class="' + c + ' ellipsis">(.*?)</div>'))[1].replace(/<[^>]*>/g, '');
   assert.equal(appleList().labels[i], normalizeListValue(text('tl') + ' ' + text('ar')));
  });
  const said = (extra, query = '') => { env.el('#view .listq').value = query; return +appleTable(appleEntry(LONG + 25, extra)).match(/aria-rowcount="(-?\d+)"/)[1]; };
  assert.equal(said({}), -1, 'more songs are to come and Apple gave no total');
  assert.equal(said({total: 812}), 813);
  assert.equal(said({cursor: null}), LONG + 26, 'all of them are here');
 } finally { dropApple(); }
});

test('a page of Apple songs joins a long list: the window, the selection and the focus stay, and the last one takes the focus from Load more', () => {
 const real = view.querySelector, entry = appleEntry(225, {total: 265});
 const button = {}, count = {textContent: ''}; let more = 'yes';
 try {
  setRoute({name: 'liked', filter: 'apple', list: 'library'}); selection.clearSel();
  const page = show(appleTable(entry), appleList());
  page.list.dataset.long = NAME; page.list.setAttribute = (k, v) => { page.list[k] = v; };
  view.querySelector = sel => sel === '.atable[data-long]' ? page.list : sel === '.atable tbody' ? {insertAdjacentHTML() {}, rows: page.drawn()} : sel === '.listcount' ? count
   : sel === '.amore' ? {contains: el => el === button, set outerHTML(h) { more = h; }} : null;
  page.scroll(170 * ROW);
  page.row(170).focus(); selection.selectRow(page.row(170), {});
  page.scroll(224 * ROW); const at = page.place(page.row(224));
  const grow = (n, cursor) => { const from = entry.items.length; Object.assign(entry, appleItems(n), {cursor}); assert.equal(appendAppleRows(entry, from, 'Songs'), true); };
  grow(250, 'next');
  assert.equal(appleList().total, 250); assert.equal(page.list['aria-rowcount'], 266);
  assert.equal(page.height(), 250 * ROW);
  assert.equal(page.place(page.row(224)), at); assert.equal(+document.activeElement.dataset.i, 170);
  assert.deepEqual(selection.selectedIds(), ['apw170']);
  assert.match(more, /appleLoadMore/); assert.equal(count.textContent, '250 songs loaded');
  assert.deepEqual(page.rows(), [...new Set(page.rows())].sort((a, b) => a - b), 'each row once, in order');
  selection.selectRow(page.row(170), {}); rowElement(appleList().rows[249]); selection.selectRow(page.row(249), {shift: true});
  assert.equal(selection.count(), 80); assert.equal(batch.selectionInfo().play.length, 80 - 4, 'the songs that can\'t play stay out');
  page.scroll(0); document.activeElement = button;
  grow(265, null);
  assert.equal(document.activeElement.dataset?.fk, 'i250', 'the first new row');
  assert.equal(more, ''); assert.equal(page.list['aria-rowcount'], 266);
 } finally { view.querySelector = real; selection.clearSel(); document.activeElement = null; dropApple(); }
});

test('songs that left a long Apple list keep playing from the rows on screen until those are drawn again', () => {
 const real = document.querySelectorAll, entry = appleEntry(LONG + 25);
 try {
  const page = show(appleTable(entry), appleList()); page.list.dataset.long = NAME;
  const last = 'apw' + (LONG + 24), ids = new Set(entry.items.map(it => it.sid));
  assert.ok(!page.rows().includes(LONG + 24));
  purgeSongs(ids);
  assert.ok(Lib.songs.has(last), 'a row that is not drawn can still be scrolled to');
  document.querySelectorAll = () => [];
  purgeLeftSongs();
  assert.ok(!Lib.songs.has(last)); assert.ok(!AB.songs.has(last));
 } finally { document.querySelectorAll = real; dropApple(); }
});

// Each row can have a cover of its own to fetch and decode, and more rows are drawn than are in sight.
test('a row loads its cover only near the window, and the large cover of a page loads at once', () => {
 const lib = localLibrary([{id: 'al.covers', size: 3}]), art = '/art/' + 'ab'.repeat(16) + '.jpg';
 lib.albums[0].art = art;
 loadLibrary(lib);
 const covers = html => html.match(/<img [^>]*>/g);
 const row = '<img alt="" src="' + art + '" data-tint-src loading="lazy" srcset="' + art.replace('.jpg', '.small.jpg') + '">';
 assert.deepEqual(covers(trackTable([1, 2, 3].map(localId), {key: 'covers', ids: [], src: null})), [row, row, row]);
 assert.deepEqual(covers(viewAlbum('al.covers')), ['<img alt="" src="' + art + '" data-tint-src>']);
});
