//! The local library on the desktop side: the scan worker thread, the indexes
//! it produces, and the runtime the core thread drives.
//!
//! Nothing here touches `banana-host`. The core thread passes the results on
//! through [`crate::library_host`].
//!
//! * [`LibraryWorker`] runs one scan at a time on its own thread. Starting a
//!   scan cancels the running one, and only the newest scan's result is ever
//!   reported. Progress is throttled to one report per [`PROGRESS_INTERVAL`].
//! * [`Indexes`] holds the current id-to-path and artwork tables. It is the one
//!   shared object behind the artwork route ([`ArtSource`]) and the audio
//!   engine's [`PathResolver`], so a finished scan replaces both at once.
//! * [`LibraryRuntime`] owns the saved folders (`library.json`), the scan cache
//!   and the worker, and is used from the core thread only.

use crate::art::{ArtFile, ArtKey, ArtKind, ArtSource};
#[cfg(windows)]
use crate::folder_watch::FolderWatcher;
use banana_audio::{NativeEngine, PathResolver, SinkFactory};
use banana_core::ids::LocalId;
use banana_library::{
    ArtIndex, LocalLibrary, PathIndex, ScanCache, ScanOptions, ScanOutput, Skipped,
    scan_with as scan_disk,
};
use banana_playback::PlaybackEngine;
use banana_store::{LibraryRoots, MAX_LIBRARY_ROOTS, PrefsBackend, save_roots};
use std::{
    ffi::OsStr,
    fmt,
    io::{self, Write},
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Progress reaches the core thread at most this often.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// The art cache folder inside the data directory. [`clear_art_dir`] refuses any other name.
pub const ART_DIR_NAME: &str = "art";

fn log(line: &str) {
    let _ = writeln!(io::stderr().lock(), "{line}");
}

// ---- Shared indexes -------------------------------------------------------

/// The current library tables. Replaced whole after each finished scan.
#[derive(Default)]
pub struct Indexes {
    paths: RwLock<Arc<PathIndex>>,
    art: RwLock<Arc<ArtIndex>>,
}

impl fmt::Debug for Indexes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Indexes")
            .field("songs", &self.song_count())
            .field("art", &self.art_count())
            .finish()
    }
}

