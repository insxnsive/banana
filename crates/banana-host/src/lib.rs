//! Core-thread router: owns the session and turns decoded messages into
//! outbound messages, without touching any I/O.

use banana_api::{ApiError, AppleCatalog, MockAppleCatalog};
use banana_core::account::{AccountMatch, WipeReason};
use banana_core::ids::{StorefrontId, TrackIdentity};
use banana_core::player::{PlayerCommand, PlayerReport};
use banana_core::queue::{Origin, RepeatMode};
use banana_core::session::{AccountEvent, Command, Effect, Input, QueueSnapshot, Session};
use banana_core::track::{PlainText, SourceKind, SourceRef, TrackMeta};
use banana_ipc::{
    Inbound, IpcError, LOCKED_SETTINGS, LibMode, LibrarySnapshot, LocalLibrary, MAX_QUERY_BYTES,
    Outbound, ScanStatus, Sender, SettingKey, SettingsSnapshot, Skipped, TrayActionWire,
};
use banana_playback::{FakePlaybackEngine, FakeScript, PlaybackEngine};
use banana_store::Preferences;

use std::collections::HashSet;

mod apple;
mod demo_library;
mod local;
mod soundcloud;
pub use apple::{APPLE_ALLOWLIST_CAP, AppleAccount, AppleEvent, AppleRequest};
pub use local::ShellRequest;
pub use soundcloud::{LinkRequest, ResolvedLink, resolve_link};

/// Maximum number of results for a Demo search.
pub const DEMO_SEARCH_LIMIT: u8 = 25;
/// Collections stop filling at this many tracks.
pub const DEMO_COLLECTION_CAP: usize = 5_000;
/// Engine feedback rounds per call before the pump gives up.
pub const DEMO_PUMP_ROUNDS: usize = 16;
/// Longest stretch of virtual time one `tick` hands to the fake engine.
pub const DEMO_TICK_CAP_MS: u64 = 5_000;

/// `Demo` opens the session at startup and plays through a fake engine and
/// the mock catalog. `Local` plays from the supplied library and engine.
/// `HeadlessTest` opens the session the same way but sends
/// player commands out as `Outbound::Player`. `Live` stays locked until sign-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostMode {
    Demo,
    Local,
    HeadlessTest,
    Live,
}

#[derive(Debug)]
struct Demo {
    engine: Box<FakePlaybackEngine>,
    catalog: MockAppleCatalog,
    library: LibrarySnapshot,
    storefront: StorefrontId,
    last_tick_ms: u64,
}

pub struct Router {
    session: Session,
    mode: HostMode,
    demo: Option<Demo>,
    local_engine: Option<Box<dyn PlaybackEngine + Send>>,
    local: local::Local,
    roots: Vec<PlainText>,
    scan: ScanStatus,
    shell_requests: Vec<ShellRequest>,
    wiped: Vec<WipeReason>,
    quit: bool,
    log: Vec<String>,
    /// Device preferences. The router does no I/O: the app hands in what it
    /// loaded and takes the changes back to save.
    prefs: Preferences,
    prefs_dirty: bool,
    soundcloud: soundcloud::SoundCloud,
    apple: apple::Apple,
}

impl std::fmt::Debug for Router {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Router")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

fn idle_scan() -> ScanStatus {
    ScanStatus::Idle {
        songs: 0,
        skipped: Skipped::default(),
    }
}

impl Router {
    pub fn new(mode: HostMode) -> Self {
        match mode {
            HostMode::Demo => {
                Self::with_demo_fixtures(MockAppleCatalog::demo(), FakeScript::default())
            }
            // A native engine is supplied by the desktop with `with_local`.
            HostMode::Local => Self::with_local(
                Box::new(FakePlaybackEngine::new(FakeScript {
                    confirm_delay_ms: 0,
                    ..FakeScript::default()
                })),
                LocalLibrary::default(),
            ),
            HostMode::HeadlessTest | HostMode::Live => Self::build(mode, None, None),
        }
    }

    /// A `Demo` router over the given fixtures, for tests that script the
    /// catalog or the engine.
    pub fn with_demo_fixtures(catalog: MockAppleCatalog, script: FakeScript) -> Self {
        Self::build(HostMode::Demo, Some(Self::demo(catalog, script)), None)
    }

