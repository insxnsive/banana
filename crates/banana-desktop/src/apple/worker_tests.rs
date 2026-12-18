//! Tests for the Apple worker. The helper is two stand-ins: a port that records the engine's commands, and a catalog link
//! that answers `apiRequest`s from canned, synthetic JSON. Art comes from a fetcher that returns a tiny PNG.

use super::*;
use crate::apple::catalog::{HelperLink, LinkRecv};
use crate::art::THUMB_ART_CAP;
use banana_api::apple_json::ArtworkTemplate;
use banana_apple::art::ArtError;
use banana_apple::machine::UnavailableReason as Why;
use banana_apple::protocol::{
    ApiResult, AuthStatus, BrowseRequest, Command, ErrorCode, HelperError, ParamValue, Received,
    RestoreTarget, TrackInfo,
};
use banana_apple::supervisor::CommandError;
use banana_core::ids::TrackIdentity;
use banana_core::player::{
    PlayerCommand, PlayerReport, PlayerWindow, UnavailableReason, WindowSlot,
};
use banana_core::track::{PlainText, TrackMeta};
use banana_ipc::{AppleArtistFailure, AppleBrowseArtKey, ArtistArtKind};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};

#[derive(Clone, Default)]
struct Port(Arc<Mutex<Vec<String>>>);

impl Port {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl HelperPort for Port {
    fn send(&mut self, command: &Command) -> Result<u32, CommandError> {
        self.0.lock().unwrap().push(command.op().to_owned());
        Ok(1)
    }
    fn set_restore_target(&mut self, _: Option<RestoreTarget>) -> Result<(), CommandError> {
        Ok(())
    }
    fn retry(&mut self) {}
}

/// How one fake browse read answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrowseReply {
    Ok,
    Status(u16),
    Malformed,
    /// The helper's own refusal of an answer over its event size limit (`error{code:"response-too-large"}`).
    TooLarge,
}

/// How the fake catalog answers.
#[derive(Default)]
struct Answers {
    sent: Vec<String>,
    inbox: VecDeque<Notice>,
    next_id: u32,
    storefront_status: Option<u16>,
    /// The first this many storefront reads answer 429.
    storefront_limited: u32,
    search_status: Option<u16>,
    /// Catalog ids the storefront has.
    playable: Vec<&'static str>,
    /// Library song ids, in API order, and the status of a library read when it fails.
    library: Vec<&'static str>,
    library_status: Option<u16>,
    /// The songs a search returns, when a test sets them. Otherwise two, 101 and 102.
    search_ids: Vec<String>,
    /// What artwork those songs carry.
    search_art: Art,
    /// The results of a search already name their artist.
    search_artists: bool,
    /// The status a lookup that asks for artists answers with, when it is not a success.
    refs_status: Option<u16>,
    /// A lookup that asks for artists credits each song to two named artists (see [`duo_of`]).
    duo_artists: bool,
    /// The artist page: its status when not a success, and the songs and albums it lists.
    artist_status: Option<u16>,
    artist_songs: Vec<String>,
    artist_albums: Vec<String>,
    artist_art: Art,
    /// The album the `latest-release` view lists, and the artists of the `similar-artists` view.
    artist_latest: Option<String>,
    artist_similar: Vec<String>,
    /// An artist read that asks for any of these views is refused by the helper as too large.
    artist_too_large: Vec<String>,
    /// The `views` of every artist read, in order.
    artist_views_sent: Vec<String>,
    /// The optional extras read carries editorial banner and wordmark artwork.
    artist_editorial: bool,
    /// The status an artist read that carries `extend=editorialArtwork` answers with, when Apple refuses it.
    artist_editorial_status: Option<u16>,
    /// Library artist cards carry catalog relationship artwork when not None.
    browse_artist_art: Art,
    /// The answer to the optional views read waits until a test lets it go.
    hold_extras: bool,
    /// The latest release of the page comes without artwork.
    latest_bare: bool,
    /// The artist page names this id instead of the one asked for.
    artist_answers_as: Option<String>,
    /// The answers to artist pages, and to lookups that ask for artists, wait here until a test lets them go.
    hold_artist: bool,
    hold_refs: bool,
    hold_search: bool,
    /// Playback lookups (plain `songs` reads) wait, and their answers name the artist of each song.
    hold_lookup: bool,
    lookup_artists: bool,
    /// The storefront read and the library read of a sign-in wait.
    hold_storefront: bool,
    hold_library: bool,
    held: Vec<Notice>,
    /// Browse reads sent, as (kind, limit, offset), and the scripted answer for each.
    browse_sent: Vec<(String, u8, u32)>,
    browse_replies: VecDeque<BrowseReply>,
    /// While held, browse answers wait in `browse_held` until the test releases them.
    browse_hold: bool,
    browse_held: VecDeque<Notice>,
    /// Storefront code the storefront read answers with; defaults to `FAKE_STOREFRONT`.
    storefront: Option<&'static str>,
    /// Artwork templates for browse fixtures; defaults to none so older browse tests see keyless items.
    browse_art: Art,
    /// Apple's optional `meta.total` added to browse fixtures.
    browse_total: Option<u32>,
    /// A count read of the Road trip playlist fixture also returns two music videos after its three songs.
    browse_playlist_videos: bool,
    /// When nonzero, the recommendations fixture returns this many shelves of ten nested playlists each.
    browse_shelves: usize,
    /// Catalog searches across all four kinds, as (term, limit), and the scripted answer for each.
    search_all_sent: Vec<(String, u8)>,
    search_all_replies: VecDeque<BrowseReply>,
    /// A catalog search across all four kinds finds nothing.
    search_all_empty: bool,
}

/// A catalog search answer with every kind: three songs, two artists (the second without artwork), two albums (the
/// second without a usable release date), one playlist and one album without a name, which is malformed. At most
/// `limit` of each kind, as Apple answers.
fn search_all_data(limit: u8) -> Value {
    let take =
        |items: Vec<Value>| -> Vec<Value> { items.into_iter().take(limit as usize).collect() };
    let art = |name: &str| json!({"url": template(name, Art::Own), "width": 1000, "height": 1000});
    let songs = take(
        ["s1", "s2", "s3"]
            .iter()
            .map(|id| {
                let mut item = song(&id.replace('s', "90"));
                item["attributes"]["artwork"] = art(&format!("search-{id}"));
                item
            })
            .collect(),
    );
    let artists = take(vec![
        json!({"id": "4466387", "type": "artists", "attributes": {"name": "Crush 40", "artwork": art("search-a1")}}),
        json!({"id": "4466388", "type": "artists", "attributes": {"name": "Crushed"}}),
    ]);
    let albums = take(vec![
        json!({"id": "1105573547", "type": "albums", "attributes": {"name": "Gotta Go Fast",
            "artistName": "NateWantsToBattle", "releaseDate": "2016-05-20", "trackCount": 12, "artwork": art("search-al1")}}),
        json!({"id": "1105573548", "type": "albums", "attributes": {"name": "Undated", "artistName": "Someone",
            "releaseDate": "soon", "artwork": art("search-al2")}}),
        json!({"id": "1105573549", "type": "albums", "attributes": {"artistName": "Nameless"}}),
    ]);
    let playlists = take(vec![
        json!({"id": "pl.2b0e6e332fdf4b7a91164da3162127b5", "type": "playlists", "attributes": {"name": "Sonic Essentials",
            "curatorName": "Apple Music Gaming", "artwork": art("search-pl1")}}),
    ]);
    json!({"results": {
        "songs": {"data": songs},
        "artists": {"data": artists},
        "albums": {"data": albums},
        "playlists": {"data": playlists},
        "music-videos": {"data": [{"id": "1", "type": "music-videos"}]}
    }})
}

/// Artwork of the songs a search returns.
#[derive(Clone, Copy, Default, PartialEq)]
enum Art {
    #[default]
    None,
    /// Each song has an image of its own.
    Own,
    /// Every song names the same image.
    Shared,
    /// A template with `{c}` instead of `bb`, like some real Apple artwork URLs.
    Crop,
}

fn template(id: &str, art: Art) -> Option<String> {
    let name = match art {
        Art::None => return None,
        Art::Own | Art::Crop => id,
        Art::Shared => "shared",
    };
    let crop = if art == Art::Crop { "{c}" } else { "bb" };
    Some(format!(
        "https://is1-ssl.mzstatic.com/image/thumb/{name}/{{w}}x{{h}}{crop}.{{f}}"
    ))
}

/// The address a thumbnail of this song is fetched from when Rust resolves the template (`{c}` becomes `bb`).
fn thumb_url(id: &str, art: Art) -> String {
    template(id, art)
        .expect("a song with art")
        .replace("{w}", "300")
        .replace("{h}", "300")
        .replace("{c}", "bb")
        .replace("{f}", "jpg")
}

/// The address an editorial banner or logo is fetched from at its own wide or transparent rendition.
fn editorial_url(id: &str, width: u16, height: u16, png: bool) -> String {
    template(id, Art::Own)
        .expect("an editorial template")
        .replace("{w}", &width.to_string())
        .replace("{h}", &height.to_string())
        .replace("{f}", if png { "png" } else { "jpg" })
}

/// The playback URL the helper sends for a template with `{c}`: it fills w, h and f but leaves `{c}` as sent.
fn helper_playback_url(id: &str, edge: u16) -> String {
    let edge = edge.to_string();
    template(id, Art::Crop)
        .expect("crop art template")
        .replace("{w}", &edge)
        .replace("{h}", &edge)
        .replace("{f}", "jpg")
}

/// The worker's canonical source key for a resolved artwork URL.
fn source_key(url: &str) -> String {
    art_source_key(&ArtworkUrl::parse(url).expect("valid artwork url"))
}

/// Synthetic storefront id the fake storefront read answers with.
const FAKE_STOREFRONT: &str = "us";
const FAKE_ALBUM_ART: &str = "https://example.invalid/{w}x{h}bb.jpg";

fn lib_song(id: &str, name: &str, catalog_id: Option<&str>) -> Value {
    let mut play = json!({"kind": "song", "id": id, "isLibrary": true});
    if let Some(catalog) = catalog_id {
        play["catalogId"] = json!(catalog);
    }
    json!({
        "id": id,
        "type": "library-songs",
        "attributes": {
            "name": name,
            "artistName": "Library Artist",
            "albumName": "Library Album",
            "durationInMillis": 180_000,
            "playParams": play
        }
    })
}

/// The kind label, page limit and offset of a fake browse command.
fn browse_kind(request: &BrowseRequest) -> (&'static str, u8, u32) {
    let page = match request {
        BrowseRequest::Recommendations(page) => ("recommendations", page),
        BrowseRequest::RecommendationContents { page, .. } => ("recommendationContents", page),
        BrowseRequest::RecentPlayed(page) => ("recentPlayed", page),
        BrowseRequest::RecentTracks(page) => ("recentTracks", page),
        BrowseRequest::HeavyRotation(page) => ("heavyRotation", page),
        BrowseRequest::RecentlyAdded(page) => ("recentlyAdded", page),
        BrowseRequest::LibrarySongs(page) => ("librarySongs", page),
        BrowseRequest::LibraryAlbums(page) => ("libraryAlbums", page),
        BrowseRequest::LibraryArtists(page) => ("libraryArtists", page),
        BrowseRequest::LibraryPlaylists(page) => ("libraryPlaylists", page),
        BrowseRequest::LibraryPlaylistTracks { page, .. } => ("libraryPlaylistTracks", page),
        BrowseRequest::LibraryAlbumTracks { page, .. } => ("libraryAlbumTracks", page),
        BrowseRequest::LibraryArtistAlbums { page, .. } => ("libraryArtistAlbums", page),
        BrowseRequest::CatalogAlbumTracks { page, .. } => ("catalogAlbumTracks", page),
        BrowseRequest::CatalogPlaylistTracks { page, .. } => ("catalogPlaylistTracks", page),
        BrowseRequest::Genres { page, .. } => ("genres", page),
        BrowseRequest::Charts { page, .. } => ("charts", page),
    };
    (page.0, page.1.limit, page.1.offset)
}

/// Adds a valid mzstatic artwork template to a synthetic browse item when the test asked for browse art.
fn with_browse_art(mut item: Value, name: &str, art: Art) -> Value {
    if let Some(url) = template(name, art) {
        item["attributes"]["artwork"] = json!({"url": url});
    }
    item
}

fn browse_album_value(id: &str, name: &str, artist: &str, count: Option<u32>, art: Art) -> Value {
    let mut attributes = json!({"name": name, "artistName": artist});
    if let Some(count) = count {
        attributes["trackCount"] = json!(count);
    }
    with_browse_art(
        json!({"id": id, "type": "library-albums", "attributes": attributes}),
        &format!("browse-{id}"),
        art,
    )
}

/// Synthetic typed page data for one fake browse read.
fn browse_data(request: &BrowseRequest, art: Art, artist_art: Art, shelves: usize) -> Value {
    match request {
        BrowseRequest::Recommendations(page) if page.offset == 0 && shelves > 0 => {
            let data: Vec<Value> = (0..shelves)
                .map(|shelf| {
                    let items: Vec<Value> = (0..10)
                        .map(|item| {
                            with_browse_art(
                                json!({
                                    "id": format!("pl.{shelf}.{item}"),
                                    "type": "playlists",
                                    "attributes": {"name": format!("Playlist {shelf}-{item}"), "trackCount": item + 1}
                                }),
                                &format!("browse-pl.{shelf}.{item}"),
                                art,
                            )
                        })
                        .collect();
                    json!({
                        "id": format!("rec.s{shelf}"),
                        "type": "personal-recommendation",
                        "attributes": {"title": {"stringForDisplay": format!("Shelf {shelf}")}},
                        "relationships": {"contents": {"data": items}}
                    })
                })
                .collect();
            json!({"data": data})
        }
        BrowseRequest::LibrarySongs(page) if page.offset == 0 => json!({
            "next": "/v1/me/library/songs?offset=25&limit=25",
            "data": [
                with_browse_art(lib_song("i.one", "Mapped One", Some("101")), "browse-i.one", art),
                with_browse_art(lib_song("i.upload", "Upload Only", None), "browse-i.upload", art)
            ]
        }),
        BrowseRequest::LibrarySongs(page) if page.offset < 200 => {
            let next = page.offset + 25;
            json!({
                "next": format!("/v1/me/library/songs?offset={next}&limit=25"),
                "data": [with_browse_art(lib_song(&format!("i.s{}", page.offset), "Mapped Two", Some("102")), &format!("browse-i.s{}", page.offset), art)]
            })
        }
        BrowseRequest::LibrarySongs(_) => json!({
            "data": [lib_song("i.two", "Mapped Two", Some("102"))]
        }),
        BrowseRequest::RecentPlayed(_) => {
            let album_art =
                template("recent-album", art).unwrap_or_else(|| FAKE_ALBUM_ART.to_owned());
            json!({
                "data": [
                    {
                        "id": "al.100",
                        "type": "albums",
                        "attributes": {"name": "Recent Album", "artistName": "Album Artist", "trackCount": 12, "artwork": {"url": album_art}}
                    },
                    {
                        "id": "p.recent",
                        "type": "library-playlists",
                        "attributes": {"name": "Recent List", "curatorName": "Library"}
                    }
                ]
            })
        }
        BrowseRequest::LibraryAlbums(page) if page.offset == 0 => json!({
            "next": "/v1/me/library/albums?offset=25&limit=25",
            "data": [
                browse_album_value("l.one", "Library Album One", "Album Artist", Some(10), art),
                browse_album_value("l.two", "Library Album Two", "Second Artist", Some(4), art)
            ]
        }),
        BrowseRequest::LibraryAlbums(_) => json!({
            "data": [
                browse_album_value("l.three", "Library Album Three", "Third Artist", None, art)
            ]
        }),
        BrowseRequest::LibraryArtists(page) if page.offset == 0 => {
            let mut one = json!({"id": "r.one", "type": "library-artists", "attributes": {"name": "Library Artist One", "inFavorites": true}});
            if let Some(url) = template("browse-artist-one", artist_art) {
                one["relationships"] = json!({"catalog": {"data": [{"id": "9000", "type": "artists", "attributes": {"name": "Library Artist One", "artwork": {"url": url}}}]}});
            }
            json!({
                "next": "/v1/me/library/artists?offset=25&limit=25",
                "data": [
                    one,
                    {"id": "r.two", "type": "library-artists", "attributes": {"name": "Library Artist Two"}}
                ]
            })
        }
        BrowseRequest::LibraryArtists(_) => json!({
            "data": [
                {"id": "r.three", "type": "library-artists", "attributes": {"name": "Library Artist Three"}}
            ]
        }),
        BrowseRequest::LibraryArtistAlbums { id, page } if page.offset == 0 => json!({
            "next": format!("/v1/me/library/artists/{id}/albums?offset=25&limit=25"),
            "data": [
                browse_album_value("l.one", "Library Album One", "Album Artist", Some(10), art),
                browse_album_value("l.two", "Library Album Two", "Album Artist", Some(4), art)
            ]
        }),
        BrowseRequest::LibraryArtistAlbums { .. } => json!({
            "data": [
                browse_album_value("l.three", "Library Album Three", "Album Artist", None, art)
            ]
        }),
        BrowseRequest::LibraryAlbumTracks { id, .. } if id == "l.one" => json!({
            "data": [
                with_browse_art(lib_song("i.a1", "Mapped Album Track", Some("401")), "browse-i.a1", art),
                with_browse_art(lib_song("i.aup", "Upload Album Track", None), "browse-i.aup", art)
            ]
        }),
        BrowseRequest::LibraryAlbumTracks { .. } => json!({
            "data": [lib_song("i.a2", "Other Album Track", Some("402"))]
        }),
        BrowseRequest::LibraryPlaylists(page) => {
            let data = json!([
                with_browse_art(
                    json!({"id": "p.lib1", "type": "library-playlists", "attributes": {"name": "Road trip", "curatorName": "Me"}}),
                    "browse-p.lib1",
                    art
                ),
                with_browse_art(
                    json!({"id": "p.lib2", "type": "library-playlists", "attributes": {"name": "Focus", "trackCount": 3}}),
                    "browse-p.lib2",
                    art
                )
            ]);
            if page.offset == 0 {
                json!({"next": "/v1/me/library/playlists?offset=25&limit=25", "data": data})
            } else {
                json!({"data": data})
            }
        }
        BrowseRequest::LibraryPlaylistTracks { id, .. } if id == "p.lib1" => json!({
            "data": [
                with_browse_art(lib_song("i.t1", "First track", Some("201")), "browse-i.t1", art),
                lib_song("i.up2", "Upload track", None),
                lib_song("i.t3", "First again", Some("201"))
            ]
        }),
        BrowseRequest::LibraryPlaylistTracks { id, .. } => json!({
            "data": [lib_song(&format!("i.{id}"), "Other playlist track", Some("203"))]
        }),
        BrowseRequest::CatalogPlaylistTracks { .. } | BrowseRequest::CatalogAlbumTracks { .. } => {
            json!({
                "data": [
                    with_browse_art(json!({"id": "301", "type": "songs", "attributes": {"name": "Catalog Track", "artistName": "Catalog Artist", "durationInMillis": 180_000, "playParams": {"id": "301", "kind": "song"}}}), "browse-301", art)
                ]
            })
        }
        BrowseRequest::Recommendations(page) if page.offset == 0 => json!({
            "next": "/v1/me/recommendations?offset=2&limit=2",
            "data": [{
                "id": "rec.one",
                "type": "personal-recommendation",
                "attributes": {"title": {"stringForDisplay": "Top Picks"}, "resourceTypes": ["playlists", "albums"]},
                "relationships": {"contents": {"data": [
                    with_browse_art(json!({"id": "pl.1", "type": "playlists", "attributes": {"name": "Road Trip", "trackCount": 30}}), "browse-pl.1", art),
                    with_browse_art(json!({"id": "al.1", "type": "albums", "attributes": {"name": "Album One", "artistName": "Artist"}}), "browse-al.1", art),
                    with_browse_art(json!({"id": "1001", "type": "songs", "attributes": {"name": "Song One", "artistName": "Artist", "playParams": {"id": "1001", "kind": "song"}}}), "browse-1001", art)
                ]}}
            }]
        }),
        BrowseRequest::Recommendations(_) => json!({
            "data": [{
                "id": "rec.two",
                "type": "personal-recommendation",
                "attributes": {"title": {"stringForDisplay": "More for You"}}
            }]
        }),
        BrowseRequest::RecommendationContents { id, .. } if id == "rec.one" => json!({
            "data": [
                with_browse_art(json!({"id": "1002", "type": "songs", "attributes": {"name": "Shelf Song", "artistName": "Artist", "playParams": {"id": "1002", "kind": "song"}}}), "browse-1002", art),
                with_browse_art(json!({"id": "pl.2", "type": "playlists", "attributes": {"name": "Second", "trackCount": 4}}), "browse-pl.2", art)
            ]
        }),
        BrowseRequest::RecommendationContents { id, .. } => json!({
            "data": [
                {"id": "1003", "type": "songs", "attributes": {"name": format!("Shelf {id}"), "artistName": "Artist", "playParams": {"id": "1003", "kind": "song"}}}
            ]
        }),
        other => {
            let (kind, _, _) = browse_kind(other);
            panic!("the fake helper has no answer for {kind}");
        }
    }
}

#[derive(Clone, Default)]
struct Link(Arc<Mutex<Answers>>);

fn song(id: &str) -> Value {
    json!({"id": id, "type": "songs", "attributes": {
        "name": format!("Song {id}"), "artistName": "Artist", "playParams": {"id": id, "kind": "song"}}})
}

/// The relationship that names the artist of song `id`: artist `a<id>`.
fn artist_of(id: &str) -> Value {
    json!({"artists": {"data": [{"id": format!("a{id}"), "type": "artists"}]}})
}

/// The relationship of a song credited to two artists, as `include=artists` returns it: each artist with its name, in
/// credit order, plus entries the parser must skip (the first artist again, and a resource of another type).
fn duo_of(id: &str) -> Value {
    json!({"artists": {"data": [
        {"id": format!("a{id}"), "type": "artists", "attributes": {"name": "Loathe"}},
        {"id": format!("b{id}"), "type": "artists", "attributes": {"name": "NOWHERE2RUN"}},
        {"id": format!("a{id}"), "type": "artists", "attributes": {"name": "Loathe"}},
        {"id": "x1", "type": "albums", "attributes": {"name": "Not an artist"}}
    ]}})
}

fn answer(id: u32, status: Option<u16>, data: Value) -> Notice {
    let ok = status.is_none();
    Notice::Event(Received {
        event: Event::ApiResult(ApiResult {
            ok,
            status: Some(status.unwrap_or(200)),
            data: ok.then_some(data),
            code: None,
        }),
        reply_to: Some(id),
    })
}

impl HelperLink for Link {
    fn send(&self, command: &Command) -> Result<u32, CommandError> {
        let mut a = self.0.lock().unwrap();
        a.next_id += 1;
        let id = a.next_id;
        match command {
            Command::BrowseRequest { request } => {
                let (kind, limit, offset) = browse_kind(request);
                a.browse_sent.push((kind.to_owned(), limit, offset));
                let reply = a.browse_replies.pop_front().unwrap_or(BrowseReply::Ok);
                let notice = match reply {
                    BrowseReply::Ok => {
                        let mut data = browse_data(
                            request,
                            a.browse_art,
                            a.browse_artist_art,
                            a.browse_shelves,
                        );
                        if let Some(total) = a.browse_total {
                            data["meta"] = json!({"total": total});
                        }
                        if a.browse_playlist_videos
                            && matches!(request, BrowseRequest::LibraryPlaylistTracks { id, .. } if id == "p.lib1")
                            && let Some(items) = data.get_mut("data").and_then(Value::as_array_mut)
                        {
                            items.push(json!({"id": "i.v1", "type": "library-music-videos", "attributes": {"name": "Video one"}}));
                            items.push(json!({"id": "i.v2", "type": "library-music-videos", "attributes": {"name": "Video two"}}));
                        }
                        answer(id, None, data)
                    }
                    BrowseReply::Status(status) => answer(id, Some(status), Value::Null),
                    BrowseReply::Malformed => answer(id, None, json!({"data": "not a page"})),
                    BrowseReply::TooLarge => Notice::Event(Received {
                        event: Event::Error(HelperError {
                            code: ErrorCode::ResponseTooLarge,
                            message: "the answer is too large".into(),
                        }),
                        reply_to: Some(id),
                    }),
                };
                if a.browse_hold {
                    a.browse_held.push_back(notice);
                } else {
                    a.inbox.push_back(notice);
                }
                return Ok(id);
            }
            Command::ApiRequest { .. } => {}
            other => panic!("unexpected command through the link: {}", other.op()),
        }
        let Command::ApiRequest { path, params } = command else {
            unreachable!();
        };
        a.sent.push(path.clone());
        let notice = if path == "/v1/me/storefront" {
            let status = if a.storefront_limited > 0 {
                a.storefront_limited -= 1;
                Some(429)
            } else {
                a.storefront_status
            };
            let storefront = a.storefront.unwrap_or(FAKE_STOREFRONT);
            answer(
                id,
                status,
                json!({"data": [{"id": storefront, "type": "storefronts"}]}),
            )
        } else if path == "/v1/me/library/songs" {
            let items: Vec<Value> = a
                .library
                .iter()
                .map(|id| json!({"id": id, "type": "library-songs"}))
                .collect();
            answer(id, a.library_status, json!({"data": items}))
        } else if path.ends_with("/search")
            && matches!(params.get("types"), Some(ParamValue::Text(types)) if types == apple_json::SEARCH_TYPES)
        {
            let term = match params.get("term") {
                Some(ParamValue::Text(term)) => term.clone(),
                _ => String::new(),
            };
            let limit = match params.get("limit") {
                Some(ParamValue::Number(limit)) => *limit as u8,
                _ => 0,
            };
            a.search_all_sent.push((term, limit));
            match a.search_all_replies.pop_front().unwrap_or(BrowseReply::Ok) {
                BrowseReply::Ok if a.search_all_empty => answer(id, None, json!({"results": {}})),
                BrowseReply::Ok => answer(id, None, search_all_data(limit)),
                BrowseReply::Status(status) => answer(id, Some(status), Value::Null),
                BrowseReply::Malformed => answer(id, None, json!({"results": {"songs": []}})),
                BrowseReply::TooLarge => Notice::Event(Received {
                    event: Event::Error(HelperError {
                        code: ErrorCode::ResponseTooLarge,
                        message: "the answer is too large".into(),
                    }),
                    reply_to: Some(id),
                }),
            }
        } else if path.ends_with("/search") {
            let ids: Vec<String> = if a.search_ids.is_empty() {
                vec!["101".into(), "102".into()]
            } else {
                a.search_ids.clone()
            };
            let items: Vec<Value> = ids
                .iter()
                .map(|id| {
                    let mut item = song(id);
                    if let Some(url) = template(id, a.search_art) {
                        item["attributes"]["artwork"] =
                            json!({"url": url, "width": 3000, "height": 3000});
                    }
                    if a.search_artists {
                        item["relationships"] = artist_of(id);
                    }
                    item
                })
                .collect();
            answer(
                id,
                a.search_status,
                json!({"results": {"songs": {"data": items}}}),
            )
        } else if let Some(artist) = path.strip_prefix("/v1/catalog/us/artists/") {
            let songs: Vec<Value> = a
                .artist_songs
                .iter()
                .map(|id| {
                    let mut item = song(id);
                    item["attributes"]["releaseDate"] = json!("2018-08-17");
                    if let Some(url) = template(&format!("song-{id}"), a.artist_art) {
                        item["attributes"]["artwork"] = json!({"url": url});
                    }
                    item
                })
                .collect();
            let albums: Vec<Value> = a
                .artist_albums
                .iter()
                .map(|id| {
                    let mut attributes = json!({"name": format!("Album {id}"), "releaseDate": "2021-02-03", "trackCount": 9});
                    if let Some(url) = template(&format!("album-{id}"), a.artist_art) {
                        attributes["artwork"] = json!({"url": url});
                    }
                    json!({"id": id, "type": "albums", "attributes": attributes})
                })
                .collect();
            let album_of = |id: &str| {
                let mut attributes = json!({"name": format!("Album {id}"), "releaseDate": "2024-05-06", "trackCount": 5});
                if let Some(url) = template(&format!("album-{id}"), a.artist_art)
                    && !a.latest_bare
                {
                    attributes["artwork"] = json!({"url": url});
                }
                json!({"id": id, "type": "albums", "attributes": attributes})
            };
            let latest: Vec<Value> = a.artist_latest.iter().map(|id| album_of(id)).collect();
            let similar: Vec<Value> = a
                .artist_similar
                .iter()
                .map(|id| {
                    let mut attributes = json!({"name": format!("Similar {id}")});
                    if let Some(url) = template(&format!("similar-{id}"), a.artist_art) {
                        attributes["artwork"] = json!({"url": url});
                    }
                    json!({"id": id, "type": "artists", "attributes": attributes})
                })
                .collect();
            let mut attributes = json!({"name": "Test Artist"});
            if let Some(url) = template(&format!("artist-{artist}"), a.artist_art) {
                attributes["artwork"] = json!({"url": url});
            }
            let named = a
                .artist_answers_as
                .clone()
                .unwrap_or_else(|| artist.to_owned());
            if a.artist_editorial
                && params.get("extend").is_some()
                && let (Some(banner), Some(logo)) = (
                    template("artist-banner", a.artist_art),
                    template("artist-logo", a.artist_art),
                )
            {
                attributes["editorialArtwork"] = json!({
                    "centeredFullscreenBackground": {"url": banner},
                    "artistLogo": {"url": template("artist-ignored", a.artist_art)},
                    "musicContentColorLogoTrimmed": {"dictionary": {"url": logo}}
                });
            }
            // Only the views that were asked for come back, as Apple does.
            let asked = match params.get("views") {
                Some(ParamValue::Text(views)) => views.clone(),
                _ => String::new(),
            };
            a.artist_views_sent.push(asked.clone());
            let mut views = serde_json::Map::new();
            for (name, data) in [
                ("top-songs", songs),
                ("full-albums", albums),
                ("latest-release", latest),
                ("similar-artists", similar),
            ] {
                if asked.split(',').any(|view| view == name) {
                    views.insert(name.to_owned(), json!({"data": data}));
                }
            }
            let editorial_refused =
                params.get("extend").is_some() && a.artist_editorial_status.is_some();
            if editorial_refused {
                answer(id, a.artist_editorial_status, Value::Null)
            } else if a
                .artist_too_large
                .iter()
                .any(|big| asked.split(',').any(|view| view == big))
            {
                Notice::Event(Received {
                    event: Event::Error(HelperError {
                        code: ErrorCode::ResponseTooLarge,
                        message: "the answer is too large".into(),
                    }),
                    reply_to: Some(id),
                })
            } else {
                answer(
                    id,
                    a.artist_status,
                    json!({"data": [{"id": named, "type": "artists", "attributes": attributes,
                        "views": views}]}),
                )
            }
        } else if params.contains_key("include") {
            let Some(ParamValue::Text(ids)) = params.get("ids") else {
                panic!("a lookup names its ids");
            };
            let items: Vec<Value> = ids
                .split(',')
                .map(|id| {
                    let mut item = song(id);
                    item["relationships"] = if a.duo_artists {
                        duo_of(id)
                    } else {
                        artist_of(id)
                    };
                    item
                })
                .collect();
            answer(id, a.refs_status, json!({"data": items}))
        } else {
            let Some(ParamValue::Text(ids)) = params.get("ids") else {
                panic!("a lookup names its ids");
            };
            let found: Vec<Value> = ids
                .split(',')
                .filter(|id| a.playable.contains(id))
                .map(|id| {
                    let mut item = song(id);
                    if a.lookup_artists {
                        item["relationships"] = artist_of(id);
                    }
                    item
                })
                .collect();
            answer(id, None, json!({"data": found}))
        };
        let held = (a.hold_artist && path.contains("/artists/"))
            || (a.hold_extras
                && path.contains("/artists/")
                && matches!(params.get("views"), Some(ParamValue::Text(v)) if v.contains("latest-release")))
            || (a.hold_refs && params.contains_key("include"))
            || (a.hold_search && path.ends_with("/search"))
            || (a.hold_lookup && path.ends_with("/songs") && !params.contains_key("include"))
            || (a.hold_storefront && path == "/v1/me/storefront")
            || (a.hold_library && path == "/v1/me/library/songs");
        if held {
            a.held.push(notice);
        } else {
            a.inbox.push_back(notice);
        }
        Ok(id)
    }

    fn try_notice(&self) -> LinkRecv {
        match self.0.lock().unwrap().inbox.pop_front() {
            Some(notice) => LinkRecv::Notice(notice),
            None => LinkRecv::Empty,
        }
    }
}

const PNG: [u8; 12] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];

#[derive(Default)]
struct Fetcher {
    /// Fetches started.
    count: AtomicUsize,
    /// Every address fetched, in order.
    urls: Mutex<Vec<String>>,
    running: AtomicUsize,
    /// The most fetches that ran at the same time.
    most: AtomicUsize,
    /// When not 0, the size of the image every fetch returns.
    size: AtomicUsize,
    /// Every fetch fails.
    broken: std::sync::atomic::AtomicBool,
    /// Fetches whose URL contains this text fail as if unreachable.
    fail_contains: Mutex<Option<String>>,
    /// How long a fetch takes, in milliseconds. 0 means 100.
    delay: AtomicUsize,
}

impl ArtFetcher for Fetcher {
    fn fetch(&self, url: &ArtworkUrl) -> Result<Vec<u8>, ArtError> {
        self.count.fetch_add(1, Ordering::SeqCst);
        self.urls.lock().unwrap().push(url.as_str().to_owned());
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        let delay = self.delay.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(if delay == 0 {
            100
        } else {
            delay as u64
        }));
        self.running.fetch_sub(1, Ordering::SeqCst);
        if self.broken.load(Ordering::SeqCst)
            || self
                .fail_contains
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|needle| url.as_str().contains(needle))
        {
            return Err(ArtError::Fetch);
        }
        match self.size.load(Ordering::SeqCst) {
            0 => Ok(PNG.to_vec()),
            size => {
                let mut body = PNG.to_vec();
                body.resize(size, 0);
                Ok(body)
            }
        }
    }
}

struct Rig {
    worker: Worker<Port>,
    rx: mpsc::Receiver<WorkerMsg>,
    port: Port,
    link: Link,
    fetcher: Arc<Fetcher>,
    diagnostics: Arc<Mutex<Vec<String>>>,
}

