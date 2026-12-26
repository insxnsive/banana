use super::*;

mod apple;

use crate::ids::{CatalogId, LibraryId, LocalId, SourceId};
use crate::track::{PlainText, SourceKind};

fn session() -> Session {
    let mut session = Session::new(SessionConfig {
        shuffle_seed: 42,
        ..SessionConfig::default()
    });
    session.handle(Input::Account(AccountEvent::Reauthorized {
        result: AccountMatch::Confirmed,
    }));
    session
}

fn track(name: &str) -> TrackMeta {
    TrackMeta {
        identity: TrackIdentity::Catalog(CatalogId::new(name).unwrap()),
        library_id: None,
        title: PlainText::sanitize(name),
        artist: PlainText::sanitize("Artist"),
        album: None,
        duration_ms: Some(10_000),
    }
}

fn source(name: &str) -> SourceRef {
    SourceRef {
        kind: SourceKind::Playlist,
        id: SourceId::new(name).unwrap(),
        title: PlainText::sanitize(name),
    }
}

fn command(session: &mut Session, command: Command) -> Vec<Effect> {
    session.handle(Input::Command(command))
}

fn pick(session: &mut Session, name: &str) -> Vec<Effect> {
    command(session, Command::PlayNext { track: track(name) })
}

fn start(session: &mut Session, name: &str, titles: &[&str], start_at: u32) -> Vec<Effect> {
    command(
        session,
        Command::StartCollection {
            source: source(name),
            tracks: titles.iter().map(|title| track(title)).collect(),
            start_at,
            picked: false,
        },
    )
}

fn prompt(effects: &[Effect]) -> &KeepQueuePrompt {
    effects
        .iter()
        .find_map(|effect| {
            if let Effect::Prompt(prompt) = effect {
                Some(prompt)
            } else {
                None
            }
        })
        .unwrap()
}

fn notice(effects: &[Effect]) -> &Notice {
    let Some(Effect::Notice(notice)) = effects.last() else {
        panic!("notice missing")
    };
    notice
}

fn window(effects: &[Effect]) -> &PlayerWindow {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Player(PlayerCommand::LoadWindow(window)) => Some(window),
            _ => None,
        })
        .unwrap()
}

fn titles(entries: &[Entry]) -> Vec<&str> {
    entries
        .iter()
        .map(|entry| entry.track.title.as_str())
        .collect()
}

fn undo(session: &mut Session, scope: UndoScope) -> Vec<Effect> {
    command(session, Command::Undo { scope })
}

fn assert_undo_preserves_playback(effects: &[Effect]) {
    assert!(matches!(
        effects,
        [
            Effect::State(_),
            Effect::Player(PlayerCommand::LoadWindow(_)),
            Effect::Notice(_)
        ]
    ));
}

#[test]
fn picks_are_newest_first_and_play_now_only_consumes_first_match() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    let old_current = s.queue.current.as_ref().unwrap().id;
    let b = s.queue.lane[0].id;
    pick(&mut s, "P");
    let effects = pick(&mut s, "Q");
    let q = s.queue.picks[0].id;
    assert_eq!(titles(&s.queue.picks), ["Q", "P"]);
    assert_eq!(
        window(&effects).current.as_ref().unwrap().entry,
        old_current
    );
    assert_eq!(window(&effects).next[0].as_ref().unwrap().entry, q);
    assert_eq!(notice(&effects).kind.text(), "Added Q · Then P");
    command(
        &mut s,
        Command::PlayNow {
            track: track("Q"),
            origin: Origin::Pick,
        },
    );
    assert_eq!(s.queue.current.as_ref().unwrap().id, q);
    command(
        &mut s,
        Command::PlayNow {
            track: track("B"),
            origin: Origin::Pick,
        },
    );
    assert_ne!(s.queue.current.as_ref().unwrap().id, b);
    assert_eq!(s.queue.lane[0].id, b);
}

#[test]
fn keep_queue_replaces_stale_prompt_and_recomputes_after_playback_changes() {
    let mut s = session();
    start(&mut s, "base", &["A", "B"], 0);
    pick(&mut s, "P");
    let first = start(&mut s, "first", &["A", "C"], 0);
    let offer = start(&mut s, "second", &["A", "A", "B", "D"], 1);
    let offer = prompt(&offer);
    assert_eq!(
        (offer.total, offer.already_queued, offer.surviving_picks),
        (4, 3, 1)
    );
    let stale = Command::ResolveKeepQueue {
        prompt: prompt(&first).id,
        choice: KeepQueueChoice::StartInstead,
    };
    assert_eq!(s.validate(&stale), Err(CoreError::StalePrompt));
    assert!(command(&mut s, stale).is_empty());
    command(&mut s, Command::Next);
    let effects = command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: offer.id,
            choice: KeepQueueChoice::AddOnlyNew,
        },
    );
    assert_eq!(titles(&s.queue.lane), ["B", "A", "D"]);
    assert_eq!(notice(&effects).kind, NoticeKind::AddedToEnd { added: 2 });
}

#[test]
fn collection_empty_out_of_range_cancel_and_nothing_new_leave_queue_unchanged() {
    let mut s = session();
    assert!(start(&mut s, "empty", &[], 0).is_empty());
    assert!(start(&mut s, "invalid", &["A"], 1).is_empty());
    start(&mut s, "base", &["A", "B"], 0);
    let snapshot = s.snapshot();
    let offer = start(&mut s, "another", &["B"], 0);
    assert!(!prompt(&offer).only_new_enabled);
    assert!(
        command(
            &mut s,
            Command::ResolveKeepQueue {
                prompt: prompt(&offer).id,
                choice: KeepQueueChoice::Cancel,
            }
        )
        .is_empty()
    );
    let offer = start(&mut s, "another", &["A", "B"], 0);
    let effects = command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: prompt(&offer).id,
            choice: KeepQueueChoice::AddOnlyNew,
        },
    );
    assert_eq!(notice(&effects).kind, NoticeKind::NothingNew);
    assert_eq!(s.snapshot(), snapshot);
}

#[test]
fn uploads_dedup_by_library_identity_and_add_all_keeps_deliberate_repeats() {
    let mut s = session();
    start(&mut s, "base", &["A", "B"], 0);
    let mut upload = track("A");
    upload.identity = TrackIdentity::LibraryUpload(LibraryId::new("i.A").unwrap());
    let request = Command::StartCollection {
        source: source("upload"),
        tracks: vec![track("A"), upload.clone(), upload.clone()],
        start_at: 0,
        picked: false,
    };
    let offer = command(&mut s, request.clone());
    assert_eq!(prompt(&offer).already_queued, 1);
    command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: prompt(&offer).id,
            choice: KeepQueueChoice::AddOnlyNew,
        },
    );
    assert_eq!(s.queue.lane[1].track.identity, upload.identity);
    let offer = command(&mut s, request);
    command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: prompt(&offer).id,
            choice: KeepQueueChoice::AddAll,
        },
    );
    assert_eq!(titles(&s.queue.lane), ["B", "A", "A", "A", "A"]);
}

#[test]
fn swaps_stay_within_group_and_source_and_undo_preserves_current() {
    let mut s = session();
    start(&mut s, "base", &["A", "B", "C"], 0);
    pick(&mut s, "P");
    let next = s.queue.lane[0].id;
    let current = s.queue.current.clone();
    assert_eq!(
        s.validate(&Command::Move {
            entry: next,
            direction: MoveDirection::Up
        }),
        Err(CoreError::CrossGroupMove)
    );
    let offer = start(&mut s, "addition", &["D"], 0);
    command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: prompt(&offer).id,
            choice: KeepQueueChoice::AddAll,
        },
    );
    assert_eq!(
        s.validate(&Command::Move {
            entry: s.queue.lane[2].id,
            direction: MoveDirection::Up,
        }),
        Err(CoreError::CrossGroupMove)
    );
    let effects = command(
        &mut s,
        Command::Move {
            entry: next,
            direction: MoveDirection::Down,
        },
    );
    assert_eq!(notice(&effects).kind.text(), "B moved to 3");
    let effects = undo(&mut s, UndoScope::Global);
    assert_undo_preserves_playback(&effects);
    assert_eq!(notice(&effects).kind.text(), "B is back at position 2.");
    assert_eq!(titles(&s.queue.lane), ["B", "C", "D"]);
    assert_eq!(s.queue.current, current);
}

#[test]
fn undo_jump_restores_two_groups_without_promoting_skips_to_current() {
    let mut s = session();
    start(&mut s, "base", &["A", "B", "C", "D"], 0);
    pick(&mut s, "P");
    let target = s.queue.lane[2].id;
    command(&mut s, Command::Jump { entry: target });
    assert_eq!(s.history.len(), 4);
    let effects = undo(&mut s, UndoScope::Global);
    assert_undo_preserves_playback(&effects);
    assert_eq!(titles(&s.queue.picks), ["P"]);
    assert_eq!(titles(&s.queue.lane), ["B", "C"]);
    assert_eq!(s.queue.current.as_ref().unwrap().id, target);
    assert_eq!(s.history.len(), 4);
    assert_eq!(
        notice(&effects).kind.text(),
        "3 skipped songs are back in Up next."
    );
}

#[test]
fn undo_source_change_removes_opening_entry_returned_by_previous() {
    let mut s = session();
    start(&mut s, "base", &["A", "B", "C"], 0);
    pick(&mut s, "P");
    let offer = start(&mut s, "other", &["D", "E", "F"], 1);
    command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: prompt(&offer).id,
            choice: KeepQueueChoice::StartInstead,
        },
    );
    assert_eq!(s.queue.current.as_ref().unwrap().track.title.as_str(), "E");
    command(&mut s, Command::Previous);
    assert_eq!(titles(&s.queue.lane), ["E", "F"]);
    let effects = undo(&mut s, UndoScope::Global);
    assert_undo_preserves_playback(&effects);
    assert_eq!(
        notice(&effects).kind.text(),
        "base is back. A stays current."
    );
    assert_eq!(titles(&s.queue.lane), ["B", "C"]);
    assert_eq!(titles(&s.queue.picks), ["P"]);
}

#[test]
fn notice_token_is_lifo_global_skips_played_edits_and_sixth_evicts() {
    let mut s = session();
    let first = notice(&pick(&mut s, "A")).undo.unwrap();
    let second = notice(&pick(&mut s, "B")).undo.unwrap();
    let effects = undo(&mut s, UndoScope::Notice(first));
    assert!(matches!(
        notice(&effects).kind,
        NoticeKind::UndoUnavailable {
            why: UndoUnavailable::Superseded,
            ..
        }
    ));
    command(&mut s, Command::Next);
    let effects = undo(&mut s, UndoScope::Notice(second));
    assert_eq!(
        notice(&effects).kind.text(),
        "That edit is no longer available. B already played."
    );
    assert_eq!(s.undo.len(), 2);
    assert_undo_preserves_playback(&undo(&mut s, UndoScope::Global));
    assert!(s.queue.picks.is_empty());
    assert_eq!(
        notice(&undo(&mut s, UndoScope::Global)).kind,
        NoticeKind::NothingToUndo
    );
    let first = notice(&pick(&mut s, "A")).undo.unwrap();
    for name in ["B", "C", "D", "E", "F"] {
        pick(&mut s, name);
    }
    assert_eq!(s.undo.len(), UNDO_DEPTH);
    let effects = undo(&mut s, UndoScope::Notice(first));
    assert!(matches!(
        notice(&effects).kind,
        NoticeKind::UndoUnavailable {
            why: UndoUnavailable::Evicted,
            ..
        }
    ));
}

#[test]
fn reinsert_resolves_next_neighbor_then_front_or_end() {
    let mut s = session();
    start(&mut s, "base", &["A", "B", "C", "D"], 0);
    let c = s.queue.lane[1].id;
    command(&mut s, Command::Remove { entry: c });
    undo(&mut s, UndoScope::Global);
    assert_eq!(titles(&s.queue.lane), ["B", "C", "D"]);
    command(&mut s, Command::Remove { entry: c });
    let d = s.queue.lane[1].id;
    command(&mut s, Command::Jump { entry: d });
    // Jump's skipped B is restored to the lane first.
    undo(&mut s, UndoScope::Global);
    undo(&mut s, UndoScope::Global);
    assert_eq!(titles(&s.queue.lane), ["C", "B"]);
    let last = s.queue.lane[1].id;
    command(&mut s, Command::Remove { entry: last });
    undo(&mut s, UndoScope::Global);
    assert_eq!(titles(&s.queue.lane), ["C", "B"]);
}

#[test]
fn would_change_is_pure_for_unavailable_reinsert_and_noop_source_restore() {
    let mut s = session();
    start(&mut s, "base", &["A", "B"], 0);
    let original = s.snapshot();
    let action = UndoAction::RestoreSource {
        added: Vec::new(),
        previous_lane: s.queue.lane.clone(),
        previous_source: s.queue.lane_source.clone(),
        returned: Default::default(),
    };
    assert_eq!(
        action.would_change(&s.queue),
        Some(UndoUnavailable::NoEffect)
    );
    let mut entry = s.queue.lane[0].clone();
    entry.id = EntryId::from_raw(1000);
    entry.origin = Origin::Source {
        source: source("other"),
        position: 0,
        lane_seq: 3,
    };
    let action = UndoAction::Reinsert {
        entry,
        group: Group::Lane,
        prev_neighbor: None,
        next_neighbor: None,
        was_last: true,
        was_played: false,
    };
    assert_eq!(
        action.would_change(&s.queue),
        Some(UndoUnavailable::SourceChanged)
    );
    assert_eq!(s.snapshot(), original);
}

#[test]
fn previous_reuses_occurrence_preserves_pause_and_restarts_after_threshold() {
    let mut s = session();
    start(&mut s, "base", &["A", "B", "C"], 0);
    let first = s.queue.current.as_ref().unwrap().id;
    command(&mut s, Command::Next);
    let second = s.queue.current.as_ref().unwrap().id;
    command(&mut s, Command::TogglePlay);
    command(&mut s, Command::SeekCommit { position_ms: 3001 });
    let effects = command(&mut s, Command::Previous);
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::State(_),
            Effect::Player(PlayerCommand::Seek { position_ms: 0 })
        ]
    ));
    assert_eq!(s.queue.current.as_ref().unwrap().id, second);
    command(&mut s, Command::SeekCommit { position_ms: 3000 });
    let effects = command(&mut s, Command::Previous);
    assert_eq!(s.queue.current.as_ref().unwrap().id, first);
    assert_eq!(s.queue.lane[0].id, second);
    assert!(!window(&effects).playing);
    assert!(s.history.is_empty());
}

#[test]
fn history_caps_at_one_hundred_entries() {
    let mut s = session();
    for index in 0..103 {
        command(
            &mut s,
            Command::PlayNow {
                track: track(&format!("song{index}")),
                origin: Origin::Pick,
            },
        );
    }
    assert_eq!(s.history.len(), HISTORY_CAP);
    for _ in 0..HISTORY_CAP {
        command(&mut s, Command::Previous);
    }
    assert_eq!(
        s.queue.current.as_ref().unwrap().track.title.as_str(),
        "song2"
    );
}

#[test]
fn seek_preview_and_cancel_are_display_only_and_switching_track_clears_preview() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let current = s.queue.current.as_ref().unwrap().id;
    s.handle(Input::Player(PlayerReport::Position {
        entry: current,
        position_ms: 800,
    }));
    for position_ms in [1000, 1100, 1200] {
        assert!(matches!(
            command(&mut s, Command::SeekPreview { position_ms }).as_slice(),
            [Effect::Position { entry, position_ms: shown }] if *entry == current && *shown == position_ms
        ));
    }
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            position_ms: 1200,
            ..
        }
    ));
    assert!(
        s.handle(Input::Player(PlayerReport::Position {
            entry: current,
            position_ms: 850
        }))
        .is_empty()
    );
    assert!(matches!(
        command(&mut s, Command::SeekCancel).as_slice(),
        [Effect::Position {
            position_ms: 800,
            ..
        }]
    ));
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            position_ms: 800,
            ..
        }
    ));
    let effects = command(&mut s, Command::SeekCommit { position_ms: 900 });
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::State(_),
            Effect::Player(PlayerCommand::Seek { position_ms: 900 })
        ]
    ));
    command(&mut s, Command::SeekPreview { position_ms: 5000 });
    command(&mut s, Command::Next);
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open { position_ms: 0, .. }
    ));
}

#[test]
fn a_position_report_moves_the_place_without_the_queue() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let current = s.queue.current.as_ref().unwrap().id;
    let revision = s.resume_revision();
    let effects = s.handle(Input::Player(PlayerReport::Position {
        entry: current,
        position_ms: 250,
    }));
    assert_eq!(
        effects,
        [Effect::Position {
            entry: current,
            position_ms: 250
        }]
    );
    assert_ne!(s.resume_revision(), revision, "the saved place follows it");
    let QueueSnapshot::Open {
        current: Some(view),
        lane,
        upcoming_count,
        position_ms,
        ..
    } = s.snapshot_of_current()
    else {
        panic!("open snapshot");
    };
    assert_eq!((view.entry.id, position_ms), (current, 250));
    assert_eq!((lane.len(), upcoming_count), (0, 1));
}

#[test]
fn shuffle_is_deterministic_and_an_appended_batch_stays_at_end() {
    fn scenario() -> Vec<String> {
        let mut s = session();
        start(&mut s, "list", &["A", "B", "C", "D", "E", "F"], 0);
        pick(&mut s, "P");
        pick(&mut s, "Q");
        command(&mut s, Command::SetShuffle { on: true });
        let ordered = s.queue.lane.clone();
        let offer = start(&mut s, "batch", &["G", "H", "I", "J"], 0);
        command(
            &mut s,
            Command::ResolveKeepQueue {
                prompt: prompt(&offer).id,
                choice: KeepQueueChoice::AddAll,
            },
        );
        assert_eq!(&s.queue.lane[..ordered.len()], ordered);
        assert_eq!(titles(&s.queue.picks), ["Q", "P"]);
        let order = titles(&s.queue.lane)
            .into_iter()
            .map(str::to_owned)
            .collect();
        command(&mut s, Command::SetShuffle { on: false });
        assert_eq!(
            titles(&s.queue.lane),
            ["B", "C", "D", "E", "F", "G", "H", "I", "J"]
        );
        order
    }
    let order = scenario();
    assert_eq!(order, scenario());
    assert_ne!(&order[..5], ["B", "C", "D", "E", "F"]);
}

