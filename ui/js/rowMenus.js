import {A} from './host.js';
import {appleContextTarget, openAppleAlbumContextMenu, openAppleArtistContextMenu, openApplePlaylistContextMenu} from './appleBrowse.js';
import {openSongContextMenu} from './actions.js';
import {keyOk} from './logic/availability.js';
import {sortStateOf} from './logic/listTools.js';
import {duplicatePlaylist, openPlaylistEditor} from './playlistEditing.js';
import {playlistRows} from './providers.js';
import {go, route} from './router.js';
import {Lib, S, song, store} from './state.js';
import {icon} from './ui/icons.js';
import {openMenu} from './ui/menu.js';

/* ---------- Context menus for rows that are not Apple browse rows ----------
   Songs reuse the shared song menu in actions.js. Queue rows use the host's working jump/remove/skip/retry actions. Local
   playlists offer Play, Shuffle, Add to queue when at least one song can play, and Open unless that playlist is already on
   screen. Apple album/artist/playlist cards, headers and sidebar rows are resolved by appleBrowse.js. Text fields, search
   inputs and contenteditable titles keep the browser's own menu. */
export function isNativeContextTarget(t) {
 if (!t) return false;
 if (t.isContentEditable) return true;
 if (typeof t.closest !== 'function') return false;
 return !!t.closest('input, textarea, select, [contenteditable="true"], [contenteditable="plaintext-only"], [contenteditable=""]');
}

/* A menu opened from a visible More button anchors under/right of that button; a right-click menu opens at the pointer. */
function openAt(btn, at, items, onPick, returnTo) {
 if (btn) openMenu(btn, items, {align: 'right', returnTo: returnTo || btn, onPick});
 else openMenu(null, items, {at, returnTo: returnTo || null, onPick});
}

export function localPlaylistTarget(el) {
 if (!el || typeof el.closest !== 'function') return null;
 const card = el.closest('.plrow[data-act="go"][data-route="playlist"], .plcard[data-act="go"][data-route="playlist"]');
 if (card) return card.dataset.id && Lib.playlists.has(card.dataset.id) ? {id: card.dataset.id, anchor: card} : null;
 // The redesigned search grid draws local playlist cards as .findCard with a go-to-playlist open button.
 const find = el.closest('.findCard');
 if (find) {
  const open = typeof find.querySelector === 'function' ? find.querySelector('.findOpen') : null;
  const d = open && open.dataset;
  if (d && d.act === 'go' && d.route === 'playlist' && d.id && Lib.playlists.has(d.id)) return {id: d.id, anchor: open};
 }
 const col = el.closest('.colhead');
 if (col) {
  const more = typeof col.querySelector === 'function' ? col.querySelector('button[data-act="more"][data-kind="playlist"]') : null;
  if (more && more.dataset.id && Lib.playlists.has(more.dataset.id)) return {id: more.dataset.id, anchor: more};
 }
 return null;
}

export function localPlaylistMenuItems(id, opts = {}) {
 const p = Lib.playlists.get(id);
 if (!p) return [];
 const view = playlistRows(p, songId => Lib.songs.get(songId));
 const playable = view.playableIds.length > 0;
 const current = opts.current === undefined ? route.name === 'playlist' && route.id === id : !!opts.current;
 const items = [];
 if (playable) items.push({id: 'play', label: 'Play', icon: icon('play')}, {id: 'shuffle', label: 'Shuffle', icon: icon('shuffle')}, {id: 'queue', label: 'Add to queue', icon: icon('queue')});
 if (!current) items.push({id: 'open', label: 'Open', icon: icon('right')});
 if (p.local) items.push('-', {id: 'edit', label: 'Edit details', icon: icon('edit')}, {id: 'duplicate', label: 'Duplicate', icon: icon('plus')});
 return items;
}

export function runLocalPlaylistPick(id, pick) {
 const p = Lib.playlists.get(id);
 if (!p) return false;
 if (pick === 'play' || pick === 'shuffle') {
  A.playList(p.songIds, 0, {kind: 'playlist', id, title: p.title}, pick === 'shuffle');
  return true;
 }
 if (pick === 'queue') { A.addToQueue(p.songIds, p); return true; }
 if (pick === 'open') { go({name: 'playlist', id}); return true; }
 if (pick === 'duplicate' && p.local) { duplicatePlaylist(id); return true; }
 if (pick === 'edit' && p.local) { openPlaylistEditor(id); return true; }
 return false;
}

export function openLocalPlaylistContextMenu(id, at, opts = {}) {
 const items = localPlaylistMenuItems(id, opts);
 if (!items.length) return false;
 openAt(opts.btn || null, at, items, pick => runLocalPlaylistPick(id, pick), opts.returnTo || null);
 return true;
}

/* ---------- Up next queue rows ----------
   A queued entry can be jumped to, removed, or (when unavailable) skipped or retried. Entries without a safe host key
   have no working action yet, so they offer no custom menu and keep the native one. */
