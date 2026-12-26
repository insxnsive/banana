use crate::ids::EntryId;
use crate::track::TrackMeta;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowRev(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSlot {
    pub entry: EntryId,
    pub track: TrackMeta,
}

/// Current plus the next two entries in actual order. Sent after every change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerWindow {
    pub rev: WindowRev,
    pub current: Option<WindowSlot>,
    pub next: [Option<WindowSlot>; 2],
    pub playing: bool,
    pub position_ms: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase", tag = "type")]
#[expect(
    clippy::large_enum_variant,
    reason = "the public contract carries these values inline"
)]
pub enum PlayerCommand {
    LoadWindow(PlayerWindow),
    Play,
    Pause,
    Seek {
        position_ms: u32,
    },
    SetVolume {
        percent: u8,
        muted: bool,
    },
    /// Drops all account media session data in the player.
    ResetSession,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnavailableReason {
    NotInStorefront,
    UploadUnavailable,
    Restricted,
    SubscriptionInactive,
    AuthorizationExpired,
    Connection,
    Unknown,
    FileMissing,
    UnsupportedFormat,
    DecodeFailed,
    OutputUnavailable,
    /// Another app holds the sound output for itself, so nothing else can play on it.
    OutputBusy,
    SoundCloudUnavailable,
    /// SoundCloud plays only a preview of the song.
    SoundCloudPreview,
    /// The add-on that plays this source is off, stopped or could not play the track.
    AddonUnavailable,
}

impl UnavailableReason {
    /// Whether the reason is about this one song, so that the next one may well play. The others stop every song of the same
    /// player: no connection, no sign-in, no subscription, no sound output, no add-on.
    pub fn is_of_the_song(self) -> bool {
        match self {
            Self::NotInStorefront
            | Self::UploadUnavailable
            | Self::Restricted
            | Self::Unknown
            | Self::FileMissing
            | Self::UnsupportedFormat
            | Self::DecodeFailed
            // SoundCloud gives no reason of its own: see `MAX_FAILS_IN_A_ROW` in the session.
            | Self::SoundCloudUnavailable
            | Self::SoundCloudPreview => true,
            Self::SubscriptionInactive
            | Self::AuthorizationExpired
            | Self::Connection
            | Self::OutputUnavailable
            | Self::OutputBusy
            | Self::AddonUnavailable => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase", tag = "type")]
pub enum PlayerReport {
    Ready,
    Accepted {
        rev: WindowRev,
        entry: EntryId,
    },
    Rejected {
        rev: WindowRev,
        entry: EntryId,
        reason: UnavailableReason,
    },
    /// `entry` fades in over the end of the song before it, for this long from its start. Comes just before its `Started`,
    /// and once more with zero when the mix is over or was cut short. Only the native engine produces it.
    Crossfade {
        entry: EntryId,
        duration_ms: u32,
    },
    Started {
        entry: EntryId,
    },
    /// The Apple song that was playing or starting is loaded again by its engine, or the player of an add-on's song starts
    /// again under it. Its place stands still, and a new `Started` follows once it plays.
    Loading {
        entry: EntryId,
    },
    Duration {
        entry: EntryId,
        duration_ms: u32,
    },
    /// The SoundCloud widget moved to another sound inside a playlist. Credit
    /// goes to that sound's uploader; `permalink` is its public page when the
    /// widget gave a valid one. Only the native widget transport produces it.
    Sound {
        entry: EntryId,
        title: crate::track::PlainText,
        uploader: crate::track::PlainText,
        permalink: Option<crate::soundcloud::Permalink>,
    },
    Position {
        entry: EntryId,
        position_ms: u32,
    },
    /// The Apple song that started is waiting for sound (MusicKit loading, waiting, stalled or seeking) with `held`
    /// true, and plays again with `held` false. Playback stays started: only the page's clock stops, so the lyrics wait
    /// with the sound. Only the native Apple engine produces it.
    Held {
        entry: EntryId,
        held: bool,
    },
    Paused {
        entry: EntryId,
        position_ms: u32,
    },
    /// Something outside Banana paused the song: the listener in the Spotify app, or another device that took over. Unlike
    /// [`PlayerReport::Paused`] it counts while the queue wants sound. Only Banana's player for Soloist produces it.
    PausedElsewhere {
        entry: EntryId,
        position_ms: u32,
    },
    Ended {
        entry: EntryId,
    },
    Failed {
        entry: EntryId,
        reason: UnavailableReason,
    },
    /// The engine process or window was recreated and lost its state.
    EngineRestarted,
}

/// What the UI shows per row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum Availability {
    /// Outside the 3-slot window. Placement acknowledged only.
    Queued,
    /// Inside the window, waiting for the engine ("Checking queue...").
    Checking,
    Confirmed,
    /// Row stays visible with reason, Skip and Retry.
    Unavailable {
        reason: UnavailableReason,
    },
}