    /// Starts in Demo and keeps the supplied engine ready for a Local switch.
    pub fn with_engines(engine: Box<dyn PlaybackEngine + Send>) -> Self {
        Self::build(
            HostMode::Demo,
            Some(Self::demo(MockAppleCatalog::demo(), FakeScript::default())),
            Some(engine),
        )
    }

    /// Starts in Local with an initial library, such as a cached scan.
    pub fn with_local(engine: Box<dyn PlaybackEngine + Send>, library: LocalLibrary) -> Self {
        let mut router = Self::build(
            HostMode::Local,
            Some(Self::demo(MockAppleCatalog::demo(), FakeScript::default())),
            Some(engine),
        );
        router.set_library(library);
        router
    }

    fn demo(catalog: MockAppleCatalog, script: FakeScript) -> Demo {
        // Asking the mock for its storefront would use up a failure a test
        // queued for the first search or collection, so name it directly.
        let storefront = StorefrontId::new("us").expect("static storefront id is valid");
        Demo {
            engine: Box::new(FakePlaybackEngine::new(script)),
            catalog,
            library: demo_library::snapshot(),
            storefront,
            last_tick_ms: 0,
        }
    }

    fn build(
        mode: HostMode,
        demo: Option<Demo>,
        local_engine: Option<Box<dyn PlaybackEngine + Send>>,
    ) -> Self {
        let mut router = Self {
            session: Session::default(),
            mode,
            demo,
            local_engine,
            local: local::Local::default(),
            roots: Vec::new(),
            scan: idle_scan(),
            shell_requests: Vec::new(),
            wiped: Vec::new(),
            quit: false,
            log: Vec::new(),
            prefs: Preferences::default(),
            prefs_dirty: false,
            soundcloud: soundcloud::SoundCloud::default(),
            apple: apple::Apple::default(),
        };
        router.apply_saved_volume();
        if mode != HostMode::Live {
            // The setup effects are not part of any client conversation, but
            // Demo still lets its engine see them so the two agree.
            let _ = router.apply(Input::Account(AccountEvent::Reauthorized {
                result: AccountMatch::Confirmed,
            }));
        }
        router
    }

    pub fn mode(&self) -> HostMode {
        self.mode
    }

    /// Switches from Local to Demo. Returns the new snapshot and settings.
    pub fn enter_demo(&mut self) -> Vec<Outbound> {
        self.switch_mode(HostMode::Local, HostMode::Demo)
    }

    /// Switches from Demo to Local when a Local engine was configured.
    /// Returns the new snapshot and settings.
    pub fn enter_local(&mut self) -> Vec<Outbound> {
        if self.local_engine.is_none() {
            return Vec::new();
        }
        self.switch_mode(HostMode::Demo, HostMode::Local)
    }

    fn switch_mode(&mut self, from: HostMode, to: HostMode) -> Vec<Outbound> {
        if self.mode != from {
            return Vec::new();
        }
        self.soundcloud.invalidate_links();
        // Use the session's existing reset path so entry IDs and revisions
        // remain monotonic. A mode switch is internal, not a sign-out.
        for effect in self.session.handle(Input::Account(AccountEvent::SignedOut)) {
            if let Effect::Player(PlayerCommand::ResetSession) = effect {
                self.apply_engine_command(&PlayerCommand::ResetSession);
            }
        }
        if let Some(engine) = self.active_engine() {
            // Reports from an engine being parked cannot affect the next mode.
            engine.drain_reports();
        }
        self.mode = to;
        self.apply_saved_volume();
        if to == HostMode::Demo {
            self.local.set_library(LocalLibrary::default());
            self.scan = idle_scan();
        } else {
            self.local.invalidate_pages();
        }
        let _ = self.apply(Input::Account(AccountEvent::Reauthorized {
            result: AccountMatch::Confirmed,
        }));
        vec![
            self.snapshot_message(self.session.snapshot()),
            Outbound::Settings(self.settings_snapshot()),
        ]
    }

