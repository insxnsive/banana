//! Bounded v1 messages from the desktop relay.

pub use banana_addon::{HomeShelf, LibraryList};
use banana_core::{secret::Secret, session::Command};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::fmt;

pub mod art;
pub use art::*;
pub mod artist_look;
pub use artist_look::*;

pub mod bridge;
pub use bridge::*;

pub mod library;
pub use library::*;
pub mod local;
pub use local::LocalLibrary;

pub mod settings;
pub use settings::*;
pub mod themes;
pub use themes::*;

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_FRAME_BYTES: usize = 65_536;
pub const MAX_QUERY_BYTES: usize = 256;
/// The most parts one `saveListenerData` document may come in.
pub const MAX_LISTENER_PARTS: u16 = 512;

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
    LyricsSearch,
    PlayNext,
    PlayNextRun,
    AddToEnd,
    InsertBefore,
    AppendArtistTrack,
    AppendAutoplay,
    AddSoundCloudLink,
    /// The cover of one liked SoundCloud song, by its public link. The answer is a `soundCloudCover` message.
    SoundCloudCover,
    PlayNow,
    StartCollection,
    StartList,
    ExtendList,
    ResolveKeepQueue,
    Move,
    MoveTo,
    Remove,
    RemoveMany,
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
    RequestPlaylistGenre,
    SetPlaylistGenre,
    /// A song's lyrics timing, saved on this PC.
    RequestLyricsOffset,
    SetLyricsOffset,
    SetSetting,
    SaveListenerData,
    /// The equalizer and loudness normalization for local playback.
    SetSound,
    /// The page's current light/dark theme, for painting the native window frame. Local to the shell; no host reply.
    WindowTheme,
    WindowMode,
    /// The full screen player opened (`on`) or closed: the host sends audio levels only while it is open.
    WatchLevels,
    /// The lyrics of the queue entry that is playing. The answer is a `lyrics` message.
    RequestLyrics,
    AddFolder,
    RemoveFolder,
    Rescan,
    ClearArtCache,
    RequestThemes,
    OpenThemesFolder,
    RequestThemeGallery,
    InstallTheme,
    RemoveTheme,
    AppleSignIn,
    AppleSignOut,
    AppleRetry,
    AppleSearch,
    AppleArtist,
    AppleArtistPlay,
    AppleArtistMotion,
    ArtistLook,
    ArtistLookMotion,
    AppleMix,
    AppleStation,
    AppleFavorite,
    AppleLibraryWrite,
    AppleBrowse,
    AppleHiResArt,
    AppleArtDemand,
    AppleArtMiss,
    ProviderSearch,
    ProviderSearchCatalog,
    /// One song of an add-on by its reference, when the listener presses a song kept from an earlier run. Answered by
    /// `providerLookup`.
    ProviderLookup,
    ProviderArtist,
    ProviderCollection,
    ProviderArtistTracks,
    ProviderRelated,
    ProviderLibrary,
    ProviderHome,
    SetAddonEnabled,
    InstallAddon,
    UninstallAddon,
    AddonAccount,
    OpenAddonSignIn,
    CheckAddonUpdates,
    CheckForUpdate,
    DismissUpdate,
    OpenReleasePage,
    InstallUpdate,
    SoloistState,
    SoloistPick,
    SoloistKey,
    SoloistPair,
    SoloistCancel,
    SoloistRemove,
    SetUseSoloist,
    SoloistGuideClosed,
    OpenSoloistPage,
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

/// One part of the page's own document: likes, playlists, play counts and page settings. `text` is a piece of its JSON.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerPart {
    /// Counts up with every save, from 1 for each page.
    pub save: u32,
    /// From 0, in order.
    pub part: u16,
    pub parts: u16,
    pub text: String,
}

/// The text is the listener's own, so it never reaches a log line.
impl fmt::Debug for ListenerPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SaveListenerData")
            .field("part", &self.part)
            .field("text_len", &self.text.len())
            .finish()
    }
}

/// What became of a `saveListenerData` document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ListenerSave {
    Saved,
    /// A part did not arrive: send the whole document again.
    Resend,
    /// The disk refused it. The host keeps trying.
    Failed,
    TooLarge,
    /// Not a document.
    Refused,
    /// The saved file is not Banana's to change in this run, so nothing is written.
    Off,
}

/// What Settings and the setup guide ask about Spotify's Soloist. The key prints redacted.
#[derive(Clone, Debug)]
pub enum SoloistOp {
    /// Send the `soloist` view now.
    State,
    /// Choose the downloaded zip, or `soloist.exe`, in a file dialog.
    Pick,
    /// Save the listener's own key in Soloist.
    Key(Secret),
    Pair,
    /// Stop a pairing or a key being saved, and forget the last problem.
    Cancel,
    /// Delete Banana's Soloist folder.
    Remove,
    /// The "Use Soloist" switch.
    Use(bool),
    /// "Not now" in the setup guide.
    GuideClosed,
    OpenPage(SoloistPage),
}

/// The two Spotify pages the guide opens. The page names one; the host holds the addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SoloistPage {
    Download,
    Key,
}

/// Stage 2: typed. Each payload struct uses deny_unknown_fields.
pub enum Inbound {
    SaveListenerData(ListenerPart),
    Command(banana_core::session::Command),
    Search {
        query: String,
    },
    /// Find local songs by a line of their lyrics. Answered by `lyricsMatches`, once or more while they are read.
    LyricsSearch {
        query: String,
    },
    AddSoundCloudLink(
        banana_core::soundcloud::Permalink,
        banana_core::session::SoundCloudPlacement,
    ),
    /// The page shows a liked SoundCloud song without a cover. The link is checked by the host.
    SoundCloudCover {
        link: String,
    },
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
    RequestPlaylistGenre(String),
    SetPlaylistGenre {
        key: String,
        genre: Option<String>,
    },
    RequestLyricsOffset(String),
    /// How much earlier (positive) or later lyrics show for the song, in milliseconds. The store rounds and limits it.
    SetLyricsOffset {
        key: String,
        ms: i32,
    },
    SelectOutputDevice(Option<String>),
    /// One of the output choices for local files: exclusive mode, rate, bit depth or resampler.
    SetOutputQuality(OutputQualityChange),
    /// What the Discord card shows.
    SetDiscordCard(DiscordCardChange),
    SetSetting {
        key: SettingKey,
        value: bool,
    },
    /// A change to the equalizer or to loudness normalization. Only the fields sent change.
    SetSound(SoundChange),
    /// The app's current light theme (`true` = light, `false` = dark) so the desktop shell can paint its native caption
    /// and frame to match. Consumed by the desktop bridge; the host keeps no state for it.
    WindowTheme {
        light: bool,
    },
    /// The compact mini player (`mini`) and whether its window stays above others (`on_top`). The desktop shell resizes the
    /// window, restores it on leaving, and sets always-on-top; consumed by the desktop bridge like `WindowTheme`, so the
    /// host keeps no state for it.
    WindowMode {
        mini: bool,
        on_top: bool,
    },
    /// The full screen player opened (`on: true`) or closed. The host sends `audioLevels` only while it is open.
    WatchLevels {
        on: bool,
    },
    RequestLyrics {
        entry: banana_core::ids::EntryId,
    },
    AddFolder,
    RemoveFolder {
        index: u8,
    },
    Rescan,
    ClearArtCache,
    /// Read the themes folder and list what is in it.
    RequestThemes,
    /// Open the themes folder in Explorer. The page names no folder: the desktop opens its own.
    OpenThemesFolder,
    /// The listener opened the theme gallery, or asked again.
    RequestThemeGallery,
    /// Install a theme from the gallery, or update it.
    InstallTheme {
        id: String,
    },
    RemoveTheme {
        id: String,
    },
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
    AppleArtistPlay {
        artist: banana_core::ids::CatalogId,
    },
    /// The page wants the motion header of the artist it shows, or, without `artist`, no longer shows any: the host then
    /// drops the clip it holds. `wide` asks for the 1080p rendition, and `still` for the still frame alone (reduced motion).
    AppleArtistMotion {
        artist: Option<banana_core::ids::CatalogId>,
        wide: bool,
        still: bool,
    },
    /// The page opened a Spotify or SoundCloud artist. Only while `appleArtistLook` is on may the host ask Apple Music for
    /// that artist's video, logo and banner. The answer is one `artistLook` with this message's id.
    ArtistLook(ArtistLookAsk),
    /// The video of the look answered to `artistLook` id `look`, as `appleArtistMotion` asks for Apple's own artist pages.
    /// Without `look` the page shows none any more, and the host drops the clip.
    ArtistLookMotion {
        look: Option<u32>,
        wide: bool,
        still: bool,
    },
    /// A Banana-built "Similar artists mix": the seed song's catalog id and its credited artist. Both must be ids the host
    /// already gave the page.
    AppleMix {
        seed: banana_core::ids::CatalogId,
        artist: banana_core::ids::CatalogId,
    },
    /// The next songs of a station, for a click on its card or because few of its songs are left in Up next. `station` is the
    /// reference of a station card the host gave the page. Apple counts the songs as handed out, so the page asks only then.
    AppleStation {
        station: ResourceRef,
    },
    /// The listener clicked the heart of an Apple song: add it to their Apple Music favorites. The host takes only a song it
    /// gave the page, and only while Apple Music is connected.
    AppleFavorite {
        song: banana_core::ids::CatalogId,
    },
    /// The listener asked for a change in their Apple Music library: songs into a playlist, a new playlist, or something saved.
    AppleLibraryWrite(AppleLibraryWrite),
    /// A read-only Home or Library browse request. `detail` and `cursor` are opaque host-issued handles; no upstream
    /// path, URL, ID or account credential crosses this boundary.
    AppleBrowse(AppleBrowseRequest),
    /// The page shows the Apple cover at `art_url` (a local art route path it was given) on a large surface and asks for
    /// its high-resolution form. The host derives the source itself; no remote address crosses this boundary.
    AppleHiResArt {
        art_url: String,
    },
    /// Covers the page now shows, or no longer shows, by token.
    AppleArtDemand(AppleArtDemand),
    /// A cover the page was given and could not show.
    AppleArtMiss(AppleArtMiss),
    /// A search of one source (such as `soundcloud`) that an add-on serves. Answered by `providerSearchResults`.
    ProviderSearch {
        source: String,
        query: String,
    },
    /// The artists, albums and playlists of a search, from an add-on with `catalogSearch`. Answered by
    /// `providerSearchCatalog`. A request of its own, so the tracks never wait for it.
    ProviderSearchCatalog {
        source: String,
        query: String,
    },
    /// One song of an add-on by its reference (`target`, such as a `spotify:track:` reference), for a song recently played
    /// on an earlier day that the listener pressed. Answered by `providerLookup`.
    ProviderLookup {
        source: String,
        target: String,
    },
    /// Artist page request for an add-on with the `browse` capability. Answered by `providerArtist`. `shelf` marks one that
    /// Home asked for by itself, for a shelf, never one the listener opened or a Try again.
    ProviderArtist {
        source: String,
        target: String,
        shelf: bool,
    },
    /// Album or playlist page request for an add-on with the `browse` capability. Answered by `providerCollection`. With
    /// `cover_only` the answer leaves out the tracks, and only the page's own picture follows.
    ProviderCollection {
        source: String,
        target: String,
        cover_only: bool,
    },
    /// One page of all an artist's tracks, for an add-on whose hello listed `browseTracks`. `cursor` is absent for the first
    /// page and otherwise the `next` of the page before. Answered by `providerArtistTracks`.
    ProviderArtistTracks {
        source: String,
        target: String,
        cursor: Option<String>,
    },
    /// One page of a list of the account signed in to the add-on of `source`, for one whose hello listed `library`. `cursor` is
    /// as in `ProviderArtistTracks`. Answered by `providerLibrary`.
    ProviderLibrary {
        source: String,
        list: LibraryList,
        cursor: Option<String>,
    },
    /// One shelf of Home from the add-on of `source`, for one whose hello listed `home`. Answered by `providerHome`.
    ProviderHome {
        source: String,
        shelf: HomeShelf,
    },
    /// Songs similar to one track, for an add-on whose hello listed `related`. Answered by `providerRelated`.
    ProviderRelated {
        source: String,
        target: String,
    },
    /// The user turned an add-on on or off in Settings.
    SetAddonEnabled {
        id: String,
        enabled: bool,
    },
    /// Install an official add-on, or update it. The page only names it; the host knows where it comes from.
    InstallAddon {
        id: String,
    },
    /// Remove an installed add-on and its data.
    UninstallAddon {
        id: String,
    },
    /// Sign in to, or out of, a running add-on's account.
    AddonAccount {
        id: String,
        sign_in: bool,
    },
    /// Open the sign-in link a running add-on gave. The page names the add-on only; the host holds the link. `auto` is
    /// true when the page opens it without a click on Open link, which the host allows only for Last.fm's own page.
    OpenAddonSignIn {
        id: String,
        auto: bool,
    },
    /// Debug builds only: look for newer releases of the installed official add-ons now.
    CheckAddonUpdates,
    /// Ask now whether a newer Banana is released.
    CheckForUpdate,
    /// Put the notice about the newer version away for good.
    DismissUpdate,
    /// Open the release page of the newer version. The page sends no address: the host builds it.
    OpenReleasePage,
    /// Download, check and install the newer version, then start Banana again. Only after the listener pressed Update.
    InstallUpdate,
    /// The Soloist setup steps and switch.
    Soloist(SoloistOp),
}

