// SoundCloud on Home: off until the listener shows it, one request at a time, and kept in memory only.
import test from 'node:test';
import assert from 'node:assert/strict';
import {installEnv} from './env.mjs';

const env = installEnv();
const {onBridge} = await import('../../ui/js/host.js');
const {pickAddonMore, resetAddons} = await import('../../ui/js/addons.js');
const {SCH, retryScHome, scHomeDraw, viewScShelf} = await import('../../ui/js/views/scHome.js');
const {playHomeRow} = await import('../../ui/js/scPlay.js');
const {cancelRun, resetLink} = await import('../../ui/js/soundcloud.js');
const {markPlaying} = await import('../../ui/js/player/nowplaying.js');
const {Lib, S} = await import('../../ui/js/state.js');
const {addHomeService, homeServiceSections} = await import('../../ui/js/views/homeServices.js');
const {setRoute} = await import('../../ui/js/router.js');
const {measureCols} = await import('../../ui/js/views/shared.js');
env.el('#view').clientWidth = 1340;
measureCols();

let nextRequest = 0;
const bridge = globalThis.window.banana;
const addon = (extra = {}) => ({
 id: 'soundcloud-web', name: 'SoundCloud (unofficial)', version: '0.5.0', kind: 'provider', source: 'soundcloud', official: true,
 capabilities: ['search', 'resolve', 'browse', 'account', 'home'], disclaimer: 'Unofficial.', state: 'on',
 account: {state: 'signedOut'}, ...extra
});
const settings = (soundcloudHome, soundcloudHomeHidden = false) => onBridge({op: 'settings', payload: {mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: {state: 'idle', songs: 0, skipped: {}}, soundcloudHome, soundcloudHomeHidden}});
const asked = () => env.take().filter(([op]) => op === 'providerHome').map(([, p]) => p.shelf);
const section = () => homeServiceSections().find(s => s.id === 'soundcloud')?.html || '';
const tick = () => new Promise(resolve => setTimeout(resolve, 0));
const track = n => ({identity: {soundCloud: 'https://soundcloud.com/someone/song-' + n}, title: 'Song ' + n, artist: 'Someone', album: '', durationMs: 180000});
const answer = (shelf, extra = {}) => onBridge({op: 'providerHome', payload: {source: 'soundcloud', query_id: nextRequest, shelf, failed: false, ...extra}});

function start(chosen, hidden = false, list = [addon()]) {
 setRoute({name: 'home'});
 resetAddons();
 onBridge({op: 'library', payload: {local: true, artists: [], albums: [], songs: [], playlists: []}});
 bridge.providerHome = p => { env.calls.push(['providerHome', p]); return ++nextRequest; };
 settings(chosen, hidden);
 onBridge({op: 'addons', payload: {addons: list}});
 env.take();
}

test('while it is off Home offers one button and asks SoundCloud nothing', async () => {
 start(false);
 const html = section();
 assert.match(html, /data-act="scHomeShow"/);
 assert.match(html, /data-act="scHomeHide"/);
 await tick();
 assert.deepEqual(asked(), []);
 start(false, true);
 assert.equal(section(), '', 'a button that was put away stays away');
});

test('an add-on without Home shelves shows nothing', () => {
 start(true, false, [addon({capabilities: ['search', 'browse', 'account']})]);
 assert.equal(section(), '');
});

test('signed out, the public shelves are asked for one after another and an empty one is left out', async () => {
 start(true);
 assert.match(section(), /Loading from SoundCloud/);
 await tick();
 assert.deepEqual(asked(), ['trending']);
 answer('trending', {tracks: [track(1), track(2)]});
 assert.match(section(), />Trending</);
 await tick();
 assert.deepEqual(asked(), ['picks']);
 answer('picks', {rows: [{title: 'Artists to watch', collections: []}]});
 const html = section();
 await tick();
 assert.deepEqual(asked(), [], 'no account shelf without an account');
 assert.doesNotMatch(html, /Artists to watch|Recently played/);
});

test('a refusal for asking too often stops the rest', async () => {
 start(true);
 section();
 await tick();
 assert.deepEqual(asked(), ['trending']);
 answer('trending', {failed: true, problem: 'rateLimited'});
 assert.match(section(), /Could not load SoundCloud\./);
 await tick();
 assert.deepEqual(asked(), []);
});

test('shelves that came before a refusal stay, and Try again reads the missing ones', async () => {
 start(true);
 section();
 await tick();
 answer('trending', {tracks: [track(1)]});
 assert.doesNotMatch(section(), /scHomeRetry/);
 await tick();
 answer('picks', {failed: true, problem: 'rateLimited'});
 env.take();
 const html = section();
 assert.match(html, /Song 1/);
 assert.match(html, /Could not load the rest of SoundCloud\.[\s\S]*data-act="scHomeRetry"/);
 await tick();
 assert.deepEqual(asked(), [], 'nothing is asked for before the press');
 retryScHome();
 assert.doesNotMatch(section(), /scHomeRetry/);
 await tick();
 assert.deepEqual(asked(), ['picks']);
});

