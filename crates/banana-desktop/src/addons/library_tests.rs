//! The library of the account signed in to an add-on.

use super::*;
use banana_addon::LibraryList;

const ID: &str = "soundcloud-web";

/// Signed in from the start. Answers each list with one entry of every kind, holds the page after `slow` back until the
/// sign-out arrives, and refuses the cursors named after an error.
fn library(message: &Value) -> Vec<Value> {
    let id = &message["id"];
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1,
            "capabilities": ["search", "browse", "account", "library"]})],
        Some("account") if message["action"] == "signOut" => {
            let id = id.as_u64().unwrap();
            vec![
                page(&json!(id - 1), &json!("likes")),
                json!({"type": "account", "id": id, "signedIn": false}),
            ]
        }
        Some("account") => {
            vec![json!({"type": "account", "id": id, "signedIn": true, "display": "Nate"})]
        }
        Some("library") => match message["cursor"].as_str() {
            Some("slow") => Vec::new(),
            Some("last") => vec![json!({"type": "library", "id": id, "incomplete": true})],
            Some(code) => vec![json!({"type": "error", "id": id, "code": code})],
            None => vec![page(id, &message["list"])],
        },
        Some("search") => vec![json!({"type": "results", "id": id, "tracks": []})],
        _ => Vec::new(),
    }
}

fn page(id: &Value, list: &Value) -> Value {
    json!({"type": "library", "id": id,
        "tracks": [
            {"id": "soundcloud:tracks:1", "title": "Night Drive", "artist": "Uploader",
             "permalink": "https://soundcloud.com/uploader/night-drive",
             "artworkUrl": "https://i1.sndcdn.com/artworks-1-large.jpg"},
            {"id": "soundcloud:tracks:2", "title": "Elsewhere", "artist": "Uploader",
             "permalink": "https://evil.test/uploader/elsewhere"}],
        "collections": [
            {"id": "soundcloud:playlists:3", "title": "Late", "kind": "playlist", "artist": "Nate",
             "permalink": "https://soundcloud.com/nate/sets/late", "trackCount": 4,
             "artworkUrl": "https://i1.sndcdn.com/artworks-3-large.jpg"}],
        "artists": [
            {"id": "soundcloud:users:4", "name": "Forss", "description": "bio", "location": "Berlin",
             "permalink": "https://soundcloud.com/forss",
             "avatarUrl": "https://i1.sndcdn.com/avatars-4-large.jpg"}],
        "next": format!("{}~7~offset=1", list.as_str().unwrap())})
}

/// The same library before anyone signed in.
fn library_signed_out(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("account") => {
            vec![json!({"type": "account", "id": message["id"], "signedIn": false})]
        }
        _ => library(message),
    }
}

/// An add-on from before the library: it has the account and never lists `library`.
fn account_only(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![
            json!({"type": "hello", "protocol": 1, "capabilities": ["search", "browse", "account"]}),
        ],
        Some("library") => panic!("an add-on without the capability is never asked"),
        _ => library(message),
    }
}

fn started(tag: &str, behavior: Behavior, state: AccountState) -> Harness {
    let mut harness = Harness::new(tag, &[(ID, "soundcloud", behavior)]);
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::new(crate::art::MemoryArt::default()),
        Arc::new(|url| Ok(picture(url))),
    ));
    harness.addons.start(harness.now);
    harness.switch(ID, true);
    harness.until(has_account(state));
    harness
}

fn ask_library(
    harness: &mut Harness,
    query_id: u32,
    list: LibraryList,
    cursor: Option<&str>,
) -> Vec<Outbound> {
    harness.request(AddonRequest::Library {
        query_id,
        source: "soundcloud".into(),
        list,
        cursor: cursor.map(str::to_owned),
    })
}

fn library_of(out: &[Outbound], query: u32) -> Option<&Outbound> {
    out.iter()
        .find(|m| matches!(m, Outbound::ProviderLibrary { query_id, .. } if *query_id == query))
}

