//! Finding the host's song among the guest's own songs.
//!
//! Each side has its own file, so names are compared after folding case, punctuation and "feat." parts, and the lengths
//! must agree within [`LENGTH_SLACK_MS`] when both are known. Local files carry no ISRC that Banana reads today.
//!
//! A song found on another service ([`pick_recording`]) must be the same recording: the same ISRC, or else the same name,
//! versions, first artist and length. A live, remix, acoustic, sped-up or cover version never stands in for the studio
//! one, nor the other way round.

use std::borrow::Cow;

use crate::wire::{MAX_TEXT_CHARS, Song};

/// How far two copies of a song may differ in length: encoders pad or trim the ends a little.
pub const LENGTH_SLACK_MS: u32 = 3_000;

/// How far the lengths may differ when both songs have an ISRC and the two differ. A label can register one recording
/// twice, so the names may still decide, but only with lengths this close.
pub const TWICE_SLACK_MS: u32 = 1_500;

/// One of the guest's own songs, as far as matching needs it.
#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: Option<&'a str>,
    pub duration_ms: Option<u32>,
}

/// Lower case letters and digits, one space between words.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        } else {
            space = true;
        }
    }
    out
}

/// The title without a bracketed "feat." part: "Song (feat. X)" and "Song [ft. X]" are "song".
fn fold_title(title: &str) -> String {
    let mut kept = String::with_capacity(title.len());
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let close = if rest[open..].starts_with('(') {
            ')'
        } else {
            ']'
        };
        let Some(end) = rest[open..].find(close) else {
            break;
        };
        let inner = fold(&rest[open + 1..open + end]);
        kept.push_str(&rest[..open]);
        if !(inner.starts_with("feat ") || inner.starts_with("ft ") || inner.starts_with("with ")) {
            kept.push_str(&rest[open..=open + end]);
        }
        rest = &rest[open + end + 1..];
    }
    kept.push_str(rest);
    fold(&kept)
}

/// The first artist named: "A feat. B", "A & B", "A, B" and "A; B" all start with "a".
fn first_artist(artist: &str) -> String {
    let folded = fold(artist);
    let mut words = Vec::new();
    for word in folded.split(' ') {
        if !words.is_empty() && matches!(word, "feat" | "ft" | "featuring" | "with" | "x" | "and") {
            break;
        }
        words.push(word);
    }
    let lead = words.join(" ");
    // "&", "," and ";" were folded to spaces, so cut the original at them instead.
    let cut = artist
        .split(['&', ',', ';', '/'])
        .next()
        .map(fold)
        .unwrap_or_default();
    if !cut.is_empty() && cut.len() < lead.len() {
        cut
    } else {
        lead
    }
}

fn lengths_agree(a: Option<u32>, b: Option<u32>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.abs_diff(b) <= LENGTH_SLACK_MS,
        _ => true,
    }
}

/// `own`, one of this side's names, as the other side's Banana sends it: a name past [`MAX_TEXT_CHARS`] crosses cut, a
/// little shorter still when the cut would fall inside a letter made of several characters.
fn as_sent<'a>(own: &'a str, wanted: &str) -> Cow<'a, str> {
    const LETTER: usize = 20;
    let came = wanted.chars().count();
    if own.chars().count() <= MAX_TEXT_CHARS || came + LETTER < MAX_TEXT_CHARS {
        return Cow::Borrowed(own);
    }
    own.chars()
        .filter(|c| !c.is_control())
        .take(came)
        .collect::<String>()
        .into()
}

/// The best of `songs` for `wanted`, or `None` when none is the same song. Among equals: the same album first, then the
/// closest length.
pub fn best_match<'a, T>(
    wanted: &Song,
    songs: impl IntoIterator<Item = (T, Candidate<'a>)>,
) -> Option<T> {
    let title = fold_title(&wanted.title);
    let artist = first_artist(&wanted.artist);
    let album = wanted.album.as_deref().map(fold);
    if title.is_empty() {
        return None;
    }
    let mut best: Option<((bool, u32), T)> = None;
    for (item, song) in songs {
        if fold_title(&as_sent(song.title, &wanted.title)) != title
            || first_artist(&as_sent(song.artist, &wanted.artist)) != artist
            || !lengths_agree(wanted.duration_ms, song.duration_ms)
        {
            continue;
        }
        let other_album = song.album.map(fold);
        let rank = (
            album.is_some() && other_album == album,
            u32::MAX
                - wanted
                    .duration_ms
                    .zip(song.duration_ms)
                    .map_or(LENGTH_SLACK_MS, |(a, b)| a.abs_diff(b)),
        );
        if best.as_ref().is_none_or(|(kept, _)| rank > *kept) {
            best = Some((rank, item));
        }
    }
    best.map(|(_, item)| item)
}

/// A song a service found for the host's song: what it names itself.
#[derive(Clone, Copy, Debug)]
pub struct Found<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub album: Option<&'a str>,
    pub duration_ms: Option<u32>,
    /// In [`crate::wire::isrc`]'s form, when the service gave one.
    pub isrc: Option<&'a str>,
    /// The service verified the account that uploaded it.
    pub verified: bool,
}

