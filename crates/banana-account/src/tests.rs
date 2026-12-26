use crate::*;

fn pc(title: &str, artist: &str, length: Option<u32>) -> Song {
    Song::new(title, artist, Some("Album"), length, Source::Pc, None).expect("song")
}

fn apple(id: &str) -> Song {
    Song::new(
        "Title",
        "Artist",
        None,
        Some(200_000),
        Source::Apple,
        Some(id),
    )
    .expect("song")
}

// ---- when a play counts ----

#[test]
fn half_the_song_counts_and_a_little_less_does_not() {
    assert!(!counts(99_999, Some(200_000)));
    assert!(counts(100_000, Some(200_000)));
}

#[test]
fn four_minutes_are_enough_for_a_long_song() {
    assert!(!counts(239_999, Some(1_200_000)));
    assert!(counts(240_000, Some(1_200_000)));
}

#[test]
fn never_less_than_thirty_seconds_and_short_songs_never_count() {
    // Half of 40 s is 20 s, but 30 s must be heard.
    assert!(!counts(29_999, Some(40_000)));
    assert!(counts(30_000, Some(40_000)));
    assert!(!counts(30_000, Some(30_000)));
    assert!(!counts(u64::MAX, Some(12_000)));
}

#[test]
fn a_song_of_unknown_length_counts_after_four_minutes() {
    assert!(!counts(239_999, None));
    assert!(counts(240_000, None));
}

#[test]
fn a_play_is_told_once_at_the_moment_it_counts() {
    let mut play = Play::new("p1".into(), pc("A", "B", Some(200_000)), 1_000, -180);
    assert_eq!(play.hear(60_000), None);
    let told = play.hear(40_000).expect("counts at 100 s");
    assert_eq!(
        (told.heard_ms, told.at_ms, told.tz_minutes),
        (100_000, 1_000, -180)
    );
    assert_eq!(play.hear(100_000), None, "never twice");
    assert!(play.counted());
}

// ---- what a song tells the site ----

#[test]
fn a_song_from_the_pc_never_carries_an_id() {
    let song = Song::new("A", "B", None, Some(1), Source::Pc, Some("1234")).expect("song");
    assert_eq!(song.reference, None);
    let json = serde_json::to_string(&song).expect("json");
    assert_eq!(
        json,
        r#"{"title":"A","artist":"B","album":"","lengthMs":1,"source":"pc"}"#
    );
}

#[test]
fn only_public_song_ids_in_their_exact_form_are_kept() {
    let keep = |source, r: &str| {
        Song::new("A", "B", None, None, source, Some(r)).and_then(|s| s.reference)
    };
    assert_eq!(
        keep(Source::Apple, "1440818839").as_deref(),
        Some("1440818839")
    );
    // An Apple library upload belongs to one account.
    assert_eq!(keep(Source::Apple, "i.KoJeg8VCZ1q4Rx"), None);
    assert_eq!(
        keep(Source::Spotify, "4uLU6hMCjMI75M1A2tKUQC").as_deref(),
        Some("4uLU6hMCjMI75M1A2tKUQC")
    );
    assert_eq!(keep(Source::Spotify, "4uLU6hMCjMI75M1A2tKUQ"), None);
    assert_eq!(
        keep(Source::Soundcloud, "https://soundcloud.com/artist/song").as_deref(),
        Some("https://soundcloud.com/artist/song")
    );
    for bad in [
        "https://soundcloud.com/artist/song?secret=1",
        "https://soundcloud.com/artist/song/extra",
        "https://soundcloud.com/artist",
        "http://soundcloud.com/artist/song",
        "https://soundcloud.com/artist/sets",
    ] {
        assert_eq!(keep(Source::Soundcloud, bad), None, "{bad}");
    }
}

#[test]
fn text_is_cleaned_cut_and_needs_a_title_and_artist() {
    let song = Song::new(" A\u{0}\tB  ", "x", Some("\n"), None, Source::Pc, None).expect("song");
    assert_eq!((song.title.as_str(), song.album.as_str()), ("A B", ""));
    let long = "é".repeat(MAX_TEXT_CHARS + 10);
    assert_eq!(
        Song::new(&long, "x", None, None, Source::Pc, None)
            .expect("song")
            .title
            .chars()
            .count(),
        MAX_TEXT_CHARS
    );
    assert!(Song::new(" ", "x", None, None, Source::Pc, None).is_none());
    assert!(Song::new("x", "\u{7}", None, None, Source::Pc, None).is_none());
    assert_eq!(
        Song::new("x", "y", None, Some(0), Source::Pc, None)
            .expect("song")
            .length_ms,
        None
    );
}

