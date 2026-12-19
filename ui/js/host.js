import {LIMITS, cleanLibrary} from './logic/clean.js';
import {HOST_COLLECTION_CAP, hostArtistOrder, hostLibraryEntries, localLibraryIds} from './logic/libraryOrder.js';
import {cleanSettings} from './logic/settingsModel.js';
import {clamp, field, plural, shuffleArr} from './logic/util.js';
import {nudgeSkip, renderVolume} from './player/bar.js';
import {onPlayerChange, resetNPKey} from './player/nowplaying.js';
import {hintSongDirection, noteSongDirection} from './player/songTransition.js';
import {backStack, fwdStack, route, routeValid, setRoute} from './router.js';
import {H, Lib, S, album, artist, curSong, isLocal, loadLibrary, metaOf, position, save, seekDrag, seekMarker, song, songFromMeta, songPlays, store} from './state.js';
import {$, esc} from './ui/dom.js';
import {toast} from './ui/toast.js';
import {renderView} from './views/index.js';
import {refreshSettings} from './views/settings.js';
import {renderDemoNote, renderPlaylists} from './views/sidebar.js';
import {onLinkError, onLinkQueued, scSong} from './soundcloud.js';
import {P, PROVIDER_ACCOUNTS_LIMITS, applyProviderAccounts, isSongPlayable} from './providers.js';
import {appleEntrySong, beginQueueArt, endQueueArt, onAppleError, onAppleResults, onAppleSearchArt, onAppleSearchFailed, onAppleStatus, refreshSearchArt} from './apple.js';
import {onAppleArtistArt, onAppleArtistFailed, onAppleArtistPage, onAppleTrackArtists} from './appleArtist.js';
import {onAppleBrowseArt, onAppleBrowseFailed, onAppleBrowseMeta, onAppleBrowsePage, onAppleBrowseState} from './appleBrowse.js';
import {onAppleHiResArt} from './appleHiRes.js';
import {WIRE} from './logic/appleWire.js';

// The only module that talks to the desktop host (window.banana), plus the silent demo engine.
/* ---------- Player model: preview engine or the Rust host ---------- */
export const live = typeof window.banana === 'object' && window.banana !== null && typeof window.banana.onMessage === 'function';

export function send(op, payload) {
 try { const f = window.banana[op]; if (typeof f !== 'function') return null; return payload === undefined ? f.call(window.banana) : f.call(window.banana, payload); }
 catch { console.warn('banana bridge: ' + op + ' failed'); return null; }
}
/* The most songs one batch queues after the one it starts, or adds to Up next. A longer action sends the rest in paced
   batches (see queueTracks), so a long list reaches the queue in full without flooding the bridge or blocking the page. */
export const QUEUE_CAP = 60;
// One batch per half second matches the desktop bridge's message refill rate.
const QUEUE_BATCH_MS = 500;
export let Q = null;
const quietGroups = [];
// A bulk action sends many commands; fold the matching host notices into one message per action across every paced batch.
export function quiet(n, kind, text) {
 if (!(n > 0)) { quietGroups.length = 0; Q = null; return; }
 const batches = Math.max(0, Math.ceil(n / QUEUE_CAP) - 1);
 const group = {left: n, kind, text, until: performance.now() + 4000 + batches * QUEUE_BATCH_MS};
 quietGroups.push(group);
 Q = group;
}
/* Host commands for a long list go QUEUE_CAP at a time, one batch per QUEUE_BATCH_MS. Jobs keep their own order: Play
   next builds from the end of the list, Add to queue from the start. */
const queueJobs = [];
let queueTimer = 0;
function queueTracks(op, tracks, reverse) {
 if (!tracks.length) return;
 queueJobs.push({op, tracks, reverse, sent: 0});
 pumpQueueJobs();
}
function pumpQueueJobs() {
 if (queueTimer) return;
 let budget = QUEUE_CAP;
 while (budget > 0 && queueJobs.length) {
  const job = queueJobs[0];
  const take = Math.min(budget, job.tracks.length - job.sent);
  for (let n = 0; n < take; n++) {
   const index = job.reverse ? job.tracks.length - 1 - job.sent : job.sent;
   send(job.op, {track: job.tracks[index]});
   job.sent++;
  }
  budget -= take;
  if (job.sent >= job.tracks.length) queueJobs.shift();
 }
 if (queueJobs.length) queueTimer = setTimeout(() => { queueTimer = 0; pumpQueueJobs(); }, QUEUE_BATCH_MS);
}
/* Starting playback or clearing the queue drops songs still waiting from an earlier bulk action, so they cannot land in
   the new queue after the user already moved on. */
function cancelQueueJobs() {
 queueJobs.length = 0;
 if (queueTimer) { clearTimeout(queueTimer); queueTimer = 0; }
}

