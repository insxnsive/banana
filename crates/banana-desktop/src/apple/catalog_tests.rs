//! Tests for the helper catalog. Two kinds of link stand in for the helper:
//!
//! * `ScriptedLink`: answers only when the test says so, and encodes every command with the real protocol encoder, so each
//!   path and parameter the catalog builds is checked by the same rules the helper applies.
//! * `PipeLink` (Windows): starts the fake helper example (`crates/banana-apple/examples/fake_helper.rs`, mode `api-apple`)
//!   and speaks the real wire protocol with it, so correlation by `replyTo`, a lost reply and answers out of order are tested
//!   against a separate process.
//!
//! Every response here is synthetic.

use super::catalog::{
    Catalog, CatalogConfig, CatalogError, HelperLink, LinkRecv, MAX_IN_FLIGHT, MAX_LOOKUP_IDS,
    MAX_SEARCH_LIMIT, MAX_TERM_BYTES, Notices, Pending, Polled, REQUEST_TIMEOUT,
};
use crate::tests::PATIENCE;
use banana_api::apple_json::{BrowseItem, BrowseTrack, SongList};
use banana_apple::machine::Status;
use banana_apple::protocol::{
    ApiResult, BrowseRequest, Command, ErrorCode, Event, HelperError, PageRequest, ParamValue,
    Playback, PlayerState, Received,
};
use banana_apple::supervisor::{CommandError, DropReason, Notice};
use banana_core::ids::{CatalogId, LibraryId, SourceId, StorefrontId, TrackIdentity};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn us() -> StorefrontId {
    StorefrontId::new("us").expect("storefront")
}

fn catalog_id(s: &str) -> CatalogId {
    CatalogId::new(s).expect("catalog id")
}