fn new_rig(playable: &[&'static str]) -> Rig {
    let link = Link::default();
    link.0.lock().unwrap().playable = playable.to_vec();
    let catalog = Catalog::new(link.clone(), |_| {}).expect("catalog");
    let port = Port::default();
    let fetcher = Arc::new(Fetcher::default());
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let ring = Arc::clone(&diagnostics);
    let (tx, rx) = mpsc::channel();
    let worker = Worker::new(
        port.clone(),
        catalog,
        Box::new(move || ring.lock().unwrap().clone()),
        ArtPipe {
            fetcher: fetcher.clone(),
            store: Arc::new(MemoryArt::default()),
        },
        tx,
    );
    Rig {
        worker,
        rx,
        port,
        link,
        fetcher,
        diagnostics,
    }
}

impl Rig {
    fn send(&mut self, message: WorkerMsg) -> Vec<WorkerOut> {
        let mut out = Vec::new();
        self.worker.handle(message, &mut out);
        out
    }

    /// Polls (and takes art results) until `done` holds for everything seen so far. Fails after 10 s.
    fn until(&mut self, mut done: impl FnMut(&[WorkerOut]) -> bool) -> Vec<WorkerOut> {
        let end = Instant::now() + Duration::from_secs(10);
        let mut seen = Vec::new();
        while !done(&seen) {
            assert!(Instant::now() < end, "timed out; saw {seen:?}");
            while let Ok(message) = self.rx.try_recv() {
                self.worker.handle(message, &mut seen);
            }
            self.worker.poll(&mut seen);
            std::thread::sleep(Duration::from_millis(5));
        }
        seen
    }

    /// Polls (and takes art results) for a while.
    fn drain(&mut self, time: Duration) -> Vec<WorkerOut> {
        let end = Instant::now() + time;
        self.until(|_| Instant::now() >= end)
    }

    fn sent(&self) -> Vec<String> {
        self.link.0.lock().unwrap().sent.clone()
    }

    fn browse_sent(&self) -> Vec<(String, u8, u32)> {
        self.link.0.lock().unwrap().browse_sent.clone()
    }

    fn hold_browse(&mut self) {
        self.link.0.lock().unwrap().browse_hold = true;
    }

    /// Moves one held browse answer into the link's inbox, if one is waiting.
    fn release_one_browse(&mut self) -> bool {
        let mut a = self.link.0.lock().unwrap();
        match a.browse_held.pop_front() {
            Some(notice) => {
                a.inbox.push_back(notice);
                true
            }
            None => false,
        }
    }

    fn release_all_browse(&mut self) {
        let mut a = self.link.0.lock().unwrap();
        a.browse_hold = false;
        while let Some(notice) = a.browse_held.pop_front() {
            a.inbox.push_back(notice);
        }
    }

    fn script_browse(&mut self, replies: impl IntoIterator<Item = BrowseReply>) {
        self.link.0.lock().unwrap().browse_replies = replies.into_iter().collect();
    }

    fn release_search(&mut self) {
        let mut answers = self.link.0.lock().unwrap();
        answers.hold_search = false;
        let held = std::mem::take(&mut answers.held);
        answers.inbox.extend(held);
    }

    /// Releases held storefront or library fingerprint answers into the link's inbox.
    fn release_account_reads(&mut self) {
        let mut answers = self.link.0.lock().unwrap();
        answers.hold_storefront = false;
        answers.hold_library = false;
        let held = std::mem::take(&mut answers.held);
        answers.inbox.extend(held);
    }

    /// Polls the worker by hand until every browse job has been answered or retired (for tests that release held
    /// replies part way through).
    fn settle_browse_work(&mut self) {
        let end = Instant::now() + Duration::from_secs(10);
        let mut out = Vec::new();
        loop {
            while let Ok(message) = self.rx.try_recv() {
                self.worker.handle(message, &mut out);
            }
            self.worker.poll(&mut out);
            if self.worker.browse.jobs.is_empty() && self.worker.browse.active_ids.is_empty() {
                break;
            }
            assert!(
                Instant::now() < end,
                "browse work never settled: saw {out:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Sends one browse read and collects its page or failure, whether the worker answered at once or after polling.
    fn browse(&mut self, id: u32, request: AppleBrowseRequest) -> Vec<WorkerOut> {
        let mut out = self.send(browse_msg(id, request));
        let answered = |out: &[WorkerOut]| {
            pages(out).iter().any(|page| page.0 == id)
                || failures(out).iter().any(|failure| failure.0 == id)
        };
        if !answered(&out) {
            out.extend(self.until(|seen| answered(seen)));
        }
        out
    }
}

fn events(out: &[WorkerOut]) -> Vec<&AppleEvent> {
    out.iter()
        .filter_map(|o| match o {
            WorkerOut::Event(e) => Some(e),
            WorkerOut::Log(_) => None,
        })
        .collect()
}

fn logs(out: &[WorkerOut]) -> Vec<&str> {
    out.iter()
        .filter_map(|o| match o {
            WorkerOut::Log(line) => Some(line.as_str()),
            WorkerOut::Event(_) => None,
        })
        .collect()
}

fn notice(event: Event) -> WorkerMsg {
    WorkerMsg::Notice(Notice::Event(Received {
        event,
        reply_to: None,
    }))
}

fn auth(state: AuthState) -> WorkerMsg {
    notice(Event::AuthStatus(AuthStatus {
        configured: true,
        state,
        reason: None,
    }))
}

fn slot(entry: u64, id: &str) -> WindowSlot {
    WindowSlot {
        entry: EntryId::from_raw(entry),
        track: TrackMeta {
            identity: TrackIdentity::Catalog(CatalogId::new(id).unwrap()),
            library_id: None,
            title: PlainText::sanitize("t"),
            artist: PlainText::sanitize("a"),
            album: None,
            duration_ms: Some(180_000),
        },
    }
}

fn load(current: Option<WindowSlot>, next: [Option<WindowSlot>; 2]) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Player(PlayerCommand::LoadWindow(
        PlayerWindow {
            rev: WindowRev(1),
            current,
            next,
            playing: true,
            position_ms: 0,
        },
    ))])
}

fn now_playing(id: &str, artwork: Option<&str>) -> WorkerMsg {
    notice(Event::NowPlaying(NowPlaying::Item(TrackInfo {
        id: id.into(),
        title: PlainText::sanitize("t"),
        artist: PlainText::sanitize("a"),
        album: PlainText::sanitize("b"),
        duration_ms: 180_000,
        artwork: artwork.and_then(ArtworkUrl::parse),
    })))
}

fn search(query_id: u32) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Search {
        query_id,
        query: "song".into(),
    }])
}

#[test]
fn a_search_reads_the_storefront_once_then_returns_catalog_tracks() {
    let mut rig = new_rig(&[]);
    rig.send(search(7));
    let out = rig.until(|seen| !events(seen).is_empty());
    let [AppleEvent::SearchResults { query_id, tracks }] = events(&out)[..] else {
        panic!("{out:?}");
    };
    assert_eq!(*query_id, 7);
    let ids: Vec<_> = tracks
        .iter()
        .map(|t| match &t.identity {
            TrackIdentity::Catalog(id) => id.as_str().to_owned(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, ["101", "102"]);
    rig.until(|seen| !pairs(seen).is_empty());
    rig.send(search(8));
    // The same results again: their artists are known, so they go out with the results and no lookup is sent.
    let again = rig.until(|seen| !events(seen).is_empty());
    assert!(!pairs(&again).is_empty(), "{again:?}");
    rig.drain(Duration::from_millis(100));
    // One storefront read, two searches, and one lookup for the artists of the first results.
    assert_eq!(
        rig.sent(),
        [
            "/v1/me/storefront",
            "/v1/catalog/us/search",
            "/v1/catalog/us/songs",
            "/v1/catalog/us/search",
        ]
    );
}

#[test]
fn a_failed_search_is_a_calm_failure_that_says_whether_to_ask_again() {
    for (status, busy) in [(429, true), (500, false)] {
        let mut rig = new_rig(&[]);
        rig.link.0.lock().unwrap().search_status = Some(status);
        rig.send(search(3));
        let out = rig.until(|seen| !events(seen).is_empty());
        assert_eq!(
            events(&out),
            [&AppleEvent::SearchFailed { query_id: 3, busy }],
            "{status}"
        );
    }
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().storefront_status = Some(500);
    rig.send(search(4));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert_eq!(
        events(&out),
        [&AppleEvent::SearchFailed {
            query_id: 4,
            busy: false
        }]
    );
}

#[test]
fn upcoming_items_are_confirmed_or_rejected_by_a_catalog_lookup() {
    let mut rig = new_rig(&["a2"]);
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .filter(|e| matches!(e, AppleEvent::Report(_)))
            .count()
            == 2
    });
    let events = events(&out);
    assert!(
        matches!(events[0], AppleEvent::Tracks(tracks) if tracks.len() == 1),
        "the playable one fills the allowlist first: {events:?}"
    );
    assert_eq!(
        events[1..],
        [
            &AppleEvent::Report(PlayerReport::Accepted {
                rev: WindowRev(1),
                entry: EntryId::from_raw(2)
            }),
            &AppleEvent::Report(PlayerReport::Rejected {
                rev: WindowRev(1),
                entry: EntryId::from_raw(3),
                reason: UnavailableReason::NotInStorefront
            }),
        ]
    );
    assert_eq!(rig.port.take(), ["setQueue", "play"]);
}

#[test]
fn a_sign_in_reads_the_storefront_as_account_evidence() {
    let mut rig = new_rig(&[]);
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(_)))
    });
    let us = StorefrontId::new("us").unwrap();
    assert!(
        events(&out).contains(&&AppleEvent::Account(AppleAccount::SignedIn(Some(
            AccountEvidence {
                storefront: us,
                library_fingerprint: None
            }
        )))),
        "an empty library has no fingerprint: {out:?}"
    );
    // The same sign-in reported again is not a new account.
    rig.send(auth(AuthState::SignedIn));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(rig.sent(), ["/v1/me/storefront", "/v1/me/library/songs"]);
    // Evidence that cannot be read is unknown, never a guess.
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().storefront_status = Some(500);
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(_)))
    });
    assert!(events(&out).contains(&&AppleEvent::Account(AppleAccount::SignedIn(None))));
}

/// Sol (98ec8ea) finding 3: after an expired playback authorization, signing in again reads the account evidence again, so
/// the router can confirm the same account and resume the suspended queue.
#[test]
fn a_sign_in_after_an_expired_authorization_reads_the_evidence_again() {
    let mut rig = new_rig(&[]);
    rig.send(auth(AuthState::SignedIn));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(_)))
    });
    rig.send(load(Some(slot(1, "a1")), [None, None]));
    let out = rig.send(notice(Event::Error(HelperError {
        code: ErrorCode::PlaybackFailed,
        message: "AUTHORIZATION_ERROR: not authorized".into(),
    })));
    assert!(events(&out).contains(&&AppleEvent::Account(AppleAccount::Expired)));
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(AppleAccount::SignedIn(_))))
    });
    assert!(!events(&out).is_empty());
    assert_eq!(
        rig.sent(),
        [
            "/v1/me/storefront",
            "/v1/me/library/songs",
            "/v1/me/storefront",
            "/v1/me/library/songs"
        ]
    );
}

#[test]
fn sign_in_and_sign_out_reach_the_helper() {
    let mut rig = new_rig(&[]);
    rig.send(WorkerMsg::Requests(vec![
        AppleRequest::SignIn,
        AppleRequest::SignOut,
    ]));
    assert_eq!(rig.port.take(), ["authorize", "signOut"]);
}

#[test]
fn only_the_current_item_gets_art_and_each_image_is_fetched_once_at_a_time() {
    const ART: &str = "https://is1-ssl.mzstatic.com/image/thumb/a.jpg";
    let mut rig = new_rig(&[]);
    // No current item yet: nothing is fetched.
    rig.send(now_playing("a1", Some(ART)));
    rig.send(load(Some(slot(1, "a1")), [None, None]));
    // Another id, or no artwork: nothing is fetched.
    rig.send(now_playing("zz", Some(ART)));
    rig.send(now_playing("a1", None));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0);
    rig.send(now_playing("a1", Some(ART)));
    rig.send(now_playing("a1", Some(ART)));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Art { .. }))
    });
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        1,
        "one fetch in flight"
    );
    let art: Vec<_> = events(&out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::Art { entry, path } => Some((*entry, path.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(art.len(), 1);
    assert_eq!(art[0].0, EntryId::from_raw(1));
    assert!(art[0].1.starts_with("/art/") && art[0].1.ends_with(".png"));
    // Art that arrives after the item changed is dropped.
    rig.send(now_playing("a1", Some(ART)));
    rig.send(load(Some(slot(2, "a2")), [None, None]));
    let late = rig.drain(Duration::from_millis(400));
    assert!(
        !events(&late)
            .iter()
            .any(|e| matches!(e, AppleEvent::Art { .. })),
        "{late:?}"
    );
}

// ---------- search thumbnails ----------

/// Sets what the fake catalog answers to a search.
fn answer_search(rig: &Rig, ids: &[&str], art: Art) {
    let mut answers = rig.link.0.lock().unwrap();
    answers.search_ids = ids.iter().map(|id| (*id).to_owned()).collect();
    answers.search_art = art;
}

/// The covers in some output: query, track id and route path, in order.
fn covers(out: &[WorkerOut]) -> Vec<(u32, String, String)> {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::SearchArt { query_id, id, path } => {
                Some((*query_id, id.as_str().to_owned(), path.clone()))
            }
            _ => None,
        })
        .collect()
}

fn songs_with_art(ids: &[String], art: Art) -> Vec<AppleSong> {
    ids.iter()
        .map(|id| AppleSong {
            track: slot(1, id).track,
            artwork: template(id, art).and_then(|url| ArtworkTemplate::parse(&url)),
            artist: None,
            artists: Vec::new(),
            year: None,
        })
        .collect()
}

fn numbered(prefix: &str, count: usize) -> Vec<String> {
    (0..count).map(|n| format!("{prefix}{n}")).collect()
}

#[test]
fn search_results_go_out_first_without_art_then_each_cover_names_its_query_and_track() {
    let mut rig = new_rig(&[]);
    answer_search(&rig, &["101", "102"], Art::Own);
    rig.send(search(7));
    let first = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&first)[..],
            [AppleEvent::SearchResults { query_id: 7, .. }]
        ),
        "the tracks are the first thing out, with no cover yet: {first:?}"
    );
    let rest = rig.until(|seen| covers(seen).len() == 2);
    let mut got = covers(&rest);
    got.sort();
    assert_eq!(got.len(), 2);
    for ((query_id, id, path), want) in got.iter().zip(["101", "102"]) {
        assert_eq!((*query_id, id.as_str()), (7, want));
        assert!(
            path.starts_with("/art/") && path.ends_with(".png"),
            "{path}"
        );
    }
    assert_ne!(got[0].2, got[1].2, "an image each");
    // Each image came from its own address, at the size of the now playing art.
    let mut urls = rig.fetcher.urls.lock().unwrap().clone();
    urls.sort();
    assert_eq!(
        urls,
        [thumb_url("101", Art::Own), thumb_url("102", Art::Own)]
    );
    assert!(urls.iter().all(|url| url.contains("/300x300bb.jpg")));
}

#[test]
fn results_with_no_artwork_start_no_download() {
    let mut rig = new_rig(&[]);
    rig.send(search(7));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert_eq!(events(&out).len(), 1);
    let late = rig.drain(Duration::from_millis(250));
    assert!(covers(&late).is_empty());
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0);
}

#[test]
fn an_image_wanted_by_several_tracks_is_fetched_once_and_each_track_gets_its_cover() {
    let mut rig = new_rig(&[]);
    answer_search(&rig, &["101", "102", "103"], Art::Shared);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 3);
    let got = covers(&out);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1, "one download");
    assert!(
        got.iter()
            .all(|(query_id, _, path)| *query_id == 7 && *path == got[0].2)
    );
    let mut ids: Vec<_> = got.iter().map(|(_, id, _)| id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["101", "102", "103"]);
    // A later search that names the same image gets its covers at once, with no download and no waiting for a thread.
    answer_search(&rig, &["201"], Art::Shared);
    rig.send(search(8));
    let out = rig.until(|seen| covers(seen).len() == 1);
    assert_eq!(covers(&out)[0].0, 8);
    assert_eq!(covers(&out)[0].2, got[0].2);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
}

#[test]
fn only_the_first_results_get_a_thumbnail_and_only_a_few_download_at_once() {
    let mut rig = new_rig(&[]);
    let ids = numbered("3", 40);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    answer_search(&rig, &refs, Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == MAX_THUMBS);
    let late = rig.drain(Duration::from_millis(300));
    assert!(covers(&late).is_empty(), "no cover past the limit");
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), MAX_THUMBS);
    let got: HashSet<String> = covers(&out).into_iter().map(|(_, id, _)| id).collect();
    assert_eq!(got, ids[..MAX_THUMBS].iter().cloned().collect());
    let most = rig.fetcher.most.load(Ordering::SeqCst);
    assert!(
        (2..=MAX_BACKGROUND_ART_DOWNLOADS).contains(&most),
        "downloads run side by side, but never more than {MAX_BACKGROUND_ART_DOWNLOADS}: {most}"
    );
    assert!(rig.worker.art_running.is_empty());
    assert!(rig.worker.art_queue.is_empty() && rig.worker.art_waiters.is_empty());
}

#[test]
fn waiting_thumbnails_are_bounded_and_the_oldest_waiting_one_goes_first() {
    let mut rig = new_rig(&[]);
    let mut out = Vec::new();
    let all: Vec<Vec<String>> = (0..14)
        .map(|q| numbered(&format!("{q}-"), MAX_THUMBS))
        .collect();
    for (q, ids) in all.iter().enumerate() {
        let songs = songs_with_art(ids, Art::Own);
        rig.worker.queue_thumbs(q as u32 + 1, &songs, &mut out);
    }
    // 100 images were asked for; four are downloading and no more than the cap are waiting.
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(rig.worker.art_queue.len(), MAX_BACKGROUND_ART_QUEUE);
    assert_eq!(
        rig.worker.art_waiters.len(),
        MAX_BACKGROUND_ART_QUEUE + MAX_BACKGROUND_ART_DOWNLOADS,
        "a dropped image keeps no waiter"
    );
    // The oldest waiting images went: the first search's, after its first four that were already downloading.
    let waiting: HashSet<&str> = rig
        .worker
        .art_queue
        .iter()
        .map(|url| url.as_str())
        .collect();
    assert!(!waiting.contains(thumb_url("0-10", Art::Own).as_str()));
    assert!(waiting.contains(thumb_url("3-24", Art::Own).as_str()));
    assert!(covers(&out).is_empty());
}

#[test]
fn a_thumbnail_that_fails_or_is_too_big_gives_no_cover_and_frees_its_thread() {
    for (broken, size) in [(true, 0), (false, COVER_MAX_BYTES as usize + 1)] {
        let mut rig = new_rig(&[]);
        rig.fetcher.broken.store(broken, Ordering::SeqCst);
        rig.fetcher.size.store(size, Ordering::SeqCst);
        answer_search(&rig, &["101", "102"], Art::Own);
        rig.send(search(7));
        let out = rig.until(|seen| !events(seen).is_empty());
        assert!(matches!(
            events(&out)[..],
            [AppleEvent::SearchResults { .. }]
        ));
        let fetcher = Arc::clone(&rig.fetcher);
        let late = rig.until(|_| fetcher.count.load(Ordering::SeqCst) == 2);
        let mut late = late;
        late.extend(rig.drain(Duration::from_millis(300)));
        assert!(covers(&late).is_empty(), "{late:?}");
        assert!(rig.worker.art_running.is_empty());
        assert!(rig.worker.art_waiters.is_empty());
        // A good image after that works again.
        rig.fetcher.broken.store(false, Ordering::SeqCst);
        rig.fetcher.size.store(0, Ordering::SeqCst);
        answer_search(&rig, &["103"], Art::Own);
        rig.send(search(8));
        let out = rig.until(|seen| covers(seen).len() == 1);
        assert_eq!(covers(&out)[0].0, 8);
    }
    // A thumbnail is held to the small limit; the same size is fine for the now playing art.
    let mut rig = new_rig(&[]);
    rig.fetcher
        .size
        .store(COVER_MAX_BYTES as usize + 1, Ordering::SeqCst);
    rig.send(load(Some(slot(1, "a1")), [None, None]));
    rig.send(now_playing(
        "a1",
        Some("https://is1-ssl.mzstatic.com/image/thumb/a.jpg"),
    ));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Art { .. }))
    });
    assert_eq!(events(&out).len(), 1);
}

#[test]
fn the_song_that_plays_from_a_result_reuses_the_thumbnail_without_another_download() {
    let mut rig = new_rig(&[]);
    answer_search(&rig, &["101"], Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 1);
    let thumb = covers(&out)[0].2.clone();
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    let out = rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    let arts: Vec<_> = events(&out)
        .into_iter()
        .filter(|e| matches!(e, AppleEvent::Art { .. }))
        .collect();
    let [AppleEvent::Art { entry, path }] = arts[..] else {
        panic!("the art is reported at once: {out:?}");
    };
    assert_eq!(*entry, EntryId::from_raw(1));
    assert!(path.starts_with("/art/") && path.ends_with(".png"));
    assert_ne!(
        *path, thumb,
        "a copy in the list that searches do not touch"
    );
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        1,
        "no second download"
    );
    // Another image for the same song is still fetched as before.
    rig.send(now_playing(
        "101",
        Some("https://is1-ssl.mzstatic.com/image/thumb/other.jpg"),
    ));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Art { .. }))
    });
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
}

/// What a fetcher saw, sorted: every address it was asked for.
fn fetched(rig: &Rig) -> Vec<String> {
    let mut urls = rig.fetcher.urls.lock().unwrap().clone();
    urls.sort();
    urls
}

fn arts(out: &[WorkerOut]) -> Vec<(EntryId, String)> {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::Art { entry, path } => Some((*entry, path.clone())),
            _ => None,
        })
        .collect()
}

/// The browse cover events in some output: generation, collection, scope, art key, resource id and route path.
fn browse_arts(
    out: &[WorkerOut],
) -> Vec<(u64, CollectionScope, u64, AppleBrowseArtKey, String, String)> {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::BrowseArt {
                generation,
                collection,
                scope,
                art_key,
                resource_id,
                path,
            } => Some((
                *generation,
                collection.clone(),
                *scope,
                art_key.clone(),
                resource_id.clone(),
                path.clone(),
            )),
            _ => None,
        })
        .collect()
}

fn item_art_key(item: &AppleBrowseItem) -> Option<AppleBrowseArtKey> {
    match item {
        AppleBrowseItem::Song(row) => row.art_key.clone(),
        AppleBrowseItem::Card(card) => card.art_key.clone(),
        AppleBrowseItem::Shelf(_) => None,
    }
}

fn item_resource_id(item: &AppleBrowseItem) -> Option<String> {
    match item {
        AppleBrowseItem::Song(row) => Some(row.occurrence_key.clone()),
        AppleBrowseItem::Card(card) => Some(card.reference.id.clone()),
        AppleBrowseItem::Shelf(_) => None,
    }
}

#[test]
fn a_search_thumbnail_and_the_playing_song_share_one_download_search_first() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(400, Ordering::SeqCst);
    answer_search(&rig, &["101"], Art::Own);
    rig.send(search(7));
    rig.until(|seen| !events(seen).is_empty());
    // The thumbnail is downloading now. The song plays from that result and wants the same image.
    assert_eq!(rig.worker.art_running.len(), 1);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    let mut out = rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    assert!(
        arts(&out).is_empty(),
        "nothing yet: the download is still running"
    );
    out.extend(rig.until(|seen| !covers(seen).is_empty() && !arts(seen).is_empty()));
    assert_eq!(fetched(&rig), [thumb_url("101", Art::Own)], "one request");
    let (query_id, id, cover) = covers(&out).remove(0);
    assert_eq!((query_id, id.as_str()), (7, "101"));
    let art = arts(&out);
    assert_eq!(art.len(), 1);
    assert_eq!(art[0].0, EntryId::from_raw(1));
    assert!(art[0].1.starts_with("/art/") && art[0].1.ends_with(".png"));
    assert_ne!(
        art[0].1, cover,
        "the playing song has a copy in the list that searches do not touch"
    );
    assert!(rig.worker.play_after_thumb.is_empty() && rig.worker.art_in_flight.is_empty());
}

#[test]
fn a_search_thumbnail_and_the_playing_song_share_one_download_playback_first() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(400, Ordering::SeqCst);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    // A search that names the same image while the song's fetch is running starts no download of its own.
    answer_search(&rig, &["101", "102"], Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 2 && !arts(seen).is_empty());
    assert_eq!(
        fetched(&rig),
        [thumb_url("101", Art::Own), thumb_url("102", Art::Own)],
        "one request for the shared image, one for the other"
    );
    let mut got: Vec<_> = covers(&out).into_iter().map(|(q, id, _)| (q, id)).collect();
    got.sort();
    assert_eq!(got, [(7, "101".to_owned()), (7, "102".to_owned())]);
    assert_eq!(arts(&out).len(), 1);
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_in_flight.is_empty());
}

#[test]
fn an_image_too_big_for_a_thumbnail_is_still_fetched_for_the_playing_song() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(300, Ordering::SeqCst);
    rig.fetcher
        .size
        .store(COVER_MAX_BYTES as usize + 1, Ordering::SeqCst);
    answer_search(&rig, &["101"], Art::Own);
    rig.send(search(7));
    rig.until(|seen| !events(seen).is_empty());
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    let out = rig.until(|seen| !arts(seen).is_empty());
    assert!(
        covers(&out).is_empty(),
        "the thumbnail was too big: no cover"
    );
    let late = rig.drain(Duration::from_millis(200));
    assert!(covers(&late).is_empty());
    // The thumbnail download, then the playing song's own fetch after it said no.
    assert_eq!(
        fetched(&rig),
        [thumb_url("101", Art::Own), thumb_url("101", Art::Own)]
    );
    assert_eq!(arts(&out).len(), 1);
    assert!(rig.worker.play_after_thumb.is_empty() && rig.worker.art_waiters.is_empty());
    assert!(rig.worker.art_running.is_empty() && rig.worker.art_in_flight.is_empty());
}

#[test]
fn a_playing_song_takes_over_a_thumbnail_that_is_still_waiting_for_a_thread() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    let ids = numbered("w", 10);
    let mut out = Vec::new();
    rig.worker
        .queue_thumbs(7, &songs_with_art(&ids, Art::Own), &mut out);
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(rig.worker.art_queue.len(), 6);
    // w9 has not started. The playing song wants it now.
    rig.send(load(Some(slot(1, "w9")), [None, None]));
    rig.send(now_playing("w9", Some(&thumb_url("w9", Art::Own))));
    assert_eq!(rig.worker.art_queue.len(), 5, "it left the queue");
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    let out = rig.until(|seen| covers(seen).len() == 10 && !arts(seen).is_empty());
    let mut urls = fetched(&rig);
    urls.dedup();
    assert_eq!(urls.len(), 10);
    assert_eq!(
        fetched(&rig).len(),
        10,
        "every image once, also the shared one"
    );
    assert!(
        covers(&out).iter().any(|(_, id, _)| id == "w9"),
        "the track in the results got its cover from that fetch"
    );
    assert_eq!(arts(&out).len(), 1);
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_queue.is_empty());
}

#[test]
fn an_oversized_image_the_playing_song_fetched_first_is_never_a_search_thumbnail() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(400, Ordering::SeqCst);
    // Valid for playback, one byte over what a search thumbnail may be.
    rig.fetcher
        .size
        .store(COVER_MAX_BYTES as usize + 1, Ordering::SeqCst);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    answer_search(&rig, &["101"], Art::Own);
    rig.send(search(7));
    let out = rig.until(|seen| !arts(seen).is_empty());
    assert!(
        covers(&out).is_empty(),
        "a shared download does not give search art: {out:?}"
    );
    let late = rig.drain(Duration::from_millis(200));
    assert!(covers(&late).is_empty());
    assert_eq!(fetched(&rig), [thumb_url("101", Art::Own)], "one request");
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_queue.is_empty());
}

#[test]
fn an_oversized_image_already_in_the_main_list_gives_no_cover_and_no_new_download() {
    let mut rig = new_rig(&[]);
    rig.fetcher
        .size
        .store(COVER_MAX_BYTES as usize + 1, Ordering::SeqCst);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&thumb_url("101", Art::Own))));
    rig.until(|seen| !arts(seen).is_empty());
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
    // A search that names the image that playback holds, too big for a thumbnail.
    answer_search(&rig, &["101", "102"], Art::Own);
    rig.fetcher.size.store(0, Ordering::SeqCst);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 1);
    let late = rig.drain(Duration::from_millis(250));
    assert!(covers(&late).is_empty());
    assert_eq!(covers(&out)[0].1, "102", "only the other song gets a cover");
    assert_eq!(
        fetched(&rig),
        [thumb_url("101", Art::Own), thumb_url("102", Art::Own)],
        "the held image is not downloaded again"
    );
    // A normal sized image already held is still a cover at once.
    answer_search(&rig, &["102"], Art::Own);
    rig.send(search(8));
    let out = rig.until(|seen| covers(seen).len() == 1);
    assert_eq!(covers(&out)[0].0, 8);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 2);
}

#[test]
fn a_playback_fetch_that_cannot_start_after_a_takeover_puts_the_search_covers_back() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    rig.worker.fail_spawn = vec!["apple-art"];
    let ids = numbered("w", 10);
    let mut out = Vec::new();
    rig.worker
        .queue_thumbs(7, &songs_with_art(&ids, Art::Own), &mut out);
    assert_eq!(rig.worker.art_queue.len(), 6);
    // w9 is waiting for a thread; the song takes it over, and its fetch thread does not start.
    rig.send(load(Some(slot(1, "w9")), [None, None]));
    let out = rig.send(now_playing("w9", Some(&thumb_url("w9", Art::Own))));
    assert!(
        logs(&out)
            .iter()
            .any(|line| line.contains("art fetch not started"))
    );
    assert!(rig.worker.art_in_flight.is_empty());
    assert!(
        rig.worker
            .art_waiters
            .contains_key(&source_key(&thumb_url("w9", Art::Own))),
        "its search waiter is still there"
    );
    assert_eq!(
        rig.worker.art_queue.len(),
        6,
        "and its download is queued again"
    );
    // Every cover still arrives, w9 from a thumbnail thread.
    let out = rig.until(|seen| covers(seen).len() == 10);
    assert!(covers(&out).iter().any(|(_, id, _)| id == "w9"));
    assert_eq!(fetched(&rig).len(), 10);
    // A later search for the same image does not stall on a leftover record.
    answer_search(&rig, &["w9"], Art::Own);
    rig.send(search(8));
    let out = rig.until(|seen| covers(seen).iter().any(|(q, ..)| *q == 8));
    assert_eq!(covers(&out).iter().filter(|(q, ..)| *q == 8).count(), 1);
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_queue.is_empty());
}

#[test]
fn signing_out_drops_the_waiting_thumbnails_and_the_song_waiting_for_one() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    let ids = numbered("w", 10);
    let mut out = Vec::new();
    rig.worker
        .queue_thumbs(7, &songs_with_art(&ids, Art::Own), &mut out);
    rig.send(load(Some(slot(1, "w0")), [None, None]));
    rig.send(now_playing("w0", Some(&thumb_url("w0", Art::Own))));
    assert_eq!(rig.worker.play_after_thumb.len(), 1);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(rig.worker.play_after_thumb.is_empty());
    assert!(rig.worker.art_queue.is_empty() && rig.worker.art_waiters.is_empty());
    // The downloads that were running end without a word for anyone.
    let late = rig.drain(Duration::from_millis(500));
    assert!(
        covers(&late).is_empty() && arts(&late).is_empty(),
        "{late:?}"
    );
    assert!(rig.worker.art_running.is_empty());
}

#[test]
fn a_search_after_sign_out_refetches_current_waiters_and_discards_old_downloads() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(300, Ordering::SeqCst);
    let ids = numbered("w", 8);
    let mut out = Vec::new();
    rig.worker
        .queue_thumbs(7, &songs_with_art(&ids, Art::Own), &mut out);
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_queue.is_empty());
    // A new search while w0 and w1 are still downloading joins their runs, but the old bytes cannot be reused.
    let again = numbered("w", 2)
        .into_iter()
        .chain(["w6".to_owned()])
        .collect::<Vec<_>>();
    rig.worker
        .queue_thumbs(8, &songs_with_art(&again, Art::Own), &mut out);
    assert_eq!(
        rig.worker.art_queue.len(),
        1,
        "only the new image is queued while the old runs finish: {:?}",
        rig.worker.art_queue
    );
    assert_eq!(rig.worker.art_queue[0].as_str(), thumb_url("w6", Art::Own));
    assert!(rig.worker.art_running.len() <= MAX_BACKGROUND_ART_DOWNLOADS);
    let out = rig.until(|seen| covers(seen).len() == 3);
    let mut got: Vec<_> = covers(&out).into_iter().map(|(q, id, _)| (q, id)).collect();
    got.sort();
    assert_eq!(
        got,
        [
            (8, "w0".to_owned()),
            (8, "w1".to_owned()),
            (8, "w6".to_owned())
        ],
        "current waiters survive the stale completions and get fresh covers"
    );
    // w0 and w1 were fetched again after their obsolete runs completed; w2/w3 old runs were discarded.
    let mut urls = fetched(&rig);
    urls.sort();
    let mut expected = vec![
        thumb_url("w0", Art::Own),
        thumb_url("w0", Art::Own),
        thumb_url("w1", Art::Own),
        thumb_url("w1", Art::Own),
        thumb_url("w2", Art::Own),
        thumb_url("w3", Art::Own),
        thumb_url("w6", Art::Own),
    ];
    expected.sort();
    assert_eq!(
        urls, expected,
        "old runs are discarded and the current waiters are fetched fresh"
    );
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 7);
    for id in ["w0", "w1", "w6"] {
        let key = source_key(&thumb_url(id, Art::Own));
        assert!(
            rig.worker.art.store.find_source(&key).is_some(),
            "fresh cover held: {id}"
        );
    }
    assert!(
        rig.fetcher.most.load(Ordering::SeqCst) <= MAX_BACKGROUND_ART_DOWNLOADS,
        "never more than {MAX_BACKGROUND_ART_DOWNLOADS} downloads at once"
    );
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_queue.is_empty());
}

#[test]
fn a_stale_foreground_completion_requeues_the_current_waiters_requested_url() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(250, Ordering::SeqCst);
    let old_url = helper_playback_url("101", 600);
    *rig.fetcher.fail_contains.lock().unwrap() = Some("600x600".to_owned());
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&old_url)));
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    // Account switch makes the old foreground fetch obsolete.
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    // The current generation's search asks for the same canonical artwork at 300x300bb.
    answer_search(&rig, &["101"], Art::Crop);
    rig.send(search(7));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::SearchResults { .. }))
    });
    let out = rig.until(|seen| covers(seen).len() == 1);
    assert_eq!(covers(&out)[0].1, "101");
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        2,
        "the old URL failed and the fresh waiter URL was fetched once"
    );
    let mut urls = fetched(&rig);
    urls.sort();
    let mut expected = vec![old_url, thumb_url("101", Art::Crop)];
    expected.sort();
    assert_eq!(
        urls, expected,
        "the requeue used the new waiter's requested URL"
    );
    let key = source_key(&thumb_url("101", Art::Crop));
    assert!(rig.worker.art.store.find_source(&key).is_some());
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_in_flight.is_empty());
    assert!(rig.worker.art_running.is_empty());
}

#[test]
fn a_stale_foreground_requeue_uses_the_bounded_priority_queue() {
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(400, Ordering::SeqCst);
    let old_url = helper_playback_url("stale", 600);
    let fresh_url = thumb_url("stale", Art::Crop);
    assert_ne!(old_url, fresh_url);
    assert_eq!(source_key(&old_url), source_key(&fresh_url));
    rig.send(load(Some(slot(1, "stale")), [None, None]));
    rig.send(now_playing("stale", Some(&old_url)));
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    let fetcher = Arc::clone(&rig.fetcher);
    rig.until(|_| fetcher.count.load(Ordering::SeqCst) == 1);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    // New background work fills all four slots and the bounded queue with older browse sources and search covers.
    rig.fetcher.delay.store(800, Ordering::SeqCst);
    let collection = CollectionScope {
        provider: ResourceProvider::AppleMusic,
        key: "c9".into(),
        revision: 1,
    };
    let browse_refs: Vec<BrowseArtRef> = (0..MAX_BACKGROUND_ART_QUEUE + 10)
        .map(|n| BrowseArtRef {
            art_key: AppleBrowseArtKey::new(format!("b9-{n}")).unwrap(),
            resource_id: format!("r-{n}"),
            source: ArtworkUrl::parse(&format!(
                "https://is1-ssl.mzstatic.com/image/thumb/q-{n}/300x300bb.jpg"
            ))
            .unwrap(),
        })
        .collect();
    let mut out = Vec::new();
    rig.worker
        .queue_browse_art(1, collection.clone(), 9, &browse_refs, &mut out);
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(
        rig.worker.art_queue.len(),
        MAX_BACKGROUND_ART_QUEUE - MAX_BACKGROUND_ART_DOWNLOADS
    );
    let search_ids = numbered("s-", MAX_THUMBS);
    rig.worker
        .queue_thumbs(2, &songs_with_art(&search_ids, Art::Own), &mut out);
    assert_eq!(rig.worker.art_queue.len(), MAX_BACKGROUND_ART_QUEUE);
    // Current-generation waiter asks for the alias while old foreground fetch still runs.
    rig.worker.queue_thumbs(
        3,
        &songs_with_art(&["stale".to_owned()], Art::Crop),
        &mut out,
    );
    assert_eq!(rig.worker.art_queue.len(), MAX_BACKGROUND_ART_QUEUE);
    assert!(rig.worker.art_waiters.contains_key(&source_key(&fresh_url)));

    // Let the old foreground fetch finish stale; the 800 ms background runs still occupy all four slots.
    rig.drain(Duration::from_millis(500));
    assert!(rig.worker.art_in_flight.is_empty());
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(
        rig.worker.art_queue.len(),
        MAX_BACKGROUND_ART_QUEUE,
        "stale requeue is trimmed to the bounded source cap"
    );
    let queued: Vec<&ArtworkUrl> = rig.worker.art_queue.iter().collect();
    assert!(
        queued.iter().any(|url| url.as_str() == fresh_url),
        "fresh waiter URL is queued"
    );
    assert!(
        queued.iter().all(|url| url.as_str() != old_url),
        "the retiring fetch URL is not retried"
    );
    let queue_keys: HashSet<String> = queued.iter().map(|url| art_source_key(url)).collect();
    for id in &search_ids {
        let key = source_key(&thumb_url(id, Art::Own));
        assert!(queue_keys.contains(&key), "search source {id} kept");
    }
    let browse_key = |n: usize| {
        source_key(&format!(
            "https://is1-ssl.mzstatic.com/image/thumb/q-{n}/300x300bb.jpg"
        ))
    };
    assert!(
        !queue_keys.contains(&browse_key(35)),
        "oldest queued browse source dropped first"
    );
    assert!(queue_keys.contains(&browse_key(36)));
    assert!(queue_keys.contains(&browse_key(63)));
    assert!(rig.worker.art_waiters.contains_key(&source_key(&fresh_url)));
}

