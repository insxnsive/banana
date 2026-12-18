import {APPLE_ID, cleanIdentity, str} from './clean.js';

/* ---------- Apple Music: the page side of the host contract ----------
   Every message name, field name and enum value the page uses for Apple Music is here, so the
   contract is aligned in one place. Nothing in this file touches the page or the bridge.

   Page to host (UI sender only, unknown fields refused by the host):
     appleSignIn {click}   appleSignOut {}   appleRetry {}   appleSearch {query}
   Host to page:
     appleStatus {state, reason?, click?}      closed enums, no free text
     appleSearchResults {query_id, tracks}     query_id is snake case, at most 25 tracks
     appleSearchArt {query_id, id, art_url}    the cover of one result, sent after appleSearchResults, one message each;
                                               id is the catalog id of the track, art_url a local art route path
     appleSearchFailed {query_id, code}        code is appleBusy or appleUnavailable; names the search that failed
     error {code}                              appleUnavailable, appleBusy for Apple transport refusals; bounds and
                                               notAllowed are shared with every request and stay on the normal error path
   There is no gate flag on the wire: the host sends appleStatus only while the Apple route is on.
   A page that never receives one shows nothing about Apple. */
export const WIRE = {
 in: {signIn: 'appleSignIn', signOut: 'appleSignOut', retry: 'appleRetry', search: 'appleSearch', artist: 'appleArtist', mix: 'appleMix', browse: 'appleBrowse', hiResArt: 'appleHiResArt'},
 out: {status: 'appleStatus', results: 'appleSearchResults', searchFailed: 'appleSearchFailed', searchArt: 'appleSearchArt', artistPage: 'appleArtistPage', artistArt: 'appleArtistArt', artistFailed: 'appleArtistFailed', mix: 'appleMix', mixFailed: 'appleMixFailed', trackArtists: 'appleTrackArtists', browseState: 'appleBrowseState', browsePage: 'appleBrowsePage', browseFailed: 'appleBrowseFailed', browseArt: 'appleBrowseArt', browseMeta: 'appleBrowseMeta', hiResArt: 'appleHiResArt'},
 field: {click: 'click', query: 'query', queryId: 'query_id', tracks: 'tracks', state: 'state', reason: 'reason', artUrl: 'artUrl', code: 'code', trackId: 'id', coverUrl: 'art_url', artist: 'artist', request: 'request'}
};
/* Artist pages (added to the contract above):
     appleArtist {artist}                      artist is the catalog id of an artist the host named in appleTrackArtists or on an
                                               artist page; the host refuses any other with notAllowed
     appleTrackArtists {tracks: [{id, artist}]}   the first artist of songs the page already has (id is the song's catalog id)
     appleArtistPage {request, artist, name, songs, albums, latest?, similar?, years?}   request is the id of the appleArtist
                                               message; at most 20 songs (track metadata) and 24 albums ({id, name, year?,
                                               released?, trackCount?}); latest is one more album, the artist's latest release;
                                               similar at most 10 {id, name} artists the page may open; years the release year of
                                               some songs ({id, year}). The last three may be absent
     appleArtistArt {request, kind, id, art_url}  one picture after the page, kind artist|album|song|similar, id the catalog id
     appleArtistFailed {request, code}         code appleUnavailable, appleBusy, notFound or notListed (the host no longer holds
                                               the artist) */
