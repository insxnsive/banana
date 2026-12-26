use crate::{ArtIndex, Failure, LocalLibrary, PathIndex, Skipped, media::Track, snapshot};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

/// Room for the largest scan: 50,000 songs and as many refused files, each with a long path and full tags. A cache
/// over this is not saved, and every start would then read the whole library again.
const MAX_CACHE_BYTES: u64 = 96 * 1024 * 1024;
const CACHE_VERSION: u32 = 1;
/// Which tags a scan reads. A song saved under a lower number is read again even when its file is unchanged, and
/// keeps its old record until that works. Raising this does not empty the library, unlike `CACHE_VERSION`.
pub(crate) const TAGS_READ: u8 = 3;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    size: u64,
    pub modified: Option<SystemTime>,
}

impl Stamp {
    pub(crate) fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            size: metadata.len(),
            modified: metadata.modified().ok(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub stamp: Stamp,
    pub track: Result<Track, Failure>,
    pub folder_art: Option<String>,
    #[serde(default)]
    pub tags_read: u8,
}

impl Record {
    /// Whether an unchanged file needs no second read. 3 reads tags leniently and keeps the year of a longer date, so
    /// it changes nothing for a song that 2 already listed with its year. Refused files are read again.
    pub(crate) fn still_current(&self) -> bool {
        self.tags_read >= TAGS_READ
            || (self.tags_read == 2
                && matches!(&self.track, Ok(track) if !track.released.is_empty()))
    }
}

pub(crate) type Records = BTreeMap<PathBuf, Record>;

/// What a scan found. A copy shares the records, which are never changed once a scan has made them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScanCache {
    version: u32,
    pub(crate) roots: Vec<PathBuf>,
    #[serde(serialize_with = "write_records", deserialize_with = "read_records")]
    pub(crate) records: Arc<Records>,
    pub(crate) skipped: Skipped,
    /// True when the scan that wrote this cache was asked to prefer folder artwork (cover.jpg and the like) over the
    /// cover inside the file. Caches written before the choice existed load as false: embedded artwork first.
    #[serde(default)]
    pub(crate) folder_art_first: bool,
    /// Each listed folder and how it was written on disk when a scan last saw it. A mapped or unplugged drive cannot
    /// be asked for that while it is away.
    #[serde(default)]
    pub(crate) aliases: BTreeMap<PathBuf, PathBuf>,
    /// The listed folders that could not be reached. Their songs are the ones seen before.
    #[serde(default)]
    pub(crate) missing: Vec<PathBuf>,
    /// The size and time of the file that holds exactly this cache, once one does. Shared by the copies.
    #[serde(skip)]
    on_disk: Arc<Mutex<Option<Stamp>>>,
    /// The records were let go ([`ScanCache::rest`]) and are read from the file again for the next scan.
    #[serde(skip)]
    resting: Option<Resting>,
}

/// What a resting cache still has to do once its records are back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resting {
    AsSaved,
    /// [`ScanCache::without_art`] was asked for meanwhile.
    WithoutArt,
}

fn write_records<S: Serializer>(records: &Records, serializer: S) -> Result<S::Ok, S::Error> {
    records.serialize(serializer)
}

fn read_records<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Arc<Records>, D::Error> {
    Records::deserialize(deserializer).map(Arc::new)
}

