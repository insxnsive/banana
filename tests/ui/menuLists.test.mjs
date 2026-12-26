// The short right-click menus: what a row shows stays out of its menu, "Add to playlist" and "Don't recommend" open a second list
// in the same menu, and several selected songs share one menu.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { installEnv } from './env.mjs';

const env = installEnv();
globalThis.innerWidth = 1366; globalThis.innerHeight = 900;
const { Lib, S, store, loadLibrary } = await import('../../ui/js/state.js');
const { DEMO } = await import('../../ui/js/demo.js');
loadLibrary(DEMO);
const { songMenuItems } = await import('../../ui/js/actions.js');
const { openContextMenuFor } = await import('../../ui/js/rowMenus.js');
const { shownWhere } = await import('../../ui/js/menuRule.js');
const { playlistMenu } = await import('../../ui/js/batch.js');
const selection = await import('../../ui/js/selection.js');
const { closeMenu } = await import('../../ui/js/ui/menu.js');
const { icon } = await import('../../ui/js/ui/icons.js');
const { artHtml } = await import('../../ui/js/ui/art.js');
const { setRoute } = await import('../../ui/js/router.js');

const menu = env.el('#menu');
menu.offsetWidth = 208; menu.offsetHeight = 220;
menu.hidden = true;

/* main.js and its document listeners. */
const handlers = new Map(), realAdd = document.addEventListener, realQuery = document.querySelector;
document.addEventListener = (type, fn) => handlers.set(type, [...(handlers.get(type) || []), fn]);
document.querySelector = s => s === '.side' ? null : realQuery(s);
const saved = { ResizeObserver: globalThis.ResizeObserver, addEventListener: globalThis.addEventListener, setInterval: globalThis.setInterval, setTimeout: globalThis.setTimeout };
Object.assign(globalThis, { ResizeObserver: class { observe() {} }, addEventListener() {}, setInterval() {}, setTimeout() {} });
try { await import('../../ui/js/main.js'); }
finally { document.addEventListener = realAdd; document.querySelector = realQuery; Object.assign(globalThis, saved); }
const fire = (type, ev) => { const e = { preventDefault() {}, isTrusted: true, ...ev }; for (const fn of handlers.get(type) || []) fn(e); };

/* The buttons of the drawn menu, read again from its HTML after every redraw, with the focus kept by id. */
let drawn = '', buttons = [];
const menuButtons = () => {
 if (menu.innerHTML !== drawn) {
  drawn = menu.innerHTML;
  buttons = [...drawn.matchAll(/<button role="menuitem"([^>]*)data-mi="([^"]+)"[^>]*>([\s\S]*?)<\/button>/g)].map(([, attrs, mi, body]) => {
   const b = { dataset: { mi }, back: attrs.includes('mback'), text: /class="mi-t"[^>]*>([^<]*)</.exec(body)[1].replaceAll("&#39;", String.fromCharCode(39)), sub: attrs.includes('aria-haspopup'),
    closest: sel => sel === '#menu [data-mi]' || sel === '#menu' ? b : null, focus() { document.activeElement = b; }, click() { fire('click', { target: b }); } };
   return b;
  });
 }
 return buttons;
};
menu.querySelector = sel => {
 const wanted = /^\[data-mi="(.+)"\]$/.exec(sel);
 if (wanted) return menuButtons().find(b => b.dataset.mi === wanted[1]) || null;
 return sel === '[data-mi]' ? menuButtons()[0] || null : sel === '[data-mi]:not(.mback)' ? menuButtons().find(b => !b.back) || null : null;
};
const queryAll = document.querySelectorAll;
document.querySelectorAll = sel => sel === '#menu [data-mi]' ? menuButtons() : queryAll(sel);
const labels = () => menuButtons().map(b => b.text);
const ids = () => menuButtons().map(b => b.dataset.mi);
const press = key => fire('keydown', { target: document.activeElement, key });
const click = id => menuButtons().find(b => b.dataset.mi === id).click();