impl fmt::Debug for Inbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command(command) => f.debug_tuple("Command").field(command).finish(),
            Self::SaveListenerData(part) => part.fmt(f),
            Self::Search { query } => f
                .debug_struct("Search")
                .field("query_len", &query.len())
                .finish(),
            Self::LyricsSearch { query } => f
                .debug_struct("LyricsSearch")
                .field("query_len", &query.len())
                .finish(),
            Self::AddSoundCloudLink(..) => f.write_str("AddSoundCloudLink"),
            Self::SoundCloudCover { .. } => f.write_str("SoundCloudCover"),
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
            Self::SelectOutputDevice(_) => f.write_str("SelectOutputDevice"),
            Self::SetOutputQuality(change) => {
                f.debug_tuple("SetOutputQuality").field(change).finish()
            }
            Self::SetDiscordCard(change) => f.debug_tuple("SetDiscordCard").field(change).finish(),
            Self::RequestPlaylistGenre(_) => f.write_str("RequestPlaylistGenre"),
            Self::SetPlaylistGenre { .. } => f.write_str("SetPlaylistGenre"),
            Self::RequestLyricsOffset(_) => f.write_str("RequestLyricsOffset"),
            Self::SetLyricsOffset { ms, .. } => f
                .debug_struct("SetLyricsOffset")
                .field("ms", ms)
                .finish_non_exhaustive(),
            Self::RequestSettings => f.write_str("RequestSettings"),
            Self::SetSetting { key, value } => f
                .debug_struct("SetSetting")
                .field("key", key)
                .field("value", value)
                .finish(),
            Self::SetSound(change) => f.debug_tuple("SetSound").field(change).finish(),
            Self::WindowTheme { light } => {
                f.debug_struct("WindowTheme").field("light", light).finish()
            }
            Self::WindowMode { mini, on_top } => f
                .debug_struct("WindowMode")
                .field("mini", mini)
                .field("on_top", on_top)
                .finish(),
            Self::WatchLevels { on } => f.debug_struct("WatchLevels").field("on", on).finish(),
            Self::RequestLyrics { entry } => f
                .debug_struct("RequestLyrics")
                .field("entry", entry)
                .finish(),
            Self::AddFolder => f.write_str("AddFolder"),
            Self::RemoveFolder { index } => f
                .debug_struct("RemoveFolder")
                .field("index", index)
                .finish(),
            Self::Rescan => f.write_str("Rescan"),
            Self::ClearArtCache => f.write_str("ClearArtCache"),
            Self::RequestThemes => f.write_str("RequestThemes"),
            Self::OpenThemesFolder => f.write_str("OpenThemesFolder"),
            Self::RequestThemeGallery => f.write_str("RequestThemeGallery"),
            Self::InstallTheme { .. } => f.write_str("InstallTheme"),
            Self::RemoveTheme { .. } => f.write_str("RemoveTheme"),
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
            Self::AppleArtistPlay { .. } => f.write_str("AppleArtistPlay"),
            Self::AppleArtistMotion { .. } => f.write_str("AppleArtistMotion"),
            Self::ArtistLook(ask) => f.debug_tuple("ArtistLook").field(ask).finish(),
            Self::ArtistLookMotion { .. } => f.write_str("ArtistLookMotion"),
            Self::AppleMix { seed, artist } => f
                .debug_struct("AppleMix")
                .field("seed", seed)
                .field("artist", artist)
                .finish(),
            Self::AppleStation { .. } => f.write_str("AppleStation"),
            Self::AppleFavorite { song } => {
                f.debug_struct("AppleFavorite").field("song", song).finish()
            }
            Self::AppleLibraryWrite(write) => write.fmt(f),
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
            Self::AppleArtDemand(demand) => f
                .debug_struct("AppleArtDemand")
                .field("add", &demand.add.len())
                .field("remove", &demand.remove.len())
                .finish(),
            Self::AppleArtMiss(_) => f.write_str("AppleArtMiss"),
            Self::ProviderSearch { source, query } => f
                .debug_struct("ProviderSearch")
                .field("source", source)
                .field("query_len", &query.len())
                .finish(),
            Self::ProviderSearchCatalog { source, query } => f
                .debug_struct("ProviderSearchCatalog")
                .field("source", source)
                .field("query_len", &query.len())
                .finish(),
            Self::ProviderLookup { source, target } => f
                .debug_struct("ProviderLookup")
                .field("source", source)
                .field("target_len", &target.len())
                .finish(),
            Self::ProviderArtist {
                source,
                target,
                shelf,
            } => f
                .debug_struct("ProviderArtist")
                .field("source", source)
                .field("target_len", &target.len())
                .field("shelf", shelf)
                .finish(),
            Self::ProviderCollection {
                source,
                target,
                cover_only,
            } => f
                .debug_struct("ProviderCollection")
                .field("source", source)
                .field("target_len", &target.len())
                .field("cover_only", cover_only)
                .finish(),
            Self::ProviderArtistTracks {
                source,
                target,
                cursor,
            } => f
                .debug_struct("ProviderArtistTracks")
                .field("source", source)
                .field("target_len", &target.len())
                .field("has_cursor", &cursor.is_some())
                .finish(),
            Self::ProviderLibrary {
                source,
                list,
                cursor,
            } => f
                .debug_struct("ProviderLibrary")
                .field("source", source)
                .field("list", list)
                .field("has_cursor", &cursor.is_some())
                .finish(),
            Self::ProviderHome { source, shelf } => f
                .debug_struct("ProviderHome")
                .field("source", source)
                .field("shelf", shelf)
                .finish(),
            Self::ProviderRelated { source, target } => f
                .debug_struct("ProviderRelated")
                .field("source", source)
                .field("target_len", &target.len())
                .finish(),
            Self::SetAddonEnabled { id, enabled } => f
                .debug_struct("SetAddonEnabled")
                .field("id", id)
                .field("enabled", enabled)
                .finish(),
            Self::InstallAddon { id } => f.debug_struct("InstallAddon").field("id", id).finish(),
            Self::UninstallAddon { id } => {
                f.debug_struct("UninstallAddon").field("id", id).finish()
            }
            Self::AddonAccount { id, sign_in } => f
                .debug_struct("AddonAccount")
                .field("id", id)
                .field("sign_in", sign_in)
                .finish(),
            Self::OpenAddonSignIn { id, auto } => f
                .debug_struct("OpenAddonSignIn")
                .field("id", id)
                .field("auto", auto)
                .finish(),
            Self::CheckAddonUpdates => f.write_str("CheckAddonUpdates"),
            Self::CheckForUpdate => f.write_str("CheckForUpdate"),
            Self::DismissUpdate => f.write_str("DismissUpdate"),
            Self::OpenReleasePage => f.write_str("OpenReleasePage"),
            Self::InstallUpdate => f.write_str("InstallUpdate"),
            Self::Soloist(op) => f.debug_tuple("Soloist").field(op).finish(),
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
    /// A file of the player is missing, changed or added, so it was not started. Installing Banana again repairs it.
    HelperAltered,
    TokenInvalid,
    TokenExpired,
    /// With `connected` or `signedOut`: the developer token runs out within days and needs replacing.
    TokenExpiring,
    /// With `signedOut`: the player uses the backup token server's token, which needs its own sign-in.
    BackupSignIn,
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
    /// With `connected`: Apple did not sign the account out.
    SignOutFailed,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateState {
    /// Not asked in this run.
    #[default]
    Idle,
    Checking,
    Current,
    Available,
    NoRelease,
    Failed,
    /// The listener pressed Update: the installer is downloading.
    Downloading,
    /// Checked and started: the installer closes Banana and starts it again.
    Installing,
    /// The update did not go through. `reason` says why.
    UpdateFailed,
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

/// Where an online lyrics lookup stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LyricsOnline {
    Searching,
    Unreachable,
}

