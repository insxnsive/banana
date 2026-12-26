//! The add-on supervisor. It lives on the core thread and owns every add-on process: which ones are on, starting and
//! stopping them, the handshake, request ids and timeouts, and turning their answers into page messages.
//!
//! Each running add-on has three small threads: one writes Banana's frames to its standard input, one reads its frames
//! from standard output and hands them to the core thread as [`AddonEvent`]s, and one reads and throws away its standard
//! error so a chatty add-on never blocks. Nothing an add-on sends reaches the page or the log as is: answers become
//! `providerSearchResults` with tracks checked by `banana_addon::to_track_meta`, and a broken add-on is just stopped.
//! An add-on with an account is asked for its state, and a sign-in that waits for the user's browser is followed by
//! asking again until it ends. An add-on with `play` plays the tracks it found ([`playback`]).
//!
//! The processes themselves come from a [`Launcher`]: on Windows the AppContainer one in [`launch`], in tests a fake.
//! Official add-ons are installed and updated by [`install`], one at a time on a thread of its own; the supervisor moves
//! the result into place here, after stopping the old process. See `docs/addons.md`.

use crate::diag_log::DiagLog;
use crate::soloist::route::{SPOTIFY_SOURCE, ask_removal, cancel_removal};
use crate::update_check::spread_out;
use banana_addon::{
    AccountAction, AccountNeed, AccountState, AccountToken, AccountView, AddonArtist,
    AddonCollection, AddonCollectionSummary, AddonHomeRow, AddonMessage, AddonState, BrowseKind,
    CATALOG, Capability, Check, Discovered, ENABLED_FILE, Enabled, ErrorCode, FailReason,
    FrameReader, HomeShelf, HostMessage, LibraryList, MAX_IN_FLIGHT, PROTOCOL, PlaybackState,
    ProviderArtistView, ProviderCollectionSummaryView, ProviderCollectionView, browse_ref,
    catalog_view, discover, executable_path, hash_file, is_account_token, is_later_version,
    official, to_artist_view, to_collection_summary_view, to_collection_view, version_at_least,
    view, write_message,
};
use banana_core::ids::{EntryId, TrackIdentity};
use banana_core::player::{
    PlayerCommand, PlayerReport, PlayerWindow, UnavailableReason, WindowRev,
};
use banana_core::track::{PlainText, TrackMeta};
use banana_host::AddonRequest;
use banana_ipc::{BrowseProblem, CoverOf, Outbound};
use banana_store::{FileBackend, PrefsBackend};
use covers::{Covers, Wanted};
use home::home_page;
use install::{Failure, Installer, Prepared};
use library::library_page;
use listed::{ForPage, Listed};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

pub mod covers;
mod home;
pub mod install;
#[cfg(windows)]
pub mod launch;
mod library;
mod listed;
mod listen;
mod playback;
pub use playback::PLAY_TIMEOUT;

/// An add-on must answer `hello` within this time after it starts.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// A request without an answer in this time fails.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// After `shutdown`, the longest Banana waits before it ends the process.
pub const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);
/// The longest wait for a process that was ended by force to be gone. Until then Windows keeps its files in use.
const KILLED_WAIT: Duration = Duration::from_secs(1);
/// The folder under Banana's data folder that holds one folder per add-on.
pub const ADDONS_DIR: &str = "addons";
/// The most timed-out requests remembered per add-on. An answer to an older one counts as a protocol break.
pub const MAX_LATE: usize = 64;
/// Artists whose picture address is remembered. Past this the memory starts over.
const MAX_ARTIST_PICTURES: usize = 256;
/// How often an add-on is asked whether a waiting sign-in went through.
pub const SIGN_IN_POLL: Duration = Duration::from_secs(3);
/// The longest a sign-in waits for the user.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The pause before each try to start an add-on again after its process ended on its own. After the last one it stays
/// off and Settings offers Restart.
pub const RESTART_PAUSES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(15)];
/// An add-on that ran this long since its last restart gets all its tries back.
pub const RESTART_FORGET: Duration = Duration::from_secs(10 * 60);
/// The pauses before the kept session is tried again after the service could not be reached or did not answer. After
/// the last one it waits for the next run.
pub const RESTORE_PAUSES: [Duration; 4] = [
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(2 * 60),
    Duration::from_secs(5 * 60),
];

/// What the page is told when an add-on stopped (`problem` codes; the page owns the sentences).
const DID_NOT_START: &str = "didNotStart";
/// The `notice` code for an install that found the newest release already installed.
const UP_TO_DATE: &str = "upToDate";
const STOPPED: &str = "stopped";
const SOURCE_TAKEN: &str = "sourceTaken";
/// Account `problem` codes.
const SIGN_IN_FAILED: &str = "signInFailed";
const SIGN_OUT_FAILED: &str = "signOutFailed";
const SESSION_RESTORE_FAILED: &str = "sessionRestoreFailed";
/// An add-on that listens said its service no longer takes the sign-in.
const RECONNECT: &str = "reconnect";
/// The row `problem` of an Uninstall that stopped because the kept SoundCloud session could not be deleted.
const SESSION_NOT_REMOVED: &str = "sessionNotRemoved";
/// The row `problem` of an Uninstall that could not move the add-on's folder, because something still uses it.
const NOT_REMOVED: &str = "notRemoved";
/// The row `problem` of an install that stopped because the data of the copy uninstalled before could not be deleted.
const OLD_DATA_NOT_REMOVED: &str = "oldDataNotRemoved";
/// A running Banana looks for newer add-on releases again after this long, plus a random part of [`CHECK_SPREAD`], so
/// copies do not all ask at the same time.
pub(crate) const CHECK_EVERY: Duration = Duration::from_secs(20 * 60 * 60);
pub(crate) const CHECK_SPREAD: Duration = Duration::from_secs(8 * 60 * 60);
/// The same after a check that got no answer.
pub(crate) const RETRY_AFTER: Duration = Duration::from_secs(60 * 60);
pub(crate) const RETRY_SPREAD: Duration = Duration::from_secs(20 * 60);
/// Opening Settings checks again when the last check is at least this old.
pub(crate) const SETTINGS_CHECKS_AFTER: Duration = Duration::from_secs(60 * 60);
/// The one add-on that may ask for Banana's own sign-in window (`signInWindow`). Any other add-on that asks gets the
/// answer of a sign-in that ended without an account, as before.
pub const SIGN_IN_WINDOW_ADDON: &str = "soundcloud-web";
/// The first [`SIGN_IN_WINDOW_ADDON`] version that reads `signInWindow` in Banana's `hello`. Releases before it reject a
/// `hello` with a field they do not know, so they never get it.
pub const SIGN_IN_WINDOW_MIN_ADDON: &str = "0.2.0";

/// Whether Banana's `hello` tells add-on `id` at manifest `version` that the sign-in window is there.
pub fn offers_sign_in_window(id: &str, version: &str) -> bool {
    id == SIGN_IN_WINDOW_ADDON && version_at_least(version, SIGN_IN_WINDOW_MIN_ADDON)
}

/// Where the web session captured in the sign-in window is kept between runs. On Windows that is Credential Manager
/// under the add-on's own target (`soundcloud_signin::CredentialSessions`); tests use a fake, and without one nothing is
/// kept.
pub trait SessionStore: Send {
    /// Keeps `token` after the add-on said it signed in with it.
    fn save(&mut self, token: &AccountToken) -> io::Result<()>;
    /// The session kept from an earlier run, if any.
    fn read(&mut self) -> io::Result<Option<AccountToken>>;
    /// Disconnect and Uninstall: deletes the kept session and the sign-in window's browsing data.
    fn forget(&mut self) -> io::Result<()>;
}

/// What the shell should do with the sign-in window, taken with [`Addons::take_sign_in_window`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInWindowCommand {
    /// Open the window for add-on `id`.
    Open(String),
    /// Bring the open window to the front. Nothing happens when it has closed in the meantime.
    Raise,
    /// Close the window and clear its browsing data: the sign-in was cancelled, timed out or its add-on stopped.
    Close,
}

/// The official Spotify add-on whose device-code sign-in opens in Banana's Spotify sign-in window.
pub const SPOTIFY_ADDON: &str = "spotify-librespot";
/// The official Last.fm add-on, whose sign-in page the Last.fm row may open without a click on Open link.
const LASTFM_ADDON: &str = "lastfm";

/// Last.fm's own sign-in page: `https://www.last.fm/api/auth`, with any query, and no user name or port.
fn is_lastfm_sign_in(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let path = path.split(['?', '#']).next().unwrap_or_default();
    authority.eq_ignore_ascii_case("www.last.fm") && path == "/api/auth"
}

/// What the Spotify add-on said about the signed-in account, taken with [`Addons::take_spotify_news`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpotifyNews {
    /// A song started playing.
    Played,
    /// The listener uninstalled the add-on. An update or a reinstall is not this.
    Uninstalled,
    /// Spotify refused the key for this song, so it never started.
    Refused {
        /// The queue entry of the refused song.
        entry: EntryId,
        /// The add-on's id for that song.
        track: String,
    },
    /// The user signed out of Spotify.
    SignedOut,
}

/// A started add-on process, as the supervisor needs it.
pub trait AddonProcess: Send {
    /// True once the process has ended.
    fn exited(&mut self) -> bool;
    /// Ends the process now. Doing it twice is harmless.
    fn kill(&mut self);
}

/// A started add-on: its process and Banana's ends of its three pipes.
pub struct Launched {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    pub process: Box<dyn AddonProcess>,
}

impl std::fmt::Debug for Launched {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Launched").finish_non_exhaustive()
    }
}

/// Starts add-on processes. The executable was checked and its hash matched the pinned one just before.
pub trait Launcher: Send {
    fn launch(&mut self, found: &Discovered, exe: &Path) -> io::Result<Launched>;
    /// Removes the sandbox (and the data in it) of add-on `id`, whose folder was deleted and whose process has ended.
    fn remove_sandbox(&mut self, id: &str) -> io::Result<()>;
}

/// Something an add-on's reader thread saw.
#[derive(Debug)]
pub struct AddonEvent {
    id: String,
    run: u64,
    kind: EventKind,
}

#[derive(Debug)]
enum EventKind {
    Message(Box<AddonMessage>),
    /// A frame that is too large, cut short or not exactly one known message.
    Broken,
    /// Its standard output closed between frames: the process ended.
    Ended,
    /// The install thread is done with this id.
    Installed(Result<Prepared, Failure>),
    /// The process of an add-on in [`Addons::stopping`] has ended.
    Stopped,
    /// The update check read this id's newest release: the version this Banana can run that is newer, if any.
    Checked(Result<Option<String>, Failure>),
    /// The update check has been through every add-on. The id is empty.
    CheckDone,
    /// A cover of a search result is here.
    Cover(covers::Arrived),
}

/// What goes on once the process of an add-on has ended and its files are free.
#[derive(Debug)]
enum After {
    /// Its folder is deleted, and then its sandbox.
    Uninstall,
    /// The new release takes the place of its folder.
    Install(Prepared),
    /// The add-ons that are on are started, this one too if it was turned on again. When the user deleted its folder, its
    /// sandbox is removed.
    Nothing,
}

struct Stopping {
    after: After,
    thread: Option<thread::JoinHandle<()>>,
}

/// The way an add-on's reader thread reaches the core thread. False when the core thread is gone.
pub type EventSink = Arc<dyn Fn(AddonEvent) -> bool + Send + Sync>;

/// Every add-on and what Banana knows about it.
pub struct Addons {
    dir: PathBuf,
    store: Box<dyn PrefsBackend + Send>,
    enabled: Enabled,
    found: Vec<Discovered>,
    slots: BTreeMap<String, Slot>,
    launcher: Box<dyn Launcher>,
    /// Add-ons whose process is ending on a thread of its own. None of them starts, and their files are left alone, until
    /// its [`EventKind::Stopped`].
    stopping: BTreeMap<String, Stopping>,
    sink: EventSink,
    next_run: u64,
    banana: String,
    /// Without one (tests of the rest) an install fails at once.
    installer: Option<Installer>,
    /// Without them results keep their placeholders.
    covers: Option<Covers>,
    /// Official add-ons waiting to be installed. The first one is being fetched.
    installing: VecDeque<String>,
    /// Why the last install of an add-on failed, until it is tried or switched again.
    install_problems: BTreeMap<String, &'static str>,
    /// Add-ons an install found nothing to do for, until the next request about add-ons.
    up_to_date: BTreeSet<String>,
    /// The answers to [Addons::look_up] since the last [Addons::take_looked].
    looked: Vec<(u32, Looked)>,
    /// The ISRCs of tracks the add-ons named since the router last took them, for Listen together.
    isrcs: Vec<(TrackIdentity, String)>,
    /// Add-ons whose queued install is to leave them on once it has passed every check: a new install, and an update of
    /// one that was on. Decided at the click, for that click only.
    start_on: BTreeSet<String>,
    /// The install under way is SoundCloud's first one, not an update.
    new_soundcloud: bool,
    /// SoundCloud was just installed for the first time (`true`) or uninstalled (`false`); see
    /// [`Addons::take_soundcloud_change`].
    soundcloud_change: Option<bool>,
    /// Installed official add-ons for which the last check found a newer release this Banana can run.
    updates: BTreeSet<String>,
    /// Add-ons with an official id whose files are not a signed release that Banana installed, as of the last
    /// [`Addons::refresh`]. For a running one, [`Running::verified`] says it.
    unsigned: BTreeSet<String>,
    /// A check for newer releases is running on its thread.
    checking: bool,
    /// The button was pressed while another check ran: its own check starts when that one is done.
    manual_queued: bool,
    /// When the last check started, and when the next one is due. Both on the monotonic clock, so a changed PC clock
    /// does nothing, and after sleep one check is due, not one for each day missed.
    checked_at: Option<Instant>,
    next_check: Option<Instant>,
    /// "Check for updates automatically". Off, only the button asks GitHub for newer releases.
    auto_checks: bool,
    /// A check of this run of checks got no answer, so it is tried again sooner.
    check_failed: bool,
    /// Why the button's last check of an add-on did not work, until a later check does.
    check_problems: BTreeMap<String, &'static str>,
    /// Test builds only: a hand-copied folder under an official id may listen ([`Addons::trusting_test_copies`]).
    trust_test_copies: bool,
    /// The running check was asked for with the debug button, so its answers are shown, errors included.
    manual_check: bool,
    /// A sign-in link the user asked to open, for the shell to take.
    open_link: Option<String>,
    /// The add-on whose sign-in window the shell was told to open, until it was told to close it.
    window_shown: Option<String>,
    /// Set when the user asked to see the open sign-in window again.
    window_raise: bool,
    /// Set when the shell was told to close the sign-in window, until it says the window is gone.
    window_closing: bool,
    /// An Uninstall that waits for the open sign-in window to close and its profile folder to be cleared.
    uninstall_after_window: Option<String>,
    /// The kept web session of [`SIGN_IN_WINDOW_ADDON`]. None in tests of the rest.
    sessions: Option<Box<dyn SessionStore>>,
    /// Cleanup succeeded while the SoundCloud add-on was absent or being uninstalled.
    missing_session_cleaned: bool,
    /// The track an add-on plays now.
    play: Option<playback::Play>,
    /// The volume each play starts with, 0 to 100, and 0 while muted.
    volume: u8,
    /// Playback reports for the router, for the core thread to take.
    reports: Vec<PlayerReport>,
    /// What the Spotify add-on's plays and account say about whether Spotify refuses the account.
    spotify_news: Vec<SpotifyNews>,
    /// Soloist and the choice between it and the add-on, carried to the core thread with the supervisor.
    spotify_route: Option<Box<crate::soloist::SpotifyRoute>>,
    /// The picture address of each artist an add-on described, by profile link, for the Discord card.
    artist_pictures: BTreeMap<String, String>,
}

