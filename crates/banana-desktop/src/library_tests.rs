use crate::tests::PATIENCE;
use crate::{
    art::{ArtKey, ArtKind, ArtSource, serve_art},
    config::test_pick_folder,
    core_thread::{CoreEvent, CoreHandle, CoreMsg, RequestGate, SCAN_REQUEST_DEBOUNCE},
    library_host::{self, LibraryRequest},
    library_worker::*,
};
use banana_audio::PathResolver;
use banana_core::ids::LocalId;
use banana_host::{HostMode, Router, ShellRequest};
use banana_ipc::{Inbound, LibMode, Outbound, ScanStatus, Skipped};
use banana_library::{ArtIndex, PathIndex, ScanCache, ScanOptions, ScanOutput, scan};
use banana_playback::{FakePlaybackEngine, FakeScript};
use banana_store::{LibraryRoots, MemoryPrefsBackend, Preferences, load_roots, roots_backend};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = PATIENCE;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("banana-lib-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn art_dir(&self) -> PathBuf {
        self.0.join(ART_DIR_NAME)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixtures_good() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../banana-library/tests/fixtures/good")
}

fn real_scan(art_dir: &Path) -> ScanOutput {
    scan(
        &[fixtures_good()],
        &ScanCache::default(),
        art_dir,
        &AtomicBool::new(false),
        |_| {},
    )
}

// ---- A scanner the tests steer -------------------------------------------

enum Step {
    /// Return `output` at once.
    Finish,
    /// Wait for the cancel flag, then return a cancelled, partial output.
    Block,
    /// Report this many progress ticks, then return `output`.
    Ticks(u32),
    Panic,
}

struct FakeScanner {
    steps: Mutex<VecDeque<Step>>,
    output: ScanOutput,
    calls: Mutex<Vec<Vec<PathBuf>>>,
    /// The choices each scan was started with, in order.
    options: Mutex<Vec<ScanOptions>>,
    started: Mutex<mpsc::Sender<()>>,
}

impl FakeScanner {
    fn new(steps: Vec<Step>, output: ScanOutput) -> (Arc<Self>, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::channel();
        let scanner = Arc::new(Self {
            steps: Mutex::new(steps.into()),
            output,
            calls: Mutex::default(),
            options: Mutex::default(),
            started: Mutex::new(tx),
        });
        (scanner, rx)
    }

    fn calls(&self) -> Vec<Vec<PathBuf>> {
        self.calls.lock().unwrap().clone()
    }

    fn options(&self) -> Vec<ScanOptions> {
        self.options.lock().unwrap().clone()
    }
}

impl Scanner for FakeScanner {
    fn scan_with(
        &self,
        roots: &[PathBuf],
        previous: &ScanCache,
        art_dir: &Path,
        cancel: &AtomicBool,
        options: ScanOptions,
        progress: &mut dyn FnMut(u32),
    ) -> ScanOutput {
        self.options.lock().unwrap().push(options);
        self.scan(roots, previous, art_dir, cancel, progress)
    }

    fn scan(
        &self,
        roots: &[PathBuf],
        _previous: &ScanCache,
        _art_dir: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u32),
    ) -> ScanOutput {
        self.calls.lock().unwrap().push(roots.to_vec());
        let _ = self.started.lock().unwrap().send(());
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Step::Finish);
        match step {
            Step::Finish => self.output.clone(),
            Step::Ticks(count) => {
                for found in 1..=count {
                    progress(found);
                }
                self.output.clone()
            }
            Step::Block => {
                let deadline = Instant::now() + WAIT;
                while !cancel.load(Ordering::Acquire) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(1));
                }
                ScanOutput {
                    cancelled: true,
                    ..ScanOutput::default()
                }
            }
            Step::Panic => panic!("scripted scan panic"),
        }
    }
}

fn worker_with(
    scanner: Arc<dyn Scanner>,
    scratch: &Scratch,
) -> (LibraryWorker, mpsc::Receiver<WorkerEvent>) {
    let (tx, rx) = mpsc::channel();
    let worker = LibraryWorker::spawn(
        scanner,
        scratch.0.clone(),
        scratch.art_dir(),
        move |event| tx.send(event).is_ok(),
    )
    .unwrap();
    (worker, rx)
}

fn no_more(rx: &mpsc::Receiver<WorkerEvent>) {
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "no further events expected"
    );
}

// ---- Throttle and worker --------------------------------------------------

#[test]
fn progress_is_let_through_once_per_interval() {
    let start = Instant::now();
    let mut throttle = Throttle::new(PROGRESS_INTERVAL);
    assert_eq!(PROGRESS_INTERVAL, Duration::from_millis(250));
    assert!(throttle.admit(start), "the first report goes out at once");
    assert!(!throttle.admit(start));
    assert!(!throttle.admit(start + Duration::from_millis(249)));
    assert!(throttle.admit(start + Duration::from_millis(250)));
    assert!(!throttle.admit(start + Duration::from_millis(499)));
    assert!(throttle.admit(start + Duration::from_millis(500)));
    // A clock that steps back never lets a report through early.
    assert!(!throttle.admit(start));
}

#[test]
fn a_rescan_cancels_the_running_scan_and_only_the_newest_reports() {
    let scratch = Scratch::new("rescan");
    let (scanner, started) =
        FakeScanner::new(vec![Step::Block, Step::Finish], ScanOutput::default());
    let (worker, events) = worker_with(scanner.clone(), &scratch);

    let first = worker.start(vec![PathBuf::from("C:\\one")], ScanCache::default());
    started.recv_timeout(WAIT).unwrap();
    let second = worker.start(vec![PathBuf::from("C:\\two")], ScanCache::default());
    assert_eq!((first, second), (1, 2));

    match events.recv_timeout(WAIT).unwrap() {
        WorkerEvent::Done { generation, output } => {
            assert_eq!(generation, 2);
            assert!(!output.cancelled);
        }
        other => panic!("unexpected {other:?}"),
    }
    // The cancelled first scan is stale and never reported.
    no_more(&events);
    assert_eq!(
        scanner.calls(),
        vec![
            vec![PathBuf::from("C:\\one")],
            vec![PathBuf::from("C:\\two")]
        ]
    );
}

#[test]
fn an_explicit_cancel_still_reports_the_cancelled_scan() {
    let scratch = Scratch::new("cancel");
    let (scanner, started) = FakeScanner::new(vec![Step::Block], ScanOutput::default());
    let (worker, events) = worker_with(scanner, &scratch);
    let generation = worker.start(vec![PathBuf::from("C:\\one")], ScanCache::default());
    started.recv_timeout(WAIT).unwrap();
    worker.cancel();
    match events.recv_timeout(WAIT).unwrap() {
        WorkerEvent::Done {
            generation: reported,
            output,
        } => {
            assert_eq!(reported, generation);
            assert!(output.cancelled);
        }
        other => panic!("unexpected {other:?}"),
    }
    // A cancelled scan writes no cache.
    assert!(!scratch.0.join("library-cache.json").exists());
}

#[test]
fn a_burst_of_progress_becomes_one_report_and_the_cache_is_saved_before_done() {
    let scratch = Scratch::new("progress");
    let (scanner, _started) = FakeScanner::new(vec![Step::Ticks(500)], ScanOutput::default());
    let (worker, events) = worker_with(scanner, &scratch);
    let generation = worker.start(vec![PathBuf::from("C:\\one")], ScanCache::default());

    match events.recv_timeout(WAIT).unwrap() {
        WorkerEvent::Progress {
            generation: reported,
            found,
        } => assert_eq!((reported, found), (generation, 1)),
        other => panic!("unexpected {other:?}"),
    }
    match events.recv_timeout(WAIT).unwrap() {
        WorkerEvent::Done { output, .. } => assert!(!output.cancelled),
        other => panic!("unexpected {other:?}"),
    }
    assert!(scratch.0.join("library-cache.json").is_file());
    no_more(&events);
}

#[test]
fn a_panicking_scan_is_contained_and_the_worker_keeps_working() {
    let scratch = Scratch::new("panic");
    let (scanner, _started) =
        FakeScanner::new(vec![Step::Panic, Step::Finish], ScanOutput::default());
    let (worker, events) = worker_with(scanner, &scratch);

    worker.start(vec![PathBuf::from("C:\\one")], ScanCache::default());
    assert!(
        matches!(
            events.recv_timeout(WAIT).unwrap(),
            WorkerEvent::Failed { generation: 1 }
        ),
        "a panic is reported as a failure and keeps the old library"
    );
    worker.start(vec![PathBuf::from("C:\\one")], ScanCache::default());
    match events.recv_timeout(WAIT).unwrap() {
        WorkerEvent::Done { output, .. } => assert!(!output.cancelled),
        other => panic!("unexpected {other:?}"),
    }
}

// ---- Indexes: artwork and audio resolve through one object ----------------

#[test]
fn a_real_scan_feeds_the_art_route_and_the_audio_resolver() {
    let scratch = Scratch::new("indexes");
    let out = real_scan(&scratch.art_dir());
    assert!(!out.paths.is_empty(), "the good fixtures scan");
    let ids: Vec<String> = out
        .library
        .songs
        .iter()
        .map(|song| song.id.clone())
        .collect();
    let song_count = out.paths.len();
    let indexes = Indexes::new();
    assert_eq!(indexes.song_count(), 0);

    // Nothing resolves before the first swap.
    let first = LocalId::parse(&ids[0]).unwrap();
    assert!(indexes.resolve(&first).is_none());

    indexes.swap(out.paths, out.art);
    assert_eq!(indexes.song_count(), song_count);
    for id in &ids {
        let path = indexes.resolve(&LocalId::parse(id).unwrap()).unwrap();
        assert!(path.starts_with(fixtures_good().canonicalize().unwrap()) || path.is_file());
    }
    let unknown = LocalId::from_bytes([0xee; 16]);
    assert!(indexes.resolve(&unknown).is_none());

    // A listed image is served with its stored type and a key under the other type is a miss.
    // A file that is on disk but not in the scan index is never served.
    let mut served = 0;
    for entry in fs::read_dir(scratch.art_dir()).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        let (hex, ext) = name.split_once('.').unwrap();
        let (kind, other) = match ext {
            "jpg" => (ArtKind::Jpeg, ArtKind::Png),
            "png" => (ArtKind::Png, ArtKind::Jpeg),
            _ => continue,
        };
        let uri = format!("banana://localhost/art/{hex}.{ext}");
        let key = ArtKey::from_bytes(decode_hex(hex));
        let Some(body) = serve_art(&*indexes, "GET", &uri) else {
            assert!(indexes.lookup(&key, kind).is_none());
            continue;
        };
        assert_eq!(body.bytes, fs::read(&path).unwrap());
        assert_eq!(indexes.lookup(&key, kind).map(|file| file.kind), Some(kind));
        assert!(indexes.lookup(&key, other).is_none());
        served += 1;
    }
    assert!(served > 0, "the fixtures carry embedded covers");
    assert_eq!(indexes.art_count(), served);

    // A route that is not in the scan is a miss, even with a real file name shape.
    let missing = format!("banana://localhost/art/{}.jpg", "0".repeat(32));
    assert!(serve_art(&*indexes, "GET", &missing).is_none());

    // Clearing the table stops the art route at once; songs stay.
    indexes.clear_art();
    assert_eq!(indexes.art_count(), 0);
    assert_eq!(indexes.song_count(), song_count);

    indexes.swap(PathIndex::default(), ArtIndex::default());
    assert!(indexes.resolve(&first).is_none());
}

