use super::*;

fn state(rig: &Rig, token: ArtToken) -> ArtState {
    rig.worker
        .art_registry
        .binding(token, rig.worker.now())
        .state
}

/// Every track has a known image that nobody downloaded.
fn assert_known_without_download(rig: &Rig, tracks: &[TrackMeta]) {
    assert!(!tracks.is_empty());
    for (track, binding) in tracks.iter().zip(rig.worker.bindings_for_tracks(tracks)) {
        let state = binding.map(|binding| binding.state);
        assert_eq!(state, Some(ArtState::Registered), "{:?}", track.identity);
    }
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0);
}

#[test]
fn every_song_of_a_mix_keeps_its_artwork_identity() {
    let mut rig = art_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_similar = vec!["71".into()];
        a.artist_art = Art::Own;
    }
    rig.send(mix_request(9, "5765"));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::MixReady { .. }))
    });
    let tracks = events(&out)
        .into_iter()
        .find_map(|event| match event {
            AppleEvent::MixReady { tracks, .. } => Some(tracks.clone()),
            _ => None,
        })
        .unwrap();
    assert_known_without_download(&rig, &tracks);
}

#[test]
fn every_song_of_an_artist_discography_keeps_its_artwork_identity() {
    let mut rig = art_rig(&[]);
    start_artist_play_for_test(&mut rig);
    let mut job = rig.worker.artist_play.take().unwrap();
    let tracks = ["5", "6"]
        .map(|id| {
            let mut song = artist_play_test_song(id, id, &format!("USABC250000{id}"), "51");
            song.artwork = template(id, Art::Own).and_then(|url| ArtworkTemplate::parse(&url));
            BrowseTrack::Catalog(song)
        })
        .to_vec();
    let page = TrackPage {
        tracks,
        next_offset: None,
        total: None,
        malformed: 0,
        unsupported: 0,
        unplayable: 0,
    };
    let mut out = Vec::new();
    rig.worker
        .settle_artist_play(&mut job, Ok(ArtistPlayPage::Tracks(page)), &mut out);
    let [WorkerOut::Event(AppleEvent::ArtistPlay { tracks, .. })] = &out[..] else {
        panic!("{out:?}");
    };
    assert_eq!(tracks.len(), 2);
    assert_known_without_download(&rig, tracks);
}

#[test]
fn a_playback_lookup_keeps_the_artwork_of_the_songs_it_confirms() {
    let mut rig = art_rig(&["101", "102"]);
    rig.link.0.lock().unwrap().lookup_art = Art::Own;
    rig.send(load(Some(slot(1, "101")), [Some(slot(2, "102")), None]));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::Tracks(_)))
    });
    let tracks: Vec<TrackMeta> = events(&out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::Tracks(tracks) => Some(tracks.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_known_without_download(&rig, &tracks);
}

#[test]
fn shelf_items_are_registered_and_load_when_they_are_demanded() {
    let mut rig = art_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    {
        let mut link = rig.link.0.lock().unwrap();
        link.browse_art = Art::Own;
        link.browse_shelves = 1;
    }
    rig.browse(130, req(AppleBrowseView::Recommendations));
    art_idle(&mut rig);
    let bindings: Vec<ArtBinding> = (0..10)
        .map(|n| {
            let item = rig.worker.art_item(
                ArtNamespace::Catalog,
                ArtResource::Playlist,
                &format!("pl.0.{n}"),
                ArtRole::Cover,
            );
            let token = rig.worker.art_registry.token_of(&item);
            let token = token.unwrap_or_else(|| panic!("shelf item {n} is not registered"));
            rig.worker.art_registry.binding(token, rig.worker.now())
        })
        .collect();
    for (n, binding) in bindings.iter().enumerate() {
        assert_eq!(binding.state, ArtState::Registered, "item {n}");
    }
    demand(&mut rig, 1, &bindings[6..], ArtPriority::Visible);
    art_idle(&mut rig);
    for binding in &bindings[6..] {
        assert_eq!(state(&rig, binding.token), ArtState::Ready);
    }
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 4);
}

