//! Covers of add-on search results, artist pages and release pages.
//!
//! An add-on names a picture by address, and that address is never fetched as it comes: `banana_api` accepts the picture
//! hosts of the add-on's own source only, and the page gets the local `/art/` path the picture is held at. The results go
//! out first and the covers follow as they arrive, so a slow picture never holds up a search. Pictures stay in memory only.

use super::{AddonEvent, EventKind, EventSink};
use crate::art::MemoryArt;
use banana_api::{
    ApiError,
    covers::{HttpCovers, banner_url, cover_url, large_cover_url},
    soundcloud::Artwork,
};
use banana_ipc::{CoverOf, Outbound, ProviderCover};
use std::{
    collections::{BTreeMap, HashMap, VecDeque, hash_map::Entry},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    thread,
};

/// How many covers download at once.
const THREADS: usize = 4;
/// The largest cover a result may have. A 300 px one is about 30 KB.
const MAX_COVER_BYTES: usize = 256 * 1024;
/// The largest picture that is drawn large or as a banner on an artist or release page.
const MAX_LARGE_BYTES: usize = 512 * 1024;
/// After this many downloads without a connection the rest of the search keeps its placeholders.
const MAX_OFFLINE: usize = THREADS;

/// No query id is this large.
const NO_SEARCH: u64 = u64::MAX;

type PendingCover = (String, usize, Vec<(Option<CoverOf>, u32)>);

type Fetch = Arc<dyn Fn(&str) -> Result<Artwork, ApiError> + Send + Sync>;

/// The page a set of covers is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Page {
    /// Search results: only the newest search of a source gets covers.
    Search,
    /// The artists, albums and playlists of a search, which have a query id of their own.
    Catalog,
    /// An artist or release page. The page keeps each one it loaded, so its pictures are never dropped for a newer one.
    Browse,
}

/// One picture of an artist or release page to get.
#[derive(Debug)]
pub struct Wanted {
    /// Its place on the page, as `providerBrowseArt` counts.
    pub index: u32,
    /// The address the add-on gave.
    pub address: String,
    pub size: Size,
}

/// How large the page draws a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Row,
    /// The page's own picture and the releases.
    Large,
    /// The wide picture of an artist's page.
    Banner,
}

/// Downloads the covers of the newest search and drops what is left of an older one.
pub struct Covers {
    art: Arc<MemoryArt>,
    fetch: Fetch,
    /// The search the user asked for last, for each source, since a search of all sources asks every add-on. Replies can
    /// come in another order, so covers belong to this one and never to the reply that came last.
    newest: Mutex<BTreeMap<(String, Page), Arc<AtomicU64>>>,
    /// Rises for a source when its add-on goes or signs out: downloads that began before that end.
    rounds: Mutex<BTreeMap<String, Arc<AtomicU64>>>,
}

impl std::fmt::Debug for Covers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Covers").finish_non_exhaustive()
    }
}

/// One picture that arrived, for every place that shows it.
#[derive(Debug)]
pub struct Arrived {
    page: Page,
    source: String,
    query_id: u32,
    covers: Vec<ProviderCover>,
}

impl Covers {
    /// Covers from the sources' own picture hosts, kept in `art`.
    pub fn new(art: Arc<MemoryArt>) -> Self {
        let http = HttpCovers::new();
        Self::with_fetch(art, Arc::new(move |url| http.fetch(url)))
    }

    pub(super) fn with_fetch(art: Arc<MemoryArt>, fetch: Fetch) -> Self {
        Self {
            art,
            fetch,
            newest: Mutex::default(),
            rounds: Mutex::default(),
        }
    }

    /// The user searches `source`: nothing more is downloaded for its results before, and only this search gets covers.
    pub fn expect(&self, source: &str, query_id: u32) {
        self.latest(source, Page::Search)
            .store(query_id.into(), Ordering::SeqCst);
    }

    /// The add-on of `source` was turned off, removed or signed out: none of its pictures is downloaded again.
    pub fn let_go(&self, source: &str, off: bool) {
        self.round(source).fetch_add(1, Ordering::SeqCst);
        self.art.let_go(source, off);
    }

    /// An add-on of `source` runs.
    pub fn welcome(&self, source: &str) {
        self.art.welcome(source);
    }

    /// The same as [`Self::expect`] for a request for artists, albums and playlists. The tracks' covers go on.
    pub fn expect_catalog(&self, source: &str, query_id: u32) {
        self.latest(source, Page::Catalog)
            .store(query_id.into(), Ordering::SeqCst);
    }

    /// Answers with the covers already held, and downloads the others. `wanted` names a result by its list (`None` for
    /// tracks) and place, with the picture address its add-on gave. All of one call are tracks, or none is. A late
    /// answer to an older search gets none and leaves the newer one alone.
    pub fn start(
        &self,
        source: &str,
        query_id: u32,
        wanted: &[(Option<CoverOf>, u32, String)],
        sink: &EventSink,
    ) -> Option<Outbound> {
        let page = if wanted.first().is_some_and(|(of, ..)| of.is_some()) {
            Page::Catalog
        } else {
            Page::Search
        };
        if !self.current(source, page, query_id) {
            return None;
        }
        let wanted = wanted.iter().filter_map(|(of, index, address)| {
            Some((*of, *index, cover_url(source, address)?, MAX_COVER_BYTES))
        });
        self.get(page, source, query_id, wanted, sink)
    }

