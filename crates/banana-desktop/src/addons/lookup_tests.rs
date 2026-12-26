//! Listen together's lookups: a host's Spotify or SoundCloud song, looked up through the listener's own add-on.

use super::*;

const ID: &str = "spotify-look";
const SONG: &str = "spotify:track:4cOdK2wGLETKBW3PvgPWqT";
const GONE: &str = "spotify:track:0000000000000000000000";
const BLOCKED: &str = "spotify:track:1111111111111111111111";
const SLOW: &str = "spotify:track:2222222222222222222222";
const BUSY: &str = "spotify:track:3333333333333333333333";
const COVER: &str = "https://i.scdn.co/image/ab67616d0000b273aaaaaaaaaaaaaaaaaaaaaaaa";
/// An artist page the stand-in never answers, and one it answers `rateLimited`.
const HELD: &str = "spotify:artist:4444444444444444444444";
const LIMITED: &str = "spotify:artist:5555555555555555555555";

/// Signed in. Gives one song for `SONG`, none for `GONE`, `notFound` for `BLOCKED`, `rateLimited` for `BUSY` and `offline`
/// for `SLOW`. Of artist pages it answers `LIMITED` with `rateLimited` and keeps the others waiting.
fn looking(message: &Value) -> Vec<Value> {
    let id = &message["id"];
    match message["type"].as_str() {
        Some("hello") => vec![json!({"type": "hello", "protocol": 1,
            "capabilities": ["search", "resolve", "browse", "account", "play"]})],
        Some("account") => {
            vec![json!({"type": "account", "id": id, "signedIn": true, "display": "Nate"})]
        }
        Some("resolve") => match message["url"].as_str() {
            Some(SONG) => vec![json!({"type": "results", "id": id, "tracks": [
                {"id": SONG, "title": "Song", "artist": "Band", "durationMs": 200000,
                 "artworkUrl": COVER}]})],
            Some(GONE) => vec![json!({"type": "results", "id": id, "tracks": []})],
            Some(BLOCKED) => vec![json!({"type": "error", "id": id, "code": "notFound"})],
            Some(BUSY) => vec![json!({"type": "error", "id": id, "code": "rateLimited"})],
            _ => vec![json!({"type": "error", "id": id, "code": "offline"})],
        },
        // A find searches: two songs, one with its ISRC, one with a malformed code that is left out.
        Some("search") if message["query"].as_str() == Some("Band Song") => {
            vec![json!({"type": "results", "id": id, "tracks": [
                {"id": SONG, "title": "Song", "artist": "Band", "durationMs": 200000, "isrc": "USRC11700001"},
                {"id": GONE, "title": "Song (Live)", "artist": "Band", "durationMs": 260000, "isrc": "usrc-11"}]})]
        }
        Some("search") if message["query"].as_str() == Some("Band Busy") => {
            vec![json!({"type": "error", "id": id, "code": "rateLimited"})]
        }
        Some("artist") if message["ref"].as_str() == Some(LIMITED) => {
            vec![json!({"type": "error", "id": id, "code": "rateLimited"})]
        }
        _ => Vec::new(),
    }
}

/// The same add-on with `resolve` in its manifest, on, signed in and ready. Each gets a folder of its own, since the tests
/// run side by side.
fn ready() -> Harness {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tag = format!(
        "listen-lookup-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let mut harness = Harness::new(&tag, &[(ID, "spotify", looking)]);
    let manifest = json!({
        "schema": 1, "id": ID, "name": "Add-on look", "version": "0.1.0", "kind": "provider",
        "disclaimer": "Probably not allowed by the service. Use at your own risk.",
        "provider": {"source": "spotify", "executable": "bin/addon.exe",
            "capabilities": ["search", "resolve", "browse", "account", "play"]}
    });
    std::fs::write(
        harness.folder(ID).join(MANIFEST_FILE),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    harness.addons.start(harness.now);
    harness.switch(ID, true);
    harness.until(|out| {
        account_of(out, ID).is_some_and(|account| account.state == AccountState::SignedIn)
    });
    harness
}

fn answer_to(harness: &mut Harness, lookup: u32) -> Looked {
    // As long as `Harness::until` waits: a busy runner is slow to start the add-on.
    let give_up = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some((_, looked)) = harness
            .addons
            .take_looked()
            .into_iter()
            .find(|(id, _)| *id == lookup)
        {
            return looked;
        }
        let left = give_up.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "no answer to lookup {lookup}");
        if let Ok(event) = harness.events.recv_timeout(left) {
            let out = harness.addons.event(event, harness.now);
            assert!(
                !out.iter()
                    .any(|m| matches!(m, Outbound::ProviderSearchResults { .. })),
                "nothing of a lookup goes to the page: {out:?}"
            );
        }
    }
}

