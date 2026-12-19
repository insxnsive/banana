// Apple Music on Home and its list pages: the appleBrowse wire, the Apple section before On this PC, shelf order and
// de-duplication, loading, empty, failed, offline and expired states, See all and Load more, card and row actions through
// the existing queue path, sign-out and account changes, escaping, artwork fallback, focus and layout guards. All host
// data here is synthetic.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { installEnv } from './env.mjs';

const env = installEnv();
globalThis.innerWidth = 1920; globalThis.innerHeight = 1080;
const { onBridge, A, QUEUE_CAP } = await import('../../ui/js/host.js');
const { S, Lib, song, loadLibrary } = await import('../../ui/js/state.js');
const { DEMO } = await import('../../ui/js/demo.js');
loadLibrary(DEMO);
const wire = await import('../../ui/js/logic/appleWire.js');
const words = await import('../../ui/js/logic/appleText.js');
const browse = await import('../../ui/js/appleBrowse.js');
const { AB, browseAct, browseRowPlay } = browse;
const { homeShelves, isHeavyRotation } = await import('../../ui/js/views/appleBrowse.js');
const router = await import('../../ui/js/router.js');
const { setRoute, go, back, backStack, routeValid } = router;
const { renderView } = await import('../../ui/js/views/index.js');
const shared = await import('../../ui/js/views/shared.js');
const { viewHome } = await import('../../ui/js/views/home.js');
const { APPLE_FRUIT, SERVICE_PATHS } = await import('../../ui/js/ui/icons.js');

const W = words.BROWSE_LINES;
const BAD = '"><img src=x onerror=alert(1)>';
const ESCAPED = '&quot;&gt;&lt;img src=x onerror=alert(1)&gt;';
const read = rel => readFileSync(new URL('../../' + rel, import.meta.url), 'utf8');
const view = () => env.el('#view').innerHTML;
env.el('#view').clientWidth = 1340;

let nextId = 900;
const sentLog = [];
window.banana.appleBrowse = payload => { const id = ++nextId; env.calls.push(['appleBrowse', payload]); sentLog.push([id, payload]); return id; };
const browses = () => env.calls.filter(c => c[0] === 'appleBrowse').map(c => c[1]);
const lastId = view => { for (let i = sentLog.length - 1; i >= 0; i--) if (sentLog[i][1].view === view) return sentLog[i][0]; return null; };

const ALL = { recommendations: true, recent: true, librarySongs: true, libraryAlbums: false, libraryArtists: false, favorites: false, libraryPlaylists: true, playlistTracks: true, albumTracks: true, artistAlbums: false };
let GEN = 1;
const status = state => onBridge({ op: 'appleStatus', payload: { state } });
const bstate = (generation = GEN, enabled = ALL) => onBridge({ op: 'appleBrowseState', payload: { provider: 'appleMusic', generation, enabled } });
const ref = (kind, id, namespace = 'catalog') => ({ provider: 'appleMusic', namespace, kind, id });
const track = (n, extra = {}) => ({ identity: { catalog: 'c' + n }, libraryId: null, title: 'Song ' + n, artist: 'Artist ' + n, album: 'Album ' + n, durationMs: 200000, ...extra });
const row = (n, extra = {}) => ({ kind: 'song', occurrenceKey: 'w1-1-' + n, position: n, track: track(n), availability: 'playable', ...extra });
const card = (id, title = 'Album ' + id, extra = {}) => ({ kind: 'card', reference: ref('album', id), title, subtitle: 'Curator ' + id, trackCount: 12, ...extra });
const plCard = (id, title = 'Playlist ' + id) => ({ kind: 'card', reference: ref('playlist', id, 'library'), title, subtitle: 'Made for you' });
const genreCard = (id, title) => ({ kind: 'card', reference: ref('genre', id), title, subtitle: null, trackCount: null });
const shelf = (id, title, items) => ({ kind: 'shelf', reference: ref('shelf', id), title, items });
const page = (id, view, items, extra = {}) => onBridge({ op: 'appleBrowsePage', payload: { id, provider: 'appleMusic', generation: GEN, view, collection: { provider: 'appleMusic', key: 'k' + id, revision: 0 }, items, ...extra } });
const failed = (id, view, code, extra = {}) => onBridge({ op: 'appleBrowseFailed', payload: { id, provider: 'appleMusic', generation: GEN, view, code, ...extra } });
const h3s = html => [...html.matchAll(/<h3 id="ash\d+">([^<]*)<\/h3>/g)].map(m => m[1]);
const escRe = s => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const tok = (act, label) => { const m = new RegExp('data-act="' + act + '" data-ai="(a\\d+)"[^>]*aria-label="' + escRe(label) + '"').exec(view()); assert.ok(m, act + ' ' + label + ' is drawn'); return m[1]; };
const el = (ai, expanded = 'false') => ({ dataset: { ai }, getAttribute: () => expanded, getBoundingClientRect: () => ({ left: 0, right: 0, top: 0, bottom: 0 }), setAttribute() {}, focus() {} });
const act = (name, label) => browseAct(name, el(tok(name, label)));
const loadMore = () => browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
/* Runs f with the view answering [data-fk="k"] and [data-fk^="k"] from the markup it has actually drawn at that moment, in
   document order (any other selector finds nothing), and with the page heading recordable. Returns what took focus, as
   [tag, data-fk] or ['h1']. The page body is the active element throughout, as after a redraw drops the focused button. */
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

/* A fresh connected Home: a new generation, both feeds asked once. */
function connect() {
  setRoute({ name: 'home' });
  status('unavailable');
  status('connected');
  GEN++;
  env.take(); sentLog.length = 0;
  bstate();
  renderView({ keepFocus: true });
  return { rec: lastId('recommendations'), recent: lastId('recent') };
}
const REC = () => [
  shelf('g0', 'Nothing usable', []),
  shelf('g1', 'Made for you', [card('a1'), plCard('p1'), row(1), card('a2'), card('a3'), card('a4'), card('a5')]),
  shelf('g2', 'Heavy Rotation', [card('a1'), card('h1')]),
  shelf('g3', 'Chill', [card('a2'), card('x1')]),
  shelf('g4', '', [card('n1')]),
  shelf('g5', 'Rock', [card('a3'), card('r1')]),
  shelf('g6', 'Third extra', [card('t1')])
];

// ---------- the wire ----------

test('the browse payload is exact and refuses shapes the host would refuse', () => {
  assert.deepEqual(wire.browsePayload('recommendations'), { view: 'recommendations', refresh: false });
  assert.deepEqual(wire.browsePayload('albumTracks', ref('album', 'd4'), null, true), { view: 'albumTracks', detail: ref('album', 'd4'), refresh: true });
  assert.deepEqual(wire.browsePayload('recent', null, 'k3'), { view: 'recent', cursor: 'k3', refresh: false });
  assert.deepEqual(wire.browsePayload('genres'), { view: 'genres', refresh: false });
  assert.deepEqual(wire.browsePayload('charts'), { view: 'charts', refresh: false });
  assert.deepEqual(wire.browsePayload('charts', ref('genre', 'g1'), null, true), { view: 'charts', detail: ref('genre', 'g1'), refresh: true });
  assert.equal(wire.browsePayload('charts', ref('album', 'a1')), null, 'a chart detail must be a catalog genre reference');
  assert.equal(wire.browsePayload('genres', ref('genre', 'g1')), null, 'genres are a plain page');
  assert.equal(wire.cleanRef(ref('genre', 'g1')).kind, 'genre');
  assert.deepEqual(Object.keys(wire.browsePayload('playlistTracks', { ...ref('playlist', 'd7', 'library'), url: 'x' }, 'k1')), ['view', 'detail', 'cursor', 'refresh']);
  assert.deepEqual(wire.browsePayload('playlistTracks', { ...ref('playlist', 'd7', 'library'), url: 'x' }).detail, ref('playlist', 'd7', 'library'), 'extra fields never travel back');
  for (const bad of [
    ['nowPlaying'], ['playlistTracks'], ['recent', ref('album', 'd1')], ['recent', null, 'k1', true], ['recent', null, 'https://x/y'],
    ['albumTracks', ref('album', 'd 1')], ['albumTracks', ref('song', 'd1')], ['albumTracks', { ...ref('album', 'd1'), namespace: 'local' }],
    ['recent', null, 'x'.repeat(65)], ['albumTracks', { ...ref('album', 'd1'), provider: 'fixture' }]
  ]) assert.equal(wire.browsePayload(...bad), null, JSON.stringify(bad));
});

test('browse messages are kept only in their exact shape, bounded, with hostile text left as text', () => {
  assert.equal(wire.cleanBrowseState({ provider: 'appleMusic', generation: -1, enabled: ALL }), null);
  assert.equal(wire.cleanBrowseState({ provider: 'fixture', generation: 1, enabled: ALL }), null);
  assert.deepEqual(wire.cleanBrowseState({ provider: 'appleMusic', generation: 2, enabled: { recent: true, recommendations: 'yes', extra: true } }).enabled, { recommendations: false, recent: true, librarySongs: false, libraryAlbums: false, libraryArtists: false, favorites: false, libraryPlaylists: false, playlistTracks: false, albumTracks: false, artistAlbums: false, search: false, genres: false, charts: false });
  const base = { id: 3, provider: 'appleMusic', generation: 2, view: 'recent', collection: { provider: 'appleMusic', key: 'c1', revision: 0 } };
  const p = wire.cleanBrowsePage({ ...base, items: [
    row(1), row(2, { availability: 'bogus' }), { ...row(3), track: { ...track(3), identity: { local: 'l.' + '0'.repeat(32) } } },
    { ...row(4), track: track(4, { identity: { libraryUpload: 'i.4' } }) }, { ...row(5), occurrenceKey: 'a b' },
    card('d1', BAD), card('d2', '   '), { ...card('d3'), reference: { ...ref('album', 'd3'), id: 'https://evil.test/' } },
    shelf('s1', BAD, [row(6), shelf('s2', 'nested', []), card('d4')]), { kind: 'video' }, null
  ], next_cursor: 'k 9' });
  assert.deepEqual(p.items.map(i => i.kind), ['song', 'song', 'card', 'shelf']);
  assert.equal(p.items[1].availability, 'uploadOnly', 'an upload is never playable, whatever the row says');
  assert.equal(p.items[2].title, BAD, 'text stays as text; it is escaped when drawn');
  assert.deepEqual(p.items[3].items.map(i => i.kind), ['song', 'card'], 'a shelf never nests a shelf');
  assert.equal(p.cursor, null, 'a malformed cursor is no verified next page');
  const many = wire.cleanBrowsePage({ ...base, items: Array.from({ length: 40 }, (_, n) => row(n)), next_cursor: 'k9' });
  assert.equal(many.items.length, wire.MAX_BROWSE_ROWS);
  assert.equal(many.cursor, 'k9');
  const longShelf = wire.cleanBrowseItems([shelf('s', 'Long', Array.from({ length: 20 }, (_, n) => card('z' + n)))]);
  assert.equal(longShelf[0].items.length, wire.MAX_SHELF_ITEMS);
  assert.equal(wire.cleanBrowsePage({ ...base, provider: 'fixture', items: [] }), null);
  assert.equal(wire.cleanBrowsePage({ ...base, detail: ref('album', 'bad id'), items: [] }), null);
  assert.equal(wire.cleanBrowsePage({ ...base, collection: { provider: 'appleMusic', key: '', revision: 0 }, items: [] }), null);
  assert.equal(wire.cleanBrowseFailed({ ...base, code: 'somethingNew' }).code, 'unavailable');
  assert.equal(wire.cleanBrowseFailed({ ...base, code: 'offline' }).code, 'offline');
  assert.equal(wire.cleanBrowseFailed({ ...base, id: -1, code: 'offline' }), null);
});

