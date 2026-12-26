use super::*;
use banana_core::player::{PlayerCommand, PlayerReport};
use banana_core::session::SoundCloudPlacement;
use serde_json::json;

#[test]
fn local_id_validates_all_string_inputs() {
    use banana_core::ids::LocalId;

    let hex = "0123456789abcdef0011223344556677";
    let valid = format!("l.{hex}");
    let id = LocalId::parse(&valid).unwrap();
    assert_eq!(id.as_str(), valid);
    assert_eq!(id.to_string(), valid);
    assert_eq!(LocalId::try_from(valid.clone()).unwrap(), id);
    for invalid in [
        hex.to_owned(),
        format!("l.{}", hex.to_uppercase()),
        format!("l.{}", &hex[..31]),
        format!("l.{hex}0"),
        format!("l.g{}", &hex[1..]),
        format!("x.{hex}"),
        format!("{valid} "),
        format!("l.{}é", &hex[..30]),
    ] {
        assert!(LocalId::parse(&invalid).is_err(), "{invalid:?}");
        assert!(LocalId::try_from(invalid.clone()).is_err(), "{invalid:?}");
        assert!(
            serde_json::from_value::<LocalId>(json!(invalid)).is_err(),
            "{invalid:?}"
        );
    }
}

#[test]
fn wave5_types_round_trip_with_exact_json() {
    use banana_core::ids::{LocalId, TrackIdentity};
    use banana_core::player::UnavailableReason;
    use banana_core::track::SourceKind;

    fn round_trip<T>(value: T, wire: &str)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        assert_eq!(serde_json::to_string(&value).unwrap(), wire);
        assert_eq!(serde_json::from_str::<T>(wire).unwrap(), value);
    }

    let id = LocalId::from_bytes(0x0123456789abcdef0011223344556677_u128.to_be_bytes());
    round_trip(id.clone(), r#""l.0123456789abcdef0011223344556677""#);
    round_trip(
        TrackIdentity::Local(id),
        r#"{"local":"l.0123456789abcdef0011223344556677"}"#,
    );
    assert!(serde_json::from_str::<TrackIdentity>(r#"{"local":"invalid"}"#).is_err());
    round_trip(SourceKind::Artist, r#""artist""#);
    for (reason, wire) in [
        (UnavailableReason::FileMissing, r#""fileMissing""#),
        (
            UnavailableReason::UnsupportedFormat,
            r#""unsupportedFormat""#,
        ),
        (UnavailableReason::DecodeFailed, r#""decodeFailed""#),
        (
            UnavailableReason::OutputUnavailable,
            r#""outputUnavailable""#,
        ),
        (UnavailableReason::OutputBusy, r#""outputBusy""#),
    ] {
        round_trip(reason, wire);
    }
}

#[test]
fn apple_track_identity_preserves_existing_mappings() {
    use banana_core::ids::{CatalogId, LibraryId, TrackIdentity};

    let catalog = CatalogId::new("123").unwrap();
    let library = LibraryId::new("i.AbC").unwrap();
    assert_eq!(
        TrackIdentity::from_apple(Some(catalog.clone()), Some(library.clone())),
        Some(TrackIdentity::Catalog(catalog.clone()))
    );
    assert_eq!(
        TrackIdentity::from_apple(Some(catalog.clone()), None),
        Some(TrackIdentity::Catalog(catalog))
    );
    assert_eq!(
        TrackIdentity::from_apple(None, Some(library.clone())),
        Some(TrackIdentity::LibraryUpload(library))
    );
    assert_eq!(TrackIdentity::from_apple(None, None), None);
}

fn envelope(sender: &str, op: &str, payload: Value) -> Value {
    json!({ "v": 1, "id": 7, "sender": sender, "op": op, "payload": payload })
}

fn input(value: &Value) -> Vec<u8> {
    frame(&serde_json::to_vec(value).unwrap()).unwrap()
}

#[test]
fn all_operations_have_exactly_one_channel() {
    for (sender, names) in [
        (
            Sender::Ui,
            "search addSoundCloudLink playNext playNextRun addToEnd insertBefore appendArtistTrack appendAutoplay playNow startCollection startList extendList resolveKeepQueue move moveTo remove removeMany clearQueue jump next previous togglePlay seekPreview seekCommit seekCancel setShuffle setRepeat undo retryEntry skipUnavailable setVolume signOut requestDiagnostics requestLibrary requestSettings requestPlaylistGenre setPlaylistGenre requestLyricsOffset setLyricsOffset setSetting setSound watchLevels requestLyrics addFolder removeFolder rescan clearArtCache requestThemes openThemesFolder requestThemeGallery installTheme removeTheme appleSignIn appleSignOut appleRetry appleSearch appleArtist appleMix appleStation appleBrowse",
        ),
        (Sender::Player, "playerReport authorized authFailed"),
        (Sender::Shell, "activate windowClosed quit trayAction"),
    ] {
        for name in names.split_whitespace() {
            let op: OpName = parse(json!(name)).unwrap();
            for channel in [Sender::Ui, Sender::Player, Sender::Shell] {
                assert_eq!(allowed(channel, op), channel == sender, "{name}");
            }
        }
    }
}

#[test]
fn length_prefix_is_little_endian_and_checked_before_json() {
    assert_eq!(
        decode(&[0; 3], Sender::Ui).unwrap_err(),
        IpcError::Malformed
    );
    assert_eq!(
        decode(&u32::MAX.to_le_bytes(), Sender::Ui).unwrap_err(),
        IpcError::TooLarge
    );
    let mut bytes = input(&envelope("ui", "next", json!({})));
    assert_eq!(
        u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize,
        bytes.len() - 4
    );
    assert!(matches!(
        decode(&bytes, Sender::Ui),
        Ok((7, Inbound::Command(Command::Next)))
    ));
    bytes.push(0);
    assert_eq!(decode(&bytes, Sender::Ui).unwrap_err(), IpcError::Malformed);
    assert_eq!(
        decode(&frame(&vec![b' '; MAX_FRAME_BYTES]).unwrap(), Sender::Ui).unwrap_err(),
        IpcError::Malformed
    );
}

#[test]
fn every_error_is_redacted_and_stage_one_precedes_payload_validation() {
    let token = "secret-sentinel-value";
    let mut wrong_version = envelope("ui", "authorized", json!(token));
    wrong_version["v"] = json!(2);
    let mut oversized = u32::MAX.to_le_bytes().to_vec();
    oversized.extend_from_slice(token.as_bytes());
    let malformed = frame(format!("{{\"{token}\":").as_bytes()).unwrap();
    let cases = [
        (oversized, Sender::Ui, IpcError::TooLarge),
        (malformed, Sender::Ui, IpcError::Malformed),
        (input(&wrong_version), Sender::Ui, IpcError::Version),
        (
            input(&envelope("shell", "authorized", json!(token))),
            Sender::Player,
            IpcError::SenderMismatch,
        ),
        (
            input(&envelope("ui", "authorized", json!(token))),
            Sender::Ui,
            IpcError::NotAllowed,
        ),
        (
            input(&envelope(
                "ui",
                "move",
                json!({"entry": token, "direction": "up"}),
            )),
            Sender::Ui,
            IpcError::Schema,
        ),
        (
            input(&envelope(
                "ui",
                "search",
                json!({"query": token.repeat(20)}),
            )),
            Sender::Ui,
            IpcError::Bounds,
        ),
    ];
    for (bytes, sender, expected) in cases {
        let error = decode(&bytes, sender).unwrap_err();
        assert_eq!(error, expected);
        assert!(!format!("{error:?} {error}").contains(token));
        if let Ok(env) = serde_json::from_slice::<RawEnvelope>(&bytes[4..]) {
            assert!(!format!("{env:?} {}", log_line(&env, bytes.len() - 4)).contains(token));
        }
    }
    let env: RawEnvelope = parse(envelope("ui", "playNext", json!(token))).unwrap();
    assert_eq!(
        log_line(&env, 231),
        "v1 id=7 sender=ui op=playNext bytes=231"
    );
}

#[test]
fn credentials_are_bounded_and_debug_is_redacted() {
    for token in ["".into(), "n\u{2003}o".into(), "x".repeat(4097)] {
        let msg = envelope("player", "authorized", json!({"music_user_token": token}));
        assert_eq!(
            decode(&input(&msg), Sender::Player).unwrap_err(),
            IpcError::Bounds
        );
    }
    let token = "x".repeat(4096);
    let msg = envelope("player", "authorized", json!({"music_user_token": token}));
    let (_, authorized) = decode(&input(&msg), Sender::Player).unwrap();
    assert_eq!(
        format!("{authorized:?}"),
        "Authorized { music_user_token: Secret([REDACTED]) }"
    );
    let Inbound::Authorized { music_user_token } = authorized else {
        panic!("wrong message")
    };
    assert_eq!(music_user_token.expose_secret(), token);
}

#[test]
fn field_validation_is_byte_based_and_rejects_unknown_fields() {
    let search = |query: String| {
        decode(
            &input(&envelope("ui", "search", json!({"query": query}))),
            Sender::Ui,
        )
    };
    assert!(matches!(
        search("é".repeat(128)),
        Ok((7, Inbound::Search { .. }))
    ));
    assert_eq!(search("é".repeat(129)).unwrap_err(), IpcError::Bounds);
    for percent in [101, 256] {
        let msg = envelope(
            "ui",
            "setVolume",
            json!({"percent": percent, "muted": false}),
        );
        assert_eq!(
            decode(&input(&msg), Sender::Ui).unwrap_err(),
            IpcError::Bounds
        );
    }
    let mut outer = envelope("ui", "next", json!({}));
    outer["extra"] = json!("unknown");
    assert_eq!(
        decode(&input(&outer), Sender::Ui).unwrap_err(),
        IpcError::Schema
    );
    for (sender, op, payload, channel) in [
        ("ui", "next", json!({"extra": 1}), Sender::Ui),
        (
            "ui",
            "move",
            json!({"entry": 1, "direction": "up", "extra": 1}),
            Sender::Ui,
        ),
        (
            "player",
            "playerReport",
            json!({"type":"ready", "extra": 1}),
            Sender::Player,
        ),
        (
            "player",
            "playerReport",
            json!({"type":"started", "entry": 1, "extra": 1}),
            Sender::Player,
        ),
        ("shell", "activate", json!({"extra": 1}), Sender::Shell),
    ] {
        assert_eq!(
            decode(&input(&envelope(sender, op, payload)), channel).unwrap_err(),
            IpcError::Schema
        );
    }
}

#[test]
fn search_debug_shows_only_the_query_byte_length() {
    let query = "é private search";
    let message = envelope("ui", "search", json!({"query": query}));
    let (_, inbound) = decode(&input(&message), Sender::Ui).unwrap();
    assert_eq!(format!("{inbound:?}"), "Search { query_len: 17 }");
}

#[test]
fn collection_requests_carry_only_a_source_and_start_position() {
    let mut payload = json!({"source": {"id":"playlist-id", "kind":"playlist", "title":"<literal>"}, "startAt": 3});
    let run = |payload| {
        decode(
            &input(&envelope("ui", "startCollection", payload)),
            Sender::Ui,
        )
    };
    let (_, message) = run(payload.clone()).unwrap();
    let Inbound::Command(Command::StartCollection {
        source,
        tracks,
        start_at,
        picked: false,
    }) = message
    else {
        panic!("expected collection request");
    };
    assert_eq!(start_at, 3);
    assert_eq!(source.title.as_str(), "<literal>");
    assert!(tracks.is_empty());
    let mut clicked = payload.clone();
    clicked["picked"] = json!(true);
    assert!(matches!(
        run(clicked.clone()).unwrap().1,
        Inbound::Command(Command::StartCollection { picked: true, .. })
    ));
    clicked["picked"] = json!(1);
    assert_eq!(run(clicked).unwrap_err(), IpcError::Schema);
    let snake_case = json!({"source": payload["source"].clone(), "start_at": 3});
    assert_eq!(run(snake_case).unwrap_err(), IpcError::Schema);
    payload["tracks"] = json!([]);
    assert_eq!(run(payload).unwrap_err(), IpcError::Schema);
}

#[test]
fn a_page_list_carries_its_number_source_and_tracks_and_nothing_else() {
    let run = |op: &str, payload: Value| decode(&input(&envelope("ui", op, payload)), Sender::Ui);
    let track = json!({
        "identity": {"local": "l.00000000000000000000000000000001"},
        "title": "Song", "artist": "Artist", "album": null, "durationMs": 180000
    });
    let source = json!({"id": "p1", "kind": "playlist", "title": "Mine"});
    let start = json!({"list": 4, "source": source, "tracks": [track, track]});
    let (_, message) = run("startList", start.clone()).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::StartList { list: 4, source, tracks, picked: false })
            if source.title.as_str() == "Mine" && tracks.len() == 2
    ));
    let mut clicked = start.clone();
    clicked["picked"] = json!(true);
    assert!(matches!(
        run("startList", clicked).unwrap().1,
        Inbound::Command(Command::StartList { picked: true, .. })
    ));
    let more = json!({"list": 4, "tracks": [track]});
    let (_, message) = run("extendList", more.clone()).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::ExtendList { list: 4, tracks, earlier: false }) if tracks.len() == 1
    ));
    let mut before = more.clone();
    before["earlier"] = json!(true);
    assert!(matches!(
        run("extendList", before.clone()).unwrap().1,
        Inbound::Command(Command::ExtendList { earlier: true, .. })
    ));
    before["earlier"] = json!("yes");
    assert!(run("extendList", before).is_err());

    let with = |base: &Value, path: &str, key: &str, value: Value| {
        let mut changed = base.clone();
        changed.pointer_mut(path).unwrap()[key] = value;
        changed
    };
    for (op, bad) in [
        ("startList", with(&start, "", "startAt", json!(1))),
        ("startList", with(&start, "", "list", json!(-1))),
        ("startList", with(&start, "/source", "extra", json!(1))),
        (
            "startList",
            with(&start, "/tracks/0", "origin", json!("pick")),
        ),
        ("extendList", with(&more, "", "source", source)),
        (
            "extendList",
            with(&more, "/tracks/0", "origin", json!("pick")),
        ),
        ("extendList", json!({"tracks": [track]})),
    ] {
        assert_eq!(run(op, bad).unwrap_err(), IpcError::Schema, "{op}");
    }
}

#[test]
fn typed_player_report_and_tray_action_decode() {
    let msg = envelope(
        "player",
        "playerReport",
        json!({"type":"accepted","rev":4,"entry":3}),
    );
    assert!(matches!(
        decode(&input(&msg), Sender::Player),
        Ok((7, Inbound::PlayerReport(PlayerReport::Accepted { .. })))
    ));
    let msg = envelope("shell", "trayAction", json!({"action":"playPause"}));
    assert!(matches!(
        decode(&input(&msg), Sender::Shell),
        Ok((7, Inbound::TrayAction(TrayActionWire::PlayPause)))
    ));
    let msg = envelope("shell", "trayAction", json!({"action":"toggleShuffle"}));
    assert!(matches!(
        decode(&input(&msg), Sender::Shell),
        Ok((7, Inbound::TrayAction(TrayActionWire::ToggleShuffle)))
    ));
    let msg = envelope("ui", "trayAction", json!({"action":"toggleShuffle"}));
    assert_eq!(
        decode(&input(&msg), Sender::Ui).unwrap_err(),
        IpcError::NotAllowed
    );
    let msg = envelope("shell", "trayAction", json!({"action":"cycleRepeat"}));
    assert!(matches!(
        decode(&input(&msg), Sender::Shell),
        Ok((7, Inbound::TrayAction(TrayActionWire::CycleRepeat)))
    ));
    // Shell-only: the page cannot send it, and no other sender can either.
    for sender in ["ui", "player"] {
        let msg = envelope(sender, "trayAction", json!({"action":"cycleRepeat"}));
        let from = if sender == "ui" {
            Sender::Ui
        } else {
            Sender::Player
        };
        assert_eq!(
            decode(&input(&msg), from).unwrap_err(),
            IpcError::NotAllowed
        );
    }
}

#[test]
fn only_player_configure_serializes_the_secret_and_json_escaping_is_correct() {
    let raw = "quoted\"\\token";
    let token = Secret::new(raw.into());
    let bytes = encode_player_configure(&token).unwrap();
    let body: Value = serde_json::from_slice(&bytes[4..]).unwrap();
    assert_eq!(
        body,
        json!({"op":"configure","payload":{"developerToken":raw}})
    );
    assert_eq!(
        bytes.len() - 4,
        u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize
    );
    let normal = encode(&Outbound::Player(PlayerCommand::Pause)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&normal[4..]).unwrap(),
        json!({"op":"player","payload":{"type":"pause"}})
    );
    let error = encode(&Outbound::Error {
        code: IpcError::SenderMismatch,
    })
    .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&error[4..]).unwrap(),
        json!({"op":"error","payload":{"code":"senderMismatch"}})
    );
}

#[test]
fn player_configure_rejects_oversize_developer_token() {
    let oversize = Secret::new("a".repeat(MAX_FRAME_BYTES));
    assert_eq!(
        encode_player_configure(&oversize).unwrap_err(),
        IpcError::TooLarge
    );
}

/// The page's origin on Windows and on macOS.
const HTTPS_ORIGIN: &str = "https://banana.localhost";
const SCHEME_ORIGIN: &str = "banana://localhost";

#[test]
fn bridge_origin_is_checked_before_size_and_rate() {
    let (own, other) = if cfg!(target_os = "macos") {
        (SCHEME_ORIGIN, HTTPS_ORIGIN)
    } else {
        (HTTPS_ORIGIN, SCHEME_ORIGIN)
    };
    let pages = |origin: &str| ["", "/", "/path"].map(|path| format!("{origin}{path}"));
    let mut limiter = RateLimiter::new();
    for uri in pages(own) {
        assert!(admit(&uri, "", &mut limiter, 0).is_ok(), "{uri}");
    }
    let oversize = "a".repeat(MAX_FRAME_BYTES + 1);
    // Each system takes its own origin only, never the other one's.
    for uri in pages(other) {
        assert_eq!(
            admit(&uri, &oversize, &mut limiter, 0),
            Err(Reject::Origin),
            "{uri}"
        );
    }
    for uri in [
        "https://banana.localhost.evil.com/",
        "https://banana.localhost:443/",
        "https://banana.localhost@evil.com/",
        "https://banana.evil.com/",
        "http://banana.localhost/",
        "banana://localhost.evil.com/",
        "banana://localhost:443/",
        "banana://localhost@evil.com/",
        "banana://evil.com/",
        "BANANA://localhost/",
        "null",
        "",
    ] {
        assert_eq!(
            admit(uri, &oversize, &mut limiter, 0),
            Err(Reject::Origin),
            "{uri}"
        );
    }
}

/// `bridge.js` alone defines nothing: the page has a bridge only because the script ends with this call.
#[test]
fn bridge_script_ends_with_the_call_that_passes_the_origin() {
    let source = include_str!("bridge.js");
    assert!(source.trim_end().ends_with("})"));
    assert!(!source.contains("://"), "the origin comes from outside");
    let call = BRIDGE_INIT_SCRIPT.strip_prefix(source).unwrap();
    assert_eq!(call, format!("(\"{UI_ORIGIN}\");\n"));
}

#[test]
fn bridge_size_is_counted_in_bytes_before_rate() {
    let mut limiter = RateLimiter::new();
    let max = "é".repeat(MAX_FRAME_BYTES / 2);
    assert!(admit(UI_ORIGIN, &max, &mut limiter, 0).is_ok());
    for _ in 1..240 {
        assert!(admit(UI_ORIGIN, "", &mut limiter, 0).is_ok());
    }
    assert_eq!(
        admit(UI_ORIGIN, &(max + "a"), &mut limiter, 0),
        Err(Reject::TooLarge)
    );
}

#[test]
fn bridge_rate_refills_without_losing_fractions_or_reusing_elapsed_time() {
    let mut limiter = RateLimiter::default();
    for _ in 0..240 {
        admit(UI_ORIGIN, "", &mut limiter, 0).unwrap();
    }
    assert_eq!(admit(UI_ORIGIN, "", &mut limiter, 0), Err(Reject::Rate));
    for _ in 0..120 {
        admit(UI_ORIGIN, "", &mut limiter, 1000).unwrap();
    }
    assert_eq!(admit(UI_ORIGIN, "", &mut limiter, 1000), Err(Reject::Rate));
    for time in 1001..1009 {
        assert_eq!(admit(UI_ORIGIN, "", &mut limiter, time), Err(Reject::Rate));
    }
    assert!(admit(UI_ORIGIN, "", &mut limiter, 1009).is_ok());
    assert_eq!(admit(UI_ORIGIN, "", &mut limiter, 0), Err(Reject::Rate));
    assert_eq!(admit(UI_ORIGIN, "", &mut limiter, 1009), Err(Reject::Rate));
    for _ in 0..240 {
        admit(UI_ORIGIN, "", &mut limiter, u64::MAX).unwrap();
    }
    assert_eq!(
        admit(UI_ORIGIN, "", &mut limiter, u64::MAX),
        Err(Reject::Rate)
    );
}

