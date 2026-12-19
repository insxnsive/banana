import {DEMO} from './demo.js';
import {APPLE_ID, identKey} from './logic/clean.js';
import {cleanListSort, persistentListSort} from './logic/listTools.js';
import {cleanPlaylistFolders} from './logic/playlistEditing.js';
import {PLAYLIST_SORTS, SERVICES} from './logic/playlists.js';
import {field, hashHue} from './logic/util.js';
import {RESIZE} from './shellResize.js';
import {cleanZoom} from './shellZoom.js';

/* ---------- Library model ---------- */
export const Lib = {data: null, songs: new Map(), albums: new Map(), artists: new Map(), playlists: new Map(), byIdent: new Map(), extra: 0};
export function loadLibrary(data) {
 // SoundCloud and Apple Music queue items are not part of any library: they stay while the queue holds them.
 const sc = [...Lib.songs.values()].filter(s => s.sc || s.apple);
 Lib.data = data; Lib.songs.clear(); for (const s of sc) Lib.songs.set(s.id, s); Lib.albums.clear(); Lib.artists.clear(); Lib.playlists.clear(); Lib.byIdent.clear();
 for (const a of data.artists || []) Lib.artists.set(a.id, a);
 for (const a of data.albums || []) Lib.albums.set(a.id, a);
 // An Apple song keeps its page id across a library swap, so the queue's entry for it keeps its marks.
 for (const s of sc) if (s.apple) Lib.byIdent.set(identKey(s.identity), s.id);
 for (const s of data.songs || []) { Lib.songs.set(s.id, s); Lib.byIdent.set(identKey(s.identity), s.id); }
 for (const p of data.playlists || []) Lib.playlists.set(p.id, {...p, mine: true});
 for (const p of store.playlists) Lib.playlists.set(p.id, {...p, mine: true, local: true});
 // Liked Apple search songs saved in Banana on this PC reappear in Liked songs after a restart.
 ensureAppleLikeSongs();
}
export const song = id => Lib.songs.get(id);
export const album = id => Lib.albums.get(id);
export const artist = id => Lib.artists.get(id);
export const artistName = s => s ? (artist(s.artistId)?.name ?? s.artistName ?? '') : '';
export const albumTitle = s => s ? (album(s.albumId)?.title ?? s.albumName ?? '') : '';
export const songsOf = ids => ids.map(song).filter(Boolean);
export const totalMs = ids => songsOf(ids).reduce((a, s) => a + (s.durationMs || 0), 0);
export function songFromMeta(tr) {
 tr = tr || {};
 const k = identKey(tr.identity);
 if (Lib.byIdent.has(k)) return Lib.byIdent.get(k);
 const id = 'x' + (++Lib.extra);
 const ident = tr.identity;
 const service = ident && typeof ident === 'object' && typeof ident.spotify === 'string' ? 'spotify' : ident && typeof ident === 'object' && typeof ident.soundcloud === 'string' ? 'soundcloud' : null;
 const s = {id, title: String(tr.title ?? ''), artistName: String(tr.artist ?? ''), albumName: String(tr.album ?? ''), durationMs: Math.max(0, +field(tr, 'durationMs', 'duration_ms') || 0), identity: ident, libraryId: field(tr, 'libraryId', 'library_id'), transient: true};
 if (service) { s.service = service; s.serviceId = ident[service]; }
 Lib.songs.set(id, s); Lib.byIdent.set(k, id);
 return id;
}
export function metaOf(id) {
 // The host refuses a SoundCloud identity from the page; only a pasted link can queue one.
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
export function artistAlbums(aid) { return [...Lib.albums.values()].filter(a => a.artistId === aid).sort((a, b) => String(b.released).localeCompare(String(a.released))); }
export function songPlays(id) { return store.songPlays[id] ?? (hashHue(id) % 50); }

/* ---------- Persistent state ---------- */
export const KEY = 'banana.ui.v1';
/* The sidebar's Custom order (sidebar-motion handoff): playlist ids in the user's own order. An Apple Music row's id comes
   from the connected account's library and, like the saved Apple playlists below, is never written to localStorage: its
   place lasts for this session only (store.plOrder keeps it in memory), and the persisted list holds every other id. Decision: the
   privacy rule wins over keeping the order, so after a restart the Apple Music rows return to Apple's own order. */
export const PL_ORDER_MAX = 500;
const APPLE_ROW = /^apple:/;
export const persistentOrder = ids => ids.filter(id => !APPLE_ROW.test(id) && !SAVED_APPLE_ROW.test(id));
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
/* Banana-owned local likes for songs found through Apple Music search. Apple gives Banana no rating write, so these
   are kept on this PC only and never pretend to be Apple Music Favorites. They are keyed by the stable catalog id so a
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
/* Newest-like stamps for Apple likes. Taking the later of now and the latest saved stamp plus one keeps new likes
   strictly increasing even when several likes happen in the same millisecond or the clock moves backwards. */
export function nextAppleLikeAt() {
 let latest = 0;
 for (const rec of Object.values(store.appleLikes)) {
  const t = Number(rec && rec.likedAt);
  if (Number.isFinite(t) && t > latest) latest = Math.floor(t);
 }
 return Math.max(Date.now(), latest + 1);
}
export function trimAppleLikes() {
 const keys = Object.keys(store.appleLikes);
 let drop = keys.length - APPLE_LIKES_MAX;
 if (drop <= 0) return;
 keys.sort((a, b) => (Number(store.appleLikes[a] && store.appleLikes[a].likedAt) || 0) - (Number(store.appleLikes[b] && store.appleLikes[b].likedAt) || 0));
 for (const key of keys) {
  if (drop-- <= 0) break;
  delete store.appleLikes[key];
 }
}
export function ensureAppleLikeSongs() {
 for (const cat of Object.keys(store.appleLikes)) {
  const rec = store.appleLikes[cat];
  const k = identKey({catalog: cat});
  if (Lib.byIdent.has(k)) continue;
  const id = 'appleLike:' + cat;
  if (!Lib.songs.has(id)) {
   const s = {id, title: rec.title, artistName: rec.artist || '', albumName: rec.album || '', durationMs: rec.durationMs || 0, identity: {catalog: cat}, transient: true, apple: true};
   Lib.songs.set(id, s);
  }
  Lib.byIdent.set(k, id);
 }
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
/* Whether a song has a Banana like: local songs use their page id in store.likes as before; Apple search/browse songs
   use the catalog id in store.appleLikes. */
export function isLikedSong(id) {
 const s = Lib.songs.get(id);
 if (s && s.apple && s.identity && typeof s.identity.catalog === 'string') return !!store.appleLikes[s.identity.catalog];
 return store.likes.has(id);
}

export const DEFAULT_SETTINGS = {
 gapless: true, crossfade: false, crossfadeSec: 6, normalization: 'track', resume: true,
 outputDevice: 'default', exclusive: false, sampleRate: 'source', bitDepth: '24', resampler: 'best', eq: false, eqPreset: 'flat',
 watchFolders: true, preferEmbedded: true, folders: [],
 theme: 'dark', accent: 'banana', showNowPlaying: true, reduceMotion: false, zoom: 100,
 mediaKeys: true, openAtStartup: false, keepInTray: true, discord: false, autoUpdate: true,
 syncPlaylists: 'launch'
};
export const store = (() => {
 let s = null;
 try { s = JSON.parse(localStorage.getItem(KEY) || 'null'); } catch { s = null; }
 const seed = DEMO.seed;
 s = s && typeof s === 'object' ? s : {};
 const settings = {...DEFAULT_SETTINGS, ...(s.settings || {})};
 settings.zoom = cleanZoom(settings.zoom);
 const savedWidth = (v, lim) => typeof v === 'number' && Number.isFinite(v) ? Math.round(Math.min(lim.max, Math.max(lim.min, v))) : null;
 return {
  settings,
  library: new Set(Array.isArray(s.library) ? s.library : seed.library),
  likes: new Set(Array.isArray(s.likes) ? s.likes : seed.likes),
  appleLikes: readAppleLikes(s.appleLikes),
  follows: new Set(Array.isArray(s.follows) ? s.follows : []),
  recent: Array.isArray(s.recent) ? s.recent : seed.recent.slice(),
  plays: s.plays && typeof s.plays === 'object' ? s.plays : {...seed.plays},
  songPlays: s.songPlays && typeof s.songPlays === 'object' ? s.songPlays : {},
  plPlayed: s.plPlayed && typeof s.plPlayed === 'object' ? s.plPlayed : {...seed.plPlayed},
  playlists: Array.isArray(s.playlists) ? s.playlists.filter(p => p && typeof p.id === 'string') : [],
  plSort: PLAYLIST_SORTS.includes(s.plSort) ? s.plSort : 'custom',
  plOrder: readPlaylistOrder(s.plOrder),
  plFolders: cleanPlaylistFolders(s.plFolders),
  plService: ['all', ...SERVICES].includes(s.plService) ? s.plService : 'all',
  plGroup: s.plGroup === true,
  listSort: cleanListSort(s.listSort),
  plCollapsed: s.plCollapsed && typeof s.plCollapsed === 'object' && !Array.isArray(s.plCollapsed)
   ? Object.fromEntries(Object.entries(s.plCollapsed).filter(([k, v]) => ['apple', 'spotify', 'soundcloud', 'banana', 'mixed'].includes(k) && typeof v === 'boolean')) : {},
  coverInSidebar: s.coverInSidebar === true,
  miniOnTop: s.miniOnTop !== false,
  appleSaved: readAppleSaved(),
  sidebarWidth: savedWidth(s.sidebarWidth, RESIZE.limits.left),
  panelWidth: savedWidth(s.panelWidth, RESIZE.limits.right),
  resume: s.resume || null
 };
})();
export let saveTimer = 0;
function write() {
 trimAppleLikes();
 try {
  localStorage.setItem(KEY, JSON.stringify({settings: store.settings, library: [...store.library], likes: [...store.likes], appleLikes: store.appleLikes, follows: [...store.follows], recent: store.recent.slice(0, 50), plays: store.plays, songPlays: store.songPlays, plPlayed: store.plPlayed, playlists: store.playlists, plSort: store.plSort, plOrder: persistentOrder(store.plOrder).slice(0, PL_ORDER_MAX), plFolders: store.plFolders, plService: store.plService, plGroup: store.plGroup, listSort: persistentListSort(store.listSort), plCollapsed: store.plCollapsed, coverInSidebar: store.coverInSidebar, miniOnTop: store.miniOnTop, sidebarWidth: store.sidebarWidth, panelWidth: store.panelWidth, resume: store.resume}));
  if (typeof sessionStorage !== 'undefined') sessionStorage.setItem(APPLE_SAVED_KEY, JSON.stringify(store.appleSaved));
 } catch { /* storage full or blocked: settings still apply for this session */ }
}
// Saves are batched for 150 ms. flushSave writes a pending one at once: settings changes call it, and
// main.js calls it when the page goes away, so a reload inside the window loses nothing.
export function save() { clearTimeout(saveTimer); saveTimer = setTimeout(() => { saveTimer = 0; write(); }, 150); }
export function flushSave() { if (!saveTimer) return; clearTimeout(saveTimer); saveTimer = 0; write(); }

export const S = {cur: null, playing: false, playPending: false, posMs: 0, at: performance.now(), up: [], shuffle: false, repeat: 'off', canNext: false, hasHistory: false, locked: false, volume: 70, muted: false, volumeEdited: false, source: null, undo: null};
/* Bumped by user-initiated seek and track-restart controls so the sleep timer can tell a manual jump back to the start from
   Repeat one restarting the same entry at its end. Never persisted. */
export const seekMarker = {count: 0};
export const curSong = () => S.cur ? song(S.cur.song) : null;
/* Whether the player shows this song: the current song or one in Up next. */
export const inPlayer = id => !!(S.cur && S.cur.song === id) || S.up.some(e => e.song === id);
export function position() { const s = curSong(); const p = S.posMs + (S.playing && !seekDrag ? performance.now() - S.at : 0); return s && s.durationMs ? Math.min(p, s.durationMs) : p; }
export const isLocal = () => !!((H.settings && H.settings.mode === 'local') || (Lib.data && Lib.data.local === true));
/* Settings the host owns. keepInTray and mediaKeys show the host's value, never a guess. */
export const H = {settings: null};
export const HOST_KEYS = ['keepInTray', 'mediaKeys'];
export let seekDrag = false;
export function setSeekDrag(v) { seekDrag = v; }
