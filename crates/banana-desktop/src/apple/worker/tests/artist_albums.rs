use super::*;

#[test]
fn an_artist_page_gives_each_album_a_reference_that_opens_its_page_and_forgets_old_pages() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into()];
        a.artist_albums = vec!["301".into(), "302".into()];
        a.artist_latest = Some("399".into());
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage { albums, latest, .. } = events(&first)[0] else {
        panic!("the page is first: {first:?}");
    };
    let refs: Vec<ResourceRef> = albums
        .iter()
        .map(|a| a.reference.clone().expect("each album has a reference"))
        .collect();
    assert_eq!(refs.len(), 2);
    for reference in &refs {
        assert_eq!(reference.provider, ResourceProvider::AppleMusic);
        assert_eq!(reference.namespace, ResourceNamespace::Catalog);
        assert_eq!(reference.kind, ResourceKind::Album);
    }
    assert_ne!(refs[0].id, refs[1].id, "one handle per album");
    let latest = latest.as_ref().expect("a latest release");
    assert!(latest.reference.is_some(), "the latest release opens too");
    // The handle is valid for the album read: it is neither unknown nor the wrong kind.
    let out = rig.browse(
        300,
        AppleBrowseRequest {
            view: AppleBrowseView::AlbumTracks,
            detail: Some(refs[0].clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    if let Some(failure) = failure_for(&out, 300) {
        assert!(
            !matches!(
                failure.4,
                AppleBrowseFailure::NotFound | AppleBrowseFailure::InvalidRequest
            ),
            "{failure:?}"
        );
    }
    assert!(
        rig.browse_sent()
            .iter()
            .any(|(view, ..)| view == "catalogAlbumTracks"),
        "{:?} {out:?}",
        rig.browse_sent()
    );
    // A reference of an album page cannot open a playlist or an artist read.
    let out = rig.browse(
        301,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(refs[1].clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 301).expect("refused").4,
        AppleBrowseFailure::InvalidRequest
    );
    // Only the latest pages keep their references: the first page's go after many more.
    for request in 10..30u32 {
        rig.send(artist_request(request, "5765"));
        rig.until(|seen| {
            events(seen)
                .iter()
                .any(|e| matches!(e, AppleEvent::ArtistPage { request: r, .. } if *r == request))
        });
    }
    let out = rig.browse(
        302,
        AppleBrowseRequest {
            view: AppleBrowseView::AlbumTracks,
            detail: Some(refs[0].clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 302).expect("forgotten").4,
        AppleBrowseFailure::NotFound
    );
}

#[test]
fn reading_the_same_artist_again_replaces_its_references_and_pushes_no_other_artist_out() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_latest = None;
    }
    fn first_album_ref(rig: &mut Rig, request: u32, artist: &str) -> ResourceRef {
        rig.send(artist_request(request, artist));
        let out = rig.until(|seen| {
            events(seen)
                .iter()
                .any(|e| matches!(e, AppleEvent::ArtistPage { request: r, .. } if *r == request))
        });
        events(&out)
            .into_iter()
            .find_map(|e| match e {
                AppleEvent::ArtistPage {
                    request: r, albums, ..
                } if *r == request => albums[0].reference.clone(),
                _ => None,
            })
            .expect("the page has an album reference")
    }
    fn opens(rig: &mut Rig, id: u32, reference: &ResourceRef) -> bool {
        let out = rig.browse(
            id,
            AppleBrowseRequest {
                view: AppleBrowseView::AlbumTracks,
                detail: Some(reference.clone()),
                cursor: None,
                refresh: false,
                query: None,
            },
        );
        !matches!(
            failure_for(&out, id).map(|failure| failure.4),
            Some(AppleBrowseFailure::NotFound)
        )
    }
    // Eight different artists fill every slot, the oldest first.
    let oldest = first_album_ref(&mut rig, 10, "5001");
    let mut last = oldest.clone();
    for (n, artist) in ["5002", "5003", "5004", "5005", "5006", "5007", "5008"]
        .into_iter()
        .enumerate()
    {
        last = first_album_ref(&mut rig, 11 + n as u32, artist);
    }
    // Reading the newest artist again five times must replace its own entry, not evict the oldest artist.
    let mut previous = last;
    for n in 0..5u32 {
        let fresh = first_album_ref(&mut rig, 30 + n, "5008");
        assert!(
            !opens(&mut rig, 100 + n, &previous),
            "the page it replaces no longer holds its references"
        );
        assert!(opens(&mut rig, 200 + n, &fresh), "the new page's work");
        previous = fresh;
    }
    assert!(
        opens(&mut rig, 300, &oldest),
        "the oldest artist keeps its references"
    );
}

#[test]
fn artist_play_caps_large_discographies_and_appends_only_new_credited_songs() {
    let mut rig = new_rig(&[]);
    start_artist_play_for_test(&mut rig);
    let mut job = rig.worker.artist_play.take().unwrap();
    let mut out = Vec::new();
    for offset in 1..=ARTIST_PLAY_MAX_ALBUM_PAGES {
        rig.worker.settle_artist_play(
            &mut job,
            Ok(ArtistPlayPage::Albums(apple_json::ArtistAlbumsPage {
                albums: vec![apple_json::ArtistRelease {
                    id: SourceId::new(offset.to_string()).unwrap(),
                    released: None,
                    single: offset == 1,
                }],
                next_offset: Some(offset as u32 * 100),
            })),
            &mut out,
        );
    }
    assert!(job.album_offset.is_none());
    assert_eq!(job.albums.front().unwrap().id.as_str(), "2");
    assert_eq!(job.albums.back().unwrap().id.as_str(), "1");
    let page = TrackPage {
        tracks: [
            artist_play_test_song("2", "Remaster", "USABC2500001", "51"),
            artist_play_test_song("3", " TOP ", "USABC2500003", "51"),
            artist_play_test_song("4", "Someone else", "USABC2500004", "52"),
            artist_play_test_song("5", "Own song", "USABC2500005", "51"),
            artist_play_test_song("6", "Another", "USABC2500006", "51"),
        ]
        .into_iter()
        .map(BrowseTrack::Catalog)
        .collect(),
        next_offset: Some(20),
        total: None,
        malformed: 0,
        unsupported: 0,
        unplayable: 0,
    };
    rig.worker
        .settle_artist_play(&mut job, Ok(ArtistPlayPage::Tracks(page)), &mut out);
    assert_eq!(job.track_offset, 20);
    assert_eq!(job.count, 3);
    assert!(
        matches!(&out[..], [WorkerOut::Event(AppleEvent::ArtistPlay { request: 77, tracks, done: false })]
        if tracks.iter().map(|track| track.title.as_str()).collect::<Vec<_>>() == ["Own song", "Another"])
    );
    out.clear();
    job.track_pages = ARTIST_PLAY_MAX_TRACK_PAGES;
    rig.worker.artist_play = Some(job);
    rig.worker.drive_artist_play(&mut out);
    assert!(matches!(
        &out[..],
        [WorkerOut::Event(AppleEvent::ArtistPlay {
            request: 77,
            done: true,
            ..
        })]
    ));
}

#[test]
fn artist_play_backs_off_for_429_and_never_follows_a_cancelled_read() {
    let mut rig = new_rig(&[]);
    start_artist_play_for_test(&mut rig);
    rig.hold_browse();
    rig.script_browse([BrowseReply::Status(429)]);
    rig.worker.poll(&mut Vec::new());
    assert_eq!(rig.browse_sent().len(), 1);
    assert!(rig.release_one_browse());
    let mut out = Vec::new();
    let until = Instant::now() + PATIENCE;
    while rig.worker.artist_play_read.is_some() {
        assert!(Instant::now() < until);
        rig.worker.poll(&mut out);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(rig.worker.artist_play.as_ref().unwrap().retries, 1);
    assert!(rig.worker.artist_play_ready > rig.worker.now());
    rig.worker.poll(&mut out);
    assert_eq!(rig.browse_sent().len(), 1);
    rig.worker.artist_play_ready = Duration::ZERO;
    rig.worker.poll(&mut out);
    assert_eq!(rig.browse_sent().len(), 2);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::CancelArtistPlay]));
    assert!(rig.release_one_browse());
    assert!(
        rig.drain(Duration::from_millis(300))
            .iter()
            .all(|event| !matches!(event, WorkerOut::Event(AppleEvent::ArtistPlay { .. })))
    );
    assert_eq!(rig.browse_sent().len(), 2);
}

