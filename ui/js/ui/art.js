import {artPath} from '../logic/clean.js';
import {fallbackCover, parseColor} from '../logic/color.js';
import {album, song, store} from '../state.js';
import {$$, esc} from './dom.js';
import {motionReduced} from '../motion.js';

/* ---------- Cover art ---------- */
export function coverSvg(c, opts = {}) {
 const [kind, ra, rb, rd, re] = c || ['blank', '#2A2620', '#3A352C', '#4A4438'];
 /* Colour slots come from the host: only a parsable colour reaches the SVG text. */
 const col = v => typeof v === 'string' && parseColor(v) ? v : '#2A2620';
 const a = col(ra), b = col(rb), d = col(rd), e = col(re || rd);
 const par = opts.stretch ? 'none' : 'xMidYMid slice';
 let body;
 switch (kind) {
  case 'sunset': body = '<rect width="100" height="100" fill="' + a + '"/><circle cx="62" cy="36" r="22" fill="' + b + '"/><path d="M0 100V73l30-17 32 21 38-19v42z" fill="' + d + '"/>'; break;
  case 'arch': body = '<rect width="100" height="100" fill="' + a + '"/><path d="M27 100V54a23 23 0 0 1 46 0v46z" fill="' + b + '"/><circle cx="50" cy="56" r="9.5" fill="' + d + '"/>'; break;
  case 'bands': body = '<rect width="100" height="100" fill="' + a + '"/><rect y="38" width="100" height="24" fill="' + b + '"/><rect y="62" width="100" height="8" fill="' + d + '"/><rect y="70" width="100" height="30" fill="' + (e || d) + '"/>'; break;
  case 'orb': body = '<rect width="100" height="100" fill="' + a + '"/><circle cx="30" cy="82" r="46" fill="' + b + '"/><circle cx="74" cy="24" r="10" fill="' + d + '"/>'; break;
  case 'slope': body = '<rect width="100" height="100" fill="' + a + '"/><path d="M0 100 100 32v68z" fill="' + b + '"/><circle cx="33" cy="33" r="15" fill="' + d + '"/>'; break;
  case 'scene': body = '<defs><linearGradient id="g' + opts.uid + '" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="' + a + '"/><stop offset="1" stop-color="' + d + '"/></linearGradient></defs><rect width="100" height="100" fill="url(#g' + opts.uid + ')"/><ellipse cx="50" cy="42" rx="20" ry="20" fill="' + b + '" opacity=".92"/><path d="M12 100C22 76 78 74 88 100z" fill="' + d + '"/>'; break;
  case 'avatar': body = '<rect width="100" height="100" fill="' + a + '"/><circle cx="50" cy="40" r="20" fill="' + b + '"/><ellipse cx="50" cy="100" rx="35" ry="30" fill="' + d + '"/>'; break;
  default: body = '<rect width="100" height="100" fill="' + a + '"/><circle cx="50" cy="50" r="26" fill="' + b + '"/><circle cx="50" cy="50" r="7" fill="' + d + '"/>';
 }
 return '<svg viewBox="0 0 100 100" preserveAspectRatio="' + par + '" aria-hidden="true">' + body + '</svg>';
}
/* The cover of an album from your files. */
export const fileCover = a => ({cover: a.cover, art: a.art, local: true});
export function songCover(id) { const s = song(id); if (!s) return {cover: fallbackCover(id)}; const a = album(s.albumId); if (a) return fileCover(a); const c = {cover: fallbackCover(s.albumName || s.title || id), art: s.art}; if (s.artToken) c.token = s.artToken; return c; }

/* Art paths that failed to load (the host dropped the picture from memory, so the route answers 404). They draw the same
   placeholder as a missing cover until the host sends that path again, which means it holds the picture once more. Memory
   only and bounded: the oldest mark goes first. The bound stays well above the covers one screen can show (200 sidebar rows
   beside a full list page): fewer, and failed covers would push each other's marks out and redraw the page without end. */
/* The bound stays well above the covers one full 200-row list page can show beside the sidebar rows (400), so failed
   covers cannot push each other's marks out and redraw the page without end. Memory only and bounded. */
export const MAX_BROKEN_ART = 1024;
/* A cover that failed may come later: the host downloads one that nobody looked at for a while again, and that fails while the
   network is away. So a mark counts for a minute, and the next drawing after it tries the path again. */