fn problem_of(out: &[Outbound], query: u32) -> Option<BrowseProblem> {
    match library_of(out, query) {
        Some(Outbound::ProviderLibrary {
            failed: true,
            problem,
            tracks,
            collections,
            artists,
            next: None,
            ..
        }) => {
            assert!(tracks.is_empty() && collections.is_empty() && artists.is_empty());
            *problem
        }
        other => panic!("expected a failed page, got {other:?}"),
    }
}

#[test]
fn each_list_of_the_account_comes_checked_with_its_pictures_and_cursor() {
    let mut harness = started("library", library, AccountState::SignedIn);
    for (query, list, counts) in [
        (1, LibraryList::Likes, (1, 0, 0)),
        (2, LibraryList::Playlists, (0, 1, 0)),
        (3, LibraryList::LikedPlaylists, (0, 1, 0)),
        (4, LibraryList::Following, (0, 0, 1)),
    ] {
        assert!(ask_library(&mut harness, query, list, None).is_empty());
        let out = harness.until(|out| !browse_covers_of(out, query).is_empty());
        match library_of(&out, query) {
            Some(Outbound::ProviderLibrary {
                source,
                list: got,
                tracks,
                collections,
                artists,
                next: Some(next),
                partial: false,
                failed: false,
                problem: None,
                ..
            }) => {
                assert_eq!((source.as_str(), *got), ("soundcloud", list));
                // Only the kind the list holds, and only the entry whose link is SoundCloud's.
                assert_eq!((tracks.len(), collections.len(), artists.len()), counts);
                assert!(next.ends_with("~7~offset=1"));
                assert!(
                    artists
                        .iter()
                        .all(|a| a.description.is_none() && a.location.is_none())
                );
            }
            other => panic!("unexpected page: {other:?}"),
        }
        assert_eq!(
            browse_covers_of(&out, query)
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            [1]
        );
    }
    ask_library(&mut harness, 5, LibraryList::Likes, Some("last"));
    let out = harness.until(|out| library_of(out, 5).is_some());
    assert!(matches!(
        library_of(&out, 5),
        Some(Outbound::ProviderLibrary {
            partial: true,
            failed: false,
            next: None,
            ..
        })
    ));
}

#[test]
fn an_add_on_without_the_capability_or_without_a_sign_in_is_never_asked() {
    let mut older = started("library-older", account_only, AccountState::SignedIn);
    let out = ask_library(&mut older, 1, LibraryList::Likes, None);
    assert_eq!(problem_of(&out, 1), Some(BrowseProblem::Off));
    // It still runs and answers as before.
    older.search(2, "x");
    older.until(|out| results(out) == [(2, false, 0)]);

    let mut nobody = started(
        "library-nobody",
        library_signed_out,
        AccountState::SignedOut,
    );
    let out = ask_library(&mut nobody, 3, LibraryList::Likes, None);
    assert_eq!(problem_of(&out, 3), Some(BrowseProblem::SignedOut));

    let mut none = Harness::new("library-none", &[]);
    none.addons.start(none.now);
    let out = ask_library(&mut none, 4, LibraryList::Likes, None);
    assert_eq!(problem_of(&out, 4), Some(BrowseProblem::Off));
}

#[test]
fn a_page_on_its_way_during_a_sign_out_never_shows_and_no_new_one_is_asked_for() {
    let mut harness = started("library-sign-out", library, AccountState::SignedIn);
    assert!(ask_library(&mut harness, 1, LibraryList::Likes, Some("slow")).is_empty());
    ask(&mut harness, false);
    // The add-on has not answered the sign-out yet, and its library is already closed.
    let out = ask_library(&mut harness, 2, LibraryList::Likes, None);
    assert_eq!(problem_of(&out, 2), Some(BrowseProblem::SignedOut));
    let out = harness.until(has_account(AccountState::SignedOut));
    assert_eq!(problem_of(&out, 1), Some(BrowseProblem::SignedOut));
    assert!(browse_covers_of(&out, 1).is_empty());
}