    /// Installs the scanner's data and abandons pages from the prior generation.
    pub fn set_library(&mut self, library: LocalLibrary) {
        self.local.set_library(library);
    }

    /// Updates folder display labels and switches modes at the empty boundary.
    /// Returns settings and, on a switch, the empty queue snapshot.
    pub fn set_roots(&mut self, roots: Vec<PlainText>) -> Vec<Outbound> {
        self.roots = roots;
        self.roots.truncate(16);
        // With Apple Music on, the mode was decided at startup and stays Local.
        let switched = if self.apple.enabled {
            Vec::new()
        } else if self.roots.is_empty() {
            self.enter_demo()
        } else {
            self.enter_local()
        };
        if switched.is_empty() {
            vec![Outbound::Settings(self.settings_snapshot())]
        } else {
            switched
        }
    }

    /// Returns the settings update for the page. A completed scan should
    /// install its library before publishing the Idle status.
    pub fn set_scan_status(&mut self, scan: ScanStatus) -> Vec<Outbound> {
        self.scan = scan;
        vec![Outbound::Settings(self.settings_snapshot())]
    }

    /// Takes shell work once, in the order the page requested it.
    pub fn take_shell_requests(&mut self) -> Vec<ShellRequest> {
        std::mem::take(&mut self.shell_requests)
    }

    pub fn snapshot(&self) -> QueueSnapshot {
        self.session.snapshot()
    }

    /// True once a tray Quit or a Shell `quit` arrived. The core loop exits on it.
    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    /// Hands in the preferences the app loaded at startup. Not a change: they
    /// are not saved back.
    pub fn set_preferences(&mut self, prefs: Preferences) {
        self.prefs = prefs;
        self.prefs.volume = self.prefs.volume.min(100);
        self.prefs_dirty = false;
        self.apply_saved_volume();
    }

    fn apply_saved_volume(&mut self) {
        if matches!(self.mode, HostMode::Demo | HostMode::Local) {
            self.apply_engine_command(&PlayerCommand::SetVolume {
                percent: self.prefs.volume,
                muted: self.prefs.muted,
            });
        }
    }

    pub fn preferences(&self) -> &Preferences {
        &self.prefs
    }

    /// The preferences to write to disk, once per change. `None` when nothing
    /// changed since the last call.
    pub fn take_prefs_to_save(&mut self) -> Option<Preferences> {
        std::mem::take(&mut self.prefs_dirty).then(|| self.prefs.clone())
    }

    /// The authoritative settings the page renders. Both modes persist the two
    /// shell settings. Local scan state and folder labels come from the shell.
    pub fn settings_snapshot(&self) -> SettingsSnapshot {
        SettingsSnapshot {
            mode: if self.mode == HostMode::Local {
                LibMode::Local
            } else {
                LibMode::Demo
            },
            keep_in_tray: self.prefs.close_to_tray,
            media_keys: self.prefs.media_keys,
            volume: self.prefs.volume,
            muted: self.prefs.muted,
            locked: LOCKED_SETTINGS.to_vec(),
            folders: self.roots.clone(),
            scan: self.scan,
        }
    }

    fn set_setting(&mut self, key: SettingKey, value: bool) -> Vec<Outbound> {
        let slot = match key {
            SettingKey::KeepInTray => &mut self.prefs.close_to_tray,
            SettingKey::MediaKeys => &mut self.prefs.media_keys,
        };
        if *slot != value {
            *slot = value;
            self.prefs_dirty = true;
        }
        vec![Outbound::Settings(self.settings_snapshot())]
    }

    /// Log lines since the last call: names only, never payloads.
    pub fn drain_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// Decodes one frame (length prefix plus JSON body) from `sender`'s channel.
    pub fn handle(&mut self, sender: Sender, frame: &[u8]) -> Vec<Outbound> {
        match banana_ipc::decode(frame, sender) {
            Ok((id, message)) => self.relay_with_id(id, message),
            Err(code) => {
                let mut outbound = vec![Outbound::Error { code }];
                self.local.drain_pages(&mut outbound);
                outbound
            }
        }
    }

    /// Relays a decoded message that has no envelope id. Search results carry
    /// `query_id` 0; use `relay_with_id` when the id is known.
    pub fn relay(&mut self, message: Inbound) -> Vec<Outbound> {
        self.relay_with_id(0, message)
    }

