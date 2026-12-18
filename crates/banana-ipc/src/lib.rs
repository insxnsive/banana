//! Bounded v1 messages from the desktop relay.

use banana_core::{secret::Secret, session::Command};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::fmt;

pub mod bridge;
pub use bridge::*;

pub mod library;
pub use library::*;
pub mod local;
pub use local::LocalLibrary;

pub mod settings;
pub use settings::*;

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_FRAME_BYTES: usize = 65_536;
pub const MAX_QUERY_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Sender {
    Ui,
    Player,
    Shell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpName {
    // Ui
    Search,
    PlayNext,
    AddToEnd,
    AddSoundCloudLink,
    PlayNow,
    StartCollection,
    ResolveKeepQueue,
    Move,
    MoveTo,
    Remove,
    ClearQueue,
    Jump,
    Next,
    Previous,
    TogglePlay,
    SeekPreview,
    SeekCommit,
    SeekCancel,
    SetShuffle,
    SetRepeat,
    Undo,
    RetryEntry,
    SkipUnavailable,
    SetVolume,
    SignOut,
    RequestDiagnostics,
    RequestLibrary,
    RequestSettings,
    SetSetting,
    /// The page's current light/dark theme, for painting the native window frame. Local to the shell; no host reply.
    WindowTheme,
    AddFolder,
    RemoveFolder,
    Rescan,
    ClearArtCache,
    AppleSignIn,
    AppleSignOut,
    AppleRetry,
    AppleSearch,
    AppleArtist,
    AppleMix,
    AppleBrowse,
    AppleHiResArt,
    // Player
    PlayerReport,
    Authorized,
    AuthFailed,
    // Shell
    Activate,
    WindowClosed,
    Quit,
    TrayAction,
}

/// Stage 1: envelope only. Payload stays raw until the allowlist passes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RawEnvelope {
    pub v: u16,
    pub id: u32,
    pub sender: Sender,
    pub op: OpName,
    pub payload: serde_json::Value,
}

/// Stage 2: typed. Each payload struct uses deny_unknown_fields.
pub enum Inbound {
    Command(banana_core::session::Command),
    Search {
        query: String,
    },
    AddSoundCloudLink(banana_core::soundcloud::Permalink),
    PlayerReport(banana_core::player::PlayerReport),
    Authorized {
        music_user_token: banana_core::secret::Secret,
    },
    AuthFailed {
        reason: AuthFailure,
    },
    SignOut,
    RequestDiagnostics,
    RequestLibrary,
    RequestSettings,
    SetSetting {
        key: SettingKey,
        value: bool,
    },
    /// The app's current light theme (`true` = light, `false` = dark) so the desktop shell can paint its native caption
    /// and frame to match. Consumed by the desktop bridge; the host keeps no state for it.
    WindowTheme {
        light: bool,
    },
    AddFolder,
    RemoveFolder {
        index: u8,
    },
    Rescan,
    ClearArtCache,
    Activate,
    WindowClosed,
    Quit,
    TrayAction(TrayActionWire),
    /// The Sign in button on the Apple Music card. `click` is the one-shot value from the `appleStatus` that rendered the
    /// button; the host sends `authorize` to the helper only when it matches. It is a render proof (the page was shown the
    /// button), not a proof that a person clicked it.
    AppleSignIn {
        click: u32,
    },
    AppleSignOut,
    AppleRetry,
    AppleSearch {
        query: String,
    },
    /// The page opens an Apple Music artist. `artist` is the catalog id of an artist the host told the page about (in an
    /// `appleTrackArtists` message or on an artist page); the host refuses any other.
    AppleArtist {
        artist: banana_core::ids::CatalogId,
    },
    /// A Banana-built "Similar artists mix": the seed song's catalog id and its credited artist. Both must be ids the host
    /// already gave the page.
    AppleMix {
        seed: banana_core::ids::CatalogId,
        artist: banana_core::ids::CatalogId,
    },
    /// A read-only Home or Library browse request. `detail` and `cursor` are opaque host-issued handles; no upstream
    /// path, URL, ID or account credential crosses this boundary.
    AppleBrowse(AppleBrowseRequest),
    /// The page shows the Apple cover at `art_url` (a local art route path it was given) on a large surface and asks for
    /// its high-resolution form. The host derives the source itself; no remote address crosses this boundary.
    AppleHiResArt {
        art_url: String,
    },
}

impl fmt::Debug for Inbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command(command) => f.debug_tuple("Command").field(command).finish(),
            Self::Search { query } => f
                .debug_struct("Search")
                .field("query_len", &query.len())
                .finish(),
            Self::AddSoundCloudLink(_) => f.write_str("AddSoundCloudLink"),
            Self::PlayerReport(report) => f.debug_tuple("PlayerReport").field(report).finish(),
            Self::Authorized { music_user_token } => f
                .debug_struct("Authorized")
                .field("music_user_token", music_user_token)
                .finish(),
            Self::AuthFailed { reason } => f
                .debug_struct("AuthFailed")
                .field("reason", reason)
                .finish(),
            Self::SignOut => f.write_str("SignOut"),
            Self::RequestLibrary => f.write_str("RequestLibrary"),
            Self::RequestSettings => f.write_str("RequestSettings"),
            Self::SetSetting { key, value } => f
                .debug_struct("SetSetting")
                .field("key", key)
                .field("value", value)
                .finish(),
            Self::WindowTheme { light } => {
                f.debug_struct("WindowTheme").field("light", light).finish()
            }
            Self::AddFolder => f.write_str("AddFolder"),
            Self::RemoveFolder { index } => f
                .debug_struct("RemoveFolder")
                .field("index", index)
                .finish(),
            Self::Rescan => f.write_str("Rescan"),
            Self::ClearArtCache => f.write_str("ClearArtCache"),
            Self::RequestDiagnostics => f.write_str("RequestDiagnostics"),
            Self::Activate => f.write_str("Activate"),
            Self::WindowClosed => f.write_str("WindowClosed"),
            Self::Quit => f.write_str("Quit"),
            Self::TrayAction(action) => f.debug_tuple("TrayAction").field(action).finish(),
            Self::AppleSignIn { .. } => f.write_str("AppleSignIn"),
            Self::AppleSignOut => f.write_str("AppleSignOut"),
            Self::AppleRetry => f.write_str("AppleRetry"),
            Self::AppleSearch { query } => f
                .debug_struct("AppleSearch")
                .field("query_len", &query.len())
                .finish(),
            Self::AppleArtist { artist } => f
                .debug_struct("AppleArtist")
                .field("artist", artist)
                .finish(),
            Self::AppleMix { seed, artist } => f
                .debug_struct("AppleMix")
                .field("seed", seed)
                .field("artist", artist)
                .finish(),
            Self::AppleBrowse(request) => f
                .debug_struct("AppleBrowse")
                .field("view", &request.view)
                .field(
                    "detail",
                    &request.detail.as_ref().map(|detail| detail.id.len()),
                )
                .field("cursor", &request.cursor.as_ref().map(String::len))
                .field("refresh", &request.refresh)
                .finish(),
            Self::AppleHiResArt { .. } => f.write_str("AppleHiResArt"),
        }
    }
}

