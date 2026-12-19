import {A, L, live, send} from '../host.js';
import {fmt, plural} from '../logic/util.js';
import {cardsPerRow, normalize, search} from '../logic/searchRanking.js';
import {FIELD_TAGS, fieldTag, localGenres, parseSearchQuery, removeFieldTag, suggestions} from '../logic/searchDiscovery.js';
import {sources} from '../logic/searchSources.js';
import {go, route, setRoute} from '../router.js';
import {Lib, albumTitle, artistName, artistSongs, song, store} from '../state.js';
import {artHtml, avatarSrc, songCover} from '../ui/art.js';
import {$, $$, esc} from '../ui/dom.js';
import {icon} from '../ui/icons.js';
import {artistLinkHtml} from '../ui/links.js';
import {openMenu} from '../ui/menu.js';
import {renderView} from './index.js';
import {ctxs, heartBtn, likeableSong, overflowBtn, setTint, yearOf} from './shared.js';
import {looksLikeSoundCloud, linkPanel, resetLink} from '../soundcloud.js';
import {AB, actCollection, colOf, openList, reg, requestCatalog, viewOn} from '../appleBrowse.js';
import {clipQuery} from '../logic/appleWire.js';
import {appleArtistOf, ensureAppleArtist} from '../appleArtist.js';
import {appleConnected, appleSearch, appleSearchHtml} from '../apple.js';
import {appleGenreBrowseHtml} from './appleBrowse.js';

const tabs = ['all','songs','artists','playlists','albums'];
const cap = s => s[0].toUpperCase() + s.slice(1);
const sourceName = id => sources.find(x => x.id === id)?.name || 'All sources';
/* Apple and the local engine only receive the ordinary text of a field-tag query; `lyrics:` is unavailable. */
function searchText(q) {
 const p = parseSearchQuery(q);
 if (p.lyrics) return '';
 return p.freeText;
}
const logo = id => {
 const s = sources.find(x => x.id === id);
 return s ? `<svg viewBox="0 0 24 24" width="15" height="15" fill="currentColor" aria-hidden="true"><path d="${s.logo}"/></svg>` : '';
};
const logos = x => (x.srcs || [x.src]).map(logo).join('');
export function searchCols() {
 const v = $('#view');
 return v?.clientWidth ? cardsPerRow(v.clientWidth - 2 * parseFloat(getComputedStyle(v).paddingLeft || 40)) : 1;
}
let source = 'all', tab = 'all', recent = [], last = '', rememberTimer;
export const allowsApple = () => source==='all' || source==='apple';
let sourceVersion = 0;
export let searchTimer = 0;

function recentHtml() {
 if (!recent.length) return '';
 const items = recent.map(t => {
  const id = esc(t);
  return '<span class="findRecentItem"><button class="findRecentChip" data-act="findRecent" data-id="' + id + '" data-fk="find-recent:' + id + '"><span aria-hidden="true">◷</span>' + esc(t) + '</button><button class="findRecentRemove" data-act="findRecentRemove" data-id="' + id + '" data-fk="find-recent-remove:' + id + '" aria-label="Remove ' + esc(t) + ' from recent searches" title="Remove">' + icon('x', 2) + '</button></span>';
 }).join('');
 return '<section class="findRecentSec" aria-labelledby="recentHeading"><div class="findRecentHead"><h2 id="recentHeading">Recent searches</h2><button class="linkbtn" data-act="findRecentClear" data-fk="find-recent-clear" aria-label="Clear all recent searches">Clear all</button></div><div class="findRecent">' + items + '</div></section>';
}