    pub fn relay_with_id(&mut self, id: u32, message: Inbound) -> Vec<Outbound> {
        let mut outbound = self.route(id, message);
        self.local.drain_pages(&mut outbound);
        outbound
    }

    fn route(&mut self, id: u32, message: Inbound) -> Vec<Outbound> {
        if let Some(outbound) = self.apple_inbound(id, &message) {
            return outbound;
        }
        let embedded = matches!(self.mode, HostMode::Demo | HostMode::Local);
        let (input, needs_snapshot) = match message {
            Inbound::Command(command) => match self.prepare(command) {
                Ok(command) => (Input::Command(command), true),
                Err(code) => return vec![Outbound::Error { code }],
            },
            Inbound::PlayerReport(report)
                if self.mode != HostMode::Local && self.soundcloud.active.is_none() =>
            {
                (Input::Player(report), false)
            }
            Inbound::SignOut => {
                self.soundcloud.invalidate_links();
                (Input::Account(AccountEvent::SignedOut), true)
            }
            Inbound::AddSoundCloudLink(permalink) if embedded && self.soundcloud.enabled => {
                return self.soundcloud.request_link(permalink);
            }
            Inbound::Activate => return vec![self.snapshot_message(self.session.snapshot())],
            Inbound::Quit => {
                self.quit = true;
                return Vec::new();
            }
            Inbound::WindowClosed => return Vec::new(),
            Inbound::RequestLibrary => {
                return vec![match self.mode {
                    HostMode::Demo => Outbound::Library(
                        self.demo.as_ref().expect("Demo fixtures").library.clone(),
                    ),
                    HostMode::Local => self
                        .local
                        .request_library()
                        .unwrap_or_else(|code| Outbound::Error { code }),
                    HostMode::HeadlessTest | HostMode::Live => Outbound::Error {
                        code: IpcError::NotAllowed,
                    },
                }];
            }
            Inbound::RequestSettings => {
                let mut outbound = vec![Outbound::Settings(self.settings_snapshot())];
                outbound.extend(self.apple_status());
                return outbound;
            }
            Inbound::SetSetting { key, value } => return self.set_setting(key, value),
            // The desktop shell consumes this for its native frame before the host sees it; a direct host caller keeps
            // it as a harmless no-op because the host owns no window chrome.
            Inbound::WindowTheme { .. } => return Vec::new(),
            Inbound::AddFolder if embedded => return self.queue_shell(ShellRequest::PickFolder),
            Inbound::RemoveFolder { index } if embedded => {
                if usize::from(index) >= self.roots.len() {
                    return vec![Outbound::Error {
                        code: IpcError::Bounds,
                    }];
                }
                return self.queue_shell(ShellRequest::RemoveRoot(index));
            }
            Inbound::Rescan if embedded => return self.queue_shell(ShellRequest::Rescan),
            Inbound::ClearArtCache if embedded => {
                return self.queue_shell(ShellRequest::ClearArtCache);
            }
            Inbound::Search { query } if embedded => return vec![self.search(id, &query)],
            Inbound::TrayAction(action) if embedded => match action {
                TrayActionWire::PlayPause => (Input::Command(Command::TogglePlay), true),
                TrayActionWire::Next => (Input::Command(Command::Next), true),
                TrayActionWire::Previous => (Input::Command(Command::Previous), true),
                TrayActionWire::ToggleShuffle => {
                    let QueueSnapshot::Open { shuffle, .. } = self.session.snapshot() else {
                        return Vec::new();
                    };
                    (Input::Command(Command::SetShuffle { on: !shuffle }), true)
                }
                // The same cycle as the player bar's Repeat button, from the core's current mode.
                TrayActionWire::CycleRepeat => {
                    let QueueSnapshot::Open { repeat, .. } = self.session.snapshot() else {
                        return Vec::new();
                    };
                    let mode = match repeat {
                        RepeatMode::Off => RepeatMode::All,
                        RepeatMode::All => RepeatMode::One,
                        RepeatMode::One => RepeatMode::Off,
                    };
                    (Input::Command(Command::SetRepeat { mode }), true)
                }
                TrayActionWire::ShowWindow => {
                    return vec![self.snapshot_message(self.session.snapshot())];
                }
                TrayActionWire::Quit => {
                    self.quit = true;
                    return Vec::new();
                }
            },
            Inbound::Search { .. }
            | Inbound::AddSoundCloudLink(_)
            | Inbound::AddFolder
            | Inbound::RemoveFolder { .. }
            | Inbound::Rescan
            | Inbound::ClearArtCache
            | Inbound::PlayerReport(_)
            | Inbound::Authorized { .. }
            | Inbound::AuthFailed { .. }
            | Inbound::RequestDiagnostics
            | Inbound::TrayAction(_)
            | Inbound::AppleSignIn { .. }
            | Inbound::AppleSignOut
            | Inbound::AppleRetry
            | Inbound::AppleSearch { .. }
            | Inbound::AppleArtist { .. }
            | Inbound::AppleMix { .. }
            | Inbound::AppleBrowse(_)
            | Inbound::AppleHiResArt { .. } => {
                return vec![Outbound::Error {
                    code: IpcError::NotAllowed,
                }];
            }
        };

        let reply_with_settings =
            embedded && matches!(&input, Input::Command(Command::SetVolume { .. }));
        let (mut outbound, sent_snapshot) = self.apply(input);
        if needs_snapshot && !sent_snapshot {
            outbound.push(self.snapshot_message(self.session.snapshot()));
        }
        if reply_with_settings {
            outbound.push(Outbound::Settings(self.settings_snapshot()));
        }
        outbound
    }