impl std::fmt::Debug for Addons {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Addons")
            .field("found", &self.found.len())
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Slot {
    /// The state while no process runs. A running one is `starting` until its `hello`, then `on`.
    state: SlotState,
    running: Option<Running>,
    /// Restarts used since the user turned it on or it last ran for [`RESTART_FORGET`].
    restarts: usize,
    restarted: Option<Instant>,
    restart_at: Option<Instant>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct SlotState {
    state: Option<AddonState>,
    problem: Option<&'static str>,
}

impl SlotState {
    const OFF: Self = Self {
        state: Some(AddonState::Off),
        problem: None,
    };

    fn failed(problem: &'static str) -> Self {
        Self {
            state: Some(AddonState::Failed),
            problem: Some(problem),
        }
    }
}

struct Running {
    run: u64,
    source: String,
    /// True when the add-on folder was exactly the signed official release that Banana installed, as the process started
    /// ([`Enabled::is_verified`]). False for a folder copied in by hand, even one with an official id.
    verified: bool,
    allowed: Vec<Capability>,
    /// What the add-on said in its `hello`. Empty until then.
    capabilities: Vec<Capability>,
    writer: mpsc::Sender<HostMessage>,
    process: Box<dyn AddonProcess>,
    /// Set until the add-on answered `hello`.
    hello_by: Option<Instant>,
    next_id: u32,
    pending: BTreeMap<u32, Pending>,
    /// Requests that timed out, at most [`MAX_LATE`]: one late answer to each is ignored. Any other answer to an id
    /// that is not pending (a second answer, or one to an id never sent) breaks the protocol.
    late: BTreeSet<u32>,
    /// The newest search that did not fit in the requests out at once: page query id and query.
    waiting: Option<(u32, String)>,
    /// The same for the newest request for artists, albums and playlists, which has a place of its own.
    waiting_catalog: Option<(u32, String)>,
    /// Set once an add-on with an account answered `hello`.
    account: Option<Account>,
    /// Banana's `hello` said `signInWindow: true`: the signed release (`verified`) of an add-on that reads it
    /// ([`offers_sign_in_window`]).
    sign_in_window: bool,
    /// Ids of recent plays: what an add-on still says about an old one is ignored.
    plays: BTreeSet<u32>,
    /// Playback events counted in the second that started at the instant.
    events: (Instant, u32),
    /// The play whose start this listening add-on was told.
    hearing: Option<u32>,
    /// The service asked to slow down: until then Banana's own reads of it (Home's artist pages, covers and Listen
    /// together's lookups) are not sent. Any request's `rateLimited` answer sets it.
    limited_until: Option<Instant>,
}

/// How long Banana's own reads of a service wait after it asked to slow down: as long as Home waits.
const LIMIT_REST: Duration = Duration::from_secs(5 * 60);

/// How soon after one question about a refused sign-in the next may go out. An add-on that refuses and then says it is
/// signed in would otherwise keep Banana and the page going round.
const DOUBT_PAUSE: Duration = Duration::from_secs(10);

struct Pending {
    request: Request,
    until: Instant,
    /// The epoch of the account whose private playlists the add-on may open, when one was signed in at the time.
    account: Option<u32>,
}

/// What a request that is out asked for.
#[derive(Clone, Copy)]
enum Request {
    /// A search, with the page's query id.
    Search(u32),
    /// A request for the artists, albums and playlists of a search, with the page's query id.
    Catalog(u32),
    /// An artist page request, with the page's query id.
    Artist(u32),
    /// An album or playlist page request, with the page's query id. With `cover_only` the page wants its picture and none of
    /// its tracks.
    Collection { query_id: u32, cover_only: bool },
    /// A page of an artist's tracks, with the page's query id.
    ArtistTracks(u32),
    /// The songs similar to one track, with the page's query id.
    Related(u32),
    /// A song looked up for Listen together, with its own number. The answer goes to [Addons::take_looked], never to
    /// the page.
    Lookup(u32),
    /// A song another listener plays from another service, searched for by its artist and title for Listen together, with
    /// its own number. The answer goes to [Addons::take_looked] as the songs found, never to the page.
    Find(u32),
    /// A song kept from an earlier run that the listener pressed, looked up as a Listen together song is, with the page's
    /// query id. The answer is a `providerLookup`.
    Kept(u32),
    /// A page of the signed-in account's library, with the page's query id. The answer counts only while `epoch` is still the
    /// account's, so nothing of an account that was signed out reaches the page.
    Library {
        query_id: u32,
        list: LibraryList,
        epoch: u32,
    },
    /// A shelf of Home, with the page's query id. An account shelf carries the account's `epoch`, as a library page does.
    Home {
        query_id: u32,
        shelf: HomeShelf,
        epoch: Option<u32>,
    },
    /// An account request. Its answer counts only while `epoch` is still the account's.
    Account { action: AccountAction, epoch: u32 },
    /// An `accountToken`: the session from the sign-in window (`restore` false) or the one kept from an earlier run
    /// (`restore` true). Answered with an `account` message.
    Token { epoch: u32, restore: bool },
}

#[derive(Default)]
struct Account {
    view: AccountView,
    /// Moves on with every sign-in or sign-out, so a late answer to an older question changes nothing.
    epoch: u32,
    /// Set while a sign-in waits for the user.
    wait: Option<Wait>,
    /// True for [`SIGN_IN_WINDOW_ADDON`]: it may ask for the sign-in window.
    window_ok: bool,
    /// The session sent in an `accountToken` that is still out, kept only until the add-on answers.
    token: Option<AccountToken>,
    /// Set once the kept session was offered in this run, so a failing one is not sent again and again.
    restored: bool,
    /// When to ask for the status again, which offers the kept session once more.
    retry_at: Option<Instant>,
    /// How many of [`RESTORE_PAUSES`] were used in this run.
    retries: usize,
    /// The add-on answered a request with `signedOut` while its account shows signed in, and was asked which it is.
    doubted: bool,
    /// When it was last asked for that reason.
    doubt_asked: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Wait {
    next_poll: Instant,
    give_up: Instant,
    /// The user signs in in Banana's window: nothing to ask the add-on until the window hands over a session.
    window: bool,
}

impl Account {
    fn end_wait(&mut self) {
        self.wait = None;
        self.view.url = None;
        self.view.code = None;
        self.view.window = false;
    }

    /// True while the sign-in window should be open for this account.
    fn wants_window(&self) -> bool {
        self.wait.is_some_and(|wait| wait.window) && self.view.window
    }

    fn signed_out(&mut self, problem: Option<&'static str>) {
        self.end_wait();
        self.token = None;
        self.view.state = AccountState::SignedOut;
        self.view.display = None;
        if problem.is_some() {
            self.view.problem = problem;
        }
    }

    /// An `account` answer to `action`. `window` is the answer's `signInWindow`: only a sign-in of the add-on allowed
    /// the window starts it, with no link to show and nothing to ask until the window hands over a session.
    #[expect(
        clippy::too_many_arguments,
        reason = "the fields of one account answer"
    )]
    fn answered(
        &mut self,
        action: AccountAction,
        signed_in: bool,
        display: Option<&str>,
        needs: Option<AccountNeed>,
        link: Option<(String, Option<String>)>,
        window: bool,
        now: Instant,
    ) {
        self.view.needs = needs.map(|AccountNeed::Premium| "premium");
        if signed_in {
            self.end_wait();
            self.retry_at = None;
            self.view.state = AccountState::SignedIn;
            self.view.display = display
                .map(PlainText::sanitize)
                .filter(|name| !name.as_str().is_empty());
            self.view.problem = None;
        } else if window && self.window_ok && action == AccountAction::SignIn {
            self.end_wait();
            self.view.state = AccountState::SigningIn;
            self.view.display = None;
            self.view.window = true;
            self.wait = Some(Wait {
                next_poll: now + SIGN_IN_TIMEOUT,
                give_up: now + SIGN_IN_TIMEOUT,
                window: true,
            });
        } else if let Some((url, code)) = link.filter(|_| action != AccountAction::SignOut) {
            self.view.state = AccountState::SigningIn;
            self.view.display = None;
            self.view.url = Some(url);
            self.view.code = code;
            self.wait.get_or_insert(Wait {
                next_poll: now + SIGN_IN_POLL,
                give_up: now + SIGN_IN_TIMEOUT,
                window: false,
            });
        } else {
            // A sign-in that ends without an account did not work.
            let failed = action == AccountAction::SignIn || self.wait.is_some();
            self.signed_out(failed.then_some(SIGN_IN_FAILED));
        }
    }

    /// An `accountToken` that got an `error`, no answer in time, or could not be sent. A session from the window was a
    /// sign-in that failed; a kept session that could not be checked leaves the account signed out, and is kept for
    /// the next run in case the add-on or the network was only briefly unable.
    fn token_failed(&mut self, restore: bool) {
        self.token = None;
        if restore {
            self.signed_out(Some(SESSION_RESTORE_FAILED));
        } else {
            self.signed_out(Some(SIGN_IN_FAILED));
        }
    }

    /// The kept session could not be checked for want of an answer: plan another try, while any are left.
    fn plan_restore(&mut self, now: Instant) {
        if let Some(&pause) = RESTORE_PAUSES.get(self.retries) {
            self.retries += 1;
            self.retry_at = Some(now + pause);
        }
    }

    /// An `error` answer to `action`, or no answer in time.
    fn failed(&mut self, action: AccountAction) {
        match action {
            // A question that failed while the user signs in is asked again at the next poll.
            AccountAction::Status if self.wait.is_some() => {}
            AccountAction::Status => {
                if self.view.state == AccountState::Checking {
                    self.view.state = AccountState::SignedOut;
                }
            }
            AccountAction::SignIn => self.signed_out(Some(SIGN_IN_FAILED)),
            AccountAction::SignOut => self.view.problem = Some(SIGN_OUT_FAILED),
        }
    }
}

impl Running {
    fn ready(&self) -> bool {
        self.hello_by.is_none()
    }

    /// A request for a catalog and a Listen together lookup are left out: each has a place of its own, so it never takes one
    /// from a search or a page, nor waits for them.
    fn searches_out(&self) -> usize {
        self.pending
            .values()
            .filter(|pending| {
                matches!(
                    pending.request,
                    Request::Search(_)
                        | Request::Artist(_)
                        | Request::Collection { .. }
                        | Request::ArtistTracks(_)
                        | Request::Related(_)
                )
            })
            .count()
    }

    /// Whether a lookup is out, for Listen together or for a kept song: only one goes at a time.
    fn looking_up(&self) -> bool {
        self.pending.values().any(|pending| {
            matches!(
                pending.request,
                Request::Lookup(_) | Request::Find(_) | Request::Kept(_)
            )
        })
    }

    /// The service asked to slow down at `now`. A later time is kept, never an earlier one.
    fn limited(&mut self, now: Instant) {
        let until = now + LIMIT_REST;
        self.limited_until = Some(self.limited_until.map_or(until, |was| was.max(until)));
    }

    fn is_limited(&self, now: Instant) -> bool {
        self.limited_until.is_some_and(|until| now < until)
    }

    /// Whether a new search may go out now. Only one search is out at a time: add-ons answer in turn, so a search the
    /// user already typed past would only hold up the newest one. A newer search waits instead (see `waiting`).
    fn can_search(&self) -> bool {
        self.searches_out() < MAX_IN_FLIGHT
            && !self
                .pending
                .values()
                .any(|pending| matches!(pending.request, Request::Search(_)))
    }

    /// Whether a request for artists, albums and playlists may go out now. As with searches, one is out at a time and
    /// the newest waits. Searches do not count, so neither ever holds up the other.
    fn can_ask_catalog(&self) -> bool {
        !self
            .pending
            .values()
            .any(|pending| matches!(pending.request, Request::Catalog(_)))
    }

    fn take_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    fn new_play_id(&mut self) -> u32 {
        let id = self.take_id();
        self.plays.insert(id);
        if self.plays.len() > MAX_LATE {
            self.plays.pop_first();
        }
        id
    }

    /// Takes the next request id and sends the message built with it. The request is then pending.
    fn send(
        &mut self,
        request: Request,
        message: impl FnOnce(u32) -> HostMessage,
        now: Instant,
    ) -> bool {
        let id = self.take_id();
        if self.writer.send(message(id)).is_err() {
            return false;
        }
        let account = self
            .capabilities
            .contains(&Capability::Library)
            .then(|| self.library_epoch())
            .flatten();
        self.pending.insert(
            id,
            Pending {
                request,
                until: now + REQUEST_TIMEOUT,
                account,
            },
        );
        true
    }

    /// Asks the add-on about its account. A sign-in or sign-out starts a new epoch; a status question keeps it.
    fn ask_account(&mut self, action: AccountAction, now: Instant) {
        let Some(account) = &mut self.account else {
            return;
        };
        if action != AccountAction::Status {
            account.epoch = account.epoch.wrapping_add(1);
            account.view.problem = None;
        }
        let epoch = account.epoch;
        let sent = self.send(
            Request::Account { action, epoch },
            |id| HostMessage::Account { id, action },
            now,
        );
        if !sent && let Some(account) = &mut self.account {
            account.failed(action);
        }
    }

    /// The add-on answered a request with `signedOut` while its account shows signed in. One such answer signs nobody out:
    /// the add-on is asked for its account, and that answer decides. The add-on knows it without asking its service. True
    /// when it could not be asked.
    ///
    /// SoundCloud's add-on is left alone: it keeps a refused session until the user disconnects, as its lists say, and is
    /// searched without one.
    fn doubt_sign_in(&mut self, now: Instant) -> bool {
        let asking = self.asking_account();
        match &mut self.account {
            Some(account)
                if account.view.state == AccountState::SignedIn && self.source != "soundcloud" =>
            {
                account.doubted = true;
            }
            _ => return false,
        }
        !asking && self.ask_in_doubt(now)
    }

    /// Asks about an account in doubt, at most once in [`DOUBT_PAUSE`]; [`Addons::tick`] asks when that is over. True when
    /// it could not be asked.
    fn ask_in_doubt(&mut self, now: Instant) -> bool {
        let Some(account) = self.account.as_mut().filter(|account| {
            account.doubted
                && account
                    .doubt_asked
                    .is_none_or(|at| now.saturating_duration_since(at) >= DOUBT_PAUSE)
        }) else {
            return false;
        };
        account.doubt_asked = Some(now);
        self.ask_account(AccountAction::Status, now);
        !self.asking_account() && self.take_doubt()
    }

    /// Whether the account was in doubt. The page then gets the account again, also when it is as before.
    fn take_doubt(&mut self) -> bool {
        self.account
            .as_mut()
            .is_some_and(|account| std::mem::take(&mut account.doubted))
    }

    /// What to tell the page about a request the add-on answered with `code`. A failure without a reason of its own is put
    /// down to nobody being signed in when that is the case.
    fn browse_problem(&self, code: ErrorCode) -> Option<BrowseProblem> {
        match code {
            ErrorCode::Offline => Some(BrowseProblem::Offline),
            ErrorCode::RateLimited => Some(BrowseProblem::RateLimited),
            ErrorCode::NotFound => Some(BrowseProblem::NotFound),
            ErrorCode::SignedOut => Some(BrowseProblem::SignedOut),
            ErrorCode::Unsupported | ErrorCode::Failed => self
                .account
                .as_ref()
                .filter(|account| {
                    matches!(
                        account.view.state,
                        AccountState::SignedOut | AccountState::SigningIn
                    )
                })
                .map(|_| BrowseProblem::SignedOut),
        }
    }

    /// Whether an account question (or session hand-over) of the current epoch is out.
    fn asking_account(&self) -> bool {
        let Some(account) = &self.account else {
            return false;
        };
        self.pending.values().any(|pending| match pending.request {
            Request::Account { epoch, .. } | Request::Token { epoch, .. } => epoch == account.epoch,
            Request::Search(_)
            | Request::Catalog(_)
            | Request::Artist(_)
            | Request::Collection { .. }
            | Request::ArtistTracks(_)
            | Request::Related(_)
            | Request::Lookup(_)
            | Request::Find(_)
            | Request::Kept(_)
            | Request::Library { .. }
            | Request::Home { .. } => false,
        })
    }

    /// The account's epoch while it is signed in and no sign-out is on its way: only then may its library be read or shown.
    fn library_epoch(&self) -> Option<u32> {
        let account = self.account.as_ref()?;
        let leaving = self.pending.values().any(|pending| {
            matches!(pending.request, Request::Account { action: AccountAction::SignOut, epoch }
                if epoch == account.epoch)
        });
        (account.view.state == AccountState::SignedIn && !leaving).then_some(account.epoch)
    }

    fn library_out(&self) -> usize {
        self.pending
            .values()
            .filter(|pending| matches!(pending.request, Request::Library { .. }))
            .count()
    }

    fn home_out(&self) -> usize {
        self.pending
            .values()
            .filter(|pending| matches!(pending.request, Request::Home { .. }))
            .count()
    }

    /// Hands a web session to the add-on in an `accountToken`, answered with an `account` message. A frame that
    /// cannot be written ends a sign-in as failed and a restore as signed out.
    fn send_token(&mut self, token: AccountToken, restore: bool, now: Instant) {
        let Some(account) = &self.account else {
            return;
        };
        let epoch = account.epoch;
        let sent = self.send(
            Request::Token { epoch, restore },
            |id| HostMessage::AccountToken { id, token },
            now,
        );
        if !sent && let Some(account) = &mut self.account {
            account.token_failed(restore);
        }
    }
}

/// A `providerLookup` that found no song, and why.
fn failed_lookup(source: &str, query_id: u32, problem: BrowseProblem) -> Outbound {
    Outbound::ProviderLookup {
        source: source.to_owned(),
        query_id,
        track: None,
        problem: Some(problem),
    }
}

/// Whether the folder of add-on `id` was deleted. One that an update moved aside and could not replace was not.
fn is_gone(dir: &Path, id: &str) -> bool {
    matches!(fs::symlink_metadata(dir.join(id)), Err(e) if e.kind() == io::ErrorKind::NotFound)
        && !install::is_set_aside(dir, id)
}

fn failed_search(source: &str, query_id: u32, problem: Option<BrowseProblem>) -> Outbound {
    Outbound::ProviderSearchResults {
        source: source.to_owned(),
        query_id,
        tracks: Vec::new(),
        credits: Vec::new(),
        dates: Vec::new(),
        failed: true,
        problem,
    }
}

fn failed_catalog(source: &str, query_id: u32) -> Outbound {
    Outbound::ProviderSearchCatalog {
        source: source.to_owned(),
        query_id,
        artists: Vec::new(),
        collections: Vec::new(),
        failed: true,
    }
}

fn failed_artist(source: &str, query_id: u32, problem: Option<BrowseProblem>) -> Outbound {
    Outbound::ProviderArtist {
        source: source.to_owned(),
        query_id,
        artist: None,
        tracks: Vec::new(),
        credits: Vec::new(),
        dates: Vec::new(),
        collections: Vec::new(),
        failed: true,
        problem,
    }
}

fn failed_related(source: &str, query_id: u32) -> Outbound {
    Outbound::ProviderRelated {
        source: source.to_owned(),
        query_id,
        tracks: Vec::new(),
        failed: true,
    }
}

fn failed_artist_tracks(source: &str, query_id: u32, problem: Option<BrowseProblem>) -> Outbound {
    Outbound::ProviderArtistTracks {
        source: source.to_owned(),
        query_id,
        tracks: Vec::new(),
        dates: Vec::new(),
        next: None,
        partial: false,
        failed: true,
        problem,
    }
}

fn failed_library(
    source: &str,
    query_id: u32,
    list: LibraryList,
    problem: Option<BrowseProblem>,
) -> Outbound {
    Outbound::ProviderLibrary {
        source: source.to_owned(),
        query_id,
        list,
        tracks: Vec::new(),
        credits: Vec::new(),
        collections: Vec::new(),
        artists: Vec::new(),
        next: None,
        partial: false,
        failed: true,
        problem,
    }
}

fn failed_home(
    source: &str,
    query_id: u32,
    shelf: HomeShelf,
    problem: Option<BrowseProblem>,
) -> Outbound {
    Outbound::ProviderHome {
        source: source.to_owned(),
        query_id,
        shelf,
        tracks: Vec::new(),
        rows: Vec::new(),
        failed: true,
        problem,
    }
}

fn failed_collection(source: &str, query_id: u32, problem: Option<BrowseProblem>) -> Outbound {
    Outbound::ProviderCollection {
        source: source.to_owned(),
        query_id,
        collection: None,
        tracks: Vec::new(),
        credits: Vec::new(),
        dates: Vec::new(),
        failed: true,
        problem,
    }
}

impl Addons {
    /// The supervisor over `data_dir\addons`, with the choices in `data_dir\addons.json`. Reads nothing yet, and fetches
    /// nothing until the user asks for an install.
    pub fn new(data_dir: &Path, launcher: Box<dyn Launcher>, sink: EventSink) -> Self {
        Self::with_store(
            data_dir.join(ADDONS_DIR),
            Box::new(FileBackend::with_max_bytes(
                data_dir.join(ENABLED_FILE),
                banana_addon::MAX_ENABLED_BYTES,
            )),
            launcher,
            sink,
        )
        .with_installer(Installer::github_logging_to(DiagLog::new(data_dir)))
    }