#[test]
fn repeat_all_refills_in_advance_with_fresh_ids_and_never_repeats_picks() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    let ids: Vec<_> = s
        .queue
        .current
        .iter()
        .chain(&s.queue.lane)
        .map(|entry| entry.id)
        .collect();
    command(
        &mut s,
        Command::SetRepeat {
            mode: RepeatMode::All,
        },
    );
    pick(&mut s, "P");
    for _ in 0..3 {
        command(&mut s, Command::Next);
    }
    assert_eq!(titles(&s.queue.lane), ["A", "B", "C"]);
    assert!(s.queue.lane.iter().all(|entry| !ids.contains(&entry.id)));
    repeat_off(&mut s);
    assert!(s.queue.lane.is_empty(), "the next round has not begun");
    repeat_all(&mut s);
    command(&mut s, Command::Next);
    let current = s.queue.current.clone();
    repeat_off(&mut s);
    assert_eq!(titles(&s.queue.lane), ["B", "C"], "this round plays on");
    assert_eq!(s.queue.current, current);
}

#[test]
fn repeat_one_uses_same_occurrence_and_explicit_next_still_advances() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    command(
        &mut s,
        Command::SetRepeat {
            mode: RepeatMode::One,
        },
    );
    let current = s.queue.current.as_ref().unwrap().id;
    let effects = s.handle(Input::Player(PlayerReport::Ended { entry: current }));
    assert!(effects.contains(&Effect::Player(PlayerCommand::Seek { position_ms: 0 })));
    assert!(s.history.is_empty());
    assert_eq!(s.queue.current.as_ref().unwrap().id, current);
    command(&mut s, Command::Next);
    assert_ne!(s.queue.current.as_ref().unwrap().id, current);
}

#[test]
fn natural_end_stays_at_end_and_play_restarts_only_when_requested() {
    let mut s = session();
    start(&mut s, "list", &["A"], 0);
    let current = s.queue.current.as_ref().unwrap().id;
    let effects = s.handle(Input::Player(PlayerReport::Ended { entry: current }));
    assert_eq!(notice(&effects).kind, NoticeKind::EndOfQueue);
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            position_ms: 10_000,
            can_next: false,
            can_edit: false,
            ..
        }
    ));
    let effects = command(&mut s, Command::TogglePlay);
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::State(_),
            Effect::Player(PlayerCommand::Seek { position_ms: 0 }),
            Effect::Player(PlayerCommand::Play)
        ]
    ));
    assert_eq!(s.queue.current.as_ref().unwrap().id, current);
}

#[test]
fn a_held_queue_stays_where_it_is_when_the_song_fails() {
    for held in [true, false] {
        let mut s = session();
        start(&mut s, "list", &["A", "B", "C"], 0);
        command(&mut s, Command::Next);
        let current = s.queue.current.as_ref().unwrap().id;
        s.handle(Input::Player(PlayerReport::Started { entry: current }));
        command(&mut s, Command::HoldQueue { on: held });
        s.handle(Input::Player(PlayerReport::Failed {
            entry: current,
            reason: UnavailableReason::Unknown,
        }));
        let stayed = s.queue.current.as_ref().unwrap().id == current;
        assert_eq!(stayed, held, "held: {held}");
    }
}

#[test]
fn a_held_queue_stops_at_the_song_s_end_and_moves_again_once_let_go() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    pick(&mut s, "Queued");
    let current = s.queue.current.as_ref().unwrap().id;
    let effects = command(&mut s, Command::HoldQueue { on: true });
    assert_eq!(
        window(&effects).next,
        [None, None],
        "nothing is lined up for a gapless start"
    );
    let again = command(&mut s, Command::HoldQueue { on: true });
    assert!(
        !again
            .iter()
            .any(|effect| matches!(effect, Effect::Player(PlayerCommand::LoadWindow(_)))),
        "held twice changes nothing"
    );
    let effects = s.handle(Input::Player(PlayerReport::Ended { entry: current }));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Notice(_)))
    );
    assert_eq!(
        s.queue.current.as_ref().unwrap().id,
        current,
        "the song stays at its end"
    );
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            position_ms: 10_000,
            ..
        }
    ));
    assert_eq!(titles(&s.queue.picks), ["Queued"]);
    assert_eq!(
        titles(&s.queue.lane),
        ["B", "C"],
        "the listener's own queue is kept"
    );
    let effects = command(&mut s, Command::HoldQueue { on: false });
    assert!(
        window(&effects).next[0].is_some(),
        "the queue is lined up again"
    );
    command(&mut s, Command::Next);
    assert_eq!(
        s.queue.current.as_ref().unwrap().track.title.as_str(),
        "Queued"
    );
}

#[test]
fn window_revisions_retry_identity_cache_and_skip_are_occurrence_safe() {
    let mut s = session();
    let effects = start(&mut s, "list", &["A", "B", "C", "B"], 0);
    let rev = window(&effects).rev;
    let b = s.queue.lane[0].id;
    let c = s.queue.lane[1].id;
    assert_eq!(s.availability(&s.queue.lane[2]), Availability::Queued);
    s.handle(Input::Player(PlayerReport::Accepted { rev, entry: b }));
    s.handle(Input::Player(PlayerReport::Accepted { rev, entry: c }));
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            next_two_confirmed: true,
            ..
        }
    ));
    let reason = UnavailableReason::NotInStorefront;
    s.handle(Input::Player(PlayerReport::Rejected {
        rev,
        entry: b,
        reason,
    }));
    assert_eq!(
        s.availability(&s.queue.lane[2]),
        Availability::Unavailable { reason }
    );
    let retry = command(&mut s, Command::RetryEntry { entry: b });
    assert_eq!(window(&retry).next[0].as_ref().unwrap().entry, b);
    assert_eq!(s.availability(&s.queue.lane[0]), Availability::Checking);
    assert!(
        s.handle(Input::Player(PlayerReport::Rejected {
            rev,
            entry: b,
            reason
        }))
        .is_empty()
    );
    s.handle(Input::Player(PlayerReport::Rejected {
        rev: window(&retry).rev,
        entry: b,
        reason,
    }));
    command(&mut s, Command::SkipUnavailable { entry: b });
    assert!(s.entry(b).is_none());
    assert_undo_preserves_playback(&undo(&mut s, UndoScope::Global));
    assert_eq!(s.queue.lane[0].id, b);
    assert_eq!(
        s.availability(&s.queue.lane[0]),
        Availability::Unavailable { reason }
    );
}

#[test]
fn a_restricted_current_failure_stays_paused_on_the_same_entry_without_advancing() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 1);
    let current = s.queue.current.as_ref().expect("current").id;
    let upcoming = s.queue.upcoming().next().map(|entry| entry.id);
    let effects = s.handle(Input::Player(PlayerReport::Failed {
        entry: current,
        reason: UnavailableReason::Restricted,
    }));
    assert_eq!(
        s.queue.current.as_ref().map(|entry| entry.id),
        Some(current)
    );
    assert_eq!(s.queue.upcoming().next().map(|entry| entry.id), upcoming);
    assert_eq!(
        s.availability(s.queue.current.as_ref().unwrap()),
        Availability::Unavailable {
            reason: UnavailableReason::Restricted
        }
    );
    assert!(
        matches!(s.snapshot(), QueueSnapshot::Open { current: Some(entry), playing: false, play_pending: false, .. } if entry.entry.id == current)
    );
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            Effect::Player(PlayerCommand::Play | PlayerCommand::Seek { .. })
        )),
        "no previous or next occurrence is started by a restricted failure: {effects:?}"
    );
}

#[test]
fn a_song_with_a_new_id_keeps_its_first_one_in_every_round_of_repeat_all() {
    let old_ids = |s: &Session| {
        let QueueSnapshot::Open { lane, .. } = s.snapshot() else {
            panic!("open")
        };
        lane.into_iter()
            .map(|row| (row.entry.track.identity, row.moved_from))
            .collect::<Vec<_>>()
    };
    let id = |name: &str| track(name).identity;
    // Moved while it waits, and moved after it played and left the history: only the round still knows that one.
    for (moved, history_cap) in [("B", 100), ("A", 0)] {
        let mut s = session();
        s.config.history_cap = history_cap;
        start(&mut s, "list", &["A", "B", "C"], 0);
        repeat_all(&mut s);
        if moved == "A" {
            command(&mut s, Command::Next);
        }
        s.handle(Input::SongMoved {
            from: id(moved),
            to: id("New"),
        });
        while s.queue.current.as_ref().unwrap().track.identity != id("C") {
            command(&mut s, Command::Next);
        }
        let round: Vec<_> = ["A", "B", "C"]
            .into_iter()
            .map(|name| match name == moved {
                true => (id("New"), Some(id(name))),
                false => (id(name), None),
            })
            .collect();
        assert_eq!(old_ids(&s), round, "the next round, {moved} moved");
        // And the one after it.
        for _ in 0..3 {
            command(&mut s, Command::Next);
        }
        assert_eq!(old_ids(&s), round, "the round after that, {moved} moved");
    }
}

#[test]
fn a_song_with_a_new_id_keeps_its_rows_and_is_checked_again() {
    let (old, new) = (track("B").identity, track("B2").identity);
    let moved = || Input::SongMoved {
        from: old.clone(),
        to: new.clone(),
    };
    let mut s = session();
    let rev = window(&start(&mut s, "list", &["A", "B", "C", "B"], 0)).rev;
    let b = s.queue.lane[0].id;
    s.handle(Input::Player(PlayerReport::Rejected {
        rev,
        entry: b,
        reason: UnavailableReason::Unknown,
    }));
    let effects = s.handle(moved());
    let next = window(&effects).next[0].clone().expect("next");
    assert_eq!((next.entry, &next.track.identity), (b, &new));
    assert_eq!(next.track.title.as_str(), "B");
    assert_eq!(s.queue.lane[2].track.identity, new, "every row of the song");
    assert_eq!(s.availability(&s.queue.lane[0]), Availability::Checking);
    assert!(s.handle(moved()).is_empty(), "nothing left to change");
    // The page hears the id its rows still list, on every row of the song and only there.
    let QueueSnapshot::Open { lane, current, .. } = s.snapshot() else {
        panic!("open")
    };
    assert_eq!(lane[0].moved_from.as_ref(), Some(&old));
    assert_eq!(lane[2].moved_from.as_ref(), Some(&old));
    assert_eq!(lane[1].moved_from, None);
    assert_eq!(current.unwrap().moved_from, None);
    // Moved again, the rows still list the first id.
    let newer = track("B3").identity;
    s.handle(Input::SongMoved {
        from: new.clone(),
        to: newer.clone(),
    });
    let QueueSnapshot::Open { lane, .. } = s.snapshot() else {
        panic!("open")
    };
    assert_eq!(
        (&lane[0].entry.track.identity, lane[0].moved_from.as_ref()),
        (&newer, Some(&old))
    );
    // Cleared and brought back with Undo, the rows still know it.
    command(&mut s, Command::ClearQueue);
    command(
        &mut s,
        Command::Undo {
            scope: UndoScope::Global,
        },
    );
    let QueueSnapshot::Open { lane, .. } = s.snapshot() else {
        panic!("open")
    };
    assert_eq!(lane[0].moved_from.as_ref(), Some(&old));

    // The current song is loaded again, unless it plays after all.
    for plays in [false, true] {
        let mut s = session();
        start(&mut s, "list", &["B", "A"], 0);
        let entry = s.queue.current.as_ref().unwrap().id;
        if plays {
            s.handle(Input::Player(PlayerReport::Started { entry }));
        }
        let effects = s.handle(moved());
        assert_eq!(effects.is_empty(), plays);
        if !plays {
            let window = window(&effects);
            assert_eq!(window.current.as_ref().unwrap().track.identity, new);
            assert!(window.playing);
        }
    }
}

/// The catalog check of an upcoming song can be wrong: at its turn the player decides.
#[test]
fn a_song_the_catalog_missed_loses_its_warning_when_it_plays_and_keeps_it_when_it_fails() {
    let known = UnavailableReason::NotInStorefront;
    for (failure, shown) in [
        (None, None),
        (Some(UnavailableReason::Unknown), Some(known)),
        (
            Some(UnavailableReason::Restricted),
            Some(UnavailableReason::Restricted),
        ),
    ] {
        let mut s = session();
        let rev = window(&start(&mut s, "list", &["A", "B"], 0)).rev;
        let b = s.queue.lane[0].id;
        s.handle(Input::Player(PlayerReport::Rejected {
            rev,
            entry: b,
            reason: known,
        }));
        command(&mut s, Command::Next);
        assert_eq!(s.queue.current.as_ref().unwrap().id, b, "it gets its turn");
        s.handle(Input::Player(match failure {
            None => PlayerReport::Started { entry: b },
            Some(reason) => PlayerReport::Failed { entry: b, reason },
        }));
        let current = s.queue.current.as_ref().unwrap();
        assert_eq!(current.id, b);
        assert_eq!(s.unavailable.get(&current.track.identity).copied(), shown);
        assert_eq!(s.playing, failure.is_none());
    }
}

#[test]
fn a_buffered_song_removed_by_listener_is_reconstructed_from_previous_window() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    let a = s.queue.current.as_ref().unwrap().id;
    let b = s.queue.lane[0].id;
    command(&mut s, Command::Remove { entry: b });
    s.handle(Input::Player(PlayerReport::Ended { entry: a }));
    let effects = s.handle(Input::Player(PlayerReport::Started { entry: b }));
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::State(_),
            Effect::Player(PlayerCommand::LoadWindow(_)),
            Effect::Notice(_)
        ]
    ));
    assert_eq!(s.queue.current.as_ref().unwrap().id, b);
    assert_eq!(titles(&s.queue.lane), ["C"]);
    assert_eq!(s.queue.lane_source, Some(source("list")));
    assert_eq!(
        notice(&effects).kind.text(),
        "Now playing B. The queue was updated to match."
    );
    assert!(
        s.handle(Input::Player(PlayerReport::Ended { entry: a }))
            .is_empty()
    );
    assert!(
        s.handle(Input::Player(PlayerReport::Position {
            entry: a,
            position_ms: 800
        }))
        .is_empty()
    );
    assert_eq!(
        notice(&undo(&mut s, UndoScope::Global)).kind,
        NoticeKind::NothingToUndo
    );
}

/// The engine says that a song fades in just before it starts, so the first snapshot of that song already has it.
#[test]
fn the_snapshot_says_for_how_long_the_current_song_fades_in() {
    let fading = |s: &Session| match s.snapshot() {
        QueueSnapshot::Open { crossfade_ms, .. } => crossfade_ms,
        QueueSnapshot::Locked { .. } => panic!("open"),
    };
    let report = |entry, duration_ms| Input::Player(PlayerReport::Crossfade { entry, duration_ms });
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    let (a, b, c) = (
        s.queue.current.as_ref().unwrap().id,
        s.queue.lane[0].id,
        s.queue.lane[1].id,
    );
    s.handle(Input::Player(PlayerReport::Ended { entry: a }));
    assert!(s.handle(report(b, 6_000)).is_empty(), "not current yet");
    let effects = s.handle(Input::Player(PlayerReport::Started { entry: b }));
    assert!(matches!(
        effects[0],
        Effect::State(QueueSnapshot::Open {
            crossfade_ms: Some(6_000),
            position_ms: 0,
            ..
        })
    ));
    command(&mut s, Command::TogglePlay);
    assert_eq!(fading(&s), Some(6_000), "a pause holds it");
    assert!(s.handle(report(a, 0)).is_empty(), "another song");
    assert_eq!(s.handle(report(b, 0)).len(), 1);
    assert_eq!(fading(&s), None, "the mix is over");
    // A seek ends it at once, and so does another song.
    s.handle(report(b, 6_000));
    command(&mut s, Command::SeekCommit { position_ms: 900 });
    assert_eq!(fading(&s), None);
    s.handle(report(b, 6_000));
    command(&mut s, Command::Next);
    assert_eq!(s.queue.current.as_ref().unwrap().id, c);
    assert_eq!(fading(&s), None);
}

#[test]
fn unexpected_started_leaves_entries_ahead_of_it_in_their_groups() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    pick(&mut s, "P");
    let c = s.queue.lane[1].id;
    s.handle(Input::Player(PlayerReport::Started { entry: c }));
    assert_eq!(titles(&s.queue.picks), ["P"]);
    assert_eq!(titles(&s.queue.lane), ["B"]);
}

#[test]
fn engine_restart_loads_a_paused_window_with_history_undo_and_position() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    command(&mut s, Command::Next);
    pick(&mut s, "P");
    command(&mut s, Command::SeekCommit { position_ms: 2100 });
    let effects = s.handle(Input::Player(PlayerReport::EngineRestarted));
    assert!(!window(&effects).playing);
    assert_eq!(window(&effects).position_ms, 2100);
    assert_eq!(notice(&effects).kind, NoticeKind::PlayerRestarted);
    assert_eq!(s.history.len(), 1);
    assert_eq!(s.undo.len(), 1);
}

#[test]
fn suspended_restart_rechecks_next_slots_and_notifies_on_reauthorization() {
    let mut s = session();
    let effects = start(&mut s, "list", &["A", "B", "C"], 0);
    let rev = window(&effects).rev;
    for entry in [s.queue.lane[0].id, s.queue.lane[1].id] {
        s.handle(Input::Player(PlayerReport::Accepted { rev, entry }));
    }
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            next_two_confirmed: true,
            ..
        }
    ));

    s.handle(Input::Account(AccountEvent::Suspended));
    let locked = s.snapshot();
    assert!(matches!(locked, QueueSnapshot::Locked { .. }));
    assert!(
        s.handle(Input::Player(PlayerReport::EngineRestarted))
            .is_empty()
    );
    assert_eq!(s.snapshot(), locked);

    let effects = s.handle(Input::Account(AccountEvent::Reauthorized {
        result: AccountMatch::Confirmed,
    }));
    assert!(!window(&effects).playing);
    assert_eq!(notice(&effects).kind, NoticeKind::PlayerRestarted);
    let [
        Effect::State(QueueSnapshot::Open {
            playing: false,
            next_two_confirmed: false,
            lane,
            ..
        }),
        ..,
    ] = effects.as_slice()
    else {
        panic!("expected an open, paused queue awaiting confirmation");
    };
    assert_eq!(
        lane.iter()
            .map(|slot| slot.availability)
            .collect::<Vec<_>>(),
        [Availability::Checking, Availability::Checking]
    );
    let entry = lane[0].entry.id;
    assert!(
        s.handle(Input::Player(PlayerReport::Accepted { rev, entry }))
            .is_empty()
    );
}

