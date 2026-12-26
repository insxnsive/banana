use super::*;
use banana_core::account::{AccountMatch, WipeReason};
use banana_core::ids::EntryId;
use banana_core::player::PlayerCommand;
use banana_core::queue::Origin;
use banana_core::session::{AccountEvent, Command, Input, QueueSnapshot, Session};
use banana_host::{HostMode, Router, UpdateOutcome};
use banana_ipc::{Inbound, IpcError, Outbound, UpdateState};
use std::io::Cursor;

mod wave5_local {
    use super::*;
    use banana_core::ids::{LocalId, TrackIdentity};
    use banana_core::player::{Availability, PlayerReport, UnavailableReason};
    use banana_core::track::PlainText;
    use banana_host::{DEMO_COLLECTION_CAP, ShellRequest};
    use banana_ipc::{LibAlbum, LibArtist, LibMode, LibSong, LocalLibrary, ScanStatus, Skipped};
    use banana_playback::{
        EngineError, EngineKind, FakePlaybackEngine, FakeScript, PlaybackEngine,
    };
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    const ARTIST: &str = "ar.0000000000000001";
    const A: &str = "al.0000000000000001";
    const B: &str = "al.0000000000000002";

    fn song_id(index: usize) -> LocalId {
        LocalId::from_bytes((index as u128).to_be_bytes())
    }

    fn catalog(n: usize, title: &str) -> LocalLibrary {
        let songs: Vec<_> = (0..n)
            .map(|i| {
                let id = song_id(i);
                LibSong {
                    genre_names: Vec::new(),
                    id: id.as_str().into(),
                    title: PlainText::sanitize(title),
                    artist_id: ARTIST.into(),
                    performer: None,
                    album_id: if i % 2 == 0 { A } else { B }.into(),
                    duration_ms: 120_000,
                    identity: TrackIdentity::Local(id),
                    unplayable: None,
                }
            })
            .collect();
        let albums: Vec<_> = [(A, "North Bay"), (B, "South Bay")]
            .into_iter()
            .map(|(id, title)| LibAlbum {
                id: id.into(),
                title: PlainText::sanitize(title),
                artist_id: ARTIST.into(),
                released: "2026".into(),
                genre: PlainText::sanitize("Indie"),
                added: String::new(),
                cover: vec!["orb".into(), "#123abc".into()],
                song_ids: songs
                    .iter()
                    .rev()
                    .filter(|song| song.album_id == id)
                    .map(|song| song.id.clone())
                    .collect(),
                collection: true,
                single: false,
                art: Some(format!("/art/{}.png", "ab".repeat(16))),
            })
            .collect();
        let order: Vec<_> = albums
            .iter()
            .flat_map(|album| album.song_ids.iter().cloned())
            .collect();
        LocalLibrary {
            artists: vec![LibArtist {
                id: ARTIST.into(),
                name: PlainText::sanitize("Dock Crew"),
                avatar: ["#111111".into(), "#222222".into(), "#333333".into()],
                banner: None,
                art: None,
            }],
            albums,
            songs,
            playlists: Vec::new(),
            artist_order: BTreeMap::from([(ARTIST.into(), order.clone())]),
            library_order: order,
        }
    }

    fn fake() -> Box<dyn PlaybackEngine + Send> {
        Box::new(FakePlaybackEngine::new(FakeScript::default()))
    }

    fn ui(router: &mut Router, op: &str, payload: Value) -> Vec<Outbound> {
        router.handle(Sender::Ui, &wire("ui", 91, op, &payload.to_string()))
    }

    fn page_count(messages: &[Outbound]) -> usize {
        messages
            .iter()
            .filter(|message| matches!(message, Outbound::LibraryPage { .. }))
            .count()
    }

    fn play(index: usize) -> Value {
        json!({"identity":{"local":song_id(index).as_str()}, "libraryId":null,
            "title":"From page","artist":"From page","album":"From page","durationMs":1})
    }

    fn collection(router: &mut Router, kind: &str, id: &str, offset: u32) -> Vec<Outbound> {
        ui(
            router,
            "startCollection",
            json!({"source":{"kind":kind,"id":id,"title":"Page title"},"startAt":offset}),
        )
    }

    fn drain(router: &mut Router, mut messages: Vec<Outbound>) -> Vec<Outbound> {
        loop {
            let more = router.tick(250);
            if more.is_empty() {
                return messages;
            }
            assert!(page_count(&more) <= 8);
            messages.extend(more);
        }
    }