export const Sim = {
 hist: [], list: [], key: 0,
 entry(id) { return {key: ++this.key, song: id}; },
 // Like the host: unshuffled runs forward from the start; shuffled plays the start, then every other song.
 start(ids, at, src) { if (!ids.length) return; noteSongDirection('next'); this.list = ids.slice(); const order = S.shuffle ? shuffleArr(ids.filter((_, i) => i !== at)) : ids.slice(at + 1); if (S.cur) this.hist.push(S.cur.song); S.cur = this.entry(ids[at]); S.up = order.map(id => this.entry(id)); S.source = src; S.posMs = 0; S.playing = true; S.at = performance.now(); this.sync(); played(ids[at]); },
 now(id) { noteSongDirection('next'); if (S.cur) this.hist.push(S.cur.song); S.cur = this.entry(id); S.posMs = 0; S.playing = true; S.at = performance.now(); this.sync(); played(id); },
 next(ids) { S.up = ids.map(id => this.entry(id)).concat(S.up); this.sync(); },
 addEnd(ids) { S.up = S.up.concat(ids.map(id => this.entry(id))); this.sync(); },
 move(key, dir) { const i = S.up.findIndex(e => e.key === key), j = dir === 'up' ? i - 1 : dir === 'down' ? i + 1 : -1; if (i < 0 || j < 0 || j >= S.up.length) return; const row = S.up[i]; S.up[i] = S.up[j]; S.up[j] = row; this.sync(); },
 toggle() { if (!S.cur) { const r = store.recent[0]; if (r && song(r)) this.now(r); return; } S.posMs = position(); S.at = performance.now(); S.playing = !S.playing; this.sync(); },
 skip(auto) {
  noteSongDirection('next');
  if (auto && S.repeat === 'one' && S.cur) { S.posMs = 0; S.at = performance.now(); this.sync(); return; }
  if (!S.up.length && S.repeat === 'all' && this.list.length) { S.up = (S.shuffle ? shuffleArr(this.list) : this.list).map(id => this.entry(id)); }
  if (!S.up.length) { if (S.cur) { S.posMs = 0; S.playing = false; S.at = performance.now(); this.sync(); } return; }
  if (S.cur) this.hist.push(S.cur.song);
  S.cur = S.up.shift(); S.posMs = 0; S.at = performance.now(); if (!auto) S.playing = true; this.sync(); played(S.cur.song);
 },
 prev() { noteSongDirection('prev'); if (position() > 3000 || !this.hist.length) { S.posMs = 0; S.at = performance.now(); this.sync(); return; } if (S.cur) S.up.unshift(S.cur); S.cur = this.entry(this.hist.pop()); S.posMs = 0; S.at = performance.now(); S.playing = true; this.sync(); },
 seek(ms) { S.posMs = ms; S.at = performance.now(); this.sync(); },
 jump(key) { noteSongDirection('next'); const i = S.up.findIndex(e => e.key === key); if (i < 0) return; if (S.cur) this.hist.push(S.cur.song); S.cur = S.up[i]; S.up = S.up.slice(i + 1); S.posMs = 0; S.playing = true; S.at = performance.now(); this.sync(); played(S.cur.song); },
 remove(key) { S.up = S.up.filter(e => e.key !== key); this.sync(); },
 // Moves queue entry `key` to index `to` of Up next (the drag reorder); insert() puts new songs at an index.
 moveTo(key, to) { const i = S.up.findIndex(e => e.key === key); if (i < 0 || to < 0 || to >= S.up.length) return false; const [e] = S.up.splice(i, 1); S.up.splice(to, 0, e); this.sync(); return true; },
 insert(ids, at) { S.up.splice(Math.max(0, Math.min(at, S.up.length)), 0, ...ids.map(id => this.entry(id))); this.sync(); },
 clear() { S.up = []; this.sync(); },
 setShuffle(on) { S.shuffle = on; if (on) S.up = shuffleArr(S.up); this.sync(); },
 setRepeat(m) { S.repeat = m; this.sync(); },
 sync() { S.canNext = S.up.length > 0 || (S.repeat === 'all' && this.list.length > 0); S.hasHistory = this.hist.length > 0; persistResume(); onPlayerChange(); }
};
export function persistResume() { if (!store.settings.resume || !S.cur) return; store.resume = {song: S.cur.song, posMs: Math.round(position()), up: S.up.slice(0, 100).map(e => e.song)}; save(); }
export function played(id) {
 // A SoundCloud or Apple Music item lives only in this queue: it is not added to recents or play counts.
 const s = song(id); if (!s || s.sc || s.apple) return;
 store.recent = [id].concat(store.recent.filter(x => x !== id)).slice(0, 50);
 if (s.artistId) store.plays[s.artistId] = (store.plays[s.artistId] || 0) + 1;
 store.songPlays[id] = songPlays(id) + 1;
 save();
}

