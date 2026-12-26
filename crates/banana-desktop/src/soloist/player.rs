//! Playing one Banana song at a time through Soloist. Takes the same player commands as `addons/playback.rs` and gives
//! the same reports, so the router can't tell the two apart.
//!
//! Soloist has no "song ended" event. A song has ended when Soloist goes idle, or when it moves on to another song.
//! In the second case it is paused at once, so a song Spotify picked by itself (autoplay) is never heard. When another
//! device takes over, the song shows as paused and Banana doesn't take it back by itself.
//!
//! Soloist has a repeat of its own, which can still be on from another player of the same Spotify account. Banana plays one
//! song at a time and repeats by itself, so Soloist's goes off while Banana's song plays.

use super::protocol::{Command, Event, Item, Position, Repeat, Status};
use crate::addons::PLAY_TIMEOUT;
use banana_core::ids::{EntryId, TrackIdentity};
use banana_core::player::{
    PlayerCommand, PlayerReport, PlayerWindow, UnavailableReason, WindowRev,
};
use std::time::{Duration, Instant};

/// How often the position is reported while a song plays. Soloist sends it only now and then.
pub const POSITION_EVERY: Duration = Duration::from_secs(1);
/// How long after an error the song is asked for once more. `activate` is only under way when `play` follows it.
pub const ASK_AGAIN_AFTER: Duration = Duration::from_secs(1);
/// Spotify can play a song under another URI than the asked one, when the asked one has moved. It is taken as ours when
/// its length is this close.
const SAME_LENGTH_MS: u32 = 2_000;
/// How long a pause that nobody asked for in Banana has to last. At the end of a song Soloist may say `paused` just before
/// it goes idle or on to the next song, and the queue must go on then.
pub const PAUSE_SETTLES: Duration = Duration::from_millis(700);
/// A song back by at least half its length from its last seconds (within [`NEAR_END_MS`] of its end) was started again
/// by Spotify, not by Banana. Soloist reports the place only now and then, so the first report may come well into the song.
const NEAR_END_MS: u32 = 5_000;
/// How long after a seek from Banana a report may still tell the place from before it.
const SEEK_REPORTS_MS: i64 = 3_000;
/// Events logged for one song. The first ones tell whether it started.
const MAX_NOTES: u8 = 30;

/// What the player sends its commands through: Soloist's connection, or a list in tests.
pub trait Remote {
    /// False when there is no connection to send it on.
    fn send(&mut self, command: &Command) -> bool;
}

impl Remote for super::Soloist {
    fn send(&mut self, command: &Command) -> bool {
        Self::send(self, command)
    }
}

/// The Spotify URI for a Spotify add-on track id: `spotify:track:<id>`, or the bare 22-character id.
pub fn track_uri(id: &str) -> Option<String> {
    let bare = id.strip_prefix("spotify:track:").unwrap_or(id);
    (bare.len() == 22 && bare.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| format!("spotify:track:{bare}"))
}

/// The song in the player's hands.
struct Play {
    entry: EntryId,
    rev: WindowRev,
    /// What Banana asks for.
    uri: String,
    /// The URI Soloist plays it under, when that is another one.
    moved_uri: Option<String>,
    /// How long the queue says the song is.
    listed_ms: Option<u32>,
    /// What Soloist played before the song was asked for.
    before: Option<String>,
    /// `activate` went out with this song.
    activating: bool,
    /// Soloist answered with an error, and the song was asked for once more.
    asked_again: bool,
    /// When to ask once more.
    ask_again_at: Option<Instant>,
    notes: u8,
    /// The queue wants sound.
    playing: bool,
    position_ms: u32,
    duration_ms: Option<u32>,
    /// `play` with the URI went out. Unset again when another device took over, so the next play starts it anew.
    sent: bool,
    /// Soloist said this song is its current one. Until then, what it says is about the song before.
    current: bool,
    /// `Started` was reported and nothing paused or ended it since.
    started: bool,
    /// The song played at some point.
    played: bool,
    ended: bool,
    /// Since when Soloist says that it is paused, while the queue wants sound.
    pausing: Option<Instant>,
    /// A play that should be playing and has not said so by then failed. Unset while paused or ended.
    answer_by: Option<Instant>,
    /// Where to seek once the song plays: Soloist starts a song from its beginning.
    seek_on_start: Option<u32>,
    /// When Banana last sent a seek, in Unix ms: a report from before it may still come.
    seek_sent_ms: Option<i64>,
    /// Where the song was when Banana sent that seek.
    seek_from_ms: u32,
    /// Where the song was at a wall-clock moment, for the position between Soloist's rare reports.
    anchor: Option<Position>,
    reported_at: Option<Instant>,
    /// Soloist's repeat was looked at when the song started, and turned off once more when it came on later.
    repeat_checked: bool,
    repeat_again: bool,
}

