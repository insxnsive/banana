// What the page renders: host text is always escaped, and the Wave 5 copy and controls stay as shipped.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { installEnv, localId, localLibrary, onMac } from './env.mjs';

const env = installEnv();
const { LIB, SET, onBridge, played } = await import('../../ui/js/host.js');
// The fake host never answers the first library and settings requests, so mark both as already received;
// host messages must not add catch-up requests to the calls these tests check.
LIB.got = true; SET.got = true;
const { Lib, S, H, store, loadLibrary, songPlays } = await import('../../ui/js/state.js');
const { DEMO } = await import('../../ui/js/demo.js');
const { viewHome } = await import('../../ui/js/views/home.js');
const { viewLibrary, viewLiked } = await import('../../ui/js/views/library.js');
const { viewAlbum } = await import('../../ui/js/views/album.js');
const { viewPlaylist } = await import('../../ui/js/views/playlist.js');
const { viewArtist } = await import('../../ui/js/views/artist.js');
const { viewSearch } = await import('../../ui/js/views/search.js');
const { renderNav, renderPlaylists } = await import('../../ui/js/views/sidebar.js');
const { route, setRoute } = await import('../../ui/js/router.js');
const shared = await import('../../ui/js/views/shared.js');
const measureCols = () => shared.measureCols();
const cols = () => [shared.shelfCols, shared.circleCols];
const { renderNP } = await import('../../ui/js/player/nowplaying.js');
const { nowHtml } = await import('../../ui/js/player/bar.js');
const { sectionHtml, SECTIONS, isLocked, lockOf, valueOf, settingControl, setSetting } = await import('../../ui/js/views/settings.js');
const { setListOpen } = await import('../../ui/js/views/settingsKit.js');
const { LINE_ORDERS, cleanDiscordPreview, discordPreviewState, lineOrderMenu, resetDiscordPreview, setDiscordPreviewMode } = await import('../../ui/js/views/integrations.js');
const { closeMenu } = await import('../../ui/js/ui/menu.js');
const { DISCORD_CHOICES, ENGINE_LOCKS, LATER_NOTE, ALWAYS_ON_NOTE, GAPLESS_NOTE } = await import('../../ui/js/logic/settingsModel.js');
const { live } = await import('../../ui/js/host.js');
const { applyMotion, initMotion, shouldReduce } = await import('../../ui/js/motion.js');
const { MARK_SMALL, MARK_MEDIUM, MARK, icon } = await import('../../ui/js/ui/icons.js');
const { toast } = await import('../../ui/js/ui/toast.js');

const BAD = '"><button data-act="rescan">x</button><img src=x onerror=alert(1)>';
const ESCAPED = '&quot;&gt;&lt;button data-act=&quot;rescan&quot;&gt;x&lt;/button&gt;&lt;img src=x onerror=alert(1)&gt;';
const assertEscaped = (html, where) => {
  assert.ok(!html.includes('<button data-act="rescan">'), where + ': raw markup from host text');
  assert.ok(!html.includes('<img src=x'), where + ': raw image from host text');
  assert.ok(html.includes(ESCAPED), where + ': the hostile text is shown, escaped');
};

test('the demo library offers Add to library; local music does not', () => {
  loadLibrary(DEMO);
  assert.match(viewAlbum('al.shoreline'), /data-act="libToggle"/);
  onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [BAD], scan: { state: 'idle', songs: 2, skipped: {} } } });
  assert.doesNotMatch(viewAlbum('al.shoreline'), /libToggle/);
});

test('host text is escaped in every view, panel and dialog', () => {
  const id = n => localId(n);
  onBridge({ op: 'library', payload: {
    local: true,
    artists: [{ id: 'ar.bad', name: BAD, avatar: ['#111111', '#222222', '#333333'] }],
    albums: [{ id: 'al.bad', title: BAD, artistId: 'ar.bad', genre: BAD, released: '2020', added: '2026-01-01', cover: ['orb', '#111111', '#222222', '#333333'], songIds: [id(1), id(2)] }],
    songs: [1, 2].map(n => ({ id: id(n), title: BAD, artistId: 'ar.bad', albumId: 'al.bad', durationMs: 1000, identity: { local: id(n) } })),
    playlists: [{ id: 'pl.bad', title: BAD, cover: ['orb', '#111111', '#222222', '#333333'], songIds: [id(1)] }]
  } });
  assert.equal(Lib.songs.get(id(1)).title, BAD);
  store.likes.add(id(1));
  const track = n => ({ identity: { local: id(n) }, title: BAD, artist: BAD, album: BAD, durationMs: 1000 });
  onBridge({ op: 'snapshot', payload: { state: 'open', current: { entry: { id: 1, track: track(1) }, availability: { state: 'confirmed' } }, lane: [{ entry: { id: 2, track: track(2) }, availability: { state: 'queued' } }], picks: [], playing: false, position_ms: 0 } });
  assertEscaped(viewHome(), 'home');
  assertEscaped(viewLibrary(), 'library');
  assertEscaped(viewLiked(), 'liked songs');
  assertEscaped(viewAlbum('al.bad'), 'album');
  assertEscaped(viewPlaylist('pl.bad'), 'playlist');
  assertEscaped(viewArtist('ar.bad'), 'artist');
  assertEscaped(viewSearch(BAD), 'search');
  onBridge({ op: 'searchResults', payload: { queryId: 0, tracks: [track(2)] } });
  assertEscaped(viewSearch('x'), 'search results');
  renderPlaylists(); assertEscaped(env.el('#pllist').innerHTML, 'sidebar playlists');
  renderNP(); assertEscaped(env.el('#np').innerHTML, 'Now playing');
  assertEscaped(nowHtml(Lib.songs.get(S.cur.song)), 'player bar');
  assert.doesNotMatch(nowHtml(Lib.songs.get(S.cur.song)), /nowin|nowfix|class="now un"/, 'an available song keeps the shipped bar markup');
  assertEscaped(sectionHtml('library'), 'settings folders');
  toast(BAD); assertEscaped(env.el('#toast').innerHTML, 'toast');
  onBridge({ op: 'prompt', payload: { id: 9, source: { title: BAD }, total: 2, already_queued: 1, surviving_picks: 0 } });
  assertEscaped(env.el('#keep').innerHTML, 'keep queue prompt');
  onBridge({ op: 'notice', payload: { kind: { kind: 'removed', title: BAD } } });
  assertEscaped(env.el('#toast').innerHTML, 'notice');
});

test('an unavailable current song shows its reason with Skip and Retry', () => {
  const track = n => ({ identity: { local: localId(n) }, title: 'Song', durationMs: 1000 });
  onBridge({ op: 'snapshot', payload: { state: 'open', current: { entry: { id: 7, track: track(1) }, availability: { state: 'unavailable', reason: 'fileMissing' } }, lane: [{ entry: { id: 8, track: track(2) }, availability: { state: 'queued' } }], picks: [], can_next: true } });
  const bar = nowHtml(Lib.songs.get(S.cur.song));
  assert.match(bar, /<span class="warn">File not found<\/span>/);
  assert.match(bar, /<button class="mini" data-act="skipCur">Skip<\/button><button class="mini" data-act="retryU" data-key="7">Retry<\/button>/);
  // One inner row the bar can restack in narrow windows; the buttons stay together after the text.
  assert.match(bar, /^<div class="now un" id="barNow"><div class="nowin">.*<div class="ar ellipsis"><span class="warn">File not found<\/span><\/div><\/div><span class="nowfix"><button class="mini" data-act="skipCur">Skip<\/button><button class="mini" data-act="retryU" data-key="7">Retry<\/button><\/span><\/div><button class="heart "[^]*<\/button><\/div>$/);
  renderNP();
  assert.match(env.el('#np').innerHTML, /<div class="npwarn"><span class="warn" role="status">File not found<\/span><button class="mini" data-act="skipCur">Skip/);
  onBridge({ op: 'snapshot', payload: { state: 'open', current: { entry: { id: 7, track: track(1) }, availability: { state: 'unavailable', reason: 'decodeFailed' } }, lane: [], picks: [], can_next: false } });
  assert.match(nowHtml(Lib.songs.get(S.cur.song)), /data-act="skipCur" disabled>Skip/, 'Skip waits for a next song');
});

test('settings say what Banana really does', () => {
  assert.doesNotMatch(sectionHtml('playback') + sectionHtml('audio'), /Saved for later/, 'no control pretends to save a setting the engine ignores');
  const lib = sectionHtml('library');
  assert.match(lib, /id="dsc-watchFolders">Not available on this PC\.<\/span><span class="ksp"><\/span><button type="button" class="ksw" role="switch" data-set="watchFolders" aria-checked="false"[^>]* disabled data-locked="true">/);
  assert.match(lib, /id="dsc-preferEmbedded">Used before cover\.jpg; changing this rescans your library\. Always on for now\.<\/span><span class="ksp"><\/span><button type="button" class="ksw" role="switch" data-set="preferEmbedded" aria-checked="true"[^>]* disabled data-locked="true">/);
  const sys = sectionHtml('system');
  assert.match(sys, /data-set="keepInTray" aria-checked="true"/, 'the host owns keep in tray');
  assert.match(sys, /data-set="openAtStartup" aria-checked="false"[^>]* disabled data-locked="true"/);
  assert.equal(H.settings.mode, 'local');
});