impl Indexes {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// The files of the current library. A scan puts a new table here; this one does not change.
    pub fn paths(&self) -> Arc<PathIndex> {
        Arc::clone(&self.paths.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// The song's file, and whether its title tag says the same as its name: see [`PathIndex::tag_names_file`].
    #[cfg(feature = "listen-together")]
    pub fn titled(&self, id: &LocalId) -> Option<(PathBuf, Option<bool>)> {
        let paths = self.paths();
        Some((paths.get(id)?.to_path_buf(), paths.tag_names_file(id)))
    }

    /// Replaces both tables. A reader sees the old pair or the new one, never a mix of the two.
    pub fn swap(&self, paths: PathIndex, art: ArtIndex) {
        // Art first: a new library never points at art that is not listed yet.
        *self.art.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(art);
        *self.paths.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(paths);
    }

    /// Empties the artwork table, for `ClearArtCache`. Song paths stay.
    pub fn clear_art(&self) {
        *self.art.write().unwrap_or_else(|e| e.into_inner()) = Arc::default();
    }

    pub fn song_count(&self) -> usize {
        self.paths.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn art_count(&self) -> usize {
        self.art.read().unwrap_or_else(|e| e.into_inner()).len()
    }
}

fn song_count(library: &LocalLibrary) -> u32 {
    u32::try_from(library.songs.len()).unwrap_or(u32::MAX)
}

fn kind_of(content_type: &str) -> Option<ArtKind> {
    match content_type {
        "image/jpeg" => Some(ArtKind::Jpeg),
        "image/png" => Some(ArtKind::Png),
        _ => None,
    }
}

impl ArtSource for Indexes {
    fn lookup(&self, key: &ArtKey, kind: ArtKind) -> Option<ArtFile> {
        // The scan index is keyed by the exact route, which carries the stored type.
        let route = format!("/art/{}.{}", key.to_hex(), kind.extension());
        let index = Arc::clone(&self.art.read().unwrap_or_else(|e| e.into_inner()));
        let listed = index.get(&route)?;
        (kind_of(listed.content_type)? == kind).then(|| ArtFile {
            path: listed.path.clone(),
            kind,
        })
    }
}

impl PathResolver for Indexes {
    fn resolve(&self, id: &LocalId) -> Option<PathBuf> {
        let paths = Arc::clone(&self.paths.read().unwrap_or_else(|e| e.into_inner()));
        paths.get(id).map(Path::to_path_buf)
    }
}

/// The audio engine for Local mode, resolving ids through the shared indexes.
/// It looks for an output device on its own thread, so building it is cheap.
pub fn native_engine(indexes: &Arc<Indexes>) -> Box<dyn PlaybackEngine + Send> {
    Box::new(NativeEngine::new(Arc::clone(indexes) as _, sink()))
}

#[cfg(not(feature = "cdp-test"))]
fn sink() -> SinkFactory {
    SinkFactory::Cpal
}

/// A test copy given `BANANA_TEST_SILENT_OUTPUT` plays into nothing at normal speed, so songs play on a computer
/// whose sound device cannot be opened, and nothing is heard.
#[cfg(feature = "cdp-test")]
fn sink() -> SinkFactory {
    if std::env::var_os("BANANA_TEST_SILENT_OUTPUT").is_none() {
        return SinkFactory::Cpal;
    }
    let clock = banana_audio::ManualClock::default();
    let ticks = clock.clone();
    let _ = thread::Builder::new()
        .name("banana-test-clock".into())
        .spawn(move || {
            let mut last = Instant::now();
            loop {
                thread::sleep(Duration::from_millis(5));
                let now = Instant::now();
                ticks.advance(now - last);
                last = now;
            }
        });
    SinkFactory::Null {
        rate: 48_000,
        channels: 2,
        clock,
    }
}

/// Builds the Local-mode audio engine over the shared indexes.
pub type EngineFactory = Box<dyn FnOnce(&Arc<Indexes>) -> Box<dyn PlaybackEngine + Send> + Send>;

// ---- Scanner and worker ---------------------------------------------------

/// Runs one scan. The disk scanner is the real one; tests substitute their own.
pub trait Scanner: Send + Sync {
    fn scan(
        &self,
        roots: &[PathBuf],
        previous: &ScanCache,
        art_dir: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u32),
    ) -> ScanOutput;

    /// [`Scanner::scan`] with the choices of this run. A scanner that has nothing to choose ignores them.
    fn scan_with(
        &self,
        roots: &[PathBuf],
        previous: &ScanCache,
        art_dir: &Path,
        cancel: &AtomicBool,
        _options: ScanOptions,
        progress: &mut dyn FnMut(u32),
    ) -> ScanOutput {
        self.scan(roots, previous, art_dir, cancel, progress)
    }
}

/// Scans the file system with `banana_library::scan_with`.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiskScanner;

impl Scanner for DiskScanner {
    fn scan(
        &self,
        roots: &[PathBuf],
        previous: &ScanCache,
        art_dir: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u32),
    ) -> ScanOutput {
        self.scan_with(
            roots,
            previous,
            art_dir,
            cancel,
            ScanOptions::default(),
            progress,
        )
    }

    fn scan_with(
        &self,
        roots: &[PathBuf],
        previous: &ScanCache,
        art_dir: &Path,
        cancel: &AtomicBool,
        options: ScanOptions,
        progress: &mut dyn FnMut(u32),
    ) -> ScanOutput {
        scan_disk(roots, previous, art_dir, cancel, options, progress)
    }
}

/// Lets a progress report through at most once per interval.
#[derive(Clone, Copy, Debug)]
pub struct Throttle {
    interval: Duration,
    last: Option<Instant>,
}

impl Throttle {
    pub const fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: None,
        }
    }

    /// True for the first call and then once per interval. A clock that runs
    /// backwards never admits early.
    pub fn admit(&mut self, now: Instant) -> bool {
        match self.last {
            Some(last) if now.saturating_duration_since(last) < self.interval => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

/// What the worker reports. `generation` names the scan that produced it.
#[derive(Debug)]
pub enum WorkerEvent {
    Progress {
        generation: u64,
        found: u32,
    },
    /// The scan panicked. The previous library stays.
    Failed {
        generation: u64,
    },
    /// A finished or cancelled scan. A cancelled output is partial: keep the
    /// previous library.
    Done {
        generation: u64,
        output: Box<ScanOutput>,
    },
}

struct ScanCommand {
    generation: u64,
    roots: Vec<PathBuf>,
    previous: ScanCache,
    options: ScanOptions,
    cancel: Arc<AtomicBool>,
}

/// One thread, one scan at a time, newest request wins. Dropping the worker
/// cancels the running scan and lets the thread end.
pub struct LibraryWorker {
    commands: mpsc::Sender<ScanCommand>,
    latest: Arc<AtomicU64>,
    cancel: Mutex<Arc<AtomicBool>>,
}

impl fmt::Debug for LibraryWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibraryWorker")
            .field("latest", &self.latest.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl LibraryWorker {
    /// `report` runs on the worker thread. It returns false when nobody listens
    /// any more, which ends the worker. A finished scan's cache is saved to
    /// `data_dir` here, off the core thread, before `Done` is reported.
    pub fn spawn(
        scanner: Arc<dyn Scanner>,
        data_dir: PathBuf,
        art_dir: PathBuf,
        report: impl Fn(WorkerEvent) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let (commands, queue) = mpsc::channel::<ScanCommand>();
        let latest = Arc::new(AtomicU64::new(0));
        let newest = Arc::clone(&latest);
        thread::Builder::new()
            .name("banana-scan".into())
            .spawn(move || {
                for command in queue {
                    let generation = command.generation;
                    // Superseded while it waited in the queue.
                    if newest.load(Ordering::Acquire) != generation {
                        continue;
                    }
                    let mut throttle = Throttle::new(PROGRESS_INTERVAL);
                    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                        scanner.scan_with(
                            &command.roots,
                            &command.previous,
                            &art_dir,
                            &command.cancel,
                            command.options,
                            &mut |found| {
                                if newest.load(Ordering::Acquire) == generation
                                    && throttle.admit(Instant::now())
                                {
                                    report(WorkerEvent::Progress { generation, found });
                                }
                            },
                        )
                    }));
                    let Ok(output) = outcome else {
                        log("library scan panicked");
                        if newest.load(Ordering::Acquire) == generation
                            && !report(WorkerEvent::Failed { generation })
                        {
                            break;
                        }
                        continue;
                    };
                    // A newer scan was requested while this one ran: its result is stale.
                    if newest.load(Ordering::Acquire) != generation {
                        continue;
                    }
                    if !output.cancelled && output.cache.save(&data_dir).is_err() {
                        log("library cache save failed");
                    }
                    if !report(WorkerEvent::Done {
                        generation,
                        output: Box::new(output),
                    }) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            commands,
            latest,
            cancel: Mutex::new(Arc::default()),
        })
    }

    /// Cancels the running scan and queues a new one. Returns its generation.
    pub fn start(&self, roots: Vec<PathBuf>, previous: ScanCache) -> u64 {
        self.start_with(roots, previous, ScanOptions::default())
    }

    /// [`LibraryWorker::start`] with the choices of this scan.
    pub fn start_with(
        &self,
        roots: Vec<PathBuf>,
        previous: ScanCache,
        options: ScanOptions,
    ) -> u64 {
        let flag = Arc::new(AtomicBool::new(false));
        let old = {
            let mut slot = self.cancel.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *slot, Arc::clone(&flag))
        };
        old.store(true, Ordering::Release);
        let generation = self.latest.fetch_add(1, Ordering::AcqRel) + 1;
        let _ = self.commands.send(ScanCommand {
            generation,
            roots,
            previous,
            options,
            cancel: flag,
        });
        generation
    }

    /// Cancels the running scan without starting another. Its cancelled output
    /// is still reported, so the caller can keep the previous library.
    pub fn cancel(&self) {
        self.cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .store(true, Ordering::Release);
    }
}

