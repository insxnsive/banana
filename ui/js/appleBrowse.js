import {AP, appleConnected, appleTrackId, setThumb} from './apple.js';
import {AA, forgetArtistLinks} from './appleArtist.js';
import {dropHiRes} from './appleHiRes.js';
import {A, QUEUE_CAP, hasOp, live, send} from './host.js';
import {APPLE_ROW_PREFIX, SAVED_APPLE_MAX, SECTION_VIEWS, activeSection, appleRowId, appleTwins, cleanLibSection, cleanSavedApplePlaylists, isSavedAppleId, libState, resolveSavedCard, savedAppleRows, savedCatalogId, savedMetaMatches, savedPlaylistFor, sectionsFor, sidebarAppleRows} from './logic/appleLibrary.js';
import {BROWSE_LINES} from './logic/appleText.js';
import {WIRE, browsePayload, cleanBrowseArt, cleanBrowseFailed, cleanBrowseMeta, cleanBrowsePage, cleanBrowseState, cleanGenre, cleanRef, genreFromSubtitle, isCatalogId, refKey, sameRef} from './logic/appleWire.js';
import {artArrived, artBroken, artKey} from './ui/art.js';
import {identKey} from './logic/clean.js';
import {appleItemFields, appleItemText, arrangeList} from './logic/listTools.js';
import {setSidebarApple} from './providers.js';
import {backStack, focusView, fwdStack, go, route, setRoute} from './router.js';
import {APPLE_SAVED_KEY, Lib, S, save, store} from './state.js';
import {openSongContextMenu} from './actions.js';
import {$} from './ui/dom.js';
import {icon} from './ui/icons.js';
import {closeMenu, openMenu} from './ui/menu.js';
import {toast} from './ui/toast.js';
import {renderView} from './views/index.js';

/* ---------- Apple Music Home and list pages: the page side of appleBrowse ----------
   AB.gen is the account generation of the last appleBrowseState, AB.enabled its collection flags. Every collection the page
   reads (a Home feed, a full shelf, an album or playlist) has one entry in AB.cols, keyed by view and detail reference. An entry
   holds its own state, the loaded items in source order and the next cursor the host verified. AB.pending maps the message id
   of each request still waiting to its entry and the generation it was sent in; an id is in there only until its answer, a
   failure or the timeout, so a late answer has nothing to change. Everything here lives in memory only: a sign-out, a new
   account or a new storefront clears it at once, and nothing is written to the page's saved state. */

/* The page's own wait for one answer. It must outlast what the host may spend on it: a read waiting its turn behind two
   others, Apple's 10 s request limit and one retry of a timed out read. A shorter wait (it was 15 s) gave up while the
   host's retry was still on its way, so a slow Library read showed "Couldn't load" although it would have arrived. */
export const BROWSE_TIMEOUT_MS = 35000;
/* Bounded like the host: at most eight collections, and a collection keeps at most eight pages of 25 rows in the worker.
   Page nine retires the oldest page and its play/open bindings, so the UI list cap is derived from those retained rows
   (8 x 25 = 200) and never shows rows that can no longer open. */
export const COL_LIMIT = 8;
export const LIST_MAX_PAGES = 8;
export const LIST_PAGE_ROWS = 25;
export const MAX_LIST_ITEMS = LIST_MAX_PAGES * LIST_PAGE_ROWS;
export const RECOVERY_MAX_PAGES = 8;
/* The host refuses a next page asked for within 250 ms of the last one (its Load more cooldown), so a page that nobody
   clicked for waits a little longer than that. */
export const BROWSE_FOLLOW_MS = 350;
export const HOME_FEEDS = ['recommendations', 'recent', 'charts'];
const ORDERED = ['playlistTracks', 'albumTracks', 'librarySongs', 'favorites'];
/* Library sections and Liked quietly follow cursors until this many items are loaded; the user gets Load more beyond it. */
export const LIBRARY_FIRST_TARGET = 100;
export const LIBRARY_FOLLOW_MAX_PAGES = 8;
const AUTO_FOLLOW_VIEWS = new Set(['librarySongs', 'libraryAlbums', 'libraryArtists', 'libraryPlaylists', 'favorites']);

/* origins remembers which feed card opened a detail (keyed by the detail entry's key) so a dead host reference can
   refresh that feed once and open the card again with the fresh handle. Entries without a retained route drop their
   origin as soon as they leave the collection set. */
export const AB = {gen: null, seen: null, enabled: null, cols: new Map(), pending: new Map(), songs: new Set(), reg: new Map(), regN: 0, announced: new Set(), onSidebar: null, origins: new Map(), artTimer: 0, artDirty: new Set(), played: new Map(), playedAt: 0, sideLast: [], sideRetry: 0, sideRetries: 0, sideBest: 0, artRec: new Map()};
/* Covers that arrive close together are drawn in one redraw. */
export const BROWSE_ART_REPAINT_MS = 150;
/* Failure codes that mean a host reference or cursor is no longer held: the host evicted its collection or the account
   changed underneath a page. A detail read recovers from these once. Host command errors carry no correlation id, so
   playback commands are never replayed here. */
const STALE_CODES = ['notFound', 'stale', 'invalidRequest'];
export const isStaleCode = code => STALE_CODES.includes(code);

export const colKey = (view, detail) => view + (detail ? ':' + refKey(detail) : '');
export const colOf = (view, detail = null) => AB.cols.get(colKey(view, detail)) || null;
/* True when the host advertises the browse read at all; a host without it shows an honest unavailable line, not a spinner. */
export const browseSupported = () => live && hasOp(WIRE.in.browse);
export const browseOn = () => live && appleConnected() && AB.gen !== null && AB.enabled !== null && hasOp(WIRE.in.browse);
export const viewOn = view => browseOn() && AB.enabled[view] === true;
/* Home shows its Apple section only when one of its feeds can be read for the confirmed account. */
export const homeOn = () => HOME_FEEDS.some(viewOn);

/* ---------- The sidebar's Apple Music playlists ----------
   While an account is connected and the host advertises the libraryPlaylists read, the page reads the account's library
   playlists on its own, without Library being opened, and the sidebar lists each one as a row. The read is the same
   collection entry Library's Playlists section shows, so nothing is asked twice. Further pages are followed quietly (no
   focus move, no announcement) up to SIDEBAR_MAX_PAGES pages and MAX_LIST_ITEMS rows; a page that adds nothing ends it.
   The entry is kept out of the least recently used eviction so browsing other lists never drops the sidebar. A failed
   first or followed page is tried again quietly once a minute, at most SIDEBAR_RETRIES times in a row without the list
   growing; an expired sign in is never retried. A followed page that failed leaves a partial list, and the sidebar says so. */
export const SIDEBAR_VIEW = 'libraryPlaylists';
export const SIDEBAR_MAX_PAGES = 8;
export const SIDEBAR_RETRY_MS = 60000;
export const SIDEBAR_RETRIES = 3;
export const PLAYED_LIMIT = 200;
const NO_QUIET_RETRY = ['expired', 'forbidden'];
const isSidebar = entry => entry.view === SIDEBAR_VIEW && !entry.detail;
/* Why the sidebar's list is missing or not whole: the code of its failed read, or of the next page it still had room for. */
function sideFailure(entry) {
 if (entry.state === 'failed') return entry.error;
 return entry.state === 'done' && entry.more === 'failed' && (entry.pages || 1) < SIDEBAR_MAX_PAGES ? entry.moreError : null;
}
/* The cards behind the rows on screen: the loaded ones, else the last good read of this account generation. */
const sideItems = entry => entry.state === 'done' ? entry.items : AB.sideLast;
function clearSideRetry() { clearTimeout(AB.sideRetry); AB.sideRetry = 0; }
function ensureSidebarPlaylists() {
 if (!viewOn(SIDEBAR_VIEW)) return null;
 const had = colOf(SIDEBAR_VIEW);
 if (had) { recoverMissingArt(had); return had; }
 const e = newEntry(SIDEBAR_VIEW, null);
 request(e, 'first');
 return e;
}
/* After a page of the playlists read: follow its verified cursor while the sidebar still has room. */
function followSidebar(entry) {
 if (!isSidebar(entry) || entry.reqId !== null || entry.state !== 'done' || entry.more !== 'idle') return;
 // pages counts every page the entry holds (first, Load more, recovery or followed), so the bound is the list's, not ours.
 if (entry.cursor === null || (entry.pages || 1) >= SIDEBAR_MAX_PAGES || !appleConnected()) return;
 followLater(entry, entry.cursor, true);
}
function scheduleSideRetry(entry) {
 clearSideRetry();
 const code = sideFailure(entry);
 if (code === null || NO_QUIET_RETRY.includes(code) || AB.sideRetries >= SIDEBAR_RETRIES) return;
 const gen = AB.gen;
 AB.sideRetry = setTimeout(() => {
  AB.sideRetry = 0;
  if (AB.gen !== gen || !appleConnected() || colOf(SIDEBAR_VIEW) !== entry || sideFailure(entry) === null) return;
  AB.sideRetries++;
  retryCol(entry, {quiet: true});
  repaintFor(entry);
 }, SIDEBAR_RETRY_MS);
 if (AB.sideRetry && typeof AB.sideRetry.unref === 'function') AB.sideRetry.unref();
}
/* The Retry on the sidebar's Apple Music card: reads the list again now and resets the quiet retries. */
export function retrySidebarPlaylists() {
 const e = colOf(SIDEBAR_VIEW);
 if (!e) return !!ensureSidebarPlaylists();
 if (sideFailure(e) === null) return false;
 clearSideRetry();
 AB.sideRetries = 0;
 const ok = retryCol(e, {quiet: true});
 repaintFor(e);
 return ok;
}
/* Playing an Apple library playlist moves its sidebar row up in Recently played. Kept per playlist reference, so two
   playlists with the same name never share a play; a refresh gives every playlist a new reference, so each play also keeps
   its twin key (logic/appleLibrary.js). Two plays never share a time. Memory only, cleared with the account. */
export function noteApplePlayed(ref) {
 const e = colOf(SIDEBAR_VIEW);
 if (!e || !ref) return;
 const k = refKey(ref);
 const twins = appleTwins(sideItems(e)), twin = twins.get(k);
 if (twin === undefined) return;
 // A play kept under the reference this playlist had before a refresh is replaced by this one.
 for (const [key, rec] of [...AB.played]) if (key === k || (rec.twin === twin && !twins.has(key))) AB.played.delete(key);
 AB.playedAt = Math.max(Date.now(), AB.playedAt + 1);
 AB.played.set(k, {at: AB.playedAt, twin});
 while (AB.played.size > PLAYED_LIMIT) AB.played.delete(AB.played.keys().next().value);
 syncAppleSidebar();
}
/* The card behind a sidebar row id, with its entry, or null when the row is no longer there. A row kept from the last good
   read opens with its own reference; those go with the account generation, so a row of another account never resolves. */
