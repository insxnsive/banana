use banana_api::soundcloud::{self, HttpOEmbed};
use banana_audio::PathResolver;
use banana_core::player::{PlayerCommand, PlayerReport};
use banana_core::{
    ids::{EntryId, TrackIdentity},
    lyrics::{Lyrics, SongNames},
    session::{QueueSnapshot, ResumeState},
    soundcloud::Permalink,
};
use banana_host::{
    AppleEvent, AppleRequest, FADE_STEP_MS, GalleryAsk, HostMode, ListRequest, Listed, ListenId,
    Listing, ResolvedLink, ResolvedPlaylist, Router, SoundCloudFade, Sources, StartupRegistration,
    UpdateOutcome,
};
use banana_ipc::{
    IpcError, ListenerSave, Outbound, Sender, SoloistOp, SoloistPage, TrayActionWire,
    encode_shell_activate, encode_shell_quit, encode_shell_tray_action, encode_shell_window_closed,
};
use banana_store::{
    FileBackend, MemoryPrefsBackend, Preferences, PrefsBackend, load_resume, resume_backend,
    save_prefs, save_resume,
};
use std::{
    io::{self, Write},
    sync::{
        Arc,
        mpsc::{self, RecvTimeoutError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

use crate::addons::{CHECK_EVERY, CHECK_SPREAD, RETRY_AFTER, RETRY_SPREAD};
use crate::{
    addons::{AddonEvent, Addons, EventSink, SignInWindowCommand, install::Releases},
    art::{ArtKind, MemoryArt},
    bridge::ShellIds,
    discord_rpc::{
        ArtistPicture, DiscordPresence, Preview, presence_from_snapshot, preview_from_snapshot,
        preview_payload, timed_lines, unix_now_ms,
    },
    library_host::{self, LibraryRequest},
    library_worker::{LibraryRuntime, LibrarySetup, RootsOutcome, ScanResult, WorkerEvent},
    listener::ListenerData,
    lyrics_index::LyricsIndex,
    lyrics_worker::LyricsWorker,
    online_lyrics::{OnlineLyrics, Outcome},
    soloist::SpotifyRoute,
    soundcloud_pictures,
    theme_gallery::{self, Gallery},
    update_check::{self, spread_out},
};

// The main UI displays the uploader, the linked SoundCloud logo, and the
// original permalink for every SoundCloud item before it can play (queue rows,
// Now playing and the player bar). Tests pair this flag with that UI, so turning
// either off alone fails them.
pub(crate) const SOUNDCLOUD_ATTRIBUTION_READY: bool = true;

/// SoundCloud links resolve only behind the attribution gate, on Windows (the
/// widget transport), and with the desktop art store for their artwork.
pub(crate) const fn soundcloud_route(has_library: bool, has_art: bool) -> bool {
    SOUNDCLOUD_ATTRIBUTION_READY && cfg!(windows) && has_library && has_art
}

/// The Apple Music route: the router's Apple route, the Settings card, the search section and Apple queue rows. It flips
/// together with the helper gate in the Apple helper crate, in one commit; the Apple module's tests pair the two.
pub(crate) const APPLE_ROUTE_READY: bool = true;

/// The Apple side for [`CoreHandle::spawn_desktop_with_apple`], or `None` while either gate is off (then nothing about
/// Apple Music is read or started). `local_app_data` is `%LOCALAPPDATA%`; `art` is the store served on the art route.
pub fn apple_side(local_app_data: &std::path::Path, art: Arc<MemoryArt>) -> Option<AppleStart> {
    crate::apple::wiring::starter(local_app_data.to_path_buf(), art)
}

/// The Apple side as the core thread sees it: the worker that plays Apple items and reads the catalog. The desktop's Apple
/// module builds it.
pub trait AppleSide: Send {
    /// The helper runs or can start at a Sign in, so the app starts in Local mode even with no folders. Otherwise the route
    /// only shows the Apple status, in Demo mode too.
    fn wants_local(&self) -> bool;
    /// Work the router queued for the Apple worker, in order.
    fn send(&mut self, requests: Vec<AppleRequest>);
}

/// Builds the Apple side, given the way back into the core thread's queue for its events and log lines.
pub type AppleStart =
    Box<dyn FnOnce(mpsc::Sender<CoreMsg>, AppleLeft) -> Box<dyn AppleSide> + Send>;

/// What the last run left of an Apple sign-in. It decides whether the helper starts with Banana or only at a Sign in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleLeft {
    /// A sign out the helper still has to do.
    SignOutOwed,
    /// Somebody was signed in, or nothing is known.
    MaybeSignedIn,
    /// The helper said that nobody is signed in.
    SignedOut,
}

impl AppleLeft {
    fn from_preferences(prefs: &Preferences) -> Self {
        match prefs.apple_signed_in {
            _ if prefs.apple_sign_out_owed => Self::SignOutOwed,
            Some(false) => Self::SignedOut,
            Some(true) | None => Self::MaybeSignedIn,
        }
    }
}

/// How often the core looks at its players and timers while something plays or just happened.
const TICK_INTERVAL: Duration = Duration::from_millis(250);
/// The same while Banana only waits: nothing plays and nothing came in for [`QUIET_AFTER`]. A message wakes the core at once.
const QUIET_TICK_INTERVAL: Duration = Duration::from_secs(1);
/// Longer than everything that follows a message or a stopped song by itself: saving, retries, the next song.
const QUIET_AFTER: Duration = Duration::from_secs(10);

/// When the core's next tick is due.
#[derive(Debug)]
struct Beat {
    next: Instant,
    busy_until: Instant,
}

impl Beat {
    fn new(now: Instant) -> Self {
        Self {
            next: now + TICK_INTERVAL,
            busy_until: now + QUIET_AFTER,
        }
    }

    /// Something plays or happened: the ticks come at the fast pace for a while.
    fn busy(&mut self, now: Instant) {
        self.busy_until = now + QUIET_AFTER;
        self.next = self.next.min(now + TICK_INTERVAL);
    }

    fn ticked(&mut self, now: Instant) {
        self.next = now
            + if now < self.busy_until {
                TICK_INTERVAL
            } else {
                QUIET_TICK_INTERVAL
            };
    }
}

/// Whether something may follow `message` that only a tick does. The account needs no tick: it takes its turn after every
/// message and sets its own time to wake. Signed in, the site answers it every 10 seconds, which would never let the ticks
/// slow down.
#[cfg(all(feature = "accounts", windows))]
fn stirs(message: &CoreMsg) -> bool {
    !matches!(message, CoreMsg::Account(_))
}

#[cfg(not(all(feature = "accounts", windows)))]
fn stirs(_: &CoreMsg) -> bool {
    true
}

/// Whether the current song plays or is about to.
fn plays(router: &Router) -> bool {
    matches!(
        router.current_only(),
        QueueSnapshot::Open { playing: true, .. }
            | QueueSnapshot::Open {
                play_pending: true,
                ..
            }
    )
}

/// How far the page's own clock may be from the player before the page hears the place at once.
const PLACE_DRIFT_MS: u64 = 40;
/// A playing song's place goes to the page at least this often.
const PLACE_EVERY: Duration = Duration::from_secs(1);

/// Leaves out places in the song that the page already knows. The page counts on from the last place it heard while the
/// song plays, so another one a quarter second later tells it nothing, unless the player went off that count.
#[derive(Debug, Default)]
struct PlacePace {
    /// The song counts on by itself on the page: it plays and its sound moves.
    counts: bool,
    /// What the page heard last: the song, the place in it in ms and when the song was there.
    told: Option<(EntryId, u64, Instant)>,
    /// The latest place, when it was left out: the song, the place in it, its age and when it came.
    left_out: Option<(EntryId, u32, u32, Instant)>,
}

impl PlacePace {
    /// Whether `message` has to go to the page.
    fn passes(&mut self, message: &Outbound, now: Instant) -> bool {
        match message {
            Outbound::Snapshot(snapshot) => {
                self.counts = matches!(
                    snapshot,
                    QueueSnapshot::Open {
                        playing: true,
                        held: false,
                        ..
                    }
                );
                // The page takes a snapshot's place by its own rules, so the next place goes out again.
                self.told = None;
                self.left_out = None;
                true
            }
            Outbound::Position {
                entry,
                position_ms,
                age_ms,
            } => {
                let place = u64::from(*position_ms) + u64::from(*age_ms);
                if self.counts
                    && let Some((song, then, at)) = self.told
                    && song == *entry
                    && now.saturating_duration_since(at) < PLACE_EVERY
                {
                    let counted = now.saturating_duration_since(at).as_millis();
                    let there = then.saturating_add(u64::try_from(counted).unwrap_or(u64::MAX));
                    if there.abs_diff(place) <= PLACE_DRIFT_MS {
                        self.left_out = Some((*entry, *position_ms, *age_ms, now));
                        return false;
                    }
                }
                self.told = Some((*entry, place, now));
                self.left_out = None;
                true
            }
            _ => true,
        }
    }

    /// The event without the places the page knows, or `None` when nothing is left of it.
    fn thin(&mut self, event: CoreEvent, now: Instant) -> Option<CoreEvent> {
        match event {
            CoreEvent::Deliver(messages) => {
                let mut going = Vec::with_capacity(messages.len() + 1);
                for message in messages {
                    // Most snapshots repeat the latest place. The page has to know that one, or it takes it for a new one and
                    // puts an Apple song's clock back to it. One with another place, as after a seek, goes out alone, or the
                    // page would show the old place once more.
                    if let Outbound::Snapshot(QueueSnapshot::Open {
                        current: Some(view),
                        position_ms: shown,
                        ..
                    }) = &message
                        && let Some((entry, position_ms, age_ms, came)) = self.left_out.take()
                        && view.entry.id == entry
                        && *shown == position_ms
                    {
                        let since = now.saturating_duration_since(came).as_millis();
                        going.push(Outbound::Position {
                            entry,
                            position_ms,
                            age_ms: age_ms.saturating_add(u32::try_from(since).unwrap_or(u32::MAX)),
                        });
                    }
                    if self.passes(&message, now) {
                        going.push(message);
                    }
                }
                (!going.is_empty()).then_some(CoreEvent::Deliver(going))
            }
            other => Some(other),
        }
    }
}

/// The Discord card's preview in Settings: the song it shows (the last one played, else a sample), and what the page was
/// last sent and when.
#[derive(Default)]
struct DiscordPreview {
    kept: Option<Preview>,
    current: Option<Preview>,
    shown: Option<(Option<Preview>, Instant)>,
    picture: ArtistPicture,
}

impl DiscordPreview {
    /// The message for the page when the preview changed since it was last sent.
    fn due(&mut self, now: Instant) -> Option<Outbound> {
        let changed = match &self.shown {
            None => true,
            Some((shown, at)) => match (&self.current, shown) {
                (Some(next), Some(before)) => {
                    let since = now
                        .saturating_duration_since(*at)
                        .as_millis()
                        .try_into()
                        .unwrap_or(u64::MAX);
                    next.differs_from(before, since)
                }
                (None, None) => false,
                _ => true,
            },
        };
        if !changed {
            return None;
        }
        self.shown = Some((self.current.clone(), now));
        Some(Outbound::DiscordPreview(preview_payload(
            self.current.as_ref(),
            unix_now_ms(),
        )))
    }
}
/// The most times add-on commands and reports are passed back and forth in one loop.
const ADDON_PUMP_ROUNDS: usize = 4;

/// The system's open-at-sign-in entry on its way to the router. Only the shell makes one, so tests never register Banana.
pub struct StartupControl(pub Box<dyn StartupRegistration>);

impl std::fmt::Debug for StartupControl {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StartupControl")
            .finish_non_exhaustive()
    }
}

/// The way to ask GitHub about releases, and the way back into the core thread. Only the shell makes one, so tests ask
/// nobody.
pub struct UpdateChecker {
    releases: Arc<dyn Releases>,
    back: mpsc::Sender<CoreMsg>,
}

impl std::fmt::Debug for UpdateChecker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("UpdateChecker")
            .finish_non_exhaustive()
    }
}