/// Banana's player for Soloist.
#[derive(Default)]
pub struct SoloistPlayer {
    play: Option<Play>,
    volume: u8,
    /// `activate` went out since Soloist started or another device took over.
    activated: bool,
    /// Soloist said it is the active device since then.
    active: bool,
    /// The last song Soloist named.
    last_item: Option<String>,
    /// Soloist's own repeat, as it last said.
    repeat: Option<Repeat>,
    log: super::Notes,
    reports: Vec<PlayerReport>,
}

impl std::fmt::Debug for SoloistPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoloistPlayer")
            .field("playing", &self.play.as_ref().map(|play| play.playing))
            .finish_non_exhaustive()
    }
}

impl SoloistPlayer {
    pub fn new(volume: u8) -> Self {
        Self {
            volume: volume.min(100),
            ..Self::default()
        }
    }

    pub(crate) fn logging_to(mut self, log: super::Notes) -> Self {
        self.log = log;
        self
    }

    /// The entry it holds, if any.
    pub fn entry(&self) -> Option<EntryId> {
        self.play.as_ref().map(|play| play.entry)
    }

    /// Whether the queue wants its song to be heard now.
    pub fn is_playing(&self) -> bool {
        self.play
            .as_ref()
            .is_some_and(|play| play.playing && !play.ended)
    }

    /// Where a paused song stands.
    pub fn position_ms(&self) -> u32 {
        self.play.as_ref().map_or(0, |play| play.position_ms)
    }

    /// Where the song is at `now_ms`, also between two reports of a playing one.
    pub fn place_ms(&self, now_ms: i64) -> u32 {
        self.position_now(now_ms)
    }

    /// The volume Banana wants, 0 to 100.
    pub fn volume(&self) -> u8 {
        self.volume
    }

    /// What happened to the entry since the last call.
    pub fn take_reports(&mut self) -> Vec<PlayerReport> {
        std::mem::take(&mut self.reports)
    }