/* Actions: one surface for the UI, two engines behind it */
export const A = {
 playList(ids, at = 0, src = null, shuffle = false, pick = false) {
  const contextPlaylist = src && src.kind === 'playlist' ? Lib.playlists.get(src.id) : null;
  const playable = [];
  let pickedAt = -1;
  for (const [index, id] of ids.entries()) {
   if (!isSongPlayable(contextPlaylist, song(id))) continue;
   if (index === at) pickedAt = playable.length;
   playable.push(id);
  }
  if (!playable.length || (pick && pickedAt < 0)) return;
  noteSongDirection('next');
  // The host only accepts a position in its full playlist. Send explicit tracks for a subset.
  const wholePlaylist = contextPlaylist && playable.length === contextPlaylist.songIds.length &&
   playable.every((id, index) => id === contextPlaylist.songIds[index]);
  ids = playable;
  at = Math.max(0, pickedAt);
  if (shuffle) at = Math.floor(Math.random() * ids.length);
  if (src && src.kind === 'playlist') { store.plPlayed[src.id] = Date.now(); save(); renderPlaylists(); }
  if (!live) { if (shuffle !== S.shuffle && shuffle) Sim.setShuffle(true); Sim.start(ids, at, src); return; }
  cancelQueueJobs();
  if (shuffle && !S.shuffle) send('setShuffle', {on: true});
  if (wholePlaylist && !contextPlaylist.local) { send('startCollection', {source: {kind: 'playlist', id: src.id, title: src.title}, startAt: at}); return; }
  // Albums the host library marks as collections start on the host, which fills the tracks itself. A filtered or
  // reordered table keeps the explicit track path so the queue matches what is on screen.
  const al = src && src.kind === 'album' ? album(src.id) : null;
  const wholeAlbum = al && al.collection === true && ids.length === al.songIds.length && ids.every((id, index) => id === al.songIds[index]);
  if (wholeAlbum) { send('startCollection', {source: {kind: 'album', id: src.id, title: src.title}, startAt: at}); return; }
  // A local library host fills an artist from its albums in library order, each album in track order.
  // Play starts at the top of that order; a picked song starts at its own place in it.
  const ar = src && src.kind === 'artist' && isLocal() ? artist(src.id) : null;
  if (ar) { const order = hostArtistOrder(Lib, ar.id); const startAt = shuffle ? Math.floor(Math.random() * order.length) : pick ? Math.max(0, order.indexOf(ids[at])) : 0; send('startCollection', {source: {kind: 'artist', id: ar.id, title: ar.name}, startAt}); return; }
  // A local library host plays the whole library in its own order, up to its first HOST_COLLECTION_CAP
  // songs, and takes the start as a place in the album lists it sent. Shuffle starts at a random song
  // inside the cap. A filtered or reordered view sends its visible tracks instead.
  if (src && src.kind === 'library' && isLocal()) {
   const full = localLibraryIds(Lib);
   const wholeLibrary = ids.length === full.length && ids.every((id, index) => id === full[index]);
   if (wholeLibrary) {
    const ok = hostLibraryEntries(Lib).filter(e => e.full < HOST_COLLECTION_CAP);
    const e = shuffle ? ok[Math.floor(Math.random() * ok.length)] : pick ? ok.find(x => x.id === ids[at]) : ok[0];
    if (e) { send('startCollection', {source: {kind: 'library', id: 'library', title: 'Library'}, startAt: e.at}); return; }
   }
  }
  // Artists, liked songs, the library and local playlists have no host collection: play the pick, then queue the whole
  // rest in order, in paced batches when it is longer than one batch.
  const rest = shuffle ? shuffleArr(ids.filter((_, i) => i !== at)) : ids.slice(at + 1);
  const tracks = rest.map(metaOf).filter(Boolean);
  quiet(tracks.length, 'added', src ? 'Playing ' + src.title : '');
  const m = metaOf(ids[at]); if (m) send('playNow', {track: m, origin: 'pick'});
  queueTracks('playNext', tracks, true);
 },
 playSong(id, ctx, rowIndex) {
  const playlist = ctx && ctx.src && ctx.src.kind === 'playlist' ? Lib.playlists.get(ctx.src.id) : null;
  if (!isSongPlayable(playlist, song(id))) return;
  if (ctx && ctx.ids) {
   const i = ctx.ids[rowIndex] === id ? rowIndex : ctx.ids.indexOf(id);
   if (i >= 0) return A.playList(ctx.ids, i, ctx.src, false, true);
  }
  noteSongDirection('next');
  if (!live) return Sim.now(id);
  cancelQueueJobs();
  const m = metaOf(id); if (m) send('playNow', {track: m, origin: 'pick'});
 },
 queueNext(ids, playlist = null) {
  ids = ids.filter(id => isSongPlayable(playlist, song(id)));
  if (!ids.length) return;
  if (!live) {
   Sim.next(ids);
   toast(ids.length === 1 ? 'Playing ' + song(ids[0]).title + ' next' : ids.length + ' songs will play next');
   return;
  }
  const tracks = ids.map(metaOf).filter(Boolean);
  if (!tracks.length) return;
  if (tracks.length > 1) quiet(tracks.length, 'added', tracks.length + ' songs will play next');
  queueTracks('playNext', tracks, true);
 },
 /* Add to queue appends after every Play next pick and the collection lane. Host commands are sent in list order because each
    one joins the end, unlike queueNext which sends last-first to build a front-inserted run. */
 addToQueue(ids, playlist = null) {
  ids = ids.filter(id => isSongPlayable(playlist, song(id)));
  if (!ids.length) return;
  if (!live) {
   Sim.addEnd(ids);
   toast(ids.length === 1 ? 'Added ' + song(ids[0]).title + ' to the end of the queue' : ids.length + ' songs added to the end of the queue');
   return;
  }
  const tracks = ids.map(metaOf).filter(Boolean);
  if (!tracks.length) return;
  if (tracks.length > 1) quiet(tracks.length, 'addedAtEnd', tracks.length + ' songs added to the end of the queue');
  queueTracks('addToEnd', tracks, false);
 },
 toggle() { if (live) send('togglePlay'); else Sim.toggle(); },
 next() { noteSongDirection('next'); nudgeSkip('next'); if (live) send('next'); else Sim.skip(false); },
 // Previous after more than 3 s into a song only restarts it: no nudge, and no cover motion since the song does not change.
 prev() { seekMarker.count++; noteSongDirection('prev'); if (position() <= 3000) nudgeSkip('prev'); if (live) send('previous'); else Sim.prev(); },
 seekPreview(ms) { seekMarker.count++; if (live) send('seekPreview', {position_ms: Math.round(ms)}); },
 seek(ms) { ms = Math.round(ms); seekMarker.count++; if (live) { send('seekCommit', {position_ms: ms}); S.posMs = ms; S.at = performance.now(); } else Sim.seek(ms); },
 seekCancel() { if (live) send('seekCancel'); },
 jump(key) { noteSongDirection('next'); if (live) send('jump', {entry: key}); else Sim.jump(key); },
 move(key, direction) { if (direction !== 'up' && direction !== 'down') return; if (live) send('move', {entry: key, direction}); else Sim.move(key, direction); },
 remove(key) { if (live) send('remove', {entry: key}); else Sim.remove(key); },
 // Moves a queue entry so it sits just before entry `beforeKey` (null: at the end of its own zone), for the drag reorder and the
 // keyboard step. The core moves entries only inside a zone (Play next picks, one collection source, the Add to queue tail). A live
 // host with the moveTo op does the whole move in ONE command: one Undo step and one notice however far the song travels (a
 // command per place would fill the five-step Undo stack and Undo would move it back one place). A move that would leave its
 // zone is refused here, before anything is sent, so the page never shows an order the host will not have. A host without
 // moveTo still takes the one-place step. A.move(key, 'up' | 'down') is the row arrow.
 canMove() { return !live || hasOp('moveTo') || hasOp('move'); },
 reorder(key, beforeKey = null) {
  const from = S.up.findIndex(e => e.key === key);
  if (from < 0 || !A.canMove()) return false;
  let before = beforeKey, to = before === null ? S.up.length - 1 : S.up.findIndex(e => e.key === before);
  if (to < 0) return false;
  const zone = S.up[from].zone;
  if (live && zone) {
   // The last entry of its own zone: "the end" and a drop on the edge of the next zone both mean just after it.
   let last = from; S.up.forEach((e, i) => { if (e.zone === zone) last = i; });
   if (before !== null && S.up[to].zone !== zone) { if (to === last + 1 && last > from) { before = null; to = last; } else return false; }
   else if (before === null) to = last;
  }
  if (before !== null && from < to) to--;
  if (to === from) return false;
  if (!live) return Sim.moveTo(key, to);
  if (!hasOp('moveTo') && Math.abs(to - from) !== 1) return false;
  // The page shows the new order at once; the host's next queue snapshot confirms it or puts the entry back.
  const [e] = S.up.splice(from, 1); S.up.splice(to, 0, e); onPlayerChange();
  if (hasOp('moveTo')) send('moveTo', {entry: key, before});
  else send('move', {entry: key, direction: to < from ? 'up' : 'down'});
  return true;
 },
 // Adds songs to Up next. In the demo player they go to `at` (an index); a live host has no insert command, so they join the
 // end of the queue (Add to queue) and the row arrows or a drag reorder them from there.
 queueAt(ids, at) {
  if (live) { A.addToQueue(ids); return; }
  ids = ids.filter(id => isSongPlayable(null, song(id)));
  if (!ids.length) return;
  Sim.insert(ids, at);
  toast(ids.length === 1 ? 'Added ' + song(ids[0]).title + ' to the queue' : ids.length + ' songs added to the queue');
 },
 clear() { if (!S.up.length) return; if (!live) { Sim.clear(); toast('Up next cleared'); return; } cancelQueueJobs(); send('clearQueue'); },
 shuffle() { const on = !S.shuffle; if (live) send('setShuffle', {on}); else Sim.setShuffle(on); },
 repeat() { const m = {off: 'all', all: 'one', one: 'off'}[S.repeat] || 'off'; if (live) send('setRepeat', {mode: m}); else Sim.setRepeat(m); },
 // `silent` updates the page only (a slider drag between two sends); the release sends the final value.
 volume(v, muted, silent = false) {
  S.volume = clamp(Math.round(v), 0, 100);
  S.muted = !!muted || S.volume === 0;
  S.volumeEdited = true;
  if (live && !silent) send('setVolume', {percent: S.volume, muted: S.muted});
  renderVolume();
 },
 skipUnavailable(key) { noteSongDirection('next'); if (live) send('skipUnavailable', {entry: key}); },
 retry(key) { if (live) send('retryEntry', {entry: key}); }
};

