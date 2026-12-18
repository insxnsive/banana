// Item 46: pure local radio scoring, Start radio and Apple Similar artists mix menus, the documented-read mix wire,
// autoplay guards and Up next pick marks, and the SoundCloud unavailable state. All host and Apple data is synthetic.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { installEnv, localId, localLibrary } from './env.mjs';

const env = installEnv();
globalThis.innerWidth = 1366; globalThis.innerHeight = 900;
const { A, onBridge } = await import('../../ui/js/host.js');
const { Lib, S, H, song, store, loadLibrary, DEFAULT_SETTINGS } = await import('../../ui/js/state.js');
const { DEMO } = await import('../../ui/js/demo.js');
const { appleTrackId, AP } = await import('../../ui/js/apple.js');
const { songMenuItems, runSongPick } = await import('../../ui/js/actions.js');
const { renderNP } = await import('../../ui/js/player/nowplaying.js');
const { resetProviderState } = await import('../../ui/js/providers.js');
const { setRoute } = await import('../../ui/js/router.js');
const { localMix, LOCAL_MIX_LIMIT, LOCAL_MIX_PER_ARTIST } = await import('../../ui/js/logic/mix.js');
const { WIRE, cleanMix, cleanMixFailed, MIX_FAILURES } = await import('../../ui/js/logic/appleWire.js');
const { RADIO, resetRadioState, autoplayNotice, isAutoplayPick, AUTOPLAY_UNAVAILABLE_SC } = await import('../../ui/js/radio.js');
const settings = await import('../../ui/js/views/settings.js');

const toastEl = env.el('#toast'), npEl = env.el('#np');
const reset = () => {
 resetRadioState();
 resetProviderState();
 setRoute({ name: 'home' });
 loadLibrary(DEMO);
 S.up = []; S.cur = null; S.playing = false; S.playPending = false; S.repeat = 'off'; S.locked = false;
 S.posMs = 0; S.at = performance.now();
 H.settings = null;
 store.settings.autoplay = false;
 store.likes.clear(); store.recent = []; store.songPlays = {};
 toastEl.hidden = true; toastEl.innerHTML = '';
 delete window.banana.appleMix;
 onBridge({ op: 'appleStatus', payload: { state: 'unavailable' } });
 env.take();
};
const connected = () => onBridge({ op: 'appleStatus', payload: { state: 'connected' } });
const setAppleMix = next => {
 window.banana.appleMix = payload => { env.calls.push(['appleMix', payload]); return typeof next === 'function' ? next(payload) : next; };
};
const appleSong = (catalog, title, extra = {}) => {
 const id = appleTrackId({ identity: { catalog }, title, artist: 'The Band', album: 'Album', durationMs: 180000, ...extra });
 song(id).appleArtists = [{ id: 'art1', name: 'The Band' }];
 return id;
};
const entry = (id, track, origin = 'pick') => ({ entry: { id, track, origin }, availability: { state: 'confirmed' } });
const appleEntry = (id, catalog, title = 'Apple ' + catalog, origin = 'pick') => entry(id, { identity: { catalog }, title, artist: 'The Band', album: 'Album', durationMs: 180000 }, origin);
const localTrack = n => ({ identity: { local: localId(n) }, title: 'Song ' + n, artist: 'Artist One', album: 'Album A', durationMs: 180000 });
const localEntry = (id, n, origin = 'pick') => entry(id, localTrack(n), origin);
const snapshot = (extra = {}) => onBridge({ op: 'snapshot', payload: { state: 'open', rev: 1, playing: true, position_ms: 0, shuffle: false, repeat: 'off', can_next: false, has_history: false, current: null, picks: [], lane: [], tail: [], ...extra } });

// ---------- pure local mix ----------

