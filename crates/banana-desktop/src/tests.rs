use crate::config::*;

/// How long a test waits for something that must arrive. It only keeps a broken test from hanging forever, so it is
/// far longer than a slow computer needs. A test that proves speed has its own limit.
pub(crate) const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

/// The status the account's and Listen together's scripts get when the core starts, in a build with those features. A
/// test that counts the core's events leaves it out, so it sees the same events in every build.
pub(crate) fn feature_status(event: &crate::core_thread::CoreEvent) -> bool {
    #[cfg(all(feature = "accounts", windows))]
    if matches!(event, crate::core_thread::CoreEvent::Account(_)) {
        return true;
    }
    #[cfg(feature = "listen-together")]
    if matches!(event, crate::core_thread::CoreEvent::Listen(_)) {
        return true;
    }
    let _ = event;
    false
}

const HTTPS_ROOT: &str = "https://banana.localhost/";
const CUSTOM_ROOT: &str = "banana://localhost/";
const INVALID_NAV_URLS: &[&str] = &[
    CUSTOM_ROOT,
    "http://banana.localhost/",
    "https://banana.localhost",
    "https://banana.localhost/x",
    "https://banana.evil.com/",
    "https://banana.localhost.evil.test/",
    "https://banana.localhost:443/",
    "https://banana.localhost/?key=value",
    "https://banana.localhost/#fragment",
    "about:blank",
    "data:text/html,hello",
    "javascript:void(0)",
    "https://LOCALHOST/",
    "https://example.com/",
    "file:///tmp/index.html",
];

#[test]
fn t_origin_pins_single_https_custom_protocol_origin() {
    assert_eq!(UI_ORIGIN, "https://banana.localhost");
    assert_eq!(ORIGIN_ALLOWLIST, &["https://banana.localhost"]);
    assert_eq!(CUSTOM_SCHEME, "banana");
    assert_eq!(INITIAL_URL, CUSTOM_ROOT);
}

#[test]
fn t_window_constants_pin_class_and_title() {
    assert_eq!(WINDOW_CLASS, "Banana.Main");
    assert_eq!(WINDOW_TITLE, "Banana");
}

#[test]
fn t_nav_allows_only_root_ui_origin_and_denies_new_windows() {
    assert!(is_navigation_allowed(HTTPS_ROOT));
    assert!(!is_navigation_allowed(CUSTOM_ROOT));
    assert!(!is_new_window_allowed(HTTPS_ROOT));
    for uri in INVALID_NAV_URLS {
        assert!(!is_navigation_allowed(uri), "{uri}");
        assert!(!is_new_window_allowed(uri), "{uri}");
    }
}

#[test]
fn t_external_links_are_only_the_service_pages_banana_links_to() {
    for uri in [
        "https://soundcloud.com/",
        "https://soundcloud.com/artist",
        "https://soundcloud.com/artist/track",
        "https://soundcloud.com/artist/sets/mix",
        "https://music.apple.com/us/song/1440857781",
        "https://music.apple.com/gb/song/i.AbC_1-2",
        "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT",
        "https://open.spotify.com/artist/4cOdK2wGLETKBW3PvgPWqT",
        "https://open.spotify.com/album/4cOdK2wGLETKBW3PvgPWqT",
        "https://github.com/banana-music/banana/blob/main/TERMS.md",
        "https://github.com/banana-music/banana/blob/main/PRIVACY.md",
    ] {
        assert_eq!(external_link(uri), Some(uri));
    }
    for uri in INVALID_NAV_URLS.iter().copied().chain([
        "https://music.apple.com/",
        "https://music.apple.com/us/song/",
        "https://music.apple.com/us/album/1440857781",
        "https://music.apple.com/US/song/1440857781",
        "https://music.apple.com/usa/song/1440857781",
        "https://music.apple.com/us/song/1440857781/",
        "https://music.apple.com/us/song/1440857781?i=1",
        "https://music.apple.com/us/song/..",
        "https://music.apple.com/us/song/a/b",
        "https://music.apple.com.evil.test/us/song/1440857781",
        "http://music.apple.com/us/song/1440857781",
        "https://open.spotify.com/track/",
        "https://open.spotify.com/track/short",
        "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqTX",
        "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPW\" & calc",
        "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=1",
        "https://open.spotify.com/album/4cOdK2wGLETKBW3PvgPWqT/x",
        "https://open.spotify.com/playlist/4cOdK2wGLETKBW3PvgPWqT",
        "https://open.spotify.com.evil.test/track/4cOdK2wGLETKBW3PvgPWqT",
        "spotify:track:4cOdK2wGLETKBW3PvgPWqT",
        "https://github.com/",
        "https://github.com/banana-music/banana",
        "https://github.com/banana-music/banana/blob/main/README.md",
        "https://github.com/banana-music/banana/blob/main/TERMS.md?raw=true",
        "https://github.com/someone/banana/blob/main/TERMS.md",
        "http://github.com/banana-music/banana/blob/main/TERMS.md",
        HTTPS_ROOT,
        "https://soundcloud.com",
        "https://www.soundcloud.com/artist/track",
        "https://soundcloud.com/artist/track/",
        "https://soundcloud.com/discover",
        "https://soundcloud.com/artist/track?si=1",
        "https://soundcloud.com/artist/track#t=1",
        "https://soundcloud.com/artist/track/s-secret",
        "http://soundcloud.com/artist/track",
        "https://soundcloud.com.evil.test/artist/track",
        "https://soundcloud.com/search/sounds",
        "https://w.soundcloud.com/player/",
        "https://soundcloud.com/artist/track\" & calc",
    ]) {
        assert_eq!(external_link(uri), None, "{uri}");
    }
}

/// The gate and the attribution UI ship together: the flag is on, links route
/// only on Windows with the library and the art store, and the page carries
/// the uploader credit, the linked logo and the permalink link. Turning the
/// flag off, or removing the credit from the page, fails this test.
#[test]
fn t_soundcloud_gate_ships_with_the_attribution_ui() {
    use crate::core_thread::{SOUNDCLOUD_ATTRIBUTION_READY, soundcloud_route};
    // The route follows the gate: on Windows with the library and the art store only.
    assert_eq!(
        soundcloud_route(true, true),
        SOUNDCLOUD_ATTRIBUTION_READY && cfg!(windows)
    );
    assert!(!soundcloud_route(false, true));
    assert!(!soundcloud_route(true, false));
    let asset = |path: &str| {
        UI_ASSETS
            .iter()
            .find(|(url, _, _)| *url == format!("banana://localhost/{path}"))
            .map(|(_, mime, body)| (*mime, std::str::from_utf8(body).unwrap_or_default()))
    };
    for logo in [
        "img/soundcloud-logo-white.png",
        "img/soundcloud-logo-black.png",
    ] {
        assert_eq!(asset(logo).map(|(mime, _)| mime), Some(MIME_PNG), "{logo}");
    }
    let (_, credit) = asset("js/soundcloud.js").expect("the credit module ships");
    for needle in [
        "soundcloud-logo-white.png",
        "soundcloud-logo-black.png",
        "scLogoStatic",
    ] {
        assert!(credit.contains(needle), "{needle}");
    }
    for user in ["js/player/nowplaying.js", "js/player/bar.js"] {
        let (_, text) = asset(user).expect(user);
        assert!(
            text.contains("scCredit") || text.contains("scLogoStatic"),
            "{user}"
        );
    }
    // Every check above passed, so the attribution UI ships; the gate must be on with it.
    let attribution_ships = true;
    assert_eq!(
        SOUNDCLOUD_ATTRIBUTION_READY, attribution_ships,
        "SoundCloud links must route exactly when the attribution UI ships"
    );
}

