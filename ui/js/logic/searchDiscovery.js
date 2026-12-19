/* Search field tags, local genre browsing and real-data suggestions.
   Everything here is derived from fields Banana already has (local library metadata or Apple browse results).
   There is no lyrics source in Banana, so a `lyrics:` tag is reported as unavailable instead of faking matches. */
export const FIELD_TAGS = [
 {field: 'artist', example: 'artist:"Daft Punk"'},
 {field: 'album', example: 'album:"Random Access Memories"'},
 {field: 'title', example: 'title:"Get Lucky"'},
 {field: 'genre', example: 'genre:Disco'},
 {field: 'year', example: 'year:2013'}
];
const fold = s => String(s ?? '').toLowerCase().normalize('NFD').replace(/[\u0300-\u036f]/g, '')
 .replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
const words = s => fold(s).split(' ').filter(Boolean);
const wordHit = (word, query) => word === query || word.startsWith(query);
const TAG_RE = /(^|\s)(artist|album|title|genre|year|lyrics):(?:\s*(?:"((?:\\.|[^"\\])*)"|((?!(?:artist|album|title|genre|year|lyrics):)[^\s]+)))?/gi;
const unescapeValue = s => s.replace(/\\(.)/g, '$1');

/* Parses `artist:`, `album:`, `title:`, `genre:`, `year:` and `lyrics:` tags anywhere in the query. Spaces may follow
   the colon; unquoted values end at whitespace and quoted values keep spaces. Unknown words with a colon stay ordinary
   free text. A known tag with no value is stripped from the free text; any `lyrics:` tag, even empty, marks lyrics as
   unavailable. `tags` keeps source offsets so an active filter chip can remove exactly its own token. */
export function parseSearchQuery(raw) {
 const text = String(raw ?? '');
 const tags = [], spans = [];
 let lyrics = false;
 TAG_RE.lastIndex = 0;
 let match;
 while ((match = TAG_RE.exec(text))) {
  const field = match[2].toLowerCase();
  const lead = match[1] || '';
  const start = match.index + lead.length;
  const end = match.index + match[0].length;
  const value = (match[3] !== undefined ? unescapeValue(match[3]) : (match[4] ?? '')).trim();
  spans.push({start, end});
  if (field === 'lyrics') lyrics = true;
  if (value) tags.push({field, value, raw: text.slice(start, end), start, end});
 }
 // Every known field token, including empty ones and lyrics, is removed from the ordinary free text.
 let freeText = text;
 for (let i = spans.length - 1; i >= 0; i--) {
  freeText = freeText.slice(0, spans[i].start) + ' ' + freeText.slice(spans[i].end);
 }
 freeText = freeText.replace(/\s+/g, ' ').trim();
 return {
  raw: text,
  freeText,
  tags,
  fields: tags.filter(t => t.field !== 'lyrics'),
  lyrics
 };
}

