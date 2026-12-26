use super::*;

#[test]
fn search_results_go_out_first_without_art_then_each_cover_names_its_query_and_track() {
    let mut rig = new_rig(&[]).showing();
    answer_search(&rig, &["101", "102"], Art::Own);
    rig.send(search(7));
    let first = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&first)[0],
            AppleEvent::SearchResults { query_id: 7, .. }
        ) && covers(&first).is_empty(),
        "the tracks are the first thing out, with no cover yet: {first:?}"
    );
    let rest = rig.until(|seen| covers(seen).len() == 2);
    let mut got = covers(&rest);
    got.sort();
    assert_eq!(got.len(), 2);
    for ((query_id, id, path), want) in got.iter().zip(["101", "102"]) {
        assert_eq!((*query_id, id.as_str()), (7, want));
        assert!(
            path.starts_with("/art/") && path.ends_with(".png"),
            "{path}"
        );
    }
    assert_ne!(got[0].2, got[1].2, "an image each");
    // Each image came from its own address, at the size of the now playing art.
    let mut urls = rig.fetcher.urls.lock().unwrap().clone();
    urls.sort();
    assert_eq!(
        urls,
        [thumb_url("101", Art::Own), thumb_url("102", Art::Own)]
    );
    assert!(urls.iter().all(|url| url.contains("/300x300bb.jpg")));
}

#[test]
fn results_with_no_artwork_start_no_download() {
    let mut rig = new_rig(&[]).showing();
    rig.send(search(7));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert_eq!(events(&out).len(), 1);
    let late = rig.drain(Duration::from_millis(250));
    assert!(covers(&late).is_empty());
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0);
}

#[test]
fn an_image_wanted_by_several_tracks_is_fetched_once_and_each_track_gets_its_cover() {
    let mut rig = new_rig(&[]).showing();
    answer_search(&rig, &["101", "102", "103"], Art::Shared);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 3);
    let got = covers(&out);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1, "one download");
    assert!(
        got.iter()
            .all(|(query_id, _, path)| *query_id == 7 && *path == got[0].2)
    );
    let mut ids: Vec<_> = got.iter().map(|(_, id, _)| id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["101", "102", "103"]);
    // A later search that names the same image gets its covers at once, with no download and no waiting for a thread.
    answer_search(&rig, &["201"], Art::Shared);
    rig.send(search(8));
    let out = rig.until(|seen| covers(seen).len() == 1);
    assert_eq!(covers(&out)[0].0, 8);
    assert_eq!(covers(&out)[0].2, got[0].2);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
}

#[test]
fn every_result_gets_its_cover_and_only_a_few_download_at_once() {
    let mut rig = new_rig(&[]).showing();
    let ids = numbered("3", 40);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    answer_search(&rig, &refs, Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 40);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 40);
    let got: HashSet<String> = covers(&out).into_iter().map(|(_, id, _)| id).collect();
    assert_eq!(got, ids.iter().cloned().collect());
    let most = rig.fetcher.most.load(Ordering::SeqCst);
    assert!(
        (2..=MAX_BACKGROUND_ART_DOWNLOADS).contains(&most),
        "downloads run side by side, but never more than {MAX_BACKGROUND_ART_DOWNLOADS}: {most}"
    );
    assert!(rig.worker.art_running.is_empty());
    assert!(rig.worker.art_queue.is_empty());
}