    fn queue_shell(&mut self, request: ShellRequest) -> Vec<Outbound> {
        self.shell_requests.push(request);
        Vec::new()
    }

    /// Feeds the clock to the session so a pending handoff can complete. In
    /// Demo the fake engine first plays the time since the last tick.
    pub fn tick(&mut self, now_ms: u64) -> Vec<Outbound> {
        let mut outbound = Vec::new();
        if let Some(demo) = &mut self.demo {
            let elapsed = now_ms
                .saturating_sub(demo.last_tick_ms)
                .min(DEMO_TICK_CAP_MS);
            demo.last_tick_ms = demo.last_tick_ms.max(now_ms);
            if self.mode == HostMode::Demo {
                demo.engine
                    .advance(u32::try_from(elapsed).expect("capped at DEMO_TICK_CAP_MS"));
                outbound = self.pump(Vec::new());
            }
        }
        outbound.extend(self.apply(Input::Tick { now_ms }).0);
        self.local.drain_pages(&mut outbound);
        outbound
    }

    /// Wipe completions since the last call, for the app to coordinate.
    pub fn take_wiped(&mut self) -> Vec<WipeReason> {
        std::mem::take(&mut self.wiped)
    }

    /// UI metadata never assigns a core lane position, and Demo fills
    /// collections from its library or catalog because the decoder leaves them empty.
    fn prepare(&mut self, command: Command) -> Result<Command, IpcError> {
        Ok(match command {
            Command::QueueSoundCloud { .. } => return Err(IpcError::NotAllowed),
            Command::PlayNow { track, .. } => Command::PlayNow {
                track: self.prepare_track(track)?,
                origin: Origin::Pick,
            },
            Command::PlayNext { track } => Command::PlayNext {
                track: self.prepare_track(track)?,
            },
            Command::AddToEnd { track } => Command::AddToEnd {
                track: self.prepare_track(track)?,
            },
            Command::StartCollection {
                source, start_at, ..
            } if self.mode == HostMode::Local => {
                let (tracks, start_at) = self
                    .local
                    .collection(&source, start_at)
                    .map_err(|_| IpcError::Bounds)?;
                if start_at as usize >= tracks.len() {
                    return Err(IpcError::Bounds);
                }
                Command::StartCollection {
                    source,
                    tracks,
                    start_at,
                }
            }
            Command::StartCollection {
                source, start_at, ..
            } if self.mode == HostMode::Demo => {
                let tracks = self.collection(&source).map_err(|error| {
                    self.log
                        .push(format!("catalog error on collection: {error:?}"));
                    IpcError::NotAllowed
                })?;
                Command::StartCollection {
                    source,
                    tracks,
                    start_at,
                }
            }
            command => command,
        })
    }

