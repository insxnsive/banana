import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  env, libLogic, AB, browse, router, go, back, view, browses, lastId, ALL, status, songRow, page, failed, titlesOf,
  connectApple, onBridge, openLibrary, openLiked, store, read, renderView
} from './fixture.mjs';
const { BLOCK } = await import('../../../ui/js/logic/rowWindow.js');
const { selectionInfo, removeKind } = await import('../../../ui/js/batch.js');
const { S, listenerDocument, song } = await import('../../../ui/js/state.js');
const { likeCurrentShortcut, setLiked, toggleLike, songMenuItems } = await import('../../../ui/js/actions.js');
const { heartBtn } = await import('../../../ui/js/views/shared.js');
const { headHtml } = await import('../../../ui/js/player/fullscreen.js');
const { FAV, FAVORITES_WAITING, resetFavorites, isAppleFavorite } = await import('../../../ui/js/appleFavorites.js');

// ---------- Liked songs: the switch from Apple Music Favorites to the Apple Music library ----------

const BOTH = { ...ALL, favorites: true };
const openLikedLibrary = () => go(libLogic.likedRoute('apple', 'library'));
const songs = (from, n = 25) => Array.from({ length: n }, (_, i) => songRow(2000 + from + i, { pos: from + i, key: 'll' + (from + i) }));
/* The window over a page that is `rows` songs of 56px long. */
function windowAt(scrollTop, rows) {
 Object.assign(env.el('#main'), { clientHeight: 900, getBoundingClientRect: () => ({ top: 0, bottom: 900 }) });
 env.el('#view .amore').getBoundingClientRect = () => ({ top: 200 + rows * 56 - scrollTop });
 env.el('#view .listq').value = '';
}

test('Apple Music on Liked songs is called Favorites and switches to the library, the same list as on the Library page', () => {
 connectApple(BOTH);
 openLiked('all');
 assert.doesNotMatch(view(), /data-act="likedList"/, 'the switch belongs to Apple Music only');
 openLiked('apple');
 page(lastId('favorites'), 'favorites', [songRow(1, { pos: 0 }), songRow(2, { pos: 1 })], { total: 2 });
 assert.match(view(), /<div class="pilltabs" role="group" aria-label="Apple Music list"><button class="pilltab" data-act="likedList" data-show="favorites" data-fk="liked:l:favorites" aria-pressed="true">Favorites<\/button><button class="pilltab" data-act="likedList" data-show="library" data-fk="liked:l:library" aria-pressed="false">Library<\/button><\/div>/);
 assert.match(view(), /<h1>Liked songs<\/h1>[^]*<div class="meta">Apple Music Favorites · 2 songs<\/div>/);
 env.take();
 openLikedLibrary();
 assert.deepEqual(browses(), [{ view: 'librarySongs', refresh: false }], 'only the library is read');
 page(lastId('librarySongs'), 'librarySongs', songs(0), { total: 812, next_cursor: 'l1' });
 assert.equal(browses().filter(b => b.view === 'favorites').length, 0, 'the favorites are there already');
 const html = view();
 assert.match(html, /data-show="library" data-fk="liked:l:library" aria-pressed="true"/);
 assert.match(html, /<div class="meta">Apple Music library · 812 songs<\/div>/);
 assert.match(html, /25 songs loaded<\/span>/, 'the filter and the sort name what they cover');
 assert.match(html, /data-act="appleListPlay"[^]*data-act="appleListShuffle"/);
 assert.match(html, /class="heart " data-act="like"[^>]*aria-pressed="false"/, 'a library song that is no favorite has an empty heart');
 assert.equal(titlesOf(html).length, 25);
 const table = /<table[^]*<\/table>/, plain = x => table.exec(x)[0].replace(/data-ai="a\d+"/g, '');
 env.take();
 openLibrary('songs');
 assert.deepEqual(browses(), [], 'the Library page shows the list that is already there');
 assert.equal(plain(view()), plain(html));
 back();
 assert.deepEqual(router.route, { name: 'liked', filter: 'apple', list: 'library' });
 // An answer for the favorites does not redraw a page that does not show them.
 openLiked('all');
 assert.deepEqual(titlesOf(view().split('id="like-apple"')[1]), ['Song 1', 'Song 2'], 'All keeps to the favorites');
 status('notInstalled');
});