    /// One player command.
    pub fn player(
        &mut self,
        command: &PlayerCommand,
        remote: &mut dyn Remote,
        now: Instant,
        now_ms: i64,
    ) {
        match command {
            PlayerCommand::LoadWindow(window) => self.load(window, false, remote, now),
            PlayerCommand::Play => {
                let Some(play) = &mut self.play else {
                    return;
                };
                play.playing = true;
                if play.sent && !play.ended {
                    // A song that plays already may hear nothing new from Soloist: no deadline for it.
                    if !play.started {
                        play.answer_by = Some(now + PLAY_TIMEOUT);
                    }
                    if !remote.send(&Command::Play(None)) {
                        self.fail(remote);
                    }
                } else {
                    self.begin(remote, now);
                }
            }
            PlayerCommand::Pause => {
                let position_ms = self.position_now(now_ms);
                if let Some(play) = &mut self.play {
                    play.playing = false;
                    play.pausing = None;
                    play.started = false;
                    play.answer_by = None;
                    if play.played {
                        play.position_ms = position_ms;
                    }
                    play.anchor = None;
                    if play.sent && !play.ended {
                        remote.send(&Command::Pause);
                    }
                }
            }
            &PlayerCommand::Seek { position_ms } => {
                let from = self.position_now(now_ms);
                if let Some(play) = &mut self.play {
                    play.position_ms = position_ms;
                    if play.sent && !play.ended {
                        if play.played {
                            play.anchor = Some(Position {
                                speed: if play.started { 1.0 } else { 0.0 },
                                ..still(u64::from(position_ms), now_ms)
                            });
                            remote.send(&Command::Seek(position_ms));
                            play.seek_sent_ms = Some(now_ms);
                            play.seek_from_ms = from;
                        } else {
                            play.seek_on_start = Some(position_ms);
                        }
                    }
                }
            }
            &PlayerCommand::SetVolume { percent, muted } => {
                self.volume = if muted { 0 } else { percent.min(100) };
                if self.play.as_ref().is_some_and(|play| play.sent) {
                    remote.send(&Command::SetVolume(self.volume));
                }
            }
            PlayerCommand::ResetSession => self.stop(remote),
        }
    }

    /// Takes `window` over from the add-on, which refused its song. The router already has `Accepted` for it.
    pub fn take_over(&mut self, window: &PlayerWindow, remote: &mut dyn Remote, now: Instant) {
        self.load(window, true, remote, now);
    }

    fn load(
        &mut self,
        window: &PlayerWindow,
        taken_over: bool,
        remote: &mut dyn Remote,
        now: Instant,
    ) {
        let Some((entry, id, listed_ms)) =
            window
                .current
                .as_ref()
                .and_then(|slot| match &slot.track.identity {
                    TrackIdentity::Addon(track) => {
                        Some((slot.entry, track.id(), slot.track.duration_ms))
                    }
                    _ => None,
                })
        else {
            self.stop(remote);
            return;
        };
        // The same entry again is a queue change around it: playing and position follow their own commands.
        if let Some(play) = &mut self.play
            && play.entry == entry
            && !play.ended
            && !taken_over
        {
            play.rev = window.rev;
            return;
        }
        self.stop(remote);
        let Some(uri) = track_uri(id) else {
            self.log.line("song failed: not a Spotify track id");
            self.reports.push(PlayerReport::Failed {
                entry,
                reason: UnavailableReason::AddonUnavailable,
            });
            return;
        };
        self.play = Some(Play {
            entry,
            rev: window.rev,
            uri,
            moved_uri: None,
            listed_ms,
            before: None,
            activating: false,
            asked_again: false,
            ask_again_at: None,
            notes: 0,
            playing: window.playing,
            position_ms: window.position_ms,
            duration_ms: None,
            sent: false,
            current: false,
            started: false,
            played: false,
            ended: false,
            pausing: None,
            answer_by: None,
            seek_on_start: None,
            seek_sent_ms: None,
            seek_from_ms: 0,
            anchor: None,
            reported_at: None,
            repeat_checked: false,
            repeat_again: false,
        });
        if !taken_over {
            self.reports.push(PlayerReport::Accepted {
                rev: window.rev,
                entry,
            });
        }
        if window.playing {
            self.begin(remote, now);
        }
    }

    /// Makes Soloist the active device once, sets the volume and starts the song.
    fn begin(&mut self, remote: &mut dyn Remote, now: Instant) {
        let volume = self.volume;
        let activate = !self.activated;
        let Some(play) = &mut self.play else {
            return;
        };
        play.sent = true;
        play.current = false;
        play.started = false;
        play.played = false;
        play.ended = false;
        play.pausing = None;
        play.anchor = None;
        play.moved_uri = None;
        play.before.clone_from(&self.last_item);
        play.activating = activate;
        play.ask_again_at = None;
        play.repeat_checked = false;
        play.repeat_again = false;
        play.seek_on_start = (play.position_ms > 0).then_some(play.position_ms);
        play.answer_by = Some(now + PLAY_TIMEOUT);
        let uri = play.uri.clone();
        let sent = (!activate || remote.send(&Command::Activate))
            && remote.send(&Command::SetVolume(volume))
            && remote.send(&Command::Play(Some(uri)));
        self.activated = true;
        if activate {
            self.active = false;
        }
        self.log
            .line(&format!("asked to play sent={sent} activate={activate}"));
        if !sent {
            self.fail(remote);
        }
    }

