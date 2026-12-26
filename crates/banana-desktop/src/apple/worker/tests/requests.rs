//! How often Apple Music is asked for something. The page is stood in for here: it follows cursors the way `ui/js/browse` does.

use super::*;

const SONGS: usize = 500;

/// Songs `from..to` of a long list as one page of Apple's, with the link to the rest and the total.
fn long_page(
    path: &str,
    kind: &str,
    page: &banana_apple::protocol::PageRequest,
    all: u32,
) -> Value {
    let end = all.min(page.offset + u32::from(page.limit));
    let data: Vec<Value> = (page.offset..end)
        .map(|n| {
            let id = 1_440_000_000 + n;
            if kind == "songs" {
                song(&id.to_string())
            } else {
                lib_song(&format!("i.n{n}"), "Song", Some(&id.to_string()))
            }
        })
        .collect();
    let mut value = json!({"data": data, "meta": {"total": all}});
    if end < all {
        value["next"] = json!(format!("{path}?offset={end}&limit={}", page.limit));
    }
    value
}

fn song(id: &str) -> Value {
    json!({"id": id, "type": "songs", "attributes": {
        "name": format!("Song {id}"), "artistName": "Artist", "playParams": {"id": id, "kind": "song"}}})
}

fn lib_song(id: &str, name: &str, catalog: Option<&str>) -> Value {
    json!({"id": id, "type": "library-songs", "attributes": {"name": name, "artistName": "Artist",
        "playParams": {"kind": "song", "id": id, "isLibrary": true, "catalogId": catalog}}})
}

/// The songs of the library playlist `p.n<number>`: most are short, some are not, and one is very long.
fn playlist_size(number: u32) -> u32 {
    match number {
        0 => SONGS as u32,
        1 => 1_500,
        2..=4 => 250,
        _ => 60,
    }
}

/// An account with 30 library playlists, 14 shelves on Home, 500 favorites and an album of 14 songs.
fn account(request: &BrowseRequest) -> Option<Value> {
    Some(match request {
        BrowseRequest::LibraryPlaylists(page) => {
            let end = 30.min(page.offset + u32::from(page.limit));
            let data: Vec<Value> = (page.offset..end)
                .map(|n| json!({"id": format!("p.n{n}"), "type": "library-playlists", "attributes": {"name": format!("List {n}")}}))
                .collect();
            let mut value = json!({"data": data, "meta": {"total": 30}});
            if end < 30 {
                value["next"] = json!(format!(
                    "/v1/me/library/playlists?offset={end}&limit={}",
                    page.limit
                ));
            }
            value
        }
        BrowseRequest::LibraryPlaylistTracks { id, page } => {
            let number = id.strip_prefix("p.n")?.parse().ok()?;
            long_page(
                &format!("/v1/me/library/playlists/{id}/tracks"),
                "library-songs",
                page,
                playlist_size(number),
            )
        }
        BrowseRequest::FavoriteTracks(page) => long_page(
            "/v1/me/library/playlists/p.fav/tracks",
            "library-songs",
            page,
            SONGS as u32,
        ),
        BrowseRequest::CatalogAlbumTracks {
            storefront,
            id,
            page,
        } => long_page(
            &format!("/v1/catalog/{storefront}/albums/{id}/tracks"),
            "songs",
            page,
            14,
        ),
        BrowseRequest::Charts { .. } => {
            let data: Vec<Value> = (0..25)
                .map(|n| song(&(1_550_000_000 + n).to_string()))
                .collect();
            json!({"results": {"songs": [{"chart": "most-played", "data": data}]}})
        }
        BrowseRequest::Recommendations(page) => {
            let data: Vec<Value> = (page.offset..page.offset + 2)
                .map(|n| json!({
                    "id": format!("rec.n{n}"), "type": "personal-recommendation",
                    "attributes": {"title": {"stringForDisplay": format!("Shelf {n}"), "contentIds": [format!("{}", 700 + n)]}},
                    "relationships": {"contents": {"data": [
                        {"id": format!("al.{n}"), "type": "albums", "attributes": {"name": "Album", "artistName": "Artist"}}
                    ]}}
                }))
                .collect();
            let next = page.offset + 2;
            json!({"data": data, "next": format!("/v1/me/recommendations?offset={next}&limit=2")})
        }
        _ => return None,
    })
}

