import {clamp} from '../logic/util.js';
import {motionReduced} from '../motion.js';
import {zoomFactor} from '../shellZoom.js';
import {store} from '../state.js';
import {$, esc} from './dom.js';
import {icon} from './icons.js';

/* ---------- Menus ---------- */
/* The sidebar's sort menu grows from its button (menuIn, 140 ms) and shrinks back (menuOut, 100 ms, the exit easing) before it
   is hidden; every other menu appears and goes at once as before. */
export const MENU_CLOSE_MS = 100;
const BACK = 'menuBack';
let closeTimer = 0;
function finishClose() {
 clearTimeout(closeTimer); closeTimer = 0;
 const m = $('#menu');
 if (m.classList) m.classList.remove('closing');
 hide(m);
}
/* A closed menu keeps nothing of what it was opened on: that button is part of a page, and the whole page would stay in memory
   with it after the listener has gone on. */
function hide(m) { m.hidden = true; m._first = m._items = m._sub = m._onPick = null; }
/* Told after a list is drawn and placed (ui/artRegistry.js asks for the covers in it). */
export const menuDrawn = new Set();
export let menuOpener = null;
export let menuReturn = null;
/* A modal dialog sits in the top layer above everything else on the page and makes the rest inert, so a menu opened over one
   (the More menu of an add-on row in Settings) has to be inside it. It moves in while a dialog is open, and back to where it
   was written when none is. A dialog that redraws its content takes the menu out first and seats it again after. */
export function seatMenu(m = $('#menu')) {
 if (!m || typeof document === 'undefined' || typeof document.querySelector !== 'function') return;
 if (!m._home) m._home = m.parentNode;
 const modal = document.querySelector('dialog[open]');
 const want = modal || m._home;
 if (want && m.parentNode !== want && typeof want.appendChild === 'function') want.appendChild(m);
}
/* The menu's HTML. `back` is the title of a second list: its first line goes back to the first one. */
function menuHtml(items, title, back) {
 const parts = [back ? '<button role="menuitem" class="mback" tabindex="-1" data-mi="' + BACK + '" aria-label="Back"><span class="mi-ic">' + icon('left', 2) + '</span><span class="mi-t" id="menuTitle">' + esc(back) + '</span></button>'
  : title ? '<div class="mh" id="menuTitle">' + esc(title) + '</div>' : ''];
 let openGroup = null;
 for (const it of items) {
  const group = it !== '-' ? it.group || null : null;
  if (group !== openGroup) {
   if (openGroup) parts.push('</div>');
   if (group) parts.push('<div role="group" aria-labelledby="menu-g-' + esc(group) + '">');
   openGroup = group;
  }
  if (it === '-') { parts.push('<div class="sep" role="separator"></div>'); continue; }
  if (it.heading) { parts.push('<div class="mh mh-sub"' + (group ? ' id="menu-g-' + esc(group) + '"' : '') + '>' + esc(it.heading) + '</div>'); continue; }
  const checked = it.checked !== undefined;
  const role = it.checkbox ? 'menuitemcheckbox' : checked ? 'menuitemradio' : 'menuitem';
  const mark = it.icon !== undefined || it.blankIcon ? '<span class="mi-ic">' + (it.icon || '') + '</span>' : '';
  parts.push('<button role="' + role + '"' + (checked ? ' aria-checked="' + it.checked + '"' : '') + (it.disabled ? ' aria-disabled="true"' : '') + (it.sub ? ' aria-haspopup="menu"' : '') + ' tabindex="-1" data-mi="' + esc(it.id) + '">' + mark + '<span class="mi-t">' + esc(it.label) + '</span>' + (it.holds ? '<span class="sr">, already added</span>' : '') + (it.sub ? '<span class="mi-more">' + icon('right', 2) + '</span>' : '') + (checked || it.holds ? icon('check', 2.2).replace('<svg', '<svg class="' + (it.holds ? 'tick held' : 'tick') + '"') : '') + '</button>');
 }
 if (openGroup) parts.push('</div>');
 return parts.join('');
}
/* Draws the first list, or the second one (`sub`: {title, items}) in its place, and puts the menu where it fits. */
function drawMenu(m, sub = null) {
 const {items, opts, rect, btn} = m._first;
 const list = sub ? sub.items : items, title = sub ? sub.title : opts.title;
 m.innerHTML = menuHtml(list, opts.title, sub ? sub.title : null);
 if (title) m.setAttribute('aria-labelledby', 'menuTitle'); else m.removeAttribute('aria-labelledby');
 m._items = list; m._sub = sub;
 if (m.classList) m.classList.toggle('second', !!sub);
 placeMenu(m, btn, rect, opts);
 for (const hook of menuDrawn) hook();
}
/* An item with `sub` ({title, items}) opens its own list in the same menu, with a line on top that goes back. The picks of both
   lists reach the same `onPick`. */
