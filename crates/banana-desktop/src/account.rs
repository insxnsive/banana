//! A Banana account in the app: sign-in through the listener's own browser, the songs they play and like going to the
//! Banana website, and likes from the website coming back. Only in builds with the `accounts` feature (every public
//! build since 0.2.0), and only for a listener who signed in and left Sync on. Without that nothing here sends anything.
//!
//! The core thread owns [`Account`]. Network calls run one at a time on a worker thread ([`net`]) and come back as
//! [`AccountMsg::Net`]. The device key lives only in Windows Credential Manager and in the request header to the site:
//! never in the page, a log, a file or an add-on's environment.

mod friends;
#[cfg(feature = "listen-together")]
mod mash;
#[cfg(not(feature = "listen-together"))]
#[path = "account/mash_off.rs"]
mod mash;
mod net;
mod pictures;
#[cfg(test)]
mod tests;

use crate::art::MemoryArt;
use crate::core_thread::CoreMsg;
use crate::library_worker::Indexes;
use banana_account::{LikeBook, LikeChange, Outbox, Play, Song, Source, fold};
use banana_audio::PathResolver as _;
use banana_core::ids::{LocalId, TrackIdentity};
use banana_host::{ListenEvent, ListenId, ListenSong, Router, Sources};
use friends::{Friends, Note, Op};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

pub use net::Done;

/// The page's account script, injected only in builds with the feature.
pub const PAGE_SCRIPT: &str = include_str!("../assets/account/account.js");
/// The file with what waits to be sent and what Banana knows of the site's likes. No secret is in it.
const STATE_FILE: &str = "account.json";
const KEY_TARGET: &str = "Banana.Account.v1";
const REVOKE_TARGET: &str = "Banana.Account.Revoke.v1";
/// Waits after a failed call, then 60 minutes between tries.
const BACKOFF: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(900),
];
const LONGEST_WAIT: Duration = Duration::from_secs(3600);
/// A new play or like goes out this long after the last one, so a few go together.
const SEND_AFTER: Duration = Duration::from_secs(30);
const LIKES_EVERY: Duration = Duration::from_secs(600);
const STATE_EVERY: Duration = Duration::from_secs(900);
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// The most like changes one page frame may carry.
const MAX_PAGE_CHANGES: usize = 50;
/// The most site likes a page of `/me/likes/changes` holds.
const SITE_PAGE: usize = 2000;
/// Site likes waiting for the page. The next page is asked for only while there is room for a whole one.
const MAX_INCOMING: usize = 2500;
/// Site likes handed to the page in one status, so a long list doesn't go along with every change.
const INCOMING_PER_STATUS: usize = 100;
/// Pages of site likes read one right after another; then a short wait.
const PAGES_IN_A_ROW: u8 = 5;
/// The most site songs whose Banana key is remembered.
const MAX_SITE_KEYS: usize = 20_000;
/// The current song goes to the site once this much of it was heard, so a quick skip sends nothing.
const NOW_AFTER_MS: u64 = 10_000;
/// It is renewed this often while it plays. The site forgets it 3 minutes after the last time.
const NOW_EVERY: Duration = Duration::from_secs(60);
/// Requests hidden with "Not now" that are remembered.
const MAX_HIDDEN: usize = 200;

use crate::config::SITE;

/// Where the site is. Fixed when Banana is built: [`SITE`], or `BANANA_ACCOUNT_SITE` at build time. A `cdp-test` build
/// talks only to a server on this PC (`http://localhost:<port>` or `http://127.0.0.1:<port>`) named in the environment,
/// and to no site without one; it opens no browser and shows the connect address to the test instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub base: String,
    pub local: bool,
}

impl Site {
    pub fn from_build() -> Option<Self> {
        // Unit tests start the whole core thread. Without a site it reads no key and calls nobody.
        if cfg!(test) {
            return None;
        }
        if cfg!(feature = "cdp-test") {
            return std::env::var("BANANA_ACCOUNT_SITE")
                .ok()
                .and_then(|v| Self::local(&v));
        }
        Self::public(option_env!("BANANA_ACCOUNT_SITE").unwrap_or(SITE))
    }

    fn public(text: &str) -> Option<Self> {
        let host = text.strip_prefix("https://")?.trim_end_matches('/');
        let good = !host.is_empty()
            && host.len() <= 100
            && host
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
        good.then(|| Self {
            base: format!("https://{host}"),
            local: false,
        })
    }

    fn local(text: &str) -> Option<Self> {
        let rest = text
            .strip_prefix("http://localhost:")
            .or_else(|| text.strip_prefix("http://127.0.0.1:"))?;
        let port: u16 = rest.trim_end_matches('/').parse().ok()?;
        (port > 0).then(|| Self {
            base: format!("http://localhost:{port}"),
            local: true,
        })
    }
}

/// What this program adds to the two names in Credential Manager. Empty only in a normal build: those names must never
/// change, or an update signs everybody out.
fn credential_suffix() -> String {
    suffix_for(
        cfg!(test),
        cfg!(feature = "cdp-test"),
        std::env::var_os("BANANA_DATA_DIR").as_deref(),
    )
}

/// Unit tests and `cdp-test` builds never use Banana's own names. Two test copies with their own data folders each keep
/// their own key.
fn suffix_for(unit_test: bool, cdp_test: bool, data_dir: Option<&OsStr>) -> String {
    if unit_test {
        return ".Test.unit".to_owned();
    }
    if !cdp_test {
        return String::new();
    }
    let Some(dir) = data_dir else {
        return ".Test".to_owned();
    };
    // FNV-1a: a short, stable name for the folder, not a secret.
    let mut hash: u32 = 0x811c_9dc5;
    for byte in dir.to_string_lossy().bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    format!(".Test.{hash:08x}")
}

#[derive(Debug)]
pub enum AccountMsg {
    Page(PageRequest),
    Net(Done),
    /// A picture that was asked for, by its path on the site, or none when it didn't come.
    Picture(String, Option<Vec<u8>>),
}

