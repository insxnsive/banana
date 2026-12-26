//! Tests for the Apple worker. The helper is two stand-ins: a port that records the engine's commands, and a catalog link
//! that answers `apiRequest`s from canned, synthetic JSON. Art comes from a fetcher that returns a tiny PNG.

use super::*;
use crate::apple::art_registry::{
    ART_COOLDOWN, MAX_COLD_RECORDS, MAX_DEMAND_BATCH, MAX_LIVE_DEMAND, MAX_STATE_UPDATES,
};
use crate::apple::catalog::{HelperLink, LinkRecv, Notices, Polled};
use crate::art::THUMB_ART_CAP;
use crate::tests::PATIENCE;
use banana_api::apple_json::ArtworkTemplate;
use banana_api::apple_json::MotionUrl;
use banana_apple::art::ArtError;
use banana_apple::machine::UnavailableReason as Why;
use banana_apple::protocol::{
    ApiResult, AuthStatus, BrowseRequest, Command, ErrorCode, HelperError, ParamValue, Received,
    RestoreTarget, TrackInfo,
};
use banana_apple::supervisor::CommandError;
use banana_core::ids::TrackIdentity;
use banana_core::player::{
    PlayerCommand, PlayerReport, PlayerWindow, UnavailableReason, WindowSlot,
};
use banana_core::track::{PlainText, TrackMeta};
use banana_ipc::{
    AppleArtDemand, AppleArtMiss, AppleArtistFailure, AppleBrowseArtKey, ArtWant, ArtistArtKind,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};

mod account;
mod art_demand;
mod artist_albums;
mod artist_art;
mod artist_views;
mod artists;
mod browse;
mod browse_art;
mod cache;
mod catalog_search;
mod diagnostics;
mod evidence_refresh;
mod fake_catalog;
mod favorites;
mod hires;
mod listen;
mod mix;
mod moved;
mod page_art;
mod pagination;
mod playback;
mod playlist_counts;
mod queue_covers;
mod refresh;
mod requests;
mod scheduling;
mod shared_art;
mod song_lyrics;
mod station;
mod thumbnails;
mod writes;

#[derive(Clone, Default)]
struct Port(Arc<Mutex<Vec<String>>>);

impl Port {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl HelperPort for Port {
    fn send(&mut self, command: &Command) -> Result<u32, CommandError> {
        self.0.lock().unwrap().push(command.op().to_owned());
        Ok(1)
    }
    fn set_restore_target(&mut self, _: Option<RestoreTarget>) -> Result<(), CommandError> {
        Ok(())
    }
    fn retry(&mut self) {}
}

/// How one fake browse read answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrowseReply {
    Ok,
    EmptySearch,
    Status(u16),
    Malformed,
    /// The helper's own refusal of an answer over its event size limit (`error{code:"response-too-large"}`).
    TooLarge,
}

