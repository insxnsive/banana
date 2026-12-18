//! The Apple Music route: the router side of the one-item Apple engine (W2).
//!
//! The router never talks to the helper. It queues [`AppleRequest`]s for the desktop's Apple worker and takes back
//! [`AppleEvent`]s, the way the SoundCloud route queues widget commands. It keeps the host-side allowlist of Apple tracks,
//! so a catalog identity from the page is accepted only when Apple search or lookup results named it first.
//!
//! The route sits after the SoundCloud route in `apply_engine_command`. An Apple `current` goes to the Apple engine and the
//! base engine gets an empty window; the base engine's `next` is cut before the first Apple item; transport commands go to
//! the engine that owns `current`; `SetVolume` and `ResetSession` go to every engine.

use super::Router;
use banana_core::account::{AccountEvidence, AccountMatch};
use banana_core::ids::{CatalogId, EntryId, TrackIdentity};
use banana_core::player::{PlayerCommand, PlayerReport, PlayerWindow, WindowSlot};
use banana_core::session::{AccountEvent, Input, QueueSnapshot};
use banana_core::track::{PlainText, TrackMeta};
use banana_ipc::{
    AppleAlbum, AppleArtistCredit, AppleArtistFailure, AppleBrowseArtKey, AppleBrowseEnabled,
    AppleBrowseFailure, AppleBrowseItem, AppleBrowseRequest, AppleBrowseView, AppleMixFailure,
    AppleReason, AppleRowAvailability, AppleSearchFailure, AppleSimilarArtist, AppleSongYear,
    AppleState, AppleTrackArtist, ArtistArtKind, CollectionScope, IpcError,
    MAX_APPLE_ARTIST_ALBUMS, MAX_APPLE_ARTIST_SIMILAR, MAX_APPLE_ARTIST_SONGS,
    MAX_APPLE_MIX_TRACKS, MAX_APPLE_RESULTS, MAX_FRAME_BYTES, MAX_QUERY_BYTES, Outbound,
    ResourceKind, ResourceNamespace, ResourceProvider, ResourceRef,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, Hasher};

/// Apple tracks the router remembers from search and lookup results. The oldest are forgotten first.
pub const APPLE_ALLOWLIST_CAP: usize = 2_048;

/// How many of the latest searches may still receive covers. The page keeps the same number of searches.
pub const SEARCH_ART_QUERIES: usize = 8;

/// Apple artists the router remembers from search, lookup and artist page answers. The page may open only these. The oldest
/// are forgotten first.
pub const APPLE_ARTIST_CAP: usize = 512;

/// Artist requests that may wait for an answer at once. The oldest is forgotten first, and its answer is then dropped.
pub const APPLE_ARTIST_REQUESTS: usize = 16;

/// Similar-artists mix requests that may wait for an answer at once. The oldest is forgotten first.
pub const APPLE_MIX_REQUESTS: usize = 4;

/// Searches that may wait for an answer at once. The oldest is forgotten first, and its answer is then dropped.
pub const APPLE_SEARCH_REQUESTS: usize = 16;

/// How many of the latest artist pages may still receive pictures. The page keeps the same number of artists.
pub const ARTIST_ART_PAGES: usize = 8;

/// Songs per `appleTrackArtists` message. Six credits with long names per song keep ten songs well inside one frame.
pub const TRACK_ARTISTS_PER_MESSAGE: usize = 10;

/// A song's credits as the page may see them: each id once, at most [`banana_ipc::MAX_APPLE_SONG_ARTISTS`], and a name only
/// when it is not empty and within [`banana_ipc::MAX_APPLE_CREDIT_NAME_BYTES`].
fn bounded_credits(credits: Vec<AppleArtistCredit>) -> Vec<AppleArtistCredit> {
    let mut out: Vec<AppleArtistCredit> = Vec::new();
    for credit in credits {
        if out.len() == banana_ipc::MAX_APPLE_SONG_ARTISTS {
            break;
        }
        if out.iter().any(|known| known.id == credit.id) {
            continue;
        }
        let name = credit.name.filter(|n| {
            !n.as_str().is_empty() && n.as_str().len() <= banana_ipc::MAX_APPLE_CREDIT_NAME_BYTES
        });
        out.push(AppleArtistCredit {
            id: credit.id,
            name,
        });
    }
    out
}

/// Work for the Apple worker, in order.
#[derive(Clone, Debug, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "player commands are the common case and travel inline, as in the core contract"
)]
pub enum AppleRequest {
    /// For the Apple engine. A `LoadWindow` carries only Apple slots: `current` when it is an Apple item, and the Apple
    /// items among `next` (other slots are `None`).
    Player(PlayerCommand),
    /// Ask the helper to sign in. Sent only for a Sign in click that carried the current one-shot value.
    SignIn,
    SignOut,
    Retry,
    Search {
        query_id: u32,
        query: String,
    },
    /// Read the page of an artist the router handed out. `request` is the id of the page's `appleArtist` message.
    Artist {
        request: u32,
        artist: CatalogId,
    },
    /// Build a Banana Similar artists mix around one artist for the `appleMix` message with this id.
    Mix {
        request: u32,
        artist: CatalogId,
    },
    /// One read-only Apple Music Home or Library page. `id` is the inbound message id the answer carries.
    Browse {
        id: u32,
        request: AppleBrowseRequest,
    },
    /// The high-resolution form of the cover the page shows at `path`, a local art route path. `request` is the id of the
    /// page's `appleHiResArt` message. The worker derives the source from the cover it downloaded, never from the page.
    HiResArt {
        request: u32,
        path: String,
    },
}

/// High-resolution cover requests that may wait for an answer at once. The oldest is forgotten first, and its answer is
/// then dropped.
pub const APPLE_HIRES_REQUESTS: usize = 8;

/// What the Apple worker reports back.
#[derive(Clone, Debug, PartialEq)]
pub enum AppleEvent {
    /// From the Apple engine, about an item it was given.
    Report(PlayerReport),
    Status {
        state: AppleState,
        reason: Option<AppleReason>,
    },
    /// Results of an `appleSearch`. They also fill the allowlist.
    SearchResults {
        query_id: u32,
        tracks: Vec<TrackMeta>,
    },
    SearchFailed {
        query_id: u32,
        busy: bool,
    },
    /// The cover of one result of an earlier `SearchResults`, as an `/art/` route path. The router sends it on only for a
    /// track of that search, once, and while that search is among the latest [`SEARCH_ART_QUERIES`].
    SearchArt {
        query_id: u32,
        id: CatalogId,
        path: String,
    },
    /// The page of one artist, the answer to an `Artist` request. Its songs also fill the allowlist, and the artist and the
    /// similar artists it names join the artists the page may open.
    ArtistPage {
        request: u32,
        artist: CatalogId,
        name: PlainText,
        songs: Vec<TrackMeta>,
        albums: Vec<AppleAlbum>,
        latest: Option<Box<AppleAlbum>>,
        similar: Vec<AppleSimilarArtist>,
        years: Vec<AppleSongYear>,
    },
    ArtistFailed {
        request: u32,
        failure: AppleArtistFailure,
    },
    /// A built Similar artists mix: top songs interleaved across the seed artist and similar artists, deduplicated.
    MixReady {
        request: u32,
        tracks: Vec<TrackMeta>,
    },
    MixFailed {
        request: u32,
        failure: AppleMixFailure,
    },
    /// A picture on an artist page, as an `/art/` route path. The router sends it on only for the artist, an album or a song
    /// that page named, once, and while that page is among the latest [`ARTIST_ART_PAGES`].
    ArtistArt {
        request: u32,
        kind: ArtistArtKind,
        id: CatalogId,
        path: String,
    },
    /// The high-resolution cover for a page request: the path the page showed and the large image's path.
    HiResArt {
        request: u32,
        path: String,
        hires_path: String,
    },
    /// No high-resolution cover for this request: none can be derived, the download failed, or a newer request took its
    /// place. The page keeps the cover it shows.
    HiResArtFailed {
        request: u32,
    },
    /// The credited artists of some songs, as `(song, artists)` in Apple's order. Only songs the router knows are passed
    /// on, and every artist passed on may be opened.
    TrackArtists(Vec<(CatalogId, Vec<AppleArtistCredit>)>),
    /// Playable tracks from a lookup. They only fill the allowlist.
    Tracks(Vec<TrackMeta>),
    Account(AppleAccount),
    /// A play, pause or seek for the Apple item never reached the helper: busy, or the helper is not available now. The
    /// page shows a calm failure; nothing is retried by the page.
    CommandFailed {
        busy: bool,
    },
    /// Artwork for an Apple entry, as an `/art/` route path. Shown only while that entry is current.
    Art {
        entry: EntryId,
        path: String,
    },
    /// The worker's account generation for browse reads and which collections may be read.
    BrowseState {
        generation: u64,
        enabled: AppleBrowseEnabled,
    },
    /// A bounded browse page. `scope` names the worker-cached page record so its allowlist entries can be retired when
    /// the worker evicts or replaces that record; `collection` is the provider-qualified collection key and revision.
    BrowsePage {
        id: u32,
        generation: u64,
        scope: u64,
        collection: CollectionScope,
        request: AppleBrowseRequest,
        items: Vec<AppleBrowseItem>,
        next_cursor: Option<String>,
        total: Option<u32>,
    },
    /// The worker retired every cached row and detail reference of one page scope (eviction, refresh or invalidation).
    BrowseScopeRetired {
        generation: u64,
        scope: u64,
    },
    /// The cover of one browse row or card as an `/art/` route path. The router sends it on only while the page scope
    /// that issued `art_key` is live and the key still names `resource_id` in `collection`.
    BrowseArt {
        generation: u64,
        collection: CollectionScope,
        scope: u64,
        art_key: AppleBrowseArtKey,
        resource_id: String,
        path: String,
    },
    /// A real song count for one playlist card of a live browse page scope.
    BrowseMeta {
        generation: u64,
        scope: u64,
        collection: CollectionScope,
        resource_id: String,
        track_count: u32,
    },
    BrowseFailed {
        id: u32,
        generation: u64,
        view: AppleBrowseView,
        detail: Option<ResourceRef>,
        code: AppleBrowseFailure,
    },
}

/// The Apple account, as the helper reports it.
#[derive(Clone, Debug, PartialEq)]
pub enum AppleAccount {
    /// Signed in. The evidence is `None` when the storefront or the library fingerprint could not be read.
    SignedIn(Option<AccountEvidence>),
    /// Signed out, by the user or by Apple.
    SignedOut,
    /// The authorization expired or was revoked while signed in.
    Expired,
}

#[derive(Default)]
pub(super) struct Apple {
    pub(super) enabled: bool,
    /// The Apple entry that is `current`, when there is one.
    pub(super) active: Option<EntryId>,
    /// Apple entries in the windows the engine was given, whose `Accepted` or `Rejected` the core may take.
    handed: HashSet<EntryId>,
    requests: Vec<AppleRequest>,
    /// Tracks this route trusts, from search, lookup or a browse page. `scope` is `Some` only for rows that entered
    /// through a browse page and names that worker page record.
    allowed: HashMap<TrackIdentity, AllowedTrack>,
    allowed_order: VecDeque<TrackIdentity>,
    /// The latest searches and the catalog ids of their results that have no cover sent yet, oldest search first. A cover
    /// is accepted only for a search and a track in here, and once.
    search_art: VecDeque<(u32, HashSet<String>)>,
    /// The artists the page may open, and the order to forget them in.
    artists: HashSet<CatalogId>,
    artist_order: VecDeque<CatalogId>,
    /// Searches the page made that no answer has settled yet, oldest first. Results or a failure are accepted only for a search
    /// in here, once, so a search an earlier account started cannot name songs or artists to the next one.
    search_requests: VecDeque<u32>,
    /// Artist requests the page made that no answer has settled yet, as (request id, artist asked for), oldest first. An
    /// artist page or failure is accepted only for a request in here, once, and only for the artist that was asked for.
    artist_requests: VecDeque<(u32, CatalogId)>,
    /// Similar-artists mix requests waiting for an answer, as (request id, seed song, credited artist), oldest first.
    mix_requests: VecDeque<(u32, CatalogId, CatalogId)>,
    /// High-resolution cover requests the page made that no answer has settled yet, as (request id, path shown), oldest
    /// first. An answer is passed on only for a request in here, once, and only for the path that was asked for.
    hires_requests: VecDeque<(u32, String)>,
    /// The latest artist pages and the pictures of each that are not sent yet: the artist, its albums and its songs by kind
    /// and catalog id. A picture is accepted only for a page and an item in here, and once.
    artist_art: VecDeque<(u32, HashSet<(ArtistArtKind, String)>)>,
    /// The worker's browse account generation and enabled collections.
    browse_generation: u64,
    browse_enabled: AppleBrowseEnabled,
    /// Live browse art bindings by page scope: the exact generation, collection scope and art key to resource id map
    /// the accepted page carried. Entries go with their scope, refresh, eviction or account generation change.
    browse_art: HashMap<u64, BrowseArtScope>,
    state: Option<(AppleState, Option<AppleReason>)>,
    click: Option<u32>,
    /// An accepted Sign in click is waiting for the worker's status.
    signing_in: bool,
    /// Fresh Sign in values given after refused clicks since the last helper status.
    click_refreshes: u8,
    signed_in: bool,
    evidence: Option<AccountEvidence>,
    /// Artwork of the current Apple entry.
    art: Option<(EntryId, String)>,
    /// A smaller frame cap for an artist page, so a test can reach the page that cannot be made to fit.
    #[cfg(test)]
    page_cap: Option<usize>,
}

/// The size of one encoded message of the page's wire, in bytes: what `banana_ipc::encode` checks against the frame cap.
fn encoded_len(message: &Outbound) -> usize {
    serde_json::to_vec(message).map_or(usize::MAX, |body| body.len())
}

/// Cuts one step off an `AppleArtistPage`, the least important part first: the song years, then the similar artists one at a
/// time, the latest release, the albums one at a time and last the songs one at a time. `false` when nothing is left to cut.
fn trim_artist_page(page: &mut Outbound) -> bool {
    let Outbound::AppleArtistPage {
        songs,
        albums,
        latest,
        similar,
        years,
        ..
    } = page
    else {
        return false;
    };
    if !years.is_empty() {
        years.clear();
        return true;
    }
    similar.pop().is_some()
        || latest.take().is_some()
        || albums.pop().is_some()
        || songs.pop().is_some()
}

/// Makes an `AppleArtistPage` fit `cap` encoded bytes, escaping included, by [`trim_artist_page`]. `None` when it does not
/// fit even with nothing left to cut.
fn fit_artist_page(mut page: Outbound, cap: usize) -> Option<Outbound> {
    while encoded_len(&page) > cap {
        if !trim_artist_page(&mut page) {
            return None;
        }
    }
    Some(page)
}

impl std::fmt::Debug for Apple {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Apple")
            .field("enabled", &self.enabled)
            .field("active", &self.active)
            .field("allowed", &self.allowed.len())
            .finish_non_exhaustive()
    }
}

/// One live browse page scope's art bindings: a page's art key names one row occurrence key or card reference id.
#[derive(Clone, Debug)]
struct BrowseArtScope {
    generation: u64,
    collection: CollectionScope,
    keys: HashMap<AppleBrowseArtKey, String>,
    /// Library playlist card reference ids of this page, the only ids a track count metadata event may name.
    playlists: HashSet<String>,
}

/// One allowlisted Apple track and every live origin that still exposes it.
#[derive(Clone, Debug)]
struct AllowedTrack {
    track: TrackMeta,
    /// `true` when search or lookup admitted this identity. Such admissions survive browse page retirement and are
    /// cleared only with the whole account.
    trusted: bool,
    /// Every live browse page scope that has exposed this identity. The entry stays playable while any of them is
    /// live, even if the most recent one is retired or evicted.
    browse_scopes: HashSet<u64>,
}

/// A Catalog identity is the only kind the Apple route plays. `LibraryUpload` stays refused until it is proven to play.
pub(super) fn is_apple(slot: &WindowSlot) -> bool {
    matches!(slot.track.identity, TrackIdentity::Catalog(_))
}

/// An art route path: `/art/` then 32 lowercase hex digits and `.jpg` or `.png`, nothing else.
fn is_art_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/art/") else {
        return false;
    };
    let Some((hex, extension)) = rest.split_once('.') else {
        return false;
    };
    hex.len() == 32
        && hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && matches!(extension, "jpg" | "png")
}

/// How many times the card gets a fresh Sign in value after a refused click, between two helper statuses.
pub const MAX_CLICK_REFRESHES: u8 = 3;

/// An unpredictable value for the Sign in button, from the standard library's per-process random hash keys. A render
/// proof: it shows the page was given the button, not that a person clicked it.
fn one_shot() -> u32 {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64),
    );
    (hasher.finish() as u32).max(1)
}

impl Router {
    /// Turns the Apple route on. Only in Local mode, so Apple items never mix with Demo's mock catalog; returns whether it
    /// is on. The mode does not change afterwards while the route is on.
    pub fn enable_apple(&mut self) -> bool {
        self.apple.enabled = self.mode == super::HostMode::Local;
        self.apple.enabled
    }

    /// Startup with Apple Music available (route on, a stored token): Local mode even with no folders, then the route.
    /// Decided once, at startup. The page has not loaded yet, so the messages of the switch are not needed.
    pub fn start_apple_route(&mut self) -> bool {
        let _ = self.enter_local();
        self.enable_apple()
    }

    pub fn apple_enabled(&self) -> bool {
        self.apple.enabled
    }

    /// Queues the saved volume and mute for the Apple engine once the route is on, so the first Apple play uses the
    /// same level the local engine already has. The base engine keeps its own copy of both preferences.
    pub fn sync_apple_volume(&mut self) {
        if self.apple.enabled {
            self.apple
                .requests
                .push(AppleRequest::Player(PlayerCommand::SetVolume {
                    percent: self.prefs.volume,
                    muted: self.prefs.muted,
                }));
        }
    }

    /// Work for the Apple worker since the last call, in order.
    pub fn take_apple_requests(&mut self) -> Vec<AppleRequest> {
        std::mem::take(&mut self.apple.requests)
    }

    /// The Apple card's status message, when the route is on and the worker has reported one.
    pub fn apple_status(&self) -> Option<Outbound> {
        let (state, reason) = self.apple.state.filter(|_| self.apple.enabled)?;
        Some(Outbound::AppleStatus {
            state,
            reason,
            click: self.apple.click,
        })
    }

    /// Feeds one report from the Apple worker.
    pub fn apple_event(&mut self, event: AppleEvent) -> Vec<Outbound> {
        if !self.apple.enabled {
            return Vec::new();
        }
        match event {
            AppleEvent::Report(report) => self.report_apple(report),
            AppleEvent::Status { state, reason } => {
                self.apple.state = Some((state, reason));
                // Every helper status ends a sign-in attempt and starts the refresh count again.
                self.apple.signing_in = false;
                self.apple.click_refreshes = 0;
                // A new value every time the button may render; an older one is no longer accepted.
                self.apple.click = (state == AppleState::SignedOut).then(one_shot);
                self.apple_status().into_iter().collect()
            }
            AppleEvent::SearchResults { query_id, tracks } => {
                // Only the answer to a live search: a late one (after a sign out or an account change) changes nothing.
                if !self.take_search_request(query_id) {
                    return Vec::new();
                }
                let tracks: Vec<TrackMeta> = tracks
                    .into_iter()
                    .filter(|track| matches!(track.identity, TrackIdentity::Catalog(_)))
                    .take(MAX_APPLE_RESULTS)
                    .collect();
                self.allow_apple_tracks(tracks.iter().cloned());
                let ids = tracks
                    .iter()
                    .filter_map(|track| match &track.identity {
                        TrackIdentity::Catalog(id) => Some(id.as_str().to_owned()),
                        _ => None,
                    })
                    .collect();
                // An answer for a search id that is already listed replaces it.
                self.apple
                    .search_art
                    .retain(|(known, _)| *known != query_id);
                self.apple.search_art.push_back((query_id, ids));
                while self.apple.search_art.len() > SEARCH_ART_QUERIES {
                    self.apple.search_art.pop_front();
                }
                vec![Outbound::AppleSearchResults { query_id, tracks }]
            }
            AppleEvent::SearchArt { query_id, id, path } => {
                // The path is checked first, so a refused one does not use up the track's one cover.
                if !is_art_path(&path) {
                    return Vec::new();
                }
                let waiting = self
                    .apple
                    .search_art
                    .iter_mut()
                    .find(|(known, _)| *known == query_id)
                    .is_some_and(|(_, ids)| ids.remove(id.as_str()));
                if !waiting {
                    return Vec::new();
                }
                vec![Outbound::AppleSearchArt {
                    query_id,
                    id: id.as_str().to_owned(),
                    art_url: path,
                }]
            }
            AppleEvent::ArtistPage {
                request,
                artist,
                name,
                songs,
                albums,
                latest,
                similar,
                years,
            } => {
                // Only the answer to a live request: a late one (after a sign out) or one nobody asked for changes nothing.
                let Some(asked) = self.take_artist_request(request) else {
                    return Vec::new();
                };
                // The page of another artist than the one asked for is no answer: it ends the request as not found.
                if asked != artist {
                    return vec![Outbound::AppleArtistFailed {
                        request,
                        code: AppleArtistFailure::NotFound,
                    }];
                }
                let songs: Vec<TrackMeta> = songs
                    .into_iter()
                    .filter(|track| matches!(track.identity, TrackIdentity::Catalog(_)))
                    .take(MAX_APPLE_ARTIST_SONGS)
                    .collect();
                let albums: Vec<AppleAlbum> =
                    albums.into_iter().take(MAX_APPLE_ARTIST_ALBUMS).collect();
                // Similar artists: never the artist itself or one twice, and only as many as one message may carry. Each joins
                // the artists the page may open, so a circle on the page can open it.
                let mut similar_seen = HashSet::new();
                let similar: Vec<AppleSimilarArtist> = similar
                    .into_iter()
                    .filter(|other| {
                        other.id != artist && similar_seen.insert(other.id.as_str().to_owned())
                    })
                    .take(MAX_APPLE_ARTIST_SIMILAR)
                    .collect();
                // A year only goes with a song the page gets, once.
                let mut year_seen = HashSet::new();
                let years: Vec<AppleSongYear> = years
                    .into_iter()
                    .filter(|entry| {
                        songs.iter().any(|track| {
                            matches!(&track.identity, TrackIdentity::Catalog(id) if *id == entry.id)
                        }) && year_seen.insert(entry.id.as_str().to_owned())
                    })
                    .collect();
                // The whole encoded page must fit one frame. What does not is cut, the optional parts first, and what is cut
                // is never allowed, so the page and the allowlist say the same. A page that cannot be made to fit ends the
                // request with a failure that names it, never silently.
                let cap = self.apple_page_cap();
                let Some(Outbound::AppleArtistPage {
                    songs,
                    albums,
                    latest,
                    similar,
                    years,
                    ..
                }) = fit_artist_page(
                    Outbound::AppleArtistPage {
                        request,
                        artist: artist.clone(),
                        name: name.clone(),
                        songs,
                        albums,
                        latest: latest.map(|album| *album),
                        similar,
                        years,
                    },
                    cap,
                )
                else {
                    return vec![Outbound::AppleArtistFailed {
                        request,
                        code: AppleArtistFailure::AppleUnavailable,
                    }];
                };
                self.allow_apple_tracks(songs.iter().cloned());
                self.allow_apple_artist(artist.clone());
                for other in &similar {
                    self.allow_apple_artist(other.id.clone());
                }
                let mut pictures = HashSet::new();
                pictures.insert((ArtistArtKind::Artist, artist.as_str().to_owned()));
                pictures.insert((ArtistArtKind::Banner, artist.as_str().to_owned()));
                pictures.insert((ArtistArtKind::Logo, artist.as_str().to_owned()));
                pictures.extend(
                    albums
                        .iter()
                        .chain(latest.iter())
                        .map(|a| (ArtistArtKind::Album, a.id.as_str().to_owned())),
                );
                pictures.extend(
                    similar
                        .iter()
                        .map(|a| (ArtistArtKind::Similar, a.id.as_str().to_owned())),
                );
                pictures.extend(songs.iter().filter_map(|track| match &track.identity {
                    TrackIdentity::Catalog(id) => {
                        Some((ArtistArtKind::Song, id.as_str().to_owned()))
                    }
                    _ => None,
                }));
                // An answer for a request id that is already listed replaces it.
                self.apple.artist_art.retain(|(known, _)| *known != request);
                self.apple.artist_art.push_back((request, pictures));
                while self.apple.artist_art.len() > ARTIST_ART_PAGES {
                    self.apple.artist_art.pop_front();
                }
                vec![Outbound::AppleArtistPage {
                    request,
                    artist,
                    name,
                    songs,
                    albums,
                    latest,
                    similar,
                    years,
                }]
            }
            AppleEvent::ArtistArt {
                request,
                kind,
                id,
                path,
            } => {
                // The path is checked first, so a refused one does not use up the picture's one message.
                if !is_art_path(&path) {
                    return Vec::new();
                }
                let waiting = self
                    .apple
                    .artist_art
                    .iter_mut()
                    .find(|(known, _)| *known == request)
                    .is_some_and(|(_, pictures)| pictures.remove(&(kind, id.as_str().to_owned())));
                if !waiting {
                    return Vec::new();
                }
                vec![Outbound::AppleArtistArt {
                    request,
                    kind,
                    id,
                    art_url: path,
                }]
            }
            AppleEvent::ArtistFailed { request, failure } => {
                if self.take_artist_request(request).is_none() {
                    return Vec::new();
                }
                vec![Outbound::AppleArtistFailed {
                    request,
                    code: failure,
                }]
            }
            AppleEvent::MixReady { request, tracks } => {
                let Some((seed, _)) = self.take_mix_request(request) else {
                    return Vec::new();
                };
                // Songs already current or upcoming are dropped so a mix adds something new; the seed song stays first.
                let queued: HashSet<TrackIdentity> = match self.session.snapshot() {
                    QueueSnapshot::Open {
                        current,
                        picks,
                        lane,
                        tail,
                        ..
                    } => current
                        .into_iter()
                        .chain(picks)
                        .chain(lane)
                        .chain(tail)
                        .map(|view| view.entry.track.identity)
                        .filter(|identity| matches!(identity, TrackIdentity::Catalog(_)))
                        .collect(),
                    QueueSnapshot::Locked { .. } => HashSet::new(),
                };
                let mut seen = HashSet::new();
                let mut mix = Vec::new();
                if let Some(track) = self
                    .apple
                    .allowed
                    .get(&TrackIdentity::Catalog(seed))
                    .map(|entry| entry.track.clone())
                {
                    seen.insert(track.identity.clone());
                    mix.push(track);
                }
                for track in tracks {
                    if !matches!(track.identity, TrackIdentity::Catalog(_)) {
                        continue;
                    }
                    if queued.contains(&track.identity) || !seen.insert(track.identity.clone()) {
                        continue;
                    }
                    mix.push(track);
                    if mix.len() >= MAX_APPLE_MIX_TRACKS {
                        break;
                    }
                }
                if mix.is_empty() {
                    return vec![Outbound::AppleMixFailed {
                        request,
                        code: AppleMixFailure::Empty,
                    }];
                }
                self.allow_apple_tracks(mix.iter().cloned());
                vec![Outbound::AppleMix {
                    request,
                    tracks: mix,
                }]
            }
            AppleEvent::MixFailed { request, failure } => {
                if self.take_mix_request(request).is_none() {
                    return Vec::new();
                }
                vec![Outbound::AppleMixFailed {
                    request,
                    code: failure,
                }]
            }
            AppleEvent::HiResArt {
                request,
                path,
                hires_path,
            } => {
                let Some(at) = self
                    .apple
                    .hires_requests
                    .iter()
                    .position(|(id, asked)| *id == request && *asked == path)
                else {
                    return Vec::new();
                };
                self.apple.hires_requests.remove(at);
                if !is_art_path(&hires_path) {
                    return Vec::new();
                }
                vec![Outbound::AppleHiResArt {
                    request,
                    art_url: path,
                    hires_url: hires_path,
                }]
            }
            AppleEvent::HiResArtFailed { request } => {
                self.apple.hires_requests.retain(|(id, _)| *id != request);
                Vec::new()
            }
            AppleEvent::TrackArtists(pairs) => {
                let mut tracks = Vec::new();
                for (song, credits) in pairs {
                    if tracks.len() == MAX_APPLE_RESULTS {
                        break;
                    }
                    // Only songs the router handed to the page: the allowlist is the one list of what is known.
                    if !self
                        .apple
                        .allowed
                        .contains_key(&TrackIdentity::Catalog(song.clone()))
                    {
                        continue;
                    }
                    let artists = bounded_credits(credits);
                    let Some(first) = artists.first().map(|a| a.id.clone()) else {
                        continue;
                    };
                    // Every credited artist may be opened from the page, not only the first.
                    for credit in &artists {
                        self.allow_apple_artist(credit.id.clone());
                    }
                    tracks.push(AppleTrackArtist {
                        id: song,
                        artist: first,
                        artists,
                    });
                }
                // A few songs per message, so the largest credit lists still fit one transport frame.
                tracks
                    .chunks(TRACK_ARTISTS_PER_MESSAGE)
                    .map(|chunk| Outbound::AppleTrackArtists {
                        tracks: chunk.to_vec(),
                    })
                    .collect()
            }
            AppleEvent::SearchFailed { query_id, busy } => {
                if !self.take_search_request(query_id) {
                    return Vec::new();
                }
                vec![Outbound::AppleSearchFailed {
                    query_id,
                    code: if busy {
                        AppleSearchFailure::AppleBusy
                    } else {
                        AppleSearchFailure::AppleUnavailable
                    },
                }]
            }
            AppleEvent::Tracks(tracks) => {
                self.allow_apple_tracks(tracks);
                Vec::new()
            }
            AppleEvent::Account(account) => self.apple_account(account),
            AppleEvent::CommandFailed { busy } => vec![Outbound::Error {
                code: if busy {
                    IpcError::AppleBusy
                } else {
                    IpcError::AppleUnavailable
                },
            }],
            AppleEvent::Art { entry, path } => {
                if self.apple.active != Some(entry) || !is_art_path(&path) {
                    return Vec::new();
                }
                self.apple.art = Some((entry, path));
                vec![self.snapshot_message(self.session.snapshot())]
            }
            AppleEvent::BrowseState {
                generation,
                enabled,
            } => {
                if generation != self.apple.browse_generation {
                    // A new account generation: nothing a browse page gave the allowlist may be played any more.
                    self.retire_all_browse();
                    self.apple.browse_generation = generation;
                }
                self.apple.browse_enabled = enabled;
                vec![Outbound::AppleBrowseState {
                    provider: ResourceProvider::AppleMusic,
                    generation,
                    enabled,
                }]
            }
            AppleEvent::BrowsePage {
                id,
                generation,
                scope,
                collection,
                request,
                items,
                next_cursor,
                total,
            } => {
                if generation != self.apple.browse_generation
                    || !self.apple.browse_enabled.is_enabled(request.view)
                {
                    return Vec::new();
                }
                let items = bounded_browse_items(request.view, items);
                let Some((items, next_cursor)) = fit_browse_page(
                    id,
                    generation,
                    &request,
                    &collection,
                    items,
                    next_cursor,
                    total,
                ) else {
                    return vec![Outbound::AppleBrowseFailed {
                        id,
                        provider: ResourceProvider::AppleMusic,
                        generation,
                        view: request.view,
                        detail: request.detail,
                        code: AppleBrowseFailure::Malformed,
                    }];
                };
                self.remember_browse_art(scope, generation, &collection, &items);
                let tracks = playable_browse_tracks(&items);
                self.allow_apple_browse_tracks(scope, tracks);
                vec![Outbound::AppleBrowsePage {
                    id,
                    provider: ResourceProvider::AppleMusic,
                    generation,
                    view: request.view,
                    detail: request.detail,
                    collection,
                    items,
                    next_cursor,
                    total,
                }]
            }
            AppleEvent::BrowseScopeRetired { generation, scope } => {
                if generation == self.apple.browse_generation {
                    self.retire_browse_scope(scope);
                }
                Vec::new()
            }
            AppleEvent::BrowseArt {
                generation,
                collection,
                scope,
                art_key,
                resource_id,
                path,
            } => {
                if generation != self.apple.browse_generation
                    || collection.provider != ResourceProvider::AppleMusic
                    || !is_art_path(&path)
                {
                    return Vec::new();
                }
                let live = self.apple.browse_art.get(&scope).is_some_and(|binding| {
                    binding.generation == generation
                        && binding.collection == collection
                        && binding.collection.provider == ResourceProvider::AppleMusic
                        && binding
                            .keys
                            .get(&art_key)
                            .is_some_and(|known| known == &resource_id)
                });
                if !live {
                    return Vec::new();
                }
                vec![Outbound::AppleBrowseArt {
                    provider: ResourceProvider::AppleMusic,
                    generation,
                    collection,
                    art_key,
                    resource_id,
                    art_url: path,
                }]
            }
            AppleEvent::BrowseMeta {
                generation,
                scope,
                collection,
                resource_id,
                track_count,
            } => {
                if generation != self.apple.browse_generation
                    || collection.provider != ResourceProvider::AppleMusic
                    || track_count > 1_000_000
                {
                    return Vec::new();
                }
                let live = self.apple.browse_art.get(&scope).is_some_and(|binding| {
                    binding.generation == generation
                        && binding.collection == collection
                        && binding.playlists.contains(&resource_id)
                });
                if !live {
                    return Vec::new();
                }
                vec![Outbound::AppleBrowseMeta {
                    provider: ResourceProvider::AppleMusic,
                    generation,
                    collection,
                    resource_id,
                    track_count,
                }]
            }
            AppleEvent::BrowseFailed {
                id,
                generation,
                view,
                detail,
                code,
            } => vec![Outbound::AppleBrowseFailed {
                id,
                provider: ResourceProvider::AppleMusic,
                generation,
                view,
                detail,
                code,
            }],
        }
    }

