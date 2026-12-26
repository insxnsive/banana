use crate::{Failure, art};
use banana_core::track::PlainText;
use lofty::{
    config::{GlobalOptions, ParseOptions, ParsingMode, apply_global_options},
    error::{AllocationError, TooMuchDataError},
    file::{AudioFile, TaggedFile, TaggedFileExt},
    picture::PictureType,
    probe::Probe,
    tag::{Accessor, ItemKey, Tag},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{BufReader, Read, Seek},
    path::Path,
};
use symphonia::{
    core::{
        common::Limit,
        errors::Error,
        formats::{FormatOptions, TrackType, probe::Hint},
        io::MediaSourceStream,
        meta::MetadataOptions,
    },
    default::{get_codecs, get_probe},
};

const TAG_LIMIT: usize = 16 * 1024 * 1024;
const MAX_DURATION_MS: u32 = 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Track {
    pub title: PlainText,
    pub album: PlainText,
    pub album_artist: PlainText,
    /// The file's track artist, kept only when it differs from the album artist, as on a compilation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performer: Option<PlainText>,
    pub genre: PlainText,
    pub released: String,
    pub track: u16,
    pub disc: u16,
    pub duration_ms: u32,
    pub embedded_art: Option<String>,
    /// The channels of an `.opus` file, zero when it does not say. Older caches have none and are read again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opus_channels: Option<u8>,
    /// The file's release type tag says single or EP.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single: bool,
    /// The title comes from the file's title tag, and is not the file's name. A cache of 0.2.4 or older does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_tagged: Option<bool>,
}

pub(crate) fn configure_tags() {
    apply_global_options(
        GlobalOptions::new()
            .allocation_limit(TAG_LIMIT)
            .preserve_format_specific_items(false),
    );
}

impl Track {
    /// Why Banana cannot play this file, when the scan can tell. The decoder takes Opus in mono and stereo only.
    pub(crate) fn unplayable(&self) -> Option<String> {
        self.opus_channels
            .is_some_and(|channels| channels > 2)
            .then(|| "opusSurround".to_owned())
    }
}

pub(crate) fn is_opus(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("opus"))
}

pub(crate) fn read(path: &Path) -> Result<(Track, Option<Vec<u8>>), Failure> {
    let mut file = open_media(path)?;
    check_id3_size(&mut file)?;
    // Lofty leaves the padding of an Opus file out of its length, which Symphonia's reader counts.
    let opus = is_opus(path);
    // Relaxed: a field written wrongly is left out instead of costing the whole song.
    let options = ParseOptions::new()
        .read_properties(opus)
        .parsing_mode(ParsingMode::Relaxed);
    // Apply Lofty's tag limits before the demuxer examines metadata.
    let tagged = read_tags(&mut file, options)?;
    file.rewind().map_err(|_| Failure::Unreadable)?;
    let duration_ms = if opus {
        u32::try_from(tagged.properties().duration().as_millis())
            .unwrap_or(MAX_DURATION_MS)
            .min(MAX_DURATION_MS)
    } else {
        duration(file)?
    };
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let own_title = field(tag, ItemKey::TrackTitle);
    let title_tagged = Some(own_title.is_some());
    let title = own_title
        .or_else(|| {
            path.file_stem()
                .and_then(|name| name.to_str())
                .and_then(display_text)
        })
        .unwrap_or_else(|| PlainText::sanitize("Unknown Title"));
    let album =
        field(tag, ItemKey::AlbumTitle).unwrap_or_else(|| PlainText::sanitize("Unknown Album"));
    let album_artist = field(tag, ItemKey::AlbumArtist)
        .or_else(|| field(tag, ItemKey::TrackArtist))
        .unwrap_or_else(|| PlainText::sanitize("Unknown Artist"));
    let performer = field(tag, ItemKey::TrackArtist)
        .filter(|name| name.as_str().to_lowercase() != album_artist.as_str().to_lowercase());
    let genre = field(tag, ItemKey::Genre).unwrap_or_else(|| PlainText::sanitize(""));
    let pictures = tagged.tags().iter().flat_map(Tag::pictures);
    // Some containers and encoders store the front cover without a role.
    let cover = [PictureType::CoverFront, PictureType::Other]
        .into_iter()
        .find_map(|role| {
            pictures
                .clone()
                .filter(|picture| picture.pic_type() == role)
                .map(lofty::picture::Picture::data)
                .find(|bytes| art::art_extension(bytes).is_some())
        })
        .map(<[u8]>::to_vec);
    Ok((
        Track {
            title,
            album,
            album_artist,
            performer,
            genre,
            embedded_art: None,
            opus_channels: opus.then(|| tagged.properties().channels().unwrap_or(0)),
            single: tag
                .and_then(|tag| tag.get_string(ItemKey::MusicBrainzReleaseType))
                .is_some_and(is_single),
            title_tagged,
            duration_ms,
            released: tag.map_or_else(String::new, release_date),
            disc: tag.and_then(Accessor::disk).unwrap_or(0).min(999) as u16,
            track: tag.and_then(Accessor::track).unwrap_or(0).min(999) as u16,
        },
        cover,
    ))
}

