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
const waitForCalls = async (count, ops, ms = 60000) => {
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

test('Up next rows place the grip before the cover and share one slot for duration and Remove', () => {
 const np = liveQueue();
 assert.ok(!/moveUp|moveDown|upacts/.test(np), 'the arrow buttons are gone');
 const controls = [...np.matchAll(/<button class="upact" data-act="(removeQ)"([^>]*)>/g)].map(m => m[2]);
 assert.equal(controls.length, 5, 'one Remove on each of the five rows');
 for (const [i, key] of [[0, '101'], [1, '102'], [2, '103'], [3, '104'], [4, '105']]) {
  assert.match(controls[i], new RegExp('data-key="' + key + '" aria-label="Remove Song \\d+ from Up next" title="Remove from queue"'));
 }
  // Each row starts with the drag hint, and ends with one slot for duration and Remove.
 const rows = np.split('class="uprow').slice(1);
 assert.equal(rows.length, 5);
 for (const r of rows) {
   assert.match(r, /<button class="upbtn(?: uphit)?"[^>]*>(?:<\/button><span class="upface">)?<span class="upgrip" aria-hidden="true"><\/span><span class="art/);
   assert.match(r, /(?:<\/button>|<\/span><\/span>)<span class="upend"><span class="upside"><span class="tm">[^<]*<\/span><button class="upact" data-act="removeQ"[^>]*>[^]*?<\/button><\/span><\/span><\/div>/);
  assert.equal((r.match(/class="upgrip"/g) || []).length, 1, 'one grip a row');
 }
 assert.match(np, /<button class="linkbtn" data-act="clearQ">Clear<\/button>/);
});

test('Remove clicks send a live remove command', () => {
 liveQueue();
 fire('click', { target: button({ act: 'removeQ', key: '105' }, {}) });
 assert.deepEqual(env.take(), [['remove', { entry: 105 }]]);
 fire('click', { target: button({ act: 'moveUp', key: '103' }, {}) });
 assert.deepEqual(env.take(), [], 'there is no arrow action any more');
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
 assert.match(dialog.innerHTML, /<h2 id="clearQTitle">Clear Up next\?<\/h2><p>This removes 5 songs\. You can undo it right after\.<\/p>/);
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
 assert.match(dialog.innerHTML, /This removes 1 song\./);
 fire('click', { target: button({ clear: 'cancel' }) });
 npEl.querySelector = realNpQuery;
});

test('SoundCloud entries in Up next keep Remove by entry id and carry the grip', () => {
 reset();
 const link = 'https://soundcloud.com/artist/track';
 const sc = (id, title, artist) => ({ entry: { id, track: { identity: { soundCloud: link }, title, artist, album: null, durationMs: null }, origin: { soundCloud: {} } }, availability: { state: 'queued' } });
 onBridge({ op: 'snapshot', payload: { state: 'open', rev: 1, playing: false, position_ms: 0, shuffle: false, repeat: 'off', can_next: true, has_history: false,
  current: null, picks: [sc(301, 'Upload A', 'Uploader A'), sc(302, 'Upload B', 'Uploader B')], lane: [], tail: [] } });
 env.take();
 const np = env.el('#np').innerHTML;
 assert.equal((np.match(/class="uprow sc"/g) || []).length, 2, 'both SoundCloud picks render as rows');
 assert.equal((np.match(/class="upgrip"/g) || []).length, 2, 'a grip on each SoundCloud row');
 assert.ok(!/moveUp|moveDown/.test(np));
 assert.match(np, /data-act="removeQ" data-key="302" aria-label="Remove Upload B from Up next"/);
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
 assert.equal((np.match(/class="upgrip"/g) || []).length, 4, 'every kept row can be dragged');
});

test('a live snapshot without a tail still renders every lane row and moves within it', () => {
 reset();
 onBridge({ op: 'library', payload: localLibrary([{ id: 'al.old', size: 3, title: 'Old Host' }]) });
 onBridge({ op: 'snapshot', payload: { state: 'open', rev: 1, playing: true, position_ms: 0, picks: [], lane: [view(201, 2), view(202, 3)], playing: true } });
 renderNP();
 const np = env.el('#np').innerHTML;
 assert.equal((np.match(/class="uprow/g) || []).length, 2, 'missing tail defaults to an empty list');
 assert.equal((np.match(/class="upgrip"/g) || []).length, 2, 'both lane rows carry a grip');
 assert.equal(env.el('#toast').hidden, true, 'rendering queue controls raises no error toast');
});

// A model of what the host does with the queue commands, so the tests can say what Next would play.
const hostQueue = () => {
 const q = { picks: [], now: null, tail: null, lane: [], list: 0 };
 q.apply = calls => {
  for (const [op, p] of calls) {
   const id = p.track && p.track.identity.local;
   if (op === 'startList') { const [now, ...lane] = p.tracks.map(t => t.identity.local); Object.assign(q, { now, lane, list: p.list }); }
   else if (op === 'extendList') { if (p.list === q.list && !p.earlier) q.lane.push(...p.tracks.map(t => t.identity.local)); }
   else if (op === 'playNow') q.now = id;
   else if (op === 'playNext') q.picks.unshift(id);
   else if (op === 'playNextRun') {
    const at = p.join ? q.picks.indexOf(q.tail) + 1 : 0;
    q.picks.splice(at, 0, id);
    q.tail = id;
   }
  }
 };
 q.next = () => { q.now = (q.picks.length ? q.picks : q.lane).shift(); return q.now; };
 return q;
};
const bigIds = n => Array.from({ length: n }, (_, i) => localId(i + 1));
const useBig = n => { onBridge({ op: 'library', payload: localLibrary([{ id: 'al.big', size: n }]) }); env.take(); return bigIds(n); };

test('a long list plays in order behind the songs the listener queued', () => {
 reset();
 const all = useBig(450);
 const q = hostQueue();
 q.picks = ['old'];
 A.playList(all, 0, { kind: 'search', id: 'q', title: 'Long list' });
 q.apply(env.take());
 assert.equal(q.now, all[0]);
 assert.equal(q.next(), 'old', 'a Play next pick still comes first');
 assert.equal(q.next(), all[1]);
 assert.deepEqual(q.lane, all.slice(2), 'every message of the list is in order');
 // Another song of the list takes the place of what was left.
 A.playList(all, 440, { kind: 'search', id: 'q', title: 'Long list' }, false, true);
 q.apply(env.take());
 assert.deepEqual([q.now, ...q.lane], all.slice(440), 'no song is queued twice');
 reset();
});

test('Play next of a long list joins its run in order, and a short list still lands whole at the front', async () => {
 reset();
 const all = useBig(100);
 const q = hostQueue();
 A.queueNext(all.slice(0, 90));
 const first = env.take();
 assert.deepEqual(first.map(([op]) => op), Array(60).fill('playNextRun'));
 assert.deepEqual(first.map(([, p]) => p.join), first.map((_, n) => n > 0), 'the first song starts the run and the others join it');
 q.apply(first);
 assert.deepEqual(q.picks, all.slice(0, 60));
 await waitForCalls(30, ['playNextRun']);
 q.apply(env.take());
 assert.deepEqual(q.picks, all.slice(0, 90), 'the second batch lands behind the first');
 A.queueNext([all[95], all[96]]);
 const short = env.take();
 assert.deepEqual(short.map(([op]) => op), ['playNext', 'playNext'], 'a list that fits one batch keeps the plain commands');
 q.apply(short);
 assert.deepEqual(q.picks.slice(0, 3), [all[95], all[96], all[0]], 'and sits ahead of the earlier run');
 reset();
});

test('a cancelled long list leaves no folded toast behind: a later Play next and a later short list speak for themselves', async () => {
 reset();
 const all = useBig(150);
 const toastEl = env.el('#toast');
 const added = n => onNotice({ kind: { kind: 'added', title: 'Song' }, undo: n });
 A.queueNext(all);
 const sent = env.take();
 assert.equal(sent.length, 60, 'one batch went out before the cancel');
 A.playSong(all[120]);
 env.take();
 // The host answers the 60 queued songs of the cancelled action: they fold into nothing, not into a toast.
 for (let n = 1; n <= 60; n++) added(n);
 assert.equal(toastEl.hidden, true, 'the cancelled action shows no toast');
 await sleep(650);
 assert.deepEqual(env.take(), [], 'and nothing more is sent for it');
 // One Play next now is announced on its own, with its Undo.
 toastEl.hidden = true;
 added(100);
 assert.equal(toastEl.hidden, false, 'one Play next after the cancel raises its own toast');
 assert.match(toastEl.innerHTML, /Undo/);
 // A short list after that folds into its own single toast.
 toastEl.hidden = true;
 A.queueNext(all.slice(0, 3));
 for (let n = 101; n <= 102; n++) added(n);
 assert.equal(toastEl.hidden, true, 'the short list is still being folded');
 added(103);
 assert.equal(toastEl.hidden, false);
 assert.match(toastEl.innerHTML, /3 songs will play next/);
 reset();
});

test('one command and one Undo token cover the whole queue selection', () => {
 reset();
 const keys = Array.from({length: 65}, (_, i) => 90 + i);
 A.removeMany(keys);
 assert.deepEqual(env.take(), [['removeMany', {entries: keys}]]);
 onNotice({kind: {kind: 'removedMany', count: 65}, undo: 123});
 assert.match(env.el('#toast').innerHTML, /65 songs removed from Up next/);
 env.el('#toast')._undo();
 assert.deepEqual(env.take(), [['undo', {scope: {kind: 'notice', token: 123}}]]);
 assert.equal(A.removeMany(Array.from({length: 16000}, (_, i) => i + 1)), false);
 assert.deepEqual(env.take(), [], 'oversized selections never send a partial edit');
});

test('preview Undo restores repeated occurrences and leaves subsequent edits alone', () => {
 reset();
 Sim.addEnd([ids[0], ids[1], ids[0], ids[2]]);
 const before = S.up.slice();
 const keys = [before[0].key, before[2].key];
 Sim.removeMany(keys);
 assert.deepEqual(S.up, before.filter(e => !keys.includes(e.key)));
 env.el('#toast')._undo();
 assert.deepEqual(S.up, before);
 Sim.removeMany(keys);
 const undo = env.el('#toast')._undo;
 Sim.move(S.up[0].key, 'down');
 const edited = S.up.slice();
 undo();
 assert.deepEqual(S.up, edited);
 reset();
});

test('batch playback ignores unavailable entries and keeps queue-only ids out of local playlists', async () => {
 reset();
 const selection = await import('../../ui/js/selection.js');
 const batch = await import('../../ui/js/batch.js');
 const [a, b] = ids;
 Lib.songs.set('temp', {...song(b), id: 'temp', transient: true});
 S.up = [
  {song: a, key: 30, unavailable: 'fileMissing'},
  {song: a, key: 31},
  {song: 'temp', key: 32},
  {song: a, key: 33}
 ];
 try {
  selection.selectEvery(true);
  assert.deepEqual(batch.selectionInfo(), {ids: [a, a, 'temp', a], play: [a, 'temp', a], like: [a], pl: [a], apple: []});
  batch.queueSelected();
  assert.deepEqual(env.take(), [a, b, a].map(id => ['addToEnd', {track: metaOf(id)}]));
 } finally { selection.clearSel(); Lib.songs.delete('temp'); reset(); }
});

test('an Apple Music sign out or an expired sign-in says what happens to the Apple songs', () => {
 reset();
 const toastEl = env.el('#toast');
 for (const [kind, says] of [
  [{ kind: 'appleCleared', reason: 'signOut', removed: 3 }, /Signed out of Apple Music\. Its songs were removed from your queue\./],
  [{ kind: 'appleCleared', reason: 'signOut', removed: 0 }, /Signed out of Apple Music\.<\/span>/],
  [{ kind: 'appleCleared', reason: 'accountChanged', removed: 1 }, /signed in\. The earlier account(?:'|&#39;)s songs were removed from your queue\./],
  [{ kind: 'appleCleared', reason: 'accountChanged', removed: 0 }, /A different Apple Music account signed in\.<\/span>/],
  [{ kind: 'appleCleared', reason: 'accountUnmatched', removed: 2 }, /could not confirm this is the same Apple Music account, so the earlier Apple songs were removed/],
  [{ kind: 'appleCleared', reason: 'accountUnmatched', removed: 0 }, /could not confirm this is the same Apple Music account\.<\/span>/],
  [{ kind: 'appleSetAside' }, /Your other songs stay\./]
 ]) {
  onNotice({ kind, undo: null });
  assert.match(toastEl.innerHTML, says);
 }
 reset();
});

test('an Up next artist name is its own link beside the jump button, never inside it', () => {
 const np = liveQueue();
 const rows = np.split('class="uprow').slice(1);
 for (const r of rows) {
  assert.match(r, /<button class="upbtn uphit" data-act="jump"[^>]*><\/button><span class="upface">/);
  assert.match(r, /<button class="textlink" data-act="go" data-route="artist" data-id="[^"]+">/);
 }
});
