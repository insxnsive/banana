// Apple Music on Library, Liked songs and Apple playlist/album details: source and section routes in history, real
// browse pages in Apple rows next to the unchanged local views, the sidebar's Apple Music library playlist rows, Favorites
// withheld or shown honestly, detail headers from known values only, upload-only rows, duplicate occurrences, queueing,
// account clear, focus, announcing, escaping and layout guards. All host data here is synthetic.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { installEnv } from './env.mjs';

const env = installEnv();
globalThis.innerWidth = 1920; globalThis.innerHeight = 1080;
const { onBridge, A, QUEUE_CAP } = await import('../../ui/js/host.js');
const { S, Lib, song, loadLibrary, store, KEY, APPLE_SAVED_KEY, save, flushSave } = await import('../../ui/js/state.js');
const { DEMO } = await import('../../ui/js/demo.js');
loadLibrary(DEMO);
const wire = await import('../../ui/js/logic/appleWire.js');
const words = await import('../../ui/js/logic/appleText.js');
const libLogic = await import('../../ui/js/logic/appleLibrary.js');
const browse = await import('../../ui/js/appleBrowse.js');
const { AB, browseAct, browseRowPlay } = browse;
const providers = await import('../../ui/js/providers.js');
const { SIDEBAR, connectedServices, multiService, resetProviderState } = providers;
const router = await import('../../ui/js/router.js');
const { setRoute, go, back, fwd, backStack, fwdStack } = router;
const { renderView } = await import('../../ui/js/views/index.js');
const { viewLibrary, viewLiked, localLikedIds } = await import('../../ui/js/views/library.js');
const { renderPlaylists, PLS, applyPlaylistMenuChoice, playlistMenuItems, renderPlSearch } = await import('../../ui/js/views/sidebar.js');
const { openSettingsAt, closeSettings } = await import('../../ui/js/views/settings.js');
const { esc } = await import('../../ui/js/ui/dom.js');
const rowMenus = await import('../../ui/js/rowMenus.js');

const L = words.LIBRARY_LINES, W = words.BROWSE_LINES;
// As main.js wires it: the browse layer redraws the sidebar when its Apple rows change.
AB.onSidebar = renderPlaylists;
const BAD = '"><img src=x onerror=alert(1)>';
const ESCAPED = '&quot;&gt;&lt;img src=x onerror=alert(1)&gt;';
const read = rel => readFileSync(new URL('../../' + rel, import.meta.url), 'utf8');
const view = () => env.el('#view').innerHTML;
env.el('#view').clientWidth = 1340;

let nextId = 700;
const sentLog = [];
window.banana.appleBrowse = payload => { const id = ++nextId; env.calls.push(['appleBrowse', payload]); sentLog.push([id, payload]); return id; };
const browses = () => env.calls.filter(c => c[0] === 'appleBrowse').map(c => c[1]);
const lastId = v => { for (let i = sentLog.length - 1; i >= 0; i--) if (sentLog[i][1].view === v) return sentLog[i][0]; return null; };

const ALL = { recommendations: true, recent: true, librarySongs: true, favorites: false, libraryPlaylists: true, libraryAlbums: false, libraryArtists: false, playlistTracks: true, albumTracks: true, artistAlbums: false, search: false, genres: false, charts: false };
let GEN = 10;
const status = (state, extra = {}) => onBridge({ op: 'appleStatus', payload: { state, ...extra } });
const bstate = (generation = GEN, enabled = ALL) => onBridge({ op: 'appleBrowseState', payload: { provider: 'appleMusic', generation, enabled } });
const ref = (kind, id, ns = 'catalog') => ({ provider: 'appleMusic', namespace: ns, kind, id });
const track = (n, extra = {}) => ({ identity: { catalog: 'c' + n }, libraryId: null, title: 'Song ' + n, artist: 'Artist ' + n, album: 'Album ' + n, durationMs: 200000, ...extra });
let occ = 0;
const songRow = (n, { pos, key, title, artist, album, ms, availability = 'playable', identity } = {}) => ({
 kind: 'song', occurrenceKey: key || ('w' + (++occ)), position: pos !== undefined ? pos : ++occ, availability,
 track: { identity: identity || { catalog: 'c' + n }, libraryId: null, title: title || ('Song ' + n), artist: artist || ('Artist ' + n), album: album === undefined ? ('Album ' + n) : album, durationMs: ms === undefined ? 200000 : ms }
});
const card = (kind, id, title, subtitle, extra = {}) => ({ kind: 'card', reference: ref(kind, id, extra.ns || 'catalog'), title, subtitle: subtitle === undefined ? ('Sub ' + id) : subtitle, trackCount: extra.trackCount === undefined ? null : extra.trackCount, ...(extra.catalogId !== undefined ? { catalogId: extra.catalogId } : {}) });
const shelf = (id, title, items) => ({ kind: 'shelf', reference: ref('shelf', id), title, items });
const colByView = new Map();
/* A page for the first read of a view gets a fresh collection key; a next page (extra.more) keeps the key of the
   collection already loading, as the host does. */
const page = (id, v, items, extra = {}) => {
 const { more, hold, ...rest } = extra;
 const key = more ? colByView.get(v) : 'k' + id;
 colByView.set(v, key);
 // The page asks for a next page by itself only after the host's cooldown. That wait is over at once here, unless hold
 // leaves it to the test's own clock.
 const waits = [], real = globalThis.setTimeout;
 if (!hold) globalThis.setTimeout = (f, ms, ...a) => {
  if (ms !== browse.BROWSE_FOLLOW_MS) return real(f, ms, ...a);
  const t = {};
  // The helper advances sidebar follows as before; newer quiet Library first-load follows can be stepped explicitly by
  // a test through hold or by calling the saved timer.
  if (v === browse.SIDEBAR_VIEW) waits.push([t, f]);
  return t;
 };
 try { answer(); } finally { globalThis.setTimeout = real; }
 for (const [t, f] of waits) if ([...AB.cols.values()].some(e => e.follow === t)) f();
 function answer() { onBridge({ op: 'appleBrowsePage', payload: { id, provider: 'appleMusic', generation: GEN, view: v, collection: { provider: 'appleMusic', key, revision: 0 }, items, ...rest } }); }
};
const failed = (id, v, code, extra = {}) => onBridge({ op: 'appleBrowseFailed', payload: { id, provider: 'appleMusic', generation: GEN, view: v, code, ...extra } });
const escRe = s => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const tok = (act, label) => { const m = new RegExp('data-act="' + act + '" data-ai="(a\\d+)"[^>]*aria-label="' + escRe(label) + '"').exec(view()); assert.ok(m, act + ' ' + label + ' is drawn'); return m[1]; };
const el = (ai, expanded = 'false') => ({ dataset: { ai }, getAttribute: () => expanded, getBoundingClientRect: () => ({ left: 0, right: 0, top: 0, bottom: 0 }), setAttribute() {}, focus() {} });
const tableOf = html => /<table class="tt covers atable"[^]*?<\/table>/.exec(html)[0];
const titlesOf = html => [...tableOf(html).matchAll(/<div class="tl ellipsis">([^<]*)<\/div>/g)].map(m => m[1]);

/* Runs f with the view answering [data-fk="k"] and [data-fk^="k"] from the markup it has actually drawn, in document
   order, and with the page heading recordable. Returns what took focus. */
function withDrawnFocus(f) {
 const v = env.el('#view'), h1 = env.el('#view h1'), focused = [], real = v.querySelector;
 v.querySelector = sel => {
  const m = /^\[data-fk(\^?)="([^"]*)"\]$/.exec(sel);
  if (!m) return null;
  for (const t of v.innerHTML.matchAll(/<(\w+)\b([^>]*)>/g)) {
   const fk = /\bdata-fk="([^"]*)"/.exec(t[2]);
   if (fk && (m[1] ? fk[1].startsWith(m[2]) : fk[1] === m[2])) return { tag: t[1], focus: () => focused.push([t[1], fk[1]]) };
  }
  return null;
 };
 h1.focus = () => focused.push(['h1']);
 document.activeElement = document.body;
 try { f(); } finally { v.querySelector = real; h1.focus = () => {}; document.activeElement = null; }
 return focused;
}

/* A fresh connected Apple account on Library (PC) with the browse state already in. The only request out is the sidebar's
   library playlists read (still unanswered, its id kept for lastId('libraryPlaylists')); browses() starts empty. */
function connectApple(enabled = ALL) {
 resetProviderState();
 setRoute({ name: 'library', source: 'pc' });
 loadLibrary(DEMO);
 status('unavailable'); status('connected');
 GEN++;
 env.take(); sentLog.length = 0;
 bstate(GEN, enabled);
 env.take();
 return GEN;
}
function openLibrary(section = 'songs', source = 'apple') { go(libLogic.libRoute(source, section)); }
function openLiked(filter = 'all') { go(libLogic.likedRoute(filter)); }
/* Connected Home with both feeds answered, so Home cards can start stale-reference recovery journeys. */
function openHome(recItems, recentItems = []) {
 connectApple({ ...ALL });
 setRoute({ name: 'home' });
 env.take(); sentLog.length = 0;
 renderView({ keepFocus: true });
 const rec = lastId('recommendations'), recent = lastId('recent');
 page(recent, 'recent', recentItems);
 page(rec, 'recommendations', recItems);
 return { rec, recent };
}

// ---------- pure rules and the page wire ----------

test('library views, sections and references are cleaned and gated; Favorites states are explicit', () => {
 assert.deepEqual(wire.BROWSE_VIEWS, ['recommendations', 'recent', 'librarySongs', 'libraryAlbums', 'libraryArtists', 'favorites', 'libraryPlaylists', 'playlistTracks', 'albumTracks', 'artistAlbums', 'search', 'genres', 'charts']);
 assert.ok(wire.REF_KINDS.includes('artist'), 'artist cards can carry a typed reference');
 assert.deepEqual(wire.browsePayload('librarySongs'), { view: 'librarySongs', refresh: false });
 assert.deepEqual(wire.browsePayload('libraryPlaylists', null, 'k2'), { view: 'libraryPlaylists', cursor: 'k2', refresh: false });
 assert.equal(wire.browsePayload('libraryAlbums', ref('album', 'a1')), null, 'album/artist lists are plain pages, never named details');
 assert.deepEqual(wire.browsePayload('artistAlbums', ref('artist', 'lib1', 'library'), null, true), { view: 'artistAlbums', detail: ref('artist', 'lib1', 'library'), refresh: true });
 assert.equal(wire.browsePayload('artistAlbums'), null, 'artist albums requires the library artist reference');
 assert.deepEqual(Object.keys(wire.cleanBrowseState({ provider: 'appleMusic', generation: 1, enabled: ALL }).enabled).sort(), Object.keys(ALL).sort());
 // Meta pages may carry Apple's own total; metadata events carry one real playlist count.
 const pageBase = { id: 5, provider: 'appleMusic', generation: 1, view: 'librarySongs', collection: { provider: 'appleMusic', key: 'c1', revision: 2 }, items: [] };
 assert.equal(wire.cleanBrowsePage({ ...pageBase, total: 1245 }).total, 1245);
 assert.equal(wire.cleanBrowsePage({ ...pageBase, total: 'many' }).total, undefined);
 const metaBase = { provider: 'appleMusic', generation: 1, collection: { provider: 'appleMusic', key: 'c1', revision: 2 }, resource_id: 'r1', track_count: 12 };
 assert.deepEqual(wire.cleanBrowseMeta(metaBase), { generation: 1, collection: { key: 'c1', revision: 2 }, resourceId: 'r1', trackCount: 12 });
 assert.equal(wire.cleanBrowseMeta({ ...metaBase, provider: 'fixture' }), null);
 assert.equal(wire.cleanBrowseMeta({ ...metaBase, extra: 1 }), null);
 assert.equal(wire.cleanBrowseMeta({ ...metaBase, track_count: -1 }), null);
 assert.equal(libLogic.cleanLibSource('nope'), 'pc');
 assert.equal(libLogic.cleanLibSection('nope'), 'songs');
 assert.equal(libLogic.cleanLikedFilter('nope'), 'all');
 assert.deepEqual(libLogic.libRoute('pc', 'playlists'), { name: 'library', source: 'pc' });
 assert.deepEqual(libLogic.libRoute('apple', 'playlists'), { name: 'library', source: 'apple', section: 'playlists' });
 assert.deepEqual(libLogic.libState({ name: 'library' }), { source: 'pc', section: null });
 assert.deepEqual(libLogic.libState({ name: 'library', source: 'apple', section: 'playlists' }), { source: 'apple', section: 'playlists' });
 assert.deepEqual(libLogic.likedState({ name: 'liked' }), { filter: 'all' });
 assert.deepEqual(libLogic.likedState({ name: 'liked', filter: 'apple' }), { filter: 'apple' });
 // Songs and Playlists are the confirmed reads; Albums and Artists appear only when flagged on.
 assert.deepEqual(libLogic.sectionsFor(null), []);
 assert.deepEqual(libLogic.sectionsFor({ ...ALL, favorites: true }), ['songs', 'playlists']);
 assert.deepEqual(libLogic.sectionsFor({ ...ALL, libraryAlbums: true, libraryArtists: true }), ['songs', 'albums', 'artists', 'playlists']);
 assert.equal(libLogic.activeSection('artists', ['songs', 'playlists']), 'songs');
 assert.equal(libLogic.activeSection('playlists', ['songs', 'playlists']), 'playlists');
 // Favorites states: off, signed out, waiting, withheld, loading, failed, empty, done.
 assert.equal(libLogic.favoritesState({ appleOn: false }), 'off');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: false }), 'signedOut');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: true, enabled: null, entry: null }), 'loading');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: true, enabled: null, entry: null, supported: false }), 'unavailable');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: true, enabled: { ...ALL, favorites: false }, entry: null }), 'unavailable');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: true, enabled: { ...ALL, favorites: true }, entry: null }), 'loading');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: true, enabled: { ...ALL, favorites: true }, entry: { state: 'failed', error: 'favoritesUnavailable' } }), 'unavailable');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: true, enabled: { ...ALL, favorites: true }, entry: { state: 'failed', error: 'offline' } }), 'failed');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: true, enabled: { ...ALL, favorites: true }, entry: { state: 'done', items: [] } }), 'empty');
 assert.equal(libLogic.favoritesState({ appleOn: true, connected: true, enabled: { ...ALL, favorites: true }, entry: { state: 'done', items: [{}] } }), 'done');
 // Detail header and section counts stay bounded on every page: the wire cannot distinguish exhaustion from trimming.
 const r = { ref: ref('playlist', 'p1', 'library'), title: 'Mix', sub: 'Curator' };
 let m = libLogic.detailMeta(r, { state: 'done', cursor: 'k2', items: [{ kind: 'song', track: { durationMs: 200000 } }, { kind: 'song', track: { durationMs: 240000 } }] });
 assert.deepEqual(m.chips, ['2 songs shown']);
 assert.equal(m.footer, '');
 assert.equal(m.kind, 'Playlist');
 m = libLogic.detailMeta(r, { state: 'done', cursor: null, items: [{ kind: 'song', track: { durationMs: 200000 } }, { kind: 'song', track: { durationMs: 240000 } }] });
 assert.deepEqual(m.chips, ['2 songs shown'], 'a null cursor never proves completeness');
 assert.equal(m.footer, '', 'and never gives a total');
 m = libLogic.detailMeta(r, { state: 'done', cursor: null, items: [{ kind: 'song', track: { durationMs: 200000 } }, { kind: 'song', track: { durationMs: 0 } }] });
 assert.deepEqual(m.chips, ['2 songs shown'], 'loaded counts stay neutral with unknown durations too');
 assert.equal(m.footer, '');

 assert.equal(libLogic.detailMeta(r, { state: 'done', cursor: null, items: [{ kind: 'song', track: { durationMs: 200000 } }, { kind: 'song', track: { durationMs: 0 } }] }).chips.join(), '2 songs shown');
 // A supplied `Apple Music: rock` curator line becomes a title-cased genre chip, never a raw byline; real bylines stay.
 const doneSongs = { state: 'done', items: [{ kind: 'song', track: { durationMs: 200000 } }, { kind: 'song', track: { durationMs: 240000 } }] };
 const rockMeta = libLogic.detailMeta({ ...r, sub: 'Apple Music: rock' }, doneSongs);
 assert.deepEqual(rockMeta.chips, ['2 songs shown', 'Rock']);
 assert.equal(rockMeta.byline, '');
 assert.equal(rockMeta.genre, 'Rock');
 assert.equal(wire.genreFromSubtitle('Apple Music: rock'), 'Rock');
 assert.equal(wire.genreFromSubtitle('  apple music :  hip-hop  '), 'Hip-Hop');
 assert.equal(wire.genreFromSubtitle('Curated by Sam'), undefined);
 assert.equal(wire.genreFromSubtitle('Apple Music:'), undefined);
 let bylineMeta = libLogic.detailMeta({ ...r, sub: 'Curated by Sam' }, doneSongs);
 assert.equal(bylineMeta.byline, 'Curated by Sam');
 assert.equal(bylineMeta.genre, '');
 assert.deepEqual(bylineMeta.chips, ['2 songs shown']);
 bylineMeta = libLogic.detailMeta({ ...r, sub: 'Curated by Sam', genre: 'Rock' }, doneSongs);
 assert.equal(bylineMeta.byline, 'Curated by Sam');
 assert.equal(bylineMeta.genre, 'Rock');
 assert.deepEqual(bylineMeta.chips, ['2 songs shown', 'Rock']);
 const noMeta = libLogic.detailMeta({ ...r, sub: null }, doneSongs);
 assert.equal(noMeta.byline, '');
 assert.equal(noMeta.genre, '');
 assert.deepEqual(noMeta.chips, ['2 songs shown']);
 const [rockCard] = wire.cleanBrowseItems([card('playlist', 'g1', 'Rock: hits de 2025', 'Apple Music: rock', { ns: 'catalog' })]);
 assert.equal(rockCard.subtitle, 'Apple Music: rock', 'the supplied subtitle stays for relinking');
 assert.equal(rockCard.genre, 'Rock');
 assert.equal(wire.cleanBrowseItems([card('playlist', 'g2', 'Road Trip', 'Curated by Sam')])[0].genre, undefined);
 const [catalogCard] = wire.cleanBrowseItems([card('playlist', 'c9', 'Mix', null, { catalogId: 'pl.9' })]);
 assert.equal(catalogCard.catalogId, 'pl.9', 'a catalog playlist card keeps its stable catalog id as metadata');
 assert.equal(wire.cleanBrowseItems([card('playlist', 'c10', 'Mix', null, { catalogId: 'bad/../id' })])[0].catalogId, undefined, 'an unsafe catalog id is dropped');
 assert.equal(wire.cleanBrowseItems([card('playlist', 'l9', 'My list', null, { ns: 'library', catalogId: 'pl.9' })])[0].catalogId, undefined, 'library playlists never carry a catalog id');
 // Saved catalog playlists keep metadata only, never host references; library playlists and old library refs are refused.
 const legacy = { id: 'appleSaved:1', ref: ref('playlist', 'old', 'catalog'), title: 'Rock: hits de 2025', subtitle: 'Apple Music: rock', trackCount: 25, savedAt: 10 };
 const saved = libLogic.cleanSavedApplePlaylists([
  legacy,
  { id: 'bad', ref: ref('playlist', 'x'), title: 'Bad id' },
  { id: 'appleSaved:2', ref: ref('playlist', 'lib', 'library'), title: 'Library list' },
  { id: 'appleSaved:3', ref: ref('album', 'x', 'catalog'), title: 'Not a playlist' },
  { id: 'appleSaved:4', ref: ref('playlist', 'x', 'catalog'), title: '' },
  { id: 'appleSaved:1', catalog: true, title: 'Duplicate id' },
  { id: 'appleSaved:5', title: 'No catalog marker' },
  { id: 'appleSaved:6', catalog: true, title: 'Plain metadata', subtitle: null, savedAt: 2 },
  null
 ]);
 assert.equal(saved.length, 2);
 assert.deepEqual(saved[0], { id: 'appleSaved:1', title: 'Rock: hits de 2025', subtitle: 'Apple Music: rock', trackCount: 25, savedAt: 10, catalog: true, genre: 'Rock' });
 assert.equal('ref' in saved[0], false, 'the legacy host reference is dropped, never stored');
 assert.equal('ref' in saved[1], false);
 // Matching: an exact reference issued in this run wins only with matching title/subtitle; metadata needs one live card.
 const exactRef = ref('playlist', 'exact', 'catalog');
 const exactCard = { kind: 'card', ref: exactRef, title: 'Rock: hits de 2025', subtitle: 'Apple Music: rock', trackCount: 31, genre: 'Rock', art: '/art/' + 'b'.repeat(32) + '.jpg' };
 const sameMetaOther = { kind: 'card', ref: ref('playlist', 'other', 'catalog'), title: 'Rock: hits de 2025', subtitle: 'Apple Music: rock', trackCount: 26 };
 assert.deepEqual(libLogic.resolveSavedCard(saved[0], exactRef, [sameMetaOther, exactCard]).card.ref, exactRef, 'exact match outranks an earlier card with identical metadata');
 assert.equal(libLogic.resolveSavedCard(saved[0], exactRef, [sameMetaOther, exactCard]).exact, true);
 const wrongRef = ref('playlist', 'wrong-match', 'catalog');
 assert.equal(libLogic.resolveSavedCard(saved[0], wrongRef, [{ kind: 'card', ref: wrongRef, title: 'Different playlist', subtitle: 'Someone' }]), null, 'a reference whose title differs matches nothing');
 assert.equal(libLogic.resolveSavedCard(saved[0], null, [sameMetaOther, exactCard]), null, 'two cards with the same metadata are ambiguous');
 assert.equal(libLogic.resolveSavedCard(saved[0], null, [exactCard]), null, 'a record without a stable id never binds by metadata alone');
 // A stable catalog playlist id is kept as metadata, binds across a refresh and keeps same-named playlists apart.
 const stable = libLogic.cleanSavedApplePlaylists([{ id: 'appleSaved:7', catalog: true, catalogId: 'pl.rock', title: 'Rock: hits de 2025', subtitle: 'Apple Music: rock', trackCount: 25, savedAt: 12 }])[0];
 assert.equal(stable.catalogId, 'pl.rock');
 assert.equal('ref' in stable, false, 'the catalog id is metadata, not a host reference');
 assert.equal(libLogic.cleanSavedApplePlaylists([{ id: 'appleSaved:8', catalog: true, catalogId: '../bad', title: 'Bad id' }])[0].catalogId, undefined, 'an unsafe catalog id is dropped');
 const stableOther = { ...sameMetaOther, catalogId: 'pl.other' };
 const stableExact = { ...exactCard, catalogId: 'pl.rock' };
 assert.deepEqual(libLogic.resolveSavedCard(stable, null, [stableOther, stableExact]).card.ref, exactRef, 'stable catalog id binds the matching live card');
 assert.equal(libLogic.resolveSavedCard(stable, null, [stableOther]), null, 'a different catalog id with identical metadata never binds');
 assert.equal(libLogic.resolveSavedCard(stable, null, [{ ...stableExact, title: 'Changed title' }]), null, 'stable id and metadata must both match');
 const runRefs = new Map([['appleSaved:1', exactRef]]);
 const savedRow = libLogic.savedAppleRows(saved, runRefs, [sameMetaOther, exactCard], null)[0];
 assert.deepEqual([savedRow.id, savedRow.title, savedRow.source, savedRow.ref.id, savedRow.trackCount, savedRow.genre, savedRow.art], ['appleSaved:1', 'Rock: hits de 2025', 'apple', 'exact', 31, 'Rock', exactCard.art]);
 const ambiguousRow = libLogic.savedAppleRows(saved, new Map(), [sameMetaOther, exactCard], null)[0];
 assert.equal('ref' in ambiguousRow, false, 'ambiguous metadata leaves the saved row without a reference until one card is clear');
 const itemInfo = { ref: sameMetaOther.ref, title: sameMetaOther.title, subtitle: sameMetaOther.subtitle };
 assert.equal(libLogic.savedPlaylistFor(saved, itemInfo, runRefs, [sameMetaOther, exactCard]), null, 'a same-named different card is not conflated with the exact saved card');
 assert.equal(libLogic.savedPlaylistFor(saved, { ...itemInfo, ref: exactRef }, runRefs, [sameMetaOther, exactCard]), saved[0]);
 assert.equal(libLogic.savedPlaylistFor(saved, itemInfo, new Map(), [sameMetaOther]), null, 'an unbound metadata-only record is not guessed from its name');
 assert.equal(libLogic.savedPlaylistFor([stable], { ref: stableExact.ref, title: stable.title, subtitle: stable.subtitle, catalogId: 'pl.rock' }, new Map(), [stableOther, stableExact]), stable, 'a stable catalog id names the saved record');
 assert.equal(libLogic.savedPlaylistFor([stable], { ref: stableOther.ref, title: stable.title, subtitle: stable.subtitle, catalogId: 'pl.other' }, new Map(), [stableOther, stableExact]), null, 'another catalog id with the same name is not the saved record');
 assert.equal(libLogic.savedPlaylistFor(saved, { ...itemInfo, ref: ref('playlist', 'lib', 'library') }, runRefs, [sameMetaOther, exactCard]), null, 'library playlists are never save/remove targets');
 assert.equal(saved[0].ref, undefined, 'rows carry the live reference without mutating the record');

 assert.equal(libLogic.sectionMeta('songs', { state: 'done', cursor: null, items: [{ kind: 'song' }] }), '1 song loaded');
 assert.equal(libLogic.sectionMeta('songs', { state: 'done', cursor: 'n2', total: 1245, items: [{ kind: 'song' }] }), '1,245 songs', 'Apple total wins when the host received one');
 assert.equal(libLogic.sectionMeta('songs', { state: 'done', cursor: null, total: 1245, items: Array.from({ length: 10 }, () => ({ kind: 'song' })) }), '10 of 1,245 songs loaded', 'a list stopped before Apple\'s total says how many are loaded');
 assert.equal(libLogic.sectionMeta('songs', { state: 'done', cursor: null, total: 10, items: Array.from({ length: 10 }, () => ({ kind: 'song' })) }), '10 songs', 'the full total is not capped wording');
 assert.equal(libLogic.sectionMeta('songs', { state: 'done', cursor: null, total: 6200, items: Array.from({ length: browse.MAX_LIST_ITEMS }, () => ({ kind: 'song' })) }), '200 of 6,200 songs loaded', 'a capped list says how many of the real total are loaded');
 assert.equal(libLogic.sectionMeta('songs', { state: 'done', cursor: 'n2', items: Array.from({ length: 100 }, () => ({ kind: 'song' })) }), '100+ songs', 'a verified cursor is a lower bound without a total');
 assert.equal(libLogic.sectionMeta('albums', { state: 'done', cursor: null, total: 25, items: [] }), '', 'no loaded rows draws no meta');
 // Sidebar rows: one per library playlist card, in Apple's order, never a shortcut; only Apple's own count is kept.
 assert.equal('sidebarAppleRow' in libLogic, false, 'the single shortcut row is gone');
 assert.equal('APPLE_PLAYLISTS_ROW' in libLogic, false);
 const cards = wire.cleanBrowseItems([
  card('playlist', 'r1', 'Road Trip', 'Curated by Sam', { ns: 'library', trackCount: 12 }),
  card('playlist', 'r2', 'Quiet Mix', null, { ns: 'library' }),
  card('album', 'a1', 'An Album', 'Artist', { ns: 'library' }),
  card('playlist', 'r1', 'Road Trip again', 'x', { ns: 'library' })
 ]);
 cards[1].art = '/art/' + 'a'.repeat(32) + '.jpg';
 const played = new Map([['library.playlist.r2', { at: 5, twin: 'Quiet Mix\u0000\u00001' }]]);
 const rows = libLogic.sidebarAppleRows(cards, played);
 assert.deepEqual(rows.map(r => [r.id, r.title, r.sub, r.source, r.trackCount, r.order, r.played]), [
  ['apple:library.playlist.r1', 'Road Trip', 'Curated by Sam', 'apple', 12, 0, 0],
  ['apple:library.playlist.r2', 'Quiet Mix', '', 'apple', null, 1, 5]
 ], 'albums and a repeated reference are left out; an unknown count stays unknown');
 assert.equal(rows[1].art, cards[1].art, 'a cover the host sent is drawn');
 assert.equal(rows[0].art, undefined);
 assert.deepEqual(rows[0].cover, libLogic.detailCover({ title: 'Road Trip', sub: 'Curated by Sam' }).cover, 'the placeholder matches the card and the detail header');
 assert.ok(rows.every(r => !('songIds' in r)), 'an Apple row is no library playlist');
 assert.deepEqual(libLogic.sidebarAppleRows(null), []);
 assert.equal(libLogic.appleRowOpen({ name: 'appleList', view: 'playlistTracks', ref: ref('playlist', 'r1', 'library') }, rows[0]), true);
 assert.equal(libLogic.appleRowOpen({ name: 'appleList', view: 'playlistTracks', ref: ref('playlist', 'r2', 'library') }, rows[0]), false);
 assert.equal(libLogic.appleRowOpen({ name: 'library', source: 'apple', section: 'playlists' }, rows[0]), false, 'Library is not the playlist page');
});