    fn prepare_track(&self, track: TrackMeta) -> Result<TrackMeta, IpcError> {
        if self.apple.enabled
            && matches!(
                track.identity,
                TrackIdentity::Catalog(_) | TrackIdentity::LibraryUpload(_)
            )
        {
            // Never the page's metadata: only what Apple search or lookup results gave the router.
            return self
                .allowed_apple_track(&track.identity)
                .cloned()
                .ok_or(IpcError::NotAllowed);
        }
        match (&track.identity, self.mode) {
            (TrackIdentity::Local(id), HostMode::Local) => {
                self.local.track(id).cloned().ok_or(IpcError::Bounds)
            }
            (TrackIdentity::SoundCloud(_), _)
            | (TrackIdentity::Local(_), HostMode::Demo)
            | (_, HostMode::Local) => Err(IpcError::NotAllowed),
            _ => Ok(track),
        }
    }

    fn search(&mut self, id: u32, query: &str) -> Outbound {
        if query.len() > MAX_QUERY_BYTES {
            return Outbound::Error {
                code: IpcError::Bounds,
            };
        }
        if self.mode == HostMode::Local {
            return self.local.search(id, query);
        }
        let demo = self.demo.as_ref().expect("search runs in Demo or Local");
        match demo
            .catalog
            .search_songs(&demo.storefront, query, DEMO_SEARCH_LIMIT, 0)
        {
            Ok(page) => {
                let needle = query.trim().to_lowercase();
                let matches_library = demo
                    .library
                    .songs
                    .iter()
                    .filter_map(|song| demo_library::track(&demo.library, song))
                    .filter(|track| {
                        track.title.as_str().to_lowercase().contains(&needle)
                            || track.artist.as_str().to_lowercase().contains(&needle)
                            || track.album.as_ref().is_some_and(|album| {
                                album.as_str().to_lowercase().contains(&needle)
                            })
                    });
                let mut seen = HashSet::new();
                let tracks = page
                    .items
                    .into_iter()
                    .chain(matches_library)
                    .filter(|track| seen.insert(track.identity.clone()))
                    .take(usize::from(DEMO_SEARCH_LIMIT))
                    .collect();
                Outbound::SearchResults {
                    query_id: id,
                    tracks,
                }
            }
            Err(error) => {
                self.log.push(format!("catalog error on search: {error:?}"));
                Outbound::Error {
                    code: IpcError::NotAllowed,
                }
            }
        }
    }

