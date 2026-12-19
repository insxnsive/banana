import {matchesAllFields, parseSearchQuery} from './searchDiscovery.js';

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
  playlistNamePartial: 60, // some query words match a playlist name in a multi-word query
  kindOrder: ['artist', 'song', 'album', 'playlist'], // tie break for the top result
};
const R = SEARCH_RULES;

/* Common words carry no relevance on their own: a multi-word search must match at least one other word for an item to
   qualify. The words still count towards full coverage once the item qualifies. */
const STOP_WORDS = new Set(['a', 'an', 'and', 'are', 'as', 'at', 'be', 'but', 'by', 'for', 'from', 'i', 'in', 'into', 'is',
  'it', 'its', 'me', 'my', 'of', 'on', 'or', 'she', 'he', 'the', 'they', 'this', 'that', 'these', 'those', 'to', 'was',
  'we', 'were', 'with', 'you', 'your']);

export function normalize(s) {
  return String(s).toLowerCase().normalize('NFD').replace(/[\u0300-\u036f]/g, '')
    .replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
}

const words = s => normalize(s).split(' ').filter(Boolean);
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
  const remaining = queryWords.slice();
  const sig = new Set(significant);
  const counts = fields.map(() => 0);
  const sigCounts = fields.map(() => 0);
  let matched = 0, significantMatched = 0;
  for (let f = 0; f < fields.length; f++) {
    const targetWords = words(fields[f] || '');
    const used = new Set();
    for (let q = 0; q < remaining.length; q++) {
      const word = remaining[q];
      if (!word) continue;
      let found = -1;
      for (let i = 0; i < targetWords.length; i++) {
        if (!used.has(i) && wordHit(targetWords[i], word)) { found = i; break; }
      }
      if (found >= 0) {
        used.add(found); counts[f]++; matched++;
        if (sig.has(word)) { sigCounts[f]++; significantMatched++; }
        remaining[q] = '';
      }
    }
  }
  return {counts, sigCounts, matched, significantMatched, total: queryWords.length};
}

function qualifies(cover, allStop) {
  if (!cover.matched) return false;
  return allStop ? cover.matched === cover.total : cover.significantMatched > 0;
}
const fullCover = cover => cover.total > 0 && cover.matched === cover.total;
const tiered = (base, full) => base + (full ? R.fullMatch : 0);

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

// catalog: { artists, songs, albums, playlists }; source: 'all' or a source id.
// Every item has pop (0 to 30): local play counts or the provider's shelf order (higher is earlier).
// Songs and albums have one src, artists have srcs[], playlists have src ('library' for the user's own) and songs[] (song ids).
export function search(catalog, query, source) {
  const parsed = parseSearchQuery(query);
  const ok = (it) => source === 'all' || (it.srcs ? it.srcs.includes(source) : it.src === source);
  const none = (lyricsUnavailable = false) => ({top: null, songs: [], artists: [], albums: [], yours: [], others: [],
    counts: {songs: 0, artists: 0, albums: 0, playlists: 0}, lyricsUnavailable, parsed});
  if (parsed.lyrics) return none(true);
  const tags = parsed.fields;
  const hasTags = tags.length > 0;
  const queryWords = words(parsed.freeText);
  if (!queryWords.length && !hasTags) return none();
  const byFields = (kind, item) => matchesAllFields(kind, item, tags);
  const browseAll = !queryWords.length;
  const multi = queryWords.length > 1;
  const contentWords = multi ? queryWords.filter(w => !STOP_WORDS.has(w)) : queryWords;
  const allStop = multi && !contentWords.length;
  const significant = allStop ? queryWords : contentWords;
  const qNorm = normalize(query);
  const containsQuery = allowContains(qNorm) ? qNorm : '';
  const hasContains = text => !!containsQuery && normalize(text).includes(containsQuery);
  const coverOf = fields => wordsCovered(queryWords, fields, significant);
  const ranked = (list) => list.filter((x) => x.score > 0)
    .sort((a, b) => (b.score + b.pop) - (a.score + a.pop) || (b.pop || 0) - (a.pop || 0));
  const localExact = (name, src) => src === 'local' && normalize(name) === qNorm;

  const songs = ranked(catalog.songs.filter(ok).filter((s) => byFields('song', s)).map((s) => {
    if (browseAll) return {...s, kind: 'song', score: 1};
    const cover = coverOf([s.title, s.artist, s.album]);
    const whole = hasContains(s.title) || hasContains(s.artist) || hasContains(s.album);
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
        const artistScore = textScore(s.artist, query);
        const albumScore = textScore(s.album, query);
        const spread = R.songByOtherFields * (cover.matched / cover.total);
        // An artist-only song uses its dedicated 35 points (album-only its 25); otherwise use the spread base.
        base = artistScore ? R.songByArtist : albumScore ? R.songByAlbum : spread;
      }
      if (whole) base = Math.max(base, R.contains);
      score = tiered(base, full);
    }
    return { ...s, kind: 'song', score };
  }));
  // Songs whose own title matches a non-stop-word query word (or the whole query) drive related artists and albums.
  const titleHit = (title) => qualifies(coverOf([title]), allStop) || hasContains(title);
  const titleHits = browseAll ? [] : songs.filter((s) => titleHit(s.title));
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
  const hitIds = new Set(songs.map((s) => s.id));
  // The user's own playlists ignore the source filter; their hits only count songs that passed it.
  const playlists = ranked(catalog.playlists.filter((p) => p.src === 'library' || ok(p)).filter((p) => byFields('playlist', p)).map((p) => {
    if (browseAll) return {...p, kind: 'playlist', hits: 0, score: 1};
    const hits = p.songs.filter((id) => hitIds.has(id)).length;
    const cover = coverOf([p.name]);
    const whole = hasContains(p.name);
    let byName = 0;
    if (qualifies(cover, allStop) || whole) {
      const full = fullCover(cover) || whole;
      let base = full ? (textScore(p.name, query) || (fullCover(cover) ? R.allWords : R.contains)) : R.playlistNamePartial * (cover.matched / cover.total);
      if (whole) base = Math.max(base, R.contains);
      byName = tiered(base, full);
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
  return { top, songs, artists, albums, yours, others,
    counts: { songs: songs.length, artists: artists.length, albums: albums.length, playlists: playlists.length },
    lyricsUnavailable: false, parsed };
}

// How many cards fit in one row: used for the Artists, Playlists and Albums rows on the All tab.
export function cardsPerRow(contentWidth, minCard = 156, gap = 24) {
  return Math.max(1, Math.floor((contentWidth + gap) / (minCard + gap)));
}