// ---------- before Apple Music is on, or before an account ----------

test('with Apple Music off Library and Liked songs keep their exact local markup and no Apple row appears', () => {
 resetProviderState();
 setRoute({ name: 'library' });
 loadLibrary(DEMO);
 status('notInstalled');
 env.take();
 renderView({ keepFocus: true });
 const lib = view();
 assert.doesNotMatch(lib, /srctabs|Apple Music|data-act="libSource"/);
 assert.match(lib, /^<div class="pagehead"><div><h1>Library<\/h1><div class="meta">/);
 assert.match(lib, /<table class="tt covers" data-ctx="library"/);
 assert.match(lib, /data-act="like"/, 'local rows keep their hearts');
 setRoute({ name: 'liked' });
 renderView({ keepFocus: true });
 const liked = view();
 assert.doesNotMatch(liked, /likedFilter|Apple Music Favorites|data-act="likedFilter"/);
 assert.match(liked, /^<div class="pagehead"><div><h1>Liked songs<\/h1><div class="meta">/);
 assert.match(liked, /data-act="playCtx" data-ctx="liked"/);
 renderPlaylists();
 assert.doesNotMatch(env.el('#pllist').innerHTML, /appleSidebar|plskel|Apple Music/);
 assert.equal(multiService(), false);
 assert.deepEqual(browses(), [], 'nothing about Apple Music is asked for');
});

test('signed out, Apple Music is a source that explains how to connect; connected without a browse state it waits', () => {
 connectApple();
 status('signedOut', { click: 4 });
 setRoute({ name: 'library', source: 'apple', section: 'songs' });
 env.take();
 renderView({ keepFocus: true });
 let html = view();
 assert.match(html, /<div class="titleline"><h1>Library<\/h1><div class="srctabs" role="group" aria-label="Library source"><button class="srctab" data-act="libSource" data-source="pc" data-fk="lib:src:pc" aria-pressed="false">On this PC<\/button><button class="srctab" data-act="libSource" data-source="apple" data-fk="lib:src:apple" aria-pressed="true">Apple Music<\/button><\/div><\/div>/);
 assert.equal((html.match(/data-act="libSection"/g) || []).length, 0, 'no section tabs while signed out');
 assert.ok(html.includes('<p>Connect Apple Music to see your recommendations and library.</p><button class="btn ghost" data-act="appleSettings" data-fk="set">Open Settings</button>'));
 assert.deepEqual(browses(), [], 'no request before an account is connected');
 // On this PC beside the signed-out Apple source stays the local table.
 renderView({ keepFocus: true });
 const pc = viewLibrary({ name: 'library', source: 'pc' });
 assert.match(pc, /data-ctx="library"/);
 assert.match(pc, /aria-pressed="true">On this PC<\/button>/);
 // Liked songs: All keeps the local likes first and gives the Apple heading the connect line.
 setRoute({ name: 'liked', filter: 'all' });
 renderView({ keepFocus: true });
 html = view();
 assert.match(html, /<h1>Liked songs<\/h1><div class="pilltabs" role="group" aria-label="Liked songs source">/);
 assert.ok(html.indexOf('id="like-pc"') < html.indexOf('id="like-apple"'), 'On this PC then Apple Music');
 assert.match(html, /<h2 id="like-apple">Apple Music<span class="srcsub">Favorites<\/span><\/h2>/);
 assert.ok(html.indexOf('Connect Apple Music to see your recommendations and library.') > html.indexOf('id="like-apple"'));
 assert.equal((html.match(/data-act="browseRetry"/g) || []).length, 0, 'signed out has no Retry');
 assert.deepEqual(browses(), []);
 // Connected, but the browse state has not arrived: the Apple library waits with static rows and asks nothing yet.
 status('connected');
 setRoute({ name: 'library', source: 'apple', section: 'songs' });
 renderView({ keepFocus: true });
 html = view();
 assert.match(html, /aria-busy="true"><div class="askrows"/);
 assert.deepEqual(browses(), []);
 // Without a browse state nothing is asked and no Apple row, shortcut or placeholder is drawn: the local rows stay.
 renderPlaylists();
 let side = env.el('#pllist').innerHTML;
 assert.doesNotMatch(side, /appleSidebar|plskel|Apple Music playlists/);
 assert.match(side, /data-id="pl\.golden-hour"/);
 // The browse state arrives: the library playlists read goes out once on its own, and its rows hold their place with
 // static loading rows below the local ones.
 bstate();
 const asked = browses();
 assert.deepEqual(asked.filter(b => b.view === 'libraryPlaylists'), [{ view: 'libraryPlaylists', refresh: false }], 'the sidebar reads the playlists without the Playlists section being opened');
 assert.deepEqual(asked.map(b => b.view).sort(), ['libraryPlaylists', 'librarySongs'], 'beside the Songs section on screen');
 renderPlaylists();
 side = env.el('#pllist').innerHTML;
 assert.match(side, /data-id="pl\.sunday-slow"[^]*<div class="plskelrows" aria-hidden="true">/, 'local rows first, then the loading rows');
 assert.doesNotMatch(side, /No playlists yet|Apple Music playlists/);
 renderView({ keepFocus: true });
 assert.equal(browses().length, 2, 'redraws never ask again');
 env.el('#announce').textContent = '';
});

// ---------- Apple Music Library: songs ----------

test('Library Apple Music songs ask once, keep source order and duplicates, and leave uploads visible with Play disabled', () => {
 connectApple();
 openLibrary('songs', 'apple');
 assert.deepEqual(browses(), [{ view: 'librarySongs', refresh: false }], 'the chosen section is read once');
 const first = lastId('librarySongs');
 renderView({ keepFocus: true });
 let html = view();
 assert.deepEqual(browses().length, 1, 'a redraw never asks again');
 assert.match(html, /aria-busy="true"><div class="askrows"/);
 assert.equal(env.el('#announce').textContent, W.loading);
 html = view();
 assert.match(html, /<div class="titleline"><h1>Library<\/h1><div class="srctabs"[^]*?aria-pressed="true">Apple Music<\/button><\/div><\/div>/);
 assert.match(html, /<div class="pilltabs" role="group" aria-label="Apple Music library"><button class="pilltab" data-act="libSection" data-section="songs" data-fk="lib:sec:songs" aria-pressed="true">Songs<\/button><button class="pilltab" data-act="libSection" data-section="playlists" data-fk="lib:sec:playlists" aria-pressed="false">Playlists<\/button><\/div>/, 'only the confirmed reads are offered');
 assert.doesNotMatch(html, /data-section="albums"|data-section="artists"/, 'Albums and Artists stay hidden until the host flags them');
 // Source order with a repeated occurrence and an upload-only row in the middle.
 page(first, 'librarySongs', [
  songRow(1, { pos: 0, key: 'a1' }), songRow(2, { pos: 1, key: 'a2', availability: 'uploadOnly', identity: { libraryUpload: 'i.2' } }),
  songRow(1, { pos: 2, key: 'a3' }), songRow(3, { pos: 3, key: 'a4', ms: 180000 })
 ]);
 html = view();
 assert.deepEqual(titlesOf(html), ['Song 1', 'Song 2', 'Song 1', 'Song 3'], 'Apple order and the repeated song stay');
 assert.equal((html.match(/<table class="tt covers atable" aria-label="Apple Music Songs">/g) || []).length, 1);
 assert.match(html, /<div class="meta">4 songs loaded<\/div>/);
 assert.equal((tableOf(html).match(/data-act="like"/g) || []).length, 3, 'playable Apple catalog rows carry the shared Banana heart');
 assert.doesNotMatch(html, /data-act="playCtx"|data-act="shuffleCtx"/, 'no local Play all mixes into the Apple table');
 const body = tableOf(html);
 const rows = [...body.matchAll(/<tr [^>]*>.*?<\/tr>/g)].map(m => m[0]);
 assert.equal(rows.length, 4);
 assert.match(rows[0], /data-fk="i0"><td class="n"><span class="num">1<\/span>.*<button class="rowplay" data-act="applePlayRow"[^>]*aria-label="Play Song 1">/);
 assert.match(rows[0], /data-act="appleMore"[^>]*data-fk="i0:m"[^>]*aria-label="More options for Song 1"/);
 assert.match(rows[0], /<button class="heart " data-act="like" data-id="[^"]+" data-like-key="apple:c1" aria-pressed="false" aria-label="Like Song 1 in Banana">/, 'a catalog Apple library row uses the shared Banana heart');
 assert.match(rows[1], /data-fk="i1" class="off">.*<button class="rowplay" data-act="applePlayRow"[^>]*aria-label="Play Song 2" disabled aria-describedby="arn1">.*<div class="ar note" id="arn1">This song can&#39;t play in Banana\.<\/div>/);
 assert.doesNotMatch(rows[1], /appleMore/, 'an upload has no queue menu');
 assert.doesNotMatch(rows[1], /data-act="like"/, 'an upload row has no local heart');
 assert.match(rows[2], /data-song="x\d+" data-ai="a\d+" data-fk="i2"><td class="n"><span class="num">3<\/span>.*aria-label="Play Song 1">/, 'the repeated Song 1 is a separate row with its own play control');
 assert.match(rows[2], /data-act="like" data-id="[^"]+" data-like-key="apple:c1"/, 'the repeated Song 1 gets its own heart for the shared catalog like');
 assert.match(rows[3], /data-act="like" data-id="[^"]+" data-like-key="apple:c3"/);
 // Playing the repeated occurrence starts at that occurrence, not at the first Song 1.
 env.take();
 const thirdAi = /data-ai="(a\d+)" data-fk="i2"/.exec(rows[2])[1];
 assert.equal(browseRowPlay({ dataset: { ai: thirdAi } }), true);
 let calls = env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext');
 assert.deepEqual(calls.map(c => [c[0], c[1].track.identity.catalog]), [['playNow', 'c1'], ['playNext', 'c3']], 'only the rows after the picked occurrence follow it');
 // A keyboard Enter on the upload row does nothing.
 env.take();
 const uploadAi = /data-ai="(a\d+)" data-fk="i1"/.exec(rows[1])[1];
 browseRowPlay({ dataset: { ai: uploadAi } });
 assert.deepEqual(env.take(), [], 'an upload row never plays');
 // The row More menu adds that single song to the queue.
 env.take();
 browseAct('appleMore', el(/data-act="appleMore" data-ai="(a\d+)"[^>]*aria-label="More options for Song 3"/.exec(view())[1]));
 assert.equal(env.el('#menu')._onPick !== null, true);
 env.el('#menu')._onPick('queue');
 calls = env.take().filter(c => c[0] === 'addToEnd');
 assert.deepEqual(calls.map(c => c[1].track.title), ['Song 3']);
});

test('Library Apple Music first load quietly follows to 100, shows a known total, and keeps Load more beyond', () => {
 connectApple();
 openLibrary('songs', 'apple');
 const id = lastId('librarySongs');
 const real = globalThis.setTimeout;
 let waits = [];
 const capture = fn => {
  waits = [];
  globalThis.setTimeout = (f, ms, ...a) => {
   if (ms !== browse.BROWSE_FOLLOW_MS) return real(f, ms, ...a);
   const t = { unref() {} };
   waits.push([t, f]);
   return t;
  };
  try { return fn(); } finally { globalThis.setTimeout = real; }
 };
 const rows = (pageNo, n = 25) => Array.from({ length: n }, (_, i) => songRow(100 + pageNo * 25 + i, { pos: pageNo * 25 + i, key: 'af' + pageNo + '-' + i }));
 capture(() => page(id, 'librarySongs', rows(0), { next_cursor: 'n2', hold: true }));
 assert.equal(waits.length, 1, 'the first Library page schedules one quiet follow');
 for (let p = 1; p < 4; p++) {
  const [t, fire] = waits.shift();
  const entry = browse.colOf('librarySongs');
  assert.equal(entry.follow, t, 'the timer is the entry\'s pending follow');
  assert.equal(entry.more, 'idle', 'Load more stays usable while a quiet follow waits');
  capture(() => fire());
  assert.deepEqual(browses().slice(-1), [{ view: 'librarySongs', cursor: 'n' + (p + 1), refresh: false }]);
  capture(() => page(lastId('librarySongs'), 'librarySongs', rows(p), { more: true, next_cursor: p === 3 ? 'n5' : 'n' + (p + 2), hold: true }));
  if (p < 3) assert.equal(waits.length, 1, 'still under 100 so another page is followed');
  else assert.equal(waits.length, 0, '100 rows are enough: the next pages wait for Load more');
 }
 assert.equal(browse.colOf('librarySongs').items.length, 100);
 assert.match(view(), /<div class="meta">100\+ songs<\/div>/);
 assert.match(view(), /data-act="appleLoadMore"[^>]*>Load more<\/button>/);
 // The user can bring the rest after the first 100, one click at a time.
 browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
 assert.deepEqual(browses().slice(-1), [{ view: 'librarySongs', cursor: 'n5', refresh: false }]);
 capture(() => page(lastId('librarySongs'), 'librarySongs', rows(4), { more: true, hold: true }));
 assert.equal(browse.colOf('librarySongs').items.length, 125);
 assert.equal(waits.length, 0, 'manual pages never start another automatic follow');
 assert.match(view(), /<div class="meta">125 songs loaded<\/div>/);
 assert.doesNotMatch(view(), /appleLoadMore/);
 // A real total from Apple wins over loaded wording.
 connectApple();
 openLibrary('songs', 'apple');
 capture(() => page(lastId('librarySongs'), 'librarySongs', rows(0, 3), { total: 1245, hold: true }));
 assert.match(view(), /<div class="meta">3 of 1,245 songs loaded<\/div>/, 'three loaded rows with no cursor say 3 of 1,245 loaded, never just the total');
});

test('Library Apple Music Load more appends without duplicates, asks with the verified cursor and focuses the first new row', () => {
 connectApple();
 openLibrary('songs', 'apple');
 const id = lastId('librarySongs');
 page(id, 'librarySongs', [songRow(1, { pos: 0, key: 'k1' }), songRow(2, { pos: 1, key: 'k2' })], { next_cursor: 'n2' });
 let html = view();
 assert.match(html, /<div class="amore"><button class="btn ghost" data-act="appleLoadMore" data-ai="a\d+" data-fk="lm">Load more<\/button><\/div>/);
 env.take();
 const moreAi = /data-act="appleLoadMore" data-ai="(a\d+)"/.exec(html)[1];
 browseAct('appleLoadMore', el(moreAi));
 assert.deepEqual(browses(), [{ view: 'librarySongs', cursor: 'n2', refresh: false }], 'Load more sends the host cursor, never an index');
 const second = lastId('librarySongs');
 env.el('#announce').textContent = 'other';
 // New page: one duplicate (k2) and three fresh rows. The first fresh row is item index 2.
 const focused = withDrawnFocus(() => {
  page(second, 'librarySongs', [songRow(2, { pos: 1, key: 'k2' }), songRow(3, { pos: 2, key: 'k3' }), songRow(4, { pos: 3, key: 'k4' }), songRow(5, { pos: 4, key: 'k5' })], { more: true });
 });
 assert.deepEqual(focused, [['tr', 'i2']], 'focus lands on the first row the new page added');
 assert.equal(env.el('#announce').textContent, '3 items added');
 html = view();
 assert.deepEqual(titlesOf(html), ['Song 1', 'Song 2', 'Song 3', 'Song 4', 'Song 5'], 'a repeated occurrence is dropped while order holds');
 // A final page with nothing new ends Load more instead of asking for the same page again.
 assert.doesNotMatch(html, /appleLoadMore/);
});

test('a failed or offline Apple library section keeps its heading and offers a scoped Retry; expired asks to reconnect', () => {
 connectApple();
 openLibrary('songs', 'apple');
 let id = lastId('librarySongs');
 failed(id, 'librarySongs', 'offline');
 env.el('#announce').textContent = 'other';
 let html = view();
 assert.match(html, /<h1>Library<\/h1>/);
 assert.match(html, /<div class="amsg"><p role="status">You&#39;re offline\. Apple Music playback needs a connection\.<\/p><button class="btn ghost" data-act="browseRetry" data-ai="a\d+" data-fk="retry:librarySongs">Retry<\/button><\/div>/);
 env.take();
 browseAct('browseRetry', el(/data-act="browseRetry" data-ai="(a\d+)"/.exec(view())[1]));
 assert.deepEqual(browses(), [{ view: 'librarySongs', refresh: false }], 'Retry reads just this section again');
 assert.equal(env.el('#announce').textContent, W.loading, 'the retry announces loading once');
 id = lastId('librarySongs');
 failed(id, 'librarySongs', 'expired');
 html = view();
 assert.match(html, /<div class="amsg"><p role="status">Reconnect Apple Music in Settings\.<\/p><button class="btn ghost" data-act="appleSettings" data-fk="set">Open Settings<\/button><\/div>/);
 assert.doesNotMatch(html, /browseRetry/, 'an expired sign in goes to Settings, not a Retry loop');
 // Local Library stays usable whatever the Apple section does.
 assert.match(viewLibrary({ name: 'library', source: 'pc' }), /data-ctx="library"/);
});

test('a failed Apple library section says why for a busy, slow or unreadable answer, and stays plain otherwise', () => {
 for (const code of ['busy', 'timeout', 'malformed', 'unavailable']) {
  connectApple();
  openLibrary('songs', 'apple');
  failed(lastId('librarySongs'), 'librarySongs', code);
  const m = /<div class="amsg"><p role="status">([^<]*)<\/p><button class="btn ghost" data-act="browseRetry"/.exec(view());
  assert.ok(m, code + ' keeps its scoped Retry');
  assert.match(m[1], /^Couldn&#39;t load /, code);
  const why = words.browseWhy(code);
  if (code === 'busy' || code === 'timeout' || code === 'malformed') {
   assert.ok(why, code + ' has a reason');
   assert.ok(m[1].endsWith(' ' + esc(why)), code + ': ' + m[1]);
  } else {
   assert.equal(why, '', code + ' adds nothing');
   assert.doesNotMatch(m[1], /busy|in time|couldn&#39;t read/, code);
  }
 }
 assert.equal(words.browseWhy('__proto__'), '', 'only its own codes');
 // The page waits longer than the host may spend on one read: queued behind two others, Apple's 10 s limit and one retry.
 assert.ok(browse.BROWSE_TIMEOUT_MS >= 35000);
});

test('Library covers that went missing or failed to load come back from the host\'s cache, bounded, without a restart', async () => {
 const realNow = Date.now;
 let clock = realNow.call(Date);
 Date.now = () => clock;
 try {
  connectApple();
  openLibrary('songs', 'apple');
  const id = lastId('librarySongs');
  const rows = [{ ...songRow(1, { pos: 0, key: 'cv1' }), artKey: 'sa1' }, { ...songRow(2, { pos: 1, key: 'cv2' }), artKey: 'sa2' }];
  page(id, 'librarySongs', rows);
  art(id, 'sa1', 'cv1');
  const entry = browse.colOf('librarySongs');
  const items = entry.items;
  env.take(); sentLog.length = 0;
  // Right after its page a cover may still be on its way: shown again, the list asks for nothing yet.
  assert.equal(browse.recoverMissingArt(entry), false);
  renderView({ keepFocus: true });
  assert.deepEqual(browses(), [], 'a redraw right after the page never asks');
  // Later, shown again with the second cover still missing: one quiet ask for the cached first page, no Retry, no refresh.
  clock += browse.ART_MISSING_AFTER_MS;
  renderView({ keepFocus: true });
  assert.deepEqual(browses(), [{ view: 'librarySongs', refresh: false }], 'one ask for the list the host still holds');
  assert.equal(entry.state, 'done', 'the rows stay on screen while it is asked');
  renderView({ keepFocus: true });
  assert.equal(browses().length, 1, 'one ask at a time');
  // The host answers from its cache (same collection and revision): the rows stay as they are, then the covers follow.
  page(lastId('librarySongs'), 'librarySongs', rows, { more: true });
  assert.equal(entry.items, items, 'the same rows, not a new list');
  assert.equal(entry.reqId, null);
  art(id, 'sa2', 'cv2', '/art/fedcba9876543210fedcba9876543210.png');
  assert.equal(Lib.songs.get(entry.items[1].sid).thumb, '/art/fedcba9876543210fedcba9876543210.png', 'the missing cover arrived');
  // A cover that fails to load on screen (the host dropped it) asks again for every list that shows it, after the pause.
  const { markArtBroken, artBroken } = await import('../../ui/js/ui/art.js');
  markArtBroken(ARTP);
  assert.equal(browse.recoverBrokenArt(ARTP), 0, 'not sooner than ART_RECOVER_MS after the last ask');
  clock += browse.ART_RECOVER_MS;
  assert.equal(browse.recoverBrokenArt(ARTP), 1);
  assert.equal(browses().length, 2);
  // The ask fails (the helper is busy): nothing changes, the rows and Load more state stay, no failure line appears.
  failed(lastId('librarySongs'), 'librarySongs', 'busy');
  assert.equal(entry.state, 'done');
  assert.equal(entry.items, items);
  assert.doesNotMatch(view(), /browseRetry/);
  // The resent path is held again and drawn.
  art(id, 'sa1', 'cv1');
  assert.equal(artBroken(ARTP), false);
  // Bounded: three asks per list in a minute, however often covers fail or the list is shown.
  markArtBroken(ARTP);
  clock += browse.ART_RECOVER_MS;
  assert.equal(browse.recoverBrokenArt(ARTP), 1, 'the third ask in the window');
  failed(lastId('librarySongs'), 'librarySongs', 'busy');
  clock += browse.ART_RECOVER_MS;
  assert.equal(browse.recoverBrokenArt(ARTP), 0, 'a fourth in the same minute is refused');
  renderView({ keepFocus: true });
  assert.equal(browses().length, 3, 'a broken cover on a list shown again does not ask past the bound either');
  // After the window the list shown again may ask once more: a placeholder for a broken cover counts as missing.
  clock += browse.ART_RECOVER_WINDOW_MS;
  renderView({ keepFocus: true });
  assert.equal(browses().length, 4);
  // A host answer with another revision (the host had to read the list anew) replaces the rows as a first page.
  onBridge({ op: 'appleBrowsePage', payload: { id: lastId('librarySongs'), provider: 'appleMusic', generation: GEN, view: 'librarySongs', collection: { provider: 'appleMusic', key: 'k' + id, revision: 1 }, items: [songRow(3, { pos: 0, key: 'cv3' })] } });
  assert.deepEqual(browse.colOf('librarySongs').items.map(it => it.key), ['cv3']);
  // Another account's answer never draws: the asks go with the account.
  assert.equal(AB.artRec.size > 0, true);
  connectApple();
  assert.equal(AB.artRec.size, 0, 'recovery bookkeeping goes with the account');
 } finally {
  Date.now = realNow;
 }
});

// ---------- Apple Music Library: playlists, albums, artists ----------

test('Library Apple Music playlists use plcard tiles with Play and More, open their detail and share the sidebar read', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 const id = lastId('libraryPlaylists');
 page(id, 'libraryPlaylists', [
  card('playlist', 'p1', 'Road Trip', 'Curated by Sam', { ns: 'library', trackCount: 12 }),
  card('playlist', 'p2', 'Quiet Mix', null, { ns: 'library' })
 ]);
 let html = view();
 assert.deepEqual(browses(), [], 'Library reuses the read the sidebar already asked for, never a second one');
 assert.match(html, /<div class="plcards"><div class="card aplcard"><button class="plcard open" data-act="appleOpen" data-ai="a\d+" data-fk="i0:o" aria-label="Open Road Trip">/);
 assert.match(html, /data-act="appleOpen"[^>]*aria-label="Open Road Trip"[^>]*>.*<span class="t ellipsis db">Road Trip<\/span><span class="s ellipsis db">Curated by Sam<\/span>/);
 assert.match(html, /data-act="applePlay" data-ai="a\d+" data-fk="i0:p" aria-label="Play Road Trip"/, 'a separate Play control');
 assert.match(html, /data-act="appleMore" data-ai="a\d+" data-fk="i0:m" aria-haspopup="menu" aria-expanded="false" aria-label="More options for Road Trip"/, 'a More menu');
 assert.match(html, /aria-label="Open Quiet Mix"[^>]*>.*<span class="t ellipsis db">Quiet Mix<\/span><span class="s ellipsis db">Apple Music<\/span>/, 'no curator means Apple Music, never an invented name or count');
 assert.match(html, /<div class="meta">2 playlists loaded<\/div>/);
 // The sidebar lists the same playlists as rows; the Library grid above is unchanged by it.
 assert.doesNotMatch(env.el('#pllist').innerHTML, /plshortcut|Apple Music playlists/);
 // Opening a tile goes to its Apple playlist detail with the typed library reference.
 env.take();
 browseAct('appleOpen', el(tok('appleOpen', 'Open Road Trip')));
 assert.equal(router.route.name, 'appleList');
 assert.equal(router.route.view, 'playlistTracks');
 assert.deepEqual(router.route.ref, ref('playlist', 'p1', 'library'));
 assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: ref('playlist', 'p1', 'library'), refresh: false }]);
});

