//! Lookups on LRCLIB (<https://lrclib.net/docs>): the lyrics of a song by its title, artist, album and length. A song it
//! does not know by those exact names can be searched for once. A wrong song's lyrics are worse than none, so a hit has to
//! pass the check in `same_song`. HTTPS to that one host, no redirects, a short timeout and a size cap. What comes back is
//! untrusted and goes through the same reader as a lyrics file. The times of the words, when LRCLIB has them, come in the
//! same answer (`lyricsfile`).

mod same_song;

use banana_core::{
    lyrics::{self, Lyrics, LyricsSource, LyricsText},
    lyricsfile,
};
use same_song::Names;
use serde::Deserialize;
use std::{cmp::Ordering, fmt, io::Read, time::Duration};
use ureq::{Agent, RequestBuilder, typestate::WithoutBody};

const HOST: &str = "https://lrclib.net";
/// A record holds the lyrics twice (plain and timed) and once more as YAML.
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
/// A search answers with up to 20 records.
const MAX_SEARCH_BYTES: u64 = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
/// The wait when a refusal names none, and the most a named one is believed.
const DEFAULT_WAIT: Duration = Duration::from_secs(5);
const MAX_WAIT: Duration = Duration::from_secs(60 * 60);
/// The lengths LRCLIB accepts, in seconds.
pub const DURATION_SECS: std::ops::RangeInclusive<u32> = 1..=3600;

/// What LRCLIB is told about a song. `Debug` prints none of it, so it cannot reach a log.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: u32,
}

impl fmt::Debug for Song {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Song")
    }
}

/// Which request to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// By the names as they are.
    Exact,
    /// By the title and the first artist, for a song [`Lookup::Exact`] did not find.
    Search,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Found(Lyrics),
    /// LRCLIB has no lyrics under these names.
    Unknown,
    /// LRCLIB knows the song and marks it as instrumental.
    Instrumental,
    /// Too many requests, or the server is busy: send nothing for this long.
    Wait(Duration),
    /// Offline, a timeout or an answer that makes no sense.
    Failed,
}

#[derive(Debug)]
pub struct Lrclib {
    agent: Agent,
    host: String,
}

impl Lrclib {
    pub fn new(user_agent: &str) -> Self {
        Self::at(HOST.into(), user_agent, true)
    }

    fn at(host: String, user_agent: &str, https_only: bool) -> Self {
        let agent = Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .https_only(https_only)
            .tls_config(crate::windows_roots())
            .proxy(crate::system_proxy())
            .max_redirects(0)
            .max_redirects_will_error(false)
            .max_response_header_size(16 * 1024)
            .input_buffer_size(crate::HTTP_INPUT_BUFFER)
            .output_buffer_size(crate::HTTP_OUTPUT_BUFFER)
            .http_status_as_error(false)
            .user_agent(user_agent)
            .build()
            .new_agent();
        Self { agent, host }
    }

    pub fn ask(&self, song: &Song, lookup: Lookup) -> Answer {
        match lookup {
            Lookup::Exact => self.get(song),
            Lookup::Search => self.search(song),
        }
    }

    fn get(&self, song: &Song) -> Answer {
        let mut request = self
            .agent
            .get(format!("{}/api/get", self.host))
            .query("track_name", &song.title)
            .query("artist_name", &song.artist)
            .query("duration", song.duration_secs.to_string());
        if let Some(album) = &song.album {
            request = request.query("album_name", album);
        }
        match read(request, MAX_RESPONSE_BYTES) {
            Ok(bytes) => serde_json::from_slice::<Record>(&bytes)
                .map_or(Answer::Failed, |record| record.answer(song.duration_secs)),
            Err(answer) => answer,
        }
    }

    fn search(&self, song: &Song) -> Answer {
        let Some(names) = Names::new(&song.title, &song.artist, song.album.as_deref()) else {
            return Answer::Unknown;
        };
        let (title, artist) = names.query();
        let request = self
            .agent
            .get(format!("{}/api/search", self.host))
            .query("track_name", title)
            .query("artist_name", artist);
        match read(request, MAX_SEARCH_BYTES) {
            Ok(bytes) => pick(&bytes, &names, song.duration_secs),
            Err(answer) => answer,
        }
    }
}

