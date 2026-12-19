import {AP} from '../apple.js';
import {bigArtHtml} from '../appleHiRes.js';
import {HOME_FEEDS, announceLoading, cardArt, colOf, ensureCol, homeOn, itemKey, reg, viewOn} from '../appleBrowse.js';
import {detailCover, detailMeta} from '../logic/appleLibrary.js';
import {BROWSE_LINES as W, LIBRARY_LINES as L, browseError, browseWhy} from '../logic/appleText.js';
import {genreFromSubtitle, refKey} from '../logic/appleWire.js';
import {appleItemFields, appleItemText} from '../logic/listTools.js';
import {fallbackCover} from '../logic/color.js';
import {fmt, plural} from '../logic/util.js';
import {S, song} from '../state.js';
import {artHtml, coverTint, songCover} from '../ui/art.js';
import {esc} from '../ui/dom.js';
import {APPLE_FRUIT, MARK_SMALL, icon} from '../ui/icons.js';
import {appleCredits, artistLinkHtml} from '../ui/links.js';
import {arrangeListFor, listEmptyHtml, listHeadHtml, listToolbarHtml} from './listControls.js';
import {heartBtn, likeableSong, setTint, shelfCols} from './shared.js';

/* ---------- Apple Music on Home, Library and the list pages ----------
   Drawn from the entries in appleBrowse.js only. Every text from the host goes through esc(). Artwork is Banana's own
   deterministic cover until the host sends the item's cover as a local art path (appleBrowseArt); no remote image ever
   loads. Controls carry data-ai (the registry token the click resolves) and
   data-fk (a key that stays the same across redraws, so focus survives a redraw, a resize and an answer arriving). On a list
   page item i is keyed "i<i>": a track row and a song card that can't play carry it as is, other cards add ":o", ":p" or ":m"
   for their open, Play and More controls. */

/* A card's placeholder is seeded by its title and subtitle, the same seed as its detail header (detailCover), so both draw
   the same one until the card's own cover arrives. */
export const coverOf = it => it.kind === 'song' ? songCover(it.sid) : {cover: fallbackCover((it.title || '') + '\u0000' + (it.subtitle || '')), art: it.art};
/* The detail header's cover: the card's local cover once the host sent one, else the card's placeholder. Its tint comes from
   the real picture once sampled, and from the placeholder before that. */
const headCover = r => ({...detailCover(r), art: r.ref ? cardArt(r.ref) : undefined});
const headTint = r => coverTint(headCover(r)) || coverTint(detailCover(r));
const subOf = it => {
 if (it.kind === 'song') return it.track.artist;
 const raw = it.subtitle || (it.trackCount ? plural(it.trackCount, 'song', 'songs') : '');
 // A supplied `Apple Music: rock` curator line is shown as its genre label, never as a raw byline.
 return it.genre && genreFromSubtitle(it.subtitle) ? it.genre : raw;
};
let noteN = 0;

/* One card. A song has one main action, Play (there is no verified album link for it); an album or playlist opens its page from
   the cover and has a separate Play button; both have a More menu with Add to queue. An upload or unavailable song keeps its
   card, with Play turned off and the reason next to it. */