test('Open Banana when Windows starts is the host switch: live and as the system says, locked where the host cannot', () => {
  const base = { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 0, skipped: {} } };
  const press = () => settingControl({ dataset: { set: 'openAtStartup' }, disabled: false, getAttribute: () => 'switch', setAttribute() {} });
  const startup = () => /<button type="button" class="ksw" role="switch" data-set="openAtStartup"[^>]*>/.exec(sectionHtml('system'))[0];
  // Windows says it is off: the switch is live, shows off, and one press asks the host to turn it on.
  onBridge({ op: 'settings', payload: { ...base, openAtStartup: false, locked: ['discord', 'autoUpdate'] } });
  assert.match(startup(), /aria-checked="false"/);
  assert.doesNotMatch(startup(), /disabled|data-locked/);
  env.take();
  press();
  assert.deepEqual(env.take(), [['setSetting', { key: 'openAtStartup', value: true }]]);
  // Nothing changes on the page until the host answers with what Windows now says.
  assert.match(startup(), /aria-checked="false"/);
  onBridge({ op: 'settings', payload: { ...base, openAtStartup: true, locked: ['discord', 'autoUpdate'] } });
  assert.match(startup(), /aria-checked="true"/);
  env.take();
  press();
  assert.deepEqual(env.take(), [['setSetting', { key: 'openAtStartup', value: false }]]);
  // The host cannot register Banana here (not Windows, or the registry cannot be read): locked off with the reason.
  onBridge({ op: 'settings', payload: { ...base, openAtStartup: false, locked: ['openAtStartup', 'discord', 'autoUpdate'] } });
  assert.match(startup(), /aria-checked="false"[^>]* disabled data-locked="true"/);
  assert.match(sectionHtml('system'), /Not available on this PC\./);
  env.take();
  press();
  assert.deepEqual(env.take(), [], 'a locked switch sends nothing');
  // A host that never sends the field leaves it locked too, whatever its locked list says.
  onBridge({ op: 'settings', payload: { ...base, locked: [] } });
  assert.match(startup(), /aria-checked="false"[^>]* disabled data-locked="true"/);
  assert.deepEqual(lockOf('openAtStartup'), { value: false, note: 'Not available on this PC.' });
  // Discord presence is locked honestly when the host lists it as locked, and live when available.
  assert.deepEqual(lockOf('discord'), { value: false, note: 'Not available on this PC.' });
  onBridge({ op: 'settings', payload: { ...base, discord: false, locked: ['discord', 'autoUpdate'] } });
  assert.deepEqual(lockOf('discord'), { value: false, note: 'Not available in this build.' });
  onBridge({ op: 'settings', payload: { ...base, discord: false, locked: ['autoUpdate'] } });
  const discordSw = () => /<button type="button" class="ksw" role="switch" data-set="discord"[^>]*>/.exec(sectionHtml('integrations'))[0];
  assert.match(discordSw(), /aria-checked="false"/);
  assert.doesNotMatch(discordSw(), /disabled|data-locked/);
  env.take();
  settingControl({ dataset: { set: 'discord' }, disabled: false, getAttribute: () => 'switch', setAttribute() {} });
  assert.deepEqual(env.take(), [['setSetting', { key: 'discord', value: true }]]);
  onBridge({ op: 'settings', payload: { ...base, discord: true, locked: ['autoUpdate'] } });
  assert.match(discordSw(), /aria-checked="true"/);
});

// Every id once, and each description a control points to is on the page.
function idsAreUnique(html, name) {
 const ids = [...html.matchAll(/ id="([^"]+)"/g)].map(m => m[1]);
 assert.deepEqual(ids.filter((id, i) => ids.indexOf(id) !== i), [], name + ': ids used twice');
 for (const m of html.matchAll(/aria-describedby="([^"]+)"/g)) assert.ok(ids.includes(m[1]), name + ': ' + m[1] + ' describes a control');
}
test('Integrations holds Discord and its choices, which the host owns, and the Last.fm add-on\'s row', () => {
 const card = { smallImage: 'logo', time: 'bar', order: 'songArtistAlbum', memberName: 'song', whenPaused: 'show', cover: true, bananaButton: true, songButton: true, openSongIn: 'match', liveLyrics: false };
 const settings = extra => onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 0, skipped: {} }, discord: true, discordCard: card, locked: ['autoUpdate'], ...extra } });
 const page = () => sectionHtml('integrations');
 const controls = key => [...page().matchAll(new RegExp('<(?:button|select)\\b[^>]*data-set="' + key + '"[^>]*>', 'g'))].map(m => m[0]);
 const keys = Object.keys(DISCORD_CHOICES);
 const press = (key, val) => settingControl({ dataset: { set: key, val }, disabled: false, getAttribute: () => val === undefined ? 'switch' : 'radio', setAttribute() {} });
 settings();
 assert.doesNotMatch(sectionHtml('system'), /Discord/, 'the switch moved here from System');
 for (const key of keys) {
  if (key === 'discordOrder') assert.match(page(), /data-act="lineOrderMenu"[^>]*aria-label="Line order: Song, artist, album"/);
  else assert.ok(controls(key).length, key);
  for (const c of controls(key)) assert.doesNotMatch(c, / disabled/, key);
 }
 idsAreUnique(page(), 'integrations');
 for (const key of ['discord', 'discordLiveLyrics']) assert.match(controls(key)[0], new RegExp('aria-describedby="dsc-' + key + '"'));
 assert.equal(page().split('They can lag').length - 1, 2, 'the Live lyrics note: once in its mark, once for the switch');
 // Short labels and no descriptions; the old long names stay the controls' accessible names.
 assert.doesNotMatch(page(), /class="ld"/);
 for (const [label, name] of [['Album cover', 'Show album cover'], ['Member list', 'Name in the member list'], ['Open song', 'Open Song button'], ['Listen on Banana', 'Listen on Banana button']]) {
  assert.match(page(), new RegExp('>' + label + '</span>'));
  assert.match(page(), new RegExp('aria-label="' + name + '"'));
 }
 assert.match(controls('discord')[0], /aria-label="Show what I am playing on Discord"/);
 // Every value a control offers is one the host takes, and the default is the one shown.
 for (const [key, [, values]] of Object.entries(DISCORD_CHOICES)) {
  assert.equal(valueOf(key), values[0], key);
  const offered = key === 'discordOrder' ? LINE_ORDERS.map(([id]) => id) : controls(key).map(c => /data-val="([^"]+)"/.exec(c)?.[1]).filter(Boolean);
  // Apple Music is offered only where Banana has it, as everywhere else.
  if (typeof values[0] === 'string') assert.deepEqual(offered, key === 'discordOpenIn' ? values.filter(v => v !== 'apple') : values, key);
 }
 // The line orders keep their wording, and the current one names and shows on its button.
 assert.doesNotMatch(page(), /<select data-set="discordOrder"/);
 for (const [, label] of LINE_ORDERS) assert.ok(label);
 assert.match(page(), /<button type="button" class="kdd w124" data-act="lineOrderMenu" aria-haspopup="menu" aria-expanded="false" aria-label="Line order: Song, artist, album" data-tip><span class="kddv"><span class="kord">(<svg[\s\S]*?<\/svg>){3}<\/span>/);
 // A saved Apple Music choice still shows as chosen.
 settings({ discordCard: { ...card, openSongIn: 'apple' } });
 assert.match(page(), /data-set="discordOpenIn" data-val="apple" aria-checked="true"[^>]*aria-label="Apple Music"/);
 settings();
 // One choice goes out by its own name, and the page waits for the host's answer.
 env.take();
 press('discordCover');
 press('discordSmallImage', 'artist');
 setSetting('discordOrder', 'albumArtistSong');
 setSetting('discordOrder', 'songSongSong');
 assert.deepEqual(env.take(), [{ cover: false }, { smallImage: 'artist' }, { order: 'albumArtistSong' }].map(value => ['setSetting', { key: 'discordCard', value }]));
 assert.equal(valueOf('discordCover'), true);
 // Without the Open song button there is nothing to choose for it.
 settings({ discordCard: { ...card, cover: false, songButton: false } });
 assert.equal(valueOf('discordCover'), false);
 assert.deepEqual(controls('discordOpenIn'), []);
 // The switch off: everything under the Discord row is gone, and the choices keep their saved values.
 settings({ discord: false, discordCard: { ...card, time: 'passed' } });
 assert.doesNotMatch(controls('discord')[0], / disabled/);
 for (const key of keys) assert.deepEqual(controls(key), [], key);
 assert.doesNotMatch(page(), /igbody|Preview/);
 assert.equal(valueOf('discordTime'), 'passed');
 // Turning it on shows them again, fading in once.
 settings({ discordCard: { ...card, time: 'passed' } });
 assert.match(page(), /class="igbody reveal/);
 assert.doesNotMatch(page(), /class="igbody reveal/);
 // Discord cannot show the time left on a Listening card, so it is not offered.
 assert.doesNotMatch(page(), /Time left|data-val="left"/);
 // No Discord in this build, or a host that does not know the choices: locked.
 settings({ discord: false, locked: ['discord', 'autoUpdate'] });
 assert.match(controls('discord')[0], / disabled data-locked="true"/);
 assert.match(page(), /Not available in this build\./);
 for (const bad of [undefined, { ...card, time: 'clock' }]) {
  settings({ discordCard: bad });
  for (const key of keys) assert.ok(isLocked(key), key);
 }
 env.take();
 press('discordCover');
 assert.deepEqual(env.take(), [], 'a locked control sends nothing');
 // Last.fm keeps Discord's row shape; without its add-on it says what it sends.
 assert.match(page(), /<span class="ktile no lastfm" role="img" aria-label="Last\.fm, not connected"[\s\S]*Last\.fm<\/span><button type="button" class="kmark" aria-label="Sends your [^<]*Spotify songs, and the one playing now\."/);
 assert.match(page(), /href="https:\/\/www\.last\.fm\/"[^>]*>Powered by AudioScrobbler/);
});

test('every setting the host owns survives the page\'s check of the settings message', async () => {
 const { HOST_KEYS } = await import('../../ui/js/state.js');
 const { cleanSettings } = await import('../../ui/js/logic/settingsModel.js');
 const base = { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false };
 for (const value of [true, false]) {
  const sent = { ...base, ...Object.fromEntries(HOST_KEYS.map(key => [key, value])) };
  const kept = cleanSettings(sent);
  // A switch whose key is dropped here always draws as off, whatever the host says.
  for (const key of HOST_KEYS) assert.equal(kept[key], value, key);
 }
});