test('local radio puts the seed first, prefers same artist then same genre, uses real likes/plays and penalizes recent plays', () => {
 const albums = new Map([
  ['al.rock', { id: 'al.rock', genre: 'Rock' }], ['al.rock2', { id: 'al.rock2', genre: ' rock ' }], ['al.jazz', { id: 'al.jazz', genre: 'Jazz' }]
 ]);
 const songs = new Map([
  ['seed', { id: 'seed', artistId: 'a', albumId: 'al.rock' }],
  ['same-artist', { id: 'same-artist', artistId: 'a', albumId: 'al.jazz' }],
  ['same-genre', { id: 'same-genre', artistId: 'b', albumId: 'al.rock2' }],
  ['liked', { id: 'liked', artistId: 'c', albumId: 'al.jazz' }],
  ['played', { id: 'played', artistId: 'd', albumId: 'al.jazz' }]
 ]);
 const out = localMix('seed', {
  songs, albums, likes: new Set(['liked']), plays: { played: 12, liked: 0 }, recent: [],
  rng: () => 0.5
 });
 assert.equal(out[0], 'seed');
 assert.ok(out.indexOf('same-artist') < out.indexOf('same-genre'), 'same artist beats same genre');
 assert.ok(out.indexOf('same-genre') < out.indexOf('played'), 'same genre beats unrelated likes and plays');
 assert.ok(out.indexOf('played') < out.indexOf('liked'), 'real plays raise an unrelated song above an unplayed one');
 // A recent play lowers the score inside the same tier.
 const pair = new Map([
  ['seed', { id: 'seed', artistId: 'a', albumId: 'al.rock' }],
  ['fresh', { id: 'fresh', artistId: 'a', albumId: 'al.rock' }], ['recent', { id: 'recent', artistId: 'a', albumId: 'al.rock' }]
 ]);
 const ordered = localMix('seed', { songs: pair, albums, recent: ['recent', 'other'], rng: () => 0.5 });
 assert.ok(ordered.indexOf('fresh') < ordered.indexOf('recent'), 'the recent play is penalized');
});

test('local radio caps each artist and the mix length, skips SoundCloud/Apple, and never invents play counts from a hash', () => {
 const songs = new Map([['seed', { id: 'seed', artistId: 'a', albumId: 'al.rock' }]]);
 for (let i = 0; i < 8; i++) songs.set('same' + i, { id: 'same' + i, artistId: 'a', albumId: 'al.rock' });
 for (let i = 0; i < 40; i++) songs.set('other' + i, { id: 'other' + i, artistId: 'b' + i, albumId: 'al.rock' });
 songs.set('cloud', { id: 'cloud', artistId: 'z', albumId: 'al.rock', sc: { link: 'https://soundcloud.com/a/b' } });
 songs.set('apple', { id: 'apple', artistId: 'z', albumId: 'al.rock', apple: true });
 const albums = new Map([['al.rock', { id: 'al.rock', genre: 'Rock' }]]);
 const out = localMix('seed', { songs, albums, likes: [], plays: {}, recent: [], rng: () => 0.5 });
 assert.equal(out.length, LOCAL_MIX_LIMIT);
 assert.equal(new Set(out).size, out.length);
 assert.equal(out[0], 'seed');
 assert.equal(out.filter(id => id.startsWith('same')).length, LOCAL_MIX_PER_ARTIST - 1, 'the seed counts toward its artist cap');
 assert.equal(out.includes('cloud') || out.includes('apple'), false);
 // A missing plays entry is zero; a high hash value for the id never acts like a play count.
 const noPlays = localMix('seed', { songs, albums, likes: [], plays: {}, recent: [], perArtist: 1, rng: () => 0.5 });
 const zeroPlays = localMix('seed', { songs, albums, likes: [], plays: Object.fromEntries([...songs.keys()].map(id => [id, 0])), recent: [], perArtist: 1, rng: () => 0.5 });
 assert.deepEqual(noPlays, zeroPlays);
 // A one-song library stops cleanly at the seed.
 const tiny = new Map([['seed', songs.get('seed')]]);
 assert.deepEqual(localMix('seed', { songs: tiny, albums, rng: () => 0.5 }), ['seed']);
});

// ---------- menu and contracts ----------