const artOf = it => artHtml(coverOf(it));
/* An Apple browse song gets the shared heart when it can be liked in Banana: Apple catalog songs, never uploads. */
const songHeart = (it, extra = '') => it && it.kind === 'song' && it.sid && likeableSong(song(it.sid)) ? heartBtn(it.sid, extra) : '';
export function appleCard(it, entry, fk) {
 if (it.kind === 'card' && (it.ref.kind === 'artist' || it.ref.kind === 'genre')) return '';
 const t = esc(it.kind === 'song' ? it.track.title : it.title), sub = esc(subOf(it));
 const x = reg({item: it, entry});
 const more = '<button class="cardmore" data-act="appleMore" data-ai="' + x + '" data-fk="' + fk + ':m" aria-haspopup="menu" aria-expanded="false" aria-label="More options for ' + t + '">' + icon('more') + '</button>';
 const heart = it.kind === 'song' ? songHeart(it, 'cardheart') : '';
 if (it.kind === 'song' && it.availability !== 'playable') {
  const id = 'acn' + (++noteN);
  // Play stays off and the card itself keeps the focus key (out of the tab order): Load more can still land here.
  return '<div class="card acard off" tabindex="-1" role="group" aria-label="' + t + '" data-fk="' + fk + '"><span class="open">' + artHtml(coverOf(it)) + '</span><button class="hoverplay" disabled aria-label="Play ' + t + '" aria-describedby="' + id + '">' + icon('play') + '</button>' + heart + '<span class="t">' + t + '</span><span class="s">' + sub + '</span><span class="s note" id="' + id + '">' + esc(W.cantPlayShort) + '</span></div>';
 }
 if (it.kind === 'song') {
  return '<div class="card acard"><button class="open" data-act="applePlay" data-ai="' + x + '" data-fk="' + fk + ':o" aria-label="Play ' + t + '">' + artHtml(coverOf(it)) + '<span class="hoverplay" aria-hidden="true">' + icon('play') + '</span></button>' + heart + more + '<span class="t">' + t + '</span><span class="s">' + sub + '</span></div>';
 }
 return '<div class="card acard"><button class="open" data-act="appleOpen" data-ai="' + x + '" data-fk="' + fk + ':o" aria-label="Open ' + t + '">' + artOf(it) + '</button><button class="hoverplay" data-act="applePlay" data-ai="' + x + '" data-fk="' + fk + ':p" aria-label="Play ' + t + '">' + icon('play') + '</button>' + more + '<span class="t">' + t + '</span><span class="s">' + sub + '</span></div>';
}

/* A library playlist as a row tile in the .plcards grid: the row opens its page; Play and More sit over it, shown on hover,
   focus or touch. The secondary line is the supplied curator/owner, else Apple Music; no count is made up. */
export function applePlaylistCard(it, entry, fk) {
 if (it.kind !== 'card' || it.ref.kind === 'artist') return '';
 const t = esc(it.title), sub = esc(it.genre && genreFromSubtitle(it.subtitle) ? it.genre : (it.subtitle || L.playlistSub));
 const x = reg({item: it, entry});
 return '<div class="card aplcard"><button class="plcard open" data-act="appleOpen" data-ai="' + x + '" data-fk="' + fk + ':o" aria-label="Open ' + t + '">' + artHtml(coverOf(it)) + '<span class="ellipsis"><span class="t ellipsis db">' + t + '</span><span class="s ellipsis db">' + sub + '</span></span></button>' +
  '<button class="hoverplay" data-act="applePlay" data-ai="' + x + '" data-fk="' + fk + ':p" aria-label="Play ' + t + '">' + icon('play') + '</button>' +
  '<button class="cardmore" data-act="appleMore" data-ai="' + x + '" data-fk="' + fk + ':m" aria-haspopup="menu" aria-expanded="false" aria-label="More options for ' + t + '">' + icon('more') + '</button></div>';
}

/* The Load more control, or a failed next page with its own Retry, under an Apple list. */
export function appleMoreHtml(entry, title) {
 if (entry.more === 'failed') {
  const x = reg({entries: [entry]});
  return '<div class="amore"><p role="status">' + esc(browseError(entry.moreError) === 'offline' ? W.offline : W.listFailed(title)) + '</p><button class="btn ghost" data-act="browseRetry" data-ai="' + x + '" data-fk="lm">' + esc(W.retry) + '</button></div>';
 }
 if (entry.cursor !== null) {
  const x = reg({entry});
  const busy = entry.more === 'loading';
  return '<div class="amore"><button class="btn ghost" data-act="appleLoadMore" data-ai="' + x + '" data-fk="lm"' + (busy ? ' aria-disabled="true" aria-busy="true"' : '') + '>' + esc(busy ? W.loadingMore : W.loadMore) + '</button></div>';
 }
 return '';
}

/* Static placeholders that hold a shelf's footprint while it loads; hidden from assistive tech (the region says it is loading). */
export const skeletonCards = n => Array.from({length: n}, () => '<div class="card skel"><span class="art"></span><span class="t"></span><span class="s"></span></div>').join('');
export const skeletonRows = (n = 8) => '<div class="askrows" aria-hidden="true">' + Array.from({length: n}, () => '<div class="askrow"><span class="art"></span><span class="t"></span></div>').join('') + '</div>';
const skeletonShelf = (id, title) => '<section class="sec" aria-labelledby="' + id + '" aria-busy="true"><div class="sechead"><h3 id="' + id + '">' + esc(title) + '</h3></div><div class="shelf" data-cols="' + shelfCols + '" aria-hidden="true">' + skeletonCards(shelfCols) + '</div></section>';

