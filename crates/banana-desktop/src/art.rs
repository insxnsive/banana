//! The artwork route: `banana://localhost/art/<32 lowercase hex>.jpg|.png|.webp`, and for the small copy of a cover from the
//! library `.small.jpg|.small.png`.
//!
//! Three rules keep it small and safe:
//!
//! * The URL is matched byte by byte against those two forms. It is never parsed
//!   as a path and never joined to a directory.
//! * The 32 hex characters are a key. The key is looked up in an
//!   [`ArtSource`] (filled by the library scan) that maps it to a cached file
//!   and the exact content type recorded at scan time. A key that is not listed
//!   gets the ordinary 404, so only files the scan produced can be served.
//! * Files are read on one reader thread ([`ArtReader`]), never on the thread
//!   that owns the window, and a read is capped at [`MAX_ART_BYTES`].
//!
//! The small copy of a cover from the library lies beside it. While there is none the cover itself is the answer, and the
//! copy is made on a thread of its own: nothing on screen waits for it.

use crate::art_again::{Again, Connect, from_the_web};
use crate::config::{UiHeaders, serve_ui_asset};
use banana_api::soundcloud::ArtworkKind;
use banana_library::{SmallCovers, small_cover_path};
use std::{
    borrow::Cow,
    collections::HashMap,
    fmt,
    fs::File,
    io::{self, Read},
    panic::catch_unwind,
    path::PathBuf,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Every artwork URL starts with exactly this.
pub const ART_PREFIX: &str = "banana://localhost/art/";
/// The largest cached image the route will read and serve.
pub const MAX_ART_BYTES: u64 = 8 * 1024 * 1024;
/// The length of the shorter side of a small copy. The page knows how large it can show one (`SMALL_COVER_PX` in
/// `ui/js/ui/art.js`).
pub const SMALL_COVER_EDGE: u32 = 480;
/// The rest before each small copy, so that making many of them never takes more than a small part of one core.
const COPY_PAUSE: Duration = Duration::from_millis(250);
/// The last two bytes of every JPEG. A copy that a power cut left unwritten does not have them, and neither does the empty
/// file that stands for a copy a cover did not get.
const JPEG_END: &[u8] = &[0xFF, 0xD9];
const KEY_HEX_LEN: usize = 32;

/// A 128-bit artwork key, written as 32 lowercase hex characters in the URL.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ArtKey([u8; 16]);

impl ArtKey {
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// The URL spelling: 32 lowercase hex characters.
    pub fn to_hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut text = String::with_capacity(KEY_HEX_LEN);
        for byte in self.0 {
            text.push(char::from(DIGITS[usize::from(byte >> 4)]));
            text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
        }
        text
    }

    /// Reads exactly 32 lowercase hex bytes. Anything else is `None`.
    fn from_hex_bytes(hex: &[u8]) -> Option<Self> {
        if hex.len() != KEY_HEX_LEN {
            return None;
        }
        let mut key = [0u8; 16];
        for (slot, pair) in key.iter_mut().zip(hex.chunks_exact(2)) {
            *slot = (nibble(pair[0])? << 4) | nibble(pair[1])?;
        }
        Some(Self(key))
    }
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// The image types the route serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtKind {
    Jpeg,
    Png,
    /// Only the wide picture of a Spotify artist page, held in memory.
    Webp,
}

impl From<ArtworkKind> for ArtKind {
    fn from(kind: ArtworkKind) -> Self {
        match kind {
            ArtworkKind::Jpeg => Self::Jpeg,
            ArtworkKind::Png => Self::Png,
            ArtworkKind::Webp => Self::Webp,
        }
    }
}

impl ArtKind {
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }

    pub(crate) const fn headers(self) -> UiHeaders {
        match self {
            Self::Jpeg => JPEG_HEADERS,
            Self::Png => PNG_HEADERS,
            Self::Webp => WEBP_HEADERS,
        }
    }
}

const JPEG_HEADERS: UiHeaders = &[
    ("Content-Type", "image/jpeg"),
    ("X-Content-Type-Options", "nosniff"),
    ("Cache-Control", "private, max-age=31536000, immutable"),
];
const PNG_HEADERS: UiHeaders = &[
    ("Content-Type", "image/png"),
    ("X-Content-Type-Options", "nosniff"),
    ("Cache-Control", "private, max-age=31536000, immutable"),
];
const WEBP_HEADERS: UiHeaders = &[
    ("Content-Type", "image/webp"),
    ("X-Content-Type-Options", "nosniff"),
    ("Cache-Control", "private, max-age=31536000, immutable"),
];

/// One cached image: where it is, and the type recorded when it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtFile {
    pub path: PathBuf,
    pub kind: ArtKind,
}

/// Where the route finds artwork. The library worker fills it after a scan.
pub trait ArtSource: Send + Sync {
    /// The file for `key` stored as `kind`. A key listed under the other type is
    /// not a hit, so the URL extension must match the type recorded at scan time.
    fn lookup(&self, key: &ArtKey, kind: ArtKind) -> Option<ArtFile>;

    /// Image bytes held in memory for `key` stored as `kind`, checked before
    /// [`ArtSource::lookup`]. Only [`ArtSources`] has any.
    fn bytes(&self, _key: &ArtKey, _kind: ArtKind) -> Option<Arc<[u8]>> {
        None
    }

    /// The image of `key` stored as `kind` when only its bytes left memory: how to get them again.
    fn rested(&self, _key: &ArtKey, _kind: ArtKind) -> Option<Rested> {
        None
    }

    /// What downloads a rested image of Apple's.
    fn apple(&self) -> Option<Connect> {
        None
    }

    /// The bytes of a rested image are here again.
    fn wake(&self, _key: &ArtKey, _kind: ArtKind, _bytes: &[u8]) {}

    /// Lets the images nobody uses rest and says when to look again.
    fn rest(&self, _now: Instant) -> Option<Duration> {
        None
    }

    /// The motion header clip held in memory for `key`. Only [`ArtSources`] has one.
    fn clip(&self, _key: &ArtKey) -> Option<Arc<[u8]>> {
        None
    }
}

/// How many remote artwork images stay in memory. The oldest goes first.
pub const MEMORY_ART_CAP: usize = 64;
/// Total bytes the main artwork list may hold. The oldest images go first.
pub const MEMORY_ART_MAX_BYTES: usize = 16 * 1024 * 1024;

