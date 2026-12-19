import {dropAppleArtists, forgetArtistLinks} from './appleArtist.js';
import {onAppleDisconnected, syncAppleSidebar} from './appleBrowse.js';
import {live, send} from './host.js';
import {artUrl, cleanSearchArt, cleanStatus, cleanTracks, clipQuery, u32, WIRE} from './logic/appleWire.js';
import {APPLE_LOCK_NOTE, ERROR_TOASTS, LOCAL_ONLY_KEYS, SEARCH_LINES, describeStatus} from './logic/appleText.js';
import {cleanIdentity, str} from './logic/clean.js';
import {parseSearchQuery} from './logic/searchDiscovery.js';
import {route} from './router.js';
import {onPlayerChange} from './player/nowplaying.js';
import {Lib, curSong, inPlayer, isLocal, song, songFromMeta} from './state.js';
import {artArrived, artBroken} from './ui/art.js';
import {$, esc} from './ui/dom.js';
import {toast} from './ui/toast.js';
import {renderView} from './views/index.js';
import {trackTable} from './views/shared.js';
import {refreshSettings} from './views/settings.js';
import {looksLikeSoundCloud} from './soundcloud.js';

/* ---------- Apple Music in the page ----------
   Everything Apple is driven by appleStatus from the host. The host sends it only while the Apple route is on, so a page
   that never receives one shows nothing about Apple: no Settings card, no search section, no Apple styling anywhere.
   Helper text never reaches this file: statuses are closed enums mapped to sentences in logic/appleText.js, and track
   text goes through esc() when it is drawn. */

export const SEARCH_TIMEOUT_MS = 15000;
export const WAIT_MS = 8000;
/* Covers arrive one by one; the search page is drawn again once for a burst of them. */
export const ART_REPAINT_MS = 150;

/* status: the last appleStatus, or null while the page has never received one.
   sent: the sign-in click token last sent, so a token is used at most once and an older one never again.
   waiting: a Retry or Sign out is on its way; its button stays off until the next status, an error or WAIT_MS. */
export const AP = {
 status: null, sent: null, waiting: null, waitTimer: 0, artTimer: 0,
 cache: new Map(), pending: new Map()
};
export const appleOn = () => AP.status !== null;
export const appleConnected = () => AP.status !== null && AP.status.state === 'connected';
export const isApple = id => !!(song(id) && song(id).apple);
export const appleCurrent = () => { const s = curSong(); return !!(s && s.apple); };
export const signInReady = () => !!AP.status && AP.status.state === 'signedOut' && u32(AP.status.click) && AP.sent !== AP.status.click;

/* Local-only settings (equalizer, crossfade, output format and the like) are locked while an Apple song is current. */
export const appleLocks = k => appleCurrent() && LOCAL_ONLY_KEYS.includes(k) ? APPLE_LOCK_NOTE : null;

const repaintCard = () => { if ($('#settings').open) refreshSettings(); };
const repaintSearch = () => { if (route.name === 'search') renderView({keepFocus: true}); };
function clearWait() { clearTimeout(AP.waitTimer); AP.waitTimer = 0; AP.waiting = null; }
function startWait(kind) {
 clearWait();
 AP.waiting = kind;
 AP.waitTimer = setTimeout(() => { AP.waitTimer = 0; AP.waiting = null; repaintCard(); }, WAIT_MS);
}

/* ---------- Status, Settings card and actions ---------- */
export function onAppleStatus(p) {
 const st = cleanStatus(p);
 if (!st) return;
 const was = AP.status && AP.status.state;
 AP.status = st;
 clearWait();
 if (st.state !== 'connected') { dropSearches(); dropAppleArtists(); onAppleDisconnected(); }
 else syncAppleSidebar();
 if (st.state === 'signedOut') forgetArtistLinks();
 repaintCard();
 // Home changes with the connection: its Apple section appears or goes, and a signed out Home offers the way to connect.
 if (route.name === 'home' && was !== st.state) renderView({keepFocus: true});
 // Library and Liked songs keep the local view and show the Apple source's connect or unavailable state instead.
 if ((route.name === 'library' || route.name === 'liked') && was !== st.state) renderView({keepFocus: true});
 // A search page or an artist page already open asks for its content when the account connects (renderView does it), so it
 // does not stay empty.
 repaintSearch();
 if (route.name === 'appleArtist') renderView({keepFocus: true});
}

