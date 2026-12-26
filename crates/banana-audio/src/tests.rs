use super::*;
use banana_core::ids::{CatalogId, EntryId, TrackIdentity};
use banana_core::player::{PlayerWindow, UnavailableReason, WindowRev, WindowSlot};
use banana_core::track::{PlainText, TrackMeta};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

mod chapters;
mod opus;

const RATE: u32 = 48_000;
static TEMP_ID: AtomicUsize = AtomicUsize::new(0);

struct Fixtures(PathBuf);

impl Fixtures {
    fn new() -> Self {
        let base = std::env::temp_dir();
        loop {
            let n = TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("banana-audio-{}-{n}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(err) => panic!("cannot create audio test folder: {err}"),
            }
        }
    }

    fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Fixtures {
    fn drop(&mut self) {
        // Worker shutdown is asynchronous. A decoder may still be closing a file.
        for _ in 0..50 {
            if fs::remove_dir_all(&self.0).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
}

struct Paths(HashMap<LocalId, PathBuf>);

impl PathResolver for Paths {
    fn resolve(&self, id: &LocalId) -> Option<PathBuf> {
        self.0.get(id).cloned()
    }
}

fn id(entry: u64) -> LocalId {
    LocalId::from_bytes(u128::from(entry).to_be_bytes())
}

fn resolver(entries: impl IntoIterator<Item = (u64, PathBuf)>) -> Arc<Paths> {
    Arc::new(Paths(
        entries
            .into_iter()
            .map(|(entry, path)| (id(entry), path))
            .collect(),
    ))
}

fn slot(entry: u64) -> WindowSlot {
    WindowSlot {
        entry: EntryId::from_raw(entry),
        track: TrackMeta {
            identity: TrackIdentity::Local(id(entry)),
            library_id: None,
            title: PlainText::sanitize("Generated tone"),
            artist: PlainText::sanitize(""),
            album: None,
            duration_ms: None,
        },
    }
}

fn wav(rate: u32, frames: u32, sample: impl Fn(u32) -> i16) -> Vec<u8> {
    let size = frames * 2;
    let mut bytes = Vec::with_capacity((44 + size) as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + size).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&size.to_le_bytes());
    for frame in 0..frames {
        bytes.extend_from_slice(&sample(frame).to_le_bytes());
    }
    bytes
}

fn wait(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < deadline, "timed out waiting for playback");
        thread::sleep(Duration::from_millis(2));
    }
}

struct Harness {
    engine: NativeEngine,
    clock: ManualClock,
    reports: Vec<PlayerReport>,
    elapsed_ms: u64,
    /// Frames the worker is known to have queued beyond what the sink has been told to render ([`Harness::feed`]).
    credit: u64,
}

impl Harness {
    fn new(entries: impl IntoIterator<Item = (u64, PathBuf)>) -> Self {
        let clock = ManualClock::default();
        let engine = NativeEngine::new(
            resolver(entries),
            SinkFactory::Null {
                rate: RATE,
                channels: 1,
                clock: clock.clone(),
            },
        );
        let mut result = Self {
            engine,
            clock,
            reports: Vec::new(),
            elapsed_ms: 0,
            credit: 0,
        };
        result.until(|reports| reports.contains(&PlayerReport::Ready));
        result
    }

    #[track_caller]
    fn until(&mut self, check: impl Fn(&[PlayerReport]) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.reports.extend(self.engine.drain_reports());
            if check(&self.reports) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "playback reports: {:?}",
                self.reports
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn send(&mut self, command: PlayerCommand) {
        self.engine.apply(&command).unwrap();
        // The queue may be flushed or refilled by it: what was known about it no longer holds.
        self.credit = 0;
    }

    fn load(
        &mut self,
        rev: u64,
        current: WindowSlot,
        next: [Option<WindowSlot>; 2],
        playing: bool,
    ) {
        self.send(PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(rev),
            current: Some(current),
            next,
            playing,
            position_ms: 0,
        }));
    }

    fn primed(&self) {
        wait(|| self.engine.controls.playing.load(Ordering::Acquire));
    }

    /// Waits until the worker has at least `frames` queued ahead of the sink, or has nothing more to queue, so the sink
    /// never renders silence only because the worker was slow (the manual clock runs far faster than real time, and a busy
    /// machine can hold the worker back for longer than the sink's queue lasts). Looks at the worker's report only after a
    /// whole turn of its loop that began once the sink had rendered everything it was told to. Gives up after two seconds
    /// and says so, for a state in which the worker does not feed at all (the caller then stops waiting for a while).
    #[must_use]
    fn feed(&mut self, frames: u64) -> bool {
        if self.credit >= frames {
            self.credit = self.credit.saturating_sub(frames);
            return true;
        }
        let controls = &self.engine.controls;
        if !controls.playing.load(Ordering::Acquire) {
            return true;
        }
        let feed = &controls.feed;
        let first = feed.turns.load(Ordering::Acquire);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if feed.turns.load(Ordering::Acquire) >= first + 2 {
                let ahead = feed.ahead.load(Ordering::Acquire);
                if feed.drained.load(Ordering::Acquire) {
                    self.credit = u64::MAX;
                    return true;
                }
                if ahead >= frames {
                    self.credit = ahead - frames;
                    return true;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn advance(&mut self, milliseconds: u64) {
        let mut feeding = true;
        for chunk in (0..milliseconds).step_by(10) {
            let ms = (milliseconds - chunk).min(10);
            if feeding {
                feeding = self.feed(ms * u64::from(RATE) / 1000);
            }
            self.elapsed_ms += ms;
            self.clock.advance(Duration::from_millis(ms));
            let frames = self.elapsed_ms * u64::from(RATE) / 1000;
            wait(|| self.clock.capture.lock().unwrap().1 >= frames);
        }
        self.reports.extend(self.engine.drain_reports());
    }
}

#[test]
fn probes_all_slots_and_reports_precise_rejection_reasons() {
    use UnavailableReason::{DecodeFailed, FileMissing, UnsupportedFormat};

    let files = Fixtures::new();
    let good = files.write("valid.wav", &wav(RATE, 1024, |_| 1000));
    let invalid = files.write("invalid.wav", b"not a media file");
    let surround = files.write(
        "surround.opus",
        include_bytes!("../tests/fixtures/surround.opus"),
    );
    // Three valid six-channel AAC headers. The demuxer recognizes them, but
    // Symphonia's AAC decoder only initializes for mono or stereo.
    let mut adts = vec![0xff, 0xf1, 0x51, 0x80, 0x02, 0xff, 0xfc];
    adts.resize(23, 0);
    let undecodable = files.write("six-channels.aac", &adts.repeat(3));

    let mut harness = Harness::new([
        (1, good),
        (2, files.0.join("missing.wav")),
        (4, invalid),
        (5, surround),
        (6, undecodable),
    ]);
    assert_eq!(harness.engine.kind(), EngineKind::Native);
    harness.load(1, slot(1), [Some(slot(2)), Some(slot(3))], false);
    harness.until(|reports| {
        reports.contains(&PlayerReport::Accepted {
            rev: WindowRev(1),
            entry: slot(1).entry,
        }) && [2, 3].into_iter().all(|n| {
            reports.contains(&PlayerReport::Rejected {
                rev: WindowRev(1),
                entry: slot(n).entry,
                reason: FileMissing,
            })
        })
    });
    harness.load(2, slot(4), [Some(slot(5)), Some(slot(6))], false);
    harness.until(|reports| {
        reports
            .iter()
            .filter(|report| {
                matches!(
                    report,
                    PlayerReport::Rejected {
                        rev: WindowRev(2),
                        ..
                    }
                )
            })
            .count()
            == 3
    });
    for (entry, reason) in [
        (4, UnsupportedFormat),
        (5, UnsupportedFormat),
        (6, DecodeFailed),
    ] {
        assert!(
            harness.reports.contains(&PlayerReport::Rejected {
                rev: WindowRev(2),
                entry: slot(entry).entry,
                reason,
            }),
            "{:?}",
            harness.reports
        );
    }
    let mut catalog = slot(7);
    catalog.track.identity = TrackIdentity::Catalog(CatalogId::new("apple").unwrap());
    harness.load(3, catalog, [None, None], false);
    harness.until(|reports| {
        reports.contains(&PlayerReport::Rejected {
            rev: WindowRev(3),
            entry: slot(7).entry,
            reason: UnsupportedFormat,
        })
    });
}

#[test]
fn seek_flushes_audio_pause_holds_and_play_resumes() {
    let files = Fixtures::new();
    let path = files.write(
        "seek.wav",
        &wav(RATE, RATE * 2, |n| if n < RATE / 2 { 8192 } else { 16384 }),
    );
    let mut harness = Harness::new([(1, path)]);
    let entry = slot(1).entry;
    harness.load(1, slot(1), [None, None], true);
    harness.primed();
    harness.advance(300);
    harness.until(|reports| {
        reports.iter().any(|r|
        matches!(r, PlayerReport::Position { entry: e, position_ms: 250..=300 } if *e == entry)
    )
    });

    harness.send(PlayerCommand::Pause);
    harness.until(|reports| {
        reports.iter().any(|r|
        matches!(r, PlayerReport::Paused { entry: e, position_ms: 299..=300 } if *e == entry)
    )
    });
    harness.reports.clear();
    harness.advance(300);
    assert!(
        harness.clock.capture.lock().unwrap().0[14_400..]
            .iter()
            .all(|s| *s == 0.0)
    );
    assert!(
        !harness
            .reports
            .iter()
            .any(|r| matches!(r, PlayerReport::Position { .. }))
    );

    harness.send(PlayerCommand::Seek { position_ms: 500 });
    harness.until(|reports| {
        reports.iter().any(|r|
        matches!(r, PlayerReport::Position { entry: e, position_ms: 480..=520 } if *e == entry)
    )
    });
    harness.send(PlayerCommand::Play);
    harness.primed();
    harness.advance(300);
    assert!(
        harness.clock.capture.lock().unwrap().0[28_800..]
            .iter()
            .all(|s| (*s - 0.5).abs() < 0.001)
    );
    harness.until(|reports| {
        reports.iter().any(|r|
        matches!(r, PlayerReport::Position { entry: e, position_ms: 750..=800 } if *e == entry)
    )
    });

    harness.reports.clear();
    harness.send(PlayerCommand::ResetSession);
    harness.until(|reports| reports.contains(&PlayerReport::Ready));
    harness.advance(40);
    assert!(
        harness.clock.capture.lock().unwrap().0[43_200..]
            .iter()
            .all(|s| *s == 0.0)
    );
}

/// The last song of a queue is loaded again at its end, and the seek bar goes there too.
#[test]
fn a_song_at_its_end_is_over_and_not_broken() {
    let good = shared_fixtures().join("good");
    for name in [
        "tone.flac",
        "tone.wav",
        "tone.mp3",
        "tone_aac.m4a",
        "tone_alac.m4a",
        "tone.ogg",
        "tone.opus",
    ] {
        for position_ms in [1_000, 1_044, 5_000] {
            let mut decoder = decode::Decoder::open(&good.join(name)).unwrap();
            assert_eq!(decoder.seek(position_ms), Ok(()), "{name} {position_ms}");
        }

        let mut harness = Harness::new([(1, good.join(name)), (2, good.join("tone.wav"))]);
        harness.load(1, slot(1), [Some(slot(2)), None], true);
        harness.primed();
        harness.advance(100);
        harness.send(PlayerCommand::Seek { position_ms: 1_000 });
        // The worker takes the seek when it gets to it, so the clock runs until the next song is heard.
        let next = PlayerReport::Started {
            entry: slot(2).entry,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !harness.reports.contains(&next) {
            assert!(Instant::now() < deadline, "{name}: {:?}", harness.reports);
            harness.advance(10);
            harness.reports.extend(harness.engine.drain_reports());
        }
        assert!(
            harness.reports.contains(&PlayerReport::Ended {
                entry: slot(1).entry,
            }),
            "{name}: {:?}",
            harness.reports
        );

        harness.send(PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(2),
            current: Some(slot(1)),
            next: [None, None],
            playing: false,
            position_ms: 1_000,
        }));
        harness.until(|reports| {
            reports.contains(&PlayerReport::Accepted {
                rev: WindowRev(2),
                entry: slot(1).entry,
            })
        });
        assert!(
            !harness.reports.iter().any(|report| matches!(
                report,
                PlayerReport::Failed { .. } | PlayerReport::Rejected { .. }
            )),
            "{name}: {:?}",
            harness.reports
        );
    }
}

#[test]
fn gapless_handoff_and_resampler_duration_follow_output_frames() {
    let files = Fixtures::new();
    let first = files.write("first.wav", &wav(44_100, 44_100, |_| 8192));
    let second = files.write("second.wav", &wav(RATE, RATE, |_| 16384));
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.load(1, slot(1), [Some(slot(2)), None], true);
    harness.primed();
    harness.advance(1_040);
    let start = PlayerReport::Started {
        entry: slot(2).entry,
    };
    harness.until(|reports| reports.contains(&start));
    let end = PlayerReport::Ended {
        entry: slot(1).entry,
    };
    let index = harness.reports.iter().position(|r| *r == start).unwrap();
    assert_eq!(harness.reports[index - 1], end);
    {
        let capture = harness.clock.capture.lock().unwrap();
        let boundary = capture
            .0
            .iter()
            .position(|sample| (*sample - 0.5).abs() < 0.001)
            .unwrap();
        assert!(
            (47_520..=48_480).contains(&boundary),
            "boundary frame {boundary}"
        );
        assert!(
            capture.0[boundary - 32..boundary + 32]
                .iter()
                .all(|s| s.abs() > 0.05)
        );
    }

    // A host revision confirming the handoff must preserve buffered position.
    harness.load(2, slot(2), [None, None], true);
    harness.until(|reports| {
        reports.contains(&PlayerReport::Accepted {
            rev: WindowRev(2),
            entry: slot(2).entry,
        })
    });
    harness.advance(510);
    harness.until(|reports| reports.iter().any(|r|
        matches!(r, PlayerReport::Position { entry, position_ms: 490..=550 } if *entry == slot(2).entry)
    ));
    assert_eq!(harness.reports.iter().filter(|r| **r == start).count(), 1);
}

#[test]
fn decoder_panic_recovers_once_and_second_panic_fails_the_entry() {
    let files = Fixtures::new();
    let path = files.write("panic.wav", &wav(RATE, RATE, |_| 8192));
    let mut harness = Harness::new([(1, path)]);
    harness.load(1, slot(1), [None, None], true);
    harness.primed();
    harness.engine.commands.send(EngineCmd::Panic).unwrap();
    harness.until(|reports| reports.contains(&PlayerReport::EngineRestarted));
    harness.load(2, slot(1), [None, None], true);
    harness.primed();
    harness.engine.commands.send(EngineCmd::Panic).unwrap();
    harness.until(|reports| {
        reports.contains(&PlayerReport::Failed {
            entry: slot(1).entry,
            reason: UnavailableReason::OutputUnavailable,
        })
    });
}

#[test]
fn reports_can_be_drained_while_resolution_is_blocked() {
    struct HeldPath {
        entered: Sender<()>,
        release: std::sync::Mutex<Receiver<()>>,
    }

    impl PathResolver for HeldPath {
        fn resolve(&self, _: &LocalId) -> Option<PathBuf> {
            self.entered.send(()).unwrap();
            let _ = self
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2));
            None
        }
    }

    let (entered, in_resolver) = channel();
    let (release, unblock) = channel();
    let mut engine = NativeEngine::new(
        Arc::new(HeldPath {
            entered,
            release: std::sync::Mutex::new(unblock),
        }),
        SinkFactory::Null {
            rate: RATE,
            channels: 2,
            clock: ManualClock::default(),
        },
    );
    engine
        .apply(&PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(1),
            current: Some(slot(1)),
            next: [None, None],
            playing: false,
            position_ms: 0,
        }))
        .unwrap();
    in_resolver.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(engine.drain_reports(), vec![PlayerReport::Ready]);
    assert!(engine.drain_reports().is_empty());
    engine.apply(&PlayerCommand::ResetSession).unwrap();
    release.send(()).unwrap();
    wait(|| engine.drain_reports().contains(&PlayerReport::Ready));
}