#[test]
fn confirmed_reauthorization_does_not_interrupt_active_playback() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let current = s.queue.current.as_ref().unwrap().id;
    s.handle(Input::Player(PlayerReport::Started { entry: current }));
    let before = s.snapshot();
    assert!(matches!(
        before,
        QueueSnapshot::Open {
            playing: true,
            play_pending: false,
            ..
        }
    ));
    assert!(
        s.handle(Input::Account(AccountEvent::Reauthorized {
            result: AccountMatch::Confirmed,
        }))
        .is_empty()
    );
    assert_eq!(s.snapshot(), before);
}

#[test]
fn apple_play_intent_is_pending_until_a_matching_started_confirms_it() {
    let mut s = session();
    let effects = start(&mut s, "list", &["A", "B"], 0);
    let entry = s.queue.current.as_ref().unwrap().id;
    // The window keeps the play intent, while the page sees a pending start, not confirmed playback.
    assert!(window(&effects).playing);
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: true,
            position_ms: 0,
            ..
        }
    ));
    // Acceptance metadata alone does not confirm playback or move the position.
    let accepted = s.handle(Input::Player(PlayerReport::Accepted {
        rev: window(&effects).rev,
        entry,
    }));
    assert!(matches!(
        accepted.as_slice(),
        [Effect::State(QueueSnapshot::Open {
            playing: false,
            play_pending: true,
            position_ms: 0,
            ..
        })]
    ));
    // A Started for an unrelated occurrence does not confirm this one.
    let other = crate::ids::EntryId::from_raw(999);
    assert!(
        s.handle(Input::Player(PlayerReport::Started { entry: other }))
            .is_empty()
    );
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: true,
            ..
        }
    ));
    // The matching Started confirms it exactly once.
    let confirmed = s.handle(Input::Player(PlayerReport::Started { entry }));
    assert!(matches!(
        confirmed.as_slice(),
        [Effect::State(QueueSnapshot::Open {
            playing: true,
            play_pending: false,
            ..
        })]
    ));
    assert!(
        s.handle(Input::Player(PlayerReport::Started { entry }))
            .is_empty(),
        "a repeated confirmation changes nothing"
    );
    // A later metadata snapshot stays confirmed; a pause report returns to a genuine paused state.
    let paused = s.handle(Input::Player(PlayerReport::Paused {
        entry,
        position_ms: 1200,
    }));
    assert!(matches!(
        paused.as_slice(),
        [Effect::State(QueueSnapshot::Open {
            playing: false,
            play_pending: false,
            position_ms: 1200,
            ..
        })]
    ));
    // Starting again is pending until the next Started; a pause before that clears the intent without a pending flag.
    command(&mut s, Command::TogglePlay);
    assert!(
        s.playing,
        "the window intent stays on while the start is pending"
    );
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: true,
            ..
        }
    ));
    command(&mut s, Command::TogglePlay);
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: false,
            ..
        }
    ));
}

#[test]
fn an_add_on_song_whose_player_starts_again_stands_still_until_it_plays() {
    let mut s = session();
    let made_up = |n: u8| TrackMeta {
        identity: TrackIdentity::Addon(
            crate::ids::AddonTrackRef::new("spotify", &format!("made-up-{n}")).unwrap(),
        ),
        duration_ms: Some(200_000),
        ..track("A")
    };
    command(
        &mut s,
        Command::PlayNow {
            track: made_up(1),
            origin: Origin::Pick,
        },
    );
    command(&mut s, Command::PlayNext { track: made_up(2) });
    // Whether it plays, whether it starts, and where it is.
    let shown = |s: &Session| match s.snapshot() {
        QueueSnapshot::Open {
            playing,
            play_pending,
            held: false,
            position_ms,
            ..
        } => (playing, play_pending, position_ms),
        other => panic!("{other:?}"),
    };
    let song = s.queue.current.as_ref().unwrap().id;
    let plays_at = |s: &mut Session, position_ms| {
        s.handle(Input::Player(PlayerReport::Started { entry: song }));
        s.handle(Input::Player(PlayerReport::Position {
            entry: song,
            position_ms,
        }));
    };
    plays_at(&mut s, 42_000);
    assert_eq!(shown(&s), (true, false, 42_000));
    s.handle(Input::Player(PlayerReport::Loading {
        entry: EntryId::from_raw(999),
    }));
    assert_eq!(shown(&s), (true, false, 42_000), "not about this song");
    s.handle(Input::Player(PlayerReport::Loading { entry: song }));
    assert_eq!(shown(&s), (false, true, 42_000));
    assert!(s.wants_to_play());
    assert!(matches!(s.heard(), Some((_, false, 42_000))));
    // A seek and a pause meanwhile, and Play again.
    command(
        &mut s,
        Command::SeekCommit {
            position_ms: 90_000,
        },
    );
    assert_eq!(shown(&s), (false, true, 90_000));
    command(&mut s, Command::TogglePlay);
    s.handle(Input::Player(PlayerReport::Loading { entry: song }));
    assert_eq!(shown(&s), (false, false, 90_000), "paused");
    command(&mut s, Command::TogglePlay);
    assert_eq!(shown(&s), (false, true, 90_000));
    plays_at(&mut s, 90_000);
    assert_eq!(shown(&s), (true, false, 90_000));
    // It never comes back: the song stops where it was, with its reason.
    s.handle(Input::Player(PlayerReport::Loading { entry: song }));
    s.handle(Input::Player(PlayerReport::Failed {
        entry: song,
        reason: UnavailableReason::AddonUnavailable,
    }));
    assert_eq!(shown(&s), (false, false, 90_000));
    assert!(s.current_unavailable());
    // Next while it starts: a new song from its beginning, and a late word about the old one changes nothing.
    command(&mut s, Command::RetryEntry { entry: song });
    plays_at(&mut s, 90_000);
    s.handle(Input::Player(PlayerReport::Loading { entry: song }));
    command(&mut s, Command::Next);
    assert_eq!(shown(&s), (false, true, 0));
    s.handle(Input::Player(PlayerReport::Started { entry: song }));
    assert_eq!(shown(&s), (false, true, 0));
}

#[test]
fn apple_confirmation_clears_on_new_occurrence_end_failure_and_restart() {
    // New occurrence: switching tracks starts unconfirmed and a stale Started for the old one is ignored.
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    let a = s.queue.current.as_ref().unwrap().id;
    s.handle(Input::Player(PlayerReport::Started { entry: a }));
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open { playing: true, .. }
    ));
    command(&mut s, Command::Next);
    let b = s.queue.current.as_ref().unwrap().id;
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: true,
            ..
        }
    ));
    s.handle(Input::Player(PlayerReport::Started { entry: a }));
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: true,
            ..
        }
    ));
    s.handle(Input::Player(PlayerReport::Started { entry: b }));
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: true,
            play_pending: false,
            ..
        }
    ));
    // Its engine loads it again after a failure: starting, until it plays once more.
    for (report, starting) in [
        (PlayerReport::Loading { entry: a }, false),
        (PlayerReport::Loading { entry: b }, true),
        (PlayerReport::Started { entry: b }, false),
    ] {
        s.handle(Input::Player(report));
        assert!(matches!(
            s.snapshot(),
            QueueSnapshot::Open { playing, play_pending, .. }
                if playing != starting && play_pending == starting
        ));
    }
    // End clears confirmation and pending intent (the item is over, not starting).
    let remaining = s.queue.lane[0].id;
    command(&mut s, Command::Remove { entry: remaining });
    s.handle(Input::Player(PlayerReport::Ended { entry: b }));
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: false,
            ..
        }
    ));

    // Failure clears both.
    let mut s = session();
    start(&mut s, "fail", &["A"], 0);
    let a = s.queue.current.as_ref().unwrap().id;
    s.handle(Input::Player(PlayerReport::Started { entry: a }));
    s.handle(Input::Player(PlayerReport::Failed {
        entry: a,
        reason: UnavailableReason::Connection,
    }));
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: false,
            ..
        }
    ));

    // Engine restart clears both; a fresh start waits for confirmation again.
    let mut s = session();
    start(&mut s, "restart", &["A"], 0);
    let a = s.queue.current.as_ref().unwrap().id;
    s.handle(Input::Player(PlayerReport::Started { entry: a }));
    s.handle(Input::Player(PlayerReport::EngineRestarted));
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: false,
            ..
        }
    ));
    command(&mut s, Command::TogglePlay);
    assert!(
        s.playing,
        "the window intent stays on while the start is pending"
    );
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            playing: false,
            play_pending: true,
            ..
        }
    ));
}

#[test]
fn sign_out_discards_a_pending_restart_notice() {
    let mut s = session();
    start(&mut s, "list", &["A"], 0);
    s.handle(Input::Account(AccountEvent::Suspended));
    s.handle(Input::Player(PlayerReport::EngineRestarted));
    s.handle(Input::Account(AccountEvent::SignedOut));
    let locked = s.snapshot();
    assert!(matches!(locked, QueueSnapshot::Locked { .. }));
    assert!(
        s.handle(Input::Player(PlayerReport::EngineRestarted))
            .is_empty()
    );
    assert_eq!(s.snapshot(), locked);

    let effects = s.handle(Input::Account(AccountEvent::Reauthorized {
        result: AccountMatch::Confirmed,
    }));
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::State(QueueSnapshot::Open { current: None, .. }),
            Effect::Player(PlayerCommand::LoadWindow(_))
        ]
    ));
}

#[test]
fn account_suspend_confirm_and_unknown_wipe_preserve_privacy_and_identity_boundaries() {
    let mut s = session();
    start(&mut s, "list", &["private-title", "B"], 0);
    let old = s.queue.current.as_ref().unwrap().id;
    let pending = start(&mut s, "other", &["C"], 0);
    let effects = s.handle(Input::Account(AccountEvent::Suspended));
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::State(QueueSnapshot::Locked { .. }),
            Effect::Player(PlayerCommand::Pause),
            Effect::Notice(_)
        ]
    ));
    assert!(!format!("{effects:?}").contains("private-title"));
    assert_eq!(s.validate(&Command::Next), Err(CoreError::AccountLocked));
    assert!(
        s.handle(Input::Player(PlayerReport::Started { entry: old }))
            .is_empty()
    );
    let effects = s.handle(Input::Account(AccountEvent::Reauthorized {
        result: AccountMatch::Confirmed,
    }));
    assert!(!window(&effects).playing);
    assert_eq!(s.queue.current.as_ref().unwrap().id, old);
    s.handle(Input::Account(AccountEvent::Suspended));
    let effects = s.handle(Input::Account(AccountEvent::Reauthorized {
        result: AccountMatch::Unknown,
    }));
    assert!(matches!(
        effects.as_slice(),
        [
            Effect::State(QueueSnapshot::Open { current: None, .. }),
            Effect::Player(PlayerCommand::Pause),
            Effect::Player(PlayerCommand::ResetSession),
            Effect::Wiped(WipeReason::AccountUnmatched),
            Effect::Notice(_)
        ]
    ));
    assert_eq!(
        s.validate(&Command::ResolveKeepQueue {
            prompt: prompt(&pending).id,
            choice: KeepQueueChoice::StartInstead
        }),
        Err(CoreError::StalePrompt)
    );
    assert!(s.history.is_empty() && s.undo.is_empty() && s.unavailable.is_empty());
    start(&mut s, "new", &["new"], 0);
    assert!(s.queue.current.as_ref().unwrap().id > old);
    s.handle(Input::Account(AccountEvent::SignedOut));
    assert!(matches!(s.snapshot(), QueueSnapshot::Locked { .. }));
}

#[test]
fn run_loop_applies_inputs_in_arrival_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(Input::Command(Command::PlayNext {
        track: track("blocked"),
    }))
    .unwrap();
    tx.send(Input::Account(AccountEvent::Reauthorized {
        result: AccountMatch::Confirmed,
    }))
    .unwrap();
    tx.send(Input::Command(Command::PlayNext {
        track: track("first"),
    }))
    .unwrap();
    tx.send(Input::Command(Command::PlayNext {
        track: track("second"),
    }))
    .unwrap();
    drop(tx);
    let mut effects = Vec::new();
    run_loop(Session::new(SessionConfig::default()), rx, |effect| {
        effects.push(effect)
    });
    let notices: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Notice(notice) => Some(notice.kind.text()),
            _ => None,
        })
        .collect();
    assert_eq!(
        notices,
        ["Added first · Next in queue", "Added second · Then first"]
    );
}

#[test]
fn last_removed_buffered_occurrence_can_start_before_end_of_queue_is_announced() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let a = s.queue.current.as_ref().unwrap().id;
    let b = s.queue.lane[0].id;
    command(&mut s, Command::Remove { entry: b });
    let ended = s.handle(Input::Player(PlayerReport::Ended { entry: a }));
    assert!(matches!(ended.as_slice(), [Effect::State(_)]));
    let started = s.handle(Input::Player(PlayerReport::Started { entry: b }));
    assert!(matches!(
        notice(&started).kind,
        NoticeKind::PlaybackCorrected { .. }
    ));
    assert_eq!(s.queue.current.as_ref().unwrap().id, b);
}

#[test]
fn tick_advances_the_planned_entry_if_the_player_does_not_handoff() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let a = s.queue.current.as_ref().unwrap().id;
    let b = s.queue.lane[0].id;
    s.handle(Input::Player(PlayerReport::Ended { entry: a }));
    let effects = s.handle(Input::Tick { now_ms: 10_000 });
    assert_eq!(window(&effects).current.as_ref().unwrap().entry, b);
}

#[test]
fn a_late_started_for_a_song_the_listener_already_left_does_not_take_over() {
    // Pause, then Next within about 100 ms: the device still plays out the audio it was handed before
    // the pause, so the engine reports Started for the old song after the core has moved on.
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C", "D"], 0);
    command(&mut s, Command::Next);
    let b = s.queue.current.as_ref().unwrap().id;
    command(&mut s, Command::TogglePlay);
    command(&mut s, Command::Next);
    let effects = s.handle(Input::Player(PlayerReport::Started { entry: b }));
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(s.queue.current.as_ref().unwrap().track.title.as_str(), "C");
    assert!(s.playing);
    assert_eq!(titles(&s.queue.lane), ["D"]);
}

#[test]
fn a_played_song_queued_again_by_previous_still_hands_off() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    command(&mut s, Command::Next);
    command(&mut s, Command::Next);
    let c = s.queue.current.as_ref().unwrap().id;
    command(&mut s, Command::Previous);
    let b = s.queue.current.as_ref().unwrap().id;
    assert_eq!(
        titles(&s.queue.lane),
        ["C"],
        "Previous puts C back in front"
    );
    s.handle(Input::Player(PlayerReport::Ended { entry: b }));
    s.handle(Input::Player(PlayerReport::Started { entry: c }));
    assert_eq!(s.queue.current.as_ref().unwrap().id, c);
    assert!(s.queue.lane.is_empty());
}

#[test]
fn a_shuffled_collection_queues_every_other_song_from_any_start() {
    let names = ["A", "B", "C", "D", "E"];
    for start_at in 0..names.len() {
        let mut s = session();
        command(&mut s, Command::SetShuffle { on: true });
        start(&mut s, "list", &names, start_at as u32);
        let first = s
            .queue
            .current
            .as_ref()
            .unwrap()
            .track
            .title
            .as_str()
            .to_owned();
        assert_eq!(first, names[start_at]);
        let mut rest: Vec<_> = titles(&s.queue.lane)
            .into_iter()
            .map(str::to_owned)
            .collect();
        rest.sort();
        let expected: Vec<_> = names
            .iter()
            .filter(|n| **n != names[start_at])
            .map(|n| n.to_string())
            .collect();
        assert_eq!(rest, expected, "start_at {start_at}");
        // Shuffle off plays on from the start in source order, then wraps round to the songs before it.
        command(&mut s, Command::SetShuffle { on: false });
        let wrapped: Vec<_> = names[start_at + 1..]
            .iter()
            .chain(&names[..start_at])
            .copied()
            .collect();
        assert_eq!(titles(&s.queue.lane), wrapped, "start_at {start_at}");
    }
}

#[test]
fn an_unshuffled_collection_still_runs_forward_from_the_start() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C", "D", "E"], 2);
    assert_eq!(s.queue.current.as_ref().unwrap().track.title.as_str(), "C");
    assert_eq!(titles(&s.queue.lane), ["D", "E"]);
}

#[test]
fn add_to_end_appends_after_picks_and_lane_in_order_and_undo_removes_it() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    pick(&mut s, "P");
    let effects = command(&mut s, Command::AddToEnd { track: track("Z") });
    assert_eq!(
        notice(&effects).kind.text(),
        "Added Z \u{b7} At the end of the queue"
    );
    assert!(notice(&effects).undo.is_some());
    command(&mut s, Command::AddToEnd { track: track("W") });
    assert_eq!(titles(&s.queue.picks), ["P"]);
    assert_eq!(titles(&s.queue.lane), ["B", "C"]);
    assert_eq!(titles(&s.queue.tail), ["Z", "W"]);
    let QueueSnapshot::Open {
        picks,
        lane,
        tail,
        upcoming_count,
        ..
    } = s.snapshot()
    else {
        panic!("active session is open");
    };
    let order: Vec<_> = picks
        .iter()
        .chain(&lane)
        .chain(&tail)
        .map(|view| view.entry.track.title.as_str())
        .collect();
    assert_eq!(order, ["P", "B", "C", "Z", "W"]);
    assert_eq!(upcoming_count, 5);
    let effects = undo(&mut s, UndoScope::Global);
    assert_undo_preserves_playback(&effects);
    assert_eq!(titles(&s.queue.tail), ["Z"]);
    for expected in ["P", "B", "C", "Z"] {
        command(&mut s, Command::Next);
        assert_eq!(
            s.queue.current.as_ref().unwrap().track.title.as_str(),
            expected
        );
    }
}

#[test]
fn a_drop_uses_the_exact_occurrence_and_undo_removes_only_the_insertions() {
    let mut s = session();
    start(&mut s, "album", &["A", "B", "B", "C"], 0);
    pick(&mut s, "P");
    command(&mut s, Command::AddToEnd { track: track("Z") });
    let current = s.queue.current.clone();
    let original: Vec<_> = s.queue.upcoming().cloned().collect();
    for at in [0, 2, 4, 5] {
        let before = original.get(at).map(|entry| entry.id);
        let tracks = vec![local_track(1), track("B"), local_track(1)];
        let effects = command(
            &mut s,
            Command::InsertBefore {
                tracks: tracks.clone(),
                before,
            },
        );
        assert_undo_preserves_playback(&effects);
        let mut expected: Vec<_> = original.iter().map(|e| e.track.clone()).collect();
        expected.splice(at..at, tracks);
        assert_eq!(
            s.queue
                .upcoming()
                .map(|e| e.track.clone())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            notice(&effects).kind,
            NoticeKind::Inserted {
                count: 3,
                position: at as u32 + 1
            }
        );
        undo(&mut s, UndoScope::Notice(notice(&effects).undo.unwrap()));
        assert_eq!(s.queue.upcoming().cloned().collect::<Vec<_>>(), original);
        assert_eq!(s.queue.current, current);
    }
    for (tracks, before) in [(vec![], None), (vec![track("X")], current.map(|e| e.id))] {
        assert!(command(&mut s, Command::InsertBefore { tracks, before }).is_empty());
        assert_eq!(s.queue.upcoming().cloned().collect::<Vec<_>>(), original);
    }
}