test('a shelf that failed for an ordinary reason offers Try again, and a settled answer does not', async () => {
 start(true);
 section();
 await tick();
 answer('trending', {tracks: [track(1)]});
 await tick();
 answer('picks', {failed: true, problem: 'timedOut'});
 env.take();
 await tick();
 assert.match(section(), /Song 1[\s\S]*Could not load the rest of SoundCloud\.[\s\S]*data-act="scHomeRetry"/);
 retryScHome();
 await tick();
 assert.deepEqual(asked(), ['picks'], 'Try again asks for the failed shelf');
 answer('picks', {failed: true, problem: 'notFound'});
 await tick();
 assert.doesNotMatch(section(), /scHomeRetry/, 'nothing there is not a failure to try again');
});

test('an add-on without artist pages is not asked for one again and again', async () => {
 start(true, false, [addon({capabilities: ['search', 'account', 'home']})]);
 SCH.played = 'https://soundcloud.com/someone';
 section();
 await tick();
 answer('trending', {tracks: [track(1)]});
 section();
 await tick();
 answer('picks', {rows: []});
 let draws = 0;
 addHomeService('soundcloud', () => { if (++draws > 20) throw new Error('drawn without an end'); return scHomeDraw(); });
 try { section(); await tick(); } finally { addHomeService('soundcloud', scHomeDraw); }
 assert.ok(draws <= 2, 'drawn ' + draws + ' times');
});

// The add-on's account check, seen from what is on screen: nothing here draws Home by hand.
const onScreen = () => env.el('#view').innerHTML;
const report = list => onBridge({op: 'addons', payload: {addons: list}});
const checking = () => addon({account: {state: 'checking'}});
const LOADING = /Loading from SoundCloud/;

test('a check that ends signed out before Home is drawn leaves no loading line waiting', async () => {
 start(true, false, [checking()]);
 setRoute({name: 'liked'});
 report([addon()]);
 setRoute({name: 'home'});
 section();
 await tick();
 assert.deepEqual(asked(), ['trending']);
 answer('trending', {tracks: [track(1)]});
 assert.match(onScreen(), /Song 1/);
});

for (const [how, after] of [
 ['signed out', addon()],
 ['with a kept sign-in that could not be checked', addon({account: {state: 'signedOut', problem: 'sessionRestoreFailed'}})],
 ['on the way to a sign-in', addon({account: {state: 'signingIn', window: true}})]
]) {
 test('Home leaves the loading line when the check ends ' + how, async () => {
  start(true, false, [checking()]);
  assert.match(onScreen(), LOADING);
  await tick();
  assert.deepEqual(asked(), [], 'nothing is asked before the check ends');
  report([after]);
  await tick();
  assert.deepEqual(asked(), ['trending'], 'Home reads the public shelves without another page being opened');
  answer('trending', {tracks: [track(1)]});
  assert.match(onScreen(), /Song 1/);
  assert.doesNotMatch(onScreen(), LOADING);
 });
}

test('an add-on that stops during the check takes the loading line with it', () => {
 start(true, false, [checking()]);
 assert.match(onScreen(), LOADING);
 report([addon({state: 'failed', account: undefined})]);
 assert.doesNotMatch(onScreen(), LOADING);
});

test('a later check keeps the shelves on screen, and Home is not drawn again for it', async () => {
 start(true);
 section();
 await tick();
 answer('trending', {tracks: [track(1)]});
 await tick();
 answer('picks', {rows: []});
 env.take();
 env.el('#view').innerHTML = 'untouched';
 report([checking()]);
 report([addon()]);
 report([addon()]);
 assert.equal(onScreen(), 'untouched');
 report([checking()]);
 assert.match(section(), /Song 1/, 'Home drawn during the check still has them');
 assert.doesNotMatch(section(), LOADING);
 await tick();
 assert.deepEqual(asked(), []);
});

test('a check that never ends gives way to the public shelves', async t => {
 t.mock.timers.enable({apis: ['setTimeout']});
 start(true, false, [checking()]);
 assert.match(onScreen(), LOADING);
 t.mock.timers.tick(34000);
 await Promise.resolve();
 assert.deepEqual(asked(), [], 'the host still has time to end the check');
 t.mock.timers.tick(1000);
 await Promise.resolve();
 assert.deepEqual(asked(), ['trending']);
 answer('trending', {tracks: [track(1)]});
 assert.match(onScreen(), /Song 1/);
 assert.doesNotMatch(onScreen(), LOADING);
});