#[test]
fn an_answer_without_artwork_keeps_the_known_image_and_another_image_is_a_new_revision() {
    let mut rig = art_rig(&[]);
    let ids = ["101".to_owned()];
    let first = known_songs(&mut rig, &ids).remove(0);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&first),
        ArtPriority::Visible,
    );
    art_idle(&mut rig);
    rig.worker.register_songs(&songs_with_art(&ids, Art::None));
    let kept = rig.worker.bindings_for_tracks(&[track("101")]).remove(0);
    let kept = kept.expect("still registered");
    assert_eq!((kept.token, kept.revision), (first.token, first.revision));
    assert_eq!(kept.state, ArtState::Ready);
    assert_eq!(rig.worker.art_registry.counters().sparse_kept, 1);
    // The player names another rendition of some image: the catalog's own template stays.
    let playing = ArtworkUrl::parse(&thumb_url("other", Art::Own)).unwrap();
    rig.worker.register_playing("101", &playing);
    // Apple names another image: the revision rises, and the demand goes over to it by itself.
    rig.worker
        .register_songs(&songs_with_art(&ids, Art::Shared));
    art_idle(&mut rig);
    let next = rig.worker.bindings_for_tracks(&[track("101")]).remove(0);
    let next = next.expect("still registered");
    assert_eq!(
        (next.token, next.revision),
        (first.token, first.revision + 1)
    );
    assert_eq!(next.state, ArtState::Ready);
    assert_ne!(next.path, kept.path);
    let reply = demand(&mut rig, 2, &[first], ArtPriority::Visible);
    assert_eq!(reply.stale.len(), 1, "the old revision is refused");
}

#[test]
fn more_demanded_covers_than_the_queue_holds_are_deferred_and_all_arrive() {
    let mut rig = art_rig(&[]);
    let count = MAX_BACKGROUND_ART_QUEUE + 40;
    let bindings = known_songs(&mut rig, &numbered("d", count));
    for (n, batch) in bindings.chunks(MAX_DEMAND_BATCH).enumerate() {
        let reply = demand(&mut rig, n as u64 + 1, batch, ArtPriority::Visible);
        assert!(reply.accepted && reply.stale.is_empty() && reply.refused.is_empty());
    }
    assert!(rig.worker.art_queue.len() <= MAX_BACKGROUND_ART_QUEUE);
    let deferred = bindings
        .iter()
        .filter(|binding| state(&rig, binding.token) == ArtState::Deferred)
        .count();
    assert_eq!(
        deferred,
        count - MAX_BACKGROUND_ART_QUEUE - MAX_BACKGROUND_ART_DOWNLOADS
    );
    art_idle(&mut rig);
    let ready = bindings
        .iter()
        .filter(|binding| state(&rig, binding.token) == ArtState::Ready)
        .count();
    assert_eq!(ready, count, "no demanded cover was lost");
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        count,
        "and none twice"
    );
    assert!(rig.fetcher.most.load(Ordering::SeqCst) <= MAX_BACKGROUND_ART_DOWNLOADS);
    // Every change is told, a bounded number at a time.
    let mut told = HashSet::new();
    loop {
        let updates = rig.worker.art_state_updates();
        assert!(updates.len() <= MAX_STATE_UPDATES);
        if updates.is_empty() {
            break;
        }
        for update in updates {
            assert_eq!(update.state, ArtState::Ready);
            told.insert(update.token);
        }
    }
    assert_eq!(told.len(), count);
}

