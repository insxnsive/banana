import {applyAccent} from '../appearance.js';
import {live} from '../host.js';
import {keyOk, reasonShort, reasonText} from '../logic/availability.js';
import {fmt} from '../logic/util.js';
import {motionReduced, whenMotionReduced} from '../motion.js';
import {sleepButtonLabel, sleepStatus} from '../sleepTimer.js';
import {SONIC_TIMING, createSonicMode, isSonicTrack} from '../sonicMode.js';
import {curFixButtons, renderBar} from './bar.js';
import {bigCoverArt, coverInSidebar, flyCover, foldPanelCover, rectOf, rememberCover, renderSideCover, slideBar} from './cover.js';
import {captureSongTransitionPlaces, resumeSongTransitionPlaces, runSongTransitionPlaces, settleSongTransitions, takeSongDirection} from './songTransition.js';
import {S, album, albumTitle, artistName, curSong, song, store} from '../state.js';
import {artHtml, artKey, songCover} from '../ui/art.js';
import {$, $$, esc} from '../ui/dom.js';
import {MARK, icon} from '../ui/icons.js';
import {appleCreditKey, artistLinkHtml} from '../ui/links.js';
import {cancelWithin} from '../views/sidebarMotion.js';
import {refreshSettings} from '../views/settings.js';
import {logoLabel, scCredit, scLogo, workLink} from '../soundcloud.js';
import {autoplayNotice, isAutoplayPick} from '../radio.js';
import {syncSling} from '../slingshot.js';

let sonicBrand = null;
let sonicMode = null;

function syncSonicBrand(track) {
 sonicMode?.set(S.playing && isSonicTrack(track && {title: track.title, album: albumTitle(track)}));
}

export function mountSonicBrand() {
 if (sonicMode) return;
 const brand = $('.bn-brand');
 if (!brand?.querySelector('.bn-brand__layer')) return;
 sonicBrand = brand;
 sonicMode = createSonicMode(sonicBrand, {reducedMotion: motionReduced});
 // The blue copy uses the ring spin alone. Keep the normal equalizer on the original mark.
 const blueMark = $('.bn-brand__layer--blue .bn-brand__mark', sonicBrand);
 blueMark.classList.remove('bn-np', 'bn-np--m', 'is-playing', 'brand-mark');
 syncSonicBrand(curSong());
}

function cancelSonicSpins() {
 for (const rect of $$('.bn-brand__layer--blue rect', sonicBrand)) {
  for (const animation of rect.getAnimations()) animation.cancel();
 }
}

whenMotionReduced(() => {
 if (!sonicMode) return;
 // Settle any dash in flight. A queued color change will now use the reduced-motion fade.
 for (const part of $$('.bn-brand__layer, .bn-streak', sonicBrand)) {
  for (const animation of part.getAnimations()) {
   if (animation.effect.getTiming().duration === SONIC_TIMING.dashMs) animation.finish();
  }
 }
 cancelSonicSpins();
});

export function unmountSonicBrand() {
 if (!sonicMode) return;
 sonicMode.destroy();
 cancelSonicSpins();
 const base = $('.bn-brand__layer', sonicBrand);
 const blue = $('.bn-brand__layer--blue', sonicBrand);
 for (const layer of [base, blue]) {
  layer.style.removeProperty('opacity');
  layer.style.removeProperty('clip-path');
 }
 sonicMode = null;
 sonicBrand = null;
}

/* ---------- Now playing panel and player bar ---------- */
// Up next shows up to 25 songs whether the big cover sits beside it or lives in the sidebar; the list scrolls inside the rail.
export const UP_NEXT_CAP = 25;
export const UP_NEXT = UP_NEXT_CAP, UP_NEXT_EXPANDED = UP_NEXT_CAP;

/* Whether the Now playing panel is on screen: the setting is on and the window is wide enough (responsive.css hides the panel
   at this width). A hidden panel still draws, but its cover asks for no high-resolution form; it asks once the panel shows. */
