import {ADDONS, providerArtistState, requestProviderArtist} from '../addons.js';
import {hasOp, send} from '../host.js';
import {artPath, scLink} from '../logic/clean.js';
import {fallbackCover} from '../logic/color.js';
import {route} from '../router.js';
import {SCL, moreOf, scItems, scList} from '../scLibrary.js';
import {scSetLink, scUserLink} from '../soundcloud.js';
import {H, Lib, S} from '../state.js';
import {artHtml} from '../ui/art.js';
import {esc} from '../ui/dom.js';
import {artistLinkHtml} from '../ui/links.js';
import {icon} from '../ui/icons.js';
import {addHomeService, serviceLineHtml, serviceRows} from './homeServices.js';
import {registerBrowseTrack, trackRowsHtml} from './scCollection.js';
import {overflowBtn, setTint, shelfCols} from './shared.js';
import {renderView} from './index.js';

/* ---------- SoundCloud on Home ----------
   Shelves from an add-on that lists `home`, inside the shared service section. Nothing is asked for before Home is drawn
   while the listener has SoundCloud shown there, and the requests go out one after another. The answers stay in memory:
   they go when the choice is turned off, the account changes or the add-on stops. */

/* The host gives up after 15 s and says so; this only covers an answer that never comes. */
const TIMEOUT_MS = 17000;
/* The host ends an account check after two 15 s waits at most (the account, then the kept sign-in). This covers one that
   never ends. */
const CHECK_TIMEOUT_MS = 35000;
const MAX_SONGS = 30;
const MAX_ROWS = 3;
const MAX_CARDS = 20;
const ACCOUNT_SHELVES = ['recent', 'feed', 'forYou'];
const TITLES = {recent: 'Recently played', feed: 'New from artists you follow', forYou: 'Made for you', likes: 'Your liked songs', trending: 'Trending'};
/* After one of these, asking on would only be refused again. */
const STOPS = new Set(['rateLimited', 'offline', 'off']);
/* Answers that asking again would not change: nobody signed in, nothing there, or not offered. */
const SETTLED = new Set(['signedOut', 'notFound', 'unsupported']);

export const SCH = {key: null, shelves: new Map(), busy: null, stopped: false, played: null, artist: null, artTimer: 0, check: null};

const homeAddon = () => hasOp('providerHome') && typeof H.settings?.soundcloudHome === 'boolean'
 ? ADDONS.list.find(a => a.state === 'on' && a.source === 'soundcloud' && a.capabilities.includes('home')) || null : null;
export const scHomeChoice = () => H.settings?.soundcloudHome === true;
export function setScHome(on) { return send('setSetting', {key: 'soundcloudHome', value: on === true}); }
export function hideScHomeOffer() { return send('setSetting', {key: 'soundcloudHomeHidden', value: true}); }

function clear() {
 if (SCH.busy) clearTimeout(SCH.busy.timer);
 if (SCH.artTimer) clearTimeout(SCH.artTimer);
 SCH.shelves.clear();
 Object.assign(SCH, {busy: null, stopped: false, artist: null, artTimer: 0});
}
const checking = addon => addon?.account?.state === 'checking';
/* True while Home still waits for the add-on to say whether anyone is signed in. */
function waitForCheck() {
 if (!SCH.check) {
  const check = SCH.check = {over: false, timer: 0};
  check.timer = setTimeout(() => { check.over = true; redraw(); }, CHECK_TIMEOUT_MS);
  check.timer.unref?.();
 }
 return !SCH.check.over;
}
/* True when Home was waiting for a check. */
function endCheckWait() {
 if (!SCH.check) return false;
 clearTimeout(SCH.check.timer);
 SCH.check = null;
 return true;
}

/* After every `addons` and `settings` message: another account, no add-on or the choice turned off drops every answer.
   True when Home has to be drawn again. */
