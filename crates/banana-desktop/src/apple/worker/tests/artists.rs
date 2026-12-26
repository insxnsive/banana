use super::*;

/// The `(song, [(artist, name)])` credits in some output, in order.
type Credits = Vec<(String, Vec<(String, Option<String>)>)>;

fn credits(out: &[WorkerOut]) -> Credits {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::TrackArtists(pairs) => Some(pairs.clone()),
            _ => None,
        })
        .flatten()
        .map(|(song, artists)| {
            (
                song.as_str().to_owned(),
                artists
                    .iter()
                    .map(|a| {
                        (
                            a.id.as_str().to_owned(),
                            a.name.as_ref().map(|n| n.as_str().to_owned()),
                        )
                    })
                    .collect(),
            )
        })
        .collect()
}

#[test]
fn after_a_search_each_result_gets_its_artist_in_a_message_of_its_own() {
    let mut rig = new_rig(&[]);
    rig.send(search(7));
    let first = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&first)[..],
            [AppleEvent::SearchResults { query_id: 7, .. }]
        ),
        "the results are first, with no artists yet: {first:?}"
    );
    let out = rig.until(|seen| !pairs(seen).is_empty());
    assert_eq!(
        pairs(&out),
        [
            ("101".to_owned(), "a101".to_owned()),
            ("102".to_owned(), "a102".to_owned())
        ]
    );
    assert_eq!(
        rig.sent(),
        [
            "/v1/me/storefront",
            "/v1/catalog/us/search",
            "/v1/catalog/us/songs"
        ]
    );
}

#[test]
fn a_song_credited_to_two_artists_names_both_in_order_with_their_own_ids_and_names() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().duo_artists = true;
    rig.send(search(7));
    let out = rig.until(|seen| !credits(seen).is_empty());
    let duo = |id: &str| {
        (
            id.to_owned(),
            vec![
                (format!("a{id}"), Some("Loathe".to_owned())),
                (format!("b{id}"), Some("NOWHERE2RUN".to_owned())),
            ],
        )
    };
    // The first stays first, the second keeps its own id, a repeat and a resource of another type are skipped.
    assert_eq!(credits(&out), [duo("101"), duo("102")]);
}

#[test]
fn browse_rows_shown_again_name_every_credited_artist_from_memory() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().duo_artists = true;
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.send(browse_msg(1, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| !credits(seen).is_empty());
    let both = vec![
        ("a101".to_owned(), Some("Loathe".to_owned())),
        ("b101".to_owned(), Some("NOWHERE2RUN".to_owned())),
    ];
    assert_eq!(credits(&out), [("101".to_owned(), both.clone())]);
    // From the cache, the remembered credits go out whole, not cut to the first artist.
    let out = rig.send(browse_msg(2, req(AppleBrowseView::LibrarySongs)));
    assert_eq!(credits(&out), [("101".to_owned(), both)]);
}

#[test]
fn results_that_come_with_their_artist_need_no_lookup() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().search_artists = true;
    rig.send(search(7));
    let out = rig.until(|seen| !pairs(seen).is_empty());
    assert_eq!(
        pairs(&out),
        [
            ("101".to_owned(), "a101".to_owned()),
            ("102".to_owned(), "a102".to_owned())
        ]
    );
    rig.drain(Duration::from_millis(150));
    assert_eq!(rig.sent(), ["/v1/me/storefront", "/v1/catalog/us/search"]);
}

#[test]
fn twenty_five_results_ask_for_their_artists_in_two_lookups() {
    let mut rig = new_rig(&[]);
    let ids = numbered("7", 25);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    answer_search(&rig, &refs, Art::None);
    rig.send(search(7));
    let out = rig.until(|seen| pairs(seen).len() == 25);
    assert_eq!(pairs(&out).len(), 25);
    let lookups = rig.sent().iter().filter(|p| p.ends_with("/songs")).count();
    assert_eq!(lookups, 2, "20 ids at most in one lookup");
}

#[test]
fn a_lookup_for_artists_that_fails_changes_nothing_but_the_log() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().refs_status = Some(500);
    rig.send(search(7));
    let out = rig.until(|seen| {
        logs(seen)
            .iter()
            .any(|l| l.contains("artist references failed"))
    });
    assert!(pairs(&out).is_empty());
    assert!(
        matches!(events(&out)[..], [AppleEvent::SearchResults { .. }]),
        "the results stand: {out:?}"
    );
}