    /// Where official add-ons are installed from.
    pub fn with_installer(mut self, installer: Installer) -> Self {
        self.installer = Some(installer);
        self
    }

    /// Where the web session of [`SIGN_IN_WINDOW_ADDON`] is kept between runs.
    pub fn with_sessions(mut self, sessions: Box<dyn SessionStore>) -> Self {
        self.sessions = Some(sessions);
        self
    }

    /// Soloist and the choice between it and the add-on, for the core thread to take with [`Addons::take_spotify_route`].
    pub fn with_spotify_route(mut self, route: crate::soloist::SpotifyRoute) -> Self {
        self.spotify_route = Some(Box::new(route));
        self
    }

    pub fn take_spotify_route(&mut self) -> Option<Box<crate::soloist::SpotifyRoute>> {
        self.spotify_route.take()
    }

    /// The picture address of the artist whose profile the SoundCloud song at `link` belongs to, when their page was opened.
    pub fn artist_picture(&self, link: &str) -> Option<&str> {
        let owner = link
            .strip_prefix("https://soundcloud.com/")?
            .split('/')
            .next()?;
        self.artist_pictures
            .get(&format!("https://soundcloud.com/{owner}"))
            .map(String::as_str)
    }

    /// Where the covers of search results come from.
    pub fn with_covers(mut self, covers: Covers) -> Self {
        self.covers = Some(covers);
        self
    }

    pub fn with_store(
        dir: PathBuf,
        store: Box<dyn PrefsBackend + Send>,
        launcher: Box<dyn Launcher>,
        sink: EventSink,
    ) -> Self {
        Self {
            dir,
            store,
            enabled: Enabled::default(),
            found: Vec::new(),
            slots: BTreeMap::new(),
            launcher,
            stopping: BTreeMap::new(),
            sink,
            next_run: 0,
            banana: env!("CARGO_PKG_VERSION").to_owned(),
            installer: None,
            covers: None,
            installing: VecDeque::new(),
            install_problems: BTreeMap::new(),
            up_to_date: BTreeSet::new(),
            looked: Vec::new(),
            isrcs: Vec::new(),
            start_on: BTreeSet::new(),
            new_soundcloud: false,
            soundcloud_change: None,
            updates: BTreeSet::new(),
            unsigned: BTreeSet::new(),
            checking: false,
            manual_queued: false,
            checked_at: None,
            next_check: None,
            auto_checks: true,
            check_failed: false,
            check_problems: BTreeMap::new(),
            trust_test_copies: false,
            manual_check: false,
            open_link: None,
            window_shown: None,
            window_raise: false,
            window_closing: false,
            uninstall_after_window: None,
            sessions: None,
            missing_session_cleaned: false,
            play: None,
            volume: 100,
            reports: Vec::new(),
            spotify_news: Vec::new(),
            spotify_route: None,
            artist_pictures: BTreeMap::new(),
        }
    }

    /// Reads the add-ons and the saved choices, forgets add-ons that were deleted, and starts each one that is on, one
    /// at a time. With no add-ons this writes nothing and returns nothing; the official cards are sent when Settings
    /// asks.
    pub fn start(&mut self, now: Instant) -> Vec<Outbound> {
        install::remove_leftovers(&self.dir);
        self.enabled = match self.store.read() {
            Ok(Some(bytes)) => Enabled::parse(&bytes),
            _ => Enabled::default(),
        };
        let mut out = self.read_folders();
        self.start_ready(now);
        // After the start: a running add-on's files were read for it just now, so only the others are read here.
        self.find_unsigned();
        // On a thread of its own: nothing here waits for the network. `tick` asks again later.
        if self.auto_checks {
            self.check_updates(false, now);
        } else {
            // None was made, so one is due once the switch goes on.
            self.next_check = Some(now);
        }
        if !self.found.is_empty() {
            out.extend(self.views());
        }
        out
    }

    /// Whether Banana looks for newer releases by itself. A check already sent still finishes.
    pub fn allow_auto_checks(&mut self, allowed: bool) {
        self.auto_checks = allowed;
    }

    /// Looks for newer releases of the installed official add-ons, on a thread of its own, one add-on after the other.
    /// It reads each newest release's signed file list and nothing else: it never installs, and an add-on is told
    /// about only when the release is newer than the installed one and this Banana can run it. Offline or rate limited
    /// is no news, except for a check the button asked for.
    fn check_updates(&mut self, manual: bool, now: Instant) {
        let Some(installer) = self.installer.clone() else {
            return;
        };
        let listed: Vec<_> = self
            .found
            .iter()
            .filter(|one| !self.installing.iter().any(|id| *id == one.id))
            .filter_map(|one| official(&one.id))
            .collect();
        if self.checking {
            self.manual_queued |= manual && !self.manual_check;
            return;
        }
        self.next_check = Some(now + spread_out(CHECK_EVERY, CHECK_SPREAD));
        if listed.is_empty() {
            return;
        }
        if manual {
            self.check_problems.clear();
        }
        self.checking = true;
        self.manual_check = manual;
        self.checked_at = Some(now);
        self.check_failed = false;
        let (dir, sink) = (self.dir.clone(), Arc::clone(&self.sink));
        let started = thread::Builder::new()
            .name("banana-addon-check".into())
            .spawn(move || {
                for one in listed {
                    let result = installer.check(one, &dir);
                    sink(AddonEvent {
                        id: one.id.to_owned(),
                        run: 0,
                        kind: EventKind::Checked(result),
                    });
                }
                sink(AddonEvent {
                    id: String::new(),
                    run: 0,
                    kind: EventKind::CheckDone,
                });
            })
            .is_ok();
        if !started {
            self.checking = false;
        }
    }

    /// The update check read one add-on's newest release.
    fn checked(&mut self, id: &str, result: Result<Option<String>, Failure>) -> Vec<Outbound> {
        let installed = self
            .found
            .iter()
            .find(|one| one.id == id)
            .filter(|_| !self.installing.iter().any(|one| one == id));
        let Some(installed) = installed else {
            return Vec::new();
        };
        let version = installed.manifest.as_ref().ok().map(|one| &one.version);
        let manual = self.manual_check;
        self.check_failed |= matches!(
            result,
            Err(Failure::Unreachable | Failure::RateLimited | Failure::Refused | Failure::Download)
        );
        let changed = match result {
            // An update installed while the check ran is not offered again.
            Ok(Some(newer)) if version.is_none_or(|one| is_later_version(&newer, one)) => {
                let cleared = self.check_problems.remove(id).is_some();
                let notice = self.up_to_date.remove(id);
                self.updates.insert(id.to_owned()) || cleared || notice
            }
            Ok(_) => {
                let had = self.updates.remove(id);
                let cleared = self.check_problems.remove(id).is_some();
                if manual {
                    self.up_to_date.insert(id.to_owned());
                }
                had || cleared || manual
            }
            Err(failure) if manual => {
                self.check_problems.insert(id.to_owned(), failure.code());
                true
            }
            Err(_) => false,
        };
        if changed { self.views() } else { Vec::new() }
    }

    /// Every add-on of a check has been through.
    fn check_done(&mut self, now: Instant) -> Vec<Outbound> {
        self.checking = false;
        if self.check_failed {
            let retry = now + spread_out(RETRY_AFTER, RETRY_SPREAD);
            self.next_check = Some(self.next_check.map_or(retry, |next| next.min(retry)));
        }
        let queued = std::mem::take(&mut self.manual_queued);
        let asked = self.manual_check || queued;
        if queued {
            self.check_updates(true, now);
        }
        // The button waits for this.
        if asked { self.views() } else { Vec::new() }
    }

    /// One page request the router queued.
    pub fn request(&mut self, request: AddonRequest, now: Instant) -> Vec<Outbound> {
        // A notice answers one request about add-ons; the next one clears it.
        if !matches!(
            request,
            AddonRequest::Search { .. }
                | AddonRequest::SearchCatalog { .. }
                | AddonRequest::Artist { .. }
                | AddonRequest::Collection { .. }
                | AddonRequest::ArtistTracks { .. }
                | AddonRequest::Related { .. }
                | AddonRequest::Library { .. }
                | AddonRequest::Home { .. }
        ) {
            self.up_to_date.clear();
        }
        match request {
            AddonRequest::Search {
                query_id,
                source,
                query,
            } => self.search(query_id, &source, query, now),
            AddonRequest::SearchCatalog {
                query_id,
                source,
                query,
            } => self.search_catalog(query_id, &source, query, now),
            AddonRequest::Lookup {
                query_id,
                source,
                target,
            } => self.kept(query_id, &source, target, now),
            AddonRequest::Artist {
                query_id,
                source,
                target,
                shelf,
            } => self.artist(query_id, &source, target, shelf, now),
            AddonRequest::Collection {
                query_id,
                source,
                target,
                cover_only,
            } => self.collection(query_id, &source, target, cover_only, now),
            AddonRequest::ArtistTracks {
                query_id,
                source,
                target,
                cursor,
            } => self.artist_tracks(query_id, &source, target, cursor, now),
            AddonRequest::Library {
                query_id,
                source,
                list,
                cursor,
            } => self.library(query_id, &source, list, cursor, now),
            AddonRequest::Home {
                query_id,
                source,
                shelf,
            } => self.home(query_id, &source, shelf, now),
            AddonRequest::Related {
                query_id,
                source,
                target,
            } => self.related(query_id, &source, target, now),
            AddonRequest::SetEnabled { id, enabled } => self.set_enabled(&id, enabled, now),
            AddonRequest::Install { id } => self.install(&id),
            AddonRequest::Uninstall { id } => self.uninstall(&id, now),
            AddonRequest::CheckUpdates => {
                let mut out = self.refresh();
                self.check_updates(true, now);
                out.extend(self.views());
                out
            }
            AddonRequest::Refresh => {
                let mut out = self.refresh();
                let stale = |at| now.saturating_duration_since(at) >= SETTINGS_CHECKS_AFTER;
                if self.auto_checks && self.checked_at.is_none_or(stale) {
                    self.check_updates(false, now);
                }
                out.extend(self.views());
                out
            }
            AddonRequest::Account { id, sign_in } => self.account(&id, sign_in, now),
            AddonRequest::OpenSignIn { id, auto } => {
                let running = self.slots.get(&id).and_then(|slot| slot.running.as_ref());
                let account = running.and_then(|running| running.account.as_ref());
                let url = account.and_then(|account| account.view.url.clone());
                if account.is_some_and(Account::wants_window) {
                    self.window_raise |= !auto;
                } else if !auto {
                    self.open_link = url;
                } else if id == LASTFM_ADDON
                    && running.is_some_and(|running| running.verified)
                    && url.as_deref().is_some_and(is_lastfm_sign_in)
                {
                    // Without a click only for the signed release, and only Last.fm's own page (docs/addons.md).
                    self.open_link = url;
                }
                Vec::new()
            }
        }
    }

    /// Whether add-on `id` is running the executable that Banana installed from a signed official release. This is the
    /// proof that a feature reserved for an official add-on, such as handing it a sign-in session, may use. The add-on's
    /// id is not: any folder copied in by hand can claim an official id.
    pub fn is_verified(&self, id: &str) -> bool {
        self.slots
            .get(id)
            .and_then(|slot| slot.running.as_ref())
            .is_some_and(|running| running.verified)
    }