// ---------- before a confirmed connection ----------

test('without Apple Music, Home is the local page and nothing is asked', () => {
  setRoute({ name: 'home' });
  env.take();
  renderView({ keepFocus: true });
  assert.doesNotMatch(view(), /Apple Music|data-act="apple|class="src"/);
  assert.match(view(), /<h2>Jump back in<\/h2>/, 'local headings unchanged');
  assert.deepEqual(browses(), []);
});

test('signed out, Home shows local music first, then the way to connect in Settings', () => {
  setRoute({ name: 'home' });
  status('signedOut');
  renderView({ keepFocus: true });
  const html = view();
  // Local music comes first: the featured playlist, then the connect line on the first screen, then the local shelves.
  assert.ok(html.indexOf('<div class="hero">') >= 0 && html.indexOf('<div class="hero">') < html.indexOf(W.connect), 'local music comes first');
  assert.ok(html.indexOf(W.connect) < html.indexOf('Jump back in'), 'the line is not left below every shelf');
  assert.equal((html.match(/Connect Apple Music to see/g) || []).length, 1);
  assert.match(html, /<\/div><\/section><section class="sec applesrc" aria-labelledby="src-apple"><div class="srchead"><h2 id="src-apple" class="applelock" aria-label="Apple Music"><svg class="applemark" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">[^]*?<\/svg><span class="amword" aria-hidden="true">music<\/span><\/h2><\/div>/, 'right after the featured playlist section');
  assert.match(html, /<p>Connect Apple Music to see your recommendations and library\.<\/p><button class="btn ghost" data-act="appleSettings"[^>]*>Open Settings<\/button>/);
  assert.deepEqual(browses(), [], 'no Apple data is asked for before the account is confirmed');
  // Connected but no browse state yet: no section, no request, no private data.
  status('connected');
  renderView({ keepFocus: true });
  assert.doesNotMatch(view(), /class="src"|Connect Apple Music/);
  assert.deepEqual(browses(), []);
});

// ---------- loading and shelves ----------

test('a confirmed account puts Apple Music first, asks each feed once and shows static placeholders', () => {
  connect();
  const sent = browses();
  // The sidebar lists the account's library playlists, so that read goes out with the confirmed account, once.
  assert.deepEqual(sent, [{ view: 'libraryPlaylists', refresh: false }, { view: 'recommendations', refresh: false }, { view: 'recent', refresh: false }]);
  renderView({ keepFocus: true });
  assert.equal(browses().length, 3, 'a redraw never asks again');
  const html = view();
  assert.match(html, /^<h1 class="sr">Home<\/h1><section class="src applesrc" aria-labelledby="src-apple" aria-busy="true"><div class="srchead"><h2 id="src-apple" class="applelock" aria-label="Apple Music"><svg class="applemark" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">[^]*?<\/svg><span class="amword" aria-hidden="true">music<\/span><\/h2><\/div>/);
  assert.ok(html.indexOf('src-apple') < html.indexOf('src-local'), 'Apple Music before On this PC');
  assert.equal((html.match(/class="card skel"/g) || []).length, 12, 'two shelves of six placeholders');
  assert.match(html, /<div class="shelf" data-cols="6" aria-hidden="true">/);
  assert.equal(env.el('#announce').textContent, W.loading, 'loading is said once');
  env.el('#announce').textContent = 'other';
  renderView({ keepFocus: true });
  assert.equal(env.el('#announce').textContent, 'other', 'and not again on a redraw');
  // Local sections stay, under On this PC, one level down.
  assert.match(html, /<h2 id="src-local">On this PC<\/h2>/);
  for (const h of ['Jump back in', 'Recently added', 'Artists you play most', 'Your playlists']) assert.match(html, new RegExp('<h3>' + h + '</h3>'), h);
  assert.match(html, /<div class="hero"><div class="copy"><div class="eyebrow">Your playlist<\/div><h3>/);
  assert.equal((html.match(/<h1\b/g) || []).length, 1, 'one page heading');
});

test('Home uses one monochrome Apple Music lockup and subordinate shelf headings with space instead of a second divider', () => {
  const css = read('ui/styles/components.css'), tokens = read('ui/styles/tokens.css');
  assert.match(tokens, /--apple-ink:#F6F2EA/);
  assert.match(tokens, /:root\.light\{[\s\S]*?--apple-ink:#171513/);
  assert.match(css, /\.applesrc \.srchead\{padding-top:20px;margin-bottom:24px\}/);
  assert.match(css, /\.srchead h2\.applelock\{display:flex;align-items:center;gap:6px;font-size:26px;line-height:1;font-weight:600;color:var\(--apple-ink\)/);
  assert.match(css, /\.applelock \.applemark\{display:block;flex:none;width:24px;height:24px\}/);
  assert.match(css, /\.applelock \.amword\{font-family:var\(--ui\);font-size:26px;line-height:1;font-weight:600\}/);
  assert.match(css, /\.applesrc \.sechead h3\{font-size:18px;font-weight:600;color:var\(--text2\)\}/);
  assert.doesNotMatch(css.slice(css.indexOf('.srchead h2.applelock'), css.indexOf('.hero h3')), /gradient|background/);
  assert.match(css, /\.applesrc \.srchead\+\.amsg\{margin-top:0\}/);
  // Connected Home: one accessible name for the lockup, its mark and word are decorative, and every shelf H3 gets the smaller treatment.
  const { rec, recent } = connect();
  page(rec, 'recommendations', REC());
  page(recent, 'recent', [row(1)]);
  const html = view();
  const head = /<div class="srchead">(.*?)<\/div>/.exec(html);
  assert.ok(head);
  assert.equal((head[1].match(/<h2\b/g) || []).length, 1, 'one section heading');
  assert.match(head[1], /<h2 id="src-apple" class="applelock" aria-label="Apple Music"><svg class="applemark"[^>]*aria-hidden="true">/);
  assert.ok(head[1].includes(APPLE_FRUIT), 'the lockup uses the bare Apple fruit logo');
  assert.equal(head[1].includes(SERVICE_PATHS.apple), false, 'not the rounded Apple Music note tile');
  assert.match(head[1], /<span class="amword" aria-hidden="true">music<\/span><\/h2>/);
  assert.doesNotMatch(head[1], />Apple Music</, 'the plain provider heading is replaced by the lockup');
  assert.match(html, /<section class="sec" aria-labelledby="ash\d+"><div class="sechead"><h3 id="ash\d+">Top picks for you<\/h3>/);
  assert.match(html, /<div class="srchead"><h2 id="src-local">On this PC<\/h2><\/div>/, 'local sections keep their own heading');
});

test('each feed shows as soon as it arrives; shelves follow the plan order and Apple titles', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', [row(1), card('a9', 'Recent album'), row(2)]);
  let html = view();
  assert.deepEqual(h3s(html), ['Recently played']);
  assert.match(html, /<h3 id="ashkrecommendations">Top picks for you<\/h3>/, 'the other feed still holds its place');
  page(rec, 'recommendations', REC());
  html = view();
  // Top picks is the first group with supported items; the empty first group is skipped. Heavy Rotation comes from Apple;
  // two more named groups follow, the untitled one is skipped and the third extra is not shown.
  assert.deepEqual(h3s(html), ['Top picks for you', 'Recently played', 'Heavy Rotation', 'Chill', 'Rock']);
  assert.doesNotMatch(html, /Third extra|Nothing usable|class="card skel"/);
  assert.doesNotMatch(html, /aria-busy/);
  const shelves = homeShelves();
  assert.deepEqual(shelves[2].items.map(i => i.ref.id), ['a1', 'h1'], 'Heavy rotation keeps Apple\'s items');
  assert.deepEqual(shelves[3].items.map(i => i.ref.id), ['x1'], 'an item already shown above is left out');
  assert.deepEqual(shelves[4].items.map(i => i.ref.id), ['r1']);
  // Top picks keeps Apple's order and its first six items.
  assert.deepEqual(shelves[0].items.slice(0, 6).map(i => i.kind === 'song' ? i.track.title : i.ref.id), ['a1', 'p1', 'Song 1', 'a2', 'a3', 'a4']);
  assert.match(html, /<button class="linkbtn" data-act="appleSeeAll" data-ai="a\d+" data-fk="see:catalog.shelf.g1" aria-label="See all Top picks for you">See all<\/button>/);
  assert.doesNotMatch(html, /aria-label="See all Heavy Rotation"/, 'no See all without more items or a next page');
});

test('localized history is never a second shelf or Top picks, even if recommendations arrive first', () => {
  const { rec, recent } = connect();
  const album = id => card(id, 'My Beautiful Dark Twisted Fantasy', { subtitle: 'Kanye West' });
  page(rec, 'recommendations', [
    shelf('history', 'Reproduções recentes', [album('d1'), album('d2'), plCard('p1', 'Rock'), card('onlyHere')]),
    shelf('top', 'Made for you', [card('a'), card('a')]),
    shelf('history2', ' Recently   Played ', [card('older')]),
    shelf('hr', 'Heavy Rotation', [card('h'), card('h')]),
    shelf('mix', 'Chill', [album('d3'), plCard('p2', 'rock'), card('b'), card('b')]),
    shelf('other', 'Jazz', [card('j')])
  ]);
  assert.doesNotMatch(view(), /Reproduções recentes|onlyHere|older/);
  page(recent, 'recent', [album('d4'), album('d5'), plCard('p3', 'Rock')]);
  assert.deepEqual(h3s(view()), ['Top picks for you', 'Recently played', 'Heavy Rotation', 'Chill', 'Jazz']);
  assert.deepEqual(homeShelves().map(s => s.items.map(i => i.ref.id)), [['a'], ['d4', 'p3'], ['h'], ['b'], ['j']]);
  assert.equal(browse.colOf('recent').items.length, 3, 'the full history keeps both editions');
  act('appleSeeAll', 'See all recently played');
  assert.equal((view().match(/aria-label="Open My Beautiful Dark Twisted Fantasy"/g) || []).length, 2);
  back();
  env.take();
  act('appleOpen', 'Open My Beautiful Dark Twisted Fantasy');
  assert.deepEqual(browses().find(x => x.view === 'albumTracks').detail, ref('album', 'd4'));
  back();
});

test('history fallback uses the English label and keeps the original recommendation owner for See all', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', []);
  page(rec, 'recommendations', [shelf('g9', 'Reproduções recentes', Array.from({length: 7}, (_, i) => card('a' + i)))]);
  assert.deepEqual(h3s(view()), ['Recently played']);
  assert.equal(homeShelves()[0].see.owner.shelfTitle, 'Reproduções recentes');
  env.take();
  act('appleSeeAll', 'See all Recently played');
  assert.deepEqual(browses(), [{view: 'recommendations', detail: ref('shelf', 'g9'), refresh: false}]);
  back();
});

test('playlist catalog IDs survive changed handles without merging same-named mixes', () => {
  const { rec, recent } = connect();
  const mix = (id, catalogId) => ({...plCard(id, 'Twin mix'), reference: ref('playlist', id), catalogId});
  page(recent, 'recent', [mix('d1', 'pl.a'), mix('d2', 'pl.b'), mix('d3', 'pl.a')]);
  page(rec, 'recommendations', [shelf('g1', 'Top', [card('x')]), shelf('g2', 'Mixes', [mix('d4', 'pl.b'), mix('d5', 'pl.c')])]);
  assert.deepEqual(homeShelves().slice(1).map(s => s.items.map(i => i.ref.id)), [['d1', 'd2'], ['d5']]);
});

test('Home matches complete labels, retaining distinct artists, kinds and editorial titles', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', [card('a', 'Rock', {subtitle: 'Made for you'}), card('b', 'Rock', {subtitle: 'Another artist'}), plCard('p', 'Rock')]);
  page(rec, 'recommendations', [shelf('g1', 'Top', [card('x')]), shelf('g2', 'Recently played by friends', [card('y')])]);
  assert.deepEqual(homeShelves()[1].items.map(i => i.ref.id), ['a', 'b', 'p']);
  assert.deepEqual(h3s(view()), ['Top picks for you', 'Recently played', 'Recently played by friends']);
});

test('a Heavy Rotation group that is Top picks shows once; genres only come from Apple group names', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', []);
  page(rec, 'recommendations', [shelf('g1', 'Heavy Rotation', [card('a1')]), shelf('g2', 'Jazz', [card('j1')]), shelf('g3', 'Heavy rotation', [card('h2')])]);
  const titles = h3s(view());
  assert.deepEqual(titles, ['Top picks for you', 'Heavy rotation', 'Jazz']);
  assert.equal(isHeavyRotation({ title: ' heavy ROTATION ' }), true);
  // No Apple shelf title is made up: every Apple shelf heading is one Apple sent, or one of the fixed feed names.
  for (const t of titles) assert.ok([W.topPicks, W.recent, 'Heavy rotation', 'Jazz'].includes(t), t);
  assert.doesNotMatch(view().split('aria-labelledby="src-local"')[0], /Genre|Pop|Rock/, 'Apple shelves do not invent genre rows from playlist names');
});

test('empty shelves are left out, and an account with nothing at all says so once', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', []);
  page(rec, 'recommendations', [shelf('g1', 'Empty', [])]);
  const html = view();
  assert.deepEqual(h3s(html), []);
  assert.equal((html.match(/No Apple Music recommendations yet\./g) || []).length, 1);
  assert.match(html, /<h2 id="src-local">On this PC<\/h2>/, 'local music stays');
});

test('a failed feed keeps the other shelves and offers Retry for that feed only', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', [row(1), row(2)]);
  failed(rec, 'recommendations', 'busy');
  let html = view();
  assert.deepEqual(h3s(html), ['Recently played']);
  assert.match(html, /<section class="sec" aria-labelledby="ashfrecommendations"><div class="sechead"><h3 id="ashfrecommendations">Top picks for you<\/h3><\/div><div class="amsg"><p role="status">Couldn&#39;t load this shelf\. Apple Music is busy\. Try again in a moment\.<\/p><button class="btn ghost" data-act="browseRetry" data-ai="a\d+" data-fk="retry:recommendations">Retry<\/button><\/div><\/section>/, 'a busy helper says so after the scoped line');
  assert.ok(html.indexOf('ashfrecommendations') < html.indexOf('>Recently played<'), 'the failed feed keeps its place');
  env.take();
  const ai = /data-act="browseRetry" data-ai="(a\d+)"/.exec(html)[1];
  browseAct('browseRetry', el(ai));
  assert.deepEqual(browses(), [{ view: 'recommendations', refresh: false }], 'only the failed feed is asked again');
  html = view();
  assert.match(html, /<h3 id="ashkrecommendations">Top picks for you<\/h3>/);
  assert.deepEqual(h3s(html), ['Recently played'], 'the loaded shelf stays while the retry runs');
  // A timeout is a failure too.
  const timers = [];
  const real = globalThis.setTimeout;
  globalThis.setTimeout = (f, ms) => { timers.push([f, ms]); return timers.length; };
  try { connect(); } finally { globalThis.setTimeout = real; }
  // The sidebar's library playlists read first, then the two feeds.
  assert.deepEqual(timers.map(t => t[1]), [browse.BROWSE_TIMEOUT_MS, browse.BROWSE_TIMEOUT_MS, browse.BROWSE_TIMEOUT_MS]);
  timers[1][0]();
  assert.match(view(), /Couldn&#39;t load this shelf\./);
});

test('offline says so once with Retry for both feeds; an expired sign in goes to Settings', () => {
  let { rec, recent } = connect();
  failed(rec, 'recommendations', 'offline');
  failed(recent, 'recent', 'offline');
  let html = view();
  assert.equal((html.match(/You&#39;re offline\. Apple Music playback needs a connection\./g) || []).length, 1);
  assert.match(html, /data-fk="retry:recommendations\+recent">Retry/);
  env.take();
  browseAct('browseRetry', el(/data-act="browseRetry" data-ai="(a\d+)"/.exec(html)[1]));
  assert.deepEqual(browses().map(b => b.view), ['recommendations', 'recent']);
  ({ rec, recent } = connect());
  failed(rec, 'recommendations', 'expired');
  failed(recent, 'recent', 'expired');
  html = view();
  assert.match(html, /<p role="status">Reconnect Apple Music in Settings\.<\/p><button class="btn ghost" data-act="appleSettings" data-fk="set">Open Settings<\/button>/);
  assert.doesNotMatch(html, /browseRetry/);
});

// ---------- See all, list pages and Load more ----------

test('See all opens the full shelf in the same order, and Back returns to Home', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', Array.from({ length: 3 }, (_, n) => row(n)), { next_cursor: 'k2' });
  page(rec, 'recommendations', REC());
  assert.match(view(), /aria-label="See all recently played">See all/);
  env.take();
  act('appleSeeAll', 'See all Top picks for you');
  assert.equal(router.route.name, 'appleList');
  assert.deepEqual(browses(), [{ view: 'recommendations', detail: ref('shelf', 'g1'), refresh: false }], 'the shelf is read by its typed reference');
  assert.match(view(), /<div class="eyebrow">Apple Music<\/div><h1>Top picks for you<\/h1>/);
  page(lastId('recommendations'), 'recommendations', [card('a1'), plCard('p1'), row(1), card('a2'), card('a3'), card('a4'), card('a5'), card('a6')], { detail: ref('shelf', 'g1') });
  const html = view();
  assert.match(html, /<div class="shelf agrid" data-cols="6">/);
  assert.deepEqual([...html.matchAll(/aria-label="(?:Open|Play) ([^"]+)"/g)].map(m => m[1]).filter((x, i, a) => a.indexOf(x) === i), ['Album a1', 'Playlist p1', 'Song 1', 'Album a2', 'Album a3', 'Album a4', 'Album a5', 'Album a6']);
  back();
  assert.equal(router.route.name, 'home');
  // Recently played reuses the Home feed: no new request, and its cursor gives Load more.
  env.take();
  act('appleSeeAll', 'See all recently played');
  assert.deepEqual(browses(), []);
  assert.match(view(), /<div class="meta">3 songs shown<\/div>/);
  assert.match(view(), /data-act="appleLoadMore"[^>]*data-fk="lm">Load more<\/button>/);
});

test('Load more asks once, adds only new rows, says how many and moves focus to the first one', () => {
  const { recent } = connect();
  page(recent, 'recent', [row(1), row(2)], { next_cursor: 'k2' });
  act('appleSeeAll', 'See all recently played');
  env.take();
  const ai = /data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1];
  browseAct('appleLoadMore', el(ai));
  assert.deepEqual(browses(), [{ view: 'recent', cursor: 'k2', refresh: false }]);
  assert.match(view(), /aria-disabled="true" aria-busy="true">Loading more…<\/button>/, 'the button stays focusable while it waits');
  browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
  assert.equal(browses().length, 1, 'no double request');
  // Focus moves to the first new row once it is drawn.
  const focused = withDrawnFocus(() => page(lastId('recent'), 'recent', [row(2), row(3), row(2)], { collection: { provider: 'appleMusic', key: 'k' + recent, revision: 0 } }));
  assert.deepEqual(focused, [['tr', 'i2']]);
  assert.equal(env.el('#announce').textContent, '1 item added');
  const html = view();
  assert.equal((html.match(/data-act="applePlayRow"/g) || []).length, 3, 'a repeated recording is not added twice');
  assert.doesNotMatch(html, /appleLoadMore/, 'no further page was verified');
});

test('Load more on a card grid focuses the first new card through its drawn control, to the end of the cursor', () => {
  const { recent } = connect();
  const col = { collection: { provider: 'appleMusic', key: 'k' + recent, revision: 0 } };
  page(recent, 'recent', [card('ga1', 'Grid one'), row(31)], { next_cursor: 'k2' });
  act('appleSeeAll', 'See all recently played');
  assert.match(view(), /<div class="shelf agrid" data-cols="6">/, 'a list with cards is a grid');
  assert.doesNotMatch(view(), /data-fk="i\d+"[ >]/, 'no grid card control has the bare item key');
  // A playlist card first: focus goes to its open button, the first control drawn for that item.
  loadMore();
  let focused = withDrawnFocus(() => page(lastId('recent'), 'recent', [plCard('gp2', 'Grid two'), row(32)], { ...col, next_cursor: 'k3' }));
  assert.deepEqual(focused, [['button', 'i2:o']]);
  assert.equal(env.el('#announce').textContent, '2 items added');
  // The last page ends the cursor and Load more goes away; its first new item is a song that can't play, which has no
  // working control, so the card itself takes focus. Focus never falls to the page.
  loadMore();
  focused = withDrawnFocus(() => page(lastId('recent'), 'recent', [row(33, { availability: 'unavailable' }), card('ga4', 'Grid four')], col));
  assert.deepEqual(focused, [['div', 'i4']]);
  const html = view();
  assert.doesNotMatch(html, /appleLoadMore/, 'the cursor ended');
  assert.match(html, /<div class="card acard off" tabindex="-1" role="group" aria-label="Song 33" data-fk="i4">/);
  assert.match(html, /<button class="open" data-act="appleOpen" data-ai="a\d+" data-fk="i5:o" aria-label="Open Grid four">/);
});

test('a Load more page that adds nothing moves focus to the last item, not the page body', () => {
  const { recent } = connect();
  const col = { collection: { provider: 'appleMusic', key: 'k' + recent, revision: 0 } };
  page(recent, 'recent', [card('gb1', 'Only one'), row(41)], { next_cursor: 'k2' });
  act('appleSeeAll', 'See all recently played');
  loadMore();
  const focused = withDrawnFocus(() => page(lastId('recent'), 'recent', [card('gb1', 'Only one')], { ...col, next_cursor: 'k3' }));
  assert.equal(env.el('#announce').textContent, 'No more items');
  assert.doesNotMatch(view(), /appleLoadMore/);
  assert.deepEqual(focused, [['button', 'i1:o']], 'the last card, where the button was');
});

test('a failed Load more keeps the rows and leaves focus on Retry', () => {
  const { recent } = connect();
  page(recent, 'recent', [row(1)], { next_cursor: 'k2' });
  act('appleSeeAll', 'See all recently played');
  browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
  failed(lastId('recent'), 'recent', 'busy');
  const html = view();
  assert.match(html, /aria-label="Play Song 1"/);
  assert.match(html, /<div class="amore"><p role="status">Couldn&#39;t load Recently played\.<\/p><button class="btn ghost" data-act="browseRetry" data-ai="a\d+" data-fk="lm">Retry<\/button><\/div>/, 'Retry takes the Load more focus key');
  env.take();
  browseAct('browseRetry', el(/data-act="browseRetry" data-ai="(a\d+)"/.exec(html)[1]));
  assert.deepEqual(browses(), [{ view: 'recent', cursor: 'k2', refresh: false }]);
});

test('a redraw puts focus back on the same control', () => {
  const { recent } = connect();
  page(recent, 'recent', [row(1)], { next_cursor: 'k2' });
  act('appleSeeAll', 'See all recently played');
  const v = env.el('#view'), active = { dataset: { fk: 'lm' } }, focused = [];
  document.activeElement = active;
  v.contains = a => a === active;
  v.querySelector = sel => ({ focus: () => focused.push(sel) });
  try { renderView({ keepFocus: true }); } finally { document.activeElement = null; delete v.contains; delete v.querySelector; }
  assert.deepEqual(focused, ['[data-fk="lm"]']);
});

test('a redraw tries the data-fk key first and falls back to the artist page focus key', () => {
  const { recent } = connect();
  page(recent, 'recent', [row(1)], { next_cursor: 'k2' });
  act('appleSeeAll', 'See all recently played');
  const v = env.el('#view');
  const control = attrs => ({ dataset: { ...(attrs['data-fk'] ? { fk: attrs['data-fk'] } : {}) }, tagName: 'BUTTON', getAttribute: a => a in attrs ? attrs[a] : null });
  const run = (active, found) => {
    const asked = [], focused = [];
    document.activeElement = active;
    v.contains = a => a === active;
    v.querySelector = sel => { asked.push(sel); return found(sel) ? { focus: () => focused.push(sel) } : null; };
    try { renderView({ keepFocus: true }); } finally { document.activeElement = null; delete v.contains; delete v.querySelector; }
    return { asked, focused };
  };
  // Both keys would match: the data-fk key wins and focus moves once.
  let r = run(control({ 'data-fk': 'lm', 'data-act': 'appleLoadMore' }), () => true);
  assert.deepEqual(r.focused, ['[data-fk="lm"]']);
  // A control with no data-fk key comes back through focus.js.
  r = run(control({ 'data-act': 'someAction', 'aria-label': 'Some control' }), sel => sel.startsWith('button['));
  assert.deepEqual(r.focused, ['button[data-act="someAction"][aria-label="Some control"]']);
  // A data-fk key that is gone also falls back.
  r = run(control({ 'data-fk': 'gone', 'data-act': 'other' }), sel => sel.startsWith('button['));
  assert.deepEqual(r.focused, ['button[data-act="other"]']);
});

// ---------- card and row actions ----------

test('cards: albums open their page, Play reads the tracks then queues only playable songs, songs play directly', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', [row(1), row(7, { availability: 'uploadOnly', track: track(7, { identity: { libraryUpload: 'i.7' } }) })]);
  page(rec, 'recommendations', [shelf('g1', 'Mix', [card('a1', 'First album')])]);
  let html = view();
  // A song card has one Play control and a More menu.
  assert.match(html, /<button class="open" data-act="applePlay" data-ai="a\d+" data-fk="rp:sc:c1:o" aria-label="Play Song 1"><span class="art[^"]*">[^]*?<\/span><span class="hoverplay" aria-hidden="true">/);
  assert.match(html, /aria-label="More options for Song 1"/);
  // An upload keeps its card, with Play turned off and the reason beside it.
  assert.match(html, /<div class="card acard off" tabindex="-1" role="group" aria-label="Song 7" data-fk="rp:[^"]+"><span class="open">[^]*?<button class="hoverplay" disabled aria-label="Play Song 7" aria-describedby="(acn\d+)">[^]*?<span class="s note" id="\1">Can&#39;t play in Banana<\/span>/);
  assert.doesNotMatch(html, /data-act="applePlay"[^>]*aria-label="Play Song 7"/, 'no fake Play for an upload');
  // Album card: open, a separate Play and More.
  assert.match(html, /data-act="appleOpen"[^>]*aria-label="Open First album"/);
  assert.match(html, /data-act="applePlay"[^>]*aria-label="Play First album"/);
  env.take();
  act('applePlay', 'Play Song 1');
  let calls = env.take();
  assert.deepEqual(calls.map(c => c[0]), ['playNow']);
  assert.deepEqual(calls[0][1].track.identity, { catalog: 'c1' });
  act('applePlay', 'Play First album');
  assert.deepEqual(env.take(), [['appleBrowse', { view: 'albumTracks', detail: ref('album', 'a1'), refresh: false }]]);
  assert.equal(router.route.name, 'home', 'Play does not leave the page');
  page(lastId('albumTracks'), 'albumTracks', [row(11), row(12, { availability: 'unavailable' }), row(13)], { detail: ref('album', 'a1') });
  calls = env.take();
  assert.deepEqual(calls.map(c => [c[0], c[1].track.identity.catalog]), [['playNow', 'c11'], ['playNext', 'c13']], 'unavailable rows are never sent');
  // Add to queue from the More menu, with the page already loaded: no second read.
  act('appleMore', 'More options for First album');
  env.el('#menu')._onPick('queue');
  calls = env.take();
  assert.deepEqual(calls.map(c => [c[0], c[1].track.identity.catalog]), [['addToEnd', 'c11'], ['addToEnd', 'c13']], 'Add to queue appends in collection order (addToEnd is sent first to last)');
  // Open goes to the album page and reuses the loaded tracks.
  act('appleOpen', 'Open First album');
  assert.equal(router.route.name, 'appleList');
  assert.deepEqual(env.take().filter(c => c[0] === 'appleBrowse'), []);
  html = view();
  // An Apple album opens on the shared detail header: cover, kind, title, supplied byline, known chips and the provider.
  assert.match(html, /^<div class="colhead"><span class="art cover">[^]*?<\/span><div class="info"><div class="kind">Album<\/div><h1>First album<\/h1><div class="madeby">Curator a1<\/div><div class="chips"><span class="chip">3 songs shown<\/span><span class="chip">Apple Music<\/span><\/div><div class="colacts">/);
  assert.match(html, /<button class="btn primary" data-act="appleListPlay"/);
  assert.doesNotMatch(html, /class="albfoot"/, 'no footer totals while the wire cannot prove completion');
  assert.match(html, /<tr tabindex="0" data-song="[^"]+" data-ai="a\d+" data-fk="i1" class="off">[^]*?<button class="rowplay" data-act="applePlayRow" data-ai="a\d+" aria-label="Play Song 12" disabled aria-describedby="arn1">[^]*?<div class="ar note" id="arn1">This song can&#39;t play in Banana\.<\/div>/);
  back();
});

test('Apple song cards carry the shared Banana heart, uploads and album cards have none, and likes persist locally', async () => {
  const { rec, recent } = connect();
  page(recent, 'recent', []);
  page(rec, 'recommendations', [shelf('g1', 'Mix', [row(2), row(8, { availability: 'uploadOnly', track: track(8, { identity: { libraryUpload: 'i.8' } }) }), card('a1', 'First album')])]);
  let html = view();
  assert.match(html, /<button class="open" data-act="applePlay"[^>]*aria-label="Play Song 2">[^]*?<\/button><button class="heart cardheart" data-act="like" data-id="[^"]+" data-like-key="apple:c2" aria-pressed="false" aria-label="Like Song 2 in Banana">[^]*?<\/button><button class="cardmore" data-act="appleMore"[^>]*aria-label="More options for Song 2">/, 'a catalog Apple song card has the shared heart beside More');
  assert.equal((html.match(/class="heart cardheart"/g) || []).length, 1, 'only the playable catalog song card has a heart');
  assert.doesNotMatch(html, /data-like-key="apple:c8"/, 'an Apple upload card has no heart');
  const { toggleLike } = await import('../../ui/js/actions.js');
  const { store, flushSave } = await import('../../ui/js/state.js');
  const id = [...Lib.songs.values()].find(s => s.apple && s.identity && s.identity.catalog === 'c2').id;
  delete store.appleLikes.c2;
  try {
    toggleLike(id);
    flushSave();
    assert.equal(store.appleLikes.c2.title, 'Song 2', 'the Apple catalog like is stored locally');
    assert.equal(JSON.parse(localStorage.getItem('banana.ui.v1')).appleLikes.c2.title, 'Song 2', 'and saved on this PC');
    renderView({ keepFocus: true });
    html = view();
    assert.match(html, /<button class="heart cardheart" data-act="like" data-id="[^"]+" data-like-key="apple:c2" aria-pressed="true" aria-label="Unlike Song 2 in Banana">/);
    toggleLike(id);
    renderView({ keepFocus: true });
    assert.match(view(), /data-like-key="apple:c2" aria-pressed="false" aria-label="Like Song 2 in Banana"/);
    assert.equal('c2' in store.appleLikes, false);
  } finally {
    delete store.appleLikes.c2;
    flushSave();
  }
});

test('a row plays from its own occurrence, so a repeated song starts at the row that was picked', () => {
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [plCard('p9', 'Repeat list')])]);
  act('appleOpen', 'Open Repeat list');
  assert.deepEqual(browses().slice(-1), [{ view: 'playlistTracks', detail: ref('playlist', 'p9', 'library'), refresh: false }]);
  page(lastId('playlistTracks'), 'playlistTracks', [row(1, { position: 0 }), row(2, { position: 1 }), row(1, { occurrenceKey: 'w1-1-9', position: 2 }), row(3, { position: 3 })], { detail: ref('playlist', 'p9', 'library'), next_cursor: 'k5' });
  const html = view();
  assert.match(html, />Play<\/button>/, 'the action is labelled Play; the chips carry the loaded-only limit');
  assert.match(html, /<span class="chip">4 songs shown<\/span>/, 'a partial list still says how many songs are loaded');
  assert.match(html, /<div class="kind">Playlist<\/div><h1>Repeat list<\/h1><div class="madeby">Made for you<\/div><div class="chips"><span class="chip">4 songs shown<\/span><span class="chip">Apple Music<\/span><\/div>/, 'a partial collection shows only the loaded count, never a made-up total or duration');
  assert.doesNotMatch(html, /class="albfoot"/, 'no complete-collection footer while another page exists');
  env.take();
  const third = [...html.matchAll(/<tr tabindex="0" data-song="[^"]+" data-ai="(a\d+)"/g)][2][1];
  browseRowPlay({ dataset: { ai: third } });
  const calls = env.take();
  assert.deepEqual(calls.map(c => [c[0], c[1].track.identity.catalog]), [['playNow', 'c1'], ['playNext', 'c3']], 'starts at the third row, not the first Song 1');
  back();
});

test('a partial or long list names how many songs really go to the queue', () => {
  const { rec } = connect();
  const pref = ref('playlist', 'p70', 'library');
  page(rec, 'recommendations', [shelf('g1', 'Mix', [plCard('p70', 'Long list')])]);
  act('appleOpen', 'Open Long list');
  const first = lastId('playlistTracks');
  const col = { detail: pref, collection: { provider: 'appleMusic', key: 'k' + first, revision: 0 } };
  const rows = from => Array.from({ length: 25 }, (_, n) => row(500 + from + n, { position: from + n }));
  page(first, 'playlistTracks', rows(0), { ...col, next_cursor: 'k2' });
  loadMore(); page(lastId('playlistTracks'), 'playlistTracks', rows(25), { ...col, next_cursor: 'k3' });
  loadMore(); page(lastId('playlistTracks'), 'playlistTracks', rows(50), { ...col, next_cursor: 'k4' });
  assert.match(view(), /<span class="chip">75 songs shown<\/span><span class="chip">Apple Music<\/span>/);
  const titles = [];
  const real = A.playList;
  A.playList = (ids, at, src, ...rest) => { titles.push(src.title); return real.call(A, ids, at, src, ...rest); };
  try {
    env.take();
    browseAct('appleListPlay', el(/data-act="appleListPlay" data-ai="(a\d+)"/.exec(view())[1]));
    const sent = env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext');
    assert.equal(sent.length, QUEUE_CAP + 1, 'the pick and at most QUEUE_CAP more');
    // A row near the end sends only the rows after it.
    const rowsAi = [...view().matchAll(/<tr tabindex="0" data-song="[^"]+" data-ai="(a\d+)"/g)].map(m => m[1]);
    browseRowPlay({ dataset: { ai: rowsAi[70] } });
    assert.equal(env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext').length, 5);
  } finally { A.playList = real; }
  assert.deepEqual(titles, ['Long list (first 61 songs)', 'Long list (5 songs)']);
  back();
});

test('a list that leaves Apple Music\'s eight loaded lists drops its rows unless another list still has them', () => {
  connect();
  const rows = (...ns) => ns.map((n, i) => row(n, { position: i }));
  const open = (id, ns) => {
    const r = ref('album', id);
    browse.ensureCol('albumTracks', r);
    page(lastId('albumTracks'), 'albumTracks', rows(...ns), { detail: r });
    return browse.colOf('albumTracks', r);
  };
  const e1 = open('ev1', [601, 602]);
  open('ev2', [602, 603]);
  const [only, shared] = e1.items.map(i => i.sid);
  assert.ok(Lib.songs.has(only) && Lib.songs.has(shared));
  renderView({ keepFocus: true });
  // Home keeps its two feeds and the sidebar its library playlists (the oldest entry, never evicted); four more lists push
  // the first album out.
  for (const id of ['ev3', 'ev4', 'ev5', 'ev6']) browse.ensureCol('albumTracks', ref('album', id));
  assert.equal(AB.cols.size, browse.COL_LIMIT);
  assert.equal(browse.colOf('albumTracks', ref('album', 'ev1')), null);
  assert.ok(browse.colOf('libraryPlaylists'), 'the sidebar read stays although it is the least recently used');
  assert.equal(Lib.songs.has(only), false, 'its own row is gone');
  assert.equal(AB.songs.has(only), false);
  assert.ok(Lib.songs.has(shared), 'a row the second album still lists stays');
  assert.ok(AB.songs.has(shared), 'and is still dropped at sign-out');
});

test('Play and Add to queue on a card that is still loading both run once, in the order asked', () => {
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [card('aq1', 'Waiting album')])]);
  env.take();
  act('applePlay', 'Play Waiting album');
  act('applePlay', 'Play Waiting album');
  act('appleMore', 'More options for Waiting album');
  env.el('#menu')._onPick('queue');
  act('appleMore', 'More options for Waiting album');
  env.el('#menu')._onPick('queue');
  assert.equal(env.take().filter(c => c[0] === 'appleBrowse').length, 1, 'one read for the collection');
  assert.equal(browse.colOf('albumTracks', ref('album', 'aq1')).after.length, 2, 'a repeat of the same action is not kept twice');
  page(lastId('albumTracks'), 'albumTracks', [row(711, { position: 0 }), row(712, { position: 1 })], { detail: ref('album', 'aq1') });
  assert.deepEqual(env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext' || c[0] === 'addToEnd').map(c => [c[0], c[1].track.identity.catalog]),
    [['playNow', 'c711'], ['playNext', 'c712'], ['addToEnd', 'c711'], ['addToEnd', 'c712']], 'Play starts at the picks, then Add to queue appends in list order');
  assert.deepEqual(browse.colOf('albumTracks', ref('album', 'aq1')).after, []);
});

// ---------- account lifecycle ----------

test('sign-out clears every Apple page at once and a late answer never shows', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', [row(1)], { next_cursor: 'k2' });
  act('appleSeeAll', 'See all recently played');
  browseAct('appleLoadMore', el(/data-act="appleLoadMore" data-ai="(a\d+)"/.exec(view())[1]));
  const pendingMore = lastId('recent');
  const before = Lib.songs.size;
  status('signedOut');
  assert.equal(router.route.name, 'home', 'an Apple list returns to Home');
  assert.equal(backStack.some(e => e.route.name === 'appleList'), false, 'history forgets it');
  assert.equal(AB.cols.size, 0); assert.equal(AB.pending.size, 0);
  assert.ok(Lib.songs.size < before, 'rows the account gave are dropped');
  page(rec, 'recommendations', REC());
  page(pendingMore, 'recent', [row(5, { track: track(5, { title: 'Late private song' }) })]);
  renderView({ keepFocus: true });
  assert.doesNotMatch(view(), /Late private|Made for you|Top picks|class="src"/);
  assert.match(view(), /Connect Apple Music/);
  assert.equal(localStorage.getItem('banana.ui.v1') === null || !localStorage.getItem('banana.ui.v1').includes('Song 1'), true, 'nothing is saved');
});

test('a new account generation drops the old pages and refetches; an old page or a waiting Play never comes back', () => {
  const { rec, recent } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [card('a1', 'Old album')])]);
  act('applePlay', 'Play Old album');
  const oldTracks = lastId('albumTracks');
  env.take(); sentLog.length = 0;
  GEN++;
  bstate();
  assert.deepEqual(browses().map(b => b.view).sort(), ['libraryPlaylists', 'recent', 'recommendations'], 'the new account reads its own feeds and sidebar playlists');
  assert.doesNotMatch(view(), /Old album/);
  onBridge({ op: 'appleBrowsePage', payload: { id: oldTracks, provider: 'appleMusic', generation: GEN - 1, view: 'albumTracks', detail: ref('album', 'a1'), collection: { provider: 'appleMusic', key: 'x', revision: 0 }, items: [row(1)] } });
  onBridge({ op: 'appleBrowsePage', payload: { id: recent, provider: 'appleMusic', generation: GEN - 1, view: 'recent', collection: { provider: 'appleMusic', key: 'x', revision: 0 }, items: [row(4, { track: track(4, { title: 'Other account song' }) })] } });
  assert.deepEqual(env.take().filter(c => c[0] === 'playNow' || c[0] === 'playNext'), [], 'the old Play never starts');
  assert.doesNotMatch(view(), /Other account song/);
  // A page stamped with another generation than the page holds is never drawn, even for a live request.
  onBridge({ op: 'appleBrowsePage', payload: { id: lastId('recent'), provider: 'appleMusic', generation: GEN + 5, view: 'recent', collection: { provider: 'appleMusic', key: 'x', revision: 0 }, items: [row(6, { track: track(6, { title: 'Future account' }) })] } });
  assert.doesNotMatch(view(), /Future account/);
  assert.equal(routeValid({ name: 'appleList', view: 'recent', gen: GEN - 1 }), false);
  assert.equal(routeValid({ name: 'appleList', view: 'recent', gen: GEN }), true);
});