#[test]
fn t_env_fails_closed_on_webview2_variables_with_name_only_log() {
    let secret = "secret-value-test";
    for name in [
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "webview2_additional_browser_arguments",
        "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
        "WEBVIEW2_USER_DATA_FOLDER",
        "webview2_anything",
        "WebView2_",
    ] {
        let vars = [(name, secret)];
        let error = check_webview2_env(vars, false).expect_err("must reject the override");
        assert_eq!(
            error,
            format!("refusing to start with environment variable {name} set")
        );
        assert!(!error.contains(secret));
    }
    assert_eq!(
        check_webview2_env([("LOCALAPPDATA", ""), ("12345678é", "")], false),
        Ok(())
    );
}

#[test]
fn t_env_cdp_test_skips_only_additional_browser_arguments() {
    let secret = "secret-value-test";
    for name in [
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "webview2_additional_browser_arguments",
        "WebView2_Additional_Browser_Arguments",
    ] {
        for value in ["", secret, "--remote-debugging-port=9222"] {
            assert_eq!(check_webview2_env([(name, value)], true), Ok(()), "{name}");
        }
    }
    for name in [
        "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER",
        "WEBVIEW2_USER_DATA_FOLDER",
        "webview2_anything",
        "WEBVIEW2_",
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS_EXTRA",
    ] {
        let error =
            check_webview2_env([(name, secret)], true).expect_err("must reject the override");
        assert_eq!(
            error,
            format!("refusing to start with environment variable {name} set")
        );
        assert!(!error.contains(secret));
    }
    let mixed = [
        ("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", secret),
        ("WEBVIEW2_USER_DATA_FOLDER", secret),
    ];
    let error = check_webview2_env(mixed, true).expect_err("must still reject other variables");
    assert_eq!(
        error,
        "refusing to start with environment variable WEBVIEW2_USER_DATA_FOLDER set"
    );
    assert!(!error.contains(secret));
    assert_eq!(
        check_webview2_env([("LOCALAPPDATA", ""), ("12345678é", "")], true),
        Ok(())
    );
}

#[test]
fn t_flags_include_chromium_disable_media_features() {
    assert_eq!(
        browser_arguments(),
        format!(
            "--disable-component-update --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,{}",
            banana_os::CHROMIUM_DISABLE_MEDIA_FEATURES
        )
    );
}

#[test]
fn bridge_delivery_requires_exact_root_in_both_checks() {
    use crate::bridge::{guard_delivery_script, is_delivery_url};

    let script = "window.__bananaReceive({});";
    assert_eq!(
        guard_delivery_script(script),
        r#"if (window.location.href === "https://banana.localhost/") { window.__bananaReceive({}); }"#,
    );
    assert!(is_delivery_url("https://banana.localhost/"));
    for url in [
        "https://banana.localhost",
        "https://banana.localhost/library",
        "https://banana.localhost/?view=library",
        "https://banana.localhost/#library",
        "https://example.com/",
    ] {
        assert!(!is_delivery_url(url), "unexpected delivery URL: {url}");
    }
}