#[test]
fn the_decoder_rests_while_nothing_plays_and_wakes_for_a_command() {
    let files = Fixtures::new();
    let path = files.write("rest.wav", &wav(RATE, RATE, |_| 16384));
    let mut harness = Harness::new([(1, path)]);
    harness.load(1, slot(1), [None, None], false);
    let turns = |harness: &Harness| harness.engine.controls.feed.turns.load(Ordering::Acquire);
    let rests = |harness: &Harness| {
        let before = turns(harness);
        thread::sleep(Duration::from_millis(400));
        turns(harness) <= before + 1
    };
    wait(|| rests(&harness));

    // Playing, it turns at its usual speed again, and the whole song is heard.
    harness.send(PlayerCommand::Play);
    harness.primed();
    assert!(!rests(&harness));
    harness.advance(1_100);
    harness.until(|reports| {
        reports.contains(&PlayerReport::Ended {
            entry: EntryId::from_raw(1),
        })
    });

    // After its end nothing is left to do, and a pause must not keep it awake either.
    harness.send(PlayerCommand::Pause);
    wait(|| rests(&harness));
}

#[test]
fn cubic_volume_ramps_for_ten_milliseconds() {
    let files = Fixtures::new();
    let path = files.write("gain.wav", &wav(RATE, RATE, |_| 16384));
    let mut harness = Harness::new([(1, path)]);
    harness.load(1, slot(1), [None, None], true);
    harness.primed();
    harness.advance(20);
    harness.send(PlayerCommand::SetVolume {
        percent: 50,
        muted: false,
    });
    wait(|| harness.engine.controls.gain.load(Ordering::Acquire) == 0.125_f32.to_bits());
    harness.advance(20);
    let capture = harness.clock.capture.lock().unwrap();
    let ramp = &capture.0[960..1440];
    assert!(ramp[0] > 0.49 && ramp[239] > 0.25 && ramp[239] < 0.31);
    assert!((ramp[479] - 0.0625).abs() < 0.001);
    assert!((capture.0[1919] - 0.0625).abs() < 0.001);
    assert_eq!(worker::volume(100, true), 0.0);
}

#[test]
fn a_blend_takes_its_share_of_the_volume_in_long_ramps_and_gives_all_of_it_back() {
    let files = Fixtures::new();
    let path = files.write("blend.wav", &wav(RATE, RATE, |_| 16384));
    let mut harness = Harness::new([(1, path)]);
    // Silent before the song comes, as for one that a blend moves on to.
    harness.engine.set_gain(0);
    harness.load(1, slot(1), [None, None], true);
    harness.primed();
    harness.advance(20);
    harness.engine.set_gain(500);
    harness.advance(60);
    // The listener's own volume counts at the same time, and with its own short ramp.
    harness.send(PlayerCommand::SetVolume {
        percent: 50,
        muted: false,
    });
    wait(|| harness.engine.controls.gain.load(Ordering::Acquire) == 0.125_f32.to_bits());
    harness.advance(20);
    harness.engine.set_gain(1_000);
    harness.advance(60);
    let capture = harness.clock.capture.lock().unwrap();
    let at = |ms: usize| capture.0[ms * RATE as usize / 1_000];
    assert_eq!(at(19), 0.0);
    assert!((at(45) - 0.125).abs() < 0.02, "half of the way: {}", at(45));
    assert!((at(79) - 0.25).abs() < 0.001);
    assert!((at(99) - 0.03125).abs() < 0.001);
    assert!((at(159) - 0.0625).abs() < 0.001);
}

#[test]
#[ignore = "requires a default audio output device"]
fn real_device_smoke() {
    let files = Fixtures::new();
    let path = files.write(
        "quiet.wav",
        &wav(RATE, RATE / 3, |n| {
            (1000.0 * (n as f32 * 220.0 * std::f32::consts::TAU / RATE as f32).sin()) as i16
        }),
    );
    run_real_device(&path);
}

fn run_real_device(path: &Path) {
    let mut engine = NativeEngine::new(resolver([(1, path.to_owned())]), SinkFactory::Cpal);
    let entry = slot(1).entry;
    engine
        .apply(&PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(1),
            current: Some(slot(1)),
            next: [None, None],
            playing: true,
            position_ms: 0,
        }))
        .unwrap();
    let mut reports = Vec::new();
    wait(|| {
        reports.extend(engine.drain_reports());
        assert!(
            !reports.contains(&PlayerReport::Failed {
                entry,
                reason: UnavailableReason::OutputUnavailable,
            }),
            "default CPAL output could not be opened"
        );
        reports.contains(&PlayerReport::Ended { entry })
    });
    assert!(reports.contains(&PlayerReport::Started { entry }));
}

fn shared_fixtures() -> PathBuf {
    let root = std::env::var_os("BANANA_AUDIO_FIXTURES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../banana-library/tests/fixtures"),
        PathBuf::from,
    );
    assert!(
        root.join("manifest.json").is_file(),
        "Missing audio fixture manifest at {}. Restore the committed fixtures or set BANANA_AUDIO_FIXTURES to a fixture checkout.",
        root.display()
    );
    root
}

#[test]
fn shared_formats_decode() {
    let root = shared_fixtures();
    for name in [
        "tone.flac",
        "untagged.flac",
        "tone.wav",
        "tone_48k_stereo.wav",
        "tone.mp3",
        "tone_aac.m4a",
        "tone_alac.m4a",
        "tone.ogg",
        "tone.opus",
    ] {
        let path = root.join("good").join(name);
        let decoder =
            decode::Decoder::open(&path).unwrap_or_else(|reason| panic!("{name}: {reason:?}"));
        assert_fixture_audio(decoder, name);
    }
}

#[test]
fn hostile_and_art_fixtures_have_expected_decoder_outcomes() {
    let root = shared_fixtures();
    let mut expected = std::collections::BTreeMap::from([
        ("hostile/truncated.flac", false),
        ("hostile/lying_apic.mp3", false),
        ("hostile/garbage.m4a", false),
        ("hostile/png_named.flac", false),
        ("hostile/zero.flac", false),
        ("hostile/long_title.flac", true),
        ("hostile/evil_genre.flac", true),
        ("art/cover64.png", false),
        ("art/cover64.jpg", false),
        ("art/too_wide.png", false),
    ]);

    for dir in ["hostile", "art"] {
        for file in fs::read_dir(root.join(dir)).unwrap() {
            let file = file.unwrap();
            let name = format!("{dir}/{}", file.file_name().to_string_lossy());
            let should_decode = expected
                .remove(name.as_str())
                .unwrap_or_else(|| panic!("Unclassified fixture: {name}"));
            match decode::Decoder::open(&file.path()) {
                Ok(decoder) => {
                    assert_fixture_audio(decoder, &name);
                    assert!(
                        should_decode,
                        "{name}: expected UnsupportedFormat, decoded audio"
                    );
                }
                Err(reason) => {
                    assert!(!should_decode, "{name}: expected audio, got {reason:?}");
                    assert_eq!(reason, UnavailableReason::UnsupportedFormat, "{name}");
                }
            }
        }
    }
    assert!(expected.is_empty(), "Missing fixtures: {expected:?}");
}

fn assert_fixture_audio(mut decoder: decode::Decoder, name: &str) {
    let output = output::Format {
        rate: RATE,
        channels: 2,
    };
    let mut samples = Vec::new();
    let mut frames = 0;
    let mut audible = false;
    for _ in 0..256 {
        let complete = decoder
            .read(output, &mut samples)
            .unwrap_or_else(|reason| panic!("{name}: {reason:?}"));
        assert!(samples.iter().all(|sample| sample.is_finite()), "{name}");
        frames += samples.len() / output.channels;
        assert!(frames <= 52_800, "{name}: exceeded frame budget");
        audible |= samples.iter().any(|sample| sample.abs() > 0.01);
        if complete {
            assert!(
                audible && frames >= 43_200,
                "{name}: {frames} frames, audible={audible}"
            );
            return;
        }
    }
    panic!("{name}: exceeded decode step budget");
}

