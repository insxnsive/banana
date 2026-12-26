// The first setup of Home (views/connectMusic.js): a folder, Apple Music and the add-ons are a free choice. Whoever had a service
// keeps that service's own section with its logo.
import test from 'node:test';
import assert from 'node:assert/strict';
import {installEnv, localLibrary} from './env.mjs';

const env = installEnv();
const {onBridge} = await import('../../ui/js/host.js');
const {resetAddons} = await import('../../ui/js/addons.js');
const {listenerDocument, store} = await import('../../ui/js/state.js');
const {viewHome} = await import('../../ui/js/views/home.js');
const {viewLibrary, viewLiked} = await import('../../ui/js/views/library.js');
const {serviceSectionHtml} = await import('../../ui/js/views/homeServices.js');
const {selectSource, viewSearch} = await import('../../ui/js/views/search.js');
const {setRoute} = await import('../../ui/js/router.js');
const {measureCols} = await import('../../ui/js/views/shared.js');
env.el('#view').clientWidth = 1340;
measureCols();

const addon = (over = {}) => ({
 id: 'spotify-librespot', name: 'Spotify (unofficial)', version: '0.1.1', kind: 'provider', source: 'spotify', official: true,
 capabilities: ['search', 'resolve', 'browse', 'account', 'play'], disclaimer: 'Unofficial.', state: 'on', account: {state: 'signedIn', display: 'a'}, ...over
});
const soundcloud = {id: 'soundcloud-web', name: 'SoundCloud', source: 'soundcloud'};
const addons = list => onBridge({op: 'addons', payload: {addons: list}});
const apple = (state, extra = {}) => onBridge({op: 'appleStatus', payload: {state, ...(state === 'signedOut' ? {click: 1} : {}), ...extra}});
const music = list => onBridge({op: 'library', payload: list ? localLibrary(list) : {local: true, artists: [], albums: [], songs: [], playlists: []}});
const LOGO = /class="svclock applelock" aria-label="Apple Music"/;
/* A listener with this music, before any service was used. */
function fresh(list) {
 resetAddons();
 store.recent = [];
 music(list);
 apple('starting');
 store.appleUsed = false;
 setRoute({name: 'home'});
}

test('a fresh Home offers a folder and the services as one choice', () => {
 fresh();
 assert.match(viewHome(), /<h2>Add your music<\/h2><p>Choose a folder on this PC\.<\/p>/);
 assert.doesNotMatch(viewHome(), /Open Accounts/, 'nothing is offered before the services said where they stand');
 apple('signedOut');
 assert.doesNotMatch(viewHome(), /Open Accounts/, 'the add-ons are not listed yet');
 addons([]);
 const home = viewHome();
 assert.ok(home.includes('<p>Choose a folder on this PC, connect Apple Music, or install an add-on for Spotify or SoundCloud.</p>'), home);
 assert.match(home, /data-act="librarySettings"[^>]*>Add music folders<\/button><button[^>]*data-act="appleSettings"[^>]*>Open Accounts<\/button>/);
 assert.doesNotMatch(home, /Connect your music|svclock|library is empty/);
 apple('notInstalled');
 assert.match(viewHome(), /<p>Choose a folder on this PC, or install an add-on for Spotify or SoundCloud\.<\/p>/);
 assert.doesNotMatch(viewHome(), /Apple Music/, 'no player, so Apple Music is not named');
 addons([addon({account: {state: 'signedOut'}})]);
 assert.match(viewHome(), /<p>Choose a folder on this PC, or connect a service\.<\/p>.*Open Accounts/, 'the add-on is here already');
});

test('Home with only a folder offers the services in one neutral block, which goes once one is set up', () => {
 fresh([{id: 'al.c', size: 3}]);
 assert.doesNotMatch(viewHome(), /Connect your music/);
 apple('signedOut');
 addons([addon({state: 'available', account: null})]);
 const home = viewHome();
 assert.match(home, /<h2 id="connectMusic">Connect your music<\/h2><\/div><div class="amsg"><p>Connect Apple Music, or install an add-on for Spotify or SoundCloud\.<\/p><button[^>]*data-act="appleSettings"[^>]*>Open Accounts<\/button>/);
 assert.doesNotMatch(home, /svclock/, 'the block belongs to no service');
 apple('notInstalled');
 assert.match(viewHome(), /<p>Install an add-on for Spotify or SoundCloud\.<\/p>/);
 for (const state of ['starting', 'recovering', 'unavailable', 'cdmUnavailable']) {
  apple(state);
  assert.doesNotMatch(viewHome(), /Connect your music/, state);
 }
 apple('signedOut');
 for (const [name, over] of Object.entries({
  Spotify: {}, SoundCloud: soundcloud, 'signed out': {account: {state: 'signedOut'}}, off: {state: 'off', account: null},
  stopped: {state: 'failed', account: null}, starting: {state: 'starting', account: null}
 })) {
  addons([addon(over)]);
  assert.doesNotMatch(viewHome(), /Connect your music|svclock applelock/, name);
 }
 addons([]);
 assert.match(viewHome(), /Connect your music/, 'it is back after the add-on is gone');
});

