import {DEMO} from './demo.js';
import {namesArtist} from './logic/artistCredits.js';
import {APPLE_ID, LOCAL_ID, identKey, scLink} from './logic/clean.js';
import {accountId, keepKeys, listenerSaver, madeUpId} from './logic/listenerData.js';
import {readBlocks} from './logic/blocks.js';
import {cleanListSort, persistentListSort} from './logic/listTools.js';
import {cleanPlaylistFolders} from './logic/playlistEditing.js';
import {cleanPlaylistGenres} from './logic/playlistGenres.js';
import {PLAYLIST_SORTS, SERVICES} from './logic/playlists.js';
import {RECENT_SONGS, readRecentSongs, recentEntry} from './logic/recentSongs.js';
import {field, hashHue} from './logic/util.js';
import {SAVED} from './saved.js';
import {RESIZE} from './shellResize.js';
import {cleanZoom} from './shellZoom.js';

/* ---------- Library model ---------- */
export const Lib = {data: null, songs: new Map(), albums: new Map(), artists: new Map(), playlists: new Map(), byIdent: new Map(), extra: 0};
export function loadLibrary(data) {
 // SoundCloud and Apple Music queue items are not part of any library: they stay while the queue holds them.
 const sc = [...Lib.songs.values()].filter(s => (s.sc || s.apple || addonSong(s)) && !s.providerSearch);
 Lib.data = data; Lib.songs.clear(); for (const s of sc) Lib.songs.set(s.id, s); Lib.albums.clear(); Lib.artists.clear(); Lib.playlists.clear(); Lib.byIdent.clear();
 for (const a of data.artists || []) Lib.artists.set(a.id, a);
 for (const a of data.albums || []) Lib.albums.set(a.id, a);
 // An Apple song keeps its page id across a library swap, so the queue's entry for it keeps its marks.
 for (const s of sc) if (s.apple || addonSong(s)) Lib.byIdent.set(identKey(s.identity), s.id);
 for (const s of data.songs || []) { Lib.songs.set(s.id, s); Lib.byIdent.set(identKey(s.identity), s.id); }
 for (const p of data.playlists || []) Lib.playlists.set(p.id, {...p, mine: true});
 for (const p of store.playlists) Lib.playlists.set(p.id, {...p, mine: true, local: true});
 // Liked Apple search songs saved in Banana on this PC reappear in Liked songs after a restart.
 ensureAppleLikeSongs();
 ensureScLikeSongs();
}
export const song = id => Lib.songs.get(id);
export const album = id => Lib.albums.get(id);
export const artist = id => Lib.artists.get(id);
export const artistName = s => s ? (s.performer || (artist(s.artistId)?.name ?? s.artistName ?? '')) : '';
export const albumTitle = s => s ? (album(s.albumId)?.title ?? s.albumName ?? '') : '';
export const songsOf = ids => ids.map(song).filter(Boolean);
export const totalMs = ids => songsOf(ids).reduce((a, s) => a + (s.durationMs || 0), 0);
/* A song only an add-on can play. Its id means something to that add-on alone, so Banana keeps no likes or playlist
   entries for it. */
export const addonSong = s => !!(s && s.identity && typeof s.identity === 'object' && s.identity.addon);
/* A song a service plays (Apple Music, SoundCloud, an add-on such as Spotify), not one on this PC. */
export const serviceSong = s => !!(s && (s.sc || s.apple || s.service || addonSong(s)));
/* One song however the page came to hold it: a SoundCloud song by its link, any other by its identity. Recently played
   keeps each song once with this. */