test('the Library page has Play and Shuffle for Apple songs that queue what Liked songs queues', () => {
 connectApple(BOTH);
 openLibrary('songs');
 assert.doesNotMatch(view(), /data-act="appleListPlay"/, 'no button before there is a song to play');
 page(lastId('librarySongs'), 'librarySongs', songs(0), { total: 25 });
 assert.match(view(), /<div class="acts"><button class="btn primary" data-act="appleListPlay"[^]*data-act="appleListShuffle"[^]*<table/, 'in the page header, above the songs');
 openLibrary('playlists');
 assert.doesNotMatch(view(), /<div class="acts">|appleListShuffle/, 'the other sections have no header buttons');
 status('notInstalled');
});

test('without the library read there is no switch, and signing out leaves the library list', () => {
 connectApple({ ...BOTH, librarySongs: false });
 openLikedLibrary();
 assert.doesNotMatch(view(), /data-act="likedList"/);
 assert.ok(AB.cols.has('favorites'), 'the favorites stand in');
 connectApple(BOTH);
 openLikedLibrary();
 failed(lastId('librarySongs'), 'librarySongs', 'offline');
 assert.match(view(), /data-act="browseRetry"/);
 status('signedOut');
 assert.deepEqual(router.route, { name: 'liked', filter: 'all' });
 status('notInstalled');
});

test('the library reads on near the end of what is loaded, up to 2,000 songs, and not while a filter or a sort is on', t => {
 t.mock.timers.enable({ apis: ['setTimeout'] });
 connectApple(BOTH);
 openLikedLibrary();
 const total = 2400, list = () => browse.colOf('librarySongs');
 const answer = () => { const n = list().items.length; page(lastId('librarySongs'), 'librarySongs', songs(n), { hold: true, more: n > 0, total, next_cursor: 'l' + (n + 25) }); };
 const step = () => { env.take(); t.mock.timers.tick(browse.BROWSE_FOLLOW_MS); return browses().length; };
 windowAt(0, 100);
 answer();
 for (let i = 0; i < 3; i++) { assert.equal(step(), 1); answer(); }
 assert.equal(list().items.length, 100);
 assert.equal(step(), 0, 'nothing more is read before the listener scrolls');
 browse.followScroll();
 assert.equal(step(), 0, 'far from the end');
 windowAt(4000, 100);
 env.el('#view .listq').value = 'x';
 browse.followScroll();
 assert.equal(step(), 0, 'a filter shows few rows and reads no whole library');
 env.el('#view .listq').value = '';
 store.listSort.librarySongs = { key: 'title', dir: 'asc' };
 browse.followScroll();
 assert.equal(step(), 0, 'nor does a sorted list');
 delete store.listSort.librarySongs;
 browse.followScroll(); browse.followScroll();
 assert.equal(step(), 1, 'one read for many scroll events');
 windowAt(5400, 125);
 answer();
 assert.equal(list().items.length, 125);
 assert.equal(step(), 1, 'the end is still close');
 answer();
 while (list().cursor !== null) { browse.followScroll(); assert.equal(step(), 1); answer(); }
 assert.equal(list().items.length, 2000);
 assert.match(view(), /<div class="meta">Apple Music library · 2,000 of 2,400 songs loaded<\/div>/);
 // On another page nothing is read, wherever that page is scrolled.
 go({ name: 'home' });
 browse.followScroll();
 assert.equal(step(), 0);
 status('notInstalled');
});