    /// What Soloist said, in order. `now_ms` is Unix time in milliseconds.
    pub fn heard(
        &mut self,
        events: Vec<Event>,
        remote: &mut dyn Remote,
        now: Instant,
        now_ms: i64,
    ) {
        for event in events {
            self.note_event(&event);
            match event {
                Event::State {
                    status,
                    item,
                    position,
                    is_active,
                    repeat,
                } => {
                    // A snapshot can be older than what started the song. Once Soloist has been the active device, or
                    // before the song plays, it says that Soloist is not.
                    let played = self.play.as_ref().is_some_and(|play| play.played);
                    if is_active == Some(false) && (self.active || !played) {
                        self.inactive(remote, now, now_ms);
                        continue;
                    }
                    self.active |= is_active == Some(true);
                    // Before the status, so that a song that starts knows it.
                    self.repeat(repeat, remote);
                    if let Some(item) = item {
                        self.item(&item, remote);
                    }
                    if let Some(position) = position {
                        self.position(position, remote, now_ms);
                    }
                    self.status(status, remote, now, now_ms);
                }
                Event::TrackChanged(Some(item)) => self.item(&item, remote),
                Event::PlaybackChanged(status) => self.status(status, remote, now, now_ms),
                Event::PositionSync(position) => self.position(position, remote, now_ms),
                Event::DeviceChanged { is_active: false } => self.inactive(remote, now, now_ms),
                Event::DeviceChanged { is_active: true } => self.active = true,
                Event::OptionsChanged(repeat) => self.repeat(repeat, remote),
                Event::Error => self.error(remote, now),
                _ => {}
            }
        }
    }

    /// Logs what kind of event came and whether its song is ours, never which song.
    fn note_event(&mut self, event: &Event) {
        let Some(play) = &mut self.play else {
            return;
        };
        let song = |item: &Option<Item>| match item {
            None => "none",
            Some(item) if item.uri == play.uri => "asked",
            Some(item) if play.moved(item) => "same_length",
            Some(_) => "other",
        };
        let line = match event {
            Event::State {
                status,
                item,
                is_active,
                repeat,
                ..
            } => format!(
                "playback_state status={status:?} song={} active={is_active:?} repeat={}",
                song(item),
                Repeat::word(*repeat)
            ),
            Event::OptionsChanged(repeat) => {
                format!("options_changed repeat={}", Repeat::word(*repeat))
            }
            Event::TrackChanged(item) => format!("track_changed song={}", song(item)),
            Event::PlaybackChanged(status) => format!("playback_changed status={status:?}"),
            Event::DeviceChanged { is_active } => format!("device_changed active={is_active}"),
            Event::Error => "error".to_owned(),
            _ => return,
        };
        if play.notes < MAX_NOTES {
            play.notes += 1;
            self.log.line(&format!("heard {line}"));
        }
    }

    /// Soloist's own repeat. Turned on while the song plays, it goes off again, once for a song: somebody who turns it on
    /// again wins until the next one. Not while another device plays, whose repeat is its own.
    fn repeat(&mut self, repeat: Option<Repeat>, remote: &mut dyn Remote) {
        let Some(repeat) = repeat else {
            return;
        };
        // The same again is no news.
        if self.repeat.replace(repeat) != Some(repeat)
            && repeat != Repeat::Off
            && let Some(play) = &mut self.play
            && play.started
            && !std::mem::replace(&mut play.repeat_again, true)
        {
            self.repeat_off(remote);
        }
    }

