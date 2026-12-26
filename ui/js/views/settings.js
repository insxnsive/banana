import {clearAddonNotices, clearUninstallConfirm} from '../addons.js';
import {blockList, untilWords} from '../dontRecommend.js';
import {appleLocks, appleOn} from '../apple.js';
import {applySettings} from '../appearance.js';
import {hasOp, live, send} from '../host.js';
import {MIDDLE_DOT} from '../logic/playlists.js';
import {ALWAYS_ON_NOTE, BIT_DEPTHS, GAPLESS_NOTE, DISCORD_CHOICES, ENGINE_LOCKS, LATER_NOTE, RESAMPLERS, SAMPLE_RATES, scanLines} from '../logic/settingsModel.js';
import {APPLE_EQ_RISK, CROSSFADE_ADDON_NOTE, CROSSFADE_MAX, CROSSFADE_MIN, CROSSFADE_NOTES, DEFAULT_BAND_HZ, EQ_MAX, EQ_PRESETS, NEXT_SONG_KEYS, NEXT_SONG_NOTE, NORMALIZATION, SOUND_KEYS, bandLabel, bandSteps, bandWords, crossfadeText, gainText, gainWords, loudnessLine, soundLock, soundMessage, soundValue} from '../logic/sound.js';
import {RECENT_SONGS} from '../logic/recentSongs.js';
import {clamp, plural} from '../logic/util.js';
import {ZOOM, cleanZoom} from '../shellZoom.js';
import {addonSong, H, HOST_KEYS, PLAY_FROM, curSong, flushSave, save, store} from '../state.js';
import {activeTheme} from '../themes.js';
import {$, $$, esc} from '../ui/dom.js';
import {icon} from '../ui/icons.js';
import {closeMenu, seatMenu} from '../ui/menu.js';
import {integrationsHtml, resetDiscordPreview} from './integrations.js';
import {accountsHtml} from './settingsAccounts.js';
import {askHtml, barsIcon, bindKit, focusOpts, focusQuiet, btnHtml, card, chevronHtml, dropHtml, flashDone, ic, isDone, listOpen, lockHtml, logo, row as kitRow, segHtml, setAsking, setListOpen, sliderHtml, switchHtml} from './settingsKit.js';
import {appearanceHtml, shortcutsHtml, systemHtml} from './settingsPages.js';

/* ---------- Settings ---------- */
export const SECTIONS = [
 ['accounts', 'Accounts'], ['playback', 'Playback'], ['audio', 'Audio quality'], ['library', 'Library'], ['appearance', 'Appearance'], ['shortcuts', 'Shortcuts'], ['integrations', 'Integrations'], ['system', 'System']
];
export const SECTION_ICONS = {accounts: 'user-round', playback: 'circle-play', audio: 'audio-lines', library: 'library', appearance: 'palette', shortcuts: 'keyboard', integrations: 'blocks', system: 'monitor'};
export let settingsTab = 'playback';
let openedOnce = false;
// A host that owns settings makes keepInTray and mediaKeys live and keeps the other three off for now.
// An older host takes none of them, so each shows what the app really does and cannot be changed.
export const LOCKED = {keepInTray: true, mediaKeys: true, openAtStartup: false, discord: false, autoUpdate: false};
export const LOCK_NOTE = 'Not adjustable in demo.';
export const UNAVAILABLE_NOTE = 'Not available on this PC.';
const own = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
// The artwork choice is the host's. A host that does not send it (an older one) or no host at all (the demo) keeps the cover
// inside the file first, and the control says so instead of pretending to change it.
const artworkLock = () => H.settings && typeof H.settings.preferEmbedded === 'boolean' ? null : {value: true, note: ALWAYS_ON_NOTE};
/* The equalizer and loudness normalization belong to the host, which plays the audio and saves the choices. The equalizer is
   locked while a streaming song is current that it does not reach: SoundCloud, an add-on with its own player, and Apple Music
   when the listener said no to it. Normalization counts for
   the next song from the PC and crossfade for every change of songs, so they stay open then. All are locked in the demo, which plays no sound, but for crossfade when SoundCloud songs can use it. Each lock says why;
   a locked control still shows the saved choice, and nothing is sent while it is locked. */
const soundOf = () => (H.settings && H.settings.sound) || null;
const streamingNow = () => { const s = curSong(); return s && s.apple ? 'apple' : s && s.sc ? 'soundCloud' : addonSong(s) ? 'addon' : null; };
export function soundLockOf(k) {
 const sound = soundOf(), next = NEXT_SONG_KEYS.includes(k);
 // The answer about Apple Music can be changed whatever plays.
 const free = next || k === 'appleEq', fade = k === 'crossfade' || k === 'crossfadeSec';
 const lock = free ? soundLock(sound && {...sound, lock: null, available: fade ? sound.fades : sound.available}, null, live) : soundLock(sound, streamingNow(), live);
 // A host that plays sound but does not send the crossfade choice cannot fade, so those two rows stay locked off.
 if (!lock && fade && sound && sound.crossfade === null) return {value: soundValue(sound, k), note: k === 'crossfade' ? LATER_NOTE : ''};
 if (!lock) return null;
 // The preset and the bands sit under the equalizer switch, which already says why.
 const note = lock.reason === 'older' ? LATER_NOTE : lock.note;
 if (fade) return crossfadeLock(k, lock);
 return {value: soundValue(soundOf(), k), note: k === 'eq' || k === 'normalization' ? note : ''};
}
/* The note a row adds while a streaming song plays, for a choice that counts from the next song from the PC. Crossfade says
   for itself which songs it is for, and only an add-on's own player leaves it out. */
