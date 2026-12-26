use super::*;

fn new_rig_with_timeout(playable: &[&'static str], timeout: Duration) -> Rig {
    new_rig_with_config(playable, 4, timeout)
}

#[test]
fn duplicate_pending_reads_coalesce_and_the_wait_queue_is_bounded() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);

    // Two identical pending reads share one upstream read and both get their own correlated answer.
    rig.hold_browse();
    rig.send(browse_msg(40, req(AppleBrowseView::LibrarySongs)));
    rig.send(browse_msg(41, req(AppleBrowseView::LibrarySongs)));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.browse_sent().len(), 1);
    rig.release_all_browse();
    let out = rig.until(|seen| {
        let seen_pages = pages(seen);
        seen_pages.iter().any(|page| page.0 == 40) && seen_pages.iter().any(|page| page.0 == 41)
    });
    let first = page_for(&out, 40).expect("first waiter answered");
    let second = page_for(&out, 41).expect("second waiter answered");
    assert_eq!(first.2, second.2);
    assert_eq!(first.4.len(), second.4.len());
    assert_eq!(rig.browse_sent().len(), 1);

    // Seed nine distinct opaque shelf references for this generation so every read below has its own collection key.
    for n in 0..9 {
        rig.worker.browse.detail_refs.insert(
            format!("q{n}"),
            DetailRefRecord {
                target: DetailTarget::RecommendationGroup(format!("rec.q{n}")),
                generation,
                owner: BrowseCollectionKey::Recommendations,
                owner_scope: 0,
            },
        );
    }
    let shelf_request = |n: usize| AppleBrowseRequest {
        view: AppleBrowseView::Recommendations,
        detail: Some(detail_ref(
            ResourceNamespace::Catalog,
            ResourceKind::Shelf,
            &format!("q{n}"),
        )),
        cursor: None,
        refresh: false,
        query: None,
    };

    // Nine distinct reads while every reply is held: two run, six wait, the ninth is refused Busy. Earlier reads end first,
    // so both slots are free.
    rig.until_rig(|rig| rig.worker.catalog.in_flight() == 0);
    rig.hold_browse();
    let sent_before = rig.browse_sent().len();
    let queued: Vec<(u32, AppleBrowseRequest)> =
        (0..8).map(|n| (50 + n as u32, shelf_request(n))).collect();
    for (id, request) in queued.clone() {
        rig.send(browse_msg(id, request));
    }
    rig.until_rig(|rig| rig.browse_sent().len() >= sent_before + 2);
    rig.drain(Duration::from_millis(50));
    assert_eq!(
        rig.browse_sent().len(),
        sent_before + 2,
        "two background slots only"
    );
    let out = rig.send(browse_msg(58, shelf_request(8)));
    let refused = failure_for(&out, 58).expect("wait queue bound");
    assert_eq!(refused.1, generation);
    assert_eq!(refused.4, AppleBrowseFailure::Busy);
    assert_eq!(rig.browse_sent().len(), sent_before + 2);

    // Releasing the held replies lets the queued reads run two at a time; every accepted id is answered once.
    // Evictions that retire an idle or in-flight job answer its waiter as Stale; nothing is left unanswered.
    rig.release_all_browse();
    let out = rig.until(|seen| {
        queued.iter().all(|(id, _)| {
            pages(seen).iter().any(|page| page.0 == *id)
                || failures(seen).iter().any(|failure| failure.0 == *id)
        })
    });
    for (id, _) in &queued {
        let pages_for_id = pages(&out).iter().filter(|page| page.0 == *id).count();
        let failures_for_id = failures(&out)
            .iter()
            .filter(|failure| failure.0 == *id)
            .count();
        assert_eq!(
            pages_for_id + failures_for_id,
            1,
            "{id}: answered exactly once"
        );
    }
    assert_eq!(
        pages(&out).len(),
        queued.len(),
        "with nine keys all eight accepted reads page"
    );
    assert_eq!(rig.browse_sent().len(), sent_before + 8);
    assert!(rig.worker.browse.jobs.is_empty());
}