fn decode_hex(hex: &str) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    for (slot, pair) in bytes.iter_mut().zip(hex.as_bytes().chunks_exact(2)) {
        *slot = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    }
    bytes
}

// ---- Clearing the art cache ----------------------------------------------

#[test]
fn clearing_the_art_cache_removes_only_files_in_the_art_folder() {
    let scratch = Scratch::new("clear");
    let art = scratch.art_dir();
    fs::create_dir_all(art.join("nested")).unwrap();
    fs::write(art.join("a.jpg"), b"a").unwrap();
    fs::write(art.join("b.png"), b"b").unwrap();
    fs::write(art.join("nested").join("keep.txt"), b"k").unwrap();
    fs::write(scratch.0.join("prefs.json"), b"{}").unwrap();
    fs::write(scratch.0.join("library.json"), b"{}").unwrap();

    clear_art_dir(&art).unwrap();
    assert!(!art.join("a.jpg").exists() && !art.join("b.png").exists());
    assert!(
        art.join("nested").join("keep.txt").exists(),
        "sub-folders are left alone"
    );
    assert!(art.is_dir());
    assert!(scratch.0.join("prefs.json").exists());
    assert!(scratch.0.join("library.json").exists());

    // A missing folder is fine.
    fs::remove_dir_all(&art).unwrap();
    clear_art_dir(&art).unwrap();
}

#[test]
fn only_a_folder_named_art_can_be_cleared() {
    let scratch = Scratch::new("clearname");
    let other = scratch.0.join("music");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("song.flac"), b"s").unwrap();
    assert!(clear_art_dir(&other).is_err());
    assert!(clear_art_dir(&scratch.0).is_err());
    assert!(clear_art_dir(Path::new("C:\\")).is_err());
    assert!(other.join("song.flac").exists());
    // A file named `art` is not a folder.
    let file = scratch.0.join("sub").join(ART_DIR_NAME);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"x").unwrap();
    assert!(clear_art_dir(&file).is_err());
    assert!(file.exists());
}

// ---- The runtime ----------------------------------------------------------

fn setup(
    scratch: &Scratch,
    roots: &[&str],
    cache: ScanCache,
    scanner: Arc<dyn Scanner>,
) -> (LibrarySetup, Arc<Indexes>) {
    let indexes = Indexes::new();
    let setup = LibrarySetup {
        roots: LibraryRoots {
            schema: 1,
            roots: roots.iter().map(|root| (*root).to_owned()).collect(),
        },
        roots_store: Box::new(roots_backend(scratch.0.join("library.json"))),
        cache: SavedCache::Read(cache),
        data_dir: scratch.0.clone(),
        art_dir: scratch.art_dir(),
        indexes: Arc::clone(&indexes),
        scanner,
        scan_options: ScanOptions::default(),
        engine: Box::new(|_| Box::new(FakePlaybackEngine::new(FakeScript::default()))),
    };
    (setup, indexes)
}

fn saved_roots(scratch: &Scratch) -> Vec<String> {
    load_roots(&roots_backend(scratch.0.join("library.json")))
        .0
        .roots
}

#[test]
fn start_up_installs_the_cached_library_then_rescans_the_saved_folders() {
    let scratch = Scratch::new("startup");
    let first = real_scan(&scratch.art_dir());
    let songs = first.library.songs.len();
    let song_paths = first.paths.len();
    let art = first.art.len();
    let root = fixtures_good().to_str().unwrap().to_owned();

    let (scanner, started) = FakeScanner::new(vec![], ScanOutput::default());
    let (mut setup, indexes) = setup(&scratch, &[&root], ScanCache::default(), scanner.clone());
    // As the app starts: read from its file on a thread of its own.
    first.cache.save(&scratch.0).unwrap();
    setup.cache = SavedCache::load(&scratch.0);
    let (tx, events) = mpsc::channel();
    let mut runtime = LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();

    // The cached snapshot is live before any scan result arrives.
    let library = runtime
        .take_initial()
        .expect("the cache matches the saved folders");
    assert_eq!(library.songs.len(), songs);
    assert_eq!(indexes.song_count(), song_paths);
    assert_eq!(indexes.art_count(), art);
    assert!(runtime.take_initial().is_none(), "only once");

    // And a background rescan starts over the saved folders.
    started.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        WorkerEvent::Done { .. }
    ));
    assert_eq!(scanner.calls(), vec![vec![PathBuf::from(&root)]]);
}

#[test]
fn no_saved_folders_means_no_scan_and_no_initial_library() {
    let scratch = Scratch::new("noroots");
    let (scanner, _started) = FakeScanner::new(vec![], ScanOutput::default());
    let (setup, indexes) = setup(&scratch, &[], ScanCache::default(), scanner.clone());
    let (tx, events) = mpsc::channel();
    let mut runtime = LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();
    assert!(runtime.take_initial().is_none());
    assert_eq!(indexes.song_count(), 0);
    no_more(&events);
    assert!(scanner.calls().is_empty());
}

#[test]
fn adding_and_removing_folders_saves_the_list_and_rescans() {
    let scratch = Scratch::new("roots");
    let (scanner, started) = FakeScanner::new(vec![], ScanOutput::default());
    let (setup, _indexes) = setup(&scratch, &[], ScanCache::default(), scanner.clone());
    let (tx, _events) = mpsc::channel();
    let mut runtime = LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();

    assert_eq!(runtime.add_root("C:\\Music".into()), RootsOutcome::Saved);
    assert_eq!(saved_roots(&scratch), ["C:\\Music"]);
    started.recv_timeout(WAIT).unwrap();

    // A repeat changes nothing and does not rescan.
    assert_eq!(
        runtime.add_root("C:\\Music".into()),
        RootsOutcome::Unchanged
    );
    assert_eq!(runtime.add_root("D:\\More".into()), RootsOutcome::Saved);
    assert_eq!(saved_roots(&scratch), ["C:\\Music", "D:\\More"]);

    assert_eq!(runtime.remove_root(5), RootsOutcome::Unchanged);
    assert_eq!(runtime.remove_root(0), RootsOutcome::Saved);
    assert_eq!(runtime.roots(), ["D:\\More"]);
    assert_eq!(saved_roots(&scratch), ["D:\\More"]);
    assert_eq!(runtime.remove_root(0), RootsOutcome::Saved);
    assert!(saved_roots(&scratch).is_empty());
}

#[test]
fn the_folder_list_stops_at_sixteen() {
    let scratch = Scratch::new("cap");
    let (scanner, _started) = FakeScanner::new(vec![], ScanOutput::default());
    let (setup, _indexes) = setup(&scratch, &[], ScanCache::default(), scanner);
    let (tx, _events) = mpsc::channel();
    let mut runtime = LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();
    for n in 0..16 {
        assert_eq!(
            runtime.add_root(format!("C:\\Music{n}")),
            RootsOutcome::Saved
        );
    }
    assert_eq!(
        runtime.add_root("C:\\One more".into()),
        RootsOutcome::Unchanged
    );
    assert_eq!(runtime.roots().len(), 16);
    assert_eq!(saved_roots(&scratch).len(), 16);
}

#[test]
fn a_failed_write_still_applies_the_list_for_this_run() {
    let scratch = Scratch::new("savefail");
    // `library.json` is a folder, so the atomic write cannot replace it.
    fs::create_dir_all(scratch.0.join("library.json")).unwrap();
    let (scanner, started) = FakeScanner::new(vec![], ScanOutput::default());
    let (setup, _indexes) = setup(&scratch, &[], ScanCache::default(), scanner.clone());
    let (tx, _events) = mpsc::channel();
    let mut runtime = LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();

    assert_eq!(
        runtime.add_root("C:\\Music".into()),
        RootsOutcome::SaveFailed
    );
    assert_eq!(runtime.roots(), ["C:\\Music"]);
    started.recv_timeout(WAIT).unwrap();
    assert_eq!(scanner.calls(), vec![vec![PathBuf::from("C:\\Music")]]);
}

#[test]
fn a_finished_scan_swaps_the_indexes_and_a_cancelled_one_does_not() {
    let scratch = Scratch::new("finish");
    let (scanner, _started) = FakeScanner::new(vec![], ScanOutput::default());
    let (setup, indexes) = setup(&scratch, &[], ScanCache::default(), scanner);
    let (tx, _events) = mpsc::channel();
    let mut runtime = LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();

    let mut cancelled = real_scan(&scratch.art_dir());
    let songs = cancelled.library.songs.len();
    let full = cancelled.clone();
    cancelled.cancelled = true;
    assert!(matches!(
        runtime.finish_scan(cancelled),
        ScanResult::Cancelled
    ));
    assert_eq!(indexes.song_count(), 0, "the previous library stays");

    match runtime.finish_scan(full) {
        ScanResult::Ready { library, .. } => assert_eq!(library.songs.len(), songs),
        ScanResult::Cancelled => panic!("a complete scan is applied"),
    }
    assert!(indexes.song_count() > 0);
}

#[test]
fn clearing_the_art_cache_empties_the_table_deletes_files_and_rescans() {
    let scratch = Scratch::new("clearruntime");
    let first = real_scan(&scratch.art_dir());
    let root = fixtures_good().to_str().unwrap().to_owned();
    let (scanner, started) = FakeScanner::new(vec![], ScanOutput::default());
    let (setup, indexes) = setup(&scratch, &[&root], first.cache, scanner.clone());
    let (tx, _events) = mpsc::channel();
    let mut runtime = LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();
    started.recv_timeout(WAIT).unwrap();
    assert!(indexes.art_count() > 0);
    fs::write(scratch.0.join("prefs.json"), b"{}").unwrap();

    runtime.clear_art().unwrap();
    assert_eq!(indexes.art_count(), 0);
    assert_eq!(fs::read_dir(scratch.art_dir()).unwrap().count(), 0);
    assert!(scratch.0.join("prefs.json").exists());
    started.recv_timeout(WAIT).unwrap();
    assert_eq!(scanner.calls().len(), 2, "a rescan rebuilds the art");
}

// ---- On the core thread ---------------------------------------------------

fn start_core(
    scratch: &Scratch,
    roots: &[&str],
    cache: ScanCache,
    scanner: Arc<dyn Scanner>,
) -> (
    CoreHandle,
    thread::JoinHandle<()>,
    mpsc::Receiver<CoreEvent>,
    Arc<Indexes>,
) {
    let (library, indexes) = setup(scratch, roots, cache, scanner);
    let (events_tx, events) = mpsc::channel();
    let (core, worker) = CoreHandle::spawn_with_library(
        HostMode::Demo,
        Preferences::default(),
        Box::new(MemoryPrefsBackend::default()),
        Some(library),
        move |event| events_tx.send(event).is_ok(),
        |_| {},
    )
    .unwrap();
    (core, worker, events, indexes)
}