/* A drawn row: `shows` are the things in it that can be clicked, and `hidden` the ones the window has no room for. */
const LOOKS = { heart: '.heart', artist: '.textlink[data-route="artist"]', album: '[data-act="go"][data-route="album"]' };
function row(song, shows = [], hidden = [], place = '.tt tbody tr') {
 const el = { dataset: { song }, classList: { contains: () => false }, focus() {}, getAttribute: () => null, setAttribute() {},
  getBoundingClientRect: () => ({ left: 100, top: 100, right: 500, bottom: 140 }),
  closest: sel => sel === '[data-song]' || sel.split(', ').includes(place) ? el : null,
  querySelectorAll: sel => [...shows, ...hidden].filter(k => sel.split(', ').includes(LOOKS[k])).map(k => ({ getClientRects: () => hidden.includes(k) ? [] : [{}] })) };
 return el;
}
const menuOf = el => { closeMenu(); assert.equal(openContextMenuFor(el, { x: 120, y: 120 }), true); return ids(); };
const own = (id, title, songIds) => { const p = { id, title, source: 'banana', cover: ['orb', '#111111', '#222222', '#333333'], songIds }; store.playlists.push(p); loadLibrary(Lib.data); return p; };
const reset = () => { closeMenu(); store.playlists = []; store.blocked = []; store.likes.clear(); loadLibrary(DEMO); setRoute({ name: 'home' }); selection.clearSel(); };

test('Like, Go to artist and Go to album stay out only where the row shows them', () => {
 reset();
 const all = ['like', 'artist', 'album'], left = el => all.filter(id => menuOf(el).includes(id));
 assert.deepEqual(left(row('d101')), all, 'a row with none of them');
 assert.deepEqual(left(row('d101', ['heart', 'artist', 'album'])), []);
 assert.deepEqual(left(row('d101', ['heart'])), ['artist', 'album']);
 assert.deepEqual(left(row('d101', ['artist'])), ['like', 'album']);
 assert.deepEqual(left(row('d101', ['album'])), ['like', 'artist']);
 assert.deepEqual(left(row('d101', ['heart', 'artist'], ['album'])), ['album'], 'a narrow window hides the album column');
 // The page the item would open is already here.
 setRoute({ name: 'album', id: Lib.songs.get('d101').albumId });
 assert.deepEqual(left(row('d101')), ['like', 'artist']);
 setRoute({ name: 'artist', id: Lib.songs.get('d101').artistId });
 assert.deepEqual(left(row('d101')), ['like', 'album']);
});

test('the song list has its order, and More opens the same menu', () => {
 reset();
 own('local.pl.a', 'Road trip', ['d101', 'd102']);
 setRoute({ name: 'playlist', id: 'local.pl.a' });
 const el = row('d101', ['heart']);
 el.dataset.i = '0'; el.dataset.playlistIndex = '0';
 el.closest = (was => sel => sel === '.tt tbody tr' ? el : was(sel))(el.closest);
 assert.deepEqual(menuOf(el), ['next', 'queue', 'addTo', 'radio', 'album', 'artist', 'block', 'plremove', 'info', 'share']);
 assert.equal(menuButtons().find(b => b.dataset.mi === 'plremove').text, 'Remove from Road trip');
 assert.equal((menu.innerHTML.match(/role="separator"/g) || []).length, 2);
 const byRightClick = menu.innerHTML;
 closeMenu();
 const more = { ...row('d101'), closest: el.closest };
 assert.equal(openContextMenuFor(more, null, { btn: more, returnTo: more }), true);
 assert.equal(menu.innerHTML, byRightClick);
 reset();
});

test('the cover of the playing song goes with the title beside it', () => {
 const title = row('x', ['artist'], [], '#np .nptitle');
 const cover = { closest: sel => sel === '#np .bigart' ? cover : null, querySelectorAll: () => [] };
 const all = document.querySelectorAll;
 document.querySelectorAll = sel => sel === '#np .nptitle' ? [title] : all(sel);
 try { assert.deepEqual(shownWhere(cover), { heart: false, artist: true, album: false }); }
 finally { document.querySelectorAll = all; }
 assert.deepEqual(shownWhere(null), { heart: false, artist: false, album: false });
});

