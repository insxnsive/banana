use super::*;

fn frame(payload: &str) -> String {
    format!(r#"{{"v":1,"id":7,"sender":"ui","op":"account","payload":{payload}}}"#)
}

#[test]
fn the_page_can_ask_only_what_it_may() {
    assert_eq!(
        page_request(&frame(r#"{"do":"signIn"}"#)),
        Some(PageRequest::SignIn)
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"sync","on":false}"#)),
        Some(PageRequest::Sync(false))
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"tz","minutes":-180}"#)),
        Some(PageRequest::Tz(-180))
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"keep"}"#)),
        Some(PageRequest::Keep)
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"old","on":false}"#)),
        Some(PageRequest::Old(false, Vec::new()))
    );
    let like = r#"{"title":"A","artist":"B","source":"pc","liked":true,"at":5}"#;
    assert!(
        matches!(page_request(&frame(&format!(r#"{{"do":"likes","changes":[{like}]}}"#))), Some(PageRequest::Likes(l)) if l.len() == 1)
    );
    for bad in [
        r#"{"do":"signIn","on":true}"#,
        r#"{"do":"keep","on":true}"#,
        r#"{"do":"keep","handle":"ana"}"#,
        r#"{"do":"sync"}"#,
        r#"{"do":"tz","minutes":5000}"#,
        r#"{"do":"likes"}"#,
        r#"{"do":"applied","ids":["UPPER"]}"#,
        r#"{"do":"likes","changes":[{"title":"A","artist":"B","source":"pc","liked":true,"path":"C:\\x"}]}"#,
        r#"{"do":"likes","changes":[{"title":"A","artist":"B","source":"web","liked":true}]}"#,
        r#"{"do":"token"}"#,
        r#"{"do":"signIn","extra":1}"#,
    ] {
        assert_eq!(page_request(&frame(bad)), None, "{bad}");
    }
    let many = vec![like; 51].join(",");
    assert_eq!(
        page_request(&frame(&format!(r#"{{"do":"likes","changes":[{many}]}}"#))),
        None
    );
    assert_eq!(
        page_request(r#"{"v":1,"id":0,"sender":"ui","op":"account","payload":{"do":"signIn"}}"#),
        None
    );
    assert_eq!(
        page_request(r#"{"v":1,"id":3,"sender":"ui","op":"other","payload":{"do":"signIn"}}"#),
        None
    );
}

#[test]
fn the_site_is_https_unless_a_test_build_points_at_this_pc() {
    assert_eq!(
        Site::public(SITE).map(|s| s.base).as_deref(),
        Some("https://bananatunes.com")
    );
    assert_eq!(
        Site::public("https://banana.example/")
            .map(|s| s.base)
            .as_deref(),
        Some("https://banana.example")
    );
    for bad in [
        "http://banana.example",
        "https://",
        "https://a.b/path",
        "https://user@a.b",
        "https://A.B",
        "https://a.b:8080",
    ] {
        assert_eq!(Site::public(bad), None, "{bad}");
    }
    assert_eq!(
        Site::local("http://localhost:8080").map(|s| (s.base, s.local)),
        Some(("http://localhost:8080".into(), true))
    );
    assert!(Site::local("http://127.0.0.1:8080/").is_some());
    for bad in [
        "http://example.com:8080",
        "http://localhost",
        "http://localhost:0",
        "https://localhost:8080",
        "http://localhost:8080/x",
    ] {
        assert_eq!(Site::local(bad), None, "{bad}");
    }
}

#[test]
fn times_go_out_and_come_back_the_same() {
    assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso(1_798_131_293_785), "2026-12-24T16:54:53.785Z");
    for ms in [0, 951_782_400_123, 1_798_131_293_785, 4_102_444_799_999] {
        assert_eq!(parse_iso_ms(&iso(ms)), Some(ms));
    }
    assert_eq!(
        parse_iso_ms("2026-12-24T17:08:13Z"),
        Some(1_798_132_093_000)
    );
    for bad in [
        "2026-13-01T00:00:00Z",
        "2026-12-24 17:08:13Z",
        "2026-12-24T17:08:13",
        "yesterday",
    ] {
        assert_eq!(parse_iso_ms(bad), None, "{bad}");
    }
}

#[test]
fn the_browser_answer_counts_only_with_the_state_banana_made() {
    let get = |q: &str| format!("GET /done?{q} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert_eq!(
        net::code_from(&get("code=abc-1_2&state=s1"), "s1")
            .as_deref()
            .map(String::as_str),
        Some("abc-1_2")
    );
    assert_eq!(
        net::code_from(&get("state=s1&code=abc"), "s1")
            .as_deref()
            .map(String::as_str),
        Some("abc")
    );
    for (q, why) in [
        ("code=abc&state=s2", "another state"),
        ("code=abc", "no state"),
        ("code=a%20b&state=s1", "escapes"),
        ("code=abc&state=s1&code=def", "twice"),
        ("code=abc&state=s1&x=1", "something more"),
    ] {
        assert!(net::code_from(&get(q), "s1").is_none(), "{why}");
    }
    assert!(net::code_from("POST /done?code=a&state=s1 HTTP/1.1\r\n\r\n", "s1").is_none());
    assert!(net::code_from("GET /other?code=a&state=s1 HTTP/1.1\r\n\r\n", "s1").is_none());
}

fn listened(identity: TrackIdentity) -> ListenSong {
    ListenSong {
        identity,
        artist: "Artist".into(),
        title: "Title".into(),
        album: None,
        duration_ms: Some(200_000),
    }
}

#[test]
fn a_song_from_the_pc_goes_without_any_id_and_services_with_their_public_one() {
    use banana_core::ids::{AddonTrackRef, CatalogId, LocalId};
    let pc = song_of(&listened(TrackIdentity::Local(LocalId::from_bytes(
        [1; 16],
    ))))
    .expect("song");
    assert_eq!((pc.source, pc.reference), (Source::Pc, None));
    let apple = song_of(&listened(TrackIdentity::Catalog(
        CatalogId::new("1440857781").expect("id"),
    )))
    .expect("song");
    assert_eq!(apple.reference.as_deref(), Some("1440857781"));
    let spotify = song_of(&listened(TrackIdentity::Addon(
        AddonTrackRef::new("spotify", "spotify:track:4uLU6hMCjMI75M1A2tKUQC").expect("id"),
    )))
    .expect("song");
    assert_eq!(
        (spotify.source, spotify.reference.as_deref()),
        (Source::Spotify, Some("4uLU6hMCjMI75M1A2tKUQC"))
    );
    assert!(
        song_of(&listened(TrackIdentity::Addon(
            AddonTrackRef::new("other", "x:1").expect("id")
        )))
        .is_none()
    );
    // A song uploaded to the listener's own Apple Music library may carry its file name as its title.
    assert!(
        song_of(&listened(TrackIdentity::LibraryUpload(
            banana_core::ids::LibraryId::new("i.abcDEF123").expect("id")
        )))
        .is_none()
    );
}

#[test]
fn a_cursor_reaches_the_query_only_as_plain_characters() {
    assert_eq!(query_text("c_12"), "c_12");
    assert_eq!(query_text("a&b=c d/"), "a%26b%3Dc%20d%2F");
}

fn signed_in() -> (Account, mpsc::Receiver<net::Job>) {
    let (tx, rx) = mpsc::channel();
    let mut account = Account::blank(Site::local("http://localhost:8080"), Some(tx), None);
    account.phase = Phase::SignedIn;
    account.token = Some(Zeroizing::new("key".to_owned()));
    account.saved.sync = true;
    account.sync_told = true;
    (account, rx)
}

fn router() -> Router {
    Router::new(banana_host::HostMode::Demo)
}

#[test]
fn unit_tests_have_no_site_so_the_saved_key_stays_unread() {
    assert_eq!(Site::from_build(), None);
}

#[test]
fn only_a_normal_build_uses_bananas_own_key_names() {
    let dir = Some(std::ffi::OsStr::new(r"C:\test\Banana"));
    // The released app keeps these names, or its next update signs everybody out.
    assert_eq!(KEY_TARGET, "Banana.Account.v1");
    assert_eq!(REVOKE_TARGET, "Banana.Account.Revoke.v1");
    assert_eq!(suffix_for(false, false, None), "");
    assert_eq!(suffix_for(false, false, dir), "");

    assert_eq!(suffix_for(false, true, None), ".Test");
    assert_eq!(suffix_for(false, true, dir), ".Test.c3cde3bd");
    for cdp_test in [false, true] {
        assert_eq!(suffix_for(true, cdp_test, None), ".Test.unit");
        assert_eq!(suffix_for(true, cdp_test, dir), ".Test.unit");
    }
    let (account, _jobs) = signed_in();
    assert_eq!(account.key_target, "Banana.Account.v1.Test.unit");
    assert_eq!(account.revoke_target, "Banana.Account.Revoke.v1.Test.unit");
}

#[test]
fn an_idle_signed_in_account_lets_the_core_thread_sleep() {
    let (mut account, _jobs) = signed_in();
    let now = Instant::now();
    // Due, but nothing waits to go: these must not wake anything.
    account.next_plays = Some(now);
    account.next_likes_up = Some(now);
    account.next_state = Some(now + STATE_EVERY);
    account.next_likes_down = Some(now + LIKES_EVERY);
    assert_eq!(account.wake(now), Some(now + LIKES_EVERY));

    // With Sync off nothing is due, also no state call.
    account.saved.sync = false;
    account.next_likes_down = Some(now);
    assert_eq!(account.wake(now), None);

    // While a call is out, its answer wakes the thread.
    account.saved.sync = true;
    account.busy = Some(Kind::State);
    assert_eq!(account.wake(now), None);

    // A wait after a failure comes first.
    account.busy = None;
    account.next_try = Some(now + Duration::from_secs(60));
    assert_eq!(account.wake(now), Some(now + Duration::from_secs(60)));
}

#[test]
fn a_signed_out_account_wakes_only_to_cancel_a_key() {
    let (mut account, _jobs) = signed_in();
    let now = Instant::now();
    account.phase = Phase::SignedOut;
    account.token = None;
    account.next_state = Some(now);
    assert_eq!(account.wake(now), None);
    account.revoke = Some(Zeroizing::new("old".to_owned()));
    assert_eq!(account.wake(now), Some(now));
}

#[test]
fn step_with_nothing_waiting_starts_no_call_and_wake_agrees() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.next_plays = Some(now);
    account.next_likes_up = Some(now);
    account.next_state = Some(now + STATE_EVERY);
    account.next_likes_down = Some(now + LIKES_EVERY);
    account.step(&mut router, now);
    assert!(jobs.try_recv().is_err());
    assert!(account.wake(now).is_some_and(|at| at > now));
}

fn sign_in_attempt(
    account: &mut Account,
    router: &mut Router,
    jobs: &mpsc::Receiver<net::Job>,
) -> (u32, Arc<AtomicBool>) {
    account.page(PageRequest::SignIn, router);
    match jobs.try_recv() {
        Ok(net::Job::SignIn { attempt, cancel }) => (attempt, cancel),
        other => panic!("no sign-in job: {other:?}"),
    }
}

#[test]
fn a_cancelled_sign_in_cannot_end_the_next_one() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    account.phase = Phase::SignedOut;
    account.token = None;
    let (first, first_cancel) = sign_in_attempt(&mut account, &mut router, &jobs);
    account.page(PageRequest::Cancel, &mut router);
    assert!(first_cancel.load(Ordering::SeqCst));
    assert_eq!(account.phase, Phase::SignedOut);

    let (second, second_cancel) = sign_in_attempt(&mut account, &mut router, &jobs);
    assert_ne!(first, second);
    assert!(
        !second_cancel.load(Ordering::SeqCst),
        "a new attempt starts with its own switch"
    );
    account.done(Done::SignInFailed { attempt: first }, &mut router);
    assert_eq!(
        account.phase,
        Phase::Waiting,
        "the first attempt's end is old news"
    );
    account.done(
        Done::Connect {
            attempt: first,
            url: "http://localhost:8080/connect?old".to_owned(),
        },
        &mut router,
    );
    assert_eq!(account.connect_url, None);
}

#[test]
fn a_key_that_arrives_after_a_cancel_is_cancelled_on_the_site() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    account.phase = Phase::SignedOut;
    account.token = None;
    let (first, _) = sign_in_attempt(&mut account, &mut router, &jobs);
    account.page(PageRequest::Cancel, &mut router);
    account.done(
        Done::SignedIn {
            attempt: first,
            token: Zeroizing::new("late".to_owned()),
            handle: "h".to_owned(),
            name: "n".to_owned(),
        },
        &mut router,
    );
    assert_eq!(account.phase, Phase::SignedOut);
    assert!(account.token.is_none());
    let waiting: Vec<&str> = account
        .revoke
        .iter()
        .chain(account.discard.iter())
        .map(|t| t.as_str())
        .collect();
    assert!(waiting.contains(&"late"), "{waiting:?}");
    assert!(
        account.wake(Instant::now()).is_some(),
        "the key to cancel wakes the thread"
    );
}

#[test]
fn a_site_song_is_read_in_the_shape_the_site_sends() {
    let apple = serde_json::json!({"id": "k3v9x2m1qa", "title": "A", "artist": "B", "album": "C", "lengthMs": 200000, "refs": {"apple": "1440857781"}});
    let song = site_song(&apple).expect("a song");
    assert_eq!(song.source, Source::Apple);
    assert_eq!(song.reference.as_deref(), Some("1440857781"));
    let plain = serde_json::json!({"id": "k3v9x2m1qb", "title": "A", "artist": "B", "album": null, "lengthMs": 200000});
    let song = site_song(&plain).expect("a song");
    assert_eq!(song.source, Source::Pc);
    assert_eq!(song.reference, None);
}

fn change(n: usize) -> serde_json::Value {
    serde_json::json!({"songId": format!("s{n:09}"), "liked": true, "at": "2026-12-24T10:00:00.000Z",
        "song": {"id": format!("s{n:09}"), "title": format!("Song {n}"), "artist": "Band", "lengthMs": 200000}})
}

#[test]
fn site_likes_wait_for_the_page_and_none_is_dropped() {
    let (mut account, _jobs) = signed_in();
    let now = Instant::now();
    let page: Vec<serde_json::Value> = (0..SITE_PAGE).map(change).collect();
    account.likes_down(
        &serde_json::json!({"changes": page, "cursor": "c_1", "more": true}),
        now,
    );
    assert_eq!(account.saved.incoming.len(), SITE_PAGE);
    assert_eq!(account.saved.cursor.as_deref(), Some("c_1"));
    // No room for another whole page: it isn't asked for, and one that comes anyway changes nothing.
    assert!(!account.room_for_site_page());
    let next: Vec<serde_json::Value> = (SITE_PAGE..SITE_PAGE * 2).map(change).collect();
    account.likes_down(
        &serde_json::json!({"changes": next, "cursor": "c_2", "more": false}),
        now,
    );
    assert_eq!(account.saved.incoming.len(), SITE_PAGE);
    assert_eq!(account.saved.cursor.as_deref(), Some("c_1"));
    // The status hands over a part at a time, and the page's answers free the room.
    let status: serde_json::Value = serde_json::from_str(&account.take_status().unwrap()).unwrap();
    assert_eq!(
        status["likesIn"].as_array().unwrap().len(),
        INCOMING_PER_STATUS
    );
    let mut router = router();
    let ids: Vec<String> = account.saved.incoming[..INCOMING_PER_STATUS]
        .iter()
        .map(|i| i.song_id.clone())
        .collect();
    account.page(PageRequest::Applied(ids), &mut router);
    assert_eq!(
        account.saved.incoming.len(),
        SITE_PAGE - INCOMING_PER_STATUS
    );
}

#[test]
fn likes_from_the_site_reach_the_page_newest_first_after_the_unlikes() {
    let (mut account, _jobs) = signed_in();
    account.saved.merged = true;
    let at = |n: usize, day: u32, liked: bool| {
        let mut value = change(n);
        value["at"] = serde_json::json!(format!("2026-12-{day:02}T10:00:00.000Z"));
        value["liked"] = serde_json::json!(liked);
        value
    };
    let mut handed = |changes: Vec<serde_json::Value>| {
        account.likes_down(
            &serde_json::json!({"changes": changes, "cursor": "c", "more": false}),
            Instant::now(),
        );
        let status: serde_json::Value =
            serde_json::from_str(&account.take_status().unwrap()).unwrap();
        status["likesIn"]
            .as_array()
            .unwrap()
            .iter()
            .map(|like| {
                (
                    like["songId"].as_str().unwrap().to_owned(),
                    like["at"].as_u64(),
                )
            })
            .collect::<Vec<_>>()
    };
    handed(vec![at(1, 2, true), at(2, 20, true)]);
    // A later page can hold older and newer ones, and an unlike that makes room.
    let got = handed(vec![at(3, 9, true), at(4, 1, false)]);
    let ids: Vec<&str> = got.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        ids,
        ["s000000004", "s000000002", "s000000003", "s000000001"]
    );
    assert_eq!(got[1].1, parse_iso_ms("2026-12-20T10:00:00.000Z"));
}

#[test]
fn an_unlike_on_the_site_of_a_song_banana_sent_carries_banana_s_key() {
    let (mut account, _jobs) = signed_in();
    account.saved.merged = true;
    account.saved.site_keys.insert(
        "s000000001".to_owned(),
        "soundcloud:https://soundcloud.com/band/song".to_owned(),
    );
    account.saved.book.local(
        "op".to_owned(),
        Song::new(
            "Song 1",
            "Band",
            None,
            Some(200_000),
            Source::Soundcloud,
            Some("https://soundcloud.com/band/song"),
        )
        .unwrap(),
        true,
        1,
    );
    let mut unlike = change(1);
    unlike["liked"] = serde_json::json!(false);
    account.likes_down(
        &serde_json::json!({"changes": [unlike], "cursor": "c_3", "more": false}),
        Instant::now(),
    );
    let incoming = account.saved.incoming.last().expect("handed to the page");
    assert_eq!(
        incoming.key.as_deref(),
        Some("soundcloud:https://soundcloud.com/band/song")
    );
}

#[test]
fn a_song_named_after_its_file_is_never_sent() {
    let memo = Path::new(r"C:\Music\Voice memo - Dr Lee results 2026-03-02.m4a");
    assert!(!has_own_title(
        memo,
        "Voice memo - Dr Lee results 2026-03-02"
    ));
    assert!(!has_own_title(Path::new("a.mp3"), "Unknown Title"));
    assert!(has_own_title(
        Path::new(r"C:\Music\03 long way home.flac"),
        "Long Way Home"
    ));

    // A like of a PC song goes only when the host could check its title; without the library's paths, never.
    let (mut account, _jobs) = signed_in();
    let like = |source: Source, local: Option<&str>| PageLike {
        title: "Voice memo".to_owned(),
        artist: "Me".to_owned(),
        album: String::new(),
        length_ms: Some(60_000),
        source,
        reference: (source == Source::Apple).then(|| "1440857781".to_owned()),
        liked: true,
        at: None,
        local: local.map(str::to_owned),
    };
    account.likes(
        vec![
            like(Source::Pc, None),
            like(Source::Pc, Some("l.0123456789abcdef0123456789abcdef")),
        ],
        Instant::now(),
    );
    assert_eq!(account.saved.outbox.waiting_likes(), 0);
    account.likes(vec![like(Source::Apple, None)], Instant::now());
    assert_eq!(account.saved.outbox.waiting_likes(), 1);
}

#[test]
fn many_pages_of_site_likes_take_a_breath() {
    let (mut account, _jobs) = signed_in();
    let now = Instant::now();
    for n in 0..PAGES_IN_A_ROW {
        account.likes_down(
            &serde_json::json!({"changes": [change(n.into())], "cursor": "c", "more": true}),
            now,
        );
        account.saved.incoming.clear();
    }
    assert_eq!(account.next_likes_down, Some(now + SEND_AFTER));
}

#[test]
fn with_sync_off_the_site_hears_nothing_at_all() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.saved.sync = false;
    account.next_state = Some(now);
    account.next_likes_down = Some(now);
    assert_eq!(account.wake(now), None);
    account.step(&mut router, now);
    assert!(jobs.try_recv().is_err());
}

#[test]
fn a_slow_browser_connection_lets_a_cancel_through() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    // Connects and never sends a byte.
    let _quiet = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (stream, _) = listener.accept().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let later = Arc::clone(&cancel);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        later.store(true, Ordering::SeqCst);
    });
    let started = Instant::now();
    let code = net::answer_browser(
        stream,
        "state",
        &cancel,
        Instant::now() + Duration::from_secs(600),
    );
    assert!(code.is_none());
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );

    // Without a cancel, one connection has five seconds in all.
    let _quiet = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let (stream, _) = listener.accept().unwrap();
    let started = Instant::now();
    let code = net::answer_browser(
        stream,
        "state",
        &AtomicBool::new(false),
        Instant::now() + Duration::from_secs(600),
    );
    assert!(code.is_none());
    assert!(
        started.elapsed() < Duration::from_secs(7),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn the_like_book_stays_small() {
    let mut book = LikeBook::default();
    for n in 0..banana_account::MAX_MARKS + 10 {
        let song = Song::new(&format!("Song {n}"), "Band", None, None, Source::Pc, None).unwrap();
        book.local(format!("op{n}"), song, true, n as u64);
    }
    assert_eq!(book.len(), banana_account::MAX_MARKS);
    let first = Song::new("Song 0", "Band", None, None, Source::Pc, None).unwrap();
    assert!(book.mark(&first).is_none(), "the oldest went");
}

#[test]
fn a_long_file_name_is_held_back_too() {
    let stem = "a".repeat(240);
    let path = std::path::PathBuf::from(format!(r"C:\Music\{stem}.mp3"));
    assert!(!has_own_title(&path, &stem));
    // The like's song is cut to 200 characters; the host compares the page's whole title, so the cut one doesn't pass.
    let cut = Song::new(&stem, "Me", None, None, Source::Pc, None).unwrap();
    assert_eq!(cut.title.chars().count(), banana_account::MAX_TEXT_CHARS);
    assert!(
        has_own_title(&path, &cut.title),
        "the cut title alone would pass"
    );
}

#[test]
fn each_discarded_key_is_the_one_that_was_sent() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.discard.push(Zeroizing::new("second".to_owned()));
    account.step(&mut router, now);
    assert!(
        matches!(jobs.try_recv(), Ok(net::Job::Call { kind: Kind::Discard, ref token, .. }) if token.as_str() == "second")
    );
    // Another key comes while that call is out: the answer takes out the one it was for.
    account.discard.push(Zeroizing::new("third".to_owned()));
    account.done(
        Done::Answer {
            kind: Kind::Discard,
            status: 200,
            body: String::new(),
            etag: None,
        },
        &mut router,
    );
    let left: Vec<&str> = account.discard.iter().map(|t| t.as_str()).collect();
    assert_eq!(left, ["third"]);
}