/// How many Apple covers stay in the shared cover list, kept apart from the main list. Search, artist and browse
/// covers share it, so a burst of covers pushes out older covers only, never the SoundCloud or now playing artwork in
/// the [`MEMORY_ART_CAP`] list. The page can show far more covers at once than a single list: 200 sidebar playlist rows,
/// a 200-row Library list and the Home shelves. With 150, visiting Library Songs (100 rows followed on its own) pushed out
/// covers other sections still showed, and their paths answered 404. 640 entries hold everything one screen and its
/// neighbours show; a cover pushed out anyway is downloaded again when its list is asked for again.
pub const THUMB_ART_CAP: usize = 640;
/// Total bytes the shared cover list may hold. The oldest covers go first. A 300 px cover is about 15 to 40 KB, so 640 of
/// them fit; one cover is at most `COVER_MAX_BYTES` (256 KiB).
pub const THUMB_ART_MAX_BYTES: usize = 32 * 1024 * 1024;

/// How many high-resolution covers stay in memory. Only the large surfaces on screen ask for one (an album or playlist
/// header, Now playing and the sidebar cover), so a few cover the current song and the page being read.
pub const HIRES_ART_CAP: usize = 4;
/// Total bytes the high-resolution list may hold. A 3000 px cover at Apple's highest JPEG quality is about 9.5 MB.
pub const HIRES_ART_MAX_BYTES: usize = 64 * 1024 * 1024;

/// An image nobody asked for or needs for this long gives its bytes back. Its path stays good: the route downloads it again.
pub const ART_REST_AFTER: Duration = Duration::from_secs(10 * 60);
/// The newest images of the main list, which never rest: the song that plays and the ones around it.
const MAIN_KEPT: usize = 8;
/// The shortest wait between two looks for images nobody uses, so many covers that end one by one cause one look.
const REST_PAUSE: Duration = Duration::from_secs(30);
/// A look this late means that the PC slept. Waking up is no reason to let every image rest at once: the network often comes
/// a little later.
const SLEPT: Duration = Duration::from_secs(60);

/// Ends the name of every picture server of Apple's.
const APPLE_PICTURES: &str = ".mzstatic.com";

/// Where the image of a rested cover comes from, whether that is one of Apple's servers, and whether it may be as large as a
/// high-resolution one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rested {
    pub address: String,
    pub apple: bool,
    pub large: bool,
}

/// Ends the source name of a smaller rendition of a cover whose usual one was over the cover byte limit. It is kept apart,
/// so the playing song never takes the small one for its own larger picture, and a lease on the cover holds both.
pub const SMALL_COVER_SUFFIX: &str = "#small-cover";

/// Artwork the host downloaded for a SoundCloud link or an Apple item, kept in memory only:
/// never written to disk, bounded by [`MEMORY_ART_CAP`] images and [`MEMORY_ART_MAX_BYTES`] bytes in the main list,
/// plus [`THUMB_ART_CAP`] shared search, artist and browse covers and [`THUMB_ART_MAX_BYTES`] bytes, plus
/// [`HIRES_ART_CAP`] high-resolution covers and [`HIRES_ART_MAX_BYTES`] bytes. Each list evicts only its own entries: the
/// oldest one nobody leases ([`MemoryArt::lease`]), and a leased one only when every entry of the list is leased.
///
/// An entry nobody uses for [`ART_REST_AFTER`] keeps its place and its path but not its bytes ([`MemoryArt::rest`]).
pub struct MemoryArt {
    seed: std::collections::hash_map::RandomState,
    /// The entries count their time from here.
    started: Instant,
    /// Downloads Apple's covers again. Only the Apple module can, so it gives this.
    apple: OnceLock<Connect>,
    state: RwLock<MemoryArtState>,
}

#[derive(Default)]
struct MemoryArtState {
    next: u64,
    entries: std::collections::VecDeque<MemoryArtEntry>,
    /// Shared search, artist and browse covers, oldest first.
    thumbs: std::collections::VecDeque<MemoryArtEntry>,
    /// Bumped by every [`MemoryArt::clear_thumbs`] under the same lock: fetches started before an account reset cannot
    /// insert their bytes after it.
    epoch: u64,
    /// High-resolution covers for the large surfaces, oldest first.
    hires: std::collections::VecDeque<MemoryArtEntry>,
    /// How many consumers (queue entries, visible covers) need the image of each source. Counted by source, so a lease can
    /// be taken before the bytes arrive and covers the image in both the main and the cover list.
    leases: HashMap<String, u32>,
    /// The motion header of the artist page on screen.
    motion: MotionSlot,
    /// The services of add-ons that are off or removed. A picture of theirs that still arrives is not downloaded again.
    addons_off: std::collections::HashSet<String>,
}

/// One artist page's motion header: its still frame and its clip. Only the page on screen has one; a new request, leaving
/// the page or an account change drops it. A download carries the `ticket` it started with and stores nothing once that
/// moved on.
#[derive(Default)]
struct MotionSlot {
    ticket: u64,
    still: Option<(ArtKey, ArtKind, Arc<[u8]>)>,
    clip: Option<(ArtKey, Arc<[u8]>)>,
}

impl MotionSlot {
    fn drop_media(&mut self) {
        self.ticket = self.ticket.wrapping_add(1);
        self.still = None;
        self.clip = None;
    }
}

impl MemoryArtState {
    fn leased(leases: &HashMap<String, u32>, entry: &MemoryArtEntry) -> bool {
        let source = entry
            .source
            .strip_suffix(SMALL_COVER_SUFFIX)
            .unwrap_or(&entry.source);
        leases.contains_key(source)
    }

    /// Makes room for `incoming` bytes in one list. The caps always hold: with nothing unleased left, the oldest goes.
    fn make_room(
        entries: &mut std::collections::VecDeque<MemoryArtEntry>,
        leases: &HashMap<String, u32>,
        incoming: usize,
        cap: usize,
        max_bytes: usize,
    ) {
        let mut total = list_bytes(entries);
        while !entries.is_empty()
            && (entries.len() >= cap || total.saturating_add(incoming) > max_bytes)
        {
            let victim = entries
                .iter()
                .position(|entry| !Self::leased(leases, entry))
                .unwrap_or(0);
            if let Some(old) = entries.remove(victim) {
                total = total.saturating_sub(old.held());
            }
        }
    }

    /// Every entry of the three lists, the high-resolution ones last.
    fn all(&self) -> impl Iterator<Item = &MemoryArtEntry> {
        self.entries
            .iter()
            .chain(self.thumbs.iter())
            .chain(self.hires.iter())
    }