export function syncScHome() {
 const addon = homeAddon();
 const key = addon && scHomeChoice() ? addon.id + '\u0000' + (SCL.key || '') : null;
 // A check that ends signed out leaves the key as it was, and the loading line drawn for it still has to go.
 const waited = (!key || !checking(addon)) && endCheckWait();
 if (key === SCH.key) return waited;
 clear();
 SCH.key = key;
 return true;
}
export function resetScHome() { clear(); endCheckWait(); SCH.key = null; SCH.played = null; }
export function scHomeSettingChanged() { syncScHome(); redraw(); }

const redraw = () => { if (route.name === 'home' || route.name === 'scShelf') renderView({keepFocus: true}); };

/* The artist of a SoundCloud song is the first part of its link. */
const artistOf = link => link ? scUserLink(link.slice(0, link.lastIndexOf('/'))) : null;
/* The last SoundCloud artist played since Banana started. */
function notePlayed() {
 const s = S.cur?.song ? Lib.songs.get(S.cur.song) : null;
 const ref = artistOf(scLink(s?.identity?.soundCloud));
 if (ref) SCH.played = ref;
}

/* ---------- Requests, one at a time ---------- */

const shelf = name => SCH.shelves.get(name);
function ask(name) {
 const request = send('providerHome', {source: 'soundcloud', shelf: name});
 const entry = {state: 'loading', tracks: [], rows: [], art: [], answered: null, problem: null};
 SCH.shelves.set(name, entry);
 if (request === null || request === undefined) { entry.state = 'failed'; entry.problem = 'off'; SCH.stopped = true; return; }
 const busy = SCH.busy = {name, request, timer: 0};
 busy.timer = setTimeout(() => { if (SCH.busy === busy) { SCH.busy = null; entry.state = 'failed'; entry.problem = 'timedOut'; redraw(); } }, TIMEOUT_MS);
 busy.timer.unref?.();
}

/* What "More from" reads: an artist played in this run, or else the first of the liked songs. */
function moreFrom() {
 notePlayed();
 if (!SCH.artist) SCH.artist = SCH.played || (SCL.key ? artistOf(scItems('likes')[0]?.link) : null);
 return SCH.artist;
}

/* The next thing to read, in the order the shelves matter. False while something is out. */
function pump() {
 if (!SCH.key || SCH.stopped || SCH.busy) return false;
 const signedIn = !!SCL.key;
 const steps = signedIn ? [...ACCOUNT_SHELVES, 'likes', 'following', 'trending', 'picks', 'more'] : ['trending', 'picks', 'more'];
 for (const step of steps) {
  if (step === 'likes' || step === 'following') {
   const list = scList(step);
   if (list.state === 'loading') return false;
   if (list.state === 'idle') { moreOf(step); return true; }
   if (list.state === 'failed' && STOPS.has(list.problem)) { SCH.stopped = true; return false; }
  } else if (step === 'more') {
   const ref = moreFrom();
   if (!ref) continue;
   const entry = providerArtistState('soundcloud', ref);
   if (entry?.state === 'loading') return false;
   // An add-on that lists no artist pages is asked for none.
   if (!entry) { if (!requestProviderArtist('soundcloud', ref, false, true)) continue; return true; }
  } else if (!shelf(step)) {
   // An account shelf that found nobody signed in means the other account shelves would find the same.
   if (ACCOUNT_SHELVES.includes(step) && ACCOUNT_SHELVES.some(n => shelf(n)?.problem === 'signedOut')) continue;
   ask(step);
   return true;
  }
 }
 return false;
}
let pumping = false;
function pumpSoon() {
 if (pumping) return;
 pumping = true;
 queueMicrotask(() => { pumping = false; if (route.name === 'home' && pump()) redraw(); });
}

