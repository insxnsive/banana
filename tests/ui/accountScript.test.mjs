// The account page script (crates/banana-desktop/assets/account/account.js) against stand-in like lists: which changes
// it tells the host, and how it places likes from the website. All data here is synthetic.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';
import { installEnv } from './env.mjs';

installEnv();
const kit = await import('../../ui/js/views/settingsKit.js');
const { esc } = await import('../../ui/js/ui/dom.js');
const PARTS = { ...kit, esc };

const source = readFileSync(new URL('../../crates/banana-desktop/assets/account/account.js', import.meta.url), 'utf8');
const LOAD = 'import("/js/state.js"), import("/js/actions.js"),';
assert.ok(source.includes(LOAD), 'the script loads the page modules this way');

function page() {
 const sent = [];
 const intervals = [];
 const store = { likes: new Set(), appleLikes: {}, scLikes: {} };
 const Lib = { data: {}, songs: new Map() };
 const state = {
  store, Lib, APPLE_LIKES_MAX: 3, beforeWrite: new Set(),
  artistName: s => s.artistName || '', albumTitle: s => s.albumName || '',
  nextAppleLikeAt: list => Math.max(0, ...Object.values(list).map(r => r.likedAt)) + 1,
  trimAppleLikes(list = store.appleLikes) {
   const keys = Object.keys(list).sort((a, b) => list[a].likedAt - list[b].likedAt);
   for (const k of keys.slice(0, Math.max(0, keys.length - 3))) delete list[k];
  },
  ensureAppleLikeSongs() {}, ensureScLikeSongs() {}, save() {}
 };
 const actions = { setLiked(id, on) { if (on) store.likes.add(id); else store.likes.delete(id); }, drawHearts() {} };
 /* Just enough of a page for the card about a deletion. */
 const body = [];
 const node = tag => {
  const n = {
   tag, kids: [], dataset: {}, attrs: {}, textContent: '', style: {},
   append(...x) { n.kids.push(...x); }, setAttribute(k, v) { n.attrs[k] = v; }, contains: () => false, focus() {},
   remove() { body.splice(body.indexOf(n), 1); }, replaceWith(x) { body.splice(body.indexOf(n), 1, x); },
   text: () => n.textContent + n.kids.map(k => k.text()).join(' '),
   find: what => n.dataset.acct === what ? n : n.kids.map(k => k.find(what)).find(Boolean),
   closest: sel => sel === '[data-acct]' || sel.includes('#acctLeave') ? n : null
  };
  return n;
 };
 const listeners = [];
 /* Settings, open on Accounts. */
 const settings = { '#tab-accounts': { getAttribute: () => 'true' } };
 const context = {
  __modules: [state, actions],
  document: { readyState: 'complete', querySelector: sel => (sel === '#acctLeave' && body[0]) || settings[sel] || null, addEventListener: (type, f) => { if (type === 'click') listeners.push(f); }, createElement: node, body: { append: x => body.push(x) }, documentElement: { dataset: {} }, adoptedStyleSheets: [], activeElement: null },
  CSSStyleSheet: class { replaceSync() {} },
  setInterval: f => { intervals.push(f); return 0; }, setTimeout: () => 0,
  ipc: { postMessage: text => sent.push(JSON.parse(text).payload) },
  Date, Math, Number, String, JSON, Object, Array, Map, Set, Promise, Infinity, RegExp
 };
 context.window = context;
 vm.runInNewContext(source.replace(LOAD, 'Promise.resolve(__modules[0]), Promise.resolve(__modules[1]),'), context);
 const tick = () => new Promise(r => setTimeout(r, 0));
 return {
  sent, store, Lib,
  /* What state.js does right before the lists go to the host. */
  beforeWrite() { for (const f of state.beforeWrite) f(); },
  status: s => context.window.__bananaAccount({ available: true, state: 'signedIn', sync: true, ...s }),
  async watch() { await intervals[0](); await tick(); },
  card: () => body[0] ?? null,
  settingsHtml: () => context.window.__bananaTopCard(PARTS),
  settings: () => context.window.__bananaTopCard(PARTS).replace(/<[^>]*>/g, ' ').replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/\s+/g, ' ').trim(),
  async press(what) { const target = body[0].find(what); await listeners[0]({ target, stopPropagation() {} }); await tick(); },
  async pressInSettings(what) { assert.match(this.settingsHtml(), new RegExp('data-acct="' + what + '"')); const target = { dataset: { acct: what }, closest: sel => sel === '.kask' ? null : target }; await listeners[0]({ target, stopPropagation() {} }); await tick(); },
  day(now) { context.Date = class extends Date { constructor(...a) { super(...(a.length ? a : [now])); } static now() { return now; } }; },
  everyMinute() { for (const f of intervals.slice(1)) if (/card\.hidden/.test(String(f))) f(); },
  likes: () => sent.filter(p => p.do === 'likes').flatMap(p => p.changes),
  tick
 };
}