impl Drop for LibraryWorker {
    fn drop(&mut self) {
        self.cancel();
    }
}

// ---- Runtime --------------------------------------------------------------

/// The scan cache of the last run. With a big library reading it takes a good part of a second, so it is read beside
/// the start of the window, and only the core thread waits for it.
#[derive(Debug)]
pub enum SavedCache {
    Read(ScanCache),
    Reading(thread::JoinHandle<ScanCache>),
}

impl SavedCache {
    pub fn load(data_dir: &Path) -> Self {
        let dir = data_dir.to_path_buf();
        thread::Builder::new()
            .name("banana-library-load".into())
            .spawn(move || ScanCache::load(&dir))
            .map_or_else(|_| Self::Read(ScanCache::load(data_dir)), Self::Reading)
    }

    /// The cache, once it is read. One that cannot be read counts as empty, and the scan then reads every file.
    fn take(self) -> ScanCache {
        match self {
            Self::Read(cache) => cache,
            Self::Reading(reading) => reading.join().unwrap_or_default(),
        }
    }
}

/// Everything the core thread needs to run the local library.
pub struct LibrarySetup {
    pub roots: LibraryRoots,
    /// Where `library.json` is written.
    pub roots_store: Box<dyn PrefsBackend + Send>,
    pub cache: SavedCache,
    /// The data directory: the scan cache lives here.
    pub data_dir: PathBuf,
    /// The art cache: always `data_dir/art`.
    pub art_dir: PathBuf,
    pub indexes: Arc<Indexes>,
    pub scanner: Arc<dyn Scanner>,
    /// The choices every scan of this run starts with: which cover artwork comes first.
    pub scan_options: ScanOptions,
    /// Builds the audio engine the host keeps ready for Local mode.
    pub engine: EngineFactory,
}