#[test]
fn bridge_frame_keeps_bytes_and_defers_validation() {
    let mut limiter = RateLimiter::new();
    let body = envelope("ui", "togglePlay", json!({})).to_string();
    let bytes = admit(UI_ORIGIN, &body, &mut limiter, 0).unwrap();
    assert_eq!(bytes, input(&envelope("ui", "togglePlay", json!({}))));
    assert_eq!(&bytes[..4], &(body.len() as u32).to_le_bytes());
    assert!(matches!(
        decode(&bytes, Sender::Ui),
        Ok((7, Inbound::Command(Command::TogglePlay)))
    ));
    let invalid = admit(UI_ORIGIN, "?", &mut limiter, 0).unwrap();
    assert_eq!(&invalid[4..], b"?");
    assert_eq!(
        decode(&invalid, Sender::Ui).unwrap_err(),
        IpcError::Malformed
    );
}

#[test]
fn bridge_escape_preserves_notice_title_in_script() {
    use banana_core::notice::{Notice, NoticeKind};
    use banana_core::track::PlainText;
    let title = "</script><b>&\u{2028}\u{2029}end";
    let msg = Outbound::Notice(Notice {
        kind: NoticeKind::Removed {
            title: PlainText::sanitize(title),
        },
        undo: None,
    });
    let script = to_ui_script(&msg).unwrap().unwrap();
    assert!(!script.contains(['<', '>', '&', '\u{2028}', '\u{2029}']));
    for escaped in [r"\u003c", r"\u003e", r"\u0026", r"\u2028", r"\u2029"] {
        assert!(script.contains(escaped), "{escaped}");
    }
    let json = script
        .strip_prefix("window.__bananaReceive(")
        .unwrap()
        .strip_suffix(");")
        .unwrap();
    let msg: Value = serde_json::from_str(json).unwrap();
    assert_eq!(msg["payload"]["kind"]["title"], title);
}

#[test]
fn bridge_player_commands_never_reach_the_ui() {
    assert_eq!(
        to_ui_script(&Outbound::Player(PlayerCommand::Pause)),
        Ok(None)
    );
}

#[test]
fn bridge_shell_frames_have_shell_sender_and_exact_payloads() {
    let id = 7;
    let actions = [
        (TrayActionWire::ShowWindow, "showWindow"),
        (TrayActionWire::PlayPause, "playPause"),
        (TrayActionWire::Next, "next"),
        (TrayActionWire::Previous, "previous"),
        (TrayActionWire::ToggleShuffle, "toggleShuffle"),
        (TrayActionWire::CycleRepeat, "cycleRepeat"),
        (TrayActionWire::Quit, "quit"),
    ];
    let frames = [
        (
            encode_shell_activate(id).unwrap(),
            envelope("shell", "activate", json!({})),
        ),
        (
            encode_shell_window_closed(id).unwrap(),
            envelope("shell", "windowClosed", json!({})),
        ),
        (
            encode_shell_quit(id).unwrap(),
            envelope("shell", "quit", json!({})),
        ),
    ];
    for (bytes, expected) in frames
        .into_iter()
        .chain(actions.into_iter().map(|(action, wire)| {
            (
                encode_shell_tray_action(id, action).unwrap(),
                envelope("shell", "trayAction", json!({"action": wire})),
            )
        }))
    {
        assert_eq!(
            serde_json::from_slice::<Value>(bytes.get(4..).unwrap_or_default()).ok(),
            Some(expected)
        );
        assert!(matches!(decode(&bytes, Sender::Shell), Ok((7, _))));
        assert_eq!(
            decode(&bytes, Sender::Ui).unwrap_err(),
            IpcError::SenderMismatch
        );
    }
}

#[test]
fn a_gallery_theme_is_named_by_a_plain_id() {
    for op in ["installTheme", "removeTheme"] {
        let bytes = input(&envelope("ui", op, json!({"id":"harbor-2"})));
        assert!(matches!(
            decode(&bytes, Sender::Ui).unwrap().1,
            Inbound::InstallTheme { id } | Inbound::RemoveTheme { id } if id == "harbor-2"
        ));
        for id in ["", "..", "a/b", "a\\b", "Sea", &"a".repeat(41)] {
            let bytes = input(&envelope("ui", op, json!({ "id": id })));
            assert_eq!(
                decode(&bytes, Sender::Ui).unwrap_err(),
                IpcError::Bounds,
                "{id}"
            );
        }
    }
}

#[test]
fn folder_operations_decode_only_on_ui_and_require_the_exact_payload() {
    for (op, payload) in [
        ("addFolder", json!({})),
        ("removeFolder", json!({"index":15})),
        ("rescan", json!({})),
        ("clearArtCache", json!({})),
        ("requestThemes", json!({})),
        ("openThemesFolder", json!({})),
    ] {
        let bytes = input(&envelope("ui", op, payload.clone()));
        let (7, request) = decode(&bytes, Sender::Ui).unwrap() else {
            panic!("wrong envelope id")
        };
        assert!(matches!(
            (op, request),
            ("addFolder", Inbound::AddFolder)
                | ("removeFolder", Inbound::RemoveFolder { index: 15 })
                | ("rescan", Inbound::Rescan)
                | ("clearArtCache", Inbound::ClearArtCache)
                | ("requestThemes", Inbound::RequestThemes)
                | ("openThemesFolder", Inbound::OpenThemesFolder)
        ));
        for (channel, name) in [(Sender::Player, "player"), (Sender::Shell, "shell")] {
            let bytes = input(&envelope(name, op, payload.clone()));
            assert_eq!(decode(&bytes, channel).unwrap_err(), IpcError::NotAllowed);
        }
        let mut extra = payload;
        extra["path"] = json!("must not cross the wire");
        for malformed in [extra, json!(null), json!([])] {
            let bytes = input(&envelope("ui", op, malformed));
            assert_eq!(decode(&bytes, Sender::Ui).unwrap_err(), IpcError::Schema);
        }
    }
    for index in [16, 255, 256] {
        let bytes = input(&envelope("ui", "removeFolder", json!({"index":index})));
        assert_eq!(decode(&bytes, Sender::Ui).unwrap_err(), IpcError::Bounds);
    }
    let empty = BRIDGE_INIT_SCRIPT
        .split_once("const emptyOps = new Set([")
        .unwrap()
        .1
        .split_once("]);")
        .unwrap()
        .0;
    for name in [
        "addFolder",
        "rescan",
        "clearArtCache",
        "requestThemes",
        "openThemesFolder",
    ] {
        assert!(empty.contains(&format!("{name:?}")));
    }
    assert!(!empty.contains("\"removeFolder\""));
}

#[test]
fn paged_library_envelopes_have_the_exact_wire_shape() {
    let begin = Outbound::LibraryBegin {
        r#gen: 42,
        demo: false,
        counts: LibCounts {
            artists: 1,
            albums: 1,
            songs: 4,
            playlists: 0,
        },
    };
    let page = Outbound::LibraryPage {
        r#gen: 42,
        seq: 0,
        last: true,
        artists: vec![],
        albums: vec![],
        songs: vec![],
        playlists: vec![],
    };
    assert_eq!(
        serde_json::from_slice::<Value>(&encode(&begin).unwrap()[4..]).unwrap(),
        json!({"op":"libraryBegin","payload":{"gen":42,"demo":false,
            "counts":{"artists":1,"albums":1,"songs":4,"playlists":0}}})
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&encode(&page).unwrap()[4..]).unwrap(),
        json!({"op":"libraryPage","payload":{"gen":42,"seq":0,"last":true,
            "artists":[],"albums":[],"songs":[],"playlists":[]}})
    );
}

#[test]
fn bridge_js_ops_exactly_match_the_ui_allowlist() {
    let operations = BRIDGE_INIT_SCRIPT
        .split_once("const ops = [")
        .unwrap()
        .1
        .split_once("];")
        .unwrap()
        .0;
    let actual: Vec<_> = operations.split('"').skip(1).step_by(2).collect();
    let variants = [
        OpName::Search,
        OpName::LyricsSearch,
        OpName::AddSoundCloudLink,
        OpName::SoundCloudCover,
        OpName::PlayNext,
        OpName::PlayNextRun,
        OpName::AddToEnd,
        OpName::InsertBefore,
        OpName::AppendArtistTrack,
        OpName::AppendAutoplay,
        OpName::PlayNow,
        OpName::StartCollection,
        OpName::StartList,
        OpName::ExtendList,
        OpName::ResolveKeepQueue,
        OpName::Move,
        OpName::MoveTo,
        OpName::Remove,
        OpName::RemoveMany,
        OpName::ClearQueue,
        OpName::Jump,
        OpName::Next,
        OpName::Previous,
        OpName::TogglePlay,
        OpName::SeekPreview,
        OpName::SeekCommit,
        OpName::SeekCancel,
        OpName::SetShuffle,
        OpName::SetRepeat,
        OpName::Undo,
        OpName::RetryEntry,
        OpName::SkipUnavailable,
        OpName::SetVolume,
        OpName::SignOut,
        OpName::RequestDiagnostics,
        OpName::RequestLibrary,
        OpName::RequestSettings,
        OpName::RequestPlaylistGenre,
        OpName::SetPlaylistGenre,
        OpName::RequestLyricsOffset,
        OpName::SetLyricsOffset,
        OpName::SetSetting,
        OpName::SaveListenerData,
        OpName::SetSound,
        OpName::WindowTheme,
        OpName::WindowMode,
        OpName::WatchLevels,
        OpName::RequestLyrics,
        OpName::AddFolder,
        OpName::RemoveFolder,
        OpName::Rescan,
        OpName::ClearArtCache,
        OpName::RequestThemes,
        OpName::OpenThemesFolder,
        OpName::RequestThemeGallery,
        OpName::InstallTheme,
        OpName::RemoveTheme,
        OpName::AppleSignIn,
        OpName::AppleSignOut,
        OpName::AppleRetry,
        OpName::AppleSearch,
        OpName::AppleArtist,
        OpName::AppleArtistPlay,
        OpName::AppleArtistMotion,
        OpName::ArtistLook,
        OpName::ArtistLookMotion,
        OpName::AppleMix,
        OpName::AppleStation,
        OpName::AppleFavorite,
        OpName::AppleLibraryWrite,
        OpName::AppleBrowse,
        OpName::AppleHiResArt,
        OpName::AppleArtDemand,
        OpName::AppleArtMiss,
        OpName::ProviderSearch,
        OpName::ProviderSearchCatalog,
        OpName::ProviderLookup,
        OpName::ProviderArtist,
        OpName::ProviderCollection,
        OpName::ProviderArtistTracks,
        OpName::ProviderRelated,
        OpName::ProviderLibrary,
        OpName::ProviderHome,
        OpName::SetAddonEnabled,
        OpName::InstallAddon,
        OpName::UninstallAddon,
        OpName::AddonAccount,
        OpName::OpenAddonSignIn,
        OpName::CheckAddonUpdates,
        OpName::CheckForUpdate,
        OpName::DismissUpdate,
        OpName::OpenReleasePage,
        OpName::InstallUpdate,
        OpName::SoloistState,
        OpName::SoloistPick,
        OpName::SoloistKey,
        OpName::SoloistPair,
        OpName::SoloistCancel,
        OpName::SoloistRemove,
        OpName::SetUseSoloist,
        OpName::SoloistGuideClosed,
        OpName::OpenSoloistPage,
        OpName::PlayerReport,
        OpName::Authorized,
        OpName::AuthFailed,
        OpName::Activate,
        OpName::WindowClosed,
        OpName::Quit,
        OpName::TrayAction,
    ];
    let expected: std::collections::BTreeSet<_> = variants
        .into_iter()
        .filter(|&op| allowed(Sender::Ui, op))
        .map(|op| wire_name(&op))
        .collect();
    assert_eq!(actual.len(), expected.len());
    assert_eq!(
        actual
            .into_iter()
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>(),
        expected
    );
}

#[test]
fn playlist_genre_operations_accept_only_exact_ui_payloads() {
    let key = format!("apple:{}", "a".repeat(64));
    let read = |sender, payload| input(&envelope(sender, "requestPlaylistGenre", payload));
    let write = |payload| input(&envelope("ui", "setPlaylistGenre", payload));
    assert!(matches!(
        decode(&read("ui", json!({"key": key})), Sender::Ui),
        Ok((7, Inbound::RequestPlaylistGenre(saved_key))) if saved_key == key
    ));
    assert!(matches!(
        decode(&write(json!({"key": key, "genre": null})), Sender::Ui),
        Ok((7, Inbound::SetPlaylistGenre { key: saved_key, genre: None })) if saved_key == key
    ));
    assert_eq!(
        decode(&write(json!({"key": key})), Sender::Ui).unwrap_err(),
        IpcError::Schema
    );
    assert_eq!(
        decode(&read("shell", json!({"key": key})), Sender::Shell).unwrap_err(),
        IpcError::NotAllowed
    );
    assert_eq!(
        decode(&read("ui", json!({"key": "a".repeat(257)})), Sender::Ui).unwrap_err(),
        IpcError::Bounds
    );
}

#[test]
fn lyrics_offset_operations_accept_only_exact_ui_payloads() {
    let key = "spotify:0123456789abcdefABCDEF".to_owned();
    let read = |sender, payload| input(&envelope(sender, "requestLyricsOffset", payload));
    let write = |payload| input(&envelope("ui", "setLyricsOffset", payload));
    assert!(matches!(
        decode(&read("ui", json!({"key": key})), Sender::Ui),
        Ok((7, Inbound::RequestLyricsOffset(saved_key))) if saved_key == key
    ));
    assert!(matches!(
        decode(&write(json!({"key": key, "ms": -750})), Sender::Ui),
        Ok((7, Inbound::SetLyricsOffset { key: saved_key, ms: -750 })) if saved_key == key
    ));
    // Past the limit is still a whole number: the store limits it.
    assert!(matches!(
        decode(&write(json!({"key": key, "ms": 60_000})), Sender::Ui),
        Ok((7, Inbound::SetLyricsOffset { ms: 60_000, .. }))
    ));
    for bad in [
        json!({"key": key}),
        json!({"key": key, "ms": 0.5}),
        json!({"key": key, "ms": 250.0}),
        json!({"key": key, "ms": "250"}),
        json!({"key": key, "ms": null}),
        json!({"key": key, "ms": 3_000_000_000_i64}),
        json!({"key": key, "ms": 250, "extra": true}),
        json!({"key": 7, "ms": 250}),
    ] {
        assert_eq!(
            decode(&write(bad.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{bad}"
        );
    }
    assert_eq!(
        decode(&read("ui", json!({})), Sender::Ui).unwrap_err(),
        IpcError::Schema
    );
    assert_eq!(
        decode(&read("ui", json!({"key": "a".repeat(257)})), Sender::Ui).unwrap_err(),
        IpcError::Bounds
    );
    assert_eq!(
        decode(
            &write(json!({"key": "a".repeat(257), "ms": 250})),
            Sender::Ui
        )
        .unwrap_err(),
        IpcError::Bounds
    );
    assert_eq!(
        decode(&read("shell", json!({"key": key})), Sender::Shell).unwrap_err(),
        IpcError::NotAllowed
    );
    let reply = Outbound::LyricsOffset {
        key: key.clone(),
        ms: 500,
    };
    assert_eq!(
        serde_json::from_slice::<Value>(&encode(&reply).unwrap()[4..]).unwrap(),
        json!({"op": "lyricsOffset", "payload": {"key": key, "ms": 500}})
    );
}

#[test]
fn queue_append_move_remove_and_clear_decode_from_ui_only_with_exact_payloads() {
    use banana_core::{ids::EntryId, queue::MoveDirection};
    let track = json!({
        "identity": {"local": "l.00000000000000000000000000000001"},
        "title": "Added song",
        "artist": "Artist",
        "album": null,
        "durationMs": 180000,
        "libraryId": null
    });
    let run = |op: &str, payload: Value| decode(&input(&envelope("ui", op, payload)), Sender::Ui);

    let (_, message) = run("insertBefore", json!({"tracks":[track,track],"before":77})).unwrap();
    assert!(
        matches!(message, Inbound::Command(Command::InsertBefore { tracks, before: Some(id) }) if tracks.len()==2 && id.get()==77)
    );
    let mut forged = track.clone();
    forged["origin"] = json!("pick");
    assert_eq!(
        run("insertBefore", json!({"tracks":[track,forged]})).unwrap_err(),
        IpcError::Schema
    );
    let (_, message) = run("addToEnd", json!({"track": track.clone()})).unwrap();
    match message {
        Inbound::Command(Command::AddToEnd { track }) => {
            assert_eq!(track.title.as_str(), "Added song");
            assert_eq!(track.duration_ms, Some(180_000));
        }
        other => panic!("expected AddToEnd, got {other:?}"),
    }
    assert_eq!(
        run("addToEnd", json!({"track": track, "extra": 1})).unwrap_err(),
        IpcError::Schema
    );
    assert_eq!(run("addToEnd", json!({})).unwrap_err(), IpcError::Schema);
    let apple_track =
        json!({"identity": {"catalog": "123"}, "title": "Artist song", "artist": "Artist"});
    let (_, message) = run("appendArtistTrack", json!({"track": apple_track})).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::AppendArtistTrack { .. })
    ));
    assert_eq!(
        run(
            "appendArtistTrack",
            json!({"track": apple_track, "extra": true})
        )
        .unwrap_err(),
        IpcError::Schema
    );
    // A song Banana chose says whether it is a related one; without the field it is an Autoplay one.
    for (payload, expected) in [
        (json!({"track": track.clone()}), false),
        (json!({"track": track.clone(), "related": true}), true),
    ] {
        match run("appendAutoplay", payload).unwrap().1 {
            Inbound::Command(Command::AppendAutoplay { related, .. }) => {
                assert_eq!(related, expected)
            }
            other => panic!("expected AppendAutoplay, got {other:?}"),
        }
    }
    // A page cannot choose the core origin: AddToEnd carries only a track.
    let mut with_origin = json!({"track": track, "origin": "queued"});
    assert_eq!(
        run("addToEnd", with_origin.take()).unwrap_err(),
        IpcError::Schema
    );

    let (_, message) = run("move", json!({"entry": 7, "direction": "down"})).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::Move {
            entry,
            direction: MoveDirection::Down,
        }) if entry == EntryId::from_raw(7)
    ));
    assert_eq!(
        run("move", json!({"entry": 7, "direction": "sideways"})).unwrap_err(),
        IpcError::Schema
    );
    assert_eq!(
        run("move", json!({"entry": "7", "direction": "up"})).unwrap_err(),
        IpcError::Schema
    );

    // MoveTo is the drag reorder: one command, an optional `before` neighbour, nothing else.
    let (_, message) = run("moveTo", json!({"entry": 7, "before": 3})).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::MoveTo { entry, before: Some(before) })
            if entry == EntryId::from_raw(7) && before == EntryId::from_raw(3)
    ));
    let (_, message) = run("moveTo", json!({"entry": 7})).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::MoveTo { entry, before: None }) if entry == EntryId::from_raw(7)
    ));
    let (_, message) = run("moveTo", json!({"entry": 7, "before": null})).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::MoveTo { before: None, .. })
    ));
    for bad in [
        json!({}),
        json!({"before": 3}),
        json!({"entry": "7"}),
        json!({"entry": 7, "before": "3"}),
        json!({"entry": 7, "direction": "up"}),
        json!({"entry": 7, "before": 3, "extra": 1}),
    ] {
        assert_eq!(run("moveTo", bad).unwrap_err(), IpcError::Schema);
    }

    let (_, message) = run("remove", json!({"entry": 9})).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::Remove { entry }) if entry == EntryId::from_raw(9)
    ));
    assert_eq!(
        run("remove", json!({"entry": 9, "extra": true})).unwrap_err(),
        IpcError::Schema
    );

    let (_, message) = run("removeMany", json!({"entries": [7, 9]})).unwrap();
    assert!(matches!(
        message,
        Inbound::Command(Command::RemoveMany { entries })
            if entries == [EntryId::from_raw(7), EntryId::from_raw(9)]
    ));
    for bad in [
        json!({}),
        json!({"entries":[7,"9"]}),
        json!({"entries":[7,9],"extra":true}),
    ] {
        assert_eq!(run("removeMany", bad).unwrap_err(), IpcError::Schema);
    }

    for payload in [json!({}), Value::Null] {
        let (_, message) = run("clearQueue", payload).unwrap();
        assert!(matches!(message, Inbound::Command(Command::ClearQueue)));
    }
    assert_eq!(
        run("clearQueue", json!({"entry": 1})).unwrap_err(),
        IpcError::Schema
    );

    for (sender, name) in [(Sender::Player, "player"), (Sender::Shell, "shell")] {
        for (op, payload) in [
            ("addToEnd", json!({"track": track})),
            ("appendArtistTrack", json!({"track": apple_track})),
            ("move", json!({"entry": 7, "direction": "up"})),
            ("remove", json!({"entry": 7})),
            ("removeMany", json!({"entries": [7, 9]})),
            ("clearQueue", json!({})),
        ] {
            let bytes = input(&envelope(name, op, payload));
            assert_eq!(decode(&bytes, sender).unwrap_err(), IpcError::NotAllowed);
        }
    }
}

#[test]
fn bridge_player_configure_keeps_exact_wire_bytes() {
    let token = Secret::new("quoted\"\\token".into());
    let body = br#"{"op":"configure","payload":{"developerToken":"quoted\"\\token"}}"#;
    assert_eq!(encode_player_configure(&token), frame(body));
}