test('a page for another view or detail than the one asked is refused', () => {
  const { recent } = connect();
  page(recent, 'librarySongs', [row(1, { track: track(1, { title: 'Wrong scope' }) })]);
  assert.doesNotMatch(view(), /Wrong scope/);
  assert.match(view(), /Couldn&#39;t load this shelf\./);
});

// ---------- escaping, artwork, motion, keyboard and layout ----------

test('hostile text is escaped everywhere and Apple artwork is always Banana\'s own cover', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', [row(1, { track: track(1, { title: BAD, artist: BAD, album: BAD }) }), card('b1', BAD, { subtitle: BAD })]);
  page(rec, 'recommendations', [shelf('g1', BAD, [card('b2', BAD)]), shelf('g2', BAD + '2', [card('b3', 'x')])]);
  const html = viewHome();
  assert.doesNotMatch(html, /<img src=x/);
  assert.ok(html.includes(ESCAPED));
  assert.doesNotMatch(html, /<img\b/, 'no image element for Apple items without a cover from the host: no remote art, no broken image');
  assert.match(html, /<span class="art "><svg viewBox="0 0 100 100"[^>]*aria-hidden="true">/);
});

test('controls work without hover and motion follows the reduce setting', () => {
  const css = read('ui/styles/components.css'), motion = read('ui/styles/motion.css');
  assert.match(css, /@media \(hover:none\)\{\.card \.hoverplay,\.cardmore,\.tt \.lk \.iconbtn\{opacity:1;transform:none\}\}/);
  assert.match(css, /\.card:hover \.cardmore,\.card:focus-within \.cardmore/);
  assert.match(motion, /\.reduce-motion \*,\.reduce-motion \*::before,\.reduce-motion \*::after\{animation:none!important;transition:none!important\}/);
  assert.doesNotMatch(css.slice(css.indexOf('/* Apple Music on Home')), /@keyframes|animation:/, 'placeholders are static');
});

