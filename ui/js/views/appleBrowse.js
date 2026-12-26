import {appleReorderable} from '../appleReorder.js';
import {AP} from '../apple.js';
import {bigArtHtml} from '../appleHiRes.js';
import {AB, HOME_FEEDS, announceLoading, cardArt, cardToken, colOf, ensureCol, homeOn, itemKey, reg, regOf, viewOn} from '../appleBrowse.js';
import {playlistGenreChip} from '../ui/playlistGenre.js';
import {detailCover, detailMeta} from '../logic/appleLibrary.js';
import {BROWSE_LINES as W, LIBRARY_LINES as L, browseError, browseWhy} from '../logic/appleText.js';
import {genreFromSubtitle, refKey} from '../logic/appleWire.js';
import {growRows} from '../listRows.js';
import {appleItemFields, appleItemText, normalizeListValue} from '../logic/listTools.js';
import {LONG, holdRows, listOf, rowElement} from '../logic/rowWindow.js';
import {fallbackCover} from '../logic/color.js';
import {fmt, plural} from '../logic/util.js';
import {S, artistName, isCurrentSong, song} from '../state.js';
import {artHtml, coverTint, songCover} from '../ui/art.js';
import {$, esc} from '../ui/dom.js';
import {MARK_SMALL, icon} from '../ui/icons.js';
import {addHomeService, artistShelfHead, serviceRows, serviceSectionHtml, serviceShelfHtml} from './homeServices.js';
import {creditSegments} from '../logic/artistCredits.js';
import {appleCredits, appleLink, artistLinkHtml} from '../ui/links.js';
import {arrangeListFor, listCountText, listEmptyHtml, listHeadHtml, listToolbarHtml} from './listControls.js';
import {appleGenreRowHtml, appleGenreSkeletonHtml} from './genreTiles.js';
import {personCover} from './appleArtist.js';
import {heartBtn, likeableSong, setTint, shelfCols} from './shared.js';

/* ---------- Apple Music on Home, Library and the list pages ----------
   Drawn from the entries in appleBrowse.js only. Every text from the host goes through esc(). Artwork is Banana's own
   deterministic cover until the host sends the item's cover as a local art path (ui/artRegistry.js); no remote image ever
   loads. Controls carry data-ai (the registry token the click resolves) and
   data-fk (a key that stays the same across redraws, so focus survives a redraw, a resize and an answer arriving). On a list
   page item i is keyed "i<i>": a track row and a song card that can't play carry it as is, other cards add ":o", ":p" or ":m"
   for their open, Play and More controls. */

/* A card's placeholder is seeded by its title and subtitle, the same seed as its detail header (detailCover), so both draw
   the same one until the card's own cover arrives. */
export const coverOf = it => it.kind === 'song' ? songCover(it.sid) : {cover: fallbackCover((it.title || '') + '\u0000' + (it.subtitle || '')), art: it.art, token: it.artToken};
/* The detail header's cover: the card's local cover once the host sent one, else the card's placeholder. An album opened by
   its name (from a song or a search) has no card, so it takes the cover of its first song, which is the album's. Its tint
   comes from the real picture once sampled, and from the placeholder before that. */
const headCover = r => {
 const art = r.ref ? cardArt(r.ref) : undefined, token = r.ref ? cardToken(r.ref) : undefined;
 if (art || token || r.ref?.kind !== 'album') return {...detailCover(r), art, token};
 const first = colOf(r.view, r.ref)?.items.find(it => it.kind === 'song' && it.sid);
 const s = first ? song(first.sid) : undefined;
 return {...detailCover(r), art: s?.art, token: s?.artToken};
};
const headTint = r => coverTint(headCover(r)) || coverTint(detailCover(r));
const subOf = it => {
 if (it.kind === 'song') return it.track.artist;
 const raw = it.subtitle || (it.trackCount ? plural(it.trackCount, 'song', 'songs') : '');
 // A supplied `Apple Music: rock` curator line is shown as its genre label, never as a raw byline.
 return it.genre && genreFromSubtitle(it.subtitle) ? it.genre : raw;
};
let noteN = 0;