#[test]
fn a_song_is_looked_up_through_the_listeners_own_add_on_and_each_failure_says_why() {
    let mut harness = ready();
    harness
        .addons
        .look_up(1, "spotify", SONG.into(), harness.now);
    let Looked::Found(track) = answer_to(&mut harness, 1) else {
        panic!("the song");
    };
    assert_eq!(track.title.as_str(), "Song");
    assert_eq!(
        track.identity,
        TrackIdentity::Addon(banana_core::ids::AddonTrackRef::new("spotify", SONG).unwrap())
    );
    for (lookup, song, expected) in [
        (2, GONE, Looked::NotHere),
        (3, BLOCKED, Looked::NotHere),
        (4, SLOW, Looked::Failed),
        (6, BUSY, Looked::Limited),
    ] {
        harness
            .addons
            .look_up(lookup, "spotify", song.into(), harness.now);
        assert_eq!(answer_to(&mut harness, lookup), expected, "{song}");
    }
    // A service with no add-on on: said at once, and nothing is asked.
    harness.addons.look_up(
        5,
        "soundcloud",
        "https://soundcloud.com/some-one/a-song".into(),
        harness.now,
    );
    assert_eq!(harness.addons.take_looked(), [(5, Looked::NoService)]);
}

#[test]
fn one_lookup_is_out_at_a_time_and_an_add_on_that_stops_answers_them() {
    let mut harness = ready();
    harness
        .addons
        .look_up(1, "spotify", SONG.into(), harness.now);
    harness
        .addons
        .look_up(2, "spotify", SONG.into(), harness.now);
    assert_eq!(
        harness.addons.take_looked(),
        [(2, Looked::Failed)],
        "a second one waits for a later try"
    );
    assert!(matches!(answer_to(&mut harness, 1), Looked::Found(_)));
    harness
        .addons
        .look_up(3, "spotify", SONG.into(), harness.now);
    harness.switch(ID, false);
    assert_eq!(answer_to(&mut harness, 3), Looked::NoService);
}

const SC_ID: &str = "soundcloud-look";
const SC_SONG: &str = "https://soundcloud.com/some-one/a-song";

/// A SoundCloud add-on as released: it resolves a public link with nobody signed in, and doesn't play, since Banana's own
/// SoundCloud player does.
fn soundcloud_looking(message: &Value) -> Vec<Value> {
    match message["type"].as_str() {
        Some("hello") => {
            vec![json!({"type": "hello", "protocol": 1, "capabilities": ["search", "resolve"]})]
        }
        Some("resolve") => vec![json!({"type": "results", "id": message["id"], "tracks": [
            {"id": "sc-1", "title": "A song", "artist": "Some One", "permalink": SC_SONG, "durationMs": 200000}]})],
        Some("search") => vec![json!({"type": "results", "id": message["id"], "tracks": [
            {"id": "sc-2", "title": "Some One - A song", "artist": "A Fan",
             "permalink": "https://soundcloud.com/a-fan/some-one-a-song", "durationMs": 200000},
            {"id": "sc-3", "title": "A song", "artist": "Some One",
             "permalink": "https://soundcloud.com/some-one-copy/a-song", "durationMs": 200000, "uploaderVerified": false},
            {"id": "sc-1", "title": "A song", "artist": "Some One", "permalink": SC_SONG, "durationMs": 200000,
             "isrc": "USRC11700001", "uploaderVerified": true}]})],
        _ => Vec::new(),
    }
}