/// How the fake catalog answers.
#[derive(Default)]
struct Answers {
    sent: Vec<String>,
    inbox: VecDeque<Notice>,
    next_id: u32,
    storefront_status: Option<u16>,
    /// The first this many storefront reads answer 429.
    storefront_limited: u32,
    search_status: Option<u16>,
    /// Catalog ids the storefront has.
    playable: Vec<&'static str>,
    /// Items a songs lookup answers with besides those.
    lookup_extra: Vec<Value>,
    /// What Apple offers for an id that the storefront does not have, how often it was asked for, and the ids that other
    /// storefronts have.
    equivalents: Vec<Value>,
    equivalents_sent: Vec<String>,
    /// The songs of an ISRC (`filter[isrc]`), and the codes asked.
    isrc_songs: Vec<Value>,
    isrc_sent: Vec<String>,
    elsewhere: Vec<&'static str>,
    /// Library song ids, in API order, and the status of a library read when it fails.
    library: Vec<&'static str>,
    library_status: Option<u16>,
    /// The songs a search returns, when a test sets them. Otherwise two, 101 and 102.
    search_ids: Vec<String>,
    /// What artwork those songs carry.
    search_art: Art,
    /// The results of a search already name their artist.
    search_artists: bool,
    /// The status a lookup that asks for artists answers with, when it is not a success.
    refs_status: Option<u16>,
    /// The songs of every lookup that asks for artists.
    refs_sent: Vec<String>,
    /// A lookup that asks for artists credits each song to two named artists.
    duo_artists: bool,
    /// The artist page: its status when not a success, and the songs and albums it lists.
    artist_status: Option<u16>,
    artist_songs: Vec<String>,
    artist_albums: Vec<String>,
    /// The artist's singles, in Apple's order (none: Apple answers 404), and the offset of every read of them.
    artist_singles: Vec<String>,
    artist_singles_sent: Vec<usize>,
    artist_art: Art,
    /// The album the `latest-release` view lists, and the artists of the `similar-artists` view.
    artist_latest: Option<String>,
    artist_similar: Vec<String>,
    /// An artist read that asks for any of these views is refused by the helper as too large.
    artist_too_large: Vec<String>,
    /// The `views` of every artist read, in order.
    artist_views_sent: Vec<String>,
    /// The optional extras read carries editorial banner and wordmark artwork.
    artist_editorial: bool,
    /// The status an artist read that carries `extend=editorialArtwork` answers with, when Apple refuses it.
    artist_editorial_status: Option<u16>,
    /// The optional extras read carries a motion header.
    artist_motion: bool,
    /// Library artist cards carry catalog relationship artwork when not None.
    browse_artist_art: Art,
    /// The answer to the optional views read waits until a test lets it go.
    hold_extras: bool,
    /// The latest release of the page comes without artwork.
    latest_bare: bool,
    /// The artist page names this id instead of the one asked for.
    artist_answers_as: Option<String>,
    /// The answers to artist pages, and to lookups that ask for artists, wait here until a test lets them go.
    hold_artist: bool,
    hold_refs: bool,
    hold_search: bool,
    /// Playback lookups (plain `songs` reads) wait, and their answers name the artist of each song.
    hold_lookup: bool,
    lookup_artists: bool,
    /// What artwork the songs of a playback lookup carry.
    lookup_art: Art,
    /// The status a plain `songs` read (a playback or cover lookup) answers with, when it is not a success.
    lookup_status: Option<u16>,
    /// The storefront read and the library read of a sign-in wait.
    hold_storefront: bool,
    hold_library: bool,
    held: Vec<Notice>,
    /// Browse reads sent, as (kind, limit, offset), and the scripted answer for each.
    browse_sent: Vec<(String, u8, u32)>,
    browse_replies: VecDeque<BrowseReply>,
    /// Answers a browse read instead of the fixtures when it gives something.
    browse_script: Option<fn(&BrowseRequest) -> Option<Value>>,
    /// While held, browse answers wait in `browse_held` until the test releases them.
    browse_hold: bool,
    browse_held: VecDeque<Notice>,
    /// Storefront code the storefront read answers with; defaults to `FAKE_STOREFRONT`.
    storefront: Option<&'static str>,
    /// Artwork templates for browse fixtures; defaults to none so older browse tests see keyless items.
    browse_art: Art,
    /// Apple's optional `meta.total` added to browse fixtures.
    browse_total: Option<u32>,
    /// A count read of the Road trip playlist fixture also returns two music videos after its three songs.
    browse_playlist_videos: bool,
    /// Adds two library playlists that share a name.
    browse_twins: bool,
    /// When nonzero, the recommendations fixture returns this many shelves of ten nested playlists each.
    browse_shelves: usize,
    /// The shelves the first recommendations page answers with, when a test sets them.
    groups: Option<Value>,
    /// The stations asked for songs, in order, and the scripted answer for each: song ids or a status.
    stations_sent: Vec<String>,
    station_replies: VecDeque<Result<Vec<&'static str>, u16>>,
    /// No station is answered.
    station_silent: bool,
    /// The `ids` of every read of several artists, what it answers with, and its status when it is not a success. While
    /// silent, it is not answered.
    shelf_artists_sent: Vec<String>,
    shelf_artists: Vec<Value>,
    shelf_artists_status: Option<u16>,
    shelf_artists_silent: bool,
    /// Catalog searches across all four kinds, as (term, limit), and the scripted answer for each.
    search_all_sent: Vec<(String, u8)>,
    search_all_replies: VecDeque<BrowseReply>,
    /// A catalog search across all four kinds finds nothing.
    search_all_empty: bool,
    /// The songs of the likes sent, in order, and the scripted answer for each: a status, or nothing for success.
    favorites_sent: Vec<String>,
    favorite_replies: VecDeque<Option<u16>>,
    /// No like is answered.
    favorite_silent: bool,
    /// The songs whose lyrics were asked for, as storefront/id, and the scripted answer for each: Apple's text or a status.
    lyrics_sent: Vec<String>,
    lyrics_replies: VecDeque<Result<Value, u16>>,
    /// No question about lyrics is answered.
    lyrics_silent: bool,
    /// What a read says about `inFavorites`; nothing leaves the attribute out. Counts those reads.
    in_favorites: Option<bool>,
    favorite_checks: usize,
    /// The library changes sent, as (command, playlist id or name or kind, ids), and the scripted answer for each.
    writes_sent: Vec<(&'static str, String, Vec<String>)>,
    write_replies: VecDeque<Option<u16>>,
    /// No library change is answered.
    write_silent: bool,
    /// What a read of one library playlist answers: a status (1 stands for no answer) and its attributes.
    details: (Option<u16>, Value),
    /// The catalog ids a read of the `p.mine` playlist returns, in order.
    mine: Vec<String>,
    /// The library ids of its entries, in order. Empty: `i.m0`, `i.m1` and so on. An id that starts with `i.v` is a video.
    mine_ids: Vec<String>,
    /// How many further reads of `p.mine` still answer with the list it had before the last change.
    mine_lag: Option<(u32, Vec<String>)>,
}

/// Artwork of the songs a search returns.
#[derive(Clone, Copy, Default, PartialEq)]
enum Art {
    #[default]
    None,
    /// Each song has an image of its own.
    Own,
    /// Every song names the same image.
    Shared,
    /// A template with `{c}` instead of `bb`, like some real Apple artwork URLs.
    Crop,
}

fn template(id: &str, art: Art) -> Option<String> {
    let name = match art {
        Art::None => return None,
        Art::Own | Art::Crop => id,
        Art::Shared => "shared",
    };
    let crop = if art == Art::Crop { "{c}" } else { "bb" };
    Some(format!(
        "https://is1-ssl.mzstatic.com/image/thumb/{name}/{{w}}x{{h}}{crop}.{{f}}"
    ))
}

/// The address a thumbnail of this song is fetched from when Rust resolves the template (`{c}` becomes `bb`).
fn thumb_url(id: &str, art: Art) -> String {
    template(id, art)
        .expect("a song with art")
        .replace("{w}", "300")
        .replace("{h}", "300")
        .replace("{c}", "bb")
        .replace("{f}", "jpg")
}

/// The address an editorial banner or logo is fetched from at its own wide or transparent rendition.
fn editorial_url(id: &str, width: u16, height: u16, png: bool) -> String {
    template(id, Art::Own)
        .expect("an editorial template")
        .replace("{w}", &width.to_string())
        .replace("{h}", &height.to_string())
        .replace("{f}", if png { "png" } else { "jpg" })
}

/// The playback URL the helper sends for a template with `{c}`: it fills w, h and f but leaves `{c}` as sent.
fn helper_playback_url(id: &str, edge: u16) -> String {
    let edge = edge.to_string();
    template(id, Art::Crop)
        .expect("crop art template")
        .replace("{w}", &edge)
        .replace("{h}", &edge)
        .replace("{f}", "jpg")
}

/// The worker's canonical source key for a resolved artwork URL.
fn source_key(url: &str) -> String {
    art_source_key(&ArtworkUrl::parse(url).expect("valid artwork url"))
}

/// Synthetic storefront id the fake storefront read answers with.
const FAKE_STOREFRONT: &str = "us";

#[derive(Clone, Default)]
struct Link(Arc<Mutex<Answers>>);

const PNG: [u8; 12] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];

