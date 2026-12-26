import {matchesAllFields, parseSearchQuery} from './searchDiscovery.js';
import {plain, plainWords as words} from './searchText.js';

export const SEARCH_RULES = {
  exact: 100,        // whole name equals the query
  prefix: 96,        // name starts with the query; Apple's order breaks near-exact ties
  allWords: 80,      // every query word appears in the name, in another order or with other words between
  wordStart: 60,     // a later word starts with the query
  contains: 40,      // whole query appears inside a longer word or a language without spaces; low full match
  fullMatch: 200,    // every query word matched in the item's own fields; outranks any partial match regardless of plays
  localExact: 40,    // local play counts never let a prefix title beat an exact one; Apple keeps its near-exact shelf tie
  songByArtist: 35,  // bonus for a song matched through its artist
  songByAlbum: 25,   // song matched only through its album
  songByFields: 94,  // query words spread across the title and artist/album (e.g. title + artist)
  songByOtherFields: 60, // query words spread across artist and album without a title word
  albumByArtist: 35, // album matched only through its artist
  artistBySong: 30,  // artist matched only because they sing a matching song
  artistNamePartial: 30, // one or more query words match an artist name in a multi-word query
  albumByFields: 80, // query words spread across an album title and artist
  albumBySong: 30,   // album matched only because it holds a matching song
  playlistHit: 20,   // playlist matched only because it holds matching songs
  playlistPerHit: 5, // plus this per matching song, counted up to 3
  kindOrder: ['artist', 'song', 'album', 'playlist'], // tie break for the top result
  mergeSeconds: 2,   // same song without ISRC: lengths may differ by up to this
  defaultPrefer: ['apple', 'spotify', 'soundcloud', 'local'], // order of the sources
};
const R = SEARCH_RULES;

/* Common words carry no relevance on their own: when a multi-word search matches an item only in part, at least one
   other word must count (see qualifies). The words still count towards full coverage once the item qualifies. */
const STOP_WORDS = new Set(['a', 'an', 'and', 'are', 'as', 'at', 'be', 'but', 'by', 'for', 'from', 'i', 'in', 'into', 'is',
  'it', 'its', 'me', 'my', 'of', 'on', 'or', 'she', 'he', 'the', 'they', 'this', 'that', 'these', 'those', 'to', 'was',
  'we', 'were', 'with', 'you', 'your']);

export const normalize = plain;

/* Partial word matches only count at a word boundary: a query word must be the whole word or its start, never a
   substring hidden inside another word ("in" is not in "Viking", "end" is not in "Friend"). */
const wordHit = (word, queryWord) => word === queryWord || word.startsWith(queryWord);
/* Whole-query substring matching is kept for languages without spaces (CJK) and longer single words such as "sonic" in
   "Supersonic", but a one or two letter Latin query must still match a word or word start. */
const LATIN_SHORT = /^[\p{Script=Latin}\p{N}]{1,2}$/u;
const allowContains = q => !!q && !LATIN_SHORT.test(q);

function allWordsMatch(textWords, queryWords) {
  if (queryWords.length < 2 || textWords.length < queryWords.length) return false;
  const used = new Set();
  for (const q of queryWords) {
    let found = -1;
    for (let i = 0; i < textWords.length; i++) {
      if (!used.has(i) && wordHit(textWords[i], q)) { found = i; break; }
    }
    if (found < 0) return false;
    used.add(found);
  }
  return true;
}

/* Counts how many query words each field covers, in field priority order. A multi-word query may be spread across
   title, artist and album, and extra words only lower the coverage instead of removing the item from results. */
function wordsCovered(queryWords, fields, significant) {
  const total = queryWords.length;
  const counts = new Array(fields.length).fill(0), sigCounts = new Array(fields.length).fill(0);
  let matched = 0, significantMatched = 0, solid = false;
  // This runs for every song at each letter typed, so lists are made only once something matches.
  let taken = null, whole = null;
  for (let f = 0; f < fields.length && matched < total; f++) {
    const targetWords = words(fields[f] || '');
    if (!targetWords.length) continue;
    let used = null;
    for (let q = 0; q < total; q++) {
      const word = queryWords[q];
      if (!word || (taken && taken[q])) continue;
      let found = -1;
      for (let i = 0; i < targetWords.length; i++) {
        if (!(used && used[i]) && wordHit(targetWords[i], word)) { found = i; break; }
      }
      if (found < 0) continue;
      (used || (used = []))[found] = true;
      (taken || (taken = []))[q] = true;
      counts[f]++; matched++;
      if (!significant.has(word)) continue;
      sigCounts[f]++; significantMatched++;
      // A word that can stand for an item on its own: three letters or more (or not Latin), and either a whole word of the
      // item or the last typed word, which may still be unfinished. So "ele é 157" does not bring in "Electronic".
      if (!solid && !LATIN_SHORT.test(word)) {
        solid = q === total - 1 || (whole || (whole = new Set(fields.flatMap(field => words(field || ''))))).has(word);
      }
    }
  }
  return {counts, sigCounts, matched, significantMatched, solid, total};
}