export const sameSongKey = s => s.sc ? 'sc:' + (scTrackLink(s) || s.id) : s.identity ? identKey(s.identity) : 'id:' + s.id;
export function songFromMeta(tr) {
 tr = tr || {};
 const k = identKey(tr.identity);
 if (Lib.byIdent.has(k)) {
  // An answer from the host names it, so a song kept from an earlier run may play now without a lookup (keptSongs.js).
  const known = Lib.byIdent.get(k), s = Lib.songs.get(known);
  if (s) delete s.kept;
  return known;
 }
 const ident = tr.identity;
 // A local song's identity is its library id, so a song that plays before the library arrives is liked and counted under
 // the id it keeps. Any other made-up id is good for this run only and is never saved.
 const id = ident && LOCAL_ID.test(ident.local) ? ident.local : 'x' + (++Lib.extra);
 const service = ident && typeof ident === 'object' && typeof ident.spotify === 'string' ? 'spotify' : ident && typeof ident === 'object' && typeof ident.soundcloud === 'string' ? 'soundcloud' : null;
 const s = {id, title: String(tr.title ?? ''), artistName: String(tr.artist ?? ''), albumName: String(tr.album ?? ''), durationMs: Math.max(0, +field(tr, 'durationMs', 'duration_ms') || 0), identity: ident, libraryId: field(tr, 'libraryId', 'library_id'), transient: true};
 if (service) { s.service = service; s.serviceId = ident[service]; }
 else if (addonSong(s)) s.service = ident.addon.source;
 Lib.songs.set(id, s); Lib.byIdent.set(k, id);
 return id;
}
/* An add-on may give a song's length only once it plays, and the queue's copy is the newer one. */
export function noteDuration(id, tr) {
 const s = Lib.songs.get(id), ms = +field(tr || {}, 'durationMs', 'duration_ms') || 0;
 if (addonSong(s) && ms > 0) s.durationMs = ms;
}
export function metaOf(id) {
 // The host refuses a SoundCloud song that no add-on listed, so a row's song goes by its link and a page's songs as a list (soundcloud.js).
 const s = song(id); if (!s || s.sc) return null;
 // Provider songs play by their own service id; the qualified library id never becomes the playback identity.
 let identity = s.identity;
 if (s.service === 'spotify' || s.service === 'soundcloud') {
  const serviceId = s.serviceId || (identity && identity[s.service]);
  if (typeof serviceId === 'string') identity = {[s.service]: serviceId};
 }
 const m = {identity, title: s.title, artist: artistName(s), album: albumTitle(s) || null, durationMs: s.durationMs || null};
 if (s.libraryId != null) m.libraryId = s.libraryId;
 return m;
}
export function artistSongs(aid) { return [...Lib.songs.values()].filter(s => s.artistId === aid); }
const newestFirst = (a, b) => String(b.released).localeCompare(String(a.released));
export function artistAlbums(aid) { return [...Lib.albums.values()].filter(a => a.artistId === aid).sort(newestFirst); }
/* Albums by other artists with a song that credits this one. A line that is another library artist's whole name is that
   artist, even when it contains this one's ("Marina and the Diamonds"). */
export function artistAppearsOn(aid) {
 const name = Lib.artists.get(aid)?.name;
 if (!name) return [];
 const others = new Set([...Lib.artists.values()].filter(a => a.id !== aid).map(a => String(a.name).toLowerCase()));
 const ids = new Set();
 for (const s of Lib.songs.values()) {
  if (s.artistId !== aid && s.performer && !ids.has(s.albumId) && !others.has(s.performer.toLowerCase()) && namesArtist(s.performer, name)) ids.add(s.albumId);
 }
 return [...ids].map(id => Lib.albums.get(id)).filter(a => a && a.artistId !== aid).sort(newestFirst);
}
/* Only the demo keeps sample play counts. Other libraries start at zero, so a first play saves 1. */
export function songPlays(id) {
 const demo = Lib.data && Lib.data.demo === true && Lib.data.local !== true;
 return store.songPlays[id] ?? (demo ? hashHue(id) % 50 : 0);
}

/* ---------- Persistent state ---------- */
/* The desktop window runs in private mode, so its localStorage is empty after every quit. There the host keeps this state in
   listener.json: it hands the last document over as saved.js and takes a new one after each change. The browser preview has
   no host and uses localStorage. */
export const KEY = 'banana.ui.v1';
/* The sidebar's Custom order (sidebar-motion handoff): playlist ids in the user's own order. An Apple Music row's id comes
   from the connected account's library and, like the saved Apple playlists below, is never written to localStorage: its
   place lasts for this session only (store.plOrder keeps it in memory), and the persisted list holds every other id. Decision: the
   privacy rule wins over keeping the order, so after a restart the Apple Music rows return to Apple's own order. */