function nextSongNote(k) {
 const streaming = soundOf()?.lock || streamingNow();
 if (!NEXT_SONG_KEYS.includes(k) || !streaming || (k !== 'gapless' && lockOf(k))) return '';
 if (k === 'crossfade') return streaming === 'addon' ? CROSSFADE_ADDON_NOTE : '';
 return k === 'crossfadeSec' ? '' : NEXT_SONG_NOTE;
}
/* Crossfade says its own reason. The length row is not locked while the switch is off; it is just not needed yet. */
function crossfadeLock(k, lock) {
 const note = lock.reason === 'older' ? LATER_NOTE : CROSSFADE_NOTES[lock.reason] || '';
 return {value: soundValue(soundOf(), k), note: k === 'crossfade' ? note : ''};
}
/* Exclusive mode, rate, bit depth and resampler: the host's, for local files. They can be changed only when the host sends
   them (an older host keeps them locked as "coming later"), not while an Apple Music or SoundCloud song is current (that audio
   never passes through Banana), and bit depth only in exclusive mode, because in shared mode the Windows mixer decides it. */
export const QUALITY_KEYS = ['exclusive', 'sampleRate', 'bitDepth', 'resampler'];
export const SOUNDCLOUD_LOCK_NOTE = 'Not used for SoundCloud.';
export const SHARED_DEPTH_NOTE = 'Exclusive mode only.';
const qualityOf = () => (H.settings?.audioOutput?.quality && hasOp('setSetting')) ? H.settings.audioOutput.quality : null;
function qualityLock(k, q) {
 const apple = appleLocks(k);
 if (apple) return {value: q[k], note: apple};
 if (streamingNow() === 'soundCloud') return {value: q[k], note: SOUNDCLOUD_LOCK_NOTE};
 if (k === 'bitDepth' && !q.exclusive) return {value: q[k], note: SHARED_DEPTH_NOTE};
 return null;
}
/* The choices about the Discord card are the host's. They are locked with the Discord switch, which says why; while it is only
   off they show the saved choices and cannot be changed. */