impl fmt::Debug for LibrarySetup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibrarySetup")
            .field("roots", &self.roots.roots.len())
            .finish_non_exhaustive()
    }
}

/// How a folder-list change ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootsOutcome {
    /// Nothing to do: a repeat, a full list, or an index that is not there.
    Unchanged,
    /// The list changed and `library.json` is written.
    Saved,
    /// The list changed for this run, but the file could not be written.
    SaveFailed,
}

/// The first wait before a scan looks again at files another program held locked, and the longest wait.
#[cfg(windows)]
const BUSY_FIRST_WAIT: Duration = Duration::from_secs(3);
#[cfg(windows)]
const BUSY_LONGEST_WAIT: Duration = Duration::from_secs(60);
/// How many times in a row a scan is repeated for locked files, so a file that stays locked cannot cause endless scans.
#[cfg(windows)]
const BUSY_TRIES: u32 = 8;

/// Looks again, with a growing wait and a limit, at files that were locked while a scan read the folders. Closing a file
/// that was only read or left unchanged sends no folder notification, so nothing else would bring the song in.
#[cfg(windows)]
#[derive(Default)]
struct BusyRetry {
    at: Option<Instant>,
    tries: u32,
}

#[cfg(windows)]
impl BusyRetry {
    /// A scan finished and met `busy` locked files.
    fn scanned(&mut self, busy: u32, now: Instant) {
        if busy == 0 {
            *self = Self::default();
        } else if self.tries < BUSY_TRIES {
            let wait = (BUSY_FIRST_WAIT * 2u32.saturating_pow(self.tries)).min(BUSY_LONGEST_WAIT);
            self.tries += 1;
            self.at = Some(now + wait);
        } else {
            self.at = None;
        }
    }

    fn due(&self, now: Instant) -> bool {
        self.at.is_some_and(|at| now >= at)
    }
}

/// What a finished scan means for the core thread.
#[derive(Debug)]
pub enum ScanResult {
    /// Cancelled: the previous library and indexes stay.
    Cancelled,
    /// The indexes now hold the new scan; hand `library` to the host.
    Ready {
        library: Box<LocalLibrary>,
        skipped: Skipped,
    },
}

/// The core thread's view of the local library. Not `Send` state of its own:
/// built and used on the core thread only.
pub struct LibraryRuntime {
    roots: Vec<String>,
    roots_store: Box<dyn PrefsBackend + Send>,
    cache: ScanCache,
    art_dir: PathBuf,
    indexes: Arc<Indexes>,
    worker: LibraryWorker,
    /// The scan whose reports are current. Reports of an older scan are dropped.
    active_scan: Option<u64>,
    /// Watches the saved folders while Settings asks for it. Its thread ends when this is dropped.
    #[cfg(windows)]
    watch: Option<FolderWatcher>,
    #[cfg(windows)]
    watch_failed: bool,
    #[cfg(windows)]
    watch_exclusion: PathBuf,
    /// With watching off, looks only for the folders that could not be reached, so their return is still noticed.
    #[cfg(windows)]
    return_watch: Option<(Vec<String>, FolderWatcher)>,
    /// Files another program held locked in the last scan: when to look again, and how many times it has been tried.
    #[cfg(windows)]
    busy_retry: BusyRetry,
    scan_options: ScanOptions,
    initial: Option<LocalLibrary>,
    engine: Option<Box<dyn PlaybackEngine + Send>>,
    /// Song count and skipped counts of the library the host is showing.
    idle: (u32, Skipped),
}

impl fmt::Debug for LibraryRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LibraryRuntime")
            .field("roots", &self.roots.len())
            .field("indexes", &self.indexes)
            .finish_non_exhaustive()
    }
}

