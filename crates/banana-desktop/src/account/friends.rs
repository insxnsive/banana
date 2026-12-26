//! Friends in the app: which friends listen to what right now, the requests that wait, and what the listener does with
//! them. Everything from the site is checked here before the page sees it, and the page draws it as text only. No
//! picture address from the site goes to the page: it gets a face to draw or a local path ([`super::pictures`]).

use serde::Serialize;
use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

/// The site lists at most this many friends.
pub const MAX_FRIENDS: usize = 200;
/// Requests kept for the view; the site has the rest.
pub const MAX_REQUESTS: usize = 50;
/// Friend changes the page may ask for before the site has answered the first.
pub const MAX_OPS: usize = 10;
/// The site answers friends/now at most this often; more often from one device gets 429.
pub const LIST_EVERY: Duration = Duration::from_secs(30);
/// A list read longer ago than this isn't shown: the site itself forgets a song 3 minutes after its last renewal.
pub const LIST_KEPT: Duration = Duration::from_secs(180);
/// Requests and the list of friends while the view shows and the site says when they change ([`Friends::changed`]).
pub const OPEN_EVERY: Duration = Duration::from_secs(300);
/// The same with a site that doesn't say it, or while it refuses to.
pub const ASK_EVERY: Duration = Duration::from_secs(60);
/// The view opened, the window came to the front, or a read failed: they are read again after this long at the earliest.
pub const AGAIN_AFTER: Duration = Duration::from_secs(10);

/// Somebody's picture: as the site names it, and what the page gets of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Picture {
    #[serde(skip)]
    pub site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pic: Option<String>,
}

impl Picture {
    pub fn of(person: Option<&serde_json::Value>) -> Self {
        Self {
            site: super::pictures::of(person),
            pic: None,
        }
    }
}

/// A friend who plays something now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Friend {
    pub handle: String,
    pub name: String,
    #[serde(flatten)]
    pub picture: Picture,
    pub song: FriendSong,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FriendSong {
    /// The site's song id, or none for a song that isn't in its catalog.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub title: String,
    pub artist: String,
}

/// One of all the friends, listening or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Buddy {
    pub handle: String,
    pub name: String,
    #[serde(flatten)]
    pub picture: Picture,
}

/// Someone who asked to be friends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Request {
    pub id: String,
    pub handle: String,
    pub name: String,
    #[serde(flatten)]
    pub picture: Picture,
}

/// What the listener asked for, sent one at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Add(String),
    Remove(String),
    /// The first half of a block: the friends are read again. The site says ok to any username, so without this a friend
    /// who was renamed since the last read would be called blocked and wouldn't be.
    CheckBlock(String),
    /// Also ends the friendship. Undone only on the site.
    Block(String),
}

/// What the page tells the listener after a change, as a toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Note {
    Sent,
    /// Not a username at all. Anyone who is one gets [`Note::Sent`], blocked or not.
    NoOne,
    NewFriend,
    Blocked,
    /// The friends changed since the page drew them: nothing was sent.
    NotBlocked,
    SlowDown,
    TooManyFriends,
    Failed,
}

#[derive(Debug, Default)]
pub struct Friends {
    /// The view shows and the window is visible: only then is the list read.
    pub open: bool,
    pub list: Vec<Friend>,
    /// Every friend, as last read.
    pub all: Vec<Buddy>,
    /// The list was read at least once, so an empty one means nobody listens.
    pub loaded: bool,
    pub etag: Option<String>,
    /// When the list was last read, and whether the last try reached the site.
    pub list_at: Option<Instant>,
    pub offline: bool,
    pub incoming: Vec<Request>,
    /// How many friends there are, so the view can say "No friends yet".
    pub count: Option<usize>,
    /// The friends known so far, to say once that someone new is one.
    pub known: Option<BTreeSet<String>>,
    pub next_list: Option<Instant>,
    pub last_list: Option<Instant>,
    pub next_requests: Option<Instant>,
    pub last_requests: Option<Instant>,
    /// The site's word for the list of friends and the requests as they are now. It changes when they do.
    pub rev: Option<String>,
    pub next_all: Option<Instant>,
    pub last_all: Option<Instant>,
    pub ops: VecDeque<Op>,
    /// The last note, its number and the name it is about, so the page shows each one once.
    pub note: Option<(u32, Note, Option<String>)>,
    notes: u32,
}