#[test]
fn an_artist_page_gives_the_page_first_then_the_artists_of_its_songs_then_each_picture() {
    let mut rig = new_rig(&[]).showing();
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into(), "302".into(), "303".into()];
        a.artist_art = Art::Own;
        a.duo_artists = true;
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage {
        request,
        artist,
        name,
        songs,
        albums,
        ..
    } = events(&first)[0]
    else {
        panic!("the page is first: {first:?}");
    };
    assert_eq!(
        (*request, artist.as_str(), name.as_str()),
        (9, "5765", "Test Artist")
    );
    assert_eq!(songs.len(), 2);
    let album_ids: Vec<_> = albums
        .iter()
        .map(|a| (a.id.as_str(), a.year, a.track_count))
        .collect();
    assert_eq!(
        album_ids,
        [
            ("301", Some(2021), Some(9)),
            ("302", Some(2021), Some(9)),
            ("303", Some(2021), Some(9))
        ]
    );
    assert!(
        credits(&first).is_empty(),
        "the top songs name no artists, and the page's own is not taken for all of them: {first:?}"
    );
    // 1 artist, 3 albums and 2 songs: six images. Both songs get both their artists from one lookup.
    let out = rig.until(|seen| pictures(seen).len() == 6 && credits(seen).len() == 2);
    let both = |id: &str| {
        (
            id.to_owned(),
            vec![
                (format!("a{id}"), Some("Loathe".to_owned())),
                (format!("b{id}"), Some("NOWHERE2RUN".to_owned())),
            ],
        )
    };
    assert_eq!(credits(&out), [both("201"), both("202")]);
    let mut got: Vec<_> = pictures(&out)
        .into_iter()
        .map(|(r, k, id, _)| (r, format!("{k:?}"), id))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            (9, "Album".to_owned(), "301".to_owned()),
            (9, "Album".to_owned(), "302".to_owned()),
            (9, "Album".to_owned(), "303".to_owned()),
            (9, "Artist".to_owned(), "5765".to_owned()),
            (9, "Song".to_owned(), "201".to_owned()),
            (9, "Song".to_owned(), "202".to_owned()),
        ]
    );
    assert!(
        pictures(&out)
            .iter()
            .all(|(.., path)| path.starts_with("/art/") && path.ends_with(".png"))
    );
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 6);
    // The storefront, the core read, the read of the optional views and one lookup for all the songs' artists.
    assert_eq!(
        rig.sent(),
        [
            "/v1/me/storefront",
            "/v1/catalog/us/artists/5765",
            "/v1/catalog/us/artists/5765",
            "/v1/catalog/us/songs"
        ]
    );
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        ["top-songs,full-albums", "latest-release,similar-artists"]
    );
}

#[test]
fn an_image_two_items_of_a_page_share_is_fetched_once_and_each_gets_its_picture() {
    let mut rig = new_rig(&[]).showing();
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_art = Art::Shared;
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| pictures(seen).len() == 4);
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        1,
        "one image for all four"
    );
    let paths: HashSet<_> = pictures(&out).into_iter().map(|(.., path)| path).collect();
    assert_eq!(paths.len(), 1);
    // A second visit to the same page finds the image held and reports every picture at once, with no download. Late news
    // about the image can name the first visit again, so only the second one's pictures count.
    rig.send(artist_request(10, "5765"));
    rig.until(|seen| {
        let pictures = pictures(seen);
        pictures
            .iter()
            .filter(|(request, ..)| *request == 10)
            .count()
            == 4
    });
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
}

#[test]
fn a_full_artist_page_stays_inside_the_download_caps() {
    let mut rig = new_rig(&[]).showing();
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = numbered("2", 20);
        a.artist_albums = numbered("4", 24);
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| pictures(seen).len() == 1 + 24 + 20);
    assert_eq!(pictures(&out).len(), 45);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 45);
    assert!(rig.fetcher.most.load(Ordering::SeqCst) <= MAX_BACKGROUND_ART_DOWNLOADS);
    assert!(rig.worker.art_queue.is_empty());
}

#[test]
fn an_artist_page_that_cannot_be_read_is_a_calm_failure_that_says_why() {
    for (status, want) in [
        (404, AppleArtistFailure::NotFound),
        (429, AppleArtistFailure::AppleBusy),
        (500, AppleArtistFailure::AppleUnavailable),
        (401, AppleArtistFailure::AppleUnavailable),
    ] {
        let mut rig = new_rig(&[]);
        rig.link.0.lock().unwrap().artist_status = Some(status);
        rig.send(artist_request(9, "5765"));
        let out = rig.until(|seen| !events(seen).is_empty());
        assert!(
            matches!(events(&out)[..], [AppleEvent::ArtistFailed { request: 9, failure }] if *failure == want),
            "{status}: {out:?}"
        );
        assert!(
            logs(&out).iter().any(|l| l.contains("artist failed")),
            "{status}"
        );
    }
    // The storefront read fails: still a failure that names the request.
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().storefront_status = Some(500);
    rig.send(artist_request(4, "5765"));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&out)[..],
            [AppleEvent::ArtistFailed {
                request: 4,
                failure: AppleArtistFailure::AppleUnavailable
            }]
        ),
        "{out:?}"
    );
    // After the storefront read failed, the artist itself was never asked for.
    assert!(rig.sent().iter().all(|p| !p.contains("artists")));
}