/// What the page may ask. Everything in it is checked again here.
#[derive(Debug, PartialEq)]
pub enum PageRequest {
    Status,
    SignIn,
    Cancel,
    SignOut,
    Sync(bool),
    /// "Keep my account": no to a deletion somebody asked the website for.
    Keep,
    /// The answer to "Also add the songs you already like?", with those likes when the answer is yes.
    Old(bool, Vec<PageLike>),
    /// Some of those likes, when they don't fit one message. The last of them come with [`PageRequest::Old`].
    OldPart(Vec<PageLike>),
    Likes(Vec<PageLike>),
    /// Site likes the page is done with, by the site's song id: put in Banana's own lists, or with no place on this PC.
    Applied(Vec<String>),
    /// The PC's offset from UTC in minutes, from the page's clock.
    Tz(i16),
    /// The Friends view shows (and the window is visible), or not.
    Friends(bool),
    /// A friend request to what the listener typed. The host checks it.
    FriendAdd(String),
    FriendRemove(String),
    /// The page asked "sure?" first.
    FriendBlock(String),
    /// "Not now" on a request: hidden in the app, still on the site.
    FriendHide(String),
    /// The site in the browser: a person's page, or the friends page without one.
    Open(Option<String>),
    /// The Mash pop-up shows, or not: while it does, the list of friends is read.
    MashPopup(bool),
    /// "Start a Mash" or `+` for a friend.
    MashInvite(String),
    /// Join or Not now on an invite card, by the invite's id.
    MashJoin(String),
    MashNotNow(String),
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PageLike {
    title: String,
    artist: String,
    #[serde(default)]
    album: String,
    #[serde(default)]
    length_ms: Option<u32>,
    source: Source,
    #[serde(default, rename = "ref")]
    reference: Option<String>,
    liked: bool,
    /// Milliseconds since 1970, from the page. Ignored when it lies in the future.
    #[serde(default)]
    at: Option<u64>,
    /// A song from the PC: its library id, so the host can check where its title came from. Never sent on.
    #[serde(default)]
    local: Option<String>,
}

impl PageLike {
    fn song(&self) -> Option<Song> {
        Song::new(
            &self.title,
            &self.artist,
            Some(&self.album),
            self.length_ms,
            self.source,
            self.reference.as_deref(),
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    v: u16,
    id: u32,
    sender: String,
    op: String,
    payload: Payload,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    #[serde(rename = "do")]
    what: String,
    #[serde(default)]
    on: Option<bool>,
    #[serde(default)]
    changes: Option<Vec<PageLike>>,
    #[serde(default)]
    ids: Option<Vec<String>>,
    #[serde(default)]
    minutes: Option<i16>,
    #[serde(default)]
    handle: Option<String>,
    #[serde(default)]
    id: Option<String>,
}

/// The page's account frame in `body`, if it is one.
pub fn page_request(body: &str) -> Option<PageRequest> {
    if body.len() > 64 * 1024 || !body.contains("\"account\"") {
        return None;
    }
    let envelope: Envelope = serde_json::from_str(body).ok()?;
    if envelope.v != 1 || envelope.id == 0 || envelope.sender != "ui" || envelope.op != "account" {
        return None;
    }
    let Payload {
        what,
        on,
        changes,
        ids,
        minutes,
        handle,
        id,
    } = envelope.payload;
    let changes = changes.filter(|c| c.len() <= MAX_PAGE_CHANGES);
    // Friends' requests carry only a handle or a request id, and nothing else.
    if changes.is_none() && ids.is_none() && minutes.is_none() {
        let request = match (what.as_str(), on, handle, id) {
            ("friends", Some(on), None, None) => Some(PageRequest::Friends(on)),
            ("mashPopup", Some(on), None, None) => Some(PageRequest::MashPopup(on)),
            ("mashInvite", None, Some(handle), None) if friends::exact_handle(&handle) => {
                Some(PageRequest::MashInvite(handle))
            }
            ("mashJoin", None, None, Some(id)) if friends::request_id(&id) => {
                Some(PageRequest::MashJoin(id))
            }
            ("mashNotNow", None, None, Some(id)) if friends::request_id(&id) => {
                Some(PageRequest::MashNotNow(id))
            }
            ("friendAdd", None, Some(text), None) if text.len() <= 64 => {
                Some(PageRequest::FriendAdd(text))
            }
            ("friendRemove", None, Some(handle), None) if friends::exact_handle(&handle) => {
                Some(PageRequest::FriendRemove(handle))
            }
            ("friendBlock", None, Some(handle), None) if friends::exact_handle(&handle) => {
                Some(PageRequest::FriendBlock(handle))
            }
            ("friendHide", None, None, Some(id)) if friends::request_id(&id) => {
                Some(PageRequest::FriendHide(id))
            }
            ("open", None, handle, None) if handle.as_deref().is_none_or(friends::exact_handle) => {
                Some(PageRequest::Open(handle))
            }
            (_, _, None, None) => None,
            _ => return None,
        };
        if request.is_some() {
            return request;
        }
    } else if handle.is_some() || id.is_some() {
        return None;
    }
    match (what.as_str(), on, changes, ids, minutes) {
        ("status", None, None, None, None) => Some(PageRequest::Status),
        ("signIn", None, None, None, None) => Some(PageRequest::SignIn),
        ("cancel", None, None, None, None) => Some(PageRequest::Cancel),
        ("signOut", None, None, None, None) => Some(PageRequest::SignOut),
        ("sync", Some(on), None, None, None) => Some(PageRequest::Sync(on)),
        ("keep", None, None, None, None) => Some(PageRequest::Keep),
        ("old", Some(add), changes, None, None) => {
            Some(PageRequest::Old(add, changes.unwrap_or_default()))
        }
        ("oldPart", None, Some(changes), None, None) => Some(PageRequest::OldPart(changes)),
        ("likes", None, Some(changes), None, None) => Some(PageRequest::Likes(changes)),
        ("applied", None, None, Some(ids), None)
            if ids.len() <= INCOMING_PER_STATUS && ids.iter().all(|id| site_id(id)) =>
        {
            Some(PageRequest::Applied(ids))
        }
        ("tz", None, None, None, Some(minutes)) if (-840..=840).contains(&minutes) => {
            Some(PageRequest::Tz(minutes))
        }
        _ => None,
    }
}

/// The site's song ids: 1 to 32 of `a-z0-9`.
fn site_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// A like from the site that the page has not put in Banana's lists yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Incoming {
    song_id: String,
    song: Song,
    liked: bool,
    /// Banana's own key for a song it sent itself (`soundcloud:…`, `spotify:…`), so the page finds that song and not
    /// one with the same title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
}

/// What survives a restart, in `account.json`. The key is not in it.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    /// A short hash of the key this file belongs to. A file left from another key is not used.
    key_check: String,
    handle: String,
    name: String,
    sync: bool,
    /// The first merge after sign-in has run: from then on, unlikes from the site apply too.
    merged: bool,
    /// The listener answered "Also add the songs you already like?".
    asked_old: bool,
    cursor: Option<String>,
    book: LikeBook,
    outbox: Outbox,
    /// Banana's own name for each song the site named back.
    site_keys: BTreeMap<String, String>,
    incoming: Vec<Incoming>,
    /// Friend requests hidden with "Not now", by the site's id.
    hidden_requests: Vec<String>,
    /// Somebody asked the website to delete this account, and it will on this day: milliseconds since 1970, or 0 when
    /// the day couldn't be read.
    deletes_at: Option<u64>,
    /// "Keep my account" was pressed and the website doesn't know yet. It is sent until it does, also after a restart.
    keep: bool,
}

/// The kinds of call, so an answer finds its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Revoke,
    /// Cancels a key Banana got but doesn't keep. Its answer changes nothing.
    Discard,
    State,
    SetSync,
    /// `POST /me/keep`: the account stays.
    Keep,
    Plays,
    LikesUp,
    LikesDown,
    /// `PUT /me/now`: the song playing now.
    NowPut,
    /// `DELETE /me/now`.
    NowClear,
    FriendsNow,
    FriendsAll,
    FriendRequests,
    FriendAdd,
    FriendRemove,
    /// `PUT /me/blocks/{handle}`.
    FriendBlock,
    /// `PUT /me/open`: this Banana is open, with its invite key; the answer brings invites.
    MashOpen,
    /// `DELETE /me/open`.
    MashClose,
    /// `POST /me/invites`.
    MashInvite,
    /// `DELETE /me/invites/{handle}`.
    MashTakeBack,
}

impl Kind {
    /// The call tells the site something, so Banana doesn't end in the middle of it. The others only read.
    fn tells(self) -> bool {
        !matches!(
            self,
            Self::State
                | Self::LikesDown
                | Self::FriendsNow
                | Self::FriendsAll
                | Self::FriendRequests
        )
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    SignedOut,
    Waiting,
    SignedIn,
}

/// What went wrong, for the Settings row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Problem {
    Offline,
    TooOld,
    SignedOutOnSite,
    SignInFailed,
}

/// A deletion that waits, for the page: its day, and how far "Keep my account" got.
#[derive(Serialize)]
struct Deletion {
    from: u64,
    keep: &'static str,
}

/// The status the page shows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status<'a> {
    available: bool,
    state: &'static str,
    #[serde(skip_serializing_if = "str::is_empty")]
    handle: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    name: &'a str,
    sync: bool,
    history_paused: bool,
    waiting_plays: usize,
    dropped_plays: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<&'static str>,
    ask_old: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    deletion: Option<Deletion>,
    /// Only in test builds against a server on this PC, which open no browser.
    #[serde(skip_serializing_if = "Option::is_none")]
    connect_url: Option<&'a str>,
    likes_in: &'a [Incoming],
    /// Only while signed in with Sync on.
    #[serde(skip_serializing_if = "Option::is_none")]
    friends: Option<friends::Status<'a>>,
    /// Only while signed in with Sync on, in builds that have Mash.
    #[serde(skip_serializing_if = "Option::is_none")]
    mash: Option<mash::Status<'a>>,
    /// Test builds only: the play followed now and how much of it was heard, for the running-copy checks.
    #[serde(skip_serializing_if = "Option::is_none")]
    test_heard: Option<(bool, bool, u64)>,
    /// Test builds only: whether the site has the song playing now, and the last site page asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    test_now: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    test_opened: Option<&'a str>,
}

/// One time through the current song, while it is followed.
#[derive(Debug)]
struct Following {
    listen_play: u32,
    play: Play,
    heard: u64,
    /// What the site may hear of it as the song playing now. When it started stays here: the site doesn't use it.
    song: Song,
    playing: bool,
}

