import {AP, appleConnected, appleOn} from '../apple.js';
import {appleNeverUsed} from './connectMusic.js';
import {colOf, ensureLiked, likedLibraryOn, viewOn} from '../appleBrowse.js';
import {SC_LIB_SECTIONS, libRoute, likedState, libState, sectionLabel} from '../logic/appleLibrary.js';
import {LIBRARY_LINES as L, SC_LIBRARY_LINES, SPOTIFY_LIKES_LINES as SP} from '../logic/appleText.js';
import {localLibraryIds} from '../logic/libraryOrder.js';
import {fmtTotal, plural} from '../logic/util.js';
import {canProviderSearch, servicePlayable} from '../addons.js';
import {providerLikedIds} from '../providers.js';
import {SPL, ensureSpotifyLikes, spotifyLibraryAddon, spotifyLibraryAsk, spotifyLikesCapped, spotifyLikesMore} from '../spotifyLikes.js';
import {Lib, appleLikedIds, ensureAppleLikeSongs, isLocal, scLikedIds, song, store, totalMs} from '../state.js';
import {route} from '../router.js';
import {$, esc} from '../ui/dom.js';
import {icon} from '../ui/icons.js';
import {appleListActionButtons, appleFavoritesBody, appleFavoritesMeta, appleLibraryBody, appleLibraryMeta, appleSections, activeLibSection, favoritesInfo, likedFilterHtml, likedListHtml, sectionTabsHtml, sourceTabsHtml} from './appleLibrary.js';
import {appendAppleRows} from './appleBrowse.js';
import {scLibraryBody, scLibraryMeta, scLikesActs, scLikesBody, scLikesMeta, scSourceShown} from './scLibrary.js';
import {SEARCH_BUTTON, listPage, setTint, trackTable} from './shared.js';

export function libraryIds() {
 if (isLocal()) return localLibraryIds(Lib);
 return [...Lib.songs.values()].filter(s => store.library.has(s.id)).sort((a, b) => (store.recent.indexOf(a.id) + 1 || 999) - (store.recent.indexOf(b.id) + 1 || 999)).map(s => s.id);
}
/* The local likes, in the page's existing order. With PR #69's provider fixtures active this also carries the fixture
   account's liked ids, exactly as before; a live account's Apple Music Favorites come from the browse feed instead. */
export function localLikedIds() {
 ensureAppleLikeSongs();
 return [...new Set([...store.likes, ...appleLikedIds(), ...scLikedIds(), ...providerLikedIds()])].filter(id => song(id)).reverse();
}

/* Apple Music is a source on Library and Liked songs while an account is connected, or when somebody who used it is signed
   out and signing in is the one thing left to do. Whoever never used it, has no Apple player set up or has no status from
   the host gets both pages without it. */
const appleLibraryAvailable = () => appleOn() && (appleConnected() || (!!AP.status && AP.status.state === 'signedOut' && !appleNeverUsed()));

/* The sources a page offers, in order: this PC always, then Apple Music and SoundCloud where each has an account to show. `open` is
   the source the page is on. */
const sourcesFor = open => ['pc', ...(appleLibraryAvailable() ? ['apple'] : []), ...(scSourceShown(open === 'soundcloud') ? ['soundcloud'] : [])];

/* Library. With no other source available here the view is exactly the local list it always was: one heading, the
   song count and length, Play all and Shuffle, the track table. With another source the heading gains the source
   links; Apple Music and SoundCloud add a section control and read each section from appleBrowse or scLibrary. */