test('Add to playlist opens its own list in the same menu, and the back line, Esc and the arrow keys return to it', () => {
 reset();
 own('local.pl.a', 'Road trip', []); own('local.pl.b', 'Rain', []);
 const first = menuOf(row('d101'));
 const addTo = () => menuButtons().find(b => b.dataset.mi === 'addTo');
 assert.equal(addTo().sub, true, 'the line says it opens a list');
 for (const [there, away] of [
  [() => addTo().click(), () => menuButtons()[0].click()],
  [() => { addTo().focus(); press('Enter'); }, () => press('Escape')],
  [() => { addTo().focus(); press('ArrowRight'); }, () => press('ArrowLeft')]
 ]) {
  there();
  assert.equal(menu.hidden, false, 'the menu stays open');
  assert.deepEqual(labels(), ['Add to playlist', 'New playlist', 'Road trip', 'Rain']);
  assert.equal(menuButtons()[0].back, true, 'the way back is on top');
  assert.equal(document.activeElement.text, 'New playlist', 'the first choice has the focus');
  press('ArrowUp');
  assert.equal(document.activeElement.back, true, 'the keyboard reaches the back line');
  away();
  assert.deepEqual(ids(), first);
  assert.equal(document.activeElement.dataset.mi, 'addTo', 'the focus is where it was');
 }
 // An ordinary item has no list, and Esc on the first list closes the menu.
 menuButtons()[0].focus(); press('ArrowRight'); press('ArrowLeft');
 assert.deepEqual(ids(), first);
 press('Escape');
 assert.equal(menu.hidden, true);
 // A choice runs and closes.
 menuOf(row('d101')); click('addTo'); click('pl:local.pl.a');
 assert.equal(menu.hidden, true);
 assert.deepEqual(store.playlists[0].songIds, ['d101']);
 menuOf(row('d102')); click('addTo'); click('plNew');
 assert.equal(store.playlists.length, 3);
 assert.deepEqual(store.playlists[2].songIds, ['d102']);
 reset();
 // Without a playlist yet, a new one is still a choice.
 menuOf(row('d101')); click('addTo');
 assert.deepEqual(labels(), ['Add to playlist', 'New playlist']);
 reset();
});

test('Don\'t recommend asks what, and offers the way back once it is chosen', () => {
 reset();
 menuOf(row('d101')); click('block');
 assert.deepEqual(labels(), ['Don\'t recommend', 'This song', 'This artist']);
 click('blockSong');
 assert.equal(menu.hidden, true);
 assert.equal(store.blocked.length, 1);
 menuOf(row('d101')); click('block');
 assert.deepEqual(labels(), ['Don\'t recommend', 'Recommend this song again', 'This artist']);
 click('unblockSong');
 assert.equal(store.blocked.length, 0);
 reset();
});

test('the queue, a playlist, a song and an artist each have their own icon', () => {
 reset();
 own('local.pl.a', 'Road trip', []);
 const items = songMenuItems('d101'), of = id => items.find(i => i.id === id);
 assert.notEqual(of('addTo').icon, of('queue').icon);
 assert.deepEqual(of('block').sub.items.map(i => i.icon), [icon('note'), icon('artist')]);
 for (const i of [...items, ...of('addTo').sub.items, ...of('block').sub.items]) if (i !== '-') assert.doesNotMatch(i.icon, /undefined/, i.id);
 reset();
});

test('a song only Up next knows is not offered to a playlist', () => {
 reset();
 Lib.songs.set('x.queue', { id: 'x.queue', title: 'Passing', artistName: 'Someone', transient: true, identity: {} });
 assert.ok(!songMenuItems('x.queue').some(i => i.id === 'addTo'));
 Lib.songs.delete('x.queue');
});