export function fieldTag(field, value) {
 const text = String(value ?? '').trim();
 if (!/[\s"\\]/.test(text)) return field + ':' + text;
 return field + ':"' + text.replace(/\\/g, '\\\\').replace(/"/g, '\\"') + '"';
}

export function removeFieldTag(raw, index) {
 const text = String(raw ?? '');
 const tag = parseSearchQuery(text).tags[index];
 if (!tag) return text;
 return (text.slice(0, tag.start) + ' ' + text.slice(tag.end)).replace(/\s+/g, ' ').trim();
}

function coversWords(target, qWords) {
 const targetWords = words(target);
 if (!targetWords.length || !qWords.length) return false;
 const used = new Set();
 for (const q of qWords) {
  let found = false;
  for (let i = 0; i < targetWords.length; i++) {
   if (!used.has(i) && wordHit(targetWords[i], q)) { used.add(i); found = true; break; }
  }
  if (!found) return false;
 }
 return true;
}

export function parseYearFilter(value) {
 const m = /^(\d{4})(?:(?:\.\.|-)(\d{4}))?$/.exec(String(value ?? '').trim());
 if (!m) return null;
 const from = +m[1], to = m[2] ? +m[2] : from;
 if (from < 1000 || from > 2999 || to < 1000 || to > 2999 || from > to) return null;
 return {from, to};
}

function textFields(kind, item, field) {
 if (field === 'title') return kind === 'artist' ? [] : [kind === 'playlist' ? item.name : item.title];
 if (field === 'artist') return kind === 'artist' ? [item.name] : kind === 'song' || kind === 'album' ? [item.artist] : [];
 if (field === 'album') return kind === 'song' ? [item.album] : kind === 'album' ? [item.title] : [];
 if (field === 'genre') return [item.genre, ...(Array.isArray(item.genres) ? item.genres : [])];
 return [];
}

function tagMatches(kind, item, tag) {
 if (tag.field === 'year') {
  const range = parseYearFilter(tag.value);
  if (!range) return false;
  const year = Number(item.year);
  return Number.isInteger(year) && year >= range.from && year <= range.to;
 }
 const fields = textFields(kind, item, tag.field).map(v => String(v ?? '')).filter(v => fold(v));
 if (!fields.length) return false;
 const qWords = words(tag.value);
 return qWords.length > 0 && fields.some(text => coversWords(text, qWords));
}

export function matchesAllFields(kind, item, tags) {
 if (!tags || !tags.length) return true;
 return tags.every(tag => tagMatches(kind, item, tag));
}

/* Local album genres as real browse choices, grouped case-insensitively without changing the supplied tag text. */
export function localGenres(albums, limit = 16) {
 const byKey = new Map();
 for (const album of albums || []) {
  const name = typeof album?.genre === 'string' ? album.genre.replace(/\s+/g, ' ').trim() : '';
  const key = fold(name);
  if (!key) continue;
  const cur = byKey.get(key);
  if (cur) cur.count++;
  else byKey.set(key, {key, name, count: 1});
 }
 return [...byKey.values()].sort((a, b) => b.count - a.count || a.name.localeCompare(b.name)).slice(0, limit);
}

function suggestionRank(text, q, qWords) {
 const t = fold(text);
 if (!t || t === q) return 0;
 if (t.startsWith(q)) return 4;
 if ((' ' + t).includes(' ' + q)) return 3;
 const targetWords = t.split(' ');
 const used = new Set();
 for (const w of qWords) {
  let found = false;
  for (let i = 0; i < targetWords.length; i++) {
   if (!used.has(i) && wordHit(targetWords[i], w)) { used.add(i); found = true; break; }
  }
  if (!found) return 0;
 }
 return 2;
}

/* Real title/name suggestions from loaded local and Apple items. Never invents queries or completions; plain queries
   only, since a field-tag search is already narrowed by its own chips. */
export function suggestions(data, raw, limit = 5, source = 'all') {
 const parsed = parseSearchQuery(raw);
 if (parsed.lyrics || parsed.fields.length || !parsed.freeText) return [];
 const q = fold(parsed.freeText), qWords = q.split(' ').filter(Boolean);
 if (!q) return [];
 const sourceOk = x => source === 'all' || (x.srcs ? x.srcs.includes(source) : x.src === source);
 const candidates = [];
 const add = (kind, label, pop) => {
  const text = String(label ?? '').trim();
  if (text) candidates.push({kind, label: text, pop: Number(pop) || 0});
 };
 for (const x of data?.songs || []) if (sourceOk(x)) add('song', x.title, x.pop);
 for (const x of data?.artists || []) if (sourceOk(x)) add('artist', x.name, x.pop);
 for (const x of data?.albums || []) if (sourceOk(x)) add('album', x.title, x.pop);
 for (const x of data?.playlists || []) if (x.src === 'library' || sourceOk(x)) add('playlist', x.name ?? x.title, x.pop);
 const seen = new Set(), out = [];
 for (const item of candidates) {
  const key = fold(item.label);
  if (!key || seen.has(key)) continue;
  const rank = suggestionRank(item.label, q, qWords);
  if (!rank) continue;
  seen.add(key);
  out.push({...item, rank});
 }
 out.sort((a, b) => b.rank - a.rank || b.pop - a.pop || a.label.localeCompare(b.label));
 return out.slice(0, limit).map(({kind, label}) => ({kind, label, query: label}));
}