test('a supplied Apple Music curator line becomes a genre chip, never a raw byline, while real bylines stay', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [
  card('playlist', 'rocky', 'Rock: hits de 2025', 'Apple Music: rock', { ns: 'library', trackCount: 25 }),
  card('playlist', 'sunday', 'Sunday mix', 'Curated by Sam', { ns: 'library', trackCount: 8 })
 ]);
 let html = view();
 assert.match(html, /data-act="appleOpen"[^>]*aria-label="Open Rock: hits de 2025"[^>]*>.*<span class="t ellipsis db">Rock: hits de 2025<\/span><span class="s ellipsis db">Rock<\/span>/, 'the tile subtitle is the supplied genre label');
 assert.match(html, /data-act="appleOpen"[^>]*aria-label="Open Sunday mix"[^>]*>.*<span class="s ellipsis db">Curated by Sam<\/span>/);
 assert.doesNotMatch(html, /Apple Music: rock/);
 env.take();
 browseAct('appleOpen', el(tok('appleOpen', 'Open Rock: hits de 2025')));
 assert.equal(router.route.genre, 'Rock');
 html = view();
 assert.match(html, /<div class="kind">Playlist<\/div><h1>Rock: hits de 2025<\/h1><div class="chips"><span class="chip">Rock<\/span><span class="chip">Apple Music<\/span><\/div>/, 'loading header carries the genre chip beside the provider');
 assert.doesNotMatch(html, /class="madeby"|Apple Music: rock/);
 const pref = ref('playlist', 'rocky', 'library');
 page(lastId('playlistTracks'), 'playlistTracks', [songRow(1, { pos: 0, key: 'rk1' }), songRow(2, { pos: 1, key: 'rk2' })], { detail: pref });
 html = view();
 assert.match(html, /<h1>Rock: hits de 2025<\/h1><div class="chips"><span class="chip">2 songs shown<\/span><span class="chip">Rock<\/span><span class="chip">Apple Music<\/span><\/div>/);
 assert.doesNotMatch(html, /madeby|Apple Music: rock/);
 back();
 // A real curator byline is kept and no genre chip is invented.
 browseAct('appleOpen', el(tok('appleOpen', 'Open Sunday mix')));
 assert.equal(router.route.genre, undefined);
 html = view();
 assert.match(html, /<div class="kind">Playlist<\/div><h1>Sunday mix<\/h1><div class="madeby">Curated by Sam<\/div><div class="chips"><span class="chip">Apple Music<\/span><\/div>/);
 assert.doesNotMatch(html, /<span class="chip">Curated by Sam<\/span>/);
 back();
});

// ---------- the sidebar's Apple Music playlists ----------

const ARTP = '/art/0123456789abcdef0123456789abcdef.jpg';
const sideHtml = () => env.el('#pllist').innerHTML;
const appleRowIds = html => [...html.matchAll(/data-act="appleSidebarOpen" data-id="([^"]+)"/g)].map(m => m[1]);
// The titles of the rows that show: a row a search folds away keeps its element (class plr gone) and is left out here. A
// matching title wraps its matched letters in <mark>, which the text of the title ignores.
const sideTitles = html => [...html.replace(/<div class="plr gone"[^]*?<\/button><\/div><\/div>/g, '').matchAll(/<span class="t ellipsis db">([^]*?)<\/span><span class="s plsub">/g)].map(m => m[1].replace(/<\/?mark>/g, ''));
const art = (pageId, artKey, resourceId, url = ARTP) => onBridge({ op: 'appleBrowseArt', payload: { provider: 'appleMusic', generation: GEN, collection: { provider: 'appleMusic', key: 'k' + pageId, revision: 0 }, art_key: artKey, resource_id: resourceId, art_url: url } });
const NATE = () => ['Alternate Electronic', 'Eletrônica', 'Músicas favoritas', 'indie', 'JoJo\'s Bizarre Adventure: essenciais', 'kpop', 'pagode', 'rock', '2017']
 .map((t, i) => ({ ...card('playlist', 'n' + i, t, i === 4 ? 'Apple Music' : null, { ns: 'library', trackCount: i === 0 ? 9 : i === 1 ? 1 : undefined }), artKey: 'b1-' + i }));
/* Apple Music alone: no local playlists, so the sidebar looks like a one-service app. */
function appleOnly() {
 connectApple();
 loadLibrary({ ...DEMO, playlists: [] });
 for (const p of [...Lib.playlists.keys()]) Lib.playlists.delete(p);
 setRoute({ name: 'home' });
 const id = lastId('libraryPlaylists');
 page(id, 'libraryPlaylists', NATE());
 renderPlaylists();
 return id;
}

test('Apple Music alone: each library playlist is a real sidebar row in Apple order with Apple counts, the provider logo and no shortcut', () => {
 appleOnly();
 const html = sideHtml();
 assert.doesNotMatch(html, /plshortcut|appleSidebarPlaylists|Apple Music playlists/, 'one service: no shortcut row');
 assert.equal((html.match(/<svg class="svc-logo sm"/g) || []).length, 9, 'every Apple row carries the tiny grey provider logo even when Apple is the only service');
 assert.doesNotMatch(html, /svc-stack/);
 assert.deepEqual(sideTitles(html), ['Alternate Electronic', 'Eletrônica', 'Músicas favoritas', 'indie', 'JoJo&#39;s Bizarre Adventure: essenciais', 'kpop', 'pagode', 'rock', '2017'], 'never played: Apple\'s own order');
 assert.equal(appleRowIds(html).length, 9);
 assert.match(html, /^<div class="plr" data-mk="r:apple:library\.playlist\.n0" data-id="apple:library\.playlist\.n0"><div class="plr-in" data-mk="i"><button class="plrow" data-act="appleSidebarOpen" data-id="apple:library\.playlist\.n0" data-fk="pl:apple:library\.playlist\.n0" aria-roledescription="playlist, draggable" data-mk="b"><span class="art "><svg viewBox="0 0 100 100"/, 'a placeholder cover until the real one arrives');
 assert.match(html, /Alternate Electronic<\/span><span class="s plsub"><svg class="svc-logo sm"[^]*?<\/svg><span class="cnt"><span class="sr">Apple Music, 9 songs<\/span><span aria-hidden="true">9 songs<\/span><\/span><\/span><\/span><\/button>/, 'Apple\'s own count and the provider mark');
 assert.match(html, /Eletrônica<\/span><span class="s plsub"><svg class="svc-logo sm"[^]*?<span aria-hidden="true">1 song<\/span>/);
 assert.match(html, /kpop<\/span><span class="s plsub"><svg class="svc-logo sm"[^]*?<span class="sr">Apple Music, playlist<\/span><span aria-hidden="true">Playlist<\/span>/, 'no count from Apple: an honest neutral line');
 assert.equal(multiService(), false);
 assert.deepEqual(playlistMenuItems().map(i => i.id || i.heading || i), ['Sort by', 'sort:custom', 'sort:recent', 'sort:name', 'sort:songs'], 'no Show or Group options');
 assert.deepEqual(connectedServices(), ['apple']);
 // Rows are views: never library playlists, never saved.
 assert.equal([...Lib.playlists.keys()].some(k => k.startsWith('apple:')), false);
 save(); flushSave();
 const saved = localStorage.getItem(KEY) || '';
 assert.ok(saved.length > 0, 'the page state was written');
 assert.equal(/apple:library|Alternate Electronic|kpop/.test(saved), false, 'nothing about Apple rows reaches saved state');
});

test('Apple playlist context menus share Play, Shuffle, Add to queue, Open and catalog Save/Remove', () => {
 const before = store.appleSaved;
 store.appleSaved = [];
 try {
  connectApple();
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'p1', 'Rock: hits de 2025', 'Apple Music: rock', { trackCount: 25, catalogId: 'pl.rock' })])]);
  const html = view();
  const token = /data-act="appleOpen" data-ai="(a\d+)"[^>]*aria-label="Open Rock: hits de 2025"/.exec(html)[1];
  const btn = { dataset: { ai: token } };
  const cardEl = {
   classList: { contains: () => false },
   closest(sel) { return sel === '.card.acard, .card.aplcard' ? cardEl : null; },
   querySelector(sel) { return sel.includes('appleOpen') ? btn : null; }
  };
  const target = browse.appleContextTarget(cardEl);
  assert.equal(target.kind, 'playlist');
  assert.equal(target.from, 'card');
  env.el('#menu').offsetWidth = 208; env.el('#menu').offsetHeight = 220;
  assert.equal(browse.openApplePlaylistContextMenu(target, { x: 120, y: 160 }), true);
  let menu = env.el('#menu').innerHTML;
  for (const label of ['Play', 'Shuffle', 'Add to queue', 'Open', 'Save playlist']) assert.ok(menu.includes('>' + label + '<'), label);
  assert.doesNotMatch(menu, /Remove from sidebar/);
  env.el('#menu')._onPick('save');
  assert.equal(store.appleSaved.length, 1);
  assert.equal(store.appleSaved[0].catalogId, 'pl.rock');
  assert.equal('ref' in store.appleSaved[0], false, 'the menu saves metadata only');
  // The detail header menu shares the same actions and omits Open because that playlist is already on screen.
  const moreBtn = { dataset: { ai: browse.reg({ collection: ref('playlist', 'p1'), title: 'Rock: hits de 2025', sub: 'Apple Music: rock', genre: 'Rock', trackCount: null }) } };
  const headEl = {
   closest(sel) { return sel === '.colhead' ? headEl : null; },
   querySelector(sel) { return sel === '[data-act="appleMore"]' ? moreBtn : null; }
  };
  const headTarget = browse.appleContextTarget(headEl);
  assert.equal(headTarget.from, 'collection');
  assert.equal(browse.openApplePlaylistContextMenu(headTarget, { x: 120, y: 160 }), true);
  const headMenu = env.el('#menu').innerHTML;
  for (const label of ['Play', 'Shuffle', 'Add to queue', 'Remove from sidebar']) assert.ok(headMenu.includes('>' + label + '<'), label);
  assert.doesNotMatch(headMenu, /data-mi="open"|>Open</);
  // The saved sidebar row offers playback, Open and Remove from sidebar.
  const savedRow = {
   dataset: { id: 'appleSaved:1' }, classList: { contains: () => false },
   closest(sel) { return sel === '.plrow[data-act="appleSidebarOpen"]' ? savedRow : null; }
  };
  const savedTarget = browse.appleContextTarget(savedRow);
  assert.equal(savedTarget.from, 'saved');
  assert.equal(browse.openApplePlaylistContextMenu(savedTarget, { x: 120, y: 160 }), true);
  menu = env.el('#menu').innerHTML;
  assert.match(menu, /data-mi="play"/);
  assert.match(menu, /data-mi="shuffle"/);
  assert.match(menu, /data-mi="queue"/);
  assert.match(menu, /data-mi="open"/);
  assert.match(menu, /data-mi="unsave"[^>]*>.*Remove from sidebar/);
  // Saving again on the card shows Remove; picking it clears the saved row.
  browse.openApplePlaylistContextMenu(target, { x: 120, y: 160 });
  assert.match(env.el('#menu').innerHTML, /data-mi="unsave"[^>]*>.*Remove from sidebar/);
  env.el('#menu')._onPick('unsave');
  assert.equal(store.appleSaved.length, 0);
  // Play on the card loads its tracks through the existing Apple collection path.
  env.take();
  browse.openApplePlaylistContextMenu(target, { x: 120, y: 160 });
  env.el('#menu')._onPick('play');
  assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'p1'), refresh: false }]);
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('Apple library playlist context menus never offer Save or Remove, and Apple song rows share the song menu', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'pLib', 'My own Apple list', 'Curated by me', { ns: 'library', trackCount: 4 })]);
 const html = view();
 const token = /data-act="appleOpen" data-ai="(a\d+)"[^>]*aria-label="Open My own Apple list"/.exec(html)[1];
 const btn = { dataset: { ai: token } };
 const cardEl = {
  classList: { contains: () => false },
  closest(sel) { return sel === '.card.acard, .card.aplcard' ? cardEl : null; },
  querySelector(sel) { return sel.includes('appleOpen') ? btn : null; }
 };
 const target = browse.appleContextTarget(cardEl);
 assert.equal(target.kind, 'playlist');
 assert.equal(browse.openApplePlaylistContextMenu(target, { x: 80, y: 120 }), true);
 const menu = env.el('#menu').innerHTML;
 for (const label of ['Play', 'Shuffle', 'Add to queue', 'Open']) assert.ok(menu.includes('>' + label + '<'), label);
 assert.doesNotMatch(menu, /Save playlist|Remove from sidebar|data-mi="save"|data-mi="unsave"/);
 // An Apple library song row opens the shared song menu; Like is Banana-owned on this PC.
 openLibrary('songs', 'apple');
 page(lastId('librarySongs'), 'librarySongs', [songRow(7, { pos: 0, key: 'as-1', title: 'Apple row song' })]);
 const rowHtml = /<tr tabindex="0" data-song="([^"]+)"[^>]*>/.exec(view())[1];
 const row = {
  dataset: { song: rowHtml }, classList: { contains: () => false },
  closest(sel) { return sel === '[data-song]' ? row : null; }
 };
 const keys = store.appleLikes ? Object.keys(store.appleLikes) : [];
 try {
  env.take();
  assert.equal(rowMenus.openContextMenuFor(row, { x: 100, y: 140 }), true);
  const items = env.el('#menu').innerHTML;
  for (const label of ['Play now', 'Play next', 'Add to queue', 'Like song']) assert.ok(items.includes('>' + label + '<'), label);
  assert.doesNotMatch(items, /Go to album|Go to artist|Add to library/);
  env.el('#menu')._onPick('like');
  assert.equal(store.appleLikes['c7'].title, 'Apple row song');
 } finally {
  for (const k of Object.keys(store.appleLikes)) if (!keys.includes(k)) delete store.appleLikes[k];
 }
});

