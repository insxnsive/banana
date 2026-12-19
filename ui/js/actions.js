import {A} from './host.js';
import {fallbackCover} from './logic/color.js';
import {go, route} from './router.js';
import {Lib, curSong, isLikedSong, isLocal, loadLibrary, nextAppleLikeAt, save, song, store, trimAppleLikes} from './state.js';
import {$, $$} from './ui/dom.js';
import {popHeart} from './ui/heart.js';
import {appleCredits} from './ui/links.js';
import {movePlaylistTrack, removePlaylistTrack} from './playlistEditing.js';
import {icon} from './ui/icons.js';
import {openMenu} from './ui/menu.js';
import {toast} from './ui/toast.js';
import {copySongField, openSongInfo, shareSong, songInfo} from './songInfo.js';
import {renderView} from './views/index.js';
import {renderPlaylists} from './views/sidebar.js';

/* ---------- Row context menus for songs ----------
   Shared by the table, card and artist-row context menus and reusable by a future search redesign. Every item is a real
   action: missing album or artist metadata leaves its navigation item out, an unavailable row keeps only the items that
   do work, and a SoundCloud transient item keeps only Song info, copy and share (no play, like or library writes). */
const localPlaylists = () => [...Lib.playlists.values()].filter(p => p.local);
const addBlock = (items, block) => { if (!block.length) return; if (items.length) items.push('-'); items.push(...block); };
export function songMenuItems(id, opts = {}) {
 const s = song(id);
 if (!s) return [];
 const playable = opts.playable !== false;
 const apple = !!s.apple;
 const catalog = apple && s.identity && typeof s.identity.catalog === 'string' ? s.identity.catalog : null;
 const items = [];
 if (!s.sc) {
  if (playable) items.push({id: 'play', label: 'Play now', icon: icon('play')}, {id: 'next', label: 'Play next', icon: icon('next')}, {id: 'queue', label: 'Add to queue', icon: icon('queue')});
  // Apple Music has no rating write here. A catalog Apple song can still be liked in Banana on this PC; an upload or
  // unresolved Apple row is left without a like item rather than storing a transient id.
  if (!apple || catalog) {
   const liked = isLikedSong(id);
   items.push({id: 'like', label: liked ? 'Unlike song' : 'Like song', icon: liked ? icon('heart').replace('fill="none"', 'fill="currentColor"') : icon('heart')});
  }
  if (!apple && !isLocal()) {
   const inLib = store.library.has(id);
   items.push({id: 'lib', label: inLib ? 'Remove from library' : 'Add to library', icon: icon(inLib ? 'minus' : 'plus')});
  }
  const mine = apple ? [] : localPlaylists();
  if (mine.length) {
   items.push('-');
   for (const p of mine) items.push({id: 'pl:' + p.id, label: 'Add to ' + p.title, icon: icon('playlist')});
  }
  const nav = [];
  if (s.albumId) nav.push({id: 'album', label: 'Go to album', icon: icon('album')});
  if (s.artistId || (apple && appleCredits(s).length > 0)) nav.push({id: 'artist', label: 'Go to artist', icon: icon('artist')});
  if (nav.length) items.push('-', ...nav);
 }
 const edit = opts.playlistEdit;
 if (edit) {
  const editItems = [];
  const canReorder = edit.canReorder !== false;
  if (canReorder && Number.isInteger(edit.index) && edit.index > 0) editItems.push({id: 'plmoveup', label: 'Move up', icon: icon('up')});
  if (canReorder && Number.isInteger(edit.index) && edit.index < edit.count - 1) editItems.push({id: 'plmovedown', label: 'Move down', icon: icon('down')});
  editItems.push({id: 'plremove', label: 'Remove from ' + edit.title, icon: icon('minus')});
  addBlock(items, editItems);
 }
 const model = songInfo(id, s);
 const extra = [
  {id: 'info', label: 'Song info and credits', icon: icon('info')},
  {id: 'copyInfo', label: 'Copy song info', icon: icon('copy')},
  {id: 'copyTitle', label: 'Copy title', icon: icon('copy')},
  {id: 'copyArtistTitle', label: 'Copy artist and title', icon: icon('copy')}
 ];
 if (model.copy.path) extra.push({id: 'copyPath', label: 'Copy file path', icon: icon('copy')});
 if (model.link) extra.push({id: 'copyLink', label: 'Copy ' + model.link.service + ' link', icon: icon('copy')});
 extra.push({id: 'share', label: 'Share', icon: icon('share')});
 addBlock(items, extra);
 return items;
}
export function runSongPick(id, pick, opts = {}) {
 const s = song(id);
 if (!s) return false;
 if (pick === 'info') return openSongInfo(id);
 if (pick === 'copyInfo' || pick === 'copyTitle' || pick === 'copyArtistTitle' || pick === 'copyPath' || pick === 'copyLink') { copySongField(id, pick); return true; }
 if (pick === 'share') { shareSong(id); return true; }
 if (pick === 'play') { if (opts.playable !== false) A.playSong(id); return true; }
 if (pick === 'next') { if (opts.playable !== false) A.queueNext([id]); return true; }
 if (pick === 'queue') { if (opts.playable !== false) A.addToQueue([id]); return true; }
 if (opts.playlistEdit && (pick === 'plmoveup' || pick === 'plmovedown' || pick === 'plremove')) {
  const e = opts.playlistEdit;
  if (pick === 'plremove') return removePlaylistTrack(e.id, e.index, id).ok;
  if (e.canReorder === false) return false;
  return movePlaylistTrack(e.id, e.index, e.index + (pick === 'plmoveup' ? -1 : 1)).ok;
 }
 if (pick === 'like') { toggleLike(id); return true; }
 if (pick === 'lib' && !s.apple && !isLocal()) {
  if (store.library.has(id)) store.library.delete(id); else store.library.add(id);
  save();
  toast(store.library.has(id) ? 'Added to your library' : 'Removed from your library');
  if (route.name === 'library') renderView({keepFocus: true});
  return true;
 }
 if (pick === 'album' && s.albumId) { go({name: 'album', id: s.albumId}); return true; }
 if (pick === 'artist') {
  if (s.artistId) go({name: 'artist', id: s.artistId});
  else { const credits = appleCredits(s); if (credits.length) go({name: 'appleArtist', id: credits[0].id}); }
  return true;
 }
 if (pick.startsWith('pl:')) {
  const p = store.playlists.find(x => x.id === pick.slice(3));
  if (!p) return false;
  p.songIds.push(id); save(); loadLibrary(Lib.data); renderPlaylists();
  toast('Added to ' + p.title);
  if (route.name === 'playlist' && route.id === p.id) renderView({keepFocus: true});
  return true;
 }
 return false;
}
export function openSongContextMenu(id, at, opts = {}) {
 const items = songMenuItems(id, opts);
 if (!items.length) return false;
 const choose = pick => runSongPick(id, pick, opts);
 if (opts.btn) openMenu(opts.btn, items, {align: 'right', returnTo: opts.returnTo || opts.btn, onPick: choose});
 else openMenu(null, items, {at, returnTo: opts.returnTo || null, onPick: choose});
 return true;
}
/* Older callers keep the same song menu at a pointer position. */
export function songMenu(id, at) { return openSongContextMenu(id, at); }