#[test]
fn one_notice_restores_a_large_selection_by_occurrence_across_all_groups() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "B", "C", "D", "B", "E", "F"], 0);
    pick(&mut s, "P");
    pick(&mut s, "P");
    for name in ["Z", "B", "Z"] {
        command(&mut s, Command::AddToEnd { track: track(name) });
    }
    let current = s.queue.current.clone();
    let before: Vec<_> = s.queue.upcoming().cloned().collect();
    let entries = [11, 10, 8, 7, 5, 3, 2, 0].map(|i| before[i].id).to_vec();
    let effects = command(&mut s, Command::RemoveMany { entries });
    assert_undo_preserves_playback(&effects);
    assert_eq!(notice(&effects).kind, NoticeKind::RemovedMany { count: 8 });
    assert_eq!(
        s.queue.upcoming().collect::<Vec<_>>(),
        [1, 4, 6, 9].map(|i| &before[i])
    );
    assert_eq!(s.queue.current, current);
    let restored = undo(&mut s, UndoScope::Notice(notice(&effects).undo.unwrap()));
    assert_undo_preserves_playback(&restored);
    assert_eq!(s.queue.upcoming().cloned().collect::<Vec<_>>(), before);
    assert_eq!(s.queue.current, current);
    undo(&mut s, UndoScope::Global);
    assert_eq!(
        titles(&s.queue.tail),
        ["Z", "B"],
        "the previous edit is still undoable"
    );
}

#[test]
fn remove_many_rejects_the_whole_edit_if_any_occurrence_is_invalid() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    let current = s.queue.current.as_ref().unwrap().id;
    let first = s.queue.lane[0].id;
    for entries in [
        vec![],
        vec![first],
        vec![first, first],
        vec![first, current],
        vec![first, EntryId::from_raw(999)],
    ] {
        assert!(command(&mut s, Command::RemoveMany { entries }).is_empty());
        assert_eq!(titles(&s.queue.lane), ["B", "C"]);
        assert!(s.undo.is_empty());
    }
}

#[test]
fn undo_selection_after_a_song_advances_keeps_playback_and_later_appends() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C", "D", "E"], 0);
    let entries = vec![s.queue.lane[1].id, s.queue.lane[3].id];
    command(&mut s, Command::RemoveMany { entries });
    command(&mut s, Command::Next);
    command(&mut s, Command::AppendArtistTrack { track: track("F") });
    let current = s.queue.current.clone();
    let effects = undo(&mut s, UndoScope::Global);
    assert_undo_preserves_playback(&effects);
    assert_eq!(s.queue.current, current);
    assert_eq!(
        s.queue
            .upcoming()
            .map(|e| e.track.title.as_str())
            .collect::<Vec<_>>(),
        ["C", "D", "E", "F"]
    );
}

#[test]
fn clear_queue_keeps_current_and_one_undo_restores_picks_lane_and_tail() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    pick(&mut s, "P");
    command(&mut s, Command::AddToEnd { track: track("Z") });
    let effects = command(&mut s, Command::ClearQueue);
    assert_eq!(notice(&effects).kind, NoticeKind::Cleared { count: 4 });
    assert_eq!(
        notice(&effects).kind.text(),
        "Cleared 4 songs from Up next."
    );
    assert!(notice(&effects).undo.is_some());
    assert!(s.queue.picks.is_empty() && s.queue.lane.is_empty() && s.queue.tail.is_empty());
    assert_eq!(s.queue.current.as_ref().unwrap().track.title.as_str(), "A");
    let effects = undo(&mut s, UndoScope::Global);
    assert_undo_preserves_playback(&effects);
    assert_eq!(
        notice(&effects).kind.text(),
        "4 cleared songs are back in Up next."
    );
    assert_eq!(titles(&s.queue.picks), ["P"]);
    assert_eq!(titles(&s.queue.lane), ["B", "C"]);
    assert_eq!(titles(&s.queue.tail), ["Z"]);
    assert_eq!(s.queue.current.as_ref().unwrap().track.title.as_str(), "A");
    // Clearing an empty queue is a no-op and records no Undo step.
    let again = command(&mut s, Command::ClearQueue);
    assert!(notice(&again).undo.is_some());
    assert_eq!(s.undo.len(), 3, "pick, add to end and the second clear");
    assert!(command(&mut s, Command::ClearQueue).is_empty());
    assert_eq!(s.undo.len(), 3, "the empty clear added no Undo step");
}

#[test]
fn tail_entries_move_remove_jump_and_undo_with_absolute_positions() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    pick(&mut s, "P");
    for name in ["X", "Y", "Z"] {
        command(&mut s, Command::AddToEnd { track: track(name) });
    }
    let x = s.queue.tail[0].id;
    let y = s.queue.tail[1].id;
    let z = s.queue.tail[2].id;
    assert_eq!(titles(&s.queue.picks), ["P"]);
    assert_eq!(titles(&s.queue.lane), ["B"]);
    assert_eq!(titles(&s.queue.tail), ["X", "Y", "Z"]);
    assert_eq!(
        s.validate(&Command::Move {
            entry: y,
            direction: MoveDirection::Up
        }),
        Ok(())
    );
    assert_eq!(
        s.validate(&Command::Move {
            entry: z,
            direction: MoveDirection::Down
        }),
        Err(CoreError::CrossGroupMove)
    );
    let b = s.queue.lane[0].id;
    assert_eq!(
        s.validate(&Command::Move {
            entry: b,
            direction: MoveDirection::Down
        }),
        Err(CoreError::CrossGroupMove)
    );
    let effects = command(
        &mut s,
        Command::Move {
            entry: y,
            direction: MoveDirection::Up,
        },
    );
    assert_eq!(notice(&effects).kind.text(), "Y moved to 3");
    assert_eq!(titles(&s.queue.tail), ["Y", "X", "Z"]);
    command(&mut s, Command::Remove { entry: x });
    assert_eq!(titles(&s.queue.tail), ["Y", "Z"]);
    let effects = undo(&mut s, UndoScope::Global);
    assert_undo_preserves_playback(&effects);
    assert_eq!(titles(&s.queue.tail), ["Y", "X", "Z"]);
    let effects = command(&mut s, Command::Jump { entry: z });
    assert_eq!(notice(&effects).kind.text(), "Jumped to Z");
    assert_eq!(s.queue.current.as_ref().unwrap().track.title.as_str(), "Z");
    assert!(s.queue.picks.is_empty() && s.queue.lane.is_empty() && s.queue.tail.is_empty());
    let effects = undo(&mut s, UndoScope::Global);
    assert_eq!(
        notice(&effects).kind.text(),
        "4 skipped songs are back in Up next."
    );
    assert_eq!(titles(&s.queue.picks), ["P"]);
    assert_eq!(titles(&s.queue.lane), ["B"]);
    assert_eq!(titles(&s.queue.tail), ["Y", "X"]);
}

#[test]
fn repeat_all_lets_add_to_queue_tail_play_before_collection_restarts() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    command(
        &mut s,
        Command::SetRepeat {
            mode: RepeatMode::All,
        },
    );
    command(&mut s, Command::AddToEnd { track: track("Z") });
    let mut order = Vec::new();
    for _ in 0..8 {
        command(&mut s, Command::Next);
        order.push(
            s.queue
                .current
                .as_ref()
                .unwrap()
                .track
                .title
                .as_str()
                .to_owned(),
        );
    }
    assert_eq!(order, ["B", "Z", "A", "B", "A", "B", "A", "B"]);
    assert!(
        s.queue.tail.is_empty(),
        "the tail drained before the collection refilled"
    );
}

#[test]
fn undo_move_in_tail_reports_the_absolute_position() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    pick(&mut s, "P");
    command(&mut s, Command::AddToEnd { track: track("X") });
    command(&mut s, Command::AddToEnd { track: track("Y") });
    let y = s.queue.tail[1].id;
    let moved = command(
        &mut s,
        Command::Move {
            entry: y,
            direction: MoveDirection::Up,
        },
    );
    assert_eq!(notice(&moved).kind.text(), "Y moved to 3");
    let undone = undo(&mut s, UndoScope::Global);
    assert_eq!(notice(&undone).kind.text(), "Y is back at position 4.");
}

#[test]
fn move_to_travels_any_distance_as_one_step_with_one_notice_and_one_undo() {
    let mut s = session();
    start(
        &mut s,
        "list",
        &["A", "B", "C", "D", "E", "F", "G", "H", "I"],
        0,
    );
    let id = |s: &Session, index: usize| s.queue.lane[index].id;
    let (b, h) = (id(&s, 0), id(&s, 6));
    // Seven places up in one command: one notice, one Undo step, whatever the distance.
    let before_undo = s.undo.len();
    assert_eq!(
        s.validate(&Command::MoveTo {
            entry: h,
            before: Some(b)
        }),
        Ok(())
    );
    let effects = command(
        &mut s,
        Command::MoveTo {
            entry: h,
            before: Some(b),
        },
    );
    assert_eq!(notice(&effects).kind.text(), "H moved to 1");
    assert!(notice(&effects).undo.is_some());
    assert_eq!(
        titles(&s.queue.lane),
        ["H", "B", "C", "D", "E", "F", "G", "I"]
    );
    assert_eq!(
        s.undo.len(),
        before_undo + 1,
        "one Undo record for the whole drag"
    );
    // One Undo puts it back where it was, before the neighbour it had.
    let effects = undo(&mut s, UndoScope::Global);
    assert_undo_preserves_playback(&effects);
    assert_eq!(notice(&effects).kind.text(), "H is back at position 7.");
    assert_eq!(
        titles(&s.queue.lane),
        ["B", "C", "D", "E", "F", "G", "H", "I"]
    );
    // Down, to the end of the run (no `before`), and Undo restores the old neighbour.
    let b = id(&s, 0);
    let effects = command(
        &mut s,
        Command::MoveTo {
            entry: b,
            before: None,
        },
    );
    assert_eq!(notice(&effects).kind.text(), "B moved to 8");
    assert_eq!(
        titles(&s.queue.lane),
        ["C", "D", "E", "F", "G", "H", "I", "B"]
    );
    undo(&mut s, UndoScope::Global);
    assert_eq!(
        titles(&s.queue.lane),
        ["B", "C", "D", "E", "F", "G", "H", "I"]
    );
    // Moving down before an entry lands just ahead of it, not after it.
    let (c, g) = (id(&s, 1), id(&s, 5));
    command(
        &mut s,
        Command::MoveTo {
            entry: c,
            before: Some(g),
        },
    );
    assert_eq!(
        titles(&s.queue.lane),
        ["B", "D", "E", "F", "C", "G", "H", "I"]
    );
}

#[test]
fn move_to_keeps_five_deep_undo_for_earlier_edits_and_refuses_what_leaves_its_zone_whole() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C", "D", "E", "F"], 0);
    pick(&mut s, "P");
    let removed = s.queue.lane[4].id;
    command(&mut s, Command::Remove { entry: removed });
    assert_eq!(titles(&s.queue.lane), ["B", "C", "D", "E"]);
    // A long drag adds one Undo step only: the earlier Remove stays on the five-step stack beneath it.
    let (c, e) = (s.queue.lane[1].id, s.queue.lane[3].id);
    command(
        &mut s,
        Command::MoveTo {
            entry: e,
            before: Some(c),
        },
    );
    assert_eq!(titles(&s.queue.lane), ["B", "E", "C", "D"]);
    undo(&mut s, UndoScope::Global);
    assert_eq!(titles(&s.queue.lane), ["B", "C", "D", "E"]);
    undo(&mut s, UndoScope::Global);
    assert_eq!(
        titles(&s.queue.lane),
        ["B", "C", "D", "E", "F"],
        "the earlier Remove is still undoable"
    );
    // Refusals are whole: across groups, and an unknown entry or neighbour.
    let p = s.queue.picks[0].id;
    let b = s.queue.lane[0].id;
    assert_eq!(
        s.validate(&Command::MoveTo {
            entry: p,
            before: Some(b)
        }),
        Err(CoreError::CrossGroupMove)
    );
    assert_eq!(
        s.validate(&Command::MoveTo {
            entry: b,
            before: Some(p)
        }),
        Err(CoreError::CrossGroupMove)
    );
    let ghost = EntryId::from_raw(9_999);
    assert_eq!(
        s.validate(&Command::MoveTo {
            entry: ghost,
            before: Some(b)
        }),
        Err(CoreError::UnknownEntry)
    );
    assert_eq!(
        s.validate(&Command::MoveTo {
            entry: b,
            before: Some(ghost)
        }),
        Err(CoreError::UnknownEntry)
    );
    let lane = titles(&s.queue.lane)
        .iter()
        .map(|t| (*t).to_owned())
        .collect::<Vec<_>>();
    let depth = s.undo.len();
    // A move that would change nothing records nothing.
    let next = s.queue.lane[1].id;
    assert!(
        command(
            &mut s,
            Command::MoveTo {
                entry: b,
                before: Some(next)
            }
        )
        .is_empty()
    );
    assert!(
        command(
            &mut s,
            Command::MoveTo {
                entry: b,
                before: Some(b)
            }
        )
        .is_empty()
    );
    let last = s.queue.lane.last().unwrap().id;
    assert!(
        command(
            &mut s,
            Command::MoveTo {
                entry: last,
                before: None
            }
        )
        .is_empty()
    );
    assert_eq!(s.undo.len(), depth);
    assert_eq!(
        titles(&s.queue.lane)
            .iter()
            .map(|t| (*t).to_owned())
            .collect::<Vec<_>>(),
        lane
    );
}

#[test]
fn move_to_never_crosses_between_sources_in_the_tail() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    command(&mut s, Command::AddToEnd { track: track("Z") });
    let offer = start(&mut s, "other", &["M", "N", "O"], 0);
    command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: prompt(&offer).id,
            choice: KeepQueueChoice::AddAll,
        },
    );
    assert_eq!(titles(&s.queue.tail), ["Z", "M", "N", "O"]);
    let (z, m, o) = (s.queue.tail[0].id, s.queue.tail[1].id, s.queue.tail[3].id);
    // The queued song and the other source's rows are different zones.
    assert_eq!(
        s.validate(&Command::MoveTo {
            entry: z,
            before: Some(m)
        }),
        Err(CoreError::CrossGroupMove)
    );
    assert_eq!(
        s.validate(&Command::MoveTo {
            entry: o,
            before: Some(z)
        }),
        Err(CoreError::CrossGroupMove)
    );
    // Inside one source it works, and "the end" means the end of that source's rows only.
    command(
        &mut s,
        Command::MoveTo {
            entry: o,
            before: Some(m),
        },
    );
    assert_eq!(titles(&s.queue.tail), ["Z", "O", "M", "N"]);
    command(
        &mut s,
        Command::MoveTo {
            entry: o,
            before: None,
        },
    );
    assert_eq!(titles(&s.queue.tail), ["Z", "M", "N", "O"]);
    undo(&mut s, UndoScope::Global);
    assert_eq!(titles(&s.queue.tail), ["Z", "O", "M", "N"]);
}

#[test]
fn undo_of_a_move_to_is_unavailable_once_its_entry_played() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C", "D"], 0);
    let (b, d) = (s.queue.lane[0].id, s.queue.lane[2].id);
    command(
        &mut s,
        Command::MoveTo {
            entry: d,
            before: Some(b),
        },
    );
    command(&mut s, Command::Jump { entry: d });
    let effects = undo(&mut s, UndoScope::Global);
    let text = notice(&effects).kind.text();
    assert!(!text.contains("back at position"), "{text}");
}

#[test]
fn keep_queue_add_all_goes_after_the_add_to_queue_tail() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    command(&mut s, Command::AddToEnd { track: track("Z") });
    let offer = start(&mut s, "other", &["M", "N"], 0);
    let effects = command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: prompt(&offer).id,
            choice: KeepQueueChoice::AddAll,
        },
    );
    assert_eq!(notice(&effects).kind, NoticeKind::AddedToEnd { added: 2 });
    let order: Vec<_> = s
        .queue
        .upcoming()
        .map(|entry| entry.track.title.as_str())
        .collect();
    assert_eq!(
        order,
        ["B", "Z", "M", "N"],
        "added to the end means after the Add to queue tail"
    );
    assert_eq!(titles(&s.queue.lane), ["B"]);
    assert_eq!(titles(&s.queue.tail), ["Z", "M", "N"]);
    // Appended collection rows in the tail still Remove and Undo by EntryId.
    let m = s.queue.tail[1].id;
    command(&mut s, Command::Remove { entry: m });
    assert_eq!(titles(&s.queue.tail), ["Z", "N"]);
    undo(&mut s, UndoScope::Global);
    assert_eq!(titles(&s.queue.tail), ["Z", "M", "N"]);
}

fn run_song(session: &mut Session, name: &str, join: bool) -> Vec<Effect> {
    command(
        session,
        Command::PlayNextRun {
            track: track(name),
            join,
        },
    )
}

#[test]
fn a_play_next_run_sent_in_order_plays_in_order_even_between_batches() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    pick(&mut s, "Old");
    // First batch: songs 1 to 3 of a longer list. The first song starts the run, the others join it.
    run_song(&mut s, "S1", false);
    run_song(&mut s, "S2", true);
    run_song(&mut s, "S3", true);
    assert_eq!(titles(&s.queue.picks), ["S1", "S2", "S3", "Old"]);
    // The batch that follows lands behind the songs already sent and ahead of the older queue.
    run_song(&mut s, "S4", true);
    run_song(&mut s, "S5", true);
    assert_eq!(
        titles(&s.queue.picks),
        ["S1", "S2", "S3", "S4", "S5", "Old"]
    );
    for expected in ["S1", "S2", "S3", "S4", "S5", "Old", "B"] {
        command(&mut s, Command::Next);
        assert_eq!(
            s.queue.current.as_ref().unwrap().track.title.as_str(),
            expected
        );
    }
}

