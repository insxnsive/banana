//! The look service against stand-ins of Apple's page, catalog and picture hosts. All names and songs are made up, except
//! in the live check at the end, which is ignored unless asked for and needs no account.

use super::*;
use crate::tests::PATIENCE;
use banana_apple::art::ArtError;
use banana_ipc::LookSong;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

const SPOTIFY: &str = "spotify:artist:00FQb4jTyendYWaN8pK0wa";
const BANNER: &str = "https://is1-ssl.mzstatic.com/image/thumb/Banner/{w}x{h}bb.jpg";
const LOGO: &str = "https://is1-ssl.mzstatic.com/image/thumb/Logo/{w}x{h}bb.jpg";
const STILL: &str = "https://is1-ssl.mzstatic.com/image/thumb/Still/{w}x{h}bb.jpg";
const MASTER: &str = "https://mvod.itunes.apple.com/itunes-assets/x/master.m3u8";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000";

/// A token with 30 days left: one that says it lasts over a year is not taken. The same one in the whole run.
fn token() -> String {
    static EXPIRES: OnceLock<u64> = OnceLock::new();
    let expires = *EXPIRES.get_or_init(|| now_secs() + 30 * 86_400);
    let part = |text: &str| URL_SAFE_NO_PAD.encode(text);
    format!(
        "{}.{}.{}",
        part(r#"{"alg":"ES256","kid":"K"}"#),
        part(&format!(r#"{{"iss":"AMPWebPlay","exp":{expires}}}"#)),
        "s".repeat(40)
    )
}
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

fn song(id: &str, title: &str) -> Value {
    json!({"id": id, "type": "songs", "attributes": {"name": title, "artistName": "x", "durationInMillis": 200_000,
        "playParams": {"id": id, "kind": "song"}}})
}

fn artist(id: &str, name: &str, songs: &[&str], editorial: Value) -> Value {
    let top: Vec<Value> = songs
        .iter()
        .enumerate()
        .map(|(n, title)| song(&format!("{id}{n}"), title))
        .collect();
    let mut attributes = json!({"name": name});
    if let Value::Object(more) = editorial {
        attributes.as_object_mut().unwrap().extend(more);
    }
    json!({"data": [{"id": id, "type": "artists", "attributes": attributes,
        "views": {"top-songs": {"data": top}}}]})
}

/// What a stand-in Apple answers, by address, and every address asked with whether it carried the token.
#[derive(Default)]
struct Apple {
    pages: Arc<Mutex<HashMap<String, Result<String, WebError>>>>,
    asked: Arc<Mutex<Vec<(String, bool)>>>,
    /// How many catalog reads are refused first, as for a token Apple just withdrew.
    refuse: Arc<Mutex<u32>>,
    /// The listener turns the feature off during the next read.
    off: Arc<Mutex<Option<Arc<AtomicU64>>>>,
}

impl AppleWeb for Apple {
    fn get(&self, url: &str, token: Option<&str>, _: u64, _: Duration) -> Result<String, WebError> {
        self.asked
            .lock()
            .unwrap()
            .push((url.to_owned(), token.is_some()));
        if let Some(round) = self.off.lock().unwrap().take() {
            round.fetch_add(1, Ordering::AcqRel);
        }
        if url.starts_with(API) {
            let mut refuse = self.refuse.lock().unwrap();
            if token != Some(token_text().as_str()) || *refuse > 0 {
                *refuse = refuse.saturating_sub(1);
                return Err(WebError::Refused);
            }
        }
        self.pages
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .unwrap_or(Err(WebError::Failed))
    }
}

fn token_text() -> String {
    token()
}

struct Pictures;

impl ArtFetcher for Pictures {
    fn fetch(&self, _: &ArtworkUrl) -> Result<Vec<u8>, ArtError> {
        Ok(PNG.to_vec())
    }
}

fn apple(artists: &[(&str, &str, Value)]) -> Apple {
    let apple = Apple::default();
    apple.pages.lock().unwrap().insert(
        PAGE_URL.into(),
        Ok(r#"<script type="module" src="/assets/index~a.js"></script>"#.into()),
    );
    apple.pages.lock().unwrap().insert(
        "https://music.apple.com/assets/index~a.js".into(),
        Ok(format!(r#"x="{}""#, token())),
    );
    let found: Vec<Value> = artists
        .iter()
        .map(|(id, name, _)| json!({"id": id, "type": "artists", "attributes": {"name": name}}))
        .collect();
    for (id, _, page) in artists {
        apple
            .pages
            .lock()
            .unwrap()
            .insert(artist_url(id), Ok(page.to_string()));
    }
    let names: Vec<&str> = artists.iter().map(|(_, name, _)| *name).collect();
    for name in names {
        apple.pages.lock().unwrap().insert(
            format!(
                "{API}/us/search?term={}&types=artists&limit=5",
                encode(name)
            ),
            Ok(json!({"results": {"artists": {"data": found}}}).to_string()),
        );
    }
    apple
}

fn ask(
    source: LookSource,
    artist: &str,
    name: &str,
    songs: &[&str],
    verified: bool,
) -> ArtistLookAsk {
    ArtistLookAsk {
        source,
        artist: artist.into(),
        name: name.into(),
        songs: songs
            .iter()
            .map(|title| LookSong {
                title: (*title).into(),
                duration_ms: Some(200_000),
            })
            .collect(),
        verified,
    }
}

struct Run {
    worker: Worker,
    art: Arc<MemoryArt>,
    sent: Arc<Mutex<Vec<Outbound>>>,
    asked: Arc<Mutex<Vec<(String, bool)>>>,
}

fn run(apple: Apple) -> Run {
    let sent = Arc::new(Mutex::new(Vec::new()));
    let asked = Arc::clone(&apple.asked);
    let art = Arc::new(MemoryArt::default());
    let out = {
        let sent = Arc::clone(&sent);
        Arc::new(move |message: Outbound| {
            sent.lock().unwrap().push(message);
            true
        })
    };
    Run {
        worker: Worker::new(Box::new(apple), Arc::new(Pictures), Arc::clone(&art), out),
        art,
        sent,
        asked,
    }
}

impl Run {
    fn look(&mut self, request: u32, ask: ArtistLookAsk) -> (Option<String>, Option<String>, bool) {
        self.worker.handle(ArtistLookRequest::Look { request, ask });
        match self.sent.lock().unwrap().pop() {
            Some(Outbound::ArtistLook {
                request: answered,
                banner,
                logo,
                motion,
            }) if answered == request => (banner, logo, motion),
            other => panic!("one look for {request}, got {other:?}"),
        }
    }
}

const SONGS: [&str; 3] = ["Made Up One", "Made Up Two", "Made Up Three"];

#[test]
fn a_matched_artist_gets_apple_s_logo_and_banner_and_a_second_visit_asks_nothing() {
    let page = artist(
        "101",
        "Made Up Band",
        &SONGS,
        json!({"editorialArtwork": {"bannerUber": {"url": BANNER}, "musicContentColorLogoTrimmed": {"url": LOGO}}}),
    );
    let mut run = run(apple(&[("101", "Made Up Band", page)]));
    let (banner, logo, motion) = run.look(
        1,
        ask(
            LookSource::Spotify,
            SPOTIFY,
            "Made Up Band",
            &SONGS[..2],
            false,
        ),
    );
    assert!(banner.is_some_and(|p| p.starts_with("/art/")));
    assert!(logo.is_some_and(|p| p.starts_with("/art/")));
    assert!(!motion);
    let asked = run.asked.lock().unwrap().clone();
    // The page and its script without the token, the catalog only with it.
    assert_eq!(asked[0], (PAGE_URL.to_owned(), false));
    assert!(
        asked
            .iter()
            .all(|(url, token)| url.starts_with(API) == *token)
    );
    let before = asked.len();
    run.look(
        2,
        ask(
            LookSource::Spotify,
            SPOTIFY,
            "Made Up Band",
            &SONGS[..2],
            false,
        ),
    );
    assert_eq!(run.asked.lock().unwrap().len(), before, "kept in memory");
}

#[test]
fn another_artist_of_the_name_or_a_soundcloud_stranger_gets_nothing() {
    let page = artist(
        "101",
        "Made Up Band",
        &SONGS,
        json!({"editorialArtwork": {"bannerUber": {"url": BANNER}}}),
    );
    let mut run = run(apple(&[("101", "Made Up Band", page)]));
    let other = ask(
        LookSource::Spotify,
        SPOTIFY,
        "Made Up Band",
        &["Their Own Song", "Another"],
        false,
    );
    assert_eq!(run.look(1, other), (None, None, false));
    // An unchecked SoundCloud account with the name and the songs is never matched, and Apple is not even asked.
    let asked = run.asked.lock().unwrap().len();
    let stranger = ask(
        LookSource::SoundCloud,
        "https://soundcloud.com/made-up-fan",
        "Made Up Band",
        &SONGS,
        false,
    );
    assert_eq!(run.look(2, stranger), (None, None, false));
    assert_eq!(run.asked.lock().unwrap().len(), asked);
    let checked = ask(
        LookSource::SoundCloud,
        "https://soundcloud.com/made-up-band",
        "Made Up Band",
        &SONGS,
        true,
    );
    assert!(run.look(3, checked).0.is_some());
}

#[test]
fn a_video_leaves_the_banner_out_and_comes_as_its_still_or_else_the_banner() {
    let editorial = json!({
        "editorialArtwork": {"bannerUber": {"url": BANNER}},
        "editorialVideo": {"motionArtistWide16x9": {"video": MASTER, "previewFrame": {"url": STILL}}}
    });
    let page = artist("101", "Made Up Band", &SONGS, editorial);
    let mut run = run(apple(&[("101", "Made Up Band", page)]));
    let (banner, _, motion) = run.look(
        4,
        ask(LookSource::Spotify, SPOTIFY, "Made Up Band", &SONGS, false),
    );
    assert_eq!((banner, motion), (None, true));
    run.worker.handle(ArtistLookRequest::Motion {
        request: 5,
        look: 4,
        wide: true,
        still_only: true,
    });
    let waited = Instant::now();
    loop {
        if let Some(Outbound::ArtistLookMotion {
            request: 5,
            still,
            video: None,
        }) = run.sent.lock().unwrap().last()
        {
            assert!(still.as_ref().is_some_and(|p| p.starts_with("/art/")));
            break;
        }
        assert!(waited.elapsed() < PATIENCE, "the still comes");
        std::thread::sleep(Duration::from_millis(10));
    }
    // A look nobody answered has no video.
    run.worker.handle(ArtistLookRequest::Motion {
        request: 6,
        look: 99,
        wide: true,
        still_only: false,
    });
    assert!(matches!(
        run.sent.lock().unwrap().last(),
        Some(Outbound::ArtistLookMotion {
            request: 6,
            still: None,
            video: None
        })
    ));
}

#[test]
fn a_refused_token_is_read_again_once_and_a_failed_look_is_asked_again_next_time() {
    let page = artist(
        "101",
        "Made Up Band",
        &SONGS,
        json!({"editorialArtwork": {"bannerUber": {"url": BANNER}}}),
    );
    let apple = apple(&[("101", "Made Up Band", page)]);
    let (pages, refuse) = (Arc::clone(&apple.pages), Arc::clone(&apple.refuse));
    let search = format!("{API}/us/search?term=Made%20Up%20Band&types=artists&limit=5");
    let kept = pages.lock().unwrap().remove(&search).unwrap();
    let mut run = run(apple);
    let look = || ask(LookSource::Spotify, SPOTIFY, "Made Up Band", &SONGS, false);
    assert_eq!(run.look(1, look()), (None, None, false));
    // Apple answers again: the same artist is asked again, not answered from memory.
    pages.lock().unwrap().insert(search, kept);
    *refuse.lock().unwrap() = 1;
    let reads = |run: &Run| {
        run.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|(url, _)| url == PAGE_URL)
            .count()
    };
    assert_eq!(reads(&run), 1);
    assert!(run.look(2, look()).0.is_some());
    // The refused token was read again from Apple's page, once.
    assert_eq!(reads(&run), 2);
}

const NOTHING: (Option<String>, Option<String>, bool) = (None, None, false);

fn band(name: &str) -> ArtistLookAsk {
    ask(LookSource::Spotify, SPOTIFY, name, &SONGS, false)
}

/// Three made-up artists with a banner and a logo each, by id and name.
fn three() -> Apple {
    let page = |id: &str, name: &str| {
        artist(
            id,
            name,
            &SONGS,
            json!({"editorialArtwork": {"bannerUber": {"url": BANNER}, "musicContentColorLogoTrimmed": {"url": LOGO}}}),
        )
    };
    let names = [
        ("101", "Made Up Band"),
        ("102", "Second Band"),
        ("103", "Third Band"),
    ];
    let artists: Vec<_> = names
        .iter()
        .map(|(id, name)| (*id, *name, page(id, name)))
        .collect();
    apple(&artists)
}

fn answers(run: &Run) -> Vec<(u32, bool)> {
    run.sent
        .lock()
        .unwrap()
        .iter()
        .map(|message| match message {
            Outbound::ArtistLook {
                request, banner, ..
            } => (*request, banner.is_some()),
            other => panic!("only looks, got {other:?}"),
        })
        .collect()
}

#[test]
fn turning_it_off_stops_the_look_that_runs_and_the_one_that_waits() {
    let apple = three();
    let off = Arc::clone(&apple.off);
    let mut run = run(apple);
    let (tx, rx) = mpsc::channel();
    let service = ArtistLooks {
        tx,
        round: Arc::clone(&run.worker.round),
    };
    // Off while Apple's page is read: nothing is asked after that.
    *off.lock().unwrap() = Some(Arc::clone(&run.worker.round));
    service.request(ArtistLookRequest::Look {
        request: 1,
        ask: band("Made Up Band"),
    });
    let mut waiting: VecDeque<Asked> = rx.try_iter().collect();
    assert!(run.worker.step(&mut waiting));
    assert_eq!(run.asked.lock().unwrap().len(), 1);
    // Off while a look waits, before the thread has seen it.
    service.request(ArtistLookRequest::Look {
        request: 2,
        ask: band("Second Band"),
    });
    service.request(ArtistLookRequest::Forget);
    waiting.extend(rx.try_iter());
    while !waiting.is_empty() {
        assert!(run.worker.step(&mut waiting));
    }
    assert_eq!(run.asked.lock().unwrap().len(), 1, "Apple is not asked");
    // On again: the same artist is asked for, as nothing was kept.
    service.request(ArtistLookRequest::Look {
        request: 3,
        ask: band("Made Up Band"),
    });
    waiting.extend(rx.try_iter());
    assert!(run.worker.step(&mut waiting));
    assert_eq!(answers(&run), [(1, false), (2, false), (3, true)]);
}

#[test]
fn of_the_looks_that_wait_only_the_newest_is_asked_for() {
    let mut run = run(three());
    let mut waiting: VecDeque<Asked> = [(1, "Made Up Band"), (2, "Second Band"), (3, "Third Band")]
        .map(|(request, name)| {
            let ask = band(name);
            (0, ArtistLookRequest::Look { request, ask })
        })
        .into();
    while !waiting.is_empty() {
        assert!(run.worker.step(&mut waiting));
    }
    assert_eq!(answers(&run), [(1, false), (2, false), (3, true)]);
    let asked = run.asked.lock().unwrap();
    assert!(asked.iter().any(|(url, _)| url.contains("Third%20Band")));
    assert!(
        !asked
            .iter()
            .any(|(url, _)| url.contains("Made%20Up") || url.contains("Second"))
    );
}

#[test]
fn a_token_refused_right_after_it_was_read_is_not_read_again_for_a_while() {
    let apple = three();
    let refuse = Arc::clone(&apple.refuse);
    *refuse.lock().unwrap() = 9;
    let mut run = run(apple);
    assert_eq!(run.look(1, band("Made Up Band")), NOTHING);
    // Apple's page, its script and the one refused search.
    assert_eq!(run.asked.lock().unwrap().len(), 3);
    for (request, name) in [(2, "Second Band"), (3, "Made Up Band")] {
        assert_eq!(run.look(request, band(name)), NOTHING);
    }
    assert_eq!(run.asked.lock().unwrap().len(), 3, "nothing more is read");
    // After the pause it works again.
    *refuse.lock().unwrap() = 0;
    run.worker.tokens.paused_until = Some(Instant::now());
    assert!(run.look(4, band("Made Up Band")).0.is_some());
}

#[test]
fn pictures_that_left_memory_are_downloaded_again() {
    let mut run = run(three());
    let (banner, logo, _) = run.look(1, band("Made Up Band"));
    let (banner, logo) = (banner.unwrap(), logo.unwrap());
    let asked = run.asked.lock().unwrap().len();
    // Held: the same pictures.
    let again = run.look(2, band("Made Up Band"));
    assert_eq!(again, (Some(banner), Some(logo.clone()), false));
    // Other covers push both out.
    for n in 0..crate::art::THUMB_ART_CAP {
        let source = format!("https://covers.test/{n}.jpg");
        run.art
            .insert_cover(&source, ArtKind::Jpeg, vec![0xff, 0xd8, 0xff]);
        run.art
            .insert_hires(run.art.epoch(), &source, ArtKind::Jpeg, vec![0xff]);
    }
    assert!(!run.art.holds(&logo));
    let (banner, logo, _) = run.look(3, band("Made Up Band"));
    assert!(run.art.holds(&logo.unwrap()));
    let url = BANNER.replace("{w}", "2400").replace("{h}", "1350");
    assert_eq!(run.art.find_hires(&url), banner);
    assert!(banner.is_some());
    assert_eq!(
        run.asked.lock().unwrap().len(),
        asked,
        "Apple's catalog is not asked again"
    );
}

#[test]
fn a_look_out_of_time_asks_for_nothing_more() {
    let web = three();
    assert!(read_token(&web, now_secs(), &|| false).is_none());
    assert_eq!(web.asked.lock().unwrap().len(), 1, "the page, no script");
    let mut run = run(three());
    let began = Instant::now().checked_sub(LOOK_BUDGET * 2).unwrap();
    assert!(run.worker.find(&band("Made Up Band"), began).is_err());
    assert!(run.asked.lock().unwrap().is_empty());
}

#[test]
fn forget_drops_every_answer() {
    let page = artist(
        "101",
        "Made Up Band",
        &SONGS,
        json!({"editorialArtwork": {"bannerUber": {"url": BANNER}}}),
    );
    let mut run = run(apple(&[("101", "Made Up Band", page)]));
    run.look(
        1,
        ask(LookSource::Spotify, SPOTIFY, "Made Up Band", &SONGS, false),
    );
    let before = run.asked.lock().unwrap().len();
    run.worker.handle(ArtistLookRequest::Forget);
    run.look(
        2,
        ask(LookSource::Spotify, SPOTIFY, "Made Up Band", &SONGS, false),
    );
    assert!(
        run.asked.lock().unwrap().len() > before,
        "asked again after Forget"
    );
}

/// Titles and lengths in milliseconds, as the page has them.
type Songs = &'static [(&'static str, u32)];

/// The real services, with nobody signed in. Run with `cargo test -p banana-desktop --lib artist_look -- --ignored
/// --nocapture`. Spotify's side is a stand-in with each artist's real name and well-known songs; SoundCloud's checked
/// mark is as SoundCloud's public pages showed it on 24 Dec 2026.
#[test]
#[ignore = "asks the real Apple Music catalog"]
fn live_the_eight_artists_and_a_namesake() {
    use std::io::Write as _;
    let sent = Arc::new(Mutex::new(Vec::new()));
    let out = {
        let sent = Arc::clone(&sent);
        Arc::new(move |message: Outbound| {
            sent.lock().unwrap().push(message);
            true
        })
    };
    let art = Arc::new(MemoryArt::default());
    let mut worker = Worker::new(
        Box::new(HttpAppleWeb::new()),
        Arc::new(HttpFetcher::new()),
        art,
        out,
    );
    let cases: [(LookSource, &str, &str, Songs, bool); 10] = [
        (
            LookSource::Spotify,
            "spotify:artist:00FQb4jTyendYWaN8pK0wa",
            "Lana Del Rey",
            &[
                ("Young And Beautiful", 236_053),
                ("Cinnamon Girl", 300_683),
                ("Summertime Sadness", 265_427),
                ("Video Games", 281_960),
                ("West Coast", 256_760),
            ],
            false,
        ),
        (
            LookSource::Spotify,
            "spotify:artist:7FNnA9vBm6EKceENgCGRMb",
            "Anitta",
            &[
                ("Downtown", 193_456),
                ("Gata Only (Remix)", 230_513),
                ("BELLAKEO", 197_333),
                ("Envolver", 193_805),
                ("Sal Grosso", 151_596),
            ],
            false,
        ),
        (
            LookSource::Spotify,
            "spotify:artist:6qqNVTkY8uBg9cP3Jd7DAH",
            "Billie Eilish",
            &[
                ("BIRDS OF A FEATHER", 210_373),
                ("WILDFLOWER", 261_466),
                ("ocean eyes", 200_560),
                ("CHIHIRO", 303_440),
                ("Happier Than Ever", 298_899),
            ],
            false,
        ),
        (
            LookSource::Spotify,
            "spotify:artist:06HL4z0CvFAxyc27GXpf02",
            "Taylor Swift",
            &[
                ("The Fate of Ophelia", 226_073),
                ("Blank Space", 231_826),
                ("Cruel Summer", 178_426),
                ("Style", 231_000),
                ("Shake It Off", 219_200),
            ],
            false,
        ),
        (
            LookSource::SoundCloud,
            "https://soundcloud.com/radiohead",
            "Radiohead",
            &[
                ("Creep", 238_640),
                ("Let Down", 299_560),
                ("No Surprises", 229_120),
                ("Fake Plastic Trees", 290_706),
                ("Karma Police", 264_066),
            ],
            true,
        ),
        (
            LookSource::Spotify,
            "spotify:artist:2yrv7Fvc3cK6YVcVUpuqNa",
            "Snow Strippers",
            &[
                ("Under Your Spell", 218_500),
                ("Just Your Doll", 147_234),
                ("You Could Be The One", 141_541),
            ],
            false,
        ),
        (
            LookSource::Spotify,
            "spotify:artist:1U0vAYGAyKLpgOVZtE2hYr",
            "Marina Sena",
            &[
                ("Por Supuesto", 186_698),
                ("Me Toca", 186_043),
                ("Dano Sarrada", 205_111),
            ],
            false,
        ),
        (
            LookSource::SoundCloud,
            "https://soundcloud.com/tv-girl",
            "TV Girl",
            &[
                ("Lovers Rock", 213_920),
                ("Cigarettes out the Window", 198_960),
                ("Blue Hair", 217_000),
                ("Not Allowed", 167_864),
            ],
            false,
        ),
        (
            LookSource::SoundCloud,
            "https://soundcloud.com/billieeilish",
            "Billie Eilish",
            &[
                ("Ocean Eyes", 200_425),
                ("bitches broken hearts", 176_111),
                ("Six Feet Under", 189_644),
                ("hotline bling", 133_927),
                ("Fingers Crossed", 229_137),
            ],
            true,
        ),
        // An uploader who took a famous name.
        (
            LookSource::SoundCloud,
            "https://soundcloud.com/flopline",
            "Taylor Swift",
            &[
                ("Cruel Summer", 178_426),
                ("Style", 231_000),
                ("Shake It Off", 219_200),
            ],
            false,
        ),
    ];
    for (n, (source, artist, name, songs, verified)) in cases.into_iter().enumerate() {
        let began = Instant::now();
        let request = u32::try_from(n).unwrap() + 1;
        worker.handle(ArtistLookRequest::Look {
            request,
            ask: ArtistLookAsk {
                songs: songs
                    .iter()
                    .map(|(title, ms)| LookSong {
                        title: (*title).into(),
                        duration_ms: Some(*ms),
                    })
                    .collect(),
                ..ask(source, artist, name, &[], verified)
            },
        });
        let answer = sent.lock().unwrap().pop();
        let Some(Outbound::ArtistLook {
            banner,
            logo,
            motion,
            ..
        }) = answer
        else {
            panic!("an answer for {name}");
        };
        let _ = writeln!(
            std::io::stderr().lock(),
            "{name} ({source:?}{}): video {motion}, banner {}, logo {}, in {} ms",
            if verified { ", checked" } else { "" },
            banner.is_some(),
            logo.is_some(),
            began.elapsed().as_millis()
        );
    }
}
