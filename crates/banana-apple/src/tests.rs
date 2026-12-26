//! Crate-level tests: the host gate and its confinement, the state machine, the protocol, and the supervisor against the fake
//! helper.

use crate::integrity::{HelperFiles, PROGRAM, tests::Folder};
use crate::machine::{Action, Input, Machine, Policy, Status, UnavailableReason, UserTransport};
use crate::process::SpawnSpec;
use crate::protocol::*;
use crate::supervisor::{
    CommandError, DropReason, IssuedToken, Notice, SupervisorConfig, TokenError, TokenSource,
    start_unchecked,
};
use banana_core::secret::Secret;
use banana_core::track::PlainText;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

// ---------- host gate ----------

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !matches!(name.as_str(), "target" | "node_modules" | ".git") {
                walk(&path, out);
            }
        } else {
            out.push(path);
        }
    }
}

/// Keep the host gate on and constrain every reference to this crate to the desktop's Apple module.
#[test]
fn apple_host_is_on_and_references_stay_confined() {
    let enabled = std::hint::black_box(crate::APPLE_HOST_ENABLED);
    assert!(enabled, "the Apple host gate is on for every build");
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir");
    let root = crates.parent().expect("repo root");
    let mut files = Vec::new();
    walk(crates, &mut files);
    walk(&root.join("ui"), &mut files);
    let own = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut checked = 0;
    for file in files.iter().filter(|f| !f.starts_with(own)) {
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "rs" | "toml" | "js" | "mjs" | "ts" | "html") {
            continue;
        }
        let text = std::fs::read_to_string(file).expect("read source for dormant scan");
        checked += 1;
        let desktop = crates.join("banana-desktop");
        if file.starts_with(desktop.join("src/apple")) {
            continue;
        }
        // The dependency declaration is needed so the Apple module can name the crate.
        let text = if file == &desktop.join("Cargo.toml") {
            text.replace("banana-apple = { path = \"../banana-apple\" }", "")
        } else {
            text
        };
        for needle in ["banana-apple", "banana_apple", "APPLE_HOST_ENABLED"] {
            assert!(
                !text.contains(needle),
                "{} refers to {needle}",
                file.display()
            );
        }
    }
    assert!(checked > 20, "the scan found only {checked} files");
    desktop_reaches_its_apple_module_only_through_the_allowlist(&crates.join("banana-desktop"));
}

/// Whether Rust source has the identifier `name` followed by the `as` keyword, the shape of a use alias.
fn is_aliased(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return false;
        }
        let Some(after) = text[at + name.len()..].trim_start().strip_prefix("as") else {
            return false;
        };
        !after
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Security (S2): outside `src/apple`, banana-desktop declares the module once (`pub mod apple;` in lib.rs), only the
/// token importer names it as `apple::token`, and the core thread names it twice: once as `apple::wiring::starter(`, the
/// builder of the Apple side, and once as `apple::artist_look::ArtistLooks::start(`, the artist look service, which needs
/// no helper and no account. Only `main.rs` and its test call `core_thread::apple_side`, once each, and no file aliases either
/// name with `as`.
fn desktop_reaches_its_apple_module_only_through_the_allowlist(desktop: &Path) {
    let mut files = Vec::new();
    walk(desktop, &mut files);
    let module = desktop.join("src").join("apple");
    let lib = desktop.join("src").join("lib.rs");
    let importer = desktop.join("src").join("bin").join("musickit_token.rs");
    let core_thread = desktop.join("src").join("core_thread.rs");
    let startup = desktop.join("src").join("main.rs");
    let library_tests = desktop.join("src").join("library_tests.rs");
    let mut declared = 0;
    let mut named = 0;
    let mut wired = 0;
    let mut looks = 0;
    let mut apple_side_callers = 0;
    for file in files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rs") && !f.starts_with(&module))
    {
        let text = std::fs::read_to_string(file).expect("read source for the apple module scan");
        for name in ["apple", "apple_side"] {
            assert!(
                !is_aliased(&text, name),
                "{} aliases `{name}` with `as`",
                file.display()
            );
        }
        for (at, _) in text.match_indices("mod apple") {
            assert!(
                file == &lib
                    && text[..at].ends_with("pub ")
                    && text[at..].starts_with("mod apple;"),
                "{} declares an apple module",
                file.display()
            );
            declared += 1;
        }
        for (at, _) in text.match_indices("apple::") {
            if file == &core_thread && text[at..].starts_with("apple::wiring::starter(") {
                wired += 1;
                continue;
            }
            if file == &core_thread
                && text[at..].starts_with("apple::artist_look::ArtistLooks::start(")
            {
                looks += 1;
                continue;
            }
            assert!(
                file == &importer && text[at..].starts_with("apple::token::"),
                "{} names the apple module",
                file.display()
            );
            named += 1;
        }
        let side_sites = text.match_indices("apple_side(").count();
        if file == &core_thread {
            assert_eq!(side_sites, 1, "core_thread defines apple_side once");
        } else if side_sites > 0 {
            assert!(
                (file == &startup || file == &library_tests) && side_sites == 1,
                "{} calls apple_side outside the allowlist or more than once",
                file.display()
            );
            assert_eq!(
                text.match_indices("core_thread::apple_side(").count(),
                1,
                "{} must call core_thread::apple_side directly",
                file.display()
            );
            apple_side_callers += side_sites;
        }
    }
    assert_eq!(declared, 1, "lib.rs declares the module once");
    assert_eq!(named, 1, "only the importer names apple::token");
    assert_eq!(
        wired, 1,
        "only the core thread names apple::wiring::starter, once"
    );
    assert_eq!(
        looks, 1,
        "only the core thread starts the artist looks, once"
    );
    assert_eq!(
        apple_side_callers, 2,
        "only main.rs and library_tests.rs call core_thread::apple_side, once each"
    );
}

#[test]
fn alias_scan_catches_apple_and_apple_side_as_aliases() {
    assert!(is_aliased("use crate::apple as fruit;", "apple"));
    assert!(is_aliased("use crate::apple as _fruit;", "apple"));
    assert!(is_aliased("use crate::apple\tas fruit;", "apple"));
    assert!(is_aliased("use crate::apple as/*c*/fruit;", "apple"));
    assert!(is_aliased(
        "use crate::core_thread::apple_side as start;",
        "apple_side"
    ));
    assert!(!is_aliased("let apple = 1;", "apple"));
    assert!(!is_aliased("apple_assist();", "apple"));
    assert!(!is_aliased("use crate::apple asmut;", "apple"));
    assert!(!is_aliased(
        "let side = crate::core_thread::apple_side(&dir, art);",
        "apple_side"
    ));
    assert!(!is_aliased(
        "fn the_desktop_builds_the_apple_side_when_on() {}",
        "apple_side"
    ));
}

// ---------- protocol ----------

fn jwt() -> Secret {
    Secret::new(format!(
        "{}.{}.{}",
        "a".repeat(20),
        "b".repeat(40),
        "c".repeat(30)
    ))
}

