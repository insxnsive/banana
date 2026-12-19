import {appleRowOpen, isSavedAppleId} from '../logic/appleLibrary.js';
import {PLAYLIST_SORTS, SERVICES, SERVICE_NAMES, applyShownOrder, filterByService, groupPlaylists, joinWords, playlistMatch, playlistServices, playlistSource, rowSrLabel, songCountLabel, sortPlaylists, visibleRowServices} from '../logic/playlists.js';
import {SIDEBAR, connectedServices, failedServices, isServiceConnected, liveAppleRows, multiService, providerActionsAvailable, providerActive, savedAppleRows, scheduleSyncRetries} from '../providers.js';
import {route} from '../router.js';
import {syncSling} from '../slingshot.js';
import {Lib, save, store} from '../state.js';
import {artHtml, markArtBroken} from '../ui/art.js';
import {$, $$, esc} from '../ui/dom.js';
import {icon, navIcon, serviceIcon, serviceStack} from '../ui/icons.js';
import {artFailed} from './index.js';
import {bindListDrag, flipRows, isDragging, morphList, rowTops} from './sidebarMotion.js';
import {recoverBrokenArt} from '../appleBrowse.js';

export function renderDemoNote() { const d = $('#demo'); d.hidden = !(Lib.data && Lib.data.demo === true); d.innerHTML = d.hidden ? '' : icon('info') + '<span>Silent demo, fictional songs</span>'; }
/* ---------- Rendering: sidebar ---------- */
let lastNavRoute = null;
export function renderNav() {
 const items = [['home', 'Home', 'home'], ['library', 'Library', 'library'], ['liked', 'Liked songs', 'heart']];
 // Leaving Library is the one state change that plays the supplied bookshelf animation: books tip off and
 // return once. Rendering the same page again (a late cover, a list refresh) never replays it.
 const leavingLibrary = lastNavRoute === 'library' && route.name !== 'library';
 lastNavRoute = route.name;
 $('#nav').innerHTML = items.map(([r, label, ic]) => {
  const on = route.name === r;
  return '<button class="navitem" data-act="go" data-route="' + r + '"' + (on ? ' aria-current="page"' : '') + '>' + navIcon(ic, on, leavingLibrary && r === 'library') + '<span>' + label + '</span></button>';
 }).join('');
 syncSling();
}
export const PLS = {filter: '', open: false};
export function sortedPlaylists() {
 return sortPlaylists([...Lib.playlists.values()], store.plSort, store.plPlayed, store.plOrder);
}
/* The sidebar list: the library's playlists plus, while a real Apple Music account is connected, one row per playlist of
   that account's library. Apple rows are views of the live account only: they are never written to Lib.playlists, save()
   or localStorage, and their Recently played order lives in memory with the account (appleBrowse.js). */
function sidebarPlaylists() {
 const apple = liveAppleRows().concat(savedAppleRows());
 if (!apple.length) return sortPlaylists([...Lib.playlists.values()], store.plSort, store.plPlayed, store.plOrder);
 const played = {...store.plPlayed};
 for (const r of apple) if (r.played) played[r.id] = r.played;
 return sortPlaylists([...Lib.playlists.values(), ...apple], store.plSort, played, store.plOrder);
}
/* Apple's library playlists are still on their way and none from an earlier read can be shown yet. */
const appleLoading = () => {
 const a = SIDEBAR.apple;
 return a.on && a.connected && !!a.enabled && a.enabled.libraryPlaylists === true && (a.state === 'idle' || a.state === 'loading') && !a.rows.length;
};
const appleFailed = () => {
 const a = SIDEBAR.apple;
 return a.on && a.connected && !!a.enabled && a.enabled.libraryPlaylists === true && a.state === 'failed';
};
const lookup = id => Lib.songs.get(id);

