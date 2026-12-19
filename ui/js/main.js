import {likeCurrentShortcut, newPlaylist, toggleLike} from './actions.js';
import {batchKeys, initBatch} from './batch.js';
import {initDragDrop} from './dragdrop.js';
import {initReorder} from './reorder.js';
import {appleRetry, appleSignIn, appleSignOut} from './apple.js';
import {retryAppleArtist} from './appleArtist.js';
import {AB, browseAct, browseRowPlay} from './appleBrowse.js';
import {installHiRes} from './appleHiRes.js';
import {applySettings, initShellZoom, mqDark} from './appearance.js';
import {DEMO} from './demo.js';
import {A, L, Sim, connectHost, hasOp, live, persistResume, requestLibrary, requestSettings, send} from './host.js';
import {initHover} from './hover.js';
import {likedRoute, libRoute} from './logic/appleLibrary.js';
import {sortStateOf} from './logic/listTools.js';
import {serviceName} from './logic/playlists.js';
import {initMotion} from './motion.js';
import {tickProgress} from './player/bar.js';
import {autoPlaylistCoverInEditor, cancelPlaylistEditor, deletePlaylistRecord, duplicatePlaylist, movePlaylistTrack, openPlaylistEditor, removePlaylistTrack, savePlaylistEditor, selectPlaylistCoverKind, togglePlaylistFolder, updatePlaylistCoverPreview} from './playlistEditing.js';
import {initSliders} from './player/sliders.js';
import {initShellResize} from './shellResizeApp.js';
import {keyboardFocus} from './player/cover.js';
import {installNowPlayingExtras} from './player/nowPlayingExtras.js';
import {closeFullscreen, fsOpen, fullscreenKeys, openFullscreen, runNowPlayingAction, toggleFsQueue, toggleFullscreen} from './player/fullscreen.js';
import {enterMini, exitMini, miniActive, miniKeys, miniPinned, setMiniPinned} from './player/mini.js';
import {listFilterKey, listToolsAction, onListFilterEvent, rowTypeAheadKey} from './listActions.js';
import {focusHideOnQueueClear, mountSonicBrand, npShown, onPlayerChange, toggleCoverInSidebar, toggleSleepMenu, unmountSonicBrand, updateSleepButton} from './player/nowplaying.js';
import {P, beginProviderAction, pauseSyncRetries, resumeSyncRetries} from './providers.js';
import {back, fwd, go, route} from './router.js';
import {isNativeContextTarget, openContextMenuFor} from './rowMenus.js';
import {LIST_KEYS, LIST_PAGE, bindShortcutSheet, closeShortcutSheet, isTypingTarget, listTargetIndex, openShortcutSheet, resolveShortcut, shortcutContext} from './shortcuts.js';
import {initSleepTimer, tickSleep} from './sleepTimer.js';
import {initSlingshot} from './slingshot.js';
import {addLink, looksLikeSoundCloud} from './soundcloud.js';
import {closeSongInfo, copySongField, openSongInfo, shareSong} from './songInfo.js';
import {Lib, S, album, flushSave, isLocal, loadLibrary, save, song, store} from './state.js';
import {$, $$} from './ui/dom.js';
import {icon} from './ui/icons.js';
import {closeMenu, menuReturn, openMenu} from './ui/menu.js';
import {toast} from './ui/toast.js';
import {measureShelves, renderView} from './views/index.js';
import {onSearchInput, searchAction, searchKeys} from './views/search.js';
import {bindSettingsDialog, closeSettings, isSettingsShortcut, nudgeZoom, openSettings, openSettingsAt, rangeSetting, refreshSettings, renderSettings, setSetting, setSettingsTab, settingControl} from './views/settings.js';
import {ctxFromEl} from './views/shared.js';
import {PLS, applyPlaylistMenuChoice, initPlaylistMotion, playlistMenuItems, renderDemoNote, renderPlSearch, renderPlaylists, watchListEdges} from './views/sidebar.js';