/// Waits for a pending request without ever hanging the test run.
fn settle<T>(pending: Pending<T>) -> Result<T, CatalogError> {
    let end = Instant::now() + PATIENCE;
    loop {
        if let Some(result) = pending.try_result() {
            return result;
        }
        assert!(Instant::now() < end, "the request never resolved");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn song(id: &str, name: &str) -> Value {
    json!({"id": id, "type": "songs", "attributes": {
        "name": name, "artistName": "Artist", "playParams": {"id": id, "kind": "song"}}})
}

fn search_data(names: &[&str]) -> Value {
    let items: Vec<Value> = names
        .iter()
        .enumerate()
        .map(|(i, n)| song(&format!("{}", 100 + i), n))
        .collect();
    json!({"results": {"songs": {"data": items}}})
}

// ---------- scripted link ----------

type Echo = Box<dyn FnMut(u32, &str) -> Vec<Notice> + Send>;

#[derive(Default)]
struct Script {
    next_id: u32,
    sent: Vec<(u32, String, BTreeMap<String, ParamValue>)>,
    browse_sent: Vec<(u32, BrowseRequest)>,
    inbox: VecDeque<Notice>,
    closed: bool,
    send_error: Option<fn() -> CommandError>,
    echo: Option<Echo>,
    /// How long the link holds a notice back after taking it, as a drain thread that woke up late would.
    stall: Duration,
}

#[derive(Clone, Default)]
struct ScriptedLink(Arc<Mutex<Script>>);

impl ScriptedLink {
    fn script(&self) -> std::sync::MutexGuard<'_, Script> {
        self.0.lock().expect("script")
    }

    fn push(&self, notice: Notice) {
        self.script().inbox.push_back(notice);
    }

    fn sent_count(&self) -> usize {
        self.script().sent.len()
    }

    /// The id the helper link gave the n-th command (counting from 0).
    fn id_of(&self, n: usize) -> u32 {
        self.script().sent[n].0
    }

    fn close(&self) {
        self.script().closed = true;
    }
}

impl HelperLink for ScriptedLink {
    fn send(&self, command: &Command) -> Result<u32, CommandError> {
        let mut s = self.script();
        if let Some(error) = s.send_error {
            return Err(error());
        }
        s.next_id += 1;
        let id = s.next_id;
        // The real encoder is the helper's own gate: a path or parameter it refuses never gets here.
        command.encode(id)?;
        let echo_path = match command {
            Command::ApiRequest { path, .. } => path.as_str(),
            Command::BrowseRequest { .. } => "",
            other => panic!("the catalog sent an unexpected command: {}", other.op()),
        };
        match command {
            Command::ApiRequest { path, params } => {
                s.sent.push((id, path.clone(), params.clone()));
            }
            Command::BrowseRequest { request } => {
                s.browse_sent.push((id, request.clone()));
            }
            _ => unreachable!(),
        }
        if let Some(echo) = s.echo.as_mut() {
            let notices = echo(id, echo_path);
            s.inbox.extend(notices);
        }
        Ok(id)
    }

    fn notices(&mut self) -> Box<dyn Notices> {
        let link = self.clone();
        Box::new(Polled(move || {
            let mut s = link.script();
            match s.inbox.pop_front() {
                Some(notice) => {
                    let stall = s.stall;
                    drop(s);
                    if !stall.is_zero() {
                        std::thread::sleep(stall);
                    }
                    LinkRecv::Notice(notice)
                }
                None if s.closed => LinkRecv::Closed,
                None => LinkRecv::Empty,
            }
        }))
    }
}

fn answer(id: u32, result: ApiResult) -> Notice {
    Notice::Event(Received {
        event: Event::ApiResult(result),
        reply_to: Some(id),
    })
}

fn answer_ok(id: u32, data: Value) -> Notice {
    answer(
        id,
        ApiResult {
            ok: true,
            status: Some(200),
            data: Some(data),
            code: None,
        },
    )
}

fn answer_status(id: u32, status: u16) -> Notice {
    answer(
        id,
        ApiResult {
            ok: false,
            status: Some(status),
            data: None,
            code: None,
        },
    )
}

fn helper_error(id: Option<u32>, code: ErrorCode) -> Notice {
    Notice::Event(Received {
        event: Event::Error(HelperError {
            code,
            message: "x".into(),
        }),
        reply_to: id,
    })
}

type Forwarded = Arc<Mutex<Vec<Notice>>>;

fn scripted(config: CatalogConfig) -> (Catalog, ScriptedLink, Forwarded) {
    let link = ScriptedLink::default();
    let forwarded: Forwarded = Arc::default();
    let sink = Arc::clone(&forwarded);
    let catalog = Catalog::with_config(
        link.clone(),
        move |notice| sink.lock().expect("sink").push(notice),
        || {},
        config,
    )
    .expect("catalog starts");
    (catalog, link, forwarded)
}

fn plain() -> (Catalog, ScriptedLink, Forwarded) {
    scripted(CatalogConfig::default())
}

fn quick(timeout_ms: u64) -> CatalogConfig {
    CatalogConfig {
        max_in_flight: MAX_IN_FLIGHT,
        timeout: Duration::from_millis(timeout_ms),
    }
}

fn page_request(limit: u8, offset: u32, language: Option<&str>) -> PageRequest {
    PageRequest {
        limit,
        offset,
        language: language.map(str::to_owned),
    }
}

fn source_id(s: &str) -> SourceId {
    SourceId::new(s).expect("source id")
}

fn library_id(s: &str) -> LibraryId {
    LibraryId::new(s).expect("library id")
}

/// Waits until `count` commands have been sent on the link.
fn sent_at_least(link: &ScriptedLink, count: usize) {
    let end = Instant::now() + PATIENCE;
    while link.sent_count() < count {
        assert!(Instant::now() < end, "commands were not sent");
        std::thread::sleep(Duration::from_millis(1));
    }
}

// ---------- requests and results ----------

#[test]
fn the_limits_are_the_documented_ones() {
    assert_eq!(MAX_IN_FLIGHT, 4);
    assert_eq!(REQUEST_TIMEOUT, Duration::from_secs(10));
    let d = CatalogConfig::default();
    assert_eq!((d.max_in_flight, d.timeout), (4, Duration::from_secs(10)));
}

#[test]
fn a_config_can_only_tighten_the_limits() {
    let loose = CatalogConfig {
        max_in_flight: 100,
        timeout: Duration::from_secs(3600),
    }
    .clamped();
    assert_eq!((loose.max_in_flight, loose.timeout), (4, REQUEST_TIMEOUT));
    let zero = CatalogConfig {
        max_in_flight: 0,
        timeout: Duration::ZERO,
    }
    .clamped();
    assert_eq!(zero.max_in_flight, 1);
}

#[test]
fn storefront_asks_for_the_account_storefront_and_returns_the_code() {
    let (catalog, link, _) = plain();
    let pending = catalog.storefront().expect("sent");
    sent_at_least(&link, 1);
    {
        let s = link.script();
        assert_eq!(s.sent[0].1, "/v1/me/storefront");
        assert!(s.sent[0].2.is_empty());
    }
    link.push(answer_ok(
        link.id_of(0),
        json!({"data": [{"id": "gb", "type": "storefronts"}]}),
    ));
    assert_eq!(settle(pending).expect("storefront").as_str(), "gb");
}

#[test]
fn search_sends_the_catalog_path_and_flat_parameters() {
    let (catalog, link, _) = plain();
    let pending = catalog
        .search_songs(&us(), "  blue hour  ", 10, 20)
        .expect("sent");
    sent_at_least(&link, 1);
    {
        let s = link.script();
        let (_, path, params) = &s.sent[0];
        assert_eq!(path, "/v1/catalog/us/search");
        assert_eq!(
            params.get("term"),
            Some(&ParamValue::Text("blue hour".into()))
        );
        assert_eq!(params.get("types"), Some(&ParamValue::Text("songs".into())));
        assert_eq!(params.get("limit"), Some(&ParamValue::Number(10.0)));
        assert_eq!(params.get("offset"), Some(&ParamValue::Number(20.0)));
        assert_eq!(params.len(), 4);
    }
    link.push(answer_ok(
        link.id_of(0),
        search_data(&["Blue Hour", "Blue Hours"]),
    ));
    let list = settle(pending).expect("songs");
    assert_eq!(list.songs.len(), 2);
    assert_eq!(list.songs[0].track.title.as_str(), "Blue Hour");
}

#[test]
fn song_and_songs_use_the_songs_paths() {
    let (catalog, link, _) = plain();
    let one = catalog.song(&us(), &catalog_id("12345")).expect("sent");
    let many = catalog
        .songs(&us(), &[catalog_id("1"), catalog_id("2"), catalog_id("3")])
        .expect("sent");
    sent_at_least(&link, 2);
    {
        let s = link.script();
        assert_eq!(s.sent[0].1, "/v1/catalog/us/songs/12345");
        assert!(s.sent[0].2.is_empty());
        assert_eq!(s.sent[1].1, "/v1/catalog/us/songs");
        assert_eq!(
            s.sent[1].2.get("ids"),
            Some(&ParamValue::Text("1,2,3".into()))
        );
    }
    link.push(answer_ok(
        link.id_of(0),
        json!({"data": [song("12345", "One")]}),
    ));
    link.push(answer_ok(
        link.id_of(1),
        json!({"data": [song("1", "A"), song("2", "B")]}),
    ));
    assert_eq!(
        settle(one).expect("one").songs[0].track.title.as_str(),
        "One"
    );
    assert_eq!(settle(many).expect("many").songs.len(), 2);
}

#[test]
fn the_smaller_and_optional_artist_reads_ask_for_their_own_views_and_nothing_else() {
    let (catalog, link, _) = plain();
    let _songs = catalog
        .artist_songs_only(&us(), &catalog_id("5765"))
        .expect("sent");
    let _extras = catalog
        .artist_extras(&us(), &catalog_id("5765"))
        .expect("sent");
    let _plain = catalog
        .artist_extras_plain(&us(), &catalog_id("5765"))
        .expect("sent");
    sent_at_least(&link, 3);
    let s = link.script();
    for (n, views, extend) in [
        (0, "top-songs", None),
        (
            1,
            "latest-release,similar-artists",
            Some("editorialArtwork,editorialVideo"),
        ),
        (2, "latest-release,similar-artists", None),
    ] {
        assert_eq!(s.sent[n].1, "/v1/catalog/us/artists/5765");
        assert_eq!(
            s.sent[n].2.get("views"),
            Some(&ParamValue::Text(views.into()))
        );
        assert_eq!(
            s.sent[n].2.get("extend"),
            extend.map(|e| ParamValue::Text(e.into())).as_ref()
        );
        assert_eq!(
            s.sent[n].2.len(),
            if extend.is_some() { 2 } else { 1 },
            "no other parameter"
        );
    }
    assert!(
        catalog
            .artist_extras(&us(), &catalog_id("../x"))
            .is_err_and(|e| e == CatalogError::InvalidRequest),
        "a bad id is never sent"
    );
}

#[test]
fn songs_with_artists_asks_for_the_artists_and_artist_uses_the_artist_path() {
    let (catalog, link, _) = plain();
    let many = catalog
        .songs_with_artists(&us(), &[catalog_id("1"), catalog_id("2")])
        .expect("sent");
    let artist = catalog.artist(&us(), &catalog_id("5765")).expect("sent");
    sent_at_least(&link, 2);
    {
        let s = link.script();
        assert_eq!(s.sent[0].1, "/v1/catalog/us/songs");
        assert_eq!(
            s.sent[0].2.get("ids"),
            Some(&ParamValue::Text("1,2".into()))
        );
        assert_eq!(
            s.sent[0].2.get("include"),
            Some(&ParamValue::Text("artists".into()))
        );
        assert_eq!(s.sent[1].1, "/v1/catalog/us/artists/5765");
        assert_eq!(
            s.sent[1].2.get("views"),
            Some(&ParamValue::Text("top-songs,full-albums".into()))
        );
        assert_eq!(s.sent[1].2.len(), 1, "no other parameter");
    }
    // The plain lookup stays as it was: no include.
    let plain_songs = catalog.songs(&us(), &[catalog_id("3")]).expect("sent");
    sent_at_least(&link, 3);
    assert!(!link.script().sent[2].2.contains_key("include"));
    let mut with_artist = song("1", "A");
    with_artist["relationships"] =
        json!({"artists": {"data": [{"id": "5765", "type": "artists"}]}});
    link.push(answer_ok(link.id_of(0), json!({"data": [with_artist]})));
    link.push(answer_ok(
        link.id_of(1),
        json!({"data": [{"id": "5765", "type": "artists", "attributes": {"name": "Band"}}]}),
    ));
    link.push(answer_ok(link.id_of(2), json!({"data": [song("3", "C")]})));
    let list = settle(many).expect("many");
    assert_eq!(
        list.songs[0].artist.as_ref().map(CatalogId::as_str),
        Some("5765")
    );
    assert_eq!(settle(artist).expect("artist").name.as_str(), "Band");
    assert_eq!(settle(plain_songs).expect("songs").songs.len(), 1);
}

#[test]
fn an_artist_answer_the_parser_rejects_is_a_decode_error_and_bad_ids_are_never_sent() {
    let (catalog, link, _) = plain();
    let pending = catalog.artist(&us(), &catalog_id("7")).expect("sent");
    sent_at_least(&link, 1);
    link.push(answer_ok(
        link.id_of(0),
        json!({"data": [{"id": "7", "type": "songs"}]}),
    ));
    assert_eq!(settle(pending).map(drop), Err(CatalogError::Decode));
    let invalid =
        |r: Result<Pending<_>, CatalogError>| matches!(r, Err(CatalogError::InvalidRequest));
    for bad in ["..", "a/b", "a?b", "../x", "a,b", ".", "-"] {
        assert!(invalid(catalog.artist(&us(), &catalog_id(bad))), "{bad}");
    }
    let sf = StorefrontId::new("us/..").expect("accepted by the id type");
    assert!(invalid(catalog.artist(&sf, &catalog_id("7"))));
    assert!(matches!(
        catalog.songs_with_artists(&us(), &[]),
        Err(CatalogError::InvalidRequest)
    ));
    assert_eq!(
        link.sent_count(),
        1,
        "only the good request reached the link"
    );
}

#[test]
fn an_artist_answer_for_another_artist_than_the_one_asked_for_is_refused() {
    let (catalog, link, _) = plain();
    let asked = catalog.artist(&us(), &catalog_id("5765")).expect("sent");
    let same = catalog.artist(&us(), &catalog_id("7")).expect("sent");
    sent_at_least(&link, 2);
    let page = |id: &str| {
        json!({"data": [{"id": id, "type": "artists", "attributes": {"name": "Band"},
            "views": {"top-songs": {"data": []}, "full-albums": {"data": []}}}]})
    };
    link.push(answer_ok(link.id_of(0), page("9999")));
    link.push(answer_ok(link.id_of(1), page("7")));
    assert_eq!(settle(asked).map(drop), Err(CatalogError::Decode));
    assert_eq!(settle(same).expect("the artist asked for").id.as_str(), "7");
}

#[test]
fn only_read_paths_the_helper_allows_are_ever_built() {
    let (catalog, link, _) = plain();
    let pending = [
        catalog.storefront().map(drop),
        catalog.search_songs(&us(), "x", 1, 0).map(drop),
        catalog.song(&us(), &catalog_id("1")).map(drop),
        catalog.songs(&us(), &[catalog_id("1")]).map(drop),
    ];
    assert!(pending.iter().all(Result::is_ok));
    sent_at_least(&link, 4);
    for (_, path, _) in &link.script().sent {
        assert!(
            path == "/v1/me/storefront" || path.starts_with("/v1/catalog/us/"),
            "unexpected path {path}"
        );
        assert!(!path.contains("..") && !path.contains('?'));
    }
}

#[test]
fn the_next_page_of_the_longest_term_is_asked_for_with_the_original_term_and_the_offset() {
    let (catalog, link, _) = plain();
    // 255 bytes, so every byte of the term is percent-encoded in the link Apple echoes: well over 512 bytes.
    let term = format!("{}a", "\u{e9}".repeat(127));
    assert_eq!(term.len(), 255);
    let encoded: String = term.bytes().map(|b| format!("%{b:02X}")).collect();
    let next = format!("/v1/catalog/us/search?limit=25&offset=25&term={encoded}&types=songs");
    assert!(next.len() > 512);
    let first = catalog.search_songs(&us(), &term, 25, 0).expect("sent");
    sent_at_least(&link, 1);
    let mut page = search_data(&["one"]);
    page["results"]["songs"]["next"] = json!(next);
    link.push(answer_ok(link.id_of(0), page));
    let list = settle(first).expect("answered");
    assert_eq!(list.next_offset, Some(25));
    let second = catalog
        .search_songs(&us(), &term, 25, list.next_offset.expect("a next page"))
        .expect("sent");
    sent_at_least(&link, 2);
    let (_, path, params) = link.script().sent[1].clone();
    assert_eq!(path, "/v1/catalog/us/search");
    assert_eq!(
        params.get("term"),
        Some(&ParamValue::Text(term.clone())),
        "the term is the original one, not Apple's encoding"
    );
    assert_eq!(params.get("offset"), Some(&ParamValue::Number(25.0)));
    assert!(
        params
            .values()
            .all(|v| !matches!(v, ParamValue::Text(t) if t.contains('%') || t.contains("/v1/"))),
        "no part of Apple's link is passed on"
    );
    link.push(answer_ok(link.id_of(1), search_data(&["two"])));
    assert_eq!(settle(second).expect("answered").songs.len(), 1);
}

#[test]
fn a_request_the_helper_would_refuse_is_never_sent() {
    let (catalog, link, _) = plain();
    let invalid =
        |r: Result<Pending<_>, CatalogError>| matches!(r, Err(CatalogError::InvalidRequest));
    let long_term = "x".repeat(MAX_TERM_BYTES + 1);
    let exact_term = "x".repeat(MAX_TERM_BYTES);
    // Storefronts that are not a plain two letter code.
    for bad in ["USA", "u", "us/..", "U1", "..", "us?x=1"] {
        let sf = StorefrontId::new(bad).expect("accepted by the id type");
        assert!(invalid(catalog.search_songs(&sf, "x", 5, 0)), "{bad}");
        assert!(invalid(catalog.song(&sf, &catalog_id("1"))), "{bad}");
        assert!(invalid(catalog.songs(&sf, &[catalog_id("1")])), "{bad}");
    }
    // Terms and limits.
    for term in ["", "   ", "a\u{0}b", "a\nb", long_term.as_str()] {
        assert!(invalid(catalog.search_songs(&us(), term, 5, 0)), "{term:?}");
    }
    assert!(invalid(catalog.search_songs(&us(), "x", 0, 0)));
    assert!(invalid(catalog.search_songs(
        &us(),
        "x",
        MAX_SEARCH_LIMIT + 1,
        0
    )));
    // Ids.
    for bad in [
        "..", "a/b", "a?b", "../x",
        "a,b", // A `.` segment folds the path into the collection: `/songs/.` is `/songs`.
        ".", "...", "-", "_",
    ] {
        assert!(invalid(catalog.song(&us(), &catalog_id(bad))), "{bad}");
        assert!(invalid(catalog.songs(&us(), &[catalog_id(bad)])), "{bad}");
    }
    assert!(invalid(catalog.songs(&us(), &[])));
    let many: Vec<CatalogId> = (0..=MAX_LOOKUP_IDS)
        .map(|i| catalog_id(&i.to_string()))
        .collect();
    assert!(invalid(catalog.songs(&us(), &many)));
    // An offset the helper's number limit refuses is caught by the encoder at the link.
    assert!(invalid(catalog.search_songs(&us(), "x", 5, u32::MAX)));
    assert_eq!(link.sent_count(), 0, "nothing reached the link");
    assert_eq!(catalog.in_flight(), 0);
    // The longest legal term and limit still go.
    assert!(
        catalog
            .search_songs(&us(), &exact_term, MAX_SEARCH_LIMIT, 0)
            .is_ok()
    );
}

#[test]
fn a_catalog_search_asks_for_all_four_kinds_and_refuses_what_the_helper_would() {
    let (catalog, link, _) = plain();
    let invalid =
        |r: Result<Pending<_>, CatalogError>| matches!(r, Err(CatalogError::InvalidRequest));
    let long_term = "x".repeat(MAX_TERM_BYTES + 1);
    for term in ["", "   ", "a\u{0}b", "a\nb", long_term.as_str()] {
        assert!(invalid(catalog.search_catalog(&us(), term, 15)), "{term:?}");
    }
    assert!(invalid(catalog.search_catalog(&us(), "x", 0)));
    assert!(invalid(catalog.search_catalog(
        &us(),
        "x",
        MAX_SEARCH_LIMIT + 1
    )));
    let sf = StorefrontId::new("us/..").expect("accepted by the id type");
    assert!(invalid(catalog.search_catalog(&sf, "x", 15)));
    assert_eq!(link.sent_count(), 0, "nothing reached the link");

    let pending = catalog
        .search_catalog(&us(), "  his world ", 15)
        .expect("sent");
    sent_at_least(&link, 1);
    {
        let s = link.script();
        let (_, path, params) = &s.sent[0];
        assert_eq!(path, "/v1/catalog/us/search");
        assert_eq!(
            params.get("types"),
            Some(&ParamValue::Text("songs,artists,albums,playlists".into()))
        );
        assert_eq!(
            params.get("term"),
            Some(&ParamValue::Text("his world".into()))
        );
        assert_eq!(params.get("limit"), Some(&ParamValue::Number(15.0)));
        assert_eq!(
            params.get("with"),
            Some(&ParamValue::Text("lyricHighlights,lyrics".into()))
        );
        assert_eq!(params.len(), 4, "no offset: one page per kind");
    }
    link.push(answer_ok(
        link.id_of(0),
        serde_json::json!({"results": {
            "songs": search_data(&["His World"])["results"]["songs"].clone(),
            "artists": {"data": [{"id": "4466387", "type": "artists", "attributes": {"name": "Crush 40"}}]}
        }}),
    ));
    let page = settle(pending).expect("a page");
    assert_eq!(page.songs.len(), 1);
    assert_eq!(page.artists.len(), 1);
    assert!(page.albums.is_empty() && page.playlists.is_empty());
}

#[test]
fn a_long_list_of_long_ids_is_refused_by_the_parameter_limit() {
    let (catalog, link, _) = plain();
    let long: Vec<CatalogId> = (0..MAX_LOOKUP_IDS)
        .map(|i| catalog_id(&format!("{i}{}", "9".repeat(60))))
        .collect();
    assert!(matches!(
        catalog.songs(&us(), &long),
        Err(CatalogError::InvalidRequest)
    ));
    assert_eq!(link.sent_count(), 0);
}

// ---------- correlation ----------

#[test]
fn answers_find_their_request_by_reply_to_whatever_the_order() {
    let (catalog, link, _) = plain();
    let a = catalog.search_songs(&us(), "a", 5, 0).expect("a");
    let b = catalog.search_songs(&us(), "b", 5, 0).expect("b");
    let c = catalog.search_songs(&us(), "c", 5, 0).expect("c");
    sent_at_least(&link, 3);
    let (ia, ib, ic) = (link.id_of(0), link.id_of(1), link.id_of(2));
    link.push(answer_ok(ic, search_data(&["answer c"])));
    link.push(answer_ok(ia, search_data(&["answer a"])));
    link.push(answer_ok(ib, search_data(&["answer b"])));
    let title = |p: Pending<SongList>| {
        settle(p).expect("answered").songs[0]
            .track
            .title
            .as_str()
            .to_owned()
    };
    assert_eq!(title(a), "answer a");
    assert_eq!(title(b), "answer b");
    assert_eq!(title(c), "answer c");
    assert_eq!(catalog.in_flight(), 0);
}

#[test]
fn an_answer_that_arrives_before_the_request_returns_is_still_matched() {
    // The link answers inside `send`, before the catalog has registered the id. The catalog keeps its state locked from the
    // cap check until the id is registered, so the drain thread waits for it. The window is only a few instructions wide, so
    // this is a repeated smoke test, not a proof.
    let (catalog, link, _) = plain();
    link.script().echo = Some(Box::new(|id, _| {
        vec![answer_ok(id, search_data(&["fast"]))]
    }));
    for _ in 0..300 {
        let pending = catalog.search_songs(&us(), "x", 5, 0).expect("sent");
        assert_eq!(
            settle(pending).expect("matched").songs[0]
                .track
                .title
                .as_str(),
            "fast"
        );
    }
}

#[test]
fn notices_that_are_not_ours_are_forwarded_in_order_and_ours_are_not() {
    let (catalog, link, forwarded) = plain();
    let pending = catalog.search_songs(&us(), "x", 5, 0).expect("sent");
    sent_at_least(&link, 1);
    let mine = link.id_of(0);
    let state = Notice::Event(Received {
        event: Event::State(PlayerState {
            playback: Playback::Playing,
            volume: 1.0,
            index: 0,
        }),
        reply_to: None,
    });
    link.push(Notice::Status(Status::Ready));
    link.push(state);
    link.push(Notice::Dropped {
        id: mine + 1000,
        reason: DropReason::Busy,
    });
    link.push(helper_error(Some(mine + 1001), ErrorCode::PlaybackFailed));
    link.push(helper_error(None, ErrorCode::PlayerCrashed));
    link.push(answer_ok(mine, search_data(&["mine"])));
    // An answer for an id nobody waits for is dropped, not passed on.
    link.push(answer_ok(mine + 2000, search_data(&["stray"])));
    assert_eq!(settle(pending).expect("answered").songs.len(), 1);
    let end = Instant::now() + PATIENCE;
    while forwarded.lock().expect("sink").len() < 5 {
        assert!(Instant::now() < end, "notices were not forwarded");
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(30));
    let seen = forwarded.lock().expect("sink");
    assert_eq!(seen.len(), 5, "{seen:?}");
    assert!(matches!(seen[0], Notice::Status(Status::Ready)));
    assert!(matches!(&seen[1], Notice::Event(r) if matches!(r.event, Event::State(_))));
    assert!(matches!(
        seen[2],
        Notice::Dropped {
            reason: DropReason::Busy,
            ..
        }
    ));
    assert!(
        matches!(&seen[3], Notice::Event(r) if matches!(&r.event, Event::Error(e) if e.code == ErrorCode::PlaybackFailed))
    );
    assert!(
        matches!(&seen[4], Notice::Event(r) if matches!(&r.event, Event::Error(e) if e.code == ErrorCode::PlayerCrashed))
    );
}

#[test]
fn notices_are_drained_on_a_dedicated_thread() {
    let link = ScriptedLink::default();
    let names: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = Arc::clone(&names);
    let _catalog = Catalog::new(
        link.clone(),
        move |_| {
            sink.lock()
                .expect("names")
                .push(std::thread::current().name().unwrap_or("").to_owned());
        },
        || {},
    )
    .expect("starts");
    link.push(Notice::Status(Status::Ready));
    let end = Instant::now() + PATIENCE;
    while names.lock().expect("names").is_empty() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(names.lock().expect("names")[0], "apple-catalog");
}

#[test]
fn try_result_is_empty_until_the_answer_arrives() {
    let (catalog, link, _) = plain();
    let pending = catalog.storefront().expect("sent");
    sent_at_least(&link, 1);
    assert!(pending.try_result().is_none());
    link.push(answer_ok(
        link.id_of(0),
        json!({"data": [{"id": "fr", "type": "storefronts"}]}),
    ));
    assert_eq!(settle(pending).expect("answered").as_str(), "fr");
}

// ---------- the in-flight cap ----------

#[test]
fn the_fifth_request_is_refused_at_once_and_a_freed_slot_is_reused() {
    let (catalog, link, _) = plain();
    let first: Vec<_> = (0..MAX_IN_FLIGHT)
        .map(|i| {
            catalog
                .search_songs(&us(), &format!("t{i}"), 5, 0)
                .expect("within the cap")
        })
        .collect();
    assert_eq!(catalog.in_flight(), MAX_IN_FLIGHT);
    let started = Instant::now();
    assert!(matches!(
        catalog.search_songs(&us(), "five", 5, 0),
        Err(CatalogError::TooManyInFlight)
    ));
    assert!(matches!(
        catalog.storefront(),
        Err(CatalogError::TooManyInFlight)
    ));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "refusal does not wait"
    );
    sent_at_least(&link, MAX_IN_FLIGHT);
    assert_eq!(
        link.sent_count(),
        MAX_IN_FLIGHT,
        "the refused requests were not sent"
    );
    // Answering one frees exactly one slot.
    link.push(answer_ok(link.id_of(0), search_data(&["done"])));
    let mut first = first.into_iter();
    assert!(settle(first.next().expect("first")).is_ok());
    let again = catalog
        .search_songs(&us(), "six", 5, 0)
        .expect("a slot is free");
    assert!(matches!(
        catalog.search_songs(&us(), "seven", 5, 0),
        Err(CatalogError::TooManyInFlight)
    ));
    link.push(answer_ok(link.id_of(MAX_IN_FLIGHT), search_data(&["six"])));
    assert!(settle(again).is_ok());
}