#[test]
fn account_calls_go_through_the_proxy_they_are_given() {
    // A stand-in proxy on this PC: it only reads what Banana asks it, and answers nothing.
    let proxy = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = proxy.local_addr().unwrap().port();
    let site = Site {
        base: "https://banana.invalid".to_owned(),
        local: false,
    };
    let caller = std::thread::spawn(move || {
        let agent = net::agent_with(
            &site,
            Duration::from_secs(3),
            Some(ureq::Proxy::new(&format!("http://127.0.0.1:{port}")).unwrap()),
        );
        net::call(
            &agent,
            &site,
            "GET",
            "/api/v1/device/state",
            None,
            Some("key"),
            None,
        )
        .0
    });
    let (mut stream, _) = proxy.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    // The request may come in pieces: read until its first line has ended.
    let mut got = Vec::new();
    let mut chunk = [0; 256];
    while !got.windows(2).any(|w| w == b"\r\n") && got.len() < 4096 {
        let n = std::io::Read::read(&mut stream, &mut chunk).unwrap();
        if n == 0 {
            break;
        }
        got.extend_from_slice(&chunk[..n]);
    }
    let line = String::from_utf8_lossy(&got).to_string();
    assert!(line.starts_with("CONNECT banana.invalid:443"), "{line}");
    assert!(
        !line.contains("key"),
        "the key never goes to the proxy in the clear: {line}"
    );
    drop(stream);
    assert_eq!(caller.join().unwrap(), 0);
}