/* A personal mix shows where Apple's text first makes sense: its first sentence, on up to three lines (home.css). A very
   short start is an abbreviation as often as a sentence, so the next one joins it. The rest is read out and shown on hover. */
const SENTENCES = new Intl.Segmenter(undefined, {granularity: 'sentence'});
const MIN_SENTENCE = 15;
function mixLineHtml(text) {
 let shown = '';
 for (const part of SENTENCES.segment(text)) { shown += part.segment; if (shown.trim().length >= MIN_SENTENCE) break; }
 const rest = text.slice(shown.length);
 return '<span class="s mixline" title="' + esc(text) + '">' + esc(shown.trimEnd()) + (rest ? '<span class="sr"> ' + esc(rest) + '</span>' : '') + '</span>';
}

/* One card. A song has one main action, Play (there is no verified album link for it); an album or playlist opens its page from
   the cover and has a separate Play button; both have a More menu with Add to queue. An upload or unavailable song keeps its
   card, with Play turned off and the reason next to it. */
const artOf = it => artHtml(coverOf(it));
/* An Apple browse song gets the shared heart when it can be liked in Banana: Apple catalog songs, never uploads. */
const songHeart = (it, extra = '') => it && it.kind === 'song' && it.sid && likeableSong(song(it.sid)) ? heartBtn(it.sid, extra) : '';
/* A Top picks card is one tall picture with the words on it: the square cover at the top, and under it the same cover
   mirrored and blurred. The two copies name their cover as `data-art-copy`: a picture that arrives later is laid on them
   too, and only the cover itself counts as something on screen. */