/* A failure line with the action that fits it: Retry scoped to the failed feeds, or Settings for an expired sign in. */
export function failureHtml(entries, line) {
 const kind = browseError(entries[0].error);
 if (kind === 'expired') return '<div class="amsg"><p role="status">' + esc(W.reconnect) + '</p><button class="btn ghost" data-act="appleSettings" data-fk="set">' + esc(W.openSettings) + '</button></div>';
 if (kind === 'forbidden') return '<div class="amsg"><p role="status">' + esc(W.forbidden) + '</p><button class="btn ghost" data-act="appleSettings" data-fk="set">' + esc(W.openSettings) + '</button></div>';
 // A reference that stayed dead or could not be told apart after the owning feed was refreshed is reported honestly,
 // with no Retry loop.
 if (entries[0].error === 'ambiguous') return '<div class="amsg"><p role="status">' + esc(W.itemAmbiguous) + '</p></div>';
 if (entries[0].error === 'notFound') return '<div class="amsg"><p role="status">' + esc(W.itemGone) + '</p></div>';
 const x = reg({entries});
 const why = kind === 'offline' ? '' : browseWhy(entries[0].error);
 return '<div class="amsg"><p role="status">' + esc(kind === 'offline' ? W.offline : why ? line + ' ' + why : line) + '</p><button class="btn ghost" data-act="browseRetry" data-ai="' + x + '" data-fk="retry:' + esc(entries.map(e => e.key).join('+')) + '">' + esc(W.retry) + '</button></div>';
}

const shelfId = n => 'ash' + n;
function shelfHtml(n, key, title, items, entry, see) {
 const id = shelfId(n), preview = items.slice(0, shelfCols);
 let head = '<h3 id="' + id + '">' + esc(title) + '</h3>';
 if (see) {
  const x = reg({see});
  head += '<button class="linkbtn" data-act="appleSeeAll" data-ai="' + x + '" data-fk="see:' + esc(see.key) + '" aria-label="See all ' + esc(see.label) + '">' + esc(W.seeAll) + '</button>';
 }
 return '<section class="sec" aria-labelledby="' + id + '"><div class="sechead">' + head + '</div><div class="shelf" data-cols="' + shelfCols + '">' + preview.map(it => appleCard(it, entry, esc(key) + ':' + esc(itemKey(it, false)))).join('') + '</div></section>';
}

/* Artist circles are circles, not album cards, so an artist card never becomes a square Home card. */
const supported = it => it.kind === 'song' || (it.kind === 'card' && it.ref.kind !== 'artist');
const usable = g => g.kind === 'shelf' && g.items.some(supported);
export const isHeavyRotation = g => /^heavy rotation$/i.test(g.title.trim());

// Apple supplies localized group titles, without a stable category on the shelf reference.
// Match whole history labels only. Editorial titles and playlist names stay in Apple's language.
const fold = s => s.normalize('NFC').trim().replace(/\s+/g, ' ').toLowerCase();
const recentLabels = new Set([fold(W.recent), 'reproduções recentes', 'reproduzidas recentemente', 'reproduzidos recentemente']);
const isHistory = group => recentLabels.has(fold(group.title));

// Handles belong to a feed. A second feed can issue another handle for the same record,
// and two editions can have identical labels. Collapse those only in Home previews.
// Keep the original objects and feed order for actions, refresh and the full See all page.
function previewItems(source, shown) {
 const seen = new Set(shown);
 return source.filter(it => {
  if (!supported(it)) return false;
  const keys = previewKeys(it);
  if (keys.some(k => seen.has(k))) return false;
  for (const k of keys) seen.add(k);
  return true;
 });
}
function previewKeys(it) {
 const keys = [itemKey(it, false)];
 if (it.kind === 'card') {
  // Different catalog IDs can identify distinct playlists with the same name and curator.
  if (it.catalogId) keys.push('catalog:' + it.ref.kind + ':' + it.catalogId);
  else keys.push(JSON.stringify([it.ref.kind, fold(it.title), fold(subOf(it))]));
 }
 return keys;
}

