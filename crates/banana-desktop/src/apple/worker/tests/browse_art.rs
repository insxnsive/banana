use super::*;

#[test]
fn browse_pages_emit_typed_art_keys_then_cover_events_in_display_order() {
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(120, req(AppleBrowseView::Recommendations)));
    let out = rig.until(|seen| page_for(seen, 120).is_some() && browse_arts(seen).len() == 3);
    let page_event = events(&out)
        .iter()
        .position(|event| matches!(event, AppleEvent::BrowsePage { id: 120, .. }))
        .expect("page event");
    let first_art = events(&out)
        .iter()
        .position(|event| matches!(event, AppleEvent::PageArt { .. }))
        .expect("art event");
    assert!(
        page_event < first_art,
        "the page with its keys goes out before any cover path: {out:?}"
    );
    let page = page_for(&out, 120).expect("recommendations page");
    let scope = page.2;
    let [AppleBrowseItem::Shelf(shelf)] = page.4.as_slice() else {
        panic!("one recommendation shelf expected: {out:?}");
    };
    assert_eq!(shelf.items.len(), 3);
    let expected_keys: Vec<AppleBrowseArtKey> = (0..3)
        .map(|index| AppleBrowseArtKey::new(format!("b{scope:x}-{index}")).unwrap())
        .collect();
    let keys: Vec<AppleBrowseArtKey> = shelf
        .items
        .iter()
        .map(|item| item_art_key(item).expect("nested art key"))
        .collect();
    assert_eq!(keys, expected_keys);
    let mut expected_pairs: Vec<(String, String)> = shelf
        .items
        .iter()
        .map(|item| {
            (
                item_art_key(item).unwrap().as_str().to_owned(),
                item_resource_id(item).unwrap(),
            )
        })
        .collect();
    expected_pairs.sort();
    let arts = browse_arts(&out);
    assert_eq!(arts.len(), 3);
    let mut got_pairs = Vec::new();
    for (event_generation, collection, event_scope, key, resource_id, path) in &arts {
        assert_eq!(*event_generation, generation);
        assert_eq!(collection.provider, ResourceProvider::AppleMusic);
        assert_eq!(collection.revision, 1);
        assert_eq!(*event_scope, scope);
        assert!(
            path.starts_with("/art/") && path.ends_with(".png"),
            "{path}"
        );
        got_pairs.push((key.as_str().to_owned(), resource_id.clone()));
    }
    got_pairs.sort();
    assert_eq!(got_pairs, expected_pairs);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 3);
    let mut expected_urls = vec![
        thumb_url("browse-pl.1", Art::Own),
        thumb_url("browse-al.1", Art::Own),
        thumb_url("browse-1001", Art::Own),
    ];
    expected_urls.sort();
    assert_eq!(fetched(&rig), expected_urls);

    // Library artists carry no artwork attribute, so their cards stay keyless and start no download.
    let count_before = rig.fetcher.count.load(Ordering::SeqCst);
    let out = rig.browse(121, req(AppleBrowseView::LibraryArtists));
    let artists = page_for(&out, 121).expect("library artists page");
    assert!(
        artists.4.iter().all(|item| item_art_key(item).is_none()),
        "library artist cards stay keyless"
    );
    let late = rig.drain(Duration::from_millis(100));
    assert!(browse_arts(&late).is_empty());
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), count_before);

    // Library album cards keep art keys in display order and correlate to their opaque reference ids.
    rig.send(browse_msg(122, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| page_for(seen, 122).is_some() && browse_arts(seen).len() == 2);
    let albums = page_for(&out, 122).expect("library albums page");
    let album_scope = albums.2;
    let (AppleBrowseItem::Card(first), AppleBrowseItem::Card(second)) =
        (&albums.4[0], &albums.4[1])
    else {
        panic!("album cards expected: {out:?}");
    };
    let expected_first = format!("b{album_scope:x}-0");
    let expected_second = format!("b{album_scope:x}-1");
    assert_eq!(
        first.art_key.as_ref().map(AppleBrowseArtKey::as_str),
        Some(expected_first.as_str())
    );
    assert_eq!(
        second.art_key.as_ref().map(AppleBrowseArtKey::as_str),
        Some(expected_second.as_str())
    );
    let mut got: Vec<(String, String)> = browse_arts(&out)
        .into_iter()
        .map(|(_, _, event_scope, key, resource_id, _)| {
            assert_eq!(event_scope, album_scope);
            (key.as_str().to_owned(), resource_id)
        })
        .collect();
    got.sort();
    let mut expected = vec![
        (
            first.art_key.as_ref().unwrap().as_str().to_owned(),
            first.reference.id.clone(),
        ),
        (
            second.art_key.as_ref().unwrap().as_str().to_owned(),
            second.reference.id.clone(),
        ),
    ];
    expected.sort();
    assert_eq!(got, expected);
}