export function effectiveServiceFilter() {
 if (!multiService()) return 'all';
 const chosen = store.plService;
 return SERVICES.includes(chosen) && connectedServices().includes(chosen) ? chosen : 'all';
}
export function playlistSortIsActive() {
 return store.plSort !== 'custom' || (multiService() && (store.plGroup === true || effectiveServiceFilter() !== 'all'));
}
export function playlistMenuItems() {
 const items = [
  {heading: 'Sort by', group: 'sort'},
  {id: 'sort:custom', label: 'Custom order', checked: store.plSort === 'custom', group: 'sort'},
  {id: 'sort:recent', label: 'Recently played', checked: store.plSort === 'recent', group: 'sort'},
  {id: 'sort:name', label: 'Name', checked: store.plSort === 'name', group: 'sort'},
  {id: 'sort:songs', label: 'Most songs', checked: store.plSort === 'songs', group: 'sort'}
 ];
 if (!multiService()) return items;
 const chosen = effectiveServiceFilter();
 items.push('-', {heading: 'Show', group: 'show'}, {id: 'show:all', label: 'All services', checked: chosen === 'all', blankIcon: true, group: 'show'});
 for (const id of connectedServices()) items.push({id: 'show:' + id, label: SERVICE_NAMES[id], checked: chosen === id, icon: serviceIcon(id, 'lg muted'), group: 'show'});
 items.push('-', {id: 'group:service', label: 'Group by service', checked: store.plGroup === true, checkbox: true});
 return items;
}
/* A sort pick is the one change that moves rows around: the rows glide to their new places (FLIP), the sort icon gives a small
   squash and, in an open menu, the check mark moves to the pick while the menu closes. */
export function applyPlaylistMenuChoice(pick) {
 if (typeof pick !== 'string') return false;
 if (pick.startsWith('sort:')) {
  const sort = pick.slice(5);
  if (!PLAYLIST_SORTS.includes(sort)) return false;
  store.plSort = sort;
 } else if (pick === 'show:all') store.plService = 'all';
 else if (pick.startsWith('show:')) {
  const service = pick.slice(5);
  if (!SERVICES.includes(service) || !connectedServices().includes(service)) return false;
  store.plService = service;
 } else if (pick === 'group:service') store.plGroup = !store.plGroup;
 else return false;
 save();
 if (pick.startsWith('sort:')) { markMenuCheck(pick); tickSortIcon(); }
 renderPlaylists({flip: pick.startsWith('sort:')});
 return true;
}
/* The check mark of the open menu moves to the pick in place, so it can transition while the menu closes. */
function markMenuCheck(pick) {
 for (const b of $$('#menu [data-mi^="sort:"]')) b.setAttribute('aria-checked', String(b.dataset.mi === pick));
}
/* The sort icon's small squash (2px down, scaleY .85, 240 ms), restarted on every sort change. */
function tickSortIcon() {
 const b = $('#plSortBtn');
 if (!b || !b.classList) return;
 b.classList.remove('ticked'); void b.offsetWidth; b.classList.add('ticked');
}

function providerVisible(p) {
 const source = playlistSource(p);
 if (source === 'banana') return true;
 if (!providerActive()) return true;
 if (SERVICES.includes(source)) return isServiceConnected(source);
 return true;
}

/* One playlist row. A library playlist goes to its own page; an Apple Music library playlist (a live row, p.ref set) opens
   its Apple playlist page, the same page its Library card opens. Its count is Apple's own when Apple sent one, otherwise
   the line says Playlist: a count is never made up. */