#[test]
fn a_thumbnail_that_fails_or_is_too_big_gives_no_cover_and_frees_its_thread() {
    for (broken, size) in [(true, 0), (false, COVER_MAX_BYTES as usize + 1)] {
        let mut rig = new_rig(&[]).showing();
        rig.fetcher.broken.store(broken, Ordering::SeqCst);
        rig.fetcher.size.store(size, Ordering::SeqCst);
        // The next try of a broken one is far away, also on a slow computer.
        rig.worker.art_registry.retry_base = Duration::from_secs(3600);
        answer_search(&rig, &["101", "102"], Art::Own);
        rig.send(search(7));
        let out = rig.until(|seen| !events(seen).is_empty());
        assert!(matches!(events(&out)[0], AppleEvent::SearchResults { .. }));
        // A broken one is asked for again only later; a big one is tried at the two smaller sides at once.
        let tries = if broken { 2 } else { 6 };
        let mut late = rig.until_rig(|rig| {
            rig.fetcher.count.load(Ordering::SeqCst) >= tries
                && rig.worker.art_running.is_empty()
                && rig.worker.art_queue.is_empty()
        });
        late.extend(rig.drain(Duration::from_millis(600)));
        assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), tries);
        assert!(covers(&late).is_empty(), "{late:?}");
        assert!(rig.worker.art_running.is_empty());
        // A good image after that works again.
        rig.fetcher.broken.store(false, Ordering::SeqCst);
        rig.fetcher.size.store(0, Ordering::SeqCst);
        answer_search(&rig, &["103"], Art::Own);
        rig.send(search(8));
        rig.until(|seen| covers(seen).iter().any(|(query, ..)| *query == 8));
    }
    // A thumbnail is held to the small limit; the same size is fine for the now playing art.
    let mut rig = new_rig(&[]).showing();
    rig.fetcher
        .size
        .store(COVER_MAX_BYTES as usize + 1, Ordering::SeqCst);
    rig.send(load(Some(slot(1, "a1")), [None, None]));
    rig.send(now_playing(
        "a1",
        Some("https://is1-ssl.mzstatic.com/image/thumb/a.jpg"),
    ));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Art { .. }))
    });
    assert_eq!(events(&out).len(), 1);
}

#[test]
fn the_song_that_plays_from_a_result_reuses_the_thumbnail_without_another_download() {
    let mut rig = new_rig(&[]).showing();
    answer_search(&rig, &["101"], Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 1);
    let thumb = covers(&out)[0].2.clone();
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    let out = rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    let arts: Vec<_> = events(&out)
        .into_iter()
        .filter(|e| matches!(e, AppleEvent::Art { .. }))
        .collect();
    let [AppleEvent::Art { entry, path }] = arts[..] else {
        panic!("the art is reported at once: {out:?}");
    };
    assert_eq!(*entry, EntryId::from_raw(1));
    assert!(path.starts_with("/art/") && path.ends_with(".png"));
    assert_ne!(
        *path, thumb,
        "a copy in the list that searches do not touch"
    );
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        1,
        "no second download"
    );
    // Another image for the same song is still fetched as before.
    rig.send(now_playing(
        "101",
        Some("https://is1-ssl.mzstatic.com/image/thumb/other.jpg"),
    ));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Art { .. }))
    });
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
}

#[test]
fn a_search_thumbnail_and_the_playing_song_share_one_download_search_first() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(400, Ordering::SeqCst);
    answer_search(&rig, &["101"], Art::Own);
    rig.send(search(7));
    rig.until(|seen| !events(seen).is_empty());
    // The thumbnail is downloading now. The song plays from that result and wants the same image.
    assert_eq!(rig.worker.art_running.len(), 1);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    let mut out = rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    assert!(
        arts(&out).is_empty(),
        "nothing yet: the download is still running"
    );
    out.extend(rig.until(|seen| !covers(seen).is_empty() && !arts(seen).is_empty()));
    assert_eq!(fetched(&rig), [thumb_url("101", Art::Own)], "one request");
    let (query_id, id, cover) = covers(&out).remove(0);
    assert_eq!((query_id, id.as_str()), (7, "101"));
    let art = arts(&out);
    assert_eq!(art.len(), 1);
    assert_eq!(art[0].0, EntryId::from_raw(1));
    assert!(art[0].1.starts_with("/art/") && art[0].1.ends_with(".png"));
    assert!(rig.worker.art.store.holds(&cover) && rig.worker.art.store.holds(&art[0].1));
    assert!(rig.worker.play_after_thumb.is_empty() && rig.worker.art_in_flight.is_empty());
}