#[test]
fn friends_frames_carry_only_a_checked_handle_or_request_id() {
    assert_eq!(
        page_request(&frame(r#"{"do":"friends","on":true}"#)),
        Some(PageRequest::Friends(true))
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"friendAdd","handle":" @Ana "}"#)),
        Some(PageRequest::FriendAdd(" @Ana ".into()))
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"friendRemove","handle":"test-ab12"}"#)),
        Some(PageRequest::FriendRemove("test-ab12".into()))
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"friendBlock","handle":"test-ab12"}"#)),
        Some(PageRequest::FriendBlock("test-ab12".into()))
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"friendHide","id":"fr_1"}"#)),
        Some(PageRequest::FriendHide("fr_1".into()))
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"open"}"#)),
        Some(PageRequest::Open(None))
    );
    assert_eq!(
        page_request(&frame(r#"{"do":"open","handle":"ana"}"#)),
        Some(PageRequest::Open(Some("ana".into())))
    );
    for bad in [
        r#"{"do":"friends"}"#,
        r#"{"do":"friendRemove","handle":"../me"}"#,
        r#"{"do":"friendRemove","handle":"Ana"}"#,
        r#"{"do":"friendBlock"}"#,
        r#"{"do":"friendBlock","handle":"link/abc"}"#,
        r#"{"do":"friendBlock","handle":"ana","on":true}"#,
        r#"{"do":"friendHide","id":"a/b"}"#,
        r#"{"do":"open","handle":"https://x.example"}"#,
        r#"{"do":"open","id":"x"}"#,
        r#"{"do":"signIn","handle":"ana"}"#,
        r#"{"do":"tz","minutes":5,"handle":"ana"}"#,
    ] {
        assert_eq!(page_request(&frame(bad)), None, "{bad}");
    }
    let long = "a".repeat(65);
    assert_eq!(
        page_request(&frame(&format!(
            r#"{{"do":"friendAdd","handle":"{long}"}}"#
        ))),
        None
    );
    assert_eq!(friends::handle(" @Ana_1 ").as_deref(), Some("ana_1"));
    for bad in ["a", "ana smith", "ana/x", "ána", &"a".repeat(21)] {
        assert_eq!(friends::handle(bad), None, "{bad}");
    }
}

#[test]
fn what_the_site_says_of_friends_is_checked_before_the_page_sees_it() {
    let value = serde_json::json!({"friends": [
        {"handle": "ana", "name": "Ana\u{202e}\u{0007} Lima", "picture": "https://evil.example/p.png",
         "song": {"id": "k3v9x2m1qa", "title": "Song", "artist": "Band"}},
        {"handle": "bo", "name": "", "song": {"id": "NOT/AN/ID", "title": "Other", "artist": "X"}},
        {"handle": "../x", "name": "Bad", "song": {"title": "T", "artist": "A"}},
        {"handle": "cy", "name": "Cy", "song": {"title": "", "artist": "A"}},
        {"handle": "di", "name": "Di"},
    ]});
    let list = friends::parse_now(&value);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].song.id.as_deref(), Some("k3v9x2m1qa"));
    assert!(!list[0].name.chars().any(char::is_control));
    assert_eq!(
        list[1].name, "bo",
        "a friend without a name shows the handle"
    );
    assert_eq!(list[1].song.id, None, "an id that isn't one is dropped");
    let json = serde_json::to_string(&list).unwrap();
    assert!(
        !json.contains("evil.example"),
        "no picture address reaches the page"
    );

    let many: Vec<serde_json::Value> = (0..300)
        .map(|n| serde_json::json!({"handle": format!("f{n}"), "name": "F", "song": {"title": "T", "artist": "A"}}))
        .collect();
    assert_eq!(
        friends::parse_now(&serde_json::json!({ "friends": many })).len(),
        friends::MAX_FRIENDS
    );
    let requests = friends::parse_requests(&serde_json::json!({"incoming": [
        {"id": "fr_1", "handle": "ana", "name": "Ana"},
        {"id": "x y", "handle": "bo", "name": "Bo"},
    ]}));
    assert_eq!(requests.len(), 1);
}