test('after Apple Music was connected once, a sign-in that ended or expired shows its own section with its logo', () => {
 fresh([{id: 'al.c', size: 3}]);
 addons([]);
 apple('connected');
 assert.equal(store.appleUsed, true);
 assert.equal(listenerDocument(() => true).appleUsed, true, 'saved for the next start');
 apple('signedOut');
 let home = viewHome();
 assert.match(home, LOGO);
 assert.match(home, /<p>Connect Apple Music to see your recommendations and library\.<\/p><button[^>]*data-act="appleSettings"[^>]*>Open Settings<\/button>/);
 assert.doesNotMatch(home, /Connect your music|Open Accounts/);
 music();
 home = viewHome();
 assert.match(home, /Your library is empty/);
 assert.match(home, LOGO);
 fresh([{id: 'al.c', size: 3}]);
 addons([]);
 apple('signedOut', {reason: 'backupSignIn'});
 assert.match(viewHome(), LOGO, 'the backup connection asks a known listener to sign in once more');
});

test('each service keeps its logo and name as the heading of its own section', () => {
 for (const [id, name, word] of [['apple', 'Apple Music', 'music'], ['spotify', 'Spotify', 'Spotify'], ['soundcloud', 'SoundCloud', 'SoundCloud']]) {
  const html = serviceSectionHtml(id, 'BODY');
  assert.match(html, new RegExp('^<section class="src svcsrc ' + id + 'src" aria-labelledby="src-' + id + '"><div class="srchead"><h2 id="src-' + id + '" class="svclock[^"]*" aria-label="' + name + '"><svg class="svcmark[^>]*><path[^>]*>.*</svg><span class="svcword[^"]*" aria-hidden="true">' + word + '</span></h2></div>BODY</section>$'));
 }
});

test('a search names no single service while none is set up, and says how Spotify gets searched', () => {
 fresh([{id: 'al.c', size: 3}]);
 setRoute({name: 'search', q: 'zzzz'});
 apple('signedOut');
 addons([addon({state: 'available', account: null})]);
 assert.match(viewSearch('zzzz'), /<p class="scmsg">No music service is connected\. <button class="textlink" data-act="appleSettings">Open Accounts<\/button><\/p>/);
 assert.doesNotMatch(viewSearch('zzzz'), /Apple Music/);
 addons([addon()]);
 assert.doesNotMatch(viewSearch('zzzz'), /service is connected|Apple Music isn/, 'Spotify is set up, so nothing is missing');
 store.appleUsed = true;
 assert.match(viewSearch('zzzz'), /Apple Music isn&#39;t connected\. <button[^>]*>Open Settings/, 'whoever used Apple Music is told');
 for (const [state, line] of [['available', 'Install the Spotify add-on in Settings to search it.'], ['off', 'Turn on the Spotify add-on in Settings to search it.'], ['starting', 'The Spotify add-on is still starting.']]) {
  addons([addon({state, account: null})]);
  selectSource('spotify');
  assert.ok(viewSearch('zzzz').includes('Nothing from Spotify. ' + line + ' Try All sources.'), state);
 }
 selectSource('all');
});

test('Library and Liked songs offer Apple Music only to somebody who used it', () => {
 fresh([{id: 'al.c', size: 3}]);
 apple('signedOut');
 addons([]);
 const pages = () => viewLibrary({name: 'library'}) + viewLiked({name: 'liked'});
 assert.doesNotMatch(pages(), /Apple Music/);
 // Somebody who was signed out keeps the source and the way back in.
 store.appleUsed = true;
 assert.match(viewLibrary({name: 'library'}), /Apple Music/);
 assert.match(viewLiked({name: 'liked'}), /Apple Music/);
});