test('Save playlist in a playlist More menu adds a persistent sidebar row that opens the playlist and can be removed', () => {
 const before = store.appleSaved;
 const savedBefore = sessionStorage.getItem(APPLE_SAVED_KEY);
 store.appleSaved = [];
 try {
  connectApple();
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'p1', 'Rock: hits de 2025', 'Apple Music: rock', { trackCount: 25, catalogId: 'pl.rock' })])]);
  renderPlaylists();
  assert.equal(sideHtml().includes('Rock: hits de 2025'), false, 'not in the sidebar before saving');
  const moreFor = title => el(new RegExp('data-act="appleMore" data-ai="(a\\d+)"[^>]*aria-label="More options for ' + title + '"').exec(view())[1]);
  env.take();
  browseAct('appleMore', moreFor('Rock: hits de 2025'));
  let menu = env.el('#menu').innerHTML;
  assert.match(menu, /data-mi="queue"[^>]*>.*Add to queue/);
  assert.match(menu, /data-mi="save"[^>]*>.*Save playlist/);
  assert.doesNotMatch(menu, /Remove from sidebar/);
  env.el('#menu')._onPick('save');
  let side = sideHtml();
  assert.match(side, /data-act="appleSidebarOpen" data-id="appleSaved:1" data-fk="pl:appleSaved:1"[^>]*>.*<span class="t ellipsis db">Rock: hits de 2025<\/span>.*<span class="cnt"><span class="sr">Apple Music, 25 songs<\/span><span aria-hidden="true">25 songs<\/span>/, 'saved row looks like an Apple playlist row with Apple\'s own count and provider mark');
  assert.match(side, /data-id="pl\.golden-hour"/, 'it sits alongside the local playlists');
  assert.ok(appleRowIds(side).includes('appleSaved:1'));
  assert.equal(SIDEBAR.apple.saved.length, 1);
  assert.deepEqual(browse.appleSavedRecords().map(r => [r.id, r.title, r.genre, r.trackCount, r.catalog, r.catalogId]), [['appleSaved:1', 'Rock: hits de 2025', 'Rock', 25, true, 'pl.rock']], 'the stable catalog id is kept as metadata');
  assert.equal('ref' in browse.appleSavedRecords()[0], false, 'no host reference is kept in the saved record');
  save(); flushSave();
  const persisted = JSON.parse(sessionStorage.getItem(APPLE_SAVED_KEY) || '[]');
  assert.deepEqual(persisted.map(r => [r.id, r.title, r.genre, r.catalogId]), [['appleSaved:1', 'Rock: hits de 2025', 'Rock', 'pl.rock']], 'the saved metadata and catalog id are written to this session');
  assert.equal('ref' in persisted[0], false, 'and no host reference is persisted');
  assert.equal((localStorage.getItem(KEY) || '').includes('appleSaved'), false, 'saved playlists never enter the shared localStorage state');
  assert.deepEqual(libLogic.cleanSavedApplePlaylists(persisted)[0], browse.appleSavedRecords()[0], 'and reads back as the same metadata record');
  // The saved row opens its playlist page through the reference this run issued and its live card confirms.
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:1' } });
  assert.equal(router.route.name, 'appleList');
  assert.equal(router.route.view, 'playlistTracks');
  assert.match(sideHtml(), /data-id="appleSaved:1"[^>]*aria-current="page"/);
  assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: ref('playlist', 'p1'), refresh: false }]);
  page(lastId('playlistTracks'), 'playlistTracks', [songRow(1, { pos: 0, key: 'rk-saved-1' })], { detail: ref('playlist', 'p1') });
  assert.match(view(), /<h1>Rock: hits de 2025<\/h1><div class="chips"><span class="chip">1 song shown<\/span><span class="chip">Rock<\/span><span class="chip">Apple Music<\/span><\/div>/);
  // The open playlist's More menu now offers removal.
  env.take();
  browseAct('appleMore', moreFor('Rock: hits de 2025'));
  menu = env.el('#menu').innerHTML;
  assert.match(menu, /data-mi="unsave"[^>]*>.*Remove from sidebar/);
  assert.doesNotMatch(menu, /Save playlist/);
  env.el('#menu')._onPick('unsave');
  assert.equal(store.appleSaved.length, 0);
  assert.equal(sideHtml().includes('appleSaved:1'), false, 'the row leaves the sidebar');
  save(); flushSave();
  assert.deepEqual(JSON.parse(sessionStorage.getItem(APPLE_SAVED_KEY) || '[]'), [], 'the removal is saved too');
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  if (savedBefore !== null) sessionStorage.setItem(APPLE_SAVED_KEY, savedBefore); else save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('Library playlists never offer Save and stored library records are refused', () => {
 const before = store.appleSaved;
 store.appleSaved = [];
 try {
  connectApple();
  openLibrary('playlists', 'apple');
  page(lastId('libraryPlaylists'), 'libraryPlaylists', [
   card('playlist', 'own1', 'My own list', 'Curated by me', { ns: 'library', trackCount: 4 })
  ]);
  browseAct('appleMore', el(/data-act="appleMore" data-ai="(a\d+)"/.exec(view())[1]));
  const menu = env.el('#menu').innerHTML;
  assert.match(menu, /Add to queue/);
  assert.doesNotMatch(menu, /Save playlist|Remove from sidebar|data-mi="save"|data-mi="unsave"/);
  assert.deepEqual(libLogic.cleanSavedApplePlaylists([{ id: 'appleSaved:1', ref: ref('playlist', 'own1', 'library'), title: 'My own list' }]), []);
  assert.equal(browse.saveApplePlaylist({ ref: ref('playlist', 'own1', 'library'), title: 'My own list' }), null);
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('a saved playlist uses its exact current-run reference over duplicate metadata and is not hidden by a same-named library row', () => {
 const before = store.appleSaved;
 store.appleSaved = [];
 try {
  connectApple();
  // The sidebar read is the first entry created after the account state, so its card comes before Home's card in the live list.
  page(lastId('libraryPlaylists'), 'libraryPlaylists', [
   card('playlist', 'other-same', 'Rock: hits de 2025', 'Apple Music: rock', { trackCount: 20 })
  ]);
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'p1', 'Rock: hits de 2025', 'Apple Music: rock', { trackCount: 25 })])]);
  renderPlaylists();
  browseAct('appleMore', el(/data-act="appleMore" data-ai="(a\d+)"[^>]*aria-label="More options for Rock: hits de 2025"/.exec(view())[1]));
  env.el('#menu')._onPick('save');
  assert.match(sideHtml(), /data-id="appleSaved:1"[^>]*>.*<span class="t ellipsis db">Rock: hits de 2025<\/span>/, 'the saved row stays even though a same-named library card exists');
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:1' } });
  assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: ref('playlist', 'p1'), refresh: false }], 'the exact reference wins over the earlier duplicate metadata card');
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('after a reload a saved catalog playlist binds only by its stable id and never sends a reference this run did not issue', () => {
 const before = store.appleSaved;
 try {
  connectApple();
  // A page reload starts with metadata only: no runtime reference exists until a live card arrives.
  store.appleSaved = libLogic.cleanSavedApplePlaylists([{ id: 'appleSaved:2', catalog: true, catalogId: 'pl.rock', title: 'Rock: hits de 2025', subtitle: 'Apple Music: rock', trackCount: 25, savedAt: 1 }]);
  browse.syncAppleSidebar();
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  assert.match(sideHtml(), /data-id="appleSaved:2"[^>]*>.*<span class="t ellipsis db">Rock: hits de 2025<\/span>/);
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:2' } });
  assert.deepEqual(browses(), [], 'no old host reference is sent before a live card supplies one');
  assert.equal(router.route.name, 'home', 'the page does not open an unverified reference');
  assert.match(env.el('#toast').innerHTML, /This Apple Music item is no longer available\./);
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  // A same-named playlist with another catalog id comes first; only the card with pl.rock binds.
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [
   card('playlist', 'impostor', 'Rock: hits de 2025', 'Apple Music: rock', { trackCount: 20, catalogId: 'pl.other' }),
   card('playlist', 'fresh', 'Rock: hits de 2025', 'Apple Music: rock', { trackCount: 31, catalogId: 'pl.rock' })
  ])]);
  assert.match(sideHtml(), /data-id="appleSaved:2"[^>]*>.*<span class="cnt"><span class="sr">Apple Music, 31 songs<\/span><span aria-hidden="true">31 songs<\/span>/);
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:2' } });
  assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: ref('playlist', 'fresh'), refresh: false }], 'the matching stable catalog id supplies the live reference');
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('saving two same-named catalog playlists keeps two saved rows and each opens its own playlist', () => {
 const before = store.appleSaved;
 store.appleSaved = [];
 try {
  connectApple();
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [
   card('playlist', 'pA', 'Twin mix', 'Apple Music: pop', { trackCount: 10, catalogId: 'pl.a' }),
   card('playlist', 'pB', 'Twin mix', 'Apple Music: pop', { trackCount: 10, catalogId: 'pl.b' })
  ])]);
  renderPlaylists();
  const moreButtons = () => [...view().matchAll(/data-act="appleMore" data-ai="(a\d+)"[^>]*aria-label="More options for Twin mix"/g)].map(m => m[1]);
  assert.equal(moreButtons().length, 2);
  env.take();
  browseAct('appleMore', el(moreButtons()[0]));
  assert.match(env.el('#menu').innerHTML, /data-mi="save"[^>]*>.*Save playlist/);
  env.el('#menu')._onPick('save');
  // Saving A must not make B's menu show Remove or reuse A's record.
  browseAct('appleMore', el(moreButtons()[1]));
  assert.match(env.el('#menu').innerHTML, /data-mi="save"[^>]*>.*Save playlist/, 'B still offers Save after its twin was saved');
  env.el('#menu')._onPick('save');
  assert.equal(store.appleSaved.length, 2, 'two distinct catalog playlists keep two records');
  assert.deepEqual(browse.appleSavedRecords().map(r => [r.id, r.catalogId]), [['appleSaved:1', 'pl.a'], ['appleSaved:2', 'pl.b']]);
  assert.equal(appleRowIds(sideHtml()).filter(id => id.startsWith('appleSaved:')).length, 2, 'both saved rows are in the sidebar');
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:1' } });
  assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'pA'), refresh: false }], 'the first saved row opens A');
  back();
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:2' } });
  assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'pB'), refresh: false }], 'the second saved row opens B');
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('saving two same-named cards without stable ids still keeps two records bound to their exact references', () => {
 const before = store.appleSaved;
 store.appleSaved = [];
 try {
  connectApple();
  const A = { ref: ref('playlist', 'noIdA'), title: 'Twin no id', subtitle: 'Curated', catalogId: null };
  const B = { ref: ref('playlist', 'noIdB'), title: 'Twin no id', subtitle: 'Curated', catalogId: null };
  assert.ok(browse.saveApplePlaylist(A));
  // The second card is a different live reference; A's bound record must not be reused.
  assert.ok(browse.saveApplePlaylist(B));
  assert.deepEqual(browse.appleSavedRecords().map(r => r.id), ['appleSaved:1', 'appleSaved:2']);
  assert.equal(browse.appleSavedRecords().some(r => 'ref' in r || 'catalogId' in r), false);
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:2' } });
  assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'noIdB'), refresh: false }], 'B opens its own reference');
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('a feed refresh showing only a same-named playlist does not rebind saved A', () => {
 const before = store.appleSaved;
 store.appleSaved = [];
 try {
  connectApple();
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'rA', 'Twin refresh', 'Apple Music: pop', { trackCount: 10, catalogId: 'pl.a' })])]);
  browseAct('appleMore', el(/data-act="appleMore" data-ai="(a\d+)"[^>]*aria-label="More options for Twin refresh"/.exec(view())[1]));
  env.el('#menu')._onPick('save');
  assert.equal(store.appleSaved.length, 1);
  // Refresh the feed: only B, same title/subtitle, another stable id and reference.
  env.take(); sentLog.length = 0;
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'rB', 'Twin refresh', 'Apple Music: pop', { trackCount: 11, catalogId: 'pl.b' })])]);
  assert.equal(store.appleSaved.length, 1);
  assert.equal(store.appleSaved[0].catalogId, 'pl.a', 'the saved record keeps A\'s stable id');
  assert.match(sideHtml(), /data-id="appleSaved:1"[^>]*>.*<span class="cnt"><span class="sr">Apple Music, 10 songs<\/span><span aria-hidden="true">10 songs<\/span>/, 'the row keeps A\'s own values and provider mark');
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:1' } });
  assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'rA'), refresh: false }], 'A is never rebound to B on refresh');
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('a record without a stable id does not silently rebind after a reload, but an explicit re-save binds it', () => {
 const before = store.appleSaved;
 try {
  connectApple();
  store.appleSaved = libLogic.cleanSavedApplePlaylists([{ id: 'appleSaved:3', catalog: true, title: 'Legacy twin', subtitle: 'Curated', savedAt: 1 }]);
  browse.syncAppleSidebar();
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'freshTwin', 'Legacy twin', 'Curated', { catalogId: 'pl.fresh' })])]);
  assert.equal(sideHtml().includes('data-id="appleSaved:3"'), true);
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:3' } });
  assert.deepEqual(browses(), [], 'title/subtitle alone does not bind the metadata-only record');
  assert.match(env.el('#toast').innerHTML, /This Apple Music item is no longer available\./);
  // Explicit re-save of the live card reuses that metadata-only record and binds it to the live reference.
  browseAct('appleMore', el(/data-act="appleMore" data-ai="(a\d+)"[^>]*aria-label="More options for Legacy twin"/.exec(view())[1]));
  assert.match(env.el('#menu').innerHTML, /data-mi="save"[^>]*>.*Save playlist/);
  env.el('#menu')._onPick('save');
  assert.equal(store.appleSaved.length, 1, 'the metadata-only record is reused');
  assert.deepEqual(browse.appleSavedRecords().map(r => [r.id, r.catalogId]), [['appleSaved:3', 'pl.fresh']]);
  env.take();
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:3' } });
  assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'freshTwin'), refresh: false }]);
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('a stale saved row refreshes its owning feed and retries with the rotated handle of the same catalog playlist', () => {
 const before = store.appleSaved;
 store.appleSaved = [];
 try {
  connectApple();
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'rSaved', 'Saved feed list', 'Curated', { trackCount: 2, catalogId: 'pl.feed' })])]);
  browse.saveApplePlaylist({ ref: ref('playlist', 'rSaved'), title: 'Saved feed list', subtitle: 'Curated', catalogId: 'pl.feed' });
  assert.equal(store.appleSaved.length, 1);
  env.take(); sentLog.length = 0;
  browseAct('appleSidebarOpen', { dataset: { id: 'appleSaved:1' } });
  const first = lastId('playlistTracks');
  assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'rSaved'), refresh: false }]);
  env.take(); sentLog.length = 0;
  failed(first, 'playlistTracks', 'notFound', { detail: ref('playlist', 'rSaved') });
  assert.deepEqual(browses(), [{ view: 'recommendations', refresh: true }], 'the owning recommendations feed is refreshed, not playlistTracks again');
  const refresh = lastId('recommendations');
  env.take(); sentLog.length = 0;
  // The refresh gives the same stable catalog playlist a new opaque handle.
  page(refresh, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'rFresh', 'Saved feed list', 'Curated', { trackCount: 2, catalogId: 'pl.feed' })])]);
  assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: ref('playlist', 'rFresh'), refresh: false }], 'recovery opens the new handle, never the dead one');
  assert.equal(router.route.ref.id, 'rFresh');
  page(lastId('playlistTracks'), 'playlistTracks', [songRow(611, { pos: 0, key: 'pr-1' })], { detail: ref('playlist', 'rFresh') });
  assert.match(tableOf(view()), /Song 611/);
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('stale playlist recovery refuses a same-named card with a different or missing stable catalog id', () => {
 openHome([shelf('g1', 'Made for you', [card('playlist', 'oldP', 'Catalog mix', 'Curated', { catalogId: 'pl.one' })])]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Catalog mix')));
 const first = lastId('playlistTracks');
 assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'oldP'), refresh: false }]);
 env.take(); sentLog.length = 0;
 failed(first, 'playlistTracks', 'notFound', { detail: ref('playlist', 'oldP') });
 assert.deepEqual(browses(), [{ view: 'recommendations', refresh: true }]);
 const refresh = lastId('recommendations');
 env.take(); sentLog.length = 0;
 // Same title/subtitle with another stable id and a new handle is not the same playlist.
 page(refresh, 'recommendations', [shelf('g1', 'Made for you', [
  card('playlist', 'otherP', 'Catalog mix', 'Curated', { catalogId: 'pl.two' }),
  card('playlist', 'noIdP', 'Catalog mix', 'Curated')
 ])]);
 assert.deepEqual(browses(), [], 'metadata alone never opens a rotated playlist handle');
 assert.match(view(), /could not be matched after the list changed/);
});


test('saved playlists clear on sign-out and on a new account generation, and do not reappear before new cards arrive', () => {
 const before = store.appleSaved;
 store.appleSaved = [];
 try {
  connectApple();
  loadLibrary({ ...DEMO, playlists: [] });
  for (const p of [...Lib.playlists.keys()]) Lib.playlists.delete(p);
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const recId = lastId('recommendations'), recentId = lastId('recent');
  page(recentId, 'recent', []);
  page(recId, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'acct-a', 'Account A list', 'Apple Music: rock', { trackCount: 12 })])]);
  browseAct('appleMore', el(/data-act="appleMore" data-ai="(a\d+)"[^>]*aria-label="More options for Account A list"/.exec(view())[1]));
  env.el('#menu')._onPick('save');
  save(); flushSave();
  assert.equal(JSON.parse(sessionStorage.getItem(APPLE_SAVED_KEY) || '[]').length, 1);
  assert.match(sideHtml(), /Account A list/);
  // Explicit sign-out clears the saved list at once.
  status('signedOut');
  assert.deepEqual(store.appleSaved, []);
  assert.deepEqual(JSON.parse(sessionStorage.getItem(APPLE_SAVED_KEY) || '[]'), [], 'sign-out clears the saved session list');
  renderPlaylists();
  assert.equal(sideHtml().includes('Account A list'), false, 'the saved row is gone on sign-out');
  // A new account starts empty even before any new cards arrive.
  connectApple();
  renderPlaylists();
  assert.equal(sideHtml().includes('Account A list'), false, 'the previous account saved row does not reappear');
  // Saving under one generation also clears when the account generation changes without an explicit sign-out.
  page(lastId('libraryPlaylists'), 'libraryPlaylists', []);
  setRoute({ name: 'home' });
  env.take(); sentLog.length = 0;
  renderView({ keepFocus: true });
  const r1 = lastId('recommendations'), r2 = lastId('recent');
  page(r2, 'recent', []);
  page(r1, 'recommendations', [shelf('g1', 'Top picks', [card('playlist', 'gen1', 'Generation one list', 'Curated', { trackCount: 3 })])]);
  browseAct('appleMore', el(/data-act="appleMore" data-ai="(a\d+)"[^>]*aria-label="More options for Generation one list"/.exec(view())[1]));
  env.el('#menu')._onPick('save');
  assert.equal(store.appleSaved.length, 1);
  bstate(GEN + 1);
  assert.deepEqual(store.appleSaved, [], 'a new account generation clears the saved list');
  renderPlaylists();
  assert.equal(sideHtml().includes('Generation one list'), false);
 } finally {
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('sign-out removes the saved session key even when localStorage is full', () => {
 const before = store.appleSaved;
 const realSetItem = localStorage.setItem;
 try {
  connectApple();
  store.appleSaved = libLogic.cleanSavedApplePlaylists([{ id: 'appleSaved:1', catalog: true, catalogId: 'pl.rock', title: 'Rock: hits de 2025', subtitle: 'Apple Music: rock', savedAt: 1 }]);
  browse.syncAppleSidebar();
  save(); flushSave();
  assert.match(sessionStorage.getItem(APPLE_SAVED_KEY) || '', /pl\.rock/);
  localStorage.setItem = () => { throw new Error('quota'); };
  status('signedOut');
  assert.deepEqual(store.appleSaved, []);
  assert.equal(sessionStorage.getItem(APPLE_SAVED_KEY), null, 'the session key is removed directly without going through write()');
 } finally {
  localStorage.setItem = realSetItem;
  store.appleSaved = before;
  save(); flushSave();
  browse.syncAppleSidebar();
 }
});

test('Apple rows: covers arrive without a page redraw, a failed cover falls back, search, sort and the open row', async () => {
 const id = appleOnly();
 art(id, 'b1-0', 'n0');
 art(id, 'b1-5', 'n5', '/art/fedcba9876543210fedcba9876543210.png');
 await new Promise(r => setTimeout(r, browse.BROWSE_ART_REPAINT_MS + 50));
 let html = sideHtml();
 assert.match(html, /data-id="apple:library\.playlist\.n0"[^>]*><span class="art "><img alt="" src="\/art\/0123456789abcdef0123456789abcdef\.jpg" data-tint-src><\/span>/, 'the real cover is drawn');
 assert.match(html, /data-id="apple:library\.playlist\.n5"[^>]*><span class="art "><img alt="" src="\/art\/fedcba9876543210fedcba9876543210\.png" data-tint-src><\/span>/);
 assert.match(html, /data-id="apple:library\.playlist\.n1"[^>]*><span class="art "><svg/, 'one without a cover keeps its placeholder');
 // A cover the host no longer holds is drawn as the placeholder, never as a broken image, and comes back when resent.
 const { markArtBroken } = await import('../../ui/js/ui/art.js');
 markArtBroken(ARTP);
 renderPlaylists();
 assert.match(sideHtml(), /data-id="apple:library\.playlist\.n0"[^>]*><span class="art "><svg/);
 art(id, 'b1-0', 'n0');
 await new Promise(r => setTimeout(r, browse.BROWSE_ART_REPAINT_MS + 50));
 assert.match(sideHtml(), /data-id="apple:library\.playlist\.n0"[^>]*><span class="art "><img alt="" src="\/art\/0123/, 'the resent path is drawn again');
 // Search covers Apple rows by title.
 PLS.filter = 'pag';
 renderPlaylists();
 assert.deepEqual(sideTitles(sideHtml()), ['pagode']);
 PLS.filter = '';
 // Sort by name and by Most songs (unknown counts last).
 applyPlaylistMenuChoice('sort:name');
 assert.deepEqual(sideTitles(sideHtml()).slice(0, 3), ['2017', 'Alternate Electronic', 'Eletrônica']);
 applyPlaylistMenuChoice('sort:songs');
 assert.deepEqual(sideTitles(sideHtml()).slice(0, 2), ['Alternate Electronic', 'Eletrônica'], 'known counts first');
 applyPlaylistMenuChoice('sort:recent');
 // A row opens its Apple playlist page, exactly like its Library card, and is the open row while that page shows.
 env.take();
 browseAct('appleSidebarOpen', { dataset: { id: 'apple:library.playlist.n6' } });
 assert.equal(router.route.name, 'appleList');
 assert.equal(router.route.view, 'playlistTracks');
 assert.deepEqual(router.route.ref, ref('playlist', 'n6', 'library'));
 assert.equal(router.route.title, 'pagode');
 assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: ref('playlist', 'n6', 'library'), refresh: false }]);
 html = sideHtml();
 assert.match(html, /data-id="apple:library\.playlist\.n6" data-fk="pl:apple:library\.playlist\.n6" aria-current="page"/);
 assert.equal((html.match(/aria-current="page"/g) || []).length, 1, 'only that row');
 // Playing it moves it to the top of Recently played; the order lives in memory only.
 page(lastId('playlistTracks'), 'playlistTracks', [songRow(901, { pos: 0, key: 'pg-1' }), songRow(902, { pos: 1, key: 'pg-2' })], { detail: ref('playlist', 'n6', 'library') });
 browseAct('appleListPlay', el(/data-act="appleListPlay" data-ai="(a\d+)"/.exec(view())[1]));
 assert.equal(sideTitles(sideHtml())[0], 'pagode', 'the played Apple playlist leads Recently played');
 assert.equal(Object.keys(store.plPlayed).some(k => k.startsWith('apple:')), false, 'not written to the saved play order');
 // An unknown or stale row id opens nothing.
 const before = router.route;
 browseAct('appleSidebarOpen', { dataset: { id: 'apple:library.playlist.gone' } });
 browseAct('appleSidebarOpen', { dataset: { id: 'pl.golden-hour' } });
 assert.equal(router.route, before);
 back();
});

test('Apple rows join the merged list with their mark, and follow Show, Group and the filter pill', () => {
 appleOnly();
 Lib.playlists.set('spotify.pl.one', { id: 'spotify.pl.one', title: 'Spotify list', source: 'spotify', cover: ['orb', '#333333', '#444444', '#555555'], songIds: ['s1', 's2'] });
 assert.deepEqual(connectedServices(), ['apple', 'spotify']);
 assert.equal(multiService(), true);
 renderPlaylists();
 let html = sideHtml();
 assert.match(html, /Alternate Electronic<\/span><span class="s plsub"><svg class="svc-logo sm"[^]*?<\/svg><span class="cnt"><span class="sr">Apple Music, 9 songs<\/span><span aria-hidden="true">9 songs<\/span><\/span>/, 'the 12px Apple mark before the count, the service for screen readers');
 assert.match(html, /kpop<\/span><span class="s plsub"><svg class="svc-logo sm"[^]*?<span class="sr">Apple Music, playlist<\/span><span aria-hidden="true">Playlist<\/span>/);
 assert.ok(playlistMenuItems().some(i => i.id === 'show:apple' && i.label === 'Apple Music'));
 assert.equal(applyPlaylistMenuChoice('show:apple'), true);
 html = sideHtml();
 assert.match(env.el('#plFilterPill').innerHTML, /plfilter-t">Only Apple Music<\/span>/);
 assert.equal(appleRowIds(html).length, 9, 'filtering to Apple Music keeps every Apple row');
 assert.doesNotMatch(html, /Spotify list/);
 applyPlaylistMenuChoice('show:spotify');
 assert.equal(appleRowIds(sideHtml()).length, 0, 'and filtering to Spotify leaves them out');
 applyPlaylistMenuChoice('show:all');
 assert.equal(applyPlaylistMenuChoice('group:service'), true);
 html = sideHtml();
 const appleGroup = /<section class="plgroup" aria-label="Apple Music"[^>]*>[^]*?<\/section>/.exec(html)[0];
 assert.match(appleGroup, /<span class="plgroup-name">Apple Music<\/span><span class="plgroup-count">9<\/span>/);
 assert.equal(appleRowIds(appleGroup).length, 9, 'Apple rows sit in the Apple Music group');
 assert.equal((appleGroup.slice(appleGroup.indexOf('plgroup-rows')).match(/<svg class="svc-logo sm"/g) || []).length, 9, 'grouped Apple rows keep the provider mark');
 assert.match(appleGroup.slice(appleGroup.indexOf('plgroup-rows')), /<span class="sr">Apple Music, 9 songs<\/span>/);
 assert.match(html, /data-group="spotify"/);
 applyPlaylistMenuChoice('group:service');
 Lib.playlists.delete('spotify.pl.one');
 renderPlaylists();
 assert.equal((sideHtml().match(/<svg class="svc-logo sm"/g) || []).length, 9, 'back to one service still keeps the marks');
});

test('Apple rows follow further pages quietly, within the bound, and never move focus', () => {
 connectApple();
 loadLibrary({ ...DEMO, playlists: [] });
 for (const p of [...Lib.playlists.keys()]) Lib.playlists.delete(p);
 openLibrary('playlists', 'apple');
 const batch = (from, n = 25) => Array.from({ length: n }, (_, i) => card('playlist', 'f' + (from + i), 'List ' + (from + i), null, { ns: 'library' }));
 env.take();
 page(lastId('libraryPlaylists'), 'libraryPlaylists', batch(0), { next_cursor: 'c2' });
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'c2', refresh: false }], 'the next page is asked on its own, so the sidebar is not stuck at 25');
 env.el('#announce').textContent = 'quiet';
 const focused = withDrawnFocus(() => page(lastId('libraryPlaylists'), 'libraryPlaylists', batch(25), { more: true, next_cursor: 'c3' }));
 assert.deepEqual(focused, [], 'a followed page moves no focus');
 assert.equal(env.el('#announce').textContent, 'quiet', 'and says nothing');
 assert.equal(appleRowIds(sideHtml()).length, 50);
 for (let n = 3; n <= browse.SIDEBAR_MAX_PAGES; n++) page(lastId('libraryPlaylists'), 'libraryPlaylists', batch(n * 25 - 25), { more: true, next_cursor: 'c' + (n + 1) });
 const e = browse.colOf('libraryPlaylists');
 assert.equal(e.items.length, browse.SIDEBAR_MAX_PAGES * 25, 'eight followed pages bring 200 rows');
 env.take();
 renderView({ keepFocus: true });
 assert.deepEqual(browses(), [], 'stops at the page bound');
 assert.equal(appleRowIds(sideHtml()).length, browse.SIDEBAR_MAX_PAGES * 25);
 // A page that adds nothing new ends the follow too.
 connectApple();
 env.take();
 page(lastId('libraryPlaylists'), 'libraryPlaylists', batch(0, 3), { next_cursor: 'd2' });
 const again = lastId('libraryPlaylists');
 page(again, 'libraryPlaylists', batch(0, 3), { more: true, next_cursor: 'd3' });
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'd2', refresh: false }], 'a duplicate-only page asks for nothing more');
 // A redraw keeps a focused sidebar row focused.
 renderPlaylists();
 const list = env.el('#pllist'), calls = [];
 list.contains = () => true;
 list.querySelector = sel => (calls.push(sel), { focus: o => calls.push(o) });
 document.activeElement = { dataset: { fk: 'pl:apple:library.playlist.f1' } };
 list._plHtml = '';
 renderPlaylists();
 assert.deepEqual(calls, ['[data-fk="pl:apple:library.playlist.f1"]', { preventScroll: true }], 'focus returns to the same row without scrolling');
 delete list.contains; delete list.querySelector; document.activeElement = null;
});

