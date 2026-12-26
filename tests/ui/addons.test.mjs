import test from 'node:test';
import assert from 'node:assert/strict';
import {installEnv} from './env.mjs';

installEnv();
const {
 ADDONS,
 addonRowsHtml,
 openAddonMore,
 addonSignOut,
 canCatalogSearch,
 canProviderBrowse,
 canProviderSearch,
 onAddons,
 onProviderSearchResults,
 providerArtistState,
 providerCollectionState,
 requestProviderArtist,
 requestProviderCollection,
 resetAddons,
 resetProviderSearch
} = await import('../../ui/js/addons.js');
const {onBridge} = await import('../../ui/js/host.js');
const {likeableSong, playlistableSong, songMenuItems, toggleLike} = await import('../../ui/js/actions.js');
const {curSong, metaOf} = await import('../../ui/js/state.js');
const {setRoute} = await import('../../ui/js/router.js');
const {H, Lib, S, isLikedSong, loadLibrary, song, store} = await import('../../ui/js/state.js');
const {markPlaying} = await import('../../ui/js/player/nowplaying.js');
const {A} = await import('../../ui/js/host.js');
const {viewLiked} = await import('../../ui/js/views/library.js');
const {bandEnd, bandInput, closeSettings, eqDragging, openSettingsAt, sectionHtml, setSettingsTab} = await import('../../ui/js/views/settings.js');
const {SC, onLinkQueued} = await import('../../ui/js/soundcloud.js');
const {searchAction, selectSource, suggestFocus, viewSearch} = await import('../../ui/js/views/search.js');
const {viewScArtist} = await import('../../ui/js/views/scArtist.js');
const {viewScCollection} = await import('../../ui/js/views/scCollection.js');

async function withBridge(overrides, fn) {
 const bridge = globalThis.window.banana;
 const saved = new Map();
 for (const [k, v] of Object.entries(overrides)) {
  saved.set(k, {had: Object.prototype.hasOwnProperty.call(bridge, k), value: bridge[k]});
  bridge[k] = v;
 }
 try {
  return await fn();
 } finally {
  for (const [k, {had, value}] of saved) {
   if (had) bridge[k] = value; else delete bridge[k];
  }
 }
}

test('with addons empty, Settings and Search stay unchanged', () => {
 resetAddons();
 onBridge({op: 'addons', payload: {addons: []}});
 assert.equal(ADDONS.list.length, 0);
 const accountsHtml = sectionHtml('accounts');
 // The separate Add-ons section is gone for good; the add-ons live in the Spotify and SoundCloud rows.
 assert.doesNotMatch(accountsHtml, /aria-label="Add-ons"/);
 assert.doesNotMatch(accountsHtml, /<h3>Add-ons<\/h3>/);
 assert.doesNotMatch(addonRowsHtml(), /data-act="toggleAddon"|class="switch"/);

 selectSource('soundcloud');
 const searchHtml = viewSearch('night drive');
 assert.match(searchHtml, /Nothing from SoundCloud\. Install the SoundCloud add-on in Settings to search it\. Try All sources\./);
 selectSource('all');
});