#[test]
fn a_page_for_another_artist_than_the_one_asked_for_is_a_failure_and_names_nothing() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_answers_as = Some("9999".into());
        a.artist_songs = vec!["201".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&out)[..],
            [AppleEvent::ArtistFailed {
                request: 9,
                failure: AppleArtistFailure::AppleUnavailable
            }]
        ),
        "{out:?}"
    );
    let more = rig.drain(Duration::from_millis(300));
    assert_eq!(
        artist_traffic(&more),
        0,
        "no songs, artists or pictures: {more:?}"
    );
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0);
}

#[test]
fn artist_lookups_after_a_search_leave_two_catalog_slots_free() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().hold_refs = true;
    let ids = numbered("7", 25);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    answer_search(&rig, &refs, Art::None);
    let lookups = |rig: &Rig| rig.sent().iter().filter(|p| p.ends_with("/songs")).count();
    rig.send(search(7));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::SearchResults { .. }))
    });
    wait_for_request(&mut rig, "/songs");
    rig.drain(Duration::from_millis(100));
    assert_eq!(lookups(&rig), 2, "two lookups for 25 results");
    assert_eq!(rig.worker.catalog.in_flight(), 2);
    // Another search while both wait: its results arrive, and no lookup takes a third slot.
    rig.send(search(8));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::SearchResults { query_id: 8, .. }))
    });
    rig.drain(Duration::from_millis(100));
    assert_eq!(
        lookups(&rig),
        2,
        "no more lookups while two slots are in use"
    );
    assert!(rig.worker.catalog.in_flight() <= 2);
}

#[test]
fn a_long_list_is_asked_to_its_last_song_as_the_catalog_has_room() {
    let mut rig = new_rig(&[]);
    rig.send(search(7));
    rig.until(|seen| !pairs(seen).is_empty());
    let lookups = |rig: &Rig| {
        rig.sent()
            .iter()
            .filter(|path| path.as_str() == "/v1/catalog/us/songs")
            .count()
    };
    let before = lookups(&rig);
    // Five lookups' worth of songs, with room for only two at once.
    let ids = (1000..1100)
        .map(|n| CatalogId::new(n.to_string()).unwrap())
        .collect();
    rig.worker.ask_artists(ids);
    rig.drain(Duration::from_millis(500));
    assert_eq!(lookups(&rig), before + 5);
}

#[test]
fn a_lookup_for_artists_that_fails_is_tried_once_more() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().refs_status = Some(500);
    rig.send(search(7));
    rig.until(|seen| {
        logs(seen)
            .iter()
            .any(|l| l.contains("artist references failed"))
    });
    rig.link.0.lock().unwrap().refs_status = None;
    let out = rig.drain(ARTIST_RETRY_PAUSE + Duration::from_millis(500));
    assert_eq!(pairs(&out).len(), 2, "{out:?}");
}

#[test]
fn a_queued_song_whose_lookup_named_no_artist_is_asked_again_for_the_names() {
    let mut rig = new_rig(&["101"]);
    {
        let mut answers = rig.link.0.lock().unwrap();
        answers.lookup_artists = true;
        answers.duo_artists = true;
    }
    // Only upcoming songs are looked up, so the song under test comes after the playing one.
    rig.send(load(Some(slot(1, "a1")), [Some(slot(2, "101")), None]));
    // The plain lookup gives ids only; a lookup that includes the artists follows, once.
    let both = (
        "101".to_owned(),
        vec![
            ("a101".to_owned(), Some("Loathe".to_owned())),
            ("b101".to_owned(), Some("NOWHERE2RUN".to_owned())),
        ],
    );
    let out = rig.until(|seen| credits(seen).contains(&both));
    assert!(credits(&out).contains(&both), "{out:?}");
    rig.drain(Duration::from_millis(150));
    let before = rig.sent().len();
    rig.drain(Duration::from_millis(150));
    assert_eq!(rig.sent().len(), before, "nothing is asked over and over");
}