test('Start radio is on local song menus and hidden for SoundCloud; Apple offers Similar artists mix only with catalog and credited artist', () => {
 reset();
 const labels = items => items.filter(x => x !== '-' && !x.heading).map(x => x.label);
 assert.ok(labels(songMenuItems('d101')).includes('Start radio'));
 const sc = { id: 'sc.radio', transient: true, title: 'Cloud', sc: { link: 'https://soundcloud.com/a/b' }, identity: { soundCloud: 'https://soundcloud.com/a/b' } };
 Lib.songs.set(sc.id, sc);
 const scItems = songMenuItems(sc.id);
 assert.equal(scItems.some(x => x.id === 'radio' || x.label === 'Start radio'), false, 'a SoundCloud row keeps Song info, copy and share but never offers Start radio');
 Lib.songs.delete(sc.id);
 const appleId = appleTrackId({ identity: { catalog: '9001' }, title: 'Apple Seed', artist: 'The Band', album: null, durationMs: 180000 });
 assert.equal(labels(songMenuItems(appleId)).includes('Similar artists mix'), false, 'Apple mix needs host-named credits');
 song(appleId).appleArtists = [{ id: 'art1', name: 'The Band' }];
 assert.ok(labels(songMenuItems(appleId)).includes('Similar artists mix'));
 const upload = appleTrackId({ identity: { libraryUpload: 'i.upload' }, title: 'Upload', artist: 'U', album: null, durationMs: 0 });
 song(upload).appleArtists = [{ id: 'art1', name: 'U' }];
 assert.equal(labels(songMenuItems(upload)).includes('Similar artists mix'), false, 'an Apple upload has no catalog seed');
 assert.deepEqual(MIX_FAILURES, ['appleUnavailable', 'appleBusy', 'notFound', 'notListed', 'empty']);
 assert.equal(WIRE.in.mix, 'appleMix'); assert.equal(WIRE.out.mix, 'appleMix'); assert.equal(WIRE.out.mixFailed, 'appleMixFailed');
 assert.deepEqual(cleanMixFailed({ request: 4, code: 'empty' }), { request: 4, code: 'empty' });
 assert.deepEqual(cleanMixFailed({ request: 4, code: 'somethingNew' }), { request: 4, code: 'appleUnavailable' });
 assert.equal(cleanMix({ request: 4, tracks: 'x' }), null);
 assert.equal(DEFAULT_SETTINGS.autoplay, false);
 const html = settings.sectionHtml('playback');
 assert.match(html, /id="lbl-autoplay">Autoplay<\/div>/);
 assert.match(html, /data-set="autoplay" aria-checked="false"/);
});

test('Start radio plays the seed first then scored local songs through playNow/playNext, with no invented hash plays', () => {
 reset();
 env.take();
 assert.equal(runSongPick('d101', 'radio'), true);
 const calls = env.take();
 assert.equal(calls[0][0], 'playNow');
 assert.deepEqual(calls[0][1].track.identity, { catalog: 'd101' }, 'the clicked song stays first');
 assert.ok(calls.length > 1 && calls.length <= 25, 'a bounded local mix follows');
 assert.ok(calls.slice(1).every(([op]) => op === 'playNext'), 'the rest are queued as Play next');
 const ids = calls.map(([, p]) => p.track.identity.catalog);
 assert.equal(new Set(ids).size, ids.length, 'no repeats');
});

test('Apple Similar artists mix sends the seed and credited artist, ignores foreign answers, drops queued songs and keeps the seed first', () => {
 reset();
 connected();
 loadLibrary({ ...DEMO, local: true });
 const seed = appleSong('9001', 'Seed');
 appleTrackId({ identity: { catalog: '9101' }, title: 'Current', artist: 'The Band', album: 'Album', durationMs: 180000 });
 snapshot({ current: appleEntry(1, '9101', 'Current') });
 env.take();
 let nextId = 40;
 setAppleMix(() => ++nextId);
 assert.equal(runSongPick(seed, 'radio'), true);
 const sent = env.take();
 assert.deepEqual(sent, [['appleMix', { seed: '9001', artist: 'art1' }]]);
 assert.equal(RADIO.pending.id, 41); assert.equal(RADIO.pending.mode, 'radio');
 // A foreign request id is not this answer.
 onBridge({ op: 'appleMix', payload: { request: 99, tracks: [{ identity: { catalog: '9999' }, title: 'Other', artist: 'X', album: null, durationMs: 1000 }] } });
 assert.equal(RADIO.pending.id, 41);
 assert.deepEqual(env.take(), []);
 const tracks = [
  { identity: { catalog: '9001' }, title: 'Seed', artist: 'The Band', album: null, durationMs: 180000 },
  { identity: { catalog: '9101' }, title: 'Already current', artist: 'The Band', album: null, durationMs: 180000 },
  { identity: { catalog: '9102' }, title: 'New song', artist: 'The Band', album: null, durationMs: 180000 },
  { identity: { catalog: '9001' }, title: 'Seed again', artist: 'The Band', album: null, durationMs: 180000 }
 ];
 onBridge({ op: 'appleMix', payload: { request: 41, tracks } });
 assert.equal(RADIO.pending, null);
 const played = env.take();
 assert.deepEqual(played.map(([op, p]) => [op, p.track.identity]), [['playNow', { catalog: '9001' }], ['playNext', { catalog: '9102' }]], 'seed first, queued current dropped, no duplicate');
 // A clean failure clears the pending request and reports an honest line.
 reset(); connected(); loadLibrary({ ...DEMO, local: true });
 const again = appleSong('9001', 'Seed'); setAppleMix(() => 77); env.take();
 assert.equal(runSongPick(again, 'radio'), true);
 const req = env.take()[0][1];
 assert.deepEqual(req, { seed: '9001', artist: 'art1' });
 onBridge({ op: 'appleMixFailed', payload: { request: 78, code: 'notFound' } });
 assert.equal(RADIO.pending.id, 77, 'a foreign failure is ignored');
 onBridge({ op: 'appleMixFailed', payload: { request: 77, code: 'notFound' } });
 assert.equal(RADIO.pending, null);
 assert.match(toastEl.innerHTML, /no top songs/);
});