export function appleCardHtml() {
 if (!appleOn()) return '';
 const st = AP.status, sent = st.state === 'signedOut' && u32(st.click) && AP.sent === st.click;
 const d = describeStatus(st, {signIn: signInReady(), sent, busy: AP.waiting !== null});
 const buttons = d.actions.map(a => '<button class="btn ' + (a.primary ? 'primary' : 'ghost') + '" data-act="' + a.act + '"' + (a.disabled ? ' disabled' : '') + '>' + esc(a.label) + '</button>').join('');
 return '<section class="sgroup" aria-label="Apple Music"><h3>Apple Music</h3><div class="scard"><div class="srow"><div class="l" role="status"><div class="lt">' + esc(d.line) + '</div>' + (d.note ? '<div class="ld">' + esc(d.note) + '</div>' : '') + '</div>' + buttons + '</div></div></section>';
}

/* Sign in goes out only from a real click (isTrusted), once per token, and only the latest token the host gave. */
export function appleSignIn(trusted) {
 if (trusted !== true || !signInReady()) return false;
 const click = AP.status.click;
 AP.sent = click;
 send(WIRE.in.signIn, {[WIRE.field.click]: click});
 repaintCard();
 return true;
}
export function appleSignOut() {
 if (!appleConnected() || AP.waiting !== null) return false;
 send(WIRE.in.signOut);
 startWait('signOut'); repaintCard();
 return true;
}
export function appleRetry() {
 if (!AP.status || !['cdmUnavailable', 'unavailable'].includes(AP.status.state) || AP.waiting !== null) return false;
 send(WIRE.in.retry);
 startWait('retry'); repaintCard();
 return true;
}

/* ---------- Search ----------
   Every Apple search belongs to the query it was asked for. AP.cache holds the last few by query text: its entry has the state,
   the songs or the failure, and the section of the search page shows the entry of the query on screen, never another one.
   AP.pending maps the message id of each search still waiting to its entry. An id is in there only until its search settles
   (results, a failure or the timeout), so a later answer for it has no entry to change. Answers and failures name the search
   by that id, so one search can never settle another. */
export const CACHE_LIMIT = 8;
function retire(entry) {
 if (!entry) return;
 clearTimeout(entry.timer); entry.timer = 0;
 if (entry.id !== null && AP.pending.get(entry.id) === entry) AP.pending.delete(entry.id);
}
function dropSearches() {
 for (const entry of AP.cache.values()) retire(entry);
 AP.cache.clear(); AP.pending.clear();
 clearTimeout(AP.artTimer); AP.artTimer = 0;
}
function settle(entry, state, error = null) {
 retire(entry);
 entry.state = state; entry.error = error;
 repaintSearch();
}
function remember(entry) {
 AP.cache.delete(entry.key);
 AP.cache.set(entry.key, entry);
 while (AP.cache.size > CACHE_LIMIT) {
  const [oldest] = AP.cache.keys();
  retire(AP.cache.get(oldest)); AP.cache.delete(oldest);
 }
}
/* The card and Apple search show only the free-text part of a field-tag query; `lyrics:` stays unavailable. */
const searchTerm = term => {
 const p = parseSearchQuery(String(term ?? ''));
 return p.lyrics ? '' : p.freeText;
};
export const searchOf = q => AP.cache.get(clipQuery(searchTerm(q))) || null;

/* Sends one search for `term` and starts its entry. Asking again for the same text starts it over; other queries are left as
   they are. The caller draws the page, so this does not. It never waits for ever: the entry ends with a message after
   SEARCH_TIMEOUT_MS. */
export function appleSearch(term) {
 if (!live || !appleConnected()) return;
 const q = clipQuery(searchTerm(term));
 if (!q) return;
 retire(AP.cache.get(q));
 const entry = {key: q, id: null, state: 'failed', ids: [], error: 'unavailable', timer: 0};
 remember(entry);
 const id = send(WIRE.in.search, {[WIRE.field.query]: q});
 if (!Number.isSafeInteger(id)) return;
 entry.id = id; entry.state = 'searching'; entry.error = null;
 AP.pending.set(id, entry);
 entry.timer = setTimeout(() => { if (AP.pending.get(id) === entry) settle(entry, 'failed', 'timeout'); }, SEARCH_TIMEOUT_MS);
}