test('headings come before their actions, every control is a named native button, and menus are menus', () => {
  const { rec, recent } = connect();
  page(recent, 'recent', Array.from({ length: 8 }, (_, n) => row(n)));
  page(rec, 'recommendations', REC());
  const html = view();
  for (const m of html.matchAll(/<div class="sechead">(<h3[^>]*>[^<]*<\/h3>)(.*?)<\/div>/g)) assert.ok(m[1].startsWith('<h3'), 'heading first');
  for (const m of html.matchAll(/<(\w+) [^>]*data-act="apple(?:Play|Open|More|SeeAll)"[^>]*>/g)) {
    assert.equal(m[1], 'button', m[0]);
    assert.match(m[0], /aria-label="[^"]+"/, m[0]);
  }
  assert.match(html, /data-act="appleMore"[^>]*aria-haspopup="menu" aria-expanded="false"/);
  assert.doesNotMatch(html, /\bstyle=|\son[a-z]+=/);
});

test('shelves keep the 176px card rule at every window: 6, 3 and 2 columns, never wider than the pane', () => {
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', Array.from({ length: 10 }, (_, n) => card('m' + n)))]);
  const v = env.el('#view');
  // Main pane widths: 1920 with Now playing (1340), 1366 with the 300px pane (826), 960 and 720 with the pane collapsed.
  for (const [width, cols] of [[1340, 6], [1680, 6], [826, 3], [720, 3], [480, 2]]) {
    v.clientWidth = width;
    renderView({ keepFocus: true });
    const html = view();
    assert.match(html, new RegExp('<div class="shelf" data-cols="' + cols + '">'), 'width ' + width);
    assert.equal((html.match(/<div class="card acard">/g) || []).length, cols, 'one row at ' + width);
    assert.match(html, /aria-label="See all Top picks for you"/, 'more items than fit gives See all at ' + width);
  }
  v.clientWidth = 1340;
  const css = read('ui/styles/components.css');
  assert.match(css, /\.shelf\{display:grid;grid-template-columns:repeat\(var\(--cols,6\),minmax\(0,1fr\)\);gap:20px\}/);
  assert.equal(shared.SHELF_MAX, 6);
});