#[test]
fn a_search_thumbnail_and_the_playing_song_share_one_download_playback_first() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(400, Ordering::SeqCst);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    // A search that names the same image while the song's fetch is running starts no download of its own.
    answer_search(&rig, &["101", "102"], Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 2 && !arts(seen).is_empty());
    assert_eq!(
        fetched(&rig),
        [thumb_url("101", Art::Own), thumb_url("102", Art::Own)],
        "one request for the shared image, one for the other"
    );
    let mut got: Vec<_> = covers(&out).into_iter().map(|(q, id, _)| (q, id)).collect();
    got.sort();
    assert_eq!(got, [(7, "101".to_owned()), (7, "102".to_owned())]);
    assert_eq!(arts(&out).len(), 1);
    assert!(rig.worker.art_in_flight.is_empty());
}

#[test]
fn an_image_too_big_for_a_thumbnail_is_still_fetched_for_the_playing_song() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(300, Ordering::SeqCst);
    *rig.fetcher.big_contains.lock().unwrap() = vec!["300x300"];
    answer_search(&rig, &["101"], Art::Own);
    rig.send(search(7));
    rig.until(|seen| !events(seen).is_empty());
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    let out = rig.until(|seen| !arts(seen).is_empty() && !covers(seen).is_empty());
    // The cover download, then the playing song's own fetch after it said no, and the cover at a smaller side.
    let usual = thumb_url("101", Art::Own);
    assert_eq!(
        *rig.fetcher.urls.lock().unwrap(),
        [
            usual.clone(),
            usual.clone(),
            usual.replace("300x300", "200x200")
        ]
    );
    assert_ne!(arts(&out)[0].1, covers(&out)[0].2);
    assert_eq!(arts(&out).len(), 1);
    assert!(rig.worker.play_after_thumb.is_empty());
    assert!(rig.worker.art_running.is_empty() && rig.worker.art_in_flight.is_empty());
}

#[test]
fn a_playing_song_takes_over_a_thumbnail_that_is_still_waiting_for_a_thread() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    let ids = numbered("w", 10);
    let mut out = Vec::new();
    rig.search_covers(7, &songs_with_art(&ids, Art::Own), &mut out);
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(rig.worker.art_queue.len(), 6);
    // w9 has not started. The playing song wants it now.
    rig.send(load(Some(slot(1, "w9")), [None, None]));
    rig.send(now_playing("w9", Some(&thumb_url("w9", Art::Own))));
    assert_eq!(rig.worker.art_queue.len(), 5, "it left the queue");
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    let out = rig.until(|seen| covers(seen).len() == 10 && !arts(seen).is_empty());
    let mut urls = fetched(&rig);
    urls.dedup();
    assert_eq!(urls.len(), 10);
    assert_eq!(
        fetched(&rig).len(),
        10,
        "every image once, also the shared one"
    );
    assert!(
        covers(&out).iter().any(|(_, id, _)| id == "w9"),
        "the track in the results got its cover from that fetch"
    );
    assert_eq!(arts(&out).len(), 1);
    assert!(rig.worker.art_queue.is_empty());
}

#[test]
fn an_oversized_image_the_playing_song_fetched_first_is_never_a_search_thumbnail() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(400, Ordering::SeqCst);
    // Valid for playback, one byte over what a search thumbnail may be.
    *rig.fetcher.big_contains.lock().unwrap() = vec!["300x300"];
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    answer_search(&rig, &["101"], Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| !arts(seen).is_empty() && !covers(seen).is_empty());
    assert_ne!(
        arts(&out)[0].1,
        covers(&out)[0].2,
        "the big image is never the cover"
    );
    let usual = thumb_url("101", Art::Own);
    let small = usual.replace("300x300", "200x200");
    assert_eq!(*rig.fetcher.urls.lock().unwrap(), [usual, small]);
    assert!(rig.worker.art_queue.is_empty());
}