    /// Records the art keys of one accepted page, nested shelf items included: each key binds to that row's occurrence
    /// key or that card's opaque reference id for the lifetime of this page scope.
    fn remember_browse_art(
        &mut self,
        scope: u64,
        generation: u64,
        collection: &CollectionScope,
        items: &[AppleBrowseItem],
    ) {
        fn collect(
            items: &[AppleBrowseItem],
            keys: &mut HashMap<AppleBrowseArtKey, String>,
            playlists: &mut HashSet<String>,
        ) {
            for item in items {
                match item {
                    AppleBrowseItem::Song(row) => {
                        if let Some(key) = &row.art_key {
                            keys.entry(key.clone())
                                .or_insert_with(|| row.occurrence_key.clone());
                        }
                    }
                    AppleBrowseItem::Card(card) => {
                        if let Some(key) = &card.art_key {
                            keys.entry(key.clone())
                                .or_insert_with(|| card.reference.id.clone());
                        }
                        if card.reference.namespace == ResourceNamespace::Library
                            && card.reference.kind == ResourceKind::Playlist
                        {
                            playlists.insert(card.reference.id.clone());
                        }
                    }
                    AppleBrowseItem::Shelf(shelf) => collect(&shelf.items, keys, playlists),
                }
            }
        }
        if collection.provider != ResourceProvider::AppleMusic {
            self.apple.browse_art.remove(&scope);
            return;
        }
        let mut keys = HashMap::new();
        let mut playlists = HashSet::new();
        collect(items, &mut keys, &mut playlists);
        self.apple.browse_art.insert(
            scope,
            BrowseArtScope {
                generation,
                collection: collection.clone(),
                keys,
                playlists,
            },
        );
    }

    /// Removes one worker page record from the allowlist and drops its art bindings. A track stays while another live
    /// browse scope or a search or lookup admission still covers it.
    fn retire_browse_scope(&mut self, scope: u64) {
        self.apple.browse_art.remove(&scope);
        let Apple {
            allowed,
            allowed_order,
            ..
        } = &mut self.apple;
        allowed.retain(|_, entry| {
            entry.browse_scopes.remove(&scope);
            entry.trusted || !entry.browse_scopes.is_empty()
        });
        allowed_order.retain(|identity| allowed.contains_key(identity));
    }

    /// Removes every browse page origin (any generation) and its art bindings. Tracks admitted by search or lookup stay
    /// allowlisted.
    fn retire_all_browse(&mut self) {
        self.apple.browse_art.clear();
        let Apple {
            allowed,
            allowed_order,
            ..
        } = &mut self.apple;
        allowed.retain(|_, entry| {
            entry.browse_scopes.clear();
            entry.trusted
        });
        allowed_order.retain(|identity| allowed.contains_key(identity));
    }

    /// Adds the current Apple entry's artwork to its view.
    pub(super) fn apple_art(&self, snapshot: &mut QueueSnapshot) {
        let Some((entry, path)) = self.apple.art.as_ref().filter(|_| self.apple.enabled) else {
            return;
        };
        if let QueueSnapshot::Open {
            current: Some(view),
            ..
        } = snapshot
            && view.entry.id == *entry
        {
            view.art_url = Some(path.clone());
        }
    }

    fn allow_apple_tracks(&mut self, tracks: impl IntoIterator<Item = TrackMeta>) {
        let apple = &mut self.apple;
        for track in tracks {
            if !matches!(track.identity, TrackIdentity::Catalog(_)) {
                continue;
            }
            let identity = track.identity.clone();
            match apple.allowed.get_mut(&identity) {
                Some(existing) => {
                    // Search or lookup is a trusted admission and is never revoked by browse page retirement.
                    existing.track = track;
                    existing.trusted = true;
                }
                None => {
                    apple.allowed.insert(
                        identity.clone(),
                        AllowedTrack {
                            track,
                            trusted: true,
                            browse_scopes: HashSet::new(),
                        },
                    );
                    apple.allowed_order.push_back(identity);
                }
            }
            while apple.allowed_order.len() > APPLE_ALLOWLIST_CAP {
                if let Some(oldest) = apple.allowed_order.pop_front() {
                    apple.allowed.remove(&oldest);
                }
            }
        }
    }

    /// Adds the playable catalog rows of one browse page to the allowlist, recording this page scope as one of the
    /// track's live origins without replacing the page scopes that already cover it.
    fn allow_apple_browse_tracks(
        &mut self,
        scope: u64,
        tracks: impl IntoIterator<Item = TrackMeta>,
    ) {
        let apple = &mut self.apple;
        for track in tracks.into_iter().take(MAX_APPLE_RESULTS) {
            if !matches!(track.identity, TrackIdentity::Catalog(_)) {
                continue;
            }
            let identity = track.identity.clone();
            match apple.allowed.get_mut(&identity) {
                Some(existing) => {
                    existing.browse_scopes.insert(scope);
                    if !existing.trusted {
                        existing.track = track;
                    }
                }
                None => {
                    apple.allowed.insert(
                        identity.clone(),
                        AllowedTrack {
                            track,
                            trusted: false,
                            browse_scopes: HashSet::from([scope]),
                        },
                    );
                    apple.allowed_order.push_back(identity);
                }
            }
            while apple.allowed_order.len() > APPLE_ALLOWLIST_CAP {
                if let Some(oldest) = apple.allowed_order.pop_front() {
                    apple.allowed.remove(&oldest);
                }
            }
        }
    }

    /// Whether a live search has this id; the search is over.
    fn take_search_request(&mut self, query_id: u32) -> bool {
        let Some(at) = self
            .apple
            .search_requests
            .iter()
            .position(|known| *known == query_id)
        else {
            return false;
        };
        self.apple.search_requests.remove(at);
        true
    }

    /// The most encoded bytes an artist page may have: one frame.
    fn apple_page_cap(&self) -> usize {
        #[cfg(test)]
        if let Some(cap) = self.apple.page_cap {
            return cap;
        }
        MAX_FRAME_BYTES
    }

    /// The artist a live request asked for, and the request is over.
    fn take_artist_request(&mut self, request: u32) -> Option<CatalogId> {
        let at = self
            .apple
            .artist_requests
            .iter()
            .position(|(known, _)| *known == request)?;
        self.apple
            .artist_requests
            .remove(at)
            .map(|(_, artist)| artist)
    }

    /// The seed song and credited artist of a live mix request; the request is over.
    fn take_mix_request(&mut self, request: u32) -> Option<(CatalogId, CatalogId)> {
        let at = self
            .apple
            .mix_requests
            .iter()
            .position(|(known, _, _)| *known == request)?;
        self.apple
            .mix_requests
            .remove(at)
            .map(|(_, seed, artist)| (seed, artist))
    }

    fn allow_apple_artist(&mut self, artist: CatalogId) {
        let apple = &mut self.apple;
        if apple.artists.insert(artist.clone()) {
            apple.artist_order.push_back(artist);
        }
        while apple.artist_order.len() > APPLE_ARTIST_CAP {
            if let Some(oldest) = apple.artist_order.pop_front() {
                apple.artists.remove(&oldest);
            }
        }
    }

    /// The metadata the router trusts for an Apple identity from the page: only what Apple results gave it.
    pub(super) fn allowed_apple_track(&self, identity: &TrackIdentity) -> Option<&TrackMeta> {
        self.apple
            .enabled
            .then(|| self.apple.allowed.get(identity).map(|entry| &entry.track))
            .flatten()
    }

    fn report_apple(&mut self, report: PlayerReport) -> Vec<Outbound> {
        let accepted = match &report {
            PlayerReport::Accepted { entry, .. } | PlayerReport::Rejected { entry, .. } => {
                self.apple.handed.contains(entry)
            }
            PlayerReport::Started { entry }
            | PlayerReport::Paused { entry, .. }
            | PlayerReport::Position { entry, .. }
            | PlayerReport::Ended { entry }
            | PlayerReport::Failed { entry, .. } => self.apple.active == Some(*entry),
            // Only when the supervisor gave up or a restore was dropped; nothing to restart while no Apple item plays.
            PlayerReport::EngineRestarted => self.apple.active.is_some(),
            PlayerReport::Ready | PlayerReport::Duration { .. } | PlayerReport::Sound { .. } => {
                false
            }
        };
        if !accepted {
            return Vec::new();
        }
        self.apply(Input::Player(report)).0
    }

    fn apple_account(&mut self, account: AppleAccount) -> Vec<Outbound> {
        match account {
            AppleAccount::SignedIn(evidence) => {
                let first = !self.apple.signed_in && self.apple.evidence.is_none();
                self.apple.signed_in = true;
                if first {
                    // The first sign-in of this run has nothing to compare with.
                    self.apple.evidence = evidence;
                    return Vec::new();
                }
                let result = match (&self.apple.evidence, &evidence) {
                    (Some(known), Some(newer)) => known.compare(newer),
                    _ => AccountMatch::Unknown,
                };
                let mut outbound = if result != AccountMatch::Confirmed {
                    self.forget_apple_account()
                } else {
                    Vec::new()
                };
                self.apple.evidence = evidence;
                outbound.extend(
                    self.apply(Input::Account(AccountEvent::Reauthorized { result }))
                        .0,
                );
                outbound.push(self.snapshot_message(self.session.snapshot()));
                outbound
            }
            AppleAccount::SignedOut => {
                if !std::mem::take(&mut self.apple.signed_in) {
                    return Vec::new();
                }
                self.apple_wipe()
            }
            AppleAccount::Expired => {
                if !self.apple.signed_in {
                    return Vec::new();
                }
                let mut outbound = self.apply(Input::Account(AccountEvent::Suspended)).0;
                outbound.push(self.snapshot_message(self.session.snapshot()));
                outbound
            }
        }
    }

    /// Account data the route holds: the remembered tracks and artists. The evidence stays, to compare the next sign-in with.
    /// The searches and artist requests still waiting end with a calm failure each, so a page does not wait for an answer that
    /// is dropped.
    fn forget_apple_account(&mut self) -> Vec<Outbound> {
        self.apple.allowed.clear();
        self.apple.allowed_order.clear();
        // Covers of an earlier account's searches are not sent on, and its artists can no longer be opened.
        self.apple.search_art.clear();
        self.apple.artists.clear();
        self.apple.artist_order.clear();
        self.apple.artist_art.clear();
        self.apple.browse_art.clear();
        // A large cover the old account asked for is never answered: the page keeps the cover it shows.
        self.apple.hires_requests.clear();
        self.apple.browse_enabled = AppleBrowseEnabled::NONE;
        let searches =
            self.apple
                .search_requests
                .drain(..)
                .map(|query_id| Outbound::AppleSearchFailed {
                    query_id,
                    code: AppleSearchFailure::AppleUnavailable,
                });
        let artists =
            self.apple
                .artist_requests
                .drain(..)
                .map(|(request, _)| Outbound::AppleArtistFailed {
                    request,
                    code: AppleArtistFailure::AppleUnavailable,
                });
        let mixes =
            self.apple
                .mix_requests
                .drain(..)
                .map(|(request, _, _)| Outbound::AppleMixFailed {
                    request,
                    code: AppleMixFailure::AppleUnavailable,
                });
        searches.chain(artists).chain(mixes).collect()
    }

    /// The existing wipe order for a sign-out, then the queue opens again empty so local music keeps working.
    fn apple_wipe(&mut self) -> Vec<Outbound> {
        let mut outbound = self.forget_apple_account();
        self.apple.signed_in = false;
        self.apple.evidence = None;
        outbound.extend(self.apply(Input::Account(AccountEvent::SignedOut)).0);
        outbound.extend(
            self.apply(Input::Account(AccountEvent::Reauthorized {
                result: AccountMatch::Confirmed,
            }))
            .0,
        );
        outbound.push(self.snapshot_message(self.session.snapshot()));
        outbound
    }

    /// An Apple message from the page. `None` when the route is off, so the caller refuses it as before.
    pub(super) fn apple_inbound(
        &mut self,
        id: u32,
        message: &banana_ipc::Inbound,
    ) -> Option<Vec<Outbound>> {
        use banana_ipc::Inbound;
        if !self.apple.enabled {
            return None;
        }
        Some(match message {
            Inbound::AppleSignIn { click } => {
                let ready = matches!(self.apple.state, Some((AppleState::SignedOut, _)));
                if ready && self.apple.click.take() == Some(*click) {
                    self.apple.requests.push(AppleRequest::SignIn);
                    self.apple.signing_in = true;
                    return Some(Vec::new());
                }
                let mut out = vec![Outbound::Error {
                    code: IpcError::NotAllowed,
                }];
                // The value stays burned. A click that came after a newer status (a legitimate but late one) would leave
                // the card with no usable value, so it gets a fresh one, a few times per helper status. An accepted attempt
                // under way ends with its own status instead.
                if ready
                    && !self.apple.signing_in
                    && self.apple.click_refreshes < MAX_CLICK_REFRESHES
                {
                    self.apple.click_refreshes += 1;
                    self.apple.click = Some(one_shot());
                    out.extend(self.apple_status());
                }
                out
            }
            // Both get the card's status at once, also when nothing changed: the page waits for one before it turns these
            // buttons on again. The worker's status that follows replaces it.
            Inbound::AppleSignOut => {
                self.apple.requests.push(AppleRequest::SignOut);
                let mut out = self.apple_wipe();
                out.extend(self.apple_status());
                out
            }
            Inbound::AppleRetry => {
                self.apple.requests.push(AppleRequest::Retry);
                self.apple_status().into_iter().collect()
            }
            Inbound::AppleSearch { query } => {
                if query.len() > MAX_QUERY_BYTES {
                    return Some(vec![Outbound::Error {
                        code: IpcError::Bounds,
                    }]);
                }
                if !matches!(self.apple.state, Some((AppleState::Connected, _))) {
                    return Some(vec![Outbound::AppleSearchFailed {
                        query_id: id,
                        code: AppleSearchFailure::AppleUnavailable,
                    }]);
                }
                self.apple.search_requests.push_back(id);
                while self.apple.search_requests.len() > APPLE_SEARCH_REQUESTS {
                    self.apple.search_requests.pop_front();
                }
                self.apple.requests.push(AppleRequest::Search {
                    query_id: id,
                    query: query.clone(),
                });
                Vec::new()
            }
            Inbound::AppleArtist { artist } => {
                // Only an artist this router handed to the page: the same rule as for a catalog track. One it no longer holds
                // (forgotten after the cap) ends the request with its own code, so the page can say so at once.
                if !self.apple.artists.contains(artist) {
                    return Some(vec![Outbound::AppleArtistFailed {
                        request: id,
                        code: AppleArtistFailure::NotListed,
                    }]);
                }
                if !matches!(self.apple.state, Some((AppleState::Connected, _))) {
                    return Some(vec![Outbound::AppleArtistFailed {
                        request: id,
                        code: AppleArtistFailure::AppleUnavailable,
                    }]);
                }
                self.apple.artist_requests.push_back((id, artist.clone()));
                while self.apple.artist_requests.len() > APPLE_ARTIST_REQUESTS {
                    self.apple.artist_requests.pop_front();
                }
                self.apple.requests.push(AppleRequest::Artist {
                    request: id,
                    artist: artist.clone(),
                });
                Vec::new()
            }
            Inbound::AppleMix { seed, artist } => {
                // Seed song and credited artist must both be ids the host already gave the page.
                if !self.apple.artists.contains(artist)
                    || !self
                        .apple
                        .allowed
                        .contains_key(&TrackIdentity::Catalog(seed.clone()))
                {
                    return Some(vec![Outbound::AppleMixFailed {
                        request: id,
                        code: AppleMixFailure::NotListed,
                    }]);
                }
                if !matches!(self.apple.state, Some((AppleState::Connected, _))) {
                    return Some(vec![Outbound::AppleMixFailed {
                        request: id,
                        code: AppleMixFailure::AppleUnavailable,
                    }]);
                }
                self.apple
                    .mix_requests
                    .push_back((id, seed.clone(), artist.clone()));
                while self.apple.mix_requests.len() > APPLE_MIX_REQUESTS {
                    self.apple.mix_requests.pop_front();
                }
                self.apple.requests.push(AppleRequest::Mix {
                    request: id,
                    artist: artist.clone(),
                });
                Vec::new()
            }
            Inbound::AppleBrowse(request) => {
                if let Err(code) = request.validate() {
                    return Some(vec![Outbound::Error { code }]);
                }
                let generation = self.apple.browse_generation;
                let failure = |code| {
                    vec![Outbound::AppleBrowseFailed {
                        id,
                        provider: ResourceProvider::AppleMusic,
                        generation,
                        view: request.view,
                        detail: request.detail.clone(),
                        code,
                    }]
                };
                if !matches!(self.apple.state, Some((AppleState::Connected, _)))
                    || self.apple.browse_enabled == AppleBrowseEnabled::NONE
                {
                    return Some(failure(AppleBrowseFailure::NotConnected));
                }
                // This adapter owns Apple Music only; another provider's reference is refused as a cross-provider read.
                if request
                    .detail
                    .as_ref()
                    .is_some_and(|detail| detail.provider != ResourceProvider::AppleMusic)
                {
                    return Some(failure(AppleBrowseFailure::InvalidRequest));
                }
                if !self.apple.browse_enabled.is_enabled(request.view) {
                    let code = match request.view {
                        AppleBrowseView::Favorites => AppleBrowseFailure::FavoritesUnavailable,
                        _ => AppleBrowseFailure::Unavailable,
                    };
                    return Some(failure(code));
                }
                self.apple.requests.push(AppleRequest::Browse {
                    id,
                    request: request.clone(),
                });
                Vec::new()
            }
            Inbound::AppleHiResArt { art_url } => {
                // Nothing to answer while Apple Music is not connected: the page keeps the cover it shows.
                if !is_art_path(art_url)
                    || !matches!(self.apple.state, Some((AppleState::Connected, _)))
                {
                    return Some(Vec::new());
                }
                self.apple.hires_requests.push_back((id, art_url.clone()));
                while self.apple.hires_requests.len() > APPLE_HIRES_REQUESTS {
                    self.apple.hires_requests.pop_front();
                }
                self.apple.requests.push(AppleRequest::HiResArt {
                    request: id,
                    path: art_url.clone(),
                });
                Vec::new()
            }
            _ => return None,
        })
    }
}

/// Clips display text on a character boundary so it fits the byte bound.
fn clip_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// Keeps a typed art key only when it still matches the closed handle alphabet and length bound. The serde type already
/// enforces this; the explicit check makes the host strip any malformed key before it can reach a binding or the page.
fn valid_browse_art_key(key: Option<AppleBrowseArtKey>) -> Option<AppleBrowseArtKey> {
    key.filter(|key| AppleBrowseArtKey::new(key.as_str()).is_some())
}