export function sidebarCard(id) {
 const e = colOf(SIDEBAR_VIEW);
 if (!e || !viewOn(SIDEBAR_VIEW) || typeof id !== 'string' || !id.startsWith(APPLE_ROW_PREFIX)) return null;
 const card = sideItems(e).find(it => it.kind === 'card' && it.ref.kind === 'playlist' && appleRowId(it.ref) === id);
 return card ? {entry: e, card} : null;
}

/* ---------- Saved catalog playlists ----------
   The page keeps a bounded Banana-owned list of catalog playlist metadata for this Apple account session, joined to the
   sidebar by live cards in this run. No host reference is stored on disk: references can be reused for another playlist
   after a restart, so savedRefs remembers one only in memory while this run issued it and a live card confirms the supplied
   title/subtitle. The sidebar rows are the live library rows when the same reference is already there, else the saved
   records with a matched live cover and any reference issued in this run. */
const savedRefs = new Map();
const isCatalogPlaylist = ref => !!ref && ref.namespace === 'catalog' && ref.kind === 'playlist';
function savedRecords() {
 const raw = Array.isArray(store.appleSaved) ? store.appleSaved : [];
 const clean = cleanSavedApplePlaylists(raw);
 if (JSON.stringify(clean) !== JSON.stringify(raw)) { store.appleSaved = clean; save(); }
 const keep = new Set(clean.map(r => r.id));
 for (const id of [...savedRefs.keys()]) if (!keep.has(id)) savedRefs.delete(id);
 return clean;
}
export function appleSavedRecords() { return savedRecords().slice(); }
function clearSavedSession() {
 savedRefs.clear();
 if (store.appleSaved.length) store.appleSaved = [];
 // Remove the session key directly: write() saves localStorage first, so a full localStorage could keep the old list.
 try { if (typeof sessionStorage !== 'undefined') sessionStorage.removeItem(APPLE_SAVED_KEY); } catch { /* blocked storage */ }
}
function livePlaylistCards() {
 const cards = [];
 for (const entry of AB.cols.values()) {
  for (const it of entry.items) {
   if (it.kind === 'card' && it.ref && it.ref.kind === 'playlist') cards.push(it);
   else if (it.kind === 'shelf') for (const x of it.items) if (x.kind === 'card' && x.ref && x.ref.kind === 'playlist') cards.push(x);
  }
 }
 return cards;
}
function relinkSaved() {
 const records = savedRecords();
 if (!records.length) return false;
 const cards = livePlaylistCards();
 let changed = false;
 for (const rec of records) {
  const bound = savedRefs.get(rec.id) || null;
  const match = resolveSavedCard(rec, bound, cards);
  if (!match) continue;
  const ref = cleanRef(match.ref || (match.card && match.card.ref));
  if (ref && (!bound || !sameRef(bound, ref))) savedRefs.set(rec.id, ref);
  if (!isCatalogId(rec.catalogId) && match.card && isCatalogId(match.card.catalogId)) { rec.catalogId = match.card.catalogId; changed = true; }
  if (!rec.genre) { const genre = cleanGenre(match.card.genre) || genreFromSubtitle(match.card.subtitle); if (genre) { rec.genre = genre; changed = true; } }
  if (rec.trackCount == null && Number.isInteger(match.card.trackCount) && match.card.trackCount > 0) { rec.trackCount = match.card.trackCount; changed = true; }
 }
 if (changed) { store.appleSaved = cleanSavedApplePlaylists(records); save(); }
 return changed;
}
function catalogIdForRef(ref) {
 const clean = cleanRef(ref);
 if (!isCatalogPlaylist(clean)) return null;
 for (const card of livePlaylistCards()) {
  if (sameRef(cleanRef(card.ref), clean) && isCatalogId(card.catalogId)) return card.catalogId;
 }
 for (const rec of savedRecords()) {
  const stable = savedCatalogId(rec);
  if (stable && sameRef(cleanRef(savedRefs.get(rec.id) || null), clean)) return stable;
 }
 return null;
}
function playlistSaveInfo(x) {
 if (!x) return null;
 if (x.collection) {
  const ref = cleanRef(x.collection);
  if (!isCatalogPlaylist(ref)) return null;
  return {ref, title: typeof x.title === 'string' ? x.title : '', subtitle: typeof x.sub === 'string' ? x.sub : null, genre: x.genre, trackCount: x.trackCount ?? null, catalogId: catalogIdForRef(ref)};
 }
 const it = x.item;
 if (!it || it.kind !== 'card' || !it.ref || it.ref.kind !== 'playlist') return null;
 const ref = cleanRef(it.ref);
 if (!isCatalogPlaylist(ref)) return null;
 return {ref, title: it.title, subtitle: it.subtitle || null, genre: it.genre, trackCount: Number.isInteger(it.trackCount) ? it.trackCount : null, catalogId: isCatalogId(it.catalogId) ? it.catalogId : null};
}
export function saveApplePlaylist(item) {
 const ref = cleanRef(item && item.ref);
 if (!isCatalogPlaylist(ref)) return null;
 const catalogId = isCatalogId(item && item.catalogId) ? item.catalogId : null;
 const info = {ref, title: item.title, subtitle: item.subtitle || null, genre: item.genre, trackCount: item.trackCount ?? null, catalogId};
 const title = String(info.title || '').trim().slice(0, 200);
 if (!title) return null;
 const subtitle = typeof info.subtitle === 'string' && info.subtitle.trim() ? info.subtitle.trim().slice(0, 512) : null;
 const saved = savedRecords();
 const card = {kind: 'card', ref, title, subtitle};
 if (catalogId) card.catalogId = catalogId;
 // The exact record already bound to this live card in this run.
 let rec = saved.find(r => {
  const bound = cleanRef(savedRefs.get(r.id) || null);
  return isCatalogPlaylist(bound) && sameRef(bound, ref) && savedMetaMatches(r, card);
 }) || null;
 // The same stable catalog playlist under a current-run reference.
 if (!rec && catalogId) rec = saved.find(r => savedCatalogId(r) === catalogId && savedMetaMatches(r, card)) || null;
 // An explicit re-save may bind a metadata-only record, but never one already bound to a different live card and never
 // one that already holds a stable id that this card cannot confirm.
 if (!rec) {
  rec = saved.find(r => {
   if (isCatalogId(r.catalogId)) return false;
   const bound = cleanRef(savedRefs.get(r.id) || null);
   if (isCatalogPlaylist(bound) && !sameRef(bound, ref)) return false;
   return savedMetaMatches(r, card);
  }) || null;
 }
 if (!rec) {
  if (saved.length >= SAVED_APPLE_MAX) {
   const oldest = saved.reduce((min, r, i) => r.savedAt < saved[min].savedAt ? i : min, 0);
   const [gone] = saved.splice(oldest, 1);
   if (gone) savedRefs.delete(gone.id);
  }
  const n = saved.reduce((max, r) => Math.max(max, Number(r.id.slice('appleSaved:'.length)) || 0), 0) + 1;
  rec = {id: 'appleSaved:' + n, title, subtitle, trackCount: Number.isInteger(info.trackCount) && info.trackCount > 0 && info.trackCount < 100000 ? info.trackCount : null, savedAt: Date.now(), catalog: true};
  if (catalogId) rec.catalogId = catalogId;
  saved.push(rec);
 } else {
  rec.catalog = true;
  if (!isCatalogId(rec.catalogId) && catalogId) rec.catalogId = catalogId;
  if (rec.trackCount == null && Number.isInteger(info.trackCount) && info.trackCount > 0) rec.trackCount = info.trackCount;
 }
 const genre = cleanGenre(info.genre) || genreFromSubtitle(rec.subtitle);
 if (genre) rec.genre = genre;
 // This reference came from the live item in this run and its title/subtitle matched the saved record.
 savedRefs.set(rec.id, ref);
 store.appleSaved = cleanSavedApplePlaylists(saved);
 save();
 syncAppleSidebar();
 return rec;
}
export function removeApplePlaylist(item) {
 const saved = savedRecords();
 const rec = savedPlaylistFor(saved, item, savedRefs, livePlaylistCards());
 if (!rec) return false;
 savedRefs.delete(rec.id);
 store.appleSaved = cleanSavedApplePlaylists(saved.filter(r => r.id !== rec.id));
 save();
 syncAppleSidebar();
 return true;
}
export function isApplePlaylistSaved(item) { return !!savedPlaylistFor(savedRecords(), item, savedRefs, livePlaylistCards()); }
/* Keeps the sidebar's Apple Music rows fed by the live account and the playlists read, and starts that read when it can.
   Rows from the last good read of this account generation stay while a Retry loads or fails, so the list never blanks. */
let sidebarKey = '';
/* force: a cover arrived. A cover that failed to load and was sent again keeps its path, and its failure was drawn by a
   page redraw, not here, so the key alone cannot tell; the sidebar draws only when its markup really changed. */
export function syncAppleSidebar(force = false) {
 const on = AP.status !== null, connected = appleConnected();
 const e = connected ? ensureSidebarPlaylists() : null;
 if (e && e.state === 'done') AB.sideLast = e.items.slice();
 const rows = e ? sidebarAppleRows(sideItems(e), AB.played) : [];
 if (connected) relinkSaved();
 let saved = connected ? savedRowsFor(e) : [];
 const failure = e ? sideFailure(e) : null;
 const snap = {
  on, connected, enabled: connected && AB.gen !== null ? AB.enabled : null,
  state: failure !== null ? 'failed' : e ? e.state : 'idle', error: failure, partial: failure !== null && e.state === 'done', retrying: !!AB.sideRetry,
  count: null, rows, saved
 };
 const key = JSON.stringify({...snap, rows: rows.map(r => [r.id, r.title, r.trackCount, artKey(r.art), r.played]), saved: saved.map(r => [r.id, r.title, r.trackCount, artKey(r.art), r.ref ? refKey(r.ref) : '', r.genre || ''])});
 if (key === sidebarKey && !force) return;
 sidebarKey = key;
 setSidebarApple(snap);
 if (typeof AB.onSidebar === 'function') AB.onSidebar();
}
function savedRowsFor(entry) {
 const records = savedRecords();
 if (!records.length) return [];
 const cards = livePlaylistCards();
 const liveLibCards = entry && entry.state === 'done' ? sideItems(entry) : [];
 const rows = savedAppleRows(records, savedRefs, cards, AB.played);
 return rows.filter(row => {
  const rec = records.find(r => r.id === row.id);
  // Only the same live library card hides a saved row; a same-named unrelated card never does.
  return !liveLibCards.some(card => row.ref && sameRef(row.ref, card.ref) && savedMetaMatches(rec, card));
 });
}
/* The live card object and owning entry for a resolved card: keep the real item so cardOrigin names the feed that owns
   it (stale recovery refreshes that feed), falling back to a ref scan if identity was lost. */