const pickArt = it => {
 const c = coverOf(it), copy = artHtml(c, '', {tint: false}).replace(' data-art="', ' data-art-copy="');
 return '<span class="pickart">' + artHtml(c) + '<span class="pickfoot" aria-hidden="true"><span class="picksoft">' + copy + copy + '</span></span></span>';
};
/* `pick` is set for a Top picks card: {line} is Apple's group title, or empty. */
export function appleCard(it, entry, fk, pick = null) {
 if (it.kind === 'card' && (it.ref.kind === 'artist' || it.ref.kind === 'genre')) return '';
 const t = esc(it.kind === 'song' ? it.track.title : it.title), sub = it.kind === 'song' ? rowArtist(it, it.availability === 'playable') : esc(subOf(it));
 const x = reg({item: it, entry});
 const more = '<button class="cardmore" data-act="appleMore" data-ai="' + x + '" data-fk="' + fk + ':m" aria-haspopup="menu" aria-expanded="false" aria-label="More options for ' + t + '">' + icon('more') + '</button>';
 const heart = it.kind === 'song' ? songHeart(it, 'cardheart') : '';
 const cls = pick ? ' pick' : '';
 const art = () => pick ? pickArt(it) : artOf(it);
 const words = (extra = '', under = '<span class="s">' + sub + '</span>') => {
  const lines = '<span class="t' + (pick && it.mixLine ? ' mixname' : '') + '">' + t + '</span>' + under + extra;
  return pick ? '<span class="pickinfo">' + (pick.line && !extra ? '<span class="r">' + esc(pick.line) + '</span>' : '') + lines + '</span>' : lines;
 };
 if (it.kind === 'song' && it.availability !== 'playable') {
  const id = 'acn' + (++noteN);
  // Play stays off and the card itself keeps the focus key (out of the tab order): Load more can still land here.
  return '<div class="card acard off' + cls + '" tabindex="-1" role="group" aria-label="' + t + '" data-fk="' + fk + '"><span class="open">' + art() + '</span><button class="hoverplay" disabled aria-label="Play ' + t + '" aria-describedby="' + id + '">' + icon('play') + '</button>' + heart + words('<span class="s note" id="' + id + '">' + esc(W.cantPlayShort) + '</span>') + '</div>';
 }
 if (it.kind === 'song') {
  return '<div class="card acard' + cls + '"><button class="open" data-act="applePlay" data-ai="' + x + '" data-fk="' + fk + ':o" aria-label="Play ' + t + '">' + art() + '<span class="hoverplay" aria-hidden="true">' + icon('play') + '</span></button>' + heart + more + words() + '</div>';
 }
 // A station has no page and no list of songs: the card has one action, Play.
 if (it.ref.kind === 'station') {
  return '<div class="card acard' + cls + '"><button class="open" data-act="applePlay" data-ai="' + x + '" data-fk="' + fk + ':o" aria-label="Play ' + t + '">' + art() + '<span class="hoverplay" aria-hidden="true">' + icon('play') + '</span></button>' + words('', '') + '</div>';
 }
 // A tall card's words let the pointer through to the card, so a mix's full text is the card's own hover text there.
 const tip = pick && it.mixLine ? ' title="' + esc(it.mixLine) + '"' : '';
 return '<div class="card acard' + cls + '"><button class="open"' + tip + ' data-act="appleOpen" data-ai="' + x + '" data-fk="' + fk + ':o" aria-label="Open ' + t + '">' + art() + '</button><button class="hoverplay" data-act="applePlay" data-ai="' + x + '" data-fk="' + fk + ':p" aria-label="Play ' + t + '">' + icon('play') + '</button>' + more + words('', it.mixLine ? mixLineHtml(it.mixLine) : undefined) + '</div>';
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
/* Top picks cards are larger, so a wide window shows one fewer of them than of the square cards. */
const pickCols = () => shelfCols >= 5 ? shelfCols - 1 : shelfCols;
const pickSkeletons = n => Array.from({length: n}, () => '<div class="card pick skel"><span class="art"></span></div>').join('');
/* `head` stands for the title where the shelf will have a heading of its own. */
export const skeletonShelf = (id, title, pick, head) => {
 const cols = pick ? pickCols() : shelfCols;
 return '<section class="sec" aria-labelledby="' + id + '" aria-busy="true"><div class="sechead"><h3 id="' + id + '">' + (head || esc(title)) + '</h3></div><div class="shelf" data-cols="' + cols + '" aria-hidden="true">' + (pick ? pickSkeletons(cols) : skeletonCards(cols)) + '</div></section>';
};

/* A failure line with the actions that fit it: Retry scoped to the failed feeds, and Settings too when Apple refused the
   sign in. Apple can do that in passing, so Retry is always there. */
export function failureHtml(entries, line) {
 const kind = browseError(entries[0].error);
 const retry = (label = W.retry) => '<button class="btn ghost" data-act="browseRetry" data-ai="' + reg({entries}) + '" data-fk="retry:' + esc(entries.map(e => e.key).join('+')) + '">' + esc(label) + '</button>';
 if (kind === 'expired' || kind === 'forbidden') return '<div class="amsg"><p role="status">' + esc(kind === 'expired' ? W.reconnect : W.forbidden) + '</p><button class="btn ghost" data-act="appleSettings" data-fk="set">' + esc(W.openSettings) + '</button>' + retry() + '</div>';
 // The item could not be found again after its list was read once more. Nothing repeats that on its own; the button does it
 // once more per press.
 if (entries[0].error === 'ambiguous') return '<div class="amsg"><p role="status">' + esc(W.itemAmbiguous) + '</p>' + retry(W.tryAgain) + '</div>';
 if (entries[0].error === 'notFound') return '<div class="amsg"><p role="status">' + esc(W.itemGone) + '</p>' + retry(W.tryAgain) + '</div>';
 const why = kind === 'offline' ? '' : browseWhy(entries[0].error);
 return '<div class="amsg"><p role="status">' + esc(kind === 'offline' ? W.offline : why ? line + ' ' + why : line) + '</p>' + retry() + '</div>';
}

const shelfId = n => 'ash' + n;
/* A Home shelf shows up to this many cards and scrolls sideways past the first row. See all still opens the full grid page
   whenever there is more than that first row. */
export const HOME_SHELF_ITEMS = 20;
/* Recommendation groups shown below Top picks, Recently played, Most played and Heavy rotation. */
export const HOME_MORE_SHELVES = 12;
/* The heading of a shelf whose title names an artist, as one button that opens the artist: the round picture, the name, and the
   rest of Apple's title ("More from") in a smaller line above it. The title comes in the account's language, so the name is
   looked for in it; a title without the name is Apple talking about something else and stays plain. */
function artistHead(title, artist, key) {
 // Lower case can make a few letters longer, and then a place in it is not one in the title.
 const low = title.toLowerCase(), exact = title.indexOf(artist.title);
 const at = exact < 0 && low.length === title.length ? low.indexOf(artist.title.toLowerCase()) : exact;
 if (at < 0) return esc(title);
 const name = title.slice(at, at + artist.title.length), rest = (title.slice(0, at).trim() + ' ' + title.slice(at + name.length).trim()).trim();
 return artistShelfHead({route: 'appleArtist', id: artist.catalogId, key, by: rest, name, face: artHtml({cover: personCover(artist.catalogId), art: artist.art, token: artist.artToken})});
}
function shelfHtml(n, key, title, items, entry, see, line, artist) {
 const pick = key === 'tp' ? {line} : null, cols = pick ? pickCols() : shelfCols;
 const preview = items.slice(0, HOME_SHELF_ITEMS);
 // The shelf's own key names its arrows and its scroll place, not its place on the page, so a shelf that arrives late above
 // this one moves neither the focus nor the scroll position.
 const extra = see ? '<button class="linkbtn" data-act="appleSeeAll" data-ai="' + reg({see}) + '" data-fk="see:' + esc(see.key) + '" aria-label="See all ' + esc(see.label) + '">' + esc(W.seeAll) + '</button>' : '';
 return serviceShelfHtml({id: shelfId(n), key, title, head: artist ? artistHead(title, artist, key) : '', cards: preview.map(it => appleCard(it, entry, esc(key) + ':' + esc(itemKey(it, false)), pick)), cols, extra});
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
/* The group's own title goes on each Top picks card, unless it only says what the heading above already does. */
const pickLine = title => /^top picks\b/.test(fold(title)) ? '' : title.trim();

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
 // The tall cards at the top are for playlists and albums, not for stations.
 const top = groups.find(g => !isHistory(g) && !g.items.every(it => it.kind === 'card' && it.ref.kind === 'station'));
 const heavy = groups.find(g => g !== top && isHeavyRotation(g));
 const mark = items => {
  for (const it of items.slice(0, HOME_SHELF_ITEMS)) for (const k of previewKeys(it)) shown.add(k);
 };
 function addGroup(g, key, title, items = previewItems(g.items)) {
  if (!items.length) return false;
  const more = g.items.filter(supported).length > Math.min(items.length, key === 'tp' ? pickCols() : shelfCols);
  const owner = {key: rec.key, view: rec.view, detail: null, kind: 'shelf', shelfTitle: g.title, ref: g.ref};
  const see = more && viewOn('recommendations') ? {view: 'recommendations', ref: g.ref, title, label: title, key: refKey(g.ref), owner} : null;
  out.push({key, title, items, entry: rec, see, ...(key === 'tp' ? {line: pickLine(g.title)} : g.artist ? {artist: g.artist} : {})});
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
  if (more >= HOME_MORE_SHELVES) break;
  if (g === top || g === heavy || !g.title || isHistory(g)) continue;
  if (addGroup(g, 'g' + refKey(g.ref), g.title, previewItems(g.items, shown))) more++;
 }
 return out;
}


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
  if (scope !== 'search') return appleGenreSkeletonHtml({tag, headId: id, label});
  const skel = Array.from({length: 6}, () => '<span class="genrechip skel" aria-hidden="true"></span>').join('');
  return '<section class="sec genredisc" aria-labelledby="' + id + '" aria-busy="true">' + head + '<div class="genrechips" aria-hidden="true">' + skel + '</div></section>';
 }
 if (entry.state === 'failed') return '<section class="sec genredisc" aria-labelledby="' + id + '">' + head + failureHtml([entry], W.genresFailed) + '</section>';
 const cards = entry.items.filter(it => it.kind === 'card' && it.ref && it.ref.kind === 'genre');
 if (!cards.length) return '';
 if (scope !== 'search') return appleGenreRowHtml({tag, headId: id, label, cards: cards.map(it => ({it, entry}))});
 const chips = cards.map(it => {
  const x = reg({item: it, entry});
  return '<button class="genrechip" data-act="appleGenreOpen" data-ai="' + x + '" data-fk="genre:' + esc(it.ref.id) + '" aria-label="Browse most played ' + esc(it.title) + ' songs">' + esc(it.title) + '</button>';
 }).join('');
 return '<section class="sec genredisc" aria-labelledby="' + id + '">' + head + '<div class="genrechips" role="group" aria-label="' + esc(label) + '">' + chips + '</div></section>';
}