test('search says that a stopped add-on stopped, and offers the restart from Settings', async () => {
 resetAddons();
 await withBridge({setAddonEnabled: () => 1}, () => {
  onBridge({op: 'addons', payload: {addons: [{id: 'spotify-librespot', name: 'Spotify', version: '1.0.0', source: 'spotify', capabilities: ['search'], state: 'failed', problem: 'stopped', official: true}]}});
  selectSource('spotify');
  const html = viewSearch('night drive');
  assert.match(html, /The Spotify add-on stopped\./);
  assert.match(html, /data-act="turnOnAddon" data-addon="spotify-librespot">Restart</);
  assert.doesNotMatch(html, /can't search Spotify yet/);
 });
 selectSource('all');
 resetAddons();
});

test('search does not ask a signed out add-on, says it is not connected where it was picked or nothing was found, and asks again signed in', async () => {
 resetAddons();
 loadLibrary({artists: [], albums: [], songs: [], playlists: []});
 setRoute({name: 'search', q: 'paper kites'});
 const sent = [];
 let id = 900;
 const spotify = state => ({id: 'spotify-librespot', name: 'Spotify', version: '1.0.0', source: 'spotify', capabilities: ['search', 'account'], state: 'on', official: true, account: {state, display: ''}});
 const line = /<p class="scmsg">Spotify isn&#39;t connected\. <button class="textlink" data-act="appleSettings">Open Settings<\/button><\/p>/;
 await withBridge({providerSearch: payload => { sent.push(payload.source); return ++id; }}, async () => {
  for (const state of ['signedOut', 'signingIn']) {
   onAddons({addons: [spotify(state)]});
   selectSource('all');
   assert.match(viewSearch('paper kites'), /<div class="findEmpty"><h2>No results for .*<p class="scmsg">Spotify isn&#39;t connected\..*<\/div>/s, state + ': nothing was found, so it says why Spotify had nothing');
   selectSource('spotify');
   const html = viewSearch('paper kites');
   assert.match(html, line, state);
   assert.doesNotMatch(html, /Could not reach|Searching Spotify|can't search/, state);
  }
  assert.deepEqual(sent, [], 'a signed out add-on is not asked');
  selectSource('all');
  for (const q of ['year:1901', 'lyrics:paper kites']) {
   setRoute({name: 'search', q});
   assert.doesNotMatch(viewSearch(q), /isn&#39;t connected\. <button class="textlink"[^]*Spotify|Spotify isn&#39;t connected/, q + ': no service is asked for it');
  }
  setRoute({name: 'search', q: 'paper kites'});
  onAddons({addons: [spotify('signedOut'), {...spotify('signedIn'), id: 'soundcloud-web', name: 'SoundCloud', source: 'soundcloud'}]});
  assert.match(viewSearch('paper kites'), /Searching SoundCloud/);
  assert.doesNotMatch(viewSearch('paper kites'), /isn&#39;t connected/, 'still searching: nothing is known to be missing yet');
  onAddons({addons: [{...spotify('signedOut'), id: 'mytunes', name: 'My Tunes', source: 'mytunes', official: false}]});
  assert.doesNotMatch(viewSearch('paper kites'), /All sources isn&#39;t connected/, 'a copied add-on goes by its own name');
  assert.match(viewSearch('paper kites'), /<p class="scmsg">mytunes isn&#39;t connected\./i);
  loadLibrary({artists: [], albums: [], songs: [{id: 's1', title: 'Paper Kites', artistId: null, albumId: null, durationMs: 40000}], playlists: []});
  selectSource('all');
  assert.doesNotMatch(viewSearch('paper kites'), /isn&#39;t connected/, 'with results on screen the line stays away');
  onAddons({addons: [spotify('signedIn')]});
  selectSource('spotify');
  viewSearch('paper kites');
  await new Promise(resolve => setTimeout(resolve, 800));
  assert.deepEqual(sent, ['spotify'], 'signed in, it is asked');
  onProviderSearchResults({source: 'spotify', query_id: id, tracks: [], failed: true});
  assert.match(viewSearch('paper kites'), /Could not reach Spotify\. <button data-act="providerSearchRetry"/, 'a real failure keeps its line');
 });
 selectSource('all');
 resetAddons();
});

test('a sign-in that is refused in the middle of a session is said like a missing one, and a hiccup keeps its line', async () => {
 resetAddons();
 loadLibrary({artists: [], albums: [], songs: [], playlists: []});
 const sent = [];
 let id = 950;
 const spotify = state => ({id: 'spotify-librespot', name: 'Spotify', version: '1.0.0', source: 'spotify', capabilities: ['search', 'account'], state: 'on', official: true, account: {state, display: ''}});
 const signedOut = /<p class="scmsg">Spotify isn&#39;t connected\. <button class="textlink" data-act="appleSettings">Open Settings<\/button><\/p>/;
 const again = /Could not reach Spotify\. <button data-act="providerSearchRetry"/;
 const search = async q => { setRoute({name: 'search', q}); viewSearch(q); await new Promise(resolve => setTimeout(resolve, 800)); return viewSearch(q); };
 const fails = problem => onBridge({op: 'providerSearchResults', payload: {source: 'spotify', query_id: id, tracks: [], failed: true, ...(problem && {problem})}});
 await withBridge({providerSearch: payload => { sent.push(payload.query); return ++id; }}, async () => {
  onAddons({addons: [spotify('signedIn')]});
  selectSource('spotify');
  for (const [q, problem] of [['one', undefined], ['two', 'offline'], ['three', 'rateLimited']]) {
   assert.match(await search(q), /Searching Spotify/);
   fails(problem);
   assert.match(viewSearch(q), again, q + ': the sign-in is fine, so it can be tried again');
  }
  await search('four');
  fails('signedOut');
  assert.match(viewSearch('four'), signedOut, 'said at once, before the account is settled');
  assert.doesNotMatch(viewSearch('four'), /Could not reach/);
  selectSource('all');
  assert.match(viewSearch('four'), /<h2>No results for .*Spotify isn&#39;t connected\./s);
  selectSource('spotify');
  onAddons({addons: [spotify('signedOut')]});
  assert.match(viewSearch('four'), signedOut, 'Settings and search say the same');
  await search('five');
  assert.deepEqual(sent, ['one', 'two', 'three', 'four'], 'nothing is asked signed out');
  onAddons({addons: [spotify('signedIn')]});
  await search('five');
  assert.deepEqual(sent.at(-1), 'five', 'signed in again, it is asked again');
  // The add-on said the sign-in is refused, and then that it is still signed in.
  fails('signedOut');
  assert.match(viewSearch('five'), signedOut);
  onAddons({addons: [spotify('signedIn')]});
  assert.match(viewSearch('five'), again, 'the account stays, so the search can be tried again');
 });
 selectSource('all');
 resetAddons();
});

test('SoundCloud add-on search renders standard search layout, handles loading/empty/error, and plays via addSoundCloudLink', async () => {
 resetAddons();
 setRoute({name: 'search', q: 'night drive'});
 const sent = [];
 const addedLinks = [];
 let nextId = 10;
 await withBridge({
  providerSearch: payload => { sent.push(payload); return ++nextId; },
  addSoundCloudLink: payload => { addedLinks.push(payload); return 99; }
 }, async () => {
  onAddons({
   addons: [{
    id: 'soundcloud-web',
    name: 'SoundCloud (unofficial)',
    version: '0.1.0',
    kind: 'provider',
    source: 'soundcloud',
    capabilities: ['search'],
    disclaimer: 'Use at your own risk.',
    state: 'on'
   }]
  });

  assert.equal(canProviderSearch('soundcloud'), true);
  assert.equal(canProviderSearch('apple'), false);
  assert.equal(canProviderSearch('local'), false);

  // Add-ons declaring official source names must never take over Apple Music or Local search tabs.
  onAddons({
   addons: [
    {
     id: 'spoof-apple',
     name: 'Fake Apple',
     source: 'apple',
     capabilities: ['search'],
     disclaimer: 'Test.',
     state: 'on'
    },
    {
     id: 'spoof-local',
     name: 'Fake Local',
     source: 'local',
     capabilities: ['search'],
     disclaimer: 'Test.',
     state: 'on'
    },
    {
     id: 'soundcloud-web',
     name: 'SoundCloud (unofficial)',
     version: '0.1.0',
     kind: 'provider',
     source: 'soundcloud',
     capabilities: ['search'],
     disclaimer: 'Use at your own risk.',
     state: 'on'
    }
   ]
  });
  assert.equal(canProviderSearch('apple'), false);
  assert.equal(canProviderSearch('local'), false);
  assert.equal(canProviderSearch('soundcloud'), true);
  sent.length = 0;
  selectSource('soundcloud');
  const loading = viewSearch('night drive');
  assert.match(loading, /<h1>Results for “night drive”<\/h1>/);
  assert.doesNotMatch(loading, /Banana can't search SoundCloud yet/);
  assert.match(loading, /Searching SoundCloud\.\.\./);
  // Songs-only variant shows All + Songs tabs and no fake Artists/Playlists/Albums tabs.
  assert.match(loading, /data-tab="songs"/);
  assert.doesNotMatch(loading, /data-tab="artists"/);
  assert.doesNotMatch(loading, /data-tab="albums"/);

  await new Promise(resolve => setTimeout(resolve, 300));
  assert.deepEqual(sent, [{source: 'soundcloud', query: 'night drive'}]);
  const driveId = nextId;

  // Stale query_id must be ignored.
  onProviderSearchResults({
   source: 'soundcloud',
   query_id: 999,
   tracks: [{
    identity: {soundCloud: 'https://soundcloud.com/other/stale'},
    title: 'Stale Track',
    artist: 'Stale Artist'
   }],
   failed: false
  });
  assert.match(viewSearch('night drive'), /Searching SoundCloud\.\.\./);

  // Matching query_id renders the standard Top result card and numbered Songs rows, each with its uploader and logo.
  onBridge({
   op: 'providerSearchResults',
   payload: {
    source: 'soundcloud',
    query_id: driveId,
    tracks: [
     {
      identity: {soundCloud: 'https://soundcloud.com/uploader/night-drive'},
      title: 'Night <Drive>',
      artist: 'DJ & Co',
      durationMs: 214000
     },
     {
      identity: {soundCloud: 'https://soundcloud.com/uploader/night-drive-2'},
      title: 'Night Drive Part 2',
      artist: 'Synth Rider',
      durationMs: 185000
     }
    ],
    failed: false
   }
  });
  const done = viewSearch('night drive');
  assert.match(done, /<h2>Top result<\/h2>/);
  const link = 'https://soundcloud.com/uploader/night-drive', id = 'sc.search.' + link;
  assert.match(done, /class="findCard findTop song"/);
  assert.match(done, /class="art scArtFallback"/);
  assert.match(done, /Night &lt;Drive&gt;/);
  // The uploader once, after the same plain logo as the other sources: no link, no words and no pill the others do not have.
  const mark = size => '<span class="findLogos" role="img" aria-label="SoundCloud"><svg viewBox="0 0 24 24" width="' + size + '"';
  const card = done.slice(done.indexOf('class="findCard findTop'), done.indexOf('<h2>Songs</h2>'));
  assert.ok(card.includes('<span class="findMeta"><b>Song</b>' + mark(13)));
  assert.match(card, /<\/svg><\/span><span class="ellipsis"><button class="textlink"[^>]* data-artist-name="DJ &amp; Co"[^>]*>DJ &amp; Co<\/button><\/span>/, 'the uploader is named once and carries the artist menu');
  assert.doesNotMatch(done, /Uploaded by|Open on SoundCloud|Add to queue|btn ghost|<a /);
  // The same controls as every other song: play, heart and More.
  assert.ok(card.includes('data-act="playTop" data-ctx="search" data-id="' + id + '"'));
  assert.ok(card.includes('class="heart findHeart" data-act="like" data-id="' + id + '"'));
  assert.match(card, /class="iconbtn cardmore" data-act="rowMore"/);
  // Second track appears in numbered Songs rows with duration.
  const row = done.slice(done.indexOf('<div class="findRow"'));
  assert.match(row, /Night Drive Part 2/);
  assert.ok(row.includes('<span class="findMeta">' + mark(12)));
  // The uploader is a button that searches for the name and carries the artist menu.
  assert.match(row, /<\/svg><\/span><span class="ellipsis"><button class="textlink" data-act="findArtist" data-id="Synth Rider" data-artist-name="Synth Rider" aria-label="Search for Synth Rider">Synth Rider<\/button><\/span><\/span>/);
  assert.match(row, /3:05/);
  assert.match(row, /class="heart " data-act="like"/);
  assert.match(row, /class="iconbtn" data-act="rowMore"/);

  // Play asks the host to read the link and play it now; the host starts it, so the page never jumps on its own.
  const jumped = [];
  globalThis.window.banana.jump = payload => { jumped.push(payload); return 1; };
  const before = S.up;
  S.up = [{key: 3, song: 'sc.3'}];
  A.playSong(id, {ids: [id], solo: true});
  assert.deepEqual(addedLinks, [{permalink: link, placement: 'now'}]);
  assert.match(viewSearch('night drive'), /class="findCard findTop song" aria-busy="true"/);
  const queued = entry => ({id: entry, track: {identity: {soundCloud: link}}});
  onLinkQueued([queued(9), queued(3)]);
  assert.equal(SC.state, 'playing');
  // Play next only puts it next.
  A.queueNext([id]);
  assert.deepEqual(addedLinks[1], {permalink: link});
  onLinkQueued([queued(12)]);
  assert.equal(SC.state, 'added');
  assert.equal(jumped.length, 0);
  assert.deepEqual(songMenuItems(id).filter(x => x !== '-').slice(0, 3).map(x => x.label), ['Play next', 'Add to queue', 'Like song']);
  S.up = before;
  delete globalThis.window.banana.jump;

  // The values of the fields SoundCloud can be asked for are part of what it is asked.
  assert.doesNotMatch(done, /findFieldTag|Field filters/, 'the results no longer list typed field filters');
  sent.length = 0;
  setRoute({name: 'search', q: 'drive artist:"Synth Rider"'});
  resetProviderSearch();
  viewSearch('drive artist:"Synth Rider"');
  await new Promise(resolve => setTimeout(resolve, 300));
  assert.deepEqual(sent, [{source: 'soundcloud', query: 'drive Synth Rider'}]);

  // Empty results render standard "No results for ..." message.
  setRoute({name: 'search', q: 'no-match-xyz'});
  resetProviderSearch();
  viewSearch('no-match-xyz');
  await new Promise(resolve => setTimeout(resolve, 300));
  onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: nextId, tracks: [], failed: false}});
  const empty = viewSearch('no-match-xyz');
  assert.match(empty, /<h2>No results for “no-match-xyz”<\/h2>/);

  // Failed search renders standard error + Try again button.
  setRoute({name: 'search', q: 'broken-xyz'});
  resetProviderSearch();
  viewSearch('broken-xyz');
  await new Promise(resolve => setTimeout(resolve, 300));
  onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: nextId, tracks: [], failed: true}});
  const failed = viewSearch('broken-xyz');
  assert.match(failed, /Could not reach SoundCloud\./);
  assert.match(failed, /data-act="providerSearchRetry"/);
 });
 setRoute({name: 'home'});
 selectSource('all');
 resetAddons();
});

test('covers of SoundCloud results arrive after them and only from the host art route', async () => {
 resetAddons();
 const link = n => 'https://soundcloud.com/uploader/song-' + n, art = n => '/art/' + String(n).repeat(32) + '.jpg';
 let nextId = 400;
 await withBridge({providerSearch: () => ++nextId}, async () => {
  onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.1.0', kind: 'provider', source: 'soundcloud', capabilities: ['search'], disclaimer: 'x', state: 'on'}]});
  setRoute({name: 'search', q: 'song'});
  selectSource('soundcloud');
  viewSearch('song');
  await new Promise(resolve => setTimeout(resolve, 300));
  const tracks = [1, 2, 3].map(n => ({identity: {soundCloud: link(n)}, title: 'Song ' + n, artist: 'U', durationMs: 1000 * n}));
  onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: nextId, tracks, failed: false}});
  assert.equal((viewSearch('song').match(/scArtFallback/g) || []).length, 3);
  const covers = (list, query_id = nextId) => onBridge({op: 'providerSearchArt', payload: {source: 'soundcloud', query_id, covers: list}});
  covers([{index: 0, art_url: art(1)}], nextId - 1);
  covers([{index: 1, art_url: 'https://i1.sndcdn.com/artworks-a-t300x300.jpg'}, {index: 7, art_url: art(1)}, null]);
  assert.equal((viewSearch('song').match(/scArtFallback/g) || []).length, 3, 'an older search, a remote address and a place outside the results change nothing');
  covers([{index: 0, art_url: art(1)}, {index: 2, art_url: art(3)}]);
  const html = viewSearch('song');
  assert.equal(song('sc.search.' + link(1)).art, art(1));
  assert.ok(html.includes('src="' + art(1) + '"') && html.includes('src="' + art(3) + '"'));
  assert.equal((html.match(/scArtFallback/g) || []).length, 1, 'only the song without a cover keeps the logo');
 });
 setRoute({name: 'home'});
 selectSource('all');
 resetAddons();
});

test('SoundCloud artists, albums and playlists from catalogSearch land after the songs and join the search cards', async () => {
 resetAddons();
 const prevLib = Lib.data;
 loadLibrary({artists: [], albums: [], songs: [], playlists: []});
 const asked = [];
 let nextId = 600, songsId = 0, foundId = 0;
 const addon = capabilities => ({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.3.0', kind: 'provider', source: 'soundcloud', capabilities, disclaimer: 'x', state: 'on'}]});
 const songs = () => onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: songsId, failed: false,
  tracks: [1, 2, 3, 4, 5].map(n => ({identity: {soundCloud: 'https://soundcloud.com/muggus/inoqx-hit-it-' + n}, title: 'inoqx - HIT IT ' + n, artist: 'muggus', durationMs: 146000 + 10000 * n}))}});
 const found = () => onBridge({op: 'providerSearchCatalog', payload: {source: 'soundcloud', query_id: foundId, failed: false,
  artists: [
   {id: 'soundcloud:users:7', name: 'inoqx', permalink: 'https://soundcloud.com/inoqx', followersCount: 1200},
   {id: 'soundcloud:users:8', name: 'Elsewhere', permalink: 'https://evil.example/inoqx'},
   {id: 'soundcloud:users:9', name: 'inoqx archive', permalink: 'https://soundcloud.com/inoqx-archive'},
   // Another profile with the same name, and the first one listed twice.
   {id: 'soundcloud:users:10', name: 'inoqx', permalink: 'https://soundcloud.com/inoqx-sc'},
   {id: 'soundcloud:users:7', name: 'inoqx', permalink: 'https://soundcloud.com/inoqx'}
  ],
  collections: [
   {id: 'soundcloud:playlists:3', title: 'INOQX LOST FILES', kind: 'album', artist: 'inoqx', permalink: 'https://soundcloud.com/inoqx/sets/lost-files', releaseYear: '2025', trackCount: 8},
   {id: 'soundcloud:playlists:4', title: 'inoqx favourites', kind: 'playlist', artist: 'zzzm', permalink: 'https://soundcloud.com/zzzm/sets/inoqx-favourites', trackCount: 30},
   {id: 'soundcloud:playlists:5', title: 'inoqx bad', kind: 'mixtape', artist: 'x', permalink: 'https://soundcloud.com/x/sets/bad'}
  ]}});
 try {
  const browsed = [];
  await withBridge({
   providerSearch: payload => { asked.push('songs ' + payload.query); return songsId = ++nextId; },
   providerSearchCatalog: payload => { asked.push('found ' + payload.query); return foundId = ++nextId; },
   providerArtist: payload => { browsed.push(['artist', payload.ref]); return 900 + browsed.length; },
   providerCollection: payload => { browsed.push(['collection', payload.ref]); return 900 + browsed.length; }
  }, async () => {
   onAddons(addon(['search', 'browse', 'catalogSearch']));
   selectSource('soundcloud');
   setRoute({name: 'search', q: 'inoqx'});
   viewSearch('inoqx');
   await new Promise(resolve => setTimeout(resolve, 500));
   assert.deepEqual(asked, ['songs inoqx', 'found inoqx'], 'the songs go first, the rest once typing has paused');
   songs();
   // The songs are up while the artists are still on their way, and no message says that more is coming.
   const early = viewSearch('inoqx');
   assert.match(early, /findTop song/);
   assert.doesNotMatch(early, /data-sc-ref|data-tab="artists"|Searching SoundCloud/);
   const rowsOf = page => [...page.matchAll(/class="findRow"[^>]* data-song="([^"]+)"/g)].map(m => m[1]);
   assert.equal(rowsOf(early).length, 4);
   found();
   const html = viewSearch('inoqx');
   assert.deepEqual(rowsOf(html), rowsOf(early), 'no song row moves when an artist becomes the top result');
   // The artist named exactly like the query is the top result, and opens Banana's SoundCloud artist page.
   const top = html.slice(html.indexOf('class="findCard findTop'), html.indexOf('</section>', html.indexOf('findTop')));
   assert.match(top, /findTop artist" data-accent="[^"]*" data-sc-ref="https:\/\/soundcloud\.com\/inoqx"/);
   assert.match(top, /data-act="go" data-route="scArtist" data-id="https:\/\/soundcloud\.com\/inoqx"/);
   assert.doesNotMatch(top, /findPlay/, 'a SoundCloud artist card has no play button of its own');
   assert.match(top, /class="art scArtFallback"/);
   // Tabs for what SoundCloud found: songs, artists, albums and playlists.
   for (const t of ['songs', 'artists', 'albums', 'playlists']) assert.match(html, new RegExp('data-tab="' + t + '"[^>]*>[A-Z][a-z]+<span>[1-9]'));
   // The artist whose page is not on soundcloud.com and the set of an unknown kind are left out.
   assert.doesNotMatch(html, /Elsewhere|inoqx bad/);
   assert.match(html, /data-tab="artists"[^>]*>Artists<span>3<\/span>/);
   searchAction('findTab', {dataset: {tab: 'artists'}});
   assert.match(viewSearch('inoqx'), /data-route="scArtist" data-id="https:\/\/soundcloud\.com\/inoqx-archive"/);
   searchAction('findTab', {dataset: {tab: 'all'}});
   assert.match(html, /data-route="scCollection" data-id="https:\/\/soundcloud\.com\/inoqx\/sets\/lost-files"/);
   assert.match(html, /data-route="scCollection" data-id="https:\/\/soundcloud\.com\/zzzm\/sets\/inoqx-favourites"/);
   // Two profiles named inoqx are two cards, told apart by their address; the one listed twice is one card.
   assert.equal((html.match(/data-sc-ref="https:\/\/soundcloud\.com\/inoqx"/g) || []).length, 1);
   assert.equal((html.match(/data-sc-ref="https:\/\/soundcloud\.com\/inoqx-sc"/g) || []).length, 1);
   // Following a card opens a SoundCloud page that loads from the add-on.
   const artistPage = viewScArtist('https://soundcloud.com/inoqx');
   const setPage = viewScCollection('https://soundcloud.com/inoqx/sets/lost-files');
   assert.doesNotMatch(artistPage + setPage, /Turn on the SoundCloud add-on/);
   assert.deepEqual(browsed, [['artist', 'https://soundcloud.com/inoqx'], ['collection', 'https://soundcloud.com/inoqx/sets/lost-files']]);
   // A picture for the artist replaces the mark on its card, and comes back with the next render.
   const art = '/art/' + 'c'.repeat(32) + '.jpg';
   onBridge({op: 'providerSearchArt', payload: {source: 'soundcloud', query_id: foundId, covers: [{index: 0, art_url: art, of: 'artist'}, {index: 9, art_url: art, of: 'artist'}, {index: 0, art_url: art, of: 'nothing'}]}});
   const drawn = viewSearch('inoqx');
   assert.ok(drawn.slice(drawn.indexOf('findTop'), drawn.indexOf('</section>', drawn.indexOf('findTop'))).includes('src="' + art + '"'));

   // In All sources, the first SoundCloud profile named like a library artist joins that artist's card; the other
   // profile with that name keeps a card of its own.
   loadLibrary({artists: [{id: 'ar1', name: 'inoqx', avatar: ['#2A2620', '#3A352C', '#4A4438']}], albums: [], songs: [], playlists: []});
   selectSource('all');
   resetProviderSearch();
   viewSearch('inoqx');
   const all = viewSearch('inoqx');
   assert.deepEqual(asked, ['songs inoqx', 'found inoqx'], 'the kept answer brings its artists back too');
   assert.match(all, /aria-label="On this computer, SoundCloud"/);
   assert.doesNotMatch(all, /data-sc-ref="https:\/\/soundcloud\.com\/inoqx"/);
   assert.match(all, /data-sc-ref="https:\/\/soundcloud\.com\/inoqx-sc"/);

   // Without browse, Banana can't open SoundCloud pages: no SoundCloud-only cards, but the join still names SoundCloud.
   onAddons(addon(['search', 'catalogSearch']));
   setRoute({name: 'search', q: 'inoqx b'});
   viewSearch('inoqx b');
   await new Promise(resolve => setTimeout(resolve, 500));
   songs();
   found();
   const noPages = viewSearch('inoqx b');
   assert.doesNotMatch(noPages, /data-sc-ref|data-route="scArtist"|data-route="scCollection"/);
   assert.match(noPages, /aria-label="On this computer, SoundCloud"/);

   // An add-on that did not say catalogSearch is only asked for songs.
   onAddons(addon(['search']));
   selectSource('soundcloud');
   setRoute({name: 'search', q: 'inoqx again'});
   viewSearch('inoqx again');
   await new Promise(resolve => setTimeout(resolve, 500));
   assert.equal(asked.at(-1), 'songs inoqx again');
   songs();
   found();
   const plain = viewSearch('inoqx again');
   assert.doesNotMatch(plain, /data-sc-ref|data-tab="artists"/);
  });
 } finally {
  setRoute({name: 'home'});
  selectSource('all');
  resetAddons();
  if (prevLib) loadLibrary(prevLib);
 }
});

test('artists that land late push nothing down, and only what is missing is asked for again', async () => {
 resetAddons();
 const prevLib = Lib.data;
 loadLibrary({artists: [{id: 'ar1', name: 'late drive', avatar: ['#2A2620', '#3A352C', '#4A4438']}],
  albums: [{id: 'al1', title: 'Late Drive Live', artistId: 'ar1', cover: ['sunset', '#2A2620', '#3A352C', '#4A4438'], songIds: []}], songs: [], playlists: []});
 const asked = [], scArtist = n => ({id: 'soundcloud:users:' + n, name: 'late drive ' + n, permalink: 'https://soundcloud.com/late-' + n});
 let nextId = 700, songsId = 0, foundId = 0;
 const songs = tracks => onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: songsId, failed: false, tracks}});
 const found = (payload, id = foundId) => onBridge({op: 'providerSearchCatalog', payload: {source: 'soundcloud', query_id: id, artists: [], collections: [], failed: false, ...payload}});
 const track = [{identity: {soundCloud: 'https://soundcloud.com/uploader/late-drive'}, title: 'Late Drive', artist: 'uploader', durationMs: 1000}];
 const typed = async (q, wait = 500) => { setRoute({name: 'search', q}); resetProviderSearch(); viewSearch(q); if (wait) await new Promise(resolve => setTimeout(resolve, wait)); };
 try {
  await withBridge({
   providerSearch: payload => { asked.push('songs ' + payload.query); return songsId = ++nextId; },
   providerSearchCatalog: payload => { asked.push('found ' + payload.query); return foundId = ++nextId; },
   providerArtist: () => ++nextId,
   providerCollection: () => ++nextId
  }, async () => {
   onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.3.0', kind: 'provider', source: 'soundcloud', capabilities: ['search', 'browse', 'catalogSearch'], disclaimer: 'x', state: 'on'}]});
   selectSource('all');
   await typed('late drive');
   songs(track);
   const q = document.querySelector('#q');
   const suggested = () => { document.activeElement = q; document.querySelector('#view').contains = () => false; q.value = 'late drive'; suggestFocus(); return document.querySelector('#qSuggest').innerHTML; };
   const early = viewSearch('late drive');
   const suggestedEarly = suggested();
   assert.match(suggestedEarly, /role="option"/, 'the dropdown has its rows');
   found({artists: [scArtist(1), scArtist(2)], collections: [{id: 'soundcloud:playlists:3', title: 'Late Drive', kind: 'album', artist: 'x', permalink: 'https://soundcloud.com/x/sets/late-drive'}]});
   const full = viewSearch('late drive');
   // The one card in the Albums row is still the library's, though SoundCloud's album has the exact name, and the new
   // Artists section comes after it instead of pushing it down.
   const mine = full.indexOf('Late Drive Live</strong>');
   assert.ok(mine > 0 && mine < full.indexOf('data-sc-ref="https://soundcloud.com/late-1"'));
   assert.doesNotMatch(full, /sets\/late-drive"/);
   searchAction('findTab', {dataset: {tab: 'albums'}});
   const albums = viewSearch('late drive');
   assert.ok(albums.indexOf('Late Drive Live</strong>') < albums.indexOf('data-sc-ref="https://soundcloud.com/x/sets/late-drive"'));
   searchAction('findTab', {dataset: {tab: 'all'}});
   assert.equal(suggested(), suggestedEarly, 'the suggestions under the field stay the same');

   // Typed past before the artists landed: the late answer is dropped, and going back shows the songs at once and asks
   // only for the artists.
   await typed('late driv');
   songs(track);
   const old = foundId;
   await typed('late dri');
   found({artists: [scArtist(1)]}, old);
   asked.length = 0;
   await typed('late driv', 0);
   assert.match(viewSearch('late driv'), /late-drive/);
   await new Promise(resolve => setTimeout(resolve, 500));
   assert.deepEqual(asked, ['found late driv']);
   found({artists: [scArtist(3)]});
   assert.match(viewSearch('late driv'), /data-sc-ref="https:\/\/soundcloud\.com\/late-3"/);

   // Artists that failed leave the songs where they are. Trying again asks for the artists alone.
   await typed('late d');
   songs(track);
   const before = viewSearch('late d');
   found({failed: true});
   const failed = viewSearch('late d'), line = failed.match(/<p class="scmsg".*?<\/p>/)[0];
   assert.match(line, /Could not load artists and albums from SoundCloud\. <button data-act="providerSearchRetry" data-source="soundcloud">/);
   assert.equal(failed.replace(line, ''), before, 'the line below the results is all that changed');
   asked.length = 0;
   searchAction('providerSearchRetry', {dataset: {source: 'soundcloud'}});
   assert.deepEqual(asked, ['found late d']);
   assert.equal(viewSearch('late d'), before);
   found({artists: [scArtist(5)]});
   assert.match(viewSearch('late d'), /data-sc-ref="https:\/\/soundcloud\.com\/late-5"/);

   // With no songs, "No results" waits until the artists have answered too. Artists can also land first.
   selectSource('soundcloud');
   await typed('zzqq');
   songs([]);
   assert.match(viewSearch('zzqq'), /Searching SoundCloud/);
   assert.doesNotMatch(viewSearch('zzqq'), /No results/);
   found({});
   assert.match(viewSearch('zzqq'), /No results/);
   await typed('zzqqx');
   songs([]);
   found({failed: true});
   assert.match(viewSearch('zzqqx'), /Could not reach SoundCloud\. <button data-act="providerSearchRetry"/);
   assert.doesNotMatch(viewSearch('zzqqx'), /No results/);
   await typed('late');
   found({artists: [scArtist(4)]});
   assert.match(viewSearch('late'), /data-sc-ref="https:\/\/soundcloud\.com\/late-4"[^]*Searching SoundCloud/);
  });
 } finally {
  setRoute({name: 'home'});
  selectSource('all');
  resetAddons();
  if (prevLib) loadLibrary(prevLib);
 }
});