function playlistRow(p, opts) {
 const apple = playlistSource(p) === 'apple' && (!!p.ref || isSavedAppleId(p.id));
 const count = songCountLabel(p);
 const fullServices = playlistServices(p, lookup);
 // Every provider row carries its tiny grey logo even with one connected service; mixed playlists keep the stack and
 // only connected providers are named. Screen readers get the same service name on the count.
 const services = visibleRowServices(p, {multi: true, showService: true, connected: opts.connected, lookup});
 const activeServices = fullServices.filter(s => opts.connected.includes(s));
 const unavailable = providerActive() && fullServices.length > 0 && activeServices.length === 0 && !SERVICES.includes(playlistSource(p));
 const sr = services.length && !unavailable ? rowSrLabel(p, {multi: true, showService: true, connected: opts.connected, lookup}) : '';
 let mark = '';
 if (services.length === 1) mark = serviceIcon(services[0], 'sm');
 else if (services.length > 1) mark = serviceStack(services, 'sm');
 let body;
 if (unavailable) {
  const hint = 'Reconnect ' + joinWords(fullServices.map(s => SERVICE_NAMES[s])) + ' to play';
  body = '<span class="s plsub"><span class="reconnect">' + esc(hint) + '</span><span class="sr">' + esc(count) + '</span></span>';
 } else {
  const countHtml = sr
   ? '<span class="cnt"><span class="sr">' + esc(sr) + '</span><span aria-hidden="true">' + esc(count) + '</span></span>'
   : '<span class="cnt">' + esc(count) + '</span>';
  body = '<span class="s plsub">' + mark + countHtml + '</span>';
 }
 const current = apple ? appleRowOpen(route, p) : route.name === 'playlist' && route.id === p.id;
 const act = apple ? 'data-act="appleSidebarOpen"' : 'data-act="go" data-route="playlist"';
 // The row sits in two wrappers that let it fold away while a search filters it out (sidebar-motion.css): .plr animates its
 // grid row from 1fr to 0fr, .plr-in clips it. A folded row is inert and out of the tab order. Every wrapper carries a data-mk
 // key, so the list is patched in place (sidebarMotion.js morphList) and each row keeps its element across redraws.
 const gone = !!(opts.query && !(opts.marks && opts.marks.has(p.id)));
 const hit = opts.marks ? opts.marks.get(p.id) : null;
 const button = '<button class="plrow' + (unavailable ? ' off' : '') + '" ' + act + ' data-id="' + esc(p.id) + '" data-fk="pl:' + esc(p.id) + '"' + (current ? ' aria-current="page"' : '') + (gone ? ' tabindex="-1"' : '') + ' aria-roledescription="' + (opts.query ? 'playlist' : 'playlist, draggable') + '" data-mk="b">' + artHtml({cover: p.cover, art: p.art}) + '<span class="ellipsis"><span class="t ellipsis db">' + titleHtml(p.title, hit) + '</span>' + body + '</span></button>';
 return '<div class="plr' + (gone ? ' gone' : '') + '" data-mk="r:' + esc(p.id) + '" data-id="' + esc(p.id) + '"' + (gone ? ' inert' : '') + '><div class="plr-in" data-mk="i">' + button + '</div></div>';
}
/* A playlist title with the letters that match the search wrapped in <mark> (yellow text, no background). */
function titleHtml(title, mark) {
 if (!mark) return esc(title);
 const chars = [...String(title)];
 return esc(chars.slice(0, mark.at).join('')) + '<mark>' + esc(chars.slice(mark.at, mark.at + mark.len).join('')) + '</mark>' + esc(chars.slice(mark.at + mark.len).join(''));
}
/* "No playlist matches “…”." fades in (and out) in place, so it is always drawn while a search has text and only shown when
   no playlist matches. */
function noMatchHtml(query, show) {
 return '<p class="plempty plnomatch' + (show ? ' show' : '') + '" data-mk="nomatch"' + (show ? ' role="status"' : ' aria-hidden="true"') + '>No playlist matches \u201c' + esc(query) + '\u201d.</p>';
}

function syncFailedCard(service) {
 const name = SERVICE_NAMES[service];
 const canAct = providerActionsAvailable();
 const off = canAct ? '' : ' disabled title="Service recovery is not available in this build yet"';
 return '<div class="plsync" role="status"><div class="plsynchead">' + serviceIcon(service, 'lg muted') + '<span class="plsynctitle">' + esc(name + ' didn\'t sync') + '</span></div><p>' + esc('Showing your ' + name + ' playlists from the last sync. Banana retries in a minute.') + '</p><div class="plsyncacts"><button class="plsyncbtn primary" data-act="accountRetry" data-service="' + service + '"' + off + '>Retry</button><button class="plsyncbtn" data-act="accountSignIn" data-service="' + service + '"' + off + '>Sign in again</button></div></div>';
}
/* The live Apple Music read failed: the same card, saying only what is true. Rows from an earlier read, or the pages that
   loaded before a further one failed, stay below it; a
   quiet retry is promised only while one is really scheduled; an expired sign in offers Sign in again (Settings) only. */