    /// Turns Soloist's repeat off, unless it said that it is. Only once the song plays: an error to a command before that
    /// would count as a refused song.
    fn repeat_off(&mut self, remote: &mut dyn Remote) {
        if self.repeat == Some(Repeat::Off) {
            return;
        }
        let sent = remote.send(&Command::RepeatTrackOff) && remote.send(&Command::RepeatContextOff);
        self.log.line(&format!(
            "asked to turn soloist's repeat off sent={sent} was={}",
            Repeat::word(self.repeat)
        ));
    }

    /// A refused command. Which one is not said, so the song is asked for once more before it fails.
    fn error(&mut self, remote: &mut dyn Remote, now: Instant) {
        let Some(play) = &mut self.play else {
            return;
        };
        if !play.sent || play.played || play.ended || play.ask_again_at.is_some() {
            return;
        }
        if std::mem::replace(&mut play.asked_again, true) {
            self.log.line("song failed: refused twice");
            self.fail(remote);
        } else {
            play.ask_again_at = Some(now + ASK_AGAIN_AFTER);
        }
    }

    /// Soloist's current song.
    fn item(&mut self, item: &Item, remote: &mut dyn Remote) {
        self.last_item = Some(item.uri.clone());
        let Some(play) = &mut self.play else {
            return;
        };
        if !play.sent || play.ended {
            return;
        }
        if item.uri == play.uri {
            play.moved_uri = None;
        } else if !play.current && play.moved(item) {
            play.moved_uri = Some(item.uri.clone());
        }
        if item.uri == play.uri || play.moved_uri.as_ref() == Some(&item.uri) {
            play.current = true;
            if let Some(duration_ms) = item.duration_ms
                && play.duration_ms != Some(duration_ms)
            {
                play.duration_ms = Some(duration_ms);
                let entry = play.entry;
                self.reports
                    .push(PlayerReport::Duration { entry, duration_ms });
            }
        } else if play.current {
            // Soloist went on by itself: the song has ended. Stop the next one before it is heard.
            remote.send(&Command::Pause);
            self.end();
        }
        // Another song before ours became current is the one before still going: it is ours soon.
    }

    fn status(&mut self, status: Status, remote: &mut dyn Remote, now: Instant, now_ms: i64) {
        let Some(play) = &mut self.play else {
            return;
        };
        if !play.current || play.ended {
            return;
        }
        let entry = play.entry;
        match status {
            Status::Playing if play.playing => {
                play.answer_by = None;
                play.ask_again_at = None;
                play.played = true;
                if play.pausing.take().is_some()
                    && let Some(anchor) = &mut play.anchor
                {
                    // It goes on from where it stood.
                    *anchor = Position {
                        speed: 1.0,
                        ..still(anchor.at(now_ms), now_ms)
                    };
                }
                if !std::mem::replace(&mut play.started, true) {
                    let from = play.seek_on_start.take();
                    let position_ms = from.unwrap_or(play.position_ms);
                    play.position_ms = position_ms;
                    play.anchor = Some(Position {
                        speed: 1.0,
                        ..still(u64::from(position_ms), now_ms)
                    });
                    play.reported_at = Some(now);
                    if let Some(from) = from {
                        remote.send(&Command::Seek(from));
                        play.seek_sent_ms = Some(now_ms);
                        play.seek_from_ms = 0;
                    }
                    self.log.line("song started");
                    self.reports.push(PlayerReport::Started { entry });
                    self.reports
                        .push(PlayerReport::Position { entry, position_ms });
                    if !std::mem::replace(&mut play.repeat_checked, true) {
                        self.repeat_off(remote);
                    }
                }
            }
            Status::Playing => {
                // Sound that started before a pause reached Soloist: pause it again.
                remote.send(&Command::Pause);
            }
            Status::Paused => {
                // While the queue wants sound, a pause before the start is Soloist getting there.
                if !play.playing {
                    let position_ms = self.position_now(now_ms);
                    self.pause_shown(position_ms);
                } else if play.started && play.pausing.is_none() {
                    play.pausing = Some(now);
                    let position_ms = self.position_now(now_ms);
                    if let Some(play) = &mut self.play {
                        play.anchor = Some(still(u64::from(position_ms), now_ms));
                    }
                }
            }
            Status::Idle if play.played => self.end(),
            _ => {}
        }
    }