struct Count {
    rig: Rig,
    id: u32,
    seen: usize,
}

impl Count {
    fn new(playable: &[&'static str]) -> Self {
        let mut rig = new_rig(playable);
        quick_browse(&mut rig);
        rig.link.0.lock().unwrap().browse_script = Some(account);
        Self {
            rig,
            id: 1_000,
            seen: 0,
        }
    }

    fn asked(&self) -> usize {
        self.rig.sent().len() + self.rig.browse_sent().len()
    }

    /// How much was asked since the last call, once nothing is on its way any more.
    fn since(&mut self) -> usize {
        // Counted in polls: on a slow computer a time goes by with hardly any.
        let mut quiet = 0;
        let mut last = self.asked();
        while quiet < 8 {
            self.rig.drain(Duration::from_millis(10));
            quiet += 1;
            if self.asked() != last || self.rig.worker.catalog.in_flight() > 0 {
                last = self.asked();
                quiet = 0;
            }
        }
        let new = last - self.seen;
        self.seen = last;
        new
    }

    /// Reads a list as the page does: the first page, then at most `pages` in all by its cursor. Returns its items.
    fn read(&mut self, first: AppleBrowseRequest, pages: usize) -> Vec<AppleBrowseItem> {
        let mut request = first.clone();
        let mut items = Vec::new();
        for _ in 0..pages {
            self.id += 1;
            let out = self.rig.browse(self.id, request);
            let page = page_for(&out, self.id).unwrap_or_else(|| panic!("no page: {out:?}"));
            items.extend(page.4);
            let Some(cursor) = page.5 else { break };
            request = AppleBrowseRequest {
                cursor: Some(cursor),
                refresh: false,
                ..first.clone()
            };
        }
        items
    }
}

fn card(items: &[AppleBrowseItem], at: usize) -> ResourceRef {
    match &items[at] {
        AppleBrowseItem::Card(card) => card.reference.clone(),
        AppleBrowseItem::Shelf(shelf) => card(&shelf.items, 0),
        other => panic!("no card: {other:?}"),
    }
}

#[test]
fn nothing_is_asked_twice_and_long_lists_need_few_requests() {
    let mut count = Count::new(&[]);
    count.rig.link.0.lock().unwrap().duo_artists = true;
    sign_in_browse(&mut count.rig);
    let lists = count.read(req(AppleBrowseView::LibraryPlaylists), 8);
    let home = count.read(req(AppleBrowseView::Recommendations), 7);
    let album = AppleBrowseRequest {
        detail: Some(card(&home, 0)),
        ..req(AppleBrowseView::AlbumTracks)
    };
    count.since();
    count.read(album.clone(), 1);
    assert_eq!(count.since(), 2, "an album: its songs and their artists");
    count.read(req(AppleBrowseView::Recommendations), 7);
    count.read(album, 1);
    assert_eq!(count.since(), 0, "back to Home, and the album again");
    let words = AppleBrowseRequest {
        query: Some("night drive".into()),
        ..req(AppleBrowseView::Search)
    };
    count.read(words.clone(), 1);
    assert_eq!(count.since(), 2, "a search");
    count.read(words, 1);
    assert_eq!(count.since(), 0, "the same search again");
    let list = AppleBrowseRequest {
        detail: Some(card(&lists, 0)),
        ..req(AppleBrowseView::PlaylistTracks)
    };
    assert_eq!(count.read(list, 8).len(), 200);
    // In pages of 25 it was 8 reads and 15 lookups of artists.
    let asked = count.since();
    assert!(asked <= 15, "200 songs of a playlist: {asked}");
    let liked = count.read(req(AppleBrowseView::Favorites), 80);
    assert_eq!(liked.len(), SONGS);
    // The artists of the first 200 are known by now. It was 26.
    let asked = count.since();
    assert!(asked <= 23, "500 favorites: {asked}");
}

/// The reads of the playlist's songs so far, as (rows asked for, offset).
fn track_reads(rig: &Rig) -> Vec<(u8, u32)> {
    rig.browse_sent()
        .into_iter()
        .filter(|(kind, ..)| kind == "libraryPlaylistTracks")
        .map(|(_, limit, offset)| (limit, offset))
        .collect()
}

fn playlist(count: &mut Count, at: usize) -> AppleBrowseRequest {
    let lists = count.read(req(AppleBrowseView::LibraryPlaylists), 8);
    count.since();
    count.rig.link.0.lock().unwrap().browse_sent.clear();
    count.seen = count.asked();
    AppleBrowseRequest {
        detail: Some(card(&lists, at)),
        ..req(AppleBrowseView::PlaylistTracks)
    }
}

fn positions(items: &[AppleBrowseItem]) -> Vec<u32> {
    let row = |item: &AppleBrowseItem| match item {
        AppleBrowseItem::Song(row) => row.position,
        other => panic!("no song: {other:?}"),
    };
    items.iter().map(row).collect()
}

#[test]
fn whoever_goes_on_in_a_playlist_gets_the_next_pages_in_one_answer() {
    let mut count = Count::new(&[]);
    sign_in_browse(&mut count.rig);
    let list = playlist(&mut count, 0);
    let first = count.read(list.clone(), 1);
    assert_eq!(first.len(), 25);
    assert_eq!(
        track_reads(&count.rig),
        [(25, 0)],
        "the first page is small"
    );
    let rows = count.read(list.clone(), 8);
    assert_eq!(positions(&rows), (0..200).collect::<Vec<_>>());
    // As many as the list shows, so that no row on screen is pushed out.
    assert_eq!(track_reads(&count.rig), [(25, 0), (100, 25), (75, 125)]);
    let pages = |rig: &Rig| -> Vec<u32> {
        let kept = rig.worker.browse.collections.iter();
        kept.filter(|(key, _)| matches!(key, BrowseCollectionKey::Tracks(_)))
            .flat_map(|(_, list)| list.pages.iter().map(|page| page.offset))
            .collect()
    };
    assert_eq!(pages(&count.rig), [0, 25, 50, 75, 100, 125, 150, 175]);
    // Reading on past them works as before, a page at a time.
    let rows = count.read(list, 10);
    assert_eq!(positions(&rows), (0..250).collect::<Vec<_>>());
    assert_eq!(track_reads(&count.rig)[3..], [(25, 200), (25, 225)]);
}

#[test]
fn a_big_page_the_helper_cannot_carry_is_read_in_small_ones_from_then_on() {
    let mut count = Count::new(&[]);
    sign_in_browse(&mut count.rig);
    let list = playlist(&mut count, 0);
    count
        .rig
        .script_browse([BrowseReply::Ok, BrowseReply::TooLarge]);
    let rows = count.read(list, 4);
    assert_eq!(positions(&rows), (0..100).collect::<Vec<_>>());
    assert_eq!(
        track_reads(&count.rig),
        [(25, 0), (100, 25), (25, 25), (25, 50), (25, 75)]
    );
}

#[test]
fn songs_of_the_next_page_fill_up_a_lookup_of_artists_and_never_cause_one() {
    let mut count = Count::new(&[]);
    count.rig.link.0.lock().unwrap().duo_artists = true;
    sign_in_browse(&mut count.rig);
    let list = playlist(&mut count, 5);
    count.read(list.clone(), 1);
    assert_eq!(count.since(), 3, "the page and two lookups");
    count.read(list.clone(), 2);
    assert_eq!(count.since(), 3, "25 more, with 10 of the next");
    count.read(list, 3);
    assert_eq!(count.since(), 0);
}