export const BROKEN_MS = 60000;
const brokenArt = new Map();
export function markArtBroken(url) {
 const art = artPath(url);
 if (!art || artBroken(art)) return false;
 brokenArt.delete(art); brokenArt.set(art, Date.now());
 while (brokenArt.size > MAX_BROKEN_ART) brokenArt.delete(brokenArt.keys().next().value);
 return true;
}
export const artArrived = url => { brokenArt.delete(url); };
export const artBroken = url => Date.now() - brokenArt.get(url) < BROKEN_MS;
/* A cover path with whether it can be drawn, for redraw keys: a path that failed to load and is held again later keeps its
   text, so a key built on the path alone would keep the placeholder drawn while it was broken. */
export const artKey = url => url ? url + (artBroken(url) ? '!' : '') : '';

/* What an Apple song draws: the picture of its playing entry, else the one the host holds for its place in the queue, else the
   newest thumbnail a page brought. One that failed to load gives way to the next that can be drawn. */
export function settleArt(s) {
 const all = [s.queueArt, s.boundArt, s.thumb].filter(Boolean);
 s.art = all.find(url => !artBroken(url)) || all[0];
}

/* The name the host gave a cover (ui/artRegistry.js). It is on the drawn cover with or without a picture, so the page can ask
   for the covers that are on screen. */
const ART_TOKEN = /^[0-9a-f]{32}$/;
/* token -> the path the host holds that cover at now. Kept by ui/artRegistry.js. */
export const tokenArt = new Map();
/* Tokens whose picture the host says it cannot give, so the artist header stops waiting for its banner. Kept by
   ui/artRegistry.js too. */
export const goneArt = new Set();
/* The host keeps a small copy of a cover from your files, with a shorter side of 480 pixels (SMALL_COVER_EDGE in art.rs). Its
   colors have half of them, so up to this many pixels of the screen it looks as sharp as the whole picture. */
const SMALL_COVER_PX = 240;
/* Pixels of the screen in one of the page: the screen's own scale and Banana's zoom. */
export const screenScale = () => (globalThis.devicePixelRatio || 1) * store.settings.zoom / 100;
export const smallCoverFits = px => px * screenScale() <= SMALL_COVER_PX;
export function artHtml(src, cls = '', opts = {}) {
 // Only same-origin artwork paths of the host's own form become an image; anything else, and a path that failed to load,
 // draws the cover.
 const own = artPath(src && src.art), named = src && src.token ? artPath(tokenArt.get(src.token)) : undefined;
 const art = own && !artBroken(own) ? own : named || own;
 const ok = art && !artBroken(art);
 // A playlist without a picture of its own shows four of its songs' covers, once four have come (`src.quad`), and one of
 // them alone when another fails to load.
 const quad = !ok && Array.isArray(src?.quad) ? src.quad.map(artPath).filter(path => path && !artBroken(path)) : [];
 if (quad.length >= 4) return '<span class="art quad ' + cls + '">' + quad.slice(0, 4).map((path, i) => '<img alt="" src="' + esc(path) + '"' + (i === 0 && opts.tint !== false ? ' data-tint-src' : '') + '>').join('') + '</span>';
 // `opts.tint === false`: the page takes no colour from this picture, so it does not follow its loading (views/index.js).
 // `opts.lazy`: a row of a list that can be long. Its picture is loaded only once the row is near the window.
 // `opts.px`: how wide a small cover is drawn. One from your files then loads its small copy. Its `src` stays the whole picture:
 // that names the cover on the page, and is what loads when the copy fails (onArtError in ui/artRegistry.js).
 const small = ok && src.local && smallCoverFits(opts.px) ? ' srcset="' + esc(art.replace('.', '.small.')) + '"' : '';
 const img = ok || quad.length ? '<img alt="" src="' + esc(ok ? art : quad[0]) + '"' + (opts.tint === false ? '' : ' data-tint-src') + (opts.lazy ? ' loading="lazy"' : '') + small + '>' : coverSvg(src && src.cover, opts);
 // A large surface names the cover it shows (data-big), so its high-resolution form can be laid over it when it comes. The
 // large one sits on top of the cover and only fades in once loaded: the cover underneath is what shows until then.
 const big = ok && opts.big ? ' data-big="' + esc(art) + '"' : '';
 const hi = ok && opts.big ? hiImgHtml(artPath(opts.hi), opts.hiShown) : '';
 const token = src && typeof src.token === 'string' && ART_TOKEN.test(src.token) ? ' data-art="' + src.token + '"' : '';
 return '<span class="art ' + cls + '"' + big + token + '>' + img + hi + '</span>';
}
/* A press on a song, an album or an artist mostly shows its cover large next. Where only its small copy is loaded, the whole
   picture loads now, so it is there when Now playing or the page draws it. Kept until the next one, or the browser may drop it. */