#[test]
fn request_library_accepts_only_ui_and_an_empty_payload() {
    let request = |sender, payload| input(&envelope(sender, "requestLibrary", payload));
    for payload in [json!({}), Value::Null] {
        assert!(matches!(
            decode(&request("ui", payload), Sender::Ui),
            Ok((7, Inbound::RequestLibrary))
        ));
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(&request(name, json!({})), sender).unwrap_err(),
            IpcError::NotAllowed
        );
    }
    for payload in [json!({"extra": true}), json!([]), json!("")] {
        assert_eq!(
            decode(&request("ui", payload), Sender::Ui).unwrap_err(),
            IpcError::Schema
        );
    }

    let empty_ops = BRIDGE_INIT_SCRIPT
        .split_once("const emptyOps = new Set([")
        .unwrap()
        .1
        .split_once("]);")
        .unwrap()
        .0;
    assert!(empty_ops.contains("\"requestLibrary\""));
}

#[test]
fn request_settings_accepts_only_ui_and_an_empty_payload() {
    let request = |sender, payload| input(&envelope(sender, "requestSettings", payload));
    for payload in [json!({}), Value::Null] {
        assert!(matches!(
            decode(&request("ui", payload), Sender::Ui),
            Ok((7, Inbound::RequestSettings))
        ));
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(&request(name, json!({})), sender).unwrap_err(),
            IpcError::NotAllowed
        );
    }
    for payload in [json!({"extra": true}), json!([]), json!("")] {
        assert_eq!(
            decode(&request("ui", payload), Sender::Ui).unwrap_err(),
            IpcError::Schema
        );
    }

    let bridge_ops = |marker: &str| {
        BRIDGE_INIT_SCRIPT
            .split_once(marker)
            .unwrap()
            .1
            .split_once(']')
            .unwrap()
            .0
            .to_owned()
    };
    assert!(bridge_ops("const emptyOps = new Set([").contains("\"requestSettings\""));
    assert!(!bridge_ops("const emptyOps = new Set([").contains("\"setSetting\""));
    let ops = bridge_ops("const ops = [");
    assert!(ops.contains("\"requestSettings\"") && ops.contains("\"setSetting\""));
}

#[test]
fn output_selection_is_a_bounded_ui_setting() {
    let frame = |value| {
        input(&envelope(
            "ui",
            "setSetting",
            json!({"key": "outputDevice", "value": value}),
        ))
    };
    assert!(
        matches!(decode(&frame("wasapi:headphones"), Sender::Ui), Ok((7, Inbound::SelectOutputDevice(Some(id)))) if id == "wasapi:headphones")
    );
    assert!(matches!(
        decode(&frame(""), Sender::Ui),
        Ok((7, Inbound::SelectOutputDevice(None)))
    ));
    assert_eq!(
        decode(&frame(&"x".repeat(513)), Sender::Ui).unwrap_err(),
        IpcError::Bounds
    );
}

#[test]
fn output_quality_choices_decode_with_their_own_values_only() {
    use banana_core::sound::{BitDepthChoice, ResamplerQuality, SampleRateChoice};
    let frame = |key: &str, value: serde_json::Value| {
        input(&envelope(
            "ui",
            "setSetting",
            json!({"key": key, "value": value}),
        ))
    };
    let decoded = |key, value| decode(&frame(key, value), Sender::Ui).map(|(_, inbound)| inbound);
    assert!(matches!(
        decoded("exclusive", json!(true)),
        Ok(Inbound::SetOutputQuality(OutputQualityChange::Exclusive(
            true
        )))
    ));
    assert!(matches!(
        decoded("sampleRate", json!("source")),
        Ok(Inbound::SetOutputQuality(OutputQualityChange::SampleRate(
            SampleRateChoice::Source
        )))
    ));
    assert!(matches!(
        decoded("sampleRate", json!("192000")),
        Ok(Inbound::SetOutputQuality(OutputQualityChange::SampleRate(
            SampleRateChoice::Hz192000
        )))
    ));
    assert!(matches!(
        decoded("bitDepth", json!("32f")),
        Ok(Inbound::SetOutputQuality(OutputQualityChange::BitDepth(
            BitDepthChoice::Float32
        )))
    ));
    assert!(matches!(
        decoded("resampler", json!("best")),
        Ok(Inbound::SetOutputQuality(OutputQualityChange::Resampler(
            ResamplerQuality::Best
        )))
    ));
    assert_eq!(
        decoded("exclusive", json!("yes")).err(),
        Some(IpcError::Schema)
    );
    assert_eq!(
        decoded("sampleRate", json!(44100)).err(),
        Some(IpcError::Bounds)
    );
    assert_eq!(
        decoded("sampleRate", json!("22050")).err(),
        Some(IpcError::Bounds)
    );
    assert_eq!(
        decoded("bitDepth", json!("8")).err(),
        Some(IpcError::Bounds)
    );
    assert_eq!(
        decoded("resampler", json!("max")).err(),
        Some(IpcError::Bounds)
    );
    assert!(
        decode(
            &input(&envelope(
                "ui",
                "setSetting",
                json!({"key": "exclusive", "value": true, "extra": 1})
            )),
            Sender::Ui
        )
        .is_err()
    );
}

#[test]
fn a_discord_card_change_names_only_known_choices() {
    use banana_core::discord::{CardTime, DiscordCard, OpenSongIn, SmallImage};
    let decoded = |value: serde_json::Value| {
        let payload = json!({"key": "discordCard", "value": value});
        decode(&input(&envelope("ui", "setSetting", payload)), Sender::Ui)
            .map(|(_, inbound)| inbound)
    };
    let Ok(Inbound::SetDiscordCard(change)) =
        decoded(json!({"smallImage": "artist", "time": "passed", "openSongIn": "soundcloud"}))
    else {
        panic!("a card change");
    };
    // What the change does not name stays as it was.
    let before = DiscordCard {
        cover: false,
        ..DiscordCard::default()
    };
    assert_eq!(
        change.applied_to(before),
        DiscordCard {
            small_image: SmallImage::Artist,
            time: CardTime::Passed,
            open_song_in: OpenSongIn::Soundcloud,
            ..before
        }
    );
    for refused in [
        json!({"smallImage": "https://evil.test/a.png"}),
        json!({"time": 1}),
        json!({"time": "left"}),
        json!({"cover": "yes"}),
        json!({"order": "songSongSong"}),
        json!({"unknown": true}),
        json!(true),
    ] {
        assert!(decoded(refused.clone()).is_err(), "{refused}");
    }
}

#[test]
fn an_artist_page_home_asks_for_by_itself_says_so_and_nothing_else_rides_along() {
    let decoded = |payload: serde_json::Value| {
        decode(
            &input(&envelope("ui", "providerArtist", payload)),
            Sender::Ui,
        )
        .map(|(_, inbound)| inbound)
    };
    let artist = "spotify:artist:4Z8W4fKeB5YxbusRsdQVPb";
    for (payload, shelf) in [
        (json!({"source": "spotify", "ref": artist}), false),
        (
            json!({"source": "spotify", "ref": artist, "shelf": true}),
            true,
        ),
        (
            json!({"source": "spotify", "ref": artist, "shelf": false}),
            false,
        ),
    ] {
        assert!(
            matches!(
                decoded(payload.clone()),
                Ok(Inbound::ProviderArtist { shelf: got, .. }) if got == shelf
            ),
            "{payload}"
        );
    }
    for refused in [
        json!({"source": "spotify", "ref": artist, "shelf": "yes"}),
        json!({"source": "spotify", "ref": artist, "home": true}),
    ] {
        assert!(decoded(refused.clone()).is_err(), "{refused}");
    }
}