fn answer(account: &mut Account, router: &mut Router, kind: Kind, status: u16, body: &str) {
    account.done(
        Done::Answer {
            kind,
            status,
            body: body.to_owned(),
            etag: None,
        },
        router,
    );
}

fn playing(account: &mut Account, heard: u64) {
    let song = Song::new(
        "Title",
        "Artist",
        Some("Album"),
        Some(200_000),
        Source::Pc,
        None,
    )
    .unwrap();
    account.following = Some(Following {
        listen_play: 1,
        play: Play::new("p".into(), song.clone(), 1_000, 0),
        heard,
        song,
        playing: true,
    });
}

fn call_of(
    jobs: &mpsc::Receiver<net::Job>,
) -> Option<(Kind, &'static str, String, Option<String>)> {
    match jobs.try_recv().ok()? {
        net::Job::Call {
            kind,
            method,
            path,
            body,
            ..
        } => Some((kind, method, path, body)),
        net::Job::SignIn { .. } | net::Job::Last { .. } => None,
    }
}

#[test]
fn the_song_playing_now_goes_only_when_the_site_allows_it_and_after_ten_seconds() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    playing(&mut account, 20_000);
    // The site's setting isn't known yet: nothing goes.
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none());

    account.share_now = true;
    playing(&mut account, 9_000);
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none(), "a quick skip sends nothing");

    playing(&mut account, 10_000);
    assert_eq!(account.wake(now), Some(now));
    account.step(&mut router, now);
    let (kind, method, path, body) = call_of(&jobs).expect("a call");
    assert_eq!(
        (kind, method, path.as_str()),
        (Kind::NowPut, "PUT", "/api/v1/me/now")
    );
    let body: serde_json::Value = serde_json::from_str(&body.unwrap()).unwrap();
    assert_eq!(body["song"]["title"], "Title");
    assert_eq!(
        body.get("startedAt"),
        None,
        "the site doesn't use it, so it isn't sent"
    );
    assert_eq!(body["song"].get("ref"), None);
    answer(
        &mut account,
        &mut router,
        Kind::NowPut,
        200,
        r#"{"ok":true}"#,
    );

    // Renewed after a minute, not before.
    account.step(&mut router, now + Duration::from_secs(30));
    assert!(call_of(&jobs).is_none());
    assert_eq!(account.wake(now), Some(now + NOW_EVERY));
    account.step(&mut router, now + NOW_EVERY);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::NowPut));
    answer(&mut account, &mut router, Kind::NowPut, 200, "{}");

    // A pause clears it at once.
    account.following.as_mut().unwrap().playing = false;
    assert_eq!(account.wake(now), Some(now));
    account.step(&mut router, now + NOW_EVERY);
    let (kind, method, ..) = call_of(&jobs).expect("a call");
    assert_eq!((kind, method), (Kind::NowClear, "DELETE"));
    answer(&mut account, &mut router, Kind::NowClear, 200, "{}");
    account.step(&mut router, now + NOW_EVERY);
    assert!(call_of(&jobs).is_none(), "cleared once");
}

#[test]
fn sync_off_or_no_one_clears_the_song_and_a_refusal_waits_for_the_state() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.share_now = true;
    playing(&mut account, 15_000);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::NowPut));
    answer(&mut account, &mut router, Kind::NowPut, 200, "{}");

    // Sync off: the song is cleared before the site hears of the switch, and nothing else goes.
    account.page(PageRequest::Sync(false), &mut router);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::NowClear));
    answer(&mut account, &mut router, Kind::NowClear, 200, "{}");
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::SetSync));
    answer(
        &mut account,
        &mut router,
        Kind::SetSync,
        200,
        r#"{"sync":"off","listeningNow":"friends"}"#,
    );
    playing(&mut account, 15_000);
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none());

    // Sync on again, but the site says "No one".
    account.page(PageRequest::Sync(true), &mut router);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::SetSync));
    answer(
        &mut account,
        &mut router,
        Kind::SetSync,
        200,
        r#"{"sync":"on","listeningNow":"no-one","historyPaused":false}"#,
    );
    playing(&mut account, 15_000);
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none());

    // Allowed, then refused by the site: nothing more until the next state answer.
    account.share_now = true;
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::NowPut));
    answer(
        &mut account,
        &mut router,
        Kind::NowPut,
        409,
        r#"{"error":"conflict","reason":"notShared"}"#,
    );
    assert!(account.failures == 0, "a refusal is not a failure");
    account.step(&mut router, now + NOW_EVERY);
    assert!(call_of(&jobs).is_none());
    answer(
        &mut account,
        &mut router,
        Kind::State,
        200,
        r#"{"sync":"on","listeningNow":"everyone","historyPaused":false}"#,
    );
    account.step(&mut router, now + NOW_EVERY);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::NowPut));
}