#[test]
fn an_output_held_by_another_app_is_named_and_the_next_try_opens_the_one_picked_since() {
    for (busy, reason) in [
        (true, UnavailableReason::OutputBusy),
        (false, UnavailableReason::OutputUnavailable),
    ] {
        let files = Fixtures::new();
        let song = files.write("busy.wav", &wav(RATE, RATE, |_| 1000));
        let mut engine = NativeEngine::new(resolver([(1, song)]), SinkFactory::Cpal);
        {
            let mut settings = engine.output_settings.as_ref().unwrap().lock().unwrap();
            settings.test_output = Some(Arc::new(|_, _| None));
            settings.test_output_busy = busy;
        }
        let window = |rev| {
            PlayerCommand::LoadWindow(PlayerWindow {
                rev: WindowRev(rev),
                current: Some(slot(1)),
                next: [None, None],
                playing: true,
                position_ms: 0,
            })
        };
        engine.apply(&window(1)).unwrap();
        let failed = PlayerReport::Failed {
            entry: slot(1).entry,
            reason,
        };
        let mut reports = Vec::new();
        wait(|| {
            reports.extend(engine.drain_reports());
            reports.contains(&failed)
        });
        // The listener picks another output and presses Retry: the song is loaded again and that output opens.
        let (send, opened) = channel();
        engine
            .output_settings
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .test_output = Some(Arc::new(move |request, controls| {
            let (stream, pipe, render) = output::LiveStream::fake(request.source_rate, controls);
            send.send(render).unwrap();
            Some((stream, pipe))
        }));
        engine.apply(&window(2)).unwrap();
        let _render = opened.recv_timeout(Duration::from_secs(5)).unwrap();
        wait(|| engine.controls.playing.load(Ordering::Acquire));
    }
}

#[test]
fn unavailable_output_is_reported_for_the_current_entry() {
    let files = Fixtures::new();
    let path = files.write("valid.wav", &wav(RATE, 1024, |_| 1000));
    let mut engine = NativeEngine::new(
        resolver([(1, path)]),
        SinkFactory::Null {
            rate: 0,
            channels: 2,
            clock: ManualClock::default(),
        },
    );
    engine
        .apply(&PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(1),
            current: Some(slot(1)),
            next: [None, None],
            playing: true,
            position_ms: 0,
        }))
        .unwrap();
    wait(|| {
        engine.drain_reports().contains(&PlayerReport::Failed {
            entry: slot(1).entry,
            reason: UnavailableReason::OutputUnavailable,
        })
    });
    assert!(!engine.controls.playing.load(Ordering::Acquire));
}

// ---- Equalizer and loudness normalization ----

use banana_core::sound::{EqPreset, LoudnessSource, Normalization, SoundSettings};

fn tone(hz: f64, amplitude: f64) -> impl Fn(u32) -> i16 {
    move |n| {
        (amplitude * 32_767.0 * (std::f64::consts::TAU * hz * f64::from(n) / f64::from(RATE)).sin())
            as i16
    }
}

fn peak(samples: &[f32]) -> f32 {
    samples
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

/// A WAV with an ID3v2.3 tag in front, the way tagged files reach the decoder.
fn tagged(frames: &[(&str, &str)], audio: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    for (key, value) in frames {
        let mut frame = vec![0_u8];
        frame.extend_from_slice(key.as_bytes());
        frame.push(0);
        frame.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"TXXX");
        body.extend_from_slice(&(frame.len() as u32).to_be_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(&frame);
    }
    let size = body.len() as u32;
    let mut bytes = b"ID3\x03\x00\x00".to_vec();
    bytes.extend_from_slice(&[
        (size >> 21) as u8 & 0x7f,
        (size >> 14) as u8 & 0x7f,
        (size >> 7) as u8 & 0x7f,
        size as u8 & 0x7f,
    ]);
    bytes.extend_from_slice(&body);
    bytes.extend_from_slice(audio);
    bytes
}

/// Plays the file for `ms` with the given choices and returns what the output received.
fn play(path: &Path, sound: Option<SoundSettings>, ms: u64) -> (Vec<f32>, Harness) {
    let mut harness = Harness::new([(1, path.to_owned())]);
    if let Some(sound) = sound {
        harness.engine.set_sound(&sound);
    }
    harness.load(1, slot(1), [None, None], true);
    harness.primed();
    harness.advance(ms);
    let captured = harness.clock.capture.lock().unwrap().0.clone();
    (captured, harness)
}

fn custom(band: usize, steps: i8) -> SoundSettings {
    let mut curve = [0; 10];
    curve[band] = steps;
    SoundSettings {
        eq_on: true,
        preset: EqPreset::Custom,
        custom: curve,
        normalization: Normalization::Off,
        ..SoundSettings::default()
    }
}

fn normalization(mode: Normalization) -> SoundSettings {
    SoundSettings {
        normalization: mode,
        ..SoundSettings::default()
    }
}

#[test]
fn flat_equalizer_and_normalization_off_leave_every_sample_exactly_as_decoded() {
    let files = Fixtures::new();
    let path = files.write("tone.wav", &wav(RATE, RATE, tone(440.0, 0.4)));
    let (plain, _plain) = play(&path, None, 200);
    let flat = SoundSettings {
        eq_on: true,
        preset: EqPreset::Flat,
        ..SoundSettings::default()
    };
    let (flat_on, _flat) = play(&path, Some(flat), 200);
    // A named preset that is switched off, and a custom curve that is switched off.
    let off = SoundSettings {
        eq_on: false,
        preset: EqPreset::BassBoost,
        ..SoundSettings::default()
    };
    let (switched_off, _off) = play(&path, Some(off), 200);
    assert!(plain.len() >= 9_600);
    assert_eq!(plain, flat_on);
    assert_eq!(plain, switched_off);
    assert!(peak(&plain) > 0.35, "the tone really played");
}

#[test]
fn a_cut_at_the_tone_band_lowers_it_and_a_band_far_away_leaves_it_alone() {
    let files = Fixtures::new();
    let path = files.write("tone.wav", &wav(RATE, RATE, tone(1_000.0, 0.4)));
    let (plain, _p) = play(&path, None, 400);
    // 1 kHz is band 5. A cut of 12 steps is 6 dB: half the level.
    let (cut, _c) = play(&path, Some(custom(5, -12)), 400);
    let ratio = peak(&cut[10_000..]) / peak(&plain[10_000..]);
    assert!((ratio - 0.5).abs() < 0.02, "{ratio}");
    // The 31 Hz band does nothing to a 1 kHz tone, up to the headroom of its own boost.
    let (far, _f) = play(&path, Some(custom(0, -12)), 400);
    let far_ratio = peak(&far[10_000..]) / peak(&plain[10_000..]);
    assert!((far_ratio - 1.0).abs() < 0.02, "{far_ratio}");
}

#[test]
fn a_boosted_band_is_lowered_by_its_headroom_so_the_chain_cannot_clip() {
    let files = Fixtures::new();
    let path = files.write("loud.wav", &wav(RATE, RATE, tone(1_000.0, 0.9)));
    let (boosted, _b) = play(&path, Some(custom(5, 24)), 400);
    // +12 dB at the band and -12 dB of headroom: the tone stays where it was.
    let level = peak(&boosted[10_000..]);
    assert!((level - 0.9).abs() < 0.03, "{level}");
    assert!(peak(&boosted) <= 0.98 + f32::EPSILON);
}

#[test]
fn changing_the_equalizer_while_playing_changes_the_next_samples() {
    let files = Fixtures::new();
    let path = files.write("tone.wav", &wav(RATE, 2 * RATE, tone(1_000.0, 0.4)));
    let (before, mut harness) = play(&path, None, 200);
    harness.engine.set_sound(&custom(5, -12));
    // Wait until the output thread has taken the change.
    harness.advance(100);
    harness.advance(200);
    let after = harness.clock.capture.lock().unwrap().0.clone();
    let late = &after[before.len() + 8_000..];
    assert!((peak(late) / peak(&before[2_000..]) - 0.5).abs() < 0.03);
}

#[test]
fn replaygain_track_tags_set_the_level_and_album_mode_falls_back_to_the_track_value() {
    let files = Fixtures::new();
    let audio = wav(RATE, RATE, tone(440.0, 0.5));
    let path = files.write(
        "tagged.wav",
        &tagged(
            &[
                ("REPLAYGAIN_TRACK_GAIN", "-6.00 dB"),
                ("REPLAYGAIN_TRACK_PEAK", "0.500000"),
            ],
            &audio,
        ),
    );
    let (off, off_harness) = play(&path, None, 300);
    assert!((peak(&off) - 0.5).abs() < 0.01, "off leaves the level");
    // The tags are found even while normalization is off, so the page can say so.
    wait(|| off_harness.engine.loudness().source == LoudnessSource::Tags);

    let (track, track_harness) = play(&path, Some(normalization(Normalization::Track)), 300);
    assert!(
        (peak(&track[2_000..]) - 0.5 * 0.501_187).abs() < 0.005,
        "{}",
        peak(&track)
    );
    let status = track_harness.engine.loudness();
    assert_eq!(status.source, LoudnessSource::Tags);
    assert!(status.album_fallback, "no album tag in the file");

    let (album, album_harness) = play(&path, Some(normalization(Normalization::Album)), 300);
    assert_eq!(
        track[2_000..],
        album[2_000..],
        "album mode uses the track value"
    );
    assert!(album_harness.engine.loudness().album_fallback);
}

#[test]
fn album_tags_are_used_in_album_mode_and_track_tags_in_track_mode() {
    let files = Fixtures::new();
    let audio = wav(RATE, RATE, tone(440.0, 0.5));
    let path = files.write(
        "album.wav",
        &tagged(
            &[
                ("REPLAYGAIN_TRACK_GAIN", "-6.00 dB"),
                ("REPLAYGAIN_TRACK_PEAK", "0.500000"),
                ("REPLAYGAIN_ALBUM_GAIN", "-3.00 dB"),
                ("REPLAYGAIN_ALBUM_PEAK", "0.800000"),
            ],
            &audio,
        ),
    );
    let (track, _t) = play(&path, Some(normalization(Normalization::Track)), 300);
    let (album, album_harness) = play(&path, Some(normalization(Normalization::Album)), 300);
    assert!((peak(&track[2_000..]) - 0.5 * 0.501_187).abs() < 0.005);
    assert!((peak(&album[2_000..]) - 0.5 * 0.707_946).abs() < 0.005);
    assert!(!album_harness.engine.loudness().album_fallback);
}

#[test]
fn a_boosting_gain_is_held_by_the_peak_tag_and_the_limiter_keeps_the_output_under_the_ceiling() {
    let files = Fixtures::new();
    let audio = wav(RATE, RATE, tone(440.0, 0.9));
    // +12 dB on a song that peaks at 0.9 can only grow by 1 / 0.9.
    let held = files.write(
        "held.wav",
        &tagged(
            &[
                ("REPLAYGAIN_TRACK_GAIN", "+12.00 dB"),
                ("REPLAYGAIN_TRACK_PEAK", "0.900000"),
            ],
            &audio,
        ),
    );
    let (out, _h) = play(&held, Some(normalization(Normalization::Track)), 300);
    assert!(peak(&out) <= 0.98 + f32::EPSILON, "{}", peak(&out));
    assert!(peak(&out) > 0.9, "the song did get louder");
    // A wrong peak tag cannot make the output clip either.
    let lying = files.write(
        "lying.wav",
        &tagged(
            &[
                ("REPLAYGAIN_TRACK_GAIN", "+12.00 dB"),
                ("REPLAYGAIN_TRACK_PEAK", "0.100000"),
            ],
            &audio,
        ),
    );
    let (out, _l) = play(&lying, Some(normalization(Normalization::Track)), 300);
    assert!(peak(&out) <= 0.98 + f32::EPSILON, "{}", peak(&out));
}

#[test]
fn an_itunes_sound_check_tag_is_read_when_there_is_no_replaygain() {
    let files = Fixtures::new();
    let audio = wav(RATE, RATE, tone(440.0, 0.5));
    let mut body = Vec::new();
    // A COMM frame: encoding, language, description "iTunNORM", then the value.
    let mut frame = vec![0_u8];
    frame.extend_from_slice(b"eng");
    frame.extend_from_slice(b"iTunNORM\0");
    // 2000 on both channels is a 3.01 dB cut for iTunes, and 5.01 dB against our reference.
    frame.extend_from_slice(b" 000007D0 000007D0 00000000 00000000 00000000 00000000 00000000 00000000 00000000 00000000");
    body.extend_from_slice(b"COMM");
    body.extend_from_slice(&(frame.len() as u32).to_be_bytes());
    body.extend_from_slice(&[0, 0]);
    body.extend_from_slice(&frame);
    let size = body.len() as u32;
    let mut bytes = b"ID3\x03\x00\x00".to_vec();
    bytes.extend_from_slice(&[
        (size >> 21) as u8 & 0x7f,
        (size >> 14) as u8 & 0x7f,
        (size >> 7) as u8 & 0x7f,
        size as u8 & 0x7f,
    ]);
    bytes.extend_from_slice(&body);
    bytes.extend_from_slice(&audio);
    let path = files.write("soundcheck.wav", &bytes);
    let (out, harness) = play(&path, Some(normalization(Normalization::Track)), 300);
    assert_eq!(harness.engine.loudness().source, LoudnessSource::SoundCheck);
    let expected = 0.5 * 10.0_f32.powf(-(3.0103 + 2.0) / 20.0);
    assert!(
        (peak(&out[2_000..]) - expected).abs() < 0.005,
        "{}",
        peak(&out)
    );
}

#[test]
fn a_file_with_no_tags_is_measured_and_brought_to_the_reference_level() {
    let files = Fixtures::new();
    // A 997 Hz tone at -30 dBFS on both channels measures -30 LUFS and is raised to -18.
    let amplitude = 10.0_f64.powf(-30.0 / 20.0);
    let path = files.write("quiet.wav", &wav(RATE, 4 * RATE, tone(997.0, amplitude)));
    // The song starts at its own level and eases up to the measured one over a second or two.
    let (out, harness) = play(&path, Some(normalization(Normalization::Track)), 3_200);
    wait(|| harness.engine.loudness().source == LoudnessSource::Measured);
    let expected = amplitude as f32 * 10.0_f32.powf(12.0 / 20.0);
    let tail = &out[out.len() - 2_000..];
    assert!(
        (peak(tail) - expected).abs() < expected * 0.04,
        "{}",
        peak(tail)
    );
    // Album mode has no album value for a measured file and says so.
    assert!(harness.engine.loudness().album_fallback);
}

#[test]
fn a_file_that_cannot_be_measured_plays_at_its_own_level_and_says_so() {
    let files = Fixtures::new();
    // Quieter than the -70 LUFS gate, so no block counts. It is longer than the output buffer,
    // so the later part of it is played once the measurement has come back empty.
    let path = files.write("hush.wav", &wav(RATE, 3 * RATE, tone(997.0, 0.0001)));
    let (out, harness) = play(&path, Some(normalization(Normalization::Track)), 2_000);
    wait(|| harness.engine.loudness().source == LoudnessSource::Unavailable);
    assert!((peak(&out) - 0.0001).abs() < 0.00005, "{}", peak(&out));
}

#[test]
fn a_file_too_short_to_measure_plays_at_its_own_level() {
    let files = Fixtures::new();
    // Under 400 ms there is no block to measure.
    let path = files.write("short.wav", &wav(RATE, RATE / 5, tone(997.0, 0.3)));
    let (out, _harness) = play(&path, Some(normalization(Normalization::Track)), 100);
    assert!((peak(&out) - 0.3).abs() < 0.01);
}

#[test]
fn an_untagged_file_is_not_measured_while_normalization_is_off() {
    let files = Fixtures::new();
    let path = files.write("quiet.wav", &wav(RATE, 2 * RATE, tone(997.0, 0.03)));
    let (out, harness) = play(&path, None, 300);
    assert!((peak(&out[2_000..]) - 0.03).abs() < 0.002);
    assert_eq!(harness.engine.loudness().source, LoudnessSource::Idle);
}

#[test]
fn the_engine_reports_that_it_shapes_sound() {
    let files = Fixtures::new();
    let path = files.write("tone.wav", &wav(RATE, RATE, tone(440.0, 0.4)));
    let harness = Harness::new([(1, path)]);
    assert!(harness.engine.shapes_sound());
}

#[test]
fn probing_source_rate_keeps_the_first_decoded_samples() {
    let fixture = Fixtures::new();
    let path = fixture.write("match.wav", &wav(44_100, 1024, |frame| frame as i16));
    let format = output::Format {
        rate: 44_100,
        channels: 2,
    };
    let mut probed = decode::Decoder::open(&path).unwrap();
    assert_eq!(probed.probe_rate().unwrap(), Some(44_100));
    assert_eq!(probed.probe_rate().unwrap(), Some(44_100));
    let mut plain = decode::Decoder::open(&path).unwrap();
    let (mut actual, mut expected) = (Vec::new(), Vec::new());
    assert_eq!(
        probed.read(format, &mut actual),
        plain.read(format, &mut expected)
    );
    assert!(!actual.is_empty());
    assert_eq!(actual, expected);
}

#[test]
fn untagged_songs_follow_each_other_without_a_gap_while_they_are_being_measured() {
    let files = Fixtures::new();
    let first = files.write("one.wav", &wav(RATE, RATE, tone(440.0, 0.3)));
    let second = files.write("two.wav", &wav(RATE, RATE, tone(660.0, 0.3)));
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness
        .engine
        .set_sound(&normalization(Normalization::Track));
    harness.load(1, slot(1), [Some(slot(2)), None], true);
    harness.primed();
    harness.advance(1_900);
    let out = harness.clock.capture.lock().unwrap().0.clone();
    assert!(out.len() >= 18 * RATE as usize / 10);
    let mut quiet = 0;
    let mut longest = 0;
    for sample in &out {
        quiet = if sample.abs() < 1e-6 { quiet + 1 } else { 0 };
        longest = longest.max(quiet);
    }
    // A tone only touches zero for a sample or two. A wait for the measurement would be thousands.
    assert!(longest < 20, "{longest} quiet samples in a row");
    assert!(
        peak(&out[out.len() - 2_000..]) > 0.1,
        "the second song plays on"
    );
}

#[test]
fn the_playhead_is_where_the_song_was_heard_and_stops_with_a_pause() {
    let files = Fixtures::new();
    let song = files.write("playhead.wav", &wav(RATE, RATE * 3, |_| 1000));
    let mut engine = NativeEngine::new(resolver([(1, song)]), SinkFactory::Cpal);
    let (send, opened) = channel();
    engine
        .output_settings
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .test_output = Some(Arc::new(move |request, controls| {
        let (stream, pipe, render) = output::LiveStream::fake(request.source_rate, controls);
        send.send(render).unwrap();
        Some((stream, pipe))
    }));
    assert_eq!(engine.playhead(), None);
    engine
        .apply(&PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(1),
            current: Some(slot(1)),
            next: [None, None],
            playing: true,
            position_ms: 0,
        }))
        .unwrap();
    let mut render = opened.recv_timeout(Duration::from_secs(1)).unwrap();
    wait(|| engine.controls.playing.load(Ordering::Acquire));
    let before = Instant::now();
    let mut block = vec![0.0_f32; RATE as usize / 4];
    render.write(&mut block, Duration::ZERO);
    wait(|| {
        engine
            .playhead()
            .is_some_and(|head| head.position_ms == 250)
    });
    let head = engine.playhead().unwrap();
    assert_eq!(head.entry, slot(1).entry);
    assert!(head.playing);
    assert!(head.at >= before && head.at <= Instant::now());

    engine.apply(&PlayerCommand::Pause).unwrap();
    wait(|| engine.playhead().is_some_and(|head| !head.playing));
    assert_eq!(engine.playhead().unwrap().position_ms, 250);
}

