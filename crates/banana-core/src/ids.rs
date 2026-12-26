//! FROZEN SHARED CONTRACT. Changes only through a separate PR to main.
//! Identity vocabulary shared by every Banana crate.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::Arc;

/// Session-unique identifier of ONE queue occurrence. Never reused, never
/// derived from a title or a row number. Allocated only by `EntryIdAllocator`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EntryId(u64);

impl EntryId {
    /// For IPC decoding and test fixtures only. Production code allocates.
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Monotonic allocator. Starts at 1. One allocator per signed-in session;
/// it is replaced (not reset) on account wipe so old IDs can never collide.
#[derive(Debug)]
pub struct EntryIdAllocator {
    next: u64,
}

impl EntryIdAllocator {
    pub const fn new() -> Self {
        Self { next: 1 }
    }
    pub fn allocate(&mut self) -> EntryId {
        let id = EntryId(self.next);
        self.next = self.next.checked_add(1).expect("EntryId space exhausted");
        id
    }
}

impl Default for EntryIdAllocator {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("identifier is empty")]
    Empty,
    #[error("identifier is longer than {max} bytes")]
    TooLong { max: usize },
    #[error("identifier contains a character outside printable ASCII")]
    InvalidChar,
}

pub const MAX_ID_BYTES: usize = 128;