fn line(op: &str, payload: &str) -> String {
    format!(r#"{{"v":1,"op":"{op}","payload":{payload}}}"#)
}

#[test]
fn every_command_encodes_with_its_exact_wire_shape() {
    let mut params = BTreeMap::new();
    params.insert("limit".to_owned(), ParamValue::Number(10.0));
    params.insert("l".to_owned(), ParamValue::Text("en-US".into()));
    params.insert("extend".to_owned(), ParamValue::Flag(true));
    let cases: Vec<(Command, &str)> = vec![
        (
            Command::Authorize,
            r#"{"v":1,"id":7,"op":"authorize","payload":{}}"#,
        ),
        (
            Command::SignOut,
            r#"{"v":1,"id":7,"op":"signOut","payload":{}}"#,
        ),
        (
            Command::SetQueue {
                ids: vec!["1".into(), "i.2_x-3".into()],
                start_index: Some(1),
            },
            r#"{"v":1,"id":7,"op":"setQueue","payload":{"ids":["1","i.2_x-3"],"startIndex":1}}"#,
        ),
        (
            Command::SetQueue {
                ids: vec!["1".into()],
                start_index: None,
            },
            r#"{"v":1,"id":7,"op":"setQueue","payload":{"ids":["1"]}}"#,
        ),
        (
            Command::PrepareNext {
                id: Some("2".into()),
            },
            r#"{"v":1,"id":7,"op":"prepareNext","payload":{"id":"2"}}"#,
        ),
        (
            Command::PrepareNext { id: None },
            r#"{"v":1,"id":7,"op":"prepareNext","payload":{"id":null}}"#,
        ),
        (Command::Play, r#"{"v":1,"id":7,"op":"play","payload":{}}"#),
        (
            Command::Pause,
            r#"{"v":1,"id":7,"op":"pause","payload":{}}"#,
        ),
        (Command::Next, r#"{"v":1,"id":7,"op":"next","payload":{}}"#),
        (
            Command::Previous,
            r#"{"v":1,"id":7,"op":"previous","payload":{}}"#,
        ),
        (
            Command::Seek { seconds: 12.5 },
            r#"{"v":1,"id":7,"op":"seek","payload":{"s":12.5}}"#,
        ),
        (
            Command::Volume { level: 0.5 },
            r#"{"v":1,"id":7,"op":"volume","payload":{"level":0.5}}"#,
        ),
        (
            Command::Equalizer {
                bands: [6.0, 2.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -0.5, -12.0],
            },
            r#"{"v":1,"id":7,"op":"equalizer","payload":{"bands":[6.0,2.5,0.0,0.0,0.0,0.0,0.0,0.0,-0.5,-12.0]}}"#,
        ),
        (
            Command::GetState,
            r#"{"v":1,"id":7,"op":"getState","payload":{}}"#,
        ),
        (
            Command::RetryCdm,
            r#"{"v":1,"id":7,"op":"retryCdm","payload":{}}"#,
        ),
        (
            Command::ApiRequest {
                path: "/v1/catalog/us/songs/123".into(),
                params,
            },
            r#"{"v":1,"id":7,"op":"apiRequest","payload":{"path":"/v1/catalog/us/songs/123","params":{"extend":true,"l":"en-US","limit":10.0}}}"#,
        ),
        (
            Command::ApiRequest {
                path: "/v1/me/library/songs".into(),
                params: BTreeMap::new(),
            },
            r#"{"v":1,"id":7,"op":"apiRequest","payload":{"path":"/v1/me/library/songs"}}"#,
        ),
    ];
    for (command, expected) in cases {
        let encoded = command.encode(7).expect("valid");
        assert_eq!(
            std::str::from_utf8(encoded.as_bytes()).expect("utf8"),
            format!("{expected}\n")
        );
    }
    let configure = Command::Configure {
        developer_token: Some(jwt()),
        app_name: "Banana".into(),
        app_build: "1.2.3".into(),
    }
    .encode(1)
    .expect("valid");
    let text = std::str::from_utf8(configure.as_bytes()).expect("utf8");
    assert!(
        text.starts_with(r#"{"v":1,"id":1,"op":"configure","payload":{"developerToken":"aaaa"#)
    );
    assert!(text.ends_with(",\"appName\":\"Banana\",\"appBuild\":\"1.2.3\"}}\n"));
}

#[test]
fn out_of_range_commands_are_refused_before_they_are_sent() {
    let bad = [
        Command::Seek { seconds: -1.0 },
        Command::Seek { seconds: 86_401.0 },
        Command::Seek { seconds: f64::NAN },
        Command::Seek {
            seconds: f64::INFINITY,
        },
        Command::Volume { level: 1.01 },
        Command::Volume { level: -0.1 },
        Command::Volume { level: f64::NAN },
        Command::Equalizer { bands: [12.5; 10] },
        Command::Equalizer {
            bands: [f64::NAN; 10],
        },
        Command::SetQueue {
            ids: vec![],
            start_index: None,
        },
        Command::SetQueue {
            ids: vec!["a".into(); 301],
            start_index: None,
        },
        Command::SetQueue {
            ids: vec!["a b".into()],
            start_index: None,
        },
        Command::SetQueue {
            ids: vec!["a\"b".into()],
            start_index: None,
        },
        Command::SetQueue {
            ids: vec!["x".repeat(65)],
            start_index: None,
        },
        Command::SetQueue {
            ids: vec!["a".into()],
            start_index: Some(1),
        },
        Command::ApiRequest {
            path: "/v1/catalog/us/songs?x=1".into(),
            params: BTreeMap::new(),
        },
        Command::ApiRequest {
            path: "/v1/catalog/us/../me".into(),
            params: BTreeMap::new(),
        },
        Command::ApiRequest {
            path: "/v1/catalog/USA/songs".into(),
            params: BTreeMap::new(),
        },
        Command::ApiRequest {
            path: "/v1/catalogue/us/songs".into(),
            params: BTreeMap::new(),
        },
        Command::ApiRequest {
            path: "/v1/meow".into(),
            params: BTreeMap::new(),
        },
        Command::ApiRequest {
            path: "https://evil.example/v1/me".into(),
            params: BTreeMap::new(),
        },
        Command::ApiRequest {
            path: "/v1/me//x".into(),
            params: BTreeMap::new(),
        },
        Command::ApiRequest {
            path: format!("/v1/me/{}", "a".repeat(300)),
            params: BTreeMap::new(),
        },
        Command::Configure {
            developer_token: Some(Secret::new("not-a-jwt".into())),
            app_name: "Banana".into(),
            app_build: "1".into(),
        },
        Command::Configure {
            developer_token: Some(jwt()),
            app_name: "Ban\nana".into(),
            app_build: "1".into(),
        },
        Command::Configure {
            developer_token: Some(Secret::new(format!(
                "{}.{}.{}",
                "a".repeat(2000),
                "b".repeat(2000),
                "c".repeat(200)
            ))),
            app_name: "B".into(),
            app_build: "1".into(),
        },
    ];
    for command in bad {
        assert_eq!(
            command.encode(1).unwrap_err(),
            ProtocolError::InvalidCommand,
            "{command:?}"
        );
    }
    let many: BTreeMap<String, ParamValue> = (0..17)
        .map(|i| (format!("k{i}"), ParamValue::Flag(true)))
        .collect();
    assert!(
        Command::ApiRequest {
            path: "/v1/me/x".into(),
            params: many
        }
        .encode(1)
        .is_err()
    );
    let nan = BTreeMap::from([("k".to_owned(), ParamValue::Number(f64::NAN))]);
    assert!(
        Command::ApiRequest {
            path: "/v1/me/x".into(),
            params: nan
        }
        .encode(1)
        .is_err()
    );
}

#[test]
fn queue_of_300_ids_fits_the_command_limit() {
    let ids: Vec<String> = (0..300).map(|i| format!("{:0>64}", i)).collect();
    let encoded = Command::SetQueue {
        ids,
        start_index: Some(299),
    }
    .encode(1);
    assert_eq!(
        encoded.unwrap_err(),
        ProtocolError::CommandTooLarge,
        "300 ids of 64 bytes exceed 16 KiB"
    );
    let ids: Vec<String> = (0..300).map(|i| format!("{:0>12}", i)).collect();
    assert!(
        Command::SetQueue {
            ids,
            start_index: Some(299)
        }
        .encode(1)
        .is_ok()
    );
}

#[test]
fn the_token_never_shows_in_debug_output() {
    let secret = jwt();
    let command = Command::Configure {
        developer_token: Some(secret),
        app_name: "Banana".into(),
        app_build: "1".into(),
    };
    let encoded = command.encode(1).expect("valid");
    for text in [format!("{command:?}"), format!("{encoded:?}")] {
        assert!(!text.contains("aaaaaaaa"), "{text}");
    }
    assert!(!ProtocolError::InvalidCommand.to_string().contains("aaaa"));
}

#[test]
fn valid_events_parse() {
    let r = parse_event(&line("ready", r#"{"cdm":"ready","cdmVersion":"4.10.3112.0","helperVersion":"0.1.0","electron":"45.5.0","musickit":"loaded","musickitVersion":"3.2.1"}"#)).expect("ready");
    assert!(
        matches!(r.event, Event::Ready(ref x) if x.cdm == Cdm::Ready && x.musickit == MusicKitState::Loaded)
    );
    let r = parse_event(&line("ready", r#"{"cdm":"unavailable","reason":"timeout","helperVersion":"0.1.0","electron":"45.5.0","musickit":"loading"}"#)).expect("ready");
    assert!(matches!(r.event, Event::Ready(ref x) if x.reason == Some(CdmReason::Timeout)));
    parse_event(&line(
        "authStatus",
        r#"{"configured":true,"state":"signedIn"}"#,
    ))
    .expect("auth");
    parse_event(&line(
        "authStatus",
        r#"{"configured":true,"state":"failed","reason":"cancelled"}"#,
    ))
    .expect("auth");
    // The final state of an authorize names the command it answers.
    let answer = parse_event(
        r#"{"v":1,"op":"authStatus","payload":{"configured":true,"state":"signedIn"},"replyTo":7}"#,
    )
    .expect("auth answer");
    assert!(matches!(answer.event, Event::AuthStatus(_)) && answer.reply_to == Some(7));
    let s = parse_event(&line(
        "state",
        r#"{"playback":"playing","volume":0.4,"index":2}"#,
    ))
    .expect("state");
    assert!(matches!(s.event, Event::State(x) if x.playback == Playback::Playing && x.index == 2));
    let n = parse_event(&line("nowPlaying", r#"{"id":"123","title":"T\u0000\u001b[31m","artist":"A","album":"B","durationMs":1000,"artworkUrl":"https://is1-ssl.mzstatic.com/a.jpg"}"#)).expect("np");
    let Event::NowPlaying(NowPlaying::Item(t)) = n.event else {
        panic!("item")
    };
    assert!(
        !t.title.as_str().chars().any(char::is_control),
        "{:?}",
        t.title.as_str()
    );
    assert!(t.artwork.is_some());
    let n = parse_event(&line(
        "nowPlaying",
        r#"{"id":"1","title":"T","artist":"A","album":"B","durationMs":1,"artworkUrl":null}"#,
    ))
    .expect("np");
    assert!(matches!(n.event, Event::NowPlaying(NowPlaying::Item(ref t)) if t.artwork.is_none()));
    let c = parse_event(&line("nowPlaying", r#"{"id":null}"#)).expect("cleared");
    assert_eq!(c.event, Event::NowPlaying(NowPlaying::Cleared));
    let t = parse_event(&line("token", r#"{"source":"web","expiresInS":4567000}"#)).expect("token");
    assert_eq!(
        t.event,
        Event::Token(TokenInUse {
            origin: TokenOrigin::Web,
            expires_in: Some(secs(4_567_000)),
        })
    );
    parse_event(&line("token", r#"{"source":"stored"}"#)).expect("token");
    parse_event(&line("token", r#"{"source":"server","expiresInS":43200}"#)).expect("token");
    for bad in [
        r#"{"source":"web"}"#,
        r#"{"source":"server"}"#,
        r#"{"source":"other","expiresInS":5}"#,
        r#"{"source":"web","expiresInS":-1}"#,
        r#"{"source":"web","expiresInS":99999999}"#,
        r#"{"source":"web","expiresInS":5,"developerToken":"x"}"#,
    ] {
        assert!(parse_event(&line("token", bad)).is_err(), "{bad}");
    }
    parse_event(&line("time", r#"{"s":1.5,"durationS":200}"#)).expect("time");
    parse_event(&line("time", r#"{"s":1.5}"#)).expect("time");
    let q = parse_event(&line(
        "queue",
        r#"{"index":0,"items":[{"id":"1","title":"T","artist":"A","durationMs":5}]}"#,
    ))
    .expect("queue");
    assert!(matches!(q.event, Event::Queue(ref x) if x.items.len() == 1));
    let e = parse_event(
        r#"{"v":1,"op":"error","payload":{"code":"response-filtered","message":"m"},"replyTo":9}"#,
    )
    .expect("error");
    assert_eq!(e.reply_to, Some(9));
    assert!(matches!(e.event, Event::Error(ref x) if x.code == ErrorCode::ResponseFiltered));
    let a = parse_event(r#"{"v":1,"op":"apiResult","payload":{"ok":true,"status":200,"data":{"data":[]}},"replyTo":3}"#).expect("api");
    assert_eq!(a.reply_to, Some(3));
}

/// A title, artist or album from the helper can carry a right-to-left override or an isolate that flips the text after it.
/// They are removed the same way as in catalog text.
#[test]
fn helper_text_loses_bidirectional_overrides_and_isolates() {
    let n = parse_event(&line(
        "nowPlaying",
        r#"{"id":"123","title":"evil\u202Egnp.exe","artist":"A\u2066B\u2069","album":"\u200FC\u061C","durationMs":1000}"#,
    ))
    .expect("nowPlaying");
    let Event::NowPlaying(NowPlaying::Item(track)) = n.event else {
        panic!("{n:?}");
    };
    assert_eq!(track.title.as_str(), "evilgnp.exe");
    assert_eq!(track.artist.as_str(), "AB");
    assert_eq!(track.album.as_str(), "C");
    let q = parse_event(&line(
        "queue",
        r#"{"index":0,"items":[{"id":"123","title":"x\u202Ey","artist":"\uFEFFz","durationMs":1000}]}"#,
    ))
    .expect("queue");
    let Event::Queue(queue) = q.event else {
        panic!("{q:?}");
    };
    assert_eq!(queue.items[0].title.as_str(), "xy");
    assert_eq!(queue.items[0].artist.as_str(), "z");
}

#[test]
fn every_error_code_of_the_protocol_doc_is_known() {
    let doc = include_str!("../../../apps/apple-player/PROTOCOL.md");
    let codes_line = doc
        .lines()
        .find(|l| l.starts_with("Error codes:"))
        .expect("codes line");
    let codes: Vec<&str> = codes_line
        .split('`')
        .nth(1)
        .expect("code list")
        .split_whitespace()
        .collect();
    assert!(codes.len() >= 20);
    for code in codes {
        let text = format!(r#"{{"v":1,"op":"error","payload":{{"code":"{code}","message":"m"}}}}"#);
        assert!(parse_event(&text).is_ok(), "{code}");
    }
}

#[test]
fn malformed_events_are_rejected() {
    let bad = [
        "".to_owned(),
        "not json".to_owned(),
        "[]".to_owned(),
        r#"{"v":2,"op":"state","payload":{"playback":"idle","volume":1,"index":-1}}"#.to_owned(),
        r#"{"v":1,"op":"mystery","payload":{}}"#.to_owned(),
        r#"{"v":1,"op":"state","payload":{"playback":"idle","volume":1,"index":-1},"extra":1}"#
            .to_owned(),
        r#"{"v":1,"op":"state","payload":{"playback":"idle","volume":1,"index":-1,"extra":1}}"#
            .to_owned(),
        r#"{"v":1,"op":"state","payload":{"playback":"dancing","volume":1,"index":-1}}"#.to_owned(),
        r#"{"v":1,"op":"state","payload":{"playback":"idle","volume":2,"index":-1}}"#.to_owned(),
        r#"{"v":1,"op":"state","payload":{"playback":"idle","volume":1,"index":-2}}"#.to_owned(),
        r#"{"v":1,"op":"state","payload":{"playback":"idle","volume":1,"index":301}}"#.to_owned(),
        r#"{"v":1,"op":"state","payload":{"playback":"idle","volume":1}}"#.to_owned(),
        r#"{"v":1,"op":"state","payload":{"playback":"idle","volume":1,"index":-1},"replyTo":-1}"#
            .to_owned(),
        line("time", r#"{"s":-1}"#),
        line("time", r#"{"s":99999}"#),
        line(
            "authStatus",
            r#"{"configured":true,"state":"signedIn","extra":1}"#,
        ),
        line("authStatus", r#"{"configured":"yes","state":"signedIn"}"#),
        line(
            "ready",
            r#"{"cdm":"ready","helperVersion":"1","electron":"1","musickit":"loaded","extra":1}"#,
        ),
        line(
            "ready",
            r#"{"cdm":"ready","helperVersion":"<script>","electron":"1","musickit":"loaded"}"#,
        ),
        line(
            "ready",
            r#"{"cdm":"maybe","helperVersion":"1","electron":"1","musickit":"loaded"}"#,
        ),
        line("error", r#"{"code":"made-up","message":"m"}"#),
        line("error", r#"{"code":"internal","message":"m","stack":"x"}"#),
        line(
            "nowPlaying",
            r#"{"id":"bad id","title":"T","artist":"A","album":"B","durationMs":1,"artworkUrl":null}"#,
        ),
        line(
            "nowPlaying",
            r#"{"id":"1","title":"T","artist":"A","album":"B","durationMs":-1,"artworkUrl":null}"#,
        ),
        line("nowPlaying", r#"{"id":null,"title":"x"}"#),
        line(
            "queue",
            r#"{"index":0,"items":[{"id":"1","title":"T","artist":"A","durationMs":5,"extra":1}]}"#,
        ),
        line("apiResult", r#"{"ok":true,"status":5000}"#),
    ];
    for text in bad {
        assert!(parse_event(&text).is_err(), "{text}");
    }
    let too_big = format!(
        r#"{{"v":1,"op":"error","payload":{{"code":"internal","message":"{}"}}}}"#,
        "x".repeat(MAX_EVENT_BYTES)
    );
    assert_eq!(
        parse_event(&too_big).unwrap_err(),
        ProtocolError::EventTooLarge
    );
}

#[test]
fn helper_text_is_sanitised_and_bounded() {
    let long = "x".repeat(5000);
    let n = parse_event(&line("nowPlaying", &format!(r#"{{"id":"1","title":"{long}","artist":"A","album":"B","durationMs":1,"artworkUrl":null}}"#))).expect("np");
    let Event::NowPlaying(NowPlaying::Item(t)) = n.event else {
        panic!("item")
    };
    assert_eq!(t.title.as_str().chars().count(), 300);
    let e = parse_event(&line(
        "error",
        &format!(r#"{{"code":"internal","message":"{long}"}}"#),
    ))
    .expect("error");
    assert!(matches!(e.event, Event::Error(ref x) if x.message.chars().count() == 200));
}

// ---------- state machine ----------

const T0: Duration = Duration::ZERO;

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

fn ready_event(cdm: Cdm, musickit: MusicKitState) -> Event {
    Event::Ready(Ready {
        cdm,
        reason: (cdm == Cdm::Unavailable).then_some(CdmReason::Timeout),
        cdm_version: None,
        helper_version: "1".into(),
        electron: "45".into(),
        musickit,
        musickit_version: None,
    })
}

fn good_ready() -> Event {
    ready_event(Cdm::Ready, MusicKitState::Loaded)
}

fn configured() -> Event {
    Event::AuthStatus(AuthStatus {
        configured: true,
        state: AuthState::SignedOut,
        reason: None,
    })
}

fn crashed() -> Event {
    Event::Error(HelperError {
        code: ErrorCode::PlayerCrashed,
        message: "gone".into(),
    })
}

fn playback(p: Playback) -> Event {
    Event::State(PlayerState {
        playback: p,
        volume: 1.0,
        index: 0,
    })
}

fn queue_at(index: i32) -> Event {
    let item = |id: &str| QueueItem {
        id: id.into(),
        title: PlainText::sanitize("t"),
        artist: PlainText::sanitize("a"),
        duration_ms: 1000,
    };
    Event::Queue(Queue {
        index,
        items: vec![item("a"), item("b")],
    })
}

fn queue_ab() -> Event {
    queue_at(1)
}

fn empty_queue() -> Event {
    Event::Queue(Queue {
        index: -1,
        items: vec![],
    })
}

fn track(id: &str) -> Event {
    Event::NowPlaying(NowPlaying::Item(TrackInfo {
        id: id.into(),
        title: PlainText::sanitize("t"),
        artist: PlainText::sanitize("a"),
        album: PlainText::sanitize("b"),
        duration_ms: 1000,
        artwork: None,
    }))
}

fn now_playing() -> Event {
    track("a")
}

fn time_at(seconds: f64) -> Event {
    Event::Time(Time {
        seconds,
        duration_seconds: Some(180.0),
    })
}

/// The commands a step sent, by short name, in order.
fn sent(actions: &[Action]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Send(Command::SetQueue { ids, start_index }) => {
                Some(format!("setQueue {} {start_index:?}", ids.join(",")))
            }
            Action::Send(Command::Seek { seconds }) => Some(format!("seek {seconds}")),
            Action::Send(Command::Play) => Some("play".to_owned()),
            Action::Send(Command::Volume { level }) => Some(format!("volume {level}")),
            Action::Send(_) => Some("other".to_owned()),
            _ => None,
        })
        .collect()
}

/// After a page crash or a process start: `ready`, token, `authStatus`. Returns what the last step asked for.
fn reconfigure(m: &mut Machine, at: Duration) -> Vec<Action> {
    assert!(configures(&m.step(at, Input::Event(good_ready()))));
    m.step(
        at,
        Input::TokenIssued {
            expires_in: secs(86_400),
        },
    );
    m.step(at + secs(1), Input::Event(configured()))
}

fn has(actions: &[Action], f: impl Fn(&Action) -> bool) -> bool {
    actions.iter().any(f)
}

fn spawns(a: &[Action]) -> bool {
    has(a, |x| matches!(x, Action::Spawn))
}

fn kills(a: &[Action]) -> bool {
    has(a, |x| matches!(x, Action::Kill))
}

fn closes(a: &[Action]) -> bool {
    has(a, |x| matches!(x, Action::CloseStdin))
}

fn configures(a: &[Action]) -> bool {
    has(a, |x| matches!(x, Action::ConfigureWithFreshToken))
}

/// Drives a machine to `Ready` at time `t`, token valid for `ttl`.
fn ready_machine(ttl: Duration) -> Machine {
    machine_with(Policy::default(), ttl)
}

fn machine_with(policy: Policy, ttl: Duration) -> Machine {
    let mut m = Machine::new(policy);
    assert!(spawns(&m.step(T0, Input::Start)));
    m.step(T0, Input::Spawned);
    assert!(configures(&m.step(secs(2), Input::Event(good_ready()))));
    m.step(secs(2), Input::TokenIssued { expires_in: ttl });
    let a = m.step(secs(3), Input::Event(configured()));
    assert!(has(&a, |x| matches!(x, Action::Status(Status::Ready))));
    assert!(
        !has(&a, |x| matches!(x, Action::Send(_))),
        "nothing to restore the first time"
    );
    assert!(m.accepts_commands());
    m
}

#[test]
fn the_first_configure_sends_the_desired_volume_and_counts_a_page() {
    let mut m = Machine::new(Policy::default());
    m.set_volume(0.25);
    assert!(spawns(&m.step(T0, Input::Start)));
    m.step(T0, Input::Spawned);
    assert!(configures(&m.step(secs(2), Input::Event(good_ready()))));
    m.step(
        secs(2),
        Input::TokenIssued {
            expires_in: secs(86_400),
        },
    );
    let a = m.step(secs(3), Input::Event(configured()));
    assert_eq!(sent(&a), ["volume 0.25"]);
    assert!(has(&a, |x| matches!(x, Action::Status(Status::Ready))));
    assert_eq!(m.config_generation(), 1);
}

#[test]
fn each_configure_sends_the_latest_volume_before_restore_or_play() {
    let mut m = ready_machine(secs(86_400));
    m.set_volume(0.25);
    set_target(&mut m, secs(9), Some(target("b", 30.5, true)));
    m.step(secs(10), Input::Event(track("b")));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    // An edit during recovery keeps only the newest level; it goes out ahead of setQueue, seek and play.
    m.set_volume(0.4);
    m.step(secs(13), Input::Event(crashed()));
    let a = reconfigure(&mut m, secs(15));
    assert_eq!(sent(&a), ["volume 0.4", "setQueue b None"]);
    assert_eq!(m.config_generation(), 2);
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"]);
}

#[test]
fn happy_path_reaches_ready_and_only_then_accepts_commands() {
    let mut m = Machine::new(Policy::default());
    assert!(!m.accepts_commands());
    let a = m.step(T0, Input::Start);
    assert!(spawns(&a) && has(&a, |x| matches!(x, Action::Status(Status::Starting))));
    m.step(T0, Input::Spawned);
    assert!(!m.accepts_commands());
    m.step(secs(1), Input::Event(good_ready()));
    assert!(!m.accepts_commands());
    m.step(
        secs(1),
        Input::TokenIssued {
            expires_in: secs(86_400),
        },
    );
    m.step(secs(2), Input::Event(configured()));
    assert!(m.accepts_commands());
}

#[test]
fn ready_must_arrive_within_the_deadline_then_backoff_then_respawn() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    assert!(!kills(&m.step(secs(44), Input::Tick)));
    assert_eq!(m.next_deadline(secs(44)), Some(secs(45)));
    let a = m.step(secs(45), Input::Tick);
    assert!(kills(&a));
    assert_eq!(
        m.next_deadline(secs(45)),
        Some(secs(46)),
        "first backoff is 1 s"
    );
    assert!(!spawns(
        &m.step(secs(45) + Duration::from_millis(900), Input::Tick)
    ));
    assert!(spawns(&m.step(secs(46), Input::Tick)));
}

#[test]
fn backoff_doubles_and_gives_up_after_the_restart_limit() {
    let mut m = Machine::new(Policy::default());
    let mut now = T0;
    m.step(now, Input::Start);
    let mut waits = Vec::new();
    for _ in 0..3 {
        m.step(now, Input::Spawned);
        m.step(now, Input::Exited(Some(1)));
        let until = m.next_deadline(now).expect("backoff");
        waits.push(until - now);
        now = until;
        assert!(spawns(&m.step(now, Input::Tick)));
    }
    assert_eq!(waits, [secs(1), secs(2), secs(4)]);
    m.step(now, Input::Spawned);
    let a = m.step(now, Input::Exited(Some(1)));
    assert!(has(&a, |x| matches!(
        x,
        Action::Status(Status::Unavailable(UnavailableReason::HelperFailing))
    )));
    assert_eq!(m.next_deadline(now), Some(now + secs(30)));
    assert!(
        !spawns(&m.step(now + secs(29), Input::Tick)),
        "no quick respawn without a retry"
    );
    // The user retries: counters reset.
    assert!(spawns(&m.step(now + secs(29), Input::Retry)));
    assert_eq!(m.restarts(), 0);
}

#[test]
fn backoff_is_capped_at_eight_seconds() {
    assert_eq!(
        [1, 2, 3, 4, 5, 9].map(Policy::backoff),
        [secs(1), secs(2), secs(4), secs(8), secs(8), secs(8)]
    );
}

#[test]
fn exit_codes_4_and_5_are_final() {
    for (code, reason) in [
        (4, UnavailableReason::BadDataDir),
        (5, UnavailableReason::AnotherInstance),
    ] {
        let mut m = Machine::new(Policy::default());
        m.step(T0, Input::Start);
        m.step(T0, Input::Spawned);
        let a = m.step(secs(1), Input::Exited(Some(code)));
        assert!(has(
            &a,
            |x| matches!(x, Action::Status(Status::Unavailable(r)) if *r == reason)
        ));
        assert!(!spawns(&m.step(secs(60), Input::Tick)));
        assert_eq!(m.restarts(), 0);
    }
}

#[test]
fn musickit_unavailable_restarts_the_process() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    let a = m.step(
        secs(1),
        Input::Event(ready_event(Cdm::Ready, MusicKitState::Unavailable)),
    );
    assert!(kills(&a));
    assert_eq!(m.restarts(), 1);
    // `loading` just keeps waiting.
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    let a = m.step(
        secs(1),
        Input::Event(ready_event(Cdm::Ready, MusicKitState::Loading)),
    );
    assert!(!kills(&a) && !configures(&a));
    assert!(configures(&m.step(secs(2), Input::Event(good_ready()))));
}

#[test]
fn cdm_unavailable_waits_for_the_user_retry() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    let a = m.step(
        secs(1),
        Input::Event(ready_event(Cdm::Unavailable, MusicKitState::Loaded)),
    );
    assert!(has(&a, |x| matches!(
        x,
        Action::Status(Status::CdmUnavailable(Some(CdmReason::Timeout)))
    )));
    assert!(
        !kills(&m.step(secs(600), Input::Tick)),
        "no deadline while waiting for the user"
    );
    let a = m.step(secs(601), Input::Retry);
    assert!(has(&a, |x| matches!(x, Action::Send(Command::RetryCdm))));
    assert!(configures(&m.step(secs(602), Input::Event(good_ready()))));
}

#[test]
fn a_play_refused_after_a_failed_queue_load_is_not_a_lost_page() {
    // A restricted song fails its setQueue, and the play queued behind it is refused with queue-not-loaded. Before, the
    // helper sent player-load-failed for that refusal, which reloaded the page and dropped Apple Music for about 30 s.
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    let a = m.step(
        secs(11),
        Input::Event(Event::Error(HelperError {
            code: ErrorCode::QueueNotLoaded,
            message: "queue not loaded".into(),
        })),
    );
    assert!(
        !has(&a, |x| matches!(x, Action::Status(_))),
        "no status change: {a:?}"
    );
    assert!(m.accepts_commands(), "the page and the sign in stay up");
    // The code still parses off the wire, with the command id it answers.
    let r = parse_event(&line(
        "error",
        r#"{"code":"queue-not-loaded","message":"queue not loaded"}"#,
    ))
    .expect("queue-not-loaded is a known helper code");
    assert!(matches!(r.event, Event::Error(ref e) if e.code == ErrorCode::QueueNotLoaded));
    // A real page load failure still recovers the page.
    let a = m.step(
        secs(12),
        Input::Event(Event::Error(HelperError {
            code: ErrorCode::PlayerLoadFailed,
            message: "load failed -3".into(),
        })),
    );
    assert!(has(&a, |x| matches!(x, Action::Status(Status::Recovering))));
}

#[test]
fn page_crash_waits_for_ready_reconfigures_and_restores_the_queue() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(
        secs(11),
        Input::Event(Event::Time(Time {
            seconds: 30.5,
            duration_seconds: Some(180.0),
        })),
    );
    let a = m.step(secs(12), Input::Event(crashed()));
    assert!(has(&a, |x| matches!(x, Action::Status(Status::Recovering))));
    assert!(!m.accepts_commands());
    // An empty queue event from the recreated page must not erase the saved queue.
    m.step(
        secs(12),
        Input::Event(Event::Queue(Queue {
            index: -1,
            items: vec![],
        })),
    );
    assert!(configures(&m.step(secs(14), Input::Event(good_ready()))));
    m.step(
        secs(14),
        Input::TokenIssued {
            expires_in: secs(86_400),
        },
    );
    let a = m.step(secs(15), Input::Event(configured()));
    let restore = a.iter().find_map(|x| match x {
        Action::Send(Command::SetQueue { ids, start_index }) => Some((ids.clone(), *start_index)),
        _ => None,
    });
    assert_eq!(
        restore,
        Some((vec!["a".to_owned(), "b".to_owned()], Some(1)))
    );
    assert!(
        !has(&a, |x| matches!(x, Action::Send(Command::Play))),
        "restoring never starts playback"
    );
    let a = m.step(secs(16), Input::Event(track("b")));
    assert!(has(
        &a,
        |x| matches!(x, Action::Send(Command::Seek { seconds }) if (*seconds - 30.5).abs() < 1e-9)
    ));
    // The seek is applied once.
    assert!(!has(
        &m.step(secs(17), Input::Event(track("b"))),
        |x| matches!(x, Action::Send(_))
    ));
}

#[test]
fn after_three_page_recreations_the_process_is_restarted() {
    let mut m = ready_machine(secs(86_400));
    let mut now = secs(10);
    for _ in 0..3 {
        let a = m.step(now, Input::Event(crashed()));
        assert!(!kills(&a));
        m.step(now, Input::Event(good_ready()));
        m.step(
            now,
            Input::TokenIssued {
                expires_in: secs(86_400),
            },
        );
        m.step(now, Input::Event(configured()));
        now += secs(5);
    }
    let a = m.step(now, Input::Event(crashed()));
    assert!(kills(&a), "fourth crash: replace the process");
    assert_eq!(m.restarts(), 1);
    assert!(spawns(&m.step(now + secs(1), Input::Tick)));
}

#[test]
fn a_token_failure_is_tried_again_and_a_configure_failure_is_final_until_retry() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    m.step(secs(1), Input::Event(good_ready()));
    let a = m.step(secs(1), Input::TokenFailed);
    assert!(
        kills(&a)
            && has(&a, |x| matches!(
                x,
                Action::Status(Status::Unavailable(UnavailableReason::TokenFailed))
            ))
    );
    assert!(!spawns(&m.step(secs(30), Input::Tick)));
    assert!(spawns(&m.step(secs(31), Input::Tick)));

    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    m.step(secs(1), Input::Event(good_ready()));
    m.step(
        secs(1),
        Input::TokenIssued {
            expires_in: secs(100_000),
        },
    );
    let a = m.step(
        secs(2),
        Input::Event(Event::Error(HelperError {
            code: ErrorCode::ConfigureFailed,
            message: "bad".into(),
        })),
    );
    assert!(
        kills(&a)
            && has(&a, |x| matches!(
                x,
                Action::Status(Status::Unavailable(UnavailableReason::ConfigureFailed))
            ))
    );
    assert_eq!(m.next_deadline(secs(2)), None);
    assert!(!spawns(&m.step(secs(10_000), Input::Tick)));
    assert!(spawns(&m.step(secs(10_001), Input::Retry)));
}

#[test]
fn configure_must_finish_within_its_deadline() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    m.step(secs(1), Input::Event(good_ready()));
    assert!(!kills(&m.step(secs(20), Input::Tick)));
    assert!(kills(&m.step(secs(21), Input::Tick)));
}

#[test]
fn token_is_renewed_by_a_planned_restart_while_idle() {
    let ttl = secs(4 * 3600);
    let expires = secs(2) + ttl;
    let soft = expires - secs(3600);
    let mut m = ready_machine(ttl);
    assert_eq!(m.next_deadline(secs(3)), Some(soft));
    assert!(!closes(&m.step(soft - secs(1), Input::Tick)));
    // Playing: not yet.
    m.step(soft - secs(1), Input::Event(playback(Playback::Playing)));
    assert!(!closes(&m.step(soft, Input::Tick)));
    assert!(
        m.next_deadline(soft).is_some_and(|d| d <= soft + secs(30)),
        "looks again soon"
    );
    // Idle: planned restart, not counted as a failure.
    m.step(soft + secs(10), Input::Event(playback(Playback::Paused)));
    assert!(!closes(&m.step(soft + secs(30), Input::Tick)));
    let a = m.step(soft + secs(35), Input::Tick);
    assert!(closes(&a) && has(&a, |x| matches!(x, Action::Status(Status::Recovering))));
    assert!(!m.accepts_commands());
    let a = m.step(soft + secs(36), Input::Exited(Some(0)));
    assert!(spawns(&a));
    assert_eq!(m.restarts(), 0);
}

fn token_rejected() -> Event {
    Event::Error(HelperError {
        code: ErrorCode::TokenRejected,
        message: "refused".into(),
    })
}

/// The web player's token replaces the stored one that was sent, and its expiry decides when the token is renewed.
#[test]
fn the_token_the_helper_found_sets_the_renewal_time() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    m.step(secs(2), Input::Event(good_ready()));
    m.step(
        secs(2),
        Input::TokenIssued {
            expires_in: secs(3 * 3600),
        },
    );
    let web = TokenInUse {
        origin: TokenOrigin::Web,
        expires_in: Some(secs(50 * 86_400)),
    };
    m.step(secs(3), Input::Event(Event::Token(web)));
    m.step(secs(4), Input::Event(configured()));
    assert_eq!(
        m.next_deadline(secs(5)),
        Some(secs(3 + 50 * 86_400 - 3600)),
        "the stored token's three hours no longer count"
    );
}

/// A token Apple refuses is renewed once, at a quiet moment, and a second refusal soon after does not restart again.
#[test]
fn a_refused_token_is_renewed_once_and_does_not_loop() {
    let mut m = ready_machine(secs(50 * 86_400));
    m.step(secs(10), Input::Event(playback(Playback::Playing)));
    m.step(secs(20), Input::Event(token_rejected()));
    assert!(
        !closes(&m.step(secs(60), Input::Tick)),
        "a playing track is not cut off"
    );
    m.step(secs(90), Input::Event(playback(Playback::Paused)));
    assert!(!closes(&m.step(secs(93), Input::Tick)));
    assert!(closes(&m.step(secs(98), Input::Tick)));
    assert!(spawns(&m.step(secs(99), Input::Exited(Some(0)))));
    assert_eq!(m.restarts(), 0, "not a failure");
    m.step(secs(99), Input::Spawned);
    m.step(secs(99), Input::Event(good_ready()));
    m.step(
        secs(99),
        Input::TokenIssued {
            expires_in: secs(50 * 86_400),
        },
    );
    m.step(secs(99), Input::Event(configured()));
    // The new token is refused as well.
    m.step(secs(100), Input::Event(token_rejected()));
    assert!(!closes(&m.step(secs(3600), Input::Tick)));
    // An hour after the first refusal one more renewal is allowed.
    m.step(secs(3700), Input::Event(token_rejected()));
    assert!(!closes(&m.step(secs(3701), Input::Tick)));
    assert!(closes(&m.step(secs(3706), Input::Tick)));
}

/// Music that never pauses is interrupted at a track boundary, or after ten minutes at the latest.
#[test]
fn a_refused_token_waits_for_a_track_boundary_at_most_ten_minutes() {
    let mut m = ready_machine(secs(50 * 86_400));
    m.step(secs(10), Input::Event(playback(Playback::Playing)));
    m.step(secs(20), Input::Event(token_rejected()));
    assert!(!closes(&m.step(secs(619), Input::Tick)));
    assert!(closes(&m.step(secs(620), Input::Tick)));
}

/// A build with a token server may change issuer at that restart, so it keeps to a gap between songs.
#[test]
fn with_a_backup_server_a_refused_token_waits_for_a_gap_between_songs() {
    let mut m = machine_with(
        Policy {
            refused_token_waits: true,
            ..Policy::default()
        },
        secs(50 * 86_400),
    );
    m.step(secs(10), Input::Event(playback(Playback::Playing)));
    m.step(secs(20), Input::Event(token_rejected()));
    assert!(
        !closes(&m.step(secs(620), Input::Tick)),
        "no ten minute cut"
    );
    assert!(!closes(&m.step(secs(3499), Input::Tick)));
    assert!(closes(&m.step(secs(3500), Input::Tick)), "an hour at most");

    let policy = Policy {
        refused_token_waits: true,
        ..Policy::default()
    };
    let mut m = machine_with(policy, secs(50 * 86_400));
    m.step(secs(10), Input::Event(playback(Playback::Playing)));
    m.step(secs(20), Input::Event(token_rejected()));
    m.step(secs(1000), Input::Event(playback(Playback::Idle)));
    m.step(secs(1010), Input::Tick);
    assert!(
        closes(&m.step(secs(1015), Input::Tick)),
        "at once when idle"
    );
}

#[test]
fn token_is_renewed_even_while_playing_at_the_hard_margin() {
    let ttl = secs(4 * 3600);
    let mut m = ready_machine(ttl);
    m.step(secs(10), Input::Event(playback(Playback::Playing)));
    let hard = secs(2) + ttl - secs(120);
    assert!(!closes(&m.step(hard - secs(1), Input::Tick)));
    assert!(closes(&m.step(hard, Input::Tick)));
}

#[test]
fn a_helper_that_ignores_the_closed_pipe_is_killed_after_the_grace() {
    let mut m = ready_machine(secs(4 * 3600));
    m.step(secs(10), Input::Event(playback(Playback::Idle)));
    let soft = secs(2) + secs(4 * 3600) - secs(3600);
    m.step(soft, Input::Tick);
    let soft = soft + secs(5);
    assert!(closes(&m.step(soft, Input::Tick)));
    assert!(!kills(&m.step(soft + secs(2), Input::Tick)));
    assert!(kills(&m.step(soft + secs(3), Input::Tick)));
    assert!(spawns(&m.step(soft + secs(3), Input::Exited(None))));
}

#[test]
fn shutdown_closes_stdin_then_kills_after_the_grace() {
    let mut m = ready_machine(secs(86_400));
    let a = m.step(secs(10), Input::Shutdown);
    assert!(closes(&a) && has(&a, |x| matches!(x, Action::Status(Status::ShuttingDown))));
    assert!(!m.accepts_commands());
    assert!(!kills(&m.step(secs(12), Input::Tick)));
    assert!(kills(&m.step(secs(13), Input::Tick)));
    let a = m.step(secs(13), Input::Exited(None));
    assert!(has(&a, |x| matches!(x, Action::Status(Status::Stopped))));

    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Shutdown);
    let a = m.step(secs(10), Input::Exited(Some(0)));
    assert!(has(&a, |x| matches!(x, Action::Status(Status::Stopped))));
}

#[test]
fn shutdown_while_waiting_to_restart_stops_at_once() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    m.step(secs(1), Input::Exited(Some(1)));
    let a = m.step(secs(1), Input::Shutdown);
    assert!(has(&a, |x| matches!(x, Action::Status(Status::Stopped))));
    assert!(!spawns(&m.step(secs(10), Input::Tick)));
}

#[test]
fn a_late_exit_of_a_killed_process_is_ignored() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    m.step(secs(45), Input::Tick);
    assert_eq!(m.restarts(), 1);
    m.step(secs(45), Input::Exited(None));
    assert_eq!(
        m.restarts(),
        1,
        "the kill's own exit is not a second failure"
    );
}

#[test]
fn too_many_malformed_lines_replace_the_process() {
    let mut m = ready_machine(secs(86_400));
    for _ in 0..20 {
        assert!(!kills(&m.step(secs(5), Input::Malformed)));
    }
    assert!(kills(&m.step(secs(5), Input::Malformed)));
}

#[test]
fn spawn_failure_counts_like_a_crash() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    m.step(T0, Input::SpawnFailed);
    assert_eq!(m.restarts(), 1);
    assert_eq!(m.next_deadline(T0), Some(secs(1)));
}

#[test]
fn an_empty_queue_from_the_running_player_is_honoured() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(time_at(30.5)));
    // The user cleared the queue while the helper was healthy.
    m.step(secs(20), Input::Event(empty_queue()));
    m.step(secs(21), Input::Event(crashed()));
    let a = reconfigure(&mut m, secs(23));
    assert!(m.accepts_commands());
    assert_eq!(sent(&a), Vec::<String>::new(), "nothing is left to restore");
}

#[test]
fn an_empty_queue_while_the_helper_starts_keeps_the_saved_queue() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(12), Input::Event(crashed()));
    for at in [12, 13] {
        m.step(secs(at), Input::Event(empty_queue()));
    }
    let a = reconfigure(&mut m, secs(14));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
}

#[test]
fn malformed_lines_are_counted_over_a_window() {
    let mut m = ready_machine(secs(86_400));
    // 20 lines now and 20 lines two minutes later are fine: each burst is under the limit.
    for _ in 0..20 {
        assert!(!kills(&m.step(secs(5), Input::Malformed)));
    }
    for _ in 0..20 {
        assert!(!kills(&m.step(secs(125), Input::Malformed)));
    }
    // A burst over the limit inside one window still replaces the process.
    let mut m = ready_machine(secs(86_400));
    for i in 0..20 {
        assert!(!kills(
            &m.step(secs(5) + Duration::from_secs(i), Input::Malformed)
        ));
    }
    assert!(kills(&m.step(secs(30), Input::Malformed)));
    // Lines that aged out of the window no longer count.
    let mut m = ready_machine(secs(86_400));
    for _ in 0..20 {
        m.step(secs(5), Input::Malformed);
    }
    assert!(!kills(&m.step(secs(65), Input::Malformed)));
}

#[test]
fn a_crash_while_playing_restores_the_position_and_resumes() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(10), Input::Event(now_playing()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    // The recreated page reports an idle player before it is configured.
    m.step(secs(14), Input::Event(playback(Playback::Idle)));
    let a = reconfigure(&mut m, secs(15));
    assert_eq!(
        sent(&a),
        ["setQueue a,b Some(1)"],
        "play waits for the track"
    );
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"]);
    assert!(sent(&m.step(secs(18), Input::Event(track("b")))).is_empty());
}

#[test]
fn a_crash_while_paused_does_not_start_playback() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Paused)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    reconfigure(&mut m, secs(15));
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5"]);
}

#[test]
fn a_process_failure_while_playing_resumes_after_the_restart() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(5.0)));
    m.step(secs(13), Input::Exited(Some(1)));
    assert!(spawns(&m.step(secs(14), Input::Tick)));
    m.step(secs(14), Input::Spawned);
    // A second failure before the helper is up must not lose the intent to resume.
    m.step(secs(20), Input::Exited(Some(1)));
    assert!(spawns(&m.step(secs(22), Input::Tick)));
    m.step(secs(22), Input::Spawned);
    let a = reconfigure(&mut m, secs(24));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(secs(26), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 5", "play"]);
}

#[test]
fn a_manual_retry_never_resumes_old_music() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    let mut now = secs(12);
    for _ in 0..4 {
        m.step(now, Input::Exited(Some(1)));
        now += secs(10);
        m.step(now, Input::Tick);
        m.step(now, Input::Spawned);
    }
    m.step(now, Input::Exited(Some(1)));
    assert_eq!(
        m.status(),
        Status::Unavailable(UnavailableReason::HelperFailing)
    );
    now += secs(100);
    assert!(spawns(&m.step(now, Input::Retry)));
    m.step(now, Input::Spawned);
    let a = reconfigure(&mut m, now + secs(2));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(now + secs(4), Input::Event(track("b")));
    assert!(sent(&a).is_empty(), "no play after a manual retry: {a:?}");
}

#[test]
fn past_the_soft_margin_the_planned_restart_waits_for_a_track_boundary() {
    let ttl = secs(4 * 3600);
    let soft = secs(2) + ttl - secs(3600);
    let mut m = ready_machine(ttl);
    m.step(secs(5), Input::Event(queue_at(0)));
    m.step(secs(5), Input::Event(track("a")));
    m.step(secs(6), Input::Event(playback(Playback::Playing)));
    // Before the soft margin a track change is nothing special.
    let a = m.step(secs(100), Input::Event(track("b")));
    assert!(!closes(&a));
    m.step(secs(101), Input::Event(track("a")));
    m.step(soft - secs(1), Input::Event(time_at(150.0)));
    // Past it, mid-track, the restart is not forced.
    assert!(!closes(&m.step(soft, Input::Tick)));
    assert!(!closes(&m.step(soft + secs(60), Input::Tick)));
    // The next track boundary starts it, without a seek and with the new track as the start.
    let a = m.step(soft + secs(90), Input::Event(track("b")));
    assert!(closes(&a) && has(&a, |x| matches!(x, Action::Status(Status::Recovering))));
    let a = m.step(soft + secs(91), Input::Exited(Some(0)));
    assert!(spawns(&a));
    assert_eq!(m.restarts(), 0, "a planned restart is not a failure");
    m.step(soft + secs(91), Input::Spawned);
    let a = reconfigure(&mut m, soft + secs(93));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(soft + secs(95), Input::Event(track("b")));
    assert_eq!(
        sent(&a),
        ["play"],
        "music continues, from the start of the track"
    );
}

#[test]
fn a_boundary_restart_while_paused_does_not_start_playback() {
    let ttl = secs(4 * 3600);
    let soft = secs(2) + ttl - secs(3600);
    let mut m = ready_machine(ttl);
    m.step(secs(5), Input::Event(queue_at(0)));
    m.step(secs(5), Input::Event(track("a")));
    m.step(secs(6), Input::Event(playback(Playback::Paused)));
    // Paused counts as idle: the plain idle restart happens at the soft margin.
    assert!(!closes(&m.step(soft, Input::Tick)));
    let soft = soft + secs(5);
    assert!(closes(&m.step(soft, Input::Tick)));
    m.step(soft + secs(1), Input::Exited(Some(0)));
    m.step(soft + secs(1), Input::Spawned);
    let a = reconfigure(&mut m, soft + secs(3));
    assert_eq!(sent(&a), ["setQueue a,b Some(0)"]);
    let a = m.step(soft + secs(5), Input::Event(track("a")));
    assert!(sent(&a).is_empty(), "{a:?}");
}

#[test]
fn the_hard_margin_interrupts_a_track_and_then_resumes_it() {
    let ttl = secs(4 * 3600);
    let hard = secs(2) + ttl - secs(120);
    let mut m = ready_machine(ttl);
    m.step(secs(5), Input::Event(queue_at(0)));
    m.step(secs(5), Input::Event(track("a")));
    m.step(secs(6), Input::Event(playback(Playback::Playing)));
    m.step(hard - secs(5), Input::Event(time_at(61.0)));
    assert!(closes(&m.step(hard, Input::Tick)));
    // The helper reports an idle player while it shuts down; that must not cancel the resume.
    m.step(hard + secs(1), Input::Event(playback(Playback::Idle)));
    m.step(hard + secs(1), Input::Exited(Some(0)));
    m.step(hard + secs(1), Input::Spawned);
    let a = reconfigure(&mut m, hard + secs(3));
    assert_eq!(sent(&a), ["setQueue a,b Some(0)"]);
    let a = m.step(hard + secs(5), Input::Event(track("a")));
    assert_eq!(sent(&a), ["seek 61", "play"]);
}

#[test]
fn a_restore_that_never_reports_a_track_does_not_resume_much_later() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    reconfigure(&mut m, secs(15));
    // Minutes later the user starts something else.
    let a = m.step(secs(400), Input::Event(track("b")));
    assert!(sent(&a).is_empty(), "{a:?}");
}

/// Plays queue [a, b] on track `a`, then runs past the soft margin of a 4 hour token. Returns the machine and the soft margin.
fn playing_past_soft_margin() -> (Machine, Duration) {
    let ttl = secs(4 * 3600);
    let soft = secs(2) + ttl - secs(3600);
    let mut m = ready_machine(ttl);
    m.step(secs(5), Input::Event(queue_at(0)));
    m.step(secs(5), Input::Event(track("a")));
    m.step(secs(6), Input::Event(playback(Playback::Playing)));
    m.step(soft - secs(1), Input::Event(time_at(170.0)));
    (m, soft)
}

#[test]
fn ended_between_tracks_is_not_idle_so_the_boundary_restart_resumes() {
    let (mut m, soft) = playing_past_soft_margin();
    // The track ends; `ended` arrives before the next `nowPlaying`. No tick may restart the helper on it.
    m.step(soft + secs(10), Input::Event(playback(Playback::Ended)));
    for at in [11, 12, 20, 40] {
        assert!(
            !closes(&m.step(soft + secs(at), Input::Tick)),
            "no restart on ended, tick at +{at}"
        );
    }
    let a = m.step(soft + secs(41), Input::Event(track("b")));
    assert!(closes(&a), "the track change is the boundary");
    m.step(soft + secs(42), Input::Exited(Some(0)));
    m.step(soft + secs(42), Input::Spawned);
    let a = reconfigure(&mut m, soft + secs(44));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(soft + secs(46), Input::Event(track("b")));
    assert_eq!(sent(&a), ["play"]);
}

#[test]
fn idle_must_hold_for_a_few_seconds_before_the_renewal_restart() {
    let (mut m, soft) = playing_past_soft_margin();
    m.step(soft + secs(10), Input::Event(playback(Playback::Stopped)));
    assert!(!closes(&m.step(soft + secs(11), Input::Tick)));
    assert!(!closes(&m.step(soft + secs(12), Input::Tick)));
    // The player starts something again: the clock starts over.
    m.step(soft + secs(12), Input::Event(playback(Playback::Loading)));
    m.step(soft + secs(13), Input::Event(playback(Playback::Idle)));
    assert!(!closes(&m.step(soft + secs(15), Input::Tick)));
    assert!(!closes(&m.step(soft + secs(16), Input::Tick)));
    assert!(closes(&m.step(soft + secs(21), Input::Tick)));
}

#[test]
fn a_crash_while_ended_continues_at_the_next_track_not_the_finished_one() {
    let (mut m, soft) = playing_past_soft_margin();
    m.step(soft + secs(10), Input::Event(playback(Playback::Ended)));
    m.step(soft + secs(11), Input::Event(crashed()));
    let a = reconfigure(&mut m, soft + secs(14));
    assert_eq!(
        sent(&a),
        ["setQueue a,b Some(1)"],
        "queue restored at the next track"
    );
    let a = m.step(soft + secs(16), Input::Event(track("b")));
    assert_eq!(
        sent(&a),
        ["play"],
        "from its start, no seek into the finished track"
    );
}

#[test]
fn a_crash_after_the_last_track_ended_plays_nothing() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(179.0)));
    m.step(secs(13), Input::Event(playback(Playback::Ended)));
    m.step(secs(14), Input::Event(crashed()));
    let a = reconfigure(&mut m, secs(16));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(secs(18), Input::Event(track("b")));
    assert!(sent(&a).is_empty(), "{a:?}");
}

#[test]
fn a_second_page_crash_inside_the_restore_window_keeps_the_play_intent() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    let a = reconfigure(&mut m, secs(15));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    // The restored track has not reported yet when the page dies again. The fresh page is idle at position 0.
    m.step(secs(18), Input::Event(crashed()));
    m.step(secs(19), Input::Event(playback(Playback::Idle)));
    m.step(secs(19), Input::Event(time_at(0.0)));
    let a = reconfigure(&mut m, secs(21));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(secs(23), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"]);
}

#[test]
fn a_process_exit_inside_the_restore_window_keeps_the_play_intent() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    reconfigure(&mut m, secs(15));
    m.step(secs(18), Input::Exited(Some(1)));
    assert!(spawns(&m.step(secs(19), Input::Tick)));
    m.step(secs(19), Input::Spawned);
    m.step(secs(20), Input::Event(time_at(0.0)));
    let a = reconfigure(&mut m, secs(21));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(secs(23), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"]);
}

#[test]
fn a_different_track_cancels_the_restore() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    reconfigure(&mut m, secs(15));
    // The restored track (b) never reports; the user starts track x inside the window.
    let a = m.step(secs(20), Input::Event(track("x")));
    assert!(sent(&a).is_empty(), "{a:?}");
    let a = m.step(secs(21), Input::Event(track("b")));
    assert!(
        sent(&a).is_empty(),
        "the restore is gone, not postponed: {a:?}"
    );
}

#[test]
fn a_manual_retry_after_cdm_unavailable_never_plays() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    let a = m.step(
        secs(14),
        Input::Event(ready_event(Cdm::Unavailable, MusicKitState::Loaded)),
    );
    assert!(has(&a, |x| matches!(
        x,
        Action::Status(Status::CdmUnavailable(_))
    )));
    // Ten minutes later the user retries.
    let a = m.step(secs(614), Input::Retry);
    assert!(has(&a, |x| matches!(x, Action::Send(Command::RetryCdm))));
    let a = reconfigure(&mut m, secs(616));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(secs(618), Input::Event(track("b")));
    assert!(!sent(&a).contains(&"play".to_owned()), "{a:?}");
}

#[test]
fn a_resume_intent_expires_with_age() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(5.0)));
    // The helper keeps failing to come up; it finally recovers about two minutes after the music stopped.
    m.step(secs(13), Input::Exited(Some(1)));
    let mut now = secs(14);
    for _ in 0..2 {
        assert!(spawns(&m.step(now, Input::Tick)));
        m.step(now, Input::Spawned);
        now += secs(45);
        assert!(kills(&m.step(now, Input::Tick)));
        now += Policy::backoff(m.restarts());
    }
    assert!(spawns(&m.step(now, Input::Tick)));
    m.step(now, Input::Spawned);
    let a = reconfigure(&mut m, now + secs(40));
    assert!(now + secs(41) - secs(13) > crate::machine::RESUME_MAX_AGE);
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    let a = m.step(now + secs(43), Input::Event(track("b")));
    assert_eq!(
        sent(&a),
        ["seek 5"],
        "the position is still restored, the music is not started"
    );
}

// ---------- supervisor with the fake helper ----------

struct Tokens {
    minted: Arc<AtomicU32>,
    fail: bool,
}

impl Tokens {
    fn ok() -> Self {
        Self {
            minted: Arc::new(AtomicU32::new(0)),
            fail: false,
        }
    }
}

impl TokenSource for Tokens {
    fn mint(&mut self) -> Result<IssuedToken, TokenError> {
        self.minted.fetch_add(1, Ordering::Relaxed);
        if self.fail {
            Err(TokenError)
        } else {
            Ok(IssuedToken {
                token: jwt(),
                expires_in: secs(86_400),
            })
        }
    }
}

fn fake_exe() -> PathBuf {
    let exe = std::env::current_exe().expect("test exe");
    let debug_dir = exe.parent().and_then(Path::parent).expect("target dir");
    let path = debug_dir
        .join("examples")
        .join(format!("fake_helper{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "build the examples first: cargo test builds {} too",
        path.display()
    );
    path
}

struct Sandbox {
    root: PathBuf,
    /// How long a serial command may show no visible effect before the supervisor expires it.
    expiry: Duration,
}

impl Sandbox {
    fn new(mode: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "banana-apple-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("app")).expect("app dir");
        std::fs::create_dir_all(root.join("data")).expect("data dir");
        let sb = Self {
            root,
            expiry: Duration::from_secs(15),
        };
        sb.mode(mode);
        sb
    }

    fn mode(&self, mode: &str) {
        std::fs::write(self.root.join("app").join("mode"), mode).expect("mode");
    }

    fn app(&self) -> PathBuf {
        self.root.join("app")
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.app().join(name)).unwrap_or_default()
    }

    fn runs(&self) -> u32 {
        self.read("runs").trim().parse().unwrap_or(0)
    }

    fn config(&self, policy: Policy) -> SupervisorConfig {
        SupervisorConfig {
            spec: SpawnSpec {
                electron_exe: fake_exe(),
                app_dir: self.app(),
                data_dir: self.root.join("data"),
                files: None,
            },
            policy,
            app_name: "Banana".into(),
            app_build: "0.0.0".into(),
            in_flight_expiry: self.expiry,
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn quick() -> Policy {
    Policy {
        ready_deadline: Duration::from_secs(10),
        configure_deadline: Duration::from_secs(10),
        shutdown_grace: Duration::from_millis(500),
        ..Policy::default()
    }
}

/// Collects notices until `done` says so. Fails the test after 30 s.
fn wait_for(
    handle: &crate::supervisor::Handle,
    mut done: impl FnMut(&Notice) -> bool,
) -> Vec<Notice> {
    let end = Instant::now() + Duration::from_secs(30);
    let mut seen = Vec::new();
    while Instant::now() < end {
        if let Ok(n) = handle.notices().recv_timeout(Duration::from_millis(100)) {
            let stop = done(&n);
            seen.push(n);
            if stop {
                return seen;
            }
        }
    }
    panic!("timed out; saw {seen:?}");
}

fn wait_status(handle: &crate::supervisor::Handle, status: Status) -> Vec<Notice> {
    wait_for(handle, |n| matches!(n, Notice::Status(s) if *s == status))
}

fn eventually_within(limit: Duration, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("condition not reached within {limit:?}");
}

fn eventually(f: impl FnMut() -> bool) {
    eventually_within(Duration::from_secs(15), f);
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn supervised_helper_reaches_ready_and_takes_commands() {
    let sb = Sandbox::new("normal");
    let tokens = Tokens::ok();
    let minted = Arc::clone(&tokens.minted);
    let handle = start_unchecked(sb.config(quick()), tokens).expect("start");
    wait_status(&handle, Status::Ready);
    assert_eq!(
        minted.load(Ordering::Relaxed),
        1,
        "one token per helper run"
    );

    let id = handle
        .send(&Command::ApiRequest {
            path: "/v1/catalog/us/songs/1".into(),
            params: BTreeMap::new(),
        })
        .expect("sent");
    assert!(id < 0x8000_0000);
    let seen = wait_for(
        &handle,
        |n| matches!(n, Notice::Event(r) if matches!(r.event, Event::ApiResult(_))),
    );
    let Some(Notice::Event(reply)) = seen.last() else {
        panic!("reply")
    };
    assert_eq!(reply.reply_to, Some(id), "replies are matched by id");
    handle.send(&Command::Play).expect("sent");
    eventually(|| sb.read("received.log").contains("\nplay\n"));

    assert_eq!(
        handle
            .send(&Command::Configure {
                developer_token: Some(jwt()),
                app_name: "B".into(),
                app_build: "1".into()
            })
            .unwrap_err(),
        CommandError::Reserved
    );
    assert_eq!(
        handle.send(&Command::Volume { level: 3.0 }).unwrap_err(),
        CommandError::Invalid(ProtocolError::InvalidCommand)
    );

    let log = sb.read("received.log");
    assert_eq!(log.matches("configure").count(), 1);
    assert!(!log.contains("aaaaaaaa"), "the token is never logged");
    handle.shutdown();
    assert_eq!(sb.runs(), 1);
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn the_helper_gets_exactly_the_documented_arguments_and_environment() {
    let sb = Sandbox::new("normal");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    let probe: serde_json::Value = serde_json::from_str(&sb.read("probe.json")).expect("probe");
    let args: Vec<&str> = probe["args"]
        .as_array()
        .expect("args")
        .iter()
        .filter_map(|a| a.as_str())
        .collect();
    let mut expected = vec![
        sb.app().to_str().expect("utf8").to_owned(),
        format!("--data-dir={}", sb.root.join("data").display()),
    ];
    // Only a build made with a backup token server says anything about one.
    expected.extend(crate::process::token_server().map(|s| format!("--token-server={s}")));
    assert_eq!(args, expected);
    let env: Vec<String> = probe["env"]
        .as_array()
        .expect("env")
        .iter()
        .filter_map(|a| a.as_str())
        .map(str::to_ascii_lowercase)
        .collect();
    let allowed: Vec<String> = crate::process::ENV_ALLOWLIST
        .iter()
        .map(|a| a.to_ascii_lowercase())
        .collect();
    for name in &env {
        assert!(
            allowed.contains(name),
            "unexpected variable {name} in {env:?}"
        );
    }
    for forbidden in [
        "node_options",
        "appdata",
        "userprofile",
        "homepath",
        "computername",
    ] {
        assert!(!env.iter().any(|e| e == forbidden), "{forbidden} leaked");
    }
    handle.shutdown();
}

#[test]
fn commands_before_ready_are_dropped_not_queued() {
    let sb = Sandbox::new("never-ready");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Starting);
    let id = handle.send(&Command::Play).expect("accepted by the handle");
    let seen = wait_for(&handle, |n| matches!(n, Notice::Dropped { .. }));
    assert!(
        matches!(seen.last(), Some(Notice::Dropped { id: got, reason: DropReason::NotReady }) if *got == id)
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn exit_codes_4_and_5_become_final_statuses() {
    for (mode, reason) in [
        ("exit4", UnavailableReason::BadDataDir),
        ("exit5", UnavailableReason::AnotherInstance),
    ] {
        let sb = Sandbox::new(mode);
        let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
        wait_status(&handle, Status::Unavailable(reason));
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(sb.runs(), 1, "{mode} must not be retried");
        handle.shutdown();
    }
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_helper_that_never_says_ready_is_replaced_then_given_up_on() {
    let sb = Sandbox::new("never-ready");
    // The deadline is far above the time a helper needs to start, so the retry below cannot miss it on a loaded machine.
    let policy = Policy {
        ready_deadline: Duration::from_secs(3),
        max_restarts: 1,
        ..quick()
    };
    let handle = start_unchecked(sb.config(policy), Tokens::ok()).expect("start");
    wait_status(
        &handle,
        Status::Unavailable(UnavailableReason::HelperFailing),
    );
    // Counted by the supervisor, not by the helper: a helper killed early may not have written anything yet.
    assert_eq!(handle.processes_started(), 2);
    // Retry starts over.
    sb.mode("normal");
    handle.retry();
    wait_status(&handle, Status::Ready);
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_crashing_helper_is_restarted_after_backoff_and_configured_again() {
    let sb = Sandbox::new("crash-exit 1");
    let tokens = Tokens::ok();
    let minted = Arc::clone(&tokens.minted);
    let handle = start_unchecked(sb.config(quick()), tokens).expect("start");
    wait_status(&handle, Status::Ready);
    assert_eq!(sb.runs(), 2);
    assert!(
        minted.load(Ordering::Relaxed) >= 2,
        "a new run needs a configure"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_ready_helper_with_nothing_to_do_is_looked_at_a_few_times_a_second() {
    let sb = Sandbox::new("normal");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    std::thread::sleep(Duration::from_millis(500));
    let before = handle.looks.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_secs(2));
    let looks = handle.looks.load(Ordering::Relaxed) - before;
    // Every 50 ms it would be 40.
    assert!(looks <= 12, "{looks} looks in two seconds");
    // A command still goes out at once.
    handle.send(&Command::Play).expect("sent");
    eventually_within(Duration::from_secs(2), || {
        sb.read("received.log").contains("\nplay\n")
    });
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_quiet_helper_that_ends_is_noticed_soon() {
    let sb = Sandbox::new("exit-later-once");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("exits"));
    let ended = Instant::now();
    wait_status(&handle, Status::Recovering);
    assert!(ended.elapsed() < Duration::from_secs(2));
    wait_status(&handle, Status::Ready);
    assert_eq!(sb.runs(), 2);
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn page_crash_is_recovered_with_configure_and_queue_restore() {
    let sb = Sandbox::new("page-crash");
    let tokens = Tokens::ok();
    let handle = start_unchecked(sb.config(quick()), tokens).expect("start");
    wait_status(&handle, Status::Ready);
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("seek 30.5"));
    let log: Vec<String> = sb
        .read("received.log")
        .lines()
        .map(|l| l.split(" tokenlen").next().unwrap_or(l).to_owned())
        .collect();
    assert_eq!(
        log,
        [
            "configure",
            "configure",
            "setQueue a,b start=1",
            "seek 30.5"
        ]
    );
    assert_eq!(sb.runs(), 1, "a page crash does not restart the process");
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn oversize_and_garbage_lines_do_not_stop_the_session() {
    for mode in ["oversize", "garbage"] {
        let sb = Sandbox::new(mode);
        let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
        wait_status(&handle, Status::Ready);
        assert_eq!(sb.runs(), 1, "{mode}");
        handle.shutdown();
    }
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn stderr_of_a_failing_helper_is_kept_locally_and_scrubbed() {
    let sb = Sandbox::new("stderr-crash");
    let policy = Policy {
        max_restarts: 0,
        ..quick()
    };
    let handle = start_unchecked(sb.config(policy), Tokens::ok()).expect("start");
    wait_status(
        &handle,
        Status::Unavailable(UnavailableReason::HelperFailing),
    );
    let lines = handle.diagnostics();
    assert_eq!(
        lines,
        [
            "apple-helper: ended with exit code 1",
            "apple-helper: GPU process exited unexpectedly",
            "apple-helper: bidi ?text? and control ?[0m",
            "apple-helper: [filtered]",
            "apple-helper: [filtered]",
        ]
    );
    let all = lines.join("\n");
    assert!(!all.contains("aaaaaaaa") && !all.contains("zzzzzzzz"));
    handle.shutdown();
}

/// An installed helper: the fake one under the packaged name, with its app folder beside it, and the list packaging would write.
fn installed() -> (Folder, SupervisorConfig) {
    installed_with(&[("app/mode", b"normal")])
}

fn installed_with(app: &[(&str, &[u8])]) -> (Folder, SupervisorConfig) {
    let exe = std::fs::read(fake_exe()).expect("fake helper");
    let mut files: Vec<(&str, &[u8])> = vec![(PROGRAM, &exe)];
    files.extend(app);
    let folder = Folder::new(&files);
    let paths: Vec<&str> = files.iter().map(|(path, _)| *path).collect();
    let list = folder.list(&paths);
    let config = SupervisorConfig {
        spec: SpawnSpec {
            electron_exe: folder.0.join(PROGRAM),
            app_dir: folder.0.join("app"),
            data_dir: folder.0.with_extension("data"),
            files: Some(HelperFiles::parse(&list).expect("list")),
        },
        policy: quick(),
        app_name: "Banana".into(),
        app_build: "0.0.0".into(),
        in_flight_expiry: secs(15),
    };
    (folder, config)
}

#[cfg(windows)]
#[test]
fn an_installed_helper_with_the_right_files_starts_and_cannot_be_changed_while_it_runs() {
    let (folder, config) = installed();
    let handle = start_unchecked(config, Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    let mode = folder.0.join("app/mode");
    assert!(std::fs::write(&mode, "exit4").is_err(), "locked");
    handle.shutdown();
    assert!(std::fs::write(&mode, "exit4").is_ok(), "let go");
}

/// An installed helper that crashes each time it gets ready. The files the fake one leaves in its folder are on the list too:
/// they are locked like the others, so it writes none and a restart finds nothing new.
#[cfg(windows)]
fn installed_crashing() -> (Folder, SupervisorConfig) {
    installed_with(&[
        ("app/mode", b"crash-exit 9"),
        ("app/probe.json", b""),
        ("app/received.log", b""),
        ("app/runs", b""),
    ])
}

#[cfg(windows)]
#[test]
fn an_installed_helper_stays_locked_between_its_runs() {
    let (folder, mut config) = installed_crashing();
    config.policy.max_restarts = 1;
    let handle = start_unchecked(config, Tokens::ok()).expect("start");
    eventually(|| handle.processes_started() == 1);
    let mode = folder.0.join("app/mode");
    eventually(|| {
        assert!(std::fs::write(&mode, "normal").is_err(), "a gap");
        handle.status() == Status::Unavailable(UnavailableReason::HelperFailing)
    });
    assert_eq!(handle.processes_started(), 2, "restarted once");
    handle.shutdown();
    assert!(std::fs::write(&mode, "normal").is_ok(), "let go");
}

#[cfg(windows)]
#[test]
fn a_file_added_or_changed_between_two_starts_stops_the_next_one() {
    let (folder, config) = installed_crashing();
    let handle = start_unchecked(config, Tokens::ok()).expect("start");
    eventually(|| handle.processes_started() == 1);
    // The checked files are locked now, but another one can still come in.
    let planted = folder.0.join("version.dll");
    std::fs::write(&planted, b"x").expect("plant");
    let altered = Status::Unavailable(UnavailableReason::HelperAltered);
    wait_status(&handle, altered);
    // A refused start lets the files go, so that the folder can be repaired. Then they can change too.
    std::fs::remove_file(planted).expect("remove");
    let mode = folder.0.join("app/mode");
    std::fs::write(&mode, "normal").expect("not locked");
    handle.retry();
    wait_status(&handle, altered);
    assert_eq!(handle.processes_started(), 1, "neither time");
    let why = "apple-helper: the installed helper was not started:";
    assert_eq!(
        handle.diagnostics(),
        [
            format!("{why} version.dll does not belong there"),
            format!("{why} app/mode is not the file Banana was built with"),
        ]
    );
    std::fs::write(&mode, "crash-exit 9").expect("repair");
    handle.retry();
    eventually(|| handle.processes_started() == 2);
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn an_altered_helper_is_never_started_and_starts_after_a_repair() {
    let (folder, config) = installed();
    let planted = folder.0.join("version.dll");
    std::fs::write(&planted, b"x").expect("plant");
    let handle = start_unchecked(config, Tokens::ok()).expect("start");
    let altered = Status::Unavailable(UnavailableReason::HelperAltered);
    wait_status(&handle, altered);
    assert_eq!(handle.processes_started(), 0, "not even once");
    assert_eq!(
        handle.diagnostics(),
        ["apple-helper: the installed helper was not started: version.dll does not belong there"]
    );
    std::fs::remove_file(planted).expect("repair");
    handle.retry();
    wait_status(&handle, Status::Ready);
    handle.shutdown();
}

#[test]
fn a_checked_helper_must_have_its_app_in_the_checked_folder() {
    let (folder, mut config) = installed();
    let outside = Folder::new(&[("mode", b"normal")]);
    config.spec.app_dir.clone_from(&outside.0);
    let handle = start_unchecked(config, Tokens::ok()).expect("start");
    wait_status(
        &handle,
        Status::Unavailable(UnavailableReason::HelperAltered),
    );
    assert_eq!(handle.processes_started(), 0);
    handle.shutdown();
    drop(folder);
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_planned_shutdown_leaves_no_diagnostics() {
    let sb = Sandbox::new("normal");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    assert!(handle.diagnostics().is_empty());
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_flood_of_garbage_replaces_the_process() {
    let sb = Sandbox::new("flood-malformed 100");
    let policy = Policy {
        max_restarts: 1,
        ..quick()
    };
    let handle = start_unchecked(sb.config(policy), Tokens::ok()).expect("start");
    wait_status(
        &handle,
        Status::Unavailable(UnavailableReason::HelperFailing),
    );
    assert_eq!(sb.runs(), 2);
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn musickit_unavailable_is_treated_as_a_failing_helper() {
    let sb = Sandbox::new("musickit-unavailable");
    let policy = Policy {
        max_restarts: 1,
        ..quick()
    };
    let handle = start_unchecked(sb.config(policy), Tokens::ok()).expect("start");
    wait_status(
        &handle,
        Status::Unavailable(UnavailableReason::HelperFailing),
    );
    assert_eq!(sb.runs(), 2);
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn cdm_unavailable_waits_for_retry_and_then_recovers() {
    let sb = Sandbox::new("cdm-unavailable");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::CdmUnavailable(None));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        handle.status(),
        Status::CdmUnavailable(None),
        "no automatic retry"
    );
    handle.retry();
    wait_status(&handle, Status::Ready);
    assert!(sb.read("received.log").contains("retryCdm"));
    assert_eq!(sb.runs(), 1);
    handle.shutdown();
}

/// Without a stored token the helper can still find the web player's, so the configure goes out without one.
#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_failed_token_mint_still_configures_the_helper() {
    let sb = Sandbox::new("normal");
    let tokens = Tokens {
        minted: Arc::new(AtomicU32::new(0)),
        fail: true,
    };
    let handle = start_unchecked(sb.config(quick()), tokens).expect("start");
    wait_status(&handle, Status::Ready);
    assert!(sb.read("received.log").contains("configure tokenlen=0"));
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_helper_with_no_token_at_all_is_final() {
    let sb = Sandbox::new("no-token");
    let tokens = Tokens {
        minted: Arc::new(AtomicU32::new(0)),
        fail: true,
    };
    let handle = start_unchecked(sb.config(quick()), tokens).expect("start");
    wait_status(&handle, Status::Unavailable(UnavailableReason::TokenFailed));
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn shutdown_closes_stdin_and_a_stubborn_helper_is_killed() {
    let sb = Sandbox::new("normal");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    let start = Instant::now();
    handle.shutdown();
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "a polite helper exits on stdin close"
    );

    let sb = Sandbox::new("ignore-stdin");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    let start = Instant::now();
    handle.shutdown();
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(450) && took < Duration::from_secs(5),
        "{took:?}"
    );
}

#[cfg(windows)]
#[test]
#[ignore = "requires the pinned ECS distribution and an isolated private desktop"]
fn w1_live_helper_readiness() {
    use crate::process::{HelperProcess, Wire};
    use std::io::{self, Write};
    use std::sync::mpsc;

    // The private desktop launcher supplies a fresh LOCALAPPDATA root.
    assert_eq!(
        std::env::var("BANANA_W1_PRIVATE_DESKTOP").as_deref(),
        Ok("1")
    );
    let worktree = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let app_dir =
        PathBuf::from(std::env::var_os("BANANA_W1_APP_DIR").expect("isolated helper app"));
    let electron_exe = worktree.join("apps/apple-player/node_modules/electron/dist/electron.exe");
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("isolated LOCALAPPDATA"));
    let data_dir = local.join("Banana/apple-player-dev");
    assert!(!data_dir.exists(), "W1 requires an unused profile");

    let (send, receive) = mpsc::sync_channel(64);
    let started = Instant::now();
    let _helper = HelperProcess::spawn_ungated(
        &SpawnSpec {
            electron_exe,
            app_dir,
            data_dir,
            files: None,
        },
        &mut crate::integrity::HeldFiles::default(),
        Arc::new(move |event| {
            let _ = send.try_send(event);
        }),
    )
    .expect("spawn live helper with production environment and arguments");

    let deadline = started + Duration::from_secs(45);
    loop {
        let wire = receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("ready with CDM and MusicKit within 45 seconds");
        match wire {
            Wire::Event(Received {
                event: Event::Ready(ready),
                ..
            }) => {
                writeln!(
                    io::stdout().lock(),
                    "{}",
                    serde_json::json!({
                        "event": "ready",
                        "elapsed_ms": started.elapsed().as_millis(),
                        "cdm": if ready.cdm == Cdm::Ready { "ready" } else { "unavailable" },
                        "musickit": match ready.musickit {
                        MusicKitState::Loaded => "loaded",
                        MusicKitState::Loading => "loading",
                        MusicKitState::Unavailable => "unavailable",
                    },
                        "reason": ready.reason.map(|reason| format!("{reason:?}"))
                    })
                )
                .expect("write W1 readiness evidence");
                if ready.cdm == Cdm::Ready && ready.musickit == MusicKitState::Loaded {
                    break;
                }
            }
            Wire::StdoutClosed => panic!("helper closed stdout before readiness"),
            _ => {}
        }
    }

    // Leave the helper alive while the launcher samples roles and terminates this process.
    std::thread::sleep(Duration::from_secs(30));
}

// ---------- S0: user transport, restore target, in-flight limit, diagnostics of planned restarts ----------

fn target(id: &str, position_s: f64, playing: bool) -> RestoreTarget {
    RestoreTarget {
        id: id.into(),
        position_s,
        playing,
    }
}

fn set_target(m: &mut Machine, at: Duration, t: Option<RestoreTarget>) {
    m.step(at, Input::SetRestoreTarget(t));
}

/// A ready machine whose queue owner says track `b` is playing at 30.5 s. The mirror of helper events says something else, to
/// show it is not consulted.
fn machine_with_target(playing: bool) -> Machine {
    let mut m = ready_machine(secs(86_400));
    set_target(&mut m, secs(9), Some(target("b", 30.5, playing)));
    m.step(secs(10), Input::Event(queue_at(0)));
    m.step(secs(10), Input::Event(track("a")));
    m.step(secs(11), Input::Event(playback(Playback::Paused)));
    m.step(secs(12), Input::Event(time_at(3.0)));
    m
}

#[test]
fn a_user_pause_cancels_the_restore_play_and_keeps_its_position() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    let a = reconfigure(&mut m, secs(15));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
    // The user pauses before the restored track reports: no play, but the track does not start over at 0.
    m.step(secs(16), Input::UserTransport(UserTransport::Pause));
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5"], "the position and no play");
}

#[test]
fn a_user_transport_command_while_recovering_leaves_the_restore_alone() {
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    // The supervisor drops commands while the helper is not ready, so this input only arrives for a command that was accepted.
    m.step(secs(14), Input::UserTransport(UserTransport::Pause));
    reconfigure(&mut m, secs(15));
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"]);
}

#[test]
fn the_restore_target_replaces_the_mirror_of_helper_events() {
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Event(crashed()));
    let a = reconfigure(&mut m, secs(15));
    assert_eq!(sent(&a), ["setQueue b None"], "one item, from the target");
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"]);
    assert!(sent(&m.step(secs(18), Input::Event(track("b")))).is_empty());
}

#[test]
fn a_target_that_is_not_playing_restores_the_position_and_does_not_play() {
    let mut m = machine_with_target(false);
    m.step(secs(13), Input::Event(crashed()));
    let a = reconfigure(&mut m, secs(15));
    assert_eq!(sent(&a), ["setQueue b None"]);
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5"]);
}

#[test]
fn a_target_that_stops_playing_during_recovery_does_not_play() {
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Event(crashed()));
    // The user paused while the helper was coming back, and the owner moved the position on.
    set_target(&mut m, secs(14), Some(target("b", 40.0, false)));
    let a = reconfigure(&mut m, secs(15));
    assert_eq!(sent(&a), ["setQueue b None"]);
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 40"]);
}

#[test]
fn a_process_failure_with_a_target_resumes_after_the_restart() {
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Exited(Some(1)));
    assert!(spawns(&m.step(secs(14), Input::Tick)));
    m.step(secs(14), Input::Spawned);
    m.step(secs(20), Input::Exited(Some(1)));
    assert!(spawns(&m.step(secs(22), Input::Tick)));
    m.step(secs(22), Input::Spawned);
    let a = reconfigure(&mut m, secs(24));
    assert_eq!(sent(&a), ["setQueue b None"]);
    let a = m.step(secs(26), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"]);
}

#[test]
fn a_manual_retry_never_resumes_a_target() {
    // From the failed state.
    let mut m = machine_with_target(true);
    let mut now = secs(13);
    for _ in 0..4 {
        m.step(now, Input::Exited(Some(1)));
        now += secs(10);
        m.step(now, Input::Tick);
        m.step(now, Input::Spawned);
    }
    m.step(now, Input::Exited(Some(1)));
    assert_eq!(
        m.status(),
        Status::Unavailable(UnavailableReason::HelperFailing)
    );
    now += secs(100);
    assert!(spawns(&m.step(now, Input::Retry)));
    m.step(now, Input::Spawned);
    reconfigure(&mut m, now + secs(2));
    let a = m.step(now + secs(4), Input::Event(track("b")));
    assert!(!sent(&a).contains(&"play".to_owned()), "{a:?}");

    // From the Widevine state, ten minutes later.
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Event(crashed()));
    m.step(
        secs(14),
        Input::Event(ready_event(Cdm::Unavailable, MusicKitState::Loaded)),
    );
    m.step(secs(614), Input::Retry);
    reconfigure(&mut m, secs(616));
    let a = m.step(secs(618), Input::Event(track("b")));
    assert!(!sent(&a).contains(&"play".to_owned()), "{a:?}");
}

#[test]
fn a_target_resume_intent_expires_with_age() {
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Exited(Some(1)));
    let mut now = secs(14);
    for _ in 0..2 {
        assert!(spawns(&m.step(now, Input::Tick)));
        m.step(now, Input::Spawned);
        now += secs(45);
        assert!(kills(&m.step(now, Input::Tick)));
        now += Policy::backoff(m.restarts());
    }
    assert!(spawns(&m.step(now, Input::Tick)));
    m.step(now, Input::Spawned);
    let a = reconfigure(&mut m, now + secs(40));
    assert_eq!(sent(&a), ["setQueue b None"]);
    let a = m.step(now + secs(43), Input::Event(track("b")));
    assert_eq!(
        sent(&a),
        ["seek 30.5"],
        "the position is restored, the music is not started"
    );
}

#[test]
fn a_second_failure_inside_the_restore_window_keeps_the_target_intent() {
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Event(crashed()));
    reconfigure(&mut m, secs(15));
    m.step(secs(18), Input::Event(crashed()));
    m.step(secs(19), Input::Event(playback(Playback::Idle)));
    m.step(secs(19), Input::Event(time_at(0.0)));
    let a = reconfigure(&mut m, secs(21));
    assert_eq!(sent(&a), ["setQueue b None"]);
    let a = m.step(secs(23), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"]);
}

#[test]
fn only_the_target_track_gets_the_restore() {
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Event(crashed()));
    reconfigure(&mut m, secs(15));
    let a = m.step(secs(20), Input::Event(track("x")));
    assert!(sent(&a).is_empty(), "{a:?}");
    let a = m.step(secs(21), Input::Event(track("b")));
    assert!(
        sent(&a).is_empty(),
        "the restore is gone, not postponed: {a:?}"
    );
}

#[test]
fn a_user_pause_cancels_the_target_restore_play_and_keeps_its_position() {
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Event(crashed()));
    reconfigure(&mut m, secs(15));
    m.step(secs(16), Input::UserTransport(UserTransport::Pause));
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5"]);
}

/// S-1, PROBE4: a pause in the restore window, then the fresh page reports 0 and crashes again. The position survives.
#[test]
fn a_pause_in_the_restore_window_then_a_second_crash_keeps_the_position() {
    let mut m = machine_playing_target();
    m.step(secs(20), Input::Event(crashed()));
    assert_eq!(sent(&reconfigure(&mut m, secs(22))), ["setQueue b None"]);
    m.step(secs(23), Input::UserTransport(UserTransport::Pause));
    m.step(secs(23), Input::Event(time_at(0.0)));
    assert_eq!(crash_and_restore(&mut m, secs(24)), ["seek 30.5"]);
}

/// TPROBE7: the user drags the slider in the second after a restart. Their seek replaces the restore's seek, and the music that
/// was playing keeps playing at the new position.
#[test]
fn a_user_seek_inside_the_restore_window_cancels_only_the_restore_seek() {
    // The mirror path.
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    assert_eq!(
        sent(&reconfigure(&mut m, secs(15))),
        ["setQueue a,b Some(1)"]
    );
    m.step(secs(16), Input::UserTransport(UserTransport::Seek(50.0)));
    let a = m.step(secs(17), Input::Event(track("b")));
    assert_eq!(sent(&a), ["play"], "no stale seek, and the music plays on");

    // The target path, playing and paused.
    for (playing, expected) in [(true, vec!["play"]), (false, vec![])] {
        let mut m = machine_with_target(playing);
        m.step(secs(13), Input::Event(crashed()));
        assert_eq!(sent(&reconfigure(&mut m, secs(15))), ["setQueue b None"]);
        m.step(secs(16), Input::UserTransport(UserTransport::Seek(50.0)));
        let a = m.step(secs(17), Input::Event(track("b")));
        assert_eq!(sent(&a), expected, "playing={playing}");
    }
}

#[test]
fn a_seek_then_a_pause_inside_the_restore_window_gives_nothing() {
    let mut m = machine_with_target(true);
    m.step(secs(13), Input::Event(crashed()));
    reconfigure(&mut m, secs(15));
    m.step(secs(16), Input::UserTransport(UserTransport::Seek(50.0)));
    m.step(secs(16), Input::UserTransport(UserTransport::Pause));
    let a = m.step(secs(17), Input::Event(track("b")));
    assert!(sent(&a).is_empty(), "{a:?}");
}

/// S-1, PROBE6: the user's own play inside the restore window starts the music; the restore still brings the position back.
/// A queue change replaces the item, so nothing of the restore is left.
#[test]
fn a_play_inside_the_restore_window_keeps_the_seek_and_a_queue_change_cancels_all() {
    for (playing, kind, expected) in [
        (true, UserTransport::Play, vec!["seek 30.5"]),
        (false, UserTransport::Play, vec!["seek 30.5"]),
        (true, UserTransport::Queue, vec![]),
    ] {
        let mut m = machine_with_target(playing);
        m.step(secs(13), Input::Event(crashed()));
        reconfigure(&mut m, secs(15));
        m.step(secs(16), Input::UserTransport(kind));
        let a = m.step(secs(17), Input::Event(track("b")));
        assert_eq!(sent(&a), expected, "playing={playing} {kind:?}");
    }
}

// ---------- W14: the restore target stays current ----------

/// A ready machine whose queue owner says track `b` is playing at 30.5 s, and whose helper is playing `b`.
fn machine_playing_target() -> Machine {
    let mut m = ready_machine(secs(86_400));
    set_target(&mut m, secs(9), Some(target("b", 30.5, true)));
    m.step(secs(10), Input::Event(track("b")));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m
}

/// Crashes the page at `at`, brings it back and returns what the restored track `b` gets.
fn crash_and_restore(m: &mut Machine, at: Duration) -> Vec<String> {
    m.step(at, Input::Event(crashed()));
    assert_eq!(sent(&reconfigure(m, at + secs(2))), ["setQueue b None"]);
    sent(&m.step(at + secs(4), Input::Event(track("b"))))
}

/// TPROBE8: the helper played on to 100 s and nobody refreshed the target.
#[test]
fn the_target_position_follows_the_helpers_time_reports_for_its_track() {
    let mut m = machine_playing_target();
    m.step(secs(40), Input::Event(time_at(100.0)));
    assert_eq!(crash_and_restore(&mut m, secs(41)), ["seek 100", "play"]);
}

#[test]
fn time_reports_for_another_track_or_while_recovering_leave_the_target_alone() {
    // The helper moved on to another track; the owner has not set a new target yet.
    let mut m = machine_playing_target();
    m.step(secs(20), Input::Event(track("x")));
    m.step(secs(40), Input::Event(time_at(100.0)));
    assert_eq!(crash_and_restore(&mut m, secs(41)), ["seek 30.5", "play"]);
    // A fresh page reports zero while it starts.
    let mut m = machine_playing_target();
    m.step(secs(40), Input::Event(crashed()));
    m.step(secs(40), Input::Event(track("b")));
    m.step(secs(40), Input::Event(time_at(0.0)));
    assert_eq!(sent(&reconfigure(&mut m, secs(42))), ["setQueue b None"]);
    // The restore is still waiting for its track: reports before it are the fresh page's.
    m.step(secs(43), Input::Event(time_at(0.0)));
    assert_eq!(
        sent(&m.step(secs(44), Input::Event(track("b")))),
        ["seek 30.5", "play"]
    );
}

#[test]
fn reports_from_before_a_restore_seek_lands_do_not_move_the_target() {
    let mut m = machine_playing_target();
    m.step(secs(40), Input::Event(time_at(100.0)));
    assert_eq!(crash_and_restore(&mut m, secs(41)), ["seek 100", "play"]);
    // The fresh page still says 0 until the seek lands; a second crash then must not restore at 0.
    m.step(secs(46), Input::Event(time_at(0.0)));
    assert_eq!(crash_and_restore(&mut m, secs(47)), ["seek 100", "play"]);
    // Once a report shows the seek landed, reports are followed again.
    m.step(secs(52), Input::Event(time_at(100.5)));
    m.step(secs(60), Input::Event(time_at(120.0)));
    assert_eq!(crash_and_restore(&mut m, secs(61)), ["seek 120", "play"]);
}

#[test]
fn a_user_seek_moves_the_target_and_older_reports_do_not_move_it_back() {
    let mut m = machine_playing_target();
    m.step(secs(40), Input::UserTransport(UserTransport::Seek(70.0)));
    m.step(secs(41), Input::Event(time_at(31.0)));
    assert_eq!(crash_and_restore(&mut m, secs(42)), ["seek 70", "play"]);
    // A seek that never shows up in the reports stops holding them after a while.
    let mut m = machine_playing_target();
    m.step(secs(40), Input::UserTransport(UserTransport::Seek(70.0)));
    m.step(secs(51), Input::Event(time_at(31.0)));
    assert_eq!(crash_and_restore(&mut m, secs(52)), ["seek 31", "play"]);
}

#[test]
fn user_play_and_pause_keep_the_target_playing_state_current() {
    let mut m = machine_playing_target();
    m.step(secs(20), Input::UserTransport(UserTransport::Pause));
    assert_eq!(crash_and_restore(&mut m, secs(21)), ["seek 30.5"]);
    m.step(secs(30), Input::UserTransport(UserTransport::Play));
    m.step(secs(31), Input::Event(playback(Playback::Playing)));
    assert_eq!(crash_and_restore(&mut m, secs(32)), ["seek 30.5", "play"]);
}

/// TPROBE9: the user pauses while the helper is recovering; the command is dropped as NotReady.
#[test]
fn a_pause_dropped_while_recovering_stops_the_restore_from_playing() {
    // The target path.
    let mut m = machine_playing_target();
    m.step(secs(20), Input::Event(crashed()));
    m.step(secs(21), Input::UserTransportDropped(UserTransport::Pause));
    assert_eq!(sent(&reconfigure(&mut m, secs(22))), ["setQueue b None"]);
    assert_eq!(
        sent(&m.step(secs(24), Input::Event(track("b")))),
        ["seek 30.5"]
    );
    // The mirror path.
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    m.step(secs(14), Input::UserTransportDropped(UserTransport::Pause));
    assert_eq!(
        sent(&reconfigure(&mut m, secs(15))),
        ["setQueue a,b Some(1)"]
    );
    assert_eq!(
        sent(&m.step(secs(17), Input::Event(track("b")))),
        ["seek 30.5"]
    );
}

#[test]
fn a_seek_dropped_while_recovering_is_the_position_the_restore_goes_to() {
    let mut m = machine_playing_target();
    m.step(secs(20), Input::Event(crashed()));
    m.step(
        secs(21),
        Input::UserTransportDropped(UserTransport::Seek(80.0)),
    );
    reconfigure(&mut m, secs(22));
    assert_eq!(
        sent(&m.step(secs(24), Input::Event(track("b")))),
        ["seek 80", "play"]
    );
    // Also over a position carried from a restore that a second crash interrupted.
    let mut m = machine_playing_target();
    m.step(secs(20), Input::Event(crashed()));
    reconfigure(&mut m, secs(22));
    m.step(secs(23), Input::Event(crashed()));
    m.step(
        secs(24),
        Input::UserTransportDropped(UserTransport::Seek(80.0)),
    );
    reconfigure(&mut m, secs(25));
    assert_eq!(
        sent(&m.step(secs(27), Input::Event(track("b")))),
        ["seek 80", "play"]
    );
    // The mirror path.
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    m.step(
        secs(14),
        Input::UserTransportDropped(UserTransport::Seek(80.0)),
    );
    reconfigure(&mut m, secs(15));
    assert_eq!(
        sent(&m.step(secs(17), Input::Event(track("b")))),
        ["seek 80", "play"]
    );
}

#[test]
fn a_play_dropped_while_recovering_does_not_start_music_that_was_paused() {
    let mut m = machine_with_target(false);
    m.step(secs(13), Input::Event(crashed()));
    m.step(secs(14), Input::UserTransportDropped(UserTransport::Play));
    reconfigure(&mut m, secs(15));
    assert_eq!(
        sent(&m.step(secs(17), Input::Event(track("b")))),
        ["seek 30.5"]
    );
}

/// N-1, PROBE3: the user presses pause, then play, while the helper recovers. Both are dropped; the music that was playing
/// when the helper was lost comes back.
#[test]
fn a_dropped_pause_then_a_dropped_play_brings_the_resume_back() {
    // The target path.
    let mut m = machine_playing_target();
    m.step(secs(20), Input::Event(crashed()));
    m.step(secs(21), Input::UserTransportDropped(UserTransport::Pause));
    m.step(secs(21), Input::UserTransportDropped(UserTransport::Play));
    assert_eq!(sent(&reconfigure(&mut m, secs(22))), ["setQueue b None"]);
    assert_eq!(
        sent(&m.step(secs(24), Input::Event(track("b")))),
        ["seek 30.5", "play"]
    );
    // The mirror path.
    let mut m = ready_machine(secs(86_400));
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    m.step(secs(14), Input::UserTransportDropped(UserTransport::Pause));
    m.step(secs(14), Input::UserTransportDropped(UserTransport::Play));
    reconfigure(&mut m, secs(15));
    assert_eq!(
        sent(&m.step(secs(17), Input::Event(track("b")))),
        ["seek 30.5", "play"]
    );
    // Inside the restore window, when both writes fail while the helper is ready.
    let mut m = machine_playing_target();
    m.step(secs(20), Input::Event(crashed()));
    reconfigure(&mut m, secs(22));
    m.step(secs(23), Input::UserTransportDropped(UserTransport::Pause));
    m.step(secs(23), Input::UserTransportDropped(UserTransport::Play));
    assert_eq!(
        sent(&m.step(secs(24), Input::Event(track("b")))),
        ["seek 30.5", "play"]
    );
}

#[test]
fn a_dropped_play_brings_back_only_what_a_dropped_pause_took() {
    // A delivered command in between is the user's latest word: the play that was put aside is gone.
    let mut m = machine_playing_target();
    m.step(secs(20), Input::Event(crashed()));
    reconfigure(&mut m, secs(22));
    m.step(secs(23), Input::UserTransportDropped(UserTransport::Pause));
    m.step(secs(23), Input::UserTransport(UserTransport::Seek(40.0)));
    m.step(secs(23), Input::UserTransportDropped(UserTransport::Play));
    assert!(sent(&m.step(secs(24), Input::Event(track("b")))).is_empty());
    // A manual retry starts clean, also for a play put aside by a dropped pause.
    let mut m = machine_playing_target();
    let mut now = secs(20);
    m.step(now, Input::Event(crashed()));
    m.step(now, Input::UserTransportDropped(UserTransport::Pause));
    m.step(now, Input::Exited(Some(1)));
    for _ in 0..4 {
        now += secs(10);
        m.step(now, Input::Tick);
        m.step(now, Input::Spawned);
        m.step(now, Input::Exited(Some(1)));
    }
    assert_eq!(
        m.status(),
        Status::Unavailable(UnavailableReason::HelperFailing)
    );
    assert!(spawns(&m.step(now, Input::Retry)));
    m.step(now, Input::UserTransportDropped(UserTransport::Play));
    m.step(now, Input::Spawned);
    reconfigure(&mut m, now + secs(2));
    let a = m.step(now + secs(4), Input::Event(track("b")));
    assert!(!sent(&a).contains(&"play".to_owned()), "{a:?}");
}

/// N-2, PROBE5: the owner sets the same track again at the user's new position while the seek is landing.
#[test]
fn setting_the_same_target_at_the_seek_position_keeps_older_reports_out() {
    let mut m = machine_playing_target();
    m.step(secs(40), Input::UserTransport(UserTransport::Seek(70.0)));
    set_target(&mut m, secs(40), Some(target("b", 70.0, true)));
    m.step(secs(41), Input::Event(time_at(31.0)));
    assert_eq!(crash_and_restore(&mut m, secs(42)), ["seek 70", "play"]);
    // A target somewhere else, or for another track, is a new start: reports are followed at once.
    for t in [target("b", 90.0, true), target("c", 70.0, true)] {
        let mut m = machine_playing_target();
        m.step(secs(40), Input::UserTransport(UserTransport::Seek(70.0)));
        let id = t.id.clone();
        set_target(&mut m, secs(40), Some(t));
        m.step(secs(41), Input::Event(track(&id)));
        m.step(secs(41), Input::Event(time_at(31.0)));
        m.step(secs(42), Input::Event(crashed()));
        reconfigure(&mut m, secs(44));
        let a = m.step(secs(46), Input::Event(track(&id)));
        assert_eq!(sent(&a), ["seek 31", "play"], "{id}");
    }
}

/// N-3, PROBE12: a seek that reached the helper and then could not be written again is not carried over the reports that
/// follow it.
#[test]
fn a_seek_that_fails_to_write_while_ready_is_not_carried() {
    let mut m = machine_playing_target();
    m.step(secs(20), Input::UserTransport(UserTransport::Seek(80.0)));
    m.step(
        secs(20),
        Input::UserTransportDropped(UserTransport::Seek(80.0)),
    );
    m.step(secs(22), Input::Event(time_at(80.5)));
    m.step(secs(40), Input::Event(time_at(200.0)));
    assert_eq!(crash_and_restore(&mut m, secs(41)), ["seek 200", "play"]);
}

/// PROBE7: a planned restart for a new token, and the user pauses while it closes the helper.
#[test]
fn a_pause_dropped_during_a_planned_restart_stops_the_restore_from_playing() {
    let ttl = secs(4 * 3600);
    let hard = secs(2) + ttl - secs(120);
    let mut m = ready_machine(ttl);
    set_target(&mut m, secs(5), Some(target("b", 61.0, true)));
    assert!(closes(&m.step(hard, Input::Tick)));
    assert!(m.is_planned_restart());
    m.step(hard, Input::UserTransportDropped(UserTransport::Pause));
    m.step(hard + secs(1), Input::Exited(Some(0)));
    m.step(hard + secs(1), Input::Spawned);
    assert_eq!(
        sent(&reconfigure(&mut m, hard + secs(3))),
        ["setQueue b None"]
    );
    let a = m.step(hard + secs(5), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 61"]);
}

/// PROBE8: the restore window ran out before the restored track reported, and the fresh page then said 0. A second loss still
/// goes back to the restore's position.
#[test]
fn a_lapsed_restore_window_still_carries_its_position_into_the_next_loss() {
    let mut m = machine_playing_target();
    m.step(secs(40), Input::Event(time_at(100.0)));
    m.step(secs(41), Input::Event(crashed()));
    assert_eq!(sent(&reconfigure(&mut m, secs(43))), ["setQueue b None"]);
    m.step(secs(80), Input::Event(time_at(0.0)));
    assert_eq!(crash_and_restore(&mut m, secs(81)), ["seek 100", "play"]);
}

#[test]
fn user_transport_kinds_come_from_the_command() {
    assert_eq!(UserTransport::of(&Command::Play), Some(UserTransport::Play));
    assert_eq!(
        UserTransport::of(&Command::Pause),
        Some(UserTransport::Pause)
    );
    assert_eq!(
        UserTransport::of(&Command::Seek { seconds: 12.5 }),
        Some(UserTransport::Seek(12.5))
    );
    for queue in [
        Command::Next,
        Command::Previous,
        Command::SetQueue {
            ids: vec!["a".into()],
            start_index: None,
        },
    ] {
        assert_eq!(
            UserTransport::of(&queue),
            Some(UserTransport::Queue),
            "{queue:?}"
        );
    }
    assert_eq!(UserTransport::of(&Command::Volume { level: 0.5 }), None);
    assert_eq!(UserTransport::of(&Command::GetState), None);
}

#[test]
fn the_hard_margin_restart_resumes_from_the_target() {
    let ttl = secs(4 * 3600);
    let hard = secs(2) + ttl - secs(120);
    let mut m = ready_machine(ttl);
    set_target(&mut m, secs(5), Some(target("b", 61.0, true)));
    assert!(closes(&m.step(hard, Input::Tick)));
    m.step(hard + secs(1), Input::Exited(Some(0)));
    m.step(hard + secs(1), Input::Spawned);
    let a = reconfigure(&mut m, hard + secs(3));
    assert_eq!(sent(&a), ["setQueue b None"]);
    let a = m.step(hard + secs(5), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 61", "play"]);
}

#[test]
fn clearing_the_target_goes_back_to_the_mirror_and_the_first_run_restores_nothing() {
    let mut m = Machine::new(Policy::default());
    set_target(&mut m, T0, Some(target("b", 30.5, true)));
    m.step(T0, Input::Start);
    m.step(T0, Input::Spawned);
    assert!(configures(&m.step(secs(2), Input::Event(good_ready()))));
    m.step(
        secs(2),
        Input::TokenIssued {
            expires_in: secs(86_400),
        },
    );
    let a = m.step(secs(3), Input::Event(configured()));
    assert!(
        sent(&a).is_empty(),
        "the first start has nothing to restore"
    );

    set_target(&mut m, secs(4), None);
    m.step(secs(10), Input::Event(queue_ab()));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    m.step(secs(12), Input::Event(time_at(30.5)));
    m.step(secs(13), Input::Event(crashed()));
    let a = reconfigure(&mut m, secs(15));
    assert_eq!(sent(&a), ["setQueue a,b Some(1)"]);
}

#[test]
fn restore_targets_are_validated() {
    for bad in [
        target("", 1.0, true),
        target("has space", 1.0, true),
        target(&"x".repeat(65), 1.0, true),
        target("a", -1.0, true),
        target("a", f64::NAN, true),
        target("a", 86_401.0, true),
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
    assert!(target("a.b_c-1", 0.0, false).validate().is_ok());
    assert!(target("a", 86_400.0, true).validate().is_ok());
}

fn handle_log(sb: &Sandbox) -> Vec<String> {
    sb.read("received.log")
        .lines()
        .map(|l| l.split(" tokenlen").next().unwrap_or(l).to_owned())
        .collect()
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_pause_inside_the_restore_window_keeps_the_position_and_does_not_play() {
    let sb = Sandbox::new("page-crash-playing-slow");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    // The queue is restored; the helper reports the restored track about a second later. The user pauses before that.
    handle.send(&Command::Pause).expect("sent");
    eventually(|| sb.read("received.log").contains("\nseek "));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "configure",
            "setQueue a,b start=1",
            "pause",
            "seek 30.5"
        ]
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn without_a_user_command_the_same_restore_seeks_and_plays() {
    let sb = Sandbox::new("page-crash-playing-slow");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("\nplay\n"));
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "configure",
            "setQueue a,b start=1",
            "seek 30.5",
            "play"
        ]
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_seek_inside_the_restore_window_keeps_the_music_playing_at_the_new_position() {
    let sb = Sandbox::new("page-crash-playing-slow");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    // The queue is restored; before the restored track reports, the user drags the slider.
    handle.send(&Command::Seek { seconds: 50.0 }).expect("sent");
    eventually(|| sb.read("received.log").contains("\nplay\n"));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "configure",
            "setQueue a,b start=1",
            "seek 50.0",
            "play"
        ]
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_pause_dropped_before_ready_still_stops_the_next_restore_from_playing() {
    let sb = Sandbox::new("crash-on-seek");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    handle
        .set_restore_target(Some(target("z", 12.0, true)))
        .expect("target");
    // The helper is still starting: the pause is dropped, but the target remembers it.
    let pause = handle
        .send(&Command::Pause)
        .expect("accepted by the handle");
    let seen = wait_for(&handle, |n| matches!(n, Notice::Dropped { .. }));
    assert!(
        matches!(seen.last(), Some(Notice::Dropped { id, reason: DropReason::NotReady }) if *id == pause),
        "{seen:?}"
    );
    if !seen
        .iter()
        .any(|n| matches!(n, Notice::Status(Status::Ready)))
    {
        wait_status(&handle, Status::Ready);
    }
    // The page crashes on this seek; the restore goes to the seek's position and does not play.
    handle.send(&Command::Seek { seconds: 5.0 }).expect("sent");
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("setQueue z"));
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "seek 5.0",
            "configure",
            "setQueue z start=null",
            "seek 5.0"
        ]
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_restart_restores_from_the_target_set_on_the_handle() {
    // The target says 12 s; the user's seek to 5 s moves it there before the page crashes on that seek.
    for (playing, expected) in [
        (
            true,
            vec![
                "configure",
                "seek 5.0",
                "configure",
                "setQueue z start=null",
                "seek 5.0",
                "play",
            ],
        ),
        (
            false,
            vec![
                "configure",
                "seek 5.0",
                "configure",
                "setQueue z start=null",
                "seek 5.0",
            ],
        ),
    ] {
        let sb = Sandbox::new("crash-on-seek");
        let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
        wait_status(&handle, Status::Ready);
        handle
            .set_restore_target(Some(target("z", 12.0, playing)))
            .expect("target");
        // The helper's page crashes on this seek; the restore then comes from the target, not from anything it reported.
        handle.send(&Command::Seek { seconds: 5.0 }).expect("sent");
        wait_status(&handle, Status::Recovering);
        wait_status(&handle, Status::Ready);
        eventually(|| sb.read("received.log").contains("setQueue z"));
        std::thread::sleep(Duration::from_millis(700));
        assert_eq!(handle_log(&sb), expected, "playing={playing}");
        handle.shutdown();
    }
}

#[test]
fn an_invalid_restore_target_is_refused_on_the_handle() {
    let sb = Sandbox::new("normal");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    assert_eq!(
        handle
            .set_restore_target(Some(target("bad id", 1.0, true)))
            .unwrap_err(),
        CommandError::Invalid(ProtocolError::InvalidCommand)
    );
    assert!(handle.set_restore_target(None).is_ok());
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn the_ninth_transport_command_in_flight_is_dropped_as_busy() {
    let sb = Sandbox::new("normal");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    // The fake helper accepts these without reporting any effect, so they stay in flight.
    for _ in 0..8 {
        handle.send(&Command::Play).expect("sent");
    }
    let ninth = handle.send(&Command::Play).expect("accepted by the handle");
    let seen = wait_for(&handle, |n| matches!(n, Notice::Dropped { .. }));
    assert!(
        matches!(seen.last(), Some(Notice::Dropped { id, reason: DropReason::Busy }) if *id == ninth),
        "{seen:?}"
    );
    let plays = || handle_log(&sb).iter().filter(|l| *l == "play").count();
    eventually(|| plays() >= 8);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(plays(), 8, "the ninth was never sent");
    // Commands that are not serial transport are not limited.
    handle
        .send(&Command::ApiRequest {
            path: "/v1/catalog/us/songs/1".into(),
            params: BTreeMap::new(),
        })
        .expect("sent");
    wait_for(
        &handle,
        |n| matches!(n, Notice::Event(r) if matches!(r.event, Event::ApiResult(_))),
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn commands_from_two_threads_share_one_in_flight_count() {
    let sb = Sandbox::new("normal");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    let senders: Vec<_> = (0..2)
        .map(|_| {
            let commander = handle.sender();
            std::thread::spawn(move || {
                for _ in 0..4 {
                    commander.send(&Command::Play).expect("sent");
                }
            })
        })
        .collect();
    for sender in senders {
        sender.join().expect("sender thread");
    }
    let plays = || handle_log(&sb).iter().filter(|l| *l == "play").count();
    eventually(|| plays() >= 8);
    // Eight from two threads fill the one limit: the ninth, from a third sender, is held back.
    let ninth = handle
        .sender()
        .send(&Command::Play)
        .expect("accepted by the sender");
    let seen = wait_for(&handle, |n| matches!(n, Notice::Dropped { .. }));
    assert!(
        matches!(seen.last(), Some(Notice::Dropped { id, reason: DropReason::Busy }) if *id == ninth),
        "{seen:?}"
    );
    // Ids stay unique across senders.
    let a = handle.sender().send(&Command::GetState).expect("sent");
    let b = handle.send(&Command::GetState).expect("sent");
    assert_ne!(a, b);
    let late = handle.sender();
    handle.shutdown();
    assert_eq!(
        late.send(&Command::Play).unwrap_err(),
        CommandError::Stopped
    );
    assert_eq!(late.status(), Status::Stopped);
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn pause_is_never_held_back_by_the_in_flight_limit() {
    let sb = Sandbox::new("normal");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    // Eight commands with no visible effect fill the host's limit.
    for _ in 0..8 {
        handle.send(&Command::Play).expect("sent");
    }
    let plays = || handle_log(&sb).iter().filter(|l| *l == "play").count();
    eventually(|| plays() >= 8);
    // Stopping the audio must not wait for them: both pauses are written, the play after them is still held back.
    let first = handle.send(&Command::Pause).expect("sent");
    let second = handle.send(&Command::Pause).expect("sent");
    let play = handle.send(&Command::Play).expect("accepted by the handle");
    let seen = wait_for(&handle, |n| matches!(n, Notice::Dropped { .. }));
    assert!(
        matches!(seen.last(), Some(Notice::Dropped { id, reason: DropReason::Busy }) if *id == play),
        "{seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|n| matches!(n, Notice::Dropped { id, .. } if *id == first || *id == second)),
        "{seen:?}"
    );
    let pauses = || handle_log(&sb).iter().filter(|l| *l == "pause").count();
    eventually(|| pauses() == 2);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(plays(), 8, "the play after the pauses was not sent");
    handle.shutdown();
}

/// The helper stops reading its stdin, so the host's write queue fills and a pause cannot be written. The restore after the
/// helper fails still knows the user paused.
#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_pause_that_cannot_be_written_stops_the_next_restore_from_playing() {
    let sb = Sandbox::new("stall-once");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    handle
        .set_restore_target(Some(target("z", 12.0, true)))
        .expect("target");
    // Fill the write queue with commands that are not transport, so the in-flight limit plays no part.
    // Small batches with a pause between them, so the drop notices never outrun the notice queue.
    let mut full = false;
    for _ in 0..2_000 {
        for _ in 0..16 {
            handle.send(&Command::GetState).expect("sent");
        }
        std::thread::sleep(Duration::from_millis(5));
        while let Ok(n) = handle.notices().try_recv() {
            if matches!(
                n,
                Notice::Dropped {
                    reason: DropReason::Unwritable,
                    ..
                }
            ) {
                full = true;
            }
        }
        if full {
            break;
        }
    }
    assert!(full, "the write queue never filled");
    while handle
        .notices()
        .recv_timeout(Duration::from_millis(100))
        .is_ok()
    {}
    // The writer thread can still take a line now and then, so a pause may slip into the queue; the next one is refused.
    let mut seen = Vec::new();
    let mut refused = false;
    for _ in 0..10 {
        let pause = handle
            .send(&Command::Pause)
            .expect("accepted by the handle");
        let end = Instant::now() + Duration::from_millis(100);
        while !refused && Instant::now() < end {
            if let Ok(n) = handle.notices().recv_timeout(Duration::from_millis(20)) {
                refused = matches!(n, Notice::Dropped { id, reason: DropReason::Unwritable } if id == pause);
                seen.push(n);
            }
        }
        if refused {
            break;
        }
    }
    assert!(refused, "no pause was refused as unwritable: {seen:?}");
    eventually(|| sb.read("received.log").contains("seek 12.0"));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "configure",
            "setQueue z start=null",
            "seek 12.0"
        ]
    );
    handle.shutdown();
}

/// Sol (S4 finding 1): a seek then a pause before the page crashes restores the seek position, paused.
#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_seek_then_a_pause_before_a_crash_restores_the_seek_position_paused() {
    let sb = Sandbox::new("crash-on-get-state");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    handle
        .set_restore_target(Some(target("z", 12.0, true)))
        .expect("target");
    handle.send(&Command::Seek { seconds: 42.0 }).expect("sent");
    handle.send(&Command::Pause).expect("sent");
    eventually(|| handle_log(&sb).iter().any(|l| l == "pause"));
    handle.send(&Command::GetState).expect("sent");
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("setQueue z"));
    std::thread::sleep(Duration::from_millis(500));
    let log = handle_log(&sb);
    assert_eq!(
        log[log
            .iter()
            .position(|l| l.starts_with("setQueue"))
            .expect("restore")..],
        ["setQueue z start=null", "seek 42.0"],
        "{log:?}"
    );
    handle.shutdown();
}

/// A command the host refuses as busy changes nothing for the next restore: the music is as it was.
#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_busy_drop_leaves_the_restore_target_untouched() {
    let sb = Sandbox::new("crash-on-get-state");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    handle
        .set_restore_target(Some(target("z", 12.0, false)))
        .expect("target");
    // Eight serial commands with no visible effect fill the limit, without touching the target.
    for _ in 0..8 {
        handle.send(&Command::Volume { level: 0.5 }).expect("sent");
    }
    eventually(|| handle_log(&sb).iter().filter(|l| *l == "volume").count() >= 8);
    let seek = handle
        .send(&Command::Seek { seconds: 40.0 })
        .expect("accepted by the handle");
    let play = handle.send(&Command::Play).expect("accepted by the handle");
    let mut busy = Vec::new();
    wait_for(&handle, |n| {
        if let Notice::Dropped {
            id,
            reason: DropReason::Busy,
        } = n
        {
            busy.push(*id);
        }
        busy.len() == 2
    });
    assert_eq!(busy, [seek, play]);
    // The page crashes; the restore goes to the target as it was: 12 s, paused.
    handle.send(&Command::GetState).expect("sent");
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("seek 12.0"));
    std::thread::sleep(Duration::from_millis(500));
    let log = handle_log(&sb);
    assert_eq!(
        log[log.len() - 2..],
        ["setQueue z start=null", "seek 12.0"],
        "{log:?}"
    );
    assert!(
        !log.iter().any(|l| l == "play" || l == "seek 40.0"),
        "{log:?}"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_helper_busy_answer_becomes_a_dropped_command_and_is_not_retried() {
    let sb = Sandbox::new("busy-on-pause");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    let id = handle.send(&Command::Pause).expect("sent");
    let seen = wait_for(&handle, |n| matches!(n, Notice::Dropped { .. }));
    assert!(
        matches!(seen.last(), Some(Notice::Dropped { id: got, reason: DropReason::Busy }) if *got == id),
        "{seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|n| matches!(n, Notice::Event(r) if matches!(r.event, Event::Error(_)))),
        "the answer is reported once, as the dropped command"
    );
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        handle_log(&sb).iter().filter(|l| *l == "pause").count(),
        1,
        "never retried"
    );
    assert_eq!(handle.status(), Status::Ready, "busy is not a failure");
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn saved_volume_and_mute_are_sent_before_the_first_play() {
    for (name, level, expected) in [("unmuted", 0.25, "volume 0.25"), ("muted", 0.0, "volume 0")] {
        let sb = Sandbox::new("volume-state");
        let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
        // The saved level arrives before the helper is ready, so the command is dropped but the level is kept.
        let dropped = handle
            .send(&Command::Volume { level })
            .expect("accepted by the handle");
        let seen = wait_for(
            &handle,
            |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
        );
        assert!(seen.iter().any(
            |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped)
        ));
        wait_status(&handle, Status::Ready);
        handle.send(&Command::Play).expect("sent");
        eventually(|| handle_log(&sb).iter().any(|l| l == "play"));
        assert_eq!(
            handle_log(&sb),
            ["configure", expected, "play"],
            "{name}: the saved level is applied before the first play"
        );
        handle.shutdown();
    }
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn volume_edits_apply_in_order_and_unmuting_restores_the_previous_level() {
    let sb = Sandbox::new("volume-state");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    for level in [0.25, 0.0, 0.25] {
        handle
            .send(&Command::Volume { level })
            .expect("accepted by the handle");
        let seen = wait_for(
            &handle,
            |n| matches!(n, Notice::Event(r) if matches!(&r.event, Event::State(state) if (state.volume - level).abs() < 0.001)),
        );
        assert!(seen.iter().any(|n| matches!(n, Notice::Event(r) if matches!(&r.event, Event::State(state) if (state.volume - level).abs() < 0.001))));
    }
    assert_eq!(
        handle_log(&sb),
        ["configure", "volume 0.25", "volume 0", "volume 0.25"],
        "each edit reaches the helper in order; unmuting goes back to the saved level"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn volume_edits_during_configure_keep_the_newest_level() {
    let sb = Sandbox::new("slow-configure 500");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    eventually(|| handle_log(&sb).iter().any(|l| l == "configure"));
    // Configure is in flight: both edits are dropped as NotReady, but the supervisor keeps the latest level.
    handle.send(&Command::Volume { level: 0.1 }).expect("sent");
    handle.send(&Command::Volume { level: 0.8 }).expect("sent");
    wait_status(&handle, Status::Ready);
    eventually(|| handle_log(&sb).iter().any(|l| l == "volume 0.8"));
    handle.send(&Command::Play).expect("sent");
    eventually(|| handle_log(&sb).iter().any(|l| l == "play"));
    assert_eq!(
        handle_log(&sb),
        ["configure", "volume 0.8", "play"],
        "only the newest level is sent after configure, before play"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn page_recreation_resyncs_volume_before_the_restore_runs() {
    let sb = Sandbox::new("page-crash-playing-slow");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    handle.send(&Command::Volume { level: 0.25 }).expect("sent");
    wait_status(&handle, Status::Ready);
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("\nplay\n"));
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "volume",
            "configure",
            "volume",
            "setQueue a,b start=1",
            "seek 30.5",
            "play"
        ],
        "the new page gets the level before setQueue, seek and play"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_restarted_helper_process_resumes_and_resyncs_volume_first() {
    let sb = Sandbox::new("restart-once 1");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    handle
        .set_restore_target(Some(target("z", 12.0, true)))
        .expect("target");
    handle.send(&Command::Volume { level: 0.25 }).expect("sent");
    wait_status(&handle, Status::Ready);
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("setQueue z"));
    eventually(|| sb.read("received.log").contains("\nplay\n"));
    assert_eq!(sb.runs(), 2, "the helper process was replaced");
    let log = handle_log(&sb);
    let restore = log
        .iter()
        .position(|l| l.starts_with("setQueue z"))
        .expect("restore");
    assert_eq!(
        &log[restore - 1..],
        ["volume 0.25", "setQueue z start=null", "seek 12.0", "play"],
        "{log:?}"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_busy_volume_write_is_retried_with_the_latest_level_until_applied() {
    let sb = Sandbox::new("busy-volume 1");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    let id = handle
        .send(&Command::Volume { level: 0.3 })
        .expect("accepted by the handle");
    let seen = wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id: got, reason: DropReason::Busy } if *got == id),
    );
    assert!(
        seen.iter().any(
            |n| matches!(n, Notice::Dropped { id: got, reason: DropReason::Busy } if *got == id)
        )
    );
    // The retry with the still-desired level is applied and reported back.
    let applied = wait_for(
        &handle,
        |n| matches!(n, Notice::Event(r) if matches!(&r.event, Event::State(state) if (state.volume - 0.3).abs() < 0.001)),
    );
    assert!(applied.iter().any(|n| matches!(n, Notice::Event(r) if matches!(&r.event, Event::State(state) if (state.volume - 0.3).abs() < 0.001))));
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(
        handle_log(&sb),
        ["configure", "volume 0.3", "volume 0.3"],
        "the busy refusal was retried once and not counted as applied"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_busy_volume_retry_runs_before_the_first_play() {
    let sb = Sandbox::new("busy-volume 1");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    let dropped = handle
        .send(&Command::Volume { level: 0.25 })
        .expect("accepted by the handle");
    // Saved before the helper is ready: dropped as NotReady, kept for configure.
    wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
    );
    wait_status(&handle, Status::Ready);
    handle.send(&Command::Play).expect("sent");
    eventually(|| handle_log(&sb).iter().any(|l| l == "play"));
    assert_eq!(
        handle_log(&sb),
        ["configure", "volume 0.25", "volume 0.25", "play"],
        "the first play waits until the busy-refused volume write is retried and applied"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_non_busy_volume_failure_is_retried_before_the_first_play_and_never_fails_playback() {
    let sb = Sandbox::new("failing-volume 1");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    let dropped = handle
        .send(&Command::Volume { level: 0.25 })
        .expect("accepted by the handle");
    wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
    );
    wait_status(&handle, Status::Ready);
    handle.send(&Command::Play).expect("sent");
    let applied = wait_for(
        &handle,
        |n| matches!(n, Notice::Event(r) if matches!(&r.event, Event::State(state) if (state.volume - 0.25).abs() < 0.001)),
    );
    assert!(
        applied.iter().all(|n| !matches!(
            n,
            Notice::Event(r) if matches!(&r.event, Event::Error(e) if e.code == ErrorCode::PlaybackFailed)
        )),
        "the volume write's error is settled as a volume failure, not forwarded as a playback failure: {applied:?}"
    );
    eventually(|| handle_log(&sb).iter().any(|l| l == "play"));
    assert_eq!(
        handle_log(&sb),
        ["configure", "volume 0.25", "volume 0.25", "play"],
        "the playback-failed reply settles the volume write, retries it, and only then lets the first play through"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_user_volume_write_that_fails_playback_failed_is_retried_and_never_forwarded_as_a_playback_failure()
 {
    let sb = Sandbox::new("failing-volume 1");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    handle
        .send(&Command::Volume { level: 0.3 })
        .expect("accepted by the handle");
    // The failed write is retried with the newest level and confirmed by its state report.
    let applied = wait_for(
        &handle,
        |n| matches!(n, Notice::Event(r) if matches!(&r.event, Event::State(state) if (state.volume - 0.3).abs() < 0.001)),
    );
    assert!(
        applied.iter().all(|n| !matches!(
            n,
            Notice::Event(r) if matches!(&r.event, Event::Error(e) if e.code == ErrorCode::PlaybackFailed)
        )),
        "the volume write's error is settled as a volume failure, not forwarded as a playback failure: {applied:?}"
    );
    assert_eq!(
        handle_log(&sb),
        ["configure", "volume 0.3", "volume 0.3"],
        "the failed user volume write was settled and retried once"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_volume_level_that_keeps_failing_is_given_up_after_three_tries_and_play_is_not_blocked() {
    let sb = Sandbox::new("failing-volume 99");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    let dropped = handle
        .send(&Command::Volume { level: 0.25 })
        .expect("accepted by the handle");
    wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
    );
    wait_status(&handle, Status::Ready);
    handle.send(&Command::Play).expect("sent");
    eventually(|| handle_log(&sb).iter().any(|l| l == "play"));
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "volume 0.25",
            "volume 0.25",
            "volume 0.25",
            "play"
        ],
        "three failed tries settle the level; the held play goes out and nothing retries after it"
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        handle_log(&sb)
            .iter()
            .filter(|l| l.starts_with("volume"))
            .count(),
        3,
        "no volume write retries after the page gave up on this level"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_volume_write_that_never_confirms_expires_and_releases_the_held_play() {
    let mut sb = Sandbox::new("silent-volume");
    sb.expiry = Duration::from_millis(200);
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    let dropped = handle
        .send(&Command::Volume { level: 0.25 })
        .expect("accepted by the handle");
    wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
    );
    wait_status(&handle, Status::Ready);
    handle.send(&Command::Play).expect("sent");
    eventually(|| handle_log(&sb).iter().any(|l| l == "play"));
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "volume 0.25",
            "volume 0.25",
            "volume 0.25",
            "play"
        ],
        "each unconfirmed write expires, is retried, and after the third try the held play is released"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_silent_volume_page_releases_the_held_play_within_the_production_budget() {
    // No expiry override: the supervisor uses the production timings here, so the unconfirmed volume write waits out
    // three real volume confirm timeouts before the held Play is released.
    let sb = Sandbox::new("silent-volume");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    let dropped = handle
        .send(&Command::Volume { level: 0.25 })
        .expect("accepted by the handle");
    wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
    );
    wait_status(&handle, Status::Ready);
    let played_from = Instant::now();
    handle.send(&Command::Play).expect("sent");
    eventually_within(Duration::from_secs(25), || {
        handle_log(&sb).iter().any(|l| l == "play")
    });
    let elapsed = played_from.elapsed();
    assert_eq!(
        handle_log(&sb),
        [
            "configure",
            "volume 0.25",
            "volume 0.25",
            "volume 0.25",
            "play"
        ],
        "three production-timed volume writes are tried before the held play is released"
    );
    assert!(
        elapsed >= Duration::from_secs(14),
        "the production volume timeout was used, not a shortened test expiry: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(25),
        "the held play is released inside the production budget: {elapsed:?}"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn held_user_plays_count_toward_the_in_flight_limit() {
    let mut sb = Sandbox::new("silent-volume");
    sb.expiry = Duration::from_millis(300);
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    let dropped = handle
        .send(&Command::Volume { level: 0.25 })
        .expect("accepted by the handle");
    wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
    );
    wait_status(&handle, Status::Ready);
    // All nine arrive while the volume gate holds the first play: only eight may wait, the ninth is refused as busy.
    let plays: Vec<u32> = (0..9)
        .map(|_| handle.send(&Command::Play).expect("accepted by the handle"))
        .collect();
    let seen = wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::Busy } if *id == plays[8]),
    );
    assert!(
        seen.iter().any(
            |n| matches!(n, Notice::Dropped { id, reason: DropReason::Busy } if *id == plays[8])
        ),
        "the ninth held play is refused as busy: {seen:?}"
    );
    assert!(
        seen.iter().all(|n| !matches!(
            n,
            Notice::Dropped {
                id,
                reason: DropReason::Busy
            } if *id != plays[8]
        )),
        "the first eight plays are held, not dropped: {seen:?}"
    );
    eventually_within(Duration::from_secs(10), || {
        handle_log(&sb).iter().filter(|l| *l == "play").count() >= 8
    });
    std::thread::sleep(Duration::from_millis(200));
    let log = handle_log(&sb);
    assert_eq!(
        log.iter().filter(|l| *l == "play").count(),
        8,
        "exactly the eight held plays are released after the volume gate settles: {log:?}"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_stopped_restore_target_cancels_a_held_play_before_the_volume_gate_settles() {
    let mut sb = Sandbox::new("silent-volume");
    sb.expiry = Duration::from_millis(200);
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    let dropped = handle
        .send(&Command::Volume { level: 0.25 })
        .expect("accepted by the handle");
    wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
    );
    wait_status(&handle, Status::Ready);
    handle.send(&Command::Play).expect("sent");
    // This is what the engine sends on a user Pause after SETTLE when the helper already reports Paused: no Pause
    // command reaches the helper, only the restore target changes to not playing.
    handle
        .set_restore_target(Some(target("z", 0.0, false)))
        .expect("target");
    eventually_within(Duration::from_secs(10), || {
        handle_log(&sb)
            .iter()
            .filter(|l| l.starts_with("volume"))
            .count()
            >= 3
    });
    // The three volume tries settle and release held playback well inside this window if it was not cancelled.
    std::thread::sleep(Duration::from_millis(400));
    let log = handle_log(&sb);
    assert!(
        !log.iter().any(|l| l == "play"),
        "a held play is cancelled when the restore target stops, even without a helper Pause: {log:?}"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_restore_play_waits_for_its_busy_refused_volume_write() {
    let sb = Sandbox::new("page-crash-fast-playing-busy-volume");
    let handle = start_unchecked(sb.config(quick()), Tokens::ok()).expect("start");
    let dropped = handle
        .send(&Command::Volume { level: 0.25 })
        .expect("accepted by the handle");
    wait_for(
        &handle,
        |n| matches!(n, Notice::Dropped { id, reason: DropReason::NotReady } if *id == dropped),
    );
    wait_status(&handle, Status::Ready);
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("\nplay\n"));
    let log = handle_log(&sb);
    assert_eq!(
        &log[..4],
        ["configure", "volume 0.25", "configure", "volume 0.25"],
        "{log:?}"
    );
    assert!(log.contains(&"setQueue a,b start=1".to_owned()), "{log:?}");
    assert_eq!(
        log.iter().filter(|l| *l == "volume 0.25").count(),
        3,
        "the recreated page's busy-refused volume write was retried once: {log:?}"
    );
    assert_eq!(log.last().map(String::as_str), Some("play"), "{log:?}");
    let applied = log
        .iter()
        .rposition(|l| l == "volume 0.25")
        .expect("retried volume");
    let play = log.iter().rposition(|l| l == "play").expect("play");
    assert!(
        applied < play,
        "the restored play waits until the retried volume write is applied: {log:?}"
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_clean_exit_for_a_planned_restart_leaves_no_diagnostics() {
    let sb = Sandbox::new("stderr-noise");
    // A hard margin longer than the token lifetime asks for a planned restart as soon as the helper is ready.
    let policy = Policy {
        token_hard_margin: Duration::from_secs(10 * 86_400),
        ..quick()
    };
    let handle = start_unchecked(sb.config(policy), Tokens::ok()).expect("start");
    eventually(|| handle.processes_started() >= 3);
    assert!(
        handle.diagnostics().is_empty(),
        "{:?}",
        handle.diagnostics()
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_helper_that_ends_by_itself_with_code_zero_is_still_recorded() {
    let sb = Sandbox::new("stderr-exit0");
    let policy = Policy {
        max_restarts: 0,
        ..quick()
    };
    let handle = start_unchecked(sb.config(policy), Tokens::ok()).expect("start");
    wait_status(
        &handle,
        Status::Unavailable(UnavailableReason::HelperFailing),
    );
    assert_eq!(
        handle.diagnostics(),
        [
            "apple-helper: ended with exit code 0",
            "apple-helper: fake helper gave up quietly"
        ]
    );
    handle.shutdown();
}

#[test]
fn a_refused_picture_address_costs_the_picture_and_not_the_song() {
    let long = format!("https://is1-ssl.mzstatic.com/{}a.jpg", "x/".repeat(260));
    for url in [
        "https://evil.example/a.jpg",
        "http://is1-ssl.mzstatic.com/a.jpg",
        "https://mzstatic.com.evil.example/a.jpg",
        long.as_str(),
    ] {
        let payload = format!(
            r#"{{"id":"1","title":"T","artist":"A","album":"B","durationMs":1,"artworkUrl":"{url}"}}"#
        );
        let n = parse_event(&line("nowPlaying", &payload)).expect("the song is kept");
        assert!(
            matches!(n.event, Event::NowPlaying(NowPlaying::Item(ref t)) if t.artwork.is_none()),
            "{url}"
        );
    }
}

// ---------- the announced planned restart ----------

fn announces(a: &[Action]) -> bool {
    has(a, |x| matches!(x, Action::RestartSoon))
}

/// Ticks every half second from `from` to `to`: when a restart was announced, and when it closed the helper.
fn renewal(m: &mut Machine, from: Duration, to: Duration) -> (Vec<Duration>, Option<Duration>) {
    let mut said = Vec::new();
    let mut now = from;
    while now < to {
        now += Duration::from_millis(500);
        let a = m.step(now, Input::Tick);
        if announces(&a) {
            said.push(now);
        }
        if closes(&a) {
            return (said, Some(now));
        }
        // The page answers the question a quiet player gets.
        if has(&a, |x| matches!(x, Action::Send(Command::GetState))) {
            m.step(now, Input::Event(time_at(1.0)));
        }
    }
    (said, None)
}

/// A paused helper that starts to wait for its idle restart at the returned time.
fn waiting_to_restart() -> (Machine, Duration) {
    let ttl = secs(4 * 3600);
    let mut m = ready_machine(ttl);
    m.step(secs(10), Input::Event(playback(Playback::Paused)));
    let soft = secs(2) + ttl - secs(3600);
    assert!(announces(&m.step(soft, Input::Tick)));
    (m, soft)
}

#[test]
fn an_idle_restart_is_announced_once_and_goes_ahead_after_five_seconds() {
    let (mut m, soft) = waiting_to_restart();
    assert_eq!(m.next_deadline(soft), Some(soft + secs(5)));
    assert_eq!(
        renewal(&mut m, soft, soft + secs(60)),
        (vec![], Some(soft + secs(5)))
    );
}

#[test]
fn whatever_starts_during_the_wait_calls_the_restart_off_until_the_next_idle_moment() {
    let auth = |state| {
        Input::Event(Event::AuthStatus(AuthStatus {
            configured: true,
            state,
            reason: None,
        }))
    };
    for input in [
        Input::UserTransport(UserTransport::Play),
        Input::UserTransport(UserTransport::Queue),
        auth(AuthState::SignedOut),
        auth(AuthState::Authorizing),
    ] {
        let (mut m, soft) = waiting_to_restart();
        let at = soft + secs(4);
        m.step(at, input.clone());
        // Idle has to hold for three seconds again, and then there is one new wait.
        assert_eq!(
            renewal(&mut m, at, at + secs(60)),
            (vec![at + secs(3)], Some(at + secs(8))),
            "{input:?}"
        );
    }
    let (mut m, soft) = waiting_to_restart();
    m.step(soft + secs(4), Input::Event(playback(Playback::Playing)));
    let paused = soft + secs(100);
    assert_eq!(renewal(&mut m, soft + secs(4), paused), (vec![], None));
    m.step(paused, Input::Event(playback(Playback::Paused)));
    assert_eq!(
        renewal(&mut m, paused, paused + secs(60)),
        (vec![paused + secs(3)], Some(paused + secs(8)))
    );
}

#[test]
fn an_open_sign_in_window_holds_the_idle_restart_but_not_the_hard_one() {
    let (mut m, soft) = waiting_to_restart();
    let window = |state| Input::Event(Event::SignInWindow(state));
    m.step(soft + secs(4), window(SignInWindow::Open));
    let closed = soft + secs(300);
    assert_eq!(renewal(&mut m, soft + secs(4), closed), (vec![], None));
    m.step(closed, window(SignInWindow::Closed));
    assert_eq!(
        renewal(&mut m, closed, closed + secs(60)),
        (vec![closed + secs(3)], Some(closed + secs(8)))
    );

    let (mut m, soft) = waiting_to_restart();
    m.step(soft + secs(4), window(SignInWindow::Open));
    let hard = soft + secs(3600 - 120);
    assert_eq!(
        renewal(&mut m, soft + secs(4), hard + secs(9)).1,
        Some(hard)
    );
}

#[test]
fn a_restart_at_a_track_boundary_or_at_the_hard_margin_does_not_wait() {
    let ttl = secs(4 * 3600);
    let soft = secs(2) + ttl - secs(3600);
    let hard = soft + secs(3600 - 120);
    for boundary in [true, false] {
        let mut m = ready_machine(ttl);
        m.step(secs(5), Input::Event(queue_at(0)));
        m.step(secs(5), Input::Event(track("a")));
        m.step(secs(6), Input::Event(playback(Playback::Playing)));
        // Told once when its time comes, so that a boundary soon after finds a fresh read.
        assert!(announces(&m.step(soft, Input::Tick)));
        if boundary {
            assert_eq!(renewal(&mut m, soft, soft + secs(60)), (vec![], None));
            assert!(closes(&m.step(soft + secs(61), Input::Event(track("b")))));
        } else {
            assert_eq!(renewal(&mut m, soft, hard + secs(9)), (vec![], Some(hard)));
        }
    }
}

/// Fails every start of the helper from `now` until the machine gives up. Returns when that was.
fn fail_until_unavailable(m: &mut Machine, mut now: Duration) -> Duration {
    loop {
        m.step(now, Input::Spawned);
        let a = m.step(now, Input::Exited(Some(1)));
        if has(&a, |x| matches!(x, Action::Status(Status::Unavailable(_)))) {
            return now;
        }
        now = m.next_deadline(now).expect("backoff");
        assert!(spawns(&m.step(now, Input::Tick)));
    }
}

/// No network when Banana starts: MusicKit's script does not load and the helper fails every time. Apple Music comes back
/// without the user once the network does, with one try at a time and longer waits between them.
#[test]
fn a_helper_that_kept_failing_is_tried_again_by_itself() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    let mut now = fail_until_unavailable(&mut m, T0);
    let mut waits = Vec::new();
    for _ in 0..7 {
        let at = m.next_deadline(now).expect("a next try");
        assert!(!spawns(&m.step(at - secs(1), Input::Tick)));
        waits.push((at - now).as_secs());
        now = at;
        assert!(spawns(&m.step(now, Input::Tick)));
        assert_eq!(fail_until_unavailable(&mut m, now), now, "one try only");
    }
    assert_eq!(waits, [30, 60, 120, 300, 600, 1800, 1800]);
    now = m.next_deadline(now).expect("a next try");
    m.step(now, Input::Tick);
    m.step(now, Input::Spawned);
    reconfigure(&mut m, now + secs(5));
    assert_eq!(m.status(), Status::Ready);
}

/// The song from before the failure is back in the player, but silent: the user has long moved on.
#[test]
fn a_try_by_itself_never_starts_music() {
    let mut m = ready_machine(secs(864_000));
    set_target(&mut m, secs(9), Some(target("b", 30.5, true)));
    m.step(secs(10), Input::Event(track("b")));
    m.step(secs(11), Input::Event(playback(Playback::Playing)));
    let mut now = fail_until_unavailable(&mut m, secs(12));
    // The first try fails as well, the second works.
    for works in [false, true] {
        now = m.next_deadline(now).expect("a next try");
        m.step(now, Input::Tick);
        m.step(now, Input::Spawned);
        if !works {
            m.step(now, Input::Exited(Some(1)));
        }
    }
    let a = reconfigure(&mut m, now + secs(5));
    assert_eq!(sent(&a), ["setQueue b None"]);
    let a = m.step(now + secs(6), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5"]);
}

/// Crashes days apart are not a helper that keeps failing: after a while of running well all restarts are there again.
#[test]
fn a_helper_that_ran_well_gets_its_restarts_back() {
    let mut m = ready_machine(secs(864_000));
    let mut now = secs(10);
    for _ in 0..6 {
        now += secs(3_600);
        m.step(now, Input::Exited(Some(1)));
        assert_eq!(m.restarts(), 1);
        now = m.next_deadline(now).expect("backoff");
        assert!(spawns(&m.step(now, Input::Tick)));
        m.step(now, Input::Spawned);
        reconfigure(&mut m, now + secs(5));
        assert_eq!(m.status(), Status::Ready);
    }
}

/// One crash after a try that worked is an ordinary crash. A helper that keeps crashing after it is ready still ends up
/// waiting, and longer each time.
#[test]
fn a_try_that_works_gives_the_restarts_back_once() {
    let mut m = Machine::new(Policy::default());
    m.step(T0, Input::Start);
    let mut now = fail_until_unavailable(&mut m, T0);
    for wait in [30, 60, 120] {
        let at = m.next_deadline(now).expect("a next try");
        assert_eq!(at - now, secs(wait));
        now = at;
        // The try and three quick restarts all become ready and crash a moment later.
        for quick in [1, 2, 4, 0] {
            assert!(spawns(&m.step(now, Input::Tick)));
            m.step(now, Input::Spawned);
            reconfigure(&mut m, now + secs(1));
            now += secs(5);
            m.step(now, Input::Exited(Some(1)));
            if quick == 0 {
                assert_eq!(
                    m.status(),
                    Status::Unavailable(UnavailableReason::HelperFailing)
                );
            } else {
                assert_eq!(m.next_deadline(now), Some(now + secs(quick)));
                now += secs(quick);
            }
        }
    }
}

/// Ticks every half second from `from` to `to`, as the supervisor does or more often. Says when it asked and when it gave up.
fn watch(m: &mut Machine, from: u64, to: u64) -> (Vec<u64>, Option<u64>) {
    let mut asked = Vec::new();
    for half in from * 2 + 1..=to * 2 {
        let now = Duration::from_millis(half * 500);
        let a = m.step(now, Input::Tick);
        if has(&a, |x| matches!(x, Action::Send(Command::GetState))) {
            asked.push(now.as_secs());
        }
        if kills(&a) {
            return (asked, Some(now.as_secs()));
        }
    }
    (asked, None)
}

#[test]
fn a_player_that_stops_answering_while_music_plays_is_replaced() {
    let mut m = machine_with_target(true);
    // The last word of the helper came at 12 s.
    assert_eq!(watch(&mut m, 12, 200), (vec![32, 42, 52], Some(62)));
    assert_eq!(m.status(), Status::Recovering);
    assert_eq!(m.restarts(), 1);
    let at = m.next_deadline(secs(62)).expect("backoff");
    assert!(spawns(&m.step(at, Input::Tick)));
    m.step(at, Input::Spawned);
    let a = reconfigure(&mut m, at + secs(3));
    assert_eq!(sent(&a), ["setQueue b None"]);
    let a = m.step(at + secs(5), Input::Event(track("b")));
    assert_eq!(sent(&a), ["seek 30.5", "play"], "the music goes on");
}

/// Without a network the song stands still and nothing arrives by itself, but the page still answers.
#[test]
fn a_player_that_answers_is_kept_however_long_the_network_is_away() {
    let mut m = machine_with_target(true);
    let mut from = 12;
    for _ in 0..100 {
        let (asked, lost) = watch(&mut m, from, from + 25);
        assert_eq!((asked, lost), (vec![from + 20], None));
        from += 25;
        m.step(secs(from), Input::Event(playback(Playback::Stalled)));
    }
    // An answer to the last question is early enough.
    assert_eq!(watch(&mut m, from, from + 49).1, None);
    m.step(secs(from + 49), Input::Event(playback(Playback::Stalled)));
    assert_eq!(watch(&mut m, from + 49, from + 60), (vec![], None));
}

#[test]
fn a_player_that_should_not_play_is_never_asked() {
    let mut m = machine_with_target(false);
    assert_eq!(watch(&mut m, 12, 5_000), (vec![], None));
    // The next play starts the silence over, it does not count the quiet time before.
    set_target(&mut m, secs(5_000), Some(target("b", 30.5, true)));
    assert_eq!(watch(&mut m, 5_000, 5_019), (vec![], None));
}

/// The clock runs on while the computer sleeps. The helper slept as well, so it gets its full time again.
#[test]
fn sleep_is_not_silence() {
    let mut m = machine_with_target(true);
    assert_eq!(watch(&mut m, 12, 53), (vec![32, 42, 52], None));
    assert!(!kills(&m.step(secs(4_000), Input::Tick)));
    assert_eq!(
        watch(&mut m, 4_000, 4_049),
        (vec![4_020, 4_030, 4_040], None)
    );
    m.step(secs(4_049), Input::Event(time_at(31.0)));
    assert_eq!(watch(&mut m, 4_049, 4_068), (vec![], None));
}

fn quick_to_ask() -> Policy {
    Policy {
        silence: Duration::from_millis(600),
        answer_within: Duration::from_millis(500),
        ..quick()
    }
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_hung_helper_process_is_replaced_and_plays_on() {
    let sb = Sandbox::new("hang-once");
    let handle = start_unchecked(sb.config(quick_to_ask()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    handle
        .set_restore_target(Some(target("b", 30.5, true)))
        .expect("target");
    wait_status(&handle, Status::Recovering);
    wait_status(&handle, Status::Ready);
    eventually(|| sb.read("received.log").contains("play"));
    assert_eq!(sb.runs(), 2);
    assert_eq!(
        handle.diagnostics(),
        ["helper: no answer while music should play, replaced"]
    );
    handle.shutdown();
}

#[test]
#[cfg_attr(not(windows), ignore = "the Apple Music helper starts only on Windows")]
fn a_helper_process_that_answers_is_kept() {
    let sb = Sandbox::new("answers-state");
    let handle = start_unchecked(sb.config(quick_to_ask()), Tokens::ok()).expect("start");
    wait_status(&handle, Status::Ready);
    handle
        .set_restore_target(Some(target("b", 30.5, true)))
        .expect("target");
    eventually(|| sb.read("received.log").matches("getState").count() >= 4);
    assert_eq!(handle.processes_started(), 1);
    handle.shutdown();
}

#[test]
fn the_output_command_names_the_device_and_its_status_parses() {
    let device = |nth, of| banana_playback::WebDevice {
        name: "Speakers \"A\"".into(),
        nth,
        of,
    };
    let command = |device| Command::Output(banana_playback::WebOutput { seq: 4, device });
    let line = |command: Command| String::from_utf8(command.encode(9).unwrap().as_bytes().to_vec());
    assert_eq!(
        line(command(Some(device(1, 2)))).unwrap(),
        "{\"v\":1,\"id\":9,\"op\":\"output\",\"payload\":{\"seq\":4,\"device\":{\"name\":\"Speakers \\\"A\\\"\",\"nth\":1,\"of\":2}}}\n"
    );
    assert_eq!(
        line(command(None)).unwrap(),
        "{\"v\":1,\"id\":9,\"op\":\"output\",\"payload\":{\"seq\":4,\"device\":null}}\n"
    );
    assert!(command(Some(device(2, 2))).encode(9).is_err());
    let status = parse_event(r#"{"v":1,"op":"outputStatus","payload":{"seq":4,"ok":false}}"#);
    assert!(matches!(
        status.unwrap().event,
        Event::OutputStatus(OutputStatus { seq: 4, ok: false })
    ));
}