function cardOwner(card, ref) {
 for (const entry of AB.cols.values()) {
  for (const it of entry.items) {
   if (it === card) return {entry, card: it};
   if (it.kind === 'shelf') for (const x of it.items) if (x === card) return {entry, card: x};
  }
 }
 if (!isCatalogPlaylist(ref)) return null;
 for (const entry of AB.cols.values()) {
  for (const it of entry.items) {
   if (it.kind === 'card' && sameRef(cleanRef(it.ref), ref)) return {entry, card: it};
   if (it.kind === 'shelf') for (const x of it.items) if (x.kind === 'card' && sameRef(cleanRef(x.ref), ref)) return {entry, card: x};
  }
 }
 return null;
}
function savedPlaylistTarget(id) {
 if (!savedRecords().some(r => r.id === id)) return null;
 relinkSaved();
 const rec = savedRecords().find(r => r.id === id);
 if (!rec) return null;
 const cards = livePlaylistCards();
 const match = resolveSavedCard(rec, savedRefs.get(id) || null, cards);
 let origin = null, item = null, ref = null;
 if (match) {
  const owner = cardOwner(match.card, match.ref);
  const live = owner ? owner.card : match.card;
  ref = cleanRef(match.ref || (live && live.ref));
  item = live;
  if (owner) origin = cardOrigin(owner.entry, live);
 } else {
  const runRef = cleanRef(savedRefs.get(id) || null);
  // If a live card still uses this reference but did not match the saved record, the handle no longer belongs to it.
  const conflict = isCatalogPlaylist(runRef) && cards.some(card => sameRef(cleanRef(card.ref), runRef));
  if (isCatalogPlaylist(runRef) && !conflict) { ref = runRef; item = {...rec, ref}; }
 }
 return {rec, ref, item, origin};
}
function removeSavedById(id) {
 const saved = savedRecords();
 if (!saved.some(r => r.id === id)) return false;
 savedRefs.delete(id);
 store.appleSaved = cleanSavedApplePlaylists(saved.filter(r => r.id !== id));
 save();
 syncAppleSidebar();
 return true;
}
function openSavedPlaylist(id) {
 const target = savedPlaylistTarget(id);
 if (!target) return;
 const {rec, ref, item, origin} = target;
 // A saved record after a restart has no live match and no reference this run issued: fail locally, never send an old ref.
 if (!isCatalogPlaylist(ref)) { toast(BROWSE_LINES.itemGone); return; }
 if (ref && !savedRefs.has(id)) savedRefs.set(id, ref);
 openList('playlistTracks', ref, item.title || rec.title, item.subtitle ?? rec.subtitle ?? null, origin, item.genre || rec.genre);
}
/* The quiet retries are counted again once the list is whole or longer than it has been since it last was. Loading the same
   first pages again is no progress, so a next page that always fails cannot keep them going for good. */
function countSideProgress(entry) {
 if (entry.reqId === null && !entry.follow && sideFailure(entry) === null) { AB.sideRetries = 0; AB.sideBest = 0; return; }
 if (entry.items.length > AB.sideBest) { AB.sideRetries = 0; AB.sideBest = entry.items.length; }
}
/* The host turned the playlists read off within the same account generation: its list, play order and quiet retry go, and
   turning it on again reads from the start. A page waiting for this list settles instead of loading for good. */
function dropSidebar() {
 const e = colOf(SIDEBAR_VIEW);
 clearSideRetry(); AB.sideRetries = 0; AB.sideBest = 0; AB.sideLast = []; AB.played.clear();
 if (!e) return;
 retire(e); AB.cols.delete(e.key); AB.artDirty.delete(e);
 const after = e.after; e.after = [];
 for (const fn of after) if (typeof fn.fail === 'function') fn.fail('unavailable');
}

/* ---------- Page announcements: one polite region outside the view, so a redraw never reads the page again ---------- */
export function announce(text) {
 const el = $('#announce');
 if (!el) return;
 // The same words twice in a row would not be read again: a trailing no-break space makes them new.
 el.textContent = el.textContent === text ? text + '\u00a0' : text;
}
/* "Loading Apple Music" is said once per region until that region has loaded or failed. */
export function announceLoading(region) {
 if (AB.announced.has(region)) return;
 AB.announced.add(region);
 announce(BROWSE_LINES.loading);
}

/* ---------- Action registry: drawn controls name a short token; a click looks the item up at that moment ---------- */
export function clearReg() { AB.reg.clear(); AB.regN = 0; }
export function reg(x) { const t = 'a' + (++AB.regN); AB.reg.set(t, x); return t; }
const regOf = el => { const t = el && el.dataset ? el.dataset.ai : undefined; return t ? AB.reg.get(t) || null : null; };

/* ---------- Requests ---------- */
function retire(entry) {
 if (!entry) return;
 clearTimeout(entry.timer); entry.timer = 0;
 clearTimeout(entry.follow); entry.follow = 0;
 if (entry.reqId !== null && AB.pending.has(entry.reqId) && AB.pending.get(entry.reqId).entry === entry) AB.pending.delete(entry.reqId);
 entry.reqId = null;
}
/* Origins are kept only while a live detail entry or a retained history route still names that detail key. A detail
   opened through Play has no route, so its origin goes when its entry leaves the collection set. */
function pruneOrigins() {
 const keep = new Set();
 const addRoute = r => { if (r && r.name === 'appleList' && typeof r.id === 'string') keep.add(r.id); };
 addRoute(route);
 for (const item of backStack) if (item && item.route) addRoute(item.route);
 for (const item of fwdStack) if (item && item.route) addRoute(item.route);
 for (const e of AB.cols.values()) if (e.detail) keep.add(e.key);
 for (const key of [...AB.origins.keys()]) if (!keep.has(key)) AB.origins.delete(key);
}
function newEntry(view, detail) {
 const key = colKey(view, detail);
 const entry = {key, view, detail, title: null, sub: null, origin: detail ? (AB.origins.get(key) || null) : null, staleTries: 0, state: 'idle', error: null, items: [], cursor: null, rawCursor: null, total: null, collection: null, more: 'idle', moreError: null, focusFrom: -1, reqId: null, timer: 0, follow: 0, after: [], songs: new Set()};
 AB.cols.delete(key);
 AB.cols.set(key, entry);
 // Least recently used first: Home feeds are touched on every Home draw, so they stay. The rows of a list that goes are
 // dropped with it, unless something still shows or plays them, so the page songs stay bounded with the lists.
 // The library playlists read feeds the sidebar, which is always on screen, so it is never the one that goes.
 while (AB.cols.size > COL_LIMIT) {
  const oldest = [...AB.cols.keys()].find(k => k !== SIDEBAR_VIEW && k !== key);
  if (oldest === undefined) break;
  const gone = AB.cols.get(oldest);
  retire(gone); AB.cols.delete(oldest);
  purgeSongs(gone.songs);
 }
 pruneOrigins();
 return entry;
}
// One retained search page lets typing rerank immediately. Retire only the old
// request, keeping its displayed songs alive until the replacement is adopted.
export function requestCatalog(query, retry = false) {
 if (!viewOn('search') || !browsePayload('search', null, null, false, query)) return;
 const entry = colOf('search') || newEntry('search', null);
 if (entry.query === query && !retry) return;
 retire(entry);
 touch(entry);
 entry.query = query;
 request(entry);
 repaintFor(entry);
}
function touch(entry) { AB.cols.delete(entry.key); AB.cols.set(entry.key, entry); }

/* Sends one page request for an entry. mode is first, more or refresh. A request already on its way is never sent twice.
   More uses the display cursor by default; recovery passes its raw host cursor explicitly so a cleared Load more cursor
   never stops the scan. */
export function request(entry, mode = 'first', cursor = null, {quiet = false} = {}) {
 if (!entry || !viewOn(entry.view) || entry.reqId !== null) return false;
 const next = mode === 'more' ? (cursor !== null ? cursor : entry.cursor) : null;
 // A next page that is waiting for the host's cooldown is already on its way, unless the user clicks Load more now:
 // a click replaces the quiet follow instead of being refused for a few hundred milliseconds.
 if (mode === 'more' && entry.follow) {
  if (quiet || entry.more === 'loading') return false;
  clearTimeout(entry.follow); entry.follow = 0;
 }
 if (mode === 'more' && (entry.state !== 'done' || next === null)) return false;
 const payload = browsePayload(entry.view, entry.detail, next, mode === 'refresh', entry.query);
 if (!payload) return false;
 // Reading the list again from its first page leaves no failed next page behind, or a later Retry would ask for that one.
 if (mode !== 'more') { entry.more = 'idle'; entry.moreError = null; clearTimeout(entry.follow); entry.follow = 0; }
 const id = send(WIRE.in.browse, payload);
 if (!Number.isSafeInteger(id)) {
  if (mode === 'more') { entry.more = 'failed'; entry.moreError = 'unavailable'; } else { entry.state = 'failed'; entry.error = 'unavailable'; }
  if (isSidebar(entry)) { scheduleSideRetry(entry); syncAppleSidebar(); }
  return false;
 }
 const gen = AB.gen;
 entry.reqId = id;
 if (mode === 'more') { entry.more = 'loading'; entry.moreError = null; } else { entry.state = 'loading'; entry.error = null; }
 AB.pending.set(id, {entry, gen, mode, quiet});
 entry.timer = setTimeout(() => { if (AB.pending.has(id) && AB.pending.get(id).entry === entry) fail(entry, mode, 'timeout'); }, BROWSE_TIMEOUT_MS);
 return true;
}
/* Asks for the next page without a click, once the host's cooldown after the last page is over. The entry shows as loading
   more while it waits. A refresh or the end of the entry (retire) cancels it. */
function followLater(entry, cursor, quiet, showLoading = true) {
 if (entry.reqId !== null || entry.follow) return;
 // A quiet initial follow for a Library first load leaves Load more usable while it waits; sidebar and recovery
 // follows keep showing their loading state as before.
 if (showLoading) { entry.more = 'loading'; entry.moreError = null; }
 entry.follow = setTimeout(() => {
  entry.follow = 0;
  if (AB.cols.get(entry.key) !== entry || entry.reqId !== null) return;
  if (!request(entry, 'more', cursor, {quiet})) fail(entry, 'more', 'unavailable');
 }, BROWSE_FOLLOW_MS);
 if (showLoading) repaintFor(entry);
}
/* ---------- Recovery from an evicted host reference ----------
   The worker keeps a bounded number of collections and pages, and drops older references when it makes room. A detail
   read that meets a dead reference recovers once: the page refreshes the feed that owned the card with refresh:true,
   follows its fresh cursor within a bounded number of pages, matches the card again by its typed reference and stable
   supplied fields, and sends the detail read once more. Two indistinguishable cards stop with an honest ambiguity line,
   and a second refusal settles honestly. Playback commands are never retried here: host command errors are not correlated,
   so replaying a batch could repeat accepted commands or restart playback after an unrelated refusal. */