#[test]
fn every_item_of_every_shelf_has_a_key_and_gets_its_cover_when_it_is_shown() {
    // Seven shelves of ten: more than the 36 covers a page used to be held to, and four items past the sixth of a shelf.
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    {
        let mut link = rig.link.0.lock().unwrap();
        link.browse_art = Art::Own;
        link.browse_shelves = 7;
    }
    let count = 7 * MAX_APPLE_SHELF_ITEMS;
    rig.send(browse_msg(131, req(AppleBrowseView::Recommendations)));
    let out = rig.until(|seen| page_for(seen, 131).is_some() && browse_arts(seen).len() == count);
    let page = page_for(&out, 131).expect("recommendations page");
    let scope = page.2;
    let mut expected = Vec::new();
    for item in &page.4 {
        let AppleBrowseItem::Shelf(shelf) = item else {
            panic!("shelf expected")
        };
        assert_eq!(shelf.items.len(), MAX_APPLE_SHELF_ITEMS);
        for nested in &shelf.items {
            let key = item_art_key(nested).expect("a key");
            assert_eq!(key.as_str(), format!("b{scope:x}-{}", expected.len()));
            expected.push((key.as_str().to_owned(), item_resource_id(nested).unwrap()));
        }
    }
    let mut got = Vec::new();
    for (told, collection, told_scope, key, resource_id, path) in browse_arts(&out) {
        assert_eq!((told, told_scope), (generation, scope));
        assert_eq!(collection.revision, 1);
        assert!(path.starts_with("/art/") && path.ends_with(".png"));
        got.push((key.as_str().to_owned(), resource_id));
    }
    expected.sort();
    got.sort();
    assert_eq!(got, expected);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), count);
    assert!(rig.fetcher.most.load(Ordering::SeqCst) <= MAX_BACKGROUND_ART_DOWNLOADS);
}

#[test]
fn a_cover_that_is_never_shown_is_never_downloaded_and_one_scrolled_away_leaves_the_queue() {
    let mut rig = art_rig(&[]);
    rig.send(queue_art(1, &[]));
    rig.fetcher.delay.store(100, Ordering::SeqCst);
    let ids = numbered("5", 20);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    answer_search(&rig, &refs, Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| !page_covers(seen).is_empty());
    rig.drain(Duration::from_millis(100));
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0);
    let told: Vec<ArtRecord> = page_covers(&out).into_iter().map(|(.., art)| art).collect();
    assert_eq!(told.len(), 20);
    // Ten are shown; before the last six get a thread the page scrolls past all of them.
    for (n, art) in told[..10].iter().enumerate() {
        rig.send(want(n as u32 + 1, art));
    }
    rig.send(WorkerMsg::Requests(vec![AppleRequest::ArtDemand(
        AppleArtDemand {
            generation: 1,
            subscription: 1,
            sequence: 11,
            add: Vec::new(),
            remove: told[..10].iter().map(|art| art.token.clone()).collect(),
        },
    )]));
    art_idle(&mut rig);
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        MAX_BACKGROUND_ART_DOWNLOADS,
        "only the ones already downloading"
    );
    // Shown again, one that left the queue is fetched after all.
    let mut out = rig.send(want(12, &told[9]));
    out.extend(art_idle(&mut rig));
    assert!(events(&out).iter().any(|event| matches!(event,
        AppleEvent::ArtState { records, .. }
            if records.iter().any(|art| art.token == told[9].token && ready(art)))));
}