/* Called when the search page is drawn. A query with no entry (never asked while the account was connected, or pushed out of
   the cache) is asked now, and so is a failed one when the page got here by navigating, so Back never shows a stale failure or
   rows of another query. A page redrawn for any other reason leaves entries as they are. */
export function ensureAppleSearch(q, navigated) {
 if (!live || !appleConnected()) return;
 const text = searchTerm(q);
 if (!text || looksLikeSoundCloud(text)) return;
 const entry = searchOf(text);
 if (!entry || (navigated && entry.state === 'failed')) appleSearch(text);
}

/* A catalog track from the host becomes a transient page song marked as Apple. The mark keeps it out of every local
   playlist and library write; a catalog track can still have a Banana-owned like on this PC in Liked songs. Queueing it
   sends the same track metadata back, which the host checks. */
export function appleTrackId(meta) {
 const id = songFromMeta(meta), s = Lib.songs.get(id);
 if (s && s.transient) s.apple = true;
 return id;
}
/* The entry a message names, or null: only a search still waiting has one. */
const pendingFor = p => {
 if (!p || typeof p !== 'object' || !appleConnected()) return null;
 const id = p[WIRE.field.queryId];
 return Number.isSafeInteger(id) && AP.pending.has(id) ? AP.pending.get(id) : null;
};
export function onAppleResults(p) {
 const entry = pendingFor(p);
 if (!entry) return;
 entry.ids = cleanTracks(p[WIRE.field.tracks]).map(appleTrackId);
 settle(entry, 'done');
}
/* The cover of one result, sent after the results. It belongs to the search that has this id in the cache and to a track that
   search returned: anything else is dropped, so a late cover for a replaced or pushed out search never lands on other rows.
   The song keeps it as `thumb`, apart from `queueArt`, the art of its queue entry. What rows draw, `art`, is the queue art when
   the song has one, else the newest thumbnail: a repeat search can bring a new path for the same song (the host issues a
   new one when it had to download an evicted cover again), and the old path must not stay on screen. A result with no cover
   keeps the page's own placeholder. */
/* The song keeps a new thumbnail apart from its queue art; true when the thumbnail changed. A cover that arrives late for a
   song the player already drew (the current song or one in Up next) is drawn there too at once, not only on the page that
   asked: the player bar, Now playing and the sidebar cover would otherwise keep the placeholder until the next song change.
   Search, artist and browse covers all come through here. */
export function setThumb(s, art) {
 // A path the host sends again is held again, even when it once failed to load: that counts as a change, so the row that
 // drew the placeholder draws the picture again.
 const revived = !!art && artBroken(art);
 if (art) artArrived(art);
 if (s.thumb === art) { if (revived) refreshPlayerFor(s); return revived; }
 s.thumb = art;
 s.art = s.queueArt || s.thumb;
 refreshPlayerFor(s);
 return true;
}
/* The player's redraw keys carry each cover's drawable state (artKey), so a revived path redraws the bar and Now playing
   like a new one. Only a repaint: a pending Previous or Next hint stays for its playback change. */
function refreshPlayerFor(s) {
 if (inPlayer(s.id)) onPlayerChange({repaintOnly: true});
}
export function onAppleSearchArt(p) {
 const a = cleanSearchArt(p);
 if (!a || !appleConnected()) return;
 let entry = null;
 for (const e of AP.cache.values()) if (e.id === a.queryId) { entry = e; break; }
 if (!entry || entry.state !== 'done') return;
 const s = entry.ids.map(id => Lib.songs.get(id)).find(x => x && x.apple && x.identity && x.identity.catalog === a.id);
 if (!s || !setThumb(s, a.art)) return;
 if (!AP.artTimer) AP.artTimer = setTimeout(() => { AP.artTimer = 0; repaintSearch(); }, ART_REPAINT_MS);
}
/* The host says one search failed. Only that search changes; a code it does not know still ends it, as unavailable. */
export function onAppleSearchFailed(p) {
 const entry = pendingFor(p);
 if (!entry) return;
 settle(entry, 'failed', p[WIRE.field.code] === 'appleBusy' ? 'busy' : 'unavailable');
}

/* Search section of the search page for the query on screen: nothing while Apple is off, one line while it is not connected,
   else what that query's own search has. A query nobody asked yet shows nothing. */