test('a request for artists that gets lost ends after a time limit and can be tried again', async t => {
 t.mock.timers.enable({apis: ['setTimeout', 'Date']});
 resetAddons();
 const asked = [];
 let nextId = 800, songsId = 0, foundId = 0;
 const songs = tracks => onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: songsId, failed: false, tracks}});
 const track = {identity: {soundCloud: 'https://soundcloud.com/uploader/lost'}, title: 'Lost', artist: 'uploader', durationMs: 1000};
 try {
  await withBridge({
   providerSearch: () => { asked.push('songs'); return songsId = ++nextId; },
   providerSearchCatalog: () => { asked.push('found'); return foundId = ++nextId; }
  }, async () => {
   onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.3.0', kind: 'provider', source: 'soundcloud', capabilities: ['search', 'browse', 'catalogSearch'], disclaimer: 'x', state: 'on'}]});
   selectSource('soundcloud');
   for (const [q, tracks, message] of [['lost nothing', [], /Could not reach SoundCloud\./], ['lost', [track], /Could not load artists and albums from SoundCloud\./]]) {
    asked.length = 0;
    setRoute({name: 'search', q});
    resetProviderSearch();
    viewSearch(q);
    t.mock.timers.tick(1); t.mock.timers.tick(250);
    t.mock.timers.tick(150);
    songs(tracks);
    // A healthy request can wait 15 s for the one before it and then take 15 s of its own.
    t.mock.timers.tick(31999);
    assert.doesNotMatch(viewSearch(q), /Could not/);
    t.mock.timers.tick(1);
    const ended = viewSearch(q), lost = foundId;
    assert.match(ended, message);
    assert.doesNotMatch(ended, /Searching SoundCloud|No results/);
    assert.equal(/data-song=/.test(ended), tracks.length > 0, 'the songs stay');
    searchAction('providerSearchRetry', {dataset: {source: 'soundcloud'}});
    assert.deepEqual(asked, ['songs', 'found', 'found']);
    // The lost answer turns up after all: it belongs to no request any more.
    onBridge({op: 'providerSearchCatalog', payload: {source: 'soundcloud', query_id: lost, artists: [], collections: [], failed: true}});
    assert.doesNotMatch(viewSearch(q), /Could not/);
    onBridge({op: 'providerSearchCatalog', payload: {source: 'soundcloud', query_id: foundId, artists: [{id: 'soundcloud:users:1', name: 'lost', permalink: 'https://soundcloud.com/lost'}], collections: [], failed: false}});
    t.mock.timers.tick(32000);
    assert.match(viewSearch(q), /data-sc-ref="https:\/\/soundcloud\.com\/lost"/);
    assert.doesNotMatch(viewSearch(q), /Could not/, 'an answered request has no time limit left');
   }
  });
 } finally {
  setRoute({name: 'home'});
  selectSource('all');
  resetAddons();
 }
});

