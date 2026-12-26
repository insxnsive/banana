use super::*;
use banana_addon::{AccountState, AccountView, AddonView, MANIFEST_FILE};
use banana_core::ids::EntryId;
use banana_core::ids::TrackIdentity;
use banana_core::player::{
    PlayerCommand, PlayerReport, PlayerWindow, UnavailableReason, WindowRev,
};
use banana_store::MemoryPrefsBackend;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

/// How a fake add-on answers one frame from Banana.
type Behavior = fn(&Value) -> Vec<Value>;

fn hello_search(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search"]})],
        Some("search") => vec![json!({"type": "results", "id": message["id"], "tracks": [
            {"id": "sc-1", "title": "Night Drive", "artist": "Uploader",
             "permalink": "https://soundcloud.com/uploader/night-drive", "durationMs": 200000},
            // No artist: credit is never blank, so this one is left out.
            {"id": "sc-2", "title": "No credit", "artist": " ",
             "permalink": "https://soundcloud.com/uploader/no-credit"},
            // A playlist is not a song.
            {"id": "sc-3", "title": "A set", "artist": "Uploader",
             "permalink": "https://soundcloud.com/uploader/sets/a-set"}
        ]})],
        _ => Vec::new(),
    }
}

fn hello_only(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search"]})],
        _ => Vec::new(),
    }
}

fn silent(_: &Value) -> Vec<Value> {
    Vec::new()
}

fn greedy(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => {
            // The manifest does not list `resolve`.
            vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search", "resolve"]})]
        }
        _ => Vec::new(),
    }
}

fn liar(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![
            json!({"type": "hello", "protocol": 1, "capabilities": ["search"]}),
            json!({"type": "results", "id": 999, "tracks": []}),
        ],
        _ => Vec::new(),
    }
}

/// Fifty tracks with title, artist and album at the longest the checks allow.
fn longest(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search"]})],
        Some("search") => {
            let tracks: Vec<Value> = (0..banana_addon::MAX_TRACKS)
                .map(|n| {
                    json!({"id": format!("sc-{n}"), "title": "t".repeat(512), "artist": "a".repeat(512),
                     "album": "b".repeat(512), "durationMs": 200_000,
                     "permalink": format!("https://soundcloud.com/uploader/song-{n:02}")})
                })
                .collect();
            vec![json!({"type": "results", "id": message["id"], "tracks": tracks})]
        }
        _ => Vec::new(),
    }
}

/// Answers every search twice.
fn twice(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search"]})],
        Some("search") => {
            let answer = json!({"type": "results", "id": message["id"], "tracks": []});
            vec![answer.clone(), answer]
        }
        _ => Vec::new(),
    }
}

#[derive(Default)]
struct Spy {
    launches: AtomicUsize,
    live: AtomicUsize,
    /// The ids of the ones that still run.
    alive: Mutex<Vec<String>>,
    removed: Mutex<Vec<String>>,
    /// Every `hello` Banana sent, as the add-on read it.
    hellos: Mutex<Vec<Value>>,
    /// The `action` of every `account` request, in the order the add-on read them.
    account_actions: Mutex<Vec<String>>,
    /// Every message about playback, as a listening add-on read it.
    heard: Mutex<Vec<Value>>,
    /// Set to have add-ons ignore `shutdown`, so only force ends them.
    stubborn: AtomicBool,
    /// Set to have Windows refuse to remove a sandbox.
    sandbox_in_use: AtomicBool,
    /// Set to have Windows refuse to start a program.
    no_launch: AtomicBool,
}

struct FakeLauncher {
    behaviors: HashMap<String, Behavior>,
    spy: Arc<Spy>,
}

struct FakeProcess {
    ended: Arc<AtomicBool>,
    spy: Arc<Spy>,
    id: String,
    counted: bool,
}

impl AddonProcess for FakeProcess {
    fn exited(&mut self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    fn kill(&mut self) {
        self.ended.store(true, Ordering::SeqCst);
        if std::mem::take(&mut self.counted) {
            self.spy.live.fetch_sub(1, Ordering::SeqCst);
            let mut alive = self.spy.alive.lock().unwrap();
            if let Some(at) = alive.iter().position(|id| *id == self.id) {
                alive.remove(at);
            }
        }
    }
}

impl Drop for FakeProcess {
    fn drop(&mut self) {
        self.kill();
    }
}

fn read_frame(input: &mut impl Read) -> Option<Value> {
    let mut length = [0u8; 4];
    input.read_exact(&mut length).ok()?;
    let mut body = vec![0u8; u32::from_le_bytes(length) as usize];
    input.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn write_frame(output: &mut impl Write, value: &Value) -> bool {
    let body = serde_json::to_vec(value).unwrap();
    output
        .write_all(&u32::try_from(body.len()).unwrap().to_le_bytes())
        .and_then(|()| output.write_all(&body))
        .and_then(|()| output.flush())
        .is_ok()
}

impl Launcher for FakeLauncher {
    fn launch(&mut self, found: &Discovered, exe: &Path) -> io::Result<Launched> {
        assert!(exe.starts_with(std::fs::canonicalize(&found.folder).unwrap()));
        let behavior = *self
            .behaviors
            .get(&found.id)
            .ok_or_else(|| io::Error::other("no fake"))?;
        if self.spy.no_launch.load(Ordering::SeqCst) {
            return Err(io::Error::other("refused"));
        }
        let (mut from_banana, to_addon) = io::pipe()?;
        let (from_addon, mut to_banana) = io::pipe()?;
        let (stderr, mut err_out) = io::pipe()?;
        let ended = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&ended);
        let spy = Arc::clone(&self.spy);
        thread::spawn(move || {
            let _ = err_out.write_all(b"noise the host throws away\n");
            while let Some(message) = read_frame(&mut from_banana) {
                if message["type"] == "shutdown" {
                    if spy.stubborn.load(Ordering::SeqCst) {
                        return;
                    }
                    break;
                }
                if message["type"] == "hello" {
                    spy.hellos.lock().unwrap().push(message.clone());
                }
                if message["type"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("listen"))
                {
                    spy.heard.lock().unwrap().push(message.clone());
                }
                if message["type"] == "account" {
                    let action = message["action"].as_str().unwrap_or_default();
                    spy.account_actions.lock().unwrap().push(action.to_owned());
                }
                for answer in behavior(&message) {
                    if !write_frame(&mut to_banana, &answer) {
                        break;
                    }
                }
            }
            done.store(true, Ordering::SeqCst);
        });
        self.spy.launches.fetch_add(1, Ordering::SeqCst);
        self.spy.live.fetch_add(1, Ordering::SeqCst);
        self.spy.alive.lock().unwrap().push(found.id.clone());
        Ok(Launched {
            stdin: Box::new(to_addon),
            stdout: Box::new(from_addon),
            stderr: Box::new(stderr),
            process: Box::new(FakeProcess {
                ended,
                spy: Arc::clone(&self.spy),
                id: found.id.clone(),
                counted: true,
            }),
        })
    }

    fn remove_sandbox(&mut self, id: &str) -> io::Result<()> {
        assert!(
            !self.spy.alive.lock().unwrap().iter().any(|one| one == id),
            "a process still runs in it"
        );
        if self.spy.sandbox_in_use.load(Ordering::SeqCst) {
            return Err(io::Error::other("in use"));
        }
        self.spy.removed.lock().unwrap().push(id.to_owned());
        Ok(())
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("banana-addons-host-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn addon(&self, id: &str, source: &str) {
        let folder = self.0.join(id);
        std::fs::create_dir_all(folder.join("bin")).unwrap();
        let manifest = json!({
            "schema": 1, "id": id, "name": format!("Add-on {id}"), "version": "0.1.0", "kind": "provider",
            "disclaimer": "Probably not allowed by the service. Use at your own risk.",
            "provider": {"source": source, "executable": "bin/addon.exe", "capabilities": ["search", "browse", "browseTracks", "account", "play", "library"]}
        });
        std::fs::write(
            folder.join(MANIFEST_FILE),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        std::fs::write(folder.join("bin").join("addon.exe"), id.as_bytes()).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A store whose writes a test can read back.
#[derive(Clone, Default)]
struct SharedStore(Arc<Mutex<MemoryPrefsBackend>>);

impl PrefsBackend for SharedStore {
    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        self.0.lock().unwrap().read()
    }

    fn write_atomic(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.lock().unwrap().write_atomic(bytes)
    }
}

impl SharedStore {
    fn saved(&self) -> Option<Value> {
        self.read()
            .unwrap()
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
    }
}

struct Harness {
    addons: Addons,
    events: mpsc::Receiver<AddonEvent>,
    store: SharedStore,
    spy: Arc<Spy>,
    now: Instant,
    _scratch: Scratch,
}

impl Harness {
    fn new(tag: &str, addons: &[(&str, &str, Behavior)]) -> Self {
        Self::with_fakes(tag, addons, &[])
    }

    /// `not_installed` are fake processes for add-ons the test installs itself.
    fn with_fakes(
        tag: &str,
        addons: &[(&str, &str, Behavior)],
        not_installed: &[(&str, Behavior)],
    ) -> Self {
        let scratch = Scratch::new(tag);
        let mut behaviors: HashMap<String, Behavior> = not_installed
            .iter()
            .map(|&(id, behavior)| (id.to_owned(), behavior))
            .collect();
        for &(id, source, behavior) in addons {
            scratch.addon(id, source);
            behaviors.insert(id.to_owned(), behavior);
        }
        let spy = Arc::new(Spy::default());
        let (tx, events) = mpsc::channel();
        let tx = Mutex::new(tx);
        let sink: EventSink = Arc::new(move |event| tx.lock().unwrap().send(event).is_ok());
        let store = SharedStore::default();
        let addons = Addons::with_store(
            scratch.0.clone(),
            Box::new(store.clone()),
            Box::new(FakeLauncher {
                behaviors,
                spy: Arc::clone(&spy),
            }),
            sink,
        );
        Self {
            addons,
            events,
            store,
            spy,
            now: Instant::now(),
            _scratch: scratch,
        }
    }

    fn folder(&self, id: &str) -> PathBuf {
        self._scratch.0.join(id)
    }

    /// Records the folder of `id` as the signed release Banana installed, as the installer does after its checks.
    fn record_release(&mut self, id: &str) {
        let folder = self.folder(id);
        let executable = banana_addon::hash_file(&folder.join("bin").join("addon.exe")).unwrap();
        let package = banana_addon::folder_digest(&folder).unwrap();
        self.addons.enabled.mark_verified(
            id,
            banana_addon::Release {
                executable,
                package,
            },
        );
    }

    /// Feeds events until `done` holds for what came out, or fails after 30 seconds: a busy runner can take more than five
    /// to start a test add-on, and a test that passes never waits that long.
    fn until(&mut self, mut done: impl FnMut(&[Outbound]) -> bool) -> Vec<Outbound> {
        let mut out = Vec::new();
        let give_up = Instant::now() + Duration::from_secs(30);
        while !done(&out) {
            let left = give_up.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out; got {out:?}");
            if let Ok(event) = self.events.recv_timeout(left) {
                out.extend(self.addons.event(event, self.now));
            }
        }
        out
    }

    fn request(&mut self, request: AddonRequest) -> Vec<Outbound> {
        self.addons.request(request, self.now)
    }

    /// Feeds events until every process that was told to end has ended, and what waited for it is done.
    fn settled(&mut self) -> Vec<Outbound> {
        let mut out = Vec::new();
        while !self.addons.stopping.is_empty() {
            let event = self.events.recv_timeout(Duration::from_secs(5)).unwrap();
            out.extend(self.addons.event(event, self.now));
        }
        out
    }

    fn uninstall(&mut self, id: &str) -> Vec<Outbound> {
        let mut out = self.request(AddonRequest::Uninstall { id: id.into() });
        out.extend(self.settled());
        out
    }

    fn switch(&mut self, id: &str, enabled: bool) -> Vec<Outbound> {
        self.request(AddonRequest::SetEnabled {
            id: id.into(),
            enabled,
        })
    }

    fn search(&mut self, query_id: u32, query: &str) -> Vec<Outbound> {
        self.request(AddonRequest::Search {
            query_id,
            source: "soundcloud".into(),
            query: query.into(),
        })
    }
}

fn list(out: &[Outbound]) -> Option<&[AddonView]> {
    out.iter().rev().find_map(|message| match message {
        Outbound::Addons { addons, .. } => Some(addons.as_slice()),
        _ => None,
    })
}

fn state_of(out: &[Outbound], id: &str) -> Option<(AddonState, Option<&'static str>)> {
    list(out)?
        .iter()
        .find(|view| view.id == id)
        .map(|view| (view.state, view.problem))
}

fn has_state(id: &'static str, state: AddonState) -> impl FnMut(&[Outbound]) -> bool {
    move |out| state_of(out, id).is_some_and(|(seen, _)| seen == state)
}

fn results(out: &[Outbound]) -> Vec<(u32, bool, usize)> {
    out.iter()
        .filter_map(|message| match message {
            Outbound::ProviderSearchResults {
                query_id,
                failed,
                tracks,
                ..
            } => Some((*query_id, *failed, tracks.len())),
            _ => None,
        })
        .collect()
}

#[test]
fn without_add_ons_nothing_is_written_or_started_and_settings_gets_the_official_cards() {
    let mut harness = Harness::new("none", &[]);
    assert!(harness.addons.start(harness.now).is_empty());
    let out = harness.request(AddonRequest::Refresh);
    assert_eq!(
        list(&out)
            .unwrap()
            .iter()
            .map(|view| (view.id.as_str(), view.state, view.official))
            .collect::<Vec<_>>(),
        [
            ("soundcloud-web", AddonState::Available, true),
            ("spotify-librespot", AddonState::Available, true),
            ("lastfm", AddonState::Available, true),
        ]
    );
    assert_eq!(harness.store.saved(), None);
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 0);
    // A search of a source no add-on serves fails at once instead of hanging.
    assert_eq!(results(&harness.search(1, "x")), [(1, true, 0)]);
}

#[test]
fn a_new_add_on_is_off_and_turning_it_on_pins_its_hash_starts_it_and_searches() {
    let mut harness = Harness::new("on", &[("soundcloud-web", "soundcloud", hello_search)]);
    let out = harness.addons.start(harness.now);
    assert_eq!(
        state_of(&out, "soundcloud-web"),
        Some((AddonState::Off, None))
    );
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 0);

    let out = harness.switch("soundcloud-web", true);
    assert_eq!(
        state_of(&out, "soundcloud-web"),
        Some((AddonState::Starting, None))
    );
    let pinned = harness.store.saved().unwrap();
    assert_eq!(
        pinned["enabled"]["soundcloud-web"],
        json!(
            banana_addon::hash_file(&harness.folder("soundcloud-web").join("bin/addon.exe"))
                .unwrap()
        )
    );
    harness.until(has_state("soundcloud-web", AddonState::On));

    assert!(harness.search(7, "night drive").is_empty());
    let out = harness.until(|out| !results(out).is_empty());
    let Some(Outbound::ProviderSearchResults {
        source,
        query_id,
        tracks,
        failed,
        ..
    }) = out.first()
    else {
        panic!("expected results, got {out:?}");
    };
    assert_eq!(
        (source.as_str(), *query_id, *failed),
        ("soundcloud", 7, false)
    );
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].artist.as_str(), "Uploader");
    assert!(matches!(
        &tracks[0].identity,
        TrackIdentity::SoundCloud(link) if link.as_str() == "https://soundcloud.com/uploader/night-drive"
    ));
}