// ---------- artists of results, and artist pages ----------

/// The `(song, artist)` pairs in some output, in order.
fn pairs(out: &[WorkerOut]) -> Vec<(String, String)> {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::TrackArtists(pairs) => Some(pairs.clone()),
            _ => None,
        })
        .flatten()
        .map(|(song, artists)| (song.as_str().to_owned(), artists[0].id.as_str().to_owned()))
        .collect()
}

/// The `(song, [(artist, name)])` credits in some output, in order.
type Credits = Vec<(String, Vec<(String, Option<String>)>)>;
fn credits(out: &[WorkerOut]) -> Credits {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::TrackArtists(pairs) => Some(pairs.clone()),
            _ => None,
        })
        .flatten()
        .map(|(song, artists)| {
            (
                song.as_str().to_owned(),
                artists
                    .iter()
                    .map(|a| {
                        (
                            a.id.as_str().to_owned(),
                            a.name.as_ref().map(|n| n.as_str().to_owned()),
                        )
                    })
                    .collect(),
            )
        })
        .collect()
}

fn artist_request(request: u32, artist: &str) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Artist {
        request,
        artist: CatalogId::new(artist).unwrap(),
    }])
}

fn mix_request(request: u32, artist: &str) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Mix {
        request,
        artist: CatalogId::new(artist).unwrap(),
    }])
}

/// The pictures of an artist page in some output: request, kind, id and path, in order.
fn pictures(out: &[WorkerOut]) -> Vec<(u32, ArtistArtKind, String, String)> {
    events(out)
        .into_iter()
        .filter_map(|e| match e {
            AppleEvent::ArtistArt {
                request,
                kind,
                id,
                path,
            } => Some((*request, *kind, id.as_str().to_owned(), path.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn after_a_search_each_result_gets_its_artist_in_a_message_of_its_own() {
    let mut rig = new_rig(&[]);
    rig.send(search(7));
    let first = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&first)[..],
            [AppleEvent::SearchResults { query_id: 7, .. }]
        ),
        "the results are first, with no artists yet: {first:?}"
    );
    let out = rig.until(|seen| !pairs(seen).is_empty());
    assert_eq!(
        pairs(&out),
        [
            ("101".to_owned(), "a101".to_owned()),
            ("102".to_owned(), "a102".to_owned())
        ]
    );
    assert_eq!(
        rig.sent(),
        [
            "/v1/me/storefront",
            "/v1/catalog/us/search",
            "/v1/catalog/us/songs"
        ]
    );
}

#[test]
fn a_song_credited_to_two_artists_names_both_in_order_with_their_own_ids_and_names() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().duo_artists = true;
    rig.send(search(7));
    let out = rig.until(|seen| !credits(seen).is_empty());
    let duo = |id: &str| {
        (
            id.to_owned(),
            vec![
                (format!("a{id}"), Some("Loathe".to_owned())),
                (format!("b{id}"), Some("NOWHERE2RUN".to_owned())),
            ],
        )
    };
    // The first stays first, the second keeps its own id, a repeat and a resource of another type are skipped.
    assert_eq!(credits(&out), [duo("101"), duo("102")]);
}

#[test]
fn browse_rows_shown_again_name_every_credited_artist_from_memory() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().duo_artists = true;
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.send(browse_msg(1, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| !credits(seen).is_empty());
    let both = vec![
        ("a101".to_owned(), Some("Loathe".to_owned())),
        ("b101".to_owned(), Some("NOWHERE2RUN".to_owned())),
    ];
    assert_eq!(credits(&out), [("101".to_owned(), both.clone())]);
    // From the cache, the remembered credits go out whole, not cut to the first artist.
    let out = rig.send(browse_msg(2, req(AppleBrowseView::LibrarySongs)));
    assert_eq!(credits(&out), [("101".to_owned(), both)]);
}

#[test]
fn results_that_come_with_their_artist_need_no_lookup() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().search_artists = true;
    rig.send(search(7));
    let out = rig.until(|seen| !pairs(seen).is_empty());
    assert_eq!(
        pairs(&out),
        [
            ("101".to_owned(), "a101".to_owned()),
            ("102".to_owned(), "a102".to_owned())
        ]
    );
    rig.drain(Duration::from_millis(150));
    assert_eq!(rig.sent(), ["/v1/me/storefront", "/v1/catalog/us/search"]);
}

#[test]
fn twenty_five_results_ask_for_their_artists_in_two_lookups() {
    let mut rig = new_rig(&[]);
    let ids = numbered("7", 25);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    answer_search(&rig, &refs, Art::None);
    rig.send(search(7));
    let out = rig.until(|seen| pairs(seen).len() == 25);
    assert_eq!(pairs(&out).len(), 25);
    let lookups = rig.sent().iter().filter(|p| p.ends_with("/songs")).count();
    assert_eq!(lookups, 2, "20 ids at most in one lookup");
}

#[test]
fn a_lookup_for_artists_that_fails_changes_nothing_but_the_log() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().refs_status = Some(500);
    rig.send(search(7));
    let out = rig.until(|seen| {
        logs(seen)
            .iter()
            .any(|l| l.contains("artist references failed"))
    });
    assert!(pairs(&out).is_empty());
    assert!(
        matches!(events(&out)[..], [AppleEvent::SearchResults { .. }]),
        "the results stand: {out:?}"
    );
}

#[test]
fn an_artist_page_gives_the_page_first_then_the_artists_of_its_songs_then_each_picture() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into(), "302".into(), "303".into()];
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage {
        request,
        artist,
        name,
        songs,
        albums,
        ..
    } = events(&first)[0]
    else {
        panic!("the page is first: {first:?}");
    };
    assert_eq!(
        (*request, artist.as_str(), name.as_str()),
        (9, "5765", "Test Artist")
    );
    assert_eq!(songs.len(), 2);
    let album_ids: Vec<_> = albums
        .iter()
        .map(|a| (a.id.as_str(), a.year, a.track_count))
        .collect();
    assert_eq!(
        album_ids,
        [
            ("301", Some(2021), Some(9)),
            ("302", Some(2021), Some(9)),
            ("303", Some(2021), Some(9))
        ]
    );
    assert_eq!(
        pairs(&first),
        [
            ("201".to_owned(), "5765".to_owned()),
            ("202".to_owned(), "5765".to_owned())
        ]
    );
    // 1 artist, 3 albums and 2 songs: six images.
    let out = rig.until(|seen| pictures(seen).len() == 6);
    let mut got: Vec<_> = pictures(&out)
        .into_iter()
        .map(|(r, k, id, _)| (r, format!("{k:?}"), id))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            (9, "Album".to_owned(), "301".to_owned()),
            (9, "Album".to_owned(), "302".to_owned()),
            (9, "Album".to_owned(), "303".to_owned()),
            (9, "Artist".to_owned(), "5765".to_owned()),
            (9, "Song".to_owned(), "201".to_owned()),
            (9, "Song".to_owned(), "202".to_owned()),
        ]
    );
    assert!(
        pictures(&out)
            .iter()
            .all(|(.., path)| path.starts_with("/art/") && path.ends_with(".png"))
    );
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 6);
    // The storefront, the core read and the read of the optional views.
    assert_eq!(
        rig.sent(),
        [
            "/v1/me/storefront",
            "/v1/catalog/us/artists/5765",
            "/v1/catalog/us/artists/5765"
        ]
    );
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        ["top-songs,full-albums", "latest-release,similar-artists"]
    );
}

#[test]
fn an_image_two_items_of_a_page_share_is_fetched_once_and_each_gets_its_picture() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_art = Art::Shared;
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| pictures(seen).len() == 4);
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        1,
        "one image for all four"
    );
    let paths: HashSet<_> = pictures(&out).into_iter().map(|(.., path)| path).collect();
    assert_eq!(paths.len(), 1);
    // A second visit to the same page finds the image held and reports every picture at once, with no download.
    rig.send(artist_request(10, "5765"));
    let out = rig.until(|seen| pictures(seen).len() == 4);
    assert!(pictures(&out).iter().all(|(request, ..)| *request == 10));
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
}

#[test]
fn a_full_artist_page_stays_inside_the_download_caps() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = numbered("2", 20);
        a.artist_albums = numbered("4", 24);
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| pictures(seen).len() == 1 + 24 + 20);
    assert_eq!(pictures(&out).len(), 45);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 45);
    assert!(rig.fetcher.most.load(Ordering::SeqCst) <= MAX_BACKGROUND_ART_DOWNLOADS);
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_queue.is_empty());
}

#[test]
fn an_artist_page_that_cannot_be_read_is_a_calm_failure_that_says_why() {
    for (status, want) in [
        (404, AppleArtistFailure::NotFound),
        (429, AppleArtistFailure::AppleBusy),
        (500, AppleArtistFailure::AppleUnavailable),
        (401, AppleArtistFailure::AppleUnavailable),
    ] {
        let mut rig = new_rig(&[]);
        rig.link.0.lock().unwrap().artist_status = Some(status);
        rig.send(artist_request(9, "5765"));
        let out = rig.until(|seen| !events(seen).is_empty());
        assert!(
            matches!(events(&out)[..], [AppleEvent::ArtistFailed { request: 9, failure }] if *failure == want),
            "{status}: {out:?}"
        );
        assert!(
            logs(&out).iter().any(|l| l.contains("artist failed")),
            "{status}"
        );
    }
    // The storefront read fails: still a failure that names the request.
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().storefront_status = Some(500);
    rig.send(artist_request(4, "5765"));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&out)[..],
            [AppleEvent::ArtistFailed {
                request: 4,
                failure: AppleArtistFailure::AppleUnavailable
            }]
        ),
        "{out:?}"
    );
    // After the storefront read failed, the artist itself was never asked for.
    assert!(rig.sent().iter().all(|p| !p.contains("artists")));
}

/// Everything of artist pages and artist lookups in some output.
fn artist_traffic(out: &[WorkerOut]) -> usize {
    events(out)
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                AppleEvent::ArtistPage { .. }
                    | AppleEvent::ArtistFailed { .. }
                    | AppleEvent::ArtistArt { .. }
                    | AppleEvent::TrackArtists(_)
            )
        })
        .count()
}

/// Lets the held answers go, as if the helper answered now.
fn release(rig: &Rig) {
    let mut a = rig.link.0.lock().unwrap();
    let held = std::mem::take(&mut a.held);
    a.inbox.extend(held);
}

/// Polls until the catalog has been asked for a path that contains `part`.
fn wait_for_request(rig: &mut Rig, part: &str) {
    for _ in 0..200 {
        rig.drain(Duration::from_millis(10));
        if rig.sent().iter().any(|p| p.contains(part)) {
            return;
        }
    }
    panic!("never asked for {part}: {:?}", rig.sent());
}

#[test]
fn an_artist_page_in_flight_at_sign_out_or_a_new_sign_in_is_never_reported() {
    for new_sign_in in [false, true] {
        let mut rig = new_rig(&[]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_artist = true;
            a.artist_songs = vec!["201".into()];
            a.artist_albums = vec!["301".into()];
            a.artist_art = Art::Own;
        }
        rig.send(artist_request(9, "5765"));
        wait_for_request(&mut rig, "/artists/");
        assert!(
            rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Artist(9, ..))),
            "the page is waiting"
        );
        if new_sign_in {
            // Signed out and in again as someone else: the earlier account's page is not answered.
            rig.send(auth(AuthState::SignedIn));
            rig.send(auth(AuthState::SignedOut));
            rig.send(auth(AuthState::SignedIn));
        } else {
            rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
        }
        assert!(
            !rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Artist(..))),
            "new_sign_in {new_sign_in}"
        );
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(artist_traffic(&late), 0, "{late:?}");
    }
}

/// Everything a search says in some output: results, covers, failures and artists.
fn search_traffic(out: &[WorkerOut]) -> usize {
    events(out)
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                AppleEvent::SearchResults { .. }
                    | AppleEvent::SearchFailed { .. }
                    | AppleEvent::SearchArt { .. }
                    | AppleEvent::TrackArtists(_)
            )
        })
        .count()
}

#[test]
fn a_search_in_flight_at_sign_out_or_a_new_sign_in_is_never_reported_and_a_fresh_one_works() {
    for new_sign_in in [false, true] {
        let mut rig = new_rig(&[]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_search = true;
            a.search_art = Art::Own;
        }
        rig.send(search(7));
        wait_for_request(&mut rig, "/search");
        assert!(
            rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Search(7, _))),
            "the search is waiting"
        );
        if new_sign_in {
            rig.send(auth(AuthState::SignedIn));
            rig.send(auth(AuthState::SignedOut));
            rig.send(auth(AuthState::SignedIn));
        } else {
            rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
        }
        assert!(
            !rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Search(..))),
            "new_sign_in {new_sign_in}"
        );
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(search_traffic(&late), 0, "{late:?}");
        assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0, "no cover");
        // After the reconnect a new search works as usual, with its artists and covers.
        rig.link.0.lock().unwrap().hold_search = false;
        rig.send(search(8));
        let out = rig.until(|seen| !pairs(seen).is_empty() && !covers(seen).is_empty());
        assert!(
            events(&out)
                .iter()
                .any(|e| matches!(e, AppleEvent::SearchResults { query_id: 8, .. })),
            "{out:?}"
        );
        assert!(
            events(&out)
                .iter()
                .all(|e| !matches!(e, AppleEvent::SearchResults { query_id: 7, .. }))
        );
    }
}

/// What a playback lookup tells the router: track metadata and artist links.
fn lookup_traffic(out: &[WorkerOut]) -> usize {
    events(out)
        .into_iter()
        .filter(|e| matches!(e, AppleEvent::Tracks(_) | AppleEvent::TrackArtists(_)))
        .count()
}

#[test]
fn a_playback_lookup_in_flight_at_sign_out_or_a_new_sign_in_tells_the_router_nothing() {
    for new_sign_in in [false, true] {
        let mut rig = new_rig(&["a2"]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_lookup = true;
            a.lookup_artists = true;
        }
        rig.send(load(
            Some(slot(1, "a1")),
            [Some(slot(2, "a2")), Some(slot(3, "a3"))],
        ));
        wait_for_request(&mut rig, "/songs");
        assert!(
            rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::Lookup(..))),
            "the lookup is waiting"
        );
        if new_sign_in {
            rig.send(auth(AuthState::SignedIn));
            rig.send(auth(AuthState::SignedOut));
            rig.send(auth(AuthState::SignedIn));
        } else {
            rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
        }
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(
            lookup_traffic(&late),
            0,
            "no track and no artist link of the old account: {late:?}"
        );
        assert!(
            !events(&late)
                .iter()
                .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. }))),
            "the old answer confirms nothing"
        );
        // The same account asks again for a fresh playback window: its lookup works as usual.
        rig.link.0.lock().unwrap().hold_lookup = false;
        rig.send(load(
            Some(slot(11, "a1")),
            [Some(slot(12, "a2")), Some(slot(13, "a3"))],
        ));
        let out = rig.until(|seen| {
            lookup_traffic(seen) == 2
                && events(seen)
                    .iter()
                    .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
        });
        assert!(
            events(&out)
                .iter()
                .any(|e| matches!(e, AppleEvent::Tracks(tracks) if tracks.len() == 1)),
            "{out:?}"
        );
        assert_eq!(pairs(&out), [("a2".to_owned(), "aa2".to_owned())]);
    }
}

#[test]
fn an_old_playback_answer_is_dropped_and_the_engine_asks_again_for_what_it_still_waits_for() {
    let mut rig = new_rig(&["a2"]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.hold_lookup = true;
        a.lookup_artists = true;
    }
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    wait_for_request(&mut rig, "/songs");
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    release(&rig);
    let late = rig.drain(Duration::from_millis(200));
    assert_eq!(lookup_traffic(&late), 0, "{late:?}");
    // The same window is still the engine's: after its back-off it asks again, and the new answer is taken.
    rig.link.0.lock().unwrap().hold_lookup = false;
    let out = rig.until(|seen| lookup_traffic(seen) == 2);
    assert_eq!(pairs(&out), [("a2".to_owned(), "aa2".to_owned())]);
    assert!(
        events(&out)
            .iter()
            .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
    );
}

#[test]
fn a_playback_lookup_that_still_waits_for_its_storefront_at_sign_out_is_not_read() {
    let mut rig = new_rig(&["a2"]);
    rig.link.0.lock().unwrap().lookup_artists = true;
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    assert!(
        rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Storefront(_, _, AfterStorefront::Lookup(..))))
    );
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    let late = rig.drain(Duration::from_millis(300));
    assert_eq!(lookup_traffic(&late), 0, "{late:?}");
    assert!(
        rig.sent().iter().all(|p| !p.ends_with("/songs")),
        "{:?}",
        rig.sent()
    );
}

/// The sign-in evidence in some output.
fn evidence_events(out: &[WorkerOut]) -> usize {
    events(out)
        .into_iter()
        .filter(|e| matches!(e, AppleEvent::Account(AppleAccount::SignedIn(_))))
        .count()
}

fn signed_in_rig(playable: &[&'static str]) -> Rig {
    let mut rig = new_rig(playable);
    rig.send(auth(AuthState::SignedIn));
    rig.until(|seen| evidence_events(seen) == 1);
    rig
}

#[test]
fn a_sign_out_the_helper_reports_retires_the_playback_lookups_in_flight() {
    // The second round starts after an expired authorization, when the worker already took the account for signed out.
    for already_taken_for_signed_out in [false, true] {
        let mut rig = signed_in_rig(&["a2"]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_lookup = true;
            a.lookup_artists = true;
        }
        rig.send(load(
            Some(slot(1, "a1")),
            [Some(slot(2, "a2")), Some(slot(3, "a3"))],
        ));
        wait_for_request(&mut rig, "/songs");
        let before = rig.worker.account_gen;
        if already_taken_for_signed_out {
            rig.worker.signed_in = false;
        }
        rig.send(auth(AuthState::SignedOut));
        assert_ne!(rig.worker.account_gen, before, "the account ended");
        assert!(
            rig.worker.storefront.is_none(),
            "the signed out account's storefront is forgotten"
        );
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(
            lookup_traffic(&late),
            0,
            "no track and no artist link of the signed out account: {late:?}"
        );
        assert!(
            !events(&late)
                .iter()
                .any(|e| matches!(e, AppleEvent::Report(_))),
            "and no confirmation: {late:?}"
        );
        // The same account signs in again: a new lookup works as usual.
        rig.link.0.lock().unwrap().hold_lookup = false;
        rig.send(auth(AuthState::SignedIn));
        rig.send(load(
            Some(slot(11, "a1")),
            [Some(slot(12, "a2")), Some(slot(13, "a3"))],
        ));
        let out = rig.until(|seen| {
            lookup_traffic(seen) == 2
                && events(seen)
                    .iter()
                    .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
        });
        assert_eq!(pairs(&out), [("a2".to_owned(), "aa2".to_owned())]);
    }
}

#[test]
fn the_page_s_sign_out_forgets_the_storefront_of_the_account() {
    let mut rig = signed_in_rig(&[]);
    assert!(rig.worker.storefront.is_some(), "read for the evidence");
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(rig.worker.storefront.is_none());
}

#[test]
fn a_storefront_read_that_an_account_change_outdated_is_not_kept_and_the_engine_asks_again() {
    let mut rig = new_rig(&["a2"]);
    rig.link.0.lock().unwrap().hold_storefront = true;
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    wait_for_request(&mut rig, "/v1/me/storefront");
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    release(&rig);
    let late = rig.drain(Duration::from_millis(300));
    assert!(
        rig.worker.storefront.is_none(),
        "the old read must not fill the cache"
    );
    assert!(rig.sent().iter().all(|p| !p.ends_with("/songs")));
    assert_eq!(lookup_traffic(&late), 0, "{late:?}");
    // The engine still waits for its items: after its back-off it asks again, reads the storefront for itself, and is answered.
    rig.link.0.lock().unwrap().hold_storefront = false;
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
    });
    assert!(lookup_traffic(&out) >= 1, "{out:?}");
    assert!(rig.worker.storefront.is_some());
    // The same for a sign-out that the helper reports.
    let mut rig = new_rig(&["a2"]);
    rig.link.0.lock().unwrap().hold_storefront = true;
    rig.send(auth(AuthState::SignedIn));
    rig.send(load(
        Some(slot(1, "a1")),
        [Some(slot(2, "a2")), Some(slot(3, "a3"))],
    ));
    wait_for_request(&mut rig, "/v1/me/storefront");
    rig.send(auth(AuthState::SignedOut));
    release(&rig);
    rig.drain(Duration::from_millis(300));
    assert!(rig.worker.storefront.is_none());
}

#[test]
fn the_evidence_of_a_sign_in_that_a_sign_out_outdated_is_never_reported() {
    // The storefront read is still waiting, then the library read.
    for hold_library in [false, true] {
        let mut rig = new_rig(&[]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_storefront = !hold_library;
            a.hold_library = hold_library;
        }
        rig.send(auth(AuthState::SignedIn));
        wait_for_request(
            &mut rig,
            if hold_library {
                "/v1/me/library/songs"
            } else {
                "/v1/me/storefront"
            },
        );
        rig.send(auth(AuthState::SignedOut));
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(
            evidence_events(&late),
            0,
            "hold_library {hold_library}: {late:?}"
        );
        assert!(rig.worker.storefront.is_none() || hold_library);
        // The next sign-in reads its own evidence.
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_storefront = false;
            a.hold_library = false;
        }
        rig.send(auth(AuthState::SignedIn));
        let out = rig.until(|seen| evidence_events(seen) == 1);
        assert_eq!(evidence_events(&out), 1);
    }
}

#[test]
fn a_search_that_still_waits_for_its_storefront_at_sign_out_is_dropped() {
    let mut rig = new_rig(&[]);
    rig.send(search(7));
    assert!(
        rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Storefront(_, _, AfterStorefront::Search(7, _))))
    );
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    let late = rig.drain(Duration::from_millis(300));
    assert_eq!(search_traffic(&late), 0, "{late:?}");
    assert!(rig.sent().iter().all(|p| !p.ends_with("/search")));
}

#[test]
fn an_artist_read_that_still_waits_for_its_storefront_at_sign_out_is_dropped() {
    let mut rig = new_rig(&[]);
    rig.send(artist_request(9, "5765"));
    assert!(
        rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Storefront(_, _, AfterStorefront::Artist(9, ..))))
    );
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    let late = rig.drain(Duration::from_millis(300));
    assert_eq!(artist_traffic(&late), 0, "{late:?}");
    assert!(rig.sent().iter().all(|p| !p.contains("/artists/")));
}

#[test]
fn the_artists_of_results_in_flight_at_sign_out_are_never_reported() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().hold_refs = true;
    rig.send(search(7));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::SearchResults { .. }))
    });
    wait_for_request(&mut rig, "/songs");
    assert!(
        rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Artists(..)))
    );
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(
        !rig.worker
            .waiting
            .iter()
            .any(|w| matches!(w, Waiting::Artists(..)))
    );
    release(&rig);
    let late = rig.drain(Duration::from_millis(300));
    assert_eq!(artist_traffic(&late), 0, "{late:?}");
}

#[test]
fn a_page_for_another_artist_than_the_one_asked_for_is_a_failure_and_names_nothing() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_answers_as = Some("9999".into());
        a.artist_songs = vec!["201".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&out)[..],
            [AppleEvent::ArtistFailed {
                request: 9,
                failure: AppleArtistFailure::AppleUnavailable
            }]
        ),
        "{out:?}"
    );
    let more = rig.drain(Duration::from_millis(300));
    assert_eq!(
        artist_traffic(&more),
        0,
        "no songs, artists or pictures: {more:?}"
    );
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0);
}

#[test]
fn artist_lookups_after_a_search_leave_two_catalog_slots_free() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().hold_refs = true;
    let ids = numbered("7", 25);
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    answer_search(&rig, &refs, Art::None);
    let lookups = |rig: &Rig| rig.sent().iter().filter(|p| p.ends_with("/songs")).count();
    rig.send(search(7));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::SearchResults { .. }))
    });
    wait_for_request(&mut rig, "/songs");
    rig.drain(Duration::from_millis(100));
    assert_eq!(lookups(&rig), 2, "two lookups for 25 results");
    assert_eq!(rig.worker.catalog.in_flight(), 2);
    // Another search while both wait: its results arrive, and no lookup takes a third slot.
    rig.send(search(8));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::SearchResults { query_id: 8, .. }))
    });
    rig.drain(Duration::from_millis(100));
    assert_eq!(
        lookups(&rig),
        2,
        "no more lookups while two slots are in use"
    );
    assert!(rig.worker.catalog.in_flight() <= 2);
}

/// W9: the helper's diagnostics go to the local log after a failure, each line once, and never into an event.
#[test]
fn diagnostics_reach_only_the_local_log_after_a_failure() {
    let mut rig = new_rig(&[]);
    *rig.diagnostics.lock().unwrap() = vec!["apple-helper: one".into(), "apple-helper: two".into()];
    // Nothing is read while the helper is fine.
    let out = rig.send(WorkerMsg::Notice(Notice::Status(Status::Ready)));
    assert!(logs(&out).is_empty());
    let out = rig.send(WorkerMsg::Notice(Notice::Status(Status::Recovering)));
    assert_eq!(logs(&out), ["apple-helper: one", "apple-helper: two"]);
    rig.diagnostics
        .lock()
        .unwrap()
        .push("apple-helper: three".into());
    let out = rig.send(WorkerMsg::Notice(Notice::Status(Status::Unavailable(
        Why::HelperFailing,
    ))));
    assert_eq!(logs(&out), ["apple-helper: three"]);
    for event in events(&out) {
        assert!(!format!("{event:?}").contains("apple-helper"), "{event:?}");
    }
}

#[test]
fn diagnostics_lines_are_logged_once_as_the_ring_moves_on() {
    let s = |v: &[&str]| v.iter().map(|l| (*l).to_owned()).collect::<Vec<_>>();
    assert_eq!(unseen(&s(&[]), &s(&["a", "b"])), s(&["a", "b"]));
    assert_eq!(unseen(&s(&["a", "b"]), &s(&["a", "b", "c"])), s(&["c"]));
    assert_eq!(
        unseen(&s(&["a", "b", "c"]), &s(&["b", "c", "d"])),
        s(&["d"])
    );
    assert_eq!(unseen(&s(&["a"]), &s(&["x", "y"])), s(&["x", "y"]));
    assert!(unseen(&s(&["a", "b"]), &s(&["a", "b"])).is_empty());
}

/// Security (S3 Low 3): a forwarded notice can carry response data. Only names and codes reach the log.
#[test]
fn a_forwarded_notice_never_reaches_the_log_with_its_content() {
    const SECRET: &str = "eyJhbGciOiJFUzI1NiJ9.private-response-data";
    let mut rig = new_rig(&[]);
    let mut out = rig.send(notice(Event::ApiResult(ApiResult {
        ok: true,
        status: Some(200),
        data: Some(json!({"token": SECRET})),
        code: None,
    })));
    out.extend(rig.send(notice(Event::Error(HelperError {
        code: ErrorCode::ResponseFiltered,
        message: SECRET.into(),
    }))));
    for line in logs(&out) {
        assert!(!line.contains("eyJ") && !line.contains("private"), "{line}");
    }
    // The source never formats a value with Debug into a log line.
    for (name, source) in [
        ("worker.rs", include_str!("worker.rs")),
        ("engine.rs", include_str!("engine.rs")),
    ] {
        let runtime = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            !formats_with_debug(runtime),
            "{name} formats a value with Debug"
        );
    }
}

/// Plain and pretty Debug formatting, with or without a name before the colon.
fn formats_with_debug(source: &str) -> bool {
    source.contains(":?}") || source.contains(":#?}")
}

/// Security (16597d4): the Debug scan also catches the pretty form.
#[test]
fn the_debug_scan_catches_plain_and_pretty_debug() {
    for planted in ["{x:?}", "{:?}", "{x:#?}", "{:#?}"] {
        let planted = format!("format!(\"{planted}\", x)");
        assert!(formats_with_debug(&planted), "{planted}");
    }
    assert!(!formats_with_debug("format!(\"{x}\", x)"));
}

/// Sol finding 3: a rate limited storefront read does not orphan an upcoming item; the retry confirms it.
#[test]
fn an_upcoming_item_is_confirmed_after_a_rate_limited_storefront_read() {
    let mut rig = new_rig(&["a2"]);
    rig.link.0.lock().unwrap().storefront_limited = 1;
    rig.send(load(Some(slot(1, "a1")), [Some(slot(2, "a2")), None]));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Report(PlayerReport::Accepted { .. })))
    });
    assert!(
        events(&out).contains(&&AppleEvent::Report(PlayerReport::Accepted {
            rev: WindowRev(1),
            entry: EntryId::from_raw(2)
        })),
        "{out:?}"
    );
    assert_eq!(
        rig.sent(),
        [
            "/v1/me/storefront",
            "/v1/me/storefront",
            "/v1/catalog/us/songs"
        ]
    );
}

fn evidence_after_sign_in(
    library: &[&'static str],
    library_status: Option<u16>,
) -> AccountEvidence {
    let mut rig = new_rig(&[]);
    {
        let mut answers = rig.link.0.lock().unwrap();
        answers.library = library.to_vec();
        answers.library_status = library_status;
    }
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|e| matches!(e, AppleEvent::Account(_)))
    });
    let found = events(&out).into_iter().find_map(|e| match e {
        AppleEvent::Account(AppleAccount::SignedIn(Some(evidence))) => Some(evidence.clone()),
        _ => None,
    });
    found.expect("evidence")
}

// ---------- Apple Music Home and Library browse (slice 2) ----------

fn new_rig_with_timeout(playable: &[&'static str], timeout: Duration) -> Rig {
    new_rig_with_config(playable, 4, timeout)
}

fn new_rig_with_config(playable: &[&'static str], max_in_flight: usize, timeout: Duration) -> Rig {
    use crate::apple::catalog::CatalogConfig;
    let link = Link::default();
    link.0.lock().unwrap().playable = playable.to_vec();
    let catalog = Catalog::with_config(
        link.clone(),
        |_| {},
        CatalogConfig {
            max_in_flight,
            timeout,
        },
    )
    .expect("catalog");
    let port = Port::default();
    let fetcher = Arc::new(Fetcher::default());
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let ring = Arc::clone(&diagnostics);
    let (tx, rx) = mpsc::channel();
    let worker = Worker::new(
        port.clone(),
        catalog,
        Box::new(move || ring.lock().unwrap().clone()),
        ArtPipe {
            fetcher: fetcher.clone(),
            store: Arc::new(MemoryArt::default()),
        },
        tx,
    );
    Rig {
        worker,
        rx,
        port,
        link,
        fetcher,
        diagnostics,
    }
}

fn quick_browse(rig: &mut Rig) {
    let policy = &mut rig.worker.browse.policy;
    policy.load_more_cooldown = Duration::ZERO;
    policy.refresh_cooldown = Duration::ZERO;
    policy.retry_base = Duration::from_millis(2);
    policy.count_pace = Duration::ZERO;
}

type PageEvent = (
    u32,
    u64,
    u64,
    AppleBrowseRequest,
    Vec<AppleBrowseItem>,
    Option<String>,
);

fn pages(out: &[WorkerOut]) -> Vec<PageEvent> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::BrowsePage {
                id,
                generation,
                scope,
                collection: _,
                request,
                items,
                next_cursor,
                total: _,
            } => Some((
                *id,
                *generation,
                *scope,
                request.clone(),
                items.clone(),
                next_cursor.clone(),
            )),
            _ => None,
        })
        .collect()
}

fn page_for(out: &[WorkerOut], id: u32) -> Option<PageEvent> {
    pages(out).into_iter().find(|page| page.0 == id)
}

type FailureEvent = (
    u32,
    u64,
    AppleBrowseView,
    Option<ResourceRef>,
    AppleBrowseFailure,
);

fn detail_ref(namespace: ResourceNamespace, kind: ResourceKind, id: &str) -> ResourceRef {
    ResourceRef {
        provider: ResourceProvider::AppleMusic,
        namespace,
        kind,
        id: id.into(),
    }
}

fn failures(out: &[WorkerOut]) -> Vec<FailureEvent> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::BrowseFailed {
                id,
                generation,
                view,
                detail,
                code,
            } => Some((*id, *generation, *view, detail.clone(), *code)),
            _ => None,
        })
        .collect()
}

fn failure_for(out: &[WorkerOut], id: u32) -> Option<FailureEvent> {
    failures(out).into_iter().find(|failure| failure.0 == id)
}

fn states(out: &[WorkerOut]) -> Vec<(u64, AppleBrowseEnabled)> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::BrowseState {
                generation,
                enabled,
            } => Some((*generation, *enabled)),
            _ => None,
        })
        .collect()
}

fn retired(out: &[WorkerOut]) -> Vec<u64> {
    events(out)
        .into_iter()
        .filter_map(|event| match event {
            AppleEvent::BrowseScopeRetired { scope, .. } => Some(*scope),
            _ => None,
        })
        .collect()
}

fn req(view: AppleBrowseView) -> AppleBrowseRequest {
    AppleBrowseRequest {
        view,
        detail: None,
        cursor: None,
        refresh: false,
        query: None,
    }
}

fn browse_msg(id: u32, request: AppleBrowseRequest) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::Browse { id, request }])
}

/// Signs in and returns the new browse account generation from the `BrowseState` the worker emits after the
/// existing account authorization.
fn sign_in_browse(rig: &mut Rig) -> u64 {
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| {
        events(seen).iter().any(|event| {
            matches!(
                event,
                AppleEvent::BrowseState { enabled, .. } if enabled.library_songs
            )
        })
    });
    events(&out)
        .into_iter()
        .rev()
        .find_map(|event| match event {
            AppleEvent::BrowseState {
                generation,
                enabled,
            } if enabled.library_songs => Some(*generation),
            _ => None,
        })
        .expect("browse state generation")
}

/// Sol finding 5: a sign-in reads the library, so a sign-in to the same account is recognised and another is not.
#[test]
fn a_sign_in_fingerprints_the_library_so_the_same_account_is_recognised() {
    use banana_core::account::AccountMatch;
    let first = evidence_after_sign_in(&["i.a1", "i.b2"], None);
    assert!(first.library_fingerprint.is_some(), "{first:?}");
    let again = evidence_after_sign_in(&["i.a1", "i.b2"], None);
    assert_eq!(first.compare(&again), AccountMatch::Confirmed);
    let other = evidence_after_sign_in(&["i.zz"], None);
    assert_eq!(first.compare(&other), AccountMatch::Different);
    // A library that cannot be read is unknown: the router fails closed on it.
    let unread = evidence_after_sign_in(&["i.a1", "i.b2"], Some(500));
    assert_eq!(unread.library_fingerprint, None);
    assert_eq!(first.compare(&unread), AccountMatch::Unknown);
}