export const PL_ORDER_MAX = 500;
const APPLE_ROW = /^apple:/;
/* So does a row of the signed-in SoundCloud or Spotify account (scLibrary.js, spotifyPlaylists.js): nothing of those accounts is saved. */
const SC_ACCOUNT_ROW = /^(?:scl|spl):/;
export const persistentOrder = ids => ids.filter(id => !APPLE_ROW.test(id) && !SAVED_APPLE_ROW.test(id) && !SC_ACCOUNT_ROW.test(id));
function readPlaylistOrder(raw) {
 if (!Array.isArray(raw)) return [];
 const out = [], seen = new Set();
 for (const id of raw) { if (typeof id === 'string' && id.length <= 200 && !seen.has(id)) { seen.add(id); out.push(id); } }
 return persistentOrder(out).slice(0, PL_ORDER_MAX);
}
/* Saved Apple playlists hold no host references and live only for this app session: sessionStorage keeps them across a
   page reload in the same WebView session, and sign-out, a new account or closing the app clears them. The host exposes
   no stable account identifier, so a global localStorage list could show one account's saved names to another. */
export const APPLE_SAVED_KEY = 'banana.appleSaved.v1';
const SAVED_APPLE_ROW = /^appleSaved:/;
function readAppleSaved() {
 try {
  if (typeof sessionStorage === 'undefined') return [];
  const list = JSON.parse(sessionStorage.getItem(APPLE_SAVED_KEY) || 'null');
  return Array.isArray(list) ? list : [];
 } catch { return []; }
}
/* Banana-owned local likes for songs found through Apple Music search. They are kept on this PC and never pretend to
   be Apple Music Favorites; only a click sends one there or takes it back (appleFavorites.js). They are keyed by the stable catalog id so a
   repeat search, duplicate rows and Liked songs share one state, and the small metadata copy lets Liked songs draw them
   after a restart. Values only: no host token, URL or reference is stored. Writes and reads both keep at most
   APPLE_LIKES_MAX entries, oldest likedAt first to go, so the persisted list never loses the newest likes on reload. */
export const APPLE_LIKES_MAX = 500;
function readAppleLikes(raw) {
 if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {};
 const valid = [];
 for (const [key, rec] of Object.entries(raw)) {
  if (!APPLE_ID.test(key) || !rec || typeof rec !== 'object' || Array.isArray(rec)) continue;
  const title = typeof rec.title === 'string' ? rec.title.slice(0, 256).trim() : '';
  if (!title) continue;
  const text = v => typeof v === 'string' ? v.slice(0, 256) : '';
  const ms = Number.isFinite(rec.durationMs) && rec.durationMs > 0 ? Math.min(Math.round(rec.durationMs), 86400000) : 0;
  const likedAt = Number.isFinite(rec.likedAt) && rec.likedAt > 0 ? Math.min(Math.round(rec.likedAt), Number.MAX_SAFE_INTEGER) : 0;
  valid.push([key, {catalog: key, title, artist: text(rec.artist), album: text(rec.album), durationMs: ms, likedAt}]);
 }
 valid.sort((a, b) => a[1].likedAt - b[1].likedAt);
 const out = {};
 for (const [key, rec] of valid.slice(-APPLE_LIKES_MAX)) out[key] = rec;
 return out;
}
/* The same for songs found on SoundCloud, keyed by the song's public link: the title, the uploader and the length, so Liked
   songs can credit and play them after a restart. No picture address is stored. */