#[test]
fn artist_play_checks_missing_album_credits_and_keeps_confirmed_tracks_on_lookup_failure() {
    for status in [None, Some(403), Some(429)] {
        let mut rig = new_rig(&[]);
        start_artist_play_for_test(&mut rig);
        let mut job = rig.worker.artist_play.take().unwrap();
        job.artist = CatalogId::new("a71").unwrap();
        job.album_offset = None;
        let mut matching = artist_play_test_song("71", "Matching", "USABC2500071", "a71");
        matching.artists.clear();
        matching.artist = None;
        let mut foreign = artist_play_test_song("72", "Foreign", "USABC2500072", "a72");
        foreign.artists.clear();
        foreign.artist = None;
        let credited = artist_play_test_song("73", "Credited", "USABC2500073", "a71");
        let page = TrackPage {
            tracks: [matching, credited, foreign]
                .into_iter()
                .map(BrowseTrack::Catalog)
                .collect(),
            next_offset: None,
            total: None,
            unplayable: 0,
            unsupported: 0,
            malformed: 0,
        };
        let mut out = Vec::new();
        rig.worker
            .settle_artist_play(&mut job, Ok(ArtistPlayPage::Tracks(page)), &mut out);
        assert!(
            out.is_empty(),
            "wait for the credit lookup before appending"
        );
        rig.worker.artist_play = Some(job);
        rig.link.0.lock().unwrap().refs_status = status;
        if status == Some(429) {
            let until = Instant::now() + PATIENCE;
            while rig.worker.artist_play.as_ref().unwrap().retries == 0 {
                assert!(Instant::now() < until);
                rig.worker.poll(&mut out);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(out.is_empty());
            assert!(rig.worker.artist_play_ready > rig.worker.now());
            rig.link.0.lock().unwrap().refs_status = None;
            rig.worker.artist_play_ready = Duration::ZERO;
        }
        let out = rig.until(|events| {
            events.iter().any(|event| {
                matches!(
                    event,
                    WorkerOut::Event(AppleEvent::ArtistPlay {
                        request: 77,
                        done: true,
                        ..
                    })
                )
            })
        });
        let appended: Vec<_> = out
            .iter()
            .filter_map(|event| match event {
                WorkerOut::Event(AppleEvent::ArtistPlay { tracks, .. }) => Some(tracks),
                _ => None,
            })
            .flatten()
            .map(|track| track.title.as_str())
            .collect();
        if status == Some(403) {
            assert_eq!(appended, ["Credited"]);
        } else {
            assert_eq!(appended, ["Matching", "Credited"]);
        }
    }
}

/// Opens the artist page of 5765 and returns the reference its singles are read with.
fn singles_of(rig: &mut Rig, request: u32) -> ResourceRef {
    rig.send(artist_request(request, "5765"));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::ArtistPage { .. }))
    });
    events(&out)
        .into_iter()
        .find_map(|e| match e {
            AppleEvent::ArtistPage { singles, .. } => singles.as_deref().cloned(),
            _ => None,
        })
        .expect("the page names its singles")
}