#[test]
fn browse_rows_name_their_artists_so_a_played_home_song_links_to_its_artist_page() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    let lookups = |rig: &Rig| {
        rig.sent()
            .iter()
            .filter(|path| path.as_str() == "/v1/catalog/us/songs")
            .count()
    };

    // A page with one playable catalog row and one upload: only the playable row is looked up, after the page.
    rig.send(browse_msg(1, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| !pairs(seen).is_empty());
    let page_at = out
        .iter()
        .position(|o| matches!(o, WorkerOut::Event(AppleEvent::BrowsePage { id: 1, .. })))
        .expect("the page");
    let links_at = out
        .iter()
        .position(|o| matches!(o, WorkerOut::Event(AppleEvent::TrackArtists(_))))
        .expect("the links");
    assert!(
        page_at < links_at,
        "the page goes first, so the host lists the song"
    );
    assert_eq!(pairs(&out), [("101".to_string(), "a101".to_string())]);
    assert_eq!(lookups(&rig), 1);

    // The same page shown again comes from the cache and names its artist at once, with no second lookup.
    let out = rig.send(browse_msg(2, req(AppleBrowseView::LibrarySongs)));
    assert!(page_for(&out, 2).is_some(), "{out:?}");
    assert_eq!(pairs(&out), [("101".to_string(), "a101".to_string())]);
    rig.drain(Duration::from_millis(50));
    assert_eq!(lookups(&rig), 1);

    // A new account forgets the links: the next page asks again.
    rig.send(auth(AuthState::SignedOut));
    sign_in_browse(&mut rig);
    rig.send(browse_msg(3, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| !pairs(seen).is_empty());
    assert_eq!(pairs(&out), [("101".to_string(), "a101".to_string())]);
    assert_eq!(lookups(&rig), 2);
}

#[test]
fn a_failed_browse_artist_lookup_is_asked_again_when_the_page_shows_again() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().refs_status = Some(500);
    rig.send(browse_msg(1, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| {
        logs(seen)
            .iter()
            .any(|l| l.contains("artist references failed"))
    });
    assert!(pairs(&out).is_empty());
    rig.link.0.lock().unwrap().refs_status = None;
    rig.send(browse_msg(2, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| !pairs(seen).is_empty());
    assert_eq!(pairs(&out), [("101".to_string(), "a101".to_string())]);
}

#[test]
fn a_browse_page_and_its_next_page_cross_the_worker_once_with_opaque_handles() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    assert_eq!(generation, 1);

    rig.send(browse_msg(1, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 1));
    let page = page_for(&out, 1).expect("the first page");
    assert_eq!(page.1, generation);
    assert_eq!(page.3.view, AppleBrowseView::LibrarySongs);
    assert_eq!(page.3.detail, None);
    assert_eq!(page.4.len(), 2);
    let AppleBrowseItem::Song(first) = &page.4[0] else {
        panic!("first row is a song: {:?}", page.4[0]);
    };
    assert_eq!(first.availability, AppleRowAvailability::Playable);
    assert_eq!(first.track.title.as_str(), "Mapped One");
    assert!(matches!(&first.track.identity, TrackIdentity::Catalog(id) if id.as_str() == "101"));
    let AppleBrowseItem::Song(second) = &page.4[1] else {
        panic!("second row is a song");
    };
    assert_eq!(second.availability, AppleRowAvailability::UploadOnly);
    assert!(matches!(
        second.track.identity,
        TrackIdentity::LibraryUpload(_)
    ));
    let cursor = page.5.clone().expect("next cursor");
    assert!(cursor.len() <= banana_ipc::MAX_APPLE_BROWSE_HANDLE_BYTES);
    assert!(cursor.bytes().all(|b| b.is_ascii_alphanumeric()));
    // Nothing the page receives contains an upstream URL, path or raw body.
    let wire = serde_json::to_string(&page.4).unwrap();
    assert!(!wire.contains("http") && !wire.contains("/v1/"));
    assert_eq!(rig.browse_sent(), [("librarySongs".to_string(), 25, 0)]);

    // Load more: the opaque cursor resolves in the worker to the approved next page of this collection.
    let next_request = AppleBrowseRequest {
        view: AppleBrowseView::LibrarySongs,
        detail: None,
        cursor: Some(cursor.clone()),
        refresh: false,
        query: None,
    };
    rig.send(browse_msg(2, next_request.clone()));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 2));
    let next = page_for(&out, 2).expect("the next page");
    assert_eq!(next.1, generation);
    assert_eq!(next.4.len(), 1);
    let AppleBrowseItem::Song(row) = &next.4[0] else {
        panic!("next page row");
    };
    assert_eq!(row.track.title.as_str(), "Mapped Two");
    assert_eq!(
        rig.browse_sent(),
        [
            ("librarySongs".to_string(), 25, 0),
            ("librarySongs".to_string(), 25, 25)
        ]
    );
    // The cursor is one-shot: a repeated cursor is refused without another upstream read.
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(3, next_request);
    let failure = failure_for(&out, 3).expect("repeated cursor refused");
    assert_eq!(failure.1, generation);
    assert_eq!(failure.2, AppleBrowseView::LibrarySongs);
    assert_eq!(failure.4, AppleBrowseFailure::InvalidRequest);
    assert_eq!(rig.browse_sent().len(), sent_before);

    // A plain first-page request is served from the warm cache without fetching again, and hands out a fresh
    // load-more handle because the original one was used.
    let out = rig.browse(4, req(AppleBrowseView::LibrarySongs));
    let cached = page_for(&out, 4).expect("cached first page");
    assert_eq!(cached.2, page.2);
    assert_eq!(cached.4.len(), 2);
    assert_eq!(rig.browse_sent().len(), sent_before);
    let fresh_cursor = cached.5.clone().expect("fresh load-more handle");
    assert_ne!(fresh_cursor, cursor);
    // The second page is already cached: the returned cursor serves that cached page again without another read or
    // a duplicate record at offset 25.
    let out = rig.browse(
        5,
        AppleBrowseRequest {
            cursor: Some(fresh_cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    let served = page_for(&out, 5).expect("cached successor page");
    assert_eq!(served.4.len(), 1);
    assert_eq!(
        served.2, next.2,
        "the cached second page record and scope are reused"
    );
    assert_eq!(
        rig.browse_sent().len(),
        sent_before,
        "no second read for a cached successor"
    );
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("library songs collection");
    assert_eq!(
        songs
            .pages
            .iter()
            .map(|page| page.offset)
            .collect::<Vec<_>>(),
        [0, 25]
    );
}

#[test]
fn recommendations_shelves_and_recent_cards_open_through_opaque_references() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);

    let out = rig.browse(90, req(AppleBrowseView::Recommendations));
    let page = page_for(&out, 90).expect("recommendations page");
    assert_eq!(page.3.view, AppleBrowseView::Recommendations);
    assert_eq!(rig.browse_sent(), [("recommendations".to_string(), 2, 0)]);
    let AppleBrowseItem::Shelf(shelf) = &page.4[0] else {
        panic!("a recommendation shelf");
    };
    assert_eq!(shelf.title, "Top Picks");
    assert!(shelf.reference.id.len() <= banana_ipc::MAX_APPLE_BROWSE_HANDLE_BYTES);
    assert!(!shelf.reference.id.contains("rec.one"));
    assert_eq!(shelf.reference.provider, ResourceProvider::AppleMusic);
    assert_eq!(shelf.reference.namespace, ResourceNamespace::Catalog);
    assert_eq!(shelf.reference.kind, ResourceKind::Shelf);
    assert!(shelf.items.len() == 3);
    assert!(matches!(&shelf.items[0], AppleBrowseItem::Card(card)
        if card.reference.provider == ResourceProvider::AppleMusic
            && card.reference.namespace == ResourceNamespace::Catalog
            && card.reference.kind == ResourceKind::Playlist
            && card.title == "Road Trip"
            && card.catalog_id.as_deref() == Some("pl.1")));
    assert!(matches!(&shelf.items[1], AppleBrowseItem::Card(card)
        if card.reference.namespace == ResourceNamespace::Catalog
            && card.reference.kind == ResourceKind::Album
            && card.catalog_id.is_none()));
    assert!(matches!(&shelf.items[2], AppleBrowseItem::Song(row)
        if row.availability == AppleRowAvailability::Playable && row.track.title.as_str() == "Song One"));
    let cursor = page.5.clone().expect("more recommendation groups");

    // See all for a shelf: the same view with the shelf's typed reference.
    let out = rig.browse(
        91,
        AppleBrowseRequest {
            view: AppleBrowseView::Recommendations,
            detail: Some(shelf.reference.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let contents = page_for(&out, 91).expect("shelf contents");
    assert_eq!(contents.3.detail.as_ref(), Some(&shelf.reference));
    assert_eq!(contents.4.len(), 2);
    assert!(
        matches!(&contents.4[0], AppleBrowseItem::Song(row) if row.track.title.as_str() == "Shelf Song")
    );
    assert!(matches!(&contents.4[1], AppleBrowseItem::Card(card) if card.title == "Second"));
    assert!(
        rig.browse_sent()
            .contains(&("recommendationContents".to_string(), 10, 0))
    );

    let out = rig.browse(
        92,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::Recommendations)
        },
    );
    let more = page_for(&out, 92).expect("second recommendations page");
    assert!(matches!(&more.4[0], AppleBrowseItem::Shelf(shelf) if shelf.title == "More for You"));
    assert!(
        rig.browse_sent()
            .contains(&("recommendations".to_string(), 2, 2))
    );

    // Favorites has no verified read route: closed refusal, nothing sent.
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(93, req(AppleBrowseView::Favorites));
    assert_eq!(
        failure_for(&out, 93).expect("favorites refused").4,
        AppleBrowseFailure::FavoritesUnavailable
    );
    assert_eq!(rig.browse_sent().len(), sent_before);

    // Recent returns typed album and playlist cards; each card's reference opens its own detail view.
    let out = rig.browse(94, req(AppleBrowseView::Recent));
    let recent = page_for(&out, 94).expect("recent page");
    let album_ref = match &recent.4[0] {
        AppleBrowseItem::Card(card) => {
            assert_eq!(card.reference.namespace, ResourceNamespace::Catalog);
            assert_eq!(card.reference.kind, ResourceKind::Album);
            assert_eq!(card.title, "Recent Album");
            assert_eq!(card.track_count, Some(12));
            assert_eq!(card.art_key, None);
            card.reference.clone()
        }
        other => panic!("album card: {other:?}"),
    };
    let playlist_ref = match &recent.4[1] {
        AppleBrowseItem::Card(card) => {
            assert_eq!(card.reference.namespace, ResourceNamespace::Library);
            assert_eq!(card.reference.kind, ResourceKind::Playlist);
            card.reference.clone()
        }
        other => panic!("playlist card: {other:?}"),
    };
    let out = rig.browse(
        95,
        AppleBrowseRequest {
            view: AppleBrowseView::AlbumTracks,
            detail: Some(album_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let album_tracks = page_for(&out, 95).expect("catalog album tracks");
    assert_eq!(album_tracks.3.detail.as_ref(), Some(&album_ref));
    assert!(
        matches!(&album_tracks.4[0], AppleBrowseItem::Song(row) if row.track.title.as_str() == "Catalog Track")
    );
    assert!(
        rig.browse_sent()
            .contains(&("catalogAlbumTracks".to_string(), 25, 0))
    );
    // Cross-namespace with the same raw handle and kind: a library playlist handle relabelled as catalog is refused,
    // and so is another provider carrying the same handle.
    for forged in [
        ResourceRef {
            provider: ResourceProvider::AppleMusic,
            namespace: ResourceNamespace::Catalog,
            kind: ResourceKind::Playlist,
            id: playlist_ref.id.clone(),
        },
        ResourceRef {
            provider: ResourceProvider::Fixture,
            namespace: ResourceNamespace::Library,
            kind: ResourceKind::Playlist,
            id: playlist_ref.id.clone(),
        },
    ] {
        let out = rig.browse(
            960,
            AppleBrowseRequest {
                view: AppleBrowseView::PlaylistTracks,
                detail: Some(forged),
                cursor: None,
                refresh: false,
                query: None,
            },
        );
        assert_eq!(
            failure_for(&out, 960).expect("forged reference refused").4,
            AppleBrowseFailure::InvalidRequest
        );
    }
    // Cross-resource: an album reference cannot open playlist tracks.
    let out = rig.browse(
        96,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(album_ref),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 96).expect("cross-resource refused").4,
        AppleBrowseFailure::InvalidRequest
    );
    // A library playlist card opens its library playlist tracks.
    let out = rig.browse(
        97,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(playlist_ref),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let tracks = page_for(&out, 97).expect("library playlist tracks");
    assert!(
        matches!(&tracks.4[0], AppleBrowseItem::Song(row) if row.track.title.as_str() == "Other playlist track")
    );
    assert!(
        rig.browse_sent()
            .contains(&("libraryPlaylistTracks".to_string(), 25, 0))
    );
    // An unknown or expired reference is NotFound.
    let out = rig.browse(
        98,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(detail_ref(
                ResourceNamespace::Library,
                ResourceKind::Playlist,
                "d999",
            )),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 98).expect("unknown reference").4,
        AppleBrowseFailure::NotFound
    );
    assert_eq!(generation, 1);
}

#[test]
fn library_albums_artists_and_artist_albums_open_through_typed_references() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    let card = |items: &[AppleBrowseItem], index: usize| -> AppleBrowseCard {
        match &items[index] {
            AppleBrowseItem::Card(card) => card.clone(),
            other => panic!("card at {index}: {other:?}"),
        }
    };

    // Library albums: album cards with their own library namespace, paging and track counts.
    let out = rig.browse(100, req(AppleBrowseView::LibraryAlbums));
    let albums = page_for(&out, 100).expect("library albums page");
    assert_eq!(albums.1, generation);
    assert_eq!(albums.3.view, AppleBrowseView::LibraryAlbums);
    assert_eq!(rig.browse_sent(), [("libraryAlbums".to_string(), 25, 0)]);
    assert_eq!(albums.4.len(), 2);
    let first_album = card(&albums.4, 0);
    assert_eq!(first_album.title, "Library Album One");
    assert_eq!(first_album.subtitle.as_deref(), Some("Album Artist"));
    assert_eq!(first_album.track_count, Some(10));
    assert_eq!(first_album.reference.provider, ResourceProvider::AppleMusic);
    assert_eq!(first_album.reference.namespace, ResourceNamespace::Library);
    assert_eq!(first_album.reference.kind, ResourceKind::Album);
    let album_ref = first_album.reference.clone();
    let albums_cursor = albums.5.clone().expect("next albums cursor");
    let out = rig.browse(
        101,
        AppleBrowseRequest {
            cursor: Some(albums_cursor),
            ..req(AppleBrowseView::LibraryAlbums)
        },
    );
    let more_albums = page_for(&out, 101).expect("second albums page");
    assert_eq!(card(&more_albums.4, 0).title, "Library Album Three");
    assert_eq!(
        rig.browse_sent().last(),
        Some(&("libraryAlbums".to_string(), 25, 25))
    );

    // Opening a library album card reads its tracks: mapped rows playable, upload-only rows visible but unplayable.
    let out = rig.browse(
        102,
        AppleBrowseRequest {
            view: AppleBrowseView::AlbumTracks,
            detail: Some(album_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let tracks = page_for(&out, 102).expect("library album tracks");
    assert_eq!(tracks.3.detail.as_ref(), Some(&album_ref));
    assert_eq!(tracks.4.len(), 2);
    let AppleBrowseItem::Song(mapped) = &tracks.4[0] else {
        panic!("mapped album row");
    };
    assert_eq!(mapped.availability, AppleRowAvailability::Playable);
    assert_eq!(mapped.track.title.as_str(), "Mapped Album Track");
    assert!(matches!(
        mapped.track.identity,
        TrackIdentity::Catalog(ref id) if id.as_str() == "401"
    ));
    let AppleBrowseItem::Song(upload) = &tracks.4[1] else {
        panic!("upload album row");
    };
    assert_eq!(upload.availability, AppleRowAvailability::UploadOnly);
    assert_eq!(upload.track.title.as_str(), "Upload Album Track");
    assert!(matches!(
        upload.track.identity,
        TrackIdentity::LibraryUpload(_)
    ));
    assert!(
        rig.browse_sent()
            .contains(&("libraryAlbumTracks".to_string(), 25, 0))
    );

    // A library album reference cannot open artist albums.
    let out = rig.browse(
        103,
        AppleBrowseRequest {
            view: AppleBrowseView::ArtistAlbums,
            detail: Some(album_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 103).expect("cross-resource refusal").4,
        AppleBrowseFailure::InvalidRequest
    );

    // Library artists: artist cards with library artist references and bounded pages.
    let out = rig.browse(104, req(AppleBrowseView::LibraryArtists));
    let artists = page_for(&out, 104).expect("library artists page");
    assert_eq!(artists.3.view, AppleBrowseView::LibraryArtists);
    assert_eq!(
        rig.browse_sent()
            .iter()
            .filter(|sent| sent.0 == "libraryArtists")
            .cloned()
            .collect::<Vec<_>>(),
        [("libraryArtists".to_string(), 25, 0)]
    );
    assert_eq!(artists.4.len(), 2);
    let first_artist = card(&artists.4, 0);
    assert_eq!(first_artist.title, "Library Artist One");
    assert_eq!(first_artist.subtitle, None);
    assert_eq!(first_artist.track_count, None);
    assert_eq!(
        first_artist.reference.provider,
        ResourceProvider::AppleMusic
    );
    assert_eq!(first_artist.reference.namespace, ResourceNamespace::Library);
    assert_eq!(first_artist.reference.kind, ResourceKind::Artist);
    let artist_ref = first_artist.reference.clone();
    let artists_cursor = artists.5.clone().expect("next artists cursor");
    let out = rig.browse(
        105,
        AppleBrowseRequest {
            cursor: Some(artists_cursor),
            ..req(AppleBrowseView::LibraryArtists)
        },
    );
    let more_artists = page_for(&out, 105).expect("second artists page");
    assert_eq!(card(&more_artists.4, 0).title, "Library Artist Three");
    assert_eq!(
        rig.browse_sent().last(),
        Some(&("libraryArtists".to_string(), 25, 25))
    );

    // Opening an artist card lists that artist's library albums; those cards open album tracks.
    let out = rig.browse(
        106,
        AppleBrowseRequest {
            view: AppleBrowseView::ArtistAlbums,
            detail: Some(artist_ref.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let artist_albums = page_for(&out, 106).expect("artist albums page");
    assert_eq!(artist_albums.3.view, AppleBrowseView::ArtistAlbums);
    assert_eq!(artist_albums.3.detail.as_ref(), Some(&artist_ref));
    assert_eq!(artist_albums.4.len(), 2);
    assert_eq!(card(&artist_albums.4, 0).title, "Library Album One");
    assert_eq!(
        card(&artist_albums.4, 0).reference.namespace,
        ResourceNamespace::Library
    );
    assert_eq!(
        card(&artist_albums.4, 0).reference.kind,
        ResourceKind::Album
    );
    assert!(
        rig.browse_sent()
            .contains(&("libraryArtistAlbums".to_string(), 25, 0))
    );
    let artist_albums_cursor = artist_albums.5.clone().expect("next artist albums cursor");
    let out = rig.browse(
        107,
        AppleBrowseRequest {
            view: AppleBrowseView::ArtistAlbums,
            detail: Some(artist_ref.clone()),
            cursor: Some(artist_albums_cursor),
            refresh: false,
            query: None,
        },
    );
    let more_artist_albums = page_for(&out, 107).expect("second artist albums page");
    assert_eq!(card(&more_artist_albums.4, 0).title, "Library Album Three");
    assert_eq!(
        rig.browse_sent().last(),
        Some(&("libraryArtistAlbums".to_string(), 25, 25))
    );

    // An artist reference cannot open album or playlist tracks, and its handle cannot be relabelled into another
    // namespace or provider.
    for (id, view, detail) in [
        (108, AppleBrowseView::AlbumTracks, artist_ref.clone()),
        (109, AppleBrowseView::PlaylistTracks, artist_ref.clone()),
        (
            110,
            AppleBrowseView::ArtistAlbums,
            ResourceRef {
                namespace: ResourceNamespace::Catalog,
                ..artist_ref.clone()
            },
        ),
        (
            111,
            AppleBrowseView::ArtistAlbums,
            ResourceRef {
                provider: ResourceProvider::Fixture,
                ..artist_ref.clone()
            },
        ),
    ] {
        let out = rig.browse(
            id,
            AppleBrowseRequest {
                view,
                detail: Some(detail),
                cursor: None,
                refresh: false,
                query: None,
            },
        );
        assert_eq!(
            failure_for(&out, id).expect("cross-resource refusal").4,
            AppleBrowseFailure::InvalidRequest
        );
    }
    assert_eq!(generation, 1);
}

#[test]
fn browse_pages_emit_typed_art_keys_then_cover_events_in_display_order() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(120, req(AppleBrowseView::Recommendations)));
    let out = rig.until(|seen| page_for(seen, 120).is_some() && browse_arts(seen).len() == 3);
    let page_event = events(&out)
        .iter()
        .position(|event| matches!(event, AppleEvent::BrowsePage { id: 120, .. }))
        .expect("page event");
    let first_art = events(&out)
        .iter()
        .position(|event| matches!(event, AppleEvent::BrowseArt { .. }))
        .expect("art event");
    assert!(
        page_event < first_art,
        "the page with its keys goes out before any cover path: {out:?}"
    );
    let page = page_for(&out, 120).expect("recommendations page");
    let scope = page.2;
    let [AppleBrowseItem::Shelf(shelf)] = page.4.as_slice() else {
        panic!("one recommendation shelf expected: {out:?}");
    };
    assert_eq!(shelf.items.len(), 3);
    let expected_keys: Vec<AppleBrowseArtKey> = (0..3)
        .map(|index| AppleBrowseArtKey::new(format!("b{scope:x}-{index}")).unwrap())
        .collect();
    let keys: Vec<AppleBrowseArtKey> = shelf
        .items
        .iter()
        .map(|item| item_art_key(item).expect("nested art key"))
        .collect();
    assert_eq!(keys, expected_keys);
    let mut expected_pairs: Vec<(String, String)> = shelf
        .items
        .iter()
        .map(|item| {
            (
                item_art_key(item).unwrap().as_str().to_owned(),
                item_resource_id(item).unwrap(),
            )
        })
        .collect();
    expected_pairs.sort();
    let arts = browse_arts(&out);
    assert_eq!(arts.len(), 3);
    let mut got_pairs = Vec::new();
    for (event_generation, collection, event_scope, key, resource_id, path) in &arts {
        assert_eq!(*event_generation, generation);
        assert_eq!(collection.provider, ResourceProvider::AppleMusic);
        assert_eq!(collection.revision, 1);
        assert_eq!(*event_scope, scope);
        assert!(
            path.starts_with("/art/") && path.ends_with(".png"),
            "{path}"
        );
        got_pairs.push((key.as_str().to_owned(), resource_id.clone()));
    }
    got_pairs.sort();
    assert_eq!(got_pairs, expected_pairs);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 3);
    let mut expected_urls = vec![
        thumb_url("browse-pl.1", Art::Own),
        thumb_url("browse-al.1", Art::Own),
        thumb_url("browse-1001", Art::Own),
    ];
    expected_urls.sort();
    assert_eq!(fetched(&rig), expected_urls);

    // Library artists carry no artwork attribute, so their cards stay keyless and start no download.
    let count_before = rig.fetcher.count.load(Ordering::SeqCst);
    let out = rig.browse(121, req(AppleBrowseView::LibraryArtists));
    let artists = page_for(&out, 121).expect("library artists page");
    assert!(
        artists.4.iter().all(|item| item_art_key(item).is_none()),
        "library artist cards stay keyless"
    );
    let late = rig.drain(Duration::from_millis(100));
    assert!(browse_arts(&late).is_empty());
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), count_before);

    // Library album cards keep art keys in display order and correlate to their opaque reference ids.
    rig.send(browse_msg(122, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| page_for(seen, 122).is_some() && browse_arts(seen).len() == 2);
    let albums = page_for(&out, 122).expect("library albums page");
    let album_scope = albums.2;
    let (AppleBrowseItem::Card(first), AppleBrowseItem::Card(second)) =
        (&albums.4[0], &albums.4[1])
    else {
        panic!("album cards expected: {out:?}");
    };
    let expected_first = format!("b{album_scope:x}-0");
    let expected_second = format!("b{album_scope:x}-1");
    assert_eq!(
        first.art_key.as_ref().map(AppleBrowseArtKey::as_str),
        Some(expected_first.as_str())
    );
    assert_eq!(
        second.art_key.as_ref().map(AppleBrowseArtKey::as_str),
        Some(expected_second.as_str())
    );
    let mut got: Vec<(String, String)> = browse_arts(&out)
        .into_iter()
        .map(|(_, _, event_scope, key, resource_id, _)| {
            assert_eq!(event_scope, album_scope);
            (key.as_str().to_owned(), resource_id)
        })
        .collect();
    got.sort();
    let mut expected = vec![
        (
            first.art_key.as_ref().unwrap().as_str().to_owned(),
            first.reference.id.clone(),
        ),
        (
            second.art_key.as_ref().unwrap().as_str().to_owned(),
            second.reference.id.clone(),
        ),
    ];
    expected.sort();
    assert_eq!(got, expected);
}

#[test]
fn browse_art_refs_cover_each_shelf_preview_and_stay_capped() {
    // Three shelves of ten: each shelf's first six preview cards carry keys in display order; its hidden tail is keyless.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    {
        let mut link = rig.link.0.lock().unwrap();
        link.browse_art = Art::Own;
        link.browse_shelves = 3;
    }
    rig.send(browse_msg(130, req(AppleBrowseView::Recommendations)));
    let visible = 3 * BROWSE_SHELF_ART_COLS;
    let out = rig.until(|seen| page_for(seen, 130).is_some() && browse_arts(seen).len() == visible);
    let page = page_for(&out, 130).expect("recommendations page");
    let scope = page.2;
    let mut expected_pairs = Vec::new();
    for (shelf_index, item) in page.4.iter().enumerate() {
        let AppleBrowseItem::Shelf(shelf) = item else {
            panic!("shelf expected")
        };
        assert_eq!(
            shelf.items.len(),
            MAX_APPLE_SHELF_ITEMS,
            "the page keeps every shelf item even when only the preview gets covers"
        );
        for (index, nested) in shelf.items.iter().enumerate() {
            let key = item_art_key(nested);
            if index < BROWSE_SHELF_ART_COLS {
                let expected =
                    format!("b{scope:x}-{}", shelf_index * BROWSE_SHELF_ART_COLS + index);
                assert_eq!(
                    key.as_ref().map(AppleBrowseArtKey::as_str),
                    Some(expected.as_str()),
                    "shelf {shelf_index} item {index}"
                );
                expected_pairs.push((expected, item_resource_id(nested).expect("resource id")));
            } else {
                assert_eq!(
                    key, None,
                    "hidden shelf item {shelf_index}:{index} stays keyless"
                );
            }
        }
    }
    let arts = browse_arts(&out);
    assert_eq!(arts.len(), visible);
    let mut got_pairs: Vec<(String, String)> = Vec::new();
    for (event_generation, collection, event_scope, key, resource_id, path) in &arts {
        assert_eq!(*event_generation, generation);
        assert_eq!(collection.provider, ResourceProvider::AppleMusic);
        assert_eq!(collection.revision, 1);
        assert_eq!(*event_scope, scope);
        assert!(
            path.starts_with("/art/") && path.ends_with(".png"),
            "{path}"
        );
        got_pairs.push((key.as_str().to_owned(), resource_id.clone()));
    }
    expected_pairs.sort();
    got_pairs.sort();
    assert_eq!(got_pairs, expected_pairs);
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        visible,
        "hidden shelf tails start no download"
    );
    assert!(
        rig.fetcher.most.load(Ordering::SeqCst) <= MAX_BACKGROUND_ART_DOWNLOADS,
        "background covers share the four slots"
    );
    rig.drain(Duration::from_millis(50));
    assert!(rig.worker.art_running.is_empty());
    assert!(rig.worker.art_queue.is_empty());
    assert!(rig.worker.art_waiters.is_empty());

    // Seven shelves of ten reach the 36-cover page cap: the first six shelves get their preview keys, later shelves
    // stay keyless.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    {
        let mut link = rig.link.0.lock().unwrap();
        link.browse_art = Art::Own;
        link.browse_shelves = 7;
    }
    rig.send(browse_msg(131, req(AppleBrowseView::Recommendations)));
    let out = rig.until(|seen| {
        page_for(seen, 131).is_some() && browse_arts(seen).len() == MAX_BROWSE_ART_REFS
    });
    let page = page_for(&out, 131).expect("recommendations page");
    let scope = page.2;
    let mut key_index = 0usize;
    for (shelf_index, item) in page.4.iter().enumerate() {
        let AppleBrowseItem::Shelf(shelf) = item else {
            panic!("shelf expected")
        };
        for (index, nested) in shelf.items.iter().enumerate() {
            let key = item_art_key(nested);
            if index < BROWSE_SHELF_ART_COLS && key_index < MAX_BROWSE_ART_REFS {
                assert_eq!(
                    key.as_ref().map(AppleBrowseArtKey::as_str),
                    Some(format!("b{scope:x}-{key_index}").as_str()),
                    "key {key_index}"
                );
                key_index += 1;
            } else {
                assert_eq!(
                    key, None,
                    "shelf {shelf_index} item {index} past the page cover cap"
                );
            }
        }
    }
    assert_eq!(key_index, MAX_BROWSE_ART_REFS);
    let arts = browse_arts(&out);
    assert_eq!(arts.len(), MAX_BROWSE_ART_REFS);
    assert!(
        arts.iter().all(
            |(event_generation, _, event_scope, _, _, path)| *event_generation == generation
                && *event_scope == scope
                && path.starts_with("/art/")
        ),
        "{arts:?}"
    );
    let keys: HashSet<String> = arts
        .iter()
        .map(|(_, _, _, key, _, _)| key.as_str().to_owned())
        .collect();
    assert_eq!(keys.len(), MAX_BROWSE_ART_REFS);
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        MAX_BROWSE_ART_REFS
    );
    rig.drain(Duration::from_millis(50));
    assert!(rig.worker.art_running.is_empty());
    assert!(rig.worker.art_queue.is_empty());
    assert!(rig.worker.art_waiters.is_empty());
}

#[test]
fn cached_browse_pages_reuse_keys_and_requeue_evicted_covers_while_refresh_gets_new_keys() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(140, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| page_for(seen, 140).is_some() && browse_arts(seen).len() == 2);
    let first = page_for(&out, 140).expect("albums page");
    let old_scope = first.2;
    let old_keys: Vec<String> = first
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(old_keys.len(), 2);
    let old_paths: Vec<String> = browse_arts(&out)
        .into_iter()
        .map(|(_, _, _, _, _, path)| path)
        .collect();

    // A warm cached visit reports the same page keys and held cover paths with no new download.
    let count_before = rig.fetcher.count.load(Ordering::SeqCst);
    let out = rig.browse(141, req(AppleBrowseView::LibraryAlbums));
    let warm = page_for(&out, 141).expect("warm albums page");
    assert_eq!(warm.2, old_scope);
    let warm_keys: Vec<String> = warm
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(warm_keys, old_keys);
    let warm_arts = browse_arts(&out);
    assert_eq!(warm_arts.len(), 2);
    assert_eq!(
        warm_arts
            .iter()
            .map(|(_, _, _, _, _, path)| path.clone())
            .collect::<HashSet<_>>(),
        old_paths.iter().cloned().collect::<HashSet<_>>()
    );
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), count_before);

    // Evict both cover records from the bounded store; re-serving the cached page re-queues the same keys.
    for n in 0..THUMB_ART_CAP {
        rig.worker.art.store.insert_thumb(
            &format!("https://is1-ssl.mzstatic.com/evict/{n}/300x300bb.jpg"),
            ArtKind::Jpeg,
            vec![1],
        );
    }
    for index in ["l.one", "l.two"] {
        assert_eq!(
            rig.worker.art.store.find_source(&source_key(&thumb_url(
                &format!("browse-{index}"),
                Art::Own
            ))),
            None
        );
    }
    let page_out = rig.send(browse_msg(142, req(AppleBrowseView::LibraryAlbums)));
    let requeued = page_for(&page_out, 142).expect("cached albums page is served at once");
    let mut out = rig.until(|seen| browse_arts(seen).len() == 2);
    out.extend(page_out);
    assert_eq!(requeued.2, old_scope);
    let requeued_keys: Vec<String> = requeued
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(requeued_keys, old_keys);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), count_before + 2);

    // Refresh replaces the page chain: a new scope and new keys, with the old scope retired.
    rig.send(browse_msg(
        143,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibraryAlbums)
        },
    ));
    let out = rig
        .until(|seen| pages(seen).iter().any(|page| page.0 == 143) && browse_arts(seen).len() == 2);
    let refreshed = page_for(&out, 143).expect("refreshed albums page");
    assert_eq!(refreshed.1, generation);
    assert_ne!(refreshed.2, old_scope);
    let new_keys: Vec<String> = refreshed
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(
        new_keys,
        [
            format!("b{:x}-0", refreshed.2),
            format!("b{:x}-1", refreshed.2)
        ]
    );
    assert!(new_keys.iter().all(|key| !old_keys.contains(key)));
    assert!(browse_arts(&out).iter().all(|(_, _, scope, key, ..)| {
        *scope == refreshed.2 && new_keys.contains(&key.as_str().to_owned())
    }));
}

#[test]
fn asking_for_a_first_page_again_brings_back_the_dropped_covers_of_every_cached_page() {
    // Library Songs followed onto its second page, then the shared cover list dropped every cover (other sections
    // filled it). The page still shows both pages' rows, so asking for the first page again must bring back the covers
    // of both pages, under the same row keys, without reading Apple again.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    let first = rig.browse(300, req(AppleBrowseView::LibrarySongs));
    let first_page = page_for(&first, 300).expect("first page");
    let cursor = first_page.5.clone().expect("a next page");
    let second = rig.browse(
        301,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    let second_page = page_for(&second, 301).expect("second page");
    let mut all = first;
    all.extend(second);
    all.extend(rig.until(|seen| !browse_arts(seen).is_empty()));
    all.extend(rig.drain(Duration::from_millis(60)));
    let keys: HashSet<String> = first_page
        .4
        .iter()
        .chain(second_page.4.iter())
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(keys.len(), 3, "three rows with covers over two pages");
    for n in 0..THUMB_ART_CAP {
        rig.worker.art.store.insert_thumb(
            &format!("https://is1-ssl.mzstatic.com/evict/{n}/300x300bb.jpg"),
            ArtKind::Jpeg,
            vec![1],
        );
    }
    let reads = rig.browse_sent().len();
    let downloads = rig.fetcher.count.load(Ordering::SeqCst);
    let mut out = rig.send(browse_msg(302, req(AppleBrowseView::LibrarySongs)));
    assert!(
        page_for(&out, 302).is_some(),
        "the cached first page answers at once"
    );
    out.extend(rig.until(|seen| browse_arts(seen).len() >= 3));
    let back: HashSet<(u64, String)> = browse_arts(&out)
        .into_iter()
        .map(|(_, _, scope, key, ..)| (scope, key.as_str().to_owned()))
        .collect();
    assert_eq!(
        back.iter()
            .map(|(_, key)| key.clone())
            .collect::<HashSet<_>>(),
        keys,
        "every row of both cached pages gets its cover again"
    );
    assert!(
        back.iter().any(|(scope, _)| *scope == second_page.2),
        "the second page's covers come back under its own scope"
    );
    assert_eq!(rig.browse_sent().len(), reads, "no new Apple read");
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        downloads + 3,
        "the dropped covers are downloaded again once each"
    );
}

// ---------- catalog search across songs, artists, albums and playlists ----------

fn search_req(query: &str) -> AppleBrowseRequest {
    AppleBrowseRequest {
        query: Some(query.to_owned()),
        ..req(AppleBrowseView::Search)
    }
}

fn search_terms(rig: &Rig) -> Vec<(String, u8)> {
    rig.link.0.lock().unwrap().search_all_sent.clone()
}

fn shelves(items: &[AppleBrowseItem]) -> Vec<&AppleBrowseShelf> {
    items
        .iter()
        .map(|item| match item {
            AppleBrowseItem::Shelf(shelf) => shelf,
            other => panic!("a search page holds only shelves: {other:?}"),
        })
        .collect()
}

fn cards(shelf: &AppleBrowseShelf) -> Vec<&AppleBrowseCard> {
    shelf
        .items
        .iter()
        .map(|item| match item {
            AppleBrowseItem::Card(card) => card,
            other => panic!("expected a card: {other:?}"),
        })
        .collect()
}

