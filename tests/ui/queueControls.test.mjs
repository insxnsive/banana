// Queue control behavior: distinct Play next vs Add to queue host operations, live Up next move/remove controls,
// Undo wiring from host notices, the Clear confirmation dialog, and the demo engine's matching queue actions.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { installEnv, localId, localLibrary } from './env.mjs';

const env = installEnv();
globalThis.innerWidth = 1366; globalThis.innerHeight = 900;
const { A, Sim, onBridge, onNotice, quiet } = await import('../../ui/js/host.js');
const { Lib, S, song, store, loadLibrary, metaOf } = await import('../../ui/js/state.js');
const { DEMO } = await import('../../ui/js/demo.js');
const { appleTrackId } = await import('../../ui/js/apple.js');
const { songMenuItems, runSongPick } = await import('../../ui/js/actions.js');
const { renderNP } = await import('../../ui/js/player/nowplaying.js');
const { resetProviderState } = await import('../../ui/js/providers.js');
const { setRoute } = await import('../../ui/js/router.js');

/* Page entry: capture its document listeners once against the minimal DOM, as the other page tests do. */
const handlers = new Map();
const realAdd = document.addEventListener, realQuery = document.querySelector;
document.addEventListener = (type, fn) => { if (!handlers.has(type)) handlers.set(type, []); handlers.get(type).push(fn); };
document.querySelector = selector => selector === '.side' ? null : realQuery(selector);
const savedGlobals = { ResizeObserver: globalThis.ResizeObserver, addEventListener: globalThis.addEventListener,
  setInterval: globalThis.setInterval, setTimeout: globalThis.setTimeout };
Object.assign(globalThis, { ResizeObserver: class { observe() {} }, addEventListener() {}, setInterval() {}, setTimeout() {} });
try { await import('../../ui/js/main.js'); }
finally { document.addEventListener = realAdd; document.querySelector = realQuery; Object.assign(globalThis, savedGlobals); }

const fire = (type, ev) => {
 let prevented = false;
 const e = { preventDefault() { prevented = true; }, shiftKey: false, altKey: false, ctrlKey: false, metaKey: false, isTrusted: true, ...ev };
 for (const fn of handlers.get(type) || []) fn(e);
 return { prevented, e };
};
const button = (dataset, attrs = {}) => {
 const b = { dataset, disabled: false,
  closest(sel) {
   if (sel === '[data-act]' && 'act' in dataset) return b;
   if (sel === '[data-clear]' && 'clear' in dataset) return b;
   if (sel === '[data-keep]' && 'keep' in dataset) return b;
   return null;
  },
  getAttribute: name => Object.prototype.hasOwnProperty.call(attrs, name) ? attrs[name] : null };
 return b;
};
const menu = env.el('#menu');
const reset = () => { quiet(0, 'added', ''); resetProviderState(); setRoute({ name: 'home' }); loadLibrary(DEMO); S.up = []; S.cur = null; menu.hidden = true; env.el('#toast').hidden = true; env.take(); };
const ids = Array.from({ length: 4 }, (_, i) => 'd10' + (i + 1));

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const waitForCalls = async (count, ops, ms = 4000) => {
 const start = Date.now();
 while (env.calls.filter(([op]) => ops.includes(op)).length < count) {
  if (Date.now() - start > ms) throw new Error('timed out waiting for queued commands');
  await sleep(20);
 }
};

test('Play next and Add to queue send different host operations in opposite build orders', async () => {
 reset();
 A.queueNext(ids.slice(0, 2));
 assert.deepEqual(env.take().map(([op, p]) => [op, p.track.identity.catalog]), [['playNext', 'd102'], ['playNext', 'd101']], 'Play next is sent last first so d101 stays first');
 A.addToQueue(ids.slice(0, 2));
 assert.deepEqual(env.take().map(([op, p]) => [op, p.track.identity.catalog]), [['addToEnd', 'd101'], ['addToEnd', 'd102']], 'Add to queue is sent first to last because each append joins the end');
 // A long Add to queue keeps the bridge burst in one batch, then appends the rest on the next paced batch in list order.
 const many = Array.from({ length: 65 }, (_, i) => ids[i % ids.length]);
 A.addToQueue(many);
 assert.equal(env.calls.length, 60, 'the first batch sends at most QUEUE_CAP tracks');
 await waitForCalls(65, ['addToEnd']);
 const sent = env.take();
 assert.equal(sent.length, 65, 'every track is appended, none are dropped past the batch size');
 assert.deepEqual(sent.map(([, p]) => p.track.identity.catalog), many.map(id => metaOf(id).identity.catalog), 'the tail of the list follows in order');
});