#[test]
fn selecting_an_output_while_playing_moves_the_current_song() {
    let files = Fixtures::new();
    let song = files.write(
        "switch.wav",
        &wav(
            RATE,
            RATE * 3,
            |frame| {
                if frame < RATE / 4 { 1000 } else { 2000 }
            },
        ),
    );
    let next = files.write("next.wav", &wav(RATE, RATE, |_| 3000));
    let mut engine = NativeEngine::new(resolver([(1, song), (2, next)]), SinkFactory::Cpal);
    let (send, opened) = channel();
    let (opening, opening_rx) = channel();
    let (release, released) = channel();
    let released = std::sync::Mutex::new(released);
    engine
        .output_settings
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .test_output = Some(Arc::new(move |request, controls| {
        let (device, rate) = (request.device.as_deref(), request.source_rate);
        if device == Some("unavailable") {
            return None;
        }
        if device == Some("slow") {
            opening.send(()).unwrap();
            released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        let (stream, pipe, render) = output::LiveStream::fake(rate, controls);
        send.send((device.map(str::to_owned), render)).unwrap();
        Some((stream, pipe))
    }));
    engine
        .apply(&PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(1),
            current: Some(slot(1)),
            next: [Some(slot(2)), None],
            playing: true,
            position_ms: 0,
        }))
        .unwrap();
    let (device, mut old) = opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(device, None);
    wait(|| engine.controls.playing.load(Ordering::Acquire));
    let mut block = vec![0.0_f32; RATE as usize / 4];
    old.write(&mut block, Duration::ZERO);
    wait(|| {
        engine.drain_reports().contains(&PlayerReport::Position {
            entry: slot(1).entry,
            position_ms: 250,
        })
    });

    let generation = engine.controls.generation.load(Ordering::Acquire);
    engine.select_output_device(Some("headphones".into()));
    let (device, mut new) = opened
        .recv_timeout(Duration::from_secs(1))
        .expect("live device switch");
    assert_eq!(device.as_deref(), Some("headphones"));
    wait(|| {
        engine.controls.generation.load(Ordering::Acquire) > generation
            && engine.controls.playing.load(Ordering::Acquire)
    });
    let mut sample = [0.0_f32];
    new.write(&mut sample, Duration::ZERO);
    assert_eq!(sample, [2000.0 / 32768.0]);
    wait(|| engine.native_output().unwrap().path.is_some());
    assert!(
        !engine
            .drain_reports()
            .iter()
            .any(|report| matches!(report, PlayerReport::Started { .. }))
    );

    let generation = engine.controls.generation.load(Ordering::Acquire);
    engine.select_output_device(Some("unavailable".into()));
    wait(|| engine.native_output().unwrap().switch_failed);
    assert_eq!(
        engine.controls.generation.load(Ordering::Acquire),
        generation
    );
    new.write(&mut sample, Duration::ZERO);
    assert_eq!(sample, [2000.0 / 32768.0]);

    engine.select_output_device(Some("slow".into()));
    opening_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    new.write(&mut sample, Duration::ZERO);
    assert_eq!(sample, [2000.0 / 32768.0]);
    engine.select_output_device(Some("last".into()));
    release.send(()).unwrap();
    let (device, _) = opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(device.as_deref(), Some("slow"));
    let (device, mut last) = opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(device.as_deref(), Some("last"));
    wait(|| engine.controls.generation.load(Ordering::Acquire) > generation);
    assert_eq!(
        engine.controls.generation.load(Ordering::Acquire),
        generation + 1
    );

    engine.apply(&PlayerCommand::Pause).unwrap();
    wait(|| {
        engine
            .drain_reports()
            .iter()
            .any(|r| matches!(r, PlayerReport::Paused { .. }))
    });
    engine.select_output_device(Some("slow".into()));
    assert!(matches!(
        opening_rx.recv_timeout(Duration::from_millis(50)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    assert!(!engine.controls.playing.load(Ordering::Acquire));
    engine.apply(&PlayerCommand::Play).unwrap();
    opening_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    wait(|| engine.controls.playing.load(Ordering::Acquire));
    last.write(&mut sample, Duration::ZERO);
    assert_eq!(sample, [2000.0 / 32768.0]);

    let generation = engine.controls.generation.load(Ordering::Acquire);
    engine.select_output_device(None);
    let (device, mut system) = opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(device, None);
    // Opening the fake stream can finish before the worker commits the switch.
    wait(|| {
        engine.controls.generation.load(Ordering::Acquire) > generation
            && engine.controls.playing.load(Ordering::Acquire)
    });
    system.write(&mut sample, Duration::ZERO);
    assert_eq!(sample, [2000.0 / 32768.0]);
    assert!(!engine.native_output().unwrap().switch_failed);

    // Feed the fake sink through the boundary. The next track still uses the same stream.
    let mut reports = Vec::new();
    wait(|| {
        system.write(&mut block[..480], Duration::ZERO);
        reports.extend(engine.drain_reports());
        reports.contains(&PlayerReport::Started {
            entry: slot(2).entry,
        })
    });
    assert!(reports.contains(&PlayerReport::Ended {
        entry: slot(1).entry
    }));
    assert!(!reports.contains(&PlayerReport::Started {
        entry: slot(1).entry
    }));
    assert!(opened.try_recv().is_err());
    release.send(()).unwrap();
    let (device, _) = opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(device.as_deref(), Some("slow"));
}

// ---- Crossfade ------------------------------------------------------------

fn timed(entry: u64, ms: u32) -> WindowSlot {
    let mut slot = slot(entry);
    slot.track.duration_ms = Some(ms);
    slot
}

fn crossfade(secs: u8) -> SoundSettings {
    SoundSettings {
        crossfade: true,
        crossfade_secs: secs,
        ..SoundSettings::default()
    }
}

/// Two songs of three seconds, one level and then another, so the output shows exactly where each one plays.
fn two_levels(files: &Fixtures) -> (PathBuf, PathBuf) {
    (
        files.write("loud.wav", &wav(RATE, RATE * 3, |_| 16_384)),
        files.write("soft.wav", &wav(RATE, RATE * 3, |_| 8_192)),
    )
}

fn count(reports: &[PlayerReport], wanted: &PlayerReport) -> usize {
    reports.iter().filter(|report| *report == wanted).count()
}

#[test]
fn crossfade_overlaps_the_end_of_one_song_with_the_start_of_the_next() {
    let files = Fixtures::new();
    let (first, second) = two_levels(&files);
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&crossfade(1));
    harness.load(1, timed(1, 3_000), [Some(timed(2, 3_000)), None], true);
    harness.primed();
    harness.advance(1_900);
    let started = PlayerReport::Started {
        entry: slot(2).entry,
    };
    assert_eq!(
        count(&harness.reports, &started),
        0,
        "the fade has not begun"
    );
    harness.advance(300);
    harness.until(|reports| reports.contains(&started));
    harness.advance(3_000);
    let out = harness.clock.capture.lock().unwrap().0.clone();

    // The first song plays alone at its own level until the last second.
    let begins = out.iter().position(|s| (s - 0.5).abs() > 1e-4).unwrap();
    assert!(
        (95_500..=96_600).contains(&begins),
        "the fade begins at {begins}"
    );
    assert!(out[..begins].iter().all(|s| (s - 0.5).abs() <= 1e-4));
    // The fade ends on the next song alone, which plays to its end: 3 + 3 - 1 seconds in all.
    let ends = out[..150_000]
        .iter()
        .rposition(|s| (s - 0.25).abs() > 1e-3)
        .unwrap()
        + 1;
    assert!(
        (143_000..=144_100).contains(&ends),
        "the fade ends at {ends}"
    );
    // The next song starts where the fade does and plays its full three seconds.
    let last = out.iter().rposition(|s| s.abs() > 1e-3).unwrap();
    assert!(
        (143_900..=144_000).contains(&(last + 1 - begins)),
        "the next song plays whole"
    );
    assert!(
        out[ends..last - 600]
            .iter()
            .all(|s| (s - 0.25).abs() <= 1e-3)
    );
    assert!(
        out[last + 1..].iter().all(|s| s.abs() < 1e-6),
        "and then it is silent"
    );
    // Equal power: the mix is the first song times cos plus the next times sin, with no dip and no step.
    let middle = (begins + ends) / 2;
    assert!(
        (out[middle] - 0.5303).abs() < 0.01,
        "middle {}",
        out[middle]
    );
    assert!(out[begins..ends].iter().all(|s| (0.24..=0.56).contains(s)));
    let step = out[begins - 1..=ends]
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(step < 0.001, "the largest step between samples is {step}");

    // Each song is announced once and the first one ends where the next one begins.
    harness.advance(100);
    let ended_first = PlayerReport::Ended {
        entry: slot(1).entry,
    };
    let ended_second = PlayerReport::Ended {
        entry: slot(2).entry,
    };
    assert_eq!(count(&harness.reports, &started), 1);
    assert_eq!(count(&harness.reports, &ended_first), 1);
    assert_eq!(count(&harness.reports, &ended_second), 1);
    let at = |wanted: &PlayerReport| harness.reports.iter().position(|r| r == wanted).unwrap();
    assert!(at(&ended_first) < at(&started));
    assert!(at(&started) < at(&ended_second));
    assert!(
        !harness
            .reports
            .iter()
            .any(|r| matches!(r, PlayerReport::Failed { .. }))
    );
}

fn fades(reports: &[PlayerReport]) -> Vec<(u64, u32)> {
    reports
        .iter()
        .filter_map(|report| match report {
            PlayerReport::Crossfade { entry, duration_ms } => Some((entry.get(), *duration_ms)),
            _ => None,
        })
        .collect()
}

/// The page fades the covers with the sound, so it hears when a mix starts, how long it is and when it is over.
#[test]
fn a_crossfade_is_announced_as_it_is_heard_and_once_more_when_it_is_over() {
    // The second pair: a next song that really has 0.4 s, whatever its stored length says. The mix ends with it.
    for (next_ms, stored_ms, ended_after_ms) in [(3_000, 3_000, 1_000), (400, 3_000, 400)] {
        let files = Fixtures::new();
        let first = files.write("a.wav", &wav(RATE, RATE * 3, |_| 16_384));
        let second = files.write("b.wav", &wav(RATE, RATE * next_ms / 1000, |_| 8_192));
        let mut harness = Harness::new([(1, first), (2, second)]);
        harness.engine.set_sound(&crossfade(1));
        harness.load(1, timed(1, 3_000), [Some(timed(2, stored_ms)), None], true);
        harness.primed();
        harness.advance(1_900);
        assert_eq!(fades(&harness.reports), [], "queued, but not heard yet");
        harness.advance(200);
        harness.until(|reports| {
            reports.contains(&PlayerReport::Started {
                entry: slot(2).entry,
            })
        });
        let announced = fades(&harness.reports);
        assert_eq!(announced.len(), 1);
        assert_eq!(announced[0].0, 2);
        // An early end that is already known is said at once; otherwise the length is the one chosen.
        let ms = announced[0].1;
        assert!(ms == 1_000 || (next_ms == 400 && (400..=410).contains(&ms)));
        let at = |wanted: &PlayerReport| harness.reports.iter().position(|r| r == wanted);
        assert!(
            at(&PlayerReport::Crossfade {
                entry: slot(2).entry,
                duration_ms: ms
            }) < at(&PlayerReport::Started {
                entry: slot(2).entry
            }),
            "the song that starts is already known to fade in"
        );
        harness.advance(ended_after_ms - 200);
        assert_eq!(fades(&harness.reports).len(), 1, "still fading");
        harness.advance(200);
        harness.until(|reports| fades(reports).len() == 2);
        assert_eq!(fades(&harness.reports), [(2, ms), (2, 0)]);
    }
}

#[test]
fn a_seek_another_song_or_crossfade_off_ends_the_announced_fade() {
    for end in ["seek", "song", "off", "pause"] {
        let files = Fixtures::new();
        let (first, second) = two_levels(&files);
        let mut harness = Harness::new([(1, first.clone()), (2, second), (3, first)]);
        harness.engine.set_sound(&crossfade(1));
        harness.load(1, timed(1, 3_000), [Some(timed(2, 3_000)), None], true);
        harness.primed();
        harness.advance(2_200);
        harness.until(|reports| fades(reports).len() == 1);
        match end {
            "seek" => harness.send(PlayerCommand::Seek { position_ms: 1_500 }),
            "song" => harness.load(2, timed(3, 3_000), [None, None], true),
            "off" => harness.engine.set_sound(&SoundSettings::default()),
            _ => {
                harness.send(PlayerCommand::Pause);
                harness.until(|reports| {
                    reports
                        .iter()
                        .any(|r| matches!(r, PlayerReport::Paused { .. }))
                });
                assert_eq!(fades(&harness.reports).len(), 1, "a pause holds it");
                continue;
            }
        }
        harness.until(|reports| fades(reports).len() == 2);
        assert_eq!(fades(&harness.reports), [(2, 1_000), (2, 0)], "{end}");
    }
}

#[test]
fn with_crossfade_off_or_no_known_length_the_songs_still_follow_each_other_without_a_gap() {
    for (sound, first, second, label) in [
        (
            SoundSettings::default(),
            timed(1, 3_000),
            timed(2, 3_000),
            "off",
        ),
        (crossfade(1), slot(1), slot(2), "no length known"),
    ] {
        let files = Fixtures::new();
        let (loud, soft) = two_levels(&files);
        let mut harness = Harness::new([(1, loud), (2, soft)]);
        harness.engine.set_sound(&sound);
        harness.load(1, first, [Some(second), None], true);
        harness.primed();
        harness.advance(6_100);
        let out = harness.clock.capture.lock().unwrap().0.clone();
        let boundary = out.iter().position(|s| (s - 0.25).abs() < 1e-4).unwrap();
        assert!(
            (143_500..=144_500).contains(&boundary),
            "{label}: boundary {boundary}"
        );
        assert!(
            out[..boundary].iter().all(|s| (s - 0.5).abs() <= 1e-4),
            "{label}"
        );
        assert!(
            out[boundary..288_000 - 500]
                .iter()
                .all(|s| (s - 0.25).abs() <= 1e-4),
            "{label}: no mixing, no gap"
        );
    }
}

#[test]
fn a_crossfade_longer_than_half_a_song_is_cut_to_half_of_it() {
    let files = Fixtures::new();
    let first = files.write("a.wav", &wav(RATE, RATE, |_| 16_384));
    let second = files.write("b.wav", &wav(RATE, RATE, |_| 8_192));
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&crossfade(12));
    harness.load(1, timed(1, 1_000), [Some(timed(2, 1_000)), None], true);
    harness.primed();
    harness.advance(2_100);
    let out = harness.clock.capture.lock().unwrap().0.clone();
    let begins = out.iter().position(|s| (s - 0.5).abs() > 1e-4).unwrap();
    // Half a one second song is half a second: the fade starts at 0.5 s and the whole thing lasts 1.5 s.
    assert!((23_500..=25_000).contains(&begins), "begins at {begins}");
    let last = out.iter().rposition(|s| s.abs() > 1e-3).unwrap();
    assert!((71_000..=72_100).contains(&last), "ends at {last}");
}

