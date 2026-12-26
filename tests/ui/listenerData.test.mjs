// What the listener made in Banana survives a restart: the page writes one document, the host keeps it, and the next
// start reads it back from saved.js.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import { installEnv, localId, localLibrary } from './env.mjs';

const env = installEnv();
// Each "run" loads a fresh state.js whose saved.js answers like the desktop app does.
const runs = [];
registerHooks({
  resolve(specifier, context, next) {
    const found = next(specifier, context), run = /[?]run=(\d+)$/.exec(context.parentURL || '');
    return run && specifier === './saved.js' ? { ...found, url: found.url + '?run=' + run[1] } : found;
  },
  load(url, context, next) {
    const run = /saved\.js[?]run=(\d+)$/.exec(url);
    if (!run) return next(url, context);
    return { format: 'module', shortCircuit: true, source: 'export const SAVED = ' + JSON.stringify(runs[+run[1]]) + ';' };
  }
});
async function start(data, state = 'loaded') {
  runs.push({ state, data });
  return import('../../ui/js/state.js?run=' + (runs.length - 1));
}
const { DOCUMENT_MAX, PART_BYTES, SAVE_PROBLEMS, START_PROBLEMS, listenerSaver, splitDocument } = await import('../../ui/js/logic/listenerData.js');
const read = path => readFileSync(new URL('../../' + path, import.meta.url), 'utf8');

function connect(state) {
  const parts = [], told = [];
  const saver = state.connectListenerSaver(part => {
    parts.push(part);
    if (part.part === part.parts - 1) queueMicrotask(() => saver.answer({ save: part.save, state: 'saved' }));
  }, what => told.push(what));
  return { parts, told, saver, sent: () => JSON.parse(parts.filter(p => p.save === parts.at(-1).save).map(p => p.text).join('')) };
}

test('likes, playlists, follows, counts and looks come back after a restart', async () => {
  const first = await start(null, 'fresh');
  const host = connect(first);
  first.loadLibrary(localLibrary([{ id: 'al.one', size: 3 }]));
  const { store } = first;
  store.likes.add(localId(1));
  store.playlists.push({ id: 'local.pl.a', title: 'Road trip', source: 'banana', cover: ['blank'], songIds: [localId(1), localId(2)], folderId: 'f1' });
  store.plFolders.push({ id: 'f1', title: 'Summer', open: true });
  store.follows.add('ar.one');
  store.songPlays[localId(3)] = 4;
  store.recent.unshift(localId(3));
  Object.assign(store.settings, { theme: 'light', zoom: 110, playFrom: 'soundcloud' });
  store.listSort['album:al.one'] = { key: 'title', dir: 'desc' };
  store.scLikes['https://soundcloud.com/inoqx/deafheaven'] = { title: 'DEAFHEAVEN', artist: 'inoqx', durationMs: 1000, likedAt: 5 };
  first.save();
  assert.equal(host.parts.length, 0, 'a change waits for the batch');
  first.flushSave();
  assert.equal(localStorage.getItem(first.KEY), null, 'the desktop page leaves localStorage alone');

  const again = (await start(host.sent())).store;
  assert.ok(again.likes.has(localId(1)));
  assert.deepEqual(again.playlists, JSON.parse(JSON.stringify(store.playlists)));
  assert.equal(again.plFolders[0].title, 'Summer');
  assert.ok(again.follows.has('ar.one'));
  assert.equal(again.songPlays[localId(3)], 4);
  assert.equal(again.recent[0], localId(3));
  assert.deepEqual([again.settings.theme, again.settings.zoom, again.settings.playFrom], ['light', 110, 'soundcloud']);
  assert.deepEqual(again.listSort['album:al.one'], { key: 'title', dir: 'desc' });
  assert.equal(again.scLikes['https://soundcloud.com/inoqx/deafheaven'].title, 'DEAFHEAVEN');
});

test('who listens hears of a change right before it is saved, and an error there does not stop the save', async () => {
  const state = await start(null, 'fresh');
  const host = connect(state), saved = [];
  state.beforeWrite.add(() => { throw new Error('made up'); });
  state.beforeWrite.add(() => saved.push([state.store.likes.has(localId(1)), host.parts.length]));
  state.store.likes.add(localId(1));
  state.save();
  state.flushSave();
  assert.deepEqual(saved, [[true, 0]]);
  assert.deepEqual(host.sent().likes, [localId(1)]);
});

