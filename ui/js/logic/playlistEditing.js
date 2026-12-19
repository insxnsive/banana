/* Pure model for local playlist editing: remove, move, duplicate, description, cover palette and folders.
   No page state lives here; the controller in playlistEditing.js saves and redraws. */
import {fallbackCover, parseColor} from './color.js';

export const PLAYLIST_TITLE_MAX = 100;
export const PLAYLIST_DESC_MAX = 400;
export const FOLDER_TITLE_MAX = 60;
export const FOLDER_MAX = 100;
export const COVER_KINDS = [
  {id: 'blank', label: 'Classic'},
  {id: 'sunset', label: 'Sunset'},
  {id: 'orb', label: 'Orb'},
  {id: 'bands', label: 'Bands'},
  {id: 'slope', label: 'Slope'},
  {id: 'arch', label: 'Arch'}
];
const KIND_IDS = new Set(COVER_KINDS.map(k => k.id));
const HEX = /^#[0-9a-f]{6}$/i;
const UNSAFE_KEYS = new Set(['__proto__', 'constructor', 'prototype']);

export function cleanPlaylistTitle(value) {
  return String(value ?? '').replace(/\s+/g, ' ').trim().slice(0, PLAYLIST_TITLE_MAX);
}
export function cleanFolderTitle(value) {
  return String(value ?? '').replace(/\s+/g, ' ').trim().slice(0, FOLDER_TITLE_MAX);
}
export function cleanPlaylistDescription(value) {
  return String(value ?? '').replace(/\r\n?/g, '\n').replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/g, '').slice(0, PLAYLIST_DESC_MAX).trim();
}

export function colorToHex(value, fallback = '#2A2620') {
  if (typeof value === 'string' && HEX.test(value.trim())) return value.trim().toLowerCase();
  const rgb = parseColor(value);
  if (!rgb) return fallback;
  return '#' + rgb.map(v => Math.max(0, Math.min(255, Math.round(v))).toString(16).padStart(2, '0')).join('');
}
export function coverColorsForEditor(cover) {
  const clean = cleanPlaylistCover(cover, ['blank', '#2A2620', '#3A352C', '#4A4438']);
  return {kind: clean[0], colors: clean.slice(1, 5)};
}
/* A cover is one of the supplied SVG palettes plus up to four colours. Legacy fallback covers use hsl(); they convert to
   hex when the editor opens and are saved as hex only after an edit. */
export function cleanPlaylistCover(raw, fallback) {
  const base = Array.isArray(fallback) ? fallback : ['blank', '#2A2620', '#3A352C', '#4A4438'];
  const kind = Array.isArray(raw) && KIND_IDS.has(raw[0]) ? raw[0] : (KIND_IDS.has(base[0]) ? base[0] : 'blank');
  const pick = i => colorToHex(raw && raw[i], colorToHex(base[i], i === 4 ? '#4A4438' : '#2A2620'));
  const c1 = pick(1), c2 = pick(2), c3 = pick(3);
  const c4 = raw && raw[4] !== undefined ? colorToHex(raw[4], c3) : (base[4] !== undefined ? colorToHex(base[4], c3) : c3);
  return [kind, c1, c2, c3, c4];
}
export function autoPlaylistCover(title) {
  return cleanPlaylistCover(fallbackCover(title || 'playlist'));
}

export function duplicatePlaylistTitle(title, existingTitles) {
  const base = cleanPlaylistTitle(title) || 'Untitled playlist';
  const names = new Set((Array.isArray(existingTitles) ? existingTitles : []).map(t => cleanPlaylistTitle(t).toLowerCase()));
  for (let n = 1; n < 100000; n++) {
    const suffix = ' copy' + (n > 1 ? ' ' + n : '');
    const candidate = base.slice(0, Math.max(1, PLAYLIST_TITLE_MAX - suffix.length)) + suffix;
    if (!names.has(candidate.toLowerCase())) return candidate;
  }
  return base;
}
export function uniquePlaylistId(existingIds, prefix = 'local.pl.', now = Date.now()) {
  const have = existingIds instanceof Set ? existingIds : new Set(Array.isArray(existingIds) ? existingIds : []);
  const base = prefix + Number(now).toString(36);
  if (!have.has(base)) return base;
  for (let n = 2; n < 100000; n++) if (!have.has(base + '-' + n)) return base + '-' + n;
  return base;
}
export function duplicatePlaylistRecord(p, existingTitles, existingIds, now = Date.now()) {
  const copy = {
    ...p,
    id: uniquePlaylistId(existingIds, 'local.pl.', now),
    title: duplicatePlaylistTitle(p.title, existingTitles),
    source: 'banana',
    songIds: Array.isArray(p.songIds) ? p.songIds.slice() : [],
    cover: Array.isArray(p.cover) ? p.cover.slice() : p.cover
  };
  delete copy.mine;
  delete copy.local;
  return copy;
}

export function cleanPlaylistFolders(raw) {
  const out = [], seen = new Set();
  if (!Array.isArray(raw)) return out;
  for (const f of raw) {
    if (!f || typeof f !== 'object' || Array.isArray(f)) continue;
    const id = typeof f.id === 'string' && f.id.length > 0 && f.id.length <= 80 && !UNSAFE_KEYS.has(f.id) ? f.id : null;
    const title = cleanFolderTitle(f.title);
    if (!id || !title || seen.has(id)) continue;
    seen.add(id);
    out.push({id, title, collapsed: f.collapsed === true});
    if (out.length >= FOLDER_MAX) break;
  }
  return out;
}
export function uniqueFolderId(existingFolders, now = Date.now()) {
  const have = new Set((Array.isArray(existingFolders) ? existingFolders : []).map(f => f && f.id));
  const base = 'folder.' + Number(now).toString(36);
  if (!have.has(base)) return base;
  for (let n = 2; n < 100000; n++) if (!have.has(base + '-' + n)) return base + '-' + n;
  return base;
}

export function removePlaylistSongAt(ids, index) {
  if (!Array.isArray(ids) || !Number.isInteger(index) || index < 0 || index >= ids.length) return null;
  const out = ids.slice();
  out.splice(index, 1);
  return out;
}
export function insertPlaylistSongAt(ids, index, id) {
  if (!Array.isArray(ids) || typeof id !== 'string' || !id) return null;
  const out = ids.slice();
  const at = Math.min(Math.max(0, Number.isInteger(index) ? index : out.length), out.length);
  out.splice(at, 0, id);
  return out;
}
export function movePlaylistSong(ids, from, to) {
  if (!Array.isArray(ids) || !Number.isInteger(from) || !Number.isInteger(to)) return null;
  if (from < 0 || from >= ids.length || to < 0 || to >= ids.length || from === to) return null;
  const out = ids.slice();
  const [moved] = out.splice(from, 1);
  out.splice(to, 0, moved);
  return out;
}