/* ---------- Likes, library, playlists ---------- */
/* The L shortcut likes the current song through the same path as every heart: local songs keep store.likes, Apple
   catalog songs keep the Banana-owned like on this PC, and SoundCloud and unresolved Apple items are left alone. */
export function likeCurrentShortcut() {
 const s = curSong();
 if (!s || s.sc) return false;
 if (s.apple) {
  const catalog = s.identity && typeof s.identity.catalog === 'string' ? s.identity.catalog : null;
  if (!catalog) return false;
  toggleLike(s.id);
  return true;
 }
 toggleLike(s.id);
 toast(store.likes.has(s.id) ? 'Added ' + s.title + ' to liked songs' : 'Removed ' + s.title + ' from liked songs');
 return true;
}

/* One Banana-owned local like path for every song. Local songs keep store.likes by page id. Apple Music search and
   browse songs are keyed by their stable catalog id in store.appleLikes, since the host exposes no rating write and the
   Apple Favorites feed stays read-only; this is a like on this PC only, never shown as synced to Apple Music. */
const catalogOf = s => s && s.apple && s.identity && typeof s.identity.catalog === 'string' ? s.identity.catalog : null;
/* A song Banana can keep a like for: a local song, or an Apple catalog song (a SoundCloud item and an unresolved Apple row cannot). */
export const likeableSong = id => { const s = song(id); return !!s && !s.sc && (!s.apple || !!catalogOf(s)); };
/* Sets one like to `on` (a no-op when it already is) and updates every heart for it. `render: false` leaves the Liked songs
   page alone, for a batch that redraws it once. Returns whether anything changed. */