/// Lets add-on `id` list `catalogSearch` in its `hello`, as the manifest of a release that finds artists would.
fn allow_catalog_search(harness: &Harness, id: &str) {
    let path = harness.folder(id).join(MANIFEST_FILE);
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    manifest["provider"]["capabilities"] = json!(["search", "catalogSearch"]);
    std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

/// A running add-on `id` with `catalogSearch`.
fn catalog_harness(id: &'static str, behavior: Behavior) -> Harness {
    let mut harness = Harness::new(id, &[(id, "soundcloud", behavior)]);
    allow_catalog_search(&harness, id);
    harness.addons.start(harness.now);
    harness.switch(id, true);
    harness.until(has_state(id, AddonState::On));
    harness
}

fn ask_catalog(harness: &mut Harness, query_id: u32, query: &str) -> Vec<Outbound> {
    harness.request(AddonRequest::SearchCatalog {
        query_id,
        source: "soundcloud".into(),
        query: query.into(),
    })
}

/// The answers to catalog requests: query id, failed, and how many artists and collections.
fn catalogs(out: &[Outbound]) -> Vec<(u32, bool, usize, usize)> {
    out.iter()
        .filter_map(|message| match message {
            Outbound::ProviderSearchCatalog {
                query_id,
                failed,
                artists,
                collections,
                ..
            } => Some((*query_id, *failed, artists.len(), collections.len())),
            _ => None,
        })
        .collect()
}

fn hello_catalog() -> Value {
    json!({"type": "hello", "protocol": 1, "capabilities": ["search", "catalogSearch"]})
}

fn one_track(message: &Value) -> Value {
    json!({"type": "results", "id": message["id"],
        "tracks": [{"id": "sc-1", "title": "HIT IT", "artist": "inoqx",
            "permalink": "https://soundcloud.com/inoqx/hit-it", "durationMs": 146000,
            "artworkUrl": "https://i1.sndcdn.com/artworks-song-large.jpg"}]})
}

/// Answers searches with a track, and catalog requests with three artists (one with a page address that is not a
/// SoundCloud profile) and an album.
fn finds_catalog(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![hello_catalog()],
        Some("search") => vec![one_track(message)],
        Some("catalogSearch") if message["query"] == "broken" => {
            vec![json!({"type": "error", "id": message["id"], "code": "offline"})]
        }
        Some("catalogSearch") => vec![json!({"type": "catalog", "id": message["id"],
        "artists": [
            {"id": "soundcloud:users:7", "name": "inoqx", "permalink": "https://soundcloud.com/inoqx",
             "avatarUrl": "https://i1.sndcdn.com/avatars-abc-large.jpg", "description": "Long profile text",
             "location": "Somewhere", "followersCount": 1200, "trackCount": 40, "verified": false},
            {"id": "soundcloud:users:8", "name": "Elsewhere", "permalink": "https://evil.example/inoqx"},
            {"id": "soundcloud:users:9", "name": "inoqx archive", "permalink": "https://soundcloud.com/inoqx-archive"}
        ],
        "collections": [
            {"id": "soundcloud:playlists:3", "title": "LOST FILES", "kind": "album", "artist": "inoqx",
             "permalink": "https://soundcloud.com/inoqx/sets/lost-files", "releaseYear": "2025", "trackCount": 8,
             "artworkUrl": "https://i1.sndcdn.com/artworks-lost-large.jpg"}
        ]})],
        _ => Vec::new(),
    }
}

/// Answers every search, and never a catalog request.
fn slow_catalog(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![hello_catalog()],
        Some("search") => vec![one_track(message)],
        _ => Vec::new(),
    }
}

/// Answers a search for the tracks with artists.
fn crossed_catalog(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![hello_catalog()],
        Some("search") => {
            vec![json!({"type": "catalog", "id": message["id"], "artists": [], "collections": []})]
        }
        _ => Vec::new(),
    }
}

#[test]
fn a_catalog_request_brings_checked_artists_and_collections_and_their_covers_to_the_page() {
    let mut harness = catalog_harness("catalog", finds_catalog);
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::default(),
        Arc::new(|url| Ok(picture(url))),
    ));
    assert!(ask_catalog(&mut harness, 9, "inoqx").is_empty());
    let out = harness.until(|out| all_covers(out, 9).len() == 2);
    let Some(Outbound::ProviderSearchCatalog {
        artists,
        collections,
        failed: false,
        ..
    }) = out.first()
    else {
        panic!("expected a catalog, got {out:?}");
    };
    // The artist whose page is not a SoundCloud profile is left out; the others keep their order.
    let names: Vec<_> = artists.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["inoqx", "inoqx archive"]);
    assert_eq!(artists[0].permalink, "https://soundcloud.com/inoqx");
    assert_eq!(
        (artists[0].followers_count, artists[0].track_count),
        (Some(1200), Some(40))
    );
    // No profile text on a result card.
    assert_eq!(
        (&artists[0].description, &artists[0].location),
        (&None, &None)
    );
    assert_eq!(collections.len(), 1);
    assert_eq!(
        collections[0].permalink,
        "https://soundcloud.com/inoqx/sets/lost-files"
    );
    // Each cover names its list, and the page never sees a picture's remote address.
    let mut places: Vec<_> = all_covers(&out, 9)
        .iter()
        .map(|cover| (cover.of == Some(CoverOf::Artist), cover.index))
        .collect();
    places.sort_unstable();
    assert_eq!(places, [(false, 0), (true, 0)]);
    let page = serde_json::to_string(&out).unwrap();
    assert!(!page.contains("sndcdn"), "{page}");

    // An error answer fails that request alone.
    assert!(ask_catalog(&mut harness, 10, "broken").is_empty());
    let out = harness.until(|out| !catalogs(out).is_empty());
    assert_eq!(catalogs(&out), [(10, true, 0, 0)]);
    assert!(harness.search(11, "broken").is_empty());
    let out = harness.until(|out| !results(out).is_empty());
    assert_eq!(results(&out), [(11, false, 1)]);
}

#[test]
fn searches_never_wait_for_a_catalog_request_and_only_the_newest_one_waits_its_turn() {
    let mut harness = catalog_harness("slowcat", slow_catalog);
    assert!(ask_catalog(&mut harness, 1, "ino").is_empty());
    // The add-on never answers the catalog request, and search after search is still sent and answered at once.
    for query_id in [2, 3, 4, 5, 6] {
        assert!(harness.search(query_id, "inoqx").is_empty());
        let out = harness.until(|out| !results(out).is_empty());
        assert_eq!(results(&out), [(query_id, false, 1)]);
        assert!(catalogs(&out).is_empty());
    }
    // Typing on: one is out, the newest waits, and the one it replaces is answered as failed.
    assert!(ask_catalog(&mut harness, 7, "inoq").is_empty());
    assert_eq!(
        catalogs(&ask_catalog(&mut harness, 8, "inoqx")),
        [(7, true, 0, 0)]
    );
    let out = harness.addons.tick(harness.now + REQUEST_TIMEOUT);
    assert_eq!(catalogs(&out), [(1, true, 0, 0)]);
    // The waiting one then went out and is still open when the add-on is turned off.
    assert_eq!(
        catalogs(&harness.switch("slowcat", false)),
        [(8, true, 0, 0)]
    );
}

#[test]
fn an_add_on_without_catalog_search_is_never_asked_and_a_crossed_answer_stops_one_with_it() {
    let mut harness = Harness::new("plain", &[("plain", "soundcloud", hello_search)]);
    harness.addons.start(harness.now);
    harness.switch("plain", true);
    harness.until(has_state("plain", AddonState::On));
    assert_eq!(
        catalogs(&ask_catalog(&mut harness, 1, "q")),
        [(1, true, 0, 0)]
    );
    assert!(harness.search(2, "q").is_empty());
    let out = harness.until(|out| !results(out).is_empty());
    assert_eq!(results(&out), [(2, false, 1)]);

    let mut harness = catalog_harness("crosscat", crossed_catalog);
    assert!(harness.search(3, "q").is_empty());
    let out = harness.until(has_state("crosscat", AddonState::Failed));
    assert_eq!(results(&out), [(3, true, 0)]);
}

/// A SoundCloud add-on whose songs carry days. Its `hello` is as strict as the released 0.2.0: a field it does not know ends
/// it. The first song has both days, the second only its upload, the third a day that does not exist and the last none.
fn dated_songs(message: &Value) -> Vec<Value> {
    let track = |n: u32, extra: Value| {
        let mut track = json!({"id": format!("sc-{n}"), "title": format!("Song {n}"), "artist": "Uploader",
            "permalink": format!("https://soundcloud.com/uploader/song-{n}")});
        track
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        track
    };
    let tracks = json!([
        track(
            1,
            json!({"releaseDate": "2003-06-02", "uploadDate": "2007-09-22"})
        ),
        track(2, json!({"uploadDate": "2012-05-23"})),
        track(3, json!({"releaseDate": "2024-02-30"})),
        track(4, json!({}))
    ]);
    let id = &message["id"];
    match message["type"].as_str() {
        Some("hello") => {
            let mut fields: Vec<_> = message.as_object().unwrap().keys().cloned().collect();
            fields.sort();
            assert_eq!(fields, ["banana", "protocol", "type"]);
            vec![json!({"type": "hello", "protocol": 1,
                "capabilities": ["search", "browse", "browseTracks"]})]
        }
        Some("search") => vec![json!({"type": "results", "id": id, "tracks": tracks})],
        Some("artist") => vec![
            json!({"type": "artist", "id": id, "tracks": tracks, "collections": [],
            "artist": {"id": "soundcloud:users:1", "name": "Uploader",
                "permalink": "https://soundcloud.com/uploader"}}),
        ],
        Some("collection") => vec![json!({"type": "collection", "id": id, "tracks": tracks,
            "collection": {"id": "soundcloud:playlists:1", "title": "Night EP", "kind": "ep", "artist": "Uploader",
                "permalink": "https://soundcloud.com/uploader/sets/night-ep"}})],
        Some("artistTracks") => {
            vec![json!({"type": "artistTracks", "id": id, "tracks": tracks})]
        }
        _ => Vec::new(),
    }
}

#[test]
fn songs_reach_the_page_with_their_day_in_a_search_and_on_every_page_that_lists_them() {
    let mut harness = Harness::new("dated", &[("dated", "soundcloud", dated_songs)]);
    harness.addons.start(harness.now);
    harness.switch("dated", true);
    harness.until(has_state("dated", AddonState::On));
    let source = || "soundcloud".to_owned();
    let target = || "https://soundcloud.com/uploader".to_owned();
    harness.search(1, "song");
    harness.request(AddonRequest::Artist {
        query_id: 2,
        source: source(),
        target: target(),
        shelf: false,
    });
    harness.request(AddonRequest::Collection {
        query_id: 3,
        source: source(),
        target: target() + "/sets/night-ep",
        cover_only: false,
    });
    harness.request(AddonRequest::ArtistTracks {
        query_id: 4,
        source: source(),
        target: target(),
        cursor: None,
    });
    let answers = |out: &[Outbound]| {
        let mut found: Vec<_> = out
            .iter()
            .filter_map(|message| match message {
                Outbound::ProviderSearchResults {
                    query_id,
                    tracks,
                    dates,
                    ..
                }
                | Outbound::ProviderArtist {
                    query_id,
                    tracks,
                    dates,
                    ..
                }
                | Outbound::ProviderCollection {
                    query_id,
                    tracks,
                    dates,
                    ..
                }
                | Outbound::ProviderArtistTracks {
                    query_id,
                    tracks,
                    dates,
                    ..
                } => Some((*query_id, tracks.len(), dates.clone())),
                _ => None,
            })
            .collect();
        found.sort_by_key(|(query_id, ..)| *query_id);
        found
    };
    let out = harness.until(|out| answers(out).len() == 4);
    let day = |day: &str, uploaded| {
        Some(banana_addon::ProviderDate {
            day: day.into(),
            uploaded,
        })
    };
    for (query_id, tracks, dates) in answers(&out) {
        assert_eq!(tracks, 4, "a day never costs a song ({query_id})");
        assert_eq!(
            dates,
            [
                day("2003-06-02", false),
                day("2012-05-23", true),
                None,
                None
            ],
            "{query_id}"
        );
    }
}

#[test]
fn a_full_answer_with_the_longest_fields_loses_tracks_from_the_end_until_the_page_can_take_it() {
    let mut harness = Harness::new("longest", &[("longest", "soundcloud", longest)]);
    harness.addons.start(harness.now);
    harness.switch("longest", true);
    harness.until(has_state("longest", AddonState::On));
    assert!(harness.search(3, "q").is_empty());
    let out = harness.until(|out| !results(out).is_empty());
    let message = out
        .iter()
        .find(|message| matches!(message, Outbound::ProviderSearchResults { .. }))
        .unwrap();
    let Outbound::ProviderSearchResults {
        tracks,
        failed: false,
        query_id: 3,
        ..
    } = message
    else {
        panic!("expected results, got {message:?}");
    };
    // Some, not all: the whole answer is too large for one page message.
    assert!(
        (1..banana_addon::MAX_TRACKS).contains(&tracks.len()),
        "{}",
        tracks.len()
    );
    assert!(tracks.iter().all(|track| track.album.is_some()));
    // The first ones, in order.
    for (n, track) in tracks.iter().enumerate() {
        assert!(matches!(
            &track.identity,
            TrackIdentity::SoundCloud(link) if link.as_str() == format!("https://soundcloud.com/uploader/song-{n:02}")
        ));
    }
    let script = banana_ipc::to_ui_script(message).unwrap().unwrap();
    assert!(script.len() > banana_ipc::MAX_FRAME_BYTES / 2);
    // One more track would not have fit.
    let mut more = tracks.clone();
    more.push(tracks[0].clone());
    assert_eq!(
        banana_ipc::encode(&Outbound::ProviderSearchResults {
            source: "soundcloud".into(),
            query_id: 3,
            tracks: more,
            credits: Vec::new(),
            dates: Vec::new(),
            failed: false,
        })
        .unwrap_err(),
        banana_ipc::IpcError::TooLarge
    );
}

#[test]
fn a_second_answer_to_one_request_stops_the_add_on() {
    let mut harness = Harness::new("twice", &[("twice", "soundcloud", twice)]);
    harness.addons.start(harness.now);
    harness.switch("twice", true);
    harness.until(has_state("twice", AddonState::On));
    assert!(harness.search(1, "q").is_empty());
    let out = harness.until(has_state("twice", AddonState::Failed));
    assert_eq!(results(&out), [(1, false, 0)]);
    assert_eq!(
        state_of(&out, "twice"),
        Some((AddonState::Failed, Some("stopped")))
    );
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 0);
}