test('an id made up for one run is neither saved nor read back', async () => {
  const state = await start({ likes: ['x1', localId(1)], recent: ['x2', localId(1)], songPlays: { x1: 9, [localId(1)]: 2 }, library: ['x3'], playlists: [{ id: 'local.pl.a', title: 'A', songIds: ['x1', localId(1)] }] });
  const { store } = state;
  assert.deepEqual([...store.likes], [localId(1)]);
  assert.deepEqual(store.recent, [localId(1)]);
  assert.deepEqual(store.songPlays, { [localId(1)]: 2 });
  assert.deepEqual(store.playlists[0].songIds, [localId(1)]);

  // A local song that plays before the library has arrived already has the id it keeps.
  const early = state.songFromMeta({ identity: { local: localId(7) }, title: 'Early', artist: 'A' });
  assert.equal(early, localId(7));
  const other = state.songFromMeta({ identity: { libraryUpload: 'i.1' }, title: 'Upload', artist: 'A' });
  assert.match(other, /^x\d+$/);
  for (const id of [early, other]) { store.likes.add(id); store.songPlays[id] = 1; store.recent.unshift(id); }
  const saved = state.listenerDocument(id => !/^x/.test(id));
  assert.deepEqual(saved.likes, [localId(1), localId(7)]);
  assert.deepEqual(saved.recent, [localId(7), localId(1)]);
  assert.deepEqual(Object.keys(saved.songPlays), [localId(1), localId(7)]);
});

test('rows of a connected account stay out of the document', async () => {
  const state = await start(null, 'fresh');
  const host = connect(state);
  const { store } = state;
  store.plOrder = ['spotify:pl.1', 'local.pl.a', 'soundcloud:pl.2', 'apple:p.3'];
  store.plPlayed = { 'spotify:pl.1': 1, 'local.pl.a': 2 };
  store.recent = ['spotify:abc', 'scl:42', localId(1)];
  store.appleSaved = [{ id: 'appleSaved:1', title: 'Private' }];
  state.save(); state.flushSave();
  const sent = host.sent();
  assert.deepEqual([sent.plOrder, sent.plPlayed, sent.recent], [['local.pl.a'], { 'local.pl.a': 2 }, [localId(1)]]);
  assert.doesNotMatch(JSON.stringify(sent), /Private|appleSaved/);
});

test('the page and the host agree on every name in the document', async () => {
  const state = await start(null, 'fresh');
  const rust = read('crates/banana-store/src/listener.rs').split('LISTENER_KEYS: &[&str] = &[')[1].split('];')[0];
  // recentSongs is written only while recently played from every source is switched on (RECENT_SONGS, on since 0.2.0).
  const { RECENT_SONGS } = await import('../../ui/js/logic/recentSongs.js');
  const names = new Set([...Object.keys(state.listenerDocument(() => true)), ...(RECENT_SONGS.on ? [] : ['recentSongs'])]);
  assert.deepEqual([...names].sort(), [...rust.matchAll(/"(\w+)"/g)].map(m => m[1]).sort());
});

test('the listener\'s own songs start at zero plays', async () => {
  const state = await start(null, 'fresh');
  state.loadLibrary(localLibrary([{ id: 'al.one', size: 1 }]));
  assert.equal(state.songPlays(localId(1)), 0);
});

test('a change made while the page is hidden is sent without waiting for a timer', async () => {
  const state = await start(null, 'fresh');
  const host = connect(state);
  document.visibilityState = 'hidden';
  try {
    state.store.likes.add(localId(1)); state.save();
    state.store.likes.add(localId(2)); state.save();
    await Promise.resolve();
    assert.equal(host.parts.length, 1, 'two changes in a row are one document');
    assert.ok(host.sent().likes.includes(localId(2)));
  } finally { delete document.visibilityState; }
});

test('a long document is cut into parts that fit a message and join again', () => {
  const texts = ['', '{}', JSON.stringify({ likes: Array.from({ length: 9000 }, (_, i) => localId(i)) }), '"'.repeat(70000), 'é\u{1F34C}'.repeat(40000), '\u{1F34C}'.repeat(40001)];
  for (const text of texts) {
    const parts = splitDocument(text);
    assert.equal(parts.join(''), text);
    for (const part of parts) {
      assert.ok(part.isWellFormed(), 'no surrogate pair is cut');
      const body = JSON.stringify({ v: 1, id: 0xffffffff, sender: 'ui', op: 'saveListenerData', payload: { save: 0xffffffff, part: 511, parts: 512, text: part } });
      assert.ok(Buffer.byteLength(body) <= 65536, 'one message holds a part');
    }
  }
  assert.ok(splitDocument('x'.repeat(DOCUMENT_MAX)).length <= 240, 'the largest document fits the message burst of the bridge');
  assert.ok(PART_BYTES < 65536);
});