test('going back to a query without songs says it is searching until its artists are answered', async t => {
 t.mock.timers.enable({apis: ['setTimeout', 'Date']});
 resetAddons();
 let nextId = 900, songsId = 0, foundId = 0, asked = 0;
 const songs = () => onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: songsId, failed: false, tracks: []}});
 const found = failed => onBridge({op: 'providerSearchCatalog', payload: {source: 'soundcloud', query_id: foundId, artists: [], collections: [], failed}});
 try {
  await withBridge({providerSearch: () => songsId = ++nextId, providerSearchCatalog: () => { asked++; return foundId = ++nextId; }}, async () => {
   onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.3.0', kind: 'provider', source: 'soundcloud', capabilities: ['search', 'browse', 'catalogSearch'], disclaimer: 'x', state: 'on'}]});
   selectSource('soundcloud');
   // Left before the artists were answered, and left after they failed.
   for (const [q, before] of [['quiet', () => {}], ['quiet too', () => found(true)]]) {
    t.mock.timers.tick(500);
    asked = 0;
    setRoute({name: 'search', q});
    viewSearch(q);
    t.mock.timers.tick(1); t.mock.timers.tick(250);
    t.mock.timers.tick(150);
    songs();
    before();
    setRoute({name: 'search', q: 'other'});
    viewSearch('other');
    // Long enough for the other query to be sent.
    t.mock.timers.tick(500);
    setRoute({name: 'search', q});
    // The first drawing, before the request goes out, and the one after it.
    for (const wait of [0, 400]) {
     t.mock.timers.tick(wait);
     const html = viewSearch(q);
     assert.match(html, /Searching SoundCloud\.\.\./);
     assert.doesNotMatch(html, /No results|Could not/);
    }
    assert.equal(asked, 3);
    found(false);
    const done = viewSearch(q);
    assert.match(done, /No results/);
    assert.doesNotMatch(done, /Searching SoundCloud/);
   }
  });
 } finally {
  setRoute({name: 'home'});
  selectSource('all');
  resetAddons();
 }
});