const detailViewOf = ref => !ref ? null : ref.kind === 'album' ? 'albumTracks' : ref.kind === 'playlist' ? 'playlistTracks' : ref.kind === 'artist' ? 'artistAlbums' : null;
const cardStableKey = it => it && it.kind === 'card'
 ? 'card|' + it.ref.namespace + '|' + it.ref.kind + '|' + it.title + '|' + (it.subtitle || '') + '|' + (it.trackCount == null ? '' : it.trackCount)
 : '';
/* A catalog playlist card with a stable catalog id names the same playlist when its title and subtitle also match, even
   after a refresh gives it a new opaque handle. Other cards have no identity here beyond their reference: metadata alone
   is never proof. */
const sameCatalogPlaylist = (original, candidate) => !!(original && candidate
 && original.kind === 'card' && candidate.kind === 'card'
 && original.ref && candidate.ref
 && original.ref.namespace === 'catalog' && original.ref.kind === 'playlist'
 && candidate.ref.namespace === 'catalog' && candidate.ref.kind === 'playlist'
 && isCatalogId(original.catalogId)
 && candidate.catalogId === original.catalogId
 && candidate.title === original.title
 && (candidate.subtitle || '') === (original.subtitle || ''));
/* Visits cards in a feed directly or inside nested recommendation shelves, and rows/tabs in list pages. */
function eachFreshItem(entry, fn) {
 for (const it of entry.items) {
  if (it.kind === 'shelf') { for (const x of it.items) if (x.kind === 'card' && fn(x)) return true; }
  else if (fn(it)) return true;
 }
 return false;
}
/* Exact typed references win even when cards reorder. A catalog playlist card with the same stable catalog id and
   matching title/subtitle is the same playlist even when its opaque handle changed, so it is an exact identity match
   too. Metadata-only candidates are never used to open or play an item: the wire cannot attest that a cursorless page
   is complete rather than trimmed, so without a stable catalog id the scan stays exact-reference-only. Two
   indistinguishable candidates still report ambiguity instead of picking by position. */
function matchFreshCard(entry, original) {
 const wantRef = cleanRef(original && original.ref), wantKey = cardStableKey(original);
 let exactRefCard = null, catalogCard = null; const candidates = [];
 eachFreshItem(entry, it => {
  if (!it || it.kind !== 'card') return false;
  if (wantRef && sameRef(cleanRef(it.ref), wantRef)) { exactRefCard = it; return true; }
  if (!catalogCard && sameCatalogPlaylist(original, it)) catalogCard = it;
  if (wantKey && cardStableKey(it) === wantKey) candidates.push(it);
  return false;
 });
 const exact = exactRefCard || catalogCard;
 if (exact) return {exact, fallback: null, ambiguous: false};
 return {exact: null, fallback: candidates.length === 1 ? candidates[0] : null, ambiguous: candidates.length > 1};
}
function matchFreshShelf(entry, origin) {
 const wantRef = cleanRef(origin && origin.ref);
 let exact = null; const candidates = [];
 for (const it of entry.items) {
  if (!it || it.kind !== 'shelf') continue;
  if (wantRef && sameRef(cleanRef(it.ref), wantRef)) { exact = it; break; }
  if (it.title === origin.shelfTitle) candidates.push(it);
 }
 return {exact, fallback: candidates.length === 1 ? candidates[0] : null, ambiguous: candidates.length > 1};
}
function remapDetail(entry, freshRef, title, sub, genre) {
 const oldKey = entry.key, newKey = colKey(entry.view, freshRef);
 const origin = AB.origins.get(oldKey) || entry.origin || null;
 entry.detail = freshRef;
 if (title) entry.title = title;
 if (sub !== undefined) entry.sub = sub;
 if (genre !== undefined) entry.genre = genre;
 if (origin) entry.origin = origin;
 if (newKey !== oldKey) {
  if (AB.cols.get(oldKey) === entry) AB.cols.delete(oldKey);
  entry.key = newKey; AB.cols.set(newKey, entry);
  if (origin) { AB.origins.delete(oldKey); AB.origins.set(newKey, origin); }
 }
 const fix = r => r && r.name === 'appleList' && r.id === oldKey ? {...r, id: newKey, ref: freshRef, title: entry.title || r.title, sub: entry.sub !== null && entry.sub !== undefined ? entry.sub : r.sub, ...(entry.genre || r.genre ? {genre: entry.genre || r.genre} : {})} : r;
 const cur = fix(route);
 if (cur !== route && (cur.id !== route.id || cur.ref !== route.ref || cur.title !== route.title || cur.sub !== route.sub || cur.genre !== route.genre)) setRoute(cur);
 for (const list of [backStack, fwdStack]) for (let i = 0; i < list.length; i++) {
  const item = list[i];
  if (item && item.route) { const n = fix(item.route); if (n !== item.route) list[i] = {...item, route: n}; }
 }
}
/* The entry for a card's owning feed: the live one when it is still loaded, else a fresh entry that will read the feed
   again. A parent that is itself a detail keeps its own origin chain through AB.origins. */
function ownerEntry(origin, child) {
 if (!origin || !origin.key || origin.key === child.key) return null;
 let parent = AB.cols.get(origin.key) || null;
 if (parent && parent === child) return null;
 if (!parent) parent = newEntry(origin.view, origin.detail || null);
 return parent;
}
/* A refresh of the owning feed has arrived: look for the exact typed reference, or for a catalog playlist card with the
   same stable catalog id and matching metadata when its handle rotated. When it is not on the loaded pages yet, keep
   following the raw host cursor up to RECOVERY_MAX_PAGES. The display cursor is never used to decide whether the scan
   ended: a duplicate-only page, the row cap or host frame trimming can clear it without the host attesting exhaustion.
   Metadata-only matches are refused, and exhaustion, the page bound or a second refusal settles honestly because
   staleTries is already one. */
function makeRecoveryHandler(entry, origin, retryMode) {
 const handler = freshParent => {
  if (!appleConnected() || AB.gen === null || AB.cols.get(entry.key) !== entry) return;
  handler.pages += 1;
  const match = origin.kind === 'shelf' ? matchFreshShelf(freshParent, origin) : matchFreshCard(freshParent, origin.item);
  if (!match.exact) {
   const parentLive = freshParent.state === 'done' && AB.cols.get(freshParent.key) === freshParent;
   const atBound = handler.pages >= RECOVERY_MAX_PAGES;
   const rawNext = freshParent.rawCursor;
   const canFollow = parentLive && rawNext !== null && !atBound;
   if (canFollow) {
    freshParent.after.push(handler);
    followLater(freshParent, rawNext, false);
    return;
   }
   // A metadata-only candidate is never proof of the same item: refuse it at exhaustion, at the bound or after trimming.
   fail(entry, retryMode, (match.fallback || match.ambiguous) ? 'ambiguous' : 'notFound');
   return;
  }
  const freshItem = match.exact;
  let freshRef = null, title = entry.title, sub = entry.sub;
  if (origin.kind === 'shelf') {
   freshRef = cleanRef(freshItem.ref);
   if (freshItem.title) title = freshItem.title;
  } else {
   freshRef = cleanRef(freshItem.ref);
   title = freshItem.title; sub = freshItem.subtitle;
  }
  const fits = freshRef && (origin.kind === 'shelf' ? freshRef.kind === 'shelf' : detailViewOf(freshRef) === entry.view);
  if (!fits) { fail(entry, retryMode, 'notFound'); return; }
  const genre = origin.kind === 'shelf' ? undefined : freshItem.genre;
  remapDetail(entry, freshRef, title, sub, genre);
  if (!request(entry, retryMode)) { fail(entry, retryMode, 'unavailable'); return; }
  repaintFor(entry);
 };
 handler.pages = 0;
 handler.fail = code => { fail(entry, retryMode, code === 'ambiguous' ? 'ambiguous' : isStaleCode(code) ? 'notFound' : code); };
 handler.title = entry.title || BROWSE_LINES.itemGone;
 return handler;
}
/* Starts the one recovery for an entry. mode is the request mode the caller wants after the owning feed is refreshed
   ('first' for a detail that never loaded, 'refresh' if a detail page itself must be reloaded). */
function recoverStale(entry, mode) {
 if (!entry || !appleConnected() || AB.gen === null || entry.staleTries >= 1) return false;
 const origin = entry.detail ? (entry.origin || AB.origins.get(entry.key) || null) : null;
 if (origin && entry.detail) {
  const parent = ownerEntry(origin, entry);
  let pendingParent = parent && parent.reqId !== null ? AB.pending.get(parent.reqId) : null;
  // A page the sidebar is following on its own gives way: recovery refreshes the feed, and its late answer is ignored.
  if (pendingParent && pendingParent.mode === 'more' && pendingParent.quiet && !parent.after.length) { retire(parent); parent.more = 'idle'; pendingParent = null; }
  if (parent && parent.view && viewOn(parent.view) && !(pendingParent && pendingParent.mode === 'more')) {
   entry.staleTries = 1;
   touch(parent);
   const handler = makeRecoveryHandler(entry, origin, mode);
   parent.after.push(handler);
   if (parent.reqId !== null) return true;
   if (request(parent, 'refresh')) { repaintFor(parent); return true; }
   parent.after.pop();
  }
 }
 // A top-level feed or a detail without its owning card is refreshed itself once with refresh:true.
 entry.staleTries = 1;
 if (request(entry, 'refresh')) { repaintFor(entry); return true; }
 entry.staleTries = 0;
 return false;
}
function fail(entry, mode, code) {
 retire(entry);
 // A cover recovery that failed changes nothing: the list and its rows stay as they are, and the next try waits its turn.
 if (mode === 'art') return;
 if (entry.view === 'search') {
  entry.state = 'failed';
  entry.error = code;
  repaintFor(entry);
  return;
 }
 if (mode !== 'more' && isStaleCode(code) && recoverStale(entry, mode)) return;
 if (mode === 'more') {
  entry.more = 'failed'; entry.moreError = code;
  const waiting = entry.after.filter(fn => typeof fn.fail === 'function');
  if (waiting.length) { entry.after = entry.after.filter(fn => typeof fn.fail !== 'function'); for (const fn of waiting) fn.fail(code); }
  if (isSidebar(entry)) { scheduleSideRetry(entry); syncAppleSidebar(); }
  repaintFor(entry);
  return;
 }
 const after = entry.after; entry.after = [];
 const oldSongs = entry.songs;
 entry.songs = new Set(); entry.items = []; entry.cursor = null; entry.rawCursor = null;
 entry.state = 'failed';
 entry.error = code === 'ambiguous' ? 'ambiguous' : entry.detail ? (isStaleCode(code) ? 'notFound' : code) : (isStaleCode(code) ? 'unavailable' : code);
 entry.staleTries = 0;
 purgeSongs(oldSongs);
 for (const fn of after) if (typeof fn.fail === 'function') fn.fail(code);
 const actions = after.filter(fn => typeof fn.fail !== 'function');
 if (isSidebar(entry)) { scheduleSideRetry(entry); syncAppleSidebar(); }
 repaintFor(entry);
 // A Play, Add to queue or detail read waiting for this list says once why it could not finish.
 if (actions.length) toast(code === 'ambiguous' ? BROWSE_LINES.itemAmbiguous : isStaleCode(code) && entry.detail ? BROWSE_LINES.itemGone : BROWSE_LINES.listFailed(actions[0].title || 'this collection'));
}