export const NP_NARROW = '(max-width:1180px)';
const mqNarrow = typeof matchMedia === 'function' ? matchMedia(NP_NARROW) : null;
export const npShown = () => store.settings.showNowPlaying !== false && !(mqNarrow && mqNarrow.matches);
let lastShown = null;
/* The panel was shown or hidden (the setting or the window width): it is drawn again, so its cover can ask now. */
export function syncNPShown() { if (lastNPKey && npShown() !== lastShown) onPlayerChange(); }
if (mqNarrow && typeof mqNarrow.addEventListener === 'function') mqNarrow.addEventListener('change', () => syncNPShown());

/* An unavailable Up next row keeps a short visible label and carries the full instruction in its tooltip and
   screen-reader text, so a narrow row never trims the explanation to a guess. */
function upWarn(r) {
 const full = reasonText(r), short = reasonShort(r);
 if (short === full) return '<span class="ar warn ellipsis db">' + esc(full) + '</span>';
 return '<span class="ar warn ellipsis db" title="' + esc(full) + '"><span aria-hidden="true">' + esc(short) + '</span><span class="sr">' + esc(full) + '</span></span>';
}

/* Sleep timer button: clock icon at rest; active timer shows its remaining time or End of track. main.js calls
   updateSleepButton on state and second changes so the button updates in place without rebuilding the panel or losing focus. */
export function sleepButtonHtml() {
 const st = sleepStatus(), label = sleepButtonLabel(st);
 return '<button class="iconbtn sleepbtn' + (st.active ? ' sleepon' : '') + '" data-act="sleepMenu" aria-label="' + esc(label) + '" aria-haspopup="menu" aria-expanded="false" title="' + esc(label) + '">' + (st.active ? '<span class="sleepleft">' + esc(st.buttonText) + '</span>' : icon('clock')) + '</button>';
}
export function updateSleepButton() {
 const np = $('#np');
 const b = np && typeof np.querySelector === 'function' ? np.querySelector('.sleepbtn') : null;
 const target = b || $('#np .sleepbtn');
 if (!target) return;
 const st = sleepStatus(), label = sleepButtonLabel(st);
 if (target.classList) target.classList.toggle('sleepon', st.active);
 target.setAttribute('aria-label', label); target.setAttribute('title', label);
 target.innerHTML = st.active ? '<span class="sleepleft">' + esc(st.buttonText) + '</span>' : icon('clock');
}
/* Up next arrows follow the core's group rules: a row may swap with its neighbour only inside the same zone (Play next
   picks, one collection source, or the Add to queue tail). Demo entries carry no zone and reorder freely. */
function upMoveOk(list, index, step) {
 const j = index + step;
 if (index < 0 || index >= list.length || j < 0 || j >= list.length) return false;
 const a = list[index], b = list[j];
 return !a || !b || !a.zone || !b.zone || a.zone === b.zone;
}