test('an add-on without catalogSearch (0.2.0) searches as before even on a Banana that can ask for artists', async t => {
 t.mock.timers.enable({apis: ['setTimeout', 'Date']});
 resetAddons();
 const asked = [];
 let nextId = 950, songsId = 0;
 const songs = (tracks, failed = false) => onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: songsId, failed, tracks}});
 const track = {identity: {soundCloud: 'https://soundcloud.com/uploader/plain'}, title: 'Plain', artist: 'uploader', durationMs: 1000};
 try {
  await withBridge({
   providerSearch: payload => { asked.push('songs ' + payload.query); return songsId = ++nextId; },
   providerSearchCatalog: payload => { asked.push('found ' + payload.query); return ++nextId; }
  }, async () => {
   onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.2.0', kind: 'provider', source: 'soundcloud', capabilities: ['search', 'resolve', 'browse'], disclaimer: 'x', state: 'on'}]});
   assert.equal(canCatalogSearch('soundcloud'), false);
   selectSource('soundcloud');
   for (const [q, tracks, shown] of [['plain', [track], /data-song=/], ['plain nothing', [], /No results/]]) {
    setRoute({name: 'search', q});
    viewSearch(q);
    t.mock.timers.tick(1); t.mock.timers.tick(250);
    t.mock.timers.tick(150);
    songs(tracks);
    // The answer is final at once: nothing more is on its way, and no time limit for artists runs out later.
    const done = viewSearch(q);
    assert.match(done, shown);
    assert.doesNotMatch(done, /Searching SoundCloud|Could not|data-sc-ref=/);
    t.mock.timers.tick(40000);
    assert.equal(viewSearch(q), done);
   }
   // Going back to a kept answer asks for nothing.
   setRoute({name: 'search', q: 'plain'});
   t.mock.timers.tick(1); t.mock.timers.tick(250);
   t.mock.timers.tick(150);
   assert.match(viewSearch('plain'), /data-song=/);
   assert.doesNotMatch(viewSearch('plain'), /Searching SoundCloud/);
   // A failed search is tried again as a search, as before.
   setRoute({name: 'search', q: 'plain broken'});
   viewSearch('plain broken');
   t.mock.timers.tick(1); t.mock.timers.tick(250);
   t.mock.timers.tick(150);
   songs([], true);
   assert.match(viewSearch('plain broken'), /Could not reach SoundCloud\./);
   searchAction('providerSearchRetry', {dataset: {source: 'soundcloud'}});
   t.mock.timers.tick(1); t.mock.timers.tick(250);
   t.mock.timers.tick(150);
   assert.deepEqual(asked, ['songs plain', 'songs plain nothing', 'songs plain broken', 'songs plain broken']);
  });
 } finally {
  setRoute({name: 'home'});
  selectSource('all');
  resetAddons();
 }
});

test('going back to a recent SoundCloud query shows its answer at once without asking again', async () => {
 resetAddons();
 const link = n => 'https://soundcloud.com/uploader/back-' + n, art = '/art/' + '7'.repeat(32) + '.jpg';
 const sent = [];
 let nextId = 500;
 await withBridge({providerSearch: payload => { sent.push(payload.query); return ++nextId; }}, async () => {
  onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.2.0', kind: 'provider', source: 'soundcloud', capabilities: ['search'], disclaimer: 'x', state: 'on'}]});
  selectSource('soundcloud');
  const answer = (query, tracks, failed = false) => onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: nextId, tracks, failed}});
  const typed = async q => { setRoute({name: 'search', q}); resetProviderSearch(); viewSearch(q); await new Promise(resolve => setTimeout(resolve, 300)); };
  await typed('inoqx');
  answer('inoqx', [{identity: {soundCloud: link(1)}, title: 'Back One', artist: 'inoqx', durationMs: 1000}]);
  onBridge({op: 'providerSearchArt', payload: {source: 'soundcloud', query_id: nextId, covers: [{index: 0, art_url: art}]}});
  await typed('inoq');
  answer('inoq', [{identity: {soundCloud: link(2)}, title: 'Back Two', artist: 'x', durationMs: 1000}]);
  // Deleting the letter and typing it again: the first answer, with its cover, is on screen without a new request.
  setRoute({name: 'search', q: 'inoqx'});
  resetProviderSearch();
  const back = viewSearch('inoqx');
  assert.deepEqual(sent, ['inoqx', 'inoq']);
  assert.match(back, /Back One/);
  assert.doesNotMatch(back, /Searching SoundCloud/);
  assert.ok(back.includes('src="' + art + '"'), 'the cover that arrived for the first answer comes back with it');
  await new Promise(resolve => setTimeout(resolve, 300));
  assert.deepEqual(sent, ['inoqx', 'inoq'], 'no request goes out later either');
  // A cover that arrives after typing on, before the next search goes out, still reaches the kept answer.
  const keptId = nextId;
  await typed('inoqx two');
  answer('inoqx two', [{identity: {soundCloud: link(3)}, title: 'Back Three', artist: 'x', durationMs: 1000}]);
  setRoute({name: 'search', q: 'inoqx tw'});
  resetProviderSearch();
  viewSearch('inoqx tw');
  const late = '/art/' + '8'.repeat(32) + '.jpg';
  onBridge({op: 'providerSearchArt', payload: {source: 'soundcloud', query_id: keptId + 1, covers: [{index: 0, art_url: late}]}});
  assert.ok(!viewSearch('inoqx tw').includes(late), 'the page on screen is not touched');
  setRoute({name: 'search', q: 'inoqx two'});
  resetProviderSearch();
  assert.ok(viewSearch('inoqx two').includes('src="' + late + '"'), 'going back shows the cover that came late');
  sent.length = 0;
  sent.push('inoqx', 'inoq');
  // A failed answer is never kept: the same query asks again.
  await typed('broken');
  answer('broken', [], true);
  await typed('broken');
  assert.deepEqual(sent, ['inoqx', 'inoq', 'broken', 'broken']);
  // Turning the add-on off forgets every kept answer.
  onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.2.0', kind: 'provider', source: 'soundcloud', capabilities: ['search'], disclaimer: 'x', state: 'off'}]});
  onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.2.0', kind: 'provider', source: 'soundcloud', capabilities: ['search'], disclaimer: 'x', state: 'on'}]});
  await typed('inoqx');
  assert.equal(sent.at(-1), 'inoqx');
  assert.equal(sent.length, 5);
 });
 setRoute({name: 'home'});
 selectSource('all');
 resetAddons();
});

