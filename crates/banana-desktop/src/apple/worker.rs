//! The Apple worker: one thread that owns the Apple engine and the catalog. It takes the router's Apple requests and the
//! helper's notices, and hands Apple events and log lines back to the core thread.
//!
//! * Player commands go to the [`AppleEngine`]; its upcoming-item lookups and the page's searches go to the [`Catalog`],
//!   one storefront read first when the storefront is not known yet.
//! * Sign in sends `authorize`, which the router queues only for a click that carried the current one-shot value. Sign out
//!   sends `signOut`.
//! * A sign-in reads the storefront for the account evidence. There is no library read path yet, so the library
//!   fingerprint is unknown, and the router treats every later sign-in as a possible account switch (it fails closed).
//! * The current Apple item gets art: one fetch per image at a time, off this thread, into the desktop's in-memory
//!   store, reported as an `/art/` path.
//! * Search results go out at once, without art. Then a small thumbnail of each of the first [`MAX_THUMBS`] results is
//!   fetched, at most [`MAX_BACKGROUND_ART_DOWNLOADS`] at a time and never more than [`MAX_BACKGROUND_ART_QUEUE`]
//!   waiting, and each one is reported on its own as a `SearchArt` event that names the query and the track. Search,
//!   artist and browse covers share this background scheduler. A cover has the size of the now
//!   playing art, so the song that plays from a result reuses it without a second download.
//! * An artist page (`Artist` request) is one catalog read of the artist with its top songs and full albums. The page goes
//!   out at once, without pictures; then the artist's picture, each album's cover and each song's cover are fetched with the
//!   same bounded thumbnail downloads and reported one by one as `ArtistArt` events that name the request, the kind and the
//!   id. After a search, one or two songs lookups that ask Apple for the artists give each result its artist, reported as
//!   `TrackArtists`.
//! * W9: after `Recovering` or `Unavailable` the supervisor's new diagnostics lines go to the local log, never to an event.
//! * Logs carry names and codes only. A notice, a helper message or a response is never formatted into a log line.

use super::catalog::{
    Catalog, CatalogError, MAX_IN_FLIGHT, MAX_LOOKUP_IDS, MAX_SEARCH_LIMIT, Pending,
};
use super::engine::{AppleEngine, EngineOut, HelperPort};
use crate::art::{ArtKind, Held, MemoryArt};
use banana_api::apple_json::{
    self, AppleArtist, AppleSong, ArtworkTemplate, BrowseItem, BrowsePage, BrowseTrack,
    LibraryAlbumsPage, LibraryArtistsPage, LibraryPlaylistsPage, LibrarySong, LibrarySongsPage,
    RecommendationsPage, SearchPage, SongList, TrackPage,
};

use banana_apple::art::{ArtFetcher, MAX_ART_BYTES, MAX_HIRES_ART_BYTES, hires_url, sniff};
use banana_apple::machine::Status;
use banana_apple::protocol::{ArtworkUrl, AuthState, Command as HelperCommand, Event, NowPlaying};
use banana_apple::supervisor::Notice;
use banana_core::account::AccountEvidence;
use banana_core::ids::{CatalogId, EntryId, LibraryId, SourceId, StorefrontId, TrackIdentity};
use banana_core::player::WindowRev;
use banana_core::track::{PlainText, TrackMeta};
use banana_host::{AppleAccount, AppleEvent, AppleRequest};
use banana_ipc::{
    AppleAlbum, AppleArtistCredit, AppleArtistFailure, AppleBrowseArtKey, AppleBrowseCard,
    AppleBrowseEnabled, AppleBrowseFailure, AppleBrowseItem, AppleBrowseRequest, AppleBrowseShelf,
    AppleBrowseSongRow, AppleBrowseView, AppleMixFailure, AppleRowAvailability, AppleSimilarArtist,
    AppleSongYear, ArtistArtKind, CollectionScope, MAX_APPLE_BROWSE_ROWS,
    MAX_APPLE_CARD_TEXT_BYTES, MAX_APPLE_MIX_SIMILAR, MAX_APPLE_MIX_TRACKS,
    MAX_APPLE_SEARCH_SHELF_ITEMS, MAX_APPLE_SHELF_ITEMS, ResourceKind, ResourceNamespace,
    ResourceProvider, ResourceRef,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// How often the worker looks at its waiting catalog requests and the engine's scrub timer.
const POLL: Duration = Duration::from_millis(50);

/// How many results of one search get a thumbnail: the first ones, which are the ones in view.
pub(crate) const MAX_THUMBS: usize = 25;
/// How many background cover downloads run at once: search, artist and browse covers share these slots.
pub(crate) const MAX_BACKGROUND_ART_DOWNLOADS: usize = 4;
/// How many background cover sources may wait for a free thread. Sized to hold a Home feed plus several followed library
/// pages so a normal Home load is never evicted by sidebar playlist covers; still bounded. When search or artist covers
/// are waiting, oldest browse covers drop before them.
pub(crate) const MAX_BACKGROUND_ART_QUEUE: usize = 320;
/// How many items of one browse page may carry an art key and cover source, flattened in display order. A Home page
/// has up to five visible shelves of six preview cards each, so 36 covers fit every preview card without spending
/// slots on the hidden tail of a shelf.
pub(crate) const MAX_BROWSE_ART_REFS: usize = 36;
/// Covers recorded for one search page: four kinds of up to 15 results each, in display order.
pub(crate) const MAX_SEARCH_ART_REFS: usize = 60;
/// How many preview cards one shelf shows at most (matching the UI's `SHELF_MAX`): only these first items of a shelf
/// get a cover ref, so a shelf's hidden tail cannot starve later shelves.
pub(crate) const BROWSE_SHELF_ART_COLS: usize = 6;
/// The side of a cover, in pixels. The same as the player's now playing art, so one download serves both.
const THUMB_EDGE: u16 = 300;
/// Editorial artist art asks for its own rendition instead of stretching a 300 px thumbnail: a wide JPEG banner for the
/// header band and a transparent PNG wordmark whose width fits the heading. Templates that cannot supply those
/// renditions safely are left to the plain avatar and visible name fallback.
const EDITORIAL_BANNER_BOX: (u16, u16) = (1200, 420);
const EDITORIAL_LOGO_BOX: (u16, u16) = (800, 240);
/// The largest cover kept for search rows, artist pages and browse pages. Playback art has its own larger limit.
pub(crate) const COVER_MAX_BYTES: u64 = 256 * 1024;

/// Messages into the worker.
#[derive(Debug)]
pub(crate) enum WorkerMsg {
    Requests(Vec<AppleRequest>),
    /// A notice the catalog did not take (everything but its own answers).
    Notice(Notice),
    /// An art fetch finished: the route path, or `None` when the image could not be used or the account epoch moved on
    /// while it ran.
    Art {
        entry: EntryId,
        source: String,
        epoch: u64,
        path: Option<String>,
    },
    /// A search thumbnail download finished: the route path, or `None` when the image could not be used or the account
    /// epoch moved on while it ran.
    Thumb {
        source: String,
        epoch: u64,
        path: Option<String>,
    },
    /// A high-resolution cover download finished.
    HiRes(HiResDone),
    /// The supervisor minted a developer token for a helper (at start, on renewal, or a rotated one): its time left.
    TokenLifetime(Duration),
    Stop,
}

/// A finished high-resolution cover download, with the account generation and store epoch that started it.
#[derive(Debug)]
pub(crate) struct HiResDone {
    pub(crate) generation: u32,
    pub(crate) epoch: u64,
    /// The derived high-resolution address, which is also its key in the store.
    pub(crate) source: String,
    /// The image type and bytes, or `None` when the download could not be used.
    pub(crate) image: Option<(ArtKind, Vec<u8>)>,
}

/// What the worker hands to the core thread.
#[derive(Debug, PartialEq)]
pub(crate) enum WorkerOut {
    Event(AppleEvent),
    /// A line for the local log only (stderr), never for the page.
    Log(String),
}

/// Downloads, checks and stores artwork. The real one is the banana-apple fetcher with the desktop's in-memory store.
pub(crate) struct ArtPipe {
    pub(crate) fetcher: Arc<dyn ArtFetcher>,
    pub(crate) store: Arc<MemoryArt>,
}

impl ArtPipe {
    /// The image's `/art/` path, or `None` when it could not be fetched, is not a JPEG or PNG within the size limit, or
    /// the account cleanup epoch moved on while the download ran.
    fn fetch(&self, url: &ArtworkUrl, epoch: u64) -> Option<String> {
        self.fetch_with(url, MAX_ART_BYTES, move |store, source, kind, bytes| {
            store.insert_at(epoch, source, kind, bytes)
        })
    }

    /// Like [`ArtPipe::fetch`], for a search, artist or browse cover: the shared cover byte limit and list.
    fn fetch_thumb(&self, url: &ArtworkUrl, epoch: u64) -> Option<String> {
        self.fetch_with(url, COVER_MAX_BYTES, move |store, source, kind, bytes| {
            store.insert_thumb_at(epoch, source, kind, bytes)
        })
    }

    fn fetch_with(
        &self,
        url: &ArtworkUrl,
        limit: u64,
        put: impl FnOnce(&MemoryArt, &str, ArtKind, Vec<u8>) -> Option<String>,
    ) -> Option<String> {
        let bytes = self.fetcher.fetch(url).ok()?;
        if bytes.len() as u64 > limit {
            return None;
        }
        let kind = match sniff(&bytes)? {
            banana_apple::art::ArtKind::Jpeg => ArtKind::Jpeg,
            banana_apple::art::ArtKind::Png => ArtKind::Png,
        };
        // Stored under the canonical source key, so a cover resolved by Rust and a playback URL resolved by the helper
        // find the same image even when their raw URL strings differ. The address it came from is kept beside it, so a
        // large cover can be derived for the path the page shows.
        let path = put(&self.store, &art_source_key(url), kind, bytes)?;
        self.store.set_origin(&path, url.as_str());
        Some(path)
    }

    /// A high-resolution cover: its type and bytes, or `None` when it could not be fetched or is not a JPEG or PNG within
    /// [`MAX_HIRES_ART_BYTES`]. The worker stores it only while the account that asked is still the current one.
    fn fetch_hires(&self, url: &ArtworkUrl) -> Option<(ArtKind, Vec<u8>)> {
        let bytes = self.fetcher.fetch_hires(url).ok()?;
        if bytes.len() as u64 > MAX_HIRES_ART_BYTES {
            return None;
        }
        let kind = match sniff(&bytes)? {
            banana_apple::art::ArtKind::Jpeg => ArtKind::Jpeg,
            banana_apple::art::ArtKind::Png => ArtKind::Png,
        };
        Some((kind, bytes))
    }
}

/// How many high-resolution sources that could not be used are remembered, so the page asking again does not download
/// them again. Cleared with the account.
pub(crate) const MAX_HIRES_FAILED: usize = 64;

/// Who is waiting for a downloaded cover: a search result row, an item of an artist page or a browse row or card.
#[derive(Clone, Debug, PartialEq, Eq)]
enum ArtWaiter {
    /// The cover of one result of the search with this id.
    Search { query_id: u32, id: CatalogId },
    /// The picture of the artist, one album or one song on the page of this request.
    Artist {
        request: u32,
        kind: ArtistArtKind,
        id: CatalogId,
    },
    /// The cover of one browse row or card, scoped to its account generation, collection and page scope.
    Browse {
        generation: u64,
        collection: CollectionScope,
        scope: u64,
        art_key: AppleBrowseArtKey,
        resource_id: String,
    },
}

impl ArtWaiter {
    fn event(self, path: String) -> AppleEvent {
        match self {
            Self::Search { query_id, id } => AppleEvent::SearchArt { query_id, id, path },
            Self::Artist { request, kind, id } => AppleEvent::ArtistArt {
                request,
                kind,
                id,
                path,
            },
            Self::Browse {
                generation,
                collection,
                scope,
                art_key,
                resource_id,
            } => AppleEvent::BrowseArt {
                generation,
                collection,
                scope,
                art_key,
                resource_id,
                path,
            },
        }
    }
}

/// A waiter together with the account/store epoch that asked for it and the URL it asked for. An obsolete completion
/// may only consume waiters of its own epoch; current waiters survive and are scheduled with their own requested URL.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingArt {
    epoch: u64,
    url: ArtworkUrl,
    waiter: ArtWaiter,
}

/// Catalog slots that the optional artist lookups after a search leave free.
const ARTIST_REF_RESERVE: usize = 2;
/// Bounded queue of artist pages whose optional extras could not start because the catalog was busy.
const MAX_QUEUED_ARTIST_EXTRAS: usize = 8;

/// One playback lookup waiting for a shared catalog slot: account generation, window revision and entry/queries.
type DeferredLookup = (u32, WindowRev, Vec<(EntryId, String)>);

/// One artist core page waiting for a free optional-views read. `plain` asks for the extras without the editorial
/// artwork extension after Apple refused it, keeping latest release and similar artists.
struct QueuedArtistExtras {
    request: u32,
    deadline: Instant,
    page: Box<AppleArtist>,
    plain: bool,
}

/// One Banana Similar artists mix being built: the seed artist's top songs and, after each similar artist's top songs
/// answer, that artist's songs as one band. One mix runs at a time and reads only documented artist views.
struct MixJob {
    request: u32,
    deadline: Instant,
    seed_songs: Vec<TrackMeta>,
    similar: VecDeque<CatalogId>,
    bands: Vec<Vec<TrackMeta>>,
}

/// The read a mix job is waiting for.
enum MixPhase {
    Extras,
    SeedSongs,
    Similar(CatalogId),
}

/// How long one mix may take before it goes out with the bands already gathered.
const MIX_BUDGET: Duration = Duration::from_secs(12);
/// The most song-to-artist links the worker remembers (and song ids it has asked about). Past this the memory starts over;
/// a song asked about again only costs one more lookup.
const MAX_ARTIST_LINKS: usize = 4096;

/// A catalog request waiting for its answer.
enum Waiting {
    /// A storefront read, with the account generation it was asked in.
    Storefront(u32, Pending<StorefrontId>, AfterStorefront),
    Search(u32, Pending<SongList>),
    /// The core page of an artist (top songs and albums, or only the top songs when that is all the helper could carry), for
    /// the `Artist` request with this id.
    Artist(u32, ArtistRead, CatalogId, Instant, Pending<AppleArtist>),
    /// The optional views of a page whose core arrived: the latest release and the similar artists. The page goes out when
    /// this read settles, with them or, when it fails, without them. The flag marks a plain retry after Apple refused
    /// the editorial artwork extension.
    ArtistExtras(u32, Instant, Box<AppleArtist>, Pending<AppleArtist>, bool),
    /// One read of the active Similar artists mix: extras first, then the seed artist's songs, then each similar artist's.
    Mix(MixPhase, Pending<AppleArtist>),
    /// Songs asked for with their artists, to name the artist of search results and browse rows. Holds the ids asked,
    /// so a failed lookup can be asked again later.
    Artists(Vec<CatalogId>, Pending<SongList>),
    /// A playback lookup, with the account generation it was asked in.
    Lookup(u32, WindowRev, Vec<(EntryId, String)>, Pending<SongList>),
    /// The library read for the evidence of a sign-in in this storefront.
    Library(StorefrontId, Pending<Option<String>>),
}

/// Which core read an artist page waits for: the full one, or the smaller one that follows a read the helper found too large.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtistRead {
    Full,
    SongsOnly,
}

/// What a storefront read was for.
enum AfterStorefront {
    Account,
    Search(u32, String),
    Artist(u32, CatalogId, Instant),
    Mix {
        request: u32,
        artist: CatalogId,
        started: Instant,
    },
    Lookup(u32, WindowRev, Vec<(EntryId, String)>),
    Browse(u32, AppleBrowseRequest),
}

// ---------- Apple Music Home and Library browse (slice 2) ----------

/// Memory-only budgets. At most sixteen collections, eight page records per collection (200 rows, matching the page's
/// list cap), and one byte budget shared across all cached pages regardless of how many page records they fill.
pub(crate) const MAX_BROWSE_COLLECTIONS: usize = 16;
pub(crate) const MAX_BROWSE_PAGES_PER_COLLECTION: usize = 8;
pub(crate) const BROWSE_CACHE_BYTES: usize = 512 * 1024;
/// Background collection reads use at most two of the four shared catalog slots.
pub(crate) const MAX_BROWSE_IN_FLIGHT: usize = 2;
/// Most accepted browse jobs waiting for a slot or coalesced at once.
pub(crate) const MAX_BROWSE_JOBS: usize = 8;
/// Most waiters one pending browse read may coalesce, including the request that started it.
pub(crate) const MAX_BROWSE_WAITERS: usize = 8;
/// Default page size; clamped to each endpoint's own limit before it is sent.
pub(crate) const BROWSE_PAGE_ROWS: usize = 25;
/// Attempts per page request: the first try and at most two retries.
pub(crate) const BROWSE_MAX_ATTEMPTS: u8 = 3;

/// Timings a worker uses for browse cooldowns and retry backoff. Tests shorten these; production keeps the defaults.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BrowsePolicy {
    pub(crate) load_more_cooldown: Duration,
    pub(crate) refresh_cooldown: Duration,
    pub(crate) retry_base: Duration,
    pub(crate) max_attempts: u8,
    /// The least time between the starts of two background playlist count pages.
    pub(crate) count_pace: Duration,
}

impl Default for BrowsePolicy {
    fn default() -> Self {
        Self {
            load_more_cooldown: Duration::from_millis(250),
            refresh_cooldown: Duration::from_millis(1_000),
            retry_base: Duration::from_millis(100),
            max_attempts: BROWSE_MAX_ATTEMPTS,
            count_pace: PLAYLIST_COUNT_PACE,
        }
    }
}

/// How long an artist page may take. The page's own timer ends the request after 15 seconds, so everything the worker adds on
/// top of the core read is held to a budget inside that: a valid core page always goes out before the page gives up.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ArtistPolicy {
    /// From the request to the last moment the worker still waits for anything but the core: after it, a core page that is
    /// held goes out as it is and no smaller read is started.
    pub(crate) page_budget: Duration,
    /// The most the optional views get once the core has arrived.
    pub(crate) extras_wait: Duration,
}

impl Default for ArtistPolicy {
    fn default() -> Self {
        Self {
            page_budget: Duration::from_secs(12),
            extras_wait: Duration::from_secs(5),
        }
    }
}

/// What a host-issued opaque detail reference points at in the worker. Built only from validated parser ids.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum DetailTarget {
    LibraryPlaylist(String),
    CatalogPlaylist(String),
    LibraryAlbum(String),
    CatalogAlbum(String),
    LibraryArtist(String),
    RecommendationGroup(String),
    /// A catalog artist of a search page. An identity handle only: the page opens the artist with `appleArtist` and
    /// its catalog id, so no browse view reads it.
    CatalogArtist(String),
    /// One kind's shelf of a search page (`songs`, `artists`, `albums`, `playlists`). Never read on its own.
    SearchShelf(&'static str),
}

impl DetailTarget {
    /// The view that may read this target. Any other view naming the reference is rejected as cross-resource.
    fn view(&self) -> AppleBrowseView {
        match self {
            Self::LibraryPlaylist(_) | Self::CatalogPlaylist(_) => AppleBrowseView::PlaylistTracks,
            Self::LibraryAlbum(_) | Self::CatalogAlbum(_) => AppleBrowseView::AlbumTracks,
            Self::LibraryArtist(_) | Self::CatalogArtist(_) => AppleBrowseView::ArtistAlbums,
            Self::RecommendationGroup(_) => AppleBrowseView::Recommendations,
            Self::SearchShelf(_) => AppleBrowseView::Search,
        }
    }

    /// Whether a browse read may open this target. Search identities and shelves cannot.
    fn readable(&self) -> bool {
        !matches!(self, Self::CatalogArtist(_) | Self::SearchShelf(_))
    }

    /// The provider, namespace and kind a typed reference to this target carries. Library and catalog namespaces
    /// stay distinct even when the resource kind and raw ID text are the same.
    fn reference_kind(&self) -> (ResourceNamespace, ResourceKind) {
        match self {
            Self::LibraryPlaylist(_) => (ResourceNamespace::Library, ResourceKind::Playlist),
            Self::CatalogPlaylist(_) => (ResourceNamespace::Catalog, ResourceKind::Playlist),
            Self::LibraryAlbum(_) => (ResourceNamespace::Library, ResourceKind::Album),
            Self::CatalogAlbum(_) => (ResourceNamespace::Catalog, ResourceKind::Album),
            Self::LibraryArtist(_) => (ResourceNamespace::Library, ResourceKind::Artist),
            Self::RecommendationGroup(_) => (ResourceNamespace::Catalog, ResourceKind::Shelf),
            Self::CatalogArtist(_) => (ResourceNamespace::Catalog, ResourceKind::Artist),
            Self::SearchShelf(_) => (ResourceNamespace::Catalog, ResourceKind::Shelf),
        }
    }

    fn reference(&self, handle: &str) -> ResourceRef {
        let (namespace, kind) = self.reference_kind();
        ResourceRef {
            provider: ResourceProvider::AppleMusic,
            namespace,
            kind,
            id: handle.to_owned(),
        }
    }
}

/// One collection a page chain belongs to. Refresh replaces only the chain of its own key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum BrowseCollectionKey {
    Recommendations,
    RecommendationShelf(String),
    Recent,
    LibrarySongs,
    LibraryAlbums,
    LibraryArtists,
    LibraryPlaylists,
    Tracks(DetailTarget),
    /// One catalog search, by its normalized term (trimmed, inner whitespace collapsed, lowercased).
    Search(String),
}

/// The cache key of a search term: trimmed, inner whitespace collapsed to one space, lowercased. Apple's search is not
/// case sensitive, so `His  World` and `his world` share one cached page. Lowercasing can lengthen a few letters, so the
/// key is cut back at a character boundary to the query bound the page was held to.
pub(crate) fn search_key(term: &str) -> String {
    let mut key = term
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if key.len() > banana_ipc::MAX_APPLE_SEARCH_QUERY_BYTES {
        let mut end = banana_ipc::MAX_APPLE_SEARCH_QUERY_BYTES;
        while !key.is_char_boundary(end) {
            end -= 1;
        }
        key.truncate(end);
        key.truncate(key.trim_end().len());
    }
    key
}

/// A detail reference issued by the worker, tied to the account generation and the collection that showed the card.
#[derive(Clone, Debug)]
struct DetailRefRecord {
    target: DetailTarget,
    generation: u64,
    owner: BrowseCollectionKey,
    owner_scope: u64,
}