#[test]
fn background_reads_stop_at_two_slots_and_a_playback_lookup_keeps_priority() {
    let mut rig = new_rig(&["901"]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.hold_browse();
    rig.send(browse_msg(60, req(AppleBrowseView::Recent)));
    rig.send(browse_msg(61, req(AppleBrowseView::LibrarySongs)));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.browse_sent().len(), 2);
    // Third read waits for a slot.
    rig.send(browse_msg(62, req(AppleBrowseView::LibraryPlaylists)));
    rig.drain(Duration::from_millis(30));
    assert_eq!(rig.browse_sent().len(), 2);

    // A playback lookup goes out at once on the reserved slot and its answer is handled while browse replies are held.
    rig.send(load(None, [Some(slot(1, "901")), None]));
    let out = rig.until(|seen| {
        events(seen).iter().any(|event| {
            matches!(event, AppleEvent::Tracks(tracks) if tracks.iter().any(|track| matches!(&track.identity, TrackIdentity::Catalog(id) if id.as_str() == "901")))
        })
    });
    assert!(
        rig.sent().iter().any(|path| path == "/v1/catalog/us/songs"),
        "{:?}",
        rig.sent()
    );
    assert!(
        events(&out)
            .iter()
            .any(|event| matches!(event, AppleEvent::Tracks(_))),
        "lookup answered"
    );
    assert_eq!(
        rig.browse_sent().len(),
        2,
        "browse still capped at two while lookup ran"
    );

    // Releasing a browse reply frees a slot for the queued third read.
    rig.release_all_browse();
    let out = rig.until(|seen| {
        let seen_pages = pages(seen);
        [60, 61, 62]
            .iter()
            .all(|id| seen_pages.iter().any(|page| page.0 == *id))
    });
    assert_eq!(pages(&out).len(), 3);
    assert_eq!(
        rig.browse_sent()
            .iter()
            .filter(|(kind, ..)| kind != "libraryPlaylistTracks")
            .count(),
        3,
        "three page reads plus at most a background playlist count"
    );
}

#[test]
fn cooldowns_and_bounded_retries_map_to_closed_codes() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);

    // 429 twice then success: three attempts, one page.
    rig.script_browse([
        BrowseReply::Status(429),
        BrowseReply::Status(429),
        BrowseReply::Ok,
    ]);
    rig.send(browse_msg(70, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 70));
    assert_eq!(
        page_for(&out, 70).expect("third attempt succeeds").4.len(),
        2
    );
    assert_eq!(rig.browse_sent().len(), 3);

    // Transient 500s are retried at most twice, then map to Offline.
    rig.script_browse([
        BrowseReply::Status(500),
        BrowseReply::Status(500),
        BrowseReply::Status(500),
    ]);
    rig.send(browse_msg(
        71,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 71));
    assert_eq!(
        failure_for(&out, 71).expect("offline").4,
        AppleBrowseFailure::Busy
    );
    assert_eq!(rig.browse_sent().len(), 6);
    // 429 three times maps to Busy.
    rig.script_browse([
        BrowseReply::Status(429),
        BrowseReply::Status(429),
        BrowseReply::Status(429),
    ]);
    rig.send(browse_msg(
        72,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 72));
    assert_eq!(
        failure_for(&out, 72).expect("busy").4,
        AppleBrowseFailure::Busy
    );
    assert_eq!(rig.browse_sent().len(), 9);
    // Malformed reply: not retried, Malformed.
    rig.script_browse([BrowseReply::Malformed]);
    rig.send(browse_msg(
        73,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 73));
    assert_eq!(
        failure_for(&out, 73).expect("malformed").4,
        AppleBrowseFailure::Malformed
    );
    assert_eq!(rig.browse_sent().len(), 10);
    // One 403 is asked again. A second one maps to Forbidden, and does not sign the account out.
    rig.script_browse([
        BrowseReply::Status(403),
        BrowseReply::Status(403),
        BrowseReply::Ok,
    ]);
    rig.send(browse_msg(
        74,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 74));
    assert_eq!(
        failure_for(&out, 74).expect("forbidden").4,
        AppleBrowseFailure::Forbidden
    );
    assert!(states(&out).is_empty(), "403 alone never proves sign-out");
    assert_eq!(rig.browse_sent().len(), 12);
    // A second 401 maps to Expired without clearing enablement; authoritative events drive account state.
    rig.script_browse([
        BrowseReply::Status(401),
        BrowseReply::Status(401),
        BrowseReply::Ok,
    ]);
    rig.send(browse_msg(
        75,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 75));
    assert_eq!(
        failure_for(&out, 75).expect("expired").4,
        AppleBrowseFailure::Expired
    );
    assert!(rig.worker.browse.connected);
    assert_eq!(rig.browse_sent().len(), 14);
    // Timeout is retried too; after the attempts it maps to Timeout. Scripted as a send-time status here is
    // covered by the dedicated timeout test; this Ok read proves the collection still works after the failures.
    rig.send(browse_msg(
        76,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 76));
    let cursor = page_for(&out, 76)
        .expect("read works after failures")
        .5
        .expect("cursor");
    assert_eq!(rig.browse_sent().len(), 15);

    // Load-more cooldown: refused Busy without consuming the cursor; the same handle works after the window.
    let cooldown = Duration::from_secs(60);
    rig.worker.browse.policy.load_more_cooldown = cooldown;
    let out = rig.browse(
        77,
        AppleBrowseRequest {
            cursor: Some(cursor.clone()),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&out, 77).expect("load-more cooldown").4,
        AppleBrowseFailure::Busy
    );
    assert_eq!(rig.browse_sent().len(), 15);
    // A short window from here on: a longer one than the policy asks for would refuse this too.
    let (short, after) = (Duration::from_millis(80), Duration::from_millis(95));
    rig.worker.browse.policy.load_more_cooldown = short;
    rig.worker.clock -= after;
    rig.send(browse_msg(
        78,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 78));
    assert_eq!(
        page_for(&out, 78).expect("same cursor works later").4.len(),
        1
    );

    // Refresh cooldown: a second refresh inside the window is Busy, and nothing is sent or retired.
    rig.worker.browse.policy.refresh_cooldown = short;
    rig.worker.clock -= after;
    rig.send(browse_msg(
        79,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 79));
    let scope = page_for(&out, 79).expect("refresh").2;
    rig.worker.browse.policy.refresh_cooldown = cooldown;
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(
        80,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&out, 80).expect("refresh cooldown").4,
        AppleBrowseFailure::Busy
    );
    assert_eq!(rig.browse_sent().len(), sent_before);
    assert!(retired(&out).is_empty());
    assert!(
        rig.worker
            .browse
            .collections
            .values()
            .any(|collection| { collection.pages.iter().any(|page| page.scope == scope) })
    );
}