/* The Apple Music shelves of a connected Home, drawn inside the shared service section (homeServices.js). Feeds load on
   their own: a finished feed shows while the other still loads. */
addHomeService('apple', () => {
 if (!homeOn()) return null;
 noteN = 0;
 const feeds = HOME_FEEDS.filter(viewOn).map(v => colOf(v) || ensureCol(v)).filter(Boolean);
 const loading = feeds.filter(e => e.state === 'loading' || e.state === 'idle');
 const failed = feeds.filter(e => e.state === 'failed');
 const rows = [], shelves = homeShelves();
 // Each feed keeps its place: Top picks first, then Recently played, then the other recommendation groups. A feed still
 // loading reserves its shelf (Top picks stands for the groups that come with it); a failed one keeps its heading with the
 // reason and a Retry for that feed only. The same failure on every feed is said once.
 const same = failed.length > 1 && failed.length === feeds.length && failed.every(e => browseError(e.error) === browseError(failed[0].error));
 const lead = same ? failureHtml(failed, W.shelfFailed) : '';
 let n = 0;
 const slot = (view, key, title) => {
  const e = feeds.find(x => x.view === view);
  if (e && (e.state === 'loading' || e.state === 'idle')) { rows.push({key, title, html: skeletonShelf('ashk' + view, title, key === 'tp')}); return; }
  if (e?.state === 'failed') { if (!same) rows.push({key, title, html: '<section class="sec" aria-labelledby="ashf' + view + '"><div class="sechead"><h3 id="ashf' + view + '">' + esc(title) + '</h3></div>' + failureHtml([e], W.shelfFailed) + '</section>'}); return; }
  const s = shelves.find(x => x.key === key);
  if (s) rows.push({key, title, html: shelfHtml(n++, s.key, s.title, s.items, s.entry, s.see, s.line)});
 };
 slot('recommendations', 'tp', W.topPicks);
 slot('recent', 'rp', W.recent);
 slot('charts', 'charts', W.mostPlayed);
 for (const s of shelves) if (s.key !== 'tp' && s.key !== 'rp' && s.key !== 'charts') rows.push({key: s.key, title: s.title, html: shelfHtml(n++, s.key, s.title, s.items, s.entry, s.see, undefined, s.artist)});
 const genreBrowse = appleGenreBrowseHtml('h3', 'home');
 rows.push({key: 'genres', title: W.genres, html: genreBrowse});
 if (loading.length) announceLoading('home');
 const tail = !shelves.length && !loading.length && !failed.length && !genreBrowse ? '<p class="scmsg">' + esc(W.allEmpty) + '</p>' : '';
 return {...serviceRows('apple', rows, {lead, tail}), busy: loading.length > 0};
});