const apple = (n, likedAt) => [String(n), { catalog: String(n), title: 'Song ' + n, artist: 'Band', album: '', durationMs: 200000, likedAt }];

test('a full Apple Music list dropping its oldest like is not an unlike', async () => {
 const p = page();
 p.store.appleLikes = Object.fromEntries([apple(1, 10), apple(2, 20), apple(3, 30)]);
 p.status({});
 await p.watch();
 // Banana likes a fourth song: the list keeps the newest three.
 p.store.appleLikes['4'] = apple(4, 40)[1];
 delete p.store.appleLikes['1'];
 await p.watch();
 assert.deepEqual(p.likes().map(c => [c.ref, c.liked]), [['4', true]]);
});

test('a like pushed out of a full list is not an unlike, also when a website unlike comes before the next look', async () => {
 const p = page();
 p.store.appleLikes = Object.fromEntries([apple(1, 10), apple(2, 20), apple(3, 30)]);
 p.status({});
 await p.watch();
 // Banana likes a fourth song and the list drops its oldest. The website's unlike of another one makes room again.
 p.store.appleLikes['4'] = apple(4, 40)[1];
 delete p.store.appleLikes['1'];
 p.status({ likesIn: [{ songId: 'aaaaaaaaaa', liked: false, at: 50, song: { title: 'Song 2', artist: 'Band', source: 'apple', ref: '2' } }] });
 await p.tick(); await p.tick();
 assert.equal(p.store.appleLikes['2'], undefined);
 await p.watch();
 assert.deepEqual(p.likes().map(c => [c.ref, c.liked]), [['4', true]]);
});

test('a real unlike still goes, also of the oldest one', async () => {
 const p = page();
 p.store.appleLikes = Object.fromEntries([apple(1, 10), apple(2, 20), apple(3, 30)]);
 p.status({});
 await p.watch();
 delete p.store.appleLikes['1'];
 await p.watch();
 assert.deepEqual(p.likes().map(c => [c.ref, c.liked]), [['1', false]]);
});

test('a like and an unlike reach the host before the lists are saved, without waiting for the next look', async () => {
 const p = page();
 p.store.appleLikes = Object.fromEntries([apple(1, 10)]);
 p.status({});
 await p.watch();
 p.store.appleLikes['2'] = apple(2, 20)[1];
 p.beforeWrite();
 assert.deepEqual(p.likes().map(c => [c.ref, c.liked]), [['2', true]]);
 delete p.store.appleLikes['1'];
 p.beforeWrite();
 await p.watch();
 assert.deepEqual(p.likes().map(c => [c.ref, c.liked]), [['2', true], ['1', false]], 'each goes once');
});

test('a change made before the first word on the account still goes, and the likes from before do not', async () => {
 const p = page();
 p.store.likes.add('l.1');
 p.store.appleLikes = Object.fromEntries([apple(1, 10)]);
 await p.tick();
 // The library comes after the lists; its song is then unliked, and another one liked.
 p.Lib.songs.set('l.1', { id: 'l.1', title: 'Here', artistName: 'Band', durationMs: 100000, identity: { local: 'l.1' } });
 p.store.likes.delete('l.1');
 p.store.appleLikes['2'] = apple(2, 20)[1];
 p.beforeWrite();
 assert.deepEqual(p.likes(), [], 'nobody is known to be signed in yet');
 // A like from the website in that first word is not the listener's own.
 p.status({ likesIn: [{ songId: 'dddddddddd', liked: true, song: { title: 'Song 3', artist: 'Band', source: 'apple', ref: '3' } }] });
 await p.tick(); await p.tick();
 assert.ok(p.store.appleLikes['3']);
 await p.watch();
 assert.deepEqual(p.likes().map(c => [c.ref ?? c.local, c.liked]).sort(), [['2', true], ['l.1', false]]);
});