#[test]
fn a_config_with_a_lower_cap_is_honoured() {
    let (catalog, _link, _) = scripted(CatalogConfig {
        max_in_flight: 1,
        timeout: REQUEST_TIMEOUT,
    });
    let _one = catalog.storefront().expect("one");
    assert!(matches!(
        catalog.storefront(),
        Err(CatalogError::TooManyInFlight)
    ));
}

/// The owner polls its requests, so it is told when there is something to see: the result is there by then.
#[test]
fn the_owner_is_told_after_every_answer_and_timeout() {
    let link = ScriptedLink::default();
    let (tell, told) = std::sync::mpsc::channel();
    let catalog = Catalog::with_config(
        link.clone(),
        |_| {},
        move || {
            let _ = tell.send(());
        },
        quick(300),
    )
    .expect("starts");
    let wait = PATIENCE;
    let good = catalog.search_songs(&us(), "good", 5, 0).expect("sent");
    sent_at_least(&link, 1);
    assert!(told.try_recv().is_err(), "nothing to see yet");
    link.push(answer_ok(link.id_of(0), search_data(&["good"])));
    told.recv_timeout(wait).expect("told of the answer");
    assert!(matches!(good.try_result(), Some(Ok(_))));
    let lost = catalog.search_songs(&us(), "lost", 5, 0).expect("sent");
    told.recv_timeout(wait).expect("told of the timeout");
    assert!(matches!(
        lost.try_result(),
        Some(Err(CatalogError::Timeout))
    ));
    assert!(told.try_recv().is_err(), "once for each request");
}