/// A cursor issued with a page. Kept in the worker, tied to endpoint/collection/revision/offset/storefront/generation.
/// The continuation position is the page's own `offset`, independent of how many page records the cache holds now.
#[derive(Clone, Debug)]
struct CursorRecord {
    generation: u64,
    key: BrowseCollectionKey,
    revision: u64,
    offset: u32,
    storefront: String,
}

/// One cover source of a cached browse page: the opaque key the page carried, the scoped resource id it covers and the
/// resolved 300 px source. Keeping the ordered records lets a cached page be served again with the same keys and its
/// store-missing covers re-queued.
#[derive(Clone, Debug)]
struct BrowseArtRef {
    art_key: AppleBrowseArtKey,
    resource_id: String,
    source: ArtworkUrl,
}

/// Fixed struct overhead charged per retained [`BrowseArtRef`] against [`BROWSE_CACHE_BYTES`], plus the bytes of its
/// key, resource id and source URL. Keeps art metadata inside the same page budget as the serialized items.
pub(crate) const BROWSE_ART_REF_OVERHEAD_BYTES: usize = std::mem::size_of::<BrowseArtRef>();

/// Bytes charged to the browse cache for one page's retained art-ref metadata.
fn browse_art_refs_bytes(refs: &[BrowseArtRef]) -> usize {
    refs.iter().fold(0usize, |total, art_ref| {
        total
            .saturating_add(BROWSE_ART_REF_OVERHEAD_BYTES)
            .saturating_add(art_ref.art_key.as_str().len())
            .saturating_add(art_ref.resource_id.len())
            .saturating_add(art_ref.source.as_str().len())
    })
}

/// Builds one page's art keys and records in display order: list rows and cards get the next index, and on Home each
/// shelf only lends its first [`BROWSE_SHELF_ART_COLS`] preview items, up to [`MAX_BROWSE_ART_REFS`] in the page. Items
/// without a usable artwork template still take their display position but carry no key.
struct BrowseArtCollector {
    scope: u64,
    next_index: usize,
    refs: Vec<BrowseArtRef>,
    /// The most covers this page may record: [`MAX_BROWSE_ART_REFS`], or [`MAX_SEARCH_ART_REFS`] for a search page.
    cap: usize,
}

impl BrowseArtCollector {
    fn new(scope: u64) -> Self {
        Self::with_cap(scope, MAX_BROWSE_ART_REFS)
    }

    fn with_cap(scope: u64, cap: usize) -> Self {
        Self {
            scope,
            next_index: 0,
            refs: Vec::new(),
            cap,
        }
    }

    fn record(
        &mut self,
        template: Option<&ArtworkTemplate>,
        resource_id: &str,
    ) -> Option<AppleBrowseArtKey> {
        let index = self.next_index;
        self.next_index += 1;
        if index >= self.cap {
            return None;
        }
        let source = thumb_source(template)?;
        let art_key = AppleBrowseArtKey::new(format!("b{:x}-{}", self.scope, index))?;
        self.refs.push(BrowseArtRef {
            art_key: art_key.clone(),
            resource_id: resource_id.to_owned(),
            source,
        });
        Some(art_key)
    }
}

/// One cached page record and the opaque cursor that leads to the next page.
#[derive(Clone, Debug)]
struct CachedPage {
    offset: u32,
    items: Vec<AppleBrowseItem>,
    next_cursor: Option<String>,
    next_offset: Option<u32>,
    scope: u64,
    bytes: usize,
    art_refs: Vec<BrowseArtRef>,
    total: Option<u32>,
}

/// A bounded background count read for one library playlist card that came without Apple's trackCount. Reads at most
/// ten 100-track pages and reports a count only when the list is exhausted within that bound.
pub(crate) const PLAYLIST_COUNT_PAGE_LIMIT: u8 = 100;
pub(crate) const PLAYLIST_COUNT_MAX_PAGES: u8 = 10;
pub(crate) const PLAYLIST_COUNT_MAX_SONGS: u32 = 1000;
pub(crate) const PLAYLIST_COUNT_JOBS: usize = 256;
/// The least time between the starts of two background count pages.
pub(crate) const PLAYLIST_COUNT_PACE: Duration = Duration::from_millis(400);

#[derive(Debug)]
struct PlaylistCountJob {
    generation: u64,
    scope: u64,
    collection: CollectionScope,
    resource_id: String,
    playlist_id: LibraryId,
    offset: u32,
    pages: u8,
    count: u32,
    attempt: u8,
    pending: Option<Pending<TrackPage>>,
}

/// The worker's memory-only state for one collection.
#[derive(Clone, Debug)]
struct CollectionRecord {
    /// Opaque provider collection key number, stable across refresh of the same collection key.
    id: u64,
    generation: u64,
    revision: u64,
    pages: VecDeque<CachedPage>,
    bytes: usize,
    last_loaded_at: Option<Duration>,
    last_refresh_at: Option<Duration>,
    last_used: u64,
}

impl CollectionRecord {
    fn new(generation: u64, revision: u64, id: u64) -> Self {
        Self {
            id,
            generation,
            revision,
            pages: VecDeque::new(),
            bytes: 0,
            last_loaded_at: None,
            last_refresh_at: None,
            last_used: 0,
        }
    }

    fn scope(&self) -> CollectionScope {
        CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: format!("c{}", self.id),
            revision: self.revision,
        }
    }
}

/// The typed result of one browse read.
enum BrowseOutcome {
    Recommendations(RecommendationsPage),
    Mixed(BrowsePage),
    LibrarySongs(LibrarySongsPage),
    LibraryAlbums(LibraryAlbumsPage),
    LibraryArtists(LibraryArtistsPage),
    LibraryPlaylists(LibraryPlaylistsPage),
    Tracks(TrackPage),
    Search(SearchPage),
}

/// One in-flight or queued browse read. `waiters` are the coalesced inbound ids that all receive the page.
enum BrowsePending {
    Recommendations(Pending<RecommendationsPage>),
    RecommendationContents(Pending<BrowsePage>),
    RecentPlayed(Pending<BrowsePage>),
    LibrarySongs(Pending<LibrarySongsPage>),
    LibraryAlbums(Pending<LibraryAlbumsPage>),
    LibraryArtists(Pending<LibraryArtistsPage>),
    LibraryPlaylists(Pending<LibraryPlaylistsPage>),
    Tracks(Pending<TrackPage>),
    Search(Pending<SearchPage>),
}

impl BrowsePending {
    fn try_result(&self) -> Option<Result<BrowseOutcome, CatalogError>> {
        match self {
            Self::Recommendations(p) => p
                .try_result()
                .map(|r| r.map(BrowseOutcome::Recommendations)),
            Self::RecommendationContents(p) | Self::RecentPlayed(p) => {
                p.try_result().map(|r| r.map(BrowseOutcome::Mixed))
            }
            Self::LibrarySongs(p) => p.try_result().map(|r| r.map(BrowseOutcome::LibrarySongs)),
            Self::LibraryAlbums(p) => p.try_result().map(|r| r.map(BrowseOutcome::LibraryAlbums)),
            Self::LibraryArtists(p) => p.try_result().map(|r| r.map(BrowseOutcome::LibraryArtists)),
            Self::LibraryPlaylists(p) => p
                .try_result()
                .map(|r| r.map(BrowseOutcome::LibraryPlaylists)),
            Self::Tracks(p) => p.try_result().map(|r| r.map(BrowseOutcome::Tracks)),
            Self::Search(p) => p.try_result().map(|r| r.map(BrowseOutcome::Search)),
        }
    }
}

/// One coalesced request waiting on a browse job. Each waiter keeps its own detail reference so a reply echoes the
/// exact handle that request carried even when another page's handle resolves to the same target.
#[derive(Clone, Debug)]
struct BrowseWaiter {
    id: u32,
    detail: Option<ResourceRef>,
}

struct BrowseJob {
    /// The active request id: the first inbound id that started this read. A late completion must still match it.
    active_id: u32,
    waiters: Vec<BrowseWaiter>,
    template: AppleBrowseRequest,
    refresh: bool,
    generation: u64,
    key: BrowseCollectionKey,
    revision: u64,
    scope: u64,
    offset: u32,
    limit: u8,
    attempt: u8,
    pending: Option<BrowsePending>,
    in_flight: bool,
    not_before: Duration,
}

/// All browse state of the worker. Memory-only and cleared on every account generation change.
struct Browse {
    generation: u64,
    connected: bool,
    evidence: Option<AccountEvidence>,
    collections: HashMap<BrowseCollectionKey, CollectionRecord>,
    cursors: HashMap<String, CursorRecord>,
    detail_refs: HashMap<String, DetailRefRecord>,
    targets: HashMap<DetailTarget, String>,
    jobs: Vec<BrowseJob>,
    /// Bounded background playlist count reads for cards without Apple's count.
    counts: Vec<PlaylistCountJob>,
    /// Stable `generation:library-playlist-id` keys whose count was asked for; an opaque card handle changes on
    /// refresh, the library id does not.
    count_seen: HashSet<String>,
    /// Counts learned from complete, all-song playlist reads, by the same stable key, so a refreshed page gets its
    /// count without reading the playlist again.
    count_values: HashMap<String, u32>,
    /// While set, no count read starts before this instant (rate limit or server refusal backoff).
    counts_not_before: Option<Duration>,
    /// The next count page starts no sooner than this (the steady pace); answers are still collected meanwhile.
    counts_next_start: Option<Duration>,
    /// Consecutive 429/5xx count failures; grows the shared pause and resets on a successful page.
    count_failures: u8,
    /// Inbound ids still waiting for an answer from an active job.
    active_ids: HashSet<u32>,
    next_handle: u64,
    next_scope: u64,
    next_collection_id: u64,
    total_bytes: usize,
    lru_tick: u64,
    policy: BrowsePolicy,
}

impl Default for Browse {
    fn default() -> Self {
        Self {
            generation: 0,
            connected: false,
            evidence: None,
            collections: HashMap::new(),
            cursors: HashMap::new(),
            detail_refs: HashMap::new(),
            targets: HashMap::new(),
            jobs: Vec::new(),
            counts: Vec::new(),
            count_seen: HashSet::new(),
            count_values: HashMap::new(),
            counts_not_before: None,
            counts_next_start: None,
            count_failures: 0,
            active_ids: HashSet::new(),
            next_handle: 1,
            next_scope: 1,
            next_collection_id: 1,
            total_bytes: 0,
            lru_tick: 0,
            policy: BrowsePolicy::default(),
        }
    }
}

impl Browse {
    fn enabled(&self) -> AppleBrowseEnabled {
        if self.connected {
            AppleBrowseEnabled::CONNECTED
        } else {
            AppleBrowseEnabled::NONE
        }
    }

    fn handle(&mut self, prefix: &str) -> String {
        let n = self.next_handle;
        self.next_handle += 1;
        format!("{prefix}{n}")
    }

    fn scope(&mut self) -> u64 {
        let n = self.next_scope;
        self.next_scope += 1;
        n
    }

    fn collection_id(&mut self) -> u64 {
        let n = self.next_collection_id;
        self.next_collection_id += 1;
        n
    }

    fn touch(&mut self, key: &BrowseCollectionKey) {
        let tick = self.lru_tick + 1;
        self.lru_tick = tick;
        if let Some(c) = self.collections.get_mut(key) {
            c.last_used = tick;
        }
    }

    /// Drops every cursor, detail reference and page of a collection (its scopes are returned so the caller can tell the
    /// host to retire their allowlist entries).
    fn clear_collection(&mut self, key: &BrowseCollectionKey) -> Vec<u64> {
        let Some(mut collection) = self.collections.remove(key) else {
            return Vec::new();
        };
        let mut scopes = Vec::new();
        while let Some(page) = collection.pages.pop_front() {
            scopes.push(page.scope);
            self.total_bytes = self.total_bytes.saturating_sub(page.bytes);
            if let Some(cursor) = &page.next_cursor {
                self.cursors.remove(cursor);
            }
            self.drop_detail_refs(key, page.scope);
        }
        self.cursors.retain(|_, c| &c.key != key);
        self.drop_count_jobs_for_scopes(&scopes);
        scopes
    }

    /// Drops queued count jobs belonging to retired/changed page scopes, forgetting their seen keys when no count was
    /// learned yet so a fresh page can ask once. A refusal-cleared queue keeps its seen keys because it does not pass
    /// through here.
    fn drop_count_jobs_for_scopes(&mut self, scopes: &[u64]) {
        let mut dropped = Vec::new();
        self.counts.retain(|job| {
            if scopes.contains(&job.scope) {
                dropped.push(playlist_count_key(job.generation, job.playlist_id.as_str()));
                false
            } else {
                true
            }
        });
        for key in dropped {
            if !self.count_values.contains_key(&key) {
                self.count_seen.remove(&key);
            }
        }
    }

    /// Keeps only count jobs whose scope is live in the current generation, forgetting seen keys of jobs that never
    /// produced a count so a later page can ask again.
    fn retain_live_count_jobs(&mut self, generation: u64, live_scopes: &HashSet<u64>) {
        let mut dropped = Vec::new();
        self.counts.retain(|job| {
            if job.generation == generation && live_scopes.contains(&job.scope) {
                true
            } else {
                dropped.push(playlist_count_key(job.generation, job.playlist_id.as_str()));
                false
            }
        });
        for key in dropped {
            if !self.count_values.contains_key(&key) {
                self.count_seen.remove(&key);
            }
        }
    }

    fn drop_detail_refs(&mut self, owner: &BrowseCollectionKey, owner_scope: u64) {
        let stale: Vec<String> = self
            .detail_refs
            .iter()
            .filter(|(_, r)| &r.owner == owner && r.owner_scope == owner_scope)
            .map(|(name, _)| name.clone())
            .collect();
        for name in stale {
            if let Some(record) = self.detail_refs.remove(&name)
                && self.targets.get(&record.target) == Some(&name)
            {
                self.targets.remove(&record.target);
            }
        }
    }
}

pub(crate) struct Worker<P: HelperPort> {
    engine: AppleEngine,
    port: P,
    catalog: Catalog,
    /// The supervisor's diagnostics ring, read after a failure.
    diagnostics: Box<dyn FnMut() -> Vec<String> + Send>,
    logged_diagnostics: Vec<String>,
    art: Arc<ArtPipe>,
    /// Canonical keys of the sources with an active foreground `apple-art` fetch.
    art_in_flight: HashSet<String>,
    /// Background cover sources waiting for a free thread, oldest first.
    art_queue: VecDeque<ArtworkUrl>,
    /// Who wants each background cover source that is queued, downloading, or being downloaded for the playing song: a
    /// source is downloaded once, however many search rows, artist page items, browse items or the playing song name it.
    /// Each waiter remembers the store epoch that asked for it, so obsolete completions cannot consume current waiters.
    art_waiters: HashMap<String, Vec<PendingArt>>,
    /// The background cover sources downloading now.
    art_running: HashSet<String>,
    /// The playing item that asked for a source whose background download is already running: it takes that download's
    /// image, or fetches the image itself when the cover could not be used. The value keeps the entry and the URL the
    /// playing item asked for so a failed cover can fall back to the larger fetch.
    play_after_thumb: HashMap<String, (EntryId, ArtworkUrl)>,
    /// Art threads report back through this.
    tx: Sender<WorkerMsg>,
    /// Test hook: thread names that fail to start.
    #[cfg(test)]
    fail_spawn: Vec<&'static str>,
    storefront: Option<StorefrontId>,
    waiting: Vec<Waiting>,
    /// Artist pages waiting for a catalog slot to read their optional views; cleared with the account.
    queued_artist_extras: VecDeque<QueuedArtistExtras>,
    /// The one Similar artists mix being built, cleared with the account.
    mix: Option<MixJob>,
    /// Playback lookups waiting for a shared catalog slot instead of failing when background work fills all four.
    deferred_lookups: VecDeque<DeferredLookup>,
    /// Changes whenever the account may have changed (sign out, a new sign-in, an expired authorization, a helper
    /// replacement). Playback lookups, storefront evidence reads, searches, artist pages and browse state all carry
    /// or derive from this one generation, so work that belongs to an older account is never reported or cached.
    account_gen: u32,
    signed_in: bool,
    clock: Instant,
    browse: Browse,
    /// The credited artists of catalog songs the worker has learned, so a browse page shown again (from the cache, or after
    /// the page dropped its songs) names its artists without another lookup. Cleared with the account.
    artist_of: HashMap<CatalogId, Vec<AppleArtistCredit>>,
    /// Catalog songs whose artist was asked for (or is being asked for), so the same row is not looked up twice.
    artist_asked: HashSet<CatalogId>,
    pub(crate) artist_policy: ArtistPolicy,
    /// High-resolution covers: one downloads at a time, and at most one more waits (the newest asked); a waiting one that
    /// is pushed out ends its requests at once. Each source maps to the page requests that wait for it, with the path the
    /// page showed. Sources that could not be used are remembered, so the page asking again gets an answer at once.
    pub(crate) hires_running: Option<String>,
    pub(crate) hires_queued: Option<ArtworkUrl>,
    pub(crate) hires_waiters: HashMap<String, Vec<(u32, String)>>,
    pub(crate) hires_failed: HashSet<String>,
}

/// The lines of `new` that come after what `old` already showed: the ring only grows at its end and drops its oldest lines.
fn unseen<'a>(old: &[String], new: &'a [String]) -> &'a [String] {
    let overlap = (0..=old.len().min(new.len()))
        .rev()
        .find(|&k| old[old.len() - k..] == new[..k])
        .unwrap_or(0);
    &new[overlap..]
}

/// The name of a catalog error for the log: the variant only.
fn error_name(error: &CatalogError) -> &'static str {
    match error {
        CatalogError::InvalidRequest => "invalid request",
        CatalogError::TooManyInFlight => "too many in flight",
        CatalogError::NotReady => "not ready",
        CatalogError::Unwritable => "unwritable",
        CatalogError::Busy => "busy",
        CatalogError::Timeout => "timeout",
        CatalogError::Stopped => "stopped",
        CatalogError::ResponseFiltered => "response filtered",
        CatalogError::ResponseTooLarge => "response too large",
        CatalogError::RequestBlocked => "request blocked",
        CatalogError::RateLimited => "rate limited",
        CatalogError::Unauthorized => "unauthorized",
        CatalogError::Forbidden => "forbidden",
        CatalogError::NotFound => "not found",
        CatalogError::Server => "server",
        CatalogError::Failed => "failed",
        CatalogError::Helper(_) => "helper error",
        CatalogError::Decode => "decode",
    }
}

/// A catalog refusal that asking again later can fix.
fn is_busy(error: &CatalogError) -> bool {
    matches!(
        error,
        CatalogError::TooManyInFlight | CatalogError::Busy | CatalogError::RateLimited
    )
}

/// The thumbnail address of an artwork template, when there is one Banana may fetch.
fn thumb_source(template: Option<&ArtworkTemplate>) -> Option<ArtworkUrl> {
    template
        .and_then(|template| template.resolve(THUMB_EDGE))
        .and_then(|url| ArtworkUrl::parse(&url))
}

/// A wide banner or transparent wordmark address from an editorial template, only when the template can be resolved at
/// that box and format without stretching a fixed thumbnail.
fn editorial_source(
    template: Option<&ArtworkTemplate>,
    (width, height): (u16, u16),
    png: bool,
) -> Option<ArtworkUrl> {
    template
        .and_then(|template| template.resolve_editorial(width, height, png))
        .and_then(|url| ArtworkUrl::parse(&url))
}