export const scTrackLink = s => s && s.sc ? [s.sc.sound, s.sc.link].find(v => scLink(v) && !v.includes('/sets/')) || null : null;
function readScLikes(raw) {
 if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {};
 const valid = [];
 for (const [link, rec] of Object.entries(raw)) {
  if (!scLink(link) || link.includes('/sets/') || !rec || typeof rec !== 'object' || Array.isArray(rec)) continue;
  const text = v => typeof v === 'string' ? v.slice(0, 256).trim() : '';
  const title = text(rec.title), artist = text(rec.artist);
  // Without its uploader the song could not be credited.
  if (!title || !artist) continue;
  const ms = Number.isFinite(rec.durationMs) && rec.durationMs > 0 ? Math.min(Math.round(rec.durationMs), 86400000) : 0;
  const likedAt = Number.isFinite(rec.likedAt) && rec.likedAt > 0 ? Math.min(Math.round(rec.likedAt), Number.MAX_SAFE_INTEGER) : 0;
  valid.push([link, {title, artist, durationMs: ms, likedAt}]);
 }
 valid.sort((a, b) => a[1].likedAt - b[1].likedAt);
 return Object.fromEntries(valid.slice(-APPLE_LIKES_MAX));
}
/* Where the like of a streamed song is kept: the list, its key there and the name its hearts share. Null for a local song,
   whose like is its page id in store.likes, and for a streamed song without a stable id. */
export function likeSlot(s) {
 if (s && s.apple) return s.identity && typeof s.identity.catalog === 'string' ? {list: store.appleLikes, key: s.identity.catalog, name: 'apple:' + s.identity.catalog} : null;
 const link = scTrackLink(s);
 return link ? {list: store.scLikes, key: link, name: 'sc:' + link} : null;
}
/* Newest-like stamps for Apple likes. Taking the later of now and the latest saved stamp plus one keeps new likes
   strictly increasing even when several likes happen in the same millisecond or the clock moves backwards. */
export function nextAppleLikeAt(list = store.appleLikes) {
 let latest = 0;
 for (const rec of Object.values(list)) {
  const t = Number(rec && rec.likedAt);
  if (Number.isFinite(t) && t > latest) latest = Math.floor(t);
 }
 return Math.max(Date.now(), latest + 1);
}
export function trimAppleLikes(list = store.appleLikes) {
 const keys = Object.keys(list);
 let drop = keys.length - APPLE_LIKES_MAX;
 if (drop <= 0) return;
 keys.sort((a, b) => (Number(list[a] && list[a].likedAt) || 0) - (Number(list[b] && list[b].likedAt) || 0));
 for (const key of keys) {
  if (drop-- <= 0) break;
  delete list[key];
 }
}
/* An Apple Music or SoundCloud song Banana keeps on this PC by its catalog id or link (a like, or a recent play), as the
   page holds it. Returns its page id. */
function keptAppleSong(cat, rec) {
 const k = identKey({catalog: cat});
 if (Lib.byIdent.has(k)) return Lib.byIdent.get(k);
 const id = 'appleLike:' + cat;
 if (!Lib.songs.has(id)) {
  const s = {id, title: rec.title, artistName: rec.artist || '', albumName: rec.album || '', durationMs: rec.durationMs || 0, identity: {catalog: cat}, transient: true, apple: true};
  Lib.songs.set(id, s);
 }
 Lib.byIdent.set(k, id);
 return id;
}
const scLikeId = link => 'scLike:' + link;
function keptScSong(link, rec) {
 const id = scLikeId(link);
 if (!Lib.songs.has(id)) Lib.songs.set(id, {id, title: rec.title, artistName: rec.artist, albumName: '', durationMs: rec.durationMs, identity: {soundCloud: link}, transient: true, sc: {link, sound: null}});
 return id;
}
export function ensureAppleLikeSongs() {
 for (const cat of Object.keys(store.appleLikes)) keptAppleSong(cat, store.appleLikes[cat]);
}
export function ensureScLikeSongs() {
 for (const [link, rec] of Object.entries(store.scLikes)) keptScSong(link, rec);
}
/* The saved recently played list as page ids, newest first. A Spotify song gets an id for this run, as when it plays. It is
   marked as played on an earlier day until it plays again, because Home's More from shelves follow only the songs played
   since Banana started (views/spotifyHome.js). */