function upRowHtml(e, i, list) {
 const u = song(e.song); if (!u) return '';
 const dk = keyOk(e.key) ? ' data-key="' + esc(e.key) + '"' : ' disabled';
 const title = esc(u.title);
 const upOff = upMoveOk(list, i, -1) ? '' : ' aria-disabled="true"';
 const downOff = upMoveOk(list, i, 1) ? '' : ' aria-disabled="true"';
 const more = keyOk(e.key) ? '<button class="iconbtn" data-act="rowMore" data-key="' + esc(e.key) + '"' + (e.unavailable ? ' data-unavailable="true"' : '') + ' aria-haspopup="menu" aria-expanded="false" aria-label="More options for ' + title + '">' + icon('more') + '</button>' : '';
 const auto = isAutoplayPick(e.key) ? '<span class="autotag" title="Added by autoplay">Autoplay</span>' : '';
 return '<div class="uprow' + (u.sc ? ' sc' : '') + (auto ? ' autoplay' : '') + '" role="listitem" data-song="' + esc(e.song) + '"><button class="upbtn" data-act="jump"' + dk + ' aria-label="Play ' + title + ' by ' + esc(artistName(u)) + ' now">' + artHtml(songCover(e.song)) + '<span class="tx"><span class="tl db">' + title + '</span>' + (e.unavailable && !u.sc ? '' : '<span class="ar ellipsis db">' + esc(artistName(u)) + (!e.unavailable ? ' ' + auto : '') + '</span>') + (e.unavailable ? upWarn(e.unavailable) + auto : '') + '</span></button>' + (u.sc ? scLogo(workLink(u), logoLabel(u), 'sclogo-row') : '') + (e.unavailable ? '<button class="mini" data-act="skipU"' + dk + '>Skip</button><button class="mini" data-act="retryU"' + dk + '>Retry</button>' : u.sc && !u.durationMs ? '' : '<span class="tm">' + fmt(u.durationMs) + '</span>') + more + '<span class="upacts"><button class="upact" data-act="moveUp"' + dk + upOff + ' aria-label="Move ' + title + ' up in Up next" title="Move up">' + icon('up', 2.2) + '</button><button class="upact" data-act="moveDown"' + dk + downOff + ' aria-label="Move ' + title + ' down in Up next" title="Move down">' + icon('down', 2.2) + '</button><button class="upact" data-act="removeQ"' + dk + ' aria-label="Remove ' + title + ' from Up next" title="Remove from queue">' + icon('x', 2.2) + '</button></span></div>';
}

/* Confirming Clear closes the dialog and empties Up next, so its Clear button disappears in the next redraw. The panel's
   hide button is the stable next stop; the flag covers the dialog button being the active element when the snapshot lands. */
let focusHideAfterClear = false;
export function focusHideOnQueueClear() { focusHideAfterClear = true; }

/* Replacing the panel markup drops the clicked queue button. Put focus back on the moved row's same control, or on the
   row that took the removed row's place; an emptied queue falls back to the panel's hide button. */
function restoreUpRowFocus(np, spec) {
 const find = sel => typeof np.querySelector === 'function' ? np.querySelector(sel) : null;
 const key = typeof spec.key === 'string' && /^\d+$/.test(spec.key) ? spec.key : null;
 let target = key && spec.act !== 'removeQ' ? find('[data-act="' + spec.act + '"][data-key="' + key + '"]') : null;
 if (!target && spec.act === 'removeQ') {
  const rows = typeof np.querySelectorAll === 'function' ? np.querySelectorAll('[data-act="removeQ"]') : [];
  if (rows.length) target = rows[Math.min(spec.row, rows.length - 1)];
 }
 if (!target) target = find('[data-act="hideNP"]');
 if (target && typeof target.focus === 'function') target.focus({preventScroll: true});
}