/* A `providerHome` answer. */
export function onScHome(payload) {
 const busy = SCH.busy;
 if (!payload || typeof payload !== 'object' || !busy || payload.source !== 'soundcloud' || payload.query_id !== busy.request || payload.shelf !== busy.name) return;
 clearTimeout(busy.timer);
 SCH.busy = null;
 const entry = shelf(busy.name);
 if (payload.failed !== false) {
  entry.state = 'failed';
  entry.problem = typeof payload.problem === 'string' ? payload.problem : null;
  if (STOPS.has(entry.problem)) SCH.stopped = true;
 } else {
  entry.state = 'done';
  entry.answered = payload.query_id;
  entry.tracks = Array.isArray(payload.tracks) ? payload.tracks.slice(0, MAX_SONGS) : [];
  entry.rows = Array.isArray(payload.rows) ? payload.rows.slice(0, MAX_ROWS) : [];
 }
 redraw();
}

/* Pictures of a shelf: `index` 1 is its first song, or its first playlist counting row after row. True when it was one. */
export function onScHomeArt(payload) {
 const entry = payload?.source === 'soundcloud' && [...SCH.shelves.values()].find(e => e.answered === payload.query_id);
 if (!entry) return false;
 for (const cover of payload.covers.slice(0, MAX_ROWS * MAX_CARDS)) {
  const path = artPath(cover?.art_url), index = cover?.index;
  if (path && Number.isInteger(index) && index >= 1) entry.art[index] = path;
 }
 scHomeMoved();
 return true;
}

/* Something the section shows has arrived (its own pictures, the account's lists, the artist): drawn once for those that
   come together. */
export function scHomeMoved() {
 if (!SCH.key || SCH.artTimer) return;
 SCH.artTimer = setTimeout(() => { SCH.artTimer = 0; redraw(); }, 120);
 SCH.artTimer.unref?.();
}

/* Something failed that asking again could fix, and nothing is out: a shelf that timed out or failed, a list of the account,
   or the artist of More from. Without this, such a shelf stayed away for the rest of the run with no Try again. */
function retryable() {
 if (SCH.busy) return false;
 if ([...SCH.shelves.values()].some(e => e.state === 'failed' && !SETTLED.has(e.problem))) return true;
 if (SCL.key && ['likes', 'following'].some(name => scList(name).state === 'failed')) return true;
 return !!SCH.artist && providerArtistState('soundcloud', SCH.artist)?.state === 'failed';
}

export function retryScHome() {
 for (const [name, entry] of SCH.shelves) if (entry.state === 'failed') SCH.shelves.delete(name);
 // The artist of More from is asked for again too.
 if (SCH.artist && providerArtistState('soundcloud', SCH.artist)?.state === 'failed') requestProviderArtist('soundcloud', SCH.artist, true);
 // A list of the account that failed is read again too; what it already holds stays.
 for (const name of ['likes', 'following']) {
  const list = scList(name);
  if (list.state !== 'failed') continue;
  if (list.pages.length) list.state = 'ready'; else SCL.lists.delete(name);
 }
 SCH.stopped = false;
 redraw();
}

/* ---------- Shelves ---------- */

const rowsOf = (tracks, art, at) => tracks.map((track, i) => ({s: registerBrowseTrack(track, art[1 + i]), at: at + (1 + i)})).filter(row => row.s);

/* The songs of a shelf that holds songs, each with its place for a picture. */
function songsOfShelf(key) {
 if (key === 'likes') {
  if (!SCL.key) return [];
  return scItems('likes').map(({item, art, at}) => ({s: registerBrowseTrack(item, art), at})).filter(row => row.s);
 }
 if (key === 'more') {
  const entry = SCH.artist && providerArtistState('soundcloud', SCH.artist);
  return entry?.state === 'done' ? rowsOf(entry.tracks, entry.art || [], 'm') : [];
 }
 const entry = shelf(key);
 return entry?.state === 'done' ? rowsOf(entry.tracks, entry.art, 'h' + entry.answered + '.') : [];
}
function titleOf(key) {
 if (key !== 'more') return TITLES[key] || '';
 const name = SCH.artist && providerArtistState('soundcloud', SCH.artist)?.artist?.name;
 return name ? 'More from ' + name : '';
}

