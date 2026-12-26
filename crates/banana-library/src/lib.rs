//! Bounded local library scanning. The desktop owns the worker and cache location.

mod art;
mod cache;
mod lyrics;
mod lyrics_search;
mod media;
mod snapshot;
#[cfg(test)]
mod tests;

pub use art::{ArtFile, ArtIndex, SmallCovers, small_cover_path};
pub use banana_ipc::{LocalLibrary, Skipped};
pub use cache::{CacheError, ScanCache};
pub use lyrics::{read_lyrics, read_names, read_tag_names_file};
pub use lyrics_search::{LyricStamp, LyricWords, MAX_SHOWN_CHARS, fold_words, lyric_stamp};

/// What one scan is asked to do beyond reading the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanOptions {
    /// Use the cover inside a file before cover.jpg, folder.jpg and front.png in its folder. With this off the folder
    /// picture comes first and the embedded cover is the fallback.
    pub prefer_embedded: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            prefer_embedded: true,
        }
    }
}

use banana_core::ids::LocalId;
use cache::Records;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, Metadata},
    io::ErrorKind,
    panic::catch_unwind,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use walkdir::WalkDir;

const MAX_DEPTH: usize = 32;
/// Folders and music files one scan looks at. Other files do not count. A whole drive has far more folders than a
/// music folder, so this sits well above the number of songs. Tests use a small one.
const MAX_ENTRIES: usize = if cfg!(test) { 3_000 } else { 500_000 };
/// Files a scan remembers as refused, so that the saved cache stays small enough to load.
const MAX_REFUSED: usize = 50_000;
const MAX_TRACKS: u32 = 50_000;
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Failure {
    Unsupported,
    Unreadable,
    OverCap,
    /// Another program holds the file open without sharing it, so it could not be read this time. Shown as unreadable,
    /// but never kept in the cache: the file may be fine a moment later, and its size and time will not have changed.
    Busy,
}

