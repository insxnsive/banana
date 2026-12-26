import {test} from 'node:test';
import assert from 'node:assert/strict';
import {installEnv, localId, localLibrary} from './env.mjs';

const env = installEnv();
globalThis.requestAnimationFrame = f => { f(); return 1; };
const {loadLibrary, store} = await import('../../ui/js/state.js');
const {measureShelves, watchScale} = await import('../../ui/js/views/index.js');
const {BROKEN_MS, markArtBroken, artArrived, artBroken, artHtml, avatarSrc, coverTint, fileCover, loadWholeCover, tintCache} = await import('../../ui/js/ui/art.js');
const {onArtError} = await import('../../ui/js/ui/artRegistry.js');
const {bigCoverArt, coverArt} = await import('../../ui/js/player/cover.js');
const {upRowHtml} = await import('../../ui/js/player/nowplaying.js');
const {viewAlbum} = await import('../../ui/js/views/album.js');
const {albumCard, artistCircle, measureCols, songCard, trackTable} = await import('../../ui/js/views/shared.js');

const HEX = 'ab'.repeat(16), JPG = '/art/' + HEX + '.jpg', SMALL = '/art/' + HEX + '.small.jpg';
const lib = localLibrary([{id: 'al.covers', size: 3}]);
lib.albums[0].art = lib.artists[0].photo = JPG;
loadLibrary(lib);
const [album] = lib.albums, [artist] = lib.artists, [first, second] = lib.songs;
const offered = html => [...html.matchAll(/<img [^>]*>/g)].map(([img]) => /srcset="([^"]*)"/.exec(img)?.[1]);
const screen = (scale, zoom = 100) => { globalThis.devicePixelRatio = scale; store.settings.zoom = zoom; };
// `width` is what the cards share, without the page's own margins.
const page = width => { env.el('#view').clientWidth = width + 80; measureCols(); };

test('a cover that failed is tried again by the first drawing after a minute', t => {
 t.mock.timers.enable({apis: ['Date'], now: 1000});
 const path = '/art/' + 'cd'.repeat(16) + '.jpg', draws = () => artHtml({art: path}).includes(path);
 assert.ok(draws());
 assert.equal(markArtBroken(path), true);
 assert.equal(markArtBroken(path), false);
 t.mock.timers.tick(BROKEN_MS - 1);
 assert.ok(!draws() && artBroken(path));
 t.mock.timers.tick(1);
 assert.ok(draws());
 assert.equal(markArtBroken(path), true, 'the next failure counts for another minute');
 assert.ok(!draws());
 artArrived(path);
 assert.ok(draws());
});

test('a cover from your files loads its small copy where that is as sharp as the whole picture', () => {
 screen(1);
 assert.equal(artHtml(fileCover(album), '', {px: 44}), '<span class="art "><img alt="" src="' + JPG + '" data-tint-src srcset="' + SMALL + '"></span>');
 assert.deepEqual(offered(artHtml(fileCover({cover: album.cover, art: '/art/' + HEX + '.png'}), '', {px: 44})), ['/art/' + HEX + '.small.png']);
 for (const [px, scale, zoom, fits] of [
  [44, 1, 100, true], [44, 3, 120, true], [240, 1, 100, true], [241, 1, 100, false], [192, 1.25, 100, true],
  [192, 1.25, 110, false], [192, 1.5, 100, false], [140, 1.5, 100, true], [140, 2, 100, false], [undefined, 1, 100, false]
 ]) {
  screen(scale, zoom);
  assert.deepEqual(offered(artHtml(fileCover(album), '', {px})), [fits ? SMALL : undefined], px + ' px at ' + scale + ' and ' + zoom + ' %');
 }
 screen(1);
 // The host has none for a picture that came from a service, and a placeholder is no picture.
 assert.deepEqual(offered(artHtml({cover: album.cover, art: JPG}, '', {px: 44})), [undefined]);
 assert.deepEqual(offered(artHtml(fileCover({cover: album.cover}), '', {px: 44})), []);
});