#[test]
fn cached_browse_pages_reuse_keys_and_requeue_evicted_covers_while_refresh_gets_new_keys() {
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(140, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| page_for(seen, 140).is_some() && browse_arts(seen).len() == 2);
    let first = page_for(&out, 140).expect("albums page");
    let old_scope = first.2;
    let old_keys: Vec<String> = first
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(old_keys.len(), 2);
    let old_paths: Vec<String> = browse_arts(&out)
        .into_iter()
        .map(|(_, _, _, _, _, path)| path)
        .collect();

    // A warm cached visit reports the same page keys and held cover paths with no new download.
    let count_before = rig.fetcher.count.load(Ordering::SeqCst);
    let out = rig.browse(141, req(AppleBrowseView::LibraryAlbums));
    let warm = page_for(&out, 141).expect("warm albums page");
    assert_eq!(warm.2, old_scope);
    let warm_keys: Vec<String> = warm
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(warm_keys, old_keys);
    let warm_arts = browse_arts(&out);
    assert_eq!(warm_arts.len(), 2);
    assert_eq!(
        warm_arts
            .iter()
            .map(|(_, _, _, _, _, path)| path.clone())
            .collect::<HashSet<_>>(),
        old_paths.iter().cloned().collect::<HashSet<_>>()
    );
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), count_before);

    // The page shows something else meanwhile, and other covers fill the bounded store.
    rig.worker.art_registry.release_demand();
    for n in 0..THUMB_ART_CAP {
        rig.worker.art.store.insert_thumb(
            &format!("https://is1-ssl.mzstatic.com/evict/{n}/300x300bb.jpg"),
            ArtKind::Jpeg,
            vec![1],
        );
    }
    for index in ["l.one", "l.two"] {
        assert_eq!(
            rig.worker.art.store.find_source(&source_key(&thumb_url(
                &format!("browse-{index}"),
                Art::Own
            ))),
            None
        );
    }
    let page_out = rig.send(browse_msg(142, req(AppleBrowseView::LibraryAlbums)));
    let requeued = page_for(&page_out, 142).expect("cached albums page is served at once");
    rig.until(|seen| browse_arts(seen).len() == 2);
    assert_eq!(requeued.2, old_scope);
    let requeued_keys: Vec<String> = requeued
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(requeued_keys, old_keys);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), count_before + 2);

    // Refresh replaces the page chain: a new scope and new keys, with the old scope retired.
    rig.send(browse_msg(
        143,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibraryAlbums)
        },
    ));
    let out = rig
        .until(|seen| pages(seen).iter().any(|page| page.0 == 143) && browse_arts(seen).len() == 2);
    let refreshed = page_for(&out, 143).expect("refreshed albums page");
    assert_eq!(refreshed.1, generation);
    assert_ne!(refreshed.2, old_scope);
    let new_keys: Vec<String> = refreshed
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(
        new_keys,
        [
            format!("b{:x}-0", refreshed.2),
            format!("b{:x}-1", refreshed.2)
        ]
    );
    assert!(new_keys.iter().all(|key| !old_keys.contains(key)));
    assert!(browse_arts(&out).iter().all(|(_, _, scope, key, ..)| {
        *scope == refreshed.2 && new_keys.contains(&key.as_str().to_owned())
    }));
}