/// Where the theme gallery's list comes from, and the way back into the core thread. Only the shell makes one, and
/// only while the gallery is switched on.
pub struct GallerySource {
    releases: Arc<dyn Releases>,
    back: mpsc::Sender<CoreMsg>,
}

impl std::fmt::Debug for GallerySource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GallerySource")
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum CoreMsg {
    ThemeGallery(GallerySource),
    /// From the thread that downloaded the gallery's list.
    ThemeList(theme_gallery::Fetched),
    Updates(UpdateChecker),
    /// From the thread that asked about the newest release.
    UpdateChecked(UpdateOutcome),
    /// From the thread that downloads Banana's own update: how much has arrived.
    UpdateProgress(u8),
    /// From that thread: the checked installer, or why there is none.
    UpdateReady(Result<crate::self_update::Ready, crate::self_update::Failed>),
    Frame(Sender, Vec<u8>),
    /// The shell's open-at-sign-in control. Without one the setting stays locked.
    Startup(StartupControl),
    /// The file that keeps the listener's likes, playlists and page settings. Without one nothing the page sends is kept.
    Listener(Box<ListenerData>),
    ReplyError(IpcError),
    SoundCloudLink(ResolvedLink),
    /// The bigger cover of the SoundCloud song that plays, under its art route path.
    SoundCloudCover {
        permalink: Permalink,
        path: String,
    },
    /// The cover of a liked SoundCloud song was read, or could not be.
    SoundCloudRowCover {
        link: String,
        path: Option<String>,
    },
    /// The shell's answer to a playlist it was asked to list.
    SoundCloudListing(Listing),
    /// A listed playlist, settled song by song on its worker.
    SoundCloudPlaylist(Box<ResolvedPlaylist>),
    /// The artist picture for the Discord preview was downloaded, or could not be.
    PreviewPicture {
        address: String,
        path: Option<String>,
    },
    SoundCloudReport(PlayerReport),
    /// Whether the SoundCloud player plays on the output it was given as number `seq`.
    SoundCloudOutput {
        seq: u32,
        ok: bool,
    },
    /// The main thread picked and validated a folder. The core thread saves the
    /// list and rescans.
    RootAdded(String),
    /// The picked folder was not added, and why.
    RootRefused(crate::roots::RootError),
    /// The settings file could not be used at this start. Sent once the page has loaded, and told to it at once.
    SettingsReset,
    /// A folder request from the page (see [`library_host::take_requests`]).
    Library(LibraryRequest),
    /// The folder dialog is closed, whatever the outcome. Until then a repeat
    /// request for it is ignored.
    PickerClosed,
    /// From the scan worker.
    Scan(WorkerEvent),
    /// From the lyrics search thread: local songs whose lyrics hold the text of one search.
    LyricsMatches {
        query_id: u32,
        songs: Vec<banana_ipc::LyricsMatch>,
        done: bool,
    },
    /// From the lyrics worker: what it found for a queue entry.
    Lyrics {
        entry: EntryId,
        lyrics: Option<Lyrics>,
        names: Option<SongNames>,
    },
    /// From the LRCLIB worker: how the lookup for a queue entry ended.
    OnlineLyrics {
        entry: banana_core::ids::EntryId,
        outcome: Outcome,
    },
    /// From the Apple worker.
    Apple(AppleEvent),
    /// Apple Music's look for a Spotify or SoundCloud artist page, for the page.
    ArtistLook(Box<Outbound>),
    /// A line for the local log from the Apple worker. It never reaches the page.
    AppleLog(String),
    /// The Apple worker's word on whether a sign out is still waiting for the player.
    AppleSignOutOwed(bool),
    /// The Apple player's word on whether somebody is signed in.
    AppleSignedIn(bool),
    /// The add-on supervisor, handed over once the main window's page has loaded. The core thread then reads the
    /// add-ons, starts the ones that are on, and routes the page's add-on requests to it.
    Addons(Box<Addons>),
    /// From an add-on's reader thread.
    Addon(AddonEvent),
    /// The SoundCloud sign-in window captured a web session for add-on `id`. The token never prints in `Debug`.
    SoundCloudSignInToken {
        id: String,
        token: banana_addon::AccountToken,
    },
    /// The SoundCloud sign-in window of add-on `id` closed without a session: the user closed it, or (`failed`) it
    /// could not open.
    SoundCloudSignInClosed {
        id: String,
        failed: bool,
    },
    /// The shell closed the SoundCloud sign-in window after `SignInWindowCommand::Close` and cleared its profile, or
    /// tried to (nothing was open is fine too).
    SoundCloudSignInCleared,
    /// The user closed the Spotify sign-in window: cancel a still waiting Spotify sign-in.
    SignInWindowClosed,
    /// The file picked for Soloist, or `None` when the dialog was closed.
    SoloistPicked(Option<std::path::PathBuf>),
    /// Save and end. The sender is dropped as soon as the last save is done.
    Stop(Option<mpsc::Sender<()>>),
    /// The Banana account: a page request or a call's answer.
    #[cfg(all(feature = "accounts", windows))]
    Account(crate::account::AccountMsg),
    /// Listen together: a page request or a network event.
    #[cfg(feature = "listen-together")]
    Listen(crate::listen::ListenMsg),
}

#[derive(Debug)]
pub enum CoreEvent {
    Deliver(Vec<Outbound>),
    SoundCloud(Vec<PlayerCommand>),
    /// The steps of a crossfade for the SoundCloud player, in order with its commands.
    SoundCloudFade(Vec<SoundCloudFade>),
    /// The output device for the SoundCloud player. Sent before that player's commands.
    SoundCloudOutput(banana_playback::WebOutput),
    /// A SoundCloud playlist for the shell to read in its hidden widget. It answers with
    /// [`CoreMsg::SoundCloudListing`], once.
    SoundCloudList(ListRequest),
    /// The shell settings changed. Sent before the file is written, so the
    /// change applies for this run even when the write fails.
    Settings {
        keep_in_tray: bool,
        media_keys: bool,
    },
    /// Open the folder picker on the main thread. `roots` is the saved list, so
    /// the pick can be checked against it.
    PickFolder {
        roots: Vec<String>,
    },
    /// Open the release page of this version in the user's browser, on the main thread. Sent only after they asked.
    OpenReleasePage(String),
    /// Open the themes folder in Explorer, on the main thread. Sent only after the listener asked.
    OpenThemesFolder,
    /// Open the file dialog for Soloist's zip on the main thread. It answers with [`CoreMsg::SoloistPicked`].
    PickSoloist,
    /// Open one of the two Spotify pages of the Soloist guide in the user's browser. Sent only after they asked.
    OpenSoloistPage(SoloistPage),
    /// Open an add-on's sign-in link in the user's browser, on the main thread. Sent only after they asked.
    OpenSignIn(String),
    /// Open, bring forward or close the SoundCloud sign-in window on the main thread.
    SoundCloudSignIn(SignInWindowCommand),
    /// Open (Some) or close (None) the Spotify add-on's own sign-in window on the main thread. Sent once per change.
    SignInWindow(Option<SignInWindowInfo>),
    /// The Banana account's status for its page script, as JSON.
    #[cfg(all(feature = "accounts", windows))]
    Account(String),
    /// Listen together's status for its panel, as JSON.
    #[cfg(feature = "listen-together")]
    Listen(String),
    Quit,
}

/// What the Spotify sign-in window needs to open: the add-on's waiting address and its optional user code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignInWindowInfo {
    pub url: String,
    pub code: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CoreHandle {
    tx: mpsc::Sender<CoreMsg>,
    ids: Arc<ShellIds>,
}

impl CoreHandle {
    /// Starts the core worker. `mode` picks the Router mode; the desktop app
    /// passes `HostMode::Demo`.
    pub fn spawn(
        mode: HostMode,
        sink: impl FnMut(CoreEvent) -> bool + Send + 'static,
        on_tick: impl FnMut(u64) + Send + 'static,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        Self::spawn_with_prefs(
            mode,
            Preferences::default(),
            Box::new(MemoryPrefsBackend::default()),
            sink,
            on_tick,
        )
    }

    /// Like [`CoreHandle::spawn`], with the preferences loaded at startup and
    /// the backend that saves them. The core thread writes after every change;
    /// a volume change is written about a second after the last step and on quit.
    pub fn spawn_with_prefs(
        mode: HostMode,
        prefs: Preferences,
        store: Box<dyn PrefsBackend + Send>,
        sink: impl FnMut(CoreEvent) -> bool + Send + 'static,
        on_tick: impl FnMut(u64) + Send + 'static,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        Self::spawn_with_library(mode, prefs, store, None, sink, on_tick)
    }

    /// Like [`CoreHandle::spawn_with_prefs`], with the local library. The scan
    /// worker reports back through this handle's own queue, so the core thread
    /// ends on `Stop` (a handle that is only dropped no longer stops it).
    pub fn spawn_with_library(
        mode: HostMode,
        prefs: Preferences,
        store: Box<dyn PrefsBackend + Send>,
        library: Option<LibrarySetup>,
        sink: impl FnMut(CoreEvent) -> bool + Send + 'static,
        on_tick: impl FnMut(u64) + Send + 'static,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        Self::spawn_desktop(mode, prefs, store, library, None, sink, on_tick)
    }

    /// Like [`CoreHandle::spawn_with_library`], with the in-memory store that
    /// serves SoundCloud artwork on the art route. SoundCloud links resolve
    /// only when [`soundcloud_route`] allows it.
    pub fn spawn_desktop(
        mode: HostMode,
        prefs: Preferences,
        store: Box<dyn PrefsBackend + Send>,
        library: Option<LibrarySetup>,
        soundcloud_art: Option<Arc<MemoryArt>>,
        sink: impl FnMut(CoreEvent) -> bool + Send + 'static,
        on_tick: impl FnMut(u64) + Send + 'static,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        Self::spawn_desktop_with_apple(
            mode,
            prefs,
            store,
            library,
            soundcloud_art,
            None,
            sink,
            on_tick,
        )
    }

    /// Like [`CoreHandle::spawn_desktop`], with the Apple side (see [`AppleSide`]).
    #[expect(
        clippy::too_many_arguments,
        reason = "the startup parts, each optional"
    )]
    pub fn spawn_desktop_with_apple(
        mode: HostMode,
        prefs: Preferences,
        store: Box<dyn PrefsBackend + Send>,
        library: Option<LibrarySetup>,
        soundcloud_art: Option<Arc<MemoryArt>>,
        apple: Option<AppleStart>,
        sink: impl FnMut(CoreEvent) -> bool + Send + 'static,
        on_tick: impl FnMut(u64) + Send + 'static,
    ) -> io::Result<(Self, JoinHandle<()>)> {
        let (tx, rx) = mpsc::channel();
        let apple = apple.map(|start| (start, tx.clone()));
        #[cfg(all(feature = "accounts", windows))]
        let account_tx = tx.clone();
        #[cfg(feature = "listen-together")]
        let listen_tx = tx.clone();
        let scan_tx = library.is_some().then(|| tx.clone());
        let soundcloud = soundcloud_art
            .filter(|_| soundcloud_route(library.is_some(), true))
            .zip(scan_tx.clone());
        let worker = thread::Builder::new()
            .name("banana-core".into())
            .spawn(move || {
                let start = Startup {
                    mode,
                    prefs,
                    store,
                    library,
                    scan_tx,
                    soundcloud,
                    apple,
                    #[cfg(all(feature = "accounts", windows))]
                    account_back: account_tx,
                    #[cfg(feature = "listen-together")]
                    back: listen_tx,
                };
                run(start, rx, sink, on_tick);
            })?;
        Ok((
            Self {
                tx,
                ids: Arc::default(),
            },
            worker,
        ))
    }

    pub fn send(&self, msg: CoreMsg) -> io::Result<()> {
        self.tx
            .send(msg)
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    /// Turns the theme gallery on, with where its list comes from. Nothing is asked for until the page does.
    pub fn enable_theme_gallery(&self, releases: Arc<dyn Releases>) -> io::Result<()> {
        self.send(CoreMsg::ThemeGallery(GallerySource {
            releases,
            back: self.tx.clone(),
        }))
    }

    /// Lets the core ask about newer releases: once while the switch is on, and when the listener asks.
    pub fn enable_update_check(&self, releases: Arc<dyn Releases>) -> io::Result<()> {
        self.send(CoreMsg::Updates(UpdateChecker {
            releases,
            back: self.tx.clone(),
        }))
    }

    pub fn activate(&self) -> io::Result<()> {
        self.shell_frame(encode_shell_activate(self.ids.next()))
    }

    pub fn tray_action(&self, action: TrayActionWire) -> io::Result<()> {
        self.shell_frame(encode_shell_tray_action(self.ids.next(), action))
    }

    pub fn window_closed(&self) -> io::Result<()> {
        self.shell_frame(encode_shell_window_closed(self.ids.next()))
    }

    pub fn quit(&self) -> io::Result<()> {
        self.shell_frame(encode_shell_quit(self.ids.next()))
    }

    pub fn shutdown(&self) -> io::Result<()> {
        self.send(CoreMsg::Stop(None))
    }

    /// Asks the core thread to save and end, and waits at most `limit` for the save. Join the thread to wait for the
    /// rest, such as closing the add-ons. False when the save was still running at the limit.
    pub fn save_and_stop(&self, limit: Duration) -> bool {
        let (saving, saved) = mpsc::channel();
        // A thread that is gone has saved already.
        self.send(CoreMsg::Stop(Some(saving))).is_err()
            || saved.recv_timeout(limit) != Err(RecvTimeoutError::Timeout)
    }

    /// The way an add-on's reader thread hands its events to this core thread.
    pub fn addon_sink(&self) -> EventSink {
        let tx = self.tx.clone();
        Arc::new(move |event| tx.send(CoreMsg::Addon(event)).is_ok())
    }

    fn shell_frame(&self, frame: Result<Vec<u8>, IpcError>) -> io::Result<()> {
        self.send(CoreMsg::Frame(
            Sender::Shell,
            frame.map_err(io::Error::other)?,
        ))
    }
}

