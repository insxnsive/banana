//! The lyrics of one local song: a `.lrc` file with the same name beside it, and the tags inside it. Synced lyrics
//! beat plain ones; between equals the file beside the song wins. Nothing is ever written.

use crate::media;
use banana_core::lyrics::{self, Lyrics, LyricsSource, LyricsText, MAX_LYRICS_BYTES, SongNames};
use lofty::{
    config::{ParseOptions, ParsingMode},
    file::{AudioFile, FileType, TaggedFile, TaggedFileExt},
    flac::FlacFile,
    id3::v2::{Frame, Id3v2Tag, SyncTextContentType, SynchronizedTextFrame, TimestampFormat},
    iff::{aiff::AiffFile, wav::WavFile},
    mpeg::MpegFile,
    ogg::{OpusFile, VorbisFile, tag::VorbisComments},
    probe::Probe,
    tag::ItemKey,
};
use std::{
    fs::{self, File},
    io::{BufReader, Read, Seek},
    panic::catch_unwind,
    path::Path,
};

/// The lyrics of the song at `path`, or None when neither its tags nor a file beside it have any. Reads the disk, so
/// never call it on a thread that has to stay responsive.
pub fn read_lyrics(path: &Path) -> Option<Lyrics> {
    let found = |source, text| Some(Lyrics { source, text });
    let beside = catch_unwind(|| sidecar(path)).unwrap_or_default();
    if let Some(text @ LyricsText::Synced(_)) = beside {
        return found(LyricsSource::File, text);
    }
    let tagged = catch_unwind(|| embedded(path)).unwrap_or_default();
    if let Some(text @ LyricsText::Synced(_)) = tagged {
        return found(LyricsSource::Tags, text);
    }
    match (beside, tagged) {
        (Some(text), _) => found(LyricsSource::File, text),
        (None, Some(text)) => found(LyricsSource::Tags, text),
        (None, None) => None,
    }
}

/// The title, artist and album the song's own tags give, or None without both a title and an artist. A file name
/// standing in for a title is never sent anywhere.
pub fn read_names(path: &Path) -> Option<SongNames> {
    catch_unwind(|| {
        let (_, tagged, _) = probe(path)?;
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
        let name = |key| media::field(tag, key).map(|text| text.as_str().to_owned());
        Some(SongNames {
            title: name(ItemKey::TrackTitle)?,
            artist: name(ItemKey::TrackArtist)?,
            album: name(ItemKey::AlbumTitle),
        })
    })
    .unwrap_or_default()
}

/// Whether the song's own title tag says the same as its file name. None when the file cannot be read just now. Reads the
/// disk, for a song whose saved record does not say it: see [`crate::PathIndex::tag_names_file`].
pub fn read_tag_names_file(path: &Path) -> Option<bool> {
    catch_unwind(|| {
        let (_, tagged, _) = probe(path)?;
        let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
        let title = media::field(tag, ItemKey::TrackTitle);
        Some(title.is_some_and(|title| crate::names_file(path, title.as_str())))
    })
    .unwrap_or_default()
}

/// `song.lrc` beside `song.flac`. A link, a hidden file and a file over the size cap are left alone.
fn sidecar(path: &Path) -> Option<LyricsText> {
    let beside = path.with_extension("lrc");
    if !fs::symlink_metadata(&beside).ok()?.is_file() {
        return None;
    }
    let file = media::open_media(&beside).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_LYRICS_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_LYRICS_BYTES {
        return None;
    }
    lyrics::parse(&lyrics::decode(&bytes))
}

/// The song's tags, read with the same limits and leniency as the scan that listed it.
fn probe(path: &Path) -> Option<(File, TaggedFile, ParseOptions)> {
    media::configure_tags();
    let mut file = media::open_media(path).ok()?;
    media::check_id3_size(&mut file).ok()?;
    let options = ParseOptions::new()
        .read_properties(false)
        .read_cover_art(false)
        .parsing_mode(ParsingMode::Relaxed);
    // Lofty reads many tags a few bytes at a time.
    let tagged = Probe::new(BufReader::new(&mut file))
        .guess_file_type()
        .ok()?
        .options(options)
        .read()
        .ok()?;
    Some((file, tagged, options))
}

/// The best lyrics in the song's own tags.
fn embedded(path: &Path) -> Option<LyricsText> {
    let (mut file, tagged, options) = probe(path)?;
    let mut plain = None;
    // Two fields the generic tags leave out: ID3v2's timed lyrics frame and a common Vorbis comment.
    if let Some(text) = format_specific(&mut file, tagged.file_type(), options) {
        match text {
            LyricsText::Synced(_) => return Some(text),
            LyricsText::Plain(_) => plain = Some(text),
        }
    }
    for tag in tagged.tags() {
        for key in [ItemKey::Lyrics, ItemKey::UnsyncLyrics] {
            for value in tag.get_strings(key) {
                match lyrics::parse(value) {
                    Some(text @ LyricsText::Synced(_)) => return Some(text),
                    Some(text) => {
                        plain.get_or_insert(text);
                    }
                    None => {}
                }
            }
        }
    }
    plain
}

fn format_specific(file: &mut File, kind: FileType, options: ParseOptions) -> Option<LyricsText> {
    let comments = |tag: Option<&VorbisComments>| lyrics::parse(tag?.get("SYNCEDLYRICS")?);
    file.rewind().ok()?;
    let file = &mut BufReader::new(file);
    match kind {
        FileType::Mpeg => timed_frame(MpegFile::read_from(file, options).ok()?.id3v2()),
        FileType::Wav => timed_frame(WavFile::read_from(file, options).ok()?.id3v2()),
        FileType::Aiff => timed_frame(AiffFile::read_from(file, options).ok()?.id3v2()),
        FileType::Flac => comments(FlacFile::read_from(file, options).ok()?.vorbis_comments()),
        FileType::Vorbis => comments(Some(
            VorbisFile::read_from(file, options).ok()?.vorbis_comments(),
        )),
        FileType::Opus => comments(Some(
            OpusFile::read_from(file, options).ok()?.vorbis_comments(),
        )),
        _ => None,
    }
}

/// The first `SYLT` frame that holds lyrics timed in milliseconds.
fn timed_frame(tag: Option<&Id3v2Tag>) -> Option<LyricsText> {
    tag?.into_iter().find_map(|frame| {
        let Frame::Binary(binary) = frame else {
            return None;
        };
        if frame.id_str() != "SYLT" || binary.data.len() > MAX_LYRICS_BYTES {
            return None;
        }
        let text =
            SynchronizedTextFrame::parse(&binary.data, ParsingMode::Strict, frame.flags()).ok()?;
        let lyrical = matches!(
            text.content_type,
            SyncTextContentType::Lyrics | SyncTextContentType::Other
        );
        if !lyrical || text.timestamp_format != TimestampFormat::MS {
            return None;
        }
        lyrics::synced(lines(text.content))
    })
}

/// One entry per line, or, when the frame times words or syllables, one line per entry that starts with a line break.
fn lines(entries: Vec<(u32, String)>) -> Vec<(u32, String)> {
    let by_word = entries
        .iter()
        .skip(1)
        .any(|(_, text)| text.starts_with(['\n', '\r']));
    let mut lines: Vec<(u32, String)> = Vec::new();
    for (at, text) in entries {
        match lines.last_mut() {
            Some((_, line)) if by_word && !text.starts_with(['\n', '\r']) => {
                if line.len() < MAX_LYRICS_BYTES {
                    line.push_str(&text);
                }
            }
            _ => lines.push((at, text)),
        }
    }
    lines
}