#[test]
fn a_timed_out_read_retries_once_and_a_late_reply_is_retired() {
    let mut rig = new_rig_with_timeout(&[], Duration::from_secs(1));
    quick_browse(&mut rig);
    rig.worker.browse.policy.retry_base = Duration::from_millis(2);
    sign_in_browse(&mut rig);
    rig.hold_browse();
    rig.send(browse_msg(85, req(AppleBrowseView::Recent)));
    // The first attempt times out and queues a bounded retry. The retry has the same limit, so release as soon as it is
    // sent: a fixed wait here would eat into its time and let it time out on a slow machine.
    let link = rig.link.clone();
    let waiting = rig.until(|_| link.0.lock().unwrap().browse_sent.len() >= 2);
    assert_eq!(
        rig.browse_sent().len(),
        2,
        "one retry was sent after the timeout"
    );
    assert!(pages(&waiting).is_empty());
    // Releasing both held replies delivers the late answer for the timed-out request and the answer for the retry.
    rig.release_all_browse();
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 85));
    let answered = pages(&out);
    assert_eq!(
        answered.len(),
        1,
        "the late reply is retired, no duplicate page: {out:?}"
    );
    // The late reply was queued before the retry's, so the catalog has dealt with it by now.
    assert!(
        rig.unclaimed.lock().unwrap().is_empty(),
        "the catalog handed the late reply on"
    );
    let page = &answered[0];
    assert_eq!(page.1, 1);
    assert_eq!(rig.browse_sent().len(), 2);
    // The collection was only committed once.
    let collection = rig
        .worker
        .browse
        .collections
        .iter()
        .find(|(key, _)| matches!(key, BrowseCollectionKey::Recent))
        .map(|(_, collection)| collection)
        .expect("recent collection");
    assert_eq!(collection.pages.len(), 1);
    assert_eq!(collection.revision, 1);
}

