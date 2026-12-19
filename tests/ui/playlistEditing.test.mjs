// Local playlist editing: remove, move, duplicate, description, custom cover, folders, read-only provider playlists,
// Escape rename cancel and keyboard reorder.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { installEnv } from './env.mjs';

const env = installEnv();
globalThis.innerWidth = 1366; globalThis.innerHeight = 900;
const { Lib, store, loadLibrary, save, flushSave, KEY } = await import('../../ui/js/state.js');
const router = await import('../../ui/js/router.js');
const { setRoute } = router;
const currentRoute = () => router.route;
const { renderView } = await import('../../ui/js/views/index.js');
const { renderPlaylists, PLS } = await import('../../ui/js/views/sidebar.js');
const { viewPlaylist } = await import('../../ui/js/views/playlist.js');
const { songMenuItems, runSongPick } = await import('../../ui/js/actions.js');
const { localPlaylistMenuItems, runLocalPlaylistPick } = await import('../../ui/js/rowMenus.js');
const editor = await import('../../ui/js/playlistEditing.js');
const reorder = await import('../../ui/js/reorder.js');
const logic = await import('../../ui/js/logic/playlistEditing.js');
const { clearAllListQueries, setListQuery } = await import('../../ui/js/logic/listTools.js');
const { DEMO } = await import('../../ui/js/demo.js');

// The page wiring in main.js: capture its document listeners once, like rowActions.test.mjs.
const handlers = new Map();
const realAdd = document.addEventListener, realQuery = document.querySelector;
document.addEventListener = (type, fn) => { if (!handlers.has(type)) handlers.set(type, []); handlers.get(type).push(fn); };
document.querySelector = selector => selector === '.side' ? null : realQuery(selector);
const savedGlobals = { ResizeObserver: globalThis.ResizeObserver, addEventListener: globalThis.addEventListener, setInterval: globalThis.setInterval, setTimeout: globalThis.setTimeout };
Object.assign(globalThis, { ResizeObserver: class { observe() {} }, addEventListener() {}, setInterval() {}, setTimeout() {} });
try { await import('../../ui/js/main.js'); }
finally { document.addEventListener = realAdd; document.querySelector = realQuery; Object.assign(globalThis, savedGlobals); }
const fire = (type, ev) => {
 let prevented = false;
 const e = { preventDefault() { prevented = true; }, shiftKey: false, altKey: false, ctrlKey: false, metaKey: false, isTrusted: true, ...ev };
 for (const fn of handlers.get(type) || []) fn(e);
 return { prevented, e };
};