function restoreRecent(list) {
 if (!list) return null;
 return list.map(e => {
  if (typeof e === 'string') return e;
  if (e.apple) {
   // As a Spotify song below: pressing it asks Apple first (keptSongs.js).
   const id = keptAppleSong(e.apple, e);
   Lib.songs.get(id).kept = true;
   return id;
  }
  if (e.soundcloud) return keptScSong(e.soundcloud, e);
  const id = songFromMeta({identity: {addon: {source: 'spotify', id: e.spotify}}, title: e.title, artist: e.artist, album: e.album, durationMs: e.durationMs});
  // No add-on has named it since Banana started, so pressing it asks its add-on first (keptSongs.js).
  Object.assign(Lib.songs.get(id), {playedBefore: true, kept: true});
  return id;
 });
}
/* A recently played id saved as a local song: `keep` takes it, and it is a song on this PC. A page id made for a service
   song whose song is gone (appleLike:, scLike:, sc.) is not one, even though no run made it up. */
const localRecent = (id, keep) => keep(id) && (song(id) ? !serviceSong(song(id)) : LOCAL_ID.test(id));
/* Recently played as it is saved: a local song by its id, a service song as recentEntry keeps it. */
function recentDocument(keep) {
 const out = [];
 for (const id of store.recent) {
  const s = song(id);
  if (serviceSong(s)) {
   // Until the listener said Yes, a service song shows for this run only.
   const e = store.settings.keepRecent === true ? recentEntry({...s, artist: artistName(s), album: albumTitle(s)}, scTrackLink(s)) : null;
   if (e) out.push(e);
  } else if (localRecent(id, keep)) out.push(id);
 }
 return out;
}
/* Songs of a service that stopped (a sign-out, Turn off, Uninstall) leave recently played. `gone` is asked of each song.
   They are saved out too while recently played from every source is on. True when there were any. */
let forgottenSinceClear = null;
export function forgetRecentSongs(gone) {
 if (forgottenSinceClear) forgottenSinceClear.push(gone);
 const kept = store.recent.filter(id => !gone(song(id)));
 const changed = kept.length !== store.recent.length;
 store.recent = kept;
 if (changed && RECENT_SONGS.on) save();
 return changed;
}
/* Settings, Playback: Clear. Empties Jump back in, songs from every source. Returns the undo, which puts the cleared songs
   back after anything played since, leaving out songs that are gone since and those of a service that stopped since. */
export function clearRecent() {
 const was = store.recent, stopped = [];
 forgottenSinceClear = stopped;
 store.recent = [];
 save();
 return () => {
  const back = was.filter(id => !store.recent.includes(id) && song(id) && !stopped.some(gone => gone(song(id))));
  store.recent = store.recent.concat(back);
  save();
  if (forgottenSinceClear === stopped) forgottenSinceClear = null;
 };
}
/* A like made before the host knew the song's length is kept with 0. The first length known for its link corrects it. */
export function learnScLength(link, ms) {
 const rec = Object.hasOwn(store.scLikes, link) ? store.scLikes[link] : null;
 if (!rec || rec.durationMs || !(ms > 0)) return false;
 rec.durationMs = Math.min(Math.round(ms), 86400000);
 const s = Lib.songs.get(scLikeId(link));
 if (s) s.durationMs = rec.durationMs;
 save();
 return true;
}
/* The length another record of the page already holds for the same link, or 0. */
export const heldScLength = link => [...Lib.songs.values()].find(s => s.sc && s.durationMs > 0 && scTrackLink(s) === link)?.durationMs || 0;
export function scLikedIds() {
 ensureScLikeSongs();
 return Object.keys(store.scLikes).map(scLikeId);
}
export function appleLikedIds() {
 ensureAppleLikeSongs();
 const out = [];
 for (const cat of Object.keys(store.appleLikes)) {
  const id = Lib.byIdent.get(identKey({catalog: cat}));
  if (id && Lib.songs.has(id)) out.push(id);
 }
 return out;
}
/* Whether a song has a Banana like: local songs use their page id in store.likes as before; Apple and SoundCloud songs use
   their stable id in their own list. */