/* The signed-out line: one sentence and the way to the Settings card. */
export function appleConnectLineHtml() {
 return '<div class="amsg"><p>' + esc(W.connect) + '</p><button class="btn ghost" data-act="appleSettings" data-fk="set">' + esc(W.openSettings) + '</button></div>';
}
/* Signed out with Apple Music available to set up: one line under the local music, and the way to the Settings card. */
export function appleConnectHtml() {
 if (!AP.status || AP.status.state !== 'signedOut') return '';
 return serviceSectionHtml('apple', appleConnectLineHtml(), {tag: 'sec'});
}

/* ---------- The list page: a full shelf, Recently played, or an Apple album or playlist ---------- */
export const isTracksView = view => view === 'playlistTracks' || view === 'albumTracks' || view === 'librarySongs' || view === 'favorites';

/* A playable row's artist opens the Apple artist page once the host has named that artist (the same link the player bar
   and Now playing show); until then, and for a row that can't play, it is plain text, never a dead button. */
function rowArtist(it, playable) {
 const s = playable && it.sid ? song(it.sid) : null;
 return s && appleCredits(s).length ? artistLinkHtml(s) : esc(it.track.artist);
}
/* The album cell links the same way, once the host has named the album. */
function rowAlbum(it, playable) {
 const s = playable && it.sid ? song(it.sid) : null, name = it.track.album || '';
 return name && s && s.apple && s.appleAlbum ? '<button class="textlink" data-act="appleAlbum" data-id="' + esc(it.sid) + '">' + esc(name) + '</button>' : esc(name);
}
/* The host names the artists and albums of songs after their page. Their rows on Library and Liked songs get the links in
   place. */