#[test]
fn a_cover_that_found_no_room_and_scrolled_away_arrives_when_it_is_shown_again() {
    let mut rig = art_rig(&[]);
    let bindings = known_songs(&mut rig, &numbered("d", MAX_BACKGROUND_ART_QUEUE + 40));
    let mut sequence = 0;
    for batch in bindings.chunks(MAX_DEMAND_BATCH) {
        sequence += 1;
        demand(&mut rig, sequence, batch, ArtPriority::Visible);
    }
    let waiting: Vec<ArtBinding> = bindings
        .into_iter()
        .filter(|binding| state(&rig, binding.token) == ArtState::Deferred)
        .take(MAX_DEMAND_BATCH)
        .collect();
    assert!(!waiting.is_empty());
    let away = ArtDemand {
        sequence: sequence + 1,
        add: Vec::new(),
        remove: waiting.iter().map(|binding| binding.token).collect(),
    };
    assert!(rig.worker.apply_demand(away, &mut Vec::new()).accepted);
    art_idle(&mut rig);
    for binding in &waiting {
        assert_eq!(state(&rig, binding.token), ArtState::Registered);
    }
    demand(&mut rig, sequence + 2, &waiting, ArtPriority::Visible);
    art_idle(&mut rig);
    for binding in &waiting {
        assert_eq!(state(&rig, binding.token), ArtState::Ready);
    }
}

#[test]
fn search_covers_the_full_queue_had_no_room_for_still_arrive() {
    let mut rig = art_rig(&[]).showing();
    let mut out = Vec::new();
    let searches = MAX_BACKGROUND_ART_QUEUE / 25 + 3;
    for q in 0..searches {
        let songs = songs_with_art(&numbered(&format!("{q}-"), 25), Art::Own);
        rig.search_covers(q as u32 + 1, &songs, &mut out);
    }
    assert_eq!(rig.worker.art_queue.len(), MAX_BACKGROUND_ART_QUEUE);
    out.extend(art_idle(&mut rig));
    // The last states go out a bounded number at a time.
    out.extend(rig.drain(Duration::from_millis(100)));
    assert_eq!(covers(&out).len(), searches * 25);
}

#[test]
fn an_urgent_cover_overtakes_prefetch_and_a_long_wait_still_ends() {
    let mut rig = art_rig(&[]);
    let visible = known_songs(&mut rig, &numbered("v", 30));
    let ahead = known_songs(&mut rig, &numbered("p", 10));
    demand(&mut rig, 1, &ahead, ArtPriority::Prefetch);
    demand(&mut rig, 2, &visible, ArtPriority::Visible);
    let queue = numbered("q", 10);
    known_songs(&mut rig, &queue);
    let queued: Vec<TrackMeta> = queue.iter().map(|id| track(id)).collect();
    rig.worker
        .pin_queue_tracks(Some(&queued[0]), &queued[1..], &mut Vec::new());
    let order: Vec<String> = std::iter::from_fn(|| rig.worker.next_art())
        .map(|url| url.as_str().to_owned())
        .collect();
    let at = |id: &str| {
        let url = thumb_url(id, Art::Own);
        order.iter().position(|found| *found == url).unwrap()
    };
    assert!(at("q0") <= 1, "the playing song goes first");
    assert!(at("q9") < 14, "the next songs follow");
    assert!(at("v0") < 4, "a visible cover comes through among them");
    assert!(at("p9") > at("v29"), "prefetch is last");
}

#[test]
fn a_cover_too_big_at_the_usual_side_is_tried_smaller_and_then_given_up() {
    let mut rig = art_rig(&[]);
    *rig.fetcher.big_contains.lock().unwrap() = vec!["300x300"];
    let cover = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&cover),
        ArtPriority::Visible,
    );
    art_idle(&mut rig);
    assert_eq!(state(&rig, cover.token), ArtState::Ready);
    let usual = thumb_url("101", Art::Own);
    let small = usual.replace("300x300", "200x200");
    assert_eq!(
        *rig.fetcher.urls.lock().unwrap(),
        [usual.clone(), small.clone()],
        "the usual side first"
    );
    // Discord gets the address of the side that is held.
    let held = rig.worker.bindings_for_tracks(&[track("101")]).remove(0);
    let path = held.and_then(|binding| binding.path).expect("held");
    assert_eq!(rig.worker.art.store.address_of(&path), Some(small));
    // The playing song never takes the small one for its own picture.
    assert_eq!(rig.worker.art.store.adopt(&source_key(&usual)), None);

    let mut rig = art_rig(&[]);
    *rig.fetcher.big_contains.lock().unwrap() = vec!["/image/thumb/"];
    let cover = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&cover),
        ArtPriority::Visible,
    );
    art_idle(&mut rig);
    assert_eq!(state(&rig, cover.token), ArtState::Rejected);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 3, "300, 200, 160");
    demand(&mut rig, 2, &[cover], ArtPriority::Visible);
    art_idle(&mut rig);
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        3,
        "not asked for again"
    );
}

