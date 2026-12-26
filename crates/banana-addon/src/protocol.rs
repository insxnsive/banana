//! The stdio protocol between Banana and an add-on process.
//!
//! Each frame is a 4-byte little-endian length, then that many bytes of UTF-8 JSON: one object with a `type`. Unknown
//! types and unknown fields are refused both ways, so any change goes through [`PROTOCOL`] or [`FEATURES`]. Each request
//! carries an `id` Banana chose and gets exactly one answer with that `id`.
//!
//! Signing in is a browser step the sandbox cannot take. The older flow has the add-on answer `signIn` with a link and
//! usually a code, and Banana asks for `status` until the account answer says it is signed in or drops the link.
//!
//! A newer add-on can instead answer `signIn` with `signInWindow: true`. Banana then opens its own SoundCloud sign-in
//! window and hands the resulting web session token to the add-on in an `accountToken` frame over standard input. The
//! add-on answers that frame with an `account` answer. Older peers never see the new field or frame: the add-on checks
//! Banana's version in `hello` before it offers the window flow, and Banana uses it only when an add-on asks for it.

use crate::browse::{
    AddonArtist, AddonCollection, AddonCollectionSummary, MAX_APPEARS_ON, MAX_COLLECTIONS,
    MAX_CREDITS, is_cursor,
};
use crate::manifest::Capability;
use crate::track::{AddonTrack, MAX_DURATION_MS};
use serde::{Deserialize, Serialize, Serializer};
use std::fmt;
use std::io::{self, Read, Write};
use zeroize::Zeroizing;

pub const PROTOCOL: u32 = 1;
/// The environment variable that tells an add-on which optional fields this Banana reads.
pub const FEATURES_ENV: &str = "BANANA_ADDON_FEATURES";
/// The words in [`FEATURES_ENV`], with a space between them. An add-on sends such a field only when its word is there,
/// because a Banana that does not know the field stops the add-on. It is not part of `hello`: released add-ons refuse a
/// `hello` with a field they do not know, and ignore a variable.
///
/// - `artists`: `artists` on a track, a collection summary and a collection.
/// - `releaseDate`: `releaseDate` on a collection summary and a collection.
/// - `trackDates`: `releaseDate` and `uploadDate` on a track.
/// - `appearsOn`: `appearsOn` on a collection summary of an `artist` answer.
/// - `playbackReason`: `reason` on a `failed` `playback` event.
/// - `artistBanner`: `bannerUrl` on the `artist` of an `artist` answer.
/// - `outputReason`: the reasons `outputBusy` and `noOutput` on a `failed` `playback` event, with `playbackReason`.
/// - `isrc`: `isrc` on a track.
/// - `uploaderVerified`: `uploaderVerified` on a track.
pub const FEATURES: &str = "artists releaseDate trackDates appearsOn playbackReason artistBanner outputReason isrc uploaderVerified";
/// The largest frame an add-on may send.
pub const MAX_FROM_ADDON: usize = 1024 * 1024;
/// The largest frame Banana sends.
pub const MAX_TO_ADDON: usize = 64 * 1024;
/// The most tracks one answer may hold.
pub const MAX_TRACKS: usize = 50;
/// The most artists one `catalog` answer may hold.
pub const MAX_SEARCH_ARTISTS: usize = 10;
/// The most albums and playlists together one `catalog` answer may hold.
pub const MAX_SEARCH_COLLECTIONS: usize = 10;
/// A search query, trimmed, in bytes.
pub const MAX_QUERY_BYTES: usize = 120;
/// Requests out at once for one add-on.
pub const MAX_IN_FLIGHT: usize = 4;
/// A sign-in link, in bytes.
pub const MAX_AUTH_URL_BYTES: usize = 500;
/// A sign-in code, in characters.
pub const MAX_USER_CODE_CHARS: usize = 32;
/// A web session token handed to an add-on, in bytes.
pub const MAX_ACCOUNT_TOKEN_BYTES: usize = 4096;

/// A web session token on its way to an add-on. It zeroizes its bytes when dropped and never shows them in `Debug`.
/// It serializes as a plain JSON string inside `accountToken`, and that frame goes only to the add-on's standard input.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountToken(Zeroizing<String>);

impl AccountToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for AccountToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountToken(<redacted>)")
    }
}

impl Serialize for AccountToken {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.expose())
    }
}