/// A local art route path as the host issues it: `/art/<32 lowercase hex>.jpg|png`.
pub fn is_art_route(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/art/") else {
        return false;
    };
    let Some(hex) = rest
        .strip_suffix(".jpg")
        .or_else(|| rest.strip_suffix(".png"))
    else {
        return false;
    };
    hex.len() == 32
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Where Apple Music stands, for the Settings card. A closed set: the page owns every word it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleState {
    /// No developer token is stored on this PC.
    NotSetUp,
    /// The helper is not installed next to Banana.
    NotInstalled,
    Starting,
    Recovering,
    /// Protected playback (Widevine) is not ready. Retry asks the helper to check again.
    CdmUnavailable,
    /// The helper failed and is not restarted until Retry.
    Unavailable,
    /// Ready, and nobody is signed in to Apple Music.
    SignedOut,
    /// Ready and signed in.
    Connected,
}

/// Why Apple Music is in its state, when the page can say more than the state. A closed set, never free text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleReason {
    // Unavailable
    DataDirUnusable,
    AnotherInstance,
    ConfigureFailed,
    TokenInvalid,
    TokenExpired,
    /// With `connected` or `signedOut`: the developer token runs out within days and needs replacing.
    TokenExpiring,
    HelperFailing,
    // Protected playback
    NoComponents,
    CdmTimeout,
    CdmRejected,
    // A sign-in that did not finish
    SignInCancelled,
    SignInDenied,
    SignInUnsupported,
    SignInFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthFailure {
    Cancelled,
    Denied,
    NetworkError,
    OriginMismatch,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrayActionWire {
    ShowWindow,
    PlayPause,
    Next,
    Previous,
    ToggleShuffle,
    CycleRepeat,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IpcError {
    #[error("frame exceeds the size limit")]
    TooLarge,
    #[error("frame is not valid UTF-8 JSON")]
    Malformed,
    #[error("unsupported protocol version")]
    Version,
    #[error("sender does not match the channel")]
    SenderMismatch,
    #[error("operation not allowed for this sender")]
    NotAllowed,
    #[error("payload does not match the schema for this operation")]
    Schema,
    #[error("a field exceeds its bound")]
    Bounds,
    #[error("SoundCloud metadata is unavailable")]
    SoundCloudLookupFailed,
    #[error("a SoundCloud link is already being resolved")]
    SoundCloudLookupBusy,
    /// Apple Music is not connected, or the helper could not take the request now.
    #[error("Apple Music is unavailable")]
    AppleUnavailable,
    /// The Apple Music helper has too many requests waiting. Nothing is retried; the page may ask again.
    #[error("Apple Music is busy")]
    AppleBusy,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase", tag = "op", content = "payload")]
pub enum Outbound {
    Library(LibrarySnapshot),
    LibraryBegin {
        r#gen: u32,
        demo: bool,
        counts: LibCounts,
    },
    LibraryPage {
        r#gen: u32,
        seq: u32,
        last: bool,
        artists: Vec<LibArtist>,
        albums: Vec<LibAlbum>,
        songs: Vec<LibSong>,
        playlists: Vec<LibPlaylist>,
    },
    /// The authoritative settings. The reply to `requestSettings` and `setSetting`.
    Settings(SettingsSnapshot),
    /// A settings change could not be written to disk. It still applies for
    /// this run. The page owns the wording; there is no payload.
    SettingsSaveFailed,
    Snapshot(banana_core::session::QueueSnapshot),
    Notice(banana_core::notice::Notice),
    Prompt(banana_core::queue::KeepQueuePrompt),
    SearchResults {
        query_id: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
    },
    Player(banana_core::player::PlayerCommand),
    Error {
        code: IpcError,
    }, // serialize the variant name only
    /// Apple Music's state for the Settings card. `click` is present only while a Sign in button may render: the page sends
    /// it back with `appleSignIn`, once, as a render proof.
    AppleStatus {
        state: AppleState,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<AppleReason>,
        #[serde(skip_serializing_if = "Option::is_none")]
        click: Option<u32>,
    },
    /// Apple Music search results, at most [`MAX_APPLE_RESULTS`] tracks. `query_id` is the id of the `appleSearch` message.
    AppleSearchResults {
        query_id: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
    },
    /// The cover of one result of an earlier `appleSearchResults`, sent after it, one message per cover. `query_id` is the
    /// id of the `appleSearch` message, `id` the catalog id of the track, and `art_url` its local art route path
    /// (`/art/<32 hex>.jpg|png`, never a remote URL). A result with no cover gets no message.
    AppleSearchArt {
        query_id: u32,
        id: String,
        art_url: String,
    },
    /// The page of one Apple Music artist, the answer to `appleArtist`. `request` is the id of the `appleArtist` message.
    /// At most [`MAX_APPLE_ARTIST_SONGS`] songs (top songs, each a catalog track the page may queue) and
    /// [`MAX_APPLE_ARTIST_ALBUMS`] albums. Pictures follow in `appleArtistArt` messages. The three fields after `albums`
    /// are additive and each may be absent: `latest` is the artist's latest release, `similar` at most
    /// [`MAX_APPLE_ARTIST_SIMILAR`] other artists the page may open, and `years` the release year of some of the songs.
    AppleArtistPage {
        request: u32,
        artist: banana_core::ids::CatalogId,
        name: banana_core::track::PlainText,
        songs: Vec<banana_core::track::TrackMeta>,
        albums: Vec<AppleAlbum>,
        #[serde(skip_serializing_if = "Option::is_none")]
        latest: Option<AppleAlbum>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        similar: Vec<AppleSimilarArtist>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        years: Vec<AppleSongYear>,
    },
    /// A Banana-built Similar artists mix, the answer to an `appleMix`: the seed song first, then top songs of its artist
    /// and up to [`MAX_APPLE_MIX_SIMILAR`] similar artists, interleaved, deduplicated, without songs already current or
    /// queued, and at most [`MAX_APPLE_MIX_TRACKS`] tracks. Every track joins the allowlist.
    AppleMix {
        request: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
    },
    /// An `appleMix` that produced no mix: `request` is always the id of that message.
    AppleMixFailed {
        request: u32,
        code: AppleMixFailure,
    },
    /// A picture on an artist page, sent after it, one message each: the artist's, one album's or one song's. `id` is the
    /// catalog id of that artist, album or song; `art_url` is a local art route path, never a remote URL.
    AppleArtistArt {
        request: u32,
        kind: ArtistArtKind,
        id: banana_core::ids::CatalogId,
        art_url: String,
    },
    /// An `appleArtist` that gave no page: `request` is always the id of that message.
    AppleArtistFailed {
        request: u32,
        code: AppleArtistFailure,
    },
    /// The artist of some songs the page already has, so it can link their names: at most
    /// [`MAX_APPLE_RESULTS`] songs per message. Sent after search results.
    AppleTrackArtists {
        tracks: Vec<AppleTrackArtist>,
    },
    /// An `appleSearch` that got no results: `query_id` is always the id of the `appleSearch` message it answers. Bounds
    /// and permission refusals stay on the normal `error` path.
    AppleSearchFailed {
        query_id: u32,
        code: AppleSearchFailure,
    },
    /// The browse collections the connected account may read, sent after account authorization and whenever the worker
    /// invalidates reads for a new account or storefront. `generation` rises with every invalidation.
    AppleBrowseState {
        provider: ResourceProvider,
        generation: u64,
        enabled: AppleBrowseEnabled,
    },
    /// One bounded Apple Music Home or Library page, answering an `appleBrowse` with `id`. `items` holds at most
    /// [`MAX_APPLE_BROWSE_ROWS`] rows. `detail` is the typed reference the request carried, when it had one.
    AppleBrowsePage {
        id: u32,
        provider: ResourceProvider,
        generation: u64,
        view: AppleBrowseView,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<ResourceRef>,
        collection: CollectionScope,
        items: Vec<AppleBrowseItem>,
        #[serde(skip_serializing_if = "Option::is_none")]
        next_cursor: Option<String>,
        /// Apple's own `meta.total` for a library page when the response carried one.
        #[serde(skip_serializing_if = "Option::is_none")]
        total: Option<u32>,
    },
    /// An `appleBrowse` that produced no page, with one of the closed [`AppleBrowseFailure`] codes.
    AppleBrowseFailed {
        id: u32,
        provider: ResourceProvider,
        generation: u64,
        view: AppleBrowseView,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<ResourceRef>,
        code: AppleBrowseFailure,
    },
    /// The cover of one browse row or card, sent after its page. `art_key` is the typed handle the page carried on that
    /// item, `resource_id` is its scoped occurrence key or opaque card reference id, and `art_url` is a local art route
    /// path (`/art/<32 hex>.jpg|png`, never a remote URL).
    AppleBrowseArt {
        provider: ResourceProvider,
        generation: u64,
        collection: CollectionScope,
        art_key: AppleBrowseArtKey,
        resource_id: String,
        art_url: String,
    },
    /// A real song count Apple supplied (or Banana counted completely within its bound) for one library playlist card.
    /// `resource_id` names the card reference the page carried; the host sends it only while that page scope is live.
    AppleBrowseMeta {
        provider: ResourceProvider,
        generation: u64,
        collection: CollectionScope,
        resource_id: String,
        track_count: u32,
    },
    /// The high-resolution form of a cover the page asked for with `appleHiResArt`: `request` is that message's id,
    /// `art_url` the path it showed and `hires_url` the large image's path. Both are local art route paths, never remote.
    AppleHiResArt {
        request: u32,
        art_url: String,
        hires_url: String,
    },
}

/// Which music source a reference or collection belongs to. Apple Music is the first remote provider; `OnThisPc` is
/// the local library, `SoundCloud` the existing widget route, and `Fixture` a synthetic provider used only by contract
/// fixtures to prove shared types are not Apple-hardcoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceProvider {
    AppleMusic,
    OnThisPc,
    SoundCloud,
    Fixture,
}

/// Which namespace a resource ID or handle belongs to. Apple library and catalog IDs live in separate namespaces even
/// when the resource kind and raw ID text are the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceNamespace {
    Catalog,
    Library,
    Local,
    Fixture,
}

/// What kind of resource a reference opens. A song reference names a recording; cards are albums, playlists, shelves or
/// artists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceKind {
    Song,
    Album,
    Playlist,
    Shelf,
    Artist,
}

