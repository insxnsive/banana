// Per-list sort, filter, empty state, saved order and type-ahead for local and Apple track tables.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { installEnv, localLibrary, eachSong } from './env.mjs';

const env = installEnv();
const { A, QUEUE_CAP } = await import('../../ui/js/host.js');
const { Lib, store, metaOf, loadLibrary, save, flushSave, KEY } = await import('../../ui/js/state.js');
const { setRoute } = await import('../../ui/js/router.js');
const { beginViewComposition, endViewComposition, renderView } = await import('../../ui/js/views/index.js');
const { BLOCK } = await import('../../ui/js/logic/rowWindow.js');
const { ctxs } = await import('../../ui/js/views/shared.js');
const { applyListSort, resetListSort, onListFilterInput, onListFilterEvent, listFilterKey, listToolsAction, rowTypeAheadKey } = await import('../../ui/js/listActions.js');
const { createTypeAhead, typeAhead, setListQuery, clearListQuery, listQueryOf, arrangeListItems, nextSortState, cleanListSort, persistentListSort, clearAllListQueries, appleItemFields, appleItemText } = await import('../../ui/js/logic/listTools.js');
const { appleTableHtml } = await import('../../ui/js/views/appleBrowse.js');
const { playLoaded } = await import('../../ui/js/appleBrowse.js');