export const ARTIST_FAILURES = ['appleUnavailable', 'appleBusy', 'notFound', 'notListed'];
export const ARTIST_ART_KINDS = ['artist', 'album', 'song', 'similar', 'banner', 'logo'];
export const MAX_ARTIST_SONGS = 20;
export const MAX_ARTIST_ALBUMS = 24;
export const MAX_ARTIST_SIMILAR = 10;
export const STATES = ['notSetUp', 'notInstalled', 'starting', 'recovering', 'cdmUnavailable', 'unavailable', 'signedOut', 'connected'];
export const REASONS = ['dataDirUnusable', 'anotherInstance', 'configureFailed', 'tokenInvalid', 'tokenExpired', 'tokenExpiring', 'helperFailing', 'noComponents', 'cdmTimeout', 'cdmRejected', 'signInCancelled', 'signInDenied', 'signInUnsupported', 'signInFailed'];
export const ERRORS = ['appleUnavailable', 'appleBusy', 'bounds', 'notAllowed'];
/* The search query limit is the one the plain search uses. */
export const MAX_QUERY_BYTES = 256;
export const MAX_RESULTS = 25;
/* Queue availability reasons the host adds for Apple items. */
export const QUEUE_REASONS = ['notInStorefront', 'subscriptionInactive', 'authorizationExpired', 'restricted', 'connection'];
/* OPEN 1: the art of the current Apple item rides on the queue entry as "artUrl". Only the local art route form is read. */
export const ART_URL = /^\/art\/[0-9a-f]{32}\.(?:jpg|png)$/;
const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
export const u32 = v => Number.isInteger(v) && v >= 0 && v <= 0xffffffff;
export const artUrl = v => typeof v === 'string' && ART_URL.test(v) ? v : undefined;

/* One status message, or null when it is not one. An unknown state is ignored whole; an unknown reason is dropped and the
   state stays. The click token only belongs to signedOut. */
export function cleanStatus(p) {
 if (!p || typeof p !== 'object' || Array.isArray(p)) return null;
 const state = own(p, 'state') ? p.state : undefined;
 if (typeof state !== 'string' || !STATES.includes(state)) return null;
 const out = {state};
 if (typeof p.reason === 'string' && REASONS.includes(p.reason)) out.reason = p.reason;
 if (state === 'signedOut' && u32(p.click)) out.click = p.click;
 return out;
}

/* Search results as plain track metadata: a catalog identity and text, nothing else is kept. Bad entries are dropped. */
export function cleanTracks(list) {
 if (!Array.isArray(list)) return [];
 const seen = new Set(), out = [];
 for (const t of list.slice(0, MAX_RESULTS)) {
  if (!t || typeof t !== 'object') continue;
  const identity = cleanIdentity(t.identity);
  if (!identity || typeof identity.catalog !== 'string' || seen.has(identity.catalog)) continue;
  const title = str(t.title).trim();
  if (!title) continue;
  const ms = Number.isFinite(t.durationMs) ? Math.round(t.durationMs) : 0;
  seen.add(identity.catalog);
  out.push({identity, title, artist: str(t.artist), album: str(t.album) || null, durationMs: ms > 0 ? Math.min(ms, 86400000) : null, libraryId: null});
 }
 return out;
}

/* One cover for one result: the search it belongs to, the catalog id of the track and a local art route path. Null for
   anything else, so a message with a remote address or the wrong field names changes nothing. */
export function cleanSearchArt(p) {
 if (!p || typeof p !== 'object' || Array.isArray(p)) return null;
 const queryId = own(p, WIRE.field.queryId) ? p[WIRE.field.queryId] : undefined;
 const id = own(p, WIRE.field.trackId) ? p[WIRE.field.trackId] : undefined;
 const art = own(p, WIRE.field.coverUrl) ? artUrl(p[WIRE.field.coverUrl]) : undefined;
 if (!u32(queryId) || typeof id !== 'string' || !APPLE_ID.test(id) || art === undefined) return null;
 return {queryId, id, art};
}

const isAppleId = v => typeof v === 'string' && APPLE_ID.test(v);
const record = p => !!p && typeof p === 'object' && !Array.isArray(p);

/* The artists of songs the page has: [{id, artist, artists}]. id and artist are catalog ids; artists is every credited
   artist in Apple's order, [{id, name|null}], each id once, at most MAX_CREDITS, and always starts with artist. A name is
   kept only as plain bounded text; a bad credit is skipped. A song whose list does not start with its first artist is
   dropped whole, so a link never goes to an artist the host did not put first. An older message without the list names
   the first artist only. */