/// One song found by its lyrics, with the line that holds the words. `Debug` prints no lyrics.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct LyricsMatch {
    pub id: String,
    pub line: String,
}

impl std::fmt::Debug for LyricsMatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LyricsMatch")
            .field("id", &self.id)
            .field("line_len", &self.line.len())
            .finish()
    }
}

/// Why a picked folder was not added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderRefusal {
    /// It is listed already, or lies inside a listed folder.
    AlreadyListed,
    /// A listed folder lies inside it.
    ContainsListed,
    /// It is a link, or no folder is there any more.
    NotAFolder,
    /// The list is full.
    ListFull,
    /// Its path cannot be used.
    BadPath,
}

/// A row of playlists on Home, under the service's own title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeRowView {
    pub title: banana_core::track::PlainText,
    pub collections: Vec<banana_addon::ProviderCollectionSummaryView>,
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
    PlaylistGenre {
        key: String,
        genre: Option<String>,
    },
    /// A song's saved lyrics timing (0 when none). The reply to `requestLyricsOffset` and `setLyricsOffset`.
    LyricsOffset {
        key: String,
        ms: i32,
    },
    /// The color themes in the themes folder, and the folders Banana could not use.
    Themes(ThemeList),
    /// The theme gallery's list, after it is asked for and after an install or remove.
    ThemeGallery(GalleryList),
    /// A settings change could not be written to disk. It still applies for
    /// this run. The page owns the wording; there is no payload.
    SettingsSaveFailed,
    /// The settings file could not be used at this start, so the defaults apply. Sent once, when the page has loaded.
    /// The page owns the wording; there is no payload.
    SettingsReset,
    /// A folder the user picked was not added to the library. The page owns the wording.
    FolderRefused {
        reason: FolderRefusal,
    },
    /// The answer to a `saveListenerData` document, once it is on disk or cannot be.
    ListenerSaved {
        save: u32,
        state: ListenerSave,
    },
    /// What Settings shows of the Discord card: the activities the desktop would send to Discord for the current or last
    /// song, built by the code that sends them, or null without a song. Sent only while Discord is on, when it changes.
    DiscordPreview(serde_json::Value),
    /// How loud the local song playing now is, for the full screen player's motion. Sent when it changes, a few times a
    /// second at most; `null` once no local song plays (paused, stopped, or a streaming source, whose audio Banana does
    /// not hear).
    AudioLevels(Option<banana_core::sound::AudioLevels>),
    /// The answer to `requestLyrics`: the lyrics of that queue entry, or null when Banana has none for it. `online` says
    /// that a lookup is still running (a second answer follows) or that LRCLIB could not be reached.
    Lyrics {
        entry: banana_core::ids::EntryId,
        lyrics: Option<banana_core::lyrics::Lyrics>,
        #[serde(skip_serializing_if = "Option::is_none")]
        online: Option<LyricsOnline>,
    },
    Snapshot(banana_core::session::QueueSnapshot),
    /// The song `entry` is at `position_ms`, and nothing else changed since the last `snapshot`. Sent as a song plays and
    /// while the seek bar is dragged. `age_ms` says how long ago the sound was at `position_ms`, when the player knows;
    /// left out when it is now.
    Position {
        entry: banana_core::ids::EntryId,
        position_ms: u32,
        #[serde(skip_serializing_if = "is_zero")]
        age_ms: u32,
    },
    Notice(banana_core::notice::Notice),
    Prompt(banana_core::queue::KeepQueuePrompt),
    SearchResults {
        query_id: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
    },
    /// What is known about a newer Banana. Sent after `requestSettings` and whenever it changes, and only by a host that
    /// can ask.
    UpdateStatus {
        state: UpdateState,
        #[serde(skip_serializing_if = "Option::is_none")]
        version: Option<String>,
        /// The listener already put the notice for `version` away.
        dismissed: bool,
        /// While downloading: how much has arrived, 0 to 100.
        #[serde(skip_serializing_if = "Option::is_none")]
        percent: Option<u8>,
        /// After a failed update: one word for why.
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Local songs whose lyrics hold what `lyricsSearch` asked for. `done` is false while lyrics are still being read;
    /// another answer then follows.
    LyricsMatches {
        query_id: u32,
        songs: Vec<LyricsMatch>,
        done: bool,
    },
    /// Where the listener's Soloist stands, for Settings and the setup guide. The host shapes it; it holds no key, no
    /// account and no file path.
    Soloist(Value),
    /// The installed add-ons for Settings. Sent only once there is at least one, so a Banana without add-ons sends
    /// nothing new.
    Addons {
        addons: Vec<banana_addon::AddonView>,
        /// True while an official add-on is installed: Settings then shows "Check for update".
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        can_check_updates: bool,
        /// True while a check that button asked for runs.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        checking_updates: bool,
    },
    /// The answer to `providerSearch`. `failed` is true when the source could not be searched; `tracks` is then empty.
    /// `credits` holds the credited artists of each track, in the order of `tracks`, and is left out when no track has any.
    /// `dates` holds the day of each track, or null, the same way. `problem` says why it failed, when that is known.
    ProviderSearchResults {
        source: String,
        query_id: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
        #[serde(skip_serializing_if = "no_credits")]
        credits: Vec<Vec<banana_addon::ProviderCredit>>,
        #[serde(skip_serializing_if = "no_dates")]
        dates: Vec<Option<banana_addon::ProviderDate>>,
        failed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<BrowseProblem>,
    },
    /// The answer to `providerSearchCatalog`. `failed` is true when the source could not be asked; both lists are then
    /// empty.
    ProviderSearchCatalog {
        source: String,
        query_id: u32,
        artists: Vec<banana_addon::ProviderArtistView>,
        collections: Vec<banana_addon::ProviderCollectionSummaryView>,
        failed: bool,
    },
    /// The answer to `providerLookup`: the song the add-on gave, which may play from now on, or why there is none.
    ProviderLookup {
        source: String,
        query_id: u32,
        track: Option<banana_core::track::TrackMeta>,
        problem: Option<BrowseProblem>,
    },
    /// Covers of a `providerSearchResults` or `providerSearchCatalog` sent before, as they arrive. Each names its result
    /// by its place in `tracks`, or in `artists` or `collections` when it says so in `of`.
    ProviderSearchArt {
        source: String,
        query_id: u32,
        covers: Vec<ProviderCover>,
    },
    /// Pictures of a `providerArtist` or `providerCollection` sent before, as they arrive. A cover's `index` names what it
    /// is for: 0 is the page's own picture (the avatar, or the release's cover), then come the `tracks` in order, then an
    /// artist's `collections` in order, and last the wide picture of an `artist` with `banner`, the only one that may be
    /// a `.webp`.
    ProviderBrowseArt {
        source: String,
        query_id: u32,
        covers: Vec<ProviderCover>,
    },
    /// The answer to `providerArtist`. `failed` is true when the artist could not be loaded, and `problem` then says why
    /// when that is known. `credits` and `dates` are as in `providerSearchResults`.
    ProviderArtist {
        source: String,
        query_id: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        artist: Option<banana_addon::ProviderArtistView>,
        tracks: Vec<banana_core::track::TrackMeta>,
        #[serde(skip_serializing_if = "no_credits")]
        credits: Vec<Vec<banana_addon::ProviderCredit>>,
        #[serde(skip_serializing_if = "no_dates")]
        dates: Vec<Option<banana_addon::ProviderDate>>,
        collections: Vec<banana_addon::ProviderCollectionSummaryView>,
        failed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<BrowseProblem>,
    },
    /// The answer to `providerCollection`. `failed`, `problem`, `credits` and `dates` are as in `providerArtist`.
    ProviderCollection {
        source: String,
        query_id: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        collection: Option<banana_addon::ProviderCollectionView>,
        tracks: Vec<banana_core::track::TrackMeta>,
        #[serde(skip_serializing_if = "no_credits")]
        credits: Vec<Vec<banana_addon::ProviderCredit>>,
        #[serde(skip_serializing_if = "no_dates")]
        dates: Vec<Option<banana_addon::ProviderDate>>,
        failed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<BrowseProblem>,
    },
    /// The answer to `providerArtistTracks`: one page of the artist's tracks, newest first. `next` is the `cursor` that asks
    /// for the page after it, and is absent after the last page. `failed` is true when the page could not be loaded. Its
    /// pictures follow in a `providerBrowseArt` with the same `query_id`, where `index` 1 is the first of `tracks`.
    /// `partial` is true when some tracks of the page were left out to fit one message, so the list has a gap the page cannot
    /// fill: such a page has no `next`. It is left out when false. `dates` is as in `providerSearchResults`, `problem` as in
    /// `providerArtist`.
    ProviderArtistTracks {
        source: String,
        query_id: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
        #[serde(skip_serializing_if = "no_dates")]
        dates: Vec<Option<banana_addon::ProviderDate>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        next: Option<String>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        partial: bool,
        failed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<BrowseProblem>,
    },
    /// The answer to `providerLibrary`: one page of `list`. `likes` fills `tracks`, `following` fills `artists` and the playlist
    /// lists fill `collections`; the other two are left out. `next` and `partial` are as in `providerArtistTracks`, `failed` and
    /// `problem` as in `providerArtist`. The pictures follow in a `providerBrowseArt`, where `index` 1 is the first entry.
    /// `credits` is as in `providerSearchResults`, for `tracks`.
    ProviderLibrary {
        source: String,
        query_id: u32,
        list: LibraryList,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tracks: Vec<banana_core::track::TrackMeta>,
        #[serde(skip_serializing_if = "no_credits")]
        credits: Vec<Vec<banana_addon::ProviderCredit>>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        collections: Vec<banana_addon::ProviderCollectionSummaryView>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        artists: Vec<banana_addon::ProviderArtistView>,
        #[serde(skip_serializing_if = "Option::is_none")]
        next: Option<String>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        partial: bool,
        failed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<BrowseProblem>,
    },
    /// The answer to `providerHome`: one shelf. `picks` fills `rows`, the others `tracks`. The pictures follow in a
    /// `providerBrowseArt`, where `index` 1 is the first track, or the first playlist counting row after row.
    ProviderHome {
        source: String,
        query_id: u32,
        shelf: HomeShelf,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tracks: Vec<banana_core::track::TrackMeta>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        rows: Vec<HomeRowView>,
        failed: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        problem: Option<BrowseProblem>,
    },
    /// The answer to `providerRelated`: songs similar to the one asked about, which may be none. `failed` is true when
    /// they could not be asked for. Their pictures follow in a `providerBrowseArt` with the same `query_id`, where
    /// `index` 1 is the first of `tracks`.
    ProviderRelated {
        source: String,
        query_id: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
        failed: bool,
    },
    Player(banana_core::player::PlayerCommand),
    Error {
        code: IpcError,
    }, // serialize the variant name only
    /// The answer to `soundCloudCover`: the local art path of the song's cover, or null when it gets none.
    SoundCloudCover {
        link: String,
        art_url: Option<String>,
    },
    /// How a SoundCloud playlist link ended: `queued` songs joined Up next, in playlist order, each credited to its own
    /// uploader. `total` is the playlist's song count as SoundCloud gave it. `skipped` names at most
    /// [`MAX_SOUNDCLOUD_SKIPPED`] songs that were left out, with the reason; `omitted` counts the others left out.
    /// `capped` is true when the playlist had more songs than the host takes from one link.
    SoundCloudPlaylist {
        queued: u32,
        total: u32,
        skipped: Vec<SoundCloudSkipped>,
        omitted: u32,
        capped: bool,
    },
    /// Apple Music's state for the Settings card. `click` is present only while a Sign in button may render: the page sends
    /// it back with `appleSignIn`, once, as a render proof.
    AppleStatus {
        state: AppleState,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<AppleReason>,
        #[serde(skip_serializing_if = "Option::is_none")]
        click: Option<u32>,
        /// The account's store country, for a song's public link. Only while connected and once Apple has answered it.
        #[serde(skip_serializing_if = "Option::is_none")]
        storefront: Option<String>,
    },
    /// Apple Music search results, at most [`MAX_APPLE_RESULTS`] tracks. `query_id` is the id of the `appleSearch` message.
    AppleSearchResults {
        query_id: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
    },
    /// The page of one Apple Music artist, the answer to `appleArtist`. `request` is the id of the `appleArtist` message.
    /// At most [`MAX_APPLE_ARTIST_SONGS`] songs (top songs, each a catalog track the page may queue) and
    /// [`MAX_APPLE_ARTIST_ALBUMS`] albums. Its pictures are named in `appleArtPage` messages. The three fields after `albums`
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
        #[serde(skip_serializing_if = "Vec::is_empty")]
        play_excluded: Vec<banana_core::ids::CatalogId>,
        /// Apple has a motion header for this artist: the page may ask for it with `appleArtistMotion`.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        motion: bool,
        /// A banner picture follows for this artist, so the page draws its wide header at once.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        banner: bool,
        /// A reference the page reads the artist's singles and EPs with (an `artistSingles` read), issued by the worker for
        /// this page.
        #[serde(skip_serializing_if = "Option::is_none")]
        singles: Option<ResourceRef>,
        /// The same for the albums by others that the artist appears on (an `artistAppearsOn` read).
        #[serde(rename = "appearsOn", skip_serializing_if = "Option::is_none")]
        appears_on: Option<ResourceRef>,
    },
    /// The motion header asked for by the `appleArtistMotion` with id `request`: first the still frame's `/art/` path,
    /// then the same message again with the clip's `/media/` path. Neither means there is none to show.
    AppleArtistMotion {
        request: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        still: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        video: Option<String>,
    },
    /// Apple Music's look for the artist of the `artistLook` with id `request`: `/art/` paths of its banner and logo, and
    /// whether a video can be asked for with `artistLookMotion` (then `banner` is left out). Exactly one comes for each
    /// `artistLook`. One with none of them means the page stays as it is: off, not the same artist for sure, or no answer.
    ArtistLook {
        request: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        banner: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        logo: Option<String>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        motion: bool,
    },
    /// The video asked for by the `artistLookMotion` with id `request`, like `appleArtistMotion`: first the still frame's
    /// `/art/` path, then the same message again with the clip's `/media/` path. When the video can't be had, `still` is the
    /// banner's path if Apple has one. Neither means there is nothing to show.
    ArtistLookMotion {
        request: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        still: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        video: Option<String>,
    },
    AppleArtistPlay {
        request: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
        done: bool,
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
    /// The next songs of a station, the answer to an `appleStation`: in Apple's order, each once, at most
    /// [`MAX_APPLE_STATION_TRACKS`]. Every track joins the allowlist.
    AppleStation {
        request: u32,
        tracks: Vec<banana_core::track::TrackMeta>,
    },
    /// An `appleStation` that gave no songs: `request` is always the id of that message.
    AppleStationFailed {
        request: u32,
        code: AppleMixFailure,
    },
    /// What became of an `appleFavorite`: `request` is always the id of that message, and it is told once.
    AppleFavorite {
        request: u32,
        result: AppleFavoriteResult,
    },
    /// What became of an `appleLibraryWrite`: `request` is always the id of that message, and it is told once.
    AppleLibraryWrite {
        request: u32,
        result: AppleFavoriteResult,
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
    /// Optional private metadata sent immediately before the library playlist page for this request.
    ApplePlaylistGenreKey {
        id: u32,
        generation: u64,
        key: String,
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
    /// The covers of queue entries: the playing song and the ones after it, at most [`MAX_ART_RECORDS`] in one message, and
    /// only those that are new or changed. `reset` says the page forgets what it knew first. An entry keeps its cover
    /// whichever page queued it. `generation` changes with the account; the page names it when it asks.
    AppleArtBindings {
        generation: u32,
        reset: bool,
        items: Vec<QueueArtBinding>,
    },
    /// The covers of the items of one page the host sent before, at most [`MAX_ART_RECORDS`] in one message. An item is
    /// named by its place on that page; the cover is the same record a queue entry of the same song has. The page asks
    /// with `appleArtDemand` for the ones it shows. `generation` is the one of `appleArtBindings`.
    AppleArtPage {
        generation: u32,
        page: ArtPage,
        items: Vec<PageArtBinding>,
    },
    /// Covers the page knows whose state changed, at most [`MAX_ART_RECORDS`] in one message.
    AppleArtState {
        generation: u32,
        items: Vec<ArtRecord>,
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

/// What kind of resource a reference opens. A song reference names a recording; cards are albums, playlists, shelves,
/// genres, artists or stations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceKind {
    Song,
    Album,
    Playlist,
    Shelf,
    Artist,
    Genre,
    Station,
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
    /// The singles and EPs of the catalog artist an `appleArtistPage` named in `singles`. Can be paged.
    ArtistSingles,
    /// Albums by other artists that the catalog artist named in `appearsOn` appears on. Can be paged.
    ArtistAppearsOn,
    /// One Apple Music catalog search across songs, artists, albums and playlists. Needs `query`; one page, no cursor.
    Search,
    /// The storefront's Apple Music catalog genres, one page of genre cards.
    Genres,
    /// The storefront's most-played songs chart, optionally for one catalog genre reference. Can be paged.
    Charts,
}

/// The exact `appleBrowse` payload. `detail` is a typed resource reference whose `id` is a short host-issued opaque
/// handle; `cursor` is a short opaque continuation handle. `detail` is required for `playlistTracks`, `albumTracks`,
/// `artistAlbums`, `artistSingles` and `artistAppearsOn` (a catalog artist reference), optional for `recommendations` (a shelf reference) and `charts` (a catalog genre reference) and refused
/// elsewhere. `query` is required for `search` and refused elsewhere. `refresh` is explicit and always present; it cannot
/// be combined with `cursor`.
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
pub const MAX_APPLE_SHELF_ITEMS: usize = 12;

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

fn no_credits(credits: &[Vec<banana_addon::ProviderCredit>]) -> bool {
    credits.iter().all(Vec::is_empty)
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &u32) -> bool {
    *value == 0
}

fn no_dates(dates: &[Option<banana_addon::ProviderDate>]) -> bool {
    dates.iter().all(Option::is_none)
}

/// Why a search or a page of an add-on failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BrowseProblem {
    /// The add-on could not reach its service.
    Offline,
    /// The service asked to wait.
    RateLimited,
    NotFound,
    /// The add-on has an account and nobody is signed in to it.
    SignedOut,
    /// The add-on did not answer in time.
    TimedOut,
    /// No running add-on serves pages for the source.
    Off,
}

/// The cover of one add-on search result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderCover {
    /// The result's place in its list: `tracks`, unless `of` names another.
    pub index: u32,
    /// A local art route path (`/art/<32 hex>.jpg|png|webp`), never a remote address.
    pub art_url: String,
    /// Left out for a track's cover.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<CoverOf>,
}

/// Which list of a `providerSearchCatalog` a cover belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CoverOf {
    /// An artist's picture.
    Artist,
    /// An album's or playlist's cover.
    Collection,
}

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

