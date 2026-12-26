use crate::{
    ArtIndex, Listed, LocalLibrary, PathIndex, ScanCache, local_id, media::Track, names_file,
};
use banana_core::ids::{LocalId, TrackIdentity};
use banana_ipc::{LibAlbum, LibArtist, LibSong};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const KINDS: [&str; 5] = ["sunset", "arch", "bands", "orb", "slope"];
const PALETTE: [[&str; 3]; 5] = [
    ["#E8875A", "#FEDD8A", "#3E2D55"],
    ["#203B40", "#91BEAB", "#F1BE79"],
    ["#63475F", "#DE997F", "#F6DCA9"],
    ["#323A55", "#9AC2DD", "#D9946D"],
    ["#554530", "#C89C5C", "#FAEBC3"],
];

struct Song<'a> {
    record: &'a Track,
    id: LocalId,
    path: &'a Path,
    folder_art: Option<&'a str>,
    modified: Option<SystemTime>,
}

pub(crate) fn build(cache: &ScanCache, art_dir: &Path) -> (LocalLibrary, PathIndex, ArtIndex) {
    let mut library = LocalLibrary::default();
    let mut paths = PathIndex::default();
    let mut art = ArtIndex::open(art_dir);
    let mut groups = BTreeMap::<String, BTreeMap<String, Vec<Song<'_>>>>::new();
    for (path, entry) in cache.records.iter() {
        if let Ok(track) = &entry.track
            && let Some(id) = local_id(path)
        {
            groups
                .entry(track.album_artist.as_str().to_lowercase())
                .or_default()
                .entry(track.album.as_str().to_lowercase())
                .or_default()
                .push(Song {
                    record: track,
                    id,
                    path,
                    folder_art: entry.folder_art.as_deref(),
                    modified: entry.stamp.modified,
                });
        }
    }
    let songs = groups
        .values()
        .flat_map(BTreeMap::values)
        .map(Vec::len)
        .sum();
    library.songs.reserve_exact(songs);
    library.library_order.reserve_exact(songs);
    let mut art_routes = BTreeSet::new();
    for (artist_key, albums) in groups {
        let artist_id = group_id("ar", &[&artist_key]);
        let mut artist = None::<LibArtist>;
        let mut artist_order = Vec::new();
        for (album_key, mut group) in albums {
            group.sort_by(|a, b| {
                (a.record.disc, a.record.track, a.path.file_name(), a.path).cmp(&(
                    b.record.disc,
                    b.record.track,
                    b.path.file_name(),
                    b.path,
                ))
            });
            let first = group
                .first()
                .expect("inserting a group also inserts a song")
                .record;
            let album_id = group_id("al", &[&artist_key, &album_key]);
            let embedded = group
                .iter()
                .filter_map(|song| song.record.embedded_art.as_deref());
            let folder = group.iter().filter_map(|song| song.folder_art);
            // The scan that built the cache says which picture comes first; the other is the fallback.
            let ordered: Vec<&str> = if cache.folder_art_first {
                folder.chain(embedded).collect()
            } else {
                embedded.chain(folder).collect()
            };
            let album_art = ordered
                .into_iter()
                .find(|route| art.get(route).is_some())
                .map(str::to_owned);
            let added = group
                .iter()
                .map(|song| file_date(song.modified))
                .filter(|date| !date.is_empty())
                .max()
                .unwrap_or_default();
            let artist = artist.get_or_insert_with(|| LibArtist {
                id: artist_id.clone(),
                name: first.album_artist.clone(),
                avatar: colors(&artist_id).map(str::to_owned),
                banner: None,
                art: None,
            });
            if let Some(route) = &album_art {
                art_routes.insert(route.clone());
                if artist.art.is_none() {
                    artist.art = Some(route.clone());
                }
            }
            let song_ids: Vec<_> = group
                .iter()
                .map(|song| song.id.as_str().to_owned())
                .collect();
            let single = group.iter().all(|song| song.record.single);
            artist_order.extend(song_ids.iter().cloned());
            library.albums.push(LibAlbum {
                id: album_id.clone(),
                title: first.album.clone(),
                artist_id: artist_id.clone(),
                released: first.released.clone(),
                genre: first.genre.clone(),
                added,
                cover: cover(&album_id),
                song_ids,
                collection: true,
                single,
                art: album_art,
            });
            for song in group {
                let title = song.record.title.clone();
                let id = song.id.as_str().to_owned();
                let listed = Listed {
                    path: song.path.to_owned(),
                    tag_names_file: if names_file(song.path, title.as_str()) {
                        song.record.title_tagged
                    } else {
                        Some(false)
                    },
                };
                paths.0.insert(id.clone(), listed);
                library.songs.push(LibSong {
                    genre_names: [song.record.genre.clone()]
                        .into_iter()
                        .filter(|genre| !genre.as_str().is_empty() && genre.as_str().len() <= 96)
                        .collect(),
                    id,
                    title,
                    artist_id: artist_id.clone(),
                    performer: song.record.performer.clone(),
                    album_id: album_id.clone(),
                    duration_ms: song.record.duration_ms,
                    identity: TrackIdentity::Local(song.id),
                    unplayable: song.record.unplayable(),
                });
            }
        }
        if let Some(artist) = artist {
            library.artists.push(artist);
        }
        library.library_order.extend(artist_order.iter().cloned());
        library.artist_order.insert(artist_id, artist_order);
    }
    library.songs.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    art.retain(&art_routes);
    (library, paths, art)
}

fn group_id(prefix: &str, fields: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            hasher.update([0]);
        }
        hasher.update(field.as_bytes());
    }
    let digest = hasher.finalize();
    let hash = u64::from_be_bytes(digest[..8].try_into().expect("SHA-256 has 32 bytes"));
    format!("{prefix}.{hash:016x}")
}

fn cover(id: &str) -> Vec<String> {
    let kind = KINDS[usize::from(Sha256::digest(id)[0]) % KINDS.len()];
    [kind]
        .into_iter()
        .chain(colors(id))
        .map(str::to_owned)
        .collect()
}

fn colors(id: &str) -> [&'static str; 3] {
    PALETTE[usize::from(Sha256::digest(id)[1]) % PALETTE.len()]
}

/// Formats a file's modification time as a UTC calendar date (`YYYY-MM-DD`), or returns an empty string when the
/// timestamp is missing or cannot be represented as a four-digit year.
pub(crate) fn file_date(modified: Option<SystemTime>) -> String {
    let Some(seconds) = modified
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|age| i64::try_from(age.as_secs()).ok())
    else {
        return String::new();
    };
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    if !(0..=9999).contains(&year) {
        return String::new();
    }
    format!("{year:04}-{month:02}-{day:02}")
}

/// Converts days since 1970-01-01 into a proleptic Gregorian `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (if month <= 2 { y + 1 } else { y }, month, day)
}