export const MAX_CREDITS = 6, MAX_CREDIT_NAME = 128;
function cleanCredits(t) {
 if (t.artists === undefined) return [{id: t.artist, name: null}];
 if (!Array.isArray(t.artists)) return null;
 const out = [];
 for (const c of t.artists) {
  if (out.length === MAX_CREDITS) break;
  if (!record(c) || !isAppleId(c.id) || out.some(x => x.id === c.id)) continue;
  const name = typeof c.name === 'string' ? c.name.trim() : '';
  out.push({id: c.id, name: name && name.length <= MAX_CREDIT_NAME ? name : null});
 }
 return out.length && out[0].id === t.artist ? out : null;
}
export function cleanTrackArtists(p) {
 if (!record(p) || !Array.isArray(p.tracks)) return [];
 const out = [];
 for (const t of p.tracks.slice(0, MAX_RESULTS)) {
  if (!record(t) || !isAppleId(t.id) || !isAppleId(t.artist)) continue;
  const artists = cleanCredits(t);
  if (artists) out.push({id: t.id, artist: t.artist, artists});
 }
 return out;
}

/* A release date as the host sends it, YYYY-MM-DD, or null. A date that is not on the calendar is no date. */
export function cleanReleased(v) {
 if (typeof v !== 'string') return null;
 const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(v);
 if (!m) return null;
 const y = +m[1], mo = +m[2], d = +m[3];
 if (y < 1000 || y > 2999 || mo < 1 || mo > 12 || d < 1 || d > new Date(Date.UTC(y, mo, 0)).getUTCDate()) return null;
 return v;
}
const cleanYear = v => Number.isInteger(v) && v >= 1000 && v <= 2999 ? v : null;

/* One album of an artist page, or null: a catalog id and a name, and the year, whole date and song count when they are sane. */
function cleanAlbum(a) {
 if (!record(a) || !isAppleId(a.id)) return null;
 const title = str(a.name).trim();
 if (!title) return null;
 return {id: a.id, name: title, year: Number.isInteger(a.year) && a.year > 0 && a.year < 10000 ? a.year : null, released: cleanReleased(a.released), trackCount: Number.isInteger(a.trackCount) && a.trackCount > 0 && a.trackCount < 10000 ? a.trackCount : null, art: undefined};
}

/* One artist page: the request it answers, the artist, plain track metadata for the songs, plain albums, the latest release,
   similar artists and the release years of songs. Null when the message is not one. A bad song, album or artist is dropped;
   the rest stays. The latest release, similar artists and years are optional: a page without them draws without them. */
export function cleanArtistPage(p) {
 if (!record(p) || !u32(p.request) || !isAppleId(p.artist)) return null;
 const name = str(p.name).trim();
 if (!name) return null;
 const albums = [], seen = new Set();
 for (const a of (Array.isArray(p.albums) ? p.albums : []).slice(0, MAX_ARTIST_ALBUMS)) {
  const album = cleanAlbum(a);
  if (!album || seen.has(album.id)) continue;
  seen.add(album.id);
  albums.push(album);
 }
 const latest = cleanAlbum(p.latest);
 const similar = [], known = new Set([p.artist]);
 for (const a of (Array.isArray(p.similar) ? p.similar : []).slice(0, MAX_ARTIST_SIMILAR)) {
  if (!record(a) || !isAppleId(a.id) || known.has(a.id)) continue;
  const title = str(a.name).trim();
  if (!title) continue;
  known.add(a.id);
  similar.push({id: a.id, name: title, art: undefined});
 }
 const songs = cleanTracks(p.songs).slice(0, MAX_ARTIST_SONGS);
 // A year belongs to a song the page has, and counts once.
 const have = new Set(songs.map(t => t.identity.catalog)), years = new Map();
 for (const y of (Array.isArray(p.years) ? p.years : []).slice(0, MAX_ARTIST_SONGS)) {
  if (record(y) && isAppleId(y.id) && have.has(y.id) && !years.has(y.id) && cleanYear(y.year) !== null) years.set(y.id, y.year);
 }
 return {request: p.request, artist: p.artist, name, songs, albums, latest, similar, years};
}

/* One picture on an artist page: the page request, what it is for, the catalog id and a local art route path. */
export function cleanArtistArt(p) {
 if (!record(p) || !u32(p.request) || !ARTIST_ART_KINDS.includes(p.kind) || !isAppleId(p.id)) return null;
 const art = own(p, WIRE.field.coverUrl) ? artUrl(p[WIRE.field.coverUrl]) : undefined;
 return art === undefined ? null : {request: p.request, kind: p.kind, id: p.id, art};
}