test('reading the library again keeps the rows on screen until as many are back', t => {
 t.mock.timers.enable({ apis: ['setTimeout'] });
 connectApple(BOTH);
 openLikedLibrary();
 windowAt(0, 1000);
 const list = () => browse.colOf('librarySongs');
 const answer = (n, more = n > 0) => page(lastId('librarySongs'), 'librarySongs', songs(n), { hold: true, more, total: 812, next_cursor: 'l' + (n + 25) });
 answer(0);
 for (let n = 25; n < 200; n += 25) { if (n >= 100) browse.request(list(), 'more'); else t.mock.timers.tick(browse.BROWSE_FOLLOW_MS); answer(n); }
 const before = titlesOf(view());
 assert.equal(before.length, BLOCK * 3);
 assert.match(view(), />200 songs loaded<\/span>/);
 browse.request(list(), 'refresh');
 answer(0);
 assert.deepEqual(titlesOf(view()), before);
 assert.match(view(), />200 songs loaded<\/span>/);
 for (let n = 25; n < 200; n += 25) { t.mock.timers.tick(browse.BROWSE_FOLLOW_MS); answer(n); }
 assert.equal(list().items.length, 200);
 assert.deepEqual(titlesOf(view()), before);
 assert.match(view(), />200 songs loaded<\/span>/);
 env.take(); t.mock.timers.tick(browse.BROWSE_FOLLOW_MS);
 assert.deepEqual(browses(), [], 'and no further');
 go({ name: 'home' });
 browse.request(list(), 'refresh');
 answer(0);
 for (let n = 25; n < 100; n += 25) { t.mock.timers.tick(browse.BROWSE_FOLLOW_MS); answer(n); }
 env.take(); t.mock.timers.tick(browse.BROWSE_FOLLOW_MS);
 assert.deepEqual(browses(), [], 'a list nobody looks at starts over with its first hundred');
 status('notInstalled');
});

test('the last choice is kept with the listener\'s own data, and only its two values count', () => {
 assert.equal(store.likedAppleList, 'favorites', 'the first time opens the Favorites');
 store.likedAppleList = 'library';
 assert.equal(listenerDocument(() => true).likedAppleList, 'library');
 assert.deepEqual(libLogic.likedRoute('apple', store.likedAppleList), { name: 'liked', filter: 'apple', list: 'library' });
 assert.deepEqual(libLogic.likedRoute('all', store.likedAppleList), { name: 'liked', filter: 'all' });
 assert.deepEqual(libLogic.likedRoute('apple', 'nope'), { name: 'liked', filter: 'apple' });
 store.likedAppleList = 'favorites';
 assert.match(read('ui/js/main.js'), /case 'likedList': store\.likedAppleList = b\.dataset\.show === 'library' \? 'library' : 'favorites'; save\(\); go\(likedRoute\('apple', store\.likedAppleList\), \{focus: false\}\);/);
});

test('coming back from the library reads older favorites again, and Remove is not offered on either list', () => {
 connectApple(BOTH);
 openLiked('apple');
 page(lastId('favorites'), 'favorites', [songRow(1, { pos: 0 })], { total: 1 });
 browse.colOf('favorites').askedAt -= browse.FAVORITES_FRESH_MS;
 env.take();
 openLikedLibrary();
 assert.deepEqual(browses(), [{ view: 'librarySongs', refresh: false }]);
 page(lastId('librarySongs'), 'librarySongs', songs(0, 1), { total: 1 });
 env.take();
 openLiked('apple');
 assert.deepEqual(browses(), [{ view: 'favorites', refresh: true }]);
 openLikedLibrary();
 assert.equal(removeKind(), null);
 status('notInstalled');
});

test('a next page adds its rows to the table on screen, unless the list is sorted or filtered', () => {
 connectApple(BOTH);
 openLikedLibrary();
 page(lastId('librarySongs'), 'librarySongs', songs(0), { total: 812, next_cursor: 'l25' });
 const v = env.el('#view'), before = view(), real = v.querySelector, added = [];
 const parts = {
  '.atable tbody': { rows: { length: 25 }, insertAdjacentHTML: (where, html) => added.push([where, html]) },
  '.amore': { contains: () => false }, '.listcount': {}, '.pagehead .meta': {}
 };
 v.querySelector = sel => parts[sel] || null;
 try {
  const list = browse.colOf('librarySongs');
  list.follow = 0; // the fixture keeps the quiet first follow waiting
  browse.request(list, 'more', null, { quiet: true });
  page(lastId('librarySongs'), 'librarySongs', songs(25), { hold: true, more: true, total: 812, next_cursor: 'l50' });
  assert.equal(view(), before, 'the page is not drawn again');
  assert.equal(added.length, 1);
  assert.equal(added[0][0], 'beforeend');
  assert.equal(added[0][1].match(/<tr /g).length, 25);
  assert.match(added[0][1], /data-fk="i25"[^]*<span class="num">26<\/span>[^]*data-fk="i49"/);
  assert.equal(parts['.listcount'].textContent, '50 songs loaded');
  assert.equal(parts['.pagehead .meta'].textContent, 'Apple Music library · 812 songs');
  assert.match(parts['.amore'].outerHTML, /data-act="appleLoadMore"/);
  clearTimeout(list.follow); list.follow = 0;
  store.listSort.librarySongs = { key: 'title', dir: 'asc' };
  browse.request(list, 'more', null, { quiet: true });
  page(lastId('librarySongs'), 'librarySongs', songs(50), { hold: true, more: true, total: 812, next_cursor: 'l75' });
  assert.equal(added.length, 1, 'a sorted list is drawn again, in its order');
  assert.equal(list.items.length, 75);
  assert.match(view(), />75 songs loaded<\/span>/);
  assert.deepEqual(titlesOf(view()), list.items.slice(0, BLOCK * 3).map(it => it.track.title));
 } finally { v.querySelector = real; delete store.listSort.librarySongs; }
 status('notInstalled');
});