test('Line order opens Banana\'s own menu from its button, checks the current choice and sends the same card value', () => {
 const card = { smallImage: 'logo', time: 'bar', order: 'songArtistAlbum', memberName: 'song', whenPaused: 'show', cover: true, bananaButton: true, songButton: true, openSongIn: 'match', liveLyrics: false };
 const settings = extra => onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 0, skipped: {} }, discord: true, discordCard: card, locked: ['autoUpdate'], ...extra } });
 const page = () => sectionHtml('integrations');
 settings();
 assert.match(page(), /<button type="button" class="kdd w124" data-act="lineOrderMenu" aria-haspopup="menu" aria-expanded="false" aria-label="Line order: Song, artist, album"/);
 // The app's own menu: radio items in today's order and wording, the current one checked.
 const btn = { disabled: false, attrs: {}, getBoundingClientRect: () => ({ left: 900, right: 1000, top: 300, bottom: 336 }), setAttribute(k, v) { this.attrs[k] = v; }, focus() { this.focused = true; } };
 env.el('#menu').offsetWidth = 220; env.el('#menu').offsetHeight = 250;
 globalThis.innerWidth = 1280; globalThis.innerHeight = 820;
 lineOrderMenu(btn);
 const menu = env.el('#menu');
 assert.equal(menu.hidden, false);
 assert.equal(menu.dataset.kind, 'kit');
 assert.equal(menu.style.left, '780px', 'the menu right edge sits on the button right edge');
 assert.equal(menu.style.top, '342px', 'the menu sits 6px under the button');
 assert.equal(btn.attrs['aria-expanded'], 'true');
 assert.equal(btn.focused, undefined, 'the menu item, not the button, takes focus while open');
 const html = menu.innerHTML;
 assert.deepEqual([...html.matchAll(/data-mi="([^"]+)"/g)].map(m => m[1]), LINE_ORDERS.map(([id]) => id));
 assert.deepEqual([...html.matchAll(/<span class="mi-t">([^<]+)<\/span>/g)].map(m => m[1]), LINE_ORDERS.map(([, label]) => label));
 assert.equal((html.match(/role="menuitemradio"/g) || []).length, 6);
 assert.match(html, /<button role="menuitemradio" aria-checked="true" tabindex="-1" data-mi="songArtistAlbum"><span class="mi-ic"><span class="kord">[\s\S]*?<span class="mi-t">Song, artist, album<\/span><svg[^>]*class="tick"/);
 assert.equal((html.match(/aria-checked="true"/g) || []).length, 1);
 // Picking an option sends the same Discord card value as the old select, and only for a real order.
 env.take();
 menu._onPick('albumArtistSong');
 assert.deepEqual(env.take(), [['setSetting', { key: 'discordCard', value: { order: 'albumArtistSong' } }]]);
 env.take();
 menu._onPick('notAnOrder');
 assert.deepEqual(env.take(), []);
 closeMenu();
 assert.equal(btn.attrs['aria-expanded'], 'false');
 // The host answers with the new card: the button names and shows the choice, and the menu checks it.
 settings({ discordCard: { ...card, order: 'albumArtistSong' } });
 assert.match(page(), /aria-label="Line order: Album, artist, song"/);
 lineOrderMenu(btn);
 assert.match(menu.innerHTML, /<button role="menuitemradio" aria-checked="true" tabindex="-1" data-mi="albumArtistSong">/);
 closeMenu();
 // Locked (Discord choices locked with the switch): nothing opens.
 settings({ discord: false, locked: ['discord', 'autoUpdate'] });
 menu.hidden = true;
 lineOrderMenu({ ...btn, disabled: false });
 assert.equal(menu.hidden, true, 'a locked key opens nothing');
 lineOrderMenu({ ...btn, disabled: true });
 assert.equal(menu.hidden, true, 'a disabled button opens nothing');
 // The button and menu carry the design sizes shipped in the settings stylesheet.
 const css = readFileSync(new URL('../../ui/styles/settings.css', import.meta.url), 'utf8');
 assert.match(css, /\.kdd\.w124\{width:124px\}/);
 assert.match(css, /#menu\[data-kind="kit"\]:has\(\.kord\)\{width:268px\}/);
 assert.doesNotMatch(sectionHtml('integrations'), /data-set="discordOrder"/);
});

test('the Discord preview draws what the desktop would send, playing or paused, and only switches the preview', () => {
 const card = { smallImage: 'logo', time: 'bar', order: 'songArtistAlbum', memberName: 'song', whenPaused: 'show', cover: true, bananaButton: true, songButton: true, openSongIn: 'match', liveLyrics: false };
 onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 0, skipped: {} }, discord: true, discordCard: card, locked: ['autoUpdate'] } });
 const NOW = 1_800_000_000_000, LOGO = 'https://x.test/logo.png', SMALL = 'https://x.test/small.png', COVER = 'https://is1-ssl.mzstatic.com/x/cover.jpg/300x300bb.jpg';
 const art = '/art/' + 'ab'.repeat(16) + '.png';
 const send = payload => onBridge({ op: 'discordPreview', payload });
 const playing = { type: 2, status_display_type: 2, details: 'Lovers Rock', state: 'TV Girl', assets: { large_image: COVER, large_text: 'Who Really Cares', small_image: SMALL, small_text: 'Banana' }, timestamps: { start: NOW - 84_000, end: NOW + 129_000 }, buttons: [{ label: 'Listen on Banana', url: 'https://github.com/banana-music/banana' }, { label: 'Open Song', url: 'https://music.apple.com/song/1' }] };
 const paused = { ...playing, state: 'TV Girl \u00b7 Paused', timestamps: undefined };
 const preview = () => /<section class="igpreview"[\s\S]*<\/section>/.exec(sectionHtml('integrations'))?.[0] || '';
 // No song yet: no preview, and the options take the whole width.
 send(null);
 assert.equal(preview(), '');
 assert.match(sectionHtml('integrations'), /class="igbody solo"/);
 send({ playing, paused, advancing: false, now: NOW, art, cover: COVER, logo: LOGO, smallLogo: SMALL });
 resetDiscordPreview();
 let p = preview();
 assert.match(p, /<div class="dcline first">Lovers Rock<\/div><div class="dcline">TV Girl<\/div><div class="dcline">Who Really Cares<\/div>/);
 assert.match(p, new RegExp('<img alt="" src="' + art + '">'), 'the cover Banana holds, not the web address');
 assert.doesNotMatch(p, /mzstatic|x\.test/, 'no web address reaches the page');
 assert.match(p, /class="dcsmall dcwave"><span class="bn-np bn-np--s"/, 'the still mark, not the playing one');
 assert.match(p, /<span class="dcnow">1:24<\/span>[\s\S]*<span>3:33<\/span>/);
 assert.match(p, /<span class="dcbutton">Listen on Banana<\/span><span class="dcbutton">Open Song<\/span>/);
 assert.match(p, /Listening to Lovers Rock/);
 assert.match(p, /data-val="playing" aria-checked="true"/);
 // Paused: the paused activity, with no time; the wave stands still. Nothing is sent to the host.
 env.take();
 setDiscordPreviewMode('paused');
 p = preview();
 assert.deepEqual(env.take(), []);
 assert.match(p, /TV Girl \u00b7 Paused/);
 assert.doesNotMatch(p, /dcbar|elapsed/);
 assert.match(p, /class="dcsmall dcwave"><span class="bn-np bn-np--s"/, 'the same picture while paused');
 assert.equal(discordPreviewState().mode, 'paused');
 // Hidden while paused: Discord shows nothing, and the member list says Online.
 send({ playing, paused: null, advancing: false, now: NOW, art, cover: COVER, logo: LOGO, smallLogo: SMALL });
 p = preview();
 assert.match(p, /Nothing shows while paused/);
 assert.match(p, /Online/);
 // Opening the page starts on Playing again.
 resetDiscordPreview();
 assert.equal(discordPreviewState().mode, 'playing');
 // Elapsed only, the logo as the cover, the artist's picture, the member list naming Banana, one button.
 const other = { ...playing, status_display_type: 0, assets: { large_image: LOGO, large_text: 'Who Really Cares', small_image: 'https://is1-ssl.mzstatic.com/x/artist.jpg/300x300bb.jpg' }, timestamps: { start: NOW - 84_000 }, buttons: [{ label: 'Listen on Banana', url: 'https://github.com/banana-music/banana' }] };
 send({ playing: other, paused, advancing: false, now: NOW, art, cover: COVER, logo: LOGO, smallLogo: SMALL });
 p = preview();
 assert.match(p, /class="dccover dclogo"/);
 assert.match(p, /class="dcsmall dcartist"><svg/);
 assert.doesNotMatch(p, /dcartist">[^]*?<img/, 'the drawn figure until Banana holds the picture');
 const face = '/art/' + 'cd'.repeat(16) + '.jpg';
 send({ playing: other, paused, advancing: false, now: NOW, art, artistArt: face, cover: COVER, logo: LOGO, smallLogo: SMALL });
 assert.match(preview(), new RegExp('class="dcsmall dcartist haspic"><svg[^]*?</svg><img alt="" src="' + face + '"></span>'));
 assert.equal(cleanDiscordPreview({ playing, now: NOW, artistArt: 'https://i1.sndcdn.com/a.jpg' }).artistArt, null, 'only the app\'s own art path');
 send({ playing: other, paused, advancing: false, now: NOW, art, cover: COVER, logo: LOGO, smallLogo: SMALL });
 assert.match(p, /<span class="dcnow">1:24<\/span> elapsed/);
 assert.doesNotMatch(p, /dcbar/);
 assert.match(p, /Listening to Banana/);
 assert.equal((p.match(/class="dcbutton"/g) || []).length, 1);
 // A payload the page cannot read shows no preview.
 for (const bad of [{ playing: 'x', now: NOW }, { playing, now: 'soon' }, []]) {
  send(bad);
  assert.equal(preview(), '', JSON.stringify(bad));
 }
 assert.equal(cleanDiscordPreview({ playing: { ...playing, details: 'x'.repeat(999) }, now: NOW }).playing.details.length, 256);
 // Before anything has played, the desktop's sample song is drawn like any song, and Playing and Paused stand alone under it.
 send({ playing, paused, advancing: false, sample: true, now: NOW, art: null, cover: COVER, logo: LOGO, smallLogo: SMALL });
 p = preview();
 assert.match(p, /<div class="igmode"><div class="kseg"/);
 assert.match(p, /<div class="dcline first">Lovers Rock<\/div>/);
 assert.match(sectionHtml('integrations'), /class="igbody"/, 'the preview keeps its column');
 assert.doesNotMatch(p, /sample/i);
 send(null);
});

test('the artwork choice belongs to the host: live when the host sends it, honestly fixed when it does not', () => {
  const settings = extra => onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 2, skipped: {} }, ...extra } });
  const control = () => /<button type="button" class="ksw" role="switch" data-set="preferEmbedded"[^>]*>/.exec(sectionHtml('library'))[0];
  // A host that does not send the choice: the cover inside the file first, locked, with the reason.
  settings({});
  assert.match(control(), /aria-checked="true"[^>]* disabled data-locked="true"/);
  assert.equal(valueOf('preferEmbedded'), true);
  env.take();
  settingControl({ dataset: { set: 'preferEmbedded' }, disabled: false, getAttribute: () => 'switch', setAttribute() {} });
  assert.deepEqual(env.take(), [], 'a locked switch sends nothing');
  // A host that sends it: the switch shows the host's value and is not locked.
  settings({ preferEmbedded: true });
  assert.match(control(), /aria-checked="true"/);
  assert.doesNotMatch(control(), /disabled|data-locked/);
  assert.match(sectionHtml('library'), /changing this rescans your library\.<\/span>/);
  assert.doesNotMatch(sectionHtml('library'), /Always on for now\.<\/span><span class="ksp"><\/span><button type="button" class="ksw" role="switch" data-set="preferEmbedded"/);
  // A click asks the host and the page does not move until the host answers.
  settingControl({ dataset: { set: 'preferEmbedded' }, disabled: false, getAttribute: () => 'switch', setAttribute() {} });
  assert.deepEqual(env.take(), [['setSetting', { key: 'preferEmbedded', value: false }]]);
  assert.match(control(), /aria-checked="true"/);
  settings({ preferEmbedded: false });
  assert.match(control(), /aria-checked="false"/);
  settingControl({ dataset: { set: 'preferEmbedded' }, disabled: false, getAttribute: () => 'switch', setAttribute() {} });
  assert.deepEqual(env.take(), [['setSetting', { key: 'preferEmbedded', value: true }]]);
  // Anything that is not a boolean is ignored, so the switch falls back to the fixed truth.
  settings({ preferEmbedded: 'no' });
  assert.match(control(), /aria-checked="true"[^>]* disabled data-locked="true"/);
});

