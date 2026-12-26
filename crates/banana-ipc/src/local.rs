//! Local collection data shared with the host without exposing file paths.

use crate::{LibAlbum, LibArtist, LibId, LibPlaylist, LibSong};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A local catalog with songs sorted by id for lookup. Collection order is
/// independent of storage order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLibrary {
    pub artists: Vec<LibArtist>,
    pub albums: Vec<LibAlbum>,
    pub songs: Vec<LibSong>,
    pub playlists: Vec<LibPlaylist>,
    pub artist_order: BTreeMap<LibId, Vec<LibId>>,
    pub library_order: Vec<LibId>,
}

impl LocalLibrary {
    pub fn song(&self, id: &str) -> Option<&LibSong> {
        let index = self
            .songs
            .binary_search_by(|song| song.id.as_str().cmp(id))
            .ok()?;
        self.songs.get(index)
    }

    pub fn album_song_order(&self, id: &str) -> Option<&[LibId]> {
        self.albums
            .iter()
            .find(|album| album.id == id)
            .map(|album| album.song_ids.as_slice())
    }

    pub fn artist_song_order(&self, id: &str) -> Option<&[LibId]> {
        self.artist_order.get(id).map(Vec::as_slice)
    }

    pub fn library_song_order(&self) -> &[LibId] {
        &self.library_order
    }
}