pub struct Account {
    site: Option<Site>,
    key_target: String,
    revoke_target: String,
    file: Option<PathBuf>,
    jobs: Option<mpsc::Sender<net::Job>>,
    phase: Phase,
    token: Option<Zeroizing<String>>,
    revoke: Option<Zeroizing<String>>,
    saved: Saved,
    history_paused: bool,
    problem: Option<Problem>,
    connect_url: Option<String>,
    busy: Option<Kind>,
    /// The sign-in that waits for the browser: its number and its own cancel switch.
    sign_in: Option<(u32, Arc<AtomicBool>)>,
    attempts: u32,
    /// Keys to cancel on the site that couldn't wait in Credential Manager because one already waits there.
    discard: Vec<Zeroizing<String>>,
    /// The library's paths, to tell a song named by its tags from one named after its file.
    paths: Option<Arc<Indexes>>,
    pages_in_a_row: u8,
    failures: usize,
    next_try: Option<Instant>,
    next_plays: Option<Instant>,
    next_likes_up: Option<Instant>,
    next_likes_down: Option<Instant>,
    next_state: Option<Instant>,
    sync_told: bool,
    /// The choice in the last call that tells the site about Sync.
    sync_sent: Option<bool>,
    /// The website said no to "Keep my account", so asking again is no use.
    keep_refused: bool,
    tracker: Option<ListenId>,
    following: Option<Following>,
    tz: i16,
    dirty: bool,
    last_save: Option<Instant>,
    shown: Option<String>,
    friends: Friends,
    pictures: Option<pictures::Pictures>,
    /// This person's own picture, as the site names it.
    picture: Option<String>,
    /// The site's "Show what you are listening to now" isn't "No one". Unknown until the state says so.
    share_now: bool,
    /// The play whose song the site has as playing now.
    now_shared: Option<u32>,
    next_now: Option<Instant>,
    /// The site refused the current song (409): none is sent until the next state answer.
    now_refused: bool,
    /// Test builds against a server on this PC open no browser: the address the page asked for.
    opened: Option<String>,
    /// The Friends view shows; the list is read while it or the Mash pop-up does.
    view_open: bool,
    mash: mash::Mash,
    /// Banana's server takes a Mash from this build (Listen together over the internet).
    mash_able: bool,
    /// A Mash runs here now, as host with a guest or as a guest.
    mash_busy: bool,
    /// A friend was invited while no Mash waited: one has to start.
    host_wish: bool,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Account")
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// A random UUID (version 4), from the system's random source.
fn uuid() -> Option<String> {
    let mut b = *banana_win32::random_bytes::<16>()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|byte| format!("{byte:02x}")).collect();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// What the site may hear of a song Banana plays: the PC's songs without any id, the services' songs with their public
/// song id. Add-on songs of another service are not sent.
pub fn song_of(song: &ListenSong) -> Option<Song> {
    let (source, reference) = match &song.identity {
        TrackIdentity::Local(_) => (Source::Pc, None),
        TrackIdentity::Catalog(id) => (Source::Apple, Some(id.as_str().to_owned())),
        // A song uploaded to the listener's own Apple Music library has whatever title Apple shows, which for an
        // untagged file is its name. It is never sent.
        TrackIdentity::LibraryUpload(_) => return None,
        TrackIdentity::SoundCloud(link) => (Source::Soundcloud, Some(link.as_str().to_owned())),
        TrackIdentity::Addon(track) if track.source() == "spotify" => (
            Source::Spotify,
            track.id().rsplit(':').next().map(str::to_owned),
        ),
        TrackIdentity::Addon(_) => return None,
    };
    Song::new(
        &song.title,
        &song.artist,
        song.album.as_deref(),
        song.duration_ms,
        source,
        reference.as_deref(),
    )
}

impl Account {
    pub fn new(
        back: mpsc::Sender<CoreMsg>,
        data_dir: Option<&Path>,
        paths: Option<Arc<Indexes>>,
    ) -> Self {
        let site = Site::from_build();
        let jobs = site
            .as_ref()
            .and_then(|site| net::start(site.clone(), back));
        let mut account = Self::blank(site, jobs, data_dir);
        account.paths = paths;
        if account.jobs.is_none() {
            return account;
        }
        account.revoke = read_text(&account.revoke_target);
        account.token = read_text(&account.key_target);
        if account.token.is_some() && account.revoke.as_deref() == account.token.as_deref() {
            // A sign-out whose key couldn't be deleted: it stays signed out.
            let _ = delete_key(&account.key_target);
            account.token = None;
        }
        if let Some(token) = &account.token {
            let check = key_check(token);
            account.saved = account.read_file();
            if account.saved.key_check != check {
                account.saved = Saved {
                    key_check: check,
                    ..Saved::default()
                };
            }
            account.phase = Phase::SignedIn;
            let now = Instant::now();
            account.next_state = Some(now);
            account.next_likes_down = Some(now);
            account.next_plays = Some(now);
            account.next_likes_up = Some(now);
            account.friends.next_requests = Some(now);
        }
        account
    }

    fn blank(
        site: Option<Site>,
        jobs: Option<mpsc::Sender<net::Job>>,
        data_dir: Option<&Path>,
    ) -> Self {
        let suffix = credential_suffix();
        Self {
            jobs,
            site,
            key_target: format!("{KEY_TARGET}{suffix}"),
            revoke_target: format!("{REVOKE_TARGET}{suffix}"),
            file: data_dir.map(|dir| dir.join(STATE_FILE)),
            phase: Phase::SignedOut,
            token: None,
            revoke: None,
            saved: Saved::default(),
            history_paused: false,
            problem: None,
            connect_url: None,
            busy: None,
            sign_in: None,
            attempts: 0,
            discard: Vec::new(),
            paths: None,
            pages_in_a_row: 0,
            failures: 0,
            next_try: None,
            next_plays: None,
            next_likes_up: None,
            next_likes_down: None,
            next_state: None,
            sync_told: true,
            sync_sent: None,
            keep_refused: false,
            tracker: None,
            following: None,
            tz: 0,
            dirty: false,
            last_save: None,
            shown: None,
            friends: Friends::default(),
            pictures: None,
            picture: None,
            share_now: false,
            now_shared: None,
            next_now: None,
            now_refused: false,
            opened: None,
            view_open: false,
            mash: mash::Mash::default(),
            mash_able: false,
            mash_busy: false,
            host_wish: false,
        }
    }

    fn available(&self) -> bool {
        self.jobs.is_some()
    }

    fn read_file(&self) -> Saved {
        let Some(file) = &self.file else {
            return Saved::default();
        };
        let Ok(text) = fs::read_to_string(file) else {
            return Saved::default();
        };
        let mut saved: Saved = serde_json::from_str(&text).unwrap_or_default();
        // The outbox goes through its own checks and limits again, as for any file edited by hand.
        saved.outbox = Outbox::from_json(&serde_json::to_string(&saved.outbox).unwrap_or_default());
        saved
            .incoming
            .retain(|i| site_id(&i.song_id) && i.song.checked().is_some());
        saved.incoming.truncate(MAX_INCOMING);
        saved
    }

    fn save(&mut self, now: Instant, force: bool) {
        if !self.dirty
            || (!force
                && self
                    .last_save
                    .is_some_and(|at| now.duration_since(at) < SAVE_EVERY))
        {
            return;
        }
        let Some(file) = &self.file else {
            return;
        };
        self.dirty = false;
        self.last_save = Some(now);
        if self.phase != Phase::SignedIn {
            let _ = fs::remove_file(file);
            return;
        }
        let Ok(text) = serde_json::to_string(&self.saved) else {
            return;
        };
        let part = file.with_extension("json.part");
        if fs::write(&part, text).is_ok() {
            let _ = fs::rename(&part, file);
        }
    }

    fn signed_in(&self) -> bool {
        self.phase == Phase::SignedIn && self.token.is_some()
    }

    /// Plays are counted and sent only while signed in, with Sync on and history not paused on the site.
    fn counting(&self) -> bool {
        self.signed_in() && self.saved.sync && !self.history_paused
    }

    /// The song the site may show friends as playing now: while counting, when the site's setting allows it, playing,
    /// and heard for 10 seconds.
    fn now_song(&self) -> Option<&Following> {
        let following = self.following.as_ref()?;
        (self.counting()
            && self.share_now
            && !self.now_refused
            && following.playing
            && following.heard >= NOW_AFTER_MS)
            .then_some(following)
    }

    pub fn handle(&mut self, message: AccountMsg, router: &mut Router) {
        match message {
            AccountMsg::Page(request) => self.page(request, router),
            AccountMsg::Net(done) => self.done(done, router),
            AccountMsg::Picture(path, bytes) => {
                if let Some(pictures) = &mut self.pictures {
                    pictures.arrived(&path, bytes, Instant::now());
                }
            }
        }
        self.shown = None;
    }