test('a SoundCloud song can be liked: the like is kept by its link and Liked songs credits and plays it', async () => {
 resetAddons();
 const link = 'https://soundcloud.com/uploader/kept', id = 'sc.search.' + link, likedId = 'scLike:' + link;
 const sent = [], prevLib = Lib.data;
 loadLibrary({artists: [], albums: [], songs: [1, 2].map(n => ({id: 's' + n, title: 'Local ' + n, artistName: 'L', durationMs: 1000, identity: {local: 'l.' + String(n).repeat(32)}})), playlists: []});
 Lib.songs.set(id, {id, transient: true, providerSearch: true, providerSource: 'soundcloud', title: 'Kept', artistName: 'Up & Co', albumName: '', durationMs: 90000, art: '/art/' + 'a'.repeat(32) + '.jpg', identity: {soundCloud: link}, sc: {link, sound: null}});
 try {
  await withBridge({addSoundCloudLink: p => { sent.push(['link', p.permalink]); return 1; }, startList: p => { sent.push(['list', ...p.tracks.map(t => t.title)]); return 1; }}, () => {
   toggleLike(id);
   assert.equal(isLikedSong(id), true);
   assert.deepEqual({...store.scLikes[link], likedAt: 0}, {title: 'Kept', artist: 'Up & Co', durationMs: 90000, likedAt: 0});
   // The search result goes with the search; the liked song stays, with the cover it had.
   Lib.songs.delete(id);
   const html = viewLiked({name: 'liked'});
   assert.ok(html.includes('data-song="' + likedId + '"'));
   assert.ok(html.includes('src="/art/' + 'a'.repeat(32) + '.jpg"'));
   assert.match(html, /<span class="tr-svc">.*?<span class="sr">SoundCloud<\/span><\/span><span data-artist-name="Up &amp; Co" data-artist-source="soundcloud">Up &amp; Co<\/span>/);
   // Picking a saved like still plays its public link when the add-on is unavailable.
   const local = [...Lib.songs.values()].filter(s => !s.sc && !s.transient).slice(0, 2);
   A.playList([local[0].id, likedId, local[1].id], 1, null, false, true);
   assert.deepEqual(sent, [['link', link]], 'only the picked song starts');
   A.playList([likedId, local[0].id, local[1].id], 0, null);
   assert.deepEqual(sent, [['link', link], ['list', local[0].title, local[1].title]]);
   assert.match(document.querySelector('#toast').innerHTML, /Could not play Kept on SoundCloud/);
   onLinkQueued([{id: 77, track: {identity: {soundCloud: link}}}]);
   // The row shows as playing though the queue has its own id for the song.
   Lib.songs.set('sc.77', {id: 'sc.77', title: 'Kept', artistName: 'Up & Co', sc: {link, sound: null}});
   const marks = new Map(), row = song => ({dataset: {song}, classList: {toggle: (c, on) => marks.set(song, on)}});
   const list = [likedId, 'scLike:https://soundcloud.com/uploader/other'].map(row), all = document.querySelectorAll, cur = S.cur;
   document.querySelectorAll = sel => sel === '[data-song]' ? list : [];
   S.cur = {key: 77, song: 'sc.77'};
   try { markPlaying(); } finally { document.querySelectorAll = all; S.cur = cur; Lib.songs.delete('sc.77'); }
   assert.deepEqual([...marks.values()], [true, false]);
   toggleLike(likedId);
   assert.deepEqual(store.scLikes, {});
  });
 } finally { Lib.songs.delete(id); Lib.songs.delete(likedId); delete store.scLikes[link]; if (prevLib) loadLibrary(prevLib); }
});

test('All sources includes SoundCloud add-on tracks, merges duplicates with both logos, and keeps local results on error', async () => {
 resetAddons();
 const prevLib = Lib.data;
 loadLibrary({
  artists: [{id: 'ar1', name: 'Synth Rider', avatar: ['#2A2620', '#3A352C', '#4A4438']}],
  albums: [{id: 'al1', title: 'Midnight', artistId: 'ar1', year: 2024, cover: ['sunset', '#2A2620', '#3A352C', '#4A4438']}],
  songs: [{id: 's1', title: 'Neon Highway', artistId: 'ar1', albumId: 'al1', durationMs: 200000}],
  playlists: []
 });
 setRoute({name: 'search', q: 'neon'});
 const sent = [];
 let nextId = 50;
 try {
  await withBridge({
   providerSearch: payload => { sent.push(payload); return ++nextId; },
   addSoundCloudLink: () => 1
  }, async () => {
   // With no add-on on, All sources sends no providerSearch request.
   selectSource('all');
   const withoutAddon = viewSearch('neon');
   await new Promise(resolve => setTimeout(resolve, 300));
   assert.deepEqual(sent, []);
   assert.match(withoutAddon, /Neon Highway/);

   // Turn SoundCloud add-on on and search All sources.
   onAddons({
    addons: [{
     id: 'soundcloud-web',
     name: 'SoundCloud (unofficial)',
     version: '0.1.0',
     kind: 'provider',
     source: 'soundcloud',
     capabilities: ['search'],
     disclaimer: 'Use at your own risk.',
     state: 'on'
    }]
   });
   sent.length = 0;
   resetProviderSearch();
   const loadingAll = viewSearch('neon');
   // Local results still show while SoundCloud is loading.
   assert.match(loadingAll, /Neon Highway/);
   assert.match(loadingAll, /Searching SoundCloud\.\.\./);

   await new Promise(resolve => setTimeout(resolve, 300));
   assert.deepEqual(sent, [{source: 'soundcloud', query: 'neon'}]);

   // Return one matching song (merges with local s1: same title/artist/duration) and one SoundCloud-only song.
   onBridge({
    op: 'providerSearchResults',
    payload: {
     source: 'soundcloud',
     query_id: nextId,
     tracks: [
      {
       identity: {soundCloud: 'https://soundcloud.com/synth/neon-highway'},
       title: 'Neon Highway',
       artist: 'Synth Rider',
       durationMs: 201000
      },
      {
       identity: {soundCloud: 'https://soundcloud.com/synth/neon-rain'},
       title: 'Neon Rain',
       artist: 'Cloud DJ',
       durationMs: 180000
      }
     ],
     failed: false
    }
   });
   const merged = viewSearch('neon');
   // Merged song carries both SoundCloud and local logos in play order, and tab count reflects 2 songs (1 merged + 1 SC-only).
   assert.match(merged, /Plays from SoundCloud\. Also on this computer/);
   assert.match(merged, /Neon Rain/);
   assert.match(merged, /data-tab="songs"[^>]*>Songs<span>2<\/span>/);

   // Provider tracks must not leak into Local-only search.
   selectSource('local');
   const localOnly = viewSearch('neon');
   assert.match(localOnly, /Neon Highway/);
   assert.doesNotMatch(localOnly, /Neon Rain/);

   // SoundCloud failure in All sources keeps local results visible. ("neon" itself is answered from the recent answers.)
   selectSource('all');
   resetProviderSearch();
   setRoute({name: 'search', q: 'neon high'});
   viewSearch('neon high');
   await new Promise(resolve => setTimeout(resolve, 300));
   onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: nextId, tracks: [], failed: true}});
   const failedAll = viewSearch('neon high');
   assert.match(failedAll, /Neon Highway/);
   assert.match(failedAll, /Could not reach SoundCloud\./);
  });
 } finally {
  setRoute({name: 'home'});
  selectSource('all');
  resetAddons();
  if (prevLib) loadLibrary(prevLib);
 }
});

