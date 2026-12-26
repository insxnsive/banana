//! Loudness normalization: gains from the file's own tags, or from a measurement when it has none.
//!
//! Every gain aims at the ReplayGain 2 reference, -18 LUFS. A tag gain is used as written.
//! A file with no tag is measured with the ITU-R BS.1770 gated method on a background thread.

use std::collections::HashMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use banana_core::sound::{Loudness, LoudnessSource, Normalization};
use symphonia::core::meta::{MetadataRevision, RawValue, StandardTag, Tag};

use crate::decode::Decoder;
use crate::output::Format;

/// The loudness every gain aims at, in LUFS.
pub(crate) const TARGET_LUFS: f64 = -18.0;
/// Apple publishes no loudness figure for Sound Check. About -16 LUFS is the value widely quoted by third parties and has not
/// been confirmed by Apple, so this 2 dB is an assumption: a Sound Check gain is lowered by the difference to the reference
/// above so that songs with either kind of tag play at about the same level. The tag value itself converts as
/// -10 * log10(value / 1000), the community convention checked against iTunes' own display.
const SOUND_CHECK_OFFSET_DB: f32 = 2.0;
/// A tag gain further than this from zero is taken as a broken value.
const MAX_TAG_GAIN_DB: f32 = 60.0;
/// An R128 tag aims at -23 LUFS, so this moves its gain to the reference above.
const R128_OFFSET_DB: f32 = 5.0;
/// An Opus file names no peak. This one lets a song that sits at the tag's own reference come up to Banana's, and no
/// further; the limiter takes what passes full scale.
const R128_PEAK: f32 = 0.562_341_3;
/// Longest file the measurement reads, in seconds.
const MAX_MEASURE_SECONDS: u64 = 4 * 60 * 60;
/// Measured results kept in memory.
const CACHE_LIMIT: usize = 128;

/// What the tags of one file say.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Tags {
    pub(crate) track_gain_db: Option<f32>,
    pub(crate) track_peak: Option<f32>,
    pub(crate) album_gain_db: Option<f32>,
    pub(crate) album_peak: Option<f32>,
    /// The track gain, from a Sound Check tag, already moved to the reference above.
    pub(crate) sound_check_db: Option<f32>,
    /// The gains of the R128 tags that Opus files carry, already moved to the reference above.
    pub(crate) r128_track_db: Option<f32>,
    pub(crate) r128_album_db: Option<f32>,
}

/// The linear gains for one song, ready for the output thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Norm {
    pub(crate) track: f32,
    pub(crate) album: f32,
    pub(crate) source: LoudnessSource,
    pub(crate) album_fallback: bool,
    /// The gains arrived after the song had already started at its own level, so the output
    /// moves to them slowly instead of with a jump.
    pub(crate) late: bool,
}

impl Norm {
    /// No change to the song, for a song with no loudness information.
    pub(crate) const UNITY: Self = Self {
        track: 1.0,
        album: 1.0,
        source: LoudnessSource::Idle,
        album_fallback: false,
        late: false,
    };

    pub(crate) fn with_source(source: LoudnessSource) -> Self {
        Self {
            source,
            ..Self::UNITY
        }
    }

    /// Packs the source and the fallback flag into one byte for the output thread to publish.
    pub(crate) fn status(&self) -> u8 {
        let source = match self.source {
            LoudnessSource::Idle => 0,
            LoudnessSource::Tags => 1,
            LoudnessSource::SoundCheck => 2,
            LoudnessSource::Measured => 3,
            LoudnessSource::Measuring => 4,
            LoudnessSource::Unavailable => 5,
        };
        source | if self.album_fallback { 0x80 } else { 0 }
    }
}

pub(crate) fn loudness_from_status(status: u8) -> Loudness {
    Loudness {
        source: match status & 0x7f {
            1 => LoudnessSource::Tags,
            2 => LoudnessSource::SoundCheck,
            3 => LoudnessSource::Measured,
            4 => LoudnessSource::Measuring,
            5 => LoudnessSource::Unavailable,
            _ => LoudnessSource::Idle,
        },
        album_fallback: status & 0x80 != 0,
    }
}

/// A gain turned into a factor. A known peak stops the gain from pushing it over full scale.
/// With no peak a gain only ever turns the song down.
fn linear(gain_db: f32, peak: Option<f32>) -> f32 {
    let factor = 10.0_f32.powf(gain_db / 20.0);
    match peak {
        Some(peak) if peak > 0.0 => factor.min(1.0 / peak),
        _ => factor.min(1.0),
    }
}