    /// [`Covers::start`] for an artist or release page.
    pub fn start_browse(
        &self,
        source: &str,
        query_id: u32,
        wanted: &[Wanted],
        sink: &EventSink,
    ) -> Option<Outbound> {
        let wanted = wanted.iter().filter_map(|one| {
            let (url, max) = match one.size {
                Size::Row => (cover_url(source, &one.address)?, MAX_COVER_BYTES),
                Size::Large => (large_cover_url(source, &one.address)?, MAX_LARGE_BYTES),
                Size::Banner => (banner_url(source, &one.address)?, MAX_LARGE_BYTES),
            };
            Some((None, one.index, url, max))
        });
        self.get(Page::Browse, source, query_id, wanted, sink)
    }

    fn get(
        &self,
        page: Page,
        source: &str,
        query_id: u32,
        wanted: impl Iterator<Item = (Option<CoverOf>, u32, String, usize)>,
        sink: &EventSink,
    ) -> Option<Outbound> {
        let search = u64::from(query_id);
        let newest = self.latest(source, page);
        let mut held = Vec::new();
        // One download for each address, however many places show it: an artist's avatar also stands in for every
        // release without a picture of its own.
        let mut missing: VecDeque<PendingCover> = VecDeque::new();
        let mut queued = HashMap::new();
        for (of, index, url, max) in wanted {
            match self.art.find_source(&url) {
                Some(art_url) => held.push(ProviderCover { index, art_url, of }),
                None => match queued.entry(url.clone()) {
                    Entry::Occupied(at) => missing[*at.get()].2.push((of, index)),
                    Entry::Vacant(at) => {
                        at.insert(missing.len());
                        missing.push_back((url, max, vec![(of, index)]));
                    }
                },
            }
        }
        let threads = missing.len().min(THREADS);
        let round = self.round(source);
        let began = round.load(Ordering::SeqCst);
        let missing = Arc::new(Mutex::new(missing));
        let offline = Arc::new(AtomicUsize::new(0));
        for _ in 0..threads {
            let (missing, offline) = (Arc::clone(&missing), Arc::clone(&offline));
            let (art, fetch) = (Arc::clone(&self.art), Arc::clone(&self.fetch));
            let (newest, sink) = (Arc::clone(&newest), Arc::clone(sink));
            let round = Arc::clone(&round);
            let source = source.to_owned();
            // A thread that cannot start leaves its share to the others, or the placeholders in place.
            let _ = thread::Builder::new()
                .name("banana-addon-art".into())
                .spawn(move || {
                    while (page == Page::Browse || newest.load(Ordering::SeqCst) == search)
                        && offline.load(Ordering::SeqCst) < MAX_OFFLINE
                        && round.load(Ordering::SeqCst) == began
                    {
                        let next = missing
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .pop_front();
                        let Some((url, max, places)) = next else {
                            return;
                        };
                        let picture = match fetch(&url) {
                            Ok(picture) if picture.bytes.len() <= max => picture,
                            Err(ApiError::Offline) => {
                                offline.fetch_add(1, Ordering::SeqCst);
                                continue;
                            }
                            _ => continue,
                        };
                        if round.load(Ordering::SeqCst) != began {
                            return;
                        }
                        let art_url =
                            art.insert_from(&source, &url, picture.kind.into(), picture.bytes);
                        let told = sink(AddonEvent {
                            id: String::new(),
                            run: 0,
                            kind: EventKind::Cover(Arrived {
                                page,
                                source: source.clone(),
                                query_id,
                                covers: places
                                    .into_iter()
                                    .map(|(of, index)| ProviderCover {
                                        index,
                                        of,
                                        art_url: art_url.clone(),
                                    })
                                    .collect(),
                            }),
                        });
                        if !told {
                            return;
                        }
                    }
                });
        }
        message(page, source, query_id, held)
    }

    fn round(&self, source: &str) -> Arc<AtomicU64> {
        let mut rounds = self.rounds.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(rounds.entry(source.to_owned()).or_default())
    }

    fn latest(&self, source: &str, page: Page) -> Arc<AtomicU64> {
        let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = newest
            .entry((source.to_owned(), page))
            .or_insert_with(|| Arc::new(AtomicU64::new(NO_SEARCH)));
        Arc::clone(slot)
    }

    fn current(&self, source: &str, page: Page, query_id: u32) -> bool {
        page == Page::Browse
            || self.latest(source, page).load(Ordering::SeqCst) == u64::from(query_id)
    }

    /// The page message for a cover that arrived, unless the user has searched for something else since.
    pub fn arrived(&self, arrived: Arrived) -> Option<Outbound> {
        let Arrived {
            page,
            source,
            query_id,
            covers,
        } = arrived;
        self.current(&source, page, query_id)
            .then(|| message(page, &source, query_id, covers))
            .flatten()
    }
}

fn message(
    page: Page,
    source: &str,
    query_id: u32,
    covers: Vec<ProviderCover>,
) -> Option<Outbound> {
    let source = source.to_owned();
    (!covers.is_empty()).then_some(match page {
        Page::Search | Page::Catalog => Outbound::ProviderSearchArt {
            source,
            query_id,
            covers,
        },
        Page::Browse => Outbound::ProviderBrowseArt {
            source,
            query_id,
            covers,
        },
    })
}