test('rows, cards and artists load the small copy, large covers and the next song the whole picture', () => {
 screen(1); page(960);
 const row = trackTable([first.id], {key: 'covers', ids: [], src: null});
 for (const html of [row, songCard(first.id), albumCard(album, ''), artistCircle(artist), upRowHtml({song: second.id, key: '2'}, 1, [])]) assert.deepEqual(offered(html), [SMALL], html);
 for (const html of [viewAlbum(album.id), coverArt(first), bigCoverArt(first, 'bigart'), artHtml(avatarSrc(artist), 'avatar'), upRowHtml({song: first.id, key: '1'}, 0, [])]) assert.deepEqual(new Set(offered(html)), new Set([undefined]), html);
 // In a wide window the cards outgrow the small copy, the rows don't.
 page(2400);
 assert.deepEqual([albumCard(album, ''), songCard(first.id), row].map(html => offered(html)[0]), [undefined, undefined, SMALL]);
});

test('the page is drawn again when its cards need the other picture', () => {
 const view = env.el('#view');
 screen(1); page(960); measureShelves();
 const drawn = () => { view.innerHTML = 'as before'; measureShelves(); return view.innerHTML !== 'as before'; };
 assert.equal(drawn(), false);
 screen(2); assert.equal(drawn(), true, 'another screen');
 assert.equal(drawn(), false);
 screen(1); drawn();
 page(6 * 235 + 100); assert.equal(drawn(), true, 'other columns');
 page(6 * 245 + 100); assert.equal(drawn(), true, 'the same columns, but wider cards');
 page(6 * 248 + 100); assert.equal(drawn(), false);
 // The browser only says that the scale is not the one asked about any more, so the next one is asked about each time.
 page(960); measureShelves(); watchScale();
 for (const [from, to] of [[1, 1.5], [1.5, 2]]) {
  view.innerHTML = 'as before';
  screen(to); env.os.set('(resolution: ' + from + 'dppx)', false);
  assert.notEqual(view.innerHTML, 'as before', from + ' to ' + to);
 }
 screen(1);
});

test('when a small copy fails, the whole picture loads in its place', () => {
 const img = {tagName: 'IMG', srcset: SMALL, classList: {contains: () => false}, closest: s => s.includes('.art') || s.includes('#view') ? {} : null, getAttribute: () => JPG, removeAttribute(name) { delete this[name]; }};
 onArtError({target: img});
 assert.equal(img.srcset, undefined);
 assert.equal(artBroken(JPG), false);
 onArtError({target: img});
 assert.equal(artBroken(JPG), true);
 artArrived(JPG);
});

test('a press loads the whole picture of a cover that is drawn small', () => {
 const loaded = [];
 globalThis.Image = class { set src(url) { loaded.push(url); } };
 const row = small => ({closest: s => s.includes('[data-song]') ? {querySelector: s => small && s === 'img[srcset]' ? {getAttribute: () => JPG} : null} : null});
 loadWholeCover({type: 'pointerdown', target: row(true)});
 loadWholeCover({type: 'keydown', key: 'Enter', target: row(true)});
 assert.deepEqual(loaded, [JPG, JPG]);
 loadWholeCover({type: 'keydown', key: 'ArrowDown', target: row(true)});
 loadWholeCover({type: 'pointerdown', target: row(false)});
 loadWholeCover({type: 'pointerdown', target: {closest: () => null}});
 loadWholeCover({type: 'pointerdown', target: null});
 assert.equal(loaded.length, 2);
});

test('a cover gives its color from the small copy a row has loaded, and keeps it for the whole picture', () => {
 screen(1);
 const tag = /<img [^>]*>/.exec(trackTable([first.id], {key: 'covers', ids: [], src: null}))[0];
 const attribute = name => new RegExp(' ' + name + '="([^"]*)"').exec(tag)?.[1] ?? null;
 // As the browser has it: found by its `src`, drawn from the only picture its `srcset` offers.
 const row = {complete: true, naturalWidth: 853, currentSrc: attribute('srcset'), getAttribute: attribute}, read = [];
 const {querySelectorAll, createElement} = document;
 document.querySelectorAll = selector => selector === 'img[src="' + attribute('src') + '"]' ? [row] : [];
 document.createElement = () => ({getContext: () => ({drawImage: img => read.push(img.currentSrc), getImageData: () => ({data: Uint8ClampedArray.from({length: 24 * 24 * 4}, (_, i) => [200, 80, 40, 255][i % 4])})})});
 assert.equal(coverTint(fileCover(album)), 'rgb(200,80,40)');
 assert.deepEqual(read, [SMALL]);
 // The album's page asks with the same address and reads nothing again.
 document.querySelectorAll = () => [];
 assert.equal(coverTint({art: JPG}), 'rgb(200,80,40)');
 assert.deepEqual([...tintCache.keys()], [JPG]);
 Object.assign(document, {querySelectorAll, createElement});
});