#[derive(Default)]
struct Fetcher {
    /// Fetches started.
    count: AtomicUsize,
    /// Every address fetched, in order.
    urls: Mutex<Vec<String>>,
    running: AtomicUsize,
    /// The most fetches that ran at the same time.
    most: AtomicUsize,
    /// When not 0, the size of the image every fetch returns.
    size: AtomicUsize,
    /// Every fetch fails.
    broken: std::sync::atomic::AtomicBool,
    /// Fetches whose URL contains this text fail as if unreachable.
    fail_contains: Mutex<Option<String>>,
    /// Fetches whose URL contains any of these texts return an image over the cover limit.
    big_contains: Mutex<Vec<&'static str>>,
    /// How long a fetch takes, in milliseconds. 0 means 100.
    delay: AtomicUsize,
}

impl ArtFetcher for Fetcher {
    fn fetch_motion(
        &self,
        url: &MotionUrl,
        _: u64,
        _: &dyn Fn() -> bool,
    ) -> Result<Vec<u8>, ArtError> {
        self.urls.lock().unwrap().push(url.as_str().to_owned());
        let name = url.as_str().rsplit('/').next().unwrap_or_default();
        if self.broken.load(Ordering::SeqCst) {
            return Err(ArtError::Fetch);
        }
        Ok(match name {
            "master.m3u8" => b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=9,CODECS=\"avc1.1\",RESOLUTION=1920x1080\nwide.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=5,CODECS=\"avc1.1\",RESOLUTION=1280x720\nsmall.m3u8\n".to_vec(),
            "wide.m3u8" | "small.m3u8" => {
                let file = name.replace("m3u8", "mp4");
                format!("#EXTM3U\n#EXT-X-MAP:URI=\"{file}\",BYTERANGE=\"8@0\"\n#EXTINF:4,\n{file}\n")
                    .into_bytes()
            }
            _ => b"\0\0\0\x18ftypiso5".to_vec(),
        })
    }

    fn fetch(&self, url: &ArtworkUrl) -> Result<Vec<u8>, ArtError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        self.urls.lock().unwrap().push(url.as_str().to_owned());
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        let delay = self.delay.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(if delay == 0 {
            100
        } else {
            delay as u64
        }));
        self.running.fetch_sub(1, Ordering::SeqCst);
        if self.broken.load(Ordering::SeqCst)
            || self
                .fail_contains
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|needle| url.as_str().contains(needle))
        {
            return Err(ArtError::Fetch);
        }
        if self
            .big_contains
            .lock()
            .unwrap()
            .iter()
            .any(|needle| url.as_str().contains(needle))
        {
            let mut body = PNG.to_vec();
            body.resize(COVER_MAX_BYTES as usize + 1, 0);
            return Ok(body);
        }
        match self.size.load(Ordering::SeqCst) {
            0 => Ok(PNG.to_vec()),
            size => {
                let mut body = PNG.to_vec();
                body.resize(size, 0);
                Ok(body)
            }
        }
    }
}

/// The pause between two polls of a rig.
const LOOK_PAUSE: Duration = Duration::from_millis(5);

struct Rig {
    worker: Worker<Port>,
    rx: mpsc::Receiver<WorkerMsg>,
    port: Port,
    link: Link,
    /// Helper answers the catalog handed on as not its own. Only [`new_rig_with_config`] records them.
    unclaimed: Arc<Mutex<Vec<u32>>>,
    fetcher: Arc<Fetcher>,
    diagnostics: Arc<Mutex<Vec<String>>>,
    /// Set when a page shows every cover it is told of: the account number and the last demand it sent.
    page: Option<(u32, u32)>,
}