export function isLikedSong(id) {
 const slot = likeSlot(Lib.songs.get(id));
 return slot ? !!slot.list[slot.key] : store.likes.has(id);
}

export const DEFAULT_SETTINGS = {
 gapless: true, autoplay: false, crossfade: false, crossfadeSec: 6, normalization: 'track', resume: true,
 outputDevice: 'default', exclusive: false, sampleRate: 'source', bitDepth: '24', resampler: 'best', eq: false, eqPreset: 'flat',
 preferEmbedded: true, folders: [],
 theme: 'dark', themePack: '', accent: 'banana', showNowPlaying: true, reduceMotion: false, zoom: 100,
 mediaKeys: true, openAtStartup: false, keepInTray: true, discord: false, onlineLyrics: true, autoUpdate: true,
 playFrom: 'apple', blockFor: '1w', blockSimilar: false
};
// Where a song found on several services plays from (Settings, Accounts). The same ids as the search sources.
export const PLAY_FROM = ['apple', 'spotify', 'soundcloud', 'local'];
/* Songs from Apple Music, SoundCloud and Spotify are kept in recently played from the start only for someone whose first
   version of Banana this is: the host found nothing of an earlier run in the data folder, and there is no saved document.
   Anyone else is asked once on Home (views/home.js) and in Settings, and nothing of those services is saved until a Yes.
   When that can't be told for sure, it counts as an earlier version. */
const firstRun = () => !!SAVED && SAVED.earlier === false && SAVED.state === 'fresh';
let recentDefaulted = false;
/* The first save of a first start holds that choice, so the next start does not ask (host.js). */
export const recentChoiceUnsaved = () => recentDefaulted;
export const store = (() => {
 let s = null;
 if (SAVED) s = SAVED.data;
 else try { s = JSON.parse(localStorage.getItem(KEY) || 'null'); } catch { s = null; }
 // The demo's likes and history are for the preview only. In the app they would be saved as the listener's own.
 const seed = SAVED ? {library: [], likes: [], recent: [], plays: {}, plPlayed: {}} : DEMO.seed;
 s = s && typeof s === 'object' ? s : {};
 const ids = v => v.filter(id => typeof id === 'string' && !madeUpId(id));
 const counts = v => keepKeys(v, id => !madeUpId(id));
 const settings = {...DEFAULT_SETTINGS, ...(s.settings || {})};
 settings.zoom = cleanZoom(settings.zoom);
 // Remember songs from Apple Music, SoundCloud and Spotify (Settings, Playback): true or false once answered. Anything else
 // is not answered yet: a first start says Yes for the listener, any other start asks.
 if (RECENT_SONGS.on && typeof settings.keepRecent !== 'boolean') {
  delete settings.keepRecent;
  if (firstRun()) { settings.keepRecent = true; recentDefaulted = true; }
 }
 if (!PLAY_FROM.includes(settings.playFrom)) settings.playFrom = DEFAULT_SETTINGS.playFrom;
 const savedWidth = (v, lim) => typeof v === 'number' && Number.isFinite(v) ? Math.round(Math.min(lim.max, Math.max(lim.min, v))) : null;
 return {
  settings,
  library: new Set(Array.isArray(s.library) ? ids(s.library) : seed.library),
  likes: new Set(Array.isArray(s.likes) ? ids(s.likes) : seed.likes),
  appleLikes: readAppleLikes(s.appleLikes),
  scLikes: readScLikes(s.scLikes),
  follows: new Set(Array.isArray(s.follows) ? s.follows : []),
  blocked: readBlocks(s.blocked),
  recent: (RECENT_SONGS.on && restoreRecent(readRecentSongs(s.recentSongs, id => typeof id === 'string' && !madeUpId(id)))) || (Array.isArray(s.recent) ? ids(s.recent) : seed.recent.slice()),
  plays: s.plays && typeof s.plays === 'object' ? s.plays : {...seed.plays},
  songPlays: s.songPlays && typeof s.songPlays === 'object' ? counts(s.songPlays) : {},
  plPlayed: s.plPlayed && typeof s.plPlayed === 'object' ? s.plPlayed : {...seed.plPlayed},
  playlists: Array.isArray(s.playlists) ? s.playlists.filter(p => p && typeof p.id === 'string' && Array.isArray(p.songIds)).map(p => ({...p, songIds: ids(p.songIds)})) : [],
  playlistGenres: cleanPlaylistGenres(s.playlistGenres),
  plSort: PLAYLIST_SORTS.includes(s.plSort) ? s.plSort : 'custom',
  plOrder: readPlaylistOrder(s.plOrder),
  plFolders: cleanPlaylistFolders(s.plFolders),
  plService: ['all', ...SERVICES].includes(s.plService) ? s.plService : 'all',
  plGroup: s.plGroup === true,
  listSort: cleanListSort(s.listSort),
  plCollapsed: s.plCollapsed && typeof s.plCollapsed === 'object' && !Array.isArray(s.plCollapsed)
   ? Object.fromEntries(Object.entries(s.plCollapsed).filter(([k, v]) => ['apple', 'spotify', 'soundcloud', 'banana', 'mixed'].includes(k) && typeof v === 'boolean')) : {},
  coverInSidebar: s.coverInSidebar === true,
  npLyrics: s.npLyrics === true,
  likedAppleList: s.likedAppleList === 'library' ? 'library' : 'favorites',
  // Apple Music was connected here once. A sign-in that ended or expired leaves it on, so Home keeps Apple Music's own section.
  // An older Banana did not save it: songs liked from Apple Music say the same.
  appleUsed: s.appleUsed === true || Object.keys(readAppleLikes(s.appleLikes)).length > 0 || s.likedAppleList === 'library',
  miniOnTop: s.miniOnTop !== false,
  appleSaved: readAppleSaved(),
  sidebarWidth: savedWidth(s.sidebarWidth, RESIZE.limits.left),
  panelWidth: savedWidth(s.panelWidth, RESIZE.limits.right),
  resume: s.resume || null
 };
})();
export let saveTimer = 0;
let saver = null;
/* host.js hands over the way to the host while the page starts, before the first save is due. */
export function connectListenerSaver(send, tell) {
 saver = listenerSaver({send, tell});
 return saver;
}
/* Everything the listener made in Banana, and nothing an account returned. Song ids go through `keep`. The host has the
   same list of names (LISTENER_KEYS in crates/banana-store/src/listener.rs) and drops any other. */