#[test]
fn a_failed_download_is_tried_twice_more_with_a_growing_wait_and_then_rests() {
    let mut rig = art_rig(&[]);
    rig.fetcher.broken.store(true, Ordering::SeqCst);
    let cover = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&cover),
        ArtPriority::Visible,
    );
    art_idle(&mut rig);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 3);
    let binding = rig
        .worker
        .art_registry
        .binding(cover.token, rig.worker.now());
    assert_eq!(binding.state, ArtState::TransientFailure);
    assert!(
        binding
            .retry_after
            .is_some_and(|wait| wait > Duration::from_secs(20))
    );
    // Asking during the rest starts nothing; asking after it does, and finds the network back.
    rig.fetcher.broken.store(false, Ordering::SeqCst);
    demand(
        &mut rig,
        2,
        std::slice::from_ref(&cover),
        ArtPriority::Visible,
    );
    art_idle(&mut rig);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 3);
    let later = rig.worker.now() + ART_COOLDOWN;
    let batch = ArtDemand {
        sequence: 3,
        add: vec![(cover.token, cover.revision, ArtPriority::Visible)],
        remove: Vec::new(),
    };
    assert!(rig.worker.art_registry.apply_demand(batch, later).accepted);
    art_idle(&mut rig);
    assert_eq!(state(&rig, cover.token), ArtState::Ready);
}

#[test]
fn queued_songs_get_their_covers_without_a_page_also_when_a_lookup_names_them_later() {
    let mut rig = art_rig(&["101", "102"]);
    rig.link.0.lock().unwrap().lookup_art = Art::Own;
    let next: Vec<TrackMeta> = ["102", "103"].map(track).to_vec();
    let pinned = rig
        .worker
        .pin_queue_tracks(Some(&track("101")), &next, &mut Vec::new());
    assert_eq!(
        pinned,
        [None, None, None],
        "a restored queue names nothing yet"
    );
    rig.send(load(Some(slot(1, "101")), [Some(slot(2, "102")), None]));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::Tracks(_)))
    });
    art_idle(&mut rig);
    let bindings = rig.worker.bindings_for_tracks(&next);
    assert_eq!(bindings[0].as_ref().map(|b| b.state), Some(ArtState::Ready));
    assert_eq!(
        bindings[1], None,
        "a song Apple did not confirm stays unknown"
    );
    // 700 other covers later the queued one is still held; after it leaves the queue it is not.
    let source = source_key(&thumb_url("102", Art::Own));
    let churn = |rig: &Rig, name: &str| {
        for n in 0..THUMB_ART_CAP + 60 {
            let store = &rig.worker.art.store;
            store.insert_thumb(&format!("{name}{n}"), ArtKind::Png, PNG.to_vec());
        }
    };
    churn(&rig, "a");
    assert!(rig.worker.art.store.find_source(&source).is_some());
    rig.worker.pin_queue_tracks(None, &[], &mut Vec::new());
    churn(&rig, "b");
    assert!(rig.worker.art.store.find_source(&source).is_none());
}