#[test]
fn set_setting_decodes_only_the_shell_keys_from_the_ui() {
    let set = |sender, payload| input(&envelope(sender, "setSetting", payload));
    for (key, wire) in [
        (SettingKey::KeepInTray, "keepInTray"),
        (SettingKey::MediaKeys, "mediaKeys"),
        (SettingKey::Resume, "resume"),
        (SettingKey::OpenAtStartup, "openAtStartup"),
        (SettingKey::PreferEmbedded, "preferEmbedded"),
        (SettingKey::WatchFolders, "watchFolders"),
        (SettingKey::OnlineLyrics, "onlineLyrics"),
    ] {
        for value in [true, false] {
            match decode(&set("ui", json!({"key": wire, "value": value})), Sender::Ui) {
                Ok((7, Inbound::SetSetting { key: k, value: v })) => {
                    assert_eq!((k, v), (key, value));
                }
                other => panic!("{wire}: {other:?}"),
            }
        }
    }
    // Locked and unknown keys, in any spelling, are a schema error.
    for key in [
        "OpenAtStartup",
        "open_at_startup",
        "auto_update",
        "volume",
        "KeepInTray",
        "keep_in_tray",
        "",
    ] {
        assert_eq!(
            decode(&set("ui", json!({"key": key, "value": true})), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{key:?}"
        );
    }
    // Wrong value types, missing fields and extra fields too.
    for payload in [
        json!({"key": "keepInTray", "value": 1}),
        json!({"key": "keepInTray", "value": "true"}),
        json!({"key": "keepInTray", "value": null}),
        json!({"key": "keepInTray"}),
        json!({"value": true}),
        json!({"key": "keepInTray", "value": true, "extra": 1}),
        json!({}),
        json!([]),
        Value::Null,
    ] {
        assert_eq!(
            decode(&set("ui", payload.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{payload}"
        );
    }
    // Player and Shell never change settings.
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(
                &set(name, json!({"key": "keepInTray", "value": false})),
                sender
            )
            .unwrap_err(),
            IpcError::NotAllowed
        );
    }
}

#[test]
fn watch_levels_accepts_only_one_boolean_from_the_ui() {
    let set = |sender, payload| input(&envelope(sender, "watchLevels", payload));
    for on in [true, false] {
        assert!(matches!(
            decode(&set("ui", json!({"on": on})), Sender::Ui),
            Ok((7, Inbound::WatchLevels { on: o })) if o == on
        ));
    }
    for payload in [
        json!({}),
        json!({"on": 1}),
        json!({"on": "true"}),
        json!({"on": true, "extra": 1}),
        json!([]),
        Value::Null,
    ] {
        assert_eq!(
            decode(&set("ui", payload.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{payload}"
        );
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert!(
            decode(&set(name, json!({"on": true})), sender).is_err(),
            "{name}"
        );
    }
}

#[test]
fn request_lyrics_accepts_one_entry_id_from_the_ui() {
    use banana_core::ids::EntryId;
    let set = |sender, payload| input(&envelope(sender, "requestLyrics", payload));
    assert!(matches!(
        decode(&set("ui", json!({"entry": 7})), Sender::Ui),
        Ok((7, Inbound::RequestLyrics { entry })) if entry == EntryId::from_raw(7)
    ));
    for payload in [
        json!({}),
        json!({"entry": "7"}),
        json!({"entry": -1}),
        json!({"entry": 7, "extra": 1}),
        Value::Null,
    ] {
        assert_eq!(
            decode(&set("ui", payload.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{payload}"
        );
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert!(
            decode(&set(name, json!({"entry": 7})), sender).is_err(),
            "{name}"
        );
    }
}

#[test]
fn lyrics_reach_the_page_escaped() {
    use banana_core::ids::EntryId;
    use banana_core::lyrics::{Lyrics, LyricsSource, parse};
    let lyrics = Lyrics {
        source: LyricsSource::File,
        text: parse("[00:01.00]<b>one</b> & two").unwrap(),
    };
    let message = Outbound::Lyrics {
        entry: EntryId::from_raw(7),
        lyrics: Some(lyrics),
        online: None,
    };
    let script = to_ui_script(&message).unwrap().unwrap();
    assert_eq!(
        script,
        r#"window.__bananaReceive({"op":"lyrics","payload":{"entry":7,"lyrics":{"source":"file","synced":[{"atMs":1000,"text":"\u003cb\u003eone\u003c/b\u003e \u0026 two"}]}}});"#
    );
    let none = Outbound::Lyrics {
        entry: EntryId::from_raw(8),
        lyrics: None,
        online: None,
    };
    assert_eq!(
        to_ui_script(&none).unwrap().unwrap(),
        r#"window.__bananaReceive({"op":"lyrics","payload":{"entry":8,"lyrics":null}});"#
    );
    let searching = Outbound::Lyrics {
        entry: EntryId::from_raw(9),
        lyrics: None,
        online: Some(crate::LyricsOnline::Searching),
    };
    assert_eq!(
        to_ui_script(&searching).unwrap().unwrap(),
        r#"window.__bananaReceive({"op":"lyrics","payload":{"entry":9,"lyrics":null,"online":"searching"}});"#
    );
}

#[test]
fn window_mode_accepts_only_the_two_booleans_from_the_ui() {
    let set = |sender, payload| input(&envelope(sender, "windowMode", payload));
    for (mini, on_top) in [(true, true), (true, false), (false, false), (false, true)] {
        assert!(matches!(
            decode(&set("ui", json!({"mini": mini, "onTop": on_top})), Sender::Ui),
            Ok((7, Inbound::WindowMode { mini: m, on_top: t })) if m == mini && t == on_top
        ));
    }
    for payload in [
        json!({}),
        json!({"mini": true}),
        json!({"onTop": true}),
        json!({"mini": 1, "onTop": true}),
        json!({"mini": true, "onTop": "yes"}),
        json!({"mini": true, "onTop": true, "extra": 1}),
        json!({"mini": true, "on_top": true}),
        json!([]),
        Value::Null,
    ] {
        assert_eq!(
            decode(&set("ui", payload.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{payload}"
        );
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(&set(name, json!({"mini": true, "onTop": true})), sender).unwrap_err(),
            IpcError::NotAllowed
        );
    }
}

#[test]
fn listener_data_parts_are_bounded_and_come_from_the_ui_only() {
    let send = |sender, payload| input(&envelope(sender, "saveListenerData", payload));
    let good = json!({"save": 3, "part": 1, "parts": 2, "text": "{}"});
    let (_, message) = decode(&send("ui", good.clone()), Sender::Ui).unwrap();
    // The text is the listener's own, so it never reaches a log line.
    assert_eq!(
        format!("{message:?}"),
        "SaveListenerData { part: 1, text_len: 2 }"
    );
    assert!(matches!(
        message,
        Inbound::SaveListenerData(part) if (part.save, part.part, part.parts) == (3, 1, 2)
    ));
    for (key, value, error) in [
        ("save", json!(0), IpcError::Bounds),
        ("part", json!(2), IpcError::Bounds),
        (
            "parts",
            json!(crate::MAX_LISTENER_PARTS + 1),
            IpcError::Bounds,
        ),
        ("text", json!({}), IpcError::Schema),
        ("extra", json!(1), IpcError::Schema),
    ] {
        let mut payload = good.clone();
        payload[key] = value;
        assert_eq!(
            decode(&send("ui", payload), Sender::Ui).unwrap_err(),
            error,
            "{key}"
        );
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(&send(name, good.clone()), sender).unwrap_err(),
            IpcError::NotAllowed
        );
    }
}

#[test]
fn window_theme_accepts_only_a_boolean_light_flag_from_the_ui() {
    let set = |sender, payload| input(&envelope(sender, "windowTheme", payload));
    for light in [true, false] {
        assert!(matches!(
            decode(&set("ui", json!({"light": light})), Sender::Ui),
            Ok((7, Inbound::WindowTheme { light: got })) if got == light
        ));
    }
    for payload in [
        json!({}),
        json!({"light": 1}),
        json!({"light": "true"}),
        json!({"light": null}),
        json!({"light": true, "extra": 1}),
        json!([]),
        Value::Null,
    ] {
        assert_eq!(
            decode(&set("ui", payload.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{payload}"
        );
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(&set(name, json!({"light": true})), sender).unwrap_err(),
            IpcError::NotAllowed
        );
    }
}

fn quiet_sound() -> SoundSnapshot {
    SoundSnapshot {
        available: false,
        fades: false,
        lock: None,
        eq_on: false,
        preset: banana_core::sound::EqPreset::Flat,
        steps: [0; 10],
        custom: [0; 10],
        apple_eq: banana_core::sound::AppleEqualizer::Ask,
        normalization: banana_core::sound::Normalization::Off,
        crossfade: false,
        crossfade_secs: 6,
        loudness: banana_core::sound::Loudness::default(),
        bands: banana_core::sound::BAND_HZ,
    }
}

#[test]
fn sound_serializes_the_lock_the_preset_and_where_the_loudness_comes_from() {
    use banana_core::sound::{EqPreset, Loudness, LoudnessSource, Normalization};
    let sound = SoundSnapshot {
        available: true,
        fades: true,
        lock: Some(SoundLock::SoundCloud),
        eq_on: true,
        preset: EqPreset::BassBoost,
        steps: EqPreset::BassBoost.steps().unwrap(),
        custom: [1, 0, 0, 0, 0, 0, 0, 0, 0, -1],
        normalization: Normalization::Album,
        loudness: Loudness {
            source: LoudnessSource::SoundCheck,
            album_fallback: true,
        },
        ..quiet_sound()
    };
    let value = serde_json::to_value(&sound).unwrap();
    assert_eq!(value["fades"], true);
    assert_eq!(value["lock"], "soundCloud");
    assert_eq!(value["preset"], "bassBoost");
    assert_eq!(value["steps"], json!([12, 10, 8, 5, 2, 0, 0, 0, 0, 0]));
    assert_eq!(value["normalization"], "album");
    assert_eq!(value["appleEq"], "ask");
    assert_eq!(value["crossfade"], false);
    assert_eq!(value["crossfadeSecs"], 6);
    assert_eq!(
        value["loudness"],
        json!({"source": "soundCheck", "albumFallback": true})
    );
    assert_eq!(
        serde_json::to_value(SoundLock::Apple).unwrap(),
        json!("apple")
    );
}

#[test]
fn set_sound_decodes_from_the_page_only_and_each_field_is_optional() {
    use banana_core::sound::{EqPreset, Normalization};
    let send = |payload: Value, channel: &str, sender: Sender| {
        decode(&input(&envelope(channel, "setSound", payload)), sender)
    };
    let (_, message) = send(json!({}), "ui", Sender::Ui).unwrap();
    assert!(matches!(message, Inbound::SetSound(change) if change == SoundChange::default()));

    let (_, message) = send(
        json!({"eqOn": true, "preset": "custom", "custom": [1,2,3,4,5,6,7,8,9,-24], "normalization": "track"}),
        "ui",
        Sender::Ui,
    )
    .unwrap();
    let Inbound::SetSound(change) = message else {
        panic!("not a sound change");
    };
    assert_eq!(change.eq_on, Some(true));
    assert_eq!(change.preset, Some(EqPreset::Custom));
    assert_eq!(change.custom, Some([1, 2, 3, 4, 5, 6, 7, 8, 9, -24]));
    assert_eq!(change.normalization, Some(Normalization::Track));

    let (_, message) = send(
        json!({"crossfade": true, "crossfadeSecs": 12}),
        "ui",
        Sender::Ui,
    )
    .unwrap();
    assert!(matches!(
        message,
        Inbound::SetSound(c) if c.crossfade == Some(true) && c.crossfade_secs == Some(12) && c.eq_on.is_none()
    ));

    let (_, message) = send(json!({"preset": "trebleBoost"}), "ui", Sender::Ui).unwrap();
    assert!(
        matches!(message, Inbound::SetSound(c) if c.preset == Some(EqPreset::TrebleBoost) && c.eq_on.is_none())
    );

    for sender in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            send(json!({"eqOn": true}), sender.0, sender.1).unwrap_err(),
            IpcError::NotAllowed
        );
    }
}

#[test]
fn set_sound_refuses_unknown_fields_wrong_types_and_curves_out_of_range() {
    let send = |payload: Value| decode(&input(&envelope("ui", "setSound", payload)), Sender::Ui);
    for payload in [
        json!({"eqOn": "yes"}),
        json!({"preset": "surround"}),
        json!({"normalization": "loud"}),
        json!({"normalization": 1}),
        json!({"crossfade": "on"}),
        json!({"crossfadeSecs": "six"}),
        json!({"crossfadeSecs": -1}),
        json!({"custom": [0, 0, 0]}),
        json!({"custom": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]}),
        json!({"custom": [0, 0, 0, 0, 0, 0, 0, 0, 0, "x"]}),
        json!({"custom": [0, 0, 0, 0, 0, 0, 0, 0, 0, 300]}),
        json!({"gain": 3}),
        json!({"eqOn": true, "extra": null}),
    ] {
        assert_eq!(
            send(payload.clone()).unwrap_err(),
            IpcError::Schema,
            "{payload}"
        );
    }
    for payload in [
        json!({"crossfadeSecs": 0}),
        json!({"crossfadeSecs": 13}),
        json!({"crossfadeSecs": 255}),
        json!({"custom": [25, 0, 0, 0, 0, 0, 0, 0, 0, 0]}),
        json!({"custom": [0, 0, 0, 0, 0, 0, 0, 0, 0, -25]}),
        json!({"custom": [0, 0, 0, 0, 0, 0, 0, 0, 0, 127]}),
    ] {
        assert_eq!(
            send(payload.clone()).unwrap_err(),
            IpcError::Bounds,
            "{payload}"
        );
    }
    assert!(send(json!({"custom": [24, -24, 0, 0, 0, 0, 0, 0, 0, 0]})).is_ok());
}

#[test]
fn settings_serialize_to_the_agreed_json() {
    let snapshot = SettingsSnapshot {
        audio_output: None,
        mode: LibMode::Demo,
        keep_in_tray: true,
        media_keys: true,
        resume: true,
        open_at_startup: false,
        prefer_embedded: true,
        watch_folders: false,
        discord: false,
        discord_card: banana_core::discord::DiscordCard::default(),
        online_lyrics: false,
        auto_update: false,
        spotify_library: false,
        soundcloud_home: false,
        soundcloud_home_hidden: false,
        apple_artist_look: None,
        volume: 70,
        muted: false,
        locked: LOCKED_SETTINGS.to_vec(),
        folders: Vec::new(),
        missing: Vec::new(),
        scan: ScanStatus::Idle {
            songs: 0,
            skipped: Skipped::default(),
        },
        library_rev: 0,
        sound: quiet_sound(),
    };
    // Apple's artist look: left out without the feature, `null` until the listener answers.
    for (look, text) in [
        (Some(None), r#""appleArtistLook":null"#),
        (Some(Some(true)), r#""appleArtistLook":true"#),
    ] {
        let asked = SettingsSnapshot {
            apple_artist_look: look,
            ..snapshot.clone()
        };
        let frame = encode(&Outbound::Settings(asked)).unwrap();
        assert!(std::str::from_utf8(&frame[4..]).unwrap().contains(text));
    }
    let frame = encode(&Outbound::Settings(snapshot.clone())).unwrap();
    let body = std::str::from_utf8(&frame[4..]).unwrap();
    assert_eq!(
        body,
        r#"{"op":"settings","payload":{"mode":"demo","keepInTray":true,"mediaKeys":true,"resume":true,"openAtStartup":false,"preferEmbedded":true,"watchFolders":false,"discord":false,"discordCard":{"smallImage":"logo","time":"bar","order":"songArtistAlbum","memberName":"song","whenPaused":"show","cover":true,"bananaButton":true,"songButton":true,"openSongIn":"match","liveLyrics":false},"onlineLyrics":false,"autoUpdate":false,"spotifyLibrary":false,"soundcloudHome":false,"soundcloudHomeHidden":false,"volume":70,"muted":false,"locked":["openAtStartup","discord","autoUpdate"],"folders":[],"scan":{"state":"idle","songs":0,"skipped":{"unsupported":0,"unreadable":0,"overCap":0}},"libraryRev":0,"sound":{"available":false,"fades":false,"lock":null,"eqOn":false,"preset":"flat","steps":[0,0,0,0,0,0,0,0,0,0],"custom":[0,0,0,0,0,0,0,0,0,0],"appleEq":"ask","normalization":"off","crossfade":false,"crossfadeSecs":6,"loudness":{"source":"idle","albumFallback":false},"bands":[31,62,125,250,500,1000,2000,4000,8000,16000]}}}"#
    );

    let local = SettingsSnapshot {
        audio_output: None,
        mode: LibMode::Local,
        keep_in_tray: false,
        media_keys: false,
        volume: 36,
        muted: true,
        folders: vec![banana_core::track::PlainText::sanitize("D:\\Music")],
        scan: ScanStatus::Scanning { found: 12 },
        ..snapshot.clone()
    };
    let value = serde_json::to_value(Outbound::Settings(local)).unwrap();
    assert_eq!(value["payload"]["mode"], "local");
    assert_eq!(value["payload"]["volume"], 36);
    assert_eq!(value["payload"]["muted"], true);
    assert_eq!(value["payload"]["folders"], json!(["D:\\Music"]));
    assert_eq!(
        value["payload"]["scan"],
        json!({"state": "scanning", "found": 12})
    );
    let failed = ScanStatus::Failed;
    assert_eq!(
        serde_json::to_value(failed).unwrap(),
        json!({"state": "failed"})
    );
    let idle = ScanStatus::Idle {
        songs: 7,
        skipped: Skipped {
            unsupported: 1,
            unreadable: 2,
            over_cap: 3,
        },
    };
    assert_eq!(
        serde_json::to_value(idle).unwrap(),
        json!({"state": "idle", "songs": 7, "skipped": {"unsupported": 1, "unreadable": 2, "overCap": 3}})
    );
    assert_eq!(
        serde_json::to_value(Outbound::SettingsSaveFailed).unwrap(),
        json!({"op": "settingsSaveFailed"})
    );
    assert_eq!(
        serde_json::to_value(Outbound::SettingsReset).unwrap(),
        json!({"op": "settingsReset"})
    );
    assert_eq!(
        serde_json::to_value(Outbound::DiscordPreview(json!({"playing": {"type": 2}}))).unwrap(),
        json!({"op": "discordPreview", "payload": {"playing": {"type": 2}}})
    );
    assert_eq!(
        serde_json::to_value(Outbound::DiscordPreview(serde_json::Value::Null)).unwrap(),
        json!({"op": "discordPreview", "payload": null})
    );
}

#[test]
fn page_player_reports_cannot_claim_widget_duration_or_credit() {
    for payload in [
        // Well-formed reports (fields keep their Rust names), refused by kind.
        json!({"type": "crossfade", "entry": 1, "duration_ms": 1000}),
        json!({"type": "pausedElsewhere", "entry": 1, "position_ms": 1000}),
        json!({"type": "duration", "entry": 1, "duration_ms": 1000}),
        json!({
            "type": "sound", "entry": 1, "title": "Spoofed", "uploader": "Someone else",
            "permalink": "https://soundcloud.com/someone/else"
        }),
    ] {
        assert_eq!(
            decode(
                &input(&envelope("player", "playerReport", payload)),
                Sender::Player
            )
            .unwrap_err(),
            IpcError::NotAllowed
        );
    }
}

#[test]
fn soundcloud_link_accepts_only_ui_with_a_public_permalink() {
    let request = |sender, payload| input(&envelope(sender, "addSoundCloudLink", payload));
    let good = json!({"permalink": "https://www.soundcloud.com/artist/sets/playlist/"});
    assert!(matches!(
        decode(&request("ui", good.clone()), Sender::Ui),
        Ok((_, Inbound::AddSoundCloudLink(link, SoundCloudPlacement::Next)))
            if link.as_str() == "https://soundcloud.com/artist/sets/playlist"
    ));
    // Where the track goes is the page's choice; anything but next, end or now is refused.
    for (name, placement) in [
        ("next", SoundCloudPlacement::Next),
        ("end", SoundCloudPlacement::End),
        ("now", SoundCloudPlacement::Now),
    ] {
        let payload =
            json!({"permalink": "https://soundcloud.com/artist/track", "placement": name});
        assert!(matches!(
            decode(&request("ui", payload), Sender::Ui),
            Ok((_, Inbound::AddSoundCloudLink(_, got))) if got == placement
        ));
    }
    assert_eq!(
        decode(
            &request(
                "ui",
                json!({"permalink": "https://soundcloud.com/artist/track", "placement": "front"})
            ),
            Sender::Ui
        )
        .unwrap_err(),
        IpcError::Schema
    );
    assert_eq!(
        decode(&request("shell", good), Sender::Shell).unwrap_err(),
        IpcError::NotAllowed
    );
    for invalid in [
        json!({"permalink": "https://example.com/artist/track"}),
        json!({"permalink": "https://soundcloud.com/artist/track", "title": "spoofed"}),
    ] {
        assert_eq!(
            decode(&request("ui", invalid), Sender::Ui).unwrap_err(),
            IpcError::Schema
        );
    }
}

#[test]
fn apple_messages_decode_only_from_the_ui_with_bounded_payloads() {
    let request = |sender, op, payload| input(&envelope(sender, op, payload));
    assert!(matches!(
        decode(
            &request("ui", "appleSignIn", json!({"click": 42})),
            Sender::Ui
        ),
        Ok((7, Inbound::AppleSignIn { click: 42 }))
    ));
    assert!(matches!(
        decode(&request("ui", "appleSignOut", json!({})), Sender::Ui),
        Ok((7, Inbound::AppleSignOut))
    ));
    assert!(matches!(
        decode(&request("ui", "appleRetry", json!({})), Sender::Ui),
        Ok((7, Inbound::AppleRetry))
    ));
    assert!(matches!(
        decode(&request("ui", "appleSearch", json!({"query": "song"})), Sender::Ui),
        Ok((7, Inbound::AppleSearch { query })) if query == "song"
    ));
    assert!(matches!(
        decode(&request("ui", "appleArtist", json!({"artist": "5765.a_b-c"})), Sender::Ui),
        Ok((7, Inbound::AppleArtist { artist })) if artist.as_str() == "5765.a_b-c"
    ));
    // The motion header names an artist, or nothing when the page leaves it.
    assert!(matches!(
        decode(&request("ui", "appleArtistMotion", json!({"artist": "5765", "wide": true})), Sender::Ui),
        Ok((7, Inbound::AppleArtistMotion { artist: Some(artist), wide: true, still: false })) if artist.as_str() == "5765"
    ));
    assert!(matches!(
        decode(
            &request(
                "ui",
                "appleArtistMotion",
                json!({"wide": false, "still": false})
            ),
            Sender::Ui
        ),
        Ok((7, Inbound::AppleArtistMotion { artist: None, .. }))
    ));
    for bad in [
        json!({"artist": "../x"}),
        json!({"url": "https://mvod.itunes.apple.com/a"}),
    ] {
        assert!(
            decode(&request("ui", "appleArtistMotion", bad.clone()), Sender::Ui).is_err(),
            "{bad}"
        );
    }

    // The look of a Spotify or SoundCloud artist page names the service's artist within bounds.
    let look = |payload: Value| decode(&request("ui", "artistLook", payload), Sender::Ui);
    let spotify = json!({"source": "spotify", "artist": "spotify:artist:00FQb4jTyendYWaN8pK0wa",
        "name": "Lana Del Rey", "songs": [{"title": "Summertime Sadness", "durationMs": 265000}, {"title": "Video Games"}]});
    let Ok((7, Inbound::ArtistLook(ask))) = look(spotify.clone()) else {
        panic!("a Spotify look");
    };
    assert_eq!(
        (ask.source, ask.songs.len(), ask.verified),
        (LookSource::Spotify, 2, false)
    );
    assert_eq!(ask.songs[0].duration_ms, Some(265_000));
    // Names stay out of logs.
    assert!(!format!("{:?}", Inbound::ArtistLook(ask)).contains("Lana"));
    let soundcloud = json!({"source": "soundcloud", "artist": "https://soundcloud.com/lana-del-rey",
        "name": "Lana Del Rey", "verified": true});
    assert!(matches!(look(soundcloud), Ok((7, Inbound::ArtistLook(ask))) if ask.verified));

    let with = |key: &str, value: Value| {
        let mut payload = spotify.clone();
        payload[key] = value;
        payload
    };
    let many: Vec<Value> = (0..=MAX_LOOK_SONGS)
        .map(|n| json!({"title": format!("Song {n}")}))
        .collect();
    for bad in [
        with("source", json!("apple")),
        with("artist", json!("spotify:artist:short")),
        with("artist", json!("https://soundcloud.com/lana-del-rey")),
        with("artist", json!("spotify:artist:00FQb4jTyendYWaN8pK0w/")),
        with("name", json!(" ")),
        with("name", json!("x".repeat(MAX_LOOK_TEXT + 1))),
        with("name", json!("Lana\nDel Rey")),
        with("songs", Value::Array(many)),
        with("songs", json!([{"title": ""}])),
        with("songs", json!([{"title": "A", "durationMs": 0}])),
        with("url", json!("https://amp-api.music.apple.com/")),
        json!({"source": "soundcloud", "artist": "https://soundcloud.com/a/sets/b", "name": "A"}),
        json!({"source": "soundcloud", "artist": "https://soundcloud.com.example.test/a", "name": "A"}),
    ] {
        assert!(look(bad.clone()).is_err(), "{bad}");
    }

    assert!(matches!(
        decode(
            &request(
                "ui",
                "artistLookMotion",
                json!({"request": 5, "wide": true})
            ),
            Sender::Ui
        ),
        Ok((
            7,
            Inbound::ArtistLookMotion {
                look: Some(5),
                wide: true,
                still: false
            }
        ))
    ));
    assert!(matches!(
        decode(&request("ui", "artistLookMotion", json!({})), Sender::Ui),
        Ok((7, Inbound::ArtistLookMotion { look: None, .. }))
    ));
    assert!(
        decode(
            &request("ui", "artistLookMotion", json!({"artist": "x"})),
            Sender::Ui
        )
        .is_err()
    );

    let body =
        |message: &Outbound| String::from_utf8(encode(message).unwrap()[4..].to_vec()).unwrap();
    assert_eq!(
        body(&Outbound::ArtistLook {
            request: 7,
            banner: None,
            logo: None,
            motion: false
        }),
        r#"{"op":"artistLook","payload":{"request":7}}"#
    );
    assert_eq!(
        body(&Outbound::ArtistLook {
            request: 7,
            banner: None,
            logo: Some("/art/a/1".into()),
            motion: true
        }),
        r#"{"op":"artistLook","payload":{"request":7,"logo":"/art/a/1","motion":true}}"#
    );
    assert_eq!(
        body(&Outbound::ArtistLookMotion {
            request: 8,
            still: Some("/art/b/1".into()),
            video: None
        }),
        r#"{"op":"artistLookMotion","payload":{"request":8,"still":"/art/b/1"}}"#
    );
    assert!(matches!(
        decode(
            &request(
                "ui",
                "setSetting",
                json!({"key": "appleArtistLook", "value": true})
            ),
            Sender::Ui
        ),
        Ok((
            7,
            Inbound::SetSetting {
                key: SettingKey::AppleArtistLook,
                value: true
            }
        ))
    ));
    assert!(matches!(
        decode(
            &request(
                "ui",
                "appleMix",
                json!({"seed": "9001.a_b", "artist": "5765"})
            ),
            Sender::Ui
        ),
        Ok((7, Inbound::AppleMix { seed, artist }))
            if seed.as_str() == "9001.a_b" && artist.as_str() == "5765"
    ));
    for payload in [
        json!({"seed": "9001"}),
        json!({"artist": "5765"}),
        json!({"seed": "../bad", "artist": "5765"}),
        json!({"seed": "9001", "artist": "5765", "extra": 1}),
        json!({"seed": 9001, "artist": "5765"}),
        Value::Null,
    ] {
        assert!(
            decode(&request("ui", "appleMix", payload.clone()), Sender::Ui).is_err(),
            "{payload}"
        );
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(
                &request(name, "appleMix", json!({"seed": "9001", "artist": "5765"})),
                sender
            )
            .unwrap_err(),
            IpcError::NotAllowed
        );
    }
    let station = |provider: &str, namespace: &str, kind: &str, id: &str| json!({"station": {"provider": provider, "namespace": namespace, "kind": kind, "id": id}});
    let good = station("appleMusic", "catalog", "station", "d12");
    assert!(matches!(
        decode(&request("ui", "appleStation", good.clone()), Sender::Ui),
        Ok((7, Inbound::AppleStation { station })) if station.id == "d12"
    ));
    assert_eq!(
        decode(&request("player", "appleStation", good), Sender::Player).unwrap_err(),
        IpcError::NotAllowed
    );
    for bad in [
        json!({}),
        station("onThisPc", "catalog", "station", "d12"),
        station("appleMusic", "library", "station", "d12"),
        station("appleMusic", "catalog", "playlist", "d12"),
        // A handle, never Apple's own id.
        station("appleMusic", "catalog", "station", "ra.978194965"),
        station("appleMusic", "catalog", "station", ""),
    ] {
        assert!(
            decode(&request("ui", "appleStation", bad.clone()), Sender::Ui).is_err(),
            "{bad}"
        );
    }
    assert!(matches!(
        decode(&request("ui", "appleFavorite", json!({"song": "9001"})), Sender::Ui),
        Ok((7, Inbound::AppleFavorite { song })) if song.as_str() == "9001"
    ));
    for payload in [
        json!({}),
        json!({"song": "../bad"}),
        json!({"song": "1,2"}),
        json!({"song": 9001}),
        json!({"song": ["9001"]}),
        json!({"song": "9001", "type": "albums"}),
        json!({"song": "9".repeat(65)}),
        Value::Null,
    ] {
        assert!(
            decode(&request("ui", "appleFavorite", payload.clone()), Sender::Ui).is_err(),
            "{payload}"
        );
    }
    let playlist =
        json!({"provider": "appleMusic", "namespace": "library", "kind": "playlist", "id": "d4"});
    let album =
        json!({"provider": "appleMusic", "namespace": "catalog", "kind": "album", "id": "d5"});
    let write = |payload: Value| decode(&request("ui", "appleLibraryWrite", payload), Sender::Ui);
    for payload in [
        json!({"action": "addToPlaylist", "playlist": playlist, "songs": ["9002", "9001"]}),
        json!({"action": "newPlaylist", "name": "Früh", "songs": []}),
        json!({"action": "saveSongs", "songs": vec!["9001"; MAX_APPLE_WRITE_SONGS]}),
        json!({"action": "saveAlbum", "album": album}),
        json!({"action": "favorite", "item": album}),
        json!({"action": "favorite", "item": {"provider": "appleMusic", "namespace": "catalog", "kind": "playlist", "id": "d6"}}),
        json!({"action": "favoriteArtist", "artist": "5765"}),
        json!({"action": "unfavoriteSong", "song": "9001"}),
        json!({"action": "unfavorite", "item": album}),
        json!({"action": "unfavoriteArtist", "artist": "5765"}),
        json!({"action": "removeFromPlaylist", "playlist": playlist, "row": "w1-2-3"}),
        json!({"action": "renamePlaylist", "playlist": playlist, "name": "Früh"}),
        json!({"action": "deletePlaylist", "playlist": playlist}),
        json!({"action": "reorderPlaylist", "playlist": playlist, "row": "w1-2-3", "after": "w1-2-0"}),
        json!({"action": "reorderPlaylist", "playlist": playlist, "row": "w1-2-3", "after": null}),
    ] {
        assert!(
            matches!(
                write(payload.clone()),
                Ok((7, Inbound::AppleLibraryWrite(_)))
            ),
            "{payload}"
        );
    }
    for payload in [
        json!({}),
        json!({"action": "removeFromPlaylist", "playlist": playlist, "songs": ["9001"]}),
        json!({"action": "addToPlaylist", "playlist": playlist, "songs": []}),
        json!({"action": "addToPlaylist", "playlist": album, "songs": ["9001"]}),
        json!({"action": "addToPlaylist", "playlist": "p.abc", "songs": ["9001"]}),
        json!({"action": "addToPlaylist", "playlist": playlist, "songs": ["../1"]}),
        json!({"action": "addToPlaylist", "playlist": playlist, "songs": ["9001"], "path": "/v1/me"}),
        json!({"action": "newPlaylist", "name": " ", "songs": []}),
        json!({"action": "newPlaylist", "name": "a\nb", "songs": []}),
        json!({"action": "newPlaylist", "name": "a".repeat(101), "songs": []}),
        json!({"action": "saveSongs", "songs": vec!["9001"; MAX_APPLE_WRITE_SONGS + 1]}),
        json!({"action": "saveAlbum", "album": playlist}),
        json!({"action": "saveAlbum", "album": album, "songs": ["9001"]}),
        json!({"action": "favorite", "item": playlist}),
        json!({"action": "favorite", "item": {"provider": "appleMusic", "namespace": "catalog", "kind": "artist", "id": "d6"}}),
        json!({"action": "favorite", "item": "9001"}),
        json!({"action": "favorite", "item": album, "remove": true}),
        json!({"action": "favoriteArtist", "artist": "../1"}),
        json!({"action": "favoriteArtist", "artist": ""}),
        json!({"action": "unfavoriteSong"}),
        json!({"action": "unfavoriteSong", "song": ""}),
        json!({"action": "unfavoriteSong", "song": "9001,9002"}),
        json!({"action": "unfavoriteSong", "song": ["9001"]}),
        json!({"action": "unfavoriteSong", "songs": ["9001"]}),
        json!({"action": "unfavorite", "item": playlist}),
        json!({"action": "unfavorite", "item": "9001"}),
        json!({"action": "unfavoriteArtist", "artist": "../1"}),
        json!({"action": "removeFromPlaylist", "playlist": playlist}),
        json!({"action": "removeFromPlaylist", "playlist": playlist, "row": "i.1/x"}),
        json!({"action": "removeFromPlaylist", "playlist": album, "row": "w1-2-3"}),
        json!({"action": "renamePlaylist", "playlist": playlist, "name": " a"}),
        json!({"action": "renamePlaylist", "playlist": playlist, "name": "a".repeat(101)}),
        json!({"action": "renamePlaylist", "playlist": playlist, "name": "a", "isPublic": true}),
        json!({"action": "deletePlaylist", "playlist": album}),
        json!({"action": "deletePlaylist", "playlist": "p.abc"}),
        json!({"action": "deletePlaylist"}),
        json!({"action": "reorderPlaylist", "playlist": playlist, "after": "w1-2-0"}),
        json!({"action": "reorderPlaylist", "playlist": playlist, "row": "w1-2-3", "after": "w1-2-3"}),
        json!({"action": "reorderPlaylist", "playlist": playlist, "row": "w1-2-3", "after": "i.1/x"}),
        json!({"action": "reorderPlaylist", "playlist": playlist, "row": "../1", "after": null}),
        json!({"action": "reorderPlaylist", "playlist": playlist, "row": "w1-2-3", "after": 0}),
        json!({"action": "reorderPlaylist", "playlist": playlist, "row": "w1-2-3", "after": null, "entries": ["i.1"]}),
        json!({"action": "reorderPlaylist", "playlist": album, "row": "w1-2-3", "after": null}),
    ] {
        assert!(write(payload.clone()).is_err(), "{payload}");
    }
    let named = write(json!({"action": "newPlaylist", "name": "Private name", "songs": []}));
    assert!(!format!("{named:?}").contains("Private"));
    for (op, payload) in [
        ("appleFavorite", json!({"song": "9001"})),
        (
            "appleLibraryWrite",
            json!({"action": "saveSongs", "songs": ["9001"]}),
        ),
        ("appleSignIn", json!({"click": 1})),
        ("appleSignOut", json!({})),
        ("appleRetry", json!({})),
        ("appleSearch", json!({"query": "song"})),
        ("appleArtist", json!({"artist": "5765"})),
    ] {
        for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
            assert_eq!(
                decode(&request(name, op, payload.clone()), sender).unwrap_err(),
                IpcError::NotAllowed,
                "{op} from {name}"
            );
        }
    }
    // A large cover is asked for by the local path the page already shows, and only by the page.
    let shown = "/art/0123456789abcdef0123456789abcdef.jpg";
    assert!(matches!(
        decode(&request("ui", "appleHiResArt", json!({"art_url": shown})), Sender::Ui),
        Ok((7, Inbound::AppleHiResArt { art_url })) if art_url == shown
    ));
    assert!(matches!(
        decode(
            &request(
                "ui",
                "appleHiResArt",
                json!({"art_url": "/art/0123456789abcdef0123456789abcdef.png"})
            ),
            Sender::Ui
        ),
        Ok((7, Inbound::AppleHiResArt { .. }))
    ));
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(
                &request(name, "appleHiResArt", json!({"art_url": shown})),
                sender
            )
            .unwrap_err(),
            IpcError::NotAllowed,
            "appleHiResArt from {name}"
        );
    }
    // Never an address: a remote image, another route, a traversal or a path not shaped as the host issues it.
    for bad in [
        "https://is1-ssl.mzstatic.com/image/thumb/a/b/300x300bb.jpg",
        "//is1-ssl.mzstatic.com/x.jpg",
        "/art/0123456789ABCDEF0123456789ABCDEF.jpg",
        "/art/0123456789abcdef0123456789abcde.jpg",
        "/art/0123456789abcdef0123456789abcdef0.jpg",
        "/art/0123456789abcdef0123456789abcdef.gif",
        "/art/0123456789abcdef0123456789abcdef.jpg?x=1",
        "/art/../0123456789abcdef0123456789abcdef.jpg",
        "/js/0123456789abcdef0123456789abcdef.jpg",
        "art/0123456789abcdef0123456789abcdef.jpg",
        "",
    ] {
        assert_eq!(
            decode(
                &request("ui", "appleHiResArt", json!({"art_url": bad})),
                Sender::Ui
            )
            .unwrap_err(),
            IpcError::Bounds,
            "{bad:?}"
        );
    }
    for payload in [
        json!({}),
        json!({"art_url": 5}),
        json!({"art_url": shown, "hires_url": shown}),
        json!({"art_url": shown, "url": "https://is1-ssl.mzstatic.com/x.jpg"}),
        json!({"artUrl": shown}),
        Value::Null,
    ] {
        assert_eq!(
            decode(&request("ui", "appleHiResArt", payload.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{payload}"
        );
    }
    let too_long = "x".repeat(MAX_QUERY_BYTES + 1);
    assert_eq!(
        decode(
            &request("ui", "appleSearch", json!({"query": too_long})),
            Sender::Ui
        )
        .unwrap_err(),
        IpcError::Bounds
    );
    for (op, payload) in [
        ("appleSignIn", json!({})),
        ("appleSignIn", json!({"click": -1})),
        ("appleSignIn", json!({"click": 4_294_967_296_u64})),
        ("appleSignIn", json!({"click": "1"})),
        ("appleSignIn", json!({"click": 1, "token": "x"})),
        ("appleSignOut", json!({"now": true})),
        ("appleSignOut", Value::Null),
        ("appleRetry", json!({"force": true})),
        ("appleSearch", json!({"query": "song", "storefront": "us"})),
        ("appleSearch", json!({})),
    ] {
        assert_eq!(
            decode(&request("ui", op, payload.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{op} {payload}"
        );
    }
    // An artist id that is not a plain id is refused before it can name a path.
    for bad in [
        "",
        "..",
        "a/b",
        "a?b",
        "../x",
        "a b",
        "-",
        ".",
        "1..2",
        "a..",
        "x\u{0}",
        &"9".repeat(MAX_APPLE_ID_BYTES + 1),
    ] {
        assert_eq!(
            decode(
                &request("ui", "appleArtist", json!({"artist": bad})),
                Sender::Ui
            )
            .unwrap_err(),
            IpcError::Bounds,
            "{bad:?}"
        );
    }
    for payload in [
        json!({}),
        json!({"artist": 5}),
        json!({"artist": null}),
        json!({"artist": "5", "extra": 1}),
        json!({"id": "5"}),
        json!([]),
    ] {
        assert_eq!(
            decode(&request("ui", "appleArtist", payload.clone()), Sender::Ui).unwrap_err(),
            IpcError::Schema,
            "{payload}"
        );
    }
    // The search text never reaches a debug line.
    let (_, message) = decode(
        &request("ui", "appleSearch", json!({"query": "private words"})),
        Sender::Ui,
    )
    .unwrap();
    assert!(!format!("{message:?}").contains("private"));
}

#[test]
fn apple_outbound_messages_have_exact_json() {
    let status = Outbound::AppleStatus {
        state: AppleState::SignedOut,
        reason: None,
        click: Some(9),
        storefront: None,
    };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        json!({"op": "appleStatus", "payload": {"state": "signedOut", "click": 9}})
    );
    let status = Outbound::AppleStatus {
        state: AppleState::Unavailable,
        reason: Some(AppleReason::HelperFailing),
        click: None,
        storefront: None,
    };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        json!({"op": "appleStatus", "payload": {"state": "unavailable", "reason": "helperFailing"}})
    );
    // Every reason, with the wire names of the page's list (ui/js/logic/appleWire.js REASONS in S5).
    for (reason, wire) in [
        (AppleReason::DataDirUnusable, "dataDirUnusable"),
        (AppleReason::AnotherInstance, "anotherInstance"),
        (AppleReason::ConfigureFailed, "configureFailed"),
        (AppleReason::TokenInvalid, "tokenInvalid"),
        (AppleReason::TokenExpired, "tokenExpired"),
        (AppleReason::TokenExpiring, "tokenExpiring"),
        (AppleReason::HelperFailing, "helperFailing"),
        (AppleReason::NoComponents, "noComponents"),
        (AppleReason::CdmTimeout, "cdmTimeout"),
        (AppleReason::CdmRejected, "cdmRejected"),
        (AppleReason::SignInCancelled, "signInCancelled"),
        (AppleReason::SignInDenied, "signInDenied"),
        (AppleReason::SignInUnsupported, "signInUnsupported"),
        (AppleReason::SignInFailed, "signInFailed"),
        (AppleReason::SignOutFailed, "signOutFailed"),
        (AppleReason::BackupSignIn, "backupSignIn"),
    ] {
        assert_eq!(serde_json::to_value(reason).unwrap(), json!(wire));
    }
    let status = Outbound::AppleStatus {
        state: AppleState::Connected,
        reason: Some(AppleReason::TokenExpiring),
        click: None,
        storefront: None,
    };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        json!({"op": "appleStatus", "payload": {"state": "connected", "reason": "tokenExpiring"}})
    );
    for (state, wire) in [
        (AppleState::NotSetUp, "notSetUp"),
        (AppleState::NotInstalled, "notInstalled"),
        (AppleState::Starting, "starting"),
        (AppleState::Recovering, "recovering"),
        (AppleState::CdmUnavailable, "cdmUnavailable"),
        (AppleState::Unavailable, "unavailable"),
        (AppleState::SignedOut, "signedOut"),
        (AppleState::Connected, "connected"),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), json!(wire));
    }
    let results = Outbound::AppleSearchResults {
        query_id: 3,
        tracks: Vec::new(),
    };
    assert_eq!(
        serde_json::to_value(&results).unwrap(),
        // The same field names as `searchResults`.
        json!({"op": "appleSearchResults", "payload": {"query_id": 3, "tracks": []}})
    );
    // Similar artists mix answers carry the request id, its seeded track list, and closed failure codes.
    let mix = Outbound::AppleMix {
        request: 3,
        tracks: Vec::new(),
    };
    assert_eq!(
        serde_json::to_value(&mix).unwrap(),
        json!({"op": "appleMix", "payload": {"request": 3, "tracks": []}})
    );
    for (failure, wire) in [
        (AppleMixFailure::AppleUnavailable, "appleUnavailable"),
        (AppleMixFailure::AppleBusy, "appleBusy"),
        (AppleMixFailure::NotFound, "notFound"),
        (AppleMixFailure::NotListed, "notListed"),
        (AppleMixFailure::Empty, "empty"),
    ] {
        assert_eq!(serde_json::to_value(failure).unwrap(), json!(wire));
        assert_eq!(
            serde_json::to_value(Outbound::AppleMixFailed {
                request: 4,
                code: failure,
            })
            .unwrap(),
            json!({"op": "appleMixFailed", "payload": {"request": 4, "code": wire}})
        );
    }
    assert_eq!(
        serde_json::to_value(Outbound::AppleStation {
            request: 5,
            tracks: Vec::new(),
        })
        .unwrap(),
        json!({"op": "appleStation", "payload": {"request": 5, "tracks": []}})
    );
    assert_eq!(
        serde_json::to_value(Outbound::AppleStationFailed {
            request: 5,
            code: AppleMixFailure::Empty,
        })
        .unwrap(),
        json!({"op": "appleStationFailed", "payload": {"request": 5, "code": "empty"}})
    );
    for (result, wire) in [
        (AppleFavoriteResult::Added, "added"),
        (AppleFavoriteResult::Removed, "removed"),
        (AppleFavoriteResult::Renamed, "renamed"),
        (AppleFavoriteResult::Moved, "moved"),
        (AppleFavoriteResult::CannotReorder, "cannotReorder"),
        (AppleFavoriteResult::Refused, "refused"),
        (AppleFavoriteResult::AppleBusy, "appleBusy"),
        (AppleFavoriteResult::AppleUnavailable, "appleUnavailable"),
        (AppleFavoriteResult::NotListed, "notListed"),
        (AppleFavoriteResult::Unconfirmed, "unconfirmed"),
        (AppleFavoriteResult::AtEnd, "atEnd"),
    ] {
        assert_eq!(
            serde_json::to_value(Outbound::AppleFavorite { request: 4, result }).unwrap(),
            json!({"op": "appleFavorite", "payload": {"request": 4, "result": wire}})
        );
        assert_eq!(
            serde_json::to_value(Outbound::AppleLibraryWrite { request: 4, result }).unwrap(),
            json!({"op": "appleLibraryWrite", "payload": {"request": 4, "result": wire}})
        );
    }
    // The artist page, its failure and the artist references.
    let cid = |id: &str| banana_core::ids::CatalogId::new(id).unwrap();
    let page = Outbound::AppleArtistPage {
        play_excluded: Vec::new(),
        motion: false,
        banner: false,
        singles: None,
        appears_on: None,
        request: 5,
        artist: cid("5765"),
        name: banana_core::track::PlainText::sanitize("Band"),
        songs: Vec::new(),
        albums: vec![
            AppleAlbum {
                id: cid("2001"),
                name: banana_core::track::PlainText::sanitize("First"),
                year: Some(2019),
                released: None,
                track_count: Some(12),
                reference: None,
            },
            AppleAlbum {
                id: cid("2002"),
                name: banana_core::track::PlainText::sanitize("Second"),
                year: None,
                released: None,
                track_count: None,
                reference: Some(ResourceRef {
                    provider: ResourceProvider::AppleMusic,
                    namespace: ResourceNamespace::Catalog,
                    kind: ResourceKind::Album,
                    id: "d7".to_owned(),
                }),
            },
        ],
        latest: None,
        similar: Vec::new(),
        years: Vec::new(),
    };
    // The additive fields are left out when they are empty, so an older page sees the message it always saw.
    assert_eq!(
        serde_json::to_value(&page).unwrap(),
        json!({"op": "appleArtistPage", "payload": {"request": 5, "artist": "5765", "name": "Band", "songs": [],
            "albums": [{"id": "2001", "name": "First", "year": 2019, "trackCount": 12},
                {"id": "2002", "name": "Second", "reference": {"provider": "appleMusic", "namespace": "catalog", "kind": "album", "id": "d7"}}]}})
    );
    let full = Outbound::AppleArtistPage {
        play_excluded: Vec::new(),
        motion: false,
        banner: true,
        singles: Some(ResourceRef {
            provider: ResourceProvider::AppleMusic,
            namespace: ResourceNamespace::Catalog,
            kind: ResourceKind::Artist,
            id: "d9".to_owned(),
        }),
        appears_on: Some(ResourceRef {
            provider: ResourceProvider::AppleMusic,
            namespace: ResourceNamespace::Catalog,
            kind: ResourceKind::Artist,
            id: "d11".to_owned(),
        }),
        request: 5,
        artist: cid("5765"),
        name: banana_core::track::PlainText::sanitize("Band"),
        songs: Vec::new(),
        albums: Vec::new(),
        latest: Some(AppleAlbum {
            id: cid("2001"),
            name: banana_core::track::PlainText::sanitize("First"),
            year: Some(2019),
            released: Some("2019-08-17".to_owned()),
            track_count: Some(12),
            reference: None,
        }),
        similar: vec![AppleSimilarArtist {
            id: cid("77"),
            name: banana_core::track::PlainText::sanitize("Other"),
        }],
        years: vec![AppleSongYear {
            id: cid("301"),
            year: 2018,
        }],
    };
    assert_eq!(
        serde_json::to_value(&full).unwrap(),
        json!({"op": "appleArtistPage", "payload": {"request": 5, "artist": "5765", "name": "Band", "banner": true, "songs": [], "albums": [],
            "latest": {"id": "2001", "name": "First", "year": 2019, "released": "2019-08-17", "trackCount": 12},
            "similar": [{"id": "77", "name": "Other"}],
            "years": [{"id": "301", "year": 2018}],
            "singles": {"provider": "appleMusic", "namespace": "catalog", "kind": "artist", "id": "d9"},
            "appearsOn": {"provider": "appleMusic", "namespace": "catalog", "kind": "artist", "id": "d11"}}})
    );
    for (kind, wire) in [
        (ArtistArtKind::Artist, "artist"),
        (ArtistArtKind::Album, "album"),
        (ArtistArtKind::Song, "song"),
        (ArtistArtKind::Similar, "similar"),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(wire));
    }
    for (code, wire) in [
        (AppleArtistFailure::AppleUnavailable, "appleUnavailable"),
        (AppleArtistFailure::AppleBusy, "appleBusy"),
        (AppleArtistFailure::NotFound, "notFound"),
        (AppleArtistFailure::NotListed, "notListed"),
    ] {
        assert_eq!(
            serde_json::to_value(Outbound::AppleArtistFailed { request: 6, code }).unwrap(),
            json!({"op": "appleArtistFailed", "payload": {"request": 6, "code": wire}})
        );
    }
    let cid = |s: &str| banana_core::ids::CatalogId::new(s).unwrap();
    let artists = Outbound::AppleTrackArtists {
        tracks: vec![AppleTrackArtist {
            id: cid("100"),
            artist: cid("5765"),
            album: None,
            artists: vec![
                crate::AppleArtistCredit {
                    id: cid("5765"),
                    name: Some(banana_core::track::PlainText::sanitize("Loathe")),
                },
                crate::AppleArtistCredit {
                    id: cid("6001"),
                    name: None,
                },
            ],
        }],
    };
    // Every credited artist travels with its own id; a credit Apple did not name has no name field.
    assert_eq!(
        serde_json::to_value(&artists).unwrap(),
        json!({"op": "appleTrackArtists", "payload": {"tracks": [{"id": "100", "artist": "5765", "artists": [{"id": "5765", "name": "Loathe"}, {"id": "6001"}]}]}})
    );
    // S5 contract: a failed search names the search it answers and carries one of two codes, with the error wire names.
    for (code, wire) in [
        (AppleSearchFailure::AppleUnavailable, "appleUnavailable"),
        (AppleSearchFailure::AppleBusy, "appleBusy"),
    ] {
        assert_eq!(
            serde_json::to_value(Outbound::AppleSearchFailed { query_id: 4, code }).unwrap(),
            json!({"op": "appleSearchFailed", "payload": {"query_id": 4, "code": wire}})
        );
    }
    for (code, wire) in [
        (IpcError::AppleUnavailable, "appleUnavailable"),
        (IpcError::AppleBusy, "appleBusy"),
    ] {
        assert_eq!(
            serde_json::to_value(Outbound::Error { code }).unwrap(),
            json!({"op": "error", "payload": {"code": wire}})
        );
    }
}