test('a long bulk queue folds every batch notice into one toast at the end', () => {
 reset();
 const toastEl = env.el('#toast');
 quiet(65, 'addedAtEnd', '65 songs added to the end of the queue');
 for (let i = 1; i < 65; i++) {
  onNotice({ kind: { kind: 'addedAtEnd', title: 'Song 1' }, undo: i });
  assert.equal(toastEl.hidden, true, 'no toast until the final notice arrives');
 }
 onNotice({ kind: { kind: 'addedAtEnd', title: 'Song 1' }, undo: 65 });
 assert.equal(toastEl.hidden, false);
 assert.match(toastEl.innerHTML, /^<span>65 songs added to the end of the queue<\/span>/);
 reset();
});

test('song menu routes Play next and Add to queue differently for local and Apple songs', () => {
 reset();
 for (const id of ['d101', 'd102']) {
  assert.deepEqual(songMenuItems(id).filter(x => x.id === 'next' || x.id === 'queue').map(x => x.label), ['Play next', 'Add to queue']);
 }
 env.take();
 assert.equal(runSongPick('d101', 'next'), true);
 assert.deepEqual(env.take().map(([op, p]) => [op, p.track.identity]), [['playNext', metaOf('d101').identity]]);
 runSongPick('d101', 'queue');
 assert.deepEqual(env.take().map(([op, p]) => [op, p.track.identity]), [['addToEnd', metaOf('d101').identity]]);
 const appleId = appleTrackId({ identity: { catalog: '7011' }, title: 'Queue Apple', artist: 'Apple Artist', album: 'Apple Album', durationMs: 180000 });
 assert.equal(song(appleId).apple, true);
 assert.deepEqual(songMenuItems(appleId).filter(x => x.id === 'next' || x.id === 'queue').map(x => x.label), ['Play next', 'Add to queue']);
 runSongPick(appleId, 'next');
 assert.deepEqual(env.take().map(([op, p]) => [op, p.track.identity]), [['playNext', { catalog: '7011' }]]);
 runSongPick(appleId, 'queue');
 assert.deepEqual(env.take().map(([op, p]) => [op, p.track.identity]), [['addToEnd', { catalog: '7011' }]]);
});

test('demo engine appends at the end, reorders within bounds, and clears the queue', () => {
 reset();
 const list = [ids[0], ids[1], ids[2]];
 Sim.start(list, 0, { kind: 'playlist', id: 'pl.demo', title: 'Demo' });
 assert.deepEqual(S.up.map(e => e.song), [ids[1], ids[2]]);
 Sim.addEnd([ids[3]]);
 assert.deepEqual(S.up.map(e => e.song), [ids[1], ids[2], ids[3]], 'addEnd appends after the queue');
 const last = S.up[2].key;
 Sim.move(last, 'up');
 assert.deepEqual(S.up.map(e => e.song), [ids[1], ids[3], ids[2]]);
 Sim.move(last, 'up');
 assert.deepEqual(S.up.map(e => e.song), [ids[3], ids[1], ids[2]]);
 Sim.move(last, 'up');
 assert.deepEqual(S.up.map(e => e.song), [ids[3], ids[1], ids[2]], 'moving past the top is a no-op');
 Sim.remove(S.up[0].key);
 assert.deepEqual(S.up.map(e => e.song), [ids[1], ids[2]]);
 Sim.clear();
 assert.deepEqual(S.up, []);
 S.cur = null; S.playing = false;
});