function queueButtonFor(row) {
 return row && typeof row.querySelector === 'function' ? row.querySelector('[data-act="rowMore"][data-key]') : null;
}
export function queueMenuTarget(el) {
 const row = el && typeof el.closest === 'function' ? el.closest('.uprow') : null;
 if (!row) return null;
 const own = el.dataset && el.dataset.key !== undefined ? el : null;
 const btn = queueButtonFor(row);
 const source = own || btn;
 if (!source || !source.dataset) return null;
 const raw = Number(source.dataset.key);
 if (!Number.isSafeInteger(raw) || raw < 0) return null;
 const fallback = {key: raw, song: row.dataset && row.dataset.song, unavailable: source.dataset.unavailable === 'true' ? true : undefined};
 const entry = S.up.find(e => e.key === raw) || fallback;
 const unavailable = !!entry.unavailable || source.dataset.unavailable === 'true';
 return {key: raw, songId: entry.song || (row.dataset && row.dataset.song) || '', title: (song(entry.song || (row.dataset && row.dataset.song)) || {}).title || '', unavailable, anchor: btn || row, entry};
}
export function queueMenuItems(entry) {
 if (!entry || !keyOk(entry.key)) return [];
 const items = [];
 if (entry.unavailable) items.push({id: 'skip', label: 'Skip', icon: icon('next')}, {id: 'retry', label: 'Retry', icon: icon('repeat')});
 else items.push({id: 'play', label: 'Play now', icon: icon('play')});
 items.push({id: 'remove', label: 'Remove from queue', icon: icon('minus')});
 return items;
}
export function runQueuePick(entry, pick) {
 if (!entry || !keyOk(entry.key)) return false;
 if (pick === 'play') { if (entry.unavailable) return false; A.jump(entry.key); return true; }
 if (pick === 'skip') { if (!entry.unavailable) return false; A.skipUnavailable(entry.key); return true; }
 if (pick === 'retry') { if (!entry.unavailable) return false; A.retry(entry.key); return true; }
 if (pick === 'remove') { A.remove(entry.key); return true; }
 return false;
}
export function openQueueContextMenu(entry, at, opts = {}) {
 const items = queueMenuItems(entry);
 if (!items.length) return false;
 openAt(opts.btn || null, at, items, pick => runQueuePick(entry, pick), opts.returnTo || (opts.btn ? null : entry.anchor || null));
 return true;
}

/* Opens the right menu for a right-click, Shift+F10/Menu key or visible More button on `el`; false means native. */
export function openContextMenuFor(el, at, opts = {}) {
 if (!el || isNativeContextTarget(el)) return false;
 const btn = opts.btn || null;
 const wantedReturn = opts.returnTo || null;
 const apple = appleContextTarget(el);
 if (apple) {
  const back = wantedReturn || btn || apple.anchor || null;
  if (apple.kind === 'song') return openSongContextMenu(apple.id, at, {playable: apple.playable, btn, returnTo: back});
  if (apple.kind === 'playlist') return openApplePlaylistContextMenu(apple, at, {btn, returnTo: back});
  if (apple.kind === 'album') return openAppleAlbumContextMenu(apple, at, {btn, returnTo: back});
  if (apple.kind === 'artist') return openAppleArtistContextMenu(apple, at, {btn, returnTo: back});
 }
 const queueRow = typeof el.closest === 'function' ? el.closest('.uprow') : null;
 if (queueRow) {
  const queue = queueMenuTarget(el);
  return queue ? openQueueContextMenu(queue, at, {btn, returnTo: wantedReturn || btn || queue.anchor}) : false;
 }
 const songEl = typeof el.closest === 'function' ? el.closest('[data-song]') : null;
 if (songEl) {
  const id = songEl.dataset.song;
  if (!id || !song(id)) return false;
  const unavailable = songEl.dataset.unavailable === 'true' || !!(songEl.classList && songEl.classList.contains('off'));
  const playlist = route.name === 'playlist' ? Lib.playlists.get(route.id) : null;
  const tr = typeof songEl.closest === 'function' ? songEl.closest('.tt tbody tr') : null;
  const index = tr && tr.dataset ? Number(tr.dataset.playlistIndex !== undefined ? tr.dataset.playlistIndex : tr.dataset.i) : NaN;
  const playlistEdit = playlist && playlist.local && tr && Number.isInteger(index) && index >= 0
   ? {id: playlist.id, title: playlist.title, index, count: Array.isArray(playlist.songIds) ? playlist.songIds.length : 0, canReorder: !sortStateOf(store.listSort, 'playlist:' + playlist.id).key} : null;
  const songOpts = {playable: !unavailable, btn, returnTo: wantedReturn || btn || songEl};
  return openSongContextMenu(id, at, playlistEdit ? {...songOpts, playlistEdit} : songOpts);
 }
 const list = localPlaylistTarget(el);
 if (list) return openLocalPlaylistContextMenu(list.id, at, {btn, returnTo: wantedReturn || btn || list.anchor});
 return false;
}
