import {COVER_KINDS, FOLDER_TITLE_MAX, PLAYLIST_DESC_MAX, autoPlaylistCover, cleanFolderTitle, cleanPlaylistCover, cleanPlaylistDescription, colorToHex, coverColorsForEditor, duplicatePlaylistRecord, insertPlaylistSongAt, movePlaylistSong, removePlaylistSongAt, uniqueFolderId} from './logic/playlistEditing.js';
import {sortStateOf} from './logic/listTools.js';
import {fallbackCover} from './logic/color.js';
import {go, route} from './router.js';
import {Lib, loadLibrary, save, store} from './state.js';
import {artHtml} from './ui/art.js';
import {$, $$, esc} from './ui/dom.js';
import {toast} from './ui/toast.js';
import {renderView} from './views/index.js';
import {renderPlaylists} from './views/sidebar.js';

/* Local playlist editing controller: remove, move, duplicate, description, cover palette and folders. Only records in
   store.playlists (local playlists) can be changed; provider and Apple catalog playlists stay read-only. */

const localRecord = id => store.playlists.find(p => p && p.id === id) || null;
const folders = () => Array.isArray(store.plFolders) ? store.plFolders : (store.plFolders = []);
const announce = text => { const n = $('#announce'); if (n) n.textContent = text; };
const rowTitle = songId => { const s = Lib.songs.get(songId); return s && s.title ? s.title : 'Song'; };
function focusPlaylistRow(index) {
  const rows = $$('#view .tt tbody tr');
  if (rows.length) {
    const row = rows[Math.min(Math.max(0, index), rows.length - 1)];
    if (row && typeof row.focus === 'function') { row.focus(); return true; }
  }
  const heading = $('#view h1');
  if (heading) { heading.tabIndex = -1; if (typeof heading.focus === 'function') heading.focus(); }
  return false;
}
function redraw(id) {
  loadLibrary(Lib.data);
  if (route.name === 'playlist' && route.id === id) renderView({keepFocus: true});
}
function pruneFolders() {
  const used = new Set(store.playlists.map(p => p && p.folderId).filter(Boolean));
  const all = folders();
  const kept = all.filter(f => used.has(f.id));
  if (kept.length !== all.length) store.plFolders = kept;
}

/* ---------- Tracks: remove, restore and move (the same index API a drag layer can call on drop) ---------- */
export function removePlaylistTrack(playlistId, index, songId) {
  const p = localRecord(playlistId);
  if (!p) return {ok: false};
  const ids = Array.isArray(p.songIds) ? p.songIds : [];
  let i = -1;
  if (Number.isInteger(index) && index >= 0) {
    if (index < ids.length && (!songId || ids[index] === songId)) i = index;
  } else if (typeof songId === 'string') i = ids.indexOf(songId);
  if (i < 0) return {ok: false};
  const removedId = ids[i];
  const next = removePlaylistSongAt(ids, i);
  if (!next) return {ok: false};
  p.songIds = next;
  pruneFolders();
  save();
  loadLibrary(Lib.data);
  const title = rowTitle(removedId), plTitle = p.title;
  toast('Removed ' + title + ' from ' + plTitle, () => restorePlaylistTrack(playlistId, i, removedId));
  renderPlaylists();
  if (route.name === 'playlist' && route.id === playlistId) { renderView({keepFocus: true}); focusPlaylistRow(i); }
  announce('Removed ' + title + ' from ' + plTitle);
  return {ok: true, playlistId, index: i, songId: removedId};
}
export function restorePlaylistTrack(playlistId, index, songId) {
  const p = localRecord(playlistId);
  if (!p) return false;
  const next = insertPlaylistSongAt(Array.isArray(p.songIds) ? p.songIds : [], index, songId);
  if (!next) return false;
  p.songIds = next;
  save();
  loadLibrary(Lib.data);
  renderPlaylists();
  if (route.name === 'playlist' && route.id === playlistId) { renderView({keepFocus: true}); focusPlaylistRow(index); }
  announce('Restored ' + rowTitle(songId) + ' to ' + p.title);
  return true;
}
export function movePlaylistTrack(playlistId, from, to) {
  const p = localRecord(playlistId);
  if (!p) return {ok: false};
  if (sortStateOf(store.listSort, 'playlist:' + playlistId).key) return {ok: false};
  const ids = Array.isArray(p.songIds) ? p.songIds : [];
  const next = movePlaylistSong(ids, from, to);
  if (!next) return {ok: false};
  const movedId = ids[from];
  p.songIds = next;
  save();
  loadLibrary(Lib.data);
  if (route.name === 'playlist' && route.id === playlistId) { renderView({keepFocus: true}); focusPlaylistRow(to); }
  const title = rowTitle(movedId);
  announce(title + ' moved to position ' + (to + 1) + ' of ' + next.length);
  return {ok: true, playlistId, from, to, songId: movedId};
}