#[test]
fn one_late_answer_to_a_timed_out_request_is_ignored_and_a_second_one_stops_the_add_on() {
    let mut harness = Harness::new("late", &[("late", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("late", true);
    harness.until(has_state("late", AddonState::On));
    assert!(harness.search(1, "q").is_empty());
    let out = harness.addons.tick(harness.now + REQUEST_TIMEOUT);
    assert_eq!(results(&out), [(1, true, 0)]);

    let run = harness.addons.slots["late"].running.as_ref().unwrap().run;
    let answer = || AddonEvent {
        id: "late".into(),
        run,
        kind: EventKind::Message(Box::new(AddonMessage::Results {
            id: 1,
            tracks: Vec::new(),
        })),
    };
    assert!(harness.addons.event(answer(), harness.now).is_empty());
    let out = harness.addons.event(answer(), harness.now);
    assert_eq!(
        state_of(&out, "late"),
        Some((AddonState::Failed, Some("stopped")))
    );
}

#[test]
fn deleting_an_add_on_folder_stops_it_and_removes_its_sandbox_even_when_it_was_off() {
    let mut harness = Harness::new(
        "uninstall",
        &[
            ("running", "soundcloud", hello_only),
            ("was-on", "spotify", hello_only),
            ("never-on", "deezer", hello_only),
        ],
    );
    harness.addons.start(harness.now);
    harness.switch("running", true);
    harness.until(has_state("running", AddonState::On));
    harness.switch("was-on", true);
    harness.until(has_state("was-on", AddonState::On));
    harness.switch("was-on", false);

    for id in ["running", "was-on", "never-on"] {
        std::fs::remove_dir_all(harness.folder(id)).unwrap();
    }
    let out = harness.request(AddonRequest::Refresh);
    // Nothing is installed any more, so only the official cards are left.
    let left: Vec<_> = list(&out).unwrap().iter().map(|view| view.state).collect();
    assert_eq!(left, [AddonState::Available; 3]);
    // Each sandbox goes once its own process has ended, in either order.
    harness.settled();
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 0);
    let mut removed = harness.spy.removed.lock().unwrap().clone();
    removed.sort();
    assert_eq!(removed, ["running", "was-on"]);
    assert_eq!(harness.store.saved().unwrap(), json!({"enabled": {}}));
    // Nothing left to remove the next time.
    harness.request(AddonRequest::Refresh);
    assert_eq!(harness.spy.removed.lock().unwrap().len(), 2);
}

#[test]
fn an_add_on_that_is_on_but_can_no_longer_be_read_can_still_be_switched_off() {
    let mut harness = Harness::new("broken-on", &[("soundcloud-web", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("soundcloud-web", true);
    harness.until(has_state("soundcloud-web", AddonState::On));
    harness.addons.shutdown();
    std::fs::write(
        harness.folder("soundcloud-web").join(MANIFEST_FILE),
        b"not json",
    )
    .unwrap();

    let enabled = |out: &[Outbound]| list(out).unwrap()[0].enabled;
    let out = harness.request(AddonRequest::Refresh);
    assert_eq!(
        state_of(&out, "soundcloud-web").map(|(state, _)| state),
        Some(AddonState::Invalid)
    );
    assert!(enabled(&out));
    let out = harness.switch("soundcloud-web", false);
    assert!(!enabled(&out));
    // Off, and still remembered as having a sandbox to remove with its folder.
    assert_eq!(
        harness.store.saved().unwrap(),
        json!({"enabled": {}, "sandboxed": ["soundcloud-web"]})
    );
}

#[test]
fn an_add_on_that_was_on_starts_with_banana_and_a_changed_one_does_not() {
    let mut harness = Harness::new("restart", &[("soundcloud-web", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("soundcloud-web", true);
    harness.until(has_state("soundcloud-web", AddonState::On));
    let saved = harness.store.read().unwrap().unwrap();
    harness.addons.shutdown();

    // The next start, same file: it starts by itself.
    let mut again = Harness::new("restart2", &[("soundcloud-web", "soundcloud", hello_only)]);
    again.store.write_atomic(&saved).unwrap();
    let out = again.addons.start(again.now);
    assert_eq!(
        state_of(&out, "soundcloud-web"),
        Some((AddonState::Starting, None))
    );
    again.until(has_state("soundcloud-web", AddonState::On));
    again.addons.shutdown();

    // The executable changed since the user agreed: it stays off until turned on again.
    let mut changed = Harness::new("restart3", &[("soundcloud-web", "soundcloud", hello_only)]);
    changed.store.write_atomic(&saved).unwrap();
    std::fs::write(
        changed.folder("soundcloud-web").join("bin/addon.exe"),
        b"another build",
    )
    .unwrap();
    let out = changed.addons.start(changed.now);
    assert_eq!(
        state_of(&out, "soundcloud-web"),
        Some((AddonState::Changed, None))
    );
    assert_eq!(changed.spy.launches.load(Ordering::SeqCst), 0);
    let out = changed.switch("soundcloud-web", true);
    assert_eq!(
        state_of(&out, "soundcloud-web"),
        Some((AddonState::Starting, None))
    );
}

#[test]
fn a_deleted_add_on_is_dropped_from_the_saved_choices_on_start() {
    let mut harness = Harness::new("deleted", &[]);
    harness
        .store
        .write_atomic(br#"{"enabled":{"gone":"0000000000000000000000000000000000000000000000000000000000000000"}}"#)
        .unwrap();
    // The list was never shown and stays empty, so nothing is sent; the file is cleaned.
    assert!(harness.addons.start(harness.now).is_empty());
    assert_eq!(harness.store.saved().unwrap(), json!({"enabled": {}}));
}

#[test]
fn a_bad_handshake_or_a_silent_add_on_fails_with_did_not_start() {
    let mut harness = Harness::new(
        "hello",
        &[
            ("greedy", "soundcloud", greedy),
            ("silent", "spotify", silent),
        ],
    );
    harness.addons.start(harness.now);
    harness.switch("greedy", true);
    let out = harness.until(has_state("greedy", AddonState::Failed));
    assert_eq!(
        state_of(&out, "greedy"),
        Some((AddonState::Failed, Some("didNotStart")))
    );

    harness.now = Instant::now() + Duration::from_secs(1);
    harness.switch("silent", true);
    let out = harness
        .addons
        .tick(harness.now + HELLO_TIMEOUT - Duration::from_millis(1));
    assert!(state_of(&out, "silent").is_none());
    let out = harness.addons.tick(harness.now + HELLO_TIMEOUT);
    assert_eq!(
        state_of(&out, "silent"),
        Some((AddonState::Failed, Some("didNotStart")))
    );
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 0);
}

#[test]
fn a_slow_first_start_is_timed_from_the_launch_and_tried_twice_more() {
    let mut harness = Harness::new("slow-start", &[("silent", "spotify", silent)]);
    harness.addons.start(harness.now);
    // The time given is from before the launch; the add-on still gets all of its own.
    let before_launch = harness.now.checked_sub(Duration::from_secs(60)).unwrap();
    harness.now = before_launch;
    harness.switch("silent", true);
    harness.addons.tick(before_launch + HELLO_TIMEOUT);
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);

    let launches = |harness: &Harness| harness.spy.launches.load(Ordering::SeqCst);
    let mut at = Instant::now() + HELLO_TIMEOUT;
    for (tried, pause) in RESTART_PAUSES.into_iter().enumerate() {
        harness.addons.tick(at);
        assert_eq!(launches(&harness), tried + 1);
        at += pause;
        harness.addons.tick(at);
        assert_eq!(launches(&harness), tried + 2);
        at += HELLO_TIMEOUT;
    }
    let out = harness.addons.tick(at);
    assert_eq!(
        state_of(&out, "silent"),
        Some((AddonState::Failed, Some("didNotStart")))
    );
    harness.addons.tick(at + RESTART_FORGET);
    assert_eq!(launches(&harness), 3);
}

#[test]
fn an_answer_to_a_request_never_sent_stops_the_add_on_and_fails_its_requests() {
    let mut harness = Harness::new("liar", &[("liar", "soundcloud", liar)]);
    harness.addons.start(harness.now);
    harness.switch("liar", true);
    let out = harness.until(has_state("liar", AddonState::Failed));
    assert_eq!(
        state_of(&out, "liar"),
        Some((AddonState::Failed, Some("stopped")))
    );
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 0);
    // No automatic restart.
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
}

#[test]
fn requests_time_out_and_one_search_is_out_at_once_with_the_newest_waiting() {
    let mut harness = Harness::new("busy", &[("busy", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("busy", true);
    harness.until(has_state("busy", AddonState::On));
    assert!(harness.search(1, "i").is_empty());
    // Typing on: the add-on answers in turn, so later searches wait instead of queueing behind each other in it.
    assert!(harness.search(2, "in").is_empty());
    // A newer search replaces the one that was waiting; the replaced one is answered as failed.
    assert_eq!(results(&harness.search(3, "ino")), [(2, true, 0)]);
    assert_eq!(results(&harness.search(4, "inoqx")), [(3, true, 0)]);

    let out = harness.addons.tick(harness.now + REQUEST_TIMEOUT);
    assert_eq!(results(&out), [(1, true, 0)]);
    // The waiting search went out once the first was answered, and times out in its own time.
    let later = harness.now + REQUEST_TIMEOUT + REQUEST_TIMEOUT;
    assert_eq!(results(&harness.addons.tick(later)), [(4, true, 0)]);
}

/// The queries `searches_in_turn` was sent, in order. Only `a_search_answer_sends_the_newest_waiting_search_at_once`
/// uses it.
static IN_TURN_QUERIES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Answers each search like `hello_search` and notes its query.
fn searches_in_turn(message: &Value) -> Vec<Value> {
    if message["type"] == "search" {
        IN_TURN_QUERIES
            .lock()
            .unwrap()
            .push(message["query"].as_str().unwrap_or_default().to_owned());
    }
    hello_search(message)
}

/// Can search and browse, and never answers either.
fn search_browse_silent(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => {
            vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search", "browse"]})]
        }
        _ => Vec::new(),
    }
}

#[test]
fn a_search_answer_sends_the_newest_waiting_search_at_once() {
    let mut harness = Harness::new("turns", &[("turns", "soundcloud", searches_in_turn)]);
    harness.addons.start(harness.now);
    harness.switch("turns", true);
    harness.until(has_state("turns", AddonState::On));
    assert!(harness.search(1, "ino").is_empty());
    assert!(harness.search(2, "inoq").is_empty());
    assert_eq!(results(&harness.search(3, "inoqx")), [(2, true, 0)]);
    // The add-on answers the first search; the newest one goes out and is answered too, without a timeout.
    let out = harness.until(|out| results(out).len() >= 2);
    assert_eq!(results(&out), [(1, false, 1), (3, false, 1)]);
    assert_eq!(
        IN_TURN_QUERIES.lock().unwrap().as_slice(),
        ["ino", "inoqx"],
        "the replaced search never reached the add-on"
    );
}

#[test]
fn browse_requests_share_the_four_places_with_the_one_search() {
    let mut harness = Harness::new("full", &[("full", "soundcloud", search_browse_silent)]);
    harness.addons.start(harness.now);
    harness.switch("full", true);
    harness.until(has_state("full", AddonState::On));
    assert!(harness.search(1, "q").is_empty());
    for query_id in 2..=4 {
        assert!(
            harness
                .request(AddonRequest::Artist {
                    query_id,
                    source: "soundcloud".into(),
                    target: format!("https://soundcloud.com/a{query_id}"),
                    shelf: false,
                })
                .is_empty()
        );
    }
    // Four are out: a fifth browse request fails at once.
    let out = harness.request(AddonRequest::Artist {
        query_id: 5,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/a5".into(),
        shelf: false,
    });
    assert!(out.iter().any(|m| matches!(
        m,
        Outbound::ProviderArtist {
            query_id: 5,
            failed: true,
            ..
        }
    )));
}

#[test]
fn two_add_ons_for_one_source_take_turns_and_turning_off_stops_the_process() {
    let mut harness = Harness::new(
        "taken",
        &[
            ("first", "soundcloud", hello_only),
            ("second", "soundcloud", hello_only),
        ],
    );
    harness.addons.start(harness.now);
    harness.switch("first", true);
    harness.until(has_state("first", AddonState::On));
    let out = harness.switch("second", true);
    assert_eq!(
        state_of(&out, "second"),
        Some((AddonState::Failed, Some("sourceTaken")))
    );
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);

    let out = harness.switch("first", false);
    assert_eq!(state_of(&out, "first"), Some((AddonState::Off, None)));
    assert_eq!(state_of(&out, "second"), Some((AddonState::Starting, None)));
    assert!(
        harness.store.saved().unwrap()["enabled"]
            .get("first")
            .is_none()
    );
    let give_up = Instant::now() + Duration::from_secs(5);
    while harness.spy.live.load(Ordering::SeqCst) != 1 {
        assert!(
            Instant::now() < give_up,
            "the turned-off add-on kept running"
        );
        thread::sleep(Duration::from_millis(10));
    }
    harness.until(has_state("second", AddonState::On));
}

/// A proxy reaches the add-on only as Banana hands it over, never from Banana's own environment.
#[cfg(windows)]
#[test]
fn an_add_on_hears_of_a_proxy_only_as_banana_passes_it() {
    use super::launch::environment;
    let names = |proxy| {
        environment("C:\\Windows".into(), Path::new("C:\\data"), proxy)
            .into_iter()
            .map(|(name, _)| name.to_string_lossy().to_ascii_uppercase())
            .collect::<Vec<_>>()
    };
    let none = names(None);
    assert!(!none.iter().any(|name| name.contains("PROXY")), "{none:?}");
    let passed = environment(
        "C:\\Windows".into(),
        Path::new("C:\\data"),
        Some(banana_api::AddonProxy {
            https_proxy: "http://proxy.corp:8080".into(),
        }),
    );
    let proxies: Vec<_> = passed
        .iter()
        .filter(|(name, _)| name.to_string_lossy().contains("PROXY"))
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();
    assert_eq!(
        proxies,
        [(
            "HTTPS_PROXY".to_owned(),
            "http://proxy.corp:8080".to_owned()
        )]
    );
}

/// The real launcher, with a copy of `cmd.exe` standing in for an add-on: it runs in its container, sees only the
/// environment Banana gives it, and can write its own folder.
#[cfg(windows)]
#[test]
fn the_sandbox_launcher_gives_the_add_on_its_container_and_a_clean_environment() {
    use super::launch::{SandboxLauncher, container_name};
    let scratch = Scratch::new("launch");
    let id = format!("launch-test-{}", std::process::id());
    scratch.addon(&id, "soundcloud");
    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    std::fs::copy(
        system.join("cmd.exe"),
        scratch.0.join(&id).join("bin/addon.exe"),
    )
    .unwrap();
    let found = discover(&scratch.0)
        .into_iter()
        .find(|one| one.id == id)
        .unwrap();
    let exe = executable_path(&found.folder, found.manifest.as_ref().unwrap()).unwrap();

    let mut launched = SandboxLauncher::default()
        .launch(&found, &exe)
        .expect("launch");
    launched
        .stdin
        .write_all(
            b"echo [%BANANA_ADDON_PROTOCOL%] [%BANANA_ADDON_FEATURES%] [%USERNAME%] [%BANANA_ADDON_DATA%] [%TEMP%] [%LOCALAPPDATA%]\r\n\
              echo written> \"%BANANA_ADDON_DATA%\\probe.txt\"\r\n\
              type \"%BANANA_ADDON_DATA%\\probe.txt\"\r\nexit\r\n",
        )
        .unwrap();
    drop(launched.stdin);
    let mut out = String::new();
    launched.stdout.read_to_string(&mut out).unwrap();
    let give_up = Instant::now() + Duration::from_secs(5);
    while !launched.process.exited() {
        assert!(Instant::now() < give_up, "the stand-in did not exit");
        thread::sleep(Duration::from_millis(10));
    }
    drop(launched.process);
    let _ = banana_win32::sandbox::delete_sandbox(&container_name(&id));

    assert!(
        out.contains("[1] [artists releaseDate trackDates appearsOn playbackReason artistBanner outputReason isrc]"),
        "{out}"
    );
    // Nothing of Banana's own environment is passed on.
    assert!(out.contains("[%USERNAME%]"), "{out}");
    assert!(out.contains("Packages"), "{out}");
    assert!(out.contains("written"), "{out}");
}

/// How long the core thread may be kept by one request. The waits it must not make are a second long.
const BRIEF: Duration = Duration::from_millis(500);

#[test]
fn an_add_on_that_does_not_end_holds_up_nothing_while_it_is_uninstalled() {
    let mut harness = Harness::new(
        "stubborn",
        &[
            ("a", "soundcloud", hello_search),
            ("b", "spotify", hello_only),
        ],
    );
    harness.addons.start(harness.now);
    harness.switch("a", true);
    harness.until(has_state("a", AddonState::On));
    harness.switch("b", true);
    harness.until(has_state("b", AddonState::On));
    harness.switch("a", false);
    harness.settled();
    harness.spy.stubborn.store(true, Ordering::SeqCst);

    let started = Instant::now();
    harness.request(AddonRequest::Uninstall { id: "b".into() });
    assert!(started.elapsed() < BRIEF, "{:?}", started.elapsed());
    // Its files stay until the process is gone, and nothing starts it again meanwhile.
    assert!(harness.folder("b").exists());
    let launches = harness.spy.launches.load(Ordering::SeqCst);
    harness.switch("b", true);
    harness.request(AddonRequest::Uninstall { id: "b".into() });
    harness.request(AddonRequest::Refresh);
    assert!(harness.folder("b").exists());
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), launches);

    let out = harness.settled();
    assert_eq!(state_of(&out, "b"), None);
    assert!(!harness.folder("b").exists());
    assert_eq!(*harness.spy.removed.lock().unwrap(), ["b"]);
}

#[test]
fn an_add_on_can_be_turned_on_again_or_uninstalled_while_its_process_still_ends() {
    let mut harness = Harness::new("off-and-on", &[("a", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("a", true);
    harness.until(has_state("a", AddonState::On));
    harness.spy.stubborn.store(true, Ordering::SeqCst);

    harness.switch("a", false);
    harness.switch("a", true);
    assert_eq!(
        harness.spy.launches.load(Ordering::SeqCst),
        1,
        "not beside the old one"
    );
    harness.until(has_state("a", AddonState::On));
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 2);

    harness.switch("a", false);
    let started = Instant::now();
    harness.request(AddonRequest::Uninstall { id: "a".into() });
    assert!(started.elapsed() < BRIEF, "{:?}", started.elapsed());
    harness.settled();
    assert!(!harness.folder("a").exists());
    assert_eq!(*harness.spy.removed.lock().unwrap(), ["a"]);
}

#[test]
fn a_sandbox_that_is_in_use_stays_on_the_saved_list_until_it_can_be_removed() {
    let mut harness = Harness::new("sandbox-in-use", &[("a", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("a", true);
    harness.until(has_state("a", AddonState::On));
    harness.spy.sandbox_in_use.store(true, Ordering::SeqCst);
    harness.uninstall("a");
    assert!(!harness.folder("a").exists());
    // The choice is gone, and what is left to do is on disk for the next run.
    assert_eq!(
        harness.store.saved().unwrap(),
        json!({"enabled": {}, "sandboxed": ["a"]})
    );
    harness.request(AddonRequest::Refresh);
    assert!(harness.spy.removed.lock().unwrap().is_empty());

    harness.spy.sandbox_in_use.store(false, Ordering::SeqCst);
    harness.request(AddonRequest::Refresh);
    assert_eq!(*harness.spy.removed.lock().unwrap(), ["a"]);
    assert_eq!(harness.store.saved().unwrap(), json!({"enabled": {}}));
    harness.request(AddonRequest::Refresh);
    assert_eq!(harness.spy.removed.lock().unwrap().len(), 1, "once");
}

#[test]
fn an_uninstall_that_cannot_move_the_folder_says_so_and_can_be_tried_again() {
    let mut harness = Harness::new("uninstall-in-use", &[("a", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    let open = std::fs::File::open(harness.folder("a").join("bin").join("addon.exe")).unwrap();
    let out = harness.uninstall("a");
    assert_eq!(
        state_of(&out, "a"),
        Some((AddonState::Off, Some("notRemoved")))
    );
    drop(open);
    let out = harness.uninstall("a");
    assert_eq!(state_of(&out, "a"), None);
    assert!(!harness.folder("a").exists());
}

#[test]
fn an_uninstall_that_cannot_move_the_folder_keeps_the_add_on_from_banana() {
    let mut harness = Harness::new(
        "uninstall-in-use-release",
        &[(SPOTIFY_ADDON, "spotify", hello_only)],
    );
    harness.addons.start(harness.now);
    harness.record_release(SPOTIFY_ADDON);
    let unverified = |out: &[Outbound]| {
        list(out)
            .and_then(|views| views.iter().find(|view| view.id == SPOTIFY_ADDON))
            .map(|view| view.unverified)
    };
    let open =
        std::fs::File::open(harness.folder(SPOTIFY_ADDON).join("bin").join("addon.exe")).unwrap();
    let out = harness.uninstall(SPOTIFY_ADDON);
    assert_eq!(
        state_of(&out, SPOTIFY_ADDON),
        Some((AddonState::Off, Some("notRemoved")))
    );
    assert_eq!(unverified(&out), Some(false));
    drop(open);
    let out = harness.uninstall(SPOTIFY_ADDON);
    // Listed again as one that can be installed.
    assert_eq!(
        state_of(&out, SPOTIFY_ADDON),
        Some((AddonState::Available, None))
    );
    assert!(!harness.folder(SPOTIFY_ADDON).exists());
    // Once the folder is gone, so is the record.
    assert!(!harness.addons.enabled.forget_verified(SPOTIFY_ADDON));
}

#[test]
fn quitting_during_an_uninstall_finishes_it() {
    let mut harness = Harness::new("quit-uninstall", &[("a", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("a", true);
    harness.until(has_state("a", AddonState::On));
    harness.spy.stubborn.store(true, Ordering::SeqCst);
    harness.request(AddonRequest::Uninstall { id: "a".into() });
    let started = Instant::now();
    harness.addons.shutdown();
    assert!(started.elapsed() <= SHUTDOWN_WAIT + BRIEF);
    assert!(!harness.folder("a").exists());
    assert_eq!(*harness.spy.removed.lock().unwrap(), ["a"]);
}

#[test]
fn the_longest_allowed_texts_of_every_add_on_fit_one_page_message() {
    let ids: Vec<String> = (0..banana_addon::MAX_ADDONS)
        .map(|n| format!("{n:040}"))
        .collect();
    let scratch = Scratch::new("long-texts");
    for id in &ids {
        scratch.addon(id, "soundcloud");
        let path = scratch.0.join(id).join(MANIFEST_FILE);
        let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        manifest["name"] = json!("\u{65e5}".repeat(60));
        manifest["description"] = json!("\u{65e5}".repeat(300));
        manifest["disclaimer"] = json!("\u{65e5}".repeat(600));
        manifest["homepage"] = json!(format!("https://{}", "a".repeat(192)));
        std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    }
    let sink: EventSink = Arc::new(|_| true);
    let mut addons = Addons::with_store(
        scratch.0.clone(),
        Box::new(SharedStore::default()),
        Box::new(FakeLauncher {
            behaviors: HashMap::new(),
            spy: Arc::default(),
        }),
        sink,
    );
    let out = addons.start(Instant::now());
    let shown = list(&out).unwrap();
    assert_eq!(
        shown
            .iter()
            .filter(|view| view.disclaimer.as_deref() == Some("\u{65e5}".repeat(600).as_str()))
            .count(),
        banana_addon::MAX_ADDONS
    );
    for message in &out {
        assert!(banana_ipc::encode(message).is_ok());
    }
}

#[test]
fn shutdown_ends_every_add_on_within_the_wait() {
    let mut harness = Harness::new(
        "quit",
        &[("a", "soundcloud", hello_only), ("b", "spotify", silent)],
    );
    harness.addons.start(harness.now);
    harness.switch("a", true);
    harness.switch("b", true);
    harness.until(has_state("a", AddonState::On));
    let started = Instant::now();
    harness.addons.shutdown();
    assert!(started.elapsed() <= SHUTDOWN_WAIT + Duration::from_millis(500));
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 0);
}

#[path = "install_tests.rs"]
mod install_tests;
#[path = "signin_window_tests.rs"]
mod signin_window_tests;

#[path = "browse_tests.rs"]
mod browse_tests;

#[path = "library_tests.rs"]
mod library_tests;

#[path = "lookup_tests.rs"]
mod lookup_tests;

fn with_account(message: &Value, account: impl FnOnce(u64) -> Value) -> Vec<Value> {
    let answer = match message["type"].as_str() {
        Some("hello") => {
            json!({"type": "hello", "protocol": 1, "capabilities": ["search", "account"]})
        }
        Some("account") => account(message["id"].as_u64().unwrap()),
        _ => return Vec::new(),
    };
    vec![answer]
}

const PAIR_URL: &str = "https://accounts.spotify.com/pair?code=ABCD";

fn waiting_answer(id: u64) -> Value {
    json!({"type": "account", "id": id, "signedIn": false, "authUrl": PAIR_URL, "userCode": "ABCD-1234"})
}

/// Signed out at first; a sign-in gives a link, and the next question finds the user signed in.
fn signs_in(message: &Value) -> Vec<Value> {
    let action = message["action"].as_str().unwrap_or_default().to_owned();
    with_account(message, |id| match action.as_str() {
        "signIn" => waiting_answer(id),
        "status" if id > 1 => {
            json!({"type": "account", "id": id, "signedIn": true, "display": "Nate"})
        }
        _ => json!({"type": "account", "id": id, "signedIn": false, "needs": "premium"}),
    })
}

/// The user never finishes signing in.
fn never_finishes(message: &Value) -> Vec<Value> {
    let action = message["action"].as_str().unwrap_or_default().to_owned();
    with_account(message, |id| match action.as_str() {
        "signIn" => waiting_answer(id),
        "status" if id > 1 => waiting_answer(id),
        _ => json!({"type": "account", "id": id, "signedIn": false}),
    })
}

fn refuses_sign_in(message: &Value) -> Vec<Value> {
    let action = message["action"].as_str().unwrap_or_default().to_owned();
    with_account(message, |id| match action.as_str() {
        "signIn" => json!({"type": "error", "id": id, "code": "offline"}),
        _ => json!({"type": "account", "id": id, "signedIn": false}),
    })
}

/// Answers an account question with search results.
fn crossed(message: &Value) -> Vec<Value> {
    with_account(
        message,
        |id| json!({"type": "results", "id": id, "tracks": []}),
    )
}

fn account_of<'a>(out: &'a [Outbound], id: &str) -> Option<&'a AccountView> {
    list(out)?
        .iter()
        .find(|view| view.id == id)?
        .account
        .as_ref()
}

/// An add-on whose manifest allows `account` but whose `hello` leaves it out, as the official SoundCloud add-on does unless
/// Banana offers its sign-in window.
#[test]
fn a_running_add_on_shows_its_hello_capabilities_not_the_manifest_ones() {
    let mut harness = Harness::new(
        "hello-caps",
        &[("soundcloud-web", "soundcloud", hello_search)],
    );
    let out = harness.addons.start(harness.now);
    // Off, the page gets the manifest's list, and no account.
    let view = list(&out)
        .unwrap()
        .iter()
        .find(|v| v.id == "soundcloud-web")
        .unwrap();
    assert!(view.capabilities.contains(&Capability::Account));
    assert!(view.account.is_none());

    harness.switch("soundcloud-web", true);
    let out = harness.until(has_state("soundcloud-web", AddonState::On));
    let view = list(&out)
        .unwrap()
        .iter()
        .find(|v| v.id == "soundcloud-web")
        .unwrap();
    // On, it gets what the add-on said. Without `account` there is no account to wait for.
    assert_eq!(view.capabilities, [Capability::Search]);
    assert!(view.account.is_none());

    // Turned off again, the manifest's list is back and the account stays out.
    let out = harness.switch("soundcloud-web", false);
    let view = list(&out)
        .unwrap()
        .iter()
        .find(|v| v.id == "soundcloud-web")
        .unwrap();
    assert!(view.capabilities.contains(&Capability::Account));
    assert!(view.account.is_none());
}

fn has_account(state: AccountState) -> impl FnMut(&[Outbound]) -> bool {
    move |out| account_of(out, "soundcloud-web").is_some_and(|account| account.state == state)
}

/// Turns the add-on on and waits for its first account answer.
fn signed_out(tag: &str, behavior: Behavior) -> (Harness, Vec<Outbound>) {
    let mut harness = Harness::new(tag, &[("soundcloud-web", "soundcloud", behavior)]);
    harness.addons.start(harness.now);
    harness.switch("soundcloud-web", true);
    let out = harness.until(has_account(AccountState::SignedOut));
    (harness, out)
}

fn ask(harness: &mut Harness, sign_in: bool) -> Vec<Outbound> {
    harness.request(AddonRequest::Account {
        id: "soundcloud-web".into(),
        sign_in,
    })
}

fn open_link(harness: &mut Harness) -> Option<String> {
    assert!(
        harness
            .request(AddonRequest::OpenSignIn {
                id: "soundcloud-web".into(),
                auto: false,
            })
            .is_empty()
    );
    harness.addons.take_sign_in_link()
}

#[test]
fn a_sign_in_shows_its_link_opens_it_only_when_asked_and_is_followed_until_signed_in() {
    let (mut harness, out) = signed_out("sign-in", signs_in);
    assert_eq!(
        account_of(&out, "soundcloud-web").unwrap().needs,
        Some("premium")
    );
    assert_eq!(open_link(&mut harness), None);

    ask(&mut harness, true);
    let out = harness.until(has_account(AccountState::SigningIn));
    let account = account_of(&out, "soundcloud-web").unwrap();
    assert_eq!(account.url.as_deref(), Some(PAIR_URL));
    assert_eq!(account.code.as_deref(), Some("ABCD-1234"));
    // The link waits for the user's click and is taken once.
    assert_eq!(harness.addons.take_sign_in_link(), None);
    assert_eq!(open_link(&mut harness).as_deref(), Some(PAIR_URL));
    assert_eq!(harness.addons.take_sign_in_link(), None);

    // Nothing is asked before the poll is due.
    harness.addons.tick(harness.now);
    harness.addons.tick(harness.now + SIGN_IN_POLL);
    let out = harness.until(has_account(AccountState::SignedIn));
    let account = account_of(&out, "soundcloud-web").unwrap();
    assert_eq!(
        account.display.as_ref().map(PlainText::as_str),
        Some("Nate")
    );
    assert_eq!((account.url.as_ref(), account.problem), (None, None));
    assert_eq!(open_link(&mut harness), None);
}

#[test]
fn covers_still_on_their_way_end_when_the_add_on_goes_off() {
    let mut harness = Harness::new("covers-stop", &[("covers", "soundcloud", with_browse_art)]);
    let art = Arc::new(crate::art::MemoryArt::default());
    let (go, gate) = mpsc::channel::<()>();
    let (began, begun) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::clone(&art),
        Arc::new(move |url| {
            // Every download waits for the test.
            let _ = began.send(());
            let _ = gate.lock().unwrap().recv();
            Ok(picture(url))
        }),
    ));
    harness.addons.start(harness.now);
    harness.switch("covers", true);
    harness.until(has_state("covers", AddonState::On));
    harness.addons.tick(harness.now);
    // The five pictures of the page: four download at once, and one waits.
    harness.request(AddonRequest::Artist {
        query_id: 7,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader".into(),
        shelf: false,
    });
    harness.until(|out| {
        let answered = |message: &Outbound| matches!(message, Outbound::ProviderArtist { .. });
        out.iter().any(answered)
    });
    for _ in 0..4 {
        begun.recv_timeout(Duration::from_secs(10)).unwrap();
    }
    harness.switch("covers", false);
    harness.addons.tick(harness.now);
    drop(go);
    // The senders are gone once every thread has ended: none began the fifth.
    harness.addons.covers = None;
    let more = begun.recv_timeout(Duration::from_secs(10));
    assert_eq!(more, Err(mpsc::RecvTimeoutError::Disconnected));
    assert!(art.is_empty());
}

/// The covers of an add-on that is off, uninstalled or signed out are not downloaded again (PRIVACY.md).
#[test]
fn an_add_on_that_goes_or_signs_out_lets_go_of_its_resting_covers() {
    let (mut harness, _) = signed_out("covers-go", signs_in);
    let art = Arc::new(crate::art::MemoryArt::default());
    let never = |_: &str| Err(banana_api::ApiError::Offline);
    harness.addons.covers = Some(Covers::with_fetch(Arc::clone(&art), Arc::new(never)));
    let rested = |name: &str| {
        let source = format!("https://i1.sndcdn.com/{name}.jpg");
        let kind = crate::art::ArtKind::Jpeg;
        let path = art.insert_from("soundcloud", &source, kind, vec![1]);
        art.rest(Instant::now() + crate::art::ART_REST_AFTER * 2);
        assert!(art.holds(&path) && !art.has_bytes(&path));
        path
    };
    // Signed out all along, as most listeners are: its covers rest and come back.
    let before = rested("before");
    harness.addons.tick(harness.now);
    assert!(art.holds(&before));

    ask(&mut harness, true);
    harness.until(has_account(AccountState::SigningIn));
    harness.addons.tick(harness.now + SIGN_IN_POLL);
    harness.until(has_account(AccountState::SignedIn));
    harness.addons.tick(harness.now);
    assert!(art.holds(&before));
    ask(&mut harness, false);
    harness.until(has_account(AccountState::SignedOut));
    harness.addons.tick(harness.now);
    assert!(!art.holds(&before));

    let off = rested("off");
    harness.switch("soundcloud-web", false);
    harness.addons.tick(harness.now);
    assert!(!art.holds(&off));
    harness.settled();

    harness.switch("soundcloud-web", true);
    harness.until(has_state("soundcloud-web", AddonState::On));
    harness.addons.tick(harness.now);
    let removed = rested("removed");
    harness.uninstall("soundcloud-web");
    harness.addons.tick(harness.now);
    assert!(!art.holds(&removed));
}

#[test]
fn a_sign_in_nobody_finishes_is_given_up_and_can_be_cancelled() {
    let (mut harness, _) = signed_out("sign-in-late", never_finishes);
    ask(&mut harness, true);
    harness.until(has_account(AccountState::SigningIn));

    let out = ask(&mut harness, false);
    let account = account_of(&out, "soundcloud-web").unwrap();
    assert_eq!(
        (account.state, account.url.as_ref(), account.problem),
        (AccountState::SignedOut, None, None)
    );

    // A second try, once the sign-out is answered, left alone until it runs out.
    while let Ok(event) = harness.events.recv_timeout(Duration::from_millis(300)) {
        harness.addons.event(event, harness.now);
    }
    ask(&mut harness, true);
    harness.until(has_account(AccountState::SigningIn));
    let out = harness.addons.tick(harness.now + SIGN_IN_TIMEOUT);
    let account = account_of(&out, "soundcloud-web").unwrap();
    assert_eq!(account.state, AccountState::SignedOut);
    assert_eq!(account.url, None);
    assert_eq!(account.problem, Some("signInFailed"));
}

#[test]
fn a_refused_sign_in_says_so() {
    let (mut harness, _) = signed_out("sign-in-refused", refuses_sign_in);
    ask(&mut harness, true);
    let out = harness.until(|out| {
        account_of(out, "soundcloud-web").is_some_and(|account| account.problem.is_some())
    });
    let account = account_of(&out, "soundcloud-web").unwrap();
    assert_eq!(
        (account.state, account.problem),
        (AccountState::SignedOut, Some("signInFailed"))
    );
}

fn spotify_signed_out(tag: &str, behavior: Behavior) -> (Harness, Vec<Outbound>) {
    spotify_signed_out_as(tag, behavior, true)
}

/// `release` records the folder as the signed release Banana installed; false leaves it a folder copied in by hand.
fn spotify_signed_out_as(tag: &str, behavior: Behavior, release: bool) -> (Harness, Vec<Outbound>) {
    let mut harness = Harness::new(tag, &[(SPOTIFY_ADDON, "spotify", behavior)]);
    harness.addons.start(harness.now);
    if release {
        harness.record_release(SPOTIFY_ADDON);
    }
    harness.switch(SPOTIFY_ADDON, true);
    let out = harness.until(|out| {
        account_of(out, SPOTIFY_ADDON)
            .is_some_and(|account| account.state == AccountState::SignedOut)
    });
    (harness, out)
}

fn ask_spotify(harness: &mut Harness, sign_in: bool) -> Vec<Outbound> {
    harness.request(AddonRequest::Account {
        id: SPOTIFY_ADDON.into(),
        sign_in,
    })
}

#[test]
fn the_spotify_sign_in_window_opens_for_the_official_addon_only_and_its_close_cancels() {
    let (mut harness, _) = spotify_signed_out("spotify-window", never_finishes);
    assert_eq!(harness.addons.sign_in_window(), None);
    ask_spotify(&mut harness, true);
    harness.until(|out| {
        account_of(out, SPOTIFY_ADDON)
            .is_some_and(|account| account.state == AccountState::SigningIn)
    });
    assert_eq!(
        harness.addons.sign_in_window(),
        Some((PAIR_URL.to_owned(), Some("ABCD-1234".to_owned())))
    );
    // Closing Banana's sign-in window cancels the waiting sign-in and drops its address and code.
    let out = harness.addons.cancel_sign_in_window(harness.now);
    let account = account_of(&out, SPOTIFY_ADDON).unwrap();
    assert_eq!(
        (
            account.state,
            account.url.as_ref(),
            account.code.as_ref(),
            account.problem
        ),
        (AccountState::SignedOut, None, None, None)
    );
    assert_eq!(harness.addons.sign_in_window(), None);

    // Any other add-on keeps the browser link flow and never asks Banana for its own window.
    let (mut other, _) = signed_out("not-spotify-window", never_finishes);
    ask(&mut other, true);
    other.until(has_account(AccountState::SigningIn));
    assert_eq!(other.addons.sign_in_window(), None);
    assert!(other.addons.cancel_sign_in_window(other.now).is_empty());
    let out = other.request(AddonRequest::Refresh);
    assert_eq!(
        account_of(&out, "soundcloud-web").unwrap().state,
        AccountState::SigningIn,
        "the other add-on's waiting sign-in is untouched"
    );
}

/// Anyone can hand out a folder with the official id. Banana's own Spotify window would lend it the look of the real
/// add-on and show Spotify's approval page with a code from unknown files.
#[test]
fn a_hand_copied_spotify_folder_says_so_before_it_is_on_and_never_opens_the_window() {
    let unverified = |out: &[Outbound]| {
        list(out)
            .unwrap()
            .iter()
            .find(|view| view.id == SPOTIFY_ADDON)
            .unwrap()
            .unverified
    };
    let (mut copied, out) = spotify_signed_out_as("spotify-copied", never_finishes, false);
    assert!(unverified(&out));
    ask_spotify(&mut copied, true);
    let out = copied.until(|out| {
        account_of(out, SPOTIFY_ADDON)
            .is_some_and(|account| account.state == AccountState::SigningIn)
    });
    assert_eq!(copied.addons.sign_in_window(), None);
    assert!(copied.addons.cancel_sign_in_window(copied.now).is_empty());
    // The page has the link to show, and the browser opens it only for the user's click.
    assert_eq!(
        account_of(&out, SPOTIFY_ADDON).unwrap().url.as_deref(),
        Some(PAIR_URL)
    );
    assert_eq!(copied.addons.take_sign_in_link(), None);

    // Off is when the user decides, so that is when it matters most.
    let out = copied.switch(SPOTIFY_ADDON, false);
    assert!(unverified(&out));
    let out = copied.request(AddonRequest::Refresh);
    assert!(unverified(&out));

    let (mut installed, out) = spotify_signed_out("spotify-installed", never_finishes);
    assert!(!unverified(&out));
    installed.switch(SPOTIFY_ADDON, false);
    let out = installed.request(AddonRequest::Refresh);
    assert!(!unverified(&out));
    // Files swapped while it is off show at once, before it could be turned on.
    let exe = installed
        .folder(SPOTIFY_ADDON)
        .join("bin")
        .join("addon.exe");
    std::fs::write(exe, b"someone else's program").unwrap();
    let out = installed.request(AddonRequest::Refresh);
    assert!(unverified(&out));
}

#[test]
fn the_spotify_sign_in_window_closes_when_the_addon_reports_signed_in_or_times_out() {
    let (mut done, _) = spotify_signed_out("spotify-window-done", signs_in);
    ask_spotify(&mut done, true);
    done.until(|out| {
        account_of(out, SPOTIFY_ADDON)
            .is_some_and(|account| account.state == AccountState::SigningIn)
    });
    assert!(done.addons.sign_in_window().is_some());
    done.addons.tick(done.now + SIGN_IN_POLL);
    let out = done.until(|out| {
        account_of(out, SPOTIFY_ADDON)
            .is_some_and(|account| account.state == AccountState::SignedIn)
    });
    assert_eq!(
        account_of(&out, SPOTIFY_ADDON)
            .unwrap()
            .display
            .as_ref()
            .map(PlainText::as_str),
        Some("Nate")
    );
    assert_eq!(done.addons.sign_in_window(), None);

    let (mut timed_out, _) = spotify_signed_out("spotify-window-timeout", never_finishes);
    ask_spotify(&mut timed_out, true);
    timed_out.until(|out| {
        account_of(out, SPOTIFY_ADDON)
            .is_some_and(|account| account.state == AccountState::SigningIn)
    });
    let out = timed_out.addons.tick(timed_out.now + SIGN_IN_TIMEOUT);
    let account = account_of(&out, SPOTIFY_ADDON).unwrap();
    assert_eq!(
        (account.state, account.problem),
        (AccountState::SignedOut, Some("signInFailed"))
    );
    assert_eq!(timed_out.addons.sign_in_window(), None);
}

#[test]
fn an_answer_of_the_wrong_kind_stops_the_add_on() {
    let mut harness = Harness::new("crossed", &[("soundcloud-web", "soundcloud", crossed)]);
    harness.addons.start(harness.now);
    harness.switch("soundcloud-web", true);
    let out = harness.until(has_state("soundcloud-web", AddonState::Failed));
    assert_eq!(
        state_of(&out, "soundcloud-web"),
        Some((AddonState::Failed, Some("stopped")))
    );
    assert_eq!(account_of(&out, "soundcloud-web"), None);
}

/// Three tracks: one with a cover SoundCloud hosts, one that is left out, and one whose cover is hosted elsewhere, then
/// one more with a cover.
fn with_covers(message: &Value) -> Vec<Value> {
    let track = |n: u32, artist: &str, cover: &str| {
        json!({"id": format!("sc-{n}"), "title": format!("Song {n}"), "artist": artist,
               "permalink": format!("https://soundcloud.com/uploader/song-{n}"), "artworkUrl": cover})
    };
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search"]})],
        Some("search") => vec![json!({"type": "results", "id": message["id"], "tracks": [
            track(0, "Uploader", "https://i1.sndcdn.com/artworks-a-large.jpg"),
            track(1, " ", "https://i1.sndcdn.com/artworks-b-large.jpg"),
            track(2, "Uploader", "https://evil.test/artworks-c-large.jpg"),
            track(3, "Uploader", "https://i1.sndcdn.com/artworks-d-large.png"),
        ]})],
        _ => Vec::new(),
    }
}

fn with_browse_art(message: &Value) -> Vec<Value> {
    let art = |name: &str| format!("https://i1.sndcdn.com/{name}-large.jpg");
    let track = |n: u32, cover: Option<String>| {
        json!({"id": format!("sc-{n}"), "title": format!("Song {n}"), "artist": "Uploader",
               "permalink": format!("https://soundcloud.com/uploader/song-{n}"), "artworkUrl": cover})
    };
    let release = |n: u32, cover: Option<String>| {
        json!({"id": format!("set-{n}"), "title": format!("Set {n}"), "kind": "playlist", "artist": "Uploader",
               "permalink": format!("https://soundcloud.com/uploader/sets/set-{n}"), "artworkUrl": cover})
    };
    match message["type"].as_str() {
        Some("hello") => {
            vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search", "browse"]})]
        }
        Some("artist") => vec![json!({"type": "artist", "id": message["id"],
            "artist": {"id": "soundcloud:users:1", "name": "Uploader",
                       "permalink": "https://soundcloud.com/uploader", "avatarUrl": art("avatar"),
                       "bannerUrl": "https://i1.sndcdn.com/visuals-1-original.jpg"},
            "tracks": [track(0, Some(art("first"))), track(1, None), track(2, Some(art("third")))],
            "collections": [release(0, Some(art("set"))), release(1, None), release(2, None), release(3, None)]})],
        Some("collection") => vec![json!({"type": "collection", "id": message["id"],
            "collection": {"id": "set-0", "title": "Set 0", "kind": "playlist", "artist": "Uploader",
                           "permalink": "https://soundcloud.com/uploader/sets/set-0"},
            "tracks": [track(0, None), track(1, Some(art("second")))]})],
        _ => Vec::new(),
    }
}

/// The pictures told to an artist or release page for `query`, by their place on it.
fn browse_covers_of(out: &[Outbound], query: u32) -> BTreeMap<u32, String> {
    out.iter()
        .filter_map(|message| match message {
            Outbound::ProviderBrowseArt {
                query_id, covers, ..
            } if *query_id == query => Some(covers),
            _ => None,
        })
        .flatten()
        .map(|cover| (cover.index, cover.art_url.clone()))
        .collect()
}

#[test]
fn artist_and_release_pages_get_their_pictures_large_where_they_are_drawn_large() {
    let mut harness = Harness::new("browse-art", &[("covers", "soundcloud", with_browse_art)]);
    let art = Arc::new(crate::art::MemoryArt::default());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::clone(&art),
        Arc::new(move |url| {
            seen.lock().unwrap().push(url.to_owned());
            Ok(picture(url))
        }),
    ));
    harness.addons.start(harness.now);
    harness.switch("covers", true);
    harness.until(has_state("covers", AddonState::On));

    harness.request(AddonRequest::Artist {
        query_id: 7,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader".into(),
        shelf: false,
    });
    // The avatar, two of the three tracks, the release with a picture, the avatar again for the three without, and the
    // artist's banner after them all.
    let out = harness.until(|out| browse_covers_of(out, 7).len() == 8);
    assert!(out.iter().any(|message| matches!(
        message,
        Outbound::ProviderArtist { artist: Some(artist), .. } if artist.banner
    )));
    let held = browse_covers_of(&out, 7);
    assert_eq!(
        held.keys().copied().collect::<Vec<_>>(),
        [0, 1, 3, 4, 5, 6, 7, 8]
    );
    assert!([5, 6, 7].iter().all(|at| held[at] == held[&0]));
    // Every request made, as made: the shared avatar is asked for once.
    let mut urls = asked.lock().unwrap().clone();
    urls.sort();
    assert_eq!(
        urls,
        [
            "https://i1.sndcdn.com/avatar-t500x500.jpg",
            "https://i1.sndcdn.com/first-t300x300.jpg",
            "https://i1.sndcdn.com/set-t500x500.jpg",
            "https://i1.sndcdn.com/third-t300x300.jpg",
            "https://i1.sndcdn.com/visuals-1-t2480x520.jpg",
        ]
    );

    // A search typed meanwhile takes nothing from a page's pictures, and a release page falls back to a track's.
    harness.search(8, "q");
    harness.request(AddonRequest::Collection {
        query_id: 9,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader/sets/set-0".into(),
        cover_only: false,
    });
    let out = harness.until(|out| browse_covers_of(out, 9).len() == 2);
    assert_eq!(
        browse_covers_of(&out, 9)
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [0, 2]
    );

    // Asked for its cover only, the same page has the picture and no tracks, and none of theirs is downloaded.
    asked.lock().unwrap().clear();
    harness.addons.covers = Some(Covers::with_fetch(Arc::default(), {
        let seen = Arc::clone(&asked);
        Arc::new(move |url| {
            seen.lock().unwrap().push(url.to_owned());
            Ok(picture(url))
        })
    }));
    harness.request(AddonRequest::Collection {
        query_id: 10,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader/sets/set-0".into(),
        cover_only: true,
    });
    let out = harness.until(|out| browse_covers_of(out, 10).len() == 1);
    assert!(browse_covers_of(&out, 10).contains_key(&0));
    assert!(out.iter().any(|message| matches!(
        message,
        Outbound::ProviderCollection { query_id: 10, failed: false, collection: Some(_), tracks, credits, .. }
            if tracks.is_empty() && credits.is_empty()
    )));
    assert_eq!(
        *asked.lock().unwrap(),
        ["https://i1.sndcdn.com/second-t500x500.jpg"]
    );
}

/// The covers told to the page for `query`, as they came.
fn all_covers(out: &[Outbound], query: u32) -> Vec<&banana_ipc::ProviderCover> {
    out.iter()
        .filter_map(|message| match message {
            Outbound::ProviderSearchArt {
                query_id, covers, ..
            } if *query_id == query => Some(covers),
            _ => None,
        })
        .flatten()
        .collect()
}

/// The same by place in the results.
fn covers_of(out: &[Outbound], query: u32) -> BTreeMap<u32, String> {
    all_covers(out, query)
        .into_iter()
        .map(|cover| (cover.index, cover.art_url.clone()))
        .collect()
}

fn picture(url: &str) -> banana_api::soundcloud::Artwork {
    banana_api::soundcloud::Artwork {
        kind: banana_api::soundcloud::ArtworkKind::Jpeg,
        bytes: url.as_bytes().to_vec(),
    }
}

#[test]
fn covers_follow_the_results_from_soundcloud_hosts_only_and_are_downloaded_once() {
    let mut harness = Harness::new("covers", &[("covers", "soundcloud", with_covers)]);
    let art = Arc::new(crate::art::MemoryArt::default());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::clone(&art),
        Arc::new(move |url| {
            seen.lock().unwrap().push(url.to_owned());
            Ok(picture(url))
        }),
    ));
    harness.addons.start(harness.now);
    harness.switch("covers", true);
    harness.until(has_state("covers", AddonState::On));

    assert!(harness.search(1, "q").is_empty());
    let out = harness.until(|out| covers_of(out, 1).len() == 2);
    // The results do not wait for a cover, and the places are those of the tracks the page got.
    assert_eq!(results(&out), [(1, false, 3)]);
    assert!(matches!(
        out.first(),
        Some(Outbound::ProviderSearchResults { .. })
    ));
    let covers = covers_of(&out, 1);
    assert_eq!(covers.keys().copied().collect::<Vec<_>>(), [0, 2]);
    assert!(covers.values().all(|path| art.holds(path)));
    let mut urls = asked.lock().unwrap().clone();
    urls.sort();
    assert_eq!(
        urls,
        [
            "https://i1.sndcdn.com/artworks-a-t300x300.jpg",
            "https://i1.sndcdn.com/artworks-d-t300x300.png",
        ]
    );

    // The same search again: the covers held come with the results, and nothing is downloaded.
    harness.search(2, "q");
    let out = harness.until(|out| !covers_of(out, 2).is_empty());
    assert_eq!(covers_of(&out, 2), covers);
    assert_eq!(asked.lock().unwrap().len(), 2);
    // They are not Apple's, so signing out of Apple Music leaves them.
    art.clear_thumbs();
    assert!(covers.values().all(|path| art.holds(path)));
}

#[test]
fn a_newer_search_drops_the_covers_of_the_one_before() {
    let mut harness = Harness::new("covers-old", &[("covers", "soundcloud", with_covers)]);
    let (go, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::default(),
        Arc::new(move |url| {
            // Every download waits for the test.
            let _ = gate.lock().unwrap().recv();
            Ok(picture(url))
        }),
    ));
    harness.addons.start(harness.now);
    harness.switch("covers", true);
    harness.until(has_state("covers", AddonState::On));
    harness.search(1, "old");
    harness.until(|out| !results(out).is_empty());
    harness.search(2, "new");
    drop(go);
    let out = harness.until(|out| covers_of(out, 2).len() == 2);
    assert!(covers_of(&out, 1).is_empty(), "{out:?}");
}

#[test]
fn a_late_answer_to_an_older_search_leaves_the_newer_covers_alone() {
    let art = Arc::new(crate::art::MemoryArt::default());
    let (go, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let covers = Covers::with_fetch(
        art,
        Arc::new(move |url| {
            let _ = gate.lock().unwrap().recv();
            Ok(picture(url))
        }),
    );
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let sink: EventSink = Arc::new(move |event| tell.lock().unwrap().send(event).is_ok());
    let wanted = |name: &str| {
        vec![(
            None,
            0,
            format!("https://i1.sndcdn.com/artworks-{name}-large.jpg"),
        )]
    };
    covers.expect("soundcloud", 1);
    covers.expect("soundcloud", 2);
    // Another source searched for the same words has covers of its own.
    covers.expect("spotify", 3);
    // The newer search is answered first, and the older one while its cover downloads.
    assert!(
        covers
            .start("soundcloud", 2, &wanted("new"), &sink)
            .is_none()
    );
    assert!(
        covers
            .start("soundcloud", 1, &wanted("old"), &sink)
            .is_none()
    );
    drop(go);
    let event = told.recv_timeout(Duration::from_secs(5)).expect("a cover");
    let EventKind::Cover(arrived) = event.kind else {
        panic!("not a cover");
    };
    let out = covers.arrived(arrived);
    assert_eq!(covers_of(out.as_slice(), 2).len(), 1);
    assert!(told.recv_timeout(Duration::from_millis(300)).is_err());
}

#[test]
fn a_catalog_request_does_not_drop_the_covers_of_the_songs_nor_a_search_those_of_the_artists() {
    let (go, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let covers = Covers::with_fetch(
        Arc::default(),
        Arc::new(move |url| {
            let _ = gate.lock().unwrap().recv();
            Ok(picture(url))
        }),
    );
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let sink: EventSink = Arc::new(move |event| tell.lock().unwrap().send(event).is_ok());
    let wanted = |of: Option<CoverOf>, name: &str| {
        vec![(
            of,
            0,
            format!("https://i1.sndcdn.com/artworks-{name}-large.jpg"),
        )]
    };
    covers.expect("soundcloud", 1);
    covers.expect_catalog("soundcloud", 2);
    covers.start("soundcloud", 1, &wanted(None, "song"), &sink);
    covers.start(
        "soundcloud",
        2,
        &wanted(Some(CoverOf::Artist), "artist"),
        &sink,
    );
    drop(go);
    let mut seen: Vec<_> = (0..2)
        .map(|_| {
            let event = told.recv_timeout(Duration::from_secs(5)).expect("a cover");
            let EventKind::Cover(arrived) = event.kind else {
                panic!("not a cover");
            };
            let out = covers.arrived(arrived);
            (
                all_covers(out.as_slice(), 1).len(),
                all_covers(out.as_slice(), 2).len(),
            )
        })
        .collect();
    seen.sort_unstable();
    assert_eq!(seen, [(0, 1), (1, 0)]);
}

#[test]
fn a_cover_that_fails_or_is_too_large_leaves_the_placeholder() {
    let mut harness = Harness::new("covers-bad", &[("covers", "soundcloud", with_covers)]);
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::default(),
        Arc::new(|url| {
            if url.contains("artworks-a") {
                return Err(banana_api::ApiError::Offline);
            }
            let mut large = picture(url);
            large.bytes = vec![0; 256 * 1024 + 1];
            Ok(large)
        }),
    ));
    harness.addons.start(harness.now);
    harness.switch("covers", true);
    harness.until(has_state("covers", AddonState::On));
    harness.search(1, "q");
    let out = harness.until(|out| !results(out).is_empty());
    assert_eq!(results(&out), [(1, false, 3)]);
    // No cover event comes: the download threads end without one.
    while let Ok(event) = harness.events.recv_timeout(Duration::from_millis(300)) {
        assert!(harness.addons.event(event, harness.now).is_empty());
    }
}

fn with_play(message: &Value, play: impl FnOnce(&Value) -> Vec<Value>) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => {
            vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search", "play"]})]
        }
        Some("search") => vec![json!({"type": "results", "id": message["id"], "tracks": [
            {"id": "spotify:track:2TpxZ7JUBn3uw46aR7qd6V", "title": "Night Drive", "artist": "Band"}
        ]})],
        _ => play(message),
    }
}

fn playback(message: &Value, state: &str, position_ms: u64) -> Value {
    json!({"type": "playback", "id": message["id"], "state": state, "positionMs": position_ms,
           "durationMs": 200_000})
}

/// Plays, pauses, resumes and seeks as asked.
fn player(message: &Value) -> Vec<Value> {
    with_play(message, |message| match message["type"].as_str() {
        Some("play") => {
            let at = message["positionMs"].as_u64().unwrap();
            // An event for an earlier play, which changes nothing.
            let stale = json!({"type": "playback", "id": message["id"], "state": "playing",
                               "positionMs": at + 1000, "durationMs": 200_000});
            vec![playback(message, "playing", at), stale]
        }
        Some("pause") => vec![playback(message, "paused", 4000)],
        Some("resume") => vec![playback(message, "playing", 4000)],
        Some("seek") => vec![playback(
            message,
            "playing",
            message["positionMs"].as_u64().unwrap(),
        )],
        Some("stop") => vec![playback(message, "ended", 0)],
        _ => Vec::new(),
    })
}

fn ends_at_once(message: &Value) -> Vec<Value> {
    with_play(message, |message| match message["type"].as_str() {
        Some("play") => vec![playback(message, "ended", 0)],
        _ => Vec::new(),
    })
}

fn cannot_play(message: &Value) -> Vec<Value> {
    with_play(message, |message| match message["type"].as_str() {
        Some("play") => vec![
            json!({"type": "error", "id": message["id"], "code": "notFound"}),
            // A second word about the same play is ignored.
            json!({"type": "error", "id": message["id"], "code": "failed"}),
        ],
        _ => Vec::new(),
    })
}

/// Spotify refuses the key, and says so.
fn key_refused(message: &Value) -> Vec<Value> {
    with_play(message, |message| match message["type"].as_str() {
        Some("play") => vec![
            json!({"type": "playback", "id": message["id"], "state": "failed",
            "positionMs": 0, "reason": "keyRefused"}),
        ],
        _ => Vec::new(),
    })
}

#[test]
fn the_spotify_add_on_says_when_a_song_played_and_when_its_key_was_refused() {
    let (mut harness, window) = loaded("play-news", player, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Started { entry: ENTRY() })
    });
    assert_eq!(harness.addons.take_spotify_news(), [SpotifyNews::Played]);
    assert!(harness.addons.spotify_on());
    harness.switch("spotify-librespot", false);
    assert!(!harness.addons.spotify_on(), "off");

    let (mut harness, window) = loaded("play-refused", key_refused, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Failed {
            entry: ENTRY(),
            reason: UnavailableReason::AddonUnavailable,
        })
    });
    assert!(matches!(
        harness.addons.take_spotify_news().as_slice(),
        [SpotifyNews::Refused { entry, track }] if *entry == ENTRY() && !track.is_empty()
    ));

    // A failure without the reason, as from an older add-on, is no refusal.
    let (mut harness, window) = loaded("play-plain-fail", cannot_play, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, |reports| {
        reports
            .iter()
            .any(|r| matches!(r, PlayerReport::Failed { .. }))
    });
    assert_eq!(harness.addons.take_spotify_news(), []);
}