/// The scheduler and store key of an artwork URL. The helper leaves `{c}` in a playback URL while Rust resolves it
/// to `bb`, and either side may name a different edge, so the raw resolved URLs cannot be compared directly. Only a
/// recognised CDN rendition under `/image/thumb/` with filename `<size>x<size>bb.<ext>` or `<size>x<size>{c}.<ext>`
/// has its leading size and crop placeholder normalised; other paths, filename shapes, query strings and fragments
/// stay exact.
fn art_source_key(url: &ArtworkUrl) -> String {
    let text = url.as_str();
    let rest = text.strip_prefix("https://").unwrap_or(text);
    let (before_suffix, suffix) = match rest.find(['?', '#']) {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    let Some(slash) = before_suffix.find('/') else {
        return rest.to_owned();
    };
    let (origin, path) = before_suffix.split_at(slash);
    let Some(last_slash) = path.rfind('/') else {
        return rest.to_owned();
    };
    let (directories, file) = path.split_at(last_slash + 1);
    let file = if directories.starts_with("/image/thumb/") {
        normalize_art_rendition(file)
    } else {
        file.to_owned()
    };
    format!("{origin}{directories}{file}{suffix}")
}

/// Aliases only the Apple/helper artwork rendition filename shape: digits-x-digits followed by `bb` or `{c}` and a
/// jpg/jpeg/png extension. Anything else, such as `300x300-original.jpg`, stays exact so unrelated assets cannot share
/// cached bytes.
fn normalize_art_rendition(file: &str) -> String {
    let bytes = file.as_bytes();
    let mut width = 0;
    while width < bytes.len() && bytes[width].is_ascii_digit() {
        width += 1;
    }
    if width == 0
        || width + 1 >= bytes.len()
        || !bytes[width].eq_ignore_ascii_case(&b'x')
        || !bytes[width + 1].is_ascii_digit()
    {
        return file.to_owned();
    }
    let mut height = width + 1;
    while height < bytes.len() && bytes[height].is_ascii_digit() {
        height += 1;
    }
    let rest = &file[height..];
    let (crop, tail) = if let Some(tail) = rest.strip_prefix("bb") {
        ("bb", tail)
    } else if let Some(tail) = rest.strip_prefix("{c}") {
        ("bb", tail)
    } else {
        return file.to_owned();
    };
    let Some(extension) = tail.strip_prefix('.') else {
        return file.to_owned();
    };
    if !matches!(extension, "jpg" | "jpeg" | "png") {
        return file.to_owned();
    }
    format!("{{w}}x{{h}}{crop}.{extension}")
}

/// The credited artists of each song that names any, as `(song, artists)` in Apple's order, each with its name when the
/// answer carried one.
/// Whether the active mix holds at least one track to send, including a seed band whose songs arrived.
fn job_has_tracks(job: &MixJob) -> bool {
    !job.seed_songs.is_empty() || job.bands.iter().any(|band| !band.is_empty())
}

/// Interleaves the seed artist's top songs with each similar artist's band, deduplicated, up to the mix cap. A band that
/// runs out stops adding; other bands keep contributing until every band is spent.
fn interleave_mix(job: &MixJob) -> Vec<TrackMeta> {
    let mut bands: Vec<&[TrackMeta]> = Vec::new();
    if !job.seed_songs.is_empty() {
        bands.push(&job.seed_songs);
    }
    for band in &job.bands {
        if !band.is_empty() {
            bands.push(band);
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut index = 0usize;
    loop {
        let mut any = false;
        for band in &bands {
            let Some(track) = band.get(index) else {
                continue;
            };
            any = true;
            if seen.insert(track.identity.clone()) {
                out.push(track.clone());
                if out.len() >= MAX_APPLE_MIX_TRACKS {
                    return out;
                }
            }
        }
        if !any {
            return out;
        }
        index += 1;
    }
}

fn artist_pairs(songs: &[AppleSong]) -> Vec<(CatalogId, Vec<AppleArtistCredit>)> {
    songs
        .iter()
        .filter_map(|song| match &song.track.identity {
            TrackIdentity::Catalog(id) if !song.artists.is_empty() => Some((
                id.clone(),
                song.artists
                    .iter()
                    .map(|a| AppleArtistCredit {
                        id: a.id.clone(),
                        name: a.name.clone(),
                    })
                    .collect(),
            )),
            _ => None,
        })
        .collect()
}

impl<P: HelperPort> Worker<P> {
    pub(crate) fn new(
        port: P,
        catalog: Catalog,
        diagnostics: Box<dyn FnMut() -> Vec<String> + Send>,
        art: ArtPipe,
        tx: Sender<WorkerMsg>,
    ) -> Self {
        Self {
            engine: AppleEngine::default(),
            port,
            catalog,
            diagnostics,
            logged_diagnostics: Vec::new(),
            art: Arc::new(art),
            art_in_flight: HashSet::new(),
            art_queue: VecDeque::new(),
            art_waiters: HashMap::new(),
            art_running: HashSet::new(),
            play_after_thumb: HashMap::new(),
            tx,
            #[cfg(test)]
            fail_spawn: Vec::new(),
            storefront: None,
            waiting: Vec::new(),
            queued_artist_extras: VecDeque::new(),
            mix: None,
            deferred_lookups: VecDeque::new(),
            account_gen: 0,
            signed_in: false,
            clock: Instant::now(),
            browse: Browse::default(),
            artist_of: HashMap::new(),
            artist_asked: HashSet::new(),
            artist_policy: ArtistPolicy::default(),
            hires_running: None,
            hires_queued: None,
            hires_waiters: HashMap::new(),
            hires_failed: HashSet::new(),
        }
    }

    /// Runs until `Stop`, the channel closes or the core thread is gone. Starts by reporting the card state.
    pub(crate) fn run(mut self, rx: Receiver<WorkerMsg>, mut sink: impl FnMut(WorkerOut) -> bool) {
        let mut out = vec![WorkerOut::Event(self.engine.status_event())];
        loop {
            if !out.drain(..).all(&mut sink) {
                return;
            }
            match rx.recv_timeout(POLL) {
                Ok(WorkerMsg::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(message) => self.handle(message, &mut out),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.poll(&mut out);
        }
    }

    fn now(&self) -> Duration {
        self.clock.elapsed()
    }

    pub(crate) fn handle(&mut self, message: WorkerMsg, out: &mut Vec<WorkerOut>) {
        match message {
            WorkerMsg::TokenLifetime(remaining) => {
                let engine_out = self.engine.token_lifetime(self.now(), remaining);
                self.engine_out(engine_out, out);
            }
            WorkerMsg::Requests(requests) => {
                for request in requests {
                    self.request(request, out);
                }
            }
            WorkerMsg::Notice(notice) => self.notice(notice, out),
            WorkerMsg::Art {
                entry,
                source,
                epoch,
                path,
            } => {
                self.art_in_flight.remove(&source);
                let current_epoch = self.art.store.epoch();
                let current = self.engine.current_item().map(|(current, _)| current);
                if epoch == current_epoch {
                    // Search, artist and browse waiters of this epoch that asked for this image while the playing song
                    // was fetching it get it too, under the one cover byte rule.
                    if path.is_some() {
                        self.deliver_art_waiters(&source, out);
                    } else {
                        self.art_waiters.remove(&source);
                    }
                    if let Some(path) = path.filter(|_| current == Some(entry)) {
                        out.push(WorkerOut::Event(AppleEvent::Art { entry, path }));
                    }
                } else if self.requeue_current_art_waiters(&source, current_epoch) {
                    // Obsolete foreground fetch: its bytes were rejected by the store epoch. Requeue the URL current
                    // waiters asked for through the bounded scheduler so the shared source cap and priority eviction hold.
                    self.finish_art_queue(out);
                }
            }
            WorkerMsg::Thumb {
                source,
                epoch,
                path,
            } => {
                self.art_running.remove(&source);
                let current_epoch = self.art.store.epoch();
                let stale = epoch != current_epoch;
                let mut requeued = false;
                if !stale {
                    if path.is_some() {
                        self.deliver_art_waiters(&source, out);
                    } else {
                        self.art_waiters.remove(&source);
                    }
                } else {
                    // Obsolete background fetch: do not consume waiters that arrived for the current epoch; queue a
                    // fresh fetch using the URL those waiters asked for once this running slot is freed.
                    requeued = self.requeue_current_art_waiters(&source, current_epoch);
                }
                if let Some((entry, retry_url)) = self.play_after_thumb.remove(&source) {
                    self.play_art_after_thumb(
                        entry,
                        &source,
                        &retry_url,
                        !stale && path.is_some(),
                        out,
                    );
                }
                if requeued {
                    self.finish_art_queue(out);
                } else {
                    self.start_background_art(out);
                }
            }
            WorkerMsg::HiRes(done) => self.hires_done(done, out),
            WorkerMsg::Stop => {}
        }
    }

    /// Timers: the engine's scrub seek and the catalog answers.
    pub(crate) fn poll(&mut self, out: &mut Vec<WorkerOut>) {
        let engine_out = self.engine.tick(self.now(), &mut self.port);
        self.engine_out(engine_out, out);
        let waiting = std::mem::take(&mut self.waiting);
        for waiting in waiting {
            self.settle(waiting, out);
        }
        self.drive_artist_extras(out);
        self.settle_browse(out);
        self.drive_browse(out);
        self.drive_deferred_lookups(out);
        self.drive_playlist_counts(out);
    }

    /// Retries playback lookups that met a full catalog once room is free. They keep their engine retry budget and are
    /// bounded, so a burst never turns into a dropped lookup loop.
    fn drive_deferred_lookups(&mut self, out: &mut Vec<WorkerOut>) {
        while self.catalog.in_flight() < MAX_IN_FLIGHT {
            let Some((generation, rev, items)) = self.deferred_lookups.pop_front() else {
                return;
            };
            let queued_after_pop = self.deferred_lookups.len();
            self.with_storefront(AfterStorefront::Lookup(generation, rev, items), out);
            // The catalog can run with a tighter configured slot limit than MAX_IN_FLIGHT. When it has no room,
            // with_storefront puts this lookup back; stop instead of popping and failing it again in the same poll.
            if self.deferred_lookups.len() > queued_after_pop {
                return;
            }
        }
    }

    fn request(&mut self, request: AppleRequest, out: &mut Vec<WorkerOut>) {
        match request {
            AppleRequest::Player(command) => {
                let engine_out = self.engine.player(self.now(), command, &mut self.port);
                self.engine_out(engine_out, out);
            }
            AppleRequest::SignIn => {
                let engine_out = self.engine.sign_in(self.now(), &mut self.port);
                self.engine_out(engine_out, out);
            }
            AppleRequest::SignOut => {
                self.forget_account_work();
                self.signed_in = false;
                self.send(&HelperCommand::SignOut, out);
                self.invalidate_browse(AppleBrowseFailure::NotConnected, out);
            }
            AppleRequest::Retry => {
                let engine_out = self.engine.retry(&mut self.port);
                self.engine_out(engine_out, out);
            }
            AppleRequest::Search { query_id, query } => {
                self.with_storefront(AfterStorefront::Search(query_id, query), out);
            }
            AppleRequest::Browse { id, request } => {
                if self.storefront.is_some() {
                    self.browse_start(id, request, out);
                } else {
                    self.with_storefront(AfterStorefront::Browse(id, request), out);
                }
            }
            AppleRequest::Artist { request, artist } => {
                self.with_storefront(
                    AfterStorefront::Artist(request, artist, Instant::now()),
                    out,
                );
            }
            AppleRequest::Mix { request, artist } => {
                if self.mix.is_some() {
                    out.push(WorkerOut::Log("apple mix not started: busy".into()));
                    out.push(WorkerOut::Event(AppleEvent::MixFailed {
                        request,
                        failure: AppleMixFailure::AppleBusy,
                    }));
                } else {
                    let started = Instant::now();
                    self.mix = Some(MixJob {
                        request,
                        deadline: started + MIX_BUDGET,
                        seed_songs: Vec::new(),
                        similar: VecDeque::new(),
                        bands: Vec::new(),
                    });
                    self.with_storefront(
                        AfterStorefront::Mix {
                            request,
                            artist,
                            started,
                        },
                        out,
                    );
                }
            }
            AppleRequest::HiResArt { request, path } => self.hires_art(request, path, out),
        }
    }

    // ---------- high-resolution covers ----------

    /// The page shows the cover at `path` large and asks for its high-resolution form. Only a cover the worker downloaded
    /// from a checked Apple address has one: the address is derived from it ([`hires_url`]), never taken from the page.
    /// One held already answers at once; one that failed before ends at once; otherwise the request waits for its
    /// download, which starts now or after the one running.
    fn hires_art(&mut self, request: u32, path: String, out: &mut Vec<WorkerOut>) {
        let failed = |out: &mut Vec<WorkerOut>| {
            out.push(WorkerOut::Event(AppleEvent::HiResArtFailed { request }));
        };
        if !self.signed_in {
            return failed(out);
        }
        let Some(hi) = self
            .art
            .store
            .origin_of(&path)
            .and_then(|origin| ArtworkUrl::parse(&origin))
            .and_then(|origin| hires_url(&origin))
        else {
            return failed(out);
        };
        let key = hi.as_str().to_owned();
        if let Some(hires_path) = self.art.store.find_hires(&key) {
            out.push(WorkerOut::Event(AppleEvent::HiResArt {
                request,
                path,
                hires_path,
            }));
            return;
        }
        if self.hires_failed.contains(&key) {
            return failed(out);
        }
        let known = self.hires_waiters.contains_key(&key);
        self.hires_waiters
            .entry(key.clone())
            .or_default()
            .push((request, path));
        if known {
            return;
        }
        if self.hires_running.is_none() {
            self.start_hires(hi, out);
        } else if let Some(old) = self.hires_queued.replace(hi) {
            // Only the newest large cover waits: the one it pushes out ends its requests, and the page keeps its thumbnail.
            for (request, _) in self.hires_waiters.remove(old.as_str()).unwrap_or_default() {
                out.push(WorkerOut::Event(AppleEvent::HiResArtFailed { request }));
            }
        }
    }

    fn start_hires(&mut self, hi: ArtworkUrl, out: &mut Vec<WorkerOut>) {
        let key = hi.as_str().to_owned();
        let generation = self.account_gen;
        let epoch = self.art.store.epoch();
        let art = Arc::clone(&self.art);
        let tx = self.tx.clone();
        let source = key.clone();
        let started = self.spawn("apple-hires", move || {
            let image = art.fetch_hires(&hi);
            let _ = tx.send(WorkerMsg::HiRes(HiResDone {
                generation,
                epoch,
                source,
                image,
            }));
        });
        if started {
            self.hires_running = Some(key);
        } else {
            out.push(WorkerOut::Log("apple hires fetch not started".into()));
            for (request, _) in self.hires_waiters.remove(&key).unwrap_or_default() {
                out.push(WorkerOut::Event(AppleEvent::HiResArtFailed { request }));
            }
            if let Some(next) = self.hires_queued.take() {
                self.start_hires(next, out);
            }
        }
    }

    /// A high-resolution download ended. It is kept and reported only for the account that asked, under the store epoch it
    /// started in: one that finishes after a sign-out or a new sign-in is dropped without a word. One that could not be
    /// used is remembered, so it is not asked again in a loop.
    fn hires_done(&mut self, done: HiResDone, out: &mut Vec<WorkerOut>) {
        let HiResDone {
            generation,
            epoch,
            source,
            image,
        } = done;
        if self.hires_running.as_deref() == Some(source.as_str()) {
            self.hires_running = None;
        }
        if generation == self.account_gen {
            let waiters = self.hires_waiters.remove(&source).unwrap_or_default();
            let stored =
                image.map(|(kind, bytes)| self.art.store.insert_hires(epoch, &source, kind, bytes));
            match stored {
                // The store epoch moved under the same account (a browse reset): nothing is kept or reported, and the
                // source is not marked failed, so the page may ask again.
                Some(None) => {
                    for (request, _) in waiters {
                        out.push(WorkerOut::Event(AppleEvent::HiResArtFailed { request }));
                    }
                }
                Some(Some(hires_path)) => {
                    for (request, path) in waiters {
                        out.push(WorkerOut::Event(AppleEvent::HiResArt {
                            request,
                            path,
                            hires_path: hires_path.clone(),
                        }));
                    }
                }
                None => {
                    if self.hires_failed.len() >= MAX_HIRES_FAILED {
                        self.hires_failed.clear();
                    }
                    self.hires_failed.insert(source);
                    for (request, _) in waiters {
                        out.push(WorkerOut::Event(AppleEvent::HiResArtFailed { request }));
                    }
                }
            }
        }
        if self.hires_running.is_none()
            && let Some(next) = self.hires_queued.take()
        {
            self.start_hires(next, out);
        }
    }

    /// Everything the worker holds for the account that is signing out: its storefront, its work in flight and the images that
    /// its searches were waiting for. Run for the page's Sign out and for a sign-out the helper reports, before any answer is
    /// settled.
    fn forget_account_work(&mut self) {
        self.storefront = None;
        self.drop_old_account_work();
        // Nothing of the signed out account's searches, artist pages or browse pages is waiting for an image any more;
        // downloads already running fail the new store epoch when they finish, so they neither insert nor report.
        self.art_queue.clear();
        self.art_waiters.clear();
        self.play_after_thumb.clear();
    }

    /// Searches, artist pages and artist lookups of an earlier account are not answered: the host forgot them with that
    /// account, and a late answer must not give its songs or artists to the next one. Work for the player (the engine's
    /// lookups) and the account's own reads go on.
    fn drop_old_account_work(&mut self) {
        // Playback lookups in flight (or waiting for their storefront) belong to the account that asked: their answers are
        // told apart by this number, since the engine may still be waiting for the item and asks again. Browse state
        // reports the same generation, so old browse pages, cursors and allowlist entries retire with the account.
        self.account_gen = self.account_gen.wrapping_add(1);
        self.browse.generation = u64::from(self.account_gen);
        // Covers and in-flight artwork fetches of the retiring account do not survive the generation change: the
        // shared cover list is dropped and the store epoch moves atomically, so downloads started before this point
        // cannot insert their bytes when they finish.
        self.art.store.clear_thumbs();
        self.waiting.retain(|waiting| {
            !matches!(
                waiting,
                Waiting::Search(..)
                    | Waiting::Artist(..)
                    | Waiting::ArtistExtras(..)
                    | Waiting::Mix(..)
                    | Waiting::Artists(..)
                    | Waiting::Storefront(_, _, AfterStorefront::Search(..))
                    | Waiting::Storefront(_, _, AfterStorefront::Artist(..))
                    | Waiting::Storefront(_, _, AfterStorefront::Mix { .. })
                    | Waiting::Library(..)
            )
        });
        self.queued_artist_extras.clear();
        self.mix = None;
        self.artist_of.clear();
        self.artist_asked.clear();
        // Large covers asked by the old account: nobody waits for them any more and none is started. A download already
        // running finishes and is dropped by its generation.
        self.hires_queued = None;
        self.hires_waiters.clear();
        self.hires_failed.clear();
    }

    fn send(&mut self, command: &HelperCommand, out: &mut Vec<WorkerOut>) {
        if self.port.send(command).is_err() {
            out.push(WorkerOut::Log("apple command not sent".into()));
        }
    }

    fn notice(&mut self, notice: Notice, out: &mut Vec<WorkerOut>) {
        match &notice {
            Notice::Status(Status::Recovering | Status::Unavailable(_)) => {
                self.drain_diagnostics(out);
                // The helper is being replaced or restarted: nothing read from the previous one may be reused. The
                // account generation rises and old evidence reads, searches, artist pages, lookups and browse state
                // are retired together.
                self.forget_account_work();
                self.signed_in = false;
                self.invalidate_browse(AppleBrowseFailure::Expired, out);
            }
            Notice::Event(received) => match &received.event {
                Event::AuthStatus(auth) => {
                    let signed_in = auth.state == AuthState::SignedIn;
                    if signed_in && !self.signed_in {
                        // A new sign-in may be another account: read its storefront for the evidence.
                        self.storefront = None;
                        self.drop_old_account_work();
                        self.invalidate_browse(AppleBrowseFailure::Stale, out);
                        self.with_storefront(AfterStorefront::Account, out);
                    }
                    // A sign-out the helper reports ends the account as much as the page's Sign out does. Also when the worker
                    // took the account for signed out already (an expired authorization), since the router wipes it either way.
                    if auth.state == AuthState::SignedOut {
                        self.forget_account_work();
                        self.signed_in = false;
                        self.invalidate_browse(AppleBrowseFailure::NotConnected, out);
                    }
                    if matches!(auth.state, AuthState::SignedIn | AuthState::SignedOut) {
                        self.signed_in = signed_in;
                    }
                }
                Event::NowPlaying(NowPlaying::Item(track)) => {
                    if let (Some((entry, id)), Some(url)) =
                        (self.engine.current_item(), track.artwork.as_ref())
                        && id == track.id
                    {
                        self.fetch_art(entry, url.clone(), out);
                    }
                }
                _ => {}
            },
            Notice::Status(_) | Notice::Dropped { .. } => {}
        }
        let engine_out = self.engine.notice(self.now(), notice, &mut self.port);
        self.engine_out(engine_out, out);
    }

    fn drain_diagnostics(&mut self, out: &mut Vec<WorkerOut>) {
        let lines = (self.diagnostics)();
        out.extend(
            unseen(&self.logged_diagnostics, &lines)
                .iter()
                .map(|line| WorkerOut::Log(line.clone())),
        );
        self.logged_diagnostics = lines;
    }

    /// Starts a download thread. `false` when it did not start.
    fn spawn(&self, name: &'static str, job: impl FnOnce() + Send + 'static) -> bool {
        #[cfg(test)]
        if self.fail_spawn.contains(&name) {
            return false;
        }
        std::thread::Builder::new()
            .name(name.into())
            .spawn(job)
            .is_ok()
    }

    /// Whether a browse art waiter still belongs to a live page scope of the current account generation.
    fn art_waiter_live(&self, waiter: &ArtWaiter) -> bool {
        match waiter {
            ArtWaiter::Browse {
                generation,
                collection,
                scope,
                ..
            } => {
                *generation == self.browse.generation
                    && self.browse.collections.values().any(|record| {
                        record.scope() == *collection
                            && record.pages.iter().any(|page| page.scope == *scope)
                    })
            }
            ArtWaiter::Search { .. } | ArtWaiter::Artist { .. } => true,
        }
    }

    /// Reports the image held for `source` to every current-epoch waiter that still names it, when it is small enough to
    /// be a cover. The same size rule applies whichever download brought the image: a bigger one, valid for the playing
    /// song, gives search rows, artist pages and browse pages nothing.
    fn deliver_art_waiters(&mut self, source: &str, out: &mut Vec<WorkerOut>) {
        let current_epoch = self.art.store.epoch();
        let waiters = self.art_waiters.remove(source).unwrap_or_default();
        if waiters.is_empty() {
            return;
        }
        let Held::Path(path) = self.art.store.held_within(source, COVER_MAX_BYTES as usize) else {
            return;
        };
        for pending in waiters {
            if pending.epoch != current_epoch {
                continue;
            }
            if self.art_waiter_live(&pending.waiter) {
                out.push(WorkerOut::Event(pending.waiter.event(path.clone())));
            }
        }
    }

    /// Drops waiters of obsolete epochs for `source`; returns whether any waiter of `epoch` is still waiting.
    /// After an obsolete fetch frees its running slot, keeps only current-epoch waiters for `source` and queues the URL
    /// the first current waiter actually requested again (one queue entry per canonical source), so those waiters get
    /// a fresh download instead of being consumed by the stale completion or retrying the retiring fetch's URL.
    fn requeue_current_art_waiters(&mut self, source: &str, epoch: u64) -> bool {
        let requested = match self.art_waiters.get_mut(source) {
            Some(waiters) => {
                waiters.retain(|pending| pending.epoch == epoch);
                waiters.first().map(|pending| pending.url.clone())
            }
            None => None,
        };
        let Some(requested) = requested else {
            self.art_waiters.remove(source);
            return false;
        };
        if !self
            .art_queue
            .iter()
            .any(|queued| art_source_key(queued) == source)
        {
            self.art_queue.push_back(requested);
        }
        true
    }

    /// Drops every browse art waiter of `scope`, and removes queued sources that no waiter names any more. Sources
    /// already downloading finish into the bounded store without emitting to the dead scope.
    fn drop_browse_art_scope(&mut self, scope: u64) {
        let mut emptied = Vec::new();
        for (source, waiters) in self.art_waiters.iter_mut() {
            waiters.retain(|pending| {
                !matches!(
                    pending.waiter,
                    ArtWaiter::Browse { scope: waiter_scope, .. } if waiter_scope == scope
                )
            });
            if waiters.is_empty() {
                emptied.push(source.clone());
            }
        }
        for source in emptied {
            self.art_waiters.remove(&source);
            if !self.art_running.contains(&source) {
                self.art_queue
                    .retain(|queued| art_source_key(queued) != source);
            }
        }
    }

    /// Drops every browse art waiter of an older account generation, leaving search and artist waiters untouched.
    fn drop_all_browse_art_waiters(&mut self) {
        let mut emptied = Vec::new();
        for (source, waiters) in self.art_waiters.iter_mut() {
            waiters.retain(|pending| !matches!(pending.waiter, ArtWaiter::Browse { .. }));
            if waiters.is_empty() {
                emptied.push(source.clone());
            }
        }
        for source in emptied {
            self.art_waiters.remove(&source);
            if !self.art_running.contains(&source) {
                self.art_queue
                    .retain(|queued| art_source_key(queued) != source);
            }
        }
    }

    /// Asks for the covers of one live browse page's rows and cards in display order. Held covers are reported at once;
    /// missing ones are queued through the shared scheduler, deduplicated by canonical source key.
    fn queue_browse_art(
        &mut self,
        generation: u64,
        collection: CollectionScope,
        scope: u64,
        refs: &[BrowseArtRef],
        out: &mut Vec<WorkerOut>,
    ) {
        for art_ref in refs {
            self.want_art(
                art_ref.source.clone(),
                ArtWaiter::Browse {
                    generation,
                    collection: collection.clone(),
                    scope,
                    art_key: art_ref.art_key.clone(),
                    resource_id: art_ref.resource_id.clone(),
                },
                out,
            );
        }
        self.finish_art_queue(out);
    }

    /// The playing item `entry` was waiting for a thumbnail download of `source`. With the thumbnail it takes a copy of
    /// it; without one (too big for a thumbnail, or a failed download) it fetches the image itself, as it always did.
    fn play_art_after_thumb(
        &mut self,
        entry: EntryId,
        source: &str,
        url: &ArtworkUrl,
        have_image: bool,
        out: &mut Vec<WorkerOut>,
    ) {
        if self.engine.current_item().map(|(current, _)| current) != Some(entry) {
            return;
        }
        if have_image && let Some(path) = self.art.store.adopt(source) {
            out.push(WorkerOut::Event(AppleEvent::Art { entry, path }));
        } else {
            self.fetch_art(entry, url.clone(), out);
        }
    }

    /// Asks for the covers of the first results of one search. Each one that is already held is reported now; the rest
    /// wait for a download thread. A source wanted by several items is downloaded once through the shared scheduler.
    fn queue_thumbs(&mut self, query_id: u32, songs: &[AppleSong], out: &mut Vec<WorkerOut>) {
        for song in songs.iter().take(MAX_THUMBS) {
            let TrackIdentity::Catalog(id) = &song.track.identity else {
                continue;
            };
            if let Some(url) = thumb_source(song.artwork.as_ref()) {
                self.want_art(
                    url,
                    ArtWaiter::Search {
                        query_id,
                        id: id.clone(),
                    },
                    out,
                );
            }
        }
        self.finish_art_queue(out);
    }

    /// The core of an artist page has arrived: its optional views are read next, when a catalog slot and the time
    /// budget allow. A busy catalog defers the extras in a bounded queue instead of skipping them; the wait ends at a
    /// deadline inside the page's budget, so a slow or lost optional read never costs the core page.
    fn artist_core_ready(
        &mut self,
        request: u32,
        started: Instant,
        page: AppleArtist,
        out: &mut Vec<WorkerOut>,
    ) {
        let now = Instant::now();
        let deadline =
            (now + self.artist_policy.extras_wait).min(started + self.artist_policy.page_budget);
        if now >= deadline {
            out.push(WorkerOut::Log(
                "apple artist extras skipped: out of time".into(),
            ));
            self.emit_artist_page(request, page, out);
            return;
        }
        if self.storefront.is_none() {
            out.push(WorkerOut::Log(
                "apple artist extras skipped: no storefront".into(),
            ));
            self.emit_artist_page(request, page, out);
            return;
        }
        if self.catalog.in_flight() >= 2 || self.browse_in_flight() >= 2 {
            self.defer_artist_extras(request, deadline, page, false, out);
            return;
        }
        let extras = self
            .storefront
            .clone()
            .ok_or(CatalogError::Stopped)
            .and_then(|storefront| self.catalog.artist_extras(&storefront, &page.id));
        match extras {
            Ok(pending) => {
                self.waiting.push(Waiting::ArtistExtras(
                    request,
                    deadline,
                    Box::new(page),
                    pending,
                    false,
                ));
            }
            Err(error) => {
                out.push(WorkerOut::Log(format!(
                    "apple artist extras not sent: {}",
                    error_name(&error)
                )));
                self.emit_artist_page(request, page, out);
            }
        }
    }

    /// Queues one core page for optional views while the catalog has no room, bounded by [`MAX_QUEUED_ARTIST_EXTRAS`].
    /// If the queue is full its oldest page goes out without extras instead of growing without a bound.
    fn defer_artist_extras(
        &mut self,
        request: u32,
        deadline: Instant,
        page: AppleArtist,
        plain: bool,
        out: &mut Vec<WorkerOut>,
    ) {
        if Instant::now() >= deadline {
            self.emit_artist_page(request, page, out);
            return;
        }
        while self.queued_artist_extras.len() >= MAX_QUEUED_ARTIST_EXTRAS {
            let Some(old) = self.queued_artist_extras.pop_front() else {
                break;
            };
            out.push(WorkerOut::Log(
                "apple artist extras dropped: queue full".into(),
            ));
            self.emit_artist_page(old.request, *old.page, out);
        }
        out.push(WorkerOut::Log(if plain {
            "apple artist extras deferred: retrying without editorial art".into()
        } else {
            "apple artist extras deferred: catalog busy".into()
        }));
        self.queued_artist_extras.push_back(QueuedArtistExtras {
            request,
            deadline,
            page: Box::new(page),
            plain,
        });
    }

    /// Starts queued optional artist reads once the catalog and browse scheduler have room, and lets expired ones go
    /// out as their core page alone.
    fn drive_artist_extras(&mut self, out: &mut Vec<WorkerOut>) {
        loop {
            let Some(front) = self.queued_artist_extras.front() else {
                return;
            };
            if Instant::now() >= front.deadline {
                let Some(queued) = self.queued_artist_extras.pop_front() else {
                    return;
                };
                out.push(WorkerOut::Log(
                    "apple artist extras gave up: out of time".into(),
                ));
                self.emit_artist_page(queued.request, *queued.page, out);
                continue;
            }
            if self.catalog.in_flight() >= 2 || self.browse_in_flight() >= 2 {
                return;
            }
            let Some(queued) = self.queued_artist_extras.pop_front() else {
                return;
            };
            let Some(storefront) = self.storefront.clone() else {
                self.emit_artist_page(queued.request, *queued.page, out);
                continue;
            };
            let read = if queued.plain {
                self.catalog
                    .artist_extras_plain(&storefront, &queued.page.id)
            } else {
                self.catalog.artist_extras(&storefront, &queued.page.id)
            };
            match read {
                Ok(pending) => self.waiting.push(Waiting::ArtistExtras(
                    queued.request,
                    queued.deadline,
                    queued.page,
                    pending,
                    queued.plain,
                )),
                Err(error) => {
                    out.push(WorkerOut::Log(format!(
                        "apple artist extras not sent: {}",
                        error_name(&error)
                    )));
                    self.emit_artist_page(queued.request, *queued.page, out);
                }
            }
        }
    }
    /// Reports one artist page, the artists of its songs and the request for its pictures.
    fn emit_artist_page(&mut self, request: u32, page: AppleArtist, out: &mut Vec<WorkerOut>) {
        let songs: Vec<TrackMeta> = page.songs.iter().map(|song| song.track.clone()).collect();
        let wire_album = |album: &apple_json::AppleAlbum| AppleAlbum {
            id: album.id.clone(),
            name: album.name.clone(),
            year: album.year,
            released: album.released.map(|date| date.iso()),
            track_count: album.track_count,
        };
        let albums: Vec<AppleAlbum> = page.albums.iter().map(wire_album).collect();
        let latest = page
            .latest
            .as_ref()
            .map(|album| Box::new(wire_album(album)));
        let similar: Vec<AppleSimilarArtist> = page
            .similar
            .iter()
            .map(|other| AppleSimilarArtist {
                id: other.id.clone(),
                name: other.name.clone(),
            })
            .collect();
        let years: Vec<AppleSongYear> = page
            .songs
            .iter()
            .filter_map(|song| match (&song.track.identity, song.year) {
                (TrackIdentity::Catalog(id), Some(year)) => Some(AppleSongYear {
                    id: id.clone(),
                    year,
                }),
                _ => None,
            })
            .collect();
        out.push(WorkerOut::Event(AppleEvent::ArtistPage {
            request,
            artist: page.id.clone(),
            name: page.name.clone(),
            songs,
            albums,
            latest,
            similar,
            years,
        }));
        let pairs = artist_pairs(&page.songs);
        self.remember_artists(&pairs);
        if !pairs.is_empty() {
            out.push(WorkerOut::Event(AppleEvent::TrackArtists(pairs)));
        }
        self.queue_artist_thumbs(request, &page, out);
    }

    /// Asks for the pictures of an artist page: the artist's, the latest release's, each song's, each album's and each similar
    /// artist's, in the order the page shows them. At most one per item, and the page itself is capped, so the request stays
    /// inside the thumbnail queue cap.
    fn queue_artist_thumbs(&mut self, request: u32, page: &AppleArtist, out: &mut Vec<WorkerOut>) {
        if let Some(url) = thumb_source(page.artwork.as_ref()) {
            self.want_art(
                url,
                ArtWaiter::Artist {
                    request,
                    kind: ArtistArtKind::Artist,
                    id: page.id.clone(),
                },
                out,
            );
        }
        if let Some(url) = editorial_source(page.banner.as_ref(), EDITORIAL_BANNER_BOX, false) {
            self.want_art(
                url,
                ArtWaiter::Artist {
                    request,
                    kind: ArtistArtKind::Banner,
                    id: page.id.clone(),
                },
                out,
            );
        }
        if let Some(url) = editorial_source(page.logo.as_ref(), EDITORIAL_LOGO_BOX, true) {
            self.want_art(
                url,
                ArtWaiter::Artist {
                    request,
                    kind: ArtistArtKind::Logo,
                    id: page.id.clone(),
                },
                out,
            );
        }
        // The latest release is mostly one of the albums too: its picture is asked for once, here, ahead of the songs.
        if let Some(latest) = &page.latest
            && let Some(url) = thumb_source(latest.artwork.as_ref())
        {
            self.want_art(
                url,
                ArtWaiter::Artist {
                    request,
                    kind: ArtistArtKind::Album,
                    id: latest.id.clone(),
                },
                out,
            );
        }
        for song in &page.songs {
            let TrackIdentity::Catalog(id) = &song.track.identity else {
                continue;
            };
            if let Some(url) = thumb_source(song.artwork.as_ref()) {
                self.want_art(
                    url,
                    ArtWaiter::Artist {
                        request,
                        kind: ArtistArtKind::Song,
                        id: id.clone(),
                    },
                    out,
                );
            }
        }
        for album in &page.albums {
            if page
                .latest
                .as_ref()
                .is_some_and(|latest| latest.id == album.id)
            {
                continue;
            }
            if let Some(url) = thumb_source(album.artwork.as_ref()) {
                self.want_art(
                    url,
                    ArtWaiter::Artist {
                        request,
                        kind: ArtistArtKind::Album,
                        id: album.id.clone(),
                    },
                    out,
                );
            }
        }
        for other in &page.similar {
            if let Some(url) = thumb_source(other.artwork.as_ref()) {
                self.want_art(
                    url,
                    ArtWaiter::Artist {
                        request,
                        kind: ArtistArtKind::Similar,
                        id: other.id.clone(),
                    },
                    out,
                );
            }
        }
        self.finish_art_queue(out);
    }

    /// One cover source for one waiter: reported now when it is held within the cover rule, nothing when it is held but
    /// too big for a cover, else queued (once, whoever else wants it) with the waiter noted.
    fn want_art(&mut self, url: ArtworkUrl, waiter: ArtWaiter, out: &mut Vec<WorkerOut>) {
        let source = art_source_key(&url);
        match self
            .art
            .store
            .held_within(&source, COVER_MAX_BYTES as usize)
        {
            Held::Path(path) => {
                if self.art_waiter_live(&waiter) {
                    out.push(WorkerOut::Event(waiter.event(path)));
                }
                return;
            }
            // Held, but too big for a cover: not downloaded again either.
            Held::TooBig => return,
            Held::Missing => {}
        }
        // The source is queued only when nothing else is getting it: not a queued or running background cover (a
        // download can outlive its waiters, after a sign out) and not the playing song's active foreground fetch. The
        // one that is getting it serves these waiters when it finishes.
        let wanted = self.art_waiters.contains_key(&source)
            || self.art_running.contains(&source)
            || self.art_in_flight.contains(&source);
        let pending = PendingArt {
            epoch: self.art.store.epoch(),
            url: url.clone(),
            waiter,
        };
        if !wanted {
            self.art_queue.push_back(url);
        }
        let waiters = self.art_waiters.entry(source).or_default();
        if !waiters
            .iter()
            .any(|existing| existing.epoch == pending.epoch && existing.waiter == pending.waiter)
        {
            waiters.push(pending);
        }
    }

    /// Keeps the shared queue inside its cap. At the cap the oldest queued browse-only source and its waiters drop
    /// first, so a Home or Library load cannot evict queued search or artist work; only when no browse source waits
    /// does the oldest search or artist source drop. Then starts what can start.
    fn finish_art_queue(&mut self, out: &mut Vec<WorkerOut>) {
        while self.art_queue.len() > MAX_BACKGROUND_ART_QUEUE {
            let victim = self.art_queue.iter().position(|url| {
                let key = art_source_key(url);
                self.art_waiters.get(&key).is_none_or(|waiters| {
                    waiters
                        .iter()
                        .all(|pending| matches!(pending.waiter, ArtWaiter::Browse { .. }))
                })
            });
            let dropped = match victim {
                Some(index) => self.art_queue.remove(index),
                None => self.art_queue.pop_front(),
            };
            if let Some(url) = dropped {
                self.art_waiters.remove(&art_source_key(&url));
            }
        }
        self.start_background_art(out);
    }

    /// Starts queued background cover downloads while there are free shared slots.
    fn start_background_art(&mut self, out: &mut Vec<WorkerOut>) {
        while self.art_running.len() < MAX_BACKGROUND_ART_DOWNLOADS {
            let Some(url) = self.art_queue.pop_front() else {
                return;
            };
            let source = art_source_key(&url);
            let epoch = self.art.store.epoch();
            let art = Arc::clone(&self.art);
            let tx = self.tx.clone();
            let thread_source = source.clone();
            let started = self.spawn("apple-thumb", move || {
                let path = art.fetch_thumb(&url, epoch);
                let _ = tx.send(WorkerMsg::Thumb {
                    source: thread_source,
                    epoch,
                    path,
                });
            });
            if !started {
                self.art_waiters.remove(&source);
                out.push(WorkerOut::Log("apple thumbnail fetch not started".into()));
                if let Some((entry, url)) = self.play_after_thumb.remove(&source) {
                    self.play_art_after_thumb(entry, &source, &url, false, out);
                }
            } else {
                self.art_running.insert(source);
            }
        }
    }

    fn fetch_art(&mut self, entry: EntryId, url: ArtworkUrl, out: &mut Vec<WorkerOut>) {
        let source = art_source_key(&url);
        // A cover of the same image is reused: no second download.
        if let Some(path) = self.art.store.adopt(&source) {
            out.push(WorkerOut::Event(AppleEvent::Art { entry, path }));
            return;
        }
        if self.art_in_flight.contains(&source) {
            return;
        }
        // The same image is already downloading as a background cover: wait for that download instead of starting
        // another. When it cannot be used (too big for a cover), the playing item fetches the image itself afterwards.
        if self.art_running.contains(&source) {
            self.play_after_thumb.insert(source, (entry, url));
            return;
        }
        // The same image is waiting for a free background slot: the playing item is more urgent, so it takes the image
        // over, and the waiting search, artist or browse waiters get it from this fetch.
        self.art_queue
            .retain(|queued| art_source_key(queued) != source);
        self.art_in_flight.insert(source.clone());
        let key = source.clone();
        let epoch = self.art.store.epoch();
        let art = Arc::clone(&self.art);
        let tx = self.tx.clone();
        let retry = url.clone();
        let started = self.spawn("apple-art", move || {
            let path = art.fetch(&url, epoch);
            let _ = tx.send(WorkerMsg::Art {
                entry,
                source,
                epoch,
                path,
            });
        });
        if !started {
            self.art_in_flight.remove(&key);
            out.push(WorkerOut::Log("apple art fetch not started".into()));
            // Waiters of this source (a queued cover the song took over) go back in the queue, so their record is not
            // left behind with nobody downloading for it.
            if self.art_waiters.contains_key(&key) {
                self.art_queue.push_front(retry);
                self.start_background_art(out);
            }
        }
    }

    fn engine_out(&mut self, engine_out: Vec<EngineOut>, out: &mut Vec<WorkerOut>) {
        for item in engine_out {
            match item {
                EngineOut::Event(event) => {
                    // After an expired authorization the next sign-in reads the evidence again, so the router can
                    // confirm the same account and resume.
                    if event == AppleEvent::Account(AppleAccount::Expired) {
                        // Definitive authorization loss: the account generation rises and every read of the old
                        // authorization (evidence, searches, artist pages, lookups, browse state) is retired.
                        self.forget_account_work();
                        self.signed_in = false;
                        self.invalidate_browse(AppleBrowseFailure::Expired, out);
                    }
                    out.push(WorkerOut::Event(event));
                }
                EngineOut::Log(line) => out.push(WorkerOut::Log(line.into())),
                EngineOut::Lookup { rev, items } => {
                    self.with_storefront(
                        AfterStorefront::Lookup(self.account_gen, rev, items),
                        out,
                    );
                }
            }
        }
    }

    /// Runs `then` now when the storefront is known, or after a storefront read. Storefront reads are tagged with
    /// the account generation they were asked in so a read overtaken by a sign-out, account change, expired
    /// authorization or helper replacement is retired.
    fn with_storefront(&mut self, then: AfterStorefront, out: &mut Vec<WorkerOut>) {
        let generation = self.account_gen;
        let storefront = match (&then, &self.storefront) {
            (AfterStorefront::Account, _) | (_, None) => None,
            (_, Some(storefront)) => Some(storefront.clone()),
        };
        match storefront {
            Some(storefront) => self.after_storefront(&storefront, then, out),
            None => match self.catalog.storefront() {
                Ok(pending) => {
                    self.waiting
                        .push(Waiting::Storefront(generation, pending, then));
                }
                Err(error) => self.storefront_failed(generation, then, &error, out),
            },
        }
    }

    fn after_storefront(
        &mut self,
        storefront: &StorefrontId,
        then: AfterStorefront,
        out: &mut Vec<WorkerOut>,
    ) {
        match then {
            AfterStorefront::Account => match self.catalog.library_fingerprint() {
                Ok(pending) => self
                    .waiting
                    .push(Waiting::Library(storefront.clone(), pending)),
                Err(error) => self.evidence(storefront, None, Some(&error), out),
            },
            AfterStorefront::Search(query_id, query) => {
                match self
                    .catalog
                    .search_songs(storefront, &query, MAX_SEARCH_LIMIT, 0)
                {
                    Ok(pending) => self.waiting.push(Waiting::Search(query_id, pending)),
                    Err(error) => out.push(Self::search_failed(query_id, &error)),
                }
            }
            AfterStorefront::Artist(request, artist, started) => {
                match self.catalog.artist(storefront, &artist) {
                    Ok(pending) => {
                        self.waiting.push(Waiting::Artist(
                            request,
                            ArtistRead::Full,
                            artist,
                            started,
                            pending,
                        ));
                    }
                    Err(error) => out.push(Self::artist_failed(request, &error)),
                }
            }
            AfterStorefront::Mix {
                request,
                artist,
                started: _,
            } => {
                if self.mix.as_ref().map(|job| job.request) != Some(request) {
                    return;
                }
                match self.catalog.artist_extras_plain(storefront, &artist) {
                    Ok(pending) => {
                        self.waiting.push(Waiting::Mix(MixPhase::Extras, pending));
                    }
                    Err(error) => {
                        out.push(WorkerOut::Log(format!(
                            "apple mix not sent: {}",
                            error_name(&error)
                        )));
                        self.fail_mix(&error, out);
                    }
                }
            }
            AfterStorefront::Lookup(generation, rev, items) => {
                // Asked in an earlier account: nothing is read for it. The engine may ask again for what it still waits for.
                if generation != self.account_gen {
                    self.lookup_failed(&items);
                    return;
                }
                let ids: Vec<CatalogId> = items
                    .iter()
                    .filter_map(|(_, id)| CatalogId::new(id.as_str()).ok())
                    .collect();
                if ids.is_empty() {
                    self.lookup_failed(&items);
                    return;
                }
                match self.catalog.songs(storefront, &ids) {
                    Ok(pending) => {
                        self.waiting
                            .push(Waiting::Lookup(generation, rev, items, pending));
                    }
                    Err(error)
                        if error == CatalogError::TooManyInFlight
                            && self.deferred_lookups.len() < 8 =>
                    {
                        // Background pages and artist links fill the catalog briefly: wait for a slot without using up
                        // the engine's retry budget or dropping the upcoming-item confirmation.
                        self.deferred_lookups.push_back((generation, rev, items));
                    }
                    Err(error) => {
                        out.push(WorkerOut::Log(format!(
                            "apple lookup not sent: {}",
                            error_name(&error)
                        )));
                        self.lookup_failed(&items);
                    }
                }
            }
            AfterStorefront::Browse(id, request) => {
                self.browse_start(id, request, out);
            }
        }
    }

    /// A storefront read overtaken by an account change. Its answer is not cached and no account evidence comes
    /// from it. A playback lookup is sent back to the engine to retry; a browse read of the old account is closed
    /// calmly. Searches and artist pages were already dropped with the account.
    fn stale_storefront(&mut self, then: AfterStorefront, out: &mut Vec<WorkerOut>) {
        match then {
            AfterStorefront::Account
            | AfterStorefront::Search(_, _)
            | AfterStorefront::Artist(..)
            | AfterStorefront::Mix { .. } => {}
            AfterStorefront::Lookup(_, _, items) => self.lookup_failed(&items),
            AfterStorefront::Browse(id, request) => {
                let code = if self.browse.connected {
                    AppleBrowseFailure::Stale
                } else {
                    AppleBrowseFailure::NotConnected
                };
                out.push(self.browse_failed(id, request.view, request.detail, code));
            }
        }
    }

    fn storefront_failed(
        &mut self,
        generation: u32,
        then: AfterStorefront,
        error: &CatalogError,
        out: &mut Vec<WorkerOut>,
    ) {
        if generation != self.account_gen {
            self.stale_storefront(then, out);
            return;
        }
        out.push(WorkerOut::Log(format!(
            "apple storefront read failed: {}",
            error_name(error)
        )));
        match then {
            // Unknown evidence: the router fails closed on a later sign-in.
            AfterStorefront::Account => {
                out.push(WorkerOut::Event(AppleEvent::Account(
                    AppleAccount::SignedIn(None),
                )));
            }
            AfterStorefront::Search(query_id, _) => out.push(Self::search_failed(query_id, error)),
            AfterStorefront::Artist(request, ..) => out.push(Self::artist_failed(request, error)),
            AfterStorefront::Mix { .. } => self.fail_mix(error, out),
            AfterStorefront::Lookup(_, _, items) => self.lookup_failed(&items),
            AfterStorefront::Browse(id, request) => {
                let code = match error {
                    CatalogError::Unauthorized => AppleBrowseFailure::Expired,
                    CatalogError::RateLimited
                    | CatalogError::TooManyInFlight
                    | CatalogError::Busy => AppleBrowseFailure::Busy,
                    _ => AppleBrowseFailure::Offline,
                };
                out.push(self.browse_failed(id, request.view, request.detail, code));
            }
        }
    }

    /// The engine may ask again for these items later.
    fn lookup_failed(&mut self, items: &[(EntryId, String)]) {
        let entries: Vec<EntryId> = items.iter().map(|(entry, _)| *entry).collect();
        self.engine.lookup_failed(self.now(), &entries);
    }

    /// The evidence of a sign-in. A library that could not be read leaves the fingerprint unknown, and the router treats an
    /// unknown as a possible switch of account (it fails closed).
    fn evidence(
        &mut self,
        storefront: &StorefrontId,
        library_fingerprint: Option<String>,
        error: Option<&CatalogError>,
        out: &mut Vec<WorkerOut>,
    ) {
        if let Some(error) = error {
            out.push(WorkerOut::Log(format!(
                "apple library read failed: {}",
                error_name(error)
            )));
        }
        let evidence = AccountEvidence {
            storefront: storefront.clone(),
            library_fingerprint,
        };
        // A fresh authorization always starts a new browse account generation: it may be another account, another
        // storefront, or the same account after an authorization loss or helper replacement. Old reads are retired.
        let cancelled = self.reset_browse();
        self.browse.evidence = Some(evidence.clone());
        self.browse.connected = true;
        out.push(WorkerOut::Event(AppleEvent::Account(
            AppleAccount::SignedIn(Some(evidence)),
        )));
        out.push(self.browse_state_event());
        for job in cancelled {
            self.emit_browse_failures(job, AppleBrowseFailure::Stale, out);
        }
    }

    fn artist_failed(request: u32, error: &CatalogError) -> WorkerOut {
        WorkerOut::Event(AppleEvent::ArtistFailed {
            request,
            failure: match error {
                _ if is_busy(error) => AppleArtistFailure::AppleBusy,
                CatalogError::NotFound => AppleArtistFailure::NotFound,
                _ => AppleArtistFailure::AppleUnavailable,
            },
        })
    }

    /// Asks Apple for the artists of the results that did not come with one. Only a lookup that fits the catalog's limits
    /// is sent; one that cannot be sent (too many requests waiting) is simply not made, the links just stay off.
    fn request_artist_refs(&mut self, songs: &[AppleSong]) {
        self.remember_artists(&artist_pairs(songs));
        let ids: Vec<CatalogId> = songs
            .iter()
            .filter(|song| song.artist.is_none())
            .filter_map(|song| match &song.track.identity {
                TrackIdentity::Catalog(id) => Some(id.clone()),
                _ => None,
            })
            .collect();
        self.ask_artists(ids);
    }

    /// Looks up the first artist of catalog songs not known or asked yet, a chunk at a time.
    fn ask_artists(&mut self, ids: Vec<CatalogId>) {
        let Some(storefront) = self.storefront.clone() else {
            return;
        };
        let mut ids: Vec<CatalogId> = ids
            .into_iter()
            .filter(|id| !self.artist_of.contains_key(id) && !self.artist_asked.contains(id))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        for chunk in ids.chunks(MAX_LOOKUP_IDS) {
            // The links are a convenience: they leave two of the catalog's slots free for a search, a queue lookup or an
            // artist page, which the user is waiting for. Songs not asked now are asked when their page shows again.
            if self.catalog.in_flight() + ARTIST_REF_RESERVE >= MAX_IN_FLIGHT {
                break;
            }
            match self.catalog.songs_with_artists(&storefront, chunk) {
                Ok(pending) => {
                    if self.artist_asked.len() + chunk.len() > MAX_ARTIST_LINKS {
                        self.artist_asked.clear();
                    }
                    self.artist_asked.extend(chunk.iter().cloned());
                    self.waiting.push(Waiting::Artists(chunk.to_vec(), pending));
                }
                Err(_) => break,
            }
        }
    }

    /// Keeps the artist links a lookup, a search or an artist page named.
    fn remember_artists(&mut self, pairs: &[(CatalogId, Vec<AppleArtistCredit>)]) {
        if self.artist_of.len() + pairs.len() > MAX_ARTIST_LINKS {
            self.artist_of.clear();
        }
        for (song, artist) in pairs {
            self.artist_of.insert(song.clone(), artist.clone());
        }
    }

    /// The artist links for the playable catalog rows of a browse page: the known ones go out right after the page, so
    /// its songs link to their artist pages, and the rest are looked up. The host forwards a link only for a song it gave
    /// the page, so unplayable and upload-only rows are left out here as well.
    fn browse_artist_links(&mut self, items: &[AppleBrowseItem], out: &mut Vec<WorkerOut>) {
        fn rows(items: &[AppleBrowseItem], ids: &mut Vec<CatalogId>) {
            for item in items {
                match item {
                    AppleBrowseItem::Song(row)
                        if row.availability == AppleRowAvailability::Playable =>
                    {
                        if let TrackIdentity::Catalog(id) = &row.track.identity {
                            ids.push(id.clone());
                        }
                    }
                    AppleBrowseItem::Shelf(shelf) => rows(&shelf.items, ids),
                    _ => {}
                }
            }
        }
        let mut ids = Vec::new();
        rows(items, &mut ids);
        if ids.is_empty() {
            return;
        }
        let known: Vec<(CatalogId, Vec<AppleArtistCredit>)> = ids
            .iter()
            .filter_map(|id| Some((id.clone(), self.artist_of.get(id)?.clone())))
            .collect();
        if !known.is_empty() {
            out.push(WorkerOut::Event(AppleEvent::TrackArtists(known)));
        }
        self.ask_artists(ids);
    }

    fn search_failed(query_id: u32, error: &CatalogError) -> WorkerOut {
        WorkerOut::Event(AppleEvent::SearchFailed {
            query_id,
            busy: is_busy(error),
        })
    }

    // ---------- Apple Music Home and Library browse (slice 2) ----------

    fn browse_state_event(&self) -> WorkerOut {
        WorkerOut::Event(AppleEvent::BrowseState {
            generation: self.browse.generation,
            enabled: self.browse.enabled(),
        })
    }

    fn browse_failed(
        &self,
        id: u32,
        view: AppleBrowseView,
        detail: Option<ResourceRef>,
        code: AppleBrowseFailure,
    ) -> WorkerOut {
        WorkerOut::Event(AppleEvent::BrowseFailed {
            id,
            generation: self.browse.generation,
            view,
            detail,
            code,
        })
    }

    /// Starts a new account generation: bumps it and drops every read, cursor, detail reference and row binding.
    /// Returns the jobs whose waiters need an answer.
    fn reset_browse(&mut self) -> Vec<BrowseJob> {
        // The browse generation mirrors the worker's single account generation; it is advanced by the account
        // transition (sign-out, new sign-in, expired auth, helper replacement), never by a browse read itself.
        self.browse.generation = u64::from(self.account_gen);
        self.browse.connected = false;
        self.browse.evidence = None;
        let jobs = std::mem::take(&mut self.browse.jobs);
        self.browse.counts.clear();
        self.browse.count_seen.clear();
        self.browse.count_values.clear();
        self.browse.counts_not_before = None;
        self.browse.counts_next_start = None;
        self.browse.count_failures = 0;
        // Also clear from browse reset so any reset path drops covers and moves the store epoch; account generation
        // changes do the same in drop_old_account_work even when no browse collection was active.
        self.art.store.clear_thumbs();
        self.browse.collections.clear();
        self.browse.cursors.clear();
        self.browse.detail_refs.clear();
        self.browse.targets.clear();
        self.browse.active_ids.clear();
        self.browse.total_bytes = 0;
        self.drop_all_browse_art_waiters();
        jobs
    }

    /// Invalidates reads for the current account (sign-out, authorization loss, helper replacement) and tells the
    /// host the new generation with every collection disabled.
    fn invalidate_browse(&mut self, code: AppleBrowseFailure, out: &mut Vec<WorkerOut>) {
        let active = self.browse.connected
            || !self.browse.collections.is_empty()
            || !self.browse.jobs.is_empty()
            || !self.browse.counts.is_empty()
            || !self.browse.detail_refs.is_empty()
            || !self.browse.cursors.is_empty();
        if !active && self.browse.generation != 0 {
            return;
        }
        let jobs = self.reset_browse();
        out.push(self.browse_state_event());
        for job in jobs {
            self.emit_browse_failures(job, code, out);
        }
    }

    /// Answers every waiter of a retired job with the closed code. A job is removed before this is called, so every
    /// waiter still listed in it is answered exactly once with its own original detail reference.
    fn emit_browse_failures(
        &mut self,
        job: BrowseJob,
        code: AppleBrowseFailure,
        out: &mut Vec<WorkerOut>,
    ) {
        for waiter in job.waiters {
            self.browse.active_ids.remove(&waiter.id);
            out.push(WorkerOut::Event(AppleEvent::BrowseFailed {
                id: waiter.id,
                generation: self.browse.generation,
                view: job.template.view,
                detail: waiter.detail,
                code,
            }));
        }
    }

    /// Retires every in-flight or queued read of one collection, for example when a refresh replaces its page chain.
    fn cancel_jobs_for_key(
        &mut self,
        key: &BrowseCollectionKey,
        code: AppleBrowseFailure,
        out: &mut Vec<WorkerOut>,
    ) {
        let generation = self.browse.generation;
        let jobs = std::mem::take(&mut self.browse.jobs);
        let (matching, kept): (Vec<_>, Vec<_>) = jobs
            .into_iter()
            .partition(|job| &job.key == key && job.generation == generation);
        self.browse.jobs = kept;
        for job in matching {
            self.emit_browse_failures(job, code, out);
        }
    }

    fn browse_in_flight(&self) -> usize {
        self.browse.jobs.iter().filter(|job| job.in_flight).count()
    }

    /// One `appleBrowse` request: validates scope, coalesces identical pending reads, applies cooldowns and queues a
    /// bounded job. No upstream path, id or URL from the page is ever used.
    fn browse_start(&mut self, id: u32, request: AppleBrowseRequest, out: &mut Vec<WorkerOut>) {
        if request.validate().is_err() {
            out.push(self.browse_failed(
                id,
                request.view,
                request.detail,
                AppleBrowseFailure::InvalidRequest,
            ));
            return;
        }
        if !self.browse.connected {
            out.push(self.browse_failed(
                id,
                request.view,
                request.detail,
                AppleBrowseFailure::NotConnected,
            ));
            return;
        }
        if !self.browse.enabled().is_enabled(request.view) {
            let code = if request.view == AppleBrowseView::Favorites {
                AppleBrowseFailure::FavoritesUnavailable
            } else {
                AppleBrowseFailure::Unavailable
            };
            out.push(self.browse_failed(id, request.view, request.detail, code));
            return;
        }
        let Some(storefront) = self.storefront.clone() else {
            out.push(self.browse_failed(
                id,
                request.view,
                request.detail,
                AppleBrowseFailure::Offline,
            ));
            return;
        };
        let generation = self.browse.generation;
        let mut target: Option<DetailTarget> = None;
        if let Some(detail) = &request.detail {
            if detail.provider != ResourceProvider::AppleMusic {
                // Cross-provider: this adapter only resolves Apple Music references.
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::InvalidRequest,
                ));
                return;
            }
            let Some(record) = self.browse.detail_refs.get(&detail.id) else {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::NotFound,
                ));
                return;
            };
            if record.generation != generation {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::NotFound,
                ));
                return;
            }
            // Provider, namespace, kind and handle must all match the reference the worker issued for this target:
            // a playlist reference cannot open album tracks, and a library namespace cannot open a catalog item.
            if record.target.reference(&detail.id) != *detail
                || record.target.view() != request.view
            {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::InvalidRequest,
                ));
                return;
            }
            // A search page's artist and shelf handles are identities only: no read opens them.
            if !record.target.readable() {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::InvalidRequest,
                ));
                return;
            }
            target = Some(record.target.clone());
        }
        if matches!(
            request.view,
            AppleBrowseView::PlaylistTracks
                | AppleBrowseView::AlbumTracks
                | AppleBrowseView::ArtistAlbums
        ) && target.is_none()
        {
            out.push(self.browse_failed(
                id,
                request.view,
                request.detail,
                AppleBrowseFailure::InvalidRequest,
            ));
            return;
        }
        let key = match (request.view, &target) {
            (AppleBrowseView::Recommendations, None) => BrowseCollectionKey::Recommendations,
            (AppleBrowseView::Recommendations, Some(DetailTarget::RecommendationGroup(group))) => {
                BrowseCollectionKey::RecommendationShelf(group.clone())
            }
            (AppleBrowseView::Recent, None) => BrowseCollectionKey::Recent,
            (AppleBrowseView::LibrarySongs, None) => BrowseCollectionKey::LibrarySongs,
            (AppleBrowseView::LibraryAlbums, None) => BrowseCollectionKey::LibraryAlbums,
            (AppleBrowseView::LibraryArtists, None) => BrowseCollectionKey::LibraryArtists,
            (AppleBrowseView::LibraryPlaylists, None) => BrowseCollectionKey::LibraryPlaylists,
            (AppleBrowseView::Search, None) => match request.query.as_deref() {
                Some(query) => BrowseCollectionKey::Search(search_key(query)),
                None => {
                    out.push(self.browse_failed(
                        id,
                        request.view,
                        request.detail,
                        AppleBrowseFailure::InvalidRequest,
                    ));
                    return;
                }
            },
            (
                AppleBrowseView::PlaylistTracks
                | AppleBrowseView::AlbumTracks
                | AppleBrowseView::ArtistAlbums,
                Some(target),
            ) if target.view() == request.view => BrowseCollectionKey::Tracks(target.clone()),
            _ => {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::InvalidRequest,
                ));
                return;
            }
        };
        let now = self.now();
        // Typing makes many searches: one for an older term that is still waiting its turn (not sent to Apple yet) is
        // answered stale and never sent, so typing cannot queue up reads against Apple's rate limit. A search already
        // sent finishes and is cached.
        if matches!(key, BrowseCollectionKey::Search(_)) {
            let mut index = 0;
            while index < self.browse.jobs.len() {
                let job = &self.browse.jobs[index];
                let older_search = matches!(job.key, BrowseCollectionKey::Search(_))
                    && job.key != key
                    && !job.in_flight
                    && job.pending.is_none();
                if older_search {
                    let job = self.browse.jobs.remove(index);
                    self.emit_browse_failures(job, AppleBrowseFailure::Stale, out);
                } else {
                    index += 1;
                }
            }
        }
        let current_revision = self
            .browse
            .collections
            .get(&key)
            .map(|collection| collection.revision)
            .unwrap_or(0);

        // Load more: the cursor is a one-shot worker-owned handle tied to endpoint, collection, revision, storefront
        // and account generation. Refresh never carries a cursor (checked by `validate`).
        if let Some(cursor_handle) = &request.cursor {
            let Some(cursor) = self.browse.cursors.get(cursor_handle).cloned() else {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::InvalidRequest,
                ));
                return;
            };
            let Some((collection_revision, last_loaded_at)) = self
                .browse
                .collections
                .get(&key)
                .map(|collection| (collection.revision, collection.last_loaded_at))
            else {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::InvalidRequest,
                ));
                return;
            };
            if cursor.generation != generation
                || cursor.key != key
                || cursor.revision != collection_revision
                || cursor.storefront != storefront.as_str()
            {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::InvalidRequest,
                ));
                return;
            }
            if self.coalesce_browse(
                id,
                &key,
                generation,
                collection_revision,
                cursor.offset,
                false,
                request.view,
                request.detail.clone(),
                out,
            ) {
                return;
            }
            if last_loaded_at
                .is_some_and(|at| now.saturating_sub(at) < self.browse.policy.load_more_cooldown)
            {
                // The cursor is not consumed by a cooldown refusal, so the page may ask again later.
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::Busy,
                ));
                return;
            }
            // The successor page may already be cached (for example after returning to the first page): return that
            // page record and its scope instead of fetching it again or appending a duplicate at the same offset.
            let successor_cached = self.browse.collections.get(&key).is_some_and(|collection| {
                collection
                    .pages
                    .iter()
                    .any(|page| page.offset == cursor.offset)
            });
            if successor_cached {
                self.browse.cursors.remove(cursor_handle);
                let served = self.serve_cached_browse_page(
                    id,
                    request.view,
                    request.detail.clone(),
                    &key,
                    cursor.offset,
                    storefront.as_str(),
                    out,
                );
                debug_assert!(served, "the cached successor was found just above");
                return;
            }
            // Admission comes before anything changes: a full wait queue refuses Busy and leaves the handle live.
            // The cursor stays tied to this active read and is consumed only when its successor page is stored, so a
            // terminal retryable failure leaves the owning page's handle usable for another try.
            if !self.admit_browse_job(id, request.view, request.detail.clone(), out) {
                return;
            }
            self.push_browse_job(
                id,
                request,
                key,
                generation,
                collection_revision,
                cursor.offset,
                false,
                out,
            );
            return;
        }

        if request.refresh {
            if self.coalesce_browse(
                id,
                &key,
                generation,
                current_revision,
                0,
                true,
                request.view,
                request.detail.clone(),
                out,
            ) {
                return;
            }
            if let Some(collection) = self.browse.collections.get(&key)
                && collection
                    .last_refresh_at
                    .is_some_and(|at| now.saturating_sub(at) < self.browse.policy.refresh_cooldown)
            {
                out.push(self.browse_failed(
                    id,
                    request.view,
                    request.detail,
                    AppleBrowseFailure::Busy,
                ));
                return;
            }
            // Admission comes before any state is replaced: a refused refresh leaves the old page chain, its handles
            // and no empty collection record behind.
            if !self.admit_browse_job(id, request.view, request.detail.clone(), out) {
                return;
            }
            // Refresh replaces only this collection's page chain: every old page handle and page binding of this
            // collection dies, while other collections and the local page stay usable. The collection key stays
            // the same and its revision rises.
            let collection_id = match self.browse.collections.get(&key) {
                Some(collection) => collection.id,
                None => self.browse.collection_id(),
            };
            let old_scopes = self.browse.clear_collection(&key);
            for scope in old_scopes {
                self.drop_browse_art_scope(scope);
                out.push(WorkerOut::Event(AppleEvent::BrowseScopeRetired {
                    generation,
                    scope,
                }));
            }
            self.cancel_jobs_for_key(&key, AppleBrowseFailure::Stale, out);
            // A refresh of a collection that is not cached yet takes a new collection slot, so the same eight
            // collection cap applies as for a first page.
            if !self.browse.collections.contains_key(&key) {
                self.make_room_for_collection(&key, out);
            }
            let revision = current_revision + 1;
            let mut collection = CollectionRecord::new(generation, revision, collection_id);
            collection.last_refresh_at = Some(now);
            collection.last_used = self.browse.lru_tick + 1;
            self.browse.lru_tick += 1;
            self.browse.collections.insert(key.clone(), collection);
            self.push_browse_job(id, request, key, generation, revision, 0, true, out);
            return;
        }

        // A plain first-page request reuses a cached first page without fetching again (Back over a warm cache).
        if self.serve_cached_browse_page(
            id,
            request.view,
            request.detail.clone(),
            &key,
            0,
            storefront.as_str(),
            out,
        ) {
            return;
        }
        if self.coalesce_browse(
            id,
            &key,
            generation,
            current_revision,
            0,
            false,
            request.view,
            request.detail.clone(),
            out,
        ) {
            return;
        }
        self.enqueue_browse_job(
            id,
            request,
            key,
            generation,
            current_revision,
            0,
            false,
            out,
        );
    }

    /// Returns one cached page record for this collection, without fetching it again. Its continuation handle is the
    /// single live handle stored on the page record, so repeated visits reuse it and page eviction removes it with the
    /// page.
    #[allow(clippy::too_many_arguments)]
    fn serve_cached_browse_page(
        &mut self,
        id: u32,
        view: AppleBrowseView,
        detail: Option<ResourceRef>,
        key: &BrowseCollectionKey,
        offset: u32,
        storefront: &str,
        out: &mut Vec<WorkerOut>,
    ) -> bool {
        let Some((page, collection_scope)) =
            self.browse.collections.get(key).and_then(|collection| {
                collection
                    .pages
                    .iter()
                    .find(|page| page.offset == offset)
                    .cloned()
                    .map(|page| (page, collection.scope()))
            })
        else {
            return false;
        };
        self.browse.touch(key);
        let next_cursor = self.ensure_page_continuation(key, &collection_scope, offset, storefront);
        let generation = self.browse.generation;
        // A cached page names its artists again: the page may have dropped its songs since it last saw it.
        let mut links = Vec::new();
        self.browse_artist_links(&page.items, &mut links);
        out.push(WorkerOut::Event(AppleEvent::BrowsePage {
            id,
            generation,
            scope: page.scope,
            collection: collection_scope.clone(),
            request: AppleBrowseRequest {
                view,
                detail,
                cursor: None,
                refresh: false,
                query: None,
            },
            total: page.total,
            items: page.items.clone(),
            next_cursor,
        }));
        out.extend(links);
        // The page goes out first; its keys are unchanged and covers the store no longer holds are queued again, or
        // reported at once when still held.
        self.queue_browse_art(
            generation,
            collection_scope.clone(),
            page.scope,
            &page.art_refs,
            out,
        );
        // The first page asked for again also brings back the covers of the collection's other cached pages, in page
        // order: the page still shows their rows, and a cover the shared cover list dropped since (its path now answers
        // 404) is downloaded again under its own row key. Held covers are reported at once without a download.
        if offset == 0 {
            let rest: Vec<(u64, Vec<BrowseArtRef>)> = self
                .browse
                .collections
                .get(key)
                .map(|collection| {
                    collection
                        .pages
                        .iter()
                        .filter(|cached| cached.offset != 0)
                        .map(|cached| (cached.scope, cached.art_refs.clone()))
                        .collect()
                })
                .unwrap_or_default();
            for (scope, refs) in rest {
                self.queue_browse_art(generation, collection_scope.clone(), scope, &refs, out);
            }
        }
        if view == AppleBrowseView::LibraryPlaylists {
            self.queue_playlist_counts(generation, collection_scope, page.scope, &page.items, out);
        }
        true
    }

    /// Makes sure a cached page has one live continuation handle for its next page, stored on the page record and in
    /// the cursor table under the same name. A consumed or missing handle is replaced by one that is tracked by the
    /// page, so repeated warm visits do not mint untracked handles and page eviction drops the handle with the page.
    fn ensure_page_continuation(
        &mut self,
        key: &BrowseCollectionKey,
        collection_scope: &CollectionScope,
        page_offset: u32,
        storefront: &str,
    ) -> Option<String> {
        let (stored_handle, next_offset) = {
            let collection = self.browse.collections.get(key)?;
            let page = collection
                .pages
                .iter()
                .find(|page| page.offset == page_offset)?;
            (
                page.next_cursor.clone(),
                page.next_offset.filter(|offset| *offset > page.offset),
            )
        };
        let expected_offset = next_offset?;
        let generation = self.browse.generation;
        let revision = collection_scope.revision;
        let stored_live = stored_handle.filter(|handle| {
            self.browse.cursors.get(handle).is_some_and(|cursor| {
                cursor.generation == generation
                    && &cursor.key == key
                    && cursor.revision == revision
                    && cursor.offset == expected_offset
                    && cursor.storefront == storefront
            })
        });
        let handle = if let Some(handle) = stored_live {
            handle
        } else if let Some((existing, _)) = self.browse.cursors.iter().find(|(_, cursor)| {
            cursor.generation == generation
                && &cursor.key == key
                && cursor.revision == revision
                && cursor.offset == expected_offset
                && cursor.storefront == storefront
        }) {
            // Reuse the one live continuation for this next page if one already exists.
            existing.clone()
        } else {
            let handle = self.browse.handle("k");
            self.browse.cursors.insert(
                handle.clone(),
                CursorRecord {
                    generation,
                    key: key.clone(),
                    revision,
                    offset: expected_offset,
                    storefront: storefront.to_owned(),
                },
            );
            handle
        };
        // The page record owns the live handle, so retiring the page removes exactly this handle.
        if let Some(collection) = self.browse.collections.get_mut(key)
            && let Some(page) = collection
                .pages
                .iter_mut()
                .find(|page| page.offset == page_offset)
        {
            page.next_cursor = Some(handle.clone());
        }
        Some(handle)
    }

    /// Admits a new browse job into the bounded wait queue before any cursor is consumed or page chain replaced.
    fn admit_browse_job(
        &mut self,
        id: u32,
        view: AppleBrowseView,
        detail: Option<ResourceRef>,
        out: &mut Vec<WorkerOut>,
    ) -> bool {
        if self.browse.jobs.len() >= MAX_BROWSE_JOBS {
            out.push(self.browse_failed(id, view, detail, AppleBrowseFailure::Busy));
            return false;
        }
        true
    }

    /// Makes room for `keep` as a new collection under the shared sixteen-collection cap, evicting the least recently
    /// used other collections (with their scopes, cursors and bindings) first.
    fn make_room_for_collection(&mut self, keep: &BrowseCollectionKey, out: &mut Vec<WorkerOut>) {
        while self.browse.collections.len() >= MAX_BROWSE_COLLECTIONS {
            let Some(victim) = self
                .browse
                .collections
                .iter()
                .filter(|(key, _)| *key != keep)
                .min_by_key(|(_, collection)| collection.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.remove_collection(&victim, out);
        }
    }

    /// Joins an identical pending read: same generation, collection, revision, offset and refresh intent. Both the
    /// job table and each job's waiter list are bounded; a coalescing request past either bound gets a correlated Busy
    /// reply and changes no state.
    #[allow(clippy::too_many_arguments)]
    fn coalesce_browse(
        &mut self,
        id: u32,
        key: &BrowseCollectionKey,
        generation: u64,
        revision: u64,
        offset: u32,
        refresh: bool,
        view: AppleBrowseView,
        detail: Option<ResourceRef>,
        out: &mut Vec<WorkerOut>,
    ) -> bool {
        if self.browse.jobs.len() >= MAX_BROWSE_JOBS {
            out.push(self.browse_failed(id, view, detail, AppleBrowseFailure::Busy));
            return true;
        }
        let matching = self.browse.jobs.iter().position(|job| {
            job.generation == generation
                && &job.key == key
                && job.revision == revision
                && job.offset == offset
                && job.refresh == refresh
        });
        let Some(index) = matching else {
            return false;
        };
        if self.browse.jobs[index].waiters.len() >= MAX_BROWSE_WAITERS {
            out.push(self.browse_failed(id, view, detail, AppleBrowseFailure::Busy));
            return true;
        }
        if !self.browse.jobs[index]
            .waiters
            .iter()
            .any(|waiter| waiter.id == id)
        {
            self.browse.jobs[index]
                .waiters
                .push(BrowseWaiter { id, detail });
        }
        self.browse.active_ids.insert(id);
        true
    }

    /// Admits and queues a browse job for a first page. Nothing has been consumed or replaced at this point, so a
    /// Busy refusal leaves the worker state untouched.
    #[allow(clippy::too_many_arguments)]
    fn enqueue_browse_job(
        &mut self,
        id: u32,
        request: AppleBrowseRequest,
        key: BrowseCollectionKey,
        generation: u64,
        revision: u64,
        offset: u32,
        refresh: bool,
        out: &mut Vec<WorkerOut>,
    ) {
        if !self.admit_browse_job(id, request.view, request.detail.clone(), out) {
            return;
        }
        self.push_browse_job(id, request, key, generation, revision, offset, refresh, out);
    }

    /// Queues an already admitted browse job.
    #[allow(clippy::too_many_arguments)]
    fn push_browse_job(
        &mut self,
        id: u32,
        request: AppleBrowseRequest,
        key: BrowseCollectionKey,
        generation: u64,
        revision: u64,
        offset: u32,
        refresh: bool,
        out: &mut Vec<WorkerOut>,
    ) {
        let limit = browse_limit(&key);
        let scope = self.browse.scope();
        self.browse.active_ids.insert(id);
        let detail = request.detail.clone();
        self.browse.jobs.push(BrowseJob {
            active_id: id,
            waiters: vec![BrowseWaiter { id, detail }],
            template: request,
            refresh,
            generation,
            key,
            revision,
            scope,
            offset,
            limit,
            attempt: 1,
            pending: None,
            in_flight: false,
            not_before: self.now(),
        });
        self.drive_browse(out);
    }

    /// Starts queued browse jobs while fewer than two are in flight and the shared catalog has at least two of its four
    /// slots free for playback lookups and sign-in evidence. Backoff retries become eligible when `not_before` passes.
    fn drive_browse(&mut self, out: &mut Vec<WorkerOut>) {
        loop {
            if self.browse_in_flight() >= MAX_BROWSE_IN_FLIGHT || self.catalog.in_flight() >= 2 {
                break;
            }
            let now = self.now();
            let Some(index) =
                self.browse.jobs.iter().position(|job| {
                    !job.in_flight && job.pending.is_none() && job.not_before <= now
                })
            else {
                break;
            };
            let generation = self.browse.generation;
            let (key, revision, offset, limit, job_generation) = {
                let job = &self.browse.jobs[index];
                (
                    job.key.clone(),
                    job.revision,
                    job.offset,
                    job.limit,
                    job.generation,
                )
            };
            let revision_now = self
                .browse
                .collections
                .get(&key)
                .map(|collection| collection.revision)
                .unwrap_or(0);
            if job_generation != generation || revision_now != revision {
                let job = self.browse.jobs.remove(index);
                self.emit_browse_failures(job, AppleBrowseFailure::Stale, out);
                continue;
            }
            match self.submit_browse(&key, offset, limit) {
                Ok(pending) => {
                    let job = &mut self.browse.jobs[index];
                    job.pending = Some(pending);
                    job.in_flight = true;
                }
                Err(error) => {
                    let job = self.browse.jobs.remove(index);
                    self.browse_retry_or_fail(job, &error, out);
                }
            }
        }
    }

    /// Submits one typed browse read through the single existing catalog drain and correlation.
    fn submit_browse(
        &self,
        key: &BrowseCollectionKey,
        offset: u32,
        limit: u8,
    ) -> Result<BrowsePending, CatalogError> {
        match key {
            BrowseCollectionKey::Recommendations => self
                .catalog
                .recommendations(limit, offset, None)
                .map(BrowsePending::Recommendations),
            BrowseCollectionKey::RecommendationShelf(id) => {
                let id = SourceId::new(id.clone()).map_err(|_| CatalogError::InvalidRequest)?;
                self.catalog
                    .recommendation_contents(&id, limit, offset, None)
                    .map(BrowsePending::RecommendationContents)
            }
            BrowseCollectionKey::Recent => self
                .catalog
                .recent_played(limit, offset, None)
                .map(BrowsePending::RecentPlayed),
            BrowseCollectionKey::LibrarySongs => self
                .catalog
                .library_songs(limit, offset, None)
                .map(BrowsePending::LibrarySongs),
            BrowseCollectionKey::LibraryAlbums => self
                .catalog
                .library_albums(limit, offset, None)
                .map(BrowsePending::LibraryAlbums),
            BrowseCollectionKey::LibraryArtists => self
                .catalog
                .library_artists(limit, offset, None)
                .map(BrowsePending::LibraryArtists),
            BrowseCollectionKey::LibraryPlaylists => self
                .catalog
                .library_playlists(limit, offset, None)
                .map(BrowsePending::LibraryPlaylists),
            BrowseCollectionKey::Tracks(target) => match target {
                DetailTarget::LibraryPlaylist(id) => {
                    let id =
                        LibraryId::new(id.clone()).map_err(|_| CatalogError::InvalidRequest)?;
                    self.catalog
                        .library_playlist_tracks(&id, limit, offset, None)
                        .map(BrowsePending::Tracks)
                }
                DetailTarget::CatalogPlaylist(id) => {
                    let storefront = self
                        .storefront
                        .as_ref()
                        .ok_or(CatalogError::InvalidRequest)?;
                    let id = SourceId::new(id.clone()).map_err(|_| CatalogError::InvalidRequest)?;
                    self.catalog
                        .catalog_playlist_tracks(storefront, &id, limit, offset, None)
                        .map(BrowsePending::Tracks)
                }
                DetailTarget::LibraryAlbum(id) => {
                    let id =
                        LibraryId::new(id.clone()).map_err(|_| CatalogError::InvalidRequest)?;
                    self.catalog
                        .library_album_tracks(&id, limit, offset, None)
                        .map(BrowsePending::Tracks)
                }
                DetailTarget::CatalogAlbum(id) => {
                    let storefront = self
                        .storefront
                        .as_ref()
                        .ok_or(CatalogError::InvalidRequest)?;
                    let id = SourceId::new(id.clone()).map_err(|_| CatalogError::InvalidRequest)?;
                    self.catalog
                        .catalog_album_tracks(storefront, &id, limit, offset, None)
                        .map(BrowsePending::Tracks)
                }
                DetailTarget::LibraryArtist(id) => {
                    let id =
                        LibraryId::new(id.clone()).map_err(|_| CatalogError::InvalidRequest)?;
                    self.catalog
                        .library_artist_albums(&id, limit, offset, None)
                        .map(BrowsePending::LibraryAlbums)
                }
                DetailTarget::RecommendationGroup(_)
                | DetailTarget::CatalogArtist(_)
                | DetailTarget::SearchShelf(_) => Err(CatalogError::InvalidRequest),
            },
            BrowseCollectionKey::Search(term) => {
                let storefront = self
                    .storefront
                    .as_ref()
                    .ok_or(CatalogError::InvalidRequest)?;
                self.catalog
                    .search_catalog(storefront, term, limit)
                    .map(BrowsePending::Search)
            }
        }
    }

    /// Collects finished browse reads. A completion only counts while its generation, active request id and collection
    /// revision still match; a late answer after a timeout, refresh or account change is retired silently.
    fn settle_browse(&mut self, out: &mut Vec<WorkerOut>) {
        let mut index = 0;
        while index < self.browse.jobs.len() {
            let outcome = match &self.browse.jobs[index].pending {
                Some(pending) => pending.try_result(),
                None => None,
            };
            let Some(result) = outcome else {
                index += 1;
                continue;
            };
            let mut job = self.browse.jobs.remove(index);
            job.pending = None;
            job.in_flight = false;
            self.complete_browse_job(job, result, out);
        }
    }

    fn complete_browse_job(
        &mut self,
        job: BrowseJob,
        result: Result<BrowseOutcome, CatalogError>,
        out: &mut Vec<WorkerOut>,
    ) {
        let now = self.now();
        let generation = self.browse.generation;
        let revision_matches = match job.revision {
            0 => !self.browse.collections.contains_key(&job.key),
            revision => self
                .browse
                .collections
                .get(&job.key)
                .is_some_and(|collection| collection.revision == revision),
        };
        if job.generation != generation
            || !self.browse.active_ids.contains(&job.active_id)
            || !revision_matches
        {
            // Stale completion: visible state, cache, allowlists and artwork stay untouched.
            return;
        }
        match result {
            Err(error) => self.browse_retry_or_fail(job, &error, out),
            Ok(outcome) => self.browse_commit(job, outcome, out, now),
        }
    }

    /// Bounded retry with backoff and jitter for 429 and transient failures (at most two retries). Anything else, or
    /// the last failed attempt, answers every waiter with a closed error code.
    fn browse_retry_or_fail(
        &mut self,
        mut job: BrowseJob,
        error: &CatalogError,
        out: &mut Vec<WorkerOut>,
    ) {
        // A page too large for the helper, or withheld by its credential filter, is asked for again at the same offset
        // in smaller pages: a library page of 25 big items, or one item the filter refuses, no longer fails the whole
        // section. Bounded by BROWSE_MIN_LIMIT, so it ends after three smaller asks.
        if matches!(
            error,
            CatalogError::ResponseTooLarge | CatalogError::ResponseFiltered
        ) && job.limit > BROWSE_MIN_LIMIT
        {
            job.limit = smaller_browse_limit(job.limit);
            job.in_flight = false;
            job.pending = None;
            job.not_before = self.now();
            out.push(WorkerOut::Log(format!(
                "apple browse page too large or filtered, asking for {} rows",
                job.limit
            )));
            self.browse.jobs.push(job);
            return;
        }
        let max_attempts = self.browse.policy.max_attempts.max(1);
        // A read that already used the helper's whole request time gets one more try, not two: two further timeouts
        // would outlast the page's own wait for the answer.
        let max_attempts = if *error == CatalogError::Timeout {
            max_attempts.min(2)
        } else {
            max_attempts
        };
        if browse_retryable(error) && job.attempt < max_attempts {
            job.attempt += 1;
            job.in_flight = false;
            job.pending = None;
            job.not_before = self.now()
                + browse_backoff(
                    self.browse.policy.retry_base,
                    job.attempt,
                    *error == CatalogError::RateLimited,
                    job.active_id,
                    job.generation,
                );
            self.browse.jobs.push(job);
            return;
        }
        // Names only, for the local log: which read failed and the closed catalog reason, never a URL, id or token.
        out.push(WorkerOut::Log(format!(
            "apple browse {} failed: {} (attempt {})",
            browse_key_name(&job.key),
            error_name(error),
            job.attempt
        )));
        self.emit_browse_failures(job, map_browse_error(error), out);
    }

    /// Stores one successful page, issues its opaque next cursor, enforces the bounded cache and answers waiters.
    fn browse_commit(
        &mut self,
        job: BrowseJob,
        outcome: BrowseOutcome,
        out: &mut Vec<WorkerOut>,
        now: Duration,
    ) {
        if job.revision == 0 && !self.browse.collections.contains_key(&job.key) {
            // Make room for the new collection before it is created.
            self.make_room_for_collection(&job.key, out);
            let id = self.browse.collection_id();
            let mut collection = CollectionRecord::new(job.generation, 1, id);
            collection.last_used = self.browse.lru_tick + 1;
            self.browse.lru_tick += 1;
            self.browse.collections.insert(job.key.clone(), collection);
        }
        let revision = self
            .browse
            .collections
            .get(&job.key)
            .map(|collection| collection.revision)
            .unwrap_or(1);
        let next_offset = outcome_next_offset(&outcome);
        let total = outcome_total(&outcome);
        let mut art = match job.key {
            BrowseCollectionKey::Search(_) => {
                BrowseArtCollector::with_cap(job.scope, MAX_SEARCH_ART_REFS)
            }
            _ => BrowseArtCollector::new(job.scope),
        };
        let items = self.browse_items(&job, outcome, &mut art);
        let art_refs = art.refs;
        let mut items = items;
        items.truncate(MAX_APPLE_BROWSE_ROWS);
        // A refreshed library playlist card gets the real count already learned for that stable library id; its
        // opaque detail handle is new, so a count keyed by the handle would be read again for nothing.
        for item in &mut items {
            let AppleBrowseItem::Card(card) = item else {
                continue;
            };
            if card.track_count.is_some()
                || card.reference.namespace != ResourceNamespace::Library
                || card.reference.kind != ResourceKind::Playlist
            {
                continue;
            }
            let known = self
                .browse
                .detail_refs
                .get(&card.reference.id)
                .and_then(|record| match &record.target {
                    DetailTarget::LibraryPlaylist(id) => self
                        .browse
                        .count_values
                        .get(&playlist_count_key(job.generation, id))
                        .copied(),
                    _ => None,
                });
            if let Some(count) = known {
                card.track_count = Some(count);
            }
        }
        let storefront = self
            .storefront
            .as_ref()
            .map(|storefront| storefront.as_str().to_owned())
            .unwrap_or_default();
        let item_bytes = serde_json::to_vec(&items)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        // Retained source records are charged too: the page budget covers everything the page record holds, not just
        // the serialized display items.
        let bytes = item_bytes.saturating_add(browse_art_refs_bytes(&art_refs));
        // One page record per offset: a duplicate at the same offset replaces the old record and retires its scope.
        let mut replaced = Vec::new();
        if let Some(collection) = self.browse.collections.get_mut(&job.key) {
            let mut index = 0;
            while index < collection.pages.len() {
                if collection.pages[index].offset == job.offset {
                    if let Some(page) = collection.pages.remove(index) {
                        replaced.push(page);
                    }
                } else {
                    index += 1;
                }
            }
        }
        for page in &replaced {
            self.retire_page(&job.key, page, out);
        }
        if let Some(collection) = self.browse.collections.get_mut(&job.key) {
            collection.pages.push_back(CachedPage {
                offset: job.offset,
                items: items.clone(),
                next_cursor: None,
                next_offset,
                scope: job.scope,
                bytes,
                art_refs: art_refs.clone(),
                total,
            });
            collection.bytes += bytes;
            collection.last_loaded_at = Some(now);
        }
        self.browse.total_bytes += bytes;
        self.browse.touch(&job.key);

        // At most eight page records per collection: the oldest page and its cursor and bindings go first.
        loop {
            let overflow = self
                .browse
                .collections
                .get(&job.key)
                .is_some_and(|collection| collection.pages.len() > MAX_BROWSE_PAGES_PER_COLLECTION);
            if !overflow {
                break;
            }
            let popped = self
                .browse
                .collections
                .get_mut(&job.key)
                .and_then(|collection| collection.pages.pop_front());
            if let Some(page) = popped {
                self.retire_page(&job.key, &page, out);
            }
        }
        self.enforce_browse_byte_budget(&job.key, out);

        let collection_scope = self
            .browse
            .collections
            .get(&job.key)
            .map(CollectionRecord::scope)
            .unwrap_or(CollectionScope {
                provider: ResourceProvider::AppleMusic,
                key: String::new(),
                revision,
            });
        let still_cached = self
            .browse
            .collections
            .get(&job.key)
            .is_some_and(|collection| collection.pages.iter().any(|page| page.scope == job.scope));
        // The continuation handle is minted only after the page is safely cached and is stored on the page record,
        // so it is one live handle and page eviction removes it with the page.
        let reply_cursor = if still_cached {
            self.ensure_page_continuation(&job.key, &collection_scope, job.offset, &storefront)
        } else {
            None
        };
        // A load-more that reached a stored page consumes the cursor that led to it. A failed read never reaches
        // here, so its originating cursor stays tied to the still-live owning page and revision for a later retry.
        if let Some(handle) = &job.template.cursor {
            let owned = self.browse.cursors.get(handle).is_some_and(|cursor| {
                cursor.generation == job.generation
                    && cursor.key == job.key
                    && cursor.revision == job.revision
                    && cursor.offset == job.offset
            });
            if owned {
                self.browse.cursors.remove(handle);
            }
        }
        let mut delivered = false;
        for waiter in job.waiters {
            if !self.browse.active_ids.remove(&waiter.id) {
                continue;
            }
            delivered = true;
            out.push(WorkerOut::Event(AppleEvent::BrowsePage {
                id: waiter.id,
                generation: job.generation,
                scope: job.scope,
                collection: collection_scope.clone(),
                request: AppleBrowseRequest {
                    view: job.template.view,
                    detail: waiter.detail,
                    cursor: None,
                    refresh: job.refresh,
                    query: None,
                },
                items: items.clone(),
                next_cursor: reply_cursor.clone(),
                total,
            }));
        }
        // After the page, so the host already lists its songs when their artists arrive.
        if delivered {
            self.browse_artist_links(&items, out);
        }
        // Emit the page first, then enqueue its covers in display order. A page that was not kept in the cache has no
        // live scope to bind its art to, so it gets placeholder covers.
        if still_cached {
            self.queue_browse_art(
                job.generation,
                collection_scope.clone(),
                job.scope,
                &art_refs,
                out,
            );
            if job.template.view == AppleBrowseView::LibraryPlaylists {
                self.queue_playlist_counts(
                    job.generation,
                    collection_scope,
                    job.scope,
                    &items,
                    out,
                );
            }
        }
    }

    /// Queues bounded background count reads for library playlist cards that came without Apple's trackCount.
    fn queue_playlist_counts(
        &mut self,
        generation: u64,
        collection: CollectionScope,
        scope: u64,
        items: &[AppleBrowseItem],
        out: &mut Vec<WorkerOut>,
    ) {
        if self.browse.counts.len() >= PLAYLIST_COUNT_JOBS {
            return;
        }
        for item in items {
            let AppleBrowseItem::Card(card) = item else {
                continue;
            };
            if card.reference.namespace != ResourceNamespace::Library
                || card.reference.kind != ResourceKind::Playlist
                || card.track_count.is_some()
            {
                continue;
            }
            // The emitted card's reference id is an opaque detail handle; resolve the library playlist id the host
            // asked for from the handle's target record before reading its tracks.
            let playlist_id = self.browse.targets.iter().find_map(|(target, handle)| {
                if handle != &card.reference.id {
                    return None;
                }
                match target {
                    DetailTarget::LibraryPlaylist(id) => LibraryId::new(id.clone()).ok(),
                    _ => None,
                }
            });
            let Some(playlist_id) = playlist_id else {
                continue;
            };
            let key = playlist_count_key(generation, playlist_id.as_str());
            if !self.browse.count_seen.insert(key.clone()) {
                continue;
            }
            if self.browse.counts.len() >= PLAYLIST_COUNT_JOBS {
                self.browse.count_seen.remove(&key);
                break;
            }
            self.browse.counts.push(PlaylistCountJob {
                generation,
                scope,
                collection: collection.clone(),
                resource_id: card.reference.id.clone(),
                playlist_id,
                offset: 0,
                pages: 0,
                count: 0,
                attempt: 0,
                pending: None,
            });
        }
        let _ = out;
    }

    /// Drives background count reads one page at a time, only while the shared catalog has room for playback lookups and
    /// browse reads. A 401/403 refusal clears the queue; a 429/5xx or transient failure pauses every count read with a
    /// growing bounded backoff and retries that job only up to its attempt budget. A job whose page scope is no longer
    /// live is dropped before any read, and a count is reported only when every page held playable songs only: videos,
    /// other unsupported entries and unplayable rows make the total neutral instead of undercounting it as songs.
    fn drive_playlist_counts(&mut self, out: &mut Vec<WorkerOut>) {
        let generation = self.browse.generation;
        let live_scopes: HashSet<u64> = self
            .browse
            .collections
            .values()
            .flat_map(|collection| collection.pages.iter().map(|page| page.scope))
            .collect();
        self.browse.retain_live_count_jobs(generation, &live_scopes);
        if self.browse.counts.is_empty() {
            self.browse.counts_not_before = None;
            self.browse.count_failures = 0;
            return;
        }
        if let Some(until) = self.browse.counts_not_before {
            if self.now() < until {
                return;
            }
            self.browse.counts_not_before = None;
        }
        let mut index = 0;
        while index < self.browse.counts.len() {
            let outcome = match &self.browse.counts[index].pending {
                Some(pending) => pending.try_result(),
                None => None,
            };
            let Some(result) = outcome else {
                index += 1;
                continue;
            };
            let mut job = self.browse.counts.remove(index);
            job.pending = None;
            if job.generation != generation || !live_scopes.contains(&job.scope) {
                continue;
            }
            match result {
                Ok(page) => {
                    self.browse.count_failures = 0;
                    if page.unsupported != 0 || page.unplayable != 0 || page.malformed != 0 {
                        continue;
                    }
                    job.offset = job.offset.saturating_add(page.tracks.len() as u32);
                    job.pages = job.pages.saturating_add(1);
                    job.count = job.count.saturating_add(page.tracks.len() as u32);
                    if job.count == 0 || job.count > PLAYLIST_COUNT_MAX_SONGS {
                        continue;
                    }
                    if let Some(next) = page
                        .next_offset
                        .filter(|next| *next > job.offset.saturating_sub(page.tracks.len() as u32))
                    {
                        if job.pages >= PLAYLIST_COUNT_MAX_PAGES {
                            continue;
                        }
                        job.offset = next;
                        self.browse.counts.push(job);
                    } else {
                        self.playlist_count_ready(&job, job.count, out);
                    }
                }
                Err(CatalogError::Unauthorized | CatalogError::Forbidden) => {
                    // Apple refused the account: no queued count may keep asking. count_seen stays so a later reload
                    // in this same generation does not start the same refusals again.
                    self.browse.counts.clear();
                    self.browse.counts_not_before = None;
                    self.browse.count_failures = 0;
                    return;
                }
                Err(error) if is_count_transient(&error) => {
                    // A rate limit or server failure pauses every count read, not just this playlist. The failed job
                    // is retried in place within its own bounded attempts, then dropped; the shared pause grows with
                    // consecutive failures, so a large library cannot turn a refusal into a request burst.
                    self.browse.count_failures = self.browse.count_failures.saturating_add(1);
                    let delay = playlist_count_backoff(
                        self.browse.policy.retry_base,
                        self.browse.count_failures,
                        error == CatalogError::RateLimited,
                    );
                    self.browse.counts_not_before = Some(self.now() + delay);
                    job.attempt = job.attempt.saturating_add(1);
                    if job.attempt < self.browse.policy.max_attempts.max(1) {
                        let at = index.min(self.browse.counts.len());
                        self.browse.counts.insert(at, job);
                    }
                    return;
                }
                Err(_) => {}
            }
        }
        if self.browse.counts.iter().any(|job| job.pending.is_some()) {
            return;
        }
        // Counts are background work: they wait while any page read is queued, backing off or in flight, so a section the
        // listener opened (Library Albums while the sidebar counts its playlists) is never stuck behind them, and they
        // leave the shared catalog room for playback lookups.
        if self.catalog.in_flight() >= 2 || !self.browse.jobs.is_empty() {
            return;
        }
        if self
            .browse
            .counts_next_start
            .is_some_and(|at| self.now() < at)
        {
            return;
        }
        // Drop any job whose page scope retired since the loop above, then start one live job.
        let Some(index) = self
            .browse
            .counts
            .iter()
            .position(|job| job.pending.is_none() && live_scopes.contains(&job.scope))
        else {
            return;
        };
        let job = &mut self.browse.counts[index];
        match self.catalog.library_playlist_tracks(
            &job.playlist_id,
            PLAYLIST_COUNT_PAGE_LIMIT,
            job.offset,
            None,
        ) {
            Ok(pending) => {
                job.pending = Some(pending);
                // Paced: the next count page starts no sooner than this, so a large library is counted at a steady
                // pace instead of back to back against Apple's per-account limits.
                self.browse.counts_next_start = Some(self.now() + self.browse.policy.count_pace);
            }
            Err(_) => {
                self.browse.counts.remove(index);
            }
        }
    }
    /// Records a completed real count on the live cached card and tells the page while its scope is still live.
    fn playlist_count_ready(
        &mut self,
        job: &PlaylistCountJob,
        count: u32,
        out: &mut Vec<WorkerOut>,
    ) {
        self.browse.count_values.insert(
            playlist_count_key(job.generation, job.playlist_id.as_str()),
            count,
        );
        let mut scope_live = false;
        for collection in self.browse.collections.values_mut() {
            for page in &mut collection.pages {
                if page.scope != job.scope {
                    continue;
                }
                scope_live = true;
                for item in &mut page.items {
                    if let AppleBrowseItem::Card(card) = item
                        && card.reference.id == job.resource_id
                    {
                        card.track_count = Some(count);
                    }
                }
            }
        }
        if scope_live {
            out.push(WorkerOut::Event(AppleEvent::BrowseMeta {
                generation: job.generation,
                scope: job.scope,
                collection: job.collection.clone(),
                resource_id: job.resource_id.clone(),
                track_count: count,
            }));
        }
    }

    /// Drops one evicted page's bytes, cursor and detail references and retires its host allowlist scope.
    fn retire_page(
        &mut self,
        key: &BrowseCollectionKey,
        page: &CachedPage,
        out: &mut Vec<WorkerOut>,
    ) {
        self.browse.total_bytes = self.browse.total_bytes.saturating_sub(page.bytes);
        if let Some(collection) = self.browse.collections.get_mut(key) {
            collection.bytes = collection.bytes.saturating_sub(page.bytes);
        }
        if let Some(cursor) = &page.next_cursor {
            self.browse.cursors.remove(cursor);
        }
        self.browse.drop_count_jobs_for_scopes(&[page.scope]);
        self.browse.drop_detail_refs(key, page.scope);
        self.drop_browse_art_scope(page.scope);
        out.push(WorkerOut::Event(AppleEvent::BrowseScopeRetired {
            generation: self.browse.generation,
            scope: page.scope,
        }));
    }

    /// Removes one collection with every scope, cursor and detail reference it owns, and answers any job still waiting
    /// on it as Stale (eviction must never leave a page request unanswered).
    fn remove_collection(&mut self, key: &BrowseCollectionKey, out: &mut Vec<WorkerOut>) {
        let scopes = self.browse.clear_collection(key);
        for scope in scopes {
            self.drop_browse_art_scope(scope);
            out.push(WorkerOut::Event(AppleEvent::BrowseScopeRetired {
                generation: self.browse.generation,
                scope,
            }));
        }
        self.cancel_jobs_for_key(key, AppleBrowseFailure::Stale, out);
    }

    /// Enforces the shared byte budget by evicting the least recently used pages first. Cursors and bindings go with
    /// their page. A page larger than the whole budget is answered but not cached (no cursor is returned).
    fn enforce_browse_byte_budget(&mut self, keep: &BrowseCollectionKey, out: &mut Vec<WorkerOut>) {
        while self.browse.total_bytes > BROWSE_CACHE_BYTES {
            let Some(victim) = self
                .browse
                .collections
                .iter()
                .filter(|(_, collection)| !collection.pages.is_empty())
                .min_by_key(|(_, collection)| collection.last_used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            let multi_page = self
                .browse
                .collections
                .get(&victim)
                .is_some_and(|collection| collection.pages.len() > 1);
            if multi_page {
                let popped = self
                    .browse
                    .collections
                    .get_mut(&victim)
                    .and_then(|collection| collection.pages.pop_front());
                if let Some(page) = popped {
                    self.retire_page(&victim, &page, out);
                }
            } else {
                // A single-page collection that is not the page just written may still have older pages; the page
                // just written is only dropped when it alone exceeds the budget.
                let _ = keep;
                self.remove_collection(&victim, out);
            }
        }
    }

    fn browse_detail_ref(&mut self, job: &BrowseJob, target: DetailTarget) -> String {
        if let Some(existing) = self.browse.targets.get(&target)
            && let Some(record) = self.browse.detail_refs.get(existing)
            && record.generation == job.generation
            && record.owner == job.key
            && record.owner_scope == job.scope
        {
            return existing.clone();
        }
        let reference = self.browse.handle("d");
        self.browse.detail_refs.insert(
            reference.clone(),
            DetailRefRecord {
                target: target.clone(),
                generation: job.generation,
                owner: job.key.clone(),
                owner_scope: job.scope,
            },
        );
        self.browse.targets.insert(target, reference.clone());
        reference
    }

    #[allow(clippy::too_many_arguments)]
    fn browse_song_row(
        &self,
        job: &BrowseJob,
        art: &mut BrowseArtCollector,
        index: &mut usize,
        track: TrackMeta,
        availability: AppleRowAvailability,
        artwork: Option<&ArtworkTemplate>,
        with_art: bool,
    ) -> AppleBrowseItem {
        use banana_ipc::MAX_APPLE_ROW_TEXT_BYTES;
        let n = *index;
        *index += 1;
        // Rows carry only bounded display text so a full page always fits one desktop frame.
        let clip = |text: &PlainText| {
            PlainText::sanitize(&bounded_text(text.as_str(), MAX_APPLE_ROW_TEXT_BYTES))
        };
        let track = TrackMeta {
            title: clip(&track.title),
            artist: clip(&track.artist),
            album: track.album.as_ref().map(clip),
            ..track
        };
        let occurrence_key = format!("w{}-{}-{n}", job.generation, job.scope);
        let art_key = if with_art {
            art.record(artwork, &occurrence_key)
        } else {
            None
        };
        AppleBrowseItem::Song(AppleBrowseSongRow {
            occurrence_key,
            position: job.offset.saturating_add(n as u32),
            track,
            availability,
            art_key,
        })
    }

    /// One album or playlist card: typed reference (provider, namespace, kind, opaque handle), bounded text, an opaque
    /// cover key when Apple supplied a usable artwork template and, for a catalog playlist, Apple's stable catalog id as
    /// non-reference metadata so saved rows can tell same-named playlists apart across refreshes.
    #[allow(clippy::too_many_arguments)]
    fn browse_card(
        &mut self,
        job: &BrowseJob,
        art: &mut BrowseArtCollector,
        target: DetailTarget,
        title: &str,
        subtitle: Option<&str>,
        track_count: Option<u32>,
        catalog_id: Option<&str>,
        artwork: Option<&ArtworkTemplate>,
        with_art: bool,
    ) -> AppleBrowseItem {
        let handle = self.browse_detail_ref(job, target.clone());
        let art_key = if with_art {
            art.record(artwork, &handle)
        } else {
            None
        };
        AppleBrowseItem::Card(AppleBrowseCard {
            reference: target.reference(&handle),
            title: bounded_text(title, MAX_APPLE_CARD_TEXT_BYTES),
            subtitle: subtitle
                .map(|text| bounded_text(text, MAX_APPLE_CARD_TEXT_BYTES))
                .filter(|text| !text.is_empty()),
            track_count,
            catalog_id: catalog_id
                .filter(|id| banana_ipc::is_apple_path_id(id))
                .map(str::to_owned),
            art_key,
            year: None,
        })
    }

    fn library_song_availability(song: &LibrarySong) -> AppleRowAvailability {
        match song.track.identity {
            TrackIdentity::Catalog(_) => AppleRowAvailability::Playable,
            TrackIdentity::LibraryUpload(_) => AppleRowAvailability::UploadOnly,
            _ => AppleRowAvailability::Unavailable,
        }
    }

    fn browse_mixed_item(
        &mut self,
        job: &BrowseJob,
        art: &mut BrowseArtCollector,
        item: BrowseItem,
        row_index: &mut usize,
        with_art: bool,
    ) -> Option<AppleBrowseItem> {
        Some(match item {
            BrowseItem::Song(song) => {
                let AppleSong { track, artwork, .. } = song;
                self.browse_song_row(
                    job,
                    art,
                    row_index,
                    track,
                    AppleRowAvailability::Playable,
                    artwork.as_ref(),
                    with_art,
                )
            }
            BrowseItem::LibrarySong(song) => {
                let availability = Self::library_song_availability(&song);
                let LibrarySong { track, artwork, .. } = song;
                self.browse_song_row(
                    job,
                    art,
                    row_index,
                    track,
                    availability,
                    artwork.as_ref(),
                    with_art,
                )
            }
            BrowseItem::Album(album) => self.browse_card(
                job,
                art,
                DetailTarget::CatalogAlbum(album.id.as_str().to_owned()),
                album.title.as_str(),
                album.artist.as_ref().map(|artist| artist.as_str()),
                album.track_count,
                None,
                album.artwork.as_ref(),
                with_art,
            ),
            BrowseItem::LibraryAlbum(album) => self.browse_card(
                job,
                art,
                DetailTarget::LibraryAlbum(album.library_id.as_str().to_owned()),
                album.title.as_str(),
                album.artist.as_ref().map(|artist| artist.as_str()),
                album.track_count,
                None,
                album.artwork.as_ref(),
                with_art,
            ),
            BrowseItem::Playlist(playlist) => self.browse_card(
                job,
                art,
                DetailTarget::CatalogPlaylist(playlist.id.as_str().to_owned()),
                playlist.title.as_str(),
                playlist.curator.as_ref().map(|curator| curator.as_str()),
                playlist.track_count,
                Some(playlist.id.as_str()),
                playlist.artwork.as_ref(),
                with_art,
            ),
            BrowseItem::LibraryPlaylist(playlist) => self.browse_card(
                job,
                art,
                DetailTarget::LibraryPlaylist(playlist.library_id.as_str().to_owned()),
                playlist.title.as_str(),
                playlist.curator.as_ref().map(|curator| curator.as_str()),
                playlist.track_count,
                None,
                playlist.artwork.as_ref(),
                with_art,
            ),
        })
    }

    /// Converts one typed read result into bounded IPC rows, cards and shelves. Row keys are scoped to this account
    /// generation and page record; detail references stay opaque. Covers are recorded in display order up to
    /// [`MAX_BROWSE_ART_REFS`]; an item with no usable artwork template carries no key.
    fn browse_items(
        &mut self,
        job: &BrowseJob,
        outcome: BrowseOutcome,
        art: &mut BrowseArtCollector,
    ) -> Vec<AppleBrowseItem> {
        let mut items = Vec::new();
        let mut row_index = 0usize;
        match outcome {
            BrowseOutcome::Recommendations(page) => {
                for group in page.groups {
                    let target = DetailTarget::RecommendationGroup(group.id.as_str().to_owned());
                    let handle = self.browse_detail_ref(job, target.clone());
                    let mut nested = Vec::new();
                    for (index, item) in group
                        .items
                        .into_iter()
                        .take(MAX_APPLE_SHELF_ITEMS)
                        .enumerate()
                    {
                        // Only the preview cards a shelf shows get covers; the hidden tail needs no download and does
                        // not spend page art slots that later shelves need.
                        let with_art = index < BROWSE_SHELF_ART_COLS;
                        if let Some(item) =
                            self.browse_mixed_item(job, art, item, &mut row_index, with_art)
                        {
                            nested.push(item);
                        }
                    }
                    items.push(AppleBrowseItem::Shelf(AppleBrowseShelf {
                        reference: target.reference(&handle),
                        title: bounded_text(group.title.as_str(), MAX_APPLE_CARD_TEXT_BYTES),
                        items: nested,
                    }));
                    if items.len() >= MAX_APPLE_BROWSE_ROWS {
                        break;
                    }
                }
            }
            BrowseOutcome::Mixed(page) => {
                for item in page.items {
                    if items.len() >= MAX_APPLE_BROWSE_ROWS {
                        break;
                    }
                    if let Some(item) = self.browse_mixed_item(job, art, item, &mut row_index, true)
                    {
                        items.push(item);
                    }
                }
            }
            BrowseOutcome::LibrarySongs(page) => {
                for song in page.songs.into_iter().take(MAX_APPLE_BROWSE_ROWS) {
                    let availability = Self::library_song_availability(&song);
                    let LibrarySong { track, artwork, .. } = song;
                    items.push(self.browse_song_row(
                        job,
                        art,
                        &mut row_index,
                        track,
                        availability,
                        artwork.as_ref(),
                        true,
                    ));
                }
            }
            BrowseOutcome::LibraryAlbums(page) => {
                for album in page.albums.into_iter().take(MAX_APPLE_BROWSE_ROWS) {
                    items.push(self.browse_card(
                        job,
                        art,
                        DetailTarget::LibraryAlbum(album.library_id.as_str().to_owned()),
                        album.title.as_str(),
                        album.artist.as_ref().map(|artist| artist.as_str()),
                        album.track_count,
                        None,
                        album.artwork.as_ref(),
                        true,
                    ));
                }
            }
            BrowseOutcome::LibraryArtists(page) => {
                for artist in page.artists.into_iter().take(MAX_APPLE_BROWSE_ROWS) {
                    // Library artists carry artwork only when Apple includes it directly or on the catalog relationship.
                    items.push(self.browse_card(
                        job,
                        art,
                        DetailTarget::LibraryArtist(artist.library_id.as_str().to_owned()),
                        artist.name.as_str(),
                        None,
                        None,
                        None,
                        artist.artwork.as_ref(),
                        true,
                    ));
                }
            }
            BrowseOutcome::LibraryPlaylists(page) => {
                for playlist in page.playlists.into_iter().take(MAX_APPLE_BROWSE_ROWS) {
                    items.push(self.browse_card(
                        job,
                        art,
                        DetailTarget::LibraryPlaylist(playlist.library_id.as_str().to_owned()),
                        playlist.title.as_str(),
                        playlist.curator.as_ref().map(|curator| curator.as_str()),
                        playlist.track_count,
                        None,
                        playlist.artwork.as_ref(),
                        true,
                    ));
                }
            }
            BrowseOutcome::Search(page) => {
                // Four shelves in a fixed order, each kind in Apple's relevance order; a kind with no results has no
                // shelf. Covers are recorded in display order: songs, artists, albums, playlists.
                let SearchPage {
                    songs,
                    artists,
                    albums,
                    playlists,
                    ..
                } = page;
                let mut song_rows = Vec::new();
                for song in songs.into_iter().take(MAX_APPLE_SEARCH_SHELF_ITEMS) {
                    let AppleSong { track, artwork, .. } = song;
                    song_rows.push(self.browse_song_row(
                        job,
                        art,
                        &mut row_index,
                        track,
                        AppleRowAvailability::Playable,
                        artwork.as_ref(),
                        true,
                    ));
                }
                let mut artist_cards = Vec::new();
                for artist in artists.into_iter().take(MAX_APPLE_SEARCH_SHELF_ITEMS) {
                    artist_cards.push(self.browse_card(
                        job,
                        art,
                        DetailTarget::CatalogArtist(artist.id.as_str().to_owned()),
                        artist.name.as_str(),
                        None,
                        None,
                        Some(artist.id.as_str()),
                        artist.artwork.as_ref(),
                        true,
                    ));
                }
                let mut album_cards = Vec::new();
                for album in albums.into_iter().take(MAX_APPLE_SEARCH_SHELF_ITEMS) {
                    let mut card = self.browse_card(
                        job,
                        art,
                        DetailTarget::CatalogAlbum(album.id.as_str().to_owned()),
                        album.title.as_str(),
                        album.artist.as_ref().map(|artist| artist.as_str()),
                        album.track_count,
                        Some(album.id.as_str()),
                        album.artwork.as_ref(),
                        true,
                    );
                    if let AppleBrowseItem::Card(card) = &mut card {
                        card.year = album.year.filter(|year| (1000..=2999).contains(year));
                    }
                    album_cards.push(card);
                }
                let mut playlist_cards = Vec::new();
                for playlist in playlists.into_iter().take(MAX_APPLE_SEARCH_SHELF_ITEMS) {
                    playlist_cards.push(self.browse_card(
                        job,
                        art,
                        DetailTarget::CatalogPlaylist(playlist.id.as_str().to_owned()),
                        playlist.title.as_str(),
                        playlist.curator.as_ref().map(|curator| curator.as_str()),
                        playlist.track_count,
                        Some(playlist.id.as_str()),
                        playlist.artwork.as_ref(),
                        true,
                    ));
                }
                for (kind, title, nested) in [
                    ("songs", "Songs", song_rows),
                    ("artists", "Artists", artist_cards),
                    ("albums", "Albums", album_cards),
                    ("playlists", "Playlists", playlist_cards),
                ] {
                    if nested.is_empty() {
                        continue;
                    }
                    let target = DetailTarget::SearchShelf(kind);
                    let handle = self.browse_detail_ref(job, target.clone());
                    items.push(AppleBrowseItem::Shelf(AppleBrowseShelf {
                        reference: target.reference(&handle),
                        title: title.to_owned(),
                        items: nested,
                    }));
                }
            }
            BrowseOutcome::Tracks(page) => {
                for track in page.tracks.into_iter().take(MAX_APPLE_BROWSE_ROWS) {
                    match track {
                        BrowseTrack::Catalog(song) => {
                            let AppleSong { track, artwork, .. } = song;
                            items.push(self.browse_song_row(
                                job,
                                art,
                                &mut row_index,
                                track,
                                AppleRowAvailability::Playable,
                                artwork.as_ref(),
                                true,
                            ));
                        }
                        BrowseTrack::Library(song) => {
                            let availability = Self::library_song_availability(&song);
                            let LibrarySong { track, artwork, .. } = song;
                            items.push(self.browse_song_row(
                                job,
                                art,
                                &mut row_index,
                                track,
                                availability,
                                artwork.as_ref(),
                                true,
                            ));
                        }
                    }
                }
            }
        }
        items
    }

    /// Settles one read of the active Similar artists mix: its bands are interleaved as they settle, and a read past
    /// the mix's budget sends what was gathered rather than holding the page any longer.
    fn settle_mix(
        &mut self,
        phase: MixPhase,
        pending: Pending<AppleArtist>,
        out: &mut Vec<WorkerOut>,
    ) {
        let Some(job) = self.mix.as_ref() else {
            return;
        };
        let deadline = job.deadline;
        match pending.try_result() {
            None if Instant::now() >= deadline => {
                out.push(WorkerOut::Log("apple mix gave up: out of time".into()));
                if job_has_tracks(job) {
                    self.finish_mix(out);
                } else {
                    self.fail_mix(&CatalogError::Timeout, out);
                }
            }
            None => self.waiting.push(Waiting::Mix(phase, pending)),
            Some(Ok(page)) => self.advance_mix(phase, page, out),
            Some(Err(error)) => {
                out.push(WorkerOut::Log(format!(
                    "apple mix failed: {}",
                    error_name(&error)
                )));
                self.fail_mix(&error, out);
            }
        }
    }

    fn advance_mix(&mut self, phase: MixPhase, page: AppleArtist, out: &mut Vec<WorkerOut>) {
        if self.mix.is_none() {
            return;
        }
        let pairs = artist_pairs(&page.songs);
        self.remember_artists(&pairs);
        match phase {
            MixPhase::Extras => {
                let mut similar = VecDeque::new();
                if let Some(job) = self.mix.as_mut() {
                    for other in &page.similar {
                        if other.id != page.id && !similar.contains(&other.id) {
                            similar.push_back(other.id.clone());
                            if similar.len() >= MAX_APPLE_MIX_SIMILAR {
                                break;
                            }
                        }
                    }
                    job.similar = similar;
                }
                let Some(storefront) = self.storefront.clone() else {
                    self.fail_mix(&CatalogError::Stopped, out);
                    return;
                };
                match self.catalog.artist_songs_only(&storefront, &page.id) {
                    Ok(pending) => self
                        .waiting
                        .push(Waiting::Mix(MixPhase::SeedSongs, pending)),
                    Err(error) => {
                        out.push(WorkerOut::Log(format!(
                            "apple mix not sent: {}",
                            error_name(&error)
                        )));
                        self.fail_mix(&error, out);
                    }
                }
            }
            MixPhase::SeedSongs => {
                let tracks: Vec<TrackMeta> =
                    page.songs.into_iter().map(|song| song.track).collect();
                let next = if let Some(job) = self.mix.as_mut() {
                    job.seed_songs = tracks;
                    job.similar.pop_front()
                } else {
                    None
                };
                match next {
                    Some(id) => self.start_similar_mix(id, out),
                    None => self.finish_mix(out),
                }
            }
            MixPhase::Similar(_) => {
                let tracks: Vec<TrackMeta> =
                    page.songs.into_iter().map(|song| song.track).collect();
                let next = if let Some(job) = self.mix.as_mut() {
                    job.bands.push(tracks);
                    job.similar.pop_front()
                } else {
                    None
                };
                match next {
                    Some(id) => self.start_similar_mix(id, out),
                    None => self.finish_mix(out),
                }
            }
        }
    }

    /// Starts the next similar artist's top songs; when that read cannot start, sends the bands already held instead.
    fn start_similar_mix(&mut self, id: CatalogId, out: &mut Vec<WorkerOut>) {
        let Some(storefront) = self.storefront.clone() else {
            self.finish_or_fail_mix(&CatalogError::Stopped, out);
            return;
        };
        match self.catalog.artist_songs_only(&storefront, &id) {
            Ok(pending) => self
                .waiting
                .push(Waiting::Mix(MixPhase::Similar(id), pending)),
            Err(error) => {
                out.push(WorkerOut::Log(format!(
                    "apple mix similar read not sent: {}",
                    error_name(&error)
                )));
                self.finish_or_fail_mix(&error, out);
            }
        }
    }

    fn finish_or_fail_mix(&mut self, error: &CatalogError, out: &mut Vec<WorkerOut>) {
        if self.mix.as_ref().is_some_and(job_has_tracks) {
            self.finish_mix(out);
        } else {
            self.fail_mix(error, out);
        }
    }

    fn finish_mix(&mut self, out: &mut Vec<WorkerOut>) {
        let Some(job) = self.mix.take() else {
            return;
        };
        let tracks = interleave_mix(&job);
        if tracks.is_empty() {
            out.push(WorkerOut::Event(AppleEvent::MixFailed {
                request: job.request,
                failure: AppleMixFailure::Empty,
            }));
            return;
        }
        let pairs: Vec<(CatalogId, Vec<AppleArtistCredit>)> = tracks
            .iter()
            .filter_map(|track| match &track.identity {
                TrackIdentity::Catalog(id) => self
                    .artist_of
                    .get(id)
                    .map(|credits| (id.clone(), credits.clone())),
                _ => None,
            })
            .collect();
        out.push(WorkerOut::Event(AppleEvent::MixReady {
            request: job.request,
            tracks,
        }));
        // After the tracks so the page has made its songs before their credited artists arrive, letting a later
        // autoplay batch start from one of these Apple songs.
        if !pairs.is_empty() {
            out.push(WorkerOut::Event(AppleEvent::TrackArtists(pairs)));
        }
    }

    fn fail_mix(&mut self, error: &CatalogError, out: &mut Vec<WorkerOut>) {
        let Some(job) = self.mix.take() else {
            return;
        };
        let failure = match error {
            CatalogError::TooManyInFlight | CatalogError::Busy => AppleMixFailure::AppleBusy,
            CatalogError::NotFound => AppleMixFailure::NotFound,
            _ => AppleMixFailure::AppleUnavailable,
        };
        out.push(WorkerOut::Event(AppleEvent::MixFailed {
            request: job.request,
            failure,
        }));
    }

    fn settle(&mut self, waiting: Waiting, out: &mut Vec<WorkerOut>) {
        match waiting {
            Waiting::Storefront(generation, pending, then) => match pending.try_result() {
                None => self
                    .waiting
                    .push(Waiting::Storefront(generation, pending, then)),
                // The read of an earlier account: its storefront is not kept, and nothing is asked or said for it.
                Some(_) if generation != self.account_gen => self.stale_storefront(then, out),
                Some(Ok(storefront)) => {
                    self.storefront = Some(storefront.clone());
                    self.after_storefront(&storefront, then, out);
                }
                Some(Err(error)) => self.storefront_failed(generation, then, &error, out),
            },
            Waiting::Library(storefront, pending) => match pending.try_result() {
                None => self.waiting.push(Waiting::Library(storefront, pending)),
                Some(Ok(fingerprint)) => self.evidence(&storefront, fingerprint, None, out),
                Some(Err(error)) => self.evidence(&storefront, None, Some(&error), out),
            },
            Waiting::Search(query_id, pending) => match pending.try_result() {
                None => self.waiting.push(Waiting::Search(query_id, pending)),
                Some(Ok(list)) => {
                    // The tracks go out first, without art; the thumbnails follow one by one.
                    out.push(WorkerOut::Event(AppleEvent::SearchResults {
                        query_id,
                        tracks: list.songs.iter().map(|song| song.track.clone()).collect(),
                    }));
                    self.queue_thumbs(query_id, &list.songs, out);
                    // The artists the results came with, and the ones learned before, go out now; the rest are asked.
                    self.remember_artists(&artist_pairs(&list.songs));
                    let pairs: Vec<(CatalogId, Vec<AppleArtistCredit>)> = list
                        .songs
                        .iter()
                        .filter_map(|song| match &song.track.identity {
                            TrackIdentity::Catalog(id) => {
                                Some((id.clone(), self.artist_of.get(id)?.clone()))
                            }
                            _ => None,
                        })
                        .collect();
                    if !pairs.is_empty() {
                        out.push(WorkerOut::Event(AppleEvent::TrackArtists(pairs)));
                    }
                    self.request_artist_refs(&list.songs);
                }
                Some(Err(error)) => {
                    out.push(WorkerOut::Log(format!(
                        "apple search failed: {}",
                        error_name(&error)
                    )));
                    out.push(Self::search_failed(query_id, &error));
                }
            },
            Waiting::Artist(request, read, artist, started, pending) => {
                match pending.try_result() {
                    None => self
                        .waiting
                        .push(Waiting::Artist(request, read, artist, started, pending)),
                    Some(Ok(page)) => self.artist_core_ready(request, started, page, out),
                    // Too large for the helper: the top songs alone are asked for, so the page still opens.
                    Some(Err(CatalogError::ResponseTooLarge))
                        if read == ArtistRead::Full
                            && started.elapsed() < self.artist_policy.page_budget =>
                    {
                        out.push(WorkerOut::Log(
                        "apple artist failed: response too large, asking for the top songs only"
                            .into(),
                    ));
                        let smaller = self
                            .storefront
                            .clone()
                            .ok_or(CatalogError::Stopped)
                            .and_then(|storefront| {
                                self.catalog.artist_songs_only(&storefront, &artist)
                            });
                        match smaller {
                            Ok(pending) => self.waiting.push(Waiting::Artist(
                                request,
                                ArtistRead::SongsOnly,
                                artist,
                                started,
                                pending,
                            )),
                            Err(error) => out.push(Self::artist_failed(request, &error)),
                        }
                    }
                    Some(Err(error)) => {
                        out.push(WorkerOut::Log(format!(
                            "apple artist failed: {}",
                            error_name(&error)
                        )));
                        out.push(Self::artist_failed(request, &error));
                    }
                }
            }
            Waiting::Mix(phase, pending) => self.settle_mix(phase, pending, out),
            Waiting::ArtistExtras(request, deadline, core, pending, plain) => {
                match pending.try_result() {
                    // Out of time: the core page goes now, and a late answer of the optional read has no one waiting for it.
                    None if Instant::now() >= deadline => {
                        out.push(WorkerOut::Log(
                            "apple artist extras gave up: out of time".into(),
                        ));
                        self.emit_artist_page(request, *core, out);
                    }
                    None => self.waiting.push(Waiting::ArtistExtras(
                        request, deadline, core, pending, plain,
                    )),
                    Some(Ok(extras)) => {
                        let mut page = *core;
                        if extras.latest.is_some() {
                            page.latest = extras.latest;
                        }
                        if extras.banner.is_some() {
                            page.banner = extras.banner;
                        }
                        if extras.logo.is_some() {
                            page.logo = extras.logo;
                        }
                        page.similar = extras.similar;
                        page.settle_latest_art();
                        self.emit_artist_page(request, page, out);
                    }
                    // The optional views are only extras: the page opens without them. If Apple refused the editorial
                    // artwork extension, retry the same extras once without it so only the banner and wordmark are lost,
                    // never the latest release or the similar artists.
                    Some(Err(error)) => {
                        out.push(WorkerOut::Log(format!(
                            "apple artist extras failed: {}",
                            error_name(&error)
                        )));
                        if !plain
                            && matches!(
                                error,
                                CatalogError::Forbidden | CatalogError::InvalidRequest
                            )
                            && Instant::now() < deadline
                        {
                            self.defer_artist_extras(request, deadline, *core, true, out);
                        } else {
                            self.emit_artist_page(request, *core, out);
                        }
                    }
                }
            }
            Waiting::Artists(asked, pending) => match pending.try_result() {
                None => self.waiting.push(Waiting::Artists(asked, pending)),
                Some(Ok(list)) => {
                    let pairs = artist_pairs(&list.songs);
                    self.remember_artists(&pairs);
                    if !pairs.is_empty() {
                        out.push(WorkerOut::Event(AppleEvent::TrackArtists(pairs)));
                    }
                }
                Some(Err(error)) => {
                    // Not answered: the next time these rows show they are asked again.
                    for id in &asked {
                        self.artist_asked.remove(id);
                    }
                    out.push(WorkerOut::Log(format!(
                        "apple artist references failed: {}",
                        error_name(&error)
                    )));
                }
            },
            Waiting::Lookup(generation, rev, items, pending) => match pending.try_result() {
                None => self
                    .waiting
                    .push(Waiting::Lookup(generation, rev, items, pending)),
                // The answer of an earlier account says nothing to the router: no tracks, no artist links, no confirmation.
                Some(Ok(_)) if generation != self.account_gen => self.lookup_failed(&items),
                Some(Ok(list)) => {
                    let playable: HashSet<String> = list
                        .songs
                        .iter()
                        .filter_map(|song| match &song.track.identity {
                            banana_core::ids::TrackIdentity::Catalog(id) => {
                                Some(id.as_str().to_owned())
                            }
                            _ => None,
                        })
                        .collect();
                    // The playable ones may be queued from the page as well: the router learns them first.
                    let pairs = artist_pairs(&list.songs);
                    self.remember_artists(&pairs);
                    out.push(WorkerOut::Event(AppleEvent::Tracks(
                        list.songs.into_iter().map(|song| song.track).collect(),
                    )));
                    if !pairs.is_empty() {
                        out.push(WorkerOut::Event(AppleEvent::TrackArtists(pairs)));
                    }
                    for (entry, id) in items {
                        let engine_out = self.engine.confirmed(rev, entry, playable.contains(&id));
                        self.engine_out(engine_out, out);
                    }
                }
                Some(Err(error)) => {
                    out.push(WorkerOut::Log(format!(
                        "apple lookup failed: {}",
                        error_name(&error)
                    )));
                    self.lookup_failed(&items);
                }
            },
        }
    }
}

/// The smallest page a too large or filtered browse answer is asked for again in.
pub(crate) const BROWSE_MIN_LIMIT: u8 = 5;

/// The next smaller page size after a too large or filtered answer: 25, then 10, then 5.
fn smaller_browse_limit(limit: u8) -> u8 {
    if limit > 10 {
        10
    } else {
        BROWSE_MIN_LIMIT.min(limit)
    }
}

/// The collection a browse read belongs to, by name only, for the local log.
fn browse_key_name(key: &BrowseCollectionKey) -> &'static str {
    match key {
        BrowseCollectionKey::Recommendations => "recommendations",
        BrowseCollectionKey::RecommendationShelf(_) => "recommendation shelf",
        BrowseCollectionKey::Recent => "recent",
        BrowseCollectionKey::LibrarySongs => "library songs",
        BrowseCollectionKey::LibraryAlbums => "library albums",
        BrowseCollectionKey::LibraryArtists => "library artists",
        BrowseCollectionKey::LibraryPlaylists => "library playlists",
        BrowseCollectionKey::Tracks(_) => "tracks",
        BrowseCollectionKey::Search(_) => "search",
    }
}