impl Failure {
    fn count(self, skipped: &mut Skipped) {
        match self {
            Self::Unsupported => skipped.unsupported += 1,
            Self::Unreadable | Self::Busy => skipped.unreadable += 1,
            Self::OverCap => skipped.over_cap += 1,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct PathIndex(BTreeMap<String, Listed>);

#[derive(Clone, Debug)]
struct Listed {
    path: PathBuf,
    tag_names_file: Option<bool>,
}

impl PathIndex {
    pub fn get(&self, id: &LocalId) -> Option<&Path> {
        self.path(id.as_str())
    }

    /// Whether the song's title tag says the same as its file name, so that this name is a title. False for a song the
    /// library named after its file. None when the names are the same and the song was saved by Banana 0.2.4 or older,
    /// which did not note where a title came from: only the file can tell, see [`read_tag_names_file`].
    pub fn tag_names_file(&self, id: &LocalId) -> Option<bool> {
        self.0.get(id.as_str())?.tag_names_file
    }

    /// The file of the song with this id.
    pub fn path(&self, id: &str) -> Option<&Path> {
        self.0.get(id).map(|song| song.path.as_path())
    }

    /// Every song's id and file.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.0
            .iter()
            .map(|(id, song)| (id.as_str(), song.path.as_path()))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScanOutput {
    pub library: LocalLibrary,
    pub paths: PathIndex,
    pub art: ArtIndex,
    pub skipped: Skipped,
    pub cache: ScanCache,
    /// How many files could not be opened because another program held them locked. They are counted as unreadable but
    /// not cached, so the next scan reads them again. A caller that watches folders can ask for that scan later.
    pub busy: u32,
    /// A cancelled scan returns its partial result. Keep the previous snapshot
    /// and cache if the desktop needs to continue serving the old library.
    pub cancelled: bool,
}

/// Scans existing roots and reuses records with matching paths, sizes and mtimes.
/// Use the app-owned art directory. Progress reports the number of playable files.
/// Pass an empty previous cache to rebuild embedded artwork after clearing it.
pub fn scan(
    roots: &[PathBuf],
    previous: &ScanCache,
    art_dir: &Path,
    cancel: &AtomicBool,
    progress: impl FnMut(u32),
) -> ScanOutput {
    scan_with(
        roots,
        previous,
        art_dir,
        cancel,
        ScanOptions::default(),
        progress,
    )
}

/// [`scan`] with options. The choice is kept in the returned cache, so a library rebuilt from that cache picks its artwork
/// the same way.
pub fn scan_with(
    roots: &[PathBuf],
    previous: &ScanCache,
    art_dir: &Path,
    cancel: &AtomicBool,
    options: ScanOptions,
    mut progress: impl FnMut(u32),
) -> ScanOutput {
    if cancel.load(Ordering::Relaxed) {
        return ScanOutput {
            cancelled: true,
            ..ScanOutput::default()
        };
    }
    media::configure_tags();
    let mut cache = ScanCache::default();
    let gone;
    (cache.roots, cache.aliases, gone) = resolve_roots(roots, previous, &mut cache.skipped);
    cache.missing = gone;
    cache.folder_art_first = !options.prefer_embedded;
    // Collected on their own: the cache shares its records and is only given the finished ones.
    let mut records = Records::new();
    let mut entries = 0;
    let mut refused = 0;
    let mut tracks = 0;
    let mut busy = 0;
    let mut folders = HashMap::new();
    let mut art_store = art::ArtStore::new(art_dir);
    for (path, record) in previous.records.iter() {
        if !cache.roots.iter().any(|root| path.starts_with(root)) {
            continue;
        }
        let embedded = record
            .track
            .as_ref()
            .ok()
            .and_then(|track| track.embedded_art.as_deref());
        for route in embedded.into_iter().chain(record.folder_art.as_deref()) {
            art_store.keep(route);
        }
    }
    if !cancel.load(Ordering::Relaxed) {
        let _ = art_store.make_room(0);
    }
    let old_art = ArtIndex::open(art_dir);
    'roots: for root in &cache.roots.clone() {
        if cache.is_missing(root) {
            keep_records(root, previous, &mut records, &mut tracks);
            progress(tracks);
            continue;
        }
        let mut walk = WalkDir::new(root)
            .follow_links(false)
            .follow_root_links(false)
            .max_depth(MAX_DEPTH)
            .into_iter();
        // Folders and files that are there but could not be looked at this time. Their songs stay as they were.
        let mut unseen = Vec::new();
        while !cancel.load(Ordering::Relaxed) {
            let Some(entry) = walk.next() else { break };
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    Failure::Unreadable.count(&mut cache.skipped);
                    if let Some(path) = error.path()
                        && error
                            .io_error()
                            .is_none_or(|io| io.kind() != ErrorKind::NotFound)
                    {
                        unseen.push(path.to_path_buf());
                    }
                    continue;
                }
            };
            if entry.path_is_symlink() {
                continue;
            }
            let directory = entry.file_type().is_dir();
            if !directory && (!entry.file_type().is_file() || !allowed_extension(entry.path())) {
                continue;
            }
            if entries == MAX_ENTRIES {
                Failure::OverCap.count(&mut cache.skipped);
                break 'roots;
            }
            entries += 1;
            let metadata = match fs::symlink_metadata(entry.path()) {
                Ok(metadata) => metadata,
                Err(error) => {
                    if directory {
                        walk.skip_current_dir();
                    }
                    if error.kind() != ErrorKind::NotFound {
                        unseen.push(entry.path().to_path_buf());
                    }
                    Failure::Unreadable.count(&mut cache.skipped);
                    continue;
                }
            };
            // The chosen folder is taken even when Windows marks it hidden, as it marks the top of a drive.
            if (entry.depth() > 0 && hidden(entry.path(), &metadata))
                || metadata.file_type().is_symlink()
            {
                if directory {
                    walk.skip_current_dir();
                }
                continue;
            }
            if directory {
                if entry.depth() == MAX_DEPTH {
                    Failure::OverCap.count(&mut cache.skipped);
                }
                continue;
            }
            if tracks == MAX_TRACKS || metadata.len() > MAX_FILE_BYTES {
                Failure::OverCap.count(&mut cache.skipped);
                continue;
            }
            let path = entry.into_path();
            if path.to_str().is_none() {
                Failure::Unreadable.count(&mut cache.skipped);
                continue;
            }
            let stamp = cache::Stamp::from_metadata(&metadata);
            let reusable = previous
                .records
                .get(&path)
                .filter(|record| stamp.modified.is_some() && record.stamp == stamp);
            let current = reusable
                .filter(|record| record.still_current())
                // Earlier builds dropped Opus files, or listed them without their channels. Read them again.
                .filter(|record| {
                    !media::is_opus(&path)
                        || matches!(&record.track, Ok(track) if track.opus_channels.is_some())
                })
                // Its own cover is gone from the art folder, as earlier builds deleted the oldest ones. Read it again.
                .filter(|record| {
                    !matches!(&record.track, Ok(track) if track
                        .embedded_art
                        .as_deref()
                        .is_some_and(|route| old_art.get(route).is_none()))
                });
            let mut tags_read = cache::TAGS_READ;
            let track = current
                .map(|record| record.track.clone())
                .unwrap_or_else(|| {
                    let read = catch_unwind(|| media::read(&path))
                        .unwrap_or(Err(Failure::Unreadable))
                        .map(|(mut track, cover)| {
                            track.embedded_art = cover.and_then(|bytes| art_store.persist(&bytes));
                            track
                        });
                    // An unchanged song that cannot be read just now stays as it was, and is tried again next scan.
                    match reusable {
                        Some(old) if read.is_err() && old.track.is_ok() => {
                            tags_read = old.tags_read;
                            old.track.clone()
                        }
                        _ => read,
                    }
                });
            if matches!(track, Err(Failure::Busy)) {
                Failure::Busy.count(&mut cache.skipped);
                busy += 1;
                continue;
            }
            // A file that would not even open may be fine next time, with the same size and date: do not remember it
            // as refused.
            if matches!(track, Err(Failure::Unreadable)) && fs::File::open(&path).is_err() {
                Failure::Unreadable.count(&mut cache.skipped);
                continue;
            }
            let mut folder_art = None;
            match &track {
                Ok(track) => {
                    tracks += 1;
                    let has_embedded = track.embedded_art.as_deref().is_some_and(|route| {
                        // Only a cover read just now is known to be in the art folder.
                        let fresh = current.is_none() && tags_read == cache::TAGS_READ;
                        fresh || old_art.get(route).is_some()
                    });
                    // With embedded artwork preferred, the folder picture is only read for a song with no cover of its
                    // own; otherwise it is read for every folder, because it comes first.
                    if (!has_embedded || !options.prefer_embedded)
                        && !cancel.load(Ordering::Relaxed)
                        && let Some(parent) = path.parent()
                    {
                        folder_art = folders
                            .entry(parent.to_path_buf())
                            .or_insert_with(|| art_store.sidecar(parent))
                            .clone();
                    }
                    progress(tracks);
                }
                Err(reason) => {
                    reason.count(&mut cache.skipped);
                    if refused == MAX_REFUSED {
                        continue;
                    }
                    refused += 1;
                }
            }
            records.insert(
                path,
                cache::Record {
                    stamp,
                    track,
                    folder_art,
                    tags_read,
                },
            );
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        for hidden_from_us in &unseen {
            keep_records(hidden_from_us, previous, &mut records, &mut tracks);
        }
        // A drive pulled out during the walk must not take the songs it had not listed yet.
        if fs::symlink_metadata(root).is_err() {
            keep_records(root, previous, &mut records, &mut tracks);
            let lost: Vec<_> = roots
                .iter()
                .filter(|listed| cache.aliases.get(*listed) == Some(root))
                .cloned()
                .collect();
            cache.missing.extend(lost);
        }
    }
    let cancelled = cancel.load(Ordering::Relaxed);
    cache.records = Arc::new(records);
    cache.share_unchanged(previous);
    let (library, paths, art) = snapshot::build(&cache, art_dir);
    ScanOutput {
        library,
        paths,
        art,
        skipped: cache.skipped,
        cache,
        busy,
        cancelled,
    }
}

/// The songs of a folder that cannot be reached, as the last scan that saw it left them.
fn keep_records(root: &Path, previous: &ScanCache, records: &mut Records, tracks: &mut u32) {
    for (path, record) in previous.records.iter() {
        if !path.starts_with(root) || records.get(path).is_some_and(|new| new.track.is_ok()) {
            continue;
        }
        if record.track.is_ok() {
            if *tracks == MAX_TRACKS {
                continue;
            }
            *tracks += 1;
        }
        records.insert(path.clone(), record.clone());
    }
}

/// The folders a scan covers, how each listed folder is written on disk, and the listed folders that cannot be reached.
/// A folder that cannot be reached is still covered when an earlier scan saw it; one that was never seen is skipped.
type Roots = (Vec<PathBuf>, BTreeMap<PathBuf, PathBuf>, Vec<PathBuf>);

fn resolve_roots(listed: &[PathBuf], previous: &ScanCache, skipped: &mut Skipped) -> Roots {
    let mut present = Vec::new();
    let mut away = Vec::new();
    let mut aliases = BTreeMap::new();
    for path in listed {
        let found = fs::symlink_metadata(path);
        let canonical = match &found {
            Ok(meta) if meta.is_dir() => fs::canonicalize(path).ok(),
            _ => None,
        };
        if let Some(canonical) = canonical {
            aliases.insert(path.clone(), canonical.clone());
            present.push(canonical);
            continue;
        }
        // A file or a link now at that path is not a folder that went away.
        let seen = found.is_err().then(|| previous.seen_as(path)).flatten();
        match seen {
            Some(canonical) => {
                aliases.insert(path.clone(), canonical.clone());
                away.push((path.clone(), canonical));
            }
            None => Failure::Unreadable.count(skipped),
        }
    }
    // Inside a folder that is there, what is not on disk was deleted.
    away.retain(|(_, gone)| !present.iter().any(|parent| gone.starts_with(parent)));
    let mut roots = present;
    let missing = away.iter().map(|(listed, _)| listed.clone()).collect();
    roots.extend(away.into_iter().map(|(_, canonical)| canonical));
    (outermost(roots), aliases, missing)
}

/// The folders that are not inside another one of the list, in order.
fn outermost(mut roots: Vec<PathBuf>) -> Vec<PathBuf> {
    roots.sort_by_cached_key(|path| path.components().count());
    let mut unique: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !unique.iter().any(|parent| root.starts_with(parent)) {
            unique.push(root);
        }
    }
    unique.sort_unstable();
    unique
}

/// A file a scan or the player reads: music, a folder cover or a lyrics file.
pub fn is_library_file(path: &Path) -> bool {
    allowed_extension(path)
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lrc"))
        || path.file_name().is_some_and(|name| {
            art::FOLDER_COVERS
                .iter()
                .any(|cover| name.eq_ignore_ascii_case(cover))
        })
}

fn allowed_extension(path: &Path) -> bool {
    const EXTENSIONS: &[&str] = &[
        "flac", "m4a", "mp4", "alac", "aac", "mp3", "wav", "aif", "aiff", "ogg", "oga", "opus",
    ];
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

#[cfg(windows)]
fn hidden(_path: &Path, metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN_OR_SYSTEM: u32 = 0x02 | 0x04;
    metadata.file_attributes() & HIDDEN_OR_SYSTEM != 0
}

#[cfg(not(windows))]
fn hidden(path: &Path, _metadata: &Metadata) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with('.'))
}

/// Whether `title` is the name of the file `path`, whatever the case, spaces and marks.
fn names_file(path: &Path, title: &str) -> bool {
    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
        return false;
    };
    let mut letters = plain_letters(title).peekable();
    title == stem || letters.peek().is_some() && letters.eq(plain_letters(stem))
}

/// The letters and digits of a name in lower case, to compare names.
pub fn plain_letters(name: &str) -> impl Iterator<Item = char> {
    name.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
}

fn local_id(path: &Path) -> Option<LocalId> {
    let normalized = normalized_path(path.to_str()?);
    let digest = Sha256::digest(normalized.as_bytes());
    Some(LocalId::from_bytes(
        digest[..16].try_into().expect("SHA-256 has 32 bytes"),
    ))
}

fn normalized_path(path: &str) -> String {
    if !cfg!(windows) {
        return path.to_owned();
    }
    let path = path.replace('/', "\\");
    if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    let mut path = path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned();
    if path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && path.as_bytes().get(1) == Some(&b':')
    {
        path[..1].make_ascii_lowercase();
    }
    path
}