/// The most rows a page handed to the page carries, nested shelf items included per shelf, with row and card text
/// clamped so the encoded message stays inside one transport frame.
///
/// A search page is a few typed shelves of up to [`MAX_APPLE_SEARCH_SHELF_ITEMS`] each; its catalog artist, album and
/// playlist cards keep Apple's catalog id (the page opens an artist by it and merges results by it), and album cards a
/// plausible year. Cards of every other view keep a catalog id only on catalog playlists and never a year.
///
/// [`MAX_APPLE_SEARCH_SHELF_ITEMS`]: banana_ipc::MAX_APPLE_SEARCH_SHELF_ITEMS
fn bounded_browse_items(
    view: AppleBrowseView,
    items: Vec<AppleBrowseItem>,
) -> Vec<AppleBrowseItem> {
    use banana_core::track::PlainText;
    use banana_ipc::{
        AppleRowAvailability, MAX_APPLE_BROWSE_ROWS, MAX_APPLE_CARD_TEXT_BYTES,
        MAX_APPLE_ROW_TEXT_BYTES, MAX_APPLE_SEARCH_SHELF_ITEMS, MAX_APPLE_SHELF_ITEMS,
    };
    let search = view == AppleBrowseView::Search;
    fn bound_item(search: bool, item: AppleBrowseItem) -> AppleBrowseItem {
        match item {
            AppleBrowseItem::Song(mut row) => {
                let clip = |text: &PlainText| {
                    PlainText::sanitize(&clip_text(text.as_str(), MAX_APPLE_ROW_TEXT_BYTES))
                };
                row.track.title = clip(&row.track.title);
                row.track.artist = clip(&row.track.artist);
                row.track.album = row.track.album.as_ref().map(clip);
                if matches!(row.track.identity, TrackIdentity::Catalog(_))
                    && matches!(
                        row.availability,
                        AppleRowAvailability::Unavailable | AppleRowAvailability::UploadOnly
                    )
                {
                    row.availability = AppleRowAvailability::Unavailable;
                }
                row.art_key = valid_browse_art_key(row.art_key);
                AppleBrowseItem::Song(row)
            }
            AppleBrowseItem::Card(mut card) => {
                card.title = clip_text(&card.title, MAX_APPLE_CARD_TEXT_BYTES);
                card.subtitle = card
                    .subtitle
                    .map(|text| clip_text(&text, MAX_APPLE_CARD_TEXT_BYTES));
                let catalog = card.reference.provider == ResourceProvider::AppleMusic
                    && card.reference.namespace == ResourceNamespace::Catalog;
                let kind = card.reference.kind;
                let carries_id = kind == ResourceKind::Playlist
                    || (search && matches!(kind, ResourceKind::Artist | ResourceKind::Album));
                card.catalog_id = card
                    .catalog_id
                    .filter(|id| catalog && carries_id && banana_ipc::is_apple_path_id(id));
                card.year = card.year.filter(|year| {
                    search && catalog && kind == ResourceKind::Album && (1000..=2999).contains(year)
                });
                card.art_key = valid_browse_art_key(card.art_key);
                AppleBrowseItem::Card(card)
            }
            AppleBrowseItem::Shelf(mut shelf) => {
                shelf.title = clip_text(&shelf.title, MAX_APPLE_CARD_TEXT_BYTES);
                shelf.items.truncate(if search {
                    MAX_APPLE_SEARCH_SHELF_ITEMS
                } else {
                    MAX_APPLE_SHELF_ITEMS
                });
                shelf.items = shelf
                    .items
                    .into_iter()
                    .map(|item| bound_item(search, item))
                    .collect();
                AppleBrowseItem::Shelf(shelf)
            }
        }
    }
    items
        .into_iter()
        .take(MAX_APPLE_BROWSE_ROWS)
        .map(|item| bound_item(search, item))
        .collect()
}

/// Removes one display item from the tail of a page, preferring nested shelf rows so a long shelf is shortened before
/// whole items disappear. Returns false when nothing is left to trim.
fn trim_browse_item_tail(items: &mut Vec<AppleBrowseItem>) -> bool {
    if let Some(AppleBrowseItem::Shelf(shelf)) = items.last_mut()
        && !shelf.items.is_empty()
    {
        shelf.items.pop();
        return true;
    }
    items.pop().is_some()
}