test('turning it off from the row menu drops the answers at once', async () => {
 start(true);
 section();
 await tick();
 answer('trending', {tracks: [track(1)]});
 env.take();
 assert.ok(pickAddonMore('soundcloud-web', 'soundcloudHome'));
 assert.deepEqual(env.take().filter(([op]) => op === 'setSetting').map(([, p]) => p), [{key: 'soundcloudHome', value: false}]);
 settings(false);
 assert.equal(SCH.shelves.size, 0);
 assert.doesNotMatch(section(), /Song 1/);
});

const linkOf = n => track(n).identity.soundCloud;
const sentLists = () => env.take().filter(([op]) => /^(startList|extendList|addSoundCloudLink|providerHome|providerLibrary)$/.test(op));
async function trending(n) {
 start(true);
 section();
 await tick();
 answer('trending', {tracks: n});
 section();
 // The next shelf goes out by itself; it has nothing to do with a click.
 await tick();
 env.take();
 resetLink(); cancelRun();
}

test('a clicked song plays on through the rest of its row, with nothing more asked of SoundCloud', async () => {
 await trending([1, 2, 3, 4, 2].map(track));
 assert.match(section(), new RegExp('data-act="scHomePlay" data-row="trending" data-link="' + linkOf(2) + '"'));
 playHomeRow('trending', linkOf(2));
 const [first, earlier, ...more] = sentLists();
 assert.equal(first[0], 'startList');
 assert.equal(first[1].source.title, 'Trending');
 assert.equal(first[1].picked, true);
 assert.deepEqual(first[1].tracks.map(t => t.identity.soundCloud), [2, 3, 4].map(linkOf), 'the clicked song, then the rest in order, each once');
 assert.equal(earlier[0], 'extendList');
 assert.equal(earlier[1].earlier, true, 'the songs before it wait for the second round of Repeat all');
 assert.deepEqual(earlier[1].tracks.map(t => t.identity.soundCloud), [linkOf(1)]);
 assert.deepEqual(more, []);
});

test('with Shuffle on the songs before the clicked one are mixed in, and a row that is gone plays the song alone', async () => {
 await trending([1, 2, 3].map(track));
 const was = S.shuffle;
 S.shuffle = true;
 try { playHomeRow('trending', linkOf(2)); } finally { S.shuffle = was; }
 const lists = sentLists();
 assert.equal(lists.length, 1);
 assert.deepEqual(lists[0][1].tracks.map(t => t.identity.soundCloud), [2, 3, 1].map(linkOf));
 globalThis.window.banana.addSoundCloudLink = p => { env.calls.push(['addSoundCloudLink', p]); return 1; };
 SCH.shelves.clear();
 playHomeRow('trending', linkOf(2));
 assert.deepEqual(sentLists(), [['addSoundCloudLink', {permalink: linkOf(2), placement: 'now'}]]);
 resetLink();
});

test('See all plays on through its whole list and has no Album column, also when one song has an album', async () => {
 await trending([track(1), {...track(2), album: 'One Album'}, track(3)]);
 setRoute({name: 'scShelf', id: 'trending'});
 const html = viewScShelf('trending');
 assert.doesNotMatch(html, /Album|findAlbum/);
 assert.match(html, /class="findRows full noalbum"/);
 assert.equal([...html.matchAll(/data-act="scHomePlay" data-row="trending"/g)].length, 6, 'the number and the title of each row');
 assert.doesNotMatch(html, /scBrowsePlay/);
 playHomeRow('trending', linkOf(1));
 const lists = sentLists();
 assert.equal(lists.length, 1);
 assert.deepEqual(lists[0][1].tracks.map(t => t.identity.soundCloud), [1, 2, 3].map(linkOf));
});

test('the row of the song that plays is marked on SoundCloud\'s own lists', async () => {
 await trending([1, 2].map(track));
 section();
 const row = n => { const r = {dataset: {song: 'sc.browse.' + linkOf(n)}, on: null, classList: {toggle: (_, on) => { r.on = on; }}}; return r; };
 const rows = [row(1), row(2)], all = document.querySelectorAll, cur = S.cur;
 Lib.songs.set('sc.77', {id: 'sc.77', sc: {link: linkOf(2)}});
 S.cur = {key: 77, song: 'sc.77'};
 document.querySelectorAll = q => q === '[data-song]' ? rows : [];
 try { markPlaying(); } finally { document.querySelectorAll = all; S.cur = cur; Lib.songs.delete('sc.77'); }
 assert.deepEqual(rows.map(r => r.on), [false, true]);
});