// ---------- autoplay and SoundCloud ----------

test('local autoplay fires only when a new last entry starts, appends through addToEnd, and marks the new Up next rows as Autoplay', () => {
 reset();
 onBridge({ op: 'library', payload: localLibrary([{ id: 'al.a', size: 4, title: 'Album A' }]) });
 store.recent = []; store.songPlays = {}; store.likes.clear(); store.settings.autoplay = true;
 env.take();
 snapshot({ current: localEntry(701, 1) });
 const appended = env.take();
 assert.equal(appended.length, 3, 'three other local songs were appended');
 assert.ok(appended.every(([op]) => op === 'addToEnd'), 'autoplay only appends through addToEnd');
 assert.equal(appended.some(([, p]) => p.track.identity.local === localId(1)), false, 'the current song is not queued again');
 assert.deepEqual(new Set(appended.map(([, p]) => p.track.identity.local)), new Set([localId(2), localId(3), localId(4)]));
 assert.equal(RADIO.pending, null);
 // The host answers with tail entries; they are marked and draw as Banana's autoplay picks, still removable.
 const tail = [2, 3, 4].map((n, i) => localEntry(201 + i, n, 'queued'));
 snapshot({ current: localEntry(701, 1), tail });
 assert.deepEqual(env.take(), [], 'no second batch starts while the same entry keeps playing');
 assert.ok(S.up.every(e => isAutoplayPick(e.key)));
 renderNP();
 assert.equal((npEl.innerHTML.match(/class="uprow autoplay"/g) || []).length, 3);
 assert.equal((npEl.innerHTML.match(/<span class="autotag" title="Added by autoplay">Autoplay<\/span>/g) || []).length, 3);
 assert.match(npEl.innerHTML, /data-act="removeQ"/);
});

test('autoplay stays off with Repeat on, and manual Clear or a new MIDI-style pause on the same entry never refills the queue', () => {
 reset();
 onBridge({ op: 'library', payload: localLibrary([{ id: 'al.a', size: 3, title: 'Album A' }]) });
 store.recent = []; store.songPlays = {}; store.likes.clear(); store.settings.autoplay = true;
 env.take();
 // Repeat on: no autoplay batch.
 snapshot({ current: localEntry(711, 1), repeat: 'all' });
 assert.deepEqual(env.take(), []);
 // Queue starts with a pick; clearing it while the same song continues does not trigger autoplay.
 reset(); onBridge({ op: 'library', payload: localLibrary([{ id: 'al.a', size: 3, title: 'Album A' }]) });
 store.recent = []; store.songPlays = {}; store.likes.clear(); store.settings.autoplay = true; env.take();
 snapshot({ current: localEntry(712, 1), picks: [localEntry(713, 2)] });
 assert.deepEqual(env.take(), [], 'no autoplay while another song is still queued');
 A.clear();
 assert.deepEqual(env.take().map(([op]) => op), ['clearQueue']);
 snapshot({ current: localEntry(712, 1), picks: [] });
 assert.deepEqual(env.take(), [], 'Clear empties the queue without autoplay refilling it');
 // Pausing the last entry cancels a pending Apple autoplay, and resuming the same entry does not retrigger it.
 reset(); connected(); loadLibrary({ ...DEMO, local: true });
 const seed2 = appleSong('9501', 'Last Apple 2');
 store.settings.autoplay = true; setAppleMix(() => 91); env.take();
 snapshot({ current: appleEntry(802, '9501') });
 assert.deepEqual(env.take(), [['appleMix', { seed: '9501', artist: 'art1' }]]);
 assert.equal(RADIO.pending.mode, 'autoplay');
 A.toggle();
 assert.deepEqual(env.take().map(([op]) => op), ['togglePlay']);
 onBridge({ op: 'appleMix', payload: { request: 91, tracks: [{ identity: { catalog: '9501' }, title: 'Seed', artist: 'The Band', album: null, durationMs: 1000 }, { identity: { catalog: '9502' }, title: 'Later', artist: 'The Band', album: null, durationMs: 1000 }] } });
 assert.deepEqual(env.take(), [], 'a paused manual stop never lands the late autoplay batch');
 snapshot({ current: appleEntry(802, '9501'), playing: false });
 snapshot({ current: appleEntry(802, '9501'), playing: true });
 assert.deepEqual(env.take(), [], 'resuming the same entry does not start a new autoplay request');
 // Clear while an Apple autoplay request is pending cancels it and the late answer adds nothing.
 reset(); connected(); loadLibrary({ ...DEMO, local: true });
 appleSong('9510', 'Clear Apple'); store.settings.autoplay = true; setAppleMix(() => 92); env.take();
 snapshot({ current: appleEntry(803, '9510') });
 assert.deepEqual(env.take(), [['appleMix', { seed: '9510', artist: 'art1' }]]);
 A.clear();
 env.take();
 onBridge({ op: 'appleMix', payload: { request: 92, tracks: [{ identity: { catalog: '9510' }, title: 'Seed', artist: 'The Band', album: null, durationMs: 1000 }, { identity: { catalog: '9511' }, title: 'Should not land', artist: 'The Band', album: null, durationMs: 1000 }] } });
 assert.deepEqual(env.take(), [], 'Clear cancels the waiting autoplay batch');
 snapshot({ current: appleEntry(803, '9510') });
 assert.deepEqual(env.take(), [], 'Clear does not trigger autoplay for the same entry');
});

