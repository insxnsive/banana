use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use banana_core::ids::{EntryId, TrackIdentity};
use banana_core::player::{
    PlayerCommand, PlayerReport, PlayerWindow, UnavailableReason, WindowSlot,
};

use banana_core::sound::{Normalization, ResamplerQuality};

use crate::decode::Decoder;
use crate::fade::{Fade, Levels, mix_with};
use crate::loudness::{Analyzer, Key, Norm, Settling, Tags, key_of};
use crate::meter::{self, Meter};
use crate::output::{
    self, Controls, DeviceEvent, Frame, LiveStream, MAX_CHANNELS, OutputRequest, Pipe,
    StreamChoice, loudness_ease,
};
use crate::{EngineCmd, OutputSettings, PathResolver};
use banana_playback::{OutputMode, OutputPath};

const RESUME_SWITCH_WAIT: Duration = Duration::from_secs(1);
const DEVICE_OPEN_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(2);
/// How long a turn waits in the middle of a song, with the output's queue well filled (see [`Worker::steady`]).
const STEADY_POLL: Duration = Duration::from_millis(10);
/// How long a turn waits once nothing has happened for [`QUIET_AFTER`]. A command still ends the wait at once.
const IDLE_POLL: Duration = Duration::from_millis(500);
/// By then the output's queue is full and what was still on its way to the speakers was heard.
const QUIET_AFTER: Duration = Duration::from_secs(1);
const POSITION_INTERVAL: Duration = Duration::from_millis(250);
/// A song that ended earlier than its length said lets the next song reach full level over this long, so it does not jump.
const FADE_RELEASE: Duration = Duration::from_millis(5);
/// A crossfade shorter than this is not worth starting.
const FADE_MIN: Duration = Duration::from_millis(100);
type Resolver = dyn PathResolver + Send + Sync;
type OpenedOutput = (LiveStream, Pipe);

struct DeviceSwitch {
    request: OutputRequest,
    generation: u64,
    started: Instant,
    result: Receiver<Option<OpenedOutput>>,
}

fn open_output(
    settings: &Mutex<OutputSettings>,
    controls: &Arc<Controls>,
    request: &OutputRequest,
    allow_fallback: bool,
) -> Option<OpenedOutput> {
    #[cfg(test)]
    {
        let open = settings.lock().unwrap().test_output.clone();
        if let Some(open) = open {
            return open(request, controls);
        }
    }
    #[cfg(not(test))]
    let _ = settings;
    output::open_output(request, allow_fallback, controls)
}

/// Why no output opened: another app holds the system default for itself, or there is none to use. The system default
/// is the one tried last, because a chosen device that fails falls back to it.
fn output_failure(settings: &Mutex<OutputSettings>) -> UnavailableReason {
    #[cfg(test)]
    let busy = settings.lock().unwrap().test_output_busy;
    #[cfg(not(test))]
    let busy = {
        let _ = settings;
        output::default_output_busy()
    };
    if busy {
        UnavailableReason::OutputBusy
    } else {
        UnavailableReason::OutputUnavailable
    }
}

struct Slot {
    entry: EntryId,
    decoder: Decoder,
    /// The file's loudness tags, and the cache key for measuring it when it has none.
    tags: Tags,
    key: Option<Key>,
    /// Where the song's gains stand. Nothing waits for them.
    settling: Settling,
    /// The length the library knows, which says when a crossfade out of this song starts.
    duration_ms: Option<u32>,
}

/// The end of one song fading into the start of the next, while both are decoded.
struct Overlap {
    /// The fade curve, how many output frames the mix runs to (fewer than the curve's when it ends early) and how many are done.
    fade: Fade,
    end: u64,
    done: u64,
    /// The next song's decoded audio that has not been used yet.
    next: Vec<f32>,
    cursor: usize,
    next_finished: bool,
    /// Set when the first song ran out before the fade did: the frame it ended at and the next song's level then.
    first_ended: Option<(u64, f32)>,
    /// Set when the next song ran out before the fade did: the frame it ended at and the first song's level then.
    next_ended: Option<(u64, f32)>,
    /// The loudness gains of both songs as they move through the fade; set at the first mixed frame.
    levels: Option<Levels>,
}

struct Span {
    entry: EntryId,
    // Frame counters are exclusive at the start and inclusive at the end.
    start: u64,
    end: Option<u64>,
    failure: Option<UnavailableReason>,
    position_ms: u32,
    started: bool,
    output: Option<OutputPath>,
    /// The frame at which the mix with the song before it ends, until that was heard and reported.
    mix_end: Option<u64>,
}

struct Worker {
    analyzer: Analyzer,
    /// The normalization mode the analyzer was last told about.
    planned_mode: Normalization,
    resolver: Arc<Resolver>,
    controls: Arc<Controls>,
    reports: Sender<PlayerReport>,
    pipe: Option<Pipe>,
    window: Option<PlayerWindow>,
    pending: VecDeque<Slot>,
    spans: VecDeque<Span>,
    samples: Vec<f32>,
    sample_cursor: usize,
    decoder_finished: bool,
    generation: u64,
    written: u64,
    submitted: u64,
    played: u64,
    latency: VecDeque<(Instant, u64)>,
    current: Option<EntryId>,
    current_ready: bool,
    position_ms: u32,
    last_position: u64,
    playing: bool,
    output_settings: Option<Arc<Mutex<OutputSettings>>>,
    stream: Option<LiveStream>,
    stream_request: Option<OutputRequest>,
    device_switch: Option<DeviceSwitch>,
    wait_to_resume: bool,
    continuing: Option<EntryId>,
    retry: Option<(Instant, usize)>,
    unavailable: bool,
    /// Frames of the song at the front of `pending` that have gone to the output, counted from its start.
    fed: u64,
    overlap: Option<Overlap>,
    /// The next song a crossfade was ruled out for, so it is asked once.
    overlap_declined: Option<EntryId>,
    /// The resampler quality new decoders get.
    resampler: ResamplerQuality,
    /// How loud what plays is, for the fullscreen player (see [`Controls::levels`]).
    meter: Option<Meter>,
    /// The last turn in which something played, moved or was asked for.
    last_busy: Instant,
}