const pressed = {};
export function loadWholeCover(e) {
 if (e.type === 'keydown' && e.key !== 'Enter' && e.key !== ' ') return;
 const img = e.target?.closest?.('[data-song], .card, .circ')?.querySelector('img[srcset]');
 if (img) { pressed.cover = new Image(); pressed.cover.src = img.getAttribute('src'); }
}
/* A playlist's small cover outside the sidebar, drawn from the same things as its sidebar row. */
export const playlistArt = p => artHtml({cover: p.cover, art: p.art, token: p.artToken, quad: p.quad}, '', {tint: false});
/* The high-resolution layer of a large cover: no tint sampling (the cover beneath keeps the tint), hidden from assistive
   technology, and drawn already shown when the page has loaded it before, so a redraw does not fade it again. */
export function hiImgHtml(hi, shown) {
 const path = artPath(hi);
 return path && !artBroken(path) ? '<img class="hi' + (shown ? ' in' : '') + '" alt="" aria-hidden="true" src="' + esc(path) + '">' : '';
}
/* A cover that comes after its search result is on screen fades in: what was drawn before lies on top and fades away. */
const FADE_MS = 400;
export function fadeCover(el, old) {
 if (!old || typeof old.cloneNode !== 'function' || !el?.closest?.('#view .find') || motionReduced()) return;
 const over = old.cloneNode(true);
 over.removeAttribute('data-art');
 over.classList.add('under');
 el.append(over);
 setTimeout(() => over.remove(), FADE_MS);
}
export const avatarSrc = a => a ? {cover: ['avatar', ...a.avatar], art: a.photo, local: true} : {cover: fallbackCover('?')};

/* Dominant colour: demo covers carry their palette; real artwork is sampled once, when its colour is first asked for, from any
   place that shows it. That reads the whole picture on the page's own thread, so a cover is not sampled just for being drawn. */
export const tintCache = new Map();
const drawnCovers = url => $$('img[src="' + url + '"]');
export function coverTint(src) {
 if (!src) return null;
 const art = artPath(src.art);
 if (art) {
  if (!tintCache.has(art)) {
   const img = drawnCovers(art).find(x => x.complete && x.naturalWidth > 0);
   if (img) sampleImage(img);
  }
  return tintCache.get(art) || null;
 }
 const c = src.cover; if (!c) return null;
 return c[0] === 'avatar' ? c[1] : c[1];
}
/* The picture of a cover while it loads, so its colour can be asked for once it is there. A list's picture may wait for a scroll. */
export const loadingCover = src => drawnCovers(src.art).find(x => !x.complete && x.loading !== 'lazy');
/* Covers whose lower quarter is nearly white: a tall card shades those white with dark words, not grey with white ones. */
export const paleCovers = new Set();
export function sampleImage(img) {
 const url = img.getAttribute('src');
 if (!url || tintCache.has(url)) return;
 try {
  const cv = document.createElement('canvas'); cv.width = cv.height = 24;
  const g = cv.getContext('2d', {willReadFrequently: true}); g.drawImage(img, 0, 0, 24, 24);
  const d = g.getImageData(0, 0, 24, 24).data; let r = 0, gg = 0, b = 0, w = 0, low = 0;
  for (let i = 24 * 18 * 4; i < d.length; i += 4) low += 0.2126 * d[i] + 0.7152 * d[i + 1] + 0.0722 * d[i + 2];
  if (low / (24 * 6) > 200) paleCovers.add(url);
  for (let i = 0; i < d.length; i += 4) {
   const mx = Math.max(d[i], d[i + 1], d[i + 2]), mn = Math.min(d[i], d[i + 1], d[i + 2]);
   const wt = 0.15 + (mx - mn) / 255 * (mx > 24 && mn < 236 ? 1 : 0.1);
   r += d[i] * wt; gg += d[i + 1] * wt; b += d[i + 2] * wt; w += wt;
  }
  if (w) tintCache.set(url, 'rgb(' + Math.round(r / w) + ',' + Math.round(gg / w) + ',' + Math.round(b / w) + ')');
 } catch { tintCache.set(url, null); }
}
