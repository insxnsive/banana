use super::*;

fn search_req(query: &str) -> AppleBrowseRequest {
    AppleBrowseRequest {
        query: Some(query.to_owned()),
        ..req(AppleBrowseView::Search)
    }
}

fn search_terms(rig: &Rig) -> Vec<(String, u8)> {
    rig.link.0.lock().unwrap().search_all_sent.clone()
}

fn shelves(items: &[AppleBrowseItem]) -> Vec<&AppleBrowseShelf> {
    items
        .iter()
        .map(|item| match item {
            AppleBrowseItem::Shelf(shelf) => shelf,
            other => panic!("a search page holds only shelves: {other:?}"),
        })
        .collect()
}

fn cards(shelf: &AppleBrowseShelf) -> Vec<&AppleBrowseCard> {
    shelf
        .items
        .iter()
        .map(|item| match item {
            AppleBrowseItem::Card(card) => card,
            other => panic!("expected a card: {other:?}"),
        })
        .collect()
}

#[test]
fn a_catalog_search_gives_four_typed_shelves_in_order_with_covers() {
    let mut rig = new_rig(&[]).showing();
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    let out = rig.browse(500, search_req("  His   World "));
    let page = page_for(&out, 500).expect("a search page");
    assert_eq!(page.3.view, AppleBrowseView::Search);
    assert_eq!(page.5, None, "one page: no cursor");
    // Apple is asked once, for every kind, with the normalized term and 15 per kind.
    assert_eq!(
        search_terms(&rig),
        [("his world".to_string(), apple_json::SEARCH_LIMIT)]
    );
    let shelves = shelves(&page.4);
    assert_eq!(
        shelves.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(),
        ["Songs", "Artists", "Albums", "Playlists"]
    );
    for shelf in &shelves {
        assert_eq!(
            (shelf.reference.namespace, shelf.reference.kind),
            (ResourceNamespace::Catalog, ResourceKind::Shelf)
        );
    }
    // Songs: playable catalog rows in Apple's order, each with its cover key.
    let rows: Vec<&AppleBrowseSongRow> = shelves[0]
        .items
        .iter()
        .map(|item| match item {
            AppleBrowseItem::Song(row) => row,
            other => panic!("expected a song row: {other:?}"),
        })
        .collect();
    assert_eq!(
        rows.iter().map(|row| row.position).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(
        rows.iter()
            .map(|row| row.track.identity.clone())
            .collect::<Vec<_>>(),
        ["901", "902", "903"].map(|id| TrackIdentity::Catalog(CatalogId::new(id).unwrap()))
    );
    assert!(
        rows.iter()
            .all(|row| row.availability == AppleRowAvailability::Playable && row.art_key.is_some())
    );
    // Apple's release year rides on the song row, and a song without a date has none.
    assert_eq!(
        rows.iter().map(|row| row.year).collect::<Vec<_>>(),
        [Some(2012), None, None]
    );
    // Artists: catalog artist identities with their catalog id; one without Apple artwork has no cover key.
    let artists = cards(shelves[1]);
    assert_eq!(
        artists
            .iter()
            .map(|c| (
                c.reference.kind,
                c.reference.namespace,
                c.title.as_str(),
                c.catalog_id.as_deref(),
                c.art_key.is_some()
            ))
            .collect::<Vec<_>>(),
        [
            (
                ResourceKind::Artist,
                ResourceNamespace::Catalog,
                "Crush 40",
                Some("4466387"),
                true
            ),
            (
                ResourceKind::Artist,
                ResourceNamespace::Catalog,
                "Crushed",
                Some("4466388"),
                false
            ),
        ]
    );
    // Albums: artist as subtitle, a real year only when Apple's date is usable; the nameless album is dropped.
    let albums = cards(shelves[2]);
    assert_eq!(
        albums
            .iter()
            .map(|c| (
                c.title.as_str(),
                c.subtitle.as_deref(),
                c.year,
                c.track_count,
                c.catalog_id.as_deref()
            ))
            .collect::<Vec<_>>(),
        [
            (
                "Gotta Go Fast",
                Some("NateWantsToBattle"),
                Some(2016),
                Some(12),
                Some("1105573547")
            ),
            ("Undated", Some("Someone"), None, None, Some("1105573548")),
        ]
    );
    // Playlists: curator as subtitle, no made-up count, the stable catalog id.
    let playlists = cards(shelves[3]);
    assert_eq!(
        playlists
            .iter()
            .map(|c| (
                c.reference.kind,
                c.title.as_str(),
                c.subtitle.as_deref(),
                c.track_count,
                c.catalog_id.as_deref()
            ))
            .collect::<Vec<_>>(),
        [(
            ResourceKind::Playlist,
            "Sonic Essentials",
            Some("Apple Music Gaming"),
            None,
            Some("pl.2b0e6e332fdf4b7a91164da3162127b5")
        )]
    );
    // Covers follow for every item with a key: 3 songs, 1 artist, 2 albums and 1 playlist, each under its own row key
    // or card reference.
    let wanted: HashSet<(String, String)> = page
        .4
        .iter()
        .flat_map(|item| match item {
            AppleBrowseItem::Shelf(shelf) => shelf.items.clone(),
            other => vec![other.clone()],
        })
        .filter_map(|item| {
            Some((
                item_art_key(&item)?.as_str().to_owned(),
                item_resource_id(&item)?,
            ))
        })
        .collect();
    assert_eq!(wanted.len(), 7);
    let arts = rig.until(|seen| browse_arts(seen).len() >= 7);
    let got: HashSet<(String, String)> = browse_arts(&arts)
        .into_iter()
        .map(|(_, _, _, key, resource, _)| (key.as_str().to_owned(), resource))
        .collect();
    assert_eq!(got, wanted);

    // An album card opens its album page; an artist card and a shelf are identities only.
    let album_ref = albums[0].reference.clone();
    let out = rig.browse(
        501,
        AppleBrowseRequest {
            detail: Some(album_ref),
            ..req(AppleBrowseView::AlbumTracks)
        },
    );
    assert!(page_for(&out, 501).is_some(), "{out:?}");
    let artist_ref = artists[0].reference.clone();
    let out = rig.browse(
        502,
        AppleBrowseRequest {
            detail: Some(artist_ref),
            ..req(AppleBrowseView::ArtistAlbums)
        },
    );
    assert_eq!(
        failure_for(&out, 502).map(|f| f.4),
        Some(AppleBrowseFailure::InvalidRequest)
    );
    let shelf_ref = shelves[0].reference.clone();
    let out = rig.browse(
        503,
        AppleBrowseRequest {
            detail: Some(shelf_ref),
            ..req(AppleBrowseView::Recommendations)
        },
    );
    assert_eq!(
        failure_for(&out, 503).map(|f| f.4),
        Some(AppleBrowseFailure::InvalidRequest)
    );
}

#[test]
fn a_search_key_is_trimmed_collapsed_lowercased_and_bounded() {
    assert_eq!(search_key("  His \t World\n "), "his world");
    assert_eq!(search_key("CRUSH 40"), search_key("crush   40"));
    // `İ` (2 bytes) lowercases to 3 bytes; a full-length query still gives a key Apple's bound accepts.
    let long = "İ".repeat(banana_ipc::MAX_APPLE_SEARCH_QUERY_BYTES / 2);
    let key = search_key(&long);
    assert!(key.len() <= banana_ipc::MAX_APPLE_SEARCH_QUERY_BYTES);
    assert!(!key.is_empty() && key.chars().all(|c| !c.is_control()));
}

#[test]
fn search_is_enabled_for_a_connected_account_and_refuses_bad_requests() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    // Before sign-in: not connected.
    let out = rig.browse(530, search_req("crush"));
    assert_eq!(
        failure_for(&out, 530).map(|f| f.4),
        Some(AppleBrowseFailure::NotConnected)
    );
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| states(seen).iter().any(|(_, enabled)| enabled.search));
    assert!(states(&out).iter().any(|(_, enabled)| enabled.search));
    for (id, request) in [
        (531, req(AppleBrowseView::Search)),
        (532, search_req("   ")),
        (
            533,
            search_req(&"x".repeat(banana_ipc::MAX_APPLE_SEARCH_QUERY_BYTES + 1)),
        ),
        (
            534,
            AppleBrowseRequest {
                query: Some("crush".into()),
                ..req(AppleBrowseView::LibrarySongs)
            },
        ),
    ] {
        let out = rig.browse(id, request);
        assert_eq!(
            failure_for(&out, id).map(|f| f.4),
            Some(AppleBrowseFailure::InvalidRequest),
            "{id}"
        );
    }
    assert!(
        search_terms(&rig).is_empty(),
        "nothing invalid reached Apple"
    );
}