/// The next folder-picker request, skipping deliveries.
fn next_pick(events: &mpsc::Receiver<CoreEvent>) -> Vec<String> {
    loop {
        if let CoreEvent::PickFolder { roots } = events.recv_timeout(WAIT).unwrap() {
            return roots;
        }
    }
}

/// The first settings snapshot, from here on, that `wanted` accepts.
fn wait_settings(
    events: &mpsc::Receiver<CoreEvent>,
    wanted: impl Fn(&banana_ipc::SettingsSnapshot) -> bool,
) -> banana_ipc::SettingsSnapshot {
    loop {
        if let CoreEvent::Deliver(messages) = events.recv_timeout(WAIT).unwrap() {
            for message in messages {
                if let Outbound::Settings(settings) = message
                    && wanted(&settings)
                {
                    return settings;
                }
            }
        }
    }
}

#[test]
fn the_page_gets_the_color_themes_of_the_data_folder() {
    let scratch = Scratch::new("themes");
    let dir = scratch.0.join(crate::themes::THEMES_DIR).join("sea");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("theme.json"),
        r##"{"id":"sea","name":"Sea","author":"A","version":"1","base":"light","colors":{"--accent":"#5FD3C4"}}"##,
    )
    .unwrap();
    let (scanner, _started) = FakeScanner::new(vec![], ScanOutput::default());
    let (core, worker, events, _indexes) = start_core(&scratch, &[], ScanCache::default(), scanner);
    let ask = || loop {
        core.send(ui_frame("requestThemes", json!({}))).unwrap();
        if let CoreEvent::Deliver(messages) = events.recv_timeout(WAIT).unwrap()
            && let Some(message) = messages
                .iter()
                .find(|message| matches!(message, Outbound::Themes(_)))
        {
            return serde_json::to_value(message).unwrap();
        }
    };
    assert_eq!(
        ask(),
        json!({"op": "themes", "payload": {
            "themes": [{"id": "sea", "name": "Sea", "author": "A", "version": "1", "base": "light",
                "colors": {"--accent": "#5fd3c4"}}],
            "refused": [], "more": false
        }})
    );
    core.shutdown().unwrap();
    worker.join().unwrap();
}

#[test]
fn the_page_can_ask_for_the_themes_folder_but_never_name_one() {
    let scratch = Scratch::new("themes-folder");
    let (scanner, _started) = FakeScanner::new(vec![], ScanOutput::default());
    let (core, worker, events, _indexes) = start_core(&scratch, &[], ScanCache::default(), scanner);
    let opens = |window: Duration| {
        let end = Instant::now() + window;
        let mut count = 0;
        while let Ok(event) = events.recv_timeout(end.saturating_duration_since(Instant::now())) {
            count += usize::from(matches!(event, CoreEvent::OpenThemesFolder));
        }
        count
    };
    core.send(ui_frame("openThemesFolder", json!({"path": "C:\\Windows"})))
        .unwrap();
    assert_eq!(opens(Duration::from_millis(400)), 0);
    core.send(ui_frame("openThemesFolder", json!({}))).unwrap();
    assert_eq!(opens(Duration::from_millis(400)), 1);
    core.shutdown().unwrap();
    worker.join().unwrap();

    // The desktop makes its own folder when it isn't there, and leaves what is in it alone.
    let dir = scratch.0.join(crate::themes::THEMES_DIR);
    assert!(!dir.exists());
    assert_eq!(crate::themes::folder(&scratch.0).unwrap(), dir);
    fs::write(dir.join("mine.txt"), "x").unwrap();
    assert_eq!(crate::themes::folder(&scratch.0).unwrap(), dir);
    assert!(dir.join("mine.txt").exists());
}

fn count_picks(events: &mpsc::Receiver<CoreEvent>, window: Duration) -> usize {
    let deadline = Instant::now() + window;
    let mut picks = 0;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(CoreEvent::PickFolder { .. }) => picks += 1,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    picks
}

fn ui_frame(op: &str, payload: Value) -> CoreMsg {
    let body =
        serde_json::to_vec(&json!({"v": 1, "id": 9, "sender": "ui", "op": op, "payload": payload}))
            .unwrap();
    let mut frame = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
    frame.extend_from_slice(&body);
    CoreMsg::Frame(banana_ipc::Sender::Ui, frame)
}

#[test]
fn the_core_thread_runs_the_folder_lifecycle() {
    let scratch = Scratch::new("core");
    let out = real_scan(&scratch.art_dir());
    let expected_songs = out.paths.len();
    let expected_skipped = out.skipped;
    let (scanner, _started) = FakeScanner::new(vec![], out);
    let (core, worker, events, indexes) =
        start_core(&scratch, &[], ScanCache::default(), scanner.clone());

    // No saved folders: the host starts in Demo and the page asks for the picker.
    core.send(CoreMsg::Library(LibraryRequest::PickFolder))
        .unwrap();
    assert!(next_pick(&events).is_empty());
    core.send(CoreMsg::PickerClosed).unwrap();

    // The main thread validated a pick: the host switches to Local, shows the
    // scan, and the finished scan fills the indexes and publishes Idle.
    let root = fixtures_good().to_str().unwrap().to_owned();
    core.send(CoreMsg::RootAdded(root.clone())).unwrap();
    let scanning = wait_settings(&events, |settings| {
        settings.mode == LibMode::Local && settings.folders.len() == 1
    });
    assert_eq!(scanning.folders[0].as_str(), root);
    let idle = wait_settings(
        &events,
        |settings| matches!(settings.scan, ScanStatus::Idle { songs, .. } if songs > 0),
    );
    assert_eq!(
        idle.scan,
        ScanStatus::Idle {
            songs: u32::try_from(expected_songs).unwrap(),
            skipped: expected_skipped
        }
    );
    assert_eq!(indexes.song_count(), expected_songs);
    assert!(indexes.art_count() > 0);
    assert_eq!(saved_roots(&scratch), std::slice::from_ref(&root));
    assert!(scratch.0.join("library-cache.json").is_file());

    // The picker now sees the saved list.
    core.send(CoreMsg::Library(LibraryRequest::PickFolder))
        .unwrap();
    assert_eq!(next_pick(&events), [root]);
    core.send(CoreMsg::PickerClosed).unwrap();

    // Clear the art cache: files and table go, a rescan refills them.
    core.send(CoreMsg::Library(LibraryRequest::ClearArtCache))
        .unwrap();
    wait_until(|| scanner.calls().len() >= 2);
    wait_until(|| indexes.art_count() > 0);

    // Remove the last folder: the list is saved empty and the host returns to Demo.
    core.send(CoreMsg::Library(LibraryRequest::RemoveFolder(0)))
        .unwrap();
    let demo = wait_settings(&events, |settings| settings.mode == LibMode::Demo);
    assert!(demo.folders.is_empty());
    wait_until(|| saved_roots(&scratch).is_empty());

    core.shutdown().unwrap();
    worker.join().unwrap();
}

/// Eight pages for each tick alone would keep a listener with 20,000 songs waiting for almost four seconds.
#[test]
fn a_big_library_goes_out_between_the_ticks() {
    let scratch = Scratch::new("pages");
    let mut found = real_scan(&scratch.art_dir());
    let mut song = found.library.songs[0].clone();
    song.genre_names = vec!["a long genre ".repeat(80).into()];
    found.library.songs = vec![song; 4_000];
    let (scanner, _started) = FakeScanner::new(vec![], found);
    let root = fixtures_good().to_str().unwrap().to_owned();
    let (library, _) = setup(&scratch, &[&root], ScanCache::default(), scanner);
    let ticks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&ticks);
    let (events_tx, events) = mpsc::channel();
    let (core, worker) = CoreHandle::spawn_with_library(
        HostMode::Demo,
        Preferences::default(),
        Box::new(MemoryPrefsBackend::default()),
        Some(library),
        move |event| events_tx.send(event).is_ok(),
        move |_| {
            counted.fetch_add(1, Ordering::Relaxed);
        },
    )
    .unwrap();
    wait_settings(&events, |settings| {
        matches!(settings.scan, ScanStatus::Idle { songs: 4_000, .. })
    });

    let before = ticks.load(Ordering::Relaxed);
    core.send(ui_frame("requestLibrary", json!({}))).unwrap();
    let mut pages = 0;
    let mut done = false;
    while !done {
        let CoreEvent::Deliver(messages) = events.recv_timeout(WAIT).unwrap() else {
            continue;
        };
        for message in messages {
            if let Outbound::LibraryPage { seq, last, .. } = message {
                assert_eq!(seq, pages);
                pages += 1;
                done = last;
            }
        }
    }
    // A slow PC may run a tick in every turn. Even then each turn also takes eight pages of its own along.
    let ticks = ticks.load(Ordering::Relaxed) - before;
    assert!(pages > 80, "{pages} pages");
    assert!(
        ticks <= pages as usize / 16 + 2,
        "{ticks} ticks for {pages} pages"
    );

    core.shutdown().unwrap();
    worker.join().unwrap();
}

#[test]
fn page_requests_reach_the_shell_and_repeats_are_dropped() {
    let scratch = Scratch::new("pagerequests");
    let root = fixtures_good().to_str().unwrap().to_owned();
    let (scanner, started) = FakeScanner::new(vec![], ScanOutput::default());
    let (core, worker, events, _indexes) =
        start_core(&scratch, &[&root], ScanCache::default(), scanner.clone());
    started.recv_timeout(WAIT).unwrap(); // the start-up rescan

    // Saved folders start the host in Local mode with a scan showing.
    let settings = wait_settings(&events, |_| true);
    assert_eq!(settings.mode, LibMode::Local);

    // addFolder asks for the picker once, however often the page asks.
    for _ in 0..3 {
        core.send(ui_frame("addFolder", json!({}))).unwrap();
    }
    assert_eq!(next_pick(&events), std::slice::from_ref(&root));
    assert_eq!(count_picks(&events, Duration::from_millis(300)), 0);
    // After the dialog closes the next request is served.
    core.send(CoreMsg::PickerClosed).unwrap();
    core.send(ui_frame("addFolder", json!({}))).unwrap();
    assert_eq!(next_pick(&events), [root]);
    core.send(CoreMsg::PickerClosed).unwrap();

    // Two rescans in a burst start one scan.
    core.send(ui_frame("rescan", json!({}))).unwrap();
    core.send(ui_frame("rescan", json!({}))).unwrap();
    started.recv_timeout(WAIT).unwrap();
    assert!(started.recv_timeout(Duration::from_millis(300)).is_err());
    assert_eq!(scanner.calls().len(), 2);

    // Two cache clears in a burst start one scan as well.
    core.send(ui_frame("clearArtCache", json!({}))).unwrap();
    core.send(ui_frame("clearArtCache", json!({}))).unwrap();
    started.recv_timeout(WAIT).unwrap();
    assert!(started.recv_timeout(Duration::from_millis(300)).is_err());
    assert_eq!(scanner.calls().len(), 3);

    // An index that is not in the list is refused by the host and changes nothing.
    core.send(ui_frame("removeFolder", json!({"index": 5})))
        .unwrap();
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            CoreEvent::Deliver(messages)
                if messages.iter().any(|message| {
                    matches!(
                        message,
                        Outbound::Error {
                            code: banana_ipc::IpcError::Bounds
                        }
                    )
                }) =>
            {
                break;
            }
            _ => {}
        }
    }
    assert_eq!(saved_roots(&scratch).len(), 0, "nothing was ever saved");

    core.shutdown().unwrap();
    worker.join().unwrap();
}