export function listenerDocument(keep) {
 return {
  settings: store.settings, library: [...store.library].filter(keep), likes: [...store.likes].filter(keep),
  appleLikes: store.appleLikes, scLikes: store.scLikes, follows: [...store.follows], blocked: store.blocked,
  // `recent` keeps the local songs only, as before; `recentSongs` keeps the same list with the service songs in it.
  recent: store.recent.filter(id => localRecent(id, keep)).slice(0, 50), ...(RECENT_SONGS.on ? {recentSongs: recentDocument(keep)} : {}),
  plays: store.plays, songPlays: keepKeys(store.songPlays, keep),
  plPlayed: keepKeys(store.plPlayed, keep),
  playlists: store.playlists.map(p => Array.isArray(p.songIds) ? {...p, songIds: p.songIds.filter(id => !madeUpId(id))} : p),
  plSort: store.plSort, plOrder: persistentOrder(store.plOrder).filter(keep).slice(0, PL_ORDER_MAX), plFolders: store.plFolders,
  plService: store.plService, plGroup: store.plGroup, listSort: persistentListSort(store.listSort), plCollapsed: store.plCollapsed,
  coverInSidebar: store.coverInSidebar, npLyrics: store.npLyrics, likedAppleList: store.likedAppleList, appleUsed: store.appleUsed, miniOnTop: store.miniOnTop, sidebarWidth: store.sidebarWidth, panelWidth: store.panelWidth
 };
}
/* Called before the lists go to the host. The Banana account's script (account.js) hears of a like this way, so no like is
   saved that the account does not know of. */