/* A failed artist page: the request it answers and a known code. An unknown code still ends the request, as unavailable. */
export function cleanArtistFailed(p) {
 if (!record(p) || !u32(p.request)) return null;
 return {request: p.request, code: ARTIST_FAILURES.includes(p.code) ? p.code : 'appleUnavailable'};
}

/* Similar artists mix (added to the contract):
     appleMix {seed, artist}                     seed is the catalog id of the seed song, artist the credited catalog artist
                                                 the host already named; both are checked again by the host
     appleMix {request, tracks}                  the answer: request is the id of the appleMix message, tracks are plain
                                                 catalog track metadata, seed song first, at most 25
     appleMixFailed {request, code}              code is one of MIX_FAILURES; an unknown code ends the request as unavailable */
export const MIX_FAILURES = ['appleUnavailable', 'appleBusy', 'notFound', 'notListed', 'empty'];
export function cleanMix(p) {
 if (!record(p) || !u32(p.request) || !Array.isArray(p.tracks)) return null;
 return {request: p.request, tracks: cleanTracks(p.tracks)};
}
export function cleanMixFailed(p) {
 if (!record(p) || !u32(p.request)) return null;
 return {request: p.request, code: MIX_FAILURES.includes(p.code) ? p.code : 'appleUnavailable'};
}

/* ---------- Home and Library browse (PR #68 contract) ----------
   Page to host:
     appleBrowse {view, detail?, cursor?, refresh}   view is one of BROWSE_VIEWS; detail is a typed reference the host issued
                                                    (provider appleMusic, namespace catalog|library, kind album|playlist|shelf,
                                                    id an opaque handle); cursor is an opaque handle from next_cursor; refresh
                                                    is always present and never true together with a cursor
   Host to page:
     appleBrowseState {provider, generation, enabled}          enabled has one flag per view; generation rises when the account
                                                                or storefront changes and every older page and handle is void
     appleBrowsePage {id, provider, generation, view, detail?, collection, items, next_cursor?}
                                                                id is the appleBrowse message id; at most 25 items, each a song
                                                                row, a card or a shelf of at most 10 song rows and cards
                                                                A catalog playlist card may carry catalogId, Apple's stable
                                                                catalog playlist id as non-reference metadata (safe id text,
                                                                never a host handle or address).
     appleBrowseFailed {id, provider, generation, view, detail?, code}   code is one of BROWSE_FAILURES
     appleBrowseArt {provider, generation, collection, art_key, resource_id, art_url}
                                                                the cover of one row or card, sent after its page: art_key is the
                                                                artKey that item carried, resource_id its occurrenceKey (a song row)
                                                                or its reference id (a card), art_url a local art route path
   Song rows and cards may carry artKey, an opaque handle of the same form as the others. It names a cover the host may send
   later; it is never a URL. No URL, raw body, token or API path crosses here. Handles are short opaque strings the page only
   echoes back. */
export const BROWSE_VIEWS = ['recommendations', 'recent', 'librarySongs', 'libraryAlbums', 'libraryArtists', 'favorites', 'libraryPlaylists', 'playlistTracks', 'albumTracks', 'artistAlbums', 'search'];
export const BROWSE_FAILURES = ['timeout', 'busy', 'offline', 'forbidden', 'expired', 'malformed', 'notConnected', 'notFound', 'invalidRequest', 'stale', 'unavailable', 'favoritesUnavailable'];
export const ROW_AVAILABILITY = ['playable', 'unavailable', 'uploadOnly'];
export const REF_NAMESPACES = ['catalog', 'library'];
export const REF_KINDS = ['album', 'playlist', 'artist', 'shelf'];
export const MAX_BROWSE_ROWS = 25;
export const MAX_SHELF_ITEMS = 10;
export const MAX_HANDLE_BYTES = 64;
export const MAX_CARD_TEXT = 512;
export const MAX_ROW_TEXT = 256;
export const HANDLE = /^[A-Za-z0-9_-]{1,64}$/;
const handle = v => typeof v === 'string' && HANDLE.test(v);
const gen = v => Number.isSafeInteger(v) && v >= 0;
const clip = (v, max) => typeof v === 'string' ? v.slice(0, max) : '';
const MAX_GENRE = 40;
/* Apple's stable catalog playlist id as metadata: the same closed safe-id form as other catalog ids, never a reference. */
export const isCatalogId = v => typeof v === 'string' && APPLE_ID.test(v) && !v.includes('..');