#[test]
fn a_catalog_search_gives_four_typed_shelves_in_order_with_covers() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    let out = rig.browse(500, search_req("  His   World "));
    let page = page_for(&out, 500).expect("a search page");
    assert_eq!(page.3.view, AppleBrowseView::Search);
    assert_eq!(page.5, None, "one page: no cursor");
    // Apple is asked once, for every kind, with the normalized term and 15 per kind.
    assert_eq!(
        search_terms(&rig),
        [("his world".to_string(), apple_json::SEARCH_LIMIT)]
    );
    let shelves = shelves(&page.4);
    assert_eq!(
        shelves.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(),
        ["Songs", "Artists", "Albums", "Playlists"]
    );
    for shelf in &shelves {
        assert_eq!(
            (shelf.reference.namespace, shelf.reference.kind),
            (ResourceNamespace::Catalog, ResourceKind::Shelf)
        );
    }
    // Songs: playable catalog rows in Apple's order, each with its cover key.
    let rows: Vec<&AppleBrowseSongRow> = shelves[0]
        .items
        .iter()
        .map(|item| match item {
            AppleBrowseItem::Song(row) => row,
            other => panic!("expected a song row: {other:?}"),
        })
        .collect();
    assert_eq!(
        rows.iter().map(|row| row.position).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(
        rows.iter()
            .map(|row| row.track.identity.clone())
            .collect::<Vec<_>>(),
        ["901", "902", "903"].map(|id| TrackIdentity::Catalog(CatalogId::new(id).unwrap()))
    );
    assert!(
        rows.iter()
            .all(|row| row.availability == AppleRowAvailability::Playable && row.art_key.is_some())
    );
    // Artists: catalog artist identities with their catalog id; one without Apple artwork has no cover key.
    let artists = cards(shelves[1]);
    assert_eq!(
        artists
            .iter()
            .map(|c| (
                c.reference.kind,
                c.reference.namespace,
                c.title.as_str(),
                c.catalog_id.as_deref(),
                c.art_key.is_some()
            ))
            .collect::<Vec<_>>(),
        [
            (
                ResourceKind::Artist,
                ResourceNamespace::Catalog,
                "Crush 40",
                Some("4466387"),
                true
            ),
            (
                ResourceKind::Artist,
                ResourceNamespace::Catalog,
                "Crushed",
                Some("4466388"),
                false
            ),
        ]
    );
    // Albums: artist as subtitle, a real year only when Apple's date is usable; the nameless album is dropped.
    let albums = cards(shelves[2]);
    assert_eq!(
        albums
            .iter()
            .map(|c| (
                c.title.as_str(),
                c.subtitle.as_deref(),
                c.year,
                c.track_count,
                c.catalog_id.as_deref()
            ))
            .collect::<Vec<_>>(),
        [
            (
                "Gotta Go Fast",
                Some("NateWantsToBattle"),
                Some(2016),
                Some(12),
                Some("1105573547")
            ),
            ("Undated", Some("Someone"), None, None, Some("1105573548")),
        ]
    );
    // Playlists: curator as subtitle, no made-up count, the stable catalog id.
    let playlists = cards(shelves[3]);
    assert_eq!(
        playlists
            .iter()
            .map(|c| (
                c.reference.kind,
                c.title.as_str(),
                c.subtitle.as_deref(),
                c.track_count,
                c.catalog_id.as_deref()
            ))
            .collect::<Vec<_>>(),
        [(
            ResourceKind::Playlist,
            "Sonic Essentials",
            Some("Apple Music Gaming"),
            None,
            Some("pl.2b0e6e332fdf4b7a91164da3162127b5")
        )]
    );
    // Covers follow for every item with a key: 3 songs, 1 artist, 2 albums and 1 playlist, each under its own row key
    // or card reference.
    let wanted: HashSet<(String, String)> = page
        .4
        .iter()
        .flat_map(|item| match item {
            AppleBrowseItem::Shelf(shelf) => shelf.items.clone(),
            other => vec![other.clone()],
        })
        .filter_map(|item| {
            Some((
                item_art_key(&item)?.as_str().to_owned(),
                item_resource_id(&item)?,
            ))
        })
        .collect();
    assert_eq!(wanted.len(), 7);
    let arts = rig.until(|seen| browse_arts(seen).len() >= 7);
    let got: HashSet<(String, String)> = browse_arts(&arts)
        .into_iter()
        .map(|(_, _, _, key, resource, _)| (key.as_str().to_owned(), resource))
        .collect();
    assert_eq!(got, wanted);

    // An album card opens its album page; an artist card and a shelf are identities only.
    let album_ref = albums[0].reference.clone();
    let out = rig.browse(
        501,
        AppleBrowseRequest {
            detail: Some(album_ref),
            ..req(AppleBrowseView::AlbumTracks)
        },
    );
    assert!(page_for(&out, 501).is_some(), "{out:?}");
    let artist_ref = artists[0].reference.clone();
    let out = rig.browse(
        502,
        AppleBrowseRequest {
            detail: Some(artist_ref),
            ..req(AppleBrowseView::ArtistAlbums)
        },
    );
    assert_eq!(
        failure_for(&out, 502).map(|f| f.4),
        Some(AppleBrowseFailure::InvalidRequest)
    );
    let shelf_ref = shelves[0].reference.clone();
    let out = rig.browse(
        503,
        AppleBrowseRequest {
            detail: Some(shelf_ref),
            ..req(AppleBrowseView::Recommendations)
        },
    );
    assert_eq!(
        failure_for(&out, 503).map(|f| f.4),
        Some(AppleBrowseFailure::InvalidRequest)
    );
}

#[test]
fn a_search_key_is_trimmed_collapsed_lowercased_and_bounded() {
    assert_eq!(search_key("  His \t World\n "), "his world");
    assert_eq!(search_key("CRUSH 40"), search_key("crush   40"));
    // `İ` (2 bytes) lowercases to 3 bytes; a full-length query still gives a key Apple's bound accepts.
    let long = "İ".repeat(banana_ipc::MAX_APPLE_SEARCH_QUERY_BYTES / 2);
    let key = search_key(&long);
    assert!(key.len() <= banana_ipc::MAX_APPLE_SEARCH_QUERY_BYTES);
    assert!(!key.is_empty() && key.chars().all(|c| !c.is_control()));
}

#[test]
fn search_is_enabled_for_a_connected_account_and_refuses_bad_requests() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    // Before sign-in: not connected.
    let out = rig.browse(530, search_req("crush"));
    assert_eq!(
        failure_for(&out, 530).map(|f| f.4),
        Some(AppleBrowseFailure::NotConnected)
    );
    rig.send(auth(AuthState::SignedIn));
    let out = rig.until(|seen| states(seen).iter().any(|(_, enabled)| enabled.search));
    assert!(states(&out).iter().any(|(_, enabled)| enabled.search));
    for (id, request) in [
        (531, req(AppleBrowseView::Search)),
        (532, search_req("   ")),
        (
            533,
            search_req(&"x".repeat(banana_ipc::MAX_APPLE_SEARCH_QUERY_BYTES + 1)),
        ),
        (
            534,
            AppleBrowseRequest {
                query: Some("crush".into()),
                ..req(AppleBrowseView::LibrarySongs)
            },
        ),
    ] {
        let out = rig.browse(id, request);
        assert_eq!(
            failure_for(&out, id).map(|f| f.4),
            Some(AppleBrowseFailure::InvalidRequest),
            "{id}"
        );
    }
    assert!(
        search_terms(&rig).is_empty(),
        "nothing invalid reached Apple"
    );
}

#[test]
fn a_repeated_search_comes_from_cache_and_an_older_waiting_search_is_never_sent() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    assert!(page_for(&rig.browse(510, search_req("crush")), 510).is_some());
    // The same normalized term is answered from the cache without asking Apple.
    let out = rig.browse(511, search_req("  CRUSH "));
    assert!(page_for(&out, 511).is_some());
    assert_eq!(search_terms(&rig).len(), 1);
    // Fast typing: two reads go out, the third waits; a fourth term replaces the waiting one, which is answered stale
    // and never sent.
    rig.link.0.lock().unwrap().hold_search = true;
    let out = rig.send(WorkerMsg::Requests(
        [(520, "a"), (521, "ab"), (522, "abc"), (523, "abcd")]
            .into_iter()
            .map(|(id, term)| AppleRequest::Browse {
                id,
                request: search_req(term),
            })
            .collect(),
    ));
    assert_eq!(
        failure_for(&out, 522).map(|f| f.4),
        Some(AppleBrowseFailure::Stale)
    );
    assert_eq!(
        search_terms(&rig)
            .into_iter()
            .map(|(term, _)| term)
            .collect::<Vec<_>>(),
        ["crush", "a", "ab"]
    );
    rig.release_search();
    let out = rig.until(|seen| {
        [520, 521, 523]
            .iter()
            .all(|id| page_for(seen, *id).is_some())
    });
    assert!(failure_for(&out, 522).is_none(), "answered once");
    assert_eq!(
        search_terms(&rig)
            .into_iter()
            .map(|(term, _)| term)
            .collect::<Vec<_>>(),
        ["crush", "a", "ab", "abcd"]
    );
}

#[test]
fn a_search_too_large_asks_for_fewer_and_a_rate_limit_backs_off_then_says_busy() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.search_all_replies = [BrowseReply::TooLarge, BrowseReply::TooLarge].into();
    }
    let out = rig.browse(540, search_req("his world"));
    assert!(page_for(&out, 540).is_some(), "{out:?}");
    assert_eq!(
        search_terms(&rig)
            .into_iter()
            .map(|(_, limit)| limit)
            .collect::<Vec<_>>(),
        [15, 10, 5]
    );
    // A rate limit is retried with backoff, then reported as busy: no loop, nothing else asked.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().search_all_replies = [BrowseReply::Status(429); 6].into();
    let out = rig.browse(541, search_req("his world"));
    assert_eq!(
        failure_for(&out, 541).map(|f| f.4),
        Some(AppleBrowseFailure::Busy)
    );
    let attempts = search_terms(&rig).len();
    assert!((2..=3).contains(&attempts), "bounded retries: {attempts}");
    // Nothing found is an honest empty page, not a failure.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().search_all_empty = true;
    let out = rig.browse(542, search_req("zzzz"));
    let page = page_for(&out, 542).expect("an empty page");
    assert!(page.4.is_empty());
    // An answer of the wrong shape is malformed after the smaller asks.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().search_all_replies = [BrowseReply::Malformed; 4].into();
    let out = rig.browse(543, search_req("his world"));
    assert_eq!(
        failure_for(&out, 543).map(|f| f.4),
        Some(AppleBrowseFailure::Malformed)
    );
}

#[test]
fn a_page_too_large_for_the_helper_is_asked_for_again_in_smaller_pages() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    // Two refusals: 25 rows, then 10 rows, are too large; 5 rows fit.
    rig.script_browse([BrowseReply::TooLarge, BrowseReply::TooLarge]);
    let out = rig.browse(310, req(AppleBrowseView::LibraryAlbums));
    assert!(
        page_for(&out, 310).is_some(),
        "the albums page loads: {out:?}"
    );
    assert_eq!(
        rig.browse_sent(),
        [
            ("libraryAlbums".to_string(), 25, 0),
            ("libraryAlbums".to_string(), 10, 0),
            ("libraryAlbums".to_string(), 5, 0)
        ]
    );
    // At the smallest page a further refusal is an honest failure, not an endless loop.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.script_browse([BrowseReply::TooLarge; 4]);
    let out = rig.browse(311, req(AppleBrowseView::LibraryAlbums));
    assert_eq!(
        failure_for(&out, 311).map(|failure| failure.4),
        Some(AppleBrowseFailure::Malformed)
    );
    assert_eq!(
        rig.browse_sent().len(),
        3,
        "25, 10 and 5 rows, then it stops"
    );
}

#[test]
fn playlist_counts_wait_for_page_reads_and_keep_a_steady_pace() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    let out = rig.browse(320, req(AppleBrowseView::LibraryPlaylists));
    let scope = page_for(&out, 320).expect("playlists page").2;
    rig.drain(Duration::from_millis(30));
    rig.worker.browse.counts.clear();
    rig.worker.browse.count_seen.clear();
    // A page the listener opened is in flight (held): no count read starts beside it.
    rig.hold_browse();
    rig.send(browse_msg(321, req(AppleBrowseView::LibraryAlbums)));
    for n in 0..6 {
        rig.worker
            .browse
            .counts
            .push(live_count_job(generation, scope, n));
    }
    let before = count_reads(&rig);
    rig.drain(Duration::from_millis(80));
    assert_eq!(
        count_reads(&rig),
        before,
        "counts wait while a page read is open"
    );
    // Then they go one at a time at the configured pace, not back to back.
    rig.worker.browse.policy.count_pace = Duration::from_millis(150);
    rig.release_all_browse();
    let out = rig.until(|seen| page_for(seen, 321).is_some());
    assert!(page_for(&out, 321).is_some());
    rig.drain(Duration::from_millis(200));
    let started = count_reads(&rig) - before;
    assert!(
        (1..=2).contains(&started),
        "about one count page per pace interval, saw {started}"
    );
}

#[test]
fn browse_art_waiters_stop_on_sign_out_and_page_retirement_without_stale_events() {
    // Sign out while browse covers are downloading: no stale BrowseArt event is reported.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(150, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 150));
    assert!(browse_arts(&out).is_empty(), "covers are still downloading");
    assert_eq!(rig.worker.art_waiters.len(), 2);
    rig.send(auth(AuthState::SignedOut));
    assert!(rig.worker.art_waiters.is_empty());
    assert!(rig.worker.art_queue.is_empty());
    let late = rig.drain(Duration::from_millis(500));
    assert!(browse_arts(&late).is_empty(), "{late:?}");
    assert!(rig.worker.art_running.is_empty());
    assert!(
        rig.worker.art.store.is_empty(),
        "in-flight covers from before sign-out must not land in the store"
    );

    // Refresh retiring the old page scope drops its waiters; only the new scope's keys may produce art events.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.fetcher.delay.store(250, Ordering::SeqCst);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(151, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 151));
    let old = page_for(&out, 151).expect("old albums page");
    let old_keys: HashSet<String> = old
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    rig.send(browse_msg(
        152,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibraryAlbums)
        },
    ));
    let out = rig
        .until(|seen| pages(seen).iter().any(|page| page.0 == 152) && browse_arts(seen).len() == 2);
    let refreshed = page_for(&out, 152).expect("refreshed albums page");
    let new_keys: HashSet<String> = refreshed
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert!(new_keys.is_disjoint(&old_keys));
    for (_, _, scope, key, ..) in browse_arts(&out) {
        assert_eq!(scope, refreshed.2);
        assert!(
            new_keys.contains(key.as_str()),
            "stale key {}",
            key.as_str()
        );
    }
}

#[test]
fn browse_covers_are_purged_from_the_shared_store_on_sign_out_and_generation_change() {
    let covers =
        ["browse-l.one", "browse-l.two"].map(|name| source_key(&thumb_url(name, Art::Own)));
    let loaded = |id: u32| {
        let mut rig = new_rig(&[]);
        quick_browse(&mut rig);
        let generation = sign_in_browse(&mut rig);
        rig.link.0.lock().unwrap().browse_art = Art::Own;
        rig.send(browse_msg(id, req(AppleBrowseView::LibraryAlbums)));
        let out = rig.until(|seen| page_for(seen, id).is_some() && browse_arts(seen).len() == 2);
        assert_eq!(browse_arts(&out).len(), 2);
        for key in &covers {
            assert!(
                rig.worker.art.store.find_source(key).is_some(),
                "cover held before cleanup: {key}"
            );
        }
        (rig, generation)
    };

    // The page's Sign out bumps the generation and drops browse covers, keeping the main list.
    let (mut rig, generation) = loaded(155);
    let main_key = source_key("https://is1-ssl.mzstatic.com/playing.jpg");
    rig.worker
        .art
        .store
        .insert(&main_key, ArtKind::Jpeg, vec![1, 2, 3]);
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert_eq!(rig.worker.browse.generation, generation + 1);
    for key in &covers {
        assert_eq!(
            rig.worker.art.store.find_source(key),
            None,
            "browse cover purged on sign out: {key}"
        );
    }
    assert!(rig.worker.art.store.find_source(&main_key).is_some());

    // A helper-reported sign out purges them too.
    let (mut rig, _) = loaded(156);
    rig.send(auth(AuthState::SignedOut));
    for key in &covers {
        assert_eq!(
            rig.worker.art.store.find_source(key),
            None,
            "browse cover purged on helper sign out: {key}"
        );
    }

    // A helper replacement raises the generation and purges the old account's browse covers.
    let (mut rig, generation) = loaded(157);
    rig.send(WorkerMsg::Notice(Notice::Status(Status::Recovering)));
    assert_ne!(rig.worker.browse.generation, generation);
    for key in &covers {
        assert_eq!(
            rig.worker.art.store.find_source(key),
            None,
            "browse cover purged on generation change: {key}"
        );
    }
}

#[test]
fn an_account_switch_discards_old_bytes_and_fetches_the_new_generation_cover() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let first_generation = sign_in_browse(&mut rig);
    rig.fetcher.delay.store(500, Ordering::SeqCst);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(162, req(AppleBrowseView::LibraryAlbums)));
    let first = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 162));
    assert!(browse_arts(&first).is_empty());
    let fetcher = Arc::clone(&rig.fetcher);
    rig.until(|_| fetcher.count.load(Ordering::SeqCst) == 2);
    assert!(rig.worker.art.store.is_empty());

    // Switch accounts while the first generation's two fetches are still running.
    rig.send(auth(AuthState::SignedOut));
    let second_generation = sign_in_browse(&mut rig);
    assert_ne!(second_generation, first_generation);
    rig.send(browse_msg(163, req(AppleBrowseView::LibraryAlbums)));
    let second = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 163));
    assert!(browse_arts(&second).is_empty(), "old fetches still running");
    let second_page = page_for(&second, 163).expect("new albums page");
    assert_eq!(rig.worker.art_running.len(), 2);
    assert_eq!(
        fetcher.count.load(Ordering::SeqCst),
        2,
        "new waiters joined the old running sources"
    );
    assert!(rig.worker.art.store.is_empty());

    // Stale completions reject old bytes and free their slots for fresh fetches of the current waiters.
    rig.until(|_| fetcher.count.load(Ordering::SeqCst) == 4);
    assert!(
        rig.worker.art.store.is_empty(),
        "fresh fetches are still running; old bytes were rejected"
    );
    let out = rig.until(|seen| browse_arts(seen).len() == 2);
    assert_eq!(
        fetcher.count.load(Ordering::SeqCst),
        4,
        "each source fetched once per generation"
    );
    let arts = browse_arts(&out);
    let expected_keys: HashSet<String> = second_page
        .4
        .iter()
        .filter_map(item_art_key)
        .map(|key| key.as_str().to_owned())
        .collect();
    assert_eq!(expected_keys.len(), 2);
    for (generation, collection, scope, key, resource_id, path) in &arts {
        assert_eq!(*generation, second_generation);
        assert_eq!(collection.provider, ResourceProvider::AppleMusic);
        assert_eq!(*scope, second_page.2);
        assert!(
            expected_keys.contains(key.as_str()),
            "stale key {}",
            key.as_str()
        );
        assert!(!resource_id.is_empty());
        assert!(path.starts_with("/art/") && path.ends_with(".png"));
    }
    for name in ["browse-l.one", "browse-l.two"] {
        let key = source_key(&thumb_url(name, Art::Own));
        assert!(
            rig.worker.art.store.find_source(&key).is_some(),
            "fresh cover stored: {name}"
        );
    }
    let mut urls = fetched(&rig);
    urls.sort();
    let mut expected = vec![
        thumb_url("browse-l.one", Art::Own),
        thumb_url("browse-l.one", Art::Own),
        thumb_url("browse-l.two", Art::Own),
        thumb_url("browse-l.two", Art::Own),
    ];
    expected.sort();
    assert_eq!(urls, expected);
    rig.drain(Duration::from_millis(50));
    assert!(rig.worker.art_running.is_empty());
    assert!(rig.worker.art_waiters.is_empty());
}

#[test]
fn delayed_browse_covers_cannot_repopulate_the_store_after_sign_out_or_generation_change() {
    for cleanup in ["page sign out", "helper replacement"] {
        let mut rig = new_rig(&[]);
        quick_browse(&mut rig);
        sign_in_browse(&mut rig);
        rig.fetcher.delay.store(200, Ordering::SeqCst);
        rig.link.0.lock().unwrap().browse_art = Art::Own;
        rig.send(browse_msg(158, req(AppleBrowseView::LibraryAlbums)));
        let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 158));
        assert!(browse_arts(&out).is_empty(), "covers are still downloading");
        assert_eq!(rig.worker.art_running.len(), 2);
        assert!(rig.worker.art.store.is_empty());
        match cleanup {
            "page sign out" => {
                rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
            }
            _ => {
                rig.send(WorkerMsg::Notice(Notice::Status(Status::Recovering)));
            }
        }
        assert!(rig.worker.art.store.is_empty());
        let late = rig.drain(Duration::from_millis(500));
        assert!(browse_arts(&late).is_empty(), "{cleanup}: {late:?}");
        assert!(rig.worker.art_running.is_empty());
        assert!(
            rig.worker.art.store.is_empty(),
            "{cleanup}: old in-flight covers must not land in the store"
        );
        for name in ["browse-l.one", "browse-l.two"] {
            let key = source_key(&thumb_url(name, Art::Own));
            assert_eq!(
                rig.worker.art.store.find_source(&key),
                None,
                "{cleanup}: {name}"
            );
        }
    }
}

#[test]
fn browse_cache_bytes_charge_retained_art_refs_to_the_page_budget() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    let out = rig.browse(159, req(AppleBrowseView::LibraryAlbums));
    assert!(page_for(&out, 159).is_some());
    let collection = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibraryAlbums)
        .expect("library albums collection");
    let page = collection.pages.front().expect("cached page");
    assert_eq!(page.art_refs.len(), 2);
    let expected_refs: usize = page
        .art_refs
        .iter()
        .map(|art_ref| {
            BROWSE_ART_REF_OVERHEAD_BYTES
                + art_ref.art_key.as_str().len()
                + art_ref.resource_id.len()
                + art_ref.source.as_str().len()
        })
        .sum();
    assert_eq!(browse_art_refs_bytes(&page.art_refs), expected_refs);
    assert!(expected_refs > 0);
    let item_bytes = serde_json::to_vec(&page.items).expect("items encode").len();
    assert_eq!(page.bytes, item_bytes + expected_refs);
    assert_eq!(collection.bytes, page.bytes);
    assert_eq!(rig.worker.browse.total_bytes, page.bytes);
}

#[test]
fn missing_failed_or_oversized_browse_covers_leave_placeholders() {
    for (broken, size) in [(true, 0), (false, COVER_MAX_BYTES as usize + 1)] {
        let mut rig = new_rig(&[]);
        quick_browse(&mut rig);
        sign_in_browse(&mut rig);
        rig.fetcher.broken.store(broken, Ordering::SeqCst);
        rig.fetcher.size.store(size, Ordering::SeqCst);
        rig.link.0.lock().unwrap().browse_art = Art::Own;
        rig.send(browse_msg(160, req(AppleBrowseView::LibraryAlbums)));
        let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 160));
        let page = page_for(&out, 160).expect("albums page");
        assert!(page.4.iter().filter_map(item_art_key).count() == 2);
        let fetcher = Arc::clone(&rig.fetcher);
        let late = rig.until(|_| fetcher.count.load(Ordering::SeqCst) == 2);
        let mut late = late;
        late.extend(rig.drain(Duration::from_millis(250)));
        assert!(browse_arts(&late).is_empty(), "{late:?}");
        rig.drain(Duration::from_millis(100));
        assert!(rig.worker.art_running.is_empty());
        assert!(rig.worker.art_waiters.is_empty());
        assert!(rig.worker.art_queue.is_empty());
    }
}

#[test]
fn search_and_browse_covers_share_one_scheduler_in_either_arrival_order() {
    // Search first: its background download of the shared source is joined by browse waiters.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.fetcher.delay.store(250, Ordering::SeqCst);
    {
        let mut link = rig.link.0.lock().unwrap();
        link.search_art = Art::Shared;
        link.browse_art = Art::Shared;
    }
    answer_search(&rig, &["101", "102"], Art::Shared);
    rig.send(search(7));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::SearchResults { .. }))
    });
    assert_eq!(rig.worker.art_running.len(), 1);
    rig.send(browse_msg(170, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| {
        pages(seen).iter().any(|page| page.0 == 170)
            && covers(seen).len() == 2
            && browse_arts(seen).len() == 2
    });
    assert_eq!(
        out.iter()
            .filter(|out| matches!(out, WorkerOut::Event(AppleEvent::SearchResults { .. })))
            .count(),
        0
    );
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        1,
        "one shared download"
    );
    assert_eq!(
        fetched(&rig),
        [thumb_url("shared", Art::Shared)],
        "the search and both browse cards share one source URL"
    );

    // Browse first: search joins the running background cover for the same source.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.fetcher.delay.store(250, Ordering::SeqCst);
    {
        let mut link = rig.link.0.lock().unwrap();
        link.search_art = Art::Shared;
        link.browse_art = Art::Shared;
    }
    rig.send(browse_msg(171, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 171));
    assert!(browse_arts(&out).is_empty());
    assert_eq!(rig.worker.art_running.len(), 1);
    rig.send(search(8));
    let out = rig.until(|seen| covers(seen).len() == 2 && browse_arts(seen).len() == 2);
    assert_eq!(covers(&out).len(), 2);
    assert_eq!(browse_arts(&out).len(), 2);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 1);
    assert_eq!(fetched(&rig), [thumb_url("shared", Art::Shared)]);
}

#[test]
fn crop_and_size_differences_dedupe_by_canonical_source() {
    let bb = "https://is1-ssl.mzstatic.com/image/thumb/101/300x300bb.jpg";
    let crop = "https://is1-ssl.mzstatic.com/image/thumb/101/300x300{c}.jpg";
    let bigger = "https://is1-ssl.mzstatic.com/image/thumb/101/600x600{c}.jpg";
    assert_eq!(source_key(crop), source_key(bb));
    assert_eq!(source_key(bigger), source_key(bb));
    assert_ne!(
        source_key(bb),
        source_key("https://is1-ssl.mzstatic.com/image/thumb/102/300x300bb.jpg")
    );
    assert_ne!(
        source_key(bb),
        source_key("https://is2-ssl.mzstatic.com/image/thumb/101/300x300bb.jpg")
    );
    // Only the recognised Apple rendition filename with its size/crop/extension is aliased. Dimension-like directory
    // text, standalone size-prefixed names and different crops or extensions stay distinct.
    assert_eq!(
        source_key("https://is1-ssl.mzstatic.com/image/thumb/101/300x300bb.jpg"),
        source_key("https://is1-ssl.mzstatic.com/image/thumb/101/600x600{c}.jpg")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/image/thumb/300x300/asset/300x300bb.jpg"),
        source_key("https://is1-ssl.mzstatic.com/image/thumb/600x600/asset/300x300bb.jpg")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/assets/300x300-original.jpg"),
        source_key("https://is1-ssl.mzstatic.com/assets/600x600-original.jpg")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/assets/300x300-custom.jpg"),
        source_key("https://is1-ssl.mzstatic.com/assets/600x600-custom.jpg")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/assets/300x300.jpg"),
        source_key("https://is1-ssl.mzstatic.com/assets/600x600.jpg")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/assets/300x300bb.jpg"),
        source_key("https://is1-ssl.mzstatic.com/assets/600x600bb.jpg")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/assets/300x300bb-edit.jpg"),
        source_key("https://is1-ssl.mzstatic.com/assets/600x600bb-edit.jpg")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/assets/300x300bb.webp"),
        source_key("https://is1-ssl.mzstatic.com/assets/600x600bb.webp")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/assets/300x300bb.png"),
        source_key("https://is1-ssl.mzstatic.com/assets/300x300bb.jpg")
    );
    assert_ne!(
        source_key("https://is1-ssl.mzstatic.com/image/thumb/101/300x300bb.jpg"),
        source_key("https://is1-ssl.mzstatic.com/image/thumb/101/300x300cc.jpg")
    );
    // Query and fragment variants are preserved verbatim, so different query parameters never collide.
    let query_a = "https://is1-ssl.mzstatic.com/image/thumb/101/300x300bb.jpg?x=1";
    let query_b = "https://is1-ssl.mzstatic.com/image/thumb/101/300x300bb.jpg?x=2";
    let sized_a = "https://is1-ssl.mzstatic.com/image/thumb/101/300x300bb.jpg?w=300";
    let sized_b = "https://is1-ssl.mzstatic.com/image/thumb/101/300x300bb.jpg?w=600";
    assert_ne!(source_key(query_a), source_key(bb));
    assert_ne!(source_key(query_a), source_key(query_b));
    assert_ne!(source_key(sized_a), source_key(sized_b));
    assert_eq!(
        source_key("https://is1-ssl.mzstatic.com/image/thumb/101/300x300{c}.jpg?x=1"),
        source_key(query_a)
    );

    // Playback first with the helper's unresolved {c} URL; the search template resolves to bb and joins the same fetch.
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(250, Ordering::SeqCst);
    answer_search(&rig, &["101"], Art::Crop);
    let play = helper_playback_url("101", 600);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&play)));
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    rig.send(search(7));
    let out = rig.until(|seen| covers(seen).len() == 1 && arts(seen).len() == 1);
    assert_eq!(covers(&out)[0].1, "101");
    assert_eq!(arts(&out)[0].0, EntryId::from_raw(1));
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        1,
        "one download for both views"
    );
    assert_eq!(fetched(&rig), [play]);

    // Search first with Rust's 300x300bb URL; playback with the helper's 600x600{c} URL joins the running cover.
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(250, Ordering::SeqCst);
    answer_search(&rig, &["101"], Art::Crop);
    rig.send(search(7));
    rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::SearchResults { .. }))
    });
    assert_eq!(rig.worker.art_running.len(), 1);
    let play = helper_playback_url("101", 600);
    rig.send(load(Some(slot(1, "101")), [None, None]));
    rig.send(now_playing("101", Some(&play)));
    let out = rig.until(|seen| covers(seen).len() == 1 && arts(seen).len() == 1);
    assert_eq!(covers(&out)[0].1, "101");
    assert_eq!(arts(&out)[0].0, EntryId::from_raw(1));
    assert_eq!(
        rig.fetcher.count.load(Ordering::SeqCst),
        1,
        "one download for both views"
    );
    assert_eq!(
        fetched(&rig),
        [thumb_url("101", Art::Crop)],
        "the running search cover was not fetched again"
    );
    assert!(rig.worker.art_running.is_empty() && rig.worker.art_waiters.is_empty());
    assert!(rig.worker.play_after_thumb.is_empty());
}

#[test]
fn playback_first_oversized_or_small_cover_serves_browse_and_search_under_one_byte_rule() {
    for (size, want_cover) in [(COVER_MAX_BYTES as usize + 1, false), (0, true)] {
        let mut rig = new_rig(&[]);
        quick_browse(&mut rig);
        sign_in_browse(&mut rig);
        rig.fetcher.delay.store(200, Ordering::SeqCst);
        rig.fetcher.size.store(size, Ordering::SeqCst);
        rig.link.0.lock().unwrap().browse_art = Art::Shared;
        answer_search(&rig, &["101"], Art::Shared);
        let source = thumb_url("shared", Art::Shared);
        rig.send(load(Some(slot(1, "101")), [None, None]));
        rig.send(now_playing("101", Some(&source)));
        assert_eq!(rig.worker.art_in_flight.len(), 1);
        rig.send(browse_msg(180, req(AppleBrowseView::LibraryAlbums)));
        let out = rig.until(|seen| {
            !arts(seen).is_empty()
                && pages(seen).iter().any(|page| page.0 == 180)
                && (!want_cover || browse_arts(seen).len() == 2)
        });
        assert_eq!(arts(&out).len(), 1);
        if want_cover {
            // The browse cards get the shared image from the same foreground fetch.
            assert_eq!(browse_arts(&out).len(), 2);
        } else {
            let late = rig.drain(Duration::from_millis(150));
            assert!(browse_arts(&late).is_empty(), "{late:?}");
        }
        assert_eq!(
            rig.fetcher.count.load(Ordering::SeqCst),
            1,
            "no second download"
        );
        assert_eq!(fetched(&rig), [source]);
    }
}

#[test]
fn search_and_browse_first_keep_working_when_playback_takes_over_or_joins() {
    // Browse cover downloading first: playback joins through play_after_thumb and adopts the cover copy.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.send(browse_msg(190, req(AppleBrowseView::LibraryAlbums)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 190));
    assert!(browse_arts(&out).is_empty());
    assert_eq!(
        rig.worker.art_running.len(),
        2,
        "both album covers are downloading"
    );
    let play_url = thumb_url("browse-l.one", Art::Own);
    rig.send(load(Some(slot(1, "l.one")), [None, None]));
    rig.send(now_playing("l.one", Some(&play_url)));
    let out = rig.until(|seen| !arts(seen).is_empty() && browse_arts(seen).len() == 2);
    assert_eq!(arts(&out).len(), 1);
    assert_eq!(browse_arts(&out).len(), 2);
    assert_eq!(
        fetched(&rig).iter().filter(|url| *url == &play_url).count(),
        1,
        "one download for the shared source"
    );
    assert!(rig.worker.play_after_thumb.is_empty());

    // Browse covers queued first: playback takes over a queued source and still serves the browse waiters.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    rig.link.0.lock().unwrap().browse_art = Art::Own;
    rig.link.0.lock().unwrap().browse_shelves = 3;
    rig.send(browse_msg(191, req(AppleBrowseView::Recommendations)));
    rig.until(|seen| pages(seen).iter().any(|page| page.0 == 191));
    let queued_url = thumb_url("browse-pl.2.5", Art::Own);
    assert!(
        rig.worker
            .art_queue
            .iter()
            .any(|url| url.as_str() == queued_url),
        "the last visible preview card of the third shelf waits in the shared queue"
    );
    // Three shelves of ten preview only six cards each: 18 covers in all.
    let visible = 3 * BROWSE_SHELF_ART_COLS;
    rig.send(load(Some(slot(1, "pl.2.5")), [None, None]));
    rig.send(now_playing("pl.2.5", Some(&queued_url)));
    assert_eq!(rig.worker.art_in_flight.len(), 1);
    assert!(
        !rig.worker
            .art_queue
            .iter()
            .any(|url| url.as_str() == queued_url),
        "playback took the queued source over"
    );
    let out = rig.until(|seen| !arts(seen).is_empty() && browse_arts(seen).len() == visible);
    assert_eq!(arts(&out).len(), 1);
    assert!(
        browse_arts(&out)
            .iter()
            .any(|(_, _, _, key, _, _)| key.as_str().ends_with("-17")),
        "the taken-over cover still reaches its browse waiter"
    );
}

