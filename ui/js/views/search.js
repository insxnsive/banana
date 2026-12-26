import {A, L, live, send} from '../host.js';
import {fmt, plural} from '../logic/util.js';
import {cardsPerRow, cleanPlayFrom, normalize, search} from '../logic/searchRanking.js';
import {appleText, canSuggest, fieldTag, fold, localGenres, lyricHolds, lyricText, parseSearchQuery, removeFieldTag, suggestions} from '../logic/searchDiscovery.js';
import {PILLS, emptyPills, offersPill, pillTags, pillValues} from '../logic/searchPills.js';
import {sources} from '../logic/searchSources.js';
import {go, route, setRoute} from '../router.js';
import {Lib, addonSong, albumTitle, artist, artistName, artistSongs, song, songFromMeta, store} from '../state.js';
import {artBroken, artHtml, avatarSrc, coverTint, songCover} from '../ui/art.js';
import {$, $$, esc} from '../ui/dom.js';
import {MARK_SMALL, icon} from '../ui/icons.js';
import {creditSegments} from '../logic/artistCredits.js';
import {dateYear} from '../logic/trackDates.js';
import {albumLinkHtml, appleCredits, artistLinkHtml, localCredit, scOwnerHtml} from '../ui/links.js';
import {pacer} from '../logic/pace.js';
import {closeMenu, openMenu} from '../ui/menu.js';
import {renderView} from './index.js';
import {ctxs, heartBtn, likeableSong, overflowBtn, setTint, yearOf} from './shared.js';
import {activeSearchProviderSources, canCatalogSearch, canProviderBrowse, canProviderSearch, evictProviderSearchSongs, providerSearchCatalog, providerSearchStatusHtml, providerSearchTracks, resetProviderSearch, retryProviderSearch, scSearchId, scheduleProviderSearch, searchAddonNeed, searchSignedOut, signedOutSearchSources, sourceInfo, stoppedSearchAddon} from '../addons.js';
import {looksLikeSoundCloud, linkPanel, resetLink, scArtistFromTrack, scBusy} from '../soundcloud.js';
import {AB, actCollection, colOf, openList, reg, requestCatalog, viewOn} from '../appleBrowse.js';
import {purgeLeftSongs} from '../browse/collections.js';
import {clipQuery} from '../logic/appleWire.js';
import {appleArtistOf, ensureAppleArtist} from '../appleArtist.js';
import {appleConnected, appleSearch, appleSearchHtml, appleStarting, searchOf} from '../apple.js';
import {appleGenreBrowseHtml} from './appleBrowse.js';
import {SEARCH_LINES} from '../logic/appleText.js';
import {appleNeverUsed, noServiceSearchHtml} from './connectMusic.js';

const tabs = ['all','songs','artists','playlists','albums'];
const cap = s => s[0].toUpperCase() + s.slice(1);
const sourceName = id => sources.find(x => x.id === id)?.name || 'All sources';
/* An add-on is asked for the ordinary text and for the title: and artist: values, which every service can find songs by.
   Its answer is then filtered here like the songs of any other source. */
const PROVIDER_FIELDS = ['artist', 'title'];
function providerText(q) {
 const p = parseSearchQuery(q);
 if (p.lyrics) return '';
 return [p.freeText, ...p.fields.filter(t => PROVIDER_FIELDS.includes(t.field)).map(t => t.value)].filter(Boolean).join(' ');
}
// The stacked layers mark of "All sources" in the source list (ALL_ICON in the design board).
const ALL_ICON = 'M12 2 2 7l10 5 10-5-10-5zM2 12l10 5 10-5-2.2-1.1L12 14.8 4.2 10.9zM2 17l10 5 10-5-2.2-1.1L12 19.8 4.2 15.9z';
const logo = (id, size = 15) => {
 const path = id === 'all' ? ALL_ICON : sources.find(x => x.id === id)?.logo;
 return path ? `<svg viewBox="0 0 24 24" width="${size}" height="${size}" fill="currentColor" aria-hidden="true"><path d="${path}"/></svg>` : '';
};
/* The services an item is on. A song's logos are in play order: with more than one, the first (the one it plays from) is
   brighter than the rest. Screen readers hear the services by name. */
const logos = (x, size = 12, icons) => {
 const ids = x.srcs || [x.src];
 if (!ids.length || !ids.every(id => sources.some(s => s.id === id))) return '';
 const merged = x.kind === 'song' && ids.length > 1;
 const spoken = id => id === 'local' ? 'this computer' : sourceName(id);
 const label = merged ? 'Plays from ' + spoken(ids[0]) + '. Also on ' + ids.slice(1).map(spoken).join(', ') : ids.map(sourceName).join(', ');
 return `<span class="findLogos${merged ? ' lead' : ''}" role="${icons ? 'group' : 'img'}" aria-label="${esc(label)}">${icons || ids.map(id => logo(id, size)).join('')}</span>`;
};
export const playFrom = () => cleanPlayFrom(store.settings.playFrom);
export function searchCols() {
 const v = $('#view');
 return v?.clientWidth ? cardsPerRow(v.clientWidth - 2 * parseFloat(getComputedStyle(v).paddingLeft || 40)) : 1;
}
let source = 'all', tab = 'all', recent = [], last = '', rememberTimer;
export const allowsApple = () => source==='all' || source==='apple';
const allowsLocal = () => source==='all' || source==='local';
/* The host takes at most 256 bytes of search text. */
function clipBytes(text) {
 let term = text.slice(0, 256);
 while (new TextEncoder().encode(term).length > 256) term = term.slice(0, -1);
 return term;
}
let sourceVersion = 0;
export let searchTimer = 0;

function recentHtml() {
 if (!recent.length) return '';
 const items = recent.map(t => {
  const id = esc(t);
  return '<span class="findRecentItem"><button class="findRecentChip" data-act="findRecent" data-id="' + id + '" data-fk="find-recent:' + id + '"><span aria-hidden="true">◷</span>' + esc(t) + '</button><button class="findRecentRemove" data-act="findRecentRemove" data-id="' + id + '" data-fk="find-recent-remove:' + id + '" aria-label="Remove ' + esc(t) + ' from recent searches" title="Remove">' + icon('x', 2) + '</button></span>';
 }).join('');
 return '<section class="findRecentSec" aria-labelledby="recentHeading"><div class="findRecentHead"><h2 id="recentHeading">Recent searches</h2><button class="linkbtn" data-act="findRecentClear" data-fk="find-recent-clear" aria-label="Clear all recent searches">Clear all</button></div><div class="findRecent">' + items + '</div></section>';
}

/* A song's length in seconds, for telling the same song from two sources apart (see sameSong). Neither Apple Music search
   results nor local files reach the page with an ISRC today, so they merge on title, artist and length. A song with no
   known length never merges on title alone. */
const lenOf = s => s && s.durationMs > 0 ? s.durationMs / 1000 : null;
/* Registers a transient add-on search song in Lib.songs so standard search rows, top cards and playback helpers
   can read its metadata without leaking into the local library. Stale entries are evicted when results change. */
function providerSearchSong(providerSrc, track) {
 if (providerSrc === 'soundcloud') {
  const id = scSearchId(track.link);
  const s = Lib.songs.get(id) || {id, transient: true};
  Object.assign(s, {
   transient: true,
   providerSearch: true,
   providerSource: 'soundcloud',
   title: track.title,
   artistName: track.artist,
   albumName: track.album || '',
   durationMs: track.durationMs || 0,
   identity: {soundCloud: track.link},
   art: track.art,
   sc: {link: track.link, sound: null}
  });
  Lib.songs.set(id, s);
  return s;
 }
 // A song only the add-on can play keeps one page id per identity, so its row, its queue entry and the player share it.
 if (track.identity?.addon) {
  const s = Lib.songs.get(songFromMeta(track));
  if (track.credits?.length) s.addonArtists = track.credits;
  if (track.art) s.art = track.art;
  return s;
 }
 const id = 'provider.search.' + providerSrc + '.' + track.idKey;
 const s = Lib.songs.get(id) || {id, transient: true};
 Object.assign(s, {
  transient: true,
  providerSearch: true,
  providerSource: providerSrc,
  service: providerSrc,
  serviceId: track.serviceId || null,
  title: track.title,
  artistName: track.artist,
  albumName: track.album || '',
  durationMs: track.durationMs || 0,
  identity: track.identity || null,
  art: null
 });
 Lib.songs.set(id, s);
 return s;
}

function activeProviderSourcesFor(filter) {
 if (filter === 'all') return activeSearchProviderSources();
 return canProviderSearch(filter) ? [filter] : [];
}

/* A row from an answer to earlier text stays only when every word now typed is still in it. */
function stillMatches(q, ...texts) {
 const have = ' ' + fold(texts.filter(Boolean).join(' '));
 return fold(appleText(q)).split(' ').every(word => have.includes(' ' + word));
}