test('at 760px and below a list page header stacks and its actions wrap, so Shuffle never runs off the pane', () => {
  const css = read('ui/styles/responsive.css');
  const at = css.indexOf('@container main (max-width:760px){');
  assert.ok(at >= 0);
  const block = css.slice(at, css.indexOf('\n}', at));
  assert.match(block, /\n \.pagehead\{flex-direction:column;align-items:flex-start;gap:16px\}/);
  assert.match(block, /\n \.pagehead \.acts\{flex-wrap:wrap\}/);
  // Wider panes keep the side by side header.
  assert.match(read('ui/styles/components.css'), /\.pagehead\{display:flex;align-items:flex-end;justify-content:space-between;gap:24px;/);
  // The album page puts both actions in that header, where the rule applies.
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [card('w1', 'Wide album')])]);
  act('appleOpen', 'Open Wide album');
  page(lastId('albumTracks'), 'albumTracks', [row(801, { position: 0 }), row(802, { position: 1 })], { detail: ref('album', 'w1'), next_cursor: 'k2' });
  assert.match(view(), /^<div class="colhead"><span class="art cover">[^]*?<div class="kind">Album<\/div><h1>Wide album<\/h1><div class="madeby">Curator w1<\/div><div class="chips"><span class="chip">2 songs shown<\/span><span class="chip">Apple Music<\/span><\/div><div class="colacts"><button class="btn primary" data-act="appleListPlay"[^>]*>[^]*?Play<\/button><button class="btn ghost" data-act="appleListShuffle"[^>]*>[^]*?Shuffle<\/button>/);
  assert.match(block, /\n \.colhead\{flex-direction:column;align-items:flex-start\}/);
  assert.match(block, /\n \.colacts\{flex-wrap:wrap\}/);
  back();
});