fn singles_request(detail: &ResourceRef, cursor: Option<String>) -> AppleBrowseRequest {
    AppleBrowseRequest {
        detail: Some(detail.clone()),
        cursor,
        ..req(AppleBrowseView::ArtistSingles)
    }
}

#[test]
fn singles_are_read_only_when_asked_for_a_page_at_a_time_and_open_as_albums() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().artist_singles = numbered("6", 30);
    let singles = singles_of(&mut rig, 9);
    assert_eq!(singles.namespace, ResourceNamespace::Catalog);
    assert_eq!(singles.kind, ResourceKind::Artist);
    assert!(
        rig.link.0.lock().unwrap().artist_singles_sent.is_empty(),
        "the artist page itself reads no singles"
    );
    let out = rig.browse(300, singles_request(&singles, None));
    let page = page_for(&out, 300).expect("the first singles");
    assert_eq!(page.4.len(), 25);
    let AppleBrowseItem::Card(card) = &page.4[0] else {
        panic!("a card: {:?}", page.4[0]);
    };
    assert_eq!(card.reference.kind, ResourceKind::Album);
    assert_eq!(card.year, Some(2023));
    assert_eq!(card.subtitle.as_deref(), Some("Test Artist"));
    assert!(card.catalog_id.is_some(), "the page tells releases apart");
    let single = card.reference.clone();
    let cursor = page.5.clone().expect("there are more");
    let out = rig.browse(301, singles_request(&singles, Some(cursor)));
    let page = page_for(&out, 301).expect("the rest");
    assert_eq!((page.4.len(), page.5.is_none()), (5, true));
    assert_eq!(rig.link.0.lock().unwrap().artist_singles_sent, [0, 25]);
    // Asked for again, they come from memory.
    let out = rig.browse(302, singles_request(&singles, None));
    assert!(page_for(&out, 302).is_some());
    assert_eq!(rig.link.0.lock().unwrap().artist_singles_sent, [0, 25]);
    // The reference opens singles only, and a single opens as an album.
    let mut wrong = singles_request(&singles, None);
    wrong.view = AppleBrowseView::ArtistAlbums;
    let out = rig.browse(303, wrong);
    assert_eq!(
        failure_for(&out, 303).expect("refused").4,
        AppleBrowseFailure::InvalidRequest
    );
    rig.browse(
        304,
        AppleBrowseRequest {
            detail: Some(single),
            ..req(AppleBrowseView::AlbumTracks)
        },
    );
    assert!(
        rig.browse_sent()
            .iter()
            .any(|(view, ..)| view == "catalogAlbumTracks")
    );
}

#[test]
fn an_artist_without_singles_has_an_empty_list_and_not_a_failure() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    let singles = singles_of(&mut rig, 9);
    let out = rig.browse(300, singles_request(&singles, None));
    let page = page_for(&out, 300).expect("an empty page");
    assert!(page.4.is_empty());
    assert_eq!(page.5, None);
    assert_eq!(rig.link.0.lock().unwrap().artist_singles_sent, [0]);
}