test('likes made signed out or with Sync off are not sent later', async () => {
 for (const off of [{ state: 'signedOut' }, { sync: false }]) {
  const p = page();
  await p.tick();
  p.status(off);
  p.store.appleLikes = Object.fromEntries([apple(1, 10)]);
  p.beforeWrite();
  p.status({ askOld: true });
  await p.watch();
  p.beforeWrite();
  assert.deepEqual(p.likes(), []);
 }
});

const siteLike = (songId, ref, at, liked = true) => ({ songId, liked, at, song: { title: 'Song ' + ref, artist: 'Band', source: 'apple', ref: String(ref) } });
const answered = p => p.sent.filter(m => m.do === 'applied').flatMap(m => m.ids);

test('a like from the website never pushes out one that is already in Banana', async () => {
 const p = page();
 p.store.appleLikes = Object.fromEntries([apple(1, 10), apple(2, 20), apple(3, 30)]);
 p.status({});
 await p.watch();
 p.status({ likesIn: [siteLike('aaaaaaaaaa', 4, 400)] });
 await p.tick(); await p.tick();
 assert.deepEqual(Object.keys(p.store.appleLikes), ['1', '2', '3']);
 assert.deepEqual(answered(p), ['aaaaaaaaaa'], 'left out, and done with');
 await p.watch();
 assert.deepEqual(p.likes(), [], 'and not taken for one that was removed here');
 delete p.store.appleLikes['1'];
 await p.watch();
 assert.deepEqual(p.likes().map(c => [c.ref, c.liked]), [['1', false]], 'nor once the list has room');
});

test('an unlike from the website still works on a full list', async () => {
 const p = page();
 p.store.appleLikes = Object.fromEntries([apple(1, 10), apple(2, 20), apple(3, 30)]);
 p.status({});
 await p.watch();
 p.status({ likesIn: [siteLike('aaaaaaaaaa', 2, 400, false)] });
 await p.tick(); await p.tick();
 assert.deepEqual(Object.keys(p.store.appleLikes), ['1', '3']);
 await p.watch();
 assert.deepEqual(p.likes(), []);
});

test('when only some likes from the website fit, the first handed over go in, with the day they were liked there', async () => {
 const p = page();
 p.store.appleLikes = Object.fromEntries([apple(1, 100)]);
 p.status({});
 await p.watch();
 // The app hands them over newest first.
 p.status({ likesIn: [siteLike('aaaaaaaaaa', 5, 500), siteLike('bbbbbbbbbb', 4, 50), siteLike('cccccccccc', 3, 30)] });
 await p.tick(); await p.tick();
 assert.deepEqual(Object.values(p.store.appleLikes).map(r => [r.catalog, r.likedAt]).sort(), [['1', 100], ['4', 50], ['5', 500]]);
 assert.deepEqual(answered(p), ['aaaaaaaaaa', 'bbbbbbbbbb', 'cccccccccc']);
 await p.watch();
 assert.deepEqual(p.likes(), []);
});

test('after a sign-out and a new sign-in with Banana open, likes handed over before come in again', async () => {
 const p = page();
 const likesIn = [{ songId: 'dddddddddd', liked: true, song: { title: 'Song 3', artist: 'Band', source: 'apple', ref: '3' } }];
 p.status({ likesIn });
 await p.tick(); await p.tick();
 assert.ok(p.store.appleLikes['3']);
 p.status({ state: 'signedOut', likesIn: [] });
 delete p.store.appleLikes['3'];
 p.status({ likesIn });
 await p.tick(); await p.tick();
 assert.ok(p.store.appleLikes['3']);
 assert.equal(p.sent.filter(m => m.do === 'applied').length, 2, 'answered both times');
});