/// Drops `Outbound::Error` replies to Shell frames. Tray and media keys are
/// fire and forget, so a `NotAllowed` reply (Live mode, for example) must not
/// reach the page.
pub fn drop_shell_errors(sender: Sender, messages: &mut Vec<Outbound>) {
    if sender == Sender::Shell {
        messages.retain(|message| !matches!(message, Outbound::Error { .. }));
    }
}

/// Writes the router log lines to stderr. Lines carry error names only.
fn drain_log(router: &mut Router) {
    for line in router.drain_log() {
        log_line(&line);
    }
}

/// One line for the local log (stderr), never for the page.
pub(crate) fn log_line(line: &str) {
    let _ = writeln!(io::stderr().lock(), "core {line}");
}

/// How long a change of the volume or of a song's lyrics timing waits before it is written, so a drag or a held key is
/// one disk write.
const PREFS_VOLUME_WRITE_DELAY: Duration = Duration::from_secs(1);

/// What is on disk and the one quick change still waiting for its second.
#[derive(Debug)]
pub struct PrefsSave {
    saved: Preferences,
    pending: Option<(Preferences, Instant)>,
}

impl PrefsSave {
    pub fn new(saved: Preferences) -> Self {
        Self {
            saved,
            pending: None,
        }
    }
}

/// The change only moved the volume, the mute or lyrics timings: steps that come many a second while a slider is dragged or
/// `[` or `]` is held.
fn only_quick_changes(saved: &Preferences, next: &Preferences) -> bool {
    let mut rest = next.clone();
    rest.volume = saved.volume;
    rest.muted = saved.muted;
    rest.lyrics_offsets.clone_from(&saved.lyrics_offsets);
    rest == *saved
}

/// Hands a preference document to the main thread, then writes it. The change
/// applies even when the write fails; the page is told once with
/// `SettingsSaveFailed`. Returns false when the sink is gone.
fn write_prefs(
    prefs: &Preferences,
    store: &mut dyn PrefsBackend,
    sink: &mut impl FnMut(CoreEvent) -> bool,
) -> bool {
    if !sink(CoreEvent::Settings {
        keep_in_tray: prefs.close_to_tray,
        media_keys: prefs.media_keys,
    }) {
        return false;
    }
    if save_prefs(store, prefs).is_err() {
        let _ = writeln!(io::stderr().lock(), "core settings save failed");
        return sink(CoreEvent::Deliver(vec![Outbound::SettingsSaveFailed]));
    }
    true
}

/// Hands the page's newest document to the file and writes it when it is due. Returns the answers for the page.
fn flush_listener(
    router: &mut Router,
    listener: &mut Option<Box<ListenerData>>,
    now: Instant,
    quitting: bool,
) -> Vec<Outbound> {
    let sent = router.take_listener_text();
    let Some(listener) = listener else {
        return sent
            .map(|sent| Outbound::ListenerSaved {
                save: sent.save,
                state: ListenerSave::Off,
            })
            .into_iter()
            .collect();
    };
    let refused = sent.and_then(|sent| listener.accept(&sent));
    let written = listener.flush(now, quitting);
    if let Some(Outbound::ListenerSaved { state, .. }) = &written
        && *state != ListenerSave::Saved
    {
        log_line("listener data save failed");
    }
    refused.into_iter().chain(written).collect()
}

/// Flushes changed settings. A change that only moved the volume, the mute or a
/// lyrics timing is written about a second after the last step; any other
/// setting is written at once, and `quitting` writes a waiting change straight
/// away.
pub fn flush_prefs(
    router: &mut Router,
    store: &mut dyn PrefsBackend,
    sink: &mut impl FnMut(CoreEvent) -> bool,
    save: &mut PrefsSave,
    now: Instant,
    quitting: bool,
) -> bool {
    if let Some(prefs) = router.take_prefs_to_save() {
        if prefs == save.saved {
            save.pending = None;
        } else if only_quick_changes(&save.saved, &prefs) {
            save.pending = Some((prefs, now + PREFS_VOLUME_WRITE_DELAY));
        } else {
            save.saved = prefs.clone();
            save.pending = None;
            if !write_prefs(&prefs, store, sink) {
                return false;
            }
        }
    }
    if let Some((prefs, due)) = save.pending.take() {
        if quitting || now >= due {
            save.saved = prefs.clone();
            if !write_prefs(&prefs, store, sink) {
                return false;
            }
        } else {
            save.pending = Some((prefs, due));
        }
    }
    true
}

/// How long a repeated rescan or art-cache clear is ignored for.
pub const SCAN_REQUEST_DEBOUNCE: Duration = Duration::from_secs(1);

/// Drops repeated folder requests. The host queues whatever the page sends
/// (unbounded per message), so the shell must not open the dialog twice or
/// restart a scan on every click.
#[derive(Clone, Copy, Debug, Default)]
pub struct RequestGate {
    picker_open: bool,
    last_rescan: Option<Instant>,
    last_clear: Option<Instant>,
}

impl RequestGate {
    /// True when the request should run.
    pub fn admit(&mut self, request: LibraryRequest, now: Instant) -> bool {
        let recent = |last: Option<Instant>| {
            last.is_some_and(|at| now.saturating_duration_since(at) < SCAN_REQUEST_DEBOUNCE)
        };
        match request {
            LibraryRequest::PickFolder => !std::mem::replace(&mut self.picker_open, true),
            // Clearing the cache rescans, so it also counts as a rescan.
            LibraryRequest::Rescan => {
                let run = !recent(self.last_rescan);
                if run {
                    self.last_rescan = Some(now);
                }
                run
            }
            LibraryRequest::ClearArtCache => {
                let run = !recent(self.last_clear);
                if run {
                    self.last_clear = Some(now);
                    self.last_rescan = Some(now);
                }
                run
            }
            LibraryRequest::RemoveFolder(_) | LibraryRequest::RescanArtwork => true,
        }
    }

    pub fn picker_closed(&mut self) {
        self.picker_open = false;
    }
}

/// The fastest the saved queue is written or deleted, so a burst of changes is one write.
const RESUME_WRITE_INTERVAL: Duration = Duration::from_millis(500);
/// How often the position alone is saved while a song plays.
const RESUME_POSITION_INTERVAL: Duration = Duration::from_secs(15);

/// The saved queue and position of the last run (`playback.json` in the data folder), kept up to date from the core thread:
/// on a song or queue change, on pause, on quit, and now and then while a song plays. Nothing from it is logged.
pub(crate) struct PlaybackFile {
    backend: FileBackend,
    saved: Option<ResumeState>,
    cleared_current: Option<Option<EntryId>>,
    delete_pending: bool,
    last_attempt: Option<Instant>,
    observed: Option<u64>,
    /// The queue and the shown state at the last full look, see [`Router::state_revision`].
    looked_at: Option<u64>,
    was_playing: bool,
    dirty: bool,
}

impl PlaybackFile {
    pub(crate) fn new(backend: FileBackend, saved: Option<ResumeState>, enabled: bool) -> Self {
        Self {
            backend,
            saved,
            cleared_current: None,
            delete_pending: !enabled,
            last_attempt: None,
            observed: None,
            looked_at: None,
            was_playing: false,
            dirty: false,
        }
    }

    pub(crate) fn flush(&mut self, router: &mut Router, now: Instant, quitting: bool) {
        if router.take_clear_resume() {
            self.cleared_current = router.resume_state().map(|(entry, _, _)| entry);
            self.delete_pending = true;
            self.last_attempt = None;
        }
        let elapsed = self
            .last_attempt
            .map_or(Duration::MAX, |last| now.saturating_duration_since(last));
        if self.delete_pending {
            if quitting || elapsed >= RESUME_WRITE_INTERVAL {
                self.last_attempt = Some(now);
                match self.backend.remove() {
                    Ok(()) => {
                        self.delete_pending = false;
                        self.saved = None;
                    }
                    Err(_) => log_line("playback checkpoint delete failed"),
                }
            }
            return;
        }

        // Nothing to save: switched off, or the saved queue has not come back yet, or it has and nothing happened since.
        let Some(revision) = router.resume_revision() else {
            self.observed = None;
            if !router.preferences().resume {
                // Switched off: whatever was cleared stays out of the way of the next time it is switched on.
                self.cleared_current = None;
            }
            return;
        };
        if !quitting && self.observed == Some(revision) && !self.dirty {
            return;
        }
        self.observed = Some(revision);
        // Only the place in the playing song moved, and that is not due yet: the queue is not copied to find that out.
        let state_revision = router.state_revision();
        if !quitting
            && !self.dirty
            && self.was_playing
            && self.looked_at == Some(state_revision)
            && elapsed < RESUME_POSITION_INTERVAL
        {
            return;
        }
        self.looked_at = None;
        let Some((entry, playing, state)) = router.resume_state() else {
            return;
        };

        // Clear Queue keeps the live current song. A position tick, pause, seek
        // or quit on that same occurrence must not bring back the deleted file.
        if self.cleared_current == Some(entry) && state.up_next.is_empty() {
            return;
        }
        self.cleared_current = None;
        self.looked_at = Some(state_revision);
        let paused = self.was_playing && !playing;
        self.was_playing = playing;
        let changed = self.saved.as_ref() != Some(&state);
        let empty = state.current.is_none()
            && state.up_next.is_empty()
            && !state.shuffle
            && state.repeat == banana_core::queue::RepeatMode::Off;
        if !changed || (empty && self.saved.is_none()) {
            self.dirty = false;
            return;
        }
        let queue_changed = self.saved.as_ref().is_none_or(|saved| {
            saved.current != state.current
                || saved.up_next != state.up_next
                || saved.auto != state.auto
                || saved.related != state.related
                || saved.shuffle != state.shuffle
                || saved.repeat != state.repeat
        });
        let interval = if self.dirty || queue_changed || paused || !playing {
            RESUME_WRITE_INTERVAL
        } else {
            RESUME_POSITION_INTERVAL
        };
        if !quitting && elapsed < interval {
            self.dirty |= queue_changed || paused;
            return;
        }
        self.last_attempt = Some(now);
        let result = if empty {
            self.backend.remove()
        } else {
            save_resume(&mut self.backend, &state)
        };
        self.dirty = result.is_err();
        if self.dirty {
            log_line("playback checkpoint save failed");
        } else {
            self.saved = (!empty).then_some(state);
        }
    }
}