/// Words in a bracket or after a dash that make another recording of a song, each with the one name it counts as.
const VERSIONS: &[(&str, &str)] = &[
    ("live", "live"),
    ("unplugged", "live"),
    ("session", "live"),
    ("sessions", "live"),
    ("concert", "live"),
    ("remix", "remix"),
    ("rmx", "remix"),
    ("mix", "remix"),
    ("rework", "remix"),
    ("bootleg", "remix"),
    ("vip", "remix"),
    ("flip", "remix"),
    ("acoustic", "acoustic"),
    ("sped", "sped up"),
    ("speed", "sped up"),
    ("nightcore", "sped up"),
    ("slowed", "slowed"),
    ("reverb", "slowed"),
    ("cover", "cover"),
    ("instrumental", "instrumental"),
    ("karaoke", "instrumental"),
    ("demo", "demo"),
    ("edit", "edit"),
    ("extended", "extended"),
    ("reprise", "reprise"),
    ("orchestral", "orchestral"),
    ("piano", "piano"),
    ("stripped", "acoustic"),
    ("rerecorded", "rerecorded"),
    ("rehearsal", "demo"),
];

/// Words in a bracket or after a dash that name the same recording: a remaster, a mono or stereo cut, a release, or what
/// an upload says about itself ("NCS Release", "Official Audio", "Free Download").
const SAME: &[&str] = &[
    "remaster",
    "remastered",
    "remasterd",
    "mono",
    "stereo",
    "single",
    "album",
    "deluxe",
    "explicit",
    "clean",
    "original",
    "bonus",
    "anniversary",
    "edition",
    "feat",
    "ft",
    "featuring",
    "with",
    "release",
    "official",
    "audio",
    "video",
    "visualizer",
    "lyric",
    "lyrics",
    "download",
    "premiere",
];

/// The head of a title, then its bracket parts and the " - " parts of what is outside them, in that order.
fn split_title(title: &str) -> (String, Vec<String>) {
    let mut parts = Vec::new();
    let mut rest = title;
    let mut outside = String::with_capacity(title.len());
    while let Some(open) = rest.find(['(', '[']) {
        let close = if rest[open..].starts_with('(') {
            ')'
        } else {
            ']'
        };
        let Some(end) = rest[open..].find(close) else {
            break;
        };
        outside.push_str(&rest[..open]);
        parts.push(rest[open + 1..open + end].to_owned());
        rest = &rest[open + end + 1..];
    }
    outside.push_str(rest);
    let mut dashes = outside.split(" - ");
    let head = dashes.next().unwrap_or_default().to_owned();
    parts.extend(dashes.map(str::to_owned));
    (head, parts)
}

/// What a bracket or dash part says about the recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// "Original Mix", "Album Version", "2011 Remaster", "feat. X": the recording itself.
    Same,
    /// Live, remix, acoustic and the like.
    Versions,
    /// Anything else, such as "Part II" or "Taylor's Version": part of the song's name.
    Name,
}

fn part_kind(folded: &str) -> Part {
    let words: Vec<&str> = folded.split(' ').collect();
    // Dance labels call the first recording the "Original Mix".
    if matches!(folded, "original mix" | "original version") {
        Part::Same
    } else if words
        .iter()
        .any(|word| VERSIONS.iter().any(|(found, _)| found == word))
    {
        Part::Versions
    } else if words.iter().any(|word| SAME.contains(word)) {
        Part::Same
    } else {
        Part::Name
    }
}

/// A title cut into the song's name and the versions it names: "Tone - Live at Home" and "Tone (Live)" are both "tone"
/// with "live"; "Tone (2011 Remaster)" and "Tone (Album Version)" are "tone" alone. A bracket or dash part that names
/// neither stays in the name.
fn title_parts(title: &str) -> (String, Vec<&'static str>) {
    let (head, parts) = split_title(title);
    let mut name = fold(&head);
    let mut versions = Vec::new();
    for part in parts {
        let folded = fold(&part);
        match part_kind(&folded) {
            Part::Same => {}
            Part::Versions => versions.extend(folded.split(' ').filter_map(|word| {
                VERSIONS
                    .iter()
                    .find(|(found, _)| *found == word)
                    .map(|(_, as_)| *as_)
            })),
            Part::Name => {
                name.push(' ');
                name.push_str(&folded);
            }
        }
    }
    versions.sort_unstable();
    versions.dedup();
    // A guest named outside a bracket: "Tone feat. X" and "Tone, ft. X" are "tone".
    let name = fold(&name);
    let words: Vec<&str> = name.split(' ').collect();
    let cut = words
        .iter()
        .skip(1)
        .position(|word| matches!(*word, "feat" | "ft" | "featuring"))
        .map_or(words.len(), |at| at + 1);
    (words[..cut].join(" "), versions)
}

/// "explicit" or "clean" when a bracket or dash part of the title says so.
fn rating(title: &str) -> Option<&'static str> {
    let (_, parts) = split_title(title);
    parts.iter().find_map(|part| {
        let folded = fold(part);
        let words: Vec<&str> = folded.split(' ').collect();
        if words.contains(&"explicit") {
            Some("explicit")
        } else if words.contains(&"clean") {
            Some("clean")
        } else {
            None
        }
    })
}