test('Add music folders opens Settings at Library even when Settings has never been open', async () => {
  // This file never opens Settings before this test, so it is the first open of the session.
  assert.match(read('ui/js/main.js'), /case 'librarySettings': openSettingsAt\('library'\); break;/);
  const { openSettingsAt, closeSettings } = await import('../../ui/js/views/settings.js');
  openSettingsAt('library');
  assert.match(env.el('#settings').innerHTML, /aria-labelledby="tab-library"/);
  closeSettings();
});

test('a browse song links its artist once the host names it, and a row that cannot play never does', async () => {
  const { artistLinkHtml } = await import('../../ui/js/ui/links.js');
  const { recent } = connect();
  page(recent, 'recent', [row(801), row(802, { availability: 'unavailable' })], { next_cursor: 'k2' });
  act('appleSeeAll', 'See all recently played');
  const before = view();
  assert.match(before, /<div class="ar ellipsis">Artist 801<\/div>/, 'plain text until an artist is named: no dead button');
  assert.doesNotMatch(before, /data-route="appleArtist"/);
  onBridge({ op: 'appleTrackArtists', payload: { tracks: [{ id: 'c801', artist: '5001' }, { id: 'c802', artist: '5002' }] } });
  // The list page redraws on its own: the playable row's artist opens the Apple artist page.
  const after = view();
  assert.match(after, /<div class="ar ellipsis"><button class="textlink" data-act="go" data-route="appleArtist" data-id="5001">Artist 801<\/button><\/div>/);
  assert.match(after, /<div class="ar ellipsis">Artist 802<\/div>/, 'an unplayable row stays plain text');
  assert.doesNotMatch(after, /data-id="5002"/);
  // The same song in the player bar and Now playing uses the same link, so a played Home song opens its artist.
  const sid = [...Lib.byIdent.entries()].find(([k]) => k.includes('c801'))[1];
  assert.equal(artistLinkHtml(song(sid)), '<button class="textlink" data-act="go" data-route="appleArtist" data-id="5001">Artist 801</button>');
  back();
});

// ---------- covers ----------

const ART1 = '/art/0123456789abcdef0123456789abcdef.jpg', ART2 = '/art/fedcba9876543210fedcba9876543210.png';
const bart = (pageId, artKey, resourceId, art = ART1, extra = {}) => onBridge({ op: 'appleBrowseArt', payload: { provider: 'appleMusic', generation: GEN, collection: { provider: 'appleMusic', key: 'k' + pageId, revision: 0 }, art_key: artKey, resource_id: resourceId, art_url: art, ...extra } });
const imgs = html => [...html.matchAll(/<img alt="" src="([^"]*)" data-tint-src>/g)].map(m => m[1]);

test('the browse cover message is read exactly: six fields, a typed key and a local art path only', () => {
  const ok = { provider: 'appleMusic', generation: 3, collection: { provider: 'appleMusic', key: 'c7', revision: 2 }, art_key: 'b1e-4', resource_id: 'w3-1e-4', art_url: ART1 };
  assert.equal(wire.WIRE.out.browseArt, 'appleBrowseArt');
  assert.deepEqual(wire.cleanBrowseArt(ok), { generation: 3, collection: { key: 'c7', revision: 2 }, artKey: 'b1e-4', resourceId: 'w3-1e-4', art: ART1 });
  for (const bad of [
    { art_url: 'https://is1-ssl.mzstatic.com/image/thumb/x/300x300bb.jpg' }, { art_url: '/art/0123.jpg' }, { art_url: ART1 + '?x' },
    { art_key: 'a/b' }, { art_key: '' }, { art_key: 'k'.repeat(65) }, { resource_id: '../x' }, { provider: 'onThisPc' },
    { generation: -1 }, { collection: { provider: 'appleMusic', key: 'c7' } }, { collection: { provider: 'other', key: 'c7', revision: 2 } },
    { scope: 4 }, { artUrl: ART1 }
  ]) assert.equal(wire.cleanBrowseArt({ ...ok, ...bad }), null, JSON.stringify(bad));
  const { art_url, ...noUrl } = ok;
  assert.equal(wire.cleanBrowseArt(noUrl), null);
  // Items keep artKey only in the handle form; anything else is dropped and the item stays.
  const items = wire.cleanBrowseItems([row(1, { artKey: 'b1-0' }), row(2, { artKey: '/art/x.jpg' }), card('z1', 'Z', { artKey: 'b1-2' }), card('z2', 'Y', { artKey: 'https://x' })]);
  assert.deepEqual(items.map(it => it.artKey), ['b1-0', undefined, 'b1-2', undefined]);
});