    /// Looks up the song `target` of `source` for Listen together, through the listener's own add-on: a Spotify track
    /// reference or a SoundCloud link. Only an add-on that resolves links is asked, one song at a time, and the answer
    /// comes from [Addons::take_looked] under `lookup`. A SoundCloud song plays in Banana's own SoundCloud player, so its
    /// add-on needs no `play`; a song of an add-on without `play` is left out on the way, and is then not here.
    pub fn look_up(&mut self, lookup: u32, source: &str, target: String, now: Instant) {
        let running = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Resolve)
            })
        });
        let Some(running) = running else {
            self.looked.push((lookup, Looked::NoService));
            return;
        };
        // After a slow-down nothing is asked until it is over, whichever read got it.
        if running.is_limited(now) {
            self.looked.push((lookup, Looked::Limited));
            return;
        }
        // A lookup has a place of its own: searches and Home's pages never hold it up. One is out at a time.
        let busy = running.looking_up();
        let message = |id| HostMessage::Resolve { id, url: target };
        if busy || !running.send(Request::Lookup(lookup), message, now) {
            self.looked.push((lookup, Looked::Failed));
        }
    }

    /// Searches `source` for a song another listener plays from another service, for Listen together: `term` is its
    /// "artist title". Only an add-on of that source that searches is asked, as a lookup is, one at a time and never while
    /// the service's slow-down lasts. The answer comes from [Addons::take_looked] under `lookup` as the songs found, for
    /// Listen to pick the same recording from.
    pub fn find(&mut self, lookup: u32, source: &str, term: String, now: Instant) {
        let running = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Search)
            })
        });
        let Some(running) = running else {
            self.looked.push((lookup, Looked::NoService));
            return;
        };
        if running.is_limited(now) {
            self.looked.push((lookup, Looked::Limited));
            return;
        }
        let busy = running.looking_up();
        let message = |id| HostMessage::Search { id, query: term };
        if busy || !running.send(Request::Find(lookup), message, now) {
            self.looked.push((lookup, Looked::Failed));
        }
    }

    /// Looks up one song of `source` for the page: a song recently played on an earlier day that the listener pressed,
    /// which no add-on named since Banana started. It goes as a Listen together lookup does, to an add-on that resolves
    /// links, never while the service's slow-down lasts, and only when no other lookup is out. The answer is a
    /// `providerLookup`; the song in it may play.
    fn kept(&mut self, query_id: u32, source: &str, target: String, now: Instant) -> Vec<Outbound> {
        // An add-on of the source that is on but not ready yet (its hello can take a few seconds) is not "off".
        let starting = self.slots.values().any(|slot| {
            slot.running
                .as_ref()
                .is_some_and(|running| running.source == source && !running.ready())
        });
        let running = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Resolve)
            })
        });
        let Some(running) = running else {
            let why = if starting {
                BrowseProblem::TimedOut
            } else {
                BrowseProblem::Off
            };
            return vec![failed_lookup(source, query_id, why)];
        };
        if running.is_limited(now) {
            return vec![failed_lookup(source, query_id, BrowseProblem::RateLimited)];
        }
        let message = |id| HostMessage::Resolve { id, url: target };
        if running.looking_up() || !running.send(Request::Kept(query_id), message, now) {
            return vec![failed_lookup(source, query_id, BrowseProblem::TimedOut)];
        }
        Vec::new()
    }

    /// The songs [Addons::look_up] found, or why not, in the order they came.
    pub fn take_looked(&mut self) -> Vec<(u32, Looked)> {
        std::mem::take(&mut self.looked)
    }

    /// The ISRCs of the tracks add-ons named since the last call, each by the song Banana knows it as.
    pub fn take_isrcs(&mut self) -> Vec<(TrackIdentity, String)> {
        std::mem::take(&mut self.isrcs)
    }

    /// The sign-in link to open in the user's browser, once, after they asked for it.
    pub fn take_sign_in_link(&mut self) -> Option<String> {
        self.open_link.take()
    }

    /// What the shell should do with the sign-in window now, if anything. Ask after every request, add-on event and
    /// tick: the window opens when an add-on starts a window sign-in, and closes when that sign-in ends any other way
    /// than through the window (Cancel, the time limit, the add-on stopping or being removed). While a Close is on its
    /// way to the shell nothing new is sent: a new window opens only after [`Self::sign_in_window_cleared`], so each
    /// acknowledgement belongs to the one window that was open.
    pub fn take_sign_in_window(&mut self) -> Option<SignInWindowCommand> {
        if self.window_closing {
            return None;
        }
        let wanted = self.slots.iter().find_map(|(id, slot)| {
            slot.running
                .as_ref()
                .and_then(|running| running.account.as_ref())
                .filter(|account| account.wants_window())
                .map(|_| id.clone())
        });
        let raise = std::mem::take(&mut self.window_raise);
        match (wanted, &self.window_shown) {
            (Some(id), None) => {
                self.window_shown = Some(id.clone());
                Some(SignInWindowCommand::Open(id))
            }
            (Some(_), Some(_)) if raise => Some(SignInWindowCommand::Raise),
            (None, Some(_)) => {
                self.window_shown = None;
                self.window_closing = true;
                Some(SignInWindowCommand::Close)
            }
            _ => None,
        }
    }

    /// The sign-in window of add-on `id` captured a session. It goes to the add-on in an `accountToken`, and is kept
    /// once the add-on says it signed in with it. Ignored unless that add-on's window sign-in is still waiting.
    pub fn sign_in_token(&mut self, id: &str, token: AccountToken, now: Instant) -> Vec<Outbound> {
        let mut out = self.hand_over_token(id, token, now);
        out.extend(self.finish_uninstall_after_window(now));
        out
    }

    fn hand_over_token(&mut self, id: &str, token: AccountToken, now: Instant) -> Vec<Outbound> {
        if self.window_shown.as_deref() == Some(id) {
            // The shell closed the window itself.
            self.window_shown = None;
        }
        let Some(running) = self
            .slots
            .get_mut(id)
            .and_then(|s| s.running.as_mut())
            .filter(|running| running.verified && running.sign_in_window)
        else {
            return Vec::new();
        };
        let Some(account) = running.account.as_mut().filter(|a| a.wants_window()) else {
            return Vec::new();
        };
        if !is_account_token(token.expose()) {
            account.signed_out(Some(SIGN_IN_FAILED));
            return self.views();
        }
        // The page shows the sign-in as still going while the add-on checks the session.
        account.view.window = false;
        account.token = Some(token.clone());
        running.send_token(token, false, now);
        self.views()
    }

    /// The sign-in window of add-on `id` closed without a session: the user closed it (`failed` false) or it could not
    /// open (`failed` true). The sign-in ends; the add-on had nothing waiting, so it is not asked anything.
    pub fn sign_in_window_closed(&mut self, id: &str, failed: bool, now: Instant) -> Vec<Outbound> {
        if self.window_shown.as_deref() == Some(id) {
            self.window_shown = None;
        }
        let mut out = if self.end_window_sign_in(id, failed.then_some(SIGN_IN_FAILED)) {
            self.views()
        } else {
            Vec::new()
        };
        out.extend(self.finish_uninstall_after_window(now));
        out
    }

    /// The shell closed the sign-in window after [`SignInWindowCommand::Close`] and cleared its profile folder, or
    /// tried to. An Uninstall that waited for the window goes on now, and deletes the kept session and the profile
    /// folder like any other.
    pub fn sign_in_window_cleared(&mut self, now: Instant) -> Vec<Outbound> {
        self.window_closing = false;
        self.finish_uninstall_after_window(now)
    }

    fn finish_uninstall_after_window(&mut self, now: Instant) -> Vec<Outbound> {
        match self.uninstall_after_window.take() {
            Some(id) => self.uninstall(&id, now),
            None => Vec::new(),
        }
    }

    /// Ends add-on `id`'s waiting window sign-in, showing `problem`. False when none was waiting.
    fn end_window_sign_in(&mut self, id: &str, problem: Option<&'static str>) -> bool {
        let Some(account) = self
            .slots
            .get_mut(id)
            .and_then(|s| s.running.as_mut())
            .and_then(|running| running.account.as_mut())
            .filter(|account| account.wants_window())
        else {
            return false;
        };
        account.epoch = account.epoch.wrapping_add(1);
        account.signed_out(problem);
        true
    }

    /// The waiting sign-in address and code when Banana's own sign-in window should show it. Only the signed release of
    /// the official Spotify add-on uses this window. Every other add-on, a folder copied in by hand with the official id
    /// included, keeps the browser link flow, so Banana never opens a Spotify page with a code from unknown files.
    pub fn sign_in_window(&self) -> Option<(String, Option<String>)> {
        let account = self
            .slots
            .get(SPOTIFY_ADDON)?
            .running
            .as_ref()
            .filter(|running| running.verified)?
            .account
            .as_ref()?;
        if account.view.state != AccountState::SigningIn {
            return None;
        }
        Some((account.view.url.clone()?, account.view.code.clone()))
    }

    /// The Spotify sign-in window was closed by the user: cancels a still waiting Spotify sign-in, exactly like the
    /// page's Cancel. A sign-in that already finished is left signed in.
    pub fn cancel_sign_in_window(&mut self, now: Instant) -> Vec<Outbound> {
        if self.sign_in_window().is_none() {
            return Vec::new();
        }
        self.request(
            AddonRequest::Account {
                id: SPOTIFY_ADDON.to_owned(),
                sign_in: false,
            },
            now,
        )
    }

    /// The user's sign-in or sign-out. Signing out while a sign-in waits cancels it.
    fn account(&mut self, id: &str, sign_in: bool, now: Instant) -> Vec<Outbound> {
        let Some(running) = self.slots.get_mut(id).and_then(|s| s.running.as_mut()) else {
            return self.views();
        };
        let asking = running.asking_account();
        let Some(account) = &mut running.account else {
            return self.views();
        };
        let action = if sign_in {
            if asking || account.view.state != AccountState::SignedOut {
                return self.views();
            }
            // What the user chose replaces a planned try of the kept session, also when the session cannot be deleted.
            account.retry_at = None;
            // A new sign-in replaces a former session even if the new attempt is cancelled.
            if account.window_ok
                && self
                    .sessions
                    .as_mut()
                    .is_some_and(|sessions| !matches!(sessions.read(), Ok(None)))
                && self.forget_session().is_err()
            {
                self.set_problem(id, SIGN_OUT_FAILED);
                return self.views();
            }
            AccountAction::SignIn
        } else {
            if !account.window_ok
                && account.wait.is_none()
                && account.view.state != AccountState::SignedIn
            {
                return self.views();
            }
            account.retry_at = None;
            // The shell clears an open window. Otherwise forget any saved session before asking the add-on to sign out.
            if account.window_ok && !account.wants_window() && self.forget_session().is_err() {
                self.set_problem(id, SIGN_OUT_FAILED);
                return self.views();
            }
            if id == SPOTIFY_ADDON {
                self.spotify_news.push(SpotifyNews::SignedOut);
            }
            AccountAction::SignOut
        };
        if let Some(running) = self.slots.get_mut(id).and_then(|s| s.running.as_mut()) {
            if action == AccountAction::SignOut
                && let Some(account) = running.account.as_mut().filter(|a| a.wait.is_some())
            {
                account.signed_out(None);
            }
            running.ask_account(action, now);
        }
        self.views()
    }

    /// Deletes the kept web session and the sign-in window's browsing data. Nothing to do without a store.
    fn forget_session(&mut self) -> io::Result<()> {
        self.sessions
            .as_mut()
            .map_or(Ok(()), |sessions| sessions.forget())
    }

    fn set_problem(&mut self, id: &str, problem: &'static str) {
        if let Some(account) = self
            .slots
            .get_mut(id)
            .and_then(|s| s.running.as_mut())
            .and_then(|running| running.account.as_mut())
        {
            account.view.problem = Some(problem);
        }
    }

    /// Something an add-on's reader thread saw. Events of a run that was stopped since are dropped.
    pub fn event(&mut self, event: AddonEvent, now: Instant) -> Vec<Outbound> {
        let AddonEvent { id, run, kind } = event;
        match kind {
            EventKind::Installed(result) => self.installed(&id, result, now),
            EventKind::Stopped => self.stopped(&id, now),
            EventKind::Checked(result) => self.checked(&id, result),
            EventKind::CheckDone => self.check_done(now),
            EventKind::Cover(arrived) => {
                let covers = self.covers.as_ref();
                covers
                    .and_then(|covers| covers.arrived(arrived))
                    .into_iter()
                    .collect()
            }
            kind => self.running_event(id, run, kind, now),
        }
    }

    /// Something a running add-on's reader thread saw.
    fn running_event(
        &mut self,
        id: String,
        run: u64,
        kind: EventKind,
        now: Instant,
    ) -> Vec<Outbound> {
        let Some(running) = self
            .slots
            .get_mut(&id)
            .and_then(|slot| slot.running.as_mut())
            .filter(|running| running.run == run)
        else {
            return Vec::new();
        };
        let message = match kind {
            EventKind::Message(message) => *message,
            EventKind::Broken | EventKind::Ended => {
                let problem = if running.ready() {
                    STOPPED
                } else {
                    DID_NOT_START
                };
                return if matches!(kind, EventKind::Ended) {
                    self.ended(&id, problem, now)
                } else {
                    self.stop_failed(&id, problem, now)
                };
            }
            // Handled in `event`.
            EventKind::Installed(_)
            | EventKind::Stopped
            | EventKind::Checked(_)
            | EventKind::CheckDone
            | EventKind::Cover(_) => return Vec::new(),
        };
        match message {
            AddonMessage::Hello {
                protocol,
                capabilities,
                ..
            } => {
                let fits = protocol == PROTOCOL
                    && capabilities.iter().all(|cap| running.allowed.contains(cap));
                if running.ready() {
                    return self.stop_failed(&id, STOPPED, now);
                }
                if !fits {
                    return self.stop_failed(&id, DID_NOT_START, now);
                }
                running.hello_by = None;
                running.capabilities = capabilities;
                if running.capabilities.contains(&Capability::Account) {
                    running.account = Some(Account {
                        window_ok: running.sign_in_window,
                        ..Account::default()
                    });
                    running.ask_account(AccountAction::Status, now);
                }
                self.views()
            }
            _ if !running.ready() => self.stop_failed(&id, DID_NOT_START, now),
            AddonMessage::SignedOut {} => {
                let listens = running.capabilities.contains(&Capability::Listen);
                match running.account.as_mut().filter(|_| listens) {
                    Some(account) => {
                        let before = (account.view.state, account.view.problem);
                        account.signed_out(Some(RECONNECT));
                        // Said again while already signed out: the page's list stays as it is.
                        if before == (account.view.state, account.view.problem) {
                            Vec::new()
                        } else {
                            self.views()
                        }
                    }
                    None => self.stop_failed(&id, STOPPED, now),
                }
            }
            AddonMessage::Results {
                id: request,
                tracks,
            } => self.answer(&id, request, Reply::Tracks(&tracks), now),
            AddonMessage::Catalog {
                id: request,
                artists,
                collections,
            } => self.answer(
                &id,
                request,
                Reply::Catalog {
                    artists: &artists,
                    collections: &collections,
                },
                now,
            ),
            AddonMessage::Artist {
                id: request,
                artist,
                tracks,
                collections,
            } => self.answer(
                &id,
                request,
                Reply::Artist {
                    artist: &artist,
                    tracks: &tracks,
                    collections: &collections,
                },
                now,
            ),
            AddonMessage::Collection {
                id: request,
                collection,
                tracks,
            } => self.answer(
                &id,
                request,
                Reply::Collection {
                    collection: &collection,
                    tracks: &tracks,
                },
                now,
            ),
            AddonMessage::ArtistTracks {
                id: request,
                tracks,
                next,
                incomplete,
            } => self.answer(
                &id,
                request,
                Reply::ArtistTracks {
                    tracks: &tracks,
                    next,
                    incomplete,
                },
                now,
            ),
            AddonMessage::Library {
                id: request,
                tracks,
                collections,
                artists,
                next,
                incomplete,
            } => self.answer(
                &id,
                request,
                Reply::Library {
                    tracks: &tracks,
                    collections: &collections,
                    artists: &artists,
                    next,
                    incomplete,
                },
                now,
            ),
            AddonMessage::Home {
                id: request,
                tracks,
                rows,
            } => self.answer(
                &id,
                request,
                Reply::Home {
                    tracks: &tracks,
                    rows: &rows,
                },
                now,
            ),
            AddonMessage::Error {
                id: request, code, ..
            } if self.play_error(&id, request) => {
                let settled = code == ErrorCode::SignedOut
                    && self
                        .slots
                        .get_mut(&id)
                        .and_then(|slot| slot.running.as_mut())
                        .is_some_and(|running| running.doubt_sign_in(now));
                if settled { self.views() } else { Vec::new() }
            }
            AddonMessage::Error {
                id: request, code, ..
            } => self.answer(&id, request, Reply::Error(code), now),
            AddonMessage::Playback {
                id: request,
                state,
                position_ms,
                duration_ms,
                reason,
            } => self.playback(&id, request, state, (position_ms, duration_ms), reason, now),
            AddonMessage::Account {
                id: request,
                signed_in,
                display,
                needs,
                auth_url,
                user_code,
                sign_in_window,
            } => {
                let reply = Reply::Account {
                    signed_in,
                    display: display.as_deref(),
                    needs,
                    link: auth_url.map(|url| (url, user_code)),
                    window: sign_in_window,
                };
                self.answer(&id, request, reply, now)
            }
        }
    }

    /// Fails requests and handshakes that ran out of time, and notices processes that ended.
    pub fn tick(&mut self, now: Instant) -> Vec<Outbound> {
        self.tick_play(now);
        if self.auto_checks && self.next_check.is_some_and(|at| now >= at) {
            self.check_updates(false, now);
        }
        let mut out = Vec::new();
        let mut changed = self.restart_due(now);
        let ids: Vec<String> = self.slots.keys().cloned().collect();
        for id in ids {
            let Some(running) = self.slots.get_mut(&id).and_then(|s| s.running.as_mut()) else {
                continue;
            };
            if running.hello_by.is_some_and(|by| now >= by) {
                out.extend(self.stop_failed(&id, DID_NOT_START, now));
                self.plan_restart(&id, now);
                continue;
            }
            if running.process.exited() {
                let problem = if running.ready() {
                    STOPPED
                } else {
                    DID_NOT_START
                };
                out.extend(self.ended(&id, problem, now));
                continue;
            }
            let late: Vec<u32> = running
                .pending
                .iter()
                .filter(|(_, pending)| now >= pending.until)
                .map(|(&request, _)| request)
                .collect();
            let before = running.account.as_ref().map(|account| account.view.clone());
            for request in late {
                let Some(pending) = running.pending.remove(&request) else {
                    continue;
                };
                match pending.request {
                    Request::Search(query_id) => {
                        let why = Some(BrowseProblem::TimedOut);
                        out.push(failed_search(&running.source, query_id, why));
                    }
                    Request::Catalog(query_id) => {
                        out.push(failed_catalog(&running.source, query_id));
                    }
                    Request::Artist(query_id) => {
                        let why = Some(BrowseProblem::TimedOut);
                        out.push(failed_artist(&running.source, query_id, why));
                    }
                    Request::Collection { query_id, .. } => {
                        let why = Some(BrowseProblem::TimedOut);
                        out.push(failed_collection(&running.source, query_id, why));
                    }
                    Request::ArtistTracks(query_id) => {
                        out.push(failed_artist_tracks(
                            &running.source,
                            query_id,
                            Some(BrowseProblem::TimedOut),
                        ));
                    }
                    Request::Related(query_id) => {
                        out.push(failed_related(&running.source, query_id));
                    }
                    Request::Lookup(lookup) | Request::Find(lookup) => {
                        self.looked.push((lookup, Looked::Failed));
                    }
                    Request::Kept(query_id) => {
                        out.push(failed_lookup(
                            &running.source,
                            query_id,
                            BrowseProblem::TimedOut,
                        ));
                    }
                    Request::Library { query_id, list, .. } => {
                        let why = Some(BrowseProblem::TimedOut);
                        out.push(failed_library(&running.source, query_id, list, why));
                    }
                    Request::Home {
                        query_id, shelf, ..
                    } => {
                        let why = Some(BrowseProblem::TimedOut);
                        out.push(failed_home(&running.source, query_id, shelf, why));
                    }
                    Request::Account { action, epoch } => {
                        changed |= running.take_doubt();
                        if let Some(account) = &mut running.account
                            && account.epoch == epoch
                        {
                            account.failed(action);
                            if flag_kept_session(&mut self.sessions, account, action) {
                                account.plan_restore(now);
                            }
                        }
                    }
                    Request::Token { epoch, restore } => {
                        if let Some(account) = &mut running.account
                            && account.epoch == epoch
                        {
                            account.token_failed(restore);
                            if restore {
                                account.plan_restore(now);
                            }
                            let problem = account.view.problem;
                            // The add-on may still finish the check and keep the session. Settings says signed out, so
                            // the add-on is told to drop it.
                            running.ask_account(AccountAction::SignOut, now);
                            if let Some(account) = &mut running.account {
                                account.view.problem = problem;
                            }
                        }
                    }
                }
                running.late.insert(request);
                if running.late.len() > MAX_LATE {
                    running.late.pop_first();
                }
            }
            out.extend(Self::send_waiting(running, now));
            out.extend(Self::send_waiting_catalog(running, now));
            if !running.asking_account() {
                changed |= running.ask_in_doubt(now);
            }
            let asking = running.asking_account();
            if let Some(account) = &mut running.account
                && let Some(wait) = account.wait
            {
                if now >= wait.give_up {
                    account.signed_out(Some(SIGN_IN_FAILED));
                    // Tells the add-on to drop its side of the sign-in.
                    running.ask_account(AccountAction::SignOut, now);
                    if let Some(account) = &mut running.account {
                        account.view.problem = Some(SIGN_IN_FAILED);
                    }
                } else if !wait.window && now >= wait.next_poll && !asking {
                    account.wait = Some(Wait {
                        next_poll: now + SIGN_IN_POLL,
                        ..wait
                    });
                    running.ask_account(AccountAction::Status, now);
                }
            }
            let asking = running.asking_account();
            if let Some(account) = &mut running.account
                && !asking
                && account.retry_at.is_some_and(|at| now >= at)
            {
                account.retry_at = None;
                if account.view.state == AccountState::SignedOut && account.wait.is_none() {
                    account.restored = false;
                    running.ask_account(AccountAction::Status, now);
                }
            }
            changed |= before != running.account.as_ref().map(|account| account.view.clone());
        }
        if changed {
            out.extend(self.views());
        }
        out
    }

    /// Asks every running add-on to end, waits up to [`SHUTDOWN_WAIT`] in all, then ends the ones still running.
    pub fn shutdown(&mut self) {
        let mut running: Vec<Running> = self
            .slots
            .values_mut()
            .filter_map(|slot| slot.running.take())
            .collect();
        for one in &mut running {
            let _ = one.writer.send(HostMessage::Shutdown);
        }
        let until = Instant::now() + SHUTDOWN_WAIT;
        // Dropping each writer closes the add-on's standard input once the shutdown frame is written.
        let mut processes: Vec<Box<dyn AddonProcess>> =
            running.into_iter().map(|one| one.process).collect();
        while Instant::now() < until {
            processes.retain_mut(|process| !process.exited());
            if processes.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        for process in &mut processes {
            process.kill();
        }
        // An uninstall that waited for its process is finished, or the add-on would be back at the next start.
        for (id, mut stopping) in std::mem::take(&mut self.stopping) {
            if let Some(thread) = stopping.thread.take() {
                let _ = thread.join();
            }
            if matches!(stopping.after, After::Uninstall) {
                self.delete(&id);
            }
        }
    }

    /// Reads the add-on folders again. An add-on whose folder is gone is stopped and forgotten, and its sandbox with the
    /// data in it is removed. Returns a save failure, if any.
    fn refresh(&mut self) -> Vec<Outbound> {
        let out = self.read_folders();
        self.find_unsigned();
        out
    }

    /// [`Addons::refresh`] without [`Addons::find_unsigned`].
    fn read_folders(&mut self) -> Vec<Outbound> {
        let found = discover(&self.dir);
        let gone: Vec<String> = self
            .slots
            .keys()
            .filter(|id| !found.iter().any(|f| &f.id == *id))
            .cloned()
            .collect();
        for id in gone {
            if let Some(mut slot) = self.slots.remove(&id)
                && let Some(running) = slot.running.take()
            {
                // Its sandbox is removed once the process is gone, when nothing in it is written any more.
                self.stop(&id, running, After::Nothing);
            }
        }
        // Only a folder that is really gone counts, not one past the limit or one that failed to read.
        let dir = self.dir.clone();
        let deleted = |id: &str| !found.iter().any(|f| f.id == id) && is_gone(&dir, id);
        if deleted(SIGN_IN_WINDOW_ADDON) {
            if !self.missing_session_cleaned && self.window_shown.is_none() && !self.window_closing
            {
                self.missing_session_cleaned = self.forget_session().is_ok();
            }
        } else {
            self.missing_session_cleaned = false;
        }
        let mut removed = self.enabled.remove_deleted(deleted);
        for id in &removed.sandboxes {
            // One that cannot be removed now, such as while a file in it is open, is tried again at the next read.
            if !self.stopping.contains_key(id) && self.launcher.remove_sandbox(id).is_ok() {
                self.enabled.sandbox_removed(id);
                removed.changed = true;
            }
        }
        let out = if removed.changed {
            self.save()
        } else {
            Vec::new()
        };
        for one in &found {
            let pinned = self.enabled.pinned(&one.id).is_some();
            let slot = self.slots.entry(one.id.clone()).or_default();
            if slot.running.is_some() {
                continue;
            }
            match &one.manifest {
                Err(problem) => {
                    slot.state = SlotState {
                        state: Some(AddonState::Invalid),
                        problem: Some(problem.code()),
                    };
                }
                Ok(_) if !pinned => slot.state = SlotState::OFF,
                // Turned on but not running: keep why (failed, changed, another add-on has the source).
                Ok(_) => {}
            }
        }
        self.found = found;
        out
    }

    /// Finds the add-ons with an official id whose files are not the signed release. Reads every file of the ones that
    /// don't run.
    fn find_unsigned(&mut self) {
        self.unsigned = self
            .found
            .iter()
            .filter(|one| official(&one.id).is_some())
            .filter(|one| {
                match self
                    .slots
                    .get(&one.id)
                    .and_then(|slot| slot.running.as_ref())
                {
                    Some(running) => !running.verified,
                    None => !self.enabled.from_release(one),
                }
            })
            .map(|one| one.id.clone())
            .collect();
    }

    fn save(&mut self) -> Vec<Outbound> {
        match self.store.write_atomic(&self.enabled.to_bytes()) {
            Ok(()) => Vec::new(),
            // The choice still holds for this run; the page says once that it could not be kept.
            Err(_) => vec![Outbound::SettingsSaveFailed],
        }
    }

    fn views(&mut self) -> Vec<Outbound> {
        let installing = |id: &str| self.installing.iter().any(|one| one == id);
        let mut addons: Vec<_> = self
            .found
            .iter()
            .map(|one| {
                let slot = self.slots.get(&one.id);
                let (state, problem) = match slot {
                    _ if installing(&one.id) => (AddonState::Installing, None),
                    Some(Slot {
                        running: Some(running),
                        ..
                    }) => (
                        if running.ready() {
                            AddonState::On
                        } else {
                            AddonState::Starting
                        },
                        None,
                    ),
                    Some(slot) => (
                        slot.state.state.unwrap_or(AddonState::Off),
                        slot.state.problem,
                    ),
                    None => (AddonState::Off, None),
                };
                // A failed update leaves the installed add-on as it was, with the reason on it.
                let problem = problem
                    .or_else(|| self.install_problems.get(&one.id).copied())
                    .or_else(|| self.check_problems.get(&one.id).copied());
                let enabled = self.enabled.pinned(&one.id).is_some();
                let mut addon = view(one, enabled, state, problem);
                addon.notice = self.up_to_date.contains(&one.id).then_some(UP_TO_DATE);
                addon.update = self.updates.contains(&one.id) && state != AddonState::Installing;
                // An official id on files that are not the signed release, running or not. The page says so and offers
                // Reinstall.
                addon.unverified = addon.official
                    && state != AddonState::Installing
                    && match slot.and_then(|slot| slot.running.as_ref()) {
                        Some(running) => !running.verified,
                        None => self.unsigned.contains(&one.id),
                    };
                // A running add-on shows what it said in its `hello`, not what its manifest allows. The manifest is only
                // the most it may say, and an add-on can offer less (the official SoundCloud add-on leaves out
                // `account` unless Banana offers its sign-in window). Showing the manifest's list made the page wait for an
                // account that never came. Before the hello, and while it is off, the page gets no account.
                if state == AddonState::On
                    && let Some(running) = slot.and_then(|slot| slot.running.as_ref())
                {
                    addon.capabilities.clone_from(&running.capabilities);
                    addon.account = running.account.as_ref().map(|account| account.view.clone());
                }
                addon
            })
            .collect();
        addons.extend(
            CATALOG
                .iter()
                .filter(|listed| !self.found.iter().any(|one| one.id == listed.id))
                .map(|listed| {
                    let state = if installing(listed.id) {
                        AddonState::Installing
                    } else {
                        AddonState::Available
                    };
                    let problem = self.install_problems.get(listed.id).copied();
                    catalog_view(listed, state, problem)
                }),
        );
        vec![Outbound::Addons {
            addons,
            can_check_updates: self.installer.is_some()
                && self.found.iter().any(|one| official(&one.id).is_some()),
            checking_updates: self.manual_queued || (self.checking && self.manual_check),
        }]
    }

    /// Queues the install, or update, of official add-on `id`. The click is also the user's yes to running it: a new
    /// install ends on, and so does an update of one that was on, once every check has passed. An update of one that was
    /// off, or one that changed by itself, stays as it is.
    fn install(&mut self, id: &str) -> Vec<Outbound> {
        let mut out = self.refresh();
        if official(id).is_some() && !self.is_busy(id) {
            self.install_problems.remove(id);
            self.check_problems.remove(id);
            let installed = self.found.iter().any(|one| one.id == id);
            if !installed && id == SIGN_IN_WINDOW_ADDON {
                self.new_soundcloud = true;
            }
            if !installed || self.enabled.pinned(id).is_some() {
                self.start_on.insert(id.to_owned());
            } else {
                self.start_on.remove(id);
            }
            self.installing.push_back(id.to_owned());
            if self.installing.len() == 1 {
                self.fetch_next();
            }
        }
        out.extend(self.views());
        out
    }

    /// Starts the thread for the first queued install. One that cannot start is answered at once and the next is tried.
    fn fetch_next(&mut self) {
        while let Some(id) = self.installing.front().cloned() {
            let started = match (official(&id), self.installer.clone()) {
                (Some(listed), Some(installer)) => {
                    let (dir, sink, id) = (self.dir.clone(), Arc::clone(&self.sink), id.clone());
                    thread::Builder::new()
                        .name("banana-addon-install".into())
                        .spawn(move || {
                            let result = installer.prepare(listed, &dir);
                            // The core thread is gone when this fails; the next start removes the staging folder.
                            sink(AddonEvent {
                                id,
                                run: 0,
                                kind: EventKind::Installed(result),
                            });
                        })
                        .is_ok()
                }
                _ => false,
            };
            if started {
                return;
            }
            self.start_on.remove(&id);
            self.install_problems.insert(id, Failure::Download.code());
            self.installing.pop_front();
        }
    }

    /// The install thread is done: moves a new folder into place and starts the next install. The folder passed every
    /// check by now (the signature, each file's size and hash, the manifest), so when the click that asked for it was
    /// also the user's yes to running it ([`Addons::install`]), the add-on is turned on for the program that was just
    /// installed. Otherwise it stays off, or, when an update replaced one that is on without that yes, shows `changed`.
    fn installed(
        &mut self,
        id: &str,
        result: Result<Prepared, Failure>,
        now: Instant,
    ) -> Vec<Outbound> {
        if self.installing.front().is_none_or(|front| front != id) {
            return Vec::new();
        }
        let result = match result {
            // The files change only once nothing runs from them. `stopped` comes back here.
            Ok(staged @ Prepared::Staged { .. }) => {
                if let Some(stopping) = self.stopping.get_mut(id) {
                    stopping.after = After::Install(staged);
                    return Vec::new();
                }
                match self.take_running(id) {
                    Some((running, out)) => {
                        self.stop(id, running, After::Install(staged));
                        return out;
                    }
                    None => Ok(staged),
                }
            }
            other => other,
        };
        // Forgets a deleted folder's old choice first, so a fresh copy can never start on it.
        let mut out = self.refresh();
        let turn_on = self.start_on.remove(id);
        match result {
            Err(failure) => {
                self.install_problems.insert(id.to_owned(), failure.code());
            }
            Ok(Prepared::UpToDate { signed }) => {
                self.updates.remove(id);
                self.up_to_date.insert(id.to_owned());
                // The folder was just found to be exactly the signed release, so it gets the record an install would
                // have made. That is how an add-on installed before Banana kept it becomes verified.
                if let Some(release) = signed {
                    self.enabled.mark_verified(id, release);
                    self.unsigned.remove(id);
                    out.extend(self.save());
                    // A process that started without the record starts again as the signed release.
                    let stale = self.enabled.is_verified(id, &self.dir.join(id))
                        && self
                            .slots
                            .get(id)
                            .and_then(|slot| slot.running.as_ref())
                            .is_some_and(|running| !running.verified);
                    if stale && let Some((running, failed)) = self.take_running(id) {
                        out.extend(failed);
                        self.slots.entry(id.to_owned()).or_default().state = SlotState::OFF;
                        self.stop(id, running, After::Nothing);
                    }
                }
            }
            // `refresh` just tried again to remove it. Installed over it, the new copy would get the old one's data, and
            // with its folder back the sandbox would no longer count as one to remove.
            Ok(Prepared::Staged { folder: staged, .. }) if self.has_old_sandbox(id) => {
                let _ = fs::remove_dir_all(&staged);
                self.install_problems
                    .insert(id.to_owned(), OLD_DATA_NOT_REMOVED);
            }
            Ok(Prepared::Staged {
                folder: staged,
                release,
            }) => {
                // An update is new code even when the executable is the same, so an add-on that is on waits for the
                // user again. That is saved before the files move, so a crash in between cannot start them unasked.
                let before = self.enabled.clone();
                let mut saved = true;
                if self.enabled.require_agreement(id) {
                    let failed = self.save();
                    saved = failed.is_empty();
                    out.extend(failed);
                }
                let swapped = saved && install::swap_in(&self.dir, id, &staged).is_ok();
                if !swapped {
                    let _ = fs::remove_dir_all(&staged);
                    self.install_problems
                        .insert(id.to_owned(), Failure::Download.code());
                    if self.enabled != before {
                        self.enabled = before;
                        out.extend(self.save());
                    }
                }
                // Checked again from the start, whatever it was before.
                self.slots.entry(id.to_owned()).or_default().state = SlotState::OFF;
                out.extend(self.refresh());
                if swapped {
                    if self.is_spotify(id)
                        && let Some(data_dir) = self.dir.parent()
                    {
                        cancel_removal(data_dir);
                    }
                    self.updates.remove(id);
                    // A first install turns SoundCloud on Home on only when that release has Home. An older one leaves
                    // it off, so a later update that brings Home shows Show SoundCloud on Home instead (PRIVACY.md).
                    if id == SIGN_IN_WINDOW_ADDON
                        && std::mem::take(&mut self.new_soundcloud)
                        && self.found.iter().any(|one| {
                            one.id == id
                                && one.manifest.as_ref().is_ok_and(|manifest| {
                                    manifest.provider.capabilities.contains(&Capability::Home)
                                })
                        })
                    {
                        self.soundcloud_change = Some(true);
                    }
                    // Recorded only here, after the release passed every check and its files are in place, and for
                    // what the signed list vouched for. It is what makes the add-on count as official.
                    let signed = release.executable.clone();
                    self.enabled.mark_verified(id, release);
                    self.unsigned.remove(id);
                    if turn_on {
                        self.pin_installed(id, &signed);
                    }
                    out.extend(self.save());
                }
            }
        }
        self.installing.pop_front();
        self.fetch_next();
        self.start_ready(now);
        out.extend(self.views());
        out
    }

    /// Whether the folder of add-on `id` is gone and its sandbox is not.
    fn has_old_sandbox(&self, id: &str) -> bool {
        self.enabled.has_sandbox(id) && is_gone(&self.dir, id)
    }

    /// Turns on the add-on that was just installed, if the executable now in its folder is still the `signed` one. The
    /// caller saves, and `start_ready` starts it.
    fn pin_installed(&mut self, id: &str, signed: &str) {
        let hashed = self
            .found
            .iter()
            .find(|one| one.id == id)
            .and_then(|found| {
                let manifest = found.manifest.as_ref().ok()?;
                let exe = executable_path(&found.folder, manifest).ok()?;
                hash_file(&exe).ok()
            });
        if let Some(hash) = hashed.filter(|hash| hash == signed) {
            self.enabled.turn_on(id, hash);
        }
    }

    /// Whether SoundCloud was installed for the first time or uninstalled since the last call. The preferences that
    /// follow from it are the core thread's.
    pub fn take_soundcloud_change(&mut self) -> Option<bool> {
        self.soundcloud_change.take()
    }

    /// Removes an installed add-on: its process, its saved choice, its folder and its sandbox with the data in it.
    fn uninstall(&mut self, id: &str, now: Instant) -> Vec<Outbound> {
        let mut out = self.refresh();
        let installed = self.found.iter().any(|one| one.id == id);
        if installed && !self.is_busy(id) {
            // An open or still closing sign-in window uses its profile folder. Its sign-in is cancelled, the shell
            // closes it and clears the folder, and the uninstall goes on from `sign_in_window_cleared` with the checks
            // below. A repeated Uninstall meanwhile keeps waiting.
            let window_busy = self.window_shown.as_deref() == Some(id)
                || self.window_closing
                || self.uninstall_after_window.is_some();
            if id == SIGN_IN_WINDOW_ADDON && window_busy {
                self.end_window_sign_in(id, None);
                self.uninstall_after_window = Some(id.to_owned());
                out.extend(self.views());
                return out;
            }
            // The session Banana kept for it and the window's profile folder go first. When they cannot be deleted the
            // add-on stays installed and running, so no session outlives it; the user can try again.
            if id == SIGN_IN_WINDOW_ADDON && self.forget_session().is_err() {
                self.install_problems
                    .insert(id.to_owned(), SESSION_NOT_REMOVED);
                out.extend(self.views());
                return out;
            }
            if id == SIGN_IN_WINDOW_ADDON {
                self.missing_session_cleaned = true;
            }
            self.install_problems.remove(id);
            self.check_problems.remove(id);
            self.updates.remove(id);
            // The release record goes with the folder, in `refresh`, so a copy put there later starts with no claim to be
            // official. A folder that cannot be moved keeps it, and stays the add-on Banana installed.
            if self.enabled.turn_off(id) {
                out.extend(self.save());
            }
            self.slots.entry(id.to_owned()).or_default().state = SlotState::OFF;
            // Just turned off, and its process is still ending.
            if let Some(stopping) = self.stopping.get_mut(id) {
                stopping.after = After::Uninstall;
                return out;
            }
            match self.take_running(id) {
                Some((running, failed)) => {
                    out.extend(failed);
                    // The page hears of it once, when the add-on is gone.
                    self.stop(id, running, After::Uninstall);
                    return out;
                }
                None => out.extend(self.delete(id)),
            }
            self.start_ready(now);
        }
        out.extend(self.views());
        out
    }

    /// Deletes the folder of an add-on that does not run. One that cannot be moved stays listed, turned off, and its row
    /// says so. Once it is gone, `refresh` removes the sandbox.
    fn delete(&mut self, id: &str) -> Vec<Outbound> {
        let spotify = self.is_spotify(id);
        if let Err(error) = install::remove_folder(&self.dir, id)
            && error.kind() != io::ErrorKind::NotFound
        {
            self.install_problems.insert(id.to_owned(), NOT_REMOVED);
        }
        let out = self.refresh();
        if id == SIGN_IN_WINDOW_ADDON && !self.found.iter().any(|one| one.id == id) {
            self.soundcloud_change = Some(false);
        }
        // Soloist goes with the last Spotify add-on.
        let left = self.found.iter().any(|one| self.is_spotify(&one.id));
        if spotify && !left {
            if let Some(data_dir) = self.dir.parent() {
                ask_removal(data_dir);
            }
            self.spotify_news.push(SpotifyNews::Uninstalled);
        }
        out
    }

    /// Whether the installed add-on `id` serves Spotify.
    fn is_spotify(&self, id: &str) -> bool {
        self.found.iter().any(|one| {
            one.id == id
                && (id == SPOTIFY_ADDON
                    || one
                        .manifest
                        .as_ref()
                        .is_ok_and(|manifest| manifest.provider.source == SPOTIFY_SOURCE))
        })
    }

    /// Whether add-on `id` is being installed or removed, so nothing else may be done with it.
    fn is_busy(&self, id: &str) -> bool {
        self.installing.iter().any(|one| one == id)
            || self
                .stopping
                .get(id)
                .is_some_and(|one| !matches!(one.after, After::Nothing))
    }

    /// Takes add-on `id` out of its slot, with the answers to its open requests.
    fn take_running(&mut self, id: &str) -> Option<(Running, Vec<Outbound>)> {
        let mut running = self.slots.get_mut(id)?.running.take()?;
        let failed = fail_open(&mut running, &mut self.looked);
        Some((running, failed))
    }

    /// Ends `running` and goes on with `after` once its process is gone. The wait is on a thread of its own, because an
    /// add-on that does not end would hold up the core thread, and with it every playback control.
    fn stop(&mut self, id: &str, running: Running, after: After) {
        let (sink, ended) = (Arc::clone(&self.sink), id.to_owned());
        let thread = end(running, move || {
            // The core thread is gone when this fails, and `shutdown` has seen to the rest.
            sink(AddonEvent {
                id: ended,
                run: 0,
                kind: EventKind::Stopped,
            });
        });
        self.stopping
            .insert(id.to_owned(), Stopping { after, thread });
    }

    /// The process of add-on `id` has ended.
    fn stopped(&mut self, id: &str, now: Instant) -> Vec<Outbound> {
        let Some(stopping) = self.stopping.remove(id) else {
            return Vec::new();
        };
        let mut out = match stopping.after {
            After::Install(prepared) => return self.installed(id, Ok(prepared), now),
            After::Uninstall => self.delete(id),
            After::Nothing => self.refresh(),
        };
        self.start_ready(now);
        out.extend(self.views());
        out
    }

    /// Starts every add-on that is on and not running, except ones that need the user (changed, failed). One that waited
    /// because another add-on had its source is tried again.
    fn start_ready(&mut self, now: Instant) {
        let ids: Vec<String> = self
            .found
            .iter()
            .filter(|one| self.enabled.pinned(&one.id).is_some())
            .map(|one| one.id.clone())
            .collect();
        for id in ids {
            let slot = self.slots.entry(id.clone()).or_default();
            let waiting = slot.state.problem == Some(SOURCE_TAKEN);
            let fresh = matches!(slot.state.state, None | Some(AddonState::Off));
            if slot.running.is_none() && (fresh || waiting) {
                self.try_start(&id, None, now);
            }
        }
    }

    /// Starts add-on `id` if it may start. `hashed` is its executable when the caller just hashed it and pinned that
    /// hash, so it is not hashed a second time.
    fn try_start(&mut self, id: &str, hashed: Option<PathBuf>, now: Instant) {
        if self.stopping.contains_key(id) {
            return;
        }
        let Some(found) = self.found.iter().find(|one| one.id == id) else {
            return;
        };
        // Checked before the process exists, against every file in the folder: what it loads is then the signed release.
        let (check, verified) = match hashed {
            Some(exe) => (
                Check::Ready(exe),
                self.enabled.is_verified(id, &found.folder),
            ),
            None => self.enabled.check_start(found),
        };
        let state = match check {
            Check::Invalid(problem) => SlotState {
                state: Some(AddonState::Invalid),
                problem: Some(problem.code()),
            },
            Check::Off => SlotState::OFF,
            Check::Changed => SlotState {
                state: Some(AddonState::Changed),
                problem: None,
            },
            Check::Ready(exe) => {
                let Ok(manifest) = &found.manifest else {
                    return;
                };
                let source = manifest.provider.source.clone();
                let taken = self.slots.iter().any(|(other, slot)| {
                    other != id && slot.running.as_ref().is_some_and(|r| r.source == source)
                });
                if taken {
                    SlotState::failed(SOURCE_TAKEN)
                } else {
                    match self.launch(found.clone(), &exe, source, verified, now) {
                        Some(running) => {
                            let slot = self.slots.entry(id.to_owned()).or_default();
                            slot.running = Some(running);
                            slot.state = SlotState::default();
                            return;
                        }
                        None => SlotState::failed(DID_NOT_START),
                    }
                }
            }
        };
        self.slots.entry(id.to_owned()).or_default().state = state;
    }

    fn launch(
        &mut self,
        found: Discovered,
        exe: &Path,
        source: String,
        verified: bool,
        now: Instant,
    ) -> Option<Running> {
        let allowed = found
            .manifest
            .as_ref()
            .map(|manifest| manifest.provider.capabilities.clone())
            .unwrap_or_default();
        // The window, and the session it captures or keeps, are only for the signed official release: a folder copied in
        // by hand with the official id gets neither, so it never sees the user's SoundCloud session.
        let sign_in_window = verified
            && found
                .manifest
                .as_ref()
                .is_ok_and(|manifest| offers_sign_in_window(&found.id, &manifest.version));
        let Launched {
            stdin,
            stdout,
            stderr,
            mut process,
        } = self.launcher.launch(&found, exe).ok()?;
        self.next_run += 1;
        let run = self.next_run;
        let (writer, rx) = mpsc::channel::<HostMessage>();
        let sink = Arc::clone(&self.sink);
        let id = found.id;
        let threads = [
            thread::Builder::new()
                .name("banana-addon-in".into())
                .spawn(move || write_frames(stdin, &rx))
                .is_ok(),
            thread::Builder::new()
                .name("banana-addon-out".into())
                .spawn(move || read_frames(stdout, &id, run, &sink))
                .is_ok(),
            thread::Builder::new()
                .name("banana-addon-err".into())
                .spawn(move || drain(stderr))
                .is_ok(),
        ];
        let hello = HostMessage::Hello {
            protocol: PROTOCOL,
            banana: self.banana.clone(),
            sign_in_window,
        };
        if !threads.iter().all(|&ok| ok) || writer.send(hello).is_err() {
            process.kill();
            return None;
        }
        Some(Running {
            run,
            source,
            verified,
            allowed,
            capabilities: Vec::new(),
            writer,
            process,
            // Counted from here, after the process exists: checking its files and making its sandbox can take long on
            // a busy PC, and none of that is the add-on's time.
            hello_by: Some(Instant::now().max(now) + HELLO_TIMEOUT),
            next_id: 1,
            pending: BTreeMap::new(),
            late: BTreeSet::new(),
            waiting: None,
            waiting_catalog: None,
            account: None,
            sign_in_window,
            plays: BTreeSet::new(),
            events: (now, 0),
            hearing: None,
            limited_until: None,
        })
    }

    /// Stops an add-on whose process ended on its own and, if it had been running, plans to start it again.
    fn ended(&mut self, id: &str, problem: &'static str, now: Instant) -> Vec<Outbound> {
        let was_ready = self
            .slots
            .get(id)
            .and_then(|slot| slot.running.as_ref())
            .is_some_and(Running::ready);
        let out = self.stop_failed(id, problem, now);
        // One that ended before it answered `hello` is only tried again when it is itself a restart.
        if was_ready || self.slots.get(id).is_some_and(|slot| slot.restarts > 0) {
            self.plan_restart(id, now);
        }
        out
    }

    /// Plans the next new try of a stopped add-on, while any are left.
    fn plan_restart(&mut self, id: &str, now: Instant) {
        let Some(slot) = self.slots.get_mut(id) else {
            return;
        };
        if slot
            .restarted
            .is_some_and(|at| now.saturating_duration_since(at) >= RESTART_FORGET)
        {
            slot.restarts = 0;
        }
        slot.restart_at = RESTART_PAUSES.get(slot.restarts).map(|&pause| now + pause);
    }

    /// Starts the add-ons whose pause is over. True when one was tried.
    fn restart_due(&mut self, now: Instant) -> bool {
        let due: Vec<String> = self
            .slots
            .iter()
            .filter(|(_, slot)| slot.restart_at.is_some_and(|at| now >= at))
            .map(|(id, _)| id.clone())
            .collect();
        let mut tried = false;
        for id in due {
            // Its files may be about to change. An install that works starts it; after one that fails, the try is still due.
            if self.installing.contains(&id) {
                continue;
            }
            let wanted = self.enabled.pinned(&id).is_some();
            let Some(slot) = self.slots.get_mut(&id) else {
                continue;
            };
            slot.restart_at = None;
            if !wanted || slot.running.is_some() || slot.state.state != Some(AddonState::Failed) {
                continue;
            }
            slot.restarts += 1;
            slot.restarted = Some(now);
            // Checked like any start: a program file that changed meanwhile does not run.
            self.try_start(&id, None, now);
            // Windows can refuse a program for a moment, such as while a virus scanner holds it.
            let refused = self.slots.get(&id).is_some_and(|slot| {
                slot.running.is_none() && slot.state == SlotState::failed(DID_NOT_START)
            });
            if refused {
                self.plan_restart(&id, now);
            }
            tried = true;
        }
        tried
    }

    /// Stops a running add-on that broke, answers its open requests as failed, and starts one that waited for its source.
    fn stop_failed(&mut self, id: &str, problem: &'static str, now: Instant) -> Vec<Outbound> {
        let Some(slot) = self.slots.get_mut(id) else {
            return Vec::new();
        };
        let Some(mut running) = slot.running.take() else {
            return Vec::new();
        };
        slot.state = SlotState::failed(problem);
        running.process.kill();
        let mut out = fail_open(&mut running, &mut self.looked);
        self.start_ready(now);
        out.extend(self.views());
        out
    }

    fn set_enabled(&mut self, id: &str, on: bool, now: Instant) -> Vec<Outbound> {
        let mut out = self.refresh();
        let busy = self.is_busy(id);
        if !busy {
            self.install_problems.remove(id);
        }
        // Its files are about to change, so the switch waits until the install is done.
        let found = self.found.iter().find(|one| one.id == id && !busy).cloned();
        let Some(found) = found else {
            out.extend(self.views());
            return out;
        };
        // The user's own switch or Restart starts the count of tries again.
        if let Some(slot) = self.slots.get_mut(id) {
            slot.restarts = 0;
            slot.restart_at = None;
        }
        if on {
            let running = self
                .slots
                .get(id)
                .is_some_and(|slot| slot.running.is_some());
            let Ok(manifest) = &found.manifest else {
                out.extend(self.views());
                return out;
            };
            if running {
                out.extend(self.views());
                return out;
            }
            let hashed = executable_path(&found.folder, manifest)
                .ok()
                .and_then(|exe| hash_file(&exe).ok().map(|hash| (exe, hash)));
            let Some((exe, hash)) = hashed else {
                self.slots.entry(id.to_owned()).or_default().state = SlotState {
                    state: Some(AddonState::Invalid),
                    problem: Some(banana_addon::Problem::Executable.code()),
                };
                out.extend(self.views());
                return out;
            };
            self.enabled.turn_on(id, hash);
            out.extend(self.save());
            self.slots.entry(id.to_owned()).or_default().state = SlotState::OFF;
            self.try_start(id, Some(exe), now);
        } else {
            if self.enabled.turn_off(id) {
                out.extend(self.save());
            }
            let slot = self.slots.entry(id.to_owned()).or_default();
            slot.state = SlotState::OFF;
            if let Some((running, failed)) = self.take_running(id) {
                out.extend(failed);
                self.stop(id, running, After::Nothing);
            }
            self.start_ready(now);
        }
        out.extend(self.views());
        out
    }

    fn search(
        &mut self,
        query_id: u32,
        source: &str,
        query: String,
        now: Instant,
    ) -> Vec<Outbound> {
        if let Some(covers) = &self.covers {
            covers.expect(source, query_id);
        }
        let Some(running) = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Search)
            })
        }) else {
            return vec![failed_search(source, query_id, Some(BrowseProblem::Off))];
        };
        if running.can_search() {
            return Self::send_search(running, query_id, query, now);
        }
        // A search is out or the add-on is full: this search waits, and replaces (fails) an older one that was waiting.
        let replaced = running.waiting.replace((query_id, query));
        replaced
            .map(|(old, _)| failed_search(source, old, None))
            .into_iter()
            .collect()
    }

    fn search_catalog(
        &mut self,
        query_id: u32,
        source: &str,
        query: String,
        now: Instant,
    ) -> Vec<Outbound> {
        if let Some(covers) = &self.covers {
            covers.expect_catalog(source, query_id);
        }
        let Some(running) = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::CatalogSearch)
            })
        }) else {
            return vec![failed_catalog(source, query_id)];
        };
        // As in `search`: this one waits its turn, and replaces (fails) an older one that was waiting.
        let replaced = running.waiting_catalog.replace((query_id, query));
        let mut out: Vec<_> = replaced
            .map(|(old, _)| failed_catalog(source, old))
            .into_iter()
            .collect();
        out.extend(Self::send_waiting_catalog(running, now));
        out
    }

    fn artist(
        &mut self,
        query_id: u32,
        source: &str,
        target: String,
        shelf: bool,
        now: Instant,
    ) -> Vec<Outbound> {
        let Some(running) = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Browse)
            })
        }) else {
            return vec![failed_artist(source, query_id, Some(BrowseProblem::Off))];
        };
        let Some(target) = browse_ref(source, BrowseKind::Artist, &target) else {
            return vec![failed_artist(
                source,
                query_id,
                Some(BrowseProblem::NotFound),
            )];
        };
        // The service asked to slow down: a page Home asked for by itself is answered as the add-on would, without asking
        // it. One the listener opens, or Home's Try again, still goes: the add-on keeps the time the service gave.
        if shelf && running.is_limited(now) {
            let why = Some(BrowseProblem::RateLimited);
            return vec![failed_artist(source, query_id, why)];
        }
        if running.searches_out() >= MAX_IN_FLIGHT {
            return vec![failed_artist(source, query_id, None)];
        }
        let message = |id| HostMessage::Artist { id, target };
        if running.send(Request::Artist(query_id), message, now) {
            Vec::new()
        } else {
            vec![failed_artist(source, query_id, None)]
        }
    }

    fn collection(
        &mut self,
        query_id: u32,
        source: &str,
        target: String,
        cover_only: bool,
        now: Instant,
    ) -> Vec<Outbound> {
        let Some(running) = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Browse)
            })
        }) else {
            return vec![failed_collection(
                source,
                query_id,
                Some(BrowseProblem::Off),
            )];
        };
        let Some(target) = browse_ref(source, BrowseKind::Collection, &target) else {
            let why = Some(BrowseProblem::NotFound);
            return vec![failed_collection(source, query_id, why)];
        };
        // A cover read waits out a slow-down, as the add-on would answer it; an album or playlist opened still asks.
        if cover_only && running.is_limited(now) {
            let why = Some(BrowseProblem::RateLimited);
            return vec![failed_collection(source, query_id, why)];
        }
        if running.searches_out() >= MAX_IN_FLIGHT {
            return vec![failed_collection(source, query_id, None)];
        }
        let message = |id| HostMessage::Collection { id, target };
        let request = Request::Collection {
            query_id,
            cover_only,
        };
        if running.send(request, message, now) {
            Vec::new()
        } else {
            vec![failed_collection(source, query_id, None)]
        }
    }

    /// One page of an artist's tracks, from an add-on that listed `browseTracks` in its hello. An add-on that did not has
    /// nothing to ask: the page sees the request fail, and keeps the tracks its artist answer held.
    fn artist_tracks(
        &mut self,
        query_id: u32,
        source: &str,
        target: String,
        cursor: Option<String>,
        now: Instant,
    ) -> Vec<Outbound> {
        let Some(running) = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Browse)
                    && running.capabilities.contains(&Capability::BrowseTracks)
            })
        }) else {
            return vec![failed_artist_tracks(source, query_id, None)];
        };
        // An artist's songs, or those of an album or playlist.
        let Some(target) = browse_ref(source, BrowseKind::Artist, &target)
            .or_else(|| browse_ref(source, BrowseKind::Collection, &target))
        else {
            return vec![failed_artist_tracks(source, query_id, None)];
        };
        if running.searches_out() >= MAX_IN_FLIGHT {
            return vec![failed_artist_tracks(source, query_id, None)];
        }
        let message = |id| HostMessage::ArtistTracks { id, target, cursor };
        if running.send(Request::ArtistTracks(query_id), message, now) {
            Vec::new()
        } else {
            vec![failed_artist_tracks(source, query_id, None)]
        }
    }

    /// One page of a list of the account signed in to an add-on that listed `library` in its hello. These requests have places of
    /// their own, so reading a long library never holds up a search or a page.
    fn library(
        &mut self,
        query_id: u32,
        source: &str,
        list: LibraryList,
        cursor: Option<String>,
        now: Instant,
    ) -> Vec<Outbound> {
        let Some(running) = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Library)
            })
        }) else {
            let why = Some(BrowseProblem::Off);
            return vec![failed_library(source, query_id, list, why)];
        };
        let Some(epoch) = running.library_epoch() else {
            let why = Some(BrowseProblem::SignedOut);
            return vec![failed_library(source, query_id, list, why)];
        };
        let message = |id| HostMessage::Library { id, list, cursor };
        let request = Request::Library {
            query_id,
            list,
            epoch,
        };
        if running.library_out() < MAX_IN_FLIGHT && running.send(request, message, now) {
            Vec::new()
        } else {
            vec![failed_library(source, query_id, list, None)]
        }
    }

    /// One shelf of Home, from an add-on that listed `home` in its hello. An account shelf is asked for only while its
    /// account is signed in.
    fn home(
        &mut self,
        query_id: u32,
        source: &str,
        shelf: HomeShelf,
        now: Instant,
    ) -> Vec<Outbound> {
        let Some(running) = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Home)
            })
        }) else {
            let why = Some(BrowseProblem::Off);
            return vec![failed_home(source, query_id, shelf, why)];
        };
        let epoch = if shelf.needs_account() {
            let Some(epoch) = running.library_epoch() else {
                let why = Some(BrowseProblem::SignedOut);
                return vec![failed_home(source, query_id, shelf, why)];
            };
            Some(epoch)
        } else {
            None
        };
        let message = |id| HostMessage::Home { id, shelf };
        let request = Request::Home {
            query_id,
            shelf,
            epoch,
        };
        if running.home_out() < MAX_IN_FLIGHT && running.send(request, message, now) {
            Vec::new()
        } else {
            vec![failed_home(source, query_id, shelf, None)]
        }
    }

    /// Songs similar to one track, from an add-on that listed `related` in its hello. One that did not, or none at all,
    /// fails the request at once.
    fn related(
        &mut self,
        query_id: u32,
        source: &str,
        target: String,
        now: Instant,
    ) -> Vec<Outbound> {
        let Some(running) = self.slots.values_mut().find_map(|slot| {
            slot.running.as_mut().filter(|running| {
                running.source == source
                    && running.ready()
                    && running.capabilities.contains(&Capability::Related)
            })
        }) else {
            return vec![failed_related(source, query_id)];
        };
        if running.searches_out() >= MAX_IN_FLIGHT {
            return vec![failed_related(source, query_id)];
        }
        let message = |id| HostMessage::Related { id, target };
        if running.send(Request::Related(query_id), message, now) {
            Vec::new()
        } else {
            vec![failed_related(source, query_id)]
        }
    }

    fn send_search(
        running: &mut Running,
        query_id: u32,
        query: String,
        now: Instant,
    ) -> Vec<Outbound> {
        let message = |id| HostMessage::Search { id, query };
        if running.send(Request::Search(query_id), message, now) {
            Vec::new()
        } else {
            vec![failed_search(&running.source, query_id, None)]
        }
    }

    fn send_waiting(running: &mut Running, now: Instant) -> Vec<Outbound> {
        if !running.can_search() {
            return Vec::new();
        }
        match running.waiting.take() {
            Some((query_id, query)) => Self::send_search(running, query_id, query, now),
            None => Vec::new(),
        }
    }

    fn send_waiting_catalog(running: &mut Running, now: Instant) -> Option<Outbound> {
        if !running.can_ask_catalog() {
            return None;
        }
        let (query_id, query) = running.waiting_catalog.take()?;
        let message = |id| HostMessage::CatalogSearch { id, query };
        (!running.send(Request::Catalog(query_id), message, now))
            .then(|| failed_catalog(&running.source, query_id))
    }

    /// An answer to request `request`.
    fn answer(&mut self, id: &str, request: u32, reply: Reply, now: Instant) -> Vec<Outbound> {
        let Some(running) = self.slots.get_mut(id).and_then(|s| s.running.as_mut()) else {
            return Vec::new();
        };
        let Some((asked, account)) = running
            .pending
            .get(&request)
            .map(|pending| (pending.request, pending.account))
        else {
            // The first answer to a request that timed out is just late. Anything else (a second answer, or an id Banana
            // never sent) breaks the protocol.
            if running.late.remove(&request) {
                return Vec::new();
            }
            return self.stop_failed(id, STOPPED, now);
        };
        // The page may be a private playlist of an account that has signed out since.
        let stale = account.is_some() && running.library_epoch() != account;
        let reply = match (asked, reply) {
            (Request::Collection { .. }, Reply::Collection { .. })
            | (Request::ArtistTracks(_), Reply::ArtistTracks { .. })
                if stale =>
            {
                Reply::Error(ErrorCode::SignedOut)
            }
            (_, reply) => reply,
        };
        let about_account = matches!(asked, Request::Account { .. } | Request::Token { .. });
        let refused = !about_account && matches!(reply, Reply::Error(ErrorCode::SignedOut));
        if matches!(reply, Reply::Error(ErrorCode::RateLimited)) {
            running.limited(now);
        }
        let before = running.account.as_ref().map(|account| account.view.clone());
        let source = running.source.clone();
        let plays = running.capabilities.contains(&Capability::Play);
        // The codes of the tracks in the answer, for Listen together: a host's song goes to the guest with its code.
        let named = match &reply {
            Reply::Tracks(tracks)
            | Reply::Artist { tracks, .. }
            | Reply::Collection { tracks, .. }
            | Reply::ArtistTracks { tracks, .. }
            | Reply::Library { tracks, .. }
            | Reply::Home { tracks, .. } => tracks,
            _ => &[][..],
        };
        self.isrcs.extend(named.iter().filter_map(|track| {
            let code = track.checked_isrc()?.to_owned();
            let meta = banana_addon::to_track_meta(&source, track, plays)?;
            Some((meta.identity, code))
        }));
        if self.isrcs.len() > banana_host::MAX_ISRCS {
            let over = self.isrcs.len() - banana_host::MAX_ISRCS;
            self.isrcs.drain(..over);
        }
        let mut out = Vec::new();
        let mut session = None;
        match (asked, reply) {
            (Request::Search(query_id), Reply::Tracks(tracks)) => {
                let listed = listed::from_addon(&source, tracks, plays);
                let results = fit_results(source.clone(), query_id, &listed);
                let shown = match &results {
                    Outbound::ProviderSearchResults { tracks, .. } => tracks.len(),
                    _ => 0,
                };
                out.push(results);
                if let Some(covers) = &self.covers {
                    let pictures = listed.into_iter().map(|one| one.picture).collect();
                    let wanted = wanted_covers(None, pictures, shown);
                    out.extend(covers.start(&source, query_id, &wanted, &self.sink));
                }
            }
            (Request::Search(query_id), Reply::Error(code)) => {
                // Signed out only when the add-on says so: SoundCloud is searched without an account.
                let problem = running.browse_problem(code).filter(|problem| {
                    *problem != BrowseProblem::SignedOut || code == ErrorCode::SignedOut
                });
                out.push(failed_search(&source, query_id, problem));
            }
            (
                Request::Catalog(query_id),
                Reply::Catalog {
                    artists,
                    collections,
                },
            ) => {
                let (artists, avatars): (Vec<_>, Vec<_>) = artists
                    .iter()
                    .filter_map(|artist| {
                        let mut view = to_artist_view(&source, artist)?;
                        // A result card shows no profile text.
                        view.description = None;
                        view.location = None;
                        Some((view, artist.avatar_url.clone()))
                    })
                    .unzip();
                let (collections, artworks): (Vec<_>, Vec<_>) = collections
                    .iter()
                    .filter_map(|item| {
                        Some((
                            to_collection_summary_view(&source, item)?,
                            item.artwork_url.clone(),
                        ))
                    })
                    .unzip();
                let results = fit_catalog(&source, query_id, artists, collections);
                let shown = match &results {
                    Outbound::ProviderSearchCatalog {
                        artists,
                        collections,
                        ..
                    } => (artists.len(), collections.len()),
                    _ => (0, 0),
                };
                out.push(results);
                if let Some(covers) = &self.covers {
                    let mut wanted = wanted_covers(Some(CoverOf::Artist), avatars, shown.0);
                    wanted.extend(wanted_covers(Some(CoverOf::Collection), artworks, shown.1));
                    out.extend(covers.start(&source, query_id, &wanted, &self.sink));
                }
            }
            (Request::Catalog(query_id), Reply::Error(_)) => {
                out.push(failed_catalog(&source, query_id));
            }
            (
                Request::Artist(query_id),
                Reply::Artist {
                    artist,
                    tracks,
                    collections,
                },
            ) => {
                let picture = artist.avatar_url.clone();
                if let Some(mut view) = to_artist_view(&source, artist) {
                    let banner = artist
                        .banner_url
                        .as_deref()
                        .and_then(|listed| banana_api::covers::banner_url(&source, listed))
                        .filter(|_| self.covers.is_some());
                    view.banner = banner.is_some();
                    if let Some(picture) = picture.clone() {
                        if self.artist_pictures.len() >= MAX_ARTIST_PICTURES {
                            self.artist_pictures.clear();
                        }
                        self.artist_pictures.insert(view.permalink.clone(), picture);
                    }
                    let tracks = listed::from_addon(&source, tracks, plays);
                    // A release without a picture of its own shows the artist's, unless it is someone else's.
                    let (collections, artworks): (Vec<_>, Vec<_>) = collections
                        .iter()
                        .filter_map(|item| {
                            Some((
                                to_collection_summary_view(&source, item)?,
                                item.artwork_url
                                    .clone()
                                    .or_else(|| picture.clone().filter(|_| !item.appears_on)),
                            ))
                        })
                        .unzip();
                    let page = fit_artist(source.clone(), query_id, view, &tracks, collections);
                    let wanted = listed::page_pictures(&page, picture, &tracks, artworks, banner);
                    out.push(page);
                    out.extend(browse_covers(
                        self.covers.as_ref(),
                        &source,
                        query_id,
                        &wanted,
                        &self.sink,
                    ));
                } else {
                    out.push(failed_artist(&source, query_id, None));
                }
            }
            (Request::Artist(query_id), Reply::Error(code)) => {
                let problem = running.browse_problem(code);
                out.push(failed_artist(&source, query_id, problem));
            }
            (
                Request::ArtistTracks(query_id),
                Reply::ArtistTracks {
                    tracks,
                    next,
                    incomplete,
                },
            ) => {
                let tracks = listed::from_addon(&source, tracks, plays);
                let message =
                    fit_artist_tracks(source.clone(), query_id, &tracks, next, incomplete);
                // The same numbering as an artist page without its own picture: index 0 is left unused, the tracks follow.
                let wanted = listed::page_pictures(&message, None, &tracks, Vec::new(), None);
                out.push(message);
                out.extend(browse_covers(
                    self.covers.as_ref(),
                    &source,
                    query_id,
                    &wanted,
                    &self.sink,
                ));
            }
            (Request::ArtistTracks(query_id), Reply::Error(code)) => {
                let problem = running.browse_problem(code);
                out.push(failed_artist_tracks(&source, query_id, problem));
            }
            (Request::Related(query_id), Reply::Tracks(tracks)) => {
                let tracks = listed::from_addon(&source, tracks, plays);
                let message = fit_related(&source, query_id, &tracks);
                // Numbered like a page of an artist's tracks: index 0 is left unused, the tracks follow.
                let wanted = listed::page_pictures(&message, None, &tracks, Vec::new(), None);
                out.push(message);
                out.extend(browse_covers(
                    self.covers.as_ref(),
                    &source,
                    query_id,
                    &wanted,
                    &self.sink,
                ));
            }
            (Request::Related(query_id), Reply::Error(_)) => {
                out.push(failed_related(&source, query_id));
            }
            (Request::Lookup(lookup), Reply::Tracks(tracks)) => {
                let listed = listed::from_addon(&source, tracks, plays);
                let found = listed::for_page(&listed).tracks.into_iter().next();
                self.looked
                    .push((lookup, found.map_or(Looked::NotHere, Looked::Found)));
            }
            (Request::Find(lookup), Reply::Tracks(tracks)) => {
                // Each song with its ISRC, by the add-on's id; the songs themselves pass the same checks as search results.
                let codes: BTreeMap<&str, &str> = tracks
                    .iter()
                    .filter_map(|track| Some((track.id.as_str(), track.checked_isrc()?)))
                    .collect();
                let listed = listed::from_addon(&source, tracks, plays);
                let songs: Vec<_> = listed::for_page(&listed)
                    .tracks
                    .into_iter()
                    .map(|track| {
                        let code = match &track.identity {
                            TrackIdentity::Addon(found) => {
                                codes.get(found.id()).map(|code| (*code).to_owned())
                            }
                            _ => None,
                        };
                        (track, code)
                    })
                    .collect();
                self.looked.push((lookup, Looked::Candidates(songs)));
            }
            (Request::Kept(query_id), Reply::Tracks(tracks)) => {
                let listed = listed::from_addon(&source, tracks, plays);
                let track = listed::for_page(&listed).tracks.into_iter().next();
                let problem = track.is_none().then_some(BrowseProblem::NotFound);
                // Its cover follows, numbered like a page's first song.
                let wanted: Vec<_> = listed
                    .into_iter()
                    .take(usize::from(track.is_some()))
                    .filter_map(|one| {
                        Some(Wanted {
                            index: 1,
                            address: one.picture?,
                            size: covers::Size::Row,
                        })
                    })
                    .collect();
                out.push(Outbound::ProviderLookup {
                    source: source.clone(),
                    query_id,
                    track,
                    problem,
                });
                out.extend(browse_covers(
                    self.covers.as_ref(),
                    &source,
                    query_id,
                    &wanted,
                    &self.sink,
                ));
            }
            (Request::Kept(query_id), Reply::Error(code)) => {
                let problem = match running.browse_problem(code) {
                    Some(problem) => problem,
                    None if matches!(code, ErrorCode::Unsupported) => BrowseProblem::NotFound,
                    None => BrowseProblem::TimedOut,
                };
                out.push(failed_lookup(&source, query_id, problem));
            }
            (Request::Lookup(lookup) | Request::Find(lookup), Reply::Error(code)) => {
                let looked = match running.browse_problem(code) {
                    Some(BrowseProblem::SignedOut) => Looked::SignedOut,
                    Some(BrowseProblem::RateLimited) => Looked::Limited,
                    _ if matches!(code, ErrorCode::NotFound | ErrorCode::Unsupported) => {
                        Looked::NotHere
                    }
                    _ => Looked::Failed,
                };
                self.looked.push((lookup, looked));
            }
            (
                Request::Library {
                    query_id,
                    list,
                    epoch,
                },
                Reply::Library {
                    tracks,
                    collections,
                    artists,
                    next,
                    incomplete,
                },
            ) => {
                // The user signed out, or someone else signed in, while this page was on its way.
                if running.library_epoch() == Some(epoch) {
                    let page = library_page(&source, list, tracks, collections, artists, plays);
                    let (message, wanted) = page.fit(&source, query_id, next, incomplete);
                    out.push(message);
                    out.extend(browse_covers(
                        self.covers.as_ref(),
                        &source,
                        query_id,
                        &wanted,
                        &self.sink,
                    ));
                } else {
                    let why = Some(BrowseProblem::SignedOut);
                    out.push(failed_library(&source, query_id, list, why));
                }
            }
            (Request::Library { query_id, list, .. }, Reply::Error(code)) => {
                let problem = running.browse_problem(code);
                out.push(failed_library(&source, query_id, list, problem));
            }
            (
                Request::Home {
                    query_id,
                    shelf,
                    epoch,
                },
                Reply::Home { tracks, rows },
            ) => {
                // An account shelf of an account that was signed out on the way never reaches the page.
                if epoch.is_none_or(|epoch| running.library_epoch() == Some(epoch)) {
                    let page = home_page(&source, shelf, tracks, rows, plays);
                    let (message, wanted) = page.fit(&source, query_id);
                    out.push(message);
                    out.extend(browse_covers(
                        self.covers.as_ref(),
                        &source,
                        query_id,
                        &wanted,
                        &self.sink,
                    ));
                } else {
                    let why = Some(BrowseProblem::SignedOut);
                    out.push(failed_home(&source, query_id, shelf, why));
                }
            }
            (
                Request::Home {
                    query_id, shelf, ..
                },
                Reply::Error(code),
            ) => {
                let problem = running.browse_problem(code);
                out.push(failed_home(&source, query_id, shelf, problem));
            }
            (
                Request::Collection {
                    query_id,
                    cover_only,
                },
                Reply::Collection { collection, tracks },
            ) => {
                if let Some(view) = to_collection_view(&source, collection) {
                    let mut tracks = listed::from_addon(&source, tracks, plays);
                    let picture = collection
                        .artwork_url
                        .clone()
                        .or_else(|| tracks.iter().find_map(|one| one.picture.clone()));
                    // Only the picture is wanted: the tracks would each get a cover, and push others out of the songs the
                    // host remembers.
                    if cover_only {
                        tracks.clear();
                    }
                    let page = fit_collection(source.clone(), query_id, view, &tracks);
                    let wanted = listed::page_pictures(&page, picture, &tracks, Vec::new(), None);
                    out.push(page);
                    out.extend(browse_covers(
                        self.covers.as_ref(),
                        &source,
                        query_id,
                        &wanted,
                        &self.sink,
                    ));
                } else {
                    out.push(failed_collection(&source, query_id, None));
                }
            }
            (Request::Collection { query_id, .. }, Reply::Error(code)) => {
                let problem = running.browse_problem(code);
                out.push(failed_collection(&source, query_id, problem));
            }
            (
                Request::Account { action, epoch },
                Reply::Account {
                    signed_in,
                    display,
                    needs,
                    link,
                    window,
                },
            ) => {
                if let Some(account) = &mut running.account
                    && account.epoch == epoch
                {
                    account.answered(action, signed_in, display, needs, link, window, now);
                    // Signed out, and able to take a session from the window: offer the one kept from an earlier run,
                    // once per run.
                    if action == AccountAction::Status
                        && window
                        && !signed_in
                        && account.window_ok
                        && !account.restored
                        && account.wait.is_none()
                    {
                        account.restored = true;
                        session = Some(Session::Restore);
                    }
                }
            }
            (Request::Account { action, epoch }, Reply::Error(code)) => {
                if let Some(account) = &mut running.account
                    && account.epoch == epoch
                {
                    account.failed(action);
                    if flag_kept_session(&mut self.sessions, account, action)
                        && code == ErrorCode::Offline
                    {
                        account.plan_restore(now);
                    }
                }
            }
            (
                Request::Token { epoch, restore },
                Reply::Account {
                    signed_in,
                    display,
                    needs,
                    ..
                },
            ) => {
                if let Some(account) = &mut running.account
                    && account.epoch == epoch
                {
                    let token = account.token.take();
                    if signed_in {
                        account.answered(
                            AccountAction::SignIn,
                            true,
                            display,
                            needs,
                            None,
                            false,
                            now,
                        );
                        session = token.filter(|_| !restore).map(Session::Save);
                    } else if restore {
                        // The kept session no longer works: it is deleted, and the account is simply signed out.
                        account.view.state = AccountState::SignedOut;
                        session = Some(Session::Forget);
                    } else {
                        account.signed_out(Some(SIGN_IN_FAILED));
                    }
                }
            }
            (Request::Token { epoch, restore }, Reply::Error(code)) => {
                if let Some(account) = &mut running.account
                    && account.epoch == epoch
                {
                    account.token_failed(restore);
                    if restore && code == ErrorCode::Offline {
                        account.plan_restore(now);
                    }
                }
            }
            // An answer of the wrong kind breaks the protocol.
            _ => return self.stop_failed(id, STOPPED, now),
        }
        running.pending.remove(&request);
        match session {
            // Best effort: when it cannot be kept, the add-on still has the session for this run.
            Some(Session::Save(token)) => {
                if let Some(sessions) = self.sessions.as_mut() {
                    let _ = sessions.save(&token);
                }
            }
            Some(Session::Forget) => {
                if let Some(sessions) = self.sessions.as_mut()
                    && sessions.forget().is_err()
                    && let Some(account) = &mut running.account
                {
                    account.view.problem = Some(SIGN_OUT_FAILED);
                }
            }
            Some(Session::Restore) => {
                match self.sessions.as_mut().map(|sessions| sessions.read()) {
                    Some(Ok(Some(token))) if is_account_token(token.expose()) => {
                        if let Some(account) = &mut running.account {
                            account.view.state = AccountState::Checking;
                            account.view.problem = None;
                        }
                        running.send_token(token, true, now);
                    }
                    Some(Err(_) | Ok(Some(_))) => {
                        if let Some(account) = &mut running.account {
                            account.token_failed(true);
                        }
                    }
                    None | Some(Ok(None)) => {}
                }
            }
            None => {}
        }
        let settled = if refused {
            running.doubt_sign_in(now)
        } else {
            about_account && !running.asking_account() && running.take_doubt()
        };
        out.extend(Self::send_waiting(running, now));
        out.extend(Self::send_waiting_catalog(running, now));
        if settled || before != running.account.as_ref().map(|account| account.view.clone()) {
            out.extend(self.views());
        }
        out
    }
}

