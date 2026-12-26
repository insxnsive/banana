//! In-memory local library queries and bounded UI delivery.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use banana_api::ApiError;
use banana_core::ids::{AccountId, LocalId, TrackIdentity};
use banana_core::session::QueueSnapshot;
use banana_core::track::{SourceKind, SourceRef, TrackMeta};
use banana_ipc::{
    IpcError, LibAlbum, LibArtist, LibCounts, LibId, LibPlaylist, LibSong, LocalLibrary,
    MAX_FRAME_BYTES, Outbound,
};
use banana_store::SearchIndex;

use crate::{DEMO_COLLECTION_CAP, DEMO_SEARCH_LIMIT};

const PAGE_BYTES: usize = 48 * 1024;
const PAGES_PER_CALL: usize = 8;

/// Work for the desktop shell. The router only queues these requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellRequest {
    PickFolder,
    RemoveRoot(u8),
    Rescan,
    /// Scan again because the artwork choice changed. Never dropped as a repeat: the scan must use the latest choice.
    RescanArtwork,
    ClearArtCache,
}

pub(crate) struct Local {
    library: LocalLibrary,
    /// The songs, which the search index shares.
    tracks: HashMap<LibId, Arc<TrackMeta>>,
    search: SearchIndex,
    generation: u32,
    /// Rises when a different library is installed, so the page asks for it again only then.
    revision: u32,
    pages: VecDeque<Outbound>,
    /// Oversized album rows have a bounded prefix on the wire. Keep a map
    /// from a visible artist position to its actual position in those cases.
    album_wire_lengths: HashMap<LibId, usize>,
}

impl Default for Local {
    fn default() -> Self {
        Self {
            library: LocalLibrary::default(),
            tracks: HashMap::new(),
            search: SearchIndex::new(local_account()),
            generation: 0,
            revision: 0,
            pages: VecDeque::new(),
            album_wire_lengths: HashMap::new(),
        }
    }
}

fn local_account() -> AccountId {
    AccountId::new("local").expect("static local search namespace")
}

impl Local {
    pub(crate) fn revision(&self) -> u32 {
        self.revision
    }