/* Page rows a selection can hold. */
const pageOf = songs => {
 const rows = songs.map((song, i) => { const r = row(song); r.dataset.i = String(i); r.classList = { toggle() {}, add() {}, remove() {}, contains: () => false }; r.removeAttribute = () => {}; r.querySelector = () => null;
  r.closest = sel => sel === '[data-song]' || sel === selection.ROW + ', ' + selection.QUEUE_ROW || sel === '.tt tbody tr' ? r : null; return r; });
 env.el('#view').querySelectorAll = sel => /data-song/.test(sel) ? rows : [];
 return rows;
};

test('a right-click on one of several selected songs acts on all of them, elsewhere on that song', () => {
 reset();
 const p = own('local.pl.a', 'Road trip', ['d101', 'd102', 'd103', 'd104']);
 setRoute({ name: 'playlist', id: p.id });
 const rows = pageOf(p.songIds);
 rows.forEach((r, i) => { r.dataset.playlistIndex = String(i); });
 selection.afterRender({ name: 'playlist', id: p.id });
 selection.selectRow(rows[0]);
 menuOf(rows[0]);
 assert.ok(ids().includes('info'), 'one selected song has its own menu');
 selection.selectRow(rows[2], { ctrl: true });
 menuOf(rows[1]);
 assert.ok(ids().includes('info'), 'a song outside the selection has its own menu');
 menuOf(rows[2]);
 assert.match(menu.innerHTML, /^<div class="mh" id="menuTitle">2 songs<\/div>/);
 assert.deepEqual(ids(), ['next', 'queue', 'addTo', 'remove']);
 assert.equal(menuButtons().at(-1).text, 'Remove from Road trip');
 env.take();
 click('next');
 assert.deepEqual(env.take().filter(([op]) => op === 'playNext').map(([, x]) => x.track.identity.catalog).sort(), ['d101', 'd103']);
 menuOf(rows[0]); click('queue');
 assert.deepEqual(env.take().filter(([op]) => op === 'addToEnd').map(([, x]) => x.track.identity.catalog), ['d101', 'd103']);
 const q = own('local.pl.b', 'Rain', []);
 menuOf(rows[0]); click('addTo');
 assert.deepEqual(labels(), ['Add to playlist', 'New playlist', 'Road trip', 'Rain']);
 press('Escape');
 assert.match(menu.innerHTML, /2 songs/, 'back at the songs');
 click('addTo'); click('pl:' + q.id);
 assert.deepEqual(store.playlists.find(x => x.id === q.id).songIds, ['d101', 'd103']);
 menuOf(rows[0]); click('remove');
 assert.deepEqual(store.playlists.find(x => x.id === p.id).songIds, ['d102', 'd104']);
 env.el('#view').querySelectorAll = () => [];
 reset();
});

test('several songs in Up next leave it together, and an item says how many songs it takes', () => {
 reset();
 S.up = [{ key: 1, song: 'd101' }, { key: 2, song: 'd102', unavailable: 'fileMissing' }, { key: 3, song: 'd103' }];
 const button = { dataset: { act: 'rowMore', key: '1' } };
 const el = { dataset: { song: 'd101' }, querySelector: () => button, closest: sel => sel.includes('.uprow') ? el : null };
 selection.selectEvery(true);
 menuOf(el);
 assert.match(menu.innerHTML, />3 songs</);
 assert.deepEqual(labels(), ['Play next (2 songs)', 'Add to queue (2 songs)', 'Add to playlist', 'Remove from queue']);
 env.take();
 click('remove');
 assert.ok(env.take().some(([op]) => op === 'removeMany'));
 S.up = [];
 reset();
});

test('the bar and the menu name the same playlists', () => {
 reset();
 own('local.pl.a', 'Road trip', []);
 const rows = pageOf(['d101', 'd102']);
 setRoute({ name: 'library', source: 'pc' });
 selection.afterRender({ name: 'library', source: 'pc' });
 selection.selectEvery();
 menuOf(rows[0]); click('addTo');
 const inMenu = labels().slice(1);
 closeMenu();
 playlistMenu(rows[0]);
 assert.deepEqual(labels(), inMenu);
 env.el('#view').querySelectorAll = () => [];
 reset();
});