fn new_rig(playable: &[&'static str]) -> Rig {
    let link = Link::default();
    link.0.lock().unwrap().playable = playable.to_vec();
    let catalog = Catalog::new(link.clone(), |_| {}, || {}).expect("catalog");
    let port = Port::default();
    let fetcher = Arc::new(Fetcher::default());
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let ring = Arc::clone(&diagnostics);
    let (tx, rx) = mpsc::channel();
    let mut worker = Worker::new(
        port.clone(),
        catalog,
        Box::new(move || ring.lock().unwrap().clone()),
        ArtPipe {
            fetcher: fetcher.clone(),
            store: Arc::new(MemoryArt::default()),
        },
        tx,
    );
    worker.evidence_retry = Duration::from_millis(2);
    Rig {
        worker,
        rx,
        port,
        link,
        unclaimed: Arc::default(),
        fetcher,
        diagnostics,
        page: None,
    }
}

thread_local! {
    /// The items each token was named for on the rig's page.
    static PLACES: std::cell::RefCell<HashMap<[u8; 16], Vec<Place>>> = std::cell::RefCell::default();
}

/// An item of a page that can have a cover.
type Place = (Option<u64>, ArtPage, ArtSlot);

impl Rig {
    /// From now on a page shows every cover the worker names, and asks for the ones it does not have.
    fn showing(mut self) -> Self {
        self.page = Some((0, 0));
        self.show(&mut Vec::new(), 0);
        self
    }

    /// The page's side of what `out` says from `from` on. It also gives the account number again after an account change,
    /// as the host does.
    fn show(&mut self, out: &mut Vec<WorkerOut>, from: usize) {
        let Some((mut account, mut sequence)) = self.page else {
            return;
        };
        let mut from = from;
        loop {
            if self.worker.art_account.is_none() {
                account += 1;
                self.worker.handle(queue_art(account, &[]), out);
            }
            let mut wants = Vec::new();
            PLACES.with_borrow_mut(|places| {
                for event in events(&out[from..]) {
                    match event {
                        AppleEvent::PageArt {
                            scope, page, items, ..
                        } => {
                            for item in items {
                                let place = (*scope, page.clone(), item.slot.clone());
                                let known = places.entry(item.art.token.bytes()).or_default();
                                if !known.contains(&place) {
                                    known.push(place);
                                }
                                if item.art.state != ArtStatus::Ready {
                                    wants.push(ArtWant {
                                        token: item.art.token.clone(),
                                        revision: item.art.revision,
                                        visibility: ArtVisibility::Visible,
                                    });
                                }
                            }
                        }
                        AppleEvent::BrowseScopeRetired { scope: gone, .. } => {
                            for known in places.values_mut() {
                                known.retain(|(scope, ..)| *scope != Some(*gone));
                            }
                        }
                        _ => {}
                    }
                }
            });
            from = out.len();
            if wants.is_empty() {
                break;
            }
            for add in wants.chunks(MAX_DEMAND_BATCH) {
                sequence += 1;
                let demand = AppleRequest::ArtDemand(AppleArtDemand {
                    generation: account,
                    subscription: 1,
                    sequence,
                    add: add.to_vec(),
                    remove: Vec::new(),
                });
                self.worker.handle(WorkerMsg::Requests(vec![demand]), out);
            }
        }
        self.page = Some((account, sequence));
    }

    /// A search answer with these songs.
    fn search_covers(&mut self, query: u32, songs: &[AppleSong], out: &mut Vec<WorkerOut>) {
        let from = out.len();
        self.worker.register_songs(songs);
        let pictures = self.worker.song_pictures(songs);
        self.worker
            .tell_pictures(ArtPage::Search { query }, pictures, out);
        self.show(out, from);
    }

    fn send(&mut self, message: WorkerMsg) -> Vec<WorkerOut> {
        let mut out = Vec::new();
        self.worker.handle(message, &mut out);
        self.show(&mut out, 0);
        out
    }

    /// Polls (and takes art results) until `done` holds for everything seen so far. Fails after `PATIENCE`.
    fn until(&mut self, mut done: impl FnMut(&[WorkerOut]) -> bool) -> Vec<WorkerOut> {
        let end = Instant::now() + PATIENCE;
        let mut seen = Vec::new();
        while !done(&seen) {
            assert!(Instant::now() < end, "timed out; saw {seen:?}");
            self.look(&mut seen);
        }
        seen
    }

    /// Polls until `done` holds for the rig itself, such as the reads it has sent. Fails after `PATIENCE`.
    fn until_rig(&mut self, mut done: impl FnMut(&Self) -> bool) -> Vec<WorkerOut> {
        let end = Instant::now() + PATIENCE;
        let mut seen = Vec::new();
        while !done(self) {
            assert!(Instant::now() < end, "timed out; saw {seen:?}");
            self.look(&mut seen);
        }
        seen
    }

    /// One poll, and a pause.
    fn look(&mut self, seen: &mut Vec<WorkerOut>) {
        let from = seen.len();
        while let Ok(message) = self.rx.try_recv() {
            self.worker.handle(message, seen);
        }
        self.worker.poll(seen);
        self.show(seen, from);
        std::thread::sleep(LOOK_PAUSE);
    }

    /// Polls (and takes art results) for a while: as many polls as fit in `time` on a free computer. A slow or busy one
    /// takes longer for them, but the worker's clock moves on by `time` only, so nothing falls due that would not on a
    /// free one.
    fn drain(&mut self, time: Duration) -> Vec<WorkerOut> {
        let mut seen = Vec::new();
        for _ in 0..time.as_millis().div_ceil(LOOK_PAUSE.as_millis()) {
            let start = Instant::now();
            self.look(&mut seen);
            self.worker.clock += start.elapsed().saturating_sub(LOOK_PAUSE);
        }
        seen
    }

    fn sent(&self) -> Vec<String> {
        self.link.0.lock().unwrap().sent.clone()
    }

    fn browse_sent(&self) -> Vec<(String, u8, u32)> {
        self.link.0.lock().unwrap().browse_sent.clone()
    }

    fn hold_browse(&mut self) {
        self.link.0.lock().unwrap().browse_hold = true;
    }

    /// Moves one held browse answer into the link's inbox, if one is waiting.
    fn release_one_browse(&mut self) -> bool {
        let mut a = self.link.0.lock().unwrap();
        match a.browse_held.pop_front() {
            Some(notice) => {
                a.inbox.push_back(notice);
                true
            }
            None => false,
        }
    }

    fn release_all_browse(&mut self) {
        let mut a = self.link.0.lock().unwrap();
        a.browse_hold = false;
        while let Some(notice) = a.browse_held.pop_front() {
            a.inbox.push_back(notice);
        }
    }

    fn script_browse(&mut self, replies: impl IntoIterator<Item = BrowseReply>) {
        self.link.0.lock().unwrap().browse_replies = replies.into_iter().collect();
    }

    fn release_search(&mut self) {
        let mut answers = self.link.0.lock().unwrap();
        answers.hold_search = false;
        let held = std::mem::take(&mut answers.held);
        answers.inbox.extend(held);
    }

    /// Releases held storefront or library fingerprint answers into the link's inbox.
    fn release_account_reads(&mut self) {
        let mut answers = self.link.0.lock().unwrap();
        answers.hold_storefront = false;
        answers.hold_library = false;
        let held = std::mem::take(&mut answers.held);
        answers.inbox.extend(held);
    }

    /// Polls the worker by hand until every browse job has been answered or retired (for tests that release held
    /// replies part way through).
    fn settle_browse_work(&mut self) {
        let end = Instant::now() + PATIENCE;
        let mut out = Vec::new();
        loop {
            while let Ok(message) = self.rx.try_recv() {
                self.worker.handle(message, &mut out);
            }
            self.worker.poll(&mut out);
            if self.worker.browse.jobs.is_empty() && self.worker.browse.active_ids.is_empty() {
                break;
            }
            assert!(
                Instant::now() < end,
                "browse work never settled: saw {out:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Sends one browse read and collects its page or failure, whether the worker answered at once or after polling.
    fn browse(&mut self, id: u32, request: AppleBrowseRequest) -> Vec<WorkerOut> {
        let mut out = self.send(browse_msg(id, request));
        let answered = |out: &[WorkerOut]| {
            pages(out).iter().any(|page| page.0 == id)
                || failures(out).iter().any(|failure| failure.0 == id)
        };
        if !answered(&out) {
            out.extend(self.until(|seen| answered(seen)));
        }
        out
    }
}

fn events(out: &[WorkerOut]) -> Vec<&AppleEvent> {
    out.iter()
        .filter_map(|o| match o {
            WorkerOut::Event(e) => Some(e),
            WorkerOut::Log(_) | WorkerOut::SignOutOwed(_) | WorkerOut::SignedIn(_) => None,
        })
        .collect()
}

fn logs(out: &[WorkerOut]) -> Vec<&str> {
    out.iter()
        .filter_map(|o| match o {
            WorkerOut::Log(line) => Some(line.as_str()),
            WorkerOut::Event(_) | WorkerOut::SignOutOwed(_) | WorkerOut::SignedIn(_) => None,
        })
        .collect()
}

fn notice(event: Event) -> WorkerMsg {
    WorkerMsg::Notice(Notice::Event(Received {
        event,
        reply_to: None,
    }))
}

fn auth(state: AuthState) -> WorkerMsg {
    notice(Event::AuthStatus(AuthStatus {
        configured: true,
        state,
        reason: None,
    }))
}

fn slot(entry: u64, id: &str) -> WindowSlot {
    WindowSlot {
        entry: EntryId::from_raw(entry),
        track: TrackMeta {
            identity: TrackIdentity::Catalog(CatalogId::new(id).unwrap()),
            library_id: None,
            title: PlainText::sanitize("t"),
            artist: PlainText::sanitize("a"),
            album: None,
            duration_ms: Some(180_000),
        },
    }
}

fn load(current: Option<WindowSlot>, next: [Option<WindowSlot>; 2]) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Player(PlayerCommand::LoadWindow(
        PlayerWindow {
            rev: WindowRev(1),
            current,
            next,
            playing: true,
            position_ms: 0,
        },
    ))])
}

fn now_playing(id: &str, artwork: Option<&str>) -> WorkerMsg {
    notice(Event::NowPlaying(NowPlaying::Item(TrackInfo {
        id: id.into(),
        title: PlainText::sanitize("t"),
        artist: PlainText::sanitize("a"),
        album: PlainText::sanitize("b"),
        duration_ms: 180_000,
        artwork: artwork.and_then(ArtworkUrl::parse),
    })))
}

fn search(query_id: u32) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Search {
        query_id,
        query: "song".into(),
    }])
}