test('Non-SoundCloud add-on search (Spotify) renders standard results and merges into All sources', async () => {
 resetAddons();
 loadLibrary({artists: [], albums: [], songs: [], playlists: []});
 setRoute({name: 'search', q: 'midnight city'});
 const sent = [];
 let nextId = 200;
 try {
  await withBridge({
   providerSearch: payload => { sent.push(payload); return ++nextId; }
  }, async () => {
   onAddons({
    addons: [{
     id: 'spotify-librespot',
     name: 'Spotify (unofficial)',
     version: '0.1.0',
     kind: 'provider',
     source: 'spotify',
     capabilities: ['search'],
     disclaimer: 'Use at your own risk.',
     state: 'on'
    }]
   });

   selectSource('spotify');
   const loading = viewSearch('midnight city');
   assert.match(loading, /Searching Spotify\.\.\./);
   await new Promise(resolve => setTimeout(resolve, 300));
   assert.deepEqual(sent, [{source: 'spotify', query: 'midnight city'}]);
   const spotifyId = nextId;

   onBridge({
    op: 'providerSearchResults',
    payload: {
     source: 'spotify',
     query_id: spotifyId,
     tracks: [
      {
       identity: {spotify: '4uLU6hMCjMI75M1A2tKUQC'},
       title: 'Midnight City',
       artist: 'M83',
       album: 'Hurry Up',
       durationMs: 243000
      },
      {
       identity: {spotify: '7GhIk7Il098yCjg4BQjzvb'},
       title: 'Midnight City (Live)',
       artist: 'M83',
       durationMs: 255000
      }
     ],
     failed: false
    }
   });
   const done = viewSearch('midnight city');
   assert.match(done, /<h2>Top result<\/h2>/);
   assert.match(done, /Midnight City/);
   assert.match(done, /M83/);
   assert.match(done, /Midnight City \(Live\)/);
   assert.match(done, /4:15/);
   assert.doesNotMatch(done, /No results for/);
   assert.doesNotMatch(done, /data-act="like"/);

   // All sources shows the Spotify tracks too, straight from the recent answer to the same query.
   sent.length = 0;
   selectSource('all');
   const allHtml = viewSearch('midnight city');
   await new Promise(resolve => setTimeout(resolve, 300));
   assert.deepEqual(sent, []);
   assert.match(allHtml, /Midnight City/);
   assert.match(allHtml, /aria-label="Spotify"/);
   // A new query in All sources asks Spotify.
   viewSearch('midnight');
   await new Promise(resolve => setTimeout(resolve, 300));
   assert.deepEqual(sent, [{source: 'spotify', query: 'midnight'}]);
   onBridge({
    op: 'providerSearchResults',
    payload: {
     source: 'spotify',
     query_id: nextId,
     tracks: [{
      identity: {spotify: '4uLU6hMCjMI75M1A2tKUQC'},
      title: 'Midnight City',
      artist: 'M83',
      durationMs: 243000
     }],
     failed: false
    }
   });
   assert.match(viewSearch('midnight'), /Midnight City/);
  });
 } finally {
  selectSource('all');
  resetAddons();
 }
});

test('Transient provider search songs are evicted on replacement, reset, and library reload without touching queued SoundCloud items', async () => {
 resetAddons();
 loadLibrary({artists: [], albums: [], songs: [], playlists: []});
 setRoute({name: 'search', q: 'alpha'});
 let nextId = 300;
 try {
  await withBridge({
   providerSearch: () => ++nextId
  }, async () => {
   onAddons({
    addons: [{
     id: 'soundcloud-web',
     name: 'SoundCloud (unofficial)',
     version: '0.1.0',
     kind: 'provider',
     source: 'soundcloud',
     capabilities: ['search'],
     disclaimer: 'Use at your own risk.',
     state: 'on'
    }]
   });

   // Add a real queued SoundCloud item to verify it survives eviction and library reloads.
   Lib.songs.set('sc.queued-1', {
    id: 'sc.queued-1',
    title: 'Queued SC Track',
    artistName: 'Uploader',
    sc: {link: 'https://soundcloud.com/u/queued-1', sound: null}
   });

   selectSource('soundcloud');
   viewSearch('alpha');
   await new Promise(resolve => setTimeout(resolve, 300));
   onBridge({
    op: 'providerSearchResults',
    payload: {
     source: 'soundcloud',
     query_id: nextId,
     tracks: [{
      identity: {soundCloud: 'https://soundcloud.com/u/alpha-1'},
      title: 'Alpha One',
      artist: 'Artist A',
      durationMs: 120000
     }],
     failed: false
    }
   });
   viewSearch('alpha');
   assert.equal(Lib.songs.has('sc.search.https://soundcloud.com/u/alpha-1'), true);

   // The old songs stay until the new query is answered, then they are evicted.
   setRoute({name: 'search', q: 'beta'});
   viewSearch('beta');
   assert.equal(Lib.songs.has('sc.search.https://soundcloud.com/u/alpha-1'), true);
   assert.equal(Lib.songs.has('sc.queued-1'), true);

   await new Promise(resolve => setTimeout(resolve, 300));
   onBridge({
    op: 'providerSearchResults',
    payload: {
     source: 'soundcloud',
     query_id: nextId,
     tracks: [{
      identity: {soundCloud: 'https://soundcloud.com/u/beta-1'},
      title: 'Beta One',
      artist: 'Artist B',
      durationMs: 130000
     }],
     failed: false
    }
   });
   viewSearch('beta');
   assert.equal(Lib.songs.has('sc.search.https://soundcloud.com/u/beta-1'), true);

   // loadLibrary() must not preserve transient provider search songs, while keeping queued sc.<entry> items.
   loadLibrary({artists: [], albums: [], songs: [], playlists: []});
   assert.equal(Lib.songs.has('sc.search.https://soundcloud.com/u/beta-1'), false);
   assert.equal(Lib.songs.has('sc.queued-1'), true);

   // Re-populate and verify resetProviderSearch() evicts transient search songs too.
   viewSearch('beta');
   assert.equal(Lib.songs.has('sc.search.https://soundcloud.com/u/beta-1'), true);
   resetProviderSearch();
   assert.equal(Lib.songs.has('sc.search.https://soundcloud.com/u/beta-1'), false);
   assert.equal(Lib.songs.has('sc.queued-1'), true);
  });
 } finally {
  Lib.songs.delete('sc.queued-1');
  selectSource('all');
  resetAddons();
 }
});

test('Provider browse receiver handles providerArtist and providerCollection via onBridge', async () => {
 resetAddons();
 const sent = [];
 let nextId = 400;
 try {
  await withBridge({
   providerArtist: payload => { sent.push(['artist', payload]); return ++nextId; },
   providerCollection: payload => { sent.push(['collection', payload]); return ++nextId; }
  }, () => {
   onAddons({
    addons: [{
     id: 'soundcloud-web',
     name: 'SoundCloud (unofficial)',
     version: '0.1.2',
     kind: 'provider',
     source: 'soundcloud',
     capabilities: ['search', 'resolve', 'browse'],
     disclaimer: 'Use at your own risk.',
     state: 'on'
    }]
   });

   assert.equal(canProviderBrowse('soundcloud'), true);
   assert.equal(canProviderBrowse('apple'), false);

   const artistEntry = requestProviderArtist('soundcloud', 'https://soundcloud.com/uploader');
   assert.equal(artistEntry.state, 'loading');
   const artistId = nextId;
   assert.deepEqual(sent[0], ['artist', {source: 'soundcloud', ref: 'https://soundcloud.com/uploader'}]);

   // Stale query_id is ignored.
   onBridge({
    op: 'providerArtist',
    payload: {
     source: 'soundcloud',
     query_id: 999,
     artist: {id: 'soundcloud:users:1', name: 'Wrong', permalink: 'https://soundcloud.com/wrong'},
     tracks: [],
     collections: [],
     failed: false
    }
   });
   assert.equal(providerArtistState('soundcloud', 'https://soundcloud.com/uploader').state, 'loading');

   onBridge({
    op: 'providerArtist',
    payload: {
     source: 'soundcloud',
     query_id: artistId,
     artist: {id: 'soundcloud:users:42', name: 'Uploader', permalink: 'https://soundcloud.com/uploader'},
     tracks: [{identity: {soundCloud: 'https://soundcloud.com/uploader/song'}, title: 'Song', artist: 'Uploader'}],
     collections: [{id: 'soundcloud:playlists:7', title: 'EP', kind: 'ep', artist: 'Uploader', permalink: 'https://soundcloud.com/uploader/sets/ep'}],
     failed: false
    }
   });
   const artistDone = providerArtistState('soundcloud', 'https://soundcloud.com/uploader');
   assert.equal(artistDone.state, 'done');
   assert.equal(artistDone.artist.name, 'Uploader');
   assert.equal(artistDone.tracks.length, 1);
   assert.equal(artistDone.collections.length, 1);

   const colEntry = requestProviderCollection('soundcloud', 'https://soundcloud.com/uploader/sets/ep');
   assert.equal(colEntry.state, 'loading');
   const colId = nextId;
   onBridge({
    op: 'providerCollection',
    payload: {
     source: 'soundcloud',
     query_id: colId,
     collection: {id: 'soundcloud:playlists:7', title: 'EP', kind: 'ep', artist: 'Uploader', permalink: 'https://soundcloud.com/uploader/sets/ep'},
     tracks: [{identity: {soundCloud: 'https://soundcloud.com/uploader/song'}, title: 'Song', artist: 'Uploader'}],
     failed: false
    }
   });
   const colDone = providerCollectionState('soundcloud', 'https://soundcloud.com/uploader/sets/ep');
   assert.equal(colDone.state, 'done');
   assert.equal(colDone.collection.title, 'EP');
   assert.equal(colDone.tracks.length, 1);

   const retryCol = requestProviderCollection('soundcloud', 'https://soundcloud.com/uploader/sets/missing');
   assert.equal(retryCol.state, 'loading');
   onBridge({
    op: 'providerCollection',
    payload: {source: 'soundcloud', query_id: nextId, tracks: [], failed: true}
   });
   assert.equal(providerCollectionState('soundcloud', 'https://soundcloud.com/uploader/sets/missing').state, 'failed');
  });
 } finally {
  resetAddons();
 }
 assert.equal(providerArtistState('soundcloud', 'https://soundcloud.com/uploader'), null);
 assert.equal(providerCollectionState('soundcloud', 'https://soundcloud.com/uploader/sets/ep'), null);
});