function appleFailedCard() {
 const a = SIDEBAR.apple, name = SERVICE_NAMES.apple;
 const expired = a.error === 'expired' || a.error === 'forbidden';
 const kept = a.rows.length > 0;
 let line = expired ? (a.partial ? 'Sign in again to load the rest of your ' + name + ' playlists.' : 'Sign in again to bring your ' + name + ' playlists back.')
  : a.partial ? (a.error === 'offline' ? 'You\'re offline. ' : '') + 'Some of your ' + name + ' playlists couldn\'t load.'
  : a.error === 'offline' ? 'You\'re offline.' + (kept ? ' Showing your ' + name + ' playlists from the last sync.' : '')
  : kept ? 'Showing your ' + name + ' playlists from the last sync.' : 'Your ' + name + ' playlists couldn\'t load.';
 if (!expired && a.retrying) line += ' Banana retries in a minute.';
 const retry = expired ? '' : '<button class="plsyncbtn primary" data-act="appleSidebarRetry" data-fk="pl:apple:retry">Retry</button>';
 return '<div class="plsync" role="status"><div class="plsynchead">' + serviceIcon('apple', 'lg muted') + '<span class="plsynctitle">' + esc(name + ' didn\'t sync') + '</span></div><p>' + esc(line) + '</p><div class="plsyncacts">' + retry + '<button class="plsyncbtn' + (expired ? ' primary' : '') + '" data-act="appleSettings" data-fk="pl:apple:signin">Sign in again</button></div></div>';
}
/* Rows that hold the list's shape while Apple's playlists load: static, hidden from assistive tech. */
const appleSkeleton = (n = 4) => '<div class="plskelrows" aria-hidden="true">' + Array.from({length: n}, () => '<div class="plskelrow"><span class="art"></span><span class="ln"><span class="t"></span><span class="s"></span></span></div>').join('') + '</div>';

function emptyConnectCard() {
 return '<div class="plconnectcard" role="status"><h3>Bring your playlists in</h3><p>Connect Apple Music, Spotify or SoundCloud and your playlists show up here.</p><button class="plconnectbtn" data-act="plConnect">Connect a service</button></div>';
}

function filterPill(multi, chosen) {
 const d = $('#plFilterPill');
 if (!d) return;
 d.innerHTML = multi && chosen !== 'all'
  ? '<span class="plfilterpill">' + serviceIcon(chosen, 'lg muted') + '<span class="plfilter-t">' + esc('Only ' + SERVICE_NAMES[chosen]) + '</span><button class="plfilterx" data-act="plClearService" aria-label="' + esc('Show all services instead of only ' + SERVICE_NAMES[chosen]) + '">' + icon('x', 2.2) + '</button></span>'
  : '';
}