test('Home cards and rows draw the local cover the host sends for their key, and only that', () => {
  const { rec, recent } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Made for you', [card('ca1', 'Covered', { artKey: 'b1-0' }), card('ca2', 'Plain'), row(901, { artKey: 'b1-2' })])]);
  page(recent, 'recent', [card('ca3', 'Recent one', { artKey: 'b2-0' })]);
  assert.deepEqual(imgs(viewHome()), [], 'placeholders until a cover arrives');
  bart(rec, 'b1-0', 'ca1');
  let html = viewHome();
  assert.deepEqual(imgs(html), [ART1]);
  assert.match(html, new RegExp('aria-label="Open Covered"><span class="art "><img alt="" src="' + escRe(ART1) + '"'));
  // Stale or mismatched covers change nothing: another generation, collection, revision, resource or key, or a remote path.
  bart(recent, 'b2-0', 'ca3', ART2, { generation: GEN + 1 });
  bart(rec, 'b2-0', 'ca3', ART2);
  bart(recent, 'b2-0', 'ca3', ART2, { collection: { provider: 'appleMusic', key: 'k' + recent, revision: 1 } });
  bart(recent, 'b2-0', 'ca9', ART2);
  bart(recent, 'b2-1', 'ca3', ART2);
  bart(recent, 'b2-0', 'ca3', 'https://is1-ssl.mzstatic.com/a.jpg');
  assert.deepEqual(imgs(viewHome()), [ART1]);
  // A song card's cover becomes its page song's thumbnail, so the player bar and Now playing can draw it too.
  bart(rec, 'b1-2', 'w1-1-901', ART2);
  const sid = [...Lib.byIdent.entries()].find(([k]) => k.includes('c901'))[1];
  assert.equal(song(sid).thumb, ART2);
  assert.equal(song(sid).art, ART2);
  html = viewHome();
  assert.deepEqual(imgs(html).sort(), [ART1, ART2].sort());
  assert.doesNotMatch(html, /<img[^>]*src="(?!\/art\/[0-9a-f]{32}\.(?:jpg|png)")/, 'no image other than a local art path');
});

test('an album page shows its card cover in the header and its rows get their own covers', () => {
  const { rec } = connect();
  const hiAsks = () => env.calls.filter(c => c[0] === 'appleHiResArt').map(c => c[1]);
  const asked0 = hiAsks().length;
  page(rec, 'recommendations', [shelf('g1', 'Mix', [card('hd1', 'Header album', { artKey: 'b3-0' }), card('hd2', 'No cover album')])]);
  bart(rec, 'b3-0', 'hd1');
  const cardSvg = /aria-label="Open No cover album"><span class="art ">(<svg[^]*?<\/svg>)/.exec(viewHome())[1];
  assert.equal(hiAsks().length, asked0, 'Home cards never ask for a large cover');
  act('appleOpen', 'Open Header album');
  const id = lastId('albumTracks');
  page(id, 'albumTracks', [row(911, { position: 0, artKey: 'b4-0' }), row(912, { position: 1 })], { detail: ref('album', 'hd1') });
  let html = view();
  assert.match(html, new RegExp('^<div class="colhead"><span class="art cover" data-big="' + escRe(ART1) + '"><img alt="" src="' + escRe(ART1) + '" data-tint-src></span><div class="info"><div class="kind">Album</div><h1>Header album</h1>'));
  assert.equal(imgs(html).length, 1, 'rows wait for their own covers');
  bart(id, 'b4-0', 'w1-1-911', ART2);
  renderView({ keepFocus: true });
  assert.deepEqual(imgs(view()), [ART1, ART2]);
  // The header asks once for its own cover's large form; the row covers never ask.
  assert.deepEqual(hiAsks().slice(asked0), [{ art_url: ART1 }]);
  // A card without a cover keeps the same placeholder in the header as on its card.
  back();
  act('appleOpen', 'Open No cover album');
  assert.ok(view().includes('<span class="art cover">' + cardSvg + '</span>'));
  back();
});

test('Library playlist tiles and album cards draw the cover their item got, and the placeholder without one', async () => {
  const { applePlaylistCard, appleCard } = await import('../../ui/js/views/appleBrowse.js');
  const [pl, al] = wire.cleanBrowseItems([{ ...plCard('lp1', 'Road trip'), artKey: 'b7-0' }, card('la1', 'Live album', { artKey: 'b7-1' })]);
  assert.deepEqual(imgs(applePlaylistCard(pl, null, 'i0') + appleCard(al, null, 'i1')), []);
  pl.art = ART1; al.art = ART2;
  assert.deepEqual(imgs(applePlaylistCard(pl, null, 'i0') + appleCard(al, null, 'i1')), [ART1, ART2]);
});

test('a Library section redraws on its own when its covers arrive', async () => {
  const { libRoute } = await import('../../ui/js/logic/appleLibrary.js');
  connect();
  go(libRoute('apple', 'playlists'));
  const id = lastId('libraryPlaylists');
  assert.ok(id, 'the playlists section was asked');
  page(id, 'libraryPlaylists', [{ ...plCard('lr1', 'Road trip'), artKey: 'b8-0' }, plCard('lr2', 'No art')]);
  assert.deepEqual(imgs(view()), []);
  bart(id, 'b8-0', 'lr1');
  await new Promise(r => setTimeout(r, browse.BROWSE_ART_REPAINT_MS + 50));
  assert.deepEqual(imgs(view()), [ART1], 'the Library page drew the cover without any other redraw');
  back();
});

test('a cover that fails to load draws the placeholder until the host sends that path again', async () => {
  const { markArtBroken, artBroken, artHtml } = await import('../../ui/js/ui/art.js');
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [card('bk1', 'Broken', { artKey: 'b5-0' })])]);
  bart(rec, 'b5-0', 'bk1', ART2);
  assert.deepEqual(imgs(viewHome()), [ART2]);
  // Let the first cover's redraw run, so the one below can only come from the second message.
  await new Promise(r => setTimeout(r, browse.BROWSE_ART_REPAINT_MS + 50));
  assert.equal(markArtBroken(ART2), true);
  assert.equal(markArtBroken(ART2), false, 'marked once');
  assert.equal(markArtBroken('https://x/a.jpg'), false, 'only local art paths');
  assert.deepEqual(imgs(viewHome()), [], 'a broken path is drawn as the placeholder, never a broken image');
  assert.match(artHtml({ cover: null, art: ART2 }), /<svg/);
  renderView({ keepFocus: true });
  assert.deepEqual(imgs(view()), [], 'the page on screen draws the placeholder');
  // The host sends the very same path again: the card already names it, yet the page still redraws on its own.
  bart(rec, 'b5-0', 'bk1', ART2);
  assert.equal(artBroken(ART2), false);
  await new Promise(r => setTimeout(r, browse.BROWSE_ART_REPAINT_MS + 50));
  assert.deepEqual(imgs(view()), [ART2]);
});

test('covers go with the account: after sign-out an old cover message changes nothing', () => {
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [card('so1', 'Gone', { artKey: 'b6-0' })])]);
  status('signedOut');
  bart(rec, 'b6-0', 'so1');
  assert.equal(AB.cols.size, 0);
  assert.equal(AB.artTimer, 0);
  const { rec: rec2 } = connect();
  page(rec2, 'recommendations', [shelf('g1', 'Mix', [card('so1', 'Gone', { artKey: 'b6-0' })])]);
  bart(rec, 'b6-0', 'so1', ART1, { generation: GEN - 1 });
  assert.deepEqual(imgs(viewHome()), []);
});

// ---------- review fixes: the live player, account changes and the detail tint ----------

const sidOf = n => [...Lib.byIdent.entries()].find(([k]) => k.includes('c' + n))[1];

test('a late browse cover for the song already playing redraws the player at once, and only for songs it shows', async () => {
  const { onPlayerChange } = await import('../../ui/js/player/nowplaying.js');
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [row(951, { artKey: 'b9-0' }), row(952, { artKey: 'b9-1' }), row(953, { artKey: 'b9-2' })])]);
  const playing = sidOf(951), queued = sidOf(952);
  S.cur = { song: playing, key: 'q951' }; S.up = [{ song: queued, key: 'q952' }];
  try {
    onPlayerChange();
    const np = () => env.el('#np').innerHTML, bar = () => env.el('#barNow').outerHTML;
    assert.doesNotMatch(np(), /<img/, 'the player drew the placeholder before the cover came');
    assert.doesNotMatch(bar(), /<img/);
    // The cover arrives after the player was drawn: Now playing and the player bar take it with no other redraw.
    bart(rec, 'b9-0', 'w1-1-951', ART1);
    assert.match(np(), new RegExp('<span class="art bigart" data-big="' + escRe(ART1) + '"><img alt="" src="' + escRe(ART1) + '" data-tint-src>'));
    assert.match(bar(), new RegExp('<img alt="" src="' + escRe(ART1) + '"'));
    // A song in Up next gets its cover in the list beside it.
    bart(rec, 'b9-1', 'w1-1-952', ART2);
    assert.match(np(), new RegExp('<div class="uprow" role="listitem" data-song="' + escRe(queued) + '"><button class="upbtn"[^>]*><span class="art "><img alt="" src="' + escRe(ART2) + '"'));
    // A song the player does not show changes nothing there.
    const before = np();
    bart(rec, 'b9-2', 'w1-1-953', ART2);
    assert.equal(np(), before);
  } finally { S.cur = null; S.up = []; onPlayerChange(); }
});