export function setLiked(id, on, {render = true} = {}) {
 const s = song(id);
 if (!s) return false;
 const catalog = catalogOf(s);
 if (catalog) {
  if (!!store.appleLikes[catalog] === on) return false;
  if (on) {
   store.appleLikes[catalog] = {catalog, title: String(s.title || '').slice(0, 256), artist: String(s.artistName || '').slice(0, 256), album: String(s.albumName || '').slice(0, 256), durationMs: Math.max(0, Math.round(s.durationMs || 0)), likedAt: nextAppleLikeAt()};
   trimAppleLikes();
  } else delete store.appleLikes[catalog];
 } else {
  if (s.sc || store.likes.has(id) === on) return false;
  if (on) store.likes.add(id); else store.likes.delete(id);
 }
 save();
 updateLikeControls(id, on);
 if (render && route.name === 'liked') renderView({keepFocus: true});
 return true;
}
export function toggleLike(id) {
 const s = song(id);
 if (!s) return;
 const catalog = catalogOf(s);
 if (!catalog && s.sc) return;
 const on = catalog ? !store.appleLikes[catalog] : !store.likes.has(id);
 setLiked(id, on);
 if (catalog) toast(on ? 'Added to Liked songs on this PC' : 'Removed from Liked songs');
}
function updateLikeControls(id, on) {
 const s = song(id);
 if (!s) return;
 const apple = !!(s.apple && s.identity && typeof s.identity.catalog === 'string');
 const selector = apple ? '.heart[data-like-key="' + CSS.escape('apple:' + s.identity.catalog) + '"]' : '.heart[data-id="' + CSS.escape(id) + '"]';
 const label = apple ? (on ? 'Unlike ' : 'Like ') + s.title + ' in Banana' : (on ? 'Remove ' : 'Like ') + s.title + (on ? ' from liked songs' : '');
 $$(selector).forEach(b => {
  b.setAttribute('aria-pressed', String(on));
  b.setAttribute('aria-label', label);
  // The one shared heart animation (ui/heart.js): the pop on every click, plus the burst when the click liked the
  // song. Reduced motion removes the animation in CSS and keeps the instant fill.
  popHeart(b, on);
 });
}
/* The songs a local playlist can hold: local library songs. A SoundCloud item and an Apple Music song cannot be added (their
   rows have no stable id Banana may keep). */
export const playlistableSong = id => { const s = song(id); return !!s && !s.sc && !s.apple; };
/* Adds songs to a local playlist, skipping ones already in it. Returns {p, added, skipped, before} (before is the list to
   restore for Undo), or null when the playlist is gone. */
export function addSongsToPlaylist(plId, ids) {
 const p = store.playlists.find(x => x.id === plId);
 if (!p) return null;
 const before = p.songIds.slice(), have = new Set(before), add = [];
 for (const id of ids) { if (!playlistableSong(id) || have.has(id)) continue; have.add(id); add.push(id); }
 if (add.length) { p.songIds.push(...add); refreshPlaylist(p.id); }
 return {p, added: add.length, skipped: ids.length - add.length, before};
}
export function restorePlaylistSongs(plId, ids) {
 const p = store.playlists.find(x => x.id === plId);
 if (!p) return;
 p.songIds = ids.slice(); refreshPlaylist(p.id);
}
function refreshPlaylist(id) {
 save(); loadLibrary(Lib.data); renderPlaylists();
 if (route.name === 'playlist' && route.id === id) renderView({keepFocus: true});
}
/* The words for what a batch add did: "Added 3 songs to Road trip", "Added 2 songs to Road trip, 1 was already there". */
export function addedText(r) {
 const n = r.added, w = k => k + (k === 1 ? ' song' : ' songs');
 if (!n) return r.skipped ? (r.skipped === 1 ? 'That song is' : 'Those songs are') + ' already in ' + r.p.title : 'Nothing to add to ' + r.p.title;
 return 'Added ' + w(n) + ' to ' + r.p.title + (r.skipped ? ', ' + r.skipped + (r.skipped === 1 ? ' was' : ' were') + ' already there' : '');
}
/* A new local playlist. With songs it is filled and left in place (the user is dragging or batch-adding, not naming); without
   them it opens with its name ready to type. */
export function newPlaylist(songIds = []) {
 let n = 1; const names = new Set([...Lib.playlists.values()].map(p => p.title));
 while (names.has('My playlist ' + n)) n++;
 const ids = []; for (const id of songIds) if (playlistableSong(id) && !ids.includes(id)) ids.push(id);
 const p = {id: 'local.pl.' + Date.now().toString(36), title: 'My playlist ' + n, source: 'banana', cover: fallbackCover('pl' + Date.now()), songIds: ids};
 store.playlists.push(p); store.plPlayed[p.id] = Date.now(); save(); loadLibrary(Lib.data);
 if (songIds.length) {
  renderPlaylists();
  toast(ids.length ? 'Created ' + p.title + ' with ' + ids.length + (ids.length === 1 ? ' song' : ' songs') : 'Created ' + p.title, () => { const i = store.playlists.findIndex(x => x.id === p.id); if (i >= 0) { store.playlists.splice(i, 1); save(); loadLibrary(Lib.data); renderPlaylists(); } });
  return p;
 }
 go({name: 'playlist', id: p.id}, {focus: false});
 const t = $('#plTitle'); if (t) { t.focus(); const r = document.createRange(); r.selectNodeContents(t); const sel = getSelection(); sel.removeAllRanges(); sel.addRange(r); }
 return p;
}
