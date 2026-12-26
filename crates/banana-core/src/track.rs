//! FROZEN SHARED CONTRACT. Changes only through a separate PR to main.

use crate::ids::{LibraryId, SourceId, TrackIdentity};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

pub const MAX_TEXT_BYTES: usize = 1024;

/// Literal display text (titles, artist and album names). Not HTML. The UI
/// must still escape it. `<`, `>`, `&` and quotes are kept as typed.
/// Copies share the text: a big library names the same artist and album in
/// many places.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct PlainText(Arc<str>);

impl PlainText {
    /// Removes control characters (keeps none), trims, truncates to
    /// MAX_TEXT_BYTES on a char boundary. Never strips tags or decodes entities.
    pub fn sanitize(s: &str) -> Self {
        let cleaned: String = s.chars().filter(|c| !c.is_control()).collect();
        let trimmed = cleaned.trim();
        let mut end = trimmed.len().min(MAX_TEXT_BYTES);
        while !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        Self(trimmed[..end].into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for PlainText {
    fn from(s: String) -> Self {
        Self::sanitize(&s)
    }
}

impl From<PlainText> for String {
    fn from(v: PlainText) -> String {
        v.as_str().to_owned()
    }
}

impl fmt::Display for PlainText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackMeta {
    pub identity: TrackIdentity,
    /// Library item ID when the track came from the listener's library.
    pub library_id: Option<LibraryId>,
    pub title: PlainText,
    pub artist: PlainText,
    pub album: Option<PlainText>,
    pub duration_ms: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceKind {
    Playlist,
    Album,
    Library,
    Liked,
    Search,
    Artist,
}

/// A collection that can fill the "Playing from" lane.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRef {
    pub kind: SourceKind,
    pub id: SourceId,
    pub title: PlainText,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_of_a_name_share_their_text_and_read_the_same_from_json() {
        let name = PlainText::sanitize("  Paper Kites\u{7} ");
        assert_eq!(name.as_str(), "Paper Kites");
        assert_eq!(name.clone().as_str().as_ptr(), name.as_str().as_ptr());
        let json = serde_json::to_string(&name).unwrap();
        assert_eq!(json, "\"Paper Kites\"");
        assert_eq!(serde_json::from_str::<PlainText>(&json).unwrap(), name);
        assert_eq!(String::from(name), "Paper Kites");
    }
}