/// The friends part of the page's status.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status<'a> {
    loaded: bool,
    /// The last read of the list didn't reach the site.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    offline: bool,
    list: &'a [Friend],
    all: &'a [Buddy],
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<usize>,
    incoming: Vec<&'a Request>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<NoteStatus<'a>>,
}

#[derive(Serialize)]
pub struct NoteStatus<'a> {
    n: u32,
    what: Note,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

/// `last` plus `every`, but not before `now`; `now` when there was no last time.
pub fn after(last: Option<Instant>, every: Duration, now: Instant) -> Instant {
    last.map_or(now, |at| (at + every).max(now))
}

impl Friends {
    /// The answer to a read of the list: the list, unchanged (304), or a failure. After a failure the list stays for
    /// as long as the site would keep its songs, and then goes, so nobody is shown listening long after they stopped.
    pub fn take_now(
        &mut self,
        status: u16,
        value: impl FnOnce() -> serde_json::Value,
        etag: Option<String>,
        now: Instant,
    ) {
        match status {
            200 => {
                self.list = parse_now(&value());
                self.etag = etag;
            }
            304 => {}
            // Asked too often: nothing is wrong with the connection.
            429 => return,
            _ => {
                self.offline = true;
                if self
                    .list_at
                    .is_none_or(|at| now.duration_since(at) >= LIST_KEPT)
                {
                    self.list.clear();
                    self.etag = None;
                }
                return;
            }
        }
        self.loaded = true;
        self.offline = false;
        self.list_at = Some(now);
    }

    pub fn tell(&mut self, note: Note, name: Option<String>) {
        self.notes = self.notes.wrapping_add(1);
        self.note = Some((self.notes, note, name));
    }

    /// The view opened or closed, or the window came to the front while it shows. All of it is read at once, but what
    /// plays now not more often than the site lets it, and the rest not within [`AGAIN_AFTER`].
    pub fn set_open(&mut self, on: bool, now: Instant) {
        if on {
            let sooner = |next: Option<Instant>, at: Instant| Some(next.map_or(at, |n| n.min(at)));
            self.next_list = sooner(self.next_list, after(self.last_list, LIST_EVERY, now));
            self.next_requests = sooner(
                self.next_requests,
                after(self.last_requests, AGAIN_AFTER, now),
            );
            self.next_all = sooner(self.next_all, after(self.last_all, AGAIN_AFTER, now));
        } else {
            self.next_list = None;
            self.next_all = None;
        }
        self.open = on;
    }

    /// The site says with each "open" signal how the list of friends and the requests are now. Different from before, they
    /// are read: the requests also while the view is closed, for the mark on its button.
    pub fn changed(&mut self, body: &serde_json::Value, now: Instant) {
        let rev = body
            .get("friends")
            .and_then(serde_json::Value::as_str)
            .filter(|r| (1..=64).contains(&r.len()) && r.bytes().all(|b| b.is_ascii_graphic()));
        if rev.is_some() && rev != self.rev.as_deref() {
            self.next_requests = Some(now);
            self.next_all = self.open.then_some(now);
        }
        self.rev = rev.map(str::to_owned);
    }

    /// How long until a list is read again after an answer to it.
    pub fn next_read(&self, status: u16) -> Duration {
        match (status, &self.rev) {
            (200, Some(_)) => OPEN_EVERY,
            (200, None) => ASK_EVERY,
            // The change it was read for would be missed.
            _ => 3 * AGAIN_AFTER,
        }
    }

    /// The list of friends (`GET /me/friends`): only how many there are and who, to tell of a new one.
    pub fn take_all(&mut self, value: &serde_json::Value) {
        let all = parse_all(value);
        let handles: BTreeSet<String> = all.iter().map(|f| f.handle.clone()).collect();
        let new = self.known.as_ref().and_then(|known| {
            all.iter()
                .find(|f| !known.contains(&f.handle))
                .map(|f| f.name.clone())
        });
        if let Some(name) = new {
            self.tell(Note::NewFriend, Some(name));
        }
        self.count = Some(all.len());
        self.known = Some(handles);
        self.all = all;
    }

    /// Somebody who is no friend any more, until the site's own list is read again.
    pub fn gone(&mut self, handle: &str, now: Instant) {
        self.list.retain(|f| f.handle != handle);
        self.all.retain(|f| f.handle != handle);
        if let Some(known) = &mut self.known {
            known.remove(handle);
        }
        self.count = self.count.map(|n| n.saturating_sub(1));
        self.etag = None;
        self.next_all = self.open.then_some(now);
    }