/// A dash part that may name an artist: its lead artist is there and names no version. "Clean Bandit" and "A feat. B" may;
/// "Live" and "Radio Edit" may not.
fn is_artist(part: &str) -> bool {
    let lead = first_artist(part);
    !lead.is_empty() && part_kind(&lead) != Part::Versions
}

/// The versions the words after the lead artist of `part` name, such as "live" in "Lead, Live at Wembley" or "remix" in
/// "Lead & Guest (Remix)". The artist's own name counts for none, so "The Piano Guys" names no version.
fn versions_after_artist(part: &str) -> Vec<&'static str> {
    let folded = fold(part);
    let lead = first_artist(part);
    let rest = folded.strip_prefix(lead.as_str()).unwrap_or(&folded);
    rest.split(' ')
        .filter_map(|word| {
            VERSIONS
                .iter()
                .find(|(found, _)| *found == word)
                .map(|(_, as_)| *as_)
        })
        .collect()
}

/// True when a title reads as "Artist - Title", as SoundCloud uploads often do: then the title alone is the best search.
/// A title part that is only a version or a remaster ("Tone - Live at Home", "Tone - 2011 Remaster") is not one.
pub fn names_its_artist(title: &str) -> bool {
    title.split_once(" - ").is_some_and(|(lead, rest)| {
        let head = fold(&split_title(rest).0);
        is_artist(lead)
            && !head.is_empty()
            && part_kind(&head) != Part::Versions
            && !head
                .split(' ')
                .all(|word| SAME.contains(&word) || word.chars().all(|c| c.is_ascii_digit()))
    })
}

/// A song's name with its versions, and its first artist.
type Reading = ((String, Vec<&'static str>), String);

/// The ways a song can name itself. As it is; and when the title has a " - ", as "Artist - Title" and as
/// "Title - Artist", because uploads on SoundCloud often name the artist in the title and a label or a channel as the
/// uploader. A dash part that names a version is read as an artist only when it is the song's own artist; any version
/// named in the artist part ("Lead (Live) - Tone", "Tone - Lead, Live at Wembley") goes with the reading.
fn readings(title: &str, artist: &str) -> Vec<Reading> {
    let own = first_artist(artist);
    let mut out = vec![(title_parts(title), own.clone())];
    let mut read_as = |name: &str, part: &str| {
        let lead = first_artist(part);
        // The uploader's own name may name a version ("Live"); another part may not. Either way the rest is the title,
        // whatever words it holds, and a version named after the artist goes with it.
        if lead == own || is_artist(part) {
            let (name, mut versions) = title_parts(name);
            versions.extend(versions_after_artist(part));
            versions.sort_unstable();
            versions.dedup();
            out.push(((name, versions), lead));
        }
    };
    if let Some((lead, rest)) = title.split_once(" - ") {
        read_as(rest, lead);
    }
    if let Some((head, tail)) = title.rsplit_once(" - ") {
        read_as(head, tail);
    }
    out.retain(|((name, _), artist)| !name.is_empty() && !artist.is_empty());
    out
}

/// An album's name without its notes: "Tone - Single", "Tone - EP" and "Album (Deluxe Edition)" are "tone" and "album".
fn album_name(album: &str) -> String {
    fold(&split_title(album).0)
}

fn same_song(wanted: &[Reading], found: &[Reading]) -> bool {
    wanted.iter().any(|reading| found.contains(reading))
}

/// Whether `uploader` is the account of `artist`, by its name: "Lady Gaga", "Lady Gaga & Guest", "LadyGaga",
/// "LadyGagaOfficial", "Official Lady Gaga" and "LadyGagaVEVO" are Lady Gaga's, "Lady Gaga Fan" is not.
fn is_own_account(uploader: &str, artist: &str) -> bool {
    let lead = first_artist(artist);
    if lead.is_empty() {
        return false;
    }
    let joined = |text: &str| fold(text).replace(' ', "");
    let account = joined(uploader);
    // The whole name too, for a name that holds a comma or a slash: "Tyler, The Creator", "AC/DC".
    first_artist(uploader) == lead
        || [joined(&lead), joined(artist)].iter().any(|name| {
            account
                .strip_prefix(name.as_str())
                .is_some_and(|rest| matches!(rest, "" | "official" | "vevo"))
                || account.strip_suffix(name.as_str()) == Some("official")
        })
}

/// Every version a song names, in its title or after an artist in it.
fn versions_named(title: &str, artist: &str) -> Vec<&'static str> {
    let mut all: Vec<_> = readings(title, artist)
        .into_iter()
        .flat_map(|((_, versions), _)| versions)
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// The code of a SoundCloud upload for [`Found::isrc`]. Whoever uploads a song types its code in. So only the host's own
/// code counts, as another one is no sign of another recording, and only on an upload that names the same versions: a
/// live or instrumental upload can carry the song's code.
pub fn upload_isrc<'a>(
    wanted: &Song,
    title: &str,
    artist: &str,
    code: Option<&'a str>,
) -> Option<&'a str> {
    code.filter(|code| {
        wanted.isrc.as_deref() == Some(*code)
            && versions_named(title, artist) == versions_named(&wanted.title, &wanted.artist)
    })
}