/* The entry for a collection, asked for when it has none yet. A failed entry is asked again only by Retry. */
export function ensureCol(view, detail = null) {
 if (!viewOn(view)) return null;
 let entry = colOf(view, detail);
 // Shown again: a list that still misses covers asks for them once more (bounded in recoverArt).
 if (entry) { touch(entry); recoverMissingArt(entry); return entry; }
 entry = newEntry(view, detail);
 request(entry, 'first');
 return entry;
}
export function ensureHome() {
 if (!homeOn()) return;
 let asked = false;
 for (const v of HOME_FEEDS) if (viewOn(v)) { const had = colOf(v); const e = ensureCol(v); if (!had && e && e.state === 'loading') asked = true; }
 if (asked) announceLoading('home');
}
/* Library at Apple Music: only the chosen section is read, once per account generation; a finished or failed page is
   asked again by its own Retry, never by a redraw. */
export function ensureLibrary(source, section) {
 if (source !== 'apple' || !live || !appleConnected() || AB.gen === null || AB.enabled === null) return;
 const secs = sectionsFor(AB.enabled);
 if (!secs.length) return;
 const sec = activeSection(cleanLibSection(section), secs);
 const view = SECTION_VIEWS[sec];
 if (!viewOn(view)) return;
 const had = colOf(view);
 const e = ensureCol(view);
 if (!had && e && e.state === 'loading') announceLoading('lib:' + view);
}
/* Liked songs: the Apple Music Favorites feed is read only when the host advertises the view; on a PC-only filter the
   page stays purely local until the listener picks All or Apple Music. */
export function ensureLiked(filter = 'all') {
 if (filter === 'pc' || !live || !appleConnected() || AB.gen === null || AB.enabled === null) return;
 if (AB.enabled.favorites !== true) return;
 const had = colOf('favorites');
 const e = ensureCol('favorites');
 if (!had && e && e.state === 'loading') announceLoading('liked');
}
/* Library and Liked first loads quietly follow cursors until enough rows are loaded for the initial view. The host cooldown
   is respected through followLater; the page bound mirrors the sidebar follow. */
function autoFollow(entry) {
 if (!AUTO_FOLLOW_VIEWS.has(entry.view) || entry.detail || isSidebar(entry)) return;
 if (!appleConnected() || entry.reqId !== null || entry.follow || entry.state !== 'done' || entry.more !== 'idle') return;
 if (entry.items.length >= LIBRARY_FIRST_TARGET || entry.cursor === null || (entry.pages || 1) >= LIBRARY_FOLLOW_MAX_PAGES) return;
 followLater(entry, entry.cursor, true, false);
}
/* quiet: asked by the sidebar, so a page it brings moves no focus and says nothing. */
export function retryCol(entry, {quiet = false} = {}) {
 if (!entry || entry.reqId !== null) return false;
 const ok = retryRequest(entry, quiet);
 if (ok && isSidebar(entry)) { clearSideRetry(); syncAppleSidebar(); }
 return ok;
}
function retryRequest(entry, quiet) {
 if (entry.more === 'failed') {
  // A cursor the host no longer holds cannot be retried: the whole list is read again from its first page.
  if (entry.moreError === 'invalidRequest' || entry.moreError === 'stale' || entry.moreError === 'notFound') { entry.items = []; entry.cursor = null; entry.rawCursor = null; entry.more = 'idle'; return request(entry, 'refresh'); }
  // A page recovery asked for by the raw cursor is asked for by it again when the display cursor is gone.
  return request(entry, 'more', entry.cursor !== null ? entry.cursor : entry.rawCursor, {quiet});
 }
 AB.announced.delete(entry.key);
 return request(entry, 'first');
}

/* ---------- Answers ---------- */
const songKey = t => identKey(t.identity);
/* An item's source identity: a position in an ordered list (so a repeated song stays), the recording elsewhere, and the
   typed reference for cards and shelves. */
export function itemKey(it, ordered) {
 if (it.kind === 'song') return ordered ? 'p' + it.position : 's' + songKey(it.track);
 return 'r' + refKey(it.ref);
}
function adopt(it, entry) {
 if (it.kind === 'song') { it.sid = appleTrackId(it.track); AB.songs.add(it.sid); entry.songs.add(it.sid); }
 else if (it.kind === 'shelf') for (const x of it.items) adopt(x, entry);
 return it;
}
const pendingOf = id => AB.pending.has(id) ? AB.pending.get(id) : null;

export function onAppleBrowsePage(p) {
 const page = cleanBrowsePage(p);
 const pend = page && pendingOf(page.id);
 if (!pend) return;
 const {entry, quiet} = pend;
 let {mode} = pend;
 // A page from another account or storefront is never shown: its rows are dropped and the list can be asked again.
 if (!appleConnected() || page.generation !== AB.gen || pend.gen !== AB.gen) { fail(entry, mode, 'stale'); return; }
 if (mode === 'art') {
  // The cached first page again: the rows are the ones on screen, and their covers follow as appleBrowseArt for the same
  // collection and revision. Only a list the host had to read anew (another revision) replaces the rows, as a first page.
  const c = entry.collection;
  if (page.view !== entry.view || !sameRef(page.detail, entry.detail)) { fail(entry, mode, 'unavailable'); return; }
  if (c && c.key === page.collection.key && c.revision === page.collection.revision) { retire(entry); return; }
  mode = 'first';
 }
 if (page.view !== entry.view || !sameRef(page.detail, entry.detail)) { fail(entry, mode, 'unavailable'); return; }
 if (mode === 'more' && entry.collection && (entry.collection.key !== page.collection.key || entry.collection.revision !== page.collection.revision)) { fail(entry, mode, 'stale'); return; }
 retire(entry);
 const oldSongs = mode === 'more' ? null : entry.songs;
 if (mode !== 'more') entry.songs = new Set();
 const ordered = ORDERED.includes(entry.view);
 const seen = new Set(mode === 'more' ? entry.items.map(it => itemKey(it, ordered)) : []);
 const fresh = [];
 for (const it of page.items) { const k = itemKey(it, ordered); if (seen.has(k)) continue; seen.add(k); fresh.push(adopt(it, entry)); }
 entry.collection = page.collection;
 /* The wire cannot distinguish upstream exhaustion from frame trimming, a short page or the UI list cap, since all
    can remove the cursor. The display cursor only decides whether Load more is offered; counts, actions and detail
    totals always stay bounded. rawCursor keeps the host page's cursor separate for recovery scans, which never treat
    a cleared display cursor or an absent raw cursor as proof of exhaustion. */
 entry.rawCursor = page.cursor;
 if (mode !== 'more') entry.total = page.total ?? null;
 else if (page.total !== undefined) entry.total = page.total;
 if (mode === 'more') {
  const room = Math.max(0, MAX_LIST_ITEMS - entry.items.length), added = fresh.slice(0, room);
  entry.focusFrom = added.length ? entry.items.length : -1;
  entry.items = entry.items.concat(added);
  entry.doneAt = Date.now();
  entry.pages = (entry.pages || 1) + 1;
  // A page that added nothing is no verified progress, and the page-count cap stops Load more even when short pages
  // left the list under MAX_LIST_ITEMS: the worker retires a cached page per page loaded, not per 25 rows.
  entry.cursor = added.length && entry.items.length < MAX_LIST_ITEMS && entry.pages < LIST_MAX_PAGES ? page.cursor : null;
  entry.more = 'idle'; entry.moreError = null;
  // A page the sidebar followed on its own moves no focus and says nothing: nobody asked for it.
  if (quiet) entry.focusFrom = -1;
  else announce(added.length ? added.length + (added.length === 1 ? ' item' : ' items') + ' added' : 'No more items');
 } else {
  entry.items = fresh.slice(0, MAX_LIST_ITEMS);
  entry.doneAt = Date.now();
  entry.state = 'done'; entry.error = null; entry.more = 'idle'; entry.moreError = null; entry.focusFrom = -1; entry.staleTries = 0;
  entry.pages = 1;
  entry.cursor = entry.items.length < MAX_LIST_ITEMS && entry.pages < LIST_MAX_PAGES ? page.cursor : null;
  purgeSongs(oldSongs);
 }
 const sidebar = isSidebar(entry);
 const hasSaved = savedRecords().length > 0;
 if (hasSaved) { relinkSaved(); syncAppleSidebar(); }
 if (sidebar) { clearSideRetry(); syncAppleSidebar(); }
 const after = entry.after; entry.after = [];
 repaintFor(entry);
 if (mode === 'more' && !quiet) focusRow(entry);
 for (const run of after) run(entry);
 if (sidebar && AB.cols.get(entry.key) === entry) {
  followSidebar(entry);
  countSideProgress(entry);
 } else if (!sidebar && AB.cols.get(entry.key) === entry) {
  autoFollow(entry);
 }
}
export function onAppleBrowseFailed(p) {
 const f = cleanBrowseFailed(p);
 const pend = f && pendingOf(f.id);
 if (!pend) return;
 const {entry, mode} = pend;
 fail(entry, mode, !appleConnected() || f.generation !== AB.gen || pend.gen !== AB.gen ? 'stale' : f.code);
}

/* ---------- Covers ----------
   A row or card that carried artKey may get its cover later, as a local art path. The cover is taken only for the account
   generation on screen, for a loaded collection with the same key and revision (a refresh or another page of the account
   voids older covers), and for the one item that carried that key with that occurrence key (song) or reference id (card).
   A card keeps its path on the item; a song row gives it to its page song as a thumbnail, so the row, its card, the player
   bar and Now playing draw it, while the art of the live queue entry still wins for that entry. Everything is in memory and
   goes with its list, account or sign-out. */