#[test]
fn asking_for_a_first_page_again_brings_back_the_dropped_covers_of_every_cached_page() {
    // Library Songs followed onto its second page, then the shared cover list dropped every cover (other sections
    // filled it). The page still shows both pages' rows, so asking for the first page again must bring back the covers
    // of both pages, under the same row keys, without reading Apple again.
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    let first = rig.browse(300, req(AppleBrowseView::LibrarySongs));
    let first_page = page_for(&first, 300).expect("first page");
    let cursor = first_page.5.clone().expect("a next page");
    let second = rig.browse(
        301,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    let second_page = page_for(&second, 301).expect("second page");
    let mut all = first;
    all.extend(second);
    all.extend(art_idle(&mut rig));
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 3);
    let keys: HashSet<String> = first_page
        .4
        .iter()
        .chain(second_page.4.iter())
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(keys.len(), 3, "three rows with covers over two pages");
    // The page shows something else meanwhile, and other covers fill the bounded store.
    rig.worker.art_registry.release_demand();
    for n in 0..THUMB_ART_CAP {
        rig.worker.art.store.insert_thumb(
            &format!("https://is1-ssl.mzstatic.com/evict/{n}/300x300bb.jpg"),
            ArtKind::Jpeg,
            vec![1],
        );
    }
    let reads = rig.browse_sent().len();
    let downloads = rig.fetcher.count.load(Ordering::SeqCst);
    let mut out = rig.send(browse_msg(302, req(AppleBrowseView::LibrarySongs)));
    assert!(
        page_for(&out, 302).is_some(),
        "the cached first page answers at once"
    );
    out.extend(rig.until(|seen| browse_arts(seen).len() >= 3));
    let back: HashSet<(u64, String)> = browse_arts(&out)
        .into_iter()
        .map(|(_, _, scope, key, ..)| (scope, key.as_str().to_owned()))
        .collect();
    assert_eq!(
        back.iter()
            .map(|(_, key)| key.clone())
            .collect::<HashSet<_>>(),
        keys,
        "every row of both cached pages gets its cover again"
    );
    assert!(
        back.iter().any(|(scope, _)| *scope == second_page.2),
        "the second page's covers come back under its own scope"
    );
    assert_eq!(rig.browse_sent().len(), reads, "no new Apple read");
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        downloads + 3,
        "the dropped covers are downloaded again once each"
    );
}

#[test]
fn browse_covers_stop_on_sign_out_and_page_retirement_without_stale_events() {
    // Sign out while browse covers are downloading: no stale cover is reported.
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(150, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 150));
    assert!(browse_arts(&out).is_empty(), "covers are still downloading");
    assert_eq!(rig.worker.art_running.len(), 2);
    rig.send(auth(AuthState::SignedOut));
    assert!(rig.worker.art_queue.is_empty());
    let late = rig.drain(Duration::from_millis(500));
    assert!(browse_arts(&late).is_empty(), "{late:?}");
    assert!(rig.worker.art_running.is_empty());
    assert!(
        rig.worker.art.store.is_empty(),
        "in-flight covers from before sign-out must not land in the store"
    );

    // Refresh retires the old page scope: only the new scope's keys may get covers.
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.fetcher.delay.store(250, Ordering::SeqCst);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(151, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 151));
    let old = page_for(&out, 151).expect("old albums page");
    let old_keys: HashSet<String> = old
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    rig.send(browse_msg(
        152,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibraryAlbums)
        },
    ));
    let out = rig
        .until(|seen| pages(seen).iter().any(|page| page.0 == 152) && browse_arts(seen).len() == 2);
    let refreshed = page_for(&out, 152).expect("refreshed albums page");
    let new_keys: HashSet<String> = refreshed
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert!(new_keys.is_disjoint(&old_keys));
    for (_, _, scope, key, ..) in browse_arts(&out) {
        assert_eq!(scope, refreshed.2);
        assert!(
            new_keys.contains(key.as_str()),
            "stale key {}",
            key.as_str()
        );
    }
}

#[test]
fn browse_covers_are_purged_from_the_shared_store_on_sign_out_and_generation_change() {
    let covers =
        ["browse-l.one", "browse-l.two"].map(|name| source_key(&thumb_url(name, Art::Own)));
    let loaded = |id: u32| {
        let mut rig = new_rig(&[]).showing();
        quick_browse(&mut rig);
        let generation = sign_in_browse(&mut rig);
        rig.link.0.lock().unwrap().browse_art = Art::Own;
        rig.send(browse_msg(id, req(AppleBrowseView::LibraryAlbums)));
        let out = rig.until(|seen| page_for(seen, id).is_some() && browse_arts(seen).len() == 2);
        assert_eq!(browse_arts(&out).len(), 2);
        for key in &covers {
            assert!(
                rig.worker.art.store.find_source(key).is_some(),
                "cover held before cleanup: {key}"
            );
        }
        (rig, generation)
    };

    // The page's Sign out bumps the generation and drops browse covers, keeping the main list.
    let (mut rig, generation) = loaded(155);
    let main_key = source_key("https://is1-ssl.mzstatic.com/playing.jpg");
    rig.worker
        .art
        .store
        .insert(&main_key, ArtKind::Jpeg, vec![1, 2, 3]);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert_eq!(rig.worker.browse.generation, generation + 1);
    for key in &covers {
        assert_eq!(
            rig.worker.art.store.find_source(key),
            None,
            "browse cover purged on sign out: {key}"
        );
    }
    assert!(rig.worker.art.store.find_source(&main_key).is_some());

    // A helper-reported sign out purges them too.
    let (mut rig, _) = loaded(156);
    rig.send(auth(AuthState::SignedOut));
    for key in &covers {
        assert_eq!(
            rig.worker.art.store.find_source(key),
            None,
            "browse cover purged on helper sign out: {key}"
        );
    }

    // A helper replacement raises the generation and purges the old account's browse covers.
    let (mut rig, generation) = loaded(157);
    rig.send(WorkerMsg::Notice(Notice::Status(Status::Recovering)));
    assert_ne!(rig.worker.browse.generation, generation);
    for key in &covers {
        assert_eq!(
            rig.worker.art.store.find_source(key),
            None,
            "browse cover purged on generation change: {key}"
        );
    }
}