impl Tags {
    pub(crate) fn read(revision: &MetadataRevision) -> Self {
        let mut tags = Self::default();
        let all = revision.media.tags.iter().chain(
            revision
                .per_track
                .iter()
                .flat_map(|t| t.metadata.tags.iter()),
        );
        for tag in all {
            tags.take(tag);
        }
        tags
    }

    /// Fills what this has not got from `other`, so the first value found wins.
    pub(crate) fn merge(&mut self, other: Self) {
        self.track_gain_db = self.track_gain_db.or(other.track_gain_db);
        self.track_peak = self.track_peak.or(other.track_peak);
        self.album_gain_db = self.album_gain_db.or(other.album_gain_db);
        self.album_peak = self.album_peak.or(other.album_peak);
        self.sound_check_db = self.sound_check_db.or(other.sound_check_db);
        self.r128_track_db = self.r128_track_db.or(other.r128_track_db);
        self.r128_album_db = self.r128_album_db.or(other.r128_album_db);
    }

    /// What counts in an Opus file: its R128 tags when it has one, else whatever other tags it carries. Never both, or the
    /// song would be turned down twice.
    pub(crate) fn for_opus(self) -> Self {
        if self.r128_track_db.is_none() && self.r128_album_db.is_none() {
            return self;
        }
        Self {
            track_gain_db: self.r128_track_db,
            track_peak: Some(R128_PEAK),
            album_gain_db: self.r128_album_db,
            album_peak: Some(R128_PEAK),
            ..Self::default()
        }
    }

    fn take(&mut self, tag: &Tag) {
        match &tag.std {
            Some(StandardTag::ReplayGainTrackGain(v)) => {
                self.track_gain_db = self.track_gain_db.or_else(|| parse_gain_db(v));
            }
            Some(StandardTag::ReplayGainTrackPeak(v)) => {
                self.track_peak = self.track_peak.or_else(|| parse_peak(v));
            }
            Some(StandardTag::ReplayGainAlbumGain(v)) => {
                self.album_gain_db = self.album_gain_db.or_else(|| parse_gain_db(v));
            }
            Some(StandardTag::ReplayGainAlbumPeak(v)) => {
                self.album_peak = self.album_peak.or_else(|| parse_peak(v));
            }
            _ => {}
        }
        if self.sound_check_db.is_none()
            && is_sound_check(tag)
            && let RawValue::String(text) = &tag.raw.value
        {
            self.sound_check_db = parse_sound_check(text);
        }
        if let RawValue::String(text) = &tag.raw.value {
            let gain = |name: &str| {
                tag.raw
                    .key
                    .eq_ignore_ascii_case(name)
                    .then(|| parse_r128(text))
                    .flatten()
            };
            self.r128_track_db = self.r128_track_db.or_else(|| gain("R128_TRACK_GAIN"));
            self.r128_album_db = self.r128_album_db.or_else(|| gain("R128_ALBUM_GAIN"));
        }
    }

    /// The gains the tags give. ReplayGain wins over Sound Check.
    pub(crate) fn norm(&self) -> Option<Norm> {
        let (track_db, track_peak, source) =
            match (self.track_gain_db, self.album_gain_db, self.sound_check_db) {
                (Some(gain), _, _) => (gain, self.track_peak, LoudnessSource::Tags),
                (None, Some(gain), _) => (gain, self.album_peak, LoudnessSource::Tags),
                (None, None, Some(gain)) => (gain, None, LoudnessSource::SoundCheck),
                (None, None, None) => return None,
            };
        let track = linear(track_db, track_peak);
        let (album, album_fallback) = match self.album_gain_db {
            Some(gain) => (linear(gain, self.album_peak), false),
            None => (track, true),
        };
        Some(Norm {
            track,
            album,
            source,
            album_fallback,
            late: false,
        })
    }
}

fn is_sound_check(tag: &Tag) -> bool {
    let named = |text: &str| text.to_ascii_lowercase().contains("itunnorm");
    named(&tag.raw.key)
        || tag
            .raw
            .sub_fields
            .iter()
            .flat_map(|f| f.iter())
            .any(|field| matches!(&field.value, RawValue::String(text) if named(text)))
}