const discordLock = k => H.settings?.discordCard && !isLocked('discord') ? null : {value: H.settings?.discordCard?.[DISCORD_CHOICES[k][0]] ?? DISCORD_CHOICES[k][1][0], note: ''};
export const lockOf = k => {
 if (k === 'theme') { const t = activeTheme(); return t && {value: t.light ? 'light' : 'dark', note: 'The color theme decides this.'}; }
 if (own(DISCORD_CHOICES, k)) return discordLock(k);
 if (SOUND_KEYS.includes(k)) return soundLockOf(k);
 if (QUALITY_KEYS.includes(k) && qualityOf()) return qualityLock(k, qualityOf());
 // The output device applies to every source, so it is never locked while the host offers it.
 if (k === 'outputDevice' && H.settings?.audioOutput && hasOp('setSetting')) return null;
 // While an Apple Music song is current, the local-only settings are locked for it and say why.
 const apple = appleLocks(k);
 if (apple) return {value: own(ENGINE_LOCKS, k) ? ENGINE_LOCKS[k].value : store.settings[k], note: apple};
 if (k === 'sampleRate' && H.settings?.audioOutput) return {value: 'source', note: 'Manual rates coming later.'};
 if (k === 'preferEmbedded') return artworkLock();
 if (k === 'watchFolders') return typeof H.settings?.watchFolders === 'boolean' ? null : {value: false, note: UNAVAILABLE_NOTE};
 if (k === 'discord') {
  if (Array.isArray(H.settings?.locked) && H.settings.locked.includes('discord')) return {value: false, note: 'Not available in this build.'};
  return typeof H.settings?.discord === 'boolean' ? null : {value: false, note: UNAVAILABLE_NOTE};
 }
 if (own(ENGINE_LOCKS, k)) return ENGINE_LOCKS[k];
 if (k === 'resume' && live && (H.settings?.mode !== 'local' || typeof H.settings.resume !== 'boolean')) return {value: false, note: LATER_NOTE};
 if (!own(LOCKED, k)) return null;
 if (H.settings) {
  if (!HOST_KEYS.includes(k)) return {value: false, note: LATER_NOTE};
  // The host lists a key it cannot change on this PC; an older host does not send the startup state at all.
  const cannot = (Array.isArray(H.settings.locked) && H.settings.locked.includes(k)) || ((k === 'openAtStartup' || k === 'autoUpdate') && typeof H.settings[k] !== 'boolean');
  return cannot ? {value: false, note: UNAVAILABLE_NOTE} : null;
 }
 return {value: LOCKED[k], note: LOCK_NOTE};
};
export const isLocked = k => lockOf(k) !== null;
export const hostOwned = k => !!H.settings && HOST_KEYS.includes(k);
// What a control shows: the fixed truth when locked, the host's value for host-owned keys, else the saved one.
export const valueOf = k => { const lock = lockOf(k); return lock ? lock.value : own(DISCORD_CHOICES, k) ? H.settings.discordCard[DISCORD_CHOICES[k][0]] : k === 'outputDevice' ? H.settings.audioOutput.selected : QUALITY_KEYS.includes(k) && qualityOf() ? qualityOf()[k] : SOUND_KEYS.includes(k) ? soundValue(soundOf(), k) : hostOwned(k) ? H.settings[k] : store.settings[k]; };
const describe = (k, desc) => [desc, lockOf(k)?.note, nextSongNote(k)].filter(Boolean).join(' ');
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
const NORMALIZATION_NOTE = 'Track evens out every song; Album keeps each album\'s dynamics.';
const appleEqShown = () => appleOn() && !!soundOf()?.appleEq;
/* ---------- Playback, Audio quality and Library in the new design (docs/settings-rules.md) ---------- */
/* An info mark with how a setting works and, while it can't change, why. Nothing when there is nothing to say. */
// While Apple Music plays, the Apple mark already says why; the info mark doesn't say it again.
const infoMark = (k, text = '') => { const note = lockOf(k)?.note; const words = [text, note === NOT_APPLE.text && streamingNow() === 'apple' ? '' : note].filter(Boolean).join(' '); return words ? {kind: 'info', text: words} : null; };
const FOLDER_MARK = {kind: 'folder', text: NEXT_SONG_NOTE};
const NOT_APPLE = {kind: {logo: 'apple', slash: true}, text: 'Not used for Apple Music.'};
const NOT_SOUNDCLOUD = {kind: {logo: 'soundcloud', slash: true}, text: 'Not used for SoundCloud songs.'};
const RECENT_MARK = {kind: {logos: ['appleMusic', 'soundcloud', 'spotify']}, text: 'For songs from Apple Music, SoundCloud and Spotify. Shown on Home under Jump back in.'};
const hasDesc = marks => marks.filter(Boolean).length > 0;
/* A row with a switch: icon, name, marks, switch. */
function switchRow(k, lead, name, marks = [], before = '', o = {}) {
 const shown = marks.filter(Boolean);
 return kitRow({k, lead, name, marks: shown, line: o.line, control: before + switchHtml(k, {on: !!valueOf(k), desc: hasDesc(shown), locked: isLocked(k), disabled: o.disabled, label: o.label})});
}
function segRow(k, lead, name, marks, options, o = {}) {
 const shown = marks.filter(Boolean);
 return kitRow({k, lead, name, nameHtml: o.nameHtml, marks: shown, control: segHtml(k, options, {value: valueOf(k), desc: hasDesc(shown), locked: isLocked(k), disabled: o.disabled})});
}
function playbackHtml() {
 const fade = !!valueOf('crossfade');
 const sec = valueOf('crossfadeSec');
 const secLocked = isLocked('crossfadeSec');
 // Gapless never changes: a lock, and the reason in its mark.
 const gapless = isLocked('gapless') && valueOf('gapless') === true
  ? kitRow({k: 'gapless', lead: 'list-music', name: 'Gapless playback', marks: [nextSongNote('gapless') ? FOLDER_MARK : null, {kind: 'info', text: GAPLESS_NOTE}].filter(Boolean), control: lockHtml()})
  : switchRow('gapless', 'list-music', 'Gapless playback', [nextSongNote('gapless') ? FOLDER_MARK : null, infoMark('gapless', GAPLESS_NOTE)]);
 const slider = fade ? sliderHtml('crossfadeSec', {min: CROSSFADE_MIN, max: CROSSFADE_MAX, value: sec, label: 'Crossfade length', out: 'xfOut', text: sec + ' s', locked: secLocked}) : '';
 const crossNote = [crossfadeText(appleOn()), nextSongNote('crossfade')].filter(Boolean).join(' ');
 const list = blockList();
 const blocked = list.map((e, i) => {
  const name = e.kind === 'song' ? e.title : e.artist;
  const what = e.kind === 'artist' ? 'Artist' : e.artist ? 'Song by ' + e.artist : 'Song';
  return kitRow({k: 'block-' + i, lead: 'noPick', name, line: what + ' ' + MIDDLE_DOT + ' ' + untilWords(e), control: btnHtml('unblock', 'Recommend again', 'undo', {data: {index: i, id: e.id}})});
 });
 const recent = RECENT_SONGS.on ? kitRow({k: 'keepRecent', lead: 'clock', name: 'Remember recently played', marks: [RECENT_MARK], control:
  askHtml('clearRecent', 'Clear recently played', 'Clear', 'trash-2', {}, {disabled: !store.recent.length}) + switchHtml('keepRecent', {on: !!valueOf('keepRecent'), label: 'Remember songs from Apple Music, SoundCloud and Spotify', desc: true, locked: isLocked('keepRecent')})}) : '';
 // Where the loudness of the song playing comes from is only said while the setting can apply to it.
 const loud = isLocked('normalization') || nextSongNote('normalization') ? '' : loudnessLine(soundOf());
 const lyricsSend = 'Sends the title, artist, album and length of each song you play, and of the next one, to LRCLIB (lrclib.net).' + (appleOn() ? ' While you\'re signed in to Apple Music, Apple is asked about its songs that LRCLIB has no lyrics for.' : '');
 return card('Between songs', [
  gapless,
  switchRow('autoplay', 'infinity', 'Autoplay', [infoMark('autoplay', 'Adds similar songs when Up next runs out.')]),
  switchRow('crossfade', 'blend', 'Crossfade', [infoMark('crossfade', crossNote)], slider),
  switchRow('resume', 'history', 'Resume where you left off', [FOLDER_MARK, lockOf('resume') ? {kind: 'info', text: lockOf('resume').note} : null])
 ]) + card('Don\'t recommend', [
  segRow('blockFor', 'noPick', 'Don\'t recommend for', [infoMark('blockFor', 'Only for new choices.')], [
   {v: '1w', text: '1 wk', name: '1 week'}, {v: '1m', text: '1 mo', name: '1 month'}, {v: '3m', text: '3 mo', name: '3 months'}, {v: 'forever', icon: 'infinity', name: 'Until I undo'}]),
  switchRow('blockSimilar', 'copy-minus', 'Fewer similar songs', [infoMark('blockSimilar', 'Also picks fewer songs by these artists, and in the same genre for songs on this PC.')]),
  ...blocked,
  recent
 ]) + card('Volume and lyrics', [
  segRow('normalization', 'volume-2', 'Volume normalization', [nextSongNote('normalization') ? FOLDER_MARK : null, infoMark('normalization', NORMALIZATION_NOTE + (loud ? ' ' + loud : ''))], [
   {v: 'off', icon: 'noPick', name: 'Off'}, {v: 'track', icon: 'music', name: 'Track'}, {v: 'album', icon: 'album', name: 'Album'}]),
  switchRow('onlineLyrics', 'lyrics', 'Find lyrics online', [{kind: 'send', text: lyricsSend}, lockOf('onlineLyrics') ? {kind: 'info', text: lockOf('onlineLyrics').note} : null])
 ]);
}
const RATE_NAMES = {source: 'Match source', 44100: '44.1 kHz', 48000: '48 kHz', 96000: '96 kHz', 192000: '192 kHz'};
const DEPTH_NAMES = {source: 'Match source', 16: '16-bit', 24: '24-bit', '32f': '32-bit float'};
/* What the format choices come to, beside the arrow: "Match source", or the choices that aren't, joined. */
export function formatSummary(rate, depth) {
 const parts = [rate && rate !== 'source' ? RATE_NAMES[rate] : '', depth && depth !== 'source' ? DEPTH_NAMES[depth] : ''].filter(Boolean);
 return parts.length ? parts.join(', ') : 'Match source';
}
/* The format of the song from the PC playing now, as the Local playback format row's mark says it. */
export function formatLine() {
 const audio = H.settings?.audioOutput;
 if (!audio) return '';
 const p = audio.path;
 if (!p) return 'Play a local file to see its format.';
 const exclusive = p.mode === 'exclusive';
 const parts = ['Source ' + kHz(p.sourceRate) + (p.sourceBits ? ' ' + p.sourceBits + '-bit' : '') + ', output stream ' + kHz(p.streamRate) +
  (exclusive ? (p.streamFloat ? ' 32-bit float' : p.streamBits ? ' ' + p.streamBits + '-bit' : '') : '') + '.'];
 parts.push(p.sourceRate === p.streamRate ? 'No resampling by Banana.' : 'Resampled by Banana.');
 if (exclusive) {
  parts.push('Exclusive mode.');
  const why = notBitPerfect(p, H.settings);
  parts.push(why.length ? 'Not bit-perfect because ' + joinWords(why) + '.' : 'Bit-perfect.');
 } else {
  parts.push('Shared mode: Windows mixes this stream with other apps and may convert it.');
  if (p.exclusiveRefused) parts.push('Exclusive mode is on, but ' + REFUSAL_TEXT[p.exclusiveRefused] + ', so Banana is playing in shared mode.');
 }
 if (audio.switchFailed) parts.push('Could not switch output. Playback is still on the previous device.');
 else if (p.usedSystemFallback === true) parts.push('Using the system default because the selected device is unavailable.');
 return parts.join(' ');
}
export const FORMAT_LIST = 'fmt';
function eqBandsHtml() {
 const sound = soundOf(), off = isLocked('eqBands'), values = valueOf('eqBands'), hz = sound ? sound.bands : DEFAULT_BAND_HZ;
 const cols = hz.map((f, i) => '<div class="eqband"><output id="eqo-' + i + '" for="eqb-' + i + '">' + gainText(values[i]) + '</output><input type="range" class="eqrange" id="eqb-' + i + '" min="-' + EQ_MAX + '" max="' + EQ_MAX + '" step="1" value="' + values[i] + '" data-set="eqBands" data-band="' + i + '" aria-label="' + bandWords(f) + '" aria-valuetext="' + gainWords(values[i]) + '"' + (off ? ' disabled data-locked="true"' : '') + '><label class="hz" for="eqb-' + i + '">' + bandLabel(f) + '</label></div>').join('');
 return '<div class="keqb' + (off ? ' off' : '') + '" role="group" aria-label="Bands">' + cols + '</div>';
}
function audioHtml() {
 const apple = streamingNow() === 'apple';
 const q = qualityOf();
 const rate = valueOf('sampleRate'), depth = valueOf('bitDepth');
 const open = listOpen(FORMAT_LIST);
 const devices = outputDevices().map(([v, label]) => ({v, label}));
 const deviceMarks = [infoMark('outputDevice')].filter(Boolean);
 const formatMarks = [apple ? NOT_APPLE : null, {kind: 'info', text: formatLine() || 'Play a local file to see its format.'}];
 const subs = open ? '<div class="ksub">' + [
  segRow('sampleRate', null, 'Sample rate', [infoMark('sampleRate', q ? 'Fixed rates resample.' : '')], [
   {v: 'source', icon: 'equal', name: 'Match source'}, {v: '44100', text: '44.1', name: '44.1 kHz'}, {v: '48000', text: '48', name: '48 kHz'}, {v: '96000', text: '96', name: '96 kHz'}, {v: '192000', text: '192', name: '192 kHz'}],
   {nameHtml: 'Sample rate <span class="kunit">kHz</span>'}),
  segRow('bitDepth', null, 'Bit depth', [infoMark('bitDepth')], [
   {v: 'source', icon: 'equal', name: 'Match source'}, {v: '16', text: '16', name: '16-bit'}, {v: '24', text: '24', name: '24-bit'}, {v: '32f', text: '32f', name: '32-bit float'}],
   {nameHtml: 'Bit depth <span class="kunit">bit</span>'}),
  segRow('resampler', null, 'Resampler quality', [infoMark('resampler', 'Used when file and device rates differ.')], [
   {v: 'fast', html: barsIcon(1), name: 'Fast'}, {v: 'balanced', html: barsIcon(2), name: 'Balanced'}, {v: 'best', html: barsIcon(3), name: 'Best'}])
 ].join('') + '</div>' : '';
 const eqOn = !!valueOf('eq');
 const preset = eqOn ? dropHtml('eqPreset', EQ_PRESETS.map(([v, label]) => ({v, label})), {value: valueOf('eqPreset'), cls: 'w150', label: 'Preset', locked: isLocked('eqPreset')}) : '';
 return card('Output', [
  kitRow({k: 'outputDevice', lead: 'speaker', name: 'Output device', marks: deviceMarks, line: outputNote(), status: true, control: dropHtml('outputDevice', devices, {value: valueOf('outputDevice') ?? '', cls: 'w200', desc: hasDesc(deviceMarks), locked: isLocked('outputDevice')})}),
  switchRow('exclusive', 'headphones', 'Exclusive mode', [apple ? NOT_APPLE : null, infoMark('exclusive', q ? EXCLUSIVE_NOTE : '')]),
  kitRow({k: 'outputPath', lead: 'file-music', name: 'Local playback format', marks: formatMarks, control: '<span class="kval">' + esc(formatSummary(rate, depth)) + '</span>' + chevronHtml(FORMAT_LIST, 'Show format choices')}),
  subs
 ]) + card('Sound', [
  switchRow('eq', 'sliders-vertical', 'Equalizer', [NOT_SOUNDCLOUD, lockOf('eq')?.note ? {kind: 'info', text: lockOf('eq').note} : null], preset),
  eqOn ? eqBandsHtml() : '',
  appleEqShown() ? kitRow({k: 'appleEq', leadHtml: '<span class="klead">' + logo('appleMusic') + '</span>', name: 'Equalizer for Apple Music', marks: [{kind: 'risk', text: APPLE_EQ_RISK}], control: switchHtml('appleEq', {on: !!valueOf('appleEq'), desc: true, locked: isLocked('appleEq')})}) : ''
 ]);
}
/* A scan that just finished shows the check on Rescan now for a moment. */
let lastScan = null;
function libraryHtml() {
 const st = store.settings, hs = H.settings, scanning = !!(hs && hs.scan && hs.scan.state === 'scanning');
 if (lastScan === 'scanning' && hs?.scan && !scanning && hs.scan.state !== 'failed') flashDone('rescan', refreshSettings);
 lastScan = hs?.scan?.state || null;
 const canRemove = !!hs && hasOp('removeFolder');
 const folders = hs ? hs.folders.map(path => ({path, gone: !!hs.missing?.includes(path)})) : st.folders;
 const gone = 'Not found. Its songs stay in your library until it is back.';
 const rows = folders.map((f, i) => kitRow({k: 'folder-' + i, lead: 'folder', name: f.path, marks: f.gone ? [{kind: 'risk', text: gone}] : [],
  line: f.gone ? gone : f.songs != null ? plural(+f.songs, 'song', 'songs') : '',
  control: canRemove ? askHtml('removeFolder', 'Remove from Banana', 'Remove', 'folder-minus', {index: i, path: f.path}, {disabled: scanning}) : i === 0 ? '<span class="kval">Main</span>' : ''}));
 const canAdd = !!hs && hasOp('addFolder'), canScan = !!hs && hasOp('rescan');
 const formats = 'FLAC, ALAC, WAV, AIFF, MP3, AAC, Ogg Vorbis and Opus.';
 const lines = hs ? scanLines(hs.scan) : [st.lastScan ? 'Last scan ' + st.lastScan : 'Not scanned yet'];
 // "{n} songs" beside the button; scanning says so there instead, and skipped files and problems go on the second line.
 const songs = hs?.scan && hs.scan.state !== 'scanning' && hs.scan.state !== 'failed' ? plural(+hs.scan.songs || 0, 'song', 'songs') : scanning ? lines[0] : '';
 const second = hs?.scan && hs.scan.state !== 'scanning' && hs.scan.state !== 'failed' ? lines.slice(1) : songs ? [] : lines;
 const rescan = btnHtml('rescan', isDone('rescan') ? 'Done' : 'Rescan now', 'refresh-cw', {state: scanning ? 'working' : isDone('rescan') ? 'done' : null, disabled: !canScan});
 return card('Music folders', [
  ...rows,
  kitRow({k: 'addFolder', lead: 'file-music', name: 'Add a folder', marks: [{kind: 'info', text: formats + (canAdd ? '' : ' Folder picking arrives with local file support.')}], control: btnHtml('addFolder', 'Add folder', 'folder-plus', {disabled: !canAdd || scanning})})
 ]) + card('Scanning', [
  switchRow('watchFolders', 'eye', 'Watch folders for changes', [infoMark('watchFolders')]),
  switchRow('preferEmbedded', 'image', 'Prefer embedded artwork', [infoMark('preferEmbedded', 'Used before cover.jpg; changing this rescans your library.')]),
  kitRow({k: 'rescan', lead: 'library', name: 'Rescan library', marks: canScan ? [] : [{kind: 'info', text: 'Scanning arrives with local file support.'}], lineHtml: second.map(esc).join('<br>'), status: true, control: (songs ? '<span class="kval">' + esc(songs) + '</span>' : '') + rescan})
 ]);
}
export function sectionHtml(id) {
 const st = store.settings;
 switch (id) {
  case 'accounts': return accountsHtml();
  case 'playback': return playbackHtml();
  case 'audio': return audioHtml();
  case 'library': return libraryHtml();
  case 'appearance': return appearanceHtml();
  case 'shortcuts': return shortcutsHtml();
  case 'integrations': return integrationsHtml();
  case 'system': return systemHtml();
 }
 return '';
}
const WEB_PLAYERS = {appleMusic: 'Apple Music', soundcloud: 'SoundCloud'};
/* What the Output device row says: where the sound goes when the chosen device cannot be used. */
export function outputNote() {
 const audio = H.settings?.audioOutput;
 if (!audio) return '';
 if (audio.selected && !audio.devices.some(d => d.id === audio.selected)) return 'The saved device is not connected, so Banana plays on the Windows default.';
 const names = audio.webFallback.map(k => WEB_PLAYERS[k]);
 if (!names.length) return '';
 return joinWords(names) + (names.length > 1 ? ' cannot use this device and play' : ' cannot use this device and plays') + ' on the Windows default. Another program may be holding it.';
}
export function outputDevices() {
 const audio = H.settings?.audioOutput;
 const list = [[audio ? '' : 'default', 'System default']];
 for (const d of audio?.devices || []) {
  list.push([d.id, d.name + (d.systemDefault ? ' (system default)' : '')]);
 }
 if (audio?.selected && !list.some(([id]) => id === audio.selected)) {
  list.push([audio.selected, 'Saved device unavailable']);
 }
 return list;
}
export const EXCLUSIVE_NOTE = 'Takes the output device for local files; other apps go silent until paused.';
/* Why Windows did not give exclusive mode, as the path line says it. */
export const REFUSAL_TEXT = {
 notAllowed: 'Windows does not let apps take this device. Turn on "Allow applications to take exclusive control" in the device\'s Sound properties to use it',
 inUse: 'another app is using the device in exclusive mode',
 noFormat: 'the device took none of the formats Banana offered',
 failed: 'the device did not open in exclusive mode',
 unsupported: 'this system has no exclusive mode'
};
const kHz = r => r / 1000 + ' kHz';
/* Why the samples the device receives are not the file's own, from what the host reports: the stream, the volume and the sound
   choices. Empty when nothing changes them. Only asked about an exclusive stream: in shared mode the Windows mixer decides. */