/* ---------- Duplicate ---------- */
export function duplicatePlaylist(id) {
  const p = localRecord(id);
  if (!p) return null;
  const existingTitles = [...Lib.playlists.values()].map(x => x.title);
  const existingIds = new Set([...Lib.playlists.keys(), ...store.playlists.map(x => x && x.id)]);
  const copy = duplicatePlaylistRecord(p, existingTitles, existingIds, Date.now());
  if (!copy.folderId || !folders().some(f => f.id === copy.folderId)) delete copy.folderId;
  store.playlists.push(copy);
  store.plPlayed[copy.id] = Date.now();
  save();
  loadLibrary(Lib.data);
  renderPlaylists();
  go({name: 'playlist', id: copy.id});
  toast('Duplicated ' + p.title);
  return copy;
}

/* ---------- Description, custom cover and folder assignment ---------- */
export function setPlaylistDetails(id, patch = {}) {
  const p = localRecord(id);
  if (!p || !patch || typeof patch !== 'object') return null;
  if (Object.prototype.hasOwnProperty.call(patch, 'description')) {
    const d = cleanPlaylistDescription(patch.description);
    if (d) p.description = d; else delete p.description;
  }
  if (Object.prototype.hasOwnProperty.call(patch, 'cover')) {
    p.cover = cleanPlaylistCover(patch.cover, p.cover || fallbackCover(p.title || id));
    delete p.art;
  }
  if (Object.prototype.hasOwnProperty.call(patch, 'folderId') || Object.prototype.hasOwnProperty.call(patch, 'newFolder')) {
    const all = folders();
    const newTitle = cleanFolderTitle(patch.newFolder);
    const selected = typeof patch.folderId === 'string' ? patch.folderId : '';
    let folderId = '';
    if (newTitle) {
      const existing = all.find(f => f.title.toLocaleLowerCase() === newTitle.toLocaleLowerCase());
      if (existing) { existing.collapsed = false; folderId = existing.id; }
      else {
        const made = {id: uniqueFolderId(all, Date.now()), title: newTitle, collapsed: false};
        all.push(made);
        store.plFolders = all;
        folderId = made.id;
      }
    } else if (selected && all.some(f => f.id === selected)) folderId = selected;
    if (folderId) p.folderId = folderId; else delete p.folderId;
  }
  pruneFolders();
  save();
  loadLibrary(Lib.data);
  renderPlaylists();
  if (route.name === 'playlist' && route.id === id) renderView({keepFocus: true});
  return p;
}
export function togglePlaylistFolder(folderId) {
  const f = folders().find(x => x.id === folderId);
  if (!f) return false;
  f.collapsed = !f.collapsed;
  save();
  renderPlaylists();
  const again = $('#pllist [data-act="plToggleFolder"][data-folder-id="' + CSS.escape(folderId) + '"]');
  if (again && typeof again.focus === 'function') again.focus({preventScroll: true});
  return true;
}
export function deletePlaylistRecord(id) {
  const i = store.playlists.findIndex(x => x && x.id === id);
  if (i < 0) return null;
  const [gone] = store.playlists.splice(i, 1);
  const foldersBefore = folders().map(f => ({...f}));
  pruneFolders();
  save();
  loadLibrary(Lib.data);
  renderPlaylists();
  if (route.name === 'playlist' && route.id === id) go({name: 'home'}, {replace: true});
  toast('Deleted ' + gone.title, () => {
    store.playlists.splice(i, 0, gone);
    // Deleting the playlist can prune its now-empty folder; Undo must bring that folder back too.
    const current = folders();
    for (const [at, f] of foldersBefore.entries()) {
      if (!current.some(x => x.id === f.id)) current.splice(Math.min(at, current.length), 0, {...f});
    }
    store.plFolders = current;
    save(); loadLibrary(Lib.data); renderPlaylists();
  });
  return gone;
}