function songCardHtml({s, at}, key) {
 const fk = 'sch:' + key + ':' + esc(s.sc.link);
 return '<div class="card" data-song="' + esc(s.id) + '"><button class="open" data-scart="' + at + '" data-act="scHomePlay" data-row="' + key + '" data-link="' + esc(s.sc.link) + '" data-fk="' + fk + '" aria-label="Play ' + esc(s.title) + '">' + artHtml({cover: fallbackCover(s.title || s.id), art: s.art}) + '<span class="hoverplay" aria-hidden="true">' + icon('play') + '</span></button>' + overflowBtn(s.title, 'cardmore') + '<span class="t">' + esc(s.title) + '</span><span class="s">' + artistLinkHtml(s) + '</span></div>';
}
function setCardHtml({title, sub, ref, art, id}, key) {
 const open = ' data-act="go" data-route="scCollection" data-id="' + esc(ref) + '"';
 return '<div class="card"><button class="open"' + open + ' data-fk="sch:' + key + ':' + esc(ref) + '" aria-label="Open ' + esc(title) + '">' + artHtml({cover: fallbackCover(id || ref), art}) + '</button><button class="t"' + open + ' tabindex="-1">' + esc(title) + '</button><span class="s">' + esc(sub) + '</span></div>';
}
function artistCardHtml({name, ref, art, id}) {
 return '<div class="circ"><button class="open" data-act="go" data-route="scArtist" data-id="' + esc(ref) + '" data-fk="sch:following:' + esc(ref) + '" aria-label="Open ' + esc(name) + '">' + artHtml({cover: ['avatar', ...fallbackCover(id || ref).slice(1)], art}) + '</button><span class="t ellipsis">' + esc(name) + '</span></div>';
}

/* One row of cards with the arrows the other shelves have, and See all where the shelf has a page of its own. */
function shelfSection(key, title, cards, see = false) {
 if (!cards.length) return '';
 const id = 'sch-' + key, label = esc(title);
 let end = see && cards.length > shelfCols ? '<button class="linkbtn" data-act="go" data-route="scShelf" data-id="' + key + '" data-fk="see:sc:' + key + '" aria-label="See all ' + label + '">See all</button>' : '';
 if (cards.length > shelfCols) end += '<span class="shelfnav" role="group" aria-label="Scroll ' + label + '"><button class="iconbtn" data-act="shelfScroll" data-dir="-1" data-fk="sh:sc-' + key + ':p" aria-disabled="true" aria-label="Scroll ' + label + ' back">' + icon('left', 2) + '</button><button class="iconbtn" data-act="shelfScroll" data-dir="1" data-fk="sh:sc-' + key + ':n" aria-label="Scroll ' + label + ' forward">' + icon('right', 2) + '</button></span>';
 return '<section class="sec" aria-labelledby="' + id + '"><div class="sechead"><h3 id="' + id + '">' + label + '</h3>' + (end ? '<span class="shelfend">' + end + '</span>' : '') + '</div><div class="shelf hs" data-cols="' + shelfCols + '" data-sk="sc-' + key + '">' + cards.join('') + '</div></section>';
}
/* What the open page shows of a row: Home its first songs, the page behind See all every one. */
const shownSongs = key => route.name === 'scShelf' ? songsOfShelf(key) : songsOfShelf(key).slice(0, MAX_SONGS);
export const homeRow = key => ({title: titleOf(key), tracks: shownSongs(key).map(({s}) => ({identity: s.identity, title: s.title, artist: s.artistName}))});
const songShelf = key => shelfSection(key, titleOf(key), shownSongs(key).map(row => songCardHtml(row, key)), true);