impl LibraryRuntime {
    /// Installs the cached snapshot when the saved folders still match it, then
    /// starts a background rescan if there are folders. `report` receives the
    /// worker's events on the worker thread.
    pub fn start(
        setup: LibrarySetup,
        report: impl Fn(WorkerEvent) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let LibrarySetup {
            roots,
            roots_store,
            cache,
            data_dir,
            art_dir,
            indexes,
            scanner,
            scan_options,
            engine,
        } = setup;
        let cache = cache.take();
        let paths: Vec<PathBuf> = roots.roots.iter().map(PathBuf::from).collect();
        // No saved folders: there is no library to install, only Demo.
        let mut idle = (0, Skipped::default());
        let initial = (!paths.is_empty())
            .then(|| cache.snapshot(&paths, &art_dir))
            .flatten()
            .map(|(library, song_paths, art)| {
                indexes.swap(song_paths, art);
                idle = (song_count(&library), cache.skipped());
                library
            });
        let engine = engine(&indexes);
        #[cfg(windows)]
        let watch_exclusion = data_dir.clone();
        let worker = LibraryWorker::spawn(scanner, data_dir, art_dir.clone(), report)?;
        let mut runtime = Self {
            roots: roots.roots,
            roots_store,
            cache,
            art_dir,
            indexes,
            worker,
            active_scan: None,
            #[cfg(windows)]
            watch: None,
            #[cfg(windows)]
            watch_failed: false,
            #[cfg(windows)]
            watch_exclusion,
            #[cfg(windows)]
            return_watch: None,
            #[cfg(windows)]
            busy_retry: BusyRetry::default(),
            scan_options,
            initial,
            engine: Some(engine),
            idle,
        };
        if !runtime.roots.is_empty() {
            runtime.rescan();
        }
        Ok(runtime)
    }

    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    /// The library rebuilt from the scan cache at start-up, once. None with no
    /// saved folders or no matching cache.
    pub fn take_initial(&mut self) -> Option<LocalLibrary> {
        self.initial.take()
    }

    /// The Local-mode engine, once, for the host to own.
    pub fn take_engine(&mut self) -> Option<Box<dyn PlaybackEngine + Send>> {
        self.engine.take()
    }

    /// Song count and skipped counts of the library the host is showing.
    pub fn idle(&self) -> (u32, Skipped) {
        self.idle
    }

    pub fn indexes(&self) -> &Arc<Indexes> {
        &self.indexes
    }

    /// The saved folders the last scan could not reach.
    pub fn missing_folders(&self) -> Vec<String> {
        let missing = self.cache.missing();
        self.roots
            .iter()
            .filter(|root| missing.iter().any(|path| path == Path::new(root)))
            .cloned()
            .collect()
    }

    /// Adds a folder the main thread already validated. A repeat or a full list is ignored.
    pub fn add_root(&mut self, root: String) -> RootsOutcome {
        if self.roots.len() >= MAX_LIBRARY_ROOTS || self.roots.contains(&root) {
            return RootsOutcome::Unchanged;
        }
        self.roots.push(root);
        self.persist_and_rescan()
    }

    pub fn remove_root(&mut self, index: usize) -> RootsOutcome {
        if index >= self.roots.len() {
            return RootsOutcome::Unchanged;
        }
        self.roots.remove(index);
        self.persist_and_rescan()
    }

    fn persist_and_rescan(&mut self) -> RootsOutcome {
        let saved = save_roots(
            &mut *self.roots_store,
            &LibraryRoots {
                schema: 1,
                roots: self.roots.clone(),
            },
        );
        // The list applies for this run even when the write fails.
        #[cfg(windows)]
        if let Some(watch) = &self.watch {
            watch.set_roots(&self.roots);
        }
        self.rescan();
        if saved.is_ok() {
            RootsOutcome::Saved
        } else {
            log("library folders save failed");
            RootsOutcome::SaveFailed
        }
    }

    /// Cancels the running scan and starts a new one over the saved folders.
    pub fn rescan(&mut self) -> u64 {
        let paths = self.roots.iter().map(PathBuf::from).collect();
        let generation = self
            .worker
            .start_with(paths, self.cache.clone(), self.scan_options);
        self.active_scan = Some(generation);
        generation
    }

    /// Whether a report belongs to the scan that is current. A scan that a newer one replaced can still have reports
    /// waiting in the queue; they must not change the library or the page.
    pub fn accept_scan_event(&mut self, event: &WorkerEvent) -> bool {
        let (generation, finished) = match event {
            WorkerEvent::Progress { generation, .. } => (*generation, false),
            WorkerEvent::Done { generation, .. } | WorkerEvent::Failed { generation } => {
                (*generation, true)
            }
        };
        if self.active_scan != Some(generation) {
            return false;
        }
        if finished {
            self.active_scan = None;
        }
        true
    }