    /// The name of a friend, or the handle when the lists don't have them.
    pub fn name_of(&self, handle: &str) -> String {
        self.all
            .iter()
            .map(|f| (&f.handle, &f.name))
            .chain(self.list.iter().map(|f| (&f.handle, &f.name)))
            .find(|(h, _)| *h == handle)
            .map_or_else(|| handle.to_owned(), |(_, name)| name.clone())
    }

    pub fn status<'a>(&'a self, hidden: &[String]) -> Status<'a> {
        Status {
            loaded: self.loaded,
            offline: self.offline,
            list: &self.list,
            all: &self.all,
            count: self.count,
            incoming: self
                .incoming
                .iter()
                .filter(|r| !hidden.contains(&r.id))
                .collect(),
            note: self.note.as_ref().map(|(n, what, name)| NoteStatus {
                n: *n,
                what: *what,
                name: name.as_deref(),
            }),
        }
    }
}

/// A handle as the site makes them: 2 to 20 of `a-z 0-9 _ -`. Typed text is lowercased first.
pub fn handle(text: &str) -> Option<String> {
    let text = text.trim().trim_start_matches('@').to_ascii_lowercase();
    ((2..=20).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-'))
    .then_some(text)
}

/// Exactly a handle, as the page got it from the host: nothing to clean.
pub fn exact_handle(text: &str) -> bool {
    handle(text).is_some_and(|h| h == text)
}

/// A request's id from the site: 1 to 64 plain characters.
pub fn request_id(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Text from the site for the page: control characters go, and it's cut to `max` characters.
pub fn text_of(value: Option<&serde_json::Value>, max: usize) -> Option<String> {
    let text: String = value?
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect();
    let text = text.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

fn checked_handle(value: &serde_json::Value) -> Option<String> {
    value
        .get("handle")
        .and_then(serde_json::Value::as_str)
        .filter(|h| exact_handle(h))
        .map(str::to_owned)
}

/// `GET /me/friends/now`, checked: at most [`MAX_FRIENDS`], each with a handle, a name and a song.
pub fn parse_now(value: &serde_json::Value) -> Vec<Friend> {
    value
        .get("friends")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let handle = checked_handle(f)?;
            let song = f.get("song")?;
            Some(Friend {
                name: text_of(f.get("name"), 80).unwrap_or_else(|| handle.clone()),
                handle,
                picture: Picture::of(Some(f)),
                song: FriendSong {
                    id: song
                        .get("id")
                        .and_then(serde_json::Value::as_str)
                        .filter(|id| super::site_id(id))
                        .map(str::to_owned),
                    title: text_of(song.get("title"), 200)?,
                    artist: text_of(song.get("artist"), 200)?,
                },
            })
        })
        .take(MAX_FRIENDS)
        .collect()
}

/// `GET /me/friends`: each friend's handle, name and picture, checked.
pub fn parse_all(value: &serde_json::Value) -> Vec<Buddy> {
    value
        .get("friends")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let handle = checked_handle(f)?;
            Some(Buddy {
                name: text_of(f.get("name"), 80).unwrap_or_else(|| handle.clone()),
                handle,
                picture: Picture::of(Some(f)),
            })
        })
        .take(MAX_FRIENDS)
        .collect()
}

/// `GET /me/friends/requests`, the incoming ones, checked.
pub fn parse_requests(value: &serde_json::Value) -> Vec<Request> {
    value
        .get("incoming")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let id = r
                .get("id")
                .and_then(serde_json::Value::as_str)
                .filter(|id| request_id(id))?
                .to_owned();
            let handle = checked_handle(r)?;
            Some(Request {
                id,
                name: text_of(r.get("name"), 80).unwrap_or_else(|| handle.clone()),
                handle,
                picture: Picture::of(Some(r)),
            })
        })
        .take(MAX_REQUESTS)
        .collect()
}

/// The note for an answer to a friend change that didn't go through.
pub fn note_for(status: u16, body: &str) -> Note {
    let value: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let reason = value.get("reason").and_then(serde_json::Value::as_str);
    match (status, reason) {
        (429, _) => Note::SlowDown,
        (409, Some("tooManyFriends")) => Note::TooManyFriends,
        _ => Note::Failed,
    }
}