/* ---------- Live bridge adapter ---------- */
export const L = {prompt: null, query: 0, results: null};
/* Availability is internally tagged on the wire: {state:"queued"|"checking"|"confirmed"} or
   {state:"unavailable", reason:"fileMissing"|...}. Anything malformed reads as available. */
export function entryOf(v) {
 const e = v && v.entry; if (!e) return null;
 const av = v.availability, state = av && typeof av === 'object' ? av.state : av;
 const unavailable = state === 'unavailable' ? (typeof av.reason === 'string' && av.reason ? av.reason : 'unavailable') : null;
 return {key: e.id, song: scSong(e) || appleEntrySong(v) || songFromMeta(e.track), unavailable, checking: state === 'checking'};
}
/* Last position sample the core reported for the current Apple item, to tell a real clock correction from a
   metadata-only snapshot that repeats the core's last position. */
let appleSample = {key: null, ms: null};
/* Up next is one flat list, but the core only reorders inside a group: Play next picks, one collection source, and the
   Add to queue tail. Each live entry remembers its zone so the row arrows disable exactly where Move would be refused. */
function upEntry(v, zone) { const e = entryOf(v); if (e) e.zone = zone; return e; }
function collectionSourceZone(v) {
 const src = v && v.entry && v.entry.origin && v.entry.origin.source && v.entry.origin.source.source;
 return src && typeof src === 'object' ? String(src.kind) + ':' + String(src.id) : '';
}
function laneZone(v) { const src = collectionSourceZone(v); return src ? 'l:' + src : 'l'; }
/* A Keep your queue Add all can put collection rows after the Add to queue tail; their own source is their zone there too. */
function tailZone(v) { const src = collectionSourceZone(v); return src ? 't:' + src : 't'; }
export function applySnapshot(p) {
 const open = !!p && p.state === 'open';
 const prevKey = S.cur && S.cur.key;
 const prevSong = curSong();
 const prevSongId = prevSong ? prevSong.id : null;
 const prevPlaying = S.playing, prevPending = S.playPending;
 const heldPos = position();
 S.locked = !open;
 beginQueueArt();
 S.cur = open && p.current ? entryOf(p.current) : null;
 S.up = open ? [].concat(
  (p.picks || []).map(v => upEntry(v, 'p')),
  (p.lane || []).map(v => upEntry(v, laneZone(v))),
  (p.tail || []).map(v => upEntry(v, tailZone(v)))
 ).filter(Boolean) : [];
 // Previous puts the old current queue entry back at the front of its queue group; that exact entry id (not
 // the song identity, which may repeat later in the queue) tells a media-key Previous from any other snapshot
 // that changes the song (those default to Next).
 if (open && prevKey != null && prevSongId && S.cur && S.cur.song !== prevSongId && S.up.some(e => e.key === prevKey)) hintSongDirection('prev');
 const artChanged = endQueueArt();
 if (open) onLinkQueued([p.current].concat(p.picks || []).map(v => v && v.entry));
 S.playing = open && !!p.playing;
 S.playPending = open && !!field(p, 'playPending', 'play_pending');
 const now = performance.now();
 if (!seekDrag) {
  const snapMs = open ? +field(p, 'positionMs', 'position_ms') || 0 : 0;
  const sameApple = !!(open && prevSong && prevSong.apple && S.cur && S.cur.key === prevKey && curSong() && curSong().apple);
  // A different snapshot position for the same Apple item is a new sample from the core (a seek or a clock
  // correction); an equal position is a metadata-only snapshot repeating the core's last known position.
  const freshSample = !(sameApple && appleSample.key === S.cur.key) || appleSample.ms !== snapMs;
  if (!open) { S.posMs = 0; S.at = now; }
  else if (sameApple && S.playing && !S.playPending) {
   if (prevPlaying && !prevPending) {
    // Already running: a new sample moves the clock either way (buffer recovery can correct it down); a repeated
    // metadata snapshot never rewinds it.
    if (freshSample) { S.posMs = snapMs; S.at = now; }
   } else {
    // First confirmation after pending, or Play after a pause: start from the held position, never a stale zero.
    S.posMs = Math.max(snapMs, heldPos); S.at = now;
   }
  } else if (sameApple && S.playPending) {
   // Hold the position while Apple Music starts; the clock does not rise before confirmation, and a new occurrence
   // of the same item may start again from zero.
   S.posMs = snapMs; S.at = now;
  } else {
   S.posMs = snapMs; S.at = now;
  }
  appleSample = open && S.cur && curSong() && curSong().apple ? {key: S.cur.key, ms: snapMs} : {key: null, ms: null};
 }
 S.shuffle = open && !!p.shuffle; S.repeat = open ? (p.repeat || 'off') : 'off';
 S.canNext = open && !!field(p, 'canNext', 'can_next'); S.hasHistory = open && !!field(p, 'hasHistory', 'has_history');
 S.undo = open ? p.undo || null : null;
 const src = open ? field(p, 'laneSource', 'lane_source') : null; S.source = src || null;
 if (S.cur && S.cur.key !== prevKey) played(S.cur.song);
 if (!open && $('#keep').open) { L.prompt = null; $('#keep').close(); }
 if (!open) { const clearQDialog = $('#clearQ'); if (clearQDialog && clearQDialog.open) clearQDialog.close(); }
 onPlayerChange();
 if (artChanged) refreshSearchArt();
}
export const NOTICE = {
 added: k => 'Added ' + k.title + (k.then ? ' · Then ' + k.then : ' · Next in queue'),
 addedToEnd: k => k.added + ' added to the end', addedAtEnd: k => 'Added ' + k.title + ' · At the end of the queue',
 cleared: k => 'Cleared ' + k.count + (k.count === 1 ? ' song' : ' songs') + ' from Up next',
 nothingNew: () => 'All songs already queued',
 removed: k => k.title + ' removed', moved: k => k.title + ' moved to ' + k.position, jumped: k => 'Jumped to ' + k.title,
 started: k => 'Started ' + field(k, 'sourceTitle', 'source_title'),
 undoApplied: () => 'Undone', undoUnavailable: () => 'That change can no longer be undone', nothingToUndo: () => 'Nothing to undo',
 endOfQueue: () => 'End of queue', playbackCorrected: k => 'Now playing ' + field(k, 'nowTitle', 'now_title') + '. The queue was updated to match.',
 playerRestarted: () => 'The player restarted. Your queue is intact. Press play to continue.',
 accountSuspended: () => 'Sign in again to keep listening. Your queue is paused.',
 accountCleared: () => 'Signed out. This session was cleared.'
};
export function onNotice(p) {
 const k = p && p.kind; if (!k || !NOTICE[k.kind]) return;
 const now = performance.now();
 for (let i = quietGroups.length - 1; i >= 0; i--) if (now >= quietGroups[i].until) quietGroups.splice(i, 1);
 if (Q && !quietGroups.includes(Q)) Q = quietGroups[quietGroups.length - 1] || null;
 for (let i = 0; i < quietGroups.length; i++) {
  const q = quietGroups[i];
  if (k.kind !== q.kind) continue;
  if (--q.left <= 0) {
   quietGroups.splice(i, 1); Q = quietGroups[quietGroups.length - 1] || null;
   if (q.text) toast(q.text);
  }
  return;
 }
 toast(NOTICE[k.kind](k), p.undo != null ? () => send('undo', {scope: {kind: 'notice', token: p.undo}}) : null);
}
export function onPrompt(p) {
 if (!p || p.id === undefined) return;
 if (L.prompt) send('resolveKeepQueue', {prompt: L.prompt, choice: 'cancel'});
 L.prompt = p.id;
 const src = p.source || {}, total = +p.total || 0, already = +field(p, 'alreadyQueued', 'already_queued') || 0, picks = +field(p, 'survivingPicks', 'surviving_picks') || 0;
 const d = $('#keep');
 d.innerHTML = '<div class="prompt"><h2 id="keepTitle">Keep your queue?</h2><p>' + esc(src.title || 'This playlist') + ': ' + already + ' of ' + total + ' songs are already playing or queued. Start instead keeps ' + plural(picks, 'song', 'songs') + ' you picked and replaces the rest.</p><div class="acts"><button class="btn primary" data-keep="startInstead">Start instead</button><button class="btn ghost" data-keep="addAll">Add all</button><button class="btn ghost" data-keep="addOnlyNew"' + (field(p, 'onlyNewEnabled', 'only_new_enabled') === false ? ' disabled' : '') + '>Add only new</button><button class="btn ghost" data-keep="cancel">Cancel</button></div></div>';
 if (!d.open) d.showModal();
}
export function onResults(p) {
 const qid = field(p, 'queryId', 'query_id');
 if (qid !== L.query) return;
 L.results = ((p && p.tracks) || []).map(songFromMeta);
 if (route.name === 'search') renderView({keepFocus: true});
}
/* A host library replaces the embedded demo. Queue entries keep their songs by identity,
   the current page stays if its album, artist or playlist still exists, otherwise Home. */