// Banana stays open: a change taken back on the website and made again must count again.
for (const [name, steps] of [['like, unlike, like', [true, false, true]], ['unlike, like, unlike', [false, true, false]]]) {
 test(`a website ${name} of one song while Banana is open: each one counts`, async () => {
  const p = page();
  if (!steps[0]) p.store.appleLikes = Object.fromEntries([apple(3, 10)]);
  p.status({});
  for (const [n, liked] of steps.entries()) {
   p.status({ likesIn: [{ songId: 'dddddddddd', liked, song: { title: 'Song 3', artist: 'Band', source: 'apple', ref: '3' } }] });
   await p.tick(); await p.tick();
   assert.equal(!!p.store.appleLikes['3'], liked, 'change ' + (n + 1));
  }
  assert.equal(p.sent.filter(m => m.do === 'applied').length, 3);
 });
}

test('every site like handed over is answered, also one with no place on this PC', async () => {
 const p = page();
 p.Lib.songs.set('l.1', { id: 'l.1', title: 'Here', artistName: 'Band', durationMs: 100000, identity: { local: 'l.1' } });
 p.status({ likesIn: [
  { songId: 'aaaaaaaaaa', liked: true, song: { title: 'Here', artist: 'Band', lengthMs: 101000, source: 'pc' } },
  { songId: 'bbbbbbbbbb', liked: true, song: { title: 'Not on this PC', artist: 'Band', source: 'pc' } }
 ] });
 await p.tick(); await p.tick();
 assert.ok(p.store.likes.has('l.1'));
 assert.deepEqual(p.sent.filter(m => m.do === 'applied').flatMap(m => m.ids), ['aaaaaaaaaa', 'bbbbbbbbbb']);
});

test('an unlike on the site of a SoundCloud like made in Banana finds that song by its key, not by its title', async () => {
 const p = page();
 const link = 'https://soundcloud.com/band/here';
 p.store.scLikes[link] = { title: 'Here', artist: 'Band', durationMs: 100000, likedAt: 5 };
 p.Lib.songs.set('l.1', { id: 'l.1', title: 'Here', artistName: 'Band', durationMs: 100000, identity: { local: 'l.1' } });
 p.store.likes.add('l.1');
 p.status({ likesIn: [{ songId: 'cccccccccc', liked: false, key: 'soundcloud:' + link, song: { title: 'Here', artist: 'Band', source: 'pc' } }] });
 await p.tick(); await p.tick();
 assert.equal(p.store.scLikes[link], undefined);
 assert.ok(p.store.likes.has('l.1'), 'the PC song with the same title keeps its like');
});