#[test]
fn seeking_inside_a_crossfade_keeps_playing_the_next_song_from_there() {
    let files = Fixtures::new();
    let (first, second) = two_levels(&files);
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&crossfade(2));
    harness.load(1, timed(1, 3_000), [Some(timed(2, 3_000)), None], true);
    harness.primed();
    harness.advance(2_500);
    harness.until(|reports| {
        reports.contains(&PlayerReport::Started {
            entry: slot(2).entry,
        })
    });
    harness.send(PlayerCommand::Seek { position_ms: 1_000 });
    harness.advance(1_500);
    let out = harness.clock.capture.lock().unwrap().0.clone();
    assert!(
        out[out.len() - 2_000..]
            .iter()
            .all(|s| (s - 0.25).abs() <= 1e-4),
        "the next song plays alone after the seek"
    );
    assert!(
        !harness
            .reports
            .iter()
            .any(|r| matches!(r, PlayerReport::Failed { .. }))
    );
}

#[test]
fn the_engine_takes_the_crossfade_length_from_the_sound_choices() {
    let files = Fixtures::new();
    let (first, _) = two_levels(&files);
    let harness = Harness::new([(1, first)]);
    let mut engine = harness.engine;
    assert_eq!(engine.controls.sound.crossfade_ms(), 0, "off until chosen");
    engine.set_sound(&crossfade(7));
    assert_eq!(engine.controls.sound.crossfade_ms(), 7_000);
    engine.set_sound(&SoundSettings {
        crossfade: false,
        ..crossfade(7)
    });
    assert_eq!(engine.controls.sound.crossfade_ms(), 0);
}

#[test]
fn the_host_confirming_the_next_song_in_the_middle_of_a_crossfade_does_not_cut_it() {
    let files = Fixtures::new();
    let (first, second) = two_levels(&files);
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&crossfade(2));
    harness.load(1, timed(1, 3_000), [Some(timed(2, 3_000)), None], true);
    harness.primed();
    harness.advance(2_100);
    harness.until(|reports| {
        reports.contains(&PlayerReport::Started {
            entry: slot(2).entry,
        })
    });
    // The host answers the start of the next song with a window whose current song is that one.
    harness.load(2, timed(2, 3_000), [None, None], true);
    harness.until(|reports| {
        reports.contains(&PlayerReport::Accepted {
            rev: WindowRev(2),
            entry: slot(2).entry,
        })
    });
    harness.advance(5_000);
    let out = harness.clock.capture.lock().unwrap().0.clone();
    let begins = out.iter().position(|s| (s - 0.5).abs() > 1e-4).unwrap();
    let last = out.iter().rposition(|s| s.abs() > 1e-3).unwrap();
    let low = out[begins..last].iter().position(|s| *s <= 0.24);
    assert!(
        low.is_none(),
        "no gap, no restart: the output is at {} {} frames into the fade",
        out[begins + low.unwrap_or(0)],
        low.unwrap_or(0)
    );
    assert!((143_900..=144_000).contains(&(last + 1 - begins)));
    let step = out[begins..last]
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(step < 0.001, "no click: {step}");
    let started = PlayerReport::Started {
        entry: slot(2).entry,
    };
    assert_eq!(count(&harness.reports, &started), 1, "no second start");
}