/// The most songs one [`AppleLibraryWrite`] names. The helper takes no more in one command.
pub const MAX_APPLE_WRITE_SONGS: usize = 100;
/// The longest name of a new Apple Music playlist, in characters.
pub const MAX_APPLE_PLAYLIST_NAME_CHARS: usize = 100;

/// The changes the page may ask for in the listener's Apple Music library. A closed list: songs go by their catalog id,
/// and a playlist or an album by the reference of its card, never by an Apple path.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum AppleLibraryWrite {
    /// Songs go to the end of the playlist, in this order.
    AddToPlaylist {
        playlist: ResourceRef,
        songs: Vec<String>,
    },
    NewPlaylist {
        name: String,
        songs: Vec<String>,
    },
    SaveSongs {
        songs: Vec<String>,
    },
    SaveAlbum {
        album: ResourceRef,
    },
    /// A catalog album or playlist becomes one of the listener's Apple Music favorites.
    Favorite {
        item: ResourceRef,
    },
    /// The same for an artist the host gave the page, by its catalog id.
    FavoriteArtist {
        artist: String,
    },
    /// The listener clicked Unlike on a song: it leaves their Apple Music favorites too. A like is `appleFavorite`.
    UnfavoriteSong {
        song: String,
    },
    /// The way back from `Favorite`.
    Unfavorite {
        item: ResourceRef,
    },
    /// The way back from `FavoriteArtist`.
    UnfavoriteArtist {
        artist: String,
    },
    /// Every copy of one song leaves the playlist. `row` is the occurrence key of its row in that playlist's own page.
    RemoveFromPlaylist {
        playlist: ResourceRef,
        row: String,
    },
    RenamePlaylist {
        playlist: ResourceRef,
        name: String,
    },
    /// The playlist is gone for good. The page asks first and names it.
    DeletePlaylist {
        playlist: ResourceRef,
    },
    /// One row of the playlist's own page goes right behind another one, or to the start of the playlist without `after`. Both are
    /// occurrence keys, as in `RemoveFromPlaylist`.
    ReorderPlaylist {
        playlist: ResourceRef,
        row: String,
        after: Option<String>,
    },
}

