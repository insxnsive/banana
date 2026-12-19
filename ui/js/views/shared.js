import {parseColor, rgba} from '../logic/color.js';
import {serviceName} from '../logic/playlists.js';
import {fmt, fmtTotal, plural} from '../logic/util.js';
import {S, albumTitle, artistName, isLikedSong, isLocal, song, store, totalMs} from '../state.js';
import {artHtml, avatarSrc, songCover} from '../ui/art.js';
import {$, esc} from '../ui/dom.js';
import {heartInner} from '../ui/heart.js';
import {MARK_SMALL, icon, serviceIcon} from '../ui/icons.js';
import {artistLinkHtml} from '../ui/links.js';
import {arrangeListFor, listEmptyHtml, listHeadHtml, listToolbarHtml} from './listControls.js';

/* ---------- Rendering: shared pieces ---------- */
/* The one like rule for every surface: Banana can like local songs and Apple catalog songs (saved on this PC), never a
   SoundCloud item or an Apple upload without a catalog id. */
export const likeableSong = s => !!s && !s.sc && (!s.apple || !!(s.identity && typeof s.identity.catalog === 'string'));
export function heartBtn(id, extra = '') {
 const s = song(id);
 if (!likeableSong(s)) return '';
 const on = isLikedSong(id);
 const catalog = s.apple && s.identity && typeof s.identity.catalog === 'string' ? s.identity.catalog : null;
 const key = catalog ? ' data-like-key="apple:' + esc(catalog) + '"' : '';
 // Local songs keep their existing wording. Apple search likes are Banana-owned on this PC, never Apple Music Favorites.
 const label = catalog ? (on ? 'Unlike ' : 'Like ') + esc(s.title || '') + ' in Banana' : (on ? 'Remove ' : 'Like ') + esc(s ? s.title : '') + (on ? ' from liked songs' : '');
 return '<button class="heart ' + extra + '" data-act="like" data-id="' + esc(id) + '"' + key + ' aria-pressed="' + on + '" aria-label="' + label + '">' + heartInner() + '</button>';
}
export function overflowBtn(label, extra = '') {
 return '<button class="iconbtn' + (extra ? ' ' + extra : '') + '" data-act="rowMore" aria-haspopup="menu" aria-expanded="false" aria-label="More options for ' + esc(label) + '">' + icon('more') + '</button>';
}
export function trackTable(ids, ctx, opts = {}) {
 const covers = opts.covers !== false, showAlbum = opts.album !== false;
 const edit = opts.playlistEdit && typeof opts.playlistEdit.id === 'string' ? opts.playlistEdit : null;
 const key = opts.listKey || ctx.key;
 const fieldsOf = id => { const s = song(id); return {title: s ? s.title : '', artist: artistName(s), album: albumTitle(s), time: s && s.durationMs ? s.durationMs : 0}; };
 const textOf = id => { const s = song(id); return [s ? s.title : '', artistName(s), albumTitle(s)].join(' '); };
 const info = arrangeListFor(key, ids, {textOf, fieldsOf});
 const visibleIds = info.items;
 // Map each visible row back to its slot in the playlist record so remove and reorder target the right track even
 // when this local playlist is sorted or filtered.
 const editSlots = new Map();
 if (edit) ids.forEach((id, k) => { if (!editSlots.has(id)) editSlots.set(id, []); editSlots.get(id).push(k); });
 const rows = visibleIds.map((id, i) => {
  const s = song(id); if (!s) return '';
  const playingRow = S.cur && S.cur.song === id;
  const rawService = opts.serviceOf ? opts.serviceOf(id) : (typeof s.service === 'string' ? s.service : null);
  const service = serviceName(rawService) ? rawService : null;
  const disconnected = Array.isArray(opts.unavailable) && opts.unavailable.includes(id);
  const mark = opts.serviceLogos && service ? '<span class="tr-svc">' + serviceIcon(service, 'sm') + '<span class="sr">' + esc(serviceName(service)) + '</span></span>' : '';
  const artist = artistLinkHtml(s);
  const hint = disconnected ? '<span class="reconnect">' + esc('Reconnect ' + (service ? serviceName(service) : 'this service') + ' to play') + '</span>' : '';
  const sub = mark + artist + hint;
  const rowClass = [playingRow ? 'playing' : '', disconnected ? 'off' : ''].filter(Boolean).join(' ');
  const like = opts.likes === false ? '' : heartBtn(id);
  const more = s.sc ? '' : overflowBtn(s.title);
  const slot = edit ? (editSlots.get(id)?.shift() ?? -1) : -1;
  const remove = edit ? '<button class="rowremove" data-act="removeFromPlaylist" data-id="' + esc(id) + '" data-playlist="' + esc(edit.id) + '" data-index="' + slot + '" aria-label="Remove ' + esc(s.title) + ' from ' + esc(edit.title) + '" title="Remove from playlist">' + icon('x', 2) + '</button>' : '';
  const acts = edit ? '<div class="rowacts">' + like + more + remove + '</div>' : (like || more ? '<span class="lkacts">' + like + more + '</span>' : '');
  return '<tr tabindex="' + (disconnected ? '-1' : '0') + '" data-song="' + esc(id) + '" data-i="' + i + '"' + (edit ? ' data-playlist-index="' + slot + '"' : '') + (edit && edit.canReorder !== false ? ' aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"' : '') + (disconnected ? ' data-unavailable="true"' : '') + (rowClass ? ' class="' + rowClass + '"' : '') + '>' +
   '<td class="n"><span class="num">' + (i + 1) + '</span>' + MARK_SMALL + '<button class="rowplay" data-act="playRow" aria-label="Play ' + esc(s.title) + '"' + (disconnected ? ' disabled' : '') + '>' + icon('play') + '</button></td>' +
   '<td><div class="ti">' + (covers ? artHtml(songCover(id)) : '') + '<div class="tx"><div class="tl ellipsis">' + esc(s.title) + '</div>' + (covers ? '<div class="ar ellipsis">' + sub + '</div>' : '') + '</div></div></td>' +
   (showAlbum ? '<td class="al"><div class="ellipsis">' + (s.albumId ? '<button class="textlink" data-act="go" data-route="album" data-id="' + esc(s.albumId) + '">' + esc(albumTitle(s)) + '</button>' : esc(albumTitle(s))) + '</div></td>' : '') +
   '<td class="tm">' + fmt(s.durationMs) + '</td><td class="lk">' + acts + '</td></tr>';
 }).join('');
 // Play all, Shuffle, double click and a row's Play button all follow the visible filtered order.
 ctxs.set(ctx.key, {...ctx, ids: visibleIds});
 const toolbar = listToolbarHtml(key, opts.label || 'Songs', info);
 const body = visibleIds.length
  ? '<table class="tt' + (covers ? ' covers' : '') + '" data-ctx="' + esc(ctx.key) + '" aria-label="' + esc(opts.label || 'Songs') + '">' + listHeadHtml(key, info.sort, showAlbum, opts.likes === false ? '' : 'Liked') + '<tbody>' + rows + '</tbody></table>'
  : listEmptyHtml(key, info.query, opts.label || 'songs');
 return toolbar + body;
}
export const ctxs = new Map();
export function songCard(id) {
 const s = song(id); if (!s) return '';
 const openAct = s.albumId ? 'data-act="go" data-route="album" data-id="' + esc(s.albumId) + '"' : 'data-act="playSong" data-id="' + esc(id) + '"';
 return '<div class="card" data-song="' + esc(id) + '"><button class="open" ' + openAct + ' aria-label="Open ' + esc(albumTitle(s) || s.title) + '">' + artHtml(songCover(id)) + '</button><button class="hoverplay" data-act="playSong" data-id="' + esc(id) + '" aria-label="Play ' + esc(s.title) + '">' + icon('play') + '</button>' + (s.sc ? '' : overflowBtn(s.title, 'cardmore')) + '<span class="t">' + esc(s.title) + '</span><span class="s">' + esc(artistName(s)) + '</span></div>';
}
export function albumCard(a, sub) {
 return '<div class="card"><button class="open" data-act="go" data-route="album" data-id="' + esc(a.id) + '" aria-label="Open ' + esc(a.title) + '">' + artHtml(a) + '</button><button class="hoverplay" data-act="playAlbum" data-id="' + esc(a.id) + '" aria-label="Play ' + esc(a.title) + '">' + icon('play') + '</button><button class="t" data-act="go" data-route="album" data-id="' + esc(a.id) + '" tabindex="-1">' + esc(a.title) + '</button><span class="s">' + esc(sub) + '</span></div>';
}
export function artistCircle(a) { return '<div class="circ"><button class="open" data-act="go" data-route="artist" data-id="' + esc(a.id) + '" aria-label="Open ' + esc(a.name) + '">' + artHtml(avatarSrc(a)) + '</button><span class="t ellipsis">' + esc(a.name) + '</span></div>'; }
export function yearOf(a) { return String(a.released || '').slice(0, 4); }