export function renderPlaylists(opts) {
 const multi = multiService(), connected = connectedServices();
 const chosen = effectiveServiceFilter(), grouped = multi && store.plGroup === true;
 // The live Apple Music read has its own card; a provider account state for Apple would only say the same thing twice.
 const appleFail = appleFailed() && (chosen === 'all' || chosen === 'apple');
 const failed = failedServices().filter(s => !(s === 'apple' && appleFail));
 let list = sidebarPlaylists().filter(providerVisible);
 list = filterByService(list, chosen, lookup);
 // A search no longer removes the rows it does not match: they stay in the list and fold away (see playlistRow).
 const hasQuery = !!PLS.filter.trim();
 const marks = new Map();
 if (hasQuery) for (const p of list) { const m = playlistMatch(p.title, PLS.filter); if (m) marks.set(p.id, m); }
 const rowOpts = {multi, showLogo: true, connected, query: hasQuery, marks};
 const shown = hasQuery ? marks.size : list.length;
 const nothingConnected = providerActive() && connected.length === 0;
 // While Apple's playlists load the list keeps the local rows and holds the Apple rows' place with static rows.
 const appleWait = !hasQuery && appleLoading() && (chosen === 'all' || chosen === 'apple');
 let html = '';
 if (nothingConnected) html = emptyConnectCard();
 else if (grouped) {
  const sections = groupPlaylists(list, {connected, lookup});
  const order = ['apple', 'spotify', 'soundcloud', 'banana', 'mixed'];
  for (const service of [...failed, ...(appleFail || appleWait ? ['apple'] : [])]) {
   if (connected.includes(service) && !sections.some(g => g.id === service)) {
    sections.push({id: service, label: SERVICE_NAMES[service], services: [service], playlists: []});
   }
  }
  sections.sort((a, b) => order.indexOf(a.id) - order.indexOf(b.id));
  html += sections.length ? sections.map(g => {
   const collapsed = store.plCollapsed[g.id] === true;
   const mark = g.id === 'mixed' ? serviceStack(g.services, 'lg') : g.id === 'banana' ? '<span class="plgroup-ic">' + icon('library') + '</span>' : serviceIcon(g.id, 'lg muted');
   const fail = g.id !== 'mixed' && g.id !== 'banana' && failed.includes(g.id);
   const card = g.id === 'apple' && appleFail ? appleFailedCard() : fail ? syncFailedCard(g.id) : '';
   const wait = g.id === 'apple' && appleWait;
   const rows = g.playlists.map(p => playlistRow(p, {...rowOpts, showLogo: g.id === 'mixed'})).join('') + (wait ? appleSkeleton(3) : '');
   const hits = hasQuery ? g.playlists.filter(p => marks.has(p.id)).length : g.playlists.length;
   // A group whose playlists all stop matching folds away with them.
   const folded = hasQuery && g.playlists.length > 0 && hits === 0 && !card && !wait;
   return '<div class="plr plg' + (folded ? ' gone' : '') + '" data-mk="g:' + g.id + '"' + (folded ? ' inert' : '') + '><div class="plr-in" data-mk="i"><section class="plgroup" aria-label="' + esc(g.label) + '"' + (wait ? ' aria-busy="true"' : '') + ' data-mk="s"><button class="plgroup-head" data-act="plToggleGroup" data-group="' + g.id + '" data-fk="plg:' + g.id + '" aria-expanded="' + (!collapsed) + '"' + (collapsed ? '' : ' aria-controls="plgroup-' + g.id + '"') + ' data-mk="h">' + mark + '<span class="plgroup-name">' + esc(g.label) + '</span><span class="plgroup-count">' + (wait && !g.playlists.length ? '' : hits) + '</span>' + icon(collapsed ? 'right' : 'down', 2) + '</button>' + card + (collapsed ? '' : '<div class="plgroup-rows" id="plgroup-' + g.id + '" role="group" aria-label="' + esc(g.label) + '" data-mk="r">' + rows + '</div>') + '</section></div></div>';
  }).join('') : (hasQuery ? '' : '<div class="plempty">No playlists yet.</div>');
  if (hasQuery) html += noMatchHtml(PLS.filter.trim(), shown === 0);
 } else {
  if (appleFail) html += appleFailedCard();
  if (failed.length) html += failed.map(syncFailedCard).join('');
  const folderList = !grouped && !hasQuery && Array.isArray(store.plFolders) ? store.plFolders : [];
  const folderRows = folderList.map(f => ({folder: f, rows: list.filter(p => p.local && p.folderId === f.id)})).filter(x => x.rows.length);
  if (folderRows.length) {
   const assigned = new Set(folderRows.flatMap(x => x.rows.map(p => p.id)));
   const rest = list.filter(p => !assigned.has(p.id));
   html += folderRows.map(({folder, rows}) => {
    const collapsed = folder.collapsed === true;
    const boxId = 'plfolder-' + esc(folder.id);
    const head = '<button class="plgroup-head" data-act="plToggleFolder" data-folder-id="' + esc(folder.id) + '" data-fk="plf:' + esc(folder.id) + '" aria-expanded="' + (!collapsed) + '"' + (collapsed ? '' : ' aria-controls="' + boxId + '"') + ' data-mk="h"><span class="plgroup-ic">' + icon('folder') + '</span><span class="plgroup-name">' + esc(folder.title) + '</span><span class="plgroup-count">' + rows.length + '</span>' + icon(collapsed ? 'right' : 'down', 2) + '</button>';
    const rowsHtml = collapsed ? '' : '<div class="plgroup-rows" id="' + boxId + '" role="group" aria-label="' + esc(folder.title) + '" data-mk="r">' + rows.map(p => playlistRow(p, rowOpts)).join('') + '</div>';
    return '<div class="plr plg plfolder" data-mk="f:' + esc(folder.id) + '"><div class="plr-in" data-mk="i"><section class="plgroup plfolder" aria-label="' + esc(folder.title) + '" data-mk="s">' + head + rowsHtml + '</section></div></div>';
   }).join('');
   if (rest.length) html += rest.map(p => playlistRow(p, rowOpts)).join('');
   if (appleWait) html += appleSkeleton(rest.length ? 2 : 4);
  } else {
   if (list.length) html += list.map(p => playlistRow(p, rowOpts)).join('');
   if (appleWait) html += appleSkeleton(list.length ? 2 : 4);
   else if (!list.length && !hasQuery && !failed.length && !appleFail) html += '<div class="plempty">No playlists yet.</div>';
  }
  if (hasQuery) html += noMatchHtml(PLS.filter.trim(), shown === 0);
 }
 drawList(html, appleWait, !!(opts && opts.flip));
 markListEdges();
 filterPill(multi, chosen);
 const sb = $('#plSortBtn'); sb.classList.toggle('on', playlistSortIsActive());
 scheduleSyncRetries();
 syncSling();
}
/* Whether the list goes on above or below what shows, for the fade at that edge (components.css). Run after each draw, on
   scroll and when the list's own box changes (window size, the sidebar cover, the search field). */