#[test]
fn crossfade_and_loudness_normalization_work_together_without_a_gap() {
    let files = Fixtures::new();
    let first = files.write("one.wav", &wav(RATE, RATE * 2, tone(440.0, 0.3)));
    let second = files.write("two.wav", &wav(RATE, RATE * 2, tone(660.0, 0.3)));
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&SoundSettings {
        normalization: Normalization::Track,
        ..crossfade(1)
    });
    harness.load(1, timed(1, 2_000), [Some(timed(2, 2_000)), None], true);
    harness.primed();
    harness.advance(3_100);
    let out = harness.clock.capture.lock().unwrap().0.clone();
    let last = out.iter().rposition(|s| s.abs() > 1e-3).unwrap();
    assert!(
        (3 * RATE as usize - 1_000..=3 * RATE as usize + 600).contains(&last),
        "two songs of two seconds with a one second fade last three: {last}"
    );
    let (mut quiet, mut longest) = (0, 0);
    for sample in &out[..last] {
        quiet = if sample.abs() < 1e-6 { quiet + 1 } else { 0 };
        longest = longest.max(quiet);
    }
    assert!(longest < 20, "{longest} quiet samples in a row");
    assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
}

/// A mono PCM WAV of `bits` (16 or 24) per sample.
fn pcm_wav(rate: u32, bits: u16, samples: &[i32]) -> Vec<u8> {
    let width = u32::from(bits / 8);
    let size = samples.len() as u32 * width;
    let mut bytes = Vec::with_capacity((44 + size) as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + size).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * width).to_le_bytes());
    bytes.extend_from_slice(&(width as u16).to_le_bytes());
    bytes.extend_from_slice(&bits.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&size.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes()[..width as usize]);
    }
    bytes
}

/// The whole local path at the file's own rate, from the file on disk to the bytes an exclusive-mode device receives:
/// every sample of a 16-bit and of a 24-bit file arrives unchanged.
#[test]
fn a_16_and_a_24_bit_file_reach_an_exclusive_stream_bit_for_bit() {
    use crate::output::{ExclusiveRender, Format, Frame};
    use crate::pcm::PcmKind;

    let files = Fixtures::new();
    for (bits, kind, scale) in [
        (16_u16, PcmKind::I16, 32_768_i32),
        (24, PcmKind::I24In32, 8_388_608),
    ] {
        let samples: Vec<i32> = (0..3_000_i64)
            .map(|n| ((n * 104_729) % (2 * i64::from(scale)) - i64::from(scale)) as i32)
            .chain([-scale, scale - 1, 0, 1, -1])
            .collect();
        let path = files.write(&format!("{bits}.wav"), &pcm_wav(44_100, bits, &samples));
        let mut decoder = crate::decode::Decoder::open(&path).unwrap();
        assert_eq!(decoder.bits(), Some(bits));
        let format = Format {
            rate: 44_100,
            channels: 1,
        };
        let mut decoded = Vec::new();
        let mut block = Vec::new();
        loop {
            let done = decoder.read(format, &mut block).unwrap();
            decoded.extend_from_slice(&block);
            if done {
                break;
            }
        }
        assert_eq!(decoded.len(), samples.len());

        let controls = Arc::new(output::Controls::default());
        controls.playing.store(true, Ordering::Release);
        let (_stream, mut pipe, render) = output::LiveStream::fake(44_100, &controls);
        // The worker's own per-file decision.
        let exact16 = decoder.exact_16_bit(format);
        assert_eq!(exact16, bits == 16);
        for (index, sample) in decoded.iter().enumerate() {
            assert!(
                pipe.ring
                    .push(
                        Frame::new(0, index as u64 + 1, &[*sample], loudness::Norm::UNITY)
                            .exact16(exact16)
                    )
                    .is_ok()
            );
        }
        let mut fill = ExclusiveRender::new(render, kind);
        let mut bytes = vec![0_u8; samples.len() * kind.bytes()];
        fill.fill(&mut bytes, Duration::from_millis(5));
        let received: Vec<i32> = bytes
            .chunks_exact(kind.bytes())
            .map(|b| match kind {
                PcmKind::I16 => i32::from(i16::from_le_bytes([b[0], b[1]])),
                _ => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) >> 8,
            })
            .collect();
        assert_eq!(received, samples, "{bits}-bit file");
    }
}

struct FakeOutputs {
    opened: std::sync::mpsc::Receiver<(output::OutputRequest, output::Render)>,
    alive: Arc<AtomicUsize>,
    overlap: Arc<std::sync::atomic::AtomicBool>,
}

/// Fake devices: each stream runs at `stream_rate` (the file's own when None) and is counted while it lives. An
/// exclusive request opens an exclusive stream, or a shared one refused for `refuse`. Opening an exclusive stream while
/// another one still lives is recorded as an overlap: a real device would refuse it.
fn fake_outputs(
    engine: &NativeEngine,
    stream_rate: Option<u32>,
    refuse: Option<banana_playback::ExclusiveRefusal>,
) -> FakeOutputs {
    let (send, opened) = channel();
    let alive = Arc::new(AtomicUsize::new(0));
    let overlap = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (counter, overlaps) = (alive.clone(), overlap.clone());
    engine
        .output_settings
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .test_output = Some(Arc::new(move |request, controls| {
        if request.choice.exclusive && counter.load(Ordering::Acquire) > 0 {
            overlaps.store(true, Ordering::Release);
        }
        let rate = stream_rate.unwrap_or(request.source_rate);
        let (stream, pipe, render) = output::LiveStream::fake(rate, controls);
        let mut stream = stream.tracked(&counter);
        if request.choice.exclusive {
            match refuse {
                Some(refusal) => stream.refused = Some(refusal),
                None => {
                    stream.exclusive = Some(output::ExclusiveSamples {
                        bits: 24,
                        float: false,
                    })
                }
            }
        }
        send.send((request.clone(), render)).unwrap();
        Some((stream, pipe))
    }));
    FakeOutputs {
        opened,
        alive,
        overlap,
    }
}

fn exclusive_quality() -> OutputQuality {
    OutputQuality {
        exclusive: true,
        ..OutputQuality::default()
    }
}

fn play_window(engine: &mut NativeEngine, entries: &[u64]) {
    engine
        .apply(&PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(1),
            current: Some(slot(entries[0])),
            next: [entries.get(1).map(|&e| slot(e)), None],
            playing: true,
            position_ms: 0,
        }))
        .unwrap();
}

#[test]
fn exclusive_mode_switches_live_at_the_same_second_and_never_beside_another_stream() {
    let files = Fixtures::new();
    let song = files.write(
        "song.wav",
        &wav(
            RATE,
            RATE * 3,
            |frame| if frame < RATE / 4 { 1000 } else { 2000 },
        ),
    );
    let mut engine = NativeEngine::new(resolver([(1, song)]), SinkFactory::Cpal);
    let fake = fake_outputs(&engine, None, None);
    play_window(&mut engine, &[1]);
    let (request, mut shared) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(!request.choice.exclusive);
    wait(|| engine.controls.playing.load(Ordering::Acquire));
    let mut block = vec![0.0_f32; RATE as usize / 4];
    shared.write(&mut block, Duration::ZERO);
    wait(|| {
        engine.drain_reports().contains(&PlayerReport::Position {
            entry: slot(1).entry,
            position_ms: 250,
        })
    });

    // Turning exclusive mode on closes the shared stream first, then opens the device for itself at the same second.
    let generation = engine.controls.generation.load(Ordering::Acquire);
    engine.set_output_quality(exclusive_quality());
    let (request, mut exclusive) = fake
        .opened
        .recv_timeout(Duration::from_secs(1))
        .expect("exclusive stream");
    assert!(request.choice.exclusive);
    assert_eq!(
        request.source_bits,
        Some(16),
        "the file's own depth is asked for"
    );
    assert!(
        !fake.overlap.load(Ordering::Acquire),
        "the shared stream was still open"
    );
    assert_eq!(fake.alive.load(Ordering::Acquire), 1);
    wait(|| {
        engine.controls.generation.load(Ordering::Acquire) > generation
            && engine.controls.playing.load(Ordering::Acquire)
    });
    let mut sample = [0.0_f32];
    exclusive.write(&mut sample, Duration::ZERO);
    assert_eq!(
        sample,
        [2000.0 / 32768.0],
        "playback goes on from the same second"
    );
    wait(|| engine.native_output().unwrap().path.is_some());
    let path = engine.native_output().unwrap().path.unwrap();
    assert_eq!(path.mode, banana_playback::OutputMode::Exclusive);
    assert_eq!((path.source_bits, path.stream_bits), (Some(16), Some(24)));
    assert_eq!((path.source_channels, path.stream_channels), (Some(1), 1));
    assert_eq!(path.exclusive_refused, None);

    // Pausing gives the device back; nothing is opened while paused; Play takes it again.
    engine.apply(&PlayerCommand::Pause).unwrap();
    wait(|| fake.alive.load(Ordering::Acquire) == 0);
    assert!(fake.opened.recv_timeout(Duration::from_millis(50)).is_err());
    engine.apply(&PlayerCommand::Play).unwrap();
    let (request, mut resumed) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(request.choice.exclusive);
    assert!(!fake.overlap.load(Ordering::Acquire));
    wait(|| engine.controls.playing.load(Ordering::Acquire));
    resumed.write(&mut sample, Duration::ZERO);
    assert_eq!(
        sample,
        [2000.0 / 32768.0],
        "resume continues where it paused"
    );

    // Back to shared mode, again by closing the exclusive stream first.
    engine.set_output_quality(OutputQuality::default());
    let (request, _) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(!request.choice.exclusive);
    wait(|| fake.alive.load(Ordering::Acquire) == 1);
    let reports = engine.drain_reports();
    assert!(
        !reports.iter().any(|r| matches!(
            r,
            PlayerReport::Started { .. } | PlayerReport::Failed { .. }
        )),
        "{reports:?}"
    );
}

fn paused_window(rev: u64, entry: u64, position_ms: u32) -> PlayerCommand {
    PlayerCommand::LoadWindow(PlayerWindow {
        rev: WindowRev(rev),
        current: Some(slot(entry)),
        next: [None, None],
        playing: false,
        position_ms,
    })
}

/// Exclusive mode holds the device only while a song plays. A queue that comes back paused at start-up opens nothing,
/// and when the host stops playback without a Pause (the end of the queue loads the last song again, paused) the
/// device goes back too, so other apps are not left silent.
#[test]
fn an_exclusive_device_is_held_only_while_a_song_plays() {
    let files = Fixtures::new();
    let song = files.write("song.wav", &wav(RATE, RATE * 2, |_| 1500));
    let mut engine = NativeEngine::new(resolver([(1, song)]), SinkFactory::Cpal);
    let fake = fake_outputs(&engine, None, None);
    engine.set_output_quality(exclusive_quality());

    // A restored queue, paused half a second in: nothing is opened.
    engine.apply(&paused_window(1, 1, 500)).unwrap();
    assert!(
        fake.opened
            .recv_timeout(Duration::from_millis(200))
            .is_err(),
        "a paused queue takes no device"
    );
    assert_eq!(fake.alive.load(Ordering::Acquire), 0);

    // Play takes the device for itself and goes on from that second.
    engine.apply(&PlayerCommand::Play).unwrap();
    let (request, mut exclusive) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(request.choice.exclusive);
    wait(|| engine.controls.playing.load(Ordering::Acquire));
    let mut sample = [0.0_f32];
    exclusive.write(&mut sample, Duration::ZERO);
    assert_eq!(sample, [1500.0 / 32768.0]);

    // Playback stops with the same song loaded again, paused, and no Pause: the device goes back.
    engine.apply(&paused_window(2, 1, 1_000)).unwrap();
    wait(|| fake.alive.load(Ordering::Acquire) == 0);
    assert!(
        fake.opened
            .recv_timeout(Duration::from_millis(100))
            .is_err(),
        "nothing is opened while it waits"
    );

    // Play takes it again.
    engine.apply(&PlayerCommand::Play).unwrap();
    let (request, _) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(request.choice.exclusive);
    assert!(!fake.overlap.load(Ordering::Acquire));
}