/// The body of an answer, or what its status says.
fn read(request: RequestBuilder<WithoutBody>, cap: u64) -> Result<Vec<u8>, Answer> {
    // Read for each request, as the agent lives as long as Banana: a proxy switched on or off meanwhile counts.
    let response = request
        .config()
        .proxy(crate::system_proxy())
        .build()
        .call()
        .map_err(|_| Answer::Failed)?;
    match response.status().as_u16() {
        200 => {}
        404 => return Err(Answer::Unknown),
        429 | 503 => {
            let named = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse().ok())
                .map(Duration::from_secs);
            return Err(Answer::Wait(named.unwrap_or(DEFAULT_WAIT).min(MAX_WAIT)));
        }
        _ => return Err(Answer::Failed),
    }
    let mut bytes = Vec::new();
    let read = response
        .into_body()
        .into_reader()
        .take(cap + 1)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() as u64 > cap {
        return Err(Answer::Failed);
    }
    Ok(bytes)
}

/// The best of the hits that are this very song. One of them being marked as instrumental is reason enough to show none.
///
/// Korean songs often have a Japanese version of the same name and length, and LRCLIB has some of those words under the plain
/// title. So none is taken when the hits are in both languages, or when Japanese words come with other artists than asked for
/// and no name is Japanese. Words in Latin letters beside Korean or Japanese ones are a transcription or a translation, and
/// come last.
fn pick(bytes: &[u8], names: &Names, duration_secs: u32) -> Answer {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Hit {
        track_name: String,
        artist_name: String,
        album_name: Option<String>,
        duration: f64,
        #[serde(flatten)]
        record: Record,
    }
    let Ok(hits) = serde_json::from_slice::<Vec<serde_json::Value>>(bytes) else {
        return Answer::Failed;
    };
    let mut found = Vec::new();
    for hit in hits {
        // A record that makes no sense does not cost the others.
        let Ok(hit) = serde_json::from_value::<Hit>(hit) else {
            continue;
        };
        let fit = Names::new(&hit.track_name, &hit.artist_name, hit.album_name.as_deref())
            .and_then(|other| names.fit(&other, hit.duration - f64::from(duration_secs)));
        let Some(fit) = fit else { continue };
        match hit.record.answer(duration_secs) {
            Answer::Found(lyrics) => {
                let script = Script::of(&lyrics.text);
                if script == Script::Japanese && !fit.same_people && !names.japanese() {
                    continue;
                }
                let timed = matches!(lyrics.text, LyricsText::Synced(_));
                found.push((script, (script != Script::Other, fit, timed), lyrics));
            }
            Answer::Instrumental => return Answer::Instrumental,
            _ => {}
        }
    }
    let has = |script| found.iter().any(|(is, ..)| *is == script);
    if has(Script::Korean) && has(Script::Japanese) {
        return Answer::Unknown;
    }
    found
        .into_iter()
        .max_by(|(_, a, _), (_, b, _)| a.partial_cmp(b).unwrap_or(Ordering::Equal))
        .map_or(Answer::Unknown, |(_, _, lyrics)| Answer::Found(lyrics))
}

/// What a song's words are written in, as far as it tells two versions of a Korean song apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Korean,
    Japanese,
    Other,
}