// Banana page entry: wires events and starts the page. Every other module only declares.
AB.onSidebar = renderPlaylists;  // the Apple Music browse layer keeps the sidebar's Apple Music playlist rows current
P.onChange = () => { renderPlaylists(); if (route.name === 'playlist' || route.name === 'liked' || route.name === 'library') renderView({keepFocus: true}); if ($('#settings').open) refreshSettings(); };
P.retryHook = service => { if (hasOp('providerAction')) send('providerAction', {service, action: 'retry', quiet: true}); };
function providerAccountAction(service, action, trusted) {
 if (P.active && P.fixture) { beginProviderAction(service, action); return; }
 if (service === 'apple') {
  if (action === 'disconnect') { appleSignOut(); return; }
  if (action === 'signIn' || action === 'connect') { appleSignIn(trusted); return; }
  if (action === 'retry') { appleRetry(); return; }
 }
 if (!hasOp('providerAction')) { toast((serviceName(service) || 'That service') + ' actions are coming in a later update.'); return; }
 if (!beginProviderAction(service, action)) return;
 send('providerAction', {service, action});
}
/* Clearing Up next is one host command with its own Undo notice; the dialog keeps a stray click from wiping the list. */
function askClearQ() {
 const d = $('#clearQ'), n = S.up.length;
 if (!d || !n) return;
 d.innerHTML = '<div class="prompt"><h2 id="clearQTitle">Clear Up next?</h2><p>' + (n === 1 ? 'This removes the 1 song waiting in Up next.' : 'This removes all ' + n + ' songs waiting in Up next.') + ' Your current song keeps playing. You can undo this right after.</p><div class="acts"><button class="btn primary" data-clear="cancel">Cancel</button><button class="btn ghost" data-clear="confirm">Clear Up next</button></div></div>';
 if (!d.open) d.showModal();
}
/* ---------- Events ---------- */
let plRename = null;
document.addEventListener('focusin', e => {
 const t = e.target;
 if (!t || t.id !== 'plTitle') return;
 const p = store.playlists.find(x => x.id === t.dataset.id);
 plRename = {id: t.dataset.id, title: p ? p.title : String(t.textContent || ''), cancelled: false};
});
document.addEventListener('click', e => {
 const mi = e.target.closest('#menu [data-mi]');
 if (mi) { const m = $('#menu'), pick = m._onPick; const backTo = menuReturn; closeMenu(); if (pick) pick(mi.dataset.mi); if (backTo && document.body.contains(backTo) && typeof backTo.focus === 'function' && !$('#plEdit').open) backTo.focus(); return; }
 if (!e.target.closest('#menu') && !$('#menu').hidden && !e.target.closest('[aria-expanded="true"]')) closeMenu();
 const keepBtn = e.target.closest('[data-keep]');
 if (keepBtn) { const pid = L.prompt; L.prompt = null; $('#keep').close(); if (pid != null) send('resolveKeepQueue', {prompt: pid, choice: keepBtn.dataset.keep}); return; }
 const clrBtn = e.target.closest('[data-clear]');
 if (clrBtn) { const d = $('#clearQ'); if (d && d.open) d.close(); if (clrBtn.dataset.clear === 'confirm') { focusHideOnQueueClear(); A.clear(); } return; }
 const b = e.target.closest('[data-act]'); if (!b || b.disabled) return;
 const act = b.dataset.act, id = b.dataset.id, service = b.dataset.service;
 if (searchAction(act, b)) return;
 if (listToolsAction(act, b)) return;
 switch (act) {
  case 'go': { const r = {name: b.dataset.route}; if (id) r.id = id; go(r); break; }
  // Library source and section controls and Liked songs filters. The sidebar's Apple Music playlist rows are browse
  // controls (appleSidebarOpen, appleSidebarRetry) and fall through to browseAct below.
  case 'libSource': go(libRoute(b.dataset.source === 'apple' ? 'apple' : 'pc', 'songs')); break;
  case 'libSection': if (route.name === 'library' && route.source === 'apple') go(libRoute('apple', b.dataset.section)); break;
  case 'likedFilter': go(likedRoute(b.dataset.filter)); break;
  case 'back': back(); break;
  case 'fwd': fwd(); break;
  case 'settings': openSettings(); break;
  case 'showCover': toggleCoverInSidebar(true, {focus: keyboardFocus()}); break;
  case 'hideCover': toggleCoverInSidebar(false, {focus: keyboardFocus()}); break;
  case 'closeSettings': closeSettings(); break;
  case 'shortcutHelp': openShortcutSheet(); break;
  case 'closeShortcuts': closeShortcutSheet(); break;
  case 'setTab': setSettingsTab(b.dataset.tab); renderSettings(true); break;
  case 'zoomOut': if (nudgeZoom(-1)) refreshSettings(); break;
  case 'zoomIn': if (nudgeZoom(1)) refreshSettings(); break;
  case 'like': toggleLike(id); break;
  case 'playSong': A.playSong(id); break;
  case 'playRow': { const tr = b.closest('tr'); A.playSong(tr.dataset.song, ctxFromEl(b), +tr.dataset.i); break; }
  case 'playTop': A.playSong(id, ctxFromEl(b)); break;
  case 'playCtx': case 'shuffleCtx': { const c = ctxFromEl(b); if (c) A.playList(c.ids, 0, c.src, act === 'shuffleCtx'); break; }
  case 'playAlbum': { const a = album(id); if (a) A.playList(a.songIds, 0, {kind: 'album', id, title: a.title}); break; }
  case 'playPlaylist': { const p = Lib.playlists.get(id); if (p) A.playList(p.songIds, 0, {kind: 'playlist', id, title: p.title}); break; }
  case 'follow': { if (store.follows.has(id)) store.follows.delete(id); else store.follows.add(id); save(); b.setAttribute('aria-pressed', store.follows.has(id)); b.textContent = store.follows.has(id) ? 'Following' : 'Follow'; break; }
  case 'libToggle': {
   if (isLocal()) break;
   const ids = route.name === 'album' ? album(route.id).songIds : Lib.playlists.get(route.id).songIds;
   const all = ids.every(x => store.library.has(x)), before = new Set(store.library);
   ids.forEach(x => all ? store.library.delete(x) : store.library.add(x)); save();
   toast(all ? 'Removed from your library' : 'Added to your library', () => { store.library = before; save(); renderView({keepFocus: true}); });
   renderView({keepFocus: true}); const nb = $('[data-act="libToggle"]'); if (nb) nb.focus(); break;
  }
  case 'rowMore': {
   if (b.getAttribute('aria-expanded') === 'true') { closeMenu(true); break; }
   openContextMenuFor(b, null, {btn: b, returnTo: b});
   break;
  }
  case 'more': {
   if (b.getAttribute('aria-expanded') === 'true') { closeMenu(); break; }
   const kind = b.dataset.kind;
   if (kind === 'album') { const a = album(id); openMenu(b, [{id: 'next', label: 'Play next', icon: icon('next')}, {id: 'artist', label: 'Go to artist', icon: icon('artist')}], {align: 'right', onPick: mi => { if (mi === 'next') A.queueNext(a.songIds); else go({name: 'artist', id: a.artistId}); }}); }
   else {
    const p = Lib.playlists.get(id);
    const items = [{id: 'next', label: 'Play next', icon: icon('next')}];
    if (p && p.local) items.push({id: 'edit', label: 'Edit details', icon: icon('edit')}, {id: 'rename', label: 'Rename', icon: icon('edit')}, {id: 'duplicate', label: 'Duplicate', icon: icon('plus')}, {id: 'delete', label: 'Delete playlist', icon: icon('trash')});
    openMenu(b, items, {align: 'right', onPick: mi => {
     if (!p) return;
     if (mi === 'next') A.queueNext(p.songIds, p);
     else if (mi === 'edit') openPlaylistEditor(id);
     else if (mi === 'duplicate') duplicatePlaylist(id);
     else if (mi === 'rename') { const t = $('#plTitle'); if (t) { t.focus(); getSelection().selectAllChildren(t); } }
     else if (mi === 'delete') deletePlaylistRecord(id);
    }});
   }
   break;
  }
  case 'removeFromPlaylist': {
   const tr = b.closest ? b.closest('tr') : null;
   const playlistId = b.dataset.playlist || (route.name === 'playlist' ? route.id : '');
   const idx = b.dataset.index != null ? +b.dataset.index : (tr ? +tr.dataset.i : -1);
   removePlaylistTrack(playlistId, Number.isInteger(idx) ? idx : -1, id);
   break;
  }
  case 'plEditOpen': if (id) openPlaylistEditor(id); break;
  case 'plEditSave': savePlaylistEditor(); break;
  case 'plEditCancel': cancelPlaylistEditor(); break;
  case 'plCoverKind': selectPlaylistCoverKind(b.dataset.kind); break;
  case 'plCoverAuto': autoPlaylistCoverInEditor(); break;
  case 'plToggleFolder': togglePlaylistFolder(b.dataset.folderId); break;
  case 'plSearch': PLS.open = !PLS.open; if (!PLS.open) PLS.filter = ''; renderPlSearch(); renderPlaylists(); if (PLS.open) $('#plq').focus(); break;
  case 'plSearchClose': PLS.open = false; PLS.filter = ''; renderPlSearch(); renderPlaylists(); $('#plSearchBtn').focus(); break;
  case 'plSort': if (b.getAttribute('aria-expanded') === 'true') { closeMenu(); break; } openMenu(b, playlistMenuItems(), {align: 'side', onPick: v => { if (applyPlaylistMenuChoice(v) && route.name === 'home') renderView({keepFocus: true}); }}); break;
  case 'plClearService': store.plService = 'all'; save(); renderPlaylists(); if (route.name === 'home') renderView({keepFocus: true}); { const back = $('#plSortBtn'); if (back) back.focus(); } break;
  case 'plToggleGroup': { const group = b.dataset.group; if (!['apple', 'spotify', 'soundcloud', 'banana', 'mixed'].includes(group)) break; store.plCollapsed = {...store.plCollapsed, [group]: !store.plCollapsed[group]}; save(); renderPlaylists(); const again = $('#pllist [data-act="plToggleGroup"][data-group="' + group + '"]'); if (again) again.focus(); break; }
  case 'plConnect': setSettingsTab('accounts'); openSettings(); break;
  case 'plNew': newPlaylist(); break;
  case 'accountDisconnect': providerAccountAction(service, 'disconnect', e.isTrusted); break;
  case 'accountSignIn': providerAccountAction(service, 'signIn', e.isTrusted); break;
  case 'accountRetry': providerAccountAction(service, 'retry', e.isTrusted); break;
  case 'accountConnect': providerAccountAction(service, 'connect', e.isTrusted); break;
  case 'toggle': A.toggle(); break;
  case 'next': A.next(); break;
  case 'prev': A.prev(); break;
  case 'shuffle': A.shuffle(); break;
  case 'repeat': A.repeat(); break;
  case 'mute': toggleMute(); break;
  case 'toggleNP': setSetting('showNowPlaying', !store.settings.showNowPlaying); break;
  case 'hideNP': setSetting('showNowPlaying', false); $('[data-act="toggleNP"]').focus(); break;
  // Full-screen Now playing and the mini player (player/fullscreen.js, player/mini.js).
  case 'openFS': openFullscreen({from: b}); break;
  case 'closeFS': closeFullscreen(); break;
  case 'fsQueue': toggleFsQueue(); break;
  case 'fsAction': runNowPlayingAction(id, b); break;
  case 'openMini': enterMini(); break;
  case 'closeMini': exitMini(); break;
  case 'miniPin': setMiniPinned(!miniPinned()); break;
  case 'songInfo': openSongInfo(id || (S.cur && S.cur.song)); break;
  case 'closeInfo': closeSongInfo(); break;
  case 'copyInfo': case 'copyTitle': case 'copyArtistTitle': case 'copyPath': case 'copyLink': copySongField(id || (S.cur && S.cur.song), act); break;
  case 'share': shareSong(id || (S.cur && S.cur.song)); break;
  case 'sleepMenu': toggleSleepMenu(b); break;
  case 'jump': A.jump(+b.dataset.key); break;
  case 'moveUp': if (!b.getAttribute || b.getAttribute('aria-disabled') !== 'true') A.move(+b.dataset.key, 'up'); break;
  case 'moveDown': if (!b.getAttribute || b.getAttribute('aria-disabled') !== 'true') A.move(+b.dataset.key, 'down'); break;
  case 'removeQ': A.remove(+b.dataset.key); break;
  case 'clearQ': askClearQ(); break;
  case 'skipU': A.skipUnavailable(+b.dataset.key); break;
  case 'retryU': A.retry(+b.dataset.key); break;
  case 'skipCur': if (S.cur && S.cur.unavailable && S.canNext) A.next(); break;
  case 'addFolder': if (hasOp('addFolder')) send('addFolder'); break;
  case 'removeFolder': { const i = +b.dataset.index; if (hasOp('removeFolder') && Number.isInteger(i) && i >= 0 && i < 16) send('removeFolder', {index: i}); break; }
  case 'rescan': if (hasOp('rescan')) send('rescan'); break;
  case 'clearArtCache': if (hasOp('clearArtCache')) send('clearArtCache'); break;
  case 'scAdd': addLink($('#q').value); break;
  // Sign in is sent only for a click the user made: e.isTrusted is false for any script-made event.
  case 'appleSignIn': appleSignIn(e.isTrusted); break;
  case 'appleSignOut': appleSignOut(); break;
  case 'appleRetry': appleRetry(); break;
  case 'appleArtistRetry': retryAppleArtist(id); if (route.name === 'appleArtist') renderView({keepFocus: true}); break;
  case 'appleSettings': setSettingsTab('accounts'); openSettings(); break;
  case 'librarySettings': openSettingsAt('library'); break;
  case 'toastUndo': { const t = $('#toast'); const u = t._undo; t.hidden = true; if (u) u(); break; }
  // Apple Music Home and list controls (appleBrowse.js).
  default: browseAct(act, b);
 }
});
document.addEventListener('click', e => { if (e.target.closest('[data-set]') && !e.target.closest('[data-act]')) settingControl(e.target.closest('[data-set]')); });
document.addEventListener('dblclick', e => {
 const tr = e.target.closest('.tt tbody tr'); if (!tr || tr.dataset.unavailable === 'true' || e.target.closest('button')) return;
 if (browseRowPlay(tr)) return;
 A.playSong(tr.dataset.song, ctxFromEl(tr), +tr.dataset.i);
});
document.addEventListener('contextmenu', e => {
 // Song and playlist rows open a working options menu at the pointer. Text fields, search inputs and contenteditable
 // titles keep the browser's native menu; an empty area keeps it too and just closes any custom menu.
 const at = {x: e.clientX, y: e.clientY};
 if (openContextMenuFor(e.target, at)) { e.preventDefault(); return; }
 closeMenu();
});
document.addEventListener('input', e => {
 const t = e.target;
 if (t.dataset && typeof t.dataset.listFilter === 'string') { onListFilterEvent(e); return; }
 if (t.id === 'q') { onSearchInput(t.value); return; }
 if (t.id === 'plq') { PLS.filter = t.value; renderPlaylists(); return; }
 if (t.matches && t.matches('input[data-plcover-color]')) { updatePlaylistCoverPreview(); return; }
 if (t.matches('input[type=range][data-set]')) { rangeSetting(t); return; }
});
document.addEventListener('compositionend', e => {
 const t = e.target;
 if (t && t.dataset && typeof t.dataset.listFilter === 'string') onListFilterEvent(e);
});
document.addEventListener('change', e => {
 const t = e.target;
 if (t.matches('select[data-set]')) setSetting(t.dataset.set, t.value);
});
document.addEventListener('focusout', e => {
 const t = e.target;
 if (t.id === 'plTitle') {
  const p = store.playlists.find(x => x.id === t.dataset.id);
  if (plRename && plRename.id === t.dataset.id && plRename.cancelled) {
   // Escape cancelled the rename: restore the old title and never save the edited text.
   if (p) t.textContent = p.title;
   plRename = null;
  } else {
   const v = t.textContent.replace(/\s+/g, ' ').trim().slice(0, 100);
   if (p && v && v !== p.title) { p.title = v; save(); loadLibrary(Lib.data); renderPlaylists(); } else if (p) t.textContent = p.title;
   plRename = null;
  }
 }
});
function focusSearchBox() {
 const q = $('#q'); if (!q) return;
 q.focus(); if (typeof q.select === 'function') q.select();
}
function focusPlaylistFind() {
 if (!PLS.open) { PLS.open = true; renderPlSearch(); renderPlaylists(); }
 const q = $('#plq'); if (!q) return;
 q.focus(); if (typeof q.select === 'function') q.select();
}
function toggleMute() { A.volume(S.muted && !S.volume ? 70 : S.volume, !S.muted); }
function runShortcut(action, target) {
 switch (action) {
  case 'search': focusSearchBox(); return true;
  case 'find':
   if (target && typeof target.closest === 'function' && target.closest('.side')) focusPlaylistFind(); else focusSearchBox();
   return true;
  case 'help': openShortcutSheet(); return true;
  case 'playPause': A.toggle(); return true;
  case 'next': A.next(); return true;
  case 'prev': A.prev(); return true;
  case 'mute': toggleMute(); return true;
  case 'shuffle': A.shuffle(); return true;
  case 'repeat': A.repeat(); return true;
  case 'like': likeCurrentShortcut(); return true;
  case 'fullscreen': toggleFullscreen({from: target}); return true;
  case 'back': back(); return true;
  case 'fwd': fwd(); return true;
  case 'togglePanel': {
   const next = !store.settings.showNowPlaying, a = document.activeElement;
   setSetting('showNowPlaying', next);
   if (!next && a && typeof a.closest === 'function' && a.closest('#np')) { const b = $('[data-act="toggleNP"]'); if (b && typeof b.focus === 'function') b.focus(); }
   return true;
  }
  case 'focusQueue': {
   if (store.settings.showNowPlaying === false) setSetting('showNowPlaying', true);
   const first = $('#np .uprow .upbtn');
   if (npShown() && first) { first.focus(); return true; }
   if (npShown()) { const list = $('#np .uplist'); if (list) { list.focus(); return true; } }
   toast('Up next is hidden at this window width.');
   return true;
  }
 }
 return false;
}
const BEHIND_ACTIONS = new Set(['search', 'find', 'back', 'fwd', 'togglePanel', 'focusQueue']);
function moveRowFocus(rows, current, key) {
 const n = listTargetIndex(rows.indexOf(current), rows.length, key, LIST_PAGE);
 if (n < 0) return false;
 const row = rows[n], target = row && typeof row.querySelector === 'function' ? row.querySelector('.upbtn') || row : row;
 if (target && typeof target.focus === 'function') target.focus();
 return true;
}
document.addEventListener('keydown', e => {
 if (searchKeys(e)) return;
 const t = e.target, settingsOpen = $('#settings').open, shortcutsOpen = $('#shortcuts').open;
 if (listFilterKey(e, t)) return;
 if (e.key === 'Escape') {
  if (shortcutsOpen) { e.preventDefault(); closeShortcutSheet(); return; }
  if (!$('#menu').hidden) { e.preventDefault(); closeMenu(true); return; }
  // A modal dialog (Song info, Settings, a prompt) owns Esc: it closes itself, the view behind it stays.
  if (!document.querySelector('dialog[open]') && (fullscreenKeys(e) || miniKeys(e))) return;
  if (t.id === 'q' && t.value) { e.preventDefault(); t.value = ''; onSearchInput(''); return; }
  if (t.id === 'plq') { e.preventDefault(); PLS.open = false; PLS.filter = ''; renderPlSearch(); renderPlaylists(); $('#plSearchBtn').focus(); return; }
  if (t.id === 'plTitle') {
   e.preventDefault();
   const p = store.playlists.find(x => x.id === t.dataset.id);
   const oldTitle = plRename && plRename.id === t.dataset.id ? plRename.title : (p ? p.title : String(t.textContent || ''));
   if (!plRename) plRename = {id: t.dataset.id, title: oldTitle, cancelled: false};
   plRename.cancelled = true;
   t.textContent = p ? p.title : oldTitle;
   t.blur();
   return;
  }
 }
 if (!$('#menu').hidden && ['ArrowDown', 'ArrowUp', 'Home', 'End', 'Tab'].includes(e.key)) {
  const items = $$('#menu [data-mi]'); const i = items.indexOf(document.activeElement);
  if (e.key === 'Tab') { closeMenu(true); return; }
  e.preventDefault(); const n = e.key === 'Home' ? 0 : e.key === 'End' ? items.length - 1 : (i + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length; items[n].focus(); return;
 }
 if (!$('#menu').hidden && (e.key === 'Enter' || e.key === ' ')) {
  const cur = document.activeElement;
  if (cur && typeof cur.closest === 'function' && cur.closest('#menu [data-mi]')) { e.preventDefault(); if (typeof cur.click === 'function') cur.click(); return; }
 }
 if (!$('#menu').hidden) return;
 if (t.id === 'plTitle' && e.key === 'Enter') { e.preventDefault(); t.blur(); return; }
 if (t.id === 'q' && e.key === 'Enter' && looksLikeSoundCloud(t.value)) { e.preventDefault(); addLink(t.value); return; }
 const rg = t.closest && t.closest('[role=radiogroup],[role=tablist]');
 if (rg && ['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) {
  const items = $$('[role=radio]:not(:disabled),[role=tab]', rg); const i = items.indexOf(t); if (i < 0) return;
  e.preventDefault(); const dir = e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : -1;
  const n = e.key === 'Home' ? 0 : e.key === 'End' ? items.length - 1 : (i + dir + items.length) % items.length; items[n].focus(); items[n].click(); return;
 }
 if (shortcutsOpen) return;
 if (isSettingsShortcut(e)) { e.preventDefault(); settingsOpen ? closeSettings() : openSettings(); return; }
 if (settingsOpen || $('#keep').open || $('#songInfo').open || $('#clearQ').open || $('#plEdit').open) return;
 if (batchKeys(e)) return;
 // Fallback for the local playlist Alt+Arrow move. In the page, reorder.js handles and stops these keys first (including
 // moving a multi-selection together); this keeps the direct document-level path working and never blocks provider rows.
 if (t.matches && t.matches('.tt tbody tr') && e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && (e.key === 'ArrowUp' || e.key === 'ArrowDown') && route.name === 'playlist' && store.playlists.some(p => p.id === route.id) && !sortStateOf(store.listSort, 'playlist:' + route.id).key) {
  e.preventDefault();
  const raw = t.dataset && t.dataset.playlistIndex !== undefined ? t.dataset.playlistIndex : t.dataset.i;
  const idx = Number(raw);
  if (Number.isInteger(idx)) movePlaylistTrack(route.id, idx, idx + (e.key === 'ArrowUp' ? -1 : 1));
  return;
 }
 if (t.matches && t.matches('.tt tbody tr') && e.key === 'Enter') { if (t.dataset.unavailable === 'true') return; e.preventDefault(); if (!browseRowPlay(t)) A.playSong(t.dataset.song, ctxFromEl(t), +t.dataset.i); return; }
 if (t.matches && t.matches('.tt tbody tr') && LIST_KEYS.includes(e.key) && !e.ctrlKey && !e.metaKey && !e.altKey) {
  const rows = $$('.tt tbody tr', t.closest('.tt'));
  if (moveRowFocus(rows, t, e.key)) { e.preventDefault(); return; }
 }
 const upRow = t.closest && t.closest('.uprow');
 if (upRow && LIST_KEYS.includes(e.key) && !e.ctrlKey && !e.metaKey && !e.altKey) {
  const rows = $$('#np .uprow');
  if (moveRowFocus(rows, upRow, e.key)) { e.preventDefault(); return; }
 }
 if (e.key === 'ContextMenu' || (e.shiftKey && e.key === 'F10')) {
  if (!t || isNativeContextTarget(t)) return;
  const r = typeof t.getBoundingClientRect === 'function' ? t.getBoundingClientRect() : {left: 0, bottom: 0};
  if (openContextMenuFor(t, {x: r.left + 24, y: r.bottom}, {returnTo: t})) { e.preventDefault(); return; }
 }
 if (isTypingTarget(t)) return;
 // Slider keys ([role=slider] for seek and volume) are left to player/sliders.js; shortcuts.js decides app chords.
 // Resolve those app-wide shortcuts (M, L, ?, / and chords) before track-row type-ahead so they work on a focused row;
 // ordinary printable keys still fall through to type-ahead when no shortcut claims them.
 const action = resolveShortcut(e, shortcutContext(t, {dialogOpen: !!document.querySelector('dialog[open]'), menuOpen: !$('#menu').hidden}));
 if (action) {
  // While full screen or the mini player is up, the page behind is inert or hidden: keys that would search, navigate or move focus there do nothing.
  if (BEHIND_ACTIONS.has(action) && (fsOpen() || miniActive())) { e.preventDefault(); return; }
  if (runShortcut(action, t)) e.preventDefault();
  return;
 }
 if (rowTypeAheadKey(t, e)) return;
});
document.addEventListener('mouseup', e => { if (e.button === 3) { e.preventDefault(); back(); } else if (e.button === 4) { e.preventDefault(); fwd(); } });
bindSettingsDialog();
bindShortcutSheet();
initSliders();
$('#keep').addEventListener('close', () => { if (L.prompt != null) { const pid = L.prompt; L.prompt = null; send('resolveKeepQueue', {prompt: pid, choice: 'cancel'}); } });
watchListEdges();
// Drag to reorder and Alt+Arrow on the playlist rows (Custom order). The Home page's feature playlist follows the order.
initPlaylistMotion(() => { if (route.name === 'home') renderView({keepFocus: true}); });
// Multi-select and its count bar (batch.js), drag to reorder Up next and a local playlist's tracks (reorder.js), and dragging
// songs onto playlists and the queue (dragdrop.js).
// initReorder first: its click guard (no click after a real drag) must run before the selection's click handler.
initReorder();
initBatch();
initDragDrop();
$('#main').addEventListener('scroll', () => { $('#topbar').classList.toggle('stuck', $('#main').scrollTop > 8); closeMenu(); }, {passive: true});
new ResizeObserver(measureShelves).observe($('#main'));
mqDark.addEventListener('change', applySettings);
initMotion();
initSlingshot();
initHover();
initShellResize();
initShellZoom();
installHiRes(document);
// A reload or close inside the 150 ms save window would drop the last change: write it first.
addEventListener('pagehide', flushSave);
addEventListener('pagehide', pauseSyncRetries);
addEventListener('pagehide', unmountSonicBrand);
addEventListener('pageshow', e => { if (e.persisted) mountSonicBrand(); });
addEventListener('pageshow', resumeSyncRetries);
document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') { flushSave(); pauseSyncRetries(); } else resumeSyncRetries(); });

/* ---------- Start ---------- */
try {
$('#plSearchBtn').innerHTML = icon('search'); $('#plSortBtn').innerHTML = '<span class="sorticon">' + icon('sort') + '</span>'; $('#plNewBtn').innerHTML = icon('plus');
$('#plSearchIcon').outerHTML = icon('search'); $('#plSearchClose').innerHTML = icon('x', 2);
$('#settingsBtn').innerHTML = icon('settings', 2);
$('#shortcutHelpBtn').innerHTML = icon('help', 2);
$('#back').innerHTML = icon('left', 2); $('#fwd').innerHTML = icon('right', 2);
$('#q').addEventListener('focus', () => { if (!$('#q').value && route.name !== 'search') onSearchInput(''); });
$('#searchIcon').outerHTML = icon('search');
loadLibrary(DEMO);
renderDemoNote();
renderPlSearch();
if (!live && store.settings.resume && store.resume && song(store.resume.song)) {
 S.cur = Sim.entry(store.resume.song); S.posMs = Math.min(+store.resume.posMs || 0, song(store.resume.song).durationMs || 0); S.up = (store.resume.up || []).filter(id => song(id)).map(id => Sim.entry(id)); S.canNext = S.up.length > 0;
}
applySettings();
renderView({keepFocus: true});
mountSonicBrand();
installNowPlayingExtras();
initSleepTimer({pause: () => { if (S.cur && S.playing) A.toggle(); }, change: updateSleepButton, tick: updateSleepButton});
onPlayerChange();
if (live) {
 connectHost();
 // Hosts that serve a library answer with "library" or a paged library, and settings with "settings";
 // older hosts lack the ops, and the page keeps its embedded demo and locked settings.
 requestLibrary(); requestSettings();
 [500, 1500].forEach(ms => setTimeout(() => { requestLibrary(); requestSettings(); }, ms));
}
setInterval(() => { if (S.playing) tickProgress(); }, 250);
setInterval(() => tickSleep(), 250);
setInterval(() => { if (!live && S.playing) persistResume(); }, 5000);
} finally {
 // The shell stays hidden until now (layout.css), so the first painted frame is the built page.
 document.documentElement.classList.add('ready');
}