#[test]
fn the_same_song_written_differently_has_one_key() {
    let a = pc("Neon  Coast!", "Test Artist, Someone", None);
    let b = pc("neon coast", "TEST ARTIST feat. Other", None);
    assert_eq!(a.key(), b.key());
    assert_ne!(a.key(), pc("Neon Coast 2", "Test Artist", None).key());
    assert_eq!(apple("123").key(), "apple:123");
    assert_eq!(fold("Évidências, ao vivo"), "évidências ao vivo");
}

// ---- likes ----

fn change(op: &str, song: Song, liked: bool, at_ms: u64) -> LikeChange {
    LikeChange {
        op_id: op.into(),
        song,
        liked,
        at_ms,
    }
}

#[test]
fn the_newer_change_wins_and_an_unlike_does_not_come_back() {
    let mut book = LikeBook::default();
    book.local("a".into(), apple("1"), true, 100);
    assert_eq!(
        book.remote("s1", &change("b", apple("1"), false, 200), false),
        Some(false)
    );
    // The old like arriving late changes nothing.
    assert_eq!(
        book.remote("s1", &change("a", apple("1"), true, 100), false),
        None
    );
    assert_eq!(book.mark(&apple("1")).map(|m| m.liked), Some(false));
    // A local like after that wins again.
    let sent = book.local("c".into(), apple("1"), true, 300);
    assert!(sent.liked);
    assert_eq!(
        book.remote("s1", &change("b", apple("1"), false, 200), false),
        None
    );
}

#[test]
fn the_first_merge_only_adds() {
    let mut book = LikeBook::default();
    assert_eq!(
        book.remote("s1", &change("x", apple("1"), true, 50), true),
        Some(true)
    );
    assert_eq!(
        book.remote("s2", &change("y", apple("2"), false, 60), true),
        None
    );
    assert_eq!(book.mark(&apple("2")), None);
}

#[test]
fn a_clock_that_went_back_never_makes_a_change_older() {
    let mut book = LikeBook::default();
    book.local("a".into(), apple("1"), true, 500);
    let sent = book.local("b".into(), apple("1"), false, 400);
    assert_eq!(sent.at_ms, 500);
}

// ---- outbox ----

fn play(id: &str) -> PlayRecord {
    PlayRecord {
        id: id.into(),
        at_ms: 1,
        tz_minutes: 0,
        heard_ms: 100_000,
        song: pc("A", "B", Some(200_000)),
    }
}

#[test]
fn plays_wait_in_order_leave_only_when_confirmed_and_the_oldest_go_past_the_limit() {
    let mut outbox = Outbox::default();
    for i in 0..MAX_PLAYS_WAITING + 3 {
        outbox.push_play(play(&i.to_string()));
    }
    assert_eq!(
        (outbox.waiting_plays(), outbox.dropped_plays()),
        (MAX_PLAYS_WAITING, 3)
    );
    let batch = outbox.plays_batch();
    assert_eq!((batch.len(), batch[0].id.as_str()), (BATCH, "3"));
    assert_eq!(
        outbox.waiting_plays(),
        MAX_PLAYS_WAITING,
        "a batch leaves only when confirmed"
    );
    outbox.confirm_plays(&batch.iter().map(|p| p.id.clone()).collect::<Vec<_>>());
    assert_eq!(outbox.waiting_plays(), MAX_PLAYS_WAITING - BATCH);
    outbox.push_play(play("9999"));
    assert_eq!(
        outbox.waiting_plays(),
        MAX_PLAYS_WAITING - BATCH,
        "an id waits once"
    );
}