const setSub = c => String(c.artist || '');
function ownPlaylistsShelf() {
 if (!SCL.key) return '';
 const cards = scItems('playlists').slice(0, MAX_SONGS).map(({item, link, art}) => setCardHtml({title: String(item.title || ''), sub: setSub(item), ref: link, art, id: item.id}, 'playlists'));
 return shelfSection('playlists', 'Your playlists', cards);
}
function followingShelf() {
 if (!SCL.key) return '';
 const cards = scItems('following').slice(0, MAX_SONGS).map(({item, link, art}) => artistCardHtml({name: String(item.name || ''), ref: link, art, id: item.id}));
 return shelfSection('following', 'Artists you follow', cards);
}
/* SoundCloud's own rows of playlists, under its titles. */
function pickShelves() {
 const entry = shelf('picks');
 if (entry?.state !== 'done') return [];
 let place = 0;
 return entry.rows.map((row, n) => {
  const cards = (Array.isArray(row?.collections) ? row.collections.slice(0, MAX_CARDS) : []).map(c => {
   place++;
   const ref = scSetLink(c?.permalink), title = String(c?.title || '');
   return ref && title ? setCardHtml({title, sub: setSub(c), ref, art: entry.art[place], id: c.id}, 'picks' + n) : '';
  }).filter(Boolean);
  const title = String(row?.title || '');
  return {key: 'picks' + n, title, html: shelfSection('picks' + n, title, cards)};
 });
}

function offerHtml() {
 return '<div class="amsg"><button class="btn ghost" data-act="scHomeShow" data-fk="sch:show">Show SoundCloud on Home</button><button class="iconbtn" data-act="scHomeHide" data-fk="sch:hide" aria-label="Don\'t offer SoundCloud on Home">' + icon('x') + '</button></div>';
}

export function scHomeDraw() {
 const addon = homeAddon();
 if (!addon) return null;
 if (!scHomeChoice()) return H.settings.soundcloudHomeHidden ? null : {body: offerHtml()};
 const loading = '<p class="scmsg" role="status">Loading from SoundCloud...</p>';
 // Whether anyone is signed in decides what is asked for, so that is waited for. Shelves already here stay through a later
 // check, and a check that never ends gives way to the public shelves.
 if (checking(addon) && !SCH.shelves.size && waitForCheck()) return {body: loading, busy: true};
 syncScHome();
 moreFrom();
 const songs = key => ({key, title: titleOf(key), html: songShelf(key)}), more = songs('more');
 const drawn = serviceRows('soundcloud', [songs('recent'), songs('feed'), songs('forYou'), songs('likes'), ...(SCL.key ? [more] : []),
  {key: 'playlists', title: 'Your playlists', html: ownPlaylistsShelf()}, {key: 'following', title: 'Artists you follow', html: followingShelf()},
  songs('trending'), ...pickShelves(), ...(SCL.key ? [] : [more])]);
 const body = drawn.body;
 pumpSoon();
 const waiting = !!SCH.busy || (!SCH.stopped && !SCH.shelves.size);
 const again = text => serviceLineHtml(text, 'scHomeRetry', 'Try again', 'sch:retry');
 if (body) return {...drawn, body: body + (SCH.stopped || retryable() ? again('Could not load the rest of SoundCloud.') : ''), busy: waiting};
 if (waiting) return {body: loading, busy: true};
 return [...SCH.shelves.values()].some(e => e.state === 'failed') || retryable() ? {body: again('Could not load SoundCloud.')} : null;
}
addHomeService('soundcloud', scHomeDraw);

/* The page behind See all: the shelf's songs as a list. */
export function viewScShelf(key) {
 setTint(null);
 const rows = songsOfShelf(key);
 const title = titleOf(key) || 'SoundCloud';
 return '<div class="pagehead"><div><h1>' + esc(title) + '</h1></div></div>' +
  (rows.length ? trackRowsHtml(rows, null, 1, {homeRow: key}) : '<div class="empty"><p role="status">Open Home to load this list again.</p></div>');
}