// ---------- timeout and a lost reply ----------

#[test]
fn a_lost_reply_times_out_and_frees_its_slot() {
    let (catalog, link, _) = scripted(quick(120));
    let lost = catalog.search_songs(&us(), "lost", 5, 0).expect("sent");
    sent_at_least(&link, 1);
    let started = Instant::now();
    assert_eq!(settle(lost).map(drop), Err(CatalogError::Timeout));
    assert!(
        started.elapsed() >= Duration::from_millis(100),
        "not before the timeout"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "not long after it"
    );
    assert_eq!(catalog.in_flight(), 0);
    let next = catalog
        .search_songs(&us(), "next", 5, 0)
        .expect("the slot is free");
    link.push(answer_ok(link.id_of(1), search_data(&["next"])));
    assert_eq!(
        settle(next).expect("answered").songs[0]
            .track
            .title
            .as_str(),
        "next"
    );
}

#[test]
fn every_request_has_its_own_timeout() {
    let (catalog, link, _) = scripted(quick(250));
    let slow = catalog.storefront().expect("slow");
    sent_at_least(&link, 1);
    std::thread::sleep(Duration::from_millis(150));
    let later = catalog.storefront().expect("later");
    sent_at_least(&link, 2);
    // The first runs out while the second still has time: answering the second now must work.
    assert_eq!(settle(slow).map(drop), Err(CatalogError::Timeout));
    link.push(answer_ok(
        link.id_of(1),
        json!({"data": [{"id": "it", "type": "storefronts"}]}),
    ));
    assert_eq!(settle(later).expect("answered in time").as_str(), "it");
}

#[test]
fn an_answer_after_the_timeout_is_ignored_and_does_not_reach_another_request() {
    let (catalog, link, forwarded) = scripted(quick(100));
    let late = catalog.search_songs(&us(), "late", 5, 0).expect("sent");
    sent_at_least(&link, 1);
    let late_id = link.id_of(0);
    assert_eq!(settle(late).map(drop), Err(CatalogError::Timeout));
    let fresh = catalog.search_songs(&us(), "fresh", 5, 0).expect("sent");
    sent_at_least(&link, 2);
    link.push(answer_ok(late_id, search_data(&["the late answer"])));
    link.push(answer_ok(link.id_of(1), search_data(&["the fresh answer"])));
    assert_eq!(
        settle(fresh).expect("answered").songs[0]
            .track
            .title
            .as_str(),
        "the fresh answer"
    );
    assert!(
        forwarded.lock().expect("sink").is_empty(),
        "a late answer is dropped, not forwarded"
    );
}

#[test]
fn a_reply_that_is_matched_after_the_deadline_is_a_timeout() {
    let (catalog, link, forwarded) = scripted(quick(100));
    let pending = catalog.search_songs(&us(), "slow", 5, 0).expect("sent");
    sent_at_least(&link, 1);
    // The drain thread takes the reply in time and only gets to match it after the deadline.
    link.script().stall = Duration::from_millis(400);
    link.push(answer_ok(link.id_of(0), search_data(&["too late"])));
    assert_eq!(settle(pending).map(drop), Err(CatalogError::Timeout));
    assert_eq!(catalog.in_flight(), 0, "the slot is released once");
    let next = catalog.search_songs(&us(), "next", 5, 0).expect("slot");
    link.script().stall = Duration::ZERO;
    link.push(answer_ok(link.id_of(1), search_data(&["next"])));
    assert_eq!(
        settle(next).expect("answered").songs[0]
            .track
            .title
            .as_str(),
        "next"
    );
    assert!(forwarded.lock().expect("sink").is_empty());
}