// R2 content views (HANDOFF stills 01-09).
test('an album keeps the count in its header and ends with the release date and length', () => {
  loadLibrary(DEMO);
  const html = viewAlbum('al.shoreline');
  assert.match(html, /class="chip">7 songs</);
  assert.match(html, /class="listcount sr"[^>]*>7 songs</);
  // Shoreline: released 2019-04-12, 7 songs, 1,533 s.
  assert.match(html, /<\/table><div class="albfoot">12 April 2019 · 26 min<\/div>$/);
});

test('the Liked songs nav icon is drawn at the smaller HANDOFF size', () => {
  renderNav();
  const nav = env.el('#nav').innerHTML;
  assert.equal((nav.match(/class="ic-sm"/g) || []).length, 1);
  assert.match(nav, /<svg class="ic-sm"[^>]*>[^]*?<\/svg><span>Liked songs<\/span>/);
});

test('selected nav icons are filled and Library plays its bookshelf transition once on leaving', () => {
  const previous = route;
  setRoute({name: 'home'}); renderNav();
  let nav = env.el('#nav').innerHTML;
  assert.match(nav, /data-route="home" aria-current="page"><svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">/);
  assert.match(nav, /data-route="liked"[^>]*><svg class="ic-sm" viewBox="0 0 24 24" fill="none"/, 'unselected heart stays outlined at its smaller size');
  assert.match(nav, /data-route="library"[^>]*><svg class="ic-lib" viewBox="0 0 24 24" fill="none"/);
  assert.doesNotMatch(nav, /is-falling/);

  setRoute({name: 'library'}); renderNav();
  nav = env.el('#nav').innerHTML;
  assert.match(nav, /data-route="library" aria-current="page"><svg class="ic-lib is-on" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect /);
  assert.match(nav, /data-route="home"><svg viewBox="0 0 24 24" fill="none"/, 'unselected house returns to the outline');
  assert.doesNotMatch(nav, /is-falling/);

  setRoute({name: 'liked'}); renderNav();
  nav = env.el('#nav').innerHTML;
  assert.match(nav, /data-route="liked" aria-current="page"><svg class="ic-sm" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">/);
  assert.match(nav, /data-route="library"><svg class="ic-lib is-falling" viewBox="0 0 24 24" fill="none"/, 'leaving Library starts the falling-books animation');
  renderNav(); // a late redraw on the same page must not replay it
  assert.doesNotMatch(env.el('#nav').innerHTML, /is-falling/);
  setRoute(previous); renderNav();
});

test('shelves keep the HANDOFF row of 6 cards and 7 artists when the panel is off', () => {
  const view = env.el('#view');
  view.clientWidth = 1340; measureCols();
  assert.deepEqual(cols(), [6, 7]);
  // Panel off at 1920: the main area could fit 8 cards, but a 6-song shelf would leave two empty.
  view.clientWidth = 1680; measureCols();
  assert.deepEqual(cols(), [6, 7]);
  // Narrow windows still drop columns (this stub keeps the 40px page padding).
  view.clientWidth = 826; measureCols();
  assert.deepEqual(cols(), [3, 4]);
});

// R3 chrome: settings window, player bar, Now playing and motion.
const controls = (html, key) => [...html.matchAll(new RegExp('<(?:button|select|input)\\b[^>]*data-(?:set|drop)="' + key + '"[^>]*>', 'g'))].map(m => m[0]);

test('settings the engine cannot honour are disabled and show what Banana really does', () => {
  // A saved value from an older build must not change what a locked control shows.
  Object.assign(store.settings, { crossfade: true, eq: true, exclusive: true, sampleRate: '96000', bitDepth: '16', resampler: 'fast', normalization: 'album', gapless: false });
  // The format choices are in a list that opens; open here. Gapless never changes: a lock instead of a switch.
  setListOpen('fmt', true);
  const html = SECTIONS.map(([id]) => sectionHtml(id)).join('');
  setListOpen('fmt', false);
  assert.match(html, /id="lbl-gapless">Gapless playback<\/span>[^]*?class="klock" role="img" tabindex="0" aria-label="Always on"/);
  for (const [key, lock] of Object.entries(ENGINE_LOCKS)) {
    if (key === 'gapless') { assert.equal(controls(html, key).length, 0); assert.ok(lockOf(key) === lock && lock.note); continue; }
    const found = controls(html, key);
    assert.ok(found.length >= 1, key + ' has a control');
    for (const c of found) { assert.match(c, / disabled/, key + ' is disabled'); assert.match(c, /data-locked="true"/, key + ' is marked locked'); }
    assert.ok(lockOf(key) === lock && lock.note, key + ' has a note');
  }
  // The equalizer and normalization belong to a host that plays the audio. Without its word they are locked and show nothing applied.
  for (const key of ['eq', 'normalization']) {
    const found = controls(html, key);
    assert.ok(found.length >= 1, key + ' has a control');
    for (const c of found) { assert.match(c, / disabled/, key + ' is disabled'); assert.match(c, /data-locked="true"/, key + ' is marked locked'); }
  }
  assert.equal(lockOf('eq').note, LATER_NOTE);
  // The preset and the bands hide while the equalizer is off.
  assert.equal(controls(html, 'eqBands').length + controls(html, 'eqPreset').length, 0);
  for (const key of ['eqPreset', 'eqBands']) assert.ok(lockOf(key), key + ' is locked');
  // Crossfade belongs to the host as well: without its word it is locked off, like the equalizer.
  for (const key of ['crossfade', 'crossfadeSec']) {
    for (const c of controls(html, key)) { assert.match(c, / disabled/, key + ' is disabled'); assert.match(c, /data-locked="true"/, key + ' is marked locked'); }
  }
  assert.match(controls(html, 'crossfade')[0], /aria-checked="false"/);
  assert.equal(lockOf('crossfade').note, LATER_NOTE);
  assert.match(controls(html, 'eq')[0], /aria-checked="false"/);
  assert.match(controls(html, 'normalization').find(c => c.includes('data-val="off"')), /aria-checked="true"/);
  assert.equal(controls(html, 'normalization').filter(c => c.includes('aria-checked="true"')).length, 1);
  assert.equal(controls(html, 'sampleRate').filter(c => c.includes('aria-checked="true"')).length, 0, 'no rate is shown as chosen');
  assert.equal(controls(html, 'bitDepth').filter(c => c.includes('aria-checked="true"')).length, 0);
  assert.equal(controls(html, 'resampler').filter(c => c.includes('aria-checked="true"')).length, 0);
  assert.equal(valueOf('crossfadeSec'), 6);
  assert.ok(html.includes('id="dsc-crossfade">' + LATER_NOTE));
  // Gapless is real in the native engine, but AAC and untagged MP3 files keep their encoder gap: the note says so.
  assert.ok(html.includes('id="dsc-gapless">' + GAPLESS_NOTE));
  assert.match(GAPLESS_NOTE, /AAC and some MP3 files can still have a short gap/);
  assert.notEqual(GAPLESS_NOTE, ALWAYS_ON_NOTE);
  assert.doesNotMatch(html, /id="xfOut"/, 'the length shows only while crossfade is on');
  assert.equal(lockOf('resume') !== null, live, 'resume is real only where the page restores the last song');
});

test('settings that work stay adjustable', () => {
  store.settings.theme = 'dark';
  const html = SECTIONS.map(([id]) => sectionHtml(id)).join('');
  for (const key of ['theme', 'accent', 'showNowPlaying', 'reduceMotion']) {
    const found = controls(html, key);
    assert.ok(found.length >= 1, key);
    for (const c of found) assert.doesNotMatch(c, / disabled|data-locked/, key + ' is adjustable');
  }
  assert.equal(controls(html, 'theme').length, 3, 'Dark, Light and Match system');
  assert.match(controls(html, 'theme').find(c => c.includes('data-val="dark"')), /aria-checked="true"/);
  assert.match(html, /id="lbl-version">Browser preview<\/span>/);
  const root = document.documentElement, previous = root.getAttribute;
  root.getAttribute = key => key === 'data-app-version' ? '1.2.3' : null;
  try { assert.match(sectionHtml('system'), /id="lbl-version">Banana 1\.2\.3<\/span>/); }
  finally { root.getAttribute = previous; }
});

test('Settings and setup link the terms and the privacy policy, at pages the host opens', () => {
  const links = [...sectionHtml('system').matchAll(/<a [^>]*href="([^"]+)" target="_blank"[^>]*aria-label="([^"]+)"/g)].map(m => [m[2], m[1]]);
  const page = 'https://github.com/banana-music/banana/blob/main/';
  assert.deepEqual(links, [['Terms of Service', page + 'TERMS.md'], ['Privacy Policy', page + 'PRIVACY.md']]);
  const host = readFileSync(new URL('../../crates/banana-desktop/src/config.rs', import.meta.url), 'utf8');
  for (const [, url] of links) assert.ok(host.includes('"' + url + '"'), url);
  const setup = readFileSync(new URL('../../tools/windows/banana.iss', import.meta.url), 'utf8');
  assert.ok(setup.includes('#define Docs "' + page + '"') && setup.includes('{#Docs}TERMS.md') && setup.includes('{#Docs}PRIVACY.md'));
});

test('every settings section renders labelled, inline-style-free controls', () => {
  assert.deepEqual(SECTIONS.map(s => s[0]), ['accounts', 'playback', 'audio', 'library', 'appearance', 'shortcuts', 'integrations', 'system']);
  for (const [id] of SECTIONS) {
    const html = sectionHtml(id);
    assert.ok(html.length > 100, id + ' has content');
    // Attribute values are dropped first: an escaped hostile folder name may contain "onerror=" as plain text.
    assert.doesNotMatch(html.replace(/="[^"]*"/g, '=""'), /<[^>]*\s(?:style|on[a-z]+)=|<script/i, id);
    for (const m of html.matchAll(/aria-labelledby="([^"]+)"/g)) for (const label of m[1].split(' ')) assert.ok(html.includes('id="' + label + '"'), id + ': ' + label + ' labels a control');
    // A button or link that shows only an icon has its name in aria-label, and the tooltip shows that same name.
    for (const m of html.matchAll(/<(?:button|a)\b([^>]*class="k(?:ib|mark)[^>]*)>/g)) assert.match(m[1], /aria-label="[^"]+"[^>]* data-tip/, id + ': ' + m[0]);
    idsAreUnique(html, id);
    // A control is labelled by its row, by an aria-label, or by its own text (the folder buttons).
    for (const m of html.matchAll(/<(button|select|input)\b([^>]*)>([^<]*)/g)) assert.ok(/aria-label|aria-labelledby/.test(m[2]) || m[3].trim(), id + ': ' + m[0] + ' is labelled');
  }
  // One list of shortcuts is open at a time, Playback first; the arrows are icons with words for a screen reader.
  const LISTS = ['playback', 'search-and-lists', 'songs-and-selection', 'interface'];
  const opened = html => [...html.matchAll(/data-list="keys-([a-z-]+)" aria-expanded="true"/g)].map(m => m[1]);
  assert.deepEqual(opened(sectionHtml('shortcuts')), ['playback']);
  assert.deepEqual([...sectionHtml('shortcuts').matchAll(/<span class="kval">(\d+)<\/span>/g)].map(m => +m[1]), [8, 6, 6, 9]);
  const shortcuts = LISTS.map(id => { setListOpen('keys-' + id, true, true); const html = sectionHtml('shortcuts'); assert.deepEqual(opened(html), [id]); return html; }).join('');
  setListOpen('keys-playback', true, true);
  assert.match(shortcuts, /aria-label="While lyrics have focus\."/);
 assert.match(shortcuts, /<kbd class="kkey">Space<\/kbd>[^]*aria-label="Ctrl plus Right arrow"><kbd class="kkey">Ctrl<\/kbd><kbd class="kkey"><svg[^]*<kbd class="kkey">L<\/kbd>/);
 assert.match(shortcuts, /Move between list rows[^]*?aria-label="Up arrow or Down arrow"/);
 assert.match(shortcuts, /<kbd class="kkey">Ctrl<\/kbd><kbd class="kkey">K<\/kbd>[^]*<kbd class="kkey">Ctrl<\/kbd><kbd class="kkey">F<\/kbd>[^]*<kbd class="kkey">Alt<\/kbd><kbd class="kkey">Shift<\/kbd><kbd class="kkey">R<\/kbd>[^]*<kbd class="kkey">Ctrl<\/kbd><kbd class="kkey">,<\/kbd>/);
 assert.doesNotMatch(shortcuts, /\sstyle=|\son[a-z]+=/i, 'shortcut rows use classes only');
 // The same rows on a Mac name its own keys.
 const macShortcuts = onMac(() => LISTS.map(id => { setListOpen('keys-' + id, true, true); return sectionHtml('shortcuts'); }).join(''));
 setListOpen('keys-playback', true, true);
 assert.match(macShortcuts, /<kbd class="kkey">⌘<\/kbd><kbd class="kkey">K<\/kbd>[^]*<kbd class="kkey">⌥<\/kbd><kbd class="kkey">⇧<\/kbd><kbd class="kkey">R<\/kbd>/);
});

test('reduced motion follows the app setting or the OS preference, live', () => {
  assert.equal(shouldReduce(false, false), false);
  assert.equal(shouldReduce(true, false), true);
  assert.equal(shouldReduce(false, true), true);
  assert.equal(shouldReduce(true, true), true);
  const q = '(prefers-reduced-motion: reduce)';
  store.settings.reduceMotion = false;
  env.os.set(q, false);
  initMotion();
  assert.equal(env.classes.has('reduce-motion'), false, 'full motion by default');
  env.os.set(q, true);
  assert.equal(env.classes.has('reduce-motion'), true, 'the OS asks for less motion');
  env.os.set(q, false);
  assert.equal(env.classes.has('reduce-motion'), false, 'and stops asking');
  store.settings.reduceMotion = true;
  assert.equal(applyMotion(), true);
  assert.equal(env.classes.has('reduce-motion'), true, 'the setting alone is enough');
  env.os.set(q, true); env.os.set(q, false);
  assert.equal(env.classes.has('reduce-motion'), true, 'the OS going back to normal does not undo the setting');
  store.settings.reduceMotion = false; applyMotion();
  assert.equal(env.classes.has('reduce-motion'), false);
  assert.equal(env.classes.has('reduce'), false, 'the old class name is gone');
});

test('the supplied small and medium playing marks and Shuffle glyph are inline SVG with nothing to inject', () => {
  assert.match(MARK_SMALL, /^<span class="bn-np bn-np--s" aria-hidden="true"><svg class="bn-still" width="24" height="17\.5" viewBox="8 14 104 76"><g fill="#FFD23F">/);
  assert.equal((MARK_SMALL.match(/<rect /g) || []).length, 5, 'five small-cut bars');
  for (let i = 0; i < 5; i++) assert.match(MARK_SMALL, new RegExp('<rect class="b' + i + '" '));
  assert.match(MARK_MEDIUM, /^<span class="bn-np bn-np--m brand-mark" aria-hidden="true"><svg class="bn-still" width="170" height="136\.0" viewBox="10 12 100 80"><g fill="#FFD23F">/);
  assert.equal((MARK_MEDIUM.match(/<rect /g) || []).length, 7, 'seven medium-cut bars');
  for (let i = 0; i < 7; i++) assert.match(MARK_MEDIUM, new RegExp('<rect class="b' + i + '" '));
  assert.equal((MARK.match(/<rect /g) || []).length, 7, 'blank placeholder keeps the static wave');
  assert.doesNotMatch(MARK_SMALL + MARK_MEDIUM + icon('shuffle'), /style|<script| on\w+=/);
  const shuffle = icon('shuffle');
  assert.equal((shuffle.match(/<path /g) || []).length, 2);
  assert.match(shuffle, /M4 4\.5 19\.5 20M4 19\.5 9\.6 14M14\.4 10 19\.5 4\.5/, 'two crossing arrows with a gap where they meet');
});

test('Now playing shows the song, its heart and the real queue', () => {
  onBridge({ op: 'library', payload: localLibrary([{ id: 'al.np', size: 3, title: 'Album' }]) });
  store.likes.delete(localId(1));
  const t = n => ({ identity: { local: localId(n) }, title: 'Song ' + n, artist: 'Artist One', album: 'Album', durationMs: 180000 });
  onBridge({ op: 'snapshot', payload: { state: 'open', current: { entry: { id: 1, track: t(1) }, availability: { state: 'confirmed' } }, lane: [{ entry: { id: 2, track: t(2) }, availability: { state: 'queued' } }, { entry: { id: 3, track: t(3) }, availability: { state: 'unavailable', reason: 'fileMissing' } }], picks: [], playing: true, position_ms: 0, can_next: true } });
  renderNP();
  const np = env.el('#np').innerHTML;
  assert.match(np, /^<div class="nphead"><h2>Now playing<\/h2><span class="nphbtns"><button class="iconbtn" data-act="openMini"[^>]*>.*?<\/button><button class="iconbtn" data-act="openFS"[^>]*>.*?<\/button><button class="iconbtn" data-act="hideNP" aria-label="Hide Now playing panel">/);
  assert.match(np, /<h3 class="ellipsis" tabindex="0">Song 1<\/h3>/);
  assert.doesNotMatch(np, /class="heart|data-act="like"/, 'the panel has no heart');
  assert.match(nowHtml(Lib.songs.get(S.cur.song)), /<button class="heart " data-act="like" data-id="l\.0{31}1" aria-pressed="false" aria-label="Like Song 1">/, 'the play bar heart is the one like button for the current song');
  assert.match(np, /<h2 id="uph">Up next<\/h2><button class="linkbtn" data-act="clearQ">Clear<\/button>/);
  assert.equal((np.match(/class="uprow"/g) || []).length, 2, 'only the real queue, nothing invented');
  assert.match(np, /data-act="jump" data-key="2" aria-label="Play Song 2 by Artist One now">[^]*<span class="tm">3:00<\/span>/);
  assert.match(np, /<span class="ar warn ellipsis db">File not found<\/span><\/span><\/button><button class="mini" data-act="skipU" data-key="3">Skip<\/button><button class="mini" data-act="retryU" data-key="3">Retry<\/button>/);
  assert.doesNotMatch(np, /npwarn/, 'an available current song shows no warning');
  assert.equal(S.cur.song, localId(1));
  // Nothing queued: the empty line and no Clear button.
  onBridge({ op: 'snapshot', payload: { state: 'open', current: { entry: { id: 1, track: t(1) }, availability: { state: 'confirmed' } }, lane: [], picks: [], playing: true, position_ms: 0, can_next: false } });
  renderNP();
  assert.match(env.el('#np').innerHTML, /<div class="upempty">Nothing queued\.<\/div>/);
  assert.doesNotMatch(env.el('#np').innerHTML, /clearQ/);
});

// Settings persistence: one writer, and nothing lost to the save delay.
test('the range handler goes through the single settings writer, so a locked key is never written', async () => {
  const { rangeSetting, setSetting: write } = await import('../../ui/js/views/settings.js');
  const range = (k, v) => ({ dataset: { set: k }, value: String(v), min: '1', max: '12', disabled: false, style: { setProperty() {} } });
  const before = store.settings.crossfadeSec;
  rangeSetting(range('crossfadeSec', 11));
  assert.equal(store.settings.crossfadeSec, before, 'crossfade length is locked');
  rangeSetting(range('testRange', 5));
  assert.equal(store.settings.testRange, 5, 'an unlocked range still saves');
  delete store.settings.testRange; write('theme', store.settings.theme);
  const main = readFileSync(new URL('../../ui/js/main.js', import.meta.url), 'utf8');
  assert.doesNotMatch(main, /store\.settings\[[^\]]+\]\s*=(?!=)/, 'main.js writes no setting directly');
});

test('a setting is stored at once, and a pending save is written before the page goes away', async () => {
  const { setSetting: write } = await import('../../ui/js/views/settings.js');
  const { KEY, flushSave, save } = await import('../../ui/js/state.js');
  const stored = () => JSON.parse(localStorage.getItem(KEY) || 'null');
  const was = store.settings.theme, next = was === 'light' ? 'dark' : 'light';
  write('theme', next);
  assert.equal(stored().settings.theme, next, 'no reload window loses a settings change');
  store.plSort = store.plSort === 'name' ? 'songs' : 'name'; save();
  assert.notEqual(stored().plSort, store.plSort, 'other saves still wait');
  flushSave();
  assert.equal(stored().plSort, store.plSort, 'flushSave writes the pending save now');
  const main = readFileSync(new URL('../../ui/js/main.js', import.meta.url), 'utf8');
  assert.match(main, /addEventListener\('pagehide', flushSave\)/, 'main.js flushes on pagehide');
  write('theme', was);
});

// Sidebar slingshot: direction rules and the controller, driven with plain-object stand-ins for the DOM.
const { createSling, entryDir, dirBetween, boxOf, pulled, isFar, FAR, PULL, ROW, GAP_IDS, syncSling, initSlingshot } = await import('../../ui/js/slingshot.js');

function slingRig(reduced = false) {
  const side = { getBoundingClientRect: () => ({ left: 0, right: 240, top: 0, bottom: 900, width: 240, height: 900 }), contains: n => !!n && n.inSide === true };
  const point = { el: null };
  const mkRow = (name, top, h = 44) => {
    const row = { name, top, isConnected: true, inSide: true, closest: s => s === ROW ? row : null, focus() { throw new Error('a hover must never move focus'); }, click() { throw new Error('a hover must never click'); } };
    row.getBoundingClientRect = () => ({ left: 16, right: 224, top: row.top, bottom: row.top + h, width: 208, height: h });
    return row;
  };
  const other = id => ({ id, inSide: true, closest: () => null });
  const writes = [];
  const hl = { className: 'sling', offsetWidth: 1, style: { setProperty: (k, v) => writes.push({ cls: hl.className, k, v: parseFloat(v) }) } };
  const sling = createSling(side, hl, { elementFromPoint: () => point.el }, () => reduced);
  const ev = (target, y, more = {}) => ({ target, clientX: 100, clientY: y, pointerType: 'mouse', relatedTarget: null, ...more });
  // The final inset values written by the last move (--st and --sb).
  const last = () => { const w = writes.slice(-4); return { cls: hl.className, t: w.find(x => x.k === '--st').v, b: w.find(x => x.k === '--sb').v }; };
  return { sling, hl, writes, side, point, mkRow, other, ev, last };
}

test('slingshot direction: between rows it follows the list, from outside it follows the pointer', () => {
  assert.equal(dirBetween(100, 160), 1, 'moving to a row further down');
  assert.equal(dirBetween(160, 100), -1, 'moving to a row further up');
  assert.equal(dirBetween(100, 100), 0);
  assert.equal(entryDir(110, 100, 44, 90), 1, 'pointer travelling down');
  assert.equal(entryDir(110, 100, 44, 130), -1, 'pointer travelling up');
  assert.equal(entryDir(105, 100, 44, undefined), 1, 'no history: upper half means it came in from above');
  assert.equal(entryDir(140, 100, 44, undefined), -1, 'no history: lower half means it came in from below');
  assert.equal(entryDir(105, 100, 44, 105), 1, 'a pointer that has not moved vertically falls back to the half');
  const box = { l: 16, r: 16, t: 100, b: 700 };
  assert.deepEqual(pulled(box, 1), { l: 16, r: 16, t: 100 - PULL, b: 700 }, 'came from above: stretched upward');
  assert.deepEqual(pulled(box, -1), { l: 16, r: 16, t: 100, b: 700 - PULL }, 'came from below: stretched downward');
  assert.deepEqual(boxOf({ getBoundingClientRect: () => ({ left: 16, right: 224, top: 50, bottom: 94 }) }, { getBoundingClientRect: () => ({ left: 0, right: 240, top: 0, bottom: 900 }) }), { l: 16, r: 16, t: 50, b: 806 });
});

test('slingshot: the first row appears pulled out toward the side the pointer came from, then settles into the row', () => {
  const { sling, hl, writes, mkRow, ev, last } = slingRig();
  const home = mkRow('home', 18);
  sling.over(ev(home, 22));                      // upper half, no history: came in from above
  assert.equal(last().cls, 'sling on dn');
  assert.deepEqual([last().t, last().b], [18, 838]);
  const start = writes.slice(0, 4);
  assert.ok(start.every(w => w.cls === 'sling snap'), 'the pulled start is placed with transitions off');
  assert.equal(start.find(w => w.k === '--st').v, 18 - PULL, 'stretched up toward the top it came from');
  const low = slingRig(); const row = low.mkRow('lib', 100);
  low.sling.over(low.ev(row, 140));              // lower half: from below, thrown upward
  assert.equal(low.last().cls, 'sling on up');
  assert.equal(low.writes.slice(0, 4).find(w => w.k === '--sb').v, 900 - 144 - PULL, 'stretched down toward the bottom it came from');
  const moving = slingRig(); const r2 = moving.mkRow('lib', 100);
  moving.sling.move(moving.ev(r2, 160)); moving.sling.over(moving.ev(r2, 140));   // was at y 160, now 140: travelling up
  assert.equal(moving.last().cls, 'sling on up', 'the pointer\'s own motion wins over the row half');
});

test('slingshot: moving down the list throws the highlight down, moving up throws it up, with no restart', () => {
  const { sling, writes, mkRow, other, ev, last } = slingRig();
  const rows = [mkRow('home', 18), mkRow('library', 66), mkRow('liked', 114), mkRow('golden', 260, 52)];
  sling.over(ev(rows[0], 30));
  const gap = other('nav');
  const n0 = writes.length;
  sling.out(ev(rows[0], 62, { relatedTarget: gap }));   // across the gap: nothing happens
  assert.equal(last().cls, 'sling on dn');
  sling.over(ev(gap, 63)); sling.over(ev(rows[1], 70));
  assert.equal(last().cls, 'sling on dn'); assert.equal(last().t, 66);
  assert.ok(writes.slice(n0).every(w => w.cls !== 'sling snap'), 'row to row never snaps or restarts');
  sling.over(ev(rows[3], 270));                          // a fast jump across the rule to a playlist row
  assert.deepEqual([last().cls, last().t, last().b], ['sling on dn far', 260, 900 - 312]);
  sling.over(ev(rows[2], 130));
  assert.equal(last().cls, 'sling on up far'); assert.equal(last().t, 114);
  sling.over(ev(rows[1], 70));
  assert.equal(last().cls, 'sling on up', 'one row up is a near move again: the far class is gone'); assert.equal(last().t, 66);
  sling.over(ev(rows[0], 30));
  assert.equal(last().cls, 'sling on up'); assert.equal(last().t, 18);
  const before = writes.length;
  sling.over(ev(rows[0], 31));                           // moving inside the row changes nothing
  assert.equal(writes.length, before);
});

test('slingshot: rapid sweeps end on the last row, with exactly that row\'s box and nothing left over', () => {
  const { sling, hl, mkRow, ev, last } = slingRig();
  const rows = [mkRow('a', 18), mkRow('b', 66), mkRow('c', 114), mkRow('d', 162)];
  sling.over(ev(rows[0], 30));
  let seq = [1, 2, 3, 2, 1, 0, 1, 3, 0, 2, 3, 1, 0, 3];
  for (const i of seq) sling.over(ev(rows[i], rows[i].top + 10));
  const end = rows[seq[seq.length - 1]];
  assert.equal(last().t, end.top); assert.equal(last().b, 900 - (end.top + 44));
  assert.ok(/^sling on (dn|up)( far)?$/.test(hl.className), 'no stray state class: ' + hl.className);
  assert.equal(sling.st.row, end);
});

test('slingshot settles when the pointer leaves, and keeps the row across gaps', () => {
  const { sling, hl, mkRow, other, ev } = slingRig();
  const row = mkRow('home', 18);
  sling.over(ev(row, 30));
  sling.out(ev(row, 62, { relatedTarget: other('pllist') }));
  assert.equal(hl.className, 'sling on dn', 'a gap between rows keeps the highlight');
  sling.out(ev(row, 62, { relatedTarget: row }));
  assert.equal(hl.className, 'sling on dn', 'moving inside the row keeps it');
  sling.out(ev(row, 62, { relatedTarget: other('brand') }));
  assert.equal(hl.className, 'sling', 'onto the brand or a header: faded out');
  assert.equal(sling.st.row, null);
  sling.over(ev(row, 30));
  sling.out(ev(row, 62, { relatedTarget: null }));
  assert.equal(hl.className, 'sling', 'out of the window: faded out');
  sling.over(ev(row, 30));
  sling.out(ev(row, 40, { relatedTarget: { inSide: false, closest: () => null } }));
  assert.equal(hl.className, 'sling', 'out of the sidebar: faded out');
});

test('slingshot: leaving the gap onto the brand, a header or the rule clears the highlight, wherever the exit began', () => {
  for (const [name, dest] of [['brand', { id: '', className: 'brand' }], ['header', { id: 'plh' }], ['rule', { id: '', className: 'rule' }], ['sidebar padding', { id: '' }]]) {
    const { sling, hl, mkRow, other, ev } = slingRig();
    const library = mkRow('library', 66), nav = other('nav');
    const to = { inSide: true, closest: () => null, ...dest };
    sling.over(ev(library, 80));
    sling.out(ev(library, 112, { relatedTarget: nav }));    // row -> gap: kept
    assert.equal(hl.className, 'sling on dn', name + ': the gap keeps the highlight');
    sling.out(ev(nav, 30, { relatedTarget: to }));          // the exit starts on the gap (not on the row)
    assert.equal(hl.className, 'sling', name + ': gap to ' + name + ' clears it');
    assert.equal(sling.st.row, null);
  }
  // Staying in the gaps, or going back onto a row, never clears it.
  const { sling, hl, mkRow, other, ev } = slingRig();
  const home = mkRow('home', 18), library = mkRow('library', 66);
  sling.over(ev(library, 80));
  sling.out(ev(library, 112, { relatedTarget: other('nav') }));
  sling.out(ev(other('nav'), 114, { relatedTarget: other('pllist') }));
  assert.equal(hl.className, 'sling on dn', 'gap to gap keeps it');
  sling.out(ev(other('pllist'), 120, { relatedTarget: home }));
  assert.equal(hl.className, 'sling on dn', 'gap to a row keeps it (the row\'s own over event moves it)');
  // A pointer that never reached the brand through a gap: row straight to the brand clears it as before.
  sling.out(ev(library, 62, { relatedTarget: { id: '', inSide: true, closest: () => null } }));
  assert.equal(hl.className, 'sling', 'row to brand clears it');
  // Nothing highlighted: an exit anywhere changes nothing.
  sling.out(ev(other('nav'), 30, { relatedTarget: { id: '', inSide: true, closest: () => null } }));
  assert.equal(hl.className, 'sling'); assert.equal(sling.st.row, null);
});

test('slingshot: the box is measured in the sidebar padding box, so a fractional border cannot shorten the overlay', () => {
  // 125% scaling: the 1px right border is one physical pixel, 0.8 CSS px. Absolute insets resolve inside it.
  const sideRect = { left: 0, right: 240, top: 0, bottom: 900 };
  const rowOf = { getBoundingClientRect: () => ({ left: 16, right: 223.2, top: 50, bottom: 94 }) };
  const withBorder = (r, extra = {}) => ({ getBoundingClientRect: () => sideRect, ownerDocument: { defaultView: { getComputedStyle: () => ({ borderLeftWidth: '0px', borderRightWidth: r, borderTopWidth: '0px', borderBottomWidth: '0px', ...extra }) } } });
  assert.equal(boxOf(rowOf, withBorder('0.8px')).r, 240 - 0.8 - 223.2, 'right inset ends exactly at the row edge');
  assert.ok(Math.abs(boxOf(rowOf, withBorder('0.8px')).r - 16) < 1e-9, 'a 16px inset on each side, like the left');
  assert.equal(boxOf(rowOf, withBorder('1px')).r, 240 - 1 - 223.2);
  assert.deepEqual(boxOf(rowOf, withBorder('0px')), { l: 16, r: 240 - 223.2, t: 50, b: 806 }, 'without a border it is the plain border box');
  assert.deepEqual(boxOf(rowOf, withBorder('0.8px', { borderLeftWidth: '2px', borderTopWidth: '3px', borderBottomWidth: '1.5px' })), { l: 16 - 2, r: 240 - 0.8 - 223.2, t: 50 - 3, b: 900 - 1.5 - 94 }, 'all four borders count');
  assert.deepEqual(boxOf(rowOf, { getBoundingClientRect: () => sideRect }), { l: 16, r: 240 - 223.2, t: 50, b: 806 }, 'no document: no borders');
  // The controller writes the corrected inset.
  const { sling, writes, side, mkRow, ev } = slingRig();
  side.ownerDocument = { defaultView: { getComputedStyle: () => ({ borderLeftWidth: '0px', borderRightWidth: '0.8px', borderTopWidth: '0px', borderBottomWidth: '0px' }) } };
  const row = mkRow('home', 18);
  sling.over(ev(row, 30));
  assert.equal(writes.slice(-4).find(w => w.k === '--sr').v, 240 - 0.8 - 224);
});

test('slingshot ignores touch, never focuses or clicks, and recovers when the lists re-render', () => {
  const { sling, hl, writes, mkRow, ev, point, last } = slingRig();
  const row = mkRow('home', 18), next = mkRow('library', 66);
  sling.over(ev(row, 30, { pointerType: 'touch' }));
  assert.equal(writes.length, 0, 'touch has no hover');
  sling.over(ev(row, 30));
  // The row is rebuilt under a still pointer (a route change): the highlight snaps to the new element in place.
  row.isConnected = false; point.el = next;
  const n = writes.length;
  sling.sync();
  assert.equal(sling.st.row, next);
  assert.equal(hl.className, 'sling on', 'a re-sync leaves no direction class: it does not travel or fade');
  assert.deepEqual([last().t, last().b], [66, 900 - 110]);
  assert.ok(writes.slice(n, n + 4).every(w => w.cls === 'sling on snap'), 'placed with transitions off');
  // Rebuilt with nothing under the pointer: settle.
  next.isConnected = false; point.el = null;
  sling.sync();
  assert.equal(hl.className, 'sling'); assert.equal(sling.st.row, null);
  // A click re-renders the lists: the row under the pointer is replaced, the old one says goodbye, the new one is entered.
  const a = mkRow('a', 18), b = mkRow('b', 66);
  sling.over(ev(a, 30)); a.isConnected = false;
  const n2 = writes.length;
  sling.out(ev(a, 40, { relatedTarget: null }));
  assert.equal(hl.className, 'sling on dn', 'a pointerout from a removed row does not fade the highlight');
  sling.over(ev(b, 70));
  assert.equal(hl.className, 'sling on', 'the highlight stays on, placed on the new row with no travel and no fade');
  assert.ok(writes.slice(n2, n2 + 4).every(w => w.cls === 'sling on snap'));
  assert.deepEqual([last().t, last().b], [66, 900 - 110]);
  assert.equal(sling.st.row, b);
});

test('playlist scroll retargets a connected row immediately and clips to the visible list', () => {
  const { sling, point, mkRow, ev, last, other } = slingRig();
  const a = mkRow('saved', 140, 52), b = mkRow('provider', 123, 52);
  const list = { getBoundingClientRect: () => ({top: 130, bottom: 400}) };
  b.closest = selector => selector === '#pllist' ? list : b;
  sling.over(ev(a, 155));
  point.el = b;
  sling.scroll();
  assert.equal(sling.st.row, b);
  assert.deepEqual(last(), {cls: 'sling on', t: 130, b: 725});
  b.top = 366;
  sling.scroll();
  assert.deepEqual(last(), {cls: 'sling on', t: 366, b: 500}, '100% zoom clips the last 18px at the list bottom');
  point.el = other('group');
  sling.scroll();
  assert.equal(sling.st.row, null);
  sling.out(ev(a, 155));
  point.el = a;
  sling.scroll();
  assert.equal(sling.st.row, null, 'scroll after pointer exit cannot revive hover');
});

test('slingshot with reduced motion is a plain fade: no travel, no pull', () => {
  const { sling, hl, writes, mkRow, ev, last } = slingRig(true);
  const a = mkRow('a', 18), b = mkRow('b', 66);
  sling.over(ev(a, 30));
  assert.equal(writes[0].cls, 'sling snap'); assert.equal(writes.slice(0, 4).find(w => w.k === '--st').v, 18, 'no pull');
  sling.over(ev(b, 70));
  const second = writes.slice(8, 12);
  assert.ok(second.every(w => w.cls === 'sling snap'), 'row to row: swapped at once, placed with transitions off');
  assert.equal(second.find(w => w.k === '--st').v, 66, 'no stretch between rows');
  assert.equal(last().t, 66); assert.ok(hl.className.startsWith('sling on'));
});

test('slingshot rows are the sidebar options and the lists around them count as gaps', () => {
  assert.equal(ROW, '.navitem, .plrow');
  assert.deepEqual(GAP_IDS, ['nav', 'pllist']);
  assert.equal(typeof syncSling, 'function');
  syncSling();                      // before init there is nothing to sync, and it must not throw
  assert.equal(typeof initSlingshot, 'function');
});

test('slingshot: a long throw gets the far class, and every other move, leave and re-render clears it', () => {
  assert.equal(FAR, 1.5);
  assert.equal(isFar(48, 44), false, 'a neighbour (one row and its gap)');
  assert.equal(isFar(66, 44), false, 'exactly 1.5 rows is still near');
  assert.equal(isFar(67, 44), true);
  assert.equal(isFar(-96, 44), true, 'direction does not matter');
  assert.equal(isFar(112, 52), true, 'skipping one playlist row');
  assert.equal(isFar(56, 52), false, 'the next playlist row');
  const { sling, hl, mkRow, other, ev, point } = slingRig();
  const rows = [mkRow('home', 18), mkRow('library', 66), mkRow('liked', 114), mkRow('golden', 260, 52), mkRow('night', 316, 52)];
  sling.over(ev(rows[0], 30));
  assert.equal(hl.className, 'sling on dn', 'the first row is never a throw');
  sling.over(ev(rows[1], 70)); assert.equal(hl.className, 'sling on dn');
  sling.over(ev(rows[4], 330)); assert.equal(hl.className, 'sling on dn far', 'a flick to a playlist row');
  sling.over(ev(rows[3], 270)); assert.equal(hl.className, 'sling on up', 'the next row up is near: far is cleared');
  sling.over(ev(rows[0], 30)); assert.equal(hl.className, 'sling on up far', 'a long throw back up');
  sling.out(ev(rows[0], 62, { relatedTarget: other('brand') }));
  assert.equal(hl.className, 'sling', 'leaving clears it');
  sling.over(ev(rows[3], 270)); assert.equal(hl.className, 'sling on dn', 'a fresh entry is not a throw');
  sling.over(ev(rows[0], 30)); assert.equal(hl.className, 'sling on up far');
  rows[0].isConnected = false; point.el = rows[1];
  sling.sync(); assert.equal(hl.className, 'sling on', 're-sync clears it');
  rows[1].isConnected = true;
  sling.over(ev(rows[4], 330)); assert.equal(hl.className, 'sling on dn far');
  const old = rows[4]; old.isConnected = false;
  sling.over(ev(rows[2], 130)); assert.equal(hl.className, 'sling on', 'a rebuilt row is placed in place, not thrown to');
  // Reduced motion never throws, however far the move.
  const quiet = slingRig(true), q = [quiet.mkRow('a', 18), quiet.mkRow('b', 316, 52)];
  quiet.sling.over(quiet.ev(q[0], 30)); quiet.sling.over(quiet.ev(q[1], 330));
  assert.doesNotMatch(quiet.hl.className, /far/);
  assert.equal(quiet.hl.className, 'sling on dn');
});

test('folder watching needs a host that sends the saved choice', () => {
  const settings = extra => onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 2, skipped: {} }, ...extra } });
  const press = () => settingControl({ dataset: { set: 'watchFolders' }, disabled: false, getAttribute: () => 'switch', setAttribute() {} });
  settings({});
  assert.equal(isLocked('watchFolders'), true);
  env.take();
  press();
  assert.deepEqual(env.take(), []);
  settings({ watchFolders: false });
  assert.equal(isLocked('watchFolders'), false);
  press();
  assert.deepEqual(env.take(), [['setSetting', { key: 'watchFolders', value: true }]]);
  assert.equal(valueOf('watchFolders'), false);
  settings({ watchFolders: true });
  assert.equal(valueOf('watchFolders'), true);
  press();
  assert.deepEqual(env.take(), [['setSetting', { key: 'watchFolders', value: false }]]);
  settings({ watchFolders: 'yes' });
  assert.equal(isLocked('watchFolders'), true);
});

test('resume needs a local host that sends the saved choice', () => {
  // Each reply is the host's fresh state here. Starting from no previous reply keeps mode switches from asking
  // the host for another library, which this test does not exercise.
  const settings = extra => { H.settings = null; onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 2, skipped: {} }, ...extra } }); };
  const press = () => settingControl({ dataset: { set: 'resume' }, disabled: false, getAttribute: () => 'switch', setAttribute() {} });
  settings({});
  assert.equal(isLocked('resume'), true, 'an older host does not send it');
  env.take();
  press();
  assert.deepEqual(env.take(), []);
  settings({ resume: true, mode: 'demo' });
  assert.equal(isLocked('resume'), true, 'only a local library has a queue to bring back');
  settings({ resume: true });
  // Going from the demo to local music can also ask for the library, depending on how long ago the page last did.
  env.take();
  assert.equal(isLocked('resume'), false);
  assert.equal(valueOf('resume'), true);
  assert.match(sectionHtml('playback'), /data-set="resume" aria-checked="true"/);
  // Coming back from demo mode asks for the library, at once or a moment later depending on timing.
  env.take();
  press();
  assert.deepEqual(env.take(), [['setSetting', { key: 'resume', value: false }]]);
  assert.equal(valueOf('resume'), true, 'the page shows what the host says');
  settings({ resume: false });
  assert.equal(valueOf('resume'), false);
  press();
  assert.deepEqual(env.take(), [['setSetting', { key: 'resume', value: true }]]);
  settings({ resume: 'yes' });
  assert.equal(isLocked('resume'), true);
});