/* A playlist genre from Apple's own data. `"Apple Music: rock"` carries the genre after the provider prefix; keep the
   supplied word and title-case it (`Rock`), never invent one. Anything else is not a genre. */
export function genreFromSubtitle(subtitle) {
 if (typeof subtitle !== 'string') return undefined;
 const m = /^\s*Apple\s+Music\s*:\s*(.+?)\s*$/i.exec(subtitle);
 if (!m) return undefined;
 const text = m[1].replace(/\s+/g, ' ').trim();
 if (!text || text.length > MAX_GENRE || /[\u0000-\u001f\u007f]/.test(text)) return undefined;
 return text.replace(/(^|[\s/-])(\p{L})/gu, (_, pre, ch) => pre + ch.toUpperCase());
}
export function cleanGenre(value) {
 if (typeof value !== 'string') return undefined;
 const text = value.replace(/\s+/g, ' ').trim();
 if (!text || text.length > MAX_GENRE || /[\u0000-\u001f\u007f]/.test(text)) return undefined;
 return text;
}

/* A typed reference the host issued, or null. Only an Apple Music reference of a kind the page can open is kept; the four
   fields are copied, so an extra field never travels back to the host. */
export function cleanRef(r) {
 if (!record(r) || r.provider !== 'appleMusic' || !REF_NAMESPACES.includes(r.namespace) || !REF_KINDS.includes(r.kind) || !handle(r.id)) return null;
 return {provider: 'appleMusic', namespace: r.namespace, kind: r.kind, id: r.id};
}
export const refKey = r => r ? r.namespace + '.' + r.kind + '.' + r.id : '';
export const sameRef = (a, b) => (!a && !b) || (!!a && !!b && refKey(a) === refKey(b));

/* The exact appleBrowse payload, or null when the shape would be refused. The host checks it again. */
export function browsePayload(view, detail = null, cursor = null, refresh = false, query = undefined) {
 if (view === 'search') {
  if (detail || cursor || typeof query !== 'string' || !query.trim() || /[\x00-\x1f\x7f]/.test(query) || new TextEncoder().encode(query).length > 256) return null;
  return {view, query:query.trim(), refresh:!!refresh};
 }
 if (query !== undefined) return null;
 if (!BROWSE_VIEWS.includes(view)) return null;
 const ref = detail ? cleanRef(detail) : null;
 if (detail && !ref) return null;
 if ((view === 'playlistTracks' || view === 'albumTracks' || view === 'artistAlbums') && !ref) return null;
 if (ref && view !== 'recommendations' && view !== 'playlistTracks' && view !== 'albumTracks' && view !== 'artistAlbums') return null;
 if (cursor !== null && (!handle(cursor) || refresh)) return null;
 const p = {view};
 if (ref) p.detail = ref;
 if (cursor !== null) p.cursor = cursor;
 p.refresh = !!refresh;
 return p;
}

/* Which collections the account may read, or null when the message is not a browse state. */
export function cleanBrowseState(p) {
 if (!record(p) || p.provider !== 'appleMusic' || !gen(p.generation) || !record(p.enabled)) return null;
 const enabled = {};
 for (const v of BROWSE_VIEWS) enabled[v] = p.enabled[v] === true;
 return {generation: p.generation, enabled};
}