#[test]
fn a_cover_reported_missing_is_fetched_once_and_one_that_never_shows_is_given_up() {
    let mut rig = art_rig(&[]);
    let cover = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&cover),
        ArtPriority::Visible,
    );
    art_idle(&mut rig);
    let path_of = |rig: &Rig| {
        let binding = rig
            .worker
            .art_registry
            .binding(cover.token, rig.worker.now());
        binding.path.expect("ready")
    };
    let first = path_of(&rig);
    let origin = rig.worker.art_registry.origin_of(&first).cloned();
    assert_eq!(origin.unwrap().as_str(), thumb_url("101", Art::Own));
    let mut out = Vec::new();
    // Another revision or path is not current.
    assert!(!rig.worker.report_miss(cover.token, 9, &first, &mut out));
    assert!(
        !rig.worker
            .report_miss(cover.token, 1, "/art/x.jpg", &mut out)
    );
    // Its bytes are gone (only the store forgot them here): one new download brings it back under a new path.
    rig.worker.art.store.clear_thumbs();
    assert_eq!(state(&rig, cover.token), ArtState::Registered);
    assert!(rig.worker.report_miss(cover.token, 1, &first, &mut out));
    art_idle(&mut rig);
    let second = path_of(&rig);
    assert_ne!(first, second);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
    assert_eq!(rig.worker.art_registry.counters().recovered, 1);
    // Held, and still not shown: told once more, then given up for this image.
    assert!(rig.worker.report_miss(cover.token, 1, &second, &mut out));
    assert_eq!(state(&rig, cover.token), ArtState::Ready);
    assert!(rig.worker.report_miss(cover.token, 1, &second, &mut out));
    assert_eq!(state(&rig, cover.token), ArtState::Rejected);
    art_idle(&mut rig);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
}

#[test]
fn a_rested_cover_that_fails_while_the_network_is_away_is_tried_again_later() {
    let mut rig = art_rig(&[]);
    let cover = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    let shown = std::slice::from_ref(&cover);
    demand(&mut rig, 1, shown, ArtPriority::Visible);
    art_idle(&mut rig);
    let start = rig.worker.now();
    let path = rig.worker.art_registry.binding(cover.token, start).path;
    let path = path.expect("ready");
    // It rests once nobody needs it, and then it is on screen again.
    let store = Arc::clone(&rig.worker.art.store);
    store.get_apple_with(crate::art_again::from_the_web);
    rig.worker.art_registry.release_demand();
    store.rest(std::time::Instant::now() + crate::art::ART_REST_AFTER * 2);
    assert!(store.holds(&path) && !store.has_bytes(&path));
    let mut on_screen = |sequence, now| {
        let batch = ArtDemand {
            sequence,
            add: vec![(cover.token, cover.revision, ArtPriority::Visible)],
            remove: Vec::new(),
        };
        let registry = &mut rig.worker.art_registry;
        assert!(registry.apply_demand(batch, now).accepted);
    };
    on_screen(2, start);
    let registry = &mut rig.worker.art_registry;
    let mut now = start;
    // The page can't load it, again and again. Each time it waits a while and is offered again, never given up.
    for _ in 0..4 {
        assert_eq!(registry.binding(cover.token, now).state, ArtState::Ready);
        assert!(registry.report_miss(cover.token, 1, &path, now));
        assert_eq!(registry.binding(cover.token, now).state, ArtState::Ready);
        assert!(registry.report_miss(cover.token, 1, &path, now));
        let waiting = registry.binding(cover.token, now);
        assert_eq!(waiting.state, ArtState::TransientFailure);
        assert_eq!(
            (waiting.path, waiting.retry_after),
            (None, Some(ART_COOLDOWN))
        );
        now += ART_COOLDOWN;
        registry.rearm(now);
    }
    let back = registry.binding(cover.token, now);
    assert_eq!((back.state, back.path), (ArtState::Ready, Some(path)));
}