/* The ids of the lines in the drawn menu that carry the check of a playlist that already holds the song. */
const held = () => [...menu.innerHTML.matchAll(/<button[^>]*data-mi="([^"]+)">((?:(?!<\/button>)[\s\S])*)<\/button>/g)].filter(m => m[2].includes('class="tick held"')).map(m => m[1]);

test('Add to playlist checks each playlist that already holds the song, and a click does what it did before', () => {
 reset();
 own('local.pl.a', 'Road trip', ['d101', 'd102']); own('local.pl.b', 'Rain', ['d102']);
 menuOf(row('d101')); click('addTo');
 assert.deepEqual(held(), ['pl:local.pl.a']);
 assert.match(menu.innerHTML, />Road trip<\/span><span class="sr">, already added<\/span>/, 'said, not only drawn');
 menuOf(row('d102')); click('addTo');
 assert.deepEqual(held(), ['pl:local.pl.a', 'pl:local.pl.b']);
 menuOf(row('d103')); click('addTo');
 assert.deepEqual(held(), []);
 menuOf(row('d101')); click('addTo'); click('pl:local.pl.a');
 assert.deepEqual(store.playlists[0].songIds, ['d101', 'd102', 'd101']);
 reset();
});

test('with several songs a playlist is checked only when it holds all of them', () => {
 reset();
 own('local.pl.a', 'Road trip', ['d101', 'd102']); own('local.pl.b', 'Rain', ['d101']);
 const rows = pageOf(['d101', 'd102']);
 setRoute({ name: 'library', source: 'pc' });
 selection.afterRender({ name: 'library', source: 'pc' });
 selection.selectEvery();
 menuOf(rows[0]); click('addTo');
 assert.deepEqual(held(), ['pl:local.pl.a']);
 closeMenu();
 playlistMenu(rows[0]);
 assert.deepEqual(held(), ['pl:local.pl.a'], 'the list of the bar too');
 env.el('#view').querySelectorAll = () => [];
 reset();
});

test('each playlist in the list has the cover its sidebar row has, and New playlist keeps its icon', () => {
 reset();
 const a = own('local.pl.a', 'Road trip', []);
 menuOf(row('d101')); click('addTo');
 const line = id => new RegExp('data-mi="' + id + '"><span class="mi-ic">([\\s\\S]*?)</span><span class="mi-t"').exec(menu.innerHTML)[1];
 assert.equal(line('pl:local.pl.a'), artHtml({ cover: a.cover }, '', { tint: false }));
 assert.equal(line('plNew'), icon('plus'));
 reset();
});

test('an open menu lies over the message at the bottom', () => {
 const css = name => readFileSync(new URL('../../ui/styles/' + name, import.meta.url), 'utf8');
 const z = (sheet, rule) => Number(new RegExp('^\\' + rule + '\\{[^}]*z-index:(\\d+)', 'm').exec(css(sheet))[1]);
 assert.ok(z('controls.css', '.menu') > z('artist.css', '.toast'));
});

test('a closed menu keeps nothing of what it was opened on', () => {
 reset();
 const kept = () => [menu._first, menu._items, menu._sub, menu._onPick].filter(Boolean).length;
 menuOf(row('d101')); click('addTo');
 assert.equal(kept(), 4, 'the second list is open');
 closeMenu();
 assert.equal(menu.hidden, true);
 assert.equal(kept(), 0);
 // An item that is picked still does its work: the menu closes first.
 own('local.pl.a', 'Road trip', []);
 menuOf(row('d101')); click('addTo'); click('pl:local.pl.a');
 assert.deepEqual(store.playlists[0].songIds, ['d101']);
 assert.equal(kept(), 0);
 reset();
});