#[test]
fn twenty_thousand_likes_all_wait_and_still_one_per_song() {
    let mut outbox = Outbox::default();
    let like = |n: usize, op: &str| change(op, apple(&n.to_string()), true, 1);
    for n in 0..20_000 {
        outbox.push_like(like(n, &format!("op{n}")));
    }
    assert_eq!(outbox.waiting_likes(), 20_000);
    // A song that waits already is replaced, also after a restart.
    let mut read = Outbox::from_json(&outbox.to_json());
    assert_eq!(read, outbox);
    read.push_like(like(19_999, "again"));
    assert_eq!(read.waiting_likes(), 20_000);
    // Past the most, the oldest goes; it is new when it comes again.
    read.push_like(like(20_000, "more"));
    assert_eq!(read.waiting_likes(), 20_000);
    read.push_like(like(0, "back"));
    assert_eq!(read.waiting_likes(), 20_000);
    // Confirmed ones are gone for the set of waiting songs too.
    let first: Vec<String> = read.likes_batch().into_iter().map(|c| c.op_id).collect();
    read.confirm_likes(&first);
    read.push_like(like(2, "after"));
    assert_eq!(read.waiting_likes(), 20_000 - BATCH + 1);
}

#[test]
fn only_the_last_like_change_per_song_waits() {
    let mut outbox = Outbox::default();
    outbox.push_like(change("a", apple("1"), true, 1));
    outbox.push_like(change("b", apple("2"), true, 2));
    outbox.push_like(change("c", apple("1"), false, 3));
    let ops: Vec<_> = outbox.likes_batch().into_iter().map(|c| c.op_id).collect();
    assert_eq!(ops, ["b", "c"]);
}

#[test]
fn the_outbox_file_reads_back_and_a_bad_one_is_empty() {
    let mut outbox = Outbox::default();
    outbox.push_play(play("1"));
    outbox.push_like(change("a", apple("1"), true, 1));
    assert_eq!(Outbox::from_json(&outbox.to_json()), outbox);
    assert_eq!(Outbox::from_json("{not json"), Outbox::default());
    // A file edited by hand doesn't get past the song checks.
    let edited = outbox.to_json().replace(
        r#""source":"pc""#,
        r#""source":"pc","ref":"C:\\Users\\x\\a.flac""#,
    );
    assert_eq!(
        Outbox::from_json(&edited).plays_batch()[0].song.reference,
        None
    );
}

// ---- links ----

#[test]
fn a_link_names_one_song_and_nothing_else() {
    assert_eq!(
        parse_link("banana-music://song/abc123")
            .map(|l| l.id().to_owned())
            .as_deref(),
        Some("abc123")
    );
    assert!(parse_link("BANANA-MUSIC://song/abc123/").is_some());
    let max = format!("banana-music://song/{}", "a".repeat(32));
    assert!(parse_link(&max).is_some());
    for bad in [
        "banana-music://song/",
        "banana-music://song/ABC",
        "banana-music://song/abc?x=1",
        "banana-music://song/abc#x",
        "banana-music://song/abc/def",
        "banana-music://song/a%2fb",
        "banana-music://song/../../x",
        "banana-music://user@song/abc",
        "banana-music://song:80/abc",
        "banana-music://playlist/abc",
        "banana-music:song/abc",
        "banana://song/abc",
        "https://song/abc",
        "banana-music://song/\u{e9}",
        "banana-music://song/abc def",
        "banana-music://song/abc\"",
    ] {
        assert!(parse_link(bad).is_none(), "{bad}");
    }
    assert!(parse_link(&format!("banana-music://song/{}", "a".repeat(33))).is_none());
    assert_eq!(
        parse_link("banana-music://song/x1")
            .expect("link")
            .to_link(),
        "banana-music://song/x1"
    );
}

#[test]
fn a_like_that_comes_back_without_its_service_id_is_found_by_its_own_key() {
    let spotify = Song::new(
        "A",
        "B",
        None,
        Some(200_000),
        Source::Spotify,
        Some("4uLU6hMCjMI75M1A2tKUQC"),
    )
    .expect("song");
    let mut book = LikeBook::default();
    book.local("a".into(), spotify.clone(), false, 500);
    // The site's echo of an older like, under the key Banana gave the song: no change.
    assert_eq!(
        book.remote_keyed(spotify.key(), "s1", true, 400, false),
        None
    );
    assert_eq!(book.mark(&spotify).map(|m| m.liked), Some(false));
}