#[test]
fn without_a_library_the_new_messages_do_nothing() {
    let (events_tx, events) = mpsc::channel();
    let (core, worker) = CoreHandle::spawn(
        HostMode::Demo,
        move |event| crate::tests::feature_status(&event) || events_tx.send(event).is_ok(),
        |_| {},
    )
    .unwrap();
    core.send(CoreMsg::RootAdded("C:\\Music".into())).unwrap();
    core.send(CoreMsg::Library(LibraryRequest::PickFolder))
        .unwrap();
    core.send(CoreMsg::Library(LibraryRequest::ClearArtCache))
        .unwrap();
    core.send(CoreMsg::PickerClosed).unwrap();
    assert!(events.recv_timeout(Duration::from_millis(400)).is_err());
    core.shutdown().unwrap();
    worker.join().unwrap();
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        thread::sleep(Duration::from_millis(5));
    }
}

// ---- The artwork choice ---------------------------------------------------

#[test]
fn the_runtime_starts_every_scan_with_the_artwork_choice_it_was_given() {
    let scratch = Scratch::new("artchoice");
    let root = fixtures_good().to_str().unwrap().to_owned();
    let (scanner, started) = FakeScanner::new(vec![], ScanOutput::default());
    let (mut setup, _indexes) = setup(&scratch, &[&root], ScanCache::default(), scanner.clone());
    setup.scan_options = ScanOptions {
        prefer_embedded: false,
    };
    let (tx, events) = mpsc::channel();
    let runtime = LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();
    started.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        WorkerEvent::Done { .. }
    ));
    let mut runtime = runtime;
    runtime.rescan();
    started.recv_timeout(WAIT).unwrap();
    runtime.set_scan_options(ScanOptions {
        prefer_embedded: true,
    });
    assert_eq!(
        scanner.options().len(),
        2,
        "setting the choice starts no scan by itself"
    );
    runtime.rescan();
    started.recv_timeout(WAIT).unwrap();
    assert_eq!(
        scanner
            .options()
            .iter()
            .map(|options| options.prefer_embedded)
            .collect::<Vec<_>>(),
        [false, false, true]
    );
}

#[test]
fn changing_the_artwork_choice_in_the_page_scans_again_with_the_new_choice_even_in_a_burst() {
    let scratch = Scratch::new("artcore");
    let root = fixtures_good().to_str().unwrap().to_owned();
    let (scanner, started) = FakeScanner::new(vec![], ScanOutput::default());
    let (core, worker, events, _indexes) =
        start_core(&scratch, &[&root], ScanCache::default(), scanner.clone());
    started.recv_timeout(WAIT).unwrap(); // the start-up scan: the cover inside the file first
    let settings = wait_settings(&events, |_| true);
    assert!(settings.prefer_embedded);
    let choice = |value: bool| {
        ui_frame(
            "setSetting",
            json!({"key": "preferEmbedded", "value": value}),
        )
    };
    // Off, then straight back on: both changes scan, because a scan must never use an older choice than the page shows.
    core.send(choice(false)).unwrap();
    started.recv_timeout(WAIT).unwrap();
    core.send(choice(true)).unwrap();
    started.recv_timeout(WAIT).unwrap();
    assert_eq!(
        scanner
            .options()
            .iter()
            .map(|options| options.prefer_embedded)
            .collect::<Vec<_>>(),
        [true, false, true]
    );
    // The same value again changes nothing and scans nothing.
    core.send(choice(true)).unwrap();
    assert!(started.recv_timeout(Duration::from_millis(300)).is_err());
    core.shutdown().unwrap();
    worker.join().unwrap();
}

#[cfg(windows)]
#[test]
fn the_page_switch_starts_and_stops_watching_the_saved_folders_while_the_app_runs() {
    let scratch = Scratch::new("watchcore");
    let music = Scratch::new("watchcore-music");
    let root = music.0.to_str().unwrap().to_owned();
    let (scanner, started) = FakeScanner::new(vec![], ScanOutput::default());
    let (core, worker, events, _indexes) =
        start_core(&scratch, &[&root], ScanCache::default(), scanner.clone());
    started.recv_timeout(WAIT).unwrap(); // the start-up scan
    let settings = wait_settings(&events, |_| true);
    assert!(!settings.watch_folders, "off until the page turns it on");
    let switch =
        |value: bool| ui_frame("setSetting", json!({"key": "watchFolders", "value": value}));
    let song = fs::read_dir(fixtures_good())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "flac"))
        .unwrap();

    // Off: a file added to the folder starts nothing.
    fs::copy(&song, music.0.join("quiet.flac")).unwrap();
    assert!(started.recv_timeout(Duration::from_millis(3500)).is_err());

    // On: the folder is looked at again, and a later change scans without Rescan now.
    core.send(switch(true)).unwrap();
    wait_settings(&events, |settings| settings.watch_folders);
    started.recv_timeout(WAIT).unwrap();
    fs::copy(&song, music.0.join("loud.flac")).unwrap();
    started.recv_timeout(WAIT).unwrap();

    // Off again, live: nothing more starts.
    core.send(switch(false)).unwrap();
    wait_settings(&events, |settings| !settings.watch_folders);
    fs::copy(&song, music.0.join("silent.flac")).unwrap();
    assert!(started.recv_timeout(Duration::from_millis(3500)).is_err());

    core.shutdown().unwrap();
    worker.join().unwrap();
}

// ---- The request gate -----------------------------------------------------

#[test]
fn an_artwork_rescan_is_never_dropped_as_a_repeat() {
    let start = Instant::now();
    let mut gate = RequestGate::default();
    assert!(gate.admit(LibraryRequest::Rescan, start));
    assert!(gate.admit(LibraryRequest::RescanArtwork, start));
    assert!(gate.admit(LibraryRequest::RescanArtwork, start));
    // It does not arm the debounce for the page's own Rescan button either.
    let mut gate = RequestGate::default();
    assert!(gate.admit(LibraryRequest::RescanArtwork, start));
    assert!(gate.admit(LibraryRequest::Rescan, start));
}

#[test]
fn the_gate_lets_one_dialog_through_until_it_closes() {
    let now = Instant::now();
    let mut gate = RequestGate::default();
    assert!(gate.admit(LibraryRequest::PickFolder, now));
    assert!(!gate.admit(LibraryRequest::PickFolder, now));
    assert!(!gate.admit(LibraryRequest::PickFolder, now + Duration::from_secs(60)));
    gate.picker_closed();
    assert!(gate.admit(LibraryRequest::PickFolder, now));
}

#[test]
fn the_gate_debounces_rescans_and_cache_clears() {
    let start = Instant::now();
    let mut gate = RequestGate::default();
    assert_eq!(SCAN_REQUEST_DEBOUNCE, Duration::from_secs(1));
    assert!(gate.admit(LibraryRequest::Rescan, start));
    assert!(!gate.admit(LibraryRequest::Rescan, start));
    assert!(!gate.admit(LibraryRequest::Rescan, start + Duration::from_millis(999)));
    assert!(gate.admit(LibraryRequest::Rescan, start + SCAN_REQUEST_DEBOUNCE));

    let mut gate = RequestGate::default();
    assert!(gate.admit(LibraryRequest::ClearArtCache, start));
    assert!(!gate.admit(
        LibraryRequest::ClearArtCache,
        start + Duration::from_millis(500)
    ));
    // A clear also rescans, so a rescan right behind it is a repeat.
    assert!(!gate.admit(LibraryRequest::Rescan, start + Duration::from_millis(500)));
    assert!(gate.admit(LibraryRequest::ClearArtCache, start + SCAN_REQUEST_DEBOUNCE));

    // A clear straight after a plain rescan is still served.
    let mut gate = RequestGate::default();
    assert!(gate.admit(LibraryRequest::Rescan, start));
    assert!(gate.admit(LibraryRequest::ClearArtCache, start));
    // Removing a folder is never dropped.
    assert!(gate.admit(LibraryRequest::RemoveFolder(0), start));
    assert!(gate.admit(LibraryRequest::RemoveFolder(0), start));
}

// ---- The host adapter -----------------------------------------------------

fn engine() -> Box<dyn banana_playback::PlaybackEngine + Send> {
    Box::new(FakePlaybackEngine::new(FakeScript::default()))
}

fn settings_in(messages: &[Outbound]) -> Vec<&banana_ipc::SettingsSnapshot> {
    messages
        .iter()
        .filter_map(|message| match message {
            Outbound::Settings(settings) => Some(settings),
            _ => None,
        })
        .collect()
}

#[test]
fn no_saved_folders_start_in_demo_and_the_first_folder_switches_to_local() {
    let mut router = library_host::build_router(engine(), &[], None);
    assert_eq!(router.mode(), HostMode::Demo);

    let messages = library_host::roots_changed(&mut router, &["C:\\Music".to_owned()]);
    assert_eq!(router.mode(), HostMode::Local);
    assert!(messages.iter().any(|m| matches!(m, Outbound::Snapshot(_))));
    let settings = settings_in(&messages);
    assert_eq!(settings.len(), 1);
    assert_eq!(settings[0].mode, LibMode::Local);
    assert_eq!(settings[0].folders[0].as_str(), "C:\\Music");

    // The last folder removed returns to Demo.
    let messages = library_host::roots_changed(&mut router, &[]);
    assert_eq!(router.mode(), HostMode::Demo);
    assert_eq!(settings_in(&messages)[0].mode, LibMode::Demo);
    assert!(settings_in(&messages)[0].folders.is_empty());
}

#[test]
fn saved_folders_start_in_local_with_a_scan_showing() {
    let scratch = Scratch::new("hostlocal");
    let out = real_scan(&scratch.art_dir());
    let roots = ["C:\\Music".to_owned()];
    let router = library_host::build_router(engine(), &roots, Some(out.library));
    assert_eq!(router.mode(), HostMode::Local);
    let settings = router.settings_snapshot();
    assert_eq!(settings.mode, LibMode::Local);
    assert_eq!(settings.folders[0].as_str(), "C:\\Music");
    assert_eq!(settings.scan, ScanStatus::Scanning { found: 0 });

    // Saved folders and no cache: Local over an empty library until the scan ends.
    let router = library_host::build_router(engine(), &roots, None);
    assert_eq!(router.mode(), HostMode::Local);
}

