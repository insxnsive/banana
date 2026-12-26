import {SORTED_BLOCK, appleOrderBlock, appleOrderList, dropAppleRow, isAppleOrderRow, stepAppleRow} from './appleReorder.js';
import {AB, regOf} from './browse/collections.js';
import {A} from './host.js';
import {rowsDrawn} from './listRows.js';
import {sortStateOf} from './logic/listTools.js';
import {listOf, rowElement, tableRows} from './logic/rowWindow.js';
import {moveItems, stepItems} from './logic/selection.js';
import {fsOpen} from './player/fullscreen.js';
import {route} from './router.js';
import {ROW, isSelected, moveSelection} from './selection.js';
import {Lib, S, loadLibrary, save, song, store, upTotal} from './state.js';
import {$, $$} from './ui/dom.js';
import {toast} from './ui/toast.js';
import {renderView} from './views/index.js';
import {bindListDrag, spreadDrag} from './views/sidebarMotion.js';

/* ---------- Drag and keyboard reorder: Up next and a local playlist's tracks (backlog item 38) ----------
   Both lists use the sidebar playlists' drag exactly as built (views/sidebarMotion.js bindListDrag: the 4px threshold, the lift,
   the rows making way, edge scrolling, the 200 ms settle with its overshoot, Escape to cancel, no click after a drag), only
   bound to other rows; selection.css gives the rows the same lift, shadow and timings.
   - Up next: drag a queued song to a new place, or Alt+Up and Alt+Down on it. The demo player reorders the queue itself; a live
     host moves an entry in one command and only among entries of the same source (a move across sources is refused and
     the next queue snapshot puts the entry back). A row that cannot be addressed (no queue key) does not drag.
   - A local playlist: drag a track, or Alt+Up and Alt+Down. When the dragged track is one of several selected tracks, the
     whole selection moves with it (the others gather at the drop, keeping their order).
   - An Apple Music playlist the listener may edit: the same, one song at a time. appleReorder.js asks Apple.
   Dragging songs somewhere else (onto a playlist, into Up next) is dragdrop.js. */
const announce = text => { const a = $('#announce'); if (a) a.textContent = text; };
const noMods = e => !e.ctrlKey && !e.metaKey && !e.shiftKey;

/* ---------- Up next ---------- */
const keyOf = row => { const b = row.querySelector('.upbtn[data-key]'); return b ? b.dataset.key : null; };
const queueControls = 'button:not(.upbtn), a';
export function moveQueueEntry(ids, info) {
 const key = +info.id;
 // Just before the entry that follows it; at the end of the rows on screen, before whatever the queue holds after them.
 let beforeKey = null;
 if (info.to < ids.length - 1) beforeKey = +ids[info.to + 1];
 else if (info.to > 0) {
  const at = S.up.findIndex(e => e.key === +ids[info.to - 1]);
  const next = S.up.slice(at + 1).find(e => e.key !== key);
  beforeKey = next ? next.key : null;
 }
 return A.reorder(key, beforeKey);
}
/* The list the keyboard step happened in: the full-screen drawer while it is open (its rows are the panel's rows, drawn in
   #fsQueue), otherwise the Now playing panel. */
const queueRoot = () => { const q = $('#fsQueue'); return q && !q.hidden && q.querySelector('.upbtn, .upempty') ? '#fsQueue' : '#np'; };
function refocusEntry(key) {
 const root = queueRoot();
 const go = () => { const b = $(root + ' .upbtn[data-key="' + CSS.escape(String(key)) + '"]'); if (b) b.focus({preventScroll: false}); return !!b; };
 if (!go()) setTimeout(go, 150);
}
function stepQueue(button, delta) {
 const key = +button.dataset.key, i = S.up.findIndex(e => e.key === key), j = i + delta;
 if (i < 0 || j < 0 || j >= S.up.length) return false;
 const before = delta < 0 ? S.up[j].key : (S.up[j + 1] ? S.up[j + 1].key : null);
 if (!A.reorder(key, before)) return false;
 const moved = S.up.find(e => e.key === key), s = moved ? song(moved.song) : null;
 announce((s ? s.title : 'Song') + ' moved to position ' + (j + 1) + ' of ' + upTotal() + ' in Up next');
 refocusEntry(key);
 return true;
}

/* ---------- A local playlist's tracks ---------- */
const TRACK = '.tt tbody tr[data-song]';
const localPlaylist = () => route.name === 'playlist' ? store.playlists.find(p => p.id === route.id) || null : null;
/* A table sorted by a list header (for example Title) always redraws in that order, so moving stored slots would only
   make the row snap back while claiming it moved. Reordering is available in Custom/original order; Remove still works. */