    /// Makes the image at `at` the newest of the main list, as its song plays again, and gives its path.
    fn renew(&mut self, at: usize, now: u64) -> Option<String> {
        let entry = self.entries.remove(at)?;
        entry.used.store(now, Ordering::Relaxed);
        let path = route_path(&entry.key, entry.kind);
        self.entries.push_back(entry);
        Some(path)
    }

    /// Gives a rested entry its bytes, unless its list has no room for them now.
    fn wake(&mut self, key: &ArtKey, kind: ArtKind, bytes: Arc<[u8]>, now: u64) {
        for (list, max_bytes) in [
            (&mut self.entries, MEMORY_ART_MAX_BYTES),
            (&mut self.thumbs, THUMB_ART_MAX_BYTES),
            (&mut self.hires, HIRES_ART_MAX_BYTES),
        ] {
            let room = max_bytes.saturating_sub(list_bytes(list));
            if let Some(entry) = list
                .iter_mut()
                .find(|entry| entry.key == *key && entry.kind == kind)
            {
                entry.used.store(now, Ordering::Relaxed);
                if entry.bytes.is_none() && bytes.len() <= room {
                    entry.len = bytes.len();
                    entry.bytes = Some(bytes);
                }
                return;
            }
        }
    }
}

fn list_bytes(entries: &std::collections::VecDeque<MemoryArtEntry>) -> usize {
    entries
        .iter()
        .fold(0usize, |total, entry| total.saturating_add(entry.held()))
}

struct MemoryArtEntry {
    key: ArtKey,
    kind: ArtKind,
    source: String,
    /// `None` while the image rests.
    bytes: Option<Arc<[u8]>>,
    /// How many bytes it has, also while it rests.
    len: usize,
    /// When somebody last asked for it or needed it, in milliseconds since the store began.
    used: AtomicU64,
    /// The checked Apple address the image was downloaded from, when it came from one: a large cover is derived from it.
    origin: Option<String>,
    /// Whether the image was fetched for the Apple account. Those go when the account does; a SoundCloud image stays.
    apple: bool,
    /// The service of the add-on that named it.
    addon: Option<String>,
    /// That add-on was turned off, removed or signed out since: the image is not downloaded again.
    let_go: bool,
}

impl MemoryArtEntry {
    /// The bytes it takes in memory.
    fn held(&self) -> usize {
        self.bytes.as_ref().map_or(0, |bytes| bytes.len())
    }

    /// The web address to download it from again. A friend's picture has none here: the website gives it to signed-in
    /// listeners only.
    fn address(&self) -> Option<&str> {
        if self.let_go {
            return None;
        }
        self.origin
            .as_deref()
            .or(Some(&self.source))
            .filter(|address| address.starts_with("https://"))
    }
}

/// Whether `address` is on one of Apple's picture servers. This only says who downloads it: that one checks it itself.
fn on_apple(address: &str) -> bool {
    let rest = address.strip_prefix("https://").unwrap_or_default();
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    host.ends_with(APPLE_PICTURES)
}

impl Default for MemoryArt {
    fn default() -> Self {
        Self {
            seed: std::collections::hash_map::RandomState::new(),
            started: Instant::now(),
            apple: OnceLock::new(),
            state: RwLock::default(),
        }
    }
}

impl fmt::Debug for MemoryArt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryArt")
            .field("len", &self.len())
            .finish()
    }
}

impl MemoryArt {
    /// Stores an image and returns the art route path it is served under
    /// (`/art/<32 hex>.jpg|png`). The same `source` URL keeps its key.
    pub fn insert(&self, source: &str, kind: ArtKind, bytes: Vec<u8>) -> String {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        let len = bytes.len();
        let bytes = Some(bytes.into());
        self.insert_main(&mut state, source, kind, (bytes, len), None, false)
    }

    /// The current cleanup epoch. A fetch captures this before it starts and passes it to [`MemoryArt::insert_at`] or
    /// [`MemoryArt::insert_thumb_at`], so bytes fetched for an account that has since signed out are discarded.
    pub fn epoch(&self) -> u64 {
        self.state.read().unwrap_or_else(|e| e.into_inner()).epoch
    }