export function applyLibrary(data) {
 const entries = [S.cur].concat(S.up).filter(Boolean).map(e => [e, metaOf(e.song)]);
 loadLibrary(data);
 for (const [e, m] of entries) if (m) e.song = songFromMeta(m);
 const keep = x => routeValid(x.route);
 backStack.splice(0, backStack.length, ...backStack.filter(keep));
 fwdStack.splice(0, fwdStack.length, ...fwdStack.filter(keep));
 if (!routeValid(route)) setRoute({name: 'home'});
 renderDemoNote();
 resetNPKey();
 renderView({keepFocus: true}); renderPlaylists(); onPlayerChange();
 if ($('#settings').open) refreshSettings();
}
/* The desktop drops host replies until the page has finished loading, so a request sent during script
   start can be lost. The library and the settings are each asked for again once host messages arrive,
   and on two timers, but at most PULL_TRIES times until an answer comes. An applied library refills the
   tries, so a later re-ask (a paging gap, an unknown generation, a finished scan) is bounded the same way. */
export const PULL_TRIES = 4, PULL_GAP_MS = 250;
export const pullState = op => ({op, got: false, left: PULL_TRIES, at: -Infinity});
export const LIB = pullState('requestLibrary'), SET = pullState('requestSettings');
export function pull(P) {
 if (!live || P.got || P.left <= 0 || typeof window.banana[P.op] !== 'function') return false;
 if (P === LIB && PG.gen !== null) return false;
 const now = performance.now();
 if (now - P.at < PULL_GAP_MS) return false;
 P.at = now; P.left--;
 send(P.op);
 return true;
}
export const requestLibrary = () => pull(LIB);
export const requestSettings = () => pull(SET);
export function libraryArrived() { LIB.got = true; LIB.left = PULL_TRIES; }
export function reaskLibrary() { LIB.got = false; if (!pull(LIB) && LIB.left > 0) setTimeout(requestLibrary, PULL_GAP_MS); }
/* An error reply soon after an unanswered request is the host saying it cannot serve it, not the user's doing. */
export const recentPull = () => { const now = performance.now(); return [LIB, SET].some(P => !P.got && now - P.at < 1500); };