/// The sound output can't be opened for the first play: another program holds it. The listener then picks another
/// output, and the next play starts.
fn output_busy_once(message: &Value) -> Vec<Value> {
    static PLAYS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    with_play(message, |message| match message["type"].as_str() {
        Some("play") if PLAYS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 => vec![
            json!({"type": "playback", "id": message["id"], "state": "failed",
            "positionMs": 0, "reason": "outputBusy"}),
        ],
        _ => player(message),
    })
}

fn no_output(message: &Value) -> Vec<Value> {
    with_play(message, |message| match message["type"].as_str() {
        Some("play") => vec![
            json!({"type": "playback", "id": message["id"], "state": "failed",
            "positionMs": 0, "reason": "noOutput"}),
        ],
        _ => Vec::new(),
    })
}

#[test]
fn an_output_the_add_on_cannot_open_is_named_never_counts_as_a_refusal_and_retry_plays() {
    let (mut harness, window) = loaded("play-output-busy", output_busy_once, true);
    command(&mut harness, PlayerCommand::LoadWindow(window.clone()));
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Failed {
            entry: ENTRY(),
            reason: UnavailableReason::OutputBusy,
        })
    });
    assert_eq!(harness.addons.take_spotify_news(), []);
    // Retry loads the same song again, and the add-on is still the one that runs.
    command(
        &mut harness,
        PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(window.rev.0 + 1),
            ..window
        }),
    );
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Started { entry: ENTRY() })
    });

    let (mut harness, window) = loaded("play-no-output", no_output, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Failed {
            entry: ENTRY(),
            reason: UnavailableReason::OutputUnavailable,
        })
    });
    assert_eq!(harness.addons.take_spotify_news(), []);
}

