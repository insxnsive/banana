use super::*;

/// The last thing said about each entry: bindings first, then the states of their tokens.
fn told(out: &[WorkerOut], known: &mut HashMap<u64, ArtRecord>) {
    for event in events(out) {
        match event {
            AppleEvent::QueueArt { items, .. } => {
                for item in items {
                    known.insert(item.entry.get(), item.art.clone());
                }
            }
            AppleEvent::ArtState { records, .. } => {
                for record in records {
                    for art in known.values_mut().filter(|art| art.token == record.token) {
                        art.clone_from(record);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Polls until `done` holds for what was told. Fails after `PATIENCE`.
fn told_until(
    rig: &mut Rig,
    known: &mut HashMap<u64, ArtRecord>,
    done: impl Fn(&HashMap<u64, ArtRecord>) -> bool,
) {
    let end = Instant::now() + PATIENCE;
    while !done(known) {
        assert!(Instant::now() < end, "never told: {known:?}");
        let out = rig.drain(Duration::from_millis(10));
        told(&out, known);
    }
}

fn song_lookups(rig: &Rig) -> usize {
    rig.sent().iter().filter(|p| p.ends_with("/songs")).count()
}

#[test]
fn the_playing_song_and_the_first_25_get_covers_also_when_nothing_ever_named_them() {
    let ids = numbered("q", 40);
    let playable: Vec<&'static str> = ids
        .iter()
        .map(|id| &*Box::leak(id.clone().into_boxed_str()))
        .collect();
    let mut rig = art_rig(&playable);
    rig.link.0.lock().unwrap().lookup_art = Art::Own;
    let mut known = HashMap::new();
    let out = rig.send(queue_art(7, &ids));
    told(&out, &mut known);
    assert_eq!(known.len(), 40, "every entry has a token at once");
    assert!(known.values().all(|art| art.state == ArtStatus::Registered));
    told_until(&mut rig, &mut known, |known| {
        (1..=26).all(|entry| ready(&known[&entry]))
    });
    assert!(
        (27..=40).all(|entry| !ready(&known[&entry])),
        "the rest is downloaded only while a page shows it"
    );
    assert_eq!(song_lookups(&rig), 2, "26 songs, 20 at most in one lookup");
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 26);
    // The same queue again asks for nothing new.
    let out = rig.send(queue_art(7, &ids));
    told(&out, &mut known);
    art_idle(&mut rig);
    assert_eq!(song_lookups(&rig), 2);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 26);
    // A row past them is on screen: looked up and downloaded, and released when it is gone.
    let token = known[&30].token.clone();
    let demand = |sequence, add: bool, revision| {
        let want = ArtWant {
            token: token.clone(),
            revision,
            visibility: ArtVisibility::Visible,
        };
        WorkerMsg::Requests(vec![AppleRequest::ArtDemand(AppleArtDemand {
            generation: 7,
            subscription: 5,
            sequence,
            add: if add { vec![want] } else { Vec::new() },
            remove: if add { Vec::new() } else { vec![token.clone()] },
        })])
    };
    rig.send(demand(1, true, known[&30].revision));
    told_until(&mut rig, &mut known, |known| ready(&known[&30]));
    assert_eq!(song_lookups(&rig), 3);
    rig.send(demand(2, false, 0));
    assert!(
        !rig.worker
            .art_registry
            .is_wanted(ArtToken::from_bytes(token.bytes()))
    );
}

#[test]
fn a_queued_song_keeps_its_cover_after_its_page_and_shares_one_download_with_its_double() {
    let mut rig = art_rig(&[]);
    known_songs(&mut rig, &["101".to_owned(), "102".to_owned()]);
    // The same song twice, under two entries. No page shows anything and no browse page is held.
    let ids = ["101", "102", "101"].map(str::to_owned);
    let mut known = HashMap::new();
    told(&rig.send(queue_art(1, &ids)), &mut known);
    told_until(&mut rig, &mut known, |known| known.values().all(ready));
    assert_eq!(known[&1], known[&3]);
    assert_ne!(known[&1].token, known[&2].token);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
    assert_eq!(song_lookups(&rig), 0, "what is known is not looked up");
    // Skip: the next song plays, the first one is gone but for its second entry. Nothing is downloaded again.
    let out = rig.send(queue_art(1, &["102", "101"].map(str::to_owned)));
    let mut after = HashMap::new();
    told(&out, &mut after);
    assert!(after.values().all(ready), "known at once: {after:?}");
    art_idle(&mut rig);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
}

#[test]
fn a_lost_cover_comes_back_once_and_a_foreign_or_old_report_is_answered_calmly() {
    let mut rig = art_rig(&[]);
    known_songs(&mut rig, &["101".to_owned()]);
    let mut known = HashMap::new();
    told(&rig.send(queue_art(3, &["101".to_owned()])), &mut known);
    told_until(&mut rig, &mut known, |known| ready(&known[&1]));
    let first = known[&1].clone();
    let miss = |generation, art: &ArtRecord| {
        WorkerMsg::Requests(vec![AppleRequest::ArtMiss(AppleArtMiss {
            generation,
            token: art.token.clone(),
            revision: art.revision,
            art_url: art.art_url.clone().unwrap_or_default(),
        })])
    };
    rig.worker.art.store.clear_thumbs();
    rig.send(miss(3, &first));
    told_until(&mut rig, &mut known, |known| {
        ready(&known[&1]) && known[&1].art_url != first.art_url
    });
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
    // The old path again: the answer is the cover as it stands, and nothing is downloaded.
    let out = rig.send(miss(3, &first));
    assert!(
        events(&out).iter().any(|event| matches!(
            event,
            AppleEvent::ArtState { records, .. } if records[..] == [known[&1].clone()]
        )),
        "{out:?}"
    );
    // A token the worker never gave out is stale; another account's report is nobody's.
    let foreign = ArtRecord {
        token: ArtTokenText::from_bytes([9; 16]),
        ..first.clone()
    };
    let out = rig.send(miss(3, &foreign));
    assert!(
        events(&out).iter().any(|event| matches!(
            event,
            AppleEvent::ArtState { records, .. } if records[0].state == ArtStatus::Stale
        )),
        "{out:?}"
    );
    assert!(rig.send(miss(2, &first)).is_empty());
    art_idle(&mut rig);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
}

#[test]
fn nothing_is_told_about_covers_after_a_sign_out_and_the_queue_waits_for_the_next_storefront() {
    let mut rig = art_rig(&[]);
    known_songs(&mut rig, &["101".to_owned()]);
    rig.fetcher.delay.store(100, Ordering::SeqCst);
    rig.send(queue_art(1, &["101".to_owned()]));
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    let mut late = art_idle(&mut rig);
    late.extend(rig.drain(Duration::from_millis(150)));
    let about_covers = |out: &[WorkerOut]| {
        events(out).iter().any(|event| {
            matches!(
                event,
                AppleEvent::QueueArt { .. } | AppleEvent::ArtState { .. }
            )
        })
    };
    assert!(!about_covers(&late), "{late:?}");
    assert!(rig.worker.art.store.is_empty());
    // A queue that comes before the storefront is known is bound as soon as it is.
    let out = rig.send(queue_art(2, &["101".to_owned()]));
    assert!(!about_covers(&out), "{out:?}");
    rig.worker.storefront = Some(StorefrontId::new(FAKE_STOREFRONT).unwrap());
    let out = rig.drain(Duration::from_millis(30));
    assert!(
        events(&out).iter().any(
            |event| matches!(event, AppleEvent::QueueArt { account: 2, items } if items.len() == 1)
        ),
        "{out:?}"
    );
}

#[test]
fn a_new_page_releases_what_the_old_one_asked_for_and_starts_its_own_count() {
    let mut rig = art_rig(&[]);
    let ids = numbered("p", 28);
    known_songs(&mut rig, &ids);
    let mut known = HashMap::new();
    told(&rig.send(queue_art(1, &ids)), &mut known);
    let ask = |subscription, entry: u64| {
        WorkerMsg::Requests(vec![AppleRequest::ArtDemand(AppleArtDemand {
            generation: 1,
            subscription,
            sequence: 1,
            add: vec![ArtWant {
                token: known[&entry].token.clone(),
                revision: known[&entry].revision,
                visibility: ArtVisibility::Visible,
            }],
            remove: Vec::new(),
        })])
    };
    let wanted = |rig: &Rig, entry: u64| {
        let token = ArtToken::from_bytes(known[&entry].token.bytes());
        rig.worker.art_registry.is_wanted(token)
    };
    rig.send(ask(1, 27));
    assert!(wanted(&rig, 27));
    rig.send(ask(1, 28));
    assert!(!wanted(&rig, 28), "the same count again is an old batch");
    rig.send(ask(2, 28));
    assert!(wanted(&rig, 28) && !wanted(&rig, 27));
}

#[test]
fn a_cover_lookup_is_asked_once_and_a_song_apple_does_not_have_is_absent() {
    let mut rig = art_rig(&["known"]);
    rig.link.0.lock().unwrap().lookup_art = Art::Own;
    let ids = ["known", "gone"].map(str::to_owned);
    let mut known = HashMap::new();
    told(&rig.send(queue_art(1, &ids)), &mut known);
    told_until(&mut rig, &mut known, |known| {
        ready(&known[&1]) && known[&2].state == ArtStatus::Absent
    });
    let before = song_lookups(&rig);
    rig.drain(Duration::from_millis(80));
    assert_eq!(
        song_lookups(&rig),
        before,
        "an answer is not asked for twice"
    );
}

/// Lets the worker's clock run ahead, so a test does not wait for its rests.
fn skip(rig: &mut Rig, seconds: u64) {
    rig.worker.clock -= Duration::from_secs(seconds);
}

/// Polls until cover lookups were sent `count` times and the last one was answered. Fails after `PATIENCE`.
fn cover_lookups_answered(rig: &mut Rig, count: usize) {
    let end = Instant::now() + PATIENCE;
    while song_lookups(rig) < count || rig.worker.art_lookup.is_some() {
        assert!(
            Instant::now() < end,
            "{} of {count} cover lookups",
            song_lookups(rig)
        );
        rig.drain(Duration::from_millis(5));
    }
    assert_eq!(song_lookups(rig), count);
}

/// A queued song whose cover lookups fail, after the first one did.
fn failing_cover_lookup(known: &mut HashMap<u64, ArtRecord>) -> Rig {
    let mut rig = art_rig(&["song"]);
    {
        let mut answers = rig.link.0.lock().unwrap();
        answers.lookup_art = Art::Own;
        answers.lookup_status = Some(500);
    }
    told(&rig.send(queue_art(1, &["song".to_owned()])), known);
    cover_lookups_answered(&mut rig, 1);
    rig
}

#[test]
fn a_failed_cover_lookup_is_tried_after_2_and_4_seconds_and_then_rests_for_30() {
    let mut rig = failing_cover_lookup(&mut HashMap::new());
    for (early, rest, count) in [(1, 1, 2), (3, 1, 3)] {
        skip(&mut rig, early);
        rig.drain(Duration::from_millis(30));
        assert_eq!(song_lookups(&rig), count - 1, "asked before its wait ended");
        skip(&mut rig, rest);
        cover_lookups_answered(&mut rig, count);
    }
    skip(&mut rig, 25);
    rig.drain(Duration::from_millis(30));
    assert_eq!(song_lookups(&rig), 3, "asked during its rest");
}

#[test]
fn a_failed_cover_lookup_is_tried_every_30_seconds_until_it_answers_without_a_queue_change() {
    let mut known = HashMap::new();
    let mut rig = failing_cover_lookup(&mut known);
    for (wait, count) in [(2, 2), (4, 3), (30, 4)] {
        skip(&mut rig, wait);
        cover_lookups_answered(&mut rig, count);
    }
    // Still failing after the first rest: one lookup for each rest, not a new quick round.
    skip(&mut rig, 25);
    rig.drain(Duration::from_millis(30));
    assert_eq!(song_lookups(&rig), 4, "asked during its second rest");
    rig.link.0.lock().unwrap().lookup_status = None;
    skip(&mut rig, 5);
    told_until(&mut rig, &mut known, |known| ready(&known[&1]));
    assert_eq!(song_lookups(&rig), 5);
    skip(&mut rig, 60);
    rig.drain(Duration::from_millis(30));
    assert_eq!(song_lookups(&rig), 5, "an answer ends the retries");
}

#[test]
fn a_cover_lookup_waits_while_only_two_catalog_slots_are_free() {
    let mut rig = art_rig(&["song"]);
    {
        let mut answers = rig.link.0.lock().unwrap();
        answers.search_artists = true;
        answers.hold_search = true;
        answers.hold_refs = true;
    }
    rig.send(search(7));
    rig.send(search(8));
    assert_eq!(rig.worker.catalog.in_flight(), MAX_IN_FLIGHT - 2);
    rig.send(queue_art(1, &["song".to_owned()]));
    rig.drain(Duration::from_millis(60));
    assert!(
        rig.worker.art_lookup.is_none(),
        "it took a slot kept free for what the user waits for"
    );
    // One search is answered: a third slot is free, and the lookup starts.
    {
        let mut answers = rig.link.0.lock().unwrap();
        let first = answers.held.remove(0);
        answers.inbox.push_back(first);
    }
    let end = Instant::now() + PATIENCE;
    while rig.worker.art_lookup.is_none() {
        assert!(Instant::now() < end, "never looked up");
        rig.drain(Duration::from_millis(5));
    }
    assert_eq!(rig.worker.catalog.in_flight(), 2);
}

#[test]
fn a_row_far_down_whose_record_was_pushed_out_gets_a_new_token_when_it_is_asked_for() {
    let mut rig = art_rig(&[]);
    let ids = numbered("r", 30);
    known_songs(&mut rig, &ids);
    let mut known = HashMap::new();
    told(&rig.send(queue_art(1, &ids)), &mut known);
    let old = known[&30].clone();
    rig.worker.register_songs(&songs_with_art(
        &numbered("c", MAX_COLD_RECORDS + 10),
        Art::Own,
    ));
    let out = rig.send(WorkerMsg::Requests(vec![AppleRequest::ArtDemand(
        AppleArtDemand {
            generation: 1,
            subscription: 1,
            sequence: 1,
            add: vec![ArtWant {
                token: old.token.clone(),
                revision: old.revision,
                visibility: ArtVisibility::Visible,
            }],
            remove: Vec::new(),
        },
    )]));
    told(&out, &mut known);
    assert_ne!(known[&30].token, old.token);
    assert_eq!(known[&30].state, ArtStatus::Registered, "{:?}", known[&30]);
}

/// A queue from the last run: nothing has named its songs yet, so their pictures are asked for anyway.
#[test]
fn the_lookup_for_the_covers_of_a_queue_also_names_the_artists() {
    let ids = numbered("q", 40);
    let playable: Vec<&'static str> = ids
        .iter()
        .map(|id| &*Box::leak(id.clone().into_boxed_str()))
        .collect();
    let mut rig = art_rig(&playable);
    rig.link.0.lock().unwrap().lookup_art = Art::Own;
    rig.link.0.lock().unwrap().duo_artists = true;
    let mut known = HashMap::new();
    let out = rig.send(queue_art(7, &ids));
    assert!(pairs(&out).is_empty());
    told(&out, &mut known);
    told_until(&mut rig, &mut known, |known| {
        (1..=26).all(|entry| ready(&known[&entry]))
    });
    art_idle(&mut rig);
    let lookups = |rig: &Rig| rig.link.0.lock().unwrap().refs_sent.len();
    assert_eq!(lookups(&rig), 2);
    for at in 0..10 {
        let entry = |n: usize| Some(slot(n as u64 + 1, &ids[n]));
        rig.send(load(entry(at), [entry(at + 1), entry(at + 2)]));
        let out = rig.send(now_playing(&ids[at], None));
        assert!(
            (pairs(&out).iter())
                .any(|(song, artist)| *song == ids[at] && *artist == format!("a{}", ids[at])),
            "the song that plays links to its artist at once: {:?}",
            pairs(&out)
        );
        rig.drain(Duration::from_millis(30));
    }
    assert_eq!(lookups(&rig), 2, "none of the ten had to be asked about");
    // Two for the covers, and one for each song that comes next, to see whether it plays. It was 23.
    let all = song_lookups(&rig);
    assert!(all <= 14, "{all} lookups");
}

#[test]
fn covers_are_asked_for_without_the_artists_after_a_failure() {
    let ids = numbered("q", 3);
    let mut rig = art_rig(&["q0", "q1", "q2"]);
    rig.link.0.lock().unwrap().lookup_art = Art::Own;
    rig.link.0.lock().unwrap().refs_status = Some(500);
    let mut known = HashMap::new();
    told(&rig.send(queue_art(7, &ids)), &mut known);
    cover_lookups_answered(&mut rig, 1);
    // The wait after a failure. Polling hardly moves the worker's clock on a slow computer.
    skip(&mut rig, 2);
    told_until(&mut rig, &mut known, |known| known.values().all(ready));
    assert_eq!(rig.link.0.lock().unwrap().refs_sent.len(), 1);
    assert_eq!(song_lookups(&rig), 2);
}