export function linkRowArtists(ids) {
 // Typing a letter reads the names again.
 for (const table of $('#view').querySelectorAll?.('.atable[data-long]') || []) if (listOf(table)) listOf(table).names = null;
 for (const row of $('#view').querySelectorAll?.('.atable tr[data-ai]') || []) {
  const item = ids.has(row.dataset.song) ? regOf(row)?.item : null, line = item && row.querySelector('.ar');
  if (line && !line.contains(document.activeElement)) line.innerHTML = rowArtist(item, item.availability === 'playable');
  const cell = item && song(row.dataset.song)?.appleAlbum && row.querySelector('.al .ellipsis');
  if (cell && !cell.contains(document.activeElement)) cell.innerHTML = rowAlbum(item, item.availability === 'playable');
 }
}
/* The registry token of a row. A row of a long table that comes back keeps the one it had. */
const rowTokens = new WeakMap();
function rowToken(it, entry, title) {
 const known = rowTokens.get(it), x = AB.reg.get(known);
 if (x && x.item === it && x.entry === entry && x.title === title) return known;
 const token = reg({item: it, entry, title});
 rowTokens.set(it, token);
 return token;
}
export function appleRowHtml(it, i, entry, title, hearts = true, moves = false, long = false) {
 const t = esc(it.track.title), playable = it.availability === 'playable';
 const playing = playable && isCurrentSong(it.sid);
 const x = rowToken(it, entry, title);
 const id = 'arn' + i;
 const note = playable ? '' : '<div class="ar note" id="' + id + '">' + esc(W.cantPlay) + '</div>';
 const heart = hearts ? songHeart(it) : '';
 const more = playable ? '<button class="iconbtn" data-act="appleMore" data-ai="' + x + '" data-fk="i' + i + ':m" aria-haspopup="menu" aria-expanded="false" aria-label="More options for ' + t + '">' + icon('more') + '</button>' : '';
 return '<tr' + (long ? ' aria-rowindex="' + (i + 2) + '"' : '') + ' tabindex="0" data-song="' + esc(it.sid) + '" data-ai="' + x + '" data-fk="i' + i + '"' + (long ? ' data-i="' + i + '"' : '') + (moves ? ' aria-keyshortcuts="Alt+ArrowUp Alt+ArrowDown"' : '') + (playing ? ' class="playing"' : playable ? '' : ' class="off"') + '>' +
  '<td class="n"><span class="num">' + (i + 1) + '</span>' + MARK_SMALL + '<button class="rowplay" data-act="applePlayRow" data-ai="' + x + '" aria-label="Play ' + t + '"' + (playable ? '' : ' disabled aria-describedby="' + id + '"') + '>' + icon('play') + '</button>' + (it.popular ? '<span class="popdot" role="img" aria-label="Popular" title="Popular"></span>' : '') + '</td>' +
  '<td><div class="ti">' + artHtml(songCover(it.sid)) + '<div class="tx"><div class="tl ellipsis">' + t + '</div><div class="ar ellipsis">' + rowArtist(it, playable) + '</div>' + note + '</div></div></td>' +
  '<td class="al"><div class="ellipsis">' + rowAlbum(it, playable) + '</div></td>' +
  '<td class="tm">' + (it.track.durationMs ? fmt(it.track.durationMs) : '') + '</td>' +
  '<td class="lk">' + (heart || more ? '<span class="appleacts">' + heart + more + '</span>' : '') + '</td></tr>';
}
/* The Apple track table: number, artwork/title/artist, album when known, time and the heart/More actions, with the
   per-list filter, sort and saved order from listControls. Source order is kept, including repeated rows; an upload or
   unavailable row stays visible with its Play disabled and the reason beside it. The read-only Apple Favorites feed
   passes hearts: false so its provider rows never look like local like controls. */
