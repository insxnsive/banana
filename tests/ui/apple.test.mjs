// Apple Music in the page: the Settings row for each host status, the search section for each state, the queue reasons,
// art and locked controls for Apple items, and nothing at all until the host sends appleStatus. The host data here is
// synthetic. The file runs in one process, so the first test is the one that must see a page that never got a status.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { installEnv, localLibrary } from './env.mjs';

globalThis.innerHeight = 1080;
const env = installEnv();
const { LIB, SET, onBridge } = await import('../../ui/js/host.js');
// The fake host never answers the first library and settings requests, so mark both as already received;
// host messages must not add catch-up requests to the calls these tests check.
LIB.got = true; SET.got = true;
const { S, H, Lib, song, metaOf, position, store } = await import('../../ui/js/state.js');
const apple = await import('../../ui/js/apple.js');
const wire = await import('../../ui/js/logic/appleWire.js');
const words = await import('../../ui/js/logic/appleText.js');
const { REASONS: QUEUE_REASON_TEXT, reasonShort, reasonText } = await import('../../ui/js/logic/availability.js');
const { ENGINE_LOCKS, LATER_NOTE } = await import('../../ui/js/logic/settingsModel.js');
const { RECENT_SONGS } = await import('../../ui/js/logic/recentSongs.js');
const { SOUND_NOTES, NEXT_SONG_NOTE } = await import('../../ui/js/logic/sound.js');
const { sectionHtml, SECTIONS, lockOf } = await import('../../ui/js/views/settings.js');
const { setListOpen } = await import('../../ui/js/views/settingsKit.js');
const { viewSearch, onSearchInput } = await import('../../ui/js/views/search.js');
const { renderNP } = await import('../../ui/js/player/nowplaying.js');
const { barCache, nowHtml } = await import('../../ui/js/player/bar.js');
const { setRoute, go, back, fwd, backStack, fwdStack } = await import('../../ui/js/router.js');
const { renderView } = await import('../../ui/js/views/index.js');
const { esc } = await import('../../ui/js/ui/dom.js');
const clean = await import('../../ui/js/logic/clean.js');

const BAD = '"><img src=x onerror=alert(1)>';
const ESCAPED = '&quot;&gt;&lt;img src=x onerror=alert(1)&gt;';
const ART = '/art/0123456789abcdef0123456789abcdef.jpg';
const read = rel => readFileSync(new URL('../../' + rel, import.meta.url), 'utf8');