#[test]
fn a_new_run_starts_at_the_front_and_a_lost_tail_falls_back_to_the_front() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    run_song(&mut s, "S1", false);
    run_song(&mut s, "S2", true);
    // A second run starts at the front, ahead of the first.
    run_song(&mut s, "T1", false);
    run_song(&mut s, "T2", true);
    assert_eq!(titles(&s.queue.picks), ["T1", "T2", "S1", "S2"]);
    // Its tail is removed: a late song of that run goes to the front instead of behind a stale position.
    let tail = s.queue.picks[1].id;
    command(&mut s, Command::Remove { entry: tail });
    run_song(&mut s, "T3", true);
    assert_eq!(titles(&s.queue.picks), ["T3", "T1", "S1", "S2"]);
}

#[test]
fn every_run_song_is_undoable_and_says_what_it_added() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let effects = run_song(&mut s, "S1", false);
    assert_eq!(notice(&effects).kind.text(), "Added S1 \u{b7} Then B");
    assert!(notice(&effects).undo.is_some());
    run_song(&mut s, "S2", true);
    undo(&mut s, UndoScope::Global);
    assert_eq!(titles(&s.queue.picks), ["S1"]);
}

#[test]
fn artist_appends_never_use_up_or_break_the_undo_steps() {
    let arrivals = |count: usize| -> Vec<String> { (0..count).map(|n| format!("C{n}")).collect() };
    let arrive = |s: &mut Session, names: &[String]| {
        for name in names {
            let effects = command(s, Command::AppendArtistTrack { track: track(name) });
            assert!(
                !effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::Notice(_))),
                "a background add says nothing"
            );
        }
    };
    // Nothing, one, exactly the depth of the undo list, and more than it.
    for count in [0, 1, 5, 6, 12] {
        let names = arrivals(count);
        let expected = |base: &[&str]| -> Vec<String> {
            base.iter()
                .map(|title| (*title).to_owned())
                .chain(names.iter().cloned())
                .collect()
        };
        let current = |s: &Session| -> Vec<String> {
            titles(&s.queue.tail)
                .into_iter()
                .map(str::to_owned)
                .collect()
        };

        // A manual remove, then songs arrive: its Undo still works and keeps the songs that arrived.
        let mut s = session();
        start(&mut s, "list", &["A", "B"], 0);
        for name in ["X", "Y", "Z"] {
            command(&mut s, Command::AddToEnd { track: track(name) });
        }
        let steps = s.undo.len();
        let removed = s.queue.tail[0].id;
        let token = notice(&command(&mut s, Command::Remove { entry: removed }))
            .undo
            .expect("a manual remove is undoable");
        arrive(&mut s, &names);
        assert_eq!(s.undo.len(), steps + 1, "{count} arrivals recorded steps");
        let effects = undo(&mut s, UndoScope::Notice(token));
        assert_undo_preserves_playback(&effects);
        assert_eq!(current(&s), expected(&["X", "Y", "Z"]), "remove, {count}");
        assert_eq!(s.queue.tail[0].id, removed);

        // The same for the last song: it comes back ahead of the songs that arrived after it.
        let mut s = session();
        start(&mut s, "list", &["A", "B"], 0);
        for name in ["X", "Y", "Z"] {
            command(&mut s, Command::AddToEnd { track: track(name) });
        }
        let last = s.queue.tail[2].id;
        let token = notice(&command(&mut s, Command::Remove { entry: last }))
            .undo
            .expect("a manual remove is undoable");
        arrive(&mut s, &names);
        undo(&mut s, UndoScope::Notice(token));
        assert_eq!(current(&s), expected(&["X", "Y", "Z"]), "last, {count}");

        // A manual move.
        let mut s = session();
        start(&mut s, "list", &["A", "B"], 0);
        for name in ["X", "Y", "Z"] {
            command(&mut s, Command::AddToEnd { track: track(name) });
        }
        let moved = s.queue.tail[1].id;
        let token = notice(&command(
            &mut s,
            Command::Move {
                entry: moved,
                direction: MoveDirection::Up,
            },
        ))
        .undo
        .expect("a manual move is undoable");
        arrive(&mut s, &names);
        undo(&mut s, UndoScope::Global);
        assert_eq!(current(&s), expected(&["X", "Y", "Z"]), "move, {count}");
        assert!(
            undo(&mut s, UndoScope::Notice(token))
                .iter()
                .any(|effect| matches!(effect, Effect::Notice(_)))
        );

        // Add to queue keeps its own notice and Undo, and Undo takes away only that song.
        let mut s = session();
        start(&mut s, "list", &["A", "B"], 0);
        arrive(&mut s, &names);
        let effects = command(&mut s, Command::AddToEnd { track: track("W") });
        let added = notice(&effects);
        assert!(matches!(added.kind, NoticeKind::AddedAtEnd { .. }));
        let token = added.undo.expect("Add to queue is undoable");
        arrive(
            &mut s,
            &names
                .iter()
                .map(|name| format!("{name}x"))
                .collect::<Vec<_>>(),
        );
        undo(&mut s, UndoScope::Notice(token));
        let mut want = names.clone();
        want.extend(names.iter().map(|name| format!("{name}x")));
        assert_eq!(current(&s), want, "add, {count}");
    }
}

fn local_track(n: u8) -> TrackMeta {
    TrackMeta {
        identity: TrackIdentity::Local(LocalId::from_bytes([n; 16])),
        library_id: None,
        title: PlainText::sanitize(&format!("L{n}")),
        artist: PlainText::sanitize("Artist"),
        album: None,
        duration_ms: Some(10_000),
    }
}

fn restore(s: &mut Session, current: Option<u8>, position_ms: u32, up_next: &[u8]) -> Vec<Effect> {
    s.handle(Input::RestorePaused {
        current: current.map(local_track),
        position_ms,
        up_next: up_next.iter().copied().map(local_track).collect(),
        auto: Vec::new(),
        related: Vec::new(),
        shuffle: true,
        repeat: RepeatMode::All,
    })
}

#[test]
fn a_restored_session_is_paused_at_the_saved_second_with_the_saved_queue() {
    let mut s = session();
    let effects = restore(&mut s, Some(1), 4_000, &[2, 3]);
    assert_eq!(s.queue.current.as_ref().unwrap().track.title.as_str(), "L1");
    assert_eq!(titles(&s.queue.lane), ["L2", "L3"]);
    assert!(s.shuffle);
    assert_eq!(s.repeat, RepeatMode::All);
    assert!(!s.playing);
    assert_eq!(s.position_ms, 4_000);
    let loaded = window(&effects);
    assert!(!loaded.playing, "a restored song never starts by itself");
    assert_eq!(loaded.position_ms, 4_000);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Player(PlayerCommand::Play)))
    );

    // Play continues from there.
    let effects = command(&mut s, Command::TogglePlay);
    assert!(s.playing);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Player(PlayerCommand::Play)))
    );
    assert_eq!(s.position_ms, 4_000);
}

#[test]
fn a_restore_keeps_the_position_inside_the_song_and_works_with_nothing_current() {
    let mut s = session();
    restore(&mut s, Some(1), 99_000, &[2]);
    assert!(s.position_ms <= 10_000);

    // Nothing current, a local queue: nothing plays until Play, which starts the first song.
    let mut s = session();
    restore(&mut s, None, 5_000, &[2, 3]);
    assert!(s.queue.current.is_none());
    assert_eq!(s.position_ms, 0);
    assert_eq!(titles(&s.queue.lane), ["L2", "L3"]);
    command(&mut s, Command::TogglePlay);
    assert_eq!(s.queue.current.as_ref().unwrap().track.title.as_str(), "L2");
}

#[test]
fn a_restore_only_fills_an_empty_session() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let before = titles(&s.queue.lane).len();
    let effects = restore(&mut s, Some(1), 4_000, &[2, 3]);
    assert!(effects.is_empty(), "the user's own queue wins");
    assert_eq!(titles(&s.queue.lane).len(), before);
    assert!(s.queue.tail.is_empty());
    assert!(!s.shuffle);
}

/// The saved place of a queue that had played to its end is the end of its last song.
#[test]
fn a_song_restored_at_its_end_plays_from_the_start() {
    let mut s = session();
    let end = local_track(1).duration_ms.unwrap();
    restore(&mut s, Some(1), end, &[]);
    let effects = command(&mut s, Command::TogglePlay);
    let sent: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Player(command) => Some(command),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        [
            &PlayerCommand::Seek { position_ms: 0 },
            &PlayerCommand::Play
        ]
    );
    // A song that was only paused goes on where it was.
    let mut s = session();
    restore(&mut s, Some(1), end - 1, &[]);
    let effects = command(&mut s, Command::TogglePlay);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Player(PlayerCommand::Seek { .. })))
    );
}

#[test]
fn a_restored_queue_runs_on_repeat_all_and_keeps_its_place_in_the_lane() {
    let mut s = session();
    s.handle(Input::RestorePaused {
        current: Some(local_track(1)),
        position_ms: 4_000,
        up_next: vec![local_track(2), local_track(3)],
        auto: Vec::new(),
        related: Vec::new(),
        shuffle: false,
        repeat: RepeatMode::All,
    });
    assert_eq!(
        s.queue
            .lane_source
            .as_ref()
            .map(|source| source.title.as_str()),
        Some("Your last queue")
    );
    let now = |s: &Session| {
        s.queue
            .current
            .as_ref()
            .unwrap()
            .track
            .title
            .as_str()
            .to_owned()
    };
    command(&mut s, Command::TogglePlay);
    command(&mut s, Command::Next);
    assert_eq!(now(&s), "L2");
    command(&mut s, Command::Next);
    assert_eq!(now(&s), "L3");
    // Past the last restored song the whole cycle starts again, from the song that was restored first.
    command(&mut s, Command::Next);
    assert_eq!(now(&s), "L1");
    assert_eq!(titles(&s.queue.lane), ["L2", "L3"]);
    command(&mut s, Command::Next);
    command(&mut s, Command::Next);
    command(&mut s, Command::Next);
    assert_eq!(now(&s), "L1", "and again");

    // With Repeat off the same queue ends after its last song.
    let mut s = session();
    s.handle(Input::RestorePaused {
        current: Some(local_track(1)),
        position_ms: 0,
        up_next: vec![local_track(2)],
        auto: Vec::new(),
        related: Vec::new(),
        shuffle: false,
        repeat: RepeatMode::Off,
    });
    command(&mut s, Command::Next);
    command(&mut s, Command::Next);
    assert!(s.queue.upcoming().next().is_none());
    assert_eq!(now(&s), "L2", "nothing starts the first song again");
}

#[test]
fn only_local_songs_are_kept_for_the_next_start() {
    let mut s = session();
    restore(&mut s, Some(1), 4_000, &[2, 3]);
    command(
        &mut s,
        Command::AddToEnd {
            track: track("AppleX"),
        },
    );
    command(
        &mut s,
        Command::AddToEnd {
            track: local_track(4),
        },
    );
    let (entry, playing, state) = s.resume_state(10).unwrap();
    assert_eq!(entry, s.queue.current.as_ref().map(|current| current.id));
    assert!(!playing);
    assert_eq!(state.current, Some(LocalId::from_bytes([1; 16])));
    assert_eq!(state.position_ms, 4_000);
    assert_eq!(
        state.up_next,
        [2u8, 3, 4].map(|n| LocalId::from_bytes([n; 16]))
    );
    assert!(state.shuffle);
    assert_eq!(state.repeat, RepeatMode::All);
    assert_eq!(
        s.resume_state(2).unwrap().2.up_next.len(),
        2,
        "the limit cuts Up next"
    );

    // An Apple Music song is now current. The restored local songs still wait behind it, but they are not what is playing,
    // so none of them is kept: the next start must not bring them back as the queue. Shuffle and Repeat are kept.
    command(
        &mut s,
        Command::PlayNow {
            track: track("AppleY"),
            origin: Origin::Pick,
        },
    );
    assert_eq!(s.queue.upcoming().count(), 4, "the live queue is unchanged");
    let (_, _, state) = s.resume_state(10).unwrap();
    assert_eq!(state.current, None);
    assert_eq!(state.position_ms, 0);
    assert!(state.up_next.is_empty());
    assert!(state.shuffle);
    assert_eq!(state.repeat, RepeatMode::All);

    // A local song current again: its local Up next is kept again, the Apple song left out.
    command(
        &mut s,
        Command::PlayNow {
            track: local_track(5),
            origin: Origin::Pick,
        },
    );
    let (_, _, state) = s.resume_state(10).unwrap();
    assert_eq!(state.current, Some(LocalId::from_bytes([5; 16])));
    assert_eq!(
        state.up_next,
        [2u8, 3, 4].map(|n| LocalId::from_bytes([n; 16]))
    );
}

#[test]
fn the_resume_revision_moves_with_every_change_and_not_without_one() {
    let mut s = session();
    let first = s.resume_revision();
    restore(&mut s, Some(1), 0, &[2]);
    let restored = s.resume_revision();
    assert_ne!(first, restored);
    assert_eq!(s.resume_revision(), restored);
    command(&mut s, Command::TogglePlay);
    assert_ne!(s.resume_revision(), restored);
    assert!(s.has_queue());
    assert!(!session().has_queue());
}

#[test]
fn the_state_revision_stays_while_only_the_place_moves() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let current = s.queue.current.as_ref().unwrap().id;
    let position = |position_ms| {
        Input::Player(PlayerReport::Position {
            entry: current,
            position_ms,
        })
    };
    s.handle(Input::Player(PlayerReport::Started { entry: current }));
    let (state, all) = (s.state_revision(), s.resume_revision());
    s.handle(position(250));
    s.handle(position(500));
    assert_eq!(s.state_revision(), state);
    assert_eq!(s.resume_revision(), all + 2);
    // Everything that is saved beside the place moves it.
    for change in [
        Command::TogglePlay,
        Command::SetShuffle { on: true },
        Command::SetRepeat {
            mode: RepeatMode::All,
        },
        Command::PlayNext { track: track("P") },
        Command::Next,
    ] {
        let before = s.state_revision();
        command(&mut s, change.clone());
        assert_ne!(s.state_revision(), before, "{change:?}");
        assert_eq!(s.state_revision(), s.resume_revision(), "{change:?}");
    }
}

fn metas(names: &[&str]) -> Vec<TrackMeta> {
    names.iter().map(|name| track(name)).collect()
}

/// What the page sends when a playlist made in Banana, Liked songs or a filtered table starts.
fn start_list(s: &mut Session, list: u32, name: &str, names: &[&str]) -> Vec<Effect> {
    command(
        s,
        Command::StartList {
            list,
            source: source(name),
            tracks: metas(names),
            picked: false,
        },
    )
}

fn extend_list(s: &mut Session, list: u32, names: &[&str]) -> Vec<Effect> {
    command(
        s,
        Command::ExtendList {
            list,
            tracks: metas(names),
            earlier: false,
        },
    )
}

fn playing(s: &Session) -> &str {
    s.queue.current.as_ref().unwrap().track.title.as_str()
}

fn repeat_all(s: &mut Session) {
    command(
        s,
        Command::SetRepeat {
            mode: RepeatMode::All,
        },
    );
}

#[test]
fn a_page_list_plays_again_with_repeat_all() {
    let mut s = session();
    start_list(&mut s, 1, "mine", &["A", "B"]);
    extend_list(&mut s, 1, &["C"]);
    repeat_all(&mut s);
    let mut order = vec![playing(&s).to_owned()];
    for _ in 0..6 {
        let entry = s.queue.current.as_ref().unwrap().id;
        s.handle(Input::Player(PlayerReport::Ended { entry }));
        s.handle(Input::Tick { now_ms: 0 });
        order.push(playing(&s).to_owned());
    }
    assert_eq!(order, ["A", "B", "C", "A", "B", "C", "A"]);
}

#[test]
fn shuffle_mixes_a_page_list_across_its_messages_and_turns_back() {
    let first = ["A", "B", "C", "D", "E", "F"];
    let more = ["G", "H", "I", "J", "K", "L"];
    let ordered = ["B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L"];
    // Turned on while the list plays.
    let mut s = session();
    start_list(&mut s, 1, "mine", &first);
    extend_list(&mut s, 1, &more);
    assert_eq!(titles(&s.queue.lane), ordered);
    command(&mut s, Command::SetShuffle { on: true });
    assert_ne!(titles(&s.queue.lane), ordered);
    command(&mut s, Command::SetShuffle { on: false });
    assert_eq!(titles(&s.queue.lane), ordered);

    // On from the start: a later message does not end up behind the earlier one as a block.
    let mut s = session();
    command(&mut s, Command::SetShuffle { on: true });
    start_list(&mut s, 1, "mine", &first);
    assert_eq!(playing(&s), "A");
    let waiting: Vec<_> = s.queue.lane.iter().map(|entry| entry.id).collect();
    extend_list(&mut s, 1, &more);
    let kept: Vec<_> = s
        .queue
        .lane
        .iter()
        .map(|entry| entry.id)
        .filter(|id| waiting.contains(id))
        .collect();
    assert_eq!(kept, waiting, "the songs already shown keep their order");
    let place = s.queue.lane.iter().position(|e| !waiting.contains(&e.id));
    assert!(place.unwrap() < waiting.len());
    let mut all = titles(&s.queue.lane);
    all.sort();
    assert_eq!(all, ordered);
    command(&mut s, Command::SetShuffle { on: false });
    assert_eq!(titles(&s.queue.lane), ordered);
}

#[test]
fn another_song_of_the_same_page_list_replaces_what_was_left_of_it() {
    let mut s = session();
    start_list(&mut s, 1, "mine", &["A", "B", "C", "D"]);
    pick(&mut s, "P");
    command(&mut s, Command::AddToEnd { track: track("Z") });
    repeat_all(&mut s);
    let effects = start_list(&mut s, 2, "mine", &["B", "C", "D"]);
    assert_eq!(playing(&s), "B");
    assert_eq!(titles(&s.queue.lane), ["C", "D"]);
    assert_eq!(titles(&s.queue.picks), ["P"], "songs the listener queued");
    assert_eq!(titles(&s.queue.tail), ["Z"], "stay");
    assert!(!effects.iter().any(|e| matches!(e, Effect::Prompt(_))));
    assert!(notice(&effects).undo.is_some());
    // The song of the first start is not part of the new cycle.
    let mut order = Vec::new();
    for _ in 0..7 {
        command(&mut s, Command::Next);
        order.push(playing(&s).to_owned());
    }
    assert_eq!(order, ["P", "C", "D", "Z", "B", "C", "D"]);
}