export function renderNP() {
 const np = $('#np'), s = curSong(), side = coverInSidebar();
 const head = '<div class="nphead"><h2>Now playing</h2><button class="iconbtn" data-act="hideNP" aria-label="Hide Now playing panel">' + icon('right', 2) + '</button><button class="iconbtn" data-act="songInfo" aria-label="Song info and credits" title="Song info and credits"' + (s ? '' : ' disabled') + '>' + icon('info') + '</button>' + sleepButtonHtml() + '</div>';
 let body;
 if (!s) body = '<div class="bigart art blank npblank">' + MARK + '</div><div class="nptitle"><div><h3>Nothing playing</h3><div class="sub">' + (S.locked && live ? 'Sign in to play your music.' : 'Pick a song to start listening.') + '</div></div></div>';
 else {
  const al = album(s.albumId);
  // A SoundCloud item credits its uploader and links the logo and the original page. It has no
  // artist or album page and no like: it is not part of the library. The panel has no heart at all: the play bar's heart is
  // the one like button for the current song (it is always on screen and never moves).
  // With the big cover in the sidebar the panel drops its own cover: title, artist and album sit at the
  // top and Up next takes the freed space.
  body = (side ? '' : bigCoverArt(s, 'bigart', npShown())) + '<div class="nptitle"><div class="ellipsis"><h3 class="ellipsis">' + esc(s.title) + '</h3><div class="sub ellipsis">' + artistLinkHtml(s) + (albumTitle(s) ? ' · ' + (al ? '<button class="textlink" data-act="go" data-route="album" data-id="' + esc(al.id) + '">' + esc(al.title) + '</button>' : esc(albumTitle(s))) : '') + '</div></div></div>';
  if (s.sc) body += scCredit(s);
  if (S.cur && S.cur.unavailable) body += '<div class="npwarn"><span class="warn" role="status">' + esc(reasonText(S.cur.unavailable)) + '</span>' + curFixButtons() + '</div>';
 }

 const up = S.up.slice(0, UP_NEXT_CAP);
 const notice = autoplayNotice();
 const list = up.length ? up.map((e, i) => upRowHtml(e, i, S.up)).join('') : '<div class="upempty">' + (notice ? esc(notice) : 'Nothing queued. Songs you play next show up here.') + '</div>';
 cancelWithin(np);
 const active = typeof document !== 'undefined' ? document.activeElement : null;
 let focusSpec = null;
 if (active && typeof np.contains === 'function' && np.contains(active) && active.dataset) {
  const act = active.dataset.act;
  if (act === 'removeQ' || act === 'moveUp' || act === 'moveDown' || act === 'clearQ') {
   const row = typeof active.closest === 'function' ? active.closest('.uprow') : null;
   const siblings = row && row.parentNode && row.parentNode.children ? row.parentNode.children : [];
   focusSpec = {act, key: active.dataset.key, row: Math.max(0, Array.prototype.indexOf.call(siblings, row))};
  }
 }
 np.innerHTML = head + body + '<div class="rule"></div><div class="uphead"><h2 id="uph">Up next</h2>' + (S.up.length ? '<button class="linkbtn" data-act="clearQ">Clear</button>' : '') + '</div><div class="uplist" role="list" aria-labelledby="uph" tabindex="-1">' + list + '</div>';
 if (focusHideAfterClear) {
  focusHideAfterClear = false;
  const hide = typeof np.querySelector === 'function' ? np.querySelector('[data-act="hideNP"]') : null;
  if (hide && typeof hide.focus === 'function') hide.focus({preventScroll: true});
 } else if (focusSpec) restoreUpRowFocus(np, focusSpec);
 if (np.classList) np.classList.toggle('cover-side', side);
}
export function markPlaying() {
 const id = S.cur && S.cur.song;
 $$('[data-song]').forEach(el => { const on = el.dataset.song === id; el.classList.toggle('playing', on); });
 // The brand mark bounces while audio plays; a song row mark only bounces while its row is the current song
 // and audio plays. Paused or stopped removes is-playing everywhere, so the supplied CSS shows the still mark.
 $$('.bn-np').forEach(m => {
  const row = typeof m.closest === 'function' ? m.closest('tr[data-song]') : null;
  m.classList.toggle('is-playing', !!(S.playing && (!row || row.classList.contains('playing'))));
 });
}
export let lastNPKey = '', lastApple = false, lastShownSong = null, lastShownEntryKey = null;
/* A SoundCloud playlist entry keeps one queue id while the widget moves between sounds. The sound link is
   its identity whenever the queue supplies one, so a title or uploader refresh for the same sound is not a
   song change. A single track's own link identifies it; only a playlist sound with no usable link falls back
   to the refreshed credit. */