/* Shelves show exactly one row, sized to the main area */
export function colsFor(min, gap = 20) { const w = $('#view').clientWidth - 2 * parseFloat(getComputedStyle($('#view')).paddingLeft || 40); return Math.max(2, Math.floor((w + gap) / (min + gap))); }
export let shelfCols = 6, circleCols = 7;
// At most the HANDOFF's 6 cards and 7 artists a row: with the panel off, wide windows grow the cards
// instead of opening columns that a short shelf would leave empty.
export const SHELF_MAX = 6, CIRCLE_MAX = 7;
export function measureCols() { shelfCols = Math.min(SHELF_MAX, colsFor(176)); circleCols = Math.min(CIRCLE_MAX, colsFor(150)); }

/* ---------- Views ---------- */
export function setTint(color, mode) {
 const t = $('#tint'), rgb = parseColor(color);
 t.classList.toggle('active', !!rgb);
 if (!rgb) { t.style.background = 'none'; return; }
 const light = document.documentElement.classList.contains('light');
 // Fitted to the HANDOFF stills: one soft glow from the top left, about 285px deep, fading out
 // linearly. Artist pages use the same shape, softer, from the avatar colour.
 const a = (light ? .26 : .45) * (mode === 'glow' ? .7 : 1);
 t.style.background = 'radial-gradient(54% 46% at 21% 0%,' + rgba(rgb, a) + ',' + rgba(rgb, 0) + ' 100%)';
}
export function listPage(title, ids, ctxKey, src, emptyText) {
 setTint(null);
 const meta = plural(ids.length, 'song', 'songs') + (ids.length ? ' · ' + fmtTotal(totalMs(ids)) : '');
 return '<div class="pagehead"><div><h1>' + esc(title) + '</h1><div class="meta">' + meta + '</div></div>' + (ids.length ? '<div class="acts"><button class="btn primary" data-act="playCtx" data-ctx="' + ctxKey + '">' + icon('play') + 'Play all</button><button class="btn ghost" data-act="shuffleCtx" data-ctx="' + ctxKey + '">' + icon('shuffle') + 'Shuffle</button></div>' : '') + '</div>' +
  (ids.length ? trackTable(ids, {key: ctxKey, ids, src}, {label: title}) : '<div class="empty"><p>' + esc(emptyText) + '</p></div>');
}
// In Local mode every song in your folders is already in the library, so there is nothing to add.
export function libButton(ids) {
 if (isLocal()) return '';
 const all = ids.length > 0 && ids.every(id => store.library.has(id));
 return '<button class="btn ghost" data-act="libToggle" aria-pressed="' + all + '">' + icon(all ? 'check' : 'plus') + (all ? 'In library' : 'Add to library') + '</button>';
}
export function notFound() { setTint(null); return '<div class="empty"><h2>This page is gone</h2><p>It may have been removed from your library.</p></div>'; }
export function ctxFromEl(el) { const t = el.closest('[data-ctx]'); return t ? ctxs.get(t.dataset.ctx) : null; }