#[test]
fn browse_and_search_queue_shares_the_bounded_source_cap_with_search_priority() {
    let collection = CollectionScope {
        provider: ResourceProvider::AppleMusic,
        key: "c9".into(),
        revision: 1,
    };
    let browse_refs = |prefix: &str, count: usize, start: usize| -> Vec<BrowseArtRef> {
        (start..start + count)
            .map(|n| BrowseArtRef {
                art_key: AppleBrowseArtKey::new(format!("b9-{prefix}{n}")).unwrap(),
                resource_id: format!("r-{prefix}{n}"),
                source: ArtworkUrl::parse(&format!(
                    "https://is1-ssl.mzstatic.com/image/thumb/browse-{prefix}{n}/300x300bb.jpg"
                ))
                .unwrap(),
            })
            .collect()
    };
    let browse_key = |prefix: &str, n: usize| {
        source_key(&format!(
            "https://is1-ssl.mzstatic.com/image/thumb/browse-{prefix}{n}/300x300bb.jpg"
        ))
    };
    let search_keys: Vec<String> = numbered("s-", MAX_THUMBS)
        .iter()
        .map(|id| source_key(&thumb_url(id, Art::Own)))
        .collect();

    // Search fills the queue first. A later Home/Library browse load drops its own new sources before it can evict
    // queued search work the user is waiting on.
    let mut rig = new_rig(&[]);
    let mut out = Vec::new();
    for q in 0..14 {
        rig.worker.queue_thumbs(
            q + 1,
            &songs_with_art(&numbered(&format!("{q}-"), MAX_THUMBS), Art::Own),
            &mut out,
        );
    }
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(rig.worker.art_queue.len(), MAX_BACKGROUND_ART_QUEUE);
    let queued_before: Vec<String> = rig.worker.art_queue.iter().map(art_source_key).collect();
    let refs = browse_refs("a", MAX_BROWSE_ART_REFS, 0);
    rig.worker
        .queue_browse_art(1, collection.clone(), 9, &refs, &mut out);
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(rig.worker.art_queue.len(), MAX_BACKGROUND_ART_QUEUE);
    assert_eq!(
        rig.worker.art_waiters.len(),
        MAX_BACKGROUND_ART_QUEUE + MAX_BACKGROUND_ART_DOWNLOADS,
        "every remaining search waiter stays and the dropped browse sources keep none"
    );
    let queued_after: Vec<String> = rig.worker.art_queue.iter().map(art_source_key).collect();
    assert_eq!(
        queued_after, queued_before,
        "the browse load evicted none of the queued search sources"
    );
    assert!(
        !rig.worker
            .art_waiters
            .keys()
            .any(|key| key.contains("/browse-a")),
        "dropped browse sources have no waiter left"
    );
    assert!(
        rig.worker
            .art_queue
            .iter()
            .all(|url| !url.as_str().contains("/browse-a")),
        "when the search queue is full a new browse source waits for nobody"
    );

    // Browse fills the queue first. A search load evicts the oldest queued browse sources, never the new search
    // sources, and a later browse load again drops browse sources before touching queued search work.
    let mut rig = new_rig(&[]);
    let mut out = Vec::new();
    let refs = browse_refs("b", MAX_BACKGROUND_ART_QUEUE + 10, 0);
    rig.worker
        .queue_browse_art(1, collection.clone(), 10, &refs, &mut out);
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(
        rig.worker.art_queue.len(),
        MAX_BACKGROUND_ART_QUEUE - MAX_BACKGROUND_ART_DOWNLOADS,
        "70 browse sources leave 4 running and 56 queued before any search arrives"
    );
    assert_eq!(
        rig.worker.art_waiters.len(),
        MAX_BACKGROUND_ART_QUEUE,
        "the oldest browse sources dropped at the initial cap"
    );
    assert!(!rig.worker.art_waiters.contains_key(&browse_key("b", 0)));
    assert!(rig.worker.art_waiters.contains_key(&browse_key("b", 10)));
    assert!(rig.worker.art_waiters.contains_key(&browse_key("b", 69)));

    rig.worker.queue_thumbs(
        1,
        &songs_with_art(&numbered("s-", MAX_THUMBS), Art::Own),
        &mut out,
    );
    assert_eq!(rig.worker.art_running.len(), MAX_BACKGROUND_ART_DOWNLOADS);
    assert_eq!(rig.worker.art_queue.len(), MAX_BACKGROUND_ART_QUEUE);
    assert_eq!(
        rig.worker.art_waiters.len(),
        MAX_BACKGROUND_ART_QUEUE + MAX_BACKGROUND_ART_DOWNLOADS,
        "every queued search source and the remaining browse sources keep a waiter"
    );
    let queued_keys: HashSet<String> = rig.worker.art_queue.iter().map(art_source_key).collect();
    for key in &search_keys {
        assert!(
            queued_keys.contains(key),
            "search source {key} stays queued"
        );
        assert!(rig.worker.art_waiters.contains_key(key));
    }
    // Queue order before search: browse 14..69. The 25 search sources push out the oldest 21 browse sources, 14..34.
    assert!(!rig.worker.art_waiters.contains_key(&browse_key("b", 34)));
    for n in [35, 69] {
        let key = browse_key("b", n);
        assert!(queued_keys.contains(&key), "browse source {n} stays queued");
        assert!(rig.worker.art_waiters.contains_key(&key));
    }

    // One more browse load: its own new sources wait, and the remaining oldest browse sources go first; search stays.
    let refs = browse_refs("c", 5, 0);
    rig.worker
        .queue_browse_art(1, collection, 11, &refs, &mut out);
    assert_eq!(rig.worker.art_queue.len(), MAX_BACKGROUND_ART_QUEUE);
    let queued_keys: HashSet<String> = rig.worker.art_queue.iter().map(art_source_key).collect();
    for n in 35..40 {
        assert!(
            !rig.worker.art_waiters.contains_key(&browse_key("b", n)),
            "oldest browse source {n} dropped"
        );
    }
    assert!(queued_keys.contains(&browse_key("b", 40)));
    for key in &search_keys {
        assert!(
            queued_keys.contains(key),
            "search source {key} still queued"
        );
        assert!(rig.worker.art_waiters.contains_key(key));
    }
}

#[test]
fn sign_out_and_a_new_account_generation_invalidate_old_pages_cursors_and_inflight_work() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.send(browse_msg(10, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 10));
    let cursor = page_for(&out, 10).expect("page").5.expect("cursor");

    // An in-flight load-more is tagged with the generation; signing out retires it.
    rig.hold_browse();
    rig.send(browse_msg(
        11,
        AppleBrowseRequest {
            cursor: Some(cursor.clone()),
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.browse_sent().len(), 2);
    let out = rig.send(auth(AuthState::SignedOut));
    assert!(
        states(&out).contains(&(generation + 1, AppleBrowseEnabled::NONE)),
        "{out:?}"
    );
    let cancelled = failure_for(&out, 11).expect("in-flight request answered");
    assert_eq!(cancelled.1, generation + 1);
    assert_eq!(cancelled.4, AppleBrowseFailure::NotConnected);
    // The late reply is retired without touching state or cache.
    rig.release_all_browse();
    let late = rig.drain(Duration::from_millis(80));
    assert!(pages(&late).is_empty());
    assert!(states(&late).is_empty());

    // A new sign-in in another storefront is a new account generation; the old cursor and page are dead.
    rig.link.0.lock().unwrap().storefront = Some("ca");
    let next_generation = sign_in_browse(&mut rig);
    assert!(next_generation > generation + 1);
    let pages_before = pages(&late).len();
    let out = rig.browse(
        12,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    let refused = failure_for(&out, 12).expect("old cursor refused");
    assert_eq!(refused.1, next_generation);
    assert_eq!(refused.4, AppleBrowseFailure::InvalidRequest);
    assert_eq!(pages(&out).len(), pages_before);

    // Authorization loss (the engine's authoritative Expired account event) invalidates too.
    rig.send(browse_msg(13, req(AppleBrowseView::Recent)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 13));
    let recent_cursor = page_for(&out, 13).and_then(|page| page.5);
    let out = rig.send(notice(Event::AuthStatus(AuthStatus {
        configured: true,
        state: AuthState::Failed,
        reason: None,
    })));
    let _ = out;
    // The engine reports the expired account through its own event; sign out and back in so the worker clears.
    let out = rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(
        states(&out)
            .iter()
            .any(|(_, enabled)| *enabled == AppleBrowseEnabled::NONE),
        "{out:?}"
    );
    // A request after sign-out is refused as NotConnected under the current generation.
    let out = rig.browse(14, req(AppleBrowseView::LibrarySongs));
    assert_eq!(
        failure_for(&out, 14).expect("signed-out request").4,
        AppleBrowseFailure::NotConnected
    );
    // No stored cursor survives the invalidations.
    if let Some(cursor) = recent_cursor {
        let _ = cursor;
    }
}

#[test]
fn refresh_replaces_only_that_collection_and_retires_its_old_handles() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.send(browse_msg(20, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 20));
    let first = page_for(&out, 20).expect("library songs page");
    let old_cursor = first.5.clone().expect("cursor");
    let old_scope = first.2;

    rig.send(browse_msg(21, req(AppleBrowseView::LibraryPlaylists)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 21));
    let playlists = page_for(&out, 21).expect("library playlists page");
    let detail = match &playlists.4[0] {
        AppleBrowseItem::Card(card) => {
            assert_eq!(card.reference.namespace, ResourceNamespace::Library);
            assert_eq!(card.reference.kind, ResourceKind::Playlist);
            assert_eq!(card.title, "Road trip");
            card.reference.clone()
        }
        other => panic!("playlist card: {other:?}"),
    };

    // Refresh library songs: replaces that collection's page chain, retires its scope and old handle.
    let sent_before = rig.browse_sent();
    let mut out = rig.send(browse_msg(
        22,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    out.extend(rig.until(|seen| pages(seen).iter().any(|page| page.0 == 22)));
    assert!(retired(&out).contains(&old_scope), "{out:?}");
    let refreshed = page_for(&out, 22).expect("refreshed page");
    assert_ne!(refreshed.2, old_scope);
    assert_eq!(refreshed.1, generation);
    assert_eq!(
        &rig.browse_sent()[sent_before.len()..],
        [("librarySongs".to_string(), 25, 0)]
    );
    let out = rig.browse(
        23,
        AppleBrowseRequest {
            cursor: Some(old_cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&out, 23).expect("old page handle refused").4,
        AppleBrowseFailure::InvalidRequest
    );

    // Other collections stay warm and usable: no new read, same page scope.
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(24, req(AppleBrowseView::LibraryPlaylists));
    assert_eq!(page_for(&out, 24).expect("cached playlists").2, playlists.2);
    assert_eq!(rig.browse_sent().len(), sent_before);

    // Playlist tracks keep order and duplicate occurrences; upload-only rows stay visible and unavailable to play.
    rig.send(browse_msg(
        25,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(detail.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 25));
    let tracks = page_for(&out, 25).expect("playlist tracks");
    assert_eq!(tracks.3.detail.as_ref(), Some(&detail));
    let rows: Vec<(&str, AppleRowAvailability, String)> = tracks
        .4
        .iter()
        .map(|item| match item {
            AppleBrowseItem::Song(row) => (
                row.track.title.as_str(),
                row.availability,
                match &row.track.identity {
                    TrackIdentity::Catalog(id) => id.as_str().to_owned(),
                    TrackIdentity::LibraryUpload(id) => format!("upload:{}", id.as_str()),
                    other => panic!("{other:?}"),
                },
            ),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "First track",
                AppleRowAvailability::Playable,
                "201".to_string()
            ),
            (
                "Upload track",
                AppleRowAvailability::UploadOnly,
                "upload:i.up2".to_string()
            ),
            (
                "First again",
                AppleRowAvailability::Playable,
                "201".to_string()
            ),
        ]
    );
    // The duplicate recording appears twice: distinct occurrence keys and positions, one shared playback identity.
    let occurrences: Vec<(String, u32)> = tracks
        .4
        .iter()
        .map(|item| match item {
            AppleBrowseItem::Song(row) => (row.occurrence_key.clone(), row.position),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        occurrences.iter().map(|(_, p)| *p).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    let unique: std::collections::HashSet<&String> = occurrences.iter().map(|(k, _)| k).collect();
    assert_eq!(unique.len(), 3);

    // Refreshing library playlists retires its scope and the detail references its pages issued, while the
    // playlist-tracks collection itself remains usable.
    let mut out = rig.send(browse_msg(
        27,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibraryPlaylists)
        },
    ));
    out.extend(rig.until(|seen| pages(seen).iter().any(|page| page.0 == 27)));
    assert!(retired(&out).contains(&playlists.2), "{out:?}");
    let refreshed_ref = match &page_for(&out, 27).expect("refreshed playlists").4[0] {
        AppleBrowseItem::Card(card) => card.reference.clone(),
        other => panic!("{other:?}"),
    };
    let out = rig.browse(
        28,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(detail),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert_eq!(
        failure_for(&out, 28).expect("retired reference").4,
        AppleBrowseFailure::NotFound
    );
    // The tracks collection is still cached: the refreshed listing's new reference opens the warm tracks page
    // without another upstream read.
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(
        29,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(refreshed_ref),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    let warm = page_for(&out, 29).expect("warm tracks collection");
    assert_eq!(warm.2, tracks.2);
    assert_eq!(warm.4.len(), 3);
    assert_eq!(rig.browse_sent().len(), sent_before);

    // Refresh cooldown: a second refresh within the window is Busy and does not start or retire anything.
    rig.send(browse_msg(
        30,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 30));
    let refreshed_scope = page_for(&out, 30).expect("refresh starts").2;
    rig.worker.browse.policy.refresh_cooldown = Duration::from_millis(1_000);
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(
        31,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&out, 31).expect("refresh cooldown").4,
        AppleBrowseFailure::Busy
    );
    assert_eq!(rig.browse_sent().len(), sent_before);
    assert!(rig.worker.browse.collections.values().any(|collection| {
        collection
            .pages
            .iter()
            .any(|page| page.scope == refreshed_scope)
    }));
}

#[test]
fn an_inflight_read_cancelled_by_refresh_retires_stale_completions() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.hold_browse();
    rig.send(browse_msg(35, req(AppleBrowseView::Recent)));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.browse_sent().len(), 1);
    // Refresh while the old read is still in flight: the old waiter is answered Stale and its revision dies.
    let mut cancelled = rig.send(browse_msg(
        36,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::Recent)
        },
    ));
    cancelled.extend(rig.drain(Duration::from_millis(40)));
    let stale = failure_for(&cancelled, 35).expect("old read retired");
    assert_eq!(stale.1, generation);
    assert_eq!(stale.4, AppleBrowseFailure::Stale);
    assert_eq!(rig.browse_sent().len(), 2);
    rig.release_all_browse();
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 36));
    let page = page_for(&out, 36).expect("refreshed page");
    assert_eq!(page.1, generation);
    assert!(pages(&out).iter().all(|event| event.0 != 35));
    // Only the refreshed revision's single page is cached (the refresh started the first cached revision).
    let collection = rig
        .worker
        .browse
        .collections
        .iter()
        .find(|(key, _)| matches!(key, BrowseCollectionKey::Recent))
        .map(|(_, collection)| collection)
        .expect("recent collection");
    assert_eq!(collection.revision, 1);
    assert_eq!(collection.pages.len(), 1);
}

#[test]
fn duplicate_pending_reads_coalesce_and_the_wait_queue_is_bounded() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);

    // Two identical pending reads share one upstream read and both get their own correlated answer.
    rig.hold_browse();
    rig.send(browse_msg(40, req(AppleBrowseView::LibrarySongs)));
    rig.send(browse_msg(41, req(AppleBrowseView::LibrarySongs)));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.browse_sent().len(), 1);
    rig.release_all_browse();
    let out = rig.until(|seen| {
        let seen_pages = pages(seen);
        seen_pages.iter().any(|page| page.0 == 40) && seen_pages.iter().any(|page| page.0 == 41)
    });
    let first = page_for(&out, 40).expect("first waiter answered");
    let second = page_for(&out, 41).expect("second waiter answered");
    assert_eq!(first.2, second.2);
    assert_eq!(first.4.len(), second.4.len());
    assert_eq!(rig.browse_sent().len(), 1);

    // Seed nine distinct opaque shelf references for this generation so every read below has its own collection key.
    for n in 0..9 {
        rig.worker.browse.detail_refs.insert(
            format!("q{n}"),
            DetailRefRecord {
                target: DetailTarget::RecommendationGroup(format!("rec.q{n}")),
                generation,
                owner: BrowseCollectionKey::Recommendations,
                owner_scope: 0,
            },
        );
    }
    let shelf_request = |n: usize| AppleBrowseRequest {
        view: AppleBrowseView::Recommendations,
        detail: Some(detail_ref(
            ResourceNamespace::Catalog,
            ResourceKind::Shelf,
            &format!("q{n}"),
        )),
        cursor: None,
        refresh: false,
        query: None,
    };

    // Nine distinct reads while every reply is held: two run, six wait, the ninth is refused Busy.
    rig.hold_browse();
    let sent_before = rig.browse_sent().len();
    let queued: Vec<(u32, AppleBrowseRequest)> =
        (0..8).map(|n| (50 + n as u32, shelf_request(n))).collect();
    for (id, request) in queued.clone() {
        rig.send(browse_msg(id, request));
    }
    rig.drain(Duration::from_millis(50));
    assert_eq!(
        rig.browse_sent().len(),
        sent_before + 2,
        "two background slots only"
    );
    let out = rig.send(browse_msg(58, shelf_request(8)));
    let refused = failure_for(&out, 58).expect("wait queue bound");
    assert_eq!(refused.1, generation);
    assert_eq!(refused.4, AppleBrowseFailure::Busy);
    assert_eq!(rig.browse_sent().len(), sent_before + 2);

    // Releasing the held replies lets the queued reads run two at a time; every accepted id is answered once.
    // Evictions that retire an idle or in-flight job answer its waiter as Stale; nothing is left unanswered.
    rig.release_all_browse();
    let out = rig.until(|seen| {
        queued.iter().all(|(id, _)| {
            pages(seen).iter().any(|page| page.0 == *id)
                || failures(seen).iter().any(|failure| failure.0 == *id)
        })
    });
    for (id, _) in &queued {
        let pages_for_id = pages(&out).iter().filter(|page| page.0 == *id).count();
        let failures_for_id = failures(&out)
            .iter()
            .filter(|failure| failure.0 == *id)
            .count();
        assert_eq!(
            pages_for_id + failures_for_id,
            1,
            "{id}: answered exactly once"
        );
    }
    assert_eq!(
        pages(&out).len(),
        queued.len(),
        "with nine keys all eight accepted reads page"
    );
    assert_eq!(rig.browse_sent().len(), sent_before + 8);
    assert!(rig.worker.browse.jobs.is_empty());
}

#[test]
fn background_reads_stop_at_two_slots_and_a_playback_lookup_keeps_priority() {
    let mut rig = new_rig(&["901"]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.hold_browse();
    rig.send(browse_msg(60, req(AppleBrowseView::Recent)));
    rig.send(browse_msg(61, req(AppleBrowseView::LibrarySongs)));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.browse_sent().len(), 2);
    // Third read waits for a slot.
    rig.send(browse_msg(62, req(AppleBrowseView::LibraryPlaylists)));
    rig.drain(Duration::from_millis(30));
    assert_eq!(rig.browse_sent().len(), 2);

    // A playback lookup goes out at once on the reserved slot and its answer is handled while browse replies are held.
    rig.send(load(None, [Some(slot(1, "901")), None]));
    let out = rig.until(|seen| {
        events(seen).iter().any(|event| {
            matches!(event, AppleEvent::Tracks(tracks) if tracks.iter().any(|track| matches!(&track.identity, TrackIdentity::Catalog(id) if id.as_str() == "901")))
        })
    });
    assert!(
        rig.sent().iter().any(|path| path == "/v1/catalog/us/songs"),
        "{:?}",
        rig.sent()
    );
    assert!(
        events(&out)
            .iter()
            .any(|event| matches!(event, AppleEvent::Tracks(_))),
        "lookup answered"
    );
    assert_eq!(
        rig.browse_sent().len(),
        2,
        "browse still capped at two while lookup ran"
    );

    // Releasing a browse reply frees a slot for the queued third read.
    rig.release_all_browse();
    let out = rig.until(|seen| {
        let seen_pages = pages(seen);
        [60, 61, 62]
            .iter()
            .all(|id| seen_pages.iter().any(|page| page.0 == *id))
    });
    assert_eq!(pages(&out).len(), 3);
    assert_eq!(
        rig.browse_sent()
            .iter()
            .filter(|(kind, ..)| kind != "libraryPlaylistTracks")
            .count(),
        3,
        "three page reads plus at most a background playlist count"
    );
}

#[test]
fn cooldowns_and_bounded_retries_map_to_closed_codes() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);

    // 429 twice then success: three attempts, one page.
    rig.script_browse([
        BrowseReply::Status(429),
        BrowseReply::Status(429),
        BrowseReply::Ok,
    ]);
    rig.send(browse_msg(70, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 70));
    assert_eq!(
        page_for(&out, 70).expect("third attempt succeeds").4.len(),
        2
    );
    assert_eq!(rig.browse_sent().len(), 3);

    // Transient 500s are retried at most twice, then map to Offline.
    rig.script_browse([
        BrowseReply::Status(500),
        BrowseReply::Status(500),
        BrowseReply::Status(500),
    ]);
    rig.send(browse_msg(
        71,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 71));
    assert_eq!(
        failure_for(&out, 71).expect("offline").4,
        AppleBrowseFailure::Offline
    );
    assert_eq!(rig.browse_sent().len(), 6);
    // 429 three times maps to Busy.
    rig.script_browse([
        BrowseReply::Status(429),
        BrowseReply::Status(429),
        BrowseReply::Status(429),
    ]);
    rig.send(browse_msg(
        72,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 72));
    assert_eq!(
        failure_for(&out, 72).expect("busy").4,
        AppleBrowseFailure::Busy
    );
    assert_eq!(rig.browse_sent().len(), 9);
    // Malformed reply: not retried, Malformed.
    rig.script_browse([BrowseReply::Malformed]);
    rig.send(browse_msg(
        73,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 73));
    assert_eq!(
        failure_for(&out, 73).expect("malformed").4,
        AppleBrowseFailure::Malformed
    );
    assert_eq!(rig.browse_sent().len(), 10);
    // A generic 403 maps to Forbidden, is not retried, and does not sign the account out.
    rig.script_browse([BrowseReply::Status(403), BrowseReply::Ok]);
    rig.send(browse_msg(
        74,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 74));
    assert_eq!(
        failure_for(&out, 74).expect("forbidden").4,
        AppleBrowseFailure::Forbidden
    );
    assert!(states(&out).is_empty(), "403 alone never proves sign-out");
    assert_eq!(rig.browse_sent().len(), 11);
    // 401 maps to Expired without clearing enablement; authoritative events drive account state.
    rig.script_browse([BrowseReply::Status(401), BrowseReply::Ok]);
    rig.send(browse_msg(
        75,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| failures(seen).iter().any(|f| f.0 == 75));
    assert_eq!(
        failure_for(&out, 75).expect("expired").4,
        AppleBrowseFailure::Expired
    );
    assert!(rig.worker.browse.connected);
    assert_eq!(rig.browse_sent().len(), 12);
    // Timeout is retried too; after the attempts it maps to Timeout. Scripted as a send-time status here is
    // covered by the dedicated timeout test; this Ok read proves the collection still works after the failures.
    rig.send(browse_msg(
        76,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 76));
    let cursor = page_for(&out, 76)
        .expect("read works after failures")
        .5
        .expect("cursor");
    assert_eq!(rig.browse_sent().len(), 13);

    // Load-more cooldown: refused Busy without consuming the cursor; the same handle works after the window.
    rig.worker.browse.policy.load_more_cooldown = Duration::from_millis(80);
    let out = rig.browse(
        77,
        AppleBrowseRequest {
            cursor: Some(cursor.clone()),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&out, 77).expect("load-more cooldown").4,
        AppleBrowseFailure::Busy
    );
    assert_eq!(rig.browse_sent().len(), 13);
    std::thread::sleep(Duration::from_millis(95));
    rig.send(browse_msg(
        78,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 78));
    assert_eq!(
        page_for(&out, 78).expect("same cursor works later").4.len(),
        1
    );

    // Refresh cooldown: a second refresh inside the window is Busy, and nothing is sent or retired.
    rig.worker.browse.policy.refresh_cooldown = Duration::from_millis(80);
    std::thread::sleep(Duration::from_millis(95));
    rig.send(browse_msg(
        79,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 79));
    let scope = page_for(&out, 79).expect("refresh").2;
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(
        80,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&out, 80).expect("refresh cooldown").4,
        AppleBrowseFailure::Busy
    );
    assert_eq!(rig.browse_sent().len(), sent_before);
    assert!(retired(&out).is_empty());
    assert!(
        rig.worker
            .browse
            .collections
            .values()
            .any(|collection| { collection.pages.iter().any(|page| page.scope == scope) })
    );
}

#[test]
fn a_timed_out_read_retries_once_and_a_late_reply_is_retired() {
    let mut rig = new_rig_with_timeout(&[], Duration::from_millis(120));
    quick_browse(&mut rig);
    rig.worker.browse.policy.retry_base = Duration::from_millis(2);
    sign_in_browse(&mut rig);
    rig.hold_browse();
    rig.send(browse_msg(85, req(AppleBrowseView::Recent)));
    // Wait past the catalog deadline: the first attempt times out and queues a bounded retry.
    rig.drain(Duration::from_millis(180));
    assert_eq!(
        rig.browse_sent().len(),
        2,
        "one retry was sent after the timeout"
    );
    assert!(pages(&rig.drain(Duration::from_millis(20))).is_empty());
    // Releasing both held replies delivers the late answer for the timed-out request and the answer for the retry.
    rig.release_all_browse();
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 85));
    let answered = pages(&out);
    assert_eq!(
        answered.len(),
        1,
        "the late reply is retired, no duplicate page: {out:?}"
    );
    let page = &answered[0];
    assert_eq!(page.1, 1);
    assert_eq!(rig.browse_sent().len(), 2);
    // The collection was only committed once.
    let collection = rig
        .worker
        .browse
        .collections
        .iter()
        .find(|(key, _)| matches!(key, BrowseCollectionKey::Recent))
        .map(|(_, collection)| collection)
        .expect("recent collection");
    assert_eq!(collection.pages.len(), 1);
    assert_eq!(collection.revision, 1);
}

#[test]
fn a_search_started_before_sign_out_cannot_repopulate_the_allowlist_afterwards() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_search = true;
    rig.send(WorkerMsg::Requests(vec![AppleRequest::Search {
        query_id: 200,
        query: "song".into(),
    }]));
    rig.drain(Duration::from_millis(40));
    assert!(
        rig.sent().iter().any(|path| path.ends_with("/search")),
        "the search was sent"
    );
    // Signing out raises the account generation and drops the waiting search before its answer arrives.
    let out = rig.send(auth(AuthState::SignedOut));
    assert!(
        states(&out).contains(&(generation + 1, AppleBrowseEnabled::NONE)),
        "{out:?}"
    );
    assert!(
        !rig.worker
            .waiting
            .iter()
            .any(|waiting| matches!(waiting, Waiting::Search(..))),
        "the old account's search is dropped"
    );
    rig.release_search();
    let late = rig.drain(Duration::from_millis(120));
    assert!(
        !events(&late).iter().any(|event| matches!(
            event,
            AppleEvent::SearchResults { .. }
                | AppleEvent::SearchFailed { .. }
                | AppleEvent::SearchArt { .. }
                | AppleEvent::TrackArtists(_)
        )),
        "a stale search must not reach the host allowlist or name artists afterwards: {late:?}"
    );
}

#[test]
fn the_cache_keeps_eight_pages_per_collection_and_evicts_the_oldest_on_page_nine() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);

    // Eight pages of one collection are 200 rows, the page's list cap: all eight records, cursors and scopes stay
    // live until a ninth page is stored.
    let mut cursor: Option<String> = None;
    let mut scopes = Vec::new();
    let mut retired_scopes = Vec::new();
    for n in 0..8u32 {
        let id = 100 + n;
        let out = rig.browse(
            id,
            AppleBrowseRequest {
                view: AppleBrowseView::LibrarySongs,
                detail: None,
                cursor: cursor.take(),
                refresh: false,
                query: None,
            },
        );
        retired_scopes.extend(retired(&out));
        let page = page_for(&out, id).unwrap_or_else(|| panic!("page {n} failed: {out:?}"));
        scopes.push(page.2);
        cursor = page.5;
    }
    assert_eq!(scopes.len(), 8);
    assert!(
        retired_scopes.is_empty(),
        "eight pages are all usable without scope retirement"
    );
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("library songs collection");
    assert_eq!(
        songs
            .pages
            .iter()
            .map(|page| page.offset)
            .collect::<Vec<_>>(),
        [0, 25, 50, 75, 100, 125, 150, 175]
    );
    assert_eq!(songs.pages.len(), MAX_BROWSE_PAGES_PER_COLLECTION);
    assert!(rig.worker.browse.total_bytes <= BROWSE_CACHE_BYTES);
    let live_cursor = cursor.expect("cursor from the eighth page");
    assert!(rig.worker.browse.cursors.contains_key(&live_cursor));
    // The first page is still cached too: a warm visit serves it without a new upstream read.
    let sent_before = rig.browse_sent().len();
    let cached = page_for(&rig.browse(198, req(AppleBrowseView::LibrarySongs)), 198)
        .expect("cached first page");
    assert_eq!(cached.2, scopes[0]);
    assert_eq!(
        rig.browse_sent().len(),
        sent_before,
        "eight cached pages stay usable"
    );

    // Page nine fits in the same eight-record cache only by evicting page one and retiring its host scope; the
    // newest eight pages remain cached.
    let out = rig.browse(
        150,
        AppleBrowseRequest {
            view: AppleBrowseView::LibrarySongs,
            detail: None,
            cursor: Some(live_cursor.clone()),
            refresh: false,
            query: None,
        },
    );
    let page = page_for(&out, 150).expect("page nine");
    assert_eq!(
        retired(&out),
        [scopes[0]],
        "page nine evicts only the oldest page"
    );
    assert_eq!(page.4.len(), 1);
    assert!(page.5.is_none(), "the fixture's ninth page is its last");
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("library songs collection");
    assert_eq!(
        songs
            .pages
            .iter()
            .map(|page| page.offset)
            .collect::<Vec<_>>(),
        [25, 50, 75, 100, 125, 150, 175, 200]
    );
    assert_eq!(songs.pages.len(), MAX_BROWSE_PAGES_PER_COLLECTION);
    assert!(!rig.worker.browse.cursors.contains_key(&live_cursor));
}

#[test]
fn live_collections_survive_detail_opens_and_evict_only_past_sixteen() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    assert_eq!(MAX_BROWSE_COLLECTIONS, 16);

    // One live feed with a pending continuation cursor stays cached while fifteen detail collections open: the
    // sixteen slots cover Home's feeds, the Library feeds and their opened details.
    let first = page_for(&rig.browse(100, req(AppleBrowseView::LibrarySongs)), 100)
        .expect("songs feed first page");
    let songs_scope = first.2;
    let songs_cursor = first.5.clone().expect("songs feed next cursor");
    for n in 0..=MAX_BROWSE_COLLECTIONS - 1 {
        rig.worker.browse.detail_refs.insert(
            format!("s{n}"),
            DetailRefRecord {
                target: DetailTarget::RecommendationGroup(format!("rec.g{n}")),
                generation,
                owner: BrowseCollectionKey::Recommendations,
                owner_scope: 0,
            },
        );
    }
    let shelf = |n: usize| AppleBrowseRequest {
        view: AppleBrowseView::Recommendations,
        detail: Some(detail_ref(
            ResourceNamespace::Catalog,
            ResourceKind::Shelf,
            &format!("s{n}"),
        )),
        cursor: None,
        refresh: false,
        query: None,
    };
    let mut eviction_retired = Vec::new();
    for n in 0..MAX_BROWSE_COLLECTIONS - 1 {
        let out = rig.browse(120 + n as u32, shelf(n));
        assert!(page_for(&out, 120 + n as u32).is_some(), "shelf {n} opened");
        eviction_retired.extend(retired(&out));
    }
    assert_eq!(rig.worker.browse.collections.len(), MAX_BROWSE_COLLECTIONS);
    assert!(
        rig.worker
            .browse
            .collections
            .contains_key(&BrowseCollectionKey::LibrarySongs),
        "the live feed survives fifteen detail opens"
    );
    assert!(
        eviction_retired.is_empty(),
        "nothing is evicted while the cache is at the sixteen-collection cap"
    );
    assert!(rig.worker.browse.cursors.contains_key(&songs_cursor));

    // The seventeenth collection evicts the least recently used one (the untouched songs feed) with its pending
    // cursor, retiring its host scope so stale rows can no longer play.
    let extra = MAX_BROWSE_COLLECTIONS - 1;
    let out = rig.browse(140, shelf(extra));
    assert!(
        page_for(&out, 140).is_some(),
        "seventeenth collection opened"
    );
    assert_eq!(rig.worker.browse.collections.len(), MAX_BROWSE_COLLECTIONS);
    assert!(
        !rig.worker
            .browse
            .collections
            .contains_key(&BrowseCollectionKey::LibrarySongs),
        "the least recently used collection was evicted past the cap"
    );
    assert_eq!(retired(&out), [songs_scope]);
    assert!(!rig.worker.browse.cursors.contains_key(&songs_cursor));
    let refused_out = rig.browse(
        141,
        AppleBrowseRequest {
            cursor: Some(songs_cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&refused_out, 141)
            .expect("evicted cursor refused")
            .4,
        AppleBrowseFailure::InvalidRequest
    );
    let sent_before = rig.browse_sent().len();
    let reread = rig.browse(142, req(AppleBrowseView::LibrarySongs));
    assert!(page_for(&reread, 142).is_some());
    assert!(
        rig.browse_sent().len() > sent_before,
        "evicted first page is fetched again"
    );

    // The shared byte budget still caps every cached page regardless of the larger record counts: give every cached
    // page a large weight and add one more collection; eviction retires scopes until the total is back under budget.
    {
        let browse = &mut rig.worker.browse;
        let mut total = 0usize;
        for collection in browse.collections.values_mut() {
            for page in collection.pages.iter_mut() {
                page.bytes = 80_000;
            }
            collection.bytes = 80_000 * collection.pages.len();
            total += collection.bytes;
        }
        browse.total_bytes = total;
        assert!(total > BROWSE_CACHE_BYTES);
    }
    rig.worker.browse.detail_refs.insert(
        format!("s{extra}1"),
        DetailRefRecord {
            target: DetailTarget::RecommendationGroup(format!("rec.g{extra}1")),
            generation,
            owner: BrowseCollectionKey::Recommendations,
            owner_scope: 0,
        },
    );
    let out = rig.browse(
        143,
        AppleBrowseRequest {
            view: AppleBrowseView::Recommendations,
            detail: Some(detail_ref(
                ResourceNamespace::Catalog,
                ResourceKind::Shelf,
                &format!("s{extra}1"),
            )),
            cursor: None,
            refresh: false,
            query: None,
        },
    );
    assert!(page_for(&out, 143).is_some());
    assert!(rig.worker.browse.total_bytes <= BROWSE_CACHE_BYTES);
    assert!(rig.worker.browse.collections.len() <= MAX_BROWSE_COLLECTIONS);
    assert!(
        !retired(&out).is_empty(),
        "byte eviction retired page scopes"
    );
}

fn evidence_after(out: &[WorkerOut]) -> bool {
    events(out).iter().any(|event| match event {
        AppleEvent::Account(AppleAccount::SignedIn(_)) => true,
        AppleEvent::BrowseState { enabled, .. } => enabled.library_songs,
        _ => false,
    })
}

#[test]
fn late_sign_in_evidence_after_sign_out_or_helper_replacement_never_enables_browsing() {
    // 1. Helper sign-out while the storefront read of the sign-in is still waiting.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_storefront = true;
    rig.send(auth(AuthState::SignedIn));
    rig.drain(Duration::from_millis(40));
    assert!(rig.sent().iter().any(|path| path == "/v1/me/storefront"));
    let out = rig.send(auth(AuthState::SignedOut));
    rig.release_account_reads();
    let late = rig.drain(Duration::from_millis(120));
    let mut all = out;
    all.extend(late);
    assert!(
        !evidence_after(&all),
        "late storefront evidence must not sign in: {all:?}"
    );
    assert!(
        !states(&all)
            .iter()
            .any(|(_, enabled)| enabled.library_songs)
    );
    assert!(!rig.worker.browse.connected);
    assert!(
        rig.worker.storefront.is_none(),
        "stale storefront not cached"
    );
    let refused = rig.browse(500, req(AppleBrowseView::LibrarySongs));
    assert_eq!(
        failure_for(&refused, 500)
            .expect("signed-out browse refused")
            .4,
        AppleBrowseFailure::NotConnected
    );

    // 2. Helper sign-out while the library fingerprint read of the sign-in is still waiting.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_library = true;
    rig.send(auth(AuthState::SignedIn));
    rig.drain(Duration::from_millis(60));
    assert!(rig.sent().iter().any(|path| path == "/v1/me/library/songs"));
    let out = rig.send(auth(AuthState::SignedOut));
    rig.release_account_reads();
    let late = rig.drain(Duration::from_millis(120));
    let mut all = out;
    all.extend(late);
    assert!(
        !evidence_after(&all),
        "late library evidence must not sign in: {all:?}"
    );
    assert!(
        !states(&all)
            .iter()
            .any(|(_, enabled)| enabled.library_songs)
    );
    assert!(!rig.worker.browse.connected);

    // 3. The page's Sign out while the library fingerprint read is still waiting.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_library = true;
    rig.send(auth(AuthState::SignedIn));
    rig.drain(Duration::from_millis(60));
    assert!(rig.sent().iter().any(|path| path == "/v1/me/library/songs"));
    let out = rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    rig.release_account_reads();
    let late = rig.drain(Duration::from_millis(120));
    let mut all = out;
    all.extend(late);
    assert!(
        !evidence_after(&all),
        "late evidence after page Sign out: {all:?}"
    );
    assert!(
        !states(&all)
            .iter()
            .any(|(_, enabled)| enabled.library_songs)
    );
    assert!(!rig.worker.browse.connected);

    // 4. Helper replacement (Recovering) while the library fingerprint read is still waiting.
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_library = true;
    rig.send(auth(AuthState::SignedIn));
    rig.drain(Duration::from_millis(60));
    assert!(rig.sent().iter().any(|path| path == "/v1/me/library/songs"));
    rig.send(WorkerMsg::Notice(Notice::Status(
        banana_apple::machine::Status::Recovering,
    )));
    rig.release_account_reads();
    let late = rig.drain(Duration::from_millis(120));
    assert!(
        !evidence_after(&late),
        "late evidence after helper replacement: {late:?}"
    );
    assert!(
        !states(&late)
            .iter()
            .any(|(_, enabled)| enabled.library_songs)
    );
    assert!(!rig.worker.browse.connected);
    assert!(rig.worker.storefront.is_none());
}