    fn page(&mut self, request: PageRequest, router: &mut Router) {
        if !self.available() {
            return;
        }
        let now = Instant::now();
        match request {
            PageRequest::Status => {}
            PageRequest::Tz(minutes) => self.tz = minutes,
            PageRequest::SignIn if self.phase == Phase::SignedOut => {
                self.problem = None;
                self.phase = Phase::Waiting;
                self.attempts = self.attempts.wrapping_add(1);
                let cancel = Arc::new(AtomicBool::new(false));
                self.sign_in = Some((self.attempts, Arc::clone(&cancel)));
                self.send(net::Job::SignIn {
                    attempt: self.attempts,
                    cancel,
                });
            }
            PageRequest::SignIn => {}
            PageRequest::Cancel if self.phase == Phase::Waiting => {
                self.stop_sign_in();
                self.phase = Phase::SignedOut;
            }
            PageRequest::Cancel => {}
            PageRequest::SignOut => self.sign_out(router, true),
            PageRequest::Sync(on) if self.signed_in() => {
                self.saved.sync = on;
                if !on {
                    // Plays that wait go: they were heard for a site that may not hear of them now. Like changes made
                    // before stay and go when Sync is on again; none are made while it is off.
                    self.saved.outbox.clear_plays();
                    self.following = None;
                }
                self.sync_told = false;
                self.dirty = true;
                self.save(now, true);
            }
            PageRequest::Sync(_) => {}
            // Also with Sync off: the listener asks for this call. Pressed again, it doesn't wait for the next try.
            PageRequest::Keep if self.signed_in() && self.saved.deletes_at.is_some() => {
                self.saved.keep = true;
                self.keep_refused = false;
                self.next_try = None;
                self.dirty = true;
                self.save(now, true);
            }
            PageRequest::Keep => {}
            // With Sync off the question waits: nothing could be added now.
            PageRequest::Old(add, likes) if self.signed_in() && self.saved.sync => {
                self.saved.asked_old = true;
                if add {
                    self.likes(likes, now);
                }
                self.dirty = true;
                // The last part of the old likes: on disk with the answer, so the question is gone only when they are safe.
                self.save(now, true);
            }
            PageRequest::Old(..) => {}
            // Not written at once: that would be the whole file for every part. `step` writes it every few seconds, and
            // until the last part is saved with the answer, the question comes again.
            PageRequest::OldPart(likes) => self.likes(likes, now),
            PageRequest::Likes(likes) => {
                // On disk before the like itself is. A full batch comes from many likes at once: the last batch saves them
                // all.
                let last = likes.len() < MAX_PAGE_CHANGES;
                self.likes(likes, now);
                if last {
                    self.save(now, true);
                }
            }
            PageRequest::Applied(ids) => {
                self.saved.incoming.retain(|i| !ids.contains(&i.song_id));
                self.dirty = true;
            }
            PageRequest::Friends(on) => {
                self.view_open = on;
                self.friends
                    .set_open(self.view_open || self.mash.popup, now);
            }
            PageRequest::MashPopup(on) => {
                self.mash.popup = on && self.mash_able;
                self.friends
                    .set_open(self.view_open || self.mash.popup, now);
            }
            PageRequest::MashInvite(handle)
                if self.signed_in() && self.saved.sync && self.mash_able && !self.mash_busy =>
            {
                if self.mash.want(handle, now) {
                    self.host_wish = true;
                }
            }
            PageRequest::MashInvite(_) => {}
            PageRequest::MashJoin(id) => self.mash.join(&id, now),
            PageRequest::MashNotNow(id) => self.mash.not_now(&id, now),
            PageRequest::FriendAdd(text) if self.signed_in() && self.saved.sync => {
                match friends::handle(&text) {
                    None => self.friends.tell(Note::NoOne, None),
                    Some(handle) => self.friend_op(Op::Add(handle)),
                }
            }
            PageRequest::FriendRemove(handle) if self.signed_in() && self.saved.sync => {
                self.friend_op(Op::Remove(handle));
            }
            PageRequest::FriendBlock(handle) if self.signed_in() && self.saved.sync => {
                self.friend_op(Op::CheckBlock(handle));
            }
            PageRequest::FriendAdd(_)
            | PageRequest::FriendRemove(_)
            | PageRequest::FriendBlock(_) => {}
            PageRequest::FriendHide(id) if self.signed_in() => {
                let hidden = &mut self.saved.hidden_requests;
                if !hidden.contains(&id) {
                    if hidden.len() >= MAX_HIDDEN {
                        hidden.remove(0);
                    }
                    hidden.push(id);
                    self.dirty = true;
                }
            }
            PageRequest::FriendHide(_) => {}
            PageRequest::Open(handle) if self.signed_in() => {
                let Some(site) = &self.site else {
                    return;
                };
                let url = match handle {
                    Some(handle) => format!("{}/u/{handle}", site.base),
                    None => format!("{}/friends", site.base),
                };
                if site.local {
                    self.opened = Some(url);
                } else {
                    let _ = banana_win32::open_https_url(&url);
                }
            }
            PageRequest::Open(_) => {}
        }
    }

    fn friend_op(&mut self, op: Op) {
        if self.friends.ops.len() < friends::MAX_OPS {
            self.friends.ops.push_back(op);
        } else {
            self.friends.tell(Note::SlowDown, None);
        }
    }

    /// Likes and unlikes made in Banana.
    fn likes(&mut self, likes: Vec<PageLike>, now: Instant) {
        if !self.signed_in() || !self.saved.sync {
            return;
        }
        let wall = now_ms();
        for like in likes {
            let Some(song) = like.song() else {
                continue;
            };
            if song.source == Source::Pc
                && !like
                    .local
                    .as_deref()
                    .and_then(|id| LocalId::parse(id).ok())
                    // The page's whole title: the song's is cut to 200 characters, a file name may be longer.
                    .is_some_and(|id| self.tagged(&id, &like.title))
            {
                continue;
            }
            let Some(op) = uuid() else {
                continue;
            };
            let at = like.at.filter(|at| *at <= wall).unwrap_or(wall);
            let change = self.saved.book.local(op, song, like.liked, at);
            self.saved.outbox.push_like(change);
            self.dirty = true;
        }
        self.next_likes_up = Some(
            self.next_likes_up
                .map_or(now + SEND_AFTER, |at| at.min(now + SEND_AFTER)),
        );
    }

    fn send(&mut self, job: net::Job) {
        if let Some(jobs) = &self.jobs {
            if let Some(kind) = job.kind() {
                self.busy = Some(kind);
            }
            let _ = jobs.send(job);
        }
    }

    /// Sign-out here (`ask_site`) cancels the key on the site too; a sign-out the site already made does not. What
    /// waited belonged to that account and goes.
    fn sign_out(&mut self, router: &mut Router, ask_site: bool) {
        if let Some(id) = self.tracker.take() {
            router.stop_listening(id);
        }
        self.following = None;
        if let Some(token) = self.token.take() {
            let _ = delete_key(&self.key_target);
            if ask_site {
                self.cancel_on_site(token);
            }
        }
        self.stop_sign_in();
        // The next account starts its own times.
        self.next_plays = None;
        self.next_likes_up = None;
        self.next_likes_down = None;
        self.next_state = None;
        // Revoking the key clears the song playing now on the site, and that this Banana is open.
        self.friends = Friends::default();
        self.picture = None;
        self.mash.reset();
        self.host_wish = false;
        self.share_now = false;
        self.now_shared = None;
        self.next_now = None;
        self.now_refused = false;
        self.phase = Phase::SignedOut;
        self.saved = Saved::default();
        self.keep_refused = false;
        self.history_paused = false;
        self.connect_url = None;
        self.dirty = true;
        self.save(Instant::now(), true);
    }

    /// Whether a song from the PC has a title of its own. The library names a song without a title tag after its file,
    /// and a file name may say anything, so such a song is never sent. Without the library's paths nothing is sent.
    fn tagged(&self, id: &LocalId, title: &str) -> bool {
        self.paths
            .as_ref()
            .and_then(|paths| paths.resolve(id))
            .is_some_and(|path| has_own_title(&path, title))
    }

    /// Stops the sign-in that waits for the browser, if there is one. Only that attempt's own switch is set.
    fn stop_sign_in(&mut self) {
        if let Some((_, cancel)) = self.sign_in.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        self.connect_url = None;
    }

    /// Whether `attempt` is the sign-in that waits now. An older one's news is out of date.
    fn current_sign_in(&self, attempt: u32) -> bool {
        self.phase == Phase::Waiting && self.sign_in.as_ref().is_some_and(|(id, _)| *id == attempt)
    }

    /// A key Banana won't keep is cancelled on the site, so it doesn't stay valid there. The first waits in Credential
    /// Manager, so a quit doesn't lose it; any further one waits in memory.
    fn cancel_on_site(&mut self, token: Zeroizing<String>) {
        if self.revoke.is_none() {
            let _ = write_key(
                &self.revoke_target,
                "Banana account sign-out",
                token.as_bytes(),
            );
            self.revoke = Some(token);
        } else if self.discard.len() < 8 {
            self.discard.push(token);
        }
    }

    fn done(&mut self, done: Done, router: &mut Router) {
        let now = Instant::now();
        match done {
            Done::Connect { attempt, url } => {
                if self.current_sign_in(attempt) {
                    self.connect_url = self.site.as_ref().filter(|s| s.local).map(|_| url);
                }
            }
            Done::SignedIn {
                attempt,
                token,
                handle,
                name,
            } => {
                if !self.current_sign_in(attempt) {
                    // Cancelled, or another attempt took its place: the site gave a key nobody waits for.
                    self.cancel_on_site(token);
                    return;
                }
                self.sign_in = None;
                self.connect_url = None;
                if write_key(&self.key_target, "Banana account", token.as_bytes()).is_err() {
                    self.phase = Phase::SignedOut;
                    self.problem = Some(Problem::SignInFailed);
                    self.cancel_on_site(token);
                    return;
                }
                let check = key_check(&token);
                self.token = Some(token);
                self.phase = Phase::SignedIn;
                self.saved = Saved {
                    key_check: check,
                    handle,
                    name,
                    sync: true,
                    ..Saved::default()
                };
                self.problem = None;
                self.sync_told = false;
                self.next_state = Some(now);
                self.next_likes_down = Some(now);
                self.friends.next_requests = Some(now);
                self.dirty = true;
            }
            Done::SignInFailed { attempt } => {
                if self.current_sign_in(attempt) {
                    self.sign_in = None;
                    self.connect_url = None;
                    self.phase = Phase::SignedOut;
                    self.problem = Some(Problem::SignInFailed);
                }
            }
            Done::Answer {
                kind,
                status,
                body,
                etag,
            } => {
                self.busy = None;
                self.answer(kind, status, &body, etag, router, now);
            }
        }
    }

    fn failed(&mut self, now: Instant) {
        let wait = BACKOFF.get(self.failures).copied().unwrap_or(LONGEST_WAIT);
        self.failures += 1;
        self.next_try = Some(now + wait);
        self.problem = Some(Problem::Offline);
    }