struct Startup {
    mode: HostMode,
    prefs: Preferences,
    store: Box<dyn PrefsBackend + Send>,
    library: Option<LibrarySetup>,
    /// The worker's way back into this thread's queue; present with `library`.
    scan_tx: Option<mpsc::Sender<CoreMsg>>,
    /// Present only when [`soundcloud_route`] allows links: the art store and
    /// the way back into this thread's queue.
    soundcloud: Option<(Arc<MemoryArt>, mpsc::Sender<CoreMsg>)>,
    /// The Apple side's builder and the way back into this thread's queue.
    apple: Option<(AppleStart, mpsc::Sender<CoreMsg>)>,
    /// The account's way back into this thread's queue.
    #[cfg(all(feature = "accounts", windows))]
    account_back: mpsc::Sender<CoreMsg>,
    /// Listen together's way back into this thread's queue.
    #[cfg(feature = "listen-together")]
    back: mpsc::Sender<CoreMsg>,
}

/// A SoundCloud artist picture for the Discord preview in Settings, with the same hosts, checks and size limit as
/// covers. `url` passed [`soundcloud::cover_url`].
fn fetch_soundcloud_picture(url: &str) -> Option<(ArtKind, Vec<u8>)> {
    let picture = soundcloud::artwork(&HttpOEmbed::new(), url).ok()?;
    Some((picture.kind.into(), picture.bytes))
}

/// Carries out what the page asked about Soloist. A step that fails shows in the view's `problem`, and the page gets
/// the view after every request. False when the sink is gone.
fn soloist_requests(
    requests: Vec<SoloistOp>,
    route: &mut SpotifyRoute,
    picking: &mut bool,
    sink: &mut impl FnMut(CoreEvent) -> bool,
    now: Instant,
) -> bool {
    for request in requests {
        match request {
            SoloistOp::State => {}
            SoloistOp::Pick => {
                if !std::mem::replace(picking, true) && !sink(CoreEvent::PickSoloist) {
                    return false;
                }
            }
            SoloistOp::Key(key) => {
                let key = Zeroizing::new(key.expose_secret().to_owned());
                let _ = route.soloist_mut().save_key(key, now);
            }
            SoloistOp::Pair => {
                let _ = route.soloist_mut().pair(now);
            }
            SoloistOp::Cancel => {
                route.soloist_mut().stop();
                route.soloist_mut().clear_problem();
            }
            SoloistOp::Remove => {
                if let Err(error) = route.remove_soloist() {
                    log_line(&format!("soloist removal failed kind={:?}", error.kind()));
                }
            }
            SoloistOp::Use(on) => route.soloist_mut().set_use(on),
            SoloistOp::GuideClosed => route.close_guide(),
            SoloistOp::OpenPage(page) => {
                if !sink(CoreEvent::OpenSoloistPage(page)) {
                    return false;
                }
            }
        }
        route.show_again();
    }
    true
}

/// Passes the router's add-on player commands to the supervisor and the supervisor's reports back to the router, until
/// both are quiet. Spotify songs go through `route`, which picks the add-on or Soloist. False when the sink is gone.
fn pump_addons(
    router: &mut Router,
    supervisor: &mut Addons,
    mut route: Option<&mut SpotifyRoute>,
    sink: &mut impl FnMut(CoreEvent) -> bool,
    now: Instant,
) -> bool {
    if let Some(route) = route.as_deref_mut() {
        route.poll(supervisor, now);
    }
    for _ in 0..ADDON_PUMP_ROUNDS {
        let commands = router.take_addon_commands();
        for command in &commands {
            match route.as_deref_mut() {
                Some(route) => route.player(command, supervisor, now),
                None => supervisor.player(command, now),
            }
        }
        let mut reports = supervisor.take_reports();
        if let Some(route) = route.as_deref_mut() {
            reports = route.from_addons(reports, supervisor.take_spotify_news(), now);
            reports.extend(route.take_reports());
        }
        if commands.is_empty() && reports.is_empty() {
            break;
        }
        let messages = reports
            .into_iter()
            .flat_map(|report| router.report_addon(report))
            .collect();
        if !deliver(sink, messages) {
            return false;
        }
    }
    true
}

/// Delivers messages to the page. False when the sink is gone.
fn deliver(sink: &mut impl FnMut(CoreEvent) -> bool, messages: Vec<Outbound>) -> bool {
    messages.is_empty() || sink(CoreEvent::Deliver(messages))
}

/// Tells the main thread what to do with the SoundCloud sign-in window, when the supervisor has something new. False
/// when the sink is gone.
fn sync_soundcloud_sign_in(
    supervisor: &mut Addons,
    sink: &mut impl FnMut(CoreEvent) -> bool,
) -> bool {
    supervisor
        .take_sign_in_window()
        .is_none_or(|command| sink(CoreEvent::SoundCloudSignIn(command)))
}

/// Tells the main thread when the Spotify sign-in window should open or close, once per change. False when the sink
/// is gone.
pub(crate) fn sync_sign_in_window(
    next: Option<SignInWindowInfo>,
    shown: &mut Option<SignInWindowInfo>,
    sink: &mut impl FnMut(CoreEvent) -> bool,
) -> bool {
    if next == *shown {
        return true;
    }
    *shown = next.clone();
    sink(CoreEvent::SignInWindow(next))
}

/// The window state the supervisor reports for the official Spotify add-on, if its sign-in is waiting for the user.
fn sign_in_window_info(supervisor: &Addons) -> Option<SignInWindowInfo> {
    supervisor
        .sign_in_window()
        .map(|(url, code)| SignInWindowInfo { url, code })
}

/// Tells the host the saved folders changed. A failed write also tells the page, once.
fn roots_changed(
    router: &mut Router,
    library: &LibraryRuntime,
    outcome: RootsOutcome,
    sink: &mut impl FnMut(CoreEvent) -> bool,
) -> bool {
    if outcome == RootsOutcome::Unchanged {
        return true;
    }
    let mut messages = library_host::roots_changed(router, library.roots());
    // Every folder change starts a scan, so the page shows one at once.
    messages.extend(library_host::scan_progress(router, 0));
    if outcome == RootsOutcome::SaveFailed {
        messages.push(Outbound::SettingsSaveFailed);
    }
    deliver(sink, messages)
}

fn apply_request(
    request: LibraryRequest,
    router: &mut Router,
    library: &mut LibraryRuntime,
    gate: &mut RequestGate,
    sink: &mut impl FnMut(CoreEvent) -> bool,
) -> bool {
    if !gate.admit(request, Instant::now()) {
        return true;
    }
    // Every scan reads the artwork choice as it is now, whichever request starts it.
    library.set_scan_options(banana_library::ScanOptions {
        prefer_embedded: router.preferences().prefer_embedded_art,
    });
    match request {
        LibraryRequest::PickFolder => sink(CoreEvent::PickFolder {
            roots: library.roots().to_vec(),
        }),
        LibraryRequest::RemoveFolder(index) => {
            let outcome = library.remove_root(index);
            roots_changed(router, library, outcome, sink)
        }
        LibraryRequest::Rescan | LibraryRequest::RescanArtwork => {
            library.rescan();
            deliver(sink, library_host::scan_progress(router, 0))
        }
        LibraryRequest::ClearArtCache => {
            if library.clear_art().is_err() {
                let _ = writeln!(io::stderr().lock(), "core art cache clear failed");
            }
            deliver(sink, library_host::scan_progress(router, 0))
        }
    }
}

fn on_scan_event(
    event: WorkerEvent,
    router: &mut Router,
    library: &mut LibraryRuntime,
    sink: &mut impl FnMut(CoreEvent) -> bool,
) -> bool {
    if !library.accept_scan_event(&event) {
        return true;
    }
    match event {
        WorkerEvent::Progress { found, .. } => {
            deliver(sink, library_host::scan_progress(router, found))
        }
        WorkerEvent::Failed { .. } => deliver(sink, library_host::scan_failed(router)),
        WorkerEvent::Done { output, .. } => match library.finish_scan(*output) {
            ScanResult::Cancelled => {
                let (songs, skipped) = library.idle();
                deliver(sink, library_host::scan_idle(router, songs, skipped))
            }
            ScanResult::Ready {
                library: done,
                skipped,
            } => {
                library_host::missing_folders(router, &library.missing_folders());
                deliver(sink, library_host::scan_done(router, *done, skipped))
            }
        },
    }
}

/// Runs the page's folder requests that the router queued.
/// Does what the page asked of the theme gallery and returns what the page should hear.
fn gallery_ask(
    gallery: &mut Gallery,
    source: &GallerySource,
    ask: GalleryAsk,
    data_dir: &std::path::Path,
) -> Vec<Outbound> {
    let (id, done) = match ask {
        GalleryAsk::Open => {
            if gallery.open() {
                let (releases, back) = (Arc::clone(&source.releases), source.back.clone());
                let started = thread::Builder::new()
                    .name("banana-theme-gallery".into())
                    .spawn(move || {
                        let _ = back.send(CoreMsg::ThemeList(theme_gallery::fetch(&*releases)));
                    });
                if started.is_err() {
                    gallery.fetched(Err(banana_ipc::GalleryStatus::Failed));
                }
            }
            return vec![Outbound::ThemeGallery(gallery.list(None))];
        }
        GalleryAsk::Install(id) => {
            let done = gallery.install(&id);
            (id, done)
        }
        GalleryAsk::Remove(id) => {
            let done = gallery.remove(&id);
            (id, done)
        }
    };
    // The picker first, so the theme is there when the gallery says it is installed.
    vec![
        Outbound::Themes(crate::themes::read(data_dir)),
        Outbound::ThemeGallery(gallery.list(Some(banana_ipc::GalleryAnswer {
            id,
            problem: done.err(),
        }))),
    ]
}

fn apply_queued_requests(
    router: &mut Router,
    library: &mut Option<LibraryRuntime>,
    gate: &mut RequestGate,
    sink: &mut impl FnMut(CoreEvent) -> bool,
) -> bool {
    let requests = library_host::take_requests(router);
    let Some(library) = library.as_mut() else {
        return true;
    };
    requests
        .into_iter()
        .all(|request| apply_request(request, router, library, gate, sink))
}