    fn position(&mut self, position: Position, remote: &mut dyn Remote, now_ms: i64) {
        let was = self.position_now(now_ms);
        let Some(play) = &mut self.play else {
            return;
        };
        if !play.current || play.ended {
            return;
        }
        // Spotify started the same song again by itself (its own repeat, which Banana's Repeat doesn't change): the song
        // has ended, and the queue goes on. A seek Banana asked for moved `was` with it, so it never looks like this.
        let back_at = position.at(now_ms);
        if play.started
            && let Some(duration_ms) = play.duration_ms.or(play.listed_ms)
            && was.saturating_add(NEAR_END_MS) >= duration_ms
            // Back by at least half the song: in a song of a few seconds, its last seconds and its first ones overlap.
            && back_at.saturating_add(u64::from(duration_ms / 2)) < u64::from(was)
            // Not a report from before a seek Banana sent just now.
            && play
                .seek_sent_ms
                .is_none_or(|sent| now_ms.saturating_sub(sent) >= SEEK_REPORTS_MS)
        {
            self.log
                .line("song ended: spotify started it again by itself");
            remote.send(&Command::Pause);
            self.end();
            return;
        }
        // A report from before a seek Banana sent just now tells the old place: the time would jump there and back.
        if let Some(since) = play
            .seek_sent_ms
            .map(|sent| now_ms.saturating_sub(sent))
            .filter(|since| (0..SEEK_REPORTS_MS).contains(since))
        {
            let old = u64::from(play.seek_from_ms).saturating_add(since.unsigned_abs());
            if back_at.abs_diff(old) < back_at.abs_diff(u64::from(was)) {
                return;
            }
        }
        play.anchor = Some(position);
        if play.started {
            let position_ms = clamp(position.at(now_ms), play.duration_ms);
            play.position_ms = position_ms;
            let entry = play.entry;
            self.reports
                .push(PlayerReport::Position { entry, position_ms });
        }
    }

    /// Soloist is not the active device. For a song that plays, another device took over. Before that, it is about the
    /// time before the song was asked for: `activate` is still under way, or it is needed after all.
    fn inactive(&mut self, remote: &mut dyn Remote, now: Instant, now_ms: i64) {
        match &mut self.play {
            Some(play) if play.sent && !play.ended && !play.played => {
                if play.activating {
                    return;
                }
                self.activated = false;
                if play.playing {
                    self.begin(remote, now);
                } else {
                    play.sent = false;
                }
            }
            _ => self.taken_over(now_ms),
        }
    }

    /// Another device became the active one. Shows paused; Banana does not take playback back.
    fn taken_over(&mut self, now_ms: i64) {
        self.activated = false;
        self.active = false;
        let position_ms = self.position_now(now_ms);
        let Some(play) = &mut self.play else {
            return;
        };
        if !play.sent || play.ended {
            return;
        }
        // The next play starts the song again here, where it was.
        play.sent = false;
        play.current = false;
        self.log.line("another device took over");
        self.pause_shown(position_ms);
    }

    fn pause_shown(&mut self, position_ms: u32) {
        let Some(play) = &mut self.play else {
            return;
        };
        // The queue still wants sound: nobody pressed Pause in Banana.
        let elsewhere = std::mem::replace(&mut play.playing, false);
        play.pausing = None;
        play.started = false;
        play.answer_by = None;
        play.position_ms = position_ms;
        play.anchor = None;
        let entry = play.entry;
        self.reports.push(if elsewhere {
            PlayerReport::PausedElsewhere { entry, position_ms }
        } else {
            PlayerReport::Paused { entry, position_ms }
        });
    }