export function markListEdges() {
 const el = $('#pllist'), below = el.scrollHeight - el.clientHeight - el.scrollTop;
 el.classList.toggle('more-up', el.scrollTop > 1);
 el.classList.toggle('more-dn', below > 1);
}
export function watchListEdges() {
 const el = $('#pllist');
 el.addEventListener('scroll', markListEdges, {passive: true});
 if (typeof ResizeObserver === 'function') new ResizeObserver(markListEdges).observe(el);
}
/* Draws the list only when its markup changed, and keeps the list's scroll position and a focused row or button across
   the redraw (a late cover or an Apple page must never move the keyboard or the list). A cover that fails to load is
   drawn again as its placeholder, never as a broken image. */
function drawList(html, busy, flip) {
 const el = $('#pllist');
 // A redraw that arrives while a row is being dragged waits: the drop redraws the list with the newest state.
 if (isDragging()) return;
 if (!flip && el._plHtml === html && el.innerHTML === el._plSet) return;
 const a = document.activeElement;
 const inside = a && typeof el.contains === 'function' && el.contains(a) && a.dataset;
 const had = inside ? a.dataset.fk || null : null;
 const top = el.scrollTop;
 const before = flip ? rowTops(el) : null;
 // The list is patched in place where the page has a real DOM (rows keep their elements, so they can fold and glide);
 // the string-only test stand-in sets innerHTML as before.
 const patched = morphList(el, html);
 if (!patched) el.innerHTML = html;
 el._plHtml = html; el._plSet = el.innerHTML;
 if (busy) el.setAttribute('aria-busy', 'true'); else el.removeAttribute('aria-busy');
 if (typeof top === 'number' && el.scrollTop !== top) el.scrollTop = top;
 // Moving a focused row in the DOM drops its focus: the focused playlist keeps it, wherever it went.
 if (inside && (!patched || document.activeElement !== a)) {
  const again = patched && a.isConnected ? a : had ? el.querySelector('[data-fk="' + CSS.escape(had) + '"]') : null;
  if (again && typeof again.focus === 'function') again.focus({preventScroll: true});
 } else if (had && !inside) { /* nothing was focused in the list */ }
 if (flip) flipRows(el, before);
 $$('img[data-tint-src]', el).forEach(img => {
  if (img._plBound) return;
  img._plBound = true;
  const failed = () => { const src = img.getAttribute('src'); if (markArtBroken(src)) { artFailed(); recoverBrokenArt(src); } };
  if (img.complete) { if (img.naturalWidth === 0) failed(); return; }
  img.addEventListener('error', failed, {once: true});
 });
}
/* The playlist search field is always in the page (index.html): a grid row that grows from 0 to 1fr pushes the list down, and
   .pl-search-open on the sidebar reveals the box from the search icon's side (sidebar-motion.css). Closed, it is
   visibility:hidden, so it cannot be tabbed into. */
