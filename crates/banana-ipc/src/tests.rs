use super::*;
use banana_core::player::{PlayerCommand, PlayerReport};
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
            "search addSoundCloudLink playNext addToEnd playNow startCollection resolveKeepQueue move remove clearQueue jump next previous togglePlay seekPreview seekCommit seekCancel setShuffle setRepeat undo retryEntry skipUnavailable setVolume signOut requestDiagnostics requestLibrary requestSettings setSetting addFolder removeFolder rescan clearArtCache appleSignIn appleSignOut appleRetry appleSearch appleArtist appleBrowse",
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
    }) = message
    else {
        panic!("expected collection request");
    };
    assert_eq!(start_at, 3);
    assert_eq!(source.title.as_str(), "<literal>");
    assert!(tracks.is_empty());
    let snake_case = json!({"source": payload["source"].clone(), "start_at": 3});
    assert_eq!(run(snake_case).unwrap_err(), IpcError::Schema);
    payload["tracks"] = json!([]);
    assert_eq!(run(payload).unwrap_err(), IpcError::Schema);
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

#[test]
fn bridge_origin_is_checked_before_size_and_rate() {
    let mut limiter = RateLimiter::new();
    for uri in [
        "https://banana.localhost",
        "https://banana.localhost/",
        "https://banana.localhost/path",
    ] {
        assert!(admit(uri, "", &mut limiter, 0).is_ok());
    }
    let oversize = "a".repeat(MAX_FRAME_BYTES + 1);
    for uri in [
        "https://banana.localhost.evil.com/",
        "https://banana.localhost:443/",
        "https://banana.localhost@evil.com/",
        "https://banana.evil.com/",
        "http://banana.localhost/",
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
fn folder_operations_decode_only_on_ui_and_require_the_exact_payload() {
    for (op, payload) in [
        ("addFolder", json!({})),
        ("removeFolder", json!({"index":15})),
        ("rescan", json!({})),
        ("clearArtCache", json!({})),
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
    for name in ["addFolder", "rescan", "clearArtCache"] {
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
        OpName::AddSoundCloudLink,
        OpName::PlayNext,
        OpName::AddToEnd,
        OpName::PlayNow,
        OpName::StartCollection,
        OpName::ResolveKeepQueue,
        OpName::Move,
        OpName::MoveTo,
        OpName::Remove,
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
        OpName::SetSetting,
        OpName::WindowTheme,
        OpName::WindowMode,
        OpName::AddFolder,
        OpName::RemoveFolder,
        OpName::Rescan,
        OpName::ClearArtCache,
        OpName::AppleSignIn,
        OpName::AppleSignOut,
        OpName::AppleRetry,
        OpName::AppleSearch,
        OpName::AppleArtist,
        OpName::AppleBrowse,
        OpName::AppleHiResArt,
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
    assert_eq!(actual.len(), 42);
    assert_eq!(
        actual
            .into_iter()
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>(),
        expected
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
            ("move", json!({"entry": 7, "direction": "up"})),
            ("remove", json!({"entry": 7})),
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
fn set_setting_decodes_only_the_two_shell_keys_from_the_ui() {
    let set = |sender, payload| input(&envelope(sender, "setSetting", payload));
    for (key, wire) in [
        (SettingKey::KeepInTray, "keepInTray"),
        (SettingKey::MediaKeys, "mediaKeys"),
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
        "openAtStartup",
        "discord",
        "autoUpdate",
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

#[test]
fn settings_serialize_to_the_agreed_json() {
    let snapshot = SettingsSnapshot {
        mode: LibMode::Demo,
        keep_in_tray: true,
        media_keys: true,
        volume: 70,
        muted: false,
        locked: LOCKED_SETTINGS.to_vec(),
        folders: Vec::new(),
        scan: ScanStatus::Idle {
            songs: 0,
            skipped: Skipped::default(),
        },
    };
    let frame = encode(&Outbound::Settings(snapshot.clone())).unwrap();
    let body = std::str::from_utf8(&frame[4..]).unwrap();
    assert_eq!(
        body,
        r#"{"op":"settings","payload":{"mode":"demo","keepInTray":true,"mediaKeys":true,"volume":70,"muted":false,"locked":["openAtStartup","discord","autoUpdate"],"folders":[],"scan":{"state":"idle","songs":0,"skipped":{"unsupported":0,"unreadable":0,"overCap":0}}}}"#
    );

    let local = SettingsSnapshot {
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
}

#[test]
fn page_player_reports_cannot_claim_widget_duration_or_credit() {
    for payload in [
        // Well-formed reports (fields keep their Rust names), refused by kind.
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
        Ok((_, Inbound::AddSoundCloudLink(link)))
            if link.as_str() == "https://soundcloud.com/artist/sets/playlist"
    ));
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
    for (op, payload) in [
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
    };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        json!({"op": "appleStatus", "payload": {"state": "signedOut", "click": 9}})
    );
    let status = Outbound::AppleStatus {
        state: AppleState::Unavailable,
        reason: Some(AppleReason::HelperFailing),
        click: None,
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
    ] {
        assert_eq!(serde_json::to_value(reason).unwrap(), json!(wire));
    }
    let status = Outbound::AppleStatus {
        state: AppleState::Connected,
        reason: Some(AppleReason::TokenExpiring),
        click: None,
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
    // The cover of one result: the search, the track and a local art path, in the same snake case as the results.
    let art = Outbound::AppleSearchArt {
        query_id: 3,
        id: "697195462".to_owned(),
        art_url: "/art/0123456789abcdef0123456789abcdef.jpg".to_owned(),
    };
    assert_eq!(
        serde_json::to_value(&art).unwrap(),
        json!({"op": "appleSearchArt", "payload": {"query_id": 3, "id": "697195462", "art_url": "/art/0123456789abcdef0123456789abcdef.jpg"}})
    );
    // The artist page, its pictures, its failure and the artist references.
    let cid = |id: &str| banana_core::ids::CatalogId::new(id).unwrap();
    let page = Outbound::AppleArtistPage {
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
            },
            AppleAlbum {
                id: cid("2002"),
                name: banana_core::track::PlainText::sanitize("Second"),
                year: None,
                released: None,
                track_count: None,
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
            "albums": [{"id": "2001", "name": "First", "year": 2019, "trackCount": 12}, {"id": "2002", "name": "Second"}]}})
    );
    let full = Outbound::AppleArtistPage {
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
        json!({"op": "appleArtistPage", "payload": {"request": 5, "artist": "5765", "name": "Band", "songs": [], "albums": [],
            "latest": {"id": "2001", "name": "First", "year": 2019, "released": "2019-08-17", "trackCount": 12},
            "similar": [{"id": "77", "name": "Other"}],
            "years": [{"id": "301", "year": 2018}]}})
    );
    for (kind, wire) in [
        (ArtistArtKind::Artist, "artist"),
        (ArtistArtKind::Album, "album"),
        (ArtistArtKind::Song, "song"),
        (ArtistArtKind::Similar, "similar"),
    ] {
        let art = Outbound::AppleArtistArt {
            request: 5,
            kind,
            id: banana_core::ids::CatalogId::new("2001").unwrap(),
            art_url: "/art/0123456789abcdef0123456789abcdef.jpg".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(&art).unwrap(),
            json!({"op": "appleArtistArt", "payload": {"request": 5, "kind": wire, "id": "2001",
                "art_url": "/art/0123456789abcdef0123456789abcdef.jpg"}})
        );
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
    let genre_ref =
        json!({"provider": "appleMusic", "namespace": "catalog", "kind": "genre", "id": "d9"});
    // Recommendations accepts an optional shelf detail; charts accept an optional catalog genre reference; library
    // views refuse a detail.
    for payload in [
        json!({"view": "recommendations", "detail": shelf_ref, "refresh": false}),
        json!({"view": "recommendations", "cursor": "k3", "refresh": false}),
        json!({"view": "albumTracks", "detail": album_ref, "refresh": true}),
        json!({"view": "artistAlbums", "detail": artist_ref, "refresh": true}),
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
        })
    };
    let shelf = |handle: &str, title: &str, items| {
        AppleBrowseItem::Shelf(AppleBrowseShelf {
            reference: reference(ResourceKind::Shelf, handle),
            title: title.into(),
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
    let art = |art_key: &str, resource_id: &str, hash: &str| Outbound::AppleBrowseArt {
        provider: ResourceProvider::AppleMusic,
        generation: 2,
        collection: collection.clone(),
        art_key: AppleBrowseArtKey::new(art_key).unwrap(),
        resource_id: resource_id.into(),
        art_url: format!("/art/{hash}.jpg"),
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
                    "favorites": false,
                    "libraryPlaylists": true,
                    "playlistTracks": true,
                    "albumTracks": true,
                    "artistAlbums": true,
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
                occurrence_key: "w3-7-0".into(),
                position: 0,
                track: track.clone(),
                availability: AppleRowAvailability::Playable,
                art_key: AppleBrowseArtKey::new("b7-0"),
            }),
            AppleBrowseItem::Song(AppleBrowseSongRow {
                occurrence_key: "w3-7-1".into(),
                position: 1,
                track: track.clone(),
                availability: AppleRowAvailability::Playable,
                art_key: None,
            }),
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple(ResourceNamespace::Library, ResourceKind::Playlist, "d9"),
                title: "Road trip".into(),
                subtitle: Some("Made for You".into()),
                track_count: Some(12),
                catalog_id: None,
                art_key: AppleBrowseArtKey::new("b7-2"),
                year: None,
            }),
            AppleBrowseItem::Card(AppleBrowseCard {
                reference: apple(ResourceNamespace::Catalog, ResourceKind::Playlist, "d10"),
                title: "Catalog list".into(),
                subtitle: None,
                track_count: None,
                catalog_id: Some("pl.9".into()),
                art_key: None,
                year: None,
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
    // The browse art event: exact snake_case payload fields, typed key, collection scope and local route path.
    let art = Outbound::AppleBrowseArt {
        provider: ResourceProvider::AppleMusic,
        generation: 3,
        collection: CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: "c7".into(),
            revision: 2,
        },
        art_key: AppleBrowseArtKey::new("b1e-4").unwrap(),
        resource_id: "w3-1e-4".into(),
        art_url: "/art/0123456789abcdef0123456789abcdef.jpg".into(),
    };
    assert_eq!(
        serde_json::to_value(&art).unwrap(),
        json!({
            "op": "appleBrowseArt",
            "payload": {
                "provider": "appleMusic",
                "generation": 3,
                "collection": {"provider": "appleMusic", "key": "c7", "revision": 2},
                "art_key": "b1e-4",
                "resource_id": "w3-1e-4",
                "art_url": "/art/0123456789abcdef0123456789abcdef.jpg"
            }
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