export function viewLibrary(r) {
 const ids = libraryIds();
 const empty = isLocal() ? 'No songs found in your folders yet.' : 'Songs you add to your library show up here.';
 const st = libState(r), sources = sourcesFor(st.source);
 if (sources.length === 1) return listPage('Library', ids, 'library', {kind: 'library', id: 'library', title: 'Library'}, empty);
 setTint(null);
 const source = sources.includes(st.source) ? st.source : 'pc';
 const tabs = sourceTabsHtml(source, sources);
 if (source === 'soundcloud') {
  const meta = scLibraryMeta(st.section);
  return '<div class="pagehead"><div><div class="titleline"><h1>Library</h1>' + tabs + '</div>' + (meta ? '<div class="meta">' + esc(meta) + '</div>' : '') + '</div></div>' +
   sectionTabsHtml(st.section, SC_LIB_SECTIONS, SC_LIBRARY_LINES.sectionLabel) + scLibraryBody(st.section);
 }
 const apple = source === 'apple';
 const sections = appleSections();
 const sec = activeLibSection(r, sections);
 const meta = apple ? appleLibraryMeta(r) : plural(ids.length, 'song', 'songs') + (ids.length ? ' · ' + fmtTotal(totalMs(ids)) : '');
 let acts = '';
 if (!apple && ids.length) acts = '<div class="acts"><button class="btn primary" data-act="playCtx" data-ctx="library">' + icon('play') + 'Play all</button><button class="btn ghost" data-act="shuffleCtx" data-ctx="library">' + icon('shuffle') + 'Shuffle</button></div>';
 let body;
 if (apple) {
  body = appleLibraryBody(r);
  // This Songs list is the one Liked songs shows as Library, so it gets the same Play and Shuffle.
  const buttons = sec === 'songs' && appleConnected() ? appleListActionButtons(colOf('librarySongs'), false, L.librarySongs) : '';
  if (buttons) acts = '<div class="acts">' + buttons + '</div>';
 }
 else body = ids.length ? trackTable(ids, {key: 'library', ids, src: {kind: 'library', id: 'library', title: 'Library'}}, {label: 'Library', counted: true}) : '<div class="empty"><p>' + esc(empty) + '</p></div>';
 return '<div class="pagehead"><div><div class="titleline"><h1>Library</h1>' + tabs + '</div>' + (meta ? '<div class="meta">' + esc(meta) + '</div>' : '') + '</div>' + acts + '</div>' +
  (apple && sections.length ? sectionTabsHtml(sec, sections) : '') + body;
}

const LIBRARY_SONGS = libRoute('apple', 'songs');
const likedLibraryMeta = () => { const count = appleLibraryMeta(LIBRARY_SONGS); return count && L.librarySongs + ' · ' + count; };
/* The next songs of the Apple Music library, on whichever page shows them. False when the page has to be drawn. */
export function appendLibrarySongs(entry, from) {
 const v = $('#view'), meta = v.querySelector?.('.pagehead .meta');
 if (!meta || !appendAppleRows(entry, from, sectionLabel('songs'))) return false;
 meta.textContent = route.name === 'liked' ? likedLibraryMeta() : appleLibraryMeta(route);
 return true;
}

/* ---------- The Spotify account's liked songs (spotifyLikes.js) ---------- */
const SP_KEY = 'liked:spotify';
// `spotifyLikes` lets Play all and a click bring in the pages not read yet (spotifyRun.js); the host sees the same source.
export const spotifyLikesCtx = () => ({key: SP_KEY, ids: SPL.ids, src: {kind: 'liked', id: 'liked', title: 'Liked songs', spotifyLikes: true}});
function spotifyLikesMeta() {
 const n = SPL.ids.length;
 return n ? (SPL.next ? n.toLocaleString('en-US') + '+ songs' : plural(n, 'song', 'songs')) : '';
}
function spotifyLikesActs(group = false) {
 if (!SPL.ids.length) return '';
 const fk = (what) => ' data-fk="liked:' + (group ? 'g' : 'top') + ':sp:' + what + '"';
 return group
  ? '<button class="linkbtn" data-act="playCtx" data-ctx="' + SP_KEY + '"' + fk('play') + '>Play all</button><button class="linkbtn" data-act="shuffleCtx" data-ctx="' + SP_KEY + '"' + fk('shuffle') + '>Shuffle</button>'
  : '<button class="btn primary" data-act="playCtx" data-ctx="' + SP_KEY + '"' + fk('play') + '>' + icon('play') + 'Play all</button><button class="btn ghost" data-act="shuffleCtx" data-ctx="' + SP_KEY + '"' + fk('shuffle') + '>' + icon('shuffle') + 'Shuffle</button>';
}
function spotifyLikesFoot() {
 if (SPL.state === 'loading') return SPL.ids.length ? '<p class="scmsg" role="status">' + esc(SC_LIBRARY_LINES.loadingMore) + '</p>' : '';
 if (SPL.state === 'failed') {
  const why = Object.hasOwn(SP, SPL.problem || '') ? SP[SPL.problem] : SP.failed;
  const button = SPL.problem === 'signedOut'
   ? '<button class="linkbtn" data-act="appleSettings">' + esc(L.openSettings) + '</button>'
   : '<button class="linkbtn" data-act="spotifyLikesRetry" data-fk="sp:likes:retry">Try again</button>';
  return '<p class="scmsg" role="status">' + esc(why) + ' ' + button + '</p>';
 }
 if (spotifyLikesMore()) return '<button class="btn ghost scmore" data-act="spotifyLikesMore" data-fk="sp:likes:more">' + esc(SP.more) + '</button>';
 if (spotifyLikesCapped()) return '<p class="scmsg" role="status">Showing the first ' + SPL.ids.length.toLocaleString('en-US') + ' songs.</p>';
 if (SPL.partial) return '<p class="scmsg" role="status">' + esc(SP.partial) + '</p>';
 return '';
}
function spotifyLikesBody(counted = false) {
 // Nothing of the account is read before the listener says so.
 if (spotifyLibraryAsk()) return '<div class="splask"><button class="btn primary" data-act="showSpotifyLibrary" data-fk="sp:library:show">' + esc(SP.show) + '</button></div>';
 ensureSpotifyLikes();
 if (!SPL.ids.length && ['idle', 'loading'].includes(SPL.state)) return '<div aria-busy="true"><p class="scmsg" role="status">' + esc(SP.loading) + '</p></div>';
 const foot = spotifyLikesFoot();
 if (!SPL.ids.length) return foot || '<p class="scmsg">' + esc(SP.none) + '</p>';
 return trackTable(SPL.ids, spotifyLikesCtx(), {label: 'Spotify liked songs', counted}) + foot;
}