/// A typed resource reference: provider, namespace, kind and an opaque ID or host-issued handle. The handle is opaque
/// to the page; the provider, namespace and kind stay explicit even when the handle encodes its scope.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResourceRef {
    pub provider: ResourceProvider,
    pub namespace: ResourceNamespace,
    pub kind: ResourceKind,
    pub id: String,
}

/// A provider-qualified remote collection or shelf identity and its current revision. Row actions carry this scope with
/// an occurrence key and position so duplicate rows in a playlist queue in order.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CollectionScope {
    pub provider: ResourceProvider,
    /// Opaque provider-issued collection key.
    pub key: String,
    /// Revision of the collection's page chain. Refresh bumps it and retires old handles.
    pub revision: u64,
}

/// The views an `appleBrowse` request may name. Closed: the page cannot ask for an arbitrary API path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleBrowseView {
    Recommendations,
    Recent,
    LibrarySongs,
    LibraryAlbums,
    LibraryArtists,
    Favorites,
    LibraryPlaylists,
    PlaylistTracks,
    AlbumTracks,
    ArtistAlbums,
    /// One Apple Music catalog search across songs, artists, albums and playlists. Needs `query`; one page, no cursor.
    Search,
}

/// The exact `appleBrowse` payload. `detail` is a typed resource reference whose `id` is a short host-issued opaque
/// handle; `cursor` is a short opaque continuation handle. `detail` is required for `playlistTracks`, `albumTracks` and
/// `artistAlbums`, optional for `recommendations` (a shelf reference) and refused elsewhere. `query` is required for
/// `search` and refused elsewhere. `refresh` is explicit and always present; it cannot be combined with `cursor`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AppleBrowseRequest {
    pub view: AppleBrowseView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ResourceRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    pub refresh: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