#[test]
fn a_page_that_fails_says_why_and_a_late_or_stopped_one_does_too() {
    let mut harness = started("library-errors", library, AccountState::SignedIn);
    for (query, code, why) in [
        (1, "signedOut", Some(BrowseProblem::SignedOut)),
        (2, "offline", Some(BrowseProblem::Offline)),
        (3, "rateLimited", Some(BrowseProblem::RateLimited)),
        (4, "failed", None),
    ] {
        ask_library(&mut harness, query, LibraryList::Following, Some(code));
        let out = harness.until(|out| library_of(out, query).is_some());
        assert_eq!(problem_of(&out, query), why, "{code}");
    }
    // SoundCloud's add-on keeps a refused session until the user disconnects, so it isn't asked about it.
    assert_eq!(*harness.spy.account_actions.lock().unwrap(), ["status"]);
    // A slow list takes no place from a search, and it is only given up after its own time.
    for query in 5..9 {
        assert!(ask_library(&mut harness, query, LibraryList::Likes, Some("slow")).is_empty());
    }
    let out = ask_library(&mut harness, 9, LibraryList::Likes, None);
    assert_eq!(problem_of(&out, 9), None);
    harness.search(10, "x");
    harness.until(|out| results(out) == [(10, false, 0)]);
    let out = harness.addons.tick(harness.now + REQUEST_TIMEOUT);
    assert_eq!(problem_of(&out, 5), Some(BrowseProblem::TimedOut));

    let mut harness = started("library-stop", library, AccountState::SignedIn);
    ask_library(&mut harness, 1, LibraryList::Likes, Some("slow"));
    let out = harness.switch(ID, false);
    assert_eq!(problem_of(&out, 1), Some(BrowseProblem::Off));
}

fn long_library(message: &Value) -> Vec<Value> {
    if message["type"] != "library" {
        return library(message);
    }
    let sets: Vec<Value> = (0..50)
        .map(|n| {
            json!({"id": format!("soundcloud:playlists:{n}"), "title": "t".repeat(512), "kind": "playlist",
                   "artist": "a".repeat(512), "permalink": format!("https://soundcloud.com/nate/sets/{}{n}", "s".repeat(400))})
        })
        .collect();
    vec![json!({"type": "library", "id": message["id"], "collections": sets, "next": "more"})]
}

#[test]
fn a_page_too_big_for_one_message_is_cut_loses_its_cursor_and_says_so() {
    let mut harness = started("library-long", long_library, AccountState::SignedIn);
    ask_library(&mut harness, 1, LibraryList::Playlists, None);
    let out = harness.until(|out| library_of(out, 1).is_some());
    let message = library_of(&out, 1).unwrap();
    assert!(banana_ipc::encode(message).is_ok());
    assert!(matches!(
        message,
        Outbound::ProviderLibrary { collections, next: None, partial: true, failed: false, .. }
            if (1..50).contains(&collections.len())
    ));
}

/// Holds a playlist and a page of songs back until the sign-out arrives. The playlist `now` is answered at once.
fn slow_playlists(message: &Value) -> Vec<Value> {
    let id = &message["id"];
    let set = |id: &Value| {
        json!({"type": "collection", "id": id, "tracks": [],
            "collection": {"id": "soundcloud:playlists:3", "title": "Late", "kind": "playlist", "artist": "Nate",
                "permalink": "https://soundcloud.com/nate/sets/late"}})
    };
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1,
            "capabilities": ["browse", "browseTracks", "account", "library"]})],
        Some("account") if message["action"] == "signOut" => {
            let id = id.as_u64().unwrap();
            vec![
                set(&json!(id - 2)),
                json!({"type": "artistTracks", "id": id - 1, "tracks": []}),
                json!({"type": "account", "id": id, "signedIn": false}),
            ]
        }
        Some("collection") if message["ref"].as_str().unwrap().ends_with("/now") => vec![set(id)],
        Some("collection" | "artistTracks") => Vec::new(),
        _ => library(message),
    }
}