#[test]
fn the_friends_list_is_read_only_while_it_shows_and_at_most_every_30_seconds() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.next_state = Some(now + STATE_EVERY);
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none(), "closed: no list");

    account.friends.set_open(true, now);
    account.step(&mut router, now);
    let (kind, method, path, _) = call_of(&jobs).expect("a call");
    assert_eq!(
        (kind, method, path.as_str()),
        (Kind::FriendsNow, "GET", "/api/v1/me/friends/now")
    );
    account.done(
        Done::Answer {
            kind: Kind::FriendsNow,
            status: 200,
            body: r#"{"friends":[{"handle":"ana","name":"Ana","song":{"id":null,"title":"T","artist":"A"}}]}"#.into(),
            etag: Some("\"v1\"".into()),
        },
        &mut router,
    );
    assert_eq!(account.friends.list.len(), 1);
    // Requests and the friends count follow, one call at a time.
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendRequests));
    answer(
        &mut account,
        &mut router,
        Kind::FriendRequests,
        200,
        r#"{"incoming":[{"id":"fr_1","handle":"bo","name":"Bo"}],"outgoing":[]}"#,
    );
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendsAll));
    answer(
        &mut account,
        &mut router,
        Kind::FriendsAll,
        200,
        r#"{"friends":[{"handle":"ana","name":"Ana"}]}"#,
    );

    // Closed and opened again at once: the list isn't asked for again within 30 seconds.
    account.friends.set_open(false, now);
    account.friends.set_open(true, now + Duration::from_secs(5));
    account.step(&mut router, now + Duration::from_secs(5));
    assert!(call_of(&jobs).is_none());
    account.step(&mut router, now + friends::LIST_EVERY);
    match jobs.try_recv() {
        Ok(net::Job::Call {
            kind: Kind::FriendsNow,
            etag,
            ..
        }) => {
            assert_eq!(etag.as_deref(), Some("\"v1\""));
        }
        other => panic!("{other:?}"),
    }
    // Unchanged: the list stays.
    answer(&mut account, &mut router, Kind::FriendsNow, 304, "");
    assert_eq!(account.friends.list.len(), 1);

    // "Not now" hides the request in the app; with Sync off the page gets no friends at all.
    account.page(PageRequest::FriendHide("fr_1".into()), &mut router);
    let status: serde_json::Value = serde_json::from_str(&account.take_status().unwrap()).unwrap();
    assert_eq!(
        status["friends"]["incoming"].as_array().map(Vec::len),
        Some(0)
    );
    assert_eq!(status["friends"]["count"], 1);
    account.saved.sync = false;
    let status: serde_json::Value = serde_json::from_str(&account.take_status().unwrap()).unwrap();
    assert!(status.get("friends").is_none());
}

#[test]
fn a_friend_request_goes_once_and_the_answer_is_told_without_saying_who_exists() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.next_state = Some(now + STATE_EVERY);
    account.page(PageRequest::FriendAdd("not a name".into()), &mut router);
    assert_eq!(
        account.friends.note.as_ref().map(|n| n.1),
        Some(Note::NoOne)
    );
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none());

    account.page(PageRequest::FriendAdd("@Ana".into()), &mut router);
    account.step(&mut router, now);
    let (kind, method, path, body) = call_of(&jobs).expect("a call");
    assert_eq!(
        (kind, method, path.as_str()),
        (Kind::FriendAdd, "POST", "/api/v1/me/friends/requests")
    );
    assert_eq!(body.as_deref(), Some(r#"{"handle":"ana"}"#));
    answer(
        &mut account,
        &mut router,
        Kind::FriendAdd,
        200,
        r#"{"sent":true}"#,
    );
    assert_eq!(account.friends.note.as_ref().map(|n| n.1), Some(Note::Sent));
    assert!(account.friends.ops.is_empty());

    account.page(PageRequest::FriendAdd("bo".into()), &mut router);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendAdd));
    answer(
        &mut account,
        &mut router,
        Kind::FriendAdd,
        429,
        r#"{"error":"slowDown","reason":"newAccount"}"#,
    );
    assert_eq!(
        account.friends.note.as_ref().map(|n| n.1),
        Some(Note::NewAccount)
    );
    assert_eq!(account.failures, 0);

    account.friends.list = friends::parse_now(&serde_json::json!({"friends": [
        {"handle": "ana", "name": "Ana", "song": {"title": "T", "artist": "A"}}]}));
    account.page(PageRequest::FriendRemove("ana".into()), &mut router);
    account.step(&mut router, now);
    let (kind, method, path, _) = call_of(&jobs).expect("a call");
    assert_eq!(
        (kind, method, path.as_str()),
        (Kind::FriendRemove, "DELETE", "/api/v1/me/friends/ana")
    );
    answer(
        &mut account,
        &mut router,
        Kind::FriendRemove,
        200,
        r#"{"ok":true}"#,
    );
    assert!(account.friends.list.is_empty());
}

#[test]
fn a_blocked_friend_leaves_the_list_and_a_no_signs_nobody_out() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.next_state = Some(now + STATE_EVERY);
    account.friends.take_all(&serde_json::json!({"friends": [
        {"handle": "ana", "name": "Ana"}, {"handle": "bo", "name": "Bo"}]}));

    // A site that doesn't let the app block yet answers 401. The friend stays, and so does the sign-in.
    const BOTH: &str =
        r#"{"friends": [{"handle": "ana", "name": "Ana"}, {"handle": "bo", "name": "Bo"}]}"#;
    // The friends are read first, then the block goes.
    account.page(PageRequest::FriendBlock("ana".into()), &mut router);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendsAll));
    answer(&mut account, &mut router, Kind::FriendsAll, 200, BOTH);
    account.step(&mut router, now);
    let (kind, method, path, body) = call_of(&jobs).expect("a call");
    assert_eq!(
        (kind, method, path.as_str(), body),
        (Kind::FriendBlock, "PUT", "/api/v1/me/blocks/ana", None)
    );
    answer(&mut account, &mut router, Kind::FriendBlock, 401, "{}");
    assert!(account.signed_in());
    assert_eq!(account.friends.all.len(), 2);
    assert_eq!(
        account.friends.note.as_ref().map(|n| n.1),
        Some(Note::Failed)
    );
    // The state call says whether the key still counts.
    account.step(&mut router, Instant::now());
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::State));
    answer(&mut account, &mut router, Kind::State, 200, "{}");

    account.page(PageRequest::FriendBlock("ana".into()), &mut router);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendsAll));
    answer(&mut account, &mut router, Kind::FriendsAll, 200, BOTH);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendBlock));
    answer(
        &mut account,
        &mut router,
        Kind::FriendBlock,
        200,
        r#"{"ok":true}"#,
    );
    let left: Vec<&str> = account
        .friends
        .all
        .iter()
        .map(|f| f.handle.as_str())
        .collect();
    assert_eq!(left, ["bo"]);
    assert_eq!(account.friends.count, Some(1));
    assert_eq!(
        account.friends.note.as_ref().map(|n| (n.1, n.2.as_deref())),
        Some((Note::Blocked, Some("Ana")))
    );

    // Nothing goes with Sync off.
    account.saved.sync = false;
    account.page(PageRequest::FriendBlock("bo".into()), &mut router);
    assert!(account.friends.ops.is_empty());
}