test('Apple rows: a failed read keeps local playlists, says so honestly, retries quietly and by Retry; expired asks to sign in again', () => {
 connectApple();
 renderPlaylists();
 assert.match(sideHtml(), /<div class="plskelrows" aria-hidden="true">/, 'loading rows while the first read runs');
 const timers = [];
 const real = globalThis.setTimeout;
 globalThis.setTimeout = (f, ms) => { timers.push([f, ms]); return { unref() {} }; };
 try { failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'busy'); } finally { globalThis.setTimeout = real; }
 let html = sideHtml();
 assert.match(html, /^<div class="plsync" role="status"><div class="plsynchead"><svg class="svc-logo lg muted"[^]*?<span class="plsynctitle">Apple Music didn&#39;t sync<\/span><\/div><p>Your Apple Music playlists couldn&#39;t load\. Banana retries in a minute\.<\/p><div class="plsyncacts"><button class="plsyncbtn primary" data-act="appleSidebarRetry" data-fk="pl:apple:retry">Retry<\/button><button class="plsyncbtn" data-act="appleSettings" data-fk="pl:apple:signin">Sign in again<\/button><\/div><\/div>/);
 assert.match(html, /data-id="pl\.golden-hour"/, 'local playlists stay usable');
 assert.doesNotMatch(html, /plskelrows|No playlists yet/);
 assert.deepEqual(timers.map(t => t[1]).filter(ms => ms === browse.SIDEBAR_RETRY_MS), [browse.SIDEBAR_RETRY_MS], 'one quiet retry is scheduled');
 env.take();
 timers.find(t => t[1] === browse.SIDEBAR_RETRY_MS)[0]();
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', refresh: false }], 'the quiet retry reads the list again');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', NATE().slice(0, 2));
 assert.deepEqual(appleRowIds(sideHtml()), ['apple:library.playlist.n0', 'apple:library.playlist.n1']);
 assert.doesNotMatch(sideHtml(), /plsync/);
 // A later failed Retry keeps the rows from the last good read under the card.
 browse.retryCol(browse.colOf('libraryPlaylists'));
 failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'offline');
 html = sideHtml();
 assert.match(html, /<p>You&#39;re offline\. Showing your Apple Music playlists from the last sync\./);
 assert.deepEqual(appleRowIds(html), ['apple:library.playlist.n0', 'apple:library.playlist.n1'], 'the list never blanks');
 env.take();
 browseAct('appleSidebarRetry', {});
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', refresh: false }], 'Retry reads the list again now');
 // An expired sign in is never retried: Sign in again opens Settings.
 failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'expired');
 html = sideHtml();
 assert.match(html, /<p>Sign in again to bring your Apple Music playlists back\.<\/p><div class="plsyncacts"><button class="plsyncbtn primary" data-act="appleSettings" data-fk="pl:apple:signin">Sign in again<\/button><\/div>/);
 assert.doesNotMatch(html, /appleSidebarRetry|retries in a minute/);
});

/* Runs f with every timer caught; fire() runs the one quiet sidebar retry it left, if any. */
function catchTimers(f) {
 const timers = new Map(), real = [globalThis.setTimeout, globalThis.clearTimeout];
 globalThis.setTimeout = (fn, ms) => { const t = { unref() {} }; timers.set(t, [fn, ms]); return t; };
 globalThis.clearTimeout = t => { if (!timers.delete(t)) real[1](t); };
 try { f(); } finally { [globalThis.setTimeout, globalThis.clearTimeout] = real; }
 return [...timers.values()].filter(t => t[1] === browse.SIDEBAR_RETRY_MS).map(t => t[0]);
}
const LISTS = (from, n = 3) => Array.from({ length: n }, (_, i) => card('playlist', 'g' + (from + i), 'List ' + (from + i), null, { ns: 'library' }));
/* An account whose first page (g0 to g2) is loaded and whose second page is on its way. */
function firstOfTwo() {
 connectApple();
 loadLibrary({ ...DEMO, playlists: [] });
 for (const p of [...Lib.playlists.keys()]) Lib.playlists.delete(p);
 page(lastId('libraryPlaylists'), 'libraryPlaylists', LISTS(0), { next_cursor: 'c2' });
 env.take();
 return lastId('libraryPlaylists');
}
const IDS = (...n) => n.map(i => 'apple:library.playlist.g' + i);

test('Apple rows: a followed page that fails keeps the rows, says some are missing and recovers by the quiet retry and by Retry', () => {
 const second = firstOfTwo();
 const [quiet, ...rest] = catchTimers(() => failed(second, 'libraryPlaylists', 'busy'));
 assert.ok(quiet, 'a quiet retry is scheduled');
 assert.equal(rest.length, 0);
 let html = sideHtml();
 assert.match(html, /didn&#39;t sync<\/span><\/div><p>Some of your Apple Music playlists couldn&#39;t load\. Banana retries in a minute\.<\/p>.*data-act="appleSidebarRetry"/);
 assert.deepEqual(appleRowIds(html), IDS(0, 1, 2), 'the loaded rows stay');
 // The quiet retry asks for the missing page only; failing again offers Retry again.
 quiet();
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'c2', refresh: false }]);
 assert.doesNotMatch(sideHtml(), /plsync/, 'no failure while it is asked again');
 catchTimers(() => failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'offline'));
 assert.match(sideHtml(), /<p>You&#39;re offline\. Some of your Apple Music playlists couldn&#39;t load\. Banana retries in a minute\.<\/p>/);
 // Retry in the sidebar, with the same list open in Library: the page arrives without moving focus or speaking.
 openLibrary('playlists', 'apple');
 env.take(); env.el('#announce').textContent = 'quiet';
 browseAct('appleSidebarRetry', {});
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'c2', refresh: false }]);
 const focused = withDrawnFocus(() => page(lastId('libraryPlaylists'), 'libraryPlaylists', LISTS(3), { more: true }));
 assert.deepEqual(focused, []);
 assert.equal(env.el('#announce').textContent, 'quiet');
 html = sideHtml();
 assert.deepEqual(appleRowIds(html), IDS(0, 1, 2, 3, 4, 5));
 assert.doesNotMatch(html, /plsync/);
 assert.equal(AB.sideRetry, 0);
 // An expired sign in on a further page is not retried.
 assert.deepEqual(catchTimers(() => failed(firstOfTwo(), 'libraryPlaylists', 'expired')), []);
 assert.match(sideHtml(), /<p>Sign in again to load the rest of your Apple Music playlists\.<\/p>/);
 assert.doesNotMatch(sideHtml(), /appleSidebarRetry|retries in a minute/);
 // A page the bridge refuses to send at all is a failed page too.
 connectApple();
 const real = window.banana.appleBrowse, first = lastId('libraryPlaylists');
 window.banana.appleBrowse = () => null;
 try { assert.equal(catchTimers(() => page(first, 'libraryPlaylists', LISTS(0), { next_cursor: 'c2' })).length, 1); } finally { window.banana.appleBrowse = real; }
 assert.match(sideHtml(), /Some of your Apple Music playlists couldn&#39;t load\. Banana retries in a minute/);
});

test('Apple rows: quiet retries stay bounded when the first page loads and the next one always fails', () => {
 let timers = catchTimers(() => failed(firstOfTwo(), 'libraryPlaylists', 'stale'));
 let rounds = 0;
 while (timers.length && rounds < 10) {
  rounds++;
  const fire = timers[0];
  timers = catchTimers(() => {
   fire();
   page(lastId('libraryPlaylists'), 'libraryPlaylists', LISTS(0), { next_cursor: 'c2' });
   failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'stale');
  });
 }
 assert.equal(rounds, browse.SIDEBAR_RETRIES);
 assert.match(sideHtml(), /Some of your Apple Music playlists couldn&#39;t load\.<\/p>/, 'no retry is promised any more, Retry stays');
 assert.match(sideHtml(), /appleSidebarRetry/);
});

/* A clock the test moves by hand, and a host that answers like the desktop worker: a next page asked for within 250 ms of the
   last stored page is refused as busy and keeps its cursor. fails(offset) makes that page fail for real. */
function withWorker(total, fails, f) {
 const real = [globalThis.setTimeout, globalThis.clearTimeout, window.banana.appleBrowse];
 let now = 0, n = 0, stored = -Infinity, busy = 0, sends = 0;
 const timers = new Map();
 globalThis.setTimeout = (fn, ms = 0) => { const t = { unref() {}, n: ++n }; timers.set(t, [now + ms, fn]); return t; };
 globalThis.clearTimeout = t => { timers.delete(t); };
 const advance = ms => {
  const end = now + ms;
  for (;;) {
   const due = [...timers].filter(([, [at]]) => at <= end).sort((a, b) => a[1][0] - b[1][0] || a[0].n - b[0].n)[0];
   if (!due) break;
   timers.delete(due[0]); now = due[1][0]; due[1][1]();
  }
  now = end;
 };
 const serve = (id, p) => {
  sends++;
  const at = p.cursor ? Number(p.cursor.slice(1)) : 0;
  if (p.cursor && now - stored < 250) { busy++; setTimeout(() => failed(id, p.view, 'busy'), 0); return; }
  setTimeout(() => {
   if (fails(at)) { failed(id, p.view, 'timeout'); return; }
   stored = now;
   page(id, p.view, LISTS(at, Math.min(25, total - at)), { hold: true, more: at > 0, ...(at + 25 < total ? { next_cursor: 'w' + (at + 25) } : {}) });
  }, 40);
 };
 try {
  window.banana.appleBrowse = p => { const id = real[2](p); if (p.view === 'libraryPlaylists') serve(id, p); return id; };
  connectApple();
  loadLibrary({ ...DEMO, playlists: [] });
  for (const p of [...Lib.playlists.keys()]) Lib.playlists.delete(p);
  f({ advance, get busy() { return busy; }, get sends() { return sends; } });
 } finally {
  status('signedOut');
  [globalThis.setTimeout, globalThis.clearTimeout, window.banana.appleBrowse] = real;
 }
}

test('Apple rows: eight pages load on their own past the host\'s Load more cooldown, without one refusal', () => {
 const cooldown = /load_more_cooldown: Duration::from_millis\((\d+)\)/.exec(read('crates/banana-desktop/src/apple/worker.rs'));
 assert.ok(browse.BROWSE_FOLLOW_MS >= Number(cooldown[1]) + 50, 'the wait stays clear of the worker\'s real cooldown');
 withWorker(260, () => false, w => {
  w.advance(40);
  assert.equal(appleRowIds(sideHtml()).length, 25);
  // While the next page waits, the list counts as loading more: a click on Load more sends nothing early.
  assert.equal(browse.colOf('libraryPlaylists').more, 'loading');
  assert.equal(browse.request(browse.colOf('libraryPlaylists'), 'more'), false);
  w.advance(5000);
  assert.equal(appleRowIds(sideHtml()).length, browse.SIDEBAR_MAX_PAGES * 25);
  assert.equal(w.busy, 0, 'no routine refusal');
  assert.equal(w.sends, browse.SIDEBAR_MAX_PAGES, 'one request a page, up to the bound');
  assert.doesNotMatch(sideHtml(), /plsync/);
  w.advance(10 * browse.SIDEBAR_RETRY_MS);
  assert.equal(w.sends, browse.SIDEBAR_MAX_PAGES, 'and nothing after it');
 });
});

test('Apple rows: new rows give the quiet retries back, a page that always fails uses them up', () => {
 // Every next page fails once before it loads: more failures than the budget, but each is followed by progress.
 const once = new Set();
 withWorker(200, at => at > 0 && !once.has(at) && !!once.add(at), w => {
  w.advance(9 * browse.SIDEBAR_RETRY_MS);
  assert.equal(once.size, 7);
  assert.equal(appleRowIds(sideHtml()).length, browse.SIDEBAR_MAX_PAGES * 25);
  assert.doesNotMatch(sideHtml(), /plsync/);
 });
 // Page three never loads: the first request and three retries, then only Retry asks again.
 let tries = 0;
 withWorker(200, at => at === 50 && !!++tries, w => {
  w.advance(20 * browse.SIDEBAR_RETRY_MS);
  assert.equal(tries, 1 + browse.SIDEBAR_RETRIES);
  assert.equal(appleRowIds(sideHtml()).length, 50);
  assert.match(sideHtml(), /Some of your Apple Music playlists couldn&#39;t load\.<\/p>.*appleSidebarRetry/);
 });
});

test('a next page waiting for the cooldown is dropped with its account, its read or a refresh', () => {
 withWorker(200, () => false, w => {
  w.advance(40);
  const sends = w.sends;
  bstate(GEN, { ...ALL, libraryPlaylists: false });
  w.advance(5000);
  assert.equal(w.sends, sends, 'the read was turned off');
  bstate(GEN, ALL);
  w.advance(40);
  browse.request(browse.colOf('libraryPlaylists'), 'refresh');
  w.advance(5000);
  assert.equal(w.sends, sends + 1 + browse.SIDEBAR_MAX_PAGES, 'a refresh starts over with one chain of pages');
  assert.equal(w.busy, 0);
  GEN++; bstate();
  w.advance(40);
  const before = w.sends;
  status('signedOut');
  w.advance(5000);
  assert.equal(w.sends, before, 'signed out');
 });
});

test('recovery of a dead playlist reference waits for the cooldown too', () => {
 withWorker(50, () => false, w => {
  w.advance(5000);
  assert.equal(appleRowIds(sideHtml()).length, 50);
  browseAct('appleSidebarOpen', { dataset: { id: IDS(30)[0] } });
  const target = ref('playlist', 'g30', 'library');
  failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: target });
  env.take();
  w.advance(5000);
  assert.equal(w.busy, 0);
  assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'w25', refresh: false }, { view: 'playlistTracks', detail: target, refresh: false }], 'found on the second page and read again');
  assert.doesNotMatch(sideHtml(), /plsync/);
 });
});

test('Apple rows: a row kept after a failed refresh still opens its playlist; another account\'s never does', () => {
 catchTimers(() => failed(firstOfTwo(), 'libraryPlaylists', 'stale'));
 browseAct('appleSidebarRetry', {});
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', refresh: true }], 'a dead cursor reads the list again');
 catchTimers(() => failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'busy'));
 assert.deepEqual(browse.colOf('libraryPlaylists').items, []);
 assert.deepEqual(appleRowIds(sideHtml()), IDS(0, 1, 2));
 env.take();
 browseAct('appleSidebarOpen', { dataset: { id: IDS(1)[0] } });
 assert.deepEqual(router.route.ref, ref('playlist', 'g1', 'library'));
 assert.equal(router.route.title, 'List 1');
 assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: ref('playlist', 'g1', 'library'), refresh: false }]);
 assert.match(sideHtml(), /data-id="apple:library\.playlist\.g1"[^>]*aria-current="page"/);
 // Playing it counts too, although the list itself has not come back.
 page(lastId('playlistTracks'), 'playlistTracks', [songRow(921, { pos: 0, key: 'kept-1' })], { detail: ref('playlist', 'g1', 'library') });
 browseAct('appleListPlay', el(/data-act="appleListPlay" data-ai="(a\d+)"/.exec(view())[1]));
 assert.equal(appleRowIds(sideHtml())[0], IDS(1)[0]);
 // The next account generation: the same row id opens nothing, before and after its own list fails.
 setRoute({ name: 'home' });
 GEN++;
 bstate();
 const before = router.route;
 browseAct('appleSidebarOpen', { dataset: { id: IDS(1)[0] } });
 catchTimers(() => failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'busy'));
 browseAct('appleSidebarOpen', { dataset: { id: IDS(1)[0] } });
 assert.equal(router.route, before);
});

test('Apple rows: Retry still asks after a failed next page is followed by a failed refresh', () => {
 // A card from the list meets a dead reference after page two failed; recovery refreshes the list and that fails too.
 catchTimers(() => failed(firstOfTwo(), 'libraryPlaylists', 'timeout'));
 browseAct('appleSidebarOpen', { dataset: { id: IDS(0)[0] } });
 failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: ref('playlist', 'g0', 'library') });
 assert.deepEqual(browses().slice(-1), [{ view: 'libraryPlaylists', refresh: true }], 'recovery refreshes the list');
 const [quiet] = catchTimers(() => failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'offline'));
 assert.match(sideHtml(), /retries in a minute/);
 env.take();
 quiet();
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', refresh: false }], 'the promised retry is really sent');
 catchTimers(() => failed(lastId('libraryPlaylists'), 'libraryPlaylists', 'offline'));
 env.take();
 browseAct('appleSidebarRetry', {});
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', refresh: false }], 'and so is Retry');
});

test('Recently played keeps same-named Apple playlists apart, orders plays in the same millisecond and survives new references', () => {
 const twins = p => [card('playlist', p + '0', 'Mix', null, { ns: 'library' }), card('playlist', p + '1', 'Mix', null, { ns: 'library' }), card('playlist', p + '2', 'Other', null, { ns: 'library' })];
 const ids = (...k) => k.map(x => 'apple:library.playlist.' + x);
 const played = k => browse.noteApplePlayed(ref('playlist', k, 'library'));
 connectApple();
 loadLibrary({ ...DEMO, playlists: [] });
 for (const p of [...Lib.playlists.keys()]) Lib.playlists.delete(p);
 page(lastId('libraryPlaylists'), 'libraryPlaylists', twins('t'));
 const now = Date.now;
 Date.now = () => 1800000000000;
 try {
  played('t0'); played('t1');
  assert.deepEqual(appleRowIds(sideHtml()), ids('t1', 't0', 't2'), 'the second of two same-named playlists leads once it is played last');
  played('t2'); played('t0');
  assert.deepEqual(appleRowIds(sideHtml()), ids('t0', 't2', 't1'));
  // The host names every playlist anew when the list is read again; each keeps its own place.
  browse.request(browse.colOf('libraryPlaylists'), 'refresh');
  page(lastId('libraryPlaylists'), 'libraryPlaylists', twins('u'));
  assert.deepEqual(appleRowIds(sideHtml()), ids('u0', 'u2', 'u1'));
  played('u1');
  assert.deepEqual(appleRowIds(sideHtml()), ids('u1', 'u0', 'u2'));
  assert.equal(AB.played.size, 3, 'a play under the old reference is replaced, not kept beside the new one');
 } finally { Date.now = now; }
});

test('a quiet redraw keeps the keyboard on a group header', () => {
 appleOnly();
 Lib.playlists.set('spotify.pl.one', { id: 'spotify.pl.one', title: 'Spotify list', source: 'spotify', cover: ['orb', '#333333', '#444444', '#555555'], songIds: ['s1'] });
 applyPlaylistMenuChoice('group:service');
 const list = env.el('#pllist'), calls = [];
 assert.match(sideHtml(), /data-group="apple" data-fk="plg:apple" aria-expanded="true"/);
 assert.match(sideHtml(), /data-group="spotify" data-fk="plg:spotify"/);
 list.contains = () => true;
 list.querySelector = sel => (calls.push(sel), { focus: o => calls.push(o) });
 document.activeElement = { dataset: { fk: 'plg:apple' } };
 try {
  Lib.playlists.get('spotify.pl.one').title = 'Renamed';
  renderPlaylists();
  assert.deepEqual(calls, ['[data-fk="plg:apple"]', { preventScroll: true }]);
 } finally {
  delete list.contains; delete list.querySelector; document.activeElement = null;
  applyPlaylistMenuChoice('group:service');
  Lib.playlists.delete('spotify.pl.one');
 }
});

test('turning the playlists read off and on within one generation starts over: no old rows, play order or retry', () => {
 const second = firstOfTwo();
 browse.noteApplePlayed(ref('playlist', 'g2', 'library'));
 const [quiet] = catchTimers(() => failed(second, 'libraryPlaylists', 'busy'));
 // A playlist page waiting for this list settles instead of loading for good.
 browseAct('appleSidebarOpen', { dataset: { id: IDS(0)[0] } });
 failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: ref('playlist', 'g0', 'library') });
 const late = lastId('libraryPlaylists');
 bstate(GEN, { ...ALL, libraryPlaylists: false });
 assert.equal(appleRowIds(sideHtml()).length, 0);
 assert.equal(browse.colOf('libraryPlaylists'), null);
 assert.equal(browse.colOf('playlistTracks', ref('playlist', 'g0', 'library')).state, 'failed');
 assert.deepEqual([AB.played.size, AB.sideLast.length, AB.sideRetry, AB.sideRetries], [0, 0, 0, 0]);
 env.take();
 quiet();
 page(late, 'libraryPlaylists', LISTS(0));
 assert.deepEqual(browses(), [], 'the old retry asks for nothing');
 assert.equal(appleRowIds(sideHtml()).length, 0);
 bstate(GEN, ALL);
 assert.deepEqual(browses().filter(b => b.view === 'libraryPlaylists'), [{ view: 'libraryPlaylists', refresh: false }]);
 page(lastId('libraryPlaylists'), 'libraryPlaylists', LISTS(0));
 assert.deepEqual(appleRowIds(sideHtml()), IDS(0, 1, 2), 'Apple\'s own order again');
});