/// Sets what the fake catalog answers to a search.
fn answer_search(rig: &Rig, ids: &[&str], art: Art) {
    let mut answers = rig.link.0.lock().unwrap();
    answers.search_ids = ids.iter().map(|id| (*id).to_owned()).collect();
    answers.search_art = art;
}

/// Each item of a page that has its cover in some output, once, with the path.
fn shown(out: &[WorkerOut]) -> Vec<(Place, String)> {
    let mut shown = Vec::new();
    let mut add = |place: Place, path: &Option<String>| {
        if let Some(path) = path {
            let cover = (place, path.clone());
            if !shown.contains(&cover) {
                shown.push(cover);
            }
        }
    };
    for event in events(out) {
        match event {
            AppleEvent::PageArt {
                scope, page, items, ..
            } => {
                for item in items {
                    add((*scope, page.clone(), item.slot.clone()), &item.art.art_url);
                }
            }
            AppleEvent::ArtState { records, .. } => PLACES.with_borrow(|places| {
                for record in records {
                    for place in places.get(&record.token.bytes()).into_iter().flatten() {
                        add(place.clone(), &record.art_url);
                    }
                }
            }),
            _ => {}
        }
    }
    shown
}

/// The covers of search results in some output: query, track id and route path, in order.
fn covers(out: &[WorkerOut]) -> Vec<(u32, String, String)> {
    shown(out)
        .into_iter()
        .filter_map(|((_, page, slot), path)| match (page, slot) {
            (ArtPage::Search { query }, ArtSlot::Picture { id, .. }) => {
                Some((query, id.as_str().to_owned(), path))
            }
            _ => None,
        })
        .collect()
}