#[test]
fn a_finished_scan_installs_the_library_then_publishes_idle() {
    let scratch = Scratch::new("hostscan");
    let out = real_scan(&scratch.art_dir());
    let songs = u32::try_from(out.library.songs.len()).unwrap();
    let skipped = Skipped {
        unsupported: 2,
        unreadable: 1,
        over_cap: 0,
    };
    let mut router = library_host::build_router(engine(), &["C:\\Music".to_owned()], None);

    let messages = library_host::scan_done(&mut router, out.library, skipped);
    let settings = settings_in(&messages);
    assert_eq!(settings.len(), 1);
    assert_eq!(settings[0].scan, ScanStatus::Idle { songs, skipped });

    // The page pulling on Idle reads the new library.
    let pulled = router.relay(Inbound::RequestLibrary);
    match pulled.first() {
        Some(Outbound::LibraryBegin { demo, counts, .. }) => {
            assert!(!demo);
            assert_eq!(counts.songs, songs);
        }
        other => panic!("expected the library to begin, got {other:?}"),
    }
}

#[test]
fn progress_idle_and_failure_publish_the_scan_status() {
    let mut router = library_host::build_router(engine(), &["C:\\Music".to_owned()], None);
    let status = |messages: &[Outbound]| settings_in(messages)[0].scan;
    assert_eq!(
        status(&library_host::scan_progress(&mut router, 1_234)),
        ScanStatus::Scanning { found: 1_234 }
    );
    assert_eq!(
        status(&library_host::scan_failed(&mut router)),
        ScanStatus::Failed
    );
    let skipped = Skipped {
        unsupported: 0,
        unreadable: 3,
        over_cap: 0,
    };
    assert_eq!(
        status(&library_host::scan_idle(&mut router, 7, skipped)),
        ScanStatus::Idle { songs: 7, skipped }
    );
}

#[test]
fn shell_requests_become_library_requests_in_order() {
    assert_eq!(
        LibraryRequest::from(ShellRequest::PickFolder),
        LibraryRequest::PickFolder
    );
    assert_eq!(
        LibraryRequest::from(ShellRequest::RemoveRoot(3)),
        LibraryRequest::RemoveFolder(3)
    );
    assert_eq!(
        LibraryRequest::from(ShellRequest::Rescan),
        LibraryRequest::Rescan
    );
    assert_eq!(
        LibraryRequest::from(ShellRequest::ClearArtCache),
        LibraryRequest::ClearArtCache
    );

    let mut router: Router = library_host::build_router(engine(), &["C:\\Music".to_owned()], None);
    let _ = router.relay(Inbound::AddFolder);
    let _ = router.relay(Inbound::RemoveFolder { index: 0 });
    let _ = router.relay(Inbound::Rescan);
    let _ = router.relay(Inbound::ClearArtCache);
    assert_eq!(
        library_host::take_requests(&mut router),
        [
            LibraryRequest::PickFolder,
            LibraryRequest::RemoveFolder(0),
            LibraryRequest::Rescan,
            LibraryRequest::ClearArtCache,
        ]
    );
    // Taken once.
    assert!(library_host::take_requests(&mut router).is_empty());
}

// ---- The test picker ------------------------------------------------------

#[test]
fn the_test_picker_override_needs_a_cdp_test_build_and_an_absolute_path() {
    // The same rule gives a test run its own names, and leaves the released ones alone.
    let dir = std::env::temp_dir();
    let suffix = |allow| crate::config::test_suffix(Some(dir.as_os_str()), allow);
    assert_eq!((suffix(true), suffix(false)), (".Test", ""));
    assert_eq!(crate::config::test_suffix(None, true), "");
    #[cfg(windows)]
    assert_eq!(
        crate::addons::launch::container_name("soundcloud-web"),
        "Banana.Addon.soundcloud-web"
    );
    let absolute = std::env::temp_dir();
    let value = absolute.as_os_str();
    assert_eq!(test_pick_folder(Some(value), true), Some(absolute.clone()));
    assert_eq!(test_pick_folder(Some(value), false), None);
    assert_eq!(test_pick_folder(Some(OsStr::new("Music")), true), None);
    assert_eq!(test_pick_folder(Some(OsStr::new("")), true), None);
    assert_eq!(test_pick_folder(None, true), None);
}

// ---- The Apple side on the core thread ------------------------------------

/// Stands in for the Apple worker: says whether the helper starts, reports a status at once, records the requests.
struct FakeApple {
    local: bool,
    requests: mpsc::Sender<Vec<banana_host::AppleRequest>>,
}

impl crate::core_thread::AppleSide for FakeApple {
    fn wants_local(&self) -> bool {
        self.local
    }

    fn send(&mut self, requests: Vec<banana_host::AppleRequest>) {
        let _ = self.requests.send(requests);
    }
}

fn start_core_with_apple(
    scratch: &Scratch,
    local: bool,
) -> (
    CoreHandle,
    thread::JoinHandle<()>,
    mpsc::Receiver<CoreEvent>,
    mpsc::Receiver<Vec<banana_host::AppleRequest>>,
) {
    start_core_with_apple_prefs(scratch, local, Preferences::default())
}

fn start_core_with_apple_prefs(
    scratch: &Scratch,
    local: bool,
    prefs: Preferences,
) -> (
    CoreHandle,
    thread::JoinHandle<()>,
    mpsc::Receiver<CoreEvent>,
    mpsc::Receiver<Vec<banana_host::AppleRequest>>,
) {
    let out = real_scan(&scratch.art_dir());
    let (scanner, _started) = FakeScanner::new(vec![], out);
    let (library, _) = setup(scratch, &[], ScanCache::default(), scanner);
    let (events_tx, events) = mpsc::channel();
    let (requests_tx, requests) = mpsc::channel();
    let start: crate::core_thread::AppleStart = Box::new(move |core: mpsc::Sender<CoreMsg>, _| {
        let _ = core.send(CoreMsg::Apple(banana_host::AppleEvent::Status {
            state: banana_ipc::AppleState::Connected,
            reason: None,
        }));
        let _ = core.send(CoreMsg::AppleLog("apple-helper: a local line".into()));
        Box::new(FakeApple {
            local,
            requests: requests_tx,
        }) as Box<dyn crate::core_thread::AppleSide>
    });
    let (core, worker) = CoreHandle::spawn_desktop_with_apple(
        HostMode::Demo,
        prefs,
        Box::new(MemoryPrefsBackend::default()),
        Some(library),
        None,
        Some(start),
        move |event| events_tx.send(event).is_ok(),
        |_| {},
    )
    .unwrap();
    (core, worker, events, requests)
}

#[test]
fn the_desktop_builds_the_apple_side_when_the_gates_are_on() {
    let side = crate::core_thread::apple_side(
        &std::env::temp_dir(),
        Arc::new(crate::art::MemoryArt::default()),
    );
    assert!(
        side.is_some(),
        "the route gate is on, so startup hands the core thread the Apple side"
    );
}

#[test]
fn startup_seeds_the_apple_worker_with_the_saved_volume_and_mute() {
    use banana_core::player::PlayerCommand;
    let scratch = Scratch::new("apple-volume");
    let prefs = Preferences {
        volume: 25,
        muted: true,
        ..Preferences::default()
    };
    let (core, worker, _events, requests) = start_core_with_apple_prefs(&scratch, true, prefs);
    let sent = requests.recv_timeout(WAIT).unwrap();
    assert_eq!(
        sent.first(),
        Some(&banana_host::AppleRequest::Player(
            PlayerCommand::SetVolume {
                percent: 25,
                muted: true
            }
        )),
        "the saved level is seeded before any play request: {sent:?}"
    );
    core.shutdown().unwrap();
    worker.join().unwrap();
}

/// Every page message up to the first one that is `wanted`, for at most [`WAIT`], and those of a short while after it.
fn delivered_after(
    events: &mpsc::Receiver<CoreEvent>,
    wanted: impl Fn(&Outbound) -> bool,
) -> Vec<Outbound> {
    let deadline = Instant::now() + WAIT;
    let mut messages = Vec::new();
    while !messages.iter().any(&wanted) {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(CoreEvent::Deliver(batch)) => messages.extend(batch),
            Ok(_) => {}
            Err(_) => panic!("timed out; saw {messages:?}"),
        }
    }
    messages.extend(delivered(events, Duration::from_millis(200)));
    messages
}

/// Every page message delivered within `window`.
fn delivered(events: &mpsc::Receiver<CoreEvent>, window: Duration) -> Vec<Outbound> {
    let deadline = Instant::now() + window;
    let mut messages = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(CoreEvent::Deliver(batch)) => messages.extend(batch),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    messages
}