const ownsArt = (it, a) => it.artKey === a.artKey && (it.kind === 'song' ? it.key === a.resourceId : it.kind === 'card' && it.ref.id === a.resourceId);
function artItem(entry, a) {
 for (const it of entry.items) {
  if (it.kind === 'shelf') { for (const x of it.items) if (ownsArt(x, a)) return x; } else if (ownsArt(it, a)) return it;
 }
 return null;
}
export function onAppleBrowseArt(p) {
 const a = cleanBrowseArt(p);
 if (!a || !appleConnected() || AB.gen === null || a.generation !== AB.gen) return;
 let changed = false;
 for (const entry of AB.cols.values()) {
  const c = entry.collection;
  if (!c || c.key !== a.collection.key || c.revision !== a.collection.revision) continue;
  const it = artItem(entry, a);
  if (!it) continue;
  if (it.kind === 'card') {
   // The same path sent again after it failed to load is held again: the card draws the picture instead of the placeholder.
   const revived = artBroken(a.art);
   artArrived(a.art);
   if (it.art !== a.art || revived) { it.art = a.art; changed = true; AB.artDirty.add(entry); }
   continue;
  }
  const s = Lib.songs.get(it.sid);
  if (s && s.apple && setThumb(s, a.art)) { changed = true; AB.artDirty.add(entry); }
 }
 if (changed && !AB.artTimer) AB.artTimer = setTimeout(repaintArt, BROWSE_ART_REPAINT_MS);
}
/* ---------- Covers that went missing ----------
   The host holds covers in a bounded memory list. A cover it dropped answers 404 and draws the placeholder (ui/art.js), and a
   cover whose download was dropped from a full queue never arrives at all. Asking for the list's first page again is
   answered from the host's cache, without reading Apple, and brings back the covers of every page the host still holds for
   that list, under the rows' own keys. So a list recovers its covers when one fails to load on screen, or when the listener
   comes back to a list that still misses some, without a restart. Bounded per list: one ask at a time, none sooner than
   ART_RECOVER_MS after the last, and at most ART_RECOVER_TRIES in ART_RECOVER_WINDOW_MS, so nothing can turn into a storm. */
export const ART_RECOVER_MS = 5000;
export const ART_RECOVER_TRIES = 3;
export const ART_RECOVER_WINDOW_MS = 60000;
/* A list's covers are judged missing only this long after its last page arrived: downloads are still on their way before. */
export const ART_MISSING_AFTER_MS = 10000;
const songThumb = it => { const s = it.kind === 'song' ? Lib.songs.get(it.sid) : null; return s ? s.thumb : undefined; };
const artOf = it => it.kind === 'card' ? it.art : songThumb(it);
function eachArtItem(entry, fn) {
 for (const it of entry.items) {
  if (it.kind === 'shelf') { for (const x of it.items) if (fn(x)) return true; } else if (fn(it)) return true;
 }
 return false;
}
export function recoverArt(entry, now = Date.now()) {
 if (!entry || AB.cols.get(entry.key) !== entry || !viewOn(entry.view) || entry.state !== 'done' || !entry.collection) return false;
 if (entry.reqId !== null || entry.follow) return false;
 const rec = AB.artRec.get(entry.key);
 if (rec && now - rec.first >= ART_RECOVER_WINDOW_MS) AB.artRec.delete(entry.key);
 const cur = AB.artRec.get(entry.key);
 if (cur && (now - cur.at < ART_RECOVER_MS || cur.tries >= ART_RECOVER_TRIES)) return false;
 const payload = browsePayload(entry.view, entry.detail, null, false, entry.query);
 if (!payload) return false;
 const id = send(WIRE.in.browse, payload);
 if (!Number.isSafeInteger(id)) return false;
 AB.artRec.set(entry.key, {first: cur ? cur.first : now, at: now, tries: (cur ? cur.tries : 0) + 1});
 entry.reqId = id;
 AB.pending.set(id, {entry, gen: AB.gen, mode: 'art', quiet: true});
 entry.timer = setTimeout(() => { if (AB.pending.has(id) && AB.pending.get(id).entry === entry) fail(entry, 'art', 'timeout'); }, BROWSE_TIMEOUT_MS);
 return true;
}
/* A cover path failed to load on screen: every list that shows it asks for its covers again. */
export function recoverBrokenArt(path) {
 if (typeof path !== 'string' || !path || !browseOn()) return 0;
 let asked = 0;
 for (const entry of [...AB.cols.values()]) {
  if (eachArtItem(entry, it => artOf(it) === path) && recoverArt(entry)) asked++;
 }
 return asked;
}
/* A list being shown again that still misses covers it was promised: rows with a cover key and no picture, or a picture
   that failed to load and is drawn as the placeholder (no image is on screen to fail again, so only this brings it back). */
export function recoverMissingArt(entry, now = Date.now()) {
 if (!entry || entry.state !== 'done' || !entry.doneAt || now - entry.doneAt < ART_MISSING_AFTER_MS) return false;
 if (!eachArtItem(entry, it => { if (!it.artKey) return false; const a = artOf(it); return !a || artBroken(a); })) return false;
 return recoverArt(entry, now);
}

/* A real count from the host for one playlist card of a live page: update every matching cached entry, its sidebar rows
   and the visible page. Never makes up a count; a page outside the current collection or revision is ignored. */
export function onAppleBrowseMeta(p) {
 const m = cleanBrowseMeta(p);
 if (!m || !appleConnected() || AB.gen === null || m.generation !== AB.gen) return;
 let changed = false;
 for (const entry of AB.cols.values()) {
  const c = entry.collection;
  if (!c || c.key !== m.collection.key || c.revision !== m.collection.revision) continue;
  for (const it of entry.items) {
   if (it.kind === 'card' && it.ref.id === m.resourceId && it.trackCount !== m.trackCount) {
    it.trackCount = m.trackCount; changed = true; AB.artDirty.add(entry);
   }
  }
 }
 if (!changed) return;
 syncAppleSidebar(true);
 if (AB.artTimer) return;
 AB.artTimer = setTimeout(repaintArt, BROWSE_ART_REPAINT_MS);
}

/* Draws the page again when it shows a collection that got covers: Home, an Apple list, a Library section or Liked. An
   album or playlist page is drawn again for any cover, since its header shows the cover of the card that opened it. */
function repaintArt() {
 AB.artTimer = 0;
 const dirty = [...AB.artDirty];
 AB.artDirty.clear();
 // The sidebar rows draw the covers of the playlists read: they take them first, without a page redraw. Saved rows
 // also take a cover that arrives on their matched card in any loaded list.
 if (dirty.some(isSidebar) || (dirty.length && savedRecords().length)) syncAppleSidebar(true);
 if (route.name === 'appleList' || dirty.some(e => pageRegion(e) !== null)) renderView({keepFocus: true});
}
/* The cover of an album or playlist card the page has loaded, for the header of its list page; undefined when none has one. */
export function cardArt(ref) {
 const k = refKey(ref);
 for (const entry of AB.cols.values()) {
  for (const it of entry.items) {
   for (const x of it.kind === 'shelf' ? it.items : [it]) if (x.kind === 'card' && x.art && refKey(x.ref) === k) return x.art;
  }
 }
 return undefined;
}

/* A new generation voids every page, cursor, handle and pending request of the old one. It also voids the artist links of
   songs the page keeps (the queue, a search, an artist page): the host forgets the artists it named when the account changes
   or signs in again, so a kept link would open nothing or another account's artist. AB.seen is the last generation the page
   saw at all, kept across a disconnect, so a reconnect under a new generation is caught too; the first one of a run replaces
   nothing. The host names the artists again with the next page or search that shows those songs. */
export function onAppleBrowseState(p) {
 const st = cleanBrowseState(p);
 if (!st) return;
 if (AB.seen !== null && st.generation !== AB.seen) forgetArtistLinks();
 AB.seen = st.generation;
 // The first generation after connecting replaces no account, so what the page already asked for under it stays.
 if (st.generation !== AB.gen) { dropBrowse(AB.gen !== null); AB.gen = st.generation; }
 AB.enabled = st.enabled;
 if (!st.enabled.search && colOf('search')) {
  const old = colOf('search');
  retire(old); AB.cols.delete(old.key); purgeSongs(old.songs);
 }
 if (!viewOn(SIDEBAR_VIEW)) dropSidebar();
 leaveDeadRoutes();
 syncAppleSidebar();
 if (route.name === 'home' || route.name === 'appleList' || route.name === 'library' || route.name === 'liked' || route.name === 'search') renderView({keepFocus: true});
}

/* Clears every Apple Music page, pending request, list and row the account gave, and its large covers. */
export function dropBrowse(accountEnded = true) {
 for (const entry of AB.cols.values()) retire(entry);
 clearTimeout(AB.artTimer); AB.artTimer = 0; AB.artDirty.clear();
 // The sidebar's Apple rows, their last good read and quiet retry go with the generation; their play order with the account.
 clearSideRetry(); AB.sideRetries = 0; AB.sideBest = 0; AB.sideLast = [];
 // Large covers go with the account generation too: the host forgot them and their requests.
 if (accountEnded) { dropHiRes(); AB.played.clear(); savedRefs.clear(); clearSavedSession(); }
 AB.cols.clear(); AB.pending.clear(); AB.announced.clear();
 AB.origins.clear(); AB.artRec.clear();
 clearReg();
 purgeSongs();
}
/* Browse rows become page songs so the existing queue path can play them. They go with the account, or with the list that
   was evicted, unless the queue, a search, an artist page or another loaded list still shows the same recording. */
function purgeSongs(ids = null) {
 const keep = new Set();
 if (S.cur) keep.add(S.cur.song);
 for (const e of S.up) keep.add(e.song);
 for (const e of AP.cache.values()) for (const id of e.ids || []) keep.add(id);
 for (const e of AA.cache.values()) for (const id of e.songs || []) keep.add(id);
 for (const e of AB.cols.values()) for (const id of e.songs) keep.add(id);
 for (const id of ids ? [...ids] : [...AB.songs]) {
  if (keep.has(id)) continue;
  AB.songs.delete(id);
  const s = Lib.songs.get(id);
  if (s && s.apple && s.transient) { Lib.songs.delete(id); if (Lib.byIdent.get(identKey(s.identity)) === id) Lib.byIdent.delete(identKey(s.identity)); }
 }
 if (!ids) AB.songs.clear();
}
/* Called when the account stops being connected (apple.js). Nothing is read again until the host confirms the account with
   a new appleBrowseState, which it sends after every authorization. */
export function onAppleDisconnected() {
 dropBrowse();
 AB.gen = null; AB.enabled = null;
 leaveDeadRoutes();
 syncAppleSidebar();
}
/* An Apple list in history belongs to one account generation. When that ends the route returns to Home and the history
   forgets it, so Back never opens a page of another account. An Apple Library or Liked view left in history returns to
   its local parent when the account is gone: Library comes back on this PC and Liked songs on All. */
export const listRouteValid = r => !!r && r.name === 'appleList' && appleConnected() && AB.gen !== null && r.gen === AB.gen && viewOn(r.view);
function leaveDeadRoutes() {
 const apple = appleConnected() && AB.gen !== null;
 const dead = x => x.route && ((x.route.name === 'appleList' && !listRouteValid(x.route)) ||
  (!apple && ((x.route.name === 'library' && x.route.source === 'apple') || (x.route.name === 'liked' && x.route.filter === 'apple'))));
 backStack.splice(0, backStack.length, ...backStack.filter(x => !dead(x)));
 fwdStack.splice(0, fwdStack.length, ...fwdStack.filter(x => !dead(x)));
 if (route.name === 'appleList' && !listRouteValid(route)) { setRoute({name: 'home'}); renderView({keepFocus: true}); pruneOrigins(); return; }
 if (!apple && route.name === 'library' && route.source === 'apple') { setRoute({name: 'library', source: 'pc'}); renderView({keepFocus: true}); }
 else if (!apple && route.name === 'liked' && route.filter === 'apple') { setRoute({name: 'liked', filter: 'all'}); renderView({keepFocus: true}); }
 pruneOrigins();
}