const isPartial = entry => !!entry.cursor || entry.total > entry.items.length;
/* What a long table lists (logic/rowWindow.js). */
const longRows = (items, entry, title, hearts, moves) => ({
 total: items.length, height: 64, html: (from, to) => items.slice(from, to).map((it, k) => appleRowHtml(it, from + k, entry, title, hearts, moves, true)).join(''),
 row: i => ({song: String(items[i].sid), ai: rowToken(items[i], entry, title), fk: 'i' + i, i: String(i)}),
 off: i => items[i].availability !== 'playable',
 // The same text as in the row's title and artist line, which typing a letter jumps by.
 label: i => { const it = items[i], s = it.availability === 'playable' && it.sid ? song(it.sid) : null; return normalizeListValue(it.track.title + ' ' + (s && appleCredits(s).length ? artistName(s) : it.track.artist)); }
});
/* The rows a screen reader is told the whole table has, with the header: -1 says that nobody knows. While songs are still to
   come that is Apple's own count, if there is one and the table leaves nothing out. */
const rowCount = (entry, info, whole = true) => !isPartial(entry) ? info.items.length + 1 : whole && !info.filtered && entry.total ? Math.max(entry.total, info.items.length) + 1 : -1;
export function appleTableHtml(entry, title, label, opts = {}) {
 const hearts = opts.hearts !== false;
 const key = entry.key;
 const songs = entry.items.filter(it => it.kind === 'song' && !(opts.skip && opts.skip(it)));
 const info = arrangeListFor(key, songs, {textOf: appleItemText, fieldsOf: appleItemFields});
 const toolbar = listToolbarHtml(key, label || title, info, isPartial(entry), opts.counted), moves = appleReorderable(entry);
 const name = 'apple:' + key, list = holdRows(name, key, longRows(info.items, entry, title, hearts, moves));
 const head = listHeadHtml(key, info.sort, true, hearts ? 'Liked and more' : 'More');
 const body = list
  ? '<table class="tt covers atable" data-long="' + esc(name) + '" aria-rowcount="' + rowCount(entry, info, !opts.skip) + '" aria-label="' + esc(label || title) + '">' + head.replace('<tr>', '<tr aria-rowindex="1">') + list.drawn.map(b => list.blockHtml(b)).join('') + '</table>'
  : info.items.length
  ? '<table class="tt covers atable" aria-label="' + esc(label || title) + '">' + head + '<tbody>' + info.items.map((it, i) => appleRowHtml(it, i, entry, title, hearts, moves)).join('') + '</tbody></table>'
  : listEmptyHtml(key, info.query, label || title);
 return toolbar + body;
}
/* Adds the rows from `from` on to the table on screen, which is much less work than drawing a list of many hundreds again. False
   when the table does not show the list in its own order, or not up to there: the caller then draws the page. */