    /// Like [`MemoryArt::insert`], but only when no [`MemoryArt::clear_thumbs`] happened since `epoch` was read.
    pub fn insert_at(
        &self,
        epoch: u64,
        source: &str,
        kind: ArtKind,
        bytes: Vec<u8>,
    ) -> Option<String> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        let len = bytes.len();
        (state.epoch == epoch).then(|| {
            let bytes = Some(bytes.into());
            self.insert_main(&mut state, source, kind, (bytes, len), None, true)
        })
    }

    /// Stores a shared cover directly, regardless of epoch. The worker uses [`MemoryArt::insert_thumb_at`].
    pub fn insert_thumb(&self, source: &str, kind: ArtKind, bytes: Vec<u8>) -> String {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        self.insert_thumb_locked(&mut state, source, kind, bytes, true)
    }

    /// Like [`MemoryArt::insert_cover`] for a picture an add-on of `addon` named.
    pub fn insert_from(&self, addon: &str, source: &str, kind: ArtKind, bytes: Vec<u8>) -> String {
        // One lock for both steps, or another cover could be the newest one by the second.
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        let path = self.insert_thumb_locked(&mut state, source, kind, bytes, false);
        let state = &mut *state;
        let new = state.thumbs.back_mut();
        if let Some(entry) = new.filter(|e| e.source == source && e.kind == kind) {
            entry.addon = Some(addon.to_owned());
            entry.let_go = state.addons_off.contains(addon);
        }
        path
    }

    /// The add-on of `addon` was turned off, removed or signed out: Banana asks for none of its pictures any more. The
    /// ones in memory stay until others push them out, and the ones that rest are gone.
    ///
    /// While it is `off`, that also counts for a picture that still arrives.
    pub fn let_go(&self, addon: &str, off: bool) {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        let state = &mut *state;
        if off {
            state.addons_off.insert(addon.to_owned());
        }
        for list in [&mut state.entries, &mut state.thumbs] {
            list.retain(|e| e.bytes.is_some() || e.addon.as_deref() != Some(addon));
            for entry in list
                .iter_mut()
                .filter(|e| e.addon.as_deref() == Some(addon))
            {
                entry.let_go = true;
            }
        }
    }

    /// An add-on of `addon` runs: the pictures it names from now on can rest and come back.
    pub fn welcome(&self, addon: &str) {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        state.addons_off.remove(addon);
    }

    /// Like [`MemoryArt::insert_thumb`] for a cover that is not Apple's, such as one of a liked song: it stays when the
    /// Apple account goes.
    pub fn insert_cover(&self, source: &str, kind: ArtKind, bytes: Vec<u8>) -> String {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        self.insert_thumb_locked(&mut state, source, kind, bytes, false)
    }

    /// Like [`MemoryArt::insert_thumb`], but only when no [`MemoryArt::clear_thumbs`] happened since `epoch` was read.
    pub fn insert_thumb_at(
        &self,
        epoch: u64,
        source: &str,
        kind: ArtKind,
        bytes: Vec<u8>,
    ) -> Option<String> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        (state.epoch == epoch)
            .then(|| self.insert_thumb_locked(&mut state, source, kind, bytes, true))
    }

    fn insert_thumb_locked(
        &self,
        state: &mut MemoryArtState,
        source: &str,
        kind: ArtKind,
        bytes: Vec<u8>,
        apple: bool,
    ) -> String {
        let now = self.at(Instant::now());
        if let Some(key) = Self::find(state, source, Some(kind)).map(|found| found.key) {
            state.wake(&key, kind, bytes.into(), now);
            return route_path(&key, kind);
        }
        let key = self.fresh_key(state);
        MemoryArtState::make_room(
            &mut state.thumbs,
            &state.leases,
            bytes.len(),
            THUMB_ART_CAP,
            THUMB_ART_MAX_BYTES,
        );
        state.thumbs.push_back(MemoryArtEntry {
            key,
            kind,
            source: source.to_owned(),
            len: bytes.len(),
            bytes: Some(bytes.into()),
            used: now.into(),
            origin: None,
            apple,
            addon: None,
            let_go: false,
        });
        route_path(&key, kind)
    }

    /// Records the address an image held at `path` came from, in the main or cover list, when none is recorded yet. A
    /// path that is not held changes nothing.
    pub fn set_origin(&self, path: &str, origin: &str) {
        let Some((key, kind)) = parse_path(path) else {
            return;
        };
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        let state = &mut *state;
        if let Some(entry) = state
            .entries
            .iter_mut()
            .chain(state.thumbs.iter_mut())
            .find(|entry| entry.key == key && entry.kind == kind)
            && entry.origin.is_none()
        {
            entry.origin = Some(origin.to_owned());
        }
    }

    /// The address the image at `path` was downloaded from, while it is still held in the main or cover list.
    pub fn origin_of(&self, path: &str) -> Option<String> {
        let (key, kind) = parse_path(path)?;
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        state
            .entries
            .iter()
            .chain(state.thumbs.iter())
            .find(|entry| entry.key == key && entry.kind == kind)
            .and_then(|entry| entry.origin.clone())
    }

    /// The web address of the image at `path`, while it is held in the main or cover list. An Apple image has the
    /// address it was downloaded from; a SoundCloud one is stored under its address.
    pub fn address_of(&self, path: &str) -> Option<String> {
        let (key, kind) = parse_path(path)?;
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let entry = state
            .entries
            .iter()
            .chain(state.thumbs.iter())
            .find(|entry| entry.key == key && entry.kind == kind)?;
        entry
            .origin
            .clone()
            .or_else(|| (!entry.apple).then(|| entry.source.clone()))
    }

    /// Stores a high-resolution cover in its own list, capped at [`HIRES_ART_CAP`] entries and [`HIRES_ART_MAX_BYTES`]
    /// bytes; the main and cover lists are left alone. An image already held under `source` keeps its key. Nothing is
    /// stored, and `None` comes back, when a [`MemoryArt::clear_thumbs`] happened since `epoch` was read.
    pub fn insert_hires(
        &self,
        epoch: u64,
        source: &str,
        kind: ArtKind,
        bytes: Vec<u8>,
    ) -> Option<String> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        if state.epoch != epoch {
            return None;
        }
        let now = self.at(Instant::now());
        if let Some(key) = state
            .hires
            .iter()
            .find(|e| e.source == source && e.kind == kind)
            .map(|found| found.key)
        {
            state.wake(&key, kind, bytes.into(), now);
            return Some(route_path(&key, kind));
        }
        let key = self.fresh_key(&mut state);
        let mut total = list_bytes(&state.hires);
        while !state.hires.is_empty()
            && (state.hires.len() >= HIRES_ART_CAP
                || total.saturating_add(bytes.len()) > HIRES_ART_MAX_BYTES)
        {
            if let Some(old) = state.hires.pop_front() {
                total = total.saturating_sub(old.held());
            }
        }
        state.hires.push_back(MemoryArtEntry {
            key,
            kind,
            source: source.to_owned(),
            len: bytes.len(),
            bytes: Some(bytes.into()),
            used: now.into(),
            origin: None,
            apple: true,
            addon: None,
            let_go: false,
        });
        Some(route_path(&key, kind))
    }

    /// The route path of a high-resolution cover held under `source`, or `None`.
    pub fn find_hires(&self, source: &str) -> Option<String> {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        state
            .hires
            .iter()
            .find(|e| e.source == source)
            .map(|e| route_path(&e.key, e.kind))
    }

    /// The route path of an image already held under `source`, in either list, or `None`.
    pub fn find_source(&self, source: &str) -> Option<String> {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        Self::find(&state, source, None).map(|found| route_path(&found.key, found.kind))
    }

    /// Takes a lease on the image of `source`, whether or not it is held yet. Leases add up, one per consumer.
    pub fn lease(&self, source: &str) {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        let count = state.leases.entry(source.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// Gives one lease back. With the last one gone the image is evicted like any other.
    pub fn release(&self, source: &str) {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = state.leases.get_mut(source) {
            *count -= 1;
            if *count == 0 {
                state.leases.remove(source);
            }
        }
    }

    /// Lets every image rest that nobody asked for or needed in the last [`ART_REST_AFTER`] and that can be downloaded
    /// again, and says how long until the next one is due. Leased ones and the newest of the main list count as needed.
    pub fn rest(&self, now: Instant) -> Option<Duration> {
        let now = self.at(now);
        let limit = u64::try_from(ART_REST_AFTER.as_millis()).unwrap_or(u64::MAX);
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        let state = &mut *state;
        let older = state.entries.len().saturating_sub(MAIN_KEPT);
        let mut next = None;
        let main = state.entries.iter_mut().enumerate();
        let main = main.map(|(at, entry)| (at >= older, entry));
        let others = state.thumbs.iter_mut().chain(state.hires.iter_mut());
        for (new, entry) in main.chain(others.map(|entry| (false, entry))) {
            let again = entry
                .address()
                .is_some_and(|address| !on_apple(address) || self.apple.get().is_some());
            if entry.bytes.is_none() || !again {
                continue;
            }
            if new || MemoryArtState::leased(&state.leases, entry) {
                *entry.used.get_mut() = now;
            }
            let idle = now.saturating_sub(*entry.used.get_mut());
            if idle >= limit {
                entry.bytes = None;
            } else {
                next = Some(next.map_or(limit - idle, |next: u64| next.min(limit - idle)));
            }
        }
        next.map(Duration::from_millis)
    }

    /// The image of `key` when it rests: how to get its bytes again.
    pub(crate) fn rested(&self, key: &ArtKey, kind: ArtKind) -> Option<Rested> {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let large = |entry: &MemoryArtEntry| state.hires.iter().any(|one| one.key == entry.key);
        state
            .all()
            .find(|entry| entry.key == *key && entry.kind == kind && entry.bytes.is_none())
            .and_then(|entry| {
                let address = entry.address()?;
                Some(Rested {
                    address: address.to_owned(),
                    apple: on_apple(address),
                    large: large(entry),
                })
            })
    }

    /// Whether the main or cover list has the bytes of the image at `path` in memory now.
    pub(crate) fn has_bytes(&self, path: &str) -> bool {
        let Some((key, kind)) = parse_path(path) else {
            return false;
        };
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        state
            .entries
            .iter()
            .chain(state.thumbs.iter())
            .any(|entry| entry.key == key && entry.kind == kind && entry.bytes.is_some())
    }

    /// The image at `path` is needed now, though nobody asks for its bytes: the cover of the song that plays.
    pub(crate) fn touch(&self, path: &str) {
        let Some((key, kind)) = parse_path(path) else {
            return;
        };
        let now = self.at(Instant::now());
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = state
            .all()
            .find(|entry| entry.key == key && entry.kind == kind)
        {
            entry.used.store(now, Ordering::Relaxed);
        }
    }

    pub(crate) fn wake(&self, key: &ArtKey, kind: ArtKind, bytes: &[u8]) {
        let now = self.at(Instant::now());
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        state.wake(key, kind, bytes.into(), now);
    }

    /// Apple's covers rest only once there is something to get them again with.
    pub(crate) fn get_apple_with(&self, connect: Connect) {
        self.apple.get_or_init(|| connect);
    }

    /// `now` as the entries count it.
    fn at(&self, now: Instant) -> u64 {
        let since = now.saturating_duration_since(self.started).as_millis();
        u64::try_from(since).unwrap_or(u64::MAX)
    }

    /// Whether the main or cover list still holds the image served at `path`, or can get it again.
    pub fn holds(&self, path: &str) -> bool {
        let Some((key, kind)) = parse_path(path) else {
            return false;
        };
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        state
            .entries
            .iter()
            .chain(state.thumbs.iter())
            .any(|entry| entry.key == key && entry.kind == kind)
    }

    /// The bytes held in all three lists. An image the main list shares with the cover list counts once.
    pub fn held_bytes(&self) -> usize {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        let mut seen = std::collections::HashSet::new();
        state
            .entries
            .iter()
            .chain(state.thumbs.iter())
            .chain(state.hires.iter())
            .filter_map(|entry| entry.bytes.as_ref())
            .filter(|bytes| seen.insert(Arc::as_ptr(bytes).cast::<u8>()))
            .map(|bytes| bytes.len())
            .sum()
    }

    /// Drops every Apple search, artist and browse cover, every high-resolution cover, every Apple image in the main list
    /// and every lease, and bumps the cleanup epoch atomically. SoundCloud images stay. Fetches that started before this reset can no longer insert their bytes
    /// when they complete, so one account's covers cannot be reused by the next.
    pub fn clear_thumbs(&self) {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        state.thumbs.retain(|entry| !entry.apple);
        state.hires.clear();
        state.entries.retain(|entry| !entry.apple);
        state.leases.clear();
        state.motion.drop_media();
        state.epoch = state.epoch.wrapping_add(1);
    }

    /// Drops the motion header held and gives the ticket the next one is stored under.
    pub fn begin_motion(&self) -> u64 {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        state.motion.drop_media();
        state.motion.ticket
    }

    /// Whether the motion header of `ticket` is still the one wanted.
    pub fn motion_wanted(&self, ticket: u64) -> bool {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        state.motion.ticket == ticket
    }

    /// Stores the still frame of the motion header and returns its `/art/` path, or `None` when `ticket` moved on.
    pub fn put_motion_still(&self, ticket: u64, kind: ArtKind, bytes: Vec<u8>) -> Option<String> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        if state.motion.ticket != ticket {
            return None;
        }
        let key = self.fresh_key(&mut state);
        state.motion.still = Some((key, kind, bytes.into()));
        Some(route_path(&key, kind))
    }

    /// Stores the clip of the motion header and returns its `/media/` path, or `None` when `ticket` moved on.
    pub fn put_motion_clip(&self, ticket: u64, bytes: Vec<u8>) -> Option<String> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        if state.motion.ticket != ticket {
            return None;
        }
        let key = self.fresh_key(&mut state);
        state.motion.clip = Some((key, bytes.into()));
        Some(format!("/media/{}.mp4", key.to_hex()))
    }

    fn motion_clip(&self, key: &ArtKey) -> Option<Arc<[u8]>> {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        state
            .motion
            .clip
            .as_ref()
            .filter(|(held, _)| held == key)
            .map(|(_, bytes)| Arc::clone(bytes))
    }

    /// What is held under `source`, judged for a search thumbnail: `Held::Path` only when the image is within `max_bytes`.
    pub fn held_within(&self, source: &str, max_bytes: usize) -> Held {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        match Self::find(&state, source, None) {
            None => Held::Missing,
            Some(found) if found.len > max_bytes => Held::TooBig,
            Some(found) => Held::Path(route_path(&found.key, found.kind)),
        }
    }

    /// The route path of `source` in the main list. A thumbnail held for it is copied there, without a download, so a
    /// later search cannot push out the artwork of the song that is playing. `None` when nothing is held for `source`.
    pub fn adopt(&self, source: &str) -> Option<String> {
        let mut state = self.state.write().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = state.entries.iter().position(|e| e.source == source) {
            return state.renew(at, self.at(Instant::now()));
        }
        let (kind, bytes, len, origin, apple) = state
            .thumbs
            .iter()
            .find(|entry| entry.source == source)
            .map(|entry| {
                (
                    entry.kind,
                    entry.bytes.clone(),
                    entry.len,
                    entry.origin.clone(),
                    entry.apple,
                )
            })?;
        let from = state.thumbs.iter().find(|entry| entry.source == source);
        let (addon, let_go) = from.map(|entry| (entry.addon.clone(), entry.let_go))?;
        let path = self.insert_main(&mut state, source, kind, (bytes, len), origin, apple);
        if let Some(copy) = state.entries.back_mut() {
            (copy.addon, copy.let_go) = (addon, let_go);
        }
        Some(path)
    }

    fn find<'a>(
        state: &'a MemoryArtState,
        source: &str,
        kind: Option<ArtKind>,
    ) -> Option<&'a MemoryArtEntry> {
        state
            .entries
            .iter()
            .chain(state.thumbs.iter())
            .find(|entry| entry.source == source && kind.is_none_or(|kind| entry.kind == kind))
    }

    fn fresh_key(&self, state: &mut MemoryArtState) -> ArtKey {
        use std::hash::BuildHasher;
        state.next = state.next.wrapping_add(1);
        let low = self.seed.hash_one(("banana-art", state.next));
        let high = self.seed.hash_one((state.next, "banana-art"));
        let mut raw = [0u8; 16];
        raw[..8].copy_from_slice(&low.to_le_bytes());
        raw[8..].copy_from_slice(&high.to_le_bytes());
        ArtKey::from_bytes(raw)
    }

    fn insert_main(
        &self,
        state: &mut MemoryArtState,
        source: &str,
        kind: ArtKind,
        (bytes, len): (Option<Arc<[u8]>>, usize),
        origin: Option<String>,
        apple: bool,
    ) -> String {
        let now = self.at(Instant::now());
        let known = |entry: &MemoryArtEntry| entry.source == source && entry.kind == kind;
        if let Some(at) = state.entries.iter().position(known) {
            let found = &mut state.entries[at];
            found.apple &= apple;
            let key = found.key;
            if let Some(bytes) = bytes {
                state.wake(&key, kind, bytes, now);
            }
            state.renew(at, now);
            return route_path(&key, kind);
        }
        let key = self.fresh_key(state);
        MemoryArtState::make_room(
            &mut state.entries,
            &state.leases,
            bytes.as_ref().map_or(0, |bytes| bytes.len()),
            MEMORY_ART_CAP,
            MEMORY_ART_MAX_BYTES,
        );
        state.entries.push_back(MemoryArtEntry {
            key,
            kind,
            source: source.to_owned(),
            bytes,
            len,
            used: now.into(),
            origin,
            apple,
            addon: None,
            let_go: false,
        });
        route_path(&key, kind)
    }

    /// Every image held, in all three lists.
    pub fn len(&self) -> usize {
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        state.entries.len() + state.thumbs.len() + state.hires.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn get(&self, key: &ArtKey, kind: ArtKind) -> Option<Arc<[u8]>> {
        let now = self.at(Instant::now());
        let state = self.state.read().unwrap_or_else(|e| e.into_inner());
        state
            .all()
            .find(|entry| entry.key == *key && entry.kind == kind)
            .and_then(|entry| {
                entry.used.store(now, Ordering::Relaxed);
                entry.bytes.clone()
            })
            .or_else(|| {
                let (held, held_kind, bytes) = state.motion.still.as_ref()?;
                (held == key && *held_kind == kind).then(|| Arc::clone(bytes))
            })
    }
}