fn songs_with_art(ids: &[String], art: Art) -> Vec<AppleSong> {
    ids.iter()
        .map(|id| AppleSong {
            popular: false,
            isrc: None,
            genre_names: Vec::new(),
            track: slot(1, id).track,
            artwork: template(id, art).and_then(|url| ArtworkTemplate::parse(&url)),
            artist: None,
            artists: Vec::new(),
            album_id: None,
            year: None,
            lyric: None,
        })
        .collect()
}

fn numbered(prefix: &str, count: usize) -> Vec<String> {
    (0..count).map(|n| format!("{prefix}{n}")).collect()
}

/// What a fetcher saw, sorted: every address it was asked for.
fn fetched(rig: &Rig) -> Vec<String> {
    let mut urls = rig.fetcher.urls.lock().unwrap().clone();
    urls.sort();
    urls
}

fn arts(out: &[WorkerOut]) -> Vec<(EntryId, String)> {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::Art { entry, path } => Some((*entry, path.clone())),
            _ => None,
        })
        .collect()
}

/// The covers of browse items in some output: generation, collection, scope, art key, resource id and route path.
fn browse_arts(
    out: &[WorkerOut],
) -> Vec<(u64, CollectionScope, u64, AppleBrowseArtKey, String, String)> {
    shown(out)
        .into_iter()
        .filter_map(|((scope, page, slot), path)| match (page, slot) {
            (
                ArtPage::Browse {
                    generation,
                    collection,
                },
                ArtSlot::Item { key, id },
            ) => Some((generation, collection, scope?, key, id, path)),
            _ => None,
        })
        .collect()
}

fn item_art_key(item: &AppleBrowseItem) -> Option<AppleBrowseArtKey> {
    match item {
        AppleBrowseItem::Song(row) => row.art_key.clone(),
        AppleBrowseItem::Card(card) => card.art_key.clone(),
        AppleBrowseItem::Shelf(_) => None,
    }
}

fn item_resource_id(item: &AppleBrowseItem) -> Option<String> {
    match item {
        AppleBrowseItem::Song(row) => Some(row.occurrence_key.clone()),
        AppleBrowseItem::Card(card) => Some(card.reference.id.clone()),
        AppleBrowseItem::Shelf(_) => None,
    }
}

/// The `(song, artist)` pairs in some output, in order.
fn pairs(out: &[WorkerOut]) -> Vec<(String, String)> {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::TrackArtists(pairs) => Some(pairs.clone()),
            _ => None,
        })
        .flatten()
        .map(|(song, artists)| (song.as_str().to_owned(), artists[0].id.as_str().to_owned()))
        .collect()
}

fn artist_request(request: u32, artist: &str) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Artist {
        request,
        artist: CatalogId::new(artist).unwrap(),
    }])
}

fn mix_request(request: u32, artist: &str) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Mix {
        request,
        artist: CatalogId::new(artist).unwrap(),
    }])
}

/// The pictures of an artist page in some output: request, kind, id and path, in order.
fn pictures(out: &[WorkerOut]) -> Vec<(u32, ArtistArtKind, String, String)> {
    shown(out)
        .into_iter()
        .filter_map(|((_, page, slot), path)| match (page, slot) {
            (ArtPage::Artist { request }, ArtSlot::Picture { role, id }) => {
                Some((request, role, id.as_str().to_owned(), path))
            }
            _ => None,
        })
        .collect()
}

/// Everything of artist pages and artist lookups in some output.
/// [`artist_traffic`] without the songs' artists, which are looked up after the page and may arrive at any time.
fn page_traffic(out: &[WorkerOut]) -> usize {
    let songs_artists = events(out)
        .into_iter()
        .filter(|event| matches!(event, AppleEvent::TrackArtists(_)))
        .count();
    artist_traffic(out) - songs_artists
}

fn artist_traffic(out: &[WorkerOut]) -> usize {
    events(out)
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                AppleEvent::ArtistPage { .. }
                    | AppleEvent::ArtistFailed { .. }
                    | AppleEvent::PageArt {
                        page: ArtPage::Artist { .. },
                        ..
                    }
                    | AppleEvent::TrackArtists(_)
            )
        })
        .count()
}

/// Lets the held answers go, as if the helper answered now.
fn release(rig: &Rig) {
    let mut a = rig.link.0.lock().unwrap();
    let held = std::mem::take(&mut a.held);
    a.inbox.extend(held);
}

/// Polls until the catalog has been asked for a path that contains `part`.
fn wait_for_request(rig: &mut Rig, part: &str) {
    for _ in 0..200 {
        rig.drain(Duration::from_millis(10));
        if rig.sent().iter().any(|p| p.contains(part)) {
            return;
        }
    }
    panic!("never asked for {part}: {:?}", rig.sent());
}

/// The sign-in evidence in some output.
fn evidence_events(out: &[WorkerOut]) -> usize {
    events(out)
        .into_iter()
        .filter(|e| matches!(e, AppleEvent::Account(AppleAccount::SignedIn(_))))
        .count()
}