/* Songs of earlier answers go once the results that replace them are on screen: until then a row can still play. */
let keptSongs = null;
export function evictLeftSongs() {
 purgeLeftSongs();
 if (keptSongs) evictProviderSearchSongs(null, keptSongs);
 keptSongs = null;
 if (route.name !== 'search') pcRows = null;
}
/* The lines found for what is typed. An answer to the start of the text stays on screen until the next one arrives. */
function lyricHits(q) {
 const want = clipBytes(lyricText(q));
 if (!want) return null;
 // Answers are kept by their text, so going Back to a search shows its songs again.
 const own = L.lyricsAnswers?.get(want);
 return own ? own.hits : L.lyrics && want.startsWith(L.lyrics.text) ? L.lyrics.hits : null;
}
/* Shown while lyrics are still being read for this text, and for a lyrics: search until its first answer. */
function lyricStatus(q) {
 const want = lyricText(q);
 if (!want || !live || !allowsLocal()) return '';
 const answer = L.lyricsAnswers?.get(clipBytes(want));
 const waiting = answer ? !answer.done : parseSearchQuery(q).lyrics;
 return waiting ? '<p class="scmsg" role="status">Searching lyrics on this PC…</p>' : '';
}
/* The text whose lyric search the typing timer is about to send. */
let lyricsDue = '';
/* Going Back to a search that another one replaced before its songs were all read asks for it again. */
function resumeLyrics(q) {
 const line = clipBytes(lyricText(q));
 if (!line || !live || line === lyricsDue || L.lyricsAsked?.text === line || L.lyricsAnswers?.get(line)?.done) return;
 L.lyricsAsked = {id: send('lyricsSearch', {query: line}), text: line};
}
/* The songs on this PC as rows of the catalog, and what they and their albums say of an artist or album. The page is drawn again
   for every answer that comes in, and all of this is the same each time. It is made anew for another library or play count, and
   let go when the listener leaves the search. The rows are shared between drawings, so nothing changes them. */
let pcRows = null;
const pcSong = s => !!s && !s.apple && !s.sc && !s.service && !s.unplayable;
const playsOf = s => Math.min(30, Math.max(0, Number(store.songPlays[s.id]) || 0));
function pcRow(s) {
 const al = Lib.albums.get(s.albumId);
 return {id:s.id, title:s.title, artist:artistName(s), albumArtist:s.performer ? artist(s.artistId)?.name : '', album:albumTitle(s), time:fmt(s.durationMs), len:lenOf(s), src:'local', pop:playsOf(s),
  genre:al && typeof al.genre === 'string' ? al.genre.trim() : '', year:al ? yearOf(al) : ''};
}
function localRows() {
 const plays = Object.values(store.songPlays).reduce((n, x) => n + (Number(x) || 0), 0);
 if (pcRows && pcRows.data === Lib.data && pcRows.counts === store.songPlays && pcRows.plays === plays) return pcRows;
 const rows = [], popularity = new Map(), artistGenres = new Map();
 for (const al of Lib.albums.values()) {
  if (!al.artistId || typeof al.genre !== 'string' || !al.genre.trim()) continue;
  if (!artistGenres.has(al.artistId)) artistGenres.set(al.artistId, new Set());
  artistGenres.get(al.artistId).add(al.genre.trim());
 }
 for (const s of Lib.songs.values()) {
  if (s.transient || !pcSong(s)) continue;
  const pop = playsOf(s);
  for (const k of ['artist:'+s.artistId,'album:'+s.albumId]) popularity.set(k, Math.max(popularity.get(k)||0,pop));
  rows.push(pcRow(s));
 }
 return pcRows = {data: Lib.data, counts: store.songPlays, plays, rows, popularity, artistGenres};
}
/* The songs the host found for this text that are not in the library. */
const foundOutside = q => [...new Set(L.term === q ? L.results : [])].map(song).filter(s => pcSong(s) && s.transient);
/* What the host's answers put on the page for the text in the field, to tell whether a new one changes anything. */
export function hostAnswers() {
 const q = (route.q || '').trim();
 return JSON.stringify([foundOutside(q).map(s => s.id), lyricStatus(q), [...(lyricHits(q) || [])]]);
}
function catalog(q) {
 const {rows, popularity, artistGenres} = localRows(), lyrics = lyricHits(q);
 const songs = [...rows, ...foundOutside(q).map(pcRow)], albums = [], artists = [], playlists = [];
 if (lyrics?.size) songs.forEach((s, i) => { if (lyrics.has(s.id)) songs[i] = {...s, lyric: lyrics.get(s.id)}; });
 const genresOf = songIds => [...new Set((songIds || []).map(id => { const s = song(id); const al = s && Lib.albums.get(s.albumId); return al && typeof al.genre === 'string' ? al.genre.trim() : ''; }).filter(Boolean))];
 for (const a of Lib.albums.values()) albums.push({...a, artist:artistName(a), year:yearOf(a), src:'local', pop:popularity.get('album:'+a.id)||0});
 for (const a of Lib.artists.values()) artists.push({...a, srcs:['local'], pop:popularity.get('artist:'+a.id)||0, genres:[...(artistGenres.get(a.id) || [])]});
 for (const p of Lib.playlists.values()) playlists.push({...p, name:p.title, songs:p.songIds, total:p.songIds.length, genres:genresOf(p.songIds), src:'library', pop:6});
 const data = {songs, albums, artists, playlists};
 const providerTerm = providerText(q);
 const keepProviderIds = new Set();
 if (providerTerm) {
  for (const providerSrc of activeProviderSourcesFor(source)) {
   const tracks = providerSearchTracks(providerSrc, providerTerm);
   tracks.forEach((track, i) => {
    const s = providerSearchSong(providerSrc, track);
    keepProviderIds.add(s.id);
    if (track.stale && !stillMatches(q, track.title, track.artist, track.album)) return;
    const pop = Math.max(0, 30 - 2 * i);
    songs.push({
     id: s.id,
     title: s.title,
     artist: s.artistName,
     album: s.albumName,
     time: s.durationMs ? fmt(s.durationMs) : '',
     len: lenOf(s),
     src: providerSrc,
     pop,
     year: dateYear(track.date),
     yearUploaded: !!track.date?.uploaded,
     // Only the answer to the text on screen may show songs that do not name it.
     providerMatch: !track.stale
    });
   });
  }
 }
 keptSongs = keepProviderIds;
 const appleTerm = clipQuery(appleText(q));
 if (!allowsApple() || !viewOn('search')) {
  loadedAppleArtists(data, q);
  return withProviderCards(data, providerTerm, q);
 }
 const localArtists = new Map(artists.map(x=>[normalize(x.name),x]));
 const seen = new Set();
 function add(it,index,mine=false) {
  const kind = it.kind === 'song' ? 'song' : it.ref?.kind;
  const catalogId = kind === 'song' ? it.track.identity.catalog : it.catalogId || it.ref?.id;
  if (!catalogId || seen.has(kind+':'+catalogId)) return;
  seen.add(kind+':'+catalogId);
  // Apple's shelf order is a safe relevance proxy: earlier items rank higher. No popularity is invented.
  const pop = Math.max(0,30-2*index);
  if (kind === 'song') {
   const s = song(it.sid);
   if (s && it.availability === 'playable') songs.push({id:it.sid,lyric:lyricText(q) && lyricHolds(q,it.lyric) ? it.lyric : undefined,title:s.title,artist:artistName(s),album:albumTitle(s),time:fmt(s.durationMs),len:lenOf(s),src:'apple',pop,year:it.year || ''});
   return;
  }
  const base = {id:'apple:'+kind+':'+catalogId,ref:it.ref,art:it.art,artToken:it.artToken,src:'apple',pop,catalogId};
  if (kind === 'artist') {
   const key = normalize(it.title), local = key && localArtists.get(key);
   const artist = {name:it.title,...base,catalogId,srcs:['apple']};
   if (local) {
    localArtists.delete(key);
    Object.assign(local,artist,{localId:local.id,srcs:['apple','local'],pop:Math.max(pop,local.pop)});
   } else artists.push(artist);
  } else if (kind === 'album') albums.push({...base,title:it.title,artist:it.subtitle || '',year:it.year || '',genre:it.genre || ''});
  else if (kind === 'playlist') playlists.push({...base,name:it.title,owner:it.subtitle || 'Apple Music',total:it.trackCount,songs:[],genre:it.genre || '',src:mine?'library':'apple',pop:mine?6:pop});
 }
 for (const item of colOf('libraryPlaylists')?.items || []) if (item.ref?.kind==='playlist') add(item,0,true);
 const answer = colOf('search'), older = answer?.query !== appleTerm || answer?.state !== 'done';
 if (appleTerm) for (const shelf of answer?.items || []) shelf.items.forEach((item,i)=>{
  if (older && !stillMatches(q, item.title, item.subtitle, item.track?.title, item.track?.artist, item.track?.album, item.lyric)) return;
  add(item,i);
 });
 return withProviderCards(data, providerTerm, q);
}