/// A first status check that failed leaves a kept session untried. The row says so, which is also what offers to
/// forget it. True when that is what happened.
fn flag_kept_session(
    sessions: &mut Option<Box<dyn SessionStore>>,
    account: &mut Account,
    action: AccountAction,
) -> bool {
    let untried = action == AccountAction::Status
        && account.window_ok
        && !account.restored
        && account.wait.is_none()
        && account.view.state == AccountState::SignedOut
        && sessions
            .as_mut()
            .is_some_and(|sessions| !matches!(sessions.read(), Ok(None)));
    if untried {
        account.view.problem = Some(SESSION_RESTORE_FAILED);
    }
    untried
}

/// Gets the pictures of an artist or release page.
fn browse_covers(
    covers: Option<&Covers>,
    source: &str,
    query_id: u32,
    wanted: &[Wanted],
    sink: &EventSink,
) -> Option<Outbound> {
    covers?.start_browse(source, query_id, wanted, sink)
}

/// What a Listen together lookup ([Addons::look_up]) found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Looked {
    /// The listener's own add-on gave this song. It has passed the same checks as a search result.
    Found(TrackMeta),
    /// No add-on of that service is on, or it doesn't resolve links or play.
    NoService,
    /// Its add-on is on, but nobody is signed in.
    SignedOut,
    /// The add-on knows no song there it can play here.
    NotHere,
    /// The service asked to slow down.
    Limited,
    /// Busy, offline, slow or out of time: worth another try.
    Failed,
    /// What a search on another service found, each song with its ISRC when the service gave one. They have passed the
    /// same checks as search results; Listen picks the recording among them, and only that one may play.
    Candidates(Vec<(TrackMeta, Option<String>)>),
}