/// Page size for one collection: the shared default of 25, clamped to each endpoint's own limit.
fn browse_limit(key: &BrowseCollectionKey) -> u8 {
    let rows = BROWSE_PAGE_ROWS as u8;
    match key {
        BrowseCollectionKey::Recommendations => apple_json::RECOMMENDATIONS_LIMIT.min(rows),
        BrowseCollectionKey::RecommendationShelf(_) => {
            apple_json::RECOMMENDATION_CONTENTS_LIMIT.min(rows)
        }
        BrowseCollectionKey::Recent => apple_json::RECENT_PLAYED_LIMIT.min(rows),
        BrowseCollectionKey::LibrarySongs => apple_json::LIBRARY_SONGS_LIMIT.min(rows),
        BrowseCollectionKey::LibraryAlbums => apple_json::LIBRARY_ALBUMS_LIMIT.min(rows),
        BrowseCollectionKey::LibraryArtists => apple_json::LIBRARY_ARTISTS_LIMIT.min(rows),
        BrowseCollectionKey::LibraryPlaylists => apple_json::LIBRARY_PLAYLISTS_LIMIT.min(rows),
        BrowseCollectionKey::Tracks(_) => apple_json::TRACKS_DEFAULT_LIMIT.min(rows),
        BrowseCollectionKey::Search(_) => apple_json::SEARCH_LIMIT,
    }
}