#[test]
fn undo_after_a_page_list_takes_back_every_message_and_drops_the_late_ones() {
    let mut s = session();
    start_list(&mut s, 1, "old", &["A", "B", "C"]);
    let started = start_list(&mut s, 2, "new", &["X", "Y"]);
    extend_list(&mut s, 2, &["Z"]);
    let token = notice(&started).undo.unwrap();
    undo(&mut s, UndoScope::Notice(token));
    assert_eq!(playing(&s), "X", "playback goes on");
    assert_eq!(titles(&s.queue.lane), ["B", "C"]);
    assert_eq!(s.queue.lane_source, Some(source("old")));
    assert!(extend_list(&mut s, 2, &["late"]).is_empty());
    assert_eq!(titles(&s.queue.lane), ["B", "C"]);
    // Repeat all goes round the list that is back, with its first song and without the other list's.
    repeat_all(&mut s);
    for _ in 0..2 {
        command(&mut s, Command::Next);
    }
    assert_eq!(playing(&s), "C");
    assert_eq!(titles(&s.queue.lane), ["A", "B", "C"]);
}

#[test]
fn songs_for_a_page_list_that_is_gone_are_ignored() {
    let mut s = session();
    start_list(&mut s, 1, "mine", &["A", "B"]);
    assert!(extend_list(&mut s, 9, &["late"]).is_empty());
    command(&mut s, Command::ClearQueue);
    assert!(extend_list(&mut s, 1, &["late"]).is_empty());
    start_list(&mut s, 2, "mine", &["A"]);
    start(&mut s, "album", &["C", "D"], 0);
    assert!(extend_list(&mut s, 2, &["late"]).is_empty());
    assert_eq!(titles(&s.queue.lane), ["D"]);
    let empty = Command::StartList {
        list: 3,
        source: source("mine"),
        tracks: Vec::new(),
        picked: false,
    };
    assert_eq!(s.validate(&empty), Err(CoreError::EmptyCollection));
}

fn repeat_off(s: &mut Session) {
    command(
        s,
        Command::SetRepeat {
            mode: RepeatMode::Off,
        },
    );
}

fn extend_earlier(s: &mut Session, list: u32, names: &[&str]) {
    command(
        s,
        Command::ExtendList {
            list,
            tracks: metas(names),
            earlier: true,
        },
    );
}

/// The titles that play in the next `count` steps, each song ending by itself.
fn played(s: &mut Session, count: usize) -> Vec<String> {
    (0..count)
        .map(|_| {
            // Up next names the song that really plays.
            let shown = s
                .queue
                .upcoming()
                .next()
                .map(|e| e.track.title.as_str().to_owned());
            let entry = s.queue.current.as_ref().unwrap().id;
            s.handle(Input::Player(PlayerReport::Ended { entry }));
            s.handle(Input::Tick { now_ms: 0 });
            if let Some(shown) = shown {
                assert_eq!(playing(s), shown);
            }
            playing(s).to_owned()
        })
        .collect()
}

const FIVE: [&str; 5] = ["1", "2", "3", "4", "5"];

/// Song 4 of five was clicked, as an album of the host and as a list of the page.
fn from_the_middle() -> [Session; 2] {
    let mut album = session();
    start(&mut album, "list", &FIVE, 3);
    let mut list = session();
    start_list(&mut list, 1, "list", &["4", "5"]);
    extend_earlier(&mut list, 1, &["1"]);
    extend_earlier(&mut list, 1, &["2", "3"]);
    [album, list]
}

#[test]
fn repeat_all_goes_round_the_whole_list_from_a_song_in_the_middle() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        assert_eq!(
            titles(&s.queue.lane),
            ["5"],
            "the first round leaves them out"
        );
        assert_eq!(
            played(&mut s, 12),
            ["5", "1", "2", "3", "4", "5", "1", "2", "3", "4", "5", "1"]
        );
    }
}

#[test]
fn without_repeat_the_songs_before_the_start_never_play() {
    for mut s in from_the_middle() {
        assert_eq!(played(&mut s, 1), ["5"]);
        assert!(s.queue.upcoming().next().is_none());
        command(&mut s, Command::Next);
        assert_eq!(playing(&s), "5");
        // Previous stays among the songs that played.
        s.position_ms = 0;
        command(&mut s, Command::Previous);
        assert_eq!(playing(&s), "4");
        s.position_ms = 0;
        command(&mut s, Command::Previous);
        assert_eq!(playing(&s), "4");
    }
}

#[test]
fn repeat_all_works_from_the_moment_it_is_switched() {
    for mut s in from_the_middle() {
        played(&mut s, 1);
        repeat_all(&mut s);
        assert_eq!(titles(&s.queue.lane), FIVE);
        repeat_off(&mut s);
        assert!(s.queue.lane.is_empty());
        repeat_all(&mut s);
        assert_eq!(titles(&s.queue.lane), FIVE, "again after off and on");
        played(&mut s, 2);
        repeat_off(&mut s);
        assert_eq!(titles(&s.queue.lane), ["3", "4", "5"]);
        repeat_all(&mut s);
        assert_eq!(
            played(&mut s, 5),
            ["3", "4", "5", "1", "2"],
            "a round switched off and on again is still whole"
        );
    }
}

#[test]
fn previous_across_the_start_of_a_round_adds_no_song_twice() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        played(&mut s, 2);
        s.position_ms = 0;
        command(&mut s, Command::Previous);
        assert_eq!(playing(&s), "5");
        assert_eq!(
            played(&mut s, 10),
            ["1", "2", "3", "4", "5", "1", "2", "3", "4", "5"]
        );
        // Back over the last song of a round, while the next one waits already.
        s.position_ms = 0;
        command(&mut s, Command::Previous);
        assert_eq!(playing(&s), "4");
        assert_eq!(
            played(&mut s, 11),
            ["5", "1", "2", "3", "4", "5", "1", "2", "3", "4", "5"]
        );
    }
}

#[test]
fn with_shuffle_every_song_plays_once_in_each_round() {
    let sorted = |mut songs: Vec<String>| {
        songs.sort();
        songs
    };
    for early in [true, false] {
        let mut s = session();
        repeat_all(&mut s);
        if early {
            command(&mut s, Command::SetShuffle { on: true });
        }
        start(&mut s, "list", &FIVE, 3);
        if !early {
            command(&mut s, Command::SetShuffle { on: true });
        }
        let mut first = vec![playing(&s).to_owned()];
        first.extend(played(&mut s, 4));
        assert_eq!(sorted(first), FIVE, "early {early}");
        for _ in 0..3 {
            assert_eq!(sorted(played(&mut s, 5)), FIVE, "early {early}");
        }
        // Off again: from the next round on, the order of the list.
        command(&mut s, Command::SetShuffle { on: false });
        played(&mut s, 5);
        let round = played(&mut s, 5);
        let at = round.iter().position(|title| title == "1").unwrap();
        let turned: Vec<_> = round[at..].iter().chain(&round[..at]).collect();
        assert_eq!(turned, FIVE.iter().collect::<Vec<_>>(), "early {early}");
    }
}

#[test]
fn shuffle_on_and_off_in_the_first_round_keeps_the_list_order() {
    let mut s = session();
    start(&mut s, "list", &FIVE, 2);
    command(&mut s, Command::SetShuffle { on: true });
    command(&mut s, Command::SetShuffle { on: false });
    repeat_all(&mut s);
    assert_eq!(played(&mut s, 7), ["4", "5", "1", "2", "3", "4", "5"]);
}

#[test]
fn songs_the_listener_queued_play_once_and_join_no_round() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        pick(&mut s, "P");
        command(&mut s, Command::AddToEnd { track: track("Z") });
        assert_eq!(
            played(&mut s, 9),
            ["P", "5", "Z", "1", "2", "3", "4", "5", "1"]
        );
        // Added while the next round waits already: still before the list starts again.
        played(&mut s, 4);
        assert_eq!(playing(&s), "5");
        command(&mut s, Command::AddToEnd { track: track("Y") });
        assert_eq!(titles(&s.queue.tail), ["Y"]);
        assert!(s.queue.lane.is_empty());
        assert_eq!(played(&mut s, 7), ["Y", "1", "2", "3", "4", "5", "1"]);
    }
}

#[test]
fn a_round_covers_the_parts_of_a_list_that_have_arrived() {
    let mut s = session();
    repeat_all(&mut s);
    // The last song so far is playing, so the next round waits already when more songs come.
    start_list(&mut s, 1, "list", &["3"]);
    assert_eq!(titles(&s.queue.lane), ["3"]);
    extend_earlier(&mut s, 1, &["1", "2"]);
    assert_eq!(titles(&s.queue.lane), ["1", "2", "3"]);
    extend_list(&mut s, 1, &["4"]);
    assert_eq!(titles(&s.queue.lane), ["4"], "this round goes on");
    assert_eq!(played(&mut s, 6), ["4", "1", "2", "3", "4", "1"]);
    extend_list(&mut s, 1, &["5"]);
    assert_eq!(played(&mut s, 5), ["2", "3", "4", "5", "1"]);
}

#[test]
fn jumping_into_the_next_round_begins_it_whole() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        played(&mut s, 1);
        let third = s.queue.lane[2].id;
        command(&mut s, Command::Jump { entry: third });
        assert_eq!(playing(&s), "3");
        assert_eq!(played(&mut s, 7), ["4", "5", "1", "2", "3", "4", "5"]);
    }
}

#[test]
fn a_song_removed_from_the_next_round_stays_away() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        played(&mut s, 1);
        let second = s.queue.lane[1].id;
        command(&mut s, Command::Remove { entry: second });
        repeat_off(&mut s);
        repeat_all(&mut s);
        assert_eq!(played(&mut s, 5), ["1", "3", "4", "5", "1"]);
        // All of it, one by one: the queue is empty and stays so.
        played(&mut s, 3);
        while let Some(entry) = s.queue.lane.first().map(|entry| entry.id) {
            command(&mut s, Command::Remove { entry });
        }
        command(&mut s, Command::Next);
        assert_eq!(playing(&s), "5");
    }
}

#[test]
fn clear_ends_the_rounds_and_undo_brings_them_back() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        command(&mut s, Command::ClearQueue);
        command(&mut s, Command::Next);
        assert_eq!(playing(&s), "4", "nothing plays that Up next did not show");
        undo(&mut s, UndoScope::Global);
        assert_eq!(played(&mut s, 6), ["5", "1", "2", "3", "4", "5"]);
        // The same while the next round waits.
        assert_eq!(titles(&s.queue.lane), FIVE);
        command(&mut s, Command::ClearQueue);
        assert!(s.queue.lane.is_empty());
        undo(&mut s, UndoScope::Global);
        assert_eq!(played(&mut s, 7), ["1", "2", "3", "4", "5", "1", "2"]);
    }
}

#[test]
fn undo_puts_a_song_back_in_front_of_the_next_round() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        let last = s.queue.lane[0].id;
        command(&mut s, Command::Remove { entry: last });
        assert_eq!(titles(&s.queue.lane), ["1", "2", "3", "4"]);
        undo(&mut s, UndoScope::Global);
        assert_eq!(titles(&s.queue.lane), ["5"]);
        assert_eq!(played(&mut s, 7), ["5", "1", "2", "3", "4", "5", "1"]);
        // The same for a song from Add to queue.
        played(&mut s, 4);
        command(&mut s, Command::AddToEnd { track: track("Z") });
        let added = s.queue.tail[0].id;
        command(&mut s, Command::Remove { entry: added });
        assert_eq!(titles(&s.queue.lane), FIVE);
        undo(&mut s, UndoScope::Global);
        assert!(s.queue.lane.is_empty());
        assert_eq!(played(&mut s, 7), ["Z", "1", "2", "3", "4", "5", "1"]);
    }
}

#[test]
fn undo_of_a_song_removed_from_the_next_round_keeps_that_round() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        played(&mut s, 1);
        let second = s.queue.lane[1].id;
        command(&mut s, Command::Remove { entry: second });
        undo(&mut s, UndoScope::Global);
        assert_eq!(titles(&s.queue.lane), FIVE);
        assert_eq!(played(&mut s, 7), ["1", "2", "3", "4", "5", "1", "2"]);
    }
}

#[test]
fn a_song_the_engine_had_ready_doubles_no_later_round() {
    for mut s in from_the_middle() {
        repeat_all(&mut s);
        played(&mut s, 1);
        // The engine holds the first song of the next round when Add to queue takes that round back.
        let ready = s.queue.lane[0].id;
        command(&mut s, Command::AddToEnd { track: track("Z") });
        s.handle(Input::Player(PlayerReport::Started { entry: ready }));
        assert_eq!(playing(&s), "1");
        assert_eq!(
            played(&mut s, 11),
            ["Z", "1", "2", "3", "4", "5", "1", "2", "3", "4", "5"]
        );
    }
}

#[test]
fn undo_of_a_new_list_brings_back_the_round_before_it() {
    let mut s = session();
    repeat_all(&mut s);
    start(&mut s, "old", &FIVE, 3);
    let started = start_list(&mut s, 2, "new", &["Y"]);
    extend_earlier(&mut s, 2, &["X"]);
    assert_eq!(titles(&s.queue.lane), ["X", "Y"]);
    undo(&mut s, UndoScope::Notice(notice(&started).undo.unwrap()));
    assert_eq!(titles(&s.queue.lane), ["5"]);
    assert_eq!(played(&mut s, 7), ["5", "1", "2", "3", "4", "5", "1"]);
}

// ---------- songs Banana added itself ----------

fn auto(session: &mut Session, name: &str) -> Vec<Effect> {
    command(
        session,
        Command::AppendAutoplay {
            track: track(name),
            related: false,
        },
    )
}

fn play(session: &mut Session, name: &str) -> Vec<Effect> {
    let track = track(name);
    command(
        session,
        Command::PlayNow {
            track,
            origin: Origin::Pick,
        },
    )
}

fn up(session: &Session) -> Vec<&str> {
    session
        .queue
        .upcoming()
        .map(|e| e.track.title.as_str())
        .collect()
}

fn now(session: &Session) -> &str {
    session.queue.current.as_ref().unwrap().track.title.as_str()
}

/// A pop song playing with one more in Up next, Autoplay adds pop, then the listener plays a metal song from search.
#[test]
fn a_new_song_takes_banana_s_picks_out_of_up_next_and_one_undo_brings_everything_back() {
    let mut s = session();
    play(&mut s, "Pop1");
    command(
        &mut s,
        Command::AddToEnd {
            track: track("Pop2"),
        },
    );
    command(&mut s, Command::Next);
    let added = auto(&mut s, "Pop3");
    assert!(!added.iter().any(|e| matches!(e, Effect::Notice(_))));
    auto(&mut s, "Pop4");
    s.position_ms = 4_000;

    let effects = play(&mut s, "Sandman");
    assert_eq!(now(&s), "Sandman");
    assert!(up(&s).is_empty());
    let loaded = window(&effects);
    assert!(
        loaded.next.iter().all(Option::is_none),
        "no old pick is loaded"
    );
    let said = notice(&effects);
    assert_eq!(said.kind, NoticeKind::AutoplayCleared { count: 2 });

    // A related song for the new one arrives, and Undo still goes back in one step.
    auto(&mut s, "Metal1");
    let token = said.undo.unwrap();
    let effects = undo(&mut s, UndoScope::Notice(token));
    assert_eq!(now(&s), "Pop2");
    assert_eq!(s.position_ms, 4_000);
    assert_eq!(window(&effects).position_ms, 4_000);
    assert_eq!(up(&s), ["Pop3", "Pop4"]);
    assert!(s.queue.tail.iter().all(|e| e.origin == Origin::Auto));
}

#[test]
fn the_listener_s_own_songs_stay_in_order_and_a_moved_pick_is_theirs() {
    let mut s = session();
    play(&mut s, "A");
    auto(&mut s, "B1");
    auto(&mut s, "B2");
    auto(&mut s, "B3");
    command(
        &mut s,
        Command::AddToEnd {
            track: track("Mine"),
        },
    );
    pick(&mut s, "Next");
    let b3 = s.queue.tail[2].id;
    let b1 = s.queue.tail[0].id;
    command(
        &mut s,
        Command::MoveTo {
            entry: b3,
            before: Some(b1),
        },
    );

    play(&mut s, "New");
    assert_eq!(up(&s), ["Next", "B3", "Mine"]);
}

#[test]
fn jump_next_and_previous_keep_banana_s_picks() {
    let mut s = session();
    play(&mut s, "A");
    auto(&mut s, "B1");
    auto(&mut s, "B2");
    auto(&mut s, "B3");
    let b2 = s.queue.tail[1].id;
    command(&mut s, Command::Jump { entry: b2 });
    assert_eq!(up(&s), ["B3"]);
    command(&mut s, Command::Previous);
    command(&mut s, Command::Next);
    assert_eq!(up(&s), ["B3"]);
}

#[test]
fn a_playlist_starts_without_asking_when_only_banana_s_picks_wait_and_one_undo_goes_back() {
    let mut s = session();
    play(&mut s, "A");
    auto(&mut s, "B1");
    let effects = start(&mut s, "list", &["P1", "P2"], 0);
    assert!(!effects.iter().any(|e| matches!(e, Effect::Prompt(_))));
    assert_eq!((now(&s), up(&s)), ("P1", vec!["P2"]));
    let token = notice(&effects).undo.unwrap();
    undo(&mut s, UndoScope::Notice(token));
    assert_eq!((now(&s), up(&s)), ("A", vec!["B1"]));
}

#[test]
fn a_playlist_starts_without_asking_when_only_related_songs_wait() {
    let mut s = session();
    play(&mut s, "A");
    command(
        &mut s,
        Command::AppendAutoplay {
            track: track("R1"),
            related: true,
        },
    );
    let effects = start(&mut s, "list", &["P1", "P2"], 0);
    assert!(!effects.iter().any(|e| matches!(e, Effect::Prompt(_))));
    assert_eq!((now(&s), up(&s)), ("P1", vec!["P2"]));
}

#[test]
fn keep_your_queue_counts_only_the_listener_s_songs_and_start_instead_takes_the_picks_out() {
    let mut s = session();
    play(&mut s, "A");
    auto(&mut s, "B1");
    command(
        &mut s,
        Command::AddToEnd {
            track: track("Mine"),
        },
    );
    let effects = start(&mut s, "list", &["P1", "P2"], 0);
    let asked = prompt(&effects).clone();
    assert_eq!(asked.surviving_picks, 1);
    command(
        &mut s,
        Command::ResolveKeepQueue {
            prompt: asked.id,
            choice: KeepQueueChoice::StartInstead,
        },
    );
    assert_eq!(up(&s), ["P2", "Mine"]);
}