/// How well a recording that passes fits, the first that differs deciding: a verified account with the artist's name, the
/// ISRC, any account with that name, the album, the rating, the length.
type Rank = (bool, bool, bool, bool, bool, u32);

/// Which of `found` is the host's recording, or `None` when none surely is.
///
/// - The same ISRC is the recording, unless both lengths are known and more than [`LENGTH_SLACK_MS`] apart.
/// - Otherwise the song's name, its versions (live, remix, acoustic and the like) and the first artist must agree, read
///   as the songs name themselves or as "Artist - Title" or "Title - Artist". An account of the artist's own counts as
///   the artist, however it writes its name. Both lengths must be known and agree within
///   [`LENGTH_SLACK_MS`], or within [`TWICE_SLACK_MS`] when both have an ISRC and the two differ.
/// - Among several that pass: one from the artist's own account first when that is verified, as anyone can type a code in
///   or take a name. Then the same ISRC, then another account with the artist's name, then the host's album, then the
///   same "explicit" or "clean" when both titles name one, then the closest length. On a tie the first one the service
///   gave wins. A verified account of another name counts for nothing more: a remixer can be verified too.
pub fn pick_recording<'a, T>(
    wanted: &Song,
    found: impl IntoIterator<Item = (T, Found<'a>)>,
) -> Option<T> {
    let names = readings(&wanted.title, &wanted.artist);
    let lead = first_artist(&wanted.artist);
    let album = wanted
        .album
        .as_deref()
        .map(album_name)
        .filter(|album| !album.is_empty());
    let wanted_rating = rating(&wanted.title);
    let mut best: Option<(Rank, T)> = None;
    for (item, song) in found {
        let same_code = wanted.isrc.as_deref().zip(song.isrc).map(|(a, b)| a == b);
        let gap = wanted
            .duration_ms
            .zip(song.duration_ms)
            .map(|(a, b)| a.abs_diff(b));
        let slack = match same_code {
            Some(true) => None,
            Some(false) => Some(TWICE_SLACK_MS),
            None => Some(LENGTH_SLACK_MS),
        };
        let own_account = is_own_account(song.artist, &wanted.artist);
        let same_name = || {
            let found = readings(song.title, song.artist);
            let uploader = first_artist(song.artist);
            same_song(&names, &found)
                || own_account
                    && names
                        .iter()
                        .filter(|(_, by)| *by == lead)
                        .any(|(title, _)| {
                            found.iter().any(|(other, by)| {
                                other == title && (*by == uploader || *by == lead)
                            })
                        })
        };
        let passes = match slack {
            // A sped-up or cut upload can carry the original's code: the lengths must still agree when both are known.
            None => gap.is_none_or(|gap| gap <= LENGTH_SLACK_MS),
            Some(slack) => gap.is_some_and(|gap| gap <= slack) && same_name(),
        };
        if !passes {
            continue;
        }
        let song_rating = rating(song.title);
        let rank = (
            own_account && song.verified,
            same_code == Some(true),
            own_account,
            album.is_some() && song.album.map(album_name) == album,
            wanted_rating.is_some() && song_rating == wanted_rating,
            u32::MAX - gap.unwrap_or(LENGTH_SLACK_MS),
        );
        if best.as_ref().is_none_or(|(kept, _)| rank > *kept) {
            best = Some((rank, item));
        }
    }
    best.map(|(_, item)| item)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str, album: Option<&str>, ms: Option<u32>) -> Song {
        Song::bounded(title, artist, album, ms)
    }

    fn candidate<'a>(
        title: &'a str,
        artist: &'a str,
        album: Option<&'a str>,
        ms: Option<u32>,
    ) -> Candidate<'a> {
        Candidate {
            title,
            artist,
            album,
            duration_ms: ms,
        }
    }

    #[test]
    fn a_name_that_crossed_cut_still_finds_its_whole_song() {
        let long = format!("Long {}", "tone ".repeat(60));
        let other = format!("Long {}", "tune ".repeat(60));
        let library = [
            (1, candidate(&other, "Artist", None, Some(600_000))),
            (2, candidate("Long tone", "Artist", None, Some(600_000))),
            (3, candidate(&long, "Artist", None, Some(600_000))),
        ];
        let sent = song(&long, "Artist", None, Some(600_000));
        assert_eq!(sent.title.chars().count(), MAX_TEXT_CHARS);
        assert_eq!(best_match(&sent, library), Some(3));
        // Cut before a letter of several characters, so a little shorter than the limit.
        let shorter = song(&long[..190], "Artist", None, Some(600_000));
        assert_eq!(best_match(&shorter, library), Some(3));
        // A short name is no beginning of a long one.
        let short = song("Long tone tone", "Artist", None, Some(600_000));
        assert_eq!(best_match(&short, library), None);
    }

    #[test]
    fn names_match_across_case_punctuation_and_feat_parts() {
        let wanted = song(
            "Long Tone (feat. Someone)",
            "Test Artist feat. Someone",
            None,
            Some(600_000),
        );
        let library = [
            (1, candidate("Other", "Test Artist", None, Some(600_000))),
            (
                2,
                candidate("long tone", "TEST ARTIST", None, Some(601_500)),
            ),
        ];
        assert_eq!(best_match(&wanted, library), Some(2));
        let wanted = song("Tone", "A & B", None, None);
        assert_eq!(
            best_match(&wanted, [(9, candidate("Tone!", "a, b", None, Some(1)))]),
            Some(9)
        );
    }

    #[test]
    fn a_different_length_or_artist_is_another_song() {
        let wanted = song("Tone", "Test Artist", None, Some(200_000));
        assert_eq!(
            best_match(
                &wanted,
                [(1, candidate("Tone", "Test Artist", None, Some(210_000)))]
            ),
            None
        );
        assert_eq!(
            best_match(
                &wanted,
                [(1, candidate("Tone", "Other Artist", None, Some(200_000)))]
            ),
            None
        );
        assert_eq!(
            best_match(
                &wanted,
                [(
                    1,
                    candidate("Tone (Live)", "Test Artist", None, Some(200_000))
                )]
            ),
            None
        );
        assert_eq!(best_match::<u8>(&wanted, []), None);
    }

    #[test]
    fn the_same_album_then_the_closest_length_wins() {
        let wanted = song("Tone", "Test Artist", Some("Album B"), Some(200_000));
        let library = [
            (
                1,
                candidate("Tone", "Test Artist", Some("Album A"), Some(200_000)),
            ),
            (
                2,
                candidate("Tone", "Test Artist", Some("album b"), Some(202_000)),
            ),
            (
                3,
                candidate("Tone", "Test Artist", Some("Album B"), Some(201_000)),
            ),
        ];
        assert_eq!(best_match(&wanted, library), Some(3));
    }

    fn found<'a>(title: &'a str, artist: &'a str, ms: u32, isrc: Option<&'a str>) -> Found<'a> {
        Found {
            title,
            artist,
            album: None,
            duration_ms: Some(ms),
            isrc,
            verified: false,
        }
    }

    #[test]
    fn another_version_never_stands_in_for_the_recording() {
        let studio = song("Tone", "Test Artist", None, Some(200_000));
        for other in [
            "Tone (Live)",
            "Tone - Live at the Arena",
            "Tone (Acoustic)",
            "Tone - Acoustic Version",
            "Tone (Remix)",
            "Tone (Someone Remix)",
            "Tone (Sped Up)",
            "Tone - sped up + reverb",
            "Tone (Slowed)",
            "Tone (Nightcore)",
            "Tone (Cover)",
            "Tone (Instrumental)",
            "Tone (Radio Edit)",
            "Tone (Extended Mix)",
            "Tone - Demo",
            "Tone [Unplugged]",
        ] {
            assert_eq!(
                pick_recording(&studio, [(1, found(other, "Test Artist", 200_000, None))]),
                None,
                "{other}"
            );
            // Nor the studio one for that version.
            let version = song(other, "Test Artist", None, Some(200_000));
            assert_eq!(
                pick_recording(&version, [(1, found("Tone", "Test Artist", 200_000, None))]),
                None,
                "{other}"
            );
        }
        // The same version on both sides, named either way, is the same.
        let live = song("Tone (Live)", "Test Artist", None, Some(200_000));
        assert_eq!(
            pick_recording(
                &live,
                [(1, found("Tone - Live", "Test Artist", 201_000, None))]
            ),
            Some(1)
        );
    }

    #[test]
    fn a_remaster_feat_part_or_an_artist_prefix_is_still_the_recording() {
        let wanted = song("Tone (feat. Someone)", "Test Artist", None, Some(200_000));
        for same in [
            "Tone",
            "Tone - 2011 Remaster",
            "Tone (Remastered)",
            "Tone [feat. Someone]",
            "Test Artist - Tone",
            "Tone (Single Version)",
            "Tone - Album Version",
            "Tone [Original Version]",
            "Tone (Original Mix)",
            "Tone (Explicit)",
            "Tone [NCS Release]",
            "Tone (Official Audio)",
            "Tone Feat. Someone",
        ] {
            assert_eq!(
                pick_recording(&wanted, [(1, found(same, "Test Artist", 201_500, None))]),
                Some(1),
                "{same}"
            );
        }
        // A bracket that names neither stays in the name: another song, or another recording of it.
        for other in ["Tone (Part II)", "Tone (Taylor's Version)"] {
            assert_eq!(
                pick_recording(&wanted, [(1, found(other, "Test Artist", 200_000, None))]),
                None,
                "{other}"
            );
        }
    }

    #[test]
    fn an_upload_that_names_the_artist_in_its_title_is_read_both_ways() {
        let studio = song("Tone", "Test Artist feat. Someone", None, Some(200_000));
        for (title, uploader) in [
            ("Test Artist - Tone", "Some Label"),
            ("Tone - Test Artist", "Some Channel"),
            ("Tone [Original Version] - Test Artist", "Some Channel"),
            ("Test Artist ft. Someone - Tone (Remastered)", "Some Label"),
            ("Test Artist - Tone [NCS Release]", "NCS"),
            ("Test Artist - Tone, ft. Someone", "Some Label"),
        ] {
            assert_eq!(
                pick_recording(&studio, [(1, found(title, uploader, 201_000, None))]),
                Some(1),
                "{title}"
            );
            // And the other way: the host plays the upload, the guest's service has the song under the artist.
            let upload = song(title, uploader, None, Some(201_000));
            assert_eq!(
                pick_recording(&upload, [(1, found("Tone", "Test Artist", 200_000, None))]),
                Some(1),
                "{title}"
            );
        }
        for title in [
            "Other Artist - Tone",
            "Test Artist - Tone (Live)",
            "Test Artist - Tone - Sped Up",
            "Tone - Other Artist",
            "Tone - Live",
            // A version named in the artist part goes with it.
            "Tone - Test Artist feat. Guest (Acoustic)",
            "Tone - Test Artist, Live at Wembley",
            "Tone - Test Artist & Guest (Remix)",
            "Test Artist feat. Guest (Live) - Tone",
        ] {
            assert_eq!(
                pick_recording(&studio, [(1, found(title, "Some Label", 200_000, None))]),
                None,
                "{title}"
            );
            let upload = song(title, "Some Label", None, Some(200_000));
            assert_eq!(
                pick_recording(&upload, [(1, found("Tone", "Test Artist", 200_000, None))]),
                None,
                "{title}"
            );
        }
        // Also when the artist uploaded it.
        for title in [
            "Tone - Test Artist feat. Guest (Acoustic)",
            "Tone - Test Artist, Live at Wembley",
            "Test Artist feat. Guest (Live) - Tone",
            "Test Artist & Guest (Remix) - Tone",
        ] {
            assert_eq!(
                pick_recording(&studio, [(1, found(title, "Test Artist", 200_000, None))]),
                None,
                "{title}"
            );
            let upload = song(title, "Test Artist", None, Some(200_000));
            assert_eq!(
                pick_recording(&upload, [(1, found("Tone", "Test Artist", 200_000, None))]),
                None,
                "{title}"
            );
        }
        // An artist whose own name holds a version word names no version with it.
        let piano = song("Tone", "The Piano Guys", None, Some(200_000));
        for (title, uploader) in [
            ("The Piano Guys - Tone", "The Piano Guys"),
            ("Tone - The Piano Guys", "The Piano Guys"),
        ] {
            assert_eq!(
                pick_recording(&piano, [(1, found(title, uploader, 200_000, None))]),
                Some(1),
                "{title}"
            );
        }
        // Names that hold a word of the lists, uploaded by the artist or by a label.
        for (artist, name) in [
            ("Lana Del Rey", "Video Games"),
            ("Clean Bandit", "Symphony"),
            ("U2", "With or Without You"),
            ("Billy Joel", "Piano Man"),
        ] {
            let studio = song(name, artist, None, Some(200_000));
            for uploader in [artist, "Some Label"] {
                let title = format!("{artist} - {name}");
                assert_eq!(
                    pick_recording(&studio, [(1, found(&title, uploader, 200_000, None))]),
                    Some(1),
                    "{title} by {uploader}"
                );
                let upload = song(&title, uploader, None, Some(200_000));
                assert_eq!(
                    pick_recording(&upload, [(1, found(name, artist, 200_000, None))]),
                    Some(1),
                    "{title} by {uploader}"
                );
            }
        }
    }

    #[test]
    fn the_same_isrc_is_the_recording_and_another_one_needs_the_name_and_a_closer_length() {
        let mut wanted = song("Tone", "Test Artist", None, Some(200_000));
        wanted.isrc = Some("USRC11700001".into());
        // The same code is the recording, also under a name the service wrote its own way.
        assert_eq!(
            pick_recording(
                &wanted,
                [(
                    1,
                    found(
                        "TONE!!",
                        "Test Artist & Friend",
                        202_000,
                        Some("USRC11700001")
                    )
                )]
            ),
            Some(1)
        );
        // A sped-up or cut upload that carries the original's code is not the recording.
        assert_eq!(
            pick_recording(
                &wanted,
                [(
                    1,
                    found("Tone", "Test Artist", 150_000, Some("USRC11700001"))
                )]
            ),
            None
        );
        // Another code may be the same recording registered twice: the name decides, with the lengths 1.5 s apart at most.
        let other = |title, ms| [(1, found(title, "Test Artist", ms, Some("USRC11700002")))];
        assert_eq!(pick_recording(&wanted, other("Tone", 201_500)), Some(1));
        assert_eq!(pick_recording(&wanted, other("Tone", 201_501)), None);
        assert_eq!(pick_recording(&wanted, other("Tone (Live)", 200_000)), None);
        // No code on the found song: the names and a length within 3 s decide, and an unknown length is no match.
        assert_eq!(
            pick_recording(&wanted, [(1, found("Tone", "Test Artist", 203_000, None))]),
            Some(1)
        );
        assert_eq!(
            pick_recording(&wanted, [(1, found("Tone", "Test Artist", 203_001, None))]),
            None
        );
        let mut unknown = found("Tone", "Test Artist", 0, None);
        unknown.duration_ms = None;
        assert_eq!(pick_recording(&wanted, [(1, unknown)]), None);
    }

    #[test]
    fn among_several_the_same_code_then_the_album_then_the_rating_then_the_closest_length_wins() {
        let mut wanted = song("Tone", "Test Artist", Some("Album B"), Some(200_000));
        // The single, the album and the deluxe edition of one recording: the closest length, the first on a tie.
        let releases = [
            (1, found("Tone", "Test Artist", 201_000, None)),
            (2, found("Tone", "Test Artist", 200_400, None)),
            (
                3,
                found("Tone - Deluxe Edition", "Test Artist", 200_400, None),
            ),
        ];
        assert_eq!(pick_recording(&wanted, releases), Some(2));
        let mut on_album = found("Tone", "Test Artist", 201_000, None);
        on_album.album = Some("album b");
        let album = [
            (1, found("Tone", "Test Artist", 200_000, None)),
            (2, on_album),
        ];
        assert_eq!(pick_recording(&wanted, album), Some(2));
        // Apple names a single "Tone - Single", Spotify "Tone": the same release.
        let single = song("Tone", "Test Artist", Some("Tone - Single"), Some(200_000));
        let mut on_single = found("Tone", "Test Artist", 201_000, None);
        on_single.album = Some("Tone");
        let mut on_deluxe = found("Tone", "Test Artist", 200_000, None);
        on_deluxe.album = Some("Album B (Deluxe Edition)");
        assert_eq!(
            pick_recording(&single, [(1, on_deluxe), (2, on_single)]),
            Some(2)
        );
        assert_eq!(
            pick_recording(&wanted, [(1, on_single), (2, on_deluxe)]),
            Some(2)
        );
        wanted.isrc = Some("USRC11700001".into());
        let coded = [
            (1, on_album),
            (
                2,
                found("Tone", "Test Artist", 202_000, Some("USRC11700001")),
            ),
        ];
        assert_eq!(pick_recording(&wanted, coded), Some(2));
        // When both titles say explicit or clean, the same one goes first.
        let explicit = song("Tone (Explicit)", "Test Artist", None, Some(200_000));
        let rated = [
            (1, found("Tone (Clean)", "Test Artist", 200_000, None)),
            (2, found("Tone [Explicit]", "Test Artist", 201_000, None)),
        ];
        assert_eq!(pick_recording(&explicit, rated), Some(2));
        let clean = song("Tone - Clean", "Test Artist", None, Some(200_000));
        assert_eq!(pick_recording(&clean, rated), Some(1));
    }

    #[test]
    fn of_soundclouds_uploads_the_same_code_then_the_artists_own_account_wins() {
        const CODE: &str = "GBUM71029604";
        let mut wanted = song(
            "Bohemian Rhapsody - Remastered 2011",
            "Queen",
            Some("A Night At The Opera"),
            Some(354_320),
        );
        wanted.isrc = Some(CODE.into());
        let named = "Queen - Bohemian Rhapsody (Official Video)";
        let mut fan = found(named, "Rock Classics", 354_300, None);
        fan.album = Some("A Night At The Opera");
        // The fan's album and length are closer, and SoundCloud names it first.
        for own in [
            "Queen",
            "queen official",
            "QueenOfficial",
            "Official Queen",
            "QueenVEVO",
        ] {
            let uploads = [(1, fan), (2, found(named, own, 356_000, None))];
            assert_eq!(pick_recording(&wanted, uploads), Some(2), "{own}");
        }
        for other in ["Queen Fan", "Queens", "Unofficial Queen", "Queen Tribute"] {
            let uploads = [(1, fan), (2, found(named, other, 356_000, None))];
            assert_eq!(pick_recording(&wanted, uploads), Some(1), "{other}");
        }
        let own = found("Bohemian Rhapsody", "Queen", 356_000, None);
        let coded = found("Bohemian Rhapsody", "A Label", 356_500, Some(CODE));
        assert_eq!(
            pick_recording(&wanted, [(1, fan), (2, own), (3, coded)]),
            Some(3)
        );
        // With no upload of the artist's own, a fan's is still taken.
        assert_eq!(pick_recording(&wanted, [(1, fan)]), Some(1));
        // The account of the artist doesn't make another version the recording.
        let live = found("Bohemian Rhapsody (Live)", "Queen", 354_320, None);
        assert_eq!(pick_recording(&wanted, [(1, live), (2, fan)]), Some(2));
    }

    #[test]
    fn of_two_accounts_with_the_artists_name_the_verified_one_wins() {
        const CODE: &str = "GBUM71029604";
        let mut wanted = song(
            "Bohemian Rhapsody",
            "Queen",
            Some("A Night At The Opera"),
            Some(354_320),
        );
        wanted.isrc = Some(CODE.into());
        let verified = |mut upload: Found<'static>| {
            upload.verified = true;
            upload
        };
        // The copy has the album and the closer length, and SoundCloud names it first.
        let mut copy = found("Bohemian Rhapsody", "Queen", 354_320, None);
        copy.album = Some("A Night At The Opera");
        for own in ["Queen", "Queen Official", "QueenVEVO"] {
            let real = verified(found("Bohemian Rhapsody", own, 356_000, None));
            assert_eq!(
                pick_recording(&wanted, [(1, copy), (2, real)]),
                Some(2),
                "{own}"
            );
        }
        // Verified under another name, it stands behind the artist's name, and among such uploads it changes nothing.
        let named = "Queen - Bohemian Rhapsody";
        let other = verified(found(named, "Yet Another DJ", 356_000, None));
        assert_eq!(pick_recording(&wanted, [(1, other), (2, copy)]), Some(2));
        let fan = found(named, "A Fan", 354_320, None);
        assert_eq!(pick_recording(&wanted, [(1, other), (2, fan)]), Some(2));
        // Anyone can type the host's code in: it wins over a copied name, but not over the verified account.
        let coded = found("Something Else", "A Stranger", 354_320, Some(CODE));
        let real = verified(found("Bohemian Rhapsody", "Queen", 356_000, None));
        assert_eq!(pick_recording(&wanted, [(1, coded), (2, real)]), Some(2));
        assert_eq!(pick_recording(&wanted, [(1, copy), (2, coded)]), Some(2));
        // A verified account's live version is still another recording.
        let live = verified(found("Bohemian Rhapsody (Live)", "Queen", 354_320, None));
        for other in [coded, fan] {
            assert_eq!(pick_recording(&wanted, [(1, live), (2, other)]), Some(2));
        }
    }

    #[test]
    fn another_code_on_an_upload_takes_no_match_away() {
        let mut wanted = song("Tone", "Test Artist", None, Some(200_000));
        wanted.isrc = Some("USRC11700001".into());
        let pick = |code| {
            let code = upload_isrc(&wanted, "Tone", "Test Artist", code);
            pick_recording(&wanted, [(1, found("Tone", "Test Artist", 202_500, code))])
        };
        for code in [None, Some("USRC11700001"), Some("USRC11700002")] {
            assert_eq!(pick(code), Some(1), "{code:?}");
        }
        let counts = |wanted: &Song, code| upload_isrc(wanted, "Tone", "Test Artist", Some(code));
        assert_eq!(counts(&wanted, "USRC11700002"), None);
        wanted.isrc = None;
        assert_eq!(counts(&wanted, "USRC11700001"), None);
    }

    #[test]
    fn a_code_typed_on_another_version_does_not_make_it_the_recording() {
        const CODE: &str = "USRC11700001";
        let mut wanted = song("Tone", "Test Artist", None, Some(200_000));
        wanted.isrc = Some(CODE.into());
        let upload = |title, artist, ms| {
            let code = upload_isrc(&wanted, title, artist, Some(CODE));
            found(title, artist, ms, code)
        };
        for (title, artist) in [
            ("Test Artist - Tone (Live)", "A Fan"),
            ("Test Artist, Live at Home - Tone", "A Fan"),
            ("Tone - Test Artist, Live at Home", "A Fan"),
            ("Tone (Instrumental)", "Test Artist"),
        ] {
            let other = upload(title, artist, 200_000);
            assert_eq!(pick_recording(&wanted, [(1, other)]), None, "{title}");
            let studio = found("Tone", "Test Artist", 202_000, None);
            assert_eq!(
                pick_recording(&wanted, [(1, other), (2, studio)]),
                Some(2),
                "{title}"
            );
        }
        // A title in other words with the same versions keeps the code.
        let renamed = upload("T.O.N.E. (Official Audio)", "A Label", 200_000);
        assert_eq!(pick_recording(&wanted, [(1, renamed)]), Some(1));
    }

    #[test]
    fn the_artists_own_account_is_seen_however_it_writes_its_name() {
        let wanted = song("Bad Romance", "Lady Gaga", None, Some(294_000));
        let fan = found("Lady Gaga - Bad Romance", "A Fan", 294_000, None);
        for own in [
            "Lady Gaga",
            "LadyGaga",
            "Lady Gaga Official",
            "LadyGagaOfficial",
            "Official Lady Gaga",
            "LadyGagaVEVO",
        ] {
            for title in ["Bad Romance", "Lady Gaga - Bad Romance"] {
                let uploads = [(1, fan), (2, found(title, own, 295_500, None))];
                assert_eq!(pick_recording(&wanted, uploads), Some(2), "{own}: {title}");
            }
            // Its other songs and versions are still others.
            for title in [
                "Bad Romance (Live)",
                "Poker Face",
                "Poker Face - Bad Romance",
            ] {
                let uploads = [(1, found(title, own, 294_000, None))];
                assert_eq!(pick_recording(&wanted, uploads), None, "{own}: {title}");
            }
        }
        // An account named like the song is nobody's own.
        let believe = song("Believe - 2023 Remaster", "Cher", None, Some(239_000));
        for title in ["Cher - Believe", "Believe - 2023 Remaster"] {
            let uploads = [
                (1, found("Cher - Believe", "A Fan", 239_000, None)),
                (2, found(title, "Believe", 240_000, None)),
            ];
            assert_eq!(pick_recording(&believe, uploads), Some(1), "{title}");
        }
        for (artist, own) in [
            ("Tyler, The Creator", "TylerTheCreatorVEVO"),
            ("AC/DC", "ACDC"),
        ] {
            let wanted = song("Tone", artist, None, Some(200_000));
            let named = format!("{artist} - Tone");
            let uploads = [
                (1, found(&named, "A Fan", 200_000, None)),
                (2, found("Tone", own, 201_000, None)),
            ];
            assert_eq!(pick_recording(&wanted, uploads), Some(2), "{own}");
        }
    }

    #[test]
    fn folding_keeps_letters_of_every_script() {
        assert_eq!(fold("  Ça   va?! "), "ça va");
        assert_eq!(fold("東京 (Tokyo)"), "東京 tokyo");
    }
}
