import {AP, appleCardHtml, appleConnected, appleLocks, appleOn} from '../apple.js';
import {applySettings} from '../appearance.js';
import {hasOp, live, send} from '../host.js';
import {MIDDLE_DOT, SERVICES, SERVICE_NAMES} from '../logic/playlists.js';
import {ALWAYS_ON_NOTE, ENGINE_LOCKS, LATER_NOTE, scanLines} from '../logic/settingsModel.js';
import {plural} from '../logic/util.js';
import {P, providerActionsAvailable, servicePlaylistCount} from '../providers.js';
import {ZOOM, cleanZoom} from '../shellZoom.js';
import {isMacPlatform, keysHtml, shortcutGroups} from '../shortcuts.js';
import {H, HOST_KEYS, Lib, flushSave, save, store} from '../state.js';
import {$, $$, esc} from '../ui/dom.js';
import {icon} from '../ui/icons.js';
import {closeMenu} from '../ui/menu.js';

export const APP_VERSION = '0.0.0';

/* ---------- Settings ---------- */
export const SECTIONS = [
 ['accounts', 'Accounts'], ['playback', 'Playback'], ['audio', 'Audio quality'], ['library', 'Library'], ['appearance', 'Appearance'], ['shortcuts', 'Shortcuts'], ['system', 'System']
];
export let settingsTab = 'playback';
let openedOnce = false;
// A host that owns settings makes keepInTray and mediaKeys live and keeps the other three off for now.
// An older host takes none of them, so each shows what the app really does and cannot be changed.
export const LOCKED = {keepInTray: true, mediaKeys: true, openAtStartup: false, discord: false, autoUpdate: false};
export const LOCK_NOTE = 'Not adjustable in the demo yet.';
const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
// The scanner does not do these yet, so each shows what it really does and cannot be changed.
export const FIXED = {watchFolders: {value: false, note: LATER_NOTE}, preferEmbedded: {value: true, note: ALWAYS_ON_NOTE}};
// Only the demo restores the last song; a desktop host does not, so there the switch is locked off.
export const lockOf = k => {
 // While an Apple Music song is current, the local-only settings are locked for it and say why.
 const apple = appleLocks(k);
 if (apple) return {value: own(ENGINE_LOCKS, k) ? ENGINE_LOCKS[k].value : store.settings[k], note: apple};
 if (own(FIXED, k)) return FIXED[k];
 if (own(ENGINE_LOCKS, k)) return ENGINE_LOCKS[k];
 if (k === 'resume' && live) return {value: false, note: LATER_NOTE};
 if (!own(LOCKED, k)) return null;
 if (H.settings) return HOST_KEYS.includes(k) ? null : {value: false, note: LATER_NOTE};
 return {value: LOCKED[k], note: LOCK_NOTE};
};
export const isLocked = k => lockOf(k) !== null;
export const hostOwned = k => !!H.settings && HOST_KEYS.includes(k);
// What a control shows: the fixed truth when locked, the host's value for host-owned keys, else the saved one.
export const valueOf = k => { const lock = lockOf(k); return lock ? lock.value : hostOwned(k) ? H.settings[k] : store.settings[k]; };
const describe = (k, desc) => { const lock = lockOf(k); return lock ? (desc ? desc + ' ' : '') + lock.note : desc; };
const lockAttrs = (k, d, disabled) => (d ? ' aria-describedby="dsc-' + k + '"' : '') + (disabled || isLocked(k) ? ' disabled' : '') + (isLocked(k) ? ' data-locked="true"' : '');
export const sw = (k, label, desc, disabled) => {
 const d = describe(k, desc);
 return row(k, label, d, '<button class="switch" role="switch" data-set="' + k + '" aria-checked="' + !!valueOf(k) + '" aria-labelledby="lbl-' + k + '"' + lockAttrs(k, d, disabled) + '></button>');
};
export const seg = (k, label, desc, opts, disabled) => {
 const d = describe(k, desc), cur = valueOf(k), off = disabled || isLocked(k);
 return row(k, label, d, '<div class="seg" role="radiogroup" aria-labelledby="lbl-' + k + '"' + (d ? ' aria-describedby="dsc-' + k + '"' : '') + '>' + opts.map(([v, t]) => '<button role="radio" data-set="' + k + '" data-val="' + v + '" aria-checked="' + (String(cur) === v) + '" tabindex="' + (String(cur) === v ? 0 : -1) + '"' + (off ? ' disabled' : '') + (isLocked(k) ? ' data-locked="true"' : '') + '>' + t + '</button>').join('') + '</div>');
};
export const pick = (k, label, desc, opts, disabled) => {
 const d = describe(k, desc), cur = String(valueOf(k)), off = disabled || isLocked(k);
 return row(k, label, d, '<span class="select"><select data-set="' + k + '" aria-labelledby="lbl-' + k + '"' + (d ? ' aria-describedby="dsc-' + k + '"' : '') + (off ? ' disabled' : '') + (isLocked(k) ? ' data-locked="true"' : '') + '>' + opts.map(([v, t]) => '<option value="' + esc(v) + '"' + (cur === v ? ' selected' : '') + '>' + esc(t) + '</option>').join('') + '</select>' + icon('down', 2) + '</span>', off ? 'off' : '');
};
export const row = (k, label, desc, control, cls = '') => '<div class="srow ' + cls + '"><div class="l"><div class="lt" id="lbl-' + k + '">' + label + '</div>' + (desc ? '<div class="ld" id="dsc-' + k + '">' + desc + '</div>' : '') + '</div>' + control + '</div>';
export const group = (title, rows) => '<section class="sgroup" aria-label="' + title + '"><h3>' + title + '</h3><div class="scard">' + rows.join('') + '</div></section>';
export const keys = ks => keysHtml([ks]);
const accountRow = (id, line, act, label, disabled = false) => '<div class="srow acctrow"><div class="l"><div class="lt">' + esc(SERVICE_NAMES[id]) + '</div><div class="ld">' + esc(line) + '</div></div><button class="btn ghost acctbtn" data-act="' + act + '" data-service="' + id + '"' + (disabled ? ' disabled title="Service actions are coming in a later update"' : '') + '>' + label + '</button></div>';
function accountRowsHtml() {
 if (P.active) {
  return SERVICES.map(id => {
   const a = P.accounts[id] || {status: 'disconnected', account: ''};
   const canAct = providerActionsAvailable() || (id === 'apple' && appleOn());
   const off = !canAct;
   if (a.status === 'connected') return accountRow(id, 'Connected as ' + (a.account || 'your account') + ' ' + MIDDLE_DOT + ' ' + plural(servicePlaylistCount(id), 'playlist', 'playlists'), 'accountDisconnect', 'Disconnect', off);
   if (a.status === 'syncFailed') return accountRow(id, 'Couldn\'t sync. Sign in again to bring your playlists back.', 'accountSignIn', 'Sign in again', off);
   return accountRow(id, off ? 'Not connected. Connecting this service is coming in a later update.' : 'Not connected', 'accountConnect', 'Connect', off);
  }).join('');
 }
 const rows = [];
 const providerHost = hasOp('providerAction');
 if (appleOn()) {
  if (appleConnected()) {
   const count = servicePlaylistCount('apple');
   rows.push(accountRow('apple', 'Connected' + (count ? ' ' + MIDDLE_DOT + ' ' + plural(count, 'playlist', 'playlists') : ''), 'accountDisconnect', 'Disconnect'));
  } else {
   rows.push(accountRow('apple', 'Not connected', 'accountConnect', 'Connect'));
  }
 }
 for (const id of ['spotify', 'soundcloud']) rows.push(accountRow(id, providerHost ? 'Not connected' : 'Not connected. Connecting this service is coming in a later update.', 'accountConnect', 'Connect', !providerHost));
 return rows.join('');
}
export function sectionHtml(id) {
 const st = store.settings;
 switch (id) {
  case 'accounts': return group('Music services', [accountRowsHtml()]) + group('Playlists', [
   seg('syncPlaylists', 'Sync playlists', 'Edits you make in Banana will go back to the service they came from. Syncing arrives in a later update.', [['launch', 'On launch'], ['hourly', 'Every hour'], ['manual', 'Only when I ask']])
  ]);
  case 'playback': return group('Between songs', [
   sw('gapless', 'Gapless playback', 'No silence between tracks, for live albums and DJ mixes.'),
   sw('autoplay', 'Autoplay', 'When the last song in the queue starts, adds similar songs to Up next. SoundCloud links have no autoplay source.'),
   sw('crossfade', 'Crossfade', 'Fades the end of one song into the next.'),
   row('crossfadeSec', 'Crossfade length', '', '<div class="rng"><input type="range" min="1" max="12" step="1" data-set="crossfadeSec" value="' + valueOf('crossfadeSec') + '" aria-labelledby="lbl-crossfadeSec" disabled data-locked="true"><output id="xfOut">' + valueOf('crossfadeSec') + ' s</output></div>', 'off')
  ]) + group('Volume', [
   seg('normalization', 'Volume normalization', 'Evens out loudness using ReplayGain tags.', [['off', 'Off'], ['track', 'Track'], ['album', 'Album']]),
   sw('resume', 'Resume where you left off', 'Opens with the last song paused at the same second.')
  ]);
  case 'audio': return group('Output', [
   pick('outputDevice', 'Output device', '', outputDevices()),
   sw('exclusive', 'Exclusive mode', 'Takes over the device so nothing else changes your audio. Other apps go silent while Banana plays.')
  ]) + group('Format', [
   seg('sampleRate', 'Sample rate', 'Match source plays each file at its own rate, with no resampling.', [['source', 'Match source'], ['44100', '44.1 kHz'], ['48000', '48 kHz'], ['96000', '96 kHz'], ['192000', '192 kHz']]),
   seg('bitDepth', 'Bit depth', '', [['16', '16-bit'], ['24', '24-bit'], ['32f', '32-bit float']]),
   seg('resampler', 'Resampler quality', 'Used only when the file and the device rates differ.', [['fast', 'Fast'], ['balanced', 'Balanced'], ['best', 'Best']])
  ]) + group('Sound', [
   sw('eq', 'Equalizer', 'Ten-band EQ with presets.'),
   pick('eqPreset', 'Preset', '', [['flat', 'Flat'], ['bass', 'Bass boost'], ['treble', 'Treble boost'], ['vocal', 'Vocal'], ['loudness', 'Loudness'], ['late', 'Late night']])
  ]);
  case 'library': {
   const hs = H.settings, scanning = !!(hs && hs.scan && hs.scan.state === 'scanning');
   const demo = hs ? hs.mode === 'demo' : !(Lib.data && Lib.data.demo === false);
   const canRemove = !!hs && hasOp('removeFolder');
   const folders = hs ? hs.folders.map(path => ({path})) : st.folders;
   const formats = 'Banana plays FLAC, ALAC, WAV, AIFF, MP3, AAC and Ogg Vorbis.';
   const addBtn = hs && hasOp('addFolder') ? '<button class="btn ghost" data-act="addFolder"' + (scanning ? ' disabled' : '') + '>Add folder</button>' : '<button class="btn ghost" disabled title="Folder picking arrives with local file support">Add folder</button>';
   const rescanBtn = hs && hasOp('rescan') ? '<button class="btn ghost" data-act="rescan"' + (scanning ? ' disabled' : '') + '>Rescan now</button>' : '<button class="btn ghost" disabled title="Scanning arrives with local file support">Rescan now</button>';
   return '<section class="sgroup" aria-label="Music folders"><h3>Music folders</h3><div class="scard">' + folders.map((f, i) => '<div class="srow folder"><div class="l"><div class="lt ellipsis">' + esc(f.path) + '</div>' + (f.songs != null ? '<div class="ld">' + plural(+f.songs, 'song', 'songs') + '</div>' : '') + '</div>' + (canRemove ? '<button class="btn ghost" data-act="removeFolder" data-index="' + i + '" aria-label="' + esc('Remove ' + f.path) + '"' + (scanning ? ' disabled' : '') + '>Remove</button>' : i === 0 ? '<span class="val">Main</span>' : '') + '</div>').join('') +
    row('addFolder', 'Add a folder', esc((demo ? 'Add a folder to play your own music. ' : '') + formats), addBtn) + '</div></section>' +
    group('Scanning', [
     sw('watchFolders', 'Watch folders for changes', 'Use Rescan now to find new files.'),
     sw('preferEmbedded', 'Prefer embedded artwork', 'Uses the cover inside the file before cover.jpg.'),
     row('rescan', 'Rescan library', hs ? scanLines(hs.scan).map(esc).join('<br>') : st.lastScan ? 'Last scan ' + esc(st.lastScan) : 'Not scanned yet', rescanBtn)
    ]) + appleCardHtml();
  }
  case 'appearance': {
   const z = cleanZoom(valueOf('zoom'));
   const zoom = row('zoom', 'Zoom', 'Preview app size while this panel stays in place.', '<div class="rng zoomctl"><button class="stepbtn" data-act="zoomOut" aria-label="Zoom out"' + (z <= ZOOM.min ? ' disabled' : '') + '>-</button><input type="range" id="zoomRange" min="' + ZOOM.min + '" max="' + ZOOM.max + '" step="' + ZOOM.step + '" data-set="zoom" value="' + z + '" aria-labelledby="lbl-zoom"><output id="zoomOut" for="zoomRange">' + z + '%</output><button class="stepbtn" data-act="zoomIn" aria-label="Zoom in"' + (z >= ZOOM.max ? ' disabled' : '') + '>+</button></div>');
   return group('Look', [
    seg('theme', 'Theme', '', [['dark', 'Dark'], ['light', 'Light'], ['system', 'Match system']]),
    seg('accent', 'Accent color', 'From album art tints buttons with the colors of what is playing.', [['banana', 'Banana yellow'], ['art', 'From album art']]),
    zoom
   ]) + group('Layout and motion', [
   sw('showNowPlaying', 'Show Now playing panel', 'The right panel with the cover and Up next.'),
   sw('reduceMotion', 'Reduce animations', 'Turns off hover lifts, fades and the playing bars animation. Banana also follows your system setting.')
  ]);
  }
  case 'shortcuts': {
   const groups = shortcutGroups(isMacPlatform()).map(g => group(g.title, g.items.map(it => row('sc-' + it.id, it.label, it.desc, keysHtml(it.keys)))));
   return group('Shortcut sheet', [
    row('scSheet', 'Keyboard shortcut sheet', 'Open the full list without leaving what you are doing. Press ? or use this button.', '<button class="btn ghost" data-act="shortcutHelp" aria-keyshortcuts="?">Open shortcut sheet</button>')
   ]) + groups.join('') + group('System', [sw('mediaKeys', 'Use keyboard media keys', 'Play, pause and skip from your keyboard even when Banana is in the background.')]);
  }
  case 'system': return group('Window', [
   sw('openAtStartup', 'Open Banana when Windows starts', ''),
   sw('keepInTray', 'Keep playing in the tray when closed', 'Closing the window leaves the music on.'),
   sw('discord', 'Show what I am playing on Discord', '')
  ]) + group('About', [
   sw('autoUpdate', 'Check for updates automatically', ''),
   row('version', 'Version', '', '<span class="val">Banana ' + esc(APP_VERSION) + '</span>'),
   H.settings && hasOp('clearArtCache') ? row('cache', 'Cache', 'Artwork from your music files. It is read again on the next scan.', '<button class="btn ghost" data-act="clearArtCache"' + (H.settings.scan && H.settings.scan.state === 'scanning' ? ' disabled' : '') + '>Clear cache</button>') : row('cache', 'Cache', 'Artwork and waveforms', '<button class="btn ghost" disabled title="Nothing is cached yet">Clear cache</button>')
  ]);
 }
 return '';
}
export function outputDevices() { const list = [['default', 'System default']]; for (const d of (Lib.data && Lib.data.outputDevices) || []) if (d && d.id) list.push([String(d.id), String(d.name || d.id)]); return list; }
export function renderSettings(focusTab) {
 const d = $('#settings');
 const title = SECTIONS.find(s => s[0] === settingsTab)[1];
 const scroll = d.querySelector('.sbody') ? d.querySelector('.sbody').scrollTop : 0;
 d.innerHTML = '<div class="setwin"><div class="snav"><h2 id="setTitle">Settings</h2><div role="tablist" aria-orientation="vertical" aria-labelledby="setTitle">' + SECTIONS.map(([id, t]) => '<button role="tab" id="tab-' + id + '" data-act="setTab" data-tab="' + id + '" aria-selected="' + (id === settingsTab) + '" aria-controls="setPanel" tabindex="' + (id === settingsTab ? 0 : -1) + '">' + t + '</button>').join('') + '</div><div class="foot">Settings are auto-saved.</div></div>' +
  '<div class="spane"><div class="shead"><h2>' + title + '</h2><button class="circle" data-act="closeSettings" aria-label="Close settings">' + icon('x', 2) + '</button></div><div class="sbody" id="setPanel" role="tabpanel" tabindex="0" aria-labelledby="tab-' + settingsTab + '">' + sectionHtml(settingsTab) + '</div></div></div>';
 if (!focusTab) d.querySelector('.sbody').scrollTop = scroll;
 $$('#settings input[type=range]').forEach(r => r.style.setProperty('--p', ((r.value - r.min) / (r.max - r.min) * 100) + '%'));
 if (focusTab) $('#tab-' + settingsTab).focus();
}
export let settingsOpener = null;
export const isSettingsShortcut = e => !!(e && (e.ctrlKey || e.metaKey) && e.key === ',');
export function openSettings() { const d = $('#settings'); if (d.open) return; if (!openedOnce) { openedOnce = true; settingsTab = 'accounts'; } settingsOpener = document.activeElement; closeMenu(); renderSettings(true); d.showModal(); $('#tab-' + settingsTab).focus(); }
export function closeSettings() { const d = $('#settings'); if (d.open) d.close(); }
/* Re-renders the open dialog and puts focus back on the same control. */
export function refreshSettings() {
 const a = document.activeElement, inside = a && a.closest && a.closest('#settings .sbody');
 const panelFocused = inside && a === inside;
 const sel = !inside ? null : a.dataset.set ? '[data-set="' + CSS.escape(a.dataset.set) + '"]' + (a.dataset.val ? '[data-val="' + CSS.escape(a.dataset.val) + '"]' : '') : a.dataset.act ? '[data-act="' + CSS.escape(a.dataset.act) + '"]' + (a.dataset.index ? '[data-index="' + CSS.escape(a.dataset.index) + '"]' : '') : null;
 renderSettings();
 const target = panelFocused ? $('#setPanel') : sel ? $('#settings .sbody ' + sel) : null;
 if (target && !target.disabled) target.focus({preventScroll: true});
}
// Page settings apply at once and stay in this window; the host's own settings go through setSetting only.
export function setSetting(k, v) {
 if (isLocked(k) || hostOwned(k)) return store.settings;
 if (k === 'zoom') v = cleanZoom(v);
 store.settings[k] = v; save(); flushSave();
 const st = store.settings;
 applySettings();
 return st;
}
// A settings slider: the same single writer as the switches, so a locked key is never written.
export function rangeSetting(t) {
 const k = t.dataset.set; if (t.disabled || isLocked(k) || hostOwned(k)) return;
 const v = +t.value;
 t.style.setProperty('--p', ((v - t.min) / (t.max - t.min) * 100) + '%');
 const out = k === 'zoom' ? $('#zoomOut') : k === 'crossfadeSec' ? $('#xfOut') : null;
 if (k === 'zoom') {
  $('[data-act="zoomOut"]').disabled = v <= ZOOM.min;
  $('[data-act="zoomIn"]').disabled = v >= ZOOM.max;
 }
 if (out) out.textContent = k === 'zoom' ? v + '%' : v + ' s';
 setSetting(k, v);
}
// Appearance zoom steps, clamped to 90-120% in 5% steps; the Settings window refreshes after a button click.
export function nudgeZoom(dir) {
 const cur = cleanZoom(valueOf('zoom')), next = cleanZoom(cur + (dir < 0 ? -ZOOM.step : ZOOM.step));
 if (next === cur || isLocked('zoom')) return false;
 setSetting('zoom', next);
 return true;
}
// The switch shows the host's value; it changes when the host answers with its settings.
export function setHostSetting(k) { if (hostOwned(k) && hasOp('setSetting')) send('setSetting', {key: k, value: !H.settings[k]}); }
export function settingControl(b) {
 const k = b.dataset.set;
 if (b.disabled || isLocked(k)) return;
 if (hostOwned(k)) { setHostSetting(k); return; }
 if (b.getAttribute('role') === 'switch') { const v = !store.settings[k]; b.setAttribute('aria-checked', v); setSetting(k, v); }
 else if (b.getAttribute('role') === 'radio') { const g = b.closest('[role=radiogroup]'); $$('[role=radio]', g).forEach(r => { const on = r === b; r.setAttribute('aria-checked', on); r.tabIndex = on ? 0 : -1; }); setSetting(k, b.dataset.val); }
}
export function bindSettingsDialog() {
$('#settings').addEventListener('click', e => { const d = $('#settings'); if (e.target !== d) return; const r = d.firstElementChild.getBoundingClientRect(); if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) closeSettings(); });
$('#settings').addEventListener('close', () => { if (settingsOpener && document.body.contains(settingsOpener)) settingsOpener.focus(); settingsOpener = null; });
}
export function setSettingsTab(t) { settingsTab = t; }
// Opens at a tab other than the first-open default (Add music folders opens Library), even when Settings was never open.
export function openSettingsAt(t) { settingsTab = t; openedOnce = true; openSettings(); }