/* An item matching every typed word is in. One matching only some of them needs a word that can stand alone, and a
   search made of common words only needs them all. */
function qualifies(cover, allStop) {
  if (!cover.matched) return false;
  if (allStop) return cover.matched === cover.total;
  return cover.significantMatched > 0 && (fullCover(cover) || cover.solid);
}
const fullCover = cover => cover.total > 0 && cover.matched === cover.total;
const tiered = (base, full) => base + (full ? R.fullMatch : 0);

/* The names in a song's artist credit: "inoqx & molly", "hxvvxn, inoqx" or "Proxy feat. inoqx" each name inoqx. */
const CREDIT_SPLIT = /\s*(?:,|&|\+|;|\/|\bfeat\b\.?|\bft\b\.?|\bfeaturing\b|\bvs\b\.?|\s+x\s+)\s*/iu;
export const creditNames = artist => String(artist || '').split(CREDIT_SPLIT).map(normalize).filter(Boolean);

export function textScore(text, query) {
  const t = normalize(text), q = normalize(query);
  if (!q || !t) return 0;
  if (t === q) return R.exact;
  if (t.startsWith(q)) return R.prefix;
  if ((' ' + t).includes(' ' + q)) return R.wordStart;
  if (allWordsMatch(t.split(' '), words(query))) return R.allWords;
  if (allowContains(q) && t.includes(q)) return R.contains;
  return 0;
}

/* The same recording on several services is one result. Same ISRC = same song; two different ISRCs never merge. When
   either version has no ISRC (a local file, for example): same normalized title and artist, and lengths (`len`, seconds)
   within mergeSeconds. A version whose length is unknown never merges on title alone. */
export function sameSong(a, b) {
 if (a.isrc && b.isrc) return a.isrc === b.isrc;
 if (!Number.isFinite(a.len) || a.len <= 0 || !Number.isFinite(b.len) || b.len <= 0) return false;
 return normalize(a.title) === normalize(b.title) && normalize(a.artist) === normalize(b.artist) && Math.abs(a.len - b.len) <= R.mergeSeconds;
}

const SOURCE_IDS = R.defaultPrefer;
export const cleanPlayFrom = v => SOURCE_IDS.includes(v) ? v : SOURCE_IDS[0];
// The user's preferred source first, then the others in defaultPrefer order.
export function preferOrder(preferred) {
 const first = cleanPlayFrom(preferred);
 return [first, ...SOURCE_IDS.filter((s) => s !== first)];
}

/* songs: already scored. Each result keeps the details of the version it plays from (the first in `prefer`), lists every
   version in versions[] and srcs[] in that order, and takes the best score and pop of its versions. Its year is the first
   one a version knows, with a year that is only the upload's (`yearUploaded`) last. Same grouping as the
   design board's mergeSongs (a song joins the first group holding a version it is the same song as), found through two
   indexes instead of comparing every pair, so a whole local library stays quick. */