#[test]
fn demand_is_ordered_bounded_and_cannot_claim_the_playing_song() {
    let mut rig = art_rig(&[]);
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    let bindings = known_songs(&mut rig, &numbered("d", MAX_LIVE_DEMAND + 3));
    assert!(
        !demand(
            &mut rig,
            1,
            &bindings[..MAX_DEMAND_BATCH + 1],
            ArtPriority::Visible
        )
        .accepted
    );
    assert!(demand(&mut rig, 5, &bindings[..1], ArtPriority::Current).accepted);
    let source = source_key(&thumb_url("d0", Art::Own));
    let claimed = rig.worker.art_registry.priority(&source);
    assert_eq!(claimed, Some(ArtPriority::QueueVisible));
    assert!(!demand(&mut rig, 5, &bindings[1..2], ArtPriority::Visible).accepted);
    let mut refused = Vec::new();
    for (n, batch) in bindings.chunks(MAX_DEMAND_BATCH).enumerate() {
        let reply = demand(&mut rig, 10 + n as u64, batch, ArtPriority::Visible);
        assert_eq!(reply.retry_after.is_some(), !reply.refused.is_empty());
        refused.extend(reply.refused);
    }
    assert_eq!(refused.len(), 3, "too much is refused out loud");
    // Giving some back makes room.
    let batch = ArtDemand {
        sequence: 100,
        add: vec![(refused[0], 1, ArtPriority::Visible)],
        remove: vec![bindings[0].token],
    };
    let reply = rig.worker.apply_demand(batch, &mut Vec::new());
    assert!(reply.accepted && reply.refused.is_empty());
    assert_eq!(rig.worker.art_registry.priority(&source), None);
}

#[test]
fn artwork_identity_goes_with_the_account_and_never_reaches_a_debug_text() {
    let mut rig = art_rig(&[]);
    let cover = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    rig.fetcher.delay.store(100, Ordering::SeqCst);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&cover),
        ArtPriority::Visible,
    );
    let text = format!("{:?} {:?}", rig.worker.art_registry, cover);
    assert!(
        !text.contains("101") && !text.contains("mzstatic"),
        "{text}"
    );
    // Signed out while it downloads: nothing is kept or told, and the old token means nothing any more.
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    art_idle(&mut rig);
    assert_eq!(state(&rig, cover.token), ArtState::Stale);
    assert!(rig.worker.art_state_updates().is_empty());
    assert!(rig.worker.art.store.is_empty());
    assert_eq!(rig.worker.art_registry.len(), 0);
}

#[test]
fn records_nobody_leases_are_bounded_and_leased_ones_stay() {
    let mut rig = art_rig(&[]);
    let first = known_songs(&mut rig, &["first".to_owned()]).remove(0);
    let second = known_songs(&mut rig, &["second".to_owned()]).remove(0);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&first),
        ArtPriority::Visible,
    );
    rig.worker.register_songs(&songs_with_art(
        &numbered("c", MAX_COLD_RECORDS + 10),
        Art::Own,
    ));
    let kept = rig.worker.art_registry.len();
    assert!(kept <= MAX_COLD_RECORDS + 1, "{kept}");
    assert_ne!(state(&rig, first.token), ArtState::Stale);
    assert_eq!(state(&rig, second.token), ArtState::Stale);
    assert!(rig.worker.art_registry.counters().evicted >= 11);
}

#[test]
fn a_download_the_store_reset_outdated_is_fetched_again_for_a_cover_still_demanded() {
    let mut rig = art_rig(&[]);
    let cover = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    rig.fetcher.delay.store(100, Ordering::SeqCst);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&cover),
        ArtPriority::Visible,
    );
    // The store epoch moves while the download runs.
    rig.worker.art.store.clear_thumbs();
    art_idle(&mut rig);
    rig.fetcher.delay.store(1, Ordering::SeqCst);
    art_idle(&mut rig);
    assert_eq!(state(&rig, cover.token), ArtState::Ready);
}