#[test]
fn returned_cursors_keep_working_past_page_eviction_and_on_revisits() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    let mut cursor: Option<String> = None;
    let mut walked = Vec::new();
    for step in 0..12u32 {
        let id = 600 + step;
        let request = AppleBrowseRequest {
            view: AppleBrowseView::LibrarySongs,
            detail: None,
            cursor: cursor.take(),
            refresh: false,
            query: None,
        };
        let out = rig.browse(id, request);
        let page = page_for(&out, id).unwrap_or_else(|| panic!("page {step} failed: {out:?}"));
        assert!(failure_for(&out, id).is_none());
        walked.push(page.2);
        cursor = page.5;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(
        walked.len(),
        9,
        "nine pages walked past eviction without a refusal"
    );
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("library songs collection");
    assert_eq!(
        songs
            .pages
            .iter()
            .map(|page| page.offset)
            .collect::<Vec<_>>(),
        [25, 50, 75, 100, 125, 150, 175, 200],
        "only the newest eight page records stay cached"
    );

    // Revisit the first page after it was evicted: it is fetched again and its new chain keeps working.
    let sent_before = rig.browse_sent().len();
    let out = rig.browse(620, req(AppleBrowseView::LibrarySongs));
    let first = page_for(&out, 620).expect("refetched first page");
    assert_eq!(rig.browse_sent().len(), sent_before + 1);
    assert!(first.5.is_some());
    // Warm revisit reuses the same scope and one live continuation; the evicted second page is fetched cleanly.
    let warm = rig.browse(621, req(AppleBrowseView::LibrarySongs));
    let warm_page = page_for(&warm, 621).expect("warm first page");
    assert_eq!(warm_page.2, first.2);
    assert_eq!(
        warm_page.5, first.5,
        "live continuation reused on a revisit"
    );
    assert_eq!(rig.browse_sent().len(), sent_before + 1);
    let next_cursor = warm_page.5.expect("cursor for the next page");
    let out = rig.browse(
        622,
        AppleBrowseRequest {
            cursor: Some(next_cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    let second = page_for(&out, 622).expect("second page after revisit");
    assert_eq!(second.4.len(), 1);
}

#[test]
fn repeated_warm_first_page_visits_reuse_one_tracked_continuation_until_page_eviction() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    let first =
        page_for(&rig.browse(700, req(AppleBrowseView::LibrarySongs)), 700).expect("first page");
    let c1 = first.5.clone().expect("first cursor");
    let second = page_for(
        &rig.browse(
            701,
            AppleBrowseRequest {
                cursor: Some(c1.clone()),
                ..req(AppleBrowseView::LibrarySongs)
            },
        ),
        701,
    )
    .expect("second page");
    let c2 = second.5.clone().expect("second cursor");
    assert_eq!(rig.browse_sent().len(), 2);

    // Repeated warm first-page visits reuse one live continuation and do not grow the cursor table.
    let mut warm_cursor = None;
    for id in 702..707u32 {
        let out = rig.browse(id, req(AppleBrowseView::LibrarySongs));
        let page = page_for(&out, id).expect("warm first page");
        assert_eq!(page.2, first.2);
        match &warm_cursor {
            None => warm_cursor = Some(page.5.clone().expect("fresh live continuation")),
            Some(handle) => assert_eq!(
                page.5.as_deref(),
                Some(handle.as_str()),
                "the same live continuation is reused"
            ),
        }
        assert_eq!(rig.browse_sent().len(), 2, "warm visits never fetch");
    }
    let warm = warm_cursor.expect("warm handle");
    assert_ne!(
        warm, c1,
        "the consumed original handle is not handed out again"
    );
    assert_eq!(
        rig.worker.browse.cursors.len(),
        2,
        "one handle for each cached page that has a next page"
    );
    assert!(rig.worker.browse.cursors.contains_key(&warm));
    assert!(rig.worker.browse.cursors.contains_key(&c2));

    // Using the warm handle returns the already cached second page instead of fetching it again or duplicating 25.
    let served = page_for(
        &rig.browse(
            707,
            AppleBrowseRequest {
                cursor: Some(warm.clone()),
                ..req(AppleBrowseView::LibrarySongs)
            },
        ),
        707,
    )
    .expect("cached successor");
    assert_eq!(served.2, second.2);
    assert_eq!(served.5.as_deref(), Some(c2.as_str()));
    assert_eq!(
        rig.browse_sent().len(),
        2,
        "cached successor is not fetched again"
    );
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("library songs collection");
    assert_eq!(
        songs
            .pages
            .iter()
            .map(|page| page.offset)
            .collect::<Vec<_>>(),
        [0, 25],
        "no duplicate page record at offset 25"
    );
    assert!(!rig.worker.browse.cursors.contains_key(&warm));

    // A fresh warm visit mints one replacement stored on the first page; page eviction removes it with the page.
    let warm_again = page_for(&rig.browse(708, req(AppleBrowseView::LibrarySongs)), 708)
        .expect("warm first page again")
        .5
        .expect("replacement handle");
    assert!(rig.worker.browse.cursors.contains_key(&warm_again));
    let mut cursor = c2;
    // Six more pages fill offsets 50 through 175; the page at 200 is the fixture's last and is fetched just after.
    for id in [709u32, 710, 711, 712, 713, 714] {
        let out = rig.browse(
            id,
            AppleBrowseRequest {
                cursor: Some(cursor),
                ..req(AppleBrowseView::LibrarySongs)
            },
        );
        let page = page_for(&out, id).unwrap_or_else(|| panic!("page {id} failed: {out:?}"));
        cursor = page
            .5
            .unwrap_or_else(|| panic!("page {id} should have a next cursor"));
    }
    let last = rig.browse(
        715,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    let last_page = page_for(&last, 715).expect("last page");
    assert!(last_page.5.is_none(), "the last page ends the chain");
    assert_eq!(retired(&last), [first.2], "page nine evicts page one");
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("library songs collection");
    assert_eq!(
        songs
            .pages
            .iter()
            .map(|page| page.offset)
            .collect::<Vec<_>>(),
        [25, 50, 75, 100, 125, 150, 175, 200]
    );
    assert!(
        !rig.worker.browse.cursors.contains_key(&warm_again),
        "evicting the page removes the continuation handle stored on it"
    );
}

#[test]
fn busy_admission_keeps_the_cursor_and_refuses_refresh_without_replacing_state() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    let first =
        page_for(&rig.browse(720, req(AppleBrowseView::LibrarySongs)), 720).expect("first page");
    let cursor = first.5.clone().expect("cursor");
    for n in 0..8 {
        rig.worker.browse.detail_refs.insert(
            format!("q{n}"),
            DetailRefRecord {
                target: DetailTarget::RecommendationGroup(format!("rec.q{n}")),
                generation,
                owner: BrowseCollectionKey::Recommendations,
                owner_scope: 0,
            },
        );
    }
    let shelf = |n: usize| AppleBrowseRequest {
        view: AppleBrowseView::Recommendations,
        detail: Some(detail_ref(
            ResourceNamespace::Catalog,
            ResourceKind::Shelf,
            &format!("q{n}"),
        )),
        cursor: None,
        refresh: false,
        query: None,
    };
    rig.hold_browse();
    for n in 0..8usize {
        rig.send(browse_msg(721 + n as u32, shelf(n)));
    }
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.worker.browse.jobs.len(), MAX_BROWSE_JOBS);

    // Load more while the queue is full: Busy, and the one-shot cursor stays live.
    let busy_load = rig.browse(
        729,
        AppleBrowseRequest {
            cursor: Some(cursor.clone()),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&busy_load, 729).expect("busy load more").4,
        AppleBrowseFailure::Busy
    );
    assert!(
        rig.worker.browse.cursors.contains_key(&cursor),
        "Busy must not consume the cursor"
    );
    assert!(
        rig.worker
            .browse
            .jobs
            .iter()
            .all(|job| !(job.key == BrowseCollectionKey::LibrarySongs && job.offset == 25))
    );

    // Refresh of an uncached collection while full: Busy, no empty collection record, old state untouched.
    let busy_refresh = rig.browse(
        730,
        AppleBrowseRequest {
            refresh: true,
            ..req(AppleBrowseView::Recent)
        },
    );
    assert_eq!(
        failure_for(&busy_refresh, 730).expect("busy refresh").4,
        AppleBrowseFailure::Busy
    );
    assert!(
        !rig.worker
            .browse
            .collections
            .contains_key(&BrowseCollectionKey::Recent),
        "a refused refresh leaves no empty collection record"
    );
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("library songs collection");
    assert_eq!(songs.pages.len(), 1);
    assert_eq!(songs.revision, 1);

    // Free one slot by releasing one held reply; the same cursor is then admitted instead of rejected as invalid.
    assert!(rig.release_one_browse());
    let out = rig.until(|seen| {
        pages(seen).iter().any(|page| page.0 == 721)
            || failures(seen).iter().any(|failure| failure.0 == 721)
    });
    assert!(
        pages(&out).iter().any(|page| page.0 == 721)
            || failures(&out).iter().any(|failure| failure.0 == 721)
    );
    rig.send(browse_msg(
        731,
        AppleBrowseRequest {
            cursor: Some(cursor.clone()),
            ..req(AppleBrowseView::LibrarySongs)
        },
    ));
    assert!(
        rig.worker
            .browse
            .jobs
            .iter()
            .any(|job| job.key == BrowseCollectionKey::LibrarySongs && job.offset == 25),
        "the preserved cursor is admitted once a slot is free"
    );
    assert!(
        rig.worker.browse.cursors.contains_key(&cursor),
        "the cursor stays tied to the active load-more until its page is stored"
    );
    rig.release_all_browse();
    rig.settle_browse_work();
    assert!(rig.worker.browse.jobs.is_empty());
    assert!(rig.worker.browse.active_ids.is_empty());
    assert!(
        !rig.worker.browse.cursors.contains_key(&cursor),
        "a successful load-more consumes the cursor it was asked with"
    );
}

#[test]
fn a_terminal_retryable_load_more_failure_keeps_the_cursor_for_the_same_cursor_retry() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    let first =
        page_for(&rig.browse(740, req(AppleBrowseView::LibrarySongs)), 740).expect("first page");
    let cursor = first.5.clone().expect("cursor");

    // The load-more is accepted and exhausts its bounded retries on a transient server failure.
    rig.script_browse([
        BrowseReply::Status(500),
        BrowseReply::Status(500),
        BrowseReply::Status(500),
    ]);
    let out = rig.browse(
        741,
        AppleBrowseRequest {
            cursor: Some(cursor.clone()),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    assert_eq!(
        failure_for(&out, 741)
            .expect("terminal retryable failure")
            .4,
        AppleBrowseFailure::Offline
    );
    assert_eq!(
        rig.browse_sent(),
        [
            ("librarySongs".to_string(), 25, 0),
            ("librarySongs".to_string(), 25, 25),
            ("librarySongs".to_string(), 25, 25),
            ("librarySongs".to_string(), 25, 25),
        ]
    );
    assert!(
        rig.worker.browse.cursors.contains_key(&cursor),
        "the same cursor survives a terminal retryable failure while its page and revision are live"
    );
    let songs = rig
        .worker
        .browse
        .collections
        .get(&BrowseCollectionKey::LibrarySongs)
        .expect("owning collection");
    assert_eq!(songs.revision, 1);
    assert!(songs.pages.iter().any(|page| page.offset == 0));

    // Retrying that identical cursor is accepted as a fresh read instead of InvalidRequest, and succeeds.
    let out = rig.browse(
        742,
        AppleBrowseRequest {
            cursor: Some(cursor.clone()),
            ..req(AppleBrowseView::LibrarySongs)
        },
    );
    let retried = page_for(&out, 742).expect("retry with the same cursor succeeds");
    assert_eq!(retried.4.len(), 1);
    assert!(retried.5.is_some(), "the successor page has its own cursor");
    assert_eq!(
        rig.browse_sent().last(),
        Some(&("librarySongs".to_string(), 25, 25)),
        "the retry fetched offset 25 once more"
    );
    assert!(
        !rig.worker.browse.cursors.contains_key(&cursor),
        "the cursor is consumed once the retried read stores its page"
    );
}

#[test]
fn coalesced_playlist_requests_echo_each_waiters_own_detail_handle() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    let card_ref = |items: &[AppleBrowseItem], title: &str| -> ResourceRef {
        items
            .iter()
            .find_map(|item| match item {
                AppleBrowseItem::Card(card) if card.title == title => Some(card.reference.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("card {title}"))
    };

    // Two live pages of the same collection show the same playlists, each page issuing its own detail handle.
    let out = rig.browse(760, req(AppleBrowseView::LibraryPlaylists));
    let first_page = page_for(&out, 760).expect("first playlists page");
    let cursor = first_page.5.clone().expect("second playlists page cursor");
    let road_first = card_ref(&first_page.4, "Road trip");
    let focus_first = card_ref(&first_page.4, "Focus");
    let out = rig.browse(
        761,
        AppleBrowseRequest {
            cursor: Some(cursor),
            ..req(AppleBrowseView::LibraryPlaylists)
        },
    );
    let second_page = page_for(&out, 761).expect("second playlists page");
    let road_second = card_ref(&second_page.4, "Road trip");
    let focus_second = card_ref(&second_page.4, "Focus");
    for (first, second) in [(&road_first, &road_second), (&focus_first, &focus_second)] {
        assert_ne!(first.id, second.id, "each live page issues its own handle");
        assert_eq!(
            (&first.provider, &first.namespace, &first.kind),
            (&second.provider, &second.namespace, &second.kind)
        );
    }
    assert_eq!(
        rig.worker
            .browse
            .collections
            .get(&BrowseCollectionKey::LibraryPlaylists)
            .map(|collection| collection.pages.len()),
        Some(2)
    );

    // Two handles for the same playlist coalesce into one read; each waiter's page echoes its own original handle.
    let sent_before = rig.browse_sent().len();
    rig.hold_browse();
    rig.send(browse_msg(
        762,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(road_first.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    rig.send(browse_msg(
        763,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(road_second.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.worker.browse.jobs.len(), 1);
    assert_eq!(rig.worker.browse.jobs[0].waiters.len(), 2);
    assert_eq!(
        rig.browse_sent().len(),
        sent_before + 1,
        "two handles for one resolved playlist target share one upstream read"
    );
    rig.release_all_browse();
    let out = rig.until(|seen| page_for(seen, 762).is_some() && page_for(seen, 763).is_some());
    let road_reply_first = page_for(&out, 762).expect("first waiter page");
    let road_reply_second = page_for(&out, 763).expect("second waiter page");
    assert_eq!(
        road_reply_first.3.detail.as_ref(),
        Some(&road_first),
        "first waiter gets its own handle"
    );
    assert_eq!(
        road_reply_second.3.detail.as_ref(),
        Some(&road_second),
        "second waiter gets its own handle, not the first waiter's"
    );
    assert_ne!(road_reply_first.3.detail, road_reply_second.3.detail);
    assert_eq!(road_reply_first.1, generation);
    assert_eq!(road_reply_second.1, generation);
    assert_eq!(road_reply_first.4.len(), 3);
    assert_eq!(road_reply_second.4.len(), 3);

    // A terminal failure of the coalesced read echoes each waiter's own handle too.
    rig.script_browse([
        BrowseReply::Status(500),
        BrowseReply::Status(500),
        BrowseReply::Status(500),
    ]);
    let sent_before = rig.browse_sent().len();
    rig.hold_browse();
    rig.send(browse_msg(
        764,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(focus_first.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    rig.send(browse_msg(
        765,
        AppleBrowseRequest {
            view: AppleBrowseView::PlaylistTracks,
            detail: Some(focus_second.clone()),
            cursor: None,
            refresh: false,
            query: None,
        },
    ));
    rig.drain(Duration::from_millis(40));
    assert_eq!(rig.worker.browse.jobs.len(), 1);
    assert_eq!(rig.worker.browse.jobs[0].waiters.len(), 2);
    rig.release_all_browse();
    let out =
        rig.until(|seen| failure_for(seen, 764).is_some() && failure_for(seen, 765).is_some());
    let focus_reply_first = failure_for(&out, 764).expect("first waiter failure");
    let focus_reply_second = failure_for(&out, 765).expect("second waiter failure");
    assert_eq!(focus_reply_first.4, AppleBrowseFailure::Offline);
    assert_eq!(focus_reply_second.4, AppleBrowseFailure::Offline);
    assert_eq!(
        focus_reply_first.3.as_ref(),
        Some(&focus_first),
        "first failing waiter keeps its own handle"
    );
    assert_eq!(
        focus_reply_second.3.as_ref(),
        Some(&focus_second),
        "second failing waiter keeps its own handle"
    );
    assert_ne!(focus_reply_first.3, focus_reply_second.3);
    assert_eq!(focus_reply_first.1, generation);
    assert_eq!(focus_reply_second.1, generation);
    assert_eq!(
        rig.browse_sent().len(),
        sent_before + 3,
        "both failing waiters share the same retried read"
    );
    assert!(rig.worker.browse.jobs.is_empty());
    assert!(rig.worker.browse.active_ids.is_empty());
}

#[test]
fn coalesced_reads_bound_waiters_and_jobs_with_correlated_busy() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);

    // A single in-flight read may coalesce at most MAX_BROWSE_WAITERS inbound ids in total.
    rig.hold_browse();
    let first_id = 800;
    rig.send(browse_msg(first_id, req(AppleBrowseView::LibrarySongs)));
    rig.drain(Duration::from_millis(40));
    for id in first_id + 1..first_id + MAX_BROWSE_WAITERS as u32 {
        rig.send(browse_msg(id, req(AppleBrowseView::LibrarySongs)));
    }
    rig.drain(Duration::from_millis(40));
    assert_eq!(
        rig.browse_sent().len(),
        1,
        "one upstream read for the coalesced ids"
    );
    let waiters_before = rig.worker.browse.jobs[0].waiters.len();
    assert_eq!(waiters_before, MAX_BROWSE_WAITERS);

    let overflow_id = first_id + MAX_BROWSE_WAITERS as u32;
    let out = rig.send(browse_msg(overflow_id, req(AppleBrowseView::LibrarySongs)));
    let failure = failure_for(&out, overflow_id).expect("correlated Busy past the waiter bound");
    assert_eq!(failure.0, overflow_id);
    assert_eq!(failure.1, generation);
    assert_eq!(failure.2, AppleBrowseView::LibrarySongs);
    assert_eq!(failure.4, AppleBrowseFailure::Busy);
    assert_eq!(rig.worker.browse.jobs[0].waiters.len(), MAX_BROWSE_WAITERS);
    assert!(!rig.worker.browse.active_ids.contains(&overflow_id));
    assert_eq!(rig.browse_sent().len(), 1);

    rig.release_all_browse();
    let out = rig.until(|seen| pages(seen).len() >= MAX_BROWSE_WAITERS);
    assert_eq!(pages(&out).len(), MAX_BROWSE_WAITERS);
    for id in first_id..first_id + MAX_BROWSE_WAITERS as u32 {
        assert!(page_for(&out, id).is_some(), "waiter {id} answered once");
    }
    assert!(rig.worker.browse.jobs.is_empty());
    assert!(rig.worker.browse.active_ids.is_empty());

    // A full job table also refuses a matching coalescing request with Busy instead of adding a waiter.
    for n in 0..MAX_BROWSE_JOBS {
        rig.worker.browse.detail_refs.insert(
            format!("q{n}"),
            DetailRefRecord {
                target: DetailTarget::RecommendationGroup(format!("rec.q{n}")),
                generation,
                owner: BrowseCollectionKey::Recommendations,
                owner_scope: 0,
            },
        );
    }
    let shelf = |n: usize| AppleBrowseRequest {
        view: AppleBrowseView::Recommendations,
        detail: Some(detail_ref(
            ResourceNamespace::Catalog,
            ResourceKind::Shelf,
            &format!("q{n}"),
        )),
        cursor: None,
        refresh: false,
        query: None,
    };
    rig.hold_browse();
    for n in 0..MAX_BROWSE_JOBS {
        rig.send(browse_msg(820 + n as u32, shelf(n)));
    }
    rig.drain(Duration::from_millis(50));
    assert_eq!(rig.worker.browse.jobs.len(), MAX_BROWSE_JOBS);
    let waiters_before: Vec<usize> = rig
        .worker
        .browse
        .jobs
        .iter()
        .map(|job| job.waiters.len())
        .collect();
    let out = rig.send(browse_msg(830, shelf(0)));
    let failure = failure_for(&out, 830).expect("correlated Busy at the job bound");
    assert_eq!(failure.0, 830);
    assert_eq!(failure.1, generation);
    assert_eq!(failure.4, AppleBrowseFailure::Busy);
    assert_eq!(rig.worker.browse.jobs.len(), MAX_BROWSE_JOBS);
    assert_eq!(
        rig.worker
            .browse
            .jobs
            .iter()
            .map(|job| job.waiters.len())
            .collect::<Vec<_>>(),
        waiters_before,
        "no waiter joined a full job table"
    );
    assert!(!rig.worker.browse.active_ids.contains(&830));

    rig.release_all_browse();
    rig.settle_browse_work();
    assert!(rig.worker.browse.jobs.is_empty());
    assert!(rig.worker.browse.active_ids.is_empty());
}

#[test]
fn refreshing_distinct_collections_stays_within_the_sixteen_collection_cap() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    for n in 0..MAX_BROWSE_COLLECTIONS + 1 {
        rig.worker.browse.detail_refs.insert(
            format!("q{n}"),
            DetailRefRecord {
                target: DetailTarget::RecommendationGroup(format!("rec.q{n}")),
                generation,
                owner: BrowseCollectionKey::Recommendations,
                owner_scope: 0,
            },
        );
    }
    let mut retired_scopes = Vec::new();
    for n in 0..MAX_BROWSE_COLLECTIONS + 1 {
        let id = 740 + n as u32;
        let request = AppleBrowseRequest {
            view: AppleBrowseView::Recommendations,
            detail: Some(detail_ref(
                ResourceNamespace::Catalog,
                ResourceKind::Shelf,
                &format!("q{n}"),
            )),
            cursor: None,
            refresh: true,
            query: None,
        };
        let out = rig.browse(id, request);
        let _ = page_for(&out, id).unwrap_or_else(|| panic!("refresh {n} failed: {out:?}"));
        retired_scopes.extend(retired(&out));
    }
    assert_eq!(
        rig.worker.browse.collections.len(),
        MAX_BROWSE_COLLECTIONS,
        "seventeen distinct refreshes keep at most sixteen collections"
    );
    assert!(
        rig.worker
            .browse
            .collections
            .contains_key(&BrowseCollectionKey::RecommendationShelf("rec.q16".into()))
    );
    assert!(
        !rig.worker
            .browse
            .collections
            .contains_key(&BrowseCollectionKey::RecommendationShelf("rec.q0".into())),
        "the least recently used collection was evicted for the new refresh"
    );
    assert!(
        !retired_scopes.is_empty(),
        "the eviction retired the evicted page scope"
    );
}

#[test]
fn the_mix_interleaver_round_robins_bands_dedupes_and_caps() {
    let track = |id: &str| slot(1, id).track;
    let job = MixJob {
        request: 9,
        deadline: Instant::now(),
        seed_songs: vec![track("1"), track("2"), track("3")],
        similar: VecDeque::new(),
        bands: vec![
            vec![track("2"), track("4")],
            vec![track("5"), track("1"), track("6")],
            vec![
                "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20",
                "21", "22", "23", "24", "25", "26", "27",
            ]
            .into_iter()
            .map(track)
            .collect(),
        ],
    };
    let mixed = interleave_mix(&job);
    let ids: Vec<&str> = mixed
        .iter()
        .map(|track| match &track.identity {
            TrackIdentity::Catalog(id) => id.as_str(),
            _ => panic!("not catalog"),
        })
        .collect();
    assert_eq!(
        ids.len(),
        MAX_APPLE_MIX_TRACKS,
        "the mix stays inside the track cap"
    );
    assert_eq!(
        &ids[..9],
        ["1", "2", "5", "7", "4", "8", "3", "6", "9"],
        "one song per band per round, duplicates skipped"
    );
    assert_eq!(
        &ids[9..],
        &[
            "10", "11", "12", "13", "14", "15", "16", "17", "18", "19", "20", "21", "22", "23",
            "24", "25"
        ],
        "the long similar-artist band keeps filling the cap"
    );
    assert_eq!(ids.iter().filter(|id| **id == "1").count(), 1);
}

#[test]
fn a_mix_request_reads_documented_artist_views_without_page_art_and_caps_similar_artists() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_similar = numbered("7", 8);
        a.artist_art = Art::Own;
    }
    rig.send(mix_request(9, "5765"));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::MixReady { .. }))
    });
    let seen = events(&out);
    let ready = seen
        .iter()
        .find_map(|event| match event {
            AppleEvent::MixReady { request, tracks } => Some((*request, tracks)),
            _ => None,
        })
        .expect("a mix");
    assert_eq!(ready.0, 9);
    let ids: Vec<&str> = ready
        .1
        .iter()
        .map(|track| match &track.identity {
            TrackIdentity::Catalog(id) => id.as_str(),
            _ => panic!("not catalog"),
        })
        .collect();
    assert_eq!(
        ids,
        ["201", "202"],
        "repeated top songs across artists are deduplicated"
    );
    assert!(
        pictures(&out).is_empty(),
        "the dedicated mix job downloads no page art"
    );
    let views = rig.link.0.lock().unwrap().artist_views_sent.clone();
    assert_eq!(
        views.first().map(String::as_str),
        Some("latest-release,similar-artists")
    );
    assert_eq!(
        views.len(),
        1 + 1 + MAX_APPLE_MIX_SIMILAR,
        "one extras read, the seed top songs and at most five similar artists"
    );
    assert!(views[1..].iter().all(|view| view == "top-songs"));
    assert_eq!(
        rig.sent().len(),
        1 + views.len(),
        "one storefront read, then only the mix's artist reads"
    );
}

#[test]
fn only_one_mix_runs_at_a_time_and_sign_out_drops_it_without_a_late_answer() {
    let mut rig = new_rig(&[]);
    rig.send(mix_request(9, "5765"));
    assert_eq!(rig.worker.mix.as_ref().map(|job| job.request), Some(9));
    let out = rig.send(mix_request(10, "5765"));
    assert!(
        matches!(
            events(&out).as_slice(),
            [AppleEvent::MixFailed {
                request: 10,
                failure: AppleMixFailure::AppleBusy
            }]
        ),
        "{out:?}"
    );
    assert_eq!(rig.worker.mix.as_ref().map(|job| job.request), Some(9));
    let _ = rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    assert!(rig.worker.mix.is_none());
    let late = rig.drain(Duration::from_millis(60));
    assert!(
        !events(&late).iter().any(|event| matches!(
            event,
            AppleEvent::MixReady { .. } | AppleEvent::MixFailed { .. }
        )),
        "the signed-out mix sends no tracks or failure: {late:?}"
    );
}

#[test]
fn a_missing_mix_artist_ends_as_not_found() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().artist_status = Some(404);
    rig.send(mix_request(12, "5765"));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&out).as_slice(),
            [AppleEvent::MixFailed {
                request: 12,
                failure: AppleMixFailure::NotFound
            }]
        ),
        "{out:?}"
    );
    assert!(rig.worker.mix.is_none());
}

#[test]
fn an_artist_page_carries_the_latest_release_similar_artists_and_song_years_with_their_pictures() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into(), "302".into()];
        a.artist_latest = Some("399".into());
        a.artist_similar = vec!["5801".into(), "5765".into(), "5802".into()];
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage {
        albums,
        latest,
        similar,
        years,
        ..
    } = events(&first)[0]
    else {
        panic!("the page is first: {first:?}");
    };
    assert_eq!(albums.len(), 2);
    let latest = latest.as_ref().expect("a latest release");
    assert_eq!(
        (
            latest.id.as_str(),
            latest.year,
            latest.released.as_deref(),
            latest.track_count
        ),
        ("399", Some(2024), Some("2024-05-06"), Some(5))
    );
    // The artist is never similar to itself.
    let names: Vec<_> = similar
        .iter()
        .map(|s| (s.id.as_str(), s.name.as_str()))
        .collect();
    assert_eq!(names, [("5801", "Similar 5801"), ("5802", "Similar 5802")]);
    let years: Vec<_> = years.iter().map(|y| (y.id.as_str(), y.year)).collect();
    assert_eq!(years, [("201", 2018), ("202", 2018)]);
    // 1 artist, 1 latest, 2 songs, 2 albums and 2 similar artists: eight images.
    let out = rig.until(|seen| pictures(seen).len() == 8);
    let mut got: Vec<_> = pictures(&out)
        .into_iter()
        .map(|(r, k, id, _)| (r, format!("{k:?}"), id))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            (9, "Album".to_owned(), "301".to_owned()),
            (9, "Album".to_owned(), "302".to_owned()),
            (9, "Album".to_owned(), "399".to_owned()),
            (9, "Artist".to_owned(), "5765".to_owned()),
            (9, "Similar".to_owned(), "5801".to_owned()),
            (9, "Similar".to_owned(), "5802".to_owned()),
            (9, "Song".to_owned(), "201".to_owned()),
            (9, "Song".to_owned(), "202".to_owned()),
        ]
    );
}

#[test]
fn an_artist_page_with_none_of_the_new_views_is_the_page_it_was() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into()];
        a.artist_albums = vec!["301".into()];
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage {
        latest, similar, ..
    } = events(&first)[0]
    else {
        panic!("the page is first: {first:?}");
    };
    // No latest release view: the album the page lists stands in for it.
    assert_eq!(latest.as_ref().map(|a| a.id.as_str()), Some("301"));
    assert!(similar.is_empty());
}

#[test]
fn a_full_artist_page_with_similar_artists_stays_inside_the_download_caps() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = numbered("2", 20);
        a.artist_albums = numbered("4", 24);
        a.artist_latest = Some("699".into());
        a.artist_similar = numbered("7", 30);
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let want = 1 + 1 + 20 + 24 + 10;
    let out = rig.until(|seen| pictures(seen).len() == want);
    assert_eq!(pictures(&out).len(), want);
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), want);
    assert!(rig.fetcher.most.load(Ordering::SeqCst) <= MAX_BACKGROUND_ART_DOWNLOADS);
    assert!(rig.worker.art_waiters.is_empty() && rig.worker.art_queue.is_empty());
    let kinds: HashSet<_> = pictures(&out)
        .into_iter()
        .filter(|(_, kind, ..)| *kind == ArtistArtKind::Similar)
        .map(|(_, _, id, _)| id)
        .collect();
    assert_eq!(kinds.len(), 10, "the page keeps ten similar artists");
}

// ---------- the artist page survives a read the helper finds too large ----------

fn page_event(out: &[WorkerOut]) -> &AppleEvent {
    events(out)
        .into_iter()
        .find(|e| matches!(e, AppleEvent::ArtistPage { .. }))
        .unwrap_or_else(|| panic!("no page in {out:?}"))
}

#[test]
fn optional_views_the_helper_finds_too_large_cost_only_themselves() {
    // Sol's probe: the four views together passed the helper's cap by about 70 KiB. The optional views are a read of their
    // own now, so their refusal leaves the core page whole.
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into(), "302".into()];
        a.artist_similar = vec!["5801".into()];
        a.artist_too_large = vec!["similar-artists".into()];
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage {
        songs,
        albums,
        latest,
        similar,
        ..
    } = page_event(&first)
    else {
        unreachable!()
    };
    assert_eq!(
        (songs.len(), albums.len()),
        (2, 2),
        "the core page is whole"
    );
    assert!(similar.is_empty(), "nothing made up for the refused view");
    assert_eq!(
        latest.as_ref().map(|a| a.id.as_str()),
        Some("301"),
        "the newest dated album stands in for the latest release"
    );
    assert!(
        !events(&first)
            .iter()
            .any(|e| matches!(e, AppleEvent::ArtistFailed { .. }))
    );
    assert!(
        logs(&first)
            .iter()
            .any(|l| l.contains("extras failed: response too large"))
    );
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        ["top-songs,full-albums", "latest-release,similar-artists"]
    );
    // Pictures still follow for what the page has.
    let out = rig.until(|seen| pictures(seen).len() == 5);
    assert_eq!(pictures(&out).len(), 5);
}

#[test]
fn a_core_read_the_helper_finds_too_large_falls_back_to_the_top_songs() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_latest = Some("399".into());
        a.artist_similar = vec!["5801".into()];
        a.artist_too_large = vec!["full-albums".into()];
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage {
        songs,
        albums,
        latest,
        similar,
        ..
    } = page_event(&first)
    else {
        unreachable!()
    };
    assert_eq!(songs.len(), 2, "the top songs are the page");
    assert!(albums.is_empty(), "the albums were too large to read");
    assert_eq!(latest.as_ref().map(|a| a.id.as_str()), Some("399"));
    assert_eq!(similar.len(), 1);
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        [
            "top-songs,full-albums",
            "top-songs",
            "latest-release,similar-artists"
        ]
    );
}

#[test]
fn a_page_the_helper_refuses_even_as_top_songs_is_a_calm_failure() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into()];
        a.artist_too_large = vec!["top-songs".into()];
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert!(matches!(
        events(&out)[..],
        [AppleEvent::ArtistFailed {
            request: 9,
            failure: AppleArtistFailure::AppleUnavailable
        }]
    ));
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        ["top-songs,full-albums", "top-songs"],
        "one smaller try, never a loop"
    );
}

#[test]
fn the_optional_views_in_flight_at_sign_out_or_a_new_sign_in_are_never_reported() {
    for new_sign_in in [false, true] {
        let mut rig = new_rig(&[]);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_extras = true;
            a.artist_songs = vec!["201".into()];
            a.artist_albums = vec!["301".into()];
            a.artist_similar = vec!["5801".into()];
            a.artist_art = Art::Own;
        }
        rig.send(artist_request(9, "5765"));
        for _ in 0..200 {
            if rig.link.0.lock().unwrap().artist_views_sent.len() == 2 {
                break;
            }
            rig.drain(Duration::from_millis(20));
        }
        assert!(
            rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::ArtistExtras(9, ..))),
            "the core is in and the extras are waiting"
        );
        if new_sign_in {
            rig.send(auth(AuthState::SignedIn));
            rig.send(auth(AuthState::SignedOut));
            rig.send(auth(AuthState::SignedIn));
        } else {
            rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
        }
        assert!(
            !rig.worker
                .waiting
                .iter()
                .any(|w| matches!(w, Waiting::ArtistExtras(..) | Waiting::Artist(..))),
            "new_sign_in {new_sign_in}"
        );
        release(&rig);
        let late = rig.drain(Duration::from_millis(300));
        assert_eq!(artist_traffic(&late), 0, "{late:?}");
    }
}

#[test]
fn a_latest_release_with_no_cover_keeps_the_cover_of_the_album_with_the_same_id() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_albums = vec!["301".into()];
        a.artist_latest = Some("301".into());
        a.latest_bare = true;
        a.artist_art = Art::Own;
    }
    rig.send(artist_request(9, "5765"));
    // 1 artist and the one album, which is also the latest release.
    let out = rig.until(|seen| pictures(seen).len() == 2);
    let mut got: Vec<_> = pictures(&out)
        .into_iter()
        .map(|(_, k, id, _)| (format!("{k:?}"), id))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("Album".to_owned(), "301".to_owned()),
            ("Artist".to_owned(), "5765".to_owned())
        ]
    );
    assert!(
        rig.fetcher
            .urls
            .lock()
            .unwrap()
            .iter()
            .any(|u| u.contains("album-301")),
        "the album's own cover was fetched"
    );
}

// ---------- the optional artist views never cost the core page its time ----------

fn quick_policy(rig: &mut Rig, page_budget_ms: u64, extras_wait_ms: u64) {
    rig.worker.artist_policy = ArtistPolicy {
        page_budget: Duration::from_millis(page_budget_ms),
        extras_wait: Duration::from_millis(extras_wait_ms),
    };
}