export function mergeSongs(songs, prefer) {
 const groups = [], byIsrc = new Map(), byName = new Map();
 const note = (map, key, gi, s) => { if (!map.has(key)) map.set(key, []); map.get(key).push([gi, s]); };
 for (const s of songs) {
  const name = normalize(s.title) + '\u0000' + normalize(s.artist);
  let gi = -1;
  const candidates = new Set();
  for (const [g] of [...(s.isrc ? byIsrc.get(s.isrc) || [] : []), ...(byName.get(name) || [])]) {
   candidates.add(g);
  }
  for (const g of [...candidates].sort((a, b) => a - b)) {
   if (groups[g].every(v => sameSong(v, s))) { gi = g; break; }
  }
  if (gi < 0) { gi = groups.length; groups.push([]); }
  groups[gi].push(s);
  if (s.isrc) note(byIsrc, s.isrc, gi, s);
  note(byName, name, gi, s);
 }
 const rank = src => { const i = prefer.indexOf(src); return i < 0 ? prefer.length : i; };
 return groups.map((vs) => {
  if (vs.length === 1) return {...vs[0], versions: vs, srcs: [vs[0].src]};
  vs.sort((a, b) => rank(a.src) - rank(b.src));
  const lyric = vs.find((v) => v.lyric)?.lyric;
  const dated = vs.find((v) => v.year && !v.yearUploaded) || vs.find((v) => v.year);
  // Two copies on one service (the album and a compilation, say) still name that service once.
  return {...vs[0], ...(dated ? {year: dated.year, yearUploaded: !!dated.yearUploaded} : {}), ...(lyric ? {lyric} : {}), versions: vs, srcs: [...new Set(vs.map((v) => v.src))],
   score: Math.max(...vs.map((v) => v.score)), pop: Math.max(...vs.map((v) => v.pop || 0)),
   byArtist: vs.some((v) => v.byArtist)};
 });
}

/* The Songs list. A song credited to the artist the query names comes before every song that only mentions that name in
   its title or album: a reupload or mix titled "inoqx - HIT IT" by another uploader never pushes the artist's own songs
   down. Then score plus pop, then pop, then catalog order. The page builds the catalog in a fixed source order whichever
   source answered first, so a late answer merges into the list by these rules instead of by arrival. */
export function rankSongs(list) {
 // With a song found by its lyrics, the order is: every typed word in title, artist or album; then the lyrics; then
 // only some of the words in title, artist or album.
 const byLyric = list.some((x) => x.lyricOnly);
 const tier = (x) => !byLyric || x.score >= R.fullMatch ? 0 : x.lyricOnly ? 1 : 2;
 return list.filter((x) => x.score > 0).sort((a, b) => tier(a) - tier(b) || (b.byArtist ? 1 : 0) - (a.byArtist ? 1 : 0)
  || (b.score + b.pop) - (a.score + a.pop) || (b.pop || 0) - (a.pop || 0));
}

/* What each song scored for the last text searched, by its row in the catalog. The page asks again for every answer that comes
   in, and keeps the rows of the songs on this PC meanwhile (views/search.js). */
let scores = new WeakMap(), scoredFor = '';