test('failed covers of a full sidebar beside a full list page all stay marked, so the page settles', async () => {
 const { markArtBroken, artBroken, artArrived } = await import('../../ui/js/ui/art.js');
 const urls = Array.from({ length: 2 * browse.MAX_LIST_ITEMS + 1 }, (_, i) => '/art/' + (i + 1).toString(16).padStart(32, '0') + '.png');
 for (const u of urls) assert.equal(markArtBroken(u), true);
 assert.ok(urls.every(artBroken), 'no mark pushes out another that is on screen');
 assert.ok(urls.every(u => !markArtBroken(u)), 'so a redraw finds nothing new to draw');
 urls.forEach(artArrived);
});

test('Apple rows go with sign-out, a new account or a disabled read, and come back only for the confirmed account', () => {
 appleOnly();
 browseAct('appleSidebarOpen', { dataset: { id: 'apple:library.playlist.n2' } });
 page(lastId('playlistTracks'), 'playlistTracks', [songRow(911, { pos: 0, key: 'o-1' })], { detail: ref('playlist', 'n2', 'library') });
 browseAct('appleListPlay', el(/data-act="appleListPlay" data-ai="(a\d+)"/.exec(view())[1]));
 assert.equal(browse.AB.played.size, 1);
 // Sign-out: every Apple row and its order go at once; a late page never brings them back.
 const late = lastId('libraryPlaylists');
 status('signedOut');
 assert.equal(appleRowIds(sideHtml()).length, 0);
 assert.doesNotMatch(sideHtml(), /plskel|plsync|Apple Music/);
 assert.equal(browse.AB.played.size, 0, 'the play order went with the account');
 page(late, 'libraryPlaylists', NATE());
 assert.equal(appleRowIds(sideHtml()).length, 0);
 // A new account generation: the old rows go and the new account's playlists are read.
 appleOnly();
 env.take();
 GEN++;
 bstate();
 assert.equal(appleRowIds(sideHtml()).length, 0, 'old account rows are gone at once');
 assert.deepEqual(browses().filter(b => b.view === 'libraryPlaylists'), [{ view: 'libraryPlaylists', refresh: false }]);
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'z1', 'New account list', null, { ns: 'library' })]);
 assert.deepEqual(sideTitles(sideHtml()), ['New account list']);
 // A browse state without the playlists read: no rows and nothing asked.
 env.take();
 GEN++;
 bstate(GEN, { ...ALL, libraryPlaylists: false });
 assert.equal(appleRowIds(sideHtml()).length, 0);
 assert.deepEqual(browses().filter(b => b.view === 'libraryPlaylists'), []);
 assert.doesNotMatch(sideHtml(), /plskel/);
});

test('Library albums and artists stay hidden until flagged, then draw album cards, artist circles and library artist albums', () => {
 const on = { ...ALL, libraryAlbums: true, libraryArtists: true, artistAlbums: true };
 connectApple(on);
 openLibrary('albums', 'apple');
 assert.deepEqual(browses(), [{ view: 'libraryAlbums', refresh: false }]);
 let id = lastId('libraryAlbums');
 page(id, 'libraryAlbums', [card('album', 'a1', 'Blonde', 'Frank Ocean', { ns: 'library' }), card('album', 'a2', 'Quiet Album', null, { ns: 'library' })]);
 let html = view();
 assert.match(html, /data-section="songs"[^>]*>Songs<\/button><button class="pilltab" data-act="libSection" data-section="albums"[^>]*aria-pressed="true">Albums<\/button><button class="pilltab" data-act="libSection" data-section="artists"[^>]*>Artists<\/button><button class="pilltab" data-act="libSection" data-section="playlists"[^>]*>Playlists<\/button>/);
 assert.match(html, /<div class="shelf agrid" data-cols="6"><div class="card acard"><button class="open" data-act="appleOpen" data-ai="a\d+" data-fk="i0:o" aria-label="Open Blonde">/);
 assert.match(html, /aria-label="Play Blonde"/);
 assert.match(html, /<div class="meta">2 albums loaded<\/div>/);
 // Artists are circles with the placeholder avatar, never square cards: the library artist carries only its name.
 openLibrary('artists', 'apple');
 assert.deepEqual(browses().slice(-1), [{ view: 'libraryArtists', refresh: false }]);
 id = lastId('libraryArtists');
 page(id, 'libraryArtists', [
  { kind: 'card', reference: ref('artist', 'lib1', 'library'), title: 'Mitski', subtitle: null, trackCount: null },
  { kind: 'card', reference: ref('artist', 'lib2', 'library'), title: 'Bedroom Band', subtitle: null, trackCount: null }
 ]);
 html = view();
 assert.match(html, /<div class="shelf" data-cols="7"><div class="circ" data-fk="i0"><button class="open" data-act="appleOpen" data-ai="a\d+" data-fk="i0:o" aria-label="Open Mitski"><span class="art ">.*viewBox="0 0 100 100".*<\/svg><\/span><\/button><span class="t ellipsis">Mitski<\/span><\/div>/);
 assert.match(html, /<div class="circ" data-fk="i1"><button class="open" data-act="appleOpen" data-ai="a\d+" data-fk="i1:o" aria-label="Open Bedroom Band">.*Bedroom Band<\/span><\/div>/);
 assert.doesNotMatch(html, /<img|data-act="applePlay"[^>]*aria-label="Play Mitski"/, 'no fake artist art and artists are not playable cards');
 env.take();
 browseAct('appleOpen', el(/data-act="appleOpen" data-ai="(a\d+)"/.exec(html)[1]));
 assert.equal(router.route.name, 'appleList');
 assert.equal(router.route.view, 'artistAlbums');
 assert.deepEqual(router.route.ref, ref('artist', 'lib1', 'library'));
 assert.deepEqual(browses().slice(-1), [{ view: 'artistAlbums', detail: ref('artist', 'lib1', 'library'), refresh: false }]);
 const artistAlbumsId = lastId('artistAlbums');
 page(artistAlbumsId, 'artistAlbums', [card('album', 'a4', 'Puberty 2', 'Mitski', { ns: 'library' })], { detail: ref('artist', 'lib1', 'library') });
 html = view();
 assert.match(html, /<div class="eyebrow">Apple Music artist<\/div><h1>Mitski<\/h1><div class="meta">1 album shown<\/div>/);
 assert.match(html, /<div class="shelf agrid" data-cols="6"><div class="card acard"><button class="open" data-act="appleOpen" data-ai="a\d+" data-fk="i0:o" aria-label="Open Puberty 2">/);
 back();
 assert.deepEqual(router.route, { name: 'library', source: 'apple', section: 'artists' });
 // Empty sections use their own copy.
 openLibrary('playlists', 'apple');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', []);
 assert.ok(view().includes('<div class="empty"><p>' + esc(L.emptyPlaylists) + '</p></div>'));
});

// ---------- Apple playlist and album detail ----------

test('an Apple playlist detail header shows only supplied values, labels partial collections honestly and queues through Apple', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'p9', 'Late Night', 'Curated by Apple Music', { ns: 'library' })]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Late Night')));
 const first = lastId('playlistTracks');
 const pref = ref('playlist', 'p9', 'library');
 let html = view();
 assert.equal(router.route.name, 'appleList');
 assert.match(html, /^<div class="colhead"><span class="art cover">.*?<\/span><div class="info"><div class="kind">Playlist<\/div><h1>Late Night<\/h1><div class="madeby">Curated by Apple Music<\/div><div class="chips"><span class="chip">Apple Music<\/span><\/div>/, 'loading keeps the cover, kind, title, supplied byline and provider only');
 assert.doesNotMatch(html, /Made by you|contenteditable|data-act="libToggle"|data-act="more"/, 'no local ownership controls on an Apple collection');
 assert.match(html, /aria-busy="true"><div class="askrows"/);
 // First page: four occurrences with a repeat and an upload; one more page exists.
 page(first, 'playlistTracks', [
  songRow(11, { pos: 0, key: 'o0', ms: 200000 }), songRow(12, { pos: 1, key: 'o1', availability: 'uploadOnly', identity: { libraryUpload: 'i.12' } }),
  songRow(11, { pos: 2, key: 'o2', ms: 220000 }), songRow(13, { pos: 3, key: 'o3', ms: 180000 })
 ], { detail: pref, next_cursor: 'k2' });
 html = view();
 assert.match(html, /<div class="kind">Playlist<\/div><h1>Late Night<\/h1><div class="madeby">Curated by Apple Music<\/div><div class="chips"><span class="chip">4 songs shown<\/span><span class="chip">Apple Music<\/span><\/div><div class="colacts"><button class="btn primary" data-act="appleListPlay"[^>]*data-fk="lp">.*Play<\/button><button class="btn ghost" data-act="appleListShuffle"[^>]*data-fk="ls">.*Shuffle<\/button><span class="spacer"><\/span><button class="roundbtn" data-act="appleMore"[^>]*data-fk="cm" aria-haspopup="menu" aria-expanded="false" aria-label="More options for Late Night">/);
 assert.doesNotMatch(html, /data-act="libToggle"|data-act="more" data-kind="playlist"|contenteditable|Made by you/, 'no local edits, library add or rename controls');
 assert.doesNotMatch(html, /class="albfoot"/, 'no totals while a page is missing');
 assert.deepEqual(titlesOf(html), ['Song 11', 'Song 12', 'Song 11', 'Song 13'], 'order and the repeated occurrence stay');
 assert.equal((tableOf(html).match(/data-act="like"/g) || []).length, 3, 'the shared heart shows on catalog playlist rows, never the upload row');
 assert.match(tableOf(html), /data-like-key="apple:c11"/);
 assert.match(tableOf(html), /<div class="ar note" id="arn1">This song can&#39;t play in Banana\.<\/div>/, 'the upload row stays visible with the honest note');
 assert.match(tableOf(html), /data-fk="i1" class="off">.*aria-label="Play Song 12" disabled/, 'its Play control is disabled');
 // Tint and cover come from the deterministic palette, never a remote address.
 assert.match(env.el('#tint').style.background, /^radial-gradient\(/);
 assert.doesNotMatch(html, /<img|https?:\/\//);
 // Load more appends the second half; the wording stays bounded because a null cursor cannot prove completion.
 browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(html)[1]));
 const second = lastId('playlistTracks');
 assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: pref, cursor: 'k2', refresh: false }]);
 page(second, 'playlistTracks', [songRow(14, { pos: 4, key: 'o4', ms: 160000 })], { detail: pref, more: true });
 html = view();
 assert.match(html, /<div class="chips"><span class="chip">5 songs shown<\/span><span class="chip">Apple Music<\/span><\/div>/);
 assert.match(html, /data-act="appleListPlay"[^>]*data-fk="lp">.*Play<\/button><button class="btn ghost" data-act="appleListShuffle"[^>]*data-fk="ls">.*Shuffle<\/button>/, 'actions stay loaded-only');
 assert.doesNotMatch(html, /class="albfoot"/, 'no totals without a verified completion signal');
 assert.doesNotMatch(html, /appleLoadMore/);
 // Collection More -> Add to queue queues every playable loaded row, in order, with no new request.
 env.take();
 browseAct('appleMore', el(/data-act="appleMore" data-ai="(a\d+)"/.exec(html)[1]));
 env.el('#menu')._onPick('queue');
 let calls = env.take();
 assert.deepEqual(calls.filter(c => c[0] === 'appleBrowse'), [], 'the loaded list is reused');
 assert.deepEqual(calls.filter(c => c[0] === 'addToEnd').map(c => c[1].track.identity.catalog), ['c11', 'c11', 'c13', 'c14'], 'addToEnd is sent first to last; the upload is skipped and the repeat is kept');
 assert.deepEqual(calls.filter(c => c[0] === 'playNow'), [], 'Add to queue never interrupts current playback');
 // Row Play on the repeated occurrence starts at that occurrence.
 env.take();
 const rowAi = /data-ai="(a\d+)" data-fk="i2"/.exec(tableOf(view()))[1];
 browseRowPlay({ dataset: { ai: rowAi } });
 calls = env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext');
 assert.deepEqual(calls.map(c => [c[0], c[1].track.identity.catalog]), [['playNow', 'c11'], ['playNext', 'c14'], ['playNext', 'c13']], 'the picked third row starts the queue, with only what follows');
});

test('an Apple album detail from the Albums grid omits an unknown duration and escapes hostile supplied text', () => {
 connectApple({ ...ALL, libraryAlbums: true });
 openLibrary('albums', 'apple');
 page(lastId('libraryAlbums'), 'libraryAlbums', [card('album', 'a7', BAD, BAD, { ns: 'library' })]);
 const html = view();
 assert.ok(html.includes(ESCAPED), 'the hostile title and byline are text');
 assert.doesNotMatch(html, /<img src=x/);
 assert.match(html, /<div class="shelf agrid" data-cols="6"><div class="card acard"><button class="open" data-act="appleOpen"/, 'the albums library draws square cards');
 browseAct('appleOpen', el(/data-act="appleOpen" data-ai="(a\d+)"/.exec(html)[1]));
 assert.equal(router.route.name, 'appleList');
 const id = lastId('albumTracks');
 assert.deepEqual(router.route.ref, ref('album', 'a7', 'library'));
 page(id, 'albumTracks', [songRow(21, { pos: 0, ms: 200000 }), songRow(22, { pos: 1, ms: 0 })], { detail: ref('album', 'a7', 'library') });
 const det = view();
 assert.match(det, /<div class="kind">Album<\/div><h1>/);
 assert.match(det, /<div class="chips"><span class="chip">2 songs shown<\/span><span class="chip">Apple Music<\/span><\/div>/, 'the loaded count stays neutral without duration or totals');
 assert.doesNotMatch(det, /class="albfoot"/);
 back();
 assert.equal(router.route.name, 'library');
 assert.equal(router.route.source, 'apple');
 assert.equal(router.route.section, 'albums');
});

// ---------- Liked songs and Apple Music Favorites ----------

test('Liked songs with Favorites unproven shows the withheld line with no Retry and keeps every local like usable', () => {
 connectApple({ ...ALL, favorites: false });
 setRoute({ name: 'liked', filter: 'all' });
 env.take();
 renderView({ keepFocus: true });
 let html = view();
 assert.match(html, /<h1>Liked songs<\/h1><div class="pilltabs" role="group" aria-label="Liked songs source"><button class="pilltab" data-act="likedFilter" data-filter="all" data-fk="liked:f:all" aria-pressed="true">All<\/button><button class="pilltab" data-act="likedFilter" data-filter="pc" data-fk="liked:f:pc" aria-pressed="false">On this PC<\/button><button class="pilltab" data-act="likedFilter" data-filter="apple" data-fk="liked:f:apple" aria-pressed="false">Apple Music<\/button><\/div>/);
 assert.ok(html.indexOf('id="like-pc"') < html.indexOf('id="like-apple"'), 'On this PC heading before Apple Music');
 assert.match(html, /<h2 id="like-pc">On this PC<\/h2><span class="groupacts"><button class="linkbtn" data-act="playCtx" data-ctx="liked:pc" data-fk="liked:g:pc:play">Play all<\/button>/);
 const localTable = /id="like-pc"[^]*?<\/section>/.exec(html)[0];
 assert.match(localTable, /<table class="tt covers" data-ctx="liked:pc"/);
 assert.match(localTable, /data-act="like"/, 'local rows keep working hearts');
 assert.match(html, /<section class="likesrc" aria-labelledby="like-apple"><div class="sechead"><h2 id="like-apple">Apple Music<span class="srcsub">Favorites<\/span><\/h2><\/div><div class="amsg"><p>Apple Music favorites are unavailable in Banana\.<\/p><\/div><\/section>/);
 assert.doesNotMatch(html, /browseRetry|data-act="appleListPlay"/, 'withheld Favorites has no Retry and no invented rows or actions');
 assert.deepEqual(browses(), [], 'an unproven favorites feed is never requested');
 // The dedicated Apple Music filter states the same withheld line in the page body.
 setRoute({ name: 'liked', filter: 'apple' });
 renderView({ keepFocus: true });
 html = view();
 assert.match(html, /data-filter="apple" data-fk="liked:f:apple" aria-pressed="true"/);
 assert.match(html, /<div class="amsg"><p>Apple Music favorites are unavailable in Banana\.<\/p><\/div>/);
 assert.doesNotMatch(html, /data-act="like"|appleListPlay|browseRetry/, 'no local hearts, play or Retry here');
 // On this PC is the old local list with its own actions.
 setRoute({ name: 'liked', filter: 'pc' });
 renderView({ keepFocus: true });
 html = view();
 assert.match(html, /<div class="acts"><button class="btn primary" data-act="playCtx" data-ctx="liked:pc" data-fk="liked:top:play">.*Play all<\/button><button class="btn ghost" data-act="shuffleCtx" data-ctx="liked:pc" data-fk="liked:top:shuffle">.*Shuffle<\/button><\/div>/);
 assert.doesNotMatch(html, /like-apple|Apple Music Favorites/);
 assert.equal(viewLiked({ name: 'liked', filter: 'pc' }), viewLiked({ name: 'liked', filter: 'pc' }));
});

test('with Favorites enabled, All puts local likes first and Apple Favorites second, separate and read-only, with Apple queueing', () => {
 connectApple({ ...ALL, favorites: true });
 setRoute({ name: 'liked', filter: 'all' });
 env.take();
 renderView({ keepFocus: true });
 assert.deepEqual(browses(), [{ view: 'favorites', refresh: false }], 'Favorites is read once when its view is advertised');
 const id = lastId('favorites');
 renderView({ keepFocus: true });
 let html = view();
 assert.deepEqual(browses().length, 1, 'a redraw never asks again');
 assert.match(html, /aria-busy="true"><div class="askrows"/);
 // Favorites: Apple order, one repeated song, one upload-only favorite. Deliberately shares a title with a local like.
 const dup = localLikedIds()[0];
 const dupTitle = song(dup).title;
 page(id, 'favorites', [
  songRow(41, { pos: 0, key: 'f0', title: dupTitle, artist: 'Apple Artist', album: 'Apple Album', ms: 210000 }), songRow(42, { pos: 1, key: 'f1', availability: 'uploadOnly', identity: { libraryUpload: 'i.42' }, ms: 180000 }),
  songRow(41, { pos: 2, key: 'f2', title: dupTitle, artist: 'Apple Artist', album: 'Apple Album', ms: 210000 }), songRow(43, { pos: 3, key: 'f3', ms: 190000 })
 ], { next_cursor: 'n2' });
 html = view();
 assert.ok(html.indexOf('id="like-pc"') < html.indexOf('id="like-apple"'), 'local likes come first');
 const pcPart = /<section class="likesrc" aria-labelledby="like-pc">[^]*?<\/section>/.exec(html)[0];
 const applePart = /<section class="likesrc" aria-labelledby="like-apple">[^]*?<\/section>/.exec(html)[0];
 assert.match(pcPart, /data-act="like"/, 'local rows keep local hearts');
 assert.match(pcPart, /data-act="playCtx" data-ctx="liked:pc" data-fk="liked:g:pc:play">Play all<\/button><button class="linkbtn" data-act="shuffleCtx" data-ctx="liked:pc" data-fk="liked:g:pc:shuffle">Shuffle<\/button>/, 'local group gets its own Play and Shuffle');
 assert.match(applePart, /<h2 id="like-apple">Apple Music<span class="srcsub">Favorites<\/span><\/h2><span class="groupacts"><button class="linkbtn" data-act="appleListPlay" data-ai="a\d+" data-fk="liked:g:apple:play">Play<\/button><button class="linkbtn" data-act="appleListShuffle" data-ai="a\d+" data-fk="liked:g:apple:shuffle">Shuffle<\/button><\/span>/);
 assert.doesNotMatch(applePart, /data-act="like"|data-act="playCtx"|data-act="shuffleCtx"/, 'Apple favorites are read-only and never local hearts or local lists');
 assert.equal((applePart.match(/data-act="like"/g) || []).length, 0);
 assert.deepEqual(titlesOf(applePart), [dupTitle, 'Song 42', dupTitle, 'Song 43'], 'Apple order and a repeated favorite stay separate from local likes');
 assert.ok(pcPart.includes(dupTitle) && applePart.includes(dupTitle), 'a shared title is never collapsed without a verified recording map');
 assert.match(tableOf(applePart), /<div class="ar note" id="arn1">This song can&#39;t play in Banana\.<\/div>/, 'an upload-only favorite stays visible with the honest note');
 // Apple group Play queues only playable favorites, through the Apple queue path, in order.
 env.take();
 browseAct('appleListPlay', el(/data-act="appleListPlay" data-ai="(a\d+)"/.exec(applePart)[1]));
 let calls = env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext');
 assert.deepEqual(calls.map(c => [c[0], c[1].track.identity.catalog]), [['playNow', 'c41'], ['playNext', 'c43'], ['playNext', 'c41']], 'only playable favorites go, repeat kept');
 // The Apple filter page mirrors the same rows with a header action and count.
 setRoute({ name: 'liked', filter: 'apple' });
 renderView({ keepFocus: true });
 html = view();
 assert.match(html, /<div class="meta">4\+ songs<\/div>/);
 assert.match(html, /<div class="acts"><button class="btn primary" data-act="appleListPlay" data-ai="a\d+" data-fk="liked:top:play">.*Play<\/button><button class="btn ghost" data-act="appleListShuffle" data-ai="a\d+" data-fk="liked:top:shuffle">.*Shuffle<\/button><\/div>/);
 assert.doesNotMatch(html, /like-pc|data-act="like"/);
 // Final cursor page still keeps bounded wording: a cleared cursor cannot prove there were no trimmed rows.
 browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(html)[1]));
 const next = lastId('favorites');
 assert.deepEqual(sentLog[sentLog.length - 1][1], { view: 'favorites', cursor: 'n2', refresh: false }, 'Load more sends the host cursor');
 page(next, 'favorites', [songRow(44, { pos: 4, key: 'f4', ms: 150000 })], { more: true });
 html = view();
 assert.match(html, /Play<\/button>.*Shuffle<\/button>/, 'list actions stay loaded-only');
 assert.match(html, /<div class="meta">5 songs loaded<\/div>/);
 assert.doesNotMatch(html, /appleLoadMore/);
});