const listSorted = () => { const p = localPlaylist(); return !!(p && sortStateOf(store.listSort, 'playlist:' + p.id).key); };
/* A row of the page that a drag in it would reorder (and that dragdrop.js therefore leaves alone). */
export function isReorderRow(row) {
 if (isAppleOrderRow(row)) return true;
 const p = localPlaylist();
 return !!(p && !listSorted() && row && row.closest && row.closest('.tt[data-ctx="playlist:' + p.id + '"]'));
}
/* Why a row of a playlist the listener may reorder can't be moved now. The page says it only when somebody tries. */
export function reorderBlock(row) {
 const x = regOf(row);
 if (x && x.item) return route.name === 'appleList' && x.entry === AB.cols.get(route.id) ? appleOrderBlock(x.entry) : '';
 const p = localPlaylist();
 return p && listSorted() && row && row.closest && row.closest('.tt[data-ctx="playlist:' + p.id + '"]') ? SORTED_BLOCK : '';
}
/* The rows of the table that holds `box`. A long table names all of them, also those that are not drawn. */
const rowsOf = box => listOf(box.closest?.('.tt'))?.rows || [...box.children].filter(r => r.dataset && r.dataset.i !== undefined);
/* dataset.i is the visible row number used by playback and focus; a sorted or filtered playlist also records the
   track's slot in the stored list, which is what reordering writes back. Test rows without that field fall back to i. */
const slotOf = r => r.dataset.playlistIndex !== undefined ? +r.dataset.playlistIndex : +r.dataset.i;
const slotsOf = box => rowsOf(box).map(slotOf);
const groupOf = box => new Set(rowsOf(box).flatMap((r, k) => isSelected(r) ? [k] : []));
/* Writes the new order of the table's tracks (`order` lists their old indices in the new order) back into the playlist. */
function applyOrder(p, base, order) {
 const old = p.songIds, out = old.slice();
 base.forEach((slot, k) => { out[slot] = old[order[k]]; });
 moveSelection(old, base, order);
 p.songIds = out;
 save(); loadLibrary(Lib.data);
 renderView({keepFocus: true});
}
export function dropTrack(box, info) {
 const p = localPlaylist(); if (!p || listSorted()) return;
 const base = slotsOf(box);
 if (!base.length) return;
 const row = rowsOf(box)[info.from];
 const group = row && isSelected(row) ? groupOf(box) : null;
 // Dropped where it was: nothing moves, unless it is one of several selected tracks, which still gather there.
 if (info.from === info.to && !(group && group.size > 1)) return;
 const r = moveItems(base, info.from, info.to, group);
 applyOrder(p, base, r.list);
 const s = song(p.songIds[base[r.at[0]]]);
 announce((group && group.size > 1 ? group.size + ' songs' : s ? s.title : 'Song') + ' moved to position ' + (r.at[0] + 1) + ' of ' + base.length);
}
function stepTrack(row, delta) {
 const p = localPlaylist(), box = row.parentElement; if (!p || !box || listSorted()) return false;
 const base = slotsOf(box), from = base.indexOf(slotOf(row));
 if (from < 0) return false;
 const group = isSelected(row) ? groupOf(box) : null;
 const r = stepItems(base, from, delta, group);
 if (!r) return false;
 applyOrder(p, base, r.list);
 const table = $('#view .tt');
 const again = (listOf(table) ? tableRows(table) : $$('#view .tt tbody tr')).find(tr => tr.dataset && slotOf(tr) === base[r.at[0]]);
 if (again) rowElement(again)?.focus();
 const s = song(p.songIds[base[r.at[0]]]);
 announce((group && group.size > 1 ? group.size + ' songs' : s ? s.title : 'Song') + ' moved to position ' + (r.at[0] + 1) + ' of ' + base.length);
 return true;
}