#[test]
fn a_friend_renamed_since_the_last_read_is_not_called_blocked() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.next_state = Some(now + STATE_EVERY);
    account
        .friends
        .take_all(&serde_json::json!({"friends": [{"handle": "ana", "name": "Ana"}]}));
    let note = |account: &Account| account.friends.note.clone().map(|n| (n.1, n.2));

    account.page(PageRequest::FriendBlock("ana".into()), &mut router);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendsAll));
    answer(
        &mut account,
        &mut router,
        Kind::FriendsAll,
        200,
        r#"{"friends": [{"handle": "ana-b", "name": "Ana"}]}"#,
    );
    assert_eq!(note(&account), Some((Note::NotBlocked, Some("Ana".into()))));
    assert!(account.friends.ops.is_empty());
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none(), "no block is sent");
    assert_eq!(
        account.friends.all[0].handle, "ana-b",
        "the page has the new name"
    );

    // When the friends can't be read, nothing is sent either.
    account.page(PageRequest::FriendBlock("ana-b".into()), &mut router);
    account.step(&mut router, now);
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendsAll));
    answer(&mut account, &mut router, Kind::FriendsAll, 0, "");
    assert_eq!(note(&account), Some((Note::Failed, None)));
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none());
}

#[test]
fn a_new_friend_is_told_once() {
    let mut friends = friends::Friends::default();
    friends.take_all(&serde_json::json!({"friends": [{"handle": "ana", "name": "Ana"}]}));
    assert!(friends.note.is_none(), "the first list is what there was");
    friends.take_all(&serde_json::json!({"friends": [{"handle": "ana", "name": "Ana"}, {"handle": "bo", "name": "Bo"}]}));
    assert_eq!(
        friends.note.as_ref().map(|n| (n.1, n.2.as_deref())),
        Some((Note::NewFriend, Some("Bo")))
    );
    let n = friends.note.as_ref().map(|n| n.0);
    friends.take_all(&serde_json::json!({"friends": [{"handle": "ana", "name": "Ana"}, {"handle": "bo", "name": "Bo"}]}));
    assert_eq!(friends.note.as_ref().map(|n| n.0), n);
}

#[test]
fn opening_the_site_goes_only_to_its_own_pages() {
    let (mut account, _jobs) = signed_in();
    let mut router = router();
    account.page(PageRequest::Open(Some("ana".into())), &mut router);
    assert_eq!(
        account.opened.as_deref(),
        Some("http://localhost:8080/u/ana")
    );
    account.page(PageRequest::Open(None), &mut router);
    assert_eq!(
        account.opened.as_deref(),
        Some("http://localhost:8080/friends")
    );
}

/// Takes the next call and gives its answer. Returns its method and path, or `None` when no call waits.
fn reply(
    account: &mut Account,
    jobs: &mpsc::Receiver<net::Job>,
    router: &mut Router,
    status: u16,
    body: &str,
) -> Option<String> {
    account.step(router, Instant::now());
    let Ok(net::Job::Call {
        kind, method, path, ..
    }) = jobs.try_recv()
    else {
        return None;
    };
    account.done(
        Done::Answer {
            kind,
            status,
            body: body.to_owned(),
            etag: None,
        },
        router,
    );
    Some(format!("{method} {path}"))
}

fn deletion(account: &mut Account) -> serde_json::Value {
    account.shown = None;
    let status: serde_json::Value = serde_json::from_str(&account.take_status().unwrap()).unwrap();
    status["deletion"].clone()
}

const LEAVING: &str = r#"{"historyPaused":false,"sync":"on","handle":"ana","name":"Ana","deletion":{"at":"2026-12-24T16:54:53.785Z","from":"2027-01-07T16:54:53.785Z"}}"#;
const STAYING: &str = r#"{"historyPaused":false,"sync":"on","handle":"ana","name":"Ana"}"#;

#[test]
fn a_waiting_deletion_is_shown_and_keep_my_account_stops_it() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    assert!(deletion(&mut account).is_null());
    // Nothing waits, so the button's request does nothing.
    account.page(PageRequest::Keep, &mut router);
    assert!(!account.saved.keep);

    account.next_state = Some(Instant::now());
    let state = reply(&mut account, &jobs, &mut router, 200, LEAVING);
    assert_eq!(state.as_deref(), Some("GET /api/v1/device/state"));
    let from = parse_iso_ms("2027-01-07T16:54:53.785Z").unwrap();
    assert_eq!(
        deletion(&mut account),
        serde_json::json!({"from": from, "keep": ""})
    );

    // Pressed: it goes before everything else, and a quit in between doesn't lose it.
    account.next_state = Some(Instant::now());
    account.page(PageRequest::Keep, &mut router);
    assert_eq!(deletion(&mut account)["keep"], "sending");
    let saved: Saved =
        serde_json::from_str(&serde_json::to_string(&account.saved).unwrap()).unwrap();
    assert!(saved.keep && saved.deletes_at == Some(from));
    let keep = reply(&mut account, &jobs, &mut router, 200, r#"{"ok":true}"#);
    assert_eq!(keep.as_deref(), Some("POST /api/v1/me/keep"));
    assert!(deletion(&mut account).is_null());
    assert!(!account.saved.keep);
}

#[test]
fn keep_my_account_is_tried_until_the_website_has_it_also_with_sync_off() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    account.saved.sync = false;
    account.saved.deletes_at = Some(5);
    account.page(PageRequest::Keep, &mut router);
    let now = Instant::now();
    assert!(account.wake(now).is_some());
    assert!(reply(&mut account, &jobs, &mut router, 0, "").is_some());
    assert_eq!(deletion(&mut account)["keep"], "waiting");
    // This Banana is too old for the website: the page names the way that still works, and the no is kept.
    account.page(PageRequest::Keep, &mut router);
    assert!(reply(&mut account, &jobs, &mut router, 426, "").is_some());
    assert_eq!(deletion(&mut account)["keep"], "tooOld");
    account.page(PageRequest::Keep, &mut router);
    assert!(reply(&mut account, &jobs, &mut router, 0, "").is_some());
    // It waits a minute, unless the button is pressed again.
    assert!(reply(&mut account, &jobs, &mut router, 200, "{}").is_none());
    assert!(account.wake(now).unwrap() >= now + Duration::from_secs(59));
    account.page(PageRequest::Keep, &mut router);
    assert!(reply(&mut account, &jobs, &mut router, 503, "").is_some());
    assert!(account.saved.keep);
    account.page(PageRequest::Keep, &mut router);
    assert!(reply(&mut account, &jobs, &mut router, 200, r#"{"ok":true}"#).is_some());
    assert!(deletion(&mut account).is_null());
    // With Sync off the website hears nothing more.
    assert!(reply(&mut account, &jobs, &mut router, 200, "{}").is_none());
}

#[test]
fn a_no_from_the_website_holds_nothing_back_and_the_page_says_so() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    account.saved.deletes_at = Some(5);
    account.page(PageRequest::Keep, &mut router);
    assert!(reply(&mut account, &jobs, &mut router, 404, "").is_some());
    assert_eq!(deletion(&mut account)["keep"], "refused");
    account.next_state = Some(Instant::now());
    let next = reply(&mut account, &jobs, &mut router, 200, STAYING);
    assert_eq!(next.as_deref(), Some("GET /api/v1/device/state"));
    assert!(
        deletion(&mut account).is_null(),
        "stopped on the website meanwhile"
    );
}

#[test]
fn a_deletion_whose_day_cannot_be_read_is_still_shown_and_signing_out_forgets_it() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    account.next_state = Some(Instant::now());
    reply(
        &mut account,
        &jobs,
        &mut router,
        200,
        r#"{"deletion":{"from":"next week"}}"#,
    );
    assert_eq!(deletion(&mut account)["from"], 0);
    // The key doesn't open the site any more: the account is gone, or this PC was disconnected.
    account.next_state = Some(Instant::now());
    reply(&mut account, &jobs, &mut router, 401, "");
    assert!(deletion(&mut account).is_null());
    assert_eq!(account.saved.deletes_at, None);
}