export const beforeWrite = new Set();
function write(urgent = false) {
 trimAppleLikes();
 trimAppleLikes(store.scLikes);
 for (const tell of beforeWrite) try { tell(); } catch { /* the lists are saved all the same */ }
 try {
  if (saver) saver.push(JSON.stringify(listenerDocument(id => !madeUpId(id) && !accountId(id))), {urgent});
  else if (!SAVED) localStorage.setItem(KEY, JSON.stringify({...listenerDocument(id => !madeUpId(id)), ...(hostPlaylistGenres ? {} : {playlistGenres: [...store.playlistGenres]}), resume: store.resume}));
  if (typeof sessionStorage !== 'undefined') sessionStorage.setItem(APPLE_SAVED_KEY, JSON.stringify(store.appleSaved));
 } catch { /* storage full or blocked: settings still apply for this session */ }
}
// Saves are batched for 150 ms. flushSave writes a pending one at once: settings changes call it, and
// main.js calls it when the page goes away, so a reload inside the window loses nothing.
let hostPlaylistGenres = false;
export function useHostPlaylistGenres() {
 hostPlaylistGenres = true;
 store.playlistGenres.clear();
}
export function save() {
 clearTimeout(saveTimer);
 saveTimer = setTimeout(() => { saveTimer = 0; write(); }, 150);
 // A page in the tray has slow timers, and Banana can quit from there: write as soon as the current code is done.
 if (typeof document !== 'undefined' && document.visibilityState === 'hidden') queueMicrotask(flushSave);
}
export function flushSave() {
 // With nothing new to write, a long document can still be waiting for its turn.
 if (!saveTimer) { saver?.flush(); return; }
 clearTimeout(saveTimer); saveTimer = 0; write(true);
}

/* `held`: the song plays, but its sound waits (Apple Music loading or stalled, a SoundCloud song not moving yet). The clock
   stops with it and the Play button does not change. */
export const S = {cur: null, playing: false, playPending: false, held: false, fadeMs: 0, posMs: 0, at: performance.now(), up: [], upMore: 0, shuffle: false, repeat: 'off', canNext: false, hasHistory: false, locked: false, volume: 70, muted: false, volumeEdited: false, source: null, undo: null};
export const curSong = () => S.cur ? song(S.cur.song) : null;
/* The page's song for an identity the host names, if the page already knows it. Never makes one up. */
export const knownSongOf = ident => ident && typeof ident === 'object' && Lib.byIdent.get(identKey(ident)) || null;
/* Whether `id` is the song that plays. A row can list it under the id it was queued with, from before Apple moved the song
   to another one (`was`). */
export const isCurrentSong = id => !!S.cur && (S.cur.song === id || (!!S.cur.was && S.cur.was === id));
/* The song whose heart the player shows for `s`, the current song: the one the rows list, so every heart of it agrees. */
export const currentLikeId = s => s && S.cur && S.cur.song === s.id && S.cur.was && Lib.songs.has(S.cur.was) ? S.cur.was : s && s.id;
/* How many songs wait in Up next. `S.up` holds the first of them, as many as fit one message from the host, and `S.upMore` counts
   the others. */
export const upTotal = () => S.up.length + S.upMore;
/* Whether the player shows this song: the current song or one in Up next. */
export const inPlayer = id => isCurrentSong(id) || S.up.some(e => e.song === id || e.was === id);
export function position() { const s = curSong(); const p = S.posMs + (S.playing && !S.held && !seekDrag ? performance.now() - S.at : 0); return s && s.durationMs ? Math.min(p, s.durationMs) : p; }
export const isLocal = () => !!((H.settings && H.settings.mode === 'local') || (Lib.data && Lib.data.local === true));
/* Settings the host owns. They show the host's value, never a guess. openAtStartup is the system's own entry: the host reads it
   from Windows each time and lists it as locked where it cannot. */
export const H = {settings: null};
export const HOST_KEYS = ['keepInTray', 'mediaKeys', 'openAtStartup', 'preferEmbedded', 'watchFolders', 'discord', 'resume', 'onlineLyrics', 'autoUpdate', 'appleArtistLook'];
export let seekDrag = false;
export function setSeekDrag(v) { seekDrag = v; }