fn flood(message: &Value) -> Vec<Value> {
    with_play(message, |message| match message["type"].as_str() {
        Some("play") => (0..=playback::MAX_EVENTS_PER_SECOND)
            .map(|n| playback(message, "playing", u64::from(n)))
            .collect(),
        _ => Vec::new(),
    })
}

/// Turns the add-on on, searches, and returns the window the router would send for the first result.
fn loaded(tag: &str, behavior: Behavior, playing: bool) -> (Harness, PlayerWindow) {
    let mut harness = Harness::new(tag, &[("spotify-librespot", "spotify", behavior)]);
    harness.addons.start(harness.now);
    harness.switch("spotify-librespot", true);
    harness.until(has_state("spotify-librespot", AddonState::On));
    harness.request(AddonRequest::Search {
        query_id: 1,
        source: "spotify".into(),
        query: "night".into(),
    });
    let out = harness.until(|out| !results(out).is_empty());
    let track = out
        .into_iter()
        .find_map(|message| match message {
            Outbound::ProviderSearchResults { mut tracks, .. } => tracks.pop(),
            _ => None,
        })
        .expect("one track");
    let window = PlayerWindow {
        rev: WindowRev(3),
        current: Some(banana_core::player::WindowSlot {
            entry: EntryId::from_raw(7),
            track,
        }),
        next: [None, None],
        playing,
        position_ms: 0,
    };
    (harness, window)
}