function catalog(q) {
 const ids = new Set([...Lib.songs.values()].filter(s => !s.transient && !s.service).map(s => s.id));
 if (L.term === q) for (const id of L.results || []) ids.add(id);
 const popularity = new Map();
 const songs = [], albums = [], artists = [], playlists = [];
 const genresOf = songIds => [...new Set((songIds || []).map(id => { const s = song(id); const al = s && Lib.albums.get(s.albumId); return al && typeof al.genre === 'string' ? al.genre.trim() : ''; }).filter(Boolean))];
 const artistGenres = new Map();
 for (const al of Lib.albums.values()) {
  if (!al.artistId || typeof al.genre !== 'string' || !al.genre.trim()) continue;
  if (!artistGenres.has(al.artistId)) artistGenres.set(al.artistId, new Set());
  artistGenres.get(al.artistId).add(al.genre.trim());
 }
 for (const id of ids) {
  const s = song(id);
  if (!s || s.apple || s.sc || s.service) continue;
  const pop = Math.min(30, Math.max(0, Number(store.songPlays[id]) || 0));
  const al = Lib.albums.get(s.albumId);
  for (const k of ['artist:'+s.artistId,'album:'+s.albumId]) popularity.set(k, Math.max(popularity.get(k)||0,pop));
  songs.push({id, title:s.title, artist:artistName(s), album:albumTitle(s), time:fmt(s.durationMs), src:'local', pop,
   genre:al && typeof al.genre === 'string' ? al.genre.trim() : '', year:al ? yearOf(al) : ''});
 }
 for (const a of Lib.albums.values()) albums.push({...a, artist:artistName(a), year:yearOf(a), src:'local', pop:popularity.get('album:'+a.id)||0});
 for (const a of Lib.artists.values()) artists.push({...a, srcs:['local'], pop:popularity.get('artist:'+a.id)||0, genres:[...(artistGenres.get(a.id) || [])]});
 for (const p of Lib.playlists.values()) playlists.push({...p, name:p.title, songs:p.songIds, total:p.songIds.length, genres:genresOf(p.songIds), src:'library', pop:6});
 const data = {songs, albums, artists, playlists};
 const appleTerm = clipQuery(searchText(q));
 if (!allowsApple() || !viewOn('search')) return data;
 const localArtists = new Map(artists.map(x=>[normalize(x.name),x]));
 const seen = new Set();
 function add(it,index,mine=false) {
  const kind = it.kind === 'song' ? 'song' : it.ref?.kind;
  const catalogId = kind === 'song' ? it.track.identity.catalog : it.catalogId || it.ref?.id;
  if (!catalogId || seen.has(kind+':'+catalogId)) return;
  seen.add(kind+':'+catalogId);
  // Apple's shelf order is a safe relevance proxy: earlier items rank higher. No popularity is invented.
  const pop = Math.max(0,30-2*index);
  if (kind === 'song') {
   const s = song(it.sid);
   if (s && it.availability === 'playable') songs.push({id:it.sid,title:s.title,artist:artistName(s),album:albumTitle(s),time:fmt(s.durationMs),src:'apple',pop});
   return;
  }
  const base = {id:'apple:'+kind+':'+catalogId,ref:it.ref,art:it.art,src:'apple',pop,catalogId};
  if (kind === 'artist') {
   const key = normalize(it.title), local = key && localArtists.get(key);
   const artist = {name:it.title,...base,catalogId,srcs:['apple']};
   if (local) {
    localArtists.delete(key);
    Object.assign(local,artist,{localId:local.id,srcs:['apple','local'],pop:Math.max(pop,local.pop)});
   } else artists.push(artist);
  } else if (kind === 'album') albums.push({...base,title:it.title,artist:it.subtitle || '',year:it.year || '',genre:it.genre || ''});
  else if (kind === 'playlist') playlists.push({...base,name:it.title,owner:it.subtitle || 'Apple Music',total:it.trackCount,songs:[],genre:it.genre || '',src:mine?'library':'apple',pop:mine?6:pop});
 }
 for (const item of colOf('libraryPlaylists')?.items || []) if (item.ref?.kind==='playlist') add(item,0,true);
 if (appleTerm) for (const shelf of colOf('search')?.items || []) shelf.items.forEach((item,i)=>add(item,i));
 return data;
}