#[test]
fn a_soundcloud_song_is_looked_up_with_nobody_signed_in_and_plays_in_bananas_own_player() {
    let mut harness = Harness::new("listen-sc", &[(SC_ID, "soundcloud", soundcloud_looking)]);
    let manifest = json!({
        "schema": 1, "id": SC_ID, "name": "SoundCloud look", "version": "0.1.0", "kind": "provider",
        "disclaimer": "Probably not allowed by the service. Use at your own risk.",
        "provider": {"source": "soundcloud", "executable": "bin/addon.exe",
            "capabilities": ["search", "resolve"]}
    });
    std::fs::write(
        harness.folder(SC_ID).join(MANIFEST_FILE),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    harness.addons.start(harness.now);
    harness.switch(SC_ID, true);
    harness.until(has_state(SC_ID, AddonState::On));
    harness
        .addons
        .look_up(1, "soundcloud", SC_SONG.into(), harness.now);
    let Looked::Found(track) = answer_to(&mut harness, 1) else {
        panic!("the song");
    };
    assert_eq!(
        track.identity,
        TrackIdentity::SoundCloud(banana_core::soundcloud::Permalink::parse(SC_SONG).unwrap())
    );
    // A find brings each upload with its code, and says whose account is verified.
    harness
        .addons
        .find(2, "soundcloud", "Some One A song".into(), harness.now);
    let Looked::Candidates(songs) = answer_to(&mut harness, 2) else {
        panic!("the uploads");
    };
    assert_eq!(
        songs
            .iter()
            .map(|song| (
                song.track.artist.as_str(),
                song.isrc.as_deref(),
                song.verified
            ))
            .collect::<Vec<_>>(),
        [
            ("A Fan", None, false),
            ("Some One", None, false),
            ("Some One", Some("USRC11700001"), true)
        ]
    );
}

/// An artist page, asked by Home for a shelf (`shelf`) or opened by the listener.
fn artist(harness: &mut Harness, query_id: u32, target: &str, shelf: bool) -> Vec<Outbound> {
    harness.request(AddonRequest::Artist {
        query_id,
        source: "spotify".into(),
        target: target.into(),
        shelf,
    })
}

fn rate_limited(out: &[Outbound], query: u32) -> bool {
    out.iter().any(|message| {
        matches!(message, Outbound::ProviderArtist { query_id, failed: true, problem: Some(BrowseProblem::RateLimited), .. }
            if *query_id == query)
    })
}

#[test]
fn a_lookup_has_a_place_of_its_own_so_home_s_pages_never_hold_it_up() {
    let mut harness = ready();
    // Four artist pages out, the most a page may have at once.
    for query_id in 1..=4 {
        assert!(
            artist(&mut harness, query_id, HELD, true).is_empty(),
            "page {query_id} is asked"
        );
    }
    assert!(
        !artist(&mut harness, 5, HELD, false).is_empty(),
        "a fifth page has no place"
    );
    harness
        .addons
        .look_up(1, "spotify", SONG.into(), harness.now);
    assert!(matches!(answer_to(&mut harness, 1), Looked::Found(_)));
}

#[test]
fn a_slow_down_any_read_gets_holds_lookups_home_s_pages_and_covers_for_a_while() {
    let mut harness = ready();
    assert!(artist(&mut harness, 1, LIMITED, true).is_empty());
    let out = harness.until(|out| rate_limited(out, 1));
    assert!(rate_limited(&out, 1));
    // Nothing more is asked of the add-on: each answer is the slow-down, at once.
    harness
        .addons
        .look_up(2, "spotify", SONG.into(), harness.now);
    assert_eq!(harness.addons.take_looked(), [(2, Looked::Limited)]);
    assert!(rate_limited(&artist(&mut harness, 3, HELD, true), 3));
    // An artist page the listener opens still goes to the add-on, which keeps the time the service gave.
    assert!(artist(&mut harness, 8, HELD, false).is_empty(), "sent");
    let cover = harness.request(AddonRequest::Collection {
        query_id: 4,
        source: "spotify".into(),
        target: "spotify:album:6666666666666666666666".into(),
        cover_only: true,
    });
    assert!(cover.iter().any(|message| matches!(
        message,
        Outbound::ProviderCollection {
            query_id: 4,
            failed: true,
            problem: Some(BrowseProblem::RateLimited),
            ..
        }
    )));
    // Once the rest is over the add-on is asked again.
    harness.now += LIMIT_REST;
    harness
        .addons
        .look_up(5, "spotify", SONG.into(), harness.now);
    assert!(matches!(answer_to(&mut harness, 5), Looked::Found(_)));

    // A lookup's own slow-down holds Home's pages too.
    let mut harness = ready();
    harness
        .addons
        .look_up(6, "spotify", BUSY.into(), harness.now);
    assert_eq!(answer_to(&mut harness, 6), Looked::Limited);
    assert!(rate_limited(&artist(&mut harness, 7, HELD, true), 7));
}

/// The page's lookup of a song kept from an earlier run that the listener pressed.
fn kept(harness: &mut Harness, query_id: u32, target: &str) -> Vec<Outbound> {
    harness.request(AddonRequest::Lookup {
        query_id,
        source: "spotify".into(),
        target: target.into(),
    })
}

/// The answer to the page's lookup `query` among `out`: the song, or why there is none.
fn kept_answer(out: &[Outbound], query: u32) -> Option<(Option<TrackMeta>, Option<BrowseProblem>)> {
    out.iter().find_map(|message| match message {
        Outbound::ProviderLookup {
            query_id,
            track,
            problem,
            ..
        } if *query_id == query => Some((track.clone(), *problem)),
        _ => None,
    })
}

#[test]
fn a_kept_song_the_listener_pressed_is_looked_up_and_the_answer_goes_to_the_page() {
    let mut harness = ready();
    assert!(
        kept(&mut harness, 1, SONG).is_empty(),
        "the add-on is asked"
    );
    let out = harness.until(|out| kept_answer(out, 1).is_some());
    let (track, problem) = kept_answer(&out, 1).unwrap();
    assert_eq!(problem, None);
    assert_eq!(
        track.unwrap().identity,
        TrackIdentity::Addon(banana_core::ids::AddonTrackRef::new("spotify", SONG).unwrap())
    );
    for (query, song, why) in [
        (2, GONE, BrowseProblem::NotFound),
        (3, BLOCKED, BrowseProblem::NotFound),
        (4, SLOW, BrowseProblem::Offline),
        (5, BUSY, BrowseProblem::RateLimited),
    ] {
        assert!(
            kept(&mut harness, query, song).is_empty(),
            "{song} is asked"
        );
        let out = harness.until(|out| kept_answer(out, query).is_some());
        assert_eq!(kept_answer(&out, query), Some((None, Some(why))), "{song}");
    }
    // The slow-down holds the next one: answered at once, nothing is asked until it is over.
    assert_eq!(
        kept_answer(&kept(&mut harness, 6, SONG), 6),
        Some((None, Some(BrowseProblem::RateLimited)))
    );
    harness.now += LIMIT_REST;
    assert!(kept(&mut harness, 7, SONG).is_empty(), "asked again");
    let out = harness.until(|out| kept_answer(out, 7).is_some());
    assert!(kept_answer(&out, 7).unwrap().0.is_some());
    // No add-on serves the source: said at once.
    let out = harness.request(AddonRequest::Lookup {
        query_id: 8,
        source: "soundcloud".into(),
        target: SC_SONG.into(),
    });
    assert_eq!(kept_answer(&out, 8), Some((None, Some(BrowseProblem::Off))));
}

/// Recently played keeps no cover, so a song from an earlier run, or one a Mash brought, gets its picture with its lookup.
#[test]
fn a_kept_song_that_is_looked_up_brings_its_cover() {
    let mut harness = ready();
    harness.addons.covers = Some(Covers::with_fetch(
        Arc::default(),
        Arc::new(|url| Ok(picture(url))),
    ));
    kept(&mut harness, 1, SONG);
    let cover = |out: &[Outbound]| {
        out.iter().find_map(|message| match message {
            Outbound::ProviderBrowseArt {
                source,
                query_id: 1,
                covers,
            } if source == "spotify" => Some((covers[0].index, covers[0].art_url.clone())),
            _ => None,
        })
    };
    let out = harness.until(|out| cover(out).is_some());
    let (index, path) = cover(&out).unwrap();
    assert_eq!(index, 1);
    assert!(path.starts_with("/art/"), "{path}");
}

#[test]
fn a_kept_song_and_listen_together_share_the_one_lookup_out() {
    let mut harness = ready();
    harness
        .addons
        .look_up(1, "spotify", SONG.into(), harness.now);
    assert_eq!(
        kept_answer(&kept(&mut harness, 2, SONG), 2),
        Some((None, Some(BrowseProblem::TimedOut))),
        "the listener may press it again"
    );
    assert!(matches!(answer_to(&mut harness, 1), Looked::Found(_)));
    assert!(kept(&mut harness, 3, SONG).is_empty());
    harness
        .addons
        .look_up(4, "spotify", SONG.into(), harness.now);
    assert_eq!(harness.addons.take_looked(), [(4, Looked::Failed)]);
    let out = harness.until(|out| kept_answer(out, 3).is_some());
    assert!(kept_answer(&out, 3).unwrap().0.is_some());
    // An add-on that stops answers the page too.
    assert!(kept(&mut harness, 5, SONG).is_empty());
    let mut out = harness.switch(ID, false);
    if kept_answer(&out, 5).is_none() {
        out = harness.until(|out| kept_answer(out, 5).is_some());
    }
    assert_eq!(kept_answer(&out, 5), Some((None, Some(BrowseProblem::Off))));
}

#[test]
fn a_kept_song_pressed_while_its_add_on_starts_is_no_off_add_on() {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tag = format!(
        "kept-starting-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let mut harness = Harness::new(&tag, &[(ID, "spotify", looking)]);
    let manifest = json!({
        "schema": 1, "id": ID, "name": "Add-on look", "version": "0.1.0", "kind": "provider",
        "disclaimer": "Probably not allowed by the service. Use at your own risk.",
        "provider": {"source": "spotify", "executable": "bin/addon.exe",
            "capabilities": ["search", "resolve", "browse", "account", "play"]}
    });
    std::fs::write(
        harness.folder(ID).join(MANIFEST_FILE),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    harness.addons.start(harness.now);
    harness.switch(ID, true);
    // Its hello has not been read yet: the listener may press again in a moment.
    assert_eq!(
        kept_answer(&kept(&mut harness, 1, SONG), 1),
        Some((None, Some(BrowseProblem::TimedOut)))
    );
}

#[test]
fn a_find_searches_the_listeners_own_add_on_and_brings_back_each_song_with_its_isrc() {
    let mut harness = ready();
    harness
        .addons
        .find(40, "spotify", "Band Song".into(), harness.now);
    let Looked::Candidates(songs) = answer_to(&mut harness, 40) else {
        panic!("the songs found");
    };
    let found: Vec<(&str, Option<&str>)> = songs
        .iter()
        .map(|song| (song.track.title.as_str(), song.isrc.as_deref()))
        .collect();
    assert_eq!(
        found,
        [("Song", Some("USRC11700001")), ("Song (Live)", None)]
    );
    // A slow-down answers as one.
    harness
        .addons
        .find(41, "spotify", "Band Busy".into(), harness.now);
    assert_eq!(answer_to(&mut harness, 41), Looked::Limited);
    // A service without an add-on that searches is off.
    harness
        .addons
        .find(42, "soundcloud", "Band Song".into(), harness.now);
    assert_eq!(answer_to(&mut harness, 42), Looked::NoService);
}