export function homeShelves() {
 const rec = colOf('recommendations'), recent = colOf('recent');
 const out = [], shown = new Set();
 const groups = rec && rec.state === 'done' ? rec.items.filter(usable) : [];
 const top = groups.find(g => !isHistory(g));
 const heavy = groups.find(g => g !== top && isHeavyRotation(g));
 const mark = items => {
  for (const it of items.slice(0, shelfCols)) for (const k of previewKeys(it)) shown.add(k);
 };
 function addGroup(g, key, title, items = previewItems(g.items)) {
  if (!items.length) return false;
  const more = g.items.filter(supported).length > Math.min(items.length, shelfCols);
  const owner = {key: rec.key, view: rec.view, detail: null, kind: 'shelf', shelfTitle: g.title, ref: g.ref};
  const see = more && viewOn('recommendations') ? {view: 'recommendations', ref: g.ref, title, label: title, key: refKey(g.ref), owner} : null;
  out.push({key, title, items, entry: rec, see});
  mark(items);
  return true;
 }
 if (top) addGroup(top, 'tp', W.topPicks);
 const history = recent && recent.state === 'done' ? recent.items.filter(supported) : [];
 if (history.length) {
  const items = previewItems(history);
  const more = history.length > Math.min(items.length, shelfCols) || recent.cursor;
  const see = more ? {view: 'recent', ref: null, title: W.recent, label: 'recently played', key: 'recent'} : null;
  out.push({key: 'rp', title: W.recent, items, entry: recent, see});
  mark(items);
 } else if (!viewOn('recent') || recent?.state === 'done') {
  // Keep the real feed's loading and retry slots. Use Apple's group only for absent or empty history.
  const fallback = groups.find(isHistory);
  if (fallback) addGroup(fallback, 'rp', W.recent);
 }
 const charts = viewOn('charts') ? colOf('charts') : null;
 if (charts && charts.state === 'done') {
  const items = charts.items.filter(supported);
  if (items.length) {
   const more = items.length > Math.min(items.length, shelfCols) || charts.cursor !== null;
   const see = more ? {view: 'charts', ref: null, title: W.mostPlayed, label: 'most played', key: 'charts'} : null;
   out.push({key: 'charts', title: W.mostPlayed, items, entry: charts, see});
  }
 }
 if (heavy) addGroup(heavy, 'hr', heavy.title);
 let more = 0;
 for (const g of groups) {
  if (more >= 2) break;
  if (g === top || g === heavy || !g.title || isHistory(g)) continue;
  if (addGroup(g, 'g' + refKey(g.ref), g.title, previewItems(g.items, shown))) more++;
 }
 return out;
}

const appleLockup = '<h2 id="src-apple" class="applelock" aria-label="Apple Music"><svg class="applemark" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">' + APPLE_FRUIT + '</svg><span class="amword" aria-hidden="true">music</span></h2>';

/* Real Apple catalog genres as browse chips. Clicking one opens its most-played songs chart; when the host does not
   advertise both reads, or Apple returns no genres, the section is omitted rather than drawn empty. */
export function appleGenreBrowseHtml(tag = 'h3', scope = 'home') {
 if (!viewOn('genres') || !viewOn('charts')) return '';
 const entry = colOf('genres') || ensureCol('genres');
 if (!entry) return '';
 const id = scope === 'search' ? 'searchGenreHeading' : 'appleGenreHeading';
 const label = scope === 'search' ? 'Apple Music genres' : W.genres;
 const head = '<div class="sechead"><' + tag + ' id="' + id + '">' + esc(label) + '</' + tag + '></div>';
 if (entry.state === 'loading' || entry.state === 'idle') {
  const skel = Array.from({length: 6}, () => '<span class="genrechip skel" aria-hidden="true"></span>').join('');
  return '<section class="sec genredisc" aria-labelledby="' + id + '" aria-busy="true">' + head + '<div class="genrechips" aria-hidden="true">' + skel + '</div></section>';
 }
 if (entry.state === 'failed') return '<section class="sec genredisc" aria-labelledby="' + id + '">' + head + failureHtml([entry], W.genresFailed) + '</section>';
 const cards = entry.items.filter(it => it.kind === 'card' && it.ref && it.ref.kind === 'genre');
 if (!cards.length) return '';
 const chips = cards.map(it => {
  const x = reg({item: it, entry});
  return '<button class="genrechip" data-act="appleGenreOpen" data-ai="' + x + '" data-fk="genre:' + esc(it.ref.id) + '" aria-label="Browse most played ' + esc(it.title) + ' songs">' + esc(it.title) + '</button>';
 }).join('');
 return '<section class="sec genredisc" aria-labelledby="' + id + '">' + head + '<div class="genrechips" role="group" aria-label="' + esc(label) + '">' + chips + '</div></section>';
}