test('local songs start at zero plays, the first play saves 1, and Top songs tie-break by title', () => {
  const lib = localLibrary([{ id: 'al.a', size: 6, title: 'Album A' }]);
  ['Zebra', 'Alpha', 'Delta', 'Charlie', 'Bravo', 'Echo'].forEach((title, i) => { lib.songs[i].title = title; });
  loadLibrary(lib);
  store.songPlays = {};
  const ids = lib.songs.map(s => s.id);
  assert.deepEqual(ids.map(songPlays), [0, 0, 0, 0, 0, 0], 'no made-up counts outside the demo');
  const top = () => [...viewArtist('ar.one').matchAll(/data-act="playTop"[^>]*data-id="([^"]+)"/g)].map(m => m[1]);
  assert.deepEqual(top(), [ids[1], ids[4], ids[3], ids[2], ids[5], ids[0]], 'equal counts use title order');
  played(ids[0]);
  assert.equal(songPlays(ids[0]), 1, 'the first play counts once');
  assert.equal(store.songPlays[ids[0]], 1, 'the first real play saves 1');
  assert.equal(top()[0], ids[0], 'the played song leads Top songs');
  assert.equal(store.songPlays[ids[1]], undefined, 'playing one song does not invent counts for the others');
});

test('the demo library keeps its sample play counts', () => {
  loadLibrary(DEMO);
  store.songPlays = {};
  assert.deepEqual(['c001', 'd101', 'c002', 'd131'].map(songPlays), [1, 3, 2, 46]);
  played('d131');
  assert.equal(store.songPlays.d131, 47, 'a demo play adds to its sample count');
});