#[test]
fn an_account_switch_discards_old_bytes_and_fetches_the_new_generation_cover() {
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    let first_generation = sign_in_browse(&mut rig);
    rig.fetcher.delay.store(500, Ordering::SeqCst);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(162, req(AppleBrowseView::LibraryAlbums)));
    let first = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 162));
    assert!(browse_arts(&first).is_empty());
    let fetcher = Arc::clone(&rig.fetcher);
    rig.until(|_| fetcher.count.load(Ordering::SeqCst) == 2);
    assert!(rig.worker.art.store.is_empty());

    // Switch accounts while the first generation's two fetches are still running.
    rig.send(auth(AuthState::SignedOut));
    let second_generation = sign_in_browse(&mut rig);
    assert_ne!(second_generation, first_generation);
    rig.send(browse_msg(163, req(AppleBrowseView::LibraryAlbums)));
    let second = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 163));
    assert!(browse_arts(&second).is_empty(), "old fetches still running");
    let second_page = page_for(&second, 163).expect("new albums page");
    assert_eq!(rig.worker.art_running.len(), 2);
    assert_eq!(
        fetcher.count.load(Ordering::SeqCst),
        2,
        "the new page's covers joined the old running sources"
    );
    assert!(rig.worker.art.store.is_empty());

    // Stale completions reject old bytes and free their slots for fresh fetches.
    rig.until(|_| fetcher.count.load(Ordering::SeqCst) == 4);
    assert!(
        rig.worker.art.store.is_empty(),
        "fresh fetches are still running; old bytes were rejected"
    );
    let out = rig.until(|seen| browse_arts(seen).len() == 2);
    assert_eq!(
        fetcher.count.load(Ordering::SeqCst),
        4,
        "each source fetched once per generation"
    );
    let arts = browse_arts(&out);
    let expected_keys: HashSet<String> = second_page
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(expected_keys.len(), 2);
    for (generation, collection, scope, key, resource_id, path) in &arts {
        assert_eq!(*generation, second_generation);
        assert_eq!(collection.provider, ResourceProvider::AppleMusic);
        assert_eq!(*scope, second_page.2);
        assert!(
            expected_keys.contains(key.as_str()),
            "stale key {}",
            key.as_str()
        );
        assert!(!resource_id.is_empty());
        assert!(path.starts_with("/art/") && path.ends_with(".png"));
    }
    for name in ["browse-l.one", "browse-l.two"] {
        let key = source_key(&thumb_url(name, Art::Own));
        assert!(
            rig.worker.art.store.find_source(&key).is_some(),
            "fresh cover stored: {name}"
        );
    }
    let mut urls = fetched(&rig);
    urls.sort();
    let mut expected = vec![
        thumb_url("browse-l.one", Art::Own),
        thumb_url("browse-l.one", Art::Own),
        thumb_url("browse-l.two", Art::Own),
        thumb_url("browse-l.two", Art::Own),
    ];
    expected.sort();
    assert_eq!(urls, expected);
    rig.drain(Duration::from_millis(50));
    assert!(rig.worker.art_running.is_empty());
}