#[test]
fn a_refused_exclusive_request_plays_shared_and_says_why() {
    let files = Fixtures::new();
    let song = files.write("song.wav", &wav(RATE, RATE, |_| 1500));
    let mut engine = NativeEngine::new(resolver([(1, song)]), SinkFactory::Cpal);
    let fake = fake_outputs(
        &engine,
        None,
        Some(banana_playback::ExclusiveRefusal::InUse),
    );
    engine.set_output_quality(exclusive_quality());
    play_window(&mut engine, &[1]);
    let (_, mut render) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    wait(|| engine.controls.playing.load(Ordering::Acquire));
    let mut sample = [0.0_f32];
    render.write(&mut sample, Duration::ZERO);
    assert_eq!(
        sample,
        [1500.0 / 32768.0],
        "playback goes on in shared mode"
    );
    wait(|| engine.native_output().unwrap().path.is_some());
    let path = engine.native_output().unwrap().path.unwrap();
    assert_eq!(path.mode, banana_playback::OutputMode::Shared);
    assert_eq!(
        path.stream_bits, None,
        "Windows does not report what a shared stream sends"
    );
    assert_eq!(
        path.exclusive_refused,
        Some(banana_playback::ExclusiveRefusal::InUse)
    );
    // The refusal is not retried in a loop: the request stands as made.
    assert!(
        fake.opened
            .recv_timeout(Duration::from_millis(100))
            .is_err()
    );
}

#[test]
fn a_new_resampler_quality_restarts_only_a_song_that_is_being_converted() {
    let files = Fixtures::new();
    let song = files.write(
        "song.wav",
        &wav(44_100, 44_100 * 3, |frame| {
            if frame < 44_100 / 4 { 1000 } else { 2000 }
        }),
    );
    // The device runs at 48 kHz, so the 44.1 kHz file is converted.
    let mut engine = NativeEngine::new(resolver([(1, song.clone())]), SinkFactory::Cpal);
    let fake = fake_outputs(&engine, Some(RATE), None);
    play_window(&mut engine, &[1]);
    let (_, mut render) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    wait(|| engine.controls.playing.load(Ordering::Acquire));
    let mut block = vec![0.0_f32; RATE as usize / 2];
    render.write(&mut block, Duration::ZERO);
    wait(|| engine.native_output().unwrap().path.is_some());
    let generation = engine.controls.generation.load(Ordering::Acquire);
    engine.set_output_quality(OutputQuality {
        resampler: banana_core::sound::ResamplerQuality::Best,
        ..OutputQuality::default()
    });
    wait(|| engine.controls.generation.load(Ordering::Acquire) > generation);
    assert!(
        fake.opened.recv_timeout(Duration::from_millis(50)).is_err(),
        "the same stream is kept"
    );
    // A device asks for audio all the time; an empty request is enough to clear the old song's queued frames.
    wait(|| {
        render.write::<f32>(&mut [], Duration::ZERO);
        engine.controls.playing.load(Ordering::Acquire)
    });
    let mut after = vec![0.0_f32; 2_000];
    render.write(&mut after, Duration::ZERO);
    assert!(
        after[1_000..]
            .iter()
            .all(|s| (s - 2000.0 / 32768.0).abs() < 0.002),
        "it goes on from the same second, past the 1000 to 2000 step at 250 ms"
    );
    let reports = engine.drain_reports();
    let starts = reports
        .iter()
        .filter(|report| matches!(report, PlayerReport::Started { .. }))
        .count();
    assert!(starts <= 1, "the song started once: {reports:?}");

    // At the file's own rate nothing is converted, so the change waits for the next conversion.
    let mut same = NativeEngine::new(resolver([(1, song)]), SinkFactory::Cpal);
    let fake = fake_outputs(&same, Some(44_100), None);
    play_window(&mut same, &[1]);
    let (_, mut render) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    wait(|| same.controls.playing.load(Ordering::Acquire));
    let mut block = vec![0.0_f32; 4_410];
    render.write(&mut block, Duration::ZERO);
    wait(|| same.native_output().unwrap().path.is_some());
    let generation = same.controls.generation.load(Ordering::Acquire);
    same.set_output_quality(OutputQuality {
        resampler: banana_core::sound::ResamplerQuality::Fast,
        ..OutputQuality::default()
    });
    thread::sleep(Duration::from_millis(50));
    assert_eq!(same.controls.generation.load(Ordering::Acquire), generation);
}

/// The 16-bit exclusive output skips dither only for a file's own samples. A crossfade changes them while the two songs
/// overlap, so exactly those blocks are dithered and the rest of both 16-bit files still pass exactly.
#[test]
fn a_crossfade_between_16_bit_files_is_dithered_and_the_rest_stays_exact() {
    let files = Fixtures::new();
    let (first, second) = two_levels(&files);
    let mut engine = NativeEngine::new(resolver([(1, first), (2, second)]), SinkFactory::Cpal);
    let fake = fake_outputs(&engine, None, None);
    engine.set_sound(&crossfade(1));
    engine
        .apply(&PlayerCommand::LoadWindow(PlayerWindow {
            rev: WindowRev(1),
            current: Some(timed(1, 3_000)),
            next: [Some(timed(2, 3_000)), None],
            playing: true,
            position_ms: 0,
        }))
        .unwrap();
    let (_, mut render) = fake.opened.recv_timeout(Duration::from_secs(1)).unwrap();
    wait(|| engine.controls.playing.load(Ordering::Acquire));

    // Each block says whether it holds mixed samples, and whether the output reported it as exact.
    let mut blocks: Vec<(bool, bool)> = Vec::new();
    let mut block = vec![0.0_f32; RATE as usize / 20];
    for _ in 0..600 {
        thread::sleep(Duration::from_millis(5));
        render.write(&mut block, Duration::ZERO);
        let heard: Vec<f32> = block.iter().copied().filter(|s| s.abs() > 1e-6).collect();
        if heard.is_empty() {
            if blocks.iter().any(|(mixed, _)| *mixed) {
                break;
            }
            continue;
        }
        let mixed = heard
            .iter()
            .any(|s| (s - 0.5).abs() > 1e-4 && (s - 0.25).abs() > 1e-4);
        blocks.push((mixed, render.exact_16_bit()));
    }
    let first_mixed = blocks.iter().position(|(mixed, _)| *mixed).expect("a fade");
    let last_mixed = blocks.iter().rposition(|(mixed, _)| *mixed).unwrap();
    assert!(
        blocks[first_mixed..=last_mixed]
            .iter()
            .all(|(mixed, _)| *mixed),
        "the fade runs in one stretch"
    );
    assert!(
        blocks
            .iter()
            .filter(|(mixed, _)| *mixed)
            .all(|(_, exact)| !exact),
        "a block with mixed samples is dithered"
    );
    // The blocks next to the fade may hold its first or last frame, so they are left out of the exact check.
    let before = &blocks[..first_mixed.saturating_sub(1)];
    let after = &blocks[(last_mixed + 2).min(blocks.len())..];
    assert!(before.len() >= 10, "the first song plays alone first");
    assert!(after.len() >= 10, "the next song plays alone after it");
    assert!(
        before.iter().chain(after).all(|(_, exact)| *exact),
        "a 16-bit file's own samples stay exact before and after the fade"
    );
}

/// The output eases its loudness gain toward the one it is told, so a fade between two songs of different gains must tell it
/// one gain that moves with the fade. Both songs are the same tone level; their tagged gains are 0 dB and -9 dB.
#[test]
fn a_crossfade_between_songs_of_different_loudness_gains_has_no_step_in_level() {
    let files = Fixtures::new();
    let audio = wav(RATE, RATE * 2, |_| 16_384);
    let tag = |gain: &str| {
        tagged(
            &[
                ("REPLAYGAIN_TRACK_GAIN", gain),
                ("REPLAYGAIN_TRACK_PEAK", "0.500000"),
            ],
            &audio,
        )
    };
    let first = files.write("zero.wav", &tag("0.00 dB"));
    let second = files.write("quiet.wav", &tag("-9.00 dB"));
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&SoundSettings {
        normalization: Normalization::Track,
        ..crossfade(1)
    });
    harness.load(1, timed(1, 2_000), [Some(timed(2, 2_000)), None], true);
    harness.primed();
    harness.advance(3_100);
    let out = harness.clock.capture.lock().unwrap().0.clone();
    let quiet = 0.5 * 10_f32.powf(-9.0 / 20.0);
    let begins = out.iter().position(|s| (s - 0.5).abs() > 1e-3).unwrap();
    let last = out.iter().rposition(|s| s.abs() > 1e-3).unwrap();
    assert!(
        (out[begins - 100] - 0.5).abs() < 1e-3,
        "the first song plays at its own gain"
    );
    assert!(
        (out[last - 600] - quiet).abs() < 0.005,
        "the next song ends at its own gain: {}",
        out[last - 600]
    );
    let step = out[begins - 1..last]
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(step < 0.002, "the largest step between samples is {step}");
    // Nothing in the middle is louder than the louder song.
    assert!(out[begins..last].iter().all(|s| *s <= 0.55));
}

/// A next song shorter than the fade: the fade is cut to half of it, so the first song fades out whole and the next one
/// plays on to its end.
#[test]
fn a_short_next_song_is_not_faded_over_its_whole_length_and_does_not_cut_the_first_one() {
    let files = Fixtures::new();
    let first = files.write("long.wav", &wav(RATE, RATE * 3, |_| 16_384));
    let second = files.write("short.wav", &wav(RATE, RATE, |_| 8_192));
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&crossfade(2));
    harness.load(1, timed(1, 3_000), [Some(timed(2, 1_000)), None], true);
    harness.primed();
    harness.advance(4_100);
    let out = harness.clock.capture.lock().unwrap().0.clone();
    let begins = out.iter().position(|s| (s - 0.5).abs() > 1e-4).unwrap();
    let last = out.iter().rposition(|s| s.abs() > 1e-3).unwrap();
    // Half of the one second song is half a second: the fade starts at 2.5 s, and the short song then plays to its end.
    assert!((119_000..=121_000).contains(&begins), "begins at {begins}");
    assert!(
        (47_800..=48_100).contains(&(last + 1 - begins)),
        "the short song plays whole, from the start of the fade: {}",
        last + 1 - begins
    );
    assert!(
        out[begins + 25_000..last - 600]
            .iter()
            .all(|s| (s - 0.25).abs() <= 1e-3),
        "the short song plays alone after the fade"
    );
    let step = out[begins - 1..=last]
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(step < 0.001, "no click: {step}");
}

/// When the next song really runs out inside the fade (the length the library stored was wrong), the first song is not cut
/// dead: it fades out over a few milliseconds.
#[test]
fn a_next_song_that_ends_early_lets_the_first_one_fade_out_instead_of_stopping() {
    let files = Fixtures::new();
    let first = files.write("long.wav", &wav(RATE, RATE * 3, |_| 16_384));
    let second = files.write("short.wav", &wav(RATE, RATE, |_| 8_192));
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&crossfade(2));
    // The stored length of the next song says ten seconds; the file has one.
    harness.load(1, timed(1, 3_000), [Some(timed(2, 10_000)), None], true);
    harness.primed();
    harness.advance(4_100);
    let out = harness.clock.capture.lock().unwrap().0.clone();
    let begins = out.iter().position(|s| (s - 0.5).abs() > 1e-4).unwrap();
    // Until the short song ends the mix is smooth; at its end its own part drops out (the one big step down), and what is
    // left of the first song goes to nothing over the next few milliseconds rather than at once.
    let window = begins + 40_000..begins + 56_000;
    let ends = window
        .clone()
        .min_by(|a, b| {
            (out[a + 1] - out[*a])
                .partial_cmp(&(out[b + 1] - out[*b]))
                .unwrap()
        })
        .unwrap();
    let before = out[ends - 2];
    let after: Vec<f32> = out[ends + 2..ends + 400].to_vec();
    assert!(
        after[0] > 0.1,
        "the first song is still playing at {}",
        after[0]
    );
    assert!(
        after.windows(2).all(|pair| pair[1] <= pair[0] + 1e-6),
        "and it only goes down"
    );
    assert!(
        after.iter().rev().take(50).all(|s| s.abs() < 1e-4),
        "to silence"
    );
    let step = after
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max);
    assert!(step < 0.002, "no click in the fade-out: {step}");
    assert!(before > 0.2);
}

// ---- Levels for the full screen player ----