#[test]
fn with_the_apple_helper_starting_the_app_is_local_without_folders_and_requests_reach_the_worker() {
    let scratch = Scratch::new("apple-local");
    let (core, worker, events, requests) = start_core_with_apple(&scratch, true);
    // Wait for the connected status within WAIT rather than for a fixed window: on a loaded machine the Apple worker
    // can take longer than a few hundred milliseconds to report. Keep listening for a short settle window after the
    // status so a local log line that leaked just behind it is still caught, all within the same bound.
    let deadline = Instant::now() + WAIT;
    let mut messages = Vec::new();
    let mut quiet_until: Option<Instant> = None;
    loop {
        let until = quiet_until.map_or(deadline, |quiet| quiet.min(deadline));
        let Some(left) = until.checked_duration_since(Instant::now()) else {
            break;
        };
        match events.recv_timeout(left) {
            Ok(CoreEvent::Deliver(batch)) => {
                messages.extend(batch);
                if quiet_until.is_none()
                    && messages.iter().any(|m| {
                        matches!(
                            m,
                            Outbound::AppleStatus {
                                state: banana_ipc::AppleState::Connected,
                                ..
                            }
                        )
                    })
                {
                    quiet_until = Some(Instant::now() + Duration::from_millis(200));
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Outbound::AppleStatus {
                state: banana_ipc::AppleState::Connected,
                ..
            }
        )),
        "the route is on: {messages:?}"
    );
    // The local log line never reaches the page.
    assert!(!format!("{messages:?}").contains("a local line"));
    // The Apple route starts by seeding the saved volume and mute, before any playback request reaches the worker.
    let saved = Preferences::default();
    let seeded = requests.recv_timeout(WAIT).unwrap();
    assert_eq!(
        seeded,
        [banana_host::AppleRequest::Player(
            banana_core::player::PlayerCommand::SetVolume {
                percent: saved.volume,
                muted: saved.muted
            }
        )]
    );
    core.send(ui_frame("appleRetry", json!({}))).unwrap();
    let sent = requests.recv_timeout(WAIT).unwrap();
    assert_eq!(sent, [banana_host::AppleRequest::Retry]);
    core.shutdown().unwrap();
    worker.join().unwrap();
}

#[test]
fn without_the_apple_helper_and_without_folders_the_app_stays_in_demo_and_shows_only_the_apple_status()
 {
    let scratch = Scratch::new("apple-demo");
    let (core, worker, events, requests) = start_core_with_apple(&scratch, false);
    // The card shows its status in Demo too, so someone with no music folders still sees it; the route stays off.
    delivered_after(&events, |m| {
        matches!(
            m,
            Outbound::AppleStatus {
                state: banana_ipc::AppleState::Connected,
                click: None,
                ..
            }
        )
    });
    core.send(ui_frame("appleRetry", json!({}))).unwrap();
    // Refused while the route is off.
    delivered_after(&events, |m| matches!(m, Outbound::Error { .. }));
    assert!(requests.try_recv().is_err());
    core.shutdown().unwrap();
    worker.join().unwrap();
}

// ---- The equalizer and loudness choices on the core thread ----------------

use banana_core::sound::{AppleEqualizer, EqPreset, Loudness, Normalization, SoundSettings};
use banana_playback::{EngineError, EngineKind, PlaybackEngine};
use banana_store::{PrefsBackend, load_prefs};

#[derive(Clone, Default)]
struct SoundLog(Arc<Mutex<Vec<SoundSettings>>>);

/// An engine that shapes sound like the native one and writes down what it is told.
struct ShapingEngine(SoundLog);

impl PlaybackEngine for ShapingEngine {
    fn kind(&self) -> EngineKind {
        EngineKind::Native
    }

    fn apply(&mut self, _command: &banana_core::player::PlayerCommand) -> Result<(), EngineError> {
        Ok(())
    }

    fn drain_reports(&mut self) -> Vec<banana_core::player::PlayerReport> {
        Vec::new()
    }

    fn set_sound(&mut self, sound: &SoundSettings) {
        self.0.0.lock().unwrap().push(*sound);
    }

    fn shapes_sound(&self) -> bool {
        true
    }

    fn loudness(&self) -> Loudness {
        Loudness::default()
    }
}

/// One prefs file shared by two runs of the core, like a restart.
#[derive(Clone, Default)]
struct SharedPrefs(Arc<Mutex<Option<Vec<u8>>>>);

impl PrefsBackend for SharedPrefs {
    fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn write_atomic(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        *self.0.lock().unwrap() = Some(bytes.to_vec());
        Ok(())
    }
}

fn start_sound_core(
    scratch: &Scratch,
    prefs: Preferences,
    store: SharedPrefs,
    log: SoundLog,
) -> (
    CoreHandle,
    thread::JoinHandle<()>,
    mpsc::Receiver<CoreEvent>,
) {
    let root = fixtures_good().to_str().unwrap().to_owned();
    let (scanner, _started) = FakeScanner::new(vec![], ScanOutput::default());
    let (mut library, _) = setup(scratch, &[&root], ScanCache::default(), scanner);
    library.engine = Box::new(move |_| Box::new(ShapingEngine(log)));
    let (events_tx, events) = mpsc::channel();
    let (core, worker) = CoreHandle::spawn_with_library(
        HostMode::Demo,
        prefs,
        Box::new(store),
        Some(library),
        move |event| events_tx.send(event).is_ok(),
        |_| {},
    )
    .unwrap();
    (core, worker, events)
}

#[test]
fn the_sound_choices_reach_the_engine_are_saved_and_come_back_after_a_restart() {
    let scratch = Scratch::new("sound-restart");
    let store = SharedPrefs::default();
    let log = SoundLog::default();
    let (core, worker, events) =
        start_sound_core(&scratch, Preferences::default(), store.clone(), log.clone());
    core.send(ui_frame(
        "setSound",
        json!({"eqOn": true, "preset": "jazz", "appleEq": true, "normalization": "album", "crossfade": true, "crossfadeSecs": 4}),
    ))
    .unwrap();
    let settings = wait_settings(&events, |s| s.sound.eq_on);
    assert!(settings.sound.available);
    assert_eq!(settings.sound.preset, EqPreset::Jazz);
    assert_eq!(settings.sound.normalization, Normalization::Album);
    assert!(settings.sound.crossfade);
    assert_eq!(settings.sound.crossfade_secs, 4);
    core.shutdown().unwrap();
    worker.join().unwrap();

    let chosen = SoundSettings {
        eq_on: true,
        preset: EqPreset::Jazz,
        custom: [0; 10],
        apple_eq: AppleEqualizer::On,
        normalization: Normalization::Album,
        crossfade: true,
        crossfade_secs: 4,
    };
    assert_eq!(log.0.lock().unwrap().last().copied(), Some(chosen));
    let (saved, warning) = load_prefs(&store);
    assert_eq!(warning, None);
    assert_eq!(saved.sound, chosen);

    // A new run loads the file, hands it to a new engine and shows it to the page.
    let second_scratch = Scratch::new("sound-restart-2");
    let second_log = SoundLog::default();
    let (core, worker, events) =
        start_sound_core(&second_scratch, saved, store.clone(), second_log.clone());
    core.send(ui_frame("requestSettings", json!({}))).unwrap();
    let settings = wait_settings(&events, |s| s.sound.available);
    assert_eq!(settings.sound.preset, EqPreset::Jazz);
    assert_eq!(settings.sound.normalization, Normalization::Album);
    assert!(settings.sound.eq_on);
    core.shutdown().unwrap();
    worker.join().unwrap();
    assert_eq!(second_log.0.lock().unwrap().last().copied(), Some(chosen));
}

#[test]
fn the_demo_refuses_the_sound_choices_and_saves_nothing() {
    let (core, worker, events, _indexes) = {
        let scratch = Scratch::new("sound-demo");
        let (scanner, _started) = FakeScanner::new(vec![], ScanOutput::default());
        start_core(&scratch, &[], ScanCache::default(), scanner)
    };
    core.send(ui_frame("setSound", json!({"eqOn": true})))
        .unwrap();
    let settings = wait_settings(&events, |_| true);
    assert!(!settings.sound.available);
    assert!(!settings.sound.eq_on);
    core.shutdown().unwrap();
    worker.join().unwrap();
}

#[cfg(windows)]
mod folder_watch_tests {
    use super::*;
    use crate::folder_watch::{ChangeWindow, FolderWatch, FolderWatcher};

    /// A few real music files to copy around.
    fn sources() -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = fs::read_dir(fixtures_good())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "flac"))
            .collect();
        found.sort();
        assert!(!found.is_empty(), "the fixtures hold music files");
        found
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn wait_ready(watch: &mut FolderWatch, what: &str) {
        let deadline = Instant::now() + WAIT;
        loop {
            let now = Instant::now();
            watch.poll(now);
            if watch.take_ready(now) {
                return;
            }
            assert!(now < deadline, "no scan was asked for after: {what}");
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn stays_quiet(watch: &mut FolderWatch, what: &str) {
        let end = Instant::now() + Duration::from_millis(3000);
        while Instant::now() < end {
            let now = Instant::now();
            watch.poll(now);
            assert!(!watch.take_ready(now), "a scan was asked for after: {what}");
            thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn folder_watch_waits_for_quiet_but_a_steady_stream_still_gets_through() {
        let start = Instant::now();
        let mut window = ChangeWindow::default();
        assert!(!window.take_ready(start), "nothing changed");

        window.note(start);
        assert!(!window.take_ready(start + Duration::from_millis(1999)));
        assert!(window.take_ready(start + Duration::from_secs(2)));
        assert!(
            !window.take_ready(start + Duration::from_secs(60)),
            "one batch, one scan"
        );

        window.note(start);
        for seconds in 1..15 {
            let now = start + Duration::from_secs(seconds);
            window.note(now);
            assert!(!window.take_ready(now), "still changing at {seconds} s");
        }
        let now = start + Duration::from_secs(15);
        window.note(now);
        assert!(
            window.take_ready(now),
            "a change that never stops is scanned after 15 s"
        );
        assert!(!window.take_ready(now));
    }

    #[test]
    fn folder_watch_sees_real_copies_renames_and_deletes_and_ignores_banana_files() {
        let scratch = Scratch::new("folder-watch");
        let root = scratch.0.join("music");
        let other = scratch.0.join("other-music");
        // Banana's own folder inside the music folder: the worst case for noise.
        let data = root.join("BananaData");
        fs::create_dir_all(data.join(ART_DIR_NAME)).unwrap();
        fs::create_dir(&other).unwrap();
        let sources = sources();
        let mut watch = FolderWatch::new(&[text(&root)], &data, Instant::now());

        // A folder that was not watched before may have changed: the first look asks for a scan.
        wait_ready(&mut watch, "the first look at the folder");

        fs::write(data.join("library.json"), b"{}").unwrap();
        fs::write(data.join(ART_DIR_NAME).join("cover.jpg"), b"cover").unwrap();
        stays_quiet(&mut watch, "writing Banana's cache and artwork files");

        // An album copied in goes by as one batch.
        let album = root.join("Album");
        fs::create_dir(&album).unwrap();
        let one = album.join("one.flac");
        let two = album.join("two.flac");
        fs::copy(&sources[0], &one).unwrap();
        fs::copy(&sources[0], &two).unwrap();
        let now = Instant::now();
        watch.poll(now);
        assert!(!watch.take_ready(now), "the copy has not settled yet");
        wait_ready(&mut watch, "copying an album");
        stays_quiet(&mut watch, "the same album once it settled");

        fs::write(&one, b"updated").unwrap();
        wait_ready(&mut watch, "changing a file");
        let renamed = album.join("renamed.flac");
        fs::rename(&one, &renamed).unwrap();
        wait_ready(&mut watch, "renaming a file");
        fs::remove_file(&renamed).unwrap();
        wait_ready(&mut watch, "deleting a file");

        // Downloads and other files change nothing in the library.
        let other_file = album.join("setup.part");
        fs::write(&other_file, b"half").unwrap();
        stays_quiet(&mut watch, "a new file that is no music");
        fs::write(&other_file, b"more").unwrap();
        fs::remove_file(&other_file).unwrap();
        stays_quiet(&mut watch, "writing and deleting it");
        fs::write(album.join("one.lrc"), b"").unwrap();
        wait_ready(&mut watch, "a lyrics file");
        fs::write(album.join("~$lock.docx"), b"").unwrap();
        fs::remove_file(album.join("~$lock.docx")).unwrap();
        stays_quiet(&mut watch, "a lock file coming and going");

        // A folder whose name ends like a file's, moved away and then deleted.
        let artist = root.join("Dr.Dre");
        fs::create_dir(&artist).unwrap();
        wait_ready(&mut watch, "a new folder");
        fs::rename(&artist, scratch.0.join("Dr.Dre")).unwrap();
        wait_ready(&mut watch, "moving the folder away");
        fs::rename(scratch.0.join("Dr.Dre"), &artist).unwrap();
        wait_ready(&mut watch, "moving it back");
        fs::remove_dir(&artist).unwrap();
        wait_ready(&mut watch, "deleting the folder");

        // The drive goes away and comes back: no crash, and a scan when it is back.
        let away = scratch.0.join("unplugged");
        fs::rename(&root, &away).unwrap();
        wait_ready(&mut watch, "the folder going away");
        stays_quiet(&mut watch, "waiting for the folder to return");
        fs::rename(&away, &root).unwrap();
        wait_ready(&mut watch, "the folder coming back");

        // Following the saved list: the removed folder is no longer watched, the added one is.
        watch.set_roots(&[text(&other)], Instant::now());
        fs::remove_file(&two).unwrap();
        stays_quiet(
            &mut watch,
            "a change in a folder that was removed from the list",
        );
        fs::copy(&sources[0], other.join("new.flac")).unwrap();
        wait_ready(&mut watch, "a file in the added folder");
    }

    #[test]
    fn a_folder_that_never_existed_is_tried_again_and_picked_up_when_it_appears() {
        let scratch = Scratch::new("folder-watch-late");
        let data = scratch.0.join("data");
        let late = scratch.0.join("late");
        fs::create_dir(&data).unwrap();
        let mut watch = FolderWatch::new(&[text(&late)], &data, Instant::now());
        stays_quiet(&mut watch, "a folder that is not there");
        fs::create_dir(&late).unwrap();
        wait_ready(&mut watch, "the folder appearing");
    }

    #[test]
    fn a_folder_added_while_it_cannot_be_opened_asks_for_a_scan_once_it_opens() {
        let scratch = Scratch::new("folder-watch-added-late");
        let data = scratch.0.join("data");
        let late = scratch.0.join("late");
        fs::create_dir(&data).unwrap();
        let mut watch = FolderWatch::new(&[], &data, Instant::now());
        watch.set_roots(&[text(&late)], Instant::now());
        stays_quiet(&mut watch, "a folder that is not there");
        fs::create_dir(&late).unwrap();
        wait_ready(&mut watch, "the added folder opening");
    }

    #[test]
    fn a_folder_swapped_for_another_at_the_same_path_is_noticed_and_watched_again() {
        let scratch = Scratch::new("folder-watch-swap");
        let root = scratch.0.join("music");
        let data = scratch.0.join("data");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&data).unwrap();
        let mut watch = FolderWatch::new(&[text(&root)], &data, Instant::now());
        wait_ready(&mut watch, "the first look at the folder");

        // The folder is renamed away and a new one takes its path between two checks.
        fs::rename(&root, scratch.0.join("old-music")).unwrap();
        fs::create_dir(&root).unwrap();
        wait_ready(&mut watch, "the folder being swapped");
        // Give it time to open the new folder, and take what that asks for.
        let end = Instant::now() + Duration::from_millis(4500);
        while Instant::now() < end {
            let now = Instant::now();
            watch.poll(now);
            watch.take_ready(now);
            thread::sleep(Duration::from_millis(25));
        }
        fs::copy(&sources()[0], root.join("new.flac")).unwrap();
        wait_ready(&mut watch, "a file in the new folder");
    }

    #[test]
    fn the_watcher_thread_raises_one_flag_per_batch_and_ends_when_dropped() {
        let scratch = Scratch::new("folder-watcher");
        let root = scratch.0.join("music");
        let data = scratch.0.join("data");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&data).unwrap();
        let watcher = FolderWatcher::start(&[text(&root)], &data).unwrap();
        let wait_changed = |what: &str| {
            let deadline = Instant::now() + WAIT;
            while !watcher.take_changed() {
                assert!(Instant::now() < deadline, "no flag after: {what}");
                thread::sleep(Duration::from_millis(25));
            }
        };
        wait_changed("the first look");
        assert!(!watcher.take_changed(), "the flag is taken once");

        fs::copy(&sources()[0], root.join("song.flac")).unwrap();
        wait_changed("a new file");

        // The list follows the saved folders while the thread runs.
        let added = scratch.0.join("added");
        fs::create_dir(&added).unwrap();
        watcher.set_roots(&[text(&added)]);
        thread::sleep(Duration::from_millis(500));
        let _ = watcher.take_changed();
        fs::copy(&sources()[0], added.join("song.flac")).unwrap();
        wait_changed("a file in an added folder");

        watcher
            .stop()
            .join()
            .expect("the watcher thread ends and closes its watches");
        // Nothing holds the folders any more.
        fs::remove_dir_all(&added).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn locked_files_are_looked_at_again_with_a_growing_wait_and_a_limit() {
        let scratch = Scratch::new("watch-busy");
        let music = Scratch::new("watch-busy-music");
        let root = text(&music.0);
        let output = ScanOutput {
            busy: 1,
            ..ScanOutput::default()
        };
        let (scanner, _started) = FakeScanner::new(vec![], output);
        let (setup, _indexes) = setup(&scratch, &[&root], ScanCache::default(), scanner.clone());
        let (tx, events) = mpsc::channel();
        let mut runtime =
            LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();
        let finish = |runtime: &mut LibraryRuntime| {
            let event = events.recv_timeout(WAIT).unwrap();
            assert!(runtime.accept_scan_event(&event));
            let WorkerEvent::Done { output, .. } = event else {
                panic!("a finished scan");
            };
            runtime.finish_scan(*output);
        };

        // The first look at the folders raises a flag while the start-up scan runs; both scans meet a locked file.
        let end = Instant::now() + Duration::from_millis(3500);
        while Instant::now() < end {
            assert!(!runtime.watch_for_changes(true, Instant::now()));
            thread::sleep(Duration::from_millis(25));
        }
        finish(&mut runtime);
        assert!(
            runtime.watch_for_changes(true, Instant::now()),
            "the flag starts a scan"
        );
        finish(&mut runtime);

        // Every wait is twice the one before, up to a minute, for eight tries.
        for wait in [3, 6, 12, 24, 48, 60, 60, 60] {
            let now = Instant::now();
            assert!(
                !runtime.watch_for_changes(true, now + Duration::from_secs(wait - 1)),
                "too early after a {wait} s wait"
            );
            assert!(
                runtime.watch_for_changes(true, now + Duration::from_secs(wait + 1)),
                "no new look after a {wait} s wait"
            );
            finish(&mut runtime);
        }
        let later = Instant::now() + Duration::from_secs(3600);
        assert!(
            !runtime.watch_for_changes(true, later),
            "a file that stays locked stops being retried"
        );

        // New activity in the folders gives it a fresh set of tries.
        fs::write(music.0.join("new.flac"), b"x").unwrap();
        let end = Instant::now() + WAIT;
        while !runtime.watch_for_changes(true, Instant::now()) {
            assert!(Instant::now() < end, "a change still starts a scan");
            thread::sleep(Duration::from_millis(25));
        }
        finish(&mut runtime);
        assert!(runtime.watch_for_changes(true, Instant::now() + Duration::from_secs(4)));
    }

    #[test]
    fn the_runtime_scans_after_changes_waits_for_a_running_scan_and_stops_when_switched_off() {
        let scratch = Scratch::new("watch-runtime");
        let music = Scratch::new("watch-runtime-music");
        let root = text(&music.0);
        let (scanner, _started) = FakeScanner::new(vec![], ScanOutput::default());
        let (setup, _indexes) = setup(&scratch, &[&root], ScanCache::default(), scanner.clone());
        let (tx, events) = mpsc::channel();
        let mut runtime =
            LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();
        let source = sources()[0].clone();
        let finish = |runtime: &mut LibraryRuntime| {
            let event = events.recv_timeout(WAIT).unwrap();
            assert!(
                runtime.accept_scan_event(&event),
                "the current scan reports"
            );
        };
        // The scan runs on the worker thread, so its start shows up a moment after the request.
        let calls = |count: usize| {
            let deadline = Instant::now() + WAIT;
            while scanner.calls().len() < count {
                assert!(Instant::now() < deadline, "scan {count} never started");
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(scanner.calls().len(), count);
        };
        let poll_until = |runtime: &mut LibraryRuntime, want: bool, millis: u64| {
            let end = Instant::now() + Duration::from_millis(millis);
            while Instant::now() < end {
                if runtime.watch_for_changes(true, Instant::now()) == want {
                    return want;
                }
                thread::sleep(Duration::from_millis(25));
            }
            !want
        };

        // The start-up scan is still running: turning the switch on does not start another one over it.
        assert!(!runtime.watch_for_changes(true, Instant::now()));
        calls(1);
        assert!(
            !poll_until(&mut runtime, true, 3000),
            "no scan over a running one"
        );
        finish(&mut runtime);
        // Then the first look at the folders asks for one scan.
        assert!(poll_until(&mut runtime, true, 5000));
        calls(2);

        // A change made while that scan runs is kept until it has finished.
        fs::copy(&source, music.0.join("a.flac")).unwrap();
        assert!(
            !poll_until(&mut runtime, true, 3500),
            "no scan over a running one"
        );
        calls(2);
        finish(&mut runtime);
        assert!(poll_until(&mut runtime, true, 5000));
        calls(3);
        finish(&mut runtime);

        // A report of a scan that a newer one replaced is dropped.
        assert!(!runtime.accept_scan_event(&WorkerEvent::Failed { generation: 1 }));

        // Switched off: changes start nothing, and the next switch-on looks again.
        assert!(!runtime.watch_for_changes(false, Instant::now()));
        fs::copy(&source, music.0.join("b.flac")).unwrap();
        thread::sleep(Duration::from_millis(3500));
        assert!(!runtime.watch_for_changes(false, Instant::now()));
        calls(3);
        assert!(!runtime.watch_for_changes(true, Instant::now()));
        assert!(poll_until(&mut runtime, true, 5000));
        calls(4);
    }

    #[test]
    fn with_watching_off_a_missing_folder_keeps_its_songs_and_is_read_again_when_it_returns() {
        let scratch = Scratch::new("missing-runtime");
        let music = Scratch::new("missing-runtime-music");
        let (drive, away) = (music.0.join("drive"), music.0.join("away"));
        fs::create_dir(&drive).unwrap();
        fs::copy(&sources()[0], drive.join("a.flac")).unwrap();
        let root = text(&drive);
        let (setup, indexes) = setup(
            &scratch,
            &[&root],
            ScanCache::default(),
            Arc::new(DiskScanner),
        );
        let (tx, events) = mpsc::channel();
        let mut runtime =
            LibraryRuntime::start(setup, move |event| tx.send(event).is_ok()).unwrap();
        let finish = |runtime: &mut LibraryRuntime| {
            loop {
                let event = events.recv_timeout(WAIT).unwrap();
                if runtime.accept_scan_event(&event)
                    && let WorkerEvent::Done { output, .. } = event
                {
                    runtime.finish_scan(*output);
                    break;
                }
            }
        };
        finish(&mut runtime);
        assert_eq!(indexes.song_count(), 1);
        assert!(runtime.missing_folders().is_empty());

        fs::rename(&drive, &away).unwrap();
        runtime.rescan();
        finish(&mut runtime);
        assert_eq!(indexes.song_count(), 1);
        assert_eq!(runtime.missing_folders(), std::slice::from_ref(&root));
        assert!(!runtime.watch_for_changes(false, Instant::now()));

        // Rebuilding the artwork must not forget a folder that is away.
        runtime.clear_art().unwrap();
        finish(&mut runtime);
        assert_eq!(indexes.song_count(), 1);

        fs::rename(&away, &drive).unwrap();
        let end = Instant::now() + WAIT;
        while !runtime.watch_for_changes(false, Instant::now()) {
            assert!(Instant::now() < end, "the returning folder starts a scan");
            thread::sleep(Duration::from_millis(25));
        }
        finish(&mut runtime);
        assert_eq!(indexes.song_count(), 1);
        assert!(runtime.missing_folders().is_empty());
    }
}

// ---- The saved playback --------------------------------------------------

fn local_song_ids(out: &ScanOutput) -> Vec<LocalId> {
    out.library
        .songs
        .iter()
        .filter_map(|song| match &song.identity {
            banana_core::ids::TrackIdentity::Local(id) => Some(id.clone()),
            _ => None,
        })
        .collect()
}

fn resume_file(scratch: &Scratch) -> PathBuf {
    scratch.0.join("playback.json")
}

fn load_saved(scratch: &Scratch) -> Option<banana_core::session::ResumeState> {
    banana_store::load_resume(&banana_store::resume_backend(&scratch.0))
}

/// Writes a saved queue the way the last run would have, then starts the core over the fixture folder.
fn start_with_saved_playback(
    scratch: &Scratch,
    songs: &[LocalId],
) -> (
    CoreHandle,
    thread::JoinHandle<()>,
    mpsc::Receiver<CoreEvent>,
    u32,
) {
    let out = real_scan(&scratch.art_dir());
    // Half way into the first song, so the saved second is inside it.
    let position_ms = out.library.songs[0].duration_ms / 2;
    assert!(position_ms > 0, "the first fixture song has a length");
    let state = banana_core::session::ResumeState {
        current: Some(songs[0].clone()),
        position_ms,
        up_next: songs[1..3].to_vec(),
        auto: Vec::new(),
        related: Vec::new(),
        shuffle: false,
        repeat: banana_core::queue::RepeatMode::All,
    };
    banana_store::save_resume(&mut banana_store::resume_backend(&scratch.0), &state).unwrap();
    let root = fixtures_good().to_str().unwrap().to_owned();
    let (scanner, _started) = FakeScanner::new(vec![], out);
    let (core, worker, events, _indexes) =
        start_core(scratch, &[&root], ScanCache::default(), scanner);
    (core, worker, events, position_ms)
}

/// The first queue snapshot that `wanted` accepts.
fn wait_snapshot(
    events: &mpsc::Receiver<CoreEvent>,
    wanted: impl Fn(&banana_core::session::QueueSnapshot) -> bool,
) {
    loop {
        if let CoreEvent::Deliver(messages) = events.recv_timeout(WAIT).unwrap() {
            for message in messages {
                if let Outbound::Snapshot(snapshot) = message
                    && wanted(&snapshot)
                {
                    return;
                }
            }
        }
    }
}

fn paused_at(position: u32) -> impl Fn(&banana_core::session::QueueSnapshot) -> bool {
    move |snapshot| {
        matches!(
            snapshot,
            banana_core::session::QueueSnapshot::Open {
                current: Some(_),
                playing: false,
                position_ms,
                ..
            } if *position_ms == position
        )
    }
}

#[test]
fn the_core_thread_brings_back_the_saved_queue_paused_and_keeps_it_current() {
    let scratch = Scratch::new("resume-back");
    let ids = local_song_ids(&real_scan(&scratch.art_dir()));
    assert!(ids.len() >= 3, "the fixture folder has songs to queue");
    let (core, worker, events, position) = start_with_saved_playback(&scratch, &ids);
    wait_snapshot(&events, paused_at(position));

    // Until the listener does something the saved file stays as the last run left it.
    let before = fs::read(resume_file(&scratch)).unwrap();
    thread::sleep(Duration::from_millis(1_200));
    assert_eq!(fs::read(resume_file(&scratch)).unwrap(), before);

    // Next moves on and the move is saved before Banana quits.
    core.send(ui_frame("next", json!({}))).unwrap();
    core.shutdown().unwrap();
    worker.join().unwrap();
    let saved = load_saved(&scratch).expect("the queue is saved on the way out");
    assert_eq!(saved.current, Some(ids[1].clone()));
    assert_eq!(saved.up_next, [ids[2].clone()]);
    assert_eq!(saved.repeat, banana_core::queue::RepeatMode::All);
}

#[test]
fn clearing_the_queue_or_switching_resume_off_deletes_the_saved_file() {
    let scratch = Scratch::new("resume-clear");
    let ids = local_song_ids(&real_scan(&scratch.art_dir()));
    let (core, worker, events, position) = start_with_saved_playback(&scratch, &ids);
    wait_snapshot(&events, paused_at(position));
    assert!(resume_file(&scratch).is_file());

    core.send(ui_frame("clearQueue", json!({}))).unwrap();
    wait_until(|| !resume_file(&scratch).exists());
    core.shutdown().unwrap();
    worker.join().unwrap();
    assert!(
        !resume_file(&scratch).exists(),
        "quitting does not bring the cleared song back"
    );

    let scratch = Scratch::new("resume-off");
    let (core, worker, events, position) = start_with_saved_playback(&scratch, &ids);
    wait_snapshot(&events, paused_at(position));
    core.send(ui_frame(
        "setSetting",
        json!({"key": "resume", "value": false}),
    ))
    .unwrap();
    wait_until(|| !resume_file(&scratch).exists());
    core.send(ui_frame("next", json!({}))).unwrap();
    core.shutdown().unwrap();
    worker.join().unwrap();
    assert!(
        !resume_file(&scratch).exists(),
        "nothing is saved while the switch is off"
    );
}

#[test]
fn a_saved_queue_is_deleted_when_resume_is_off_at_start_up() {
    // The switch was turned off during the last run, so the file is deleted on the first pass.
    let scratch = Scratch::new("resume-startoff");
    let ids = local_song_ids(&real_scan(&scratch.art_dir()));
    let state = banana_core::session::ResumeState {
        current: Some(ids[0].clone()),
        position_ms: 5_000,
        up_next: Vec::new(),
        auto: Vec::new(),
        related: Vec::new(),
        shuffle: false,
        repeat: banana_core::queue::RepeatMode::Off,
    };
    banana_store::save_resume(&mut banana_store::resume_backend(&scratch.0), &state).unwrap();
    let root = fixtures_good().to_str().unwrap().to_owned();
    let (scanner, _started) = FakeScanner::new(vec![], real_scan(&scratch.art_dir()));
    let (library, _indexes) = setup(&scratch, &[&root], ScanCache::default(), scanner);
    let (events_tx, _events) = mpsc::channel();
    let prefs = Preferences {
        resume: false,
        ..Preferences::default()
    };
    let (core, worker) = CoreHandle::spawn_with_library(
        HostMode::Demo,
        prefs,
        Box::new(MemoryPrefsBackend::default()),
        Some(library),
        move |event| events_tx.send(event).is_ok(),
        |_| {},
    )
    .unwrap();
    wait_until(|| !resume_file(&scratch).exists());
    core.shutdown().unwrap();
    worker.join().unwrap();
}

/// A second of silence as 8 kHz mono 16-bit WAV: the smallest song the scanner takes.
fn silent_wav() -> Vec<u8> {
    let data = 16_000u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    for field in [1u16, 1] {
        wav.extend_from_slice(&field.to_le_bytes());
    }
    for field in [8_000u32, 16_000] {
        wav.extend_from_slice(&field.to_le_bytes());
    }
    for field in [2u16, 16] {
        wav.extend_from_slice(&field.to_le_bytes());
    }
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.resize(wav.len() + data as usize, 0);
    wav
}

#[test]
fn the_core_thread_answers_a_lyrics_request_from_the_file_beside_the_song() {
    let scratch = Scratch::new("lyrics");
    let music = scratch.0.join("music");
    fs::create_dir_all(&music).unwrap();
    fs::write(music.join("Paper boats.wav"), silent_wav()).unwrap();
    fs::write(music.join("Paper boats.lrc"), "[00:00.50]down the gutter").unwrap();
    let out = scan(
        std::slice::from_ref(&music),
        &ScanCache::default(),
        &scratch.art_dir(),
        &AtomicBool::new(false),
        |_| {},
    );
    let song = out.library.songs[0].identity.clone();
    let (scanner, _started) = FakeScanner::new(vec![], out);
    let root = music.to_string_lossy().into_owned();
    let (core, worker, events, _indexes) =
        start_core(&scratch, &[&root], ScanCache::default(), scanner);
    wait_settings(&events, |settings| {
        matches!(settings.scan, ScanStatus::Idle { songs: 1, .. })
    });

    core.send(ui_frame(
        "playNow",
        json!({"track": {"identity": song, "libraryId": null, "title": "t", "artist": "a", "album": null,
            "durationMs": 1000}, "origin": "pick"}),
    ))
    .unwrap();
    let entry = loop {
        if let CoreEvent::Deliver(messages) = events.recv_timeout(WAIT).unwrap()
            && let Some(entry) = messages.iter().find_map(|message| match message {
                Outbound::Snapshot(banana_core::session::QueueSnapshot::Open {
                    current: Some(view),
                    ..
                }) => Some(view.entry.id),
                _ => None,
            })
        {
            break entry;
        }
    };
    core.send(ui_frame("requestLyrics", json!({"entry": entry.get()})))
        .unwrap();
    let found = loop {
        if let CoreEvent::Deliver(messages) = events.recv_timeout(WAIT).unwrap()
            && let Some(found) = messages.into_iter().find_map(|message| match message {
                Outbound::Lyrics {
                    entry: answered,
                    lyrics,
                    ..
                } if answered == entry => Some(lyrics),
                _ => None,
            })
        {
            break found.expect("lyrics");
        }
    };
    assert_eq!(found.source, banana_core::lyrics::LyricsSource::File);
    assert_eq!(
        serde_json::to_value(&found).unwrap(),
        json!({"source": "file", "synced": [{"atMs": 500, "text": "down the gutter"}]})
    );
    core.shutdown().unwrap();
    worker.join().unwrap();
}

#[test]
fn an_owed_apple_sign_out_is_the_first_thing_the_worker_gets() {
    let scratch = Scratch::new("apple-owed-sign-out");
    let prefs = Preferences {
        apple_sign_out_owed: true,
        ..Preferences::default()
    };
    let (core, worker, _events, requests) = start_core_with_apple_prefs(&scratch, true, prefs);
    assert_eq!(
        requests.recv_timeout(WAIT).unwrap(),
        [banana_host::AppleRequest::SignOut]
    );
    core.shutdown().unwrap();
    worker.join().unwrap();
}

#[test]
fn the_apple_side_is_told_what_the_last_run_left() {
    use crate::core_thread::AppleLeft;
    for (owed, signed_in, left) in [
        (false, None, AppleLeft::MaybeSignedIn),
        (false, Some(true), AppleLeft::MaybeSignedIn),
        (false, Some(false), AppleLeft::SignedOut),
        (true, Some(false), AppleLeft::SignOutOwed),
    ] {
        let scratch = Scratch::new("apple-left");
        let (scanner, _started) = FakeScanner::new(vec![], real_scan(&scratch.art_dir()));
        let (library, _) = setup(&scratch, &[], ScanCache::default(), scanner);
        let (left_tx, told) = mpsc::channel();
        let start: crate::core_thread::AppleStart = Box::new(move |_, left| {
            left_tx.send(left).unwrap();
            Box::new(FakeApple {
                local: true,
                requests: mpsc::channel().0,
            }) as Box<dyn crate::core_thread::AppleSide>
        });
        let (core, worker) = CoreHandle::spawn_desktop_with_apple(
            HostMode::Demo,
            Preferences {
                apple_sign_out_owed: owed,
                apple_signed_in: signed_in,
                ..Preferences::default()
            },
            Box::new(MemoryPrefsBackend::default()),
            Some(library),
            None,
            Some(start),
            |_| true,
            |_| {},
        )
        .unwrap();
        assert_eq!(told.recv_timeout(WAIT).unwrap(), left);
        core.shutdown().unwrap();
        worker.join().unwrap();
    }
}