test('artists the host names later become links in the rows on screen', () => {
 connectApple(BOTH);
 openLikedLibrary();
 page(lastId('librarySongs'), 'librarySongs', [songRow(1, { pos: 0, identity: { catalog: '9001' } }), songRow(2, { pos: 1, identity: { catalog: '9002' } })], { total: 2 });
 const v = env.el('#view'), before = view();
 const rows = [...before.matchAll(/<tr [^>]*data-song="([^"]+)" data-ai="([^"]+)"/g)].map(([, sid, ai]) => {
  const line = { contains: () => false, innerHTML: 'plain' };
  return { dataset: { song: sid, ai }, line, querySelector: () => line };
 });
 const real = v.querySelectorAll;
 v.querySelectorAll = sel => sel === '.atable tr[data-ai]' ? rows : [];
 try { onBridge({ op: 'appleTrackArtists', payload: { tracks: [{ id: '9001', artist: '5765', artists: [{ id: '5765', name: 'Artist 1' }] }] } }); } finally { v.querySelectorAll = real; }
 assert.match(rows[0].line.innerHTML, /<button class="textlink"[^>]*data-id="5765"[^>]*>Artist 1<\/button>/);
 assert.equal(rows[1].line.innerHTML, 'plain');
 assert.equal(view(), before, 'the page is not drawn again');
 status('notInstalled');
});

// ---------- Hearts of songs that are only favorites at Apple ----------

const heartOf = n => { const m = new RegExp('data-like-key="apple:c' + n + '" aria-pressed="(true|false)" aria-label="([^"]*)"').exec(view()); return m && [m[1], m[2]]; };
const draw = () => renderView({ keepFocus: true });
/* The library with songs 1 to 3, of which Apple has 1 and 2 as favorites. Gives what goes to Apple. */
function libraryWithFavorites(open = openLikedLibrary) {
 resetFavorites();
 for (const k of Object.keys(store.appleLikes)) delete store.appleLikes[k];
 connectApple(BOTH);
 open();
 page(lastId('librarySongs'), 'librarySongs', [1, 2, 3].map((n, i) => songRow(n, { pos: i })), { total: 3 });
 const sent = [];
 let id = 9000;
 window.banana.appleLibraryWrite = window.banana.appleFavorite = p => { sent.push(p); return ++id; };
 const answer = (op, result) => onBridge({ op, payload: { request: id, result } });
 return { sent, unliked: r => answer('appleLibraryWrite', r), liked: r => answer('appleFavorite', r) };
}
const favorites = (ids, extra) => page(lastId('favorites'), 'favorites', ids.map((n, i) => songRow(n, { pos: i })), extra);
const sidOf = n => browse.colOf('librarySongs').items.find(it => it.track.identity.catalog === 'c' + n).sid;