let pendingTerm='', catalogTimer;
function cancelCatalog() {
 clearTimeout(catalogTimer);
 pendingTerm='';
}
export function selectSource(id) {
 if (id!==source) {
  source=id;
  sourceVersion++;
  cancelCatalog();
 }
 renderView({keepFocus:true});
 $('.find [data-act=findSource]')?.focus();
}
function scheduleCatalog(q) {
 const term = clipQuery(searchText(q));
 if (!allowsApple() || !term) return cancelCatalog();
 if (pendingTerm===term && viewOn('search')) return;
 cancelCatalog();
 if (!viewOn('search') || !term || looksLikeSoundCloud(q) || colOf('search')?.query===term) return;
 pendingTerm=term;
 catalogTimer=setTimeout(()=>{
  pendingTerm='';
  if (allowsApple() && viewOn('search') && route.name==='search' && clipQuery(searchText(route.q))===term) requestCatalog(term);
 },250);
}
function catalogStatus(q) {
 const term = clipQuery(searchText(q));
 if (!term) return '';
 const entry = colOf('search');
 if (pendingTerm || entry?.state==='loading') return '<p class="scmsg" role="status">Searching Apple Music…</p>';
 if (entry?.query!==term || entry.state!=='failed' || ['stale','invalidRequest'].includes(entry.error)) return '';
 if (['expired','notConnected','unavailable'].includes(entry.error)) return '<p class="scmsg">Apple Music is disconnected. <button data-act="appleSettings">Open Settings</button></p>';
 return '<p class="scmsg" role="status">Could not reach Apple Music. <button data-act="findRetry">Retry</button></p>';
}