    pub(crate) fn set_library(&mut self, library: LocalLibrary) {
        // A scan that found nothing new leaves the pages the page is being sent as they are.
        if library == self.library {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
        self.invalidate_pages();
        let artists: HashMap<_, _> = library.artists.iter().map(|a| (&a.id, &a.name)).collect();
        let albums: HashMap<_, _> = library.albums.iter().map(|a| (&a.id, &a.title)).collect();
        let mut docs = Vec::with_capacity(library.songs.len());
        self.tracks.clear();
        for song in &library.songs {
            let TrackIdentity::Local(id) = &song.identity else {
                continue;
            };
            if song.id != id.as_str() {
                continue;
            }
            let Some(artist) = artists.get(&song.artist_id) else {
                continue;
            };
            let Some(album) = albums.get(&song.album_id) else {
                continue;
            };
            let track = Arc::new(TrackMeta {
                identity: song.identity.clone(),
                library_id: None,
                title: song.title.clone(),
                artist: song.performer.as_ref().unwrap_or(artist).clone(),
                album: Some((*album).clone()),
                duration_ms: (song.duration_ms != 0).then_some(song.duration_ms),
            });
            self.tracks.insert(song.id.clone(), Arc::clone(&track));
            docs.push(track);
        }
        self.search.clear();
        self.search.insert_shared(&local_account(), docs);
        self.library = library;
        self.album_wire_lengths.clear();
    }

    pub(crate) fn songs(&self) -> impl Iterator<Item = &TrackMeta> {
        self.tracks.values().map(Arc::as_ref)
    }

    pub(crate) fn track(&self, id: &LocalId) -> Option<&TrackMeta> {
        self.tracks.get(id.as_str()).map(Arc::as_ref)
    }

    pub(crate) fn search(&self, query_id: u32, query: &str) -> Outbound {
        let mut tracks: Vec<_> = self
            .search
            .search(query, usize::from(DEMO_SEARCH_LIMIT))
            .into_iter()
            .map(|hit| TrackMeta::clone(&hit.track))
            .collect();
        let mut message = Outbound::SearchResults {
            query_id,
            tracks: Vec::new(),
        };
        let mut budget = message_budget(&message);
        fit_prefix(&mut tracks, &mut budget);
        if let Outbound::SearchResults {
            tracks: payload, ..
        } = &mut message
        {
            *payload = tracks;
        }
        message
    }

    pub(crate) fn collection(
        &self,
        source: &SourceRef,
        start_at: u32,
    ) -> Result<(Vec<TrackMeta>, u32), ApiError> {
        let id = source.id.as_str();
        let order = match source.kind {
            SourceKind::Album => self.library.album_song_order(id),
            SourceKind::Artist => self.library.artist_song_order(id),
            SourceKind::Library if id == "library" => Some(self.library.library_song_order()),
            _ => None,
        }
        .ok_or(ApiError::NotFound)?;
        // The page counts positions in the album song lists it received. When an album was cut to
        // fit a page, those positions skip the cut songs, so map them back to the full order.
        let mut start_at = if self.album_wire_lengths.is_empty() {
            start_at as usize
        } else {
            match source.kind {
                SourceKind::Artist => self.visible_position(
                    self.library.albums.iter().filter(|a| a.artist_id == id),
                    start_at as usize,
                ),
                SourceKind::Library => {
                    self.visible_position(self.library.albums.iter(), start_at as usize)
                }
                _ => Some(start_at as usize),
            }
            .ok_or(ApiError::NotFound)?
        };
        // Files Banana cannot play (surround Opus) never enter a collection. The page's position counts the whole order, so
        // map it to the same place among the playable songs.
        let playable = |song_id: &str| {
            self.library
                .song(song_id)
                .is_none_or(|song| song.unplayable.is_none())
        };
        start_at = order
            .iter()
            .take(start_at)
            .filter(|song_id| playable(song_id))
            .count();
        let tracks = order
            .iter()
            .filter(|song_id| playable(song_id))
            .take(DEMO_COLLECTION_CAP)
            .map(|id| {
                self.tracks
                    .get(id.as_str())
                    .map(|track| TrackMeta::clone(track))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(ApiError::NotFound)?;
        Ok((tracks, start_at as u32))
    }

    /// Maps a position in the albums' sent song lists to a position in their full song lists.
    /// Artist and library orders are their albums' song lists laid end to end, in album order.
    fn visible_position<'a>(
        &self,
        albums: impl Iterator<Item = &'a LibAlbum>,
        mut position: usize,
    ) -> Option<usize> {
        let mut offset = 0;
        for album in albums {
            let visible = self
                .album_wire_lengths
                .get(&album.id)
                .copied()
                .unwrap_or(album.song_ids.len());
            if position < visible {
                return Some(offset + position);
            }
            position -= visible;
            offset += album.song_ids.len();
        }
        None
    }

    pub(crate) fn invalidate_pages(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pages.clear();
    }

    pub(crate) fn request_library(&mut self) -> Result<Outbound, IpcError> {
        self.invalidate_pages();
        let library = &self.library;
        let mut pager = Pager::new(self.generation)?;
        self.album_wire_lengths.clear();
        for item in &library.artists {
            pager.add(item.clone(), |page| &mut page.artists)?;
        }
        for item in &library.albums {
            let mut album = item.clone();
            limit_song_ids(&mut album, |item| &mut item.song_ids, pager.item_budget())?;
            if album.song_ids.len() != item.song_ids.len() {
                self.album_wire_lengths
                    .insert(item.id.clone(), album.song_ids.len());
            }
            pager.add(album, |page| &mut page.albums)?;
        }
        for item in &library.songs {
            pager.add(item.clone(), |page| &mut page.songs)?;
        }
        for item in &library.playlists {
            let mut playlist = item.clone();
            limit_song_ids(
                &mut playlist,
                |item| &mut item.song_ids,
                pager.item_budget(),
            )?;
            pager.add(playlist, |page| &mut page.playlists)?;
        }
        self.pages = pager.finish()?;
        Ok(Outbound::LibraryBegin {
            r#gen: self.generation,
            demo: false,
            counts: LibCounts {
                artists: library.artists.len() as u32,
                albums: library.albums.len() as u32,
                songs: library.songs.len() as u32,
                playlists: library.playlists.len() as u32,
            },
        })
    }

    pub(crate) fn has_pages(&self) -> bool {
        !self.pages.is_empty()
    }

    pub(crate) fn drain_pages(&mut self, outbound: &mut Vec<Outbound>) {
        let count = self.pages.len().min(PAGES_PER_CALL);
        outbound.extend(self.pages.drain(..count));
    }
}

#[derive(Default)]
struct Page {
    artists: Vec<LibArtist>,
    albums: Vec<LibAlbum>,
    songs: Vec<LibSong>,
    playlists: Vec<LibPlaylist>,
}

impl Page {
    fn into_message(self, generation: u32, seq: u32, last: bool) -> Outbound {
        Outbound::LibraryPage {
            r#gen: generation,
            seq,
            last,
            artists: self.artists,
            albums: self.albums,
            songs: self.songs,
            playlists: self.playlists,
        }
    }
}

struct Pager {
    generation: u32,
    /// Real frame size including the prefix and an envelope at maximum width.
    base: usize,
    bytes: usize,
    page: Page,
    queue: VecDeque<Outbound>,
}

impl Pager {
    fn new(generation: u32) -> Result<Self, IpcError> {
        let base =
            banana_ipc::encode(&Page::default().into_message(generation, u32::MAX, false))?.len();
        Ok(Self {
            generation,
            base,
            bytes: base,
            page: Page::default(),
            queue: VecDeque::new(),
        })
    }

    fn item_budget(&self) -> usize {
        PAGE_BYTES - self.base
    }

    fn add<T: serde::Serialize>(
        &mut self,
        item: T,
        field: impl Fn(&mut Page) -> &mut Vec<T>,
    ) -> Result<(), IpcError> {
        let bytes = json_len(&item)?;
        if bytes > self.item_budget() {
            return Err(IpcError::TooLarge);
        }
        // Empty arrays are always present. An item adds its exact JSON bytes
        // and a comma if the same array already has an item.
        let comma = usize::from(!field(&mut self.page).is_empty());
        if self.bytes + bytes + comma > PAGE_BYTES {
            self.flush(false)?;
            self.bytes += bytes;
        } else {
            self.bytes += bytes + comma;
        }
        field(&mut self.page).push(item);
        Ok(())
    }

    fn flush(&mut self, last: bool) -> Result<(), IpcError> {
        let seq = self.queue.len() as u32;
        let page = std::mem::take(&mut self.page);
        let message = page.into_message(self.generation, seq, last);
        if banana_ipc::encode(&message)?.len() > PAGE_BYTES {
            return Err(IpcError::TooLarge);
        }
        self.queue.push_back(message);
        self.bytes = self.base;
        Ok(())
    }

    fn finish(mut self) -> Result<VecDeque<Outbound>, IpcError> {
        self.flush(true)?;
        Ok(self.queue)
    }
}

/// Core owns the full queue. A single snapshot can only carry the prefix
/// that fits IPC; `upcoming_count` still describes the whole queue.
pub(crate) fn snapshot(snapshot: QueueSnapshot) -> Outbound {
    let mut message = Outbound::Snapshot(snapshot);
    let (mut picks, mut lane, mut tail) = match &mut message {
        Outbound::Snapshot(QueueSnapshot::Open {
            picks, lane, tail, ..
        }) => (
            std::mem::take(picks),
            std::mem::take(lane),
            std::mem::take(tail),
        ),
        _ => return message,
    };
    let mut budget = message_budget(&message);
    fit_prefix(&mut picks, &mut budget);
    fit_prefix(&mut lane, &mut budget);
    fit_prefix(&mut tail, &mut budget);
    if let Outbound::Snapshot(QueueSnapshot::Open {
        picks: p,
        lane: l,
        tail: t,
        ..
    }) = &mut message
    {
        *p = picks;
        *l = lane;
        *t = tail;
    }
    message
}

fn message_budget(empty: &Outbound) -> usize {
    banana_ipc::encode(empty).map_or(0, |frame| MAX_FRAME_BYTES + 4 - frame.len())
}

fn fit_prefix<T: serde::Serialize>(items: &mut Vec<T>, budget: &mut usize) {
    let mut count = 0;
    for (index, item) in items.iter().enumerate() {
        let Ok(bytes) = json_len(item) else { break };
        let Some(remaining) = budget.checked_sub(bytes + usize::from(index != 0)) else {
            break;
        };
        *budget = remaining;
        count += 1;
    }
    if count != items.len() {
        // Preserve queue order across arrays: callers must not show later
        // entries after the first one which did not fit.
        *budget = 0;
        items.truncate(count);
    }
}

fn json_len(item: &impl serde::Serialize) -> Result<usize, IpcError> {
    Ok(serde_json::to_vec(item)
        .map_err(|_| IpcError::Schema)?
        .len())
}

/// The page cannot merge partial collection rows. Fit the longest prefix of
/// references in a single row; all song records still travel in song pages.
fn limit_song_ids<T: serde::Serialize>(
    item: &mut T,
    ids: impl Fn(&mut T) -> &mut Vec<LibId>,
    budget: usize,
) -> Result<(), IpcError> {
    let mut song_ids = std::mem::take(ids(item));
    let mut remaining = budget
        .checked_sub(json_len(item)?)
        .ok_or(IpcError::TooLarge)?;
    fit_prefix(&mut song_ids, &mut remaining);
    *ids(item) = song_ids;
    Ok(())
}