/* The uploaders of the SoundCloud songs found, for add-ons without `catalogSearch` and for names its answer did not have.
   A song's link gives its uploader's profile. A name joins an Apple Music or local artist only when it is exactly the
   same, and makes a card of its own only when it is exactly the text searched. Of several profiles with one name, the one
   whose song the add-on ranks first is taken. */
function addUploaders(data, providerTerm, q) {
 const byName = new Map();
 for (const a of data.artists) {
  const key = normalize(a.name);
  if (key && !byName.has(key)) byName.set(key, a);
 }
 const wanted = normalize(providerTerm);
 providerSearchTracks('soundcloud', providerTerm).forEach((track, i) => {
  if (track.stale && !stillMatches(q, track.title, track.artist, track.album)) return;
  const key = normalize(track.artist), ref = key && scArtistFromTrack(track.link);
  if (!ref) return;
  let artist = byName.get(key);
  if (artist) {
   if (artist.srcs.includes('soundcloud')) return;
   artist.srcs = [...artist.srcs, 'soundcloud'];
   artist.scRef = ref;
  } else {
   if (key !== wanted) return;
   artist = {id: 'sc:artist:' + ref, name: track.artist, srcs: ['soundcloud'], src: 'soundcloud', pop: Math.max(0, 30 - 2 * i),
    scOnly: true, scRef: ref, art: null, genres: []};
   data.artists.push(artist);
   byName.set(key, artist);
  }
  // The artist comes with its songs, so keep the top song in the list when the artist takes over as the top result.
  data.songsStay = true;
 });
}

/* With SoundCloud picked as the source, Apple Music is not asked. An artist it already answered with for this text still
   joins the same SoundCloud name, so the card keeps its other service when the source is narrowed. */
function loadedAppleArtists(data, q) {
 const answer = colOf('search');
 if (source !== 'soundcloud' || !viewOn('search') || answer?.query !== clipQuery(appleText(q))) return;
 const names = new Set(data.artists.map(a => normalize(a.name)));
 const uploaders = new Set(providerSearchTracks('soundcloud', providerText(q)).map(t => normalize(t.artist)));
 for (const shelf of answer?.items || []) for (const it of shelf.items) {
  const key = it.ref?.kind === 'artist' && normalize(it.title);
  if (!key || names.has(key) || !uploaders.has(key)) continue;
  names.add(key);
  data.artists.push({id: 'apple:artist:' + it.catalogId, name: it.title, ref: it.ref, art: it.art, artToken: it.artToken,
   src: 'apple', srcs: ['apple'], catalogId: it.catalogId, pop: 20});
 }
}

/* SoundCloud artists, albums and playlists from an add-on with `catalogSearch`. They are scored by the same rules as every
   other card. The first SoundCloud profile whose name is exactly that of an Apple Music or local artist in the results
   joins it: the card names both services and opens the Apple Music or local page. Every other profile is its own card,
   told apart by its address, since SoundCloud has many profiles with one name. Its card, and an album's or playlist's,
   opens Banana's SoundCloud page for it, so those cards show only while the add-on can serve that page (`browse`). The
   add-on's order stands in for popularity, as Apple's shelf order does.
   They land after the songs, so the page keeps still for them: their cards follow the others in each section (see `scOnly`
   in searchRanking.js), a joined artist keeps its place, and `songsStay` keeps the top song in the Songs list too, so no
   song row moves when an artist takes over as the top result. */
function withProviderCards(data, providerTerm, q) {
 if (!providerTerm || !activeProviderSourcesFor(source).includes('soundcloud')) return data;
 const pages = canProviderBrowse('soundcloud'), found = providerSearchCatalog('soundcloud', providerTerm);
 data.songsStay = pages && canCatalogSearch('soundcloud');
 const byName = new Map();
 for (const a of data.artists) {
  const key = normalize(a.name);
  if (key && !byName.has(key)) byName.set(key, a);
 }
 const profiles = new Set();
 const keep = (...texts) => !found.stale || stillMatches(q, ...texts);
 found.artists.forEach((a, i) => {
  if (!keep(a.name)) return;
  if (profiles.has(a.permalink)) return;
  profiles.add(a.permalink);
  const pop = Math.max(0, 30 - 2 * i), joined = byName.get(normalize(a.name));
  if (joined && !joined.srcs.includes('soundcloud')) {
   joined.srcs = [...joined.srcs, 'soundcloud'];
   joined.scRef = a.permalink;
   return;
  }
  if (!pages) return;
  data.artists.push({id: 'sc:artist:' + a.permalink, name: a.name, srcs: ['soundcloud'], src: 'soundcloud', pop, scOnly: true,
   scRef: a.permalink, art: a.art || null, genres: []});
 });
 if (!pages) return data;
 addUploaders(data, providerTerm, q);
 found.collections.forEach((c, i) => {
  if (!keep(c.title, c.artist)) return;
  const pop = Math.max(0, 30 - 2 * i);
  const base = {id: 'sc:collection:' + c.permalink, src: 'soundcloud', pop, scOnly: true, scRef: c.permalink, art: c.art || null};
  if (c.kind === 'playlist') data.playlists.push({...base, name: c.title, owner: c.artist, total: c.total, songs: [], genre: ''});
  else data.albums.push({...base, title: c.title, artist: c.artist, year: c.year, genre: ''});
 });
 return data;
}

/* Apple Music follows the typing at the pace of logic/pace.js. */
const catalogPace = pacer(term => {
 if (allowsApple() && viewOn('search') && route.name==='search' && clipQuery(appleText(route.q))===term) requestCatalog(term);
});
function cancelCatalog() {
 catalogPace.cancel();
}
export const searchSource = () => source;
export const PLACEHOLDER = 'Search songs, artists, albums, playlists';
/* The source pill at the start of the search field: all four logos overlapping for All sources, or the picked source's logo
   and name. It names the filter for screen readers, and the field's placeholder follows it. */
export function sourcePillHtml(id = source) {
 const dots = (id === 'all' ? sources.map(s => s.id) : [id]).map(s => '<span class="srcdot">' + logo(s, 13) + '</span>').join('');
 return '<span class="srcdots">' + dots + '</span>' + (id === 'all' ? '' : '<span class="srcname">' + esc(sourceName(id)) + '</span>') + icon('down', 2).replace('<svg', '<svg class="srcchev"');
}
export function renderSourcePill() {
 const pill = $('#qSource'), q = $('#q');
 if (pill) {
  pill.innerHTML = sourcePillHtml();
  pill.setAttribute('aria-label', 'Search in: ' + sourceName(source));
  pill.dataset.source = source;
 }
 if (q) q.placeholder = source === 'all' ? PLACEHOLDER : 'Search ' + sourceName(source);
}
// The source picked in the field stays while a new query is typed; only the result type tab goes back to All.
export function selectSource(id) {
 if (!['all', ...sources.map(s => s.id)].includes(id)) return;
 if (id!==source) {
  source=id;
  sourceVersion++;
  catalogPace.reset();
  resetProviderSearch();
 }
 renderSourcePill();
 if (route.name==='search') renderView({keepFocus:true});
 $('#qSource')?.focus();
}
function scheduleCatalog(q) {
 const term = clipQuery(appleText(q));
 if (colOf('search')?.state!=='loading') catalogPace.settled();
 if (!allowsApple() || !term || !viewOn('search') || looksLikeSoundCloud(q) || colOf('search')?.query===term) return cancelCatalog();
 catalogPace.push(term);
}
function catalogStatus(q) {
 const term = clipQuery(appleText(q));
 if (!term) return '';
 const entry = colOf('search');
 if (catalogPace.pending || entry?.state==='loading') return '<p class="scmsg" role="status">Searching Apple Music…</p>';
 if (entry?.query!==term || entry.state!=='failed' || ['stale','invalidRequest'].includes(entry.error)) return '';
 if (['expired','notConnected','unavailable'].includes(entry.error)) return '<p class="scmsg">Apple Music is disconnected. <button data-act="appleSettings">Open Settings</button></p>';
 return '<p class="scmsg" role="status">Could not reach Apple Music. <button data-act="findRetry">Retry</button></p>';
}