    fn answer(
        &mut self,
        kind: Kind,
        status: u16,
        body: &str,
        etag: Option<String>,
        router: &mut Router,
        now: Instant,
    ) {
        if kind == Kind::Revoke {
            // Done, or the site no longer knows the key: either way it's over.
            if matches!(status, 200..=299 | 401) {
                let _ = delete_key(&self.revoke_target);
                self.revoke = None;
            } else {
                self.failed(now);
            }
            return;
        }
        if kind == Kind::Discard {
            // The key sent is the first; one added while the call was out waits behind it.
            if matches!(status, 200..=299 | 401) && !self.discard.is_empty() {
                self.discard.remove(0);
            } else if !matches!(status, 200..=299 | 401) {
                self.failed(now);
            }
            return;
        }
        if !self.signed_in() {
            return;
        }
        if kind == Kind::FriendBlock && status == 401 {
            // A site from before the app could block says this to any key. The state call tells whether this one still
            // counts, so nobody is signed out by asking to block.
            self.next_state = Some(now);
            return self.friend_answer(kind, status, body, etag, now);
        }
        if !matches!(status, 401 | 426)
            && matches!(
                kind,
                Kind::NowPut
                    | Kind::NowClear
                    | Kind::FriendsNow
                    | Kind::FriendsAll
                    | Kind::FriendRequests
                    | Kind::FriendAdd
                    | Kind::FriendRemove
                    | Kind::FriendBlock
                    | Kind::MashOpen
                    | Kind::MashClose
                    | Kind::MashInvite
                    | Kind::MashTakeBack
            )
        {
            // These never wait for a retry: a song or a list shown late would be wrong, and a friend change is the
            // listener's to try again.
            return self.friend_answer(kind, status, body, etag, now);
        }
        match status {
            200..=299 => {}
            401 => {
                self.sign_out(router, false);
                self.problem = Some(Problem::SignedOutOnSite);
                return;
            }
            426 => {
                self.problem = Some(Problem::TooOld);
                self.next_try = Some(now + LONGEST_WAIT);
                return;
            }
            410 if kind == Kind::LikesDown => {
                // The site forgot changes this old: read everything again, adding only.
                self.saved.cursor = None;
                self.saved.merged = false;
                self.next_likes_down = Some(now);
                self.dirty = true;
                return;
            }
            // A batch the site can't read at all, or too big, would block every later call: it goes.
            400 | 413 if kind == Kind::Plays => {
                let batch: Vec<String> = self
                    .saved
                    .outbox
                    .plays_batch()
                    .into_iter()
                    .map(|p| p.id)
                    .collect();
                self.saved.outbox.confirm_plays(&batch);
                self.dirty = true;
                return;
            }
            400 | 413 if kind == Kind::LikesUp => {
                let batch: Vec<String> = self
                    .saved
                    .outbox
                    .likes_batch()
                    .into_iter()
                    .map(|c| c.op_id)
                    .collect();
                self.saved.outbox.confirm_likes(&batch);
                self.dirty = true;
                return;
            }
            // Asked again it would say the same, and hold every other call back. The page says to use the website.
            400..=499 if kind == Kind::Keep && !matches!(status, 408 | 429) => {
                self.saved.keep = false;
                self.keep_refused = true;
                self.dirty = true;
                return;
            }
            _ => return self.failed(now),
        }
        self.failures = 0;
        self.next_try = None;
        if self.problem == Some(Problem::Offline) {
            self.problem = None;
        }
        let value: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        if let Some(paused) = value
            .get("historyPaused")
            .and_then(serde_json::Value::as_bool)
        {
            self.set_history_paused(paused);
        }
        match kind {
            Kind::Revoke
            | Kind::Discard
            | Kind::NowPut
            | Kind::NowClear
            | Kind::FriendsNow
            | Kind::FriendsAll
            | Kind::FriendRequests
            | Kind::FriendAdd
            | Kind::FriendRemove
            | Kind::FriendBlock
            | Kind::MashOpen
            | Kind::MashClose
            | Kind::MashInvite
            | Kind::MashTakeBack => {}
            Kind::Keep => {
                self.saved.keep = false;
                self.saved.deletes_at = None;
                self.dirty = true;
            }
            Kind::State | Kind::SetSync => {
                self.saved.deletes_at = value.get("deletion").filter(|d| d.is_object()).map(|d| {
                    d.get("from")
                        .and_then(serde_json::Value::as_str)
                        .and_then(parse_iso_ms)
                        .unwrap_or(0)
                });
                if self.saved.deletes_at.is_none() {
                    self.saved.keep = false;
                    self.keep_refused = false;
                }
                if kind == Kind::SetSync {
                    // Switched again while the call was out: the site gets the newer choice next.
                    self.sync_told = self.sync_sent.take() == Some(self.saved.sync);
                }
                // Only "everyone" and "friends" let the song playing now go; anything else, or none, keeps it here.
                self.share_now = matches!(
                    value
                        .get("listeningNow")
                        .and_then(serde_json::Value::as_str),
                    Some("everyone" | "friends")
                );
                self.now_refused = false;
                if let Some(handle) = value.get("handle").and_then(serde_json::Value::as_str) {
                    self.saved.handle = handle.chars().take(40).collect();
                }
                if value.get("picture").is_some() {
                    self.picture = pictures::of(Some(&value));
                }
                if let Some(name) = value.get("name").and_then(serde_json::Value::as_str) {
                    self.saved.name = name.chars().take(80).collect();
                }
                self.next_state = Some(now + STATE_EVERY);
                self.dirty = true;
            }
            Kind::Plays => {
                let ids: Vec<String> = ["accepted", "duplicate", "refused"]
                    .iter()
                    .filter_map(|k| value.get(*k).and_then(serde_json::Value::as_array))
                    .flatten()
                    .filter_map(|v| {
                        v.as_str()
                            .or_else(|| v.get("id").and_then(serde_json::Value::as_str))
                    })
                    .map(str::to_owned)
                    .collect();
                let before = self.saved.outbox.waiting_plays();
                self.saved.outbox.confirm_plays(&ids);
                let after = self.saved.outbox.waiting_plays();
                // An answer that confirms none of them is not asked again right away.
                self.next_plays = (after > 0).then_some(if after < before {
                    now
                } else {
                    now + LONGEST_WAIT
                });
                self.dirty = true;
            }
            Kind::LikesUp => {
                let mut done = Vec::new();
                let sent = self.saved.outbox.likes_batch();
                for result in value
                    .get("results")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let Some(op) = result.get("opId").and_then(serde_json::Value::as_str) else {
                        continue;
                    };
                    done.push(op.to_owned());
                    if let (Some(song_id), Some(change)) = (
                        result
                            .get("songId")
                            .and_then(serde_json::Value::as_str)
                            .filter(|id| site_id(id)),
                        sent.iter().find(|c| c.op_id == op),
                    ) && (self.saved.site_keys.len() < MAX_SITE_KEYS
                        || self.saved.site_keys.contains_key(song_id))
                    {
                        self.saved
                            .site_keys
                            .insert(song_id.to_owned(), change.song.key());
                    }
                }
                let before = self.saved.outbox.waiting_likes();
                self.saved.outbox.confirm_likes(&done);
                let after = self.saved.outbox.waiting_likes();
                self.next_likes_up = (after > 0).then_some(if after < before {
                    now
                } else {
                    now + LONGEST_WAIT
                });
                self.next_likes_down = Some(now);
                self.dirty = true;
            }
            Kind::LikesDown => self.likes_down(&value, now),
        }
    }

