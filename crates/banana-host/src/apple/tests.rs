//! Tests for the Apple routes of the host: a router with a recording local engine and synthetic Apple events.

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
    AppleBrowseCard, AppleBrowseShelf, AppleBrowseSongRow, Inbound, LibAlbum, LibArtist, LibSong,
    LocalLibrary, ResourceKind, ResourceNamespace,
};
use banana_playback::{EngineError, EngineKind, PlaybackEngine};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

mod account;
mod artist_frames;
mod artist_play;
mod artists;
mod browse;
mod browse_art;
mod browse_bounds;
mod browse_meta;
mod browse_queue;
mod browse_refs;
mod favorites;
mod hires;
mod library_writes;
mod listen;
mod mix;
mod mixed_queue;
mod playback;
mod queue_covers;
mod route;
mod search_covers;
mod sign_in;
mod song_lyrics;
mod station;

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
            genre_names: Vec::new(),
            id: local_id(n).as_str().into(),
            title: PlainText::sanitize(&format!("Local {n}")),
            artist_id: ARTIST.into(),
            performer: None,
            album_id: ALBUM.into(),
            duration_ms: 60_000,
            identity: TrackIdentity::Local(local_id(n)),
            unplayable: None,
        })
        .collect();
    let ids: Vec<_> = songs.iter().map(|song| song.id.clone()).collect();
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
            single: false,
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

const COVER: &str = "/art/0123456789abcdef0123456789abcdef.jpg";

/// Names one cover that is held, and says what of it reaches the page: nothing, or one message with the path.
fn tell_cover(
    router: &mut Router,
    scope: Option<u64>,
    page: banana_ipc::ArtPage,
    slot: banana_ipc::ArtSlot,
    path: &str,
) -> Vec<Outbound> {
    let mut out = router.apple_event(AppleEvent::PageArt {
        account: 1,
        scope,
        page,
        items: vec![banana_ipc::PageArtBinding {
            slot,
            art: art(1, banana_ipc::ArtStatus::Ready, Some(path)),
        }],
    });
    out.retain(|message| match message {
        Outbound::AppleArtPage { items, .. } => items.iter().any(|i| i.art.art_url.is_some()),
        other => panic!("{other:?}"),
    });
    out
}

fn cover(router: &mut Router, query: u32, id: &str, path: &str) -> Vec<Outbound> {
    let slot = banana_ipc::ArtSlot::Picture {
        role: ArtistArtKind::Song,
        id: CatalogId::new(id).unwrap(),
    };
    tell_cover(
        router,
        None,
        banana_ipc::ArtPage::Search { query },
        slot,
        path,
    )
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

fn album(id: &str) -> AppleAlbum {
    AppleAlbum {
        id: cid(id),
        name: PlainText::sanitize("Album"),
        year: Some(2020),
        released: None,
        track_count: Some(10),
        reference: None,
    }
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
    let slot = banana_ipc::ArtSlot::Picture {
        role: kind,
        id: cid(id),
    };
    tell_cover(
        router,
        None,
        banana_ipc::ArtPage::Artist { request },
        slot,
        path,
    )
}

fn evidence(storefront: &str, fingerprint: &str) -> Option<AccountEvidence> {
    Some(AccountEvidence {
        storefront: banana_core::ids::StorefrontId::new(storefront).unwrap(),
        library_fingerprint: Some(fingerprint.into()),
    })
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
        popular: false,
        genre_names: Vec::new(),
        occurrence_key: key.into(),
        position: 0,
        track,
        availability,
        art_key: None,
        year: None,
        lyric: None,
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

// ---------- covers of the queue ----------

fn art(n: u8, state: banana_ipc::ArtStatus, path: Option<&str>) -> banana_ipc::ArtRecord {
    banana_ipc::ArtRecord {
        token: banana_ipc::ArtTokenText::from_bytes([n; 16]),
        revision: 1,
        state,
        art_url: path.map(str::to_owned),
        retry_ms: None,
    }
}

/// A queue row as these tests read it: its entry, its song id and its place.
type QueueRow = (EntryId, String, crate::QueueArtPlace);

/// The last queue the worker was told about: the account, and its rows.
fn queue_request(router: &mut Router) -> Option<(u32, Vec<QueueRow>)> {
    router.sync_queue_art();
    router
        .take_apple_requests()
        .into_iter()
        .rev()
        .find_map(|request| match request {
            AppleRequest::QueueArt { account, rows } => Some((
                account,
                rows.into_iter()
                    .map(|row| match row.track.identity {
                        TrackIdentity::Catalog(id) => {
                            (row.entry, id.as_str().to_owned(), row.place)
                        }
                        other => panic!("{other:?}"),
                    })
                    .collect(),
            )),
            _ => None,
        })
}

fn ids(rows: &[QueueRow]) -> Vec<&str> {
    rows.iter().map(|row| row.1.as_str()).collect()
}