/* A live snapshot with one Play next pick, two collection lane rows, and two Add to queue tail rows. */
const t = n => ({ identity: { local: localId(n) }, title: 'Song ' + n, artist: 'Artist One', album: 'Queue Album', durationMs: 180000 });
const view = (id, n, origin, availability = { state: 'queued' }) => ({ entry: { id, track: t(n), origin }, availability });
const laneOrigin = { source: { source: { kind: 'playlist', id: 'pl.queue', title: 'Queue' }, position: 0, laneSeq: 1 } };
function liveQueue() {
 reset();
 onBridge({ op: 'library', payload: localLibrary([{ id: 'al.queue', size: 6, title: 'Queue Album' }]) });
 const laneA = view(102, 3, laneOrigin);
 const laneB = view(103, 4, laneOrigin);
 onBridge({ op: 'snapshot', payload: {
  state: 'open', rev: 1, playing: true, position_ms: 0, shuffle: false, repeat: 'off', can_next: true, has_history: false,
  current: view(100, 1, 'pick', { state: 'confirmed' }),
  picks: [view(101, 2, 'pick')],
  lane: [laneA, laneB],
  tail: [view(104, 5, 'queued'), view(105, 6, 'queued')]
 } });
 env.take();
 const np = env.el('#np').innerHTML;
 assert.equal(np.includes('data-song="' + localId(2) + '"'), true, 'the Play next pick is first');
 const order = [...np.matchAll(/class="uprow[^"]*" role="listitem" data-song="([^"]+)"/g)].map(m => song(m[1]).title);
 assert.deepEqual(order, ['Song 2', 'Song 3', 'Song 4', 'Song 5', 'Song 6'], 'Up next shows picks, then lane, then Add to queue tail');
 assert.deepEqual(S.up.map(e => e.zone), ['p', 'l:playlist:pl.queue', 'l:playlist:pl.queue', 't', 't'], 'each row carries its core reorder zone');
 return np;
}

test('Up next row controls render accessible labels and disable only boundary or cross-zone moves', () => {
 const np = liveQueue();
 const controls = [...np.matchAll(/<button class="upact" data-act="(moveUp|moveDown|removeQ)"([^>]*)>/g)].map(m => ({ act: m[1], attrs: m[2] }));
 assert.equal(controls.length, 15, 'three controls on each of the five rows');
 const row = i => controls.slice(i * 3, i * 3 + 3);
 const disabled = b => /aria-disabled="true"/.test(b.attrs);
 // Zones: [pick], [lane, lane], [tail, tail]. Only the two lane rows and the two tail rows can swap with a neighbour;
 // the lone pick is boxed in because crossing into the collection lane is a cross-group move the core refuses.
 assert.deepEqual([0, 1, 2, 3, 4].map(i => [disabled(row(i)[0]), disabled(row(i)[1])]), [
  [true, true], [true, false], [false, true], [true, false], [false, true]
 ], 'arrows disable at queue ends and where a move would cross a group or collection source');
 for (const i of [0, 1, 2, 3, 4]) {
  assert.equal(disabled(row(i)[2]), false, 'Remove stays available on every row');
  assert.match(row(i)[0].attrs, /aria-label="Move Song \d+ up in Up next" title="Move up"/);
  assert.match(row(i)[1].attrs, /aria-label="Move Song \d+ down in Up next" title="Move down"/);
  assert.match(row(i)[2].attrs, /aria-label="Remove Song \d+ from Up next" title="Remove from queue"/);
 }
 for (const [i, key] of [[0, '101'], [1, '102'], [2, '103'], [3, '104'], [4, '105']]) {
  for (const c of row(i)) assert.match(c.attrs, new RegExp('data-key="' + key + '"'));
 }
 assert.match(np, /<button class="linkbtn" data-act="clearQ">Clear<\/button>/);
});

test('row arrow and Remove clicks send live move and remove commands, and boundary arrows do nothing', () => {
 liveQueue();
 // Row 1 is the first lane row: Move up crosses into the Play next pick zone and is refused by the core.
 fire('click', { target: button({ act: 'moveUp', key: '102' }, { 'aria-disabled': 'true' }) });
 assert.deepEqual(env.take(), [], 'an aria-disabled arrow sends nothing');
 fire('click', { target: button({ act: 'moveDown', key: '102' }, {}) });
 assert.deepEqual(env.take(), [['move', { entry: 102, direction: 'down' }]]);
 fire('click', { target: button({ act: 'moveUp', key: '103' }, {}) });
 assert.deepEqual(env.take(), [['move', { entry: 103, direction: 'up' }]]);
 fire('click', { target: button({ act: 'moveUp', key: '104' }, { 'aria-disabled': 'true' }) });
 assert.deepEqual(env.take(), [], 'the first Add to queue row cannot move above the collection lane');
 fire('click', { target: button({ act: 'moveDown', key: '105' }, { 'aria-disabled': 'true' }) });
 assert.deepEqual(env.take(), [], 'the last row cannot move down');
 fire('click', { target: button({ act: 'removeQ', key: '105' }, {}) });
 assert.deepEqual(env.take(), [['remove', { entry: 105 }]]);
});

test('Remove notices keep their Undo action and Undo sends the notice token back to the host', () => {
 reset();
 const toastEl = env.el('#toast');
 onNotice({ kind: { kind: 'removed', title: 'Song 6' }, undo: 41 });
 assert.match(toastEl.innerHTML, /^<span>Song 6 removed<\/span><button data-act="toastUndo">Undo<\/button>/);
 assert.equal(typeof toastEl._undo, 'function');
 env.take();
 toastEl._undo();
 assert.deepEqual(env.take(), [['undo', { scope: { kind: 'notice', token: 41 } }]], 'Undo restores the removed row through the host');
 // Clear notice text and its Undo token travel the same path.
 onNotice({ kind: { kind: 'cleared', count: 2 }, undo: 42 });
 assert.match(toastEl.innerHTML, /^<span>Cleared 2 songs from Up next<\/span><button data-act="toastUndo">Undo<\/button>/);
 toastEl._undo();
 assert.deepEqual(env.take(), [['undo', { scope: { kind: 'notice', token: 42 } }]]);
 // A bulk Add to queue notice explains the append instead of claiming the songs will play next.
 onNotice({ kind: { kind: 'addedAtEnd', title: 'Song 6' }, undo: 43 });
 assert.match(toastEl.innerHTML, /^<span>Added Song 6 · At the end of the queue<\/span><button data-act="toastUndo">Undo<\/button>/);
 toastEl._undo();
 env.take();
});

test('Clear asks for confirmation before sending clearQueue, and Cancel keeps the queue untouched', () => {
 liveQueue();
 const dialog = env.el('#clearQ');
 const npEl = env.el('#np');
 const realNpQuery = npEl.querySelector;
 const hide = { focused: 0, focus() { this.focused += 1; } };
 npEl.querySelector = sel => sel === '[data-act="hideNP"]' ? hide : realNpQuery ? realNpQuery.call(npEl, sel) : null;
 fire('click', { target: button({ act: 'clearQ' }) });
 assert.equal(dialog.open, true, 'Clear opens the confirmation dialog');
 assert.match(dialog.innerHTML, /<h2 id="clearQTitle">Clear Up next\?<\/h2><p>This removes all 5 songs waiting in Up next\. Your current song keeps playing\. You can undo this right after\.<\/p>/);
 assert.match(dialog.innerHTML, /<button class="btn primary" data-clear="cancel">Cancel<\/button><button class="btn ghost" data-clear="confirm">Clear Up next<\/button>/);
 assert.deepEqual(env.take(), [], 'opening the dialog sends nothing');
 fire('click', { target: button({ clear: 'cancel' }) });
 assert.equal(dialog.open, false, 'Cancel closes the dialog');
 assert.deepEqual(env.take(), [], 'Cancel leaves Up next alone');
 fire('click', { target: button({ act: 'clearQ' }) });
 assert.equal(dialog.open, true);
 fire('click', { target: button({ clear: 'confirm' }) });
 assert.equal(dialog.open, false);
 assert.deepEqual(env.take(), [['clearQueue', undefined]], 'one Clear command clears Up next with its own Undo notice');
 // The dialog wording is singular for one queued song; a custom Undo notice after the clear keeps the rows until the host snapshot arrives.
 onBridge({ op: 'snapshot', payload: { state: 'open', rev: 2, playing: true, position_ms: 0, shuffle: false, repeat: 'off', can_next: false, has_history: false,
  current: view(100, 1, 'pick', { state: 'confirmed' }), picks: [], lane: [], tail: [view(104, 5, 'queued')] } });
 assert.equal(hide.focused, 1, 'after keyboard Clear the emptied panel focuses its hide button instead of dropping focus to the body');
 env.take();
 fire('click', { target: button({ act: 'clearQ' }) });
 assert.match(dialog.innerHTML, /This removes the 1 song waiting in Up next\./);
 fire('click', { target: button({ clear: 'cancel' }) });
 npEl.querySelector = realNpQuery;
});

test('SoundCloud entries in Up next keep the same move and Remove controls by entry id', () => {
 reset();
 const link = 'https://soundcloud.com/artist/track';
 const sc = (id, title, artist) => ({ entry: { id, track: { identity: { soundCloud: link }, title, artist, album: null, durationMs: null }, origin: { soundCloud: {} } }, availability: { state: 'queued' } });
 onBridge({ op: 'snapshot', payload: { state: 'open', rev: 1, playing: false, position_ms: 0, shuffle: false, repeat: 'off', can_next: true, has_history: false,
  current: null, picks: [sc(301, 'Upload A', 'Uploader A'), sc(302, 'Upload B', 'Uploader B')], lane: [], tail: [] } });
 env.take();
 const np = env.el('#np').innerHTML;
 assert.equal((np.match(/class="uprow sc"/g) || []).length, 2, 'both SoundCloud picks render as rows');
 assert.match(np, /data-act="moveUp" data-key="301" aria-disabled="true" aria-label="Move Upload A up in Up next"/);
 assert.match(np, /data-act="moveDown" data-key="301" aria-label="Move Upload A down in Up next"/);
 assert.match(np, /data-act="removeQ" data-key="302" aria-label="Remove Upload B from Up next"/);
 assert.match(np, /data-act="moveUp" data-key="302" aria-label="Move Upload B up in Up next"/);
 fire('click', { target: button({ act: 'moveDown', key: '301' }, {}) });
 assert.deepEqual(env.take(), [['move', { entry: 301, direction: 'down' }]], 'SoundCloud picks reorder by entry id inside their zone');
 fire('click', { target: button({ act: 'removeQ', key: '302' }, {}) });
 assert.deepEqual(env.take(), [['remove', { entry: 302 }]], 'Remove sends the SoundCloud entry id');
});

test('collection rows kept after Add to queue songs carry their own source zone in the tail', () => {
 reset();
 onBridge({ op: 'library', payload: localLibrary([{ id: 'al.kq', size: 5, title: 'Keep Queue' }]) });
 const other = { source: { source: { kind: 'playlist', id: 'pl.other', title: 'Other list' }, position: 0, laneSeq: 2 } };
 onBridge({ op: 'snapshot', payload: { state: 'open', rev: 1, playing: true, position_ms: 0, shuffle: false, repeat: 'off', can_next: true, has_history: false,
  current: view(400, 1, 'pick', { state: 'confirmed' }),
  picks: [],
  lane: [view(401, 2, laneOrigin)],
  tail: [view(402, 3, 'queued'), view(403, 4, other), view(404, 5, other)] } });
 const np = env.el('#np').innerHTML;
 assert.deepEqual(S.up.map(e => e.zone), ['l:playlist:pl.queue', 't', 't:playlist:pl.other', 't:playlist:pl.other'], 'the appended collection rows keep their source zone inside the tail');
 const controls = [...np.matchAll(/<button class="upact" data-act="(moveUp|moveDown|removeQ)"([^>]*)>/g)].map(m => m[2]);
 // Rows: lane 401, queued 402, appended 403, appended 404. Row 402 cannot cross the queued/source boundary, 403 cannot move up
 // past 402, but 403 and 404 can reorder with each other; 401 cannot move down into the tail.
 const dis = b => /aria-disabled="true"/.test(b);
 assert.deepEqual([0, 1, 2, 3].map(i => [dis(controls[i * 3]), dis(controls[i * 3 + 1])]), [
  [true, true], [true, true], [true, false], [false, true]
 ]);
});

test('a live snapshot without a tail still renders every lane row and moves within it', () => {
 reset();
 onBridge({ op: 'library', payload: localLibrary([{ id: 'al.old', size: 3, title: 'Old Host' }]) });
 onBridge({ op: 'snapshot', payload: { state: 'open', rev: 1, playing: true, position_ms: 0, picks: [], lane: [view(201, 2), view(202, 3)], playing: true } });
 renderNP();
 const np = env.el('#np').innerHTML;
 assert.equal((np.match(/class="uprow/g) || []).length, 2, 'missing tail defaults to an empty list');
 const controls = [...np.matchAll(/<button class="upact" data-act="(moveUp|moveDown|removeQ)"([^>]*)>/g)].map(m => m[2]);
 assert.equal(/aria-disabled="true"/.test(controls[0]), true, 'first row cannot move up');
 assert.equal(/aria-disabled="true"/.test(controls[1]), false, 'first row can move down within the lane');
 assert.equal(/aria-disabled="true"/.test(controls[3]), false, 'second row can move up within the lane');
 assert.equal(/aria-disabled="true"/.test(controls[4]), true, 'last row cannot move down');
 assert.equal(env.el('#toast').hidden, true, 'rendering queue controls raises no error toast');
});