    /// Answers to the song playing now and to Friends.
    fn friend_answer(
        &mut self,
        kind: Kind,
        status: u16,
        body: &str,
        etag: Option<String>,
        now: Instant,
    ) {
        let ok = (200..=299).contains(&status);
        let value = || serde_json::from_str::<serde_json::Value>(body).unwrap_or_default();
        let friends = &mut self.friends;
        match kind {
            Kind::NowPut if status == 409 => {
                // "Pause history" or "No one" on the site, or Sync off there: it hears no song until the state changes.
                self.now_refused = true;
                self.now_shared = None;
                self.next_now = None;
            }
            Kind::MashInvite if !ok => self.mash.invite_failed(),
            Kind::MashOpen => {
                let me = self.saved.handle.clone();
                self.mash.opened(status, body, &me, self.mash_busy, now);
                // Also in the no to someone who hides being online, but not in a missing or busy site's answer.
                if ok || matches!(status, 404 | 409) {
                    friends.changed(&value(), now);
                }
            }
            Kind::FriendsNow => {
                if status == 200 {
                    self.mash.take_online(&value());
                }
                friends.take_now(status, value, etag, now);
                if friends.list.is_empty() && friends.etag.is_none() && friends.offline {
                    self.mash.forget_online();
                }
                let wait = if status == 429 {
                    2 * friends::LIST_EVERY
                } else {
                    friends::LIST_EVERY
                };
                friends.next_list = friends.open.then_some(now + wait);
            }
            Kind::FriendsAll => {
                let block = match friends.ops.front() {
                    Some(Op::CheckBlock(handle)) => Some((handle.clone(), friends.name_of(handle))),
                    _ => None,
                };
                if status == 200 {
                    friends.take_all(&value());
                }
                if let Some((handle, name)) = block {
                    friends.ops.pop_front();
                    if status != 200 {
                        friends.tell(friends::note_for(status, body), None);
                    } else if friends.all.iter().any(|f| f.handle == handle) {
                        friends.ops.push_front(Op::Block(handle));
                    } else {
                        friends.tell(Note::NotBlocked, Some(name));
                    }
                }
                friends.next_all = friends.open.then_some(now + friends.next_read(status));
            }
            Kind::FriendRequests => {
                if status == 200 {
                    friends.incoming = friends::parse_requests(&value());
                    if friends.incoming.len() < friends::MAX_REQUESTS {
                        // A hidden request that the site no longer has is forgotten.
                        let incoming = &friends.incoming;
                        self.saved
                            .hidden_requests
                            .retain(|id| incoming.iter().any(|r| &r.id == id));
                        self.dirty = true;
                    }
                }
                friends.next_requests = Some(
                    now + if friends.open {
                        friends.next_read(status)
                    } else {
                        STATE_EVERY
                    },
                );
            }
            Kind::FriendAdd | Kind::FriendRemove | Kind::FriendBlock => {
                let op = friends.ops.pop_front();
                match (op, ok) {
                    (Some(Op::Add(_)), true) => friends.tell(Note::Sent, None),
                    (Some(Op::Remove(handle)), true) => friends.gone(&handle, now),
                    (Some(Op::Block(handle)), true) => {
                        let name = friends.name_of(&handle);
                        friends.gone(&handle, now);
                        friends.tell(Note::Blocked, Some(name));
                    }
                    (_, true) => {}
                    (_, false) => friends.tell(friends::note_for(status, body), None),
                }
            }
            _ => {}
        }
    }

    fn set_history_paused(&mut self, paused: bool) {
        if paused && !self.history_paused {
            // Plays from a paused time would show up later.
            self.saved.outbox.clear_plays();
            self.following = None;
            self.dirty = true;
        }
        self.history_paused = paused;
    }

    fn likes_down(&mut self, value: &serde_json::Value, now: Instant) {
        let first = !self.saved.merged;
        let changes = value
            .get("changes")
            .and_then(serde_json::Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if self.saved.incoming.len() + changes.len() > MAX_INCOMING {
            // No room for all of them: none is taken, the cursor stays, and the page is asked again once it caught up.
            self.next_likes_down = Some(now + SEND_AFTER);
            return;
        }
        for change in changes {
            let Some(song_id) = change
                .get("songId")
                .and_then(serde_json::Value::as_str)
                .filter(|id| site_id(id))
            else {
                continue;
            };
            let Some(liked) = change.get("liked").and_then(serde_json::Value::as_bool) else {
                continue;
            };
            let at = change
                .get("at")
                .and_then(serde_json::Value::as_str)
                .and_then(parse_iso_ms)
                .unwrap_or(0);
            let Some(song) = change.get("song").and_then(site_song) else {
                continue;
            };
            let own = self.saved.site_keys.get(song_id).cloned();
            let key = own.clone().unwrap_or_else(|| song.key());
            if self
                .saved
                .book
                .remote_keyed(key, song_id, liked, at, first)
                .is_some()
            {
                self.saved.incoming.retain(|i| i.song_id != song_id);
                self.saved.incoming.push(Incoming {
                    song_id: song_id.to_owned(),
                    song,
                    liked,
                    key: own,
                });
            }
        }
        if let Some(cursor) = value
            .get("cursor")
            .and_then(serde_json::Value::as_str)
            .filter(|c| c.len() <= 200)
        {
            self.saved.cursor = Some(cursor.to_owned());
        }
        let more = value
            .get("more")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if !more {
            self.saved.merged = true;
        }
        self.pages_in_a_row = if more { self.pages_in_a_row + 1 } else { 0 };
        self.next_likes_down = Some(match (more, self.pages_in_a_row >= PAGES_IN_A_ROW) {
            (false, _) => now + LIKES_EVERY,
            (true, false) => now,
            (true, true) => {
                self.pages_in_a_row = 0;
                now + SEND_AFTER
            }
        });
        self.dirty = true;
    }

    /// The next moment [`Account::step`] has a call to start: only what it would really start then, and nothing while a
    /// call is out, whose answer wakes the core thread by itself. Plays are followed on the core thread's own tick.
    pub fn wake(&self, now: Instant) -> Option<Instant> {
        if self.busy.is_some() || !self.available() {
            return None;
        }
        let at = self.next_call(now)?;
        Some(
            self.next_try
                .map_or(at, |next_try| at.max(next_try))
                .max(now),
        )
    }

    /// When the next call is due, by the same rules as [`Account::step`], ignoring the wait after a failure.
    fn next_call(&self, now: Instant) -> Option<Instant> {
        if self.revoke.is_some() || !self.discard.is_empty() {
            return Some(now);
        }
        if !self.signed_in() {
            return None;
        }
        let want = self.now_song().map(|f| f.listen_play);
        if self.saved.keep || !self.sync_told || (want.is_none() && self.now_shared.is_some()) {
            return Some(now);
        }
        let mut due = Vec::new();
        if self.saved.sync {
            if want.is_some() {
                due.push(if want == self.now_shared {
                    self.next_now
                } else {
                    Some(now)
                });
            }
            if !self.friends.ops.is_empty() {
                due.push(Some(now));
            }
            if self.friends.open {
                due.push(self.friends.next_list);
                due.push(self.friends.next_all);
            }
            if self.mash_able {
                due.push(self.mash.due(now));
            }
            due.push(self.friends.next_requests);
            due.push(self.next_state);
            due.push(
                self.next_plays
                    .filter(|_| self.saved.outbox.waiting_plays() > 0 && !self.history_paused),
            );
            due.push(
                self.next_likes_up
                    .filter(|_| self.saved.outbox.waiting_likes() > 0),
            );
            due.push(self.next_likes_down.filter(|_| self.room_for_site_page()));
        }
        due.into_iter().flatten().min()
    }

    /// Whether a whole page of site likes fits behind those the page hasn't taken yet.
    fn room_for_site_page(&self) -> bool {
        self.saved.incoming.len() + SITE_PAGE <= MAX_INCOMING
    }

    /// Follows the current song and starts the next call that is due.
    pub fn step(&mut self, router: &mut Router, now: Instant) {
        if !self.available() {
            return;
        }
        self.follow(router);
        self.save(now, false);
        if self.busy.is_some() || self.next_try.is_some_and(|at| at > now) {
            return;
        }
        self.next_try = None;
        if let Some(token) = &self.revoke {
            let token = token.clone();
            return self.send(net::Job::call(
                Kind::Revoke,
                "POST",
                "/api/v1/device/revoke",
                None,
                token,
            ));
        }
        if let Some(token) = self.discard.first() {
            let token = token.clone();
            return self.send(net::Job::call(
                Kind::Discard,
                "POST",
                "/api/v1/device/revoke",
                None,
                token,
            ));
        }
        let Some(token) = self.token.clone() else {
            return;
        };
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= now);
        // Before anything else, also with Sync off: without it the account would be deleted.
        if self.saved.keep {
            return self.send(net::Job::call(
                Kind::Keep,
                "POST",
                "/api/v1/me/keep",
                None,
                token,
            ));
        }
        // A song that stopped, or may not be shown any more, is cleared first, also when Sync was just turned off.
        let want = self.now_song().map(|f| f.listen_play);
        if want.is_none() && self.now_shared.take().is_some() {
            self.next_now = None;
            return self.send(net::Job::call(
                Kind::NowClear,
                "DELETE",
                "/api/v1/me/now",
                None,
                token,
            ));
        }
        if !self.sync_told {
            self.sync_sent = Some(self.saved.sync);
            return self.send(net::Job::call(
                Kind::SetSync,
                "PUT",
                "/api/v1/device/state",
                Some(self.sync_body()),
                token,
            ));
        }
        // With Sync off the site hears nothing from this PC, also no state call.
        if due(self.next_state) && self.saved.sync {
            return self.send(net::Job::call(
                Kind::State,
                "GET",
                "/api/v1/device/state",
                None,
                token,
            ));
        }
        if !self.saved.sync {
            return;
        }
        if let Some(following) = self.now_song()
            && (want != self.now_shared || due(self.next_now))
        {
            let body = serde_json::json!({ "song": following.song }).to_string();
            self.now_shared = want;
            self.next_now = Some(now + NOW_EVERY);
            return self.send(net::Job::call(
                Kind::NowPut,
                "PUT",
                "/api/v1/me/now",
                Some(body),
                token,
            ));
        }
        if let Some(op) = self.friends.ops.front() {
            let job = match op {
                Op::Add(handle) => net::Job::call(
                    Kind::FriendAdd,
                    "POST",
                    "/api/v1/me/friends/requests",
                    Some(serde_json::json!({ "handle": handle }).to_string()),
                    token,
                ),
                // A handle is only `a-z 0-9 _ -`, so it goes in the path as it is.
                Op::Remove(handle) => net::Job::call(
                    Kind::FriendRemove,
                    "DELETE",
                    &format!("/api/v1/me/friends/{handle}"),
                    None,
                    token,
                ),
                Op::CheckBlock(_) => {
                    self.friends.last_all = Some(now);
                    net::Job::call(Kind::FriendsAll, "GET", "/api/v1/me/friends", None, token)
                }
                Op::Block(handle) => net::Job::call(
                    Kind::FriendBlock,
                    "PUT",
                    &format!("/api/v1/me/blocks/{handle}"),
                    None,
                    token,
                ),
            };
            return self.send(job);
        }
        if self.mash_able
            && let Some(call) = self.mash.next_call(&self.saved.handle, now)
        {
            let job = match call {
                mash::Call::Open(body) => {
                    net::Job::call(Kind::MashOpen, "PUT", "/api/v1/me/open", Some(body), token)
                }
                mash::Call::Close => {
                    net::Job::call(Kind::MashClose, "DELETE", "/api/v1/me/open", None, token)
                }
                mash::Call::Invite(body) => net::Job::call(
                    Kind::MashInvite,
                    "POST",
                    "/api/v1/me/invites",
                    Some(body),
                    token,
                ),
                // A handle is only `a-z 0-9 _ -`, so it goes in the path as it is.
                mash::Call::TakeBack(handle) => net::Job::call(
                    Kind::MashTakeBack,
                    "DELETE",
                    &format!("/api/v1/me/invites/{handle}"),
                    None,
                    token,
                ),
            };
            return self.send(job);
        }
        if self.friends.open && due(self.friends.next_list) {
            self.friends.next_list = None;
            self.friends.last_list = Some(now);
            let etag = self.friends.etag.clone();
            return self.send(
                net::Job::call(
                    Kind::FriendsNow,
                    "GET",
                    "/api/v1/me/friends/now",
                    None,
                    token,
                )
                .with_etag(etag),
            );
        }
        if due(self.friends.next_requests) {
            self.friends.next_requests = None;
            self.friends.last_requests = Some(now);
            return self.send(net::Job::call(
                Kind::FriendRequests,
                "GET",
                "/api/v1/me/friends/requests",
                None,
                token,
            ));
        }
        if self.friends.open && due(self.friends.next_all) {
            self.friends.next_all = None;
            self.friends.last_all = Some(now);
            return self.send(net::Job::call(
                Kind::FriendsAll,
                "GET",
                "/api/v1/me/friends",
                None,
                token,
            ));
        }
        if due(self.next_plays) && self.saved.outbox.waiting_plays() > 0 && !self.history_paused {
            let plays: Vec<serde_json::Value> = self
                .saved
                .outbox
                .plays_batch()
                .iter()
                .map(play_json)
                .collect();
            let body = serde_json::Value::Array(plays).to_string();
            return self.send(net::Job::call(
                Kind::Plays,
                "POST",
                "/api/v1/me/plays",
                Some(body),
                token,
            ));
        }
        if due(self.next_likes_up) && self.saved.outbox.waiting_likes() > 0 {
            let likes: Vec<serde_json::Value> = self
                .saved
                .outbox
                .likes_batch()
                .iter()
                .map(like_json)
                .collect();
            let body = serde_json::Value::Array(likes).to_string();
            return self.send(net::Job::call(
                Kind::LikesUp,
                "POST",
                "/api/v1/me/likes/changes",
                Some(body),
                token,
            ));
        }
        if due(self.next_likes_down) && self.room_for_site_page() {
            let path = match &self.saved.cursor {
                Some(cursor) => format!("/api/v1/me/likes/changes?since={}", query_text(cursor)),
                None => "/api/v1/me/likes/changes".to_owned(),
            };
            self.send(net::Job::call(Kind::LikesDown, "GET", &path, None, token));
        }
    }

