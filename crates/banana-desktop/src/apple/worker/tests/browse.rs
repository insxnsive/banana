use super::*;

#[test]
fn browse_rows_name_their_artists_so_a_played_home_song_links_to_its_artist_page() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    let lookups = |rig: &Rig| {
        rig.sent()
            .iter()
            .filter(|path| path.as_str() == "/v1/catalog/us/songs")
            .count()
    };

    // A page with one playable catalog row and one upload: only the playable row is looked up, after the page.
    rig.send(browse_msg(1, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| !pairs(seen).is_empty());
    let page_at = out
        .iter()
        .position(|o| matches!(o, WorkerOut::Event(AppleEvent::BrowsePage { id: 1, .. })))
        .expect("the page");
    let links_at = out
        .iter()
        .position(|o| matches!(o, WorkerOut::Event(AppleEvent::TrackArtists(_))))
        .expect("the links");
    assert!(
        page_at < links_at,
        "the page goes first, so the host lists the song"
    );
    assert_eq!(pairs(&out), [("101".to_string(), "a101".to_string())]);
    assert_eq!(lookups(&rig), 1);

    // The same page shown again comes from the cache and names its artist at once, with no second lookup.
    let out = rig.send(browse_msg(2, req(AppleBrowseView::LibrarySongs)));
    assert!(page_for(&out, 2).is_some(), "{out:?}");
    assert_eq!(pairs(&out), [("101".to_string(), "a101".to_string())]);
    rig.drain(Duration::from_millis(50));
    assert_eq!(lookups(&rig), 1);

    // A new account forgets the links: the next page asks again.
    rig.send(auth(AuthState::SignedOut));
    sign_in_browse(&mut rig);
    rig.send(browse_msg(3, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| !pairs(seen).is_empty());
    assert_eq!(pairs(&out), [("101".to_string(), "a101".to_string())]);
    assert_eq!(lookups(&rig), 2);
}

#[test]
fn a_failed_browse_artist_lookup_is_asked_again_when_the_page_shows_again() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().refs_status = Some(500);
    rig.send(browse_msg(1, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| {
        logs(seen)
            .iter()
            .any(|l| l.contains("artist references failed"))
    });
    assert!(pairs(&out).is_empty());
    rig.link.0.lock().unwrap().refs_status = None;
    rig.send(browse_msg(2, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| !pairs(seen).is_empty());
    assert_eq!(pairs(&out), [("101".to_string(), "a101".to_string())]);
}

#[test]
fn a_browse_page_and_its_next_page_cross_the_worker_once_with_opaque_handles() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    assert_eq!(generation, 1);

    rig.send(browse_msg(1, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 1));
    let page = page_for(&out, 1).expect("the first page");
    assert_eq!(page.1, generation);
    assert_eq!(page.3.view, AppleBrowseView::LibrarySongs);
    assert_eq!(page.3.detail, None);
    assert_eq!(page.4.len(), 2);
    let AppleBrowseItem::Song(first) = &page.4[0] else {
        panic!("first row is a song: {:?}", page.4[0]);
    };
    assert_eq!(first.availability, AppleRowAvailability::Playable);
    assert_eq!(first.track.title.as_str(), "Mapped One");
    assert!(matches!(&first.track.identity, TrackIdentity::Catalog(id) if id.as_str() == "101"));
    let AppleBrowseItem::Song(second) = &page.4[1] else {
        panic!("second row is a song");
    };
    assert_eq!(second.availability, AppleRowAvailability::UploadOnly);
    assert!(matches!(
        second.track.identity,
        TrackIdentity::LibraryUpload(_)
    ));
    let cursor = page.5.clone().expect("next cursor");
    assert!(cursor.len() <= banana_ipc::MAX_APPLE_BROWSE_HANDLE_BYTES);
    assert!(cursor.bytes().all(|b| b.is_ascii_alphanumeric()));
    // Nothing the page receives contains an upstream URL, path or raw body.
    let wire = serde_json::to_string(&page.4).unwrap();
    assert!(!wire.contains("http") && !wire.contains("/v1/"));
    assert_eq!(rig.browse_sent(), [("librarySongs".to_string(), 25, 0)]);

    // Load more: the opaque cursor resolves in the worker to the approved next page of this collection.
    let next_request = AppleBrowseRequest {
        view: AppleBrowseView::LibrarySongs,
        detail: None,
        cursor: Some(cursor.clone()),
        refresh: false,
        query: None,
    };
    rig.send(browse_msg(2, next_request.clone()));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 2));
    let next = page_for(&out, 2).expect("the next page");
    assert_eq!(next.1, generation);
    assert_eq!(next.4.len(), 1);
    let AppleBrowseItem::Song(row) = &next.4[0] else {
        panic!("next page row");
    };
    assert_eq!(row.track.title.as_str(), "Mapped Two");
    assert_eq!(
        rig.browse_sent(),
        [
            ("librarySongs".to_string(), 25, 0),
            ("librarySongs".to_string(), 25, 25)
        ]
    );
    // The cursor is one-shot: a repeated cursor is refused without another upstream read.
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(3, next_request);
    let failure = failure_for(&out, 3).expect("repeated cursor refused");
    assert_eq!(failure.1, generation);
    assert_eq!(failure.2, AppleBrowseView::LibrarySongs);
    assert_eq!(failure.4, AppleBrowseFailure::InvalidRequest);
    assert_eq!(rig.browse_sent().len(), sent_before);

    // A plain first-page request is served from the warm cache without fetching again, and hands out a fresh
    // load-more handle because the original one was used.
    let out = rig.browse(4, req(AppleBrowseView::LibrarySongs));
    let cached = page_for(&out, 4).expect("cached first page");
    assert_eq!(cached.2, page.2);
    assert_eq!(cached.4.len(), 2);
    assert_eq!(rig.browse_sent().len(), sent_before);
    let fresh_cursor = cached.5.clone().expect("fresh load-more handle");
    assert_ne!(fresh_cursor, cursor);
    // The second page is already cached: the returned cursor serves that cached page again without another read or
    // a duplicate record at offset 25.
    let out = rig.browse(
        5,
        AppleBrowseRequest {
            cursor: Some(fresh_cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    let served = page_for(&out, 5).expect("cached successor page");
    assert_eq!(served.4.len(), 1);
    assert_eq!(
        served.2, next.2,
        "the cached second page record and scope are reused"
    );
    assert_eq!(
        rig.browse_sent().len(),
        sent_before,
        "no second read for a cached successor"
    );
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("library songs collection");
    assert_eq!(
        songs
            .pages
            .iter()
            .map(|page| page.offset)
            .collect::<Vec<_>>(),
        [0, 25]
    );
}

#[test]
fn genres_cards_open_their_most_played_chart_and_a_global_chart_needs_no_detail() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);

    let out = rig.browse(1, req(AppleBrowseView::Genres));
    let page = page_for(&out, 1).expect("genres page");
    assert_eq!(page.1, generation);
    assert_eq!(page.3.view, AppleBrowseView::Genres);
    assert_eq!(page.4.len(), 2);
    let AppleBrowseItem::Card(pop) = &page.4[0] else {
        panic!("first genre card: {:?}", page.4[0]);
    };
    assert_eq!(pop.title, "Pop");
    assert_eq!(pop.reference.namespace, ResourceNamespace::Catalog);
    assert_eq!(pop.reference.kind, ResourceKind::Genre);
    assert!(pop.reference.id.starts_with('d'));
    assert_eq!(pop.subtitle, None);
    assert_eq!(pop.art_key, None);
    let AppleBrowseItem::Card(rock) = &page.4[1] else {
        panic!("second genre card");
    };
    assert_eq!(rock.title, "Rock");

    // Opening the Pop genre card reads the storefront chart for genre 14 through the opaque genre reference.
    let mut chart_request = req(AppleBrowseView::Charts);
    chart_request.detail = Some(pop.reference.clone());
    let out = rig.browse(2, chart_request.clone());
    let chart = page_for(&out, 2).expect("genre chart page");
    assert_eq!(chart.3.view, AppleBrowseView::Charts);
    assert_eq!(chart.3.detail.as_ref(), Some(&pop.reference));
    let AppleBrowseItem::Song(row) = &chart.4[0] else {
        panic!("chart song row");
    };
    assert_eq!(row.track.title.as_str(), "Pop Chart Song");
    assert_eq!(row.availability, AppleRowAvailability::Playable);
    assert_eq!(
        rig.browse_sent(),
        [("genres".to_string(), 20, 0), ("charts".to_string(), 25, 0),]
    );

    // The global chart has no detail and reads the most-played chart without a genre.
    let out = rig.browse(3, req(AppleBrowseView::Charts));
    let global = page_for(&out, 3).expect("global chart page");
    assert_eq!(global.3.detail, None);
    let AppleBrowseItem::Song(row) = &global.4[0] else {
        panic!("global chart song row");
    };
    assert_eq!(row.track.title.as_str(), "Global Chart Song");
    assert_eq!(rig.browse_sent()[2], ("charts".to_string(), 25, 0));

    // A chart request naming an album handle instead of a genre handle is refused as invalid.
    let mut bad = req(AppleBrowseView::Charts);
    bad.detail = Some(detail_ref(
        ResourceNamespace::Catalog,
        ResourceKind::Album,
        "d1",
    ));
    let out = rig.browse(4, bad);
    assert_eq!(
        failure_for(&out, 4).expect("invalid chart detail").4,
        AppleBrowseFailure::InvalidRequest
    );
}