test('Apple autoplay appends after its mix answer only when the queue is still empty, drops the seed, and Clean reset does not leak', () => {
 reset(); connected(); loadLibrary({ ...DEMO, local: true });
 appleSong('9600', 'Seed'); store.settings.autoplay = true; setAppleMix(() => 120); env.take();
 snapshot({ current: appleEntry(901, '9600') });
 assert.deepEqual(env.take(), [['appleMix', { seed: '9600', artist: 'art1' }]]);
 onBridge({ op: 'appleMix', payload: { request: 120, tracks: [
  { identity: { catalog: '9600' }, title: 'Seed', artist: 'The Band', album: null, durationMs: 1000 },
  { identity: { catalog: '9601' }, title: 'One', artist: 'The Band', album: null, durationMs: 1000 },
  { identity: { catalog: '9602' }, title: 'Two', artist: 'The Band', album: null, durationMs: 1000 }
 ] } });
 const appends = env.take();
 assert.deepEqual(appends.map(([op, p]) => [op, p.track.identity]), [['addToEnd', { catalog: '9601' }], ['addToEnd', { catalog: '9602' }]], 'seed is current so only new songs append');
 // If the queue is not empty when the answer arrives, the batch is dropped.
 reset(); connected(); loadLibrary({ ...DEMO, local: true });
 appleSong('9610', 'Seed2'); store.settings.autoplay = true; setAppleMix(() => 121); env.take();
 // A first snapshot with no current does not trigger; then a snapshot with the last Apple song starts the request.
 snapshot({ current: appleEntry(902, '9610') });
 env.take();
 // Start another last entry after a song was queued before its answer: simulate a new Apple current key with an existing pick.
 appleSong('9611', 'Seed3'); store.settings.autoplay = true; setAppleMix(() => 122); env.take();
 snapshot({ current: appleEntry(903, '9611') });
 env.take();
 snapshot({ current: appleEntry(903, '9611'), picks: [entry(904, { identity: { catalog: 'd101' }, title: 'Local', artist: 'North Hall', album: null, durationMs: 1000 })] });
 onBridge({ op: 'appleMix', payload: { request: 122, tracks: [
  { identity: { catalog: '9611' }, title: 'Seed', artist: 'The Band', album: null, durationMs: 1000 },
  { identity: { catalog: '9612' }, title: 'Too late', artist: 'The Band', album: null, durationMs: 1000 }
 ] } });
 assert.deepEqual(env.take(), [], 'queue-empty guard drops the batch when something is already queued');
});

test('a SoundCloud last item with autoplay on stops quietly with the unavailable line, never sending addToEnd or appleMix', () => {
 reset(); store.settings.autoplay = true; env.take();
 const link = 'https://soundcloud.com/a/b';
 snapshot({ current: entry(801, { identity: { soundCloud: link }, title: 'Cloud Last', artist: 'Uploader', durationMs: 0 }) });
 const calls = env.take();
 assert.equal(calls.some(([op]) => op === 'addToEnd' || op === 'appleMix'), false);
 assert.equal(autoplayNotice(), AUTOPLAY_UNAVAILABLE_SC);
 assert.ok(toastEl.innerHTML.includes('Autoplay isn&#39;t available for SoundCloud links.'));
 renderNP();
 assert.ok(npEl.innerHTML.includes('Autoplay isn&#39;t available for SoundCloud links.'));
 assert.doesNotMatch(npEl.innerHTML, /Nothing queued/);
});