/// Reads "-6.54 dB", "+3.2dB" or a bare number.
pub(crate) fn parse_gain_db(text: &str) -> Option<f32> {
    let text = text.trim();
    let split = text.len().saturating_sub(2);
    let number = match text.get(split..) {
        Some(unit) if unit.eq_ignore_ascii_case("db") => &text[..split],
        _ => text,
    };
    let value: f32 = number.trim().parse().ok()?;
    (value.is_finite() && value.abs() <= MAX_TAG_GAIN_DB).then_some(value)
}

/// Reads an R128 gain (RFC 7845, section 5.2.1): a whole number of 256ths of a decibel. It comes on top of the gain in the
/// file's header.
pub(crate) fn parse_r128(text: &str) -> Option<f32> {
    let value: i16 = text.trim().parse().ok()?;
    let gain = f32::from(value) / 256.0 + R128_OFFSET_DB;
    (gain.abs() <= MAX_TAG_GAIN_DB).then_some(gain)
}

/// Reads a peak such as "0.987654".
pub(crate) fn parse_peak(text: &str) -> Option<f32> {
    let value: f32 = text.trim().parse().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

/// Reads an iTunNORM value: ten hexadecimal numbers. The first two are the left and right
/// adjustment in thousandths of a watt, and the gain in decibels is -10 log10 of the larger
/// one over 1000.
pub(crate) fn parse_sound_check(text: &str) -> Option<f32> {
    let mut fields = text.split_whitespace();
    let left = u32::from_str_radix(fields.next()?, 16).ok()?;
    let right = u32::from_str_radix(fields.next()?, 16).ok()?;
    let value = left.max(right);
    if value == 0 {
        return None;
    }
    let gain = -10.0 * (f64::from(value) / 1000.0).log10() as f32 - SOUND_CHECK_OFFSET_DB;
    (gain.is_finite() && gain.abs() <= MAX_TAG_GAIN_DB).then_some(gain)
}

/// The result of measuring a whole file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Measured {
    pub(crate) lufs: f64,
    pub(crate) peak: f32,
}

impl Measured {
    pub(crate) fn norm(&self) -> Norm {
        let gain = (TARGET_LUFS - self.lufs) as f32;
        let track = linear(gain, Some(self.peak));
        Norm {
            track,
            album: track,
            source: LoudnessSource::Measured,
            album_fallback: true,
            late: false,
        }
    }
}