/// A failure asking again after a short backoff can fix: 429 and transient helper, timeout and server failures.
fn browse_retryable(error: &CatalogError) -> bool {
    matches!(
        error,
        CatalogError::RateLimited
            | CatalogError::Timeout
            | CatalogError::Server
            | CatalogError::Failed
            | CatalogError::NotReady
            | CatalogError::Unwritable
            | CatalogError::TooManyInFlight
            | CatalogError::Busy
    )
}

/// Maps a catalog failure to the closed code set the page sees. No raw helper text leaves the worker.
fn map_browse_error(error: &CatalogError) -> AppleBrowseFailure {
    match error {
        CatalogError::Timeout => AppleBrowseFailure::Timeout,
        CatalogError::TooManyInFlight | CatalogError::Busy | CatalogError::RateLimited => {
            AppleBrowseFailure::Busy
        }
        CatalogError::NotReady
        | CatalogError::Unwritable
        | CatalogError::Stopped
        | CatalogError::Server
        | CatalogError::Failed
        | CatalogError::Helper(_) => AppleBrowseFailure::Offline,
        CatalogError::Forbidden => AppleBrowseFailure::Forbidden,
        CatalogError::Unauthorized => AppleBrowseFailure::Expired,
        CatalogError::NotFound => AppleBrowseFailure::NotFound,
        CatalogError::InvalidRequest | CatalogError::RequestBlocked => {
            AppleBrowseFailure::InvalidRequest
        }
        CatalogError::ResponseFiltered | CatalogError::ResponseTooLarge | CatalogError::Decode => {
            AppleBrowseFailure::Malformed
        }
    }
}

