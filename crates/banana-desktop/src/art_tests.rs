use crate::art::*;
use crate::art_again::{Download, from_the_web};
use crate::config::serve_ui_asset;
use banana_library::small_cover_path;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const HEX: &str = "0123456789abcdef0123456789abcdef";
const OTHER_HEX: &str = "ffffffffffffffffffffffffffffffff";

fn url(hex: &str, ext: &str) -> String {
    format!("{ART_PREFIX}{hex}.{ext}")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("banana-art-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn map_with(key_hex: &str, path: &Path, kind: ArtKind) -> ArtMap {
    let map = ArtMap::default();
    let key = match_art_request("GET", &url(key_hex, kind.extension()))
        .unwrap()
        .0;
    map.replace([(
        key,
        ArtFile {
            path: path.to_path_buf(),
            kind,
        },
    )]);
    map
}

#[test]
fn the_matcher_accepts_exactly_one_form() {
    let (key, kind) = match_art_request("GET", &url(HEX, "jpg")).unwrap();
    assert_eq!(kind, ArtKind::Jpeg);
    assert_eq!(key.to_hex(), HEX);
    assert_eq!(
        match_art_request("GET", &url(HEX, "png")).map(|(_, kind)| kind),
        Some(ArtKind::Png)
    );
    assert_eq!(
        match_art_request("GET", &url(HEX, "webp")).map(|(_, kind)| kind),
        Some(ArtKind::Webp)
    );
    assert_eq!(
        match_art_request("GET", &url("00000000000000000000000000000000", "png"))
            .map(|(key, _)| key),
        Some(ArtKey::from_bytes([0; 16]))
    );
}

#[test]
fn the_matcher_rejects_everything_else() {
    let upper = HEX.to_uppercase();
    let short = &HEX[..31];
    let long = format!("{HEX}0");
    let encoded = "%2e%2e%2f%2e%2e%2f0123456789abcdef"; // 34 chars, not 32
    let dots = "..".repeat(16);
    let bad_urls = [
        // Case and length.
        url(&upper, "jpg"),
        url(&format!("{}A{}", &HEX[..10], &HEX[11..]), "jpg"),
        url(short, "jpg"),
        url(&long, "jpg"),
        url("", "jpg"),
        // Traversal and encoding.
        url("..", "jpg"),
        url(&dots, "jpg"),
        url(encoded, "jpg"),
        format!("{ART_PREFIX}%2e%2e/{HEX}.jpg"),
        format!("{ART_PREFIX}../art/{HEX}.jpg"),
        format!("{ART_PREFIX}{}%2e{}.jpg", &HEX[..15], &HEX[18..]),
        format!("{ART_PREFIX}..\\{HEX}.jpg"),
        format!("{ART_PREFIX}x/{HEX}.jpg"),
        // Query, fragment, trailing parts.
        format!("{}?v=1", url(HEX, "jpg")),
        format!("{}#x", url(HEX, "jpg")),
        format!("{}/", url(HEX, "jpg")),
        format!("{} ", url(HEX, "jpg")),
        format!("{}.jpg", url(HEX, "jpg")),
        // Extensions.
        url(HEX, "gif"),
        url(HEX, "jpeg"),
        url(HEX, "avif"),
        url(HEX, "WEBP"),
        url(HEX, "JPG"),
        url(HEX, "PNG"),
        url(HEX, ""),
        format!("{ART_PREFIX}{HEX}"),
        format!("{ART_PREFIX}{HEX}jpg"),
        // Non-hex characters of the right length.
        url("g123456789abcdef0123456789abcdef", "jpg"),
        url("0123456789abcdef0123456789abcde\u{0663}", "jpg"),
        // Other origins, schemes and paths.
        format!("banana://evil.com/art/{HEX}.jpg"),
        format!("banana://LOCALHOST/art/{HEX}.jpg"),
        format!("https://banana.localhost/art/{HEX}.jpg"),
        format!("banana://localhost/Art/{HEX}.jpg"),
        format!("banana://localhost//art/{HEX}.jpg"),
        format!("banana://localhost/art{HEX}.jpg"),
        format!("banana://localhost/{HEX}.jpg"),
        format!("banana://localhost/fonts/{HEX}.jpg"),
        String::new(),
    ];
    for bad in &bad_urls {
        assert!(
            match_art_request("GET", bad).is_none(),
            "must not match {bad:?}"
        );
        assert!(!is_art_request("GET", bad), "must not match {bad:?}");
    }
}

#[test]
fn the_address_of_a_small_copy_matches_in_one_form_only() {
    let key = match_art_request("GET", &url(HEX, "jpg")).unwrap().0;
    for (ext, kind) in [("small.jpg", ArtKind::Jpeg), ("small.png", ArtKind::Png)] {
        assert_eq!(
            match_small_request("GET", &url(HEX, ext)),
            Some((key, kind))
        );
        assert!(is_art_request("GET", &url(HEX, ext)));
        assert!(match_art_request("GET", &url(HEX, ext)).is_none());
        assert!(!is_art_request("POST", &url(HEX, ext)));
    }
    let short = &HEX[..31];
    for bad in [
        url(HEX, "jpg"),
        url(HEX, "small"),
        url(HEX, "small."),
        url(HEX, "smalljpg"),
        url(HEX, "small.gif"),
        // Those are never files of the library.
        url(HEX, "small.webp"),
        url(HEX, "Small.jpg"),
        url(HEX, "small.JPG"),
        url(HEX, "small.small.jpg"),
        url(HEX, "small.jpg?v=1"),
        url(HEX, "small.jpg/"),
        url(HEX, "/small.jpg"),
        url(short, "small.jpg"),
        url(&HEX.to_uppercase(), "small.jpg"),
        format!("{ART_PREFIX}{HEX}small.jpg"),
        format!("{ART_PREFIX}../{HEX}.small.jpg"),
        format!("https://banana.localhost/art/{HEX}.small.jpg"),
    ] {
        assert!(match_small_request("GET", &bad).is_none(), "{bad:?}");
    }
    // The page names covers by their own address only.
    assert!(parse_path(&format!("/art/{HEX}.small.jpg")).is_none());
}

#[test]
fn only_get_matches() {
    for method in ["POST", "HEAD", "PUT", "DELETE", "get", "OPTIONS", ""] {
        assert!(
            match_art_request(method, &url(HEX, "jpg")).is_none(),
            "{method}"
        );
    }
}

#[test]
fn a_listed_image_is_served_with_the_exact_headers() {
    let scratch = Scratch::new("serve");
    let jpg = scratch.file("a.jpg", b"jpeg bytes");
    let png = scratch.file("b.png", b"png bytes");
    let map = ArtMap::default();
    map.replace([
        (
            match_art_request("GET", &url(HEX, "jpg")).unwrap().0,
            ArtFile {
                path: jpg,
                kind: ArtKind::Jpeg,
            },
        ),
        (
            match_art_request("GET", &url(OTHER_HEX, "png")).unwrap().0,
            ArtFile {
                path: png,
                kind: ArtKind::Png,
            },
        ),
    ]);

    let served = serve_art(&map, "GET", &url(HEX, "jpg")).unwrap();
    assert_eq!(served.bytes, b"jpeg bytes");
    assert_eq!(
        served.headers,
        &[
            ("Content-Type", "image/jpeg"),
            ("X-Content-Type-Options", "nosniff"),
            ("Cache-Control", "private, max-age=31536000, immutable"),
        ]
    );

    let served = serve_art(&map, "GET", &url(OTHER_HEX, "png")).unwrap();
    assert_eq!(served.bytes, b"png bytes");
    assert_eq!(
        served.headers,
        &[
            ("Content-Type", "image/png"),
            ("X-Content-Type-Options", "nosniff"),
            ("Cache-Control", "private, max-age=31536000, immutable"),
        ]
    );

    let (status, headers, body) = response_parts("GET", &url(HEX, "jpg"), Some(served));
    assert_eq!(
        (status, headers[0].1, body.as_ref()),
        (200, "image/png", &b"png bytes"[..])
    );
}

#[test]
fn an_unlisted_key_or_a_wrong_type_gets_the_existing_404() {
    let scratch = Scratch::new("miss");
    let jpg = scratch.file("a.jpg", b"jpeg bytes");
    let map = map_with(HEX, &jpg, ArtKind::Jpeg);

    // Not listed.
    assert!(serve_art(&map, "GET", &url(OTHER_HEX, "jpg")).is_none());
    // Listed as a JPEG, asked for as a PNG.
    assert!(serve_art(&map, "GET", &url(HEX, "png")).is_none());
    // Not a GET.
    assert!(serve_art(&map, "POST", &url(HEX, "jpg")).is_none());
    // Not an art URL at all.
    assert!(serve_art(&map, "GET", "banana://localhost/").is_none());
    // An empty table lists nothing.
    assert!(serve_art(&ArtMap::default(), "GET", &url(HEX, "jpg")).is_none());

    let expected = serve_ui_asset("GET", "banana://localhost/nothing");
    assert_eq!(expected.0, 404);
    let (status, headers, body) = response_parts("GET", &url(OTHER_HEX, "jpg"), None);
    assert_eq!(
        (status, headers, body.as_ref()),
        (expected.0, expected.1, expected.2)
    );
    let (status, _, body) = response_parts("POST", &url(HEX, "jpg"), None);
    assert_eq!((status, body.len()), (404, 0));
}

#[test]
fn non_art_requests_keep_their_inline_answers() {
    let (status, headers, body) = response_parts("GET", "banana://localhost/", None);
    assert_eq!(status, 200);
    let root = crate::config::UI_ASSETS
        .iter()
        .find(|(url, _, _)| *url == "banana://localhost/")
        .expect("the root is in the table");
    assert_eq!(body.as_ref(), root.2);
    assert!(headers.contains(&("Cache-Control", "no-store")));
    let font = crate::config::UI_ASSETS
        .iter()
        .find(|(url, _, _)| url.ends_with(".woff2"))
        .expect("a font is in the table")
        .0;
    assert_eq!(response_parts("GET", font, None).0, 200);
}

#[test]
fn a_missing_empty_or_directory_file_is_a_miss() {
    let scratch = Scratch::new("badfile");
    let empty = scratch.file("empty.jpg", b"");
    let dir = scratch.0.join("dir.jpg");
    fs::create_dir_all(&dir).unwrap();
    for (hex, path) in [
        (HEX, scratch.0.join("gone.jpg")),
        (OTHER_HEX, empty),
        ("11111111111111111111111111111111", dir),
    ] {
        let map = map_with(hex, &path, ArtKind::Jpeg);
        assert!(
            serve_art(&map, "GET", &url(hex, "jpg")).is_none(),
            "{path:?}"
        );
    }
}

#[test]
fn reads_stop_at_eight_mebibytes() {
    assert_eq!(MAX_ART_BYTES, 8 * 1024 * 1024);
    let scratch = Scratch::new("cap");
    let at_cap = scratch.0.join("at-cap.jpg");
    fs::File::create(&at_cap)
        .unwrap()
        .set_len(MAX_ART_BYTES)
        .unwrap();
    let over = scratch.0.join("over.jpg");
    fs::File::create(&over)
        .unwrap()
        .set_len(MAX_ART_BYTES + 1)
        .unwrap();

    let served = read_capped(&at_cap, MAX_ART_BYTES).unwrap();
    assert_eq!(served.len() as u64, MAX_ART_BYTES);
    assert!(read_capped(&over, MAX_ART_BYTES).is_none());

    let map = map_with(HEX, &over, ArtKind::Jpeg);
    assert!(serve_art(&map, "GET", &url(HEX, "jpg")).is_none());
    let map = map_with(HEX, &at_cap, ArtKind::Jpeg);
    assert_eq!(
        serve_art(&map, "GET", &url(HEX, "jpg"))
            .unwrap()
            .bytes
            .len() as u64,
        MAX_ART_BYTES
    );
    // A small cap applies the same way.
    let small = scratch.file("small.png", &[7u8; 10]);
    assert_eq!(read_capped(&small, 10).unwrap().len(), 10);
    assert!(read_capped(&small, 9).is_none());
}

#[test]
fn replacing_the_table_swaps_it_whole() {
    let scratch = Scratch::new("swap");
    let a = scratch.file("a.jpg", b"a");
    let map = map_with(HEX, &a, ArtKind::Jpeg);
    assert_eq!(map.len(), 1);
    assert!(serve_art(&map, "GET", &url(HEX, "jpg")).is_some());
    map.replace([]);
    assert!(map.is_empty());
    assert!(serve_art(&map, "GET", &url(HEX, "jpg")).is_none());
}

#[test]
fn the_reader_thread_answers_off_the_calling_thread() {
    let scratch = Scratch::new("reader");
    let jpg = scratch.file("a.jpg", b"jpeg bytes");
    let source: Arc<dyn ArtSource> = Arc::new(map_with(HEX, &jpg, ArtKind::Jpeg));
    let reader = ArtReader::spawn(source, |_| None).unwrap();
    let (tx, rx) = mpsc::channel();

    let hit = tx.clone();
    reader.submit("GET", &url(HEX, "jpg"), move |served| {
        let _ = hit.send((thread::current().id(), served));
    });
    let miss = tx.clone();
    reader.submit("GET", &url(OTHER_HEX, "jpg"), move |served| {
        let _ = miss.send((thread::current().id(), served));
    });
    let post = tx;
    reader.submit("POST", &url(HEX, "jpg"), move |served| {
        let _ = post.send((thread::current().id(), served));
    });

    let wait = Duration::from_secs(5);
    let (first_thread, first) = rx.recv_timeout(wait).unwrap();
    let (second_thread, second) = rx.recv_timeout(wait).unwrap();
    let (third_thread, third) = rx.recv_timeout(wait).unwrap();
    assert_eq!(first.unwrap().bytes, b"jpeg bytes");
    assert!(second.is_none());
    assert!(third.is_none());
    let caller = thread::current().id();
    assert!(
        first_thread != caller && first_thread == second_thread && first_thread == third_thread
    );
}

#[test]
fn a_small_copy_is_served_when_it_is_there_and_the_cover_until_then() {
    let scratch = Scratch::new("small");
    let png = scratch.file(&format!("{HEX}.png"), b"cover");
    let map = map_with(HEX, &png, ArtKind::Png);
    let ask = |ext: &str| serve_art(&map, "GET", &url(HEX, ext));

    let served = ask("small.png").unwrap();
    assert_eq!(served.bytes, b"cover");
    assert_eq!(served.headers[0], ("Content-Type", "image/png"));
    assert_eq!(served.no_copy, Some(png.clone()));
    // The cover's own address never asks for a copy.
    assert_eq!(ask("png").unwrap().no_copy, None);
    // The listed type counts here too, and so does the list itself.
    assert!(ask("small.jpg").is_none());
    assert!(serve_art(&map, "GET", &url(OTHER_HEX, "small.png")).is_none());
    assert!(serve_art(&map, "POST", &url(HEX, "small.png")).is_none());

    // The copy is a JPEG, whatever the cover is.
    scratch.file(&format!("{HEX}.small.jpg"), b"copy\xFF\xD9");
    let served = ask("small.png").unwrap();
    assert_eq!(served.bytes, b"copy\xFF\xD9");
    assert_eq!(served.headers[0], ("Content-Type", "image/jpeg"));
    assert_eq!(served.no_copy, None);
    assert_eq!(ask("png").unwrap().bytes, b"cover");

    // An empty one says that the cover was tried and gets none. One that a power cut left unwritten counts the same.
    for no_picture in [&b""[..], &[0; 6]] {
        scratch.file(&format!("{HEX}.small.jpg"), no_picture);
        let served = ask("small.png").unwrap();
        assert_eq!(served.bytes, b"cover");
        assert_eq!(served.no_copy, None);
    }
}

#[test]
fn a_missing_small_copy_is_made_once_and_nothing_waits_for_it() {
    let scratch = Scratch::new("shrink");
    let wide = scratch.file(&format!("{HEX}.jpg"), b"wide cover");
    let odd = scratch.file(&format!("{OTHER_HEX}.jpg"), b"odd cover");
    let map = ArtMap::default();
    map.replace([(HEX, &wide), (OTHER_HEX, &odd)].map(|(hex, path)| {
        let key = match_art_request("GET", &url(hex, "jpg")).unwrap().0;
        let kind = ArtKind::Jpeg;
        let path = path.clone();
        (key, ArtFile { path, kind })
    }));
    static MADE: AtomicUsize = AtomicUsize::new(0);
    let reader = ArtReader::spawn_with(
        Arc::new(map),
        |cover| {
            MADE.fetch_add(1, Ordering::SeqCst);
            (cover == b"wide cover").then(|| b"small\xFF\xD9".to_vec())
        },
        Duration::from_millis(1),
        from_the_web,
    )
    .unwrap();
    let ask = |hex: &str| {
        let (tx, rx) = mpsc::channel();
        reader.submit("GET", &url(hex, "small.jpg"), move |served| {
            let _ = tx.send(served);
        });
        rx.recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap()
            .bytes
    };
    assert_eq!(ask(HEX), b"wide cover");
    assert_eq!(ask(OTHER_HEX), b"odd cover");
    let deadline = Instant::now() + Duration::from_secs(10);
    while ask(HEX) != b"small\xFF\xD9" || MADE.load(Ordering::SeqCst) < 2 {
        assert!(Instant::now() < deadline, "the copy never came");
        thread::sleep(Duration::from_millis(5));
    }
    // The second cover gets no copy. It stays itself and is not tried again.
    for _ in 0..5 {
        assert_eq!(ask(OTHER_HEX), b"odd cover");
    }
    thread::sleep(Duration::from_millis(50));
    assert_eq!(MADE.load(Ordering::SeqCst), 2);
    let none = fs::read(scratch.0.join(format!("{OTHER_HEX}.small.jpg")));
    assert_eq!(none.unwrap(), b"");
}

/// A folder of covers, the route over it and the thread that makes the copies, with hardly a pause between them.
fn reader_over(covers: &[PathBuf], shrink: Shrink) -> ArtReader {
    let map = ArtMap::default();
    map.replace(covers.iter().map(|path| {
        let name = path.file_name().unwrap().to_str().unwrap();
        let (key, kind) = match_art_request("GET", &format!("{ART_PREFIX}{name}")).unwrap();
        let path = path.clone();
        (key, ArtFile { path, kind })
    }));
    ArtReader::spawn_with(
        Arc::new(map),
        shrink,
        Duration::from_millis(1),
        from_the_web,
    )
    .unwrap()
}

fn ask_small(reader: &ArtReader, cover: &Path) -> Option<Vec<u8>> {
    let hex = cover.file_stem().unwrap().to_str().unwrap();
    let ext = cover.extension().unwrap().to_str().unwrap();
    let (tx, rx) = mpsc::channel();
    reader.submit("GET", &url(hex, &format!("small.{ext}")), move |served| {
        let _ = tx.send(served.map(|art| art.bytes));
    });
    rx.recv_timeout(Duration::from_secs(5)).unwrap()
}

/// Waits until the copy of `cover` is there.
fn wait_for_copy(cover: &Path) {
    let copy = small_cover_path(cover);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !fs::metadata(&copy).is_ok_and(|meta| meta.len() > 0) {
        assert!(Instant::now() < deadline, "{copy:?} never came");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_cover_that_breaks_the_copying_costs_only_its_own_copy_and_only_once() {
    static BROKEN: AtomicUsize = AtomicUsize::new(0);
    let scratch = Scratch::new("panic");
    let bad = scratch.file(&format!("{HEX}.jpg"), b"breaks it");
    // Two runs of Banana, each with one cover that is new.
    for hex in [OTHER_HEX, &"a".repeat(32)] {
        let good = scratch.file(&format!("{hex}.jpg"), b"is fine");
        let reader = reader_over(&[bad.clone(), good.clone()], |cover| {
            if cover == b"breaks it" {
                BROKEN.fetch_add(1, Ordering::SeqCst);
                panic!("this panic belongs to the test");
            }
            Some(b"small\xFF\xD9".to_vec())
        });
        assert_eq!(ask_small(&reader, &bad).unwrap(), b"breaks it");
        assert_eq!(ask_small(&reader, &good).unwrap(), b"is fine");
        wait_for_copy(&good);
        assert_eq!(ask_small(&reader, &good).unwrap(), b"small\xFF\xD9");
        assert_eq!(ask_small(&reader, &bad).unwrap(), b"breaks it");
        assert_eq!(BROKEN.load(Ordering::SeqCst), 1);
    }
}

/// Hostile files as if the scan had stored them as covers, read by Windows' own decoders.
#[cfg(windows)]
#[test]
fn hostile_covers_are_shown_as_they_are_and_get_no_copy() {
    let scratch = Scratch::new("hostile");
    let fixtures = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../banana-library/tests/fixtures"
    );
    let mut covers = Vec::new();
    for folder in ["hostile", "art"] {
        for entry in fs::read_dir(format!("{fixtures}/{folder}")).unwrap() {
            let file = fs::read(entry.unwrap().path()).unwrap();
            let ext = if covers.len() % 2 == 0 { "jpg" } else { "png" };
            covers.push(scratch.file(&format!("{:032x}.{ext}", covers.len()), &file));
        }
    }
    assert!(covers.len() > 8);
    let good = include_bytes!("../../../assets/brand/installer/setup-side.png");
    covers.push(scratch.file(&format!("{HEX}.png"), good));
    let reader = reader_over(&covers, |cover| banana_win32::small_jpeg(cover, 200));
    for cover in &covers {
        let file = fs::read(cover).unwrap();
        let shown = ask_small(&reader, cover);
        // An empty file is no picture and gets the ordinary 404, small or not.
        assert_eq!(shown, (!file.is_empty()).then_some(file), "{cover:?}");
    }
    // The good one was asked for last, so the others had their turn before it, and an empty file tells it.
    wait_for_copy(covers.last().unwrap());
    for cover in &covers[..covers.len() - 1] {
        if fs::metadata(cover).unwrap().len() > 0 {
            let copy = fs::read(small_cover_path(cover));
            assert_eq!(copy.unwrap(), b"", "{cover:?}");
        }
    }
}

/// SoundCloud artwork: held in memory only, served on the same route with its
/// recorded type, bounded, and checked before the library's files.
#[test]
fn memory_art_serves_only_listed_keys_with_their_type_and_stays_bounded() {
    let memory = Arc::new(MemoryArt::default());
    let sources = ArtSources::new(Arc::new(ArtMap::default()), Arc::clone(&memory));
    let source = "https://i1.sndcdn.com/artworks-a.jpg";
    let path = memory.insert(source, ArtKind::Jpeg, b"jpeg bytes".to_vec());
    assert_eq!(
        memory.insert(source, ArtKind::Jpeg, b"again".to_vec()),
        path,
        "the same artwork keeps its key"
    );
    let hex = path
        .strip_prefix("/art/")
        .and_then(|rest| rest.strip_suffix(".jpg"))
        .expect("an art route path");
    assert!(match_art_request("GET", &url(hex, "jpg")).is_some());
    let served = serve_art(&sources, "GET", &url(hex, "jpg")).expect("served");
    assert_eq!(served.bytes, b"jpeg bytes");
    assert_eq!(served.headers[0], ("Content-Type", "image/jpeg"));
    assert!(
        serve_art(&sources, "GET", &url(hex, "png")).is_none(),
        "type must match"
    );
    assert!(serve_art(&sources, "POST", &url(hex, "jpg")).is_none());
    assert!(serve_art(&sources, "GET", &url(OTHER_HEX, "jpg")).is_none());
    for n in 0..MEMORY_ART_CAP {
        memory.insert(
            &format!("https://i1.sndcdn.com/{n}.png"),
            ArtKind::Png,
            vec![1],
        );
    }
    assert_eq!(memory.len(), MEMORY_ART_CAP);
    assert!(
        serve_art(&sources, "GET", &url(hex, "jpg")).is_none(),
        "the oldest image leaves first"
    );
}

fn hex_of(path: &str) -> &str {
    path.strip_prefix("/art/")
        .and_then(|rest| rest.rsplit_once('.'))
        .map(|(hex, _)| hex)
        .expect("an art route path")
}

/// Apple search thumbnails: served on the same route, kept in a list of their own, so a run of searches can never push
/// out the artwork of the song that plays.
#[test]
fn thumbnails_are_served_capped_apart_and_never_push_out_the_main_list() {
    let memory = Arc::new(MemoryArt::default());
    let sources = ArtSources::new(Arc::new(ArtMap::default()), Arc::clone(&memory));
    let playing = memory.insert(
        "https://is1.mzstatic.com/playing.jpg",
        ArtKind::Jpeg,
        b"playing".to_vec(),
    );
    let first = memory.insert_thumb(
        "https://is1.mzstatic.com/t0.jpg",
        ArtKind::Jpeg,
        b"t0".to_vec(),
    );
    assert_eq!(
        memory.insert_thumb(
            "https://is1.mzstatic.com/t0.jpg",
            ArtKind::Jpeg,
            b"again".to_vec()
        ),
        first,
        "the same source keeps its key"
    );
    let served =
        serve_art(&sources, "GET", &url(hex_of(&first), "jpg")).expect("a thumbnail is served");
    assert_eq!(served.bytes, b"t0");
    assert_eq!(served.headers[0], ("Content-Type", "image/jpeg"));
    assert!(
        serve_art(&sources, "GET", &url(hex_of(&first), "png")).is_none(),
        "type must match"
    );
    // A run of searches fills only the thumbnail list.
    for n in 1..THUMB_ART_CAP + 20 {
        memory.insert_thumb(
            &format!("https://is1.mzstatic.com/t{n}.jpg"),
            ArtKind::Jpeg,
            vec![1],
        );
    }
    assert_eq!(
        memory.len(),
        1 + THUMB_ART_CAP,
        "one main image and a full thumbnail list"
    );
    assert!(
        serve_art(&sources, "GET", &url(hex_of(&first), "jpg")).is_none(),
        "the oldest thumbnail leaves first"
    );
    assert!(
        serve_art(&sources, "GET", &url(hex_of(&playing), "jpg")).is_some(),
        "the playing art stays"
    );
    // The newest thumbnail is still there.
    let last = memory
        .find_source(&format!(
            "https://is1.mzstatic.com/t{}.jpg",
            THUMB_ART_CAP + 19
        ))
        .expect("the newest thumbnail");
    assert!(serve_art(&sources, "GET", &url(hex_of(&last), "jpg")).is_some());
}

/// A cover nobody uses for ten minutes gives its bytes back and keeps its path. What is on screen, plays or can't be
/// downloaded again stays.
#[test]
fn covers_nobody_uses_rest_and_the_ones_in_use_do_not() {
    let memory = MemoryArt::default();
    let start = Instant::now();
    let bytes = || vec![7u8; 1000];
    let cover = |name: &str| format!("https://i1.sndcdn.com/{name}.jpg");
    let main: Vec<String> = (0..10)
        .map(|n| memory.insert(&cover(&format!("main{n}")), ArtKind::Jpeg, bytes()))
        .collect();
    let idle = memory.insert_cover(&cover("idle"), ArtKind::Jpeg, bytes());
    let shown = memory.insert_cover(&cover("shown"), ArtKind::Jpeg, bytes());
    memory.lease(&cover("shown"));
    let friend = memory.insert_cover("banana:/pictures/a", ArtKind::Jpeg, bytes());
    let large = memory
        .insert_hires(memory.epoch(), &cover("large"), ArtKind::Jpeg, bytes())
        .unwrap();
    let rests = |path: &str| {
        let (key, kind) = parse_path(path).unwrap();
        memory.rested(&key, kind)
    };

    let wait = memory.rest(start + ART_REST_AFTER / 2).unwrap();
    assert!(wait <= ART_REST_AFTER, "{wait:?}");
    assert_eq!(memory.held_bytes(), 14_000, "nothing is due yet");

    memory.rest(start + ART_REST_AFTER + Duration::from_secs(5));
    // The two oldest of the main list, the idle cover and the large one.
    assert_eq!(memory.held_bytes(), 10_000);
    assert_eq!(memory.len(), 14, "every place stays");
    assert_eq!(
        rests(&idle),
        Some(Rested {
            address: cover("idle"),
            apple: false,
            large: false
        })
    );
    assert!(rests(&large).unwrap().large);
    assert!(rests(&main[1]).is_some() && rests(&main[2]).is_none());
    assert!(rests(&shown).is_none() && rests(&friend).is_none());
    assert!(memory.holds(&idle), "its path still works");
    assert_eq!(memory.find_source(&cover("idle")), Some(idle.clone()));
    assert_eq!(memory.held_within(&cover("idle"), 999), Held::TooBig);

    // A new download of the same cover fills its old place.
    assert_eq!(
        memory.insert_cover(&cover("idle"), ArtKind::Jpeg, bytes()),
        idle
    );
    assert!(rests(&idle).is_none());

    // The song that plays takes a rested cover over as it is.
    let adopted = memory.insert_cover(&cover("next"), ArtKind::Jpeg, bytes());
    memory.rest(start + ART_REST_AFTER * 3);
    assert!(rests(&adopted).is_some());
    assert!(rests(&memory.adopt(&cover("next")).unwrap()).is_some());
}

#[test]
fn a_cover_that_is_needed_again_stays_and_one_shown_as_playing_too() {
    let memory = MemoryArt::default();
    let start = Instant::now();
    let source = |n: usize| format!("https://i1.sndcdn.com/{n}.jpg");
    let paths: Vec<String> = (0..20)
        .map(|n| memory.insert(&source(n), ArtKind::Jpeg, vec![1]))
        .collect();
    // Two old songs play again, so they are the newest now.
    assert_eq!(memory.adopt(&source(0)), Some(paths[0].clone()));
    let again = memory.insert(&source(1), ArtKind::Jpeg, vec![1]);
    assert_eq!(again, paths[1]);
    let listed = memory.insert_cover(&source(99), ArtKind::Jpeg, vec![1]);
    memory.rest(start + ART_REST_AFTER * 2);
    assert!(memory.has_bytes(&paths[0]) && memory.has_bytes(&paths[1]));
    assert!(!memory.has_bytes(&paths[2]) && !memory.has_bytes(&listed));
    assert!(memory.holds(&listed));
}

#[test]
fn the_covers_of_an_add_on_that_went_are_never_downloaded_again() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    fn counting() -> Download {
        Box::new(|_| {
            ASKED.fetch_add(1, Ordering::SeqCst);
            Some((ArtKind::Jpeg, b"again".to_vec()))
        })
    }
    let memory = Arc::new(MemoryArt::default());
    let add = |addon: &str, name: &str| {
        let source = format!("https://i1.sndcdn.com/{name}.jpg");
        memory.insert_from(addon, &source, ArtKind::Jpeg, b"first".to_vec())
    };
    let (resting, other) = (add("spotify", "resting"), add("soundcloud", "other"));
    memory.rest(Instant::now() + ART_REST_AFTER * 2);
    let held = add("spotify", "held");
    let playing = memory.adopt("https://i1.sndcdn.com/held.jpg").unwrap();
    memory.let_go("spotify", true);
    assert!(!memory.holds(&resting) && memory.holds(&other));
    let late = add("spotify", "late");
    // What is in memory stays there, as nothing could bring it back.
    memory.rest(Instant::now() + ART_REST_AFTER * 4);
    assert!(
        [&held, &playing, &late]
            .iter()
            .all(|path| memory.has_bytes(path))
    );
    // On again, its new covers rest and come back like any other.
    memory.welcome("spotify");
    let new = add("spotify", "new");
    memory.rest(Instant::now() + ART_REST_AFTER * 6);
    assert!(memory.holds(&new) && !memory.has_bytes(&new));

    let sources = ArtSources::new(Arc::new(ArtMap::default()), Arc::clone(&memory));
    let reader =
        ArtReader::spawn_with(Arc::new(sources), |_| None, Duration::ZERO, counting).unwrap();
    let ask = |path: &str| {
        let (tx, rx) = mpsc::channel();
        reader.submit("GET", &url(hex_of(path), "jpg"), move |served| {
            let _ = tx.send(served.map(|art| art.bytes));
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    };
    assert_eq!(ask(&resting), None);
    assert_eq!(ask(&held), Some(b"first".to_vec()));
    assert_eq!(ASKED.load(Ordering::SeqCst), 0);
    assert_eq!(ask(&other), Some(b"again".to_vec()));
    assert_eq!(ASKED.load(Ordering::SeqCst), 1);
}

#[test]
fn covers_that_arrive_at_the_same_time_all_keep_their_add_on() {
    let memory = MemoryArt::default();
    thread::scope(|scope| {
        for thread in 0..4 {
            let memory = &memory;
            scope.spawn(move || {
                for n in 0..100 {
                    let source = format!("https://i.scdn.co/image/{thread}-{n}");
                    memory.insert_from("spotify", &source, ArtKind::Jpeg, vec![1]);
                }
            });
        }
    });
    assert_eq!(memory.len(), 400);
    memory.rest(Instant::now() + ART_REST_AFTER * 2);
    memory.let_go("spotify", true);
    assert_eq!(memory.len(), 0);
}

#[test]
fn nothing_rests_at_once_when_the_pc_wakes_up() {
    let memory = Arc::new(MemoryArt::default());
    let sources = ArtSources::new(Arc::new(ArtMap::default()), Arc::clone(&memory));
    let path = memory.insert_cover("https://i1.sndcdn.com/a.jpg", ArtKind::Jpeg, vec![1]);
    let now = Instant::now() + ART_REST_AFTER;
    assert_eq!(look(&sources, None, now), None);
    let soon = Some(now + Duration::from_secs(5));
    assert_eq!(look(&sources, soon, now), soon);
    // Eight hours late: the PC slept.
    let woke = now + Duration::from_secs(8 * 3600);
    let due = look(&sources, Some(now), woke);
    assert_eq!(due, Some(woke + ART_REST_AFTER));
    assert!(memory.has_bytes(&path));
    // Nobody asked for it in the ten minutes after that.
    assert_eq!(look(&sources, due, woke + ART_REST_AFTER), None);
    assert!(!memory.has_bytes(&path) && memory.holds(&path));
}

#[test]
fn a_sign_out_forgets_the_rested_covers_of_the_account() {
    let memory = MemoryArt::default();
    let source = "https://is1-ssl.mzstatic.com/a.jpg";
    let path = memory.insert_thumb(source, ArtKind::Jpeg, vec![1]);
    let (key, kind) = parse_path(&path).unwrap();
    memory.rest(Instant::now() + ART_REST_AFTER * 2);
    assert_eq!(
        memory.rested(&key, kind),
        None,
        "nothing could get it again"
    );
    memory.get_apple_with(from_the_web);
    memory.rest(Instant::now() + ART_REST_AFTER * 4);
    assert!(memory.rested(&key, kind).unwrap().apple);
    memory.clear_thumbs();
    assert!(memory.rested(&key, kind).is_none());
    // A download that was running comes too late.
    memory.wake(&key, kind, &[1]);
    assert_eq!(memory.held_bytes(), 0);
}

#[test]
fn a_rested_cover_comes_back_under_its_path_while_the_others_do_not_wait() {
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    fn slow() -> Download {
        Box::new(|rested| {
            ASKED.fetch_add(1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(300));
            let png = rested.address.ends_with("changed.jpg");
            let kind = if png { ArtKind::Png } else { ArtKind::Jpeg };
            (!rested.address.ends_with("gone.jpg")).then(|| (kind, b"again".to_vec()))
        })
    }
    let memory = Arc::new(MemoryArt::default());
    let add = |name: &str| {
        let source = format!("https://i1.sndcdn.com/{name}.jpg");
        memory.insert_cover(&source, ArtKind::Jpeg, b"first".to_vec())
    };
    let (idle, gone, changed) = (add("idle"), add("gone"), add("changed"));
    memory.rest(Instant::now() + ART_REST_AFTER * 2);
    let held = add("held");
    let sources = ArtSources::new(Arc::new(ArtMap::default()), Arc::clone(&memory));
    let reader = ArtReader::spawn_with(Arc::new(sources), |_| None, Duration::ZERO, slow).unwrap();
    let (tx, rx) = mpsc::channel();
    let ask = |path: &str| {
        let (tx, name) = (tx.clone(), path.to_owned());
        reader.submit("GET", &url(hex_of(path), "jpg"), move |served| {
            let _ = tx.send((name, served.map(|art| (art.bytes, art.headers[0].1))));
        });
    };
    let answer = || rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let again = Some((b"again".to_vec(), "image/jpeg"));

    ask(&idle);
    ask(&held);
    assert_eq!(answer(), (held, Some((b"first".to_vec(), "image/jpeg"))));
    assert_eq!(answer(), (idle.clone(), again.clone()));
    ask(&idle);
    assert_eq!(answer(), (idle, again));
    assert_eq!(ASKED.load(Ordering::SeqCst), 1, "it is held again");

    ask(&gone);
    assert_eq!(answer(), (gone, None));
    // The path names the type, so a picture of another one is not sent under it.
    ask(&changed);
    assert_eq!(answer(), (changed, None));
}

#[test]
fn a_rested_cover_is_only_asked_for_on_the_picture_servers() {
    for address in [
        "https://evil.test/a.jpg",
        "https://mzstatic.com.evil.test/a",
    ] {
        let rested = Rested {
            address: address.to_owned(),
            apple: false,
            large: false,
        };
        assert_eq!(from_the_web()(&rested), None);
    }
}

#[test]
fn the_main_and_shared_cover_lists_enforce_count_and_byte_budgets_separately() {
    assert_eq!(MEMORY_ART_CAP, 64);
    assert_eq!(MEMORY_ART_MAX_BYTES, 16 * 1024 * 1024);
    assert_eq!(THUMB_ART_CAP, 640);
    assert_eq!(THUMB_ART_MAX_BYTES, 32 * 1024 * 1024);
    let memory = MemoryArt::default();
    // Main list: 16 MiB total. Three 6 MiB images evict the oldest, leaving two.
    let six_mib = vec![1u8; 6 * 1024 * 1024];
    for n in 0..3 {
        memory.insert(
            &format!("https://is1.mzstatic.com/main-{n}.jpg"),
            ArtKind::Jpeg,
            six_mib.clone(),
        );
    }
    assert_eq!(memory.len(), 2);
    assert_eq!(
        memory.find_source("https://is1.mzstatic.com/main-0.jpg"),
        None
    );
    assert!(
        memory
            .find_source("https://is1.mzstatic.com/main-1.jpg")
            .is_some()
    );
    assert!(
        memory
            .find_source("https://is1.mzstatic.com/main-2.jpg")
            .is_some()
    );

    // Cover list: 32 MiB total. Three 12 MiB covers evict the oldest cover, without touching the main list.
    let twelve_mib = vec![2u8; 12 * 1024 * 1024];
    for n in 0..3 {
        memory.insert_thumb(
            &format!("https://is1.mzstatic.com/cover-{n}.jpg"),
            ArtKind::Jpeg,
            twelve_mib.clone(),
        );
    }
    assert_eq!(
        memory.find_source("https://is1.mzstatic.com/cover-0.jpg"),
        None
    );
    assert!(
        memory
            .find_source("https://is1.mzstatic.com/cover-1.jpg")
            .is_some()
    );
    assert!(
        memory
            .find_source("https://is1.mzstatic.com/cover-2.jpg")
            .is_some()
    );
    assert!(
        memory
            .find_source("https://is1.mzstatic.com/main-2.jpg")
            .is_some()
    );

    // Count caps still hold under the byte caps.
    let covers_before = memory.len();
    for n in 3..3 + THUMB_ART_CAP {
        memory.insert_thumb(
            &format!("https://is1.mzstatic.com/small-{n}.jpg"),
            ArtKind::Jpeg,
            vec![1],
        );
    }
    assert_eq!(
        memory.len(),
        covers_before - 2 + THUMB_ART_CAP,
        "the two larger covers left as the small ones filled the cap"
    );
    let main_before = memory.len();
    for n in 0..MEMORY_ART_CAP {
        memory.insert(
            &format!("https://is1.mzstatic.com/main-small-{n}.jpg"),
            ArtKind::Jpeg,
            vec![1],
        );
    }
    assert_eq!(
        memory.len(),
        main_before - 2 + MEMORY_ART_CAP,
        "the main count cap evicted the two earlier images, not the cover list"
    );
}

#[test]
fn artwork_fetches_started_before_clear_thumbs_cannot_insert_after_the_purge() {
    let memory = MemoryArt::default();
    let old_epoch = memory.epoch();
    let old = memory
        .insert_thumb_at(
            old_epoch,
            "https://is1.mzstatic.com/old-cover.jpg",
            ArtKind::Jpeg,
            b"old".to_vec(),
        )
        .expect("current epoch inserts");
    assert!(old.starts_with("/art/"));
    assert!(
        memory
            .find_source("https://is1.mzstatic.com/old-cover.jpg")
            .is_some()
    );
    memory.clear_thumbs();
    assert!(memory.is_empty());
    assert_ne!(memory.epoch(), old_epoch);
    assert_eq!(
        memory.insert_thumb_at(
            old_epoch,
            "https://is1.mzstatic.com/old-cover.jpg",
            ArtKind::Jpeg,
            b"old".to_vec(),
        ),
        None,
        "a cover fetch from before the purge cannot repopulate the shared list"
    );
    assert_eq!(
        memory.insert_at(
            old_epoch,
            "https://is1.mzstatic.com/old-playing.jpg",
            ArtKind::Jpeg,
            b"old".to_vec(),
        ),
        None,
        "a playing fetch from before the purge cannot repopulate the main list"
    );
    assert!(memory.is_empty());
    let fresh_epoch = memory.epoch();
    let fresh = memory
        .insert_thumb_at(
            fresh_epoch,
            "https://is1.mzstatic.com/new-cover.jpg",
            ArtKind::Jpeg,
            b"new".to_vec(),
        )
        .expect("new epoch inserts");
    assert!(fresh.starts_with("/art/"));
    assert_eq!(
        memory.find_source("https://is1.mzstatic.com/new-cover.jpg"),
        Some(fresh)
    );
    assert!(
        memory
            .find_source("https://is1.mzstatic.com/old-cover.jpg")
            .is_none()
    );
}

#[test]
fn clearing_shared_covers_keeps_the_main_list() {
    let memory = Arc::new(MemoryArt::default());
    let sources = ArtSources::new(Arc::new(ArtMap::default()), Arc::clone(&memory));
    let main = memory.insert(
        "https://is1.mzstatic.com/playing.jpg",
        ArtKind::Jpeg,
        b"playing".to_vec(),
    );
    let browse_cover = memory.insert_thumb(
        "https://is1.mzstatic.com/browse-1.jpg",
        ArtKind::Jpeg,
        b"browse".to_vec(),
    );
    let other_cover = memory.insert_thumb(
        "https://is1.mzstatic.com/search-1.jpg",
        ArtKind::Jpeg,
        b"search".to_vec(),
    );
    let uri = |route: &str| format!("banana://localhost{route}");
    assert!(serve_art(&sources, "GET", &uri(&browse_cover)).is_some());
    assert!(serve_art(&sources, "GET", &uri(&other_cover)).is_some());
    memory.clear_thumbs();
    assert!(serve_art(&sources, "GET", &uri(&browse_cover)).is_none());
    assert!(serve_art(&sources, "GET", &uri(&other_cover)).is_none());
    assert!(serve_art(&sources, "GET", &uri(&main)).is_some());
    assert_eq!(
        memory.find_source("https://is1.mzstatic.com/browse-1.jpg"),
        None
    );
    assert_eq!(
        memory.find_source("https://is1.mzstatic.com/search-1.jpg"),
        None
    );
    assert_eq!(
        memory.find_source("https://is1.mzstatic.com/playing.jpg"),
        Some(main)
    );
    assert_eq!(memory.len(), 1);
}

#[test]
fn adopting_a_cover_keeps_the_cover_copy_and_respects_the_main_byte_budget() {
    let memory = MemoryArt::default();
    let six_mib = |fill: u8| vec![fill; 6 * 1024 * 1024];
    // Two main images fit (12 MiB of 16 MiB).
    memory.insert("https://is1.mzstatic.com/a.jpg", ArtKind::Jpeg, six_mib(1));
    memory.insert("https://is1.mzstatic.com/b.jpg", ArtKind::Jpeg, six_mib(2));
    let shared = "https://is1.mzstatic.com/shared.jpg";
    let cover = memory.insert_thumb(shared, ArtKind::Jpeg, six_mib(3));
    assert_eq!(memory.find_source(shared), Some(cover.clone()));
    // Adopting adds a 6 MiB main copy: 12 + 6 > 16 evicts the oldest main image, not the cover.
    let adopted = memory.adopt(shared).expect("adopted");
    assert_ne!(adopted, cover);
    assert_eq!(memory.find_source("https://is1.mzstatic.com/a.jpg"), None);
    assert!(
        memory
            .find_source("https://is1.mzstatic.com/b.jpg")
            .is_some()
    );
    assert_eq!(memory.find_source(shared), Some(adopted.clone()));
    assert_eq!(memory.len(), 3, "two main images and the kept cover copy");
    // A held oversized image is judged by the single cover byte rule.
    memory.insert(
        "https://is1.mzstatic.com/big-cover.jpg",
        ArtKind::Jpeg,
        vec![4u8; 256 * 1024 + 1],
    );
    assert_eq!(
        memory.held_within("https://is1.mzstatic.com/big-cover.jpg", 256 * 1024),
        Held::TooBig
    );
    memory.insert(
        "https://is1.mzstatic.com/small-cover.jpg",
        ArtKind::Jpeg,
        vec![4u8; 256 * 1024],
    );
    assert!(matches!(
        memory.held_within("https://is1.mzstatic.com/small-cover.jpg", 256 * 1024),
        Held::Path(_)
    ));
}

#[test]
fn a_held_image_is_found_by_its_source_and_a_thumbnail_can_be_adopted_into_the_main_list() {
    let memory = MemoryArt::default();
    let source = "https://is1.mzstatic.com/shared.png";
    assert_eq!(memory.find_source(source), None);
    assert_eq!(memory.adopt(source), None, "nothing held, nothing adopted");
    let thumb = memory.insert_thumb(source, ArtKind::Png, b"png".to_vec());
    assert_eq!(memory.find_source(source), Some(thumb.clone()));
    // Adopting copies the bytes into the main list under a new key; the thumbnail stays where it is.
    let adopted = memory.adopt(source).expect("adopted");
    assert_ne!(adopted, thumb);
    assert!(adopted.ends_with(".png"));
    assert_eq!(memory.len(), 2);
    assert_eq!(
        memory.adopt(source),
        Some(adopted.clone()),
        "adopting twice adds nothing"
    );
    assert_eq!(memory.len(), 2);
    // Pushing every thumbnail out leaves the adopted copy.
    for n in 0..THUMB_ART_CAP {
        memory.insert_thumb(
            &format!("https://is1.mzstatic.com/u{n}.png"),
            ArtKind::Png,
            vec![1],
        );
    }
    assert_eq!(memory.find_source(source), Some(adopted));
    // An image already in the main list is not copied into the thumbnail list.
    let main = memory.insert(
        "https://is1.mzstatic.com/main.png",
        ArtKind::Png,
        b"m".to_vec(),
    );
    assert_eq!(
        memory.insert_thumb(
            "https://is1.mzstatic.com/main.png",
            ArtKind::Png,
            b"m".to_vec()
        ),
        main
    );
}

/// The address a shown cover came from is kept beside it, so a large cover can be derived for exactly that path; a path
/// that is not held, or not a route path, has none.
#[test]
fn a_shown_cover_remembers_the_address_it_came_from() {
    let memory = MemoryArt::default();
    let origin = "https://is1-ssl.mzstatic.com/image/thumb/a/b/300x300bb.jpg";
    let thumb = memory.insert_thumb("cover-key", ArtKind::Jpeg, b"t".to_vec());
    assert_eq!(memory.origin_of(&thumb), None);
    memory.set_origin(&thumb, origin);
    assert_eq!(memory.origin_of(&thumb).as_deref(), Some(origin));
    // The first address stays: a second source for the same image does not replace it.
    memory.set_origin(
        &thumb,
        "https://is1-ssl.mzstatic.com/image/thumb/c/d/300x300bb.jpg",
    );
    assert_eq!(memory.origin_of(&thumb).as_deref(), Some(origin));
    // Adopting the cover into the main list keeps its address.
    let adopted = memory.adopt("cover-key").expect("adopted");
    assert_eq!(memory.origin_of(&adopted).as_deref(), Some(origin));
    let main = memory.insert("playing", ArtKind::Png, b"p".to_vec());
    memory.set_origin(&main, origin);
    assert_eq!(memory.origin_of(&main).as_deref(), Some(origin));
    for bad in [
        "/art/0123456789abcdef0123456789abcdef.jpg",
        "/art/../x.jpg",
        origin,
        "",
    ] {
        memory.set_origin(bad, origin);
        assert_eq!(memory.origin_of(bad), None, "{bad:?}");
    }
    // Once the cover list is cleared, its address goes with it.
    memory.clear_thumbs();
    assert_eq!(memory.origin_of(&thumb), None);
}

/// An Apple image answers with the address it came from and never with its store key; a SoundCloud one is kept under its
/// address.
#[test]
fn an_image_knows_its_web_address_only_while_it_is_held() {
    let memory = MemoryArt::default();
    let address = "https://i1.sndcdn.com/artworks-a-t500x500.jpg";
    let soundcloud = memory.insert(address, ArtKind::Jpeg, b"s".to_vec());
    assert_eq!(memory.address_of(&soundcloud).as_deref(), Some(address));
    let apple = memory
        .insert_at(memory.epoch(), "store-key", ArtKind::Jpeg, b"a".to_vec())
        .expect("held");
    assert_eq!(memory.address_of(&apple), None);
    let origin = "https://is1-ssl.mzstatic.com/image/thumb/a/b/300x300bb.jpg";
    memory.set_origin(&apple, origin);
    assert_eq!(memory.address_of(&apple).as_deref(), Some(origin));
    memory.clear_thumbs();
    assert_eq!(memory.address_of(&apple), None);
    assert_eq!(memory.address_of("C:\\Music\\cover.jpg"), None);
}

/// High-resolution covers live in a list of their own: bounded by count and bytes, served on the same route, never pushing
/// out a thumbnail or the playing art, cleared with the account, and refused for an epoch that has passed.
#[test]
fn high_resolution_covers_are_bounded_apart_and_go_with_the_account() {
    assert_eq!(HIRES_ART_CAP, 4);
    assert_eq!(HIRES_ART_MAX_BYTES, 64 * 1024 * 1024);
    let memory = Arc::new(MemoryArt::default());
    let sources = ArtSources::new(Arc::new(ArtMap::default()), Arc::clone(&memory));
    let playing = memory.insert("playing", ArtKind::Jpeg, b"playing".to_vec());
    let thumb = memory.insert_thumb("thumb", ArtKind::Jpeg, b"thumb".to_vec());
    let epoch = memory.epoch();
    let first = memory
        .insert_hires(epoch, "hi-0", ArtKind::Jpeg, b"large".to_vec())
        .expect("stored");
    assert_eq!(
        memory.insert_hires(epoch, "hi-0", ArtKind::Jpeg, b"again".to_vec()),
        Some(first.clone()),
        "the same source keeps its key"
    );
    assert_eq!(memory.find_hires("hi-0"), Some(first.clone()));
    assert_eq!(
        memory.find_hires("thumb"),
        None,
        "the thumbnail list is not searched"
    );
    assert_eq!(
        memory.find_source("hi-0"),
        None,
        "nor is the large list searched for thumbnails"
    );
    let served = serve_art(&sources, "GET", &url(hex_of(&first), "jpg")).expect("served");
    assert_eq!(served.bytes, b"large");
    // The count bound: the oldest large cover leaves first, the others stay.
    for n in 1..=HIRES_ART_CAP {
        memory.insert_hires(epoch, &format!("hi-{n}"), ArtKind::Png, vec![1]);
    }
    assert_eq!(memory.find_hires("hi-0"), None);
    assert!(serve_art(&sources, "GET", &url(hex_of(&first), "jpg")).is_none());
    assert_eq!(memory.len(), 2 + HIRES_ART_CAP);
    // The byte bound: three large covers of a third of the budget and more cannot all stay.
    let big = HIRES_ART_MAX_BYTES / 3 + 1;
    for n in 0..3 {
        memory.insert_hires(epoch, &format!("big-{n}"), ArtKind::Jpeg, vec![0; big]);
    }
    assert_eq!(memory.find_hires("big-0"), None);
    assert!(memory.find_hires("big-1").is_some() && memory.find_hires("big-2").is_some());
    // Neither bound touched the thumbnail or the playing art.
    assert!(serve_art(&sources, "GET", &url(hex_of(&thumb), "jpg")).is_some());
    assert!(serve_art(&sources, "GET", &url(hex_of(&playing), "jpg")).is_some());
    // A run of thumbnails does not push out a large cover either.
    for n in 0..THUMB_ART_CAP + 5 {
        memory.insert_thumb(&format!("t{n}"), ArtKind::Jpeg, vec![1]);
    }
    assert!(memory.find_hires("big-2").is_some());
    // The account goes: large covers go with the thumbnails, and a download from before cannot come back.
    memory.clear_thumbs();
    assert_eq!(memory.find_hires("big-2"), None);
    assert_eq!(
        memory.insert_hires(epoch, "late", ArtKind::Jpeg, b"late".to_vec()),
        None
    );
    assert_eq!(memory.find_hires("late"), None);
    assert!(
        memory
            .insert_hires(memory.epoch(), "fresh", ArtKind::Jpeg, b"f".to_vec())
            .is_some()
    );
    assert!(serve_art(&sources, "GET", &url(hex_of(&playing), "jpg")).is_some());
}

// ---------- leases, and what goes with the Apple account ----------

fn cover_source(name: &str, n: usize) -> String {
    format!("is1.mzstatic.com/image/thumb/{name}-{n}/{{w}}x{{h}}bb.jpg")
}

#[test]
fn leased_covers_survive_a_run_of_cold_ones_and_go_like_any_other_once_released() {
    let memory = MemoryArt::default();
    let queue: Vec<String> = (0..26).map(|n| cover_source("queue", n)).collect();
    let visible: Vec<String> = (0..80).map(|n| cover_source("visible", n)).collect();
    for source in queue.iter().chain(&visible) {
        // A lease may come before the bytes do.
        memory.lease(source);
        memory.insert_thumb(source, ArtKind::Jpeg, vec![1]);
    }
    let room = THUMB_ART_CAP - queue.len() - visible.len();
    for n in 0..THUMB_ART_CAP + 60 {
        memory.insert_thumb(&cover_source("cold", n), ArtKind::Jpeg, vec![2]);
    }
    let lost = queue
        .iter()
        .chain(&visible)
        .filter(|source| memory.find_source(source).is_none())
        .count();
    assert_eq!(lost, 0, "no leased cover was pushed out");
    assert_eq!(memory.len(), THUMB_ART_CAP);
    let newest_gone = THUMB_ART_CAP + 60 - room - 1;
    assert!(
        memory
            .find_source(&cover_source("cold", newest_gone))
            .is_none()
    );
    assert!(
        memory
            .find_source(&cover_source("cold", newest_gone + 1))
            .is_some(),
        "cold covers leave oldest first"
    );
    // Two consumers: the first release changes nothing, the second makes it an ordinary, and the oldest, cover.
    memory.lease(&queue[0]);
    memory.release(&queue[0]);
    memory.insert_thumb(&cover_source("late", 0), ArtKind::Jpeg, vec![3]);
    assert!(memory.find_source(&queue[0]).is_some());
    memory.release(&queue[0]);
    memory.insert_thumb(&cover_source("late", 1), ArtKind::Jpeg, vec![3]);
    assert!(memory.find_source(&queue[0]).is_none());
    assert!(memory.find_source(&queue[1]).is_some());
}

#[test]
fn leases_never_lift_the_memory_caps_and_hold_in_the_main_list_and_for_small_covers_too() {
    let memory = MemoryArt::default();
    // 256 KiB each: 128 fill the 32 MiB cover list. All of them leased, the oldest still goes.
    for n in 0..140 {
        let source = cover_source("big", n);
        memory.lease(&source);
        memory.insert_thumb(&source, ArtKind::Jpeg, vec![1; 256 * 1024]);
    }
    assert_eq!(memory.len(), 128);
    assert!(memory.held_bytes() <= THUMB_ART_MAX_BYTES);
    assert!(memory.find_source(&cover_source("big", 11)).is_none());
    assert!(memory.find_source(&cover_source("big", 12)).is_some());

    let memory = MemoryArt::default();
    memory.lease("playing");
    memory.insert("playing", ArtKind::Jpeg, vec![1]);
    memory.lease("tiny");
    let tiny = format!("tiny{SMALL_COVER_SUFFIX}");
    memory.insert_thumb(&tiny, ArtKind::Jpeg, vec![1]);
    for n in 0..THUMB_ART_CAP + 5 {
        memory.insert(&format!("main-{n}"), ArtKind::Jpeg, vec![1]);
        memory.insert_thumb(&format!("thumb-{n}"), ArtKind::Jpeg, vec![1]);
    }
    assert!(memory.find_source("playing").is_some());
    assert!(memory.find_source(&tiny).is_some());
}

#[test]
fn an_account_reset_purges_apple_images_from_the_main_list_and_keeps_soundcloud_ones() {
    let memory = MemoryArt::default();
    let epoch = memory.epoch();
    let soundcloud = memory.insert("https://i1.sndcdn.com/a.jpg", ArtKind::Jpeg, vec![1; 10]);
    memory
        .insert_thumb_at(epoch, "adopted", ArtKind::Jpeg, vec![2; 100])
        .expect("held");
    let adopted = memory.adopt("adopted").expect("adopted");
    let playing = memory
        .insert_at(epoch, "playing", ArtKind::Jpeg, vec![3; 1000])
        .expect("held");
    memory.lease("playing");
    assert_eq!(
        memory.held_bytes(),
        1110,
        "adopted bytes are shared, and count once"
    );
    memory.clear_thumbs();
    assert!(
        !memory.holds(&adopted),
        "a cover copied for the playing song goes too"
    );
    assert!(!memory.holds(&playing));
    assert!(memory.holds(&soundcloud));
    assert_eq!(memory.len(), 1);
    assert_eq!(
        memory.insert_at(epoch, "playing", ArtKind::Jpeg, vec![3]),
        None
    );
    // The lease went with the account: the same source is an ordinary image for the next one.
    memory.insert_thumb("playing", ArtKind::Jpeg, vec![4]);
    for n in 0..THUMB_ART_CAP {
        memory.insert_thumb(&format!("next-{n}"), ArtKind::Jpeg, vec![1]);
    }
    assert!(memory.find_source("playing").is_none());
}

#[test]
fn the_motion_header_holds_one_still_and_one_clip_until_it_is_dropped() {
    let memory = Arc::new(MemoryArt::default());
    let sources = ArtSources::new(Arc::new(ArtMap::default()), Arc::clone(&memory));
    let first = memory.begin_motion();
    let still = memory
        .put_motion_still(first, ArtKind::Jpeg, vec![1; 4])
        .expect("held");
    let video = memory.put_motion_clip(first, vec![2; 8]).expect("held");
    let (still_key, kind) = parse_path(&still).expect("an art path");
    assert_eq!(
        sources.bytes(&still_key, kind).as_deref(),
        Some(&[1; 4][..])
    );
    let uri = format!("banana://localhost{video}");
    let key = match_media_request("GET", &uri).expect("a media address");
    assert_eq!(sources.clip(&key).as_deref(), Some(&[2; 8][..]));
    for bad in [
        format!("{uri}?x"),
        format!("{uri}/.."),
        uri.replace(".mp4", ".jpg"),
        uri.replace("/media/", "/art/"),
    ] {
        assert_eq!(match_media_request("GET", &bad), None, "{bad}");
    }
    assert_eq!(match_media_request("HEAD", &uri), None);

    // The next header drops this one, and a late download of it stores nothing.
    let second = memory.begin_motion();
    assert!(!memory.motion_wanted(first) && memory.motion_wanted(second));
    assert_eq!(sources.clip(&key), None);
    assert_eq!(sources.bytes(&still_key, kind), None);
    assert_eq!(memory.put_motion_clip(first, vec![3]), None);
    assert_eq!(memory.put_motion_still(first, ArtKind::Jpeg, vec![3]), None);

    // An account reset drops it too.
    memory.put_motion_clip(second, vec![4]).expect("held");
    memory.clear_thumbs();
    assert!(!memory.motion_wanted(second));
}

#[test]
fn a_clip_is_served_whole_or_one_range_at_a_time() {
    let clip: Vec<u8> = (0..10).collect();
    let whole = serve_clip(&clip, None);
    assert_eq!(
        (whole.status, whole.range, whole.bytes),
        (200, None, clip.clone())
    );
    for (asked, range, bytes) in [
        ("bytes=0-", "bytes 0-9/10", &clip[..]),
        ("bytes=2-4", "bytes 2-4/10", &clip[2..=4]),
        ("bytes=8-99", "bytes 8-9/10", &clip[8..]),
        ("bytes=-3", "bytes 7-9/10", &clip[7..]),
    ] {
        let part = serve_clip(&clip, Some(asked));
        assert_eq!(part.status, 206, "{asked}");
        assert_eq!(part.range.as_deref(), Some(range), "{asked}");
        assert_eq!(part.bytes, bytes, "{asked}");
    }
    for asked in [
        "bytes=10-",
        "bytes=5-2",
        "bytes=-0",
        "bytes=0-1,4-5",
        "items=0-1",
        "bytes=a-",
    ] {
        let refused = serve_clip(&clip, Some(asked));
        assert_eq!(
            (refused.status, refused.range.as_deref()),
            (416, Some("bytes */10")),
            "{asked}"
        );
        assert!(refused.bytes.is_empty());
    }
    let long = vec![7; MAX_RANGE_BYTES + 5];
    assert_eq!(
        serve_clip(&long, Some("bytes=0-")).bytes.len(),
        MAX_RANGE_BYTES
    );
}