fn command(harness: &mut Harness, command: PlayerCommand) {
    harness.addons.player(&command, harness.now);
}

/// Feeds events until `done` holds for the reports collected so far.
fn reports_until(
    harness: &mut Harness,
    done: impl Fn(&[PlayerReport]) -> bool,
) -> Vec<PlayerReport> {
    let mut reports = harness.addons.take_reports();
    let give_up = Instant::now() + Duration::from_secs(5);
    while !done(&reports) {
        let left = give_up.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out; got {reports:?}");
        if let Ok(event) = harness.events.recv_timeout(left) {
            harness.addons.event(event, harness.now);
        }
        reports.extend(harness.addons.take_reports());
    }
    reports
}

const ENTRY: fn() -> EntryId = || EntryId::from_raw(7);

#[test]
fn an_add_on_plays_pauses_resumes_and_seeks_the_entry_the_router_gave_it() {
    let (mut harness, window) = loaded("play", player, true);
    command(
        &mut harness,
        PlayerCommand::SetVolume {
            percent: 40,
            muted: false,
        },
    );
    command(&mut harness, PlayerCommand::LoadWindow(window.clone()));
    let entry = ENTRY();
    let reports = reports_until(&mut harness, |reports| reports.len() >= 5);
    assert_eq!(
        reports[..4],
        [
            PlayerReport::Accepted {
                rev: WindowRev(3),
                entry
            },
            PlayerReport::Duration {
                entry,
                duration_ms: 200_000
            },
            PlayerReport::Started { entry },
            PlayerReport::Position {
                entry,
                position_ms: 0
            },
        ]
    );
    // A second event for the same play moves the position without starting again.
    assert_eq!(
        reports[4],
        PlayerReport::Position {
            entry,
            position_ms: 1000
        }
    );

    // The same entry again is only a queue change.
    command(&mut harness, PlayerCommand::LoadWindow(window));
    assert!(harness.addons.take_reports().is_empty());

    command(&mut harness, PlayerCommand::Pause);
    let reports = reports_until(&mut harness, |reports| !reports.is_empty());
    assert_eq!(
        reports,
        [PlayerReport::Paused {
            entry,
            position_ms: 4000
        }]
    );
    command(&mut harness, PlayerCommand::Play);
    let reports = reports_until(&mut harness, |reports| reports.len() >= 2);
    assert_eq!(reports[0], PlayerReport::Started { entry });
    command(
        &mut harness,
        PlayerCommand::Seek {
            position_ms: 90_000,
        },
    );
    let reports = reports_until(&mut harness, |reports| !reports.is_empty());
    assert_eq!(
        reports,
        [PlayerReport::Position {
            entry,
            position_ms: 90_000
        }]
    );

    // The stop's answer is about a play that is over, so it reports nothing and breaks nothing.
    command(&mut harness, PlayerCommand::ResetSession);
    while let Ok(event) = harness.events.recv_timeout(Duration::from_millis(300)) {
        assert!(harness.addons.event(event, harness.now).is_empty());
    }
    assert!(harness.addons.take_reports().is_empty());
}

#[test]
fn a_paused_load_waits_for_play_and_an_add_on_that_goes_away_fails_the_entry() {
    let (mut harness, window) = loaded("play-paused", player, false);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    assert!(matches!(
        harness.addons.take_reports()[..],
        [PlayerReport::Accepted { .. }]
    ));
    assert!(
        harness
            .events
            .recv_timeout(Duration::from_millis(300))
            .is_err(),
        "nothing was sent"
    );
    command(&mut harness, PlayerCommand::Play);
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Started { entry: ENTRY() })
    });

    harness.switch("spotify-librespot", false);
    assert!(
        harness
            .addons
            .take_reports()
            .contains(&PlayerReport::Failed {
                entry: ENTRY(),
                reason: UnavailableReason::AddonUnavailable,
            })
    );
}

#[test]
fn an_add_on_play_ends_or_fails_the_entry() {
    let failed = PlayerReport::Failed {
        entry: ENTRY(),
        reason: UnavailableReason::AddonUnavailable,
    };
    let (mut harness, window) = loaded("play-ends", ends_at_once, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Ended { entry: ENTRY() })
    });

    let (mut harness, window) = loaded("play-error", cannot_play, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, |reports| reports.contains(&failed));
    while let Ok(event) = harness.events.recv_timeout(Duration::from_millis(300)) {
        assert!(harness.addons.event(event, harness.now).is_empty());
    }

    // An add-on that never says anything about a play.
    let (mut harness, window) = loaded(
        "play-silent",
        |message| with_play(message, |_| Vec::new()),
        true,
    );
    command(&mut harness, PlayerCommand::LoadWindow(window));
    harness.addons.take_reports();
    harness.addons.tick(harness.now + playback::PLAY_TIMEOUT);
    assert_eq!(harness.addons.take_reports(), std::slice::from_ref(&failed));
}