/* The live region an entry settles on, when the page on screen is the one showing it; null for any other entry. */
function pageRegion(entry) {
 if (route.name === 'search' && (entry.view === 'search' || entry.view === 'genres' || isSidebar(entry))) return 'search';
 if (route.name === 'home' && (HOME_FEEDS.includes(entry.key) || entry.key === 'genres')) return 'home';
 if (route.name === 'appleList' && route.id === entry.key) return entry.key;
 if (route.name === 'library') {
  const st = libState(route);
  if (st.source !== 'apple' || entry.detail) return null;
  const sec = activeSection(cleanLibSection(route.section), sectionsFor(AB.enabled));
  return SECTION_VIEWS[sec] === entry.view ? 'lib:' + entry.key : null;
 }
 if (route.name === 'liked' && !entry.detail && entry.view === 'favorites') return 'liked';
 return null;
}
const repaintFor = entry => {
 const region = pageRegion(entry);
 if (!region) return;
 if (entry.state !== 'loading') AB.announced.delete(region);
 renderView({keepFocus: true});
};
/* The focus target of item i on a list page: a track row has the key itself, and so does a song card that can't play; any
   other card is reached by its first control (the open button), whose key is the item key plus a suffix. */
function itemTarget(v, i) {
 return v.querySelector('[data-fk="i' + i + '"]') || v.querySelector('[data-fk^="i' + i + ':"]');
}
/* After Load more, the first new item takes focus. When nothing was added the button is gone, so focus goes to the last
   item, or to the page heading: never to the page body. */
function focusRow(entry) {
 const from = entry.focusFrom;
 entry.focusFrom = -1;
 if (!pageRegion(entry)) return;
 const v = $('#view'); if (!v || typeof v.querySelector !== 'function') return;
 let el = from >= 0 ? itemTarget(v, from) : null;
 if (!el) {
  const a = document.activeElement;
  if (a && a !== document.body) return;
  el = entry.items.length ? itemTarget(v, entry.items.length - 1) : null;
 }
 if (el && typeof el.focus === 'function') el.focus({preventScroll: false}); else focusView();
}

/* ---------- Routes ---------- */
export function listRoute(view, detail, title, sub = null, genre = null) {
 const ref = detail ? cleanRef(detail) : null;
 const clean = cleanGenre(genre);
 const r = {name: 'appleList', id: colKey(view, ref), view, ref, title, sub, gen: AB.gen};
 if (clean) r.genre = clean;
 return r;
}
export function openList(view, detail, title, sub = null, origin = null, genre = null) {
 if (!viewOn(view)) return;
 const ref = detail ? cleanRef(detail) : null;
 if (detail && !ref) return;
 if (ref) {
  const key = colKey(view, ref);
  if (origin) AB.origins.set(key, origin);
  // A reference that already failed honestly after its one recovery gets a fresh user-initiated attempt on reopen.
  const old = AB.cols.get(key);
  if (old && old.state === 'failed' && (old.error === 'notFound' || old.error === 'ambiguous')) { retire(old); AB.cols.delete(key); }
 }
 go(listRoute(view, ref, title, sub, genre));
 pruneOrigins();
}
const cardOpenable = item => !!(item && item.kind === 'card' && item.ref && detailViewOf(item.ref));
const cardOrigin = (entry, item) => entry && item
 ? {key: entry.key, view: entry.view, detail: entry.detail || null, kind: 'card', item} : null;

/* ---------- Actions ---------- */
/* The table's visible order follows the per-list sort and filter; card/sidebar Play and Add to queue keep the whole
   loaded collection in source order, while page Play/Shuffle and row Play follow what is on screen. */
const arrangedItems = entry => arrangeList(entry.key, entry.items, store.listSort, {textOf: appleItemText, fieldsOf: appleItemFields}).items;
const playableIdsFrom = items => items.filter(it => it.kind === 'song' && it.availability === 'playable').map(it => it.sid);
/* The row's place among the playable rows, by occurrence: a song listed twice starts from the row that was picked. */
function rowStartOf(entry, item, items = entry.items) {
 let n = 0;
 for (const r of items) {
  if (r.kind !== 'song' || r.availability !== 'playable') continue;
  if (r === item) return n;
  n++;
 }
 return -1;
}
/* Play or queue the loaded songs of a collection. Only rows the host gave as playable go: an upload or unavailable row is
   never sent. A collection with a further page says so, so a partial queue is never presented as the whole playlist. */
function playLoadedNow(entry, title, {queue = false, shuffle = false, at = 0, view = false} = {}) {
 const ids = view ? playableIdsFrom(arrangedItems(entry)) : playableIdsFrom(entry.items);
 if (!ids.length) { toast(BROWSE_LINES.nothingPlayable(title)); return false; }
 if (queue) { A.addToQueue(ids); return true; }
 const start = Math.min(Math.max(0, at), ids.length - 1);
 // The queue path sends the picked song and at most QUEUE_CAP more, so the label names what is really sent.
 const sent = Math.min(shuffle ? ids.length : ids.length - start, QUEUE_CAP + 1);
 // The label always names the bounded slice that is sent: the wire cannot prove a whole collection complete.
 const label = title + ' (' + (start === 0 && !shuffle ? 'first ' : '') + sent + (sent === 1 ? ' song)' : ' songs)');
 A.playList(ids, start, {kind: 'apple', id: entry.key, title: label}, shuffle, !!at);
 if (entry.view === 'playlistTracks' && entry.detail) noteApplePlayed(entry.detail);
 return true;
}
export function playLoaded(entry, title, opts = {}) { return playLoadedNow(entry, title, opts); }
/* Play or queue an album or playlist from its card: its first page is read (or reused) and then queued through the existing
   Apple queue path. The answer must still belong to this account, or nothing plays. */
export function actCollection(ref, title, opts, origin = null) {
 const clean = cleanRef(ref);
 if (!clean || (clean.kind !== 'album' && clean.kind !== 'playlist')) return;
 const view = detailViewOf(clean);
 if (!view || !viewOn(view)) return;
 const key = colKey(view, clean);
 const existing = colOf(view, clean);
 if (origin) { AB.origins.set(key, origin); if (existing) existing.origin = origin; }
 if (existing && existing.state === 'done') { touch(existing); playLoaded(existing, title, opts); return; }
 const entry = existing || newEntry(view, clean);
 const gen = AB.gen;
 // Each different action waits its turn and runs in the order it was asked (Play, then Add to queue, does both); the same
 // action asked again while the list loads is the same request, so it runs once.
 const kind = (opts && opts.queue ? 'q' : 'p') + (opts && opts.shuffle ? 's' : '');
 if (entry.after.some(r => r.kind === kind)) { if (entry.reqId === null) request(entry, 'first'); return; }
 const run = e => { if (AB.gen === gen && appleConnected()) playLoaded(e, title, opts); };
 run.title = title; run.kind = kind;
 entry.after.push(run);
 if (entry.reqId === null) request(entry, 'first');
}

function openAppleMenu(btn, at, items, onPick, returnTo) {
 if (btn) openMenu(btn, items, {align: 'right', returnTo: returnTo || btn, onPick});
 else openMenu(null, items, {at, returnTo: returnTo || null, onPick});
}
/* Apple's visible More buttons use the same working menus as right-click and keyboard context menus. */
function itemMenu(btn, x) {
 if (!x) return false;
 if (x.collection) {
  const ref = cleanRef(x.collection);
  if (ref && ref.kind === 'album') return openAppleAlbumContextMenu({kind: 'album', from: 'collection', x, anchor: btn}, null, {btn});
  if (ref && ref.kind === 'playlist') return openApplePlaylistContextMenu({kind: 'playlist', from: 'collection', x, anchor: btn}, null, {btn});
  return false;
 }
 const it = x.item;
 if (!it) return false;
 if (it.kind === 'song') return it.sid ? openSongContextMenu(it.sid, null, {playable: it.availability === 'playable', btn}) : false;
 if (it.kind === 'card' && it.ref && it.ref.kind === 'playlist') return openApplePlaylistContextMenu({kind: 'playlist', from: 'card', item: it, entry: x.entry, anchor: btn}, null, {btn});
 if (it.kind === 'card' && it.ref && it.ref.kind === 'album') return openAppleAlbumContextMenu({kind: 'album', from: 'card', item: it, entry: x.entry, anchor: btn}, null, {btn});
 return false;
}

/* ---------- Context menus for Apple album/artist/playlist cards, headers and sidebar rows ----------
   The row menu and the More button share the same working actions. A catalog playlist can be saved or removed from the
   sidebar; a library playlist never offers Save/Remove. A saved row with no live reference only offers removal, so no
   dead playback item appears. */