/// Longest `search` query, in UTF-8 bytes after trimming. The helper's own limit for one request parameter.
pub const MAX_APPLE_SEARCH_QUERY_BYTES: usize = 256;
/// Most items one search shelf carries (Apple's own maximum per kind).
pub const MAX_APPLE_SEARCH_SHELF_ITEMS: usize = 25;

/// Longest detail or cursor handle, in bytes.
pub const MAX_APPLE_BROWSE_HANDLE_BYTES: usize = 64;
/// Longest browse art key, in bytes.
pub const MAX_APPLE_BROWSE_ART_KEY_BYTES: usize = 64;
/// Most rows one page carries.
pub const MAX_APPLE_BROWSE_ROWS: usize = 25;
/// Longest card title or subtitle, in bytes.
pub const MAX_APPLE_CARD_TEXT_BYTES: usize = 512;
/// Longest title, artist or album text in a browse song row, in bytes. Keeps a full page inside [`MAX_FRAME_BYTES`].
pub const MAX_APPLE_ROW_TEXT_BYTES: usize = 256;
/// Most items nested inside one recommendation shelf item.
pub const MAX_APPLE_SHELF_ITEMS: usize = 10;

fn is_handle_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_APPLE_BROWSE_HANDLE_BYTES
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_art_key_text(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_APPLE_BROWSE_ART_KEY_BYTES
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Why a string is not a valid [`AppleBrowseArtKey`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("invalid Apple browse art key")]
pub struct AppleBrowseArtKeyError;

/// Opaque host and worker issued handle for one browse item's cover: 1 to 64 ASCII bytes from `[A-Za-z0-9_-]`. It is
/// never a URL, path or raw Apple id, and serializes as a plain JSON string.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AppleBrowseArtKey(String);

impl AppleBrowseArtKey {
    /// Builds a key from text that matches the closed alphabet and length bound.
    pub fn new(text: impl Into<String>) -> Option<Self> {
        let text = text.into();
        is_art_key_text(&text).then_some(Self(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AppleBrowseArtKey {
    type Error = AppleBrowseArtKeyError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::new(text).ok_or(AppleBrowseArtKeyError)
    }
}

impl From<AppleBrowseArtKey> for String {
    fn from(key: AppleBrowseArtKey) -> Self {
        key.0
    }
}

impl AppleBrowseRequest {
    /// Checks view/detail rules and handle bounds. Shape mistakes are `Schema`; an over-long handle is `Bounds`.
    /// Provider support is checked by the adapter that owns the view (the Apple route accepts `AppleMusic` only).
    pub fn validate(&self) -> Result<(), IpcError> {
        if let Some(detail) = &self.detail {
            if detail.id.len() > MAX_APPLE_BROWSE_HANDLE_BYTES {
                return Err(IpcError::Bounds);
            }
            if !is_handle_text(&detail.id) {
                return Err(IpcError::Schema);
            }
            if !matches!(
                detail.kind,
                ResourceKind::Album
                    | ResourceKind::Playlist
                    | ResourceKind::Shelf
                    | ResourceKind::Artist
            ) {
                return Err(IpcError::Schema);
            }
            if !matches!(
                detail.namespace,
                ResourceNamespace::Catalog | ResourceNamespace::Library
            ) {
                return Err(IpcError::Schema);
            }
        }
        if let Some(handle) = &self.cursor {
            if handle.len() > MAX_APPLE_BROWSE_HANDLE_BYTES {
                return Err(IpcError::Bounds);
            }
            if !is_handle_text(handle) {
                return Err(IpcError::Schema);
            }
        }
        match self.view {
            AppleBrowseView::PlaylistTracks
            | AppleBrowseView::AlbumTracks
            | AppleBrowseView::ArtistAlbums => {
                if self.detail.is_none() {
                    return Err(IpcError::Schema);
                }
            }
            AppleBrowseView::Recommendations => {}
            AppleBrowseView::Search => {
                // One page from a query: no detail and no continuation.
                if self.detail.is_some() || self.cursor.is_some() {
                    return Err(IpcError::Schema);
                }
            }
            _ => {
                if self.detail.is_some() {
                    return Err(IpcError::Schema);
                }
            }
        }
        match (&self.query, self.view) {
            (Some(query), AppleBrowseView::Search) => {
                let query = query.trim();
                if query.is_empty() || query.chars().any(char::is_control) {
                    return Err(IpcError::Schema);
                }
                if query.len() > MAX_APPLE_SEARCH_QUERY_BYTES {
                    return Err(IpcError::Bounds);
                }
            }
            (None, AppleBrowseView::Search) | (Some(_), _) => return Err(IpcError::Schema),
            (None, _) => {}
        }
        if self.refresh && self.cursor.is_some() {
            return Err(IpcError::Schema);
        }
        Ok(())
    }
}

/// Which collections the worker may read for the current account generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AppleBrowseEnabled {
    pub recommendations: bool,
    pub recent: bool,
    pub library_songs: bool,
    pub library_albums: bool,
    pub library_artists: bool,
    pub favorites: bool,
    pub library_playlists: bool,
    pub playlist_tracks: bool,
    pub album_tracks: bool,
    pub artist_albums: bool,
    /// Catalog search across songs, artists, albums and playlists.
    #[serde(default)]
    pub search: bool,
}

impl Default for AppleBrowseEnabled {
    fn default() -> Self {
        Self::NONE
    }
}

impl AppleBrowseEnabled {
    /// No collection can be read.
    pub const NONE: Self = Self {
        recommendations: false,
        recent: false,
        library_songs: false,
        library_albums: false,
        library_artists: false,
        favorites: false,
        library_playlists: false,
        playlist_tracks: false,
        album_tracks: false,
        artist_albums: false,
        search: false,
    };

    /// Connected reads. Apple Favorites stays off because Apple documents no locale-independent enumeration route or
    /// stable playlist identifier for it; the per-song and per-artist `inFavorites` flags cannot prove a full list.
    pub const CONNECTED: Self = Self {
        recommendations: true,
        recent: true,
        library_songs: true,
        library_albums: true,
        library_artists: true,
        favorites: false,
        library_playlists: true,
        playlist_tracks: true,
        album_tracks: true,
        artist_albums: true,
        search: true,
    };

    pub fn is_enabled(&self, view: AppleBrowseView) -> bool {
        match view {
            AppleBrowseView::Recommendations => self.recommendations,
            AppleBrowseView::Recent => self.recent,
            AppleBrowseView::LibrarySongs => self.library_songs,
            AppleBrowseView::LibraryAlbums => self.library_albums,
            AppleBrowseView::LibraryArtists => self.library_artists,
            AppleBrowseView::Favorites => self.favorites,
            AppleBrowseView::LibraryPlaylists => self.library_playlists,
            AppleBrowseView::PlaylistTracks => self.playlist_tracks,
            AppleBrowseView::AlbumTracks => self.album_tracks,
            AppleBrowseView::ArtistAlbums => self.artist_albums,
            AppleBrowseView::Search => self.search,
        }
    }
}

/// How a returned song row can be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleRowAvailability {
    /// A catalog-mapped song the Apple engine may play.
    Playable,
    /// Visible but not playable by the Apple engine (for example an unmapped item).
    Unavailable,
    /// A library upload without a confirmed catalog identity.
    UploadOnly,
}

/// A song row: trusted `TrackMeta` (the playback identity) plus display availability, a scoped opaque occurrence key
/// and the row's position in its collection or shelf. Duplicate occurrences of the same recording have different
/// occurrence keys and positions while sharing one playback identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleBrowseSongRow {
    pub occurrence_key: String,
    pub position: u32,
    pub track: banana_core::track::TrackMeta,
    pub availability: AppleRowAvailability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_key: Option<AppleBrowseArtKey>,
}

/// An album or playlist card with a typed resource reference, bounded text and optional count or art key. A catalog
/// playlist card may also carry Apple's stable catalog playlist id as non-reference metadata (`catalog_id`): it names the
/// playlist across refreshes, while the reference stays an opaque handle this host issued. In a search page, catalog
/// artist and album cards carry it too, so the page can open an artist and merge results across sources. It is never
/// sent to the host from the page or stored as a reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleBrowseCard {
    pub reference: ResourceRef,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_key: Option<AppleBrowseArtKey>,
    /// An album's release year (1000 to 2999), when Apple sent a usable `releaseDate`. Search album cards only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
}