/// Exponential backoff for the given attempt (2 or 3) with deterministic jitter. A rate limit doubles the base delay.
/// The helper protocol exposes no trustworthy retry delay, so the delay is always chosen locally and bounded.
fn browse_backoff(
    base: Duration,
    attempt: u8,
    rate_limited: bool,
    active_id: u32,
    generation: u64,
) -> Duration {
    let step = attempt.saturating_sub(2).min(4);
    let mut scale = 1u32 << step;
    if rate_limited {
        scale = scale.saturating_mul(2);
    }
    let delay = base.saturating_mul(scale).min(Duration::from_secs(2));
    let base_ms = delay.as_millis() as u64;
    // SplitMix64 over the request identity gives a stable jitter in [0, base/2].
    let mut x = (u64::from(active_id) << 32)
        ^ generation.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ u64::from(attempt);
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let jitter = if base_ms == 0 {
        0
    } else {
        z % (base_ms / 2 + 1)
    };
    delay.saturating_add(Duration::from_millis(jitter))
}

/// The stable key of one library playlist's count across page refreshes: the library id, never the opaque card handle.
fn playlist_count_key(generation: u64, playlist_id: &str) -> String {
    format!("{generation}:{playlist_id}")
}

/// A count read that Apple or the helper could refuse for now: rate limit, server, timeout or helper overload.
fn is_count_transient(error: &CatalogError) -> bool {
    matches!(
        error,
        CatalogError::RateLimited
            | CatalogError::Server
            | CatalogError::Timeout
            | CatalogError::Failed
            | CatalogError::Busy
            | CatalogError::NotReady
            | CatalogError::Unwritable
            | CatalogError::TooManyInFlight
    )
}