const LOCAL = {
 local: true,
 artists: [{ id: 'ar.a', name: 'Alpha', avatar: ['#111111', '#222222', '#333333'] }, { id: 'ar.b', name: 'Beta', avatar: ['#111111', '#222222', '#333333'] }],
 albums: [
  { id: 'al.1', title: 'Zebra', artistId: 'ar.a', released: '2020-01-01', genre: 'Rock', added: '2026-01-01', cover: ['orb', '#111111', '#222222', '#333333'], songIds: ['s1', 's2'] },
  { id: 'al.2', title: 'Apple', artistId: 'ar.b', released: '2021-01-01', genre: 'Pop', added: '2026-01-02', cover: ['orb', '#111111', '#222222', '#333333'], songIds: ['s3'] },
 ],
 songs: [
  { id: 's1', title: 'Zulu', artistId: 'ar.a', albumId: 'al.1', durationMs: 1000000, identity: { local: 'l.00000000000000000000000000000001' } },
  { id: 's2', title: 'alpha song', artistId: 'ar.a', albumId: 'al.1', durationMs: 90000, identity: { local: 'l.00000000000000000000000000000002' } },
  { id: 's3', title: 'Bravo', artistId: 'ar.b', albumId: 'al.2', durationMs: 200000, identity: { local: 'l.00000000000000000000000000000003' } },
 ],
 playlists: [{ id: 'pl.1', title: 'Mix one', cover: ['orb', '#111111', '#222222', '#333333'], songIds: ['s3', 's1', 's2'] }]
};
const html = () => env.el('#view').innerHTML;
const rowIds = source => [...String(source).matchAll(/<tr[^>]* tabindex="[^"]*" data-song="([^"]+)"/g)].map(m => m[1]);
const loadLocal = () => {
 clearAllListQueries();
 store.listSort = {};
 loadLibrary(LOCAL);
 setRoute({ name: 'library' });
 renderView({ keepFocus: true });
};

/* A 120-song PC library: 105 songs match the "Keep" filter, so both the sorted list and the filtered list are longer
   than one queue batch. */
const BIG_BASE = localLibrary([{ id: 'al.big', size: 120, title: 'Big Album' }]);
const BIG = {
 ...BIG_BASE,
 songs: BIG_BASE.songs.map((s, i) => ({ ...s, title: (i < 105 ? 'Keep ' : 'Drop ') + String(i + 1).padStart(3, '0') })),
};
const loadBig = () => {
 clearAllListQueries();
 store.listSort = {};
 loadLibrary(BIG);
 setRoute({ name: 'library' });
 renderView({ keepFocus: true });
};
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const waitQueued = async (ops, count, ms = 5000) => {
 const start = Date.now();
 while (env.calls.filter(([op]) => ops.includes(op)).length < count) {
  if (Date.now() - start > ms) throw new Error('timed out waiting for paced queue batches');
  await sleep(20);
 }
};
const queueOps = c => c[0] === 'playNow' || c[0] === 'playNext' || c[0] === 'playNextRun';

test('pure list sorting and filtering are stable, numeric for time and validated on load', () => {
 const rows = [
  { id: 'z', title: 'Zulu', artist: 'Alpha', album: 'Zebra', time: 1000000 },
  { id: 'a', title: 'alpha song', artist: 'Alpha', album: 'Zebra', time: 90000 },
  { id: 'b', title: 'Bravo', artist: 'Beta', album: 'Apple', time: 200000 },
 ];
 assert.deepEqual(arrangeListItems(rows, { sort: { key: 'title', dir: 'asc' }, fieldsOf: x => x }).items.map(x => x.id), ['a', 'b', 'z']);
 assert.deepEqual(arrangeListItems(rows, { sort: { key: 'time', dir: 'asc' }, fieldsOf: x => x }).items.map(x => x.id), ['a', 'b', 'z'], 'time sorts by milliseconds, not text');
 assert.deepEqual(arrangeListItems(rows, { query: 'zulu', sort: { key: 'artist', dir: 'desc' }, textOf: x => [x.title, x.artist, x.album].join(' '), fieldsOf: x => x }).items.map(x => x.id), ['z']);
 assert.deepEqual(arrangeListItems(rows, { query: 'song zebra', textOf: x => [x.title, x.artist, x.album].join(' '), fieldsOf: x => x }).items.map(x => x.id), ['a'], 'every filter word must appear somewhere in title, artist or album');
 assert.deepEqual(arrangeListItems(rows, { query: 'beta alpha', textOf: x => [x.title, x.artist, x.album].join(' '), fieldsOf: x => x }).items, [], 'words split across different rows do not match');
 assert.deepEqual(nextSortState({ key: 'title', dir: 'asc' }, 'title'), { key: 'title', dir: 'desc' });
 assert.deepEqual(nextSortState({ key: 'title', dir: 'desc' }, 'title'), { key: 'title', dir: 'asc' });
 assert.deepEqual(nextSortState({ key: 'title', dir: 'desc' }, 'time'), { key: 'time', dir: 'asc' });
 const clean = cleanListSort({ library: { key: 'title', dir: 'desc' }, bad: { key: 'date', dir: 'asc' }, '__proto__': { key: 'title', dir: 'asc' }, other: { key: 'time', dir: 'nope' } });
 assert.deepEqual(clean, { library: { key: 'title', dir: 'desc' }, other: { key: 'time', dir: 'asc' } });
 assert.deepEqual(cleanListSort(null), {});
});

test('names sort by one collator, in the order localeCompare gives', () => {
 const titles = ['\u00c9lan 2', 'elan 10', 'Track 10', 'track 2', '', 'Zo\u00eb', 'zoe', '2 Become 1', '10 Years', '\u6771\u4eac', null];
 const rows = titles.map((title, i) => ({ id: i, title }));
 const real = String.prototype.localeCompare, order = { sensitivity: 'base', numeric: true };
 const expected = rows.toSorted((a, b) => real.call(a.title ?? '', b.title ?? '', undefined, order)).map(x => x.id);
 let costly = 0;
 String.prototype.localeCompare = function (...args) { if (args[2]) costly++; return real.apply(this, args); };
 try { assert.deepEqual(arrangeListItems(rows, { sort: { key: 'title', dir: 'asc' }, fieldsOf: x => x }).items.map(x => x.id), expected); }
 finally { String.prototype.localeCompare = real; }
 assert.equal(costly, 0, 'localeCompare with options makes a collator for every pair');
});
test('library headers sort honestly in both directions and keep the choice per list', () => {
 loadLocal();
 let page = html();
 assert.match(page, /class="listq" type="search" data-list-filter="library"/);
 assert.match(page, /<span class="listcount sr" role="status" aria-live="polite">3 songs<\/span>/);
 for (const field of ['title', 'artist', 'album', 'time']) assert.match(page, new RegExp('data-act="listSort" data-list="library" data-sort="' + field + '"'));
 assert.doesNotMatch(page, /data-sort="date"|data-sort="added"/, 'no dead date sorts are offered');
 assert.equal((page.match(/aria-sort="/g) || []).length, 3, 'title/artist, album and time headers carry aria-sort');
 assert.deepEqual(rowIds(page), ['s1', 's2', 's3']);

 assert.equal(applyListSort('library', 'title'), true);
 assert.deepEqual(store.listSort.library, { key: 'title', dir: 'asc' });
 assert.deepEqual(rowIds(html()), ['s2', 's3', 's1'], 'titles sort alpha song, Bravo, Zulu');
 assert.match(html(), /<th scope="col" aria-sort="ascending"><span class="listheadpair">/);
 assert.match(html(), /data-sort="title"[^>]*>Title<span class="sortind" aria-hidden="true">\u25B2<\/span>/);
 assert.match(html(), /data-act="listSortReset" data-list="library"/);
 flushSave();
 assert.deepEqual(JSON.parse(localStorage.getItem(KEY) || 'null').listSort.library, { key: 'title', dir: 'asc' }, 'the chosen order is written to saved state');

 applyListSort('library', 'title');
 assert.deepEqual(store.listSort.library, { key: 'title', dir: 'desc' });
 assert.deepEqual(rowIds(html()), ['s1', 's3', 's2']);
 assert.match(html(), /<th scope="col" aria-sort="descending"><span class="listheadpair">/);
 assert.match(html(), /data-sort="title"[^>]*>Title<span class="sortind" aria-hidden="true">\u25BC<\/span>/);

 applyListSort('library', 'artist');
 assert.deepEqual(rowIds(html()), ['s1', 's2', 's3'], 'Alpha songs keep source order, then Beta');
 applyListSort('library', 'time');
 assert.deepEqual(rowIds(html()), ['s2', 's3', 's1'], 'Time ascending is numeric: 1:30, 3:20, 16:40');
 applyListSort('library', 'time');
 assert.deepEqual(rowIds(html()), ['s1', 's3', 's2'], 'Time descending is numeric');

 // Each list has its own saved order; opening an album does not lose Library's choice or reuse it.
 applyListSort('library', 'title');
 assert.deepEqual(rowIds(html()), ['s2', 's3', 's1']);
 setRoute({ name: 'album', id: 'al.1' });
 renderView({ keepFocus: true });
 assert.deepEqual(rowIds(html()), ['s1', 's2'], 'the album opens in its own default order');
 assert.doesNotMatch(html(), /data-sort="album"/, 'the album table has no album column');
 assert.match(html(), /data-act="listSort" data-list="album:al\.1" data-sort="time"/);
 applyListSort('album:al.1', 'title');
 assert.deepEqual(rowIds(html()), ['s2', 's1']);
 assert.deepEqual(store.listSort['library'], { key: 'title', dir: 'asc' });
 assert.deepEqual(store.listSort['album:al.1'], { key: 'title', dir: 'asc' });
 setRoute({ name: 'library' });
 renderView({ keepFocus: true });
 assert.deepEqual(rowIds(html()), ['s2', 's3', 's1'], 'reopening Library keeps its title sort');

 assert.equal(resetListSort('library'), true);
 assert.equal(store.listSort.library, undefined);
 assert.deepEqual(rowIds(html()), ['s1', 's2', 's3'], 'Original order restores the table');
 assert.doesNotMatch(html(), /Original order/);
 resetListSort('album:al.1');
});

test('playlist pages get their own filter and sort, and filtered play-all follows visible order', () => {
 loadLocal();
 setRoute({ name: 'playlist', id: 'pl.1' });
 renderView({ keepFocus: true });
 assert.deepEqual(rowIds(html()), ['s3', 's1', 's2']);
 applyListSort('playlist:pl.1', 'title');
 assert.deepEqual(rowIds(html()), ['s2', 's3', 's1']);
 onListFilterInput({ dataset: { listFilter: 'playlist:pl.1' }, value: 'beta', selectionStart: 4, selectionEnd: 4 });
 assert.equal(listQueryOf('playlist:pl.1'), 'beta');
 assert.deepEqual(rowIds(html()), ['s3'], 'Beta matches the artist column');
 assert.match(html(), /class="listcount" role="status" aria-live="polite">Showing 1 of 3 songs/);
 assert.deepEqual(ctxs.get('playlist:pl.1').ids, ['s3'], 'the playlist playback context follows the filtered order');
 assert.match(html(), /data-act="listClearFilter" data-list="playlist:pl\.1"[^>]*aria-label="Clear filter for Mix one songs"/);
 listToolsAction('listClearFilter', { dataset: { list: 'playlist:pl.1' } });
 assert.deepEqual(rowIds(html()), ['s2', 's3', 's1']);
 assert.doesNotMatch(html(), /data-act="listClearFilter"/);
 resetListSort('playlist:pl.1');

 setRoute({ name: 'library' });
 renderView({ keepFocus: true });
 applyListSort('library', 'title');
 onListFilterInput({ dataset: { listFilter: 'library' }, value: 'alpha', selectionStart: 5, selectionEnd: 5 });
 assert.deepEqual(rowIds(html()), ['s2', 's1'], 'filtering keeps the active title sort');
 assert.match(html(), /Showing 2 of 3 songs/);
 const ctx = ctxs.get('library');
 assert.deepEqual(ctx.ids, ['s2', 's1'], 'Play all and Shuffle use the sorted filtered songs only');
 env.take();
 A.playList(ctx.ids, 0, ctx.src, false);
 const calls = eachSong(env.take());
 assert.deepEqual(calls.map(([op, p]) => [op, p.track.identity]), [['startList', metaOf('s2').identity], ['startList', metaOf('s1').identity]], 'filtered library play sends explicit visible tracks in order');

 // Clearing restores the whole library and host collection path.
 listToolsAction('listClearFilter', { dataset: { list: 'library' } });
 resetListSort('library');
 const full = ctxs.get('library');
 assert.deepEqual(full.ids, ['s1', 's2', 's3']);
 env.take();
 A.playList(full.ids, 0, full.src, false);
 assert.deepEqual(env.take(), [['startCollection', { source: { kind: 'library', id: 'library', title: 'Library' }, startAt: 0 }]], 'the unfiltered library still starts the host collection');
});

test('Play all, Shuffle and Play next reach a whole sorted or filtered local library longer than one batch', async () => {
 const expectPlayAll = async (ctx, shuffle) => {
  env.take();
  const realRandom = Math.random;
  if (shuffle) Math.random = () => 0.37;
  try { A.playList(ctx.ids, 0, ctx.src, shuffle); } finally { Math.random = realRandom; }
  const sent = eachSong(env.take().filter(([op]) => op === 'startList'));
  assert.equal(sent.length, ctx.ids.length, 'every visible song is queued');
  const played = sent[0][1].track.identity.local;
  const rest = sent.slice(1).map(([, p]) => p.track.identity.local);
  if (shuffle) {
   assert.ok(ctx.ids.includes(played), 'Shuffle starts on a visible song');
   assert.equal(rest.length, ctx.ids.length - 1);
   assert.deepEqual(rest.slice().sort(), ctx.ids.filter(id => id !== played).sort(), 'every other visible song follows once');
  } else {
   assert.deepEqual([played, ...rest], ctx.ids, 'Play all keeps the visible order across batches');
  }
 };
 const expectQueueNext = async ctx => {
  env.take();
  A.queueNext(ctx.ids);
  const first = env.take().filter(queueOps);
  assert.equal(first.length, Math.min(ctx.ids.length, QUEUE_CAP), 'Play next sends one batch at once');
  assert.ok(first.every(([op]) => op === 'playNextRun'));
  await waitQueued(['playNextRun'], ctx.ids.length - first.length);
  const sent = first.concat(env.take().filter(queueOps));
  assert.equal(sent.length, ctx.ids.length, 'every visible song is queued to play next');
  assert.deepEqual(sent.map(([, p]) => p.track.identity.local), ctx.ids, 'the visible order is kept across batches, nearest first');
 };
 const keep = BIG.songs.slice(0, 105).map(s => s.id);
 const drop = BIG.songs.slice(105).map(s => s.id);
 loadBig();
 applyListSort('library', 'title');
 let ctx = ctxs.get('library');
 assert.equal(ctx.ids.length, 120);
 assert.deepEqual(ctx.ids, [...drop, ...keep]);
 assert.match(html(), /data-long aria-rowcount="121"/);
 assert.deepEqual(rowIds(html()), ctx.ids.slice(0, BLOCK * 3));
 assert.equal(ctx.ids[0], BIG.songs[105].id, 'sorting puts the Drop songs first');
 await expectPlayAll(ctx, false);
 await expectPlayAll(ctx, true);
 await expectQueueNext(ctx);

 resetListSort('library');
 onListFilterInput({ dataset: { listFilter: 'library' }, value: 'Keep', selectionStart: 4, selectionEnd: 4 });
 ctx = ctxs.get('library');
 assert.equal(ctx.ids.length, 105, 'more than QUEUE_CAP songs remain under the filter');
 assert.deepEqual(ctx.ids, keep);
 assert.match(html(), /data-long aria-rowcount="106"/);
 assert.deepEqual(rowIds(html()), ctx.ids.slice(0, BLOCK * 3));
 assert.match(html(), /Showing 105 of 120 songs/);
 await expectPlayAll(ctx, false);
 await expectPlayAll(ctx, true);
 await expectQueueNext(ctx);
});

test('filter input shows an empty state, clears with its button or Escape, and never starts playback', () => {
 loadLocal();
 const input = value => ({ dataset: { listFilter: 'library' }, value, selectionStart: value.length, selectionEnd: value.length });
 onListFilterInput(input('zulu'));
 assert.deepEqual(rowIds(html()), ['s1']);
 assert.match(html(), /Showing 1 of 3 songs/);
 assert.equal(ctxs.get('library').ids.length, 1);

 onListFilterInput(input('zzzz'));
 env.take();
 let page = html();
 assert.match(page, /class="listempty" role="status"/);
 assert.ok(page.includes('No songs match "zzzz".'));
 assert.match(page, /data-act="listClearFilter" data-list="library"[^>]*data-fk="listEmptyClear:library">Clear filter<\/button>/);
 assert.doesNotMatch(page, /<tbody/);
 assert.match(page, /Showing 0 of 3 songs/);
 assert.deepEqual(ctxs.get('library').ids, [], 'an empty filter leaves an empty playback context');
 assert.equal(env.take().length, 0, 'typing a filter never starts playback or requests');

 let prevented = false;
 assert.equal(listFilterKey({ key: 'Escape', preventDefault() { prevented = true; } }, { dataset: { listFilter: 'library' } }), true);
 assert.equal(prevented, true);
 assert.equal(listQueryOf('library'), '', 'Escape clears the filter');
 assert.deepEqual(rowIds(html()), ['s1', 's2', 's3']);
 assert.doesNotMatch(html(), /data-act="listClearFilter"/);
 assert.match(html(), /<span class="listcount sr" role="status" aria-live="polite">3 songs<\/span>/);

 setListQuery('library', 'zulu');
 renderView({ keepFocus: true });
 assert.equal(listToolsAction('listClearFilter', { dataset: { list: 'library' } }), true);
 assert.equal(listQueryOf('library'), '');
 assert.deepEqual(rowIds(html()), ['s1', 's2', 's3']);
 assert.match(html(), /class="listq"[^>]*value=""/, 'the filter field is empty again');
});

test('type-ahead cycles and extends matches, resets after a pause, and jumps focus between rows', () => {
 const labels = ['Alpha', 'Bravo', 'Beta'];
 const ta = createTypeAhead();
 assert.equal(ta.step(labels, -1, 'b', 1000), 1, 'first b lands on Bravo');
 assert.equal(ta.step(labels, 1, 'b', 1400), 2, 'another b cycles to Beta');
 assert.equal(ta.step(labels, 2, 'b', 1800), 1, 'and wraps back to Bravo');
 ta.reset();
 assert.equal(ta.step(labels, -1, 'b', 1000), 1);
 assert.equal(ta.step(labels, 1, 'e', 1300), 2, 'e extends the buffer to be and keeps Beta');
 ta.reset();
 assert.equal(ta.step(labels, -1, 'a', 1000), 0);
 assert.equal(ta.step(labels, 0, 'a', 3000), 0, 'after a pause the buffer starts fresh');
 ta.reset();
 assert.equal(ta.step(labels, -1, ' ', 1000), -1, 'space is not a type-ahead key');
 assert.equal(ta.step([], -1, 'a', 1000), -1);

 typeAhead.reset();
 const rows = ['Alpha', 'Bravo', 'Beta'].map(label => ({
  matches: sel => sel === '.tt tbody tr', dataset: {},
  querySelector(sel) { return sel === '.ti .tl' ? { textContent: label } : sel === '.ti .ar' ? { textContent: '' } : null; },
  focus() { this.focused = true; }, focused: false, focusedLabel: label
 }));
 const table = { querySelectorAll: sel => sel === 'tbody tr' ? rows : [] };
 rows.forEach(row => { row.closest = sel => sel === 'table' ? table : null; });
 let prevented = false;
 assert.equal(rowTypeAheadKey(rows[0], { key: 'b', preventDefault() { prevented = true; } }), true);
 assert.equal(prevented, true);
 assert.equal(rows[1].focused, true, 'typing b moves focus to Bravo');
 assert.equal(rowTypeAheadKey(rows[1], { key: 'ArrowDown', preventDefault() {} }), false);
 assert.equal(rowTypeAheadKey(rows[1], { key: 'b', ctrlKey: true, preventDefault() {} }), false, 'modifier shortcuts are left alone');
 typeAhead.reset();
 let slashPrevented = false;
 assert.equal(rowTypeAheadKey(rows[0], { key: '/', preventDefault() { slashPrevented = true; } }), false, 'slash stays the search shortcut');
 assert.equal(slashPrevented, false);
 // main.js resolves app-wide shortcuts ahead of type-ahead, so M, L, ? and / keep their Shortcut catalog meaning on a
 // focused row while ordinary letters (like b above) still navigate rows. Guard that order against future regressions.
 const main = readFileSync(new URL('../../ui/js/main.js', import.meta.url), 'utf8');
 const actionAt = main.indexOf('const action = resolveShortcut(');
 const typeAheadAt = main.indexOf('if (rowTypeAheadKey(t, e)) return;');
 assert.ok(actionAt >= 0, 'main.js resolves app shortcuts');
 assert.ok(typeAheadAt > actionAt, 'app shortcuts are resolved before track-row type-ahead');
});

test('Apple tables sort and filter the same way and their page playback follows the visible order', () => {
 clearAllListQueries();
 store.listSort = {};
 Lib.songs.clear();
 const catalog = (sid, title, ms) => Lib.songs.set(sid, { id: sid, title, durationMs: ms, identity: { catalog: 'cat-' + sid } });
 catalog('a1', 'Zulu', 300000); catalog('a2', 'alpha', 90000); catalog('a3', 'Bravo', 200000);
 const item = (sid, title, artist, album, ms) => ({ kind: 'song', sid, occurrenceKey: 'o' + sid, availability: 'playable', track: { identity: { catalog: 'cat-' + sid }, title, artist, album, durationMs: ms } });
 const entry = { key: 'librarySongs', view: 'librarySongs', detail: null, title: null, items: [
  item('a1', 'Zulu', 'Alpha', 'Zed', 300000),
  item('a2', 'alpha', 'Beta', 'Aye', 90000),
  item('a3', 'Bravo', 'Alpha', 'Mid', 200000),
 ] };
 let page = appleTableHtml(entry, 'Songs', 'Apple Music Songs');
 assert.match(page, /<table class="tt covers atable" aria-label="Apple Music Songs">/);
 assert.match(page, /data-act="listSort" data-list="librarySongs" data-sort="title"/);
 assert.deepEqual(rowIds(page), ['a1', 'a2', 'a3']);
 assert.match(page, /<span class="listcount" role="status" aria-live="polite">3 songs<\/span>/);

 store.listSort.librarySongs = { key: 'title', dir: 'asc' };
 page = appleTableHtml(entry, 'Songs', 'Apple Music Songs');
 assert.deepEqual(rowIds(page), ['a2', 'a3', 'a1'], 'Apple titles sort alpha, Bravo, Zulu');
 assert.match(page, /<th scope="col" aria-sort="ascending"><span class="listheadpair">/);
 assert.equal(arrangeListItems(entry.items, { query: 'beta', sort: { key: 'time', dir: 'asc' }, textOf: appleItemText, fieldsOf: appleItemFields }).items.map(it => it.sid).join(','), 'a2', 'Apple filter and time sort read title, artist, album and durationMs');

 setListQuery('librarySongs', 'zulu');
 page = appleTableHtml(entry, 'Songs', 'Apple Music Songs');
 assert.deepEqual(rowIds(page), ['a1']);
 assert.match(page, /Showing 1 of 3 songs/);
 assert.match(page, /data-act="listClearFilter" data-list="librarySongs"/);
 clearListQuery('librarySongs');

 // Page Play follows the sorted then filtered visible order; card/sidebar Play keeps source order.
 env.take();
 playLoaded(entry, 'Songs', { view: true });
 let calls = eachSong(env.take().filter(([op]) => op === 'startList'));
 assert.deepEqual(calls.map(([op, p]) => [op, p.track.identity.catalog]), [['startList', 'cat-a2'], ['startList', 'cat-a3'], ['startList', 'cat-a1']], 'sorted page Play starts at the first visible Apple row');
 env.take();
 playLoaded(entry, 'Songs');
 calls = eachSong(env.take().filter(([op]) => op === 'startList'));
 assert.deepEqual(calls.map(([op, p]) => [op, p.track.identity.catalog]), [['startList', 'cat-a1'], ['startList', 'cat-a2'], ['startList', 'cat-a3']], 'card and sidebar Play keep the source order');

 setListQuery('librarySongs', 'zulu');
 env.take();
 playLoaded(entry, 'Songs', { view: true });
 calls = eachSong(env.take().filter(([op]) => op === 'startList'));
 assert.deepEqual(calls.map(([op, p]) => [op, p.track.identity.catalog]), [['startList', 'cat-a1']], 'a filtered page Play queues only the visible match');
 clearListQuery('librarySongs');
 store.listSort = {};
});

test('Apple library list sorts stay in memory only and never reach saved state', () => {
 loadLocal();
 const secret = 'playlistTracks:library.playlist.p.PRIVATEplaylist1';
 const secretView = 'libraryPlaylist:library.playlist.p.PRIVATEplaylist2';
 assert.equal(applyListSort(secret, 'title'), true);
 store.listSort[secretView] = { key: 'time', dir: 'desc' };
 store.listSort.librarySongs = { key: 'title', dir: 'asc' };
 assert.deepEqual(store.listSort[secret], { key: 'title', dir: 'asc' }, 'the sort stays live for this session');
 assert.deepEqual(store.listSort[secretView], { key: 'time', dir: 'desc' });
 save();
 flushSave();
 const raw = localStorage.getItem(KEY) || '';
 const stored = JSON.parse(raw);
 assert.equal(raw.includes('PRIVATEplaylist1'), false, 'a library playlist id never reaches localStorage');
 assert.equal(raw.includes('PRIVATEplaylist2'), false, 'the older library playlist key form is stripped too');
 assert.equal(raw.includes('library.playlist'), false);
 assert.deepEqual(stored.listSort, { librarySongs: { key: 'title', dir: 'asc' } }, 'fixed account keys such as librarySongs still save');
 assert.ok(store.listSort[secret] && store.listSort[secretView], 'in-memory sorts survive the save');
 assert.deepEqual(persistentListSort({ 'albumTracks:library.album.SECRET': { key: 'title', dir: 'asc' }, 'playlistTracks:catalog.playlist.pub': { key: 'time', dir: 'asc' }, librarySongs: { key: 'artist', dir: 'desc' } }), { 'playlistTracks:catalog.playlist.pub': { key: 'time', dir: 'asc' }, librarySongs: { key: 'artist', dir: 'desc' } });
 assert.deepEqual(cleanListSort({ [secret]: { key: 'title', dir: 'asc' }, librarySongs: { key: 'time', dir: 'asc' } }), { librarySongs: { key: 'time', dir: 'asc' } }, 'reading saved state also refuses a library key');
 store.listSort = {};
});

test('IME composition does not redraw the filter and compositionend applies the finished text', () => {
 loadLocal();
 const input = value => ({ dataset: { listFilter: 'library' }, value, selectionStart: value.length, selectionEnd: value.length });
 assert.equal(onListFilterEvent({ type: 'input', isComposing: true, target: input('zulu') }), false);
 assert.equal(listQueryOf('library'), '', 'a composing input event changes nothing yet');
 assert.deepEqual(rowIds(html()), ['s1', 's2', 's3'], 'the list is not redrawn mid-composition');
 const view = env.el('#view');
 const composing = input('zulu');
 const oldContains = view.contains;
 view.contains = el => el === composing;
 document.activeElement = composing;
 try {
   beginViewComposition(composing);
   const before = view.innerHTML = '<p>Render waiting for composition</p>';
   renderView({keepFocus: true});
   assert.equal(view.innerHTML, before, 'background renders wait without replacing the composing field');
   endViewComposition(composing);
 } finally {
   view.contains = oldContains;
   document.activeElement = null;
 }
 assert.equal(onListFilterEvent({ type: 'compositionend', target: input('zulu') }), true);
 assert.equal(listQueryOf('library'), 'zulu');
 assert.deepEqual(rowIds(html()), ['s1'], 'the finished composed text applies the filter');
 assert.equal(onListFilterEvent({ type: 'input', isComposing: false, target: input('zzzz') }), true);
 assert.equal(listQueryOf('library'), 'zzzz');
 assert.match(html(), /No songs match "zzzz"\./);
 const main = readFileSync(new URL('../../ui/js/main.js', import.meta.url), 'utf8');
 assert.match(main, /onListFilterEvent\(e\)/);
 assert.match(main, /addEventListener\('compositionend'/);
 clearListQuery('library');
});

test('list tool styles define the filter field, sortable header buttons and empty state', () => {
 const css = readFileSync(new URL('../../ui/styles/tracks.css', import.meta.url), 'utf8');
 assert.match(css, /\.listtools\{[^}]*display:flex/);
 assert.match(css, /\.listfield\{[^}]*border:1px solid var\(--field-line\)/);
 assert.match(css, /\.listclear:hover,\.listclear\.hv\{/);
 assert.match(css, /\.listsortbtn:hover,\.listsortbtn\.hv\{/);
 assert.match(css, /\.listempty\{[^}]*text-align:center/);
});

test('a Spotify playlist sort stays in memory only and never reaches saved state', () => {
 loadLocal();
 const secret = 'spotifyPlaylist:PRIVATEspotify000000001';
 assert.equal(applyListSort(secret, 'title'), true);
 store.listSort.librarySongs = { key: 'title', dir: 'asc' };
 assert.deepEqual(store.listSort[secret], { key: 'title', dir: 'asc' }, 'the sort stays live for this session');
 save();
 flushSave();
 const raw = localStorage.getItem(KEY) || '';
 assert.equal(raw.includes('PRIVATEspotify'), false, 'the playlist id never reaches the saved file');
 assert.deepEqual(JSON.parse(raw).listSort, { librarySongs: { key: 'title', dir: 'asc' } });
 assert.deepEqual(cleanListSort({ [secret]: { key: 'title', dir: 'asc' } }), {}, 'nor is it read back');
 store.listSort = {};
});