/* Liked songs. Gated off it is the one local list as before. With another source it gains the source filter All /
   On this PC / Apple Music / SoundCloud / Spotify. In All each source has a heading, the local likes first, then Apple Music
   Favorites, then the signed-in SoundCloud and Spotify accounts' own likes;
   host Apple rows are read-only (no local heart, no local menu) and Favorites is never invented or collapsed by title.
   Apple Music also has a switch from Favorites to Library, which is the Songs list of the Library page. The two are never mixed.
   In All, a favorite with the same catalog id as a Banana like is listed once, with the likes.
   A Banana-owned like on an Apple search song lives in the local likes list, clearly labelled in Banana, not as a
   synced Apple favorite. */
export function viewLiked(r) {
 const local = localLikedIds();
 const liked = new Set(local.map(id => song(id)).filter(s => s && s.apple && s.identity).map(s => s.identity.catalog));
 const likedHere = it => { const s = it.sid ? song(it.sid) : null; return !!(s && s.identity && liked.has(s.identity.catalog)); };
 const st = likedState(r), sources = [...sourcesFor(st.filter), ...(spotifyLibraryAddon() ? ['spotify'] : [])];
 if (sources.length === 1) {
  // A Spotify song can't be liked in Banana, so with only Spotify the tip about the heart would point nowhere.
  const spotify = !local.length && !Lib.data?.songs?.length && canProviderSearch('spotify') && servicePlayable('spotify');
  return listPage('Liked songs', local, 'liked', {kind: 'liked', id: 'liked', title: 'Liked songs'}, spotify ? 'Spotify likes don\'t show here yet.' : 'Tap the heart on a song to keep it here.', spotify ? SEARCH_BUTTON : '');
 }
 setTint(null);
 const filter = st.filter === 'all' || sources.includes(st.filter) ? st.filter : 'all';
 const withApple = sources.includes('apple'), withSc = sources.includes('soundcloud'), withSp = sources.includes('spotify');
 const inLibrary = filter === 'apple' && likedLibraryOn(r);
 if (withApple && !inLibrary) ensureLiked(filter);
 const metaFor = n => plural(n, 'song', 'songs') + (n ? ' · ' + fmtTotal(totalMs(local)) : '');
 const localTable = (label) => trackTable(local, {key: 'liked:pc', ids: local, src: {kind: 'liked', id: 'liked', title: 'Liked songs'}}, {label, counted: filter === 'pc'});
 const localActs = (group) => group
  ? '<button class="linkbtn" data-act="playCtx" data-ctx="liked:pc" data-fk="liked:g:pc:play">Play all</button><button class="linkbtn" data-act="shuffleCtx" data-ctx="liked:pc" data-fk="liked:g:pc:shuffle">Shuffle</button>'
  : '<button class="btn primary" data-act="playCtx" data-ctx="liked:pc" data-fk="liked:top:play">' + icon('play') + 'Play all</button><button class="btn ghost" data-act="shuffleCtx" data-ctx="liked:pc" data-fk="liked:top:shuffle">' + icon('shuffle') + 'Shuffle</button>';
 let meta = '', acts = '', body = '', lists = '';
 if (filter === 'pc') {
  if (local.length) { acts = localActs(false); meta = metaFor(local.length); body = localTable('Liked songs on this PC'); }
  else body = '<div class="empty"><p>' + esc('Tap the heart on a song to keep it here.') + '</p></div>';
 } else if (inLibrary) {
  meta = likedLibraryMeta();
  body = appleLibraryBody(LIBRARY_SONGS);
  acts = appleListActionButtons(colOf('librarySongs'), false, L.librarySongs);
 } else if (filter === 'spotify') {
  body = spotifyLikesBody(true);
  meta = spotifyLikesMeta();
  acts = spotifyLikesActs();
 } else if (filter === 'soundcloud') {
  body = scLikesBody(true);
  meta = scLikesMeta();
  acts = scLikesActs();
 } else if (filter === 'apple') {
  const info = favoritesInfo(), count = appleFavoritesMeta();
  meta = count && L.favorites + ' · ' + count;
  const topActs = appleListActionButtons(info.entry, false);
  if (topActs) acts = topActs;
  body = appleFavoritesBody();
 } else {
  const ctxTable = local.length ? localTable('On this PC liked songs') : '';
  const pcActs = local.length ? localActs(true) : '';
  const favActs = withApple ? appleListActionButtons(favoritesInfo().entry, true) : '';
  const scBody = withSc ? scLikesBody() : '', scActs = withSc ? scLikesActs(true) : '';
  const spBody = withSp ? spotifyLikesBody() : '', spActs = withSp ? spotifyLikesActs(true) : '';
  // With no music on this PC its empty heading would only push the other sources down.
  const pcShown = local.length || Lib.data?.songs?.length;
  body = (pcShown ? '<section class="likesrc" aria-labelledby="like-pc"><div class="sechead"><h2 id="like-pc">' + esc(L.sources.pc) + '</h2>' + (pcActs ? '<span class="groupacts">' + pcActs + '</span>' : '') + '</div>' + (local.length ? ctxTable : '<p class="scmsg">' + esc(L.localEmpty) + '</p>') + '</section>' : '') +
   (withApple ? '<section class="likesrc" aria-labelledby="like-apple"><div class="sechead"><h2 id="like-apple">' + esc(L.sources.apple) + '<span class="srcsub">' + esc(L.favoritesNote) + '</span></h2>' + (favActs ? '<span class="groupacts">' + favActs + '</span>' : '') + '</div>' + appleFavoritesBody(likedHere) + '</section>' : '') +
   (withSc ? '<section class="likesrc" aria-labelledby="like-sc"><div class="sechead"><h2 id="like-sc">' + esc(L.sources.soundcloud) + '</h2>' + (scActs ? '<span class="groupacts">' + scActs + '</span>' : '') + '</div>' + scBody + '</section>' : '') +
   (withSp ? '<section class="likesrc" aria-labelledby="like-sp"><div class="sechead"><h2 id="like-sp">' + esc(L.sources.spotify) + '</h2>' + (spActs ? '<span class="groupacts">' + spActs + '</span>' : '') + '</div>' + spBody + '</section>' : '');
 }
 if (filter === 'apple' && viewOn('librarySongs')) lists = likedListHtml(inLibrary ? 'library' : 'favorites');
 return '<div class="pagehead"><div><div class="titleline"><h1>Liked songs</h1>' + likedFilterHtml(filter, sources) + '</div>' + (meta ? '<div class="meta">' + esc(meta) + '</div>' : '') + '</div>' + (acts ? '<div class="acts">' + acts + '</div>' : '') + '</div>' + lists + body;
}