test('a waiting deletion is a card over every page: its day, why, and one press to keep the account', async () => {
 const p = page(), from = new Date(2027, 0, 7, 12).getTime();
 p.status({});
 assert.equal(p.card(), null);
 p.status({ deletion: { from, keep: '' } });
 assert.match(p.card().text(), /Your Banana account will be deleted on January 7, 2027 Someone asked us to by email\. If that wasn't you/);
 await p.press('keep');
 assert.deepEqual(p.sent.filter(m => m.do === 'keep'), [{ do: 'keep' }]);
 p.status({ deletion: { from, keep: 'sending' } });
 assert.equal(p.card().find('keep').disabled, true);
 assert.ok(p.card().find('notNow'), 'it can be put away in every state');
 p.status({ deletion: { from, keep: 'waiting' } });
 assert.match(p.card().text(), /isn't safe\. Banana keeps trying/);
 assert.equal(p.card().find('keep').disabled, false);
 p.status({ deletion: { from, keep: 'tooOld' } });
 assert.match(p.card().text(), /Update Banana, or sign in at bananatunes\.com/);
 p.status({});
 assert.equal(p.card(), null);
 p.status({ deletion: { from: 0, keep: 'refused' } });
 assert.match(p.card().text(), /deleted soon .*bananatunes\.com and press "Keep my account" there/);
 p.status({ state: 'signedOut' });
 assert.equal(p.card(), null);
});

test('"Not now" puts the card away until the next day', async () => {
 const p = page(), from = new Date(2027, 0, 7, 12).getTime(), monday = new Date(2026, 11, 28, 22).getTime();
 p.day(monday);
 p.status({ deletion: { from, keep: '' } });
 await p.press('notNow');
 assert.equal(p.card(), null);
 p.status({ deletion: { from, keep: '' }, waitingPlays: 1 });
 assert.equal(p.card(), null, 'a new status the same day leaves it away');
 p.day(monday + 3 * 3600000);
 p.everyMinute();
 assert.ok(p.card());
 assert.equal(p.sent.some(m => m.do === 'keep'), false);
});

test('"Not now" also works while the website is not told yet; the card comes back when the website can not be told', async () => {
 const p = page(), from = new Date(2027, 0, 7, 12).getTime(), day = new Date(2026, 11, 28, 12).getTime();
 p.day(day);
 for (const keep of ['sending', 'waiting', 'tooOld', 'refused']) {
  p.status({});
  p.status({ deletion: { from, keep } });
  await p.press('notNow');
  assert.equal(p.card(), null, keep);
  p.status({ deletion: { from, keep }, waitingPlays: 1 });
  assert.equal(p.card(), null, keep + ' stays away the same day');
  p.day(day + 24 * 3600000); p.everyMinute();
  assert.ok(p.card(), keep + ' is back the next day');
  assert.equal(p.card().dataset.keep, keep);
  p.day(day);
 }
 p.status({ deletion: { from, keep: 'waiting' } });
 await p.press('notNow');
 p.status({ deletion: { from, keep: 'sending' } });
 p.status({ deletion: { from, keep: 'waiting' } });
 assert.equal(p.card(), null, 'another try of its own is nothing new');
 p.status({ deletion: { from, keep: 'refused' } });
 assert.match(p.card().text(), /didn't accept that/);
 assert.equal(p.sent.some(m => m.do === 'keep'), false);
});

test('"Keep my account" pressed in Settings shows the card again, so a failure is seen', async () => {
 const p = page(), from = new Date(2027, 0, 7, 12).getTime();
 p.status({ deletion: { from, keep: '' } });
 await p.press('notNow');
 await p.pressInSettings('keep');
 p.status({ deletion: { from, keep: 'waiting' } });
 assert.match(p.card().text(), /isn't safe/);
});

test('with Sync off, the card goes once its day is over, and Settings says that Banana cannot know', async () => {
 const p = page(), from = new Date(2027, 0, 7, 12).getTime();
 p.day(from - 3600000);
 p.status({ sync: false, deletion: { from, keep: '' } });
 assert.ok(p.card());
 p.day(from + 60000);
 p.everyMinute();
 assert.equal(p.card(), null);
 p.status({ sync: false, waitingPlays: 1, deletion: { from, keep: '' } });
 assert.match(p.settings(), /was to be deleted on January 7, 2027 That day has passed\. .*can't check.*bananatunes\.com, or press "Keep my account"\. Keep my account/);
 p.status({ sync: false, deletion: { from, keep: 'waiting' } });
 assert.ok(p.card(), 'a no still waits to be sent');
 assert.match(p.settings(), /will be deleted on January 7, 2027/);
 p.status({ sync: true, deletion: { from, keep: '' } });
 assert.ok(p.card(), 'with Sync on the website says when it is over');
});

test('Friends ended by the window puts back what it opened, as its button does', () => {
  const code = readFileSync(new URL('../../crates/banana-desktop/assets/account/account.js', import.meta.url), 'utf8');
  const watch = code.slice(code.indexOf('async function watchFriends()'), code.indexOf('async function seatFullscreenAction'));
  assert.match(watch, /if \(gone\) closeFriends\(true\);/);
  assert.doesNotMatch(watch, /closeFriends\(false\)/);
});

test('Friends says why there is no list: signed out, waiting for the browser, or Sync off', () => {
  const problems = /const PROBLEMS = .*;/.exec(source)[0];
  const ask = source.slice(source.indexOf('const friendsAsk ='), source.indexOf('const visibleRequests ='));
  const asks = status => vm.runInNewContext(`${problems} const friendsData = () => (status.state === 'signedIn' && status.sync ? {} : null); ${ask} friendsAsk()`, { status });
  const plain = status => { const a = asks(status); return a && [...a]; };
  assert.deepEqual(plain({ state: 'signedOut' }), ["You're not signed in to a Banana account", '', 'signIn', 'Sign in']);
  assert.equal(plain({ state: 'signedOut', problem: 'signInFailed' })[1], "Couldn't sign in. Try again.");
  assert.deepEqual(plain({ state: 'waiting' }), ['Finish in your browser', '', 'cancel', 'Cancel']);
  assert.deepEqual(plain({ state: 'signedIn', sync: false }), ['Friends needs Sync', '', 'syncOn', 'Turn on Sync']);
  assert.equal(plain({ state: 'signedIn', sync: true }), null, 'only while something is missing');
});

test('Block asks once before it is sent', () => {
  const menu = source.slice(source.indexOf('async function onViewMenu'), source.indexOf('// Switching the panel or the drawer'));
  assert.doesNotMatch(menu, /Open profile/, 'a click on the name opens the profile');
  assert.match(source, /name\.type = "button"; name\.dataset\.fr = "profile";/);
  assert.match(menu, /\[\s+\{ id: "remove", label: "Remove friend", icon: icon\("minus"\) \},\s+\{ id: "block", label: "Block", icon: icon\("noPick"\) \}/);
  assert.match(menu, /else if \(id === "block"\) \{\s+setTimeout\(\(\) => m\.menu\.openMenu/, 'the first press opens a question');
  assert.equal(menu.match(/friendBlock/g).length, 1);
  assert.match(menu, /if \(pick === "block"\) send\(\{ do: "friendBlock", handle: f\.handle \}\)/);
});

test('a person reads "Mash", never the older name or "session"', () => {
  const panel = readFileSync(new URL('../../crates/banana-desktop/assets/listen/panel.js', import.meta.url), 'utf8');
  const code = panel.split('\n').filter(line => !/^\s*\/\//.test(line)).join('\n');
  const said = [...code.matchAll(/"([^"\n]*)"|`([^`]*)`/g)].map(m => m[1] ?? m[2]);
  assert.ok(said.includes('Start a Mash') && said.includes('Listen to the same songs with a friend'));
  for (const text of said) assert.doesNotMatch(text, /listen together|\bsession\b/i, text);
});

test('the Friends button is at the top of the panel, and in the player bar where that panel is not there', () => {
  const list = () => { const l = { kids: [], get firstChild() { return l.kids[0] ?? null; }, prepend: x => put(l, x, 0) }; return l; };
  const put = (l, x, i) => { x.remove(); l.kids.splice(i, 0, x); x.parentNode = l; };
  const node = id => {
    const n = { id, className: '', parentNode: null, attrs: {}, classList: { toggle() {} }, addEventListener() {},
      get isConnected() { return !!n.parentNode; }, get nextSibling() { const k = n.parentNode.kids; return k[k.indexOf(n) + 1] ?? null; },
      after: x => { x.remove(); put(n.parentNode, x, n.parentNode.kids.indexOf(n) + 1); },
      remove: () => { if (n.parentNode) { n.parentNode.kids.splice(n.parentNode.kids.indexOf(n), 1); n.parentNode = null; } },
      setAttribute: (k, v) => { n.attrs[k] = v; }, getAttribute: k => n.attrs[k] ?? null, focus() {} };
    return n;
  };
  const head = list(), right = list();
  right.insertBefore = (x, before) => { x.remove(); put(right, x, right.kids.indexOf(before)); };
  right.querySelector = sel => right.kids.find(k => '#' + k.id === sel) ?? null;
  for (const id of ['fsBtn', 'ltBtn', 'muteBtn']) put(right, node(id), right.kids.length);
  put(head, node('miniBtn'), 0);
  const world = { narrow: false, hidden: false };
  const code = source.slice(source.indexOf('function seatButton()'), source.indexOf('// Where the view sits now'));
  const context = { world, status: { available: true }, fr: { on: false, button: null }, FRIEND_ICON: '', visibleRequests: () => [], toggleFriends() {}, narrow: () => world.narrow, el: () => node(''),
    document: { activeElement: null, querySelector: sel => ({ '#np .nphead .nphbtns': head, '#bar .right': right, '.app.no-np': world.hidden ? {} : null })[sel] ?? null } };
  const seat = () => { vm.runInNewContext(code + '; seatButton()', context); return [head.kids.map(k => k.id).join(' '), right.kids.map(k => k.id).join(' '), context.fr.button?.className]; };
  assert.deepEqual(seat(), ['frBtn miniBtn', 'fsBtn ltBtn muteBtn', 'iconbtn']);
  world.narrow = true;
  assert.deepEqual(seat(), ['miniBtn', 'fsBtn ltBtn frBtn muteBtn', 'ctl'], 'a small window has no right panel');
  assert.deepEqual(seat(), ['miniBtn', 'fsBtn ltBtn frBtn muteBtn', 'ctl'], 'and it stays where it is');
  world.narrow = false; world.hidden = true;
  assert.equal(seat()[1], 'fsBtn ltBtn frBtn muteBtn', 'nor has a window whose panel the listener hid');
  world.hidden = false;
  assert.deepEqual(seat(), ['frBtn miniBtn', 'fsBtn ltBtn muteBtn', 'iconbtn'], 'back at the top of the panel, and only there');
  right.querySelector('#ltBtn').remove(); world.narrow = true;
  assert.equal(seat()[1], 'fsBtn frBtn muteBtn', 'without Mash it is before the volume');
  context.status.available = false;
  assert.equal(seat()[1], 'fsBtn muteBtn');
});

test('the bars beside a friend\'s song all move in the same 30 frames a second, and rest under the full screen view', () => {
  const css = source.slice(source.indexOf('const FRIENDS_CSS'), source.indexOf('const NOTES'));
  const bars = [...css.matchAll(/\.eq i:nth-child\(\d\)\{[^}]*animation:(\w+) ([\d.]+)s infinite\}/g)];
  assert.equal(bars.length, 3);
  for (const [, name, seconds] of bars) {
    const loop = css.split('@keyframes ' + name + '{')[1].split('\n')[0];
    const parts = [...loop.matchAll(/([\d.]+)%[^{]*\{[^}]*steps\((\d+)\)\}/g)].map(([, from, steps]) => ({ from: from / 100 * seconds * 30, steps: +steps }));
    assert.ok(parts.length > 2 && parts[0].from === 0, name);
    // A part that is not a whole number of 30ths long, or has another number of steps, moves its bar in frames of its own.
    parts.forEach(({ from, steps }, i) => {
      const until = parts[i + 1]?.from ?? seconds * 30;
      assert.ok(Math.abs(until - from - steps) < 0.001, name + ', part ' + (i + 1) + ': ' + (until - from) + ' thirtieths, ' + steps + ' steps');
    });
  }
  assert.match(css, /\n\[inert\] \.frview \.eq i\{animation-play-state:paused\}/);
  assert.ok(css.indexOf('[inert] .frview') > css.indexOf(':nth-child(3){transform:scaleY(.4);animation:'), 'after the bars, whose shorthand would start them again');
});

test('friends coming online redraw only their own part of the Mash pop-up, so a typed code stays', () => {
  const panel = readFileSync(new URL('../../crates/banana-desktop/assets/listen/panel.js', import.meta.url), 'utf8');
  const key = panel.slice(panel.indexOf('const drawKey'), panel.indexOf('function place('));
  assert.doesNotMatch(key, /mash\.(online|invited|loaded)/, 'the whole panel is not drawn again for friends');
  const onMash = panel.slice(panel.indexOf('addEventListener("banana-mash"'), panel.indexOf('addEventListener("banana-mash-show"'));
  assert.match(onMash, /drawFriends\(\)/);
  const redraw = panel.slice(panel.indexOf('function drawFriends'), panel.indexOf('function friendsBox'));
  assert.match(redraw, /\.lt-fslot/);
  assert.match(redraw, /scrollTop = top/);
  assert.doesNotMatch(redraw, /replaceChildren\(\.\.\.content/);
});

test('a friend has the face or the picture from the website, and their initial without one or when it does not load', () => {
 const part = source.slice(source.indexOf('const initial ='), source.indexOf('function sendOpen'));
 const box = () => {
  const classes = new Set(), b = { innerHTML: '', kids: [], classList: { add: c => classes.add(c), remove: c => classes.delete(c), has: c => classes.has(c) }, replaceChildren(...k) { b.kids = k; b.innerHTML = ''; } };
  Object.defineProperty(b, 'textContent', { get: () => b.letter, set(v) { b.letter = v; b.kids = []; b.innerHTML = ''; } });
  return b;
 };
 const document = { createElement: () => ({ on: {}, addEventListener(type, f) { this.on[type] = f; } }) };
 const put = person => { const b = box(); vm.runInNewContext(`const text = v => typeof v === 'string' ? v : ''; ${part} putPic(b, person);`, { b, person, document }); return b; };
 const face = put({ name: 'Ana', pic: 'face:3' });
 assert.match(face.innerHTML, /^<svg .*#58B59F/);
 assert.ok(face.classList.has('has-pic'));
 const path = `/art/${'0123456789abcdef'.repeat(2)}.jpg`;
 const photo = put({ name: 'Bo', pic: path });
 assert.equal(photo.kids[0].src, path);
 photo.kids[0].on.error();
 assert.deepEqual([photo.letter, photo.kids.length, photo.classList.has('has-pic')], ['B', 0, false]);
 for (const pic of [undefined, null, 'face:7', '/media/p/abcdefghijklmnopqrstuv.jpg', 'https://evil.example/a.jpg', path + '?x']) {
  const none = put({ name: 'cy', pic });
  assert.deepEqual([none.letter, none.kids.length, none.innerHTML], ['C', 0, ''], String(pic));
 }
});

test('the account card in Settings: who is signed in, Sync, the question about old likes, and what can be pressed', () => {
 const p = page(), label = html => [...html.matchAll(/<button[^>]*aria-label="([^"]*)"/g)].map(m => m[1]);
 p.status({ available: false });
 assert.equal(p.settingsHtml(), '', 'a build without accounts shows no card');
 p.status({ state: 'signedOut' });
 assert.equal(p.settings(), 'Banana account See your plays and likes on the Banana website. Banana sends the songs you play and like.', 'the words only a screen reader hears');
 assert.match(p.settingsHtml(), /class="kib yes" data-act="acct-signIn" data-acct="signIn" aria-label="Sign in"/);
 p.status({ state: 'waiting', connectUrl: 'http://127.0.0.1:1/x' });
 assert.match(p.settings(), /Finish in your browser\./);
 assert.match(p.settingsHtml(), /data-connect-url="http:\/\/127\.0\.0\.1:1\/x"/);
 assert.match(p.settingsHtml(), /data-acct="cancel" aria-label="Cancel"/);
 p.status({ name: 'Zoë <b>', handle: 'zoe', askOld: true });
 const html = p.settingsHtml();
 assert.match(html, /Zoë &lt;b&gt;/);
 assert.match(p.settings(), /^Z Zoë <b> @zoe|^Z Zoë &lt;b&gt; @zoe/);
 assert.deepEqual(label(html), ['Sign out of Banana', 'Banana sends the songs you play and like.', 'Not now', 'Add them']);
 assert.match(html, /role="switch" data-act="acct-sync" data-acct="sync" aria-checked="true"/);
 // Sign out asks: at rest nothing on the page would sign out.
 assert.doesNotMatch(html, /data-acct="signOut"/);
 assert.match(html, /data-ask="acct-signOut\|/);
 p.status({ name: 'Z', handle: 'z', problem: 'offline', droppedPlays: 1 });
 assert.match(p.settings(), /Couldn't reach the website\. Trying again soon\. 1 play couldn't be kept/);
});