function picture(x) {
 if (Array.isArray(x.art)) return artHtml({cover:[({bust:'avatar',diag:'slope',sun:'sunset'})[x.art[0]] || x.art[0], ...x.art.slice(1)]});
 if (x.kind === 'song') return artHtml(songCover(x.id));
 if (x.ref) return artHtml({art:x.art,cover:x.kind==='artist'?['avatar','#332B29','#AB7852','#63463C']:null});
 if (x.kind === 'artist') return artHtml(avatarSrc(x));
 if (x.kind !== 'playlist') return artHtml(x);
 const tiles = Array.isArray(x.cover?.[0]) ? x.cover.map(art => picture({art})) : x.songs.slice(0,4).map(id => artHtml(songCover(id)));
 return tiles.length ? '<span class="findTiles">' + Array.from({length:4}, (_,i) => tiles[i % tiles.length]).join('') + '</span>' : artHtml(x);
}
function subtitle(x, top) {
 if (x.kind === 'artist') return top ? x.srcs.map(sourceName).join(', ') : 'Artist';
 if (x.kind === 'playlist') return [x.src === 'library' ? 'Your playlist' : x.owner ? 'By ' + x.owner : '', x.total != null ? plural(x.total,'song','songs') : 'Playlist'].filter(Boolean).join(' · ');
 return [x.artist,x.year].filter(Boolean).join(' · ');
}
function action(x, play) {
 const local = x.localId && source==='local';
 const id = esc(local?x.localId:x.id), key = `data-fk="find-${x.kind}-${id}-${play}"`;
 if (x.kind === 'song') return `${key} data-act="playTop" data-ctx="search" data-id="${id}"`;
 if (x.ref && !local) {
  if (x.kind==='artist' && !play) return `${key} data-act="go" data-route="appleArtist" data-id="${esc(x.catalogId)}"`;
  return `${key} data-act="${play?'findPlay':'findOpen'}" data-ai="${reg(x)}"`;
 }
 if (!play) return `${key} data-act="go" data-route="${x.kind}" data-id="${id}"`;
 if (x.kind === 'artist') {
  ctxs.set('searchArtist',{ids:artistSongs(local?x.localId:x.id).map(s => s.id), src:{kind:'artist',id:local?x.localId:x.id,title:x.name}});
  return `${key} data-act="playCtx" data-ctx="searchArtist"`;
 }
 return `${key} data-act="play${cap(x.kind)}" data-id="${id}"`;
}
function card(x, top = false) {
 const rawName = x.name || x.title || '';
 const name = esc(rawName), yours = x.src === 'library';
 const cover = x.kind === 'playlist' ? x.cover?.[0] : Array.isArray(x.art) ? x.art : x.cover || songCover(x.id).cover;
 const accent = cover?.[2] || '#766243';
 const meta = '<span class="ellipsis">' + esc(subtitle(x,top)) + '</span>';
 const match = x.hits ? 'Has ' + plural(x.hits,'matching song','matching songs') : 'Name matches';
 const topSong = top && x.kind === 'song' ? song(x.id) : null;
 // Cards with a real working menu get the same visible overflow button as rows; local albums/artists have no menu yet.
 const canMore = x.kind === 'song' ? !!(topSong && !topSong.sc) : !!x.ref || (x.kind === 'playlist' && Lib.playlists.has(x.id));
 return `<div class="findCard ${top ? 'findTop' : ''} ${x.kind}" data-accent="${esc(accent)}"${topSong ? ` data-song="${esc(x.id)}"` : ''}>
 <button ${action(x,false)} class="findOpen"><span class="findArt">${picture(x)}${yours && !top ? '<b>Yours</b>' : ''}</span>
 <strong class="ellipsis">${name}</strong><span class="findMeta">${top ? '<b>'+cap(x.kind)+'</b>' : ''}${!top && x.kind==='artist' ? meta+logos(x) : logos(x)+meta}</span>
 ${!top && x.kind==='playlist' ? '<span class="findMatch '+(yours?'own':'')+'">'+match+'</span>' : ''}</button>
 ${topSong && likeableSong(topSong) ? heartBtn(x.id, 'findHeart') : ''}
 ${canMore ? overflowBtn(rawName, 'cardmore') : ''}
 ${top || x.kind !== 'artist' ? `<button class="findPlay" aria-label="Play ${name}" ${action(x,true)}>${icon('play')}</button>` : ''}</div>`;
}
function rows(list, full) {
 const head = full ? '<div class="findRow findHead"><span>#</span><span>Title</span><span class="findAlbum">Album</span><span>Time</span></div>' : '';
 return `<div class="findRows ${full?'full':''}">${head}` + list.map((x,i) => {
  const s = song(x.id);
  const acts = (likeableSong(s) ? heartBtn(x.id) : '') + (s && !s.sc ? overflowBtn(x.title || s.title) : '');
  return `<div class="findRow" data-song="${esc(x.id)}">
   <button class="findNum" aria-label="Play ${esc(x.title)}" ${action(x,true)}><span>${i+1}</span><i aria-hidden="true">▂▆▄</i>${icon('play')}</button>
   <div class="findTrack">${picture(x)}<div><button class="ellipsis" ${action(x,false)}>${esc(x.title)}</button>
   <span class="findMeta">${logos(x)}<span class="ellipsis">${s ? artistLinkHtml(s) : esc(x.artist)}</span></span></div></div>
   ${full ? '<span class="findAlbum ellipsis">'+esc(x.album)+'</span>' : ''}<span>${esc(x.time)}</span>
   ${acts ? '<span class="findacts">' + acts + '</span>' : ''}</div>`;
 }).join('') + '</div>';
}
function suggestionsHtml(list) {
 if (!list.length) return '';
 return '<div class="findSuggestBar" role="group" aria-label="Search suggestions"><span class="findSuggestLabel">Suggestions</span>' +
  list.map((s,i) => '<button class="findSuggest" data-act="findSuggest" data-id="' + esc(s.query) + '" data-kind="' + esc(s.kind) + '" data-fk="find-suggest-' + i + '"><span>' + esc(cap(s.kind)) + '</span>' + esc(s.label) + '</button>').join('') + '</div>';
}
function activeFiltersHtml(parsed) {
 if (!parsed.tags.length) return '';
 return '<div class="findActiveTags" role="group" aria-label="Active field filters"><span class="findFieldLabel">Filtering by</span>' +
  parsed.tags.map((t,i) => '<button class="findTagChip" data-act="findRemoveFilter" data-id="' + i + '" data-fk="find-tag-' + i + '" aria-label="Remove ' + esc(t.field) + ' filter ' + esc(t.value) + '">' + esc(t.field) + ': ' + esc(t.value) + ' ' + icon('x', 2) + '</button>').join('') + '</div>';
}
function fieldHelpHtml() {
 return '<div class="findFieldHelp"><span class="findFieldLabel">Field filters</span>' +
  FIELD_TAGS.map(t => '<button class="findFieldChip" data-act="findFieldTag" data-id="' + t.field + '" data-fk="find-field-' + t.field + '" title="' + esc(t.example) + '">' + t.field + ':</button>').join('') +
  '<span class="findLyricsNote">Lyrics search unavailable: no lyrics source connected.</span>' +
  (appleConnected() && allowsApple() ? '<span class="findFieldNote">Apple Music songs carry no genre or year, so genre: and year: filters hide them.</span>' : '') + '</div>';
}
function localGenreHtml() {
 const genres = localGenres([...Lib.albums.values()]);
 if (!genres.length) return '';
 const chips = genres.map(g => '<button class="genrechip" data-act="findGenre" data-id="' + esc(g.name) + '" data-fk="genre-search-' + esc(g.key) + '" aria-label="Browse ' + esc(g.name) + ' in search">' + esc(g.name) + '<span>' + g.count + '</span></button>').join('');
 return '<section class="findGenreSec" aria-labelledby="findGenreHeading"><div class="findGenreHead"><h2 id="findGenreHeading">Browse by genre on this PC</h2></div><div class="genrechips" role="group" aria-label="Browse on this PC genres">' + chips + '</div></section>';
}
export function resultsHtml(q, data, cols, filter='all', selected='all', status='') {
 const parsed = parseSearchQuery(q);
 const r = search(data,q,filter);
 const {top,counts} = r;
 const active = counts[selected] ? selected : 'all';
 if (selected===tab && active!==selected) tab=active;
 ctxs.set('search',{key:'search',ids:r.songs.map(x=>x.id),src:null});
 const chips = tabs.map(t => `<button role="tab" data-act="findTab" data-fk="tab-${t}" data-tab="${t}" aria-selected="${active===t}" tabindex="${active===t?0:-1}" ${counts[t]===0?'disabled':''}>${cap(t)}${t==='all'?'':'<span>'+counts[t]+'</span>'}</button>`).join('');
 const suggestionList = parsed.lyrics || parsed.fields.length ? [] : suggestions(data, q, 5, filter);
 const header = `<h1>Results for “${esc(q)}”</h1>${suggestionsHtml(suggestionList)}${activeFiltersHtml(parsed)}${fieldHelpHtml()}<div class="findFilters"><div role="tablist" aria-label="Result types">${chips}</div>
 <button data-act="findSource" data-fk="findSource" aria-haspopup="menu" aria-expanded="false">${sourceName(filter)}${filter==='all'?sources.map(s=>logo(s.id)).join(''):logo(filter)}⌄</button></div>`;
 const all = active === 'all';
 function section(t, items, title=cap(t)) {
  const list = all ? items.filter(x=>x!==top).slice(0,t==='songs'?4:cols) : items;
  if (!list.length) return '';
  const show = all ? `<button data-act="findTab" data-tab="${t}">Show all</button>` : '';
  const heading = all || t==='playlists' ? `<div class="findHeading"><h2>${title}</h2>${show}</div>` : '';
  return '<section>'+heading+(t==='songs' ? rows(list,!all) : `<div class="findGrid" data-cols="${cols}">${list.map(x=>card(x)).join('')}</div>`)+'</section>';
 }
 let body;
 if (r.lyricsUnavailable) body = '<div class="findEmpty findLyricsUnavailable"><h2>Lyrics search isn\'t available yet</h2><p>No lyrics source is connected, so Banana can\'t search lyric text. Remove the <b>lyrics:</b> filter to search titles, artists, albums and genres.</p></div>';
 else if (!top) body = status || `<div class="findEmpty"><h2>No results for “${esc(q)}”</h2>${filter==='all'?'Check the spelling, or try fewer words.':'Nothing from '+sourceName(filter)+'. Try All sources.'}</div>`;
 else if (all) body = `<div class="findPair"><section><div class="findHeading"><h2>Top result</h2></div>${card(top,true)}</section>${section('songs',r.songs)}</div>`
  + section('artists',r.artists) + section('playlists',[...r.yours,...r.others]) + section('albums',r.albums);
 else body = active==='playlists' ? section(active,r.yours,'Your playlists')+section(active,r.others,'From your services') : section(active,r[active]);
 return '<div class="find">'+header+body+(top?status:'')+'</div>';
}