test('search reads the real play count for tied local results', () => {
  const lib = localLibrary([{ id: 'al.b', size: 2, title: 'Album B' }]);
  lib.songs[0].title = 'Echo Zebra';
  lib.songs[1].title = 'Echo Alpha';
  loadLibrary(lib);
  store.songPlays = {};
  setRoute({ name: 'search', q: 'Echo' });
  const order = html => ['Echo Zebra', 'Echo Alpha'].map(t => [t, html.indexOf(t)]).sort((a, b) => a[1] - b[1]).map(([t]) => t);
  assert.deepEqual(order(viewSearch('Echo')), ['Echo Zebra', 'Echo Alpha'], 'unplayed ties keep library order');
  played(lib.songs[1].id);
  assert.equal(store.songPlays[lib.songs[1].id], 1);
  assert.deepEqual(order(viewSearch('Echo')), ['Echo Alpha', 'Echo Zebra'], 'one real play moves it ahead of an unplayed tie');
  setRoute({ name: 'home' });
});

test('Surround Opus songs stay in the list greyed with a plain reason and cannot be played', () => {
 const raw = localLibrary([{ id: 'al.opus', size: 3, title: 'Opus Album' }]);
 raw.songs[0].unplayable = 'opusSurround';
 raw.songs[1].unplayable = 'opus';
 onBridge({ op: 'library', payload: raw });
 const opus = raw.songs[0].id, bogus = raw.songs[1].id, good = raw.songs[2].id;
 assert.equal(Lib.songs.get(opus).unplayable, 'opusSurround');
 assert.equal(Lib.songs.get(bogus).unplayable, undefined, 'only known reasons are kept');
 const table = viewLibrary();
 const row = id => (table.match(new RegExp('<tr[^>]*data-song="' + id + '"[^>]*>[\\s\\S]*?</tr>')) || [''])[0];
 assert.match(row(opus), /data-unavailable="true"/);
 assert.match(row(opus), /class="(?:playing )?off"/);
 assert.match(row(opus), /<button class="rowplay"[^>]* disabled/);
 assert.ok(table.includes('<div class="ar note">Surround Opus files can&#39;t play yet</div>'));
 assert.doesNotMatch(row(bogus), /data-unavailable|\boff\b|disabled/);
 assert.doesNotMatch(row(good), /data-unavailable|\boff\b|disabled/);
 const albumHtml = viewAlbum('al.opus');
 assert.equal((albumHtml.match(/Surround Opus files can&#39;t play yet/g) || []).length, 1, 'the album table carries the same note');
 assert.match(albumHtml, new RegExp('<tr[^>]*data-song="' + opus + '"[^>]*data-unavailable="true"'));
 const artistHtml = viewArtist('ar.one');
 assert.equal(artistHtml.includes('data-song="' + opus + '"'), false, 'Top songs leaves out a song that cannot play');
});

test('album cards without a year end at the artist name, with no loose dot', () => {
  onBridge({ op: 'settings', payload: { mode: 'local', keepInTray: true, mediaKeys: true, volume: 50, muted: false, folders: [], scan: { state: 'idle', songs: 2, skipped: {} } } });
  onBridge({ op: 'library', payload: localLibrary([{ id: 'al.undated', size: 1, title: 'The Test Kettles' }, { id: 'al.dated', size: 1, title: 'Dated Album' }]) });
  Lib.albums.get('al.undated').released = '';
  const name = '<button class="textlink" data-act="go" data-route="artist" data-id="ar.one">Artist One</button>';
  const home = viewHome();
  const artist = viewArtist('ar.one');
  for (const [page, html, shown] of [['home', home, name], ['artist', artist, 'Artist One']]) {
    assert.ok(html.includes('<span class="s">' + shown + '</span>'), page + ': a yearless album card shows the artist alone');
    assert.ok(!html.includes(shown + ' ·</span>'), page + ': no dot trails the artist name');
    assert.ok(html.includes('<span class="s">' + shown + ' · 2020</span>'), page + ': a card with a year still shows the dot before it');
  }
  Lib.albums.get('al.undated').released = null;
  Lib.albums.get('al.dated').released = '2021-05-02';
  assert.ok(viewHome().includes('<span class="s">' + name + ' · 2021</span>'));
});

test('an artist on this PC shows Albums, then Singles and EPs, and only the files\' own tag makes a single', () => {
 const id = n => 'loc.' + String(n).repeat(32);
 const release = (n, title, released, extra = {}) => ({ id: 'al.r' + n, title, artistId: 'ar.r', genre: '', released, added: '', cover: ['orb', '#111111', '#222222', '#333333'], songIds: [id(n)], ...extra });
 const load = albums => onBridge({ op: 'library', payload: { artists: [{ id: 'ar.r', name: 'Releases', avatar: ['#111111', '#222222', '#333333'] }], albums, songs: albums.map((al, i) => ({ id: al.songIds[0], title: 'Song ' + i, artistId: 'ar.r', albumId: al.id, durationMs: 1000, identity: { local: al.songIds[0] } })), playlists: [] } });
 const shelves = () => [...viewArtist('ar.r').matchAll(/<section class="sec"><div class="sechead"><h2>([^<]+)<\/h2><\/div>([^]*?)<\/section>/g)].map(m => [m[1], [...m[2].matchAll(/aria-label="Open ([^"]+)"/g)].map(x => x[1])]);
 load([release(1, 'Old single', '2001', { single: true }), release(2, 'One song, no tag', '2003'), release(3, 'New EP', '2010', { single: true }), release(4, 'Album', '2005', { single: 'yes' })]);
 assert.deepEqual(shelves(), [['Albums', ['Album', 'One song, no tag']], ['Singles and EPs', ['New EP', 'Old single']]]);
 load([release(1, 'Album', '2001')]);
 assert.deepEqual(shelves(), [['Albums', ['Album']]], 'no empty shelf');
});

test('an artist on this PC gets Appears on for albums of others that name them, and Play leaves those out', () => {
 const id = n => 'loc.' + String(n).repeat(32);
 const artist = (aid, name) => ({ id: aid, name, avatar: ['#111111', '#222222', '#333333'] });
 const album = (n, title, artistId) => ({ id: 'al.g' + n, title, artistId, genre: '', released: '2020', added: '', cover: ['orb', '#111111', '#222222', '#333333'], songIds: [id(n)] });
 const song = (n, artistId, performer) => ({ id: id(n), title: 'Song ' + n, artistId, albumId: 'al.g' + n, performer, durationMs: 1000, identity: { local: 'l.' + String(n).repeat(32) } });
 onBridge({ op: 'library', payload: { artists: [artist('ar.m', 'Marina'), artist('ar.o', 'Other'), artist('ar.d', 'Marina and the Diamonds')],
  albums: [album(1, 'Own', 'ar.m'), album(2, 'Guest spot', 'ar.o'), album(3, 'Not theirs', 'ar.d')],
  songs: [song(1, 'ar.m'), song(2, 'ar.o', 'Other feat. Marina'), song(3, 'ar.d', 'Marina and the Diamonds')], playlists: [] } });
 const html = viewArtist('ar.m');
 const shelf = /<h2>Appears on<\/h2><\/div>([^]*?)<\/section>/.exec(html)?.[1] || '';
 assert.deepEqual([...shelf.matchAll(/aria-label="Open ([^"]+)"/g)].map(x => x[1]), ['Guest spot']);
 assert.match(shelf, /Other/);
 assert.doesNotMatch(viewArtist('ar.o'), /Appears on/);
});