fn signed_in_rig(playable: &[&'static str]) -> Rig {
    let mut rig = new_rig(playable);
    rig.send(auth(AuthState::SignedIn));
    rig.until(|seen| evidence_events(seen) == 1);
    rig
}

fn new_rig_with_config(playable: &[&'static str], max_in_flight: usize, timeout: Duration) -> Rig {
    use crate::apple::catalog::CatalogConfig;
    let link = Link::default();
    link.0.lock().unwrap().playable = playable.to_vec();
    let unclaimed = Arc::new(Mutex::new(Vec::new()));
    let handed_on = Arc::clone(&unclaimed);
    let catalog = Catalog::with_config(
        link.clone(),
        move |notice| {
            if let Notice::Event(received) = notice
                && let Some(id) = received.reply_to
            {
                handed_on.lock().unwrap().push(id);
            }
        },
        || {},
        CatalogConfig {
            max_in_flight,
            timeout,
        },
    )
    .expect("catalog");
    let port = Port::default();
    let fetcher = Arc::new(Fetcher::default());
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let ring = Arc::clone(&diagnostics);
    let (tx, rx) = mpsc::channel();
    let mut worker = Worker::new(
        port.clone(),
        catalog,
        Box::new(move || ring.lock().unwrap().clone()),
        ArtPipe {
            fetcher: fetcher.clone(),
            store: Arc::new(MemoryArt::default()),
        },
        tx,
    );
    worker.evidence_retry = Duration::from_millis(2);
    Rig {
        worker,
        rx,
        port,
        link,
        unclaimed,
        fetcher,
        diagnostics,
        page: None,
    }
}

fn quick_browse(rig: &mut Rig) {
    let policy = &mut rig.worker.browse.policy;
    policy.load_more_cooldown = Duration::ZERO;
    policy.refresh_cooldown = Duration::ZERO;
    policy.retry_base = Duration::from_millis(2);
    policy.count_pace = Duration::ZERO;
}

type PageEvent = (
    u32,
    u64,
    u64,
    AppleBrowseRequest,
    Vec<AppleBrowseItem>,
    Option<String>,
);

fn pages(out: &[WorkerOut]) -> Vec<PageEvent> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::BrowsePage {
                id,
                generation,
                scope,
                collection: _,
                request,
                items,
                next_cursor,
                total: _,
                playlist_genre_key: _,
            } => Some((
                *id,
                *generation,
                *scope,
                request.clone(),
                items.clone(),
                next_cursor.clone(),
            )),
            _ => None,
        })
        .collect()
}

fn page_for(out: &[WorkerOut], id: u32) -> Option<PageEvent> {
    pages(out).into_iter().find(|page| page.0 == id)
}

type FailureEvent = (
    u32,
    u64,
    AppleBrowseView,
    Option<ResourceRef>,
    AppleBrowseFailure,
);

fn detail_ref(namespace: ResourceNamespace, kind: ResourceKind, id: &str) -> ResourceRef {
    ResourceRef {
        provider: ResourceProvider::AppleMusic,
        namespace,
        kind,
        id: id.into(),
    }
}

fn failures(out: &[WorkerOut]) -> Vec<FailureEvent> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::BrowseFailed {
                id,
                generation,
                view,
                detail,
                code,
            } => Some((*id, *generation, *view, detail.clone(), *code)),
            _ => None,
        })
        .collect()
}

fn failure_for(out: &[WorkerOut], id: u32) -> Option<FailureEvent> {
    failures(out).into_iter().find(|failure| failure.0 == id)
}

fn states(out: &[WorkerOut]) -> Vec<(u64, AppleBrowseEnabled)> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::BrowseState {
                generation,
                enabled,
            } => Some((*generation, *enabled)),
            _ => None,
        })
        .collect()
}

fn retired(out: &[WorkerOut]) -> Vec<u64> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::BrowseScopeRetired { scope, .. } => Some(*scope),
            _ => None,
        })
        .collect()
}

fn req(view: AppleBrowseView) -> AppleBrowseRequest {
    AppleBrowseRequest {
        view,
        detail: None,
        cursor: None,
        refresh: false,
        query: None,
    }
}

fn browse_msg(id: u32, request: AppleBrowseRequest) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Browse { id, request }])
}

/// Opens more lists than the worker keeps, so every list read before is gone.
fn browse_past_the_cache(rig: &mut Rig, first_id: u32) {
    for n in 0..=MAX_BROWSE_COLLECTIONS as u32 {
        let search = AppleBrowseRequest {
            query: Some(format!("words {first_id} {n}")),
            ..req(AppleBrowseView::Search)
        };
        let out = rig.browse(first_id + n, search);
        assert!(page_for(&out, first_id + n).is_some(), "{out:?}");
    }
}

/// Signs in and returns the new browse account generation from the `BrowseState` the worker emits after the
/// existing account authorization.
fn sign_in_browse(rig: &mut Rig) -> u64 {
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen).iter().any(|event| {
            matches!(
                event,
                AppleEvent::BrowseState { enabled, .. } if enabled.library_songs
            )
        })
    });
    events(&out)
        .into_iter()
        .rev()
        .find_map(|event| match event {
            AppleEvent::BrowseState {
                generation,
                enabled,
            } if enabled.library_songs => Some(*generation),
            _ => None,
        })
        .expect("browse state generation")
}