export function viewSearch(query) {
 setTint('#1E3F8A','glow');
 const q = query.trim();
 if (last !== q) { tab='all'; last=q; }
 scheduleCatalog(q);
 if (!q) return '<div class="find">' + recentHtml() + localGenreHtml() + appleGenreBrowseHtml('h2','search') + '</div>';
 if (looksLikeSoundCloud(q)) return linkPanel(q);
 const status = allowsApple() ? (viewOn('search') ? catalogStatus(q) : appleSearchHtml(q)) : '';
 return resultsHtml(q,catalog(q),searchCols(),source,tab,status);
}

function selectTab(t) {
 tab=t;
 renderView({keepFocus:true});
 $('#main').scrollTop=0;
 $('.find [aria-selected="true"]')?.focus();
}
function focusRecentAfterRemove(index) {
 const items = $$('.findRecentItem');
 const item = items[Math.min(index, items.length - 1)];
 const target = item && typeof item.querySelector === 'function' ? item.querySelector('[data-act="findRecentRemove"]') : null;
 if (target && typeof target.focus === 'function') target.focus();
 else $('#q').focus();
}
export function searchKeys(e) {
 const key = e.key, t = e.target;
 if (t?.id === 'q' && key === 'ArrowDown') {
  const first = $('.find [data-act="findSuggest"]');
  if (first) { e.preventDefault(); if (typeof first.focus === 'function') first.focus(); return true; }
 }
 if (t?.dataset?.act === 'findSuggest' && ['ArrowDown','ArrowUp','Home','End','Escape'].includes(key)) {
  const list = $$('.find [data-act="findSuggest"]');
  const i = list.indexOf(t);
  if (i >= 0) {
   e.preventDefault();
   if (key === 'Escape') { const q = $('#q'); if (q && typeof q.focus === 'function') q.focus(); return true; }
   const n = key === 'Home' ? 0 : key === 'End' ? list.length - 1 : (i + (key === 'ArrowDown' ? 1 : -1) + list.length) % list.length;
   if (typeof list[n].focus === 'function') list[n].focus();
   return true;
  }
 }
 if (t?.dataset?.act !== 'findTab' || !['ArrowRight','ArrowLeft','Home','End'].includes(key)) return false;
 const enabled = [...document.querySelectorAll('.find [role=tab]:enabled')];
 if (!enabled.includes(t)) return false;
 e.preventDefault();
 const i = enabled.indexOf(t);
 selectTab(enabled[key==='Home'?0:key==='End'?enabled.length-1:(i+(key==='ArrowRight'?1:-1)+enabled.length)%enabled.length].dataset.tab);
 return true;
}
export function searchAction(act,b) {
 switch (act) {
  case 'findRetry': {
   const term = clipQuery(searchText(route.q || ''));
   if (allowsApple() && viewOn('search') && term) requestCatalog(term,true);
   break;
  }
  case 'findOpen': case 'findPlay': {
   const item = AB.reg.get(b.dataset.ai);
   if (!allowsApple() || !item || !viewOn('search')) break;
   if (item.kind==='artist') {
    ensureAppleArtist(item.catalogId,true);
    const artist = appleArtistOf(item.catalogId);
    if (artist?.state==='done' && artist.songs.length) A.playList(artist.songs,0,null,false);
    else if (artist?.state==='loading') artist.playFromSearch=route;
    else go({name:'appleArtist',id:item.catalogId});
   } else if (act==='findPlay') actCollection(item.ref,item.title||item.name,{});
   else openList(item.kind+'Tracks',item.ref,item.title||item.name,item.artist||item.owner);
   break;
  }
  case 'clearQuery': case 'findRecent':
   $('#q').value = b.dataset.id || '';
   onSearchInput($('#q').value);
   $('#q').focus();
   break;
  case 'findRecentRemove': {
   const id = b && b.dataset ? b.dataset.id : '';
   const index = recent.indexOf(id);
   if (index >= 0) {
    recent.splice(index, 1);
    if (route.name === 'search' && !route.q) {
     renderView({keepFocus:true});
     focusRecentAfterRemove(index);
    }
   }
   break;
  }
  case 'findRecentClear':
   clearTimeout(rememberTimer);
   rememberTimer = 0;
   recent = [];
   if (route.name === 'search' && !route.q) renderView({keepFocus:true});
   $('#q').focus();
   break;
  case 'findSuggest':
   $('#q').value = b.dataset.id || '';
   onSearchInput($('#q').value);
   $('#q').focus();
   break;
  case 'findGenre': {
   const tag = fieldTag('genre', b.dataset.id || '');
   $('#q').value = tag;
   onSearchInput(tag);
   $('#q').focus();
   break;
  }
  case 'findFieldTag': {
   const input = $('#q'), field = b.dataset.id || '', value = input.value || '';
   input.value = value && !/\s$/.test(value) ? value + ' ' + field + ':' : value + field + ':';
   input.focus();
   if (route.name === 'search') onSearchInput(input.value);
   break;
  }
  case 'findRemoveFilter': {
   const input = $('#q');
   const raw = input && input.value !== undefined ? input.value : (route.name === 'search' ? route.q : '');
   const next = removeFieldTag(raw, Number(b.dataset.id));
   if (input) input.value = next;
   onSearchInput(next);
   if (input && typeof input.focus === 'function') input.focus();
   break;
  }
  case 'findTab': selectTab(b.dataset.tab); break;
  case 'findSource':
   openMenu(b,['all',...sources.map(s=>s.id)].map(id=>({id,label:sourceName(id)+(['soundcloud','spotify'].includes(id) || (id==='apple' && !viewOn('search')) ? ' (disconnected)' : ''),icon:logo(id),checked:id===source})),{align:'right',onPick:selectSource});
   break;
  default: return false;
 }
 return true;
}
export function onSearchInput(v) {
 const raw = String(v ?? ''), q = raw.trim();
 const parsed = parseSearchQuery(q);
 const text = parsed.lyrics ? '' : parsed.freeText;
 $('#qk').hidden = !!raw;
 $('#qClear').hidden = !raw;
 clearTimeout(searchTimer);
 clearTimeout(rememberTimer);
 resetLink();
 tab='all';
 L.results=null;
 L.term=q;
 L.query=null;
 if (q && !looksLikeSoundCloud(q)) {
  rememberTimer=setTimeout(()=>{recent=[q,...recent.filter(t=>t!==q)].slice(0,8);},800);
  // Invalidate the Apple part of the shared timer without cancelling local search.
  const version=sourceVersion;
  if (live) searchTimer=setTimeout(()=>{
   if (route.name!=='search' || route.q!==q) return;
   let term=text.slice(0,256);
   while (new TextEncoder().encode(term).length>256) term=term.slice(0,-1);
   L.query=term ? send('search',{query:term}) : null;
   if (version===sourceVersion && allowsApple() && !viewOn('search') && text) appleSearch(text);
  },140);
 }
 if (route.name==='search') {
  setRoute({name:'search',q});
  renderView({keepFocus:true,typing:true});
  $('#main').scrollTop=0;
 } else go({name:'search',q},{focus:false});
}