const status = (state, extra = {}) => onBridge({ op: 'appleStatus', payload: { state, ...extra } });
// Apple Music's row in Settings > Accounts. What its buttons do: a question by the action it asks about, 'waiting' for one that turns.
const card = () => sectionHtml('accounts').split('<div class="krow').find(row => row.includes('>Apple Music<')) || '';
const acts = html => [...html.matchAll(/<button type="button" class="kib[^>]*>/g)].map(([b]) => {
  const act = /data-act="(\w+)"/.exec(b)?.[1] || /data-ask="(\w+)\|/.exec(b)?.[1];
  return act ? act + (/ disabled/.test(b) ? ':off' : '') : 'waiting';
});
const section = html => (/<section class="sec" aria-label="Apple Music">[^]*?<\/section>/.exec(html) || [''])[0];
// The lines under the name. Signed in or out has none of its own: the tile says it.
const lines = html => [...(/<span class="ksm" role="status">((?:<span>[^<]*<\/span>)+)<\/span>/.exec(html)?.[1] || '').matchAll(/<span>([^<]*)<\/span>/g)].map(m => m[1]);
const tile = html => /class="ktile[^>]*aria-label="([^"]*)"/.exec(html)?.[1];
const track = (id, title = 'Song ' + id, extra = {}) => ({ identity: { catalog: id }, libraryId: null, title, artist: 'Artist', album: 'Album', durationMs: 180000, ...extra });
const entry = (id, catalog, extra = {}, more = {}) => ({
  entry: { id, track: { identity: { catalog }, title: 'Apple Song', artist: 'Apple Artist', album: 'Apple Album', durationMs: 200000, ...extra } },
  availability: { state: 'confirmed' }, ...more
});
const snapshot = (current, picks = [], extra = {}) => onBridge({ op: 'snapshot', payload: { state: 'open', rev: 1, current, picks, lane: [], playing: true, positionMs: 0, shuffle: false, repeat: 'off', canNext: picks.length > 0, hasHistory: false, ...extra } });
function withTimers(fn) {
  const timers = [];
  const real = globalThis.setTimeout;
  globalThis.setTimeout = (f, ms) => { timers.push([f, ms]); return timers.length; };
  try { return fn(timers); } finally { globalThis.setTimeout = real; }
}
let nextQuery = 100;
window.banana.appleSearch = payload => { env.calls.push(['appleSearch', payload]); return ++nextQuery; };
const results = (queryId, tracks) => onBridge({ op: 'appleSearchResults', payload: { query_id: queryId, tracks } });

// ---------- hidden while the route is off ----------

test('nothing about Apple Music shows until the host sends appleStatus', () => {
  assert.equal(apple.appleOn(), false);
  // Recently played's switch (on since 0.2.0) names the three services together, whether they are on or not.
  const recentRow = /<div class="krow[^"]*">(?:(?!<\/div>)[\s\S])*?id="lbl-keepRecent"(?:(?!<\/div>)[\s\S])*<\/div>/;
  const everySection = SECTIONS.map(([id]) => sectionHtml(id)).join('');
  assert.equal(recentRow.test(everySection), RECENT_SONGS.on);
  assert.equal(/aria-label="Remember songs from Apple Music, SoundCloud and Spotify"/.test(everySection), RECENT_SONGS.on);
  assert.doesNotMatch(everySection.replace(recentRow, ''), /Apple|data-act="apple/);
  assert.doesNotMatch(viewSearch('anything'), /Apple|data-act="apple/);
  // An answer or an error for a feature that is off changes nothing.
  results(1, [track('1')]);
  onBridge({ op: 'error', payload: { code: 'appleUnavailable' } });
  assert.doesNotMatch(viewSearch('anything'), /Apple/);
  assert.equal(env.el('#toast').innerHTML.includes('Apple'), false, 'no Apple toast either');
  // A catalog track in the queue is an ordinary song: no Apple mark, the normal like button, even in a local library.
  LOCAL();
  snapshot(entry(1, '700'));
  assert.equal(song(S.cur.song).apple, undefined);
  renderNP();
  assert.doesNotMatch(env.el('#np').innerHTML, /data-act="like"/, 'Now playing has no heart: the play bar heart is the one like button');
  assert.match(nowHtml(song(S.cur.song)), /data-act="like"/, 'the play bar heart likes an ordinary catalog song');
  // Typing a search sends the plain search only.
  setRoute({ name: 'search', q: 'seed' });
  env.take();
  withTimers(timers => { onSearchInput('abc'); for (const [f] of timers.splice(0)) f(); });
  assert.deepEqual(env.take().map(c => c[0]), ['search']);
  assert.equal(apple.appleSearch('abc'), undefined);
  assert.deepEqual(env.take(), [], 'a page without Apple never sends an Apple search');
  // Bad messages do not turn it on.
  for (const payload of [undefined, null, 'connected', [], {}, { state: 'bogus' }, { state: BAD }, { state: 7 }, { reason: 'cdmTimeout' }]) {
    onBridge({ op: 'appleStatus', payload });
    assert.equal(apple.appleOn(), false, JSON.stringify(payload));
  }
  assert.doesNotMatch(card() + viewSearch('anything'), /Apple/);
});

// ---------- the Settings row, one test row per status ----------

const ROWS = [
  ['notSetUp', {}, 'Apple Music isn\'t set up on this PC', [], words.SETUP_NOTE],
  ['notInstalled', {}, 'The Apple Music player isn\'t installed. Install Banana again.', []],
  ['starting', {}, 'Starting Apple Music…', ['waiting']],
  ['recovering', {}, 'Starting Apple Music…', ['waiting']],
  ['cdmUnavailable', {}, 'Apple Music\'s protected playback isn\'t ready', ['appleRetry']],
  ['unavailable', {}, 'Apple Music isn\'t available right now', ['appleRetry']],
  ['unavailable', { reason: 'helperAltered' }, 'The Apple Music player isn\'t installed. Install Banana again.', ['appleRetry']],
  ['unavailable', { reason: 'configureFailed' }, 'Apple Music couldn\'t finish starting up', ['appleRetry']],
  ['signedOut', { click: 7 }, '', ['accountConnect']],
  ['connected', {}, '', ['accountDisconnect']]
];

test('the Apple Music row shows the plan\'s line and at most the plan\'s buttons for each status', () => {
  for (const [state, extra, line, buttons, note] of ROWS) {
    status(state, extra);
    const html = card();
    assert.equal(tile(html), 'Apple Music, ' + (state === 'connected' ? 'connected' : 'not connected'), state);
    assert.deepEqual(lines(html), [line, note].filter(Boolean).map(esc), state + ': one line at most, and a note only where the plan has one');
    assert.deepEqual(acts(html).map(a => a.replace(':off', '')), buttons, state);
    assert.ok(acts(html).length <= 2, state);
    if (line) assert.match(html, /<span class="ksm" role="status">/, state + ': the line is announced politely');
    assert.doesNotMatch(html, /style=|\bon[a-z]+=/, state);
  }
  // Each button has its name, and Disconnect asks first.
  status('signedOut', { click: 1 });
  assert.match(sectionHtml('playback'), /Apple is asked about its songs that LRCLIB has no lyrics for/, 'the lyrics switch names Apple too');
  assert.match(card(), /data-act="accountConnect" data-service="apple" aria-label="Connect Apple Music"/);
  status('cdmUnavailable');
  assert.match(card(), /data-act="appleRetry" aria-label="Retry"/);
  status('connected');
  assert.match(card(), /aria-label="Disconnect Apple Music" data-tip data-ask="accountDisconnect/);
  assert.doesNotMatch(sectionHtml('library'), /Apple Music/, 'Library has nothing of it any more');
  // With the route on, Resume says Apple Music songs do not come back after a restart.
  assert.match(sectionHtml('playback'), /id="dsc-resume">Only for songs from your folders\./);
});

test('every reason has a plain line: as the whole line when unavailable, as a calm note under other statuses', () => {
  assert.deepEqual(Object.keys(words.REASON_LINES).sort(), [...wire.REASONS].sort(), 'every wire reason has text, and nothing else does');
  for (const reason of wire.REASONS) {
    const plain = words.REASON_LINES[reason];
    assert.ok(plain && !plain.endsWith('.'), reason);
    status('unavailable', { reason });
    const restart = { tokenExpired: [esc(words.TOKEN_RESTART_NOTE)], tokenInvalid: [esc(words.NO_TOKEN_NOTE)] }[reason] || [];
    const shown = reason === 'helperAltered' ? plain + '. Install Banana again.' : plain;
  assert.deepEqual(lines(card()), [esc(shown), ...restart], reason + ' replaces the line');
    assert.deepEqual(acts(card()), ['appleRetry'], reason + ' keeps Retry');
    status('signedOut', { reason, click: 3 });
    assert.deepEqual(lines(card()), [esc(plain + '.')], reason + ' rides on signedOut as a note');
    assert.deepEqual(acts(card()), ['accountConnect'], reason);
    status('cdmUnavailable', { reason });
    assert.deepEqual(lines(card()), [esc('Apple Music\'s protected playback isn\'t ready'), esc(plain + '.')], reason);
  }
  status('notSetUp', { reason: 'tokenExpired' });
  assert.deepEqual(lines(card()), [esc('Apple Music isn\'t set up on this PC'), esc(words.reasonLine('tokenExpired') + '. ' + words.SETUP_NOTE)]);
  // An unknown reason is dropped, never shown; the state still shows.
  for (const reason of ['somethingNew', BAD, 7, null, 'toString', '__proto__']) {
    status('unavailable', { reason });
    assert.deepEqual(lines(card()), [esc('Apple Music isn\'t available right now')], String(reason));
  }
});

test('an expired developer token tells the user to save a new one and restart, and keeps Retry', () => {
  const note = 'Save a new Apple Music developer token on this PC, then restart Banana. The steps are in the Apple Music setup notes.';
  assert.equal(words.TOKEN_RESTART_NOTE, note);
  for (const reason of ['tokenExpired']) {
    status('unavailable', { reason });
    assert.deepEqual(lines(card()), [esc(words.reasonLine(reason)), esc(note)], reason + ': the reason line, then the restart note');
    assert.deepEqual(acts(card()), ['appleRetry'], reason + ' keeps Retry, enabled');
    assert.equal(words.describeStatus({ state: 'unavailable', reason }).note, note, reason);
  }
  // No other reason, state or combination shows it.
  for (const reason of wire.REASONS.filter(r => r !== 'tokenExpired')) {
    for (const state of ['unavailable', 'cdmUnavailable', 'signedOut', 'connected']) {
      assert.doesNotMatch(lines((status(state, { reason, click: 5 }), card())).join(' '), /restart Banana/, state + ' ' + reason);
    }
  }
  // Under any other state a token reason stays the calm note it was.
  for (const state of ['cdmUnavailable', 'signedOut', 'connected', 'starting', 'notInstalled']) {
    for (const reason of ['tokenExpired', 'tokenInvalid']) {
      assert.doesNotMatch(lines((status(state, { reason, click: 5 }), card())).join(' '), /restart Banana/, state + ' ' + reason);
    }
  }
  status('unavailable', {});
  assert.deepEqual(lines(card()), [esc('Apple Music isn\'t available right now')]);
  status('unavailable', { reason: 'helperFailing' });
  assert.deepEqual(lines(card()), [esc(words.reasonLine('helperFailing'))]);
  status('unavailable', { reason: 'configureFailed' });
  assert.deepEqual(lines(card()), [esc(words.reasonLine('configureFailed'))]);
  // notSetUp keeps its own note, with or without a token reason, and never gets the restart one.
  status('notSetUp');
  assert.deepEqual(lines(card()), [esc('Apple Music isn\'t set up on this PC'), esc(words.SETUP_NOTE)]);
  // An expiring token on a working account is not a restart request.
  status('connected', { reason: 'tokenExpiring' });
  assert.deepEqual(lines(card()), ['The Apple Music setup expires soon and needs a new developer token.']);
  assert.deepEqual(acts(card()), ['accountDisconnect']);
});

test('a developer token that expires soon is a calm note under Connected and under Sign in, and changes no button', () => {
  const warning = 'The Apple Music setup expires soon and needs a new developer token.';
  assert.equal(words.reasonLine('tokenExpiring') + '.', warning);
  status('connected', { reason: 'tokenExpiring' });
  assert.deepEqual(lines(card()), [warning]);
  assert.deepEqual(acts(card()), ['accountDisconnect']);
  status('signedOut', { reason: 'tokenExpiring', click: 21 });
  assert.deepEqual(lines(card()), [warning]);
  assert.deepEqual(acts(card()), ['accountConnect'], 'the warning does not stop a sign in');
  assert.equal(apple.appleSignIn(true), true);
  assert.deepEqual(env.take().at(-1), ['appleSignIn', { click: 21 }]);
  // Without the reason the note is gone.
  status('connected');
  assert.deepEqual(lines(card()), []);
  // Searching is not affected by the warning.
  status('connected', { reason: 'tokenExpiring' });
  assert.equal(apple.appleConnected(), true);
});

test('on the backup token the row says why Connect is offered, and Connect works as usual', () => {
  status('signedOut', { reason: 'backupSignIn', click: 22 });
  assert.deepEqual(lines(card()), [
    esc('Banana is using its backup connection to Apple Music, so you need to sign in once more. Your earlier sign-in is kept.')]);
  assert.deepEqual(acts(card()), ['accountConnect']);
});

test('with no token from anywhere the row asks nothing of the listener and says that Banana keeps trying', () => {
  status('unavailable', { reason: 'tokenInvalid' });
  assert.deepEqual(lines(card()), [esc('Banana can\'t connect to Apple Music right now'), 'Banana keeps trying by itself. Your other music still plays.']);
  assert.deepEqual(acts(card()), ['appleRetry']);
});

test('helper strings never reach the row: the host sends closed values and anything else is ignored', () => {
  status('connected');
  const before = card();
  for (const payload of [{ state: BAD }, { state: 'Connected' }, { state: 'connected ' }, { state: ['connected'] }]) {
    onBridge({ op: 'appleStatus', payload });
    assert.equal(card(), before, JSON.stringify(payload));
  }
  status('signedOut', { reason: 'signInFailed', click: 2, message: BAD, text: BAD, line: BAD });
  const html = card();
  assert.ok(!html.includes('img src=x') && !html.includes(ESCAPED) && !html.includes('alert'), 'extra fields are not rendered');
  assert.ok(!viewSearch('x').includes('alert'));
});

// ---------- sign in, sign out and retry ----------

test('Sign in is sent once, only for a real click, with the latest token the host gave', () => {
  setRoute({ name: 'home' });
  status('signedOut', { click: 5 });
  assert.deepEqual(acts(card()), ['accountConnect']);
  env.take();
  for (const untrusted of [false, undefined, null, 1, 'true']) assert.equal(apple.appleSignIn(untrusted), false, String(untrusted));
  assert.deepEqual(env.take(), [], 'a script made click is not a sign in');
  assert.equal(apple.appleSignIn(true), true);
  assert.deepEqual(env.take(), [['appleSignIn', { click: 5 }]]);
  assert.equal(apple.appleSignIn(true), false, 'one token, one sign in');
  assert.deepEqual(env.take(), []);
  assert.deepEqual(acts(card()), ['waiting'], 'the button waits for the next status');
  assert.ok(lines(card()).includes(esc(words.SIGNING_IN_NOTE)));
  // The same token again (a replayed status) stays used; a fresh one turns the button back on.
  status('signedOut', { click: 5 });
  assert.deepEqual(acts(card()), ['waiting']);
  assert.equal(apple.appleSignIn(true), false);
  status('signedOut', { click: 6, reason: 'signInCancelled' });
  assert.deepEqual(acts(card()), ['accountConnect']);
  // Two statuses before the click: the click carries the latest, never the older one.
  status('signedOut', { click: 7 });
  assert.equal(apple.appleSignIn(true), true);
  assert.deepEqual(env.take(), [['appleSignIn', { click: 7 }]]);
  // 0 is a valid token; anything that is not an unsigned 32 bit integer is no token.
  status('signedOut', { click: 0 });
  assert.deepEqual(acts(card()), ['accountConnect']);
  assert.equal(apple.appleSignIn(true), true);
  assert.deepEqual(env.take(), [['appleSignIn', { click: 0 }]]);
  for (const click of [-1, 1.5, '5', 2 ** 32, null, NaN, Infinity, {}, [5]]) {
    status('signedOut', { click });
    assert.deepEqual(acts(card()), ['waiting'], String(click));
    assert.equal(apple.appleSignIn(true), false, String(click));
  }
  status('signedOut');
  assert.deepEqual(acts(card()), ['waiting'], 'no token, no sign in');
  assert.ok(lines(card()).includes(esc(words.SIGNING_IN_NOTE)), 'the host started the player for this sign in');
  // The token belongs to signedOut only.
  status('connected', { click: 9 });
  assert.equal(apple.appleSignIn(true), false);
  assert.deepEqual(env.take(), []);
});

test('the sign in button of the page passes the click\'s own trust flag', () => {
  const main = read('ui/js/main.js');
  assert.match(main, /case 'accountConnect': providerAccountAction\(service, 'connect', e\.isTrusted\); break;/);
  assert.match(main, /if \(action === 'signIn' \|\| action === 'connect'\) \{ appleSignIn\(trusted\); return; \}/);
  assert.doesNotMatch(main.replace(/\/\/.*$/gm, ''), /appleSignIn\(true\)/);
});

test('Retry and Sign out go out once, only in the statuses that have them, and wait for the next status', t => {
  // This test starts after startup. Otherwise Apple status messages can also trigger time-based host pulls.
  const pulled = [LIB.got, SET.got];
  LIB.got = SET.got = true;
  t.after(() => { [LIB.got, SET.got] = pulled; });
  setRoute({ name: 'home' });
  env.take();
  for (const state of ['notSetUp', 'notInstalled', 'starting', 'recovering', 'signedOut', 'connected']) {
    status(state, state === 'signedOut' ? { click: 1 } : {});
    assert.equal(apple.appleRetry(), false, state);
  }
  for (const state of ['notSetUp', 'notInstalled', 'starting', 'recovering', 'cdmUnavailable', 'unavailable', 'signedOut']) {
    status(state, state === 'signedOut' ? { click: 1 } : {});
    assert.equal(apple.appleSignOut(), false, state);
  }
  assert.deepEqual(env.take(), []);
  status('cdmUnavailable');
  assert.equal(apple.appleRetry(), true);
  assert.deepEqual(env.take(), [['appleRetry', undefined]]);
  assert.equal(apple.appleRetry(), false, 'one at a time');
  assert.deepEqual(acts(card()), ['appleRetry:off']);
  status('cdmUnavailable');
  assert.deepEqual(acts(card()), ['appleRetry'], 'a new status ends the wait');
  status('connected');
  assert.equal(apple.appleSignOut(), true);
  assert.deepEqual(env.take(), [['appleSignOut', undefined]]);
  assert.equal(apple.appleSignOut(), false);
  assert.deepEqual(acts(card()), ['accountDisconnect:off']);
  // A host that never answers does not leave the button off for ever.
  withTimers(timers => {
    status('unavailable');
    apple.appleRetry();
    const [f, ms] = timers.find(([, t]) => t === apple.WAIT_MS);
    assert.equal(ms, apple.WAIT_MS);
    assert.deepEqual(acts(card()), ['appleRetry:off']);
    f();
    assert.deepEqual(acts(card()), ['appleRetry']);
  });
  env.take();
});

test('a player whose files are gone has the warning triangle, and no other status does', () => {
  for (const [state, extra] of ROWS) {
    status(state, extra);
    assert.equal(/class="kmark w"/.test(card()), state === 'notInstalled' || extra.reason === 'helperAltered', state);
  }
  status('notInstalled');
  assert.match(card(), /class="kmark w" aria-label="The Apple Music player isn&#39;t installed\. Install Banana again\."/);
});

test('Play songs from leaves Apple Music out while its player is missing or altered, and keeps the saved choice', () => {
  const playFrom = () => sectionHtml('accounts').split('<div class="krow').find(row => row.includes('id="lbl-playFrom"')) || '';
  const saved = store.settings.playFrom;
  store.settings.playFrom = 'apple';
  status('notInstalled');
  assert.doesNotMatch(playFrom(), /Apple Music/);
  assert.equal(store.settings.playFrom, 'apple');
  status('signedOut', { click: 1 });
  assert.match(playFrom(), /Apple Music/, 'installed but signed out keeps the choice');
  status('unavailable', { reason: 'helperAltered' });
  assert.doesNotMatch(playFrom(), /Apple Music/, 'altered files cannot play');
  assert.equal(store.settings.playFrom, 'apple');
  status('unavailable', { reason: 'configureFailed' });
  assert.match(playFrom(), /Apple Music/, 'a start that failed another way can be tried again, so the choice stays');
  store.settings.playFrom = saved;
});

// ---------- the search section ----------

test('without a connected account the search shows one line that opens Settings, no results and no spinner', () => {
  for (const [state, extra] of ROWS.filter(r => r[0] !== 'connected').map(r => [r[0], r[1]])) {
    status(state, extra);
    const html = viewSearch('hello');
    const box = section(html);
    // A player still starting has not said whether anybody is signed in.
    assert.equal(box, state === 'starting' || state === 'recovering'
      ? '<section class="sec" aria-label="Apple Music"><p class="scmsg" role="status">Starting Apple Music…</p></section>'
      : '<section class="sec" aria-label="Apple Music"><p class="scmsg">Apple Music isn&#39;t connected. <button class="textlink" data-act="appleSettings">Open Settings</button></p></section>', state);
    assert.doesNotMatch(box, /Searching|<table|spinner|aria-busy/, state);
  }
  env.take();
  assert.equal(apple.appleSearch('hello'), undefined);
  assert.deepEqual(env.take(), [], 'nothing is sent while the account is not connected');
});

test('a connected account searches Apple Music with the query, and the section follows the answer', () => {
  status('connected');
  env.take();
  apple.appleSearch('  hello world  ');
  assert.deepEqual(env.take(), [['appleSearch', { query: 'hello world' }]]);
  let html = section(viewSearch('hello world'));
  assert.match(html, /<h2>Apple Music<\/h2><\/div><p class="scmsg" role="status">Searching Apple Music…<\/p>/);
  assert.doesNotMatch(html, /<table/);
  results(nextQuery, [track('11', 'First'), track('12', 'Second', { album: null, durationMs: null })]);
  html = section(viewSearch('hello world'));
  assert.match(html, /<table class="tt covers" data-ctx="apple" aria-label="Apple Music songs">/);
  assert.equal((html.match(/<tr tabindex="0"/g) || []).length, 2);
  assert.ok(html.includes('First') && html.includes('Second'));
  assert.equal((html.match(/<button class="heart "/g) || []).length, 2, 'each Apple search row has a heart');
  assert.match(html, /<button class="heart " data-act="like" data-id="x\d+" data-like-key="apple:11" aria-pressed="false" aria-label="Like First in Banana and on Apple Music">/, 'Apple search hearts say where the like goes');
  assert.doesNotMatch(html, /Searching/, 'the spinner line is gone');
  // The rows queue what the host sent, through the existing path.
  const id = [...Lib.songs.values()].find(s => s.title === 'First').id;
  assert.equal(song(id).apple, true);
  assert.deepEqual(metaOf(id), { identity: { catalog: '11' }, title: 'First', artist: 'Artist', album: 'Album', durationMs: 180000 });
  // An answer with no songs says so.
  apple.appleSearch('nothing');
  results(nextQuery, []);
  assert.equal(section(viewSearch('nothing')), '<section class="sec" aria-label="Apple Music"><div class="sechead"><h2>Apple Music</h2></div><p class="scmsg">No Apple Music matches.</p></section>');
});

test('an answer settles only the search it names, and shows only under that search\'s own query', () => {
  status('connected');
  apple.appleSearch('one');
  const first = nextQuery;
  apple.appleSearch('two');
  const second = nextQuery;
  assert.notEqual(first, second);
  // The first search is still waiting, so its answer is taken, but it belongs to query one and never shows under two.
  results(first, [track('21', 'Answer of one')]);
  assert.doesNotMatch(section(viewSearch('two')), /Answer of one|<table/);
  assert.match(section(viewSearch('two')), /Searching Apple Music/);
  assert.match(section(viewSearch('one')), /Answer of one/);
  assert.doesNotMatch(section(viewSearch('one')), /Searching/);
  for (const queryId of [String(second), second + 0.5, second + 1, -1, null, undefined, [second], {}]) {
    results(queryId, [track('22', 'Wrong id')]);
    assert.doesNotMatch(section(viewSearch('two')), /Wrong id/, String(queryId));
  }
  onBridge({ op: 'appleSearchResults', payload: { queryId: second, tracks: [track('22', 'Camel case')] } });
  assert.doesNotMatch(section(viewSearch('two')), /Camel case/, 'the field is query_id');
  results(second, [track('23', 'Fresh')]);
  assert.match(section(viewSearch('two')), /Fresh/);
  assert.match(section(viewSearch('one')), /Answer of one/, 'the other query keeps its own rows');
  // A search that is settled has no id any more: a repeated or later answer cannot change it.
  assert.equal(apple.AP.pending.size, 0);
  results(second, [track('24', 'Replayed')]);
  results(first, [track('25', 'Replayed too')]);
  assert.doesNotMatch(section(viewSearch('two')) + section(viewSearch('one')), /Replayed/);
  // Nothing is shown for a query nobody asked, and an empty query asks nothing.
  assert.equal(section(viewSearch('never asked')), '');
  env.take();
  apple.appleSearch('');
  apple.appleSearch('   ');
  assert.deepEqual(env.take(), []);
});

// ---------- covers of the search rows ----------

const COVER_A = '/art/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg';
const COVER_B = '/art/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.png';
/* One token per item, the same each time it is named. */
const tokens = new Map();
const tokenOf = item => { if (!tokens.has(item)) tokens.set(item, (tokens.size + 1).toString(16).padStart(32, '0')); return tokens.get(item); };
const named = (queryId, id, art) => ({ generation: 7, page: { kind: 'search', query: queryId }, items: [{ slot: { kind: 'picture', role: 'song', id }, art: { token: tokenOf(queryId + ' ' + id), revision: 1, state: 'ready', artUrl: art } }] });
const cover = (queryId, id, art) => onBridge({ op: 'appleArtPage', payload: named(queryId, id, art) });
const imgs = html => [...html.matchAll(/<img alt="" src="([^"]*)"/g)].map(m => m[1]);
const songOf = catalog => [...Lib.songs.values()].find(s => s.apple && s.identity && s.identity.catalog === catalog);
/* Runs the timers that covers start, and says whether a song got another cover. */
function covered(fn) {
  const thumbs = () => JSON.stringify([...Lib.songs].map(([id, s]) => [id, s.thumb]));
  const before = thumbs();
  withTimers(timers => { fn(); for (const [f] of timers) f(); });
  return thumbs() !== before;
}

test('a cover reaches the row of its own search and track, and the page draws it from the local art route', () => {
  status('connected');
  apple.appleSearch('cover one');
  const id = nextQuery;
  results(id, [track('c1', 'Has cover'), track('c2', 'No cover'), track('c3', 'Late cover')]);
  const before = section(viewSearch('cover one'));
  assert.deepEqual(imgs(before), [], 'rows show the page\'s own cover until a picture arrives');
  assert.equal((before.match(/<span class="art "><svg/g) || []).length, 3);
  assert.equal(covered(() => { cover(id, 'c1', COVER_A); cover(id, 'c3', COVER_B); }), true);
  const after = section(viewSearch('cover one'));
  assert.deepEqual(imgs(after), [COVER_A, COVER_B]);
  assert.equal((after.match(/<span class="art "><svg/g) || []).length, 1, 'the row with no cover keeps its placeholder');
  assert.ok(after.indexOf(COVER_A) < after.indexOf('No cover') && after.indexOf('No cover') < after.indexOf(COVER_B), 'each picture sits in its own row');
  assert.equal(songOf('c1').art, COVER_A);
  assert.equal(songOf('c2').art, undefined);
  // The same cover again changes nothing.
  assert.equal(covered(() => cover(id, 'c1', COVER_A)), false);
  // Nothing remote is ever on the page.
  assert.doesNotMatch(section(viewSearch('cover one')), /https?:|mzstatic/);
});

test('a late cover for a replaced, pushed out or unfinished search never lands on another row', () => {
  status('connected');
  const quiet = covered;
  apple.appleSearch('stale');
  const old = nextQuery;
  results(old, [track('s1', 'Stale one')]);
  // The same words asked again start a new search with a new id; the old id is dead, also for its covers.
  apple.appleSearch('stale');
  const fresh = nextQuery;
  assert.notEqual(old, fresh);
  assert.equal(quiet(() => cover(old, 's1', COVER_A)), false, 'the replaced search');
  assert.equal(songOf('s1').art, undefined);
  // While the new search is still waiting, no cover can belong to it yet.
  assert.equal(quiet(() => cover(fresh, 's1', COVER_A)), false, 'a search that has not answered');
  assert.equal(songOf('s1').art, undefined);
  results(fresh, [track('s1', 'Stale one'), track('s2', 'Stale two')]);
  // A track the answer did not name, an id nobody asked and a search of other words are refused.
  assert.equal(quiet(() => cover(fresh, 's9', COVER_A)), false, 'a track the search did not return');
  assert.equal(quiet(() => cover(fresh + 1000, 's1', COVER_A)), false, 'a search nobody asked');
  apple.appleSearch('other words');
  const other = nextQuery;
  results(other, [track('o1', 'Other')]);
  assert.equal(quiet(() => cover(other, 's1', COVER_A)), false, 'a track of another search');
  assert.equal(songOf('s1').art, undefined);
  assert.equal(imgs(section(viewSearch('stale'))).length, 0);
  assert.equal(imgs(section(viewSearch('other words'))).length, 0);
  // The right id and track work.
  assert.equal(quiet(() => cover(fresh, 's2', COVER_B)), true);
  assert.deepEqual(imgs(section(viewSearch('stale'))), [COVER_B]);
  assert.deepEqual(imgs(section(viewSearch('other words'))), []);
  // Searches pushed out of the cache are dead too.
  for (let n = 0; n < apple.CACHE_LIMIT; n++) { apple.appleSearch('filler ' + n); results(nextQuery, [track('f' + n, 'Filler ' + n)]); }
  assert.equal(apple.searchOf('stale'), null);
  assert.equal(quiet(() => cover(fresh, 's1', COVER_B)), false, 'a search that left the cache');
  // Leaving the connected state drops every search, and covers with them.
  apple.appleSearch('last');
  const last = nextQuery;
  results(last, [track('l1', 'Last')]);
  status('unavailable');
  status('connected');
  assert.equal(quiet(() => cover(last, 'l1', COVER_A)), false, 'after the account left and came back');
});

test('a repeat search that brings a new cover path for the same song draws the new path, and queue art still wins', () => {
  status('connected');
  const COVER_C = '/art/cccccccccccccccccccccccccccccccc.jpg';
  const COVER_Q = '/art/dddddddddddddddddddddddddddddddd.jpg';
  apple.appleSearch('again');
  const first = nextQuery;
  results(first, [track('r1', 'Again one'), track('r2', 'Again two')]);
  covered(() => { cover(first, 'r1', COVER_A); cover(first, 'r2', COVER_B); });
  assert.deepEqual(imgs(section(viewSearch('again'))), [COVER_A, COVER_B]);
  // The same words again: the host downloaded an evicted cover once more and issued a new path for it.
  apple.appleSearch('again');
  const second = nextQuery;
  assert.notEqual(first, second);
  results(second, [track('r1', 'Again one'), track('r2', 'Again two')]);
  assert.equal(covered(() => cover(second, 'r1', COVER_C)), true);
  assert.equal(songOf('r1').thumb, COVER_C);
  assert.equal(songOf('r1').art, COVER_C, 'the row draws the new path');
  const html = section(viewSearch('again'));
  assert.ok(!html.includes(COVER_A), 'the old path is gone from the page');
  assert.deepEqual(imgs(html), [COVER_C, COVER_B], 'the other song keeps the cover it had');
  // The song plays: the art the queue entry brings wins over the thumbnail. A newer thumbnail changes the thumbnail only.
  LOCAL();
  snapshot(entry(71, 'r1', {}, { artUrl: COVER_Q }));
  assert.equal(song(S.cur.song).art, COVER_Q);
  apple.appleSearch('again');
  const third = nextQuery;
  results(third, [track('r1', 'Again one')]);
  covered(() => cover(third, 'r1', COVER_A));
  assert.equal(songOf('r1').thumb, COVER_A);
  assert.equal(songOf('r1').queueArt, COVER_Q);
  assert.equal(songOf('r1').art, COVER_Q, 'queue art still wins');
  // When the entry has no art any more, the newest thumbnail is drawn, not the first one.
  snapshot(entry(72, 'r1'));
  assert.equal(song(S.cur.song).art, COVER_A);
  assert.equal(song(S.cur.song).queueArt, undefined);
});

test('queue art belongs to its queue entry: when the entry leaves, a repeat search draws the new thumbnail', () => {
  status('connected');
  LOCAL();
  const COVER_Q2 = '/art/eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee.jpg';
  const COVER_N = '/art/ffffffffffffffffffffffffffffffff.jpg';
  apple.appleSearch('depart');
  const first = nextQuery;
  results(first, [track('d1', 'Depart one')]);
  covered(() => cover(first, 'd1', COVER_A));
  // The song plays with queue art, then another song takes its place: the entry is gone from the snapshot.
  snapshot(entry(91, 'd1', {}, { artUrl: COVER_Q2 }));
  assert.equal(songOf('d1').art, COVER_Q2);
  snapshot(entry(92, 'd2'));
  assert.equal(songOf('d1').queueArt, undefined, 'the departed entry takes its art with it');
  assert.equal(songOf('d1').art, COVER_A, 'the row goes back to its thumbnail');
  // Repeat the search; the host brings a new cover path.
  apple.appleSearch('depart');
  const second = nextQuery;
  results(second, [track('d1', 'Depart one')]);
  covered(() => cover(second, 'd1', COVER_N));
  assert.equal(songOf('d1').art, COVER_N);
  assert.deepEqual(imgs(section(viewSearch('depart'))), [COVER_N]);
  // The same holds when the queue closes, and an entry that stays keeps its art across snapshots.
  snapshot(entry(93, 'd1', {}, { artUrl: COVER_Q2 }));
  snapshot(entry(93, 'd1', {}, { artUrl: COVER_Q2 }));
  assert.equal(songOf('d1').art, COVER_Q2);
  onBridge({ op: 'snapshot', payload: { state: 'closed' } });
  assert.equal(songOf('d1').queueArt, undefined);
  assert.equal(songOf('d1').art, COVER_N);
  // A song in Up next that is not the current one holds no queue art either way.
  snapshot(entry(94, 'd2'), [entry(95, 'd1')]);
  assert.equal(songOf('d1').art, COVER_N);
});

test('a snapshot that changes a cover draws the open search page again: the real snapshot to page path', () => {
  status('connected');
  LOCAL();
  const COVER_P = '/art/1111111111111111111111111111111a.jpg';
  const COVER_Q3 = '/art/2222222222222222222222222222222b.jpg';
  const COVER_T = '/art/3333333333333333333333333333333c.jpg';
  apple.appleSearch('visible');
  const first = nextQuery;
  results(first, [track('v1', 'Visible one')]);
  covered(() => cover(first, 'v1', COVER_P));
  setRoute({ name: 'search', q: 'visible' });
  renderView();
  const page = () => env.el('#view').innerHTML;
  assert.ok(page().includes(COVER_P), 'the open page shows the thumbnail');
  // The song plays with queue art: the snapshot draws the page again with it.
  snapshot(entry(101, 'v1', {}, { artUrl: COVER_Q3 }));
  assert.ok(page().includes(COVER_Q3) && !page().includes(COVER_P), 'queue art is on the open page');
  // A repeat search brings a newer thumbnail; the queue art still wins on the page.
  apple.appleSearch('visible');
  const second = nextQuery;
  results(second, [track('v1', 'Visible one')]);
  covered(() => cover(second, 'v1', COVER_T));
  assert.ok(page().includes(COVER_Q3) && !page().includes(COVER_T));
  // The entry leaves: the same snapshot that drops it draws the page again with the newer thumbnail.
  snapshot(entry(102, 'v2'));
  assert.equal(songOf('v1').art, COVER_T);
  assert.ok(page().includes(COVER_T), 'the open page shows the newer thumbnail');
  assert.ok(!page().includes(COVER_Q3) && !page().includes(COVER_P), 'no old path stays on the page');
  // A snapshot that changes no cover does not draw the page again.
  const before = page();
  env.el('#view').innerHTML = 'untouched';
  snapshot(entry(103, 'v2'));
  assert.equal(page(), 'untouched');
  env.el('#view').innerHTML = before;
  setRoute({ name: 'home' });
});

test('a song that plays and is queued again keeps its cover, and an unchanged snapshot does not redraw the search page', () => {
  status('connected');
  LOCAL();
  const COVER_R = '/art/4444444444444444444444444444444d.jpg';
  const COVER_S = '/art/5555555555555555555555555555555e.jpg';
  apple.appleSearch('twice');
  const id = nextQuery;
  results(id, [track('t1', 'Twice one')]);
  covered(() => cover(id, 't1', COVER_R));
  setRoute({ name: 'search', q: 'twice' });
  renderView();
  const page = () => env.el('#view').innerHTML;
  const playing = () => entry(111, 't1', {}, { artUrl: COVER_S });
  const queued = () => entry(112, 't1');
  // The song plays, and the same song is also next in the queue. The entry that has the art decides.
  snapshot(playing(), [queued()]);
  assert.equal(songOf('t1').art, COVER_S, 'the playing entry keeps its cover');
  assert.equal(songOf('t1').queueArt, COVER_S);
  assert.ok(page().includes(COVER_S), 'the first snapshot drew the page with it');
  for (const order of [() => snapshot(playing(), [queued()]), () => snapshot(playing(), [queued()]), () => snapshot(playing(), [queued(), queued()])]) {
    env.el('#view').innerHTML = 'untouched';
    order();
    assert.equal(page(), 'untouched', 'an identical snapshot does not replace the search page');
    assert.equal(songOf('t1').art, COVER_S);
  }
  // The order of the entries does not matter: the queued entry first, the playing one after it.
  env.el('#view').innerHTML = 'untouched';
  onBridge({ op: 'snapshot', payload: { state: 'open', rev: 3, current: entry(113, 't2'), picks: [queued(), playing()], lane: [], playing: true, positionMs: 0, shuffle: false, repeat: 'off', canNext: true, hasHistory: false } });
  assert.equal(songOf('t1').art, COVER_S);
  assert.equal(page(), 'untouched');
  // When the playing entry goes and only the queued one stays, the song goes back to its thumbnail, and the page is drawn again.
  snapshot(entry(114, 't2'), [queued()]);
  assert.equal(songOf('t1').art, COVER_R);
  assert.ok(page().includes(COVER_R) && !page().includes(COVER_S));
  setRoute({ name: 'home' });
});

test('only a well formed cover with a local art path is taken', () => {
  status('connected');
  apple.appleSearch('shape');
  const id = nextQuery;
  results(id, [track('p1', 'Shape')]);
  const ok = named(id, 'p1', COVER_A), [{ slot, art }] = ok.items;
  const withArt = extra => ({ ...ok, items: [{ slot, art: { ...art, ...extra } }] });
  const withSlot = extra => ({ ...ok, items: [{ slot: { ...slot, ...extra }, art }] });
  const bad = [
    ...['https://is1-ssl.mzstatic.com/image/thumb/a/300x300bb.jpg', 'http://localhost/art/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg',
      '//localhost/art/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg', '/art/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA.jpg', '/art/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.gif',
      '/art/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg?x=1', '/art/../aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg', 'javascript:alert(1)',
      'data:image/png;base64,AAAA', BAD, COVER_A + ' ', 7, null, [COVER_A], undefined].map(artUrl => withArt({ artUrl })),
    withArt({ token: 'x' }), withArt({ token: art.token.toUpperCase() + 'g' }), withArt({ revision: -1 }), withArt({ state: 'sure' }),
    ...[1, '', 'has space', ['p1'], { catalog: 'p1' }, undefined].map(x => withSlot({ id: x })), withSlot({ role: 'album' }), withSlot({ kind: 'item' }),
    ...[String(id), id + 0.5, -1, [id], undefined].map(query => ({ ...ok, page: { kind: 'search', query } })),
    { ...ok, page: { kind: 'other', query: id } }, { ...ok, page: null }, { ...ok, generation: '7' }, { ...ok, items: 'x' }, { ...ok, items: [null, 7, []] },
    { ...ok, items: Array(65).fill(ok.items[0]) }, [id, 'p1', COVER_A], 'cover', 7, null, undefined, []
  ];
  for (const payload of bad) {
    assert.equal(covered(() => onBridge({ op: 'appleArtPage', payload })), false, JSON.stringify(payload));
    assert.equal(songOf('p1').art, undefined, JSON.stringify(payload));
    const clean = wire.cleanArtPage(payload);
    assert.ok(clean === null || !clean.items.length, JSON.stringify(payload));
  }
  assert.deepEqual(wire.cleanArtPage(ok), { generation: 7, page: { kind: 'search', query: id }, items: [{ slot: { role: 'song', id: 'p1' }, art: { token: art.token, revision: 1, state: 'ready', path: COVER_A, retryMs: 0 } }] });
  // A cover for the account that is not connected is not taken either.
  status('unavailable');
  assert.equal(covered(() => cover(id, 'p1', COVER_A)), false);
  status('connected');
});

test('search results never carry a picture address of their own, and an Apple song that plays keeps its row cover until the queue brings the art', () => {
  status('connected');
  // Track text with art fields of any kind is read as text only.
  const withArt = track('q1', 'Pics', { art: COVER_A, artUrl: COVER_A, art_url: COVER_A, artwork: 'https://is1-ssl.mzstatic.com/a.jpg', thumbnailUrl: COVER_A });
  assert.deepEqual(wire.cleanTracks([withArt]), [{ identity: { catalog: 'q1' }, title: 'Pics', artist: 'Artist', album: 'Album', durationMs: 180000, libraryId: null }]);
  apple.appleSearch('plays');
  const id = nextQuery;
  results(id, [withArt]);
  assert.equal(songOf('q1').art, undefined, 'no picture from the results themselves');
  covered(() => cover(id, 'q1', COVER_A));
  assert.equal(songOf('q1').art, COVER_A);
  // The song is queued and plays: the queue entry's art replaces the row cover, and the row cover comes back when it has none.
  LOCAL();
  snapshot(entry(61, 'q1', {}, { artUrl: COVER_B }));
  assert.equal(song(S.cur.song).art, COVER_B);
  snapshot(entry(62, 'q1'));
  assert.equal(song(S.cur.song).art, COVER_A, 'no entry art: the cover from the search stays');
  snapshot(entry(63, 'q2', {}));
  assert.equal(song(S.cur.song).art, undefined, 'a song with no cover anywhere has none');
  // A bad entry art falls back to the row cover as well.
  snapshot(entry(64, 'q1', {}, { artUrl: 'https://is1-ssl.mzstatic.com/a.jpg' }));
  assert.equal(song(S.cur.song).art, COVER_A);
});

test('a failure names its search: one search failing leaves the others waiting', () => {
  status('connected');
  apple.appleSearch('alpha');
  const alpha = nextQuery;
  apple.appleSearch('beta');
  const beta = nextQuery;
  const failed = (queryId, code) => onBridge({ op: 'appleSearchFailed', payload: { query_id: queryId, code } });
  failed(alpha, 'appleUnavailable');
  assert.match(section(viewSearch('alpha')), /<p class="scmsg warn" role="status">Apple Music isn&#39;t available right now\.<\/p>/);
  assert.match(section(viewSearch('beta')), /Searching Apple Music/);
  assert.equal(apple.searchOf('beta').state, 'searching');
  failed(beta, 'appleBusy');
  assert.match(section(viewSearch('beta')), /<p class="scmsg warn" role="status">Apple Music is busy\. Try again in a moment\.<\/p>/);
  assert.match(section(viewSearch('alpha')), /isn&#39;t available right now/, 'the first failure stays its own');
  // Ids that name no waiting search change nothing, and a settled search cannot fail again.
  apple.appleSearch('gamma');
  const gamma = nextQuery;
  for (const queryId of [alpha, beta, gamma + 1, String(gamma), gamma + 0.5, -1, null, undefined, {}]) failed(queryId, 'appleBusy');
  assert.equal(apple.searchOf('gamma').state, 'searching');
  onBridge({ op: 'appleSearchFailed', payload: { queryId: gamma, code: 'appleBusy' } });
  onBridge({ op: 'appleSearchFailed', payload: null });
  onBridge({ op: 'appleSearchFailed' });
  assert.equal(apple.searchOf('gamma').state, 'searching', 'the field is query_id');
  // A code the page does not know still ends that search, calmly.
  failed(gamma, 'somethingNew');
  assert.match(section(viewSearch('gamma')), /isn&#39;t available right now/);
  results(gamma, [track('26', 'After failure')]);
  assert.doesNotMatch(section(viewSearch('gamma')), /After failure/, 'a failed search is final');
});

test('a transport error never settles a search: the shared codes stay on the normal error path', () => {
  LOCAL();
  onBridge({ op: 'library', payload: localLibrary([{ id: 'al.tr', size: 1 }]) });
  status('connected');
  apple.appleSearch('waiting');
  const waiting = nextQuery;
  env.el('#toast').innerHTML = '';
  for (const code of ['bounds', 'notAllowed', 'appleBusy', 'appleUnavailable']) {
    onBridge({ op: 'error', payload: { code } });
    assert.equal(apple.searchOf('waiting').state, 'searching', code + ' is not the answer to a search');
  }
  // A local queue refusal is the generic error, shown as it always was.
  env.el('#toast').innerHTML = '';
  onBridge({ op: 'error', payload: { code: 'bounds' } });
  assert.match(env.el('#toast').innerHTML, /Banana could not do that/);
  env.el('#toast').innerHTML = '';
  onBridge({ op: 'error', payload: { code: 'notAllowed' } });
  assert.match(env.el('#toast').innerHTML, /Banana could not do that/);
  results(waiting, [track('27', 'Still answered')]);
  assert.match(section(viewSearch('waiting')), /Still answered/);
});

test('Back and Forward show the rows of the query on screen, restore what is cached and ask again for the rest', () => {
  status('connected');
  setRoute({ name: 'home' });
  backStack.length = fwdStack.length = 0;
  withTimers(timers => {
    const type = text => { onSearchInput(text); timers.filter(t => t[1] === 140).at(-1)[0](); };
    const view = () => env.el('#view').innerHTML;
    type('first search');
    results(nextQuery, [track('61', 'First rows')]);
    go({ name: 'home' });
    type('second search');
    results(nextQuery, [track('62', 'Second rows')]);
    assert.match(view(), /Second rows/);
    env.take();
    back();
    back();
    assert.match(view(), /first search/);
    assert.match(view(), /First rows/);
    assert.doesNotMatch(view(), /Second rows/, 'the rows of the other query are not shown');
    assert.deepEqual(env.take(), [], 'cached rows are restored without asking again');
    fwd();
    fwd();
    assert.match(view(), /second search/);
    assert.match(view(), /Second rows/);
    assert.doesNotMatch(view(), /First rows/);
    assert.deepEqual(env.take(), []);
    // A query pushed out of the cache is asked again when navigation comes back to it.
    for (let n = 0; n < apple.CACHE_LIMIT; n++) { go({ name: 'home' }); type('filler ' + n); results(nextQuery, []); }
    assert.equal(apple.searchOf('first search'), null);
    env.take();
    setRoute({ name: 'search', q: 'first search' });
    renderView({ keepFocus: true });
    assert.deepEqual(env.take(), [['appleSearch', { query: 'first search' }]], 'a redraw of an unasked query asks for it');
    assert.match(view(), /Searching Apple Music/);
    assert.doesNotMatch(view(), /Second rows|First rows/);
    results(nextQuery, [track('63', 'First rows again')]);
    assert.match(view(), /First rows again/);
    // A failed query is asked again on navigation, but not on a plain redraw.
    go({ name: 'home' });
    type('flaky');
    onBridge({ op: 'appleSearchFailed', payload: { query_id: nextQuery, code: 'appleUnavailable' } });
    assert.match(view(), /isn&#39;t available right now/);
    env.take();
    renderView({ keepFocus: true });
    assert.deepEqual(env.take(), [], 'a redraw does not retry a failure');
    go({ name: 'home' });
    back();
    assert.deepEqual(env.take(), [['appleSearch', { query: 'flaky' }]], 'coming back to a failed query asks again');
    assert.match(view(), /Searching Apple Music/);
  });
  assert.ok(apple.AP.cache.size <= apple.CACHE_LIMIT);
  setRoute({ name: 'home' });
  backStack.length = fwdStack.length = 0;
});

test('the timeout is final: an answer after it, or after any other end, cannot bring rows back', () => {
  status('connected');
  withTimers(timers => {
    apple.appleSearch('slow');
    const slow = nextQuery;
    const [f] = timers.find(([, t]) => t === apple.SEARCH_TIMEOUT_MS);
    assert.ok(apple.AP.pending.has(slow));
    f();
    assert.equal(apple.searchOf('slow').error, 'timeout');
    assert.equal(apple.AP.pending.has(slow), false, 'the id is retired when the search settles');
    results(slow, [track('71', 'Too late')]);
    assert.equal(apple.searchOf('slow').state, 'failed');
    assert.doesNotMatch(section(viewSearch('slow')), /Too late|<table/);
    assert.match(section(viewSearch('slow')), /didn&#39;t answer/);
    onBridge({ op: 'appleSearchFailed', payload: { query_id: slow, code: 'appleBusy' } });
    assert.equal(apple.searchOf('slow').error, 'timeout', 'a failure after the timeout changes nothing either');
    // A timer that fires after the search was answered does not turn it into a timeout, and answering stops the timer.
    const cleared = [], realClear = globalThis.clearTimeout;
    globalThis.clearTimeout = id => { cleared.push(id); };
    apple.appleSearch('quick');
    const quick = nextQuery;
    const [late] = timers.filter(([, t]) => t === apple.SEARCH_TIMEOUT_MS).at(-1);
    const timerId = timers.length;
    results(quick, [track('72', 'In time')]);
    globalThis.clearTimeout = realClear;
    assert.ok(cleared.includes(timerId), 'the timer of an answered search is stopped');
    late();
    assert.equal(apple.searchOf('quick').state, 'done');
    assert.match(section(viewSearch('quick')), /In time/);
    // Asking the same query again starts a new search with a new id; the old id is dead.
    apple.appleSearch('quick');
    const again = nextQuery;
    assert.notEqual(again, quick);
    results(quick, [track('73', 'Old id')]);
    assert.equal(apple.searchOf('quick').state, 'searching');
    results(again, [track('74', 'New id')]);
    assert.match(section(viewSearch('quick')), /New id/);
    assert.doesNotMatch(section(viewSearch('quick')), /Old id/);
    // Asking the same query again while the first is still waiting retires the first id at once.
    apple.appleSearch('twice');
    const firstAsk = nextQuery;
    apple.appleSearch('twice');
    const secondAsk = nextQuery;
    assert.equal(apple.AP.pending.has(firstAsk), false);
    assert.equal(apple.AP.pending.get(secondAsk), apple.searchOf('twice'));
    results(firstAsk, [track('75', 'First ask')]);
    assert.equal(apple.searchOf('twice').state, 'searching');
    results(secondAsk, [track('76', 'Second ask')]);
    assert.match(section(viewSearch('twice')), /Second ask/);
  });
});

test('results are bounded and cleaned: 25 at most, catalog identities only, text escaped', () => {
  status('connected');
  apple.appleSearch('many');
  const many = Array.from({ length: 40 }, (_, i) => track(String(300 + i), 'Row ' + i));
  results(nextQuery, [...many, track('900', 'After the cap')]);
  const html = section(viewSearch('many'));
  assert.equal((html.match(/<tr tabindex="0"/g) || []).length, 25);
  assert.doesNotMatch(html, /After the cap|Row 25</);
  apple.appleSearch('dirty');
  results(nextQuery, [
    track('401', BAD, { artist: BAD, album: BAD }),
    { identity: { local: 'l.' + '0'.repeat(32) }, title: 'A local file', artist: 'x', album: null, durationMs: 1 },
    { identity: { libraryUpload: 'i.abc' }, title: 'An upload', artist: 'x', album: null, durationMs: 1 },
    { identity: { catalog: 7 }, title: 'Numeric id', artist: 'x', album: null, durationMs: 1 },
    { identity: { catalog: '' }, title: 'Empty id', artist: 'x', album: null, durationMs: 1 },
    { identity: { catalog: 'has space' }, title: 'Space id', artist: 'x', album: null, durationMs: 1 },
    { identity: { catalog: '402', extra: 1 }, title: 'Two keys', artist: 'x', album: null, durationMs: 1 },
    { title: 'No identity' },
    track('403', ''), track('404', '   '),
    track('405', 'Twice'), track('405', 'Twice again'),
    null, 'text', 7, [],
    track('406', 'Huge', { durationMs: 1e12 }), track('407', 'Negative', { durationMs: -5 }), track('408', 'Text duration', { durationMs: '1000' })
  ]);
  const dirty = section(viewSearch('dirty'));
  assert.ok(dirty.includes(ESCAPED), 'hostile text is shown, escaped');
  assert.doesNotMatch(dirty, /<img src=x|onerror=alert\(1\)>/);
  for (const gone of ['A local file', 'An upload', 'Numeric id', 'Empty id', 'Space id', 'Two keys', 'No identity', 'Twice again']) assert.ok(!dirty.includes(gone), gone);
  for (const kept of ['Twice<', 'Huge', 'Negative', 'Text duration']) assert.ok(dirty.includes(kept), kept);
  const huge = [...Lib.songs.values()].find(s => s.title === 'Huge');
  assert.equal(huge.durationMs, 86400000, 'a duration is capped at a day');
  for (const t of ['Negative', 'Text duration']) assert.equal([...Lib.songs.values()].find(s => s.title === t).durationMs, 0, t);
  // The cleaner on its own: what the page keeps is plain data.
  assert.deepEqual(wire.cleanTracks([track('9', 'T', { artist: undefined, album: 'Al' })]), [{ identity: { catalog: '9' }, title: 'T', artist: '', album: 'Al', durationMs: 180000, libraryId: null }]);
  assert.deepEqual(wire.cleanTracks('nope'), []);
});

test('a catalog id is what the host takes: 1 to 64 of letters, digits, dot, underscore and dash, with a letter or a digit', () => {
  const good = ['1', 'a', 'A9', 'i.abc123', '1440107033', 'a.b-c_d', 'x'.repeat(64), '-1', '.a', '_9'];
  const bad = ['1<img>', 'a/b', 'a b', '..', '.', '...', '-', '_', '-_.', '', 'x'.repeat(65), 'a"b', 'a\'b', 'a&b', 'a?b', 'a\\b', 'a\u00e9', 'a\n', ' a', '1<script>', BAD];
  for (const id of good) assert.deepEqual(clean.cleanIdentity({ catalog: id }), { catalog: id }, id);
  for (const id of bad) assert.equal(clean.cleanIdentity({ catalog: id }), null, JSON.stringify(id));
  for (const id of bad) assert.equal(clean.cleanIdentity({ libraryUpload: id }), null, 'upload ' + JSON.stringify(id));
  assert.deepEqual(clean.cleanIdentity({ libraryUpload: 'i.abc' }), { libraryUpload: 'i.abc' });
  // In search results, such an entry is dropped; the good ones stay.
  status('connected');
  apple.appleSearch('ids');
  results(nextQuery, [...good.slice(0, 3).map(id => track(id, 'Good ' + id)), ...bad.slice(0, 8).map(id => track(id, 'Bad ' + id))]);
  const html = section(viewSearch('ids'));
  assert.equal((html.match(/<tr tabindex="0"/g) || []).length, 3);
  assert.doesNotMatch(html, /Bad |<img/);
  // In the queue, a track with such an id is not an Apple song and never reaches markup as an id.
  LOCAL();
  snapshot(entry(97, '1<img>', { title: 'Bad id in the queue' }));
  assert.equal(song(S.cur.song).apple, undefined);
  renderNP();
  assert.doesNotMatch(env.el('#np').innerHTML, /data-id="1<img>|data-song="1<img>/);
});

test('the search never waits for ever: a lost answer or a missing bridge each end in one calm line', () => {
  status('connected');
  withTimers(timers => {
    apple.appleSearch('lost');
    const [f, ms] = timers.find(([, t]) => t === apple.SEARCH_TIMEOUT_MS);
    assert.equal(ms, apple.SEARCH_TIMEOUT_MS);
    assert.match(section(viewSearch('lost')), /Searching Apple Music…/);
    f();
    const html = section(viewSearch('lost'));
    assert.match(html, /<p class="scmsg warn" role="status">Apple Music didn&#39;t answer\. Try again in a moment\.<\/p>/);
    assert.doesNotMatch(html, /Searching|<table/);
    // A timer of an older search never ends a newer one.
    apple.appleSearch('first');
    const [older] = timers.filter(([, t]) => t === apple.SEARCH_TIMEOUT_MS).at(-1);
    apple.appleSearch('second');
    older();
    assert.match(section(viewSearch('first')), /didn&#39;t answer/, 'its own timer ends it');
    assert.match(section(viewSearch('second')), /Searching Apple Music…/, 'and only it');
  });
  // No bridge answer id: one line, no endless wait.
  const real = window.banana.appleSearch;
  window.banana.appleSearch = () => null;
  apple.appleSearch('nobridge');
  assert.ok(section(viewSearch('nobridge')).includes('Apple Music isn&#39;t available right now.'));
  window.banana.appleSearch = real;
});

test('leaving the connected status drops the search, and a search typed earlier is sent once the account connects', () => {
  status('connected');
  apple.appleSearch('dropped');
  results(nextQuery, [track('41', 'Shown')]);
  assert.match(section(viewSearch('dropped')), /Shown/);
  status('starting');
  assert.doesNotMatch(section(viewSearch('dropped')), /Shown|<table/);
  assert.match(section(viewSearch('dropped')), /Starting Apple Music/);
  status('connected');
  assert.doesNotMatch(section(viewSearch('dropped')), /Shown/, 'old results do not come back');
  setRoute({ name: 'search', q: 'typed early' });
  status('signedOut', { click: 2 });
  env.take();
  status('connected');
  assert.deepEqual(env.take(), [['appleSearch', { query: 'typed early' }]]);
  setRoute({ name: 'search', q: 'https://soundcloud.com/artist/track' });
  status('starting');
  status('connected');
  assert.deepEqual(env.take(), [], 'a pasted SoundCloud link is not an Apple search');
  setRoute({ name: 'search', q: '' });
  status('starting');
  status('connected');
  assert.deepEqual(env.take(), []);
});

test('typing a search sends one Apple search with the plain search, clipped like it, and stops for links and empty text', () => {
  status('connected');
  setRoute({ name: 'search', q: 'seed' });
  env.take();
  const type = text => withTimers(timers => { onSearchInput(text); for (const [f] of timers.splice(0)) f(); });
  type('lofi beats');
  assert.deepEqual(env.take(), [['search', { query: 'lofi beats' }], ['appleSearch', { query: 'lofi beats' }]]);
  const long = '\u00e9'.repeat(200);
  type(long);
  const calls = env.take();
  assert.deepEqual(calls.map(c => c[0]), ['search', 'appleSearch']);
  for (const [, payload] of calls) assert.ok(new TextEncoder().encode(payload.query).length <= wire.MAX_QUERY_BYTES);
  assert.equal(calls[0][1].query, calls[1][1].query, 'both searches carry the same text');
  type('soundcloud.com/artist/track');
  assert.deepEqual(env.take(), []);
  type('   ');
  assert.deepEqual(env.take(), []);
  assert.equal(apple.searchOf('   '), null);
});

test('Apple transport refusals are a calm toast; the shared codes are the normal error, even after a sign in', () => {
  // The host has answered for the library and the settings, so a generic error is the user's to see.
  LOCAL();
  onBridge({ op: 'library', payload: localLibrary([{ id: 'al.err', size: 1 }]) });
  status('connected');
  const toast = () => env.el('#toast').innerHTML;
  env.el('#toast').innerHTML = '';
  onBridge({ op: 'error', payload: { code: 'appleUnavailable' } });
  assert.equal(toast(), '<span>' + esc(words.ERROR_TOASTS.appleUnavailable) + '</span>');
  onBridge({ op: 'error', payload: { code: 'appleBusy' } });
  assert.equal(toast(), '<span>' + esc(words.ERROR_TOASTS.appleBusy) + '</span>');
  assert.deepEqual(Object.keys(words.ERROR_TOASTS), ['appleUnavailable', 'appleBusy']);
  // bounds and notAllowed are shared with every other request: they stay the generic error, also while a sign in is waiting.
  status('signedOut', { click: 11 });
  apple.appleSignIn(true);
  env.el('#toast').innerHTML = '';
  onBridge({ op: 'error', payload: { code: 'notAllowed' } });
  assert.match(toast(), /Banana could not do that/);
  onBridge({ op: 'error', payload: { code: 'bounds' } });
  assert.match(toast(), /Banana could not do that/);
  assert.deepEqual(acts(card()), ['waiting'], 'the token is spent, so the button waits for the fresh status the host sends');
  status('signedOut', { click: 12, reason: 'signInFailed' });
  assert.deepEqual(acts(card()), ['accountConnect'], 'the next status brings the button back');
  env.take();
});

// ---------- queue, Now playing and the bar ----------

const LOCAL = () => onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 0, skipped: {} } } });

test('an Apple play intent is pending: clock held, Pause shown, Starting... shown, and snapshots never rewind', () => {
  LOCAL();
  status('connected');
  const cur = entry(201, '950', { title: 'First Apple Song', artist: 'Apple Artist' });
  const queued = [entry(202, '951')];
  // Pending core snapshot: play intent exists but MusicKit has not confirmed playback yet.
  snapshot(cur, queued, { playing: false, playPending: true, positionMs: 0 });
  assert.equal(S.playing, false, 'the clock does not run before confirmation');
  assert.equal(S.playPending, true);
  assert.equal(S.posMs, 0);
  S.at -= 5000;
  assert.equal(position(), 0, 'the position is held while playback is pending');
  assert.match(nowHtml(song(S.cur.song)), /<span class="starting" role="status">Starting\.\.\.<\/span>/);
  assert.equal(barCache.playing, true, 'the transport action stays Pause while pending');
  // Confirmation starts the clock from the held position; stale zero metadata snapshots never rewind it.
  snapshot(cur, queued, { playing: true, playPending: false, positionMs: 0 });
  assert.equal(S.playing, true);
  assert.equal(S.playPending, false);
  S.at -= 2000;
  const running = position();
  assert.ok(running >= 1900, String(running));
  for (let i = 0; i < 3; i += 1) snapshot(cur, queued, { playing: true, playPending: false, positionMs: 0 });
  assert.equal(S.playing, true);
  assert.ok(position() >= running, `metadata snapshots did not rewind the Apple clock: ${position()} < ${running}`);
  assert.doesNotMatch(nowHtml(song(S.cur.song)), /Starting\.\.\./);
  // Another Apple item starts a new pending position; a genuine paused snapshot clears pending and shows Play.
  const second = entry(203, '952', { title: 'Second Apple Song' });
  snapshot(second, [], { playing: false, playPending: true, positionMs: 1000 });
  assert.equal(S.playPending, true);
  assert.equal(S.posMs, 1000);
  assert.equal(barCache.playing, true);
  snapshot(second, [], { playing: false, playPending: false, positionMs: 1000 });
  assert.equal(S.playing, false);
  assert.equal(S.playPending, false);
  assert.equal(barCache.playing, false, 'a genuine pause shows Play');
});

test('a new lower Apple position sample corrects the clock while repeated metadata snapshots never rewind it', () => {
  LOCAL();
  status('connected');
  const cur = entry(301, '960', { title: 'Long Apple Song', artist: 'Apple Artist' });
  snapshot(cur, [], { playing: true, playPending: false, positionMs: 38000 });
  assert.equal(S.posMs, 38000);
  S.at -= 1000;
  assert.ok(position() >= 39000, String(position()));
  // A different position for the same Apple item is a new sample from the core: a real correction down is applied.
  snapshot(cur, [], { playing: true, playPending: false, positionMs: 12000 });
  assert.equal(S.posMs, 12000, 'a lower position sample corrects an overestimated clock');
  assert.ok(position() < 12500, String(position()));
  S.at -= 1000;
  const running = position();
  assert.ok(running >= 13000, String(running));
  // Metadata-only snapshots repeat the core position: they never rewind the already-running clock.
  for (let i = 0; i < 3; i += 1) snapshot(cur, [], { playing: true, playPending: false, positionMs: 12000 });
  assert.ok(position() >= running, `metadata snapshots rewound the Apple clock: ${position()} < ${running}`);
  // Another real lower sample is still applied.
  S.at -= 1000;
  snapshot(cur, [], { playing: true, playPending: false, positionMs: 5000 });
  assert.equal(S.posMs, 5000, 'a later correction down is applied too');
  assert.ok(position() < 5500, String(position()));
});

test('an Apple item uses the existing rows: its art only from the local art route, no like, no recents', () => {
  LOCAL();
  status('connected');
  snapshot(entry(51, '800', { title: BAD, artist: BAD, album: BAD }, { artUrl: ART }), [entry(52, '801', { title: 'Next one' })]);
  const cur = song(S.cur.song);
  assert.equal(cur.apple, true);
  assert.equal(cur.art, ART);
  assert.equal(S.up[0].song && song(S.up[0].song).art, undefined, 'only the current item has art');
  renderNP();
  const np = env.el('#np').innerHTML;
  assert.ok(np.includes('src="' + ART + '"'), 'the art path is the local one');
  assert.ok(np.includes(ESCAPED) && !np.includes('<img src=x'), 'host text is escaped');
  assert.doesNotMatch(np, /data-act="like"/);
  assert.doesNotMatch(np, /data-route="(?:artist|album)"/, 'no artist or album page for a catalog item');
  assert.ok(nowHtml(cur).includes(ESCAPED) && !nowHtml(cur).includes('<img src=x'));
  assert.match(nowHtml(cur), /src="\/art\/0123456789abcdef0123456789abcdef\.jpg"/);
  // Recently played (on since 0.2.0) lists it for Jump back in; it is still not counted as a play.
  assert.equal(store.recent.includes(S.cur.song), RECENT_SONGS.on);
  assert.equal(store.songPlays[S.cur.song], undefined);
  // Anything else as artUrl is not an image: the page draws its own cover.
  for (const bad of ['https://is1-ssl.mzstatic.com/x/300x300.jpg', 'http://localhost/art/0123456789abcdef0123456789abcdef.jpg', '/art/0123456789ABCDEF0123456789abcdef.jpg', '/art/0123456789abcdef0123456789abcdef.gif', '/art/0123456789abcdef.jpg', '/art/../x.jpg', '/art/0123456789abcdef0123456789abcdef.jpg?x=1', 'javascript:alert(1)', 'data:image/png;base64,AAAA', BAD, 7, null, ['/art/x'], ART + ' ']) {
    snapshot(entry(53, '802', {}, { artUrl: bad }));
    assert.equal(song(S.cur.song).art, undefined, String(bad));
    assert.doesNotMatch(nowHtml(song(S.cur.song)), /<img/, String(bad));
  }
  snapshot(entry(54, '803'));
  assert.equal(song(S.cur.song).art, undefined, 'no artUrl, no art');
});

test('each Apple reason shows its text with Skip and Retry on the current item and on Up next', () => {
  LOCAL();
  status('connected');
  const wanted = {
    notInStorefront: 'Not available in your Apple Music region',
    subscriptionInactive: 'Your Apple Music subscription isn\'t active',
    authorizationExpired: 'Apple Music needs you to sign in again',
    restricted: 'Apple Music refused to play this song as restricted. This comes from Apple\'s playback server, not from a Banana setting.',
    connection: 'Couldn\'t reach Apple Music'
  };
  // The helper forces MusicKit's web restrictions flag off like Cider, so what is left is Apple's playback server
  // refusing the song. The line states that refusal only and never blames the listener's settings.
  assert.doesNotMatch(wanted.restricted, /Screen Time|Content Restrictions|music\.apple\.com|sign(?:ing)? out|parental|your settings|account settings|turn(?:ing)? (?:them )?off/i);
  assert.match(wanted.restricted, /^Apple Music refused to play this song as restricted\./);
  assert.match(wanted.restricted, /comes from Apple's playback server, not from a Banana setting\.$/);
  assert.doesNotMatch(wanted.restricted, /explicit/i, 'CONTENT_RESTRICTED is not only about explicit ratings');
  assert.equal(reasonShort('restricted'), 'Blocked by Apple');
  // Up next: the short status of an unavailable row sits beside Skip and Retry in about 75px, so it wraps to a second line
  // instead of being cut to "Blocked by ..." (measured whole at 1366x900, panel 300 and 340px, zoom 90 to 120%).
  const css = read('ui/styles/player.css');
  const rule = (/\n\.uprow \.warn\{([^}]*)\}/.exec(css) || [])[1] || '';
  assert.match(rule, /white-space:normal/, 'the Up next status may wrap');
  assert.match(rule, /-webkit-line-clamp:2/, 'at most two lines');
  assert.doesNotMatch(rule, /nowrap/);
  assert.deepEqual(Object.keys(wanted).sort(), [...wire.QUEUE_REASONS].sort());
  const down = (id, catalog, reason) => entry(id, catalog, {}, { availability: { state: 'unavailable', reason } });
  let n = 60;
  for (const [reason, text] of Object.entries(wanted)) {
    assert.equal(reasonText(reason), text, reason);
    assert.ok(Object.prototype.hasOwnProperty.call(QUEUE_REASON_TEXT, reason));
    const cur = down(++n, 'a' + n, reason), pick = down(++n, 'b' + n, reason);
    snapshot(cur, [pick], { canNext: true });
    renderNP();
    const np = env.el('#np').innerHTML;
    assert.ok(np.includes('<span class="warn" role="status">' + esc(text) + '</span>'), reason + ' on Now playing');
    assert.match(np, /<button class="mini" data-act="skipCur">Skip<\/button><button class="mini" data-act="retryU" data-key="\d+">Retry<\/button>/, reason);
    const row = /<div class="uprow"[^]*?<\/div>/.exec(np.slice(np.indexOf('class="uplist"')))[0];
    assert.ok(row.includes(esc(text)), reason + ' in the Up next tooltip and screen-reader text');
    assert.match(row, /data-act="skipU" data-key="\d+">Skip<\/button><button class="mini" data-act="retryU" data-key="\d+">Retry<\/button>/, reason);
    const bar = nowHtml(song(S.cur.song));
    const short = reasonShort(reason);
    if (short === text) {
      assert.ok(bar.includes('<span class="warn">' + esc(text) + '</span>'), reason + ' in the bar');
    } else {
      assert.ok(
        bar.includes('<span class="warn" title="' + esc(text) + '"><span aria-hidden="true">' + esc(short) + '</span><span class="sr">' + esc(text) + '</span></span>'),
        reason + ' shows a short label with the full tooltip and accessible sentence in the bar'
      );
      assert.ok(short.length <= 24, reason + ': the short visible label fits the narrow bar and queue rows');
    }
    assert.match(bar, /data-act="skipCur"[^>]*>Skip<\/button><button class="mini" data-act="retryU"/, reason);
  }
  assert.equal(reasonText('notInStorefrontt'), 'Unavailable', 'unknown reasons stay generic');
});

test('an Apple item is still an Apple item after the host swaps in a library', () => {
  LOCAL();
  status('connected');
  snapshot(entry(70, '850', { title: 'Keeps its mark' }), [entry(71, '851', { title: 'Second' })]);
  const before = S.cur.song;
  onBridge({ op: 'library', payload: localLibrary([{ id: 'al.one', size: 2 }]) });
  assert.equal(S.cur.song, before, 'the same page song');
  assert.equal(song(S.cur.song).apple, true);
  renderNP();
  assert.doesNotMatch(env.el('#np').innerHTML, /data-act="like"/);
  // A library song that shares nothing with it is untouched.
  assert.ok([...Lib.songs.values()].filter(s => !s.apple).every(s => s.apple === undefined));
});

test('a catalog item of the demo library is not an Apple song, even while Apple Music is on', () => {
  status('connected');
  onBridge({ op: 'settings', payload: { mode: 'demo', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 0, skipped: {} } } });
  onBridge({ op: 'library', payload: { demo: true, artists: [], albums: [], songs: [], playlists: [] } });
  assert.equal(H.settings.mode, 'demo');
  snapshot(entry(99, 'demo-song-1'));
  assert.equal(song(S.cur.song).apple, undefined);
  renderNP();
  assert.doesNotMatch(env.el('#np').innerHTML, /data-act="like"/, 'Now playing has no heart');
  assert.match(nowHtml(song(S.cur.song)), /data-act="like"/, 'the demo keeps its like button in the play bar');
  // The card and the search line still follow the status in the demo.
  status('notSetUp');
  assert.match(card(), /Apple Music isn&#39;t set up on this PC/);
  LOCAL();
  onBridge({ op: 'library', payload: localLibrary([{ id: 'al.back', size: 1 }]) });
});

test('local-only controls are locked while an Apple item plays, with the existing locked style', () => {
  LOCAL();
  status('connected');
  snapshot(entry(80, '860'));
  assert.equal(song(S.cur.song).apple, true);
  // The format choices are in a list that opens; with it open, every one is faded and says why.
  setListOpen('fmt', true);
  const audio = sectionHtml('audio') + sectionHtml('playback');
  setListOpen('fmt', false);
  for (const key of words.LOCAL_ONLY_KEYS) {
    const lock = lockOf(key);
    assert.deepEqual(lock && lock.note, words.APPLE_LOCK_NOTE, key);
    assert.match(audio, new RegExp('data-set="' + key + '"[^>]*(?: disabled data-locked="true")'), key + ' is disabled and marked locked');
  }
  assert.ok(audio.includes(esc(words.APPLE_LOCK_NOTE)));
  // The equalizer is locked too, with its own sentence about Apple Music. Its preset and bands hide while it is off.
  for (const key of ['eq', 'eqPreset', 'eqBands']) assert.ok(lockOf(key), key + ' is locked');
  assert.match(audio, /data-set="eq"[^>]*(?: disabled data-locked="true")/, 'eq is disabled and marked locked');
  assert.doesNotMatch(audio, /data-drop="eqPreset"|data-set="eqBands"/);
  assert.equal(lockOf('eq').note, SOUND_NOTES.apple);
  assert.ok(audio.includes(esc(SOUND_NOTES.apple)));
  assert.equal(lockOf('eq').value, false, 'the value shown is the real one');
  assert.deepEqual(words.LOCAL_ONLY_KEYS.filter(k => !(k in ENGINE_LOCKS)), [], 'every local-only key is one the engine already locks');
  // Keys that are not local-only are left alone.
  for (const key of ['theme', 'accent', 'showNowPlaying', 'reduceMotion']) assert.equal(lockOf(key), null, key);
  // A local song brings back the usual notes.
  snapshot({ entry: { id: 81, track: { identity: { local: 'l.' + '1'.repeat(32) }, title: 'Local', artist: 'x', album: null, durationMs: 1000 } }, availability: { state: 'confirmed' } });
  assert.equal(song(S.cur.song).apple, undefined);
  assert.equal(lockOf('eq').note, LATER_NOTE, 'a host with no sound support keeps the usual note');
  assert.ok(sectionHtml('audio').includes(esc(LATER_NOTE)));
  assert.ok(!sectionHtml('audio').includes(esc(words.APPLE_LOCK_NOTE)));
  assert.ok(!sectionHtml('audio').includes(esc(SOUND_NOTES.apple)));
});

test('an open Settings window follows the song: it locks when an Apple item starts and unlocks when it ends', () => {
  LOCAL();
  status('connected');
  snapshot(entry(90, '870'));
  const dialog = env.el('#settings');
  dialog.querySelector = sel => sel === '.sbody' ? { scrollTop: 0 } : null;
  snapshot({ entry: { id: 91, track: { identity: { local: 'l.' + '2'.repeat(32) }, title: 'Local', artist: 'x', album: null, durationMs: 1000 } }, availability: { state: 'confirmed' } });
  dialog.open = true;
  dialog.innerHTML = 'stale';
  snapshot(entry(92, '871'));
  const gapless = () => new RegExp('id="dsc-gapless">' + esc(NEXT_SONG_NOTE).replace(/[.]/g, '\\.')).test(dialog.innerHTML);
  assert.ok(gapless(), 'the open window was redrawn for the Apple song');
  snapshot({ entry: { id: 93, track: { identity: { local: 'l.' + '2'.repeat(32) }, title: 'Local', artist: 'x', album: null, durationMs: 1000 } }, availability: { state: 'confirmed' } });
  assert.ok(!gapless(), 'and back to normal');
  dialog.open = false;
});

test('Apple song rows use shared context menus and the Banana local like path in the page wiring', () => {
  const main = read('ui/js/main.js');
  assert.match(main, /import \{[^}]*\bisNativeContextTarget\b[^}]*\bopenContextMenuFor\b[^}]*\} from '\.\/rowMenus\.js';/);
  assert.match(read('ui/js/rowMenus.js'), /appleContextTarget/);
  assert.match(read('ui/js/actions.js'), /store\.appleLikes/);
  assert.match(main, /import \{likeCurrentShortcut, newPlaylist, toggleLike\} from '\.\/actions\.js';/, 'the page uses the shared like path for the L shortcut');
 assert.match(main, /case 'like': likeCurrentShortcut\(\); return true;/, 'L goes through likeCurrentShortcut, which likes Apple catalog songs too');
  assert.match(read('ui/js/host/preview.js'), /if \(!every && \(s\.sc \|\| s\.apple\)\) return;/, 'Apple items still stay out of local recents and plays, unless recently played from every source is on');
});

// ---------- the contract module and the strings ----------

test('the contract module holds the message names, fields and enum values the host agreed', () => {
  assert.deepEqual(wire.WIRE.in, { signIn: 'appleSignIn', signOut: 'appleSignOut', retry: 'appleRetry', search: 'appleSearch', artist: 'appleArtist', artistPlay: 'appleArtistPlay', artistMotion: 'appleArtistMotion', mix: 'appleMix', station: 'appleStation', favorite: 'appleFavorite', libraryWrite: 'appleLibraryWrite', browse: 'appleBrowse', hiResArt: 'appleHiResArt', artDemand: 'appleArtDemand', artMiss: 'appleArtMiss' });
  assert.deepEqual(wire.WIRE.out, { status: 'appleStatus', results: 'appleSearchResults', searchFailed: 'appleSearchFailed', artistPage: 'appleArtistPage', artistFailed: 'appleArtistFailed', artistPlay: 'appleArtistPlay', artistMotion: 'appleArtistMotion', mix: 'appleMix', mixFailed: 'appleMixFailed', station: 'appleStation', stationFailed: 'appleStationFailed', favorite: 'appleFavorite', libraryWrite: 'appleLibraryWrite', trackArtists: 'appleTrackArtists', browseState: 'appleBrowseState', browsePage: 'appleBrowsePage', playlistGenreKey: 'applePlaylistGenreKey', browseFailed: 'appleBrowseFailed', browseMeta: 'appleBrowseMeta', hiResArt: 'appleHiResArt', artBindings: 'appleArtBindings', artPage: 'appleArtPage', artState: 'appleArtState' });
  assert.deepEqual(wire.WIRE.field, { click: 'click', query: 'query', queryId: 'query_id', tracks: 'tracks', state: 'state', reason: 'reason', artUrl: 'artUrl', code: 'code', trackId: 'id', coverUrl: 'art_url', artist: 'artist', request: 'request' });
  assert.deepEqual(wire.STATES, ['notSetUp', 'notInstalled', 'starting', 'recovering', 'cdmUnavailable', 'unavailable', 'signedOut', 'connected']);
  assert.deepEqual(wire.REASONS, ['dataDirUnusable', 'anotherInstance', 'configureFailed', 'helperAltered', 'tokenInvalid', 'tokenExpired', 'tokenExpiring', 'backupSignIn', 'helperFailing', 'noComponents', 'cdmTimeout', 'cdmRejected', 'signInCancelled', 'signInDenied', 'signInUnsupported', 'signInFailed', 'signOutFailed']);
  assert.deepEqual(wire.ERRORS, ['appleUnavailable', 'appleBusy', 'bounds', 'notAllowed']);
  assert.deepEqual([wire.MAX_QUERY_BYTES, wire.MAX_RESULTS], [256, 25]);
  assert.deepEqual(wire.QUEUE_REASONS, ['notInStorefront', 'subscriptionInactive', 'authorizationExpired', 'restricted', 'connection']);
  // Every state the host can send has a line; the page has no state the host does not send.
  assert.deepEqual(Object.keys(words.STATE_LINES).sort(), [...wire.STATES].sort());
  assert.deepEqual(wire.cleanStatus({ state: 'signedOut', click: 4, reason: 'signInDenied' }), { state: 'signedOut', reason: 'signInDenied', click: 4 });
  assert.deepEqual(wire.cleanStatus({ state: 'connected', click: 4 }), { state: 'connected' });
  assert.deepEqual(wire.cleanStatus({ state: 'connected', reason: 'somethingNew' }), { state: 'connected' }, 'an unknown reason is dropped');
  assert.deepEqual(wire.cleanStatus({ state: 'unavailable', reason: BAD }), { state: 'unavailable' });
  assert.equal(wire.cleanStatus({ state: 'toString' }), null);
  assert.equal(wire.cleanStatus(Object.create({ state: 'connected' })), null, 'an inherited state is not a state');
  assert.equal(wire.clipQuery('  a  '), 'a');
  assert.equal(new TextEncoder().encode(wire.clipQuery('\u20ac'.repeat(200))).length <= 256, true);
});

test('every sentence the page says about Apple Music is plain prose: no dashes, no emoji, no stray spaces', () => {
  const sentences = [
    ...Object.values(words.STATE_LINES), words.SETUP_NOTE, words.TOKEN_RESTART_NOTE, words.NO_TOKEN_NOTE, words.SIGNING_IN_NOTE, ...Object.values(words.REASON_LINES),
    ...Object.values(words.SEARCH_LINES), ...Object.values(words.ERROR_TOASTS), words.APPLE_LOCK_NOTE,
    ...wire.QUEUE_REASONS.map(reasonText), 'Retry', 'Sign in', 'Sign out', 'Open Settings'
  ];
  assert.ok(sentences.length > 40);
  for (const s of sentences) {
    assert.doesNotMatch(s, /[\u2012-\u2015\u2212]|--/, 'dash in: ' + s);
    assert.doesNotMatch(s, /\p{Extended_Pictographic}/u, 'emoji in: ' + s);
    assert.equal(s, s.trim(), 'padding in: ' + s);
    assert.doesNotMatch(s, /\s{2,}/, 'double space in: ' + s);
    assert.match(s, /^[A-Z]/, 'starts with a capital: ' + s);
  }
  for (const file of ['ui/js/apple.js', 'ui/js/logic/appleText.js', 'ui/js/logic/appleWire.js', 'tests/ui/apple.test.mjs']) {
    const src = read(file);
    assert.doesNotMatch(src, /[\u2012-\u2015\u2212]/, file + ' has a long dash');
    assert.doesNotMatch(src, /\p{Extended_Pictographic}/u, file + ' has an emoji');
  }
});

test('the Apple page code keeps the page rules: no inline code, no direct bridge, no remote art', () => {
  for (const file of ['ui/js/apple.js', 'ui/js/logic/appleText.js', 'ui/js/logic/appleWire.js']) {
    const src = read(file);
    assert.doesNotMatch(src, /window\s*\.\s*banana|\bstyle\s*=|\son[a-z]+\s*=|innerHTML\s*=|https?:\/\//i, file);
  }
});

test('leaving the page ends the waiting timers, so a test run does not hang on them', () => {
  status('notInstalled');
  assert.equal(apple.AP.pending.size, 0);
  assert.equal(apple.AP.cache.size, 0);
  assert.equal(apple.AP.waiting, null);
});

// ---------- the Accounts row before the player has answered ----------

test('the Accounts row offers Connect only once the player says nobody is signed in', () => {
  for (const state of ['starting', 'recovering']) {
    status(state);
    assert.match(card(), /Starting Apple Music/);
    assert.doesNotMatch(card(), /accountConnect/);
    assert.match(card(), /class="kib working"/);
  }
  // A player that does not start says so on the row, which has Retry.
  status('unavailable', { reason: 'helperFailing' });
  assert.match(card(), /The Apple Music player keeps stopping/);
  assert.doesNotMatch(card(), /Starting|accountConnect/);
  assert.match(card(), /data-act="appleRetry" aria-label="Retry"/);
  status('signedOut', { click: 7 });
  assert.match(card(), /aria-label="Apple Music, not connected"[^]*data-act="accountConnect" data-service="apple" aria-label="Connect Apple Music"/);
  assert.doesNotMatch(card(), /class="ksm"/, 'the tile says it, with no second line');
  // The row gives the reason beside Connect.
  status('signedOut', { reason: 'backupSignIn', click: 8 });
  assert.match(card(), /using its backup connection[^]*sign in once more[^]*data-act="accountConnect" data-service="apple" aria-label="Connect Apple Music"/);
  status('connected');
  assert.match(card(), /aria-label="Apple Music, connected"[^]*aria-label="Disconnect Apple Music"[^>]*data-ask="accountDisconnect/);
  assert.doesNotMatch(card(), /data-act="accountDisconnect"/, 'it asks first');
});