/// One Apple recommendation shelf: a bounded title, a typed reference for its contents route, and at most
/// [`MAX_APPLE_SHELF_ITEMS`] nested items.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleBrowseShelf {
    pub reference: ResourceRef,
    pub title: String,
    #[serde(default)]
    pub items: Vec<AppleBrowseItem>,
}

/// One item of a browse page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppleBrowseItem {
    Song(AppleBrowseSongRow),
    Card(AppleBrowseCard),
    Shelf(AppleBrowseShelf),
}

/// Why a browse page request produced no page. A closed set: no raw helper text or upstream status reaches the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleBrowseFailure {
    /// The helper did not answer within the request deadline.
    Timeout,
    /// A slot, queue or cooldown refused the request; the page may ask again later.
    Busy,
    /// Apple Music or the helper could not be reached.
    Offline,
    /// Apple refused the read (a generic 403 does not by itself mean signed out).
    Forbidden,
    /// The authorization is no longer valid.
    Expired,
    /// The answer was not a page this worker accepts.
    Malformed,
    /// No Apple Music account is connected.
    NotConnected,
    /// The detail reference or item does not exist for this account generation.
    NotFound,
    /// The detail reference, cursor or view shape is not valid for this request.
    InvalidRequest,
    /// The request was superseded by a refresh or newer read of the same collection, or its account generation ended.
    Stale,
    /// The collection cannot be read in this build.
    Unavailable,
    /// Apple Favorites has no documented locale-independent enumeration route or stable playlist identifier, so it is
    /// withheld rather than inferred from names or per-song flags.
    FavoritesUnavailable,
}