#[test]
fn a_flood_of_playback_events_stops_the_add_on() {
    let (mut harness, window) = loaded("play-flood", flood, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    let out = harness.until(has_state("spotify-librespot", AddonState::Failed));
    assert_eq!(
        state_of(&out, "spotify-librespot"),
        Some((AddonState::Failed, Some("stopped")))
    );
    assert!(
        harness
            .addons
            .take_reports()
            .contains(&PlayerReport::Failed {
                entry: ENTRY(),
                reason: UnavailableReason::AddonUnavailable,
            })
    );
}

#[test]
fn an_entry_no_running_add_on_can_play_fails_at_once() {
    let (mut harness, window) = loaded("play-gone", player, true);
    harness.switch("spotify-librespot", false);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    assert_eq!(
        harness.addons.take_reports(),
        [PlayerReport::Failed {
            entry: ENTRY(),
            reason: UnavailableReason::AddonUnavailable,
        }]
    );
}

#[test]
fn a_play_that_goes_quiet_after_starting_fails_unless_paused_or_ended() {
    let failed = PlayerReport::Failed {
        entry: ENTRY(),
        reason: UnavailableReason::AddonUnavailable,
    };
    let started =
        |reports: &[PlayerReport]| reports.contains(&PlayerReport::Started { entry: ENTRY() });
    let quiet = |harness: &mut Harness| {
        harness.addons.tick(harness.now + playback::PLAY_TIMEOUT);
        harness.addons.take_reports()
    };

    let (mut harness, window) = loaded("quiet", player, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, started);
    assert_eq!(quiet(&mut harness), std::slice::from_ref(&failed));

    // Paused, silence is expected. Resumed, it is not.
    let (mut harness, window) = loaded("quiet-paused", player, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, started);
    command(&mut harness, PlayerCommand::Pause);
    reports_until(&mut harness, |reports| {
        matches!(reports.last(), Some(PlayerReport::Paused { .. }))
    });
    assert!(quiet(&mut harness).is_empty());
    command(&mut harness, PlayerCommand::Play);
    assert_eq!(quiet(&mut harness), std::slice::from_ref(&failed));

    let (mut harness, window) = loaded("quiet-ended", ends_at_once, true);
    command(&mut harness, PlayerCommand::LoadWindow(window));
    reports_until(&mut harness, |reports| {
        reports.contains(&PlayerReport::Ended { entry: ENTRY() })
    });
    assert!(quiet(&mut harness).is_empty());
}

fn hello_browse(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({
            "type": "hello",
            "protocol": 1,
            "capabilities": ["search", "browse"]
        })],
        Some("artist") => vec![json!({
            "type": "artist",
            "id": message["id"],
            "artist": {
                "id": "soundcloud:users:42",
                "name": "Uploader",
                "permalink": "https://www.soundcloud.com/uploader/?si=1",
                "avatarUrl": "https://i1.sndcdn.com/avatars-42.jpg"
            },
            "tracks": [
                {"id": "sc-1", "title": "Night Drive", "artist": "Uploader",
                 "permalink": "https://soundcloud.com/uploader/night-drive", "durationMs": 200000},
                {"id": "sc-bad", "title": "No Artist", "artist": " ",
                 "permalink": "https://soundcloud.com/uploader/bad"}
            ],
            "collections": [
                {"id": "soundcloud:playlists:7", "title": "Night EP", "kind": "ep", "artist": "Uploader",
                 "permalink": "https://soundcloud.com/uploader/sets/night-ep", "releaseYear": "2025", "trackCount": 4},
                {"id": "soundcloud:playlists:bad", "title": "Not a set", "kind": "album", "artist": "Uploader",
                 "permalink": "https://soundcloud.com/uploader/not-a-set"}
            ]
        })],
        Some("collection") => vec![json!({
            "type": "collection",
            "id": message["id"],
            "collection": {
                "id": "soundcloud:playlists:7",
                "title": "Night EP",
                "kind": "ep",
                "artist": "Uploader",
                "artistPermalink": "https://soundcloud.com/uploader/",
                "permalink": "https://soundcloud.com/uploader/sets/night-ep",
                "artworkUrl": "https://i1.sndcdn.com/artworks-7.jpg",
                "releaseYear": "2025",
                "trackCount": 1
            },
            "tracks": [
                {"id": "sc-1", "title": "Night Drive", "artist": "Uploader",
                 "permalink": "https://soundcloud.com/uploader/night-drive", "durationMs": 200000}
            ]
        })],
        _ => Vec::new(),
    }
}

fn browse_error(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1, "capabilities": ["browse"]})],
        Some("artist" | "collection") => {
            vec![json!({"type": "error", "id": message["id"], "code": "notFound"})]
        }
        _ => Vec::new(),
    }
}

fn browse_silent(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1, "capabilities": ["browse"]})],
        _ => Vec::new(),
    }
}

fn browse_oversized(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1, "capabilities": ["browse"]})],
        Some("artist") => {
            let tracks: Vec<Value> = (0..banana_addon::MAX_TRACKS)
                .map(|n| {
                    json!({
                        "id": format!("sc-{n}"),
                        "title": "t".repeat(512),
                        "artist": "a".repeat(512),
                        "album": "b".repeat(512),
                        "durationMs": 200_000,
                        "permalink": format!("https://soundcloud.com/uploader/song-{n:02}")
                    })
                })
                .collect();
            let collections: Vec<Value> = (0..banana_addon::MAX_COLLECTIONS)
                .map(|n| {
                    json!({
                        "id": format!("soundcloud:playlists:{n}"),
                        "title": "c".repeat(512),
                        "kind": "album",
                        "artist": "a".repeat(512),
                        "permalink": format!("https://soundcloud.com/uploader/sets/set-{n:02}")
                    })
                })
                .collect();
            vec![json!({
                "type": "artist",
                "id": message["id"],
                "artist": {"id": "soundcloud:users:42", "name": "Uploader", "permalink": "https://soundcloud.com/uploader"},
                "tracks": tracks,
                "collections": collections
            })]
        }
        Some("collection") => {
            let tracks: Vec<Value> = (0..banana_addon::MAX_TRACKS)
                .map(|n| {
                    json!({
                        "id": format!("sc-{n}"),
                        "title": "t".repeat(512),
                        "artist": "a".repeat(512),
                        "album": "b".repeat(512),
                        "durationMs": 200_000,
                        "permalink": format!("https://soundcloud.com/uploader/song-{n:02}")
                    })
                })
                .collect();
            vec![json!({
                "type": "collection",
                "id": message["id"],
                "collection": {
                    "id": "soundcloud:playlists:7",
                    "title": "Big Set",
                    "kind": "album",
                    "artist": "Uploader",
                    "permalink": "https://soundcloud.com/uploader/sets/big-set"
                },
                "tracks": tracks
            })]
        }
        _ => Vec::new(),
    }
}

#[test]
fn browse_requires_capability_and_routes_artist_and_collection_replies() {
    let mut no_browse = Harness::new("browse-gated", &[("sc-search", "soundcloud", hello_search)]);
    no_browse.addons.start(no_browse.now);
    no_browse.switch("sc-search", true);
    no_browse.until(has_state("sc-search", AddonState::On));
    let out = no_browse.request(AddonRequest::Artist {
        query_id: 10,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader".into(),
        shelf: false,
    });
    assert!(matches!(
        out.as_slice(),
        [Outbound::ProviderArtist {
            query_id: 10,
            artist: None,
            failed: true,
            ..
        }]
    ));
    let out = no_browse.request(AddonRequest::Collection {
        query_id: 11,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader/sets/night-ep".into(),
        cover_only: false,
    });
    assert!(matches!(
        out.as_slice(),
        [Outbound::ProviderCollection {
            query_id: 11,
            collection: None,
            failed: true,
            ..
        }]
    ));

    let mut harness = Harness::new("browse-ok", &[("sc-browse", "soundcloud", hello_browse)]);
    harness.addons.start(harness.now);
    harness.switch("sc-browse", true);
    harness.until(has_state("sc-browse", AddonState::On));

    assert!(
        harness
            .request(AddonRequest::Artist {
                query_id: 20,
                source: "soundcloud".into(),
                target: "https://soundcloud.com/uploader".into(),
                shelf: false,
            })
            .is_empty()
    );
    let out = harness.until(|out| {
        out.iter()
            .any(|m| matches!(m, Outbound::ProviderArtist { query_id: 20, .. }))
    });
    let artist_msg = out
        .into_iter()
        .find(|m| matches!(m, Outbound::ProviderArtist { query_id: 20, .. }))
        .unwrap();
    match &artist_msg {
        Outbound::ProviderArtist {
            source,
            artist: Some(artist),
            tracks,
            collections,
            failed: false,
            ..
        } => {
            assert_eq!(source, "soundcloud");
            assert_eq!(artist.permalink, "https://soundcloud.com/uploader");
            assert_eq!(tracks.len(), 1);
            assert_eq!(collections.len(), 1);
            assert_eq!(
                collections[0].permalink,
                "https://soundcloud.com/uploader/sets/night-ep"
            );
        }
        other => panic!("unexpected artist outbound: {other:?}"),
    }
    // The artist's picture is kept for the Discord card of their songs, and only theirs.
    assert_eq!(
        harness
            .addons
            .artist_picture("https://soundcloud.com/uploader/night-drive"),
        Some("https://i1.sndcdn.com/avatars-42.jpg")
    );
    assert_eq!(
        harness
            .addons
            .artist_picture("https://soundcloud.com/someone-else/night-drive"),
        None
    );

    assert!(
        harness
            .request(AddonRequest::Collection {
                query_id: 21,
                source: "soundcloud".into(),
                target: "https://soundcloud.com/uploader/sets/night-ep".into(),
                cover_only: false,
            })
            .is_empty()
    );
    let out = harness.until(|out| {
        out.iter()
            .any(|m| matches!(m, Outbound::ProviderCollection { query_id: 21, .. }))
    });
    let col_msg = out
        .into_iter()
        .find(|m| matches!(m, Outbound::ProviderCollection { query_id: 21, .. }))
        .unwrap();
    match &col_msg {
        Outbound::ProviderCollection {
            source,
            collection: Some(col),
            tracks,
            failed: false,
            ..
        } => {
            assert_eq!(source, "soundcloud");
            assert_eq!(
                col.artist_permalink.as_deref(),
                Some("https://soundcloud.com/uploader")
            );
            assert_eq!(tracks.len(), 1);
        }
        other => panic!("unexpected collection outbound: {other:?}"),
    }
}

/// An add-on that lists an artist's tracks two to a page: the first page has no cursor, the second is the one the first named
/// and is the last. Each track's id says which cursor it was asked with, and the pictures say where they sit.
fn hello_browse_tracks(message: &Value) -> Vec<Value> {
    let track = |n: u32, asked: &str| {
        json!({"id": format!("sc-{asked}-{n}"), "title": format!("Song {n} from {asked}"), "artist": "Uploader",
               "permalink": format!("https://soundcloud.com/uploader/song-{n}"),
               "artworkUrl": format!("https://i1.sndcdn.com/song-{n}-large.jpg")})
    };
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1,
            "capabilities": ["search", "browse", "browseTracks"]})],
        Some("artistTracks") => match message["cursor"].as_str() {
            Some("cut") => vec![json!({"type": "artistTracks", "id": message["id"],
                "tracks": [track(3, "cut")], "incomplete": true})],
            None => vec![json!({"type": "artistTracks", "id": message["id"],
                "tracks": [track(0, "first"), track(1, "first")], "next": "after-1"})],
            Some(cursor) => vec![json!({"type": "artistTracks", "id": message["id"],
                "tracks": [track(2, cursor)]})],
        },
        _ => Vec::new(),
    }
}

/// A Spotify add-on that answers a songs request only for the one playlist it knows, so an answer proves which ref it got.
fn hello_spotify_playlist(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1,
            "capabilities": ["search", "browse", "browseTracks"]})],
        Some("artistTracks") if message["ref"] == "spotify:playlist:MadeUpPlaylist00000001" => {
            vec![json!({"type": "artistTracks", "id": message["id"], "tracks": []})]
        }
        _ => Vec::new(),
    }
}

#[test]
fn a_spotify_playlists_songs_are_asked_for_with_its_ref_and_other_kinds_are_refused() {
    let mut harness = Harness::new(
        "playlist-tracks",
        &[("sp-tracks", "spotify", hello_spotify_playlist)],
    );
    harness.addons.start(harness.now);
    harness.switch("sp-tracks", true);
    harness.until(has_state("sp-tracks", AddonState::On));

    assert!(
        harness
            .request(AddonRequest::ArtistTracks {
                query_id: 60,
                source: "spotify".into(),
                target: "spotify:playlist:MadeUpPlaylist00000001".into(),
                cursor: None,
            })
            .is_empty(),
        "a playlist goes to the add-on"
    );
    let out = harness.until(|out| artist_tracks_of(out, 60).is_some());
    assert!(matches!(
        artist_tracks_of(&out, 60),
        Some(Outbound::ProviderArtistTracks { failed: false, .. })
    ));

    // A ref of a kind Spotify has no page for here is answered at once, without asking the add-on.
    for bad in [
        "spotify:show:MadeUpPlaylist00000001",
        "spotify:playlist:short",
        "https://open.spotify.com/playlist/MadeUpPlaylist00000001",
    ] {
        let out = harness.request(AddonRequest::ArtistTracks {
            query_id: 61,
            source: "spotify".into(),
            target: bad.into(),
            cursor: None,
        });
        assert!(
            matches!(
                artist_tracks_of(&out, 61),
                Some(Outbound::ProviderArtistTracks { failed: true, .. })
            ),
            "{bad}"
        );
    }
}

fn artist_tracks_of(out: &[Outbound], query: u32) -> Option<&Outbound> {
    out.iter().find(
        |m| matches!(m, Outbound::ProviderArtistTracks { query_id, .. } if *query_id == query),
    )
}

#[test]
fn an_artists_tracks_come_a_page_at_a_time_with_their_pictures() {
    let mut harness = Harness::new(
        "artist-tracks",
        &[("sc-tracks", "soundcloud", hello_browse_tracks)],
    );
    let art = Arc::new(crate::art::MemoryArt::default());
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::clone(&art),
        Arc::new(|url| Ok(picture(url))),
    ));
    harness.addons.start(harness.now);
    harness.switch("sc-tracks", true);
    harness.until(has_state("sc-tracks", AddonState::On));

    let target = "https://soundcloud.com/uploader";
    assert!(
        harness
            .request(AddonRequest::ArtistTracks {
                query_id: 50,
                source: "soundcloud".into(),
                target: target.into(),
                cursor: None,
            })
            .is_empty()
    );
    let out = harness
        .until(|out| artist_tracks_of(out, 50).is_some() && browse_covers_of(out, 50).len() == 2);
    match artist_tracks_of(&out, 50) {
        Some(Outbound::ProviderArtistTracks {
            source,
            tracks,
            next,
            partial: false,
            failed: false,
            ..
        }) => {
            assert_eq!(source, "soundcloud");
            assert_eq!(tracks.len(), 2);
            assert_eq!(next.as_deref(), Some("after-1"));
        }
        other => panic!("unexpected first page: {other:?}"),
    }
    // Index 0 is a page's own picture, which this page has none of, so the tracks sit at 1 and 2.
    assert_eq!(
        browse_covers_of(&out, 50)
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [1, 2]
    );

    // The page after it is asked for with the cursor the first one named, and is the last: it names no cursor.
    harness.request(AddonRequest::ArtistTracks {
        query_id: 51,
        source: "soundcloud".into(),
        target: target.into(),
        cursor: Some("after-1".into()),
    });
    let out = harness.until(|out| artist_tracks_of(out, 51).is_some());
    match artist_tracks_of(&out, 51) {
        Some(Outbound::ProviderArtistTracks {
            tracks,
            next: None,
            failed: false,
            ..
        }) => {
            assert_eq!(tracks.len(), 1);
            // The add-on was handed the cursor it named, and not another.
            assert_eq!(tracks[0].title.as_str(), "Song 2 from after-1");
        }
        other => panic!("unexpected last page: {other:?}"),
    }

    // A list the add-on could not follow to its end is passed on as partial, not as finished.
    harness.request(AddonRequest::ArtistTracks {
        query_id: 52,
        source: "soundcloud".into(),
        target: target.into(),
        cursor: Some("cut".into()),
    });
    let out = harness.until(|out| artist_tracks_of(out, 52).is_some());
    assert!(matches!(
        artist_tracks_of(&out, 52),
        Some(Outbound::ProviderArtistTracks {
            next: None,
            partial: true,
            failed: false,
            ..
        })
    ));
}

#[test]
fn an_add_on_that_did_not_say_browse_tracks_in_its_hello_is_never_asked() {
    // The manifest allows it, as the harness's does for every add-on, but this hello leaves it out.
    let mut harness = Harness::new(
        "artist-tracks-gated",
        &[("sc-browse", "soundcloud", hello_browse)],
    );
    harness.addons.start(harness.now);
    harness.switch("sc-browse", true);
    harness.until(has_state("sc-browse", AddonState::On));
    let out = harness.request(AddonRequest::ArtistTracks {
        query_id: 60,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader".into(),
        cursor: None,
    });
    assert!(matches!(
        out.as_slice(),
        [Outbound::ProviderArtistTracks {
            query_id: 60,
            failed: true,
            next: None,
            ..
        }]
    ));
    // Nothing was sent to the add-on: it is still running and a request it can answer still works.
    harness.request(AddonRequest::Artist {
        query_id: 61,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader".into(),
        shelf: false,
    });
    harness.until(|out| {
        out.iter().any(|m| {
            matches!(
                m,
                Outbound::ProviderArtist {
                    query_id: 61,
                    failed: false,
                    ..
                }
            )
        })
    });
}

fn tracks_oversized_or_error(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![
            json!({"type": "hello", "protocol": 1, "capabilities": ["browse", "browseTracks"]}),
        ],
        Some("artistTracks") if message["cursor"].is_string() => {
            vec![json!({"type": "error", "id": message["id"], "code": "notFound"})]
        }
        Some("artistTracks") => {
            let tracks: Vec<Value> = (0..banana_addon::MAX_TRACKS)
                .map(|n| {
                    json!({
                        "id": format!("sc-{n}"),
                        "title": "t".repeat(512),
                        "artist": "a".repeat(512),
                        "album": "b".repeat(512),
                        "durationMs": 200_000,
                        "permalink": format!("https://soundcloud.com/uploader/song-{n:02}")
                    })
                })
                .collect();
            vec![
                json!({"type": "artistTracks", "id": message["id"], "tracks": tracks, "next": "more"}),
            ]
        }
        _ => Vec::new(),
    }
}