/* Paged library: libraryBegin opens a generation, pages arrive with seq 0..n and the last one swaps
   the library in. A gap, an unknown generation or a stalled transfer drops the staging and asks again;
   pages of an older generation are ignored. */
export const PG = {gen: null, demo: false, next: 0, parts: null, applied: null, timer: 0};
export const PAGE_STALL_MS = 3000;
export const u32 = v => Number.isInteger(v) && v >= 0 && v <= 0xffffffff;
export function dropStaging() { clearTimeout(PG.timer); PG.gen = null; PG.parts = null; PG.next = 0; }
export function armStall() { clearTimeout(PG.timer); const gen = PG.gen; PG.timer = setTimeout(() => { if (PG.gen === gen) { dropStaging(); reaskLibrary(); } }, PAGE_STALL_MS); }
export function onLibraryBegin(p) {
 if (!p || !u32(p.gen)) return;
 if (LIB.got && PG.applied !== null && p.gen <= PG.applied) return;
 dropStaging();
 PG.gen = p.gen; PG.demo = p.demo === true; PG.parts = {artists: [], albums: [], songs: [], playlists: []};
 armStall();
}
export function onLibraryPage(p) {
 if (!p || !u32(p.gen)) return;
 if (PG.gen === null || p.gen !== PG.gen) {
  if (PG.gen === null ? PG.applied !== null && p.gen <= PG.applied : p.gen < PG.gen) return;
  dropStaging(); reaskLibrary(); return;
 }
 if (p.seq !== PG.next) { dropStaging(); reaskLibrary(); return; }
 for (const k of ['artists', 'albums', 'songs', 'playlists']) {
  const add = p[k]; if (add === undefined) continue;
  if (!Array.isArray(add) || PG.parts[k].length + add.length > LIMITS[k]) { dropStaging(); return; }
  const to = PG.parts[k]; for (let i = 0; i < add.length; i++) to.push(add[i]);
 }
 PG.next++;
 if (p.last !== true) { armStall(); return; }
 const raw = {demo: PG.demo, local: !PG.demo, ...PG.parts, related: {}}, gen = PG.gen;
 dropStaging(); PG.applied = gen;
 libraryArrived(); applyLibrary(cleanLibrary(raw));
}