/// Why an Apple Music search failed. A closed subset of [`IpcError`], with the same wire names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleSearchFailure {
    /// Apple Music is not connected, or the helper could not take the search now.
    AppleUnavailable,
    /// The helper has too many requests waiting. The page may ask again.
    AppleBusy,
}

/// The most tracks one `appleSearchResults` message carries.
pub const MAX_APPLE_RESULTS: usize = 25;
/// The most songs and albums one `appleArtistPage` message carries.
pub const MAX_APPLE_ARTIST_SONGS: usize = 20;
pub const MAX_APPLE_ARTIST_ALBUMS: usize = 24;
/// The most similar artists one `appleArtistPage` message carries.
pub const MAX_APPLE_ARTIST_SIMILAR: usize = 10;
/// The most tracks one `appleMix` message carries, seed song included.
pub const MAX_APPLE_MIX_TRACKS: usize = 25;
/// The most similar artists a Banana-built Similar artists mix reads.
pub const MAX_APPLE_MIX_SIMILAR: usize = 5;
/// The longest Apple catalog id the page may name, in bytes.
pub const MAX_APPLE_ID_BYTES: usize = 64;

/// Why an artist page could not be given. Wire names as in [`IpcError`], plus `notFound`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleArtistFailure {
    /// Apple Music is not connected, or the helper could not take the request now.
    AppleUnavailable,
    /// The helper has too many requests waiting. The page may ask again.
    AppleBusy,
    /// Apple has no such artist in this storefront.
    NotFound,
    /// The host no longer holds this artist: it was forgotten after the cap or with a sign out. Searching for a song of the
    /// artist names it again.
    NotListed,
}

/// Why a Banana-built Similar artists mix could not be given. Wire names as in [`IpcError`], plus `empty`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleMixFailure {
    /// Apple Music is not connected, or the helper could not take the mix reads now.
    AppleUnavailable,
    /// The helper has too many requests waiting. The page may ask again.
    AppleBusy,
    /// Apple has no top songs for this seed artist in this storefront.
    NotFound,
    /// The host does not hold this seed song or its credited artist: search or open the artist again.
    NotListed,
    /// Apple returned no playable tracks for the mix.
    Empty,
}

/// What a picture on an artist page is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ArtistArtKind {
    Artist,
    Album,
    Song,
    /// A similar artist the page names.
    Similar,
    /// The artist page's editorial banner, when Apple supplied one through `editorialArtwork`.
    Banner,
    /// The artist page's wordmark/logo, when Apple supplied one through `editorialArtwork`.
    Logo,
}

/// One album on an artist page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleAlbum {
    pub id: banana_core::ids::CatalogId,
    pub name: banana_core::track::PlainText,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    /// The whole release date as `YYYY-MM-DD`, when Apple sent one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub released: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_count: Option<u16>,
}

/// An artist similar to the one on the page. The page may open it like any artist the host named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppleSimilarArtist {
    pub id: banana_core::ids::CatalogId,
    pub name: banana_core::track::PlainText,
}

/// The release year of one song of an artist page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppleSongYear {
    /// The catalog id of the song.
    pub id: banana_core::ids::CatalogId,
    pub year: u16,
}

/// Most credited artists one song carries to the page.
pub const MAX_APPLE_SONG_ARTISTS: usize = 6;
/// Longest credited artist name, in bytes. A longer name is sent without its name.
pub const MAX_APPLE_CREDIT_NAME_BYTES: usize = 128;

/// One credited artist of a song: its catalog id and, when Apple named it, its name. The page links a name in the song's
/// artist line to this id only where the name matches; an artist without a name is linked only when it is the song's one
/// artist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppleArtistCredit {
    pub id: banana_core::ids::CatalogId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<banana_core::track::PlainText>,
}

/// The artists of one song.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppleTrackArtist {
    /// The catalog id of the song.
    pub id: banana_core::ids::CatalogId,
    /// The catalog id of its first artist, the same as the first of `artists`.
    pub artist: banana_core::ids::CatalogId,
    /// Every credited artist in Apple's order, at most [`MAX_APPLE_SONG_ARTISTS`], each id once.
    pub artists: Vec<AppleArtistCredit>,
}

impl fmt::Debug for RawEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawEnvelope")
            .field("v", &self.v)
            .field("id", &self.id)
            .field("sender", &self.sender)
            .field("op", &self.op)
            .finish_non_exhaustive()
    }
}

pub fn allowed(sender: Sender, op: OpName) -> bool {
    use OpName::*;
    match sender {
        Sender::Ui => matches!(
            op,
            Search
                | PlayNext
                | AddToEnd
                | AddSoundCloudLink
                | PlayNow
                | StartCollection
                | ResolveKeepQueue
                | Move
                | MoveTo
                | Remove
                | ClearQueue
                | Jump
                | Next
                | Previous
                | TogglePlay
                | SeekPreview
                | SeekCommit
                | SeekCancel
                | SetShuffle
                | SetRepeat
                | Undo
                | RetryEntry
                | SkipUnavailable
                | SetVolume
                | SignOut
                | RequestDiagnostics
                | RequestLibrary
                | RequestSettings
                | SetSetting
                | WindowTheme
                | AddFolder
                | RemoveFolder
                | Rescan
                | ClearArtCache
                | AppleSignIn
                | AppleSignOut
                | AppleRetry
                | AppleSearch
                | AppleArtist
                | AppleMix
                | AppleBrowse
                | AppleHiResArt
        ),
        Sender::Player => matches!(op, PlayerReport | Authorized | AuthFailed),
        Sender::Shell => matches!(op, Activate | WindowClosed | Quit | TrayAction),
    }
}