#[test]
fn a_repeated_search_comes_from_cache_and_an_older_waiting_search_is_never_sent() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    assert!(page_for(&rig.browse(510, search_req("crush")), 510).is_some());
    // The same normalized term is answered from the cache without asking Apple.
    let out = rig.browse(511, search_req("  CRUSH "));
    assert!(page_for(&out, 511).is_some());
    assert_eq!(search_terms(&rig).len(), 1);
    // Earlier reads end first, so both slots are free.
    let end = Instant::now() + PATIENCE;
    while rig.worker.catalog.in_flight() > 0 {
        assert!(Instant::now() < end, "the slots are still taken");
        rig.drain(Duration::from_millis(5));
    }
    // Fast typing: two reads go out, the third waits; a fourth term replaces the waiting one, which is answered stale
    // and never sent.
    rig.link.0.lock().unwrap().hold_search = true;
    let out = rig.send(WorkerMsg::Requests(
        [(520, "a"), (521, "ab"), (522, "abc"), (523, "abcd")]
            .into_iter()
            .map(|(id, term)| AppleRequest::Browse {
                id,
                request: search_req(term),
            })
            .collect(),
    ));
    assert_eq!(
        failure_for(&out, 522).map(|f| f.4),
        Some(AppleBrowseFailure::Stale)
    );
    assert_eq!(
        search_terms(&rig)
            .into_iter()
            .map(|(term, _)| term)
            .collect::<Vec<_>>(),
        ["crush", "a", "ab"]
    );
    rig.release_search();
    let out = rig.until(|seen| {
        [520, 521, 523]
            .iter()
            .all(|id| page_for(seen, *id).is_some())
    });
    assert!(failure_for(&out, 522).is_none(), "answered once");
    assert_eq!(
        search_terms(&rig)
            .into_iter()
            .map(|(term, _)| term)
            .collect::<Vec<_>>(),
        ["crush", "a", "ab", "abcd"]
    );
}