/// Exponential shared pause after a rate-limited or failed count read, capped at two seconds. The first failure waits one
/// base interval; each consecutive failure doubles it, and a 429 doubles it once more.
fn playlist_count_backoff(base: Duration, failures: u8, rate_limited: bool) -> Duration {
    let shift = failures.saturating_sub(1).min(8);
    let mut delay = base
        .saturating_mul(1u32 << shift)
        .min(Duration::from_secs(2));
    if rate_limited {
        delay = delay.saturating_mul(2).min(Duration::from_secs(2));
    }
    delay
}

/// A bounded copy of display text on a character boundary.
fn bounded_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn outcome_next_offset(outcome: &BrowseOutcome) -> Option<u32> {
    match outcome {
        BrowseOutcome::Recommendations(page) => page.next_offset,
        BrowseOutcome::Mixed(page) => page.next_offset,
        BrowseOutcome::LibrarySongs(page) => page.next_offset,
        BrowseOutcome::LibraryAlbums(page) => page.next_offset,
        BrowseOutcome::LibraryArtists(page) => page.next_offset,
        BrowseOutcome::LibraryPlaylists(page) => page.next_offset,
        BrowseOutcome::Tracks(page) => page.next_offset,
        // A search is one page: no continuation.
        BrowseOutcome::Search(_) => None,
    }
}

fn outcome_total(outcome: &BrowseOutcome) -> Option<u32> {
    match outcome {
        BrowseOutcome::LibrarySongs(page) => page.total,
        BrowseOutcome::LibraryAlbums(page) => page.total,
        BrowseOutcome::LibraryArtists(page) => page.total,
        BrowseOutcome::LibraryPlaylists(page) => page.total,
        _ => None,
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