fn run(
    start: Startup,
    rx: mpsc::Receiver<CoreMsg>,
    mut sink: impl FnMut(CoreEvent) -> bool,
    mut on_tick: impl FnMut(u64),
) {
    let mut places = PlacePace::default();
    let mut sink = move |event| places.thin(event, Instant::now()).is_none_or(&mut sink);
    let Startup {
        mode,
        prefs,
        mut store,
        library,
        scan_tx,
        soundcloud,
        apple,
        #[cfg(all(feature = "accounts", windows))]
        account_back,
        #[cfg(feature = "listen-together")]
        back,
    } = start;
    let resume_store = library
        .as_ref()
        .map(|setup| resume_backend(&setup.data_dir));
    let data_dir = library.as_ref().map(|setup| setup.data_dir.clone());
    // live slice: take_wiped
    // Lyrics come from the files of the local library, so there is a reader only when there is one.
    let lyrics_reader = scan_tx.clone().and_then(|tx| {
        LyricsWorker::spawn(move |entry, lyrics, names| {
            tx.send(CoreMsg::Lyrics {
                entry,
                lyrics,
                names,
            })
            .is_ok()
        })
        .ok()
    });
    let lyrics_search_tx = scan_tx.clone();
    let online_lyrics = scan_tx.clone().and_then(|tx| {
        OnlineLyrics::spawn(move |entry, outcome| {
            tx.send(CoreMsg::OnlineLyrics { entry, outcome }).is_ok()
        })
        .ok()
    });
    let mut library = match (library, scan_tx) {
        (Some(setup), Some(tx)) => {
            match LibraryRuntime::start(setup, move |event| tx.send(CoreMsg::Scan(event)).is_ok()) {
                Ok(runtime) => Some(runtime),
                Err(_) => {
                    let _ = writeln!(io::stderr().lock(), "core library unavailable");
                    None
                }
            }
        }
        _ => None,
    };
    let lyrics_index = library
        .as_ref()
        .zip(lyrics_search_tx)
        .and_then(|(runtime, tx)| {
            LyricsIndex::spawn(
                Arc::clone(runtime.indexes()),
                move |query_id, songs, done| {
                    tx.send(CoreMsg::LyricsMatches {
                        query_id,
                        songs,
                        done,
                    })
                    .is_ok()
                },
            )
            .ok()
        });
    // With a library the saved folders pick the mode: Local over the cached
    // library when there are folders, Demo (with the engine ready) when not.
    let mut router = match library.as_mut().and_then(|runtime| {
        let engine = runtime.take_engine()?;
        let initial = runtime.take_initial();
        Some(library_host::build_router(engine, runtime.roots(), initial))
    }) {
        Some(router) => router,
        None => Router::new(mode),
    };
    router.set_preferences(prefs);
    if soundcloud.is_some() {
        router.enable_soundcloud();
    }
    // Asks Apple only for a listener who said yes; the router holds the requests back until then.
    let artist_looks = soundcloud
        .as_ref()
        .filter(|_| banana_host::APPLE_ARTIST_LOOK)
        .and_then(|(art, tx)| {
            let tx = tx.clone();
            crate::apple::artist_look::ArtistLooks::start(Arc::clone(art), move |message| {
                tx.send(CoreMsg::ArtistLook(Box::new(message))).is_ok()
            })
        });
    if artist_looks.is_some() {
        router.enable_artist_look();
    }
    // Decided once, here: the mode never follows the helper's status later.
    let mut apple =
        apple.map(|(start, tx)| start(tx, AppleLeft::from_preferences(router.preferences())));
    if let Some(side) = &apple {
        if side.wants_local() {
            router.start_apple_route();
        } else {
            router.enable_apple();
        }
        // The saved level was applied before the route existed; seed Apple now that it can receive it.
        router.sync_apple_volume();
    }
    // A sign out that an earlier run did not finish goes first, before the player can report the old account.
    if router.preferences().apple_sign_out_owed
        && let Some(side) = apple.as_mut()
    {
        side.send(vec![banana_host::AppleRequest::SignOut]);
    }
    let mut playback_file = resume_store.map(|backend| {
        let enabled = router.preferences().resume;
        let saved = enabled.then(|| load_resume(&backend)).flatten();
        router.stage_resume(saved.clone());
        PlaybackFile::new(backend, saved, enabled)
    });
    let mut listener: Option<Box<ListenerData>> = None;
    let mut gate = RequestGate::default();
    let discord = if crate::discord_rpc::configured_client_id().is_some() {
        router.enable_discord();
        Some(DiscordPresence::start())
    } else {
        None
    };
    let mut last_discord_on = false;
    let mut preview = DiscordPreview::default();
    // The worker that reads a bigger SoundCloud cover, while there is one.
    let mut cover_reader: Option<thread::JoinHandle<()>> = None;
    let discord_art = soundcloud.as_ref().map(|(art, _)| Arc::clone(art));
    // Dropped when this thread ends, which asks every add-on to stop (see `Addons::shutdown`).
    let mut addons: Option<Box<Addons>> = None;
    // The song tracker for listening add-ons, asked for once the add-ons run; nothing is collected before.
    let mut addon_listen: Option<ListenId> = None;
    // Soloist and the choice between it and the Spotify add-on. Soloist is stopped when this thread ends.
    let mut spotify_route: Option<Box<SpotifyRoute>> = None;
    // A Soloist file dialog is open.
    let mut picking_soloist = false;
    // What the main thread was last told about the Spotify sign-in window.
    let mut sign_in_window: Option<SignInWindowInfo> = None;
    let clock = Instant::now();
    let mut beat = Beat::new(clock);
    let mut fade_step: Option<Instant> = None;
    let mut prefs_save = PrefsSave::new(router.preferences().clone());
    let mut updates: Option<UpdateChecker> = None;
    let mut gallery: Option<(Gallery, GallerySource)> = None;
    // When a Banana that stays open next asks about a newer Banana, on the monotonic clock.
    let mut next_app_check: Option<Instant> = None;
    let mut saving = None;
    #[cfg(all(feature = "accounts", windows))]
    let pictures = soundcloud
        .as_ref()
        .map(|(art, _)| (Arc::clone(art), account_back.clone()));
    #[cfg(all(feature = "accounts", windows))]
    let mut account = crate::account::Account::new(
        account_back,
        data_dir.as_deref(),
        library
            .as_ref()
            .map(|runtime| Arc::clone(runtime.indexes())),
    );
    #[cfg(all(feature = "accounts", windows))]
    if let Some((art, back)) = pictures {
        account.show_pictures(art, &back);
    }
    #[cfg(feature = "listen-together")]
    let mut listen = crate::listen::Listen::new(back, data_dir.as_deref());
    #[cfg(feature = "listen-together")]
    listen.read_titles_from(
        library
            .as_ref()
            .map(|runtime| Arc::clone(runtime.indexes())),
    );

    loop {
        // A streaming song that fades needs its volume moved between two ticks.
        let wake = fade_step.map_or(beat.next, |step| step.min(beat.next));
        #[cfg(all(feature = "accounts", windows))]
        let wake = account.wake(Instant::now()).map_or(wake, |at| at.min(wake));
        let wake = router
            .library_wake(Instant::now())
            .map_or(wake, |at| at.min(wake));
        #[cfg(feature = "listen-together")]
        let wake = listen
            .wake(Instant::now())
            .map_or(wake, |step| step.min(wake));
        let received = rx.recv_timeout(wake.saturating_duration_since(Instant::now()));
        if received.as_ref().is_ok_and(stirs) {
            beat.busy(Instant::now());
        }
        match received {
            Ok(CoreMsg::Frame(sender, bytes)) => {
                let mut messages = router.handle(sender, &bytes);
                if let (Some((art, tx)), Some(request)) =
                    (&soundcloud, router.take_soundcloud_link())
                {
                    let (art, tx) = (Arc::clone(art), tx.clone());
                    let started = thread::Builder::new()
                        .name("banana-soundcloud-link".into())
                        .spawn(move || {
                            let resolved =
                                soundcloud_pictures::link(&HttpOEmbed::new(), request, &art);
                            let _ = tx.send(CoreMsg::SoundCloudLink(resolved));
                        });
                    if started.is_err() {
                        messages.extend(router.soundcloud_lookup_start_failed());
                    }
                }
                // A playlist is read by the shell's hidden widget first.
                if soundcloud.is_some()
                    && let Some(request) = router.take_soundcloud_list()
                    && !sink(CoreEvent::SoundCloudList(request))
                {
                    messages.extend(router.soundcloud_list_start_failed());
                }
                drop_shell_errors(sender, &mut messages);
                drain_log(&mut router);
                if !messages.is_empty() && !sink(CoreEvent::Deliver(messages)) {
                    break;
                }
                if !flush_prefs(
                    &mut router,
                    &mut *store,
                    &mut sink,
                    &mut prefs_save,
                    Instant::now(),
                    false,
                ) {
                    break;
                }
                if !apply_queued_requests(&mut router, &mut library, &mut gate, &mut sink) {
                    break;
                }
                let themes_asked = router.take_themes_request();
                if let Some(dir) = &data_dir {
                    let mut out = Vec::new();
                    if themes_asked {
                        out.push(Outbound::Themes(crate::themes::read(dir)));
                        // A folder changed by hand also changes what the gallery says about it.
                        if let Some((gallery, _)) = gallery.as_ref().filter(|(g, _)| g.opened()) {
                            out.push(Outbound::ThemeGallery(gallery.list(None)));
                        }
                    }
                    for ask in router.take_gallery_asks() {
                        if let Some((gallery, source)) = gallery.as_mut() {
                            out.extend(gallery_ask(gallery, source, ask, dir));
                        }
                    }
                    if !deliver(&mut sink, out) {
                        break;
                    }
                }
                if router.quit_requested() {
                    let _ = flush_prefs(
                        &mut router,
                        &mut *store,
                        &mut sink,
                        &mut prefs_save,
                        Instant::now(),
                        true,
                    );
                    if let Some(file) = &mut playback_file {
                        file.flush(&mut router, Instant::now(), true);
                    }
                    flush_listener(&mut router, &mut listener, Instant::now(), true);
                    let _ = sink(CoreEvent::Quit);
                    return;
                }
            }
            Ok(CoreMsg::SoundCloudLink(result)) => {
                if !deliver(&mut sink, router.finish_soundcloud_link(result)) {
                    break;
                }
            }
            Ok(CoreMsg::SoundCloudCover { permalink, path }) => {
                router.finish_soundcloud_cover(permalink, path);
            }
            Ok(CoreMsg::SoundCloudRowCover { link, path }) => {
                if !deliver(&mut sink, router.finish_soundcloud_row_cover(link, path)) {
                    break;
                }
            }
            Ok(CoreMsg::SoundCloudListing(listing)) => {
                let messages = match router.soundcloud_listed(listing) {
                    Listed::Ignore => Vec::new(),
                    Listed::Done(messages) => messages,
                    Listed::Resolve(request) => {
                        let started = soundcloud.as_ref().map(|(art, tx)| {
                            let (art, tx) = (Arc::clone(art), tx.clone());
                            thread::Builder::new()
                                .name("banana-soundcloud-playlist".into())
                                .spawn(move || {
                                    let resolved = soundcloud_pictures::playlist(
                                        &HttpOEmbed::new(),
                                        request,
                                        &art,
                                    );
                                    let _ =
                                        tx.send(CoreMsg::SoundCloudPlaylist(Box::new(resolved)));
                                })
                        });
                        if started.is_some_and(|started| started.is_ok()) {
                            Vec::new()
                        } else {
                            router.soundcloud_list_start_failed()
                        }
                    }
                };
                if !deliver(&mut sink, messages) {
                    break;
                }
            }
            Ok(CoreMsg::SoundCloudPlaylist(result)) => {
                if !deliver(&mut sink, router.finish_soundcloud_playlist(*result)) {
                    break;
                }
            }
            Ok(CoreMsg::PreviewPicture { address, path }) => {
                preview.picture.arrived(&address, path);
            }
            Ok(CoreMsg::ArtistLook(message)) => {
                if !deliver(&mut sink, vec![*message]) {
                    break;
                }
            }
            Ok(CoreMsg::SoundCloudReport(report)) => {
                if !deliver(&mut sink, router.report_soundcloud(report)) {
                    break;
                }
            }
            Ok(CoreMsg::SoundCloudOutput { seq, ok }) => {
                let player = banana_ipc::settings::WebPlayer::SoundCloud;
                if !deliver(&mut sink, router.report_web_output(player, seq, ok)) {
                    break;
                }
            }
            Ok(CoreMsg::ReplyError(code)) => {
                if !sink(CoreEvent::Deliver(vec![Outbound::Error { code }])) {
                    break;
                }
            }
            Ok(CoreMsg::RootAdded(root)) => {
                if let Some(runtime) = library.as_mut() {
                    let outcome = runtime.add_root(root);
                    if !roots_changed(&mut router, runtime, outcome, &mut sink) {
                        break;
                    }
                }
            }
            Ok(CoreMsg::Library(request)) => {
                if let Some(runtime) = library.as_mut()
                    && !apply_request(request, &mut router, runtime, &mut gate, &mut sink)
                {
                    break;
                }
            }
            Ok(CoreMsg::Startup(control)) => router.set_startup_registration(control.0),
            Ok(CoreMsg::SettingsReset) => {
                if !deliver(&mut sink, vec![Outbound::SettingsReset]) {
                    break;
                }
            }
            Ok(CoreMsg::Listener(data)) => listener = Some(data),
            Ok(CoreMsg::RootRefused(error)) => {
                let message = Outbound::FolderRefused {
                    reason: error.into(),
                };
                if !deliver(&mut sink, vec![message]) {
                    break;
                }
            }
            Ok(CoreMsg::PickerClosed) => gate.picker_closed(),
            Ok(CoreMsg::Apple(AppleEvent::PreviewPicture { address, path })) => {
                preview.picture.arrived(&address, path);
            }
            Ok(CoreMsg::Apple(event)) => {
                let messages = router.apple_event(event);
                drain_log(&mut router);
                if !deliver(&mut sink, messages) {
                    break;
                }
            }
            Ok(CoreMsg::AppleLog(line)) => log_line(&line),
            Ok(message @ (CoreMsg::AppleSignOutOwed(_) | CoreMsg::AppleSignedIn(_))) => {
                match message {
                    CoreMsg::AppleSignOutOwed(owed) => router.set_apple_sign_out_owed(owed),
                    CoreMsg::AppleSignedIn(signed_in) => router.set_apple_signed_in(signed_in),
                    _ => {}
                }
                if !flush_prefs(
                    &mut router,
                    &mut *store,
                    &mut sink,
                    &mut prefs_save,
                    Instant::now(),
                    false,
                ) {
                    break;
                }
            }
            Ok(CoreMsg::Addons(mut supervisor)) => {
                router.enable_addons();
                supervisor.allow_auto_checks(router.preferences().auto_update);
                let messages = supervisor.start(Instant::now());
                spotify_route = supervisor.take_spotify_route();
                addons = Some(supervisor);
                if !deliver(&mut sink, messages) {
                    break;
                }
                if let Some(supervisor) = addons.as_deref()
                    && !sync_sign_in_window(
                        sign_in_window_info(supervisor),
                        &mut sign_in_window,
                        &mut sink,
                    )
                {
                    break;
                }
            }
            Ok(CoreMsg::Addon(event)) => {
                if let Some(supervisor) = addons.as_mut() {
                    let messages = supervisor.event(event, Instant::now());
                    router.allow_addon_tracks(&messages);
                    if !deliver(&mut sink, messages)
                        || !sync_soundcloud_sign_in(supervisor, &mut sink)
                    {
                        break;
                    }
                    if !sync_sign_in_window(
                        sign_in_window_info(supervisor),
                        &mut sign_in_window,
                        &mut sink,
                    ) {
                        break;
                    }
                }
            }
            Ok(CoreMsg::SoundCloudSignInToken { id, token }) => {
                if let Some(supervisor) = addons.as_mut() {
                    let messages = supervisor.sign_in_token(&id, token, Instant::now());
                    if !deliver(&mut sink, messages)
                        || !sync_soundcloud_sign_in(supervisor, &mut sink)
                    {
                        break;
                    }
                }
            }
            Ok(CoreMsg::SoundCloudSignInClosed { id, failed }) => {
                if let Some(supervisor) = addons.as_mut() {
                    let messages = supervisor.sign_in_window_closed(&id, failed, Instant::now());
                    if !deliver(&mut sink, messages)
                        || !sync_soundcloud_sign_in(supervisor, &mut sink)
                    {
                        break;
                    }
                }
            }
            Ok(CoreMsg::SoundCloudSignInCleared) => {
                if let Some(supervisor) = addons.as_mut() {
                    let messages = supervisor.sign_in_window_cleared(Instant::now());
                    if !deliver(&mut sink, messages)
                        || !sync_soundcloud_sign_in(supervisor, &mut sink)
                    {
                        break;
                    }
                }
            }
            Ok(CoreMsg::SignInWindowClosed) => {
                if let Some(supervisor) = addons.as_mut() {
                    let messages = supervisor.cancel_sign_in_window(Instant::now());
                    if !deliver(&mut sink, messages) {
                        break;
                    }
                    if !sync_sign_in_window(
                        sign_in_window_info(supervisor),
                        &mut sign_in_window,
                        &mut sink,
                    ) {
                        break;
                    }
                }
            }
            Ok(CoreMsg::SoloistPicked(file)) => {
                picking_soloist = false;
                if let Some(route) = spotify_route.as_deref_mut() {
                    if let Some(file) = file {
                        // A refused file shows in the view's `problem`.
                        let _ = route.soloist_mut().take_download(&file, Instant::now());
                    }
                    route.show_again();
                }
            }
            Ok(CoreMsg::Scan(event)) => {
                if let Some(runtime) = library.as_mut()
                    && !on_scan_event(event, &mut router, runtime, &mut sink)
                {
                    break;
                }
            }
            Ok(CoreMsg::LyricsMatches {
                query_id,
                songs,
                done,
            }) => {
                let found = Outbound::LyricsMatches {
                    query_id,
                    songs,
                    done,
                };
                if !deliver(&mut sink, vec![found]) {
                    break;
                }
            }
            Ok(CoreMsg::Lyrics {
                entry,
                lyrics,
                names,
            }) => {
                if !deliver(&mut sink, router.finish_lyrics(entry, lyrics, names)) {
                    break;
                }
            }
            Ok(CoreMsg::ThemeGallery(source)) => {
                gallery = data_dir.as_deref().map(|dir| (Gallery::new(dir), source));
            }
            Ok(CoreMsg::ThemeList(result)) => {
                if let Some((gallery, _)) = gallery.as_mut() {
                    gallery.fetched(result);
                    if !deliver(&mut sink, vec![Outbound::ThemeGallery(gallery.list(None))]) {
                        break;
                    }
                }
            }
            Ok(CoreMsg::Updates(checker)) => {
                router.enable_update_check();
                updates = Some(checker);
                // A page that asked for the settings before this hears that the switch works.
                if !deliver(
                    &mut sink,
                    vec![Outbound::Settings(router.settings_snapshot())],
                ) {
                    break;
                }
            }
            Ok(CoreMsg::UpdateProgress(percent)) => {
                if !deliver(&mut sink, router.update_progress(percent)) {
                    break;
                }
            }
            Ok(CoreMsg::UpdateReady(Ok(ready))) => {
                let out = match ready.start() {
                    Ok(()) => router.update_installing(),
                    Err(failed) => router.update_install_failed(failed.word()),
                };
                let started = out.iter().any(|one| {
                    matches!(
                        one,
                        Outbound::UpdateStatus {
                            state: banana_ipc::UpdateState::Installing,
                            ..
                        }
                    )
                });
                if !deliver(&mut sink, out) {
                    break;
                }
                // The installer closes Banana anyway; quitting first saves everything the normal way.
                if started && !sink(CoreEvent::Quit) {
                    break;
                }
            }
            Ok(CoreMsg::UpdateReady(Err(failed))) => {
                if !deliver(&mut sink, router.update_install_failed(failed.word())) {
                    break;
                }
            }
            Ok(CoreMsg::UpdateChecked(outcome)) => {
                if outcome == UpdateOutcome::Failed {
                    let retry = Instant::now() + spread_out(RETRY_AFTER, RETRY_SPREAD);
                    next_app_check = next_app_check.map(|next| next.min(retry));
                }
                if !deliver(&mut sink, router.finish_update_check(outcome)) {
                    break;
                }
            }
            Ok(CoreMsg::OnlineLyrics { entry, outcome }) => {
                if !deliver(&mut sink, router.finish_online_lyrics(entry, outcome)) {
                    break;
                }
            }
            Ok(CoreMsg::Stop(waiting)) => {
                saving = waiting;
                break;
            }
            #[cfg(all(feature = "accounts", windows))]
            Ok(CoreMsg::Account(message)) => account.handle(message, &mut router),
            #[cfg(feature = "listen-together")]
            Ok(CoreMsg::Listen(message)) => {
                if !deliver(&mut sink, listen.handle(message, &mut router)) {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                if !deliver(&mut sink, router.library_pages()) {
                    break;
                }
            }
        }
        // Before anything below asks the add-ons to do something: the switch counts at once.
        if let Some(supervisor) = addons.as_mut() {
            supervisor.allow_auto_checks(router.preferences().auto_update);
        }

        // Mash: an invite starts a session or joins one, and the session's state goes back to the invites.
        #[cfg(all(feature = "accounts", windows, feature = "listen-together"))]
        {
            account.set_mash_able(listen.internet_able());
            if account.take_host_wish() {
                listen.mash_host();
            }
            if let Some(code) = account.take_mash_join() {
                listen.mash_join(&code);
            }
            account.mash_phase(listen.mash_phase());
            // Who this side is in a Mash, and the pictures of the people in it. Without an account nothing is named.
            match account.own_name() {
                Some((name, handle)) => {
                    listen.set_me(Some(name), Some(handle), account.own_picture())
                }
                None => listen.set_me(None, None, None),
            }
            for picture in listen.wanted_pictures() {
                if let Some(page) = account.picture_for_page(&picture) {
                    listen.set_picture(&picture, page);
                }
            }
        }
        // The account follows the song and makes its calls after every message too, not only on the player's tick.
        #[cfg(all(feature = "accounts", windows))]
        {
            account.step(&mut router, Instant::now());
            if let Some(status) = account.take_status()
                && !sink(CoreEvent::Account(status))
            {
                break;
            }
        }
        let now = Instant::now();
        if now >= beat.next {
            #[cfg(windows)]
            if let Some(runtime) = library.as_mut()
                && runtime.watch_for_changes(router.preferences().watch_folders, now)
                && !deliver(&mut sink, library_host::scan_progress(&mut router, 0))
            {
                break;
            }
            let now_ms = now
                .duration_since(clock)
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX);
            if addons.is_some() && addon_listen.is_none() {
                let id = router.listen_to_songs(Sources::AddOns);
                // A listening add-on also shows the song playing now, as other scrobblers do. Its own switch stops both.
                router.set_listen_now_playing(id, true);
                addon_listen = Some(id);
            }
            let mut messages = router.tick(now_ms);
            let heard = addon_listen
                .map(|id| router.take_listen_events(id))
                .unwrap_or_default();
            if let Some(supervisor) = addons.as_mut() {
                for event in &heard {
                    supervisor.listen(event);
                }
                messages.extend(supervisor.tick(now));
                // A window sign-in that timed out closes its window.
                if !sync_soundcloud_sign_in(supervisor, &mut sink) {
                    break;
                }
            }
            drain_log(&mut router);
            on_tick(now_ms);
            if let Some(presence) = &discord {
                let discord_on = router.preferences().discord;
                if discord_on || last_discord_on {
                    let (snapshot, track) = if discord_on {
                        let artist_picture = |song: &TrackIdentity| match song {
                            TrackIdentity::SoundCloud(link) => addons
                                .as_ref()?
                                .artist_picture(link.as_str())
                                .map(str::to_owned),
                            _ => router.artist_picture(song).map(str::to_owned),
                        };
                        let address_of = |path: &str| discord_art.as_ref()?.address_of(path);
                        let card = router.preferences().discord_card;
                        let snapshot = router.current_with_art();
                        // Settings shows the card as it is built here; the last song stays in it when nothing plays.
                        preview.kept = match preview_from_snapshot(
                            &snapshot,
                            card,
                            address_of,
                            artist_picture,
                        ) {
                            Some(next) => Some(next),
                            None => preview
                                .kept
                                .take()
                                .and_then(|kept| kept.kept_after(&snapshot, card)),
                        };
                        preview.current = Some(
                            preview
                                .kept
                                .clone()
                                .unwrap_or_else(|| Preview::sample(card)),
                        );
                        let lyrics = router.card_lyrics().and_then(timed_lines);
                        if let Some(current) = &mut preview.current {
                            current.set_lyrics(lyrics.clone());
                        }
                        // The page draws only Banana's own pictures, so the artist's is downloaded off this thread: a
                        // SoundCloud one here, an Apple one by the Apple side.
                        if let Some(current) = &mut preview.current
                            && let Some((art, tx)) = &soundcloud
                        {
                            let held = |path: &str| art.holds(path);
                            if let Some(address) =
                                preview.picture.wanted(current.artist_address(), held)
                            {
                                if let Some(url) = soundcloud::cover_url(&address) {
                                    let (art, tx) = (Arc::clone(art), tx.clone());
                                    // A thread that cannot start leaves the drawn figure.
                                    let _ = thread::Builder::new()
                                        .name("banana-preview-art".into())
                                        .spawn(move || {
                                            let path = fetch_soundcloud_picture(&url).map(
                                                |(kind, bytes)| art.insert(&address, kind, bytes),
                                            );
                                            let _ =
                                                tx.send(CoreMsg::PreviewPicture { address, path });
                                        });
                                } else if let Some(side) = apple.as_mut() {
                                    side.send(vec![AppleRequest::PreviewPicture { address }]);
                                }
                            }
                            preview.picture.attach(current);
                        }
                        if let Some(update) = preview.due(now) {
                            messages.push(update);
                        }
                        let track =
                            presence_from_snapshot(&snapshot, card, address_of, artist_picture)
                                .map(|mut track| {
                                    track.lyrics = lyrics;
                                    track
                                });
                        (Some(snapshot), track)
                    } else {
                        (None, None)
                    };
                    presence.show(discord_on, snapshot.as_ref(), track);
                    last_discord_on = discord_on;
                }
            }
            beat.ticked(now);
            if !messages.is_empty()
                || plays(&router)
                || spotify_route
                    .as_deref()
                    .is_some_and(SpotifyRoute::soloist_runs)
            {
                beat.busy(now);
            }
            if !messages.is_empty() && !sink(CoreEvent::Deliver(messages)) {
                break;
            }
            if let Some(supervisor) = addons.as_deref()
                && !sync_sign_in_window(
                    sign_in_window_info(supervisor),
                    &mut sign_in_window,
                    &mut sink,
                )
            {
                break;
            }
            if !flush_prefs(
                &mut router,
                &mut *store,
                &mut sink,
                &mut prefs_save,
                now,
                false,
            ) {
                break;
            }
            if router.quit_requested() {
                let _ = flush_prefs(
                    &mut router,
                    &mut *store,
                    &mut sink,
                    &mut prefs_save,
                    Instant::now(),
                    true,
                );
                if let Some(file) = &mut playback_file {
                    file.flush(&mut router, Instant::now(), true);
                }
                flush_listener(&mut router, &mut listener, Instant::now(), true);
                let _ = sink(CoreEvent::Quit);
                return;
            }
        }
        if let Some(file) = &mut playback_file {
            file.flush(&mut router, now, false);
        }
        let saved = flush_listener(&mut router, &mut listener, now, false);
        if !deliver(&mut sink, saved) {
            break;
        }
        #[cfg(feature = "listen-together")]
        {
            if !deliver(&mut sink, listen.step(&mut router, now)) {
                break;
            }
            // A guest's Spotify and SoundCloud songs are looked up through its own add-ons, its Apple Music songs through its
            // own Apple Music, and the answers go back to it.
            let mut looked = Vec::new();
            for ask in listen.take_asks() {
                use crate::listen::Ask;
                let apple = banana_listen::wire::Service::Apple.source();
                let (lookup, now_known) = match ask {
                    Ask::Song { lookup, source, id } if source == apple => {
                        (lookup, crate::listen::ask_apple(&mut router, lookup, &id))
                    }
                    Ask::Find {
                        lookup,
                        source,
                        isrc,
                        term,
                    } if source == apple => (
                        lookup,
                        crate::listen::ask_apple_find(&mut router, lookup, isrc, term),
                    ),
                    Ask::Song { lookup, source, id } => match addons.as_mut() {
                        Some(supervisor) => {
                            supervisor.look_up(lookup, source, id, now);
                            (lookup, None)
                        }
                        None => (lookup, Some(crate::addons::Looked::NoService)),
                    },
                    Ask::Find {
                        lookup,
                        source,
                        term,
                        ..
                    } => match addons.as_mut() {
                        Some(supervisor) => {
                            supervisor.find(lookup, source, term, now);
                            (lookup, None)
                        }
                        None => (lookup, Some(crate::addons::Looked::NoService)),
                    },
                };
                if let Some(answer) = now_known {
                    looked.extend(listen.looked(lookup, answer, &mut router));
                }
            }
            if let Some(supervisor) = addons.as_mut() {
                router.note_isrcs(supervisor.take_isrcs());
                for (lookup, answer) in supervisor.take_looked() {
                    looked.extend(listen.looked(lookup, answer, &mut router));
                }
            }
            for (lookup, found) in router.take_apple_listen_looked() {
                let answer = crate::listen::apple_looked(found);
                looked.extend(listen.looked(lookup, answer, &mut router));
            }
            if !deliver(&mut sink, looked) {
                break;
            }
            if let Some(status) = listen.take_status()
                && !sink(CoreEvent::Listen(status))
            {
                break;
            }
        }
        let moved_on = router.advance_stream_fade(
            now.duration_since(clock)
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX),
        );
        if !deliver(&mut sink, moved_on) {
            break;
        }
        fade_step = router
            .stream_fading()
            .then(|| now + Duration::from_millis(FADE_STEP_MS));
        if let Some(output) = router.take_soundcloud_output()
            && !sink(CoreEvent::SoundCloudOutput(output))
        {
            break;
        }
        let lead = router.take_soundcloud_lead();
        if !lead.is_empty() && !sink(CoreEvent::SoundCloudFade(lead)) {
            break;
        }
        let commands = router.take_soundcloud_commands();
        if !commands.is_empty() && !sink(CoreEvent::SoundCloud(commands)) {
            break;
        }
        let fade = router.take_soundcloud_fade();
        if !fade.is_empty() && !sink(CoreEvent::SoundCloudFade(fade)) {
            break;
        }
        // One cover at a time: songs skipped while it is read are passed over, and the one playing after it is asked for.
        if let Some((art, tx)) = &soundcloud
            && cover_reader
                .as_ref()
                .is_none_or(thread::JoinHandle::is_finished)
            && let Some(permalink) = router.take_soundcloud_cover(|path| art.holds(path))
        {
            let (art, tx) = (Arc::clone(art), tx.clone());
            // Without it the song keeps the cover from the list.
            cover_reader = thread::Builder::new()
                .name("banana-soundcloud-cover".into())
                .spawn(move || {
                    let http = HttpOEmbed::new();
                    if let Some(path) = soundcloud_pictures::playing_cover(&http, &permalink, &art)
                    {
                        let _ = tx.send(CoreMsg::SoundCloudCover { permalink, path });
                    }
                })
                .ok();
        }
        // Covers of liked songs on screen. The router hands out a few at a time.
        if let Some((art, tx)) = &soundcloud {
            let mut refused = Vec::new();
            while let Some((link, permalink)) = router.take_soundcloud_row_cover() {
                let (art, tx, asked) = (Arc::clone(art), tx.clone(), link.clone());
                let started = thread::Builder::new()
                    .name("banana-soundcloud-like-cover".into())
                    .spawn(move || {
                        let path =
                            soundcloud_pictures::row_cover(&HttpOEmbed::new(), &permalink, &art);
                        let _ = tx.send(CoreMsg::SoundCloudRowCover { link, path });
                    });
                if started.is_err() {
                    refused.extend(router.finish_soundcloud_row_cover(asked, None));
                }
            }
            if !deliver(&mut sink, refused) {
                break;
            }
        }
        router.sync_queue_art();
        if let Some((query_id, query)) = router.take_lyrics_search() {
            match &lyrics_index {
                Some(index) => index.search(query_id, query),
                None => {
                    let none = Outbound::LyricsMatches {
                        query_id,
                        songs: Vec::new(),
                        done: true,
                    };
                    if !deliver(&mut sink, vec![none]) {
                        break;
                    }
                }
            }
        }
        if let Some(request) = router.take_lyrics_request() {
            let path = library
                .as_ref()
                .and_then(|runtime| runtime.indexes().resolve(&request.song));
            match (path, &lyrics_reader) {
                (Some(path), Some(reader)) => reader.read(request.entry, path),
                _ => {
                    if !deliver(&mut sink, router.finish_lyrics(request.entry, None, None)) {
                        break;
                    }
                }
            }
        }
        if let Some(worker) = &online_lyrics {
            worker.allow(router.preferences().online_lyrics);
        }
        // The list goes to the worker before the job does: an idle worker wakes on the job at once and drops one the list
        // does not name. A song skipped meanwhile is left out, so it is not sent.
        if let Some(worker) = &online_lyrics {
            worker.want(router.online_lyrics_wanted());
        }
        if let Some(request) = router.take_online_lyrics_request() {
            let entry = request.entry;
            match &online_lyrics {
                Some(worker) => worker.find(
                    entry,
                    banana_api::lrclib::Song {
                        title: request.names.title,
                        artist: request.names.artist,
                        album: request.names.album,
                        duration_secs: request.duration_secs,
                    },
                ),
                None => {
                    if !deliver(&mut sink, router.finish_online_lyrics(entry, Err(()))) {
                        break;
                    }
                }
            }
        }
        if updates.is_some() && next_app_check.is_none_or(|at| now >= at) {
            router.queue_quiet_update_check();
            next_app_check = Some(now + spread_out(CHECK_EVERY, CHECK_SPREAD));
        }
        // Asked on a thread of its own, so a slow answer holds nothing up.
        if let Some(checker) = &updates
            && router.take_update_check()
        {
            let releases = Arc::clone(&checker.releases);
            let back = checker.back.clone();
            let started = thread::Builder::new()
                .name("banana-update-check".into())
                .spawn(move || {
                    let outcome = update_check::check(releases.as_ref(), env!("CARGO_PKG_VERSION"));
                    let _ = back.send(CoreMsg::UpdateChecked(outcome));
                });
            if started.is_err()
                && !deliver(&mut sink, router.finish_update_check(UpdateOutcome::Failed))
            {
                break;
            }
        }
        if router.take_themes_folder() && !sink(CoreEvent::OpenThemesFolder) {
            break;
        }
        if let Some(version) = router.take_release_page()
            && !sink(CoreEvent::OpenReleasePage(version))
        {
            break;
        }
        // Only after the listener pressed Update. Downloads and checks on a thread of its own.
        if let Some(version) = router.take_install_update() {
            let started = updates.as_ref().and_then(|checker| {
                let releases = crate::self_update::releases();
                let back = checker.back.clone();
                thread::Builder::new()
                    .name("banana-self-update".into())
                    .spawn(move || {
                        let progress = back.clone();
                        let name = crate::self_update::folder_name();
                        let ready = crate::self_update::prepare(
                            releases.as_ref(),
                            crate::self_update::is_signed,
                            &version,
                            env!("CARGO_PKG_VERSION"),
                            crate::self_update::SETUP_APP,
                            &crate::self_update::folder_root(),
                            &name,
                            |percent| {
                                let _ = progress.send(CoreMsg::UpdateProgress(percent));
                            },
                        );
                        let _ = back.send(CoreMsg::UpdateReady(ready));
                    })
                    .ok()
            });
            if started.is_none() && !deliver(&mut sink, router.update_install_failed("start")) {
                break;
            }
        }
        for request in router.take_artist_look_requests() {
            if let Some(looks) = &artist_looks {
                looks.request(request);
            }
        }
        let requests = router.take_addon_requests();
        if let Some(supervisor) = addons.as_mut()
            && !requests.is_empty()
        {
            let messages: Vec<Outbound> = requests
                .into_iter()
                .flat_map(|request| supervisor.request(request, now))
                .collect();
            if !deliver(&mut sink, messages) {
                break;
            }
            if let Some(link) = supervisor.take_sign_in_link()
                && !sink(CoreEvent::OpenSignIn(link))
            {
                break;
            }
            if !sync_soundcloud_sign_in(supervisor, &mut sink) {
                break;
            }
        }
        if let Some(supervisor) = addons.as_deref()
            && !sync_sign_in_window(
                sign_in_window_info(supervisor),
                &mut sign_in_window,
                &mut sink,
            )
        {
            break;
        }
        let soloist = router.take_soloist_requests();
        if let Some(route) = spotify_route.as_deref_mut()
            && !soloist_requests(soloist, route, &mut picking_soloist, &mut sink, now)
        {
            break;
        }
        if let Some(installed) = addons.as_mut().and_then(|s| s.take_soundcloud_change())
            && !deliver(&mut sink, router.soundcloud_home_installed(installed))
        {
            break;
        }
        if let Some(supervisor) = addons.as_mut()
            && !pump_addons(
                &mut router,
                supervisor,
                spotify_route.as_deref_mut(),
                &mut sink,
                now,
            )
        {
            break;
        }
        // After the pump, so a change it made goes out now.
        if let Some(view) = spotify_route
            .as_deref_mut()
            .and_then(SpotifyRoute::take_view)
            && let Ok(view) = serde_json::to_value(view)
            && !deliver(&mut sink, vec![Outbound::Soloist(view)])
        {
            break;
        }
        let requests = router.take_apple_requests();
        if let Some(side) = apple.as_mut()
            && !requests.is_empty()
        {
            side.send(requests);
        }
    }
    let _ = flush_prefs(
        &mut router,
        &mut *store,
        &mut sink,
        &mut prefs_save,
        Instant::now(),
        true,
    );
    if let Some(file) = &mut playback_file {
        file.flush(&mut router, Instant::now(), true);
    }
    flush_listener(&mut router, &mut listener, Instant::now(), true);
    // Before the add-ons and the Apple helper are closed, which can take longer than Windows waits.
    drop(saving);
    // What waits to be sent goes to disk, with one short try to send it.
    #[cfg(all(feature = "accounts", windows))]
    account.shut(&mut router);
    // The other side hears that the session ended, and the ports close.
    #[cfg(feature = "listen-together")]
    listen.shut();
}