function picture(x) {
 if (Array.isArray(x.art)) return artHtml({cover:[({bust:'avatar',diag:'slope',sun:'sunset'})[x.art[0]] || x.art[0], ...x.art.slice(1)]});
 if (x.kind === 'song') {
  const s = song(x.id);
  if ((s?.providerSearch || addonSong(s)) && (!s.art || artBroken(s.art))) {
   const mark = logo(s.providerSource || s.service || 'soundcloud', 24);
   if (mark) return '<span class="art scArtFallback" aria-hidden="true">' + mark + '</span>';
  }
  return artHtml(songCover(x.id));
 }
 if (x.ref) return artHtml({art:x.art,token:x.artToken,cover:x.kind==='artist'?['avatar','#332B29','#AB7852','#63463C']:null});
 // A SoundCloud artist, album or playlist: its picture once the host has it, the SoundCloud mark until then.
 if (x.scOnly) return x.art ? artHtml({art: x.art}) : '<span class="art scArtFallback" aria-hidden="true">' + logo('soundcloud', 24) + '</span>';
 if (x.kind === 'artist') return artHtml(avatarSrc(x));
 if (x.kind !== 'playlist') return artHtml(x);
 const tiles = Array.isArray(x.cover?.[0]) ? x.cover.map(art => picture({art})) : x.songs.slice(0,4).map(id => artHtml(songCover(id)));
 return tiles.length ? '<span class="findTiles">' + Array.from({length:4}, (_,i) => tiles[i % tiles.length]).join('') + '</span>' : artHtml(x);
}
function subtitle(x, top) {
 if (x.kind === 'artist') return top ? x.srcs.map(sourceName).join(', ') : 'Artist';
 if (x.kind === 'playlist') return [x.src === 'library' ? 'Your playlist' : x.owner ? 'By ' + x.owner : '', x.total != null ? plural(x.total,'song','songs') : 'Playlist'].filter(Boolean).join(' · ');
 return [x.artist,x.year].filter(Boolean).join(' · ');
}
function action(x, play) {
 const local = x.localId && source==='local';
 const id = esc(local?x.localId:x.id), key = `data-fk="find-${x.kind}-${id}-${play}"`;
 if (x.kind === 'song') {
  return `${key} data-act="playTop" data-ctx="search" data-id="${id}"`;
 }
 // Banana's SoundCloud artist and album pages show and play them.
 if (x.scOnly) return `${key} data-act="go" data-route="${x.kind === 'artist' ? 'scArtist' : 'scCollection'}" data-id="${esc(x.scRef)}"`;
 if (x.ref && !local) {
  if (x.kind==='artist' && !play) return `${key} data-act="go" data-route="appleArtist" data-id="${esc(x.catalogId)}"`;
  return `${key} data-act="${play?'findPlay':'findOpen'}" data-ai="${reg(x)}"`;
 }
 if (!play) return `${key} data-act="go" data-route="${x.kind}" data-id="${id}"`;
 if (x.kind === 'artist') {
  ctxs.set('searchArtist',{ids:artistSongs(local?x.localId:x.id).map(s => s.id), src:{kind:'artist',id:local?x.localId:x.id,title:x.name}});
  return `${key} data-act="playCtx" data-ctx="searchArtist"`;
 }
 return `${key} data-act="play${cap(x.kind)}" data-id="${id}"`;
}
/* Converts a #rrggbb or rgb(r, g, b) accent color into the 34% alpha glow used by .findTop. */
function glowColor(accent) {
 if (typeof accent !== 'string') return '';
 const s = accent.trim();
 if (/^#[0-9a-f]{6}$/i.test(s)) return s + '57';
 const rgb = /^rgb\(\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*\)$/i.exec(s);
 if (rgb) return `rgba(${rgb[1]}, ${rgb[2]}, ${rgb[3]}, 0.34)`;
 return '';
}
function topAccentSource(x) {
 if (x.kind === 'playlist') {
  const firstCover = Array.isArray(x.cover) ? x.cover[0] : x.cover;
  if (firstCover) return {cover: firstCover};
  const firstSong = x.songs?.[0];
  return firstSong ? songCover(firstSong) : {art: x.art, cover: x.cover};
 }
 if (Array.isArray(x.art)) return {cover: x.art};
 if (x.kind === 'artist') return Array.isArray(x.avatar) ? avatarSrc(x) : {art: x.art, cover: x.cover};
 if (x.kind === 'song') return x.art ? {art: x.art, cover: x.cover || songCover(x.id).cover} : songCover(x.id);
 return {art: x.art, cover: x.cover};
}
/* The color the top card glows in until its own picture has loaded. */
function topAccent(x) {
 const src = topAccentSource(x), cover = src?.cover;
 const sampled = coverTint({art: src?.art});
 return (typeof sampled === 'string' && (/^#[0-9a-f]{6}$/i.test(sampled) || /^rgb\(/i.test(sampled)))
  ? sampled
  : (Array.isArray(cover) && typeof cover[2] === 'string' && /^#[0-9a-f]{6}$/i.test(cover[2]))
   ? cover[2]
   : (coverTint(src) || '#766243');
}
/* Applies the top result card's art-accent gradient via CSS custom property (CSP style-src 'self' safe). */
export function applySearchTopGlow(root) {
 const hero = root?.querySelector?.('.findTop');
 if (!hero) return;
 let accent = hero.dataset?.accent || '';
 const img = hero.querySelector?.('img[data-tint-src]');
 const imgSrc = img?.getAttribute?.('src');
 if (imgSrc) {
  const liveTint = coverTint({art: imgSrc});
  if (liveTint) accent = liveTint;
 }
 const glow = glowColor(accent);
 if (glow) hero.style.setProperty('--glow', glow);
}
/* The More menu has something to do for every song but a result of a source Banana cannot play yet. */
const hasMenu = s => !!s && (!!s.sc || !s.providerSearch);
function card(x, top = false) {
 const rawName = x.name || x.title || '';
 const name = esc(rawName), yours = x.src === 'library';
 const match = x.hits ? 'Has ' + plural(x.hits,'matching song','matching songs') : 'Name matches';
 const topSong = top && x.kind === 'song' ? song(x.id) : null;
 // Keep artist buttons beside the card button so each has its own click and tab stop.
 const linkedLine = bylineHtml(x);
 const meta = '<span class="ellipsis">' + (linkedLine || esc(subtitle(x,top))) + '</span>';
 // An artist on SoundCloud and elsewhere gets a button per service, beside the card button like a song's artist.
 const services = x.kind === 'artist' && x.scRef && x.srcs.length > 1;
 const line = '<span class="findMeta">' + (top ? '<b>'+cap(x.kind)+'</b>' : '') + (services ? artistServices(x, meta, top ? 13 : 12) : topSong ? songByline(x, topSong, true) : !top && x.kind==='artist' ? meta+logos(x) : logos(x,top?13:12)+meta) + '</span>';
 const split = !!(topSong || services || linkedLine);
 const found = !top && x.kind==='playlist' ? '<span class="findMatch '+(yours?'own':'')+'">'+match+'</span>' : '';
 // Cards with a real working menu get the same visible overflow button as rows; local albums/artists have no menu yet.
 const canMore = x.kind === 'song' ? hasMenu(topSong) : x.kind !== 'artist' && !!x.ref || (x.kind === 'playlist' && Lib.playlists.has(x.id));
 return `<div class="findCard ${top ? 'findTop' : ''} ${x.kind}"${topSong && scBusy(topSong) ? ' aria-busy="true"' : ''}${top ? ` data-accent="${esc(topAccent(x))}"` : ''}${topSong ? ` data-song="${esc(x.id)}"${versionsAttr(x)}` : ''}${x.scOnly ? ` data-sc-ref="${esc(x.scRef)}"` : ''}>
 <button ${action(x,false)} class="findOpen"><span class="findArt">${picture(x)}${yours && !top ? '<b>Yours</b>' : ''}</span>
 <strong class="ellipsis">${name}</strong>${split ? '' : line + found}${top && x.lyricOnly ? lyricLine(x) : ''}</button>${split ? line + found : ''}
 ${topSong && likeableSong(topSong) ? heartBtn(x.id, 'findHeart') : ''}
 ${canMore ? overflowBtn(rawName, 'cardmore') : ''}
 ${(top || x.kind !== 'artist') && !x.scOnly ? `<button class="findPlay" aria-label="Play ${name}" ${action(x,true)}>${icon('play')}</button>` : ''}</div>`;
}
/* The second line of an album or playlist card when it names someone with a page: a library album's artist, or the owner of a
   SoundCloud album or playlist. Empty when the line stays plain text. */
function bylineHtml(x) {
 const link = html => html.includes('class="textlink"') ? html : '';
 if (x.kind === 'album' && x.artistId && artist(x.artistId)) return [link(artistLinkHtml(x)), esc(x.year || '')].filter(Boolean).join(' · ');
 if (!x.scOnly || (x.kind !== 'album' && x.kind !== 'playlist')) return '';
 const owner = link(scOwnerHtml((x.kind === 'album' ? x.artist : x.owner) || '', x.scRef));
 if (!owner) return '';
 return x.kind === 'album' ? [owner, esc(x.year || '')].filter(Boolean).join(' · ') : 'By ' + owner + ' · ' + esc(x.total != null ? plural(x.total,'song','songs') : 'Playlist');
}
/* The Album column of a song row. A merged row takes the link from whichever of its versions has a page for that album. */
function albumCellHtml(x) {
 for (const v of [x, ...(x.versions || [])]) {
  const s = song(v.id), html = s && albumTitle(s) === x.album ? albumLinkHtml(s) : '';
  if (html.includes('class="textlink"')) return html;
 }
 return esc(x.album);
}

// Artist navigation is independent of playback.
export function preferredArtistSource(pages) {
 return ['spotify','apple','soundcloud','local'].find(src => pages.get(src)?.id);
}

export function artistPage(src, s, canBrowse = canProviderBrowse) {
 const name = artistName(s);
 if (!name) return null;
 const local = src === 'local' ? localCredit(s) : null;
 if (local) {
  const [main, guests] = local, id = s.artistId;
  return {name:main, route:'artist', id, parts:guests ? [{text:main, id}, {text:guests, id:null}] : undefined};
 }
 if (src === 'apple' || (src === 'spotify' && canBrowse(src))) {
  const spotify = src === 'spotify';
  const credits = spotify ? s.addonArtists : appleCredits(s);
  if (!Array.isArray(credits)) return null;
  const parts = creditSegments(name, spotify ? credits.filter(c => typeof c?.id === 'string' && /^[A-Za-z0-9]{22}$/.test(c.id)) : credits);
  const first = parts.find(p => p.id);
  if (first) return {name:first.text, route:spotify ? 'spotifyArtist' : 'appleArtist', id:first.id, parts};
 }
 if (src === 'soundcloud' && canBrowse(src)) {
  const id = scArtistFromTrack(s.sc?.link);
  if (id) return {name, route:'scArtist', id};
 }
 return null;
}

function artistButton(src, page, body, cls) {
 const name = esc(page.name), id = esc(page.id);
 const menu = src === 'soundcloud' ? ` data-artist-name="${name}" data-artist-ref="${id}" data-artist-source="soundcloud"` : src === 'spotify' ? ` data-artist-name="${name}"` : '';
 const service = src === 'local' ? 'This PC' : sourceName(src);
 return `<button class="${cls}" data-act="go" data-route="${page.route}" data-id="${id}"${menu} aria-label="${name}, ${esc(service)} artist page">${body}</button>`;
}

function songByline(x, s, top = false) {
 const size = top ? 13 : 12;
 const ids = x.srcs || [x.src], pages = new Map();
 for (const v of x.versions || [x]) {
  if (pages.has(v.src)) continue;
  const page = artistPage(v.src, v.id === x.id ? s : song(v.id));
  if (page) pages.set(v.src, page);
 }
 const src = preferredArtistSource(pages);
 // The card shows a bare year, which reads as the year the song came out, so the year of an upload stays off it.
 const year = top && x.year && !x.yearUploaded ? ' · ' + esc(x.year) : '';
 if (!src) {
  const name = esc(artistName(s) || x.artist);
  const search = ids.length === 1 && s?.sc && name;
  const label = search ? `<button class="textlink" data-act="findArtist" data-id="${name}" data-artist-name="${name}" aria-label="Search for ${name}">${name}</button>` : name;
  return logos(x,size) + '<span class="ellipsis">' + label + year + '</span>';
 }
 const primary = pages.get(src);
 const names = (primary.parts || [{text:primary.name,id:primary.id}]).map(p =>
  p.id ? artistButton(src, {...primary,id:p.id,name:p.text}, esc(p.text), 'textlink') : esc(p.text)).join('');
 const icons = ids.map(id => {
  const page = pages.get(id);
  return page ? artistButton(id, page, logo(id,size), id === src ? 'artistSource preferred' : 'artistSource')
   : `<span class="artistOff" role="img" aria-label="${esc(sourceName(id))}">${logo(id,size)}</span>`;
 }).join('');
 return `<span class="artistChip"><span class="ellipsis">${names}</span>${logos(x,size,icons)}</span>` +
  (year ? '<span class="artistYear">' + year + '</span>' : '');
}
/* The line of the lyrics that holds what was typed, under a song found that way. */
const lyricLine = x => `<span class="findLyric ellipsis">“${esc(x.lyric)}”</span>`;
/* The logo buttons of an artist card, each opening that service's page of the artist. */
function artistServices(x, label, size) {
 const ids = {local: x.localId || (x.src === 'local' || x.srcs[0] === 'local' ? x.id : null), apple: x.catalogId, soundcloud: x.scRef};
 const routes = {local: 'artist', apple: 'appleArtist', soundcloud: 'scArtist'};
 const icons = x.srcs.map(src => ids[src] && (src === 'local' || canProviderBrowse(src) || src === 'apple')
  ? artistButton(src, {name: x.name, route: routes[src], id: ids[src]}, logo(src, size), 'artistSource')
  : `<span class="artistOff" role="img" aria-label="${esc(sourceName(src))}">${logo(src, size)}</span>`).join('');
 return `<span class="artistChip">${label}${logos(x, size, icons)}</span>`;
}
// A merged song names all its versions, so the row shows as playing while any of them plays (see markPlaying).
const versionsAttr = x => x.versions && x.versions.length > 1 ? ` data-versions="${esc(x.versions.map(v => v.id).join(' '))}"` : '';
function rows(list, full) {
 const head = full ? '<div class="findRow findHead"><span>#</span><span>Title</span><span class="findAlbum">Album</span><span>Time</span></div>' : '';
 return `<div class="findRows ${full?'full':''}">${head}` + list.map((x,i) => {
  const s = song(x.id);
  const acts = (likeableSong(s) ? heartBtn(x.id) : '') + (hasMenu(s) ? overflowBtn(x.title || s.title) : '');
  const line = x.lyricOnly ? lyricLine(x) : '';
  return `<div class="findRow${line ? ' lyric' : ''}"${scBusy(s) ? ' aria-busy="true"' : ''} data-song="${esc(x.id)}"${versionsAttr(x)}>
   <button class="findNum" aria-label="Play ${esc(x.title)}" ${action(x,true)}><span>${i+1}</span>${MARK_SMALL}${icon('play')}</button>
   <div class="findTrack">${picture(x)}<div><button class="ellipsis" ${action(x,false)}>${esc(x.title)}</button>
   <span class="findMeta">${songByline(x,s)}</span>${line}</div></div>
   ${full ? '<span class="findAlbum ellipsis">'+albumCellHtml(x)+'</span>' : ''}<span>${esc(x.time)}</span>
   ${acts ? '<span class="findacts">' + acts + '</span>' : ''}</div>`;
 }).join('') + '</div>';
}
/* ---------- Suggestions dropdown ----------
   Under the search field: up to four of the suggestions (the same ones, in the same order, as ever), each with its cover and
   what it is. Nothing is highlighted when it opens; the arrow keys and the pointer highlight a row, Enter or a click runs it
   like the chip it replaced. It is drawn into #qSuggest (index.html), outside the page, so it never moves the results. */
const SUGGEST_ROWS = 4;
// `offers` says this kind of search has suggestions at all, so the panel may open before the first one is found.
const sug = {rows: [], open: false, active: -1, offers: false, waiting: false, html: ''};
/* The suggestions on screen, kept while new ones wait for the results they came with (resultHold.js). */
export const suggestState = () => ({rows: sug.rows, active: sug.active, offers: sug.offers, waiting: sug.waiting});
export const setSuggestState = s => { Object.assign(sug, s); };
function suggestRows(data, list, source) {
 const pool = {song: data.songs, album: data.albums, artist: data.artists, playlist: data.playlists};
 const nameOf = (kind, x) => kind === 'song' || kind === 'album' ? x.title : kind === 'artist' ? x.name : x.name ?? x.title;
 const sourceOk = x => !x.scOnly && (source === 'all' || (x.srcs ? x.srcs.includes(source) : x.src === source));
 return list.map(s => {
  const key = fold(s.label);
  const item = (pool[s.kind] || []).find(x => (s.kind === 'playlist' ? x.src === 'library' || sourceOk(x) : sourceOk(x)) && fold(nameOf(s.kind, x)) === key);
  const kind = s.kind === 'song' ? 'Song' : s.kind === 'album' ? 'Album' : s.kind === 'artist' ? 'Artist' : 'Playlist';
  const by = s.kind === 'song' || s.kind === 'album' ? item?.artist : '';
  return {query: s.query, label: s.label, sub: by ? kind + ' · ' + by : kind, pic: item ? picture({...item, kind: s.kind}) : ''};
 });
}
const suggestShown = () => !!(sug.open && (sug.rows.length || sug.offers) && $('#q')?.value?.trim() && document.activeElement === $('#q'));
export function syncSuggest() {
 const box = $('#qSuggest'), input = $('#q');
 if (!box || !input) return;
 const show = suggestShown() && route.name === 'search';
 const wasHidden = box.hidden;
 if (!show) {
  box.hidden = true;
  box.innerHTML = sug.html = '';
 } else {
  const rows = sug.rows;
  if (sug.active >= rows.length) sug.active = -1;
  const html = (rows.length ? '' : '<div class="sgquiet" role="presentation">' + (sug.waiting ? 'Searching…' : 'No suggestions yet') + '</div>') + rows.map((r, i) => '<div class="sgrow' + (i === sug.active ? ' on' : '') + '" role="option" id="qSuggest-' + i + '" aria-selected="' + (i === sug.active) + '" data-act="findSuggest" data-id="' + esc(r.query) + '">'
   + '<span class="sgart">' + r.pic + '</span><span class="sgtext"><span class="sgtitle">' + esc(r.label) + '</span><span class="sgsub">' + esc(r.sub) + '</span></span></div>').join('');
  // Written only when it changed, so the covers do not blink on every redraw.
  if (wasHidden || html !== sug.html) box.innerHTML = sug.html = html;
  box.classList.toggle('fresh', wasHidden);
  box.hidden = false;
 }
 input.setAttribute('aria-expanded', String(show));
 if (show && sug.active >= 0) input.setAttribute('aria-activedescendant', 'qSuggest-' + sug.active);
 else input.removeAttribute('aria-activedescendant');
}
export function closeSuggest() {
 sug.open = false;
 sug.active = -1;
 syncSuggest();
}
/* The field was focused: a non-empty field offers its suggestions again. */
export function suggestFocus() {
 if (!$('#q')?.value?.trim()) return;
 sug.open = true;
 syncSuggest();
}
/* ---------- Filter pills ----------
   Artist, Year and Genre after the last tab. One value each; the results, every tab count and the other pills' menus narrow
   to it exactly as the typed field filter would, and the search field is left alone. A new search starts them all idle. */
let pills = emptyPills();
let pillMenu = '';
let pillFresh = false;
function resetPills() { pills = emptyPills(); pillMenu = ''; }
function pillArtist(data, name) {
 const key = fold(name);
 const a = (data.artists || []).find(x => !x.scOnly && fold(x.name) === key) || (data.artists || []).find(x => fold(x.name) === key);
 return a ? picture({...a, kind: 'artist'}) : '';
}
function pillMenuHtml(p, values, data) {
 const cur = pills[p.field];
 const rows = values.map((v, i) => {
  const on = fold(v.value) === fold(cur);
  const face = p.field === 'artist' ? '<span class="fav">' + (pillArtist(data, v.value) || icon('mic', 2)) + '</span>' : '';
  return '<button class="frow' + (on ? ' on' : '') + '" role="option" aria-selected="' + on + '" tabindex="-1" data-act="findPillPick" data-id="' + p.field + '" data-v="' + esc(v.value) + '" data-fk="pill-' + p.field + '-' + i + '">'
   + face + '<span class="fv">' + esc(v.value) + '</span><span class="fc">' + v.count + '</span><span class="fk">' + (on ? icon('check', 2.4) : '') + '</span></button>';
 }).join('');
 return '<div class="fmenu' + (pillFresh ? ' fresh' : '') + '" id="pillMenu-' + p.field + '" role="listbox" aria-label="' + p.menu + '">' + rows + '</div>';
}
function pillsHtml(data, q, filter, preferred, r, extra) {
 // What a pill lists comes from the results the OTHER pills leave, never its own, so a chosen value can be swapped or cleared.
 const memo = new Map();
 const without = others => {
  if (others.length === extra.length) return r;
  const key = others.map(t => t.field).join();
  if (!memo.has(key)) memo.set(key, search(data, q, filter, preferred, others));
  return memo.get(key);
 };
 const out = PILLS.map(p => {
  const cur = pills[p.field], open = pillMenu === p.field;
  let values = [];
  if (open || !cur) {
   const rf = without(pillTags(pills, p.field)), items = [...rf.songs, ...rf.albums];
   if (!cur && !offersPill(p.field, items)) return '';
   // Counting what every value matches takes a while, and only the open menu shows it.
   if (open) values = pillValues(p.field, items);
  }
  if (cur && !values.some(v => fold(v.value) === fold(cur))) values = [{value: cur, count: 0}, ...values];
  const state = 'data-act="findPill" data-id="' + p.field + '" data-fk="pill-' + p.field + '" aria-haspopup="listbox" aria-expanded="' + open + '"' + (open ? ' aria-controls="pillMenu-' + p.field + '"' : '');
  const main = cur
   ? '<span class="fpill set' + (open ? ' open' : '') + '"><button class="fval" ' + state + '>' + icon(p.icon, 2) + '<span>' + esc(cur) + '</span></button>'
     + '<button class="frm" data-act="findPillClear" data-id="' + p.field + '" data-fk="pill-' + p.field + '-clear" aria-label="' + p.remove + '">' + icon('x', 2.4) + '</button></span>'
   : '<button class="fpill' + (open ? ' open' : '') + '" ' + state + '>' + icon(p.icon, 2) + '<span class="flabel">' + p.label + '</span>' + icon('chevron', 2) + '</button>';
  return '<div class="fpillwrap">' + main + (open ? pillMenuHtml(p, values, data) : '') + '</div>';
 }).join('');
 return out ? '<div class="findPills" role="group" aria-label="Filter results"><span class="findPillDiv" aria-hidden="true"></span><div class="fpills">' + out + '</div></div>' : '';
}
/* When the tabs leave no room, the divider and the pills move under them together and the divider goes. */
let pillObserver = null;
export function syncPillRow() {
 const g = $('.findPills'), tabsEl = $('.findFilters [role=tablist]');
 if (pillObserver) pillObserver.disconnect();
 if (!g || !tabsEl) return;
 const fit = () => {
  g.removeAttribute('data-wrapped');
  if (g.getBoundingClientRect().top > tabsEl.getBoundingClientRect().top + 1) g.setAttribute('data-wrapped', '');
  // An open menu stays inside the page: it slides left only as far as it has to.
  const menu = $('.fmenu'), page = $('#view');
  if (menu && page) {
   menu.style.left = '';
   const over = menu.getBoundingClientRect().right - page.getBoundingClientRect().right;
   if (over > 0) menu.style.left = -over + 'px';
  }
 };
 fit();
 if (typeof ResizeObserver === 'function') {
  pillObserver = new ResizeObserver(fit);
  pillObserver.observe(g.parentNode);
  pillObserver.observe(tabsEl);
 }
}
function closePillMenuDom() {
 const menu = $('.fmenu');
 const field = pillMenu;
 pillMenu = '';
 if (!menu) return;
 menu.remove();
 $$('.findPills [aria-expanded="true"]').forEach(b => b.setAttribute('aria-expanded', 'false'));
 $$('.fpill.open').forEach(b => b.classList.remove('open'));
 const pillBtn = $('[data-fk="pill-' + field + '"]');
 const active = document.activeElement;
 if (pillBtn && (!active || active === document.body)) pillBtn.focus();
}
/* A click anywhere closes what is open under the field or under a pill when it lands outside of it. */
export function searchOutside(e) {
 const t = e.target;
 if (!t || typeof t.closest !== 'function') return;
 if (pillMenu && !t.closest('.fpillwrap')) closePillMenuDom();
 if (sug.open && !t.closest('.search')) closeSuggest();
}
function activeFiltersHtml(parsed) {
 if (!parsed.tags.length) return '';
 return '<div class="findActiveTags" role="group" aria-label="Active field filters"><span class="findFieldLabel">Filtering by</span>' +
  parsed.tags.map((t,i) => '<button class="findTagChip" data-act="findRemoveFilter" data-id="' + i + '" data-fk="find-tag-' + i + '" aria-label="Remove ' + esc(t.field) + ' filter ' + esc(t.value) + '">' + esc(t.field) + ': ' + esc(t.value) + ' ' + icon('x', 2) + '</button>').join('') + '</div>';
}
function localGenreHtml() {
 const genres = localGenres([...Lib.albums.values()]);
 if (!genres.length) return '';
 const chips = genres.map(g => '<button class="genrechip" data-act="findGenre" data-id="' + esc(g.name) + '" data-fk="genre-search-' + esc(g.key) + '" aria-label="Browse ' + esc(g.name) + ' in search">' + esc(g.name) + '<span>' + g.count + '</span></button>').join('');
 return '<section class="findGenreSec" aria-labelledby="findGenreHeading"><div class="findGenreHead"><h2 id="findGenreHeading">Browse by genre on this PC</h2></div><div class="genrechips" role="group" aria-label="Browse on this PC genres">' + chips + '</div></section>';
}
/* Spotify and SoundCloud are searched through their add-on (a SoundCloud link can still be pasted), and Apple Music search
   needs the connected account. Picking one of them says so instead of looking like a search that found nothing. */
function noSearchYet(id) {
 if (canProviderSearch(id)) return '';
 if (stoppedSearchAddon(id)) return 'The ' + sourceName(id) + ' add-on stopped. ';
 if (id === 'spotify' || id === 'soundcloud') {
  const need = searchAddonNeed(id);
  if (need === 'signedOut') return sourceName(id) + ' isn\'t connected. ';
  if (need === 'starting') return 'The ' + sourceName(id) + ' add-on is still starting. ';
  return need ? (need === 'off' ? 'Turn on' : 'Install') + ' the ' + sourceName(id) + ' add-on in Settings to search it. ' : 'Banana can\'t search ' + sourceName(id) + ' yet. ';
 }
 if (id === 'apple' && appleStarting()) return 'Apple Music is still starting. ';
 if (id === 'apple' && !appleConnected()) return 'Apple Music isn\'t connected. ';
 return '';
}
/* The line of an add-on that is not asked because nobody is signed in, worded and drawn like Apple Music's. */
const signedOutLine = id => '<p class="scmsg">' + esc((sourceInfo(id).label || id) + ' isn\'t connected.') + ' <button class="textlink" data-act="appleSettings">' + esc(SEARCH_LINES.openSettings) + '</button></p>';
function restartButton(id) {
 const addon = stoppedSearchAddon(id);
 return addon ? '<p><button class="btn ghost" data-act="turnOnAddon" data-addon="' + esc(addon.id) + '">Restart</button></p>' : '';
}
/* A typed album:, genre: or year: filter leaves out every add-on song that does not say. A song has a year only when its add-on
   sent a day for it (see logic/trackDates.js). */
function noSuchField(id, parsed) {
 const field = canProviderSearch(id) && parsed.fields.find(t => !PROVIDER_FIELDS.includes(t.field));
 return field ? sourceName(id) + ' songs often have no ' + field.field + ', so that filter can hide them. ' : '';
}
export function resultsHtml(q, data, cols, filter='all', selected='all', status='', preferred=playFrom()) {
 const parsed = parseSearchQuery(q);
 const extra = pillTags(pills);
 const r = search(data,q,filter,preferred,extra);
 const {top,counts} = r;
 const active = counts[selected] ? selected : 'all';
 if (selected===tab && active!==selected) tab=active;
 // A song picked here plays on its own, followed by related songs: the other results are never queued.
 ctxs.set('search',{key:'search',ids:r.songs.map(x=>x.id),src:null,solo:true});
 const songsOnly = filter !== 'all' && canProviderSearch(filter);
 // An add-on source shows the kinds it found: songs, plus artists, albums or playlists from one with catalogSearch.
 const visibleTabs = songsOnly ? tabs.filter(t => t === 'all' || t === 'songs' || counts[t] > 0) : tabs;
 const chips = visibleTabs.map(t => `<button role="tab" data-act="findTab" data-fk="tab-${t}" data-tab="${t}" aria-selected="${active===t}" tabindex="${active===t?0:-1}" ${counts[t]===0?'disabled':''}>${cap(t)}${t==='all'?'':'<span>'+counts[t]+'</span>'}</button>`).join('');
 const suggestionList = songsOnly || parsed.lyrics ? [] : suggestions(data, q, SUGGEST_ROWS, filter);
 sug.offers = !songsOnly && canSuggest(parsed);
 sug.waiting = !!status && status.includes('Searching ');
 const lit = sug.rows[sug.active]?.query;
 sug.rows = suggestRows(data, suggestionList, filter);
 sug.active = lit === undefined ? -1 : sug.rows.findIndex(x => x.query === lit);
 const header = `<h1>Results for “${esc(q)}”</h1>${activeFiltersHtml(parsed)}<div class="findFilters"><div role="tablist" aria-label="Result types">${chips}</div>${pillsHtml(data, q, filter, preferred, r, extra)}</div>`;
 const all = active === 'all';
 function section(t, items, title=cap(t)) {
  const list = all ? items.filter(x=>x!==top || (t==='songs' && data.songsStay)).slice(0,t==='songs'?4:cols) : items;
  if (!list.length) return '';
  const show = all ? `<button data-act="findTab" data-tab="${t}">Show all</button>` : '';
  const heading = all || t==='playlists' ? `<div class="findHeading"><h2>${title}</h2>${show}</div>` : '';
  return '<section>'+heading+(t==='songs' ? rows(list,!all) : `<div class="findGrid" data-cols="${cols}">${list.map(x=>card(x)).join('')}</div>`)+'</section>';
 }
 // Artists, playlists, albums. A section that only SoundCloud's late cards fill goes last, so it appears below the others
 // instead of pushing them down.
 function cardSections() {
  const late = ([, items]) => items.every(x => x===top || x.scOnly) ? 1 : 0;
  return [['artists',r.artists], ['playlists',[...r.yours,...r.others]], ['albums',r.albums]].sort((a, b) => late(a) - late(b));
 }
 let body;
 // Among all sources the line shows only once nothing was found, under the page's own answer, and only for text a service
 // could have been asked for.
 if (!top) body = status || `<div class="findEmpty"><h2>No results for “${esc(q)}”</h2>${parsed.lyrics?'No matching line was found. Try typing more of the line.':filter==='all'?'Check the spelling, or try fewer words.':'Nothing from '+sourceName(filter)+'. '+noSearchYet(filter)+noSuchField(filter,parsed)+'Try All sources.'+restartButton(filter)}${filter==='all'&&providerText(q)?signedOutSearchSources().map(signedOutLine).join(''):''}</div>`;
 else if (all) body = `<div class="findPair"><section><div class="findHeading"><h2>Top result</h2></div>${card(top,true)}</section>${section('songs',r.songs)}</div>`
  + cardSections().map(([t, items]) => section(t, items)).join('');
 else body = active==='playlists' ? section(active,r.yours,'Your playlists')+section(active,r.others,'From your services') : section(active,r[active]);
 return '<div class="find">'+header+body+(top?status:'')+'</div>';
}

export function viewSearch(query) {
 setTint('#1E3F8A','glow');
 const q = query.trim();
 if (last !== q) { tab='all'; last=q; resetPills(); }
 if (!q || looksLikeSoundCloud(q)) { sug.rows = []; sug.active = -1; sug.offers = false; }
 scheduleCatalog(q);
 if (!q) return '<div class="find">' + recentHtml() + localGenreHtml() + appleGenreBrowseHtml('h2','search') + '</div>';
 if (looksLikeSoundCloud(q)) return linkPanel(q);
 const providerTerm = providerText(q);
 const providerSources = activeProviderSourcesFor(source);
 if (providerTerm) {
  for (const src of providerSources) scheduleProviderSearch(src, providerTerm);
 }
 const appleStatus = !allowsApple() ? '' : viewOn('search') ? catalogStatus(q) : source === 'all' && appleNeverUsed() ? noServiceSearchHtml() : appleSearchHtml(q);
 const providerStatus = providerTerm
  ? providerSources.map(src => providerSearchStatusHtml(src, providerTerm, source === src)).filter(Boolean).join('')
  : '';
 resumeLyrics(q);
 // The picked source's line stands where its answer would.
 const status = [appleStatus, lyricStatus(q), providerStatus, searchSignedOut(source) ? signedOutLine(source) : ''].filter(Boolean).join('');
 return resultsHtml(q,catalog(q),searchCols(),source,tab,status);
}

function selectTab(t) {
 tab=t;
 renderView({keepFocus:true,now:true});
 $('#main').scrollTop=0;
 $('.find [aria-selected="true"]')?.focus();
}
function focusRecentAfterRemove(index) {
 const items = $$('.findRecentItem');
 const item = items[Math.min(index, items.length - 1)];
 const target = item && typeof item.querySelector === 'function' ? item.querySelector('[data-act="findRecentRemove"]') : null;
 if (target && typeof target.focus === 'function') target.focus();
 else $('#q').focus();
}
export function searchKeys(e) {
 const key = e.key, t = e.target;
 if (t?.id === 'q') {
  const n = sug.rows.length, shown = suggestShown();
  if (key === 'Escape' && shown) { e.preventDefault(); closeSuggest(); return true; }
  if ((key === 'ArrowDown' || key === 'ArrowUp') && n && $('#q').value.trim() && !e.altKey) {
   e.preventDefault();
   // A closed list opens again with nothing highlighted; an open one moves the highlight and wraps round.
   if (shown) sug.active = key === 'ArrowDown' ? (sug.active + 1) % n : sug.active <= 0 ? n - 1 : sug.active - 1;
   else sug.open = true;
   syncSuggest();
   return true;
  }
  if (key === 'Enter') {
   const q = t.value.trim();
   if (e.isComposing || e.keyCode === 229 || !q) return false;
   e.preventDefault();
   if (route.name === 'search' && shown && sug.active >= 0) {
    searchAction('findSuggest', {dataset: {id: sug.rows[sug.active].query}});
    return true;
   }
   closeSuggest();
   if (route.name !== 'search' || route.q !== q) {
    onSearchInput(t.value);
    closeSuggest();
    return true;
   }
   // Typing already started this search. Retry only sources that failed for this text.
   const term = clipQuery(appleText(q)), entry = colOf('search');
   if (allowsApple() && term) {
    if (viewOn('search')) {
     if (entry?.query === term && entry.state === 'failed') searchAction('findRetry');
    } else if (searchOf(q)?.state === 'failed') appleSearch(q);
   }
   retryProviderSearch('', providerText(q), activeProviderSourcesFor(source));
   return true;
  }
 }
 if (pillMenu && t && typeof t.closest === 'function' && t.closest('.fpillwrap') && ['ArrowDown','ArrowUp','Home','End','Escape'].includes(key)) {
  e.preventDefault();
  if (key === 'Escape') {
   const field = pillMenu;
   pillMenu = '';
   renderView({keepFocus: true, now: true});
   $('[data-fk="pill-' + field + '"]')?.focus();
   return true;
  }
  const list = $$('.fmenu .frow'), i = list.indexOf(t.closest('.frow'));
  const chosen = Math.max(0, list.findIndex(r => r.classList.contains('on')));
  if (list.length) list[key === 'Home' ? 0 : key === 'End' ? list.length - 1 : i < 0 ? (key === 'ArrowDown' ? chosen : list.length - 1) : (i + (key === 'ArrowDown' ? 1 : -1) + list.length) % list.length].focus();
  return true;
 }
 if (t?.dataset?.act !== 'findTab' || !['ArrowRight','ArrowLeft','Home','End'].includes(key)) return false;
 const enabled = [...document.querySelectorAll('#view .find [role=tab]:enabled')];
 if (!enabled.includes(t)) return false;
 e.preventDefault();
 const i = enabled.indexOf(t);
 selectTab(enabled[key==='Home'?0:key==='End'?enabled.length-1:(i+(key==='ArrowRight'?1:-1)+enabled.length)%enabled.length].dataset.tab);
 return true;
}
export function searchAction(act,b) {
 switch (act) {
  case 'findRetry': {
   const term = clipQuery(appleText(route.q || ''));
   if (allowsApple() && viewOn('search') && term) requestCatalog(term,true);
   break;
  }
  case 'findOpen': case 'findPlay': {
   const item = AB.reg.get(b.dataset.ai);
   if (!allowsApple() || !item || !viewOn('search')) break;
   if (item.kind==='artist') {
    ensureAppleArtist(item.catalogId,true);
    const artist = appleArtistOf(item.catalogId);
    if (artist?.state==='done' && artist.songs.length) A.playList(artist.songs,0,{kind:'appleArtist',id:item.catalogId,title:item.name||item.title||''},false);
    else if (artist?.state==='loading') artist.playFromSearch=route;
    else go({name:'appleArtist',id:item.catalogId});
   } else if (act==='findPlay') actCollection(item.ref,item.title||item.name,{});
   else openList(item.kind+'Tracks',item.ref,item.title||item.name,item.artist||item.owner);
   break;
  }
  case 'clearQuery': case 'findRecent': case 'findArtist':
   $('#q').value = b.dataset.id || '';
   onSearchInput($('#q').value);
   $('#q').focus();
   break;
  case 'findRecentRemove': {
   const id = b && b.dataset ? b.dataset.id : '';
   const index = recent.indexOf(id);
   if (index >= 0) {
    recent.splice(index, 1);
    if (route.name === 'search' && !route.q) {
     renderView({keepFocus:true});
     focusRecentAfterRemove(index);
    }
   }
   break;
  }
  case 'findRecentClear':
   clearTimeout(rememberTimer);
   rememberTimer = 0;
   recent = [];
   if (route.name === 'search' && !route.q) renderView({keepFocus:true});
   $('#q').focus();
   break;
  case 'findSuggest':
   $('#q').value = b.dataset.id || '';
   onSearchInput($('#q').value);
   closeSuggest();
   $('#q').focus();
   break;
  case 'findPill': {
   const field = b.dataset.id || '';
   pillMenu = pillMenu === field ? '' : field;
   pillFresh = !!pillMenu;
   renderView({keepFocus: true, now: true});
   pillFresh = false;
   // Focus stays on the pill, which says it is expanded; the arrow keys go down into the menu from there.
   $('[data-fk="pill-' + field + '"]')?.focus();
   break;
  }
  case 'findPillPick': {
   const field = b.dataset.id || '', value = b.dataset.v || '';
   pills[field] = fold(pills[field]) === fold(value) ? '' : value;
   pillMenu = '';
   renderView({keepFocus: true, now: true});
   ($('[data-fk="pill-' + field + '"]') || $('.find [aria-selected="true"]'))?.focus();
   break;
  }
  case 'findPillClear': {
   const field = b.dataset.id || '';
   pills[field] = '';
   pillMenu = '';
   renderView({keepFocus: true, now: true});
   ($('[data-fk="pill-' + field + '"]') || $('.find [aria-selected="true"]'))?.focus();
   break;
  }
  case 'findGenre': {
   const tag = fieldTag('genre', b.dataset.id || '');
   $('#q').value = tag;
   onSearchInput(tag);
   $('#q').focus();
   break;
  }
  case 'findRemoveFilter': {
   const input = $('#q');
   const raw = input && input.value !== undefined ? input.value : (route.name === 'search' ? route.q : '');
   const next = removeFieldTag(raw, Number(b.dataset.id));
   if (input) input.value = next;
   onSearchInput(next);
   if (input && typeof input.focus === 'function') input.focus();
   break;
  }
  case 'findTab': selectTab(b.dataset.tab); break;
  case 'providerSearchRetry': retryProviderSearch(b?.dataset?.source || ''); break;
  case 'findSource':
   if (b.getAttribute('aria-expanded') === 'true') { closeMenu(true); break; }
   // A 240px list 7px under the whole field, left aligned with it, with the plain source names of the design. A source
   // Banana cannot search yet says so in the results when it is picked (see noSearchYet).
   openMenu(b,['all',...sources.map(s=>s.id)].map(id=>({id,label:sourceName(id),icon:logo(id,16),checked:id===source})),{anchor:b.closest?.('.search') || b,kind:'source',onPick:selectSource});
   break;
  default: return false;
 }
 return true;
}
export function onSearchInput(v) {
 const raw = String(v ?? ''), q = raw.trim();
 const parsed = parseSearchQuery(q);
 const text = parsed.lyrics ? '' : parsed.freeText;
 $('#qk').hidden = !!raw;
 $('#qClear').hidden = !raw;
 clearTimeout(searchTimer);
 clearTimeout(rememberTimer);
 resetLink();
 // Songs already found stay while the next ones load. An emptied field or a link starts over.
 if (!appleText(q) || looksLikeSoundCloud(q)) { resetProviderSearch(); catalogPace.reset(); }
 tab='all';
 resetPills();
 sug.open = !!q;
 // A highlighted row stays highlighted while it is still offered (see resultsHtml).
 if (!q) sug.active = -1;
 L.results=null;
 L.term=q;
 L.query=null;
 lyricsDue = '';
 if (q && !looksLikeSoundCloud(q)) {
  rememberTimer=setTimeout(()=>{recent=[q,...recent.filter(t=>t!==q)].slice(0,8);},800);
  // Invalidate the Apple part of the shared timer without cancelling local search.
  const version=sourceVersion;
  lyricsDue = clipBytes(lyricText(q));
  if (live) searchTimer=setTimeout(()=>{
   lyricsDue = '';
   if (route.name!=='search' || route.q!==q) return;
   const term=clipBytes(text);
   L.query=term ? send('search',{query:term}) : null;
   const line=clipBytes(lyricText(q));
   L.lyricsAsked=line ? {id:send('lyricsSearch',{query:line}), text:line} : null;
   if (version===sourceVersion && allowsApple() && !viewOn('search') && appleText(q)) appleSearch(q);
  },140);
 }
 if (route.name==='search') {
  setRoute({name:'search',q});
  renderView({keepFocus:true,typing:true});
  $('#main').scrollTop=0;
 } else go({name:'search',q},{focus:false});
}