function transitionSongKey(s) {
 if (!s) return null;
 if (!s.sc) return s.id;
 const sound = s.sc.sound || (s.sc.link && !/\/sets\//.test(s.sc.link) ? s.sc.link : '');
 if (sound) return s.id + '|sound|' + sound;
 return s.id + '|credit|' + s.title + '|' + s.artistName;
}
/* `opts.repaintOnly` marks a redraw that is not playback (a cover or artist credit arriving for a song already shown): it
   leaves a pending Previous or Next hint for the playback change it belongs to, unless the song on screen did change. */
export function onPlayerChange(opts = {}) {
 const s = curSong(), side = coverInSidebar(), shown = npShown();
 lastShown = shown;
 syncSonicBrand(s);
 const songId = transitionSongKey(s), prevSongId = lastShownSong;
 const changed = !!(prevSongId && songId && prevSongId !== songId);
 // The pending direction is consumed on every playback change so a Prev that only restarted the same song never leaks
 // into a later auto-advance. Without an action or host hint, only the old queue entry itself back at the
 // front of the new queue means Previous; a repeated song under another entry key stays Next.
 const direction = opts.repaintOnly && !changed ? null : takeSongDirection(lastShownEntryKey, S.up && S.up[0] ? S.up[0].key : null);
 const reduced = changed && motionReduced();
 let capture = null;
 if (changed) {
  // Snapshot the on-screen covers before any redraw, including a half-finished fast skip, then drop old ghosts.
  if (!reduced) capture = captureSongTransitionPlaces();
  settleSongTransitions();
 } else if (!songId) settleSongTransitions();
 // A SoundCloud playlist renames its entry as the widget moves to the next sound.
 const key = JSON.stringify([shown, s && s.sc ? [s.title, s.artistName, s.albumName, s.sc.sound, s.art] : 0, s && s.apple ? [s.title, s.artistName, s.albumName, artKey(s.art), appleCreditKey(s)] : 0, S.up.map(e => { const u = song(e.song); return u && u.sc ? u.title + '|' + u.artistName + '|' + u.art : u && u.apple ? 'a|' + artKey(u.art) : 0; }), S.cur && S.cur.key, S.cur && S.cur.song, S.cur && S.cur.unavailable, S.cur && S.cur.unavailable && S.canNext, S.up.map(e => e.key + (e.unavailable ? '!' + e.unavailable : '') + (isAutoplayPick(e.key) ? '*' : '')), S.locked, side, autoplayNotice()]);
 if (key !== lastNPKey) { lastNPKey = key; renderNP(); }
 // Local-only settings lock while an Apple Music song plays: an open Settings window follows the song.
 const appleNow = !!(s && s.apple);
 if (appleNow !== lastApple) { lastApple = appleNow; if ($('#settings').open) refreshSettings(); }
 renderBar(); markPlaying(); applyAccent(); renderSideCover();
 if (changed && !reduced) runSongTransitionPlaces({capture, direction, songId});
 else if (!changed && songId) resumeSongTransitionPlaces(songId);
 lastShownSong = songId;
 lastShownEntryKey = S.cur ? S.cur.key : null;
 document.title = s ? s.title + ' · ' + artistName(s) : 'Banana';
}
export function resetNPKey() { lastNPKey = ''; }

/* Moves the big cover between the Now playing view and the bottom of the sidebar. The layer flies
   from the box it is leaving to the box it is entering; with Reduce animations on it swaps at once. */
export function toggleCoverInSidebar(open, opts = {}) {
 const s = curSong();
 const was = coverInSidebar();
 const next = open === undefined ? !was : !!open;
 if (next === was) return was;
 if (next && !s) { renderSideCover(); return false; }
 // Moving the cover is instant: stop running song animations and drop every old-cover copy before measuring.
 settleSongTransitions();
 const from = rectOf($(next ? '#barNow .barcover' : '#sideCover'));
 // The panel's own cover is measured before the redraw drops it, so it can fold away instead of vanishing.
 const panelCover = next ? rectOf($('#np .bigart')) : null;
 rememberCover(next);
 resetNPKey();
 onPlayerChange();
 foldPanelCover(next, s, panelCover);
 const dest = $(next ? '#sideCover' : '#barNow .barcover');
 const to = rectOf(dest);
 const reveal = () => { if (dest && dest.classList) dest.classList.remove('cover-arriving'); };
 if (dest && dest.classList) dest.classList.add('cover-arriving');
 slideBar(next ? 1 : -1);
 flyCover(from, s, to, reveal, next);
 syncSling();
 if (opts.focus) { const arrow = $(next ? '#sideCover .coverarrow' : '#barNow .coverarrow'); if (arrow && arrow.focus) arrow.focus({preventScroll: true}); }
 return next;
}