/* One song row: plain track metadata with an Apple identity, its availability, a scoped occurrence key and its position. */
function cleanRow(t) {
 if (!record(t) || !handle(t.occurrenceKey) || !u32(t.position) || !ROW_AVAILABILITY.includes(t.availability) || !record(t.track)) return null;
 const tr = t.track, identity = cleanIdentity(tr.identity);
 if (!identity || (identity.catalog === undefined && identity.libraryUpload === undefined)) return null;
 const title = clip(tr.title, MAX_ROW_TEXT).trim();
 if (!title) return null;
 // Only a catalog song can be playable: the page never offers Play for an upload, whatever the row says.
 const availability = identity.catalog === undefined && t.availability === 'playable' ? 'uploadOnly' : t.availability;
 const ms = Number.isFinite(tr.durationMs) ? Math.round(tr.durationMs) : 0;
 const row = {kind: 'song', key: t.occurrenceKey, position: t.position, availability, track: {identity, title, artist: clip(tr.artist, MAX_ROW_TEXT), album: clip(tr.album, MAX_ROW_TEXT) || null, durationMs: ms > 0 ? Math.min(ms, 86400000) : null, libraryId: null}};
 if (handle(t.artKey)) row.artKey = t.artKey;
 return row;
}
function cleanCard(c) {
 const ref = record(c) ? cleanRef(c.reference) : null;
 if (!ref || ref.kind === 'shelf') return null;
 const title = clip(c.title, MAX_CARD_TEXT).trim();
 if (!title) return null;
 const sub = clip(c.subtitle, MAX_CARD_TEXT).trim();
 const card = {kind: 'card', ref, title, subtitle: sub || null, trackCount: u32(c.trackCount) && c.trackCount > 0 && c.trackCount < 100000 ? c.trackCount : null};
 const genre = genreFromSubtitle(sub);
 if (genre) card.genre = genre;
 if (ref.namespace === 'catalog' && ref.kind === 'playlist' && isCatalogId(c.catalogId)) card.catalogId = c.catalogId;
 if (handle(c.artKey)) card.artKey = c.artKey;
 return card;
}
/* A shelf keeps its title as Apple gave it (possibly empty: the page then does not name it) and at most MAX_SHELF_ITEMS song
   rows and cards. A shelf never nests another shelf. */
function cleanShelf(s, search = false) {
 const ref = record(s) ? cleanRef(s.reference) : null;
 if (!ref || ref.kind !== 'shelf') return null;
 const items = [];
 for (const it of (Array.isArray(s.items) ? s.items : []).slice(0, search ? 25 : MAX_SHELF_ITEMS)) {
  const x = record(it) ? (it.kind === 'song' ? cleanRow(it) : it.kind === 'card' ? cleanCard(it) : null) : null;
  if (search && x?.kind === 'card') {
   if (x.ref.namespace !== 'catalog' || !isAppleId(it.catalogId)) continue;
   x.catalogId = it.catalogId;
   if (x.ref.kind === 'album' && Number.isInteger(it.year) && it.year >= 1000 && it.year < 3000) x.year = it.year;
  }
  if (x) items.push(x);
 }
 return {kind: 'shelf', ref, title: clip(s.title, MAX_CARD_TEXT).trim(), items};
}
export function cleanBrowseItems(list) {
 const out = [];
 for (const it of (Array.isArray(list) ? list : []).slice(0, MAX_BROWSE_ROWS)) {
  if (!record(it)) continue;
  const x = it.kind === 'song' ? cleanRow(it) : it.kind === 'card' ? cleanCard(it) : it.kind === 'shelf' ? cleanShelf(it) : null;
  if (x) out.push(x);
 }
 return out;
}
const scopeOf = p => {
 if (!u32(p.id) || p.provider !== 'appleMusic' || !gen(p.generation) || !BROWSE_VIEWS.includes(p.view)) return null;
 let detail = null;
 if (p.detail !== undefined && p.detail !== null) { detail = cleanRef(p.detail); if (!detail) return null; }
 return {id: p.id, generation: p.generation, view: p.view, detail};
};
/* One page, or null. A bad item is dropped and the rest stays; a bad cursor means there is no verified next page. */
export function cleanBrowsePage(p) {
 if (!record(p)) return null;
 const s = scopeOf(p);
 if (!s) return null;
 const c = p.collection;
 if (!record(c) || c.provider !== 'appleMusic' || !handle(c.key) || !gen(c.revision)) return null;
 if (s.view === 'search') {
  if (s.detail || p.next_cursor != null || !Array.isArray(p.items)) return null;
  const items = p.items.slice(0,4).filter(it => it?.kind === 'shelf').map(it => cleanShelf(it,true)).filter(Boolean);
  return {...s, collection:{key:c.key,revision:c.revision},items,cursor:null};
 }
 const out = {...s, collection: {key: c.key, revision: c.revision}, items: cleanBrowseItems(p.items), cursor: handle(p.next_cursor) ? p.next_cursor : null};
 if (u32(p.total) && p.total <= 1000000) out.total = p.total;
 return out;
}
/* A failed page: its scope and a known code. An unknown code still ends the request, as unavailable. */
export function cleanBrowseFailed(p) {
 if (!record(p)) return null;
 const s = scopeOf(p);
 return s ? {...s, code: BROWSE_FAILURES.includes(p.code) ? p.code : 'unavailable'} : null;
}