/// The name of a playlist is the listener's own text, so it is left out.
impl fmt::Debug for AppleLibraryWrite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (action, songs) = match self {
            Self::AddToPlaylist { songs, .. } => ("AddToPlaylist", songs.len()),
            Self::NewPlaylist { songs, .. } => ("NewPlaylist", songs.len()),
            Self::SaveSongs { songs } => ("SaveSongs", songs.len()),
            Self::SaveAlbum { .. } => ("SaveAlbum", 0),
            Self::Favorite { .. } => ("Favorite", 0),
            Self::FavoriteArtist { .. } => ("FavoriteArtist", 0),
            Self::UnfavoriteSong { .. } => ("UnfavoriteSong", 1),
            Self::Unfavorite { .. } => ("Unfavorite", 0),
            Self::UnfavoriteArtist { .. } => ("UnfavoriteArtist", 0),
            Self::RemoveFromPlaylist { .. } => ("RemoveFromPlaylist", 1),
            Self::RenamePlaylist { .. } => ("RenamePlaylist", 0),
            Self::DeletePlaylist { .. } => ("DeletePlaylist", 0),
            Self::ReorderPlaylist { .. } => ("ReorderPlaylist", 1),
        };
        f.debug_struct("AppleLibraryWrite")
            .field("action", &action)
            .field("songs", &songs)
            .finish()
    }
}

impl AppleLibraryWrite {
    pub fn songs(&self) -> &[String] {
        match self {
            Self::AddToPlaylist { songs, .. }
            | Self::NewPlaylist { songs, .. }
            | Self::SaveSongs { songs } => songs,
            Self::UnfavoriteSong { song } => std::slice::from_ref(song),
            Self::SaveAlbum { .. }
            | Self::Favorite { .. }
            | Self::FavoriteArtist { .. }
            | Self::Unfavorite { .. }
            | Self::UnfavoriteArtist { .. }
            | Self::RemoveFromPlaylist { .. }
            | Self::RenamePlaylist { .. }
            | Self::DeletePlaylist { .. }
            | Self::ReorderPlaylist { .. } => &[],
        }
    }