/// The file as Lofty reads it. When only its tags cannot be read, it is read again without them, so that the song is
/// listed under its file name. A tag over the size limit refuses the file, and so does a file that fails both ways.
fn read_tags(file: &mut File, options: ParseOptions) -> Result<TaggedFile, Failure> {
    let mut parse = |options| {
        file.rewind()?;
        // Lofty reads many tags a few bytes at a time.
        Probe::new(BufReader::new(&mut *file))
            .guess_file_type()?
            .options(options)
            .read()
            .map_err(std::io::Error::other)
    };
    parse(options).or_else(|error| {
        if error.get_ref().is_some_and(|source| over_limit(source)) {
            return Err(Failure::Unreadable);
        }
        let mut bare = options;
        parse(bare.read_tags(false).read_cover_art(false)).map_err(|_| Failure::Unreadable)
    })
}

fn over_limit(error: &(dyn std::error::Error + 'static)) -> bool {
    std::iter::successors(Some(error), |error| error.source())
        .any(|error| error.is::<TooMuchDataError>() || error.is::<AllocationError>())
}

pub(crate) fn open_media(path: &Path) -> Result<File, Failure> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(|error| {
        // Windows: 32 is a sharing violation and 33 a lock violation. The file belongs to another program for now.
        if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) {
            Failure::Busy
        } else {
            Failure::Unreadable
        }
    })?;
    let metadata = file.metadata().map_err(|_| Failure::Unreadable)?;
    if !metadata.is_file() || crate::hidden(path, &metadata) {
        return Err(Failure::Unreadable);
    }
    if metadata.len() > crate::MAX_FILE_BYTES {
        return Err(Failure::OverCap);
    }
    Ok(file)
}

pub(crate) fn check_id3_size(file: &mut File) -> Result<(), Failure> {
    let mut header = [0; 10];
    file.read_exact(&mut header)
        .map_err(|_| Failure::Unreadable)?;
    file.rewind().map_err(|_| Failure::Unreadable)?;
    if header.starts_with(b"ID3") {
        let size = header[6..10].iter().try_fold(0usize, |size, &byte| {
            (byte < 128).then_some((size << 7) | usize::from(byte))
        });
        let file_size = file.metadata().map_err(|_| Failure::Unreadable)?.len();
        if size.is_none_or(|size| size > TAG_LIMIT || size as u64 + 10 > file_size) {
            return Err(Failure::Unreadable);
        }
    }
    Ok(())
}

fn duration(file: File) -> Result<u32, Failure> {
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let metadata = MetadataOptions::default()
        .limit_tag_bytes(Limit::Maximum(TAG_LIMIT))
        .limit_visual_bytes(Limit::Maximum(8 * 1024 * 1024));
    let mut reader = get_probe()
        .probe(&Hint::new(), stream, FormatOptions::default(), metadata)
        .map_err(|error| match error {
            Error::Unsupported(_) => Failure::Unsupported,
            _ => Failure::Unreadable,
        })?;
    let track = reader
        .default_track(TrackType::Audio)
        .ok_or(Failure::Unsupported)?;
    let audio = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or(Failure::Unsupported)?;
    if get_codecs().get_audio_decoder(audio.codec).is_none() {
        return Err(Failure::Unsupported);
    }
    let milliseconds = track
        .time_base
        .zip(track.duration)
        .and_then(|(base, duration)| base.calc_duration(duration))
        .map(|time| time.as_millis())
        .or_else(|| {
            let frames = i128::from(track.num_frames?);
            let rate = i128::from(audio.sample_rate?);
            (frames * 1000).checked_div(rate)
        })
        .unwrap_or(0);
    // A container header by itself does not establish that audio is present.
    if reader
        .next_packet()
        .map_err(|_| Failure::Unreadable)?
        .is_none()
    {
        return Err(Failure::Unreadable);
    }
    Ok(milliseconds.clamp(0, i128::from(MAX_DURATION_MS)) as u32)
}