#[test]
fn bridge_window_theme_accepts_only_the_ui_envelope_with_its_boolean_flags() {
    use crate::bridge::window_theme;
    use banana_os::Frame;

    for (payload, frame) in [
        (r#"{"light":true}"#, Some(Frame::Light)),
        (r#"{"light":false}"#, Some(Frame::Dark)),
        (r#"{"light":false,"black":false}"#, Some(Frame::Dark)),
        (r#"{"light":false,"black":true}"#, Some(Frame::Black)),
        (r#"{"light":true,"black":true}"#, None),
        (
            r#"{"light":false,"christmas":true}"#,
            Some(Frame::Christmas),
        ),
        (r#"{"light":false,"christmas":false}"#, Some(Frame::Dark)),
        (r#"{"light":true,"christmas":true}"#, None),
        (r#"{"light":false,"black":true,"christmas":true}"#, None),
        (r#"{"light":false,"christmas":"yes"}"#, None),
        (r#"{"light":false,"black":1}"#, None),
        (r#"{"black":true}"#, None),
    ] {
        let body =
            format!(r#"{{"v":1,"id":3,"sender":"ui","op":"windowTheme","payload":{payload}}}"#);
        assert_eq!(window_theme(&body), frame, "{payload}");
    }
    for body in [
        r#"{"v":1,"id":3,"sender":"player","op":"windowTheme","payload":{"light":true}}"#,
        r#"{"v":1,"id":3,"sender":"shell","op":"windowTheme","payload":{"light":true}}"#,
        r#"{"v":2,"id":3,"sender":"ui","op":"windowTheme","payload":{"light":true}}"#,
        r#"{"v":1,"id":0,"sender":"ui","op":"windowTheme","payload":{"light":true}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"togglePlay","payload":{"light":true}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowTheme","payload":{"light":1}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowTheme","payload":{"light":true,"extra":1}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowTheme","payload":{}}"#,
        "not json",
    ] {
        assert_eq!(window_theme(body), None, "{body}");
    }
}

#[test]
fn bridge_window_mode_accepts_only_the_ui_envelope_with_the_two_booleans() {
    use crate::bridge::{LocalFrame, WindowMode, local_frame, window_mode};

    for (mini, on_top) in [(true, true), (true, false), (false, false), (false, true)] {
        let body = format!(
            r#"{{"v":1,"id":3,"sender":"ui","op":"windowMode","payload":{{"mini":{mini},"onTop":{on_top}}}}}"#
        );
        let mode = WindowMode { mini, on_top };
        assert_eq!(window_mode(&body), Some(mode));
        // It is a local frame, never forwarded to the core, and a theme frame is not mistaken for it.
        assert_eq!(local_frame(&body), Some(LocalFrame::Window(mode)));
    }
    assert_eq!(
        local_frame(r#"{"v":1,"id":3,"sender":"ui","op":"windowTheme","payload":{"light":true}}"#),
        Some(LocalFrame::Theme(banana_os::Frame::Light))
    );
    for body in [
        r#"{"v":1,"id":3,"sender":"player","op":"windowMode","payload":{"mini":true,"onTop":true}}"#,
        r#"{"v":1,"id":3,"sender":"shell","op":"windowMode","payload":{"mini":true,"onTop":true}}"#,
        r#"{"v":2,"id":3,"sender":"ui","op":"windowMode","payload":{"mini":true,"onTop":true}}"#,
        r#"{"v":1,"id":0,"sender":"ui","op":"windowMode","payload":{"mini":true,"onTop":true}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"togglePlay","payload":{"mini":true,"onTop":true}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowMode","payload":{"mini":1,"onTop":true}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowMode","payload":{"mini":true}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowMode","payload":{"onTop":true}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowMode","payload":{"mini":true,"onTop":true,"extra":1}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowMode","payload":{"mini":true,"on_top":true}}"#,
        r#"{"v":1,"id":3,"sender":"ui","op":"windowMode","payload":{}}"#,
        "not json",
    ] {
        assert_eq!(window_mode(body), None, "{body}");
        assert_eq!(local_frame(body), None, "{body}");
    }
}

#[test]
fn bridge_ipc_checks_origin_size_and_rate() {
    use crate::bridge::IpcBridge;
    use crate::core_thread::CoreMsg;
    use banana_ipc::{MAX_FRAME_BYTES, Reject, Sender, UI_ORIGIN};

    let bridge = IpcBridge::new();
    let body = r#"{"v":1,"id":1,"sender":"ui","op":"togglePlay","payload":{}}"#;
    let oversized = "x".repeat(MAX_FRAME_BYTES + 1);
    assert!(matches!(
        bridge.admit_at("https://elsewhere.invalid/", &oversized, 0),
        Err(Reject::Origin)
    ));
    assert!(matches!(
        bridge.admit_at(UI_ORIGIN, &oversized, 0),
        Err(Reject::TooLarge)
    ));
    for _ in 0..240 {
        let Ok(CoreMsg::Frame(Sender::Ui, bytes)) = bridge.admit_at(UI_ORIGIN, body, 0) else {
            panic!("expected admitted UI frame");
        };
        assert_eq!(&bytes[4..], body.as_bytes());
    }
    assert!(matches!(
        bridge.admit_at(UI_ORIGIN, body, 0),
        Err(Reject::Rate)
    ));
    assert_eq!(bridge.drop_counts(), (1, 1));
}

#[test]
fn bridge_shell_ids_start_at_one_and_skip_zero_on_wrap() {
    use crate::bridge::ShellIds;

    let ids = ShellIds::default();
    assert_eq!(ids.next(), 1);
    assert_eq!(ids.next(), 2);
    let ids = ShellIds::seeded(u32::MAX);
    assert_eq!(ids.next(), u32::MAX);
    assert_eq!(ids.next(), 1);
}

#[test]
fn bridge_probe_waits_out_a_slow_page_and_an_answer_starts_the_wait_again() {
    use crate::bridge::{Probe, ProbeAction, RebuildReason, UNANSWERED_LIMIT_MS};

    assert_eq!(UNANSWERED_LIMIT_MS, 30_000);
    let mut probe = Probe::default();
    // Unanswered for 28 s: still only asked again.
    for now in (2000..=30_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(0), "at {now} ms");
    }
    // The answer says how long the oldest probe waited, and starts the wait again.
    assert_eq!(probe.callback(0, 30_500), Some(28_500));
    assert_eq!(probe.callback(0, 30_600), None, "nothing was waiting");
    for now in (32_000..62_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(0), "at {now} ms");
    }
    // An answer from an older page proves nothing about this one.
    assert_eq!(probe.callback(7, 61_000), None);
    assert_eq!(
        probe.deadline(62_000),
        ProbeAction::Rebuild {
            generation: 1,
            count: 1,
            reason: RebuildReason::Unanswered { waited_ms: 30_000 }
        }
    );
    assert_eq!(probe.deadline(64_000), ProbeAction::Send(1));
    assert_eq!(
        probe.callback(0, 64_500),
        None,
        "the old page's late answer is ignored"
    );
}

/// Nate's case: the window sat behind other windows while songs played, the page answered seconds late, and after
/// three quick rebuilds Banana quit. A page that answers late, however often, is never rebuilt now.
#[test]
fn bridge_probe_never_rebuilds_a_page_that_answers_late_while_covered() {
    use crate::bridge::{Probe, ProbeAction};

    let mut probe = Probe::default();
    let mut now = 0;
    while now < 30 * 60_000 {
        now += 2000;
        assert_eq!(probe.deadline(now), ProbeAction::Send(0), "at {now} ms");
        // Every answer comes about ten seconds after it was asked for.
        if now % 10_000 == 0 {
            probe.callback(0, now + 500);
        }
    }
}

#[test]
fn bridge_probe_waits_longer_for_a_page_nobody_sees_and_afresh_once_it_is_back() {
    use crate::bridge::{Probe, ProbeAction, RebuildReason, UNSEEN_LIMIT_MS};

    assert_eq!(UNSEEN_LIMIT_MS, 120_000);
    let mut probe = Probe::default();
    probe.in_sight(false);
    for now in (2000..122_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(0), "at {now} ms");
    }
    // The window comes back right before the limit. The page has 30 seconds from then.
    probe.in_sight(true);
    for now in (122_000..152_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(0), "at {now} ms");
        probe.in_sight(true);
    }
    assert_eq!(
        probe.deadline(152_000),
        ProbeAction::Rebuild {
            generation: 1,
            count: 1,
            reason: RebuildReason::Unanswered { waited_ms: 30_000 }
        }
    );

    // A page that is stuck out of sight is still rebuilt.
    probe.in_sight(false);
    for now in (154_000..274_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(1), "at {now} ms");
    }
    assert_eq!(
        probe.deadline(274_000),
        ProbeAction::Rebuild {
            generation: 2,
            count: 2,
            reason: RebuildReason::Unanswered { waited_ms: 120_000 }
        }
    );
}

#[test]
fn bridge_a_page_nobody_sees_gets_the_last_place_in_the_song_when_it_is_back() {
    use crate::bridge::UnseenPage;
    use banana_core::{ids::EntryId, session::QueueSnapshot};
    use banana_ipc::Outbound;
    use std::time::{Duration, Instant};

    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let song = EntryId::from_raw(1);
    let place = |position_ms, age_ms| Outbound::Position {
        entry: song,
        position_ms,
        age_ms,
    };
    let waits = |page: &UnseenPage, ms| match page.place(at(ms)) {
        Some(Outbound::Position {
            entry,
            position_ms,
            age_ms,
        }) => Some((entry, position_ms, age_ms)),
        _ => None,
    };
    let mut page = UnseenPage::default();
    assert_eq!(waits(&page, 0), None);
    assert!(!page.gets(&place(10_000, 0), at(0)));
    assert!(!page.gets(&place(10_250, 30), at(250)));
    // The page counts from the moment the sound was there, so the wait makes the place older.
    assert_eq!(waits(&page, 400), Some((song, 10_250, 180)));
    assert_eq!(waits(&page, 60_000), Some((song, 10_250, 1000)));
    // Everything else goes out. The last levels say that none follow, so the page must get them.
    assert!(page.gets(&Outbound::AudioLevels(None), at(60_000)));
    assert!(waits(&page, 60_000).is_some());
    // A snapshot brings a newer place.
    let snapshot = Outbound::Snapshot(QueueSnapshot::Locked { rev: 1 });
    assert!(page.gets(&snapshot, at(60_000)));
    assert_eq!(waits(&page, 60_000), None);
}

#[test]
fn bridge_probe_counts_only_the_load_deadline_while_a_page_loads() {
    use crate::bridge::{
        FIRST_LOAD_DEADLINE_MS, PAGE_LOAD_DEADLINE_MS, Probe, ProbeAction, RebuildReason,
    };

    assert_eq!(FIRST_LOAD_DEADLINE_MS, 60_000);
    assert_eq!(PAGE_LOAD_DEADLINE_MS, 30_000);
    let mut probe = Probe::default();
    probe.expect_load(0);
    // The first load has the long budget, and probes that go unanswered while it loads do not count.
    for now in (2000..FIRST_LOAD_DEADLINE_MS).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(0), "at {now} ms");
    }
    assert_eq!(
        probe.deadline(60_000),
        ProbeAction::Rebuild {
            generation: 1,
            count: 1,
            reason: RebuildReason::LoadTimeout { waited_ms: 60_000 }
        }
    );

    // A stale load marker never ends the new generation's load.
    probe.expect_load(60_000);
    assert_eq!(probe.page_loaded(0, 61_000), None);
    assert_eq!(probe.deadline(62_000), ProbeAction::Send(1));
    assert_eq!(probe.page_loaded(1, 70_000), Some(10_000));
    // The wait for answers starts after the load.
    for now in (72_000..102_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(1), "at {now} ms");
    }
    assert_eq!(
        probe.deadline(102_000),
        ProbeAction::Rebuild {
            generation: 2,
            count: 2,
            reason: RebuildReason::Unanswered { waited_ms: 30_000 }
        }
    );

    // Later loads have the shorter budget.
    probe.expect_load(102_000);
    for now in (104_000..132_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(2), "at {now} ms");
    }
    assert_eq!(
        probe.deadline(132_000),
        ProbeAction::Rebuild {
            generation: 3,
            count: 3,
            reason: RebuildReason::LoadTimeout { waited_ms: 30_000 }
        }
    );
}

#[test]
fn bridge_probe_holds_rebuilds_past_three_in_ten_minutes_and_never_quits() {
    use crate::bridge::{Probe, ProbeAction, REBUILD_WINDOW_MS, RebuildReason};

    let mut probe = Probe::default();
    let rebuilt = |generation, count| ProbeAction::Rebuild {
        generation,
        count,
        reason: RebuildReason::ProcessExited,
    };
    // A page whose process ended is rebuilt on the next tick, without waiting for answers.
    probe.process_exited(0);
    assert_eq!(probe.deadline(2000), rebuilt(1, 1));
    // A report about the page that is gone changes nothing.
    probe.process_exited(0);
    assert_eq!(probe.deadline(4000), ProbeAction::Send(1));
    probe.process_exited(1);
    assert_eq!(probe.deadline(6000), rebuilt(2, 2));
    probe.process_exited(2);
    assert_eq!(probe.deadline(8000), rebuilt(3, 3));

    // A fourth within ten minutes waits until the first of them is ten minutes old. The app keeps running and the
    // page keeps being asked.
    probe.process_exited(3);
    let until_ms = 2000 + REBUILD_WINDOW_MS;
    for now in (10_000..until_ms).step_by(2000) {
        assert_eq!(
            probe.deadline(now),
            ProbeAction::Held {
                generation: 3,
                until_ms,
                reason: RebuildReason::ProcessExited
            },
            "at {now} ms"
        );
    }
    assert_eq!(probe.deadline(until_ms), rebuilt(4, 4));
}

#[test]
fn bridge_probe_a_held_page_that_answers_again_needs_no_rebuild() {
    use crate::bridge::{Probe, ProbeAction};

    let mut probe = Probe::default();
    for generation in 0..3 {
        probe.process_exited(generation);
        assert!(matches!(
            probe.deadline(2000 * (generation + 1)),
            ProbeAction::Rebuild { .. }
        ));
    }
    let mut now = 8000;
    while !matches!(probe.deadline(now), ProbeAction::Held { .. }) {
        assert!(now < 60_000, "a rebuild is held once the page stays silent");
        now += 2000;
    }
    probe.callback(3, now + 100);
    assert_eq!(probe.deadline(now + 2000), ProbeAction::Send(3));
}

#[test]
fn bridge_probe_time_the_pc_stood_still_does_not_count() {
    use crate::bridge::{Probe, ProbeAction, RebuildReason};

    let mut probe = Probe::default();
    for now in (2000..=20_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(0));
    }
    // Five minutes of sleep: the wait starts again from the wake.
    assert_eq!(probe.deadline(320_000), ProbeAction::Send(0));
    for now in (322_000..350_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(0), "at {now} ms");
    }
    assert_eq!(
        probe.deadline(350_000),
        ProbeAction::Rebuild {
            generation: 1,
            count: 1,
            reason: RebuildReason::Unanswered { waited_ms: 30_000 }
        }
    );

    // The same for a load.
    probe.expect_load(350_000);
    assert_eq!(probe.deadline(352_000), ProbeAction::Send(1));
    assert_eq!(probe.deadline(900_000), ProbeAction::Send(1));
    for now in (902_000..930_000).step_by(2000) {
        assert_eq!(probe.deadline(now), ProbeAction::Send(1), "at {now} ms");
    }
    assert_eq!(
        probe.deadline(930_000),
        ProbeAction::Rebuild {
            generation: 2,
            count: 2,
            reason: RebuildReason::LoadTimeout { waited_ms: 30_000 }
        }
    );
}

#[test]
fn bridge_answers_wait_for_the_page_that_asked_until_it_has_loaded() {
    use crate::bridge::EarlyAnswers;
    use banana_core::ids::EntryId;
    use banana_ipc::Outbound;

    let mut early = EarlyAnswers::default();
    // Nobody listens before the page's first message.
    early.keep(0, vec![Outbound::SettingsReset]);
    early.page_spoke(0);
    assert!(early.take(0).is_empty());

    // The answers go out once, in the order they came, and without places in the song, which are old by then.
    early.keep(0, vec![Outbound::SettingsReset]);
    early.page_spoke(0);
    early.keep(
        0,
        vec![
            Outbound::Position {
                entry: EntryId::from_raw(1),
                position_ms: 1000,
                age_ms: 0,
            },
            Outbound::SettingsSaveFailed,
        ],
    );
    assert!(matches!(
        early.take(0)[..],
        [Outbound::SettingsReset, Outbound::SettingsSaveFailed]
    ));
    assert!(early.take(0).is_empty());

    // A rebuilt web view has a new page. It gets nothing that was said to the old one, and nothing before it listens.
    early.keep(0, vec![Outbound::SettingsReset]);
    early.keep(1, vec![Outbound::SettingsReset]);
    assert!(early.take(1).is_empty());
    early.page_spoke(1);
    early.keep(1, vec![Outbound::SettingsSaveFailed]);
    assert!(matches!(early.take(1)[..], [Outbound::SettingsSaveFailed]));
}

#[test]
fn bridge_statuses_wait_for_the_page_that_asked_too() {
    use crate::bridge::EarlyAnswers;

    let status = |n: u32| format!("{{\"n\":{n}}}");
    let mut early = EarlyAnswers::default();
    early.keep_status(0, "__bananaAccount", status(1));
    early.page_spoke(0);
    assert!(early.take_statuses(0).is_empty(), "nobody listened yet");

    // Only the newest of each goes out: a status tells everything.
    early.keep_status(0, "__bananaAccount", status(2));
    early.keep_status(0, "__bananaListen", status(3));
    early.keep_status(0, "__bananaAccount", status(4));
    assert!(
        early.take_statuses(1).is_empty(),
        "another web view's page asks for its own"
    );
    assert_eq!(
        early.take_statuses(0),
        [
            ("__bananaListen", status(3)),
            ("__bananaAccount", status(4)),
        ]
    );
    assert!(early.take_statuses(0).is_empty());

    // The page of a new web view gets nothing that was for the old one.
    early.keep_status(0, "__bananaAccount", status(5));
    early.page_spoke(1);
    early.keep_status(1, "__bananaListen", status(6));
    assert_eq!(early.take_statuses(1), [("__bananaListen", status(6))]);
}

#[test]
fn bridge_rebuild_reasons_read_plainly_in_the_log() {
    use crate::bridge::RebuildReason;

    assert_eq!(
        RebuildReason::Unanswered { waited_ms: 30_000 }.describe(),
        "reason=unanswered waited_ms=30000"
    );
    assert_eq!(
        RebuildReason::LoadTimeout { waited_ms: 60_000 }.describe(),
        "reason=load_timeout waited_ms=60000"
    );
    assert_eq!(
        RebuildReason::ProcessExited.describe(),
        "reason=process_exited"
    );
}

#[test]
fn diag_log_stamps_lines_in_utc_and_starts_over_past_its_limit() {
    use crate::diag_log::{DiagLog, LOG_DIR, LOG_FILE, OLD_LOG_FILE, utc_stamp};
    use std::time::{Duration, UNIX_EPOCH};

    assert_eq!(utc_stamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
    assert_eq!(
        utc_stamp(UNIX_EPOCH + Duration::from_secs(951_782_400)),
        "2000-02-29T00:00:00Z"
    );
    assert_eq!(
        utc_stamp(UNIX_EPOCH + Duration::from_secs(1_000_000_000)),
        "2001-09-09T01:46:40Z"
    );

    let data = std::env::temp_dir().join(format!("banana-diag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let log = DiagLog::with_limit(&data, 120);
    assert_eq!(log.path(), data.join(LOG_DIR).join(LOG_FILE));
    let at = UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    log.write(at, "webview rebuild\ncount=1");
    let first = std::fs::read_to_string(log.path()).unwrap();
    assert_eq!(first, "2001-09-09T01:46:40Z webview rebuild count=1\n");
    log.write(at, "webview slow answer waited_ms=5000");
    log.write(at, "webview page loaded generation=1 load_ms=900");
    // The third line did not fit: the first two moved to the old file, which is replaced each time.
    let old = std::fs::read_to_string(data.join(LOG_DIR).join(OLD_LOG_FILE)).unwrap();
    assert!(
        old.starts_with(&first) && old.contains("slow answer"),
        "{old}"
    );
    let now = std::fs::read_to_string(log.path()).unwrap();
    assert_eq!(
        now,
        "2001-09-09T01:46:40Z webview page loaded generation=1 load_ms=900\n"
    );
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn bridge_core_activates_ticks_while_idle_and_quits_explicitly() {
    use crate::core_thread::{CoreEvent, CoreHandle, CoreMsg};
    use banana_ipc::{IpcError, MAX_FRAME_BYTES, Outbound, Sender, UI_ORIGIN, encode_shell_quit};
    use std::sync::mpsc;

    let timeout = PATIENCE;
    let (events_tx, events_rx) = mpsc::channel();
    let (ticks_tx, ticks_rx) = mpsc::channel();
    let (core, worker) = CoreHandle::spawn(
        banana_host::HostMode::Demo,
        move |event| feature_status(&event) || events_tx.send(event).is_ok(),
        move |now_ms| {
            let _ = ticks_tx.send(now_ms);
        },
    )
    .unwrap();

    core.window_closed().unwrap();
    crate::bridge::IpcBridge::new().receive(UI_ORIGIN, &"x".repeat(MAX_FRAME_BYTES + 1), &core);
    assert!(matches!(
        events_rx.recv_timeout(timeout),
        Ok(CoreEvent::Deliver(messages)) if matches!(messages.as_slice(), [Outbound::Error { code: IpcError::TooLarge }])
    ));
    core.activate().unwrap();
    assert!(
        matches!(events_rx.recv_timeout(timeout), Ok(CoreEvent::Deliver(messages)) if matches!(messages.as_slice(), [Outbound::Snapshot(_)]))
    );
    assert!(ticks_rx.recv_timeout(timeout).unwrap() >= 250);

    core.send(CoreMsg::Frame(Sender::Ui, encode_shell_quit(1).unwrap()))
        .unwrap();
    assert!(matches!(
        events_rx.recv_timeout(timeout),
        Ok(CoreEvent::Deliver(messages)) if matches!(messages.as_slice(), [Outbound::Error { code: IpcError::SenderMismatch }])
    ));
    core.quit().unwrap();
    assert!(matches!(
        events_rx.recv_timeout(timeout),
        Ok(CoreEvent::Quit)
    ));
    worker.join().unwrap();
}

#[test]
fn bridge_core_quit_returns_err_once_the_core_thread_is_gone() {
    use crate::core_thread::CoreHandle;
    use banana_host::HostMode;

    let (core, worker) = CoreHandle::spawn(HostMode::Demo, |_| true, |_| {}).unwrap();
    assert!(core.quit().is_ok());
    core.shutdown().unwrap();
    worker.join().unwrap();
    // The tray Quit fallback relies on this Err to exit the event loop itself.
    assert!(core.quit().is_err());
    assert!(core.shutdown().is_err());
}

#[test]
fn bridge_core_drops_error_replies_to_shell_frames() {
    use crate::core_thread::{CoreEvent, CoreHandle};
    use banana_host::HostMode;
    use banana_ipc::TrayActionWire;
    use std::sync::mpsc;

    let timeout = PATIENCE;
    let (events_tx, events_rx) = mpsc::channel();
    let (core, worker) = CoreHandle::spawn(
        HostMode::Live,
        move |event| feature_status(&event) || events_tx.send(event).is_ok(),
        |_| {},
    )
    .unwrap();

    // Live mode refuses Shell tray actions with NotAllowed. The page must not see it.
    core.tray_action(TrayActionWire::Next).unwrap();
    core.quit().unwrap();
    assert!(matches!(
        events_rx.recv_timeout(timeout),
        Ok(CoreEvent::Quit)
    ));
    worker.join().unwrap();
}

#[test]
fn bridge_core_quits_on_tray_quit_in_demo_mode() {
    use crate::core_thread::{CoreEvent, CoreHandle};
    use banana_host::HostMode;
    use std::sync::mpsc;

    let (events_tx, events_rx) = mpsc::channel();
    let (core, worker) = CoreHandle::spawn(
        HostMode::Demo,
        move |event| feature_status(&event) || events_tx.send(event).is_ok(),
        |_| {},
    )
    .unwrap();
    core.tray_action(banana_ipc::TrayActionWire::Quit).unwrap();
    assert!(matches!(
        events_rx.recv_timeout(PATIENCE),
        Ok(CoreEvent::Quit)
    ));
    worker.join().unwrap();
}

#[test]
fn t_app_data_directory_is_local_app_data_banana_with_a_test_only_override() {
    use std::ffi::OsStr;
    use std::path::Path;

    const WINDOWS: [&str; 2] = ["C:\\Users\\x\\AppData\\Local", "C:\\scratch\\banana-test"];
    const MACOS: [&str; 2] = [
        "/Users/x/Library/Application Support",
        "/scratch/banana-test",
    ];
    // A full path on one system is a relative one on the other.
    let ([local, custom], [_, foreign]) = if cfg!(windows) {
        (WINDOWS, MACOS)
    } else {
        (MACOS, WINDOWS)
    };
    let local = Path::new(local);
    let default = local.join("Banana");
    assert_eq!(app_data_directory(local, None, false), default);
    assert_eq!(app_data_directory(local, None, true), default);
    let custom = OsStr::new(custom);
    // Only a test build honours the override.
    assert_eq!(app_data_directory(local, Some(custom), false), default);
    assert_eq!(
        app_data_directory(local, Some(custom), true),
        Path::new(custom)
    );
    // A relative override is never trusted.
    for relative in [
        "data", ".\\data", "..\\data", "./data", "../data", "", foreign,
    ] {
        assert_eq!(
            app_data_directory(local, Some(OsStr::new(relative)), true),
            default,
            "{relative:?}"
        );
    }
    assert_eq!(PREFS_FILE, "prefs.json");
    assert_eq!(LIBRARY_FILE, "library.json");
}

mod settings_wiring {
    use crate::core_thread::{CoreEvent, CoreHandle, CoreMsg};
    use banana_host::HostMode;
    use banana_ipc::{IpcError, Outbound, Sender};
    use banana_store::{Preferences, PrefsBackend, load_prefs};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    const TIMEOUT: Duration = super::PATIENCE;

    type Bytes = Arc<Mutex<Option<Vec<u8>>>>;

    /// A backend two cores can share, like one prefs file across a restart.
    #[derive(Clone, Default)]
    struct SharedBackend(Bytes);

    impl PrefsBackend for SharedBackend {
        fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn write_atomic(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            *self.0.lock().unwrap() = Some(bytes.to_vec());
            Ok(())
        }
    }

    struct FailingWrites;

    impl PrefsBackend for FailingWrites {
        fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
            Ok(None)
        }
        fn write_atomic(&mut self, _: &[u8]) -> std::io::Result<()> {
            Err(std::io::Error::other("disk full"))
        }
    }

    fn ui_frame(op: &str, payload: Value) -> CoreMsg {
        let body = serde_json::to_vec(
            &json!({"v": 1, "id": 9, "sender": "ui", "op": op, "payload": payload}),
        )
        .unwrap();
        let mut frame = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
        frame.extend_from_slice(&body);
        CoreMsg::Frame(Sender::Ui, frame)
    }

    fn start(
        prefs: Preferences,
        store: Box<dyn PrefsBackend + Send>,
    ) -> (
        CoreHandle,
        std::thread::JoinHandle<()>,
        mpsc::Receiver<CoreEvent>,
    ) {
        let (tx, rx) = mpsc::channel();
        let (core, worker) = CoreHandle::spawn_with_prefs(
            HostMode::Demo,
            prefs,
            store,
            move |event| super::feature_status(&event) || tx.send(event).is_ok(),
            |_| {},
        )
        .unwrap();
        (core, worker, rx)
    }

    /// The settings payload of the next delivery, skipping nothing: it must be one.
    fn next_settings(events: &mpsc::Receiver<CoreEvent>) -> Value {
        match events.recv_timeout(TIMEOUT) {
            Ok(CoreEvent::Deliver(messages)) => match messages.as_slice() {
                [message @ Outbound::Settings(_)] => {
                    let frame = banana_ipc::encode(message).unwrap();
                    let value: Value = serde_json::from_slice(&frame[4..]).unwrap();
                    assert_eq!(value["op"], "settings");
                    value["payload"].clone()
                }
                other => panic!("expected settings, got {other:?}"),
            },
            other => panic!("expected a delivery, got {other:?}"),
        }
    }

    #[test]
    fn loaded_preferences_reach_the_page_and_are_not_written_back() {
        let store = SharedBackend::default();
        let loaded = Preferences {
            close_to_tray: false,
            media_keys: false,
            ..Preferences::default()
        };
        let (core, worker, events) = start(loaded, Box::new(store.clone()));
        core.send(ui_frame("requestSettings", json!({}))).unwrap();
        let settings = next_settings(&events);
        assert_eq!(settings["keepInTray"], false);
        assert_eq!(settings["mediaKeys"], false);
        // Asking neither saves nor tells the main thread anything.
        core.shutdown().unwrap();
        worker.join().unwrap();
        assert!(events.try_recv().is_err());
        assert_eq!(store.read().unwrap(), None);
    }

    #[test]
    fn set_setting_answers_tells_the_main_thread_and_persists_across_a_restart() {
        let store = SharedBackend::default();
        let (core, worker, events) = start(Preferences::default(), Box::new(store.clone()));

        core.send(ui_frame(
            "setSetting",
            json!({"key": "mediaKeys", "value": false}),
        ))
        .unwrap();
        let settings = next_settings(&events);
        assert_eq!(
            (
                settings["keepInTray"].clone(),
                settings["mediaKeys"].clone()
            ),
            (true.into(), false.into())
        );
        assert!(matches!(
            events.recv_timeout(TIMEOUT),
            Ok(CoreEvent::Settings {
                keep_in_tray: true,
                media_keys: false
            })
        ));

        core.send(ui_frame(
            "setSetting",
            json!({"key": "keepInTray", "value": false}),
        ))
        .unwrap();
        assert_eq!(next_settings(&events)["keepInTray"], false);
        assert!(matches!(
            events.recv_timeout(TIMEOUT),
            Ok(CoreEvent::Settings {
                keep_in_tray: false,
                media_keys: false
            })
        ));

        // The same value again: an answer, no event, no second write.
        core.send(ui_frame(
            "setSetting",
            json!({"key": "keepInTray", "value": false}),
        ))
        .unwrap();
        assert_eq!(next_settings(&events)["keepInTray"], false);

        core.shutdown().unwrap();
        worker.join().unwrap();
        assert!(events.try_recv().is_err());
        // A dead core refuses the quit request, which the tray falls back from.
        assert!(core.quit().is_err());

        // "Restart": a new core loads what the first one wrote.
        let (restored, warning) = load_prefs(&store);
        assert_eq!(warning, None);
        assert!(!restored.close_to_tray && !restored.media_keys);
        let (core, worker, events) = start(restored, Box::new(store.clone()));
        core.send(ui_frame("requestSettings", json!({}))).unwrap();
        let settings = next_settings(&events);
        assert_eq!(
            (
                settings["keepInTray"].clone(),
                settings["mediaKeys"].clone()
            ),
            (false.into(), false.into())
        );
        core.shutdown().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn a_failed_write_still_applies_and_tells_the_page_once() {
        let (core, worker, events) = start(Preferences::default(), Box::new(FailingWrites));
        core.send(ui_frame(
            "setSetting",
            json!({"key": "keepInTray", "value": false}),
        ))
        .unwrap();
        assert_eq!(next_settings(&events)["keepInTray"], false);
        // The value applies for this run: the main thread hears it first.
        assert!(matches!(
            events.recv_timeout(TIMEOUT),
            Ok(CoreEvent::Settings {
                keep_in_tray: false,
                media_keys: true
            })
        ));
        match events.recv_timeout(TIMEOUT) {
            Ok(CoreEvent::Deliver(messages)) => {
                assert!(matches!(
                    messages.as_slice(),
                    [Outbound::SettingsSaveFailed]
                ));
            }
            other => panic!("expected the save-failed notice, got {other:?}"),
        }
        // And the host still answers with the applied value.
        core.send(ui_frame("requestSettings", json!({}))).unwrap();
        assert_eq!(next_settings(&events)["keepInTray"], false);
        core.shutdown().unwrap();
        worker.join().unwrap();
        assert!(events.try_recv().is_err());
    }

    #[derive(Clone)]
    struct CountingBackend {
        inner: SharedBackend,
        writes: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl Default for CountingBackend {
        fn default() -> Self {
            Self {
                inner: SharedBackend::default(),
                writes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            }
        }
    }

    impl CountingBackend {
        fn writes(&self) -> usize {
            self.writes.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    impl PrefsBackend for CountingBackend {
        fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
            self.inner.read()
        }
        fn write_atomic(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            self.writes
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.write_atomic(bytes)
        }
    }

    fn volume_frame(percent: u8) -> CoreMsg {
        ui_frame("setVolume", json!({"percent": percent, "muted": false}))
    }

    fn wait_for_writes(store: &CountingBackend, expected: usize) {
        let start = std::time::Instant::now();
        while store.writes() < expected && start.elapsed() < TIMEOUT {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(store.writes(), expected, "saved writes after the wait");
    }

    #[test]
    fn a_volume_drag_writes_once_about_a_second_after_the_last_step() {
        let store = CountingBackend::default();
        let (core, worker, _events) = start(Preferences::default(), Box::new(store.clone()));
        // Twelve steps 40 ms apart, like a drag of the volume slider.
        for percent in (30..=85).step_by(5) {
            core.send(volume_frame(percent)).unwrap();
            std::thread::sleep(Duration::from_millis(40));
        }
        // Nothing reaches the disk while the hand is still on the slider.
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(
            store.writes(),
            0,
            "no write during the drag or right after it"
        );
        // About one second after the last change, one write holds the final level.
        wait_for_writes(&store, 1);
        let (saved, warning) = load_prefs(&store);
        assert_eq!(warning, None);
        assert_eq!(saved.volume, 85);
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(store.writes(), 1, "later ticks do not write again");
        core.shutdown().unwrap();
        worker.join().unwrap();
        assert_eq!(store.writes(), 1);
    }

    #[test]
    fn held_lyrics_timing_presses_write_once_about_a_second_after_the_last() {
        let store = CountingBackend::default();
        let (core, worker, _events) = start(Preferences::default(), Box::new(store.clone()));
        // Twelve presses 40 ms apart, like `]` held down.
        for step in 1..=12 {
            core.send(ui_frame(
                "setLyricsOffset",
                json!({"key": "spotify:0123456789abcdefABCDEF", "ms": step * 250}),
            ))
            .unwrap();
            std::thread::sleep(Duration::from_millis(40));
        }
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(store.writes(), 0, "no write while the key is held");
        wait_for_writes(&store, 1);
        assert_eq!(
            load_prefs(&store).0.lyrics_offsets,
            [("spotify:0123456789abcdefABCDEF".to_owned(), 3_000)]
        );
        // Any other setting still goes at once, with the waiting timing in it.
        core.send(ui_frame(
            "setLyricsOffset",
            json!({"key": "spotify:0123456789abcdefABCDEF", "ms": 500}),
        ))
        .unwrap();
        core.send(ui_frame(
            "setSetting",
            json!({"key": "mediaKeys", "value": false}),
        ))
        .unwrap();
        wait_for_writes(&store, 2);
        let (saved, _) = load_prefs(&store);
        assert!(!saved.media_keys);
        assert_eq!(saved.lyrics_offsets[0].1, 500);
        core.shutdown().unwrap();
        worker.join().unwrap();
        assert_eq!(store.writes(), 2);
    }

    #[test]
    fn a_pending_volume_change_is_written_on_quit_and_shutdown() {
        // Shell quit, before the one-second wait runs out.
        let store = CountingBackend::default();
        let (core, worker, _events) = start(Preferences::default(), Box::new(store.clone()));
        core.send(volume_frame(41)).unwrap();
        core.quit().unwrap();
        worker.join().unwrap();
        assert_eq!(store.writes(), 1, "quit writes the waiting level once");
        assert_eq!(load_prefs(&store).0.volume, 41);

        // Core stop, the path a closed app or a dropped window takes.
        let store = CountingBackend::default();
        let (core, worker, _events) = start(Preferences::default(), Box::new(store.clone()));
        core.send(volume_frame(47)).unwrap();
        core.shutdown().unwrap();
        worker.join().unwrap();
        assert_eq!(store.writes(), 1, "shutdown writes the waiting level once");
        assert_eq!(load_prefs(&store).0.volume, 47);
    }

    /// Windows ends the process as soon as this returns, so it must not return before the file is written.
    #[test]
    fn the_last_save_is_on_disk_before_the_wait_for_it_ends() {
        let store = CountingBackend::default();
        let (core, worker, _events) = start(Preferences::default(), Box::new(store.clone()));
        core.send(volume_frame(53)).unwrap();
        assert!(core.save_and_stop(TIMEOUT));
        assert_eq!(store.writes(), 1);
        assert_eq!(load_prefs(&store).0.volume, 53);
        worker.join().unwrap();
        assert!(core.save_and_stop(TIMEOUT), "nothing left to wait for");
        assert!(core.wait_told(TIMEOUT));
        assert_eq!(store.writes(), 1);

        // After Quit the core thread ends by itself, and the wait is for the same save.
        let store = CountingBackend::default();
        let (core, worker, _events) = start(Preferences::default(), Box::new(store.clone()));
        core.send(volume_frame(59)).unwrap();
        core.quit().unwrap();
        assert!(core.save_and_stop(TIMEOUT));
        assert_eq!(store.writes(), 1);
        assert!(core.wait_told(TIMEOUT));
        worker.join().unwrap();

        // A disk that hangs must not hold Windows up.
        struct Stuck(mpsc::Receiver<()>);
        impl PrefsBackend for Stuck {
            fn read(&self) -> std::io::Result<Option<Vec<u8>>> {
                Ok(None)
            }
            fn write_atomic(&mut self, _: &[u8]) -> std::io::Result<()> {
                let _ = self.0.recv();
                Ok(())
            }
        }
        let (free, stuck) = mpsc::channel();
        let (core, worker, _events) = start(Preferences::default(), Box::new(Stuck(stuck)));
        core.send(volume_frame(53)).unwrap();
        assert!(!core.save_and_stop(Duration::from_millis(50)));
        drop(free);
        worker.join().unwrap();
    }

    #[test]
    fn a_setting_change_during_a_volume_wait_writes_at_once_with_the_new_volume() {
        let store = CountingBackend::default();
        let (core, worker, _events) = start(Preferences::default(), Box::new(store.clone()));
        core.send(volume_frame(62)).unwrap();
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(store.writes(), 0);
        core.send(ui_frame(
            "setSetting",
            json!({"key": "mediaKeys", "value": false}),
        ))
        .unwrap();
        wait_for_writes(&store, 1);
        let (saved, _) = load_prefs(&store);
        assert_eq!((saved.volume, saved.media_keys), (62, false));
        std::thread::sleep(Duration::from_millis(1300));
        assert_eq!(store.writes(), 1, "the pending volume write was folded in");
        core.shutdown().unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn locked_keys_and_non_ui_senders_change_nothing() {
        let store = SharedBackend::default();
        let (core, worker, events) = start(Preferences::default(), Box::new(store.clone()));
        core.send(ui_frame(
            "setSetting",
            json!({"key": "syncPlaylists", "value": true}),
        ))
        .unwrap();
        assert!(matches!(
            events.recv_timeout(TIMEOUT),
            Ok(CoreEvent::Deliver(messages))
                if matches!(messages.as_slice(), [Outbound::Error { code: IpcError::Schema }])
        ));
        // A Shell frame may not set settings either (its errors are not shown).
        let body = serde_json::to_vec(
            &json!({"v": 1, "id": 3, "sender": "shell", "op": "setSetting",
            "payload": {"key": "keepInTray", "value": false}}),
        )
        .unwrap();
        let mut frame = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
        frame.extend_from_slice(&body);
        core.send(CoreMsg::Frame(Sender::Shell, frame)).unwrap();
        core.shutdown().unwrap();
        worker.join().unwrap();
        assert!(events.try_recv().is_err());
        assert_eq!(store.read().unwrap(), None);
    }
}

#[test]
fn the_core_reports_the_spotify_sign_in_window_once_per_change() {
    use crate::core_thread::{CoreEvent, SignInWindowInfo, sync_sign_in_window};

    let info = |url: &str| {
        Some(SignInWindowInfo {
            url: url.to_owned(),
            code: Some("ABCD-1234".to_owned()),
        })
    };
    let mut shown = None;
    let events = std::cell::RefCell::new(Vec::new());
    let mut sink = |event: CoreEvent| {
        events.borrow_mut().push(event);
        true
    };
    assert!(sync_sign_in_window(
        info("https://www.spotify.com/pair?code=ABCD-1234"),
        &mut shown,
        &mut sink
    ));
    // The same waiting state again emits nothing, so polling never reopens the window.
    assert!(sync_sign_in_window(
        info("https://www.spotify.com/pair?code=ABCD-1234"),
        &mut shown,
        &mut sink
    ));
    {
        let events = events.borrow();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            CoreEvent::SignInWindow(Some(window))
                if window.url == "https://www.spotify.com/pair?code=ABCD-1234"
                    && window.code.as_deref() == Some("ABCD-1234")
        ));
    }
    // Signed in, cancelled, timed out or failed all arrive here as None and close the window once.
    assert!(sync_sign_in_window(None, &mut shown, &mut sink));
    assert!(sync_sign_in_window(None, &mut shown, &mut sink));
    {
        let events = events.borrow();
        assert_eq!(events.len(), 2);
        assert!(matches!(&events[1], CoreEvent::SignInWindow(None)));
    }
    assert!(sync_sign_in_window(
        info("https://accounts.spotify.com/oauth2/device/verify"),
        &mut shown,
        &mut sink
    ));
    assert_eq!(events.borrow().len(), 3);
    // A closed sink stops the core loop on the next change.
    let mut closed = |_event: CoreEvent| false;
    assert!(!sync_sign_in_window(None, &mut shown, &mut closed));
}