export function appleSearchHtml(q) {
 if (!appleOn()) return '';
 if (!appleConnected()) return '<section class="sec" aria-label="Apple Music"><p class="scmsg">' + esc(SEARCH_LINES.notConnected) + ' <button class="textlink" data-act="appleSettings">' + esc(SEARCH_LINES.openSettings) + '</button></p></section>';
 const s = searchOf(q);
 let body = '';
 if (s && s.state === 'searching') body = '<p class="scmsg" role="status">' + esc(SEARCH_LINES.searching) + '</p>';
 else if (s && s.state === 'failed') body = '<p class="scmsg warn" role="status">' + esc(SEARCH_LINES[s.error] || SEARCH_LINES.unavailable) + '</p>';
 else if (s && s.state === 'done') body = s.ids.length ? trackTable(s.ids, {key: 'apple', ids: s.ids, src: null}, {label: 'Apple Music songs'}) : '<p class="scmsg">' + esc(SEARCH_LINES.empty) + '</p>';
 if (!body) return '';
 return '<section class="sec" aria-label="Apple Music"><div class="sechead"><h2>Apple Music</h2></div>' + body + '</section>';
}

/* A transport refusal from the host that names Apple: the page says so calmly. It is never taken for the answer to a search
   (a search failure names its search, see onAppleSearchFailed) and the shared codes, bounds and notAllowed, are not looked at:
   they stay on the page's normal error path. True when handled, so no generic toast shows. */
export function onAppleError(code) {
 if (!appleOn() || (code !== 'appleUnavailable' && code !== 'appleBusy')) return false;
 clearWait();
 toast(ERROR_TOASTS[code]);
 repaintCard();
 return true;
}

/* ---------- Queue and Now playing ---------- */
/* A queue entry whose track has a catalog identity, while Apple is on and the library is the host's own, is an Apple song.
   The current entry may carry artUrl (OPEN 1): only a local art path is kept. */
export function appleEntrySong(v) {
 const tr = v && v.entry && v.entry.track;
 if (!tr || !appleOn() || !isLocal()) return null;
 const identity = cleanIdentity(tr.identity);
 if (!identity || identity.catalog === undefined) return null;
 const ms = +(tr.durationMs ?? tr.duration_ms);
 const id = appleTrackId({identity, title: str(tr.title), artist: str(tr.artist), album: str(tr.album) || null, durationMs: Number.isFinite(ms) && ms > 0 ? Math.min(Math.round(ms), 86400000) : null, libraryId: null});
 const s = Lib.songs.get(id);
 if (s && s.apple) {
  const art = artUrl(v[WIRE.field.artUrl]);
  // Inside a snapshot, one song can have several entries (it plays and is queued again): the entry that brought art
  // decides, whatever the order. Outside a snapshot the art applies at once.
  if (QA.open) QA.arts.set(id, QA.arts.get(id) || art); else applyQueueArt(s, id, art);
 }
 return id;
}

/* Queue art belongs to the queue entry that brought it. A snapshot is read between beginQueueArt and endQueueArt, and the
   songs' covers are settled once at its end: a song that held queue art and has no entry in it any more goes back to its
   newest search thumbnail, so a path the host may drop later is not kept on screen. */
const QA = {open: false, arts: new Map(), held: new Set(), changed: false};
function applyQueueArt(s, id, art) {
 const before = s.art;
 s.queueArt = art; s.art = art || s.thumb;
 if (art) QA.held.add(id); else QA.held.delete(id);
 if (s.art !== before) QA.changed = true;
}
export function beginQueueArt() { QA.open = true; QA.arts.clear(); QA.changed = false; }
/* True when the snapshot changed what any Apple song finally draws as its cover: the page then draws the search rows again,
   since a snapshot refreshes the player and not the search page. A song that ends where it began changes nothing. */
export function endQueueArt() {
 QA.open = false;
 const gone = [...QA.held].filter(id => !QA.arts.has(id));
 for (const [id, art] of QA.arts) { const s = Lib.songs.get(id); if (s) applyQueueArt(s, id, art); }
 for (const id of gone) { const s = Lib.songs.get(id); if (s) applyQueueArt(s, id, undefined); else QA.held.delete(id); }
 QA.arts.clear();
 return QA.changed;
}
export const refreshSearchArt = () => { repaintSearch(); if (route.name === 'appleArtist') renderView({keepFocus: true}); };