#[test]
fn an_oversized_image_already_in_the_main_list_gives_a_smaller_cover() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher
        .size
        .store(COVER_MAX_BYTES as usize + 1, Ordering::SeqCst);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    rig.until(|seen| !arts(seen).is_empty());
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
    // A search that names the image that playback holds, too big for a thumbnail.
    answer_search(&rig, &["101", "102"], Art::Own);
    rig.fetcher.size.store(0, Ordering::SeqCst);
    rig.send(search(7));
    rig.until(|seen| covers(seen).len() == 2);
    let held = thumb_url("101", Art::Own);
    assert_eq!(
        fetched(&rig),
        [
            held.replace("300x300", "200x200"),
            held,
            thumb_url("102", Art::Own)
        ],
        "the held image is not downloaded again at the side that is too big"
    );
    // A normal sized image already held is still a cover at once.
    answer_search(&rig, &["102"], Art::Own);
    rig.send(search(8));
    let out = rig.until(|seen| covers(seen).len() == 1);
    assert_eq!(covers(&out)[0].0, 8);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 3);
}

#[test]
fn a_playback_fetch_that_cannot_start_after_a_takeover_puts_the_search_covers_back() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    rig.worker.fail_spawn = vec!["apple-art"];
    let ids = numbered("w", 10);
    let mut out = Vec::new();
    rig.search_covers(7, &songs_with_art(&ids, Art::Own), &mut out);
    assert_eq!(rig.worker.art_queue.len(), 6);
    // w9 is waiting for a thread; the song takes it over, and its fetch thread does not start.
    rig.send(load(Some(slot(1, "w9")), [None, None]));
    let out = rig.send(now_playing("w9", Some(&thumb_url("w9", Art::Own))));
    assert!(
        logs(&out)
            .iter()
            .any(|line| line.contains("art fetch not started"))
    );
    assert!(rig.worker.art_in_flight.is_empty());
    assert_eq!(
        rig.worker.art_queue.len(),
        6,
        "its download is queued again"
    );
    // Every cover still arrives, w9 from a thumbnail thread.
    let out = rig.until(|seen| covers(seen).len() == 10);
    assert!(covers(&out).iter().any(|(_, id, _)| id == "w9"));
    assert_eq!(fetched(&rig).len(), 10);
    // A later search for the same image does not stall on a leftover record.
    answer_search(&rig, &["w9"], Art::Own);
    rig.send(search(8));
    let out = rig.until(|seen| covers(seen).iter().any(|(q, ..)| *q == 8));
    assert_eq!(covers(&out).iter().filter(|(q, ..)| *q == 8).count(), 1);
    assert!(rig.worker.art_queue.is_empty());
}

#[test]
fn signing_out_drops_the_waiting_thumbnails_and_the_song_waiting_for_one() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    let ids = numbered("w", 10);
    let mut out = Vec::new();
    rig.search_covers(7, &songs_with_art(&ids, Art::Own), &mut out);
    rig.send(load(Some(slot(1, "w0")), [None, None]));
    rig.send(now_playing("w0", Some(&thumb_url("w0", Art::Own))));
    assert_eq!(rig.worker.play_after_thumb.len(), 1);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(rig.worker.play_after_thumb.is_empty());
    assert!(rig.worker.art_queue.is_empty());
    // The downloads that were running end without a word for anyone.
    let late = rig.drain(Duration::from_millis(500));
    assert!(
        covers(&late).is_empty() && arts(&late).is_empty(),
        "{late:?}"
    );
    assert!(rig.worker.art_running.is_empty());
}