pub(crate) fn run(
    resolver: Arc<Resolver>,
    controls: Arc<Controls>,
    commands: Receiver<EngineCmd>,
    reports: Sender<PlayerReport>,
    events: Receiver<DeviceEvent>,
    output_settings: Option<Arc<Mutex<OutputSettings>>>,
) {
    let analyzer = Analyzer::new({
        let controls = controls.clone();
        move || controls.stop.load(Ordering::Acquire)
    });
    let mut worker = Worker {
        analyzer,
        planned_mode: Normalization::Off,
        resolver,
        controls,
        reports,
        pipe: None,
        window: None,
        pending: VecDeque::new(),
        spans: VecDeque::new(),
        samples: Vec::new(),
        sample_cursor: 0,
        decoder_finished: false,
        generation: 0,
        written: 0,
        submitted: 0,
        played: 0,
        latency: VecDeque::new(),
        current: None,
        current_ready: false,
        position_ms: 0,
        last_position: 0,
        playing: false,
        output_settings,
        stream: None,
        stream_request: None,
        device_switch: None,
        wait_to_resume: false,
        continuing: None,
        retry: None,
        unavailable: false,
        fed: 0,
        overlap: None,
        overlap_declined: None,
        resampler: ResamplerQuality::default(),
        meter: None,
        last_busy: Instant::now(),
    };
    worker.report(PlayerReport::Ready);
    let mut last_panic = None;
    while !worker.controls.stop.load(Ordering::Acquire) {
        match catch_unwind(AssertUnwindSafe(|| worker.step(&commands, &events))) {
            Ok(true) => {}
            Ok(false) => break,
            Err(_) => {
                worker.playing = false;
                worker.flush();
                if last_panic.is_some_and(|last: Instant| last.elapsed() < Duration::from_secs(10))
                {
                    worker.fail(UnavailableReason::OutputUnavailable);
                    break;
                }
                last_panic = Some(Instant::now());
                worker.window = None;
                worker.report(PlayerReport::EngineRestarted);
            }
        }
    }
    worker.controls.stop.store(true, Ordering::Release);
}