/// The answer of [`MemoryArt::held_within`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Held {
    /// Nothing is held under that source.
    Missing,
    /// An image is held but is larger than the limit asked for.
    TooBig,
    /// An image within the limit: its route path.
    Path(String),
}

/// The page's path for a key: the route without its origin.
fn route_path(key: &ArtKey, kind: ArtKind) -> String {
    format!("/art/{}.{}", key.to_hex(), kind.extension())
}

/// Reads a page path (`/art/<32 lowercase hex>.jpg|png|webp`) back into its key, or `None` for anything else.
pub fn parse_path(path: &str) -> Option<(ArtKey, ArtKind)> {
    key_and_kind(path.as_bytes().strip_prefix(b"/art/")?)
}

/// `<32 lowercase hex>.jpg`, `.png` or `.webp`, byte for byte.
fn key_and_kind(name: &[u8]) -> Option<(ArtKey, ArtKind)> {
    let (hex, extension) = name.split_at_checked(KEY_HEX_LEN)?;
    let kind = match extension {
        b".jpg" => ArtKind::Jpeg,
        b".png" => ArtKind::Png,
        b".webp" => ArtKind::Webp,
        _ => return None,
    };
    Some((ArtKey::from_hex_bytes(hex)?, kind))
}

/// The library's artwork files plus the in-memory SoundCloud artwork, behind
/// the one art route.
pub struct ArtSources {
    files: Arc<dyn ArtSource>,
    memory: Arc<MemoryArt>,
}