/// Whether `token` may be carried in `accountToken`: 1 to [`MAX_ACCOUNT_TOKEN_BYTES`] printable ASCII bytes with no
/// spaces or control characters.
pub fn is_account_token(token: &str) -> bool {
    (1..=MAX_ACCOUNT_TOKEN_BYTES).contains(&token.len())
        && token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// Numeric dotted version comparison. A suffix after `-` or `+` is ignored. Missing parts count as zero.
pub fn version_at_least(version: &str, minimum: &str) -> bool {
    fn parts(value: &str) -> Option<Vec<u64>> {
        let core = value.trim().split(['-', '+']).next()?;
        if core.is_empty() {
            return None;
        }
        core.split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect()
    }
    let (Some(mut have), Some(mut need)) = (parts(version), parts(minimum)) else {
        return false;
    };
    let len = have.len().max(need.len());
    have.resize(len, 0);
    need.resize(len, 0);
    have >= need
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Whether `url` may be shown as a sign-in link and opened in the user's browser: `https`, a host with no user name in
/// front, and only characters that need no quoting anywhere on the way to the browser.
pub fn is_sign_in_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    url.len() <= MAX_AUTH_URL_BYTES
        && url
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#=&%+".contains(&b))
        && host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
}

fn is_user_code(code: &str) -> bool {
    (1..=MAX_USER_CODE_CHARS).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b' '))
}

/// Banana to the add-on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HostMessage {
    Hello {
        protocol: u32,
        banana: String,
        /// True when Banana will open its sign-in window for this add-on and send `accountToken`. Sent only as `true`
        /// and left out otherwise, so an add-on that rejects unknown fields reads the same `hello` as before.
        #[serde(skip_serializing_if = "is_false")]
        sign_in_window: bool,
    },
    Search {
        id: u32,
        query: String,
    },
    /// Asks an add-on with `catalogSearch` for the artists, albums and playlists of `query`. It goes out next to the
    /// `Search` for the tracks and neither waits for the other.
    CatalogSearch {
        id: u32,
        query: String,
    },
    Resolve {
        id: u32,
        url: String,
    },
    Artist {
        id: u32,
        #[serde(rename = "ref")]
        target: String,
    },
    Collection {
        id: u32,
        #[serde(rename = "ref")]
        target: String,
    },
    /// Songs similar to one track, named by its link. Only for an add-on whose `hello` listed `related`. Answered with
    /// `results`.
    Related {
        id: u32,
        #[serde(rename = "ref")]
        target: String,
    },
    /// One page of all an artist's tracks, newest first. Only for an add-on whose `hello` listed `browseTracks`.
    /// `cursor` is absent for the first page, and otherwise the `next` of the page before.
    ArtistTracks {
        id: u32,
        #[serde(rename = "ref")]
        target: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    /// One page of a list of the signed-in account. Only for an add-on whose `hello` listed `library`, and only while its
    /// account is signed in. `cursor` works as in `artistTracks`.
    Library {
        id: u32,
        list: LibraryList,
        #[serde(skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },
    /// One shelf of Banana's Home. Only for an add-on whose `hello` listed `home`. The account shelves are asked for only
    /// while its account is signed in.
    Home {
        id: u32,
        shelf: HomeShelf,
    },
    Account {
        id: u32,
        action: AccountAction,
    },
    /// Hands the add-on the web session token Banana captured in its own sign-in window. Sent only after the add-on
    /// answered `signIn` with `signInWindow: true`, so older add-ons and other providers never receive it. The add-on
    /// answers with an `account` message carrying the same `id`.
    AccountToken {
        id: u32,
        token: AccountToken,
    },
    /// Start a track. `id` names this play: every later playback message and event carries it.
    Play {
        id: u32,
        track: String,
        position_ms: u32,
    },
    Pause {
        id: u32,
    },
    Resume {
        id: u32,
    },
    Stop {
        id: u32,
    },
    Seek {
        id: u32,
        position_ms: u32,
    },
    Volume {
        id: u32,
        percent: u8,
    },
    /// Only to an add-on with `listen`: a song is heard from `positionMs`. `id` names this play, and the four messages
    /// below carry it. `startedAt` is in seconds since 1970. `nowPlaying` asks the add-on to show it as what plays now
    /// too; Banana always sends true. None of these has an answer.
    ListenStart {
        id: u32,
        title: String,
        artist: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        album: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u32>,
        position_ms: u32,
        started_at: u64,
        now_playing: bool,
    },
    ListenPause {
        id: u32,
        position_ms: u32,
    },
    ListenResume {
        id: u32,
        position_ms: u32,
    },
    /// The position moved from `fromMs` to `positionMs` without the part between being heard.
    ListenSeek {
        id: u32,
        from_ms: u32,
        position_ms: u32,
    },
    ListenEnd {
        id: u32,
        position_ms: u32,
    },
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountAction {
    Status,
    SignIn,
    SignOut,
}

/// The rows of playlists a `picks` shelf holds, and the playlists in one.
pub const MAX_HOME_ROWS: usize = 3;
pub const MAX_HOME_PICKS: usize = 20;

/// A shelf of Home.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HomeShelf {
    /// The service's trending songs. No account.
    Trending,
    /// The playlists the service picks for everyone. No account.
    Picks,
    /// The songs the account played lately.
    Recent,
    /// New songs from the artists the account follows.
    Feed,
    /// Songs the service picks for the account.
    ForYou,
}

impl HomeShelf {
    /// True for a shelf made from what the service keeps about the account.
    pub fn needs_account(self) -> bool {
        matches!(self, Self::Recent | Self::Feed | Self::ForYou)
    }
}

/// A row of playlists under the service's own title.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddonHomeRow {
    pub title: String,
    pub collections: Vec<AddonCollectionSummary>,
}

