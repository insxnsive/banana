import {sortStateOf} from '../logic/listTools.js';
import {isMixedPlaylist, playlistFooter, playlistTag} from '../logic/playlists.js';
import {fmtTotal, plural} from '../logic/util.js';
import {playlistRows, songServiceFor} from '../providers.js';
import {Lib, store, totalMs} from '../state.js';
import {artHtml, coverTint} from '../ui/art.js';
import {esc} from '../ui/dom.js';
import {icon} from '../ui/icons.js';
import {libButton, notFound, setTint, trackTable} from './shared.js';

export function viewPlaylist(id) {
 const p = Lib.playlists.get(id); if (!p) return notFound();
 const lookup = songId => Lib.songs.get(songId);
 const mixed = isMixedPlaylist(p, lookup);
 const tag = playlistTag(p, lookup);
 const footer = playlistFooter(p, lookup);
 const view = playlistRows(p, lookup);
 const playable = view.playableIds;
 setTint(coverTint({cover: p.cover, art: p.art}));
 const ctx = {key: 'playlist:' + id, ids: p.songIds, src: {kind: 'playlist', id, title: p.title}};
 const local = !!p.local;
 const folder = local && p.folderId ? (Array.isArray(store.plFolders) ? store.plFolders : []).find(f => f.id === p.folderId) : null;
 const libraryButton = p.songIds.length && !mixed ? libButton(p.songIds) : '';
 const editButton = local ? '<button class="roundbtn" data-act="plEditOpen" data-id="' + esc(id) + '" aria-label="Edit details for ' + esc(p.title) + '" title="Edit details">' + icon('edit') + '</button>' : '';
 const mixedNote = mixed ? '<p class="plnote">Adding songs to mixed playlists is coming in a later update.</p>' : '';
 const sorted = local && !!sortStateOf(store.listSort, 'playlist:' + id).key;
 const hint = local && p.songIds.length ? (sorted ? '<p class="plnote plhint">Choose Original order to reorder.</p>' : '<p class="plnote plhint">Drag a song, or press Alt+Arrow Up or Down, to move it. Right-click a song to move or remove it.</p>') : '';
 const description = local && p.description ? '<p class="pldesc">' + esc(p.description) + '</p>' : '';
 return '<div class="colhead">' + artHtml({cover: p.cover, art: p.art}, 'cover') + '<div class="info"><div class="kind">Playlist</div>' +
  (local ? '<h1><span class="sr">Playlist name</span><span id="plTitle" contenteditable="plaintext-only" spellcheck="false" role="textbox" aria-label="Playlist name" data-id="' + esc(id) + '">' + esc(p.title) + '</span></h1>' : '<h1>' + esc(p.title) + '</h1>') +
  '<div class="madeby">Made by you</div>' + description + '<div class="chips">' + (tag ? '<span class="chip">' + esc(tag) + '</span>' : '') + (folder ? '<span class="chip plfolderchip">' + icon('folder') + esc(folder.title) + '</span>' : '') + '<span class="chip">' + plural(p.songIds.length, 'song', 'songs') + '</span>' + (p.songIds.length ? '<span class="chip">' + fmtTotal(totalMs(p.songIds)) + '</span>' : '') + '</div>' +
  '<div class="colacts placts"><button class="btn primary" data-act="playCtx" data-ctx="' + esc(ctx.key) + '"' + (playable.length ? '' : ' disabled') + '>' + icon('play') + 'Play</button><button class="btn ghost" data-act="shuffleCtx" data-ctx="' + esc(ctx.key) + '"' + (playable.length ? '' : ' disabled') + '>' + icon('shuffle') + 'Shuffle</button><span class="spacer"></span>' + libraryButton + editButton + '<button class="roundbtn" data-act="more" data-kind="playlist" data-id="' + esc(id) + '" aria-haspopup="menu" aria-expanded="false" aria-label="More options for ' + esc(p.title) + '">' + icon('more') + '</button></div>' + mixedNote + hint + '</div></div>' +
  (p.songIds.length ? trackTable(p.songIds, ctx, {label: p.title + ' songs', serviceLogos: mixed, unavailable: view.unavailableIds, serviceOf: songId => songServiceFor(p, Lib.songs.get(songId)), playlistEdit: local ? {id, title: p.title, canReorder: !sorted} : null}) : '<div class="empty"><p>This playlist is empty. Right-click a song anywhere and choose Add to ' + esc(p.title) + '.</p></div>') +
  (footer ? '<div class="albfoot plfoot">' + esc(footer) + '</div>' : '');
}