impl fmt::Debug for ArtSources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArtSources")
            .field("memory", &self.memory)
            .finish_non_exhaustive()
    }
}

impl ArtSources {
    pub fn new(files: Arc<dyn ArtSource>, memory: Arc<MemoryArt>) -> Self {
        Self { files, memory }
    }
}

impl ArtSource for ArtSources {
    fn lookup(&self, key: &ArtKey, kind: ArtKind) -> Option<ArtFile> {
        self.files.lookup(key, kind)
    }

    fn bytes(&self, key: &ArtKey, kind: ArtKind) -> Option<Arc<[u8]>> {
        self.memory.get(key, kind)
    }

    fn rested(&self, key: &ArtKey, kind: ArtKind) -> Option<Rested> {
        self.memory.rested(key, kind)
    }

    fn apple(&self) -> Option<Connect> {
        self.memory.apple.get().copied()
    }

    fn wake(&self, key: &ArtKey, kind: ArtKind, bytes: &[u8]) {
        self.memory.wake(key, kind, bytes);
    }

    fn rest(&self, now: Instant) -> Option<Duration> {
        self.memory.rest(now)
    }

    fn clip(&self, key: &ArtKey) -> Option<Arc<[u8]>> {
        self.memory.motion_clip(key)
    }
}

/// A shared key-to-file table. The worker swaps it as a whole after each scan.
#[derive(Default)]
pub struct ArtMap {
    entries: RwLock<HashMap<ArtKey, ArtFile>>,
}

impl fmt::Debug for ArtMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArtMap").field("len", &self.len()).finish()
    }
}