    /// The tracker's events and heard time become plays while counting, and nothing at all otherwise.
    fn follow(&mut self, router: &mut Router) {
        if !self.counting() {
            if let Some(id) = self.tracker.take() {
                router.stop_listening(id);
            }
            self.following = None;
            return;
        }
        let id = *self
            .tracker
            .get_or_insert_with(|| router.listen_to_songs(Sources::AllButDemo));
        for event in router.take_listen_events(id) {
            match event {
                ListenEvent::Start {
                    id: listen_play,
                    song,
                    ago_ms,
                    ..
                } => {
                    let untagged = match &song.identity {
                        TrackIdentity::Local(id) => !self.tagged(id, &song.title),
                        _ => false,
                    };
                    let started_ms = now_ms().saturating_sub(ago_ms);
                    self.following =
                        song_of(&song)
                            .filter(|_| !untagged)
                            .zip(uuid())
                            .map(|(song, play_id)| Following {
                                listen_play,
                                play: Play::new(play_id, song.clone(), started_ms, self.tz),
                                heard: 0,
                                song,
                                playing: true,
                            });
                }
                ListenEvent::End {
                    id: listen_play, ..
                } => {
                    if self
                        .following
                        .as_ref()
                        .is_some_and(|f| f.listen_play == listen_play)
                    {
                        self.hear(router, id);
                        self.following = None;
                    }
                }
                ListenEvent::Pause {
                    id: listen_play, ..
                }
                | ListenEvent::Resume {
                    id: listen_play, ..
                } => {
                    let playing = matches!(event, ListenEvent::Resume { .. });
                    if let Some(following) = self
                        .following
                        .as_mut()
                        .filter(|f| f.listen_play == listen_play)
                    {
                        following.playing = playing;
                    }
                }
                ListenEvent::Seek { .. } => {}
            }
        }
        self.hear(router, id);
    }

    fn hear(&mut self, router: &Router, id: ListenId) {
        let Some(following) = &mut self.following else {
            return;
        };
        let Some((listen_play, heard)) = router.listen_heard_now(id) else {
            return;
        };
        if listen_play != following.listen_play || heard <= following.heard {
            return;
        }
        let more = heard - following.heard;
        following.heard = heard;
        if let Some(record) = following.play.hear(more) {
            self.saved.outbox.push_play(record);
            let now = Instant::now();
            self.next_plays = Some(
                self.next_plays
                    .map_or(now + SEND_AFTER, |at| at.min(now + SEND_AFTER)),
            );
            self.dirty = true;
        }
    }

    /// Pictures from the site, kept in `art` for the page.
    pub fn show_pictures(&mut self, art: Arc<MemoryArt>, back: &mpsc::Sender<CoreMsg>) {
        self.pictures = self
            .site
            .clone()
            .filter(|_| self.jobs.is_some())
            .and_then(|site| pictures::Pictures::start(site, art, back));
    }

    /// This person's name and handle while signed in: what a Mash shows of them.
    #[cfg(feature = "listen-together")]
    pub fn own_name(&self) -> Option<(&str, &str)> {
        (self.signed_in() && !self.saved.name.is_empty())
            .then_some((self.saved.name.as_str(), self.saved.handle.as_str()))
    }

    /// This person's own picture, as the site names it: the form that may cross to another Banana.
    #[cfg(feature = "listen-together")]
    pub fn own_picture(&self) -> Option<&str> {
        self.picture.as_deref()
    }

    /// What the page draws for a picture in the site's form, also one that another Banana sent: a face, or a local path
    /// once it was fetched.
    pub fn picture_for_page(&mut self, picture: &str) -> Option<String> {
        self.pictures.as_mut()?.for_page(picture, Instant::now())
    }

    /// The page's form of each picture it shows.
    fn fill_pictures(&mut self) {
        let Some(pictures) = self.pictures.as_mut() else {
            return;
        };
        let now = Instant::now();
        let friends = &mut self.friends;
        let shown = (friends.list.iter_mut().map(|f| &mut f.picture))
            .chain(friends.all.iter_mut().map(|f| &mut f.picture))
            .chain(friends.incoming.iter_mut().map(|r| &mut r.picture))
            .chain(self.mash.pictures());
        for one in shown {
            one.pic = one.site.as_deref().and_then(|p| pictures.for_page(p, now));
        }
    }

