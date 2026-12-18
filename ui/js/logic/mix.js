/* ---------- Local Start radio mix ----------
   Pure scoring and selection for local/library songs. No page or host imports, so the rules can be tested directly and
   reused by the menu action and autoplay. One seed song starts the mix; every other local song is ordered by how it
   connects to the seed: same artist first, then same album genre, then liked or often played songs, with a penalty for
   recent plays. Songs inside the same score band shuffle so a second start is not identical. The seed artist and every
   other artist are capped, unknown genres simply do not match, and a small library ends cleanly when it runs out. Plays
   come only from the real per-song play-count map: a missing count is zero, never a made-up hash value. */

export const LOCAL_MIX_LIMIT = 25;
export const LOCAL_MIX_PER_ARTIST = 4;

const norm = v => typeof v === 'string' ? v.trim().toLowerCase() : '';
const toMap = (value, id = 'id') => {
 if (value instanceof Map) return value;
 if (Array.isArray(value)) return new Map(value.filter(x => x && typeof x === 'object').map(x => [x[id], x]));
 if (value && typeof value === 'object') return new Map(Object.entries(value));
 return new Map();
};
const likeSet = likes => likes instanceof Set ? likes : new Set(Array.isArray(likes) ? likes : []);
const own = (o, k) => !!o && Object.prototype.hasOwnProperty.call(o, k);
const realPlays = (plays, id) => {
 if (!own(plays, id)) return 0;
 const n = Number(plays[id]);
 return Number.isFinite(n) && n > 0 ? n : 0;
};
const artistKey = s => s && typeof s.artistId === 'string' && s.artistId ? 'a:' + s.artistId : 's:' + String(s && s.id || '');
const shuffleInPlace = (list, rng) => {
 for (let i = list.length - 1; i > 0; i--) {
  const j = Math.floor(Math.max(0, Math.min(0.999999999, Number(rng()) || 0)) * (i + 1));
  [list[i], list[j]] = [list[j], list[i]];
 }
 return list;
};

/* Returns song ids with the seed first (unless includeSeed is false), at most max tracks, each artist capped at perArtist.
   Songs is a Map or array of songs; albums is a Map/array/object keyed by id or albumOf(id); likes is a Set/array;
   plays is the real per-song count object; recent is the newest-first recent-play list. */
export function localMix(seedId, opts = {}) {
 const songs = toMap(opts.songs);
 const seed = songs.get(seedId);
 if (!seed || seed.sc || seed.apple) return [];
 const albumMap = typeof opts.albumOf === 'function' ? null : toMap(opts.albums);
 const albumOf = typeof opts.albumOf === 'function' ? opts.albumOf : id => (id ? albumMap.get(id) : null);
 const likes = likeSet(opts.likes);
 const plays = opts.plays && typeof opts.plays === 'object' ? opts.plays : {};
 const recent = Array.isArray(opts.recent) ? opts.recent : [];
 const rng = typeof opts.rng === 'function' ? opts.rng : Math.random;
 const max = Number.isInteger(opts.max) && opts.max > 0 ? Math.min(opts.max, LOCAL_MIX_LIMIT) : LOCAL_MIX_LIMIT;
 const perArtist = Number.isInteger(opts.perArtist) && opts.perArtist > 0 ? opts.perArtist : LOCAL_MIX_PER_ARTIST;
 const includeSeed = opts.includeSeed !== false;
 const recentAt = new Map();
 recent.slice(0, 100).forEach((id, i) => { if (typeof id === 'string' && !recentAt.has(id)) recentAt.set(id, i); });
 const genreOf = s => { const al = s && s.albumId ? albumOf(s.albumId) : null; return al ? norm(al.genre) : ''; };
 const seedGenre = genreOf(seed) || norm(seed.genre);
 const groups = new Map();
 for (const s of songs.values()) {
  if (!s || typeof s.id !== 'string' || s.id === seed.id || s.sc || s.apple) continue;
  const sameArtist = !!(seed.artistId && s.artistId && s.artistId === seed.artistId);
  const candidateGenre = genreOf(s) || norm(s.genre);
  const sameGenre = !!(seedGenre && candidateGenre === seedGenre);
  // Same artist always leads same genre, which always leads the rest. Within a tier, liked and often-played songs
  // rise while recent plays drop, grouped into coarse score bands that are shuffled independently.
  const tier = sameArtist ? 2 : sameGenre ? 1 : 0;
  const ri = recentAt.has(s.id) ? recentAt.get(s.id) : -1;
  const recentPenalty = ri < 0 ? 0 : Math.max(6, 30 - ri * 3);
  const affinity = (likes.has(s.id) ? 20 : 0) + Math.min(realPlays(plays, s.id), 10) * 3 - recentPenalty;
  const band = Math.floor(affinity / 10);
  const key = tier + ':' + band;
  if (!groups.has(key)) groups.set(key, {tier, band, list: []});
  groups.get(key).list.push(s.id);
 }
 const order = [...groups.values()].sort((a, b) => b.tier - a.tier || b.band - a.band)
  .flatMap(g => shuffleInPlace(g.list.slice(), rng));
 const counts = new Map();
 const picked = [];
 const take = id => {
  const s = songs.get(id); if (!s) return;
  const key = artistKey(s);
  if ((counts.get(key) || 0) >= perArtist) return;
  counts.set(key, (counts.get(key) || 0) + 1);
  picked.push(id);
 };
 if (includeSeed) { picked.push(seed.id); const key = artistKey(seed); counts.set(key, 1); }
 for (const id of order) {
  if (picked.length >= max) break;
  take(id);
 }
 return picked;
}

export const buildLocalMix = localMix;