#[cfg(test)]
mod pace_tests {
    use super::*;

    fn ticks(beat: &mut Beat, from: Instant, length: Duration, playing: bool) -> u32 {
        let mut count = 0;
        while beat.next <= from + length {
            let now = beat.next;
            beat.ticked(now);
            if playing {
                beat.busy(now);
            }
            count += 1;
        }
        count
    }

    #[test]
    fn the_core_ticks_slowly_only_while_banana_waits() {
        let start = Instant::now();
        let minute = Duration::from_secs(60);
        let mut beat = Beat::new(start);
        assert_eq!(ticks(&mut beat, start, minute, true), 240, "a song plays");
        // The song stopped: the pace stays for what follows, then it slows down.
        let stopped = start + minute;
        assert_eq!(ticks(&mut beat, stopped, QUIET_AFTER, false), 40);
        let quiet = stopped + QUIET_AFTER;
        assert_eq!(ticks(&mut beat, quiet, minute, false), 60);
        // A message brings the next tick forward, and the ones after it.
        let message = quiet + minute + Duration::from_millis(100);
        beat.busy(message);
        assert_eq!(beat.next, message + TICK_INTERVAL);
        assert_eq!(ticks(&mut beat, message, Duration::from_secs(5), false), 20);
    }

    #[cfg(all(feature = "accounts", windows))]
    #[test]
    fn answers_for_the_account_do_not_keep_the_ticks_fast() {
        use crate::account::AccountMsg;

        let answer = CoreMsg::Account(AccountMsg::Picture(String::new(), None));
        let start = Instant::now();
        let mut beat = Beat::new(start);
        ticks(&mut beat, start, QUIET_AFTER, false);
        // Signed in, the site answers every 10 seconds.
        let mut count = 0;
        for answered in 1..=6 {
            let now = start + QUIET_AFTER * answered;
            if stirs(&answer) {
                beat.busy(now);
            }
            count += ticks(&mut beat, now, QUIET_AFTER, false);
        }
        assert_eq!(count, 60, "a quiet minute");
        assert!(stirs(&CoreMsg::PickerClosed), "every other message counts");
    }
}