impl Default for ScanCache {
    fn default() -> Self {
        Self {
            version: CACHE_VERSION,
            roots: Vec::new(),
            records: Arc::default(),
            skipped: Skipped::default(),
            folder_art_first: false,
            aliases: BTreeMap::new(),
            missing: Vec::new(),
            on_disk: Arc::default(),
            resting: None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CacheError {
    #[error("library cache I/O failed")]
    Io(#[from] io::Error),
    #[error("library cache exceeds its size limit")]
    TooLarge,
    #[error("library cache encoding failed")]
    Encode(#[from] serde_json::Error),
}

impl ScanCache {
    /// Reads library-cache.json. Missing, corrupt, incompatible, and oversized
    /// caches are treated as empty and can be replaced after the next scan.
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("library-cache.json");
        let mut cache = None;
        if let Ok(metadata) = fs::symlink_metadata(&path)
            && metadata.is_file()
            && metadata.len() <= MAX_CACHE_BYTES
            && let Ok(file) = File::open(path)
        {
            let stamp = file.metadata().ok().map(|file| Stamp::from_metadata(&file));
            let mut bytes = Vec::with_capacity(metadata.len() as usize);
            if file
                .take(MAX_CACHE_BYTES + 1)
                .read_to_end(&mut bytes)
                .is_ok()
                && bytes.len() as u64 <= MAX_CACHE_BYTES
            {
                cache = serde_json::from_slice::<Self>(&bytes).ok().filter(|cache| {
                    cache.version == CACHE_VERSION
                        && cache.records.len() <= crate::MAX_ENTRIES
                        && cache.roots.iter().all(|root| root.is_absolute())
                        && cache.records.keys().all(|path| {
                            cache.roots.iter().any(|root| path.starts_with(root))
                                && !path
                                    .components()
                                    .any(|part| part == std::path::Component::ParentDir)
                        })
                });
                if let Some(cache) = &cache {
                    cache.note_on_disk(stamp);
                }
            }
        }
        cache.unwrap_or_default()
    }

    fn note_on_disk(&self, stamp: Option<Stamp>) {
        *self.on_disk.lock().unwrap_or_else(PoisonError::into_inner) = stamp;
    }

    /// Lets the records go while no scan needs them, when the file holds exactly this cache. The songs and their files are
    /// known without them, and with a big library they take about as much memory as those.
    pub fn rest(&mut self) {
        let known = *self.on_disk.lock().unwrap_or_else(PoisonError::into_inner);
        if known.is_some_and(|known| known.modified.is_some()) && !self.records.is_empty() {
            self.records = Arc::default();
            self.resting = Some(Resting::AsSaved);
        }
    }

    /// This cache with its records, read from the file again after [`Self::rest`]. A file that another scan wrote
    /// meanwhile is as good: every record is checked against its music file. Without a file that can be read, the scan
    /// reads every song again, as a start would.
    #[must_use]
    pub fn awake(self, data_dir: &Path) -> Self {
        let Some(resting) = self.resting else {
            return self;
        };
        let read = Self::load(data_dir);
        let cache = if read.records.is_empty() {
            Self {
                on_disk: Arc::default(),
                resting: None,
                ..self
            }
        } else {
            read
        };
        match resting {
            Resting::AsSaved => cache,
            Resting::WithoutArt => cache.without_art(),
        }
    }

    /// Takes over the records of `previous`, and what is known about its file, when this scan found the same. An
    /// unchanged library is then in memory once, and is not written again.
    pub(crate) fn share_unchanged(&mut self, previous: &Self) {
        if self.records != previous.records {
            return;
        }
        self.records = Arc::clone(&previous.records);
        if self.roots == previous.roots
            && self.skipped == previous.skipped
            && self.folder_art_first == previous.folder_art_first
            && self.aliases == previous.aliases
            && self.missing == previous.missing
        {
            self.on_disk = Arc::clone(&previous.on_disk);
        }
    }

    /// Replaces the cache only after a complete, bounded write. Does nothing when the file already holds this cache.
    pub fn save(&self, data_dir: &Path) -> Result<(), CacheError> {
        fs::create_dir_all(data_dir)?;
        let destination = data_dir.join("library-cache.json");
        let stamp = |path: &Path| {
            let file = fs::symlink_metadata(path).ok()?;
            file.is_file().then(|| Stamp::from_metadata(&file))
        };
        let known = *self.on_disk.lock().unwrap_or_else(PoisonError::into_inner);
        if known.is_some_and(|known| known.modified.is_some()) && known == stamp(&destination) {
            return Ok(());
        }
        let unique = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temporary = data_dir.join(format!("library-cache.{}.{unique}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let result = (|| {
            let mut buffered = BufWriter::new(&mut file);
            let mut limited = CacheWriter {
                file: &mut buffered,
                remaining: MAX_CACHE_BYTES,
                too_large: false,
            };
            if let Err(error) = serde_json::to_writer(&mut limited, self) {
                return Err(if limited.too_large {
                    CacheError::TooLarge
                } else {
                    error.into()
                });
            }
            buffered.flush()?;
            drop(buffered);
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, &destination)?;
            self.note_on_disk(stamp(&destination));
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    /// Reconstitutes a snapshot without opening media files or asking for the folders when the saved
    /// roots still match. A changed folder configuration needs a fresh scan.
    pub fn snapshot(
        &self,
        roots: &[PathBuf],
        art_dir: &Path,
    ) -> Option<(LocalLibrary, PathIndex, ArtIndex)> {
        // The start must not wait for a drive that sleeps or a share that does not answer. The scan after it asks them.
        let seen: Option<Vec<_>> = roots
            .iter()
            .map(|root| self.aliases.get(root).cloned())
            .collect();
        let roots = match seen {
            Some(seen) => crate::outermost(seen),
            None => crate::resolve_roots(roots, self, &mut Skipped::default()).0,
        };
        (self.roots == roots).then(|| snapshot::build(self, art_dir))
    }

    /// The listed folders the scan could not reach.
    pub fn missing(&self) -> &[PathBuf] {
        &self.missing
    }

    /// The songs alone, without their artwork, for a rebuild of the art cache that must not forget a folder that is away,
    /// whether or not a scan has noticed yet. Every file is read again when it can be.
    #[must_use]
    pub fn without_art(&self) -> Self {
        let mut kept = self.clone();
        kept.on_disk = Arc::default();
        if kept.resting.is_some() {
            kept.resting = Some(Resting::WithoutArt);
            return kept;
        }
        let records = Arc::make_mut(&mut kept.records);
        records.retain(|_, record| record.track.is_ok());
        for record in records.values_mut() {
            record.tags_read = 0;
            record.folder_art = None;
        }
        kept
    }

    /// Whether this scan's folder `root` is one it could not reach.
    pub(crate) fn is_missing(&self, root: &Path) -> bool {
        self.missing
            .iter()
            .any(|listed| self.aliases.get(listed).is_some_and(|alias| alias == root))
    }

    /// How an earlier scan wrote the listed folder.
    pub(crate) fn seen_as(&self, listed: &Path) -> Option<PathBuf> {
        let same = |root: &&PathBuf| {
            listed.to_str().zip(root.to_str()).is_some_and(|(a, b)| {
                crate::normalized_path(a).to_lowercase() == crate::normalized_path(b).to_lowercase()
            })
        };
        self.aliases
            .get(listed)
            .filter(|alias| self.roots.contains(alias))
            .or_else(|| self.roots.iter().find(same))
            .cloned()
    }

    pub fn skipped(&self) -> Skipped {
        self.skipped
    }
}

struct CacheWriter<'a> {
    file: &'a mut dyn Write,
    remaining: u64,
    too_large: bool,
}

impl Write for CacheWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            self.too_large = true;
            return Err(io::Error::other("library cache size limit"));
        }
        let written = self.file.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod size_tests {
    use super::*;
    use banana_core::track::PlainText;

    #[test]
    fn the_largest_scan_still_saves() {
        let text = |value: &str| PlainText::sanitize(value);
        let root = std::env::temp_dir().join(format!("banana-cache-size-{}", std::process::id()));
        let folder =
            r"D:\Music\A Rather Long Artist Name\An Equally Long Album Title (Deluxe Edition)";
        let mut cache = ScanCache::default();
        for number in 0..100_000 {
            let track = if number < 50_000 {
                Ok(Track {
                    title: text("A song title of an ordinary length (Remastered)"),
                    album: text("An Equally Long Album Title (Deluxe Edition)"),
                    album_artist: text("A Rather Long Artist Name"),
                    performer: None,
                    genre: text("Alternative Rock"),
                    released: "2011-03-28".into(),
                    track: 7,
                    disc: 1,
                    duration_ms: 215_000,
                    embedded_art: Some(format!("art/{}", "0".repeat(64))),
                    opus_channels: None,
                    single: false,
                })
            } else {
                Err(Failure::Unreadable)
            };
            Arc::make_mut(&mut cache.records).insert(
                PathBuf::from(format!(
                    r"{folder}\{number:06} A song title of an ordinary length.flac"
                )),
                Record {
                    stamp: Stamp {
                        size: 40_000_000,
                        modified: Some(SystemTime::now()),
                    },
                    track,
                    folder_art: None,
                    tags_read: TAGS_READ,
                },
            );
        }

        let saved = cache.save(&root);
        let size = fs::metadata(root.join("library-cache.json")).map(|file| file.len());
        let _ = fs::remove_dir_all(&root);

        saved.expect("the cache of the largest scan is saved");
        assert!(size.expect("cache file") > 32 * 1024 * 1024);
    }
}