/* While a selected track is dragged, a count badge rides on it and the other selected tracks dim. */
let marked = null;
function markGroup(row, rows) {
 const list = listOf(row.closest('.tt')), group = isSelected(row) ? (list?.rows || rows).filter(r => isSelected(r)) : [];
 if (group.length < 2) return;
 marked = row;
 for (const r of rows) if (r && r !== row && isSelected(r)) r.classList.add('dd-with');
 const host = row.querySelector('.ti') || row.cells[0];
 if (host) { const b = document.createElement('span'); b.className = 'dgbadge'; b.textContent = String(group.length); b.setAttribute('aria-hidden', 'true'); host.appendChild(b); }
}
// Apple identifies a playlist occurrence by its registry token, even when the row also has a numeric position.
const trackId = row => row.dataset.ai ?? row.dataset.i;
/* What a drag needs of a long table: all its rows' places and the ones that are drawn at the moment. */
export function longPart(row) {
 const table = row.closest('.tt'), list = listOf(table);
 if (!list) return null;
 return {
  ids: list.rows.map(trackId),
  tops: list.rows.map(r => list.rowTop(r.i)), heights: list.rows.map(() => list.height),
  els: () => { const els = new Array(list.total); for (const r of table.querySelectorAll(TRACK)) els[+r.dataset.i] = r; return els; }
 };
}
/* Rows that come into the page during a drag make way like the others. */
function joinDrag(bodies) {
 if (marked) for (const body of bodies) for (const r of body.rows) if (r !== marked && isSelected(r)) r.classList.add('dd-with');
 spreadDrag();
}
function unmarkGroup() {
 marked = null;
 for (const r of $$('.dd-with')) r.classList.remove('dd-with');
 for (const b of $$('.dgbadge')) b.remove();
}

export function initReorder(transfer) {
 rowsDrawn.add(joinDrag);
 const np = $('#np'), view = $('#view');
 bindListDrag(np, {
  row: '.uprow', handle: '.uprow', ignore: queueControls, pitch: 60,
  canDrag: () => A.canMove() && S.up.length > 0,
  transfer,
  press: noMods,
  skip: r => !keyOf(r),
  idOf: keyOf,
  scroller: list => list.querySelector('.uplist') || list,
  onDrop: (ids, box, info) => { moveQueueEntry(ids, info); }
 });
 // The full-screen view's Up next drawer drags exactly like the panel: the same rows, the same drag, the same one moveTo.
 // #fs is the page's own element (the drawer inside it is drawn while the view is open), so one binding covers every open.
 const fsEl = $('#fs');
 if (fsEl) bindListDrag(fsEl, {
  row: '.uprow', handle: '.uprow', ignore: queueControls, pitch: 60,
  canDrag: () => fsOpen() && A.canMove() && S.up.length > 1,
  press: noMods,
  skip: r => !keyOf(r),
  idOf: keyOf,
  scroller: list => list.querySelector('.fs-uplist') || list,
  onDrop: (ids, box, info) => { moveQueueEntry(ids, info); }
 });
 bindListDrag(view, {
  row: TRACK, handle: 'tr', pitch: 64,
  ignore: 'button, a, input, select, textarea, [role=slider], [contenteditable]',
  canDrag: () => (!!localPlaylist() && !listSorted()) || !!appleOrderList(),
  press: e => noMods(e) && !listSorted() && isReorderRow(e.target.closest(TRACK)),
  skip: () => false,
  idOf: trackId,
  scroller: () => $('#main'),
  inset: () => ({top: ($('#topbar') ? $('#topbar').getBoundingClientRect().height : 0)}),
  transfer,
  part: longPart,
  begin: (row, rows) => { if (!isAppleOrderRow(row)) markGroup(row, rows); },
  finish: unmarkGroup,
  onDrop: (ids, box, info) => { if (appleOrderList()) dropAppleRow(ids, info); else dropTrack(box, info); }
 });
 // Alt+Up and Alt+Down: the same moves from the keyboard.
 const alt = e => e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown');
 const altStep = e => {
  if (!alt(e)) return;
  const b = e.target.closest ? e.target.closest('.upbtn[data-key]') : null;
  if (!b) return;
  e.preventDefault(); e.stopPropagation();
  stepQueue(b, e.key === 'ArrowUp' ? -1 : 1);
 };
 np.addEventListener('keydown', altStep);
 if (fsEl) fsEl.addEventListener('keydown', altStep);
 view.addEventListener('keydown', e => {
  if (!alt(e)) return;
  const row = e.target.closest ? e.target.closest(ROW) : null;
  if (!row) return;
  const block = reorderBlock(row);
  if (block) { e.preventDefault(); e.stopPropagation(); toast(block); return; }
  if (!isReorderRow(row)) return;
  e.preventDefault(); e.stopPropagation();
  const delta = e.key === 'ArrowUp' ? -1 : 1;
  if (isAppleOrderRow(row)) stepAppleRow(regOf(row), delta); else stepTrack(row, delta);
 });
}