#[test]
fn after_a_restart_banana_s_picks_are_still_known_and_leave_on_a_new_start() {
    let mut s = session();
    restore(&mut s, Some(1), 0, &[2]);
    command(
        &mut s,
        Command::AppendAutoplay {
            track: local_track(3),
            related: false,
        },
    );
    let (_, _, saved) = s.resume_state(10).unwrap();
    assert_eq!(saved.auto, [1]);

    let mut s = session();
    s.handle(Input::RestorePaused {
        current: Some(local_track(1)),
        position_ms: 0,
        up_next: vec![local_track(2), local_track(3)],
        auto: saved.auto,
        related: saved.related,
        shuffle: false,
        repeat: RepeatMode::Off,
    });
    command(
        &mut s,
        Command::PlayNow {
            track: local_track(4),
            origin: Origin::Pick,
        },
    );
    assert_eq!(up(&s), ["L2"]);
}

#[test]
fn a_restart_keeps_related_songs_apart_from_autoplay_ones() {
    let mut s = session();
    restore(&mut s, Some(1), 0, &[]);
    for (n, related) in [(2, true), (3, false)] {
        command(
            &mut s,
            Command::AppendAutoplay {
                track: local_track(n),
                related,
            },
        );
    }
    let (_, _, saved) = s.resume_state(10).unwrap();
    assert_eq!(saved.auto, [0, 1]);
    assert_eq!(saved.related, [0]);

    let mut s = session();
    s.handle(Input::RestorePaused {
        current: saved.current.map(|_| local_track(1)),
        position_ms: saved.position_ms,
        up_next: vec![local_track(2), local_track(3)],
        auto: saved.auto,
        related: saved.related,
        shuffle: saved.shuffle,
        repeat: saved.repeat,
    });
    let origins: Vec<_> = s.queue.upcoming().map(|e| e.origin.clone()).collect();
    assert_eq!(origins, [Origin::Related, Origin::Auto]);
    // Both are still Banana's: a new start takes them out.
    play(&mut s, "New");
    let left = up(&s);
    assert!(!left.contains(&"L2") && !left.contains(&"L3"), "{left:?}");
}

#[test]
fn starting_a_soundcloud_song_takes_banana_s_picks_out() {
    let mut s = session();
    play(&mut s, "A");
    auto(&mut s, "B1");
    command(
        &mut s,
        Command::QueueSoundCloud {
            track: track("Cloud"),
            thumbnail_url: None,
            placement: SoundCloudPlacement::Now,
        },
    );
    assert_eq!(now(&s), "Cloud");
    assert!(up(&s).is_empty());
}

#[test]
fn one_undo_puts_back_the_queued_song_that_was_started() {
    let mut s = session();
    play(&mut s, "A");
    auto(&mut s, "B1");
    command(
        &mut s,
        Command::AddToEnd {
            track: track("Mine"),
        },
    );
    let effects = play(&mut s, "Mine");
    let token = notice(&effects).undo.unwrap();
    undo(&mut s, UndoScope::Notice(token));
    assert_eq!(now(&s), "A");
    assert_eq!(up(&s), ["B1", "Mine"]);
}

#[test]
fn one_undo_takes_back_a_whole_list_that_replaced_banana_s_picks() {
    let mut s = session();
    play(&mut s, "A");
    auto(&mut s, "B1");
    let effects = start_list(&mut s, 1, "liked", &["L1", "L2"]);
    let token = notice(&effects).undo.unwrap();
    command(
        &mut s,
        Command::ExtendList {
            list: 1,
            tracks: metas(&["L3"]),
            earlier: false,
        },
    );
    assert_eq!(up(&s), ["L2", "L3"]);
    undo(&mut s, UndoScope::Notice(token));
    assert_eq!(now(&s), "A");
    assert_eq!(up(&s), ["B1"]);
}

fn soundcloud_list(s: &mut Session, names: &[&str]) {
    let tracks = names
        .iter()
        .map(|name| TrackMeta {
            identity: TrackIdentity::SoundCloud(
                crate::soundcloud::Permalink::parse(&format!(
                    "https://soundcloud.com/artist/{name}"
                ))
                .unwrap(),
            ),
            ..track(name)
        })
        .collect();
    command(
        s,
        Command::StartList {
            list: 1,
            source: source("artist"),
            tracks,
            picked: false,
        },
    );
}

fn fail(s: &mut Session) {
    let entry = s.queue.current.as_ref().unwrap().id;
    s.handle(Input::Player(PlayerReport::Failed {
        entry,
        reason: UnavailableReason::SoundCloudUnavailable,
    }));
}

#[test]
fn a_soundcloud_song_of_a_list_that_fails_is_passed_over() {
    let mut s = session();
    soundcloud_list(&mut s, &["one", "two", "three", "four", "five", "six"]);
    fail(&mut s);
    assert_eq!((playing(&s), s.playing), ("two", true));
    let entry = s.queue.current.as_ref().unwrap().id;
    s.handle(Input::Player(PlayerReport::Started { entry }));
    // The count starts again after a song that plays, and three in a row stop at the third.
    fail(&mut s);
    fail(&mut s);
    assert_eq!((playing(&s), s.playing), ("four", true));
    fail(&mut s);
    assert_eq!((playing(&s), s.playing), ("four", false));
    // The ones it went past keep their row, in the order they failed.
    assert_eq!(
        titles(&s.queue.lane),
        ["one", "two", "three", "five", "six"]
    );
}

#[test]
fn previews_in_a_row_do_not_stop_the_music_but_a_round_of_only_previews_ends() {
    let mut s = session();
    soundcloud_list(&mut s, &["one", "two", "three", "four", "five", "six"]);
    for _ in 0..5 {
        fails(&mut s, UnavailableReason::SoundCloudPreview);
    }
    assert_eq!((playing(&s), s.playing), ("six", true));
    repeat(&mut s, RepeatMode::All);
    let mut tries = 0;
    while s.playing {
        fails(&mut s, UnavailableReason::SoundCloudPreview);
        tries += 1;
        assert!(tries < 100);
    }
}

/// What the Play button and the media keys go by: (playing, starting).
fn shown(s: &Session) -> (bool, bool) {
    match s.snapshot() {
        QueueSnapshot::Open {
            playing,
            play_pending,
            ..
        } => (playing, play_pending),
        QueueSnapshot::Locked { .. } => panic!("open queue"),
    }
}

#[test]
fn a_soundcloud_song_says_that_it_is_starting_until_it_is_heard() {
    let mut s = session();
    soundcloud_list(&mut s, &["one", "two"]);
    assert_eq!(shown(&s), (false, true));
    // A pause while it starts holds, also when the start is reported after it.
    let effects = command(&mut s, Command::TogglePlay);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Player(PlayerCommand::Pause)))
    );
    assert_eq!(shown(&s), (false, false));
    plays(&mut s);
    assert_eq!(shown(&s), (false, false));

    command(&mut s, Command::TogglePlay);
    assert_eq!(shown(&s), (false, true));
    plays(&mut s);
    assert_eq!(shown(&s), (true, false));
    // At its end it is not starting any more, and the next one is.
    let entry = now_id(&s);
    s.handle(Input::Player(PlayerReport::Ended { entry }));
    assert_eq!(shown(&s), (false, false));
    s.handle(Input::Tick { now_ms: 0 });
    assert_eq!(shown(&s), (false, true));
    fail(&mut s);
    assert_eq!(shown(&s), (false, false));
}

#[test]
fn a_pause_report_from_before_play_was_pressed_again_changes_nothing() {
    let mut s = session();
    restore(&mut s, Some(1), 4_000, &[]);
    command(&mut s, Command::TogglePlay);
    plays(&mut s);
    let entry = now_id(&s);
    let paused = |position_ms| Input::Player(PlayerReport::Paused { entry, position_ms });
    command(&mut s, Command::TogglePlay);
    command(&mut s, Command::TogglePlay);
    assert!(s.handle(paused(5_000)).is_empty());
    assert_eq!(shown(&s), (true, false));
    // The answer to a pause that holds still says where the song stands.
    command(&mut s, Command::TogglePlay);
    s.handle(paused(6_000));
    assert_eq!((shown(&s), s.position_ms), ((false, false), 6_000));
}

#[test]
fn a_pause_from_outside_banana_counts_while_the_queue_wants_sound() {
    let mut s = session();
    restore(&mut s, Some(1), 4_000, &[]);
    command(&mut s, Command::TogglePlay);
    plays(&mut s);
    let elsewhere = |entry| {
        Input::Player(PlayerReport::PausedElsewhere {
            entry,
            position_ms: 5_000,
        })
    };
    assert!(s.handle(elsewhere(EntryId::from_raw(999))).is_empty());
    let entry = now_id(&s);
    s.handle(elsewhere(entry));
    assert_eq!((shown(&s), s.position_ms), ((false, false), 5_000));
    // Play in Banana goes on with it.
    command(&mut s, Command::TogglePlay);
    assert_eq!(shown(&s), (true, false));
}

/// Whether the page's clock stands still while the song plays.
fn held(s: &Session) -> bool {
    matches!(s.snapshot(), QueueSnapshot::Open { held: true, .. })
}

fn sound(s: &mut Session, position_ms: u32) -> Vec<Effect> {
    let entry = now_id(s);
    s.handle(Input::Player(PlayerReport::Position { entry, position_ms }))
}

#[test]
fn a_soundcloud_song_s_clock_waits_until_its_sound_moves() {
    let mut s = session();
    soundcloud_list(&mut s, &["one", "two"]);
    assert!(
        !held(&s),
        "a start that is not heard yet is pending, not held"
    );
    plays(&mut s);
    // The widget said play: the Play button shows it, and only the clock waits.
    assert_eq!((shown(&s), held(&s)), ((true, false), true));
    sound(&mut s, 0);
    assert!(held(&s), "the same place again is no motion");
    let effects = sound(&mut s, 20);
    assert_eq!((shown(&s), held(&s)), ((true, false), false));
    assert!(matches!(
        effects.as_slice(),
        [Effect::State(QueueSnapshot::Open {
            held: false,
            position_ms: 20,
            ..
        })]
    ));
    // Once it moved, later reports leave it alone.
    sound(&mut s, 230);
    assert!(!held(&s));
    // After a pause the widget's play comes early again.
    command(&mut s, Command::TogglePlay);
    s.handle(Input::Player(PlayerReport::Paused {
        entry: now_id(&s),
        position_ms: 230,
    }));
    assert!(!held(&s));
    command(&mut s, Command::TogglePlay);
    plays(&mut s);
    assert!(held(&s));
    sound(&mut s, 250);
    assert!(!held(&s));
}

#[test]
fn an_apple_song_that_waits_for_sound_holds_only_the_clock() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    let entry = now_id(&s);
    let report = |held| Input::Player(PlayerReport::Held { entry, held });
    // Before the start the pending flag holds the clock already.
    s.handle(report(true));
    assert_eq!((shown(&s), held(&s)), ((false, true), false));
    plays(&mut s);
    sound(&mut s, 5_000);
    assert!(!held(&s), "Apple's clock is not held by its first report");
    let effects = s.handle(report(true));
    assert!(matches!(
        effects.as_slice(),
        [Effect::State(QueueSnapshot::Open {
            playing: true,
            play_pending: false,
            held: true,
            position_ms: 5_000,
            ..
        })]
    ));
    assert!(s.handle(report(true)).is_empty(), "no change, no snapshot");
    // A report for another song does nothing.
    let other = EntryId::from_raw(999);
    s.handle(Input::Player(PlayerReport::Held {
        entry: other,
        held: false,
    }));
    assert!(held(&s));
    s.handle(report(false));
    assert_eq!((shown(&s), held(&s)), ((true, false), false));
    // A pause ends the wait, and so does a new start.
    s.handle(report(true));
    s.handle(Input::Player(PlayerReport::Paused {
        entry,
        position_ms: 5_000,
    }));
    assert!(!held(&s));
    command(&mut s, Command::TogglePlay);
    plays(&mut s);
    assert!(!held(&s));
    s.handle(report(true));
    command(&mut s, Command::Next);
    assert!(!held(&s), "the next song does not inherit the wait");
}

#[test]
fn soundcloud_failures_between_other_songs_do_not_add_up() {
    let mut s = session();
    soundcloud_list(&mut s, &["one", "two", "three", "four"]);
    for next in ["a", "b", "c"] {
        pick(&mut s, next);
        fail(&mut s);
        assert_eq!((playing(&s), s.playing), (next, true));
        let entry = s.queue.current.as_ref().unwrap().id;
        s.handle(Input::Player(PlayerReport::Ended { entry }));
        s.handle(Input::Tick { now_ms: 0 });
    }
    assert_eq!((playing(&s), s.playing), ("four", true));
}

#[test]
fn a_soundcloud_song_that_fails_stays_when_paused_or_last_and_gets_a_new_try() {
    let mut s = session();
    soundcloud_list(&mut s, &["one", "two"]);
    command(&mut s, Command::TogglePlay);
    fail(&mut s);
    assert_eq!((playing(&s), s.playing), ("one", false));
    assert!(s.current_unavailable());
    command(&mut s, Command::Next);
    fail(&mut s);
    assert_eq!((playing(&s), s.playing), ("two", false));
    command(&mut s, Command::Previous);
    assert_eq!(playing(&s), "one");
    assert!(!s.current_unavailable());
}

#[test]
fn undo_of_a_new_list_keeps_the_songs_previous_put_back_in_up_next() {
    for presses in 1..=3 {
        let mut s = session();
        start(&mut s, "base", &["A", "B", "C", "D", "E"], 0);
        for _ in 0..presses {
            command(&mut s, Command::Next);
        }
        for _ in 0..presses {
            command(&mut s, Command::Previous);
        }
        assert_eq!(titles(&s.queue.lane), ["B", "C", "D", "E"]);
        let started = start_list(&mut s, 2, "other", &["X", "Y", "Z"]);
        // The new list plays on before Undo.
        command(&mut s, Command::Next);
        command(&mut s, Command::Next);
        let token = notice(&started).undo.unwrap();
        undo(&mut s, UndoScope::Notice(token));
        assert_eq!(
            titles(&s.queue.lane),
            ["B", "C", "D", "E"],
            "{presses} presses"
        );
    }
}

#[test]
fn undo_of_a_new_list_that_dropped_autoplay_keeps_a_song_previous_put_back() {
    let mut s = session();
    start(&mut s, "base", &["A", "B", "C"], 0);
    auto(&mut s, "M");
    command(&mut s, Command::Next);
    command(&mut s, Command::Previous);
    let started = start_list(&mut s, 2, "other", &["X", "Y"]);
    assert!(s.queue.tail.is_empty());
    let token = notice(&started).undo.unwrap();
    undo(&mut s, UndoScope::Notice(token));
    assert_eq!(playing(&s), "A");
    assert_eq!(titles(&s.queue.lane), ["B", "C"]);
    assert_eq!(titles(&s.queue.tail), ["M"]);
}

fn soundcloud_song(n: u8) -> SoundCloudSong {
    SoundCloudSong {
        track: TrackMeta {
            identity: TrackIdentity::SoundCloud(
                crate::soundcloud::Permalink::parse(&format!(
                    "https://soundcloud.com/up{n}/song{n}"
                ))
                .unwrap(),
            ),
            library_id: None,
            title: PlainText::sanitize(&format!("Song {n}")),
            artist: PlainText::sanitize(&format!("Uploader {n}")),
            album: None,
            duration_ms: None,
        },
        thumbnail_url: None,
    }
}

#[test]
fn a_soundcloud_playlist_joins_up_next_in_order_as_one_run_with_one_undo_step() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    pick(&mut s, "OldPick");
    let effects = command(
        &mut s,
        Command::QueueSoundCloudPlaylist {
            title: Some(PlainText::sanitize("Mix")),
            songs: (1..=3).map(soundcloud_song).collect(),
            placement: Default::default(),
        },
    );
    // Playlist order, ahead of the older pick, then the rest of the queue.
    let upcoming: Vec<_> = s.queue.upcoming().cloned().collect();
    assert_eq!(
        titles(&upcoming),
        ["Song 1", "Song 2", "Song 3", "OldPick", "B"]
    );
    // Each song is its own SoundCloud entry credited to its own uploader.
    for (n, entry) in upcoming.iter().take(3).enumerate() {
        assert_eq!(entry.track.artist.as_str(), format!("Uploader {}", n + 1));
        assert!(matches!(
            entry.origin,
            Origin::SoundCloud {
                sound_url: None,
                ..
            }
        ));
    }
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::Notice(notice) if matches!(&notice.kind, NoticeKind::Added { title, then }
            if title.as_str() == "Mix" && then.as_ref().is_some_and(|t| t.as_str() == "OldPick"))
    )));
    // One Undo step takes the whole run back out.
    undo(&mut s, UndoScope::Global);
    let upcoming: Vec<_> = s.queue.upcoming().cloned().collect();
    assert_eq!(titles(&upcoming), ["OldPick", "B"]);
    // Without a title the notice names the first song; with no songs nothing changes.
    command(
        &mut s,
        Command::QueueSoundCloudPlaylist {
            title: None,
            songs: vec![soundcloud_song(9)],
            placement: Default::default(),
        },
    );
    assert_eq!(
        s.queue.upcoming().next().unwrap().track.title.as_str(),
        "Song 9"
    );
    let before = s.resume_revision();
    command(
        &mut s,
        Command::QueueSoundCloudPlaylist {
            title: None,
            songs: Vec::new(),
            placement: Default::default(),
        },
    );
    assert_eq!(s.resume_revision(), before);
    // To the end of the queue: behind everything, in playlist order, and one Undo step.
    let upcoming: Vec<_> = s.queue.upcoming().cloned().collect();
    let held = titles(&upcoming).len();
    command(
        &mut s,
        Command::QueueSoundCloudPlaylist {
            title: None,
            songs: (21..=22).map(soundcloud_song).collect(),
            placement: SoundCloudPlacement::End,
        },
    );
    let upcoming: Vec<_> = s.queue.upcoming().cloned().collect();
    assert_eq!(titles(&upcoming)[held..], ["Song 21", "Song 22"]);
    undo(&mut s, UndoScope::Global);
    assert_eq!(s.queue.upcoming().count(), held);
    // Play now: the first starts, the rest go ahead of the queue.
    command(
        &mut s,
        Command::QueueSoundCloudPlaylist {
            title: None,
            songs: (31..=33).map(soundcloud_song).collect(),
            placement: SoundCloudPlacement::Now,
        },
    );
    assert_eq!(
        s.queue.current.as_ref().unwrap().track.title.as_str(),
        "Song 31"
    );
    let upcoming: Vec<_> = s.queue.upcoming().cloned().collect();
    assert_eq!(titles(&upcoming)[..2], ["Song 32", "Song 33"]);
    assert_eq!(upcoming.len(), held + 2);
}