test('Add-on songs play and queue from the standard results, and take the length the add-on reports while playing', async () => {
 resetAddons();
 loadLibrary({artists: [], albums: [], songs: [], playlists: []});
 setRoute({name: 'search', q: 'night'});
 const track = {identity: {addon: {source: 'spotify', id: 'spotify:track:abc'}}, title: 'Night <Drive>', artist: 'Band'};
 let requestId = 700;
 try {
  await withBridge({providerSearch: () => ++requestId}, async () => {
   onBridge({op: 'addons', payload: {addons: [{
    id: 'spotify-librespot', name: 'Spotify', version: '0.1.0', source: 'spotify', capabilities: ['search', 'play'], disclaimer: 'Risk.', state: 'on'
   }]}});
   selectSource('spotify');
   viewSearch('night');
   await new Promise(resolve => setTimeout(resolve, 300));
   onBridge({op: 'providerSearchResults', payload: {source: 'spotify', query_id: requestId, tracks: [track], failed: false}});
   const html = viewSearch('night');
   assert.match(html, /aria-label="Play Night &lt;Drive&gt;"/);
   assert.match(html, /data-act="rowMore"/);
   assert.doesNotMatch(html, /data-act="like"/);
   const id = /data-song="([^"]+)"/.exec(html)[1];
   assert.deepEqual(metaOf(id).identity, track.identity);
   assert.equal(likeableSong(id), false);
   assert.equal(playlistableSong(id), false);
   assert.deepEqual(songMenuItems(id).filter(item => item !== '-').map(item => item.id), ['next', 'queue', 'info', 'share']);

   assert.equal(Lib.songs.get(id).durationMs, 0);
   onBridge({op: 'snapshot', payload: {state: 'open', playing: true, current: {entry: {id: 'e1', track: {...track, durationMs: 181000}}}}});
   assert.equal(curSong().id, id);
   assert.equal(curSong().durationMs, 181000);
  });
 } finally {
  onBridge({op: 'snapshot', payload: {state: 'open'}});
  selectSource('all');
  resetAddons();
 }
});

test('typing quickly sends no request for artists and albums until it pauses', async t => {
 resetAddons();
 t.mock.timers.enable({apis: ['setTimeout', 'Date']});
 const asked = [];
 let nextId = 1200, songsId = 0;
 // A millisecond at a time, so a timer set by another one starts at the right moment.
 const pass = ms => { while (ms--) t.mock.timers.tick(1); };
 try {
  await withBridge({
   providerSearch: () => songsId = ++nextId,
   providerSearchCatalog: payload => { asked.push(payload.query); return ++nextId; }
  }, async () => {
   onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.3.0', kind: 'provider', source: 'soundcloud', capabilities: ['search', 'browse', 'catalogSearch'], disclaimer: 'x', state: 'on'}]});
   selectSource('all');
   // A key every 300 ms: slow enough for song searches to go out and be answered, too fast for the rest.
   for (const q of ['lov', 'love', 'lover', 'lovers']) {
    setRoute({name: 'search', q});
    viewSearch(q);
    pass(250);
    onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: songsId, failed: false, tracks: []}});
    pass(50);
   }
   // The last key was 300 ms ago, and its songs were asked for later than that: only the key counts.
   pass(99);
   assert.deepEqual(asked, []);
   pass(1);
   assert.deepEqual(asked, ['lovers']);
  });
 } finally {
  resetAddons();
 }
});

// What the ··· menu of an add-on's row holds, read from the menu the page opens.
function moreMenu(id) {
 const menu = document.querySelector('#menu');
 globalThis.innerWidth = 1000; globalThis.innerHeight = 800;
 menu._items = null;
 openAddonMore({getAttribute: () => null, setAttribute() {}, focus() {}, getBoundingClientRect: () => ({left: 0, right: 0, top: 0, bottom: 0})}, id);
 return menu._items || [];
}

test('Settings can forget a SoundCloud session that failed to restore', async () => {
 resetAddons();
 const sent = [];
 const addon = {id: 'soundcloud-web', name: 'SoundCloud', version: '0.2.0', kind: 'provider', source: 'soundcloud',
  enabled: true, official: true, state: 'on', capabilities: ['search', 'account']};
 await withBridge({addonAccount: payload => sent.push(payload)}, () => {
  for (const problem of ['sessionRestoreFailed', 'signOutFailed']) {
   onAddons({addons: [{...addon, account: {state: 'signedOut', problem}}]});
   assert.deepEqual(moreMenu(addon.id).filter(i => i.id === 'disconnect').map(i => i.label), ['Forget saved sign-in']);
   assert.equal(addonSignOut(addon.id), true);
  }
  onAddons({addons: [{...addon, account: {state: 'signedOut'}}]});
  assert.deepEqual(moreMenu(addon.id).filter(i => i.id === 'disconnect'), []);
  assert.equal(addonSignOut(addon.id), false);
 });
 assert.deepEqual(sent, Array(2).fill({id: addon.id, action: 'signOut'}));
 resetAddons();
});

test('a SoundCloud uploader joins the artist card of the same name, or gets one for the exact search', async () => {
 resetAddons();
 const prevLib = Lib.data;
 loadLibrary({artists: [{id: 'ar1', name: 'Inoqx', avatar: ['#2A2620', '#3A352C', '#4A4438']}], albums: [], songs: [], playlists: []});
 let nextId = 4000;
 const track = (path, title, artist) => ({identity: {soundCloud: 'https://soundcloud.com/' + path}, title, artist, durationMs: 100000});
 try {
  await withBridge({providerSearch: () => ++nextId}, async () => {
   onAddons({addons: [{id: 'soundcloud-web', name: 'SoundCloud', version: '0.2.0', kind: 'provider', source: 'soundcloud', capabilities: ['search', 'browse'], disclaimer: 'x', state: 'on'}]});
   const answered = async (q, tracks) => {
    setRoute({name: 'search', q});
    resetProviderSearch();
    viewSearch(q);
    await new Promise(resolve => setTimeout(resolve, 300));
    onBridge({op: 'providerSearchResults', payload: {source: 'soundcloud', query_id: nextId, tracks, failed: false}});
    return viewSearch(q);
   };
   selectSource('all');
   // Two profiles share the name: the one whose song the add-on ranks first is taken.
   const joined = await answered('inoqx', [track('inoqx-first/a', 'One', 'inoqx'), track('inoqx-second/b', 'Two', 'inoqx')]);
   // The card's button is labelled with the card's own spelling of the name; a song's link uses the uploader's.
   assert.match(joined, /data-id="https:\/\/soundcloud\.com\/inoqx-first"[^>]*aria-label="Inoqx, SoundCloud artist page"/);
   assert.match(joined, /data-route="artist" data-id="ar1"/, 'the local page keeps its button');
   assert.doesNotMatch(joined, /inoqx-second"[^>]*aria-label="Inoqx,|data-sc-ref/);
   // A partial name never joins.
   const partial = await answered('inoqx e', [track('inoqxfan/a', 'Inoqx edit', 'inoqx fan')]);
   assert.doesNotMatch(partial, /aria-label="Inoqx, SoundCloud artist page"/);
   // No card of its own name elsewhere: the exact search text makes a SoundCloud card, a part of it does not.
   const own = await answered('zzzm', [track('zzzm/a', 'Three', 'zzzm')]);
   assert.match(own, /data-sc-ref="https:\/\/soundcloud\.com\/zzzm"/);
   assert.doesNotMatch(await answered('zzz', [track('zzzm/a', 'Three', 'zzzm')]), /data-sc-ref/);
   selectSource('soundcloud');
   assert.match(await answered('inoqx', [track('inoqx-first/a', 'One', 'inoqx')]), /data-route="scArtist"/);
  });
 } finally {
  setRoute({name: 'home'});
  selectSource('all');
  resetAddons();
  if (prevLib) loadLibrary(prevLib);
 }
});

test('a disclaimer is shown whole when its letters take two code units each', () => {
 resetAddons();
 const disclaimer = '\u{1f34c}'.repeat(450);
 onAddons({addons: [{id: 'mine', name: 'Mine', version: '0.1.0', kind: 'provider', source: 'soundcloud', capabilities: ['search'], disclaimer, state: 'off'}]});
 assert.equal(ADDONS.list[0].disclaimer, disclaimer);
 resetAddons();
});