fn browse_frame(sender: &str, payload: Value) -> Vec<u8> {
    input(&envelope(sender, "appleBrowse", payload))
}

fn apple_playlist_ref(id: &str) -> Value {
    json!({"provider": "appleMusic", "namespace": "library", "kind": "playlist", "id": id})
}

#[test]
fn apple_browse_payload_is_exact_and_bounded() {
    use crate::{
        AppleBrowseRequest, AppleBrowseView, IpcError, MAX_APPLE_BROWSE_HANDLE_BYTES, ResourceKind,
        ResourceNamespace, ResourceProvider, ResourceRef,
    };
    // Exact fixture for a first-page read: camelCase fields, explicit refresh, no optional handles.
    let (_, message) = decode(
        &browse_frame("ui", json!({"view": "librarySongs", "refresh": false})),
        Sender::Ui,
    )
    .expect("library songs page request");
    assert!(matches!(
        message,
        Inbound::AppleBrowse(AppleBrowseRequest {
            view: AppleBrowseView::LibrarySongs,
            detail: None,
            cursor: None,
            refresh: false,
            query: None,
        })
    ));
    // Exact fixture for a load-more read: a typed detail reference with opaque handle, opaque cursor, refresh false.
    let (_, message) = decode(
        &browse_frame(
            "ui",
            json!({
                "view": "playlistTracks",
                "detail": {"provider": "appleMusic", "namespace": "library", "kind": "playlist", "id": "d7"},
                "cursor": "k12",
                "refresh": false
            }),
        ),
        Sender::Ui,
    )
    .expect("playlist tracks next page");
    assert!(matches!(
        message,
        Inbound::AppleBrowse(AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(detail),
            cursor: Some(cursor),
            refresh: false,
            query: None,
        }) if detail == ResourceRef {
            provider: ResourceProvider::AppleMusic,
            namespace: ResourceNamespace::Library,
            kind: ResourceKind::Playlist,
            id: "d7".into(),
        } && cursor == "k12"
    ));
    // The exact wire names of the closed view enum.
    for (view, wire) in [
        (AppleBrowseView::Recommendations, "recommendations"),
        (AppleBrowseView::Recent, "recent"),
        (AppleBrowseView::LibrarySongs, "librarySongs"),
        (AppleBrowseView::LibraryAlbums, "libraryAlbums"),
        (AppleBrowseView::LibraryArtists, "libraryArtists"),
        (AppleBrowseView::Favorites, "favorites"),
        (AppleBrowseView::LibraryPlaylists, "libraryPlaylists"),
        (AppleBrowseView::PlaylistTracks, "playlistTracks"),
        (AppleBrowseView::AlbumTracks, "albumTracks"),
        (AppleBrowseView::ArtistAlbums, "artistAlbums"),
        (AppleBrowseView::ArtistSingles, "artistSingles"),
        (AppleBrowseView::ArtistAppearsOn, "artistAppearsOn"),
        (AppleBrowseView::Genres, "genres"),
        (AppleBrowseView::Charts, "charts"),
    ] {
        assert_eq!(serde_json::to_value(view).unwrap(), json!(wire));
    }
    let shelf_ref =
        json!({"provider": "appleMusic", "namespace": "catalog", "kind": "shelf", "id": "d2"});
    let album_ref =
        json!({"provider": "appleMusic", "namespace": "catalog", "kind": "album", "id": "d4"});
    let artist_ref =
        json!({"provider": "appleMusic", "namespace": "library", "kind": "artist", "id": "d8"});
    let catalog_artist_ref =
        json!({"provider": "appleMusic", "namespace": "catalog", "kind": "artist", "id": "d10"});
    let genre_ref =
        json!({"provider": "appleMusic", "namespace": "catalog", "kind": "genre", "id": "d9"});
    // Recommendations accepts an optional shelf detail; charts accept an optional catalog genre reference; library
    // views refuse a detail.
    for payload in [
        json!({"view": "recommendations", "detail": shelf_ref, "refresh": false}),
        json!({"view": "recommendations", "cursor": "k3", "refresh": false}),
        json!({"view": "albumTracks", "detail": album_ref, "refresh": true}),
        json!({"view": "artistAlbums", "detail": artist_ref, "refresh": true}),
        json!({"view": "artistSingles", "detail": catalog_artist_ref, "refresh": false}),
        json!({"view": "artistSingles", "detail": catalog_artist_ref, "cursor": "k5", "refresh": false}),
        json!({"view": "artistAppearsOn", "detail": catalog_artist_ref, "refresh": false}),
        json!({"view": "recent", "refresh": true}),
        json!({"view": "libraryAlbums", "refresh": false}),
        json!({"view": "libraryArtists", "refresh": false}),
        json!({"view": "libraryPlaylists", "refresh": false}),
        json!({"view": "genres", "refresh": true}),
        json!({"view": "charts", "refresh": false}),
        json!({"view": "charts", "detail": genre_ref, "cursor": "k4", "refresh": false}),
    ] {
        assert!(
            decode(&browse_frame("ui", payload.clone()), Sender::Ui).is_ok(),
            "{payload}"
        );
    }
    // Shape errors are Schema: missing or unknown fields, missing detail for a detail view, cursor plus refresh,
    // detail on a view that takes none, wrong namespace/kind, handles with characters outside the opaque alphabet.
    let long = "x".repeat(MAX_APPLE_BROWSE_HANDLE_BYTES + 1);
    for (payload, expected) in [
        (json!({"view": "librarySongs"}), IpcError::Schema),
        (
            json!({"view": "librarySongs", "refresh": false, "url": "https://example.test"}),
            IpcError::Schema,
        ),
        (
            json!({"view": "playlistTracks", "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "albumTracks", "cursor": "k1", "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "artistAlbums", "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "artistSingles", "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "artistSingles", "detail": artist_ref, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "artistSingles", "detail": album_ref, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "artistAppearsOn", "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "artistAppearsOn", "detail": artist_ref, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "librarySongs", "detail": album_ref, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "libraryAlbums", "detail": album_ref, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "genres", "detail": album_ref, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "charts", "detail": album_ref, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "libraryArtists", "detail": artist_ref, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "librarySongs", "refresh": true, "cursor": "k1"}),
            IpcError::Schema,
        ),
        (
            json!({"view": "playlistTracks", "detail": {"provider": "appleMusic", "namespace": "library", "kind": "playlist", "id": "https://example.test/x"}, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "playlistTracks", "detail": apple_playlist_ref("d 1"), "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "playlistTracks", "detail": {"provider": "appleMusic", "namespace": "library", "kind": "song", "id": "d1"}, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "playlistTracks", "detail": {"provider": "appleMusic", "namespace": "local", "kind": "playlist", "id": "d1"}, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "playlistTracks", "detail": {"provider": "appleMusic", "namespace": "library", "kind": "playlist", "id": "d1", "url": "x"}, "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "librarySongs", "cursor": "", "refresh": false}),
            IpcError::Schema,
        ),
        (
            json!({"view": "playlistTracks", "detail": apple_playlist_ref(&long), "refresh": false}),
            IpcError::Bounds,
        ),
        (
            json!({"view": "librarySongs", "cursor": long, "refresh": false}),
            IpcError::Bounds,
        ),
        (
            json!({"view": "playlistTracks", "detail": apple_playlist_ref("d1"), "refresh": "no"}),
            IpcError::Schema,
        ),
        (
            json!({"view": "nowPlaying", "refresh": false}),
            IpcError::Schema,
        ),
    ] {
        assert_eq!(
            decode(&browse_frame("ui", payload.clone()), Sender::Ui).unwrap_err(),
            expected,
            "{payload}"
        );
    }
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        assert_eq!(
            decode(
                &browse_frame(name, json!({"view": "recent", "refresh": false})),
                sender,
            )
            .unwrap_err(),
            IpcError::NotAllowed
        );
    }
}