/// What an add-on sent back for a request.
enum Reply<'a> {
    Tracks(&'a [banana_addon::AddonTrack]),
    Catalog {
        artists: &'a [AddonArtist],
        collections: &'a [AddonCollectionSummary],
    },
    Artist {
        artist: &'a AddonArtist,
        tracks: &'a [banana_addon::AddonTrack],
        collections: &'a [AddonCollectionSummary],
    },
    Collection {
        collection: &'a AddonCollection,
        tracks: &'a [banana_addon::AddonTrack],
    },
    ArtistTracks {
        tracks: &'a [banana_addon::AddonTrack],
        next: Option<String>,
        incomplete: bool,
    },
    Library {
        tracks: &'a [banana_addon::AddonTrack],
        collections: &'a [AddonCollectionSummary],
        artists: &'a [AddonArtist],
        next: Option<String>,
        incomplete: bool,
    },
    Home {
        tracks: &'a [banana_addon::AddonTrack],
        rows: &'a [AddonHomeRow],
    },
    Account {
        signed_in: bool,
        display: Option<&'a str>,
        needs: Option<AccountNeed>,
        link: Option<(String, Option<String>)>,
        /// The answer's `signInWindow`.
        window: bool,
    },
    Error(ErrorCode),
}

/// What an answer does to the kept web session, once the add-on's state is updated.
enum Session {
    /// The add-on signed in with the session from the window: keep it.
    Save(AccountToken),
    /// The kept session was refused: delete it.
    Forget,
    /// The add-on is signed out and can take a session: offer the kept one.
    Restore,
}