export function onSettings(p) {
 const s = cleanSettings(p); if (!s) return;
 const prev = H.settings; H.settings = s; SET.got = true;
 // Settings replies can arrive after a newer slider or mute action.
 if (!S.volumeEdited) { S.volume = s.volume; S.muted = s.muted; }
 renderVolume();
 // A finished scan or a switch between the demo and local music means a new library: ask for it.
 if (prev && (prev.mode !== s.mode || (prev.scan && prev.scan.state === 'scanning' && !(s.scan && s.scan.state === 'scanning')))) { LIB.left = Math.max(LIB.left, 1); reaskLibrary(); }
 if ($('#settings').open) refreshSettings();
}
export function onBridge(m) {
 if (typeof m === 'string') { try { m = JSON.parse(m); } catch { return; } }
 if (!m || typeof m !== 'object') return;
 try {
  switch (m.op) {
   case 'snapshot': applySnapshot(m.payload); break;
   case 'notice': onNotice(m.payload); break;
   case 'prompt': onPrompt(m.payload); break;
   case 'searchResults': onResults(m.payload); break;
   case 'library': if (m.payload && typeof m.payload === 'object' && Array.isArray(m.payload.songs)) { dropStaging(); libraryArrived(); applyLibrary(cleanLibrary(m.payload)); } break;
   case 'libraryBegin': onLibraryBegin(m.payload); break;
   case 'libraryPage': onLibraryPage(m.payload); break;
   case 'settings': onSettings(m.payload); break;
   // Future host contract (no host advertises this op yet):
   // {services:[{id:'apple'|'spotify'|'soundcloud', status:'connected'|'syncFailed'|'disconnected',
   //   account?: display name only, never an email or token (max 64 characters),
   //   likedIds?: [song id string, max 128 characters, at most 500]}]}
   // Bound the envelope here before cleaning: plain object with at most 8 service entries.
   case 'providerAccounts': {
    const payload = m.payload;
    const services = payload && typeof payload === 'object' && !Array.isArray(payload) ? payload.services : null;
    if (!Array.isArray(services) || services.length > PROVIDER_ACCOUNTS_LIMITS.services) break;
    const bound = s => s && typeof s === 'object' && !Array.isArray(s)
     && typeof s.id === 'string' && s.id.length <= PROVIDER_ACCOUNTS_LIMITS.serviceIdChars
     && (s.account === undefined || (typeof s.account === 'string' && s.account.length <= PROVIDER_ACCOUNTS_LIMITS.accountChars))
     && (s.likedIds === undefined || (Array.isArray(s.likedIds) && s.likedIds.length <= PROVIDER_ACCOUNTS_LIMITS.likedIds && s.likedIds.every(x => typeof x === 'string' && x.length <= PROVIDER_ACCOUNTS_LIMITS.likedIdChars)));
    if (!services.every(bound)) break;
    if (applyProviderAccounts({services})) {
     P.remoteActions = hasOp('providerAction');
     renderPlaylists();
     if (route.name === 'playlist' || route.name === 'liked') renderView({keepFocus: true});
     if ($('#settings').open) refreshSettings();
    }
    break;
   }
   // The host already applied the value for this run; only writing it to disk failed, so nothing reverts.
   case 'settingsSaveFailed': toast('Couldn\'t save settings.'); break;
   // A host without a library answers the request with an error; that is not the user's doing.
   case WIRE.out.status: onAppleStatus(m.payload); break;
   case WIRE.out.results: onAppleResults(m.payload); break;
   case WIRE.out.searchFailed: onAppleSearchFailed(m.payload); break;
   case WIRE.out.searchArt: onAppleSearchArt(m.payload); break;
   case WIRE.out.artistPage: onAppleArtistPage(m.payload); break;
   case WIRE.out.artistArt: onAppleArtistArt(m.payload); break;
   case WIRE.out.artistFailed: onAppleArtistFailed(m.payload); break;
   case WIRE.out.trackArtists: onAppleTrackArtists(m.payload); break;
   case WIRE.out.browseState: onAppleBrowseState(m.payload); break;
   case WIRE.out.browsePage: onAppleBrowsePage(m.payload); break;
   case WIRE.out.browseFailed: onAppleBrowseFailed(m.payload); break;
   case WIRE.out.browseArt: onAppleBrowseArt(m.payload); break;
   case WIRE.out.browseMeta: onAppleBrowseMeta(m.payload); break;
   case WIRE.out.hiResArt: onAppleHiResArt(m.payload); break;
   case 'error': if (onLinkError(m.payload && m.payload.code)) break; if (onAppleError(m.payload && m.payload.code)) break; if (!Q && !recentPull()) toast('Banana could not do that. Try again.'); break;
  }
 } catch { console.warn('banana bridge: message ' + m.op + ' ignored'); }
 // Any host message means delivery works now: ask again for what has not come yet.
 if (!['library', 'libraryBegin', 'libraryPage'].includes(m.op) && !LIB.got) requestLibrary();
 if (m.op !== 'settings' && !SET.got) requestSettings();
}

export const hasOp = op => live && typeof window.banana[op] === 'function';
// Host messages reach the page through here only.
export function connectHost() { window.banana.onMessage(onBridge); }