function clocked() {
  let time = 0, next = 1;
  const timers = new Map(), sent = [], told = [];
  const saver = listenerSaver({
    send: part => sent.push(part), tell: what => told.push(what), now: () => time,
    later: (fn, ms) => { timers.set(next, { fn, at: time + ms }); return next++; }, cancel: id => timers.delete(id)
  });
  const pass = ms => {
    const end = time + ms;
    for (;;) {
      const due = [...timers].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      timers.delete(due[0]); time = due[1].at; due[1].fn();
    }
    time = end;
  };
  return { saver, sent, told, pass };
}

test('the same document is sent once, and a lost one again', () => {
  const { saver, sent, told, pass } = clocked();
  saver.push('{"a":1}'); saver.push('{"a":1}');
  assert.equal(sent.length, 1);
  saver.answer({ save: 1, state: 'resend' }); pass(1000);
  assert.deepEqual(sent.at(-1), { save: 2, part: 0, parts: 1, text: '{"a":1}' });
  saver.answer({ save: 1, state: 'failed' });
  assert.deepEqual(told, [], 'an answer to an older save is ignored');
  saver.answer({ save: 2, state: 'saved' }); pass(60000);
  assert.equal(sent.length, 2);

  saver.push('{"a":2}'); pass(60000);
  assert.equal(sent.length, 6, 'a host that never answers is asked three more times');
});

test('a problem is told once until a save works again', () => {
  const { saver, told } = clocked();
  saver.push('1'); saver.answer({ save: 1, state: 'failed' });
  saver.push('2'); saver.answer({ save: 2, state: 'failed' });
  assert.deepEqual(told, ['failed']);
  saver.answer({ save: 2, state: 'saved' });
  saver.push('3'); saver.answer({ save: 3, state: 'failed' });
  assert.deepEqual(told, ['failed', 'failed']);
  saver.push('x'.repeat(DOCUMENT_MAX + 1), { urgent: true });
  assert.deepEqual(told.at(-1), 'tooLarge');
});

test('a long document goes out every five seconds at most, and at once when the page goes away', () => {
  const { saver, sent, pass } = clocked();
  const long = n => 'x'.repeat(600 * 1024) + n;
  const saves = () => new Set(sent.map(p => p.save)).size;
  saver.push(long(1)); saver.push(long(2)); saver.push(long(3));
  assert.equal(saves(), 1);
  saver.answer({ save: 1, state: 'saved' }); pass(5000);
  assert.equal(saves(), 2);
  assert.ok(sent.at(-1).text.endsWith('3'));
  saver.answer({ save: 2, state: 'saved' });
  saver.push(long(4), { urgent: true });
  assert.equal(saves(), 3);
});

test('a long document that waits for its turn goes out when the page is hidden or closed', async () => {
  const { saver, sent, pass } = clocked();
  const long = n => 'x'.repeat(600 * 1024) + n;
  const saves = () => new Set(sent.map(p => p.save)).size;
  saver.push(long(1)); saver.push(long(2));
  saver.flush();
  assert.equal(saves(), 2);
  assert.ok(sent.at(-1).text.endsWith('2'));
  saver.answer({ save: 2, state: 'saved' });
  saver.flush(); pass(5000);
  assert.equal(saves(), 2, 'the same document does not go out again');

  // The same through the page: the batch timer has already run, so only the saver still holds the change.
  const state = await start(null, 'fresh');
  const host = connect(state);
  for (let i = 0; i < 16000; i++) state.store.likes.add(localId(i));
  state.save(); state.flushSave();
  state.store.likes.add(localId(99999)); state.save();
  await new Promise(r => setTimeout(r, 200));
  assert.ok(!host.sent().likes.includes(localId(99999)), 'the change waits');
  state.flushSave();
  assert.ok(host.sent().likes.includes(localId(99999)));
});

test('nothing from the demo is saved as the listener\'s own', async () => {
  for (const how of ['fresh', 'lost']) {
    const state = await start(null, how);
    const host = connect(state);
    state.save(); state.flushSave();
    const { library, likes, recent, plays, songPlays, plPlayed } = host.sent();
    assert.deepEqual({ library, likes, recent, plays, songPlays, plPlayed }, { library: [], likes: [], recent: [], plays: {}, songPlays: {}, plPlayed: {} });
  }
});

test('every problem has its words, and the browser preview has no saved module', () => {
  for (const state of ['recovered', 'lost', 'blocked', 'newer']) assert.ok(START_PROBLEMS[state], state);
  for (const state of ['failed', 'refused', 'tooLarge']) assert.ok(SAVE_PROBLEMS[state], state);
  assert.match(read('ui/js/saved.js'), /^export const SAVED = null;$/m);
  assert.deepEqual(env.calls, []);
});