/* ---------- Edit dialog ---------- */
let editingId = '', editingCover = null;
const editorCover = () => {
  const hidden = $('#plEditCoverKind');
  const kind = hidden && COVER_KINDS.some(k => k.id === hidden.value) ? hidden.value : 'blank';
  const palette = ['#2A2620', '#3A352C', '#4A4438', '#24221C'];
  const colors = [1, 2, 3, 4].map(i => colorToHex($('#plEditC' + i)?.value, palette[i - 1]));
  return cleanPlaylistCover([kind, ...colors], [kind, ...colors]);
};
export function updatePlaylistCoverPreview() {
  const prev = $('#plEditPreview');
  if (!prev) return null;
  const cover = editorCover();
  prev.innerHTML = artHtml({cover});
  return cover;
}
export function selectPlaylistCoverKind(kind) {
  if (!COVER_KINDS.some(k => k.id === kind)) return false;
  const hidden = $('#plEditCoverKind');
  if (hidden) hidden.value = kind;
  for (const b of $$('#plEditKinds [data-act="plCoverKind"]')) {
    const on = b.dataset.kind === kind;
    if (b.classList) b.classList.toggle('on', on);
    if (typeof b.setAttribute === 'function') b.setAttribute('aria-pressed', String(on));
  }
  updatePlaylistCoverPreview();
  return true;
}
export function autoPlaylistCoverInEditor() {
  if (!editingId) return false;
  const p = localRecord(editingId);
  const cover = autoPlaylistCover(p ? p.title : 'playlist');
  const hidden = $('#plEditCoverKind');
  if (hidden) hidden.value = cover[0];
  for (let i = 1; i <= 4; i++) { const el = $('#plEditC' + i); if (el) el.value = cover[i]; }
  for (const b of $$('#plEditKinds [data-act="plCoverKind"]')) {
    const on = b.dataset.kind === cover[0];
    if (b.classList) b.classList.toggle('on', on);
    if (typeof b.setAttribute === 'function') b.setAttribute('aria-pressed', String(on));
  }
  updatePlaylistCoverPreview();
  return true;
}
function editorHtml(p) {
  const picked = coverColorsForEditor(p.cover || fallbackCover(p.title || p.id));
  const all = folders();
  const selectedFolder = p.folderId && all.some(f => f.id === p.folderId) ? p.folderId : '';
  const presets = COVER_KINDS.map(k => '<button type="button" class="plcoverkind' + (k.id === picked.kind ? ' on' : '') + '" data-act="plCoverKind" data-kind="' + esc(k.id) + '" aria-pressed="' + (k.id === picked.kind) + '">' + esc(k.label) + '</button>').join('');
  const colors = picked.colors.map((c, i) => '<label class="plcolor" for="plEditC' + (i + 1) + '"><input id="plEditC' + (i + 1) + '" type="color" data-plcover-color="' + (i + 1) + '" value="' + esc(c) + '" aria-label="Cover color ' + (i + 1) + '"><span>' + ['Base', 'Accent', 'Shade', 'Stripe'][i] + '</span></label>').join('');
  const options = '<option value="">No folder</option>' + all.map(f => '<option value="' + esc(f.id) + '"' + (f.id === selectedFolder ? ' selected' : '') + '>' + esc(f.title) + '</option>').join('');
  return '<div class="prompt pledit" role="document">' +
    '<h2 id="plEditTitle">Edit playlist</h2>' +
    '<p class="pledit-sub">' + esc(p.title) + '</p>' +
    '<label class="plfield" for="plEditDesc"><span>Description <small>optional</small></span><textarea id="plEditDesc" rows="3" maxlength="' + PLAYLIST_DESC_MAX + '" placeholder="What is this playlist for?">' + esc(p.description || '') + '</textarea></label>' +
    '<fieldset class="plfield plcoverfield"><legend>Cover <small>optional</small></legend>' +
    '<div class="plcoverrow"><div class="pleditpreview" id="plEditPreview">' + artHtml({cover: [picked.kind, ...picked.colors]}) + '</div><div class="plcoverctl">' +
    '<div class="plcoverkinds" id="plEditKinds" role="group" aria-label="Cover style">' + presets + '</div>' +
    '<div class="plcovercolors">' + colors + '</div>' +
    '<button type="button" class="linkbtn" data-act="plCoverAuto">Auto from title</button>' +
    '</div></div>' +
    '<input type="hidden" id="plEditCoverKind" value="' + esc(picked.kind) + '">' +
    '</fieldset>' +
    '<div class="plfolderpick"><label class="plfield" for="plEditFolder"><span>Folder <small>optional</small></span><select id="plEditFolder">' + options + '</select></label>' +
    '<label class="plfield" for="plEditNewFolder"><span>New folder</span><input id="plEditNewFolder" type="text" maxlength="' + FOLDER_TITLE_MAX + '" placeholder="Create and move here" autocomplete="off" spellcheck="false"></label></div>' +
    '<div class="acts"><button type="button" class="btn primary" data-act="plEditSave">Save</button><button type="button" class="btn ghost" data-act="plEditCancel">Cancel</button></div></div>';
}
export function openPlaylistEditor(id) {
  const p = localRecord(id);
  if (!p) return false;
  const d = $('#plEdit');
  if (!d) return false;
  const picked = coverColorsForEditor(p.cover || fallbackCover(p.title || p.id));
  d.innerHTML = editorHtml(p);
  editingId = id;
  editingCover = {kind: picked.kind, colors: picked.colors.slice()};
  if (!d.open && typeof d.showModal === 'function') d.showModal();
  const desc = $('#plEditDesc');
  if (desc && typeof desc.focus === 'function') desc.focus();
  return true;
}
export function closePlaylistEditor() {
  const d = $('#plEdit');
  if (d && d.open && typeof d.close === 'function') d.close();
  editingId = '';
  editingCover = null;
  const back = $('#view [data-act="more"][data-kind="playlist"]');
  if (back && typeof back.focus === 'function') back.focus();
}
export function savePlaylistEditor(id = editingId) {
  if (!id) return false;
  const p = localRecord(id);
  if (!p) return false;
  const desc = $('#plEditDesc'), folder = $('#plEditFolder'), fresh = $('#plEditNewFolder'), hidden = $('#plEditCoverKind');
  const kind = hidden && COVER_KINDS.some(k => k.id === hidden.value) ? hidden.value : 'blank';
  const palette = ['#2A2620', '#3A352C', '#4A4438', '#24221C'];
  const colors = [1, 2, 3, 4].map(i => colorToHex($('#plEditC' + i)?.value, palette[i - 1]));
  const coverChanged = !editingCover || kind !== editingCover.kind || colors.some((c, i) => c !== editingCover.colors[i]);
  const patch = {
    description: desc ? desc.value : '',
    folderId: folder ? folder.value : '',
    newFolder: fresh ? fresh.value : ''
  };
  // A description or folder save must not normalize the stored cover or drop its art.
  if (coverChanged) patch.cover = cleanPlaylistCover([kind, ...colors], p.cover || fallbackCover(p.title || id));
  const saved = setPlaylistDetails(id, patch);
  closePlaylistEditor();
  return !!saved;
}
export function cancelPlaylistEditor() { closePlaylistEditor(); return false; }

/* Native Escape closes the dialog without going through closePlaylistEditor; clear the editor id and return focus. */
const editDialog = $('#plEdit');
if (editDialog && typeof editDialog.addEventListener === 'function') {
  editDialog.addEventListener('close', () => {
    editingId = '';
    editingCover = null;
    const back = $('#view [data-act="more"][data-kind="playlist"]');
    if (back && typeof back.focus === 'function') back.focus();
  });
}