pub fn decode(frame: &[u8], channel: Sender) -> Result<(u32, Inbound), IpcError> {
    let (prefix, body) = frame.split_at_checked(4).ok_or(IpcError::Malformed)?;
    let length = u32::from_le_bytes(prefix.try_into().map_err(|_| IpcError::Malformed)?) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(IpcError::TooLarge);
    }
    if length != body.len() {
        return Err(IpcError::Malformed);
    }
    let env: RawEnvelope = serde_json::from_slice(body).map_err(|error| {
        if error.is_data() && serde_json::from_slice::<serde::de::IgnoredAny>(body).is_ok() {
            IpcError::Schema
        } else {
            IpcError::Malformed
        }
    })?;
    if env.v != PROTOCOL_VERSION {
        return Err(IpcError::Version);
    }
    if env.sender != channel {
        return Err(IpcError::SenderMismatch);
    }
    if !allowed(channel, env.op) {
        return Err(IpcError::NotAllowed);
    }
    parse_payload(env.op, env.payload).map(|message| (env.id, message))
}

fn parse<T: DeserializeOwned>(value: Value) -> Result<T, IpcError> {
    serde_json::from_value(value).map_err(|_| IpcError::Schema)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchPayload {
    query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SoundCloudLinkPayload {
    permalink: banana_core::soundcloud::Permalink,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizedPayload {
    music_user_token: Secret,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthFailedPayload {
    reason: AuthFailure,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrayPayload {
    action: TrayActionWire,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CollectionPayload {
    source: StrictSource,
    start_at: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StrictSource {
    kind: banana_core::track::SourceKind,
    id: banana_core::ids::SourceId,
    title: banana_core::track::PlainText,
}

impl From<StrictSource> for banana_core::track::SourceRef {
    fn from(source: StrictSource) -> Self {
        Self {
            kind: source.kind,
            id: source.id,
            title: source.title,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingPayload {
    key: SettingKey,
    value: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowThemePayload {
    light: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyPayload {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveFolderPayload {
    index: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppleSignInPayload {
    click: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppleArtistPayload {
    artist: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppleMixPayload {
    seed: String,
    artist: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppleHiResArtPayload {
    art_url: String,
}

/// An Apple catalog id that is safe in a request path or as non-reference card metadata: letters, digits, `.`, `_` and
/// `-`, with at least one letter or digit, no `..`, at most [`MAX_APPLE_ID_BYTES`].
pub fn is_apple_path_id(s: &str) -> bool {
    (1..=MAX_APPLE_ID_BYTES).contains(&s.len())
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && s.bytes().any(|b| b.is_ascii_alphanumeric())
}

fn parse_payload(op: OpName, payload: Value) -> Result<Inbound, IpcError> {
    use OpName::*;
    Ok(match op {
        AddSoundCloudLink => {
            let SoundCloudLinkPayload { permalink } = parse(payload)?;
            Inbound::AddSoundCloudLink(permalink)
        }
        Search | AppleSearch => {
            let SearchPayload { query } = parse(payload)?;
            if query.len() > MAX_QUERY_BYTES {
                return Err(IpcError::Bounds);
            }
            if op == AppleSearch {
                Inbound::AppleSearch { query }
            } else {
                Inbound::Search { query }
            }
        }
        AppleSignIn => {
            let AppleSignInPayload { click } = parse(payload)?;
            Inbound::AppleSignIn { click }
        }
        AppleArtist => {
            let AppleArtistPayload { artist } = parse(payload)?;
            if !is_apple_path_id(&artist) {
                return Err(IpcError::Bounds);
            }
            let artist = banana_core::ids::CatalogId::new(artist).map_err(|_| IpcError::Bounds)?;
            Inbound::AppleArtist { artist }
        }
        AppleMix => {
            let AppleMixPayload { seed, artist } = parse(payload)?;
            if !is_apple_path_id(&seed) || !is_apple_path_id(&artist) {
                return Err(IpcError::Bounds);
            }
            let seed = banana_core::ids::CatalogId::new(seed).map_err(|_| IpcError::Bounds)?;
            let artist = banana_core::ids::CatalogId::new(artist).map_err(|_| IpcError::Bounds)?;
            Inbound::AppleMix { seed, artist }
        }
        AppleBrowse => {
            let request: AppleBrowseRequest = parse(payload)?;
            request.validate()?;
            Inbound::AppleBrowse(request)
        }
        AppleHiResArt => {
            let AppleHiResArtPayload { art_url } = parse(payload)?;
            if !is_art_route(&art_url) {
                return Err(IpcError::Bounds);
            }
            Inbound::AppleHiResArt { art_url }
        }
        AppleSignOut | AppleRetry => {
            match payload {
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            if op == AppleSignOut {
                Inbound::AppleSignOut
            } else {
                Inbound::AppleRetry
            }
        }
        Authorized => {
            let AuthorizedPayload { music_user_token } = parse(payload)?;
            let token = music_user_token.expose_secret();
            if token.is_empty() || token.len() > 4096 || token.chars().any(char::is_whitespace) {
                return Err(IpcError::Bounds);
            }
            Inbound::Authorized { music_user_token }
        }
        AuthFailed => {
            let AuthFailedPayload { reason } = parse(payload)?;
            Inbound::AuthFailed { reason }
        }
        PlayerReport => Inbound::PlayerReport(parse_report(payload)?),
        StartCollection => {
            let CollectionPayload { source, start_at } = parse(payload)?;
            // The relay hands this request to the catalog client to populate tracks.
            Inbound::Command(Command::StartCollection {
                source: source.into(),
                tracks: Vec::new(),
                start_at,
            })
        }
        TrayAction => {
            let TrayPayload { action } = parse(payload)?;
            Inbound::TrayAction(action)
        }
        RequestLibrary => {
            match payload {
                Value::Null => {}
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            Inbound::RequestLibrary
        }
        RequestSettings => {
            match payload {
                Value::Null => {}
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            Inbound::RequestSettings
        }
        SetSetting => {
            let SettingPayload { key, value } = parse(payload)?;
            Inbound::SetSetting { key, value }
        }
        WindowTheme => {
            let WindowThemePayload { light } = parse(payload)?;
            Inbound::WindowTheme { light }
        }
        AddFolder | Rescan | ClearArtCache => {
            match payload {
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            match op {
                AddFolder => Inbound::AddFolder,
                Rescan => Inbound::Rescan,
                ClearArtCache => Inbound::ClearArtCache,
                _ => unreachable!(),
            }
        }
        RemoveFolder => {
            let RemoveFolderPayload { index } = parse(payload)?;
            if index >= 16 {
                return Err(IpcError::Bounds);
            }
            Inbound::RemoveFolder { index: index as u8 }
        }
        SignOut | RequestDiagnostics | Activate | WindowClosed | Quit => {
            if !payload.is_null() {
                parse::<EmptyPayload>(payload)?;
            }
            match op {
                SignOut => Inbound::SignOut,
                RequestDiagnostics => Inbound::RequestDiagnostics,
                Activate => Inbound::Activate,
                WindowClosed => Inbound::WindowClosed,
                Quit => Inbound::Quit,
                _ => unreachable!(),
            }
        }
        _ => Inbound::Command(parse_command(op, payload)?),
    })
}

fn parse_report(payload: Value) -> Result<banana_core::player::PlayerReport, IpcError> {
    if matches!(
        payload.get("type").and_then(Value::as_str),
        Some("ready" | "engineRestarted")
    ) && payload.as_object().is_some_and(|object| object.len() != 1)
    {
        return Err(IpcError::Schema);
    }
    let report = parse(payload)?;
    if matches!(
        report,
        banana_core::player::PlayerReport::Duration { .. }
            | banana_core::player::PlayerReport::Sound { .. }
    ) {
        return Err(IpcError::NotAllowed);
    }
    Ok(report)
}

fn parse_command(op: OpName, payload: Value) -> Result<Command, IpcError> {
    let mut payload = match payload {
        Value::Object(object) => object,
        Value::Null => serde_json::Map::new(),
        _ => return Err(IpcError::Schema),
    };
    // An internally tagged unit variant can ignore extra fields, so check its
    // empty payload separately before adding the trusted tag.
    if matches!(
        op,
        OpName::Next
            | OpName::Previous
            | OpName::TogglePlay
            | OpName::SeekCancel
            | OpName::ClearQueue
    ) && !payload.is_empty()
    {
        return Err(IpcError::Schema);
    }
    if let Some(track) = payload.get("track").and_then(Value::as_object) {
        if track.keys().any(|key| {
            !matches!(
                key.as_str(),
                "identity" | "libraryId" | "title" | "artist" | "album" | "durationMs"
            )
        }) {
            return Err(IpcError::Schema);
        }
    }
    if let Some(source) = payload
        .get("origin")
        .and_then(|origin| origin.pointer("/source/source"))
    {
        parse::<StrictSource>(source.clone())?;
    }
    if payload
        .insert("type".to_owned(), Value::String(wire_name(&op)))
        .is_some()
    {
        return Err(IpcError::Schema);
    }
    if op == OpName::SetVolume
        && payload
            .get("percent")
            .and_then(Value::as_u64)
            .is_some_and(|percent| percent > 100)
    {
        return Err(IpcError::Bounds);
    }
    parse(Value::Object(payload))
}

fn wire_name(value: &impl Serialize) -> String {
    match serde_json::to_value(value).expect("protocol enum serializes") {
        Value::String(name) => name,
        _ => unreachable!("protocol enum is a string"),
    }
}

pub fn log_line(env: &RawEnvelope, bytes: usize) -> String {
    format!(
        "v{} id={} sender={} op={} bytes={}",
        env.v,
        env.id,
        wire_name(&env.sender),
        wire_name(&env.op),
        bytes
    )
}

fn frame(body: &[u8]) -> Result<Vec<u8>, IpcError> {
    if body.len() > MAX_FRAME_BYTES {
        return Err(IpcError::TooLarge);
    }
    let mut result = Vec::with_capacity(4 + body.len());
    result.extend_from_slice(&(body.len() as u32).to_le_bytes());
    result.extend_from_slice(body);
    Ok(result)
}

pub fn encode(msg: &Outbound) -> Result<Vec<u8>, IpcError> {
    let body = serde_json::to_vec(msg).map_err(|_| IpcError::Schema)?;
    frame(&body)
}

/// The returned frame contains a credential and belongs on the Player channel.
pub fn encode_player_configure(developer_token: &Secret) -> Result<Vec<u8>, IpcError> {
    use zeroize::Zeroize;

    const PREFIX: &[u8] = br#"{"op":"configure","payload":{"developerToken":"#;
    const SUFFIX: &[u8] = b"}}";

    let token = developer_token.expose_secret();
    // JSON string escaping expands each input byte to at most `\u00XX`
    // (6 bytes), so this capacity covers prefix, escaped token and suffix
    // without reallocating and leaving token fragments in a freed buffer.
    let capacity = PREFIX.len() + token.len().saturating_mul(6) + SUFFIX.len();
    let mut body = Vec::with_capacity(capacity);
    body.extend_from_slice(PREFIX);
    serde_json::to_writer(&mut body, token).expect("strings serialize to memory");
    body.extend_from_slice(SUFFIX);
    let result = frame(&body);
    body.zeroize();
    result
}

#[cfg(test)]
mod tests;