#[test]
fn a_list_that_can_t_be_read_says_so_and_goes_once_the_site_would_have_forgotten_it() {
    let mut friends = friends::Friends::default();
    let now = Instant::now();
    let body = || serde_json::json!({"friends": [{"handle": "ana", "name": "Ana", "song": {"title": "T", "artist": "A"}}]});
    friends.take_now(200, body, None, now);
    assert_eq!((friends.list.len(), friends.offline), (1, false));
    // A failure soon after: the list stays, and the view says the site can't be reached.
    friends.take_now(
        0,
        serde_json::Value::default,
        None,
        now + Duration::from_secs(60),
    );
    assert_eq!((friends.list.len(), friends.offline), (1, true));
    // Past the 3 minutes the site keeps a song: it goes.
    friends.take_now(
        503,
        serde_json::Value::default,
        None,
        now + friends::LIST_KEPT,
    );
    assert!(friends.list.is_empty());
    // Asked too often is no failure.
    let mut fresh = friends::Friends::default();
    fresh.take_now(429, serde_json::Value::default, None, now);
    assert!(!fresh.offline);
    friends.take_now(
        304,
        serde_json::Value::default,
        None,
        now + friends::LIST_KEPT,
    );
    assert!(!friends.offline && friends.loaded);
}

const NAME: &str = "/media/p/abcdefghijklmnopqrstuv.jpg";

/// A JPEG's parts without any picture data: 256 by 256 unless told otherwise.
fn jpeg(height: u8) -> Vec<u8> {
    let mut b = vec![0xff, 0xd8, 0xff, 0xdb, 0, 3, 0];
    b.extend([0xff, 0xc0, 0, 11, 8, height, 0, 1, 0, 1, 1, 0x11, 0]);
    b.extend([0xff, 0xda, 0, 2, 7, 7, 0xff, 0xd9]);
    b
}

