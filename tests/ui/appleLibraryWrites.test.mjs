// Changes in the listener's Apple Music library: what a click sends, what each answer says, and what is never sent. The
// host here is a fake that keeps the page's messages; nothing talks to Apple.
import { after, test, mock } from 'node:test';
import assert from 'node:assert/strict';
import {
  env, AB, Lib, browses, card, connectApple, lastId, onBridge, page, ref, sentLog, song, songRow, status, wire
} from './appleLibrary/fixture.mjs';

const { REREAD_MS, WRITES, WRITE_SONGS, WRITE_TIMEOUT_MS, addToApplePlaylist, appleWritable, applePlaylistItems, createApplePlaylist, editableApplePlaylists, appleFavoriteItem, favoriteOnApple, followOnApple, unfavoriteOnApple, openNewApplePlaylist, resetWrites, saveAppleAlbum, saveToAppleLibrary, setFollow, applePlaylistRights, closeNewApplePlaylist, confirmApplePrompt, openAppleDelete, openAppleRename, removeFromApplePlaylist } = await import('../../ui/js/appleLibraryWrites.js');
const { appleTrackId } = await import('../../ui/js/apple.js');
const { store } = await import('../../ui/js/state.js');
const { openSongContextMenu, songMenuItems, runSongPick } = await import('../../ui/js/actions.js');
const { ORDER_MAX, appleOrderBlock, appleReorderable, appleSteps, dropAppleRow, moveAppleRow, placeRow, stepAppleRow } = await import('../../ui/js/appleReorder.js');
const { clearAllListQueries, setListQuery } = await import('../../ui/js/logic/listTools.js');
const { reg } = await import('../../ui/js/browse/collections.js');
const { openSubMenu } = await import('../../ui/js/ui/menu.js');

const toastEl = env.el('#toast'), menu = env.el('#menu');
const text = () => toastEl.innerHTML;
let sent = [], nextId = 9000;
const answer = (result, request = nextId) => onBridge({ op: 'appleLibraryWrite', payload: { request, result } });
const apple = n => appleTrackId({ identity: { catalog: String(n) }, title: 'Song ' + n, artist: 'Band', album: 'Album', durationMs: 180000 });
const LISTS = () => [
 { ...card('playlist', 'm1', 'Mine', null, { ns: 'library', trackCount: 5 }), canAdd: true },
 card('playlist', 's1', 'Shared', null, { ns: 'library', trackCount: 5 }),
 { ...card('playlist', 'c1', 'Catalog', null), canAdd: true }
];
function setup() {
 resetWrites();
 connectApple();
 page(lastId('libraryPlaylists'), 'libraryPlaylists', LISTS());
 sent = []; toastEl.innerHTML = ''; toastEl._undo = undefined;
 window.banana.appleLibraryWrite = payload => { sent.push(payload); return ++nextId; };
}
const mine = () => editableApplePlaylists()[0];
// A change that an earlier test left waiting has a real timer, and only the real clock can end it.
function fakeTimers() {
 resetWrites();
 mock.timers.enable({ apis: ['setTimeout'] });
}
// Ends a test with fake timers. All of them run out first: one that is cleared after the reset would break the next test's timers.
function realTimers() {
 resetWrites();
 mock.timers.tick(WRITE_TIMEOUT_MS);
 mock.timers.reset();
 AB.cols.delete('playlistTracks:library.playlist.m1');
}
// A change still waiting would keep the process open until its timeout.
after(resetWrites);

test('only a library playlist Apple calls editable is offered', () => {
 setup();
 assert.deepEqual(editableApplePlaylists().map(c => c.title), ['Mine']);
 assert.deepEqual(applePlaylistItems().items.map(i => i.label), ['New Apple Music playlist', 'Mine']);
 status('signedOut');
 assert.deepEqual(editableApplePlaylists(), []);
});

test('songs go to the playlist once, in order, and the count follows Apple\'s yes', () => {
 setup();
 assert.equal(addToApplePlaylist(mine(), [apple(9002), apple(9001)]), true);
 assert.deepEqual(sent, [{ action: 'addToPlaylist', playlist: ref('playlist', 'm1', 'library'), songs: ['9002', '9001'] }]);
 assert.match(text(), /Adding 2 songs to Mine/);
 assert.equal(mine().trackCount, 5, 'not before Apple answers');
 answer('added');
 assert.match(text(), /Added 2 songs to Mine on Apple Music/);
 assert.equal(mine().trackCount, 7);
 answer('refused');
 assert.match(text(), /Added 2 songs/, 'a second answer changes nothing');
 assert.equal(sent.length, 1);
 assert.equal(WRITES.size, 0);
});