impl ArtMap {
    /// Replaces every entry. Readers see the old table or the new one, never a mix.
    pub fn replace(&self, entries: impl IntoIterator<Item = (ArtKey, ArtFile)>) {
        let next: HashMap<ArtKey, ArtFile> = entries.into_iter().collect();
        *self.entries.write().unwrap_or_else(|e| e.into_inner()) = next;
    }

    pub fn len(&self) -> usize {
        self.entries.read().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl ArtSource for ArtMap {
    fn lookup(&self, key: &ArtKey, kind: ArtKind) -> Option<ArtFile> {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .filter(|file| file.kind == kind)
            .cloned()
    }
}

/// Matches `GET banana://localhost/art/<32 lowercase hex>.jpg|.png|.webp` and nothing
/// else: byte-wise, no decoding, no query, no fragment, no path logic.
pub fn match_art_request(method: &str, uri: &str) -> Option<(ArtKey, ArtKind)> {
    if method != "GET" {
        return None;
    }
    key_and_kind(uri.as_bytes().strip_prefix(ART_PREFIX.as_bytes())?)
}

/// Matches the address of a cover's small copy in the same way: the cover's own, with `.small` before the type.
pub fn match_small_request(method: &str, uri: &str) -> Option<(ArtKey, ArtKind)> {
    if method != "GET" {
        return None;
    }
    let name = uri.as_bytes().strip_prefix(ART_PREFIX.as_bytes())?;
    let (hex, extension) = name.split_at_checked(KEY_HEX_LEN)?;
    let kind = match extension {
        b".small.jpg" => ArtKind::Jpeg,
        b".small.png" => ArtKind::Png,
        _ => return None,
    };
    Some((ArtKey::from_hex_bytes(hex)?, kind))
}

/// Whether the artwork route answers this request, for a cover or its small copy.
pub fn is_art_request(method: &str, uri: &str) -> bool {
    match_art_request(method, uri).is_some() || match_small_request(method, uri).is_some()
}

/// A served image: the exact headers and the file bytes.
#[derive(Debug, PartialEq, Eq)]
pub struct ArtBody {
    pub headers: UiHeaders,
    pub bytes: Vec<u8>,
    /// The cover, when its small copy was asked for and never tried.
    pub no_copy: Option<PathBuf>,
}

/// Reads one regular file of at most `cap` bytes. Anything else is `None`.
pub fn read_capped(path: &std::path::Path, cap: u64) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > cap {
        return None;
    }
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).ok()?);
    // One byte past the cap catches a file that grew after the length check.
    file.take(cap + 1).read_to_end(&mut bytes).ok()?;
    (u64::try_from(bytes.len()).ok()? <= cap).then_some(bytes)
}

/// Resolves an artwork request. `None` means "answer with the ordinary 404":
/// not an artwork URL, not a GET, an unlisted key, a type that differs from the
/// one recorded at scan time, or a file that is missing, empty or over the cap.
/// While a cover has no small copy, or if it gets none, the cover itself is the answer.
pub fn serve_art(source: &dyn ArtSource, method: &str, uri: &str) -> Option<ArtBody> {
    let small = match_small_request(method, uri);
    let (key, requested) = small.or_else(|| match_art_request(method, uri))?;
    if let Some(bytes) = source.bytes(&key, requested) {
        return Some(ArtBody {
            headers: requested.headers(),
            bytes: bytes.to_vec(),
            no_copy: None,
        });
    }
    let listed = source.lookup(&key, requested)?;
    // The source already matches the type; this keeps the rule even for a loose source.
    if listed.kind != requested {
        return None;
    }
    let copy = small.map(|_| small_cover_path(&listed.path));
    if let Some(copy) = &copy
        && let Some(bytes) = read_capped(copy, MAX_ART_BYTES)
        && bytes.ends_with(JPEG_END)
    {
        return Some(ArtBody {
            headers: ArtKind::Jpeg.headers(),
            bytes,
            no_copy: None,
        });
    }
    let bytes = read_capped(&listed.path, MAX_ART_BYTES)?;
    Some(ArtBody {
        headers: listed.kind.headers(),
        bytes,
        no_copy: copy
            .is_some_and(|copy| !copy.exists())
            .then_some(listed.path),
    })
}

/// Turns the result of [`serve_art`] into status, headers and body. A miss uses
/// the existing UI answer, which is the same 404 as any unknown URL. Non-art
/// requests (the page and its fonts) keep their inline path.
pub fn response_parts(
    method: &str,
    uri: &str,
    served: Option<ArtBody>,
) -> (u16, UiHeaders, Cow<'static, [u8]>) {
    match served {
        Some(art) => (200, art.headers, Cow::Owned(art.bytes)),
        None => {
            let (status, headers, body) = serve_ui_asset(method, uri);
            (status, headers, Cow::Borrowed(body))
        }
    }
}

/// Every motion clip URL starts with exactly this.
pub const MEDIA_PREFIX: &str = "banana://localhost/media/";
/// The most bytes one range answer carries. The video element asks for the rest itself.
pub const MAX_RANGE_BYTES: usize = 4 * 1024 * 1024;

/// Matches `GET banana://localhost/media/<32 lowercase hex>.mp4` and nothing else, the same way artwork is matched.
pub fn match_media_request(method: &str, uri: &str) -> Option<ArtKey> {
    if method != "GET" {
        return None;
    }
    let hex = uri
        .as_bytes()
        .strip_prefix(MEDIA_PREFIX.as_bytes())?
        .strip_suffix(b".mp4")?;
    ArtKey::from_hex_bytes(hex)
}

/// A served clip or part of one.
#[derive(Debug, PartialEq, Eq)]
pub struct ClipBody {
    pub status: u16,
    /// `Content-Range` of a partial or refused answer.
    pub range: Option<String>,
    pub bytes: Vec<u8>,
}