/* The Apple Music section of a connected Home. Feeds load on their own: a finished feed shows while the other still loads. */
export function appleHomeHtml() {
 if (!homeOn()) return '';
 noteN = 0;
 const feeds = HOME_FEEDS.filter(viewOn).map(v => colOf(v) || ensureCol(v)).filter(Boolean);
 const loading = feeds.filter(e => e.state === 'loading' || e.state === 'idle');
 const failed = feeds.filter(e => e.state === 'failed');
 let body = '';
 const shelves = homeShelves();
 // Each feed keeps its place: Top picks first, then Recently played, then the other recommendation groups. A feed still
 // loading reserves its shelf (Top picks stands for the groups that come with it); a failed one keeps its heading with the
 // reason and a Retry for that feed only. The same failure on every feed is said once.
 const same = failed.length > 1 && failed.length === feeds.length && failed.every(e => browseError(e.error) === browseError(failed[0].error));
 if (same) body += failureHtml(failed, W.shelfFailed);
 let n = 0;
 const slot = (view, key, title) => {
  const e = feeds.find(x => x.view === view);
  if (e && (e.state === 'loading' || e.state === 'idle')) { body += skeletonShelf('ashk' + view, title); return; }
  if (e?.state === 'failed') { if (!same) body += '<section class="sec" aria-labelledby="ashf' + view + '"><div class="sechead"><h3 id="ashf' + view + '">' + esc(title) + '</h3></div>' + failureHtml([e], W.shelfFailed) + '</section>'; return; }
  const s = shelves.find(x => x.key === key);
  if (s) body += shelfHtml(n++, s.key, s.title, s.items, s.entry, s.see);
 };
 slot('recommendations', 'tp', W.topPicks);
 slot('recent', 'rp', W.recent);
 slot('charts', 'charts', W.mostPlayed);
 for (const s of shelves) if (s.key !== 'tp' && s.key !== 'rp' && s.key !== 'charts') body += shelfHtml(n++, s.key, s.title, s.items, s.entry, s.see);
 const genreBrowse = appleGenreBrowseHtml('h3', 'home');
 body += genreBrowse;
 if (loading.length) announceLoading('home');
 if (!shelves.length && !loading.length && !failed.length && !genreBrowse) body += '<p class="scmsg">' + esc(W.allEmpty) + '</p>';
 return '<section class="src applesrc" aria-labelledby="src-apple"' + (loading.length ? ' aria-busy="true"' : '') + '><div class="srchead">' + appleLockup + '</div>' + body + '</section>';
}

/* The signed-out line: one sentence and the way to the Settings card. */
export function appleConnectLineHtml() {
 return '<div class="amsg"><p>' + esc(W.connect) + '</p><button class="btn ghost" data-act="appleSettings" data-fk="set">' + esc(W.openSettings) + '</button></div>';
}
/* Signed out with Apple Music available to set up: one line under the local music, and the way to the Settings card. */
export function appleConnectHtml() {
 if (!AP.status || AP.status.state !== 'signedOut') return '';
 return '<section class="sec applesrc" aria-labelledby="src-apple"><div class="srchead">' + appleLockup + '</div>' + appleConnectLineHtml() + '</section>';
}

/* ---------- The list page: a full shelf, Recently played, or an Apple album or playlist ---------- */
export const isTracksView = view => view === 'playlistTracks' || view === 'albumTracks' || view === 'librarySongs' || view === 'favorites';

/* A playable row's artist opens the Apple artist page once the host has named that artist (the same link the player bar
   and Now playing show); until then, and for a row that can't play, it is plain text, never a dead button. */