#[test]
fn a_playing_song_s_outdated_download_leaves_its_demanded_cover_to_be_fetched_again() {
    let mut rig = art_rig(&[]);
    let cover = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    let source = source_key(&thumb_url("101", Art::Own));
    let epoch = rig.worker.art.store.epoch();
    let playing = EntryId::from_raw(1);
    rig.worker.art_in_flight.insert(source.clone(), playing);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&cover),
        ArtPriority::Visible,
    );
    assert!(
        rig.worker.art_running.is_empty(),
        "the playing song's download serves it"
    );
    rig.worker.art.store.clear_thumbs();
    rig.send(WorkerMsg::Art {
        source,
        epoch,
        path: None,
    });
    art_idle(&mut rig);
    assert_eq!(state(&rig, cover.token), ArtState::Ready);
}

#[test]
fn the_next_account_gets_a_cover_the_last_account_was_still_downloading() {
    let mut rig = art_rig(&[]);
    let old = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    rig.fetcher.delay.store(100, Ordering::SeqCst);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&old),
        ArtPriority::Visible,
    );
    rig.worker.drop_old_account_work();
    let new = known_songs(&mut rig, &["101".to_owned()]).remove(0);
    demand(
        &mut rig,
        1,
        std::slice::from_ref(&new),
        ArtPriority::Visible,
    );
    rig.fetcher.delay.store(1, Ordering::SeqCst);
    art_idle(&mut rig);
    assert_eq!(state(&rig, new.token), ArtState::Ready);
    assert_eq!(state(&rig, old.token), ArtState::Stale);
}

#[test]
fn covers_asked_for_before_the_sign_in_is_confirmed_come_back_and_stay_held() {
    let mut rig = art_rig(&[]);
    rig.link.0.lock().unwrap().hold_library = true;
    rig.send(auth(AuthState::SignedIn));
    wait_for_request(&mut rig, "/v1/me/library/songs");
    // The queue and the page ask as soon as they can, before the account is confirmed.
    let covers = known_songs(&mut rig, &["101", "102", "103"].map(str::to_owned));
    rig.worker
        .pin_queue_tracks(Some(&track("101")), &[], &mut Vec::new());
    demand(&mut rig, 1, &covers[1..2], ArtPriority::Visible);
    art_idle(&mut rig);
    assert_eq!(state(&rig, covers[0].token), ArtState::Ready);
    assert_eq!(state(&rig, covers[1].token), ArtState::Ready);
    rig.worker.art_state_updates();
    // One more is still downloading when the confirmation empties the store.
    rig.fetcher.delay.store(300, Ordering::SeqCst);
    demand(&mut rig, 2, &covers[2..], ArtPriority::Visible);
    let epoch = rig.worker.art.store.epoch();
    rig.link.0.lock().unwrap().hold_library = false;
    release(&rig);
    rig.until(|seen| evidence_events(seen) == 1);
    assert_ne!(rig.worker.art.store.epoch(), epoch);
    rig.fetcher.delay.store(1, Ordering::SeqCst);
    art_idle(&mut rig);
    for cover in &covers {
        assert_eq!(state(&rig, cover.token), ArtState::Ready);
    }
    let told = rig.worker.art_state_updates();
    for cover in &covers {
        let update = told.iter().find(|update| update.token == cover.token);
        assert!(
            update.is_some_and(|update| update.path.is_some()),
            "the page hears the new path"
        );
    }
    // Their leases came back with them: other covers do not push them out, and one that is let go leaves.
    let churn = |rig: &Rig, name: &str| {
        for n in 0..THUMB_ART_CAP + 60 {
            let store = &rig.worker.art.store;
            store.insert_thumb(&format!("{name}{n}"), ArtKind::Png, PNG.to_vec());
        }
    };
    churn(&rig, "a");
    for cover in &covers {
        assert_eq!(state(&rig, cover.token), ArtState::Ready);
    }
    rig.worker.pin_queue_tracks(None, &[], &mut Vec::new());
    churn(&rig, "b");
    assert_eq!(state(&rig, covers[0].token), ArtState::Registered);
    assert_eq!(state(&rig, covers[1].token), ArtState::Ready);
}