    /// The status for the page, when it changed.
    pub fn take_status(&mut self) -> Option<String> {
        self.fill_pictures();
        let status = Status {
            available: self.available(),
            state: match self.phase {
                Phase::SignedOut => "signedOut",
                Phase::Waiting => "waiting",
                Phase::SignedIn => "signedIn",
            },
            handle: &self.saved.handle,
            name: &self.saved.name,
            sync: self.saved.sync,
            history_paused: self.history_paused,
            waiting_plays: self.saved.outbox.waiting_plays(),
            dropped_plays: self.saved.outbox.dropped_plays(),
            problem: self.problem.map(|p| match p {
                Problem::Offline => "offline",
                Problem::TooOld => "tooOld",
                Problem::SignedOutOnSite => "signedOutOnSite",
                Problem::SignInFailed => "signInFailed",
            }),
            ask_old: self.signed_in() && self.saved.sync && !self.saved.asked_old,
            deletion: self
                .saved
                .deletes_at
                .filter(|_| self.signed_in())
                .map(|from| Deletion {
                    from,
                    keep: match (self.saved.keep, self.keep_refused, self.problem) {
                        (true, _, Some(Problem::TooOld)) => "tooOld",
                        (true, _, Some(_)) => "waiting",
                        (true, _, None) => "sending",
                        (false, true, _) => "refused",
                        (false, false, _) => "",
                    },
                }),
            connect_url: self.connect_url.as_deref(),
            likes_in: if self.signed_in() {
                &self.saved.incoming[..self.saved.incoming.len().min(INCOMING_PER_STATUS)]
            } else {
                &[]
            },
            friends: (self.signed_in() && self.saved.sync)
                .then(|| self.friends.status(&self.saved.hidden_requests)),
            mash: (self.signed_in() && self.saved.sync && self.mash_able).then(|| {
                let fresh = self
                    .friends
                    .list_at
                    .is_some_and(|at| at.elapsed() < friends::LIST_KEPT);
                self.mash.status(fresh, Instant::now())
            }),
            test_heard: cfg!(feature = "cdp-test").then(|| {
                (
                    self.tracker.is_some(),
                    self.following.is_some(),
                    self.following.as_ref().map_or(0, |f| f.heard),
                )
            }),
            test_now: cfg!(feature = "cdp-test").then_some(self.now_shared.is_some()),
            test_opened: self
                .opened
                .as_deref()
                .filter(|_| cfg!(feature = "cdp-test")),
        };
        let text = serde_json::to_string(&status).ok()?;
        if self.shown.as_deref() == Some(text.as_str()) {
            return None;
        }
        self.shown = Some(text.clone());
        Some(text)
    }

    /// When Banana ends: the last state goes to disk.
    pub fn save_last(&mut self, router: &mut Router) {
        self.follow(router);
        self.save(Instant::now(), true);
    }

    /// After [`Account::save_last`]: what the site still has to hear goes out. The account's own thread sends it, after the
    /// call it is on, so a song sent a moment ago can't come after the word that nothing plays. `telling` is dropped when
    /// it is done, or at once when there is nothing to say.
    pub fn tell_last(&mut self, telling: mpsc::Sender<()>) {
        // A sign-in that waits for the browser would hold the thread.
        self.stop_sign_in();
        let calls = self.last_calls();
        if (!calls.is_empty() || self.busy.is_some_and(Kind::tells))
            && let Some(jobs) = &self.jobs
        {
            let _ = jobs.send(net::Job::Last { calls, telling });
        }
    }

    /// What the site hears when Banana ends, the most important first. The site forgets the song and that this Banana is
    /// open by itself, and the rest stays on disk until the site has it, so a call left out is made up for later.
    fn last_calls(&mut self) -> Vec<net::LastCall> {
        let mut calls = Vec::new();
        // A sign-out clears the song playing now too.
        if let Some(token) = self.revoke.clone().filter(|_| !self.sending(Kind::Revoke)) {
            calls.push(net::LastCall::new(
                "POST",
                "/api/v1/device/revoke",
                None,
                token,
            ));
        }
        let Some(token) = self.token.clone() else {
            return calls;
        };
        let mut add = |method, path, body| {
            calls.push(net::LastCall::new(method, path, body, token.clone()));
        };
        if self.now_shared.take().is_some() {
            add("DELETE", "/api/v1/me/now", None);
        }
        let sent = self.sending(Kind::SetSync) && self.sync_sent == Some(self.saved.sync);
        if !self.sync_told && !sent {
            add("PUT", "/api/v1/device/state", Some(self.sync_body()));
        }
        if self.mash.close_call().is_some() || self.sending(Kind::MashOpen) {
            add("DELETE", "/api/v1/me/open", None);
        }
        if self.saved.keep && !self.sending(Kind::Keep) {
            add("POST", "/api/v1/me/keep", None);
        }
        if self.saved.sync && !self.history_paused && !self.sending(Kind::Plays) {
            let plays: Vec<serde_json::Value> = self
                .saved
                .outbox
                .plays_batch()
                .iter()
                .map(play_json)
                .collect();
            if !plays.is_empty() {
                let body = serde_json::Value::Array(plays).to_string();
                add("POST", "/api/v1/me/plays", Some(body));
            }
        }
        calls
    }

    fn sending(&self, kind: Kind) -> bool {
        self.busy == Some(kind)
    }

    fn sync_body(&self) -> String {
        serde_json::json!({"sync": if self.saved.sync { "on" } else { "off" }}).to_string()
    }
}

/// Mash, between the account and Listen together. The core thread passes each side's news to the other.
#[cfg(feature = "listen-together")]
impl Account {
    /// Whether Banana's server takes a Mash from this build.
    pub fn set_mash_able(&mut self, on: bool) {
        self.mash_able = on;
    }

    /// A friend was invited and no Mash waits for a guest: Listen together starts one.
    pub fn take_host_wish(&mut self) -> bool {
        std::mem::take(&mut self.host_wish)
    }

    /// Where Listen together is, so invites go out with the code, are taken back when the Mash ends, and cards go
    /// while one runs.
    pub fn mash_phase(&mut self, phase: crate::listen::MashPhase<'_>) {
        use crate::listen::MashPhase;
        match phase {
            MashPhase::Starting => {}
            MashPhase::Waiting(code) => {
                if !self.mash.wanted.is_empty() {
                    let me = self.saved.handle.clone();
                    self.mash.code_ready(&me, code, Instant::now());
                }
                self.mash_busy = false;
            }
            MashPhase::Together => {
                if self.mash.waiting() {
                    self.mash.mash_over();
                }
                self.mash.busy();
                self.mash_busy = true;
            }
            MashPhase::Off => {
                if self.mash.waiting() {
                    self.mash.mash_over();
                }
                self.mash_busy = false;
            }
        }
    }

    /// The code of an invite the listener joined, for Listen together.
    pub fn take_mash_join(&mut self) -> Option<Zeroizing<String>> {
        self.mash.take_join()
    }
}

/// Whether `title` is a song's own and not the name of its file (or the library's "Unknown Title").
fn has_own_title(path: &Path, title: &str) -> bool {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let title = fold(title);
    !title.is_empty() && title != fold(stem) && title != "unknown title"
}

/// A short name for a key, so account.json can say which key it belongs to without holding it.
fn key_check(token: &str) -> String {
    Sha256::digest(token.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Saves a key in Credential Manager. Unit tests don't reach it, so they leave nothing behind.
fn write_key(target: &str, comment: &str, key: &[u8]) -> std::io::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    banana_win32::write_generic_credential(target, comment, key)
}

/// Deletes a key from Credential Manager, except in unit tests (see [`write_key`]).
fn delete_key(target: &str) -> std::io::Result<bool> {
    if cfg!(test) {
        return Ok(false);
    }
    banana_win32::delete_generic_credential(target)
}

fn read_text(target: &str) -> Option<Zeroizing<String>> {
    let bytes = banana_win32::read_generic_credential(target).ok()??;
    let text = std::str::from_utf8(&bytes).ok()?;
    (!text.is_empty() && text.len() <= 512 && text.bytes().all(|b| b.is_ascii_graphic()))
        .then(|| Zeroizing::new(text.to_owned()))
}

/// A song the site sent, checked like any input.
fn site_song(value: &serde_json::Value) -> Option<Song> {
    let text = |k: &str| value.get(k).and_then(serde_json::Value::as_str);
    // The site keeps only Apple Music's ids, as `refs.apple`. Anything else is matched by its text.
    let apple = value
        .get("refs")
        .and_then(|refs| refs.get("apple"))
        .and_then(serde_json::Value::as_str);
    let source = if apple.is_some() {
        Source::Apple
    } else {
        Source::Pc
    };
    let length = value
        .get("lengthMs")
        .and_then(serde_json::Value::as_u64)
        .and_then(|ms| u32::try_from(ms).ok());
    Song::new(
        text("title")?,
        text("artist")?,
        text("album"),
        length,
        source,
        apple,
    )
}

fn play_json(play: &banana_account::PlayRecord) -> serde_json::Value {
    serde_json::json!({
        "id": play.id,
        "at": iso(play.at_ms),
        "tz": play.tz_minutes,
        "heardMs": play.heard_ms,
        "song": play.song,
    })
}

fn like_json(change: &LikeChange) -> serde_json::Value {
    serde_json::json!({"opId": change.op_id, "song": change.song, "liked": change.liked, "at": iso(change.at_ms)})
}

/// A cursor the site gave, for a query: only plain characters pass, anything else is escaped.
fn query_text(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Milliseconds since 1970 as `2026-12-24T17:08:13.785Z`.
pub fn iso(ms: u64) -> String {
    let secs = ms / 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        ms % 1000
    )
}

/// `2026-12-24T17:08:13.785Z` (or without the fraction) as milliseconds since 1970.
pub fn parse_iso_ms(text: &str) -> Option<u64> {
    let b = text.as_bytes();
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || !text.ends_with('Z')
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| text.get(r)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let millis = match text.get(19..text.len() - 1)? {
        "" => 0,
        frac => {
            let digits = frac.strip_prefix('.')?;
            let first: String = digits.chars().chain("000".chars()).take(3).collect();
            first.parse::<i64>().ok()?
        }
    };
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    // Days-from-civil.
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(((days * 86_400 + hour * 3600 + minute * 60 + second) * 1000) + millis).ok()
}