#[test]
fn delayed_browse_covers_cannot_repopulate_the_store_after_sign_out_or_generation_change() {
    for cleanup in ["page sign out", "helper replacement"] {
        let mut rig = new_rig(&[]).showing();
        quick_browse(&mut rig);
        sign_in_browse(&mut rig);
        rig.fetcher.delay.store(200, Ordering::SeqCst);
        rig.link.0.lock().unwrap().browse_art = Art::Own;
        rig.send(browse_msg(158, req(AppleBrowseView::LibraryAlbums)));
        let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 158));
        assert!(browse_arts(&out).is_empty(), "covers are still downloading");
        assert_eq!(rig.worker.art_running.len(), 2);
        assert!(rig.worker.art.store.is_empty());
        match cleanup {
            "page sign out" => {
                rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
            }
            _ => {
                rig.send(WorkerMsg::Notice(Notice::Status(Status::Recovering)));
            }
        }
        assert!(rig.worker.art.store.is_empty());
        let late = rig.drain(Duration::from_millis(500));
        assert!(browse_arts(&late).is_empty(), "{cleanup}: {late:?}");
        assert!(rig.worker.art_running.is_empty());
        assert!(
            rig.worker.art.store.is_empty(),
            "{cleanup}: old in-flight covers must not land in the store"
        );
        for name in ["browse-l.one", "browse-l.two"] {
            let key = source_key(&thumb_url(name, Art::Own));
            assert_eq!(
                rig.worker.art.store.find_source(&key),
                None,
                "{cleanup}: {name}"
            );
        }
    }
}

#[test]
fn browse_cache_bytes_charge_retained_art_refs_to_the_page_budget() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    let out = rig.browse(159, req(AppleBrowseView::LibraryAlbums));
    assert!(page_for(&out, 159).is_some());
    let collection = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibraryAlbums)
        .expect("library albums collection");
    let page = collection.pages.front().expect("cached page");
    assert_eq!(page.art_refs.len(), 2);
    let expected_refs: usize = page
        .art_refs
        .iter()
        .map(|art_ref| {
            BROWSE_ART_REF_OVERHEAD_BYTES
                + art_ref.art_key.as_str().len()
                + art_ref.resource_id.len()
                + art_ref.source.as_str().len()
                + art_ref.item.id.len()
        })
        .sum();
    assert_eq!(browse_art_refs_bytes(&page.art_refs), expected_refs);
    assert!(expected_refs > 0);
    let item_bytes = serde_json::to_vec(&page.items).expect("items encode").len();
    assert_eq!(page.bytes, item_bytes + expected_refs);
    assert_eq!(collection.bytes, page.bytes);
    assert_eq!(rig.worker.browse.total_bytes, page.bytes);
}

#[test]
fn missing_failed_or_oversized_browse_covers_leave_placeholders() {
    for (broken, size) in [(true, 0), (false, COVER_MAX_BYTES as usize + 1)] {
        let mut rig = new_rig(&[]).showing();
        quick_browse(&mut rig);
        sign_in_browse(&mut rig);
        rig.fetcher.broken.store(broken, Ordering::SeqCst);
        rig.fetcher.size.store(size, Ordering::SeqCst);
        rig.link.0.lock().unwrap().browse_art = Art::Own;
        // The next try of a broken one is far away, also on a slow computer.
        rig.worker.art_registry.retry_base = Duration::from_secs(3600);
        rig.send(browse_msg(160, req(AppleBrowseView::LibraryAlbums)));
        let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 160));
        let page = page_for(&out, 160).expect("albums page");
        assert!(page.4.iter().filter_map(item_art_key).count() == 2);
        let tries = if broken { 2 } else { 6 };
        let mut late = rig.until_rig(|rig| {
            rig.fetcher.count.load(Ordering::SeqCst) >= tries
                && rig.worker.art_running.is_empty()
                && rig.worker.art_queue.is_empty()
        });
        late.extend(rig.drain(Duration::from_millis(600)));
        assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), tries);
        assert!(browse_arts(&late).is_empty(), "{late:?}");
        assert!(rig.worker.art_running.is_empty());
        assert!(rig.worker.art_queue.is_empty());
    }
}