export function openMenu(btn, items, opts = {}) {
 closeMenu();
 if (closeTimer) finishClose();
 const m = $('#menu');
 seatMenu(m);
 if (m.classList) m.classList.remove('closing');
 m.hidden = false; m._onPick = opts.onPick;
 // `anchor` places the menu under another element than its opener (the search field for its source pill).
 const rect = opts.at ? {left: opts.at.x, right: opts.at.x, top: opts.at.y, bottom: opts.at.y} : (opts.anchor || btn).getBoundingClientRect();
 m._first = {items, opts, rect, btn};
 if (opts.align === 'side') m.dataset.kind = 'side'; else if (opts.kind) m.dataset.kind = opts.kind; else delete m.dataset.kind;
 m.style.minWidth = '';
 drawMenu(m);
 menuOpener = btn; if (btn) btn.setAttribute('aria-expanded', 'true');
 menuReturn = opts.returnTo || btn || null;
 const first = m.querySelector('[aria-checked="true"]') || m.querySelector('[data-mi]'); if (first) first.focus();
}
/* Opens the second list of the item with this id. False when the item has none, so it is an ordinary pick. */
export function openSubMenu(id) {
 const m = $('#menu'), it = m._sub ? null : (m._items || []).find(x => x && x.id === id && x.sub);
 if (!it) return false;
 // The menu keeps the width it had, so its edge stays under the pointer.
 m.style.minWidth = m.offsetWidth + 'px';
 drawMenu(m, {...it.sub, from: id});
 m.scrollTop = 0;
 const first = m.querySelector('[data-mi]:not(.mback)') || m.querySelector('[data-mi]'); if (first) first.focus();
 return true;
}
/* From the second list back to the item that opened it. False when the first list is showing. */
export function backInMenu() {
 const m = $('#menu'), sub = m._sub;
 if (m.hidden || !sub) return false;
 m.style.minWidth = '';
 drawMenu(m);
 const from = m.querySelector('[data-mi="' + sub.from + '"]'); if (from) from.focus();
 return true;
}
/* A click on an item that only moves between the two lists. */
export const menuStep = id => id === BACK ? backInMenu() : openSubMenu(id);
function placeMenu(m, btn, raw, opts) {
 // Under CSS zoom, pointer events, getBoundingClientRect and innerWidth/innerHeight are visual pixels, while
 // offsetWidth/offsetHeight and the left/top we set are logical CSS pixels. Convert the anchor or pointer to the
 // same logical box as the menu's size and the logical viewport before clamping and writing left/top.
 const z = zoomFactor(store.settings.zoom) || 1;
 const r = {left: raw.left / z, right: raw.right / z, top: raw.top / z, bottom: raw.bottom / z};
 const vw = innerWidth / z, vh = innerHeight / z;
 // The sidebar's sort and filter menu sits under the Playlists header flush with the window's left edge; its width and item size
 // are in playlists.css (reference 18).
 m.style.maxHeight = '';
 const mw = m.offsetWidth, mh = m.offsetHeight;
 const gapBelow = opts.align === 'side' || opts.anchor ? 7 : 6;
 const gapAbove = 6;
 let x = opts.align === 'right' ? r.right - mw : r.left, y = (opts.at ? r.top : r.bottom + gapBelow);
 if (opts.align === 'side') x = 0; else x = clamp(x, 8, vw - mw - 8);
 if (opts.at) {
  if (y + mh > vh - 8) y = Math.max(8, r.top - mh);
 } else if (y + mh > vh - 8) {
  // Keep a button-anchored menu clear of its opener: prefer the roomier side and cap height so it scrolls instead of covering the button.
  const spaceBelow = Math.max(0, (vh - 8) - (r.bottom + gapBelow));
  const spaceAbove = Math.max(0, (r.top - gapAbove) - 8);
  if (spaceAbove > spaceBelow) {
   if (mh > spaceAbove) m.style.maxHeight = spaceAbove + 'px';
   y = Math.max(8, r.top - gapAbove - Math.min(mh, spaceAbove));
  } else {
   if (mh > spaceBelow) m.style.maxHeight = spaceBelow + 'px';
   y = r.bottom + gapBelow;
  }
 }
 // The sidebar menu grows from its button: the transform origin sits on the edge nearest the button's centre.
 m.style.transformOrigin = opts.align === 'side' && btn ? ((r.left + r.right) / 2 - x) + 'px ' + (y < r.top ? '100%' : '0px') : '';
 m.style.left = x + 'px'; m.style.top = y + 'px';
}
/* Closes the menu. `refocus` puts focus back on the opener, or on the row/card a context menu was opened on. */
export function closeMenu(refocus) {
 const m = $('#menu'); if (m.hidden) return;
 if (m.classList && m.classList.contains('closing')) return;
 if (m.dataset.kind === 'side' && !motionReduced() && typeof setTimeout === 'function' && m.classList) { m.classList.add('closing'); closeTimer = setTimeout(finishClose, MENU_CLOSE_MS); }
 else hide(m);
 const opener = menuOpener, back = menuReturn || opener;
 if (opener) opener.setAttribute('aria-expanded', 'false');
 menuOpener = null; menuReturn = null;
 if (!refocus || !back || typeof back.focus !== 'function') return;
 if (document.body && typeof document.body.contains === 'function' && !document.body.contains(back)) return;
 back.focus();
}