/// A successful `providerSearchResults`, with tracks left out from the end until the page message fits in
/// [`banana_ipc::MAX_FRAME_BYTES`]. Fifty tracks with every text field at its longest are about twice that, and a
/// message that does not fit would never reach the page.
fn fit_results(source: String, query_id: u32, tracks: &[Listed]) -> Outbound {
    let message = |tracks: &[Listed]| {
        let ForPage {
            tracks,
            credits,
            dates,
        } = listed::for_page(tracks);
        Outbound::ProviderSearchResults {
            source: source.clone(),
            query_id,
            tracks,
            credits,
            dates,
            failed: false,
            problem: None,
        }
    };
    let fits = |count: usize| banana_ipc::encode(&message(&tracks[..count])).is_ok();
    if fits(tracks.len()) {
        return message(tracks);
    }
    // The most tracks that fit: `low` always fits (no tracks always does), `high` never does.
    let (mut low, mut high) = (0, tracks.len());
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if fits(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    message(&tracks[..low])
}

/// The pictures of the first `shown` results of one list, by place.
fn wanted_covers(
    of: Option<CoverOf>,
    pictures: Vec<Option<String>>,
    shown: usize,
) -> Vec<(Option<CoverOf>, u32, String)> {
    (0..)
        .zip(pictures)
        .take(shown)
        .filter_map(|(index, picture)| Some((of, index, picture?)))
        .collect()
}

/// A successful `providerSearchCatalog`. Ten of each fit in one page message; should very long text ever make them too
/// large, collections and then artists are left out from the end.
fn fit_catalog(
    source: &str,
    query_id: u32,
    mut artists: Vec<ProviderArtistView>,
    mut collections: Vec<ProviderCollectionSummaryView>,
) -> Outbound {
    loop {
        let message = Outbound::ProviderSearchCatalog {
            source: source.to_owned(),
            query_id,
            artists: artists.clone(),
            collections: collections.clone(),
            failed: false,
        };
        if banana_ipc::encode(&message).is_ok()
            || (collections.pop().is_none() && artists.pop().is_none())
        {
            return message;
        }
    }
}

fn fit_artist(
    source: String,
    query_id: u32,
    artist: ProviderArtistView,
    mut tracks: &[Listed],
    mut collections: Vec<ProviderCollectionSummaryView>,
) -> Outbound {
    let make = |tracks: &[Listed], collections: Vec<ProviderCollectionSummaryView>| {
        let ForPage {
            tracks,
            credits,
            dates,
        } = listed::for_page(tracks);
        Outbound::ProviderArtist {
            source: source.clone(),
            query_id,
            artist: Some(artist.clone()),
            tracks,
            credits,
            dates,
            collections,
            failed: false,
            problem: None,
        }
    };
    if banana_ipc::encode(&make(tracks, collections.clone())).is_ok() {
        return make(tracks, collections);
    }
    while !collections.is_empty() && banana_ipc::encode(&make(tracks, collections.clone())).is_err()
    {
        collections.pop();
    }
    while let Some((_, fewer)) = tracks.split_last()
        && banana_ipc::encode(&make(tracks, collections.clone())).is_err()
    {
        tracks = fewer;
    }
    let out = make(tracks, collections);
    if banana_ipc::encode(&out).is_ok() {
        out
    } else {
        failed_artist(&source, query_id, None)
    }
}

/// A page of an artist's tracks, with tracks left out from the end until the page message fits. The cursor is kept only
/// when no track was left out, because the page after it would start past the ones that were never sent.
fn fit_related(source: &str, query_id: u32, tracks: &[Listed]) -> Outbound {
    let mut tracks = listed::for_page(tracks).tracks;
    loop {
        let message = Outbound::ProviderRelated {
            source: source.to_owned(),
            query_id,
            tracks: tracks.clone(),
            failed: false,
        };
        if banana_ipc::encode(&message).is_ok() || tracks.pop().is_none() {
            return message;
        }
    }
}

fn fit_artist_tracks(
    source: String,
    query_id: u32,
    tracks: &[Listed],
    next: Option<String>,
    incomplete: bool,
) -> Outbound {
    let make = |tracks: &[Listed], next: Option<String>, partial: bool| {
        let ForPage { tracks, dates, .. } = listed::for_page(tracks);
        Outbound::ProviderArtistTracks {
            source: source.clone(),
            query_id,
            tracks,
            dates,
            next,
            partial,
            failed: false,
            problem: None,
        }
    };
    let fits = |count: usize, next: Option<String>| {
        banana_ipc::encode(&make(&tracks[..count], next, true)).is_ok()
    };
    if fits(tracks.len(), next.clone()) {
        return make(tracks, next, incomplete);
    }
    let (mut low, mut high) = (0, tracks.len());
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if fits(middle, None) {
            low = middle;
        } else {
            high = middle;
        }
    }
    let out = make(&tracks[..low], None, true);
    if banana_ipc::encode(&out).is_ok() {
        out
    } else {
        failed_artist_tracks(&source, query_id, None)
    }
}