impl Script {
    fn of(text: &LyricsText) -> Self {
        let lines: Vec<&str> = match text {
            LyricsText::Synced(lines) => lines.iter().map(|line| line.text.as_str()).collect(),
            LyricsText::Plain(lines) => lines.iter().map(String::as_str).collect(),
        };
        let (mut letters, mut korean, mut japanese) = (0, 0, 0);
        for c in lines.iter().flat_map(|line| line.chars()) {
            letters += usize::from(c.is_alphanumeric());
            korean += usize::from(same_song::is_hangul(c));
            japanese += usize::from(same_song::is_kana(c));
        }
        // Many of these songs are half in English, and a single foreign word says nothing.
        let much = |count: usize| count * 20 >= letters.max(1);
        if much(korean) && korean >= japanese {
            Self::Korean
        } else if much(japanese) {
            Self::Japanese
        } else {
            Self::Other
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
    // Of any type: whatever is wrong with the word times must not cost the lines.
    #[serde(default)]
    has_word_sync: serde_json::Value,
    #[serde(default)]
    lyricsfile: serde_json::Value,
}

impl Record {
    fn answer(self, duration_secs: u32) -> Answer {
        if self.instrumental {
            return Answer::Instrumental;
        }
        let read = |text: Option<String>| text.as_deref().and_then(lyrics::parse);
        let text = match read(self.synced_lyrics) {
            Some(LyricsText::Synced(mut lines)) => {
                if self.has_word_sync == true
                    && let Some(file) = self.lyricsfile.as_str()
                {
                    lyricsfile::add_words(&mut lines, file, duration_secs.saturating_mul(1_000));
                }
                Some(LyricsText::Synced(lines))
            }
            other => read(self.plain_lyrics).or(other),
        };
        text.map_or(Answer::Unknown, |text| {
            Answer::Found(Lyrics {
                source: LyricsSource::Lrclib,
                text,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        net::TcpListener,
        sync::mpsc,
        thread::{self, JoinHandle},
    };

    /// A server on this PC that gives one canned reply and hands back the request it got.
    fn serve(reply: String) -> (Lrclib, mpsc::Receiver<String>, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let host = format!("http://{}", listener.local_addr().expect("its address"));
        let (seen, requests) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("a client");
            let mut head = Vec::new();
            let mut chunk = [0; 1024];
            while !head.windows(4).any(|end| end == b"\r\n\r\n") {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => head.extend_from_slice(&chunk[..read]),
                }
            }
            let _ = seen.send(String::from_utf8_lossy(&head).into_owned());
            // The client may hang up early, for example on a reply over the cap.
            let _ = stream.write_all(reply.as_bytes());
        });
        let client = Lrclib::at(host, "Banana/test (https://example.invalid)", false);
        (client, requests, server)
    }

    fn reply(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn song() -> Song {
        Song {
            title: "Paper & Boats".into(),
            artist: "The Test Kettles".into(),
            album: Some("Made Up Evenings".into()),
            duration_secs: 90,
        }
    }

    fn ask(response: String) -> Answer {
        let (client, _requests, server) = serve(response);
        let answer = client.get(&song());
        server.join().expect("the server");
        answer
    }

    #[test]
    fn the_request_names_the_song_and_the_app_and_nothing_else() {
        let (client, requests, server) = serve(reply("404 Not Found", "", "{}"));
        assert_eq!(client.get(&song()), Answer::Unknown);
        server.join().expect("the server");
        let head = requests.recv().expect("a request");
        assert_eq!(
            head.lines().next().expect("a request line"),
            "GET /api/get?track_name=Paper%20%26%20Boats&artist_name=The%20Test%20Kettles&duration=90&album_name=Made%20Up%20Evenings HTTP/1.1"
        );
        assert!(head.contains("Banana/test (https://example.invalid)"));
        assert!(!head.to_ascii_lowercase().contains("cookie"));
        assert_eq!(format!("{:?}", song()), "Song");
    }

    #[test]
    fn long_headers_and_an_answer_larger_than_the_buffers_arrive_whole() {
        let headers = format!("X-Long: {}\r\n", "h".repeat(15 * 1024));
        let body = format!(
            r#"{{"trackName":"{}","plainLyrics":"my last line"}}"#,
            "n".repeat(5 * crate::HTTP_INPUT_BUFFER)
        );
        let Answer::Found(lyrics) = ask(reply("200 OK", &headers, &body)) else {
            panic!("the answer is read to its end");
        };
        assert!(matches!(lyrics.text, LyricsText::Plain(_)));
    }

    #[test]
    fn timed_lyrics_are_preferred_and_instrumentals_have_none() {
        let found = ask(reply(
            "200 OK",
            "",
            r#"{"instrumental":false,"plainLyrics":"my own line","syncedLyrics":"[00:01.00] my own line","id":1}"#,
        ));
        assert!(matches!(
            found,
            Answer::Found(Lyrics {
                source: LyricsSource::Lrclib,
                text: LyricsText::Synced(_)
            })
        ));
        let plain = ask(reply(
            "200 OK",
            "",
            r#"{"plainLyrics":"my own line","syncedLyrics":null}"#,
        ));
        assert!(matches!(
            plain,
            Answer::Found(Lyrics {
                text: LyricsText::Plain(_),
                ..
            })
        ));
        let instrumental = r#"{"instrumental":true,"plainLyrics":null,"syncedLyrics":null}"#;
        assert_eq!(ask(reply("200 OK", "", instrumental)), Answer::Instrumental);
    }

    #[test]
    fn word_times_come_with_the_same_answer() {
        let body = |sync: bool, file: &str| {
            let file = file.replace('\n', "\\n");
            format!(
                r#"{{"syncedLyrics":"[00:01.00] my own line","hasWordSync":{sync},"lyricsfile":"{file}"}}"#
            )
        };
        let file = "lines:\n- text: my own line\n  start_ms: 1100\n  end_ms: 2000\n  words:\n  - text: 'my own '\n    start_ms: 1100\n  - text: line\n    start_ms: 1500\n";
        let words = |body: &str| match ask(reply("200 OK", "", body)) {
            Answer::Found(Lyrics {
                text: LyricsText::Synced(lines),
                ..
            }) => (lines[0].at_ms, lines[0].words.len()),
            other => panic!("expected timed lines, got {other:?}"),
        };
        assert_eq!(words(&body(true, file)), (1_100, 2));
        assert_eq!(words(&body(false, file)), (1_000, 0));
        // A file that cannot be read leaves the lines as they are.
        assert_eq!(words(&body(true, "lines: {}")), (1_000, 0));
        assert_eq!(
            words(r#"{"syncedLyrics":"[00:01.00] my own line","hasWordSync":true,"lyricsfile":7}"#),
            (1_000, 0)
        );
    }

    #[test]
    fn a_refusal_says_how_long_to_wait() {
        let limited = reply("429 Too Many Requests", "Retry-After: 7\r\n", "{}");
        assert_eq!(ask(limited), Answer::Wait(Duration::from_secs(7)));
        let busy = reply("503 Service Unavailable", "", "busy");
        assert_eq!(ask(busy), Answer::Wait(DEFAULT_WAIT));
    }

    #[test]
    fn redirects_errors_and_oversized_or_broken_answers_give_nothing() {
        let away = reply("302 Found", "Location: http://127.0.0.1:9/api/get\r\n", "");
        assert_eq!(ask(away), Answer::Failed);
        assert_eq!(
            ask(reply("500 Internal Server Error", "", "{}")),
            Answer::Failed
        );
        assert_eq!(ask(reply("200 OK", "", "<html>")), Answer::Failed);
        let huge = format!(
            r#"{{"plainLyrics":"{}"}}"#,
            "a".repeat(MAX_RESPONSE_BYTES as usize)
        );
        assert_eq!(ask(reply("200 OK", "", &huge)), Answer::Failed);
    }

    fn search(body: &str) -> (Answer, String) {
        let (client, requests, server) = serve(reply("200 OK", "", body));
        let answer = client.ask(&song(), Lookup::Search);
        server.join().expect("the server");
        (answer, requests.recv().expect("a request"))
    }

    fn hit(title: &str, artist: &str, duration: &str, lyrics: &str) -> String {
        format!(
            r#"{{"id":1,"trackName":"{title}","artistName":"{artist}","albumName":null,"duration":{duration},{lyrics}}}"#
        )
    }

    #[test]
    fn a_search_sends_less_than_the_exact_lookup_and_takes_only_this_song() {
        let plain = |line: &str| format!(r#""plainLyrics":"{line}""#);
        let (answer, head) = search("[]");
        assert_eq!(answer, Answer::Unknown);
        assert_eq!(
            head.lines().next().expect("a request line"),
            "GET /api/search?track_name=paper%20boats&artist_name=the%20test%20kettles HTTP/1.1"
        );
        let hits = [
            hit(
                "Paper & Boats (Live)",
                "The Test Kettles",
                "90",
                &plain("live"),
            ),
            hit("Paper & Boats", "Somebody Else", "90", &plain("cover")),
            hit("Paper & Boats", "The Test Kettles", "93", &plain("longer")),
            // Records without a length or with a wrong type in them.
            hit(
                "Paper & Boats",
                "The Test Kettles",
                "null",
                &plain("no length"),
            ),
            hit(
                "Paper & Boats",
                "The Test Kettles",
                "90",
                r#""plainLyrics":7"#,
            ),
        ];
        assert_eq!(search(&format!("[{}]", hits.join(","))).0, Answer::Unknown);
        let good = [
            hit(
                "Paper Boats",
                "the test kettles",
                "91.4",
                &plain("further off"),
            ),
            hit("Paper Boats", "the test kettles", "90.2", &plain("mine")),
        ];
        let body = format!("[{},{}]", hits.join(","), good.join(","));
        let Answer::Found(Lyrics {
            text: LyricsText::Plain(lines),
            source: LyricsSource::Lrclib,
        }) = search(&body).0
        else {
            panic!("expected the plain lines");
        };
        assert_eq!(lines, ["mine"]);
        // Two say different things about the same song, and one of them says that it has no words.
        let silent = hit(
            "Paper Boats",
            "The Test Kettles",
            "90",
            r#""instrumental":true"#,
        );
        let body = format!("[{},{silent}]", good.join(","));
        assert_eq!(search(&body).0, Answer::Instrumental);
    }

    #[test]
    fn the_japanese_version_of_a_korean_song_is_not_taken() {
        let mine = hit(
            "Paper Boats",
            "The Test Kettles",
            "90",
            r#""plainLyrics":"종이배 made up""#,
        );
        let japanese = hit(
            "Paper Boats",
            "The Test Kettles",
            "90",
            r#""plainLyrics":"かみのふね made up""#,
        );
        let latin = hit(
            "Paper Boats",
            "The Test Kettles",
            "90",
            r#""syncedLyrics":"[00:01.00]jongibae""#,
        );
        let plain = |hits: &[&String]| {
            let hits: Vec<&str> = hits.iter().map(|hit| hit.as_str()).collect();
            match search(&format!("[{}]", hits.join(","))).0 {
                Answer::Found(Lyrics {
                    text: LyricsText::Plain(lines),
                    ..
                }) => Some(lines[0].clone()),
                Answer::Unknown => None,
                other => panic!("unexpected {other:?}"),
            }
        };
        assert_eq!(plain(&[&mine, &japanese]), None);
        // The transcription has times and still comes last.
        assert_eq!(plain(&[&latin, &mine]).as_deref(), Some("종이배 made up"));
        assert_eq!(
            plain(&[&latin, &japanese]).as_deref(),
            Some("かみのふね made up")
        );
        // A guest is missing on the same album, which is fine unless the words are Japanese and no name is.
        let album =
            |hit: &str| hit.replace(r#""albumName":null"#, r#""albumName":"Made Up Evenings""#);
        let guest = |hit: &str| album(hit).replace("Kettles", "Kettles, Pot");
        assert!(plain(&[&guest(&mine)]).is_some());
        assert_eq!(plain(&[&guest(&japanese)]), None);
    }

    #[test]
    fn a_broken_or_refused_search_gives_nothing() {
        assert_eq!(search("{}").0, Answer::Failed);
        assert_eq!(search("[1,null]").0, Answer::Unknown);
        let (client, _requests, server) =
            serve(reply("429 Too Many Requests", "Retry-After: 7\r\n", ""));
        assert_eq!(
            client.ask(&song(), Lookup::Search),
            Answer::Wait(Duration::from_secs(7))
        );
        server.join().expect("the server");
    }

    #[test]
    fn the_real_client_refuses_plain_http() {
        let client = Lrclib::at("http://127.0.0.1:9".into(), "Banana/test", true);
        assert_eq!(client.get(&song()), Answer::Failed);
    }
}