#[test]
fn an_empty_phrase_search_tries_the_same_seed_in_either_word_order() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    for (id, term) in [(550, "runaway kanye"), (551, "kanye runaway")] {
        rig.link.0.lock().unwrap().search_all_replies = [BrowseReply::EmptySearch].into();
        let out = rig.browse(id, search_req(term));
        assert_eq!(
            shelves(&page_for(&out, id).expect("fallback page").4).len(),
            4
        );
        assert!(page_for(&rig.browse(id + 10, search_req(term)), id + 10).is_some());
    }
    assert_eq!(
        search_terms(&rig)
            .into_iter()
            .map(|(term, _)| term)
            .collect::<Vec<_>>(),
        ["runaway kanye", "runaway", "kanye runaway", "runaway"]
    );
}

#[test]
fn a_search_too_large_asks_for_fewer_and_a_rate_limit_backs_off_then_says_busy() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.search_all_replies = [BrowseReply::TooLarge, BrowseReply::TooLarge].into();
    }
    let out = rig.browse(540, search_req("his world"));
    assert!(page_for(&out, 540).is_some(), "{out:?}");
    assert_eq!(
        search_terms(&rig)
            .into_iter()
            .map(|(_, limit)| limit)
            .collect::<Vec<_>>(),
        [15, 10, 5]
    );
    // A rate limit is retried with backoff, then reported as busy: no loop, nothing else asked.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().search_all_replies = [BrowseReply::Status(429); 6].into();
    let out = rig.browse(541, search_req("his world"));
    assert_eq!(
        failure_for(&out, 541).map(|f| f.4),
        Some(AppleBrowseFailure::Busy)
    );
    let attempts = search_terms(&rig).len();
    assert!((2..=3).contains(&attempts), "bounded retries: {attempts}");
    // Nothing found is an honest empty page, not a failure.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().search_all_empty = true;
    let out = rig.browse(542, search_req("zzzz"));
    let page = page_for(&out, 542).expect("an empty page");
    assert!(page.4.is_empty());
    // An answer of the wrong shape is malformed after the smaller asks.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().search_all_replies = [BrowseReply::Malformed; 4].into();
    let out = rig.browse(543, search_req("his world"));
    assert_eq!(
        failure_for(&out, 543).map(|f| f.4),
        Some(AppleBrowseFailure::Malformed)
    );
}