test('Favorites states: empty, a host answering favoritesUnavailable, offline failure with Retry, and new-account clears', () => {
 connectApple({ ...ALL, favorites: true });
 openLiked('apple');
 let id = lastId('favorites');
 page(id, 'favorites', []);
 renderView({ keepFocus: true });
 let html = view();
 assert.ok(html.includes('<p class="scmsg">No Apple Music favorites yet.</p>'));
 assert.doesNotMatch(html, /browseRetry|appleListPlay/);
 // The host advertises favorites but answers favoritesUnavailable: settled withheld copy, no Retry, and no second request.
 connectApple({ ...ALL, favorites: true });
 openLiked('apple');
 id = lastId('favorites');
 failed(id, 'favorites', 'favoritesUnavailable');
 html = view();
 assert.match(html, /<div class="amsg"><p>Apple Music favorites are unavailable in Banana\.<\/p><\/div>/);
 assert.doesNotMatch(html, /browseRetry/, 'withheld Favorites offers no misleading Retry');
 env.take();
 renderView({ keepFocus: true });
 assert.deepEqual(browses(), [], 'no automatic retry of a withheld favorites feed');
 // A real network failure is retriable, scoped to Favorites.
 connectApple({ ...ALL, favorites: true });
 openLiked('apple');
 id = lastId('favorites');
 failed(id, 'favorites', 'offline');
 html = view();
 assert.match(html, /You&#39;re offline\. Apple Music playback needs a connection\.<\/p><button class="btn ghost" data-act="browseRetry" data-ai="a\d+" data-fk="retry:favorites">Retry<\/button>/);
 env.take();
 browseAct('browseRetry', el(/data-act="browseRetry" data-ai="(a\d+)"/.exec(view())[1]));
 assert.deepEqual(browses(), [{ view: 'favorites', refresh: false }]);
 page(lastId('favorites'), 'favorites', [songRow(51, { pos: 0, key: 'x0', availability: 'unavailable' })]);
 html = view();
 assert.match(html, /class="off">.*aria-label="Play Song 51" disabled.*This song can&#39;t play in Banana\./);
 assert.match(html, /<div class="meta">1 song loaded<\/div>/);
 // Leaving the account clears every favorite row and returns Apple's views to their local parents in history.
 assert.ok(AB.songs.size > 0);
 status('signedOut');
 assert.equal(AB.cols.size, 0);
 assert.equal(AB.songs.size, 0);
 assert.equal(router.route.name, 'liked');
 assert.equal(router.route.filter, 'all', 'Liked songs falls back from the Apple filter to All');
 assert.equal(backStack.some(e => e.route && ((e.route.name === 'liked' && e.route.filter === 'apple') || (e.route.name === 'library' && e.route.source === 'apple'))), false, 'Apple library/liked entries leave history on disconnect');
 html = view();
 assert.doesNotMatch(html, /Song 51|data-act="like"[^>]*data-id="x/, 'no favorite rows survive');
 assert.match(html, /id="like-pc"[^]*?data-act="like"/, 'local likes stay usable');
 assert.equal(SIDEBAR.apple.connected, false);
});

// ---------- stale host references: refresh the owning feed once and retry ----------

test('a stale card in a Home shelf refreshes the recommendations feed and reopens the exact card reference once', () => {
 openHome([shelf('g1', 'Made for you', [card('album', 'd1', 'First album', 'Artist')])]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open First album')));
 const first = lastId('albumTracks');
 assert.deepEqual(browses().slice(-1), [{ view: 'albumTracks', detail: ref('album', 'd1'), refresh: false }]);
 env.take(); sentLog.length = 0;
 // The worker evicted the recommendations collection that issued this detail handle.
 failed(first, 'albumTracks', 'notFound', { detail: ref('album', 'd1') });
 assert.deepEqual(browses(), [{ view: 'recommendations', refresh: true }], 'the nested shelf card refreshes its owning feed with refresh:true');
 assert.match(view(), /aria-busy="true"><div class="askrows"/, 'the detail waits on its skeleton while the owning feed is fresh');
 const refresh = lastId('recommendations');
 env.take(); sentLog.length = 0;
 page(refresh, 'recommendations', [shelf('g1', 'Made for you', [card('album', 'd1', 'First album', 'Artist')])]);
 assert.deepEqual(browses(), [{ view: 'albumTracks', detail: ref('album', 'd1'), refresh: false }], 'the same exact card reference is opened again');
 assert.equal(router.route.id, 'albumTracks:catalog.album.d1');
 assert.equal(router.route.ref.id, 'd1');
 page(lastId('albumTracks'), 'albumTracks', [songRow(501, { pos: 0, key: 'fresh-row' })], { detail: ref('album', 'd1') });
 let html = view();
 assert.match(html, /<div class="kind">Album<\/div><h1>First album<\/h1>/);
 assert.match(tableOf(html), /Song 501/);
 assert.doesNotMatch(html, /browseRetry/);
 back();
 assert.equal(router.route.name, 'home');
 assert.match(view(), /aria-label="Open First album"/, 'Back returns to the refreshed Home card');
});

test('Play on a card whose track read is stale refreshes the owning feed, reopens the exact tracks and starts them once', () => {
 openHome([shelf('g1', 'Mix', [card('album', 'p1', 'Play album', 'Artist')])]);
 env.take(); sentLog.length = 0;
 browseAct('applePlay', el(tok('applePlay', 'Play Play album')));
 assert.deepEqual(browses(), [{ view: 'albumTracks', detail: ref('album', 'p1'), refresh: false }], 'Play reads the collection tracks first');
 const first = lastId('albumTracks');
 env.take(); sentLog.length = 0;
 failed(first, 'albumTracks', 'notFound', { detail: ref('album', 'p1') });
 assert.deepEqual(browses(), [{ view: 'recommendations', refresh: true }], 'the owning feed is refreshed before the detail retry');
 const refresh = lastId('recommendations');
 env.take(); sentLog.length = 0;
 page(refresh, 'recommendations', [shelf('g1', 'Mix', [card('album', 'p1', 'Play album', 'Artist')])]);
 assert.deepEqual(browses(), [{ view: 'albumTracks', detail: ref('album', 'p1'), refresh: false }], 'the exact reference is read once');
 assert.equal(router.route.name, 'home', 'Play never leaves the page');
 const retried = lastId('albumTracks');
 env.take(); sentLog.length = 0;
 page(retried, 'albumTracks', [songRow(71, { pos: 0, key: 'p-1' }), songRow(72, { pos: 1, key: 'p-2' })], { detail: ref('album', 'p1') });
 assert.deepEqual(env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext').map(c => [c[0], c[1].track.identity.catalog]),
  [['playNow', 'c71'], ['playNext', 'c72']], 'the queued Play waits for the fresh detail and runs once');
});

test('a stale card directly in Recently played refreshes that top-level feed and reopens its exact reference', () => {
 openHome([], [card('album', 'r1', 'Recent album', 'Artist')]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Recent album')));
 const first = lastId('albumTracks');
 env.take(); sentLog.length = 0;
 failed(first, 'albumTracks', 'stale', { detail: ref('album', 'r1') });
 assert.deepEqual(browses(), [{ view: 'recent', refresh: true }], 'the direct Recent card refreshes the recent feed');
 const refresh = lastId('recent');
 env.take(); sentLog.length = 0;
 page(refresh, 'recent', [card('album', 'r1', 'Recent album', 'Artist')]);
 assert.deepEqual(browses(), [{ view: 'albumTracks', detail: ref('album', 'r1'), refresh: false }]);
 assert.equal(router.route.ref.id, 'r1');
 page(lastId('albumTracks'), 'albumTracks', [songRow(502, { pos: 0, key: 'recent-row' })], { detail: ref('album', 'r1') });
 assert.match(tableOf(view()), /Song 502/);
});

test('a stale detail recovery is bounded: a second refusal shows the honest item line with no Retry and no more requests', () => {
 openHome([shelf('g1', 'Mix', [card('album', 'e1', 'Gone album', 'Artist')])]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Gone album')));
 failed(lastId('albumTracks'), 'albumTracks', 'notFound', { detail: ref('album', 'e1') });
 const refresh = lastId('recommendations');
 env.take(); sentLog.length = 0;
 page(refresh, 'recommendations', [shelf('g1', 'Mix', [card('album', 'e1', 'Gone album', 'Artist')])]);
 assert.deepEqual(browses(), [{ view: 'albumTracks', detail: ref('album', 'e1'), refresh: false }]);
 const retry = lastId('albumTracks');
 env.take(); sentLog.length = 0;
 failed(retry, 'albumTracks', 'notFound', { detail: ref('album', 'e1') });
 assert.deepEqual(browses(), [], 'the owning feed is never refreshed a second time');
 const html = view();
 assert.match(html, /<div class="amsg"><p role="status">This Apple Music item is no longer available\.<\/p><\/div>/);
 assert.doesNotMatch(html, /browseRetry/, 'no Retry button sends the dead handle again');
 assert.equal(router.route.ref.id, 'e1');
});

test('a stale card whose refreshed feed no longer lists it ends on the honest item line without looping', () => {
 openHome([shelf('g1', 'Mix', [card('album', 'm1', 'Missing album', 'Artist')])]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Missing album')));
 failed(lastId('albumTracks'), 'albumTracks', 'notFound', { detail: ref('album', 'm1') });
 const refresh = lastId('recommendations');
 env.take(); sentLog.length = 0;
 page(refresh, 'recommendations', [shelf('g1', 'Mix', [card('album', 'other', 'Another album', 'Artist')])]);
 assert.deepEqual(browses(), [], 'no detail request is sent for a card that is gone');
 assert.match(view(), /This Apple Music item is no longer available\./);
 assert.doesNotMatch(view(), /browseRetry/);
 assert.equal(AB.cols.get('recommendations').state, 'done', 'the refreshed owning feed stays usable');
});

test('an uncorrelated rejected Play next never replays accepted browse commands', () => {
 connectApple();
 openLibrary('songs', 'apple');
 page(lastId('librarySongs'), 'librarySongs', [songRow(31, { pos: 0, key: 'old1' }), songRow(32, { pos: 1, key: 'old2' })]);
 const ai = /data-ai="(a\d+)" data-fk="i0"/.exec(tableOf(view()))[1];
 env.take(); sentLog.length = 0;
 assert.equal(browseRowPlay({ dataset: { ai } }), true);
 assert.deepEqual(env.take().map(c => c[0]), ['playNow', 'playNext'], 'Play now and Play next are independent commands');
 // The host error has no command id: a refused Play next must not be treated as a failed batch and replay Play now or any
 // accepted commands, nor refresh or retry the feed.
 onBridge({ op: 'error', payload: { code: 'notAllowed' } });
 assert.deepEqual(env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext' || c[0] === 'appleBrowse'), [],
  'no accepted command is replayed and no browse refresh is started');
 assert.equal(browse.colOf('librarySongs').state, 'done');
});

test('an unrelated notAllowed error after a browse song play does not restart playback or refresh the feed', () => {
 openHome([shelf('g1', 'Mix', [songRow(81, { pos: 0, key: 'mix-81' })])]);
 env.take(); sentLog.length = 0;
 browseAct('applePlay', el(tok('applePlay', 'Play Song 81')));
 assert.deepEqual(env.take().map(c => c[0]), ['playNow']);
 onBridge({ op: 'error', payload: { code: 'notAllowed' } });
 assert.deepEqual(env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext' || c[0] === 'appleBrowse'), [],
  'an unrelated refusal neither restarts playback nor refreshes the owning feed');
});

test('stale card recovery prefers the exact reference when duplicate-title cards reorder', () => {
 connectApple({ ...ALL, libraryAlbums: true });
 openLibrary('albums', 'apple');
 page(lastId('libraryAlbums'), 'libraryAlbums', [card('album', 'x1', 'Same album', 'Artist', { ns: 'library' }), card('album', 'x2', 'Same album', 'Artist', { ns: 'library' })]);
 const opens = [...view().matchAll(/data-act="appleOpen" data-ai="(a\d+)"[^>]*aria-label="Open Same album"/g)].map(m => m[1]);
 assert.equal(opens.length, 2);
 browseAct('appleOpen', el(opens[1]));
 const first = lastId('albumTracks');
 assert.deepEqual(browses().slice(-1), [{ view: 'albumTracks', detail: ref('album', 'x2', 'library'), refresh: false }]);
 env.take(); sentLog.length = 0;
 failed(first, 'albumTracks', 'notFound', { detail: ref('album', 'x2', 'library') });
 const refresh = lastId('libraryAlbums');
 env.take(); sentLog.length = 0;
 // Same two cards reordered with the same opaque handles: the exact reference chooses x2, not whichever comes first.
 page(refresh, 'libraryAlbums', [card('album', 'x2', 'Same album', 'Artist', { ns: 'library' }), card('album', 'x1', 'Same album', 'Artist', { ns: 'library' })]);
 assert.deepEqual(browses(), [{ view: 'albumTracks', detail: ref('album', 'x2', 'library'), refresh: false }]);
 assert.equal(router.route.ref.id, 'x2');
 page(lastId('albumTracks'), 'albumTracks', [songRow(511, { pos: 0, key: 'x2-row' })], { detail: ref('album', 'x2', 'library') });
 assert.match(tableOf(view()), /Song 511/);
});

test('stale card recovery stops on ambiguous duplicate-title cards instead of opening or playing the wrong one', () => {
 connectApple({ ...ALL, libraryAlbums: true });
 openLibrary('albums', 'apple');
 page(lastId('libraryAlbums'), 'libraryAlbums', [card('album', 'y1', 'Twin album', 'Artist', { ns: 'library' })]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Twin album')));
 failed(lastId('albumTracks'), 'albumTracks', 'notFound', { detail: ref('album', 'y1', 'library') });
 const refresh = lastId('libraryAlbums');
 env.take(); sentLog.length = 0;
 // Both fresh cards have new handles and identical supplied fields, so neither can be chosen safely by label or position.
 page(refresh, 'libraryAlbums', [card('album', 'y2', 'Twin album', 'Artist', { ns: 'library' }), card('album', 'y3', 'Twin album', 'Artist', { ns: 'library' })]);
 assert.deepEqual(browses(), [], 'ambiguous duplicates do not send a detail request');
 const html = view();
 assert.match(html, /<div class="amsg"><p role="status">This Apple Music item could not be matched after the list changed\.<\/p><\/div>/);
 assert.doesNotMatch(html, /browseRetry/, 'ambiguity offers no Retry that could pick the wrong card');
});

test('stale card recovery refuses a unique metadata-only match when handles rotate and a cursorless page cannot prove exhaustion', () => {
 connectApple({ ...ALL, libraryAlbums: true });
 openLibrary('albums', 'apple');
 page(lastId('libraryAlbums'), 'libraryAlbums', [card('album', 'u1', 'First card', 'Artist', { ns: 'library' }), card('album', 'u2', 'Second card', 'Artist', { ns: 'library' })]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Second card')));
 failed(lastId('albumTracks'), 'albumTracks', 'notFound', { detail: ref('album', 'u2', 'library') });
 const refresh = lastId('libraryAlbums');
 env.take(); sentLog.length = 0;
 // A cursorless page may mean upstream exhaustion or host frame trimming, so it cannot attest that the scan is complete.
 page(refresh, 'libraryAlbums', [card('album', 'u4', 'Second card', 'Artist', { ns: 'library' }), card('album', 'u3', 'First card', 'Artist', { ns: 'library' })]);
 assert.deepEqual(browses(), [], 'a unique metadata match with a new handle is not proof of the same item');
 const html = view();
 assert.match(html, /<div class="amsg"><p role="status">This Apple Music item could not be matched after the list changed\.<\/p><\/div>/);
 assert.doesNotMatch(html, /browseRetry/);
});

test('stale card recovery follows the raw host cursor past a duplicate-only page and never opens its metadata-only candidate', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 const pref = ref('playlist', 'target', 'library');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'target', 'Target List', 'Curator', { ns: 'library' })]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Target List')));
 failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: pref });
 const refresh = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 // Fresh page one carries a unique same-title candidate with a new handle and a live raw cursor.
 page(refresh, 'libraryPlaylists', [card('playlist', 'fake', 'Target List', 'Curator', { ns: 'library' })], { next_cursor: 'n2' });
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'n2', refresh: false }], 'the fresh page is followed before trusting any metadata');
 const pageTwo = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 // Page two only repeats the duplicate, so Load more loses its cursor while the raw host cursor stays live.
 page(pageTwo, 'libraryPlaylists', [card('playlist', 'fake', 'Target List', 'Curator', { ns: 'library' })], { more: true, next_cursor: 'n3' });
 const parent = browse.colOf('libraryPlaylists');
 assert.equal(parent.cursor, null, 'a duplicate-only more page clears the display cursor');
 assert.equal(parent.rawCursor, 'n3', 'the raw host cursor is kept separately');
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'n3', refresh: false }], 'recovery keeps following the raw cursor instead of opening the unverified candidate');
 const pageThree = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 page(pageThree, 'libraryPlaylists', [card('playlist', 'target', 'Target List', 'Curator', { ns: 'library' })], { more: true });
 assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: pref, refresh: false }], 'the exact reference on page three is retried');
 assert.equal(router.route.ref.id, 'target');
 page(lastId('playlistTracks'), 'playlistTracks', [songRow(541, { pos: 0, key: 'target-row' })], { detail: pref });
 assert.match(tableOf(view()), /Song 541/);
});

test('stale card recovery refuses a metadata-only candidate when the UI row cap clears the display cursor', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 const pref = ref('playlist', 'cap-target', 'library');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'cap-target', 'Cap List', 'Curator', { ns: 'library' })]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Cap List')));
 failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: pref });
 const refresh = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 const batch = (start, fake) => Array.from({ length: 25 }, (_, i) => {
  const isFake = fake && i === 0;
  return card('playlist', isFake ? 'cap-fake' : 'cap-' + (start + i), isFake ? 'Cap List' : 'Shelf ' + (start + i), 'Curator', { ns: 'library' });
 });
 page(refresh, 'libraryPlaylists', batch(0, true), { next_cursor: 'q2' });
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'q2', refresh: false }]);
 for (let n = 2; n <= browse.RECOVERY_MAX_PAGES; n++) {
  const req = sentLog[sentLog.length - 1];
  assert.deepEqual(req[1], { view: 'libraryPlaylists', cursor: 'q' + n, refresh: false });
  page(req[0], 'libraryPlaylists', batch(n * 100, false), { more: true, next_cursor: 'q' + (n + 1) });
 }
 const parent = browse.colOf('libraryPlaylists');
 assert.equal(parent.items.length, browse.MAX_LIST_ITEMS);
 assert.equal(parent.cursor, null, 'the row cap clears Load more');
 assert.equal(parent.rawCursor, 'q' + (browse.RECOVERY_MAX_PAGES + 1), 'the raw host cursor remains separate');
 assert.equal(browses().some(b => b.view === 'playlistTracks'), false, 'the unique same-title candidate is never opened after a capped scan');
 const html = view();
 assert.match(html, /<div class="amsg"><p role="status">This Apple Music item could not be matched after the list changed\.<\/p><\/div>/);
 assert.doesNotMatch(html, /browseRetry/);
});

test('stale card recovery follows the fresh feed cursor to a later page and finds the exact reference there', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 const pref = ref('playlist', 'pg1', 'library');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'other1', 'Other One', 'Curator', { ns: 'library' })], { next_cursor: 'n2' });
 browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'pg1', 'Page Two List', 'Curator', { ns: 'library' })], { more: true, next_cursor: 'n3' });
 browseAct('appleOpen', el(tok('appleOpen', 'Open Page Two List')));
 const firstDetail = lastId('playlistTracks');
 assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: pref, refresh: false }]);
 failed(firstDetail, 'playlistTracks', 'notFound', { detail: pref });
 const refresh = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 page(refresh, 'libraryPlaylists', [card('playlist', 'other2', 'Other Two', 'Curator', { ns: 'library' })], { next_cursor: 'n9' });
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'n9', refresh: false }], 'the fresh parent cursor is followed automatically');
 const moreId = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 page(moreId, 'libraryPlaylists', [card('playlist', 'pg1', 'Page Two List', 'Curator', { ns: 'library' })], { more: true });
 assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: pref, refresh: false }], 'the exact card is found on fresh page two and the detail is retried once');
 assert.equal(router.route.ref.id, 'pg1');
 page(lastId('playlistTracks'), 'playlistTracks', [songRow(521, { pos: 0, key: 'pg1-row' })], { detail: ref('playlist', 'pg1', 'library') });
 assert.match(tableOf(view()), /Song 521/);
});

test('stale card recovery keeps scanning past a page-one metadata match for the exact reference on page two', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 const pref = ref('playlist', 'dup2', 'library');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'first', 'Other', 'Curator', { ns: 'library' })], { next_cursor: 'n2' });
 browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'dup2', 'Same List', 'Curator', { ns: 'library' })], { more: true });
 browseAct('appleOpen', el(tok('appleOpen', 'Open Same List')));
 failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: pref });
 const refresh = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 page(refresh, 'libraryPlaylists', [card('playlist', 'dup1', 'Same List', 'Curator', { ns: 'library' })], { next_cursor: 'n9' });
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', cursor: 'n9', refresh: false }], 'a unique page-one metadata match is not used while the exact reference may still be on page two');
 const moreId = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 page(moreId, 'libraryPlaylists', [card('playlist', 'dup2', 'Same List', 'Curator', { ns: 'library' })], { more: true });
 assert.deepEqual(browses(), [{ view: 'playlistTracks', detail: pref, refresh: false }], 'the exact page-two reference is opened instead of the page-one fallback');
 assert.equal(router.route.ref.id, 'dup2');
 page(lastId('playlistTracks'), 'playlistTracks', [songRow(531, { pos: 0, key: 'dup2-row' })], { detail: pref });
 assert.match(tableOf(view()), /Song 531/);
});

test('stale card recovery refuses an unverified metadata fallback when the scan stops at the page bound', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 const pref = ref('playlist', 'bound-target', 'library');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'first', 'Other', 'Curator', { ns: 'library' })], { next_cursor: 'n2' });
 browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'bound-target', 'Bound List', 'Curator', { ns: 'library' })], { more: true });
 browseAct('appleOpen', el(tok('appleOpen', 'Open Bound List')));
 failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: pref });
 const refresh = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 page(refresh, 'libraryPlaylists', [card('playlist', 'fallback-one', 'Bound List', 'Curator', { ns: 'library' })], { next_cursor: 'p1' });
 for (let n = 2; n <= browse.RECOVERY_MAX_PAGES; n++) {
  const req = sentLog[sentLog.length - 1];
  assert.deepEqual(req[1], { view: 'libraryPlaylists', cursor: 'p' + (n - 1), refresh: false });
  page(req[0], 'libraryPlaylists', [card('playlist', 'other-' + n, 'Other ' + n, 'Curator', { ns: 'library' })], { more: true, next_cursor: 'p' + n });
 }
 assert.equal(browses().some(b => b.view === 'playlistTracks'), false, 'no unverified metadata fallback is opened at the bound');
 const html = view();
 assert.match(html, /<div class="amsg"><p role="status">This Apple Music item could not be matched after the list changed\.<\/p><\/div>/);
 assert.doesNotMatch(html, /browseRetry/);
});

test('stale card recovery stops honestly when fresh cursor pages are exhausted or hit the page bound', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'other1', 'Other One', 'Curator', { ns: 'library' })], { next_cursor: 'n2' });
 browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'pe1', 'Vanishing List', 'Curator', { ns: 'library' })], { more: true });
 browseAct('appleOpen', el(tok('appleOpen', 'Open Vanishing List')));
 failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: ref('playlist', 'pe1', 'library') });
 const exhaustedRefresh = lastId('libraryPlaylists');
 page(exhaustedRefresh, 'libraryPlaylists', [card('playlist', 'other2', 'Other Two', 'Curator', { ns: 'library' })], { next_cursor: 'n9' });
 const exhaustedMore = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 page(exhaustedMore, 'libraryPlaylists', [card('playlist', 'other3', 'Other Three', 'Curator', { ns: 'library' })], { more: true });
 assert.deepEqual(browses(), [], 'an exhausted fresh feed sends no detail request');
 assert.match(view(), /This Apple Music item is no longer available\./);
 assert.doesNotMatch(view(), /browseRetry/);
 // Bounded follow: a cursor that never ends stops after RECOVERY_MAX_PAGES fresh pages.
 connectApple();
 openLibrary('playlists', 'apple');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'loop-other', 'Loop Other', 'Curator', { ns: 'library' })], { next_cursor: 'n2' });
 browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'loop-target', 'Loop Target', 'Curator', { ns: 'library' })], { more: true });
 browseAct('appleOpen', el(tok('appleOpen', 'Open Loop Target')));
 failed(lastId('playlistTracks'), 'playlistTracks', 'notFound', { detail: ref('playlist', 'loop-target', 'library') });
 const loopRefresh = lastId('libraryPlaylists');
 env.take(); sentLog.length = 0;
 page(loopRefresh, 'libraryPlaylists', [card('playlist', 'loop-0', 'Loop Zero', 'Curator', { ns: 'library' })], { next_cursor: 'p1' });
 for (let n = 2; n <= browse.RECOVERY_MAX_PAGES; n++) {
  const req = sentLog[sentLog.length - 1];
  assert.deepEqual(req[1], { view: 'libraryPlaylists', cursor: 'p' + (n - 1), refresh: false });
  page(req[0], 'libraryPlaylists', [card('playlist', 'loop-' + n, 'Loop ' + n, 'Curator', { ns: 'library' })], { more: true, next_cursor: 'p' + n });
 }
 assert.equal(sentLog[sentLog.length - 1][1].cursor, 'p' + (browse.RECOVERY_MAX_PAGES - 1), 'fresh pages were followed only up to the bound');
 const before = sentLog.length;
 assert.equal(browses().filter(b => b.cursor === 'p' + browse.RECOVERY_MAX_PAGES).length, 0, 'the cursor on the last bounded page is never requested');
 renderView({ keepFocus: true });
 assert.equal(sentLog.length, before);
 assert.match(view(), /This Apple Music item is no longer available\./);
});