fn validate_id(s: &str) -> Result<(), IdError> {
    if s.is_empty() {
        return Err(IdError::Empty);
    }
    if s.len() > MAX_ID_BYTES {
        return Err(IdError::TooLong { max: MAX_ID_BYTES });
    }
    if !s.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(IdError::InvalidChar);
    }
    Ok(())
}

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(s: impl Into<String>) -> Result<Self, IdError> {
                let s = s.into();
                validate_id(&s)?;
                Ok(Self(s))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(s: String) -> Result<Self, IdError> {
                Self::new(s)
            }
        }

        impl From<$name> for String {
            fn from(v: $name) -> String {
                v.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(
    /// Apple Music catalog song ID (identifies a recording).
    CatalogId
);
string_id!(
    /// Apple Music library item ID (for example `i.AbC123`).
    LibraryId
);
string_id!(
    /// Apple storefront code (the account's regional catalog), for example `us`.
    StorefrontId
);
string_id!(
    /// Opaque local account handle. Never an Apple user token or e-mail.
    AccountId
);
string_id!(
    /// Apple ID of a playlist, album or other collection.
    SourceId
);

/// Banana-local file identifier derived from the first 16 bytes of a path digest. Copies share the text: a big library
/// names each song in many places.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LocalId(Arc<str>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("local identifier must be l. followed by 32 lowercase hex digits")]
pub struct LocalIdError;

impl LocalId {
    pub fn parse(s: &str) -> Result<Self, LocalIdError> {
        validate_local_id(s)?;
        Ok(Self(s.into()))
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(format!("l.{:032x}", u128::from_be_bytes(bytes)).into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&LocalId> for Arc<str> {
    fn from(id: &LocalId) -> Self {
        Arc::clone(&id.0)
    }
}

fn validate_local_id(s: &str) -> Result<(), LocalIdError> {
    match s.strip_prefix("l.") {
        Some(hex)
            if hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            Ok(())
        }
        _ => Err(LocalIdError),
    }
}

impl TryFrom<String> for LocalId {
    type Error = LocalIdError;

    fn try_from(s: String) -> Result<Self, LocalIdError> {
        validate_local_id(&s)?;
        Ok(Self(s.into()))
    }
}

impl From<LocalId> for String {
    fn from(id: LocalId) -> Self {
        id.as_str().to_owned()
    }
}

impl fmt::Display for LocalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Longest id an add-on may give one of its tracks, in bytes.
pub const MAX_ADDON_TRACK_ID_BYTES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not an add-on track")]
pub struct AddonTrackError;

/// A track of an add-on's source, such as Spotify: the source, and the add-on's own id for the track. It plays only
/// through an add-on that plays that source.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "RawAddonTrackRef", into = "RawAddonTrackRef")]
pub struct AddonTrackRef {
    source: String,
    id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAddonTrackRef {
    source: String,
    id: String,
}

impl AddonTrackRef {
    /// `source` is a lowercase letter, then 1 to 23 lowercase letters or digits. The sources Banana serves itself
    /// (`apple`, `local`, `soundcloud`) have identities of their own and are refused. `id` is 1 to
    /// [`MAX_ADDON_TRACK_ID_BYTES`] bytes of letters, digits and `:._/-`.
    pub fn new(source: &str, id: &str) -> Result<Self, AddonTrackError> {
        let bytes = source.as_bytes();
        let source_ok = (2..=24).contains(&bytes.len())
            && bytes[0].is_ascii_lowercase()
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            && !matches!(source, "apple" | "local" | "soundcloud");
        let id_ok = (1..=MAX_ADDON_TRACK_ID_BYTES).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":._/-".contains(&b));
        if !(source_ok && id_ok) {
            return Err(AddonTrackError);
        }
        Ok(Self {
            source: source.to_owned(),
            id: id.to_owned(),
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

impl TryFrom<RawAddonTrackRef> for AddonTrackRef {
    type Error = AddonTrackError;

    fn try_from(raw: RawAddonTrackRef) -> Result<Self, AddonTrackError> {
        Self::new(&raw.source, &raw.id)
    }
}

impl From<AddonTrackRef> for RawAddonTrackRef {
    fn from(track: AddonTrackRef) -> Self {
        Self {
            source: track.source,
            id: track.id,
        }
    }
}

/// How a recording is identified for overlap checks.
/// Rule: `Catalog` whenever Apple supplies a catalog ID (including library
/// items that map to the catalog); `LibraryUpload` only when it does not.
/// Never constructed from titles, artists, durations or row numbers.
/// JSON uses the keys `catalog`, `libraryUpload`, `local`, `soundCloud` and `addon`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackIdentity {
    Catalog(CatalogId),
    LibraryUpload(LibraryId),
    Local(LocalId),
    SoundCloud(crate::soundcloud::Permalink),
    Addon(AddonTrackRef),
}

impl TrackIdentity {
    /// Returns `None` when Apple supplied neither ID. Such an item must be
    /// rejected at the API boundary and never enter the queue.
    pub fn from_apple(catalog: Option<CatalogId>, library: Option<LibraryId>) -> Option<Self> {
        match (catalog, library) {
            (Some(c), _) => Some(Self::Catalog(c)),
            (None, Some(l)) => Some(Self::LibraryUpload(l)),
            (None, None) => None,
        }
    }
}

#[cfg(test)]
mod addon_track_tests {
    use super::*;

    #[test]
    fn an_add_on_track_keeps_its_source_and_id_on_the_wire() {
        let identity = TrackIdentity::Addon(
            AddonTrackRef::new("spotify", "spotify:track:4uLU6hMCjMI75M1A2tKUQC").unwrap(),
        );
        let json = serde_json::to_string(&identity).unwrap();
        assert_eq!(
            json,
            r#"{"addon":{"source":"spotify","id":"spotify:track:4uLU6hMCjMI75M1A2tKUQC"}}"#
        );
        assert_eq!(
            serde_json::from_str::<TrackIdentity>(&json).unwrap(),
            identity
        );
    }

    #[test]
    fn a_source_banana_serves_itself_and_a_malformed_part_are_refused() {
        let long_id = "a".repeat(MAX_ADDON_TRACK_ID_BYTES);
        assert!(AddonTrackRef::new("spotify", &long_id).is_ok());
        assert!(AddonTrackRef::new("s2", "a._/-:").is_ok());
        for (source, id) in [
            ("soundcloud", "1"),
            ("apple", "1"),
            ("local", "1"),
            ("s", "1"),
            ("Spotify", "1"),
            ("2fm", "1"),
            ("spot-ify", "1"),
            ("abcdefghijklmnopqrstuvwxy", "1"),
            ("spotify", ""),
            ("spotify", "a b"),
            ("spotify", "a?b"),
            ("spotify", &format!("{long_id}a")),
        ] {
            assert_eq!(
                AddonTrackRef::new(source, id),
                Err(AddonTrackError),
                "{source} {id}"
            );
        }
        for json in [
            r#"{"addon":{"source":"soundcloud","id":"1"}}"#,
            r#"{"addon":{"source":"spotify","id":"1","url":"x"}}"#,
            r#"{"addon":{"source":"spotify"}}"#,
        ] {
            assert!(
                serde_json::from_str::<TrackIdentity>(json).is_err(),
                "{json}"
            );
        }
    }
}
