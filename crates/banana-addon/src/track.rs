//! An add-on's track, and how it becomes a Banana [`TrackMeta`].
//!
//! Identities stay provider-qualified. A SoundCloud track becomes `TrackIdentity::SoundCloud(Permalink)`: the same
//! identity as a pasted link or an official search result, so the same song is the same song whichever path found it,
//! and it plays through the official Widget with SoundCloud's own credit. A track of another source is named by its
//! add-on source and id, and only the add-on can play it: without `play` it is left out, so nothing unplayable reaches
//! the page.

use crate::browse::{AddonCredit, clean_date, spotify_id};
use banana_core::{
    ids::{AddonTrackRef, TrackIdentity},
    soundcloud::Permalink,
    track::{PlainText, TrackMeta},
};
use serde::{Deserialize, Serialize};

/// Text fields, in bytes.
const MAX_TEXT_BYTES: usize = 512;
const MAX_ID_BYTES: usize = 200;
pub(crate) const MAX_DURATION_MS: u32 = 24 * 60 * 60 * 1000;

/// A track as an add-on sends it. Nothing in it is trusted until [`to_track_meta`] checked it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddonTrack {
    /// The add-on's own id for the track, such as `spotify:track:...`.
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u32>,
    /// The track's public page. Required for SoundCloud.
    #[serde(default)]
    pub permalink: Option<String>,
    /// The track's cover. Only an address on a host the desktop allows for the source is ever fetched.
    #[serde(default)]
    pub artwork_url: Option<String>,
    /// The credited artists, each with the reference that opens their page. Needs `artists` in [`crate::FEATURES`].
    #[serde(default)]
    pub artists: Vec<AddonCredit>,
    /// The day it came out, as its publisher says: `YYYY-MM-DD`, or only the month or year. Needs `trackDates` in
    /// [`crate::FEATURES`].
    #[serde(default)]
    pub release_date: Option<String>,
    /// The day it was put on the service, in the same form. Not a release date: an old song can be uploaded today. Needs
    /// `trackDates` in [`crate::FEATURES`].
    #[serde(default)]
    pub upload_date: Option<String>,
    /// The recording's ISRC, when the service gives one. Only Listen together reads it, to find the same recording on
    /// another service; one that is not twelve letters and digits is ignored. Needs `isrc` in [`crate::FEATURES`].
    #[serde(default)]
    pub isrc: Option<String>,
    /// The service verified the account that uploaded it. Only Listen together reads it, because anyone can take an
    /// artist's name. Needs `uploaderVerified` in [`crate::FEATURES`].
    #[serde(default)]
    pub uploader_verified: bool,
}

impl AddonTrack {
    /// [`AddonTrack::isrc`] in its one form: two letters, three letters or digits, seven digits, upper case.
    pub fn checked_isrc(&self) -> Option<&str> {
        let code = self.isrc.as_deref()?;
        let bytes = code.as_bytes();
        let fine = bytes.len() == 12
            && bytes[..2].iter().all(u8::is_ascii_uppercase)
            && bytes[2..5]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && bytes[5..].iter().all(u8::is_ascii_digit);
        fine.then_some(code)
    }
}

/// The day of a track as the page gets it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderDate {
    /// `YYYY-MM-DD`, `YYYY-MM` or `YYYY`. The host has checked that it exists.
    pub day: String,
    /// True when it is only the day of the upload. Left out for a release date.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub uploaded: bool,
}

/// The release date of a track, or the day of its upload when it has none. A day that does not exist counts as none and
/// never costs the track.
pub fn to_date(track: &AddonTrack) -> Option<ProviderDate> {
    let date = |value: &Option<String>, uploaded| {
        let day = clean_date(value.as_deref()?)?;
        Some(ProviderDate { day, uploaded })
    };
    date(&track.release_date, false).or_else(|| date(&track.upload_date, true))
}

fn text(value: &str) -> Option<PlainText> {
    let value = value.trim();
    if value.is_empty() || value.len() > MAX_TEXT_BYTES {
        return None;
    }
    let clean = PlainText::sanitize(value);
    (!clean.as_str().is_empty()).then_some(clean)
}

fn track_id(source: &str, value: &str) -> bool {
    if source == "spotify" {
        return spotify_id(value, "track").is_some();
    }
    (1..=MAX_ID_BYTES).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'.' | b'_' | b'/' | b'-'))
}

/// The Banana track for an add-on's track of `source`, or `None` when it fails a check or nothing can play it: a track
/// of a source other than SoundCloud needs an add-on that `plays`. A track never gets a blank artist: credit is
/// required.
pub fn to_track_meta(source: &str, track: &AddonTrack, plays: bool) -> Option<TrackMeta> {
    if !track_id(source, &track.id) {
        return None;
    }
    let title = text(&track.title)?;
    let artist = text(&track.artist)?;
    // The album is optional, so a blank or oversized one is left out instead of costing the whole track.
    let album = track.album.as_deref().and_then(text);
    let duration_ms = track
        .duration_ms
        .filter(|ms| (1..=MAX_DURATION_MS).contains(ms));
    let identity = match source {
        "soundcloud" => {
            let link = Permalink::parse(track.permalink.as_deref()?).ok()?;
            if link.is_playlist() {
                return None;
            }
            TrackIdentity::SoundCloud(link)
        }
        _ if plays => TrackIdentity::Addon(AddonTrackRef::new(source, &track.id).ok()?),
        _ => return None,
    };
    Some(TrackMeta {
        identity,
        library_id: None,
        title,
        artist,
        album,
        duration_ms,
    })
}