#[test]
fn a_search_after_sign_out_refetches_its_covers_and_discards_old_downloads() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(300, Ordering::SeqCst);
    let ids = numbered("w", 8);
    let mut out = Vec::new();
    rig.search_covers(7, &songs_with_art(&ids, Art::Own), &mut out);
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(rig.worker.art_queue.is_empty());
    // A new search while w0 and w1 are still downloading joins their runs, but the old bytes cannot be reused.
    let again = numbered("w", 2)
        .into_iter()
        .chain(["w6".to_owned()])
        .collect::<Vec<_>>();
    rig.search_covers(8, &songs_with_art(&again, Art::Own), &mut out);
    assert_eq!(
        rig.worker.art_queue.len(),
        1,
        "only the new image is queued while the old runs finish: {:?}",
        rig.worker.art_queue
    );
    assert_eq!(rig.worker.art_queue[0].as_str(), thumb_url("w6", Art::Own));
    assert!(rig.worker.art_running.len() <= MAX_BACKGROUND_ART_DOWNLOADS);
    let out = rig.until(|seen| covers(seen).len() == 3);
    let mut got: Vec<_> = covers(&out).into_iter().map(|(q, id, _)| (q, id)).collect();
    got.sort();
    assert_eq!(
        got,
        [
            (8, "w0".to_owned()),
            (8, "w1".to_owned()),
            (8, "w6".to_owned())
        ],
        "covers asked for now survive the stale completions and are fetched fresh"
    );
    // w0 and w1 were fetched again after their obsolete runs completed; w2/w3 old runs were discarded.
    let mut urls = fetched(&rig);
    urls.sort();
    let mut expected = vec![
        thumb_url("w0", Art::Own),
        thumb_url("w0", Art::Own),
        thumb_url("w1", Art::Own),
        thumb_url("w1", Art::Own),
        thumb_url("w2", Art::Own),
        thumb_url("w3", Art::Own),
        thumb_url("w6", Art::Own),
    ];
    expected.sort();
    assert_eq!(
        urls, expected,
        "old runs are discarded and the covers asked for now are fetched fresh"
    );
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 7);
    for id in ["w0", "w1", "w6"] {
        let key = source_key(&thumb_url(id, Art::Own));
        assert!(
            rig.worker.art.store.find_source(&key).is_some(),
            "fresh cover held: {id}"
        );
    }
    assert!(
        rig.fetcher.most.load(Ordering::SeqCst) <= MAX_BACKGROUND_ART_DOWNLOADS,
        "never more than {MAX_BACKGROUND_ART_DOWNLOADS} downloads at once"
    );
    assert!(rig.worker.art_queue.is_empty());
}

#[test]
fn a_stale_foreground_completion_fetches_the_address_the_page_s_cover_has() {
    let mut rig = new_rig(&[]).showing();
    rig.fetcher.delay.store(250, Ordering::SeqCst);
    let old_url = helper_playback_url("101", 600);
    *rig.fetcher.fail_contains.lock().unwrap() = Some("600x600".to_owned());
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&old_url)));
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    // Account switch makes the old foreground fetch obsolete.
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    // The current generation's search asks for the same canonical artwork at 300x300bb.
    answer_search(&rig, &["101"], Art::Crop);
    rig.send(search(7));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::SearchResults { .. }))
    });
    let out = rig.until(|seen| covers(seen).len() == 1);
    assert_eq!(covers(&out)[0].1, "101");
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        2,
        "the old URL failed and the URL of the cover was fetched once"
    );
    let mut urls = fetched(&rig);
    urls.sort();
    let mut expected = vec![old_url, thumb_url("101", Art::Crop)];
    expected.sort();
    assert_eq!(urls, expected, "the cover's own URL was used");
    let key = source_key(&thumb_url("101", Art::Crop));
    assert!(rig.worker.art.store.find_source(&key).is_some());
    assert!(rig.worker.art_in_flight.is_empty());
    assert!(rig.worker.art_running.is_empty());
}