    pub fn validate(&self) -> Result<(), IpcError> {
        if let Self::NewPlaylist { name, .. } | Self::RenamePlaylist { name, .. } = self {
            if name.trim() != name || name.is_empty() || name.chars().any(char::is_control) {
                return Err(IpcError::Schema);
            }
            if name.chars().count() > MAX_APPLE_PLAYLIST_NAME_CHARS {
                return Err(IpcError::Bounds);
            }
        }
        if let Self::RemoveFromPlaylist { row, .. } = self
            && !is_handle_text(row)
        {
            return Err(IpcError::Schema);
        }
        if let Self::ReorderPlaylist { row, after, .. } = self
            && (!is_handle_text(row)
                || after
                    .as_ref()
                    .is_some_and(|after| after == row || !is_handle_text(after)))
        {
            return Err(IpcError::Schema);
        }
        let (reference, fewest) = match self {
            Self::RemoveFromPlaylist { playlist, .. }
            | Self::ReorderPlaylist { playlist, .. }
            | Self::RenamePlaylist { playlist, .. }
            | Self::DeletePlaylist { playlist } => (
                Some((
                    playlist,
                    ResourceNamespace::Library,
                    &[ResourceKind::Playlist][..],
                )),
                0,
            ),
            Self::AddToPlaylist { playlist, .. } => (
                Some((
                    playlist,
                    ResourceNamespace::Library,
                    &[ResourceKind::Playlist][..],
                )),
                1,
            ),
            Self::NewPlaylist { .. } => (None, 0),
            Self::SaveSongs { .. } | Self::UnfavoriteSong { .. } => (None, 1),
            Self::SaveAlbum { album } => (
                Some((
                    album,
                    ResourceNamespace::Catalog,
                    &[ResourceKind::Album][..],
                )),
                0,
            ),
            Self::Favorite { item } | Self::Unfavorite { item } => (
                Some((
                    item,
                    ResourceNamespace::Catalog,
                    &[ResourceKind::Album, ResourceKind::Playlist][..],
                )),
                0,
            ),
            Self::FavoriteArtist { artist } | Self::UnfavoriteArtist { artist } => {
                if !is_apple_path_id(artist) {
                    return Err(IpcError::Bounds);
                }
                (None, 0)
            }
        };
        if let Some((reference, namespace, kinds)) = reference
            && (reference.provider != ResourceProvider::AppleMusic
                || reference.namespace != namespace
                || !kinds.contains(&reference.kind)
                || !is_handle_text(&reference.id))
        {
            return Err(IpcError::Schema);
        }
        let songs = self.songs();
        if !(fewest..=MAX_APPLE_WRITE_SONGS).contains(&songs.len())
            || !songs.iter().all(|song| is_apple_path_id(song))
        {
            return Err(IpcError::Bounds);
        }
        Ok(())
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
                    | ResourceKind::Genre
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
            AppleBrowseView::ArtistSingles | AppleBrowseView::ArtistAppearsOn => {
                if !self.detail.as_ref().is_some_and(|detail| {
                    detail.kind == ResourceKind::Artist
                        && detail.namespace == ResourceNamespace::Catalog
                }) {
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
            AppleBrowseView::Charts => {
                // The global chart has no detail; a genre chart names a catalog genre reference issued by Apple Music.
                if let Some(detail) = &self.detail {
                    if detail.kind != ResourceKind::Genre
                        || detail.namespace != ResourceNamespace::Catalog
                    {
                        return Err(IpcError::Schema);
                    }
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
    /// The singles and EPs of a catalog artist.
    #[serde(default)]
    pub artist_singles: bool,
    /// Albums by others that a catalog artist appears on.
    #[serde(default)]
    pub artist_appears_on: bool,
    /// Catalog search across songs, artists, albums and playlists.
    #[serde(default)]
    pub search: bool,
    /// Catalog genres for the storefront.
    #[serde(default)]
    pub genres: bool,
    /// Catalog most-played songs chart.
    #[serde(default)]
    pub charts: bool,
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
        artist_singles: false,
        artist_appears_on: false,
        search: false,
        genres: false,
        charts: false,
    };

    /// Connected reads. Apple documents no favorites list; the helper reads the playlist that Apple's web player marks
    /// with the "favorited" tag, and says it is unavailable when no playlist has it.
    pub const CONNECTED: Self = Self {
        recommendations: true,
        recent: true,
        library_songs: true,
        library_albums: true,
        library_artists: true,
        favorites: true,
        library_playlists: true,
        playlist_tracks: true,
        album_tracks: true,
        artist_albums: true,
        artist_singles: true,
        artist_appears_on: true,
        search: true,
        genres: true,
        charts: true,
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
            AppleBrowseView::ArtistSingles => self.artist_singles,
            AppleBrowseView::ArtistAppearsOn => self.artist_appears_on,
            AppleBrowseView::Search => self.search,
            AppleBrowseView::Genres => self.genres,
            AppleBrowseView::Charts => self.charts,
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
    /// Apple marks this song as popular on its album.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub popular: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genre_names: Vec<banana_core::track::PlainText>,
    pub occurrence_key: String,
    pub position: u32,
    pub track: banana_core::track::TrackMeta,
    pub availability: AppleRowAvailability,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_key: Option<AppleBrowseArtKey>,
    /// The song's release year (1000 to 2999), when Apple sent a usable `releaseDate`. Search song rows only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    /// The line of the lyrics the search matched, when Apple sent one. Search song rows only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyric: Option<banana_core::lyrics::LyricSnippet>,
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
    /// An album's release year (1000 to 2999), when Apple sent a usable `releaseDate`. Only on the album cards of `search`,
    /// `artistSingles` and `artistAppearsOn`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    /// Apple says that the listener may add songs to this library playlist. Left out for everything else, and for a playlist
    /// Apple does not say it about.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_add: bool,
    /// The same for deleting it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_delete: bool,
    /// Apple's description of a personal mix, at most [`MAX_APPLE_CARD_TEXT_BYTES`]. Catalog playlist cards only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mix_line: Option<String>,
}

/// One Apple recommendation shelf: a bounded title, a typed reference for its contents route, and at most
/// [`MAX_APPLE_SHELF_ITEMS`] nested items.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppleBrowseShelf {
    pub reference: ResourceRef,
    pub title: String,
    /// The artist the title names ("More from ..."), as a catalog artist card with its `catalog_id`. Only when Apple's answer
    /// named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<Box<AppleBrowseCard>>,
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
    /// No playlist of the account is marked as its Favorite Songs, so it is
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
/// The most tracks one `appleStation` message carries.
pub const MAX_APPLE_STATION_TRACKS: usize = 10;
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

/// The most skipped playlist songs one `soundCloudPlaylist` message names. The rest are only counted.
pub const MAX_SOUNDCLOUD_SKIPPED: usize = 8;

/// A playlist song that was left out: its place in the playlist (from 1), its title when SoundCloud gave one, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SoundCloudSkipped {
    pub position: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<banana_core::track::PlainText>,
    pub reason: SoundCloudSkipReason,
}

/// Why a playlist song was left out. A song is never queued with a missing or borrowed uploader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SoundCloudSkipReason {
    /// Private, removed, blocked in this region or otherwise not public.
    Unavailable,
    /// SoundCloud offers only a preview of it.
    Preview,
    /// Its uploader could not be confirmed.
    Credit,
}

/// Why a Banana-built Similar artists mix, or the next songs of a station, could not be given. Wire names as in [`IpcError`], plus `empty`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleMixFailure {
    /// Apple Music is not connected, or the helper could not take the mix reads now.
    AppleUnavailable,
    /// The helper has too many requests waiting. The page may ask again.
    AppleBusy,
    /// Apple has no top songs for this seed artist in this storefront.
    NotFound,
    /// The host does not hold this seed song or its credited artist: search or open the artist again. For a station: the
    /// card it came from belongs to an earlier sign-in.
    NotListed,
    /// Apple returned no playable tracks.
    Empty,
}

/// What became of a like, or of another change the page asked Apple Music to make.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppleFavoriteResult {
    /// Apple took it, or a later look showed that Apple has the like.
    Added,
    /// The same for a favorite the listener took back, a song that left a playlist and a deleted playlist.
    Removed,
    /// A playlist has its new name.
    Renamed,
    /// A playlist has its new order.
    Moved,
    /// Not sent: the playlist is too long to send back whole, or Apple's list of it could not be read whole.
    CannotReorder,
    /// Apple answered that it did not do it.
    Refused,
    /// Not done: Apple is limiting requests, or too many changes are waiting. The listener may try again.
    AppleBusy,
    /// Not sent: Apple Music is not connected, or its account changed.
    AppleUnavailable,
    /// Not sent: the host does not hold this song, album or playlist any more. Finding it again names it.
    NotListed,
    /// It was sent and nobody knows whether Apple kept it. Banana does not send it again by itself.
    Unconfirmed,
    /// As `Unconfirmed`, but the songs stand at the end of the playlist now. They may have stood there before.
    AtEnd,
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
    /// A reference the page opens the album's own page with (an `albumTracks` read), issued by the worker for this page.
    /// Absent when the worker could not issue one: the card then only shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<ResourceRef>,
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
    /// Opens the song's album page, when Apple named the album.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<ResourceRef>,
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
                | PlayNextRun
                | AddToEnd
                | InsertBefore
                | AppendArtistTrack
                | AppendAutoplay
                | AddSoundCloudLink
                | SoundCloudCover
                | PlayNow
                | StartCollection
                | StartList
                | ExtendList
                | ResolveKeepQueue
                | Move
                | MoveTo
                | Remove
                | RemoveMany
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
                | RequestPlaylistGenre
                | SetPlaylistGenre
                | RequestLyricsOffset
                | SetLyricsOffset
                | SetSetting
                | SaveListenerData
                | SetSound
                | WindowTheme
                | WindowMode
                | WatchLevels
                | RequestLyrics
                | LyricsSearch
                | AddFolder
                | RemoveFolder
                | Rescan
                | ClearArtCache
                | RequestThemes
                | OpenThemesFolder
                | RequestThemeGallery
                | InstallTheme
                | RemoveTheme
                | AppleSignIn
                | AppleSignOut
                | AppleRetry
                | AppleSearch
                | AppleArtist
                | AppleArtistPlay
                | AppleArtistMotion
                | ArtistLook
                | ArtistLookMotion
                | AppleMix
                | AppleStation
                | AppleFavorite
                | AppleLibraryWrite
                | AppleBrowse
                | AppleHiResArt
                | AppleArtDemand
                | AppleArtMiss
                | ProviderSearch
                | ProviderSearchCatalog
                | ProviderLookup
                | ProviderArtist
                | ProviderCollection
                | ProviderArtistTracks
                | ProviderRelated
                | ProviderLibrary
                | ProviderHome
                | SetAddonEnabled
                | InstallAddon
                | UninstallAddon
                | AddonAccount
                | OpenAddonSignIn
                | CheckAddonUpdates
                | CheckForUpdate
                | DismissUpdate
                | OpenReleasePage
                | InstallUpdate
                | SoloistState
                | SoloistPick
                | SoloistKey
                | SoloistPair
                | SoloistCancel
                | SoloistRemove
                | SetUseSoloist
                | SoloistGuideClosed
                | OpenSoloistPage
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
struct SoundCloudCoverPayload {
    link: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SoundCloudLinkPayload {
    permalink: banana_core::soundcloud::Permalink,
    /// Where the track goes once it resolves; Play next when absent.
    #[serde(default)]
    placement: banana_core::session::SoundCloudPlacement,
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
    #[serde(default)]
    picked: bool,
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
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WindowModePayload {
    mini: bool,
    on_top: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WatchLevelsPayload {
    on: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestLyricsPayload {
    entry: banana_core::ids::EntryId,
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
struct AppleArtistMotionPayload {
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    wide: bool,
    #[serde(default)]
    still: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtistLookMotionPayload {
    #[serde(default)]
    request: Option<u32>,
    #[serde(default)]
    wide: bool,
    #[serde(default)]
    still: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppleFavoritePayload {
    song: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppleStationPayload {
    station: ResourceRef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppleMixPayload {
    seed: String,
    artist: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderSearchPayload {
    source: String,
    query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderBrowsePayload {
    source: String,
    #[serde(rename = "ref")]
    target: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderArtistPayload {
    source: String,
    #[serde(rename = "ref")]
    target: String,
    #[serde(default)]
    shelf: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderCollectionPayload {
    source: String,
    #[serde(rename = "ref")]
    target: String,
    #[serde(default, rename = "cover")]
    cover_only: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderLibraryPayload {
    source: String,
    list: LibraryList,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderHomePayload {
    source: String,
    shelf: HomeShelf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProviderArtistTracksPayload {
    source: String,
    #[serde(rename = "ref")]
    target: String,
    #[serde(default)]
    cursor: Option<String>,
}

/// The longest key Soloist takes.
const MAX_SOLOIST_KEY_BYTES: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SoloistKeyPayload {
    key: Secret,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SoloistUsePayload {
    on: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SoloistPagePayload {
    page: SoloistPage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddonIdPayload {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddonAccountPayload {
    id: String,
    action: AddonAccountAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum AddonAccountAction {
    SignIn,
    SignOut,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenSignInPayload {
    id: String,
    #[serde(default)]
    auto: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddonEnabledPayload {
    id: String,
    enabled: bool,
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
        SoloistState | SoloistPick | SoloistPair | SoloistCancel | SoloistRemove
        | SoloistGuideClosed => {
            match payload {
                Value::Null => {}
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            Inbound::Soloist(match op {
                SoloistState => SoloistOp::State,
                SoloistPick => SoloistOp::Pick,
                SoloistPair => SoloistOp::Pair,
                SoloistCancel => SoloistOp::Cancel,
                SoloistRemove => SoloistOp::Remove,
                _ => SoloistOp::GuideClosed,
            })
        }
        SoloistKey => {
            let SoloistKeyPayload { key } = parse(payload)?;
            // The host checks the characters; this only bounds what it is handed.
            if key.expose_secret().len() > MAX_SOLOIST_KEY_BYTES {
                return Err(IpcError::Bounds);
            }
            Inbound::Soloist(SoloistOp::Key(key))
        }
        SetUseSoloist => {
            let SoloistUsePayload { on } = parse(payload)?;
            Inbound::Soloist(SoloistOp::Use(on))
        }
        OpenSoloistPage => {
            let SoloistPagePayload { page } = parse(payload)?;
            Inbound::Soloist(SoloistOp::OpenPage(page))
        }
        LyricsSearch => {
            let SearchPayload { query } = parse(payload)?;
            if query.len() > MAX_QUERY_BYTES {
                return Err(IpcError::Bounds);
            }
            Inbound::LyricsSearch { query }
        }
        SoundCloudCover => {
            let SoundCloudCoverPayload { link } = parse(payload)?;
            if link.len() > 512 {
                return Err(IpcError::Bounds);
            }
            Inbound::SoundCloudCover { link }
        }
        AddSoundCloudLink => {
            let SoundCloudLinkPayload {
                permalink,
                placement,
            } = parse(payload)?;
            Inbound::AddSoundCloudLink(permalink, placement)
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
        AppleArtist | AppleArtistPlay => {
            let AppleArtistPayload { artist } = parse(payload)?;
            if !is_apple_path_id(&artist) {
                return Err(IpcError::Bounds);
            }
            let artist = banana_core::ids::CatalogId::new(artist).map_err(|_| IpcError::Bounds)?;
            if op == AppleArtistPlay {
                Inbound::AppleArtistPlay { artist }
            } else {
                Inbound::AppleArtist { artist }
            }
        }
        AppleArtistMotion => {
            let AppleArtistMotionPayload {
                artist,
                wide,
                still,
            } = parse(payload)?;
            let artist = artist
                .map(|artist| {
                    if !is_apple_path_id(&artist) {
                        return Err(IpcError::Bounds);
                    }
                    banana_core::ids::CatalogId::new(artist).map_err(|_| IpcError::Bounds)
                })
                .transpose()?;
            Inbound::AppleArtistMotion {
                artist,
                wide,
                still,
            }
        }
        ArtistLook => {
            let ask: ArtistLookAsk = parse(payload)?;
            if !ask.is_valid() {
                return Err(IpcError::Bounds);
            }
            Inbound::ArtistLook(ask)
        }
        ArtistLookMotion => {
            let ArtistLookMotionPayload {
                request,
                wide,
                still,
            } = parse(payload)?;
            Inbound::ArtistLookMotion {
                look: request,
                wide,
                still,
            }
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
        AppleStation => {
            let AppleStationPayload { station } = parse(payload)?;
            if station.provider != ResourceProvider::AppleMusic
                || station.namespace != ResourceNamespace::Catalog
                || station.kind != ResourceKind::Station
                || !is_handle_text(&station.id)
            {
                return Err(IpcError::Schema);
            }
            Inbound::AppleStation { station }
        }
        AppleFavorite => {
            let AppleFavoritePayload { song } = parse(payload)?;
            if !is_apple_path_id(&song) {
                return Err(IpcError::Bounds);
            }
            let song = banana_core::ids::CatalogId::new(song).map_err(|_| IpcError::Bounds)?;
            Inbound::AppleFavorite { song }
        }
        AppleLibraryWrite => {
            let write: self::AppleLibraryWrite = parse(payload)?;
            write.validate()?;
            Inbound::AppleLibraryWrite(write)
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
        AppleArtDemand => {
            let demand: crate::art::AppleArtDemand = parse(payload)?;
            demand.validate()?;
            Inbound::AppleArtDemand(demand)
        }
        AppleArtMiss => {
            let miss: crate::art::AppleArtMiss = parse(payload)?;
            miss.validate()?;
            Inbound::AppleArtMiss(miss)
        }
        ProviderSearch | ProviderSearchCatalog => {
            let ProviderSearchPayload { source, query } = parse(payload)?;
            if !banana_addon::is_source(&source) {
                return Err(IpcError::Bounds);
            }
            let query = query.trim();
            if query.is_empty() || query.len() > banana_addon::MAX_QUERY_BYTES {
                return Err(IpcError::Bounds);
            }
            let query = query.to_owned();
            if op == ProviderSearch {
                Inbound::ProviderSearch { source, query }
            } else {
                Inbound::ProviderSearchCatalog { source, query }
            }
        }
        ProviderLookup => {
            let ProviderBrowsePayload { source, target } = parse(payload)?;
            if !banana_addon::is_source(&source) || !banana_addon::is_browse_ref(&target) {
                return Err(IpcError::Bounds);
            }
            Inbound::ProviderLookup {
                source,
                target: target.trim().to_owned(),
            }
        }
        ProviderArtist => {
            let ProviderArtistPayload {
                source,
                target,
                shelf,
            } = parse(payload)?;
            if !banana_addon::is_source(&source) || !banana_addon::is_browse_ref(&target) {
                return Err(IpcError::Bounds);
            }
            let target = target.trim().to_owned();
            Inbound::ProviderArtist {
                source,
                target,
                shelf,
            }
        }
        ProviderCollection => {
            let ProviderCollectionPayload {
                source,
                target,
                cover_only,
            } = parse(payload)?;
            if !banana_addon::is_source(&source) || !banana_addon::is_browse_ref(&target) {
                return Err(IpcError::Bounds);
            }
            Inbound::ProviderCollection {
                source,
                target: target.trim().to_owned(),
                cover_only,
            }
        }
        ProviderArtistTracks => {
            let ProviderArtistTracksPayload {
                source,
                target,
                cursor,
            } = parse(payload)?;
            if !banana_addon::is_source(&source)
                || !banana_addon::is_browse_ref(&target)
                || !cursor.as_deref().is_none_or(banana_addon::is_cursor)
            {
                return Err(IpcError::Bounds);
            }
            Inbound::ProviderArtistTracks {
                source,
                target: target.trim().to_owned(),
                cursor,
            }
        }
        ProviderLibrary => {
            let ProviderLibraryPayload {
                source,
                list,
                cursor,
            } = parse(payload)?;
            if !banana_addon::is_source(&source)
                || !cursor.as_deref().is_none_or(banana_addon::is_cursor)
            {
                return Err(IpcError::Bounds);
            }
            Inbound::ProviderLibrary {
                source,
                list,
                cursor,
            }
        }
        ProviderHome => {
            let ProviderHomePayload { source, shelf } = parse(payload)?;
            if !banana_addon::is_source(&source) {
                return Err(IpcError::Bounds);
            }
            Inbound::ProviderHome { source, shelf }
        }
        ProviderRelated => {
            let ProviderBrowsePayload { source, target } = parse(payload)?;
            if !banana_addon::is_source(&source) || !banana_addon::is_browse_ref(&target) {
                return Err(IpcError::Bounds);
            }
            Inbound::ProviderRelated {
                source,
                target: target.trim().to_owned(),
            }
        }
        SetAddonEnabled => {
            let AddonEnabledPayload { id, enabled } = parse(payload)?;
            if !banana_addon::is_addon_id(&id) {
                return Err(IpcError::Bounds);
            }
            Inbound::SetAddonEnabled { id, enabled }
        }
        InstallAddon => {
            let AddonIdPayload { id } = parse(payload)?;
            // Only an add-on Banana lists can be installed.
            if banana_addon::official(&id).is_none() {
                return Err(IpcError::Bounds);
            }
            Inbound::InstallAddon { id }
        }
        UninstallAddon => {
            let AddonIdPayload { id } = parse(payload)?;
            if !banana_addon::is_addon_id(&id) {
                return Err(IpcError::Bounds);
            }
            Inbound::UninstallAddon { id }
        }
        AddonAccount => {
            let AddonAccountPayload { id, action } = parse(payload)?;
            if !banana_addon::is_addon_id(&id) {
                return Err(IpcError::Bounds);
            }
            Inbound::AddonAccount {
                id,
                sign_in: matches!(action, AddonAccountAction::SignIn),
            }
        }
        OpenAddonSignIn => {
            let OpenSignInPayload { id, auto } = parse(payload)?;
            if !banana_addon::is_addon_id(&id) {
                return Err(IpcError::Bounds);
            }
            Inbound::OpenAddonSignIn { id, auto }
        }
        InstallTheme | RemoveTheme => {
            let AddonIdPayload { id } = parse(payload)?;
            // The same characters a theme's folder may have; the desktop checks the rest.
            let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
            if !(1..=40).contains(&id.len()) || !id.bytes().all(plain) {
                return Err(IpcError::Bounds);
            }
            match op {
                InstallTheme => Inbound::InstallTheme { id },
                _ => Inbound::RemoveTheme { id },
            }
        }
        CheckAddonUpdates => {
            match payload {
                Value::Null => {}
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            Inbound::CheckAddonUpdates
        }
        CheckForUpdate | DismissUpdate | OpenReleasePage | InstallUpdate => {
            match payload {
                Value::Null => {}
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            match op {
                CheckForUpdate => Inbound::CheckForUpdate,
                DismissUpdate => Inbound::DismissUpdate,
                InstallUpdate => Inbound::InstallUpdate,
                _ => Inbound::OpenReleasePage,
            }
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
            let CollectionPayload {
                source,
                start_at,
                picked,
            } = parse(payload)?;
            // The relay hands this request to the catalog client to populate tracks.
            Inbound::Command(Command::StartCollection {
                source: source.into(),
                tracks: Vec::new(),
                start_at,
                picked,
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
        RequestPlaylistGenre => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct GenreKey {
                key: String,
            }
            let GenreKey { key } = parse(payload)?;
            if key.len() > 256 {
                return Err(IpcError::Bounds);
            }
            Inbound::RequestPlaylistGenre(key)
        }
        SetPlaylistGenre => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct GenreChange {
                key: String,
                genre: Value,
            }
            let GenreChange { key, genre } = parse(payload)?;
            let genre: Option<String> =
                serde_json::from_value(genre).map_err(|_| IpcError::Schema)?;
            if key.len() > 256 || genre.as_ref().is_some_and(|name| name.len() > 384) {
                return Err(IpcError::Bounds);
            }
            Inbound::SetPlaylistGenre { key, genre }
        }
        RequestLyricsOffset => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct OffsetKey {
                key: String,
            }
            let OffsetKey { key } = parse(payload)?;
            if key.len() > 256 {
                return Err(IpcError::Bounds);
            }
            Inbound::RequestLyricsOffset(key)
        }
        SetLyricsOffset => {
            // A whole number of milliseconds: a fraction, a string or a number past i32 is refused.
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct OffsetChange {
                key: String,
                ms: i32,
            }
            let OffsetChange { key, ms } = parse(payload)?;
            if key.len() > 256 {
                return Err(IpcError::Bounds);
            }
            Inbound::SetLyricsOffset { key, ms }
        }
        RequestSettings => {
            match payload {
                Value::Null => {}
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            Inbound::RequestSettings
        }
        SetSetting
            if payload
                .get("key")
                .and_then(Value::as_str)
                .is_some_and(|key| settings::OUTPUT_QUALITY_KEYS.contains(&key)) =>
        {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct QualityPayload {
                key: String,
                value: Value,
            }
            let QualityPayload { key, value } = parse(payload)?;
            let change = match key.as_str() {
                "exclusive" => {
                    OutputQualityChange::Exclusive(value.as_bool().ok_or(IpcError::Schema)?)
                }
                "sampleRate" => OutputQualityChange::SampleRate(
                    serde_json::from_value(value).map_err(|_| IpcError::Bounds)?,
                ),
                "bitDepth" => OutputQualityChange::BitDepth(
                    serde_json::from_value(value).map_err(|_| IpcError::Bounds)?,
                ),
                _ => OutputQualityChange::Resampler(
                    serde_json::from_value(value).map_err(|_| IpcError::Bounds)?,
                ),
            };
            Inbound::SetOutputQuality(change)
        }
        SetSetting
            if payload.get("key").and_then(Value::as_str) == Some(settings::DISCORD_CARD_KEY) =>
        {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct CardPayload {
                #[serde(rename = "key")]
                _key: String,
                value: DiscordCardChange,
            }
            let CardPayload { value, .. } = parse(payload)?;
            Inbound::SetDiscordCard(value)
        }
        SetSetting if payload.get("key").and_then(Value::as_str) == Some("outputDevice") => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct OutputPayload {
                #[serde(rename = "key")]
                _key: String,
                value: String,
            }
            let OutputPayload { value, .. } = parse(payload)?;
            if value.len() > 512 || value.chars().any(char::is_control) {
                return Err(IpcError::Bounds);
            }
            Inbound::SelectOutputDevice((!value.is_empty()).then_some(value))
        }
        SetSetting => {
            let SettingPayload { key, value } = parse(payload)?;
            Inbound::SetSetting { key, value }
        }
        SetSound => {
            let change: SoundChange = parse(payload)?;
            if !change
                .custom
                .as_ref()
                .is_none_or(banana_core::sound::steps_in_range)
                || !change.crossfade_secs.is_none_or(|secs| {
                    (banana_core::sound::CROSSFADE_MIN_SECS
                        ..=banana_core::sound::CROSSFADE_MAX_SECS)
                        .contains(&secs)
                })
            {
                return Err(IpcError::Bounds);
            }
            Inbound::SetSound(change)
        }
        SaveListenerData => {
            let part: ListenerPart = parse(payload)?;
            if part.save == 0 || part.part >= part.parts || part.parts > MAX_LISTENER_PARTS {
                return Err(IpcError::Bounds);
            }
            Inbound::SaveListenerData(part)
        }
        WindowTheme => {
            let WindowThemePayload { light } = parse(payload)?;
            Inbound::WindowTheme { light }
        }
        WindowMode => {
            let WindowModePayload { mini, on_top } = parse(payload)?;
            Inbound::WindowMode { mini, on_top }
        }
        WatchLevels => {
            let WatchLevelsPayload { on } = parse(payload)?;
            Inbound::WatchLevels { on }
        }
        RequestLyrics => {
            let RequestLyricsPayload { entry } = parse(payload)?;
            Inbound::RequestLyrics { entry }
        }
        AddFolder | Rescan | ClearArtCache | RequestThemes | OpenThemesFolder
        | RequestThemeGallery => {
            match payload {
                Value::Object(fields) if fields.is_empty() => {}
                _ => return Err(IpcError::Schema),
            }
            match op {
                AddFolder => Inbound::AddFolder,
                Rescan => Inbound::Rescan,
                ClearArtCache => Inbound::ClearArtCache,
                RequestThemes => Inbound::RequestThemes,
                OpenThemesFolder => Inbound::OpenThemesFolder,
                RequestThemeGallery => Inbound::RequestThemeGallery,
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
        banana_core::player::PlayerReport::Crossfade { .. }
            | banana_core::player::PlayerReport::Duration { .. }
            | banana_core::player::PlayerReport::Held { .. }
            | banana_core::player::PlayerReport::Loading { .. }
            | banana_core::player::PlayerReport::PausedElsewhere { .. }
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
    for track in payload
        .get("track")
        .into_iter()
        .chain(
            payload
                .get("tracks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        )
        .filter_map(Value::as_object)
    {
        if track.keys().any(|key| {
            !matches!(
                key.as_str(),
                "identity" | "libraryId" | "title" | "artist" | "album" | "durationMs"
            )
        }) {
            return Err(IpcError::Schema);
        }
    }
    for source in payload
        .get("origin")
        .and_then(|origin| origin.pointer("/source/source"))
        .into_iter()
        .chain(payload.get("source"))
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