#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// The two K-weighting stages of BS.1770, built for any sample rate.
fn k_weighting(rate: f64) -> [Biquad; 2] {
    let shelf = {
        let (f0, gain, q) = (
            1_681.974_450_955_533,
            3.999_843_853_973_347,
            0.707_175_236_955_419_6,
        );
        let k = (std::f64::consts::PI * f0 / rate).tan();
        let vh = 10.0_f64.powf(gain / 20.0);
        let vb = vh.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        Biquad {
            b: [
                (vh + vb * k / q + k * k) / a0,
                2.0 * (k * k - vh) / a0,
                (vh - vb * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            z: [0.0; 2],
        }
    };
    let high_pass = {
        let (f0, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
        let k = (std::f64::consts::PI * f0 / rate).tan();
        let a0 = 1.0 + k / q + k * k;
        Biquad {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            z: [0.0; 2],
        }
    };
    [shelf, high_pass]
}

fn block_loudness(energy: f64) -> f64 {
    -0.691 + 10.0 * energy.log10()
}

/// Measures a whole file: integrated loudness (gated, 400 ms blocks every 100 ms) and the
/// sample peak. Returns `None` when the file cannot be read or is too short or quiet to measure.
pub(crate) fn measure_file(path: &Path, stop: &dyn Fn() -> bool) -> Option<Measured> {
    let mut decoder = Decoder::open(path).ok()?;
    let rate = decoder
        .rate()
        .filter(|rate| (8_000..=384_000).contains(rate))?;
    let format = Format { rate, channels: 2 };
    let sub = (rate / 10) as usize;
    let mut filters = [k_weighting(f64::from(rate)), k_weighting(f64::from(rate))];
    let mut sum = 0.0_f64;
    let mut filled = 0_usize;
    let mut recent = [0.0_f64; 4];
    let mut count = 0_usize;
    let mut blocks: Vec<f64> = Vec::new();
    let mut peak = 0.0_f32;
    let mut buffer = Vec::new();
    let mut frames = 0_u64;
    loop {
        if stop() {
            return None;
        }
        let done = decoder.read(format, &mut buffer).ok()?;
        for frame in buffer.chunks_exact(2) {
            frames += 1;
            let mut power = 0.0;
            for (channel, sample) in frame.iter().enumerate() {
                if !sample.is_finite() {
                    return None;
                }
                peak = peak.max(sample.abs());
                let mut value = f64::from(*sample);
                for stage in &mut filters[channel] {
                    value = stage.run(value);
                }
                power += value * value;
            }
            sum += power;
            filled += 1;
            if filled == sub {
                recent[count % 4] = sum;
                count += 1;
                sum = 0.0;
                filled = 0;
                if count >= 4 {
                    blocks.push(recent.iter().sum::<f64>() / (4.0 * sub as f64));
                }
            }
        }
        if done {
            break;
        }
        if frames > u64::from(rate) * MAX_MEASURE_SECONDS {
            return None;
        }
    }
    let lufs = integrated(&blocks)?;
    Some(Measured { lufs, peak })
}

/// The two-stage gate of BS.1770-4: drop blocks under -70 LUFS, then those 10 LU under
/// the average of what is left.
fn integrated(blocks: &[f64]) -> Option<f64> {
    let loud: Vec<f64> = blocks
        .iter()
        .copied()
        .filter(|energy| block_loudness(*energy) > -70.0)
        .collect();
    if loud.is_empty() {
        return None;
    }
    let mean = |values: &[f64]| values.iter().sum::<f64>() / values.len() as f64;
    let threshold = block_loudness(mean(&loud)) - 10.0;
    let kept: Vec<f64> = loud
        .into_iter()
        .filter(|energy| block_loudness(*energy) > threshold)
        .collect();
    (!kept.is_empty()).then(|| block_loudness(mean(&kept)))
}

/// A file as the cache knows it: the path, and its size and time so an edited file is measured again.
pub(crate) type Key = (PathBuf, u64, u64);

pub(crate) fn key_of(path: &Path) -> Option<Key> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| {
            elapsed.as_millis().min(u128::from(u64::MAX)) as u64
        });
    Some((path.to_path_buf(), meta.len(), modified))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Entry {
    Pending,
    Done(Option<Measured>),
}

/// Measures one file. The second argument says when to give up: the engine is shutting down,
/// or nobody wants this file any more.
type Measure = dyn Fn(&Path, &dyn Fn() -> bool) -> Option<Measured> + Send;

/// Measures files one at a time on its own thread and remembers the results. The engine says which
/// files it still cares about, and a measurement of any other file is dropped, also while it runs.
pub(crate) struct Analyzer {
    shared: Arc<Mutex<HashMap<Key, Entry>>>,
    wanted: Arc<Mutex<Vec<Key>>>,
    requests: Sender<Key>,
}

impl Analyzer {
    pub(crate) fn new(stop: impl Fn() -> bool + Send + 'static) -> Self {
        Self::with_measure(stop, measure_file)
    }

    fn with_measure(
        stop: impl Fn() -> bool + Send + 'static,
        measure: impl Fn(&Path, &dyn Fn() -> bool) -> Option<Measured> + Send + 'static,
    ) -> Self {
        let shared: Arc<Mutex<HashMap<Key, Entry>>> = Arc::default();
        let wanted: Arc<Mutex<Vec<Key>>> = Arc::default();
        let (requests, queue) = channel::<Key>();
        let (results, interest) = (shared.clone(), wanted.clone());
        let measure: Box<Measure> = Box::new(measure);
        let _ = thread::Builder::new()
            .name("banana-loudness".into())
            .spawn(move || {
                let still_wanted = |key: &Key| interest.lock().is_ok_and(|keys| keys.contains(key));
                let forget = |key: &Key| {
                    if let Ok(mut map) = results.lock()
                        && map.get(key) == Some(&Entry::Pending)
                    {
                        map.remove(key);
                    }
                };
                loop {
                    match queue.recv_timeout(Duration::from_millis(50)) {
                        Ok(key) => {
                            if !still_wanted(&key) {
                                forget(&key);
                                continue;
                            }
                            let known = results
                                .lock()
                                .is_ok_and(|map| matches!(map.get(&key), Some(Entry::Done(_))));
                            if known {
                                continue;
                            }
                            // The song may be wanted again by the time this ends, after a seek, so a
                            // measurement that was told to stop is forgotten whatever the list says now.
                            let told_to_stop = std::cell::Cell::new(false);
                            let measured = catch_unwind(AssertUnwindSafe(|| {
                                measure(&key.0, &|| {
                                    let give_up = stop() || !still_wanted(&key);
                                    if give_up {
                                        told_to_stop.set(true);
                                    }
                                    give_up
                                })
                            }));
                            if matches!(measured, Ok(None))
                                && (told_to_stop.get() || !still_wanted(&key))
                            {
                                forget(&key);
                            } else if let Ok(mut map) = results.lock() {
                                map.insert(key, Entry::Done(measured.unwrap_or(None)));
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {
                            if stop() {
                                return;
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            });
        Self {
            shared,
            wanted,
            requests,
        }
    }

    pub(crate) fn lookup(&self, key: &Key) -> Option<Entry> {
        self.shared.lock().ok()?.get(key).copied()
    }

    /// Starts measuring a file unless it is already measured or on its way.
    pub(crate) fn request(&self, key: &Key) {
        let Ok(mut map) = self.shared.lock() else {
            return;
        };
        if map.contains_key(key) {
            return;
        }
        if map.len() >= CACHE_LIMIT {
            map.retain(|_, entry| *entry == Entry::Pending);
        }
        map.insert(key.clone(), Entry::Pending);
        if let Ok(mut wanted) = self.wanted.lock()
            && !wanted.contains(key)
        {
            wanted.push(key.clone());
        }
        let _ = self.requests.send(key.clone());
    }

    /// Names the files that are still wanted, replacing every earlier request. A queued
    /// measurement of any other file is skipped, and one that is running stops at its next block.
    pub(crate) fn set_wanted(&self, keys: Vec<Key>) {
        if let Ok(mut wanted) = self.wanted.lock() {
            *wanted = keys;
        }
    }
}

/// How one song gets its gains. Nothing here waits: until the measurement is in, the song
/// plays at its own level, and gains that arrive later are marked so the output eases to them.
#[derive(Default)]
pub(crate) struct Settling {
    settled: Option<Norm>,
    played_unmeasured: bool,
}

impl Settling {
    pub(crate) fn norm(
        &mut self,
        tags: &Tags,
        key: Option<&Key>,
        analyzer: &Analyzer,
        mode: Normalization,
    ) -> Norm {
        if let Some(norm) = self.settled {
            return norm;
        }
        if let Some(norm) = tags.norm() {
            self.settled = Some(norm);
            return norm;
        }
        let Some(key) = key else {
            let norm = Norm::with_source(LoudnessSource::Unavailable);
            self.settled = Some(norm);
            return norm;
        };
        if mode == Normalization::Off {
            // Nothing is measured until the listener asks for normalization.
            return Norm::UNITY;
        }
        analyzer.request(key);
        match analyzer.lookup(key) {
            Some(Entry::Done(Some(measured))) => {
                let norm = Norm {
                    late: self.played_unmeasured,
                    ..measured.norm()
                };
                self.settled = Some(norm);
                norm
            }
            Some(Entry::Done(None)) => {
                let norm = Norm::with_source(LoudnessSource::Unavailable);
                self.settled = Some(norm);
                norm
            }
            _ => {
                self.played_unmeasured = true;
                Norm::with_source(LoudnessSource::Measuring)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaygain_gains_and_peaks_parse_in_their_usual_spellings() {
        assert_eq!(parse_gain_db("-6.54 dB"), Some(-6.54));
        assert_eq!(parse_gain_db("+3.2dB"), Some(3.2));
        assert_eq!(parse_gain_db(" 0.00 DB "), Some(0.0));
        assert_eq!(parse_gain_db("-4"), Some(-4.0));
        assert_eq!(parse_gain_db("loud"), None);
        assert_eq!(parse_gain_db("NaN dB"), None);
        assert_eq!(parse_gain_db("900 dB"), None);
        assert_eq!(parse_peak("0.987654"), Some(0.987_654));
        assert_eq!(parse_peak("0"), None);
        assert_eq!(parse_peak("-1"), None);
        assert_eq!(parse_peak("inf"), None);
    }

    #[test]
    fn a_sound_check_value_becomes_a_gain_against_our_reference() {
        // 1000 means no change for iTunes, which sits 2 dB above our reference.
        let flat = parse_sound_check(" 000003E8 000003E8 00000000").unwrap();
        assert!((flat + 2.0).abs() < 1e-4, "{flat}");
        // 250 is 6.02 dB of gain, the larger of the two channels decides.
        let louder = parse_sound_check("000000FA 000000C8").unwrap();
        assert!((louder - (6.0206 - 2.0)).abs() < 1e-3, "{louder}");
        assert_eq!(parse_sound_check("00000000 00000000"), None);
        assert_eq!(parse_sound_check("zz zz"), None);
        assert_eq!(parse_sound_check(""), None);
    }

    #[test]
    fn an_r128_gain_is_moved_to_our_reference_and_replaces_other_tags_in_an_opus_file() {
        assert_eq!(parse_r128("0"), Some(5.0));
        assert_eq!(parse_r128(" -2560 "), Some(-5.0));
        assert_eq!(parse_r128("+256"), Some(6.0));
        for broken in ["", "-3.5", "-6 dB", "40000", "32767"] {
            assert_eq!(parse_r128(broken), None, "{broken}");
        }
        let tags = Tags {
            track_gain_db: Some(-9.0),
            track_peak: Some(0.9),
            sound_check_db: Some(-9.0),
            ..Tags::default()
        };
        assert_eq!(tags.for_opus(), tags, "no R128 tag, so the others count");
        let song = Tags {
            r128_track_db: Some(-5.0),
            ..tags
        };
        let norm = song.for_opus().norm().unwrap();
        assert!((norm.track - 0.562_341).abs() < 1e-5, "{}", norm.track);
        assert_eq!(
            (norm.source, norm.album_fallback),
            (LoudnessSource::Tags, true)
        );
        // A song at the tag's own reference comes up by the 5 dB between the two, and a quieter one no further.
        for quiet in [5.0, 12.0] {
            let song = Tags {
                r128_track_db: Some(quiet),
                r128_album_db: Some(-1.0),
                ..tags
            };
            let norm = song.for_opus().norm().unwrap();
            assert!((norm.track - 1.778_279).abs() < 1e-4, "{}", norm.track);
            assert!((norm.album - 0.891_251).abs() < 1e-5, "{}", norm.album);
            assert!(!norm.album_fallback);
        }
    }

    #[test]
    fn a_gain_is_stopped_by_the_peak_and_never_boosts_without_one() {
        // +6 dB on a song that peaks at 0.9 can only grow to 1 / 0.9.
        assert!((linear(6.0, Some(0.9)) - 1.0 / 0.9).abs() < 1e-5);
        // A cut is untouched by a peak.
        assert!((linear(-6.0, Some(0.9)) - 0.501_187).abs() < 1e-5);
        // With no peak a boost is held at unity and a cut still applies.
        assert_eq!(linear(6.0, None), 1.0);
        assert!((linear(-6.0, None) - 0.501_187).abs() < 1e-5);
    }

    #[test]
    fn tags_choose_replaygain_first_then_sound_check_and_album_falls_back_to_track() {
        let mut tags = Tags {
            track_gain_db: Some(-5.0),
            track_peak: Some(0.8),
            sound_check_db: Some(-9.0),
            ..Tags::default()
        };
        let norm = tags.norm().unwrap();
        assert_eq!(norm.source, LoudnessSource::Tags);
        assert!(norm.album_fallback);
        assert_eq!(norm.album, norm.track);
        tags.album_gain_db = Some(-3.0);
        tags.album_peak = Some(0.9);
        let norm = tags.norm().unwrap();
        assert!(!norm.album_fallback);
        assert!((norm.album - 0.707_946).abs() < 1e-5);
        tags.track_gain_db = None;
        assert_eq!(tags.norm().unwrap().source, LoudnessSource::Tags);
        tags.album_gain_db = None;
        assert_eq!(tags.norm().unwrap().source, LoudnessSource::SoundCheck);
        tags.album_gain_db = Some(6.0);
        tags.album_peak = Some(0.75);
        tags.sound_check_db = None;
        let norm = tags.norm().unwrap();
        assert_eq!(norm.source, LoudnessSource::Tags);
        assert_eq!(norm.track, norm.album);
        assert!((norm.track - 1.0 / 0.75).abs() < 1e-6);
        assert!(!norm.album_fallback);
    }

    #[test]
    fn the_status_byte_round_trips() {
        for source in [
            LoudnessSource::Idle,
            LoudnessSource::Tags,
            LoudnessSource::SoundCheck,
            LoudnessSource::Measured,
            LoudnessSource::Measuring,
            LoudnessSource::Unavailable,
        ] {
            for album_fallback in [false, true] {
                let norm = Norm {
                    source,
                    album_fallback,
                    ..Norm::UNITY
                };
                assert_eq!(
                    loudness_from_status(norm.status()),
                    Loudness {
                        source,
                        album_fallback
                    }
                );
            }
        }
    }

    #[test]
    fn k_weighting_gives_a_997_hz_tone_its_own_level_at_common_rates() {
        // EBU Tech 3341: a stereo 997 Hz sine at -23 dBFS reads -23.0 LUFS.
        for rate in [44_100_u32, 48_000, 96_000] {
            let mut filters = [k_weighting(f64::from(rate)), k_weighting(f64::from(rate))];
            let amplitude = 10.0_f64.powf(-23.0 / 20.0);
            let seconds = 4;
            let mut sum = 0.0;
            let mut n = 0_u64;
            for i in 0..rate * seconds {
                let x = amplitude
                    * (std::f64::consts::TAU * 997.0 * f64::from(i) / f64::from(rate)).sin();
                let mut power = 0.0;
                for filter in &mut filters {
                    let mut y = x;
                    for stage in filter.iter_mut() {
                        y = stage.run(y);
                    }
                    if i > rate {
                        power += y * y;
                    }
                }
                if i > rate {
                    sum += power;
                    n += 1;
                }
            }
            let lufs = block_loudness(sum / n as f64);
            assert!((lufs + 23.0).abs() < 0.1, "{rate} Hz read {lufs} LUFS");
        }
    }

    #[test]
    fn the_gate_ignores_silence_and_the_quiet_parts() {
        let loud = 10.0_f64.powf((-20.0 + 0.691) / 10.0);
        let quiet = 10.0_f64.powf((-40.0 + 0.691) / 10.0);
        let silent = 0.0;
        let blocks: Vec<f64> = std::iter::repeat_n(loud, 50)
            .chain(std::iter::repeat_n(quiet, 50))
            .chain(std::iter::repeat_n(silent, 50))
            .collect();
        let lufs = integrated(&blocks).unwrap();
        assert!((lufs + 20.0).abs() < 0.01, "{lufs}");
        assert_eq!(integrated(&[0.0, 0.0]), None);
        assert_eq!(integrated(&[]), None);
    }

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    fn key(name: &str) -> Key {
        (PathBuf::from(name), 1, 1)
    }

    fn until(what: &str, mut ready: impl FnMut() -> bool) {
        let started = Instant::now();
        while !ready() {
            assert!(
                started.elapsed() < crate::tests::PATIENCE,
                "timed out: {what}"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn quiet_result() -> Option<Measured> {
        Some(Measured {
            lufs: -28.0,
            peak: 0.1,
        })
    }

    #[test]
    fn a_song_being_measured_plays_at_its_own_level_and_its_gains_arrive_marked_late() {
        let release = Arc::new(AtomicBool::new(false));
        let gate = release.clone();
        let analyzer = Analyzer::with_measure(
            || false,
            move |_, stop| {
                while !gate.load(Ordering::Acquire) && !stop() {
                    thread::sleep(Duration::from_millis(1));
                }
                quiet_result()
            },
        );
        let song = key("a.flac");
        let mut settling = Settling::default();
        let tags = Tags::default();
        for _ in 0..3 {
            let norm = settling.norm(&tags, Some(&song), &analyzer, Normalization::Track);
            assert_eq!(norm.source, LoudnessSource::Measuring);
            assert_eq!((norm.track, norm.album, norm.late), (1.0, 1.0, false));
        }
        release.store(true, Ordering::Release);
        until("the measurement", || {
            matches!(analyzer.lookup(&song), Some(Entry::Done(_)))
        });
        let norm = settling.norm(&tags, Some(&song), &analyzer, Normalization::Track);
        assert_eq!(norm.source, LoudnessSource::Measured);
        assert!(norm.late, "the song had already started without it");
        assert!((norm.track - 3.162).abs() < 0.01, "{}", norm.track);

        // A song whose measurement was in before it started has nothing to ease.
        let mut fresh = Settling::default();
        let norm = fresh.norm(&tags, Some(&song), &analyzer, Normalization::Track);
        assert_eq!(norm.source, LoudnessSource::Measured);
        assert!(!norm.late);
    }

    #[test]
    fn a_song_is_not_measured_while_normalization_is_off_and_tags_need_no_measuring() {
        let analyzer = Analyzer::with_measure(|| false, |_, _| panic!("nothing to measure"));
        let song = key("b.flac");
        let mut settling = Settling::default();
        let norm = settling.norm(&Tags::default(), Some(&song), &analyzer, Normalization::Off);
        assert_eq!(norm, Norm::UNITY);
        assert_eq!(analyzer.lookup(&song), None);
        let tags = Tags {
            track_gain_db: Some(-4.0),
            ..Tags::default()
        };
        let mut tagged = Settling::default();
        let norm = tagged.norm(&tags, Some(&song), &analyzer, Normalization::Track);
        assert_eq!(norm.source, LoudnessSource::Tags);
        assert_eq!(analyzer.lookup(&song), None);
    }

    #[test]
    fn a_panicking_measurement_is_unavailable_and_the_next_song_is_measured() {
        let analyzer = Analyzer::with_measure(
            || false,
            |path, _| {
                assert_ne!(path, Path::new("broken.flac"), "decoder panic");
                quiet_result()
            },
        );
        let broken = key("broken.flac");
        let next = key("next.flac");
        let mut settling = Settling::default();
        let tags = Tags::default();
        settling.norm(&tags, Some(&broken), &analyzer, Normalization::Track);
        analyzer.request(&next);
        until("a result for the panicking file", || {
            settling
                .norm(&tags, Some(&broken), &analyzer, Normalization::Track)
                .source
                == LoudnessSource::Unavailable
        });
        until("the next file", || {
            analyzer.lookup(&next) == Some(Entry::Done(quiet_result()))
        });
    }

    #[test]
    fn a_measurement_told_to_stop_is_forgotten_even_if_its_song_is_wanted_again() {
        let started = Arc::new(AtomicBool::new(false));
        let seen_stop = Arc::new(AtomicBool::new(false));
        let go_on = Arc::new(AtomicBool::new(false));
        let (begun, seen, go) = (started.clone(), seen_stop.clone(), go_on.clone());
        let analyzer = Analyzer::with_measure(
            || false,
            move |_, stop| {
                begun.store(true, Ordering::Release);
                while !stop() {
                    thread::sleep(Duration::from_millis(1));
                }
                seen.store(true, Ordering::Release);
                while !go.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(1));
                }
                None
            },
        );
        let song = key("seek.flac");
        analyzer.request(&song);
        until("the measurement to start", || {
            started.load(Ordering::Acquire)
        });
        // A seek empties the list while the song is measured, then puts the song back.
        analyzer.set_wanted(Vec::new());
        until("the stop", || seen_stop.load(Ordering::Acquire));
        analyzer.set_wanted(vec![song.clone()]);
        go_on.store(true, Ordering::Release);
        until("the entry to be forgotten", || {
            analyzer.lookup(&song).is_none()
        });
        // It is not kept as "cannot be measured", so asking again starts a new measurement.
        analyzer.request(&song);
        assert_eq!(analyzer.lookup(&song), Some(Entry::Pending));
        analyzer.set_wanted(Vec::new());
        go_on.store(true, Ordering::Release);
    }

    #[test]
    fn skipped_songs_are_dropped_from_the_queue_and_the_running_measurement_stops() {
        let log: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
        let seen = log.clone();
        let analyzer = Analyzer::with_measure(
            || false,
            move |path, stop| {
                seen.lock().unwrap().push(path.to_path_buf());
                if path == Path::new("first.flac") {
                    // A long song: it only ends when it is told to stop.
                    while !stop() {
                        thread::sleep(Duration::from_millis(1));
                    }
                    return None;
                }
                quiet_result()
            },
        );
        let songs = ["first.flac", "second.flac", "third.flac", "fourth.flac"].map(key);
        for song in &songs {
            analyzer.request(song);
        }
        until("the first measurement to start", || {
            log.lock().unwrap().len() == 1
        });
        // The listener skips ahead to the fourth song.
        analyzer.set_wanted(vec![songs[3].clone()]);
        until("the fourth measurement", || {
            matches!(analyzer.lookup(&songs[3]), Some(Entry::Done(Some(_))))
        });
        assert_eq!(
            *log.lock().unwrap(),
            [PathBuf::from("first.flac"), PathBuf::from("fourth.flac")]
        );
        for skipped in &songs[..3] {
            assert_eq!(
                analyzer.lookup(skipped),
                None,
                "{skipped:?} can be asked for again"
            );
        }
        analyzer.request(&songs[0]);
        assert_eq!(analyzer.lookup(&songs[0]), Some(Entry::Pending));
        // Let the long measurement go, so the thread ends with the test.
        analyzer.set_wanted(Vec::new());
    }
}