#[cfg(test)]
mod place_tests {
    use super::*;
    use banana_core::{
        ids::LocalId,
        player::Availability,
        queue::{Entry, Origin, RepeatMode},
        session::EntryView,
        track::{PlainText, TrackMeta},
    };

    fn open(playing: bool, held: bool) -> Outbound {
        snapshot(None, 0, playing, held)
    }

    /// A queue message with a song at a place.
    fn at_place(song: EntryId, position_ms: u32, held: bool) -> Outbound {
        let local = LocalId::try_from("l.0123456789abcdef0123456789abcdef".to_owned());
        let view = EntryView {
            entry: Entry {
                id: song,
                track: TrackMeta {
                    identity: TrackIdentity::Local(local.expect("valid id")),
                    library_id: None,
                    title: PlainText::sanitize("Harbor"),
                    artist: PlainText::sanitize("North Hall"),
                    album: None,
                    duration_ms: None,
                },
                origin: Origin::Pick,
            },
            availability: Availability::Confirmed,
            art_url: None,
            moved_from: None,
        };
        snapshot(Some(view), position_ms, true, held)
    }

    fn snapshot(
        current: Option<EntryView>,
        position_ms: u32,
        playing: bool,
        held: bool,
    ) -> Outbound {
        Outbound::Snapshot(QueueSnapshot::Open {
            rev: 1,
            current,
            playing,
            play_pending: false,
            held,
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
        })
    }