#[test]
fn a_late_error_or_drop_for_an_expired_request_is_consumed_not_forwarded() {
    let (catalog, link, forwarded) = scripted(quick(60));
    let first = catalog.search_songs(&us(), "one", 5, 0).expect("sent");
    let second = catalog.search_songs(&us(), "two", 5, 0).expect("sent");
    sent_at_least(&link, 2);
    let (id_one, id_two) = (link.id_of(0), link.id_of(1));
    assert_eq!(settle(first).map(drop), Err(CatalogError::Timeout));
    assert_eq!(settle(second).map(drop), Err(CatalogError::Timeout));
    link.push(helper_error(Some(id_one), ErrorCode::ResponseTooLarge));
    link.push(Notice::Dropped {
        id: id_two,
        reason: DropReason::Busy,
    });
    // A notice about some other command still reaches the owner of the link, in order, and so does one id seen twice.
    link.push(helper_error(Some(9_999), ErrorCode::Busy));
    link.push(helper_error(Some(id_one), ErrorCode::Busy));
    let end = Instant::now() + PATIENCE;
    while forwarded.lock().expect("sink").len() < 2 {
        assert!(Instant::now() < end, "the other notices were not forwarded");
        std::thread::sleep(Duration::from_millis(2));
    }
    std::thread::sleep(Duration::from_millis(30));
    let seen = forwarded.lock().expect("sink");
    let ids: Vec<Option<u32>> = seen
        .iter()
        .map(|n| match n {
            Notice::Event(r) => r.reply_to,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(
        ids,
        [Some(9_999), Some(id_one)],
        "only the unrelated notice and the repeat are forwarded"
    );
}

#[test]
fn the_memory_of_expired_requests_is_bounded() {
    let (catalog, link, forwarded) = scripted(quick(30));
    let mut first_id = 0;
    for n in 0..70 {
        let pending = catalog.storefront().expect("sent");
        sent_at_least(&link, n + 1);
        if n == 0 {
            first_id = link.id_of(0);
        }
        assert_eq!(settle(pending).map(drop), Err(CatalogError::Timeout));
    }
    // The oldest id has been forgotten, so its late error is treated like any other notice.
    link.push(helper_error(Some(first_id), ErrorCode::Busy));
    let end = Instant::now() + PATIENCE;
    while forwarded.lock().expect("sink").is_empty() {
        assert!(Instant::now() < end, "the notice was not forwarded");
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ---------- typed errors ----------

fn error_for(notice: impl FnOnce(u32) -> Notice) -> CatalogError {
    let (catalog, link, _) = plain();
    let pending = catalog.search_songs(&us(), "x", 5, 0).expect("sent");
    sent_at_least(&link, 1);
    link.push(notice(link.id_of(0)));
    settle(pending).expect_err("an error")
}

#[test]
fn dropped_commands_become_typed_errors() {
    for (reason, expected) in [
        (DropReason::NotReady, CatalogError::NotReady),
        (DropReason::Unwritable, CatalogError::Unwritable),
        (DropReason::Busy, CatalogError::Busy),
    ] {
        assert_eq!(error_for(|id| Notice::Dropped { id, reason }), expected);
    }
}

#[test]
fn helper_errors_that_answer_a_request_become_typed_errors() {
    for (code, expected) in [
        (ErrorCode::ResponseFiltered, CatalogError::ResponseFiltered),
        (ErrorCode::ResponseTooLarge, CatalogError::ResponseTooLarge),
        (ErrorCode::RequestBlocked, CatalogError::RequestBlocked),
        (ErrorCode::RateLimited, CatalogError::RateLimited),
        (ErrorCode::Busy, CatalogError::Busy),
        (ErrorCode::ApiFailed, CatalogError::Failed),
        (
            ErrorCode::NotConfigured,
            CatalogError::Helper(ErrorCode::NotConfigured),
        ),
        (
            ErrorCode::MusickitUnavailable,
            CatalogError::Helper(ErrorCode::MusickitUnavailable),
        ),
    ] {
        assert_eq!(
            error_for(|id| helper_error(Some(id), code)),
            expected,
            "{code:?}"
        );
    }
}

#[test]
fn failed_api_results_become_typed_errors() {
    for (status, expected) in [
        (401, CatalogError::Unauthorized),
        (403, CatalogError::Forbidden),
        (404, CatalogError::NotFound),
        (429, CatalogError::RateLimited),
        (500, CatalogError::Server),
        (503, CatalogError::Server),
        (400, CatalogError::Status(400)),
    ] {
        assert_eq!(
            error_for(|id| answer_status(id, status)),
            expected,
            "{status}"
        );
    }
    let coded = |code| ApiResult {
        ok: false,
        status: None,
        data: None,
        code: Some(code),
    };
    assert_eq!(
        error_for(|id| answer(id, coded(ErrorCode::ResponseFiltered))),
        CatalogError::ResponseFiltered
    );
    assert_eq!(
        error_for(|id| answer(id, coded(ErrorCode::ApiFailed))),
        CatalogError::Failed
    );
    let bare = ApiResult {
        ok: false,
        status: None,
        data: None,
        code: None,
    };
    assert_eq!(error_for(|id| answer(id, bare)), CatalogError::Failed);
}

#[test]
fn an_answer_the_parser_rejects_is_a_decode_error() {
    for data in [
        json!({"nope": 1}),
        json!([]),
        json!("text"),
        json!({"results": "x"}),
        json!(null),
    ] {
        assert_eq!(
            error_for(|id| answer_ok(id, data.clone())),
            CatalogError::Decode,
            "{data}"
        );
    }
    let no_data = ApiResult {
        ok: true,
        status: Some(200),
        data: None,
        code: None,
    };
    assert_eq!(error_for(|id| answer(id, no_data)), CatalogError::Decode);
}

#[test]
fn a_hostile_answer_is_decoded_into_clean_text_and_no_fake_tracks() {
    let (catalog, link, _) = plain();
    let pending = catalog.search_songs(&us(), "x", 5, 0).expect("sent");
    sent_at_least(&link, 1);
    let hostile = json!({"results": {"songs": {"data": [
        {"id": "1", "type": "songs", "attributes": {"name": "No Play Params", "artistName": "A"}},
        {"id": "2", "type": "songs", "attributes": {"name": "Ti\u{202e}tle\u{0}", "artistName": "A",
            "playParams": {"id": "2", "kind": "song"}}},
        {"id": "3", "type": "songs", "attributes": {"name": "Wrong id", "artistName": "A",
            "playParams": {"id": "999", "kind": "song"}}},
    ]}}});
    link.push(answer_ok(link.id_of(0), hostile));
    let list = settle(pending).expect("answered");
    assert_eq!(list.songs.len(), 1);
    assert_eq!(list.songs[0].track.title.as_str(), "Title");
    assert_eq!((list.unplayable, list.malformed), (1, 1));
}

#[test]
fn a_send_failure_is_typed_and_takes_no_slot() {
    let (catalog, link, _) = plain();
    link.script().send_error = Some(|| CommandError::Stopped);
    assert!(matches!(catalog.storefront(), Err(CatalogError::Stopped)));
    link.script().send_error = Some(|| CommandError::Reserved);
    assert!(matches!(
        catalog.storefront(),
        Err(CatalogError::InvalidRequest)
    ));
    assert_eq!(catalog.in_flight(), 0);
    link.script().send_error = None;
    assert!(catalog.storefront().is_ok());
}

// ---------- stopping ----------

#[test]
fn a_closed_link_fails_what_waits_and_everything_after() {
    let (catalog, link, _) = plain();
    let waiting = catalog.storefront().expect("sent");
    sent_at_least(&link, 1);
    link.close();
    assert_eq!(settle(waiting).map(drop), Err(CatalogError::Stopped));
    assert!(matches!(catalog.storefront(), Err(CatalogError::Stopped)));
    assert_eq!(catalog.in_flight(), 0);
}

#[test]
fn dropping_the_catalog_fails_what_waits() {
    let (catalog, link, _) = plain();
    let waiting = catalog.storefront().expect("sent");
    sent_at_least(&link, 1);
    drop(catalog);
    assert_eq!(settle(waiting).map(drop), Err(CatalogError::Stopped));
}

/// A link whose notices come through a channel, as the real one's do. It counts how often they are waited for, and with what.
struct Counted {
    notices: Option<std::sync::mpsc::Receiver<Notice>>,
    waits: Arc<Mutex<Vec<Duration>>>,
}

struct CountedNotices(std::sync::mpsc::Receiver<Notice>, Arc<Mutex<Vec<Duration>>>);

impl Notices for CountedNotices {
    fn next(&mut self, wait: Duration) -> LinkRecv {
        self.1.lock().expect("waits").push(wait);
        self.0.next(wait)
    }
}

impl HelperLink for Counted {
    fn send(&self, _: &Command) -> Result<u32, CommandError> {
        Ok(1)
    }

    fn notices(&mut self) -> Box<dyn Notices> {
        let notices = self.notices.take().expect("asked for once");
        Box::new(CountedNotices(notices, Arc::clone(&self.waits)))
    }
}

#[test]
fn a_quiet_link_lets_the_drain_thread_sleep_and_a_notice_or_a_deadline_wakes_it() {
    let (to_link, notices) = std::sync::mpsc::channel();
    let waits: Arc<Mutex<Vec<Duration>>> = Arc::default();
    let (tell, forwarded) = std::sync::mpsc::channel();
    let catalog = Catalog::with_config(
        Counted {
            notices: Some(notices),
            waits: Arc::clone(&waits),
        },
        move |_| {
            let _ = tell.send(Instant::now());
        },
        || {},
        CatalogConfig {
            max_in_flight: MAX_IN_FLIGHT,
            timeout: Duration::from_millis(1_500),
        },
    )
    .expect("starts");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(*waits.lock().expect("waits"), [Duration::from_secs(1)]);

    // A notice is passed on while the thread sleeps, not at its end.
    let sent = Instant::now();
    to_link.send(Notice::RestartSoon).expect("listening");
    let seen = forwarded
        .recv_timeout(Duration::from_millis(400))
        .expect("woken");
    assert!(seen.duration_since(sent) < Duration::from_millis(400));

    // A request that is sent while it sleeps ends at its own deadline.
    let lost = catalog.storefront().expect("sent");
    let started = Instant::now();
    assert_eq!(settle(lost).map(drop), Err(CatalogError::Timeout));
    assert!(started.elapsed() < Duration::from_millis(2_400));
    let asked = waits.lock().expect("waits").len();
    assert!(asked < 10, "{asked} looks in two seconds");
}

#[test]
fn dropping_the_catalog_lets_its_link_go_at_once() {
    let (_to_link, notices) = std::sync::mpsc::channel();
    let alive = Arc::new(Mutex::new(Vec::new()));
    let catalog = Catalog::new(
        Counted {
            notices: Some(notices),
            waits: Arc::clone(&alive),
        },
        |_| {},
        || {},
    )
    .expect("starts");
    // The test, the link and its notices.
    assert_eq!(Arc::strong_count(&alive), 3);
    // Dropped earlier, the thread may not have looked for its link yet, and would find none and end.
    let started = Instant::now();
    while alive.lock().expect("alive").is_empty() {
        assert!(started.elapsed() < Duration::from_secs(10), "never waited");
        std::thread::sleep(Duration::from_millis(1));
    }
    let started = Instant::now();
    drop(catalog);
    assert!(started.elapsed() < Duration::from_millis(500));
    // On a slow computer the sleep can be over by now, and then the thread is gone too.
    assert!(
        Arc::strong_count(&alive) <= 2,
        "at most the sleeping thread"
    );
}

#[test]
fn error_text_carries_no_request_or_response_content() {
    for e in [
        CatalogError::InvalidRequest,
        CatalogError::TooManyInFlight,
        CatalogError::NotReady,
        CatalogError::Unwritable,
        CatalogError::Busy,
        CatalogError::Timeout,
        CatalogError::Stopped,
        CatalogError::ResponseFiltered,
        CatalogError::ResponseTooLarge,
        CatalogError::RequestBlocked,
        CatalogError::RateLimited,
        CatalogError::Unauthorized,
        CatalogError::Forbidden,
        CatalogError::NotFound,
        CatalogError::Server,
        CatalogError::Failed,
        CatalogError::Helper(ErrorCode::Internal),
        CatalogError::Decode,
    ] {
        let text = e.to_string();
        assert!(!text.is_empty() && !text.contains("Internal"), "{text}");
    }
}

// ---------- typed Home and Library browse reads ----------

fn round_trip<T>(
    link: &ScriptedLink,
    pending: Result<Pending<T>, CatalogError>,
    expected: &BrowseRequest,
    answer: Value,
) -> T {
    let pending = pending.expect("browse sent");
    let id = {
        let s = link.script();
        let (id, request) = s.browse_sent.last().expect("browse request recorded");
        assert_eq!(request, expected);
        *id
    };
    link.push(answer_ok(id, answer));
    settle(pending).expect("answered")
}

fn browse_library_song(id: &str, name: &str, mapped: Option<&str>) -> Value {
    let mut params = json!({"kind": "song", "id": id, "isLibrary": true});
    if let Some(catalog) = mapped {
        params["catalogId"] = json!(catalog);
    }
    json!({
        "id": id,
        "type": "library-songs",
        "attributes": {
            "name": name,
            "artistName": "Library Artist",
            "playParams": params
        }
    })
}

#[test]
fn typed_browse_methods_send_their_exact_wire_payloads_and_parse_one_page() {
    let (catalog, link, _) = plain();

    let page = round_trip(
        &link,
        catalog.recommendations(2, 0, None),
        &BrowseRequest::Recommendations(page_request(2, 0, None)),
        json!({
            "data": [{
                "id": "rec.1",
                "type": "personal-recommendation",
                "attributes": {"title": {"stringForDisplay": "Made for You"}, "resourceTypes": ["playlists"]},
                "relationships": {"contents": {"data": [
                    {"id": "pl.1", "type": "playlists", "attributes": {"name": "Mix"}}
                ]}}
            }]
        }),
    );
    assert_eq!(page.groups.len(), 1);
    assert_eq!(page.groups[0].title.as_str(), "Made for You");
    assert!(
        matches!(&page.groups[0].items[0], BrowseItem::Playlist(p) if p.title.as_str() == "Mix")
    );

    let contents = round_trip(
        &link,
        catalog.recommendation_contents(&source_id("rec.1"), 10, 0, Some("pt-BR")),
        &BrowseRequest::RecommendationContents {
            id: "rec.1".into(),
            page: page_request(10, 0, Some("pt-BR")),
        },
        json!({"data": [{"id": "alb.1", "type": "albums", "attributes": {"name": "Album"}}]}),
    );
    assert!(matches!(&contents.items[0], BrowseItem::Album(a) if a.title.as_str() == "Album"));

    let recent = round_trip(
        &link,
        catalog.recent_played(10, 0, None),
        &BrowseRequest::RecentPlayed(page_request(10, 0, None)),
        json!({"data": [
            {"id": "alb.1", "type": "albums", "attributes": {"name": "Album"}},
            {"id": "p.1", "type": "library-playlists", "attributes": {"name": "Lib", "canEdit": true}}
        ]}),
    );
    assert_eq!(recent.items.len(), 2);
    assert!(matches!(&recent.items[1], BrowseItem::LibraryPlaylist(p) if p.can_edit == Some(true)));

    let tracks = round_trip(
        &link,
        catalog.recent_tracks(30, 25, None),
        &BrowseRequest::RecentTracks(page_request(30, 25, None)),
        json!({"data": [
            song("1001", "Recent"),
            browse_library_song("i.abc", "Mapped", Some("2002"))
        ]}),
    );
    assert_eq!(tracks.tracks.len(), 2);
    assert!(
        matches!(&tracks.tracks[0], BrowseTrack::Catalog(s) if s.track.title.as_str() == "Recent")
    );
    match &tracks.tracks[1] {
        BrowseTrack::Library(s) => {
            assert!(s.is_playable());
            assert_eq!(
                s.track.identity,
                TrackIdentity::Catalog(CatalogId::new("2002").expect("id"))
            );
            assert_eq!(
                s.track.library_id.as_ref().map(|l| l.as_str()),
                Some("i.abc")
            );
        }
        other => panic!("not a library track: {other:?}"),
    }

    let heavy = round_trip(
        &link,
        catalog.heavy_rotation(8, 0, None),
        &BrowseRequest::HeavyRotation(page_request(8, 0, None)),
        json!({"data": [
            {"id": "alb.1", "type": "albums", "attributes": {"name": "Heavy Album"}},
            {"id": "pl.1", "type": "playlists", "attributes": {"name": "Heavy Playlist"}}
        ]}),
    );
    assert_eq!(heavy.items.len(), 2);

    let added = round_trip(
        &link,
        catalog.recently_added(25, 0, None),
        &BrowseRequest::RecentlyAdded(page_request(25, 0, None)),
        json!({"data": [browse_library_song("i.up", "Upload", None)]}),
    );
    match &added.items[0] {
        BrowseItem::LibrarySong(s) => assert!(!s.is_playable()),
        other => panic!("not a library song: {other:?}"),
    }

    let songs = round_trip(
        &link,
        catalog.library_songs(25, 0, None),
        &BrowseRequest::LibrarySongs(page_request(25, 0, None)),
        json!({
            "next": "/v1/me/library/songs?offset=25&limit=25",
            "data": [
                browse_library_song("i.abc", "Mapped", Some("2002")),
                browse_library_song("i.up", "Upload", None)
            ]
        }),
    );
    assert_eq!(songs.songs.len(), 2);
    assert!(songs.songs[0].is_playable());
    assert!(!songs.songs[1].is_playable());
    assert_eq!(songs.next_offset, Some(25));

    let albums = round_trip(
        &link,
        catalog.library_albums(25, 0, None),
        &BrowseRequest::LibraryAlbums(page_request(25, 0, None)),
        json!({
            "next": "/v1/me/library/albums?offset=25&limit=25",
            "data": [
                {"id": "l.1", "type": "library-albums", "attributes": {"name": "Library Album", "artistName": "Artist", "trackCount": 9}},
                {"id": "l.up", "type": "library-albums", "attributes": {"name": "Album Only"}}
            ]
        }),
    );
    assert_eq!(albums.albums.len(), 2);
    assert_eq!(albums.albums[0].library_id.as_str(), "l.1");
    assert_eq!(albums.albums[0].track_count, Some(9));
    assert_eq!(albums.next_offset, Some(25));

    let artists = round_trip(
        &link,
        catalog.library_artists(25, 0, None),
        &BrowseRequest::LibraryArtists(page_request(25, 0, None)),
        json!({"data": [
            {"id": "r.1", "type": "library-artists", "attributes": {"name": "Library Artist", "inFavorites": true}},
            {"id": "r.2", "type": "library-artists", "attributes": {"name": "Second Artist"}}
        ]}),
    );
    assert_eq!(artists.artists.len(), 2);
    assert_eq!(artists.artists[0].library_id.as_str(), "r.1");
    assert_eq!(artists.artists[0].in_favorites, Some(true));
    assert_eq!(artists.artists[1].in_favorites, None);

    let artist_albums = round_trip(
        &link,
        catalog.library_artist_albums(&library_id("r.1"), 100, 25, None),
        &BrowseRequest::LibraryArtistAlbums {
            id: "r.1".into(),
            page: page_request(100, 25, None),
        },
        json!({
            "next": "/v1/me/library/artists/r.1/albums?offset=125&limit=100",
            "data": [{"id": "l.1", "type": "library-albums", "attributes": {"name": "Artist Album"}}]
        }),
    );
    assert_eq!(artist_albums.albums.len(), 1);
    assert_eq!(artist_albums.albums[0].title.as_str(), "Artist Album");
    assert_eq!(artist_albums.next_offset, Some(125));

    let playlists = round_trip(
        &link,
        catalog.library_playlists(25, 0, None),
        &BrowseRequest::LibraryPlaylists(page_request(25, 0, None)),
        json!({"data": [{
            "id": "p.1", "type": "library-playlists",
            "attributes": {"name": "Road trip", "canEdit": true, "hasCatalog": false, "isPublic": false}
        }]}),
    );
    assert_eq!(playlists.playlists.len(), 1);
    assert_eq!(playlists.playlists[0].library_id.as_str(), "p.1");
    assert_eq!(playlists.playlists[0].can_edit, Some(true));
    assert_eq!(playlists.playlists[0].has_catalog, Some(false));
    assert_eq!(playlists.playlists[0].is_public, Some(false));

    let playlist_tracks = round_trip(
        &link,
        catalog.library_playlist_tracks(&library_id("p.1"), 100, 25, None),
        &BrowseRequest::LibraryPlaylistTracks {
            id: "p.1".into(),
            page: page_request(100, 25, None),
        },
        json!({
            "next": "/v1/me/library/playlists/p.1/tracks?offset=125&limit=100",
            "data": [song("1", "First"), song("2", "Second")]
        }),
    );
    assert_eq!(playlist_tracks.tracks.len(), 2);
    assert_eq!(playlist_tracks.next_offset, Some(125));

    let album_tracks = round_trip(
        &link,
        catalog.library_album_tracks(&library_id("l.1"), 25, 0, None),
        &BrowseRequest::LibraryAlbumTracks {
            id: "l.1".into(),
            page: page_request(25, 0, None),
        },
        json!({"data": [browse_library_song("i.abc", "Mapped", Some("2002"))]}),
    );
    assert!(matches!(&album_tracks.tracks[0], BrowseTrack::Library(s) if s.is_playable()));

    let catalog_album = round_trip(
        &link,
        catalog.catalog_album_tracks(&us(), &source_id("1440857781"), 25, 0, None),
        &BrowseRequest::CatalogAlbumTracks {
            storefront: "us".into(),
            id: "1440857781".into(),
            page: page_request(25, 0, None),
        },
        json!({"data": [song("1", "Track")]}),
    );
    assert!(
        matches!(&catalog_album.tracks[0], BrowseTrack::Catalog(s) if s.track.title.as_str() == "Track")
    );

    let catalog_playlist = round_trip(
        &link,
        catalog.catalog_playlist_tracks(&us(), &source_id("pl.u-123"), 25, 0, Some("pt-BR")),
        &BrowseRequest::CatalogPlaylistTracks {
            storefront: "us".into(),
            id: "pl.u-123".into(),
            page: page_request(25, 0, Some("pt-BR")),
        },
        json!({"data": [song("2", "Second")]}),
    );
    assert_eq!(catalog_playlist.tracks.len(), 1);

    let genres = round_trip(
        &link,
        catalog.genres(&us(), 20, 0, None),
        &BrowseRequest::Genres {
            storefront: "us".into(),
            page: page_request(20, 0, None),
        },
        json!({"data": [
            {"id": "14", "type": "genres", "attributes": {"name": "Pop"}},
            {"id": "34", "type": "genres", "attributes": {"name": "Music"}}
        ]}),
    );
    assert_eq!(genres.genres.len(), 2);
    assert_eq!(genres.genres[0].name.as_str(), "Pop");

    let charts = round_trip(
        &link,
        catalog.charts(&us(), Some(&source_id("14")), 200, 50, Some("en-US")),
        &BrowseRequest::Charts {
            storefront: "us".into(),
            genre: Some("14".into()),
            page: page_request(200, 50, Some("en-US")),
        },
        json!({"results": {"songs": [{
            "chart": "most-played",
            "data": [song("1", "Chart Song")],
            "next": "/v1/catalog/us/charts?types=songs&chart=most-played&genre=14&limit=200&offset=250"
        }]}}),
    );
    assert_eq!(charts.tracks.len(), 1);
    assert_eq!(charts.next_offset, Some(250));

    let s = link.script();
    assert_eq!(s.browse_sent.len(), 17);
    assert!(s.sent.is_empty(), "no legacy apiRequest was used");
    drop(s);
    assert_eq!(catalog.in_flight(), 0);
}

#[test]
fn browse_cursors_use_the_originating_request_filters_and_accept_the_top_offset_boundary() {
    let (catalog, link, _) = plain();
    let recent_answer = |next: &str| json!({"data": [], "next": next});
    let recent_request = BrowseRequest::RecentPlayed(page_request(10, 0, None));
    let page = round_trip(
        &link,
        catalog.recent_played(10, 0, None),
        &recent_request,
        recent_answer("/v1/me/recent/played?types=stations&offset=10&limit=10"),
    );
    assert_eq!(page.next_offset, None, "conflicting types drops the cursor");
    let page = round_trip(
        &link,
        catalog.recent_played(10, 0, None),
        &recent_request,
        recent_answer(
            "/v1/me/recent/played?types=albums,library-albums,playlists,library-playlists&offset=10&limit=10",
        ),
    );
    assert_eq!(page.next_offset, Some(10));

    let charts_request = BrowseRequest::Charts {
        storefront: "us".into(),
        genre: Some("14".into()),
        page: page_request(200, 0, Some("pt-BR")),
    };
    let chart_answer = |next: &str| json!({"results": {"songs": [{"chart": "most-played", "data": [], "next": next}]}});
    let page = round_trip(
        &link,
        catalog.charts(&us(), Some(&source_id("14")), 200, 0, Some("pt-BR")),
        &charts_request,
        chart_answer(
            "/v1/catalog/us/charts?types=songs&chart=most-played&genre=14&limit=200&offset=200&l=pt-br",
        ),
    );
    assert_eq!(page.next_offset, Some(200));
    let page = round_trip(
        &link,
        catalog.charts(&us(), Some(&source_id("14")), 200, 0, Some("pt-BR")),
        &charts_request,
        chart_answer(
            "/v1/catalog/us/charts?types=songs&chart=most-played&genre=34&limit=200&offset=200&l=pt-BR",
        ),
    );
    assert_eq!(page.next_offset, None, "conflicting genre drops the cursor");
    let page = round_trip(
        &link,
        catalog.charts(&us(), Some(&source_id("14")), 200, 0, Some("pt-BR")),
        &charts_request,
        chart_answer(
            "/v1/catalog/us/charts?types=songs&chart=most-played&genre=14&limit=200&offset=200&l=en-US",
        ),
    );
    assert_eq!(
        page.next_offset, None,
        "conflicting language drops the cursor"
    );

    let songs_request = BrowseRequest::LibrarySongs(page_request(25, 0, None));
    let songs_answer = |next: &str| json!({"data": [], "next": next});
    let page = round_trip(
        &link,
        catalog.library_songs(25, 0, None),
        &songs_request,
        songs_answer("/v1/me/library/songs?offset=1000000000&limit=25"),
    );
    assert_eq!(page.next_offset, Some(1_000_000_000));
    let page = round_trip(
        &link,
        catalog.library_songs(25, 0, None),
        &songs_request,
        songs_answer("/v1/me/library/songs?offset=1000000001&limit=25"),
    );
    assert_eq!(page.next_offset, None);
}

#[test]
fn invalid_browse_requests_never_reach_the_helper() {
    let (catalog, link, _) = plain();
    macro_rules! invalid {
        ($expr:expr) => {{
            let result = $expr;
            assert!(
                matches!(result, Err(CatalogError::InvalidRequest)),
                "accepted {}",
                stringify!($expr)
            );
        }};
    }
    // Limit boundaries per shape.
    invalid!(catalog.recommendations(0, 0, None));
    invalid!(catalog.recommendations(3, 0, None));
    invalid!(catalog.recommendation_contents(&source_id("rec.1"), 0, 0, None));
    invalid!(catalog.recommendation_contents(&source_id("rec.1"), 11, 0, None));
    invalid!(catalog.recent_played(0, 0, None));
    invalid!(catalog.recent_played(11, 0, None));
    invalid!(catalog.recent_tracks(0, 0, None));
    invalid!(catalog.recent_tracks(31, 0, None));
    invalid!(catalog.heavy_rotation(0, 0, None));
    invalid!(catalog.heavy_rotation(9, 0, None));
    invalid!(catalog.recently_added(0, 0, None));
    invalid!(catalog.recently_added(26, 0, None));
    invalid!(catalog.library_songs(0, 0, None));
    invalid!(catalog.library_songs(26, 0, None));
    invalid!(catalog.library_albums(0, 0, None));
    invalid!(catalog.library_albums(26, 0, None));
    invalid!(catalog.library_artists(0, 0, None));
    invalid!(catalog.library_artists(26, 0, None));
    invalid!(catalog.library_playlists(0, 0, None));
    invalid!(catalog.library_playlists(26, 0, None));
    invalid!(catalog.library_playlist_tracks(&library_id("p.1"), 0, 0, None));
    invalid!(catalog.library_playlist_tracks(&library_id("p.1"), 101, 0, None));
    invalid!(catalog.library_album_tracks(&library_id("l.1"), 101, 0, None));
    invalid!(catalog.library_artist_albums(&library_id("r.1"), 0, 0, None));
    invalid!(catalog.library_artist_albums(&library_id("r.1"), 101, 0, None));
    invalid!(catalog.catalog_album_tracks(&us(), &source_id("alb.1"), 101, 0, None));
    invalid!(catalog.catalog_playlist_tracks(&us(), &source_id("pl.1"), 101, 0, None));
    invalid!(catalog.genres(&us(), 0, 0, None));
    invalid!(catalog.genres(&us(), 21, 0, None));
    invalid!(catalog.charts(&us(), None, 0, 0, None));
    invalid!(catalog.charts(&us(), None, 201, 0, None));
    // Offsets above the shared cap.
    invalid!(catalog.library_songs(25, 1_000_000_001, None));
    invalid!(catalog.charts(&us(), None, 10, u32::MAX, None));
    // Language tags.
    let long_language = "a".repeat(36);
    for bad in [
        "EN",
        "e",
        "en_US",
        "en-",
        "pt-BR-",
        "en-US!",
        long_language.as_str(),
    ] {
        invalid!(catalog.library_songs(25, 0, Some(bad)));
    }
    // Resource ids that could add a path segment or fold one.
    for bad in ["a/b", "..", "a..b", "a?b", ".", "---"] {
        invalid!(catalog.recommendation_contents(&source_id(bad), 10, 0, None));
        invalid!(catalog.library_playlist_tracks(&library_id(bad), 25, 0, None));
        invalid!(catalog.library_album_tracks(&library_id(bad), 25, 0, None));
        invalid!(catalog.library_artist_albums(&library_id(bad), 25, 0, None));
        invalid!(catalog.catalog_album_tracks(&us(), &source_id(bad), 25, 0, None));
        invalid!(catalog.catalog_playlist_tracks(&us(), &source_id(bad), 25, 0, None));
        invalid!(catalog.charts(&us(), Some(&source_id(bad)), 10, 0, None));
    }
    // Storefronts that are not a plain two lowercase letter code.
    for bad in ["US", "usa", "u", "u1", "us/..", "us?x=1"] {
        let sf = StorefrontId::new(bad).expect("accepted by the id type");
        invalid!(catalog.catalog_album_tracks(&sf, &source_id("alb.1"), 25, 0, None));
        invalid!(catalog.catalog_playlist_tracks(&sf, &source_id("pl.1"), 25, 0, None));
        invalid!(catalog.genres(&sf, 20, 0, None));
        invalid!(catalog.charts(&sf, None, 10, 0, None));
    }
    {
        let s = link.script();
        assert!(
            s.browse_sent.is_empty(),
            "no invalid browse request was sent"
        );
        assert!(s.sent.is_empty());
    }
    assert_eq!(catalog.in_flight(), 0);
    // The boundaries themselves are valid and go out.
    let boundary = round_trip(
        &link,
        catalog.charts(
            &us(),
            Some(&source_id("14")),
            200,
            1_000_000_000,
            Some("pt-BR"),
        ),
        &BrowseRequest::Charts {
            storefront: "us".into(),
            genre: Some("14".into()),
            page: page_request(200, 1_000_000_000, Some("pt-BR")),
        },
        json!({"results": {"songs": []}}),
    );
    assert!(boundary.tracks.is_empty());
    let long_id = "a".repeat(128);
    let boundary = round_trip(
        &link,
        catalog.library_playlist_tracks(&library_id(&long_id), 100, 0, Some("zh-Hans-CN")),
        &BrowseRequest::LibraryPlaylistTracks {
            id: long_id.clone(),
            page: page_request(100, 0, Some("zh-Hans-CN")),
        },
        json!({"data": []}),
    );
    assert!(boundary.tracks.is_empty());
}

#[test]
fn browse_requests_report_typed_errors_and_free_slots_on_bad_or_mismatched_replies() {
    let (catalog, link, forwarded) = plain();
    // Malformed answer.
    let bad = catalog.library_songs(25, 0, None).expect("sent");
    let id = link.script().browse_sent[0].0;
    link.push(answer_ok(id, json!({"data": "not an array"})));
    assert_eq!(settle(bad).map(drop), Err(CatalogError::Decode));

    // Helper refuses an oversized answer for this request.
    let big = catalog
        .recommendation_contents(&source_id("rec.1"), 10, 0, None)
        .expect("sent");
    let id = link.script().browse_sent.last().expect("sent").0;
    link.push(helper_error(Some(id), ErrorCode::ResponseTooLarge));
    assert_eq!(settle(big).map(drop), Err(CatalogError::ResponseTooLarge));

    // HTTP statuses map to the same typed errors as the other catalog reads.
    for (status, expected) in [
        (401, CatalogError::Unauthorized),
        (403, CatalogError::Forbidden),
        (404, CatalogError::NotFound),
        (429, CatalogError::RateLimited),
        (503, CatalogError::Server),
    ] {
        let pending = catalog.heavy_rotation(8, 0, None).expect("sent");
        let id = link.script().browse_sent.last().expect("sent").0;
        link.push(answer_status(id, status));
        assert_eq!(settle(pending).map(drop), Err(expected), "{status}");
    }

    // Four requests fill the cap; the fifth is refused at once and not sent.
    let first_four: Vec<_> = (0..MAX_IN_FLIGHT)
        .map(|i| {
            catalog
                .recent_played(10, i as u32, None)
                .expect("within the cap")
        })
        .collect();
    let ids: Vec<u32> = {
        let s = link.script();
        s.browse_sent[s.browse_sent.len() - MAX_IN_FLIGHT..]
            .iter()
            .map(|(id, _)| *id)
            .collect()
    };
    assert_eq!(catalog.in_flight(), MAX_IN_FLIGHT);
    assert!(matches!(
        catalog.library_playlists(25, 0, None),
        Err(CatalogError::TooManyInFlight)
    ));
    // A reply with an id nobody waits for is dropped and frees nothing.
    link.push(answer_ok(ids[0] + 1000, json!({"data": []})));
    std::thread::sleep(Duration::from_millis(25));
    assert_eq!(catalog.in_flight(), MAX_IN_FLIGHT);
    // A malformed answer for the first request frees exactly its slot.
    link.push(answer_ok(ids[0], json!({"data": {}})));
    let mut remaining = first_four.into_iter();
    assert_eq!(
        settle(remaining.next().expect("first")).map(drop),
        Err(CatalogError::Decode)
    );
    assert_eq!(catalog.in_flight(), MAX_IN_FLIGHT - 1);
    // A clipped page is a success and frees its slot too.
    let clipped = catalog.library_playlists(25, 0, None).expect("slot freed");
    for (index, pending) in remaining.enumerate() {
        link.push(answer_ok(ids[index + 1], json!({"data": []})));
        assert!(settle(pending).is_ok());
    }
    let clipped_id = link.script().browse_sent.last().expect("sent").0;
    link.push(answer_ok(
        clipped_id,
        json!({"data": [{"id": "p.1", "type": "library-playlists", "attributes": {"name": "Only"}}]}),
    ));
    assert_eq!(settle(clipped).expect("answered").playlists.len(), 1);
    assert_eq!(catalog.in_flight(), 0);
    assert!(forwarded.lock().expect("sink").is_empty());

    // A browse request that never gets an answer times out and frees its slot. Only this one has a short deadline: above,
    // it would also end the four held requests when the computer is slow.
    let (catalog, _link, _forwarded) = scripted(quick(300));
    let timed_out = catalog.genres(&us(), 20, 0, None).expect("sent");
    assert_eq!(settle(timed_out).map(drop), Err(CatalogError::Timeout));
    assert_eq!(catalog.in_flight(), 0);
}

// ---------- against the fake helper process ----------

#[cfg(windows)]
mod wire {
    use super::*;
    use banana_apple::protocol::parse_event;
    use banana_win32::{KillOnCloseJob, SpawnRequest, spawn_in_job};
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{BufRead, BufReader, Write};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc::{self, Receiver};

    static SANDBOX: AtomicU32 = AtomicU32::new(0);

    /// The fake helper example, built next to the test executables by `cargo test --workspace`.
    fn fake_helper() -> PathBuf {
        let exe = std::env::current_exe().expect("test exe");
        let path = exe
            .parent()
            .and_then(std::path::Path::parent)
            .expect("target dir")
            .join("examples")
            .join(format!("fake_helper{}", std::env::consts::EXE_SUFFIX));
        assert!(
            path.is_file(),
            "the fake helper is not built: run `cargo test --workspace` or `cargo build -p banana-apple --example fake_helper`"
        );
        path
    }

    /// A link to the fake helper process, speaking the real wire protocol over its pipes.
    struct PipeLink {
        stdin: Mutex<File>,
        next_id: AtomicU32,
        notices: Option<Receiver<Notice>>,
        _child: banana_win32::ChildProcess,
        _job: KillOnCloseJob,
    }

    impl HelperLink for PipeLink {
        fn send(&self, command: &Command) -> Result<u32, CommandError> {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let line = command.encode(id)?;
            let mut stdin = self.stdin.lock().expect("stdin");
            stdin
                .write_all(line.as_bytes())
                .and_then(|()| stdin.flush())
                .map_err(|_| CommandError::Stopped)?;
            Ok(id)
        }

        fn notices(&mut self) -> Box<dyn Notices> {
            Box::new(self.notices.take().expect("asked for once"))
        }
    }

    struct Helper {
        dir: PathBuf,
    }

    impl Helper {
        fn new() -> Self {
            let n = SANDBOX.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("banana-catalog-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("sandbox");
            std::fs::write(dir.join("mode"), "api-apple").expect("mode file");
            Self { dir }
        }

        fn link(&self) -> PipeLink {
            let job = KillOnCloseJob::new().expect("job");
            let args = [
                OsString::from(self.dir.as_os_str()),
                OsString::from(format!("--data-dir={}", self.dir.display())),
            ];
            let exe = fake_helper();
            let started = spawn_in_job(
                &job,
                &SpawnRequest {
                    exe: &exe,
                    args: &args,
                    env: &[],
                },
            )
            .expect("the fake helper starts");
            let (tx, rx) = mpsc::channel();
            let stdout = started.stdout;
            std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if line.trim().is_empty() {
                        continue;
                    }
                    if let Ok(received) = parse_event(&line) {
                        let _ = tx.send(Notice::Event(received));
                    }
                }
            });
            PipeLink {
                stdin: Mutex::new(started.stdin),
                next_id: AtomicU32::new(1),
                notices: Some(rx),
                _child: started.process,
                _job: job,
            }
        }

        /// The `apiRequest` lines the helper logged, as `path term`.
        fn logged_requests(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("received.log"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.strip_prefix("apiRequest ").map(str::to_owned))
                .collect()
        }

        fn wait_for_requests(&self, count: usize) {
            let end = Instant::now() + PATIENCE;
            while self.logged_requests().len() < count {
                assert!(
                    Instant::now() < end,
                    "the helper did not log {count} requests"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn start(config: CatalogConfig) -> (Helper, Catalog, Forwarded) {
        let helper = Helper::new();
        let forwarded: Forwarded = Arc::default();
        let sink = Arc::clone(&forwarded);
        let catalog = Catalog::with_config(
            helper.link(),
            move |notice| sink.lock().expect("sink").push(notice),
            || {},
            config,
        )
        .expect("catalog starts");
        (helper, catalog, forwarded)
    }

    fn title(p: Pending<banana_api::apple_json::SongList>) -> String {
        settle(p).expect("answered").songs[0]
            .track
            .title
            .as_str()
            .to_owned()
    }

    #[test]
    fn replies_that_come_back_in_reverse_order_reach_the_right_requests() {
        let (helper, catalog, _) = start(CatalogConfig::default());
        let a = catalog.search_songs(&us(), "hold-a", 5, 0).expect("a");
        let b = catalog.search_songs(&us(), "hold-b", 5, 0).expect("b");
        let c = catalog.search_songs(&us(), "hold-c", 5, 0).expect("c");
        // Nothing is answered yet: the helper holds the three until `release`, then answers c, b, a and the release itself.
        helper.wait_for_requests(3);
        assert!(a.try_result().is_none() && b.try_result().is_none() && c.try_result().is_none());
        let release = catalog
            .search_songs(&us(), "release", 5, 0)
            .expect("release");
        assert_eq!(title(release), "release");
        assert_eq!(title(c), "hold-c");
        assert_eq!(title(b), "hold-b");
        assert_eq!(title(a), "hold-a");
        let logged = helper.logged_requests();
        assert_eq!(logged.len(), 4);
        assert!(
            logged
                .iter()
                .all(|l| l.starts_with("/v1/catalog/us/search "))
        );
    }

    #[test]
    fn a_reply_the_helper_never_sends_times_out() {
        let (helper, catalog, _) = start(quick(400));
        let lost = catalog.search_songs(&us(), "lost-1", 5, 0).expect("sent");
        helper.wait_for_requests(1);
        let started = Instant::now();
        assert_eq!(settle(lost).map(drop), Err(CatalogError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(catalog.in_flight(), 0);
        // The helper is still fine: the next request is answered.
        let after = catalog.search_songs(&us(), "after", 5, 0).expect("sent");
        assert_eq!(title(after), "after");
    }

    #[test]
    fn four_lost_requests_fill_the_cap_and_the_fifth_is_not_sent() {
        let (helper, catalog, _) = start(quick(500));
        let lost: Vec<_> = (0..MAX_IN_FLIGHT)
            .map(|i| {
                catalog
                    .search_songs(&us(), &format!("lost-{i}"), 5, 0)
                    .expect("within the cap")
            })
            .collect();
        let fifth = catalog.search_songs(&us(), "five", 5, 0);
        assert!(matches!(fifth, Err(CatalogError::TooManyInFlight)));
        helper.wait_for_requests(MAX_IN_FLIGHT);
        for p in lost {
            assert_eq!(settle(p).map(drop), Err(CatalogError::Timeout));
        }
        let after = catalog
            .search_songs(&us(), "five", 5, 0)
            .expect("the slots are free again");
        assert_eq!(title(after), "five");
        let logged = helper.logged_requests();
        assert_eq!(
            logged.len(),
            MAX_IN_FLIGHT + 1,
            "the refused request never reached the helper: {logged:?}"
        );
    }

    #[test]
    fn a_late_reply_is_ignored_and_the_next_request_still_gets_its_own() {
        let (helper, catalog, forwarded) = start(quick(300));
        let held = catalog
            .search_songs(&us(), "hold-late", 5, 0)
            .expect("sent");
        helper.wait_for_requests(1);
        assert_eq!(settle(held).map(drop), Err(CatalogError::Timeout));
        // `release` makes the helper emit the held (now late) reply first, then the reply to `release`.
        let release = catalog.search_songs(&us(), "release", 5, 0).expect("sent");
        assert_eq!(title(release), "release");
        std::thread::sleep(Duration::from_millis(50));
        let seen = forwarded.lock().expect("sink");
        assert!(
            seen.iter()
                .all(|n| !matches!(n, Notice::Event(r) if matches!(r.event, Event::ApiResult(_)))),
            "an answer for a finished request was passed on: {seen:?}"
        );
    }

    #[test]
    fn the_helpers_refusals_and_failures_map_to_typed_errors() {
        let (_helper, catalog, _) = start(CatalogConfig::default());
        for (term, expected) in [
            ("filtered", CatalogError::ResponseFiltered),
            ("blocked", CatalogError::RequestBlocked),
            ("busy", CatalogError::Busy),
            ("notfound", CatalogError::NotFound),
            ("limited", CatalogError::RateLimited),
            ("garbage", CatalogError::Decode),
        ] {
            let pending = catalog.search_songs(&us(), term, 5, 0).expect("sent");
            assert_eq!(settle(pending).map(drop), Err(expected), "{term}");
        }
        let unplayable = catalog
            .search_songs(&us(), "unplayable", 5, 0)
            .expect("sent");
        let list = settle(unplayable).expect("answered");
        assert_eq!((list.songs.len(), list.unplayable), (1, 1));
        assert_eq!(list.songs[0].track.title.as_str(), "unplayable");
    }

    #[test]
    fn storefront_song_and_songs_work_over_the_wire() {
        let (helper, catalog, _) = start(CatalogConfig::default());
        assert_eq!(
            settle(catalog.storefront().expect("sent"))
                .expect("storefront")
                .as_str(),
            "us"
        );
        assert_eq!(
            title(catalog.song(&us(), &catalog_id("4242")).expect("sent")),
            "Song 4242"
        );
        let ids = [catalog_id("1"), catalog_id("2"), catalog_id("3")];
        let list = settle(catalog.songs(&us(), &ids).expect("sent")).expect("answered");
        let titles: Vec<&str> = list.songs.iter().map(|s| s.track.title.as_str()).collect();
        assert_eq!(titles, ["Song 1", "Song 2", "Song 3"]);
        helper.wait_for_requests(3);
    }
}