#[test]
fn a_soundcloud_playlist_added_at_the_end_plays_before_the_list_starts_again() {
    let mut s = session();
    start_list(&mut s, 1, "mine", &["A", "B"]);
    repeat_all(&mut s);
    assert_eq!(played(&mut s, 1), ["B"]);
    assert_eq!(titles(&s.queue.lane), ["A", "B"], "the next round waits");
    command(
        &mut s,
        Command::QueueSoundCloudPlaylist {
            title: None,
            songs: vec![soundcloud_song(1), soundcloud_song(2)],
            placement: SoundCloudPlacement::End,
        },
    );
    assert_eq!(played(&mut s, 4), ["Song 1", "Song 2", "A", "B"]);
}

fn now_id(s: &Session) -> EntryId {
    s.queue.current.as_ref().unwrap().id
}

fn fails(s: &mut Session, reason: UnavailableReason) -> Vec<Effect> {
    let entry = now_id(s);
    s.handle(Input::Player(PlayerReport::Failed { entry, reason }))
}

fn plays(s: &mut Session) {
    let entry = now_id(s);
    s.handle(Input::Player(PlayerReport::Started { entry }));
}

fn repeat(s: &mut Session, mode: RepeatMode) {
    command(s, Command::SetRepeat { mode });
}

fn upcoming(s: &Session) -> Vec<&str> {
    s.queue
        .upcoming()
        .map(|entry| entry.track.title.as_str())
        .collect()
}

#[test]
fn a_song_that_cannot_play_is_passed_over_only_for_a_reason_of_its_own() {
    use UnavailableReason::*;
    for (reason, goes_on) in [
        (NotInStorefront, true),
        (UploadUnavailable, true),
        (Restricted, true),
        (Unknown, true),
        (FileMissing, true),
        (UnsupportedFormat, true),
        (DecodeFailed, true),
        (SoundCloudUnavailable, true),
        (SoundCloudPreview, true),
        (SubscriptionInactive, false),
        (AuthorizationExpired, false),
        (Connection, false),
        (OutputUnavailable, false),
        (OutputBusy, false),
        (AddonUnavailable, false),
    ] {
        let mut s = session();
        start(&mut s, "list", &["A", "B", "C", "D"], 0);
        plays(&mut s);
        command(&mut s, Command::Next);
        let b = now_id(&s);
        let effects = fails(&mut s, reason);
        if goes_on {
            assert_eq!((playing(&s), s.playing), ("C", true), "{reason:?}");
            assert_eq!(upcoming(&s), ["B", "D"], "the row stays");
            assert_eq!(
                notice(&effects).kind,
                NoticeKind::PassedOver {
                    title: PlainText::sanitize("B"),
                    reason
                }
            );
            let next = window(&effects).next.each_ref();
            let next = next.map(|slot| slot.as_ref().map(|slot| slot.track.title.as_str()));
            assert_eq!(next, [Some("D"), None], "it gets no second turn by itself");
        } else {
            assert_eq!((now_id(&s), s.playing), (b, false), "{reason:?}");
            assert_eq!(upcoming(&s), ["C", "D"]);
        }
        let entry = s.entry(b).unwrap();
        assert_eq!(s.availability(entry), Availability::Unavailable { reason });
    }
}

#[test]
fn a_song_started_by_hand_stays_with_its_error_until_it_has_played() {
    let missing = UnavailableReason::FileMissing;
    let picked = |s: &mut Session| {
        command(
            s,
            Command::StartList {
                list: 1,
                source: source("list"),
                tracks: metas(&["A", "B", "C"]),
                picked: true,
            },
        )
    };
    let mut s = session();
    picked(&mut s);
    fails(&mut s, missing);
    assert_eq!((playing(&s), s.playing), ("A", false), "a clicked row");
    // Play tries it again, and it is still the listener's choice.
    let effects = command(&mut s, Command::TogglePlay);
    assert!(window(&effects).playing && !s.current_unavailable());
    fails(&mut s, missing);
    assert_eq!((playing(&s), s.playing), ("A", false), "Play");
    command(&mut s, Command::Next);
    fails(&mut s, missing);
    assert_eq!(
        (playing(&s), s.playing),
        ("C", true),
        "Next is no choice of a song"
    );
    let b = s.queue.lane[0].id;
    command(&mut s, Command::Jump { entry: b });
    assert!(!s.current_unavailable(), "it gets a new try");
    fails(&mut s, missing);
    assert_eq!((playing(&s), s.playing), ("B", false), "Jump");
    // Once it has played, a damaged end does not stop the music.
    let mut s = session();
    picked(&mut s);
    plays(&mut s);
    fails(&mut s, UnavailableReason::DecodeFailed);
    assert_eq!((playing(&s), s.playing), ("B", true));
}

#[test]
fn three_failures_in_a_row_stop_and_nothing_is_lost() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C", "D", "E"], 0);
    plays(&mut s);
    command(&mut s, Command::Next);
    for _ in 0..3 {
        fails(&mut s, UnavailableReason::FileMissing);
    }
    assert_eq!((playing(&s), s.playing), ("D", false));
    assert_eq!(upcoming(&s), ["B", "C", "E"]);
    // The next one is E, not a song that failed.
    command(&mut s, Command::Next);
    assert_eq!(playing(&s), "E");
    assert!(matches!(
        s.snapshot(),
        QueueSnapshot::Open {
            can_next: false,
            can_edit: true,
            upcoming_count: 2,
            ..
        }
    ));
}

#[test]
fn retry_skip_previous_and_undo_reach_a_song_that_was_passed_over() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C", "D"], 0);
    plays(&mut s);
    command(&mut s, Command::Next);
    let b = now_id(&s);
    fails(&mut s, UnavailableReason::Restricted);
    plays(&mut s);
    // Previous goes to the song that played before, not to the one that did not.
    command(&mut s, Command::Previous);
    assert_eq!(playing(&s), "A");
    plays(&mut s);
    command(&mut s, Command::SkipUnavailable { entry: b });
    assert_eq!(upcoming(&s), ["C", "D"]);
    undo(&mut s, UndoScope::Global);
    assert!(upcoming(&s).contains(&"B"));
    // Retry gives it its turn back.
    let effects = command(&mut s, Command::RetryEntry { entry: b });
    let next = window(&effects).next.each_ref();
    assert!(
        next.iter()
            .any(|slot| slot.as_ref().is_some_and(|slot| slot.entry == b))
    );
    command(&mut s, Command::Jump { entry: b });
    plays(&mut s);
    assert!(!s.current_unavailable());
}

#[test]
fn a_song_that_fails_as_the_last_or_with_repeat_one_stays() {
    let missing = UnavailableReason::FileMissing;
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    plays(&mut s);
    command(&mut s, Command::Next);
    fails(&mut s, missing);
    assert_eq!((playing(&s), s.playing), ("B", false));
    // Retry on the song that stopped the music plays it, not only clears its mark.
    let entry = now_id(&s);
    let effects = command(&mut s, Command::RetryEntry { entry });
    assert_eq!(window(&effects).current.as_ref().unwrap().entry, entry);
    assert!(s.playing && !s.current_unavailable());
    // A song that is fine and only paused stays paused.
    plays(&mut s);
    command(&mut s, Command::TogglePlay);
    command(&mut s, Command::RetryEntry { entry });
    assert!(!s.playing);
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    repeat(&mut s, RepeatMode::One);
    fails(&mut s, missing);
    assert_eq!((playing(&s), s.playing), ("A", false));
}

/// Only songs that failed are left behind the last one: the queue ends there.
#[test]
fn the_queue_ends_when_only_failed_songs_are_left() {
    let mut s = session();
    start(&mut s, "list", &["A", "B"], 0);
    fails(&mut s, UnavailableReason::FileMissing);
    plays(&mut s);
    let entry = now_id(&s);
    s.handle(Input::Player(PlayerReport::Ended { entry }));
    let effects = s.handle(Input::Tick { now_ms: 0 });
    assert_eq!(notice(&effects).kind, NoticeKind::EndOfQueue);
    assert_eq!((playing(&s), s.playing), ("B", false));
    assert_eq!(upcoming(&s), ["A"]);
}

#[test]
fn repeat_all_goes_round_past_a_song_that_fails_and_keeps_one_row_for_it() {
    for shuffled in [false, true] {
        let mut s = session();
        command(&mut s, Command::SetShuffle { on: shuffled });
        start(&mut s, "list", &["A", "bad", "C"], 0);
        repeat(&mut s, RepeatMode::All);
        let mut heard = Vec::new();
        for _ in 0..12 {
            if playing(&s) == "bad" {
                fails(&mut s, UnavailableReason::FileMissing);
                continue;
            }
            plays(&mut s);
            heard.push(playing(&s).to_owned());
            let entry = now_id(&s);
            s.handle(Input::Player(PlayerReport::Ended { entry }));
            s.handle(Input::Tick { now_ms: 0 });
            assert!(s.playing, "{heard:?}");
            let failed = s
                .queue
                .upcoming()
                .filter(|entry| s.queue.passed.contains(&entry.id));
            assert!(failed.count() <= 1);
        }
        for pair in heard.chunks_exact(2) {
            assert!(
                pair.contains(&"A".into()) && pair.contains(&"C".into()),
                "{heard:?}"
            );
        }
        if !shuffled {
            assert_eq!(heard[..4], ["A", "C", "A", "C"]);
        }
    }
}

/// A row that lost its mark would look like the next song and never get its turn.
#[test]
fn a_song_that_plays_after_it_failed_leaves_no_older_row() {
    let mut s = session();
    start(&mut s, "list", &["A", "B", "C"], 0);
    repeat(&mut s, RepeatMode::All);
    let mut heard = Vec::new();
    for turn in 0..6 {
        if turn == 1 {
            fails(&mut s, UnavailableReason::SoundCloudUnavailable);
            assert_eq!(upcoming(&s)[0], "B");
        }
        plays(&mut s);
        heard.push(playing(&s).to_owned());
        let entry = now_id(&s);
        s.handle(Input::Player(PlayerReport::Ended { entry }));
        s.handle(Input::Tick { now_ms: 0 });
        if heard.len() == 4 {
            assert_eq!(upcoming(&s), ["A", "B", "C"], "only the next round");
        }
    }
    assert_eq!(heard, ["A", "C", "A", "B", "C", "A"]);
    assert!(s.queue.passed.is_empty());
}

/// Banana's own player opens the next file ahead of time. One it can't open has no turn: the one after it starts.
#[test]
fn a_file_the_player_went_past_keeps_its_row_and_is_named() {
    let mut s = session();
    let rev = window(&start(&mut s, "list", &["A", "B", "C", "D"], 0)).rev;
    plays(&mut s);
    let (b, c) = (s.queue.lane[0].id, s.queue.lane[1].id);
    let reason = UnavailableReason::FileMissing;
    s.handle(Input::Player(PlayerReport::Rejected {
        rev,
        entry: b,
        reason,
    }));
    let effects = s.handle(Input::Player(PlayerReport::Started { entry: c }));
    assert_eq!(playing(&s), "C");
    assert_eq!(upcoming(&s), ["B", "D"]);
    assert_eq!(
        notice(&effects).kind,
        NoticeKind::PassedOver {
            title: PlainText::sanitize("B"),
            reason
        }
    );
}

/// The player refuses a file whose turn it is with `Rejected`, not `Failed`.
#[test]
fn a_file_refused_at_its_turn_is_passed_over() {
    let local = |n: u8| TrackMeta {
        identity: TrackIdentity::Local(LocalId::parse(&format!("l.{n:032}")).unwrap()),
        ..track("file")
    };
    let mut s = session();
    command(
        &mut s,
        Command::StartList {
            list: 1,
            source: source("list"),
            tracks: vec![local(1), local(2)],
            picked: false,
        },
    );
    let first = now_id(&s);
    let rev = WindowRev(s.window_rev);
    s.handle(Input::Player(PlayerReport::Rejected {
        rev,
        entry: first,
        reason: UnavailableReason::FileMissing,
    }));
    assert_ne!(now_id(&s), first);
    assert!(s.playing);
}

/// Play now on a playlist link is a new start: Autoplay's songs leave, and one Undo takes the whole playlist out again.
#[test]
fn a_soundcloud_playlist_played_now_takes_autoplay_songs_out_and_one_undo_brings_them_back() {
    let mut s = session();
    play(&mut s, "Pop1");
    auto(&mut s, "Pop2");
    s.position_ms = 4_000;
    let effects = command(
        &mut s,
        Command::QueueSoundCloudPlaylist {
            title: None,
            songs: vec![soundcloud_song(1), soundcloud_song(2), soundcloud_song(3)],
            placement: SoundCloudPlacement::Now,
        },
    );
    assert_eq!((now(&s), up(&s)), ("Song 1", vec!["Song 2", "Song 3"]));
    let said = notice(&effects);
    assert_eq!(said.kind, NoticeKind::AutoplayCleared { count: 1 });
    undo(&mut s, UndoScope::Notice(said.undo.unwrap()));
    assert_eq!((now(&s), up(&s)), ("Pop1", vec!["Pop2"]));
    assert_eq!(s.position_ms, 4_000);
}

#[test]
fn undo_of_a_new_start_never_leaves_the_song_it_brings_back_in_up_next_too() {
    let mut s = session();
    start_list(&mut s, 1, "one", &["A", "B"]);
    start_list(&mut s, 2, "two", &["C", "D"]);
    command(&mut s, Command::Next);
    auto(&mut s, "M");
    play(&mut s, "Three");
    command(&mut s, Command::Previous);
    command(&mut s, Command::Previous);
    play(&mut s, "Three");
    undo(&mut s, UndoScope::Global);
    let current = s.queue.current.as_ref().unwrap().id;
    let upcoming: Vec<_> = s.queue.upcoming().map(|entry| entry.id).collect();
    assert!(!upcoming.contains(&current), "{upcoming:?}");
}

/// A list of five with `presses` songs played and then gone back over, so Previous has put them back in Up next.
fn returned_to_up_next(presses: usize) -> Session {
    let mut s = session();
    start(&mut s, "base", &["A", "B", "C", "D", "E"], 0);
    for _ in 0..presses {
        command(&mut s, Command::Next);
    }
    for _ in 0..presses {
        command(&mut s, Command::Previous);
    }
    assert_eq!(titles(&s.queue.lane), ["B", "C", "D", "E"]);
    s
}

#[test]
fn undo_of_a_remove_brings_back_a_song_previous_put_back() {
    for presses in 1..=3 {
        let mut s = returned_to_up_next(presses);
        let b = s.queue.lane[0].id;
        let removed = command(&mut s, Command::Remove { entry: b });
        undo(&mut s, UndoScope::Notice(notice(&removed).undo.unwrap()));
        assert_eq!(titles(&s.queue.lane), ["B", "C", "D", "E"]);
    }
}

#[test]
fn undo_of_a_clear_brings_back_the_songs_previous_put_back() {
    for presses in 1..=3 {
        let mut s = returned_to_up_next(presses);
        let cleared = command(&mut s, Command::ClearQueue);
        undo(&mut s, UndoScope::Notice(notice(&cleared).undo.unwrap()));
        assert_eq!(titles(&s.queue.lane), ["B", "C", "D", "E"]);
    }
}

#[test]
fn undo_of_a_jump_brings_back_the_songs_previous_put_back() {
    for presses in 1..=3 {
        let mut s = returned_to_up_next(presses);
        let d = s.queue.lane[2].id;
        let jumped = command(&mut s, Command::Jump { entry: d });
        undo(&mut s, UndoScope::Notice(notice(&jumped).undo.unwrap()));
        assert_eq!(titles(&s.queue.lane), ["B", "C", "E"], "{presses} presses");
    }
}

#[test]
fn undo_brings_back_an_autoplay_song_previous_put_back() {
    for step in 0..3 {
        let mut s = session();
        start(&mut s, "base", &["A"], 0);
        auto(&mut s, "M");
        auto(&mut s, "N");
        command(&mut s, Command::Next);
        command(&mut s, Command::Previous);
        let m = s.queue.tail[0].id;
        let n = s.queue.tail[1].id;
        let effects = command(
            &mut s,
            match step {
                0 => Command::Remove { entry: m },
                1 => Command::ClearQueue,
                _ => Command::Jump { entry: n },
            },
        );
        undo(&mut s, UndoScope::Notice(notice(&effects).undo.unwrap()));
        let expected: &[&str] = if step < 2 { &["M", "N"] } else { &["M"] };
        assert_eq!(titles(&s.queue.tail), expected, "step {step}");
    }
}

#[test]
fn undo_of_a_jump_does_not_bring_back_a_song_that_played_again() {
    let mut s = returned_to_up_next(1);
    let d = s.queue.lane[2].id;
    let jumped = command(&mut s, Command::Jump { entry: d });
    // Back through the songs jumped over: C, then B, which plays again. Then on to C.
    command(&mut s, Command::Previous);
    command(&mut s, Command::Previous);
    assert_eq!(playing(&s), "B");
    command(&mut s, Command::Next);
    assert_eq!(playing(&s), "C");
    undo(&mut s, UndoScope::Notice(notice(&jumped).undo.unwrap()));
    let upcoming: Vec<_> = (s.queue.upcoming())
        .map(|entry| entry.track.title.as_str())
        .collect();
    assert_eq!(upcoming, ["D", "E"]);
}

#[test]
fn undo_after_a_song_plays_on_brings_the_returned_song_back_once() {
    for step in 0..3 {
        let mut s = returned_to_up_next(1);
        let b = s.queue.lane[0].id;
        let d = s.queue.lane[2].id;
        let effects = command(
            &mut s,
            match step {
                0 => Command::Remove { entry: b },
                1 => Command::ClearQueue,
                _ => Command::Jump { entry: d },
            },
        );
        command(&mut s, Command::Next);
        undo(&mut s, UndoScope::Notice(notice(&effects).undo.unwrap()));
        let mut ids: Vec<_> = s.queue.upcoming().map(|entry| entry.id).collect();
        assert!(ids.contains(&b), "step {step}");
        ids.extend(s.queue.current.as_ref().map(|entry| entry.id));
        let all = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), all, "step {step}");
    }
}