    fn place(entry: EntryId, position_ms: u32, age_ms: u32) -> Outbound {
        Outbound::Position {
            entry,
            position_ms,
            age_ms,
        }
    }

    #[test]
    fn the_page_hears_a_place_once_a_second_or_when_the_player_is_off_its_count() {
        let (song, start) = (EntryId::from_raw(7), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        let mut pace = PlacePace::default();
        assert!(pace.passes(&open(true, false), start));
        let mut heard = Vec::new();
        for quarter in 1..=16_u32 {
            let ms = quarter * 250;
            // The report is a little old when it gets here, and says so.
            if pace.passes(&place(song, ms - 30, 30), at(ms.into())) {
                heard.push(ms);
            }
        }
        assert_eq!(heard, [250, 1250, 2250, 3250], "every second");
        // A stall, a seek and another song go out at once.
        assert!(pace.passes(&place(song, 4_000, 0), at(4_250)));
        assert!(!pace.passes(&place(song, 4_240, 0), at(4_500)), "10 ms off");
        assert!(pace.passes(&place(song, 90_000, 0), at(4_750)));
        assert!(pace.passes(&place(EntryId::from_raw(8), 90_250, 0), at(5_000)));
        // After a snapshot the page has a new start.
        assert!(pace.passes(&open(true, false), at(5_100)));
        assert!(pace.passes(&place(EntryId::from_raw(8), 90_500, 0), at(5_250)));
        // The page's clock stands still: every place counts.
        for still in [open(false, false), open(true, true)] {
            assert!(pace.passes(&still, at(5_300)));
            assert!(pace.passes(&place(EntryId::from_raw(8), 90_500, 0), at(5_350)));
            assert!(pace.passes(&place(EntryId::from_raw(8), 90_550, 0), at(5_400)));
        }
    }

    #[test]
    fn a_delivery_goes_out_without_the_places_the_page_knows() {
        let (song, start) = (EntryId::from_raw(7), Instant::now());
        let quarter = start + Duration::from_millis(250);
        let mut pace = PlacePace::default();
        let first = CoreEvent::Deliver(vec![open(true, false), place(song, 0, 0)]);
        assert!(
            matches!(pace.thin(first, start), Some(CoreEvent::Deliver(sent)) if sent.len() == 2)
        );
        let known = CoreEvent::Deliver(vec![place(song, 250, 0)]);
        assert!(pace.thin(known, quarter).is_none());
        let mixed = CoreEvent::Deliver(vec![place(song, 250, 0), Outbound::SettingsReset]);
        assert!(matches!(
            pace.thin(mixed, quarter),
            Some(CoreEvent::Deliver(sent)) if matches!(sent[..], [Outbound::SettingsReset])
        ));
        assert!(matches!(
            pace.thin(CoreEvent::Quit, quarter),
            Some(CoreEvent::Quit)
        ));
    }

    #[test]
    fn a_place_that_was_left_out_goes_right_before_the_snapshot_that_repeats_it() {
        let (song, start) = (EntryId::from_raw(7), Instant::now());
        // What the page gets with `next` at 600 ms, when it heard the place at 0 and not the ones after it.
        let after = |next: Outbound| {
            let mut pace = PlacePace::default();
            let mut sent = |messages, ms| match pace.thin(
                CoreEvent::Deliver(messages),
                start + Duration::from_millis(ms),
            ) {
                Some(CoreEvent::Deliver(messages)) => messages,
                _ => Vec::new(),
            };
            assert_eq!(
                sent(vec![at_place(song, 0, false), place(song, 0, 0)], 0).len(),
                2
            );
            assert!(sent(vec![place(song, 240, 10)], 250).is_empty());
            assert!(sent(vec![place(song, 480, 20)], 500).is_empty());
            let got = sent(vec![next], 600);
            // Only once.
            assert_eq!(sent(vec![at_place(song, 480, false)], 610).len(), 1);
            got
        };
        for held in [false, true] {
            // The latest place, as old as it is by now.
            assert!(matches!(
                after(at_place(song, 480, held))[..],
                [
                    Outbound::Position {
                        entry,
                        position_ms: 480,
                        age_ms: 120
                    },
                    Outbound::Snapshot(_)
                ] if entry == song
            ));
        }
        // A seek and another song bring a place of their own.
        for next in [
            at_place(song, 90_000, false),
            at_place(EntryId::from_raw(8), 0, false),
            open(false, false),
        ] {
            assert!(matches!(after(next)[..], [Outbound::Snapshot(_)]));
        }
    }

    #[test]
    fn a_left_out_place_and_its_snapshot_in_one_delivery_stay_in_order() {
        let (song, start) = (EntryId::from_raw(7), Instant::now());
        let mut pace = PlacePace::default();
        let first = CoreEvent::Deliver(vec![at_place(song, 0, false), place(song, 0, 0)]);
        assert!(pace.thin(first, start).is_some());
        let both = CoreEvent::Deliver(vec![place(song, 250, 0), at_place(song, 250, false)]);
        assert!(matches!(
            pace.thin(both, start + Duration::from_millis(250)),
            Some(CoreEvent::Deliver(sent)) if matches!(
                sent[..],
                [Outbound::Position { position_ms: 250, age_ms: 0, .. }, Outbound::Snapshot(_)]
            )
        ));
    }
}

#[cfg(test)]
mod soloist_request_tests {
    use super::*;
    use crate::soloist::{LaunchError, Launcher, Problem, Process};
    use banana_core::secret::Secret;
    use std::{ffi::OsString, path::Path};

    struct NoProgram;
    impl Launcher for NoProgram {
        fn check(&mut self, _exe: &Path) -> Result<(), LaunchError> {
            Err(LaunchError::NotSpotify)
        }
        fn launch(
            &mut self,
            _exe: &Path,
            _args: &[OsString],
            _keep_output: bool,
        ) -> Result<Box<dyn Process>, LaunchError> {
            Err(LaunchError::NotFound)
        }
    }

    #[test]
    fn requests_change_the_view_and_ask_the_window_only_for_a_file_or_a_page() {
        let dir =
            std::env::temp_dir().join(format!("banana-soloist-requests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut route = SpotifyRoute::new(&dir, Box::new(NoProgram));
        let _ = route.take_view();
        let mut picking = false;
        let mut asked = Vec::new();
        let mut sink = |event| {
            asked.push(event);
            true
        };
        let requests = vec![
            SoloistOp::State,
            SoloistOp::Pick,
            SoloistOp::Pick,
            SoloistOp::OpenPage(SoloistPage::Key),
            SoloistOp::Key(Secret::new("made-up-key".into())),
            SoloistOp::Use(false),
        ];
        assert!(soloist_requests(
            requests,
            &mut route,
            &mut picking,
            &mut sink,
            Instant::now()
        ));
        let view = route.take_view().unwrap().soloist;
        assert_eq!(view.problem, Some(Problem::NotFound));
        assert!(!view.use_soloist);
        assert!(!view.key_saved);
        assert!(soloist_requests(
            vec![SoloistOp::Cancel],
            &mut route,
            &mut picking,
            &mut sink,
            Instant::now()
        ));
        assert_eq!(route.take_view().unwrap().soloist.problem, None);
        assert!(matches!(
            asked[..],
            [
                CoreEvent::PickSoloist,
                CoreEvent::OpenSoloistPage(SoloistPage::Key)
            ]
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_guide_opens_only_spotify_s_two_pages() {
        for page in [SoloistPage::Download, SoloistPage::Key] {
            assert!(
                crate::config::soloist_page(page).starts_with("https://developer.spotify.com/")
            );
        }
    }
}