/// A list of the signed-in account's own library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LibraryList {
    /// Liked songs.
    Likes,
    /// The account's own playlists and albums.
    Playlists,
    /// Liked playlists and albums of others.
    LikedPlaylists,
    /// Followed artists.
    Following,
}

/// The add-on to Banana.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AddonMessage {
    Hello {
        protocol: u32,
        capabilities: Vec<Capability>,
        #[serde(default)]
        name: Option<String>,
    },
    Results {
        id: u32,
        tracks: Vec<AddonTrack>,
    },
    /// The answer to `CatalogSearch`. Both lists are always there, and may be empty.
    Catalog {
        id: u32,
        artists: Vec<AddonArtist>,
        /// Albums and playlists.
        collections: Vec<AddonCollectionSummary>,
    },
    Artist {
        id: u32,
        artist: AddonArtist,
        tracks: Vec<AddonTrack>,
        collections: Vec<AddonCollectionSummary>,
    },
    Collection {
        id: u32,
        collection: AddonCollection,
        tracks: Vec<AddonTrack>,
    },
    /// A page of an artist's tracks. `next` is where the page after it starts, and absent after the last page.
    ArtistTracks {
        id: u32,
        tracks: Vec<AddonTrack>,
        #[serde(default)]
        next: Option<String>,
        /// True when the list goes on past what the add-on could reach, so a missing `next` is not the end.
        #[serde(default)]
        incomplete: bool,
    },
    /// A page of an account list. `next` and `incomplete` are as in `ArtistTracks`. `likes` fills `tracks`, `following` fills
    /// `artists`, the others fill `collections`; a list that is not the one asked for is left out.
    Library {
        id: u32,
        #[serde(default)]
        tracks: Vec<AddonTrack>,
        #[serde(default)]
        collections: Vec<AddonCollectionSummary>,
        #[serde(default)]
        artists: Vec<AddonArtist>,
        #[serde(default)]
        next: Option<String>,
        #[serde(default)]
        incomplete: bool,
    },
    /// A shelf of Home: `picks` fills `rows`, every other shelf `tracks`. An empty shelf has neither.
    Home {
        id: u32,
        #[serde(default)]
        tracks: Vec<AddonTrack>,
        #[serde(default)]
        rows: Vec<AddonHomeRow>,
    },
    Account {
        id: u32,
        signed_in: bool,
        #[serde(default)]
        display: Option<String>,
        #[serde(default)]
        needs: Option<AccountNeed>,
        /// Where the user finishes signing in. Present only while a sign-in waits for them.
        #[serde(default)]
        auth_url: Option<String>,
        /// The code to enter there.
        #[serde(default)]
        user_code: Option<String>,
        /// True when the add-on asks Banana to open its own sign-in window and send the session token in
        /// `accountToken`. Sent only to a Banana version that supports it. Absent or false is the link flow.
        #[serde(default)]
        sign_in_window: bool,
    },
    /// What the play `id` is doing. Not an answer: an add-on sends it whenever this changes, and the position while
    /// the track plays.
    Playback {
        id: u32,
        state: PlaybackState,
        position_ms: u32,
        #[serde(default)]
        duration_ms: Option<u32>,
        /// Why a `failed` play failed. Needs `playbackReason` in [`FEATURES`].
        #[serde(default)]
        reason: Option<FailReason>,
    },
    /// Only from an add-on with `listen`, and not an answer: the service no longer takes the sign-in, so the listener
    /// has to connect again.
    SignedOut {},
    Error {
        id: u32,
        code: ErrorCode,
        #[serde(default)]
        retry_after_ms: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PlaybackState {
    Playing,
    Paused,
    Ended,
    Failed,
}

/// Why a play failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FailReason {
    /// The service refused the key of the song: it refuses this account, not just this song.
    KeyRefused,
    /// Another program holds the sound output for itself (Windows says `AUDCLNT_E_DEVICE_IN_USE`).
    OutputBusy,
    /// There is no sound output.
    NoOutput,
    /// A reason this Banana does not know. Read as no reason, so a later add-on does not stop this Banana.
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccountNeed {
    Premium,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    Offline,
    RateLimited,
    NotFound,
    Unsupported,
    Failed,
    /// Nobody is signed in, or the service no longer takes the sign-in. Only in answer to `library`.
    SignedOut,
}

fn credits_fit(tracks: &[AddonTrack], collections: &[AddonCollectionSummary]) -> bool {
    tracks
        .iter()
        .all(|track| track.artists.len() <= MAX_CREDITS)
        && collections
            .iter()
            .all(|item| item.artists.len() <= MAX_CREDITS)
}

/// How many of `collections` are releases of others on an artist's page.
fn guests(collections: &[AddonCollectionSummary]) -> usize {
    collections.iter().filter(|item| item.appears_on).count()
}

impl AddonMessage {
    /// One frame's body. Anything that is not exactly one known message within its bounds is an error, and the host
    /// stops an add-on that sends one.
    pub fn decode(body: &[u8]) -> Result<Self, FrameError> {
        let message: Self = serde_json::from_slice(body).map_err(|_| FrameError::Malformed)?;
        let bounded = match &message {
            Self::Hello { name, .. } => name.as_ref().is_none_or(|name| name.chars().count() <= 60),
            Self::Results { tracks, .. } => tracks.len() <= MAX_TRACKS && credits_fit(tracks, &[]),
            Self::Catalog {
                artists,
                collections,
                ..
            } => {
                artists.len() <= MAX_SEARCH_ARTISTS
                    && collections.len() <= MAX_SEARCH_COLLECTIONS
                    && guests(collections) == 0
                    && credits_fit(&[], collections)
            }
            Self::Artist {
                tracks,
                collections,
                ..
            } => {
                let guests = guests(collections);
                tracks.len() <= MAX_TRACKS
                    && guests <= MAX_APPEARS_ON
                    && collections.len() - guests <= MAX_COLLECTIONS
                    && credits_fit(tracks, collections)
            }
            Self::Collection {
                collection, tracks, ..
            } => {
                tracks.len() <= MAX_TRACKS
                    && collection.artists.len() <= MAX_CREDITS
                    && credits_fit(tracks, &[])
            }
            Self::ArtistTracks { tracks, next, .. } => {
                tracks.len() <= MAX_TRACKS
                    && credits_fit(tracks, &[])
                    && next.as_deref().is_none_or(is_cursor)
            }
            Self::Library {
                tracks,
                collections,
                artists,
                next,
                ..
            } => {
                tracks.len() <= MAX_TRACKS
                    && collections.len() <= MAX_COLLECTIONS
                    && guests(collections) == 0
                    && artists.len() <= MAX_COLLECTIONS
                    && credits_fit(tracks, collections)
                    && next.as_deref().is_none_or(is_cursor)
            }
            Self::Home { tracks, rows, .. } => {
                tracks.len() <= MAX_TRACKS
                    && credits_fit(tracks, &[])
                    && rows.len() <= MAX_HOME_ROWS
                    && rows.iter().all(|row| {
                        row.collections.len() <= MAX_HOME_PICKS
                            && guests(&row.collections) == 0
                            && credits_fit(&[], &row.collections)
                    })
            }
            Self::Account {
                signed_in,
                display,
                auth_url,
                user_code,
                sign_in_window,
                ..
            } => {
                display
                    .as_ref()
                    .is_none_or(|display| display.chars().count() <= 60)
                    && auth_url.as_deref().is_none_or(is_sign_in_url)
                    && user_code.as_deref().is_none_or(is_user_code)
                    && (user_code.is_none() || auth_url.is_some())
                    && !(*signed_in && auth_url.is_some())
                    && !(*sign_in_window
                        && (*signed_in || auth_url.is_some() || user_code.is_some()))
            }
            Self::Playback {
                position_ms,
                duration_ms,
                ..
            } => {
                *position_ms <= MAX_DURATION_MS
                    && duration_ms.is_none_or(|duration| duration <= MAX_DURATION_MS)
            }
            Self::SignedOut {} | Self::Error { .. } => true,
        };
        if bounded {
            Ok(message)
        } else {
            Err(FrameError::Malformed)
        }
    }

    /// The request this message answers, if any.
    pub fn answers(&self) -> Option<u32> {
        match self {
            Self::Hello { .. } | Self::Playback { .. } | Self::SignedOut {} => None,
            Self::Results { id, .. }
            | Self::Catalog { id, .. }
            | Self::Artist { id, .. }
            | Self::Collection { id, .. }
            | Self::ArtistTracks { id, .. }
            | Self::Library { id, .. }
            | Self::Home { id, .. }
            | Self::Account { id, .. }
            | Self::Error { id, .. } => Some(*id),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The stream ended inside a frame, or could not be read.
    Broken,
    /// A frame longer than allowed.
    TooLarge,
    /// Not one valid message.
    Malformed,
}

/// A frame ready to write: length, then body. Refuses a message over [`MAX_TO_ADDON`].
pub fn encode_frame(message: &HostMessage) -> Result<Vec<u8>, FrameError> {
    let body = serde_json::to_vec(message).map_err(|_| FrameError::Malformed)?;
    if body.len() > MAX_TO_ADDON {
        return Err(FrameError::TooLarge);
    }
    let length = u32::try_from(body.len()).map_err(|_| FrameError::TooLarge)?;
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&length.to_le_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

/// Writes one message and flushes.
pub fn write_message(writer: &mut impl Write, message: &HostMessage) -> io::Result<()> {
    let frame = encode_frame(message).map_err(|_| io::Error::other("frame too large"))?;
    writer.write_all(&frame)?;
    writer.flush()
}

/// Reads frames from an add-on's standard output.
#[derive(Debug)]
pub struct FrameReader<R> {
    inner: R,
}

impl<R: Read> FrameReader<R> {
    pub fn new(inner: R) -> Self {
        Self { inner }
    }

    /// The next frame's body. `Ok(None)` when the stream ended between frames.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let mut length = [0u8; 4];
        let mut filled = 0;
        while filled < length.len() {
            match self.inner.read(&mut length[filled..]) {
                Ok(0) if filled == 0 => return Ok(None),
                Ok(0) => return Err(FrameError::Broken),
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(FrameError::Broken),
            }
        }
        let length = u32::from_le_bytes(length) as usize;
        if length > MAX_FROM_ADDON {
            return Err(FrameError::TooLarge);
        }
        let mut body = vec![0u8; length];
        self.inner
            .read_exact(&mut body)
            .map_err(|_| FrameError::Broken)?;
        Ok(Some(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn account_token_frame_has_the_documented_shape_and_never_prints_in_debug() {
        let token = AccountToken::new("oauth-secret-value");
        assert_eq!(format!("{token:?}"), "AccountToken(<redacted>)");
        assert!(!format!("{token:?}").contains("secret"));
        assert_eq!(token.expose(), "oauth-secret-value");
        let message = HostMessage::AccountToken {
            id: 7,
            token: AccountToken::new("oauth-secret-value"),
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(
            value,
            json!({"type": "accountToken", "id": 7, "token": "oauth-secret-value"})
        );
        let frame = encode_frame(&message).unwrap();
        let body = serde_json::to_vec(&message).unwrap();
        assert_eq!(&frame[..4], &(body.len() as u32).to_le_bytes());
        assert_eq!(&frame[4..], &body[..]);
        // The request id of an accountToken frame answers as a request.
        let decoded: AddonMessage = serde_json::from_value(
            json!({"type": "account", "id": 7, "signedIn": true, "display": "Nate"}),
        )
        .unwrap();
        assert_eq!(decoded.answers(), Some(7));
    }

    #[test]
    fn account_token_values_are_bounded_printable_ascii() {
        for good in [
            "a",
            "oauth-token_value.123~%",
            &"x".repeat(MAX_ACCOUNT_TOKEN_BYTES),
        ] {
            assert!(is_account_token(good), "{good:.20}");
        }
        for bad in [
            String::new(),
            "with space".into(),
            "line\nbreak".into(),
            "tab\there".into(),
            "n\u{e9}on".into(),
            "control\u{7f}".into(),
            "x".repeat(MAX_ACCOUNT_TOKEN_BYTES + 1),
        ] {
            assert!(!is_account_token(&bad), "{bad:.20}");
        }
    }

    #[test]
    fn sign_in_window_answer_is_an_optional_flag_on_the_account_message() {
        let window: AddonMessage = serde_json::from_value(json!({
            "type": "account", "id": 4, "signedIn": false, "signInWindow": true
        }))
        .unwrap();
        assert_eq!(
            window,
            AddonMessage::Account {
                id: 4,
                signed_in: false,
                display: None,
                needs: None,
                auth_url: None,
                user_code: None,
                sign_in_window: true,
            }
        );
        // An older add-on's answer has no flag and keeps the link flow.
        let old: AddonMessage = serde_json::from_value(json!({
            "type": "account", "id": 5, "signedIn": false, "authUrl": "https://example.com/pair", "userCode": "ABCD-EFGH"
        }))
        .unwrap();
        assert!(matches!(
            old,
            AddonMessage::Account {
                sign_in_window: false,
                ..
            }
        ));
        // A signed-in or link answer cannot also ask for the window.
        for bad in [
            json!({"type": "account", "id": 1, "signedIn": true, "signInWindow": true}),
            json!({"type": "account", "id": 1, "signedIn": false, "signInWindow": true, "authUrl": "https://example.com/pair"}),
            json!({"type": "account", "id": 1, "signedIn": false, "signInWindow": true, "userCode": "ABCD"}),
            json!({"type": "account", "id": 1, "signedIn": false, "signInWindow": "yes"}),
            json!({"type": "account", "id": 1, "signedIn": false, "signInWindow": true, "extra": 1}),
        ] {
            assert!(
                AddonMessage::decode(bad.to_string().as_bytes()).is_err(),
                "{bad}"
            );
        }
        // The window answer is accepted with no link and no code.
        assert!(
            AddonMessage::decode(
                br#"{"type":"account","id":4,"signedIn":false,"signInWindow":true}"#
            )
            .is_ok()
        );
        // An old add-on's link answer is still accepted.
        assert!(
            AddonMessage::decode(
                br#"{"type":"account","id":5,"signedIn":false,"authUrl":"https://example.com/pair","userCode":"ABCD-EFGH"}"#
            )
            .is_ok()
        );
    }

    #[test]
    fn version_at_least_compares_numbered_versions() {
        for good in [
            ("0.0.1", "0.0.1"),
            ("0.5.0-beta.1", "0.0.1"),
            ("0.10.0", "0.0.1"),
            ("1.0", "0.0.1"),
            ("1.0.0+build.2", "0.0.1"),
            (" 2.3.4 ", "0.0.1"),
        ] {
            assert!(version_at_least(good.0, good.1), "{good:?}");
        }
        for bad in [
            ("0.0.0", "0.0.1"),
            ("", "0.0.1"),
            ("garbage", "0.0.1"),
            ("0.0.1", "0.5.0.1"),
            ("0.5.x", "0.0.1"),
        ] {
            assert!(!version_at_least(bad.0, bad.1), "{bad:?}");
        }
    }

    #[test]
    fn hello_says_sign_in_window_only_when_banana_offers_it() {
        let hello = |sign_in_window| {
            serde_json::to_value(HostMessage::Hello {
                protocol: PROTOCOL,
                banana: "0.0.0".into(),
                sign_in_window,
            })
            .unwrap()
        };
        assert_eq!(
            hello(true),
            serde_json::json!({"type": "hello", "protocol": 1, "banana": "0.0.0", "signInWindow": true})
        );
        // Left out, not false: add-ons that reject unknown fields get exactly the hello they always did.
        assert_eq!(
            hello(false),
            serde_json::json!({"type": "hello", "protocol": 1, "banana": "0.0.0"})
        );
    }

    #[test]
    fn last_fms_sign_in_page_passes_with_the_dashes_and_underscores_of_its_tokens() {
        // Last.fm's tokens are 32 letters, digits, `-` and `_`; the key here is made up.
        let page = "https://www.last.fm/api/auth?api_key=0123456789abcdef0123456789abcdef&token=Ab3-dE6_gH9-jK2_mN5-pQ8_sT1-vW4_";
        assert!(is_sign_in_url(page));
        for bad in [
            "https://www.last.fm/api/auth?api_key=k&token=a b",
            "https://www.last.fm/api/auth?api_key=k&token=a\"b",
            "https://user@www.last.fm/api/auth?token=a",
        ] {
            assert!(!is_sign_in_url(bad), "{bad}");
        }
    }
}