function rowArtist(it, playable) {
 const s = playable && it.sid ? song(it.sid) : null;
 return s && appleCredits(s).length ? artistLinkHtml(s) : esc(it.track.artist);
}
export function appleRowHtml(it, i, entry, title, hearts = true) {
 const t = esc(it.track.title), playable = it.availability === 'playable';
 const playing = playable && S.cur && S.cur.song === it.sid;
 const x = reg({item: it, entry, title});
 const id = 'arn' + i;
 const note = playable ? '' : '<div class="ar note" id="' + id + '">' + esc(W.cantPlay) + '</div>';
 const heart = hearts ? songHeart(it) : '';
 const more = playable ? '<button class="iconbtn" data-act="appleMore" data-ai="' + x + '" data-fk="i' + i + ':m" aria-haspopup="menu" aria-expanded="false" aria-label="More options for ' + t + '">' + icon('more') + '</button>' : '';
 return '<tr tabindex="0" data-song="' + esc(it.sid) + '" data-ai="' + x + '" data-fk="i' + i + '"' + (playing ? ' class="playing"' : playable ? '' : ' class="off"') + '>' +
  '<td class="n"><span class="num">' + (i + 1) + '</span>' + MARK_SMALL + '<button class="rowplay" data-act="applePlayRow" data-ai="' + x + '" aria-label="Play ' + t + '"' + (playable ? '' : ' disabled aria-describedby="' + id + '"') + '>' + icon('play') + '</button></td>' +
  '<td><div class="ti">' + artHtml(songCover(it.sid)) + '<div class="tx"><div class="tl ellipsis">' + t + '</div><div class="ar ellipsis">' + rowArtist(it, playable) + '</div>' + note + '</div></div></td>' +
  '<td class="al"><div class="ellipsis">' + esc(it.track.album || '') + '</div></td>' +
  '<td class="tm">' + (it.track.durationMs ? fmt(it.track.durationMs) : '') + '</td>' +
  '<td class="lk">' + (heart || more ? '<span class="appleacts">' + heart + more + '</span>' : '') + '</td></tr>';
}
/* The Apple track table: number, artwork/title/artist, album when known, time and the heart/More actions, with the
   per-list filter, sort and saved order from listControls. Source order is kept, including repeated rows; an upload or
   unavailable row stays visible with its Play disabled and the reason beside it. The read-only Apple Favorites feed
   passes hearts: false so its provider rows never look like local like controls. */
export function appleTableHtml(entry, title, label, opts = {}) {
 const hearts = opts.hearts !== false;
 const key = entry.key;
 const songs = entry.items.filter(it => it.kind === 'song');
 const info = arrangeListFor(key, songs, {textOf: appleItemText, fieldsOf: appleItemFields});
 const toolbar = listToolbarHtml(key, label || title, info);
 const body = info.items.length
  ? '<table class="tt covers atable" aria-label="' + esc(label || title) + '">' + listHeadHtml(key, info.sort, true, hearts ? 'Liked and more' : 'More') + '<tbody>' + info.items.map((it, i) => appleRowHtml(it, i, entry, title, hearts)).join('') + '</tbody></table>'
  : listEmptyHtml(key, info.query, label || title);
 return toolbar + body;
}
export function appleGridHtml(entry, keyPrefix = 'i') {
 return '<div class="shelf agrid" data-cols="' + shelfCols + '">' + entry.items.map((it, i) => appleCard(it, entry, keyPrefix + i)).join('') + '</div>';
}

/* The header of an Apple album or playlist detail, from values that are really known: the supplied subtitle, the loaded
   songs and the provider. No genre, year or total is made up when the host did not send one. */
function detailHead(r, entry, tracks) {
 const meta = detailMeta(r, entry);
 const cover = headCover(r);
 const loaded = entry.state === 'done';
 const playable = loaded && tracks && entry.items.some(it => it.kind === 'song' && it.availability === 'playable');
 let acts = '';
 if (playable) {
  const x = reg({entry, title: meta.title});
  acts = '<button class="btn primary" data-act="appleListPlay" data-ai="' + x + '" data-fk="lp">' + icon('play') + esc(L.playLoaded) + '</button><button class="btn ghost" data-act="appleListShuffle" data-ai="' + x + '" data-fk="ls">' + icon('shuffle') + esc(L.shuffleLoaded) + '</button>' +
   '<span class="spacer"></span><button class="roundbtn" data-act="appleMore" data-ai="' + reg({collection: r.ref, title: meta.title, sub: r.sub, genre: r.genre, trackCount: null}) + '" data-fk="cm" aria-haspopup="menu" aria-expanded="false" aria-label="' + esc(L.moreOptions(meta.title)) + '">' + icon('more') + '</button>';
 }
 const chips = meta.chips.concat([L.provider]).map(c => '<span class="chip">' + esc(c) + '</span>').join('');
 return '<div class="colhead">' + bigArtHtml(cover, 'cover') + '<div class="info"><div class="kind">' + esc(meta.kind) + '</div><h1>' + esc(meta.title) + '</h1>' +
  (meta.byline ? '<div class="madeby">' + esc(meta.byline) + '</div>' : '') +
  '<div class="chips">' + chips + '</div>' + (acts ? '<div class="colacts">' + acts + '</div>' : '') + '</div></div>';
}