/// Returns the longest prefix of a bounded page that encodes inside one transport frame, with the cursor to forward.
/// Per-row and per-card text limits alone do not bound the encoded JSON because escaping expands quote-heavy text
/// and shelves nest rows, so the real IPC encoder is the authority.
///
/// The worker's opaque cursor names the page after its own full upstream page, not a position inside a trimmed one.
/// Once any row is trimmed, forwarding that cursor would make Load more skip the trimmed rows, and the host cannot
/// mint a mid-page cursor; the cursor is cleared instead, so the list ends cleanly at the forwarded rows with no Load
/// more and no repeated or skipped page. `None` means even an empty page cannot fit and the caller must fail correlated.
fn fit_browse_page(
    id: u32,
    generation: u64,
    request: &AppleBrowseRequest,
    collection: &CollectionScope,
    mut items: Vec<AppleBrowseItem>,
    next_cursor: Option<String>,
    total: Option<u32>,
) -> Option<(Vec<AppleBrowseItem>, Option<String>)> {
    let mut cursor = next_cursor;
    loop {
        let candidate = Outbound::AppleBrowsePage {
            id,
            provider: ResourceProvider::AppleMusic,
            generation,
            view: request.view,
            detail: request.detail.clone(),
            collection: collection.clone(),
            items: items.clone(),
            next_cursor: cursor.clone(),
            total,
        };
        match banana_ipc::encode(&candidate) {
            Ok(_) => return Some((items, cursor)),
            Err(IpcError::TooLarge) => {
                if cursor.is_some() {
                    // Drop the cursor before trimming: sometimes its bytes alone pushed an otherwise whole page over
                    // the frame cap. If rows still do not fit, the cursor is already gone when trimming begins.
                    cursor = None;
                    continue;
                }
                if !trim_browse_item_tail(&mut items) {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
}

/// The playable catalog tracks of a browse page, nested shelf rows included.
fn playable_browse_tracks(items: &[AppleBrowseItem]) -> Vec<TrackMeta> {
    fn collect(items: &[AppleBrowseItem], out: &mut Vec<TrackMeta>) {
        for item in items {
            match item {
                AppleBrowseItem::Song(row) => {
                    if row.availability == AppleRowAvailability::Playable
                        && matches!(row.track.identity, TrackIdentity::Catalog(_))
                    {
                        out.push(row.track.clone());
                    }
                }
                AppleBrowseItem::Shelf(shelf) => collect(&shelf.items, out),
                AppleBrowseItem::Card(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    collect(items, &mut out);
    out
}

impl Apple {
    /// The SoundCloud route owns this window and keeps it from the base engine. The Apple engine still gets the Apple
    /// items coming up, with nothing current, so they are checked before they are promoted.
    pub(super) fn lookahead_only(&mut self, window: &PlayerWindow) {
        self.active = None;
        self.art = None;
        let next = window.next.clone().map(|slot| slot.filter(is_apple));
        self.handed = next.iter().flatten().map(|slot| slot.entry).collect();
        self.requests
            .push(AppleRequest::Player(PlayerCommand::LoadWindow(
                PlayerWindow {
                    current: None,
                    next,
                    ..window.clone()
                },
            )));
    }

    /// Splits one engine command between the Apple engine (queued) and the base engine (returned).
    pub(super) fn route(
        &mut self,
        command: &PlayerCommand,
        unavailable: bool,
        lookahead: Option<&[Option<WindowSlot>; 2]>,
    ) -> Option<PlayerCommand> {
        match command {
            PlayerCommand::LoadWindow(window) => {
                let current = window.current.as_ref().filter(|slot| is_apple(slot));
                let previous = std::mem::replace(&mut self.active, current.map(|slot| slot.entry));
                if self.active != previous {
                    self.art = None;
                }
                let apple_next = lookahead
                    .unwrap_or(&window.next)
                    .clone()
                    .map(|slot| slot.filter(is_apple));
                self.handed = current
                    .into_iter()
                    .chain(apple_next.iter().flatten())
                    .map(|slot| slot.entry)
                    .collect();
                // The Apple engine always sees the window: it plays an Apple `current`, stops when there is none, and
                // checks the Apple items coming up.
                self.requests
                    .push(AppleRequest::Player(PlayerCommand::LoadWindow(
                        PlayerWindow {
                            current: current.filter(|_| !unavailable).cloned(),
                            next: apple_next,
                            ..window.clone()
                        },
                    )));
                if current.is_some() {
                    return previous
                        .is_none()
                        .then_some(PlayerCommand::LoadWindow(PlayerWindow {
                            current: None,
                            next: [None, None],
                            playing: false,
                            position_ms: 0,
                            rev: window.rev,
                        }));
                }
                let mut window = window.clone();
                if let Some(index) = window
                    .next
                    .iter()
                    .position(|slot| slot.as_ref().is_some_and(is_apple))
                {
                    window.next[index..].fill(None);
                }
                Some(PlayerCommand::LoadWindow(window))
            }
            PlayerCommand::ResetSession => {
                self.active = None;
                self.art = None;
                self.handed.clear();
                self.requests.push(AppleRequest::Player(command.clone()));
                Some(command.clone())
            }
            PlayerCommand::SetVolume { .. } => {
                self.requests.push(AppleRequest::Player(command.clone()));
                Some(command.clone())
            }
            _ if self.active.is_some() => {
                if !unavailable {
                    self.requests.push(AppleRequest::Player(command.clone()));
                }
                None
            }
            _ => Some(command.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HostMode;
    use banana_core::account::WipeReason;
    use banana_core::ids::{CatalogId, LibraryId, LocalId};
    use banana_core::player::{Availability, UnavailableReason, WindowRev};
    use banana_core::queue::Origin;
    use banana_core::session::{Command, QueueSnapshot};
    use banana_core::soundcloud::Permalink;
    use banana_core::track::PlainText;
    use banana_ipc::{
        AppleBrowseCard, AppleBrowseShelf, AppleBrowseSongRow, Inbound, LibAlbum, LibArtist,
        LibSong, LocalLibrary, ResourceKind, ResourceNamespace,
    };
    use banana_playback::{EngineError, EngineKind, PlaybackEngine};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    /// A local engine that records what it is given, confirms its window at once and reports what a test pushes.
    #[derive(Clone, Default)]
    struct Recorder {
        applied: Arc<Mutex<Vec<PlayerCommand>>>,
        reports: Arc<Mutex<Vec<PlayerReport>>>,
    }

    impl PlaybackEngine for Recorder {
        fn kind(&self) -> EngineKind {
            EngineKind::Fake
        }
        fn apply(&mut self, command: &PlayerCommand) -> Result<(), EngineError> {
            if let PlayerCommand::LoadWindow(window) = command {
                let mut reports = self.reports.lock().unwrap();
                for slot in window.current.iter().chain(window.next.iter().flatten()) {
                    reports.push(PlayerReport::Accepted {
                        rev: window.rev,
                        entry: slot.entry,
                    });
                }
            }
            self.applied.lock().unwrap().push(command.clone());
            Ok(())
        }
        fn drain_reports(&mut self) -> Vec<PlayerReport> {
            std::mem::take(&mut *self.reports.lock().unwrap())
        }
    }

    impl Recorder {
        fn take(&self) -> Vec<PlayerCommand> {
            std::mem::take(&mut *self.applied.lock().unwrap())
        }
        fn last_window(&self) -> Option<PlayerWindow> {
            self.take()
                .into_iter()
                .rev()
                .find_map(|command| match command {
                    PlayerCommand::LoadWindow(window) => Some(window),
                    _ => None,
                })
        }
        fn push(&self, report: PlayerReport) {
            self.reports.lock().unwrap().push(report);
        }
    }

    const ARTIST: &str = "ar.0000000000000001";
    const ALBUM: &str = "al.0000000000000001";

    fn local_id(n: u8) -> LocalId {
        LocalId::from_bytes(u128::from(n).to_be_bytes())
    }

    fn library() -> LocalLibrary {
        let songs: Vec<LibSong> = (1..=3)
            .map(|n| LibSong {
                id: local_id(n).as_str().into(),
                title: PlainText::sanitize(&format!("Local {n}")),
                artist_id: ARTIST.into(),
                album_id: ALBUM.into(),
                duration_ms: 60_000,
                identity: TrackIdentity::Local(local_id(n)),
            })
            .collect();
        let ids: Vec<String> = songs.iter().map(|song| song.id.clone()).collect();
        LocalLibrary {
            artists: vec![LibArtist {
                id: ARTIST.into(),
                name: PlainText::sanitize("Local artist"),
                avatar: ["#111111".into(), "#222222".into(), "#333333".into()],
                banner: None,
                art: None,
            }],
            albums: vec![LibAlbum {
                id: ALBUM.into(),
                title: PlainText::sanitize("Local album"),
                artist_id: ARTIST.into(),
                released: "2026".into(),
                genre: PlainText::sanitize("Indie"),
                added: String::new(),
                cover: vec!["orb".into(), "#123abc".into()],
                song_ids: ids.clone(),
                collection: true,
                art: None,
            }],
            songs,
            playlists: Vec::new(),
            artist_order: BTreeMap::from([(ARTIST.into(), ids.clone())]),
            library_order: ids,
        }
    }

    fn local(n: u8) -> TrackMeta {
        TrackMeta {
            identity: TrackIdentity::Local(local_id(n)),
            library_id: None,
            title: PlainText::sanitize("page title"),
            artist: PlainText::sanitize("page artist"),
            album: None,
            duration_ms: None,
        }
    }

    fn apple(id: &str, title: &str) -> TrackMeta {
        TrackMeta {
            identity: TrackIdentity::Catalog(CatalogId::new(id).unwrap()),
            library_id: None,
            title: PlainText::sanitize(title),
            artist: PlainText::sanitize("Apple artist"),
            album: Some(PlainText::sanitize("Apple album")),
            duration_ms: Some(180_000),
        }
    }

    /// A Local router with the Apple route on, its recording engine and Apple Music connected.
    fn router() -> (Router, Recorder) {
        let engine = Recorder::default();
        let mut router = Router::with_local(Box::new(engine.clone()), library());
        assert!(router.enable_apple());
        router.apple_event(AppleEvent::Status {
            state: AppleState::Connected,
            reason: None,
        });
        router.take_apple_requests();
        engine.take();
        (router, engine)
    }

    /// The page searches: the search is live until an answer settles it.
    fn ask_search(router: &mut Router, query_id: u32) {
        // Not asked while the route is off or not connected: the answer is then dropped, as it should be.
        router.relay_with_id(
            query_id,
            Inbound::AppleSearch {
                query: "song".into(),
            },
        );
        router.take_apple_requests();
    }

    /// The results of a live search.
    fn search_results(router: &mut Router, query_id: u32, tracks: Vec<TrackMeta>) -> Vec<Outbound> {
        ask_search(router, query_id);
        router.apple_event(AppleEvent::SearchResults { query_id, tracks })
    }

    fn found(router: &mut Router, tracks: &[TrackMeta]) {
        search_results(router, 1, tracks.to_vec());
    }

    fn command(router: &mut Router, command: Command) -> Vec<Outbound> {
        router.relay(Inbound::Command(command))
    }

    fn play_now(router: &mut Router, track: TrackMeta) -> Vec<Outbound> {
        command(
            router,
            Command::PlayNow {
                track,
                origin: Origin::Pick,
            },
        )
    }

    fn apple_players(router: &mut Router) -> Vec<PlayerCommand> {
        router
            .take_apple_requests()
            .into_iter()
            .filter_map(|request| match request {
                AppleRequest::Player(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    fn apple_window(router: &mut Router) -> PlayerWindow {
        apple_players(router)
            .into_iter()
            .rev()
            .find_map(|command| match command {
                PlayerCommand::LoadWindow(window) => Some(window),
                _ => None,
            })
            .expect("an Apple window")
    }

    fn open(
        router: &Router,
    ) -> (
        Option<banana_core::session::EntryView>,
        bool,
        Vec<banana_core::session::EntryView>,
    ) {
        match router.snapshot() {
            QueueSnapshot::Open {
                current,
                playing,
                picks,
                ..
            } => (current, playing, picks),
            QueueSnapshot::Locked { .. } => panic!("the queue is locked"),
        }
    }

    fn title(view: &banana_core::session::EntryView) -> &str {
        view.entry.track.title.as_str()
    }

    fn refused(outbound: &[Outbound], code: IpcError) -> bool {
        matches!(outbound, [Outbound::Error { code: got }] if *got == code)
    }

    fn art_in(outbound: &[Outbound]) -> Option<Option<String>> {
        outbound.iter().find_map(|message| match message {
            Outbound::Snapshot(QueueSnapshot::Open { current, .. }) => {
                Some(current.as_ref().and_then(|view| view.art_url.clone()))
            }
            _ => None,
        })
    }

    #[test]
    fn only_the_current_apple_entry_shows_its_art() {
        const ART: &str = "/art/0123456789abcdef0123456789abcdef.jpg";
        let (mut router, _) = router();
        found(&mut router, &[apple("1", "One"), apple("2", "Two")]);
        play_now(&mut router, apple("1", "One"));
        let entry = apple_window(&mut router).current.expect("current").entry;
        let art = |entry, path: &str| AppleEvent::Art {
            entry,
            path: path.into(),
        };
        // Another entry, or anything that is not an art route path, is ignored.
        let other = EntryId::from_raw(999_999);
        assert!(router.apple_event(art(other, ART)).is_empty());
        for bad in [
            "https://is1-ssl.mzstatic.com/a.jpg",
            "/art/0123456789ABCDEF0123456789abcdef.jpg",
            "/art/0123456789abcdef0123456789abcdef.gif",
            "/art/../0123456789abcdef0123456789abcd.jpg",
        ] {
            assert!(router.apple_event(art(entry, bad)).is_empty(), "{bad}");
        }
        let shown = router.apple_event(art(entry, ART));
        assert_eq!(art_in(&shown), Some(Some(ART.into())));
        // Later snapshots keep it while the entry is current.
        let paused = command(&mut router, Command::TogglePlay);
        assert_eq!(art_in(&paused), Some(Some(ART.into())));
        // The next item has none until its own art arrives.
        let moved = play_now(&mut router, apple("2", "Two"));
        assert_eq!(art_in(&moved), Some(None));
    }

    #[test]
    fn a_refused_apple_command_reaches_the_page_as_a_calm_error() {
        let (mut router, _) = router();
        for (busy, code) in [
            (true, IpcError::AppleBusy),
            (false, IpcError::AppleUnavailable),
        ] {
            let out = router.apple_event(AppleEvent::CommandFailed { busy });
            assert!(refused(&out, code), "{out:?}");
        }
    }

    #[test]
    fn the_route_is_off_until_enabled_and_only_in_local_mode() {
        let mut demo = Router::new(HostMode::Demo);
        assert!(!demo.enable_apple());
        let mut router = Router::with_local(Box::new(Recorder::default()), library());
        for message in [
            Inbound::AppleSignIn { click: 1 },
            Inbound::AppleSignOut,
            Inbound::AppleRetry,
            Inbound::AppleSearch { query: "x".into() },
            Inbound::AppleArtist {
                artist: CatalogId::new("5").unwrap(),
            },
        ] {
            assert!(refused(&router.relay(message), IpcError::NotAllowed));
        }
        found(&mut router, &[apple("1", "One")]);
        assert!(refused(
            &play_now(&mut router, apple("1", "One")),
            IpcError::NotAllowed
        ));
        assert!(router.take_apple_requests().is_empty());
        assert!(router.apple_status().is_none());
    }

    #[test]
    fn saving_a_level_before_the_route_is_on_is_seeded_once_apple_starts() {
        use banana_store::Preferences;
        let engine = Recorder::default();
        let mut router = Router::with_local(Box::new(engine.clone()), library());
        router.set_preferences(Preferences {
            volume: 25,
            muted: true,
            ..Preferences::default()
        });
        // The route is off, so only the local engine gets the saved gain.
        let local: Vec<_> = engine
            .take()
            .into_iter()
            .filter(|command| matches!(command, PlayerCommand::SetVolume { .. }))
            .collect();
        assert_eq!(
            local.last(),
            Some(&PlayerCommand::SetVolume {
                percent: 25,
                muted: true
            })
        );
        assert!(router.enable_apple());
        assert!(apple_players(&mut router).is_empty());
        router.sync_apple_volume();
        assert_eq!(
            apple_players(&mut router),
            [PlayerCommand::SetVolume {
                percent: 25,
                muted: true
            }]
        );
        // Apple's seed does not rewrite the saved settings or apply the local gain a second time.
        assert_eq!(router.settings_snapshot().volume, 25);
        assert!(router.settings_snapshot().muted);
        assert!(
            engine
                .take()
                .iter()
                .all(|command| !matches!(command, PlayerCommand::SetVolume { .. }))
        );
    }

    #[test]
    fn startup_with_apple_is_local_and_stays_local_without_folders() {
        let mut router = Router::with_engines(Box::new(Recorder::default()));
        assert_eq!(router.mode(), HostMode::Demo);
        assert!(router.start_apple_route());
        assert_eq!(router.mode(), HostMode::Local);
        router.set_roots(vec![PlainText::sanitize("C:/Music")]);
        router.set_roots(Vec::new());
        assert_eq!(
            router.mode(),
            HostMode::Local,
            "no switch back to Demo mid-session"
        );
    }

    #[test]
    fn page_metadata_for_an_unknown_catalog_id_is_refused() {
        let (mut router, _) = router();
        assert!(refused(
            &play_now(&mut router, apple("7", "Page title")),
            IpcError::NotAllowed
        ));
        let library = TrackMeta {
            identity: TrackIdentity::LibraryUpload(LibraryId::new("i.AbC").unwrap()),
            ..apple("7", "x")
        };
        assert!(refused(
            &play_now(&mut router, library),
            IpcError::NotAllowed
        ));
        found(&mut router, &[apple("7", "Trusted title")]);
        play_now(&mut router, apple("7", "Spoofed <title>"));
        let (current, _, _) = open(&router);
        assert_eq!(
            title(&current.unwrap()),
            "Trusted title",
            "the router's metadata, not the page's"
        );
        // Results carry only catalog songs; anything else never enters the allowlist.
        router.apple_event(AppleEvent::Tracks(vec![TrackMeta {
            identity: TrackIdentity::Local(local_id(9)),
            ..apple("8", "x")
        }]));
        assert_eq!(router.apple.allowed.len(), 1);
    }

    #[test]
    fn the_allowlist_is_bounded_and_forgets_the_oldest_first() {
        let (mut router, _) = router();
        let tracks: Vec<TrackMeta> = (0..=APPLE_ALLOWLIST_CAP)
            .map(|n| apple(&n.to_string(), "t"))
            .collect();
        router.apple_event(AppleEvent::Tracks(tracks));
        assert_eq!(router.apple.allowed.len(), APPLE_ALLOWLIST_CAP);
        assert!(refused(
            &play_now(&mut router, apple("0", "t")),
            IpcError::NotAllowed
        ));
        assert!(!refused(
            &play_now(&mut router, apple("1", "t")),
            IpcError::NotAllowed
        ));
    }

    #[test]
    fn an_apple_item_plays_pauses_seeks_and_ends_on_the_apple_engine() {
        let (mut router, engine) = router();
        found(&mut router, &[apple("1", "One")]);
        play_now(&mut router, apple("1", "One"));
        let window = apple_window(&mut router);
        let slot = window.current.clone().expect("the Apple engine plays it");
        assert!(window.playing);
        let base = engine.last_window().expect("the base engine is told");
        assert!(
            base.current.is_none() && base.next == [None, None],
            "{base:?}"
        );
        let entry = slot.entry;
        router.apple_event(AppleEvent::Report(PlayerReport::Accepted {
            rev: window.rev,
            entry,
        }));
        router.apple_event(AppleEvent::Report(PlayerReport::Started { entry }));
        router.apple_event(AppleEvent::Report(PlayerReport::Position {
            entry,
            position_ms: 31_000,
        }));
        let (current, playing, _) = open(&router);
        let current = current.unwrap();
        assert_eq!(current.availability, Availability::Confirmed);
        assert!(playing);

        command(&mut router, Command::TogglePlay);
        assert_eq!(apple_players(&mut router), [PlayerCommand::Pause]);
        assert!(
            engine
                .take()
                .iter()
                .all(|c| !matches!(c, PlayerCommand::Pause)),
            "not the base engine"
        );
        command(
            &mut router,
            Command::SeekCommit {
                position_ms: 40_000,
            },
        );
        assert!(apple_players(&mut router).contains(&PlayerCommand::Seek {
            position_ms: 40_000
        }));
        command(
            &mut router,
            Command::SetVolume {
                percent: 30,
                muted: false,
            },
        );
        assert!(
            apple_players(&mut router).contains(&PlayerCommand::SetVolume {
                percent: 30,
                muted: false
            })
        );
        assert!(engine.take().contains(&PlayerCommand::SetVolume {
            percent: 30,
            muted: false
        }));

        router.apple_event(AppleEvent::Report(PlayerReport::Ended { entry }));
        router.tick(1_000);
        let (_, playing, _) = open(&router);
        assert!(!playing, "the queue ran out and nothing plays");
    }

    #[test]
    fn auto_advance_goes_apple_to_local_to_apple() {
        let (mut router, engine) = router();
        found(&mut router, &[apple("1", "One"), apple("2", "Two")]);
        play_now(&mut router, apple("1", "One"));
        command(
            &mut router,
            Command::PlayNext {
                track: apple("2", "Two"),
            },
        );
        command(&mut router, Command::PlayNext { track: local(1) });
        // Queue: One (Apple), Local 1, Two (Apple).
        let window = apple_window(&mut router);
        let one = window.current.clone().unwrap().entry;
        assert!(
            window.next[0].is_none(),
            "a local slot is not the Apple engine's"
        );
        let two = window.next[1]
            .clone()
            .expect("the Apple engine checks Two ahead")
            .entry;
        router.apple_event(AppleEvent::Report(PlayerReport::Accepted {
            rev: window.rev,
            entry: two,
        }));
        let (_, _, picks) = open(&router);
        let two_view = picks.iter().find(|view| view.entry.id == two).unwrap();
        assert_eq!(two_view.availability, Availability::Confirmed);

        router.apple_event(AppleEvent::Report(PlayerReport::Ended { entry: one }));
        router.tick(1_000);
        let (current, _, _) = open(&router);
        assert_eq!(title(current.as_ref().unwrap()), "Local 1");
        let base = engine
            .last_window()
            .expect("the base engine plays the local item");
        assert!(
            base.current
                .as_ref()
                .is_some_and(|slot| matches!(slot.track.identity, TrackIdentity::Local(_)))
        );
        assert_eq!(base.next, [None, None], "cut before the Apple item");
        let window = apple_window(&mut router);
        assert!(window.current.is_none(), "the Apple engine stops");
        let local_entry = base.current.unwrap().entry;

        engine.push(PlayerReport::Ended { entry: local_entry });
        router.tick(2_000);
        router.tick(3_000);
        let (current, _, _) = open(&router);
        assert_eq!(title(current.as_ref().unwrap()), "Two");
        assert_eq!(apple_window(&mut router).current.unwrap().entry, two);
    }

    #[test]
    fn reports_count_only_for_items_the_apple_engine_was_given() {
        let (mut router, _) = router();
        found(&mut router, &[apple("1", "One")]);
        command(&mut router, Command::PlayNext { track: local(1) });
        command(&mut router, Command::TogglePlay);
        let (current, _, _) = open(&router);
        let local_entry = current.unwrap().entry.id;
        let before = router.snapshot();
        for report in [
            PlayerReport::Ended { entry: local_entry },
            PlayerReport::Failed {
                entry: local_entry,
                reason: UnavailableReason::Connection,
            },
            PlayerReport::Accepted {
                rev: WindowRev(1),
                entry: local_entry,
            },
            PlayerReport::EngineRestarted,
        ] {
            assert!(router.apple_event(AppleEvent::Report(report)).is_empty());
        }
        assert_eq!(router.snapshot(), before);
    }

    fn fresh_click(out: &[Outbound]) -> Option<u32> {
        out.iter().find_map(|m| match m {
            Outbound::AppleStatus {
                state: AppleState::SignedOut,
                click,
                ..
            } => *click,
            _ => None,
        })
    }

    /// Sol (98ec8ea) finding 1: a legitimate click that arrives after a newer status burned that status's value. The card
    /// gets a fresh value so Sign in works again, a bounded number of times per helper status, so a loop cannot farm them.
    #[test]
    fn a_stale_click_gets_a_fresh_sign_in_value_a_few_times() {
        let (mut router, _) = router();
        let status = router.apple_event(AppleEvent::Status {
            state: AppleState::SignedOut,
            reason: None,
        });
        let old = fresh_click(&status).expect("a value");
        let status = router.apple_event(AppleEvent::Status {
            state: AppleState::SignedOut,
            reason: None,
        });
        let current = fresh_click(&status).expect("a newer value");
        // The click of the older button arrives late.
        let out = router.relay(Inbound::AppleSignIn { click: old });
        assert!(matches!(
            out.first(),
            Some(Outbound::Error {
                code: IpcError::NotAllowed
            })
        ));
        let fresh = fresh_click(&out).expect("a fresh value after the refusal");
        assert_ne!(fresh, current);
        assert!(router.take_apple_requests().is_empty());
        // The fresh value signs in.
        assert!(
            router
                .relay(Inbound::AppleSignIn { click: fresh })
                .is_empty()
        );
        assert_eq!(router.take_apple_requests(), [AppleRequest::SignIn]);
        // The burned value stays refused, also once the attempt ended.
        router.apple_event(AppleEvent::Status {
            state: AppleState::SignedOut,
            reason: None,
        });
        assert!(matches!(
            router
                .relay(Inbound::AppleSignIn { click: current })
                .first(),
            Some(Outbound::Error {
                code: IpcError::NotAllowed
            })
        ));
        assert!(router.take_apple_requests().is_empty());
        // Bounded: after a few refreshes without a helper status, a refusal is only an error.
        let (mut router, _) = self::router();
        router.apple_event(AppleEvent::Status {
            state: AppleState::SignedOut,
            reason: None,
        });
        let mut refreshed = 0;
        for _ in 0..10 {
            if fresh_click(&router.relay(Inbound::AppleSignIn { click: 0 })).is_some() {
                refreshed += 1;
            }
        }
        assert_eq!(refreshed, MAX_CLICK_REFRESHES);
        assert!(router.take_apple_requests().is_empty());
        // A helper status starts the count again.
        router.apple_event(AppleEvent::Status {
            state: AppleState::SignedOut,
            reason: None,
        });
        assert!(fresh_click(&router.relay(Inbound::AppleSignIn { click: 0 })).is_some());
        // Not while signed in, and not while an accepted attempt is under way: that attempt ends with its own status.
        let (mut router, _) = self::router();
        assert!(refused(
            &router.relay(Inbound::AppleSignIn { click: 0 }),
            IpcError::NotAllowed
        ));
        let status = router.apple_event(AppleEvent::Status {
            state: AppleState::SignedOut,
            reason: None,
        });
        let click = fresh_click(&status).unwrap();
        assert!(router.relay(Inbound::AppleSignIn { click }).is_empty());
        assert!(refused(
            &router.relay(Inbound::AppleSignIn { click }),
            IpcError::NotAllowed
        ));
    }

    #[test]
    fn a_click_value_signs_in_once_and_only_while_signed_out() {
        let (mut router, _) = router();
        assert!(
            refused(
                &router.relay(Inbound::AppleSignIn { click: 5 }),
                IpcError::NotAllowed
            ),
            "connected"
        );
        let status = router.apple_event(AppleEvent::Status {
            state: AppleState::SignedOut,
            reason: None,
        });
        let [
            Outbound::AppleStatus {
                click: Some(click), ..
            },
        ] = status.as_slice()
        else {
            panic!("a click value with the Sign in button: {status:?}");
        };
        let click = *click;
        // A wrong value is refused and burns the current one; the card gets a fresh value (see the stale click test).
        let out = router.relay(Inbound::AppleSignIn { click: click ^ 1 });
        assert!(matches!(
            out.first(),
            Some(Outbound::Error {
                code: IpcError::NotAllowed
            })
        ));
        assert!(router.take_apple_requests().is_empty());
        // The burned value stays burned, so it cannot be guessed in a loop.
        assert!(matches!(
            router.relay(Inbound::AppleSignIn { click }).first(),
            Some(Outbound::Error {
                code: IpcError::NotAllowed
            })
        ));
        assert!(router.take_apple_requests().is_empty());
        let status = router.apple_event(AppleEvent::Status {
            state: AppleState::SignedOut,
            reason: None,
        });
        let [
            Outbound::AppleStatus {
                click: Some(click), ..
            },
        ] = status.as_slice()
        else {
            panic!("a new value");
        };
        let click = *click;
        assert!(router.relay(Inbound::AppleSignIn { click }).is_empty());
        assert_eq!(router.take_apple_requests(), [AppleRequest::SignIn]);
        assert!(
            refused(
                &router.relay(Inbound::AppleSignIn { click }),
                IpcError::NotAllowed
            ),
            "one shot; the attempt under way ends with its own status"
        );
        // Other states carry no value.
        let status = router.apple_event(AppleEvent::Status {
            state: AppleState::Connected,
            reason: None,
        });
        assert!(matches!(
            status.as_slice(),
            [Outbound::AppleStatus { click: None, .. }]
        ));
    }

    #[test]
    fn search_runs_only_when_connected_and_fills_the_allowlist() {
        let (mut router, _) = router();
        assert!(
            router
                .relay_with_id(
                    4,
                    Inbound::AppleSearch {
                        query: "song".into()
                    }
                )
                .is_empty()
        );
        assert_eq!(
            router.take_apple_requests(),
            [AppleRequest::Search {
                query_id: 4,
                query: "song".into()
            }]
        );
        let mut tracks: Vec<TrackMeta> = (0..30).map(|n| apple(&n.to_string(), "t")).collect();
        tracks.insert(0, local(1));
        let results = search_results(&mut router, 4, tracks);
        let [
            Outbound::AppleSearchResults {
                query_id: 4,
                tracks,
            },
        ] = results.as_slice()
        else {
            panic!("{results:?}");
        };
        assert_eq!(tracks.len(), MAX_APPLE_RESULTS);
        assert!(
            tracks
                .iter()
                .all(|t| matches!(t.identity, TrackIdentity::Catalog(_)))
        );
        assert!(
            router
                .allowed_apple_track(&apple("0", "t").identity)
                .is_some()
        );
        // S5 contract: a failed search answers with `appleSearchFailed` and the id of the search it answers.
        ask_search(&mut router, 5);
        let out = router.apple_event(AppleEvent::SearchFailed {
            query_id: 5,
            busy: true,
        });
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleSearchFailed {
                    query_id: 5,
                    code: AppleSearchFailure::AppleBusy
                }]
            ),
            "{out:?}"
        );
        ask_search(&mut router, 6);
        let out = router.apple_event(AppleEvent::SearchFailed {
            query_id: 6,
            busy: false,
        });
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleSearchFailed {
                    query_id: 6,
                    code: AppleSearchFailure::AppleUnavailable
                }]
            ),
            "{out:?}"
        );
        router.apple_event(AppleEvent::Status {
            state: AppleState::Recovering,
            reason: None,
        });
        let out = router.relay_with_id(
            7,
            Inbound::AppleSearch {
                query: "song".into(),
            },
        );
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleSearchFailed {
                    query_id: 7,
                    code: AppleSearchFailure::AppleUnavailable
                }]
            ),
            "{out:?}"
        );
        // A query over the bound stays a plain error.
        assert!(refused(
            &router.relay_with_id(
                8,
                Inbound::AppleSearch {
                    query: "x".repeat(MAX_QUERY_BYTES + 1)
                }
            ),
            IpcError::Bounds
        ));
        assert!(router.take_apple_requests().is_empty());
    }

    const COVER: &str = "/art/0123456789abcdef0123456789abcdef.jpg";

    fn cover(router: &mut Router, query_id: u32, id: &str, path: &str) -> Vec<Outbound> {
        router.apple_event(AppleEvent::SearchArt {
            query_id,
            id: CatalogId::new(id).unwrap(),
            path: path.to_owned(),
        })
    }

    #[test]
    fn a_cover_goes_to_the_page_only_for_a_listed_search_and_track_and_only_once() {
        let (mut router, _) = router();
        // Nothing is listed yet: a cover for a search nobody answered is dropped.
        assert!(cover(&mut router, 4, "10", COVER).is_empty());
        search_results(&mut router, 4, vec![apple("10", "t"), apple("11", "u")]);
        let out = cover(&mut router, 4, "10", COVER);
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleSearchArt { query_id: 4, id, art_url }] if id == "10" && art_url == COVER
            ),
            "{out:?}"
        );
        // The same cover again, a track the search did not return and another search: all dropped.
        assert!(cover(&mut router, 4, "10", COVER).is_empty(), "once");
        assert!(
            cover(&mut router, 4, "99", COVER).is_empty(),
            "not a result"
        );
        assert!(
            cover(&mut router, 5, "11", COVER).is_empty(),
            "not that search"
        );
        // The other track of the search still gets its cover.
        assert_eq!(cover(&mut router, 4, "11", COVER).len(), 1);
    }

    #[test]
    fn a_cover_must_be_a_local_art_path_and_a_refused_one_does_not_use_up_the_track() {
        let (mut router, _) = router();
        search_results(&mut router, 4, vec![apple("10", "t")]);
        for bad in [
            "https://is1-ssl.mzstatic.com/image/a.jpg",
            "//is1-ssl.mzstatic.com/image/a.jpg",
            "http://localhost/art/0123456789abcdef0123456789abcdef.jpg",
            "banana://localhost/art/0123456789abcdef0123456789abcdef.jpg",
            "/art/0123456789ABCDEF0123456789abcdef.jpg",
            "/art/0123456789abcdef0123456789abcdef.gif",
            "/art/0123456789abcdef.jpg",
            "/art/../0123456789abcdef0123456789abcdef.jpg",
            "/art/0123456789abcdef0123456789abcdef.jpg?x=1",
            "/art/0123456789abcdef0123456789abcdef.jpg ",
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "",
        ] {
            assert!(cover(&mut router, 4, "10", bad).is_empty(), "{bad}");
        }
        // The track is still waiting for a good one.
        assert_eq!(
            cover(
                &mut router,
                4,
                "10",
                "/art/0123456789abcdef0123456789abcdef.png"
            )
            .len(),
            1
        );
    }

    #[test]
    fn covers_are_kept_for_the_latest_searches_only_and_a_new_answer_replaces_its_search() {
        let (mut router, _) = router();
        for query_id in 1..=SEARCH_ART_QUERIES as u32 {
            search_results(&mut router, query_id, vec![apple("10", "t")]);
        }
        // One more search pushes out the oldest one.
        let newest = SEARCH_ART_QUERIES as u32 + 1;
        search_results(&mut router, newest, vec![apple("10", "t")]);
        assert!(
            cover(&mut router, 1, "10", COVER).is_empty(),
            "the oldest search"
        );
        assert_eq!(cover(&mut router, 2, "10", COVER).len(), 1);
        assert_eq!(cover(&mut router, newest, "10", COVER).len(), 1);
        assert!(router.apple.search_art.len() <= SEARCH_ART_QUERIES);
        // An answer for a search id that is listed replaces it, so its covers are asked for again.
        search_results(&mut router, 3, vec![apple("20", "t")]);
        assert!(
            cover(&mut router, 3, "10", COVER).is_empty(),
            "the old answer is gone"
        );
        assert_eq!(cover(&mut router, 3, "20", COVER).len(), 1);
    }

    #[test]
    fn a_search_answer_keeps_at_most_the_allowed_results_for_covers() {
        let (mut router, _) = router();
        let mut tracks: Vec<TrackMeta> = (0..40).map(|n| apple(&n.to_string(), "t")).collect();
        tracks.insert(0, local(1));
        search_results(&mut router, 4, tracks);
        let waiting = router
            .apple
            .search_art
            .iter()
            .find(|(known, _)| *known == 4)
            .map(|(_, ids)| ids.len());
        assert_eq!(waiting, Some(MAX_APPLE_RESULTS));
        // Result number 26 was cut from the answer, so it gets no cover either.
        assert!(cover(&mut router, 4, "30", COVER).is_empty());
        assert_eq!(cover(&mut router, 4, "24", COVER).len(), 1);
    }

    #[test]
    fn covers_stop_when_the_route_is_off_and_after_a_sign_out_or_another_account() {
        let (mut router, _) = router();
        search_results(&mut router, 4, vec![apple("10", "t"), apple("11", "u")]);
        router.relay(Inbound::AppleSignOut);
        assert!(
            cover(&mut router, 4, "10", COVER).is_empty(),
            "a sign out forgets the searches"
        );
        let mut off = Router::new(HostMode::Demo);
        assert!(!off.apple_enabled());
        assert!(cover(&mut off, 4, "10", COVER).is_empty());
    }

    // ---------- artist pages ----------

    fn cid(id: &str) -> CatalogId {
        CatalogId::new(id).unwrap()
    }

    /// One unnamed credited artist.
    fn credit(id: &str) -> Vec<AppleArtistCredit> {
        vec![AppleArtistCredit {
            id: cid(id),
            name: None,
        }]
    }

    fn named(id: &str, name: &str) -> AppleArtistCredit {
        AppleArtistCredit {
            id: cid(id),
            name: Some(PlainText::sanitize(name)),
        }
    }

    fn album(id: &str) -> AppleAlbum {
        AppleAlbum {
            id: cid(id),
            name: PlainText::sanitize("Album"),
            year: Some(2020),
            released: None,
            track_count: Some(10),
        }
    }

    fn artist_page(
        router: &mut Router,
        request: u32,
        songs: Vec<TrackMeta>,
        albums: Vec<AppleAlbum>,
    ) -> Vec<Outbound> {
        ask_artist(router, request, "5765");
        router.apple_event(AppleEvent::ArtistPage {
            latest: None,
            similar: Vec::new(),
            years: Vec::new(),
            request,
            artist: cid("5765"),
            name: PlainText::sanitize("Band"),
            songs,
            albums,
        })
    }

    /// The page asks for an artist the router knows: the request is live until an answer settles it.
    fn ask_artist(router: &mut Router, request: u32, artist: &str) {
        router.allow_apple_artist(cid(artist));
        let out = open_artist(router, request, artist);
        assert!(out.is_empty(), "{out:?}");
        router.take_apple_requests();
    }

    fn not_listed(out: &[Outbound], request: u32) -> bool {
        matches!(
            out,
            [Outbound::AppleArtistFailed { request: r, code: AppleArtistFailure::NotListed }] if *r == request
        )
    }

    fn open_artist(router: &mut Router, id: u32, artist: &str) -> Vec<Outbound> {
        router.relay_with_id(
            id,
            Inbound::AppleArtist {
                artist: cid(artist),
            },
        )
    }

    fn picture(
        router: &mut Router,
        request: u32,
        kind: ArtistArtKind,
        id: &str,
        path: &str,
    ) -> Vec<Outbound> {
        router.apple_event(AppleEvent::ArtistArt {
            request,
            kind,
            id: cid(id),
            path: path.to_owned(),
        })
    }

    #[test]
    fn the_page_may_open_only_artists_the_router_handed_out_and_only_while_connected() {
        let (mut router, _) = router();
        // Nobody has named this artist yet: the request ends at once with its own code.
        assert!(not_listed(&open_artist(&mut router, 3, "5765"), 3));
        assert!(router.take_apple_requests().is_empty());
        // The artist of a song the router knows is named by a `TrackArtists` event.
        found(&mut router, &[apple("100", "Song")]);
        let out = router.apple_event(AppleEvent::TrackArtists(vec![
            (cid("100"), credit("5765")),
            (cid("999"), credit("777")),
        ]));
        let [Outbound::AppleTrackArtists { tracks }] = out.as_slice() else {
            panic!("{out:?}");
        };
        assert_eq!(
            tracks.len(),
            1,
            "a song the router never handed out is not passed on"
        );
        assert_eq!(
            (tracks[0].id.as_str(), tracks[0].artist.as_str()),
            ("100", "5765")
        );
        assert!(not_listed(&open_artist(&mut router, 4, "777"), 4));
        assert!(open_artist(&mut router, 5, "5765").is_empty());
        assert_eq!(
            router.take_apple_requests(),
            [AppleRequest::Artist {
                request: 5,
                artist: cid("5765")
            }]
        );
        // Not connected any more: a calm failure that names the request, and nothing is sent.
        router.apple_event(AppleEvent::Status {
            state: AppleState::Recovering,
            reason: None,
        });
        let out = open_artist(&mut router, 6, "5765");
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleArtistFailed {
                    request: 6,
                    code: AppleArtistFailure::AppleUnavailable
                }]
            ),
            "{out:?}"
        );
        assert!(router.take_apple_requests().is_empty());
        // Nothing at all to name: no message.
        assert!(
            router
                .apple_event(AppleEvent::TrackArtists(Vec::new()))
                .is_empty()
        );
        assert!(
            router
                .apple_event(AppleEvent::TrackArtists(vec![(cid("999"), credit("1"))]))
                .is_empty()
        );
    }

    #[test]
    fn every_credited_artist_of_a_song_is_passed_on_with_its_own_id_and_may_be_opened() {
        let (mut router, _) = router();
        found(&mut router, &[apple("100", "Revenant")]);
        let long = "x".repeat(banana_ipc::MAX_APPLE_CREDIT_NAME_BYTES + 1);
        let mut credits = vec![
            named("5765", "Loathe"),
            named("6001", "NOWHERE2RUN"),
            named("5765", "Loathe again"),
            named("6002", &long),
        ];
        credits.extend((0..10).map(|n| named(&format!("{}", 7000 + n), "Guest")));
        let out = router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credits)]));
        let [Outbound::AppleTrackArtists { tracks }] = out.as_slice() else {
            panic!("{out:?}");
        };
        let t = &tracks[0];
        // The first stays first; the second keeps its own id; a repeat counts once; an over-long name is dropped, not the
        // artist; and the list is capped.
        assert_eq!(t.artist.as_str(), "5765");
        assert_eq!(t.artists.len(), banana_ipc::MAX_APPLE_SONG_ARTISTS);
        assert_eq!(
            t.artists
                .iter()
                .take(3)
                .map(|a| (a.id.as_str(), a.name.as_ref().map(PlainText::as_str)))
                .collect::<Vec<_>>(),
            [
                ("5765", Some("Loathe")),
                ("6001", Some("NOWHERE2RUN")),
                ("6002", None)
            ]
        );
        // The second artist may be opened as its own page, as may every credit passed on; one past the cap may not.
        for (n, id) in [(1, "6001"), (2, "5765"), (3, "6002"), (4, "7002")] {
            assert!(!not_listed(&open_artist(&mut router, n, id), n), "{id}");
        }
        assert!(not_listed(&open_artist(&mut router, 5, "7003"), 5));
        // A song with no credits at all names nothing.
        assert!(
            router
                .apple_event(AppleEvent::TrackArtists(vec![(cid("100"), Vec::new())]))
                .is_empty()
        );
    }

    const SHOWN: &str = "/art/0123456789abcdef0123456789abcdef.jpg";
    const LARGE: &str = "/art/fedcba9876543210fedcba9876543210.jpg";

    fn ask_hires(router: &mut Router, id: u32, path: &str) -> Vec<Outbound> {
        router.relay_with_id(
            id,
            Inbound::AppleHiResArt {
                art_url: path.to_owned(),
            },
        )
    }

    fn hires_done(router: &mut Router, request: u32, path: &str, hires: &str) -> Vec<Outbound> {
        router.apple_event(AppleEvent::HiResArt {
            request,
            path: path.to_owned(),
            hires_path: hires.to_owned(),
        })
    }

    #[test]
    fn a_large_cover_is_asked_for_by_its_shown_path_and_answered_once_for_that_request() {
        let (mut router, _) = router();
        assert!(ask_hires(&mut router, 3, SHOWN).is_empty());
        assert_eq!(
            router.take_apple_requests(),
            [AppleRequest::HiResArt {
                request: 3,
                path: SHOWN.into()
            }]
        );
        // An answer for another request, or for another path, is not passed on and leaves the request waiting.
        assert!(hires_done(&mut router, 4, SHOWN, LARGE).is_empty());
        assert!(hires_done(&mut router, 3, LARGE, LARGE).is_empty());
        let out = hires_done(&mut router, 3, SHOWN, LARGE);
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleHiResArt { request: 3, art_url, hires_url }]
                    if art_url == SHOWN && hires_url == LARGE
            ),
            "{out:?}"
        );
        // Answered once: a second answer for the same request is dropped.
        assert!(hires_done(&mut router, 3, SHOWN, LARGE).is_empty());
        // A worker answer that is not a local art path is never handed to the page.
        assert!(ask_hires(&mut router, 5, SHOWN).is_empty());
        router.take_apple_requests();
        assert!(
            hires_done(
                &mut router,
                5,
                SHOWN,
                "https://is1-ssl.mzstatic.com/image/thumb/a/b/10000x10000-999.jpg"
            )
            .is_empty()
        );
        assert!(hires_done(&mut router, 5, SHOWN, LARGE).is_empty());
        // A failure ends the request quietly: the page keeps its thumbnail, and a late answer is dropped.
        assert!(ask_hires(&mut router, 6, SHOWN).is_empty());
        router.take_apple_requests();
        assert!(
            router
                .apple_event(AppleEvent::HiResArtFailed { request: 6 })
                .is_empty()
        );
        assert!(hires_done(&mut router, 6, SHOWN, LARGE).is_empty());
    }

    #[test]
    fn large_cover_requests_need_a_connection_a_local_path_and_stay_bounded() {
        let (mut router, _) = router();
        // Not a path the host issues: nothing is sent and nothing waits.
        for bad in [
            "https://is1-ssl.mzstatic.com/image/thumb/a/b/300x300bb.jpg",
            "/art/0123456789ABCDEF0123456789ABCDEF.jpg",
            "/art/../x.jpg",
        ] {
            assert!(ask_hires(&mut router, 1, bad).is_empty());
        }
        assert!(router.take_apple_requests().is_empty());
        // Only the newest requests wait: the oldest ones are forgotten and their late answers are dropped.
        for id in 10..10 + APPLE_HIRES_REQUESTS as u32 + 2 {
            assert!(ask_hires(&mut router, id, SHOWN).is_empty());
        }
        assert_eq!(router.take_apple_requests().len(), APPLE_HIRES_REQUESTS + 2);
        assert!(hires_done(&mut router, 10, SHOWN, LARGE).is_empty());
        assert!(hires_done(&mut router, 11, SHOWN, LARGE).is_empty());
        assert_eq!(hires_done(&mut router, 12, SHOWN, LARGE).len(), 1);
        // Signing out forgets every waiting request: a late answer for the old account is not passed on.
        assert!(ask_hires(&mut router, 30, SHOWN).is_empty());
        router.relay_with_id(31, Inbound::AppleSignOut);
        router.take_apple_requests();
        assert!(hires_done(&mut router, 30, SHOWN, LARGE).is_empty());
        // Not connected: nothing is asked.
        router.apple_event(AppleEvent::Status {
            state: AppleState::Recovering,
            reason: None,
        });
        assert!(ask_hires(&mut router, 32, SHOWN).is_empty());
        assert!(router.take_apple_requests().is_empty());
    }

    #[test]
    fn many_songs_with_long_credits_are_split_so_every_message_fits_a_frame() {
        let (mut router, _) = router();
        let songs: Vec<TrackMeta> = (0..MAX_APPLE_RESULTS)
            .map(|n| apple(&format!("{}", 100 + n), "Song"))
            .collect();
        found(&mut router, &songs);
        // The worst case: the longest ids and names that need the most escaping.
        let name = "\"".repeat(banana_ipc::MAX_APPLE_CREDIT_NAME_BYTES);
        let pairs: Vec<(CatalogId, Vec<AppleArtistCredit>)> = (0..MAX_APPLE_RESULTS)
            .map(|n| {
                let credits = (0..banana_ipc::MAX_APPLE_SONG_ARTISTS)
                    .map(|k| named(&format!("{}{:0>120}", k, n), &name))
                    .collect();
                (cid(&format!("{}", 100 + n)), credits)
            })
            .collect();
        let out = router.apple_event(AppleEvent::TrackArtists(pairs));
        assert_eq!(
            out.len(),
            MAX_APPLE_RESULTS.div_ceil(TRACK_ARTISTS_PER_MESSAGE)
        );
        let mut total = 0;
        for message in &out {
            let Outbound::AppleTrackArtists { tracks } = message else {
                panic!("{message:?}");
            };
            total += tracks.len();
            assert!(tracks.len() <= TRACK_ARTISTS_PER_MESSAGE);
            assert!(banana_ipc::encode(message).expect("encodes").len() <= MAX_FRAME_BYTES);
        }
        assert_eq!(total, MAX_APPLE_RESULTS);
    }

    #[test]
    fn an_artist_page_fills_the_allowlist_and_is_capped() {
        let (mut router, _) = router();
        let mut songs: Vec<TrackMeta> = (0..40)
            .map(|n| apple(&format!("{}", 100 + n), "t"))
            .collect();
        songs.insert(0, local(1));
        let albums: Vec<AppleAlbum> = (0..40).map(|n| album(&format!("{}", 500 + n))).collect();
        let out = artist_page(&mut router, 5, songs, albums);
        let [
            Outbound::AppleArtistPage {
                request: 5,
                artist,
                name,
                songs,
                albums,
                ..
            },
        ] = out.as_slice()
        else {
            panic!("{out:?}");
        };
        assert_eq!((artist.as_str(), name.as_str()), ("5765", "Band"));
        assert_eq!(songs.len(), MAX_APPLE_ARTIST_SONGS);
        assert_eq!(albums.len(), MAX_APPLE_ARTIST_ALBUMS);
        assert!(
            songs
                .iter()
                .all(|t| matches!(t.identity, TrackIdentity::Catalog(_)))
        );
        // The songs may be queued now, and the artist may be opened again (a retry or a later visit).
        assert!(
            router
                .allowed_apple_track(&apple("100", "t").identity)
                .is_some()
        );
        assert!(
            router
                .allowed_apple_track(&apple("119", "t").identity)
                .is_some()
        );
        assert!(
            router
                .allowed_apple_track(&apple("120", "t").identity)
                .is_none(),
            "cut from the page"
        );
        assert!(open_artist(&mut router, 6, "5765").is_empty());
        assert_eq!(router.take_apple_requests().len(), 1);
    }

    fn similar(id: &str) -> AppleSimilarArtist {
        AppleSimilarArtist {
            id: cid(id),
            name: PlainText::sanitize("Similar"),
        }
    }

    #[test]
    fn similar_artists_join_the_artists_the_page_may_open_and_are_capped_and_cleaned() {
        let (mut router, _) = router();
        ask_artist(&mut router, 5, "5765");
        let mut named: Vec<AppleSimilarArtist> =
            vec![similar("5765"), similar("800"), similar("800")];
        named.extend((0..30).map(|n| similar(&format!("{}", 900 + n))));
        let out = router.apple_event(AppleEvent::ArtistPage {
            request: 5,
            artist: cid("5765"),
            name: PlainText::sanitize("Band"),
            songs: vec![apple("100", "t")],
            albums: vec![album("500")],
            latest: Some(Box::new(album("500"))),
            similar: named,
            years: vec![
                AppleSongYear {
                    id: cid("100"),
                    year: 2018,
                },
                AppleSongYear {
                    id: cid("100"),
                    year: 1999,
                },
                AppleSongYear {
                    id: cid("777"),
                    year: 2001,
                },
            ],
        });
        let [
            Outbound::AppleArtistPage {
                similar,
                years,
                latest,
                ..
            },
        ] = out.as_slice()
        else {
            panic!("{out:?}");
        };
        assert_eq!(similar.len(), MAX_APPLE_ARTIST_SIMILAR);
        let ids: Vec<_> = similar.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(
            &ids[..3],
            ["800", "900", "901"],
            "not itself, and not twice"
        );
        assert_eq!(latest.as_ref().map(|a| a.id.as_str()), Some("500"));
        let years: Vec<_> = years.iter().map(|y| (y.id.as_str(), y.year)).collect();
        assert_eq!(years, [("100", 2018)], "one year, for a song the page has");
        // Each similar artist may be opened now; one cut from the page may not.
        assert!(open_artist(&mut router, 6, "800").is_empty());
        assert_eq!(router.take_apple_requests().len(), 1);
        assert!(not_listed(&open_artist(&mut router, 7, "930"), 7));
        // Their pictures go out once each, and only for the kind and page that named them.
        assert!(
            picture(&mut router, 5, ArtistArtKind::Artist, "800", COVER).is_empty(),
            "a similar artist is not the page's artist"
        );
        assert_eq!(
            picture(&mut router, 5, ArtistArtKind::Similar, "800", COVER).len(),
            1
        );
        assert!(picture(&mut router, 5, ArtistArtKind::Similar, "800", COVER).is_empty());
        assert!(picture(&mut router, 5, ArtistArtKind::Similar, "930", COVER).is_empty());
        assert!(picture(&mut router, 6, ArtistArtKind::Similar, "900", COVER).is_empty());
        // The latest release has its own picture, once, even when it is also one of the albums.
        assert_eq!(
            picture(&mut router, 5, ArtistArtKind::Album, "500", COVER).len(),
            1
        );
        assert!(picture(&mut router, 5, ArtistArtKind::Album, "500", COVER).is_empty());
    }

    #[test]
    fn the_latest_release_may_have_a_picture_when_it_is_not_one_of_the_albums() {
        let (mut router, _) = router();
        ask_artist(&mut router, 5, "5765");
        router.apple_event(AppleEvent::ArtistPage {
            request: 5,
            artist: cid("5765"),
            name: PlainText::sanitize("Band"),
            songs: Vec::new(),
            albums: vec![album("500")],
            latest: Some(Box::new(album("600"))),
            similar: Vec::new(),
            years: Vec::new(),
        });
        assert_eq!(
            picture(&mut router, 5, ArtistArtKind::Album, "600", COVER).len(),
            1
        );
        assert!(picture(&mut router, 5, ArtistArtKind::Album, "601", COVER).is_empty());
    }

    #[test]
    fn similar_artists_are_forgotten_with_the_account() {
        let (mut router, _) = router();
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(None)));
        ask_artist(&mut router, 5, "5765");
        router.apple_event(AppleEvent::ArtistPage {
            request: 5,
            artist: cid("5765"),
            name: PlainText::sanitize("Band"),
            songs: Vec::new(),
            albums: Vec::new(),
            latest: None,
            similar: vec![similar("800")],
            years: Vec::new(),
        });
        assert!(open_artist(&mut router, 6, "800").is_empty());
        router.take_apple_requests();
        router.apple_event(AppleEvent::Account(AppleAccount::SignedOut));
        router.apple_event(AppleEvent::Status {
            state: AppleState::Connected,
            reason: None,
        });
        assert!(not_listed(&open_artist(&mut router, 7, "800"), 7));
    }

    /// A page at every in-bounds count, with `quotes` quote characters in each text (each one escaped to two bytes).
    fn heavy_page(request: u32, quotes: usize) -> AppleEvent {
        let text = "\"".repeat(quotes);
        let track = |n: usize| TrackMeta {
            identity: TrackIdentity::Catalog(cid(&format!("{}", 100 + n))),
            library_id: None,
            title: PlainText::sanitize(&text),
            artist: PlainText::sanitize(&text),
            album: Some(PlainText::sanitize(&text)),
            duration_ms: Some(200_000),
        };
        let album_of = |n: usize| AppleAlbum {
            id: cid(&format!("{}", 500 + n)),
            name: PlainText::sanitize(&text),
            year: Some(2020),
            released: Some("2020-01-02".to_owned()),
            track_count: Some(10),
        };
        AppleEvent::ArtistPage {
            request,
            artist: cid("5765"),
            name: PlainText::sanitize(&text),
            songs: (0..MAX_APPLE_ARTIST_SONGS).map(track).collect(),
            albums: (0..MAX_APPLE_ARTIST_ALBUMS).map(album_of).collect(),
            latest: Some(Box::new(album_of(99))),
            similar: (0..MAX_APPLE_ARTIST_SIMILAR)
                .map(|n| AppleSimilarArtist {
                    id: cid(&format!("{}", 800 + n)),
                    name: PlainText::sanitize(&text),
                })
                .collect(),
            years: (0..MAX_APPLE_ARTIST_SONGS)
                .map(|n| AppleSongYear {
                    id: cid(&format!("{}", 100 + n)),
                    year: 2018,
                })
                .collect(),
        }
    }

    fn page_size(page: &Outbound) -> usize {
        serde_json::to_vec(page).expect("encodes").len()
    }

    #[test]
    fn a_page_at_every_in_bounds_count_with_quote_heavy_text_is_cut_to_fit_one_frame() {
        // The optional parts push this one past the frame: it is the shape Sol measured (more than 65,536 bytes encoded).
        let whole = {
            let AppleEvent::ArtistPage {
                request,
                artist,
                name,
                songs,
                albums,
                latest,
                similar,
                years,
            } = heavy_page(5, 320)
            else {
                unreachable!()
            };
            Outbound::AppleArtistPage {
                request,
                artist,
                name,
                songs,
                albums,
                latest: latest.map(|a| *a),
                similar,
                years,
            }
        };
        assert!(
            page_size(&whole) > MAX_FRAME_BYTES,
            "the fixture is over the cap: {}",
            page_size(&whole)
        );
        let (mut router, _) = router();
        ask_artist(&mut router, 5, "5765");
        let out = router.apple_event(heavy_page(5, 320));
        let [
            page @ Outbound::AppleArtistPage {
                songs,
                albums,
                similar,
                years,
                ..
            },
        ] = out.as_slice()
        else {
            panic!("the page is not lost: {}", out.len());
        };
        // The real encode takes it.
        let frame = banana_ipc::encode(page).expect("one frame");
        assert!(frame.len() - 4 <= MAX_FRAME_BYTES);
        // The optional parts went first; the core is whole.
        assert_eq!(songs.len(), MAX_APPLE_ARTIST_SONGS);
        assert_eq!(albums.len(), MAX_APPLE_ARTIST_ALBUMS);
        assert!(similar.len() < MAX_APPLE_ARTIST_SIMILAR && years.is_empty());
        // What was cut is not allowed, and what was kept is.
        assert!(open_artist(&mut router, 6, "800").is_empty() == !similar.is_empty());
        router.take_apple_requests();
        let last_similar = format!("{}", 800 + MAX_APPLE_ARTIST_SIMILAR - 1);
        assert!(not_listed(&open_artist(&mut router, 7, &last_similar), 7));
        assert_eq!(
            picture(&mut router, 5, ArtistArtKind::Similar, &last_similar, COVER).len(),
            0,
            "a cut artist has no picture"
        );
    }

    #[test]
    fn a_page_of_the_longest_texts_loses_songs_before_it_loses_the_frame_and_never_silently() {
        // Every text at its 1,024 byte bound, all quotes: the core alone is over one frame.
        let (mut router, _) = router();
        ask_artist(&mut router, 5, "5765");
        let out = router.apple_event(heavy_page(5, 1024));
        let [
            page @ Outbound::AppleArtistPage {
                songs,
                latest,
                similar,
                years,
                ..
            },
        ] = out.as_slice()
        else {
            panic!("a page, not a silent drop: {}", out.len());
        };
        assert!(banana_ipc::encode(page).is_ok());
        assert!(songs.len() < MAX_APPLE_ARTIST_SONGS);
        assert!(latest.is_none() && similar.is_empty() && years.is_empty());
        // The songs that were cut are not allowed, the ones kept are.
        let kept = songs.len();
        assert!(
            router
                .allowed_apple_track(&apple(&format!("{}", 100 + kept - 1), "t").identity)
                .is_some()
        );
        assert!(
            router
                .allowed_apple_track(&apple(&format!("{}", 100 + kept), "t").identity)
                .is_none()
        );
    }

    #[test]
    fn a_page_that_cannot_be_made_to_fit_ends_its_request_with_a_failure_that_names_it() {
        let (mut router, _) = router();
        router.apple.page_cap = Some(40);
        ask_artist(&mut router, 5, "5765");
        let out = router.apple_event(heavy_page(5, 10));
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleArtistFailed {
                    request: 5,
                    code: AppleArtistFailure::AppleUnavailable
                }]
            ),
            "{out:?}"
        );
        // Nothing of it was allowed, and its request is over.
        assert!(
            router
                .allowed_apple_track(&apple("100", "t").identity)
                .is_none()
        );
        assert!(picture(&mut router, 5, ArtistArtKind::Artist, "5765", COVER).is_empty());
        assert!(
            router.apple_event(heavy_page(5, 10)).is_empty(),
            "the request settles once"
        );
    }

    #[test]
    fn a_picture_goes_to_the_page_only_for_a_listed_page_and_item_and_only_once() {
        let (mut router, _) = router();
        assert!(
            picture(&mut router, 5, ArtistArtKind::Artist, "5765", COVER).is_empty(),
            "no page yet"
        );
        artist_page(&mut router, 5, vec![apple("100", "t")], vec![album("500")]);
        for (kind, id) in [
            (ArtistArtKind::Artist, "5765"),
            (ArtistArtKind::Album, "500"),
            (ArtistArtKind::Song, "100"),
        ] {
            let out = picture(&mut router, 5, kind, id, COVER);
            assert!(
                matches!(out.as_slice(), [Outbound::AppleArtistArt { request: 5, kind: k, id: i, art_url }] if *k == kind && i.as_str() == id && art_url == COVER),
                "{kind:?} {id}: {out:?}"
            );
            assert!(
                picture(&mut router, 5, kind, id, COVER).is_empty(),
                "{kind:?} once"
            );
        }
        // Another page, another kind for the same id, and an id the page did not name.
        artist_page(&mut router, 6, vec![apple("100", "t")], vec![album("500")]);
        assert!(
            picture(&mut router, 7, ArtistArtKind::Album, "500", COVER).is_empty(),
            "another page"
        );
        assert!(
            picture(&mut router, 6, ArtistArtKind::Song, "500", COVER).is_empty(),
            "wrong kind"
        );
        assert!(
            picture(&mut router, 6, ArtistArtKind::Album, "501", COVER).is_empty(),
            "not on the page"
        );
        assert_eq!(
            picture(&mut router, 6, ArtistArtKind::Album, "500", COVER).len(),
            1
        );
    }

    #[test]
    fn a_picture_must_be_a_local_art_path_and_a_refused_one_does_not_use_up_its_picture() {
        let (mut router, _) = router();
        artist_page(&mut router, 5, vec![apple("100", "t")], Vec::new());
        for bad in [
            "https://is1-ssl.mzstatic.com/image/a.jpg",
            "//is1-ssl.mzstatic.com/image/a.jpg",
            "http://localhost/art/0123456789abcdef0123456789abcdef.jpg",
            "banana://localhost/art/0123456789abcdef0123456789abcdef.jpg",
            "/art/0123456789ABCDEF0123456789abcdef.jpg",
            "/art/0123456789abcdef0123456789abcdef.gif",
            "/art/0123456789abcdef.jpg",
            "/art/../0123456789abcdef0123456789abcdef.jpg",
            "/art/0123456789abcdef0123456789abcdef.jpg?x=1",
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "",
        ] {
            assert!(
                picture(&mut router, 5, ArtistArtKind::Song, "100", bad).is_empty(),
                "{bad}"
            );
        }
        assert_eq!(
            picture(&mut router, 5, ArtistArtKind::Song, "100", COVER).len(),
            1
        );
    }

    #[test]
    fn pictures_are_kept_for_the_latest_pages_only_and_a_new_answer_replaces_its_request() {
        let (mut router, _) = router();
        for request in 1..=ARTIST_ART_PAGES as u32 + 1 {
            artist_page(&mut router, request, vec![apple("100", "t")], Vec::new());
        }
        assert!(
            picture(&mut router, 1, ArtistArtKind::Artist, "5765", COVER).is_empty(),
            "the oldest page"
        );
        assert_eq!(
            picture(&mut router, 2, ArtistArtKind::Artist, "5765", COVER).len(),
            1
        );
        assert!(router.apple.artist_art.len() <= ARTIST_ART_PAGES);
        // The same request answered again lists its pictures again.
        artist_page(&mut router, 3, vec![apple("101", "u")], Vec::new());
        assert!(
            picture(&mut router, 3, ArtistArtKind::Song, "100", COVER).is_empty(),
            "the old answer is gone"
        );
        assert_eq!(
            picture(&mut router, 3, ArtistArtKind::Song, "101", COVER).len(),
            1
        );
    }

    #[test]
    fn a_failed_artist_page_names_its_request() {
        let (mut router, _) = router();
        for (failure, code) in [
            (AppleArtistFailure::AppleBusy, AppleArtistFailure::AppleBusy),
            (AppleArtistFailure::NotFound, AppleArtistFailure::NotFound),
            (
                AppleArtistFailure::AppleUnavailable,
                AppleArtistFailure::AppleUnavailable,
            ),
        ] {
            ask_artist(&mut router, 9, "5765");
            let out = router.apple_event(AppleEvent::ArtistFailed {
                request: 9,
                failure,
            });
            assert!(
                matches!(out.as_slice(), [Outbound::AppleArtistFailed { request: 9, code: c }] if *c == code),
                "{out:?}"
            );
            // The request is over: the same answer again, or one for a request nobody made, is dropped.
            assert!(
                router
                    .apple_event(AppleEvent::ArtistFailed {
                        request: 9,
                        failure
                    })
                    .is_empty()
            );
        }
        assert!(
            router
                .apple_event(AppleEvent::ArtistFailed {
                    request: 77,
                    failure: AppleArtistFailure::NotFound
                })
                .is_empty()
        );
    }

    #[test]
    fn artists_are_remembered_up_to_a_cap_and_forgotten_with_the_account() {
        let (mut router, _) = router();
        found(&mut router, &[apple("100", "t")]);
        let many: Vec<(CatalogId, Vec<AppleArtistCredit>)> = (0..APPLE_ARTIST_CAP as u32 + 10)
            .map(|n| (cid("100"), credit(&format!("{}", 10_000 + n))))
            .collect();
        for chunk in many.chunks(MAX_APPLE_RESULTS) {
            router.apple_event(AppleEvent::TrackArtists(chunk.to_vec()));
        }
        assert_eq!(router.apple.artists.len(), APPLE_ARTIST_CAP);
        assert!(
            not_listed(&open_artist(&mut router, 1, "10000"), 1),
            "the oldest is forgotten, and the page is told so"
        );
        let newest = format!("{}", 10_000 + APPLE_ARTIST_CAP as u32 + 9);
        assert!(open_artist(&mut router, 2, &newest).is_empty());
        // Sign out wipes the artists and the waiting pictures.
        artist_page(&mut router, 7, vec![apple("100", "t")], Vec::new());
        router.relay(Inbound::AppleSignOut);
        assert!(router.apple.artists.is_empty() && router.apple.artist_art.is_empty());
        assert!(picture(&mut router, 7, ArtistArtKind::Artist, "5765", COVER).is_empty());
    }

    #[test]
    fn an_artist_page_nobody_asked_for_changes_nothing() {
        let (mut router, _) = router();
        let out = router.apple_event(AppleEvent::ArtistPage {
            latest: None,
            similar: Vec::new(),
            years: Vec::new(),
            request: 5,
            artist: cid("5765"),
            name: PlainText::sanitize("Band"),
            songs: vec![apple("100", "t")],
            albums: vec![album("500")],
        });
        assert!(out.is_empty(), "{out:?}");
        assert!(router.apple.artists.is_empty());
        assert!(
            router
                .allowed_apple_track(&apple("100", "t").identity)
                .is_none()
        );
        assert!(picture(&mut router, 5, ArtistArtKind::Artist, "5765", COVER).is_empty());
        // A request settles once: its page is taken, and a second answer for it is dropped.
        let out = artist_page(&mut router, 6, vec![apple("100", "t")], Vec::new());
        assert_eq!(out.len(), 1);
        let out = router.apple_event(AppleEvent::ArtistPage {
            latest: None,
            similar: Vec::new(),
            years: Vec::new(),
            request: 6,
            artist: cid("5765"),
            name: PlainText::sanitize("Band"),
            songs: vec![apple("101", "u")],
            albums: Vec::new(),
        });
        assert!(out.is_empty(), "{out:?}");
        assert!(
            router
                .allowed_apple_track(&apple("101", "u").identity)
                .is_none()
        );
    }

    #[test]
    fn a_page_in_flight_at_sign_out_is_dropped_and_cannot_refill_the_allowlist() {
        let (mut router, _) = router();
        ask_artist(&mut router, 5, "5765");
        ask_artist(&mut router, 6, "5766");
        // The page signs out: each waiting request ends with a calm failure that names it.
        let out = router.relay(Inbound::AppleSignOut);
        let failed: Vec<(u32, AppleArtistFailure)> = out
            .iter()
            .filter_map(|m| match m {
                Outbound::AppleArtistFailed { request, code } => Some((*request, *code)),
                _ => None,
            })
            .collect();
        assert_eq!(
            failed,
            [
                (5, AppleArtistFailure::AppleUnavailable),
                (6, AppleArtistFailure::AppleUnavailable)
            ]
        );
        // Their pages arrive late: nothing is accepted, and the artist cannot be opened after a reconnect.
        for request in [5, 6] {
            let out = router.apple_event(AppleEvent::ArtistPage {
                latest: None,
                similar: Vec::new(),
                years: Vec::new(),
                request,
                artist: cid("5765"),
                name: PlainText::sanitize("Band"),
                songs: vec![apple("100", "t")],
                albums: vec![album("500")],
            });
            assert!(out.is_empty(), "{out:?}");
        }
        assert!(
            router
                .apple_event(AppleEvent::ArtistFailed {
                    request: 5,
                    failure: AppleArtistFailure::NotFound
                })
                .is_empty()
        );
        router.apple_event(AppleEvent::Status {
            state: AppleState::Connected,
            reason: None,
        });
        assert!(not_listed(&open_artist(&mut router, 7, "5765"), 7));
        assert!(
            router
                .allowed_apple_track(&apple("100", "t").identity)
                .is_none()
        );
        assert!(picture(&mut router, 5, ArtistArtKind::Artist, "5765", COVER).is_empty());
    }

    #[test]
    fn another_account_ends_the_waiting_artist_requests_too() {
        let (mut router, _) = router();
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        ask_artist(&mut router, 5, "5765");
        // The same account again keeps the request.
        let out = router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        assert!(
            !out.iter()
                .any(|m| matches!(m, Outbound::AppleArtistFailed { .. }))
        );
        // Another account: the request ends, and its page is dropped when it comes.
        let out = router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "bb",
        ))));
        assert!(
            out.iter().any(|m| matches!(
                m,
                Outbound::AppleArtistFailed {
                    request: 5,
                    code: AppleArtistFailure::AppleUnavailable
                }
            )),
            "{out:?}"
        );
        let out = router.apple_event(AppleEvent::ArtistPage {
            latest: None,
            similar: Vec::new(),
            years: Vec::new(),
            request: 5,
            artist: cid("5765"),
            name: PlainText::sanitize("Band"),
            songs: Vec::new(),
            albums: Vec::new(),
        });
        assert!(out.is_empty(), "{out:?}");
        assert!(router.apple.artists.is_empty());
    }

    #[test]
    fn a_mix_request_needs_a_known_seed_and_artist_and_connected_apple() {
        let (mut router, _) = router();
        let out = router.relay_with_id(
            3,
            Inbound::AppleMix {
                seed: cid("100"),
                artist: cid("5765"),
            },
        );
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleMixFailed {
                    request: 3,
                    code: AppleMixFailure::NotListed
                }]
            ),
            "{out:?}"
        );
        assert!(router.take_apple_requests().is_empty());
        found(&mut router, &[apple("100", "Seed")]);
        router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credit("5765"))]));
        let out = router.relay_with_id(
            4,
            Inbound::AppleMix {
                seed: cid("100"),
                artist: cid("5765"),
            },
        );
        assert!(out.is_empty(), "{out:?}");
        assert_eq!(
            router.take_apple_requests(),
            [AppleRequest::Mix {
                request: 4,
                artist: cid("5765")
            }]
        );
        router.apple_event(AppleEvent::Status {
            state: AppleState::Recovering,
            reason: None,
        });
        let out = router.relay_with_id(
            5,
            Inbound::AppleMix {
                seed: cid("100"),
                artist: cid("5765"),
            },
        );
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleMixFailed {
                    request: 5,
                    code: AppleMixFailure::AppleUnavailable
                }]
            ),
            "{out:?}"
        );
        assert!(router.take_apple_requests().is_empty());
    }

    #[test]
    fn mix_ready_keeps_the_seed_first_drops_current_and_tail_and_allowlists_new_tracks() {
        let (mut router, _) = router();
        found(
            &mut router,
            &[
                apple("100", "Seed"),
                apple("200", "Current"),
                apple("300", "New"),
                apple("400", "Tail"),
            ],
        );
        router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credit("5765"))]));
        play_now(&mut router, apple("200", "Current"));
        command(
            &mut router,
            Command::AddToEnd {
                track: apple("400", "Tail"),
            },
        );
        router.take_apple_requests();
        let out = router.relay_with_id(
            9,
            Inbound::AppleMix {
                seed: cid("100"),
                artist: cid("5765"),
            },
        );
        assert!(out.is_empty(), "{out:?}");
        router.take_apple_requests();
        let out = router.apple_event(AppleEvent::MixReady {
            request: 9,
            tracks: vec![
                apple("100", "Seed"),
                apple("200", "Current"),
                apple("300", "New"),
                apple("400", "Tail"),
                apple("300", "New"),
            ],
        });
        let [Outbound::AppleMix { request, tracks }] = out.as_slice() else {
            panic!("{out:?}");
        };
        assert_eq!(*request, 9);
        let ids: Vec<&str> = tracks
            .iter()
            .map(|track| match &track.identity {
                TrackIdentity::Catalog(id) => id.as_str(),
                _ => panic!("not catalog"),
            })
            .collect();
        assert_eq!(
            ids,
            ["100", "300"],
            "seed first, queued current/tail dropped, duplicate dropped"
        );
        assert!(
            router
                .allowed_apple_track(&apple("300", "New").identity)
                .is_some()
        );
        // One answer settles the request; a later failure or repeated ready is dropped.
        assert!(
            router
                .apple_event(AppleEvent::MixFailed {
                    request: 9,
                    failure: AppleMixFailure::AppleBusy
                })
                .is_empty()
        );
        assert!(
            router
                .apple_event(AppleEvent::MixReady {
                    request: 9,
                    tracks: vec![apple("300", "New")]
                })
                .is_empty()
        );
    }

    #[test]
    fn an_account_change_ends_a_waiting_mix_request_and_a_late_answer_is_dropped() {
        let (mut router, _) = router();
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        found(&mut router, &[apple("100", "Seed")]);
        router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credit("5765"))]));
        assert!(
            router
                .relay_with_id(
                    11,
                    Inbound::AppleMix {
                        seed: cid("100"),
                        artist: cid("5765")
                    }
                )
                .is_empty()
        );
        router.take_apple_requests();
        let out = router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "bb",
        ))));
        assert!(
            out.iter().any(|message| matches!(
                message,
                Outbound::AppleMixFailed {
                    request: 11,
                    code: AppleMixFailure::AppleUnavailable
                }
            )),
            "{out:?}"
        );
        let late = router.apple_event(AppleEvent::MixReady {
            request: 11,
            tracks: vec![apple("300", "Late")],
        });
        assert!(late.is_empty(), "{late:?}");
        assert!(
            router
                .allowed_apple_track(&apple("300", "Late").identity)
                .is_none()
        );
    }

    #[test]
    fn a_page_of_another_artist_than_the_one_asked_for_is_not_an_answer() {
        let (mut router, _) = router();
        ask_artist(&mut router, 5, "5765");
        let out = router.apple_event(AppleEvent::ArtistPage {
            latest: None,
            similar: Vec::new(),
            years: Vec::new(),
            request: 5,
            artist: cid("9999"),
            name: PlainText::sanitize("Someone else"),
            songs: vec![apple("100", "t")],
            albums: vec![album("500")],
        });
        assert!(
            matches!(
                out.as_slice(),
                [Outbound::AppleArtistFailed {
                    request: 5,
                    code: AppleArtistFailure::NotFound
                }]
            ),
            "{out:?}"
        );
        assert!(!router.apple.artists.contains(&cid("9999")));
        assert!(
            router
                .allowed_apple_track(&apple("100", "t").identity)
                .is_none()
        );
        assert!(picture(&mut router, 5, ArtistArtKind::Artist, "9999", COVER).is_empty());
        assert!(picture(&mut router, 5, ArtistArtKind::Album, "500", COVER).is_empty());
    }

    #[test]
    fn a_search_in_flight_at_sign_out_cannot_name_songs_or_artists_to_the_next_account() {
        let (mut router, _) = router();
        ask_search(&mut router, 5);
        ask_search(&mut router, 6);
        // The page signs out: each waiting search ends with a calm failure that names it.
        let out = router.relay(Inbound::AppleSignOut);
        let failed: Vec<u32> = out
            .iter()
            .filter_map(|m| match m {
                Outbound::AppleSearchFailed {
                    query_id,
                    code: AppleSearchFailure::AppleUnavailable,
                } => Some(*query_id),
                _ => None,
            })
            .collect();
        assert_eq!(failed, [5, 6]);
        // The delayed results, their covers and their artist links arrive after the reconnect: nothing is accepted.
        router.apple_event(AppleEvent::Status {
            state: AppleState::Connected,
            reason: None,
        });
        let out = router.apple_event(AppleEvent::SearchResults {
            query_id: 5,
            tracks: vec![apple("100", "Old song")],
        });
        assert!(out.is_empty(), "{out:?}");
        assert!(
            router
                .allowed_apple_track(&apple("100", "Old song").identity)
                .is_none()
        );
        assert!(
            cover(&mut router, 5, "100", COVER).is_empty(),
            "no cover for a dropped search"
        );
        let out = router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credit("5765"))]));
        assert!(out.is_empty(), "{out:?}");
        assert!(not_listed(&open_artist(&mut router, 7, "5765"), 7));
        assert!(
            router
                .apple_event(AppleEvent::SearchFailed {
                    query_id: 6,
                    busy: false
                })
                .is_empty()
        );
        // A search made after the reconnect works as usual, and only then is its artist openable.
        let out = search_results(&mut router, 8, vec![apple("100", "Song")]);
        assert!(matches!(
            out.as_slice(),
            [Outbound::AppleSearchResults { query_id: 8, .. }]
        ));
        let out = router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credit("5765"))]));
        assert!(matches!(
            out.as_slice(),
            [Outbound::AppleTrackArtists { .. }]
        ));
        assert!(open_artist(&mut router, 9, "5765").is_empty());
    }

    #[test]
    fn songs_and_artists_from_a_playback_lookup_go_with_the_account_and_a_fresh_lookup_works() {
        let (mut router, _) = router();
        // A lookup on the live account: its tracks may be queued from the page, and their artists may be opened.
        router.apple_event(AppleEvent::Tracks(vec![apple("100", "Song")]));
        let out = router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credit("5765"))]));
        assert!(matches!(
            out.as_slice(),
            [Outbound::AppleTrackArtists { .. }]
        ));
        assert!(open_artist(&mut router, 3, "5765").is_empty());
        router.take_apple_requests();
        // Signed out: the songs and the artist are forgotten, and the worker sends nothing more for the old account. A link
        // event for a song the router no longer knows is dropped, so the old artist stays closed after the reconnect.
        router.relay(Inbound::AppleSignOut);
        router.apple_event(AppleEvent::Status {
            state: AppleState::Connected,
            reason: None,
        });
        assert!(
            router
                .allowed_apple_track(&apple("100", "Song").identity)
                .is_none()
        );
        let out = router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credit("5765"))]));
        assert!(out.is_empty(), "{out:?}");
        assert!(not_listed(&open_artist(&mut router, 4, "5765"), 4));
        // A fresh lookup of the same account works as usual.
        router.apple_event(AppleEvent::Tracks(vec![apple("100", "Song")]));
        let out = router.apple_event(AppleEvent::TrackArtists(vec![(cid("100"), credit("5765"))]));
        assert!(matches!(
            out.as_slice(),
            [Outbound::AppleTrackArtists { .. }]
        ));
        assert!(open_artist(&mut router, 5, "5765").is_empty());
    }

    #[test]
    fn a_search_nobody_asked_for_or_answered_before_changes_nothing() {
        let (mut router, _) = router();
        let out = router.apple_event(AppleEvent::SearchResults {
            query_id: 5,
            tracks: vec![apple("100", "t")],
        });
        assert!(out.is_empty(), "{out:?}");
        assert!(
            router
                .allowed_apple_track(&apple("100", "t").identity)
                .is_none()
        );
        assert!(
            router
                .apple_event(AppleEvent::SearchFailed {
                    query_id: 5,
                    busy: true
                })
                .is_empty()
        );
        // A search settles once: its answer is taken, and a second one for it is dropped.
        assert_eq!(
            search_results(&mut router, 6, vec![apple("100", "t")]).len(),
            1
        );
        let out = router.apple_event(AppleEvent::SearchResults {
            query_id: 6,
            tracks: vec![apple("101", "u")],
        });
        assert!(out.is_empty(), "{out:?}");
        assert!(
            router
                .allowed_apple_track(&apple("101", "u").identity)
                .is_none()
        );
    }

    #[test]
    fn another_account_ends_the_waiting_searches_too_and_their_number_is_capped() {
        let (mut router, _) = router();
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        ask_search(&mut router, 5);
        let same = router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        assert!(
            !same
                .iter()
                .any(|m| matches!(m, Outbound::AppleSearchFailed { .. })),
            "the same account keeps its search"
        );
        let other = router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "bb",
        ))));
        assert!(
            other.iter().any(|m| matches!(
                m,
                Outbound::AppleSearchFailed {
                    query_id: 5,
                    code: AppleSearchFailure::AppleUnavailable
                }
            )),
            "{other:?}"
        );
        let out = router.apple_event(AppleEvent::SearchResults {
            query_id: 5,
            tracks: vec![apple("100", "t")],
        });
        assert!(out.is_empty(), "{out:?}");
        // The oldest of too many waiting searches is forgotten, and its answer is dropped.
        for n in 0..=APPLE_SEARCH_REQUESTS as u32 {
            ask_search(&mut router, 100 + n);
        }
        assert_eq!(router.apple.search_requests.len(), APPLE_SEARCH_REQUESTS);
        let results = |router: &mut Router, query_id: u32| {
            router.apple_event(AppleEvent::SearchResults {
                query_id,
                tracks: Vec::new(),
            })
        };
        assert!(results(&mut router, 100).is_empty());
        assert_eq!(results(&mut router, 101).len(), 1);
    }

    #[test]
    fn waiting_artist_requests_are_capped_and_the_oldest_answer_is_dropped() {
        let (mut router, _) = router();
        for n in 0..=APPLE_ARTIST_REQUESTS as u32 {
            ask_artist(&mut router, 100 + n, "5765");
        }
        assert_eq!(router.apple.artist_requests.len(), APPLE_ARTIST_REQUESTS);
        let page = |router: &mut Router, request: u32| {
            router.apple_event(AppleEvent::ArtistPage {
                latest: None,
                similar: Vec::new(),
                years: Vec::new(),
                request,
                artist: cid("5765"),
                name: PlainText::sanitize("Band"),
                songs: Vec::new(),
                albums: Vec::new(),
            })
        };
        assert!(
            page(&mut router, 100).is_empty(),
            "the oldest was forgotten"
        );
        assert_eq!(page(&mut router, 101).len(), 1);
        assert_eq!(
            router.apple.artist_requests.len(),
            APPLE_ARTIST_REQUESTS - 1
        );
    }

    /// The status in a reply, when there is exactly one.
    fn status_in(out: &[Outbound]) -> Option<(AppleState, Option<AppleReason>, Option<u32>)> {
        let mut statuses = out.iter().filter_map(|message| match message {
            Outbound::AppleStatus {
                state,
                reason,
                click,
            } => Some((*state, *reason, *click)),
            _ => None,
        });
        let status = statuses.next();
        assert!(statuses.next().is_none(), "one status: {out:?}");
        status
    }

    /// The page waits for a status after Retry and Sign out before it turns those buttons on again, so each gets the
    /// card's status at once, also when nothing changed. The worker's status that follows replaces it.
    #[test]
    fn retry_and_sign_out_always_get_a_fresh_apple_status() {
        for (state, reason) in [
            (AppleState::Connected, None),
            (AppleState::Connected, Some(AppleReason::TokenExpiring)),
            (AppleState::SignedOut, None),
            (AppleState::Unavailable, Some(AppleReason::HelperFailing)),
        ] {
            for sign_out in [false, true] {
                let message = if sign_out {
                    Inbound::AppleSignOut
                } else {
                    Inbound::AppleRetry
                };
                let (mut router, _) = router();
                let status = router.apple_event(AppleEvent::Status { state, reason });
                let (_, _, click) = status_in(&status).expect("a status");
                router.take_apple_requests();
                let out = router.relay(message);
                assert_eq!(
                    status_in(&out),
                    Some((state, reason, click)),
                    "sign out {sign_out} in {state:?}"
                );
                let expected = if sign_out {
                    AppleRequest::SignOut
                } else {
                    AppleRequest::Retry
                };
                assert_eq!(router.take_apple_requests().first(), Some(&expected));
                // The Sign in value it carries still works.
                if let Some(click) = click {
                    assert!(router.relay(Inbound::AppleSignIn { click }).is_empty());
                }
            }
        }
    }

    #[test]
    fn settings_requests_also_get_the_apple_status() {
        let (mut router, _) = router();
        let reply = router.relay(Inbound::RequestSettings);
        assert!(matches!(
            reply.as_slice(),
            [
                Outbound::Settings(_),
                Outbound::AppleStatus {
                    state: AppleState::Connected,
                    ..
                }
            ]
        ));
        let mut plain = Router::with_local(Box::new(Recorder::default()), library());
        assert!(matches!(
            plain.relay(Inbound::RequestSettings).as_slice(),
            [Outbound::Settings(_)]
        ));
    }

    fn evidence(storefront: &str, fingerprint: &str) -> Option<AccountEvidence> {
        Some(AccountEvidence {
            storefront: banana_core::ids::StorefrontId::new(storefront).unwrap(),
            library_fingerprint: Some(fingerprint.into()),
        })
    }

    #[test]
    fn the_first_sign_in_keeps_the_queue_and_a_different_account_wipes_it() {
        let (mut router, _) = router();
        found(&mut router, &[apple("1", "One")]);
        play_now(&mut router, apple("1", "One"));
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        assert!(router.take_wiped().is_empty());
        assert!(open(&router).0.is_some());
        // The same account again: nothing changes.
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        assert!(router.take_wiped().is_empty());
        assert!(open(&router).0.is_some());
        // Another account: wiped, and the remembered Apple tracks are gone.
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "bb",
        ))));
        assert_eq!(router.take_wiped(), [WipeReason::AccountChanged]);
        assert!(open(&router).0.is_none());
        assert!(refused(
            &play_now(&mut router, apple("1", "One")),
            IpcError::NotAllowed
        ));
        // Evidence that cannot be read fails closed.
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(None)));
        assert_eq!(router.take_wiped(), [WipeReason::AccountUnmatched]);
        // Local music keeps working after a wipe.
        command(
            &mut router,
            Command::PlayNow {
                track: local(2),
                origin: Origin::Pick,
            },
        );
        assert_eq!(title(&open(&router).0.unwrap()), "Local 2");
    }

    #[test]
    fn signing_out_wipes_and_reopens_and_an_expiry_suspends() {
        let (mut router, _) = router();
        found(&mut router, &[apple("1", "One")]);
        play_now(&mut router, apple("1", "One"));
        // Signed out before any sign-in is the helper's starting state: nothing to wipe.
        router.apple_event(AppleEvent::Account(AppleAccount::SignedOut));
        assert!(router.take_wiped().is_empty());
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        router.apple_event(AppleEvent::Account(AppleAccount::Expired));
        assert!(matches!(router.snapshot(), QueueSnapshot::Locked { .. }));
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        assert!(
            open(&router).0.is_some(),
            "the same account resumes the queue"
        );
        router.apple_event(AppleEvent::Account(AppleAccount::SignedOut));
        assert_eq!(router.take_wiped(), [WipeReason::SignOut]);
        assert!(open(&router).0.is_none());
        // From Banana: the helper is told, then the same wipe.
        router.apple_event(AppleEvent::Account(AppleAccount::SignedIn(evidence(
            "us", "aa",
        ))));
        found(&mut router, &[apple("1", "One")]);
        play_now(&mut router, apple("1", "One"));
        router.take_apple_requests();
        router.relay(Inbound::AppleSignOut);
        let requests = router.take_apple_requests();
        assert_eq!(requests.first(), Some(&AppleRequest::SignOut));
        assert_eq!(router.take_wiped(), [WipeReason::SignOut]);
        assert!(open(&router).0.is_none());
        assert!(refused(
            &play_now(&mut router, apple("1", "One")),
            IpcError::NotAllowed
        ));
    }

    #[test]
    fn an_apple_item_right_after_a_playing_soundcloud_item_is_checked_before_it_plays() {
        let (mut router, _) = router();
        router.enable_soundcloud();
        found(&mut router, &[apple("1", "One")]);
        router.apply(Input::Command(Command::QueueSoundCloud {
            track: TrackMeta {
                identity: TrackIdentity::SoundCloud(
                    Permalink::parse("https://soundcloud.com/a/b").unwrap(),
                ),
                library_id: None,
                title: PlainText::sanitize("Widget track"),
                artist: PlainText::sanitize("Uploader"),
                album: None,
                duration_ms: None,
            },
            thumbnail_url: None,
        }));
        command(&mut router, Command::TogglePlay);
        apple_players(&mut router);
        command(
            &mut router,
            Command::PlayNext {
                track: apple("1", "One"),
            },
        );
        // The SoundCloud item stays current and owns transport; the Apple engine sees the Apple item coming up.
        let window = apple_window(&mut router);
        assert!(window.current.is_none(), "{window:?}");
        let upcoming = window.next[0].clone().expect("the Apple item is next");
        assert_eq!(upcoming.track.title.as_str(), "One");
        // Its catalog answer counts.
        router.apple_event(AppleEvent::Report(PlayerReport::Accepted {
            rev: window.rev,
            entry: upcoming.entry,
        }));
        let (_, _, picks) = open(&router);
        let view = picks
            .iter()
            .find(|view| view.entry.id == upcoming.entry)
            .expect("queued");
        assert_eq!(view.availability, Availability::Confirmed);
        router.take_soundcloud_commands();
        command(&mut router, Command::TogglePlay);
        assert_eq!(router.take_soundcloud_commands(), [PlayerCommand::Pause]);
        assert!(apple_players(&mut router).is_empty());
    }

    #[test]
    fn a_mixed_queue_routes_soundcloud_apple_and_local_to_their_own_engines() {
        let (mut router, engine) = router();
        router.enable_soundcloud();
        found(&mut router, &[apple("1", "One")]);
        // What a resolved link queues (the SoundCloud tests cover the lookup itself).
        router.apply(Input::Command(Command::QueueSoundCloud {
            track: TrackMeta {
                identity: TrackIdentity::SoundCloud(
                    Permalink::parse("https://soundcloud.com/a/b").unwrap(),
                ),
                library_id: None,
                title: PlainText::sanitize("Widget track"),
                artist: PlainText::sanitize("Uploader"),
                album: None,
                duration_ms: None,
            },
            thumbnail_url: None,
        }));
        command(&mut router, Command::TogglePlay);
        // Then an Apple item and a local item behind it.
        command(&mut router, Command::PlayNext { track: local(1) });
        command(
            &mut router,
            Command::PlayNext {
                track: apple("1", "One"),
            },
        );
        // The SoundCloud item plays: the Apple engine and the base engine hold nothing current.
        let (current, _, picks) = open(&router);
        let sc = current.unwrap();
        assert!(matches!(
            sc.entry.track.identity,
            TrackIdentity::SoundCloud(_)
        ));
        assert_eq!(picks.len(), 2);
        assert!(
            router
                .take_soundcloud_commands()
                .iter()
                .any(|c| matches!(c, PlayerCommand::LoadWindow(_)))
        );
        assert!(apple_players(&mut router).iter().all(|c| match c {
            PlayerCommand::LoadWindow(window) => window.current.is_none(),
            _ => true,
        }));
        assert!(
            engine.take().iter().all(|c| match c {
                PlayerCommand::LoadWindow(window) => window.current.is_none(),
                _ => true,
            }),
            "the base engine holds nothing current"
        );
        command(&mut router, Command::TogglePlay);
        assert_eq!(router.take_soundcloud_commands(), [PlayerCommand::Pause]);
        assert!(
            apple_players(&mut router).is_empty(),
            "transport goes to the owner of current only"
        );
        assert!(engine.take().is_empty());

        // The widget ends: the Apple item is next and goes to the Apple engine, the base engine gets an empty window.
        router.report_soundcloud(PlayerReport::Ended { entry: sc.entry.id });
        router.tick(1_000);
        let (current, _, _) = open(&router);
        assert_eq!(title(current.as_ref().unwrap()), "One");
        assert_eq!(
            router.take_soundcloud_commands(),
            [PlayerCommand::ResetSession]
        );
        let window = apple_window(&mut router);
        assert_eq!(window.current.unwrap().track.title.as_str(), "One");
        assert!(engine.take().iter().all(|c| match c {
            PlayerCommand::LoadWindow(window) => window.current.is_none(),
            _ => true,
        }));
    }

    // ---------- Apple Music Home and Library browse (slice 2) ----------

    fn json_out(out: &[Outbound]) -> serde_json::Value {
        serde_json::to_value(out).unwrap()
    }

    fn browse_state(
        router: &mut Router,
        generation: u64,
        enabled: AppleBrowseEnabled,
    ) -> Vec<Outbound> {
        router.apple_event(AppleEvent::BrowseState {
            generation,
            enabled,
        })
    }

    fn browse_request(view: AppleBrowseView) -> AppleBrowseRequest {
        AppleBrowseRequest {
            view,
            detail: None,
            cursor: None,
            refresh: false,
            query: None,
        }
    }

    fn browse_collection(revision: u64) -> CollectionScope {
        CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: "c1".into(),
            revision,
        }
    }

    fn apple_ref(namespace: ResourceNamespace, kind: ResourceKind, id: &str) -> ResourceRef {
        ResourceRef {
            provider: ResourceProvider::AppleMusic,
            namespace,
            kind,
            id: id.into(),
        }
    }

    fn browse_song_row(
        key: &str,
        track: TrackMeta,
        availability: AppleRowAvailability,
    ) -> AppleBrowseItem {
        AppleBrowseItem::Song(AppleBrowseSongRow {
            occurrence_key: key.into(),
            position: 0,
            track,
            availability,
            art_key: None,
        })
    }

    fn upload_only(library: &str) -> TrackMeta {
        let id = LibraryId::new(library).unwrap();
        TrackMeta {
            identity: TrackIdentity::LibraryUpload(id.clone()),
            library_id: Some(id),
            title: PlainText::sanitize("My upload"),
            artist: PlainText::sanitize("Me"),
            album: None,
            duration_ms: Some(120_000),
        }
    }

    #[test]
    fn a_playable_browse_row_takes_its_artist_link_and_an_unplayable_one_does_not() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::Recent);
        router.relay_with_id(61, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        router.apple_event(AppleEvent::BrowsePage {
            id: 61,
            generation: 1,
            scope: 12,
            collection: browse_collection(1),
            request,
            items: vec![
                browse_song_row(
                    "w1-12-0",
                    apple("701", "Flutter"),
                    AppleRowAvailability::Playable,
                ),
                browse_song_row(
                    "w1-12-1",
                    apple("702", "Not here"),
                    AppleRowAvailability::Unavailable,
                ),
            ],
            next_cursor: None,
            total: None,
        });
        // The worker names the artists after the page: the playable row's link reaches the page, so its artist name
        // opens the artist page wherever the song is drawn (row, player bar, Now playing, queue).
        let out = router.apple_event(AppleEvent::TrackArtists(vec![
            (cid("701"), credit("5001")),
            (cid("702"), credit("5002")),
        ]));
        let [Outbound::AppleTrackArtists { tracks }] = out.as_slice() else {
            panic!("{out:?}");
        };
        assert_eq!(
            tracks
                .iter()
                .map(|t| (t.id.as_str(), t.artist.as_str()))
                .collect::<Vec<_>>(),
            [("701", "5001")]
        );
        // That artist can now be opened; the unplayable row's artist was never handed out.
        assert!(!not_listed(&open_artist(&mut router, 62, "5001"), 62));
        assert!(not_listed(&open_artist(&mut router, 63, "5002"), 63));
    }

    #[test]
    fn browse_pages_are_scoped_correlated_and_only_playable_rows_enter_the_allowlist() {
        let (mut router, _) = router();
        let state = browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        assert_eq!(
            json_out(&state),
            serde_json::json!([{
                "op": "appleBrowseState",
                "payload": {
                    "provider": "appleMusic",
                    "generation": 1,
                    "enabled": {
                        "recommendations": true, "recent": true, "librarySongs": true,
                        "libraryAlbums": true, "libraryArtists": true, "favorites": false,
                        "libraryPlaylists": true, "playlistTracks": true, "albumTracks": true,
                        "artistAlbums": true, "search": true
                    }
                }
            }])
        );
        let request = browse_request(AppleBrowseView::LibrarySongs);
        let out = router.relay_with_id(41, Inbound::AppleBrowse(request.clone()));
        assert!(out.is_empty());
        assert_eq!(
            router.take_apple_requests(),
            [AppleRequest::Browse {
                id: 41,
                request: request.clone()
            }]
        );
        let upload = upload_only("i.upload");
        let items = vec![
            browse_song_row(
                "w1-9-0",
                apple("501", "Trusted title"),
                AppleRowAvailability::Playable,
            ),
            browse_song_row("w1-9-1", upload.clone(), AppleRowAvailability::UploadOnly),
        ];
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 41,
            generation: 1,
            scope: 9,
            collection: browse_collection(1),
            request: request.clone(),
            items: items.clone(),
            next_cursor: Some("k3".into()),
            total: None,
        });
        assert_eq!(
            json_out(&out),
            serde_json::json!([{
                "op": "appleBrowsePage",
                "payload": {
                    "id": 41,
                    "provider": "appleMusic",
                    "generation": 1,
                    "view": "librarySongs",
                    "collection": {"provider": "appleMusic", "key": "c1", "revision": 1},
                    "items": serde_json::to_value(&items).unwrap(),
                    "next_cursor": "k3"
                }
            }])
        );
        // Page-supplied TrackMeta never wins: the queued row uses what the worker-verified page gave the allowlist.
        let spoofed = TrackMeta {
            title: PlainText::sanitize("Spoofed title"),
            ..apple("501", "x")
        };
        play_now(&mut router, spoofed);
        let window = apple_window(&mut router);
        assert_eq!(
            window.current.expect("current").track.title.as_str(),
            "Trusted title"
        );
        // An upload-only row stays visible in the page but is refused cleanly for play.
        let refused_out = play_now(&mut router, upload);
        assert!(refused(&refused_out, IpcError::NotAllowed));

        // Cards keep their typed kind, source and opaque reference only.
        let (mut second, _) = self::router();
        let router = &mut second;
        browse_state(router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::Recent);
        router.relay_with_id(42, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        let cards = vec![
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple_ref(ResourceNamespace::Library, ResourceKind::Album, "d4"),
                title: "Album card".into(),
                subtitle: Some("Artist".into()),
                track_count: Some(9),
                catalog_id: None,
                art_key: None,
                year: None,
            }),
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple_ref(ResourceNamespace::Catalog, ResourceKind::Playlist, "d5"),
                title: "Playlist card".into(),
                subtitle: None,
                track_count: None,
                catalog_id: Some("pl.5".into()),
                art_key: None,
                year: None,
            }),
        ];
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 42,
            generation: 1,
            scope: 10,
            collection: browse_collection(1),
            request: request.clone(),
            items: cards.clone(),
            next_cursor: None,
            total: None,
        });
        assert_eq!(
            json_out(&out),
            serde_json::json!([{
                "op": "appleBrowsePage",
                "payload": {
                    "id": 42,
                    "provider": "appleMusic",
                    "generation": 1,
                    "view": "recent",
                    "collection": {"provider": "appleMusic", "key": "c1", "revision": 1},
                    "items": serde_json::to_value(&cards).unwrap()
                }
            }])
        );
        // Cards never enter the play allowlist.
        assert!(refused(
            &play_now(router, apple("777", "Never returned")),
            IpcError::NotAllowed
        ));
    }

    #[test]
    fn a_search_page_keeps_typed_shelves_catalog_ids_and_years_and_its_songs_play() {
        let card = |kind, handle: &str, catalog: &str, year| {
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple_ref(ResourceNamespace::Catalog, kind, handle),
                title: format!("{handle} title"),
                subtitle: Some("Someone".into()),
                track_count: None,
                catalog_id: Some(catalog.into()),
                art_key: None,
                year,
            })
        };
        let shelf = |handle: &str, title: &str, items| {
            AppleBrowseItem::Shelf(AppleBrowseShelf {
                reference: apple_ref(ResourceNamespace::Catalog, ResourceKind::Shelf, handle),
                title: title.into(),
                items,
            })
        };
        // Fifteen songs: more than a recommendations shelf keeps, fewer than a search shelf's bound.
        let songs: Vec<AppleBrowseItem> = (0..15u32)
            .map(|i| {
                AppleBrowseItem::Song(AppleBrowseSongRow {
                    occurrence_key: format!("w1-70-{i}"),
                    position: i,
                    track: apple(&format!("90{i}"), "Found"),
                    availability: AppleRowAvailability::Playable,
                    art_key: None,
                })
            })
            .collect();
        let items = vec![
            shelf("d1", "Songs", songs),
            shelf(
                "d2",
                "Artists",
                vec![card(ResourceKind::Artist, "d3", "4466387", Some(1999))],
            ),
            shelf(
                "d4",
                "Albums",
                vec![
                    card(ResourceKind::Album, "d5", "1105573547", Some(2016)),
                    card(ResourceKind::Album, "d6", "1105573548", Some(3016)),
                    card(ResourceKind::Album, "d7", "../x", Some(2016)),
                ],
            ),
            shelf(
                "d8",
                "Playlists",
                vec![card(
                    ResourceKind::Playlist,
                    "d9",
                    "pl.2b0e6e332fdf4b7a91164da3162127b5",
                    Some(2020),
                )],
            ),
        ];
        let relay = |view: AppleBrowseView, items: Vec<AppleBrowseItem>| {
            let (mut router, _) = router();
            browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
            let request = AppleBrowseRequest {
                query: (view == AppleBrowseView::Search).then(|| "his world".into()),
                ..browse_request(view)
            };
            assert!(
                router
                    .relay_with_id(70, Inbound::AppleBrowse(request.clone()))
                    .is_empty()
            );
            assert!(matches!(
                router.take_apple_requests().as_slice(),
                [AppleRequest::Browse { id: 70, request: sent }] if *sent == request
            ));
            let out = router.apple_event(AppleEvent::BrowsePage {
                id: 70,
                generation: 1,
                scope: 70,
                collection: browse_collection(1),
                request,
                items,
                next_cursor: None,
                total: None,
            });
            let items = match out.as_slice() {
                [Outbound::AppleBrowsePage { items, .. }] => items.clone(),
                other => panic!("{other:?}"),
            };
            (router, items)
        };
        let shelf_items = |items: &[AppleBrowseItem], at: usize| match &items[at] {
            AppleBrowseItem::Shelf(shelf) => shelf.items.clone(),
            other => panic!("{other:?}"),
        };
        let card_fields = |item: &AppleBrowseItem| match item {
            AppleBrowseItem::Card(card) => (card.catalog_id.clone(), card.year),
            other => panic!("{other:?}"),
        };
        let (mut router, found) = relay(AppleBrowseView::Search, items.clone());
        assert_eq!(
            shelf_items(&found, 0).len(),
            15,
            "a search shelf is not cut to ten"
        );
        // Artist and album cards keep their catalog id in a search; only an album keeps a plausible year.
        assert_eq!(
            card_fields(&shelf_items(&found, 1)[0]),
            (Some("4466387".into()), None)
        );
        assert_eq!(
            shelf_items(&found, 2)
                .iter()
                .map(card_fields)
                .collect::<Vec<_>>(),
            [
                (Some("1105573547".into()), Some(2016)),
                (Some("1105573548".into()), None),
                (None, Some(2016)),
            ]
        );
        assert_eq!(
            card_fields(&shelf_items(&found, 3)[0]),
            (Some("pl.2b0e6e332fdf4b7a91164da3162127b5".into()), None)
        );
        // Found songs join the play allowlist like any browse row.
        let window = {
            play_now(&mut router, apple("9014", "Found"));
            apple_window(&mut router)
        };
        assert_eq!(
            window.current.expect("current").track.title.as_str(),
            "Found"
        );
        // Outside a search the old rules hold: ten per shelf, catalog ids on playlists only, no year.
        let (_, browsed) = relay(AppleBrowseView::Recommendations, items);
        assert_eq!(
            shelf_items(&browsed, 0).len(),
            banana_ipc::MAX_APPLE_SHELF_ITEMS
        );
        assert_eq!(card_fields(&shelf_items(&browsed, 1)[0]), (None, None));
        assert_eq!(card_fields(&shelf_items(&browsed, 2)[0]), (None, None));
        assert_eq!(
            card_fields(&shelf_items(&browsed, 3)[0]),
            (Some("pl.2b0e6e332fdf4b7a91164da3162127b5".into()), None)
        );
    }

    #[test]
    fn browse_art_forwards_only_matching_live_scope_keys_and_retires_with_the_scope() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::LibrarySongs);
        router.relay_with_id(200, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        let key = |text: &str| AppleBrowseArtKey::new(text).unwrap();
        let items = vec![
            AppleBrowseItem::Song(AppleBrowseSongRow {
                occurrence_key: "w1-60-0".into(),
                position: 0,
                track: apple("701", "Row"),
                availability: AppleRowAvailability::Playable,
                art_key: Some(key("b3c-0")),
            }),
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple_ref(ResourceNamespace::Library, ResourceKind::Playlist, "d7"),
                title: "List".into(),
                subtitle: None,
                track_count: None,
                catalog_id: None,
                art_key: Some(key("b3c-1")),
                year: None,
            }),
            AppleBrowseItem::Shelf(AppleBrowseShelf {
                reference: apple_ref(ResourceNamespace::Catalog, ResourceKind::Shelf, "d8"),
                title: "Shelf".into(),
                items: vec![
                    AppleBrowseItem::Card(AppleBrowseCard {
                        reference: apple_ref(ResourceNamespace::Catalog, ResourceKind::Album, "d9"),
                        title: "Album".into(),
                        subtitle: None,
                        track_count: None,
                        catalog_id: None,
                        art_key: Some(key("b3c-2")),
                        year: None,
                    }),
                    AppleBrowseItem::Song(AppleBrowseSongRow {
                        occurrence_key: "w1-60-1".into(),
                        position: 1,
                        track: apple("702", "Nested row"),
                        availability: AppleRowAvailability::Playable,
                        art_key: Some(key("b3c-3")),
                    }),
                ],
            }),
        ];
        let collection = CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: "c7".into(),
            revision: 2,
        };
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 200,
            generation: 1,
            scope: 60,
            collection: collection.clone(),
            request: request.clone(),
            items,
            next_cursor: Some("k1".into()),
            total: None,
        });
        let [Outbound::AppleBrowsePage { items: shown, .. }] = out.as_slice() else {
            panic!("{out:?}");
        };
        // Every page item keeps its typed art key, nested shelf items included.
        let AppleBrowseItem::Song(row) = &shown[0] else {
            panic!()
        };
        assert_eq!(
            row.art_key.as_ref().map(AppleBrowseArtKey::as_str),
            Some("b3c-0")
        );
        let AppleBrowseItem::Card(card) = &shown[1] else {
            panic!()
        };
        assert_eq!(
            card.art_key.as_ref().map(AppleBrowseArtKey::as_str),
            Some("b3c-1")
        );
        let AppleBrowseItem::Shelf(shelf) = &shown[2] else {
            panic!()
        };
        let AppleBrowseItem::Card(nested_card) = &shelf.items[0] else {
            panic!()
        };
        assert_eq!(
            nested_card.art_key.as_ref().map(AppleBrowseArtKey::as_str),
            Some("b3c-2")
        );
        let AppleBrowseItem::Song(nested_row) = &shelf.items[1] else {
            panic!()
        };
        assert_eq!(
            nested_row.art_key.as_ref().map(AppleBrowseArtKey::as_str),
            Some("b3c-3")
        );

        let art = |router: &mut Router,
                   generation: u64,
                   collection: CollectionScope,
                   scope: u64,
                   art_key: &str,
                   resource_id: &str,
                   path: &str| {
            router.apple_event(AppleEvent::BrowseArt {
                generation,
                collection,
                scope,
                art_key: AppleBrowseArtKey::new(art_key).unwrap(),
                resource_id: resource_id.to_owned(),
                path: path.to_owned(),
            })
        };
        let path = "/art/0123456789abcdef0123456789abcdef.jpg";
        // Exact wire payload for a matching row cover.
        let out = art(
            &mut router,
            1,
            collection.clone(),
            60,
            "b3c-0",
            "w1-60-0",
            path,
        );
        assert_eq!(
            json_out(&out),
            serde_json::json!([{
                "op": "appleBrowseArt",
                "payload": {
                    "provider": "appleMusic",
                    "generation": 1,
                    "collection": {"provider": "appleMusic", "key": "c7", "revision": 2},
                    "art_key": "b3c-0",
                    "resource_id": "w1-60-0",
                    "art_url": path
                }
            }])
        );
        // A card, a nested card and a nested row each forward for their own key and resource id.
        for (art_key, resource_id) in [("b3c-1", "d7"), ("b3c-2", "d9"), ("b3c-3", "w1-60-1")] {
            let out = art(
                &mut router,
                1,
                collection.clone(),
                60,
                art_key,
                resource_id,
                path,
            );
            assert_eq!(
                json_out(&out)[0]["payload"]["art_key"],
                serde_json::json!(art_key),
                "{out:?}"
            );
            assert_eq!(
                json_out(&out)[0]["payload"]["resource_id"],
                serde_json::json!(resource_id)
            );
        }
        // Matching errors, another scope, wrong key or resource, a wrong provider and bad paths all drop.
        let wrong_collection = |change: &str| {
            let mut changed = collection.clone();
            match change {
                "key" => changed.key = "c8".into(),
                "revision" => changed.revision = 99,
                "provider" => changed.provider = ResourceProvider::Fixture,
                _ => unreachable!(),
            }
            changed
        };
        for (generation, changed, scope, art_key, resource_id, bad_path) in [
            (2, collection.clone(), 60, "b3c-0", "w1-60-0", path),
            (1, wrong_collection("key"), 60, "b3c-0", "w1-60-0", path),
            (
                1,
                wrong_collection("revision"),
                60,
                "b3c-0",
                "w1-60-0",
                path,
            ),
            (
                1,
                wrong_collection("provider"),
                60,
                "b3c-0",
                "w1-60-0",
                path,
            ),
            (1, collection.clone(), 61, "b3c-0", "w1-60-0", path),
            (1, collection.clone(), 60, "b3c-9", "w1-60-0", path),
            (1, collection.clone(), 60, "b3c-0", "d7", path),
            (1, collection.clone(), 60, "b3c-1", "d99", path),
            (
                1,
                collection.clone(),
                60,
                "b3c-0",
                "w1-60-0",
                "https://is1-ssl.mzstatic.com/image/a.jpg",
            ),
            (
                1,
                collection.clone(),
                60,
                "b3c-0",
                "w1-60-0",
                "banana://localhost/art/0123456789abcdef0123456789abcdef.jpg",
            ),
            (
                1,
                collection.clone(),
                60,
                "b3c-0",
                "w1-60-0",
                "/art/0123456789abcdef0123456789abcdef.gif",
            ),
        ] {
            assert!(
                art(
                    &mut router,
                    generation,
                    changed,
                    scope,
                    art_key,
                    resource_id,
                    bad_path
                )
                .is_empty(),
                "{generation} {scope} {art_key} {resource_id} {bad_path}"
            );
        }
        // The binding stays live while the scope lives, so a cached page re-served after store eviction may use a new path.
        let other = "/art/ffffffffffffffffffffffffffffffff.png";
        let out = art(&mut router, 1, collection.clone(), 60, "b3c-2", "d9", other);
        assert_eq!(json_out(&out)[0]["payload"]["art_url"], other);

        // Retiring the scope drops every binding it owned.
        assert!(
            router
                .apple_event(AppleEvent::BrowseScopeRetired {
                    generation: 1,
                    scope: 60
                })
                .is_empty()
        );
        assert!(
            art(
                &mut router,
                1,
                collection.clone(),
                60,
                "b3c-0",
                "w1-60-0",
                path
            )
            .is_empty()
        );
        assert!(art(&mut router, 1, collection.clone(), 60, "b3c-2", "d9", path).is_empty());

        // A refreshed page gets a new revision and scope; its binding works until an account generation change clears it.
        router.relay_with_id(201, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        let refreshed = CollectionScope {
            revision: 3,
            ..collection.clone()
        };
        let refreshed_items = vec![AppleBrowseItem::Song(AppleBrowseSongRow {
            occurrence_key: "w1-61-0".into(),
            position: 0,
            track: apple("703", "Refreshed"),
            availability: AppleRowAvailability::Playable,
            art_key: Some(key("b3d-0")),
        })];
        router.apple_event(AppleEvent::BrowsePage {
            id: 201,
            generation: 1,
            scope: 61,
            collection: refreshed.clone(),
            request: request.clone(),
            items: refreshed_items,
            next_cursor: None,
            total: None,
        });
        assert_eq!(
            art(
                &mut router,
                1,
                refreshed.clone(),
                61,
                "b3d-0",
                "w1-61-0",
                path
            )
            .len(),
            1
        );
        browse_state(&mut router, 2, AppleBrowseEnabled::CONNECTED);
        assert!(
            art(
                &mut router,
                2,
                refreshed.clone(),
                61,
                "b3d-0",
                "w1-61-0",
                path
            )
            .is_empty(),
            "an account generation change drops every binding"
        );
    }

    #[test]
    fn browse_art_binds_only_items_that_survive_frame_fitting() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::Recommendations);
        router.relay_with_id(90, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        let quotes = "\"".repeat(banana_ipc::MAX_APPLE_CARD_TEXT_BYTES);
        let mut expected = HashMap::new();
        let mut items = Vec::new();
        for shelf in 0..4u32 {
            let mut nested = Vec::new();
            for card in 0..9u32 {
                let key = AppleBrowseArtKey::new(format!("b15-{shelf}-{card}")).unwrap();
                let handle = format!("d{shelf}{card}");
                expected.insert(key.clone(), handle.clone());
                nested.push(AppleBrowseItem::Card(AppleBrowseCard {
                    reference: apple_ref(ResourceNamespace::Catalog, ResourceKind::Album, &handle),
                    title: quotes.clone(),
                    subtitle: Some(quotes.clone()),
                    track_count: Some(10),
                    catalog_id: None,
                    art_key: Some(key),
                    year: None,
                }));
            }
            items.push(AppleBrowseItem::Shelf(AppleBrowseShelf {
                reference: apple_ref(
                    ResourceNamespace::Catalog,
                    ResourceKind::Shelf,
                    &format!("ds{shelf}"),
                ),
                title: quotes.clone(),
                items: nested,
            }));
        }
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 90,
            generation: 1,
            scope: 15,
            collection: browse_collection(1),
            request,
            items,
            next_cursor: None,
            total: None,
        });
        let [Outbound::AppleBrowsePage { items: emitted, .. }] = out.as_slice() else {
            panic!("{out:?}");
        };
        let emitted_keys: Vec<AppleBrowseArtKey> = emitted
            .iter()
            .flat_map(|item| match item {
                AppleBrowseItem::Shelf(shelf) => shelf
                    .items
                    .iter()
                    .filter_map(|nested| match nested {
                        AppleBrowseItem::Card(card) => card.art_key.clone(),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect();
        let trimmed: Vec<AppleBrowseArtKey> = expected
            .keys()
            .filter(|key| !emitted_keys.contains(key))
            .cloned()
            .collect();
        assert!(
            !trimmed.is_empty(),
            "the quote-heavy page must be trimmed to prove the binding rule"
        );
        let bindings = &router.apple.browse_art[&15].keys;
        assert_eq!(bindings.len(), emitted_keys.len());
        for key in &emitted_keys {
            assert_eq!(bindings.get(key), expected.get(key));
        }
        for key in &trimmed {
            assert!(!bindings.contains_key(key));
        }
        let path = "/art/0123456789abcdef0123456789abcdef.jpg";
        let mut art = |key: AppleBrowseArtKey, resource_id: String| {
            router.apple_event(AppleEvent::BrowseArt {
                generation: 1,
                collection: browse_collection(1),
                scope: 15,
                art_key: key,
                resource_id,
                path: path.into(),
            })
        };
        let kept = emitted_keys[0].clone();
        let routed = art(kept.clone(), expected.get(&kept).unwrap().clone());
        assert_eq!(
            json_out(&routed)[0]["payload"]["art_key"],
            serde_json::json!(kept.as_str())
        );
        let dropped = trimmed[0].clone();
        assert!(art(dropped.clone(), expected.get(&dropped).unwrap().clone()).is_empty());
    }

    #[test]
    fn browse_scope_retirement_and_generation_change_remove_browse_allowlist_entries() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::LibrarySongs);
        router.relay_with_id(50, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        let row = |scope: u64| {
            AppleBrowseItem::Song(AppleBrowseSongRow {
                occurrence_key: format!("w1-{scope}-0"),
                position: 0,
                track: apple("601", "Browse one"),
                availability: AppleRowAvailability::Playable,
                art_key: None,
            })
        };
        // Page scope 11 allows the row.
        router.apple_event(AppleEvent::BrowsePage {
            id: 50,
            generation: 1,
            scope: 11,
            collection: browse_collection(1),
            request: request.clone(),
            items: vec![row(11)],
            next_cursor: None,
            total: None,
        });
        // The worker evicting or replacing that page retires its allowlist entries.
        assert!(
            router
                .apple_event(AppleEvent::BrowseScopeRetired {
                    generation: 1,
                    scope: 11
                })
                .is_empty()
        );
        assert!(refused(
            &play_now(&mut router, apple("601", "Browse one")),
            IpcError::NotAllowed
        ));
        // A new page record allows it again.
        router.relay_with_id(51, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        router.apple_event(AppleEvent::BrowsePage {
            id: 51,
            generation: 1,
            scope: 12,
            collection: browse_collection(1),
            request: request.clone(),
            items: vec![row(12)],
            next_cursor: None,
            total: None,
        });
        // An account generation change drops every browse-origin entry, even without a scope event.
        let state = browse_state(&mut router, 2, AppleBrowseEnabled::CONNECTED);
        assert_eq!(
            json_out(&state)[0]["payload"],
            serde_json::json!({
                "provider": "appleMusic",
                "generation": 2,
                "enabled": {
                    "recommendations": true, "recent": true, "librarySongs": true,
                    "libraryAlbums": true, "libraryArtists": true, "favorites": false,
                    "libraryPlaylists": true, "playlistTracks": true, "albumTracks": true,
                    "artistAlbums": true, "search": true
                }
            })
        );
        assert!(refused(
            &play_now(&mut router, apple("601", "Browse one")),
            IpcError::NotAllowed
        ));
        // A page tagged with the retired generation is dropped without touching the allowlist.
        let stale = router.apple_event(AppleEvent::BrowsePage {
            id: 52,
            generation: 1,
            scope: 13,
            collection: browse_collection(1),
            request: request.clone(),
            items: vec![row(13)],
            next_cursor: None,
            total: None,
        });
        assert!(stale.is_empty());
        assert!(refused(
            &play_now(&mut router, apple("601", "Browse one")),
            IpcError::NotAllowed
        ));
        // Rows from the new generation can play again.
        router.relay_with_id(53, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        router.apple_event(AppleEvent::BrowsePage {
            id: 53,
            generation: 2,
            scope: 14,
            collection: browse_collection(1),
            request,
            items: vec![row(14)],
            next_cursor: None,
            total: None,
        });
        let out = play_now(&mut router, apple("601", "Browse one"));
        assert!(!refused(&out, IpcError::NotAllowed));
    }

    #[test]
    fn browse_refusals_are_closed_and_gated_off_and_existing_flows_are_unchanged() {
        // Gated off: the browse op is refused like any Apple op and local commands are untouched.
        let engine = Recorder::default();
        let mut gated = Router::with_local(Box::new(engine.clone()), library());
        let out = gated.relay_with_id(
            60,
            Inbound::AppleBrowse(browse_request(AppleBrowseView::LibrarySongs)),
        );
        assert!(refused(&out, IpcError::NotAllowed));
        let out = play_now(&mut gated, local(1));
        assert!(!refused(&out, IpcError::NotAllowed));

        let (mut router, _) = router();
        // Connected status but no browse state yet: the generation is 0 and nothing is enabled.
        let out = router.relay_with_id(
            61,
            Inbound::AppleBrowse(browse_request(AppleBrowseView::Recent)),
        );
        assert_eq!(
            json_out(&out),
            serde_json::json!([{
                "op": "appleBrowseFailed",
                "payload": {"id": 61, "provider": "appleMusic", "generation": 0, "view": "recent", "code": "notConnected"}
            }])
        );
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        router.take_apple_requests();
        // Favorites has no verified read route: closed refusal, nothing queued.
        let out = router.relay_with_id(
            62,
            Inbound::AppleBrowse(browse_request(AppleBrowseView::Favorites)),
        );
        assert_eq!(
            json_out(&out),
            serde_json::json!([{
                "op": "appleBrowseFailed",
                "payload": {"id": 62, "provider": "appleMusic", "generation": 1, "view": "favorites", "code": "favoritesUnavailable"}
            }])
        );
        assert!(router.take_apple_requests().is_empty());
        // A detail view without a detail reference is a shape error even when relayed directly.
        let out = router.relay_with_id(
            63,
            Inbound::AppleBrowse(browse_request(AppleBrowseView::PlaylistTracks)),
        );
        assert!(refused(&out, IpcError::Schema));
        // Existing Apple search and queue snapshots still work beside browse.
        let out = router.relay_with_id(
            64,
            Inbound::AppleSearch {
                query: "song".into(),
            },
        );
        assert!(out.is_empty());
        let requests = router.take_apple_requests();
        assert_eq!(
            requests,
            [AppleRequest::Search {
                query_id: 64,
                query: "song".into()
            }]
        );
        found(&mut router, &[apple("1", "One")]);
        play_now(&mut router, apple("1", "One"));
        command(&mut router, Command::TogglePlay);
        assert_eq!(title(open(&router).0.as_ref().unwrap()), "One");
        // Signing out clears browse enablement and the generation's rows.
        router.relay(Inbound::AppleSignOut);
        let out = router.relay_with_id(
            65,
            Inbound::AppleBrowse(browse_request(AppleBrowseView::Recent)),
        );
        assert_eq!(
            json_out(&out),
            serde_json::json!([{
                "op": "appleBrowseFailed",
                "payload": {"id": 65, "provider": "appleMusic", "generation": 1, "view": "recent", "code": "notConnected"}
            }])
        );
        // Failed pages are forwarded with the inbound id and closed code.
        router.apple_event(AppleEvent::Status {
            state: AppleState::Connected,
            reason: None,
        });
        browse_state(&mut router, 2, AppleBrowseEnabled::CONNECTED);
        let out = router.apple_event(AppleEvent::BrowseFailed {
            id: 66,
            generation: 2,
            view: AppleBrowseView::LibraryPlaylists,
            detail: None,
            code: AppleBrowseFailure::Timeout,
        });
        assert_eq!(
            json_out(&out),
            serde_json::json!([{
                "op": "appleBrowseFailed",
                "payload": {"id": 66, "provider": "appleMusic", "generation": 2, "view": "libraryPlaylists", "code": "timeout"}
            }])
        );
    }

    #[test]
    fn library_albums_artists_and_artist_albums_route_with_typed_refs_and_gating() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let albums_request = browse_request(AppleBrowseView::LibraryAlbums);
        let artists_request = browse_request(AppleBrowseView::LibraryArtists);
        let artist_ref = apple_ref(ResourceNamespace::Library, ResourceKind::Artist, "d20");
        let artist_albums_request = AppleBrowseRequest {
            view: AppleBrowseView::ArtistAlbums,
            detail: Some(artist_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        };
        assert!(
            router
                .relay_with_id(110, Inbound::AppleBrowse(albums_request.clone()))
                .is_empty()
        );
        assert!(
            router
                .relay_with_id(111, Inbound::AppleBrowse(artists_request.clone()))
                .is_empty()
        );
        assert!(
            router
                .relay_with_id(112, Inbound::AppleBrowse(artist_albums_request.clone()))
                .is_empty()
        );
        assert_eq!(
            router.take_apple_requests(),
            [
                AppleRequest::Browse {
                    id: 110,
                    request: albums_request.clone(),
                },
                AppleRequest::Browse {
                    id: 111,
                    request: artists_request.clone(),
                },
                AppleRequest::Browse {
                    id: 112,
                    request: artist_albums_request.clone(),
                },
            ]
        );

        // Library album cards forward with their library namespace and keep their cursor.
        let album_card = AppleBrowseItem::Card(AppleBrowseCard {
            reference: apple_ref(ResourceNamespace::Library, ResourceKind::Album, "d21"),
            title: "Library Album".into(),
            subtitle: Some("Artist".into()),
            track_count: Some(9),
            catalog_id: None,
            art_key: None,
            year: None,
        });
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 110,
            generation: 1,
            scope: 50,
            collection: browse_collection(1),
            request: albums_request.clone(),
            items: vec![album_card.clone()],
            next_cursor: Some("k1".into()),
            total: None,
        });
        let [
            Outbound::AppleBrowsePage {
                id: echoed_id,
                view: AppleBrowseView::LibraryAlbums,
                detail: None,
                items,
                next_cursor,
                ..
            },
        ] = out.as_slice()
        else {
            panic!("{out:?}");
        };
        assert_eq!(*echoed_id, 110);
        assert_eq!(items, &[album_card]);
        assert_eq!(next_cursor.as_deref(), Some("k1"));

        // Library artist cards forward with an artist reference, and artist albums echo the exact detail scope.
        let artist_card = AppleBrowseItem::Card(AppleBrowseCard {
            reference: artist_ref.clone(),
            title: "Library Artist".into(),
            subtitle: None,
            track_count: None,
            catalog_id: None,
            art_key: None,
            year: None,
        });
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 111,
            generation: 1,
            scope: 51,
            collection: browse_collection(1),
            request: artists_request.clone(),
            items: vec![artist_card.clone()],
            next_cursor: None,
            total: None,
        });
        assert_eq!(
            json_out(&out)[0]["payload"]["items"],
            serde_json::json!([artist_card])
        );
        assert_eq!(json_out(&out)[0]["payload"]["view"], "libraryArtists");
        let artist_album = AppleBrowseItem::Card(AppleBrowseCard {
            reference: apple_ref(ResourceNamespace::Library, ResourceKind::Album, "d22"),
            title: "Artist Album".into(),
            subtitle: Some("Library Artist".into()),
            track_count: None,
            catalog_id: None,
            art_key: None,
            year: None,
        });
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 112,
            generation: 1,
            scope: 52,
            collection: browse_collection(1),
            request: artist_albums_request.clone(),
            items: vec![artist_album.clone()],
            next_cursor: None,
            total: None,
        });
        let [
            Outbound::AppleBrowsePage {
                view: AppleBrowseView::ArtistAlbums,
                detail: Some(echoed),
                items,
                ..
            },
        ] = out.as_slice()
        else {
            panic!("{out:?}");
        };
        assert_eq!(echoed, &artist_ref);
        assert_eq!(items, &[artist_album]);
        // Cards never enter the play allowlist.
        assert!(refused(
            &play_now(&mut router, apple("999", "Never returned")),
            IpcError::NotAllowed
        ));

        // Turning the new views off gives correlated Unavailable replies and queues nothing.
        let mut gated = AppleBrowseEnabled::CONNECTED;
        gated.library_albums = false;
        gated.library_artists = false;
        gated.artist_albums = false;
        browse_state(&mut router, 1, gated);
        for (id, request) in [
            (113, albums_request),
            (114, artists_request),
            (115, artist_albums_request),
        ] {
            let out = router.relay_with_id(id, Inbound::AppleBrowse(request));
            assert_eq!(
                json_out(&out)[0]["payload"]["code"],
                serde_json::json!("unavailable"),
                "{out:?}"
            );
        }
        assert!(router.take_apple_requests().is_empty());
        // Missing detail for artist albums is a shape refusal, and Favorites stays honestly unavailable.
        let out = router.relay_with_id(
            116,
            Inbound::AppleBrowse(browse_request(AppleBrowseView::ArtistAlbums)),
        );
        assert!(refused(&out, IpcError::Schema));
        let out = router.relay_with_id(
            117,
            Inbound::AppleBrowse(browse_request(AppleBrowseView::Favorites)),
        );
        assert_eq!(
            json_out(&out)[0]["payload"]["code"],
            serde_json::json!("favoritesUnavailable")
        );
        assert!(router.take_apple_requests().is_empty());
    }

    #[test]
    fn browse_page_is_bounded_before_it_reaches_the_page() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::LibrarySongs);
        router.relay_with_id(70, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        let mut items: Vec<AppleBrowseItem> = (0..30)
            .map(|n| {
                browse_song_row(
                    &format!("w1-70-{n}"),
                    TrackMeta {
                        title: PlainText::sanitize(&"t".repeat(1024)),
                        artist: PlainText::sanitize(&"a".repeat(1024)),
                        album: Some(PlainText::sanitize(&"b".repeat(1024))),
                        ..apple("701", "x")
                    },
                    AppleRowAvailability::Playable,
                )
            })
            .collect();
        items.push(AppleBrowseItem::Card(AppleBrowseCard {
            reference: apple_ref(ResourceNamespace::Library, ResourceKind::Playlist, "d1"),
            title: "T".repeat(900),
            subtitle: Some("S".repeat(900)),
            track_count: None,
            catalog_id: None,
            art_key: None,
            year: None,
        }));
        items.push(AppleBrowseItem::Shelf(AppleBrowseShelf {
            reference: apple_ref(ResourceNamespace::Catalog, ResourceKind::Shelf, "d2"),
            title: "Shelf".into(),
            items: (0..20)
                .map(|n| {
                    browse_song_row(
                        &format!("nested-{n}"),
                        apple("702", "Nested"),
                        AppleRowAvailability::Playable,
                    )
                })
                .collect(),
        }));
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 70,
            generation: 1,
            scope: 20,
            collection: browse_collection(1),
            request,
            items,
            next_cursor: Some("k9".into()),
            total: None,
        });
        let [Outbound::AppleBrowsePage { items, .. }] = out.as_slice() else {
            panic!("{out:?}");
        };
        assert_eq!(items.len(), 25);
        for item in items {
            if let AppleBrowseItem::Song(row) = item {
                assert!(row.track.title.as_str().len() <= banana_ipc::MAX_APPLE_ROW_TEXT_BYTES);
                assert!(row.track.artist.as_str().len() <= banana_ipc::MAX_APPLE_ROW_TEXT_BYTES);
                assert!(
                    row.track.album.as_ref().unwrap().as_str().len()
                        <= banana_ipc::MAX_APPLE_ROW_TEXT_BYTES
                );
            }
        }
        banana_ipc::encode(&out[0]).expect("the bounded page fits one transport frame");
    }

    #[test]
    fn a_trimmed_browse_page_clears_its_cursor_so_load_more_cannot_skip_rows_or_loop() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::Recommendations);
        router.relay_with_id(72, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        let quotes = "\"".repeat(banana_ipc::MAX_APPLE_CARD_TEXT_BYTES);
        let row = |n: u32| {
            browse_song_row(
                &format!("w1-72-{n}"),
                apple(&format!("{}", 800 + n), "Row"),
                AppleRowAvailability::Playable,
            )
        };
        // Nested quote-heavy shelves overflow one frame even after per-row bounds, so the tail must be trimmed.
        let mut oversized = Vec::new();
        for shelf in 0..4u32 {
            let mut cards = Vec::new();
            for card in 0..9u32 {
                cards.push(AppleBrowseItem::Card(AppleBrowseCard {
                    reference: apple_ref(
                        ResourceNamespace::Catalog,
                        ResourceKind::Album,
                        &format!("d{shelf}{card}"),
                    ),
                    title: quotes.clone(),
                    subtitle: Some(quotes.clone()),
                    track_count: Some(10),
                    catalog_id: None,
                    art_key: None,
                    year: None,
                }));
            }
            cards.push(row(shelf));
            oversized.push(AppleBrowseItem::Shelf(AppleBrowseShelf {
                reference: apple_ref(
                    ResourceNamespace::Catalog,
                    ResourceKind::Shelf,
                    &format!("d{shelf}"),
                ),
                title: quotes.clone(),
                items: cards,
            }));
        }
        let nested_len = |items: &[AppleBrowseItem]| -> usize {
            items
                .iter()
                .map(|item| match item {
                    AppleBrowseItem::Shelf(shelf) => shelf.items.len(),
                    _ => 1,
                })
                .sum()
        };
        assert_eq!(nested_len(&oversized), 40);
        assert!(
            serde_json::to_vec(&oversized).unwrap().len() > banana_ipc::MAX_FRAME_BYTES,
            "the unbounded nested page would not fit one frame"
        );

        // The host trims tail rows to fit. The worker's cursor names the page after the full upstream page, so
        // forwarding it would skip the trimmed rows; the host cannot mint a mid-page cursor, so it clears it.
        // Delivering the same oversized input again stays cursorless and trims identically, so retries cannot loop.
        let mut emitted_lens = Vec::new();
        for attempt in 0..2u32 {
            let id = 72 + attempt;
            let out = router.apple_event(AppleEvent::BrowsePage {
                id,
                generation: 1,
                scope: 22 + u64::from(attempt),
                collection: browse_collection(1),
                request: request.clone(),
                items: oversized.clone(),
                next_cursor: Some("k-next".into()),
                total: None,
            });
            let [
                Outbound::AppleBrowsePage {
                    items, next_cursor, ..
                },
            ] = out.as_slice()
            else {
                panic!("{out:?}");
            };
            assert!(
                nested_len(items) < 40,
                "tail rows were trimmed to fit one frame"
            );
            assert_eq!(
                next_cursor.as_deref(),
                None,
                "a trimmed page forwards no cursor, so Load more cannot skip trimmed rows or repeat a page"
            );
            banana_ipc::encode(&out[0]).expect("the trimmed page fits one transport frame");
            emitted_lens.push(nested_len(items));
        }
        assert_eq!(emitted_lens[0], emitted_lens[1]);

        // A page that fits keeps its cursor, so normal Load more still reaches the worker's next page.
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 78,
            generation: 1,
            scope: 25,
            collection: browse_collection(1),
            request,
            items: vec![row(0)],
            next_cursor: Some("k-next".into()),
            total: None,
        });
        let [Outbound::AppleBrowsePage { next_cursor, .. }] = out.as_slice() else {
            panic!("{out:?}");
        };
        assert_eq!(next_cursor.as_deref(), Some("k-next"));
    }

    #[test]
    fn nested_recommendation_shelves_with_quote_heavy_text_stay_inside_one_encoded_frame() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::Recommendations);
        router.relay_with_id(71, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        // Each string is at the per-card limit before JSON escaping; quotes double its encoded size.
        let quotes = "\"".repeat(banana_ipc::MAX_APPLE_CARD_TEXT_BYTES);
        let mut original_songs = Vec::new();
        let mut items = Vec::new();
        for shelf in 0..4u32 {
            let mut nested = Vec::new();
            for card in 0..9u32 {
                nested.push(AppleBrowseItem::Card(AppleBrowseCard {
                    reference: apple_ref(
                        ResourceNamespace::Catalog,
                        ResourceKind::Album,
                        &format!("d{shelf}{card}"),
                    ),
                    title: quotes.clone(),
                    subtitle: Some(quotes.clone()),
                    track_count: Some(10),
                    catalog_id: None,
                    art_key: None,
                    year: None,
                }));
            }
            let song_id = format!("75{shelf}");
            original_songs.push(song_id.clone());
            nested.push(browse_song_row(
                &format!("w1-21-{shelf}"),
                apple(&song_id, "Nested row"),
                AppleRowAvailability::Playable,
            ));
            items.push(AppleBrowseItem::Shelf(AppleBrowseShelf {
                reference: apple_ref(
                    ResourceNamespace::Catalog,
                    ResourceKind::Shelf,
                    &format!("d{shelf}"),
                ),
                title: quotes.clone(),
                items: nested,
            }));
        }
        assert!(
            serde_json::to_vec(&items).unwrap().len() > banana_ipc::MAX_FRAME_BYTES,
            "the unbounded nested page would not fit one frame"
        );
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 71,
            generation: 1,
            scope: 21,
            collection: browse_collection(1),
            request,
            items,
            next_cursor: Some("k9".into()),
            total: None,
        });
        let [Outbound::AppleBrowsePage { items: emitted, .. }] = out.as_slice() else {
            panic!("expected one bounded page, got {out:?}");
        };
        let frame = banana_ipc::encode(&out[0]).expect("the complete encoded nested page fits");
        assert!(frame.len() <= 4 + banana_ipc::MAX_FRAME_BYTES);
        let mut emitted_songs = Vec::new();
        let mut nested_count = 0usize;
        for item in emitted {
            match item {
                AppleBrowseItem::Shelf(shelf) => {
                    assert!(shelf.title.len() <= banana_ipc::MAX_APPLE_CARD_TEXT_BYTES);
                    assert!(shelf.items.len() <= banana_ipc::MAX_APPLE_SHELF_ITEMS);
                    nested_count += shelf.items.len();
                    for nested in &shelf.items {
                        match nested {
                            AppleBrowseItem::Card(card) => {
                                assert!(card.title.len() <= banana_ipc::MAX_APPLE_CARD_TEXT_BYTES);
                                assert!(card.subtitle.as_ref().is_some_and(|subtitle| {
                                    subtitle.len() <= banana_ipc::MAX_APPLE_CARD_TEXT_BYTES
                                }));
                            }
                            AppleBrowseItem::Song(row) => {
                                if let TrackIdentity::Catalog(id) = &row.track.identity {
                                    emitted_songs.push(id.as_str().to_owned());
                                }
                            }
                            AppleBrowseItem::Shelf(_) => panic!("no nested shelf expected"),
                        }
                    }
                }
                other => panic!("expected shelves only, got {other:?}"),
            }
        }
        assert!(nested_count < 40, "the tail was trimmed to fit the frame");
        // Only rows that actually survived the encoded-page fit were admitted to the allowlist.
        assert!(!emitted_songs.is_empty());
        assert!(emitted_songs.len() < original_songs.len());
        assert_eq!(router.apple.allowed.len(), emitted_songs.len());
        for id in &emitted_songs {
            let identity = TrackIdentity::Catalog(CatalogId::new(id).unwrap());
            assert!(
                router.apple.allowed.contains_key(&identity),
                "{id} admitted"
            );
        }
        for id in &original_songs {
            if !emitted_songs.contains(id) {
                let identity = TrackIdentity::Catalog(CatalogId::new(id).unwrap());
                assert!(
                    !router.apple.allowed.contains_key(&identity),
                    "trimmed row {id} is never admitted"
                );
            }
        }
    }

    #[test]
    fn browse_rows_queue_and_play_in_a_mixed_queue_with_local_and_soundcloud() {
        let (mut router, engine) = router();
        router.enable_soundcloud();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::LibrarySongs);
        router.relay_with_id(80, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        router.apple_event(AppleEvent::BrowsePage {
            id: 80,
            generation: 1,
            scope: 30,
            collection: browse_collection(1),
            request,
            items: vec![
                browse_song_row(
                    "w1-30-0",
                    apple("801", "Browse one"),
                    AppleRowAvailability::Playable,
                ),
                browse_song_row(
                    "w1-30-1",
                    apple("802", "Browse two"),
                    AppleRowAvailability::Playable,
                ),
            ],
            next_cursor: None,
            total: None,
        });
        // A SoundCloud link item is playing; a local row and two browse rows queue behind it.
        router.apply(Input::Command(Command::QueueSoundCloud {
            track: TrackMeta {
                identity: TrackIdentity::SoundCloud(
                    Permalink::parse("https://soundcloud.com/a/b").unwrap(),
                ),
                library_id: None,
                title: PlainText::sanitize("Widget track"),
                artist: PlainText::sanitize("Uploader"),
                album: None,
                duration_ms: None,
            },
            thumbnail_url: None,
        }));
        command(&mut router, Command::TogglePlay);
        let page_meta = |id: &str| TrackMeta {
            title: PlainText::sanitize("page title"),
            ..apple(id, "page")
        };
        // Play Next inserts right after the current item, so queue the intended order in reverse.
        command(
            &mut router,
            Command::PlayNext {
                track: page_meta("802"),
            },
        );
        command(
            &mut router,
            Command::PlayNext {
                track: page_meta("801"),
            },
        );
        command(&mut router, Command::PlayNext { track: local(1) });
        let (current, _, picks) = open(&router);
        let sc = current.expect("SoundCloud item plays");
        assert!(matches!(
            sc.entry.track.identity,
            TrackIdentity::SoundCloud(_)
        ));
        assert_eq!(picks.len(), 3);
        assert!(matches!(
            picks[0].entry.track.identity,
            TrackIdentity::Local(_)
        ));
        assert_eq!(picks[1].entry.track.title.as_str(), "Browse one");
        assert_eq!(picks[2].entry.track.title.as_str(), "Browse two");
        // The Apple engine is given the coming Apple rows, nothing current while SoundCloud owns the window.
        let window = apple_window(&mut router);
        assert!(window.current.is_none());
        // The base window's two next slots hold the local row and the first Apple row; the Apple lookahead keeps the Apple one.
        assert_eq!(
            window
                .next
                .iter()
                .flatten()
                .map(|slot| slot.track.title.as_str())
                .collect::<Vec<_>>(),
            ["Browse one"]
        );
        assert!(engine.take().iter().all(|c| match c {
            PlayerCommand::LoadWindow(window) => window.current.is_none(),
            _ => true,
        }));
        router.take_soundcloud_commands();

        // SoundCloud ends: the local row is next and goes to the local engine, then the first Apple row, then the second.
        router.report_soundcloud(PlayerReport::Ended { entry: sc.entry.id });
        router.tick(1_000);
        let (current, _, _) = open(&router);
        assert_eq!(title(current.as_ref().unwrap()), "Local 1");
        assert_eq!(
            engine.take().into_iter().rev().find_map(|c| match c {
                PlayerCommand::LoadWindow(window) => Some(
                    window
                        .current
                        .map(|slot| slot.track.title.as_str().to_owned())
                ),
                _ => None,
            }),
            Some(Some("Local 1".into()))
        );
        assert!(apple_players(&mut router).iter().all(|c| match c {
            PlayerCommand::LoadWindow(window) => window.current.is_none(),
            _ => true,
        }));
        let local_entry = current.unwrap().entry.id;
        engine.push(PlayerReport::Ended { entry: local_entry });
        router.tick(2_000);
        router.tick(3_000);
        let (current, _, _) = open(&router);
        assert_eq!(title(current.as_ref().unwrap()), "Browse one");
        let first_apple = apple_window(&mut router)
            .current
            .expect("first Apple row plays")
            .entry;
        assert!(engine.take().iter().all(|c| match c {
            PlayerCommand::LoadWindow(window) => window.current.is_none(),
            _ => true,
        }));
        // The Apple engine owns transport and plays the browse row; the second browse row is still coming up.
        router.apple_event(AppleEvent::Report(PlayerReport::Ended {
            entry: first_apple,
        }));
        router.tick(1_000);
        let (current, _, _) = open(&router);
        assert_eq!(title(current.as_ref().unwrap()), "Browse two");
        let second = apple_window(&mut router)
            .current
            .expect("second Apple row plays")
            .entry;
        assert_ne!(first_apple, second);
        // The rows never came from search or lookup: without the browse page they could not have entered the queue.
        let (mut bare, _) = self::router();
        browse_state(&mut bare, 1, AppleBrowseEnabled::CONNECTED);
        assert!(refused(
            &play_now(&mut bare, apple("801", "Browse one")),
            IpcError::NotAllowed
        ));
    }

    #[test]
    fn duplicate_browse_occurrences_keep_their_positions_and_both_queue_in_order() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(apple_ref(
                ResourceNamespace::Library,
                ResourceKind::Playlist,
                "d7",
            )),
            cursor: None,
            refresh: false,
            query: None,
        };
        router.relay_with_id(90, Inbound::AppleBrowse(request.clone()));
        assert_eq!(
            router.take_apple_requests(),
            [AppleRequest::Browse {
                id: 90,
                request: request.clone()
            }]
        );
        // One playlist with the same recording at positions 0 and 2: one playback identity, two occurrences.
        let row = |occurrence: &str, position: u32| {
            AppleBrowseItem::Song(AppleBrowseSongRow {
                occurrence_key: occurrence.into(),
                position,
                track: apple("201", "Same recording"),
                availability: AppleRowAvailability::Playable,
                art_key: None,
            })
        };
        let items = vec![
            row("o-1", 0),
            browse_song_row(
                "o-upload",
                upload_only("i.up"),
                AppleRowAvailability::UploadOnly,
            ),
            row("o-2", 2),
        ];
        let out = router.apple_event(AppleEvent::BrowsePage {
            id: 90,
            generation: 1,
            scope: 40,
            collection: CollectionScope {
                provider: ResourceProvider::AppleMusic,
                key: "c7".into(),
                revision: 1,
            },
            request,
            items: items.clone(),
            next_cursor: None,
            total: None,
        });
        let [
            Outbound::AppleBrowsePage {
                collection,
                items: shown,
                ..
            },
        ] = out.as_slice()
        else {
            panic!("{out:?}");
        };
        assert_eq!(collection.key, "c7");
        assert_eq!(collection.revision, 1);
        assert_eq!(
            serde_json::to_value(shown).unwrap(),
            serde_json::to_value(&items).unwrap()
        );
        // The occurrences have distinct occurrence keys and positions while sharing one playback identity.
        let AppleBrowseItem::Song(first) = &shown[0] else {
            panic!()
        };
        let AppleBrowseItem::Song(second) = &shown[2] else {
            panic!()
        };
        assert_ne!(first.occurrence_key, second.occurrence_key);
        assert_eq!((first.position, second.position), (0, 2));
        assert_eq!(first.track.identity, second.track.identity);
        // Acting on the second occurrence queues the same recording as its own occurrence, after the first.
        play_now(&mut router, first.track.clone());
        command(
            &mut router,
            Command::PlayNext {
                track: second.track.clone(),
            },
        );
        let (current, _, picks) = open(&router);
        let current = current.expect("first occurrence plays");
        assert_eq!(picks.len(), 1, "the second occurrence queued separately");
        assert_eq!(picks[0].entry.track.identity, second.track.identity);
        assert_ne!(
            current.entry.id, picks[0].entry.id,
            "distinct queue occurrences"
        );
        // Upload-only row was in the page but stays out of the allowlist.
        assert!(refused(
            &play_now(&mut router, upload_only("i.up")),
            IpcError::NotAllowed
        ));
    }

    #[test]
    fn cross_provider_and_cross_namespace_references_are_refused_by_the_apple_adapter() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        for detail in [
            ResourceRef {
                provider: ResourceProvider::Fixture,
                namespace: ResourceNamespace::Catalog,
                kind: ResourceKind::Playlist,
                id: "d1".into(),
            },
            ResourceRef {
                provider: ResourceProvider::OnThisPc,
                namespace: ResourceNamespace::Library,
                kind: ResourceKind::Playlist,
                id: "d1".into(),
            },
        ] {
            let out = router.relay_with_id(
                91,
                Inbound::AppleBrowse(AppleBrowseRequest {
                    view: AppleBrowseView::PlaylistTracks,
                    detail: Some(detail),
                    cursor: None,
                    refresh: false,
                    query: None,
                }),
            );
            assert_eq!(
                json_out(&out)[0]["payload"]["code"],
                serde_json::json!("invalidRequest"),
                "{out:?}"
            );
        }
        assert!(router.take_apple_requests().is_empty());
        // A shape-valid Apple reference reaches the worker, which owns handle scope checks.
        let apple_detail = apple_ref(ResourceNamespace::Library, ResourceKind::Playlist, "d7");
        let out = router.relay_with_id(
            92,
            Inbound::AppleBrowse(AppleBrowseRequest {
                view: AppleBrowseView::PlaylistTracks,
                detail: Some(apple_detail.clone()),
                cursor: None,
                refresh: false,
                query: None,
            }),
        );
        assert!(out.is_empty());
        assert_eq!(
            router.take_apple_requests(),
            [AppleRequest::Browse {
                id: 92,
                request: AppleBrowseRequest {
                    view: AppleBrowseView::PlaylistTracks,
                    detail: Some(apple_detail),
                    cursor: None,
                    refresh: false,
                    query: None,
                },
            }]
        );
    }

    #[test]
    fn a_track_from_two_browse_pages_stays_playable_until_every_scope_retires() {
        let request = browse_request(AppleBrowseView::LibrarySongs);
        let page_for_track =
            |scope: u64, request: &AppleBrowseRequest, track: TrackMeta| AppleEvent::BrowsePage {
                id: 700 + scope as u32,
                generation: 1,
                scope,
                collection: CollectionScope {
                    provider: ResourceProvider::AppleMusic,
                    key: "c1".into(),
                    revision: 1,
                },
                request: request.clone(),
                items: vec![browse_song_row(
                    &format!("w1-{scope}-0"),
                    track,
                    AppleRowAvailability::Playable,
                )],
                next_cursor: None,
                total: None,
            };

        // The same track is admitted by two pages: retiring the latest page keeps it playable through the first.
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        router.relay_with_id(700, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        router.apple_event(page_for_track(80, &request, apple("501", "Shared")));
        router.apple_event(page_for_track(81, &request, apple("501", "Shared")));
        assert!(
            router
                .apple_event(AppleEvent::BrowseScopeRetired {
                    generation: 1,
                    scope: 81,
                })
                .is_empty()
        );
        assert!(!refused(
            &play_now(&mut router, apple("501", "page meta")),
            IpcError::NotAllowed
        ));
        // Retiring the other scope removes it once no live origin remains.
        assert!(
            router
                .apple_event(AppleEvent::BrowseScopeRetired {
                    generation: 1,
                    scope: 80,
                })
                .is_empty()
        );
        assert!(refused(
            &play_now(&mut router, apple("501", "page meta")),
            IpcError::NotAllowed
        ));

        // A search admission keeps the track playable after its browse scope retires and across a generation change.
        let (mut router, _) = self::router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        router.relay_with_id(701, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        router.apple_event(page_for_track(82, &request, apple("502", "Search trusted")));
        found(&mut router, &[apple("502", "Search trusted")]);
        router.apple_event(AppleEvent::BrowseScopeRetired {
            generation: 1,
            scope: 82,
        });
        assert!(!refused(
            &play_now(&mut router, apple("502", "page meta")),
            IpcError::NotAllowed
        ));
        browse_state(&mut router, 2, AppleBrowseEnabled::CONNECTED);
        assert!(!refused(
            &play_now(&mut router, apple("502", "page meta")),
            IpcError::NotAllowed
        ));

        // A lookup admission keeps the track playable after its browse scope retires.
        let (mut router, _) = self::router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        router.relay_with_id(702, Inbound::AppleBrowse(request.clone()));
        router.take_apple_requests();
        router.apple_event(page_for_track(83, &request, apple("503", "Lookup trusted")));
        router.apple_event(AppleEvent::Tracks(vec![apple("503", "Lookup trusted")]));
        router.apple_event(AppleEvent::BrowseScopeRetired {
            generation: 1,
            scope: 83,
        });
        assert!(!refused(
            &play_now(&mut router, apple("503", "page meta")),
            IpcError::NotAllowed
        ));
    }

    #[test]
    fn browse_meta_forwards_only_live_library_playlist_cards_and_matching_collections() {
        let (mut router, _) = router();
        browse_state(&mut router, 1, AppleBrowseEnabled::CONNECTED);
        let request = browse_request(AppleBrowseView::LibraryPlaylists);
        let collection = CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: "c8".into(),
            revision: 3,
        };
        let items = vec![
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple_ref(ResourceNamespace::Library, ResourceKind::Playlist, "d7"),
                title: "List".into(),
                subtitle: None,
                track_count: None,
                catalog_id: None,
                art_key: None,
                year: None,
            }),
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple_ref(ResourceNamespace::Library, ResourceKind::Album, "d8"),
                title: "Album".into(),
                subtitle: None,
                track_count: None,
                catalog_id: None,
                art_key: None,
                year: None,
            }),
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple_ref(ResourceNamespace::Catalog, ResourceKind::Playlist, "d9"),
                title: "Catalog List".into(),
                subtitle: None,
                track_count: None,
                catalog_id: None,
                art_key: None,
                year: None,
            }),
        ];
        let page = router.apple_event(AppleEvent::BrowsePage {
            id: 201,
            generation: 1,
            scope: 61,
            collection: collection.clone(),
            request,
            items,
            next_cursor: None,
            total: Some(1245),
        });
        let [Outbound::AppleBrowsePage { total, .. }] = page.as_slice() else {
            panic!("{page:?}");
        };
        assert_eq!(*total, Some(1245));
        let meta = |resource: &str, scope: u64| AppleEvent::BrowseMeta {
            generation: 1,
            scope,
            collection: collection.clone(),
            resource_id: resource.into(),
            track_count: 12,
        };
        let out = router.apple_event(meta("d7", 61));
        assert_eq!(
            json_out(&out),
            serde_json::json!([{
                "op": "appleBrowseMeta",
                "payload": {
                    "provider": "appleMusic",
                    "generation": 1,
                    "collection": {"provider": "appleMusic", "key": "c8", "revision": 3},
                    "resource_id": "d7",
                    "track_count": 12
                }
            }])
        );
        let mut foreign = meta("d7", 61);
        if let AppleEvent::BrowseMeta { collection, .. } = &mut foreign {
            collection.revision = 4;
        }
        assert!(
            router.apple_event(foreign).is_empty(),
            "another collection revision"
        );
        assert!(router.apple_event(meta("d8", 61)).is_empty(), "album card");
        assert!(
            router.apple_event(meta("d9", 61)).is_empty(),
            "catalog playlist card"
        );
        assert!(
            router.apple_event(meta("d7", 62)).is_empty(),
            "unknown scope"
        );
        router.apple_event(AppleEvent::BrowseScopeRetired {
            generation: 1,
            scope: 61,
        });
        assert!(
            router.apple_event(meta("d7", 61)).is_empty(),
            "retired scope"
        );
    }
}