export function renderPlSearch() {
 const btn = $('#plSearchBtn'), side = $('.side'), row = $('#plSearchRow'), input = $('#plq'), clear = $('#plSearchRow .sf-x');
 btn.setAttribute('aria-pressed', PLS.open);
 btn.setAttribute('aria-expanded', PLS.open);
 if (side && side.classList) side.classList.toggle('pl-search-open', PLS.open);
 if (row) row.setAttribute('aria-hidden', String(!PLS.open));
 if (input) { input.tabIndex = PLS.open ? 0 : -1; if (input.value !== PLS.filter) input.value = PLS.filter; }
 if (clear) clear.tabIndex = PLS.open ? 0 : -1;
 syncSling();
}

/* ---------- Custom order: drag and Alt+Arrow ---------- */
/* Saves the new order of the playlists that were on screen (the rows of one list or one group) as the Custom order and
   switches the sort to it, whatever sort was on: the order on screen at that moment becomes the user's own. Playlists that
   are not in that list (another group, another service filter) keep their places. The other sorts never read or change it. */
export function reorderShown(shownIds, opts) {
 const base = sidebarPlaylists().filter(providerVisible).map(p => p.id);
 store.plOrder = applyShownOrder(base, shownIds, store.plOrder).slice(0, 2000);
 store.plSort = 'custom';
 save();
 renderPlaylists(opts);
 return true;
}
const rowsIn = box => [...box.children].filter(c => c.classList.contains('plr') && !c.classList.contains('gone') && c.dataset.id);
/* Alt+Arrow Up or Down on a focused playlist moves it one place, with the same glide as sorting. Focus stays on that playlist. */
export function moveRowBy(row, delta) {
 const box = row.parentElement, ids = rowsIn(box).map(c => c.dataset.id);
 const id = row.dataset.id, i = ids.indexOf(id), j = i + delta;
 if (i < 0 || j < 0 || j >= ids.length) return false;
 ids.splice(i, 1); ids.splice(j, 0, id);
 reorderShown(ids, {flip: true});
 const again = $('#pllist .plr[data-id="' + CSS.escape(id) + '"] .plrow');
 if (again) again.focus();
 const note = $('#announce'), pl = Lib.playlists.get(id) || SIDEBAR.apple.rows.concat(SIDEBAR.apple.saved).find(x => x.id === id);
 if (note) note.textContent = (pl ? pl.title : 'Playlist') + ' moved to position ' + (j + 1) + ' of ' + ids.length;
 return true;
}
export function initPlaylistMotion(onReorder = () => {}) {
 const list = $('#pllist');
 bindListDrag(list, {canDrag: () => !PLS.filter.trim(), onDrop: ids => { reorderShown(ids); onReorder(); }, onCancel: () => renderPlaylists()});
 list.addEventListener('keydown', e => {
  if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return;
  const row = e.target && e.target.closest ? e.target.closest('.plr[data-id]') : null;
  if (!row || PLS.filter.trim()) return;
  e.preventDefault(); e.stopPropagation();
  if (moveRowBy(row, e.key === 'ArrowUp' ? -1 : 1)) onReorder();
 });
}