test('both library lists read the favorites once and fill the hearts of those songs, and only when the list is known', () => {
 for (const open of [openLikedLibrary, () => openLibrary('songs')]) {
  libraryWithFavorites(open);
  assert.deepEqual(browses().map(b => b.view), ['librarySongs', 'favorites'], 'one read for the whole list');
  assert.deepEqual(heartOf(1), ['false', 'Like Song 1 in Banana and on Apple Music'], 'nothing is guessed before the answer');
  favorites([1, 2], { total: 2 });
  draw();
  assert.deepEqual(heartOf(1), ['true', 'Remove Song 1 from your Apple Music favorites']);
  assert.equal(heartOf(3)[0], 'false');
  assert.deepEqual(store.appleLikes, {}, 'showing it makes no like in Banana');
  browse.request(browse.colOf('favorites'), 'refresh');
  draw();
  assert.equal(heartOf(1)[0], 'true', 'the hearts stay while the list is read again');
  favorites([2], { total: 30, next_cursor: 'f1' });
  draw();
  assert.equal(heartOf(1)[0], 'true', 'song 1 may be on the next page');
  browse.request(browse.colOf('favorites'), 'more');
  page(lastId('favorites'), 'favorites', [songRow(3, { pos: 1 })], { more: true, total: 2 });
  draw();
  assert.deepEqual([1, 2, 3].map(n => heartOf(n)[0]), ['false', 'true', 'true']);
  browse.request(browse.colOf('favorites'), 'refresh');
  failed(lastId('favorites'), 'favorites', 'offline');
  draw();
  assert.deepEqual([1, 2, 3].map(n => heartOf(n)[0]), ['false', 'false', 'false'], 'a list that could not be read says nothing');
  status('notInstalled');
  assert.equal(AB.favorites, null);
 }
});

test('a click on a heart that only Apple filled removes that favorite, and any answer but yes fills it again', () => {
 const toastEl = env.el('#toast');
 for (const [result, filled, words, button] of [
  ['removed', 'false', /Removed from your Apple Music favorites/, /Undo/], ['refused', 'true', /stays in your favorites/, null],
  ['appleBusy', 'true', /Nothing was changed/, /Try again/], ['unconfirmed', 'true', /did not confirm/, /Try again/],
  ['notListed', 'true', /Remove it in Apple Music/, null], ['appleUnavailable', 'true', /Nothing was changed/, null]
 ]) {
  const apple = libraryWithFavorites();
  favorites([1, 2], { total: 2 });
  const sid = sidOf(1);
  assert.ok(songMenuItems(sid).some(i => i.label === 'Remove from Apple Music favorites'), 'the menu says what the click does');
  toggleLike(sid);
  assert.deepEqual(apple.sent, [{ action: 'unfavoriteSong', song: 'c1' }], 'the favorite, never the library');
  draw();
  assert.equal(heartOf(1)[0], 'false', 'empty at once');
  apple.unliked(result);
  draw();
  assert.equal(heartOf(1)[0], filled, result);
  assert.match(toastEl.innerHTML, words);
  if (button) assert.match(toastEl.innerHTML, button); else assert.doesNotMatch(toastEl.innerHTML, /<button/);
  assert.deepEqual(store.appleLikes, {});
  assert.equal(titlesOf(view()).length, 3, 'the song stays in the library list');
  if (result === 'removed') {
   toastEl._undo();
   assert.deepEqual(apple.sent.at(-1), { song: 'c1' });
   assert.ok(store.appleLikes.c1, 'Undo likes the song again in both places');
   apple.liked('added');
   assert.ok(AB.favorites.has('c1'));
  }
  resetFavorites();
  status('notInstalled');
 }
});

test('a request that cannot leave keeps the heart, and a song liked in both places is unliked in both', () => {
 const apple = libraryWithFavorites();
 favorites([1, 2], { total: 2 });
 const send = window.banana.appleLibraryWrite;
 window.banana.appleLibraryWrite = () => null;
 toggleLike(sidOf(2));
 draw();
 assert.equal(heartOf(2)[0], 'true');
 assert.match(env.el('#toast').innerHTML, /Nothing was changed/);
 window.banana.appleLibraryWrite = send;
 assert.ok(setLiked(sidOf(2), true));
 assert.ok(songMenuItems(sidOf(2)).some(i => i.label === 'Unlike song'));
 toggleLike(sidOf(2));
 assert.deepEqual(apple.sent.at(-1), { action: 'unfavoriteSong', song: 'c2' });
 assert.equal(store.appleLikes.c2, undefined);
 apple.unliked('removed');
 assert.equal(isAppleFavorite(song(sidOf(2))), false);
 resetFavorites();
 status('notInstalled');
});