test('a cover that broke and is sent again draws in the player bar too, not only in Now playing', async () => {
  const { onPlayerChange } = await import('../../ui/js/player/nowplaying.js');
  const { markArtBroken, artBroken } = await import('../../ui/js/ui/art.js');
  const ART3 = '/art/' + '3'.repeat(32) + '.jpg';
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [row(981, { artKey: 'b11-0' })])]);
  S.cur = { song: sidOf(981), key: 'q981' }; S.up = [];
  const np = () => env.el('#np').innerHTML, bar = () => env.el('#barNow').outerHTML;
  const drawn = html => html.includes('<img alt="" src="' + ART3 + '"');
  try {
    onPlayerChange();
    bart(rec, 'b11-0', 'w1-1-981', ART3);
    assert.ok(drawn(np()) && drawn(bar()), 'both covers drawn');
    // The picture fails to load; the next playback update draws the placeholder in both places.
    markArtBroken(ART3);
    onPlayerChange();
    assert.ok(!drawn(np()) && !drawn(bar()), 'both show the placeholder while the path is broken');
    // The host sends the very same path again: both draw the picture again.
    bart(rec, 'b11-0', 'w1-1-981', ART3);
    assert.equal(artBroken(ART3), false);
    assert.ok(drawn(np()), 'Now playing redrawn');
    assert.ok(drawn(bar()), 'the player bar redrawn too');
  } finally { S.cur = null; S.up = []; onPlayerChange(); }
});

test('a cover or credit redraw between Previous and its playback change keeps the Previous direction', async () => {
  const { onPlayerChange } = await import('../../ui/js/player/nowplaying.js');
  const { noteSongDirection, takeSongDirection } = await import('../../ui/js/player/songTransition.js');
  const ART4 = '/art/' + '4'.repeat(32) + '.jpg';
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [row(991, { artKey: 'b12-0' })])]);
  S.cur = { song: sidOf(991), key: 'q991' }; S.up = [];
  try {
    onPlayerChange();
    takeSongDirection(null, null);
    // Previous is pressed; before its snapshot arrives the current song's cover and credits land.
    noteSongDirection('prev');
    bart(rec, 'b12-0', 'w1-1-991', ART4);
    assert.ok(env.el('#barNow').outerHTML.includes(ART4), 'the cover was drawn');
    onBridge({ op: 'appleTrackArtists', payload: { tracks: [{ id: 'c991', artist: '9101' }] } });
    assert.match(env.el('#np').innerHTML, /data-id="9101"/, 'the credit was drawn');
    assert.equal(takeSongDirection(null, null), 'prev', 'the hint is still there for the playback change');
    // A real playback update still consumes it, as before.
    noteSongDirection('prev');
    onPlayerChange();
    assert.equal(takeSongDirection(null, null), 'next', 'consumed by the playback redraw');
  } finally { S.cur = null; S.up = []; onPlayerChange(); }
});

test('a new account generation turns kept artist links into plain text, and the same generation keeps them', async () => {
  const { artistLinkHtml } = await import('../../ui/js/ui/links.js');
  const { onPlayerChange } = await import('../../ui/js/player/nowplaying.js');
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [row(961), row(962)])]);
  const kept = sidOf(961);
  // The song stays in the player, so the page keeps it across the account change.
  S.cur = { song: kept, key: 'q961' };
  try {
    onBridge({ op: 'appleTrackArtists', payload: { tracks: [{ id: 'c961', artist: '7001' }] } });
    onPlayerChange();
    const link = '<button class="textlink" data-act="go" data-route="appleArtist" data-id="7001">Artist 961</button>';
    assert.equal(artistLinkHtml(song(kept)), link);
    assert.ok(env.el('#np').innerHTML.includes(link), 'Now playing links the artist');
    // The host repeats the same generation (a settings change): the links stay.
    bstate();
    assert.equal(artistLinkHtml(song(kept)), link);
    // The host moves to a new generation after reauthorizing (it cleared its artist allowlist): no stale link stays live.
    GEN++; bstate();
    assert.equal(song(kept).appleArtists, undefined);
    assert.equal(artistLinkHtml(song(kept)), 'Artist 961');
    assert.doesNotMatch(env.el('#np').innerHTML, /data-route="appleArtist"/, 'the player redrew without the link');
    // Named again, then the connection drops and comes back under a newer generation: also cleared.
    onBridge({ op: 'appleTrackArtists', payload: { tracks: [{ id: 'c961', artist: '7001' }] } });
    assert.equal(artistLinkHtml(song(kept)), link);
    status('unavailable');
    assert.equal(artistLinkHtml(song(kept)), link, 'a dropped connection alone does not decide it');
    status('connected'); GEN++; bstate();
    assert.equal(artistLinkHtml(song(kept)), 'Artist 961');
  } finally { S.cur = null; onPlayerChange(); }
});

test('an Apple album page takes its tint from the header cover once that picture has loaded', async () => {
  const { tintCache } = await import('../../ui/js/ui/art.js');
  const { rec } = connect();
  page(rec, 'recommendations', [shelf('g1', 'Mix', [card('tn1', 'Tinted album', { artKey: 'b10-0' })])]);
  bart(rec, 'b10-0', 'tn1', ART2);
  act('appleOpen', 'Open Tinted album');
  const id = lastId('albumTracks');
  const tint = env.el('#tint');
  const v = env.el('#view'), realAll = v.querySelectorAll;
  // The header picture is still loading when the page is drawn: the tint is the placeholder's.
  const listeners = {};
  const img = { complete: false, naturalWidth: 0, getAttribute: k => k === 'src' ? ART2 : null, addEventListener: (t, f) => { listeners[t] = f; } };
  v.querySelectorAll = sel => sel === 'img[data-tint-src]' ? [img] : [];
  try {
    page(id, 'albumTracks', [row(971, { position: 0 })], { detail: ref('album', 'tn1') });
    renderView({ keepFocus: true });
    const placeholderTint = tint.style.background;
    assert.ok(listeners.load, 'the header cover is waited for');
    // It loads and is sampled: the page tint follows the real cover.
    tintCache.set(ART2, 'rgb(200,40,40)');
    listeners.load();
    assert.match(tint.style.background, /rgba\(200, ?40, ?40/);
    assert.notEqual(tint.style.background, placeholderTint);
  } finally { v.querySelectorAll = realAll; tintCache.delete(ART2); back(); }
});

const DISCOVERY = { ...ALL, charts: true, genres: true, libraryPlaylists: false };
function connectDiscovery() {
 setRoute({ name: 'home' });
 status('unavailable');
 status('connected');
 GEN++;
 env.take(); sentLog.length = 0;
 bstate(GEN, DISCOVERY);
 renderView({ keepFocus: true });
 return { rec: lastId('recommendations'), recent: lastId('recent'), charts: lastId('charts'), genres: lastId('genres') };
}

test('Home shows the most-played chart shelf with See all and real genre chips that open a genre chart', () => {
 const { rec, recent, charts, genres } = connectDiscovery();
 assert.ok(charts && genres, 'the chart and genre reads are asked once');
 assert.deepEqual(browses(), [{ view: 'recommendations', refresh: false }, { view: 'recent', refresh: false }, { view: 'charts', refresh: false }, { view: 'genres', refresh: false }]);
 let html = view();
 assert.match(html, /<h3 id="ashkcharts">Most played<\/h3>/, 'the chart shelf keeps its footprint while loading');
 assert.match(html, /aria-labelledby="appleGenreHeading" aria-busy="true"/);
 assert.equal((html.match(/class="genrechip skel"/g) || []).length, 6, 'genre chips have static loading placeholders');
 page(rec, 'recommendations', []);
 page(recent, 'recent', []);
 page(charts, 'charts', [row(1), row(2)], { next_cursor: 'k9' });
 html = view();
 assert.deepEqual(h3s(html), ['Most played']);
 assert.match(html, /aria-label="Play Song 1"/);
 assert.match(html, /data-act="appleSeeAll"[^>]*data-fk="see:charts"[^>]*aria-label="See all most played"/);
 page(genres, 'genres', [genreCard('g1', 'Pop'), genreCard('g2', 'Rock')]);
 html = view();
 assert.match(html, /data-act="appleGenreOpen" data-ai="a\d+" data-fk="genre:g1" aria-label="Browse most played Pop songs"/);
 assert.match(html, /data-act="appleGenreOpen"[^>]*data-fk="genre:g2"[^>]*aria-label="Browse most played Rock songs"/);
 // Choosing Pop opens an Apple music chart page for that genre reference and reads the genre chart.
 const ai = /data-act="appleGenreOpen" data-ai="(a\d+)" data-fk="genre:g1"/.exec(html)[1];
 browseAct('appleGenreOpen', { dataset: { ai } });
 assert.equal(router.route.name, 'appleList');
 assert.equal(router.route.view, 'charts');
 assert.equal(router.route.title, 'Pop');
 const chartId = lastId('charts');
 assert.notEqual(chartId, charts);
 assert.deepEqual(sentLog.find(([id]) => id === chartId)[1], { view: 'charts', detail: ref('genre', 'g1'), refresh: false });
 renderView({ keepFocus: true });
 page(chartId, 'charts', [row(7)], { detail: ref('genre', 'g1') });
 html = view();
 assert.match(html, /class="eyebrow">Apple Music chart<\/div><h1>Pop<\/h1>/);
 assert.match(html, /Most played/);
 assert.match(html, /aria-label="Play Song 7"/);
});

test('empty genre or chart lists are omitted instead of inventing shelves, and a genre failure stays scoped', () => {
 let { rec, recent, charts, genres } = connectDiscovery();
 page(rec, 'recommendations', []);
 page(recent, 'recent', []);
 page(charts, 'charts', []);
 page(genres, 'genres', []);
 let html = view();
 assert.doesNotMatch(html, /Most played|appleGenreOpen|appleGenreHeading/);
 assert.match(html, /No Apple Music recommendations yet\./);
 // A failed genre read keeps Retry in the genre section and does not blank the rest of Home.
 ({ rec, recent, charts, genres } = connectDiscovery());
 page(rec, 'recommendations', []);
 page(recent, 'recent', []);
 page(charts, 'charts', [row(3)]);
 failed(genres, 'genres', 'busy');
 html = view();
 assert.match(html, /aria-labelledby="appleGenreHeading"/);
 assert.match(html, /Couldn&#39;t load genres\./);
 assert.match(html, /data-act="browseRetry"/);
 assert.match(html, /aria-label="Play Song 3"/);
});

test('leaving Apple Music ends every waiting timer and request', () => {
  status('notInstalled');
  assert.equal(AB.pending.size, 0);
  assert.equal(AB.cols.size, 0);
  assert.equal(S.cur === null || song(S.cur.song) !== undefined, true);
});
