import {homeOn} from '../appleBrowse.js';
import {BROWSE_LINES} from '../logic/appleText.js';
import {localGenres} from '../logic/searchDiscovery.js';
import {fmtTotal, plural} from '../logic/util.js';
import {Lib, artistName, song, songsOf, store, totalMs} from '../state.js';
import {artHtml} from '../ui/art.js';
import {esc} from '../ui/dom.js';
import {icon} from '../ui/icons.js';
import {appleConnectHtml, appleHomeHtml} from './appleBrowse.js';
import {albumCard, artistCircle, circleCols, setTint, shelfCols, songCard, yearOf} from './shared.js';
import {sortedPlaylists} from './sidebar.js';

/* The local Home sections. `h` is the shelf heading level: h2 on a Home with only local music, h3 under "On this PC" when the
   Apple Music section sits above it. The featured playlist title follows the same rule. `after` goes right after the first
   local section, so a short note can sit on the first screen without coming before the local music. */
export function localHomeHtml(h = 'h2', after = '') {
 const sections = localSections(h);
 return sections.length ? sections[0] + after + sections.slice(1).join('') : '';
}
function localSections(h) {
 const hero = h === 'h2' ? 'h1' : 'h3';
 const pls = sortedPlaylists(), feat = pls[0];
 const out = [];
 if (feat) {
  const artists = [...new Set(songsOf(feat.songIds).map(artistName))];
  const by = artists.slice(0, 3).join(', ') + (artists.length > 3 ? ' and more' : '');
  out.push('<section class="sec"><div class="hero"><div class="copy"><div class="eyebrow">Your playlist</div><' + hero + '>' + esc(feat.title) + '</' + hero + '><div class="meta">' + [plural(feat.songIds.length, 'song', 'songs'), fmtTotal(totalMs(feat.songIds)), by].filter(Boolean).map(esc).join(' · ') + '</div><div class="acts"><button class="btn primary" data-act="playPlaylist" data-id="' + esc(feat.id) + '">' + icon('play') + 'Play</button><button class="btn ghost" data-act="go" data-route="playlist" data-id="' + esc(feat.id) + '">Open playlist</button></div></div>' + artHtml({cover: feat.cover, art: feat.art}, '', {stretch: true}) + '</div></section>');
 }
 const recent = store.recent.filter(id => song(id)).slice(0, shelfCols);
 if (recent.length) out.push('<section class="sec"><div class="sechead"><' + h + '>Jump back in</' + h + '><button class="linkbtn" data-act="go" data-route="library">Show library</button></div><div class="shelf" data-cols="' + shelfCols + '">' + recent.map(songCard).join('') + '</div></section>');
 const genres = localGenres([...Lib.albums.values()]);
 if (genres.length) out.push('<section class="sec findGenreSec" aria-labelledby="localGenreHeading"><div class="sechead"><' + h + ' id="localGenreHeading">Genres on this PC</' + h + '></div><div class="genrechips" role="group" aria-label="Browse local albums by genre">' + genres.map(g => '<button class="genrechip" data-act="findGenre" data-id="' + esc(g.name) + '" data-fk="genre-local-' + esc(g.key) + '" aria-label="Browse ' + esc(g.name) + ' in search">' + esc(g.name) + '<span>' + g.count + '</span></button>').join('') + '</div></section>');
 const added = [...Lib.albums.values()].sort((a, b) => String(b.added).localeCompare(String(a.added))).slice(0, shelfCols);
 if (added.length) out.push('<section class="sec"><div class="sechead"><' + h + '>Recently added</' + h + '></div><div class="shelf" data-cols="' + shelfCols + '">' + added.map(a => albumCard(a, artistName({artistId: a.artistId}) + ' · ' + yearOf(a))).join('') + '</div></section>');
 const top = [...Lib.artists.values()].sort((a, b) => (store.plays[b.id] || 0) - (store.plays[a.id] || 0)).slice(0, circleCols);
 if (top.length) out.push('<section class="sec"><div class="sechead"><' + h + '>Artists you play most</' + h + '></div><div class="shelf" data-cols="' + circleCols + '">' + top.map(artistCircle).join('') + '</div></section>');
 if (pls.length) out.push('<section class="sec"><div class="sechead"><' + h + '>Your playlists</' + h + '></div><div class="plcards">' + pls.slice(0, 6).map(p => '<button class="plcard" data-act="go" data-route="playlist" data-id="' + esc(p.id) + '">' + artHtml({cover: p.cover, art: p.art}) + '<span class="ellipsis"><span class="t ellipsis db">' + esc(p.title) + '</span><span class="s db">' + plural(p.songIds.length, 'song', 'songs') + '</span></span></button>').join('') + '</div></section>');
 return out;
}

/* Home. With a confirmed Apple Music account the Apple section comes first and the local music follows under "On this PC";
   otherwise Home is the local page it always was, with one line about connecting Apple Music where that is possible. */
export function viewHome() {
 setTint(null);
 if (homeOn()) {
  const local = localHomeHtml('h3');
  const body = local || '<div class="amsg"><p>' + esc(BROWSE_LINES.noLocal) + '</p><button class="btn ghost" data-act="librarySettings" data-fk="folders">' + esc(BROWSE_LINES.addFolders) + '</button></div>';
  return '<h1 class="sr">' + esc(BROWSE_LINES.home) + '</h1>' + appleHomeHtml() + '<section class="src" aria-labelledby="src-local"><div class="srchead"><h2 id="src-local">' + esc(BROWSE_LINES.local) + '</h2></div>' + body + '</section>';
 }
 // The connect line follows the first local section (the featured playlist), so it shows on the first screen while the
 // local music still comes first.
 const connect = appleConnectHtml();
 const html = localHomeHtml('h2', connect);
 if (!html) return '<div class="empty"><h2>Your library is empty</h2><p>Add a music folder in Settings to get started.</p></div>' + connect;
 return html;
}