const PID = 'local.pl.road-trip';
const localPlaylist = () => ({ id: PID, title: 'Road trip', source: 'banana', cover: ['orb', '#112233', '#445566', '#778899', '#99aabb'], songIds: ['c001', 'c002', 'c003'] });
const reset = (overrides = {}) => {
 store.playlists = [{ ...localPlaylist(), ...overrides }];
 store.plFolders = [];
 store.plPlayed = {};
 store.plOrder = [];
 store.plSort = 'custom';
 store.listSort = {};
 clearAllListQueries();
 PLS.open = false; PLS.filter = '';
 document.activeElement = null;
 loadLibrary(DEMO);
 setRoute({ name: 'playlist', id: PID });
 env.el('#menu').hidden = true;
 env.el('#settings').open = false;
 env.el('#keep').open = false;
 env.el('#plEdit').open = false;
 env.el('#toast').hidden = true;
 renderView({ keepFocus: true });
};
const html = () => env.el('#view').innerHTML;
const rowIds = source => [...String(source).matchAll(/<tr tabindex="[^"]*" data-song="([^"]+)"/g)].map(m => m[1]);
const stored = () => JSON.parse(localStorage.getItem(KEY) || 'null');
const flush = () => { save(); flushSave(); return stored(); };

test('pure playlist editing helpers clean, duplicate, move and remove safely', () => {
 assert.equal(logic.cleanPlaylistTitle('  A   long\ntitle  '), 'A long title');
 assert.equal(logic.cleanPlaylistDescription('  one\r\ntwo\rthree  '), 'one\ntwo\nthree');
 assert.equal(logic.cleanPlaylistDescription('x'.repeat(500)).length, logic.PLAYLIST_DESC_MAX);
 assert.equal(logic.colorToHex('hsl(0,100%,50%)'), '#ff0000');
 assert.equal(logic.colorToHex('bad', '#123456'), '#123456');
 const cover = logic.cleanPlaylistCover(['arch', '#AABBCC', 'bad', '#000000', '#FFFFFF'], ['orb', '#111111', '#222222', '#333333']);
 assert.deepEqual(cover, ['arch', '#aabbcc', '#222222', '#000000', '#ffffff']);
 assert.deepEqual(logic.coverColorsForEditor(cover), { kind: 'arch', colors: ['#aabbcc', '#222222', '#000000', '#ffffff'] });
 assert.deepEqual(logic.duplicatePlaylistTitle('Road trip', ['Road trip', 'Road trip copy']), 'Road trip copy 2');
 assert.equal(logic.uniquePlaylistId(new Set(['local.pl.m']), 'local.pl.', 1000), 'local.pl.rs');
 assert.equal(logic.uniquePlaylistId(new Set(['local.pl.rs']), 'local.pl.', 1000), 'local.pl.rs-2');
 const source = { ...localPlaylist(), description: 'drive', folderId: 'folder.x', mine: true, local: true };
 const copy = logic.duplicatePlaylistRecord(source, ['Road trip'], ['local.pl.road-trip'], 1000);
 assert.notEqual(copy.id, source.id);
 assert.equal(copy.title, 'Road trip copy');
 assert.deepEqual(copy.songIds, source.songIds);
 assert.notEqual(copy.songIds, source.songIds);
 assert.notEqual(copy.cover, source.cover);
 assert.equal(copy.description, 'drive');
 assert.equal(copy.folderId, 'folder.x');
 assert.equal('mine' in copy || 'local' in copy, false);
 const cleaned = logic.cleanPlaylistFolders([{ id: 'folder.a', title: '  Drives  ', collapsed: true }, { id: 'folder.a', title: 'Dup' }, { id: '__proto__', title: 'Bad' }, { id: 'folder.b', title: '' }, { id: 'folder.c', title: 'Late' }]);
 assert.deepEqual(cleaned, [{ id: 'folder.a', title: 'Drives', collapsed: true }, { id: 'folder.c', title: 'Late', collapsed: false }]);
 assert.equal(logic.uniqueFolderId([{ id: 'folder.rs' }], 1000), 'folder.rs-2');
 assert.deepEqual(logic.removePlaylistSongAt(['a', 'b', 'c'], 1), ['a', 'c']);
 assert.equal(logic.removePlaylistSongAt(['a'], 5), null);
 assert.deepEqual(logic.insertPlaylistSongAt(['a', 'c'], 1, 'b'), ['a', 'b', 'c']);
 assert.deepEqual(logic.insertPlaylistSongAt(['a', 'c'], 99, 'z'), ['a', 'c', 'z']);
 assert.deepEqual(logic.movePlaylistSong(['a', 'b', 'c'], 0, 2), ['b', 'c', 'a']);
 assert.equal(logic.movePlaylistSong(['a', 'b'], 0, 5), null);
 assert.equal(logic.movePlaylistSong(['a', 'b'], 0, 0), null);
});

test('local playlist pages show edit controls, description, folder chip, remove buttons and hints', () => {
 reset({ description: 'Late night drive', folderId: 'folder.drives' });
 store.plFolders = [{ id: 'folder.drives', title: 'Drives', collapsed: false }];
 renderView({ keepFocus: true });
 let page = html();
 assert.match(page, /<p class="pldesc">Late night drive<\/p>/);
 assert.match(page, /<span class="chip plfolderchip"><svg[^>]*aria-hidden="true">[^]*?<\/svg>Drives<\/span>/);
 assert.match(page, /<button class="roundbtn" data-act="plEditOpen" data-id="local\.pl\.road-trip" aria-label="Edit details for Road trip" title="Edit details">/);
 assert.match(page, /data-act="more" data-kind="playlist" data-id="local\.pl\.road-trip"/);
 assert.match(page, /class="plnote plhint">Drag a song, or press Alt\+Arrow Up or Down, to move it\. Right-click a song to move or remove it\.<\/p>/);
 assert.deepEqual(rowIds(page), ['c001', 'c002', 'c003']);
 const removeButtons = [...page.matchAll(/<button class="rowremove"[^>]*data-act="removeFromPlaylist"[^>]*>/g)].map(m => m[0]);
 assert.equal(removeButtons.length, 3);
 assert.match(removeButtons[0], /data-id="c001" data-playlist="local\.pl\.road-trip" data-index="0" aria-label="Remove Low Tide from Road trip"/);
 assert.match(page, /<tr tabindex="0" data-song="c001" data-i="0" data-playlist-index="0" aria-keyshortcuts="Alt\+ArrowUp Alt\+ArrowDown">/);
 assert.match(page, /<td class="lk"><div class="rowacts"><button class="heart /);
 // Provider and imported playlists stay read-only: no edit controls, remove buttons or folder chip.
 loadLibrary({ ...DEMO, playlists: [{ id: 'pl.readonly', title: 'Read only mix', cover: ['orb', '#111111', '#222222', '#333333'], songIds: ['c001', 'c002'] }] });
 store.playlists = [];
 store.plFolders = [];
 loadLibrary({ ...DEMO, playlists: [{ id: 'pl.readonly', title: 'Read only mix', cover: ['orb', '#111111', '#222222', '#333333'], songIds: ['c001', 'c002'] }] });
 const readOnly = viewPlaylist('pl.readonly');
 assert.doesNotMatch(readOnly, /plEditOpen|removeFromPlaylist|plhint|contenteditable|rowremove/);
 assert.doesNotMatch(readOnly, /data-keyshortcuts|aria-keyshortcuts/);
});

test('removing a track updates playlist, view, sidebar count and toast undo restores the same place', () => {
 reset();
 assert.equal(editor.removePlaylistTrack(PID, 1, 'c002').ok, true);
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c003']);
 assert.deepEqual(Lib.playlists.get(PID).songIds, ['c001', 'c003']);
 assert.deepEqual(rowIds(html()), ['c001', 'c003']);
 assert.match(html(), /<span class="chip">2 songs<\/span>/);
 assert.match(env.el('#toast').innerHTML, /<span>Removed Blue Hour from Road trip<\/span><button data-act="toastUndo">Undo<\/button>/);
 assert.match(env.el('#announce').textContent, /Removed Blue Hour from Road trip/);
 // Undo through the toast callback puts the song back at index 1.
 const undo = env.el('#toast')._undo;
 assert.equal(typeof undo, 'function');
 undo();
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002', 'c003']);
 assert.deepEqual(rowIds(html()), ['c001', 'c002', 'c003']);
 // Missing song or playlist is a quiet no-op.
 assert.equal(editor.removePlaylistTrack(PID, 99, 'c001').ok, false);
 assert.equal(editor.removePlaylistTrack('local.pl.missing', 0, 'c001').ok, false);
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002', 'c003']);
});

test('keyboard and menu moves reorder tracks, keep focus context and ignore invalid edges', () => {
 reset();
 assert.equal(editor.movePlaylistTrack(PID, 0, 2).ok, true);
 assert.deepEqual(store.playlists[0].songIds, ['c002', 'c003', 'c001']);
 assert.deepEqual(rowIds(html()), ['c002', 'c003', 'c001']);
 assert.match(env.el('#announce').textContent, /Low Tide moved to position 3 of 3/);
 assert.equal(editor.movePlaylistTrack(PID, 0, 0).ok, false);
 assert.equal(editor.movePlaylistTrack(PID, 2, 9).ok, false);
 assert.deepEqual(store.playlists[0].songIds, ['c002', 'c003', 'c001']);

 // Context menu on a local playlist track offers move and remove; edges omit dead move actions.
 let labels = songMenuItems('c003', { playlistEdit: { id: PID, title: 'Road trip', index: 1, count: 3 } }).filter(x => x !== '-' && !x.heading).map(x => x.label);
 assert.ok(labels.includes('Move up') && labels.includes('Move down'));
 assert.ok(labels.includes('Remove from Road trip'));
 labels = songMenuItems('c002', { playlistEdit: { id: PID, title: 'Road trip', index: 0, count: 3 } }).filter(x => x !== '-' && !x.heading).map(x => x.label);
 assert.equal(labels.includes('Move up'), false, 'first row has no Move up');
 assert.equal(labels.includes('Move down'), true);
 labels = songMenuItems('c001', { playlistEdit: { id: PID, title: 'Road trip', index: 2, count: 3 } }).filter(x => x !== '-' && !x.heading).map(x => x.label);
 assert.equal(labels.includes('Move down'), false, 'last row has no Move down');
 assert.equal(labels.includes('Move up'), true);
 assert.equal(runSongPick('c003', 'plmoveup', { playlistEdit: { id: PID, title: 'Road trip', index: 1, count: 3 } }), true);
 assert.deepEqual(store.playlists[0].songIds, ['c003', 'c002', 'c001']);
 assert.equal(runSongPick('c003', 'plmovedown', { playlistEdit: { id: PID, title: 'Road trip', index: 0, count: 3 } }), true);
 assert.deepEqual(store.playlists[0].songIds, ['c002', 'c003', 'c001']);
 assert.equal(runSongPick('c003', 'plremove', { playlistEdit: { id: PID, title: 'Road trip', index: 1, count: 3 } }), true);
 assert.deepEqual(store.playlists[0].songIds, ['c002', 'c001']);
 // Alt+Arrow on a focused row goes through the main keydown wiring.
 reset();
 const row = { matches: sel => sel === '.tt tbody tr', dataset: { i: '0', song: 'c001' }, closest: () => null };
 let res = fire('keydown', { target: row, key: 'ArrowDown', altKey: true });
 assert.equal(res.prevented, true);
 assert.deepEqual(store.playlists[0].songIds, ['c002', 'c001', 'c003']);
 // Alt+ArrowUp at the first row is valid only from index 1; index 0 no-ops.
 const edge = { matches: sel => sel === '.tt tbody tr', dataset: { i: '0', song: 'c002' }, closest: () => null };
 fire('keydown', { target: edge, key: 'ArrowUp', altKey: true });
 assert.deepEqual(store.playlists[0].songIds, ['c002', 'c001', 'c003']);
});

test('sorted and filtered local playlist rows map remove and reorder slots back to the stored track', () => {
 reset();
 store.listSort = {['playlist:' + PID]: {key: 'title', dir: 'asc'}};
 renderView({keepFocus: true});
 let page = html();
 assert.deepEqual(rowIds(page), ['c002', 'c003', 'c001'], 'the visible rows are title-sorted');
 let rowsHtml = [...page.matchAll(/<tr[^>]*data-song="(c\d+)"[^>]*>/g)].map(m => m[0]);
 assert.match(rowsHtml[0], /data-song="c002" data-i="0" data-playlist-index="1"/);
 assert.match(rowsHtml[1], /data-song="c003" data-i="1" data-playlist-index="2"/);
 assert.match(rowsHtml[2], /data-song="c001" data-i="2" data-playlist-index="0"/);
 assert.match(page, /data-act="removeFromPlaylist" data-id="c002" data-playlist="local\.pl\.road-trip" data-index="1"/, 'Remove targets c002 in the stored order, not visible row 0');
 assert.match(page, /<p class="plnote plhint">Choose Original order to reorder\.<\/p>/, 'a sorted table asks for Original order before reordering');
 assert.doesNotMatch(page, /aria-keyshortcuts="Alt\+ArrowUp Alt\+ArrowDown"/, 'Alt+Arrow is not advertised while the table is sorted');
 // Reordering is refused while a sort is active, so a row can never snap back after claiming it moved.
 assert.equal(editor.movePlaylistTrack(PID, 0, 1).ok, false);
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002', 'c003']);
 const sortedMenu = songMenuItems('c003', { playlistEdit: { id: PID, title: 'Road trip', index: 1, count: 3, canReorder: false } }).filter(x => x !== '-' && !x.heading).map(x => x.label);
 assert.equal(sortedMenu.includes('Move up'), false, 'sorted menu hides Move up');
 assert.equal(sortedMenu.includes('Move down'), false, 'sorted menu hides Move down');
 assert.ok(sortedMenu.includes('Remove from Road trip'), 'Remove stays available while sorted');
 assert.equal(runSongPick('c003', 'plmoveup', { playlistEdit: { id: PID, title: 'Road trip', index: 1, count: 3, canReorder: false } }), false);
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002', 'c003']);
 reorder.dropTrack({ children: ['c002', 'c003', 'c001'].map((song, i) => ({ dataset: { song, i: String(i), playlistIndex: String([1, 2, 0][i]) } })) }, { from: 0, to: 2, id: '0' });
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002', 'c003'], 'sorting disables drag reorder');
 const sortedRow = { matches: sel => sel === '.tt tbody tr', dataset: { i: '0', song: 'c002', playlistIndex: '1' }, closest: () => null };
 fire('keydown', { target: sortedRow, key: 'ArrowDown', altKey: true });
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002', 'c003'], 'sorting disables the Alt+Arrow fallback too');
 // Removing with that mapped slot removes Blue Hour (c002), not the first stored track.
 assert.equal(editor.removePlaylistTrack(PID, 1, 'c002').ok, true);
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c003']);
 env.el('#toast')._undo();
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002', 'c003']);

 // A filtered table keeps the original slot for the remaining row and only removes that matched track.
 setListQuery('playlist:' + PID, 'harbor');
 renderView({keepFocus: true});
 page = html();
 assert.deepEqual(rowIds(page), ['c003']);
 assert.match(page, /data-song="c003" data-i="0" data-playlist-index="2"/);
 assert.match(page, /data-act="removeFromPlaylist" data-id="c003" data-playlist="local\.pl\.road-trip" data-index="2"/);
 assert.equal(editor.removePlaylistTrack(PID, 2, 'c003').ok, true);
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002']);
 env.el('#toast')._undo();
 assert.deepEqual(store.playlists[0].songIds, ['c001', 'c002', 'c003']);
 reset();
});

test('duplicating a local playlist copies tracks, description, cover and folder with a unique title and id', () => {
 reset({ description: 'Night drive', folderId: 'folder.drives' });
 store.plFolders = [{ id: 'folder.drives', title: 'Drives', collapsed: false }];
 loadLibrary(DEMO);
 const original = store.playlists[0];
 const copy = editor.duplicatePlaylist(PID);
 assert.ok(copy && copy.id !== PID);
 assert.equal(copy.title, 'Road trip copy');
 assert.deepEqual(copy.songIds, original.songIds);
 assert.notEqual(copy.songIds, original.songIds);
 assert.deepEqual(copy.cover, original.cover);
 assert.notEqual(copy.cover, original.cover);
 assert.equal(copy.description, 'Night drive');
 assert.equal(copy.folderId, 'folder.drives');
 assert.equal(store.playlists.length, 2);
 assert.ok(Lib.playlists.has(copy.id));
 assert.deepEqual(currentRoute(), { name: 'playlist', id: copy.id });
 copy.songIds.push('c004');
 assert.deepEqual(original.songIds, ['c001', 'c002', 'c003'], 'the copy is independent of the original');
 const second = editor.duplicatePlaylist(PID);
 assert.equal(second.title, 'Road trip copy 2');
 const third = editor.duplicatePlaylist(PID);
 assert.equal(third.title, 'Road trip copy 3');
 assert.equal(editor.duplicatePlaylist('apple:catalog:playlist:missing'), null, 'remote playlists are read-only');
 assert.ok(localPlaylistMenuItems(PID).some(i => i && i.id === 'duplicate') && localPlaylistMenuItems(PID).some(i => i && i.id === 'edit'));
 assert.equal(runLocalPlaylistPick(PID, 'duplicate'), true);
 assert.equal(env.el('#toast').innerHTML.includes('Duplicated Road trip'), true);
 // Deleting a local playlist still works through the controller and its toast undo restores it.
 const beforeDelete = store.playlists.length;
 assert.equal(editor.deletePlaylistRecord(second.id).id, second.id);
 assert.equal(store.playlists.length, beforeDelete - 1);
 assert.equal(Lib.playlists.has(second.id), false);
 env.el('#toast')._undo();
 assert.equal(store.playlists.length, beforeDelete);
 assert.ok(Lib.playlists.has(second.id));
});

test('description, custom cover and folders can be edited through the dialog and saved', () => {
 reset();
 assert.equal(editor.openPlaylistEditor(PID), true);
 assert.equal(env.el('#plEdit').open, true);
 let dialog = env.el('#plEdit').innerHTML;
 assert.match(dialog, /<h2 id="plEditTitle">Edit playlist<\/h2>/);
 assert.match(dialog, /id="plEditDesc"[^>]*maxlength="400"/);
 assert.match(dialog, /data-act="plCoverKind" data-kind="arch"/);
 assert.match(dialog, /data-act="plCoverKind" data-kind="sunset"/);
 assert.match(dialog, /id="plEditCoverKind" value="orb"/);
 assert.match(dialog, /data-act="plCoverAuto">Auto from title<\/button>/);
 assert.match(dialog, /data-act="plEditSave">Save<\/button><button type="button" class="btn ghost" data-act="plEditCancel">Cancel<\/button>/);
 // Selecting a cover style updates the hidden value; Auto from title writes hex colours.
 assert.equal(editor.selectPlaylistCoverKind('bands'), true);
 assert.equal(env.el('#plEditCoverKind').value, 'bands');
 assert.equal(editor.selectPlaylistCoverKind('nope'), false);
 assert.equal(editor.autoPlaylistCoverInEditor(), true);
 assert.match(env.el('#plEditCoverKind').value, /^[a-z]+$/);
 for (let i = 1; i <= 4; i++) assert.match(env.el('#plEditC' + i).value, /^#[0-9a-f]{6}$/);
 // Fill the dialog controls the way a person would and save: description, custom cover and a new folder.
 env.el('#plEditDesc').value = '  New notes\nsecond line  ';
 env.el('#plEditCoverKind').value = 'arch';
 env.el('#plEditC1').value = '#112233'; env.el('#plEditC2').value = '#445566'; env.el('#plEditC3').value = '#778899'; env.el('#plEditC4').value = '#aabbcc';
 env.el('#plEditFolder').value = '';
 env.el('#plEditNewFolder').value = 'Night listens';
 assert.equal(editor.savePlaylistEditor(), true);
 assert.equal(env.el('#plEdit').open, false);
 let p = store.playlists[0];
 assert.equal(p.description, 'New notes\nsecond line');
 assert.deepEqual(p.cover, ['arch', '#112233', '#445566', '#778899', '#aabbcc']);
 assert.equal(store.plFolders.length, 1);
 assert.equal(store.plFolders[0].title, 'Night listens');
 const folderId = store.plFolders[0].id;
 assert.equal(p.folderId, folderId);
 let page = html();
 assert.match(page, /<p class="pldesc">New notes\nsecond line<\/p>/);
 assert.match(page, /<span class="chip plfolderchip">[^]*?Night listens<\/span>/);
 // Saved state carries the description, palette and folder.
 const raw = flush();
 assert.equal(raw.playlists[0].description, 'New notes\nsecond line');
 assert.deepEqual(raw.playlists[0].cover, ['arch', '#112233', '#445566', '#778899', '#aabbcc']);
 assert.deepEqual(raw.plFolders, store.plFolders);
 // Move to an existing folder and clear the description.
 store.playlists[0].folderId = '';
 store.plFolders.push({ id: 'folder.keep', title: 'Keep', collapsed: false });
 editor.openPlaylistEditor(PID);
 env.el('#plEditDesc').value = '';
 env.el('#plEditCoverKind').value = 'orb';
 for (let i = 1; i <= 4; i++) env.el('#plEditC' + i).value = '#101010';
 env.el('#plEditFolder').value = 'folder.keep';
 env.el('#plEditNewFolder').value = '';
 assert.equal(editor.savePlaylistEditor(), true);
 p = store.playlists[0];
 assert.equal('description' in p, false);
 assert.equal(p.folderId, 'folder.keep');
 assert.equal(store.plFolders.some(f => f.id === folderId), false, 'an emptied folder is pruned after moving the playlist out');
 assert.equal(store.plFolders.some(f => f.id === 'folder.keep'), true);
 assert.doesNotMatch(html(), /class="pldesc"/);
 // Hostile description text is escaped in the page and dialog, never inserted as markup.
 editor.setPlaylistDetails(PID, { description: '"><img src=x onerror=alert(1)>' });
 assert.doesNotMatch(html(), /<img src=x/);
 assert.match(html(), /&quot;&gt;&lt;img src=x onerror=alert\(1\)&gt;/);
 // Non-local / Apple catalog playlists cannot be changed by the local editor.
 assert.equal(editor.setPlaylistDetails('apple:catalog:playlist:missing', { description: 'x' }), null);
 assert.equal(editor.duplicatePlaylist('apple:catalog:playlist:missing'), null);
 assert.equal(editor.removePlaylistTrack('apple:catalog:playlist:missing', 0, 'c001').ok, false);
});

test('saving only description or folder keeps the stored cover and art intact', () => {
 reset({ cover: ['orb', 'hsl(0,100%,50%)', '#445566', '#778899', '#99aabb'], art: 'art-key' });
 assert.equal(editor.openPlaylistEditor(PID), true);
 // The env stubs do not parse the dialog HTML, so mirror the values the browser would populate from the stored cover.
 editor.selectPlaylistCoverKind('orb');
 env.el('#plEditC1').value = '#ff0000'; env.el('#plEditC2').value = '#445566'; env.el('#plEditC3').value = '#778899'; env.el('#plEditC4').value = '#99aabb';
 env.el('#plEditDesc').value = 'Only the description changed';
 env.el('#plEditFolder').value = '';
 env.el('#plEditNewFolder').value = '';
 assert.equal(editor.savePlaylistEditor(), true);
 assert.equal(store.playlists[0].description, 'Only the description changed');
 assert.deepEqual(store.playlists[0].cover, ['orb', 'hsl(0,100%,50%)', '#445566', '#778899', '#99aabb'], 'an untouched cover keeps its stored colours');
 assert.equal(store.playlists[0].art, 'art-key', 'an untouched cover keeps its art');
 // A real colour change still normalizes the cover and clears the old art.
 editor.openPlaylistEditor(PID);
 editor.selectPlaylistCoverKind('orb');
 env.el('#plEditC1').value = '#112233'; env.el('#plEditC2').value = '#ff0000'; env.el('#plEditC3').value = '#778899'; env.el('#plEditC4').value = '#99aabb';
 env.el('#plEditDesc').value = 'Only the description changed';
 env.el('#plEditFolder').value = '';
 env.el('#plEditNewFolder').value = '';
 assert.equal(editor.savePlaylistEditor(), true);
 assert.deepEqual(store.playlists[0].cover, ['orb', '#112233', '#ff0000', '#778899', '#99aabb']);
 assert.equal('art' in store.playlists[0], false);
});

test('undoing playlist delete restores the folder pruned with it', () => {
 reset({ folderId: 'folder.only' });
 store.plFolders = [{ id: 'folder.only', title: 'Only', collapsed: false }];
 loadLibrary(DEMO);
 const gone = editor.deletePlaylistRecord(PID);
 assert.equal(gone.id, PID);
 assert.equal(store.playlists.length, 0);
 assert.deepEqual(store.plFolders, [], 'deleting the only playlist prunes its now-empty folder');
 env.el('#toast')._undo();
 assert.equal(store.playlists.length, 1);
 assert.equal(store.playlists[0].folderId, 'folder.only');
 assert.deepEqual(store.plFolders, [{ id: 'folder.only', title: 'Only', collapsed: false }], 'Undo restores the folder as well as the playlist');
 assert.ok(Lib.playlists.get(PID));
});

test('folders render as collapsible sidebar groups and collapse hides their playlists without losing them', () => {
 reset({ folderId: 'folder.drives' });
 store.plFolders = [{ id: 'folder.drives', title: 'Drives', collapsed: false }];
 loadLibrary(DEMO);
 renderPlaylists();
 let side = env.el('#pllist').innerHTML;
 assert.match(side, /data-act="plToggleFolder" data-folder-id="folder\.drives"[^>]*aria-expanded="true"[^>]*aria-controls="plfolder-folder\.drives"/);
 assert.match(side, /<span class="plgroup-name">Drives<\/span><span class="plgroup-count">1<\/span>/);
 const folderBlock = /<section class="plgroup plfolder" aria-label="Drives"[^]*?<\/section>/.exec(side);
 assert.ok(folderBlock && folderBlock[0].includes('data-id="' + PID + '"'), 'the local playlist row sits inside its folder');
 assert.match(folderBlock[0], /aria-roledescription="playlist, draggable"/);
 assert.equal(editor.togglePlaylistFolder('folder.drives'), true);
 assert.equal(store.plFolders[0].collapsed, true);
 side = env.el('#pllist').innerHTML;
 assert.match(side, /data-act="plToggleFolder" data-folder-id="folder\.drives"[^>]*aria-expanded="false"/);
 assert.doesNotMatch(side, /aria-controls="plfolder-folder\.drives"/);
 assert.equal(side.includes('data-id="' + PID + '"'), false, 'a collapsed folder hides its rows');
 assert.equal(editor.togglePlaylistFolder('folder.drives'), true);
 assert.match(env.el('#pllist').innerHTML, /data-id="local\.pl\.road-trip"/);
 // Searching shows the flat matching row again, even while its folder is collapsed.
 editor.togglePlaylistFolder('folder.drives');
 PLS.open = true; PLS.filter = 'road';
 renderPlaylists();
 side = env.el('#pllist').innerHTML;
 assert.match(side, /data-id="local\.pl\.road-trip"/);
 assert.match(side, /<mark>Road<\/mark>/);
 PLS.open = false; PLS.filter = '';
 store.plFolders[0].collapsed = false;
 // Folders can be created and assigned from the editor and an emptied folder disappears.
 const p = store.playlists[0];
 editor.setPlaylistDetails(PID, { folderId: '', newFolder: 'Weekend' });
 assert.equal(store.plFolders.length, 1);
 assert.equal(store.plFolders[0].title, 'Weekend');
 assert.equal(store.playlists[0].folderId, store.plFolders[0].id);
 renderPlaylists();
 assert.match(env.el('#pllist').innerHTML, /<span class="plgroup-name">Weekend<\/span>/);
 editor.setPlaylistDetails(PID, { folderId: '', newFolder: '' });
 assert.deepEqual(store.plFolders, []);
 assert.equal('folderId' in store.playlists[0], false);
});

test('Escape cancels inline playlist rename and restores the old title without saving', () => {
 reset();
 const titleEl = { id: 'plTitle', dataset: { id: PID }, textContent: 'Road trip', blur() { this.blurred = true; } };
 fire('focusin', { target: titleEl });
 titleEl.textContent = 'Edited title that should not save';
 const key = fire('keydown', { target: titleEl, key: 'Escape' });
 assert.equal(key.prevented, true);
 assert.equal(titleEl.blurred, true);
 assert.equal(titleEl.textContent, 'Road trip', 'Escape restores the old title in the field');
 fire('focusout', { target: { ...titleEl, textContent: 'Edited title that should not save' } });
 assert.equal(store.playlists[0].title, 'Road trip', 'focusout after Escape does not save the edited text');
 assert.equal(Lib.playlists.get(PID).title, 'Road trip');
 // A normal commit still saves and redraws the sidebar.
 const titleEl2 = { id: 'plTitle', dataset: { id: PID }, textContent: 'Road trip', blur() { this.blurred = true; } };
 fire('focusin', { target: titleEl2 });
 titleEl2.textContent = 'Open road';
 const enter = fire('keydown', { target: titleEl2, key: 'Enter' });
 assert.equal(enter.prevented, true);
 fire('focusout', { target: titleEl2 });
 assert.equal(store.playlists[0].title, 'Open road');
 assert.equal(Lib.playlists.get(PID).title, 'Open road');
});

test('playlist editing styles and dialog markup keep the existing UI system', () => {
 const css = readFileSync(new URL('../../ui/styles/components.css', import.meta.url), 'utf8');
 const settings = readFileSync(new URL('../../ui/styles/settings.css', import.meta.url), 'utf8');
 const index = readFileSync(new URL('../../ui/index.html', import.meta.url), 'utf8');
 assert.match(css, /\.pldesc\{[^}]*white-space:pre-line/);
 assert.match(css, /\.tt \.rowremove\{/);
 assert.match(css, /\.rowremove:hover,\.rowremove\.hv\{/);
 assert.match(settings, /\.pledit\{[^}]*width:min\(560px/);
 assert.match(settings, /@media \(max-height:640px\)\{\.pledit\{padding:18px 24px\}/, 'the short-height dialog keeps Save and Cancel on screen');
 assert.match(index, /<dialog id=plEdit aria-labelledby=plEditTitle><\/dialog>/);
 assert.match(index, /<link rel="modulepreload" href="\/js\/playlistEditing\.js">/);
 assert.match(index, /<link rel="modulepreload" href="\/js\/logic\/playlistEditing\.js">/);
});
