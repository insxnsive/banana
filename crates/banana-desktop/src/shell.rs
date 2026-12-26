//! Headless shell logic for the desktop app: startup errors and exit codes,
//! tray routing, close-to-tray, and the media pipeline. Everything here is
//! testable without a window. `main.rs` only wires it to the event loop.

use banana_os::{CloseOutcome, on_window_close};

/// Window class and single-instance id. Must equal `config::WINDOW_CLASS`,
/// because the second instance finds the first by its window class.
pub const INSTANCE_APP_ID: &str = "Banana.Main";

/// Icon resource ordinals in `banana.rc`: 1 is the yellow app icon (window and
/// taskbar), 2 is the dark tile for the tray, 3 is the Christmas icon for all of
/// them while the Christmas theme is on. 1 stays the lowest, so the exe keeps
/// the yellow icon.
pub const APP_ICON_ORDINAL: u16 = 1;
pub const TRAY_ICON_ORDINAL: u16 = 2;
pub const CHRISTMAS_ICON_ORDINAL: u16 = 3;

/// No new web view could be built after the old one failed. A page that stops answering or keeps failing never ends
/// the app by itself: rebuilds wait instead (bridge.rs `Probe`).
pub const EXIT_FATAL: u8 = 7;

/// A failure before the event loop runs. Each kind maps to one exit code and
/// one message box text. Messages carry names only, never values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupError {
    /// The WebView2 environment variables are unsafe. Holds the variable name.
    Env(String),
    /// The WebView2 runtime is not installed.
    WebView2Missing,
    /// Another setup step failed. Holds a fixed step name.
    Setup(&'static str),
}

impl StartupError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Env(_) => 4,
            Self::WebView2Missing => 5,
            Self::Setup(_) => 6,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Env(name) => format!(
                "Banana cannot start because the environment variable {name} changes how the web view runs. Remove it and start Banana again."
            ),
            Self::WebView2Missing => "Banana needs the Microsoft Edge WebView2 Runtime. Install it from Microsoft and start Banana again.".into(),
            Self::Setup("web view") => "Banana could not start because Microsoft Edge WebView2 did not start. Restart your PC and try again.".into(),
            Self::Setup(step) => format!("Banana could not start ({step})."),
        }
    }
}

/// Whether a close request while the mini player is open asks Banana to end. The main window is hidden then, so its
/// close button cannot have been clicked. A close button or Alt+F4 sends the message to its window; an installer or
/// `taskkill` posts it to the queue, which also tells the mini window's requests apart.
pub fn closed_from_outside(mini_open: bool, main_window: bool, posted: bool) -> bool {
    mini_open && (main_window || posted)
}

/// What the shell does with the window when the user closes it. Closing hides
/// the window only when a tray icon exists to bring it back and the "Keep in
/// tray" setting is on; otherwise the session ends.
pub fn close_action(tray_present: bool, keep_in_tray: bool) -> CloseOutcome {
    on_window_close(tray_present && keep_in_tray)
}

#[cfg(any(windows, target_os = "macos"))]
pub use controls::*;

#[cfg(any(windows, target_os = "macos"))]
mod controls {
    use crate::media::{KeyGate, MediaSync};
    use banana_core::ids::EntryId;
    use banana_core::session::QueueSnapshot;
    use banana_ipc::TrayActionWire;
    use banana_os::{
        MediaControls, MediaKey, MediaPlayback, OsError, TrayAction, media_key_to_tray_action,
        snapshot_to_media,
    };