test('each answer says what happened, and an unclear one never offers to add again', () => {
 for (const [result, words] of [['refused', /did not accept the change to Mine. Nothing was added/], ['appleBusy', /busy, so nothing was changed/], ['appleUnavailable', /isn't connected|isn&#39;t connected/], ['notListed', /out of date/], ['unconfirmed', /Look at Mine before you add again/], ['atEnd', /did not confirm the change, but Mine ends with this song/], ['strange', /did not confirm/]]) {
  setup();
  addToApplePlaylist(mine(), [apple(9001)]);
  answer(result);
  assert.match(text(), words, result);
  assert.doesNotMatch(text(), /<button/, result);
  assert.equal(mine().trackCount, 5, result);
  assert.equal(sent.length, 1);
 }
});

test('no answer at all ends as not confirmed, and a late one is dropped', () => {
 setup();
 fakeTimers();
 try {
  addToApplePlaylist(mine(), [apple(9001)]);
  mock.timers.tick(WRITE_TIMEOUT_MS);
  assert.match(text(), /did not confirm/);
  answer('added');
  assert.match(text(), /did not confirm/);
  assert.equal(sent.length, 1);
 } finally { realTimers(); }
});

test('a lost connection keeps the change until the host says what became of it', () => {
 for (const [result, words] of [['unconfirmed', /Look at Mine before you add again/], ['appleUnavailable', /nothing was changed/]]) {
  setup();
  addToApplePlaylist(mine(), [apple(9001)]);
  status('recovering');
  assert.equal(WRITES.size, 1);
  answer(result);
  assert.match(text(), words);
  assert.equal(WRITES.size, 0);
  assert.equal(sent.length, 1);
 }
});

test('an open playlist is read again a moment after the change', () => {
 setup();
 fakeTimers();
 try {
  const entry = { key: 'playlistTracks:library.playlist.m1', view: 'playlistTracks', detail: ref('playlist', 'm1', 'library'), state: 'done', items: [], songs: new Set(), after: [], reqId: null, more: 'idle', follow: 0 };
  AB.cols.set(entry.key, entry);
  sentLog.length = 0;
  addToApplePlaylist(mine(), [apple(9001)]);
  answer('added');
  assert.equal(browses().length, 0);
  mock.timers.tick(REREAD_MS);
  assert.equal(entry.state, 'loading');
  AB.cols.delete(entry.key);
 } finally { realTimers(); }
});

test('saving can be tried again, because Apple keeps one copy', () => {
 setup();
 assert.equal(saveToAppleLibrary([apple(9001)]), true);
 assert.deepEqual(sent, [{ action: 'saveSongs', songs: ['9001'] }]);
 answer('unconfirmed');
 assert.match(text(), /Try again/);
 toastEl._undo();
 assert.equal(sent.length, 2);
 answer('added');
 assert.match(text(), /Saved 1 song to your Apple Music library/);
 saveAppleAlbum(ref('album', 'al1', 'catalog'), 'Blue');
 assert.deepEqual(sent.at(-1), { action: 'saveAlbum', album: ref('album', 'al1', 'catalog') });
 answer('refused');
 assert.match(text(), /Nothing was saved/);
});

test('a save is not offered again once the account it was meant for is gone', () => {
 setup();
 saveToAppleLibrary([apple(9001)]);
 status('signedOut');
 answer('unconfirmed');
 assert.match(text(), /did not confirm/);
 assert.doesNotMatch(text(), /Try again/);
 setup();
 saveToAppleLibrary([apple(9001)]);
 answer('unconfirmed');
 const again = toastEl._undo;
 status('signedOut');
 connectApple();
 again();
 assert.equal(sent.length, 1, 'a click on the old message sends nothing to the new account');
});

test('an old Try again sends nothing even before the next account is known', () => {
 setup();
 AB.gen = null;
 favoriteOnApple(ref('album', 'al9', 'catalog'), 'Blue');
 answer('unconfirmed');
 const again = toastEl._undo;
 status('signedOut');
 status('connected');
 AB.gen = null;
 again();
 assert.equal(sent.length, 1);
 assert.match(text(), /Nothing was sent/);
});

test('a catalog album or playlist becomes a favorite by its reference, once', () => {
 setup();
 for (const kind of ['album', 'playlist']) {
  const item = ref(kind, kind + '1', 'catalog');
  assert.equal(favoriteOnApple(item, 'Blue <1>'), true);
  assert.deepEqual(sent.at(-1), { action: 'favorite', item });
  answer('added');
  assert.match(text(), /Added Blue &lt;1&gt; to your Apple Music favorites/);
 }
 favoriteOnApple(ref('album', 'al1', 'catalog'), 'Blue');
 answer('refused');
 assert.match(text(), /did not accept Blue as a favorite/);
 assert.doesNotMatch(text(), /<button|Banana/);
 assert.equal(sent.length, 3);
 favoriteOnApple(ref('album', 'al1', 'catalog'), 'Blue');
 answer('unconfirmed');
 toastEl._undo();
 assert.equal(sent.length, 5, 'Try again is a click of its own');
 assert.equal(favoriteOnApple('9001', 'Blue'), false);
});

test('only an album or playlist Apple Music took from here can be taken back, in the same account', () => {
 setup();
 const item = ref('album', 'al7', 'catalog');
 assert.equal(appleFavoriteItem(item).id, 'appleFav');
 assert.equal(unfavoriteOnApple(item, 'Blue'), false, 'Banana does not know it as a favorite');
 favoriteOnApple(item, 'Blue');
 answer('unconfirmed');
 assert.equal(appleFavoriteItem(item).id, 'appleFav', 'nobody knows');
 favoriteOnApple(item, 'Blue');
 answer('added');
 assert.equal(appleFavoriteItem(item).label, 'Remove from Apple Music favorites');
 assert.equal(appleFavoriteItem(ref('playlist', 'al7', 'catalog')).id, 'appleFav');
 unfavoriteOnApple(item, 'Blue');
 assert.deepEqual(sent.at(-1), { action: 'unfavorite', item });
 answer('refused');
 assert.match(text(), /did not accept the change, so your favorites there stay as they are/);
 assert.equal(appleFavoriteItem(item).id, 'appleUnfav');
 unfavoriteOnApple(item, 'Blue');
 answer('removed');
 assert.match(text(), /Removed Blue from your Apple Music favorites.*Undo/);
 assert.equal(appleFavoriteItem(item).id, 'appleFav');
 toastEl._undo();
 assert.deepEqual(sent.at(-1), { action: 'favorite', item });
 answer('added');
 assert.equal(appleFavoriteItem(item).id, 'appleUnfav');
 unfavoriteOnApple(item, 'Blue');
 answer('removed');
 const old = toastEl._undo, count = sent.length;
 favoriteOnApple(item, 'Blue');
 answer('added');
 status('signedOut');
 connectApple();
 assert.equal(appleFavoriteItem(item).id, 'appleFav', 'the next account starts empty');
 old();
 assert.equal(sent.length, count + 1);
 assert.match(text(), /Nothing was sent/);
});

test('following an Apple artist asks Apple Music once, and so does unfollowing', () => {
 setup();
 store.follows.add('apple.artist.5765');
 assert.equal(followOnApple('apple.artist.5765', 'Mitski', true), true);
 assert.deepEqual(sent, [{ action: 'favoriteArtist', artist: '5765' }]);
 answer('refused');
 assert.match(text(), /did not accept Mitski as a favorite. You still follow Mitski in Banana/);
 followOnApple('apple.artist.5765', 'Mitski', true);
 answer('appleBusy');
 assert.match(text(), /busy.*You still follow Mitski in Banana/);
 setFollow('apple.artist.5765', false);
 followOnApple('apple.artist.5765', 'Mitski', false);
 assert.deepEqual(sent.at(-1), { action: 'unfavoriteArtist', artist: '5765' });
 answer('refused');
 assert.match(text(), /did not accept the change.*You no longer follow Mitski in Banana/);
 assert.equal(store.follows.has('apple.artist.5765'), false);
 followOnApple('apple.artist.5765', 'Mitski', false);
 answer('removed');
 assert.match(text(), /Removed Mitski from your Apple Music favorites. You no longer follow Mitski in Banana.*Undo/);
 toastEl._undo();
 assert.equal(store.follows.has('apple.artist.5765'), true);
 assert.deepEqual(sent.at(-1), { action: 'favoriteArtist', artist: '5765' });
 // Follow and Unfollow before Apple answered: the first answer has nothing to say any more.
 setFollow('apple.artist.5765', false);
 followOnApple('apple.artist.5765', 'Mitski', false);
 const unfollow = nextId;
 toastEl.innerHTML = '';
 answer('refused', unfollow - 1);
 assert.equal(text(), '');
 answer('removed', unfollow);
 const old = toastEl._undo;
 status('signedOut');
 connectApple();
 old();
 assert.equal(store.follows.has('apple.artist.5765'), true, 'Undo still works in Banana');
 assert.equal(sent.length, 6, 'but sends nothing to the next account');
 store.follows.delete('apple.artist.5765');
 toastEl.innerHTML = '';
 for (const key of ['spotify.artist.1', 'artist-1', 'apple.artist.', 'apple.artist.../1', undefined]) assert.equal(followOnApple(key, 'Other', true), false, String(key));
 status('signedOut');
 assert.equal(followOnApple('apple.artist.5765', 'Mitski', true), false);
 assert.equal(followOnApple('apple.artist.5765', 'Mitski', false), false);
 assert.equal(text(), '', 'other artists, and Follow without a connection, stay as quiet as before');
 assert.equal(sent.length, 6);
});

const EDITABLE = () => [
 { ...card('playlist', 'm1', 'Mine', null, { ns: 'library', trackCount: 5 }), canAdd: true, canDelete: true },
 { ...card('playlist', 'n1', 'Kept', null, { ns: 'library', trackCount: 5 }), canAdd: true },
 { ...card('playlist', 'o1', 'Old', null, { ns: 'library', trackCount: 5 }), canDelete: true },
 card('playlist', 's1', 'Shared', null, { ns: 'library', trackCount: 5 })
];
const own = id => ref('playlist', id, 'library');
const dialog = () => env.el('#applePl').innerHTML;
const titles = () => AB.cols.get('libraryPlaylists').items.map(c => c.title);
function setupEdit() {
 setup();
 AB.cols.delete('libraryPlaylists');
 connectApple();
 page(lastId('libraryPlaylists'), 'libraryPlaylists', EDITABLE());
 closeNewApplePlaylist();
 env.el('#applePl').innerHTML = '';
 sent = []; toastEl.innerHTML = '';
}
// A loaded playlist page with these catalog songs, each in its own row.
function openPlaylist(id, songs, cursor = null) {
 const detail = own(id), key = 'playlistTracks:library.playlist.' + id;
 const items = songs.map((n, i) => ({ kind: 'song', key: 'w1-1-' + i, position: i, availability: 'playable', sid: apple(n), track: { identity: { catalog: String(n) }, title: 'Song ' + n, artist: 'Band', album: 'Album', durationMs: 1000 } }));
 const entry = { key, view: 'playlistTracks', detail, state: 'done', items, songs: new Set(), after: [], reqId: null, more: 'idle', follow: 0, cursor };
 AB.cols.set(key, entry);
 return entry;
}

test('what a playlist offers follows what Apple says about it, and nothing else', async () => {
 setupEdit();
 const { openApplePlaylistContextMenu } = await import('../../ui/js/appleBrowse.js');
 const offered = (id, item) => {
  menu.innerHTML = '';
  openApplePlaylistContextMenu({ kind: 'playlist', from: 'sidebar', card: item || AB.cols.get('libraryPlaylists').items.find(c => c.ref.id === id), entry: AB.cols.get('libraryPlaylists') }, { x: 1, y: 1 });
  return ['Rename', 'Delete playlist'].filter(label => menu.innerHTML.includes(label));
 };
 assert.deepEqual(offered('m1'), ['Rename', 'Delete playlist']);
 assert.deepEqual(offered('n1'), ['Rename']);
 assert.deepEqual(offered('o1'), ['Delete playlist']);
 assert.deepEqual(offered('s1'), []);
 assert.equal(openAppleRename(own('o1')), false);
 assert.equal(openAppleDelete(own('n1')), false);
 assert.equal(openAppleDelete(ref('playlist', 'm1', 'catalog')), false);
 status('signedOut');
 assert.deepEqual(applePlaylistRights(own('m1')), { edit: false, remove: false });
 assert.deepEqual(sent, []);
 const items = wire.cleanBrowseItems([{ ...card('playlist', 'a', 'A', null, { ns: 'library' }), canDelete: 'true' }, { ...card('playlist', 'b', 'B', null), canDelete: true }]);
 assert.deepEqual(items.map(i => i.canDelete), [undefined, undefined]);
});

test('a playlist is deleted only after a question that names it, and leaves the list when Apple agrees', () => {
 setupEdit();
 openAppleDelete(own('m1'));
 assert.match(dialog(), /Delete Mine\?/);
 assert.match(dialog(), /can&#39;t be undone|can't be undone/);
 assert.deepEqual(sent, [], 'not before the answer');
 closeNewApplePlaylist();
 assert.equal(confirmApplePrompt(), false, 'a cancelled question cannot be answered later');
 for (const [result, words] of [['refused', /Mine was not deleted/], ['unconfirmed', /did not confirm that Mine was deleted/], ['appleBusy', /nothing was changed/]]) {
  openAppleDelete(own('m1'));
  assert.equal(confirmApplePrompt(), true);
  answer(result);
  assert.match(text(), words);
  assert.ok(titles().includes('Mine'), result);
 }
 openAppleDelete(own('m1'));
 confirmApplePrompt();
 assert.deepEqual(sent.at(-1), { action: 'deletePlaylist', playlist: own('m1') });
 assert.ok(titles().includes('Mine'), 'not before Apple answers');
 answer('removed');
 assert.match(text(), /Deleted Mine from your Apple Music library/);
 assert.doesNotMatch(text(), /<button/);
 assert.equal(titles().includes('Mine'), false);
 assert.equal(sent.length, 4);
});

test('a rename sends a clean new name once and shows it when Apple agrees', () => {
 setupEdit();
 const name = env.el('#applePlName');
 openAppleRename(own('m1'));
 assert.match(dialog(), /value="Mine"/);
 name.value = '  ';
 assert.equal(confirmApplePrompt(), false);
 name.value = 'Mine';
 assert.equal(confirmApplePrompt(), false);
 assert.deepEqual(sent, [], 'an empty or unchanged name sends nothing');
 openAppleRename(own('m1'));
 name.value = ' Früh\u0007<b> ';
 confirmApplePrompt();
 assert.deepEqual(sent, [{ action: 'renamePlaylist', playlist: own('m1'), name: 'Früh <b>' }]);
 answer('renamed');
 assert.match(text(), /Renamed Mine to Früh &lt;b&gt; on Apple Music/);
 assert.ok(titles().includes('Früh <b>'));
 openAppleRename(own('n1'));
 name.value = 'Other';
 confirmApplePrompt();
 answer('refused');
 assert.match(text(), /still called Kept/);
 assert.ok(titles().includes('Kept'));
});

test('a question from one account cannot be answered in the next', () => {
 setupEdit();
 openAppleDelete(own('m1'));
 status('signedOut');
 status('connected');
 assert.equal(confirmApplePrompt(), false);
 assert.deepEqual(sent, []);
 assert.match(text(), /Nothing was sent/);
});

test('after a removal the list is read again when songs behind it moved up, or when more than one row left', () => {
 for (const [songs, cursor, busy, reads] of [[[9001, 9002], null, false, 0], [[9001, 9002], 'next', false, 1], [[9001, 9001, 9002], null, false, 1], [[9001, 9002], 'next', true, 1]]) {
  fakeTimers();
  try {
   setupEdit();
   const entry = openPlaylist('m1', songs, cursor);
   removeFromApplePlaylist({ entry, item: entry.items[0] });
   confirmApplePrompt();
   const before = browses().length;
   if (busy) entry.reqId = 77;
   answer('removed');
   mock.timers.tick(REREAD_MS);
   if (busy) {
    assert.equal(browses().length, before, 'another page is on its way');
    entry.reqId = null;
    mock.timers.tick(REREAD_MS);
   }
   const asked = browses().slice(before);
   assert.equal(asked.length, reads, JSON.stringify([songs, cursor, busy]));
   if (reads) assert.equal(asked[0].refresh, true);
  } finally { realTimers(); }
 }
});

test('a song leaves a playlist by its row; more than one copy, or a list not fully loaded, is asked about first', () => {
 setupEdit();
 let entry = openPlaylist('m1', [9001, 9002, 9001, 9003]);
 const remove = at => removeFromApplePlaylist({ entry, item: entry.items[at] });
 assert.equal(remove(1), true);
 assert.deepEqual(sent, [{ action: 'removeFromPlaylist', playlist: own('m1'), row: 'w1-1-1' }]);
 assert.equal(entry.items.length, 4);
 answer('removed');
 assert.match(text(), /Removed Song 9002 from Mine on Apple Music/);
 assert.deepEqual(entry.items.map(i => i.key), ['w1-1-0', 'w1-1-2', 'w1-1-3']);
 assert.equal(mine().trackCount, 4);
 remove(0);
 assert.equal(sent.length, 1);
 assert.match(dialog(), /Song 9001 is in Mine 2 times. Apple Music removes every copy/);
 confirmApplePrompt();
 answer('removed');
 assert.deepEqual(entry.items.map(i => i.key), ['w1-1-3']);
 assert.equal(mine().trackCount, 2);
 remove(0);
 answer('refused');
 assert.match(text(), /Nothing was removed/);
 assert.equal(entry.items.length, 1);
 entry = openPlaylist('m1', [9001, 9002], 'next');
 const count = sent.length;
 remove(0);
 assert.match(dialog(), /has not loaded all of Mine/);
 assert.equal(sent.length, count);
 closeNewApplePlaylist();
 entry = openPlaylist('s1', [9001]);
 assert.equal(remove(0), false, 'Apple does not say this one may be changed');
 const offered = row => songMenuItems(apple(9001), { appleRow: row }).some(i => i.id === 'appleRemove');
 assert.equal(offered({ entry, item: entry.items[0] }), false);
 entry = openPlaylist('m1', [9001]);
 assert.equal(offered({ entry, item: entry.items[0] }), true);
 assert.equal(offered({ entry: { ...entry, view: 'albumTracks' }, item: entry.items[0] }), false);
 assert.equal(offered(null), false);
 for (const id of ['m1', 's1']) AB.cols.delete('playlistTracks:library.playlist.' + id);
});

test('a new playlist asks for its name first and sends it clean', () => {
 setup();
 const name = env.el('#applePlName');
 openNewApplePlaylist([apple(9001)]);
 assert.match(env.el('#applePl').innerHTML, /New Apple Music playlist<\/h2><label/, 'the name is all it asks for');
 name.value = '   ';
 assert.equal(createApplePlaylist(), false);
 assert.deepEqual(sent, []);
 name.value = '  Früh\u0007<b> ';
 assert.equal(createApplePlaylist(), true);
 assert.deepEqual(sent, [{ action: 'newPlaylist', name: 'Früh <b>', songs: ['9001'] }]);
 answer('added');
 assert.match(text(), /Created Früh &lt;b&gt; on Apple Music with 1 song/);
 openNewApplePlaylist();
 name.value = 'Empty';
 createApplePlaylist();
 assert.deepEqual(sent.at(-1), { action: 'newPlaylist', name: 'Empty', songs: [] });
 answer('unconfirmed');
 assert.match(text(), /Look for Empty before you make it again/);
});

test('uploads, local songs and lists that are too long are never sent', () => {
 setup();
 const upload = appleTrackId({ identity: { libraryUpload: 'i.upload' }, title: 'Upload', artist: 'U', album: null, durationMs: 0 });
 const local = [...Lib.songs.values()].find(s => !s.apple && !s.sc).id;
 assert.equal(appleWritable(upload), false);
 assert.equal(appleWritable(local), false);
 assert.equal(addToApplePlaylist(mine(), [upload, local]), false);
 assert.equal(saveToAppleLibrary(Array.from({ length: WRITE_SONGS + 1 }, (_, i) => apple(30000 + i))), false);
 assert.match(text(), /up to 100/);
 assert.deepEqual(sent, []);
});

test('the song menu offers both only while Apple Music is connected and the host can do it', () => {
 setup();
 const id = apple(9001), ids = () => (songMenuItems(id).find(i => i.id === 'addTo')?.sub.items || []).map(i => i.label);
 assert.deepEqual(ids(), ['New Apple Music playlist', 'Mine', 'Apple Music library']);
 openSongContextMenu(id, { x: 1, y: 1 });
 assert.equal(openSubMenu('addTo'), true);
 assert.match(menu.innerHTML, />Mine</);
 assert.doesNotMatch(menu.innerHTML, />Shared<|>New playlist</);
 menu._onPick('apl:0');
 assert.deepEqual(sent.at(-1).songs, ['9001']);
 assert.equal(runSongPick(id, 'appleSave'), true);
 assert.deepEqual(sent.at(-1), { action: 'saveSongs', songs: ['9001'] });
 sent.length = 0;
 window.banana.appleLibraryWrite = undefined;
 assert.deepEqual(ids(), []);
 setup();
 status('signedOut');
 assert.deepEqual(ids(), []);
 assert.equal(saveToAppleLibrary([id]), false);
 assert.deepEqual(sent, []);
});

test('a mixed selection has Banana playlists for local songs and Apple Music playlists for Apple songs', async () => {
 setup();
 const selection = await import('../../ui/js/selection.js');
 const batch = await import('../../ui/js/batch.js');
 const { S } = await import('../../ui/js/state.js');
 const local = [...Lib.songs.values()].find(s => !s.apple && !s.sc).id;
 const button = { setAttribute() {}, getBoundingClientRect: () => ({ left: 0, right: 10, top: 0, bottom: 10 }), focus() {} };
 const was = S.up, before = store.playlists.length;
 const choose = up => { S.up = up.map((s, i) => ({ song: s, key: 60 + i })); selection.selectEvery(true); batch.playlistMenu(button); return menu.innerHTML; };
 try {
  let html = choose([local, apple(9001), apple(9002)]);
  assert.match(html, />Banana, 1 song</);
  assert.match(html, />Apple Music, 2 songs</);
  menu._onPick('apl:0');
  assert.deepEqual(sent.map(p => p.songs), [['9001', '9002']], 'the local song stays out');
  html = choose([local]);
  assert.doesNotMatch(html, /Apple Music/);
  assert.match(html, />New playlist</);
  html = choose([apple(9001)]);
  assert.doesNotMatch(html, />New playlist</);
  assert.match(html, />New Apple Music playlist</);
  assert.equal(store.playlists.length, before);
 } finally { selection.clearSel(); S.up = was; }
});

test('only a real yes from the host makes a card editable', () => {
 const items = wire.cleanBrowseItems([
  { ...card('playlist', 'a', 'A', null, { ns: 'library' }), canAdd: true },
  { ...card('playlist', 'b', 'B', null, { ns: 'library' }), canAdd: 'true' },
  { ...card('album', 'c', 'C', null, { ns: 'library' }), canAdd: true }
 ]);
 assert.deepEqual(items.map(i => i.canAdd), [true, undefined, undefined]);
 assert.equal(song(appleTrackId(songRow(1).track)).apple, true);
});

/* ---------- The order of a playlist ---------- */
const catalogs = entry => entry.items.map(it => Number(it.track.identity.catalog));
const move = (row, after) => ({ action: 'reorderPlaylist', playlist: own('m1'), row: 'w1-1-' + row, after: after === null ? null : 'w1-1-' + after });

test('a row goes right behind another one or to the start', () => {
 const list = ['a', 'b', 'c', 'd'].map(key => ({ key }));
 const at = (key, after) => placeRow(list, key, after).map(it => it.key).join('');
 assert.deepEqual([at('a', 'd'), at('d', null), at('a', 'b'), at('c', 'a')], ['bcda', 'dabc', 'bacd', 'acbd']);
 for (const [key, after] of [['a', null], ['b', 'a'], ['a', 'a'], ['x', 'a'], ['a', 'x']]) assert.equal(placeRow(list, key, after), list, key + after);
});

test('a moved song stands in its place at once, goes to Apple as one step, and goes back when Apple says no', () => {
 for (const [result, words, reads] of [['moved', /Saved the new order of Mine on Apple Music/, 0], ['refused', /did not accept the new order of Mine/, 0], ['cannotReorder', /can't change the order|can&#39;t change the order/, 0], ['appleBusy', /nothing was moved/, 0], ['notListed', /Mine has changed on Apple Music/, 1], ['unconfirmed', /did not confirm the new order/, 1], ['strange', /did not confirm the new order/, 1]]) {
  fakeTimers();
  try {
   setupEdit();
   const entry = openPlaylist('m1', [9001, 9002, 9003]);
   assert.equal(moveAppleRow(entry, 'w1-1-2', null), true);
   assert.deepEqual(sent, [move(2, null)]);
   assert.deepEqual(catalogs(entry), [9003, 9001, 9002]);
   const before = browses().length;
   answer(result);
   assert.match(text(), words, result);
   assert.deepEqual(catalogs(entry), result === 'moved' ? [9003, 9001, 9002] : [9001, 9002, 9003], result);
   mock.timers.tick(REREAD_MS);
   assert.equal(browses().length - before, reads, result);
   assert.equal(sent.length, 1, 'never sent again');
  } finally { realTimers(); }
 }
});

test('moves made while one is on its way wait, and several of one song become one', () => {
 setupEdit();
 const entry = openPlaylist('m1', [9001, 9002, 9003, 9004]);
 const row = { entry, item: entry.items[0] };
 for (let i = 0; i < 3; i++) assert.equal(stepAppleRow(row, 1), true);
 assert.equal(stepAppleRow(row, 1), false, 'it is the last one');
 assert.deepEqual(catalogs(entry), [9002, 9003, 9004, 9001]);
 assert.deepEqual(sent, [move(0, 1)]);
 answer('moved');
 assert.deepEqual(sent, [move(0, 1), move(0, 3)]);
 assert.doesNotMatch(text(), /Saved/, 'not before the last one');
 moveAppleRow(entry, 'w1-1-2', null);
 assert.deepEqual(catalogs(entry), [9003, 9002, 9004, 9001]);
 assert.equal(sent.length, 2);
 answer('refused');
 assert.deepEqual(catalogs(entry), [9002, 9001, 9003, 9004], 'what Apple confirmed stays');
 assert.equal(sent.length, 2, 'a waiting move is not sent on a list that went back');
 AB.cols.delete('playlistTracks:library.playlist.m1');
});

test('rows that load or leave while a move is on its way keep their places', () => {
 setupEdit();
 const entry = openPlaylist('m1', [9001, 9002, 9003]);
 moveAppleRow(entry, 'w1-1-0', 'w1-1-2');
 const later = { ...entry.items[0], key: 'w1-2-0', track: { ...entry.items[0].track, identity: { catalog: '9009' } } };
 entry.items = entry.items.filter(it => it.key !== 'w1-1-1').concat(later);
 answer('refused');
 assert.deepEqual(catalogs(entry), [9001, 9003, 9009]);
 AB.cols.delete('playlistTracks:library.playlist.m1');
});

test('only an editable playlist in Apple\'s own order can be changed', () => {
 setupEdit();
 const { items } = openPlaylist('m1', [9001, 9002]), entry = AB.cols.get('playlistTracks:library.playlist.m1');
 const steps = item => appleSteps({ entry, item });
 assert.ok(!songMenuItems(apple(9001), { appleRow: { entry, item: items[0] } }).some(i => /^Move/.test(i.label)), 'dragging and Alt with the arrow keys move a song, not its menu');
 assert.equal(appleReorderable(entry), true);
 assert.equal(appleOrderBlock(entry), '', 'nothing to say while songs can be moved');
 assert.deepEqual([steps(items[0]), steps(items[1])], [{ up: false, down: true }, { up: true, down: false }]);
 store.listSort[entry.key] = { key: 'title', dir: 'asc' };
 assert.equal(appleReorderable(entry), false);
 assert.equal(appleOrderBlock(entry), 'Choose Original order to move songs.');
 assert.deepEqual(steps(items[0]), { up: false, down: false });
 setListQuery(entry.key, 'a');
 assert.equal(appleOrderBlock(entry), 'Choose Original order and clear the filter to move songs.');
 delete store.listSort[entry.key];
 assert.equal(appleOrderBlock(entry), 'Clear the filter to move songs.');
 clearAllListQueries();
 mine().trackCount = ORDER_MAX + 1;
 assert.equal(moveAppleRow(entry, 'w1-1-0', 'w1-1-1'), false);
 assert.match(appleOrderBlock(entry), /more than 500 songs/);
 mine().trackCount = 2;
 const shared = openPlaylist('s1', [9001, 9002]);
 assert.deepEqual([appleReorderable(shared), appleOrderBlock(shared)], [false, '']);
 assert.deepEqual(appleSteps({ entry: { ...entry, view: 'albumTracks' }, item: items[0] }), { up: false, down: false });
 status('signedOut');
 assert.equal(moveAppleRow(entry, 'w1-1-0', 'w1-1-1'), false);
 assert.deepEqual(sent, []);
 for (const id of ['m1', 's1']) AB.cols.delete('playlistTracks:library.playlist.' + id);
});

test('a drop names the row and the one before it, also for a song that is there twice', () => {
 setupEdit();
 const entry = openPlaylist('m1', [9001, 9002, 9001]);
 const [a, b, c] = entry.items.map(item => reg({ item, entry }));
 assert.equal(dropAppleRow([a, c, b], { from: 2, to: 1, id: c }), true);
 assert.deepEqual(sent, [move(2, 0)]);
 assert.deepEqual(entry.items.map(i => i.key), ['w1-1-0', 'w1-1-2', 'w1-1-1']);
 answer('moved');
 assert.equal(dropAppleRow(['gone', c], { from: 1, to: 1, id: c }), false, 'the page was drawn again meanwhile');
 assert.equal(dropAppleRow([a, c, b], { from: 1, to: 1, id: c }), false, 'nothing moved');
 assert.equal(sent.length, 1);
 AB.cols.delete('playlistTracks:library.playlist.m1');
});

test('a drag in a long Apple playlist moves a specific occurrence past a row outside the window', async () => {
 const { appleTableHtml } = await import('../../ui/js/views/appleBrowse.js');
 const { longPart } = await import('../../ui/js/reorder.js');
 const { keepLists } = await import('../../ui/js/logic/rowWindow.js');
 setupEdit();
 const entry = openPlaylist('m1', Array.from({ length: 75 }, (_, i) => 9001 + i % 4));
 try {
  const html = appleTableHtml(entry, 'Mine', 'Songs');
  assert.match(html, /data-i="2" aria-keyshortcuts="Alt\+ArrowUp Alt\+ArrowDown"/);
  assert.doesNotMatch(html, /data-i="70"/);
  const table = { dataset: { long: 'apple:' + entry.key } };
  const { ids } = longPart({ closest: () => table });
  const [id] = ids.splice(2, 1);
  ids.splice(70, 0, id);
  assert.equal(dropAppleRow(ids, { from: 2, to: 70, id }), true);
  assert.deepEqual(sent, [move(2, 70)]);
  assert.equal(entry.items[70].key, 'w1-1-2');
  answer('moved');
 } finally { keepLists([]); AB.cols.delete(entry.key); }
});

test('an Apple playlist has a cover in the list, and a check once its songs were read and hold them all', () => {
 setup();
 AB.cols.delete('playlistTracks:library.playlist.m1');
 const have = apple(9001), other = apple(9002), holds = ids => applePlaylistItems().holds('apl:0', ids);
 assert.match(applePlaylistItems().items[1].icon, /^<span class="art /);
 assert.equal(holds([have]), false, 'Banana has not read the playlist');
 openPlaylist('m1', [9001]);
 assert.equal(holds([have]), true);
 assert.equal(holds([other]), false);
 assert.equal(holds([have, other]), false);
 assert.equal(applePlaylistItems().holds('aplNew', [have]), false);
 openSongContextMenu(have, { x: 1, y: 1 });
 openSubMenu('addTo');
 assert.match(menu.innerHTML, />Mine<\/span><span class="sr">, already added<\/span>/);
 AB.cols.delete('playlistTracks:library.playlist.m1');
});