test('the 200-row cap follows the worker retained pages, stops Load more and says N of T loaded', () => {
 // The worker keeps only eight pages of 25 rows (200) for one collection; page nine retires the oldest rows and their
 // play/open bindings. The UI cap is derived from the same numbers and this parity check keeps them from drifting.
 const worker = read('crates/banana-desktop/src/apple/worker.rs');
 const ipc = read('crates/banana-ipc/src/lib.rs');
 const retainedPages = +/pub\(crate\) const MAX_BROWSE_PAGES_PER_COLLECTION: usize = (\d+);/.exec(worker)[1];
 const pageRows = +/pub\(crate\) const BROWSE_PAGE_ROWS: usize = (\d+);/.exec(worker)[1];
 const hostRows = +/pub const MAX_APPLE_BROWSE_ROWS: usize = (\d+);/.exec(ipc)[1];
 assert.equal(pageRows, hostRows, 'worker page rows match the host row cap');
 assert.equal(browse.LIST_MAX_PAGES, retainedPages, 'UI list pages match the worker retained pages');
 assert.equal(browse.LIST_PAGE_ROWS, pageRows, 'UI page rows match the worker page rows');
 assert.equal(browse.MAX_LIST_ITEMS, retainedPages * pageRows, 'UI cap equals the rows the worker still holds');
 assert.equal(browse.MAX_LIST_ITEMS, 200);
 connectApple();
 openLibrary('songs', 'apple');
 const id = lastId('librarySongs');
 const total = 1245;
 const rows = pageNo => Array.from({ length: 25 }, (_, i) => songRow(100 + pageNo * 25 + i, { pos: pageNo * 25 + i, key: 'cap' + pageNo + '-' + i }));
 page(id, 'librarySongs', rows(0), { total, next_cursor: 'c2' });
 let html = view();
 assert.match(html, /<div class="meta">1,245 songs<\/div>/);
 assert.match(html, /data-act="appleLoadMore"/);
 assert.equal(browse.colOf('librarySongs').cursor, 'c2');
 for (let pageNo = 1; pageNo < retainedPages; pageNo++) {
  const entry = browse.colOf('librarySongs');
  const moreAi = /data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1];
  env.take(); sentLog.length = 0;
  browseAct('appleLoadMore', el(moreAi));
  assert.deepEqual(browses(), [{ view: 'librarySongs', cursor: 'c' + (pageNo + 1), refresh: false }], 'Load more asks the verified cursor');
  // Even when Apple still returns a next cursor on page eight, the UI cap clears it.
  page(lastId('librarySongs'), 'librarySongs', rows(pageNo), { more: true, next_cursor: 'c' + (pageNo + 2), total });
  assert.equal(entry.items.length, (pageNo + 1) * 25);
  if (pageNo < retainedPages - 1) {
   assert.equal(entry.cursor, 'c' + (pageNo + 2));
   assert.match(view(), /data-act="appleLoadMore"/);
  }
 }
 const capped = browse.colOf('librarySongs');
 assert.equal(capped.items.length, browse.MAX_LIST_ITEMS);
 assert.equal(capped.cursor, null, 'the UI cap cleared the display cursor at the worker retained row count');
 assert.equal(capped.rawCursor, 'c' + (retainedPages + 1), 'the raw host cursor stays separate, never offered as Load more');
 html = view();
 assert.match(html, /<div class="meta">200 of 1,245 songs loaded<\/div>/, 'the header says how many of Apple total are loaded');
 assert.doesNotMatch(html, /data-act="appleLoadMore"/, 'no Load more is offered past the cap');
 assert.ok(html.includes('Song ' + (100 + retainedPages * 25 - 1)), 'the last loaded row is present');
});

test('short pages still stop at the worker page cap before page nine can retire page one', () => {
 // The worker retires a cached page for every page loaded, not every 25 rows. Eight short pages can hold 160 rows,
 // well under MAX_LIST_ITEMS; the cap must still clear the display cursor at page eight so Load more never asks for
 // page nine and silently retires page one's play/open bindings.
 const retainedPages = browse.LIST_MAX_PAGES;
 assert.ok(retainedPages * 20 < browse.MAX_LIST_ITEMS, 'the short-page case stays below the row cap');
 connectApple();
 openLibrary('songs', 'apple');
 const id = lastId('librarySongs');
 const total = 1245;
 const rows = pageNo => Array.from({ length: 20 }, (_, i) => songRow(300 + pageNo * 20 + i, { pos: pageNo * 20 + i, key: 'short' + pageNo + '-' + i }));
 page(id, 'librarySongs', rows(0), { total, next_cursor: 's2' });
 assert.equal(browse.colOf('librarySongs').cursor, 's2');
 assert.match(view(), /data-act="appleLoadMore"/);
 for (let pageNo = 1; pageNo < retainedPages; pageNo++) {
  const entry = browse.colOf('librarySongs');
  const moreAi = /data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1];
  env.take(); sentLog.length = 0;
  browseAct('appleLoadMore', el(moreAi));
  assert.deepEqual(browses(), [{ view: 'librarySongs', cursor: 's' + (pageNo + 1), refresh: false }], 'Load more asks the verified cursor');
  page(lastId('librarySongs'), 'librarySongs', rows(pageNo), { more: true, next_cursor: 's' + (pageNo + 2), total });
  assert.equal(entry.items.length, (pageNo + 1) * 20);
  assert.equal(entry.pages, pageNo + 1);
  if (pageNo < retainedPages - 1) {
   assert.equal(entry.cursor, 's' + (pageNo + 2));
   assert.match(view(), /data-act="appleLoadMore"/, 'Load more stays until the page cap');
  }
 }
 const capped = browse.colOf('librarySongs');
 assert.equal(capped.items.length, retainedPages * 20);
 assert.equal(capped.cursor, null, 'the page cap clears the display cursor even under the row cap');
 assert.equal(capped.rawCursor, 's' + (retainedPages + 1), 'the raw host cursor stays separate, never offered as Load more');
 const html = view();
 assert.match(html, /<div class="meta">160 of 1,245 songs loaded<\/div>/, 'the header says how many of Apple total are loaded');
 assert.doesNotMatch(html, /data-act="appleLoadMore"/, 'no Load more is offered, so page nine cannot load');
});

test('trimmed and short null-cursor pages all keep neutral counts, duration and Play actions', () => {
 const rowsFrom = (from, count = 25) => Array.from({ length: count }, (_, i) => songRow(1000 + from + i, { pos: from + i, key: 'trim-' + (from + i), ms: 200000 }));
 let html;
 // Trimmed: the host can cut rows and drop the cursor to fit one frame, so a 24-row page with no cursor stays neutral.
 connectApple();
 openLibrary('playlists', 'apple');
 const trimPref = ref('playlist', 'ptrim', 'library');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'ptrim', 'Trimmed List', 'Curator', { ns: 'library' })]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Trimmed List')));
 page(lastId('playlistTracks'), 'playlistTracks', rowsFrom(0, 24), { detail: trimPref });
 const trimmed = browse.colOf('playlistTracks', trimPref);
 assert.equal(trimmed.items.length, 24);
 assert.equal(trimmed.cursor, null);
 assert.equal('complete' in trimmed, false);
 html = view();
 assert.match(html, /<div class="chips"><span class="chip">24 songs shown<\/span><span class="chip">Apple Music<\/span><\/div>/);
 assert.doesNotMatch(html, /<span class="chip">\d+ min<\/span>/, 'no duration total on a trimmed page');
 assert.doesNotMatch(html, /class="albfoot"/);
 assert.match(html, />Play<\/button>/, 'the action keeps the plain Play label on a partial list');
 assert.match(html, /Play<\/button>.*Shuffle<\/button>/);
 // Even a two-row page with no cursor stays neutral: the wire cannot distinguish exhaustion from trimming.
 connectApple();
 openLibrary('playlists', 'apple');
 const shortPref = ref('playlist', 'pshort', 'library');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', [card('playlist', 'pshort', 'Short List', 'Curator', { ns: 'library' })]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Short List')));
 page(lastId('playlistTracks'), 'playlistTracks', [songRow(1101, { pos: 0, key: 'short-1', ms: 120000 }), songRow(1102, { pos: 1, key: 'short-2', ms: 180000 })], { detail: shortPref });
 const short = browse.colOf('playlistTracks', shortPref);
 assert.equal(short.cursor, null);
 assert.equal('complete' in short, false);
 html = view();
 assert.match(html, /<div class="chips"><span class="chip">2 songs shown<\/span><span class="chip">Apple Music<\/span><\/div>/);
 assert.doesNotMatch(html, /<span class="chip">\d+ min<\/span>/);
 assert.doesNotMatch(html, /class="albfoot"/);
 assert.match(html, />Play<\/button>/, 'the action keeps the plain Play label on a partial list');
 assert.match(html, /Play<\/button>.*Shuffle<\/button>/);
 // The sidebar rows also stay neutral on a full cursorless first page: Apple sent no counts, so none is made up.
 connectApple();
 openLibrary('playlists', 'apple');
 page(lastId('libraryPlaylists'), 'libraryPlaylists', Array.from({ length: 25 }, (_, i) => card('playlist', 'sc' + i, 'Shelf ' + i, 'Curator', { ns: 'library' })));
 const shelfEntry = browse.colOf('libraryPlaylists');
 assert.equal(shelfEntry.cursor, null);
 assert.equal('complete' in shelfEntry, false);
 renderPlaylists();
 const side = env.el('#pllist').innerHTML;
 assert.equal((side.match(/data-act="appleSidebarOpen"/g) || []).length, 25);
 assert.equal((side.match(/<span aria-hidden="true">Playlist<\/span>/g) || []).length, 25);
 const appleRowsHtml = [...side.matchAll(/<button class="plrow" data-act="appleSidebarOpen"[^]*?<\/button>/g)].map(m => m[0]);
 assert.equal(appleRowsHtml.length, 25);
 assert.ok(appleRowsHtml.every(r => !/\d+ songs?</.test(r)), 'no Apple row carries a made-up count');
 assert.match(view(), /<div class="meta">25 playlists loaded<\/div>/);
});

test('a real playlist count metadata event updates the card and sidebar row, and malformed ones are ignored', () => {
 connectApple();
 openLibrary('playlists', 'apple');
 const id = lastId('libraryPlaylists');
 page(id, 'libraryPlaylists', [card('playlist', 'r1', 'Road Trip', 'Curator', { ns: 'library' })]);
 renderPlaylists();
 assert.match(sideHtml(), /<span class="cnt"><span class="sr">Apple Music, playlist<\/span><span aria-hidden="true">Playlist<\/span>/);
 const base = { provider: 'appleMusic', generation: GEN, collection: { provider: 'appleMusic', key: 'k' + id, revision: 0 }, resource_id: 'r1', track_count: 12 };
 onBridge({ op: 'appleBrowseMeta', payload: { ...base, generation: GEN + 1 } });
 assert.match(sideHtml(), /<span aria-hidden="true">Playlist<\/span>/, 'another generation changes nothing');
 onBridge({ op: 'appleBrowseMeta', payload: { ...base, collection: { provider: 'appleMusic', key: 'wrong', revision: 0 } } });
 onBridge({ op: 'appleBrowseMeta', payload: { ...base, extra: 1 } });
 assert.match(sideHtml(), /<span aria-hidden="true">Playlist<\/span>/, 'a foreign collection or extra field is ignored');
 onBridge({ op: 'appleBrowseMeta', payload: base });
 assert.match(sideHtml(), /<span class="cnt"><span class="sr">Apple Music, 12 songs<\/span><span aria-hidden="true">12 songs<\/span>/, 'the real count replaces the neutral line on the live row');
});

test('Library albums forbidden failure names the refusal with Settings and no Retry', () => {
 connectApple({ ...ALL, libraryAlbums: true });
 openLibrary('albums', 'apple');
 failed(lastId('libraryAlbums'), 'libraryAlbums', 'forbidden');
 const html = view();
 assert.match(html, /<div class="amsg"><p role="status">Apple Music refused this library read with the current sign in\.<\/p><button class="btn ghost" data-act="appleSettings" data-fk="set">Open Settings<\/button><\/div>/);
 assert.doesNotMatch(html, /browseRetry|Couldn&#39;t load Albums/);
});

test('library artist cards draw Apple\'s real avatar when supplied and keep the placeholder fallback', async () => {
 connectApple({ ...ALL, libraryArtists: true });
 openLibrary('artists', 'apple');
 const id = lastId('libraryArtists');
 const art = '/art/' + 'a'.repeat(32) + '.jpg';
 page(id, 'libraryArtists', [
  { kind: 'card', reference: ref('artist', 'r1', 'library'), title: 'Mitski', subtitle: null, trackCount: null, artKey: 'k1' },
  { kind: 'card', reference: ref('artist', 'r2', 'library'), title: 'Fallback', subtitle: null, trackCount: null }
 ]);
 onBridge({ op: 'appleBrowseArt', payload: { provider: 'appleMusic', generation: GEN, collection: { provider: 'appleMusic', key: 'k' + id, revision: 0 }, art_key: 'k1', resource_id: 'r1', art_url: art } });
 await new Promise(r => setTimeout(r, browse.BROWSE_ART_REPAINT_MS + 60));
 const html = view();
 assert.match(html, /<span class="open"><span class="art "><img alt="" src="\/art\/a{32}\.jpg" data-tint-src><\/span><\/span><span class="t ellipsis">Mitski<\/span>/, 'the real avatar is an image inside the artist circle');
 assert.match(html, /<span class="open"><span class="art "><svg viewBox="0 0 100 100".*<\/svg><\/span><\/span><span class="t ellipsis">Fallback<\/span>/, 'an artist without artwork keeps the deterministic placeholder');
});

test('refresh prunes removed rows and LRU eviction drops origins with no retained route', () => {
 connectApple();
 openLibrary('songs', 'apple');
 page(lastId('librarySongs'), 'librarySongs', [songRow(91, { pos: 0, key: 'ref-1' }), songRow(92, { pos: 1, key: 'ref-2' })]);
 const songsEntry = browse.colOf('librarySongs');
 const oldSid = songsEntry.items[0].sid;
 assert.ok(Lib.songs.has(oldSid) && AB.songs.has(oldSid));
 env.take(); sentLog.length = 0;
 assert.equal(browse.request(songsEntry, 'refresh'), true);
 assert.deepEqual(browses(), [{ view: 'librarySongs', refresh: true }]);
 page(lastId('librarySongs'), 'librarySongs', [songRow(93, { pos: 0, key: 'ref-3' })]);
 assert.equal(songsEntry.items.length, 1);
 assert.equal(Lib.songs.has(oldSid), false, 'the removed row leaves the page song set');
 assert.equal(AB.songs.has(oldSid), false);
 assert.equal(songsEntry.songs.size, 1);
 assert.ok(Lib.songs.has(songsEntry.items[0].sid));
 // A route-less Play detail keeps its origin only while its collection entry lives.
 connectApple({ ...ALL, libraryAlbums: true });
 openLibrary('albums', 'apple');
 page(lastId('libraryAlbums'), 'libraryAlbums', [card('album', 'orphan', 'Orphan album', 'Artist', { ns: 'library' }), card('album', 'kept', 'Kept album', 'Artist', { ns: 'library' })]);
 env.take(); sentLog.length = 0;
 browseAct('applePlay', el(tok('applePlay', 'Play Orphan album')));
 const playKey = 'albumTracks:library.album.orphan';
 assert.ok(AB.cols.has(playKey) && AB.origins.has(playKey));
 for (let n = 1; n <= 8; n++) browse.ensureCol('albumTracks', ref('album', 'ev' + n, 'library'));
 assert.equal(AB.cols.has(playKey), false);
 assert.equal(AB.origins.has(playKey), false, 'LRU eviction prunes a route-less origin');
 // A detail called out in the current or retained history keeps its origin for a later Back or refresh.
 connectApple({ ...ALL, libraryAlbums: true });
 openLibrary('albums', 'apple');
 page(lastId('libraryAlbums'), 'libraryAlbums', [card('album', 'rk', 'Kept route album', 'Artist', { ns: 'library' })]);
 browseAct('appleOpen', el(tok('appleOpen', 'Open Kept route album')));
 const keptKey = 'albumTracks:library.album.rk';
 assert.equal(router.route.id, keptKey);
 assert.ok(AB.origins.has(keptKey));
 for (let n = 1; n <= 8; n++) browse.ensureCol('albumTracks', ref('album', 'kk' + n, 'library'));
 assert.equal(AB.cols.has(keptKey), false);
 assert.ok(AB.origins.has(keptKey), 'a retained route keeps its origin across LRU eviction');
 status('notInstalled');
});

// ---------- history, focus, settings and layout guards ----------

test('Library source and section and Liked filters live in history; Back and Forward restore them and their controls are focus keys', () => {
 connectApple();
 openLibrary('songs', 'apple');
 assert.deepEqual(router.route, { name: 'library', source: 'apple', section: 'songs' });
 go(libLogic.libRoute('apple', 'playlists'));
 assert.deepEqual(router.route, { name: 'library', source: 'apple', section: 'playlists' });
 go({ name: 'library', source: 'pc' });
 assert.deepEqual(router.route, { name: 'library', source: 'pc' });
 back();
 assert.deepEqual(router.route, { name: 'library', source: 'apple', section: 'playlists' });
 assert.match(view(), /data-section="playlists" data-fk="lib:sec:playlists" aria-pressed="true"/);
 back();
 assert.deepEqual(router.route, { name: 'library', source: 'apple', section: 'songs' });
 assert.match(view(), /data-source="apple" data-fk="lib:src:apple" aria-pressed="true"/);
 fwd();
 assert.equal(router.route.section, 'playlists');
 openLiked('all');
 go(libLogic.likedRoute('pc'));
 go(libLogic.likedRoute('apple'));
 back();
 assert.deepEqual(router.route, { name: 'liked', filter: 'pc' });
 assert.match(view(), /data-filter="pc" data-fk="liked:f:pc" aria-pressed="true"/);
 fwd();
 assert.deepEqual(router.route, { name: 'liked', filter: 'apple' });
 // Every new control has a stable data-fk and the main.js click wiring maps it to the route helpers.
 const main = read('ui/js/main.js');
 assert.match(main, /case 'libSource': go\(libRoute\(b\.dataset\.source === 'apple' \? 'apple' : 'pc', 'songs'\)\); break;/);
 assert.match(main, /case 'libSection': if \(route\.name === 'library' && route\.source === 'apple'\) go\(libRoute\('apple', b\.dataset\.section\)\); break;/);
 assert.match(main, /case 'likedFilter': go\(likedRoute\(b\.dataset\.filter\)\); break;/);
 // The single Apple Music shortcut is gone: sidebar Apple rows are browse controls handled by browseAct.
 assert.doesNotMatch(main, /appleSidebarPlaylists/);
 assert.doesNotMatch(main, /case 'appleSidebarOpen'|case 'appleSidebarRetry'/, 'they fall through to browseAct');
 assert.match(read('ui/js/appleBrowse.js'), /case 'appleSidebarOpen': \{/);
 assert.match(main, /AB\.onSidebar = renderPlaylists;/);
 // A new account generation voids the old pages: the current route (Liked at Apple Music) asks Favorites for the new generation.
 env.take();
 const oldGen = GEN;
 GEN = oldGen + 9;
 status('unavailable'); status('connected');
 bstate(GEN, { ...ALL, favorites: true });
 assert.equal(AB.gen, GEN);
 assert.deepEqual(browses(), [{ view: 'libraryPlaylists', refresh: false }, { view: 'favorites', refresh: false }], 'the new generation reads its own sidebar playlists and favorites');
 // Leave no pending browse timer behind for the test process to wait on.
 status('notInstalled');
});

test('styles and semantics: source/filter controls, Apple cards, upload rows and detail headers hold at every width', () => {
 const css = read('ui/styles/components.css'), resp = read('ui/styles/responsive.css');
 assert.match(css, /\.srctab\{[^}]*color:var\(--text2\)/);
 assert.match(css, /\.srctab\[aria-pressed="true"\]\{background:var\(--accent-soft\);color:var\(--accent-text\);font-weight:600\}/);
 assert.match(css, /\.pilltab\[aria-pressed="true"\]\{background:var\(--s5\);color:var\(--accent-text\);font-weight:600\}/);
 assert.match(css, /\.tt tbody tr\.off \.n \.rowplay,\.tt tbody tr\.off:hover \.n \.rowplay,\.tt tbody tr\.off:focus-within \.n \.rowplay\{display:none\}/);
 assert.match(css, /\.tt tbody tr\.off:hover \.n \.num,\.tt tbody tr\.off:focus-within \.n \.num\{visibility:visible\}/);
 assert.match(css, /\.aplcard \.plcard\{display:flex;align-items:center;gap:16px;width:100%;height:96px;padding:0 12px;border-radius:12px;background:var\(--s4\);text-align:left/);
 assert.match(css, /\.aplcard \.hoverplay\{top:26px;right:48px;width:44px;height:44px\}/);
 assert.doesNotMatch(css, /plappleart|plshortcut/, 'the shortcut tile styles are gone with the shortcut');
 assert.match(css, /\.plskelrow\{flex:none;display:flex;align-items:center;gap:12px;height:52px;padding:0 8px\}/, 'loading rows hold the real row size');
 assert.match(css, /@media \(hover:none\)\{\.card \.hoverplay,\.cardmore,\.tt \.lk \.iconbtn\{opacity:1;transform:none\}\}/, 'touch keeps card and row controls visible');
 const at760 = resp.slice(resp.indexOf('@container main (max-width:760px){'), resp.indexOf('\n}', resp.indexOf('@container main (max-width:760px){')));
 assert.match(at760, /\n \.tt th\.al,\.tt td\.al\{display:none\}/, 'the Album column leaves at 760px rather than squeezing');
 assert.match(at760, /\n \.colhead\{flex-direction:column;align-items:flex-start\}/, 'Apple detail headers stack at 760px');
 assert.match(at760, /\n \.colacts\{flex-wrap:wrap\}/, 'and their actions wrap');
 const at1000 = resp.slice(resp.indexOf('@container main (max-width:1000px){'), resp.indexOf('\n}', resp.indexOf('@container main (max-width:1000px){')));
 assert.match(at1000, /\.plcards\{grid-template-columns:repeat\(2,minmax\(0,1fr\)\)\}/, 'playlist tiles keep two columns on narrow panes');
 assert.match(at760, /\.aplcard \.hoverplay\{top:30px;right:44px;width:36px;height:36px\}/);
 // Every Apple Library/Liked row is built through esc(): hostile text stays text and no inline handlers or scripts appear.
 const src = read('ui/js/views/appleLibrary.js') + read('ui/js/views/appleBrowse.js') + read('ui/js/views/library.js') + read('ui/js/logic/appleLibrary.js');
 assert.doesNotMatch(src, /\son[a-z]+\s*=|<script|javascript:|style\s*=/i);
 assert.match(read('ui/js/views/appleBrowse.js'), /const t = esc\(it\.track\.title\)/, 'row titles are escaped');
 assert.match(read('ui/js/views/appleLibrary.js'), /esc\(it\.title\)/, 'card and artist labels are escaped');
 // The Apple Library/Liked helper modules are preloaded like every other page module.
 const page = read('ui/index.html');
 for (const mod of ['/js/logic/appleLibrary.js', '/js/views/appleLibrary.js']) assert.ok(page.includes('<link rel="modulepreload" href="' + mod + '">'), mod + ' is preloaded');
 // The local Apple Settings link still lands on Accounts, and Settings at Library still works.
 openSettingsAt('library');
 assert.match(env.el('#settings').innerHTML, /aria-labelledby="tab-library"/);
 closeSettings();
});