#[test]
fn coalesced_playlist_requests_echo_each_waiters_own_detail_handle() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    let card_ref = |items: &[AppleBrowseItem], title: &str| -> ResourceRef {
        items
            .iter()
            .find_map(|item| match item {
                AppleBrowseItem::Card(card) if card.title == title => Some(card.reference.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("card {title}"))
    };

    // Two live pages of the same collection show the same playlists with the same references. An album also gets one of
    // its own from a song's menu, so one target can still have two; the test gives each playlist a second one.
    let out = rig.browse(760, req(AppleBrowseView::LibraryPlaylists));
    let first_page = page_for(&out, 760).expect("first playlists page");
    let cursor = first_page.5.clone().expect("second playlists page cursor");
    let road_first = card_ref(&first_page.4, "Road trip");
    let focus_first = card_ref(&first_page.4, "Focus");
    let out = rig.browse(
        761,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::LibraryPlaylists)
        },
    );
    let second_page = page_for(&out, 761).expect("second playlists page");
    assert_eq!(card_ref(&second_page.4, "Road trip"), road_first);
    assert_eq!(card_ref(&second_page.4, "Focus"), focus_first);
    let mut second_ref = |first: &ResourceRef, handle: &str| -> ResourceRef {
        let refs = &mut rig.worker.browse.detail_refs;
        let record = refs[&first.id].clone();
        let second = record.target.reference(handle);
        refs.insert(handle.to_owned(), record);
        second
    };
    let road_second = second_ref(&road_first, "dsecond1");
    let focus_second = second_ref(&focus_first, "dsecond2");
    for (first, second) in [(&road_first, &road_second), (&focus_first, &focus_second)] {
        assert_ne!(first.id, second.id);
        assert_eq!(
            (&first.provider, &first.namespace, &first.kind),
            (&second.provider, &second.namespace, &second.kind)
        );
    }
    assert_eq!(
        rig.worker
            .browse
            .collections
            .get(&BrowseCollectionKey::LibraryPlaylists)
            .map(|collection| collection.pages.len()),
        Some(2)
    );

    // Two handles for the same playlist coalesce into one read; each waiter's page echoes its own original handle.
    let sent_before = rig.browse_sent().len();
    rig.hold_browse();
    rig.send(browse_msg(
        762,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(road_first.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    rig.send(browse_msg(
        763,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(road_second.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.worker.browse.jobs.len(), 1);
    assert_eq!(rig.worker.browse.jobs[0].waiters.len(), 2);
    assert_eq!(
        rig.browse_sent().len(),
        sent_before + 1,
        "two handles for one resolved playlist target share one upstream read"
    );
    rig.release_all_browse();
    let out = rig.until(|seen| page_for(seen, 762).is_some() && page_for(seen, 763).is_some());
    let road_reply_first = page_for(&out, 762).expect("first waiter page");
    let road_reply_second = page_for(&out, 763).expect("second waiter page");
    assert_eq!(
        road_reply_first.3.detail.as_ref(),
        Some(&road_first),
        "first waiter gets its own handle"
    );
    assert_eq!(
        road_reply_second.3.detail.as_ref(),
        Some(&road_second),
        "second waiter gets its own handle, not the first waiter's"
    );
    assert_ne!(road_reply_first.3.detail, road_reply_second.3.detail);
    assert_eq!(road_reply_first.1, generation);
    assert_eq!(road_reply_second.1, generation);
    assert_eq!(road_reply_first.4.len(), 3);
    assert_eq!(road_reply_second.4.len(), 3);

    // A terminal failure of the coalesced read echoes each waiter's own handle too.
    rig.script_browse([
        BrowseReply::Status(500),
        BrowseReply::Status(500),
        BrowseReply::Status(500),
    ]);
    let sent_before = rig.browse_sent().len();
    rig.hold_browse();
    rig.send(browse_msg(
        764,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(focus_first.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    rig.send(browse_msg(
        765,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(focus_second.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.worker.browse.jobs.len(), 1);
    assert_eq!(rig.worker.browse.jobs[0].waiters.len(), 2);
    rig.release_all_browse();
    let out =
        rig.until(|seen| failure_for(seen, 764).is_some() && failure_for(seen, 765).is_some());
    let focus_reply_first = failure_for(&out, 764).expect("first waiter failure");
    let focus_reply_second = failure_for(&out, 765).expect("second waiter failure");
    assert_eq!(focus_reply_first.4, AppleBrowseFailure::Busy);
    assert_eq!(focus_reply_second.4, AppleBrowseFailure::Busy);
    assert_eq!(
        focus_reply_first.3.as_ref(),
        Some(&focus_first),
        "first failing waiter keeps its own handle"
    );
    assert_eq!(
        focus_reply_second.3.as_ref(),
        Some(&focus_second),
        "second failing waiter keeps its own handle"
    );
    assert_ne!(focus_reply_first.3, focus_reply_second.3);
    assert_eq!(focus_reply_first.1, generation);
    assert_eq!(focus_reply_second.1, generation);
    assert_eq!(
        rig.browse_sent().len(),
        sent_before + 3,
        "both failing waiters share the same retried read"
    );
    assert!(rig.worker.browse.jobs.is_empty());
    assert!(rig.worker.browse.active_ids.is_empty());
}

#[test]
fn coalesced_reads_bound_waiters_and_jobs_with_correlated_busy() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);

    // A single in-flight read may coalesce at most MAX_BROWSE_WAITERS inbound ids in total.
    rig.hold_browse();
    let first_id = 800;
    rig.send(browse_msg(first_id, req(AppleBrowseView::LibrarySongs)));
    rig.drain(Duration::from_millis(40));
    for id in first_id + 1..first_id + MAX_BROWSE_WAITERS as u32 {
        rig.send(browse_msg(id, req(AppleBrowseView::LibrarySongs)));
    }
    rig.drain(Duration::from_millis(40));
    assert_eq!(
        rig.browse_sent().len(),
        1,
        "one upstream read for the coalesced ids"
    );
    let waiters_before = rig.worker.browse.jobs[0].waiters.len();
    assert_eq!(waiters_before, MAX_BROWSE_WAITERS);

    let overflow_id = first_id + MAX_BROWSE_WAITERS as u32;
    let out = rig.send(browse_msg(overflow_id, req(AppleBrowseView::LibrarySongs)));
    let failure = failure_for(&out, overflow_id).expect("correlated Busy past the waiter bound");
    assert_eq!(failure.0, overflow_id);
    assert_eq!(failure.1, generation);
    assert_eq!(failure.2, AppleBrowseView::LibrarySongs);
    assert_eq!(failure.4, AppleBrowseFailure::Busy);
    assert_eq!(rig.worker.browse.jobs[0].waiters.len(), MAX_BROWSE_WAITERS);
    assert!(!rig.worker.browse.active_ids.contains(&overflow_id));
    assert_eq!(rig.browse_sent().len(), 1);

    rig.release_all_browse();
    let out = rig.until(|seen| pages(seen).len() >= MAX_BROWSE_WAITERS);
    assert_eq!(pages(&out).len(), MAX_BROWSE_WAITERS);
    for id in first_id..first_id + MAX_BROWSE_WAITERS as u32 {
        assert!(page_for(&out, id).is_some(), "waiter {id} answered once");
    }
    assert!(rig.worker.browse.jobs.is_empty());
    assert!(rig.worker.browse.active_ids.is_empty());

    // A full job table also refuses a matching coalescing request with Busy instead of adding a waiter.
    for n in 0..MAX_BROWSE_JOBS {
        rig.worker.browse.detail_refs.insert(
            format!("q{n}"),
            DetailRefRecord {
                target: DetailTarget::RecommendationGroup(format!("rec.q{n}")),
                generation,
                owner: BrowseCollectionKey::Recommendations,
                owner_scope: 0,
            },
        );
    }
    let shelf = |n: usize| AppleBrowseRequest {
        view: AppleBrowseView::Recommendations,
        detail: Some(detail_ref(
            ResourceNamespace::Catalog,
            ResourceKind::Shelf,
            &format!("q{n}"),
        )),
        cursor: None,
        refresh: false,
        query: None,
    };
    rig.hold_browse();
    for n in 0..MAX_BROWSE_JOBS {
        rig.send(browse_msg(820 + n as u32, shelf(n)));
    }
    rig.drain(Duration::from_millis(50));
    assert_eq!(rig.worker.browse.jobs.len(), MAX_BROWSE_JOBS);
    let waiters_before: Vec<usize> = rig
        .worker
        .browse
        .jobs
        .iter()
        .map(|job| job.waiters.len())
        .collect();
    let out = rig.send(browse_msg(830, shelf(0)));
    let failure = failure_for(&out, 830).expect("correlated Busy at the job bound");
    assert_eq!(failure.0, 830);
    assert_eq!(failure.1, generation);
    assert_eq!(failure.4, AppleBrowseFailure::Busy);
    assert_eq!(rig.worker.browse.jobs.len(), MAX_BROWSE_JOBS);
    assert_eq!(
        rig.worker
            .browse
            .jobs
            .iter()
            .map(|job| job.waiters.len())
            .collect::<Vec<_>>(),
        waiters_before,
        "no waiter joined a full job table"
    );
    assert!(!rig.worker.browse.active_ids.contains(&830));

    rig.release_all_browse();
    rig.settle_browse_work();
    assert!(rig.worker.browse.jobs.is_empty());
    assert!(rig.worker.browse.active_ids.is_empty());
}

#[test]
fn the_worker_looks_at_its_timers_less_often_once_nothing_is_said_for_a_while() {
    let mut rig = new_rig(&[]);
    assert_eq!(rig.worker.rest(), POLL);
    let before = Instant::now().checked_sub(AWAKE);
    rig.worker.last_message = before.expect("the PC has run for longer");
    assert_eq!(rig.worker.rest(), QUIET_POLL);
    rig.send(auth(AuthState::SignedIn));
    assert_eq!(rig.worker.rest(), POLL);
}