test('an unlike that finds too many likes waiting leaves the heart of a favorite filled, as the next click removes the favorite', () => {
 const apple = libraryWithFavorites();
 favorites([1, 2], { total: 2 });
 const id = sidOf(1);
 setLiked(id, true);
 const attrs = { 'aria-pressed': 'true' }, real = document.querySelectorAll;
 const heart = { dataset: { id }, classList: { toggle() {}, add() {}, remove() {}, contains: () => false }, getAttribute: k => attrs[k] ?? null, setAttribute: (k, v) => { attrs[k] = v; } };
 document.querySelectorAll = sel => sel.startsWith('.heart[data-like-key') ? [heart] : [];
 const group = { left: Infinity, jobs: [], ids: [], session: '' };
 FAV.waiting = Array.from({ length: FAVORITES_WAITING }, (_, i) => ({ id: 'x' + i, catalog: 'x' + i, on: true, like: {}, group }));
 try {
  toggleLike(id);
  assert.equal(setLiked(id, false), false, 'the like in Banana is gone');
  assert.equal(attrs['aria-pressed'], 'true');
  assert.match(attrs['aria-label'], /^Remove /);
  assert.deepEqual(apple.sent, []);
 } finally { document.querySelectorAll = real; resetFavorites(); status('signedOut'); }
});

test('the players, the L key and the menu of the Favorites list go by the same rule as the library', () => {
 const apple = libraryWithFavorites();
 const pressed = html => /aria-pressed="(true|false)"/.exec(html)[1], s = song(sidOf(1));
 assert.equal(pressed(headHtml(s)), 'false', 'nothing is guessed before the favorites are known');
 favorites([1, 2], { total: 2 });
 assert.equal(pressed(headHtml(s)), 'true', 'full screen');
 assert.match(heartBtn(s.id, 'cardheart'), /aria-pressed="true" aria-label="Remove Song 1 from your Apple Music favorites"/);
 const was = S.cur;
 S.cur = { song: s.id, key: 1 };
 try { assert.equal(likeCurrentShortcut(), true); } finally { S.cur = was; }
 assert.deepEqual(apple.sent, [{ action: 'unfavoriteSong', song: 'c1' }]);
 assert.equal(pressed(headHtml(s)), 'false');
 apple.unliked('refused');
 assert.equal(pressed(headHtml(s)), 'true');
 openLiked('apple');
 const listed = browse.colOf('favorites').items.find(it => it.track.identity.catalog === 'c2').sid;
 assert.ok(songMenuItems(listed).some(i => i.label === 'Remove from Apple Music favorites'));
 toggleLike(listed);
 assert.deepEqual(apple.sent.at(-1), { action: 'unfavoriteSong', song: 'c2' });
 apple.unliked('removed');
 env.el('#toast')._undo();
 assert.deepEqual(apple.sent.at(-1), { song: 'c2' });
 resetFavorites();
 status('signedOut');
 assert.equal(AB.favorites, null);
 status('notInstalled');
});

test('an album the host names later becomes a link in its cell', () => {
 connectApple(BOTH);
 openLikedLibrary();
 page(lastId('librarySongs'), 'librarySongs', [songRow(1, { pos: 0, identity: { catalog: '9101' } })], { total: 1 });
 const v = env.el('#view');
 const rows = [...view().matchAll(/<tr [^>]*data-song="([^"]+)" data-ai="([^"]+)"/g)].map(([, sid, ai]) => {
  const line = { contains: () => false, innerHTML: 'plain' }, cell = { contains: () => false, innerHTML: 'plain' };
  return { dataset: { song: sid, ai }, cell, querySelector: sel => sel === '.ar' ? line : cell };
 });
 const real = v.querySelectorAll;
 v.querySelectorAll = sel => sel === '.atable tr[data-ai]' ? rows : [];
 const album = { provider: 'appleMusic', namespace: 'catalog', kind: 'album', id: 'd7' };
 try { onBridge({ op: 'appleTrackArtists', payload: { tracks: [{ id: '9101', artist: '5765', artists: [{ id: '5765', name: 'Artist 1' }], album }] } }); } finally { v.querySelectorAll = real; }
 assert.match(rows[0].cell.innerHTML, /data-act="appleAlbum"/);
 status('notInstalled');
});