fn fit_collection(
    source: String,
    query_id: u32,
    collection: ProviderCollectionView,
    tracks: &[Listed],
) -> Outbound {
    let make = |tracks: &[Listed]| {
        let ForPage {
            tracks,
            credits,
            dates,
        } = listed::for_page(tracks);
        Outbound::ProviderCollection {
            source: source.clone(),
            query_id,
            collection: Some(collection.clone()),
            tracks,
            credits,
            dates,
            failed: false,
            problem: None,
        }
    };
    if banana_ipc::encode(&make(tracks)).is_ok() {
        return make(tracks);
    }
    let (mut low, mut high) = (0, tracks.len());
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if banana_ipc::encode(&make(&tracks[..middle])).is_ok() {
            low = middle;
        } else {
            high = middle;
        }
    }
    let out = make(&tracks[..low]);
    if banana_ipc::encode(&out).is_ok() {
        out
    } else {
        failed_collection(&source, query_id, None)
    }
}

impl Drop for Addons {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Answers every open and waiting request of a stopping add-on as failed.
fn fail_open(running: &mut Running, looked: &mut Vec<(u32, Looked)>) -> Vec<Outbound> {
    let source = running.source.clone();
    let mut out: Vec<Outbound> = std::mem::take(&mut running.pending)
        .into_values()
        .filter_map(|pending| match pending.request {
            Request::Search(query_id) => {
                Some(failed_search(&source, query_id, Some(BrowseProblem::Off)))
            }
            Request::Catalog(query_id) => Some(failed_catalog(&source, query_id)),
            Request::Artist(query_id) => {
                Some(failed_artist(&source, query_id, Some(BrowseProblem::Off)))
            }
            Request::Collection { query_id, .. } => {
                let why = Some(BrowseProblem::Off);
                Some(failed_collection(&source, query_id, why))
            }
            Request::ArtistTracks(query_id) => Some(failed_artist_tracks(
                &source,
                query_id,
                Some(BrowseProblem::Off),
            )),
            Request::Related(query_id) => Some(failed_related(&source, query_id)),
            Request::Lookup(lookup) | Request::Find(lookup) => {
                looked.push((lookup, Looked::NoService));
                None
            }
            Request::Kept(query_id) => Some(failed_lookup(&source, query_id, BrowseProblem::Off)),
            Request::Library { query_id, list, .. } => {
                let why = Some(BrowseProblem::Off);
                Some(failed_library(&source, query_id, list, why))
            }
            Request::Home {
                query_id, shelf, ..
            } => {
                let why = Some(BrowseProblem::Off);
                Some(failed_home(&source, query_id, shelf, why))
            }
            Request::Account { .. } | Request::Token { .. } => None,
        })
        .collect();
    out.extend(
        running
            .waiting
            .take()
            .map(|(query_id, _)| failed_search(&source, query_id, Some(BrowseProblem::Off))),
    );
    out.extend(
        running
            .waiting_catalog
            .take()
            .map(|(query_id, _)| failed_catalog(&source, query_id)),
    );
    out
}

/// Ends `running` on a short-lived thread: it gets `shutdown` and up to [`SHUTDOWN_WAIT`] to end on its own, then it is
/// ended by force. `ended` is called once the process is gone, or [`KILLED_WAIT`] after that.
fn end(running: Running, ended: impl FnOnce() + Send + 'static) -> Option<thread::JoinHandle<()>> {
    let Running {
        writer,
        mut process,
        ..
    } = running;
    let _ = writer.send(HostMessage::Shutdown);
    drop(writer);
    let ended = Ended(Some(ended));
    // When the thread cannot start, the closure is dropped at once: that ends the process and calls `ended`.
    thread::Builder::new()
        .name("banana-addon-stop".into())
        .spawn(move || {
            let _ended = ended;
            wait_for_end(&mut *process, SHUTDOWN_WAIT);
            process.kill();
            wait_for_end(&mut *process, KILLED_WAIT);
            drop(process);
        })
        .ok()
}

/// Calls its function when it is dropped, so also when a thread that owns it panics or never starts.
struct Ended<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for Ended<F> {
    fn drop(&mut self) {
        if let Some(ended) = self.0.take() {
            ended();
        }
    }
}

fn wait_for_end(process: &mut dyn AddonProcess, longest: Duration) {
    let until = Instant::now() + longest;
    while Instant::now() < until && !process.exited() {
        thread::sleep(Duration::from_millis(10));
    }
}

fn write_frames(mut stdin: Box<dyn Write + Send>, rx: &mpsc::Receiver<HostMessage>) {
    while let Ok(message) = rx.recv() {
        let last = message == HostMessage::Shutdown;
        if write_message(&mut stdin, &message).is_err() || last {
            break;
        }
    }
}

fn read_frames(stdout: Box<dyn Read + Send>, id: &str, run: u64, sink: &EventSink) {
    let mut reader = FrameReader::new(stdout);
    loop {
        let kind = match reader.next_frame() {
            Ok(Some(body)) => match AddonMessage::decode(&body) {
                Ok(message) => EventKind::Message(Box::new(message)),
                Err(_) => EventKind::Broken,
            },
            Ok(None) => EventKind::Ended,
            Err(_) => EventKind::Broken,
        };
        let last = !matches!(kind, EventKind::Message(_));
        let delivered = sink(AddonEvent {
            id: id.to_owned(),
            run,
            kind,
        });
        if last || !delivered {
            return;
        }
    }
}

fn drain(mut stderr: Box<dyn Read + Send>) {
    let _ = io::copy(&mut stderr, &mut io::sink());
}

#[cfg(test)]
mod tests;