export function appleContextTarget(el) {
 if (!el || typeof el.closest !== 'function') return null;
 const rowEl = el.closest('.plrow[data-act="appleSidebarOpen"]');
 if (rowEl) {
  const id = rowEl.dataset.id;
  if (!id) return null;
  if (isSavedAppleId(id)) return {kind: 'playlist', from: 'saved', id, anchor: rowEl};
  const found = sidebarCard(id);
  if (found && found.card && found.card.kind === 'card' && found.card.ref && found.card.ref.kind === 'playlist') return {kind: 'playlist', from: 'sidebar', card: found.card, entry: found.entry, anchor: rowEl};
  return null;
 }
 const colEl = el.closest('.colhead');
 if (colEl) {
  const more = colEl.querySelector ? colEl.querySelector('[data-act="appleMore"]') : null;
  const x = regOf(more);
  const ref = x && x.collection ? cleanRef(x.collection) : null;
  if (ref && ref.kind === 'playlist') return {kind: 'playlist', from: 'collection', x, anchor: more || colEl};
  if (ref && ref.kind === 'album') return {kind: 'album', from: 'collection', x, anchor: more || colEl};
  return null;
 }
 // The redesigned search grid draws Apple album, artist and playlist cards as .findCard. Playlists, albums and artists
 // have real working menus; local cards are handled by rowMenus.js.
 const findEl = el.closest('.findCard');
 if (findEl) {
  const artistBtn = findEl.querySelector ? findEl.querySelector('[data-act="go"][data-route="appleArtist"]') : null;
  if (artistBtn && artistBtn.dataset && artistBtn.dataset.id) return {kind: 'artist', id: artistBtn.dataset.id, title: artistBtn.dataset.title || '', anchor: artistBtn};
  const more = findEl.querySelector ? findEl.querySelector('[data-act="findOpen"], [data-act="findPlay"], [data-ai]') : null;
  const x = regOf(more);
  if (!x || !x.ref || !x.ref.kind) return null;
  if (x.ref.kind !== 'playlist' && x.ref.kind !== 'album') return null;
  const title = x.name || x.title || '';
  if (!title) return null;
  const item = {kind: 'card', ref: x.ref, title, subtitle: x.owner || x.subtitle || x.artist || null, genre: x.genre,
   trackCount: Number.isInteger(x.total) ? x.total : (Number.isInteger(x.trackCount) ? x.trackCount : null),
   catalogId: isCatalogId(x.catalogId) ? x.catalogId : null};
  return {kind: x.ref.kind, from: 'card', item, entry: null, anchor: more || findEl};
 }
 const cardEl = el.closest('.card.acard, .card.aplcard');
 if (!cardEl) return null;
 let aiEl = cardEl.querySelector ? cardEl.querySelector('[data-act="appleOpen"], [data-act="applePlay"], [data-act="appleMore"]') : null;
 if (!aiEl && cardEl.querySelector) aiEl = cardEl.querySelector('[data-ai]');
 const x = regOf(aiEl);
 if (!x || !x.item) return null;
 if (x.item.kind === 'song') return {kind: 'song', id: x.item.sid, playable: x.item.availability === 'playable' && !(cardEl.classList && cardEl.classList.contains('off')), anchor: aiEl || cardEl};
 if (x.item.kind === 'card' && x.item.ref && (x.item.ref.kind === 'playlist' || x.item.ref.kind === 'album')) return {kind: x.item.ref.kind, from: 'card', item: x.item, entry: x.entry, anchor: aiEl || cardEl};
 return null;
}
export function openApplePlaylistContextMenu(target, at, opts = {}) {
 if (!target || target.kind !== 'playlist') return false;
 let ref = null, title = '', subtitle = null, genre = null, origin = null, info = null, isDetail = false, isCurrent = false, savedId = null;
 if (target.from === 'saved') {
  savedId = target.id;
  const st = savedPlaylistTarget(savedId);
  if (st) {
   const rec = st.rec, item = st.item;
   ref = cleanRef(st.ref);
   title = (item && item.title) || rec.title || '';
   subtitle = (item && item.subtitle) || rec.subtitle || null;
   genre = (item && item.genre) || rec.genre;
   origin = st.origin;
  }
 } else if (target.from === 'collection') {
  const x = target.x;
  ref = cleanRef(x.collection);
  title = typeof x.title === 'string' ? x.title : '';
  subtitle = typeof x.sub === 'string' ? x.sub : null;
  genre = x.genre;
  info = playlistSaveInfo(x);
  isDetail = true;
  isCurrent = true;
 } else {
  const item = target.from === 'sidebar' ? target.card : target.item;
  const entry = target.entry;
  if (!item || !item.ref || item.ref.kind !== 'playlist') return false;
  ref = cleanRef(item.ref);
  if (!ref) return false;
  title = item.title || '';
  subtitle = item.subtitle || null;
  genre = item.genre;
  origin = cardOrigin(entry, item);
  info = playlistSaveInfo({item, entry});
  isCurrent = !!(route && route.name === 'appleList' && route.view === 'playlistTracks' && route.ref && sameRef(route.ref, ref));
 }
 const saved = info ? savedPlaylistFor(savedRecords(), info, savedRefs, livePlaylistCards()) : null;
 const canBrowse = !!ref && detailViewOf(ref) === 'playlistTracks' && viewOn('playlistTracks');
 const items = [];
 if (canBrowse) {
  items.push({id: 'play', label: 'Play', icon: icon('play')}, {id: 'shuffle', label: 'Shuffle', icon: icon('shuffle')}, {id: 'queue', label: BROWSE_LINES.addToQueue, icon: icon('queue')});
  if (!isDetail && !isCurrent) items.push({id: 'open', label: 'Open', icon: icon('right')});
 }
 const saveItem = savedId ? {id: 'unsave', label: BROWSE_LINES.removeFromSidebar, icon: icon('minus')}
  : info ? {id: saved ? 'unsave' : 'save', label: saved ? BROWSE_LINES.removeFromSidebar : BROWSE_LINES.savePlaylist, icon: icon(saved ? 'minus' : 'plus')} : null;
 if (saveItem) { if (items.length) items.push('-'); items.push(saveItem); }
 if (!items.length) return false;
 const btn = opts.btn || null;
 openAppleMenu(btn, at, items, pick => {
  if (pick === 'play') { if (canBrowse) actCollection(ref, title, {}, origin); }
  else if (pick === 'shuffle') { if (canBrowse) actCollection(ref, title, {shuffle: true}, origin); }
  else if (pick === 'queue') { if (canBrowse) actCollection(ref, title, {queue: true}, origin); }
  else if (pick === 'open' && canBrowse) { if (savedId) openSavedPlaylist(savedId); else openList('playlistTracks', ref, title, subtitle, origin, genre); }
  else if (pick === 'save' && info) saveApplePlaylist(info);
  else if (pick === 'unsave') { if (savedId) removeSavedById(savedId); else if (info) removeApplePlaylist(info); }
 }, opts.returnTo || btn || target.anchor || null);
 return true;
}
export function openAppleAlbumContextMenu(target, at, opts = {}) {
 if (!target || target.kind !== 'album') return false;
 let ref = null, title = '', subtitle = null, genre = null, origin = null, isDetail = false, isCurrent = false;
 if (target.from === 'collection') {
  const x = target.x;
  ref = cleanRef(x.collection);
  title = typeof x.title === 'string' ? x.title : '';
  subtitle = typeof x.sub === 'string' ? x.sub : null;
  genre = x.genre;
  isDetail = true;
  isCurrent = true;
 } else {
  const item = target.item;
  const entry = target.entry;
  if (!item || !item.ref || item.ref.kind !== 'album') return false;
  ref = cleanRef(item.ref);
  if (!ref) return false;
  title = item.title || '';
  subtitle = item.subtitle || null;
  genre = item.genre;
  origin = cardOrigin(entry, item);
  isCurrent = !!(route && route.name === 'appleList' && route.view === 'albumTracks' && route.ref && sameRef(route.ref, ref));
 }
 const canBrowse = !!ref && detailViewOf(ref) === 'albumTracks' && viewOn('albumTracks');
 const items = [];
 if (canBrowse) {
  items.push({id: 'play', label: 'Play', icon: icon('play')}, {id: 'shuffle', label: 'Shuffle', icon: icon('shuffle')}, {id: 'queue', label: BROWSE_LINES.addToQueue, icon: icon('queue')});
  if (!isDetail && !isCurrent) items.push({id: 'open', label: 'Open', icon: icon('right')});
 }
 if (!items.length) return false;
 const btn = opts.btn || null;
 openAppleMenu(btn, at, items, pick => {
  if (pick === 'play') { if (canBrowse) actCollection(ref, title, {}, origin); }
  else if (pick === 'shuffle') { if (canBrowse) actCollection(ref, title, {shuffle: true}, origin); }
  else if (pick === 'queue') { if (canBrowse) actCollection(ref, title, {queue: true}, origin); }
  else if (pick === 'open' && canBrowse) openList('albumTracks', ref, title, subtitle, origin, genre);
 }, opts.returnTo || btn || target.anchor || null);
 return true;
}
export function openAppleArtistContextMenu(target, at, opts = {}) {
 if (!target || target.kind !== 'artist') return false;
 const id = typeof target.id === 'string' ? target.id : '';
 if (!id) return false;
 const items = [{id: 'open', label: 'Open', icon: icon('right')}];
 const btn = opts.btn || null;
 openAppleMenu(btn, at, items, pick => { if (pick === 'open') go({name: 'appleArtist', id}); }, opts.returnTo || btn || target.anchor || null);
 return true;
}

/* Clicks on Apple controls. True when the action was one of these. */
export function browseAct(act, el) {
 const x = regOf(el);
 switch (act) {
  // A sidebar row opens its Apple playlist page exactly as its Library card does, with the read as the card's owner.
  case 'appleSidebarOpen': {
   const id = el && el.dataset ? el.dataset.id : undefined;
   if (isSavedAppleId(id)) { openSavedPlaylist(id); return true; }
   const found = sidebarCard(id);
   if (found && cardOpenable(found.card)) openList(detailViewOf(found.card.ref), found.card.ref, found.card.title, found.card.subtitle, cardOrigin(found.entry, found.card), found.card.genre);
   return true;
  }
  case 'appleSidebarRetry': retrySidebarPlaylists(); return true;
  case 'appleOpen': {
   const it = x && x.item;
   if (cardOpenable(it)) openList(detailViewOf(it.ref), it.ref, it.title, it.subtitle, cardOrigin(x.entry, it), it.genre);
   return true;
  }
  case 'appleGenreOpen': {
   const it = x && x.item;
   if (it && it.kind === 'card' && it.ref && it.ref.kind === 'genre' && viewOn('charts')) openList('charts', it.ref, it.title, BROWSE_LINES.mostPlayed);
   return true;
  }
  case 'applePlay': {
   if (!x || !x.item) return true;
   const it = x.item;
   if (it.kind === 'song') {
    if (it.availability === 'playable') A.playSong(it.sid);
   } else if (it.kind === 'card' && (it.ref.kind === 'album' || it.ref.kind === 'playlist')) {
    actCollection(it.ref, it.title, {}, cardOrigin(x.entry, it));
   }
   return true;
  }
  case 'appleMore': {
   if (!x || (!x.item && !x.collection)) return true;
   if (el.getAttribute('aria-expanded') === 'true') { closeMenu(true); return true; }
   itemMenu(el, x); return true;
  }
  case 'applePlayRow': {
   if (!x || !x.item || x.item.availability !== 'playable' || !x.entry) return true;
   const at = rowStartOf(x.entry, x.item, arrangedItems(x.entry));
   if (at >= 0) playLoadedNow(x.entry, x.title, {at, view: true});
   return true;
  }
  case 'appleSeeAll': if (x && x.see) openList(x.see.view, x.see.ref, x.see.title, null, x.see.owner || null); return true;
  case 'appleListPlay': case 'appleListShuffle': if (x && x.entry) playLoaded(x.entry, x.title, {shuffle: act === 'appleListShuffle', view: true}); return true;
  case 'appleLoadMore': if (x && x.entry && request(x.entry, 'more')) renderView({keepFocus: true}); return true;
  case 'browseRetry': {
   const entries = x && x.entries ? x.entries : [];
   let any = false;
   for (const e of entries) if (retryCol(e)) any = true;
   if (any) {
    if (entries.some(e => e.state === 'loading')) { const region = entries.map(pageRegion).find(Boolean) || entries[0].key; announceLoading(region); }
    renderView({keepFocus: true});
   }
   return true;
  }
 }
 return false;
}
/* Enter or a double click on an Apple track row plays from that occurrence; an unavailable row does nothing. */
export function browseRowPlay(tr) {
 const x = regOf(tr);
 if (!x) return false;
 browseAct('applePlayRow', tr);
 return true;
}