pub(crate) fn field(tag: Option<&Tag>, key: ItemKey) -> Option<PlainText> {
    display_text(tag?.get_string(key)?)
}

fn display_text(text: &str) -> Option<PlainText> {
    let text = PlainText::sanitize(text);
    let value = text.as_str();
    let end = value
        .char_indices()
        .nth(256)
        .map_or(value.len(), |(index, _)| index);
    (!value.is_empty()).then(|| PlainText::sanitize(&value[..end]))
}

/// Whether a release type tag names a single or an EP. MusicBrainz writes the main type first (`single`, `ep; live`).
fn is_single(kind: &str) -> bool {
    let main = kind
        .split(|ch: char| !ch.is_alphanumeric())
        .find(|word| !word.is_empty());
    main.is_some_and(|word| {
        ["single", "ep"]
            .iter()
            .any(|k| word.eq_ignore_ascii_case(k))
    })
}

fn release_date(tag: &Tag) -> String {
    if let Some(raw) = tag
        .get_string(ItemKey::RecordingDate)
        .or_else(|| tag.get_string(ItemKey::Year))
    {
        return checked_date(raw);
    }
    tag.date()
        .map_or_else(String::new, |date| checked_date(&date.to_string()))
}

/// The date a tag gives, as `YYYY` or `YYYY-MM-DD`. A time after the day is dropped, and a month without a day gives
/// the year.
fn checked_date(date: &str) -> String {
    let date = PlainText::sanitize(date);
    let text = date.as_str();
    let kept = match text.as_bytes() {
        [a, b, c, d, rest @ ..] if [a, b, c, d].into_iter().all(u8::is_ascii_digit) => match rest {
            [] => Some(4),
            [b'-', e, f] if e.is_ascii_digit() && f.is_ascii_digit() => Some(4),
            [b'-', e, f, b'-', g, h, after @ ..]
                if [e, f, g, h].into_iter().all(u8::is_ascii_digit)
                    && matches!(after.first(), None | Some(b'T' | b' ')) =>
            {
                Some(10)
            }
            _ => None,
        },
        _ => None,
    };
    kept.map_or_else(String::new, |end| text[..end].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_display_text_on_char_boundaries_and_preserves_literal_markup() {
        let title = format!("<x>\u{0007}{}", "\u{00e9}".repeat(5000));
        let title = display_text(&title).unwrap();
        assert_eq!(title.as_str().chars().count(), 256);
        assert!(title.as_str().starts_with("<x>\u{00e9}"));
    }

    #[test]
    fn only_a_main_type_of_single_or_ep_counts() {
        for kind in ["single", "Single", "EP", "ep; live", "Single/Remix", " ep"] {
            assert!(is_single(kind), "{kind}");
        }
        for kind in ["album", "Album; EP", "", ";", "singles collection", "epic"] {
            assert!(!is_single(kind), "{kind}");
        }
    }

    #[test]
    fn dates_keep_the_year_and_a_full_day() {
        for date in ["1999", "1999-12-31"] {
            assert_eq!(checked_date(date), date);
        }
        for (date, kept) in [
            ("1999-12", "1999"),
            ("1999-12-31T12:04:00Z", "1999-12-31"),
            ("1999-12-31 12:04", "1999-12-31"),
        ] {
            assert_eq!(checked_date(date), kept, "{date}");
        }
        for date in [
            "99",
            "12/31/1999",
            "12/1999",
            "202x",
            "unknown",
            "1999-12-3",
            "1999-12-312",
            "19991231",
        ] {
            assert_eq!(checked_date(date), "");
        }
    }
}