#[test]
fn recommendations_shelves_and_recent_cards_open_through_opaque_references() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);

    let out = rig.browse(90, req(AppleBrowseView::Recommendations));
    let page = page_for(&out, 90).expect("recommendations page");
    assert_eq!(page.3.view, AppleBrowseView::Recommendations);
    assert_eq!(rig.browse_sent(), [("recommendations".to_string(), 2, 0)]);
    let AppleBrowseItem::Shelf(shelf) = &page.4[0] else {
        panic!("a recommendation shelf");
    };
    assert_eq!(shelf.title, "Top Picks");
    assert!(shelf.reference.id.len() <= banana_ipc::MAX_APPLE_BROWSE_HANDLE_BYTES);
    assert!(!shelf.reference.id.contains("rec.one"));
    assert_eq!(shelf.reference.provider, ResourceProvider::AppleMusic);
    assert_eq!(shelf.reference.namespace, ResourceNamespace::Catalog);
    assert_eq!(shelf.reference.kind, ResourceKind::Shelf);
    assert!(shelf.items.len() == 3);
    assert!(matches!(&shelf.items[0], AppleBrowseItem::Card(card)
        if card.reference.provider == ResourceProvider::AppleMusic
            && card.reference.namespace == ResourceNamespace::Catalog
            && card.reference.kind == ResourceKind::Playlist
            && card.title == "Road Trip"
            && card.catalog_id.as_deref() == Some("pl.1")));
    assert!(matches!(&shelf.items[1], AppleBrowseItem::Card(card)
        if card.reference.namespace == ResourceNamespace::Catalog
            && card.reference.kind == ResourceKind::Album
            && card.catalog_id.is_none()));
    assert!(matches!(&shelf.items[2], AppleBrowseItem::Song(row)
        if row.availability == AppleRowAvailability::Playable && row.track.title.as_str() == "Song One"));
    let cursor = page.5.clone().expect("more recommendation groups");

    // See all for a shelf: the same view with the shelf's typed reference.
    let out = rig.browse(
        91,
        AppleBrowseRequest {
            view: AppleBrowseView::Recommendations,
            detail: Some(shelf.reference.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let contents = page_for(&out, 91).expect("shelf contents");
    assert_eq!(contents.3.detail.as_ref(), Some(&shelf.reference));
    assert_eq!(contents.4.len(), 2);
    assert!(
        matches!(&contents.4[0], AppleBrowseItem::Song(row) if row.track.title.as_str() == "Shelf Song")
    );
    assert!(matches!(&contents.4[1], AppleBrowseItem::Card(card) if card.title == "Second"));
    assert!(
        rig.browse_sent()
            .contains(&("recommendationContents".to_string(), 10, 0))
    );

    let out = rig.browse(
        92,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::Recommendations)
        },
    );
    let more = page_for(&out, 92).expect("second recommendations page");
    assert!(matches!(&more.4[0], AppleBrowseItem::Shelf(shelf) if shelf.title == "More for You"));
    assert!(
        rig.browse_sent()
            .contains(&("recommendations".to_string(), 2, 2))
    );

    // Favorites are one read of the helper, paged like any track list.
    let out = rig.browse(93, req(AppleBrowseView::Favorites));
    let favorites = page_for(&out, 93).expect("favorites page");
    assert_eq!(favorites.4.len(), 1);
    assert!(
        rig.browse_sent()
            .contains(&("favoriteTracks".to_string(), 100, 0))
    );

    // Recent returns typed album and playlist cards; each card's reference opens its own detail view.
    let out = rig.browse(94, req(AppleBrowseView::Recent));
    let recent = page_for(&out, 94).expect("recent page");
    let album_ref = match &recent.4[0] {
        AppleBrowseItem::Card(card) => {
            assert_eq!(card.reference.namespace, ResourceNamespace::Catalog);
            assert_eq!(card.reference.kind, ResourceKind::Album);
            assert_eq!(card.title, "Recent Album");
            assert_eq!(card.track_count, Some(12));
            assert_eq!(card.art_key, None);
            card.reference.clone()
        }
        other => panic!("album card: {other:?}"),
    };
    let playlist_ref = match &recent.4[1] {
        AppleBrowseItem::Card(card) => {
            assert_eq!(card.reference.namespace, ResourceNamespace::Library);
            assert_eq!(card.reference.kind, ResourceKind::Playlist);
            card.reference.clone()
        }
        other => panic!("playlist card: {other:?}"),
    };
    let out = rig.browse(
        95,
        AppleBrowseRequest {
            view: AppleBrowseView::AlbumTracks,
            detail: Some(album_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let album_tracks = page_for(&out, 95).expect("catalog album tracks");
    assert_eq!(album_tracks.3.detail.as_ref(), Some(&album_ref));
    assert!(
        matches!(&album_tracks.4[0], AppleBrowseItem::Song(row) if row.track.title.as_str() == "Catalog Track")
    );
    assert!(
        rig.browse_sent()
            .contains(&("catalogAlbumTracks".to_string(), 25, 0))
    );
    // Cross-namespace with the same raw handle and kind: a library playlist handle relabelled as catalog is refused,
    // and so is another provider carrying the same handle.
    for forged in [
        ResourceRef {
            provider: ResourceProvider::AppleMusic,
            namespace: ResourceNamespace::Catalog,
            kind: ResourceKind::Playlist,
            id: playlist_ref.id.clone(),
        },
        ResourceRef {
            provider: ResourceProvider::Fixture,
            namespace: ResourceNamespace::Library,
            kind: ResourceKind::Playlist,
            id: playlist_ref.id.clone(),
        },
    ] {
        let out = rig.browse(
            960,
            AppleBrowseRequest {
                view: AppleBrowseView::PlaylistTracks,
                detail: Some(forged),
                cursor: None,
                refresh: false,
                query: None,
            },
        );
        assert_eq!(
            failure_for(&out, 960).expect("forged reference refused").4,
            AppleBrowseFailure::InvalidRequest
        );
    }
    // Cross-resource: an album reference cannot open playlist tracks.
    let out = rig.browse(
        96,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(album_ref),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 96).expect("cross-resource refused").4,
        AppleBrowseFailure::InvalidRequest
    );
    // A library playlist card opens its library playlist tracks.
    let out = rig.browse(
        97,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(playlist_ref),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let tracks = page_for(&out, 97).expect("library playlist tracks");
    assert!(
        matches!(&tracks.4[0], AppleBrowseItem::Song(row) if row.track.title.as_str() == "Other playlist track")
    );
    assert!(
        rig.browse_sent()
            .contains(&("libraryPlaylistTracks".to_string(), 25, 0))
    );
    // An unknown or expired reference is NotFound.
    let out = rig.browse(
        98,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(detail_ref(
                ResourceNamespace::Library,
                ResourceKind::Playlist,
                "d999",
            )),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 98).expect("unknown reference").4,
        AppleBrowseFailure::NotFound
    );
    assert_eq!(generation, 1);
}

#[test]
fn library_albums_artists_and_artist_albums_open_through_typed_references() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    let card = |items: &[AppleBrowseItem], index: usize| -> AppleBrowseCard {
        match &items[index] {
            AppleBrowseItem::Card(card) => card.clone(),
            other => panic!("card at {index}: {other:?}"),
        }
    };

    // Library albums: album cards with their own library namespace, paging and track counts.
    let out = rig.browse(100, req(AppleBrowseView::LibraryAlbums));
    let albums = page_for(&out, 100).expect("library albums page");
    assert_eq!(albums.1, generation);
    assert_eq!(albums.3.view, AppleBrowseView::LibraryAlbums);
    assert_eq!(rig.browse_sent(), [("libraryAlbums".to_string(), 25, 0)]);
    assert_eq!(albums.4.len(), 2);
    let first_album = card(&albums.4, 0);
    assert_eq!(first_album.title, "Library Album One");
    assert_eq!(first_album.subtitle.as_deref(), Some("Album Artist"));
    assert_eq!(first_album.track_count, Some(10));
    assert_eq!(first_album.reference.provider, ResourceProvider::AppleMusic);
    assert_eq!(first_album.reference.namespace, ResourceNamespace::Library);
    assert_eq!(first_album.reference.kind, ResourceKind::Album);
    let album_ref = first_album.reference.clone();
    let albums_cursor = albums.5.clone().expect("next albums cursor");
    let out = rig.browse(
        101,
        AppleBrowseRequest {
            cursor: Some(albums_cursor),
            ..req(AppleBrowseView::LibraryAlbums)
        },
    );
    let more_albums = page_for(&out, 101).expect("second albums page");
    assert_eq!(card(&more_albums.4, 0).title, "Library Album Three");
    assert_eq!(
        rig.browse_sent().last(),
        Some(&("libraryAlbums".to_string(), 25, 25))
    );

    // Opening a library album card reads its tracks: mapped rows playable, upload-only rows visible but unplayable.
    let out = rig.browse(
        102,
        AppleBrowseRequest {
            view: AppleBrowseView::AlbumTracks,
            detail: Some(album_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let tracks = page_for(&out, 102).expect("library album tracks");
    assert_eq!(tracks.3.detail.as_ref(), Some(&album_ref));
    assert_eq!(tracks.4.len(), 2);
    let AppleBrowseItem::Song(mapped) = &tracks.4[0] else {
        panic!("mapped album row");
    };
    assert_eq!(mapped.availability, AppleRowAvailability::Playable);
    assert_eq!(mapped.track.title.as_str(), "Mapped Album Track");
    assert!(matches!(
        mapped.track.identity,
        TrackIdentity::Catalog(ref id) if id.as_str() == "401"
    ));
    let AppleBrowseItem::Song(upload) = &tracks.4[1] else {
        panic!("upload album row");
    };
    assert_eq!(upload.availability, AppleRowAvailability::UploadOnly);
    assert_eq!(upload.track.title.as_str(), "Upload Album Track");
    assert!(matches!(
        upload.track.identity,
        TrackIdentity::LibraryUpload(_)
    ));
    assert!(
        rig.browse_sent()
            .contains(&("libraryAlbumTracks".to_string(), 25, 0))
    );

    // A library album reference cannot open artist albums.
    let out = rig.browse(
        103,
        AppleBrowseRequest {
            view: AppleBrowseView::ArtistAlbums,
            detail: Some(album_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 103).expect("cross-resource refusal").4,
        AppleBrowseFailure::InvalidRequest
    );

    // Library artists: artist cards with library artist references and bounded pages.
    let out = rig.browse(104, req(AppleBrowseView::LibraryArtists));
    let artists = page_for(&out, 104).expect("library artists page");
    assert_eq!(artists.3.view, AppleBrowseView::LibraryArtists);
    assert_eq!(
        rig.browse_sent()
            .iter()
            .filter(|sent| sent.0 == "libraryArtists")
            .cloned()
            .collect::<Vec<_>>(),
        [("libraryArtists".to_string(), 25, 0)]
    );
    assert_eq!(artists.4.len(), 2);
    let first_artist = card(&artists.4, 0);
    assert_eq!(first_artist.title, "Library Artist One");
    assert_eq!(first_artist.subtitle, None);
    assert_eq!(first_artist.track_count, None);
    assert_eq!(
        first_artist.reference.provider,
        ResourceProvider::AppleMusic
    );
    assert_eq!(first_artist.reference.namespace, ResourceNamespace::Library);
    assert_eq!(first_artist.reference.kind, ResourceKind::Artist);
    let artist_ref = first_artist.reference.clone();
    let artists_cursor = artists.5.clone().expect("next artists cursor");
    let out = rig.browse(
        105,
        AppleBrowseRequest {
            cursor: Some(artists_cursor),
            ..req(AppleBrowseView::LibraryArtists)
        },
    );
    let more_artists = page_for(&out, 105).expect("second artists page");
    assert_eq!(card(&more_artists.4, 0).title, "Library Artist Three");
    assert_eq!(
        rig.browse_sent().last(),
        Some(&("libraryArtists".to_string(), 25, 25))
    );

    // Opening an artist card lists that artist's library albums; those cards open album tracks.
    let out = rig.browse(
        106,
        AppleBrowseRequest {
            view: AppleBrowseView::ArtistAlbums,
            detail: Some(artist_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let artist_albums = page_for(&out, 106).expect("artist albums page");
    assert_eq!(artist_albums.3.view, AppleBrowseView::ArtistAlbums);
    assert_eq!(artist_albums.3.detail.as_ref(), Some(&artist_ref));
    assert_eq!(artist_albums.4.len(), 2);
    assert_eq!(card(&artist_albums.4, 0).title, "Library Album One");
    assert_eq!(
        card(&artist_albums.4, 0).reference.namespace,
        ResourceNamespace::Library
    );
    assert_eq!(
        card(&artist_albums.4, 0).reference.kind,
        ResourceKind::Album
    );
    assert!(
        rig.browse_sent()
            .contains(&("libraryArtistAlbums".to_string(), 25, 0))
    );
    let artist_albums_cursor = artist_albums.5.clone().expect("next artist albums cursor");
    let out = rig.browse(
        107,
        AppleBrowseRequest {
            view: AppleBrowseView::ArtistAlbums,
            detail: Some(artist_ref.clone()),
            cursor: Some(artist_albums_cursor),
            refresh: false,
            query: None,
        },
    );
    let more_artist_albums = page_for(&out, 107).expect("second artist albums page");
    assert_eq!(card(&more_artist_albums.4, 0).title, "Library Album Three");
    assert_eq!(
        rig.browse_sent().last(),
        Some(&("libraryArtistAlbums".to_string(), 25, 25))
    );

    // An artist reference cannot open album or playlist tracks, and its handle cannot be relabelled into another
    // namespace or provider.
    for (id, view, detail) in [
        (108, AppleBrowseView::AlbumTracks, artist_ref.clone()),
        (109, AppleBrowseView::PlaylistTracks, artist_ref.clone()),
        (
            110,
            AppleBrowseView::ArtistAlbums,
            ResourceRef {
                namespace: ResourceNamespace::Catalog,
                ..artist_ref.clone()
            },
        ),
        (
            111,
            AppleBrowseView::ArtistAlbums,
            ResourceRef {
                provider: ResourceProvider::Fixture,
                ..artist_ref.clone()
            },
        ),
    ] {
        let out = rig.browse(
            id,
            AppleBrowseRequest {
                view,
                detail: Some(detail),
                cursor: None,
                refresh: false,
                query: None,
            },
        );
        assert_eq!(
            failure_for(&out, id).expect("cross-resource refusal").4,
            AppleBrowseFailure::InvalidRequest
        );
    }
    assert_eq!(generation, 1);
}

#[test]
fn a_page_too_large_for_the_helper_is_asked_for_again_in_smaller_pages() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    // Two refusals: 25 rows, then 10 rows, are too large; 5 rows fit.
    rig.script_browse([BrowseReply::TooLarge, BrowseReply::TooLarge]);
    let out = rig.browse(310, req(AppleBrowseView::LibraryAlbums));
    assert!(
        page_for(&out, 310).is_some(),
        "the albums page loads: {out:?}"
    );
    assert_eq!(
        rig.browse_sent(),
        [
            ("libraryAlbums".to_string(), 25, 0),
            ("libraryAlbums".to_string(), 10, 0),
            ("libraryAlbums".to_string(), 5, 0)
        ]
    );
    // At the smallest page a further refusal is an honest failure, not an endless loop.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.script_browse([BrowseReply::TooLarge; 4]);
    let out = rig.browse(311, req(AppleBrowseView::LibraryAlbums));
    assert_eq!(
        failure_for(&out, 311).map(|failure| failure.4),
        Some(AppleBrowseFailure::Malformed)
    );
    assert_eq!(
        rig.browse_sent().len(),
        3,
        "25, 10 and 5 rows, then it stops"
    );
}

#[test]
fn playlist_counts_wait_for_page_reads_and_keep_a_steady_pace() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    let out = rig.browse(320, req(AppleBrowseView::LibraryPlaylists));
    let scope = page_for(&out, 320).expect("playlists page").2;
    rig.drain(Duration::from_millis(30));
    rig.worker.browse.counts.clear();
    rig.worker.browse.count_seen.clear();
    // A page the listener opened is in flight (held): no count read starts beside it.
    rig.hold_browse();
    rig.send(browse_msg(321, req(AppleBrowseView::LibraryAlbums)));
    for n in 0..6 {
        rig.worker
            .browse
            .counts
            .push(live_count_job(generation, scope, n));
    }
    let before = count_reads(&rig);
    rig.drain(Duration::from_millis(80));
    assert_eq!(
        count_reads(&rig),
        before,
        "counts wait while a page read is open"
    );
    // Then they go one at a time at the configured pace, not back to back.
    let pace = Duration::from_secs(60);
    rig.worker.browse.policy.count_pace = pace;
    rig.release_all_browse();
    let out = rig.until(|seen| page_for(seen, 321).is_some());
    assert!(page_for(&out, 321).is_some());
    for started in 1..=2 {
        rig.until_rig(|rig| count_reads(rig) >= before + started);
        rig.drain(Duration::from_millis(80));
        assert_eq!(
            count_reads(&rig) - before,
            started,
            "one count page per pace interval"
        );
        rig.worker.clock -= pace;
    }
}

#[test]
fn apple_meta_total_is_forwarded_on_library_pages() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_total = Some(1245);
    rig.send(browse_msg(205, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 205));
    assert!(
        events(&out).iter().any(|event| matches!(
            event,
            AppleEvent::BrowsePage {
                id: 205,
                total: Some(1245),
                ..
            }
        )),
        "the library page carries Apple's own total: {out:?}"
    );
}

#[test]
fn a_genre_card_still_opens_after_many_other_lists_pushed_the_genres_list_out() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);

    let out = rig.browse(1, req(AppleBrowseView::Genres));
    let AppleBrowseItem::Card(pop) = &page_for(&out, 1).expect("genres page").4[0] else {
        panic!("first genre card");
    };
    let reference = pop.reference.clone();

    // Every search is its own list, so these push the genres list out of the worker's bounded set.
    for n in 0..MAX_BROWSE_COLLECTIONS as u32 {
        let mut search = req(AppleBrowseView::Search);
        search.query = Some(format!("query {n}"));
        let out = rig.browse(10 + n, search);
        assert!(page_for(&out, 10 + n).is_some(), "search {n}");
    }
    assert!(
        !rig.worker
            .browse
            .collections
            .contains_key(&BrowseCollectionKey::Genres),
        "the genres list is gone"
    );

    let mut chart = req(AppleBrowseView::Charts);
    chart.detail = Some(reference.clone());
    let out = rig.browse(100, chart);
    assert_eq!(failure_for(&out, 100), None);
    assert_eq!(
        page_for(&out, 100).expect("genre chart page").3.detail,
        Some(reference.clone())
    );

    // Reading the genres again names each genre as before, so the page's tiles and covers stay theirs.
    let out = rig.browse(101, req(AppleBrowseView::Genres));
    let AppleBrowseItem::Card(again) = &page_for(&out, 101).expect("genres again").4[0] else {
        panic!("first genre card");
    };
    assert_eq!(again.reference, reference);
}
