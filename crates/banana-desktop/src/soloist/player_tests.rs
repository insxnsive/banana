//! The Soloist player against recorded commands, and the route against the fake Soloist.

use super::State;
use super::player::{ASK_AGAIN_AFTER, PAUSE_SETTLES};
use super::player::{Remote, SoloistPlayer, track_uri};
use super::protocol::{Command, Event, parse};
use super::route::{AddonPlayer, IDLE_LIMIT, MARK_FILE, SpotifyRoute, TRY_AGAIN};
use super::tests::{
    KEY, Login, Out, Setup, auth_state, fake_soloist, heard, launcher, paired, playing_soloist,
    setup, snapshot, write_port,
};
#[cfg(windows)]
use super::{
    Problem,
    route::{REMOVAL_FILE, ask_removal},
};
use crate::addons::{PLAY_TIMEOUT, SpotifyNews};
use banana_core::ids::{AddonTrackRef, EntryId, TrackIdentity};
use banana_core::player::{
    PlayerCommand, PlayerReport, PlayerWindow, UnavailableReason, WindowRev, WindowSlot,
};
use banana_core::queue::Origin;
use banana_core::session::{Command as QueueCommand, QueueSnapshot};
use banana_core::track::{PlainText, TrackMeta};
use banana_host::{HostMode, Router};
use banana_ipc::Inbound;
use std::thread;
use std::time::{Duration, Instant};

const A: &str = "spotify:track:2JRo0gjbX4GrCqBYdRohoo";
const B: &str = "spotify:track:4uLU6hMCjMI75M1A2tKUQC";
const C: &str = "spotify:track:0VjIjW4GlUZAMYd2vXMi3b";
const NOW_MS: i64 = 1_800_000_000_000;

#[derive(Default)]
struct Sent {
    commands: Vec<Command>,
    down: bool,
}

impl Remote for Sent {
    fn send(&mut self, command: &Command) -> bool {
        if self.down {
            return false;
        }
        self.commands.push(command.clone());
        true
    }
}

impl Sent {
    fn take(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.commands)
    }
}

fn entry(raw: u64) -> EntryId {
    EntryId::from_raw(raw)
}

fn window_with(
    rev: u64,
    raw: u64,
    source: &str,
    id: &str,
    playing: bool,
    position_ms: u32,
) -> PlayerWindow {
    PlayerWindow {
        rev: WindowRev(rev),
        current: Some(WindowSlot {
            entry: entry(raw),
            track: TrackMeta {
                identity: TrackIdentity::Addon(AddonTrackRef::new(source, id).unwrap()),
                library_id: None,
                title: PlainText::sanitize("t"),
                artist: PlainText::sanitize("a"),
                album: None,
                duration_ms: None,
            },
        }),
        next: [None, None],
        playing,
        position_ms,
    }
}

fn window(rev: u64, raw: u64, id: &str, playing: bool) -> PlayerWindow {
    window_with(rev, raw, "spotify", id, playing, 0)
}

fn load(window: PlayerWindow) -> PlayerCommand {
    PlayerCommand::LoadWindow(window)
}

fn events(texts: &[&str]) -> Vec<Event> {
    texts.iter().map(|text| parse(text).unwrap()).collect()
}

fn track(uri: &str) -> String {
    format!(
        r#"{{"type":"track_changed","item":{{"uri":"{uri}","decorations":{{"playback":{{"duration_ms":200000}}}}}}}}"#
    )
}