export function appendAppleRows(entry, from, title) {
 const v = $('#view'), body = v.querySelector?.('.atable tbody'), more = v.querySelector?.('.amore'), table = v.querySelector?.('.atable[data-long]'), list = listOf(table);
 const info = arrangeListFor(entry.key, entry.items, {textOf: appleItemText, fieldsOf: appleItemFields});
 if (!body?.insertAdjacentHTML || !more || (list ? list.total : body.rows.length) !== from || (!list && entry.items.length > LONG) || info.filtered || info.sort.key || entry.items.some(it => it.kind !== 'song')) return false;
 if (list) { growRows(table, longRows(entry.items, entry, title, true, appleReorderable(entry))); table.setAttribute('aria-rowcount', rowCount(entry, info)); }
 else body.insertAdjacentHTML('beforeend', entry.items.slice(from).map((it, i) => appleRowHtml(it, from + i, entry, title)).join(''));
 v.querySelector('.listcount').textContent = listCountText(info, isPartial(entry));
 const focused = more.contains(document.activeElement);
 more.outerHTML = appleMoreHtml(entry, title);
 if (focused) (v.querySelector('[data-fk="lm"]') || (list ? rowElement(list.rows[from]) : body.rows[from])).focus({preventScroll: true});
 return true;
}
export function appleGridHtml(entry, keyPrefix = 'i') {
 return '<div class="shelf agrid" data-cols="' + shelfCols + '">' + entry.items.map((it, i) => appleCard(it, entry, keyPrefix + i)).join('') + '</div>';
}

/* An album's byline links the artists the host credited on its own songs, only where the byline writes that exact name. A
   playlist's byline is its curator, which has no page. */
function bylineHtml(r, entry, byline) {
 if (!(r.ref && r.ref.kind === 'album') || entry.state !== 'done') return esc(byline);
 const line = byline.toLowerCase(), named = new Map();
 for (const it of entry.items) {
  for (const c of it.kind === 'song' && it.sid ? appleCredits(song(it.sid)) : []) {
   const name = c && c.id && c.name ? c.name.toLowerCase() : '';
   // One name under two ids cannot say which artist it is.
   if (name && line.includes(name)) named.set(name, named.has(name) && named.get(name)?.id !== c.id ? null : c);
  }
 }
 return creditSegments(byline, [...named.values()].filter(Boolean)).map(p => p.id && named.get(p.text.toLowerCase())?.id === p.id ? appleLink(p.id, p.text) : esc(p.text)).join('');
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
 const genreChip = !meta.genre && loaded && entry.genreKey
  ? playlistGenreChip('apple:' + entry.genreKey, () => entry.items.filter(it => it.kind === 'song').map(it => it.genreNames)) : '';
 const chips = meta.chips.concat([L.provider]).map(c => '<span class="chip">' + esc(c) + '</span>').join('') + genreChip;
 return '<div class="colhead">' + bigArtHtml(cover, 'cover') + '<div class="info"><div class="kind">' + esc(meta.kind) + '</div><h1>' + esc(meta.title) + '</h1>' +
  (meta.byline ? '<div class="madeby">' + bylineHtml(r, entry, meta.byline) + '</div>' : '') +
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
  const count = loaded && entry.items.length ? plural(entry.items.length, noun, noun + 's') + (entry.cursor || entry.total !== entry.items.length ? ' shown' : '') : '';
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
 // An album or playlist page has the count in its chips, any other list under its heading.
 html += tracks ? appleTableHtml(entry, title, undefined, {counted: loaded}) : appleGridHtml(entry);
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