/// The search contract fixture shared with the page tests: `tests/fixtures/search-contract.json` at the workspace root.
/// Every message in it is produced here from the real wire types, so the page tests feed exactly what the host sends.
/// Run with `BANANA_BLESS_FIXTURES=1` to rewrite it after an intended wire change, then update API-CONTRACT.md.
#[test]
fn search_contract_fixture_matches_the_wire_types() {
    use crate::{
        AppleBrowseArtKey, AppleBrowseCard, AppleBrowseEnabled, AppleBrowseFailure,
        AppleBrowseItem, AppleBrowseShelf, AppleBrowseSongRow, AppleRowAvailability,
        CollectionScope, Outbound, ResourceKind, ResourceNamespace, ResourceProvider, ResourceRef,
    };
    use banana_core::ids::{CatalogId, TrackIdentity};
    use banana_core::track::{PlainText, TrackMeta};

    const PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/search-contract.json"
    );
    let reference = |kind, id: &str| ResourceRef {
        provider: ResourceProvider::AppleMusic,
        namespace: ResourceNamespace::Catalog,
        kind,
        id: id.into(),
    };
    let key = |text: &str| AppleBrowseArtKey::new(text);
    let collection = CollectionScope {
        provider: ResourceProvider::AppleMusic,
        key: "c9".into(),
        revision: 1,
    };
    let song = |position: u32, id: &str, title: &str, artist: &str, album: &str, ms: u32| {
        AppleBrowseItem::Song(AppleBrowseSongRow {
            popular: false,
            genre_names: Vec::new(),
            occurrence_key: format!("w2-9-{position}"),
            position,
            track: TrackMeta {
                identity: TrackIdentity::Catalog(CatalogId::new(id).unwrap()),
                library_id: None,
                title: PlainText::sanitize(title),
                artist: PlainText::sanitize(artist),
                album: Some(PlainText::sanitize(album)),
                duration_ms: Some(ms),
            },
            availability: AppleRowAvailability::Playable,
            art_key: key(&format!("b9-{position}")),
            year: None,
            lyric: None,
        })
    };
    let card = |kind,
                handle: &str,
                title: &str,
                subtitle: Option<&str>,
                count,
                catalog: &str,
                art: Option<&str>,
                year| {
        AppleBrowseItem::Card(AppleBrowseCard {
            reference: reference(kind, handle),
            title: title.into(),
            subtitle: subtitle.map(Into::into),
            track_count: count,
            catalog_id: Some(catalog.into()),
            art_key: art.and_then(key),
            year,
            can_add: false,
            can_delete: false,
            mix_line: None,
        })
    };
    let shelf = |handle: &str, title: &str, items| {
        AppleBrowseItem::Shelf(AppleBrowseShelf {
            reference: reference(ResourceKind::Shelf, handle),
            title: title.into(),
            artist: None,
            items,
        })
    };
    let page = |id: u32, items| Outbound::AppleBrowsePage {
        id,
        provider: ResourceProvider::AppleMusic,
        generation: 2,
        view: AppleBrowseView::Search,
        detail: None,
        collection: collection.clone(),
        items,
        next_cursor: None,
        total: None,
    };
    let failed = |id: u32, code| Outbound::AppleBrowseFailed {
        id,
        provider: ResourceProvider::AppleMusic,
        generation: 2,
        view: AppleBrowseView::Search,
        detail: None,
        code,
    };
    let art = |key: &str, id: &str, hash: &str| Outbound::AppleArtPage {
        generation: 1,
        page: ArtPage::Browse {
            generation: 2,
            collection: collection.clone(),
        },
        items: vec![PageArtBinding {
            slot: ArtSlot::Item {
                key: AppleBrowseArtKey::new(key).unwrap(),
                id: id.into(),
            },
            art: ArtRecord {
                token: ArtTokenText::from_bytes([9; 16]),
                revision: 1,
                state: ArtStatus::Ready,
                art_url: Some(format!("/art/{hash}.jpg")),
                retry_ms: None,
            },
        }],
    };
    let found = page(
        41,
        vec![
            shelf(
                "d20",
                "Songs",
                vec![
                    song(
                        0,
                        "1105573601",
                        "His World",
                        "Crush 40",
                        "Sonic the Hedgehog",
                        244_000,
                    ),
                    song(
                        1,
                        "1105573602",
                        "Live & Learn",
                        "Crush 40",
                        "Sonic Adventure 2",
                        278_000,
                    ),
                ],
            ),
            shelf(
                "d21",
                "Artists",
                vec![
                    card(
                        ResourceKind::Artist,
                        "d22",
                        "Crush 40",
                        None,
                        None,
                        "4466387",
                        Some("b9-2"),
                        None,
                    ),
                    card(
                        ResourceKind::Artist,
                        "d23",
                        "Crushed",
                        None,
                        None,
                        "4466388",
                        None,
                        None,
                    ),
                ],
            ),
            shelf(
                "d24",
                "Albums",
                vec![
                    card(
                        ResourceKind::Album,
                        "d25",
                        "Gotta Go Fast",
                        Some("NateWantsToBattle"),
                        Some(12),
                        "1105573547",
                        Some("b9-3"),
                        Some(2016),
                    ),
                    card(
                        ResourceKind::Album,
                        "d26",
                        "Undated",
                        Some("Someone"),
                        None,
                        "1105573548",
                        None,
                        None,
                    ),
                ],
            ),
            shelf(
                "d27",
                "Playlists",
                vec![card(
                    ResourceKind::Playlist,
                    "d28",
                    "Sonic Essentials",
                    Some("Apple Music Gaming"),
                    None,
                    "pl.2b0e6e332fdf4b7a91164da3162127b5",
                    Some("b9-4"),
                    None,
                )],
            ),
        ],
    );
    let disconnected = AppleBrowseEnabled::NONE;
    let to_json = |message: &Outbound| serde_json::to_value(message).unwrap();
    let error = |code: IpcError| serde_json::to_value(code).unwrap();
    let long = "x".repeat(crate::MAX_APPLE_SEARCH_QUERY_BYTES + 1);
    let fixture = json!({
        "about": "Search contract fixture: every message is generated by banana-ipc's search_contract_fixture_matches_the_wire_types test from the real wire types. See API-CONTRACT.md. Only Apple Music has a live search path; Spotify and SoundCloud results are never sent.",
        "requests": {
            "valid": [
                {"view": "search", "query": "his world", "refresh": false},
                {"view": "search", "query": "  Crush   40 ", "refresh": true}
            ],
            "invalid": [
                {"payload": {"view": "search", "refresh": false}, "error": error(IpcError::Schema)},
                {"payload": {"view": "search", "query": "   ", "refresh": false}, "error": error(IpcError::Schema)},
                {"payload": {"view": "search", "query": "a\u{7}b", "refresh": false}, "error": error(IpcError::Schema)},
                {"payload": {"view": "search", "query": long, "refresh": false}, "error": error(IpcError::Bounds)},
                {"payload": {"view": "search", "query": "x", "cursor": "k1", "refresh": false}, "error": error(IpcError::Schema)},
                {"payload": {"view": "search", "query": "x", "detail": {"provider": "appleMusic", "namespace": "catalog", "kind": "shelf", "id": "d1"}, "refresh": false}, "error": error(IpcError::Schema)},
                {"payload": {"view": "librarySongs", "query": "x", "refresh": false}, "error": error(IpcError::Schema)},
                {"payload": {"view": "search", "query": "x", "types": ["songs"], "refresh": false}, "error": error(IpcError::Schema)}
            ]
        },
        "state": {
            "connected": to_json(&Outbound::AppleBrowseState {
                provider: ResourceProvider::AppleMusic,
                generation: 2,
                enabled: AppleBrowseEnabled::CONNECTED,
            }),
            "disconnected": to_json(&Outbound::AppleBrowseState {
                provider: ResourceProvider::AppleMusic,
                generation: 2,
                enabled: disconnected,
            })
        },
        "page": to_json(&found),
        "empty": to_json(&page(42, Vec::new())),
        "art": [
            to_json(&art("b9-0", "w2-9-0", "0123456789abcdef0123456789abcdef")),
            to_json(&art("b9-2", "d22", "1123456789abcdef0123456789abcdef")),
            to_json(&art("b9-3", "d25", "2123456789abcdef0123456789abcdef")),
            to_json(&art("b9-4", "d28", "3123456789abcdef0123456789abcdef"))
        ],
        "failures": {
            "rateLimited": to_json(&failed(43, AppleBrowseFailure::Busy)),
            "superseded": to_json(&failed(44, AppleBrowseFailure::Stale)),
            "notConnected": to_json(&failed(45, AppleBrowseFailure::NotConnected)),
            "malformed": to_json(&failed(46, AppleBrowseFailure::Malformed)),
            "timeout": to_json(&failed(47, AppleBrowseFailure::Timeout)),
            "offline": to_json(&failed(48, AppleBrowseFailure::Offline)),
            "invalidRequest": to_json(&failed(49, AppleBrowseFailure::InvalidRequest))
        },
        "sources": {
            "apple": "live: the search view above",
            "local": "page only: the local library already on the page",
            "spotify": "disconnected: no results are ever sent",
            "soundcloud": "disconnected for search: no results are ever sent"
        }
    });
    // The inputs really are what the host accepts or refuses.
    for payload in fixture["requests"]["valid"].as_array().unwrap() {
        let (_, message) = decode(&browse_frame("ui", payload.clone()), Sender::Ui)
            .unwrap_or_else(|e| panic!("{payload}: {e:?}"));
        assert!(matches!(
            message,
            Inbound::AppleBrowse(AppleBrowseRequest {
                view: AppleBrowseView::Search,
                detail: None,
                cursor: None,
                query: Some(_),
                ..
            })
        ));
    }
    for case in fixture["requests"]["invalid"].as_array().unwrap() {
        let code = decode(&browse_frame("ui", case["payload"].clone()), Sender::Ui).unwrap_err();
        assert_eq!(error(code), case["error"], "{}", case["payload"]);
    }
    assert_eq!(
        fixture["state"]["connected"]["payload"]["enabled"]["search"],
        json!(true)
    );
    assert_eq!(
        fixture["state"]["disconnected"]["payload"]["enabled"]["search"],
        json!(false)
    );
    let text = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
    if std::env::var_os("BANANA_BLESS_FIXTURES").is_some() {
        std::fs::write(PATH, &text).expect("write the fixture");
    }
    let saved = std::fs::read_to_string(PATH).expect("the search contract fixture");
    let saved: Value = serde_json::from_str(&saved).expect("fixture JSON");
    assert_eq!(
        saved, fixture,
        "tests/fixtures/search-contract.json is out of date: rerun with BANANA_BLESS_FIXTURES=1"
    );
}

#[test]
fn apple_browse_search_requests_are_exact_and_bounded() {
    use crate::{AppleBrowseEnabled, AppleBrowseRequest, MAX_APPLE_SEARCH_QUERY_BYTES};
    assert_eq!(
        serde_json::to_value(AppleBrowseView::Search).unwrap(),
        json!("search")
    );
    let (_, message) = decode(
        &browse_frame(
            "ui",
            json!({"view": "search", "query": " His World ", "refresh": false}),
        ),
        Sender::Ui,
    )
    .expect("search request");
    // The query arrives as sent; the worker normalizes it for Apple and its cache.
    assert!(matches!(
        message,
        Inbound::AppleBrowse(AppleBrowseRequest {
            view: AppleBrowseView::Search,
            detail: None,
            cursor: None,
            refresh: false,
            query: Some(ref q),
        }) if q == " His World "
    ));
    // Exactly at the bound is accepted (multi-byte text counts bytes).
    let at_bound = "é".repeat(MAX_APPLE_SEARCH_QUERY_BYTES / 2);
    assert!(
        decode(
            &browse_frame(
                "ui",
                json!({"view": "search", "query": at_bound, "refresh": false})
            ),
            Sender::Ui
        )
        .is_ok()
    );
    let over = format!("{at_bound}x");
    assert_eq!(
        decode(
            &browse_frame(
                "ui",
                json!({"view": "search", "query": over, "refresh": false})
            ),
            Sender::Ui
        )
        .unwrap_err(),
        IpcError::Bounds
    );
    // Only the page may search.
    assert_eq!(
        decode(
            &browse_frame(
                "player",
                json!({"view": "search", "query": "x", "refresh": false})
            ),
            Sender::Player
        )
        .unwrap_err(),
        IpcError::NotAllowed
    );
    // A request without query serializes as before, so the existing views keep their exact JSON.
    let plain = AppleBrowseRequest {
        view: AppleBrowseView::Recent,
        detail: None,
        cursor: None,
        refresh: false,
        query: None,
    };
    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        json!({"view": "recent", "refresh": false})
    );
    // Search is its own flag: off when disconnected, on when connected, absent in older state reads as off.
    assert!(!AppleBrowseEnabled::NONE.is_enabled(AppleBrowseView::Search));
    assert!(AppleBrowseEnabled::CONNECTED.is_enabled(AppleBrowseView::Search));
    let old: AppleBrowseEnabled = serde_json::from_value(json!({
        "recommendations": true, "recent": true, "librarySongs": true, "libraryAlbums": true,
        "libraryArtists": true, "favorites": true, "libraryPlaylists": true, "playlistTracks": true,
        "albumTracks": true, "artistAlbums": true
    }))
    .unwrap();
    assert!(!old.search);
    assert!(!old.genres);
    assert!(!old.charts);
    assert!(!AppleBrowseEnabled::NONE.is_enabled(AppleBrowseView::Genres));
    assert!(!AppleBrowseEnabled::NONE.is_enabled(AppleBrowseView::Charts));
    assert!(AppleBrowseEnabled::CONNECTED.is_enabled(AppleBrowseView::Genres));
    assert!(AppleBrowseEnabled::CONNECTED.is_enabled(AppleBrowseView::Charts));
}