fn status(status: &str) -> String {
    format!(r#"{{"type":"playback_changed","status":"{status}"}}"#)
}

/// A player that plays `A` as entry 1, started, with the commands and reports so far taken.
fn playing_a() -> (SoloistPlayer, Sent, Instant) {
    let mut player = SoloistPlayer::new(70);
    let mut sent = Sent::default();
    let now = Instant::now();
    player.player(&load(window(1, 1, A, true)), &mut sent, now, NOW_MS);
    player.heard(
        events(&[&track(A), &status("playing")]),
        &mut sent,
        now,
        NOW_MS,
    );
    sent.take();
    player.take_reports();
    (player, sent, now)
}

#[test]
fn the_first_song_activates_soloist_sets_the_volume_and_plays_the_uri() {
    let mut player = SoloistPlayer::new(70);
    let mut sent = Sent::default();
    let now = Instant::now();
    player.player(&load(window(1, 1, A, true)), &mut sent, now, NOW_MS);
    assert_eq!(
        sent.take(),
        [
            Command::Activate,
            Command::SetVolume(70),
            Command::Play(Some(A.into()))
        ]
    );
    assert_eq!(
        player.take_reports(),
        [PlayerReport::Accepted {
            rev: WindowRev(1),
            entry: entry(1)
        }]
    );
    player.heard(
        events(&[&track(A), &status("playing")]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(
        player.take_reports(),
        [
            PlayerReport::Duration {
                entry: entry(1),
                duration_ms: 200_000
            },
            PlayerReport::Started { entry: entry(1) },
            PlayerReport::Position {
                entry: entry(1),
                position_ms: 0
            },
        ]
    );
    // The next song needs no activate, and the song before is paused first.
    player.player(&load(window(2, 2, B, true)), &mut sent, now, NOW_MS);
    assert_eq!(
        sent.take(),
        [
            Command::RepeatTrackOff,
            Command::RepeatContextOff,
            Command::Pause,
            Command::SetVolume(70),
            Command::Play(Some(B.into()))
        ]
    );
}

#[test]
fn a_late_event_from_the_song_before_is_ignored() {
    let (mut player, mut sent, now) = playing_a();
    player.player(&load(window(2, 2, B, true)), &mut sent, now, NOW_MS);
    player.take_reports();
    sent.take();
    // A is still what Soloist says it plays, then it stops: none of that is about B.
    player.heard(
        events(&[&track(A), &status("playing"), &status("idle"), &track(C)]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(player.take_reports(), []);
    assert_eq!(sent.take(), []);
    player.heard(
        events(&[&track(B), &status("playing")]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert!(
        player
            .take_reports()
            .contains(&PlayerReport::Started { entry: entry(2) })
    );
}

#[test]
fn soloist_moving_on_by_itself_ends_the_song_and_is_paused_at_once() {
    let (mut player, mut sent, now) = playing_a();
    // Autoplay picked C after A.
    player.heard(
        events(&[&track(C), &status("playing")]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(sent.take(), [Command::Pause]);
    assert_eq!(
        player.take_reports(),
        [PlayerReport::Ended { entry: entry(1) }]
    );
}

fn at(position_ms: u64, now_ms: i64) -> String {
    format!(
        r#"{{"type":"position_sync","position":{{"position_ms":{position_ms},"timestamp_ms":{now_ms},"speed":1}}}}"#
    )
}

/// A Mash with a host on Spotify played the same song again and again, with Banana's Repeat off. Spotify can start the
/// same song again by itself: Soloist then names no other song and never goes idle.
#[test]
fn spotify_starting_the_same_song_again_by_itself_ends_it() {
    let (mut player, mut sent, now) = playing_a();
    let end = NOW_MS + 199_000;
    player.heard(events(&[&at(198_500, end)]), &mut sent, now, end);
    player.take_reports();
    // A second later Spotify plays A again from its start: same song, still playing.
    let again = end + 1_500;
    player.heard(
        events(&[&at(500, again), &status("playing")]),
        &mut sent,
        now,
        again,
    );
    assert_eq!(sent.take(), [Command::Pause]);
    assert_eq!(
        player.take_reports(),
        [PlayerReport::Ended { entry: entry(1) }]
    );
}

#[test]
fn a_first_report_late_in_the_song_or_without_soloist_s_length_still_ends_it() {
    // Soloist reports the place only now and then: the first one after the restart may come at 12 s.
    let (mut player, mut sent, now) = playing_a();
    let end = NOW_MS + 199_000;
    player.heard(events(&[&at(198_500, end)]), &mut sent, now, end);
    player.heard(
        events(&[&at(12_000, end + 13_000)]),
        &mut sent,
        now,
        end + 13_000,
    );
    assert!(
        player
            .take_reports()
            .contains(&PlayerReport::Ended { entry: entry(1) })
    );
    // Soloist named no length: the queue's length counts.
    let mut player = SoloistPlayer::new(70);
    let mut sent = Sent::default();
    let mut listed = window(1, 1, A, true);
    if let Some(slot) = &mut listed.current {
        slot.track.duration_ms = Some(200_000);
    }
    player.player(&load(listed), &mut sent, now, NOW_MS);
    let unnamed = format!(r#"{{"type":"track_changed","item":{{"uri":"{A}"}}}}"#);
    player.heard(
        events(&[&unnamed, &status("playing")]),
        &mut sent,
        now,
        NOW_MS,
    );
    player.heard(events(&[&at(198_500, end)]), &mut sent, now, end);
    player.heard(
        events(&[&at(500, end + 1_500)]),
        &mut sent,
        now,
        end + 1_500,
    );
    assert!(
        player
            .take_reports()
            .contains(&PlayerReport::Ended { entry: entry(1) })
    );
}

#[test]
fn a_song_resumed_in_its_last_seconds_is_not_ended_by_soloist_starting_it_from_zero() {
    let mut player = SoloistPlayer::new(70);
    let mut sent = Sent::default();
    let now = Instant::now();
    player.player(
        &load(window_with(1, 1, "spotify", A, true, 198_000)),
        &mut sent,
        now,
        NOW_MS,
    );
    player.heard(
        events(&[&track(A), &status("playing")]),
        &mut sent,
        now,
        NOW_MS,
    );
    // Soloist begins at 0 before the seek to 198 s takes effect.
    player.heard(
        events(&[&at(300, NOW_MS + 300)]),
        &mut sent,
        now,
        NOW_MS + 300,
    );
    assert!(
        !player
            .take_reports()
            .contains(&PlayerReport::Ended { entry: entry(1) })
    );
}

#[test]
fn a_short_song_moving_on_and_a_late_report_after_a_seek_are_no_end() {
    // A song of 8 s: its last 5 s and its first 5 s overlap, and plain playing on must not read as a restart.
    let mut player = SoloistPlayer::new(70);
    let mut sent = Sent::default();
    let now = Instant::now();
    player.player(&load(window(1, 1, A, true)), &mut sent, now, NOW_MS);
    let short = format!(
        r#"{{"type":"track_changed","item":{{"uri":"{A}","decorations":{{"playback":{{"duration_ms":8000}}}}}}}}"#
    );
    player.heard(
        events(&[&short, &status("playing")]),
        &mut sent,
        now,
        NOW_MS,
    );
    for (pos, t) in [(3_000, 3_000), (3_500, 3_500), (4_500, 4_500)] {
        player.heard(events(&[&at(pos, NOW_MS + t)]), &mut sent, now, NOW_MS + t);
    }
    assert!(
        !player
            .take_reports()
            .contains(&PlayerReport::Ended { entry: entry(1) })
    );
    // Banana jumps back to 10 s in the last seconds; Soloist's report from before the jump comes after it.
    let (mut player, mut sent, now) = playing_a();
    let end = NOW_MS + 199_000;
    player.heard(events(&[&at(198_000, end)]), &mut sent, now, end);
    player.player(
        &PlayerCommand::Seek {
            position_ms: 10_000,
        },
        &mut sent,
        now,
        end + 100,
    );
    player.heard(
        events(&[&at(198_400, end + 400)]),
        &mut sent,
        now,
        end + 400,
    );
    player.heard(events(&[&at(500, end + 700)]), &mut sent, now, end + 700);
    assert!(
        !player
            .take_reports()
            .contains(&PlayerReport::Ended { entry: entry(1) })
    );
}

#[test]
fn after_spotify_starts_it_again_banana_s_own_repeat_one_still_plays_it_again() {
    let (mut player, mut sent, now) = playing_a();
    let end = NOW_MS + 199_000;
    player.heard(events(&[&at(198_500, end)]), &mut sent, now, end);
    player.heard(
        events(&[&at(500, end + 1_500)]),
        &mut sent,
        now,
        end + 1_500,
    );
    assert!(
        player
            .take_reports()
            .contains(&PlayerReport::Ended { entry: entry(1) })
    );
    sent.take();
    // Repeat one: the core loads the same entry again in a newer window.
    player.player(&load(window(2, 1, A, true)), &mut sent, now, end + 1_600);
    assert!(
        sent.take().contains(&Command::Play(Some(A.into()))),
        "the same song is asked for again"
    );
}

#[test]
fn going_back_that_banana_asked_for_or_in_the_middle_of_a_song_is_no_end() {
    // Banana's own seek to the start in the last seconds.
    let (mut player, mut sent, now) = playing_a();
    let end = NOW_MS + 199_000;
    player.heard(events(&[&at(198_500, end)]), &mut sent, now, end);
    player.player(
        &PlayerCommand::Seek { position_ms: 0 },
        &mut sent,
        now,
        end + 100,
    );
    player.take_reports();
    player.heard(events(&[&at(200, end + 300)]), &mut sent, now, end + 300);
    assert!(
        !player
            .take_reports()
            .contains(&PlayerReport::Ended { entry: entry(1) })
    );
    // Spotify's place going back in the middle of the song.
    let (mut player, mut sent, now) = playing_a();
    let middle = NOW_MS + 90_000;
    player.heard(events(&[&at(90_000, middle)]), &mut sent, now, middle);
    player.heard(
        events(&[&at(1_000, middle + 500)]),
        &mut sent,
        now,
        middle + 500,
    );
    assert!(
        !player
            .take_reports()
            .contains(&PlayerReport::Ended { entry: entry(1) })
    );
    assert_eq!(sent.take(), []);
}

#[test]
fn soloist_going_idle_after_the_song_ends_it() {
    let (mut player, mut sent, now) = playing_a();
    player.heard(events(&[&status("idle")]), &mut sent, now, NOW_MS);
    assert_eq!(
        player.take_reports(),
        [PlayerReport::Ended { entry: entry(1) }]
    );
    // Once ended, nothing more is reported for it.
    player.heard(
        events(&[&status("idle"), &track(C)]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(player.take_reports(), []);
}

#[test]
fn soloist_that_is_not_the_active_device_yet_has_not_been_taken_over() {
    let mut player = SoloistPlayer::new(70);
    let mut sent = Sent::default();
    let now = Instant::now();
    player.player(&load(window(1, 1, A, true)), &mut sent, now, NOW_MS);
    player.take_reports();
    // The snapshot from the connection, and one from before `activate` was carried out.
    player.heard(
        events(&[&snapshot("idle", "", false), &snapshot("idle", "", false)]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(player.take_reports(), []);
    player.heard(
        events(&[
            r#"{"type":"device_changed","is_active":true,"device_name":"Banana"}"#,
            &track(A),
            &status("playing"),
        ]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert!(
        player
            .take_reports()
            .contains(&PlayerReport::Started { entry: entry(1) })
    );
}

#[test]
fn an_old_snapshot_does_not_pause_a_song_that_plays() {
    let (mut player, mut sent, now) = playing_a();
    // Nothing said yet that Soloist is the active device, and the song plays.
    player.heard(
        events(&[&snapshot("playing", A, false)]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert!(
        !player
            .take_reports()
            .iter()
            .any(|report| matches!(report, PlayerReport::PausedElsewhere { .. }))
    );
    // Once it said so, the same words mean that another device took over.
    player.heard(
        events(&[
            &snapshot("playing", A, true),
            &snapshot("playing", A, false),
        ]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert!(matches!(
        player.take_reports()[..],
        [.., PlayerReport::PausedElsewhere { .. }]
    ));
}

#[test]
fn a_soloist_that_stopped_being_active_between_two_songs_is_activated_again() {
    let (mut player, mut sent, now) = playing_a();
    player.player(&load(window(2, 2, B, true)), &mut sent, now, NOW_MS);
    player.take_reports();
    sent.take();
    let inactive = r#"{"type":"device_changed","is_active":false,"device_name":"Banana"}"#;
    player.heard(events(&[inactive, inactive]), &mut sent, now, NOW_MS);
    assert_eq!(
        sent.take(),
        [
            Command::Activate,
            Command::SetVolume(70),
            Command::Play(Some(B.into()))
        ],
        "once"
    );
    assert_eq!(player.take_reports(), []);
}

#[test]
fn a_song_spotify_plays_under_another_uri_is_known_by_its_length() {
    let listed = |raw, ms| {
        let mut window = window(raw, raw, A, true);
        window.current.as_mut().unwrap().track.duration_ms = Some(ms);
        load(window)
    };
    let started = |ms: u32, names: &[&str]| {
        let mut player = SoloistPlayer::new(70);
        let mut sent = Sent::default();
        let now = Instant::now();
        player.player(&listed(1, ms), &mut sent, now, NOW_MS);
        for name in names {
            player.heard(
                events(&[&track(name), &status("playing")]),
                &mut sent,
                now,
                NOW_MS,
            );
        }
        let started = PlayerReport::Started { entry: entry(1) };
        (player.take_reports().contains(&started), player, sent)
    };
    // `track` says 200 seconds.
    assert!(!started(150_000, &[C]).0, "another song");
    let (plays, mut player, mut sent) = started(201_500, &[C]);
    assert!(plays);
    sent.take();
    // The next song by itself still ends it.
    let now = Instant::now();
    player.heard(events(&[&track(B)]), &mut sent, now, NOW_MS);
    assert_eq!(sent.take(), [Command::Pause]);
    assert_eq!(
        player.take_reports(),
        [PlayerReport::Ended { entry: entry(1) }]
    );
    // The asked one wins when it comes after all.
    let (plays, mut player, _) = started(200_000, &[C, A]);
    assert!(plays);
    assert!(
        !player
            .take_reports()
            .iter()
            .any(|report| matches!(report, PlayerReport::Ended { .. }))
    );
}

#[test]
fn another_device_taking_over_shows_paused_and_banana_does_not_take_it_back() {
    let (mut player, mut sent, now) = playing_a();
    let later = NOW_MS + 30_000;
    player.heard(
        events(&[r#"{"type":"device_changed","is_active":false,"device_name":"Phone"}"#]),
        &mut sent,
        now,
        later,
    );
    assert_eq!(sent.take(), [], "Banana sends nothing");
    assert_eq!(
        player.take_reports(),
        [PlayerReport::PausedElsewhere {
            entry: entry(1),
            position_ms: 30_000
        }]
    );
    // The phone's events are not Banana's song any more.
    player.heard(
        events(&[&track(C), &status("playing")]),
        &mut sent,
        now,
        later,
    );
    assert_eq!(player.take_reports(), []);
    assert_eq!(sent.take(), []);
    // Play in Banana takes it back, where it was.
    player.player(&PlayerCommand::Play, &mut sent, now, later);
    assert_eq!(
        sent.take(),
        [
            Command::Activate,
            Command::SetVolume(70),
            Command::Play(Some(A.into()))
        ]
    );
    player.heard(
        events(&[&track(A), &status("playing")]),
        &mut sent,
        now,
        later,
    );
    assert_eq!(
        sent.take(),
        [
            Command::Seek(30_000),
            Command::RepeatTrackOff,
            Command::RepeatContextOff
        ]
    );
    assert!(
        player
            .take_reports()
            .contains(&PlayerReport::Started { entry: entry(1) })
    );
}

const REPEAT_OFF: [Command; 2] = [Command::RepeatTrackOff, Command::RepeatContextOff];

fn options(repeat: &str) -> String {
    format!(r#"{{"type":"options_changed","options":{{"shuffle":false,"repeat":"{repeat}"}}}}"#)
}

/// A snapshot of `A` with Soloist's own repeat.
fn repeating(status: &str, repeat: &str) -> String {
    format!(
        r#"{{"type":"playback_state","status":"{status}","item":{{"uri":"{A}"}},"is_active":true,"options":{{"repeat":"{repeat}"}}}}"#
    )
}

#[test]
fn soloist_s_own_repeat_goes_off_once_the_song_plays() {
    for (repeat, expected) in [
        ("track", &REPEAT_OFF[..]),
        ("context", &REPEAT_OFF[..]),
        ("off", &[]),
    ] {
        let mut player = SoloistPlayer::new(70);
        let mut sent = Sent::default();
        let now = Instant::now();
        player.player(&load(window(1, 1, A, true)), &mut sent, now, NOW_MS);
        sent.take();
        // Not before it plays: a refusal then would count as a refused song.
        let before = [options(repeat), repeating("buffering", repeat)];
        player.heard(events(&[&before[0], &before[1]]), &mut sent, now, NOW_MS);
        assert_eq!(sent.take(), [], "{repeat}");
        player.heard(
            events(&[&repeating("playing", repeat)]),
            &mut sent,
            now,
            NOW_MS,
        );
        assert_eq!(sent.take(), expected, "{repeat}");
        // A refusal changes nothing for the song, and the same again is not answered again.
        player.heard(
            events(&[
                r#"{"type":"error","message":"no"}"#,
                &repeating("playing", repeat),
            ]),
            &mut sent,
            now,
            NOW_MS,
        );
        player.tick(&mut sent, now + ASK_AGAIN_AFTER, NOW_MS + 1_000);
        assert_eq!(sent.take(), [], "{repeat}");
        assert!(player.is_playing());
    }
}

#[test]
fn soloist_s_repeat_turned_on_during_a_song_goes_off_once_and_another_device_keeps_its_own() {
    let (mut player, mut sent, now) = playing_a();
    let hear = |player: &mut SoloistPlayer, sent: &mut Sent, text: &str| {
        player.heard(events(&[text]), sent, now, NOW_MS);
        sent.take()
    };
    assert_eq!(hear(&mut player, &mut sent, &options("off")), []);
    assert_eq!(hear(&mut player, &mut sent, &options("track")), REPEAT_OFF);
    assert_eq!(hear(&mut player, &mut sent, &options("off")), []);
    assert_eq!(
        hear(&mut player, &mut sent, &options("context")),
        [],
        "once for a song, so that Banana and a phone don't take turns"
    );
    // Going on after a pause is still the same song.
    player.player(&PlayerCommand::Pause, &mut sent, now, NOW_MS);
    player.player(&PlayerCommand::Play, &mut sent, now, NOW_MS);
    sent.take();
    assert_eq!(hear(&mut player, &mut sent, &status("playing")), []);
    // The next song starts with it off.
    player.player(&load(window(2, 2, B, true)), &mut sent, now, NOW_MS);
    sent.take();
    assert_eq!(hear(&mut player, &mut sent, &track(B)), []);
    assert_eq!(hear(&mut player, &mut sent, &status("playing")), REPEAT_OFF);
    assert_eq!(hear(&mut player, &mut sent, &options("off")), []);
    // A phone takes over and repeats: that is the listener's choice there.
    let away = r#"{"type":"device_changed","is_active":false}"#;
    assert_eq!(hear(&mut player, &mut sent, away), []);
    assert_eq!(hear(&mut player, &mut sent, &options("track")), []);
}

#[test]
fn a_pause_at_the_end_of_a_song_does_not_stop_the_queue() {
    for after in [status("idle"), track(C)] {
        let (mut player, mut sent, now) = playing_a();
        player.heard(events(&[&status("paused")]), &mut sent, now, NOW_MS);
        player.tick(&mut sent, now + PAUSE_SETTLES / 2, NOW_MS + 350);
        assert_eq!(player.take_reports(), []);
        player.heard(events(&[&after]), &mut sent, now, NOW_MS + 400);
        player.tick(&mut sent, now + PAUSE_SETTLES, NOW_MS + 700);
        assert_eq!(
            player.take_reports(),
            [PlayerReport::Ended { entry: entry(1) }]
        );
    }
    // A short stop in the middle shows nothing either, and the position goes on from there.
    let (mut player, mut sent, now) = playing_a();
    player.heard(
        events(&[&status("paused")]),
        &mut sent,
        now,
        NOW_MS + 10_000,
    );
    player.heard(
        events(&[&status("playing")]),
        &mut sent,
        now,
        NOW_MS + 10_300,
    );
    let later = now + Duration::from_secs(2);
    player.tick(&mut sent, later, NOW_MS + 12_300);
    assert_eq!(
        player.take_reports(),
        [PlayerReport::Position {
            entry: entry(1),
            position_ms: 12_000
        }]
    );
}

#[test]
fn a_pause_from_elsewhere_shows_paused() {
    let (mut player, mut sent, now) = playing_a();
    player.heard(
        events(&[r#"{"type":"position_sync","position":{"position_ms":5000,"timestamp_ms":1800000000000,"speed":0}}"#, &status("paused")]),
        &mut sent,
        now,
        NOW_MS,
    );
    player.tick(&mut sent, now + PAUSE_SETTLES, NOW_MS + 700);
    assert_eq!(
        player.take_reports(),
        [
            PlayerReport::Position {
                entry: entry(1),
                position_ms: 5_000
            },
            PlayerReport::PausedElsewhere {
                entry: entry(1),
                position_ms: 5_000
            },
        ]
    );
}

#[test]
fn pause_play_seek_and_volume_become_soloist_commands() {
    let (mut player, mut sent, now) = playing_a();
    player.player(&PlayerCommand::Pause, &mut sent, now, NOW_MS + 2_000);
    player.player(
        &PlayerCommand::Seek {
            position_ms: 60_000,
        },
        &mut sent,
        now,
        NOW_MS + 2_000,
    );
    player.player(&PlayerCommand::Play, &mut sent, now, NOW_MS + 2_000);
    player.player(
        &PlayerCommand::SetVolume {
            percent: 30,
            muted: false,
        },
        &mut sent,
        now,
        NOW_MS,
    );
    player.player(
        &PlayerCommand::SetVolume {
            percent: 30,
            muted: true,
        },
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(
        sent.take(),
        [
            Command::Pause,
            Command::Seek(60_000),
            Command::Play(None),
            Command::SetVolume(30),
            Command::SetVolume(0),
        ]
    );
    player.player(&PlayerCommand::ResetSession, &mut sent, now, NOW_MS);
    assert_eq!(sent.take(), [Command::Pause]);
    assert_eq!(player.entry(), None);
}

#[test]
fn a_song_loaded_paused_waits_for_play_and_starts_where_the_queue_was() {
    let mut player = SoloistPlayer::new(50);
    let mut sent = Sent::default();
    let now = Instant::now();
    player.player(
        &load(window_with(1, 1, "spotify", A, false, 42_000)),
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(sent.take(), []);
    player.player(&PlayerCommand::Play, &mut sent, now, NOW_MS);
    assert_eq!(sent.take().last(), Some(&Command::Play(Some(A.into()))));
    // Paused while Soloist is still getting there is not the listener's pause.
    player.heard(
        events(&[&track(A), &status("paused"), &status("playing")]),
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(
        sent.take(),
        [
            Command::Seek(42_000),
            Command::RepeatTrackOff,
            Command::RepeatContextOff
        ]
    );
    let reports = player.take_reports();
    assert!(reports.contains(&PlayerReport::Position {
        entry: entry(1),
        position_ms: 42_000
    }));
    assert!(
        !reports
            .iter()
            .any(|r| matches!(r, PlayerReport::Paused { .. }))
    );
}

#[test]
fn a_report_from_before_a_seek_does_not_move_the_time_back() {
    let places = |player: &mut SoloistPlayer| -> Vec<u32> {
        let reports = player.take_reports().into_iter();
        reports
            .filter_map(|report| match report {
                PlayerReport::Position { position_ms, .. } => Some(position_ms),
                _ => None,
            })
            .collect()
    };
    // A song that goes on at 42 s: Soloist starts it from its beginning, and may say so after the seek.
    let mut player = SoloistPlayer::new(50);
    let mut sent = Sent::default();
    let now = Instant::now();
    player.player(
        &load(window_with(1, 1, "spotify", A, true, 42_000)),
        &mut sent,
        now,
        NOW_MS,
    );
    let mut hears = |player: &mut SoloistPlayer, texts: &[&str], ms: i64| {
        player.heard(events(texts), &mut sent, now, NOW_MS + ms);
        places(player)
    };
    let started = [track(A), status("playing"), at(0, NOW_MS)];
    assert_eq!(
        hears(&mut player, &started.each_ref().map(String::as_str), 0),
        [42_000]
    );
    assert!(hears(&mut player, &[&at(100, NOW_MS + 100)], 200).is_empty());
    assert_eq!(
        hears(&mut player, &[&at(42_050, NOW_MS + 300)], 300),
        [42_050]
    );
    // It never got there: what Soloist says later counts.
    assert_eq!(
        hears(&mut player, &[&at(5_000, NOW_MS + 5_000)], 5_000),
        [5_000]
    );
    // The listener's own seek, there and back.
    for (from, to, ms) in [(5_100, 90_000, 5_100), (90_100, 20_000, 9_000)] {
        player.player(
            &PlayerCommand::Seek { position_ms: to },
            &mut Sent::default(),
            now,
            NOW_MS + ms,
        );
        let mut hears = |place, ms| {
            player.heard(
                events(&[&at(place, NOW_MS + ms)]),
                &mut Sent::default(),
                now,
                NOW_MS + ms,
            );
            places(&mut player)
        };
        assert!(hears(from + 50, ms + 50).is_empty());
        assert_eq!(hears(u64::from(to) + 100, ms + 200), [to + 100]);
    }
}

#[test]
fn a_song_that_does_not_start_in_time_or_is_refused_fails() {
    let mut player = SoloistPlayer::new(50);
    let mut sent = Sent::default();
    let now = Instant::now();
    player.player(&load(window(1, 1, A, true)), &mut sent, now, NOW_MS);
    player.take_reports();
    player.tick(
        &mut sent,
        now + PLAY_TIMEOUT - Duration::from_millis(1),
        NOW_MS,
    );
    assert_eq!(player.take_reports(), []);
    player.tick(&mut sent, now + PLAY_TIMEOUT, NOW_MS);
    let failed = PlayerReport::Failed {
        entry: entry(1),
        reason: UnavailableReason::AddonUnavailable,
    };
    assert_eq!(player.take_reports(), std::slice::from_ref(&failed));

    player.player(&load(window(2, 1, A, true)), &mut sent, now, NOW_MS);
    player.take_reports();
    sent.take();
    // Each of the commands before it can be refused too: the song is asked for once more.
    let refused = events(&[r#"{"type":"error","message":"track unavailable"}"#; 3]);
    player.heard(refused.clone(), &mut sent, now, NOW_MS);
    assert_eq!(player.take_reports(), []);
    let later = now + ASK_AGAIN_AFTER;
    player.tick(&mut sent, later, NOW_MS);
    assert_eq!(
        sent.take(),
        [
            Command::Activate,
            Command::SetVolume(50),
            Command::Play(Some(A.into()))
        ]
    );
    assert_eq!(player.take_reports(), []);
    player.heard(refused, &mut sent, later, NOW_MS);
    assert_eq!(player.take_reports(), std::slice::from_ref(&failed));

    // No connection to send on.
    sent.down = true;
    player.player(&load(window(3, 1, A, true)), &mut sent, now, NOW_MS);
    assert!(player.take_reports().contains(&failed));
    // An id that is no Spotify track.
    sent.down = false;
    player.player(
        &load(window(4, 1, "spotify:episode:x", true)),
        &mut sent,
        now,
        NOW_MS,
    );
    assert_eq!(player.take_reports(), [failed]);
}

#[test]
fn the_position_moves_on_between_soloists_reports() {
    let (mut player, mut sent, now) = playing_a();
    player.tick(&mut sent, now + Duration::from_millis(500), NOW_MS + 500);
    assert_eq!(player.take_reports(), []);
    player.tick(&mut sent, now + Duration::from_secs(1), NOW_MS + 1_000);
    assert_eq!(
        player.take_reports(),
        [PlayerReport::Position {
            entry: entry(1),
            position_ms: 1_000
        }]
    );
    // Never past the end.
    player.tick(&mut sent, now + Duration::from_secs(2), NOW_MS + 900_000);
    assert_eq!(
        player.take_reports(),
        [PlayerReport::Position {
            entry: entry(1),
            position_ms: 200_000
        }]
    );
}

#[test]
fn track_ids_become_spotify_uris() {
    assert_eq!(track_uri(A).as_deref(), Some(A));
    assert_eq!(track_uri("2JRo0gjbX4GrCqBYdRohoo").as_deref(), Some(A));
    assert_eq!(track_uri("spotify:track:short"), None);
    assert_eq!(track_uri("spotify:track:2JRo0gjbX4GrCqBYdRoho!"), None);
}

// The route.

/// The add-on's side: what it was told, and whether the add-on is off.
#[derive(Default)]
struct AddonSide(Vec<PlayerCommand>, bool);

impl AddonPlayer for AddonSide {
    fn player(&mut self, command: &PlayerCommand, _now: Instant) {
        self.0.push(command.clone());
    }
    fn spotify_on(&self) -> bool {
        !self.1
    }
}

/// One pass of the core loop.
fn pass(route: &mut SpotifyRoute, addons: &mut AddonSide, now: Instant) {
    route.poll(addons, now);
}

fn failed(raw: u64) -> PlayerReport {
    PlayerReport::Failed {
        entry: entry(raw),
        reason: UnavailableReason::AddonUnavailable,
    }
}

/// Spotify refused the song that is queue entry `raw`; each entry is another song.
fn refusal(raw: u64) -> SpotifyNews {
    SpotifyNews::Refused {
        entry: entry(raw),
        track: format!("made-up-{raw}"),
    }
}

#[test]
fn two_different_refused_songs_before_any_song_played_mark_the_account_and_ask_for_setup() {
    let setup = setup("route-mark");
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    assert!(!route.view().refused && !route.view().needs_setup);
    route.from_addons(vec![failed(1)], vec![refusal(1)], Instant::now());
    // The same song tried again counts once, also after a restart.
    route.from_addons(vec![failed(1)], vec![refusal(1)], Instant::now());
    assert!(!route.view().refused);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    route.from_addons(vec![failed(1)], vec![refusal(1)], Instant::now());
    assert!(!route.view().refused);
    let reports = route.from_addons(vec![failed(2)], vec![refusal(2)], Instant::now());
    // Nothing is set up, so the add-on's failure stands.
    assert_eq!(reports, [failed(2)]);
    let view = route.view();
    assert!(view.refused && view.needs_setup);
    assert_eq!(view.soloist.state, State::NotSetUp);
    let mark = std::fs::read_to_string(setup.dir.join(MARK_FILE)).unwrap();
    assert!(mark.starts_with(r#"{"refused":true,"played":false,"refusedSongs":["#));
    assert!(!mark.contains("made-up"), "no song is named");
    // "Not now" holds until the next start.
    route.close_guide();
    assert!(!route.view().needs_setup);
    let mut again = SpotifyRoute::new(&setup.dir, launcher(&setup));
    assert!(again.view().refused && again.view().needs_setup);
    // Off: no guide.
    again.soloist_mut().set_use(false);
    assert!(!again.view().needs_setup);
    again.soloist_mut().set_use(true);
    // Sign-out removes the mark.
    again.from_addons(Vec::new(), vec![SpotifyNews::SignedOut], Instant::now());
    assert!(!again.view().refused);
    assert!(!setup.dir.join(MARK_FILE).exists());
    assert_eq!(setup.runs.count(), 0, "nothing was started");
}

#[test]
fn an_account_that_played_before_is_marked_after_three_different_refused_songs_in_a_row() {
    let setup = setup("route-row");
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let now = Instant::now();
    let refused = |raw| vec![refusal(raw)];
    route.from_addons(Vec::new(), vec![SpotifyNews::Played], now);
    route.from_addons(Vec::new(), refused(1), now);
    route.from_addons(Vec::new(), refused(2), now);
    route.from_addons(Vec::new(), vec![SpotifyNews::Played], now);
    route.from_addons(Vec::new(), refused(3), now);
    route.from_addons(Vec::new(), refused(4), now);
    route.from_addons(Vec::new(), refused(4), now);
    assert!(!route.view().refused);
    // The count and "has played" last across a restart.
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    route.from_addons(Vec::new(), refused(5), now);
    assert!(route.view().refused, "the third different song in a row");
    // A song that plays through the add-on clears the mark and the row.
    route.from_addons(Vec::new(), vec![SpotifyNews::Played], now);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    assert!(!route.view().refused && !route.view().needs_setup);
    route.from_addons(Vec::new(), refused(6), now);
    route.from_addons(Vec::new(), refused(7), now);
    assert!(!route.view().refused);
    route.from_addons(Vec::new(), vec![SpotifyNews::SignedOut], now);
    assert!(!setup.dir.join(MARK_FILE).exists());
}

#[test]
fn nothing_is_written_before_a_song_plays_or_is_refused() {
    let setup = setup("route-quiet");
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    route.from_addons(Vec::new(), vec![SpotifyNews::SignedOut], Instant::now());
    route.poll(&mut AddonSide::default(), Instant::now());
    assert!(!setup.dir.join(MARK_FILE).exists());
}

#[test]
fn play_on_a_song_that_plays_already_sets_no_deadline() {
    let (mut player, mut sent, now) = playing_a();
    player.player(&PlayerCommand::Play, &mut sent, now, NOW_MS);
    player.tick(&mut sent, now + PLAY_TIMEOUT, NOW_MS);
    assert!(
        !player
            .take_reports()
            .iter()
            .any(|r| matches!(r, PlayerReport::Failed { .. }))
    );
}

#[test]
fn without_a_setup_spotify_songs_stay_with_the_add_on_and_nothing_starts() {
    let setup = setup("route-addon");
    std::fs::write(setup.dir.join(MARK_FILE), r#"{"refused":true}"#).unwrap();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let mut addons = AddonSide::default();
    let now = Instant::now();
    route.poll(&mut AddonSide::default(), now);
    let command = load(window(1, 1, A, true));
    route.player(&command, &mut addons, now);
    route.player(&PlayerCommand::Pause, &mut addons, now);
    assert_eq!(addons.0, [command, PlayerCommand::Pause]);
    assert_eq!(route.take_reports(), []);
    assert_eq!(setup.runs.count(), 0);
}

#[test]
fn a_soloist_that_is_set_up_starts_only_for_a_spotify_song_that_is_to_play() {
    let setup = setup("route-only-then");
    let _ = paired(&setup);
    let ran = setup.runs.count();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let now = Instant::now();
    // The Spotify add-on is off or signed out.
    let mut off = AddonSide(Vec::new(), true);
    route.poll(&mut off, now);
    route.player(&load(window(1, 1, A, true)), &mut off, now);
    assert_eq!(off.0.len(), 1);
    // "Use Soloist" is off.
    let mut addons = AddonSide::default();
    route.soloist_mut().set_use(false);
    route.player(&load(window(2, 2, A, true)), &mut addons, now);
    assert_eq!(addons.0.len(), 1);
    route.soloist_mut().set_use(true);
    // Another source, and a song that is only loaded paused, as after a restart.
    route.player(
        &load(window_with(3, 3, "s2", "track-1", true, 0)),
        &mut addons,
        now,
    );
    route.player(
        &load(window_with(4, 4, "spotify", A, false, 42_000)),
        &mut addons,
        now,
    );
    route.poll(&mut addons, now);
    assert_eq!(setup.runs.count(), ran, "nothing was started");
    assert_eq!(
        route.take_reports(),
        [PlayerReport::Accepted {
            rev: WindowRev(4),
            entry: entry(4)
        }]
    );
    // Play does start it, and the song goes on where it was.
    addons.0.clear();
    route.player(&PlayerCommand::Play, &mut addons, now);
    assert_eq!(setup.runs.count(), ran + 1);
    assert_eq!(addons.0, [PlayerCommand::ResetSession]);
    let fake = playing_soloist(Login::Done);
    write_port(&setup, fake.port);
    starts(&mut route, &mut addons, 4);
    assert!(heard(&fake, 4)[3].contains("42000"));
}

#[test]
fn a_song_goes_to_the_add_on_when_soloist_does_not_start() {
    let setup = setup("route-fallback");
    let _ = paired(&setup);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let mut addons = AddonSide::default();
    let now = Instant::now();
    let song = load(window(1, 1, A, true));
    route.player(&song, &mut addons, now);
    let ran = setup.runs.count();
    setup.runs.end_last(1);
    addons.0.clear();
    route.poll(&mut addons, now);
    assert_eq!(addons.0, [song]);
    // Refused there too: it fails, and Soloist is not started again for it or for the next songs right away.
    let reports = route.from_addons(vec![failed(1)], vec![refusal(1)], now);
    assert_eq!(reports, [failed(1)]);
    route.player(&PlayerCommand::ResetSession, &mut addons, now);
    let next = load(window(2, 2, B, true));
    route.player(&next, &mut addons, now);
    assert_eq!(addons.0.last(), Some(&next));
    let reports = route.from_addons(vec![failed(2)], vec![refusal(2)], now);
    assert_eq!(reports, [failed(2)]);
    assert_eq!(setup.runs.count(), ran);
    // A while later a refused song is worth another try.
    let later = now + TRY_AGAIN;
    route.player(&load(window(3, 3, C, true)), &mut addons, later);
    let reports = route.from_addons(vec![failed(3)], vec![refusal(3)], later);
    assert_eq!(reports, []);
    assert_eq!(setup.runs.count(), ran + 1);
    assert_eq!(route.view().soloist.state, State::Starting);
}

#[test]
fn a_song_paused_before_its_refusal_starts_soloist_only_on_play() {
    let setup = setup("route-paused-refusal");
    let _ = paired(&setup);
    let ran = setup.runs.count();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let mut addons = AddonSide(Vec::new(), true);
    let now = Instant::now();
    route.player(&load(window(1, 1, A, true)), &mut addons, now);
    route.player(&PlayerCommand::Pause, &mut addons, now);
    let reports = route.from_addons(vec![failed(1)], vec![refusal(1)], now);
    assert_eq!(reports, [], "it waits for Play, it did not fail");
    route.poll(&mut addons, now);
    assert_eq!(setup.runs.count(), ran);
    let mut addons = AddonSide::default();
    route.player(&PlayerCommand::Play, &mut addons, now);
    assert_eq!(setup.runs.count(), ran + 1);
    assert_eq!(route.view().soloist.state, State::Starting);
}

#[test]
fn a_song_the_add_on_plays_stays_there_when_soloist_gets_set_up_or_turned_on() {
    let setup = setup("route-addon-keeps");
    let _ = paired(&setup);
    let ran = setup.runs.count();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    route.soloist_mut().set_use(false);
    let mut addons = AddonSide::default();
    let now = Instant::now();
    route.player(&load(window(1, 1, A, true)), &mut addons, now);
    route.soloist_mut().set_use(true);
    // The queue changes around it.
    let same = load(window(2, 1, A, true));
    route.player(&same, &mut addons, now);
    assert_eq!(addons.0.last(), Some(&same));
    assert_eq!(addons.0.len(), 2);
    assert_eq!(setup.runs.count(), ran);
    // It ends and comes again, as with Repeat one: now it is Soloist's.
    let ended = PlayerReport::Ended { entry: entry(1) };
    route.from_addons(vec![ended], Vec::new(), now);
    route.player(&load(window(3, 1, A, true)), &mut addons, now);
    assert_eq!(addons.0.last(), Some(&PlayerCommand::ResetSession));
    assert_eq!(setup.runs.count(), ran + 1);
}

/// Polls until Soloist's state is `state`.
fn until_state(route: &mut SpotifyRoute, addons: &mut AddonSide, state: State) {
    let until = Instant::now() + Duration::from_secs(5);
    while route.view().soloist.state != state {
        assert!(Instant::now() < until, "still {:?}", route.view());
        pass(route, addons, Instant::now());
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_login_lost_under_a_song_leaves_a_paused_one_alone_and_takes_a_playing_one_to_the_add_on() {
    for playing in [false, true] {
        let setup = setup(&format!("route-login-lost-{playing}"));
        let _ = paired(&setup);
        let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
        let mut addons = AddonSide::default();
        let fake = playing_soloist(Login::Done);
        route.player(&load(window(1, 1, A, true)), &mut addons, Instant::now());
        write_port(&setup, fake.port);
        starts(&mut route, &mut addons, 1);
        if !playing {
            route.player(&PlayerCommand::Pause, &mut addons, Instant::now());
        }
        addons.0.clear();
        route.take_reports();
        fake.out.send(Out::Text(auth_state(false))).unwrap();
        until_state(&mut route, &mut addons, State::Starting);
        pass(
            &mut route,
            &mut addons,
            Instant::now() + Duration::from_secs(11),
        );
        assert_eq!(route.view().soloist.state, State::NotPaired);
        let reports = route.take_reports();
        if playing {
            assert!(
                matches!(
                    reports[..],
                    [PlayerReport::Position { .. }, PlayerReport::Loading { .. }]
                ),
                "it waits, it did not fail: {reports:?}"
            );
        } else {
            assert_eq!(reports, [], "it did not fail");
            assert_eq!(addons.0, [], "nothing plays a paused song");
            route.player(&PlayerCommand::Play, &mut addons, Instant::now());
        }
        assert!(matches!(
            &addons.0[..],
            [PlayerCommand::LoadWindow(window)] if window.playing
        ));
    }
}

#[test]
fn a_song_goes_on_after_soloist_signed_in_again() {
    let setup = setup("route-login-again");
    let _ = paired(&setup);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let mut addons = AddonSide::default();
    let fake = playing_soloist(Login::Done);
    route.player(&load(window(1, 1, A, true)), &mut addons, Instant::now());
    write_port(&setup, fake.port);
    starts(&mut route, &mut addons, 1);
    fake.out.send(Out::Text(auth_state(false))).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while route.view().soloist.state != State::Starting {
        assert!(Instant::now() < until);
        pass(&mut route, &mut addons, Instant::now());
        thread::sleep(Duration::from_millis(5));
    }
    fake.out.send(Out::Text(auth_state(true))).unwrap();
    starts(&mut route, &mut addons, 1);
}

/// Polls the route with real time until Soloist is ready.
fn route_ready(route: &mut SpotifyRoute) {
    let until = Instant::now() + Duration::from_secs(5);
    while route.view().soloist.state != State::Ready {
        assert!(Instant::now() < until, "still {:?}", route.view());
        route.poll(&mut AddonSide::default(), Instant::now());
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_song_through_the_add_on_stops_a_soloist_that_runs_for_nothing() {
    let setup = setup("route-unmark");
    let _ = paired(&setup);
    std::fs::write(setup.dir.join(MARK_FILE), r#"{"refused":true}"#).unwrap();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let fake = fake_soloist(true);
    route.soloist_mut().start(Instant::now()).unwrap();
    write_port(&setup, fake.port);
    route_ready(&mut route);
    route.from_addons(Vec::new(), vec![SpotifyNews::Played], Instant::now());
    assert_eq!(route.view().soloist.state, State::Stopped);
    route.poll(&mut AddonSide::default(), Instant::now());
    assert_eq!(route.view().soloist.state, State::Stopped);
}

#[test]
fn a_song_soloist_plays_is_not_cut_off_when_the_mark_clears() {
    let setup = setup("route-unmark-playing");
    let _ = paired(&setup);
    std::fs::write(setup.dir.join(MARK_FILE), r#"{"refused":true}"#).unwrap();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let fake = fake_soloist(true);
    route.soloist_mut().start(Instant::now()).unwrap();
    write_port(&setup, fake.port);
    route_ready(&mut route);
    let mut addons = AddonSide::default();
    let now = Instant::now();
    route.player(&load(window(1, 1, A, true)), &mut addons, now);
    route.from_addons(Vec::new(), vec![SpotifyNews::Played], now);
    assert_eq!(route.view().soloist.state, State::Ready);
    // The queue changes around the same song: it stays where it is.
    route.player(&load(window(2, 1, A, true)), &mut addons, now);
    assert_eq!(route.view().soloist.state, State::Ready);
    // The next song is Soloist's too: the listener set it up.
    route.player(&load(window(3, 2, B, true)), &mut addons, now);
    assert_eq!(addons.0, [PlayerCommand::ResetSession]);
    assert_eq!(route.view().soloist.state, State::Ready);
}

#[test]
fn a_marked_account_gets_soloist_started_and_its_songs_played_there() {
    let setup = setup("route-soloist");
    let _ = paired(&setup);
    std::fs::write(setup.dir.join(MARK_FILE), r#"{"refused":true}"#).unwrap();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let fake = fake_soloist(true);
    // A marked account alone starts nothing: a song has to need it.
    route.poll(&mut AddonSide::default(), Instant::now());
    assert_eq!(route.view().soloist.state, State::Stopped);
    route.soloist_mut().start(Instant::now()).unwrap();
    write_port(&setup, fake.port);
    route_ready(&mut route);
    let mut addons = AddonSide::default();
    let now = Instant::now();
    route.player(
        &PlayerCommand::SetVolume {
            percent: 55,
            muted: false,
        },
        &mut addons,
        now,
    );
    route.player(&load(window(1, 1, A, true)), &mut addons, now);
    assert_eq!(
        addons.0,
        [
            PlayerCommand::SetVolume {
                percent: 55,
                muted: false
            },
            PlayerCommand::ResetSession
        ],
        "the add-on lets go of whatever it had"
    );
    let commands = heard(&fake, 3);
    assert!(commands[0].contains(r#""command":"activate""#));
    assert!(commands[1].contains(r#""volume":55"#));
    assert!(commands[2].contains(A));
    assert_eq!(
        route.take_reports(),
        [PlayerReport::Accepted {
            rev: WindowRev(1),
            entry: entry(1)
        }]
    );
    fake.out.send(Out::Text(track(A))).unwrap();
    fake.out.send(Out::Text(status("playing"))).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    let mut reports = Vec::new();
    while !reports.contains(&PlayerReport::Started { entry: entry(1) }) {
        assert!(Instant::now() < until, "only {reports:?}");
        route.poll(&mut AddonSide::default(), Instant::now());
        reports.extend(route.take_reports());
        thread::sleep(Duration::from_millis(5));
    }
    // A song from another source goes to the add-on, and Soloist is paused.
    let other = load(window_with(2, 2, "s2", "track-1", true, 0));
    route.player(&other, &mut addons, now);
    assert_eq!(addons.0.last(), Some(&other));
    // Its own repeat goes off once the song plays.
    let all = heard(&fake, 6);
    assert_eq!(all[3], Command::RepeatTrackOff.to_json());
    assert_eq!(all[4], Command::RepeatContextOff.to_json());
    assert!(all[5].contains(r#""command":"pause""#));
}

#[test]
fn a_ready_soloist_takes_over_the_song_spotify_refused() {
    let setup = setup("route-handover");
    let _ = paired(&setup);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let fake = fake_soloist(true);
    route.soloist_mut().start(Instant::now()).unwrap();
    write_port(&setup, fake.port);
    route_ready(&mut route);
    // The add-on was not up when the song came. Then it had it after all, and Spotify refuses its key.
    let mut addons = AddonSide(Vec::new(), true);
    let now = Instant::now();
    route.from_addons(Vec::new(), vec![refusal(9)], now);
    route.player(&load(window(1, 1, A, true)), &mut addons, now);
    assert_eq!(addons.0.len(), 1);
    let reports = route.from_addons(
        vec![
            PlayerReport::Accepted {
                rev: WindowRev(1),
                entry: entry(1),
            },
            failed(1),
        ],
        vec![refusal(1)],
        now,
    );
    assert_eq!(
        reports,
        [PlayerReport::Accepted {
            rev: WindowRev(1),
            entry: entry(1)
        }],
        "the failure is dropped: Soloist plays the song"
    );
    assert!(heard(&fake, 3)[2].contains(A));
    assert_eq!(route.take_reports(), [], "no second Accepted");
    assert!(route.view().refused && !route.view().needs_setup);
}

/// Runs the core loop's part until entry `raw` has started. Fails at once when it is reported failed or paused.
fn starts(route: &mut SpotifyRoute, addons: &mut AddonSide, raw: u64) {
    let until = Instant::now() + Duration::from_secs(5);
    let mut reports = Vec::new();
    while !reports.contains(&PlayerReport::Started { entry: entry(raw) }) {
        assert!(
            Instant::now() < until,
            "only {reports:?}, {:?}",
            route.view()
        );
        pass(route, addons, Instant::now());
        reports.extend(route.take_reports());
        assert!(
            !reports.iter().any(|report| matches!(
                report,
                PlayerReport::Failed { .. }
                    | PlayerReport::Paused { .. }
                    | PlayerReport::PausedElsewhere { .. }
            )),
            "{reports:?}, {:?}",
            route.view()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_refused_song_plays_on_the_soloist_the_listener_just_set_up() {
    let setup = setup("route-first-refused");
    let _ = paired(&setup);
    std::fs::write(setup.dir.join(MARK_FILE), r#"{"refused":true}"#).unwrap();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let mut addons = AddonSide(Vec::new(), true);
    let fake = playing_soloist(Login::After(Duration::from_millis(300)));
    let now = Instant::now();
    route.player(&load(window(1, 1, A, true)), &mut addons, now);
    route.from_addons(vec![failed(1)], vec![refusal(1)], now);
    assert_eq!(route.view().soloist.state, State::Starting);
    write_port(&setup, fake.port);
    starts(&mut route, &mut addons, 1);
    assert!(fake.commands.lock().unwrap()[2].contains(A));
}

#[test]
fn the_first_song_after_the_setup_goes_to_soloist_without_a_refusal() {
    let setup = setup("route-first-song");
    let _ = paired(&setup);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let mut addons = AddonSide::default();
    let fake = playing_soloist(Login::After(Duration::from_millis(300)));
    route.player(&load(window(1, 1, A, true)), &mut addons, Instant::now());
    assert!(
        !addons
            .0
            .iter()
            .any(|command| matches!(command, PlayerCommand::LoadWindow(_))),
        "the add-on is not asked"
    );
    write_port(&setup, fake.port);
    starts(&mut route, &mut addons, 1);
    assert!(fake.commands.lock().unwrap()[2].contains(A));

    // The log tells how far it got, and nothing about whom or what.
    route.shutdown();
    let _again = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let log = std::fs::read_to_string(setup.dir.join("logs").join("webview.log")).unwrap();
    let mut rest = log.as_str();
    for step in [
        "soloist at the start use=true set_up=true marked=false",
        "soloist song goes to=soloist",
        "soloist state=Starting",
        "soloist connected",
        "soloist says signed_in=false",
        "soloist says signed_in=true",
        "soloist ready: the song that waited is handed over",
        "soloist asked to play sent=true activate=true",
        "soloist heard device_changed active=true",
        "soloist heard track_changed song=asked",
        "soloist song started",
        "soloist ended by Banana in state=Ready",
        "soloist at the start use=true set_up=true",
    ] {
        let at = rest
            .find(step)
            .unwrap_or_else(|| panic!("no {step:?} in its place:\n{log}"));
        rest = &rest[at + step.len()..];
    }
    let port = fake.port.to_string();
    for private in ["spotify:", &A[14..], KEY, "127.0.0.1", port.as_str()] {
        assert!(!log.contains(private), "{private}\n{log}");
    }
}

#[test]
fn soloist_going_away_under_a_paused_song_fails_it() {
    let setup = setup("route-gone");
    let _ = paired(&setup);
    std::fs::write(setup.dir.join(MARK_FILE), r#"{"refused":true}"#).unwrap();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let fake = fake_soloist(true);
    route.soloist_mut().start(Instant::now()).unwrap();
    write_port(&setup, fake.port);
    route_ready(&mut route);
    let mut addons = AddonSide::default();
    route.player(&load(window(1, 1, A, true)), &mut addons, Instant::now());
    route.take_reports();
    // Paused, so nothing is started again.
    route.player(&PlayerCommand::Pause, &mut addons, Instant::now());
    let ran = setup.runs.count();
    setup.runs.end_last(1);
    route.poll(&mut AddonSide::default(), Instant::now());
    assert_eq!(route.take_reports(), [failed(1)]);
    route.poll(&mut AddonSide::default(), Instant::now());
    assert_eq!(route.view().soloist.state, State::Stopped);
    assert_eq!(setup.runs.count(), ran);
}

/// A playing song on a ready Soloist, at 42 s.
fn playing_at_42(name: &str) -> (Setup, SpotifyRoute, AddonSide) {
    let setup = setup(name);
    let _ = paired(&setup);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let mut addons = AddonSide::default();
    route.player(&load(window(1, 1, A, true)), &mut addons, Instant::now());
    let fake = playing_soloist(Login::Done);
    write_port(&setup, fake.port);
    starts(&mut route, &mut addons, 1);
    route.player(
        &PlayerCommand::Seek {
            position_ms: 42_000,
        },
        &mut addons,
        Instant::now(),
    );
    route.take_reports();
    addons.0.clear();
    (setup, route, addons)
}

#[test]
fn soloist_going_away_under_a_playing_song_starts_once_more_and_the_song_goes_on() {
    let (setup, mut route, mut addons) = playing_at_42("route-gone-again");
    let ran = setup.runs.count();
    setup.runs.end_last(1);
    pass(&mut route, &mut addons, Instant::now());
    let reports = route.take_reports();
    assert!(
        matches!(
            reports[..],
            [
                PlayerReport::Position { entry: at, position_ms: 42_000..43_000 },
                PlayerReport::Loading { entry: starts },
            ] if at == entry(1) && starts == entry(1)
        ),
        "the song waits where it was, it did not fail: {reports:?}"
    );
    assert_eq!(setup.runs.count(), ran + 1);
    assert_eq!(route.view().soloist.state, State::Starting);
    let fake = playing_soloist(Login::Done);
    write_port(&setup, fake.port);
    starts(&mut route, &mut addons, 1);
    let seek: serde_json::Value = serde_json::from_str(&heard(&fake, 4)[3]).unwrap();
    assert_eq!(seek["command"], "seek");
    let at = seek["position_ms"].as_u64().unwrap();
    assert!((42_000..43_000).contains(&at), "goes on at {at}");
    assert_eq!(addons.0, [], "nothing went to the add-on");
    // Once per song: going away again fails it, and nothing starts.
    setup.runs.end_last(1);
    pass(&mut route, &mut addons, Instant::now());
    assert_eq!(route.take_reports(), [failed(1)]);
    assert_eq!(setup.runs.count(), ran + 1);
}

/// What the listener sees of the song: whether it plays, whether it starts, and where it is.
fn shown(router: &Router) -> (bool, bool, u32) {
    match router.snapshot() {
        QueueSnapshot::Open {
            playing,
            play_pending,
            position_ms,
            ..
        } => (playing, play_pending, position_ms),
        QueueSnapshot::Locked { .. } => panic!("locked"),
    }
}

/// One pass of the core loop with the queue: commands to the route, reports back.
fn turn(router: &mut Router, route: &mut SpotifyRoute, addons: &mut AddonSide) {
    let now = Instant::now();
    route.poll(addons, now);
    for command in router.take_addon_commands() {
        route.player(&command, addons, now);
    }
    for report in route.take_reports() {
        router.report_addon(report);
    }
}

/// Takes turns until the song plays.
fn plays(router: &mut Router, route: &mut SpotifyRoute, addons: &mut AddonSide) {
    let until = Instant::now() + Duration::from_secs(5);
    while !shown(router).0 {
        assert!(Instant::now() < until, "still {:?}", shown(router));
        turn(router, route, addons);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_songs_time_stands_still_while_soloist_starts_again() {
    let setup = setup("route-still");
    let _ = paired(&setup);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let mut addons = AddonSide::default();
    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    let track = window(1, 1, A, true).current.unwrap().track;
    router.allow_addon_track(&track);
    router.relay(Inbound::Command(QueueCommand::PlayNow {
        track,
        origin: Origin::Pick,
    }));
    turn(&mut router, &mut route, &mut addons);
    let fake = playing_soloist(Login::Done);
    write_port(&setup, fake.port);
    plays(&mut router, &mut route, &mut addons);
    let seek = |router: &mut Router, position_ms| {
        router.relay(Inbound::Command(QueueCommand::SeekCommit { position_ms }));
    };
    seek(&mut router, 42_000);
    turn(&mut router, &mut route, &mut addons);

    setup.runs.end_last(1);
    turn(&mut router, &mut route, &mut addons);
    let (playing, starting, at) = shown(&router);
    assert!(!playing && starting, "it starts again");
    assert!((42_000..43_000).contains(&at), "stands at {at}");
    assert!(router.playhead().is_none(), "nothing is heard");
    thread::sleep(Duration::from_millis(300));
    turn(&mut router, &mut route, &mut addons);
    assert_eq!(shown(&router), (false, true, at));
    // A seek, a pause and Play while it starts.
    seek(&mut router, 90_000);
    turn(&mut router, &mut route, &mut addons);
    assert_eq!(shown(&router), (false, true, 90_000));
    for starting in [false, true] {
        router.relay(Inbound::Command(QueueCommand::TogglePlay));
        turn(&mut router, &mut route, &mut addons);
        assert_eq!(shown(&router), (false, starting, 90_000));
    }
    let fake = playing_soloist(Login::Done);
    write_port(&setup, fake.port);
    plays(&mut router, &mut route, &mut addons);
    let (.., at) = shown(&router);
    assert!((90_000..91_000).contains(&at), "goes on at {at}");
}

#[test]
fn a_start_once_more_that_goes_wrong_fails_the_song_without_the_add_on() {
    let (setup, mut route, mut addons) = playing_at_42("route-gone-twice");
    setup.runs.end_last(1);
    pass(&mut route, &mut addons, Instant::now());
    route.take_reports();
    let ran = setup.runs.count();
    setup.runs.end_last(1);
    pass(&mut route, &mut addons, Instant::now());
    assert_eq!(route.take_reports(), [failed(1)]);
    assert_eq!(addons.0, [], "nothing went to the add-on");
    pass(&mut route, &mut addons, Instant::now());
    assert_eq!(setup.runs.count(), ran);
}

#[test]
fn soloist_that_quits_normally_or_is_turned_off_is_not_started_again() {
    let (setup, mut route, mut addons) = playing_at_42("route-quit");
    let ran = setup.runs.count();
    setup.runs.end_last(0);
    pass(&mut route, &mut addons, Instant::now());
    assert_eq!(route.take_reports(), [failed(1)]);
    assert_eq!(setup.runs.count(), ran);
    let (setup, mut route, mut addons) = playing_at_42("route-off");
    let ran = setup.runs.count();
    route.soloist_mut().set_use(false);
    pass(&mut route, &mut addons, Instant::now());
    assert_eq!(route.take_reports(), [failed(1)]);
    assert_eq!(setup.runs.count(), ran);
}

#[test]
fn uninstalling_the_add_on_removes_soloist_and_keeps_the_switch_off() {
    let setup = setup("route-uninstall");
    let folder = setup.dir.join(super::FOLDER);
    let key = folder.join("data").join("made-up-key");
    std::fs::create_dir_all(key.parent().unwrap()).unwrap();
    std::fs::write(&key, "made up").unwrap();

    // Turning it off removes nothing.
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    route.soloist_mut().set_use(false);
    assert!(key.exists());
    route.from_addons(Vec::new(), vec![SpotifyNews::Uninstalled], Instant::now());
    assert!(!key.exists());
    assert!(!route.view().soloist.use_soloist);
    assert_eq!(route.view().soloist.problem, None);
}

#[cfg(windows)]
#[test]
fn a_removal_that_fails_says_so_and_is_tried_again_at_the_next_start() {
    use std::os::windows::fs::OpenOptionsExt;
    let setup = setup("route-uninstall-held");
    let key = setup
        .dir
        .join(super::FOLDER)
        .join("data")
        .join("made-up-key");
    std::fs::create_dir_all(key.parent().unwrap()).unwrap();
    std::fs::write(&key, "made up").unwrap();
    // No sharing, so the file can't be deleted while it is open.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&key)
        .unwrap();

    ask_removal(&setup.dir);
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    assert_eq!(route.view().soloist.problem, Some(Problem::RemoveFailed));
    // A cancelled pairing does not hide it.
    route.soloist_mut().clear_problem();
    assert_eq!(route.view().soloist.problem, Some(Problem::RemoveFailed));
    assert!(setup.dir.join(REMOVAL_FILE).exists());
    drop(held);

    let again = SpotifyRoute::new(&setup.dir, launcher(&setup));
    assert_eq!(again.view().soloist.problem, None);
    assert!(!key.exists());
    assert!(!setup.dir.join(REMOVAL_FILE).exists());
}

#[test]
fn soloist_stops_after_half_an_hour_and_play_starts_it_again_where_the_song_was() {
    let setup = setup("route-idle");
    let _ = paired(&setup);
    std::fs::write(setup.dir.join(MARK_FILE), r#"{"refused":true}"#).unwrap();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    let fake = fake_soloist(true);
    route.soloist_mut().start(Instant::now()).unwrap();
    write_port(&setup, fake.port);
    route_ready(&mut route);
    let mut addons = AddonSide::default();
    let now = Instant::now();
    route.player(&load(window(1, 1, A, true)), &mut addons, now);
    fake.out.send(Out::Text(track(A))).unwrap();
    fake.out.send(Out::Text(status("playing"))).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !route
        .take_reports()
        .iter()
        .any(|report| matches!(report, PlayerReport::Started { .. }))
    {
        assert!(Instant::now() < until);
        route.poll(&mut AddonSide::default(), Instant::now());
        thread::sleep(Duration::from_millis(5));
    }
    // A playing song keeps it, however long.
    route.poll(&mut AddonSide::default(), now + IDLE_LIMIT * 2);
    assert_eq!(route.view().soloist.state, State::Ready);
    let paused_at = now + IDLE_LIMIT * 2;
    route.player(&PlayerCommand::Pause, &mut addons, paused_at);
    route.player(
        &PlayerCommand::Seek {
            position_ms: 42_000,
        },
        &mut addons,
        paused_at,
    );
    route.poll(
        &mut AddonSide::default(),
        paused_at + IDLE_LIMIT - Duration::from_secs(1),
    );
    assert_eq!(route.view().soloist.state, State::Ready);
    route.poll(&mut AddonSide::default(), paused_at + IDLE_LIMIT);
    assert_eq!(route.view().soloist.state, State::Stopped);
    route.player(&PlayerCommand::Play, &mut addons, paused_at + IDLE_LIMIT);
    assert_eq!(route.view().soloist.state, State::Starting);
    let fake = playing_soloist(Login::Done);
    write_port(&setup, fake.port);
    route.take_reports();
    starts(&mut route, &mut addons, 1);
    let commands = heard(&fake, 4);
    assert!(commands[2].contains(A) && commands[3].contains("42000"));
}

#[test]
fn codes_saved_without_a_salt_are_dropped_and_each_file_has_its_own() {
    let setup = setup("route-salt");
    std::fs::write(
        setup.dir.join(MARK_FILE),
        r#"{"played":false,"refusedSongs":["0000000000000000"]}"#,
    )
    .unwrap();
    let mut route = SpotifyRoute::new(&setup.dir, launcher(&setup));
    route.from_addons(Vec::new(), vec![refusal(1)], Instant::now());
    assert!(!route.view().refused);
    let read = || std::fs::read_to_string(setup.dir.join(MARK_FILE)).unwrap();
    let first = read();
    assert!(!first.contains("0000000000000000") && first.contains(r#""salt":""#));
    route.from_addons(Vec::new(), vec![SpotifyNews::SignedOut], Instant::now());
    route.from_addons(Vec::new(), vec![refusal(1)], Instant::now());
    assert_ne!(read(), first, "another salt, so another code");
}