// catalog: { artists, songs, albums, playlists }; source: 'all' or a source id; preferred: the source merged songs play from.
// Every item has pop (0 to 30): local play counts or the provider's shelf order (higher is earlier).
// Songs and albums have one src, artists have srcs[], playlists have src ('library' for the user's own) and songs[] (song ids).
// Songs may carry isrc and len (seconds) so that the same song from two sources shows once (see sameSong).
// `extraTags` are field filters that did not come from the query (the Artist, Year and Genre pills): they narrow every kind
// exactly like the same typed `artist:`, `year:` or `genre:` filter, and the typed query is left as it is.
export function search(catalog, query, source, preferred = R.defaultPrefer[0], extraTags = []) {
  const parsed = parseSearchQuery(query);
  const ok = (it) => source === 'all' || (it.srcs ? it.srcs.includes(source) : it.src === source);
  const none = () => ({top: null, songs: [], artists: [], albums: [], yours: [], others: [],
    counts: {songs: 0, artists: 0, albums: 0, playlists: 0}, parsed});
  const tags = extraTags.length ? [...parsed.fields, ...extraTags] : parsed.fields;
  const hasTags = tags.length > 0;
  const queryWords = words(parsed.freeText);
  if (parsed.lyrics) {
    // Only songs whose lyrics hold the text; a song has no other way in, and no other kind of card does.
    const hits = catalog.songs.filter(ok).filter((s) => s.lyric && matchesAllFields('song', s, tags))
      .map((s) => ({...s, kind: 'song', score: 1, lyricOnly: true}));
    const songs = rankSongs(mergeSongs(hits, preferOrder(preferred)));
    return {...none(), top: songs[0] || null, songs, counts: {songs: songs.length, artists: 0, albums: 0, playlists: 0}};
  }
  if (!queryWords.length && !hasTags) return none();
  const byFields = (kind, item) => matchesAllFields(kind, item, tags);
  // A song's year is known once its versions are merged, so that filter waits until then: a 2013 song uploaded again in
  // 2019 is a 2013 song, and the count beside a year is the number of songs it leaves.
  const yearTags = tags.filter((t) => t.field === 'year'), otherTags = tags.filter((t) => t.field !== 'year');
  const browseAll = !queryWords.length;
  const multi = queryWords.length > 1;
  const contentWords = multi ? queryWords.filter(w => !STOP_WORDS.has(w)) : queryWords;
  const allStop = multi && !contentWords.length;
  const significant = new Set(allStop ? queryWords : contentWords);
  const qNorm = normalize(query);
  const containsQuery = allowContains(qNorm) ? qNorm : '';
  const hasContains = text => !!containsQuery && normalize(text).includes(containsQuery);
  const coverOf = fields => wordsCovered(queryWords, fields, significant);
  // SoundCloud's own artists, albums and playlists (`scOnly`) land after everything else, so they follow the cards that
  // are already there instead of pushing them along. The top result is picked from all of them by score alone.
  const ranked = (list) => list.filter((x) => x.score > 0)
    .sort((a, b) => (a.scOnly ? 1 : 0) - (b.scOnly ? 1 : 0)
      || (b.score + b.pop) - (a.score + a.pop) || (b.pop || 0) - (a.pop || 0));
  const localExact = (name, src) => src === 'local' && normalize(name) === qNorm;
  // The query names an artist when its whole free text equals one of a song's credited names.
  const freeNorm = queryWords.join(' ');
  // The whole credit counts too, so a name with a separator in it (AC/DC, Earth, Wind & Fire) is still the artist.
  const byQueryArtist = (artist) => !!freeNorm
    && (normalize(artist || '') === freeNorm || creditNames(artist).includes(freeNorm));

  const asked = query + '\u0000' + hasTags;
  if (scoredFor !== asked) { scoredFor = asked; scores = new WeakMap(); }
  const found = catalog.songs.filter(ok).filter((s) => matchesAllFields('song', s, otherTags)).map((s) => {
    if (browseAll) return {...s, kind: 'song', score: 1};
    if (scores.has(s)) return scores.get(s);
    const cover = coverOf([s.title, s.artist, s.album, s.albumArtist || '']);
    const whole = hasContains(s.title) || hasContains(s.artist) || hasContains(s.album) || hasContains(s.albumArtist || '');
    let score = 0;
    if (qualifies(cover, allStop) || whole) {
      const full = fullCover(cover) || whole;
      const titleSig = cover.sigCounts[0];
      let base = 0;
      if (cover.counts[0] === cover.total && titleSig > 0) {
        // Every query word is in the title itself: exact, prefix, word-start or reordered words.
        base = textScore(s.title, query) || R.allWords;
        if (localExact(s.title, s.src)) base += R.localExact;
      } else if (cover.counts[0] > 0 && titleSig > 0) {
        // The title matches a real query word and the rest of the query is in the artist or album.
        base = R.songByFields * (cover.matched / cover.total);
      } else if (qualifies(cover, allStop)) {
        const artistScore = textScore(s.artist, query) || textScore(s.albumArtist || '', query);
        const albumScore = textScore(s.album, query);
        const spread = R.songByOtherFields * (cover.matched / cover.total);
        // An artist-only song uses its dedicated 35 points (album-only its 25); otherwise use the spread base.
        base = artistScore ? R.songByArtist : albumScore ? R.songByAlbum : spread;
      }
      if (whole) base = Math.max(base, R.contains);
      score = tiered(base, full);
    } else if ((s.providerMatch && !hasTags) || s.lyric) {
      score = 1;
    }
    // Only a song that is in the results is copied.
    const row = score > 0 ? { ...s, kind: 'song', score, byArtist: score > 1 && (byQueryArtist(s.artist) || byQueryArtist(s.albumArtist)) } : null;
    scores.set(s, row);
    return row;
  }).filter(Boolean);
  // The same song from several sources is one result that plays from the preferred one.
  const songs = rankSongs(mergeSongs(found, preferOrder(preferred)).filter((s) => matchesAllFields('song', s, yearTags))
    .map((s) => (s.lyric && s.score < R.fullMatch ? {...s, lyricOnly: true} : s)));
  const scored = yearTags.length ? songs.flatMap((s) => s.versions) : found;
  // Songs whose own title matches a non-stop-word query word (or the whole query) drive related artists and albums.
  const titleHit = (title) => qualifies(coverOf([title]), allStop) || hasContains(title);
  const titleHits = browseAll ? [] : scored.filter((s) => titleHit(s.title));
  const hitAlbums = new Set(titleHits.map((s) => s.album));
  const artists = ranked(catalog.artists.filter(ok).filter((a) => byFields('artist', a)).map((a) => {
    if (browseAll) return {...a, kind: 'artist', score: 1};
    const cover = coverOf([a.name]);
    const whole = hasContains(a.name);
    let score = 0;
    if (qualifies(cover, allStop) || whole) {
      const full = fullCover(cover) || whole;
      let base = 0;
      if (full) {
        base = textScore(a.name, query) || (fullCover(cover) ? R.allWords : R.contains);
        if (Array.isArray(a.srcs) && a.srcs.includes('local') && normalize(a.name) === qNorm) base += R.localExact;
      } else {
        base = R.artistNamePartial * (cover.matched / cover.total);
      }
      if (whole) base = Math.max(base, R.contains);
      score = tiered(base, full);
    }
    if (titleHits.some((s) => (s.artist || '').includes(a.name))) score = Math.max(score, R.artistBySong);
    return { ...a, kind: 'artist', score };
  }));
  const albums = ranked(catalog.albums.filter(ok).filter((al) => byFields('album', al)).map((al) => {
    if (browseAll) return {...al, kind: 'album', score: 1};
    const cover = coverOf([al.title, al.artist]);
    const whole = hasContains(al.title) || hasContains(al.artist);
    let score = 0;
    if (qualifies(cover, allStop) || whole) {
      const full = fullCover(cover) || whole;
      const titleSig = cover.sigCounts[0];
      let base = 0;
      if (cover.counts[0] === cover.total && titleSig > 0) {
        base = textScore(al.title, query) || R.allWords;
        if (localExact(al.title, al.src)) base += R.localExact;
      } else if (cover.counts[0] > 0 && titleSig > 0) {
        base = R.albumByFields * (cover.matched / cover.total);
      } else if (qualifies(cover, allStop)) {
        base = R.albumByArtist * (cover.matched / cover.total);
      }
      if (whole) base = Math.max(base, R.contains);
      score = tiered(base, full);
    }
    if (hitAlbums.has(al.title)) score = Math.max(score, R.albumBySong);
    return { ...al, kind: 'album', score };
  }));
  // Every version counts as a hit, so a playlist holding another source's copy of a song matches too.
  const hitIds = new Set(scored.map((s) => s.id));
  // The user's own playlists ignore the source filter; their hits only count songs that passed it.
  const playlists = ranked(catalog.playlists.filter((p) => p.src === 'library' || ok(p)).filter((p) => byFields('playlist', p)).map((p) => {
    if (browseAll) return {...p, kind: 'playlist', hits: 0, score: 1};
    const hits = p.songs.filter((id) => hitIds.has(id)).length;
    const cover = coverOf([p.name]);
    const whole = hasContains(p.name);
    // A playlist is listed for its name only when every typed word is in it, so "Name matches" on its card is true.
    let byName = 0;
    if (fullCover(cover) || whole) {
      let base = textScore(p.name, query) || (fullCover(cover) ? R.allWords : R.contains);
      if (whole) base = Math.max(base, R.contains);
      byName = tiered(base, true);
    }
    const bySongs = hits ? R.playlistHit + R.playlistPerHit * Math.min(hits, 3) : 0;
    return { ...p, kind: 'playlist', hits,
      score: Math.max(byName, bySongs) };
  }));
  const yours = playlists.filter((p) => p.src === 'library');
  const others = playlists.filter((p) => p.src !== 'library');
  const all = [...artists, ...songs, ...albums, ...playlists];
  const better = (x, top) => {
    const d = (x.score + x.pop) - (top.score + top.pop);
    if (d !== 0) return d > 0;
    if ((x.pop || 0) !== (top.pop || 0)) return (x.pop || 0) > (top.pop || 0);
    return R.kindOrder.indexOf(x.kind) < R.kindOrder.indexOf(top.kind);
  };
  let top = null;
  all.forEach((x) => { if (!top || better(x, top)) top = x; });
  // A song found by its lyrics beats a card that only some of the typed words match.
  const lyricSong = songs.find((s) => s.lyricOnly);
  if (lyricSong && !all.some((x) => x.score >= R.fullMatch)) top = lyricSong;
  return { top, songs, artists, albums, yours, others,
    counts: { songs: songs.length, artists: artists.length, albums: albums.length, playlists: playlists.length },
    parsed };
}

// How many cards fit in one row: used for the Artists, Playlists and Albums rows on the All tab.
export function cardsPerRow(contentWidth, minCard = 156, gap = 24) {
  return Math.max(1, Math.floor((contentWidth + gap) / (minCard + gap)));
}