#[test]
fn apple_browse_outbound_messages_have_exact_json() {
    use crate::{
        AppleBrowseArtKey, AppleBrowseCard, AppleBrowseEnabled, AppleBrowseFailure,
        AppleBrowseItem, AppleBrowseSongRow, AppleRowAvailability, CollectionScope,
        MAX_APPLE_BROWSE_ROWS, MAX_FRAME_BYTES, Outbound, ResourceKind, ResourceNamespace,
        ResourceProvider, ResourceRef,
    };
    use banana_core::ids::{CatalogId, TrackIdentity};
    use banana_core::track::{PlainText, TrackMeta};

    let apple = |namespace, kind, id: &str| ResourceRef {
        provider: ResourceProvider::AppleMusic,
        namespace,
        kind,
        id: id.into(),
    };
    // Additive state event after authorization: provider, generation and collection flags, all in camelCase.
    let state = Outbound::AppleBrowseState {
        provider: ResourceProvider::AppleMusic,
        generation: 3,
        enabled: AppleBrowseEnabled::CONNECTED,
    };
    assert_eq!(
        serde_json::to_value(&state).unwrap(),
        json!({
            "op": "appleBrowseState",
            "payload": {
                "provider": "appleMusic",
                "generation": 3,
                "enabled": {
                    "recommendations": true,
                    "recent": true,
                    "librarySongs": true,
                    "libraryAlbums": true,
                    "libraryArtists": true,
                    "favorites": true,
                    "libraryPlaylists": true,
                    "playlistTracks": true,
                    "albumTracks": true,
                    "artistAlbums": true,
                    "artistSingles": true,
                    "artistAppearsOn": true,
                    "search": true,
                    "genres": true,
                    "charts": true
                }
            }
        })
    );
    // The page fixture: inbound id, provider, account generation, exact view/detail scope, collection key + revision,
    // bounded typed rows with occurrence keys and positions, opaque next cursor.
    let track = TrackMeta {
        identity: TrackIdentity::Catalog(CatalogId::new("123").unwrap()),
        library_id: None,
        title: PlainText::sanitize("Song 123"),
        artist: PlainText::sanitize("Artist"),
        album: None,
        duration_ms: Some(180_000),
    };
    let collection = CollectionScope {
        provider: ResourceProvider::AppleMusic,
        key: "c1".into(),
        revision: 2,
    };
    let page = Outbound::AppleBrowsePage {
        id: 11,
        provider: ResourceProvider::AppleMusic,
        generation: 3,
        view: AppleBrowseView::LibrarySongs,
        detail: None,
        collection: collection.clone(),
        items: vec![
            AppleBrowseItem::Song(AppleBrowseSongRow {
                popular: false,
                genre_names: Vec::new(),
                occurrence_key: "w3-7-0".into(),
                position: 0,
                track: track.clone(),
                availability: AppleRowAvailability::Playable,
                art_key: AppleBrowseArtKey::new("b7-0"),
                year: None,
                lyric: None,
            }),
            AppleBrowseItem::Song(AppleBrowseSongRow {
                popular: false,
                genre_names: Vec::new(),
                occurrence_key: "w3-7-1".into(),
                position: 1,
                track: track.clone(),
                availability: AppleRowAvailability::Playable,
                art_key: None,
                year: None,
                lyric: None,
            }),
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple(ResourceNamespace::Library, ResourceKind::Playlist, "d9"),
                title: "Road trip".into(),
                subtitle: Some("Made for You".into()),
                track_count: Some(12),
                catalog_id: None,
                art_key: AppleBrowseArtKey::new("b7-2"),
                year: None,
                can_add: false,
                can_delete: false,
                mix_line: None,
            }),
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple(ResourceNamespace::Catalog, ResourceKind::Playlist, "d10"),
                title: "Catalog list".into(),
                subtitle: None,
                track_count: None,
                catalog_id: Some("pl.9".into()),
                art_key: None,
                year: None,
                can_add: false,
                can_delete: false,
                mix_line: None,
            }),
        ],
        next_cursor: Some("k14".into()),
        total: None,
    };
    assert_eq!(
        serde_json::to_value(&page).unwrap(),
        json!({
            "op": "appleBrowsePage",
            "payload": {
                "id": 11,
                "provider": "appleMusic",
                "generation": 3,
                "view": "librarySongs",
                "collection": {"provider": "appleMusic", "key": "c1", "revision": 2},
                "items": [
                    {
                        "kind": "song",
                        "occurrenceKey": "w3-7-0",
                        "position": 0,
                        "track": serde_json::to_value(&track).unwrap(),
                        "availability": "playable",
                        "artKey": "b7-0"
                    },
                    {
                        "kind": "song",
                        "occurrenceKey": "w3-7-1",
                        "position": 1,
                        "track": serde_json::to_value(&track).unwrap(),
                        "availability": "playable"
                    },
                    {
                        "kind": "card",
                        "reference": {"provider": "appleMusic", "namespace": "library", "kind": "playlist", "id": "d9"},
                        "title": "Road trip",
                        "subtitle": "Made for You",
                        "trackCount": 12,
                        "artKey": "b7-2"
                    },
                    {
                        "kind": "card",
                        "reference": {"provider": "appleMusic", "namespace": "catalog", "kind": "playlist", "id": "d10"},
                        "title": "Catalog list",
                        "catalogId": "pl.9"
                    }
                ],
                "next_cursor": "k14"
            }
        })
    );
    // The same field names as `appleSearchResults` for the id and other payload fields; optional detail/cursor omit.
    let scoped = Outbound::AppleBrowsePage {
        id: 12,
        provider: ResourceProvider::AppleMusic,
        generation: 3,
        view: AppleBrowseView::PlaylistTracks,
        detail: Some(apple(
            ResourceNamespace::Library,
            ResourceKind::Playlist,
            "d9",
        )),
        collection,
        items: Vec::new(),
        next_cursor: None,
        total: None,
    };
    assert_eq!(
        serde_json::to_value(&scoped).unwrap(),
        json!({
            "op": "appleBrowsePage",
            "payload": {
                "id": 12,
                "provider": "appleMusic",
                "generation": 3,
                "view": "playlistTracks",
                "detail": {"provider": "appleMusic", "namespace": "library", "kind": "playlist", "id": "d9"},
                "collection": {"provider": "appleMusic", "key": "c1", "revision": 2},
                "items": []
            }
        })
    );
    // Every failure code has a closed camelCase wire name; detail rides along when the request had one.
    for (code, expected) in [
        (AppleBrowseFailure::Timeout, "timeout"),
        (AppleBrowseFailure::Busy, "busy"),
        (AppleBrowseFailure::Offline, "offline"),
        (AppleBrowseFailure::Forbidden, "forbidden"),
        (AppleBrowseFailure::Expired, "expired"),
        (AppleBrowseFailure::Malformed, "malformed"),
        (AppleBrowseFailure::NotConnected, "notConnected"),
        (AppleBrowseFailure::NotFound, "notFound"),
        (AppleBrowseFailure::InvalidRequest, "invalidRequest"),
        (AppleBrowseFailure::Stale, "stale"),
        (AppleBrowseFailure::Unavailable, "unavailable"),
        (
            AppleBrowseFailure::FavoritesUnavailable,
            "favoritesUnavailable",
        ),
    ] {
        let failed = Outbound::AppleBrowseFailed {
            id: 4,
            provider: ResourceProvider::AppleMusic,
            generation: 3,
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(apple(
                ResourceNamespace::Library,
                ResourceKind::Playlist,
                "d9",
            )),
            code,
        };
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            json!({
                "op": "appleBrowseFailed",
                "payload": {
                    "id": 4,
                    "provider": "appleMusic",
                    "generation": 3,
                    "view": "playlistTracks",
                    "detail": {"provider": "appleMusic", "namespace": "library", "kind": "playlist", "id": "d9"},
                    "code": expected
                }
            })
        );
    }
    let plain = Outbound::AppleBrowseFailed {
        id: 5,
        provider: ResourceProvider::AppleMusic,
        generation: 0,
        view: AppleBrowseView::Favorites,
        detail: None,
        code: AppleBrowseFailure::FavoritesUnavailable,
    };
    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        json!({
            "op": "appleBrowseFailed",
            "payload": {"id": 5, "provider": "appleMusic", "generation": 0, "view": "favorites", "code": "favoritesUnavailable"}
        })
    );
    // The high-resolution answer: the request it answers, the path the page showed and the local path of the large one.
    let hires = Outbound::AppleHiResArt {
        request: 5,
        art_url: "/art/0123456789abcdef0123456789abcdef.jpg".into(),
        hires_url: "/art/fedcba9876543210fedcba9876543210.png".into(),
    };
    assert_eq!(
        serde_json::to_value(&hires).unwrap(),
        json!({
            "op": "appleHiResArt",
            "payload": {
                "request": 5,
                "art_url": "/art/0123456789abcdef0123456789abcdef.jpg",
                "hires_url": "/art/fedcba9876543210fedcba9876543210.png"
            }
        })
    );
    // Art keys are strictly bounded opaque handles: no URL, path, empty text or over-long value.
    let longest_key = "k".repeat(crate::MAX_APPLE_BROWSE_ART_KEY_BYTES);
    for valid in ["b1e-4", "A_b-9", longest_key.as_str()] {
        assert_eq!(
            AppleBrowseArtKey::new(valid).expect("valid key").as_str(),
            valid
        );
        assert_eq!(
            serde_json::to_value(AppleBrowseArtKey::new(valid).unwrap()).unwrap(),
            json!(valid)
        );
    }
    let overlong_key = "k".repeat(crate::MAX_APPLE_BROWSE_ART_KEY_BYTES + 1);
    for bad in [
        "",
        "a b",
        "a/b",
        "/art/0123456789abcdef0123456789abcdef.jpg",
        "https://example.test/x",
        "a.b",
        overlong_key.as_str(),
    ] {
        assert!(AppleBrowseArtKey::new(bad).is_none(), "{bad:?}");
        assert!(
            serde_json::from_value::<AppleBrowseArtKey>(json!(bad)).is_err(),
            "{bad:?}"
        );
    }
    // A full bounded page with keys on every row still fits the transport frame.
    let rows: Vec<AppleBrowseItem> = (0..MAX_APPLE_BROWSE_ROWS)
        .map(|n| {
            AppleBrowseItem::Song(AppleBrowseSongRow {
                popular: false,
                genre_names: Vec::new(),
                occurrence_key: format!("w3-7-{n}"),
                position: n as u32,
                track: TrackMeta {
                    title: PlainText::sanitize(&"t".repeat(crate::MAX_APPLE_ROW_TEXT_BYTES)),
                    artist: PlainText::sanitize(&"a".repeat(crate::MAX_APPLE_ROW_TEXT_BYTES)),
                    album: Some(PlainText::sanitize(
                        &"b".repeat(crate::MAX_APPLE_ROW_TEXT_BYTES),
                    )),
                    ..track.clone()
                },
                availability: AppleRowAvailability::Playable,
                art_key: AppleBrowseArtKey::new(format!("b7-{n}")),
                year: Some(2999),
                lyric: None,
            })
        })
        .collect();
    let full = Outbound::AppleBrowsePage {
        id: 13,
        provider: ResourceProvider::AppleMusic,
        generation: 3,
        view: AppleBrowseView::LibrarySongs,
        detail: None,
        collection: CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: "c1".into(),
            revision: 1,
        },
        items: rows,
        next_cursor: Some("k15".into()),
        total: None,
    };
    let encoded = encode(&full).expect("a full bounded page fits one frame");
    assert!(encoded.len() <= MAX_FRAME_BYTES + 4);
    // The debug line of a browse inbound never carries opaque handle values.
    let (_, message) = decode(
        &browse_frame(
            "ui",
            json!({
                "view": "playlistTracks",
                "detail": apple_playlist_ref("d7"),
                "cursor": "k12",
                "refresh": false
            }),
        ),
        Sender::Ui,
    )
    .unwrap();
    let debug = format!("{message:?}");
    assert!(!debug.contains("d7") && !debug.contains("k12"));
}

#[test]
fn shared_reference_and_collection_fixtures_keep_providers_and_namespaces_distinct() {
    use crate::{CollectionScope, ResourceKind, ResourceNamespace, ResourceProvider, ResourceRef};
    let reference = |provider, namespace, kind, id: &str| ResourceRef {
        provider,
        namespace,
        kind,
        id: id.into(),
    };
    // The same raw ID ("123") in Apple's library and catalog namespaces, and in other providers, stays distinct.
    let apple_library = reference(
        ResourceProvider::AppleMusic,
        ResourceNamespace::Library,
        ResourceKind::Playlist,
        "123",
    );
    let apple_catalog = reference(
        ResourceProvider::AppleMusic,
        ResourceNamespace::Catalog,
        ResourceKind::Playlist,
        "123",
    );
    let local = reference(
        ResourceProvider::OnThisPc,
        ResourceNamespace::Local,
        ResourceKind::Playlist,
        "123",
    );
    let soundcloud = reference(
        ResourceProvider::SoundCloud,
        ResourceNamespace::Catalog,
        ResourceKind::Playlist,
        "123",
    );
    // A fixture-only second provider proves the shared types are not Apple-hardcoded.
    let fixture = reference(
        ResourceProvider::Fixture,
        ResourceNamespace::Fixture,
        ResourceKind::Playlist,
        "123",
    );
    let all = [
        apple_library,
        apple_catalog,
        local,
        soundcloud,
        fixture.clone(),
    ];
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            assert_eq!(i == j, a == b, "{a:?} vs {b:?}");
        }
    }
    // Exact JSON: the provider, namespace and kind stay explicit in data crossing to the page.
    assert_eq!(
        serde_json::to_value(&fixture).unwrap(),
        json!({"provider": "fixture", "namespace": "fixture", "kind": "playlist", "id": "123"})
    );
    assert_eq!(
        serde_json::to_value(reference(
            ResourceProvider::AppleMusic,
            ResourceNamespace::Library,
            ResourceKind::Album,
            "d4"
        ))
        .unwrap(),
        json!({"provider": "appleMusic", "namespace": "library", "kind": "album", "id": "d4"})
    );
    // A provider-qualified remote collection scope carries an opaque key and revision; provider stays explicit.
    let apple_scope = CollectionScope {
        provider: ResourceProvider::AppleMusic,
        key: "c1".into(),
        revision: 2,
    };
    let fixture_scope = CollectionScope {
        provider: ResourceProvider::Fixture,
        key: "c1".into(),
        revision: 2,
    };
    assert_ne!(apple_scope, fixture_scope);
    assert_eq!(
        serde_json::to_value(&fixture_scope).unwrap(),
        json!({"provider": "fixture", "key": "c1", "revision": 2})
    );
    // The same raw handle text in Apple catalog vs library namespaces yields different typed references.
    let handle = "d9";
    let library_ref = reference(
        ResourceProvider::AppleMusic,
        ResourceNamespace::Library,
        ResourceKind::Playlist,
        handle,
    );
    let catalog_ref = reference(
        ResourceProvider::AppleMusic,
        ResourceNamespace::Catalog,
        ResourceKind::Playlist,
        handle,
    );
    assert_ne!(library_ref, catalog_ref);
}

/// A cover is asked for by token only: exact fields, bounded lists, and never an address.
#[test]
fn cover_demand_and_misses_decode_from_the_page_only_and_within_their_bounds() {
    let token = "0123456789abcdef0123456789abcdef";
    let run = |op: &str, payload: Value| decode(&input(&envelope("ui", op, payload)), Sender::Ui);
    let want = json!({"token": token, "revision": 1, "visibility": "visible"});
    let demand = |add: Vec<Value>, remove: Vec<&str>| json!({"generation": 1, "subscription": 9, "sequence": 2, "add": add, "remove": remove});
    let Ok((_, Inbound::AppleArtDemand(decoded))) =
        run("appleArtDemand", demand(vec![want.clone()], vec![token]))
    else {
        panic!("a valid demand decodes");
    };
    assert_eq!(decoded.add[0].visibility, ArtVisibility::Visible);
    assert_eq!(
        ArtTokenText::from_bytes(decoded.remove[0].bytes()),
        decoded.add[0].token,
        "a token survives the way to bytes and back"
    );
    assert!(run("appleArtDemand", demand(vec![want.clone(); 64], vec![])).is_ok());
    assert_eq!(
        run(
            "appleArtDemand",
            demand(vec![want.clone(); 64], vec![token])
        )
        .unwrap_err(),
        IpcError::Bounds
    );
    for bad in [
        demand(
            vec![json!({"token": token.to_uppercase(), "revision": 1, "visibility": "visible"})],
            vec![],
        ),
        demand(
            vec![json!({"token": token, "revision": 1, "visibility": "current"})],
            vec![],
        ),
        demand(
            vec![json!({"token": token, "revision": 1, "visibility": "near", "url": "https://x"})],
            vec![],
        ),
        demand(vec![], vec!["https://is1-ssl.mzstatic.com/x.jpg"]),
        json!({"generation": 1, "sequence": 2, "add": [], "remove": []}),
        Value::Null,
    ] {
        assert_eq!(
            run("appleArtDemand", bad.clone()).unwrap_err(),
            IpcError::Schema,
            "{bad}"
        );
    }
    let miss = |url: &str| json!({"generation": 1, "token": token, "revision": 1, "art_url": url});
    let shown = "/art/0123456789abcdef0123456789abcdef.jpg";
    let (_, message) = run("appleArtMiss", miss(shown)).unwrap();
    assert!(matches!(&message, Inbound::AppleArtMiss(miss) if miss.art_url == shown));
    assert!(
        !format!("{message:?}").contains("0123"),
        "neither the token nor the path is ever formatted"
    );
    assert_eq!(
        run(
            "appleArtMiss",
            miss("https://is1-ssl.mzstatic.com/x/300x300bb.jpg")
        )
        .unwrap_err(),
        IpcError::Bounds
    );
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        for (op, payload) in [
            ("appleArtDemand", demand(vec![], vec![])),
            ("appleArtMiss", miss(shown)),
        ] {
            assert_eq!(
                decode(&input(&envelope(name, op, payload)), sender).unwrap_err(),
                IpcError::NotAllowed
            );
        }
    }
}

#[test]
fn a_page_cover_message_names_its_page_and_items_and_fits_one_frame() {
    let record = |n: u8| ArtRecord {
        token: ArtTokenText::from_bytes([n; 16]),
        revision: u32::MAX,
        state: ArtStatus::Ready,
        art_url: Some(format!("/art/{}.jpg", "f".repeat(32))),
        retry_ms: Some(u32::MAX),
    };
    let page = ArtPage::Browse {
        generation: 3,
        collection: CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: "c7".into(),
            revision: 2,
        },
    };
    let one = Outbound::AppleArtPage {
        generation: 4,
        page: page.clone(),
        items: vec![PageArtBinding {
            slot: ArtSlot::Item {
                key: AppleBrowseArtKey::new("b1-0").unwrap(),
                id: "w3-1-0".into(),
            },
            art: ArtRecord {
                state: ArtStatus::Registered,
                art_url: None,
                retry_ms: None,
                ..record(1)
            },
        }],
    };
    assert_eq!(
        serde_json::to_value(&one).unwrap(),
        json!({"op": "appleArtPage", "payload": {
            "generation": 4,
            "page": {"kind": "browse", "generation": 3,
                "collection": {"provider": "appleMusic", "key": "c7", "revision": 2}},
            "items": [{
                "slot": {"kind": "item", "key": "b1-0", "id": "w3-1-0"},
                "art": {"token": "01".repeat(16), "revision": u32::MAX, "state": "registered"}
            }]
        }})
    );
    let id = banana_core::ids::CatalogId::new("10").unwrap();
    let picture = ArtSlot::Picture {
        role: ArtistArtKind::Song,
        id,
    };
    assert_eq!(
        serde_json::to_value((ArtPage::Search { query: 9 }, picture)).unwrap(),
        json!([{"kind": "search", "query": 9}, {"kind": "picture", "role": "song", "id": "10"}])
    );
    let full = Outbound::AppleArtPage {
        generation: u32::MAX,
        page,
        items: (0..MAX_ART_RECORDS as u8)
            .map(|n| PageArtBinding {
                slot: ArtSlot::Item {
                    key: AppleBrowseArtKey::new("k".repeat(64)).unwrap(),
                    id: "r".repeat(64),
                },
                art: record(n),
            })
            .collect(),
    };
    assert!(encode(&full).unwrap().len() < MAX_FRAME_BYTES);
}

#[test]
fn a_full_cover_message_has_the_agreed_shape_and_fits_one_frame() {
    let record = |n: u8| ArtRecord {
        token: ArtTokenText::from_bytes([n; 16]),
        revision: u32::MAX,
        state: ArtStatus::Ready,
        art_url: Some(format!("/art/{}.jpg", "f".repeat(32))),
        retry_ms: Some(u32::MAX),
    };
    let one = Outbound::AppleArtBindings {
        generation: 4,
        reset: true,
        items: vec![QueueArtBinding {
            entry: banana_core::ids::EntryId::from_raw(7),
            art: ArtRecord {
                retry_ms: None,
                ..record(1)
            },
        }],
    };
    assert_eq!(
        serde_json::to_value(&one).unwrap(),
        json!({"op": "appleArtBindings", "payload": {"generation": 4, "reset": true, "items": [
            {"entry": 7, "art": {"token": "01".repeat(16), "revision": u32::MAX, "state": "ready",
             "artUrl": format!("/art/{}.jpg", "f".repeat(32))}}
        ]}})
    );
    assert!(!format!("{one:?}").contains("ffff"), "{one:?}");
    let full = Outbound::AppleArtBindings {
        generation: u32::MAX,
        reset: false,
        items: (0..MAX_ART_RECORDS as u8)
            .map(|n| QueueArtBinding {
                entry: banana_core::ids::EntryId::from_raw(u64::MAX),
                art: record(n),
            })
            .collect(),
    };
    assert!(encode(&full).unwrap().len() < MAX_FRAME_BYTES / 2);
    let states = Outbound::AppleArtState {
        generation: 4,
        items: vec![ArtRecord {
            state: ArtStatus::Failed,
            art_url: None,
            retry_ms: Some(1500),
            ..record(2)
        }],
    };
    assert_eq!(
        serde_json::to_value(&states).unwrap(),
        json!({"op": "appleArtState", "payload": {"generation": 4, "items": [
            {"token": "02".repeat(16), "revision": u32::MAX, "state": "failed", "retryMs": 1500}
        ]}})
    );
}

#[test]
fn a_soundcloud_playlist_answer_names_what_was_queued_and_what_was_left_out() {
    let answer = Outbound::SoundCloudPlaylist {
        queued: 2,
        total: 4,
        skipped: vec![
            SoundCloudSkipped {
                position: 3,
                title: Some(banana_core::track::PlainText::sanitize("Song")),
                reason: SoundCloudSkipReason::Preview,
            },
            SoundCloudSkipped {
                position: 4,
                title: None,
                reason: SoundCloudSkipReason::Credit,
            },
        ],
        omitted: 0,
        capped: false,
    };
    assert_eq!(
        serde_json::to_value(&answer).unwrap(),
        json!({"op": "soundCloudPlaylist", "payload": {
            "queued": 2,
            "total": 4,
            "skipped": [
                {"position": 3, "title": "Song", "reason": "preview"},
                {"position": 4, "reason": "credit"},
            ],
            "omitted": 0,
            "capped": false,
        }})
    );
    assert_eq!(
        serde_json::to_value(SoundCloudSkipReason::Unavailable).unwrap(),
        json!("unavailable")
    );
}