/// Answers a video element: the whole clip without a `Range` header, else the one range asked for (status 206), at most
/// [`MAX_RANGE_BYTES`] of it. A range that starts past the end, or one Banana does not read, gets 416.
pub fn serve_clip(clip: &[u8], range: Option<&str>) -> ClipBody {
    let Some(range) = range else {
        return ClipBody {
            status: 200,
            range: None,
            bytes: clip.to_vec(),
        };
    };
    let len = clip.len();
    let span = || -> Option<(usize, usize)> {
        let (from, to) = range.strip_prefix("bytes=")?.split_once('-')?;
        let number = |text: &str| {
            (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
                .then(|| text.parse::<usize>().ok())
                .flatten()
        };
        let last = len.checked_sub(1)?;
        // `bytes=-n` is the last n bytes.
        if from.is_empty() {
            let tail = number(to)?.min(len);
            return (tail > 0).then(|| (len - tail, last));
        }
        let start = number(from)?;
        let end = if to.is_empty() {
            last
        } else {
            number(to)?.min(last)
        };
        (start <= end).then_some((start, end))
    };
    match span() {
        Some((start, end)) => {
            let end = end.min(start + (MAX_RANGE_BYTES - 1));
            ClipBody {
                status: 206,
                range: Some(format!("bytes {start}-{end}/{len}")),
                bytes: clip[start..=end].to_vec(),
            }
        }
        None => ClipBody {
            status: 416,
            range: Some(format!("bytes */{len}")),
            bytes: Vec::new(),
        },
    }
}

pub(crate) type Reply = Box<dyn FnOnce(Option<ArtBody>) + Send>;
type ClipReply = Box<dyn FnOnce(Option<ClipBody>) + Send>;

enum ArtJob {
    Image {
        method: String,
        uri: String,
        reply: Reply,
    },
    Clip {
        key: ArtKey,
        range: Option<String>,
        reply: ClipReply,
    },
}

/// Makes a small JPEG of a cover's bytes. `None` for a cover that is better shown as it is.
pub type Shrink = fn(&[u8]) -> Option<Vec<u8>>;

/// Makes the small copies that were asked for and never tried.
///
/// This is where Banana itself reads a picture, and a picture can be made to do harm. Only files of the art folder come here:
/// covers the scan took out of the listener's own songs, or found beside them as `cover.jpg`, `folder.jpg` or `front.png`,
/// up to [`MAX_ART_BYTES`] and 4096 pixels a side. No picture from the web, a service or an add-on does. One that is broken
/// gets no copy, a panic included, and the page goes on showing the cover itself. One that ends Banana or takes forever does
/// so once: [`SmallCovers::make`] never reads a cover again. The thread does nothing else, so no other picture waits for it.
fn make_small_covers(covers: mpsc::Receiver<PathBuf>, shrink: Shrink, pause: Duration) {
    let mut copies = None;
    for cover in covers {
        thread::sleep(pause);
        let copies =
            copies.get_or_insert_with(|| SmallCovers::open(cover.parent().unwrap_or(&cover)));
        copies.make(&cover, || {
            let bytes = read_capped(&cover, MAX_ART_BYTES)?;
            catch_unwind(|| shrink(&bytes)).ok().flatten()
        });
    }
}

/// Lets the images nobody uses rest when that is due, and says when to look again.
pub(crate) fn look(source: &dyn ArtSource, due: Option<Instant>, now: Instant) -> Option<Instant> {
    match due {
        Some(at) if at <= now && now - at >= SLEPT => Some(now + ART_REST_AFTER),
        Some(at) if at <= now => source.rest(now).map(|wait| now + wait.max(REST_PAUSE)),
        due => due,
    }
}

/// One reader thread for artwork. Requests queue here, so file reads never run
/// on the window thread. A rested cover is downloaded on threads of its own, so no other picture waits for it. Dropping the
/// reader stops the thread, and the one that makes the small copies.
pub struct ArtReader {
    jobs: mpsc::Sender<ArtJob>,
}

impl fmt::Debug for ArtReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArtReader").finish_non_exhaustive()
    }
}

impl ArtReader {
    pub fn spawn(source: Arc<dyn ArtSource>, shrink: Shrink) -> io::Result<Self> {
        Self::spawn_with(source, shrink, COPY_PAUSE, from_the_web)
    }

    pub(crate) fn spawn_with(
        source: Arc<dyn ArtSource>,
        shrink: Shrink,
        pause: Duration,
        connect: Connect,
    ) -> io::Result<Self> {
        let (covers, wanted) = mpsc::channel();
        thread::Builder::new()
            .name("banana-small-art".into())
            .spawn(move || make_small_covers(wanted, shrink, pause))?;
        let (jobs, queue) = mpsc::channel::<ArtJob>();
        thread::Builder::new()
            .name("banana-art".into())
            .spawn(move || {
                let again = Arc::new(Again::new(Arc::clone(&source), connect));
                // When the next image may rest. Nothing is due before a picture was asked for, so the thread sleeps then.
                let mut due: Option<Instant> = None;
                loop {
                    let now = Instant::now();
                    due = look(&*source, due, now);
                    let job = match due {
                        Some(due) => match queue.recv_timeout(due.saturating_duration_since(now)) {
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            job => job.ok(),
                        },
                        None => queue.recv().ok(),
                    };
                    let Some(job) = job else { return };
                    match job {
                        ArtJob::Image { method, uri, reply } => {
                            let mut served = serve_art(&*source, &method, &uri);
                            due = due.or_else(|| Some(Instant::now() + ART_REST_AFTER));
                            if served.is_none()
                                && let Some((key, kind)) = match_art_request(&method, &uri)
                                && source.rested(&key, kind).is_some()
                            {
                                again.get(key, kind, reply);
                                continue;
                            }
                            let no_copy = served.as_mut().and_then(|art| art.no_copy.take());
                            reply(served);
                            if let Some(cover) = no_copy {
                                let _ = covers.send(cover);
                            }
                        }
                        ArtJob::Clip { key, range, reply } => {
                            reply(
                                source
                                    .clip(&key)
                                    .map(|clip| serve_clip(&clip, range.as_deref())),
                            );
                        }
                    }
                }
            })?;
        Ok(Self { jobs })
    }

    /// Queues a request. `reply` runs on the reader thread with the result, or
    /// at once with `None` if the reader has stopped, so a request is never left
    /// unanswered.
    pub fn submit(
        &self,
        method: &str,
        uri: &str,
        reply: impl FnOnce(Option<ArtBody>) + Send + 'static,
    ) {
        let job = ArtJob::Image {
            method: method.to_owned(),
            uri: uri.to_owned(),
            reply: Box::new(reply),
        };
        if let Err(mpsc::SendError(ArtJob::Image { reply, .. })) = self.jobs.send(job) {
            reply(None);
        }
    }

    /// Queues a clip request, copied off the window thread like a picture. `reply` gets `None` for a clip not held.
    pub fn submit_clip(
        &self,
        key: ArtKey,
        range: Option<String>,
        reply: impl FnOnce(Option<ClipBody>) + Send + 'static,
    ) {
        let job = ArtJob::Clip {
            key,
            range,
            reply: Box::new(reply),
        };
        if let Err(mpsc::SendError(ArtJob::Clip { reply, .. })) = self.jobs.send(job) {
            reply(None);
        }
    }
}