#[test]
fn a_page_of_tracks_too_big_for_the_page_is_cut_and_loses_its_cursor_and_an_error_fails() {
    let mut harness = Harness::new(
        "artist-tracks-big",
        &[("sc-big", "soundcloud", tracks_oversized_or_error)],
    );
    harness.addons.start(harness.now);
    harness.switch("sc-big", true);
    harness.until(has_state("sc-big", AddonState::On));
    let target = "https://soundcloud.com/uploader";
    harness.request(AddonRequest::ArtistTracks {
        query_id: 70,
        source: "soundcloud".into(),
        target: target.into(),
        cursor: None,
    });
    let out = harness.until(|out| artist_tracks_of(out, 70).is_some());
    let message = artist_tracks_of(&out, 70).unwrap();
    assert!(banana_ipc::encode(message).is_ok());
    match message {
        Outbound::ProviderArtistTracks {
            tracks,
            next,
            partial,
            failed: false,
            ..
        } => {
            assert!(!tracks.is_empty() && tracks.len() < banana_addon::MAX_TRACKS);
            // The page after would start past the tracks that were cut, so none is offered, and the page is told it has a gap.
            assert_eq!(*next, None);
            assert!(*partial);
        }
        other => panic!("unexpected oversized page: {other:?}"),
    }

    harness.request(AddonRequest::ArtistTracks {
        query_id: 71,
        source: "soundcloud".into(),
        target: target.into(),
        cursor: Some("more".into()),
    });
    let out = harness.until(|out| artist_tracks_of(out, 71).is_some());
    assert!(matches!(
        artist_tracks_of(&out, 71),
        Some(Outbound::ProviderArtistTracks {
            tracks,
            next: None,
            failed: true,
            ..
        }) if tracks.is_empty()
    ));
}

#[test]
fn browse_errors_timeouts_and_shutdown_answer_failed() {
    let mut err_h = Harness::new("browse-err", &[("sc-err", "soundcloud", browse_error)]);
    err_h.addons.start(err_h.now);
    err_h.switch("sc-err", true);
    err_h.until(has_state("sc-err", AddonState::On));
    err_h.request(AddonRequest::Artist {
        query_id: 30,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/missing".into(),
        shelf: false,
    });
    let out = err_h.until(|out| {
        out.iter().any(|m| {
            matches!(
                m,
                Outbound::ProviderArtist {
                    query_id: 30,
                    failed: true,
                    ..
                }
            )
        })
    });
    assert!(!out.is_empty());

    let mut quiet = Harness::new(
        "browse-timeout",
        &[("sc-quiet", "soundcloud", browse_silent)],
    );
    quiet.addons.start(quiet.now);
    quiet.switch("sc-quiet", true);
    quiet.until(has_state("sc-quiet", AddonState::On));
    quiet.request(AddonRequest::Artist {
        query_id: 31,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/slow".into(),
        shelf: false,
    });
    quiet.request(AddonRequest::Collection {
        query_id: 32,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/slow/sets/ep".into(),
        cover_only: false,
    });
    let timed_out = quiet.addons.tick(quiet.now + REQUEST_TIMEOUT);
    assert!(timed_out.iter().any(|m| matches!(
        m,
        Outbound::ProviderArtist {
            query_id: 31,
            failed: true,
            ..
        }
    )));
    assert!(timed_out.iter().any(|m| matches!(
        m,
        Outbound::ProviderCollection {
            query_id: 32,
            failed: true,
            ..
        }
    )));

    quiet.request(AddonRequest::Artist {
        query_id: 33,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/stopping".into(),
        shelf: false,
    });
    quiet.request(AddonRequest::Collection {
        query_id: 34,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/stopping/sets/ep".into(),
        cover_only: false,
    });
    let closed = quiet.switch("sc-quiet", false);
    assert!(closed.iter().any(|m| matches!(
        m,
        Outbound::ProviderArtist {
            query_id: 33,
            failed: true,
            ..
        }
    )));
    assert!(closed.iter().any(|m| matches!(
        m,
        Outbound::ProviderCollection {
            query_id: 34,
            failed: true,
            ..
        }
    )));
}

#[test]
fn oversized_artist_and_collection_replies_are_trimmed_to_fit_ipc_frame() {
    let mut harness = Harness::new(
        "browse-oversized",
        &[("sc-big", "soundcloud", browse_oversized)],
    );
    harness.addons.start(harness.now);
    harness.switch("sc-big", true);
    harness.until(has_state("sc-big", AddonState::On));

    harness.request(AddonRequest::Artist {
        query_id: 40,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader".into(),
        shelf: false,
    });
    let out = harness.until(|out| {
        out.iter()
            .any(|m| matches!(m, Outbound::ProviderArtist { query_id: 40, .. }))
    });
    let artist_msg = out
        .into_iter()
        .find(|m| matches!(m, Outbound::ProviderArtist { query_id: 40, .. }))
        .unwrap();
    assert!(banana_ipc::encode(&artist_msg).is_ok());
    match artist_msg {
        Outbound::ProviderArtist {
            artist: Some(_),
            tracks,
            failed: false,
            ..
        } => assert!(!tracks.is_empty() && tracks.len() < banana_addon::MAX_TRACKS),
        other => panic!("unexpected oversized artist reply: {other:?}"),
    }

    harness.request(AddonRequest::Collection {
        query_id: 41,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/uploader/sets/big-set".into(),
        cover_only: false,
    });
    let out = harness.until(|out| {
        out.iter()
            .any(|m| matches!(m, Outbound::ProviderCollection { query_id: 41, .. }))
    });
    let col_msg = out
        .into_iter()
        .find(|m| matches!(m, Outbound::ProviderCollection { query_id: 41, .. }))
        .unwrap();
    assert!(banana_ipc::encode(&col_msg).is_ok());
    match col_msg {
        Outbound::ProviderCollection {
            collection: Some(_),
            tracks,
            failed: false,
            ..
        } => assert!(!tracks.is_empty() && tracks.len() < banana_addon::MAX_TRACKS),
        other => panic!("unexpected oversized collection reply: {other:?}"),
    }
}

#[test]
fn an_add_on_whose_process_ends_is_started_again_twice_and_then_left_for_the_user() {
    let mut harness = Harness::new("restart-tries", &[("crasher", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("crasher", true);
    harness.until(has_state("crasher", AddonState::On));
    let launches = |harness: &Harness| harness.spy.launches.load(Ordering::SeqCst);
    let crash = |harness: &mut Harness, at: Instant| {
        let slot = harness.addons.slots.get_mut("crasher").unwrap();
        slot.running.as_mut().unwrap().process.kill();
        let out = harness.addons.tick(at);
        assert_eq!(
            state_of(&out, "crasher"),
            Some((AddonState::Failed, Some("stopped")))
        );
    };
    let restart = |harness: &mut Harness, at: Instant, pause: Duration| {
        let before = launches(harness);
        assert!(
            harness
                .addons
                .tick(at + pause - Duration::from_millis(1))
                .is_empty()
        );
        assert_eq!(launches(harness), before);
        harness.addons.tick(at + pause);
        assert_eq!(launches(harness), before + 1);
        harness.until(has_state("crasher", AddonState::On));
    };

    let mut at = harness.now;
    for pause in RESTART_PAUSES {
        crash(&mut harness, at);
        restart(&mut harness, at, pause);
        at += pause;
    }
    crash(&mut harness, at);
    assert!(harness.addons.tick(at + RESTART_FORGET).is_empty());
    assert_eq!(launches(&harness), 3);

    // The user's Restart gives both tries back, and so does a long enough run.
    harness.switch("crasher", true);
    harness.until(has_state("crasher", AddonState::On));
    crash(&mut harness, at);
    restart(&mut harness, at, RESTART_PAUSES[0]);
    let later = at + RESTART_PAUSES[0] + RESTART_FORGET;
    crash(&mut harness, later);
    restart(&mut harness, later, RESTART_PAUSES[0]);
}

#[test]
fn a_restart_windows_refuses_leaves_the_second_one() {
    let mut harness = Harness::new("restart-refused", &[("crasher", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("crasher", true);
    harness.until(has_state("crasher", AddonState::On));
    let slot = harness.addons.slots.get_mut("crasher").unwrap();
    slot.running.as_mut().unwrap().process.kill();
    harness.addons.tick(harness.now);

    harness.spy.no_launch.store(true, Ordering::SeqCst);
    let first = harness.now + RESTART_PAUSES[0];
    let out = harness.addons.tick(first);
    assert_eq!(
        state_of(&out, "crasher"),
        Some((AddonState::Failed, Some("didNotStart")))
    );
    harness.spy.no_launch.store(false, Ordering::SeqCst);
    harness.addons.tick(first + RESTART_PAUSES[1]);
    harness.until(has_state("crasher", AddonState::On));
}

#[test]
fn turning_a_crashed_add_on_off_cancels_its_restart() {
    let mut harness = Harness::new("restart-off", &[("crasher", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.switch("crasher", true);
    harness.until(has_state("crasher", AddonState::On));
    let slot = harness.addons.slots.get_mut("crasher").unwrap();
    slot.running.as_mut().unwrap().process.kill();
    harness.addons.tick(harness.now);
    harness.switch("crasher", false);
    harness.addons.tick(harness.now + RESTART_PAUSES[0]);
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
}

/// A connected add-on with `listen`, whose service refuses the sign-in once the first play has ended.
fn listener(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => {
            vec![json!({"type": "hello", "protocol": 1, "capabilities": ["account", "listen"]})]
        }
        Some("account") => {
            vec![
                json!({"type": "account", "id": message["id"], "signedIn": true, "display": "nate"}),
            ]
        }
        Some("listenEnd") => vec![json!({"type": "signedOut"})],
        _ => Vec::new(),
    }
}

#[test]
fn only_a_signed_and_connected_add_on_hears_what_plays() {
    use banana_host::{ListenEvent, ListenSong};

    let start = |id| ListenEvent::Start {
        id,
        song: ListenSong {
            identity: TrackIdentity::Catalog(
                banana_core::ids::CatalogId::new("1440857781").unwrap(),
            ),
            artist: "Artist".into(),
            title: "Title".into(),
            album: None,
            duration_ms: Some(200_000),
        },
        position_ms: 0,
        ago_ms: 0,
        now_playing: false,
    };
    let signed_in = |out: &[Outbound]| {
        account_of(out, "lastfm").is_some_and(|account| account.state == AccountState::SignedIn)
    };
    for signed in [false, true] {
        let tag = if signed {
            "listen-signed"
        } else {
            "listen-copied"
        };
        let mut harness = Harness::new(tag, &[("lastfm", "lastfm", listener)]);
        std::fs::write(
            harness.folder("lastfm").join(MANIFEST_FILE),
            serde_json::to_vec(&json!({
                "schema": 1, "id": "lastfm", "name": "Last.fm", "version": "0.1.0", "kind": "provider",
                "disclaimer": "Sends what you play to Last.fm.",
                "provider": {"source": "lastfm", "executable": "bin/addon.exe", "capabilities": ["account", "listen"]}
            }))
            .unwrap(),
        )
        .unwrap();
        harness.addons.start(harness.now);
        if signed {
            harness.record_release("lastfm");
        }
        harness.switch("lastfm", true);
        harness.until(signed_in);

        harness.addons.listen(&start(1));
        if !signed {
            // A folder copied in by hand is told nothing. A test build may let it listen, which the next play shows.
            harness.addons = harness.addons.trusting_test_copies(true);
        }
        harness.addons.listen(&start(2));
        harness.addons.listen(&ListenEvent::Pause {
            id: 2,
            position_ms: 9,
        });
        // Not the play it heard the start of.
        harness.addons.listen(&ListenEvent::Resume {
            id: 7,
            position_ms: 9,
        });
        harness.addons.listen(&ListenEvent::End {
            id: 2,
            position_ms: 10,
        });
        let out = harness.until(|out| {
            account_of(out, "lastfm")
                .is_some_and(|account| account.state == AccountState::SignedOut)
        });
        assert_eq!(
            account_of(&out, "lastfm").unwrap().problem,
            Some("reconnect")
        );

        let heard: Vec<_> = harness
            .spy
            .heard
            .lock()
            .unwrap()
            .iter()
            .map(|message| {
                (
                    message["type"].as_str().unwrap().to_owned(),
                    message["id"].clone(),
                )
            })
            .collect();
        let mut expected = vec![
            ("listenStart".to_owned(), json!(2)),
            ("listenPause".to_owned(), json!(2)),
            ("listenEnd".to_owned(), json!(2)),
        ];
        if signed {
            expected.insert(0, ("listenStart".to_owned(), json!(1)));
        }
        assert_eq!(heard, expected, "signed={signed}");
    }
}

const LASTFM_AUTH: &str = "https://www.last.fm/api/auth?api_key=made-up&token=Ab3-dE6_gH9";
const LOOKALIKE_AUTH: &str = "https://www.last.fm.example.test/api/auth?token=Ab3-dE6_gH9";

/// A Last.fm add-on whose sign-in waits at `url` until it is cancelled.
fn lastfm_sign_in(message: &Value, url: &str) -> Vec<Value> {
    let id = message["id"].as_u64().unwrap_or_default();
    let action = message["action"].as_str().unwrap_or_default();
    match message["type"].as_str() {
        Some("hello") => {
            vec![json!({"type": "hello", "protocol": 1, "capabilities": ["account", "listen"]})]
        }
        Some("account") if action == "signIn" || (action == "status" && id > 1) => {
            vec![json!({"type": "account", "id": id, "signedIn": false, "authUrl": url})]
        }
        Some("account") => vec![json!({"type": "account", "id": id, "signedIn": false})],
        _ => Vec::new(),
    }
}

fn lastfm_waits(message: &Value) -> Vec<Value> {
    lastfm_sign_in(message, LASTFM_AUTH)
}

fn lastfm_lookalike(message: &Value) -> Vec<Value> {
    lastfm_sign_in(message, LOOKALIKE_AUTH)
}

#[test]
fn only_the_signed_last_fm_add_on_opens_last_fm_s_own_page_without_a_click() {
    let account =
        |state| move |out: &[Outbound]| account_of(out, "lastfm").is_some_and(|a| a.state == state);
    for (tag, behavior, signed, opens) in [
        ("lastfm-auto", lastfm_waits as Behavior, true, true),
        ("lastfm-copied", lastfm_waits, false, false),
        ("lastfm-lookalike", lastfm_lookalike, true, false),
    ] {
        let mut harness = Harness::new(tag, &[("lastfm", "lastfm", behavior)]);
        std::fs::write(
            harness.folder("lastfm").join(MANIFEST_FILE),
            serde_json::to_vec(&json!({
                "schema": 1, "id": "lastfm", "name": "Last.fm", "version": "0.1.0", "kind": "provider",
                "disclaimer": "Sends what you play to Last.fm.",
                "provider": {"source": "lastfm", "executable": "bin/addon.exe", "capabilities": ["account", "listen"]}
            }))
            .unwrap(),
        )
        .unwrap();
        harness.addons.start(harness.now);
        if signed {
            harness.record_release("lastfm");
        }
        harness.switch("lastfm", true);
        harness.until(account(AccountState::SignedOut));
        harness.request(AddonRequest::Account {
            id: "lastfm".into(),
            sign_in: true,
        });
        let out = harness.until(account(AccountState::SigningIn));
        let url = account_of(&out, "lastfm").unwrap().url.clone().unwrap();
        harness.request(AddonRequest::OpenSignIn {
            id: "lastfm".into(),
            auto: true,
        });
        assert_eq!(
            harness.addons.take_sign_in_link(),
            opens.then(|| url.clone()),
            "{tag}"
        );
        // A click on Open link opens it in every case.
        harness.request(AddonRequest::OpenSignIn {
            id: "lastfm".into(),
            auto: false,
        });
        assert_eq!(harness.addons.take_sign_in_link(), Some(url), "{tag}");
    }
}

#[test]
fn last_fm_s_sign_in_page_is_its_own_host_and_path_only() {
    assert!(is_lastfm_sign_in(LASTFM_AUTH));
    assert!(is_lastfm_sign_in("https://WWW.LAST.FM/api/auth"));
    for url in [
        LOOKALIKE_AUTH,
        "http://www.last.fm/api/auth?token=x",
        "https://last.fm/api/auth?token=x",
        "https://www.last.fm:8443/api/auth?token=x",
        "https://user@www.last.fm/api/auth?token=x",
        "https://www.last.fm@example.test/api/auth?token=x",
        "https://example.test/www.last.fm/api/auth",
        "https://www.last.fm/api/authorize?token=x",
        "https://www.last.fm/api/auth/../../settings",
        "https://www.last.fm/settings?next=/api/auth",
    ] {
        assert!(!is_lastfm_sign_in(url), "{url}");
    }
}