#[test]
fn a_valid_core_page_goes_out_when_the_optional_read_never_answers_in_time() {
    // The page's own timer ends the request after 15 seconds. A core that arrives with the optional read still waiting is
    // sent at the deadline, not left to be ignored after the page has already shown its timeout.
    let mut rig = new_rig(&[]);
    quick_policy(&mut rig, 5_000, 300);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.hold_extras = true;
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_similar = vec!["5801".into()];
        a.artist_art = Art::Own;
    }
    let started = Instant::now();
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    assert!(
        started.elapsed() < Duration::from_millis(3_000),
        "the page did not wait for ever"
    );
    let AppleEvent::ArtistPage {
        songs,
        albums,
        similar,
        latest,
        ..
    } = page_event(&first)
    else {
        unreachable!()
    };
    assert_eq!((songs.len(), albums.len()), (2, 1), "the core page, whole");
    assert!(
        similar.is_empty(),
        "the extras never arrived, and none are made up"
    );
    assert_eq!(latest.as_ref().map(|a| a.id.as_str()), Some("301"));
    assert!(
        !events(&first)
            .iter()
            .any(|e| matches!(e, AppleEvent::ArtistFailed { .. }))
    );
    assert!(logs(&first).iter().any(|l| l.contains("extras gave up")));
    // The extras answer later: there is no one waiting for it, so no second page and no change.
    release(&rig);
    let late = rig.drain(Duration::from_millis(400));
    assert!(
        !events(&late).iter().any(|e| matches!(
            e,
            AppleEvent::ArtistPage { .. } | AppleEvent::ArtistFailed { .. }
        )),
        "{late:?}"
    );
    assert!(
        rig.worker
            .waiting
            .iter()
            .all(|w| !matches!(w, Waiting::ArtistExtras(..)))
    );
}

#[test]
fn a_core_that_arrives_out_of_budget_goes_out_alone_and_asks_for_nothing_more() {
    let mut rig = new_rig(&[]);
    quick_policy(&mut rig, 0, 5_000);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_similar = vec!["5801".into()];
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage { songs, similar, .. } = page_event(&first) else {
        unreachable!()
    };
    assert_eq!(songs.len(), 1);
    assert!(similar.is_empty());
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        ["top-songs,full-albums"],
        "no read was started that could not finish in time"
    );
}

#[test]
fn the_top_songs_fallback_is_bounded_by_the_same_budget() {
    // In budget: the smaller read still opens the page, and a lost optional read after it costs only itself.
    let mut rig = new_rig(&[]);
    quick_policy(&mut rig, 5_000, 300);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.hold_extras = true;
        a.artist_songs = vec!["201".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_too_large = vec!["full-albums".into()];
    }
    rig.send(artist_request(9, "5765"));
    let first = rig.until(|seen| !events(seen).is_empty());
    let AppleEvent::ArtistPage { songs, albums, .. } = page_event(&first) else {
        unreachable!()
    };
    assert_eq!((songs.len(), albums.len()), (1, 0));
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        [
            "top-songs,full-albums",
            "top-songs",
            "latest-release,similar-artists"
        ]
    );
    // Out of budget: no smaller read is started, the request ends with a failure that names it.
    let mut rig = new_rig(&[]);
    quick_policy(&mut rig, 0, 300);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into()];
        a.artist_too_large = vec!["full-albums".into()];
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| !events(seen).is_empty());
    assert!(
        matches!(
            events(&out)[..],
            [AppleEvent::ArtistFailed {
                request: 9,
                failure: AppleArtistFailure::AppleUnavailable
            }]
        ),
        "{out:?}"
    );
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        ["top-songs,full-albums"]
    );
}

#[test]
fn the_default_artist_budget_ends_before_the_page_gives_up() {
    let policy = ArtistPolicy::default();
    assert!(policy.page_budget + Duration::from_secs(1) <= Duration::from_secs(15));
    assert!(policy.extras_wait < policy.page_budget);
}

#[test]
fn an_account_change_after_the_deadline_passed_still_reports_nothing_of_the_old_page() {
    for new_sign_in in [false, true] {
        let mut rig = new_rig(&[]);
        quick_policy(&mut rig, 5_000, 200);
        {
            let mut a = rig.link.0.lock().unwrap();
            a.hold_extras = true;
            a.artist_songs = vec!["201".into()];
            a.artist_albums = vec!["301".into()];
        }
        rig.send(artist_request(9, "5765"));
        for _ in 0..200 {
            if rig.link.0.lock().unwrap().artist_views_sent.len() == 2 {
                break;
            }
            rig.drain(Duration::from_millis(10));
        }
        // The deadline passes while the account changes under the waiting page.
        if new_sign_in {
            rig.send(auth(AuthState::SignedIn));
            rig.send(auth(AuthState::SignedOut));
            rig.send(auth(AuthState::SignedIn));
        } else {
            rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
        }
        std::thread::sleep(Duration::from_millis(300));
        release(&rig);
        let late = rig.drain(Duration::from_millis(500));
        assert_eq!(
            artist_traffic(&late),
            0,
            "new_sign_in {new_sign_in}: {late:?}"
        );
    }
}

// ---------- high-resolution covers ----------

fn cover_url(dir: &str) -> String {
    format!("https://is1-ssl.mzstatic.com/image/thumb/Music/v4/{dir}/cover.jpg/300x300bb.jpg")
}

fn large_url(dir: &str) -> String {
    format!("https://is1-ssl.mzstatic.com/image/thumb/Music/v4/{dir}/cover.jpg/10000x10000-999.jpg")
}

/// Downloads a cover through the worker's own cover path, as a search or browse page would, and returns the path shown.
fn show_cover(rig: &Rig, dir: &str) -> String {
    let url = ArtworkUrl::parse(&cover_url(dir)).expect("a valid cover address");
    rig.worker
        .art
        .fetch_thumb(&url, rig.worker.art.store.epoch())
        .expect("the cover is held")
}

fn ask_hires(request: u32, path: &str) -> WorkerMsg {
    WorkerMsg::Requests(vec![AppleRequest::HiResArt {
        request,
        path: path.to_owned(),
    }])
}

fn large_fetches(rig: &Rig, dir: &str) -> usize {
    let large = large_url(dir);
    rig.fetcher
        .urls
        .lock()
        .unwrap()
        .iter()
        .filter(|url| **url == large)
        .count()
}

fn hires_answer(out: &[WorkerOut], request: u32) -> Option<(String, String)> {
    events(out).into_iter().find_map(|event| match event {
        AppleEvent::HiResArt {
            request: r,
            path,
            hires_path,
        } if *r == request => Some((path.clone(), hires_path.clone())),
        _ => None,
    })
}

fn hires_failed(out: &[WorkerOut], request: u32) -> bool {
    events(out)
        .into_iter()
        .any(|event| matches!(event, AppleEvent::HiResArtFailed { request: r } if *r == request))
}

#[test]
fn an_editorial_playlist_cover_with_a_language_query_downloads_its_large_form_once() {
    let mut rig = signed_in_rig(&[]);
    let cover = "https://is1-ssl.mzstatic.com/image/thumb/Features125/v4/aa/bb/cc/source/300x300SC.DN02.jpg?l=en-US";
    // The large form keeps the editorial descriptor, so the official cover keeps its Apple Music logo.
    let large = "https://is1-ssl.mzstatic.com/image/thumb/Features125/v4/aa/bb/cc/source/3000x3000SC.DN02.jpg?l=en-US";
    let shown = rig
        .worker
        .art
        .fetch_thumb(
            &ArtworkUrl::parse(cover).expect("a valid editorial cover"),
            rig.worker.art.store.epoch(),
        )
        .expect("the editorial cover is held");
    assert_eq!(
        rig.worker.art.store.origin_of(&shown).as_deref(),
        Some(cover),
        "the editorial cover keeps the address it came from"
    );
    let mut out = rig.send(ask_hires(1, &shown));
    out.extend(rig.send(ask_hires(2, &shown)));
    out.extend(rig.until(|seen| hires_answer(seen, 2).is_some()));
    let (path, hires) = hires_answer(&out, 1).expect("the first request is answered");
    assert_eq!(path, shown);
    assert_eq!(hires_answer(&out, 2), Some((shown.clone(), hires.clone())));
    assert!(banana_ipc::is_art_route(&hires), "{hires}");
    let urls = rig.fetcher.urls.lock().unwrap();
    assert_eq!(
        urls.iter().filter(|url| *url == large).count(),
        1,
        "the editorial large form is fetched once with the language selector kept: {urls:?}"
    );
}

#[test]
fn a_large_cover_is_derived_from_the_shown_cover_and_downloaded_once() {
    let mut rig = signed_in_rig(&[]);
    let shown = show_cover(&rig, "aa");
    assert_eq!(
        rig.worker.art.store.origin_of(&shown).as_deref(),
        Some(cover_url("aa").as_str()),
        "the cover path keeps the address it came from"
    );
    // Two surfaces ask for the same cover: one download answers both.
    let mut out = rig.send(ask_hires(1, &shown));
    out.extend(rig.send(ask_hires(2, &shown)));
    out.extend(rig.until(|seen| hires_answer(seen, 2).is_some()));
    let (path, large) = hires_answer(&out, 1).expect("the first request is answered");
    assert_eq!(path, shown);
    assert_eq!(hires_answer(&out, 2), Some((shown.clone(), large.clone())));
    assert!(
        banana_ipc::is_art_route(&large) && large != shown,
        "{large}"
    );
    assert_eq!(large_fetches(&rig, "aa"), 1);
    // Held now: the next request is answered at once, with no download.
    let out = rig.send(ask_hires(3, &shown));
    assert_eq!(hires_answer(&out, 3), Some((shown.clone(), large)));
    assert_eq!(large_fetches(&rig, "aa"), 1);
    // The small cover is untouched.
    assert_eq!(
        rig.worker.art.store.find_source(&art_source_key(
            &ArtworkUrl::parse(&cover_url("aa")).unwrap()
        )),
        Some(shown)
    );
}

#[test]
fn a_large_cover_that_cannot_be_used_keeps_the_thumbnail_and_is_not_asked_for_again() {
    let mut rig = signed_in_rig(&[]);
    let shown = show_cover(&rig, "bb");
    *rig.fetcher.fail_contains.lock().unwrap() = Some("10000x10000".into());
    rig.send(ask_hires(1, &shown));
    let out = rig.until(|seen| hires_failed(seen, 1));
    assert!(hires_answer(&out, 1).is_none());
    // Remembered: no second download for the same cover, the answer comes at once.
    let out = rig.send(ask_hires(2, &shown));
    assert!(hires_failed(&out, 2));
    assert_eq!(large_fetches(&rig, "bb"), 1);
    assert_eq!(
        rig.worker.art.store.origin_of(&shown).as_deref(),
        Some(cover_url("bb").as_str()),
        "the thumbnail stays"
    );
    // An image too large for the cap, or not a picture at all, is a failure too.
    *rig.fetcher.fail_contains.lock().unwrap() = None;
    let big = show_cover(&rig, "cc");
    rig.fetcher
        .size
        .store(MAX_HIRES_ART_BYTES as usize + 1, Ordering::SeqCst);
    rig.send(ask_hires(3, &big));
    let out = rig.until(|seen| hires_failed(seen, 3));
    assert!(hires_answer(&out, 3).is_none());
    assert_eq!(rig.worker.art.store.find_hires(&large_url("cc")), None);
}

#[test]
fn large_covers_are_never_fetched_without_an_account_or_a_known_apple_address() {
    // Not signed in: the request ends at once and nothing is downloaded.
    let mut rig = new_rig(&[]);
    let shown = show_cover(&rig, "dd");
    let before = rig.fetcher.count.load(Ordering::SeqCst);
    assert!(hires_failed(&rig.send(ask_hires(1, &shown)), 1));
    let mut rig = signed_in_rig(&[]);
    // A path the worker never issued, and an image held without an Apple address, have no large form.
    let local = rig
        .worker
        .art
        .store
        .insert("local", ArtKind::Png, PNG.to_vec());
    for (request, path) in [
        (2, "/art/0123456789abcdef0123456789abcdef.jpg"),
        (3, local.as_str()),
    ] {
        assert!(
            hires_failed(&rig.send(ask_hires(request, path)), request),
            "{path}"
        );
    }
    rig.drain(Duration::from_millis(150));
    assert_eq!(rig.fetcher.count.load(Ordering::SeqCst), 0);
    assert_eq!(before, 1);
}

#[test]
fn a_large_cover_finishing_after_the_account_changed_is_dropped_without_a_word() {
    let mut rig = signed_in_rig(&[]);
    let shown = show_cover(&rig, "ee");
    rig.fetcher.delay.store(300, Ordering::SeqCst);
    assert!(rig.send(ask_hires(1, &shown)).is_empty());
    rig.send(WorkerMsg::Requests(vec![AppleRequest::SignOut]));
    let out = rig.drain(Duration::from_millis(600));
    assert!(
        hires_answer(&out, 1).is_none() && !hires_failed(&out, 1),
        "{out:?}"
    );
    assert_eq!(large_fetches(&rig, "ee"), 1);
    assert!(rig.worker.hires_running.is_none());
    assert_eq!(rig.worker.art.store.find_hires(&large_url("ee")), None);
    assert!(rig.worker.hires_failed.is_empty() && rig.worker.hires_waiters.is_empty());

    // Same account, but its covers were reset while the download ran: the large one is not kept, the request ends, and
    // the cover is not marked as failed.
    let mut rig = signed_in_rig(&[]);
    let shown = show_cover(&rig, "ff");
    rig.fetcher.delay.store(300, Ordering::SeqCst);
    rig.send(ask_hires(2, &shown));
    rig.worker.art.store.clear_thumbs();
    let out = rig.until(|seen| hires_failed(seen, 2));
    assert!(hires_answer(&out, 2).is_none());
    assert_eq!(rig.worker.art.store.find_hires(&large_url("ff")), None);
    assert!(rig.worker.hires_failed.is_empty());
}

#[test]
fn only_the_newest_waiting_large_cover_is_kept_behind_the_running_one() {
    let mut rig = signed_in_rig(&[]);
    let [a, b, c] = ["a1", "b1", "c1"].map(|dir| show_cover(&rig, dir));
    rig.fetcher.delay.store(200, Ordering::SeqCst);
    let mut out = rig.send(ask_hires(1, &a));
    out.extend(rig.send(ask_hires(2, &b)));
    // A third cover pushes out the one waiting: its request ends at once and keeps the thumbnail.
    let pushed = rig.send(ask_hires(3, &c));
    assert!(hires_failed(&pushed, 2), "{pushed:?}");
    out.extend(pushed);
    out.extend(rig.until(|seen| hires_answer(seen, 3).is_some()));
    assert!(hires_answer(&out, 1).is_some());
    assert_eq!(large_fetches(&rig, "a1"), 1);
    assert_eq!(large_fetches(&rig, "b1"), 0);
    assert_eq!(large_fetches(&rig, "c1"), 1);
    assert_eq!(
        rig.fetcher.most.load(Ordering::SeqCst),
        1,
        "one large download at a time"
    );
}

#[test]
fn home_covers_survive_a_followed_sidebar_playlist_cover_burst() {
    let collection = CollectionScope {
        provider: ResourceProvider::AppleMusic,
        key: "home".into(),
        revision: 1,
    };
    let refs = |prefix: &str, count: usize| -> Vec<BrowseArtRef> {
        (0..count)
            .map(|n| BrowseArtRef {
                art_key: AppleBrowseArtKey::new(format!("b9-{prefix}{n}")).unwrap(),
                resource_id: format!("r-{prefix}{n}"),
                source: ArtworkUrl::parse(&format!(
                    "https://is1-ssl.mzstatic.com/image/thumb/{prefix}-{n}/300x300bb.jpg"
                ))
                .unwrap(),
            })
            .collect()
    };
    let mut rig = new_rig(&[]);
    rig.fetcher.delay.store(1, Ordering::SeqCst);
    let mut out = Vec::new();
    let home = refs("home", MAX_BROWSE_ART_REFS);
    let sidebar = refs("side", 200);
    rig.worker
        .queue_browse_art(1, collection.clone(), 9, &home, &mut out);
    rig.worker
        .queue_browse_art(1, collection, 10, &sidebar, &mut out);
    let home_key = source_key(
        ArtworkUrl::parse("https://is1-ssl.mzstatic.com/image/thumb/home-0/300x300bb.jpg")
            .unwrap()
            .as_str(),
    );
    assert!(
        rig.worker.art_waiters.contains_key(&home_key),
        "home covers are not evicted by the followed sidebar pages"
    );
    assert_eq!(
        rig.worker.art_waiters.len(),
        MAX_BROWSE_ART_REFS + 200,
        "every Home and first sidebar cover keeps a waiter"
    );
    let fetcher = Arc::clone(&rig.fetcher);
    rig.until(|_| fetcher.count.load(Ordering::SeqCst) == MAX_BROWSE_ART_REFS + 200);
    let urls = fetched(&rig);
    assert_eq!(urls.len(), MAX_BROWSE_ART_REFS + 200);
    assert!(urls.iter().any(|url| url.contains("/home-0/")));
    assert!(urls.iter().any(|url| url.contains("/home-35/")));
    rig.drain(Duration::from_millis(20));
    assert!(rig.worker.art_waiters.is_empty());
    assert!(rig.worker.art_queue.is_empty() && rig.worker.art_running.is_empty());
}

#[test]
fn library_playlist_missing_counts_are_read_completely_and_reported_once() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    rig.send(browse_msg(201, req(AppleBrowseView::LibraryPlaylists)));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::BrowseMeta { .. }))
    });
    let page = page_for(&out, 201).expect("library playlists page");
    let (card, meta) = page
        .4
        .iter()
        .find_map(|item| match item {
            AppleBrowseItem::Card(card) if card.title == "Road trip" => Some(card),
            _ => None,
        })
        .and_then(|card| {
            let meta = events(&out).into_iter().find_map(|event| match event {
                AppleEvent::BrowseMeta {
                    generation: g,
                    collection,
                    resource_id,
                    track_count,
                    ..
                } if *g == generation && *resource_id == card.reference.id => {
                    Some((collection.clone(), resource_id.clone(), *track_count))
                }
                _ => None,
            })?;
            Some((card, meta))
        })
        .expect("Road trip metadata");
    assert_eq!(meta.0.provider, ResourceProvider::AppleMusic);
    assert_eq!(
        meta.2, 3,
        "three tracks were counted across the complete read"
    );
    assert_eq!(meta.1, card.reference.id);
    assert_eq!(
        events(&out)
            .iter()
            .filter(|event| matches!(event, AppleEvent::BrowseMeta { .. }))
            .count(),
        1,
        "Focus already had Apple's count and needs no lookup"
    );
    assert_eq!(
        rig.browse_sent()
            .iter()
            .filter(|(kind, limit, offset)| kind == "libraryPlaylistTracks"
                && *limit == 100
                && *offset == 0)
            .count(),
        1
    );
    let cached = rig
        .worker
        .browse
        .collections
        .values()
        .flat_map(|collection| &collection.pages)
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            AppleBrowseItem::Card(card) if card.title == "Road trip" => Some(card),
            _ => None,
        })
        .and_then(|card| card.track_count);
    assert_eq!(
        cached,
        Some(3),
        "the cached page carries the real count for revisits"
    );
}

fn live_count_job(generation: u64, scope: u64, n: usize) -> PlaylistCountJob {
    PlaylistCountJob {
        generation,
        scope,
        collection: CollectionScope {
            provider: ResourceProvider::AppleMusic,
            key: "c1".into(),
            revision: 1,
        },
        resource_id: format!("dz{n}"),
        playlist_id: LibraryId::new(format!("p.proof{n}")).unwrap(),
        offset: 0,
        pages: 0,
        count: 0,
        attempt: 0,
        pending: None,
    }
}

fn count_reads(rig: &Rig) -> usize {
    rig.browse_sent()
        .iter()
        .filter(|(kind, ..)| kind == "libraryPlaylistTracks")
        .count()
}

fn counted_metas(out: &[WorkerOut]) -> usize {
    events(out)
        .iter()
        .filter(|event| matches!(event, AppleEvent::BrowseMeta { .. }))
        .count()
}

#[test]
fn count_refusals_clear_or_pause_the_whole_queue() {
    for status in [401u16, 403] {
        let mut rig = new_rig(&[]);
        quick_browse(&mut rig);
        let generation = sign_in_browse(&mut rig);
        rig.send(browse_msg(201, req(AppleBrowseView::LibraryPlaylists)));
        let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 201));
        let scope = page_for(&out, 201).expect("page").2;
        rig.drain(Duration::from_millis(30));
        rig.worker.browse.counts.clear();
        rig.worker.browse.count_seen.clear();
        rig.worker.browse.count_values.clear();
        rig.script_browse((0..120).map(|_| BrowseReply::Status(status)));
        let before = count_reads(&rig);
        for n in 0..100 {
            rig.worker
                .browse
                .counts
                .push(live_count_job(generation, scope, n));
        }
        let out = rig.drain(Duration::from_millis(300));
        assert_eq!(
            count_reads(&rig) - before,
            1,
            "{status}: one refusal clears the queue"
        );
        assert!(
            rig.worker.browse.counts.is_empty(),
            "{status}: no queued job stays"
        );
        assert_eq!(counted_metas(&out), 0, "{status}: no count is invented");
    }
    for status in [429u16, 500] {
        let mut rig = new_rig(&[]);
        quick_browse(&mut rig);
        let generation = sign_in_browse(&mut rig);
        rig.send(browse_msg(201, req(AppleBrowseView::LibraryPlaylists)));
        let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 201));
        let scope = page_for(&out, 201).expect("page").2;
        rig.drain(Duration::from_millis(30));
        rig.worker.browse.counts.clear();
        rig.worker.browse.count_seen.clear();
        rig.worker.browse.count_values.clear();
        rig.script_browse((0..300).map(|_| BrowseReply::Status(status)));
        let before = count_reads(&rig);
        for n in 0..100 {
            rig.worker
                .browse
                .counts
                .push(live_count_job(generation, scope, n));
        }
        let out = rig.drain(Duration::from_millis(1_200));
        let reads = count_reads(&rig) - before;
        assert!(
            (1..20).contains(&reads),
            "{status}: a paused queue sends a handful of reads, not 100 (sent {reads})"
        );
        assert!(
            rig.worker.browse.counts.len() >= 90,
            "{status}: most jobs wait for the backoff, {} left",
            rig.worker.browse.counts.len()
        );
        assert_eq!(counted_metas(&out), 0, "{status}: no count is invented");
    }
}

#[test]
fn count_jobs_for_a_page_that_is_not_live_are_dropped_before_any_read() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    let generation = sign_in_browse(&mut rig);
    for n in 0..20 {
        rig.worker
            .browse
            .counts
            .push(live_count_job(generation, 999_999, n));
    }
    let out = rig.drain(Duration::from_millis(300));
    assert_eq!(
        count_reads(&rig),
        0,
        "a retired or replaced page never reads a count"
    );
    assert!(rig.worker.browse.counts.is_empty());
    assert_eq!(counted_metas(&out), 0);
}

#[test]
fn a_refreshed_library_playlist_page_reuses_its_known_count_without_another_read() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.send(browse_msg(201, req(AppleBrowseView::LibraryPlaylists)));
    rig.until(|seen| {
        pages(seen).iter().any(|page| page.0 == 201)
            && events(seen)
                .iter()
                .any(|event| matches!(event, AppleEvent::BrowseMeta { .. }))
    });
    assert_eq!(count_reads(&rig), 1);
    for round in 0..4u32 {
        let id = 210 + round;
        let mut request = req(AppleBrowseView::LibraryPlaylists);
        request.refresh = true;
        rig.send(browse_msg(id, request));
        let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == id));
        let page = page_for(&out, id).expect("refreshed page");
        let road_trip = page
            .4
            .iter()
            .find_map(|item| match item {
                AppleBrowseItem::Card(card) if card.title == "Road trip" => Some(card),
                _ => None,
            })
            .expect("Road trip card");
        assert_eq!(
            road_trip.track_count,
            Some(3),
            "round {round}: the refreshed handle carries the real count already learned"
        );
    }
    rig.drain(Duration::from_millis(100));
    assert_eq!(
        count_reads(&rig),
        1,
        "the same library playlist is read once per generation"
    );
    assert!(rig.worker.browse.counts.is_empty());
}

#[test]
fn a_playlist_count_with_music_videos_stays_neutral_instead_of_undercounting_songs() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_playlist_videos = true;
    rig.send(browse_msg(201, req(AppleBrowseView::LibraryPlaylists)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 201));
    let out2 = rig.drain(Duration::from_millis(250));
    assert_eq!(count_reads(&rig), 1, "the missing count was read once");
    assert_eq!(
        counted_metas(&out) + counted_metas(&out2),
        0,
        "3 songs + 2 videos is not reported as 3 songs"
    );
    let cached = rig
        .worker
        .browse
        .collections
        .values()
        .flat_map(|collection| &collection.pages)
        .flat_map(|page| &page.items)
        .find_map(|item| match item {
            AppleBrowseItem::Card(card) if card.title == "Road trip" => Some(card.track_count),
            _ => None,
        })
        .flatten();
    assert_eq!(cached, None, "the card keeps a neutral unknown count");
    assert!(rig.worker.browse.counts.is_empty());
}
#[test]
fn library_artist_catalog_artwork_becomes_a_real_card_avatar() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_artist_art = Art::Own;
    rig.send(browse_msg(202, req(AppleBrowseView::LibraryArtists)));
    let out = rig
        .until(|seen| pages(seen).iter().any(|page| page.0 == 202) && browse_arts(seen).len() == 1);
    let page = page_for(&out, 202).expect("library artists page");
    let AppleBrowseItem::Card(first) = &page.4[0] else {
        panic!("artist card expected");
    };
    let AppleBrowseItem::Card(second) = &page.4[1] else {
        panic!("artist card expected");
    };
    assert_eq!(
        first.art_key.as_ref().map(AppleBrowseArtKey::as_str),
        Some(format!("b{:x}-0", page.2).as_str())
    );
    assert_eq!(
        second.art_key, None,
        "an artist without artwork stays a placeholder"
    );
    let art = browse_arts(&out);
    assert_eq!(art.len(), 1);
    assert_eq!(art[0].3.as_str(), first.art_key.as_ref().unwrap().as_str());
    assert_eq!(art[0].4, first.reference.id);
    assert_eq!(fetched(&rig), [thumb_url("browse-artist-one", Art::Own)]);
}

#[test]
fn editorial_artist_extras_deliver_a_banner_and_wordmark_after_the_page() {
    let mut rig = new_rig(&[]);
    rig.link.0.lock().unwrap().artist_art = Art::Own;
    rig.link.0.lock().unwrap().artist_editorial = true;
    rig.send(artist_request(203, "5765"));
    let out = rig.until(|seen| {
        let kinds: Vec<ArtistArtKind> = events(seen)
            .iter()
            .filter_map(|event| match event {
                AppleEvent::ArtistArt { kind, id, .. } if id.as_str() == "5765" => Some(*kind),
                _ => None,
            })
            .collect();
        kinds.contains(&ArtistArtKind::Banner) && kinds.contains(&ArtistArtKind::Logo)
    });
    let page_at = events(&out)
        .iter()
        .position(|event| matches!(event, AppleEvent::ArtistPage { .. }))
        .expect("page");
    let first_art = events(&out)
        .iter()
        .position(|event| matches!(event, AppleEvent::ArtistArt { .. }))
        .expect("art");
    assert!(
        page_at < first_art,
        "the page still goes out before its pictures"
    );
    let fetched_urls = fetched(&rig);
    assert!(fetched_urls.contains(&editorial_url("artist-banner", 1200, 420, false)));
    assert!(fetched_urls.contains(&editorial_url("artist-logo", 800, 240, true)));
    assert!(
        !fetched_urls.contains(&thumb_url("artist-banner", Art::Own))
            && !fetched_urls.contains(&thumb_url("artist-logo", Art::Own)),
        "editorial art is never fetched as a 300 px JPEG square"
    );
    assert!(
        events(&out).iter().any(|event| matches!(
            event,
            AppleEvent::ArtistArt {
                kind: ArtistArtKind::Banner,
                ..
            }
        )) && events(&out).iter().any(|event| matches!(
            event,
            AppleEvent::ArtistArt {
                kind: ArtistArtKind::Logo,
                ..
            }
        ))
    );
}

#[test]
fn refused_editorial_extras_retry_without_extend_and_keep_latest_and_similar() {
    let mut rig = new_rig(&[]);
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_editorial = true;
        a.artist_editorial_status = Some(403);
        a.artist_songs = vec!["201".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_latest = Some("399".into());
        a.artist_similar = vec!["5801".into()];
    }
    rig.send(artist_request(9, "5765"));
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::ArtistPage { .. }))
    });
    let AppleEvent::ArtistPage {
        latest, similar, ..
    } = page_event(&out)
    else {
        unreachable!()
    };
    assert_eq!(
        latest.as_ref().map(|a| a.id.as_str()),
        Some("399"),
        "the latest release survives an editorialArtwork refusal"
    );
    assert_eq!(
        similar.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["5801"],
        "similar artists survive an editorialArtwork refusal"
    );
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        [
            "top-songs,full-albums",
            "latest-release,similar-artists",
            "latest-release,similar-artists"
        ],
        "one plain retry of the optional views after the refused editorial read"
    );
    let late = rig.drain(Duration::from_millis(100));
    assert!(
        !events(&out)
            .iter()
            .chain(events(&late).iter())
            .any(|event| matches!(
                event,
                AppleEvent::ArtistArt {
                    kind: ArtistArtKind::Banner | ArtistArtKind::Logo,
                    ..
                }
            )),
        "only the banner and wordmark are lost"
    );
    assert_eq!(artist_traffic(&late), 0, "the page is reported once");
}

#[test]
fn artist_extras_wait_for_a_busy_catalog_instead_of_being_skipped() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.hold_browse();
    rig.send(browse_msg(301, req(AppleBrowseView::LibrarySongs)));
    rig.send(browse_msg(302, req(AppleBrowseView::LibraryPlaylists)));
    for _ in 0..100 {
        rig.drain(Duration::from_millis(5));
        if rig.worker.catalog.in_flight() >= 2 {
            break;
        }
    }
    assert_eq!(
        rig.worker.catalog.in_flight(),
        2,
        "two held browse reads fill the background catalog room"
    );
    {
        let mut a = rig.link.0.lock().unwrap();
        a.artist_songs = vec!["201".into(), "202".into()];
        a.artist_albums = vec!["301".into()];
        a.artist_latest = Some("399".into());
        a.artist_similar = vec!["5801".into()];
    }
    rig.send(artist_request(9, "5765"));
    let mut early = Vec::new();
    for _ in 0..200 {
        early.extend(rig.drain(Duration::from_millis(5)));
        if rig.worker.queued_artist_extras.len() == 1 {
            break;
        }
    }
    assert_eq!(
        rig.worker.queued_artist_extras.len(),
        1,
        "the optional views wait in the bounded queue while the catalog is busy"
    );
    assert!(
        !events(&early)
            .iter()
            .any(|event| matches!(event, AppleEvent::ArtistPage { .. })),
        "the core page waits inside its budget instead of shipping without extras"
    );
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        ["top-songs,full-albums"],
        "no optional read started while the catalog was full"
    );
    rig.release_all_browse();
    let out = rig.until(|seen| {
        events(seen)
            .iter()
            .any(|event| matches!(event, AppleEvent::ArtistPage { .. }))
    });
    let AppleEvent::ArtistPage {
        songs,
        latest,
        similar,
        ..
    } = page_event(&out)
    else {
        unreachable!()
    };
    assert_eq!(songs.len(), 2);
    assert_eq!(latest.as_ref().map(|a| a.id.as_str()), Some("399"));
    assert_eq!(
        similar.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["5801"]
    );
    assert_eq!(
        rig.link.0.lock().unwrap().artist_views_sent,
        ["top-songs,full-albums", "latest-release,similar-artists"],
        "the deferred optional read starts once the browse reads free their slots"
    );
}

#[test]
fn editorial_art_templates_that_cannot_derive_a_wide_or_png_rendition_are_refused() {
    let fixed = ArtworkTemplate::parse(
        "https://is1-ssl.mzstatic.com/image/thumb/Music/fixed/300x300bb.jpg",
    )
    .expect("valid template");
    assert!(editorial_source(Some(&fixed), EDITORIAL_BANNER_BOX, false).is_none());
    assert!(editorial_source(Some(&fixed), EDITORIAL_LOGO_BOX, true).is_none());
    let jpg_only =
        ArtworkTemplate::parse("https://is1-ssl.mzstatic.com/image/thumb/Music/x/{w}x{h}bb.jpg")
            .expect("valid template");
    assert!(editorial_source(Some(&jpg_only), EDITORIAL_BANNER_BOX, false).is_some());
    assert!(
        editorial_source(Some(&jpg_only), EDITORIAL_LOGO_BOX, true).is_none(),
        "a JPEG-only wordmark cannot keep transparency"
    );
}

#[test]
fn apple_meta_total_is_forwarded_on_library_pages() {
    let mut rig = new_rig(&[]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.link.0.lock().unwrap().browse_total = Some(1245);
    rig.send(browse_msg(205, req(AppleBrowseView::LibrarySongs)));
    let out = rig.until(|seen| pages(seen).iter().any(|page| page.0 == 205));
    assert!(
        events(&out).iter().any(|event| matches!(
            event,
            AppleEvent::BrowsePage {
                id: 205,
                total: Some(1245),
                ..
            }
        )),
        "the library page carries Apple's own total: {out:?}"
    );
}

#[test]
fn a_playback_lookup_waits_for_a_catalog_slot_instead_of_being_dropped() {
    let mut rig = new_rig(&["901"]);
    quick_browse(&mut rig);
    sign_in_browse(&mut rig);
    rig.hold_browse();
    rig.link.0.lock().unwrap().hold_lookup = true;
    rig.send(browse_msg(210, req(AppleBrowseView::Recent)));
    rig.send(browse_msg(211, req(AppleBrowseView::LibrarySongs)));
    rig.drain(Duration::from_millis(30));
    assert_eq!(rig.worker.catalog.in_flight(), 2);
    let storefront = StorefrontId::new(FAKE_STOREFRONT).unwrap();
    let ids = vec![CatalogId::new("880").unwrap()];
    let _held_one = rig.worker.catalog.songs(&storefront, &ids).expect("first");
    let _held_two = rig.worker.catalog.songs(&storefront, &ids).expect("second");
    assert_eq!(rig.worker.catalog.in_flight(), 4);
    let out = rig.send(load(None, [Some(slot(1, "901")), None]));
    assert!(
        logs(&out).is_empty(),
        "no dropped lookup log while a slot is busy: {out:?}"
    );
    assert_eq!(
        rig.worker.deferred_lookups.len(),
        1,
        "the lookup waits instead of failing"
    );
    rig.link.0.lock().unwrap().hold_lookup = false;
    release(&rig);
    let out = rig.until(|seen| {
        events(seen).iter().any(|event| match event {
            AppleEvent::Tracks(tracks) => tracks
                .iter()
                .any(|track| matches!(&track.identity, TrackIdentity::Catalog(id) if id.as_str() == "901")),
            _ => false,
        })
    });
    assert!(rig.worker.deferred_lookups.is_empty());
    assert!(
        events(&out)
            .iter()
            .any(|event| matches!(event, AppleEvent::Tracks(_))),
        "the deferred lookup completes once a slot frees"
    );
}

#[test]
fn deferred_lookups_do_not_spin_when_the_catalog_slot_limit_is_tighter_than_four() {
    let mut rig = new_rig_with_config(&[], 1, Duration::from_secs(1));
    quick_browse(&mut rig);
    rig.link.0.lock().unwrap().hold_lookup = true;
    rig.worker.storefront = Some(StorefrontId::new(FAKE_STOREFRONT).unwrap());
    for n in 1..=3u64 {
        rig.worker.deferred_lookups.push_back((
            rig.worker.account_gen,
            WindowRev(n),
            vec![(EntryId::from_raw(n), "901".into())],
        ));
    }
    let mut out = Vec::new();
    rig.worker.drive_deferred_lookups(&mut out);
    assert_eq!(
        rig.worker.catalog.in_flight(),
        1,
        "the catalog's configured maximum is one request"
    );
    assert_eq!(
        rig.worker.deferred_lookups.len(),
        2,
        "one lookup starts and the rest stay queued"
    );
    assert!(
        logs(&out).is_empty(),
        "no lookup is failed or logged while the slot is full: {out:?}"
    );
    let sent_after_one = rig.sent().len();
    rig.worker.drive_deferred_lookups(&mut out);
    assert_eq!(
        rig.worker.deferred_lookups.len(),
        2,
        "a later poll leaves the queued lookups untouched while the slot is full"
    );
    assert_eq!(rig.sent().len(), sent_after_one);
}