const isCollectionRoute = r => !!(r && r.ref && ((r.ref.kind === 'album' && r.view === 'albumTracks') || (r.ref.kind === 'playlist' && r.view === 'playlistTracks')));
/* Called when a picture on an Apple list page has loaded and been sampled: an album or playlist page takes its tint from its
   header's real cover then, instead of keeping the placeholder's tint it was drawn with. Other list pages have no tint. */
export function tintAppleList(r) {
 if (isCollectionRoute(r)) setTint(headTint(r));
}

export function viewAppleList(r) {
 noteN = 0;
 const isAlbums = r.view === 'artistAlbums' && r.ref && r.ref.kind === 'artist';
 const isCollection = isCollectionRoute(r);
 setTint(isCollection ? headTint(r) : null);
 const entry = ensureCol(r.view, r.ref);
 const title = r.title || W.section;
 const eyebrow = r.view === 'charts' ? 'Apple Music chart' : r.ref && r.ref.kind === 'album' ? 'Apple Music album' : r.ref && r.ref.kind === 'playlist' ? 'Apple Music playlist' : r.ref && r.ref.kind === 'artist' ? 'Apple Music artist' : 'Apple Music';
 if (!entry) return '<div class="pagehead"><div><div class="eyebrow">' + esc(eyebrow) + '</div><h1>' + esc(title) + '</h1></div></div><div class="empty"><p>' + esc(W.gone) + '</p></div>';
 const allSongs = entry.items.length > 0 && entry.items.every(it => it.kind === 'song');
 const tracks = isTracksView(r.view) || r.view === 'charts' || (!isAlbums && allSongs);
 const loaded = entry.state === 'done';
 const playable = loaded && entry.items.some(it => it.kind === 'song' && it.availability === 'playable');
 let html = '';
 if (isCollection) {
  html = detailHead(r, entry, tracks);
 } else {
  let acts = '';
  if (playable && tracks) {
   const x = reg({entry, title});
   acts = '<div class="acts"><button class="btn primary" data-act="appleListPlay" data-ai="' + x + '" data-fk="lp">' + icon('play') + esc(W.playLoaded) + '</button><button class="btn ghost" data-act="appleListShuffle" data-ai="' + x + '" data-fk="ls">' + icon('shuffle') + esc(W.shuffleLoaded) + '</button></div>';
  }
  const noun = allSongs ? 'song' : isAlbums ? 'album' : 'item';
  const count = loaded && entry.items.length ? plural(entry.items.length, noun, noun + 's') + ' shown' : '';
  const meta = [r.sub, count].filter(Boolean).map(esc).join(' · ');
  html = '<div class="pagehead"><div><div class="eyebrow">' + esc(eyebrow) + '</div><h1>' + esc(title) + '</h1>' + (meta ? '<div class="meta">' + meta + '</div>' : '') + '</div>' + acts + '</div>';
 }
 if (entry.state === 'loading' || entry.state === 'idle') {
  announceLoading(entry.key);
  html += '<div aria-busy="true">' + (tracks ? skeletonRows(8) : '<div class="shelf agrid" data-cols="' + shelfCols + '" aria-hidden="true">' + skeletonCards(shelfCols * 2) + '</div>') + '</div>';
  return html;
 }
 if (entry.state === 'failed') return html + failureHtml([entry], W.listFailed(title));
 if (!entry.items.length) return html + '<div class="empty"><p>' + esc(isAlbums ? L.emptyAlbums : W.empty) + '</p></div>';
 html += tracks ? appleTableHtml(entry, title) : appleGridHtml(entry);
 if (entry.more === 'failed') {
  const x = reg({entries: [entry]});
  html += '<div class="amore"><p role="status">' + esc(browseError(entry.moreError) === 'offline' ? W.offline : W.listFailed(title)) + '</p><button class="btn ghost" data-act="browseRetry" data-ai="' + x + '" data-fk="lm">' + esc(W.retry) + '</button></div>';
 } else if (entry.cursor !== null) {
  const x = reg({entry});
  const busy = entry.more === 'loading';
  html += '<div class="amore"><button class="btn ghost" data-act="appleLoadMore" data-ai="' + x + '" data-fk="lm"' + (busy ? ' aria-disabled="true" aria-busy="true"' : '') + '>' + esc(busy ? W.loadingMore : W.loadMore) + '</button></div>';
 }
 return html;
}