export function notBitPerfect(p, settings) {
 const why = [];
 if (p.sourceRate !== p.streamRate) why.push('the file is resampled');
 // A mono file is copied to every channel; a wider file keeps only the first channels of the stream.
 if (p.sourceChannels && p.streamChannels && p.sourceChannels !== p.streamChannels) why.push('the file has ' + p.sourceChannels + (p.sourceChannels === 1 ? ' channel' : ' channels') + ' and the stream ' + p.streamChannels);
 if (!p.sourceBits) why.push('the file has no fixed bit depth');
 else if (p.streamFloat ? p.sourceBits > 24 : !p.streamBits || p.streamBits < p.sourceBits) why.push('the stream has fewer bits than the file');
 if (settings.muted || settings.volume < 100) why.push('the volume is below 100%');
 const s = settings.sound;
 if (s && s.eqOn && s.steps.some(x => x !== 0)) why.push('the equalizer is on');
 if (s && s.normalization !== 'off') why.push('volume normalization is on');
 // A crossfade changes the samples of both songs while they overlap, so the claim cannot hold with it on.
 if (s && s.crossfade === true) why.push('crossfade is on');
 return why;
}
const joinWords = list => list.length < 2 ? list.join('') : list.slice(0, -1).join(', ') + ' and ' + list[list.length - 1];
export function renderSettings(focusTab) {
 const d = $('#settings');
 const title = SECTIONS.find(s => s[0] === settingsTab)[1];
 const scroll = d.querySelector('.sbody') ? d.querySelector('.sbody').scrollTop : 0;
 // A menu opened over Settings lives inside the dialog; the redraw below would delete it.
 const menu = $('#menu'), seated = !!menu && typeof d.contains === 'function' && d.contains(menu) && typeof d.removeChild === 'function';
 if (seated) d.removeChild(menu);
 d.innerHTML = '<div class="setwin"><div class="snav"><h2 id="setTitle">Settings</h2><div role="tablist" aria-orientation="vertical" aria-labelledby="setTitle">' + SECTIONS.map(([id, t]) => '<button role="tab" id="tab-' + id + '" data-act="setTab" data-tab="' + id + '" aria-selected="' + (id === settingsTab) + '" aria-controls="setPanel" tabindex="' + (id === settingsTab ? 0 : -1) + '">' + ic(SECTION_ICONS[id]) + t + '</button>').join('') + '</div></div>' +
  '<div class="spane"><div class="shead"><h2>' + title + '</h2><button class="circle" data-act="closeSettings" aria-label="Close settings" data-tip>' + icon('x', 2) + '</button></div><div class="sbody" id="setPanel" role="tabpanel" tabindex="0" aria-labelledby="tab-' + settingsTab + '">' + sectionHtml(settingsTab) + '</div></div></div>';
 if (seated) seatMenu(menu);
 if (!focusTab) d.querySelector('.sbody').scrollTop = scroll;
 $$('#settings input[type=range]:not(.eqrange)').forEach(r => r.style.setProperty('--p', ((r.value - r.min) / (r.max - r.min) * 100) + '%'));
 if (focusTab) focusQuiet($('#tab-' + settingsTab));
}
export let settingsOpener = null;
export const isSettingsShortcut = e => !!(e && (e.ctrlKey || e.metaKey) && e.key === ',');
export function openSettings() { const d = $('#settings'); if (d.open) return; setListOpen(FORMAT_LIST, false); if (!openedOnce) { openedOnce = true; settingsTab = 'accounts'; } resetDiscordPreview(); settingsOpener = document.activeElement; if ((settingsTab === 'audio' || settingsTab === 'accounts') && hasOp('requestSettings')) send('requestSettings'); closeMenu(); renderSettings(true); d.showModal(); focusQuiet($('#tab-' + settingsTab)); }
export function closeSettings() { setAsking(null); clearUninstallConfirm(); clearAddonNotices(); const d = $('#settings'); if (d.open) d.close(); }
/* Re-renders the open dialog and puts focus back on the same control. */
// A reply can arrive even before the first input event. Keep the native range
// alive until the last pointer or adjustment key is released.
const rangeHolds = new Set();
let rangeDirty = false;
export function holdRange(id) { rangeHolds.add(id); }
export function releaseRange(id) {
 if (id === undefined) rangeHolds.clear();
 else rangeHolds.delete(id);
 if (rangeHolds.size || !rangeDirty) return;
 rangeDirty = false;
 if ($('#settings').open) refreshSettings();
}
// Soloist has one button in one place, which opens its guide or its menu.
const SOLOIST_ACTS = ['solSetup', 'solMenu'];
export function refreshSettings() {
 if (rangeHolds.size) { rangeDirty = true; return; }
 if (bandHeld) { holdRefresh(); return; }
 const a = document.activeElement, inside = a && a.closest && a.closest('#settings .sbody');
 const panelFocused = inside && a === inside;
 const tabFocused = !!a && a === $('#tab-' + settingsTab);
 const closeFocused = a?.dataset?.act === 'closeSettings';
 const kit = !inside ? null : a.dataset.drop ? '[data-drop="' + CSS.escape(a.dataset.drop) + '"]' : a.dataset.ask ? '[data-ask="' + CSS.escape(a.dataset.ask) + '"]' : a.dataset.list ? '[data-list="' + CSS.escape(a.dataset.list) + '"]' : a.classList?.contains('kmark') ? '.kmark[aria-label="' + CSS.escape(a.getAttribute('aria-label') || '') + '"]' : null;
 // Marks and links carry no key: their words or their address find them again.
 const sel = !inside || panelFocused ? null : kit ? kit : a.dataset.set ? '[data-set="' + CSS.escape(a.dataset.set) + '"]' + (a.dataset.val ? '[data-val="' + CSS.escape(a.dataset.val) + '"]' : '') + (a.dataset.band ? '[data-band="' + CSS.escape(a.dataset.band) + '"]' : '') : a.dataset.act ? '[data-act="' + CSS.escape(a.dataset.act) + '"]' + (a.dataset.val ? '[data-val="' + CSS.escape(a.dataset.val) + '"]' : '') + (a.dataset.index ? '[data-index="' + CSS.escape(a.dataset.index) + '"]' : '') + (a.dataset.addon ? '[data-addon="' + CSS.escape(a.dataset.addon) + '"]' : '') + (a.dataset.gid ? '[data-gid="' + CSS.escape(a.dataset.gid) + '"]' : '') : a.dataset.addonRow ? '[data-addon-row="' + CSS.escape(a.dataset.addonRow) + '"]' : a.getAttribute('aria-label') ? '[aria-label="' + CSS.escape(a.getAttribute('aria-label')) + '"]' : a.getAttribute('href') ? 'a[href="' + CSS.escape(a.getAttribute('href')) + '"]' : null;
 renderSettings();
 // In the theme gallery a pressed button gives way to the next one of its theme, or to the list it opened. A removed theme
 // that the gallery doesn't list loses its row, so the list takes the keyboard.
 const gone = inside && a.dataset.gid ? '[aria-label="Theme gallery"]' : null;
 const next = !inside ? null : a.dataset.gid ? '[data-gid="' + CSS.escape(a.dataset.gid) + '"]' : a.dataset.act === 'retryThemeGallery' ? '[aria-label="Theme gallery"]' : SOLOIST_ACTS.includes(a.dataset.act) ? SOLOIST_ACTS.map(act => '[data-act="' + act + '"]').join(',#settings .sbody ') : null;
 const target = tabFocused ? $('#tab-' + settingsTab) : closeFocused ? $('#settings [data-act="closeSettings"]') : panelFocused ? $('#setPanel') : sel ? $('#settings .sbody ' + sel) || (next && $('#settings .sbody ' + next)) || (gone && $('#settings .sbody ' + gone)) : null;
 if (target && !target.disabled) target.focus(focusOpts({preventScroll: true}));
 // A control that is gone hands focus to the panel, so it never drops out to the page.
 else if (inside) $('#setPanel')?.focus(focusOpts({preventScroll: true}));
}
// Page settings apply at once and stay in this window; the host's own settings go through setSetting only.
export function setSetting(k, v) {
 if (SOUND_KEYS.includes(k)) { soundSetting(k, v); return store.settings; }
 // The Discord card is the host's too: one choice goes out, and the answer redraws the window.
 if (own(DISCORD_CHOICES, k)) {
  const [name, values] = DISCORD_CHOICES[k];
  if (values.includes(v) && !isLocked(k)) send('setSetting', {key: 'discordCard', value: {[name]: v}});
  return store.settings;
 }
 // The output choices go to the host, which answers with its settings; the page keeps no copy of them.
 if (QUALITY_KEYS.includes(k) && qualityOf()) {
  const ok = k === 'exclusive' ? typeof v === 'boolean' : (k === 'sampleRate' ? SAMPLE_RATES : k === 'bitDepth' ? BIT_DEPTHS : RESAMPLERS).includes(v);
  if (ok && !isLocked(k)) send('setSetting', {key: k, value: v});
  return store.settings;
 }
 if (isLocked(k) || hostOwned(k)) return store.settings;
 if (k === 'outputDevice') {
  if (outputDevices().some(([id]) => id === v)) send('setSetting', {key: k, value: v});
  return store.settings;
 }
 if (k === 'zoom') v = cleanZoom(v);
 if (k === 'playFrom' && !PLAY_FROM.includes(v)) return store.settings;
 store.settings[k] = v;
 if (k === 'resume' && !v) store.resume = null;
 save(); flushSave();
 const st = store.settings;
 applySettings();
 // The Theme row is locked while a color theme is on.
 if (k === 'themePack' && $('#settings').open) refreshSettings();
 return st;
}
/* The sound controls send a message and wait for the host's answer, which redraws the window. Nothing is sent while the
   control is locked, and the page keeps no copy of the choice. */