    fn collection(&self, source: &SourceRef) -> Result<Vec<TrackMeta>, ApiError> {
        let demo = self.demo.as_ref().expect("collections fill in Demo only");
        if source.kind == SourceKind::Album {
            let album = demo
                .library
                .albums
                .iter()
                .find(|album| album.id == source.id.as_str())
                .ok_or(ApiError::NotFound)?;
            return album
                .song_ids
                .iter()
                .map(|id| {
                    let song = demo.library.songs.iter().find(|song| song.id == *id)?;
                    demo_library::track(&demo.library, song)
                })
                .collect::<Option<Vec<_>>>()
                .ok_or(ApiError::NotFound);
        }
        let mut tracks = Vec::new();
        let mut cursor = None;
        loop {
            let page = demo
                .catalog
                .collection_tracks(&demo.storefront, source, cursor.as_ref())?;
            tracks.extend(page.items);
            if tracks.len() >= DEMO_COLLECTION_CAP {
                tracks.truncate(DEMO_COLLECTION_CAP);
                break;
            }
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok(tracks)
    }

    fn snapshot_message(&self, mut snapshot: QueueSnapshot) -> Outbound {
        self.apple_art(&mut snapshot);
        if self.mode == HostMode::Local || self.soundcloud.enabled {
            local::snapshot(snapshot)
        } else {
            Outbound::Snapshot(snapshot)
        }
    }

    /// Runs one input and maps its effects. The flag says a snapshot was sent.
    fn apply(&mut self, input: Input) -> (Vec<Outbound>, bool) {
        let mut outbound = Vec::new();
        let mut sent_snapshot = false;
        let mut players = Vec::new();
        self.map_effects(input, &mut outbound, &mut sent_snapshot, &mut players);
        if matches!(self.mode, HostMode::Demo | HostMode::Local) {
            for message in self.pump(players) {
                sent_snapshot |= matches!(message, Outbound::Snapshot(_));
                outbound.push(message);
            }
        }
        (outbound, sent_snapshot)
    }

    /// Feeds one input to the session. Player commands go out as
    /// `Outbound::Player` in external modes and to the engine in Demo or Local.
    fn map_effects(
        &mut self,
        input: Input,
        outbound: &mut Vec<Outbound>,
        sent_snapshot: &mut bool,
        players: &mut Vec<PlayerCommand>,
    ) {
        let embedded = matches!(self.mode, HostMode::Demo | HostMode::Local);
        for effect in self.session.handle(input) {
            match &effect {
                Effect::Player(PlayerCommand::SetVolume { percent, muted })
                    if embedded && (self.prefs.volume, self.prefs.muted) != (*percent, *muted) =>
                {
                    self.prefs.volume = *percent;
                    self.prefs.muted = *muted;
                    self.prefs_dirty = true;
                }
                _ => {}
            }
            outbound.push(match effect {
                Effect::State(snapshot) => {
                    *sent_snapshot = true;
                    self.snapshot_message(snapshot)
                }
                Effect::Player(command) if embedded => {
                    players.push(command);
                    continue;
                }
                Effect::Player(command) => Outbound::Player(command),
                Effect::Prompt(prompt) => Outbound::Prompt(prompt),
                Effect::Notice(notice) => Outbound::Notice(notice),
                Effect::Wiped(reason) => {
                    self.wiped.push(reason);
                    continue;
                }
            });
        }
    }

    fn active_engine(&mut self) -> Option<&mut (dyn PlaybackEngine + Send + 'static)> {
        match self.mode {
            HostMode::Demo => self
                .demo
                .as_mut()
                .map(|demo| demo.engine.as_mut() as &mut (dyn PlaybackEngine + Send)),
            HostMode::Local => self.local_engine.as_deref_mut(),
            HostMode::Live | HostMode::HeadlessTest => None,
        }
    }

    fn apply_engine_command(&mut self, command: &PlayerCommand) -> bool {
        if !self.soundcloud.enabled {
            return self.apply_apple_then_base(command, None);
        }
        let routed = self
            .soundcloud
            .route(command, self.session.current_unavailable());
        // The Apple engine checks the Apple items coming up in the queue's own order, also behind a SoundCloud item that
        // the SoundCloud route keeps from the base engine.
        let lookahead = match command {
            PlayerCommand::LoadWindow(window) => Some(&window.next),
            _ => None,
        };
        match routed {
            Some(routed) => self.apply_apple_then_base(&routed, lookahead),
            None => {
                if self.apple.enabled
                    && let PlayerCommand::LoadWindow(window) = command
                {
                    self.apple.lookahead_only(window);
                }
                true
            }
        }
    }

    /// The Apple route runs after the SoundCloud route, on what that route left for the base engine. `lookahead` is the
    /// window's own next two slots, for the Apple engine.
    fn apply_apple_then_base(
        &mut self,
        command: &PlayerCommand,
        lookahead: Option<&[Option<banana_core::player::WindowSlot>; 2]>,
    ) -> bool {
        if !self.apple.enabled {
            return self.apply_base_command(command);
        }
        let command = self
            .apple
            .route(command, self.session.current_unavailable(), lookahead);
        command
            .as_ref()
            .is_none_or(|command| self.apply_base_command(command))
    }

    fn apply_base_command(&mut self, command: &PlayerCommand) -> bool {
        let result = self
            .active_engine()
            .expect("embedded engine")
            .apply(command);
        if let Err(error) = result {
            self.log.push(format!("engine error: {error:?}"));
        }
        result.is_ok()
    }

    /// Applies player commands to the current embedded engine and feeds its
    /// reports back to the session until both are quiet, for at most
    /// `DEMO_PUMP_ROUNDS` rounds. The engine's pending reports are drained
    /// even when there are no commands, so `tick` can use it too.
    fn pump(&mut self, mut commands: Vec<PlayerCommand>) -> Vec<Outbound> {
        let mut outbound = Vec::new();
        let mut sent_snapshot = false;
        let stop = run_pump(
            self,
            &mut commands,
            |router, commands| {
                for command in commands.drain(..) {
                    if !router.apply_engine_command(&command) {
                        return None;
                    }
                }
                let reports = router
                    .active_engine()
                    .expect("embedded engine")
                    .drain_reports();
                Some(
                    if router.soundcloud.active.is_some() || router.apple.active.is_some() {
                        Vec::new()
                    } else {
                        reports
                    },
                )
            },
            |router, reports, commands| {
                for report in reports {
                    router.map_effects(
                        Input::Player(report),
                        &mut outbound,
                        &mut sent_snapshot,
                        commands,
                    );
                }
            },
        );
        if stop == PumpStop::Capped {
            self.log.push(format!(
                "engine pump stopped after {DEMO_PUMP_ROUNDS} rounds"
            ));
        }
        outbound
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PumpStop {
    Quiet,
    EngineError,
    Capped,
}

/// The pump loop on its own so its round cap can be tested without a real
/// feedback loop. `engine` applies the pending commands and returns the
/// reports, or `None` on an engine error. `feed` hands the reports to the
/// session and collects the next commands.
fn run_pump<S>(
    state: &mut S,
    commands: &mut Vec<PlayerCommand>,
    mut engine: impl FnMut(&mut S, &mut Vec<PlayerCommand>) -> Option<Vec<PlayerReport>>,
    mut feed: impl FnMut(&mut S, Vec<PlayerReport>, &mut Vec<PlayerCommand>),
) -> PumpStop {
    for _ in 0..DEMO_PUMP_ROUNDS {
        let Some(reports) = engine(state, commands) else {
            return PumpStop::EngineError;
        };
        if reports.is_empty() && commands.is_empty() {
            return PumpStop::Quiet;
        }
        feed(state, reports, commands);
    }
    PumpStop::Capped
}

#[cfg(test)]
mod pump_tests {
    use super::*;
    use banana_core::ids::EntryId;

    #[test]
    fn an_endless_feedback_loop_stops_after_the_round_cap() {
        // (applied, fed)
        let mut counts = (0_usize, 0_usize);
        let stop = run_pump(
            &mut counts,
            &mut vec![PlayerCommand::Play],
            |counts, commands| {
                counts.0 += commands.drain(..).count();
                Some(vec![PlayerReport::Started {
                    entry: EntryId::from_raw(1),
                }])
            },
            |counts, _, commands| {
                counts.1 += 1;
                commands.push(PlayerCommand::Play);
            },
        );
        assert_eq!(stop, PumpStop::Capped);
        assert_eq!(counts, (DEMO_PUMP_ROUNDS, DEMO_PUMP_ROUNDS));
    }

    #[test]
    fn an_engine_error_stops_the_pump_at_once() {
        let mut rounds = 0_usize;
        let stop = run_pump(
            &mut rounds,
            &mut vec![PlayerCommand::Play],
            |rounds, _| {
                *rounds += 1;
                None
            },
            |_, _, _| unreachable!("no reports after an engine error"),
        );
        assert_eq!(stop, PumpStop::EngineError);
        assert_eq!(rounds, 1);
    }

    #[test]
    fn a_quiet_engine_ends_the_pump_in_one_round() {
        let stop = run_pump(
            &mut (),
            &mut Vec::new(),
            |_, _| Some(Vec::new()),
            |_, _, _| unreachable!("nothing to feed"),
        );
        assert_eq!(stop, PumpStop::Quiet);
    }

    #[test]
    fn the_demo_engine_logs_its_error_by_name_and_stops() {
        let mut router = Router::new(HostMode::Demo);
        router
            .demo
            .as_mut()
            .expect("demo router has a demo engine")
            .engine
            .crash();
        let _ = router.drain_log();
        let _ = router.pump(vec![PlayerCommand::Play]);
        let log = router.drain_log();
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].starts_with("engine error: "), "{log:?}");
    }
}
