//! Library data delivered to the desktop page.

use banana_core::{
    ids::{LocalId, TrackIdentity},
    track::PlainText,
};
use serde::{Deserialize, Serialize, Serializer};
use std::{borrow::Borrow, collections::BTreeMap, ops::Deref, sync::Arc};

/// The id of a song, an album or an artist of the library. Copies share the text: each song's id is in the lists of its
/// album, its artist and the whole library, and in the tables that find it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(from = "String")]
pub struct LibId(Arc<str>);

impl LibId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for LibId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl Deref for LibId {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for LibId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<&str> for LibId {
    fn from(id: &str) -> Self {
        Self(id.into())
    }
}

impl From<String> for LibId {
    fn from(id: String) -> Self {
        Self(id.into())
    }
}

impl From<&LocalId> for LibId {
    fn from(id: &LocalId) -> Self {
        Self(id.into())
    }
}

impl PartialEq<str> for LibId {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for LibId {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibCounts {
    pub artists: u32,
    pub albums: u32,
    pub songs: u32,
    pub playlists: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySnapshot {
    pub demo: bool,
    pub artists: Vec<LibArtist>,
    pub albums: Vec<LibAlbum>,
    pub songs: Vec<LibSong>,
    pub playlists: Vec<LibPlaylist>,
    pub related: BTreeMap<LibId, Vec<LibId>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibArtist {
    pub id: LibId,
    pub name: PlainText,
    pub avatar: [String; 3],
    pub banner: Option<LibBanner>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibBanner {
    pub sky: String,
    pub sun: String,
    pub hill: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibAlbum {
    pub id: LibId,
    pub title: PlainText,
    pub artist_id: LibId,
    pub released: String,
    pub genre: PlainText,
    pub added: String,
    pub cover: Vec<String>,
    pub song_ids: Vec<LibId>,
    pub collection: bool,
    /// The files' own release type tag says single or EP. An album without that tag is never guessed to be one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibSong {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genre_names: Vec<PlainText>,
    pub id: LibId,
    pub title: PlainText,
    pub artist_id: LibId,
    /// Who performs the song, when that is not the album's artist (`artist_id`), as on a compilation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performer: Option<PlainText>,
    pub album_id: LibId,
    pub duration_ms: u32,
    pub identity: TrackIdentity,
    /// Why Banana cannot play this local file, when the scan can tell: `opusSurround` for Opus with more than two channels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unplayable: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibPlaylist {
    pub id: String,
    pub title: PlainText,
    pub cover: Vec<String>,
    pub song_ids: Vec<LibId>,
}