impl Worker {
    fn step(&mut self, commands: &Receiver<EngineCmd>, events: &Receiver<DeviceEvent>) -> bool {
        if self.stream.as_ref().is_some_and(LiveStream::failed) {
            self.observe();
            let position = self.position_ms;
            self.drop_stream();
            self.clear_switch_failure();
            self.seek(position);
        }
        self.observe();
        for event in events.try_iter() {
            self.last_busy = Instant::now();
            self.device(event);
        }
        let wait = if self.last_busy.elapsed() >= QUIET_AFTER {
            IDLE_POLL
        } else if self.steady() {
            STEADY_POLL
        } else {
            POLL
        };
        let command = commands.recv_timeout(wait);
        let asked = command.is_ok();
        let written = self.written;
        match command {
            Ok(EngineCmd::Player(cmd)) => self.command(*cmd),
            Ok(EngineCmd::RefreshOutputDevices) => {
                if let Some(settings) = &self.output_settings {
                    let devices = output::devices();
                    settings.lock().unwrap().info.devices = devices;
                }
            }
            #[cfg(test)]
            Ok(EngineCmd::Panic) => panic!("injected decoder panic"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return false,
        }
        self.update_resampler();
        self.update_device_switch();
        self.release_idle_exclusive();
        self.fill();
        if asked
            || self.playing
            || self.written != written
            || !self.latency.is_empty()
            || self.device_switch.is_some()
            || self.retry.is_some()
        {
            self.last_busy = Instant::now();
        }
        #[cfg(test)]
        self.report_feed();
        true
    }

    /// In the middle of a song, with half of the output's queue or more still to play. Starts, ends, fades and switches
    /// keep the short turns, so nothing that is timed by them comes later.
    fn steady(&self) -> bool {
        self.playing
            && !self.wait_to_resume
            && self.overlap.is_none()
            && self.device_switch.is_none()
            && self.retry.is_none()
            && self.controls.playing.load(Ordering::Acquire)
            && self.spans.len() == 1
            && self
                .spans
                .front()
                .is_some_and(|span| span.started && span.end.is_none() && span.mix_end.is_none())
            && self
                .pipe
                .as_ref()
                .is_some_and(|pipe| pipe.ring.slots() <= pipe.ring.buffer().capacity() / 2)
    }

    /// Test only: says how far ahead of the sink the queue is (see [`output::Feed`]).
    #[cfg(test)]
    fn report_feed(&self) {
        // What a seek threw away was never rendered, but it no longer waits either.
        let rendered = self.pipe.as_ref().map_or(self.written, |pipe| {
            pipe.progress
                .submitted
                .load(Ordering::Acquire)
                .max(self.submitted)
        });
        let feed = &self.controls.feed;
        feed.ahead
            .store(self.written.saturating_sub(rendered), Ordering::Release);
        feed.drained.store(
            self.pending.is_empty()
                && self.overlap.is_none()
                && self.sample_cursor >= self.samples.len(),
            Ordering::Release,
        );
        feed.turns.fetch_add(1, Ordering::Release);
    }

    /// Applies a new resampler quality. Songs not yet converting take it as they start. When the song playing is being
    /// converted, it starts again at the same second with the new quality, the way a device switch does.
    fn update_resampler(&mut self) {
        let Some(settings) = &self.output_settings else {
            return;
        };
        let wanted = settings.lock().unwrap().quality.resampler;
        if wanted == self.resampler {
            return;
        }
        self.resampler = wanted;
        for slot in &mut self.pending {
            slot.decoder.set_resampler(wanted);
        }
        let converting = self
            .spans
            .front()
            .filter(|span| Some(span.entry) == self.current)
            .and_then(|span| span.output)
            .is_some_and(|path| path.source_rate != path.stream_rate);
        if converting {
            self.observe();
            self.continue_from_here();
        }
    }

    /// Starts the current song again at the second it has reached, as one continuous play: the song that already
    /// started is not reported as starting again.
    fn continue_from_here(&mut self) {
        let started = self
            .spans
            .front()
            .is_some_and(|span| Some(span.entry) == self.current && span.started);
        let position = self.position_ms;
        if self.reposition(position, None) && started {
            self.continuing = self.current;
        }
    }

    /// Closes the stream and starts the current song again at the same second on a new one. Exclusive mode needs this:
    /// a device held in exclusive mode cannot open a second stream beside the first.
    fn restart_output(&mut self) {
        self.observe();
        self.device_switch = None;
        self.wait_to_resume = false;
        let started = self
            .spans
            .front()
            .is_some_and(|span| Some(span.entry) == self.current && span.started);
        self.drop_stream();
        let position = self.position_ms;
        if self.reposition(position, None) && started {
            self.continuing = self.current;
        }
    }

    /// An exclusive device is held only while a song plays. Paused, at the end of the queue, after a song that failed or
    /// with a queue loaded paused, it goes back to Windows so other apps can play through it, and Play opens it again
    /// at the same second.
    fn release_idle_exclusive(&mut self) {
        if self.playing || !self.stream.as_ref().is_some_and(LiveStream::is_exclusive) {
            return;
        }
        if self.current_ready {
            self.restart_output();
        } else {
            // Nothing is ready to play from here, so there is no place to keep.
            self.drop_stream();
        }
    }

    fn report(&self, report: PlayerReport) {
        let _ = self.reports.send(report);
    }

    fn device(&mut self, event: DeviceEvent) {
        match event {
            DeviceEvent::Open(pipe) => self.pipe = Some(pipe),
            DeviceEvent::Unavailable => {
                self.unavailable = true;
                self.fail(UnavailableReason::OutputUnavailable);
            }
        }
    }

    fn command(&mut self, cmd: PlayerCommand) {
        match cmd {
            PlayerCommand::LoadWindow(window) => self.load(window),
            PlayerCommand::Play => {
                // Resume waits for a pending device change before sending audio.
                self.wait_to_resume |= !self.playing;
                if self.unavailable {
                    self.fail(UnavailableReason::OutputUnavailable);
                } else {
                    self.playing = self.current_ready;
                }
            }
            PlayerCommand::Pause => {
                self.controls.playing.store(false, Ordering::Release);
                self.observe();
                self.playing = false;
                if let Some(entry) = self.current {
                    self.report(PlayerReport::Paused {
                        entry,
                        position_ms: self.position_ms,
                    });
                }
                // The step gives an exclusive device back (see `release_idle_exclusive`).
            }
            PlayerCommand::Seek { position_ms } => self.seek(position_ms),
            PlayerCommand::SetVolume { percent, muted } => {
                self.controls
                    .gain
                    .store(volume(percent, muted).to_bits(), Ordering::Relaxed);
            }
            PlayerCommand::ResetSession => {
                self.playing = false;
                self.flush();
                self.window = None;
                self.current = None;
                if self.output_settings.is_some() {
                    self.drop_stream();
                    self.clear_switch_failure();
                }
                self.position_ms = 0;
                self.report(PlayerReport::Ready);
            }
        }
    }

    fn drop_stream(&mut self) {
        self.controls.playing.store(false, Ordering::Release);
        self.stream = None;
        self.stream_request = None;
        self.pipe = None;
    }

    fn flush(&mut self) {
        if let Some(span) = self.spans.front()
            && span.started
            && span.mix_end.is_some()
        {
            self.report(PlayerReport::Crossfade {
                entry: span.entry,
                duration_ms: 0,
            });
        }
        self.retry = None;
        self.continuing = None;
        self.overlap = None;
        self.overlap_declined = None;
        if let Some(settings) = &self.output_settings {
            settings.lock().unwrap().info.path = None;
        }
        self.controls.playing.store(false, Ordering::Release);
        self.generation += 1;
        self.controls
            .generation
            .store(self.generation, Ordering::Release);
        self.current_ready = false;
        self.pending.clear();
        self.spans.clear();
        self.samples.clear();
        self.sample_cursor = 0;
        self.decoder_finished = false;
        self.latency.clear();
        self.submitted = self.written;
        self.played = self.written;
        self.last_position = self.written;
        if let Some(meter) = &mut self.meter {
            meter.clear();
        }
        self.controls.levels.store(0, Ordering::Relaxed);
        self.plan_loudness();
    }

    fn load(&mut self, window: PlayerWindow) {
        let current = window.current.as_ref().map(|slot| slot.entry);
        let unchanged = self.window.as_ref().is_some_and(|old| {
            old.rev == window.rev && old.current.as_ref().map(|slot| slot.entry) == current
        });
        if unchanged {
            return;
        }

        // The same song goes on when only the songs after it changed, or when the engine already moved on to it by itself.
        let continues = self.goes_on(current);
        // Audio already handed to the output cannot be taken back. It stays while it follows the new order.
        let kept = continues && self.output_follows(&window);
        let mut waiting = Vec::new();
        if kept {
            waiting = self.take_waiting();
        } else {
            if continues {
                // The output played on since the last look. It stops first, so the song starts again exactly where it was
                // heard last.
                self.controls.playing.store(false, Ordering::Release);
                let before = self.position_ms;
                self.observe();
                if !self.goes_on(current) {
                    // The song ended in that moment, and the position now belongs to the next one.
                    self.position_ms = before;
                }
            }
            let started = self.spans.front().is_some_and(|span| span.started);
            self.flush();
            if self.output_settings.is_some() && self.current != current {
                self.drop_stream();
                self.clear_switch_failure();
            }
            if continues {
                // Part of a song that no longer comes next was in the output, so this one starts again where it is.
                self.continuing = current.filter(|_| started);
            } else {
                self.position_ms = window.position_ms;
            }
        }
        self.current = current;
        if !kept {
            self.wait_to_resume = false;
        }
        self.playing = window.playing && current.is_some();

        for slot in window.current.iter().chain(window.next.iter().flatten()) {
            let is_current = Some(slot.entry) == current;
            let result = if kept && (is_current || self.in_output(slot.entry)) {
                Ok(None)
            } else if let Some(at) = waiting.iter().position(|open| open.entry == slot.entry) {
                Ok(Some(waiting.swap_remove(at)))
            } else {
                self.open(slot, if is_current { self.position_ms } else { 0 })
                    .map(Some)
            };
            match result {
                Ok(opened) => {
                    if is_current {
                        self.current_ready = true;
                    }
                    if let Some(opened) = opened {
                        self.pending.push_back(opened);
                    }
                    self.report(PlayerReport::Accepted {
                        rev: window.rev,
                        entry: slot.entry,
                    });
                }
                Err(reason) => {
                    if is_current {
                        self.playing = false;
                    }
                    self.report(PlayerReport::Rejected {
                        rev: window.rev,
                        entry: slot.entry,
                        reason,
                    });
                }
            }
        }

        if !self.playing {
            self.controls.playing.store(false, Ordering::Release);
        }
        self.window = Some(window);
        self.plan_loudness();
        if self.unavailable && self.current.is_some() {
            self.fail(UnavailableReason::OutputUnavailable);
        }
    }

    /// Whether `current` is the song this engine is at, ready to go on from here.
    fn goes_on(&self, current: Option<EntryId>) -> bool {
        self.current_ready
            && self.window.is_some()
            && current.is_some()
            && self.current == current
            && match self.spans.front() {
                Some(span) => Some(span.entry) == current,
                None => self.pending.front().map(|slot| slot.entry) == current,
            }
    }

    /// Whether some of the song's audio went to the output and has not all been heard.
    fn in_output(&self, entry: EntryId) -> bool {
        self.spans.iter().any(|span| span.entry == entry)
    }

    /// Whether the songs in the output are the first ones of `window`, in its order.
    fn output_follows(&self, window: &PlayerWindow) -> bool {
        let mut wanted = window
            .current
            .iter()
            .chain(window.next.iter().flatten())
            .map(|slot| slot.entry);
        self.spans
            .iter()
            .all(|span| wanted.next() == Some(span.entry))
    }

    /// Takes the songs that wait behind the one being decoded, none of which has reached the output.
    fn take_waiting(&mut self) -> Vec<Slot> {
        // While a crossfade runs, the first song of `pending` is only the last of its audio, and its span may be over.
        let fading = usize::from(self.overlap.is_some());
        let (stay, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
            .into_iter()
            .enumerate()
            .partition(|(index, slot)| {
                *index < fading || Some(slot.entry) == self.current || self.in_output(slot.entry)
            });
        self.pending = stay.into_iter().map(|(_, slot)| slot).collect();
        waiting.into_iter().map(|(_, slot)| slot).collect()
    }

    fn open(&self, slot: &WindowSlot, position_ms: u32) -> Result<Slot, UnavailableReason> {
        let TrackIdentity::Local(id) = &slot.track.identity else {
            return Err(UnavailableReason::UnsupportedFormat);
        };
        let path = self
            .resolver
            .resolve(id)
            .ok_or(UnavailableReason::FileMissing)?;
        let mut decoder = Decoder::open(&path)?;
        decoder.set_resampler(self.resampler);
        if position_ms > 0 {
            decoder.seek(position_ms)?;
        }
        Ok(Slot {
            entry: slot.entry,
            tags: decoder.tags(),
            key: key_of(&path),
            settling: Settling::default(),
            duration_ms: slot.track.duration_ms,
            decoder,
        })
    }

    fn seek(&mut self, position_ms: u32) {
        self.reposition(position_ms, None);
    }

    fn reposition(
        &mut self,
        position_ms: u32,
        replacement: Option<(OutputRequest, OpenedOutput)>,
    ) -> bool {
        let Some(window) = self.window.clone() else {
            return false;
        };
        let Some(entry) = self.current else {
            return false;
        };
        let mut slots = window
            .current
            .iter()
            .chain(window.next.iter().flatten())
            .skip_while(|slot| slot.entry != entry);
        let Some(current) = slots.next() else {
            return false;
        };
        if replacement.is_none() {
            self.flush();
        }
        let opened = match self.open(current, position_ms) {
            Ok(opened) => opened,
            Err(reason) => {
                if replacement.is_none() {
                    self.fail(reason);
                }
                return false;
            }
        };
        let continuing = self.continuing == Some(entry)
            || self
                .spans
                .front()
                .is_some_and(|span| span.entry == entry && span.started);
        if let Some((request, (stream, pipe))) = replacement {
            self.flush();
            if let Some(previous) = &self.pipe {
                pipe.carry_loudness_gain(previous);
            }
            self.stream = Some(stream);
            self.pipe = Some(pipe);
            self.stream_request = Some(request);
            self.continuing = continuing.then_some(entry);
        }
        self.current_ready = true;
        self.position_ms = position_ms;
        self.pending.push_back(opened);
        self.report(PlayerReport::Position { entry, position_ms });
        for slot in slots {
            match self.open(slot, 0) {
                Ok(opened) => self.pending.push_back(opened),
                Err(reason) => self.report(PlayerReport::Rejected {
                    rev: window.rev,
                    entry: slot.entry,
                    reason,
                }),
            }
        }
        self.plan_loudness();
        true
    }

    fn fail(&mut self, reason: UnavailableReason) {
        self.playing = false;
        self.controls.playing.store(false, Ordering::Release);
        if let Some(entry) = self.current {
            self.report(PlayerReport::Failed { entry, reason });
        }
    }

    fn clear_switch_failure(&self) {
        if let Some(settings) = &self.output_settings {
            settings.lock().unwrap().info.switch_failed = false;
        }
    }

    fn update_device_switch(&mut self) {
        if !self.playing {
            return;
        }
        let Some(settings) = self.output_settings.clone() else {
            self.wait_to_resume = false;
            return;
        };
        let Some(active) = self.stream_request.clone() else {
            self.wait_to_resume = false;
            return;
        };
        let (selected, choice, failed) = {
            let settings = settings.lock().unwrap();
            (
                settings.preferred.clone(),
                StreamChoice::from(settings.quality),
                settings.info.switch_failed,
            )
        };
        let needs_switch = self.has_current_span()
            && (selected != active.device || choice != active.choice)
            && !failed;
        if !needs_switch {
            self.wait_to_resume = false;
        }
        let request = OutputRequest::new(selected, active.source_rate, active.source_bits, choice);
        // Exclusive mode cannot open the new stream while the old one still plays, so a change into or out of it closes
        // the old stream first and starts again at the same second. Shared to shared keeps the seamless switch below.
        if needs_switch
            && (choice.exclusive || self.stream.as_ref().is_some_and(LiveStream::is_exclusive))
        {
            self.restart_output();
            return;
        }
        if let Some(switch) = &self.device_switch {
            let still_current =
                needs_switch && self.generation == switch.generation && switch.request == request;
            let elapsed = switch.started.elapsed();
            // A slow driver should not leave resume silent. Give it more time in the
            // background, but let a newer selection replace a stale attempt sooner.
            if elapsed >= RESUME_SWITCH_WAIT {
                self.wait_to_resume = false;
            }
            let deadline = if still_current {
                DEVICE_OPEN_TIMEOUT
            } else {
                RESUME_SWITCH_WAIT
            };
            let result = match switch.result.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => None,
                Err(TryRecvError::Empty) if elapsed < deadline => return,
                Err(TryRecvError::Empty) => None,
            };
            self.device_switch = None;
            if still_current {
                self.wait_to_resume = false;
                self.observe();
                if !self.has_current_span() {
                    return;
                }
                let switched = result.is_some_and(|output| {
                    !output.0.failed()
                        && self.reposition(self.position_ms, Some((request.clone(), output)))
                });
                if !switched {
                    let mut settings = settings.lock().unwrap();
                    if settings.preferred == request.device {
                        settings.info.switch_failed = true;
                    }
                }
                return;
            }
        }
        if needs_switch {
            // Opening a driver can block. Keep decoding and feeding the old stream meanwhile.
            let (send, result) = mpsc::channel();
            let controls = self.controls.clone();
            let opening = request.clone();
            let _ = std::thread::Builder::new()
                .name("banana-device".into())
                .spawn(move || {
                    let _ = send.send(open_output(&settings, &controls, &opening, false));
                });
            self.device_switch = Some(DeviceSwitch {
                request,
                generation: self.generation,
                started: Instant::now(),
                result,
            });
        }
    }

    fn has_current_span(&self) -> bool {
        self.spans
            .front()
            .is_some_and(|span| Some(span.entry) == self.current)
    }

    fn prepare_output(&mut self) -> bool {
        let (Some(settings), Some(slot)) = (self.output_settings.clone(), self.pending.front_mut())
        else {
            return true;
        };
        let entry = slot.entry;
        if self.spans.back().is_some_and(|span| span.entry == entry) {
            return true;
        }
        let rate = match slot.decoder.probe_rate() {
            Ok(Some(rate)) => rate,
            Ok(None) if slot.decoder.at_eof() => 0,
            Ok(None) => return false,
            Err(reason) => {
                self.decode_failed(entry, reason);
                return false;
            }
        };
        let bits = slot.decoder.bits();
        let settings_info = settings.lock().unwrap();
        let (device, choice) = match &self.stream_request {
            Some(active)
                if !self.spans.is_empty()
                    || !self.playing
                    || self.device_switch.is_some()
                    || settings_info.info.switch_failed =>
            {
                if self
                    .stream
                    .as_ref()
                    .is_some_and(|stream| stream.carries(active, rate, bits))
                {
                    return true;
                }
                let device = if self.stream.as_ref().is_some_and(|stream| stream.fallback) {
                    None
                } else {
                    active.device.clone()
                };
                (device, active.choice)
            }
            _ => (
                settings_info.preferred.clone(),
                StreamChoice::from(settings_info.quality),
            ),
        };
        drop(settings_info);
        let requested = OutputRequest::new(device, rate, bits, choice);
        if self.stream_request.as_ref() == Some(&requested) {
            return true;
        }
        if let (Some(active), Some(stream)) = (&self.stream_request, &self.stream)
            && active.device == requested.device
            && active.choice == requested.choice
            && stream.carries(active, rate, bits)
        {
            return true;
        }
        // Keep the old stream alive until its final samples have reached the device.
        if !self.spans.is_empty() {
            return false;
        }
        // An exclusive stream is opened to play, not to wait: while paused the device stays free for other apps.
        if self.stream.is_none() && !self.playing && choice.exclusive {
            return false;
        }
        if self.retry.is_some_and(|(at, _)| Instant::now() < at) {
            return false;
        }
        self.drop_stream();
        if let Some((stream, pipe)) = open_output(&settings, &self.controls, &requested, true) {
            self.stream = Some(stream);
            self.pipe = Some(pipe);
            self.stream_request = Some(requested);
            self.retry = None;
            return true;
        }
        let attempt = self.retry.map_or(0, |(_, attempt)| attempt);
        if let Some(&ms) = [500, 1_000, 2_000].get(attempt) {
            self.retry = Some((Instant::now() + Duration::from_millis(ms), attempt + 1));
        } else {
            self.retry = None;
            let reason = output_failure(&settings);
            self.decode_failed(entry, reason);
        }
        false
    }

    /// Tells the analyzer which songs are still coming, so it drops the ones that were skipped,
    /// and starts measuring every untagged song in the window at once, the current one first.
    fn plan_loudness(&mut self) {
        let mode = self.controls.sound.mode();
        self.planned_mode = mode;
        let wanted: Vec<Key> = self
            .pending
            .iter()
            .filter(|slot| slot.tags.norm().is_none())
            .filter_map(|slot| slot.key.clone())
            .collect();
        self.analyzer.set_wanted(wanted.clone());
        if mode != Normalization::Off {
            for key in &wanted {
                self.analyzer.request(key);
            }
        }
    }

    fn fill(&mut self) {
        if self.controls.sound.mode() != self.planned_mode {
            self.plan_loudness();
        }
        if !self.current_ready {
            return;
        }
        for _ in 0..32 {
            if self.overlap.is_some() {
                if !self.run_overlap() {
                    break;
                }
                continue;
            }
            if !self.prepare_output() {
                break;
            }
            self.maybe_start_overlap();
            if self.overlap.is_some() {
                continue;
            }
            let Some(pipe) = &mut self.pipe else { return };
            let space = pipe.ring.slots();
            if space == 0 || self.pending.is_empty() {
                break;
            }
            let slot = &mut self.pending[0];
            let channels = pipe.format.channels;
            let mode = self.controls.sound.mode();
            // A song with no tags plays at its own level until its measurement is in.
            let norm = slot
                .settling
                .norm(&slot.tags, slot.key.as_ref(), &self.analyzer, mode);
            if self.sample_cursor == self.samples.len() && !self.decoder_finished {
                let result = slot.decoder.read(pipe.format, &mut self.samples);
                self.sample_cursor = 0;
                match result {
                    Ok(done) => self.decoder_finished = done,
                    Err(reason) => {
                        let entry = slot.entry;
                        self.decode_failed(entry, reason);
                        continue;
                    }
                }
            }

            if self
                .spans
                .back()
                .is_none_or(|span| span.entry != slot.entry)
            {
                self.spans.push_back(Span {
                    entry: slot.entry,
                    start: self.written,
                    end: None,
                    failure: None,
                    position_ms: if Some(slot.entry) == self.current {
                        self.position_ms
                    } else {
                        0
                    },
                    started: false,
                    output: span_output(self.stream.as_ref(), pipe.format, slot),
                    mix_end: None,
                });
                // A song that starts part way in has already used up that much of its length.
                self.fed = if Some(slot.entry) == self.current {
                    u64::from(self.position_ms) * u64::from(pipe.format.rate) / 1000
                } else {
                    0
                };
            }
            // Decided per file: a stream that outlives a song treats the next one by its own depth and rate.
            let exact16 = slot.decoder.exact_16_bit(pipe.format);
            let available = (self.samples.len() - self.sample_cursor) / channels;
            for _ in 0..space.min(available) {
                let end = self.sample_cursor + channels;
                let frame = Frame::new(
                    self.generation,
                    self.written + 1,
                    &self.samples[self.sample_cursor..end],
                    norm,
                )
                .exact16(exact16);
                if pipe.ring.push(frame).is_err() {
                    break;
                }
                measure(
                    &mut self.meter,
                    pipe.format.rate,
                    &self.samples[self.sample_cursor..end],
                    self.written + 1,
                );
                self.sample_cursor = end;
                self.written += 1;
                self.fed += 1;
            }
            if self.decoder_finished && self.sample_cursor == self.samples.len() {
                if let Some(span) = self.spans.back_mut() {
                    span.end = Some(self.written);
                }
                self.pending.pop_front();
                self.decoder_finished = false;
            }
        }
        if let Some(pipe) = &self.pipe {
            let queued = self.written.saturating_sub(self.submitted);
            let primed = queued >= u64::from(pipe.format.rate / 40)
                || self.pending.is_empty()
                || self.spans.back().is_some_and(|span| span.end.is_some());
            if self.playing && !self.wait_to_resume && primed {
                self.controls.playing.store(true, Ordering::Release);
            }
        }
    }

    /// Starts fading the song at the front into the one behind it, once the fade-out would begin and the next song can
    /// play on the stream that is open. Without a known length, without crossfade, or when the rates differ, the songs
    /// follow each other without a gap as before.
    fn maybe_start_overlap(&mut self) {
        let fade_ms = self.controls.sound.crossfade_ms();
        if fade_ms == 0 || self.pending.len() < 2 || self.decoder_finished {
            return;
        }
        let Some(format) = self.pipe.as_ref().map(|pipe| pipe.format) else {
            return;
        };
        let stream_rate = format.rate;
        let (first, duration_ms) = (self.pending[0].entry, self.pending[0].duration_ms);
        let next = self.pending[1].entry;
        let Some(duration_ms) = duration_ms else {
            return;
        };
        if self.spans.back().is_none_or(|span| span.entry != first)
            || self.overlap_declined == Some(next)
        {
            return;
        }
        let rate = u64::from(stream_rate);
        let total = u64::from(duration_ms) * rate / 1000;
        let mut wanted = (u64::from(fade_ms) * rate / 1000).min(total / 2);
        // A short next song is not faded over its whole length either: it would run out inside the fade.
        if let Some(next_ms) = self.pending[1].duration_ms {
            wanted = wanted.min(u64::from(next_ms) * rate / 1000 / 2);
        }
        let remaining = total.saturating_sub(self.fed);
        if remaining > wanted {
            return;
        }
        let frames = wanted.min(remaining);
        if frames < FADE_MIN.as_millis() as u64 * rate / 1000 {
            self.overlap_declined = Some(next);
            return;
        }
        // Only a song the open stream carries as it is can be mixed in: one that needs another rate or depth waits for the
        // stream to be reopened, as it always did.
        let next_rate = self.pending[1].decoder.probe_rate();
        // Its first packet was damaged: the one after it is tried with the next block, and the fade gets that much shorter.
        if matches!(next_rate, Ok(None)) && !self.pending[1].decoder.at_eof() {
            return;
        }
        let next_bits = self.pending[1].decoder.bits();
        let same_stream = match (&next_rate, &self.stream, &self.stream_request) {
            (Ok(Some(rate)), Some(stream), Some(active)) => {
                stream.carries(active, *rate, next_bits)
            }
            (Ok(Some(_)), _, _) => true,
            _ => false,
        };
        if !same_stream {
            self.overlap_declined = Some(next);
            return;
        }
        let output = span_output(self.stream.as_ref(), format, &mut self.pending[1]);
        // The first song ends where the fade starts and the next one begins there, so both are announced together.
        if let Some(span) = self.spans.back_mut() {
            span.end = Some(self.written);
        }
        self.spans.push_back(Span {
            entry: next,
            start: self.written,
            end: None,
            failure: None,
            position_ms: 0,
            started: false,
            output,
            mix_end: Some(self.written + frames),
        });
        self.overlap = Some(Overlap {
            fade: Fade::new(frames),
            end: frames,
            done: 0,
            next: Vec::new(),
            cursor: 0,
            next_finished: false,
            first_ended: None,
            next_ended: None,
            levels: None,
        });
    }

    /// Mixes the end of the first song with the start of the next into the output. Returns true once the fade is over and
    /// the next song plays on alone, false while it waits for room in the output or for the decoders.
    fn run_overlap(&mut self) -> bool {
        let Some(mut overlap) = self.overlap.take() else {
            return true;
        };
        let Some(pipe) = self.pipe.as_mut() else {
            self.overlap = Some(overlap);
            return false;
        };
        let format = pipe.format;
        let channels = format.channels;
        let mode = self.controls.sound.mode();
        let (first, rest) = self.pending.make_contiguous().split_at_mut(1);
        let (first, next) = (&mut first[0], &mut rest[0]);
        let norm_first = first
            .settling
            .norm(&first.tags, first.key.as_ref(), &self.analyzer, mode);
        let norm_next = next
            .settling
            .norm(&next.tags, next.key.as_ref(), &self.analyzer, mode);
        // The output eases its own gain toward the one it is told, so it is told one that moves from the first song's to the
        // next one's with the fade, and each song is scaled to keep its own gain over that (see `Levels`).
        let targets = (gain_of(norm_first, mode), gain_of(norm_next, mode));
        let eases = (
            loudness_ease(norm_first.late, format.rate),
            loudness_ease(norm_next.late, format.rate),
        );
        let mut levels = overlap
            .levels
            .take()
            .unwrap_or_else(|| Levels::new(targets.0, targets.1));
        let release = (u64::from(format.rate) * FADE_RELEASE.as_millis() as u64 / 1000).max(1);
        let space = pipe.ring.slots();
        let mut pushed = 0;
        let mut mixed = [0.0_f32; MAX_CHANNELS];
        while pushed < space && overlap.done < overlap.end {
            if self.sample_cursor == self.samples.len() && !self.decoder_finished {
                match first.decoder.read(format, &mut self.samples) {
                    Ok(done) => self.decoder_finished = done,
                    Err(_) => {
                        // A song that cannot be read to its end is treated as ended there.
                        self.samples.clear();
                        self.decoder_finished = true;
                    }
                }
                self.sample_cursor = 0;
                if self.samples.is_empty() && !self.decoder_finished {
                    break;
                }
            }
            if overlap.cursor == overlap.next.len() && !overlap.next_finished {
                match next.decoder.read(format, &mut overlap.next) {
                    Ok(done) => overlap.next_finished = done,
                    Err(reason) => {
                        overlap.next.clear();
                        overlap.next_finished = true;
                        if let Some(span) = self.spans.back_mut() {
                            span.failure = Some(reason);
                        }
                    }
                }
                overlap.cursor = 0;
                if overlap.next.is_empty() && !overlap.next_finished {
                    break;
                }
            }
            let first_has = self.sample_cursor < self.samples.len();
            let next_has = overlap.cursor < overlap.next.len();
            let (mut first_gain, mut next_gain) = overlap.fade.gains(overlap.done);
            let scaled;
            if !next_has {
                // The next song ended inside the fade. What is left of the first one is not cut dead: it fades out over a
                // few milliseconds, at the output gain the last mixed frame had.
                if !first_has {
                    overlap.end = overlap.done;
                    break;
                }
                let (at, level) = *overlap.next_ended.get_or_insert((overlap.done, first_gain));
                let into = overlap.done - at;
                if into >= release {
                    overlap.end = overlap.done;
                    break;
                }
                first_gain = level * (1.0 - into as f32 / release as f32);
                next_gain = 0.0;
                scaled = levels.hold();
            } else {
                if !first_has {
                    let (at, level) = *overlap.first_ended.get_or_insert((overlap.done, next_gain));
                    let into = overlap.done - at;
                    if into >= release {
                        overlap.end = overlap.done;
                        break;
                    }
                    first_gain = 0.0;
                    next_gain = level + (1.0 - level) * (into as f32 / release as f32);
                }
                scaled = levels.step(targets, eases, next_gain);
            }
            let incoming = if next_has {
                &overlap.next[overlap.cursor..overlap.cursor + channels]
            } else {
                &[]
            };
            mix_with(
                first_gain,
                next_gain * scaled.next,
                first_has.then(|| &self.samples[self.sample_cursor..self.sample_cursor + channels]),
                scaled.first,
                incoming,
                &mut mixed[..channels],
            );
            // A mixed frame is not either file's own samples, so it is never exact: the 16-bit exclusive output dithers it.
            let gains = Norm {
                track: scaled.output,
                album: scaled.output,
                late: false,
                ..norm_next
            };
            let frame = Frame::new(self.generation, self.written + 1, &mixed[..channels], gains)
                .exact16(false);
            if pipe.ring.push(frame).is_err() {
                break;
            }
            measure(
                &mut self.meter,
                format.rate,
                &mixed[..channels],
                self.written + 1,
            );
            if first_has {
                self.sample_cursor += channels;
            }
            if next_has {
                overlap.cursor += channels;
            }
            overlap.done += 1;
            self.written += 1;
            pushed += 1;
        }
        overlap.levels = Some(levels);
        if overlap.done < overlap.end {
            self.overlap = Some(overlap);
            return false;
        }
        // The fade is over: the first song is finished with and the next one plays on from where the mix left it.
        if let Some(span) = self.spans.back_mut()
            && span.mix_end.is_some()
        {
            span.mix_end = Some(self.written);
        }
        self.pending.pop_front();
        self.samples = overlap.next;
        self.sample_cursor = overlap.cursor;
        self.decoder_finished = overlap.next_finished;
        self.fed = overlap.done;
        true
    }

    fn decode_failed(&mut self, entry: EntryId, reason: UnavailableReason) {
        self.samples.clear();
        self.sample_cursor = 0;
        self.decoder_finished = false;
        if self.current == Some(entry) {
            self.flush();
            self.fail(reason);
        } else {
            self.pending.pop_front();
            if let Some(span) = self.spans.back_mut().filter(|span| span.entry == entry) {
                if span.start < self.written {
                    // Some audio from this occurrence is already queued. Let the
                    // listener hear it, then fail that occurrence at its boundary.
                    span.end = Some(self.written);
                    span.failure = Some(reason);
                    self.pending.clear();
                    return;
                }
                self.spans.pop_back();
            }
            if let Some(window) = &self.window {
                self.report(PlayerReport::Rejected {
                    rev: window.rev,
                    entry,
                    reason,
                });
            }
        }
    }

    /// Keeps [`Controls::playhead`] up to date: a new position when a block was heard, and the play state when it changed.
    fn publish_playhead(&self, heard_at: Option<Instant>, now: Instant) {
        let started = self
            .spans
            .front()
            .filter(|span| span.started && Some(span.entry) == self.current);
        let mut slot = self
            .controls
            .playhead
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(entry) = started.map(|span| span.entry) else {
            *slot = None;
            return;
        };
        let at = match (*slot, heard_at) {
            (_, Some(at)) => at,
            (Some(kept), None) if kept.entry == entry && kept.playing == self.playing => return,
            // Paused or resumed with nothing new heard: the position stands from now.
            _ => now,
        };
        *slot = Some(banana_playback::Playhead {
            entry,
            position_ms: self.position_ms,
            at,
            playing: self.playing,
        });
    }

    fn observe(&mut self) {
        let Some(pipe) = &self.pipe else { return };
        let now = Instant::now();
        let (submitted, due) = pipe.progress.read();
        if submitted > self.submitted {
            self.submitted = submitted;
            self.latency.push_back((due, submitted));
        }
        let mut heard_at = None;
        while self.latency.front().is_some_and(|(due, _)| *due <= now) {
            if let Some((due, played)) = self.latency.pop_front() {
                self.played = played;
                heard_at = Some(due);
            }
        }
        let rate = u64::from(pipe.format.rate);
        // Switched off in the middle of a fade, the mix plays out, but nothing on screen follows it any more.
        let crossfade = self.controls.sound.crossfade_ms() > 0;
        while let Some(span) = self.spans.front_mut() {
            let entry = span.entry;
            let frames = self
                .played
                .min(span.end.unwrap_or(u64::MAX))
                .saturating_sub(span.start);
            if frames > 0 {
                self.current = Some(entry);
                self.position_ms = span.position_ms.saturating_add(
                    (frames.saturating_mul(1000) / rate).min(u64::from(u32::MAX)) as u32,
                );
                if !span.started {
                    span.started = true;
                    if let Some(settings) = &self.output_settings {
                        settings.lock().unwrap().info.path = span.output;
                    }
                    self.last_position = span.start;
                    if !crossfade {
                        span.mix_end = None;
                    }
                    if let Some(end) = span.mix_end {
                        let frames = end.saturating_sub(span.start);
                        let _ = self.reports.send(PlayerReport::Crossfade {
                            entry,
                            duration_ms: (frames.saturating_mul(1000) / rate)
                                .min(u64::from(u32::MAX))
                                as u32,
                        });
                    }
                    if self.continuing.take() != Some(entry) {
                        let _ = self.reports.send(PlayerReport::Started { entry });
                    }
                }
                if span
                    .mix_end
                    .is_some_and(|end| !crossfade || self.played >= end)
                {
                    span.mix_end = None;
                    let _ = self.reports.send(PlayerReport::Crossfade {
                        entry,
                        duration_ms: 0,
                    });
                }
            }
            if span.end.is_some_and(|end| self.played >= end) && (frames > 0 || self.playing) {
                let failure = span.failure;
                self.spans.pop_front();
                if let Some(reason) = failure {
                    self.flush();
                    self.fail(reason);
                    break;
                }
                self.report(PlayerReport::Ended { entry });
            } else {
                break;
            }
        }
        self.publish_playhead(heard_at, now);
        let interval = rate * POSITION_INTERVAL.as_millis() as u64 / 1000;
        let intervals = self.played.saturating_sub(self.last_position) / interval;
        if self.playing
            && intervals > 0
            && let Some(span) = self.spans.front().filter(|span| span.started)
        {
            self.report(PlayerReport::Position {
                entry: span.entry,
                position_ms: self.position_ms,
            });
            self.last_position += intervals * interval;
        }
        // The newest measured block that has been heard; nothing while paused or between songs.
        let heard = self.meter.as_mut().and_then(|meter| meter.due(self.played));
        if !self.playing || self.spans.is_empty() {
            self.controls.levels.store(0, Ordering::Relaxed);
        } else if let Some(levels) = heard {
            self.controls
                .levels
                .store(meter::pack(levels), Ordering::Relaxed);
        }
    }
}

/// Measures a frame that went to the output, the one that ends at frame `written`.
fn measure(meter: &mut Option<Meter>, rate: u32, frame: &[f32], written: u64) {
    if meter.as_ref().is_none_or(|meter| meter.rate() != rate) {
        *meter = Some(Meter::new(rate));
    }
    if let Some(meter) = meter {
        meter.push(frame, written);
    }
}

/// Where a song's audio reaches the device, when the output is a real stream.
fn span_output(
    stream: Option<&LiveStream>,
    format: output::Format,
    slot: &mut Slot,
) -> Option<OutputPath> {
    let stream = stream?;
    let source_rate = slot.decoder.probe_rate().ok().flatten()?;
    Some(OutputPath {
        entry: slot.entry,
        source_rate,
        stream_rate: format.rate,
        used_system_fallback: stream.fallback,
        source_bits: slot.decoder.bits(),
        source_channels: slot
            .decoder
            .channels()
            .and_then(|count| u16::try_from(count).ok()),
        stream_channels: u16::try_from(format.channels).unwrap_or(u16::MAX),
        mode: if stream.is_exclusive() {
            OutputMode::Exclusive
        } else {
            OutputMode::Shared
        },
        stream_bits: stream.exclusive.map(|samples| samples.bits),
        stream_float: stream.exclusive.is_some_and(|samples| samples.float),
        exclusive_refused: stream.refused,
    })
}

/// The gain the output applies to a song with these loudness gains, for the mode in use.
fn gain_of(norm: Norm, mode: Normalization) -> f32 {
    match mode {
        Normalization::Off => 1.0,
        Normalization::Track => norm.track,
        Normalization::Album => norm.album,
    }
}

pub(crate) use banana_core::sound::listener_level as volume;