#[test]
fn a_change_on_the_site_is_read_at_the_next_open_signal_and_only_then() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.friends.set_open(true, now);
    account.friends.next_list = Some(now + friends::LIST_KEPT);
    let read = |account: &mut Account, router: &mut Router, body: &str| {
        for kind in [Kind::FriendRequests, Kind::FriendsAll] {
            account.step(router, Instant::now());
            assert_eq!(call_of(&jobs).map(|c| c.0), Some(kind));
            answer(account, router, kind, 200, body);
        }
        account.step(router, Instant::now());
        assert!(call_of(&jobs).is_none());
    };
    read(&mut account, &mut router, r#"{"friends":[],"incoming":[]}"#);

    let open = |rev: &str| format!(r#"{{"ok":true,"invites":[],"friends":"{rev}"}}"#);
    answer(&mut account, &mut router, Kind::MashOpen, 200, &open("a1"));
    read(&mut account, &mut router, r#"{"friends":[],"incoming":[]}"#);
    // Nothing changed: nothing is read, not in the next minutes either.
    answer(&mut account, &mut router, Kind::MashOpen, 200, &open("a1"));
    account.step(&mut router, Instant::now() + Duration::from_secs(120));
    assert!(call_of(&jobs).is_none());
    // Accepted on the website.
    answer(&mut account, &mut router, Kind::MashOpen, 200, &open("b2"));
    read(
        &mut account,
        &mut router,
        r#"{"friends":[{"handle":"ana","name":"Ana"}],"incoming":[]}"#,
    );
    assert_eq!(account.friends.all.len(), 1);

    // Closed: only the requests are read, for the mark on the button.
    account.friends.set_open(false, now);
    let hidden = r#"{"error":"conflict","reason":"notShared","friends":"c3"}"#;
    answer(&mut account, &mut router, Kind::MashOpen, 409, hidden);
    account.step(&mut router, Instant::now());
    assert_eq!(call_of(&jobs).map(|c| c.0), Some(Kind::FriendRequests));
    answer(&mut account, &mut router, Kind::FriendRequests, 200, "{}");
    account.step(&mut router, Instant::now());
    assert!(call_of(&jobs).is_none());
}

#[test]
fn a_site_that_does_not_say_what_changed_is_asked_every_minute_while_the_view_shows() {
    let mut friends = friends::Friends::default();
    let now = Instant::now();
    friends.changed(&serde_json::json!({"ok": true, "invites": []}), now);
    assert_eq!(friends.next_requests, None);
    assert_eq!(friends.next_read(200), friends::ASK_EVERY);
    friends.changed(&serde_json::json!({"friends": "a1"}), now);
    assert_eq!(friends.next_read(200), friends::OPEN_EVERY);
    // A read that failed is made up for soon, or the change it was for would be missed.
    assert!(friends.next_read(0) <= Duration::from_secs(30));
}

#[test]
fn bringing_the_window_to_the_front_reads_the_friends_again() {
    let mut friends = friends::Friends::default();
    let now = Instant::now();
    friends.set_open(true, now);
    friends.last_all = Some(now);
    friends.next_all = Some(now + friends::OPEN_EVERY);
    friends.set_open(true, now + Duration::from_secs(2));
    assert_eq!(friends.next_all, Some(now + friends::AGAIN_AFTER));
}

#[test]
fn only_a_picture_in_the_site_s_own_form_is_asked_for() {
    for good in ["face:1", "face:6", NAME] {
        assert_eq!(pictures::site_form(good), Some(good));
    }
    for bad in [
        "",
        "face:0",
        "face:7",
        "face:12",
        "face:",
        "https://evil.example/media/p/abcdefghijklmnopqrstuv.jpg",
        "/media/p/abcdefghijklmnopqrstu.jpg",
        "/media/p/abcdefghijklmnopqrs/uv.jpg",
        "/media/p/../../api/v1/me.jpg",
        "/media/p/abcdefghijklmnopqrstuv.png",
        "/media/p/abcdefghijklmnopqrstuv.jpg?x",
        "//evil.example/abcdefghijklmnopqrstuv.jpg",
    ] {
        assert_eq!(pictures::site_form(bad), None, "{bad}");
    }
    assert!(pictures::is_picture(&jpeg(1)));
    assert!(!pictures::is_picture(&jpeg(2)), "another size");
    assert!(!pictures::is_picture(&jpeg(1)[..20]), "cut off");
    assert!(!pictures::is_picture(b"<svg onload=x>"));
}

/// A site on this PC that answers `answers` requests on the first connection and closes each connection after that.
/// Gives the request lines it read, and how many connections came.
fn quit_site(answers: usize) -> (Site, std::thread::JoinHandle<(Vec<String>, usize)>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    // Not "localhost", which is tried as `::1` first.
    let site = Site {
        base: format!("http://127.0.0.1:{port}"),
        local: true,
    };
    let server = std::thread::spawn(move || {
        let (mut lines, mut connections) = (Vec::new(), 0);
        while let Ok((stream, _)) = listener.accept() {
            connections += 1;
            let mut reader = BufReader::new(stream);
            loop {
                let (mut first, mut length) = (String::new(), 0);
                if reader.read_line(&mut first).unwrap_or(0) == 0 {
                    break;
                }
                if first.starts_with("STOP") {
                    return (lines, connections - 1);
                }
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    let line = line.to_ascii_lowercase();
                    if let Some(n) = line.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let _ = reader.read_exact(&mut vec![0; length]);
                lines.push(first.trim().trim_end_matches(" HTTP/1.1").to_owned());
                if lines.len() > answers {
                    break;
                }
                let answer = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
                reader.get_mut().write_all(answer.as_bytes()).unwrap();
            }
        }
        (lines, connections)
    });
    (site, server)
}

/// A signed-in account with a file of its own. The second value is what that file holds now.
fn with_file(name: &str) -> (Account, mpsc::Receiver<net::Job>, impl Fn() -> Saved) {
    let file = std::env::temp_dir().join(format!("banana-{name}-{}.json", std::process::id()));
    let _ = fs::remove_file(&file);
    let (mut account, jobs) = signed_in();
    account.file = Some(file.clone());
    // Something was saved a moment ago, so the next save would wait.
    account.last_save = Some(Instant::now());
    let read = move || {
        let text = fs::read_to_string(&file).unwrap_or_default();
        let _ = fs::remove_file(&file);
        serde_json::from_str(&text).unwrap_or_default()
    };
    (account, jobs, read)
}

#[test]
fn a_like_is_on_disk_at_once() {
    let like = |n: usize| {
        serde_json::from_value::<PageLike>(serde_json::json!({
            "title": format!("Song {n}"), "artist": "Band", "album": "", "source": "apple",
            "ref": (1000 + n).to_string(), "liked": true, "at": 5
        }))
        .unwrap()
    };
    let (mut account, _jobs, on_disk) = with_file("like-at-once");
    let mut router = router();
    // Many old likes at once: only the last batch is written, with all of them.
    account.page(
        PageRequest::Likes((0..MAX_PAGE_CHANGES).map(like).collect()),
        &mut router,
    );
    assert_eq!(on_disk().outbox.waiting_likes(), 0);
    account.page(PageRequest::Likes(vec![like(99)]), &mut router);
    assert_eq!(on_disk().outbox.waiting_likes(), MAX_PAGE_CHANGES + 1);
}

#[test]
fn the_sync_switch_is_on_disk_at_once() {
    let (mut account, _jobs, on_disk) = with_file("sync-at-once");
    account.page(PageRequest::Sync(false), &mut router());
    assert!(!on_disk().sync);
}

#[test]
fn sync_switched_twice_leaves_the_site_with_the_newer_choice() {
    let (mut account, jobs) = signed_in();
    let mut router = router();
    let now = Instant::now();
    account.next_state = Some(now + STATE_EVERY);
    account.page(PageRequest::Sync(false), &mut router);
    account.step(&mut router, now);
    let body = |job: Option<(Kind, &'static str, String, Option<String>)>| job.and_then(|j| j.3);
    assert_eq!(body(call_of(&jobs)).as_deref(), Some(r#"{"sync":"off"}"#));
    account.page(PageRequest::Sync(true), &mut router);

    // Banana ends now: the newer choice goes after the call that is out.
    let calls = account.last_calls();
    assert_eq!(
        calls.iter().map(|c| c.path).collect::<Vec<_>>(),
        ["/api/v1/device/state"]
    );
    // It stays open: the same, once the first call is answered.
    answer(&mut account, &mut router, Kind::SetSync, 200, "{}");
    account.step(&mut router, now);
    assert_eq!(body(call_of(&jobs)).as_deref(), Some(r#"{"sync":"on"}"#));
    assert!(
        account.last_calls().is_empty(),
        "the call that is out has the last choice"
    );
    answer(&mut account, &mut router, Kind::SetSync, 200, "{}");
    account.step(&mut router, now);
    assert!(call_of(&jobs).is_none_or(|c| c.0 != Kind::SetSync));
}

#[test]
fn the_last_calls_say_first_that_nothing_plays_and_stop_once_the_site_is_gone() {
    use std::io::Write;
    let all = [
        "DELETE /api/v1/me/now",
        "PUT /api/v1/device/state",
        "POST /api/v1/me/keep",
        "POST /api/v1/me/plays",
    ];
    // How many calls the site answers, and which ones it then hears of: the one after the last answer gets none.
    for (answers, heard) in [(9, 4), (1, 2), (0, 1)] {
        let (mut account, _jobs) = signed_in();
        let mut router = router();
        account.saved.keep = true;
        account.sync_told = false;
        account.now_shared = Some(1);
        playing(&mut account, 0);
        let play = account.following.as_mut().unwrap().play.hear(200_000);
        account.saved.outbox.push_play(play.expect("a play"));
        account.following = None;
        let (site, server) = quit_site(answers);
        let port = site.base.rsplit(':').next().unwrap().to_owned();
        let (back, gone) = mpsc::channel();
        account.jobs = net::start(site.clone(), back);
        account.site = Some(site);
        // Nobody reads the account thread's answers any more once Banana ends.
        drop(gone);
        account.save_last(&mut router);
        let (telling, told) = mpsc::channel();
        account.tell_last(telling);
        assert_eq!(
            told.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        // The account's thread ends with it and closes its connection, so the site can take the next one.
        account.jobs = None;
        std::net::TcpStream::connect(format!("127.0.0.1:{port}"))
            .unwrap()
            .write_all(b"STOP\n")
            .unwrap();
        let (lines, connections) = server.join().unwrap();
        assert_eq!(lines, all[..heard], "{answers} answered");
        assert_eq!(connections, 1, "{answers} answered");
        // Nothing is taken as sent: what the site didn't hear goes out at the next start.
        assert!(account.saved.keep);
        assert_eq!(account.saved.outbox.waiting_plays(), 1);
    }
}

#[test]
fn banana_ends_at_once_unless_the_site_has_something_to_hear() {
    let last = |account: &mut Account, jobs: &mpsc::Receiver<net::Job>| {
        let (telling, told) = mpsc::channel();
        account.tell_last(telling);
        match jobs.try_recv() {
            Ok(net::Job::Last { calls, .. }) => Some(calls.iter().map(|c| c.path).collect()),
            Ok(job) => panic!("{job:?}"),
            Err(_) => {
                assert_eq!(told.try_recv(), Err(mpsc::TryRecvError::Disconnected));
                None::<Vec<_>>
            }
        }
    };
    // Signed out, signed in with nothing to say, and while Banana only reads something.
    let (mut account, jobs) = signed_in();
    account.token = None;
    account.phase = Phase::SignedOut;
    assert_eq!(last(&mut account, &jobs), None);
    let (mut account, jobs) = signed_in();
    assert_eq!(last(&mut account, &jobs), None);
    account.busy = Some(Kind::LikesDown);
    assert_eq!(last(&mut account, &jobs), None);
    // A song paused a moment ago: the call that says so is still out.
    account.busy = Some(Kind::NowClear);
    assert_eq!(last(&mut account, &jobs), Some(vec![]));
    // A song sent a moment ago: the word that it ended comes after it.
    account.busy = Some(Kind::NowPut);
    account.now_shared = Some(1);
    assert_eq!(last(&mut account, &jobs), Some(vec!["/api/v1/me/now"]));
    // Signed out a moment ago: the key goes, and the song with it.
    let (mut account, jobs) = signed_in();
    account.revoke = account.token.take();
    account.phase = Phase::SignedOut;
    assert_eq!(
        last(&mut account, &jobs),
        Some(vec!["/api/v1/device/revoke"])
    );
}

#[test]
fn a_picture_reaches_the_page_as_a_local_path_and_a_failed_one_is_not_asked_for_at_once() {
    let (mut account, _jobs) = signed_in();
    let mut router = router();
    let (want, wanted) = mpsc::channel();
    let art = Arc::new(MemoryArt::default());
    account.pictures = Some(pictures::Pictures::new(Arc::clone(&art), want));
    let body = format!(
        r#"{{"friends":[{{"handle":"ana","name":"Ana","picture":"{NAME}"}},{{"handle":"bo","name":"Bo","picture":"face:3"}},
        {{"handle":"cy","name":"Cy","picture":"https://evil.example/x.jpg"}},{{"handle":"di","name":"Di","picture":null}}]}}"#
    );
    answer(&mut account, &mut router, Kind::FriendsAll, 200, &body);
    let pics = |account: &mut Account| -> Vec<Option<String>> {
        account.shown = None;
        let text = account.take_status().unwrap();
        assert!(!text.contains("/media/p/") && !text.contains("evil.example"));
        let status: serde_json::Value = serde_json::from_str(&text).unwrap();
        let all = status["friends"]["all"].as_array().unwrap();
        all.iter()
            .map(|f| f["pic"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(
        pics(&mut account),
        [None, Some("face:3".into()), None, None]
    );
    assert_eq!(wanted.try_recv().as_deref(), Ok(NAME));
    pics(&mut account);
    assert!(wanted.try_recv().is_err(), "asked for once");
    account.handle(AccountMsg::Picture(NAME.into(), None), &mut router);
    assert_eq!(pics(&mut account)[0], None);
    assert!(wanted.try_recv().is_err(), "not again at once");

    let now = Instant::now() + Duration::from_secs(61);
    let pictures = account.pictures.as_mut().unwrap();
    assert_eq!(pictures.for_page(NAME, now), None);
    assert_eq!(wanted.try_recv().as_deref(), Ok(NAME));
    account.handle(AccountMsg::Picture(NAME.into(), Some(jpeg(1))), &mut router);
    let path = pics(&mut account)[0].clone().expect("a path");
    assert!(art.holds(&path));
}