export function soundSetting(k, v) {
 if (isLocked(k) || !hasOp('setSound')) return false;
 const m = soundMessage(k, v);
 if (!m) return false;
 send('setSound', m);
 return true;
}
function soundControl(b) {
 const k = b.dataset.set;
 if (k === 'eq') soundSetting('eq', !valueOf('eq'));
 else if (k === 'crossfade') soundSetting('crossfade', !valueOf('crossfade'));
 else if (k === 'appleEq') soundSetting('appleEq', !valueOf('appleEq'));
 else if (b.dataset.val !== undefined) soundSetting(k, b.dataset.val);
}
/* A band slider sends the whole curve, at most once every BAND_GAP_MS while it moves and once more when it stops, so the
   host hears every stopping point. The window is not redrawn under the pointer while a slider is held. */
export const BAND_GAP_MS = 40;
let bandDraft = null, bandTimer = 0, bandQueued = false, bandHeld = false, bandStale = false;
export const eqDragging = () => bandHeld;
/* The host sent its settings while a band was held. The window is redrawn from them once the band is let go. */
export function holdRefresh() { bandStale = true; }
function sendBands() {
 bandTimer = 0;
 if (!bandQueued || !bandDraft) return;
 bandQueued = false;
 soundSetting('eqBands', bandDraft);
 bandTimer = setTimeout(sendBands, BAND_GAP_MS);
}
export function bandInput(t) {
 const i = +t.dataset.band;
 if (t.disabled || isLocked('eqBands') || !Number.isInteger(i) || i < 0 || i >= bandSteps(soundOf()).length) return;
 if (!bandHeld || !bandDraft) bandDraft = bandSteps(soundOf());
 bandHeld = true;
 bandDraft[i] = clamp(Math.round(+t.value), -EQ_MAX, EQ_MAX);
 const out = $('#eqo-' + i);
 if (out) out.textContent = gainText(bandDraft[i]);
 t.setAttribute('aria-valuetext', gainWords(bandDraft[i]));
 bandQueued = true;
 if (!bandTimer) sendBands();
}
export function bandEnd() {
 if (!bandHeld) return;
 clearTimeout(bandTimer); bandTimer = 0;
 const last = bandQueued ? bandDraft : null, stale = bandStale;
 // Let go first, so an answer that comes back at once is drawn instead of held.
 bandHeld = false; bandStale = false; bandQueued = false; bandDraft = null;
 const sent = last ? soundSetting('eqBands', last) : false;
 // With nothing more to send, no answer is coming: draw the one that was held back.
 if (stale && !sent) refreshSettings();
}
// A settings slider: the same single writer as the switches, so a locked key is never written.
export function rangeSetting(t) {
 if (t.dataset.set === 'eqBands') { bandInput(t); return; }
 const k = t.dataset.set; if (t.disabled || isLocked(k) || hostOwned(k)) return;
 const v = +t.value;
 t.style.setProperty('--p', ((v - t.min) / (t.max - t.min) * 100) + '%');
 if (k === 'crossfadeSec') { const o = $('#xfOut'); if (o) o.textContent = v + ' s'; soundSetting(k, v); return; }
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
 if (SOUND_KEYS.includes(k)) { soundControl(b); return; }
 if (own(DISCORD_CHOICES, k) || QUALITY_KEYS.includes(k) && qualityOf()) { setSetting(k, b.getAttribute('role') === 'switch' ? !valueOf(k) : b.dataset.val); return; }
 if (hostOwned(k)) { setHostSetting(k); return; }
 if (b.getAttribute('role') === 'switch') { const v = !store.settings[k]; b.setAttribute('aria-checked', v); setSetting(k, v); }
 else if (b.getAttribute('role') === 'radio') { const g = b.closest('[role=radiogroup]'); $$('[role=radio]', g).forEach(r => { const on = r === b; r.setAttribute('aria-checked', on); r.tabIndex = on ? 0 : -1; }); setSetting(k, b.dataset.val); }
}
/* A pick in one of the window's dropdowns: the same writers as a press on a choice. */
export function chooseSetting(k, v) {
 if (isLocked(k)) return;
 if (SOUND_KEYS.includes(k)) { soundSetting(k, v); return; }
 if (own(DISCORD_CHOICES, k) || QUALITY_KEYS.includes(k) || k === 'outputDevice') { setSetting(k, v); return; }
 if (hostOwned(k)) return;
 setSetting(k, v);
 refreshSettings();
}
export function bindSettingsDialog() {
 const dialog = $('#settings');
 bindKit(dialog, {redraw: refreshSettings, choose: chooseSetting, alone: id => id.startsWith('keys-')});
 const slider = e => e.target.matches('input[type=range][data-set]:enabled');
 dialog.addEventListener('pointerdown', e => {
  if (e.button === 0 && slider(e)) holdRange(e.pointerId);
 }, true);
 for (const type of ['pointerup', 'pointercancel']) document.addEventListener(type, e => releaseRange(e.pointerId), true);
 dialog.addEventListener('keydown', e => {
  if (slider(e) && /^(Arrow(Up|Down|Left|Right)|PageUp|PageDown|Home|End)$/.test(e.key)) holdRange(e.key);
 }, true);
 document.addEventListener('keyup', e => releaseRange(e.key), true);
 window.addEventListener?.('blur', () => { bandEnd(); releaseRange(); });
$('#settings').addEventListener('click', e => { const d = $('#settings'); if (e.target !== d) return; const r = d.firstElementChild.getBoundingClientRect(); if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) closeSettings(); });
$('#settings').addEventListener('close', () => { setAsking(null); bandEnd(); releaseRange(); clearUninstallConfirm(); clearAddonNotices(); if (settingsOpener && document.body.contains(settingsOpener)) settingsOpener.focus(); settingsOpener = null; });
}
export function setSettingsTab(t) { if (t !== settingsTab) { setAsking(null); clearUninstallConfirm(); clearAddonNotices(); if (t === 'integrations') resetDiscordPreview(); } settingsTab = t; if ((t === 'audio' || t === 'accounts' || t === 'integrations') && hasOp('requestSettings')) send('requestSettings'); }
// Opens at a tab other than the first-open default (Add music folders opens Library), even when Settings was never open.
export function openSettingsAt(t) { settingsTab = t; openedOnce = true; openSettings(); }