    fn end(&mut self) {
        let Some(play) = &mut self.play else {
            return;
        };
        if std::mem::replace(&mut play.ended, true) {
            return;
        }
        play.pausing = None;
        play.started = false;
        play.position_ms = 0;
        play.answer_by = None;
        play.anchor = None;
        let entry = play.entry;
        self.reports.push(PlayerReport::Ended { entry });
    }

    fn position_now(&self, now_ms: i64) -> u32 {
        self.play.as_ref().map_or(0, |play| match &play.anchor {
            Some(anchor) => clamp(anchor.at(now_ms), play.duration_ms),
            None => play.position_ms,
        })
    }

    /// Fails a song that didn't start in time, and reports the position once a second while one plays.
    pub fn tick(&mut self, remote: &mut dyn Remote, now: Instant, now_ms: i64) {
        let Some(play) = &mut self.play else {
            return;
        };
        if play.ask_again_at.is_some_and(|at| now >= at) {
            play.ask_again_at = None;
            self.activated = false;
            if play.playing {
                self.begin(remote, now);
            } else {
                play.sent = false;
            }
            return;
        }
        if play
            .pausing
            .is_some_and(|since| now.saturating_duration_since(since) >= PAUSE_SETTLES)
        {
            let position_ms = self.position_now(now_ms);
            self.pause_shown(position_ms);
            return;
        }
        if play.answer_by.is_some_and(|by| now >= by) {
            self.log
                .line(&format!("song failed: no answer, current={}", play.current));
            self.fail(remote);
            return;
        }
        if play.started
            && play
                .reported_at
                .is_none_or(|at| now.saturating_duration_since(at) >= POSITION_EVERY)
        {
            let position_ms = self.position_now(now_ms);
            if let Some(play) = &mut self.play {
                play.position_ms = position_ms;
                play.reported_at = Some(now);
                let entry = play.entry;
                self.reports
                    .push(PlayerReport::Position { entry, position_ms });
            }
        }
    }

    /// The song can't play here: Soloist went away or refused it.
    pub fn fail(&mut self, remote: &mut dyn Remote) {
        let Some(entry) = self.entry() else {
            return;
        };
        self.stop(remote);
        self.reports.push(PlayerReport::Failed {
            entry,
            reason: UnavailableReason::AddonUnavailable,
        });
    }

    /// Lets go of the song, pausing Soloist if it plays it.
    pub fn stop(&mut self, remote: &mut dyn Remote) {
        if let Some(play) = self.play.take()
            && play.sent
            && !play.ended
        {
            remote.send(&Command::Pause);
        }
    }

    /// Soloist stopped: the next song makes it the active device again.
    pub fn soloist_stopped(&mut self) {
        self.activated = false;
        self.active = false;
        self.last_item = None;
        self.repeat = None;
    }
}

impl Play {
    /// Whether `item` is this song under another URI: as long as the queue says, and not what played before it.
    fn moved(&self, item: &Item) -> bool {
        self.before.as_ref() != Some(&item.uri)
            && self
                .listed_ms
                .zip(item.duration_ms)
                .is_some_and(|(listed, heard)| listed.abs_diff(heard) <= SAME_LENGTH_MS)
    }
}

fn still(position_ms: u64, now_ms: i64) -> Position {
    Position {
        position_ms,
        timestamp_ms: now_ms,
        speed: 0.0,
    }
}

fn clamp(position_ms: u64, duration_ms: Option<u32>) -> u32 {
    let position_ms = u32::try_from(position_ms).unwrap_or(u32::MAX);
    duration_ms.map_or(position_ms, |duration| position_ms.min(duration))
}