    /// What the event loop does for a tray action.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum TrayRoute {
        /// Show, restore and focus the window, then activate the core.
        ShowWindow,
        /// Ask the core to quit.
        Quit,
        /// Forward to the core as a Shell tray frame.
        Core(TrayActionWire),
    }

    pub fn route_tray(action: TrayAction) -> TrayRoute {
        match action {
            TrayAction::ShowWindow => TrayRoute::ShowWindow,
            TrayAction::Quit => TrayRoute::Quit,
            other => TrayRoute::Core(tray_to_wire(other)),
        }
    }

    /// Maps a tray action to its IPC wire name.
    pub fn tray_to_wire(action: TrayAction) -> TrayActionWire {
        match action {
            TrayAction::ShowWindow => TrayActionWire::ShowWindow,
            TrayAction::PlayPause => TrayActionWire::PlayPause,
            TrayAction::Next => TrayActionWire::Next,
            TrayAction::Previous => TrayActionWire::Previous,
            TrayAction::ToggleShuffle => TrayActionWire::ToggleShuffle,
            TrayAction::CycleRepeat => TrayActionWire::CycleRepeat,
            TrayAction::Quit => TrayActionWire::Quit,
        }
    }

    fn error_slot(error: OsError) -> usize {
        match error {
            OsError::DuplicateHandler => 0,
            OsError::Unavailable => 1,
            OsError::AlreadyRunning => 2,
            OsError::SecretInDiagnostics => 3,
        }
    }

    /// Snapshots in, system panel pushes out, media keys in, tray actions out.
    ///
    /// Owns the controls, the change tracker (`MediaSync`), the key filter
    /// (`KeyGate`) and the last playing state it saw, which the key filter
    /// needs. Lives on the main thread.
    #[derive(Debug)]
    pub struct MediaPipeline<C: MediaControls> {
        controls: C,
        sync: MediaSync,
        gate: KeyGate,
        playing: bool,
        /// The current song of the last snapshot, without Up next, so a new position can stand in for a whole snapshot.
        last: Option<QueueSnapshot>,
        demo_mode: bool,
        reported: [bool; 4],
        /// The "Media keys" setting. Off drops every key before routing. The
        /// controls stay attached and keep showing metadata.
        keys_enabled: bool,
    }

    impl<C: MediaControls> MediaPipeline<C> {
        /// Attaches `handler` to the controls, once, before any snapshot push.
        /// The handler runs on a system thread: it must only forward the key.
        pub fn attach(
            mut controls: C,
            demo_mode: bool,
            handler: Box<dyn FnMut(MediaKey) + Send>,
        ) -> Result<Self, OsError> {
            controls.attach(handler)?;
            Ok(Self {
                controls,
                sync: MediaSync::default(),
                gate: KeyGate::default(),
                playing: false,
                last: None,
                demo_mode,
                reported: [false; 4],
                keys_enabled: true,
            })
        }

        /// Turns key handling on or off. Never detaches the controls: the
        /// system panel cannot be detached twice safely.
        pub fn set_keys_enabled(&mut self, enabled: bool) {
            self.keys_enabled = enabled;
        }

        /// Follows the host's mode: Demo shows the placeholder album, Local shows
        /// the real one. A change pushes the metadata again on the next snapshot.
        pub fn set_demo_mode(&mut self, demo_mode: bool) {
            self.demo_mode = demo_mode;
        }

        /// Pushes what changed to the system panel and remembers the playing
        /// state for the key filter. Returns an error only the first time each
        /// kind occurs, so the caller can log it once.
        pub fn on_snapshot(&mut self, snapshot: &QueueSnapshot, now_ms: u64) -> Option<OsError> {
            self.last = Some(snapshot.without_queue());
            self.push(snapshot, now_ms)
        }

        /// The song `entry` moved to `position_ms`: the same as a snapshot that differs from the last one only in that.
        pub fn on_position(
            &mut self,
            entry: EntryId,
            position_ms: u32,
            now_ms: u64,
        ) -> Option<OsError> {
            let mut snapshot = self.last.take()?;
            let error = match &mut snapshot {
                QueueSnapshot::Open {
                    current: Some(view),
                    position_ms: shown,
                    ..
                } if view.entry.id == entry => {
                    *shown = position_ms;
                    self.push(&snapshot, now_ms)
                }
                _ => None,
            };
            self.last = Some(snapshot);
            error
        }

        fn push(&mut self, snapshot: &QueueSnapshot, now_ms: u64) -> Option<OsError> {
            let (_, playback) = snapshot_to_media(snapshot, self.demo_mode);
            // The system panel keeps showing confirmed playback only (paused while an Apple start is pending). The key
            // filter also treats pending play as playing, so an explicit Pause or Toggle stops the start while an
            // explicit Play (redundant) is dropped instead of acted on as a toggle.
            let pending = matches!(
                snapshot,
                QueueSnapshot::Open {
                    playing: false,
                    play_pending: true,
                    ..
                }
            );
            self.playing = matches!(playback, MediaPlayback::Playing { .. }) || pending;
            let error = self
                .sync
                .apply(&mut self.controls, snapshot, self.demo_mode, now_ms)
                .err()?;
            let seen = &mut self.reported[error_slot(error)];
            if *seen {
                None
            } else {
                *seen = true;
                Some(error)
            }
        }

        /// Filters a pressed key and maps it to the tray action for the core.
        pub fn on_key(&mut self, key: MediaKey, now_ms: u64) -> Option<TrayAction> {
            // Off means off: the filter does not even see the key.
            if !self.keys_enabled {
                return None;
            }
            if self.gate.should_forward(key, self.playing, now_ms) {
                media_key_to_tray_action(key)
            } else {
                None
            }
        }
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
pub(crate) mod tests {
    use super::*;
    use banana_core::ids::{CatalogId, EntryId, TrackIdentity};
    use banana_core::player::Availability;
    use banana_core::queue::{Entry, Origin, RepeatMode};
    use banana_core::session::{EntryView, QueueSnapshot};
    use banana_core::track::{PlainText, TrackMeta};
    use banana_ipc::TrayActionWire;
    use banana_os::{MediaControls, MediaKey, MediaPlayback, NowPlayingMeta, OsError, TrayAction};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Default)]
    struct Recorder {
        metadata: Arc<Mutex<Vec<Option<NowPlayingMeta>>>>,
        playback: Arc<Mutex<Vec<MediaPlayback>>>,
        fail_attach: bool,
        fail_pushes: bool,
    }

    impl MediaControls for Recorder {
        fn attach(&mut self, _: Box<dyn FnMut(MediaKey) + Send>) -> Result<(), OsError> {
            if self.fail_attach {
                Err(OsError::DuplicateHandler)
            } else {
                Ok(())
            }
        }
        fn set_metadata(&mut self, meta: Option<&NowPlayingMeta>) -> Result<(), OsError> {
            self.metadata.lock().unwrap().push(meta.cloned());
            if self.fail_pushes {
                Err(OsError::Unavailable)
            } else {
                Ok(())
            }
        }
        fn set_playback(&mut self, state: MediaPlayback) -> Result<(), OsError> {
            self.playback.lock().unwrap().push(state);
            Ok(())
        }
        fn detach(&mut self) {}
    }

    pub(crate) fn open(playing: bool, position_ms: u32) -> QueueSnapshot {
        QueueSnapshot::Open {
            rev: 1,
            current: Some(EntryView {
                entry: Entry {
                    id: EntryId::from_raw(1),
                    track: TrackMeta {
                        identity: TrackIdentity::Catalog(
                            CatalogId::new("c001").expect("valid catalog id"),
                        ),
                        library_id: None,
                        title: PlainText::sanitize("Harbor"),
                        artist: PlainText::sanitize("North Hall"),
                        album: Some(PlainText::sanitize("Shoreline")),
                        duration_ms: Some(188_000),
                    },
                    origin: Origin::Pick,
                },
                availability: Availability::Confirmed,
                art_url: None,
                moved_from: None,
            }),
            playing,
            play_pending: false,
            held: false,
            position_ms,
            crossfade_ms: None,
            picks: Vec::new(),
            lane: Vec::new(),
            tail: Vec::new(),
            lane_source: None,
            upcoming_count: 0,
            next_two_confirmed: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            undo: None,
            can_next: false,
            can_edit: false,
            has_history: false,
            ever_advanced: false,
        }
    }

    fn pending_play(position_ms: u32) -> QueueSnapshot {
        let mut snapshot = open(false, position_ms);
        if let QueueSnapshot::Open { play_pending, .. } = &mut snapshot {
            *play_pending = true;
        }
        snapshot
    }

    fn pipeline(recorder: Recorder) -> MediaPipeline<Recorder> {
        MediaPipeline::attach(recorder, true, Box::new(|_| {})).unwrap()
    }

    #[test]
    fn t_startup_errors_map_to_exit_codes_4_5_6() {
        assert_eq!(StartupError::Env("WEBVIEW2_X".into()).exit_code(), 4);
        assert_eq!(StartupError::WebView2Missing.exit_code(), 5);
        assert_eq!(StartupError::Setup("window").exit_code(), 6);
        assert_eq!(EXIT_FATAL, 7);
    }

    #[test]
    fn t_startup_messages_name_the_cause_and_never_a_value() {
        assert!(
            StartupError::Env("WEBVIEW2_X".into())
                .message()
                .contains("WEBVIEW2_X")
        );
        assert!(StartupError::WebView2Missing.message().contains("WebView2"));
        assert!(StartupError::Setup("window").message().contains("window"));
        assert!(
            StartupError::Setup("web view")
                .message()
                .contains("WebView2 did not start")
        );
    }

    #[test]
    fn t_instance_app_id_equals_the_window_class() {
        assert_eq!(INSTANCE_APP_ID, crate::config::WINDOW_CLASS);
    }

    /// Sizes of the images inside an ICO file, read from its directory.
    fn ico_sizes(bytes: &[u8]) -> Vec<u32> {
        assert_eq!(&bytes[..4], &[0, 0, 1, 0], "not an ICO file");
        let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        (0..count)
            .map(|i| {
                // A width byte of 0 means 256.
                match bytes[6 + i * 16] {
                    0 => 256,
                    w => u32::from(w),
                }
            })
            .collect()
    }

    #[test]
    fn t_icon_resources_point_at_the_brand_icons_by_ordinal() {
        let rc = include_str!("../banana.rc");
        let yellow = format!(
            "{APP_ICON_ORDINAL} ICON \"../../assets/brand/app-icons/windows/icon-yellow.ico\""
        );
        let dark = format!(
            "{TRAY_ICON_ORDINAL} ICON \"../../assets/brand/app-icons/windows/icon-dark.ico\""
        );
        assert!(rc.lines().any(|line| line.trim() == yellow), "{rc}");
        assert!(rc.lines().any(|line| line.trim() == dark), "{rc}");
    }

    #[test]
    fn t_brand_icons_are_valid_ico_files_with_the_sizes_the_ui_asks_for() {
        let yellow = ico_sizes(include_bytes!(
            "../../../assets/brand/app-icons/windows/icon-yellow.ico"
        ));
        let dark = ico_sizes(include_bytes!(
            "../../../assets/brand/app-icons/windows/icon-dark.ico"
        ));
        // The window, taskbar and Explorer pick from these; the tray reads 16.
        for size in [16, 32, 48, 256] {
            assert!(
                yellow.contains(&size),
                "yellow icon lacks {size}: {yellow:?}"
            );
        }
        assert!(dark.contains(&16), "dark icon lacks 16: {dark:?}");
    }

    #[test]
    fn t_close_hides_only_with_a_tray_and_keep_in_tray_on() {
        // (tray present, keep in tray) -> outcome
        for (tray, keep, expected) in [
            (true, true, CloseOutcome::HideToTray),
            (true, false, CloseOutcome::EndSession),
            (false, true, CloseOutcome::EndSession),
            (false, false, CloseOutcome::EndSession),
        ] {
            assert_eq!(
                close_action(tray, keep),
                expected,
                "tray={tray} keep={keep}"
            );
        }
    }

    #[test]
    fn t_close_from_outside_is_told_apart_from_the_mini_players_close_button() {
        // (mini open, main window, posted) -> Banana ends
        assert!(
            closed_from_outside(true, true, false),
            "the main window is hidden"
        );
        assert!(closed_from_outside(true, false, true), "another program");
        assert!(!closed_from_outside(true, false, false), "the close button");
        assert!(
            !closed_from_outside(false, true, true),
            "the tray setting decides"
        );
    }

    #[test]
    fn t_tray_actions_map_to_their_wire_names() {
        let cases = [
            (TrayAction::ShowWindow, TrayActionWire::ShowWindow),
            (TrayAction::PlayPause, TrayActionWire::PlayPause),
            (TrayAction::Next, TrayActionWire::Next),
            (TrayAction::Previous, TrayActionWire::Previous),
            (TrayAction::ToggleShuffle, TrayActionWire::ToggleShuffle),
            (TrayAction::CycleRepeat, TrayActionWire::CycleRepeat),
            (TrayAction::Quit, TrayActionWire::Quit),
        ];
        for (action, wire) in cases {
            assert_eq!(tray_to_wire(action), wire);
        }
    }

    #[test]
    fn t_tray_actions_route_to_show_quit_or_the_core() {
        assert_eq!(route_tray(TrayAction::ShowWindow), TrayRoute::ShowWindow);
        assert_eq!(route_tray(TrayAction::Quit), TrayRoute::Quit);
        assert_eq!(
            route_tray(TrayAction::PlayPause),
            TrayRoute::Core(TrayActionWire::PlayPause)
        );
        assert_eq!(
            route_tray(TrayAction::Next),
            TrayRoute::Core(TrayActionWire::Next)
        );
        assert_eq!(
            route_tray(TrayAction::Previous),
            TrayRoute::Core(TrayActionWire::Previous)
        );
        assert_eq!(
            route_tray(TrayAction::ToggleShuffle),
            TrayRoute::Core(TrayActionWire::ToggleShuffle)
        );
        assert_eq!(
            route_tray(TrayAction::CycleRepeat),
            TrayRoute::Core(TrayActionWire::CycleRepeat)
        );
    }

    #[test]
    fn t_pipeline_pushes_only_what_changed() {
        let recorder = Recorder::default();
        let (metadata, playback) = (recorder.metadata.clone(), recorder.playback.clone());
        let mut pipeline = pipeline(recorder);

        assert_eq!(pipeline.on_snapshot(&open(true, 1000), 0), None);
        assert_eq!(metadata.lock().unwrap().len(), 1);
        assert_eq!(playback.lock().unwrap().len(), 1);

        // Same track, normal playback progress: nothing to push.
        assert_eq!(pipeline.on_snapshot(&open(true, 2000), 1000), None);
        assert_eq!(metadata.lock().unwrap().len(), 1);
        assert_eq!(playback.lock().unwrap().len(), 1);

        // Pause pushes playback only.
        assert_eq!(pipeline.on_snapshot(&open(false, 2000), 1200), None);
        assert_eq!(metadata.lock().unwrap().len(), 1);
        assert_eq!(
            playback.lock().unwrap().last(),
            Some(&MediaPlayback::Paused { position_ms: 2000 })
        );
    }

    #[test]
    fn t_pipeline_position_alone_counts_like_a_snapshot() {
        let recorder = Recorder::default();
        let (metadata, playback) = (recorder.metadata.clone(), recorder.playback.clone());
        let mut pipeline = pipeline(recorder);
        let snapshot = open(true, 1000);
        let QueueSnapshot::Open {
            current: Some(view),
            ..
        } = &snapshot
        else {
            unreachable!();
        };
        let entry = view.entry.id;
        assert_eq!(pipeline.on_position(entry, 500, 0), None, "no song yet");
        pipeline.on_snapshot(&snapshot, 0);
        // Normal progress pushes nothing, and neither does a report about another song.
        pipeline.on_position(entry, 2000, 1000);
        pipeline.on_position(EntryId::from_raw(entry.get() + 1), 90_000, 1000);
        assert_eq!(playback.lock().unwrap().len(), 1);
        // A place that normal playback would not have reached is a seek.
        pipeline.on_position(entry, 60_000, 1250);
        assert_eq!(
            playback.lock().unwrap().last(),
            Some(&MediaPlayback::Playing {
                position_ms: 60_000
            })
        );
        assert_eq!(metadata.lock().unwrap().len(), 1);
        // The next snapshot starts from there.
        pipeline.on_snapshot(&open(true, 60_250), 1500);
        assert_eq!(playback.lock().unwrap().len(), 2);
    }

    #[test]
    fn t_pipeline_reports_each_error_kind_once() {
        let recorder = Recorder {
            fail_pushes: true,
            ..Recorder::default()
        };
        let mut pipeline = pipeline(recorder);
        assert_eq!(
            pipeline.on_snapshot(&open(true, 0), 0),
            Some(OsError::Unavailable)
        );
        assert_eq!(pipeline.on_snapshot(&open(true, 0), 1000), None);
        assert_eq!(pipeline.on_snapshot(&open(true, 0), 2000), None);
    }

    #[test]
    fn t_pipeline_attach_failure_is_returned_not_swallowed() {
        let recorder = Recorder {
            fail_attach: true,
            ..Recorder::default()
        };
        let result = MediaPipeline::attach(recorder, true, Box::new(|_| {}));
        assert_eq!(result.err(), Some(OsError::DuplicateHandler));
    }

    #[test]
    fn t_pipeline_key_filter_follows_the_last_snapshot() {
        let mut pipeline = pipeline(Recorder::default());
        // Before any snapshot nothing is playing: Pause is redundant, Play is not.
        assert_eq!(pipeline.on_key(MediaKey::Pause, 0), None);
        assert_eq!(
            pipeline.on_key(MediaKey::Play, 1000),
            Some(TrayAction::PlayPause)
        );

        pipeline.on_snapshot(&open(true, 0), 1500);
        // Now playing: Play is redundant, Pause is not.
        assert_eq!(pipeline.on_key(MediaKey::Play, 2000), None);
        assert_eq!(
            pipeline.on_key(MediaKey::Pause, 3000),
            Some(TrayAction::PlayPause)
        );
        assert_eq!(
            pipeline.on_key(MediaKey::Next, 4000),
            Some(TrayAction::Next)
        );
        // A repeat inside the dedupe window is dropped.
        assert_eq!(pipeline.on_key(MediaKey::Next, 4100), None);
        assert_eq!(
            pipeline.on_key(MediaKey::Previous, 5000),
            Some(TrayAction::Previous)
        );
        assert_eq!(pipeline.on_key(MediaKey::Stop, 6000), None);
    }

    #[test]
    fn t_pipeline_key_filter_treats_pending_play_as_playing_while_the_panel_stays_paused() {
        let recorder = Recorder::default();
        let playback = recorder.playback.clone();
        let mut pipeline = pipeline(recorder);

        pipeline.on_snapshot(&pending_play(0), 100);
        assert_eq!(
            playback.lock().unwrap().last(),
            Some(&MediaPlayback::Paused { position_ms: 0 }),
            "the panel shows confirmed playback only"
        );
        // Pending play: an explicit Play is redundant and dropped, Pause stops the start, Toggle stops it once.
        assert_eq!(pipeline.on_key(MediaKey::Play, 1_000), None);
        assert_eq!(
            pipeline.on_key(MediaKey::Pause, 2_000),
            Some(TrayAction::PlayPause)
        );
        assert_eq!(
            pipeline.on_key(MediaKey::Toggle, 3_000),
            Some(TrayAction::PlayPause)
        );

        // Confirmed playing follows the normal rules again.
        pipeline.on_snapshot(&open(true, 1_000), 4_000);
        assert_eq!(
            playback.lock().unwrap().last(),
            Some(&MediaPlayback::Playing { position_ms: 1_000 })
        );
        assert_eq!(pipeline.on_key(MediaKey::Play, 5_000), None);
        assert_eq!(
            pipeline.on_key(MediaKey::Pause, 6_000),
            Some(TrayAction::PlayPause)
        );

        // A genuine paused snapshot: Play routes, Pause is redundant.
        pipeline.on_snapshot(&open(false, 2_000), 7_000);
        assert_eq!(
            pipeline.on_key(MediaKey::Play, 8_000),
            Some(TrayAction::PlayPause)
        );
        assert_eq!(pipeline.on_key(MediaKey::Pause, 9_000), None);
    }

    #[test]
    fn t_local_mode_shows_the_real_album_and_demo_the_placeholder() {
        let metadata = Arc::new(Mutex::new(Vec::new()));
        let mut pipeline = pipeline(Recorder {
            metadata: Arc::clone(&metadata),
            ..Recorder::default()
        });
        let albums = |metadata: &Arc<Mutex<Vec<Option<NowPlayingMeta>>>>| -> Vec<String> {
            metadata
                .lock()
                .unwrap()
                .iter()
                .filter_map(|meta| Some(meta.as_ref()?.album.as_ref()?.as_str().to_owned()))
                .collect()
        };
        pipeline.on_snapshot(&open(true, 0), 100);
        assert_eq!(albums(&metadata), ["Silent demo"]);

        // The host switched to Local: the same track now shows its own album.
        pipeline.set_demo_mode(false);
        pipeline.on_snapshot(&open(true, 1_000), 1_100);
        assert_eq!(albums(&metadata), ["Silent demo", "Shoreline"]);

        // And back to Demo.
        pipeline.set_demo_mode(true);
        pipeline.on_snapshot(&open(true, 2_000), 2_100);
        assert_eq!(
            albums(&metadata),
            ["Silent demo", "Shoreline", "Silent demo"]
        );
    }

    #[test]
    fn t_media_keys_off_drops_every_key_before_routing() {
        let metadata = Arc::new(Mutex::new(Vec::new()));
        let playback = Arc::new(Mutex::new(Vec::new()));
        let mut pipeline = pipeline(Recorder {
            metadata: Arc::clone(&metadata),
            playback: Arc::clone(&playback),
            ..Recorder::default()
        });
        pipeline.on_snapshot(&open(false, 0), 100);
        // Paused, so these keys all route while on: (key, expected action).
        let keys = [
            (MediaKey::Play, TrayAction::PlayPause),
            (MediaKey::Toggle, TrayAction::PlayPause),
            (MediaKey::Next, TrayAction::Next),
            (MediaKey::Previous, TrayAction::Previous),
        ];
        pipeline.set_keys_enabled(false);
        for (i, key) in [
            MediaKey::Play,
            MediaKey::Pause,
            MediaKey::Toggle,
            MediaKey::Next,
            MediaKey::Previous,
            MediaKey::Stop,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                pipeline.on_key(key, 1000 + i as u64 * 1000),
                None,
                "{key:?} off"
            );
        }
        // Still attached and still pushing metadata while keys are off.
        let pushed_before = playback.lock().unwrap().len();
        pipeline.on_snapshot(&open(true, 5000), 9000);
        assert!(
            playback.lock().unwrap().len() > pushed_before,
            "the system panel keeps following playback"
        );
        assert!(!metadata.lock().unwrap().is_empty());

        // Back on: the same keys route again (spaced apart, past the dedupe window).
        pipeline.set_keys_enabled(true);
        pipeline.on_snapshot(&open(false, 5000), 9500);
        for (i, (key, action)) in keys.iter().enumerate() {
            assert_eq!(
                pipeline.on_key(*key, 20_000 + i as u64 * 1000),
                Some(*action),
                "{key:?} on"
            );
        }
    }
}