/* One browse cover, or null. The fields are exactly these six: an extra field, another provider, a bad handle or anything
   but a local art route path drops the whole message, so a remote address never reaches an image. */
const BROWSE_ART_FIELDS = ['provider', 'generation', 'collection', 'art_key', 'resource_id', 'art_url'];
export function cleanBrowseArt(p) {
 if (!record(p) || Object.keys(p).some(k => !BROWSE_ART_FIELDS.includes(k))) return null;
 if (p.provider !== 'appleMusic' || !gen(p.generation) || !handle(p.art_key) || !handle(p.resource_id)) return null;
 const c = p.collection;
 if (!record(c) || c.provider !== 'appleMusic' || !handle(c.key) || !gen(c.revision)) return null;
 const art = own(p, 'art_url') ? artUrl(p.art_url) : undefined;
 if (art === undefined) return null;
 return {generation: p.generation, collection: {key: c.key, revision: c.revision}, artKey: p.art_key, resourceId: p.resource_id, art};
}
/* A real track count for one playlist card of a live page, or null. Exactly these six fields; the host already checked
   that the card and page scope exist. */
const BROWSE_META_FIELDS = ['provider', 'generation', 'collection', 'resource_id', 'track_count'];
export function cleanBrowseMeta(p) {
 if (!record(p) || Object.keys(p).some(k => !BROWSE_META_FIELDS.includes(k))) return null;
 if (p.provider !== 'appleMusic' || !gen(p.generation) || !handle(p.resource_id) || !u32(p.track_count) || p.track_count > 1000000) return null;
 const c = p.collection;
 if (!record(c) || c.provider !== 'appleMusic' || !handle(c.key) || !gen(c.revision)) return null;
 return {generation: p.generation, collection: {key: c.key, revision: c.revision}, resourceId: p.resource_id, trackCount: p.track_count};
}

/* Large covers (added to the contract above):
     appleHiResArt {art_url}                   page to host: the local art path of a cover the page shows large; never an address
     appleHiResArt {request, art_url, hires_url}   host to page: request is the id of that message, art_url the path asked
                                               for and hires_url the local path of its high-resolution form. A request that
                                               fails gets no answer: the page keeps the cover it shows.
   One answer, or null. Exactly these three fields; anything but local art route paths drops the whole message. */
const HIRES_FIELDS = ['request', 'art_url', 'hires_url'];
export function cleanHiResArt(p) {
 if (!record(p) || Object.keys(p).some(k => !HIRES_FIELDS.includes(k)) || !u32(p.request)) return null;
 const art = own(p, 'art_url') ? artUrl(p.art_url) : undefined;
 const hiRes = own(p, 'hires_url') ? artUrl(p.hires_url) : undefined;
 return art && hiRes ? {request: p.request, art, hiRes} : null;
}

/* The query as the host takes it: at most MAX_QUERY_BYTES of UTF-8. */
export function clipQuery(text) {
 const enc = new TextEncoder();
 let q = String(text ?? '').trim();
 while (enc.encode(q).length > MAX_QUERY_BYTES) q = q.slice(0, -1);
 return q;
}