#[test]
fn the_engine_reports_the_levels_of_what_was_heard_and_none_while_paused() {
    let files = Fixtures::new();
    let path = files.write("levels.wav", &wav(RATE, RATE * 2, tone(440.0, 0.5)));
    let mut harness = Harness::new([(1, path)]);
    assert_eq!(harness.engine.levels(), None, "nothing before a song");
    harness.load(1, slot(1), [None, None], true);
    harness.primed();
    harness.advance(400);
    wait(|| harness.engine.levels().is_some());
    let levels = harness.engine.levels().expect("levels while playing");
    // A 440 Hz sine at half scale: loud, and mostly in the 150 to 500 Hz band.
    assert!(levels.rms > 180, "{levels:?}");
    let loudest = (0..5).max_by_key(|&k| levels.bands[k]);
    assert_eq!(loudest, Some(1), "{levels:?}");

    harness.send(PlayerCommand::Pause);
    harness.advance(100);
    wait(|| harness.engine.levels().is_none());
}

// ---- Queue changes behind the song that plays -----------------------------

/// Two seconds that rise all the way, so every frame in the output names its place in the song.
fn rising() -> Vec<u8> {
    wav(RATE, RATE * 2, |n| 1 + (n / 3) as i16)
}

/// What Play next, Remove, a drag, Undo, Shuffle and Repeat send: the same song with other ones behind it. The position is
/// the last one the queue heard of.
fn change_next(harness: &mut Harness, rev: u64, next: [Option<WindowSlot>; 2]) {
    let position_ms = harness
        .reports
        .iter()
        .rev()
        .find_map(|report| match report {
            PlayerReport::Position { position_ms, .. } => Some(*position_ms),
            _ => None,
        })
        .unwrap();
    harness.send(PlayerCommand::LoadWindow(PlayerWindow {
        rev: WindowRev(rev),
        current: Some(slot(1)),
        next,
        playing: true,
        position_ms,
    }));
    harness.until(|reports| {
        reports.contains(&PlayerReport::Accepted {
            rev: WindowRev(rev),
            entry: slot(1).entry,
        })
    });
    harness.primed();
}

#[test]
fn a_queue_change_leaves_the_playing_song_alone_and_plays_the_new_next_one() {
    let files = Fixtures::new();
    let mut harness = Harness::new([
        (1, files.write("rising.wav", &rising())),
        (2, files.write("old.wav", &wav(RATE, RATE, |_| -16_384))),
        (3, files.write("new.wav", &wav(RATE, RATE, |_| -8_192))),
    ]);
    harness.load(1, slot(1), [Some(slot(2)), None], true);
    harness.primed();
    harness.advance(690);
    change_next(&mut harness, 2, [Some(slot(3)), Some(slot(2))]);
    harness.advance(300);
    change_next(&mut harness, 3, [Some(slot(3)), None]);
    harness.advance(2_500);

    let out = harness.clock.capture.lock().unwrap().0.clone();
    let song = (RATE * 2) as usize;
    let (first, rest) = out.split_at(song);
    let step = first
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .fold((0.0_f32, 0.0_f32), |(low, high), step| {
            (low.min(step), high.max(step))
        });
    assert!(
        step.0 >= 0.0 && step.1 <= 1.5 / 32_768.0,
        "the song jumped back or ahead: {step:?}"
    );
    assert!(
        rest[..RATE as usize - 500]
            .iter()
            .all(|sample| (sample + 0.25).abs() < 1e-4),
        "the new next song follows without a gap"
    );
    let started = PlayerReport::Started {
        entry: slot(1).entry,
    };
    assert_eq!(count(&harness.reports, &started), 1);
}

#[test]
fn a_queue_change_in_the_last_moment_of_a_song_never_plays_the_old_next_one() {
    let files = Fixtures::new();
    let mut harness = Harness::new([
        (1, files.write("rising.wav", &rising())),
        (2, files.write("old.wav", &wav(RATE, RATE, |_| -16_384))),
        (3, files.write("new.wav", &wav(RATE, RATE, |_| -8_192))),
    ]);
    harness.load(1, slot(1), [Some(slot(2)), None], true);
    harness.primed();
    // The start of the old next song is in the output by now.
    harness.advance(1_900);
    let heard = harness.clock.capture.lock().unwrap().0.len();
    let last = harness.clock.capture.lock().unwrap().0[heard - 1];
    change_next(&mut harness, 2, [Some(slot(3)), None]);
    harness.advance(1_500);

    let out = harness.clock.capture.lock().unwrap().0.clone();
    assert!(
        out.iter().all(|sample| *sample > -0.3),
        "the removed song was heard"
    );
    assert!(out.iter().any(|sample| (sample + 0.25).abs() < 1e-4));
    // Within two milliseconds: the ramp rises by a step of 1/32768 every three frames.
    let resumed = out[heard..].iter().find(|sample| **sample > 0.01).unwrap();
    assert!(
        (resumed - last).abs() < 0.001,
        "the song goes on where it was: {last} then {resumed}"
    );
    let started = PlayerReport::Started {
        entry: slot(1).entry,
    };
    assert_eq!(count(&harness.reports, &started), 1);
}

/// Decodes a whole file: its samples up to the end, and why it stopped before it, if it did.
fn decode_all(path: &Path) -> (Vec<f32>, Option<UnavailableReason>) {
    let format = output::Format {
        rate: 44_100,
        channels: 2,
    };
    let mut decoder = decode::Decoder::open(path).unwrap();
    let (mut all, mut block) = (Vec::new(), Vec::new());
    loop {
        match decoder.read(format, &mut block) {
            Ok(done) => {
                all.extend_from_slice(&block);
                if done {
                    return (all, None);
                }
            }
            Err(reason) => return (all, Some(reason)),
        }
    }
}

/// The length of the longest run of silent frames.
fn longest_silence(samples: &[f32]) -> usize {
    samples
        .chunks_exact(2)
        .collect::<Vec<_>>()
        .split(|frame| frame.iter().any(|sample| *sample != 0.0))
        .map(<[_]>::len)
        .max()
        .unwrap_or(0)
}

#[test]
fn a_damaged_spot_in_an_m4a_is_a_short_silence_and_the_song_plays_on() {
    let files = Fixtures::new();
    let bytes = fs::read(shared_fixtures().join("good/tone_aac.m4a")).unwrap();
    let whole = files.write("whole.m4a", &bytes);
    let (whole, stopped) = decode_all(&whole);
    assert_eq!(stopped, None);

    let mut hurt = bytes.clone();
    let middle = hurt.len() / 2;
    for byte in &mut hurt[middle..middle + 48] {
        *byte ^= 0xA5;
    }
    let (played, stopped) = decode_all(&files.write("hurt.m4a", &hurt));
    assert_eq!(stopped, None);
    assert_eq!(played.len(), whole.len(), "the song keeps its length");
    let silence = longest_silence(&played);
    assert!((512..=4096).contains(&silence), "{silence} silent frames");
    // The song before the spot is untouched, and it is heard again after it.
    assert_eq!(played[..20_000], whole[..20_000]);
    assert!(
        played[played.len() - 20_000..]
            .iter()
            .any(|s| s.abs() > 0.01)
    );
}

/// The pages of an Ogg file, each followed by the same page of a second stream.
fn with_a_second_stream(file: &[u8]) -> Vec<u8> {
    let (mut both, mut at) = (Vec::new(), 0);
    while at < file.len() {
        let lengths = at + 27 + usize::from(file[at + 26]);
        let body: usize = file[at + 27..lengths].iter().map(|&n| usize::from(n)).sum();
        let mut page = file[at..lengths + body].to_vec();
        both.extend_from_slice(&page);
        at += page.len();
        // Another serial number, and the checksum that fits it.
        page[14] ^= 1;
        page[22..26].fill(0);
        let crc = page.iter().fold(0_u32, |crc, &byte| {
            (0..8).fold(crc ^ (u32::from(byte) << 24), |crc, _| {
                (crc << 1) ^ if crc >> 31 == 1 { 0x04c1_1db7 } else { 0 }
            })
        });
        page[22..26].copy_from_slice(&crc.to_le_bytes());
        both.extend_from_slice(&page);
    }
    both
}

#[test]
fn an_ogg_file_with_two_streams_is_refused_because_a_seek_in_it_never_ends() {
    let files = Fixtures::new();
    let one = fs::read(shared_fixtures().join("good/tone.ogg")).unwrap();
    // Under any name: the content decides.
    for name in ["two.ogg", "two.oga", "two.mp3"] {
        let path = files.write(name, &with_a_second_stream(&one));
        assert_eq!(
            decode::Decoder::open(&path).err(),
            Some(UnavailableReason::UnsupportedFormat),
            "{name}"
        );
    }
    let mut decoder = decode::Decoder::open(&files.write("one.ogg", &one)).unwrap();
    assert_eq!(decoder.seek(500), Ok(()));
}

/// One second of music as MP3 frames.
fn mp3_frames() -> Vec<Vec<u8>> {
    let bytes = fs::read(shared_fixtures().join("good/tone.mp3")).unwrap();
    let is_header = |at: usize| bytes[at] == 0xFF && bytes[at + 1] & 0xFE == 0xFA;
    // The tags before the first frame name their own length, seven bits to a byte.
    assert_eq!(&bytes[..3], b"ID3");
    let tags = bytes[6..10]
        .iter()
        .fold(0, |len, byte| len << 7 | usize::from(*byte));
    let mut frames = Vec::new();
    let mut at = 10 + tags;
    while at + 4 <= bytes.len() && is_header(at) {
        let kbps = [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ][usize::from(bytes[at + 2] >> 4)];
        let len = 144_000 * kbps / 44_100 + usize::from(bytes[at + 2] >> 1 & 1);
        let end = (at + len).min(bytes.len());
        frames.push(bytes[at..end].to_vec());
        at = end;
    }
    // The first frame holds the encoder's own table with the song's length, which would be wrong here.
    frames.remove(0);
    frames
}

#[test]
fn a_long_damaged_stretch_still_fails_and_a_file_without_a_good_packet_does_too() {
    let files = Fixtures::new();
    let good = mp3_frames();
    let bad: Vec<Vec<u8>> = good
        .iter()
        .map(|frame| {
            let mut frame = frame.clone();
            frame[4..].fill(0xFE);
            frame
        })
        .collect();
    let second = good.len();
    let song = |parts: &[(&Vec<Vec<u8>>, usize)]| -> Vec<u8> {
        parts
            .iter()
            .flat_map(|(frames, times)| std::iter::repeat_n(*frames, *times))
            .flatten()
            .flatten()
            .copied()
            .collect()
    };
    let seconds = |samples: &[f32]| samples.len() as f64 / 2.0 / (second as f64 * 1152.0);

    let (played, stopped) =
        decode_all(&files.write("three.mp3", &song(&[(&good, 1), (&bad, 3), (&good, 1)])));
    assert_eq!(stopped, None);
    assert!(
        (4.8..=5.2).contains(&seconds(&played)),
        "{}",
        seconds(&played)
    );

    let (played, stopped) =
        decode_all(&files.write("eight.mp3", &song(&[(&good, 1), (&bad, 8), (&good, 1)])));
    assert_eq!(stopped, Some(UnavailableReason::DecodeFailed));
    assert!(seconds(&played) < 7.0, "{}", seconds(&played));

    let (played, stopped) = decode_all(&files.write("none.mp3", &song(&[(&bad, 1)])));
    assert_eq!(stopped, Some(UnavailableReason::DecodeFailed));
    assert!(played.is_empty());
}

#[test]
fn a_next_song_whose_start_is_damaged_is_still_faded_in() {
    let files = Fixtures::new();
    let frames = mp3_frames();
    let mut song: Vec<Vec<u8>> = (0..3).flat_map(|_| frames.clone()).collect();
    for frame in &mut song[..3] {
        frame[4..].fill(0xFE);
    }
    let first = files.write("first.wav", &wav(RATE, RATE * 3, |_| 16_384));
    let second = files.write("hurt.mp3", &song.concat());
    let mut harness = Harness::new([(1, first), (2, second)]);
    harness.engine.set_sound(&crossfade(1));
    harness.load(1, timed(1, 3_000), [Some(timed(2, 3_000)), None], true);
    harness.primed();
    // The fade begins at two seconds. Without one the next song would start at three.
    harness.advance(2_500);
    harness.until(|reports| {
        reports.contains(&PlayerReport::Started {
            entry: slot(2).entry,
        })
    });
}