    /// Follows the Settings switch on each core tick: starts or stops watching the saved folders, and starts a scan when
    /// files changed, or when a file that was locked is due to be read again, and no scan is running. True when it
    /// started one, so the page can show it.
    #[cfg(windows)]
    pub fn watch_for_changes(&mut self, enabled: bool, now: Instant) -> bool {
        if !enabled {
            self.watch = None;
            self.watch_failed = false;
            self.busy_retry = BusyRetry::default();
            return self.watch_for_return();
        }
        self.return_watch = None;
        if self.watch.is_none() && !self.watch_failed {
            match FolderWatcher::start(&self.roots, &self.watch_exclusion) {
                Ok(watch) => self.watch = Some(watch),
                Err(_) => {
                    // Tried once per time the switch is turned on, not on every tick.
                    log("library folder watch unavailable");
                    self.watch_failed = true;
                }
            }
        }
        // A finished batch waits for the running scan, so changes made during it are not lost.
        if self.active_scan.is_some() {
            return false;
        }
        let changed = self.watch.as_ref().is_some_and(FolderWatcher::take_changed);
        if changed {
            // New activity in the folders gets a fresh set of tries for locked files.
            self.busy_retry.tries = 0;
        }
        if !changed && !self.busy_retry.due(now) {
            return false;
        }
        self.busy_retry.at = None;
        self.rescan();
        true
    }

    /// With watching off, a folder that could not be reached still brings its songs up to date when it returns.
    #[cfg(windows)]
    fn watch_for_return(&mut self) -> bool {
        let missing = self.missing_folders();
        if missing.is_empty() {
            self.return_watch = None;
            return false;
        }
        if self
            .return_watch
            .as_ref()
            .is_none_or(|(watched, _)| *watched != missing)
        {
            // A new watcher reports a folder it could open, so a return just before this is not lost.
            self.return_watch = FolderWatcher::start(&missing, &self.watch_exclusion)
                .ok()
                .map(|watcher| (missing, watcher));
        }
        let returned = self.active_scan.is_none()
            && self
                .return_watch
                .as_ref()
                .is_some_and(|(_, watcher)| watcher.take_changed());
        if returned {
            self.rescan();
        }
        returned
    }

    /// The choices the next scan starts with. A change does not start a scan by itself.
    pub fn set_scan_options(&mut self, options: ScanOptions) {
        self.scan_options = options;
    }

    /// Deletes the cached artwork files, empties the artwork table, forgets the
    /// scan cache and rescans so the art is rebuilt. No other path is touched.
    pub fn clear_art(&mut self) -> io::Result<()> {
        let cleared = clear_art_dir(&self.art_dir);
        self.indexes.clear_art();
        self.cache = self.cache.without_art();
        self.rescan();
        cleared
    }

    /// Applies a finished scan. A cancelled one changes nothing.
    pub fn finish_scan(&mut self, output: ScanOutput) -> ScanResult {
        let ScanOutput {
            library,
            paths,
            art,
            skipped,
            cache,
            busy,
            cancelled,
        } = output;
        if cancelled {
            return ScanResult::Cancelled;
        }
        #[cfg(windows)]
        self.busy_retry.scanned(busy, Instant::now());
        #[cfg(not(windows))]
        let _ = busy;
        self.indexes.swap(paths, art);
        self.cache = cache;
        self.idle = (song_count(&library), skipped);
        ScanResult::Ready {
            library: Box::new(library),
            skipped,
        }
    }
}

/// Removes the regular files directly inside the art cache folder. The folder
/// must be named `art` and be a real directory (not a link); nothing outside it,
/// and no sub-folder, is touched. A missing folder is fine.
pub fn clear_art_dir(art_dir: &Path) -> io::Result<()> {
    if art_dir.file_name() != Some(OsStr::new(ART_DIR_NAME)) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let meta = match std::fs::symlink_metadata(art_dir) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut failed = false;
    for entry in std::fs::read_dir(art_dir)? {
        let Ok(entry) = entry else {
            failed = true;
            continue;
        };
        if entry.file_type().is_ok_and(|kind| kind.is_file())
            && std::fs::remove_file(entry.path()).is_err()
        {
            failed = true;
        }
    }
    if failed {
        Err(io::Error::other("art cache not fully cleared"))
    } else {
        Ok(())
    }
}