fn page_event(out: &[WorkerOut]) -> &AppleEvent {
    events(out)
        .into_iter()
        .find(|e| matches!(e, AppleEvent::ArtistPage { .. }))
        .unwrap_or_else(|| panic!("no page in {out:?}"))
}

fn live_count_job(generation: u64, scope: u64, n: usize) -> PlaylistCountJob {
    PlaylistCountJob {
        generation,
        scope,
        collection: CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: "c1".into(),
            revision: 1,
        },
        resource_id: format!("dz{n}"),
        playlist_id: LibraryId::new(format!("p.proof{n}")).unwrap(),
        offset: 0,
        pages: 0,
        count: 0,
        attempt: 0,
        pending: None,
    }
}

fn count_reads(rig: &Rig) -> usize {
    rig.browse_sent()
        .iter()
        .filter(|(kind, ..)| kind == "libraryPlaylistTracks")
        .count()
}

fn artist_play_test_song(id: &str, title: &str, isrc: &str, artist: &str) -> AppleSong {
    apple_json::parse_songs(&json!({"data": [{
        "type": "songs", "id": id,
        "attributes": {"name": title, "artistName": "Artist", "isrc": isrc,
            "durationInMillis": 180000, "playParams": {"id": id, "kind": "song"}},
        "relationships": {"artists": {"data": [{"id": artist, "type": "artists"}]}}
    }]}))
    .unwrap()
    .songs
    .remove(0)
}

fn start_artist_play_for_test(rig: &mut Rig) {
    let artist = CatalogId::new("51").unwrap();
    rig.worker.storefront = Some(StorefrontId::new(FAKE_STOREFRONT).unwrap());
    let mut seed = ArtistRecordings::default();
    assert!(seed.insert(&artist_play_test_song("1", "Top", "USABC2500001", "51")));
    rig.worker
        .artist_play_seeds
        .push_back((artist.clone(), seed, 1));
    rig.send(WorkerMsg::Requests(vec![AppleRequest::ArtistPlay {
        request: 77,
        artist,
    }]));
}

fn track(id: &str) -> TrackMeta {
    slot(1, id).track
}

/// A worker that knows its storefront, with quick downloads.
fn art_rig(playable: &[&'static str]) -> Rig {
    let mut rig = new_rig(playable);
    rig.worker.storefront = Some(StorefrontId::new(FAKE_STOREFRONT).unwrap());
    rig.worker.art_registry.retry_base = Duration::from_millis(20);
    rig.fetcher.delay.store(1, Ordering::SeqCst);
    rig
}

/// Registers one song per id, each with an image of its own, and returns their bindings.
fn known_songs(rig: &mut Rig, ids: &[String]) -> Vec<ArtBinding> {
    rig.worker.register_songs(&songs_with_art(ids, Art::Own));
    let tracks: Vec<TrackMeta> = ids.iter().map(|id| track(id)).collect();
    rig.worker
        .bindings_for_tracks(&tracks)
        .into_iter()
        .map(|binding| binding.expect("registered"))
        .collect()
}

fn demand(
    rig: &mut Rig,
    sequence: u64,
    bindings: &[ArtBinding],
    priority: ArtPriority,
) -> ArtDemandReply {
    let batch = ArtDemand {
        sequence,
        add: bindings
            .iter()
            .map(|binding| (binding.token, binding.revision, priority))
            .collect(),
        remove: Vec::new(),
    };
    rig.worker.apply_demand(batch, &mut Vec::new())
}

/// Polls until no cover is queued, downloading or waiting for a retry. Fails after `PATIENCE`.
fn art_idle(rig: &mut Rig) -> Vec<WorkerOut> {
    let end = Instant::now() + PATIENCE;
    let mut seen = Vec::new();
    loop {
        let from = seen.len();
        while let Ok(message) = rig.rx.try_recv() {
            rig.worker.handle(message, &mut seen);
        }
        rig.worker.poll(&mut seen);
        rig.show(&mut seen, from);
        let worker = &rig.worker;
        if worker.art_queue.is_empty()
            && worker.art_running.is_empty()
            && worker.art_in_flight.is_empty()
            && worker.art_registry.is_idle()
        {
            return seen;
        }
        assert!(Instant::now() < end, "the covers never settled");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The host's queue: the first id plays, the next 25 are pinned, the rest only have a token.
fn queue_art(account: u32, ids: &[String]) -> WorkerMsg {
    let rows = ids
        .iter()
        .enumerate()
        .map(|(index, id)| QueueArtRow {
            entry: EntryId::from_raw(index as u64 + 1),
            track: track(id),
            place: match index {
                0 => QueueArtPlace::Current,
                1..=25 => QueueArtPlace::Next,
                _ => QueueArtPlace::Later,
            },
        })
        .collect();
    WorkerMsg::Requests(vec![AppleRequest::QueueArt { account, rows }])
}

fn ready(art: &ArtRecord) -> bool {
    art.state == ArtStatus::Ready && art.art_url.is_some()
}

/// The covers told for page items, in order: the page, the item's place and the record.
fn page_covers(out: &[WorkerOut]) -> Vec<(ArtPage, ArtSlot, ArtRecord)> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::PageArt { page, items, .. } => Some(
                items
                    .iter()
                    .map(|item| (page.clone(), item.slot.clone(), item.art.clone()))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect()
}

fn want(sequence: u32, art: &ArtRecord) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::ArtDemand(AppleArtDemand {
        generation: 1,
        subscription: 1,
        sequence,
        add: vec![ArtWant {
            token: art.token.clone(),
            revision: art.revision,
            visibility: ArtVisibility::Visible,
        }],
        remove: Vec::new(),
    })])
}