#[test]
fn provider_search_and_addon_switch_decode_from_ui_only_with_bounded_fields() {
    let run = |op: &str, payload: Value| decode(&input(&envelope("ui", op, payload)), Sender::Ui);

    let (_, message) = run(
        "providerSearch",
        json!({"source": "soundcloud", "query": "  night drive  "}),
    )
    .unwrap();
    match message {
        Inbound::ProviderSearch { source, query } => {
            assert_eq!(source, "soundcloud");
            assert_eq!(query, "night drive");
        }
        other => panic!("expected ProviderSearch, got {other:?}"),
    }
    for bad in [
        json!({"source": "SoundCloud", "query": "a"}),
        json!({"source": "s", "query": "a"}),
        json!({"source": "soundcloud", "query": "   "}),
        json!({"source": "soundcloud", "query": "a".repeat(121)}),
    ] {
        assert_eq!(
            run("providerSearch", bad.clone()).unwrap_err(),
            IpcError::Bounds
        );
        assert_eq!(
            run("providerSearchCatalog", bad).unwrap_err(),
            IpcError::Bounds
        );
    }
    let (_, message) = run(
        "providerSearchCatalog",
        json!({"source": "soundcloud", "query": " inoqx "}),
    )
    .unwrap();
    assert!(matches!(
        message,
        Inbound::ProviderSearchCatalog { ref source, ref query } if source == "soundcloud" && query == "inoqx"
    ));
    assert_eq!(
        run(
            "providerSearch",
            json!({"source": "soundcloud", "query": "a", "extra": 1})
        )
        .unwrap_err(),
        IpcError::Schema
    );

    // A page of an artist's tracks: the first has no cursor, a later one hands back the cursor it was given.
    let (_, message) = run(
        "providerArtistTracks",
        json!({"source": "soundcloud", "ref": " https://soundcloud.com/uploader "}),
    )
    .unwrap();
    assert!(matches!(
        message,
        Inbound::ProviderArtistTracks { ref source, ref target, cursor: None }
            if source == "soundcloud" && target == "https://soundcloud.com/uploader"
    ));
    let (_, message) = run(
        "providerArtistTracks",
        json!({"source": "soundcloud", "ref": "https://soundcloud.com/uploader", "cursor": "o=1234&n=2"}),
    )
    .unwrap();
    assert!(matches!(
        message,
        Inbound::ProviderArtistTracks { cursor: Some(ref cursor), .. } if cursor == "o=1234&n=2"
    ));
    for bad in [
        json!({"source": "soundcloud", "ref": "https://soundcloud.com/uploader", "cursor": ""}),
        json!({"source": "soundcloud", "ref": "https://soundcloud.com/uploader", "cursor": "a b"}),
        json!({"source": "soundcloud", "ref": "https://soundcloud.com/uploader", "cursor": "a".repeat(401)}),
        json!({"source": "soundcloud", "ref": "https://soundcloud.com/<bad>"}),
        json!({"source": "S", "ref": "https://soundcloud.com/uploader"}),
    ] {
        assert_eq!(
            run("providerArtistTracks", bad).unwrap_err(),
            IpcError::Bounds
        );
    }
    assert_eq!(
        run(
            "providerArtistTracks",
            json!({"source": "soundcloud", "ref": "https://soundcloud.com/uploader", "extra": 1})
        )
        .unwrap_err(),
        IpcError::Schema
    );

    // A page of the signed-in account's library: a known list, and the cursor it was given.
    for (word, want) in [
        ("likes", banana_addon::LibraryList::Likes),
        ("playlists", banana_addon::LibraryList::Playlists),
        ("likedPlaylists", banana_addon::LibraryList::LikedPlaylists),
        ("following", banana_addon::LibraryList::Following),
    ] {
        let (_, message) = run(
            "providerLibrary",
            json!({"source": "soundcloud", "list": word, "cursor": "likes~7~offset=1"}),
        )
        .unwrap();
        assert!(matches!(
            message,
            Inbound::ProviderLibrary { ref source, list, cursor: Some(ref cursor) }
                if source == "soundcloud" && list == want && cursor == "likes~7~offset=1"
        ));
        assert!(!format!("{message:?}").contains("offset=1"));
    }
    for (bad, why) in [
        (json!({"source": "S", "list": "likes"}), IpcError::Bounds),
        (
            json!({"source": "soundcloud", "list": "likes", "cursor": "a b"}),
            IpcError::Bounds,
        ),
        (
            json!({"source": "soundcloud", "list": "reposts"}),
            IpcError::Schema,
        ),
        (json!({"source": "soundcloud"}), IpcError::Schema),
        (
            json!({"source": "soundcloud", "list": "likes", "ref": "x"}),
            IpcError::Schema,
        ),
    ] {
        assert_eq!(run("providerLibrary", bad).unwrap_err(), why);
    }

    let (_, message) = run(
        "setAddonEnabled",
        json!({"id": "soundcloud-web", "enabled": true}),
    )
    .unwrap();
    assert!(matches!(
        message,
        Inbound::SetAddonEnabled { ref id, enabled: true } if id == "soundcloud-web"
    ));
    for bad in ["../x", "Upper", "-lead", ""] {
        assert_eq!(
            run("setAddonEnabled", json!({"id": bad, "enabled": false})).unwrap_err(),
            IpcError::Bounds
        );
    }
    assert_eq!(
        run("setAddonEnabled", json!({"id": "a", "enabled": "yes"})).unwrap_err(),
        IpcError::Schema
    );

    let (_, message) = run("installAddon", json!({"id": "spotify-librespot"})).unwrap();
    assert!(matches!(
        message,
        Inbound::InstallAddon { ref id } if id == "spotify-librespot"
    ));
    // Only an add-on Banana lists can be installed, and the page cannot say where from.
    assert_eq!(
        run("installAddon", json!({"id": "my-addon"})).unwrap_err(),
        IpcError::Bounds
    );
    assert_eq!(
        run(
            "installAddon",
            json!({"id": "soundcloud-web", "repo": "someone/else"})
        )
        .unwrap_err(),
        IpcError::Schema
    );
    let (_, message) = run("uninstallAddon", json!({"id": "my-addon"})).unwrap();
    assert!(matches!(
        message,
        Inbound::UninstallAddon { ref id } if id == "my-addon"
    ));
    for bad in ["../x", "Upper", ""] {
        assert_eq!(
            run("uninstallAddon", json!({"id": bad})).unwrap_err(),
            IpcError::Bounds
        );
    }

    for (action, sign_in) in [("signIn", true), ("signOut", false)] {
        let (_, message) = run(
            "addonAccount",
            json!({"id": "spotify-librespot", "action": action}),
        )
        .unwrap();
        assert!(matches!(
            message,
            Inbound::AddonAccount { ref id, sign_in: seen } if id == "spotify-librespot" && seen == sign_in
        ));
    }
    for bad in [
        json!({"id": "a", "action": "status"}),
        json!({"id": "a"}),
        json!({"id": "a", "action": "signIn", "url": "https://example.com"}),
    ] {
        assert_eq!(run("addonAccount", bad).unwrap_err(), IpcError::Schema);
    }
    assert_eq!(
        run("addonAccount", json!({"id": "../x", "action": "signIn"})).unwrap_err(),
        IpcError::Bounds
    );
    let (_, message) = run("openAddonSignIn", json!({"id": "spotify-librespot"})).unwrap();
    assert!(matches!(
        message,
        Inbound::OpenAddonSignIn { ref id, auto: false } if id == "spotify-librespot"
    ));
    let (_, message) = run("openAddonSignIn", json!({"id": "lastfm", "auto": true})).unwrap();
    assert!(matches!(
        message,
        Inbound::OpenAddonSignIn { ref id, auto: true } if id == "lastfm"
    ));
    assert_eq!(
        run("openAddonSignIn", json!({"id": "lastfm", "auto": "yes"})).unwrap_err(),
        IpcError::Schema
    );
    // The page names the add-on only; the address comes from the add-on.
    assert_eq!(
        run(
            "openAddonSignIn",
            json!({"id": "a", "url": "https://example.com"})
        )
        .unwrap_err(),
        IpcError::Schema
    );
    let (_, message) = run("checkAddonUpdates", json!({})).unwrap();
    assert!(matches!(message, Inbound::CheckAddonUpdates));
    assert_eq!(
        run("checkAddonUpdates", json!({"id": "a"})).unwrap_err(),
        IpcError::Schema
    );

    for op in [
        OpName::ProviderSearch,
        OpName::ProviderSearchCatalog,
        OpName::ProviderLookup,
        OpName::ProviderArtist,
        OpName::ProviderCollection,
        OpName::ProviderArtistTracks,
        OpName::ProviderLibrary,
        OpName::ProviderHome,
        OpName::SetAddonEnabled,
        OpName::InstallAddon,
        OpName::UninstallAddon,
        OpName::AddonAccount,
        OpName::OpenAddonSignIn,
        OpName::CheckAddonUpdates,
    ] {
        assert!(allowed(Sender::Ui, op));
        assert!(!allowed(Sender::Player, op));
        assert!(!allowed(Sender::Shell, op));
    }
}

#[test]
fn addons_and_provider_results_have_stable_wire_names() {
    let results = Outbound::ProviderSearchResults {
        source: "soundcloud".into(),
        query_id: 4,
        tracks: Vec::new(),
        credits: vec![Vec::new()],
        dates: vec![None],
        failed: true,
    };
    assert_eq!(
        serde_json::to_value(&results).unwrap(),
        json!({"op": "providerSearchResults",
            "payload": {"source": "soundcloud", "query_id": 4, "tracks": [], "failed": true}})
    );
    // The answer to the lookup of a kept song: the song, or null with why.
    assert_eq!(
        serde_json::to_value(Outbound::ProviderLookup {
            source: "spotify".into(),
            query_id: 9,
            track: None,
            problem: Some(BrowseProblem::RateLimited),
        })
        .unwrap(),
        json!({"op": "providerLookup",
            "payload": {"source": "spotify", "query_id": 9, "track": null, "problem": "rateLimited"}})
    );
    let lookup = |payload: Value| {
        decode(
            &input(&envelope("ui", "providerLookup", payload)),
            Sender::Ui,
        )
    };
    assert!(matches!(
        lookup(json!({"source": "spotify", "ref": " spotify:track:4cOdK2wGLETKBW3PvgPWqT "})).unwrap(),
        (_, Inbound::ProviderLookup { source, target })
            if source == "spotify" && target == "spotify:track:4cOdK2wGLETKBW3PvgPWqT"
    ));
    for bad in [
        json!({"source": "Spotify", "ref": "spotify:track:4cOdK2wGLETKBW3PvgPWqT"}),
        json!({"source": "spotify", "ref": ""}),
        json!({"source": "spotify", "ref": "<a>"}),
    ] {
        assert_eq!(lookup(bad).unwrap_err(), IpcError::Bounds);
    }
    assert_eq!(
        lookup(json!({"source": "spotify", "ref": "x", "title": "y"})).unwrap_err(),
        IpcError::Schema
    );
    // The days of the tracks, in their order. A release date and the day of an upload are told apart.
    let day = |day: &str, uploaded| {
        Some(banana_addon::ProviderDate {
            day: day.into(),
            uploaded,
        })
    };
    assert_eq!(
        serde_json::to_value(Outbound::ProviderSearchResults {
            source: "soundcloud".into(),
            query_id: 4,
            tracks: Vec::new(),
            credits: Vec::new(),
            dates: vec![day("2013", false), None, day("2024-05-01", true)],
            failed: false,
        })
        .unwrap(),
        json!({"op": "providerSearchResults",
            "payload": {"source": "soundcloud", "query_id": 4, "tracks": [], "failed": false,
                "dates": [{"day": "2013"}, null, {"day": "2024-05-01", "uploaded": true}]}})
    );
    let artist = banana_addon::to_artist_view(
        "soundcloud",
        &serde_json::from_value(json!({"id": "soundcloud:users:7", "name": "inoqx",
            "permalink": "https://soundcloud.com/inoqx", "followersCount": 12, "verified": true}))
        .unwrap(),
    )
    .unwrap();
    let collection = banana_addon::to_collection_summary_view(
        "soundcloud",
        &serde_json::from_value(json!({"id": "soundcloud:playlists:9", "title": "LOST FILES",
            "kind": "album", "artist": "inoqx", "permalink": "https://soundcloud.com/inoqx/sets/lost-files",
            "releaseYear": "2025", "trackCount": 8}))
        .unwrap(),
    )
    .unwrap();
    // What a page answer carries beside its tracks: who is credited, why it failed, and later its pictures.
    let credited = Outbound::ProviderArtist {
        source: "spotify".into(),
        query_id: 6,
        artist: None,
        tracks: Vec::new(),
        credits: banana_addon::to_credits(
            "spotify",
            &serde_json::from_value::<Vec<banana_addon::AddonCredit>>(
                json!([{"id": "spotify:artist:0OdUWJ0sBjDrqHygGUXeCF", "name": "Band"}]),
            )
            .unwrap(),
        )
        .into_iter()
        .map(|credit| vec![credit])
        .collect(),
        dates: Vec::new(),
        collections: Vec::new(),
        failed: true,
        problem: Some(BrowseProblem::RateLimited),
    };
    assert_eq!(
        serde_json::to_value(&credited).unwrap(),
        json!({"op": "providerArtist", "payload": {"source": "spotify", "query_id": 6, "tracks": [],
            "credits": [[{"id": "spotify:artist:0OdUWJ0sBjDrqHygGUXeCF", "name": "Band"}]],
            "collections": [], "failed": true, "problem": "rateLimited"}})
    );
    for (problem, word) in [
        (BrowseProblem::Offline, "offline"),
        (BrowseProblem::NotFound, "notFound"),
        (BrowseProblem::SignedOut, "signedOut"),
        (BrowseProblem::TimedOut, "timedOut"),
        (BrowseProblem::Off, "off"),
    ] {
        assert_eq!(serde_json::to_value(problem).unwrap(), json!(word));
    }
    assert_eq!(
        serde_json::to_value(Outbound::ProviderCollection {
            source: "soundcloud".into(),
            query_id: 7,
            collection: None,
            tracks: Vec::new(),
            credits: Vec::new(),
            dates: Vec::new(),
            failed: true,
            problem: None,
        })
        .unwrap(),
        json!({"op": "providerCollection",
            "payload": {"source": "soundcloud", "query_id": 7, "tracks": [], "failed": true}})
    );
    assert_eq!(
        serde_json::to_value(Outbound::ProviderBrowseArt {
            source: "spotify".into(),
            query_id: 6,
            covers: vec![crate::ProviderCover {
                index: 0,
                art_url: "/art/0123456789abcdef0123456789abcdef.jpg".into(),
                of: None,
            }],
        })
        .unwrap(),
        json!({"op": "providerBrowseArt", "payload": {"source": "spotify", "query_id": 6,
            "covers": [{"index": 0, "art_url": "/art/0123456789abcdef0123456789abcdef.jpg"}]}})
    );
    let catalog = Outbound::ProviderSearchCatalog {
        source: "soundcloud".into(),
        query_id: 5,
        artists: vec![artist],
        collections: vec![collection],
        failed: false,
    };
    assert_eq!(
        serde_json::to_value(&catalog).unwrap(),
        json!({"op": "providerSearchCatalog", "payload": {"source": "soundcloud", "query_id": 5,
            "artists": [{"id": "soundcloud:users:7", "name": "inoqx", "permalink": "https://soundcloud.com/inoqx",
                "followersCount": 12, "verified": true}],
            "collections": [{"id": "soundcloud:playlists:9", "title": "LOST FILES", "kind": "album",
                "artist": "inoqx", "permalink": "https://soundcloud.com/inoqx/sets/lost-files",
                "releaseYear": "2025", "trackCount": 8}],
            "failed": false}})
    );
    let covers = Outbound::ProviderSearchArt {
        source: "soundcloud".into(),
        query_id: 4,
        covers: vec![
            crate::ProviderCover {
                index: 2,
                art_url: "/art/0123456789abcdef0123456789abcdef.jpg".into(),
                of: None,
            },
            crate::ProviderCover {
                index: 0,
                art_url: "/art/fedcba9876543210fedcba9876543210.jpg".into(),
                of: Some(crate::CoverOf::Artist),
            },
            crate::ProviderCover {
                index: 1,
                art_url: "/art/00112233445566778899aabbccddeeff.png".into(),
                of: Some(crate::CoverOf::Collection),
            },
        ],
    };
    assert_eq!(
        serde_json::to_value(&covers).unwrap(),
        json!({"op": "providerSearchArt",
            "payload": {"source": "soundcloud", "query_id": 4, "covers": [
                {"index": 2, "art_url": "/art/0123456789abcdef0123456789abcdef.jpg"},
                {"index": 0, "art_url": "/art/fedcba9876543210fedcba9876543210.jpg", "of": "artist"},
                {"index": 1, "art_url": "/art/00112233445566778899aabbccddeeff.png", "of": "collection"}]}})
    );
    let pictures = Outbound::ProviderBrowseArt {
        source: "soundcloud".into(),
        query_id: 5,
        covers: vec![crate::ProviderCover {
            index: 0,
            art_url: "/art/0123456789abcdef0123456789abcdef.jpg".into(),
            of: None,
        }],
    };
    assert_eq!(
        serde_json::to_value(&pictures).unwrap(),
        json!({"op": "providerBrowseArt",
            "payload": {"source": "soundcloud", "query_id": 5, "covers": [
                {"index": 0, "art_url": "/art/0123456789abcdef0123456789abcdef.jpg"}]}})
    );
    let tracks = |next: Option<&str>, failed: bool| Outbound::ProviderArtistTracks {
        source: "soundcloud".into(),
        query_id: 6,
        tracks: Vec::new(),
        dates: Vec::new(),
        next: next.map(str::to_owned),
        partial: false,
        failed,
        problem: None,
    };
    assert_eq!(
        serde_json::to_value(tracks(Some("o=9"), false)).unwrap(),
        json!({"op": "providerArtistTracks",
            "payload": {"source": "soundcloud", "query_id": 6, "tracks": [], "next": "o=9", "failed": false}})
    );
    assert_eq!(
        serde_json::to_value(Outbound::ProviderArtistTracks {
            source: "soundcloud".into(),
            query_id: 6,
            tracks: Vec::new(),
            dates: Vec::new(),
            next: None,
            partial: true,
            failed: false,
            problem: None,
        })
        .unwrap(),
        json!({"op": "providerArtistTracks",
            "payload": {"source": "soundcloud", "query_id": 6, "tracks": [], "partial": true, "failed": false}})
    );
    assert_eq!(
        serde_json::to_value(Outbound::ProviderArtistTracks {
            source: "spotify".into(),
            query_id: 6,
            tracks: Vec::new(),
            dates: Vec::new(),
            next: None,
            partial: false,
            failed: true,
            problem: Some(crate::BrowseProblem::NotFound),
        })
        .unwrap(),
        json!({"op": "providerArtistTracks",
            "payload": {"source": "spotify", "query_id": 6, "tracks": [], "failed": true, "problem": "notFound"}})
    );
    let library = |next: Option<&str>, problem| Outbound::ProviderLibrary {
        source: "soundcloud".into(),
        query_id: 7,
        list: banana_addon::LibraryList::LikedPlaylists,
        tracks: Vec::new(),
        credits: Vec::new(),
        collections: Vec::new(),
        artists: Vec::new(),
        next: next.map(str::to_owned),
        partial: next.is_some(),
        failed: next.is_none(),
        problem,
    };
    assert_eq!(
        serde_json::to_value(library(Some("o=9"), None)).unwrap(),
        json!({"op": "providerLibrary", "payload": {"source": "soundcloud", "query_id": 7,
            "list": "likedPlaylists", "next": "o=9", "partial": true, "failed": false}})
    );
    assert_eq!(
        serde_json::to_value(library(None, Some(crate::BrowseProblem::SignedOut))).unwrap(),
        json!({"op": "providerLibrary", "payload": {"source": "soundcloud", "query_id": 7,
            "list": "likedPlaylists", "failed": true, "problem": "signedOut"}})
    );
    assert_eq!(
        serde_json::to_value(tracks(None, true)).unwrap(),
        json!({"op": "providerArtistTracks",
            "payload": {"source": "soundcloud", "query_id": 6, "tracks": [], "failed": true}})
    );
    assert_eq!(
        serde_json::to_value(Outbound::Addons {
            addons: Vec::new(),
            can_check_updates: false,
            checking_updates: false,
        })
        .unwrap(),
        json!({"op": "addons", "payload": {"addons": []}})
    );
    assert_eq!(
        serde_json::to_value(Outbound::Addons {
            addons: Vec::new(),
            can_check_updates: true,
            checking_updates: false,
        })
        .unwrap(),
        json!({"op": "addons", "payload": {"addons": [], "can_check_updates": true}})
    );
}

#[test]
fn a_position_message_is_small_and_names_its_song() {
    let position = Outbound::Position {
        entry: banana_core::ids::EntryId::from_raw(7),
        position_ms: 61_250,
        age_ms: 0,
    };
    assert_eq!(
        serde_json::to_value(&position).unwrap(),
        json!({"op": "position", "payload": {"entry": 7, "position_ms": 61_250}})
    );
    // A report that waited says how long.
    let aged = Outbound::Position {
        entry: banana_core::ids::EntryId::from_raw(7),
        position_ms: 61_250,
        age_ms: 140,
    };
    assert_eq!(
        serde_json::to_value(&aged).unwrap(),
        json!({"op": "position", "payload": {"entry": 7, "position_ms": 61_250, "age_ms": 140}})
    );
}

#[test]
fn soloist_operations_accept_only_exact_ui_payloads_and_never_print_the_key() {
    let run = |sender, op, payload| {
        decode(
            &input(&envelope(sender, op, payload)),
            if sender == "ui" {
                Sender::Ui
            } else {
                Sender::Shell
            },
        )
    };
    for op in [
        "soloistState",
        "soloistPick",
        "soloistPair",
        "soloistCancel",
        "soloistRemove",
        "soloistGuideClosed",
    ] {
        assert!(matches!(
            run("ui", op, json!({})),
            Ok((7, Inbound::Soloist(_)))
        ));
        assert_eq!(
            run("ui", op, json!({"path":"C:/a.zip"})).unwrap_err(),
            IpcError::Schema
        );
        assert_eq!(
            run("shell", op, json!({})).unwrap_err(),
            IpcError::NotAllowed
        );
    }
    let (_, message) = run("ui", "soloistKey", json!({"key":"made-up-key"})).unwrap();
    assert!(!format!("{message:?}").contains("made-up-key"));
    assert!(matches!(
        message,
        Inbound::Soloist(SoloistOp::Key(key)) if key.expose_secret() == "made-up-key"
    ));
    assert_eq!(
        run("ui", "soloistKey", json!({"key":"k".repeat(4097)})).unwrap_err(),
        IpcError::Bounds
    );
    assert!(matches!(
        run("ui", "setUseSoloist", json!({"on":false})),
        Ok((7, Inbound::Soloist(SoloistOp::Use(false))))
    ));
    assert!(matches!(
        run("ui", "openSoloistPage", json!({"page":"key"})),
        Ok((7, Inbound::Soloist(SoloistOp::OpenPage(SoloistPage::Key))))
    ));
    assert_eq!(
        run(
            "ui",
            "openSoloistPage",
            json!({"page":"https://example.com/"})
        )
        .unwrap_err(),
        IpcError::Schema
    );
}