#[test]
fn a_playlist_on_its_way_during_a_sign_out_is_answered_as_signed_out() {
    let mut harness = started("library-playlist", slow_playlists, AccountState::SignedIn);
    let mut open = |query_id, name: &str| {
        harness.request(AddonRequest::Collection {
            query_id,
            source: "soundcloud".into(),
            target: format!("https://soundcloud.com/nate/sets/{name}"),
            cover_only: false,
        })
    };
    assert!(open(1, "now").is_empty());
    assert!(open(2, "late").is_empty());
    let out = harness.request(AddonRequest::ArtistTracks {
        query_id: 3,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/nate".into(),
        cursor: None,
    });
    assert!(out.is_empty());
    let out = harness.until(|out| {
        out.iter()
            .any(|m| matches!(m, Outbound::ProviderCollection { .. }))
    });
    assert!(out.iter().any(|m| matches!(
        m,
        Outbound::ProviderCollection {
            query_id: 1,
            failed: false,
            collection: Some(_),
            ..
        }
    )));
    ask(&mut harness, false);
    let out = harness.until(has_account(AccountState::SignedOut));
    assert!(out.iter().any(|m| matches!(
        m,
        Outbound::ProviderCollection {
            query_id: 2,
            failed: true,
            collection: None,
            problem: Some(BrowseProblem::SignedOut),
            ..
        }
    )));
    assert!(out.iter().any(|m| matches!(
        m,
        Outbound::ProviderArtistTracks {
            query_id: 3,
            failed: true,
            ..
        }
    )));
}

/// Signed in, and every page of a release's songs is a place the add-on no longer knows.
fn lost_places(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1,
            "capabilities": ["browse", "browseTracks", "account", "library"]})],
        Some("artistTracks") => {
            vec![json!({"type": "error", "id": message["id"], "code": "notFound"})]
        }
        _ => library(message),
    }
}

#[test]
fn a_page_of_songs_that_failed_says_why() {
    let mut harness = started("library-lost", lost_places, AccountState::SignedIn);
    let out = harness.request(AddonRequest::ArtistTracks {
        query_id: 4,
        source: "soundcloud".into(),
        target: "https://soundcloud.com/nate/sets/late".into(),
        cursor: Some("o=50".into()),
    });
    assert!(out.is_empty());
    let out = harness.until(|out| {
        out.iter()
            .any(|m| matches!(m, Outbound::ProviderArtistTracks { query_id: 4, .. }))
    });
    assert!(
        out.iter().any(|m| matches!(
            m,
            Outbound::ProviderArtistTracks {
                query_id: 4,
                failed: true,
                problem: Some(BrowseProblem::NotFound),
                ..
            }
        )),
        "{out:?}"
    );
}

#[test]
fn liked_spotify_songs_keep_their_credited_artists() {
    let tracks: Vec<banana_addon::AddonTrack> = serde_json::from_value(json!([
        {"id": "spotify:track:0000000000000000000001", "title": "One", "artist": "Band",
         "artists": [{"id": "spotify:artist:0000000000000000000002", "name": "Band"},
                     {"id": "not-an-artist", "name": "Nobody"}]},
        {"id": "spotify:track:0000000000000000000003", "title": "Two", "artist": "Band"}]))
    .unwrap();
    let page = crate::addons::library::library_page(
        "spotify",
        LibraryList::Likes,
        &tracks,
        &[],
        &[],
        true,
    );
    let (message, _) = page.fit("spotify", 9, None, false);
    let Outbound::ProviderLibrary {
        tracks, credits, ..
    } = &message
    else {
        panic!("expected a page, got {message:?}");
    };
    assert_eq!(tracks.len(), 2);
    let ids: Vec<Vec<&str>> = credits
        .iter()
        .map(|one| one.iter().map(|credit| credit.id.as_str()).collect())
        .collect();
    assert_eq!(ids, [vec!["spotify:artist:0000000000000000000002"], vec![]]);
}