    fn generation(messages: &[Outbound]) -> u32 {
        let Some(Outbound::LibraryBegin { r#gen, .. }) = messages.first() else {
            panic!("expected library begin");
        };
        *r#gen
    }

    #[test]
    fn lyrics_are_read_for_the_current_local_song_only() {
        use banana_core::lyrics::{Lyrics, LyricsSource, parse};
        let mut router = Router::with_local(fake(), catalog(3, "Tide"));
        ui(
            &mut router,
            "playNow",
            json!({"track": play(0), "origin": "pick"}),
        );
        let current = |router: &Router| match router.snapshot() {
            QueueSnapshot::Open {
                current: Some(view),
                ..
            } => view.entry.id,
            other => panic!("nothing current: {other:?}"),
        };
        let first = current(&router);
        // A local song is queued for the shell to read; nothing is answered yet.
        assert!(ui(&mut router, "requestLyrics", json!({"entry": first.get()})).is_empty());
        let request = router.take_lyrics_request().expect("a read");
        assert_eq!((request.entry, request.song), (first, song_id(0)));
        assert!(router.take_lyrics_request().is_none());
        // A request for another entry is dropped.
        assert!(
            ui(
                &mut router,
                "requestLyrics",
                json!({"entry": first.get() + 100})
            )
            .is_empty()
        );
        assert!(router.take_lyrics_request().is_none());
        let lyrics = Lyrics {
            source: LyricsSource::Tags,
            text: parse("words of my own").unwrap(),
        };
        assert!(matches!(
            router.finish_lyrics(first, Some(lyrics.clone()), None).as_slice(),
            [Outbound::Lyrics { entry, lyrics: Some(_), online: None }] if *entry == first
        ));
        // An answer that arrives after the song changed goes nowhere.
        ui(
            &mut router,
            "playNow",
            json!({"track": play(1), "origin": "pick"}),
        );
        assert_ne!(current(&router), first);
        assert!(router.finish_lyrics(first, Some(lyrics), None).is_empty());
    }

    #[test]
    fn a_local_song_with_no_lyrics_is_read_again_when_the_page_asks_again() {
        use banana_core::lyrics::{Lyrics, LyricsSource, parse};
        let (mut router, entry) = playing_without_lyrics(false);
        let ask = |router: &mut Router| ui(router, "requestLyrics", json!({"entry": entry.get()}));
        assert!(ask(&mut router).is_empty());
        router.take_lyrics_request().expect("a first read");
        assert_eq!(said(&router.finish_lyrics(entry, None, None)), Some(None));
        // Nothing reads it again on its own.
        router.tick(0);
        assert!(router.take_lyrics_request().is_none());
        // Its .lrc file has arrived, and the listener opens Lyrics again: what is known is said while the file is read.
        assert_eq!(said(&ask(&mut router)), Some(None));
        router.take_lyrics_request().expect("a second read");
        let found = Lyrics {
            source: LyricsSource::File,
            text: parse("words of my own").unwrap(),
        };
        assert!(matches!(
            router.finish_lyrics(entry, Some(found), None).as_slice(),
            [Outbound::Lyrics {
                lyrics: Some(_),
                ..
            }]
        ));
        // Lyrics that were found are answered from memory.
        assert_eq!(ask(&mut router).len(), 1);
        assert!(router.take_lyrics_request().is_none());
    }

    /// A local song playing, with the listener's online lyrics switch as given, and no lyrics in its file.
    fn playing_without_lyrics(online: bool) -> (Router, banana_core::ids::EntryId) {
        let mut router = Router::with_local(fake(), catalog(3, "Tide"));
        ui(
            &mut router,
            "setSetting",
            json!({"key": "onlineLyrics", "value": online}),
        );
        ui(
            &mut router,
            "playNow",
            json!({"track": play(0), "origin": "pick"}),
        );
        let QueueSnapshot::Open {
            current: Some(view),
            ..
        } = router.snapshot()
        else {
            panic!("a current song");
        };
        (router, view.entry.id)
    }

    fn names() -> Option<banana_core::lyrics::SongNames> {
        Some(banana_core::lyrics::SongNames {
            title: "Paper Boats".into(),
            artist: "The Test Kettles".into(),
            album: Some("Unknown Album".into()),
        })
    }

    fn said(messages: &[Outbound]) -> Option<Option<banana_ipc::LyricsOnline>> {
        match messages {
            [Outbound::Lyrics { online, .. }] => Some(*online),
            _ => None,
        }
    }

    fn current_entry(router: &Router) -> banana_core::ids::EntryId {
        match router.snapshot() {
            QueueSnapshot::Open {
                current: Some(view),
                ..
            } => view.entry.id,
            other => panic!("nothing current: {other:?}"),
        }
    }

    /// Reads the file the router asks for, finds no lyrics in it, and hands back the lookup that follows.
    fn read_and_take(router: &mut Router, song: usize) -> banana_host::OnlineRequest {
        let read = router.take_lyrics_request().expect("a read");
        assert_eq!(read.song, song_id(song));
        router.finish_lyrics(read.entry, None, names());
        router.take_online_lyrics_request().expect("a lookup")
    }

    /// Three songs are queued, the first one playing, with online lyrics on.
    fn playing_a_collection() -> Router {
        let mut router = Router::with_local(fake(), catalog(3, "Tide"));
        ui(
            &mut router,
            "setSetting",
            json!({"key": "onlineLyrics", "value": true}),
        );
        ui(
            &mut router,
            "playNow",
            json!({"track": play(0), "origin": "pick"}),
        );
        ui(&mut router, "addToEnd", json!({"track": play(1)}));
        ui(&mut router, "addToEnd", json!({"track": play(2)}));
        router.tick(0);
        router
    }

    #[test]
    fn the_song_that_starts_is_looked_up_at_once_and_then_the_next_one() {
        let mut router = playing_a_collection();
        let first = current_entry(&router);
        // Lyrics are closed: nothing was asked for, and the lookup goes all the same.
        let request = read_and_take(&mut router, 0);
        assert_eq!(
            (request.entry, request.duration_secs, request.names.album),
            (first, 120, None)
        );
        assert!(router.take_lyrics_request().is_none(), "one song at a time");
        assert!(router.finish_online_lyrics(first, Ok(None)).is_empty());
        let ahead = read_and_take(&mut router, 1);
        assert_ne!(ahead.entry, first);
        assert!(
            router
                .finish_online_lyrics(ahead.entry, Ok(None))
                .is_empty()
        );
        router.tick(1_000);
        assert!(router.take_lyrics_request().is_none(), "one song ahead");

        // Opening lyrics answers from memory, and so does the next song when it starts.
        let now = ui(&mut router, "requestLyrics", json!({"entry": first.get()}));
        assert_eq!(said(&now), Some(None));
        ui(&mut router, "next", json!({}));
        assert_eq!(current_entry(&router), ahead.entry);
        let at_once = ui(
            &mut router,
            "requestLyrics",
            json!({"entry": ahead.entry.get()}),
        );
        assert_eq!(said(&at_once), Some(None), "no searching first");
        assert!(router.take_online_lyrics_request().is_none());
    }

    #[test]
    fn skipping_quickly_looks_up_only_the_song_playing_now() {
        let mut router = playing_a_collection();
        let skipped = current_entry(&router);
        let read = router.take_lyrics_request().expect("a read");
        ui(&mut router, "next", json!({}));
        ui(&mut router, "next", json!({}));
        router.tick(100);
        let now = current_entry(&router);
        // The answer for a skipped song goes nowhere, and nothing is wanted for it.
        assert!(router.finish_lyrics(read.entry, None, names()).is_empty());
        assert!(!router.online_lyrics_wanted().contains(&skipped));
        let request = read_and_take(&mut router, 2);
        assert_eq!(request.entry, now);
        assert_eq!(router.online_lyrics_wanted(), [now]);
        assert!(router.take_online_lyrics_request().is_none());
    }

    /// A playing local song with no lyrics of its own, and the three switches of the card's lyrics on.
    fn card_with_lyrics() -> (Router, banana_core::ids::EntryId) {
        let (mut router, entry) = playing_without_lyrics(true);
        router.enable_discord();
        ui(
            &mut router,
            "setSetting",
            json!({"key": "discord", "value": true}),
        );
        ui(
            &mut router,
            "setSetting",
            json!({"key": "discordCard", "value": {"liveLyrics": true}}),
        );
        (router, entry)
    }

    #[test]
    fn the_card_gets_lyrics_with_no_view_open_and_tells_the_page_nothing() {
        let (mut router, entry) = card_with_lyrics();
        router.tick(0);
        router.take_lyrics_request().expect("its own file first");
        assert!(router.finish_lyrics(entry, None, names()).is_empty());
        router.take_online_lyrics_request().expect("due at once");
        let found = banana_core::lyrics::Lyrics {
            source: banana_core::lyrics::LyricsSource::Lrclib,
            text: banana_core::lyrics::LyricsText::Plain(vec!["A made up line".into()]),
        };
        assert!(
            router
                .finish_online_lyrics(entry, Ok(Some(found)))
                .is_empty()
        );
        assert!(router.card_lyrics().is_some());
        // Opening lyrics then shows them without a second lookup.
        let shown = ui(&mut router, "requestLyrics", json!({"entry": entry.get()}));
        assert_eq!(said(&shown), Some(None));
        assert!(router.take_lyrics_request().is_none());
    }

    #[test]
    fn with_online_lyrics_off_the_card_keeps_only_the_songs_own_lines() {
        use banana_core::lyrics::{Lyrics, LyricsSource, LyricsText};
        let made_up = |source| Lyrics {
            source,
            text: LyricsText::Plain(vec!["A made up line".into()]),
        };
        let off = |router: &mut Router| {
            ui(
                router,
                "setSetting",
                json!({"key": "onlineLyrics", "value": false}),
            );
        };

        let (mut router, entry) = card_with_lyrics();
        router.tick(0);
        router.take_lyrics_request().expect("its own file first");
        router.finish_lyrics(entry, None, names());
        router.take_online_lyrics_request().expect("due");
        router.finish_online_lyrics(entry, Ok(Some(made_up(LyricsSource::Lrclib))));
        assert!(router.card_lyrics().is_some());
        off(&mut router);
        assert!(router.card_lyrics().is_none());

        // With the switch off from the start, the card still has the song's own file read.
        let (mut router, entry) = card_with_lyrics();
        off(&mut router);
        router.tick(0);
        router.take_lyrics_request().expect("its own file");
        router.finish_lyrics(entry, Some(made_up(LyricsSource::Tags)), names());
        assert!(router.card_lyrics().is_some());
        assert!(router.take_online_lyrics_request().is_none());
    }

    #[test]
    fn the_card_shows_nothing_once_discord_or_live_lyrics_is_off() {
        for (key, value) in [
            ("discord", json!(false)),
            ("discordCard", json!({"liveLyrics": false})),
        ] {
            let (mut router, entry) = card_with_lyrics();
            router.tick(0);
            router.take_lyrics_request().expect("its own file first");
            router.finish_lyrics(
                entry,
                Some(banana_core::lyrics::Lyrics {
                    source: banana_core::lyrics::LyricsSource::Tags,
                    text: banana_core::lyrics::LyricsText::Plain(vec!["A made up line".into()]),
                }),
                names(),
            );
            assert!(router.card_lyrics().is_some(), "{key}");
            ui(
                &mut router,
                "setSetting",
                json!({"key": key, "value": value}),
            );
            assert!(router.card_lyrics().is_none(), "{key}");
        }
    }

    #[test]
    fn a_changed_up_next_looks_up_the_new_next_song_and_drops_the_old_one() {
        let mut router = playing_a_collection();
        let first = current_entry(&router);
        read_and_take(&mut router, 0);
        router.finish_online_lyrics(first, Ok(None));
        let old = read_and_take(&mut router, 1).entry;
        ui(&mut router, "playNext", json!({"track": play(2)}));
        // No tick yet: a lookup still waiting in the worker must not be sent for the old next song.
        assert!(!router.online_lyrics_wanted().contains(&old));
        router.tick(250);
        let new = read_and_take(&mut router, 2).entry;
        assert_eq!(router.online_lyrics_wanted(), [new]);
    }

    #[test]
    fn nothing_is_looked_up_paused_with_the_switch_off_or_without_names() {
        let (mut router, entry) = playing_without_lyrics(false);
        router.tick(0);
        assert!(router.take_lyrics_request().is_none());
        ui(&mut router, "requestLyrics", json!({"entry": entry.get()}));
        router.take_lyrics_request().expect("its own file");
        assert_eq!(
            said(&router.finish_lyrics(entry, None, names())),
            Some(None)
        );
        assert!(router.take_online_lyrics_request().is_none());

        let mut router = playing_a_collection();
        let entry = current_entry(&router);
        router.take_lyrics_request().expect("a read");
        assert!(router.finish_lyrics(entry, None, None).is_empty());
        assert!(router.take_online_lyrics_request().is_none());

        // Turning the switch off forgets a lookup that has not been sent, and ends the page's wait.
        let mut router = playing_a_collection();
        let entry = current_entry(&router);
        ui(&mut router, "requestLyrics", json!({"entry": entry.get()}));
        let read = router.take_lyrics_request().expect("a read");
        router.finish_lyrics(read.entry, None, names());
        let off = ui(
            &mut router,
            "setSetting",
            json!({"key": "onlineLyrics", "value": false}),
        );
        assert!(off.iter().any(|message| matches!(
            message,
            Outbound::Lyrics { entry: told, online: None, .. } if *told == entry
        )));
        router.tick(1_000);
        assert!(router.take_online_lyrics_request().is_none());
        assert!(router.online_lyrics_wanted().is_empty());
    }

    #[test]
    fn a_lookup_that_failed_is_tried_again_only_when_the_page_asks() {
        use banana_ipc::LyricsOnline;
        let mut router = playing_a_collection();
        let entry = current_entry(&router);
        read_and_take(&mut router, 0);
        router.finish_online_lyrics(entry, Err(()));
        router.tick(1_000);
        let again = ui(&mut router, "requestLyrics", json!({"entry": entry.get()}));
        // The next song was being read: the current one comes first.
        assert!(again.is_empty());
        let request = read_and_take(&mut router, 0);
        assert_eq!(request.entry, entry);
        let answer = router.finish_online_lyrics(entry, Err(()));
        assert_eq!(said(&answer), Some(Some(LyricsOnline::Unreachable)));
    }

    #[test]
    fn a_very_long_lyrics_file_is_cut_to_fit_one_message() {
        use banana_core::lyrics::{Lyrics, LyricsSource, LyricsText};
        let mut router = Router::with_local(fake(), catalog(3, "Tide"));
        ui(
            &mut router,
            "playNow",
            json!({"track": play(0), "origin": "pick"}),
        );
        let QueueSnapshot::Open {
            current: Some(view),
            ..
        } = router.snapshot()
        else {
            panic!("a current song");
        };
        let long = Lyrics {
            source: LyricsSource::File,
            text: LyricsText::Plain(vec!["\"made up\" ".repeat(40); 2_000]),
        };
        ui(
            &mut router,
            "requestLyrics",
            json!({"entry": view.entry.id.get()}),
        );
        let reply = router.finish_lyrics(view.entry.id, Some(long), None);
        let [
            message @ Outbound::Lyrics {
                lyrics: Some(sent), ..
            },
        ] = reply.as_slice()
        else {
            panic!("lyrics: {reply:?}");
        };
        banana_ipc::encode(message).expect("fits one message");
        let LyricsText::Plain(lines) = &sent.text else {
            panic!("plain lyrics");
        };
        assert!(lines.len() > 50 && lines.len() < 2_000);
    }

    #[test]
    fn long_lyrics_lose_the_times_of_their_words_before_any_line() {
        use banana_core::lyrics::{LyricLine, LyricWord, Lyrics, LyricsSource, LyricsText};
        let song = |count: u32| {
            let line = |n: u32| LyricLine {
                at_ms: 10_000 + n * 2_000,
                text: "made up words that say nothing much at all here".into(),
                words: (0..10)
                    .map(|w| LyricWord {
                        from: w * 4,
                        at_ms: 10_000 + n * 2_000 + w * 200,
                        end_ms: Some(10_190 + n * 2_000 + w * 200),
                    })
                    .collect(),
            };
            LyricsText::Synced((0..count).map(line).collect())
        };
        // Lines sent, and whether they have word times: a usual song, a long one, and one too long even without them.
        for (count, all, timed) in [(60, true, true), (200, true, false), (2_000, false, false)] {
            let (mut router, entry) = playing_without_lyrics(false);
            ui(&mut router, "requestLyrics", json!({"entry": entry.get()}));
            router.take_lyrics_request().expect("a read");
            let found = Lyrics {
                source: LyricsSource::Tags,
                text: song(count),
            };
            let reply = router.finish_lyrics(entry, Some(found), None);
            let [
                message @ Outbound::Lyrics {
                    lyrics:
                        Some(Lyrics {
                            text: LyricsText::Synced(sent),
                            ..
                        }),
                    ..
                },
            ] = reply.as_slice()
            else {
                panic!("lyrics: {reply:?}");
            };
            assert_eq!(sent.len() == count as usize, all, "{count}");
            assert!(!sent.is_empty());
            assert!(
                sent.iter().all(|line| line.words.is_empty() != timed),
                "{count}"
            );
            let frame = banana_ipc::encode(message).expect("it fits");
            assert!(frame.len() - 4 <= banana_ipc::MAX_FRAME_BYTES);
        }
    }

    #[test]
    fn a_demo_song_has_no_lyrics_to_read() {
        let mut router = Router::new(HostMode::Demo);
        let library = ui(&mut router, "requestLibrary", json!({}));
        let [Outbound::Library(snapshot)] = library.as_slice() else {
            panic!("demo library: {library:?}");
        };
        let song = serde_json::to_value(&snapshot.songs[0].identity).unwrap();
        ui(
            &mut router,
            "playNow",
            json!({"track": {"identity": song, "libraryId": null, "title": "t", "artist": "a", "album": null, "durationMs": 1000}, "origin": "pick"}),
        );
        let QueueSnapshot::Open {
            current: Some(view),
            ..
        } = router.snapshot()
        else {
            panic!("nothing current");
        };
        let answer = ui(
            &mut router,
            "requestLyrics",
            json!({"entry": view.entry.id.get()}),
        );
        assert!(matches!(
            answer.as_slice(),
            [Outbound::Lyrics { lyrics: None, .. }]
        ));
        assert!(router.take_lyrics_request().is_none());
    }

    #[test]
    fn the_artwork_choice_is_saved_shown_and_rereads_local_folders_only_when_it_changes() {
        let set = |router: &mut Router, id: u32, value: bool| {
            router.handle(
                Sender::Ui,
                &wire(
                    "ui",
                    id,
                    "setSetting",
                    &format!(r#"{{"key":"preferEmbedded","value":{value}}}"#),
                ),
            )
        };
        let shown = |messages: &[Outbound]| -> bool {
            let [Outbound::Settings(settings)] = messages else {
                panic!("one settings answer: {messages:?}");
            };
            settings.prefer_embedded
        };
        // The cover inside the file comes first until the listener says otherwise, and no file has to be read for that.
        let mut local = Router::with_local(fake(), catalog(3, "Tide"));
        assert!(shown(&ui(&mut local, "requestSettings", json!({}))));
        assert!(local.take_shell_requests().is_empty());
        assert!(local.preferences().prefer_embedded_art);
        // Setting the value it already has changes nothing.
        assert!(shown(&set(&mut local, 60, true)));
        assert!(local.take_prefs_to_save().is_none());
        assert!(local.take_shell_requests().is_empty());
        // Turning it off is saved once and reads the folders again so the library takes the other picture.
        assert!(!shown(&set(&mut local, 61, false)));
        assert!(!local.take_prefs_to_save().unwrap().prefer_embedded_art);
        assert_eq!(
            local.take_shell_requests(),
            vec![ShellRequest::RescanArtwork]
        );
        assert!(shown(&set(&mut local, 62, true)));
        assert!(local.take_prefs_to_save().unwrap().prefer_embedded_art);
        assert_eq!(
            local.take_shell_requests(),
            vec![ShellRequest::RescanArtwork]
        );
        // The demo library has no files to read, so it saves the choice and asks for no scan.
        let mut demo = Router::new(HostMode::Demo);
        assert!(!shown(&set(&mut demo, 63, false)));
        assert!(!demo.take_prefs_to_save().unwrap().prefer_embedded_art);
        assert!(demo.take_shell_requests().is_empty());
        // A page cannot send it from another channel.
        for (sender, name) in [(Sender::Player, "player"), (Sender::Shell, "shell")] {
            let reply = local.handle(
                sender,
                &wire(
                    name,
                    64,
                    "setSetting",
                    r#"{"key":"preferEmbedded","value":false}"#,
                ),
            );
            assert_eq!(error_code(&reply), Some(IpcError::NotAllowed));
        }
        assert!(local.preferences().prefer_embedded_art);
    }

    #[test]
    fn pages_follow_begin_in_wire_order_with_bounded_encoded_size() {
        let library = catalog(630, &"\\\"\u{e9}".repeat(340));
        let mut router = Router::with_local(fake(), library.clone());
        assert!(router.tick(0).is_empty());
        let mut batch = ui(&mut router, "requestLibrary", json!({}));
        let generation = generation(&batch);
        let Outbound::LibraryBegin {
            demo: false,
            counts,
            ..
        } = batch.remove(0)
        else {
            panic!("local begin");
        };
        assert_eq!(
            (
                counts.artists,
                counts.albums,
                counts.songs,
                counts.playlists
            ),
            (1, 2, 630, 0)
        );
        assert_eq!(page_count(&batch), 8);
        let by_handle = ui(&mut router, "requestSettings", json!({}));
        assert!(matches!(by_handle.first(), Some(Outbound::Settings(_))));
        assert_eq!(page_count(&by_handle), 8);
        batch.extend(by_handle.into_iter().skip(1));
        let batch = drain(&mut router, batch);
        let (mut artists, mut albums, mut songs) = (vec![], vec![], vec![]);
        for (i, page) in batch.iter().enumerate() {
            let frame = banana_ipc::encode(page).unwrap();
            assert!(frame.len() <= 48 * 1024 && frame.len() - 4 <= banana_ipc::MAX_FRAME_BYTES);
            let Outbound::LibraryPage {
                r#gen,
                seq,
                last,
                artists: a,
                albums: b,
                songs: c,
                playlists,
            } = page
            else {
                panic!("expected page");
            };
            assert_eq!(
                (*r#gen, *seq as usize, *last),
                (generation, i, i + 1 == batch.len())
            );
            assert!(playlists.is_empty());
            artists.extend(a.iter().cloned());
            albums.extend(b.iter().cloned());
            songs.extend(c.iter().cloned());
        }
        assert_eq!(artists, library.artists);
        assert_eq!(albums, library.albums);
        assert_eq!(songs, library.songs);
        for (id, prefix) in [(&artists[0].id, "ar."), (&albums[0].id, "al.")] {
            let suffix = id.strip_prefix(prefix).unwrap();
            assert_eq!(suffix.len(), 16);
            assert!(
                suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
        }
        assert_eq!(LocalId::parse(&songs[0].id).unwrap(), song_id(0));
    }

    #[test]
    fn a_big_library_asks_for_a_turn_until_its_last_page_is_out() {
        let now = std::time::Instant::now();
        let mut router = Router::with_local(fake(), catalog(1_000, &"x".repeat(1024)));
        assert_eq!(router.library_wake(now), None);
        let mut pages = ui(&mut router, "requestLibrary", json!({})).split_off(1);
        while let Some(at) = router.library_wake(now) {
            assert!(at > now);
            let next = router.library_pages();
            assert!((1..=8).contains(&page_count(&next)));
            pages.extend(next);
        }
        assert!(pages.len() > 16);
        for (i, page) in pages.iter().enumerate() {
            assert!(
                matches!(page, Outbound::LibraryPage { seq, last, .. } if (*seq as usize, *last) == (i, i + 1 == pages.len()))
            );
        }
        assert!(router.library_pages().is_empty());
        // A small one needs no turn of its own.
        router.set_library(catalog(3, "Tide"));
        ui(&mut router, "requestLibrary", json!({}));
        assert_eq!(router.library_wake(now), None);
    }

    #[test]
    fn requests_and_library_changes_abandon_old_pages() {
        let mut router = Router::with_local(fake(), catalog(530, &"x".repeat(1024)));
        let first = ui(&mut router, "requestLibrary", json!({}));
        assert_eq!(page_count(&first), 8);
        let second = ui(&mut router, "requestLibrary", json!({}));
        assert_eq!(generation(&second), generation(&first) + 1);
        assert!(matches!(second[1], Outbound::LibraryPage { seq: 0, .. }));
        for page in router.tick(250) {
            assert!(
                matches!(page, Outbound::LibraryPage { r#gen, .. } if r#gen == generation(&second))
            );
        }
        router.set_library(LocalLibrary::default());
        assert!(router.tick(500).is_empty());
        let empty = ui(&mut router, "requestLibrary", json!({}));
        assert_eq!(generation(&empty), generation(&second) + 2);
        assert!(
            matches!(&empty[1..], [Outbound::LibraryPage { seq: 0, last: true, songs, .. }] if songs.is_empty())
        );
    }

    fn current(router: &Router) -> banana_core::track::TrackMeta {
        let QueueSnapshot::Open {
            current: Some(view),
            ..
        } = router.snapshot()
        else {
            panic!("expected current track");
        };
        view.entry.track
    }

    #[test]
    fn oversized_album_keeps_songs_and_maps_visible_artist_positions() {
        let library = catalog(3100, "Tide");
        let expected = library.albums[1].song_ids[0].clone();
        let mut router = Router::with_local(fake(), library.clone());
        let first = ui(&mut router, "requestLibrary", json!({}));
        let pages = drain(&mut router, first);
        let mut visible = Vec::new();
        let mut songs_seen = 0;
        for page in &pages[1..] {
            assert!(banana_ipc::encode(page).unwrap().len() <= 48 * 1024);
            if let Outbound::LibraryPage { albums, songs, .. } = page {
                visible.extend(albums.iter().map(|album| album.song_ids.len()));
                songs_seen += songs.len();
            }
        }
        assert_eq!(songs_seen, 3100);
        assert!(visible[0] < library.albums[0].song_ids.len());
        collection(&mut router, "artist", ARTIST, visible[0] as u32);
        assert_eq!(
            current(&router).identity,
            TrackIdentity::Local(LocalId::parse(&expected).unwrap())
        );
    }

    #[test]
    fn oversized_album_maps_visible_library_positions() {
        // A long album that the host cuts to fit a page, then a one-song album after it.
        let mut library = catalog(1800, "Tide");
        let last = song_id(1799);
        for song in &mut library.songs {
            song.album_id = if song.id == last.as_str() { B } else { A }.into();
        }
        for album in &mut library.albums {
            album.song_ids = (library.songs.iter().rev())
                .filter(|song| song.album_id == album.id)
                .map(|song| song.id.clone())
                .collect();
        }
        let order: Vec<_> = (library.albums.iter())
            .flat_map(|album| album.song_ids.iter().cloned())
            .collect();
        library.artist_order.insert(ARTIST.into(), order.clone());
        library.library_order = order;
        let local = |id: &str| TrackIdentity::Local(LocalId::parse(id).unwrap());
        let (a, b) = (&library.albums[0].song_ids, &library.albums[1].song_ids);
        // Each start needs a fresh player: a second collection over a playing queue waits for
        // the listener to confirm the replacement.
        let paged = || {
            let mut router = Router::with_local(fake(), library.clone());
            let first = ui(&mut router, "requestLibrary", json!({}));
            let mut visible = Vec::new();
            for page in &drain(&mut router, first)[1..] {
                if let Outbound::LibraryPage { albums, .. } = page {
                    visible.extend(albums.iter().map(|album| album.song_ids.len()));
                }
            }
            (router, visible)
        };
        let (_, visible) = paged();
        assert_eq!((a.len(), b.len()), (1799, 1));
        assert_eq!(visible.len(), 2);
        assert!(visible[0] < a.len() && visible[1] == 1);
        // The page's library order is the sent album lists end to end, so its position
        // visible[0] is the one song of the second album, not a cut song of the first.
        for (start, expected) in [
            (0, &a[0]),
            (visible[0] - 1, &a[visible[0] - 1]),
            (visible[0], &b[0]),
        ] {
            let (mut router, _) = paged();
            let reply = collection(&mut router, "library", "library", start as u32);
            assert_eq!(error_code(&reply), None, "start {start}");
            assert_eq!(current(&router).identity, local(expected), "start {start}");
        }
        let (mut router, _) = paged();
        let past_end = (visible[0] + visible[1]) as u32;
        assert_eq!(
            error_code(&collection(&mut router, "library", "library", past_end)),
            Some(IpcError::Bounds)
        );
        assert_eq!(state(&router).current, None);
    }

    #[test]
    fn both_local_play_ops_rebuild_track_metadata() {
        let mut router = Router::with_local(fake(), catalog(4, "Tide"));
        assert!(no_player(&ui(
            &mut router,
            "playNow",
            json!({"track":play(0),"origin":"pick"})
        )));
        let picked = current(&router);
        assert_eq!(picked.identity, TrackIdentity::Local(song_id(0)));
        assert_eq!(picked.title.as_str(), "Tide");
        assert_eq!(picked.artist.as_str(), "Dock Crew");
        assert_eq!(picked.album.unwrap().as_str(), "North Bay");
        assert_eq!(picked.duration_ms, Some(120_000));
        assert!(no_player(&ui(
            &mut router,
            "playNext",
            json!({"track":play(1)})
        )));
        let QueueSnapshot::Open { picks, .. } = router.snapshot() else {
            panic!("open queue");
        };
        assert_eq!(
            picks[0].entry.track.identity,
            TrackIdentity::Local(song_id(1))
        );
        assert_eq!(picks[0].entry.track.title.as_str(), "Tide");
        for op in ["playNow", "playNext"] {
            let mut request = json!({"track":play(80)});
            if op == "playNow" {
                request["origin"] = json!("pick");
            }
            assert_eq!(
                error_code(&ui(&mut router, op, request)),
                Some(IpcError::Bounds)
            );
        }
        for identity in [json!({"catalog":"c001"}), json!({"libraryUpload":"lib001"})] {
            let mut track = play(0);
            track["identity"] = identity;
            assert_eq!(
                error_code(&ui(
                    &mut router,
                    "playNow",
                    json!({"track":track,"origin":"pick"})
                )),
                Some(IpcError::NotAllowed)
            );
        }
        assert!(matches!(router.snapshot(), QueueSnapshot::Open { picks, .. } if picks.len() == 1));
    }

    #[test]
    fn local_collections_skip_unplayable_songs_and_map_starts_to_playable_positions() {
        let mut library = catalog(6, "Tide");
        // Library and artist order is [4, 2, 0, 5, 3, 1]; mark 4 and 3 unplayable, leaving [2, 0, 5, 1].
        for index in [4, 3] {
            library.songs[index].unplayable = Some("opusSurround".into());
        }
        let ids = |indexes: &[usize]| -> Vec<TrackIdentity> {
            indexes
                .iter()
                .map(|&i| TrackIdentity::Local(song_id(i)))
                .collect()
        };
        for (kind, full_start, expected) in [
            ("library", 0, ids(&[2, 0, 5, 1])),
            ("library", 1, ids(&[2, 0, 5, 1])),
            ("library", 2, ids(&[0, 5, 1])),
            ("library", 3, ids(&[5, 1])),
            ("library", 5, ids(&[1])),
            // A position on an unplayable song starts at the next playable one.
            ("library", 4, ids(&[1])),
            ("artist", 0, ids(&[2, 0, 5, 1])),
            ("artist", 4, ids(&[1])),
        ] {
            let mut router = Router::with_local(fake(), library.clone());
            let id = if kind == "library" { "library" } else { ARTIST };
            let reply = collection(&mut router, kind, id, full_start);
            assert_eq!(error_code(&reply), None, "{kind} {full_start}");
            let QueueSnapshot::Open { current, lane, .. } = router.snapshot() else {
                panic!("open queue");
            };
            let actual: Vec<_> = current
                .into_iter()
                .chain(lane)
                .map(|view| view.entry.track.identity)
                .collect();
            assert_eq!(actual, expected, "{kind} {full_start}");
        }
        // Past the last playable song is out of bounds, and an unplayable song is never queued.
        let mut router = Router::with_local(fake(), library);
        assert_eq!(
            error_code(&collection(&mut router, "library", "library", 6)),
            Some(IpcError::Bounds)
        );
        assert_eq!(state(&router).current, None);
    }

    #[test]
    fn collections_use_scanner_order_bounds_and_cap() {
        for (kind, id, start, expected) in [
            ("album", A, 1, vec![2, 0]),
            ("artist", ARTIST, 2, vec![0, 5, 3, 1]),
            ("library", "library", 3, vec![5, 3, 1]),
        ] {
            let mut router = Router::with_local(fake(), catalog(6, "Tide"));
            assert!(no_player(&collection(&mut router, kind, id, start)));
            let QueueSnapshot::Open { current, lane, .. } = router.snapshot() else {
                panic!("open queue");
            };
            let actual: Vec<_> = current
                .into_iter()
                .chain(lane)
                .map(|view| view.entry.track.identity)
                .collect();
            assert_eq!(
                actual,
                expected
                    .into_iter()
                    .map(|i| TrackIdentity::Local(song_id(i)))
                    .collect::<Vec<_>>()
            );
        }
        let mut router = Router::with_local(fake(), catalog(5002, "Tide"));
        for (kind, id, start) in [
            ("artist", "ar.missing", 0),
            ("playlist", "pl.unavailable", 0),
            ("library", "other", 0),
            ("library", "library", DEMO_COLLECTION_CAP as u32),
        ] {
            assert_eq!(
                error_code(&collection(&mut router, kind, id, start)),
                Some(IpcError::Bounds)
            );
        }
        assert_eq!(state(&router).current, None);
        let outbound = collection(&mut router, "library", "library", 0);
        assert!(
            !outbound.is_empty()
                && outbound
                    .iter()
                    .all(|message| banana_ipc::to_ui_script(message).is_ok())
        );
        assert!(
            outbound.iter().any(|message| matches!(message,
            Outbound::Snapshot(QueueSnapshot::Open { upcoming_count: 4999, lane, .. })
            if lane.len() < 4999 && lane.len() >= 25)),
            "the first 25 typical upcoming entries fit one snapshot frame"
        );
        let QueueSnapshot::Open { upcoming_count, .. } = router.snapshot() else {
            panic!("open queue");
        };
        assert_eq!(upcoming_count as usize, DEMO_COLLECTION_CAP - 1);
    }

    #[test]
    fn search_indexes_title_artist_and_album_and_respects_bounds() {
        let mut router = Router::with_local(fake(), catalog(42, "Breakwater"));
        for (query, expected) in [
            ("BREAKW", 25),
            ("dock crew", 25),
            ("south bay", 21),
            ("harbor", 0),
        ] {
            let result = ui(&mut router, "search", json!({"query":query}));
            let [
                Outbound::SearchResults {
                    query_id: 91,
                    tracks,
                },
            ] = &result[..]
            else {
                panic!("search results");
            };
            assert_eq!(tracks.len(), expected);
            assert!(
                tracks
                    .iter()
                    .all(|track| track.title.as_str() == "Breakwater")
            );
        }
        let query = "x".repeat(banana_ipc::MAX_QUERY_BYTES + 1);
        assert_eq!(
            error_code(&ui(&mut router, "search", json!({"query":query}))),
            Some(IpcError::Bounds)
        );
    }

    #[test]
    fn local_search_results_always_fit_the_ipc_frame() {
        let name = format!("Dock {}", "\"".repeat(1000));
        let mut library = catalog(30, &name);
        for album in &mut library.albums {
            album.title = PlainText::sanitize(&name);
        }
        library.artists[0].name = PlainText::sanitize(&name);
        let mut router = Router::with_local(fake(), library);
        let results = ui(&mut router, "search", json!({"query":"dock"}));
        assert!(
            matches!(&results[..], [Outbound::SearchResults { tracks, .. }] if !tracks.is_empty() && tracks.len() < 25)
        );
        assert!(banana_ipc::to_ui_script(&results[0]).is_ok());
    }

    #[derive(Default)]
    struct EngineState {
        resets: usize,
        volumes: Vec<(u8, bool)>,
        reports: Vec<PlayerReport>,
    }

    struct RecordingEngine(Arc<Mutex<EngineState>>);

    impl PlaybackEngine for RecordingEngine {
        fn kind(&self) -> EngineKind {
            EngineKind::Native
        }

        fn apply(&mut self, command: &PlayerCommand) -> Result<(), EngineError> {
            let mut state = self.0.lock().unwrap();
            match *command {
                PlayerCommand::ResetSession => state.resets += 1,
                PlayerCommand::SetVolume { percent, muted } => state.volumes.push((percent, muted)),
                _ => {}
            }
            Ok(())
        }

        fn drain_reports(&mut self) -> Vec<PlayerReport> {
            std::mem::take(&mut self.0.lock().unwrap().reports)
        }
    }

    #[test]
    fn local_startup_applies_loaded_volume_without_saving_it_again() {
        let engine = Arc::new(Mutex::new(EngineState::default()));
        let mut router = Router::with_local(
            Box::new(RecordingEngine(engine.clone())),
            LocalLibrary::default(),
        );
        router.set_preferences(banana_store::Preferences {
            volume: 36,
            muted: true,
            ..banana_store::Preferences::default()
        });
        assert_eq!(engine.lock().unwrap().volumes.last(), Some(&(36, true)));
        assert!(router.take_prefs_to_save().is_none());
        let settings = settings_of(&ui(&mut router, "requestSettings", json!({})));
        assert_eq!(settings["volume"], 36);
        assert_eq!(settings["muted"], true);
    }

    #[test]
    fn dragging_the_volume_or_the_seek_bar_sends_no_queue() {
        let mut router = playing_a_collection();
        let entry = current_entry(&router);
        let step = ui(
            &mut router,
            "setVolume",
            json!({"percent": 44, "muted": false}),
        );
        assert!(matches!(&step[..], [Outbound::Settings(s)] if s.volume == 44));
        let step = ui(&mut router, "seekPreview", json!({"position_ms": 5_000}));
        assert!(matches!(
            step[..],
            [Outbound::Position { entry: told, position_ms: 5_000, .. }] if told == entry
        ));
        // Letting go is a seek, and that has a snapshot.
        let end = ui(&mut router, "seekCommit", json!({"position_ms": 5_000}));
        assert!(
            end.iter()
                .any(|message| matches!(message, Outbound::Snapshot(_)))
        );
    }

    #[test]
    fn volume_is_saved_and_replayed_to_each_newly_active_engine() {
        let local = Arc::new(Mutex::new(EngineState::default()));
        let mut router = Router::with_engines(Box::new(RecordingEngine(local.clone())));
        let mute = json!({"percent": 44, "muted": true});
        let reply = ui(&mut router, "setVolume", mute.clone());
        assert!(matches!(reply.last(), Some(Outbound::Settings(s)) if s.volume == 44 && s.muted));
        assert!(local.lock().unwrap().volumes.is_empty());
        let saved = router.take_prefs_to_save().expect("volume change to save");
        assert_eq!((saved.volume, saved.muted), (44, true));
        ui(&mut router, "setVolume", mute);
        assert!(router.take_prefs_to_save().is_none());

        let switched = router.enter_local();
        assert!(matches!(switched.last(), Some(Outbound::Settings(s))
            if s.mode == LibMode::Local && s.volume == 44 && s.muted));
        assert_eq!(local.lock().unwrap().volumes, [(44, true)]);
        ui(
            &mut router,
            "setVolume",
            json!({"percent": 80, "muted": false}),
        );
        let saved = router
            .take_prefs_to_save()
            .expect("local volume change to save");
        assert_eq!((saved.volume, saved.muted), (80, false));

        router.enter_demo();
        router.enter_local();
        assert_eq!(
            local.lock().unwrap().volumes,
            [(44, true), (80, false), (80, false)]
        );
        assert!(router.take_prefs_to_save().is_none());

        router.relay(Inbound::Command(Command::SetVolume {
            percent: 255,
            muted: false,
        }));
        assert_eq!(local.lock().unwrap().volumes.last(), Some(&(100, false)));
        assert_eq!(router.take_prefs_to_save().unwrap().volume, 100);
    }

    #[test]
    fn switching_resets_outgoing_engine_clears_queue_and_drops_pages() {
        let engine = Arc::new(Mutex::new(EngineState::default()));
        let mut router = Router::with_engines(Box::new(RecordingEngine(engine.clone())));
        let demo = ui(&mut router, "requestLibrary", json!({}));
        assert!(matches!(&demo[..], [Outbound::Library(lib)] if lib.demo));
        assert_eq!(
            error_code(&ui(&mut router, "playNext", json!({"track":play(0)}))),
            Some(IpcError::NotAllowed)
        );
        ui(
            &mut router,
            "playNow",
            json!({"track":serde_json::from_str::<Value>(TRACK_A).unwrap(),"origin":"pick"}),
        );
        let demo_entry = state(&router).current.unwrap();
        let root = PlainText::sanitize("Music");
        let switched = router.set_roots(vec![root.clone()]);
        assert!(
            matches!(&switched[..], [Outbound::Snapshot(_), Outbound::Settings(s)] if s.mode == LibMode::Local)
        );
        assert!(state(&router).current.is_none());
        assert_eq!(engine.lock().unwrap().resets, 0);
        router.set_library(catalog(530, &"x".repeat(1024)));
        let first = ui(&mut router, "requestLibrary", json!({}));
        ui(
            &mut router,
            "playNow",
            json!({"track":play(0),"origin":"pick"}),
        );
        assert!(state(&router).current.unwrap() > demo_entry);
        let switched = router.set_roots(vec![]);
        assert!(
            matches!(&switched[..], [Outbound::Snapshot(_), Outbound::Settings(s)] if s.mode == LibMode::Demo)
        );
        assert_eq!(engine.lock().unwrap().resets, 1);
        assert!(router.enter_demo().is_empty());
        assert_eq!(engine.lock().unwrap().resets, 1);
        assert_eq!(state(&router).current, None);
        assert_eq!(page_count(&router.tick(250)), 0);
        assert!(
            matches!(&ui(&mut router, "requestLibrary", json!({}))[..], [Outbound::Library(lib)] if lib.demo)
        );
        router.set_roots(vec![root]);
        let empty = ui(&mut router, "requestLibrary", json!({}));
        assert!(generation(&empty) > generation(&first));
        assert!(
            matches!(&empty[..], [Outbound::LibraryBegin { counts, .. }, Outbound::LibraryPage { last: true, .. }] if counts.songs == 0)
        );
    }

    #[test]
    fn local_tick_pumps_engine_failure_without_advancing_fake_time() {
        let engine = Arc::new(Mutex::new(EngineState::default()));
        let mut router = Router::with_local(
            Box::new(RecordingEngine(engine.clone())),
            catalog(2, "Tide"),
        );
        let messages = ui(
            &mut router,
            "playNow",
            json!({"track":play(0),"origin":"pick"}),
        );
        let (entry, _) = current_of(&messages).unwrap();
        engine.lock().unwrap().reports.push(PlayerReport::Failed {
            entry,
            reason: UnavailableReason::FileMissing,
        });
        assert!(no_player(&router.tick(250)));
        let QueueSnapshot::Open {
            current: Some(view),
            playing,
            ..
        } = router.snapshot()
        else {
            panic!("open queue");
        };
        assert!(!playing);
        assert_eq!(
            view.availability,
            Availability::Unavailable {
                reason: UnavailableReason::FileMissing
            }
        );

        let mut router = Router::with_local(fake(), catalog(2, "Tide"));
        ui(
            &mut router,
            "playNow",
            json!({"track":play(0),"origin":"pick"}),
        );
        router.tick(1_000);
        assert_eq!(state(&router).position_ms, 0);
    }

    #[test]
    fn settings_publish_scan_completion_and_shell_actions_are_taken_once() {
        let mut router = Router::with_engines(fake());
        let root = PlainText::sanitize("Music");
        router.set_roots(vec![root.clone()]);
        assert_eq!(router.mode(), HostMode::Local);
        assert_eq!(
            error_code(&ui(&mut router, "removeFolder", json!({"index":1}))),
            Some(IpcError::Bounds)
        );
        for (op, payload) in [
            ("addFolder", json!({})),
            ("removeFolder", json!({"index":0})),
            ("rescan", json!({})),
            ("clearArtCache", json!({})),
        ] {
            assert!(ui(&mut router, op, payload).is_empty());
        }
        assert_eq!(
            router.take_shell_requests(),
            vec![
                ShellRequest::PickFolder,
                ShellRequest::RemoveRoot(0),
                ShellRequest::Rescan,
                ShellRequest::ClearArtCache
            ]
        );
        assert!(router.take_shell_requests().is_empty());
        let scanning = ScanStatus::Scanning { found: 2 };
        assert!(
            matches!(&router.set_scan_status(scanning)[..], [Outbound::Settings(s)] if s.scan == scanning)
        );
        router.set_library(catalog(2, "Tide"));
        let idle = ScanStatus::Idle {
            songs: 2,
            skipped: Skipped {
                unsupported: 1,
                ..Skipped::default()
            },
        };
        assert!(
            matches!(&router.set_scan_status(idle)[..], [Outbound::Settings(s)] if s.scan == idle && s.folders == [root])
        );
        assert_eq!(page_count(&router.tick(0)), 0);
        assert!(
            matches!(&ui(&mut router, "setSetting", json!({"key":"mediaKeys","value":false}))[..],
            [Outbound::Settings(s)] if !s.media_keys && s.mode == LibMode::Local && s.scan == idle)
        );
        assert!(!router.take_prefs_to_save().unwrap().media_keys);
    }

    #[test]
    fn a_scan_that_changes_nothing_keeps_the_library_number_and_its_pages() {
        let mut router = Router::new(HostMode::Local);
        // Enough songs that pages are still waiting after the first reply.
        let library = || catalog(530, &"x".repeat(1024));
        router.set_library(library());
        let first = router.settings_snapshot().library_rev;
        assert_eq!(page_count(&ui(&mut router, "requestLibrary", json!({}))), 8);
        router.set_library(library());
        assert_eq!(router.settings_snapshot().library_rev, first);
        assert!(page_count(&router.tick(0)) > 0);
        router.set_library(catalog(3, "Tide"));
        assert_ne!(router.settings_snapshot().library_rev, first);
    }

    fn saved(
        current: Option<usize>,
        position_ms: u32,
        up_next: &[usize],
    ) -> banana_core::session::ResumeState {
        banana_core::session::ResumeState {
            current: current.map(song_id),
            position_ms,
            up_next: up_next.iter().copied().map(song_id).collect(),
            auto: Vec::new(),
            related: Vec::new(),
            shuffle: true,
            repeat: banana_core::queue::RepeatMode::All,
        }
    }

    /// The current song, whether it plays, where it is, and the ids waiting in Up next.
    fn queue_of(router: &Router) -> (Option<TrackIdentity>, bool, u32, Vec<TrackIdentity>) {
        let QueueSnapshot::Open {
            current,
            picks,
            lane,
            tail,
            playing,
            position_ms,
            ..
        } = router.snapshot()
        else {
            panic!("open snapshot");
        };
        (
            current.map(|view| view.entry.track.identity),
            playing,
            position_ms,
            picks
                .iter()
                .chain(&lane)
                .chain(&tail)
                .map(|view| view.entry.track.identity.clone())
                .collect(),
        )
    }

    fn local(indexes: &[usize]) -> Vec<TrackIdentity> {
        indexes
            .iter()
            .map(|index| TrackIdentity::Local(song_id(*index)))
            .collect()
    }

    fn resuming_router() -> Router {
        let mut router = Router::with_local(fake(), catalog(8, "Tide"));
        router.set_preferences(banana_store::Preferences::default());
        router
    }

    #[test]
    fn the_saved_queue_comes_back_paused_and_skips_songs_that_are_gone() {
        let mut router = resuming_router();
        router.stage_resume(Some(saved(Some(1), 30_000, &[3, 99, 4])));
        assert_eq!(
            router.resume_revision(),
            None,
            "nothing is saved while it waits"
        );
        assert_eq!(queue_of(&router).0, None);

        let out = router.restore_paused();
        let (current, playing, position_ms, up_next) = queue_of(&router);
        assert_eq!(current, Some(TrackIdentity::Local(song_id(1))));
        assert!(!playing, "a restored song never starts by itself");
        assert_eq!(position_ms, 30_000);
        assert_eq!(
            up_next,
            local(&[3, 4]),
            "the missing song is skipped, the order kept"
        );
        // The page, the tray, the taskbar and the media keys all take the snapshot: it says paused at that second.
        let shown = out
            .iter()
            .find_map(|message| match message {
                Outbound::Snapshot(snapshot) => Some(snapshot),
                _ => None,
            })
            .expect("the restore is announced with a snapshot");
        assert!(matches!(
            shown,
            QueueSnapshot::Open {
                playing: false,
                position_ms: 30_000,
                current: Some(_),
                ..
            }
        ));
        assert!(
            !out.iter()
                .any(|message| matches!(message, Outbound::Player(_)))
        );
        let settings = ui(&mut router, "requestSettings", json!({}));
        assert!(matches!(&settings[..], [Outbound::Settings(s)] if s.resume));

        // Until the listener does something, there is nothing new to save, so the saved file is left as it was.
        assert_eq!(router.resume_revision(), None);
        assert!(router.restore_paused().is_empty(), "it comes back once");
        ui(&mut router, "togglePlay", json!({}));
        assert!(router.resume_revision().is_some());
        let state = router.resume_state().unwrap().2;
        assert_eq!(state.current, Some(song_id(1)));
        assert_eq!(state.up_next, [song_id(3), song_id(4)]);
        assert!(state.shuffle);
    }

    #[test]
    fn a_missing_current_song_starts_the_next_one_that_exists_at_the_start() {
        let mut router = resuming_router();
        router.stage_resume(Some(saved(Some(99), 40_000, &[98, 2, 3])));
        router.restore_paused();
        let (current, playing, position_ms, up_next) = queue_of(&router);
        assert_eq!(current, Some(TrackIdentity::Local(song_id(2))));
        assert!(!playing);
        assert_eq!(position_ms, 0);
        assert_eq!(up_next, local(&[3]));

        // Nothing of it exists any more: nothing comes back, nothing plays.
        let mut router = resuming_router();
        router.stage_resume(Some(saved(Some(99), 40_000, &[98])));
        router.restore_paused();
        assert_eq!(queue_of(&router), (None, false, 0, Vec::new()));
    }

    /// An older Banana saved the local songs left waiting behind an Apple Music or SoundCloud song, with no current song.
    /// Such a file is not the queue that was playing, so its songs stay out; Shuffle and Repeat come back.
    #[test]
    fn a_saved_queue_with_no_current_song_brings_back_no_songs() {
        let mut router = resuming_router();
        router.stage_resume(Some(saved(None, 0, &[2, 3])));
        router.restore_paused();
        assert_eq!(queue_of(&router), (None, false, 0, Vec::new()));
        let state = router.resume_state().unwrap().2;
        assert!(state.shuffle);
        assert_eq!(state.repeat, banana_core::queue::RepeatMode::All);
    }

    #[test]
    fn what_the_listener_starts_first_wins_and_the_saved_queue_is_dropped() {
        let mut router = resuming_router();
        router.stage_resume(Some(saved(Some(1), 30_000, &[3, 4])));
        // Playing nothing yet: Play and volume change nothing about the wait.
        ui(&mut router, "setVolume", json!({"percent": 30}));
        assert_eq!(router.resume_revision(), None);
        ui(
            &mut router,
            "playNow",
            json!({"track": play(5), "origin": "pick"}),
        );
        assert!(
            router.resume_revision().is_some(),
            "from here the new queue is saved"
        );
        assert!(router.restore_paused().is_empty());
        let (current, _, _, up_next) = queue_of(&router);
        assert_eq!(current, Some(TrackIdentity::Local(song_id(5))));
        assert!(up_next.is_empty(), "none of the old queue came back");
    }

    #[test]
    fn clearing_the_queue_or_switching_off_deletes_the_saved_queue_and_stops_saving() {
        let mut router = resuming_router();
        router.stage_resume(Some(saved(Some(1), 30_000, &[3, 4])));
        router.restore_paused();
        assert!(!router.take_clear_resume());
        ui(&mut router, "clearQueue", json!({}));
        assert!(
            router.take_clear_resume(),
            "Clear queue clears what was saved"
        );
        assert!(!router.take_clear_resume(), "once");

        // A queue still waiting to come back is cleared too.
        let mut router = resuming_router();
        router.stage_resume(Some(saved(Some(1), 30_000, &[3, 4])));
        ui(&mut router, "clearQueue", json!({}));
        assert!(router.take_clear_resume());
        assert!(router.restore_paused().is_empty());

        // The switch: off drops the waiting queue, deletes the file and stops saving; on starts saving again.
        let mut router = resuming_router();
        router.stage_resume(Some(saved(Some(1), 30_000, &[3, 4])));
        let off = ui(
            &mut router,
            "setSetting",
            json!({"key": "resume", "value": false}),
        );
        assert!(matches!(&off[..], [Outbound::Settings(s)] if !s.resume));
        assert!(!router.take_prefs_to_save().unwrap().resume);
        assert!(router.take_clear_resume());
        assert!(router.restore_paused().is_empty());
        ui(
            &mut router,
            "playNow",
            json!({"track": play(2), "origin": "pick"}),
        );
        assert_eq!(
            router.resume_revision(),
            None,
            "switched off: nothing is saved"
        );
        let on = ui(
            &mut router,
            "setSetting",
            json!({"key": "resume", "value": true}),
        );
        assert!(matches!(&on[..], [Outbound::Settings(s)] if s.resume));
        assert!(router.take_prefs_to_save().unwrap().resume);
        assert!(!router.take_clear_resume());
        assert!(router.resume_revision().is_some());
        // Only the listener's page can flip it.
        for (sender, name) in [(Sender::Player, "player"), (Sender::Shell, "shell")] {
            let reply = router.handle(
                sender,
                &wire(name, 64, "setSetting", r#"{"key":"resume","value":false}"#),
            );
            assert_eq!(error_code(&reply), Some(IpcError::NotAllowed));
        }
    }

    #[test]
    fn a_saved_queue_is_only_kept_for_a_local_library_with_the_switch_on() {
        let mut demo = Router::new(HostMode::Demo);
        demo.stage_resume(Some(saved(Some(1), 0, &[2])));
        assert!(demo.restore_paused().is_empty());
        assert_eq!(demo.resume_revision(), None);

        let mut off = Router::with_local(fake(), catalog(8, "Tide"));
        off.set_preferences(banana_store::Preferences {
            resume: false,
            ..banana_store::Preferences::default()
        });
        off.stage_resume(Some(saved(Some(1), 0, &[2])));
        assert!(off.restore_paused().is_empty());
        assert_eq!(queue_of(&off), (None, false, 0, Vec::new()));
    }

    /// The fake, with a playhead the test sets and position reports the test hands it, like the local engine's.
    struct HeardEngine {
        fake: FakePlaybackEngine,
        head: Arc<Mutex<Option<banana_playback::Playhead>>>,
        reports: Arc<Mutex<Vec<PlayerReport>>>,
    }

    impl PlaybackEngine for HeardEngine {
        fn playhead(&self) -> Option<banana_playback::Playhead> {
            *self.head.lock().unwrap()
        }
        fn kind(&self) -> EngineKind {
            self.fake.kind()
        }
        fn apply(&mut self, cmd: &PlayerCommand) -> Result<(), EngineError> {
            self.fake.apply(cmd)
        }
        fn drain_reports(&mut self) -> Vec<PlayerReport> {
            let mut reports = self.fake.drain_reports();
            reports.append(&mut self.reports.lock().unwrap());
            reports
        }
    }

    #[test]
    fn a_local_position_tells_the_page_how_long_ago_the_sound_was_there() {
        use banana_playback::Playhead;
        use std::time::{Duration, Instant};
        let head = Arc::new(Mutex::new(None));
        let reports = Arc::new(Mutex::new(Vec::new()));
        let engine = HeardEngine {
            fake: FakePlaybackEngine::new(FakeScript::default()),
            head: Arc::clone(&head),
            reports: Arc::clone(&reports),
        };
        let mut router = Router::with_local(Box::new(engine), catalog(2, "Tide"));
        ui(
            &mut router,
            "playNow",
            json!({"track": play(0), "origin": "pick"}),
        );
        let QueueSnapshot::Open {
            current: Some(view),
            ..
        } = router.snapshot()
        else {
            panic!("a current song");
        };
        let entry = view.entry.id;
        let mut report = |position_ms| {
            reports
                .lock()
                .unwrap()
                .push(PlayerReport::Position { entry, position_ms });
            let said: Vec<_> = router
                .tick(0)
                .into_iter()
                .filter_map(|message| match message {
                    Outbound::Position {
                        entry: of,
                        position_ms,
                        age_ms,
                    } if of == entry => Some((position_ms, age_ms)),
                    _ => None,
                })
                .collect();
            assert_eq!(said.len(), 1, "{said:?}");
            said[0]
        };
        let heard = |position_ms, ago_ms, playing| {
            Some(Playhead {
                entry,
                position_ms,
                at: Instant::now() - Duration::from_millis(ago_ms),
                playing,
            })
        };
        // An engine that does not know when its sound is heard: the report is taken as now.
        assert_eq!(report(10_000), (10_000, 0));
        // The sound was at 10.25 s 40 ms ago, so it was at 10 s 290 ms ago (and the few ms this test takes).
        *head.lock().unwrap() = heard(10_250, 40, true);
        let (position_ms, age_ms) = report(10_000);
        assert_eq!(position_ms, 10_000);
        assert!((290..390).contains(&age_ms), "{age_ms}");
        // A playhead that does not describe the report says nothing: paused, behind it, too far ahead, or another song.
        for other in [
            heard(10_250, 40, false),
            heard(9_000, 40, true),
            heard(12_000, 40, true),
            heard(10_250, 2_000, true),
        ] {
            *head.lock().unwrap() = other;
            assert_eq!(report(10_000), (10_000, 0), "{other:?}");
        }
        *head.lock().unwrap() = Some(Playhead {
            entry: banana_core::ids::EntryId::from_raw(entry.get() + 100),
            ..heard(10_250, 40, true).unwrap()
        });
        assert_eq!(report(10_000), (10_000, 0));
    }
}

const TOGGLE: &[u8] = br#"{"v":1,"id":7,"sender":"ui","op":"togglePlay","payload":{}}"#;

fn tagged(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![tag];
    bytes.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(body);
    bytes
}

struct OneByte<R>(R);

impl<R: Read> Read for OneByte<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = buffer.len().min(1);
        self.0.read(&mut buffer[..count])
    }
}

#[test]
fn partial_reads_keep_consecutive_ipc_frames_intact() {
    let first = tagged(1, TOGGLE);
    let second = tagged(
        3,
        br#"{"v":1,"id":8,"sender":"shell","op":"activate","payload":{}}"#,
    );
    let mut input = OneByte(Cursor::new([first.clone(), second.clone()].concat()));
    let ui = read_frame(&mut input).unwrap().unwrap();
    assert_eq!(ui.sender, Sender::Ui);
    assert_eq!(ui.bytes.as_slice(), &first[1..]);
    assert!(matches!(
        banana_ipc::decode(&ui.bytes, ui.sender),
        Ok((7, Inbound::Command(Command::TogglePlay)))
    ));
    let shell = read_frame(&mut input).unwrap().unwrap();
    assert_eq!(shell.sender, Sender::Shell);
    assert_eq!(shell.bytes.as_slice(), &second[1..]);
    assert!(read_frame(&mut input).unwrap().is_none());
}

#[test]
fn framing_rejects_an_oversize_length_without_reading_the_body() {
    let mut frame = vec![1];
    frame.extend_from_slice(
        &u32::try_from(banana_ipc::MAX_FRAME_BYTES + 1)
            .unwrap()
            .to_le_bytes(),
    );
    frame.push(b'x');
    let mut input = Cursor::new(frame);
    assert!(matches!(
        read_frame(&mut input),
        Err(TransportError::Protocol)
    ));
    assert_eq!(input.position(), 5);
}

#[test]
fn bad_tag_and_eof_mid_frame_are_protocol_failures() {
    let frame = tagged(1, TOGGLE);
    for input in [
        &[4_u8][..],
        &frame[..1],
        &frame[..4],
        &frame[..frame.len() - 1],
    ] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        assert_eq!(
            run(input, &mut stdout, &mut stderr),
            Err(TransportError::Protocol)
        );
        assert!(stdout.is_empty());
        assert_eq!(stderr, b"v0 id=0 sender=shell op=quit bytes=0\n");
    }
}

#[test]
fn player_effects_and_ui_updates_get_distinct_tags_and_unchanged_frames() {
    for (tag, message) in [
        (2, Outbound::Player(PlayerCommand::Pause)),
        (1, Outbound::Snapshot(Session::default().snapshot())),
    ] {
        let mut output = Vec::new();
        write_message(&mut output, &message).unwrap();
        assert_eq!(output[0], tag);
        assert_eq!(output[1..], banana_ipc::encode(&message).unwrap());
    }
}

#[test]
fn channel_mismatch_cannot_relay_to_core_and_ui_commands_get_a_snapshot() {
    let input = [tagged(2, TOGGLE), tagged(1, TOGGLE)].concat();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    run(input.as_slice(), &mut stdout, &mut stderr).unwrap();

    let mut frames = Cursor::new(stdout);
    let error = read_frame(&mut frames).unwrap().unwrap();
    assert_eq!(error.sender, Sender::Ui);
    assert_eq!(
        error.bytes.as_slice(),
        banana_ipc::encode(&Outbound::Error {
            code: IpcError::SenderMismatch
        })
        .unwrap()
    );
    let snapshot = read_frame(&mut frames).unwrap().unwrap();
    assert_eq!(snapshot.sender, Sender::Ui);
    let mut session = Session::default();
    session.handle(Input::Account(AccountEvent::Reauthorized {
        result: AccountMatch::Confirmed,
    }));
    assert_eq!(
        snapshot.bytes.as_slice(),
        banana_ipc::encode(&Outbound::Snapshot(session.snapshot())).unwrap()
    );
    assert!(read_frame(&mut frames).unwrap().is_none());
    assert_eq!(
        stderr,
        format!("v1 id=7 sender=ui op=togglePlay bytes={}\n", TOGGLE.len()).as_bytes()
    );
}

#[test]
fn authorized_frame_logs_only_validated_metadata() {
    let body = br#"{"v":1,"id":42,"sender":"player","op":"authorized","payload":{"music_user_token":"test-only-credential"}}"#;
    let frame = tagged(2, body);
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    run(frame.as_slice(), &mut stdout, &mut stderr).unwrap();
    assert_eq!(
        stderr,
        format!(
            "v1 id=42 sender=player op=authorized bytes={}\n",
            body.len()
        )
        .as_bytes()
    );
    let response = read_frame(&mut stdout.as_slice()).unwrap().unwrap();
    assert_eq!(response.sender, Sender::Ui);
    assert_eq!(
        response.bytes.as_slice(),
        banana_ipc::encode(&Outbound::Error {
            code: IpcError::NotAllowed
        })
        .unwrap()
    );
}

const TRACK_A: &str = r#"{"identity":{"catalog":"101"},"libraryId":null,"title":"Alpha","artist":"Artist","album":null,"durationMs":1000}"#;
const TRACK_B: &str = r#"{"identity":{"catalog":"102"},"libraryId":null,"title":"Bravo","artist":"Artist","album":null,"durationMs":1000}"#;

#[test]
fn stdio_routes_to_the_external_player_and_stops_on_shell_quit() {
    let play = format!(
        r#"{{"v":1,"id":1,"sender":"ui","op":"playNow","payload":{{"track":{TRACK_A},"origin":"pick"}}}}"#
    );
    let quit = br#"{"v":1,"id":2,"sender":"shell","op":"quit","payload":{}}"#;
    let input = [
        tagged(1, play.as_bytes()),
        tagged(3, quit),
        tagged(1, TOGGLE),
    ]
    .concat();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    run(input.as_slice(), &mut stdout, &mut stderr).unwrap();

    let mut frames = stdout.as_slice();
    let mut has_player_frame = false;
    while let Some(frame) = read_frame(&mut frames).unwrap() {
        has_player_frame |= frame.sender == Sender::Player;
    }
    assert!(
        has_player_frame,
        "stdio did not send an external player frame"
    );
    assert_eq!(
        stderr,
        format!(
            "v1 id=1 sender=ui op=playNow bytes={}\nv1 id=2 sender=shell op=quit bytes={}\n",
            play.len(),
            quit.len()
        )
        .as_bytes()
    );
}

/// A decoder-ready frame: 4-byte little-endian length, then the JSON body.
fn wire(sender: &str, id: u32, op: &str, payload: &str) -> Vec<u8> {
    let body =
        format!(r#"{{"v":1,"id":{id},"sender":"{sender}","op":"{op}","payload":{payload}}}"#);
    let mut frame = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
    frame.extend_from_slice(body.as_bytes());
    frame
}

fn current_of(outbound: &[Outbound]) -> Option<(EntryId, Origin)> {
    outbound.iter().rev().find_map(|message| match message {
        Outbound::Snapshot(QueueSnapshot::Open {
            current: Some(view),
            ..
        }) => Some((view.entry.id, view.entry.origin.clone())),
        _ => None,
    })
}

fn loads_window(outbound: &[Outbound]) -> bool {
    outbound
        .iter()
        .any(|message| matches!(message, Outbound::Player(PlayerCommand::LoadWindow(_))))
}

#[test]
fn activated_session_play_now_rewrites_source_origin_to_pick() {
    let mut router = Router::new(HostMode::HeadlessTest);
    assert_eq!(router.mode(), HostMode::HeadlessTest);
    let payload = format!(
        r#"{{"track":{TRACK_A},"origin":{{"source":{{"source":{{"kind":"album","id":"alb1","title":"Album"}},"position":3,"lane_seq":9}}}}}}"#
    );
    let outbound = router.handle(Sender::Ui, &wire("ui", 1, "playNow", &payload));

    assert!(loads_window(&outbound), "no LoadWindow in {outbound:?}");
    let (id, origin) = current_of(&outbound).expect("an open snapshot with a current track");
    assert_eq!(id, EntryId::from_raw(1));
    assert_eq!(origin, Origin::Pick);
}

#[test]
fn router_tick_advances_the_handoff() {
    let mut router = Router::new(HostMode::HeadlessTest);
    let now = format!(r#"{{"track":{TRACK_A},"origin":"pick"}}"#);
    router.handle(Sender::Ui, &wire("ui", 1, "playNow", &now));
    let next = format!(r#"{{"track":{TRACK_B}}}"#);
    router.handle(Sender::Ui, &wire("ui", 2, "playNext", &next));
    assert!(router.tick(0).is_empty(), "nothing awaits a handoff yet");

    let ended = router.handle(
        Sender::Player,
        &wire("player", 3, "playerReport", r#"{"type":"ended","entry":1}"#),
    );
    assert!(!ended.is_empty(), "Ended publishes the awaiting state");
    assert_eq!(current_of(&ended).unwrap().0, EntryId::from_raw(1));

    let advanced = router.tick(1_000);
    assert!(loads_window(&advanced), "no LoadWindow in {advanced:?}");
    assert_eq!(current_of(&advanced).unwrap().0, EntryId::from_raw(2));
    assert!(router.tick(2_000).is_empty(), "the handoff happens once");
}

#[test]
fn router_surfaces_wiped_effect_on_sign_out() {
    let mut router = Router::new(HostMode::Demo);
    let outbound = router.handle(Sender::Ui, &wire("ui", 1, "signOut", "{}"));

    assert!(
        matches!(
            outbound.iter().find(|m| matches!(m, Outbound::Snapshot(_))),
            Some(Outbound::Snapshot(QueueSnapshot::Locked { .. }))
        ),
        "no locked snapshot in {outbound:?}"
    );
    assert!(matches!(router.snapshot(), QueueSnapshot::Locked { .. }));
    assert_eq!(router.take_wiped(), vec![WipeReason::SignOut]);
    assert!(router.take_wiped().is_empty(), "take_wiped drains");
}

// Demo mode: catalog, fake engine and tray mapping.

const GOLDEN_HOUR: &str =
    r#"{"source":{"kind":"playlist","id":"pl.golden-hour","title":"Golden Hour"},"startAt":0}"#;

struct Open {
    current: Option<u64>,
    playing: bool,
    position_ms: u32,
    lane: usize,
    lane_source: Option<String>,
}

fn last_open(outbound: &[Outbound]) -> Option<Open> {
    outbound.iter().rev().find_map(|message| match message {
        Outbound::Snapshot(snapshot) => open_of(snapshot),
        _ => None,
    })
}

fn open_of(snapshot: &QueueSnapshot) -> Option<Open> {
    match snapshot {
        QueueSnapshot::Open {
            current,
            playing,
            position_ms,
            lane,
            lane_source,
            ..
        } => Some(Open {
            current: current.as_ref().map(|view| view.entry.id.get()),
            playing: *playing,
            position_ms: *position_ms,
            lane: lane.len(),
            lane_source: lane_source.as_ref().map(|s| s.id.as_str().to_owned()),
        }),
        QueueSnapshot::Locked { .. } => None,
    }
}

fn state(router: &Router) -> Open {
    open_of(&router.snapshot()).expect("demo session is open")
}

fn no_player(outbound: &[Outbound]) -> bool {
    !outbound.iter().any(|m| matches!(m, Outbound::Player(_)))
}

fn error_code(outbound: &[Outbound]) -> Option<IpcError> {
    match outbound {
        [Outbound::Error { code }] => Some(*code),
        _ => None,
    }
}

/// Ticks in 250 ms steps from `from_ms` up to and including `to_ms`.
fn tick_range(router: &mut Router, from_ms: u64, to_ms: u64) -> Vec<Outbound> {
    let mut all = Vec::new();
    let mut now = from_ms;
    while now <= to_ms {
        all.extend(router.tick(now));
        now += 250;
    }
    all
}

fn tray(router: &mut Router, id: u32, action: &str) -> Vec<Outbound> {
    router.handle(
        Sender::Shell,
        &wire(
            "shell",
            id,
            "trayAction",
            &format!(r#"{{"action":"{action}"}}"#),
        ),
    )
}

/// Plays A (1 s long), then queues B (1 s long) as the next pick.
fn demo_with_two_picks() -> (Router, Vec<Outbound>) {
    let mut router = Router::new(HostMode::Demo);
    let mut all = router.handle(
        Sender::Ui,
        &wire(
            "ui",
            1,
            "playNow",
            &format!(r#"{{"track":{TRACK_A},"origin":"pick"}}"#),
        ),
    );
    all.extend(router.handle(
        Sender::Ui,
        &wire("ui", 2, "playNext", &format!(r#"{{"track":{TRACK_B}}}"#)),
    ));
    (router, all)
}

#[test]
fn demo_search_returns_both_harbor_tracks_under_the_envelope_id() {
    let mut router = Router::new(HostMode::Demo);
    let outbound = router.handle(
        Sender::Ui,
        &wire("ui", 41, "search", r#"{"query":"harbor"}"#),
    );
    match outbound.as_slice() {
        [Outbound::SearchResults { query_id, tracks }] => {
            assert_eq!(*query_id, 41);
            let titles: Vec<&str> = tracks.iter().map(|t| t.title.as_str()).collect();
            assert_eq!(titles.len(), 2, "{titles:?}");
            assert!(titles.contains(&"Harbor") && titles.contains(&"Harbor (Live)"));
        }
        other => panic!("expected search results, got {other:?}"),
    }
}

#[test]
fn search_over_the_query_bound_is_a_bounds_error() {
    let mut router = Router::new(HostMode::Demo);
    let long = "h".repeat(banana_ipc::MAX_QUERY_BYTES + 1);
    let outbound = router.handle(
        Sender::Ui,
        &wire("ui", 3, "search", &format!(r#"{{"query":"{long}"}}"#)),
    );
    assert_eq!(error_code(&outbound), Some(IpcError::Bounds));
}

#[test]
fn demo_start_collection_opens_the_golden_hour_lane_with_nine_tracks() {
    let mut router = Router::new(HostMode::Demo);
    let outbound = router.handle(Sender::Ui, &wire("ui", 5, "startCollection", GOLDEN_HOUR));
    assert!(no_player(&outbound), "{outbound:?}");
    let open = last_open(&outbound).expect("an open snapshot");
    assert_eq!(open.lane_source.as_deref(), Some("pl.golden-hour"));
    assert_eq!(usize::from(open.current.is_some()) + open.lane, 9);
    assert!(open.playing);
}

#[test]
fn play_next_run_joins_behind_the_run_and_ahead_of_older_picks_over_the_wire() {
    let mut router = Router::new(HostMode::Demo);
    router.handle(Sender::Ui, &wire("ui", 1, "startCollection", GOLDEN_HOUR));
    let old = format!(r#"{{"track":{TRACK_A}}}"#);
    let first = format!(r#"{{"track":{TRACK_B},"join":false}}"#);
    let second = format!(r#"{{"track":{TRACK_A},"join":true}}"#);
    router.handle(Sender::Ui, &wire("ui", 2, "playNext", &old));
    router.handle(Sender::Ui, &wire("ui", 3, "playNextRun", &first));
    router.handle(Sender::Ui, &wire("ui", 4, "playNextRun", &second));
    let QueueSnapshot::Open { picks, .. } = router.snapshot() else {
        panic!("open snapshot");
    };
    assert_eq!(
        picks
            .iter()
            .map(|view| view.entry.track.title.as_str())
            .collect::<Vec<_>>(),
        ["Bravo", "Alpha", "Alpha"],
        "the run keeps its order and sits ahead of the older pick"
    );
    // A run song needs its join flag, takes no stray fields and goes through the same track checks as Play next.
    let missing = format!(r#"{{"track":{TRACK_B}}}"#);
    let stray = format!(r#"{{"track":{TRACK_B},"join":true,"origin":"pick"}}"#);
    for (id, payload) in [(5, &missing), (6, &stray)] {
        assert_eq!(
            error_code(&router.handle(Sender::Ui, &wire("ui", id, "playNextRun", payload))),
            Some(IpcError::Schema)
        );
    }
}

#[test]
fn a_page_list_becomes_the_lane_and_leaves_out_songs_the_host_refuses() {
    let mut router = Router::new(HostMode::Demo);
    let local = TRACK_B.replace(
        r#""catalog":"102""#,
        r#""local":"l.00000000000000000000000000000001""#,
    );
    assert_ne!(local, TRACK_B);
    let source = r#"{"kind":"playlist","id":"p1","title":"Mine"}"#;
    let start = format!(r#"{{"list":1,"source":{source},"tracks":[{TRACK_A},{local},{TRACK_B}]}}"#);
    let outbound = router.handle(Sender::Ui, &wire("ui", 1, "startList", &start));
    assert_eq!(error_code(&outbound), None);
    let more = format!(r#"{{"list":1,"tracks":[{TRACK_A}]}}"#);
    router.handle(Sender::Ui, &wire("ui", 2, "extendList", &more));
    let QueueSnapshot::Open {
        current,
        picks,
        lane,
        lane_source,
        ..
    } = router.snapshot()
    else {
        panic!("open snapshot");
    };
    assert_eq!(current.unwrap().entry.track.title.as_str(), "Alpha");
    assert!(picks.is_empty());
    assert_eq!(
        lane.iter()
            .map(|view| view.entry.track.title.as_str())
            .collect::<Vec<_>>(),
        ["Bravo", "Alpha"]
    );
    assert_eq!(lane_source.unwrap().title.as_str(), "Mine");

    let refused = format!(r#"{{"list":2,"source":{source},"tracks":[{local}]}}"#);
    assert_eq!(
        error_code(&router.handle(Sender::Ui, &wire("ui", 3, "startList", &refused))),
        Some(IpcError::NotAllowed)
    );
}

#[test]
fn a_drop_inside_a_collection_keeps_the_anchor_and_rejects_an_invalid_batch() {
    let mut router = Router::new(HostMode::Demo);
    router.handle(Sender::Ui, &wire("ui", 1, "startCollection", GOLDEN_HOUR));
    let QueueSnapshot::Open { lane, .. } = router.snapshot() else {
        panic!()
    };
    let before = lane[2].entry.id.get();
    let payload = format!(r#"{{"tracks":[{TRACK_A},{TRACK_B}],"before":{before}}}"#);
    let result = router.handle(Sender::Ui, &wire("ui", 2, "insertBefore", &payload));
    assert!(
        result
            .iter()
            .any(|out| matches!(out, Outbound::Notice(n) if n.undo.is_some()))
    );
    let QueueSnapshot::Open { lane: after, .. } = router.snapshot() else {
        panic!()
    };
    assert_eq!(after[2].entry.track.title.as_str(), "Alpha");
    assert_eq!(after[3].entry.track.title.as_str(), "Bravo");
    assert_eq!(after[4].entry.id.get(), before);
    let forged = payload.replace(
        r#""catalog":"102""#,
        r#""local":"l.00000000000000000000000000000001""#,
    );
    assert_eq!(
        error_code(&router.handle(Sender::Ui, &wire("ui", 3, "insertBefore", &forged))),
        Some(IpcError::NotAllowed)
    );
    let QueueSnapshot::Open {
        lane: unchanged, ..
    } = router.snapshot()
    else {
        panic!()
    };
    assert_eq!(unchanged.len(), after.len());
}

#[test]
fn add_to_end_appends_after_play_next_and_lane_and_clear_queue_is_undoable() {
    use banana_core::notice::NoticeKind;
    let mut router = Router::new(HostMode::Demo);
    router.handle(Sender::Ui, &wire("ui", 1, "startCollection", GOLDEN_HOUR));
    let next = format!(r#"{{"track":{TRACK_A}}}"#);
    let end = format!(r#"{{"track":{TRACK_B}}}"#);
    router.handle(Sender::Ui, &wire("ui", 2, "playNext", &next));
    let added = router.handle(Sender::Ui, &wire("ui", 3, "addToEnd", &end));
    let undo_token = added
        .iter()
        .rev()
        .find_map(|message| match message {
            Outbound::Notice(notice) => match &notice.kind {
                NoticeKind::AddedAtEnd { title } => {
                    assert_eq!(title.as_str(), "Bravo");
                    notice.undo
                }
                other => panic!("expected AddedAtEnd, got {other:?}"),
            },
            _ => None,
        })
        .expect("add to end carries an Undo token");
    assert!(undo_token.0 > 0);
    let QueueSnapshot::Open {
        current,
        picks,
        lane,
        tail,
        upcoming_count,
        ..
    } = router.snapshot()
    else {
        panic!("open snapshot");
    };
    let current_id = current.expect("current stays loaded").entry.id;
    assert_eq!(
        picks
            .iter()
            .map(|view| view.entry.track.title.as_str())
            .collect::<Vec<_>>(),
        ["Alpha"]
    );
    assert_eq!(lane.len(), 8, "the collection lane is untouched");
    assert_eq!(
        tail.iter()
            .map(|view| view.entry.track.title.as_str())
            .collect::<Vec<_>>(),
        ["Bravo"]
    );
    assert_eq!(upcoming_count, 10);
    // A second Add to queue joins the end, after the first, in wire order.
    router.handle(Sender::Ui, &wire("ui", 4, "addToEnd", &next));
    let QueueSnapshot::Open { tail, .. } = router.snapshot() else {
        panic!("open snapshot");
    };
    assert_eq!(
        tail.iter()
            .map(|view| view.entry.track.title.as_str())
            .collect::<Vec<_>>(),
        ["Bravo", "Alpha"]
    );
    let extra = format!(r#"{{"track":{TRACK_B},"origin":"queued"}}"#);
    assert_eq!(
        error_code(&router.handle(Sender::Ui, &wire("ui", 5, "addToEnd", &extra))),
        Some(IpcError::Schema)
    );
    // Clear removes every upcoming group, keeps the current song, and one Undo from its notice restores all.
    let cleared = router.handle(Sender::Ui, &wire("ui", 6, "clearQueue", "{}"));
    let clear_token = cleared
        .iter()
        .rev()
        .find_map(|message| match message {
            Outbound::Notice(notice) => match notice.kind {
                NoticeKind::Cleared { count } => {
                    assert_eq!(count, 11);
                    notice.undo
                }
                ref other => panic!("expected Cleared, got {other:?}"),
            },
            _ => None,
        })
        .expect("clear carries an Undo token");
    let QueueSnapshot::Open {
        current,
        picks,
        lane,
        tail,
        upcoming_count,
        can_next,
        ..
    } = router.snapshot()
    else {
        panic!("open snapshot");
    };
    assert_eq!(current.unwrap().entry.id, current_id);
    assert!(picks.is_empty() && lane.is_empty() && tail.is_empty());
    assert_eq!((upcoming_count, can_next), (0, false));
    router.handle(
        Sender::Ui,
        &wire(
            "ui",
            7,
            "undo",
            &format!(
                r#"{{"scope":{{"kind":"notice","token":{}}}}}"#,
                clear_token.0
            ),
        ),
    );
    let QueueSnapshot::Open {
        picks,
        lane,
        tail,
        upcoming_count,
        ..
    } = router.snapshot()
    else {
        panic!("open snapshot");
    };
    assert_eq!(upcoming_count, 11);
    assert_eq!(picks.len(), 1);
    assert_eq!(lane.len(), 8);
    assert_eq!(
        tail.iter()
            .map(|view| view.entry.track.title.as_str())
            .collect::<Vec<_>>(),
        ["Bravo", "Alpha"]
    );
}

#[test]
fn one_queue_removal_notice_restores_every_selected_entry_through_the_bridge() {
    use banana_core::notice::NoticeKind;
    use serde_json::json;
    let mut router = Router::new(HostMode::Demo);
    router.handle(Sender::Ui, &wire("ui", 1, "startCollection", GOLDEN_HOUR));
    let lane_ids = |router: &Router| {
        let QueueSnapshot::Open { lane, .. } = router.snapshot() else {
            panic!("open snapshot");
        };
        lane.into_iter().map(|row| row.entry.id).collect::<Vec<_>>()
    };
    let before = lane_ids(&router);
    let payload = json!({"entries": &before[1..7]}).to_string();
    let removed = router.handle(Sender::Ui, &wire("ui", 2, "removeMany", &payload));
    let tokens: Vec<_> = removed
        .iter()
        .filter_map(|message| match message {
            Outbound::Notice(notice) => {
                assert_eq!(notice.kind, NoticeKind::RemovedMany { count: 6 });
                Some(notice.undo.unwrap().0)
            }
            _ => None,
        })
        .collect();
    assert_eq!(tokens.len(), 1);
    assert_eq!(lane_ids(&router), [before[0], before[7]]);
    let payload = json!({"scope": {"kind": "notice", "token": tokens[0]}}).to_string();
    router.handle(Sender::Ui, &wire("ui", 3, "undo", &payload));
    assert_eq!(lane_ids(&router), before);
}

#[test]
fn demo_unknown_collection_is_not_allowed_and_leaves_the_queue_alone() {
    let mut router = Router::new(HostMode::Demo);
    let outbound = router.handle(
        Sender::Ui,
        &wire(
            "ui",
            6,
            "startCollection",
            r#"{"source":{"kind":"playlist","id":"pl.missing","title":"Missing"},"startAt":0}"#,
        ),
    );
    assert_eq!(error_code(&outbound), Some(IpcError::NotAllowed));
    assert_eq!(state(&router).current, None);
}

#[test]
fn demo_scripted_run_never_emits_player_commands_and_the_engine_drives_state() {
    let (mut router, mut all) = demo_with_two_picks();
    all.extend(tick_range(&mut router, 0, 500));
    let playing = state(&router);
    assert!(playing.playing);
    assert!(playing.position_ms > 0, "position stays at 0");

    for (id, op) in [
        (10, "next"),
        (11, "previous"),
        (12, "togglePlay"),
        (13, "togglePlay"),
    ] {
        all.extend(router.handle(Sender::Ui, &wire("ui", id, op, "{}")));
        // 100 ms steps keep each 1 s fixture track from running out.
        let now = 500 + u64::from(id - 9) * 100;
        all.extend(router.tick(now));
        let after = state(&router);
        if op == "next" {
            assert_eq!(after.current, Some(2), "next did not move to B");
        }
        if op == "previous" {
            assert_eq!(after.current, Some(1), "previous did not return to A");
        }
    }
    assert!(no_player(&all), "Outbound::Player leaked: {all:?}");
    let last = state(&router);
    assert!(last.playing);
    assert!(last.position_ms > 0, "position did not move after resume");
}

#[test]
fn demo_tick_moves_position_and_pause_holds_it() {
    let mut router = Router::new(HostMode::Demo);
    router.handle(Sender::Ui, &wire("ui", 1, "playNow", r#"{"track":{"identity":{"catalog":"c001"},"libraryId":null,"title":"Low Tide","artist":"North Hall","album":"Shoreline","durationMs":222000},"origin":"pick"}"#));
    tick_range(&mut router, 0, 1_000);
    let first = state(&router).position_ms;
    tick_range(&mut router, 1_250, 2_000);
    let second = state(&router).position_ms;
    assert!(first > 0 && second > first, "{first} then {second}");

    router.handle(Sender::Ui, &wire("ui", 2, "togglePlay", "{}"));
    let paused = state(&router);
    assert!(!paused.playing);
    tick_range(&mut router, 2_250, 4_000);
    assert_eq!(state(&router).position_ms, paused.position_ms);
}

#[test]
fn demo_track_auto_advances_at_its_end() {
    let (mut router, _) = demo_with_two_picks();
    assert_eq!(state(&router).current, Some(1));
    let outbound = tick_range(&mut router, 0, 2_000);
    assert!(no_player(&outbound));
    let after = state(&router);
    assert_eq!(after.current, Some(2), "B did not take over");
}

#[test]
fn demo_tick_gap_is_capped_at_five_seconds() {
    let mut router = Router::new(HostMode::Demo);
    router.handle(Sender::Ui, &wire("ui", 1, "playNow", r#"{"track":{"identity":{"catalog":"c001"},"libraryId":null,"title":"Low Tide","artist":"North Hall","album":"Shoreline","durationMs":222000},"origin":"pick"}"#));
    router.tick(0);
    router.tick(60_000);
    let position = state(&router).position_ms;
    assert!(position > 0 && position <= 5_000, "{position}");
}

#[test]
fn demo_tray_play_pause_next_previous_and_show_window() {
    let (mut router, _) = demo_with_two_picks();
    tick_range(&mut router, 0, 500);

    let paused = tray(&mut router, 20, "playPause");
    assert!(!last_open(&paused).expect("a snapshot").playing);
    let resumed = tray(&mut router, 21, "playPause");
    assert!(last_open(&resumed).expect("a snapshot").playing);

    tray(&mut router, 22, "next");
    assert_eq!(state(&router).current, Some(2));
    tray(&mut router, 23, "previous");
    assert_eq!(state(&router).current, Some(1));

    let shown = tray(&mut router, 24, "showWindow");
    assert!(
        matches!(shown.as_slice(), [Outbound::Snapshot(_)]),
        "{shown:?}"
    );
    assert!(no_player(&shown));
}

#[test]
fn demo_tray_quit_sets_quit_requested_and_shell_quit_does_too() {
    let mut router = Router::new(HostMode::Demo);
    assert!(!router.quit_requested());
    assert!(tray(&mut router, 30, "quit").is_empty());
    assert!(router.quit_requested());

    let mut shell = Router::new(HostMode::Demo);
    assert!(shell.relay(Inbound::Quit).is_empty());
    assert!(shell.quit_requested());
}

#[test]
fn shell_shuffle_toggles_current_core_state_on_each_click() {
    let mut router = Router::new(HostMode::Demo);
    for (id, expected) in [(20, true), (21, false), (22, true)] {
        let result = tray(&mut router, id, "toggleShuffle");
        assert!(result.iter().any(|message| matches!(
            message, Outbound::Snapshot(QueueSnapshot::Open { shuffle, .. }) if *shuffle == expected
        )));
    }
}

#[test]
fn shell_shuffle_does_nothing_when_the_session_is_locked() {
    let mut router = Router::new(HostMode::Demo);
    router.handle(Sender::Ui, &wire("ui", 1, "signOut", "{}"));
    let QueueSnapshot::Locked { rev } = router.snapshot() else {
        panic!("sign out must lock the session");
    };
    assert!(tray(&mut router, 2, "toggleShuffle").is_empty());
    assert!(matches!(router.snapshot(), QueueSnapshot::Locked { rev: after } if rev == after));
}

#[test]
fn shell_repeat_cycles_off_all_one_off_from_the_core_state() {
    use banana_core::queue::RepeatMode;
    let mut router = Router::new(HostMode::Demo);
    for (id, expected) in [
        (40, RepeatMode::All),
        (41, RepeatMode::One),
        (42, RepeatMode::Off),
        (43, RepeatMode::All),
    ] {
        let result = tray(&mut router, id, "cycleRepeat");
        assert!(
            result.iter().any(|message| matches!(
                message, Outbound::Snapshot(QueueSnapshot::Open { repeat, .. }) if *repeat == expected
            )),
            "{id}: {result:?}"
        );
    }
    // The page's own setRepeat moves the same state, and the next click cycles on from there.
    router.handle(
        Sender::Ui,
        &wire("ui", 44, "setRepeat", r#"{"mode":"one"}"#),
    );
    let result = tray(&mut router, 45, "cycleRepeat");
    assert!(result.iter().any(|message| matches!(
        message,
        Outbound::Snapshot(QueueSnapshot::Open {
            repeat: RepeatMode::Off,
            ..
        })
    )));
}

#[test]
fn shell_repeat_does_nothing_when_the_session_is_locked() {
    let mut router = Router::new(HostMode::Demo);
    router.handle(Sender::Ui, &wire("ui", 1, "signOut", "{}"));
    let QueueSnapshot::Locked { rev } = router.snapshot() else {
        panic!("sign out must lock the session");
    };
    assert!(tray(&mut router, 2, "cycleRepeat").is_empty());
    assert!(matches!(router.snapshot(), QueueSnapshot::Locked { rev: after } if rev == after));
}

#[test]
fn demo_catalog_errors_map_to_not_allowed_and_are_logged_by_name() {
    let mut catalog = banana_api::MockAppleCatalog::demo();
    catalog.fail_next(banana_api::ApiError::Offline);
    catalog.fail_next(banana_api::ApiError::Server { status: 503 });
    let mut router = Router::with_demo_fixtures(catalog, banana_playback::FakeScript::default());

    let search = router.handle(
        Sender::Ui,
        &wire("ui", 1, "search", r#"{"query":"harbor"}"#),
    );
    assert_eq!(error_code(&search), Some(IpcError::NotAllowed));
    let lane = router.handle(Sender::Ui, &wire("ui", 2, "startCollection", GOLDEN_HOUR));
    assert_eq!(error_code(&lane), Some(IpcError::NotAllowed));
    assert_eq!(state(&router).current, None);
    let log = router.drain_log();
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log.iter().all(|line| !line.contains("harbor")), "{log:?}");

    let retry = router.handle(
        Sender::Ui,
        &wire("ui", 3, "search", r#"{"query":"harbor"}"#),
    );
    assert!(matches!(
        retry.as_slice(),
        [Outbound::SearchResults { query_id: 3, .. }]
    ));
}

#[test]
fn demo_play_now_still_rewrites_the_origin_to_pick_without_player_output() {
    let mut router = Router::new(HostMode::Demo);
    let payload = format!(
        r#"{{"track":{TRACK_A},"origin":{{"source":{{"source":{{"kind":"album","id":"alb1","title":"Album"}},"position":3,"lane_seq":9}}}}}}"#
    );
    let outbound = router.handle(Sender::Ui, &wire("ui", 1, "playNow", &payload));
    assert!(no_player(&outbound), "{outbound:?}");
    let (id, origin) = current_of(&outbound).expect("an open snapshot with a current track");
    assert_eq!(id, EntryId::from_raw(1));
    assert_eq!(origin, Origin::Pick);
}

#[test]
fn relay_without_an_envelope_uses_query_id_zero() {
    let mut router = Router::new(HostMode::Demo);
    let outbound = router.relay(Inbound::Search {
        query: "harbor".to_owned(),
    });
    assert!(matches!(
        outbound.as_slice(),
        [Outbound::SearchResults { query_id: 0, .. }]
    ));
    let with_id = router.relay_with_id(
        9,
        Inbound::Search {
            query: "harbor".to_owned(),
        },
    );
    assert!(matches!(
        with_id.as_slice(),
        [Outbound::SearchResults { query_id: 9, .. }]
    ));
}

#[test]
fn diagnostics_stay_not_allowed_in_every_mode() {
    for mode in [HostMode::Demo, HostMode::HeadlessTest, HostMode::Live] {
        let mut router = Router::new(mode);
        assert_eq!(
            error_code(&router.relay(Inbound::RequestDiagnostics)),
            Some(IpcError::NotAllowed),
            "{mode:?}"
        );
    }
}

#[test]
fn headless_test_mode_keeps_search_and_tray_not_allowed() {
    let mut router = Router::new(HostMode::HeadlessTest);
    let search = router.handle(
        Sender::Ui,
        &wire("ui", 1, "search", r#"{"query":"harbor"}"#),
    );
    assert_eq!(error_code(&search), Some(IpcError::NotAllowed));
    assert_eq!(
        error_code(&tray(&mut router, 2, "playPause")),
        Some(IpcError::NotAllowed)
    );
}

#[test]
fn router_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<Router>();
}

#[test]
fn live_mode_keeps_search_and_tray_not_allowed() {
    let mut router = Router::new(HostMode::Live);
    let search = router.handle(
        Sender::Ui,
        &wire("ui", 1, "search", r#"{"query":"harbor"}"#),
    );
    assert_eq!(error_code(&search), Some(IpcError::NotAllowed));
    for action in ["playPause", "next", "previous", "showWindow", "quit"] {
        assert_eq!(
            error_code(&tray(&mut router, 2, action)),
            Some(IpcError::NotAllowed)
        );
    }
}

#[test]
fn only_demo_serves_a_valid_bounded_library() {
    let request = wire("ui", 45, "requestLibrary", "{}");
    for mode in [HostMode::HeadlessTest, HostMode::Live] {
        let reply = Router::new(mode).handle(Sender::Ui, &request);
        assert_eq!(error_code(&reply), Some(IpcError::NotAllowed));
    }

    let reply = Router::new(HostMode::Demo).handle(Sender::Ui, &request);
    let [message @ Outbound::Library(library)] = reply.as_slice() else {
        panic!("expected library, got {reply:?}");
    };
    let frame = banana_ipc::encode(message).unwrap();
    let body = &frame[4..];
    assert!(body.len() < 48 * 1024 && body.len() < banana_ipc::MAX_FRAME_BYTES);
    let json: serde_json::Value = serde_json::from_slice(body).unwrap();
    assert_eq!(json["op"], "library");
    assert_eq!(json["payload"]["demo"], true);
    assert_eq!(json["payload"]["songs"][0]["durationMs"], 222_000);
    assert_eq!(json["payload"]["albums"][0]["artistId"], "ar.north-hall");
    assert_eq!(json["payload"]["albums"][0]["songIds"][0], "c001");
    assert!(json["payload"].get("seed").is_none());

    let has_artist = |id: &str| library.artists.iter().any(|artist| artist.id == id);
    let find_song = |id: &str| library.songs.iter().find(|song| song.id == id);
    let check_colour = |value: &str| {
        assert_eq!(value.len(), 7, "{value}");
        assert!(value.starts_with('#'), "{value}");
        assert!(
            value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit),
            "{value}"
        );
    };
    let check_cover = |cover: &[String]| {
        let count = match cover[0].as_str() {
            "bands" => 5,
            "sunset" | "arch" | "orb" | "slope" => 4,
            kind => panic!("unsupported cover kind: {kind}"),
        };
        assert_eq!(cover.len(), count);
        for colour in &cover[1..] {
            check_colour(colour);
        }
    };
    for artist in &library.artists {
        for colour in &artist.avatar {
            check_colour(colour);
        }
        if let Some(banner) = &artist.banner {
            for colour in [&banner.sky, &banner.sun, &banner.hill] {
                check_colour(colour);
            }
        }
    }
    for (artist, related) in &library.related {
        assert!(has_artist(artist));
        assert!(related.iter().all(|id| has_artist(id) && id != artist));
    }
    for album in &library.albums {
        assert!(album.collection);
        assert!(has_artist(&album.artist_id));
        check_cover(&album.cover);
        for id in &album.song_ids {
            let song = find_song(id).unwrap();
            assert_eq!(song.album_id, album.id);
            assert_eq!(song.artist_id, album.artist_id);
        }
    }
    for song in &library.songs {
        assert!(has_artist(&song.artist_id));
        assert!(
            library
                .albums
                .iter()
                .any(|album| { album.id == song.album_id && album.song_ids.contains(&song.id) })
        );
    }
    for playlist in &library.playlists {
        check_cover(&playlist.cover);
        assert!(playlist.song_ids.iter().all(|id| find_song(id).is_some()));
    }
}

#[test]
fn demo_starts_an_album_in_library_order() {
    let mut router = Router::new(HostMode::Demo);
    let reply = router.handle(
        Sender::Ui,
        &wire(
            "ui",
            46,
            "startCollection",
            r#"{"source":{"kind":"album","id":"al.shoreline","title":"Shoreline"},"startAt":0}"#,
        ),
    );
    let snapshot = reply.iter().rev().find_map(|message| match message {
        Outbound::Snapshot(QueueSnapshot::Open {
            current: Some(current),
            lane,
            ..
        }) => Some((current, lane)),
        _ => None,
    });
    let (current, lane) = snapshot.expect("album should be playing");
    assert_eq!(current.entry.track.title.as_str(), "Low Tide");
    assert_eq!(lane.len(), 6);
    assert_eq!(lane[0].entry.track.title.as_str(), "Salt Lines");
}

#[test]
fn demo_search_includes_library_tracks_and_deduplicates_catalog_hits() {
    let mut router = Router::new(HostMode::Demo);
    for (query, expected) in [
        ("bReAkWaTeR", vec!["d102", "d111"]),
        ("harbor", vec!["c003", "c007"]),
    ] {
        let reply = router.handle(
            Sender::Ui,
            &wire(
                "ui",
                47,
                "search",
                &serde_json::json!({"query": query}).to_string(),
            ),
        );
        let [
            Outbound::SearchResults {
                query_id: 47,
                tracks,
            },
        ] = reply.as_slice()
        else {
            panic!("expected search results, got {reply:?}");
        };
        let mut ids: Vec<_> = tracks
            .iter()
            .map(|track| match &track.identity {
                banana_core::ids::TrackIdentity::Catalog(id) => id.as_str(),
                identity @ (banana_core::ids::TrackIdentity::LibraryUpload(_)
                | banana_core::ids::TrackIdentity::Local(_)
                | banana_core::ids::TrackIdentity::SoundCloud(_)
                | banana_core::ids::TrackIdentity::Addon(_)) => {
                    panic!("unexpected identity: {identity:?}")
                }
            })
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, expected);
    }
}

/// Apple's look for Spotify and SoundCloud artist pages reaches the desktop only after the listener's yes, and only when the
/// desktop can ask. Everything else is answered with nothing at once.
#[test]
fn an_artist_look_is_asked_for_only_after_the_listener_s_yes() {
    use banana_host::ArtistLookRequest;
    let look = |id: u32| {
        wire(
            "ui",
            id,
            "artistLook",
            r#"{"source":"spotify","artist":"spotify:artist:00FQb4jTyendYWaN8pK0wa","name":"Made Up","songs":[{"title":"Song"}]}"#,
        )
    };
    let nothing = |reply: Vec<Outbound>, id: u32| matches!(reply.as_slice(), [Outbound::ArtistLook { request, banner: None, logo: None, motion: false }] if *request == id);
    let set = |router: &mut Router, id, on: bool| {
        let frame = wire(
            "ui",
            id,
            "setSetting",
            &format!(r#"{{"key":"appleArtistLook","value":{on}}}"#),
        );
        settings_of(&router.handle(Sender::Ui, &frame))
    };
    let mut router = Router::new(HostMode::Live);
    assert!(nothing(router.handle(Sender::Ui, &look(1)), 1));
    // A desktop that can ask still waits for the yes.
    router.enable_artist_look();
    assert!(nothing(router.handle(Sender::Ui, &look(2)), 2));
    assert_eq!(set(&mut router, 3, true)["appleArtistLook"], true);
    assert!(router.handle(Sender::Ui, &look(4)).is_empty());
    let motion = wire("ui", 5, "artistLookMotion", r#"{"request":4,"wide":true}"#);
    assert!(router.handle(Sender::Ui, &motion).is_empty());
    let leave = wire("ui", 6, "artistLookMotion", "{}");
    assert!(router.handle(Sender::Ui, &leave).is_empty());
    let requests = router.take_artist_look_requests();
    assert!(matches!(
        requests.as_slice(),
        [
            ArtistLookRequest::Look { request: 4, ask },
            ArtistLookRequest::Motion { request: 5, look: 4, wide: true, still_only: false },
            ArtistLookRequest::CancelMotion,
        ] if ask.name == "Made Up"
    ));
    // No: what was kept goes, and nothing more is asked.
    assert_eq!(set(&mut router, 7, false)["appleArtistLook"], false);
    assert_eq!(
        router.take_artist_look_requests(),
        [ArtistLookRequest::Forget]
    );
    assert!(nothing(router.handle(Sender::Ui, &look(8)), 8));
    let motion = wire("ui", 9, "artistLookMotion", r#"{"request":4}"#);
    assert!(matches!(
        router.handle(Sender::Ui, &motion).as_slice(),
        [Outbound::ArtistLookMotion {
            request: 9,
            still: None,
            video: None
        }]
    ));
}

/// The page cannot fill the desktop's queue: past a few waiting looks, the next is answered with nothing.
#[test]
fn waiting_artist_looks_are_bounded() {
    let mut router = Router::new(HostMode::Live);
    router.enable_artist_look();
    let yes = wire(
        "ui",
        1,
        "setSetting",
        r#"{"key":"appleArtistLook","value":true}"#,
    );
    router.handle(Sender::Ui, &yes);
    let answered = (2..40)
        .filter(|id| {
            let frame = wire(
                "ui",
                *id,
                "artistLook",
                r#"{"source":"soundcloud","artist":"https://soundcloud.com/made-up","name":"Made Up"}"#,
            );
            !router.handle(Sender::Ui, &frame).is_empty()
        })
        .count();
    assert_eq!(router.take_artist_look_requests().len() + answered, 38);
    assert!(answered >= 30);
}

fn settings_of(reply: &[Outbound]) -> serde_json::Value {
    let [message @ Outbound::Settings(_)] = reply else {
        panic!("expected one settings message, got {reply:?}");
    };
    let frame = banana_ipc::encode(message).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&frame[4..]).unwrap();
    assert_eq!(json["op"], "settings");
    json["payload"].clone()
}

#[test]
fn request_settings_answers_the_authoritative_snapshot_in_every_mode() {
    let request = wire("ui", 50, "requestSettings", "{}");
    for mode in [HostMode::Demo, HostMode::HeadlessTest, HostMode::Live] {
        let mut router = Router::new(mode);
        let settings = settings_of(&router.handle(Sender::Ui, &request));
        assert_eq!(
            settings,
            serde_json::json!({
                "mode": "demo",
                "keepInTray": true,
                "mediaKeys": true,
                "resume": true,
                "openAtStartup": false,
                "preferEmbedded": true,
                "watchFolders": false,
                "libraryRev": 0,
                "discord": false,
                "discordCard": {"smallImage": "logo", "time": "bar", "order": "songArtistAlbum",
                                "memberName": "song", "whenPaused": "show", "cover": true,
                                "bananaButton": true, "songButton": true, "openSongIn": "match",
                                "liveLyrics": false},
                "onlineLyrics": true,
                "autoUpdate": false,
                "spotifyLibrary": false,
                "soundcloudHome": false,
                "soundcloudHomeHidden": false,
                "appleArtistLook": null,
                "volume": 70,
                "muted": false,
                "locked": ["openAtStartup", "discord", "autoUpdate"],
                "folders": [],
                "scan": {"state": "idle", "songs": 0,
                         "skipped": {"unsupported": 0, "unreadable": 0, "overCap": 0}},
                "sound": {
                    "available": false, "fades": false, "lock": null, "eqOn": false, "preset": "flat",
                    "steps": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                    "custom": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                    "appleEq": "ask",
                    "normalization": "off",
                    "crossfade": false,
                    "crossfadeSecs": 6,
                    "loudness": {"source": "idle", "albumFallback": false},
                    "bands": [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
                }
            }),
            "{mode:?}"
        );
        // Asking changes nothing and saves nothing.
        assert!(router.take_prefs_to_save().is_none());
    }
}

#[test]
fn set_setting_updates_replies_with_the_new_snapshot_and_marks_one_save() {
    let mut router = Router::new(HostMode::Demo);
    let off = |key: &str| {
        wire(
            "ui",
            51,
            "setSetting",
            &format!(r#"{{"key":"{key}","value":false}}"#),
        )
    };

    let settings = settings_of(&router.handle(Sender::Ui, &off("keepInTray")));
    assert_eq!(settings["keepInTray"], false);
    assert_eq!(settings["mediaKeys"], true);
    let saved = router.take_prefs_to_save().expect("a change is saved");
    assert!(!saved.close_to_tray && saved.media_keys);
    assert!(router.take_prefs_to_save().is_none(), "one save per change");

    let settings = settings_of(&router.handle(Sender::Ui, &off("mediaKeys")));
    assert_eq!(
        (
            settings["keepInTray"].clone(),
            settings["mediaKeys"].clone()
        ),
        (false.into(), false.into())
    );
    let saved = router.take_prefs_to_save().expect("second change is saved");
    assert!(!saved.close_to_tray && !saved.media_keys);

    // Setting the same value again answers but does not ask for another save.
    let settings = settings_of(&router.handle(Sender::Ui, &off("mediaKeys")));
    assert_eq!(settings["mediaKeys"], false);
    assert!(router.take_prefs_to_save().is_none());

    // The router also stays out of the queue: a setting never emits a snapshot.
    let on = wire(
        "ui",
        52,
        "setSetting",
        r#"{"key":"keepInTray","value":true}"#,
    );
    let reply = router.handle(Sender::Ui, &on);
    assert!(matches!(reply.as_slice(), [Outbound::Settings(_)]));
    assert!(router.preferences().close_to_tray);
}

#[test]
fn set_setting_works_in_every_mode_and_rejects_locked_keys_and_other_senders() {
    for mode in [HostMode::Demo, HostMode::HeadlessTest, HostMode::Live] {
        let mut router = Router::new(mode);
        let ok = wire(
            "ui",
            53,
            "setSetting",
            r#"{"key":"mediaKeys","value":false}"#,
        );
        assert_eq!(
            settings_of(&router.handle(Sender::Ui, &ok))["mediaKeys"],
            false
        );
        assert!(router.take_prefs_to_save().is_some());

        for key in ["syncPlaylists", "volume"] {
            let bad = wire(
                "ui",
                54,
                "setSetting",
                &format!(r#"{{"key":"{key}","value":true}}"#),
            );
            assert_eq!(
                error_code(&router.handle(Sender::Ui, &bad)),
                Some(IpcError::Schema),
                "{key}"
            );
        }
        for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
            for op in ["setSetting", "requestSettings"] {
                let frame = wire(name, 55, op, r#"{"key":"keepInTray","value":false}"#);
                assert_eq!(
                    error_code(&router.handle(sender, &frame)),
                    Some(IpcError::NotAllowed),
                    "{name} {op}"
                );
            }
        }
        // None of the rejected frames changed or dirtied anything.
        assert!(router.take_prefs_to_save().is_none());
        assert!(router.preferences().close_to_tray);
    }
}

/// A stand-in for the system's sign-in entry. It lives in memory, so no test here can register Banana on the PC running it.
#[derive(Default)]
struct FakeStartup {
    on: bool,
    unreadable: bool,
    refuse: bool,
    writes: Vec<bool>,
}

struct FakeControl(std::sync::Arc<std::sync::Mutex<FakeStartup>>);

impl banana_host::StartupRegistration for FakeControl {
    fn registered(&self) -> Option<bool> {
        let state = self.0.lock().unwrap();
        (!state.unreadable).then_some(state.on)
    }

    fn set(&mut self, on: bool) -> std::io::Result<()> {
        let mut state = self.0.lock().unwrap();
        if state.refuse {
            return Err(std::io::Error::other("refused"));
        }
        state.writes.push(on);
        state.on = on;
        Ok(())
    }
}

fn startup_router() -> (Router, std::sync::Arc<std::sync::Mutex<FakeStartup>>) {
    let state = std::sync::Arc::new(std::sync::Mutex::new(FakeStartup::default()));
    let mut router = Router::new(HostMode::Demo);
    router.set_startup_registration(Box::new(FakeControl(state.clone())));
    (router, state)
}

fn set_startup(router: &mut Router, on: bool) -> Vec<Outbound> {
    let frame = wire(
        "ui",
        60,
        "setSetting",
        &format!(r#"{{"key":"openAtStartup","value":{on}}}"#),
    );
    router.handle(Sender::Ui, &frame)
}

#[test]
fn open_at_startup_stays_locked_and_writes_nothing_without_a_shell_control() {
    let mut router = Router::new(HostMode::Demo);
    let settings = settings_of(&set_startup(&mut router, true));
    assert_eq!(settings["openAtStartup"], false);
    assert_eq!(
        settings["locked"],
        serde_json::json!(["openAtStartup", "discord", "autoUpdate"])
    );
    assert!(router.take_prefs_to_save().is_none());
}

#[test]
fn open_at_startup_follows_the_system_and_only_the_switch_writes_it() {
    let (mut router, state) = startup_router();
    let ask = wire("ui", 61, "requestSettings", "{}");
    let settings = settings_of(&router.handle(Sender::Ui, &ask));
    assert_eq!(settings["openAtStartup"], false);
    assert_eq!(
        settings["locked"],
        serde_json::json!(["discord", "autoUpdate"]),
        "a control that can say makes the switch live"
    );
    assert!(
        state.lock().unwrap().writes.is_empty(),
        "reading never writes"
    );

    let settings = settings_of(&set_startup(&mut router, true));
    assert_eq!(settings["openAtStartup"], true);
    assert_eq!(state.lock().unwrap().writes, [true]);
    let settings = settings_of(&set_startup(&mut router, false));
    assert_eq!(settings["openAtStartup"], false);
    assert_eq!(state.lock().unwrap().writes, [true, false]);
    assert!(
        router.take_prefs_to_save().is_none(),
        "the system holds it, not the preferences file"
    );

    // Someone changes the entry outside Banana: the next answer shows what Windows will really do.
    state.lock().unwrap().on = true;
    assert_eq!(
        settings_of(&router.handle(Sender::Ui, &ask))["openAtStartup"],
        true
    );
}

#[test]
fn open_at_startup_is_locked_when_the_system_cannot_say_and_a_refusal_reports_the_real_state() {
    let (mut router, state) = startup_router();
    state.lock().unwrap().unreadable = true;
    let settings = settings_of(&set_startup(&mut router, true));
    assert_eq!(settings["openAtStartup"], false);
    assert_eq!(
        settings["locked"],
        serde_json::json!(["openAtStartup", "discord", "autoUpdate"])
    );
    assert!(
        state.lock().unwrap().writes.is_empty(),
        "nothing is written where the state cannot be read"
    );

    state.lock().unwrap().unreadable = false;
    state.lock().unwrap().refuse = true;
    let reply = set_startup(&mut router, true);
    assert!(
        matches!(reply.as_slice(), [Outbound::Settings(s), Outbound::SettingsSaveFailed] if !s.open_at_startup),
        "{reply:?}"
    );
    assert!(state.lock().unwrap().writes.is_empty());
}

#[test]
fn only_the_page_can_change_open_at_startup() {
    let (mut router, state) = startup_router();
    for (name, sender) in [("player", Sender::Player), ("shell", Sender::Shell)] {
        let frame = wire(
            name,
            62,
            "setSetting",
            r#"{"key":"openAtStartup","value":true}"#,
        );
        assert_eq!(
            error_code(&router.handle(sender, &frame)),
            Some(IpcError::NotAllowed),
            "{name}"
        );
    }
    assert!(state.lock().unwrap().writes.is_empty());
}

#[test]
fn headless_volume_forwards_without_changing_preferences() {
    let mut router = Router::new(HostMode::HeadlessTest);
    let frame = wire("ui", 57, "setVolume", r#"{"percent":42,"muted":true}"#);
    let reply = router.handle(Sender::Ui, &frame);
    assert!(reply.iter().any(|message| matches!(
        message,
        Outbound::Player(PlayerCommand::SetVolume {
            percent: 42,
            muted: true
        })
    )));
    assert!(router.take_prefs_to_save().is_none());
    assert_eq!(
        (router.preferences().volume, router.preferences().muted),
        (70, false)
    );
}

#[test]
fn loaded_preferences_show_in_the_snapshot_without_being_saved_back() {
    let mut router = Router::new(HostMode::Demo);
    router.set_preferences(banana_store::Preferences {
        close_to_tray: false,
        media_keys: false,
        ..banana_store::Preferences::default()
    });
    assert!(router.take_prefs_to_save().is_none());
    let settings =
        settings_of(&router.handle(Sender::Ui, &wire("ui", 56, "requestSettings", "{}")));
    assert_eq!(
        (
            settings["keepInTray"].clone(),
            settings["mediaKeys"].clone()
        ),
        (false.into(), false.into())
    );
}

#[test]
fn output_selection_is_validated_saved_and_restored_to_the_native_engine() {
    use banana_playback::{EngineError, EngineKind, NativeOutput, OutputDevice, PlaybackEngine};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct OutputEngine(Arc<Mutex<Option<String>>>);
    impl PlaybackEngine for OutputEngine {
        fn kind(&self) -> EngineKind {
            EngineKind::Native
        }
        fn apply(&mut self, _: &PlayerCommand) -> Result<(), EngineError> {
            Ok(())
        }
        fn drain_reports(&mut self) -> Vec<banana_core::player::PlayerReport> {
            Vec::new()
        }
        fn native_output(&self) -> Option<NativeOutput> {
            Some(NativeOutput {
                devices: vec![OutputDevice {
                    id: "headphones".into(),
                    name: "Headphones".into(),
                    system_default: true,
                }],
                path: None,
                switch_failed: false,
            })
        }
        fn select_output_device(&mut self, device: Option<String>) {
            *self.0.lock().unwrap() = device;
        }
    }

    let engine = OutputEngine::default();
    let selected = engine.0.clone();
    let mut router = Router::with_engines(Box::new(engine));
    let reply = router.relay(Inbound::SelectOutputDevice(Some("headphones".into())));
    assert_eq!(settings_of(&reply)["audioOutput"]["selected"], "headphones");
    let saved = router.take_prefs_to_save().unwrap();
    assert_eq!(saved.output_device.as_deref(), Some("headphones"));
    router.relay(Inbound::SelectOutputDevice(Some("missing".into())));
    assert!(router.take_prefs_to_save().is_none());
    assert_eq!(selected.lock().unwrap().as_deref(), Some("headphones"));

    let engine = OutputEngine::default();
    let restored = engine.0.clone();
    let mut restarted = Router::with_engines(Box::new(engine));
    restarted.set_preferences(saved);
    assert_eq!(restored.lock().unwrap().as_deref(), Some("headphones"));
    restarted.relay(Inbound::SelectOutputDevice(None));
    assert_eq!(*restored.lock().unwrap(), None);
    assert_eq!(restarted.take_prefs_to_save().unwrap().output_device, None);
}

#[test]
fn output_quality_choices_are_saved_shown_and_handed_to_the_native_engine_only() {
    use banana_core::sound::{BitDepthChoice, OutputQuality, ResamplerQuality, SampleRateChoice};
    use banana_ipc::settings::OutputQualityChange;
    use banana_playback::{EngineError, EngineKind, NativeOutput, PlaybackEngine};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct QualityEngine(Arc<Mutex<Vec<OutputQuality>>>);
    impl PlaybackEngine for QualityEngine {
        fn kind(&self) -> EngineKind {
            EngineKind::Native
        }
        fn apply(&mut self, _: &PlayerCommand) -> Result<(), EngineError> {
            Ok(())
        }
        fn drain_reports(&mut self) -> Vec<banana_core::player::PlayerReport> {
            Vec::new()
        }
        fn native_output(&self) -> Option<NativeOutput> {
            Some(NativeOutput::default())
        }
        fn set_output_quality(&mut self, quality: OutputQuality) {
            self.0.lock().unwrap().push(quality);
        }
    }

    let engine = QualityEngine::default();
    let seen = engine.0.clone();
    let mut router = Router::with_engines(Box::new(engine));
    let reply = router.relay(Inbound::SetOutputQuality(OutputQualityChange::Exclusive(
        true,
    )));
    assert_eq!(
        settings_of(&reply)["audioOutput"]["quality"],
        serde_json::json!({"exclusive": true, "sampleRate": "source", "bitDepth": "source", "resampler": "balanced"})
    );
    router.relay(Inbound::SetOutputQuality(OutputQualityChange::SampleRate(
        SampleRateChoice::Hz96000,
    )));
    router.relay(Inbound::SetOutputQuality(OutputQualityChange::BitDepth(
        BitDepthChoice::Bits24,
    )));
    let reply = router.relay(Inbound::SetOutputQuality(OutputQualityChange::Resampler(
        ResamplerQuality::Best,
    )));
    let expected = OutputQuality {
        exclusive: true,
        sample_rate: SampleRateChoice::Hz96000,
        bit_depth: BitDepthChoice::Bits24,
        resampler: ResamplerQuality::Best,
    };
    assert_eq!(
        settings_of(&reply)["audioOutput"]["quality"],
        serde_json::to_value(expected).unwrap()
    );
    assert_eq!(seen.lock().unwrap().last(), Some(&expected));
    assert_eq!(
        seen.lock().unwrap().len(),
        4,
        "each change reaches the engine once"
    );
    let saved = router.take_prefs_to_save().unwrap();
    assert_eq!(saved.output_quality, expected);
    // The same choice again changes nothing and saves nothing.
    router.relay(Inbound::SetOutputQuality(OutputQualityChange::Exclusive(
        true,
    )));
    assert!(router.take_prefs_to_save().is_none());
    assert_eq!(seen.lock().unwrap().len(), 4);

    // A restart hands the saved choices to the new engine before anything plays.
    let engine = QualityEngine::default();
    let restored = engine.0.clone();
    let mut restarted = Router::with_engines(Box::new(engine));
    restarted.set_preferences(saved);
    assert_eq!(restored.lock().unwrap().last(), Some(&expected));

    // Without Banana's own output (the demo, or no engine) the choices cannot be made.
    let mut plain = Router::new(HostMode::Demo);
    let reply = plain.relay(Inbound::SetOutputQuality(OutputQualityChange::Exclusive(
        true,
    )));
    assert_eq!(error_code(&reply), Some(IpcError::NotAllowed));
    assert!(plain.take_prefs_to_save().is_none());
}

#[test]
fn the_discord_card_is_saved_once_per_change_and_only_in_a_build_with_discord() {
    let change = |value: &str| {
        let payload = format!(r#"{{"key":"discordCard","value":{value}}}"#);
        wire("ui", 60, "setSetting", &payload)
    };
    let mut router = Router::new(HostMode::Demo);
    let hide = change(r#"{"whenPaused":"hide"}"#);
    let locked = settings_of(&router.handle(Sender::Ui, &hide));
    assert_eq!(locked["discordCard"]["whenPaused"], "show");
    assert!(router.take_prefs_to_save().is_none());

    router.enable_discord();
    let settings = settings_of(&router.handle(Sender::Ui, &hide));
    assert_eq!(settings["discordCard"]["whenPaused"], "hide");
    assert_eq!(settings["discordCard"]["cover"], true);
    // The switch itself is a choice of its own.
    assert_eq!(settings["discord"], false);
    let saved = router.take_prefs_to_save().expect("saved");
    router.handle(Sender::Ui, &hide);
    assert!(router.take_prefs_to_save().is_none());

    let mut restarted = Router::new(HostMode::Demo);
    restarted.enable_discord();
    restarted.set_preferences(saved.clone());
    assert_eq!(
        restarted.settings_snapshot().discord_card,
        saved.discord_card
    );
}

#[test]
fn add_on_requests_are_refused_without_a_supervisor_and_queued_in_order_with_one() {
    use banana_host::AddonRequest;
    let search = wire(
        "ui",
        70,
        "providerSearch",
        r#"{"source":"soundcloud","query":"night drive"}"#,
    );
    let switch = wire(
        "ui",
        71,
        "setAddonEnabled",
        r#"{"id":"soundcloud-web","enabled":true}"#,
    );
    let settings = wire("ui", 72, "requestSettings", "{}");

    // No supervisor: both ops are refused and Settings asks for nothing, so a Banana without add-ons is unchanged.
    let mut plain = Router::new(HostMode::Demo);
    for frame in [&search, &switch] {
        assert_eq!(
            error_code(&plain.handle(Sender::Ui, frame)),
            Some(IpcError::NotAllowed)
        );
    }
    assert!(!plain.handle(Sender::Ui, &settings).is_empty());
    assert!(plain.take_addon_requests().is_empty());

    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    assert!(router.handle(Sender::Ui, &search).is_empty());
    assert!(router.handle(Sender::Ui, &switch).is_empty());
    let reply = router.handle(Sender::Ui, &settings);
    assert!(reply.iter().any(|m| matches!(m, Outbound::Settings(_))));
    assert_eq!(
        router.take_addon_requests(),
        vec![
            AddonRequest::Search {
                query_id: 70,
                source: "soundcloud".into(),
                query: "night drive".into(),
            },
            AddonRequest::SetEnabled {
                id: "soundcloud-web".into(),
                enabled: true,
            },
            AddonRequest::Refresh,
        ]
    );
    assert!(router.take_addon_requests().is_empty());

    let catalog = wire(
        "ui",
        90,
        "providerSearchCatalog",
        r#"{"source":"soundcloud","query":"inoqx"}"#,
    );
    assert_eq!(
        error_code(&plain.handle(Sender::Ui, &catalog)),
        Some(IpcError::NotAllowed)
    );
    assert!(router.handle(Sender::Ui, &catalog).is_empty());
    assert_eq!(
        router.take_addon_requests(),
        vec![AddonRequest::SearchCatalog {
            query_id: 90,
            source: "soundcloud".into(),
            query: "inoqx".into(),
        }]
    );

    let install = wire("ui", 73, "installAddon", r#"{"id":"soundcloud-web"}"#);
    let uninstall = wire("ui", 74, "uninstallAddon", r#"{"id":"my-addon"}"#);
    for frame in [&install, &uninstall] {
        assert_eq!(
            error_code(&plain.handle(Sender::Ui, frame)),
            Some(IpcError::NotAllowed)
        );
        assert!(router.handle(Sender::Ui, frame).is_empty());
    }
    assert!(plain.take_addon_requests().is_empty());
    assert_eq!(
        router.take_addon_requests(),
        vec![
            AddonRequest::Install {
                id: "soundcloud-web".into()
            },
            AddonRequest::Uninstall {
                id: "my-addon".into()
            },
        ]
    );

    let sign_in = wire(
        "ui",
        75,
        "addonAccount",
        r#"{"id":"spotify-librespot","action":"signIn"}"#,
    );
    let sign_out = wire(
        "ui",
        76,
        "addonAccount",
        r#"{"id":"spotify-librespot","action":"signOut"}"#,
    );
    let open = wire("ui", 77, "openAddonSignIn", r#"{"id":"spotify-librespot"}"#);
    let check = wire("ui", 78, "checkAddonUpdates", "{}");
    for frame in [&sign_in, &sign_out, &open, &check] {
        assert_eq!(
            error_code(&plain.handle(Sender::Ui, frame)),
            Some(IpcError::NotAllowed)
        );
        let reply = router.handle(Sender::Ui, frame);
        // Connecting and disconnecting Spotify also switch whether Banana may show its library, and say so.
        if frame == &sign_in || frame == &sign_out {
            assert_eq!(settings_of(&reply)["spotifyLibrary"], frame == &sign_in);
        } else {
            assert!(reply.is_empty());
        }
    }
    assert!(plain.take_addon_requests().is_empty());
    assert_eq!(
        router.take_addon_requests(),
        vec![
            AddonRequest::Account {
                id: "spotify-librespot".into(),
                sign_in: true
            },
            AddonRequest::Account {
                id: "spotify-librespot".into(),
                sign_in: false
            },
            AddonRequest::OpenSignIn {
                id: "spotify-librespot".into(),
                auto: false
            },
            AddonRequest::CheckUpdates,
        ]
    );
}

/// Until an add-on can play them, a page cannot queue an add-on's track: not even in the modes that accept other page
/// identities.
#[test]
fn page_commands_cannot_play_an_add_on_identity() {
    use banana_core::ids::{AddonTrackRef, TrackIdentity};
    use banana_core::track::TrackMeta;

    let track = TrackMeta {
        identity: TrackIdentity::Addon(AddonTrackRef::new("spotify", "spotify:track:abc").unwrap()),
        library_id: None,
        title: "Song".to_owned().into(),
        artist: "Artist".to_owned().into(),
        album: None,
        duration_ms: None,
    };
    for mode in [HostMode::Demo, HostMode::HeadlessTest, HostMode::Local] {
        let mut router = Router::new(mode);
        for command in [
            Command::PlayNow {
                track: track.clone(),
                origin: Origin::Pick,
            },
            Command::PlayNext {
                track: track.clone(),
            },
            Command::AddToEnd {
                track: track.clone(),
            },
        ] {
            let out = router.relay(Inbound::Command(command));
            assert!(
                matches!(
                    out.as_slice(),
                    [banana_ipc::Outbound::Error {
                        code: IpcError::NotAllowed
                    }]
                ),
                "{mode:?}: {out:?}"
            );
        }
    }
}

/// Listen together reads where the song is from the router's playhead. An add-on gives none of its own, so its reports are
/// dated: without that a host never told its guest where a Spotify song was, and the guest never started it.
#[test]
fn an_add_on_song_is_heard_where_its_last_report_put_it() {
    use banana_core::{
        ids::{AddonTrackRef, TrackIdentity},
        player::PlayerReport,
        track::TrackMeta,
    };
    let found = TrackMeta {
        identity: TrackIdentity::Addon(AddonTrackRef::new("spotify", "spotify:track:abc").unwrap()),
        library_id: None,
        title: "Night Drive".to_owned().into(),
        artist: "Band".to_owned().into(),
        album: None,
        duration_ms: Some(200_000),
    };
    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    router.allow_addon_track(&found);
    router.relay(Inbound::Command(Command::PlayNow {
        track: found,
        origin: banana_core::queue::Origin::Pick,
    }));
    let commands = router.take_addon_commands();
    let Some(PlayerCommand::LoadWindow(window)) = commands
        .iter()
        .find(|command| matches!(command, PlayerCommand::LoadWindow(_)))
    else {
        panic!("expected an add-on load, got {commands:?}");
    };
    let entry = window.current.as_ref().unwrap().entry;
    router.report_addon(PlayerReport::Accepted {
        rev: window.rev,
        entry,
    });
    // Accepted but not started (a slow start): no place yet, so a guest waits instead of taking it for paused.
    assert_eq!(router.playhead(), None, "no place before it starts");

    let before = std::time::Instant::now();
    router.report_addon(PlayerReport::Started { entry });
    router.report_addon(PlayerReport::Position {
        entry,
        position_ms: 3000,
    });
    let head = router.playhead().expect("the add-on's song has a playhead");
    assert_eq!(
        (head.entry, head.position_ms, head.playing),
        (entry, 3000, true)
    );
    assert!(head.at >= before, "dated when the report came");
    router.report_addon(PlayerReport::Position {
        entry,
        position_ms: 4000,
    });
    assert_eq!(router.playhead().unwrap().position_ms, 4000);

    // A pause stops it where it was; going on dates it again once the add-on plays, so the time paused is not counted.
    router.relay(Inbound::Command(Command::TogglePlay));
    let paused = router.playhead().unwrap();
    assert_eq!((paused.position_ms, paused.playing), (4000, false));
    std::thread::sleep(std::time::Duration::from_millis(20));
    router.relay(Inbound::Command(Command::TogglePlay));
    assert_eq!(router.playhead(), None, "no place until it plays again");
    router.report_addon(PlayerReport::Started { entry });
    let going = router.playhead().unwrap();
    assert_eq!(going.position_ms, 4000);
    assert!(going.playing);
    assert!(going.at > paused.at);

    // Previous past the first seconds starts the song again: its place is 0 at once, not where the last report put it.
    router.report_addon(PlayerReport::Position {
        entry,
        position_ms: 9000,
    });
    router.relay(Inbound::Command(Command::Previous));
    assert_eq!(router.playhead().map(|head| head.position_ms), Some(0));
}

#[test]
fn a_kept_song_is_looked_up_by_its_add_on_and_plays_once_the_answer_named_it() {
    use banana_core::{
        ids::{AddonTrackRef, TrackIdentity},
        track::TrackMeta,
    };
    use banana_host::AddonRequest;
    const SONG: &str = "spotify:track:4cOdK2wGLETKBW3PvgPWqT";
    let kept = TrackMeta {
        identity: TrackIdentity::Addon(AddonTrackRef::new("spotify", SONG).unwrap()),
        library_id: None,
        title: "Long Road".to_owned().into(),
        artist: "Band".to_owned().into(),
        album: None,
        duration_ms: Some(200_000),
    };
    let play = |track: &TrackMeta| {
        Inbound::Command(Command::PlayNow {
            track: track.clone(),
            origin: banana_core::queue::Origin::Pick,
        })
    };
    let lookup = wire(
        "ui",
        41,
        "providerLookup",
        &format!(r#"{{"source":"spotify","ref":"{SONG}"}}"#),
    );

    // Without add-ons there is nothing to ask.
    let mut plain = Router::new(HostMode::Demo);
    assert_eq!(
        error_code(&plain.handle(Sender::Ui, &lookup)),
        Some(IpcError::NotAllowed)
    );

    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    let _ = router.take_addon_commands();
    // Kept from an earlier run, the song is no add-on's answer yet: the host refuses it.
    assert!(matches!(
        router.relay(play(&kept))[..],
        [Outbound::Error {
            code: IpcError::NotAllowed,
            ..
        }]
    ));
    assert!(router.handle(Sender::Ui, &lookup).is_empty());
    assert_eq!(
        router.take_addon_requests(),
        vec![AddonRequest::Lookup {
            query_id: 41,
            source: "spotify".into(),
            target: SONG.into(),
        }]
    );
    // An answer without a song allows nothing; the add-on's song plays as the add-on gave it.
    router.allow_addon_tracks(&[Outbound::ProviderLookup {
        source: "spotify".into(),
        query_id: 41,
        track: None,
        problem: Some(banana_ipc::BrowseProblem::NotFound),
    }]);
    assert!(matches!(
        router.relay(play(&kept))[..],
        [Outbound::Error {
            code: IpcError::NotAllowed,
            ..
        }]
    ));
    let found = TrackMeta {
        title: "Long Road (Remastered)".to_owned().into(),
        ..kept.clone()
    };
    router.allow_addon_tracks(&[Outbound::ProviderLookup {
        source: "spotify".into(),
        query_id: 41,
        track: Some(found.clone()),
        problem: None,
    }]);
    router.relay(play(&kept));
    match router.snapshot() {
        QueueSnapshot::Open {
            current: Some(current),
            ..
        } => assert_eq!(
            current.entry.track, found,
            "the add-on's copy, not the page's"
        ),
        other => panic!("expected a current entry, got {other:?}"),
    }

    // A reference that is no reference is refused before it reaches the host.
    let bad = wire(
        "ui",
        42,
        "providerLookup",
        r#"{"source":"spotify","ref":"<no>"}"#,
    );
    assert_eq!(
        error_code(&router.handle(Sender::Ui, &bad)),
        Some(IpcError::Bounds)
    );
    assert!(router.take_addon_requests().is_empty());
}

/// A list of saved SoundCloud songs is looked up one by one when it plays. What an answer named before is given at once.
#[test]
fn a_soundcloud_song_an_answer_named_is_looked_up_without_asking_again() {
    use banana_core::{ids::TrackIdentity, soundcloud::Permalink, track::TrackMeta};
    use banana_host::AddonRequest;
    let link = |n: usize| format!("https://soundcloud.com/uploader/song-{n}");
    let song = |n: usize| TrackMeta {
        identity: TrackIdentity::SoundCloud(Permalink::parse(&link(n)).unwrap()),
        library_id: None,
        title: format!("Song {n}").into(),
        artist: "Uploader".to_owned().into(),
        album: None,
        duration_ms: Some(200_000),
    };
    let ask = |router: &mut Router, id: u32, target: String| {
        router.relay_with_id(
            id,
            Inbound::ProviderLookup {
                source: "soundcloud".into(),
                target,
            },
        )
    };
    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    for play in 0..2 {
        let mut asked = 0;
        for n in 0..40 {
            let id = play * 100 + n as u32;
            let mut out = ask(&mut router, id, link(n));
            for request in router.take_addon_requests() {
                assert!(matches!(request, AddonRequest::Lookup { query_id, .. } if query_id == id));
                asked += 1;
                out.push(Outbound::ProviderLookup {
                    source: "soundcloud".into(),
                    query_id: id,
                    track: Some(song(n)),
                    problem: None,
                });
                router.allow_addon_tracks(&out);
            }
            assert!(matches!(
                &out[..],
                [Outbound::ProviderLookup { query_id, track: Some(track), problem: None, .. }]
                    if *query_id == id && *track == song(n)
            ));
        }
        assert_eq!(asked, if play == 0 { 40 } else { 0 });
    }
    // One that no answer named, and one the page wrote in another way, go to the add-on.
    for target in [link(40), link(0).replace("https://", "https://www.")] {
        assert!(ask(&mut router, 300, target).is_empty());
        assert_eq!(router.take_addon_requests().len(), 1);
    }
}

#[test]
fn an_add_on_track_queues_only_from_a_search_and_plays_through_the_add_on() {
    use banana_core::{
        ids::{AddonTrackRef, TrackIdentity},
        player::{PlayerReport, UnavailableReason},
        track::TrackMeta,
    };
    let found = TrackMeta {
        identity: TrackIdentity::Addon(AddonTrackRef::new("spotify", "spotify:track:abc").unwrap()),
        library_id: None,
        title: "Night Drive".to_owned().into(),
        artist: "Band".to_owned().into(),
        album: None,
        duration_ms: Some(200_000),
    };
    let claimed = TrackMeta {
        title: "Not what the add-on said".to_owned().into(),
        ..found.clone()
    };
    let play = |track: &TrackMeta| {
        Inbound::Command(Command::PlayNow {
            track: track.clone(),
            origin: banana_core::queue::Origin::Pick,
        })
    };

    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    // The supervisor first learns the volume in use.
    assert!(matches!(
        router.take_addon_commands()[..],
        [PlayerCommand::SetVolume { .. }]
    ));
    router.allow_addon_tracks(&[Outbound::ProviderSearchResults {
        source: "spotify".into(),
        query_id: 1,
        tracks: vec![found.clone()],
        credits: Vec::new(),
        dates: Vec::new(),
        failed: false,
        problem: None,
    }]);
    router.relay(play(&claimed));
    let current = |router: &Router| match router.snapshot() {
        QueueSnapshot::Open {
            current: Some(current),
            playing,
            ..
        } => (current, playing),
        other => panic!("expected a current entry, got {other:?}"),
    };
    let (view, playing) = current(&router);
    assert_eq!(view.entry.track, found, "the router's copy, not the page's");
    assert!(!playing, "not playing before the add-on starts");

    let commands = router.take_addon_commands();
    let Some(PlayerCommand::LoadWindow(window)) = commands
        .iter()
        .find(|command| matches!(command, PlayerCommand::LoadWindow(_)))
    else {
        panic!("expected an add-on load, got {commands:?}");
    };
    let entry = window.current.as_ref().unwrap().entry;
    assert!(window.playing);
    router.report_addon(PlayerReport::Accepted {
        rev: window.rev,
        entry,
    });
    router.report_addon(PlayerReport::Started { entry });
    router.report_addon(PlayerReport::Position {
        entry,
        position_ms: 3000,
    });
    assert!(current(&router).1);

    // Transport goes to the add-on, not the engine.
    router.relay(Inbound::Command(Command::TogglePlay));
    assert_eq!(router.take_addon_commands(), [PlayerCommand::Pause]);
    // A report about another entry is stale.
    router.report_addon(PlayerReport::Ended {
        entry: banana_core::ids::EntryId::from_raw(entry.get() + 100),
    });
    assert_eq!(current(&router).0.entry.id, entry);

    router.report_addon(PlayerReport::Failed {
        entry,
        reason: UnavailableReason::AddonUnavailable,
    });
    assert_eq!(router.take_addon_commands(), [PlayerCommand::ResetSession]);
    assert!(matches!(
        current(&router).0.availability,
        banana_core::player::Availability::Unavailable {
            reason: UnavailableReason::AddonUnavailable
        }
    ));
}

#[test]
fn playlist_genre_is_read_from_reloaded_preferences() {
    let key = format!("apple:{}", "a".repeat(64));
    let mut router = Router::new(HostMode::Demo);
    let reply = router.relay(Inbound::SetPlaylistGenre {
        key: key.clone(),
        genre: Some("Indie Rock".into()),
    });
    assert!(
        matches!(&reply[..], [Outbound::PlaylistGenre { genre: Some(genre), .. }] if genre == "Indie Rock")
    );

    let mut disk = banana_store::MemoryPrefsBackend::default();
    banana_store::save_prefs(&mut disk, &router.take_prefs_to_save().unwrap()).unwrap();
    let (prefs, warning) = banana_store::load_prefs(&disk);
    assert_eq!(warning, None);
    let mut restarted = Router::new(HostMode::Demo);
    restarted.set_preferences(prefs);
    let reply = restarted.relay(Inbound::RequestPlaylistGenre(key.clone()));
    assert!(
        matches!(&reply[..], [Outbound::PlaylistGenre { key: saved, genre: Some(genre) }] if saved == &key && genre == "Indie Rock")
    );
    let reply = restarted.relay(Inbound::SetPlaylistGenre { key, genre: None });
    assert!(matches!(
        &reply[..],
        [Outbound::PlaylistGenre { genre: None, .. }]
    ));
}

#[test]
fn lyrics_offset_is_saved_rounded_and_read_from_reloaded_preferences() {
    let key = "local:l.0123456789abcdef0123456789abcdef".to_owned();
    let mut router = Router::new(HostMode::Demo);
    assert!(matches!(
        &router.relay(Inbound::RequestLyricsOffset(key.clone()))[..],
        [Outbound::LyricsOffset { key: saved, ms: 0 }] if saved == &key
    ));
    assert!(
        router.take_prefs_to_save().is_none(),
        "asking changes nothing"
    );
    let reply = router.relay(Inbound::SetLyricsOffset {
        key: key.clone(),
        ms: 1_400,
    });
    assert!(
        matches!(&reply[..], [Outbound::LyricsOffset { key: saved, ms: 1_500 }] if saved == &key)
    );

    let mut disk = banana_store::MemoryPrefsBackend::default();
    banana_store::save_prefs(&mut disk, &router.take_prefs_to_save().unwrap()).unwrap();
    let (prefs, warning) = banana_store::load_prefs(&disk);
    assert_eq!(warning, None);
    let mut restarted = Router::new(HostMode::Demo);
    restarted.set_preferences(prefs);
    assert!(matches!(
        &restarted.relay(Inbound::RequestLyricsOffset(key.clone()))[..],
        [Outbound::LyricsOffset { ms: 1_500, .. }]
    ));
    assert!(matches!(
        &restarted.relay(Inbound::SetLyricsOffset {
            key: key.clone(),
            ms: -60_000
        })[..],
        [Outbound::LyricsOffset { ms: -10_000, .. }]
    ));
    assert!(matches!(
        &restarted.relay(Inbound::SetLyricsOffset {
            key: key.clone(),
            ms: 0
        })[..],
        [Outbound::LyricsOffset { ms: 0, .. }]
    ));
    assert!(
        restarted
            .take_prefs_to_save()
            .unwrap()
            .lyrics_offsets
            .is_empty()
    );
    // A key the store refuses is answered with nothing saved.
    assert!(matches!(
        &restarted.relay(Inbound::SetLyricsOffset {
            key: "has space".into(),
            ms: 500
        })[..],
        [Outbound::LyricsOffset { ms: 0, .. }]
    ));
    assert!(restarted.take_prefs_to_save().is_none());
}

#[test]
fn a_newer_release_is_asked_for_once_and_a_dismissed_one_stays_away() {
    // Outbound has no PartialEq, so both sides are compared as their debug text.
    let shown = |messages: Vec<Outbound>| format!("{messages:?}");
    let found = |version: &str, dismissed| {
        shown(vec![Outbound::UpdateStatus {
            state: UpdateState::Available,
            version: Some(version.into()),
            dismissed,
            percent: None,
            reason: None,
        }])
    };
    let mut router = Router::new(HostMode::Demo);
    // Without a shell that can ask, the switch is locked and nothing is queued.
    assert!(!router.settings_snapshot().auto_update);
    assert!(!router.take_update_check());
    assert!(router.relay(Inbound::CheckForUpdate).is_empty());

    router.enable_update_check();
    assert!(router.settings_snapshot().auto_update);
    assert!(router.take_update_check());
    assert!(!router.take_update_check());
    assert_eq!(
        shown(router.finish_update_check(UpdateOutcome::Newer("9.0.0".into()))),
        found("9.0.0", false)
    );
    router.relay(Inbound::OpenReleasePage);
    assert_eq!(router.take_release_page().as_deref(), Some("9.0.0"));
    assert_eq!(router.take_release_page(), None);
    assert!(router.take_prefs_to_save().is_some());

    // Check now asks again. The same version stays dismissed and a later one does not.
    router.relay(Inbound::CheckForUpdate);
    assert!(router.take_update_check());
    for (version, dismissed) in [("9.0.0", true), ("9.1.0", false)] {
        assert_eq!(
            shown(router.finish_update_check(UpdateOutcome::Newer(version.into()))),
            found(version, dismissed)
        );
    }
}

#[test]
fn a_failed_update_can_be_put_away_and_tried_again() {
    let shown = |messages: Vec<Outbound>| format!("{messages:?}");
    let status = |state, dismissed, reason: Option<&str>| {
        shown(vec![Outbound::UpdateStatus {
            state,
            version: Some("9.0.0".into()),
            dismissed,
            percent: None,
            reason: reason.map(str::to_owned),
        }])
    };
    for page in [false, true] {
        let mut router = Router::new(HostMode::Demo);
        router.enable_update_check();
        assert!(router.take_update_check());
        router.finish_update_check(UpdateOutcome::Newer("9.0.0".into()));
        router.relay(Inbound::InstallUpdate);
        assert_eq!(router.take_install_update().as_deref(), Some("9.0.0"));
        assert_eq!(
            shown(router.update_install_failed("download")),
            status(UpdateState::UpdateFailed, false, Some("download"))
        );
        let put_away = if page {
            router.relay(Inbound::OpenReleasePage)
        } else {
            router.relay(Inbound::DismissUpdate)
        };
        assert_eq!(shown(put_away), status(UpdateState::Available, true, None));
        router.relay(Inbound::InstallUpdate);
        assert_eq!(router.take_install_update().as_deref(), Some("9.0.0"));
    }
}

#[test]
fn the_themes_folder_opens_once_for_each_press_and_answers_nothing() {
    let mut router = Router::new(HostMode::Demo);
    assert!(!router.take_themes_folder());
    assert!(router.relay(Inbound::OpenThemesFolder).is_empty());
    assert!(router.take_themes_folder());
    assert!(!router.take_themes_folder());
}

#[test]
fn a_quiet_update_check_shows_only_an_answer() {
    let mut router = Router::new(HostMode::Demo);
    router.enable_update_check();
    // Not before the check at launch, which it would otherwise double.
    router.queue_quiet_update_check();
    assert!(router.take_update_check());
    assert!(!router.take_update_check());
    router.finish_update_check(UpdateOutcome::Newer("9.0.0".into()));

    router.queue_quiet_update_check();
    assert!(router.take_update_check());
    assert!(router.finish_update_check(UpdateOutcome::Failed).is_empty());
    // The notice is still there to open.
    router.relay(Inbound::OpenReleasePage);
    assert_eq!(router.take_release_page().as_deref(), Some("9.0.0"));

    // Pressed by hand, a failure is told.
    router.relay(Inbound::CheckForUpdate);
    assert!(router.take_update_check());
    assert!(!router.finish_update_check(UpdateOutcome::Failed).is_empty());

    // With the switch off nothing asks by itself.
    let off = r#"{"key":"autoUpdate","value":false}"#;
    router.handle(Sender::Ui, &wire("ui", 1, "setSetting", off));
    router.queue_quiet_update_check();
    assert!(!router.take_update_check());
}

#[test]
fn soloist_requests_are_queued_only_where_the_desktop_runs_add_ons() {
    let frame = wire("ui", 90, "setUseSoloist", r#"{"on":false}"#);
    let mut router = Router::new(HostMode::Demo);
    assert_eq!(
        error_code(&router.handle(Sender::Ui, &frame)),
        Some(IpcError::NotAllowed)
    );
    assert!(router.take_soloist_requests().is_empty());
    router.enable_addons();
    assert!(router.handle(Sender::Ui, &frame).is_empty());
    assert!(matches!(
        router.take_soloist_requests()[..],
        [banana_ipc::SoloistOp::Use(false)]
    ));
    assert!(router.take_addon_requests().is_empty());
}

#[test]
fn soundcloud_home_is_held_back_until_shown_and_an_install_turns_it_on() {
    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    let ask = |id| {
        wire(
            "ui",
            id,
            "providerHome",
            r#"{"source":"soundcloud","shelf":"trending"}"#,
        )
    };
    let reply = router.handle(Sender::Ui, &ask(90));
    let [
        Outbound::ProviderHome {
            failed: true,
            query_id: 90,
            ..
        },
    ] = reply.as_slice()
    else {
        panic!("expected a held-back answer, got {reply:?}");
    };
    assert!(
        router.take_addon_requests().is_empty(),
        "nothing reaches the add-on"
    );
    let installed = router.soundcloud_home_installed(true);
    assert_eq!(settings_of(&installed)["soundcloudHome"], true);
    assert!(router.handle(Sender::Ui, &ask(91)).is_empty());
    assert_eq!(router.take_addon_requests().len(), 1);
    let hide = wire(
        "ui",
        92,
        "setSetting",
        r#"{"key":"soundcloudHomeHidden","value":true}"#,
    );
    router.handle(Sender::Ui, &hide);
    let uninstalled = router.soundcloud_home_installed(false);
    assert_eq!(settings_of(&uninstalled)["soundcloudHome"], false);
    assert_eq!(settings_of(&uninstalled)["soundcloudHomeHidden"], false);
}

#[test]
fn the_spotify_library_is_held_back_until_the_listener_lets_banana_show_it() {
    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    let ask = |id| {
        wire(
            "ui",
            id,
            "providerLibrary",
            r#"{"source":"spotify","list":"likes"}"#,
        )
    };
    let reply = router.handle(Sender::Ui, &ask(80));
    let [
        Outbound::ProviderLibrary {
            failed: true,
            query_id: 80,
            ..
        },
    ] = reply.as_slice()
    else {
        panic!("expected a held-back answer, got {reply:?}");
    };
    assert!(
        router.take_addon_requests().is_empty(),
        "nothing reaches the add-on"
    );
    // SoundCloud's library is not part of this choice.
    let soundcloud = wire(
        "ui",
        81,
        "providerLibrary",
        r#"{"source":"soundcloud","list":"likes"}"#,
    );
    assert!(router.handle(Sender::Ui, &soundcloud).is_empty());
    assert_eq!(router.take_addon_requests().len(), 1);
    let on = wire(
        "ui",
        82,
        "setSetting",
        r#"{"key":"spotifyLibrary","value":true}"#,
    );
    assert_eq!(
        settings_of(&router.handle(Sender::Ui, &on))["spotifyLibrary"],
        true
    );
    assert!(router.handle(Sender::Ui, &ask(83)).is_empty());
    assert_eq!(router.take_addon_requests().len(), 1);
}

#[test]
fn a_spotify_playlist_and_its_songs_are_held_back_with_the_library() {
    let mut router = Router::new(HostMode::Demo);
    router.enable_addons();
    let playlist = r#""source":"spotify","ref":"spotify:playlist:MadeUpPlaylist00000001""#;
    let page = |id| wire("ui", id, "providerCollection", &format!("{{{playlist}}}"));
    let songs = |id| wire("ui", id, "providerArtistTracks", &format!("{{{playlist}}}"));
    let reply = router.handle(Sender::Ui, &page(90));
    assert!(
        matches!(
            reply.as_slice(),
            [Outbound::ProviderCollection {
                failed: true,
                query_id: 90,
                problem: Some(banana_ipc::BrowseProblem::Off),
                ..
            }]
        ),
        "{reply:?}"
    );
    let reply = router.handle(Sender::Ui, &songs(91));
    assert!(
        matches!(
            reply.as_slice(),
            [Outbound::ProviderArtistTracks {
                failed: true,
                query_id: 91,
                ..
            }]
        ),
        "{reply:?}"
    );
    assert!(
        router.take_addon_requests().is_empty(),
        "nothing reaches the add-on"
    );
    // An album is not part of the library.
    let album = wire(
        "ui",
        92,
        "providerCollection",
        r#"{"source":"spotify","ref":"spotify:album:4aawyAB9vmqN3uQ7FjRGTy"}"#,
    );
    assert!(router.handle(Sender::Ui, &album).is_empty());
    assert_eq!(router.take_addon_requests().len(), 1);
    let on = wire(
        "ui",
        93,
        "setSetting",
        r#"{"key":"spotifyLibrary","value":true}"#,
    );
    router.handle(Sender::Ui, &on);
    assert!(router.handle(Sender::Ui, &page(94)).is_empty());
    assert!(router.handle(Sender::Ui, &songs(95)).is_empty());
    assert_eq!(router.take_addon_requests().len(), 2);
    let cover = wire(
        "ui",
        96,
        "providerCollection",
        &format!(r#"{{{playlist},"cover":true}}"#),
    );
    assert!(router.handle(Sender::Ui, &cover).is_empty());
    assert!(matches!(
        router.take_addon_requests().as_slice(),
        [banana_host::AddonRequest::Collection {
            query_id: 96,
            cover_only: true,
            ..
        }]
    ));
}

/// A Spotify playlist that is longer than its page (ui/js/spotifyRun.js): the list starts with the page's songs and the rest
/// comes in later messages. The songs are ones an add-on answer listed, as the router allows only those.
mod spotify_whole_playlist {
    use super::*;
    use banana_core::ids::{AddonTrackRef, SourceId, TrackIdentity};
    use banana_core::track::{PlainText, SourceKind, SourceRef, TrackMeta};

    fn song(n: usize) -> TrackMeta {
        TrackMeta {
            identity: TrackIdentity::Addon(
                AddonTrackRef::new("spotify", &format!("spotify:track:{n:0>22}")).unwrap(),
            ),
            library_id: None,
            title: format!("Song {n}").into(),
            artist: "Made-up Band".to_owned().into(),
            album: None,
            duration_ms: Some(180_000),
        }
    }
    fn songs(from: usize, to: usize) -> Vec<TrackMeta> {
        (from..=to).map(song).collect()
    }
    /// A router with an add-on whose answers listed songs 1..=total, a page of 50 at a time.
    fn router(total: usize) -> Router {
        let mut router = Router::new(HostMode::Demo);
        router.enable_addons();
        router.take_addon_commands();
        let pages: Vec<_> = (0..total.div_ceil(50))
            .map(|page| Outbound::ProviderArtistTracks {
                source: "spotify".into(),
                query_id: 10 + page as u32,
                tracks: songs(page * 50 + 1, total.min(page * 50 + 50)),
                dates: Vec::new(),
                next: None,
                partial: false,
                failed: false,
                problem: None,
            })
            .collect();
        router.allow_addon_tracks(&pages);
        router
    }
    fn start(router: &mut Router, tracks: Vec<TrackMeta>) {
        let source = SourceRef {
            kind: SourceKind::Playlist,
            id: SourceId::new("MadeUpPlaylist00000132").unwrap(),
            title: PlainText::sanitize("Long Road"),
        };
        let out = router.relay(Inbound::Command(Command::StartList {
            list: 7,
            source,
            tracks,
            picked: false,
        }));
        assert!(
            !out.iter().any(|m| matches!(m, Outbound::Error { .. })),
            "{out:?}"
        );
    }
    fn extend(router: &mut Router, tracks: Vec<TrackMeta>) {
        let out = router.relay(Inbound::Command(Command::ExtendList {
            list: 7,
            tracks,
            earlier: false,
        }));
        assert!(
            !out.iter().any(|m| matches!(m, Outbound::Error { .. })),
            "{out:?}"
        );
    }
    /// The song that plays, then the songs waiting, in their order.
    fn queue(router: &Router) -> (Option<String>, Vec<String>) {
        match router.snapshot() {
            QueueSnapshot::Open {
                current,
                picks,
                lane,
                tail,
                ..
            } => (
                current.map(|view| view.entry.track.title.to_string()),
                picks
                    .iter()
                    .chain(&lane)
                    .chain(&tail)
                    .map(|view| view.entry.track.title.to_string())
                    .collect(),
            ),
            other => panic!("expected a queue, got {other:?}"),
        }
    }
    fn names(from: usize, to: usize) -> Vec<String> {
        (from..=to).map(|n| format!("Song {n}")).collect()
    }

    #[test]
    fn play_queues_all_132_songs_in_order_and_goes_on_from_song_50_to_51() {
        let mut router = router(132);
        start(&mut router, songs(1, 50));
        extend(&mut router, songs(51, 100));
        extend(&mut router, songs(101, 132));
        let (current, waiting) = queue(&router);
        assert_eq!(current.as_deref(), Some("Song 1"));
        assert_eq!(waiting, names(2, 132), "every song once, in playlist order");
        for _ in 0..49 {
            router.relay(Inbound::Command(Command::Next));
        }
        assert_eq!(queue(&router).0.as_deref(), Some("Song 50"));
        router.relay(Inbound::Command(Command::Next));
        assert_eq!(
            queue(&router).0.as_deref(),
            Some("Song 51"),
            "the first song of a later page"
        );
        assert_eq!(queue(&router).1, names(52, 132));
    }

    #[test]
    fn shuffle_on_180_songs_plays_each_once_with_the_later_pages_mixed_in() {
        let mut router = router(180);
        router.relay(Inbound::Command(Command::SetShuffle { on: true }));
        // As the page sends it: a random first song, then the rest of the page.
        let mut first = songs(39, 50);
        first.extend(songs(1, 38));
        start(&mut router, first);
        for (from, to) in [(51, 100), (101, 150), (151, 180)] {
            extend(&mut router, songs(from, to));
        }
        let mut played = vec![queue(&router).0.unwrap()];
        for _ in 0..179 {
            router.relay(Inbound::Command(Command::Next));
            played.push(queue(&router).0.unwrap());
        }
        assert_eq!(played[0], "Song 39");
        let mut sorted = played.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), 180, "each song plays once");
        let late = |title: &String| title["Song ".len()..].parse::<usize>().unwrap() > 50;
        let early_late = played[1..51].iter().filter(|t| late(t)).count();
        assert!(
            early_late >= 20,
            "songs of the later pages come early too, not as a block after the first page: {early_late} of the next 50"
        );
        let page_one_late = played[130..].iter().filter(|t| !late(t)).count();
        assert!(
            page_one_late > 0,
            "and songs of the first page also come late"
        );
    }

    #[test]
    fn clear_halfway_leaves_no_later_songs_behind() {
        let mut router = router(230);
        start(&mut router, songs(1, 50));
        extend(&mut router, songs(51, 100));
        router.relay(Inbound::Command(Command::ClearQueue));
        // Pages that were on their way when the listener cleared.
        for (from, to) in [(101, 150), (151, 200), (201, 230)] {
            router.relay(Inbound::Command(Command::ExtendList {
                list: 7,
                tracks: songs(from, to),
                earlier: false,
            }));
        }
        assert_eq!(
            queue(&router).1,
            Vec::<String>::new(),
            "nothing waits after Clear"
        );
    }
}
