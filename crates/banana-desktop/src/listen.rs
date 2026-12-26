//! Listen together (the `listen-together` feature, in every public build since 0.2.0).
//!
//! The core thread owns one [`Listen`]. As host it tells the guest which song plays and where; as guest it finds the same
//! song among its own files, or for a Spotify, SoundCloud or Apple Music song through its own account, and keeps its player with the
//! host's: it loads, plays, pauses and seeks through the router like a listener would. The network, pairing and the decisions live in `banana-listen`.
//!
//! The page talks to it with its own small frames (`listenTogether`), handled here and never by the router, and hears
//! back through `window.__bananaListen`. Its panel is [`PANEL_SCRIPT`], injected only in these builds.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use banana_audio::PathResolver as _;
use banana_core::ids::{CatalogId, EntryId, LocalId, TrackIdentity};
use banana_core::queue::{Origin, RepeatMode};
use banana_core::session::{Command, QueueSnapshot};
use banana_core::track::TrackMeta;
use banana_host::{AppleListenFound, Router};
use banana_ipc::{Inbound, Outbound};
use banana_listen::clock::{Action, Follower, HostState, Learned, LocalState, Offset, Tuning};
use banana_listen::code::Code;
use banana_listen::matching::{Candidate, Found, best_match, names_its_artist, pick_recording};
use banana_listen::net::{self, End, Event};
use banana_listen::relay;
use banana_listen::wire::{
    self, Person, QueueSong, Refused, Repeat, Service, ServiceSong, Song, ToGuest, ToHost, Who,
};
use serde::{Deserialize, Serialize};

use crate::addons::Looked;
use crate::core_thread::CoreMsg;
use crate::diag_log::DiagLog;

mod internet;
mod party;

use party::{Gone, Party};

/// The panel and its styles, run in the main page next to the bridge.
pub const PANEL_SCRIPT: &str = include_str!("../assets/listen/panel.js");

/// While a session is open the core loop looks at both players this often.
const STEP: Duration = Duration::from_millis(50);
/// The same link again within this counts once.
const LINK_REPEAT: Duration = Duration::from_secs(1);
/// Over the internet two states are at least this far apart.
const INTERNET_STATE_GAP: Duration = Duration::from_millis(100);
/// The host repeats where it is this often, even when nothing changed.
const STATE_EVERY: Duration = Duration::from_secs(1);
/// A host position further than this from where the last message put it is news (a seek, a stall).
const JUMP_MS: i64 = 15;
/// Pings: quickly at first to learn the clock, then now and then to follow it.
const FIRST_PINGS: u32 = 8;
const PING_FIRST: Duration = Duration::from_millis(250);
const PING_EVERY: Duration = Duration::from_secs(2);
/// The guest's own copy may end a little earlier: it does not start the song again in its last seconds.
const END_SLACK_MS: i64 = 2_000;
/// A guest's copy that stands at its end starts again only when the host went this far back in the song.
const BACK_FROM_END_MS: i64 = 15_000;

/// Whether the guest leaves its copy alone at the end of the song: the host is in its last seconds and the guest's copy
/// isn't playing, or the copy already ended. A Play on a copy that ended starts it again from the beginning, so a copy
/// that ended sooner than the host's song (another version, a few seconds ahead) would play the same song again and again.
fn leave_at_end(expected: i64, duration_ms: Option<u32>, local: &LocalState) -> bool {
    let Some(ms) = duration_ms.map(i64::from) else {
        return false;
    };
    let host_ending = expected > ms - END_SLACK_MS;
    let copy_ended = local.on_song && !local.playing && i64::from(local.pos_ms) > ms - END_SLACK_MS;
    (host_ending && (!local.on_song || !local.playing))
        || (copy_ended && expected > ms - BACK_FROM_END_MS)
}
/// The guest looks a song up at most this often, and tells the host whether it has it once the song held this long.
const MATCH_EVERY: Duration = Duration::from_secs(1);
/// A Spotify or SoundCloud lookup that failed for a passing reason is tried this many times in all, this far apart.
const LOOKUP_TRIES: u8 = 3;
const LOOKUP_AGAIN: Duration = Duration::from_secs(5);
/// A host's song is first looked up once it stayed [`LOOKUP_SOON`], while fewer than [`LOOKUP_SOON_CAP`] lookups went out
/// in the last [`LOOKUP_WINDOW`], so the guest's sound starts soon. After that only once it stayed [`LOOKUP_AFTER`].
/// At most [`LOOKUP_CAP`] lookups go out in any [`LOOKUP_WINDOW`], tries again included, so a host that changes songs
/// every second can't make the guest's account ask its service all session long.
const LOOKUP_SOON: Duration = Duration::from_secs(1);
const LOOKUP_SOON_CAP: usize = 5;
const LOOKUP_AFTER: Duration = Duration::from_secs(5);
const LOOKUP_CAP: usize = 10;
const LOOKUP_WINDOW: Duration = Duration::from_secs(60);
/// A lookup that brought no answer in this long counts as failed in passing.
const LOOKUP_WAIT: Duration = Duration::from_secs(20);
/// After a slow-down from the service no lookup goes out for this long. The add-on supervisor holds Home's reads of it as
/// long, whichever read got the slow-down. Each further slow-down in one session rests twice as long, up to
/// [`LOOKUP_REST_MAX`], so a host that keeps bringing it back gets about one an hour.
const LOOKUP_REST: Duration = Duration::from_secs(5 * 60);
const LOOKUP_REST_MAX: Duration = Duration::from_secs(60 * 60);
/// When the host's service can't play the song, the guest's other services that are on are searched in this order: the
/// catalogues with ISRCs first, SoundCloud's mostly uploads last.
const ACROSS: [Service; 3] = [Service::Apple, Service::Spotify, Service::Soundcloud];
/// At most this many services are asked for one song, the host's own included.
const MAX_SERVICES: u8 = 2;
/// At most this many requests reach the guest's services in any [`LOOKUP_WINDOW`], tries again included.
const REQUEST_CAP: u32 = 20;
/// The longest search text: Spotify's add-on takes at most 120 bytes.
const MAX_TERM_BYTES: usize = 120;

/// The most requests one service gets in a [`LOOKUP_WINDOW`] (Security, 25 Dec).
fn service_cap(service: Service) -> u32 {
    match service {
        Service::Apple => 20,
        Service::Spotify | Service::Soundcloud => 10,
    }
}

/// The requests one lookup of a song by its id can cost: Apple reads the song, then its other versions.
fn lookup_cost(service: Service) -> u32 {
    match service {
        Service::Apple => 2,
        Service::Spotify | Service::Soundcloud => 1,
    }
}

/// The requests one find can cost: Apple reads the ISRC, then searches; Spotify searches, then reads the top results'
/// ISRCs in one batch.
fn find_cost(service: Service) -> u32 {
    match service {
        Service::Apple | Service::Spotify => 2,
        Service::Soundcloud => 1,
    }
}

/// The search for the host's song on another service: the main artist and the title from the wire, nothing else.
fn search_term(song: &Song) -> String {
    // A SoundCloud upload often names the artist in its title and a label or a channel as the uploader.
    let uploaded = song
        .service
        .as_ref()
        .is_some_and(|service| service.source == Service::Soundcloud);
    if uploaded && names_its_artist(&song.title) {
        return cut_term(song.title.trim().to_owned());
    }
    let artist = song
        .artist
        .split([',', '&', ';', '/'])
        .next()
        .unwrap_or_default();
    // ASCII lower case keeps every byte where it was, so the cut found in it is a place in `artist` (the cut words are ASCII).
    let lower = artist.to_ascii_lowercase();
    let artist = [" feat.", " feat ", " ft.", " featuring ", " x ", " with "]
        .iter()
        .filter_map(|cut| lower.find(cut))
        .min()
        .map_or(artist, |at| &artist[..at]);
    cut_term(format!("{} {}", artist.trim(), song.title.trim()))
}

fn cut_term(mut term: String) -> String {
    if term.len() > MAX_TERM_BYTES {
        let mut end = MAX_TERM_BYTES;
        while !term.is_char_boundary(end) {
            end -= 1;
        }
        term.truncate(end);
    }
    term.trim().to_owned()
}

/// What the guest asks one of its own services for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// The host's song on the host's own service, by its id there.
    Song {
        lookup: u32,
        source: &'static str,
        id: String,
    },
    /// The host's song on another service: by its ISRC where that service finds songs by one, or a search for its main
    /// artist and title. Listen picks the same recording among what comes back.
    Find {
        lookup: u32,
        source: &'static str,
        isrc: Option<String>,
        term: String,
    },
}

/// The file the measurements go to, when `BANANA_LISTEN_MEASURE` is set.
const MEASURE_FILE: &str = "listen-measure.csv";

#[derive(Debug)]
pub enum ListenMsg {
    Page(PageRequest),
    /// An event of session number `.0`. A session that was ended may still send one, seconds later over the internet:
    /// only the current session's count.
    /// The second number is the guest's room in the host's [`Party`].
    Host(u32, u8, Event<ToHost>),
    Guest(u32, Event<ToGuest>),
    /// A `banana-music://listen/…` link Windows gave Banana, at start or from a later start. It only fills the join
    /// field; joining waits for the listener's click.
    Link(String),
}

#[derive(Debug, PartialEq)]
pub enum PageRequest {
    /// A session on this network, or over the internet through Banana's server.
    Host {
        internet: bool,
    },
    /// A code: `ABC-DEF` on this network, `ROOM-SECRET` over the internet.
    Join(String),
    Leave,
    Status,
    /// A code for one more person while the Mash runs: the host's own, or a guest's when the host lets everybody.
    More,
    /// The guest leaves its own song and goes back to the host's.
    Sync,
    /// The host's rules: who may add songs, who may ask for a code. Either may be left as it is.
    Rules {
        add: Option<Who>,
        invite: Option<Who>,
    },
    /// One song of a guest's Add to queue, for the host's queue. `follows`: the next song of the same press comes right
    /// after it. `left`: with the last one, how many songs of the press the page left out as too many.
    /// `local`: which song of this PC it is. That stays here: a song named after its file goes nowhere.
    Add {
        song: Box<Song>,
        local: Option<LocalId>,
        follows: bool,
        left: u32,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    v: u16,
    id: u32,
    sender: String,
    op: String,
    payload: Payload,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    #[serde(rename = "do")]
    what: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    over: Option<String>,
    #[serde(default)]
    add: Option<String>,
    #[serde(default)]
    invite: Option<String>,
    #[serde(default)]
    song: Option<Song>,
    #[serde(default)]
    local: Option<String>,
    #[serde(default)]
    follows: bool,
    #[serde(default)]
    left: u32,
}

/// The page's listen together frame in `body`, if it is one.
pub fn page_request(body: &str) -> Option<PageRequest> {
    // A guest's song for the host's queue may hold three long names; everything else is short.
    if body.len() > wire::MAX_FRAME || !body.contains("\"listenTogether\"") {
        return None;
    }
    let envelope: Envelope = serde_json::from_str(body).ok()?;
    if envelope.v != 1
        || envelope.id == 0
        || envelope.sender != "ui"
        || envelope.op != "listenTogether"
    {
        return None;
    }
    let Payload {
        what,
        code,
        over,
        add,
        invite,
        song,
        local,
        follows,
        left,
    } = envelope.payload;
    if what != "add" && (body.len() > 512 || local.is_some() || follows || left > 0) {
        return None;
    }
    let who = |text: Option<String>| match text.as_deref() {
        None => Some(None),
        Some("host") => Some(Some(Who::Host)),
        Some("all") => Some(Some(Who::All)),
        Some(_) => None,
    };
    if what == "rules" {
        return match (code, over, who(add), who(invite), song) {
            (None, None, Some(add), Some(invite), None) if add.is_some() || invite.is_some() => {
                Some(PageRequest::Rules { add, invite })
            }
            _ => None,
        };
    }
    if add.is_some() || invite.is_some() {
        return None;
    }
    if what == "add" {
        let (None, None, Some(song)) = (code, over, song) else {
            return None;
        };
        // The same checks as a song from the other side.
        let bytes = serde_json::to_vec(&ToHost::Add { ask: 0, song }).ok()?;
        let ToHost::Add { song, .. } = wire::decode_to_host(&bytes).ok()? else {
            return None;
        };
        let local = match local {
            Some(id) if song.service.is_none() => Some(LocalId::parse(&id).ok()?),
            Some(_) => return None,
            None => None,
        };
        // Only the last song of a press says what was left out.
        return (!follows || left == 0).then(|| PageRequest::Add {
            song: Box::new(song),
            local,
            follows,
            left,
        });
    }
    if song.is_some() {
        return None;
    }
    match (what.as_str(), code, over.as_deref()) {
        ("more", None, None) => Some(PageRequest::More),
        ("sync", None, None) => Some(PageRequest::Sync),
        ("host", None, None) => Some(PageRequest::Host { internet: false }),
        ("host", None, Some("internet")) => Some(PageRequest::Host { internet: true }),
        ("join", Some(code), None) => Some(PageRequest::Join(code)),
        ("leave", None, None) => Some(PageRequest::Leave),
        ("status", None, None) => Some(PageRequest::Status),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct Can {
    /// A code for one more person may be had now.
    invite: bool,
    /// This side's Add to queue goes to the host's queue now.
    add: bool,
}

/// What became of the guest's last Add to queue, once the host answered for every song of it. `n` counts these
/// answers in this Mash. The host's queue has `taken` of the `of` songs. `why` is there when all the others stayed out
/// for one reason: `hostOnly`, `notFound` or `tooMany`, or `untitled` (named after its file) or `unshared`, which this
/// side found itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct AddAnswer {
    n: u32,
    of: u32,
    taken: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<&'static str>,
}

fn refused_name(refused: Refused) -> &'static str {
    match refused {
        Refused::HostOnly => "hostOnly",
        Refused::NotFound => "notFound",
        Refused::TooMany => "tooMany",
    }
}

/// The host's rules for the page: `host` or `all`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
struct Rules {
    add: &'static str,
    invite: &'static str,
}

fn who_name(who: Who) -> &'static str {
    match who {
        Who::Host => "host",
        Who::All => "all",
    }
}

/// Somebody in the Mash as the page draws them: `pic` is what the page may load, or missing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct PagePerson {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pic: Option<String>,
    host: bool,
    me: bool,
}

impl Leading {
    /// Who the guests hear may invite. Once guests used up their rooms it is the host alone, and no guest is offered a
    /// code it can't get.
    fn who_invites(&self) -> Who {
        if self.party.guests_may_ask() {
            self.invite
        } else {
            Who::Host
        }
    }

    /// Everybody in the Mash, for the guest of room `id`.
    fn send_people(&mut self, host: &Person, id: u8) {
        let people = self
            .party
            .people(host, Some(id))
            .into_iter()
            .map(|(person, you)| Person { you, ..person })
            .collect();
        self.party.send_to(id, &ToGuest::People { people });
    }

    /// The code `code` for a guest who asked. The people go first: a guest takes somebody new in the list for the one who
    /// used its code, so a list that is still held back would clear this new one from its screen.
    fn send_code(&mut self, host: &Person, id: u8, code: String) {
        self.send_people(host, id);
        self.party.send_to(id, &ToGuest::Code { code });
    }

    /// The code guest `id` shows lets nobody in any more. There is no message for that, and Banana 0.2.2 refuses an empty
    /// code, but every guest forgets its code when only the host may invite. The rule as it is follows at once.
    fn take_code_back(&mut self, id: u8) {
        let Some(ToGuest::Rules { repeat, .. }) = self.share.rules else {
            return;
        };
        let (add, now) = (self.add, self.who_invites());
        let back_on = (now == Who::All).then_some(Who::All);
        for invite in [Who::Host].into_iter().chain(back_on) {
            let rules = ToGuest::Rules {
                add,
                invite,
                repeat,
            };
            self.party.send_to(id, &rules);
        }
    }
}

/// The host as the guests see it: its own name, or "Host".
fn host_person(me: &Option<(String, Option<String>, Option<String>)>) -> Person {
    let (name, handle, pic) = me
        .as_ref()
        .map_or(("Host", None, None), |(name, handle, pic)| {
            (name.as_str(), handle.as_deref(), pic.as_deref())
        });
    Person::bounded(0, name, handle, pic, true)
        .or_else(|| Person::bounded(0, "Host", None, None, true))
        .unwrap_or(Person {
            id: "p0".into(),
            name: "Host".into(),
            handle: None,
            pic: None,
            host: true,
            you: false,
        })
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    /// `off`, `waiting` (host with a code), `joining`, `together` or `ended`.
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    /// The host: guests in the session now, counted from the paired, open links.
    #[serde(skip_serializing_if = "Option::is_none")]
    connected: Option<u8>,
    /// While the Mash runs: the code of the room that waits for one more person.
    #[serde(skip_serializing_if = "Option::is_none")]
    more: Option<String>,
    /// What this side may do now.
    #[serde(skip_serializing_if = "Option::is_none")]
    can: Option<Can>,
    /// Who may add songs and who may ask for a code for one more person.
    #[serde(skip_serializing_if = "Option::is_none")]
    rules: Option<Rules>,
    /// Everybody in the Mash, the host first.
    #[serde(skip_serializing_if = "Option::is_none")]
    people: Option<Vec<PagePerson>>,
    /// Wrong codes the host still takes.
    #[serde(skip_serializing_if = "Option::is_none")]
    left: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    artist: Option<String>,
    /// The guest lacks the song (the host hears it from the guest).
    missing: bool,
    /// The host plays something this step does not share (another service).
    unshared: bool,
    /// The host's song is from this PC and has no title of its own, so it isn't shared.
    untitled: bool,
    /// Why the guest can't play the song, when it is known: `noService`, `signedOut`, `notHere`, `tooMany`, `slowDown`
    /// or `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<&'static str>,
    /// The service of the song, when it plays from one: `spotify` or `soundcloud`.
    #[serde(skip_serializing_if = "Option::is_none")]
    service: Option<&'static str>,
    /// How far apart the players were last, in ms (positive: guest ahead).
    #[serde(skip_serializing_if = "Option::is_none")]
    off_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    /// This build can open a session over the internet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    internet: bool,
    /// The session runs through Banana's server.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    over_internet: bool,
    /// A code a link brought, for the join field, with its number so the page fills it once.
    #[serde(skip_serializing_if = "Option::is_none")]
    offer: Option<Offer>,
    /// The guest: the host's songs up next, at most 50.
    #[serde(skip_serializing_if = "Option::is_none")]
    queue: Option<Vec<QueueItem>>,
    /// The guest: the host's Repeat, `off`, `one` or `all`.
    #[serde(skip_serializing_if = "Option::is_none")]
    host_repeat: Option<&'static str>,
    /// The guest: what became of its last songs for the host's queue.
    #[serde(skip_serializing_if = "Option::is_none")]
    added: Option<AddAnswer>,
    /// The guest plays a song of its own: `title` and `artist` are that song's.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    own: bool,
    /// The song the host plays meanwhile.
    #[serde(skip_serializing_if = "Option::is_none")]
    host_song: Option<HostSong>,
}

/// The host's song beside the guest's own one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct HostSong {
    title: String,
    artist: String,
    /// This side's copy, when it is a file on this PC: the page finds the cover by it.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct Offer {
    n: u32,
    code: String,
}

/// A song of the host's queue on the guest's screen. `by` names the person who added it, as `p<n>` in the people list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct QueueItem {
    id: String,
    title: String,
    artist: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<String>,
}

/// The host looks at its queue this often while guests are in.
const QUEUE_EVERY: Duration = Duration::from_secs(1);
/// One part of the queue goes at most this often, so that the queue and the states together stay well under the server's
/// 20 messages a second.
const QUEUE_PART_GAP: Duration = Duration::from_millis(250);
/// The list of people goes at most this often. A guest that changes its name without end must leave room for the queue and
/// the states in the 8 MiB an hour that the server allows each guest's connection.
const PEOPLE_GAP: Duration = Duration::from_secs(5);
/// Changed queues take at most this much of a guest's connection: the server allows 8 MiB an hour, about 2,300 bytes a second.
const QUEUE_BYTES_A_SECOND: usize = 1000;

/// What the host told its guests about its queue and rules.
#[derive(Default)]
struct Share {
    rev: u32,
    /// The queue as last sent, and when the queue was last looked at.
    sent: Option<Vec<QueueSong>>,
    looked: Option<Instant>,
    /// Parts still to go, and when the last one went.
    out: VecDeque<ToGuest>,
    part_at: Option<Instant>,
    /// Parts for one guest each, who came in after the queue had gone to the others.
    welcome: VecDeque<(u8, ToGuest)>,
    rules: Option<ToGuest>,
    /// No changed queue goes before this: see [`QUEUE_BYTES_A_SECOND`].
    quiet_until: Option<Instant>,
    /// Songs guests added lately, by room, for [`ADDS_PER_GUEST`].
    adds: VecDeque<(u8, Instant)>,
}

/// A guest adds at most this many songs in [`ADDS_WINDOW`].
const ADDS_PER_GUEST: usize = 10;
const ADDS_WINDOW: Duration = Duration::from_secs(60);

impl Share {
    /// Whether guest `room` may add one more song now; counts it if so.
    fn room_to_add(&mut self, room: u8, now: Instant) -> bool {
        self.adds
            .retain(|(_, at)| now.saturating_duration_since(*at) < ADDS_WINDOW);
        let mine = self.adds.iter().filter(|(by, _)| *by == room).count();
        if mine >= ADDS_PER_GUEST {
            return false;
        }
        self.adds.push_back((room, now));
        true
    }
}

/// The song a guest asked for, as the host plays it: from its service by its id, or the host's own copy of a song from a
/// PC. `None` when the host has no way to play it.
fn added_track(router: &Router, song: &Song) -> Option<TrackMeta> {
    let identity = match &song.service {
        Some(service) => match service.source {
            Service::Spotify => TrackIdentity::Addon(
                banana_core::ids::AddonTrackRef::new("spotify", &service.id).ok()?,
            ),
            Service::Soundcloud => TrackIdentity::SoundCloud(
                banana_core::soundcloud::Permalink::parse(&service.id).ok()?,
            ),
            Service::Apple => TrackIdentity::Catalog(CatalogId::new(&service.id).ok()?),
        },
        None => {
            return best_match(
                song,
                router.local_songs().map(|track| {
                    (
                        track,
                        Candidate {
                            title: track.title.as_str(),
                            artist: track.artist.as_str(),
                            album: track.album.as_ref().map(|album| album.as_str()),
                            duration_ms: track.duration_ms,
                        },
                    )
                }),
            )
            .cloned();
        }
    };
    Some(TrackMeta {
        identity,
        library_id: None,
        title: song.title.clone().into(),
        artist: song.artist.clone().into(),
        album: song.album.clone().map(Into::into),
        duration_ms: song.duration_ms,
    })
}

impl Share {
    /// Everything is news to the guest of `room`, who just came in. With `others` there, only this guest gets the queue
    /// they have: each guest's connection has its own part of the server's limit, and people who come and go must not use
    /// up the part of those who stay.
    fn welcome(&mut self, room: u8, others: bool) {
        self.looked = None;
        self.rules = None;
        if !others {
            self.sent = None;
            self.quiet_until = None;
            self.out.clear();
            self.welcome.clear();
        } else if let Some(queue) = &self.sent {
            let parts = wire::queue_parts(self.rev, queue);
            self.welcome
                .extend(parts.into_iter().map(|part| (room, part)));
        }
    }

    /// The queue `queue` as it is now: queued in parts when it changed. After a long one the next change waits, and the
    /// changes made meanwhile go together.
    fn queue(&mut self, queue: Vec<QueueSong>, now: Instant) {
        if self.sent.as_ref() == Some(&queue) || self.quiet_until.is_some_and(|until| now < until) {
            return;
        }
        self.rev = self.rev.wrapping_add(1);
        // A newer queue replaces parts of an older one that haven't gone yet.
        self.out = wire::queue_parts(self.rev, &queue).into();
        let bytes: usize = self
            .out
            .iter()
            .map(|part| serde_json::to_vec(part).map_or(0, |json| json.len()))
            .sum();
        // Sealed and written as text, a message is a third longer.
        let ms = bytes * 4 / 3 * 1000 / QUEUE_BYTES_A_SECOND;
        self.quiet_until = Some(now + Duration::from_millis(u64::try_from(ms).unwrap_or(u64::MAX)));
        self.sent = Some(queue);
    }

    /// The next part, when its time has come, and the room it is for, or `None` for everybody. A new guest's parts go
    /// first, so that an older queue never follows a newer one.
    fn next_part(&mut self, now: Instant) -> Option<(Option<u8>, ToGuest)> {
        if self
            .part_at
            .is_some_and(|at| now.saturating_duration_since(at) < QUEUE_PART_GAP)
        {
            return None;
        }
        let part = match self.welcome.pop_front() {
            Some((room, part)) => (Some(room), part),
            None => (None, self.out.pop_front()?),
        };
        self.part_at = Some(now);
        Some(part)
    }
}

/// What the guest heard of the host's queue and rules.
#[derive(Default)]
struct Heard {
    rev: Option<u32>,
    queue: Vec<Option<QueueSong>>,
    repeat: Option<Repeat>,
    adds: OwnAdds,
}

/// The songs this guest asked to add to the host's queue. The answers of one press are told to the page together: they come
/// one by one, and the page would hear only the last one of those that come at once.
#[derive(Default)]
struct OwnAdds {
    /// The songs that went to the host in this Mash, and the ones it hasn't answered yet, in whatever order it does.
    asked: u32,
    waiting: BTreeSet<u32>,
    /// More songs of the same press are on their way from the page.
    open: bool,
    /// Since the last answer for the page: the songs, how many the host took, and why not the others.
    of: u32,
    taken: u32,
    refused: Vec<&'static str>,
    answer: Option<AddAnswer>,
}

impl OwnAdds {
    /// One more song from the page, and `left` that it left out as too many.
    fn song(&mut self, follows: bool, left: u32) {
        self.open = follows;
        self.of = self.of.saturating_add(1).saturating_add(left);
        if left > 0 {
            self.not_taken(refused_name(Refused::TooMany));
        }
    }

    /// It goes to the host: its number there.
    fn ask(&mut self) -> u32 {
        self.asked = self.asked.wrapping_add(1);
        self.waiting.insert(self.asked);
        self.asked
    }

    /// What goes to the host for this song. `None` when it stays here: by the host's rule, or because the host's side
    /// wouldn't share such a song either, see [`share_song`].
    fn goes(
        &mut self,
        song: Song,
        local: Option<LocalId>,
        allowed: bool,
        own: &OwnTitle,
    ) -> Option<ToHost> {
        let why = if !allowed {
            refused_name(Refused::HostOnly)
        } else {
            match local {
                Some(id) if !own(&id, &song.title) => "untitled",
                None if song.service.is_none() => "unshared",
                _ => {
                    return Some(ToHost::Add {
                        ask: self.ask(),
                        song,
                    });
                }
            }
        };
        self.stays(why);
        None
    }

    /// It stays here: nothing goes out.
    fn stays(&mut self, why: &'static str) {
        self.not_taken(why);
        self.settle();
    }

    fn not_taken(&mut self, why: &'static str) {
        if !self.refused.contains(&why) {
            self.refused.push(why);
        }
    }

    /// The host's answer to song `ask`. It answers in order, so one that comes late or twice counts for nothing.
    fn answered(&mut self, ask: u32, refused: Option<Refused>) {
        if !self.waiting.remove(&ask) {
            return;
        }
        match refused {
            None => self.taken += 1,
            Some(why) => self.not_taken(refused_name(why)),
        }
        self.settle();
    }

    /// The answer for the page, once nothing of the press is out any more.
    fn settle(&mut self) {
        if self.open || !self.waiting.is_empty() {
            return;
        }
        self.answer = Some(AddAnswer {
            n: self.answer.map_or(1, |last| last.n.wrapping_add(1)),
            of: self.of,
            taken: self.taken,
            why: match self.refused[..] {
                [why] => Some(why),
                _ => None,
            },
        });
        self.of = 0;
        self.taken = 0;
        self.refused.clear();
    }
}

impl Heard {
    fn part(&mut self, rev: u32, from: u16, total: u16, songs: Vec<QueueSong>) {
        if self.rev != Some(rev) {
            self.rev = Some(rev);
            self.queue.clear();
        }
        self.queue.resize(usize::from(total), None);
        for (place, song) in (usize::from(from)..).zip(songs) {
            if let Some(slot) = self.queue.get_mut(place) {
                *slot = Some(song);
            }
        }
    }

    /// The songs that arrived, in their order.
    fn items(&self) -> Vec<QueueItem> {
        self.queue
            .iter()
            .flatten()
            .map(|queued| QueueItem {
                id: format!("q{}", queued.id),
                title: queued.song.title.clone(),
                artist: queued.song.artist.clone(),
                by: queued.by.map(|by| format!("p{by}")),
            })
            .collect()
    }
}

fn repeat_name(repeat: Repeat) -> &'static str {
    match repeat {
        Repeat::Off => "off",
        Repeat::One => "one",
        Repeat::All => "all",
    }
}

/// A song as it crosses: only when its service shares it, and never a song from this PC named after its file.
fn share_song(router: &Router, track: &TrackMeta, own: &OwnTitle) -> Option<Song> {
    if matches!(&track.identity, TrackIdentity::Local(id) if !own(id, track.title.as_str())) {
        return None;
    }
    let service = shared_service(&track.identity)?;
    // The recording's code, when the service named one: the guest may find it on another service by it.
    let isrc = router.isrc_of(&track.identity).map(str::to_owned);
    Some(
        Song::bounded(
            track.title.as_str(),
            track.artist.as_str(),
            track.album.as_ref().map(|album| album.as_str()),
            track.duration_ms,
        )
        .on(service)
        .with_isrc(isrc.as_deref()),
    )
}

/// The host's songs up next that it shares, the first [`wire::MAX_QUEUE`], and its Repeat.
fn host_queue(router: &Router, own: &OwnTitle) -> (Vec<QueueSong>, Repeat) {
    let QueueSnapshot::Open {
        picks,
        lane,
        tail,
        repeat,
        ..
    } = router.snapshot()
    else {
        return (Vec::new(), Repeat::Off);
    };
    let songs = picks
        .iter()
        .chain(&lane)
        .chain(&tail)
        .filter_map(|view| {
            let song = share_song(router, &view.entry.track, own)?;
            // The low half of the entry's number: it stays the same while the song waits.
            let id = u32::try_from(view.entry.id.get() & u64::from(u32::MAX)).unwrap_or(0);
            Some(QueueSong { id, song, by: None })
        })
        .take(wire::MAX_QUEUE)
        .collect();
    let repeat = match repeat {
        RepeatMode::Off => Repeat::Off,
        RepeatMode::One => Repeat::One,
        RepeatMode::All => Repeat::All,
    };
    (songs, repeat)
}

fn reason(end: End) -> &'static str {
    match end {
        End::Closed => "closed",
        End::Left => "left",
        End::Lost | End::Refused => "lost",
        End::TooManyTries => "tooManyTries",
        End::Expired => "expired",
        End::NotFound => "notFound",
        End::WrongCode => "wrongCode",
        End::PortBusy => "portBusy",
        End::Failed => "failed",
    }
}

/// The host's side of an open session.
struct Leading {
    party: Party,
    over_internet: bool,
    joined: bool,
    /// Song number and the queue entry it stands for.
    n: u32,
    entry: Option<EntryId>,
    /// The guest heard about the current song.
    announced: bool,
    shared: bool,
    /// The song is from this PC and the library named it after its file.
    untitled: bool,
    song: Option<Song>,
    /// What the last state message said: playing, position, when.
    sent: Option<(bool, i64, Instant)>,
    off_ms: Option<i64>,
    wrong_left: Option<u8>,
    /// The host's songs up next and its rules, as the guests last heard them.
    share: Share,
    /// Who may add songs and who may ask for a code for one more person.
    add: Who,
    invite: Who,
    /// The people list as the guests last heard it.
    people_sent: Option<Vec<Person>>,
    people_at: Option<Instant>,
}

/// The guest's side.
struct Following {
    guest: net::Guest,
    over_internet: bool,
    joined: bool,
    offset: Offset,
    pings: Vec<(u32, u64)>,
    next_ping: u32,
    ping_at: Instant,
    song: Option<(u32, Song)>,
    matched: Option<TrackMeta>,
    /// The song and whether the guest has it, as the host last heard it.
    told: Option<(u32, bool)>,
    state: Option<HostState>,
    follower: Follower,
    off_ms: Option<i64>,
    last_off_sent: Option<Instant>,
    /// The host's song number for which the guest's own song was paused, because the host plays nothing it shares.
    hushed: Option<u32>,
    /// The song number `matched` was looked up for, when the newest song arrived, and the last lookup.
    matched_n: Option<u32>,
    song_at: Instant,
    last_match: Option<Instant>,
    /// The Spotify and SoundCloud songs looked up through the guest's own add-on.
    lookups: Lookups,
    /// The host's songs up next and rules, as heard.
    heard: Heard,
    /// Everybody in the Mash, as the host last named them.
    people: Vec<Person>,
    pics: party::Pics,
    /// The host lets everybody ask for a code for one more person, and everybody add songs.
    invite_all: bool,
    add_all: bool,
    /// The code this guest asked for, and when it came.
    more: Option<(String, Instant)>,
    /// The entry this side played when last looked at. A new one that `follow` did not load is the listener's choice.
    seen: Option<Option<EntryId>>,
    /// Title and artist of the song the listener plays instead of the host's. Only Sync goes back.
    own: Option<(String, String)>,
}

impl Following {
    /// Notes the song there now. A song the listener started is its own, unless it is the one the host plays. A song that
    /// only came back paused, as the saved queue does, was not started by anybody.
    fn look(&mut self, now: &Now) {
        let entry = now.entry.as_ref();
        let paused = now.head.is_some_and(|head| !head.playing);
        let id = entry.map(|(id, _)| *id);
        let changed = self.seen.is_some_and(|seen| seen != id);
        self.seen = Some(id);
        let Some((_, track)) = entry else {
            return;
        };
        let hosts = self
            .matched
            .as_ref()
            .is_some_and(|matched| matched.identity == track.identity);
        if self.own.is_some() || (changed && !hosts && !paused) {
            self.own = Some((
                track.title.as_str().to_owned(),
                track.artist.as_str().to_owned(),
            ));
            self.off_ms = None;
        }
    }
}

/// A guest that has not joined yet.
fn following(guest: net::Guest) -> Following {
    Following {
        guest,
        over_internet: false,
        joined: false,
        offset: Offset::default(),
        pings: Vec::new(),
        next_ping: 1,
        ping_at: Instant::now(),
        song: None,
        matched: None,
        told: None,
        state: None,
        follower: Follower::default(),
        off_ms: None,
        last_off_sent: None,
        hushed: None,
        matched_n: None,
        song_at: Instant::now(),
        last_match: None,
        lookups: Lookups::default(),
        heard: Heard::default(),
        seen: None,
        own: None,
        people: Vec::new(),
        pics: party::Pics::default(),
        invite_all: false,
        add_all: false,
        more: None,
    }
}

/// Why the guest can't play the host's song, for the guest's own screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Missing {
    /// No add-on of that service is on.
    NoService,
    SignedOut,
    /// Its add-on found nothing that plays here.
    NotHere,
    /// The host changes songs faster than the lookups may go out.
    TooMany,
    /// The service asked Banana to slow down: lookups rest a while.
    SlowDown,
    /// Every try failed in passing: offline, busy or slow.
    Failed,
    /// The host's service can't play it here, and the guest's other services found no sure match of the recording.
    NoRecording,
}

/// One song looked up through the guest's add-on.
struct Asked {
    id: u32,
    tries: u8,
    /// Out with the add-on now.
    out: bool,
    /// When a lookup that failed for a passing reason goes out again.
    again_at: Option<Instant>,
    /// When it last went out.
    sent_at: Instant,
}

/// A guest's lookups of the host's Spotify and SoundCloud songs through its own add-on: only for a song that stayed
/// [`LOOKUP_SOON`] (or [`LOOKUP_AFTER`] past a few a minute), at most [`LOOKUP_CAP`] a minute, one at a time, none after a
/// sign-out, and none for [`LOOKUP_REST`] after a slow-down.
#[derive(Default)]
struct Lookups {
    asked: Option<Asked>,
    /// The song number the last lookup was for, once it went out or could not.
    looked_n: Option<u32>,
    /// When the lookups of the last minute went out.
    recent: VecDeque<Instant>,
    /// Why the guest's add-on can't play the song. Shown on the guest's side only.
    why: Option<Missing>,
    /// Set after a sign-out: no more lookups in this session.
    stopped: Option<Missing>,
    /// After a slow-down from the service: no lookup until then.
    resting_until: Option<Instant>,
    /// Slow-downs in this session, for the length of the next rest.
    rests: u32,
    /// The requests sent to each service in the last [`LOOKUP_WINDOW`], lookups and finds together.
    spent: VecDeque<(Instant, Service, u32)>,
    /// The search on the guest's other services, once the host's own can't play the song.
    elsewhere: Elsewhere,
    /// The find out now, for any song: one at a time, also across a song change.
    find_out: Option<FindOut>,
    /// The newest finds and the service each went to, so that a late answer is still put down to that service.
    finds_sent: VecDeque<(u32, Service)>,
}

/// How many finds are remembered for late answers.
const FINDS_KEPT: usize = 8;

/// A find out now: its number, the service, when it went and the host's song number it is for.
#[derive(Clone, Copy, Debug)]
struct FindOut {
    lookup: u32,
    sent: Instant,
    n: u32,
}

/// The song's search on the guest's other services, in [`ACROSS`] order.
#[derive(Default)]
struct Elsewhere {
    /// The host's song number this is for.
    n: Option<u32>,
    /// The place in [`ACROSS`] of the next service to ask.
    next: usize,
    /// Services that got a request for this song, the host's own included.
    asked: u8,
    /// Every service was asked or can't be: what was found is final.
    done: bool,
    /// A service answered and had no sure match.
    none_found: bool,
    /// A service failed in passing.
    failed: bool,
    /// Services that signed out or asked to slow down: not asked again in this session.
    stopped: BTreeSet<Service>,
}

/// What became of an answer to a lookup.
#[derive(Debug, PartialEq, Eq)]
enum Settled {
    /// Not the lookup out now: for a song the host has moved on from.
    Stale,
    /// It failed for a passing reason and goes out again later.
    Again,
    /// Done: found, or why not.
    Done(Option<Missing>),
}

impl Lookups {
    /// The host moved on to another song.
    fn new_song(&mut self) {
        self.asked = None;
        self.why = None;
    }

    /// The lookup or find to send now for the host's song `n`, if any. `stayed` is how long the host has played it. The
    /// host's own service goes first; when it can't play the song, the guest's other services are searched.
    fn step(
        &mut self,
        n: u32,
        song: Option<&Song>,
        matched: bool,
        stayed: Duration,
        now: Instant,
        next_id: &mut u32,
    ) -> Option<Ask> {
        let service = song.and_then(|song| song.service.as_ref());
        if let Some((lookup, source, id)) =
            self.step_direct(n, service, matched, stayed, now, next_id)
        {
            if let Some(service) = service {
                self.spent
                    .push_back((now, service.source, lookup_cost(service.source)));
            }
            return Some(Ask::Song { lookup, source, id });
        }
        // Only a song that names its service song is ever searched for elsewhere: never one of the host's own files.
        let song = song.filter(|_| !matched)?;
        let host = song.service.as_ref()?.source;
        if !self.direct_missed(n) {
            return None;
        }
        self.step_elsewhere(n, song, host, now, next_id)
    }

    /// Whether the host's own service is done with song `n` and can't play it, so that the other services may be asked.
    fn direct_missed(&self, n: u32) -> bool {
        self.asked.is_none()
            && (self.looked_n == Some(n) || self.why == Some(Missing::SlowDown))
            && !matches!(self.why, None | Some(Missing::TooMany))
    }

    /// The next find on another service for song `n`, if one may go now.
    fn step_elsewhere(
        &mut self,
        n: u32,
        song: &Song,
        host: Service,
        now: Instant,
        next_id: &mut u32,
    ) -> Option<Ask> {
        if self.elsewhere.n != Some(n) {
            let stopped = std::mem::take(&mut self.elsewhere.stopped);
            // The host's own service had a request, unless it was off or signed out.
            let asked = u8::from(!matches!(
                self.why,
                Some(Missing::NoService | Missing::SignedOut)
            ));
            self.elsewhere = Elsewhere {
                n: Some(n),
                asked,
                stopped,
                ..Elsewhere::default()
            };
        }
        if let Some(out) = self.find_out
            && now.saturating_duration_since(out.sent) >= LOOKUP_WAIT
        {
            self.answer_elsewhere(out.lookup, &Looked::Failed);
        }
        // One find at a time, also when it is still out for a song the host has left.
        if self.find_out.is_some() || self.elsewhere.done {
            return None;
        }
        while let Some(&service) = ACROSS.get(self.elsewhere.next) {
            if service == host || self.elsewhere.stopped.contains(&service) {
                self.elsewhere.next += 1;
                continue;
            }
            if self.elsewhere.asked >= MAX_SERVICES {
                break;
            }
            // Over the cap: this service is asked once the minute allows, if the host still plays the song.
            if !self.room(now, service, find_cost(service)) {
                return None;
            }
            self.elsewhere.next += 1;
            self.spent.push_back((now, service, find_cost(service)));
            let lookup = *next_id;
            *next_id = lookup.wrapping_add(1);
            self.find_out = Some(FindOut {
                lookup,
                sent: now,
                n,
            });
            if self.finds_sent.len() >= FINDS_KEPT {
                self.finds_sent.pop_front();
            }
            self.finds_sent.push_back((lookup, service));
            return Some(Ask::Find {
                lookup,
                source: service.source(),
                isrc: song.isrc.clone(),
                term: search_term(song),
            });
        }
        self.elsewhere.done = true;
        None
    }

    /// Takes back the newest requests counted for `service`: it was off, and nothing went to it.
    fn refund(&mut self, service: Service) {
        if let Some(at) = self
            .spent
            .iter()
            .rposition(|(_, spent_on, _)| *spent_on == service)
        {
            self.spent.remove(at);
        }
    }

    /// Whether `cost` more requests to `service` fit in the last [`LOOKUP_WINDOW`]: its own cap and [`REQUEST_CAP`].
    fn room(&mut self, now: Instant, service: Service, cost: u32) -> bool {
        while self
            .spent
            .front()
            .is_some_and(|(at, ..)| now.saturating_duration_since(*at) >= LOOKUP_WINDOW)
        {
            self.spent.pop_front();
        }
        let total: u32 = self.spent.iter().map(|(_, _, cost)| cost).sum();
        let own: u32 = self
            .spent
            .iter()
            .filter(|(_, spent_on, _)| *spent_on == service)
            .map(|(_, _, cost)| cost)
            .sum();
        total + cost <= REQUEST_CAP && own + cost <= service_cap(service)
    }

    /// What another service answered to find `lookup`, after Listen picked the recording among its songs. Settled::Again
    /// when the next service is to be asked.
    fn answer_elsewhere(&mut self, lookup: u32, looked: &Looked) -> Settled {
        let Some(&(_, service)) = self.finds_sent.iter().find(|(sent, _)| *sent == lookup) else {
            return Settled::Stale;
        };
        // A sign-out or a slow-down leaves that service alone for the session, whenever its answer comes.
        if matches!(looked, Looked::SignedOut | Looked::Limited) {
            self.elsewhere.stopped.insert(service);
        }
        let out = self.find_out.filter(|out| out.lookup == lookup);
        if out.is_some() {
            self.find_out = None;
            if matches!(looked, Looked::NoService) {
                self.refund(service);
            }
        }
        // Late, or for a song the host has left: it says nothing about the song now.
        if out.is_none_or(|out| self.elsewhere.n != Some(out.n)) {
            return Settled::Stale;
        }
        match looked {
            Looked::Found(_) => {
                self.elsewhere.done = true;
                return Settled::Done(None);
            }
            // Off here: no request went, and the next service may still be asked.
            Looked::NoService => {}
            Looked::NotHere | Looked::Candidates(_) => {
                self.elsewhere.asked += 1;
                self.elsewhere.none_found = true;
            }
            Looked::Failed => {
                self.elsewhere.asked += 1;
                self.elsewhere.failed = true;
            }
            Looked::SignedOut | Looked::Limited => {
                self.elsewhere.asked += 1;
            }
        }
        Settled::Again
    }

    /// Why the guest can't play the host's song, for its own screen: once the other services were asked, what they said.
    fn why(&self) -> Option<Missing> {
        let searched = self.elsewhere.n.is_some() && self.elsewhere.n == self.looked_n;
        if searched && !self.elsewhere.done {
            return None;
        }
        if searched && self.elsewhere.none_found {
            return Some(Missing::NoRecording);
        }
        if searched && self.elsewhere.failed {
            return Some(Missing::Failed);
        }
        self.why
    }

    /// The lookup of the host's song on the host's own service to send now for song `n`, if any.
    fn step_direct(
        &mut self,
        n: u32,
        service: Option<&ServiceSong>,
        matched: bool,
        stayed: Duration,
        now: Instant,
        next_id: &mut u32,
    ) -> Option<(u32, &'static str, String)> {
        if let Some(asked) = &self.asked
            && asked.out
            && now.saturating_duration_since(asked.sent_at) >= LOOKUP_WAIT
        {
            // No answer came: it counts as a failure in passing.
            let id = asked.id;
            self.answer(id, &Looked::Failed, now);
        }
        let service = service.filter(|_| !matched)?;
        let mut take_id = || {
            let id = *next_id;
            *next_id = id.wrapping_add(1);
            id
        };
        match &mut self.asked {
            // A lookup that failed for a passing reason goes out again, a few times, within the cap.
            Some(asked) => {
                if !asked.again_at.is_some_and(|at| now >= at)
                    || self.resting_until.is_some_and(|until| now < until)
                {
                    return None;
                }
                let cost = lookup_cost(service.source);
                if !self.room(now, service.source, cost) || !under_cap(&mut self.recent, now) {
                    return None;
                }
                let asked = self.asked.as_mut()?;
                asked.id = take_id();
                asked.tries += 1;
                asked.out = true;
                asked.again_at = None;
                asked.sent_at = now;
                Some((asked.id, service.source.source(), service.id.clone()))
            }
            None if self.looked_n == Some(n) => None,
            None => {
                if let Some(stopped) = self.stopped {
                    self.why = Some(stopped);
                    self.looked_n = Some(n);
                    return None;
                }
                // Resting after a slow-down: this song is looked up once the rest is over, if the host still plays it.
                if self.resting_until.is_some_and(|until| now < until) {
                    self.why = Some(Missing::SlowDown);
                    return None;
                }
                // Only a song's first try comes soon; one that failed waits LOOKUP_AGAIN above.
                let wait = if in_window(&mut self.recent, now) < LOOKUP_SOON_CAP {
                    LOOKUP_SOON
                } else {
                    LOOKUP_AFTER
                };
                if stayed < wait {
                    return None;
                }
                if !self.room(now, service.source, lookup_cost(service.source))
                    || !under_cap(&mut self.recent, now)
                {
                    self.why = Some(Missing::TooMany);
                    return None;
                }
                let id = take_id();
                self.looked_n = Some(n);
                self.why = None;
                self.asked = Some(Asked {
                    id,
                    tries: 1,
                    out: true,
                    again_at: None,
                    sent_at: now,
                });
                Some((id, service.source.source(), service.id.clone()))
            }
        }
    }

    /// What the add-on answered to lookup `lookup`. `found` is whether it gave a song that may play.
    fn answer(&mut self, lookup: u32, looked: &Looked, now: Instant) -> Settled {
        // A find, also a late one, is never taken for the host's service.
        if self.finds_sent.iter().any(|(sent, _)| *sent == lookup) {
            return self.answer_elsewhere(lookup, looked);
        }
        // A sign-out or a slow-down holds for the rest of the session, also when it answers a song the host has moved on
        // from: a host that changes songs right after each lookup can't keep the guest's add-on asking.
        match looked {
            Looked::SignedOut => self.stopped = Some(Missing::SignedOut),
            Looked::Limited => {
                let rest = LOOKUP_REST
                    .saturating_mul(1 << self.rests.min(4))
                    .min(LOOKUP_REST_MAX);
                self.rests = self.rests.saturating_add(1);
                let until = now + rest;
                self.resting_until = Some(self.resting_until.map_or(until, |was| was.max(until)));
            }
            _ => {}
        }
        let Some(asked) = self
            .asked
            .as_mut()
            .filter(|asked| asked.out && asked.id == lookup)
        else {
            return Settled::Stale;
        };
        asked.out = false;
        // No add-on or Apple Music of that service is on: nothing went out, so it counts against no cap.
        if matches!(looked, Looked::NoService) {
            // One lookup is out at a time, so the newest counted is this one.
            self.recent.pop_back();
            self.spent.pop_back();
        }
        let Some(asked) = self.asked.as_mut() else {
            return Settled::Stale;
        };
        let why = match looked {
            Looked::Found(_) => None,
            Looked::NoService => Some(Missing::NoService),
            Looked::SignedOut => Some(Missing::SignedOut),
            Looked::Limited => Some(Missing::SlowDown),
            Looked::NotHere | Looked::Candidates(_) => Some(Missing::NotHere),
            Looked::Failed if asked.tries < LOOKUP_TRIES => {
                asked.again_at = Some(now + LOOKUP_AGAIN);
                return Settled::Again;
            }
            Looked::Failed => Some(Missing::Failed),
        };
        self.asked = None;
        self.why = why;
        // After the rest the song the host still plays is asked for again.
        if why == Some(Missing::SlowDown) {
            self.looked_n = None;
        }
        Settled::Done(why)
    }

    /// Whether it is known if the guest can play song `n`, once nothing is out or waiting for it on any service.
    fn settled(&self, n: u32) -> bool {
        // While the host's service rests after a slow-down, the song is not asked there: the other services decide.
        let direct = self.asked.is_none()
            && (self.looked_n == Some(n) || self.why == Some(Missing::SlowDown));
        // After a miss on the host's service, the other services are asked first.
        direct
            && (self.why.is_none()
                || self.why == Some(Missing::TooMany)
                || (self.elsewhere.n == Some(n) && self.elsewhere.done))
    }
}

enum Role {
    Off,
    Leading(Box<Leading>),
    Following(Box<Following>),
    Ended(&'static str, End),
}

pub struct Listen {
    back: mpsc::Sender<CoreMsg>,
    /// Banana's server, for a session over the internet. None in a test build without a server on this PC.
    place: Option<internet::Place>,
    /// The number of the current session; events of an earlier one are dropped.
    session: u32,
    /// The last code a link brought, and when, so the same link twice within a second counts once.
    offer: Option<(Offer, Instant)>,
    role: Role,
    epoch: Instant,
    shown: Option<Status>,
    measure: Option<File>,
    /// The copy's log, for how the guest's player starts and seeks: times only.
    log: Option<DiagLog>,
    /// Lookups and finds for the guest's own services.
    asks: Vec<Ask>,
    next_lookup: u32,
    /// Whether a song from this PC has a title of its own; see [`Listen::read_titles_from`].
    own_title: OwnTitle,
    /// Whether the core holds the queue still, as it does while this Banana follows a host.
    held: bool,
    /// This side's name, and with a Banana account its handle and picture in the site's form.
    me: Option<(String, Option<String>, Option<String>)>,
    /// A picture in the site's form as the page may show it (`face:N`, or the fetched file's path), when it is ready.
    /// The page's form of each site picture the account fetched.
    pictures: HashMap<String, String>,
    /// Site pictures the page would show once fetched, as the last status found them.
    wanted: RefCell<Vec<String>>,
}

/// Whether the song with this id and title may go to the other Banana under that title.
type OwnTitle = Box<dyn Fn(&LocalId, &str) -> bool + Send>;

impl std::fmt::Debug for Listen {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Listen").finish_non_exhaustive()
    }
}

fn sink<M: Send + 'static>(
    back: &mpsc::Sender<CoreMsg>,
    session: u32,
    wrap: fn(u32, Event<M>) -> ListenMsg,
) -> impl Fn(Event<M>) + Send + Sync + 'static {
    let back = Mutex::new(back.clone());
    move |event| {
        let _ = back
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(CoreMsg::Listen(wrap(session, event)));
    }
}

/// The current song as the router has it, and the engine's playhead when it belongs to that song.
struct Now {
    entry: Option<(EntryId, TrackMeta)>,
    /// The engine's reading, when it belongs to that song. `None` while it was not heard yet.
    head: Option<Head>,
}

#[derive(Clone, Copy)]
struct Head {
    /// As heard, `since` ago.
    heard_ms: u32,
    since: Duration,
    playing: bool,
    /// Moved on to now while it plays.
    now_ms: i64,
}

fn now_of(router: &Router, now: Instant) -> Now {
    let (entry, paused_at) = match router.current_only() {
        QueueSnapshot::Open {
            current: Some(view),
            playing,
            play_pending,
            position_ms,
            ..
        } => (
            Some((view.entry.id, view.entry.track)),
            (!playing && !play_pending).then_some(position_ms),
        ),
        _ => (None, None),
    };
    // A paused engine may let its output go, and its reading with it: then the router's position stands.
    let paused = paused_at.map(|position_ms| Head {
        heard_ms: position_ms,
        since: Duration::ZERO,
        playing: false,
        now_ms: i64::from(position_ms),
    });
    let head = router.playhead().and_then(|head| {
        let (id, _) = entry.as_ref()?;
        if head.entry != *id {
            return None;
        }
        let since = now.saturating_duration_since(head.at);
        let moved = if head.playing { since.as_micros() } else { 0 };
        Some(Head {
            heard_ms: head.position_ms,
            since,
            playing: head.playing,
            now_ms: i64::from(head.position_ms) + i64::try_from(moved / 1000).unwrap_or(0),
        })
    });
    let head = match (head, paused) {
        // A reading from before a pause or a seek the router already made says less than the router.
        (Some(head), Some(paused)) if head.playing || head.heard_ms != paused.heard_ms => {
            Some(paused)
        }
        (None, paused) => paused,
        (head, _) => head,
    };
    Now { entry, head }
}

/// Where the current song stands while its player starts again in the middle of it. From its beginning it is a new start,
/// as with Repeat one.
fn stands_at(router: &Router) -> Option<Head> {
    match router.current_only() {
        QueueSnapshot::Open {
            play_pending: true,
            position_ms: position_ms @ 1..,
            ..
        } => Some(Head {
            heard_ms: position_ms,
            since: Duration::ZERO,
            playing: false,
            now_ms: i64::from(position_ms),
        }),
        _ => None,
    }
}

impl Listen {
    /// This side's name for the people in a Mash, and with a Banana account its handle and picture (site form). A
    /// running Mash hears the change.
    pub fn set_me(&mut self, name: Option<&str>, handle: Option<&str>, pic: Option<&str>) {
        let me = name.and_then(wire::person_name).map(|name| {
            (
                name,
                handle.and_then(wire::handle).map(str::to_owned),
                pic.and_then(wire::site_pic).map(str::to_owned),
            )
        });
        if me == self.me {
            return;
        }
        self.me = me;
        if let Role::Following(following) = &self.role
            && following.joined
            && let Some((name, handle, pic)) = &self.me
        {
            following.guest.link.send(&ToHost::Me {
                name: name.clone(),
                handle: handle.clone(),
                pic: pic.clone(),
            });
        }
    }

    /// The site pictures that people in this Mash have and the page can't show yet: the account fetches them.
    pub fn wanted_pictures(&self) -> Vec<String> {
        self.wanted.take();
        self.status();
        let mut wanted = self.wanted.take();
        wanted.dedup();
        wanted
    }

    /// The page's form of a site picture, once the account has it.
    pub fn set_picture(&mut self, site: &str, page: String) {
        if self.pictures.len() < party::MAX_PICS * 2 || self.pictures.contains_key(site) {
            self.pictures.insert(site.to_owned(), page);
        }
    }

    pub fn new(back: mpsc::Sender<CoreMsg>, data_dir: Option<&Path>) -> Self {
        let measure = std::env::var_os("BANANA_LISTEN_MEASURE")
            .and(data_dir)
            .and_then(|dir| File::create(dir.join(MEASURE_FILE)).ok());
        Self {
            back,
            place: internet::Place::from_build(),
            session: 0,
            offer: None,
            role: Role::Off,
            epoch: Instant::now(),
            shown: None,
            measure,
            log: data_dir.map(DiagLog::new),
            asks: Vec::new(),
            next_lookup: 0,
            // Until the library's paths are given, no song from this PC goes.
            own_title: Box::new(|_, _| false),
            held: false,
            me: None,
            // Until the account gives its fetcher, only the drawn faces show.
            pictures: HashMap::new(),
            wanted: RefCell::new(Vec::new()),
        }
    }

    /// The library's paths, to tell a song named by its tags from one named after its file. The library names a song
    /// without a title tag after its file, and a file name may say anything, so such a song is never sent: the same rule
    /// as for the plays sent to the website. Without a library there are no songs from this PC to send.
    pub fn read_titles_from(
        &mut self,
        paths: Option<std::sync::Arc<crate::library_worker::Indexes>>,
    ) {
        self.own_title = Box::new(move |id, title| {
            paths
                .as_ref()
                .and_then(|paths| paths.resolve(id))
                .is_some_and(|path| own_title(&path, title))
        });
    }

    fn micros(&self, at: Instant) -> u64 {
        u64::try_from(at.saturating_duration_since(self.epoch).as_micros()).unwrap_or(u64::MAX)
    }

    /// When the core loop should look again, while a session is open.
    pub fn wake(&self, now: Instant) -> Option<Instant> {
        matches!(self.role, Role::Leading(_) | Role::Following(_)).then(|| now + STEP)
    }

    /// A page request or a network event. Returns what the router answered, for the page.
    pub fn handle(&mut self, message: ListenMsg, router: &mut Router) -> Vec<Outbound> {
        match message {
            ListenMsg::Page(PageRequest::Sync) => return self.sync(router),
            ListenMsg::Page(request) => self.page(request),
            ListenMsg::Host(session, room, event) if session == self.session => {
                return self.host_event(room, event, router);
            }
            ListenMsg::Guest(session, event) if session == self.session => {
                return self.guest_event(event, router);
            }
            ListenMsg::Host(..) | ListenMsg::Guest(..) => {}
            ListenMsg::Link(link) => self.link(&link, Instant::now()),
        }
        Vec::new()
    }

    fn close(&mut self) {
        // The next Mash has its own pictures: those of earlier ones don't take their place.
        self.pictures.clear();
        match std::mem::replace(&mut self.role, Role::Off) {
            Role::Leading(leading) => leading.party.close(),
            Role::Following(following) => following.guest.link.close(Some(&ToHost::Bye)),
            Role::Off | Role::Ended(..) => {}
        }
    }

    /// Back from the guest's own song to the host's song and place.
    fn sync(&mut self, router: &mut Router) -> Vec<Outbound> {
        let Role::Following(following) = &mut self.role else {
            return Vec::new();
        };
        if following.own.take().is_none() {
            return Vec::new();
        }
        // The song playing now is the one to leave, and nothing the follower did before it counts.
        following.seen = None;
        following.follower = Follower::default();
        following.hushed = None;
        self.step(router, Instant::now())
    }

    /// A link from a website: only its code, and only while no session runs, so a link can't end or change one.
    fn link(&mut self, link: &str, now: Instant) {
        let Some(code) = relay::parse_link(link) else {
            return;
        };
        if self.place.is_none() || matches!(self.role, Role::Leading(_) | Role::Following(_)) {
            return;
        }
        if let Some((last, at)) = &self.offer
            && last.code == code
            && now.saturating_duration_since(*at) < LINK_REPEAT
        {
            return;
        }
        let n = self
            .offer
            .as_ref()
            .map_or(1, |(last, _)| last.n.wrapping_add(1));
        self.offer = Some((Offer { n, code }, now));
    }

    fn page(&mut self, request: PageRequest) {
        match request {
            PageRequest::Status => self.shown = None,
            PageRequest::More => match &mut self.role {
                // A guest asks the host, which decides by its rule.
                Role::Following(following) if following.joined && following.invite_all => {
                    following.guest.link.send(&ToHost::More);
                }
                Role::Leading(_) => self.more(),
                _ => {}
            },
            PageRequest::Rules { add, invite } => {
                if let Role::Leading(leading) = &mut self.role {
                    if let Some(add) = add {
                        leading.add = add;
                    }
                    if let Some(invite) = invite {
                        leading.invite = invite;
                    }
                    // The guests hear it with the next look at the queue.
                    leading.share.looked = None;
                    if leading.invite == Who::Host {
                        self.withdraw_codes();
                    }
                }
            }
            PageRequest::Add {
                song,
                local,
                follows,
                left,
            } => {
                if let Role::Following(following) = &mut self.role
                    && following.joined
                {
                    let allowed = following.add_all;
                    let adds = &mut following.heard.adds;
                    adds.song(follows, left);
                    if let Some(add) = adds.goes(*song, local, allowed, &self.own_title) {
                        following.guest.link.send(&add);
                    }
                }
            }
            // Needs the player: see `handle`.
            PageRequest::Sync => {}
            PageRequest::Leave => self.close(),
            PageRequest::Host { internet } => {
                self.close();
                self.offer = None;
                self.session = self.session.wrapping_add(1);
                let session = self.session;
                let on_server = self.place.as_ref().filter(|_| internet);
                let hosted = self.open_room(on_server.is_some(), session, 0);
                self.role = match hosted {
                    Ok(host) => Role::Leading(Box::new(Leading {
                        party: Party::new(host),
                        over_internet: on_server.is_some(),
                        joined: false,
                        n: 0,
                        entry: None,
                        announced: false,
                        shared: false,
                        untitled: false,
                        song: None,
                        sent: None,
                        off_ms: None,
                        wrong_left: None,
                        share: Share::default(),
                        add: Who::All,
                        invite: Who::Host,
                        people_sent: None,
                        people_at: None,
                    })),
                    Err(end) => Role::Ended("host", end),
                };
            }
            PageRequest::Join(typed) => {
                self.close();
                self.offer = None;
                self.session = self.session.wrapping_add(1);
                let session = self.session;
                // An internet code is longer than one for this network, so the code alone says which it is.
                let internet = self.place.as_ref().zip(relay::parse_code(&typed));
                let over_internet = internet.is_some();
                let joined = match internet {
                    Some((place, (room, secret))) => relay::join(
                        internet::introducer(place),
                        room,
                        secret,
                        sink(&self.back, session, ListenMsg::Guest),
                    ),
                    None => {
                        let Some(code) = Code::parse(&typed) else {
                            self.role = Role::Ended("guest", End::WrongCode);
                            return;
                        };
                        net::join(code, sink(&self.back, session, ListenMsg::Guest))
                    }
                };
                self.role = match joined {
                    Ok(guest) => Role::Following(Box::new(Following {
                        over_internet,
                        ..following(guest)
                    })),
                    Err(end) => Role::Ended("guest", end),
                };
            }
        }
    }

    /// A room for one guest: over Banana's server or on this network. Its events carry `room`.
    fn open_room(&self, internet: bool, session: u32, room: u8) -> Result<net::Host, End> {
        let back = Mutex::new(self.back.clone());
        let sink = move |event| {
            let _ = back
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .send(CoreMsg::Listen(ListenMsg::Host(session, room, event)));
        };
        match self.place.as_ref().filter(|_| internet) {
            Some(place) => relay::host(internet::introducer(place), sink),
            None => net::host(sink),
        }
    }

    /// One more room in the running Mash, if there's place and none waits already.
    fn more(&mut self) {
        self.more_for(None);
    }

    /// One more room, for the host's own screen or for guest `asker`, who then gets its code.
    fn more_for(&mut self, asker: Option<u8>) {
        let session = self.session;
        let Role::Leading(leading) = &mut self.role else {
            return;
        };
        if let Some(asker) = asker {
            // A room waits already: its code is as good for this guest.
            if let Some(code) = leading.party.ask(asker) {
                if !code.is_empty() {
                    leading.send_code(&host_person(&self.me), asker, code);
                }
                return;
            }
            if !leading.party.guests_may_ask() {
                return;
            }
        }
        if !leading.over_internet || !leading.party.room_for_more() {
            return;
        }
        let (internet, room) = (leading.over_internet, leading.party.next_id());
        let opened = self.open_room(internet, session, room);
        if let (Ok(host), Role::Leading(leading)) = (opened, &mut self.role) {
            leading.party.add_for(host, asker);
        }
    }

    /// Guests may no longer invite: a code one of them got lets nobody in any more. It is the host's too, if the host
    /// showed the same one, and the host can get a new one.
    fn withdraw_codes(&mut self) {
        let Role::Leading(leading) = &mut self.role else {
            return;
        };
        let Some(askers) = leading.party.withdraw() else {
            return;
        };
        leading.wrong_left = None;
        for asker in askers {
            leading.take_code_back(asker);
        }
        // Said again to everybody, also when the switch is back on before the next look.
        leading.share.rules = None;
        // Every guest had left, and this room was all there was: the host waits on with a code of its own.
        if leading.party.is_empty() {
            self.more();
            if matches!(&self.role, Role::Leading(leading) if leading.party.is_empty()) {
                self.role = Role::Ended("host", End::Failed);
            }
        }
    }

    fn host_event(&mut self, room: u8, event: Event<ToHost>, router: &mut Router) -> Vec<Outbound> {
        let mut out = Vec::new();
        let Role::Leading(leading) = &mut self.role else {
            return out;
        };
        // A room that was closed meanwhile.
        if !leading.party.knows(room) {
            return out;
        }
        if matches!(event, Event::Message(_)) {
            leading.party.heard_from(room, Instant::now());
        }
        match event {
            Event::Joined => {
                let others = leading.party.any_joined();
                let askers = leading.party.askers(room);
                leading.party.joined(room);
                leading.wrong_left = None;
                // Who asked for the code sees at once that it is used, and can ask for the next one.
                for asker in askers {
                    leading.send_people(&host_person(&self.me), asker);
                }
                // The new guest hears the queue and the rules; the others hear the rules again, which changes nothing there.
                leading.share.welcome(room, others);
                if leading.joined && leading.announced {
                    // A guest more: only it hears the song. The same song again would make the others look it up
                    // anew and pause meanwhile. A fresh state goes to all, which only confirms where it is.
                    let n = leading.n;
                    let message = match leading.song.clone() {
                        Some(song) => ToGuest::Song { n, song },
                        None => ToGuest::Nothing { n },
                    };
                    leading.party.send_to(room, &message);
                    leading.sent = None;
                } else {
                    // Everything is news to the first guest.
                    leading.joined = true;
                    leading.announced = false;
                }
                self.lead(router, Instant::now());
            }
            Event::Code(code) => {
                // Guests asked for this room: the code goes to each over its sealed link.
                for asker in leading.party.askers(room) {
                    leading.send_code(&host_person(&self.me), asker, code.clone());
                }
                leading.party.set_code(room, code);
            }
            Event::Message(ToHost::Me { name, handle, pic }) => {
                leading.party.set_me(room, name, handle, pic);
            }
            // The host's rule decides, and only the host opens the room.
            Event::Message(ToHost::More) => {
                if leading.invite == Who::All {
                    self.more_for(Some(room));
                }
            }
            Event::WrongTry { left } => leading.wrong_left = Some(left),
            Event::Message(ToHost::Ping { id }) => {
                let at = self.micros(Instant::now());
                if let Role::Leading(leading) = &mut self.role {
                    leading.party.send_to(room, &ToGuest::Pong { id, at });
                }
            }
            Event::Message(ToHost::Have { n, found }) => leading.party.set_has(room, n, found),
            Event::Message(ToHost::Off { n, ms }) => {
                if n == leading.n {
                    leading.off_ms = Some(i64::from(ms));
                }
            }
            // A guest's song for the queue. The host decides: its switch, a limit per guest, and whether it can play it.
            Event::Message(ToHost::Add { ask, song }) => {
                let refused = if leading.add == Who::Host {
                    Some(Refused::HostOnly)
                } else if !leading.share.room_to_add(room, Instant::now()) {
                    // Counted before the host looks for the song: that search goes through its whole library.
                    Some(Refused::TooMany)
                } else if let Some(track) = added_track(router, &song) {
                    match track.identity {
                        TrackIdentity::Catalog(_) => router.allow_apple_listen_track(&track),
                        TrackIdentity::Local(_) => {}
                        _ => router.allow_addon_track(&track),
                    }
                    out = router.relay(Inbound::Command(Command::AddToEnd { track }));
                    None
                } else {
                    Some(Refused::NotFound)
                };
                leading
                    .party
                    .send_to(room, &ToGuest::Added { ask, refused });
            }
            Event::Message(ToHost::Hello { .. } | ToHost::Bye) => {}
            // One guest leaving or losing the connection leaves the others alone; the last one ends it, as before.
            Event::Ended(end) => {
                // Each guest's end in the log, so that more than the last one is known later. No codes, no names.
                let silent = leading.party.silent_for(room, Instant::now());
                let askers = leading.party.askers(room);
                let gone = leading.party.ended(room);
                // The room ran out or was lost before anybody came.
                for asker in askers {
                    leading.take_code_back(asker);
                }
                if let (Some(log), Some(silent)) = (&self.log, silent) {
                    log.write(
                        SystemTime::now(),
                        &format!(
                            "listen: guest of room {room} ended reason={end:?} silent_s={silent} guests_left={}",
                            leading.party.guests()
                        ),
                    );
                }
                match gone {
                    Gone::Unknown => {}
                    Gone::One => leading.joined = leading.party.any_joined(),
                    Gone::Last => self.role = Role::Ended("host", end),
                }
            }
        }
        out
    }

    fn guest_event(&mut self, event: Event<ToGuest>, router: &mut Router) -> Vec<Outbound> {
        let back = self.micros(Instant::now());
        let Role::Following(following) = &mut self.role else {
            return Vec::new();
        };
        match event {
            Event::Joined => {
                following.joined = true;
                if let Some((name, handle, pic)) = &self.me {
                    following.guest.link.send(&ToHost::Me {
                        name: name.clone(),
                        handle: handle.clone(),
                        pic: pic.clone(),
                    });
                }
            }
            Event::Message(ToGuest::People { mut people }) => {
                for person in &mut people {
                    person.pic = following.pics.keep(&person.id, person.pic.take());
                }
                // Somebody came: the code this guest showed is used, and the next one is asked for anew.
                let came = people
                    .iter()
                    .any(|person| following.people.iter().all(|before| before.id != person.id));
                if came && !following.people.is_empty() {
                    following.more = None;
                }
                following.people = people;
                return Vec::new();
            }
            Event::Message(ToGuest::Code { code }) => {
                following.more = Some((code, Instant::now()));
                return Vec::new();
            }
            Event::Code(_)
            | Event::WrongTry { .. }
            | Event::Message(ToGuest::Welcome { .. } | ToGuest::Bye) => {}
            Event::Message(ToGuest::Added { ask, refused }) => {
                following.heard.adds.answered(ask, refused);
                return Vec::new();
            }
            Event::Message(ToGuest::Queue {
                rev,
                from,
                total,
                songs,
            }) => {
                following.heard.part(rev, from, total, songs);
                return Vec::new();
            }
            Event::Message(ToGuest::Rules {
                repeat,
                invite,
                add,
            }) => {
                following.heard.repeat = Some(repeat);
                following.invite_all = invite == Who::All;
                following.add_all = add == Who::All;
                if !following.invite_all {
                    following.more = None;
                }
                return Vec::new();
            }
            Event::Message(ToGuest::Pong { id, at }) => {
                if let Some(place) = following.pings.iter().position(|(sent, _)| *sent == id) {
                    let (_, sent) = following.pings.swap_remove(place);
                    following.offset.add(sent, at, back);
                }
            }
            Event::Message(ToGuest::Song { n, song }) => {
                // Looked up in `follow`, at most once a second.
                following.matched = None;
                following.matched_n = None;
                following.lookups.new_song();
                following.song_at = Instant::now();
                following.song = Some((n, song));
                following.state = None;
                following.off_ms = None;
            }
            Event::Message(ToGuest::Nothing { n }) => {
                following.song = None;
                following.matched = None;
                following.lookups.new_song();
                following.state = Some(HostState {
                    n,
                    playing: false,
                    pos_ms: 0,
                    at_us: 0,
                });
                following.off_ms = None;
            }
            Event::Message(ToGuest::State {
                n,
                playing,
                pos,
                at,
            }) => {
                if following
                    .song
                    .as_ref()
                    .is_some_and(|(song_n, _)| *song_n == n)
                {
                    following.state = Some(HostState {
                        n,
                        playing,
                        pos_ms: pos,
                        at_us: at,
                    });
                }
            }
            Event::Ended(end) => {
                self.role = Role::Ended("guest", end);
                return Vec::new();
            }
        }
        self.follow(router, Instant::now())
    }

    /// One look at both players; called after every message and on every wake.
    pub fn step(&mut self, router: &mut Router, now: Instant) -> Vec<Outbound> {
        let mut out = match &self.role {
            Role::Leading(_) => {
                self.lead(router, now);
                Vec::new()
            }
            Role::Following(_) => self.follow(router, now),
            Role::Off | Role::Ended(..) => Vec::new(),
        };
        // While the guest follows, its own queue stands still: the host's song stops at its end instead of moving on to a
        // song the guest had queued, and the queue is the guest's again once the session is over, however it ends.
        // A song of its own is not the host's: there the guest's queue goes on.
        let hold = matches!(&self.role, Role::Following(following) if following.joined && following.own.is_none());
        if hold != self.held {
            self.held = hold;
            out.extend(router.relay(Inbound::Command(Command::HoldQueue { on: hold })));
        }
        // Both sides hear one service at a time while they listen together: no blend from one service into another.
        let together = matches!(&self.role, Role::Following(following) if following.joined)
            || matches!(&self.role, Role::Leading(leading) if leading.joined);
        router.one_service_at_a_time(together);
        out
    }

    fn lead(&mut self, router: &Router, now: Instant) {
        let current = now_of(router, now);
        let at = self.micros(now);
        let own = &self.own_title;
        let me = &self.me;
        let Role::Leading(leading) = &mut self.role else {
            return;
        };
        let entry = current.entry.as_ref().map(|(id, _)| *id);
        if entry != leading.entry || !leading.announced {
            if entry != leading.entry {
                leading.n = leading.n.wrapping_add(1);
            }
            leading.entry = entry;
            leading.announced = leading.joined;
            leading.sent = None;
            leading.off_ms = None;
            leading.untitled = current.entry.as_ref().is_some_and(|(_, track)| {
                matches!(&track.identity, TrackIdentity::Local(id) if !own(id, track.title.as_str()))
            });
            let song = current
                .entry
                .as_ref()
                .and_then(|(_, track)| share_song(router, track, own));
            leading.shared = song.is_some() || current.entry.is_none();
            leading.song = song.clone();
            if leading.joined {
                let n = leading.n;
                match song {
                    Some(song) => leading.party.send_all(&ToGuest::Song { n, song }),
                    None => leading.party.send_all(&ToGuest::Nothing { n }),
                };
            }
        }
        // The guests heard where this song was, and count on from there: they wait with it while its player starts again.
        let head = current
            .head
            .or_else(|| leading.sent.and_then(|_| stands_at(router)));
        if let Some(Head {
            now_ms: pos,
            playing,
            since,
            ..
        }) = head
        {
            if leading.joined && leading.song.is_some() {
                let news = match leading.sent {
                    None => true,
                    Some((was_playing, was_pos, when)) => {
                        let moved = if was_playing {
                            i64::try_from(now.saturating_duration_since(when).as_millis())
                                .unwrap_or(0)
                        } else {
                            0
                        };
                        was_playing != playing
                            || (was_pos + moved - pos).abs() > JUMP_MS
                            || now.saturating_duration_since(when) >= STATE_EVERY
                    }
                };
                // The server ends a connection past 20 messages a second: over the internet a state goes at most every
                // 100 ms. One held back isn't lost: the next step compares with what was sent and sends the newest.
                let room = !leading.over_internet
                    || leading.sent.is_none_or(|(_, _, when)| {
                        now.saturating_duration_since(when) >= INTERNET_STATE_GAP
                    });
                if news && room {
                    leading.sent = Some((playing, pos, now));
                    leading.party.send_all(&ToGuest::State {
                        n: leading.n,
                        playing,
                        pos: u32::try_from(pos.max(0)).unwrap_or(u32::MAX),
                        at,
                    });
                }
            }
            if let Some(file) = &mut self.measure {
                measure(
                    file,
                    "host",
                    leading.n,
                    playing,
                    pos,
                    now,
                    Some(since),
                    None,
                    "",
                );
            }
        }
        // The songs up next and the rules, looked at once a second, and sent in parts when they changed.
        if leading.joined {
            if leading
                .share
                .looked
                .is_none_or(|at| now.saturating_duration_since(at) >= QUEUE_EVERY)
            {
                leading.share.looked = Some(now);
                let (queue, repeat) = host_queue(router, own);
                leading.share.queue(queue, now);
                let rules = ToGuest::Rules {
                    add: leading.add,
                    invite: leading.who_invites(),
                    repeat,
                };
                if leading.share.rules.as_ref() != Some(&rules) {
                    leading.party.send_all(&rules);
                    leading.share.rules = Some(rules);
                }
            }
            match leading.share.next_part(now) {
                Some((Some(room), part)) => leading.party.send_to(room, &part),
                Some((None, part)) => leading.party.send_all(&part),
                None => {}
            }
            // Everybody's names, each guest with itself marked, when somebody came, left or changed.
            let host = host_person(me);
            let now_people: Vec<Person> = leading
                .party
                .people(&host, None)
                .into_iter()
                .map(|(person, _)| person)
                .collect();
            // A guest that changes its name again and again costs the others no more than one list each time: the server ends
            // a Mash past 20 messages a second. The newest list goes once the gap is over.
            if leading.people_sent.as_ref() != Some(&now_people)
                && leading
                    .people_at
                    .is_none_or(|at| now.saturating_duration_since(at) >= PEOPLE_GAP)
            {
                leading.people_at = Some(now);
                for id in leading.party.guest_ids() {
                    leading.send_people(&host, id);
                }
                leading.people_sent = Some(now_people);
            }
        }
    }

    fn follow(&mut self, router: &mut Router, now: Instant) -> Vec<Outbound> {
        let now_us = self.micros(now);
        let current = now_of(router, now);
        let Role::Following(following) = &mut self.role else {
            return Vec::new();
        };
        if !following.joined {
            return Vec::new();
        }
        following.look(&current);
        // Pings, to read the host's clock.
        let every = if following.next_ping <= FIRST_PINGS {
            PING_FIRST
        } else {
            PING_EVERY
        };
        if now.saturating_duration_since(following.ping_at) >= every {
            let id = following.next_ping;
            following.next_ping = id.wrapping_add(1);
            following.ping_at = now;
            following
                .pings
                .retain(|(_, sent)| now_us.saturating_sub(*sent) < 10_000_000);
            following.pings.push((id, now_us));
            following.guest.link.send(&ToHost::Ping { id });
        }
        let Some((n, _)) = &following.song else {
            // The host plays nothing it shares: the guest's own song does not play on alone.
            if let Some(state) = following.state
                && following.own.is_none()
                && following.hushed != Some(state.n)
                && current.head.is_some_and(|head| head.playing)
            {
                following.hushed = Some(state.n);
                return router.relay(Inbound::Command(Command::TogglePlay));
            }
            return Vec::new();
        };
        let n = *n;
        // A paired host could send song after song to read the guest's library one answer at a time, and make the core
        // thread search it each time: one lookup a second, and an answer only for a song that stayed a second.
        if following.matched_n != Some(n) {
            if following
                .last_match
                .is_some_and(|at| now.saturating_duration_since(at) < MATCH_EVERY)
            {
                return Vec::new();
            }
            following.last_match = Some(now);
            following.matched_n = Some(n);
            following.lookups.new_song();
            following.matched = following.song.as_ref().and_then(|(_, song)| {
                best_match(
                    song,
                    router.local_songs().map(|track| {
                        (
                            track,
                            Candidate {
                                title: track.title.as_str(),
                                artist: track.artist.as_str(),
                                album: track.album.as_ref().map(|album| album.as_str()),
                                duration_ms: track.duration_ms,
                            },
                        )
                    }),
                )
                .cloned()
            });
        }
        // A service song not among the guest's own files: the guest's own service is asked for it by its id, and when that
        // can't play it, the guest's other services are searched for the same recording.
        let song = following.song.as_ref().map(|(_, song)| song.clone());
        let service = song.as_ref().and_then(|song| song.service.clone());
        if let Some(ask) = following.lookups.step(
            n,
            song.as_ref(),
            following.matched.is_some(),
            now.saturating_duration_since(following.song_at),
            now,
            &mut self.next_lookup,
        ) {
            self.asks.push(ask);
        }
        // The listener chose another song: it plays on until Sync, and until then the host hears nothing about its songs.
        if following.own.is_some() {
            return Vec::new();
        }
        // The host hears whether the guest has the song once that is known, never why not.
        let settled =
            following.matched.is_some() || service.is_none() || following.lookups.settled(n);
        // Told again when it changes, as when the host's service plays the song after a rest.
        let found = following.matched.is_some();
        if following.told != Some((n, found))
            && settled
            && now.saturating_duration_since(following.song_at) >= MATCH_EVERY
        {
            following.told = Some((n, found));
            following.guest.link.send(&ToHost::Have { n, found });
        }
        let (Some(state), Some(offset)) = (following.state, following.offset.offset_us()) else {
            return Vec::new();
        };
        let matched = following.matched.clone();
        // Each kind of player starts and seeks in its own way: its own limits apply.
        if let Some(track) = &matched {
            following.follower.set_tuning(tuning_for(&track.identity));
        }
        // Without a match, "on the song" means the guest plays anything at all, which then stops.
        let on_song = match &matched {
            Some(track) => current
                .entry
                .as_ref()
                .is_some_and(|(_, playing)| playing.identity == track.identity),
            None => current.entry.is_some(),
        };
        let local = match current.head {
            Some(head) => LocalState {
                on_song,
                playing: head.playing,
                pos_ms: head.heard_ms,
                at_us: now_us
                    .saturating_sub(u64::try_from(head.since.as_micros()).unwrap_or(u64::MAX)),
            },
            // The song is loading, or was just moved: nothing to decide until it is heard.
            None if on_song => return Vec::new(),
            None => LocalState {
                on_song: false,
                playing: false,
                pos_ms: 0,
                at_us: now_us,
            },
        };
        // Near its end the host's song is about to change: the guest does not start its copy again, nor wake a copy that
        // stopped at its end.
        let expected = state.expected_ms(now_us, offset);
        let ending = leave_at_end(
            expected,
            matched.as_ref().and_then(|track| track.duration_ms),
            &local,
        );
        let decision = if ending {
            banana_listen::clock::Decision {
                action: None,
                error_ms: None,
                learned: None,
            }
        } else {
            following
                .follower
                .decide(now_us, &state, offset, &local, matched.is_some())
        };
        if let Some(error) = decision.error_ms {
            following.off_ms = Some(error);
            if following
                .last_off_sent
                .is_none_or(|at| now.saturating_duration_since(at) >= STATE_EVERY)
            {
                following.last_off_sent = Some(now);
                following.guest.link.send(&ToHost::Off {
                    n,
                    ms: i32::try_from(error).unwrap_or(i32::MAX),
                });
            }
        }
        if let (Some(learned), Some(log), Some(track)) = (decision.learned, &self.log, &matched) {
            log.write(
                SystemTime::now(),
                &delay_line(player_name(&track.identity), learned),
            );
        }
        if let (Some(file), Some(head)) = (&mut self.measure, current.head) {
            let action = match decision.action {
                None => String::new(),
                Some(Action::Load) => "load".to_owned(),
                Some(Action::Toggle) => "toggle".to_owned(),
                Some(Action::Seek(ms)) => {
                    format!("seek {ms} lead {}", following.follower.lead_ms())
                }
            };
            measure(
                file,
                "guest",
                n,
                head.playing,
                head.now_ms,
                now,
                Some(head.since),
                decision.error_ms,
                &action,
            );
        }
        let command = match decision.action {
            None => return Vec::new(),
            Some(Action::Load) => match matched {
                Some(track) => Command::PlayNow {
                    track,
                    origin: Origin::Pick,
                },
                None => return Vec::new(),
            },
            Some(Action::Toggle) => Command::TogglePlay,
            Some(Action::Seek(position_ms)) => Command::SeekCommit { position_ms },
        };
        let out = router.relay(Inbound::Command(command));
        // What this just loaded is the host's song, not the listener's.
        following.seen = Some(now_of(router, now).entry.map(|(id, _)| id));
        out
    }

    /// The lookups for the add-on supervisor since the last call: number, add-on source, the song's reference there.
    pub fn take_asks(&mut self) -> Vec<Ask> {
        std::mem::take(&mut self.asks)
    }

    /// What the guest's add-on found for lookup `lookup`. A song it gave may play; the guest's screen says why not, the host
    /// only hears that the guest doesn't have it.
    pub fn looked(&mut self, lookup: u32, looked: Looked, router: &mut Router) -> Vec<Outbound> {
        let now = Instant::now();
        let Role::Following(following) = &mut self.role else {
            return Vec::new();
        };
        // What another service found: only the host's recording counts, and only that song may play.
        let looked = match looked {
            Looked::Candidates(songs) => {
                let wanted = following.song.as_ref().map(|(_, song)| song);
                let picked = wanted.and_then(|wanted| {
                    pick_recording(
                        wanted,
                        songs.iter().map(|(track, isrc)| {
                            (
                                track,
                                Found {
                                    title: track.title.as_str(),
                                    artist: track.artist.as_str(),
                                    album: track.album.as_ref().map(|album| album.as_str()),
                                    duration_ms: track.duration_ms,
                                    isrc: isrc.as_deref(),
                                },
                            )
                        }),
                    )
                    .cloned()
                });
                picked.map_or(Looked::NotHere, Looked::Found)
            }
            other => other,
        };
        match following.lookups.answer(lookup, &looked, now) {
            Settled::Stale => return Vec::new(),
            // The next try or the next service goes from `follow`.
            Settled::Again => return self.follow(router, now),
            Settled::Done(_) => {}
        }
        if let Looked::Found(track) = looked {
            match track.identity {
                TrackIdentity::Catalog(_) => router.allow_apple_listen_track(&track),
                _ => router.allow_addon_track(&track),
            }
            following.matched = Some(track);
        }
        self.follow(router, now)
    }

    /// A guest's code that nobody used runs out with its room. A host with Banana 0.2.2 doesn't say so.
    fn drop_old_code(&mut self, now: Instant) {
        if let Role::Following(following) = &mut self.role {
            following
                .more
                .take_if(|(_, since)| now.saturating_duration_since(*since) >= net::CODE_LIFETIME);
        }
    }

    /// The page's status as JSON, when it changed since the page last heard it.
    pub fn take_status(&mut self) -> Option<String> {
        self.drop_old_code(Instant::now());
        let status = self.status();
        if self.shown.as_ref() == Some(&status) {
            return None;
        }
        self.shown = Some(status.clone());
        serde_json::to_string(&status).ok()
    }

    /// A person for the page. On this network only no picture is fetched or shown: the page draws the initial, and
    /// nothing reaches Banana's website.
    fn page_person(&self, person: Person, me: bool, over_internet: bool) -> PagePerson {
        PagePerson {
            id: person.id,
            name: person.name,
            handle: person.handle,
            pic: person.pic.filter(|_| over_internet).and_then(|pic| {
                if pic.starts_with("face:") {
                    return Some(pic);
                }
                let page = self.pictures.get(&pic).cloned();
                if page.is_none() {
                    self.wanted.borrow_mut().push(pic);
                }
                page
            }),
            host: person.host,
            me,
        }
    }

    fn status(&self) -> Status {
        let mut status = self.role_status();
        status.internet = self.place.is_some();
        // Offered while nothing runs; a session started since makes it old news.
        status.offer = self
            .offer
            .as_ref()
            .filter(|_| matches!(self.role, Role::Off | Role::Ended(..)))
            .map(|(offer, _)| offer.clone());
        status.over_internet = match &self.role {
            Role::Leading(leading) => leading.over_internet,
            Role::Following(following) => following.over_internet,
            Role::Off | Role::Ended(..) => false,
        };
        status
    }

    fn role_status(&self) -> Status {
        match &self.role {
            Role::Off => Status {
                state: "off",
                ..Status::default()
            },
            Role::Ended(role, end) => Status {
                state: if *end == End::Closed { "off" } else { "ended" },
                role: Some(role),
                reason: Some(reason(*end)),
                ..Status::default()
            },
            Role::Leading(leading) if !leading.joined => Status {
                state: "waiting",
                role: Some("host"),
                code: Some(leading.party.code().to_owned()),
                connected: Some(0),
                left: leading.wrong_left,
                ..Status::default()
            },
            Role::Leading(leading) => Status {
                state: "together",
                role: Some("host"),
                // `joined` is set only once the guest proved the code, and the role ends the moment its link does.
                connected: Some(leading.party.guests()),
                more: Some(leading.party.code().to_owned()).filter(|code| !code.is_empty()),
                // On this network every Mash shares one discovery port, so more people come only over the internet.
                can: Some(Can {
                    // Also while the room for one more person waits, so its code stays on screen.
                    invite: leading.over_internet
                        && (leading.party.waiting() || leading.party.room_for_more()),
                    add: true,
                }),
                rules: Some(Rules {
                    add: who_name(leading.add),
                    invite: who_name(leading.invite),
                }),
                people: Some(
                    leading
                        .party
                        .people(&host_person(&self.me), None)
                        .into_iter()
                        .map(|(person, me)| self.page_person(person, me, leading.over_internet))
                        .collect(),
                ),
                title: leading.song.as_ref().map(|song| song.title.clone()),
                artist: leading.song.as_ref().map(|song| song.artist.clone()),
                missing: leading.party.someone_lacks(leading.n),
                unshared: !leading.shared,
                untitled: leading.untitled,
                off_ms: leading.off_ms,
                ..Status::default()
            },
            Role::Following(following) if !following.joined => Status {
                state: "joining",
                role: Some("guest"),
                ..Status::default()
            },
            Role::Following(following) => {
                let song = following.song.as_ref().map(|(_, song)| song);
                // A song from a service shows as the guest's own add-on names it, so a host can't call one song another.
                let found = following
                    .matched
                    .as_ref()
                    .filter(|_| song.is_some_and(|song| song.service.is_some()));
                let looked = following.song.as_ref().is_some_and(|(n, song)| {
                    song.service.is_none() || following.lookups.settled(*n)
                });
                let title = found
                    .map(|track| track.title.as_str().to_owned())
                    .or_else(|| song.map(|song| song.title.clone()));
                let artist = found
                    .map(|track| track.artist.as_str().to_owned())
                    .or_else(|| song.map(|song| song.artist.clone()));
                let status = Status {
                    state: "together",
                    role: Some("guest"),
                    unshared: following.song.is_none() && following.state.is_some(),
                    queue: following.heard.rev.map(|_| following.heard.items()),
                    host_repeat: following.heard.repeat.map(repeat_name),
                    more: following.more.as_ref().map(|(code, _)| code.clone()),
                    can: Some(Can {
                        invite: following.over_internet
                            && following.invite_all
                            && following.people.len() < party::MAX_PEOPLE,
                        add: following.add_all,
                    }),
                    rules: following.heard.repeat.map(|_| Rules {
                        add: if following.add_all { "all" } else { "host" },
                        invite: if following.invite_all { "all" } else { "host" },
                    }),
                    people: (!following.people.is_empty()).then(|| {
                        following
                            .people
                            .iter()
                            .map(|person| {
                                let you = person.you;
                                self.page_person(person.clone(), you, following.over_internet)
                            })
                            .collect()
                    }),
                    added: following.heard.adds.answer,
                    ..Status::default()
                };
                if let Some((own_title, own_artist)) = &following.own {
                    // What is said about the host's song (missing, why, its service) would read as the guest's own.
                    return Status {
                        title: Some(own_title.clone()),
                        artist: Some(own_artist.clone()),
                        own: true,
                        // Up next is what this side plays next: its own queue.
                        queue: None,
                        host_repeat: None,
                        host_song: title.zip(artist).map(|(title, artist)| HostSong {
                            title,
                            artist,
                            id: following.matched.as_ref().and_then(|track| {
                                match &track.identity {
                                    TrackIdentity::Local(id) => Some(id.as_str().to_owned()),
                                    _ => None,
                                }
                            }),
                        }),
                        ..status
                    };
                }
                Status {
                    title,
                    artist,
                    missing: song.is_some()
                        && following.matched.is_none()
                        && (looked || following.lookups.why().is_some()),
                    why: following.lookups.why().map(missing_name),
                    service: song.and_then(service_name),
                    off_ms: following.off_ms,
                    ..status
                }
            }
        }
    }

    /// The session ends with Banana.
    pub fn shut(&mut self) {
        self.close();
    }

    /// This build reaches Banana's server, so a Mash can go over the internet and friends can be invited.
    pub fn internet_able(&self) -> bool {
        self.place.is_some()
    }

    /// A friend was invited: a Mash over the internet starts, unless one already waits for its guest. In a running one
    /// of this host, a room opens for one more person.
    pub fn mash_host(&mut self) {
        if matches!(&self.role, Role::Leading(leading) if leading.over_internet && leading.joined) {
            self.more();
            return;
        }
        let waiting = matches!(&self.role, Role::Leading(leading) if leading.over_internet && !leading.joined);
        if !waiting && self.place.is_some() {
            self.page(PageRequest::Host { internet: true });
        }
    }

    /// Join on an invite card: the code came sealed to this Banana and never went through the page.
    pub fn mash_join(&mut self, code: &str) {
        if self.place.is_some() && relay::parse_code(code).is_some() {
            self.page(PageRequest::Join(code.to_owned()));
        }
    }

    /// Where a Mash stands, for invites.
    pub fn mash_phase(&self) -> MashPhase<'_> {
        match &self.role {
            Role::Leading(leading) if !leading.joined => {
                if !leading.over_internet {
                    MashPhase::Off
                } else if leading.party.code().is_empty() {
                    MashPhase::Starting
                } else {
                    MashPhase::Waiting(leading.party.code())
                }
            }
            // A room for one more person: an invite carries its code.
            Role::Leading(leading) if leading.over_internet && leading.party.waiting() => {
                match leading.party.code() {
                    "" => MashPhase::Starting,
                    code => MashPhase::Waiting(code),
                }
            }
            Role::Leading(_) | Role::Following(_) => MashPhase::Together,
            Role::Off | Role::Ended(..) => MashPhase::Off,
        }
    }
}

/// Where a Mash stands, for the account's invites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MashPhase<'a> {
    /// None runs, or one on this network only.
    Off,
    /// One over the internet waits for its code from Banana's server.
    Starting,
    /// It waits for a guest with this code.
    Waiting(&'a str),
    /// A guest is in, or this Banana is one.
    Together,
}

/// One line of the measurement file: wall clock (µs since 1970), side, song, playing, position now (ms), age of the
/// engine's reading (ms), the guest's own estimate of the gap (ms), and what the guest did about it.
#[expect(clippy::too_many_arguments, reason = "one column each")]
fn measure(
    file: &mut File,
    side: &str,
    n: u32,
    playing: bool,
    pos: i64,
    now: Instant,
    since: Option<Duration>,
    error: Option<i64>,
    action: &str,
) {
    // The wall clock read as close to `now` as possible, so two copies on one PC can be compared.
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_micros())
        .saturating_sub(Instant::now().saturating_duration_since(now).as_micros());
    let _ = writeln!(
        file,
        "{wall},{side},{n},{},{pos},{},{},{action}",
        u8::from(playing),
        since.map_or(String::new(), |since| since.as_millis().to_string()),
        error.map_or(String::new(), |error| error.to_string()),
    );
}

/// Where the measurements of a copy go, for the proof scripts.
pub fn measure_path(data_dir: &Path) -> PathBuf {
    data_dir.join(MEASURE_FILE)
}

/// Whether `title` is a song's own and not the name of its file `path` (or the library's "Unknown Title"). A long name
/// comes cut from the page, so a long title that begins a file name longer than the cut counts as the file's name.
fn own_title(path: &Path, title: &str) -> bool {
    let fold = |text: &str| -> String {
        text.chars()
            .flat_map(char::to_lowercase)
            .filter(|c| c.is_alphanumeric())
            .collect()
    };
    let long = title.chars().count() >= wire::MAX_TEXT_CHARS / 2;
    let title = fold(title);
    let file = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| {
            let cut = long && stem.chars().count() > wire::MAX_TEXT_CHARS;
            let stem = fold(stem);
            stem == title || cut && stem.starts_with(&title)
        });
    !title.is_empty() && !file && title != "unknowntitle"
}

/// What the host shares of the song with identity `identity`: `Some(None)` for a song of the PC, `Some(service)` for a
/// Spotify or SoundCloud track or, with the `listen-apple` switch, an Apple Music catalogue song, and `None` for anything
/// else (a library upload, a SoundCloud playlist).
fn shared_service(identity: &TrackIdentity) -> Option<Option<ServiceSong>> {
    match identity {
        TrackIdentity::Local(_) => Some(None),
        TrackIdentity::Addon(track) if track.source() == Service::Spotify.source() => {
            ServiceSong::new(Service::Spotify, track.id()).map(Some)
        }
        TrackIdentity::SoundCloud(link) if !link.is_playlist() => {
            ServiceSong::new(Service::Soundcloud, link.as_str()).map(Some)
        }
        #[cfg(feature = "listen-apple")]
        TrackIdentity::Catalog(id) => ServiceSong::new(Service::Apple, id.as_str()).map(Some),
        _ => None,
    }
}

/// Sends a lookup of an Apple Music song to the listener's own Apple Music, in its own storefront. The answer when it is
/// known at once; otherwise it comes later through [`apple_looked`].
pub fn ask_apple(router: &mut Router, lookup: u32, song: &str) -> Option<Looked> {
    // Without the switch this Banana plays no Apple Music song for Listen together.
    if !cfg!(feature = "listen-apple") {
        return Some(Looked::NotHere);
    }
    // Only a catalogue number in the one form the wire takes, never a library id.
    let Some(song) =
        ServiceSong::new(Service::Apple, song).and_then(|song| CatalogId::new(&song.id).ok())
    else {
        return Some(Looked::NotHere);
    };
    router.ask_apple_listen(lookup, song).map(apple_looked)
}

/// Asks the listener's own Apple Music to find a song the host plays from another service: by its ISRC, or a search for
/// `term`. The answer when it is known at once; otherwise it comes later through [`apple_looked`] as the songs found.
pub fn ask_apple_find(
    router: &mut Router,
    lookup: u32,
    isrc: Option<String>,
    term: String,
) -> Option<Looked> {
    if !cfg!(feature = "listen-apple") {
        return Some(Looked::NoService);
    }
    // Only the twelve checked characters: the wire took nothing else.
    let isrc =
        isrc.filter(|code| banana_listen::wire::isrc(code).as_deref() == Some(code.as_str()));
    router
        .ask_apple_listen_find(lookup, isrc, term)
        .map(apple_looked)
}

/// What the listener's Apple Music found, as Listen together tells it.
pub fn apple_looked(found: AppleListenFound) -> Looked {
    match found {
        AppleListenFound::Song(track) => Looked::Found(*track),
        AppleListenFound::NotHere => Looked::NotHere,
        AppleListenFound::Off => Looked::NoService,
        AppleListenFound::NotConnected => Looked::SignedOut,
        AppleListenFound::Failed => Looked::Failed,
        AppleListenFound::Limited => Looked::Limited,
        AppleListenFound::Candidates(songs) => Looked::Candidates(songs),
    }
}

/// The limits for the player that plays `identity`.
fn tuning_for(identity: &TrackIdentity) -> Tuning {
    match identity {
        TrackIdentity::Catalog(_) => Tuning::APPLE,
        TrackIdentity::SoundCloud(_) => Tuning::SOUNDCLOUD,
        // Spotify keeps these until its player is measured with a real account.
        _ => Tuning::LOCAL,
    }
}

/// The kind of player, for the copy's log. Never the song.
fn player_name(identity: &TrackIdentity) -> &'static str {
    match identity {
        TrackIdentity::Local(_) => "local",
        TrackIdentity::Catalog(_) | TrackIdentity::LibraryUpload(_) => "apple",
        TrackIdentity::SoundCloud(_) => "soundcloud",
        TrackIdentity::Addon(track) if track.source() == Service::Spotify.source() => "spotify",
        TrackIdentity::Addon(_) => "add-on",
    }
}

/// One line of the copy's log about how the guest's player starts and seeks: the kind of player and times, nothing else.
fn delay_line(player: &str, learned: Learned) -> String {
    match learned {
        Learned::Started { ms } => format!("listen {player} start {ms} ms"),
        Learned::Seeked { lead_ms, missed_ms } => format!(
            "listen {player} seek took {} ms (aimed {lead_ms} ms ahead, heard {missed_ms} ms off)",
            lead_ms - missed_ms
        ),
    }
}

fn service_name(song: &Song) -> Option<&'static str> {
    song.service.as_ref().map(|service| service.source.source())
}

fn missing_name(why: Missing) -> &'static str {
    match why {
        Missing::NoService => "noService",
        Missing::SignedOut => "signedOut",
        Missing::NotHere => "notHere",
        Missing::TooMany => "tooMany",
        Missing::SlowDown => "slowDown",
        Missing::Failed => "failed",
        Missing::NoRecording => "noRecording",
    }
}

/// How many lookups went out in the last [`LOOKUP_WINDOW`]. Older ones are forgotten.
fn in_window(recent: &mut VecDeque<Instant>, now: Instant) -> usize {
    while recent
        .front()
        .is_some_and(|at| now.saturating_duration_since(*at) >= LOOKUP_WINDOW)
    {
        recent.pop_front();
    }
    recent.len()
}

/// Counts a lookup at `now` when fewer than [`LOOKUP_CAP`] went out in the last [`LOOKUP_WINDOW`].
fn under_cap(recent: &mut VecDeque<Instant>, now: Instant) -> bool {
    if in_window(recent, now) >= LOOKUP_CAP {
        return false;
    }
    recent.push_back(now);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spotify_song(n: u32) -> ServiceSong {
        ServiceSong::new(Service::Spotify, &format!("spotify:track:{n:0>22}")).unwrap()
    }

    /// A Spotify song the guest loaded may take seconds to start. Until its add-on says it plays, the guest reads no place
    /// in it, so `follow` waits ("nothing to decide until it is heard") instead of taking it for paused and toggling it.
    #[test]
    fn an_add_on_song_that_has_not_started_has_no_place_for_the_guest() {
        use banana_core::ids::AddonTrackRef;
        use banana_core::player::{PlayerCommand, PlayerReport};
        let track = TrackMeta {
            identity: TrackIdentity::Addon(
                AddonTrackRef::new("spotify", "spotify:track:4uLU6hMCjMI75M1A2tKUQC").unwrap(),
            ),
            library_id: None,
            title: "Night Drive".to_owned().into(),
            artist: "Band".to_owned().into(),
            album: None,
            duration_ms: Some(200_000),
        };
        let mut router = Router::new(banana_host::HostMode::Demo);
        router.enable_addons();
        router.allow_addon_track(&track);
        router.relay(Inbound::Command(Command::PlayNow {
            track: track.clone(),
            origin: Origin::Pick,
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
        // Well past the 0.6 s after which a guest would toggle a song it takes for paused.
        let later = Instant::now() + Duration::from_secs(2);
        let waiting = now_of(&router, later);
        assert_eq!(waiting.entry.as_ref().map(|(id, _)| *id), Some(entry));
        assert!(
            waiting.head.is_none(),
            "loading: no place, so the guest waits"
        );

        router.report_addon(PlayerReport::Started { entry });
        router.report_addon(PlayerReport::Position {
            entry,
            position_ms: 1000,
        });
        let head = now_of(&router, Instant::now())
            .head
            .expect("heard once it plays");
        assert!(head.playing);
        assert_eq!(head.heard_ms, 1000);
    }

    /// The host's player starts again under the song. The guests count its time on by themselves, so they hear at once that
    /// it stands still, and where, and again once it plays.
    #[test]
    fn the_guests_wait_while_the_hosts_player_starts_again() {
        use banana_core::player::PlayerReport;
        let mut router = Router::new(banana_host::HostMode::Demo);
        router.enable_addons();
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting_on(&mut listen, false);
        listen.host_event(0, Event::Joined, &mut router);
        click(&mut router, &spotify_track(1, "Night Drive"));
        let entry = now_of(&router, Instant::now()).entry.expect("a song").0;
        let told = |listen: &mut Listen, router: &Router, ms| {
            let now = Instant::now() + Duration::from_millis(ms);
            listen.lead(router, now);
            match &listen.role {
                Role::Leading(leading) => leading.sent.map(|(playing, pos, _)| (playing, pos)),
                _ => panic!("not hosting"),
            }
        };
        let plays_at = |router: &mut Router, position_ms| {
            router.report_addon(PlayerReport::Started { entry });
            router.report_addon(PlayerReport::Position { entry, position_ms });
        };
        assert_eq!(
            told(&mut listen, &router, 0),
            None,
            "a new song: not heard yet"
        );
        plays_at(&mut router, 42_000);
        assert!(matches!(
            told(&mut listen, &router, 0),
            Some((true, 42_000..43_000))
        ));
        router.report_addon(PlayerReport::Loading { entry });
        assert_eq!(told(&mut listen, &router, 0), Some((false, 42_000)));
        assert_eq!(told(&mut listen, &router, 9_000), Some((false, 42_000)));
        router.relay(Inbound::Command(Command::SeekCommit {
            position_ms: 90_000,
        }));
        assert_eq!(told(&mut listen, &router, 9_500), Some((false, 90_000)));
        plays_at(&mut router, 90_000);
        assert!(matches!(
            told(&mut listen, &router, 0),
            Some((true, 90_000..91_000))
        ));
        // Repeat one starts from the beginning: the guests hear of it once it plays, as before.
        router.relay(Inbound::Command(Command::SeekCommit { position_ms: 0 }));
        router.report_addon(PlayerReport::Loading { entry });
        assert!(stands_at(&router).is_none());
    }

    /// A Mash kept playing the same song again and again until somebody skipped. A guest's copy that ended a few seconds
    /// before the host's song got a Play, which starts an ended song from its beginning.
    #[test]
    fn a_guests_copy_that_ended_before_the_hosts_song_is_not_started_again() {
        let ended = LocalState {
            on_song: true,
            playing: false,
            pos_ms: 200_000,
            at_us: 0,
        };
        for host_at in [195_000, 190_000, 199_000, 230_000] {
            assert!(
                leave_at_end(host_at, Some(200_000), &ended),
                "host at {host_at} ms: the copy that ended stays ended"
            );
        }
        // The host went back in the song: the copy follows it there.
        assert!(!leave_at_end(60_000, Some(200_000), &ended));
        // Paused in the middle, or still playing near the end: the follower decides as always.
        let paused = LocalState {
            pos_ms: 100_000,
            ..ended
        };
        assert!(!leave_at_end(100_500, Some(200_000), &paused));
        let playing = LocalState {
            playing: true,
            pos_ms: 199_000,
            ..ended
        };
        assert!(!leave_at_end(199_000, Some(200_000), &playing));
        // The host's last seconds, with the guest's copy not playing: left alone, as before.
        let elsewhere = LocalState {
            on_song: false,
            pos_ms: 0,
            ..ended
        };
        assert!(leave_at_end(199_000, Some(200_000), &elsewhere));
        assert!(
            !leave_at_end(195_000, None, &ended),
            "no length: nothing known"
        );
    }

    #[test]
    fn a_song_named_after_its_file_is_never_sent() {
        let path = Path::new("Holiday at Sam's 2026.flac");
        assert!(own_title(path, "Blue Monday"), "a title of its own");
        assert!(!own_title(path, "Holiday at Sam's 2026"), "the file's name");
        assert!(
            !own_title(path, "holiday at sams 2026"),
            "the file's name in other case and marks"
        );
        assert!(!own_title(path, "Unknown Title"));
        assert!(!own_title(path, " "));
        // A long file name comes cut, from the page and in `Song::bounded`: it is still the file's name.
        let long = format!("{}.flac", "Holiday at Sam's, 2026. ".repeat(10));
        let cut = Song::bounded(&long, "", None, None).title;
        assert!(!own_title(Path::new(&long), &cut));
        assert!(!own_title(Path::new(&long), &cut[..190]));
        assert!(
            own_title(Path::new(&long), "Holiday"),
            "a short title of its own may begin the file's name"
        );
        let mut listen = Listen::new(mpsc::channel().0, None);
        let id = LocalId::parse(&format!("l.{}", "a".repeat(32))).unwrap();
        assert!(
            !(listen.own_title)(&id, "Blue Monday"),
            "nothing goes before the paths are given"
        );
        listen.read_titles_from(None);
        assert!(
            !(listen.own_title)(&id, "Blue Monday"),
            "without the library's paths nothing goes"
        );
    }

    fn spotify_track(n: u32, title: &str) -> TrackMeta {
        use banana_core::ids::AddonTrackRef;
        TrackMeta {
            identity: TrackIdentity::Addon(
                AddonTrackRef::new("spotify", &format!("spotify:track:{n:0>22}")).unwrap(),
            ),
            library_id: None,
            title: title.to_owned().into(),
            artist: "Band".to_owned().into(),
            album: None,
            duration_ms: Some(200_000),
        }
    }

    /// A guest saw an empty queue in a Mash while the host saw its own.
    #[test]
    fn the_host_shares_its_songs_up_next_and_its_repeat() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        router.enable_addons();
        let tracks: Vec<TrackMeta> = ["Now", "Next", "Later"]
            .iter()
            .enumerate()
            .map(|(n, title)| spotify_track(u32::try_from(n).unwrap(), title))
            .collect();
        for track in &tracks {
            router.allow_addon_track(track);
        }
        router.relay(Inbound::Command(Command::PlayNow {
            track: tracks[0].clone(),
            origin: Origin::Pick,
        }));
        for track in tracks[1..].iter().rev() {
            router.relay(Inbound::Command(Command::PlayNext {
                track: track.clone(),
            }));
        }
        router.relay(Inbound::Command(Command::SetRepeat {
            mode: RepeatMode::One,
        }));
        let own: OwnTitle = Box::new(|_, _| false);
        let (queue, repeat) = host_queue(&router, &own);
        let titles: Vec<&str> = queue.iter().map(|song| song.song.title.as_str()).collect();
        assert_eq!(titles, ["Next", "Later"], "up next, not the song playing");
        assert!(queue.iter().all(|song| song.song.service.is_some()));
        assert_eq!(repeat, Repeat::One);
    }

    #[test]
    fn a_changed_queue_goes_once_in_paced_parts_and_the_guest_puts_them_together() {
        let song = |id: u32, title: &str| QueueSong {
            id,
            song: Song::bounded(title, "Band", None, Some(200_000)),
            by: (id == 2).then_some(1),
        };
        let mut share = Share::default();
        let start = Instant::now();
        share.queue(vec![song(1, "Next"), song(2, "Later")], start);
        let (_, first) = share.next_part(start).expect("a part goes at once");
        assert_eq!(share.next_part(start + Duration::from_millis(10)), None);
        // The same queue again: nothing new goes.
        share.queue(
            vec![song(1, "Next"), song(2, "Later")],
            start + QUEUE_PART_GAP,
        );
        assert_eq!(share.next_part(start + QUEUE_PART_GAP), None);
        let mut heard = Heard::default();
        let ToGuest::Queue {
            rev,
            from,
            total,
            songs,
        } = first
        else {
            panic!("a queue part");
        };
        heard.part(rev, from, total, songs);
        assert_eq!(
            heard.items(),
            [
                QueueItem {
                    id: "q1".into(),
                    title: "Next".into(),
                    artist: "Band".into(),
                    by: None
                },
                QueueItem {
                    id: "q2".into(),
                    title: "Later".into(),
                    artist: "Band".into(),
                    by: Some("p1".into())
                },
            ]
        );
        // A shorter, newer queue replaces it; an emptied one leaves nothing.
        let later = start + Duration::from_secs(2);
        share.queue(vec![song(2, "Later")], later);
        let Some((
            _,
            ToGuest::Queue {
                rev,
                from,
                total,
                songs,
            },
        )) = share.next_part(later)
        else {
            panic!("the new queue");
        };
        heard.part(rev, from, total, songs);
        assert_eq!(heard.items().len(), 1);
        share.queue(Vec::new(), later + Duration::from_secs(2));
        let Some((
            _,
            ToGuest::Queue {
                rev,
                from,
                total,
                songs,
            },
        )) = share.next_part(later + Duration::from_secs(2))
        else {
            panic!("the empty queue");
        };
        heard.part(rev, from, total, songs);
        assert!(heard.items().is_empty());
    }

    /// The server closes a room past 8 MiB an hour: a full queue that changes every second must not get there.
    #[test]
    fn a_long_queue_that_keeps_changing_goes_a_few_times_a_minute_and_its_last_change_arrives() {
        let queue = |change: u32| -> Vec<QueueSong> {
            (0..50)
                .map(|n| QueueSong {
                    id: change + n,
                    song: Song::bounded(
                        &format!("A Song With A Usual Title {}", change + n),
                        "Some Artist & Another",
                        Some("The Album It Is On"),
                        Some(200_000),
                    )
                    .on(Some(spotify_song(change + n))),
                    by: None,
                })
                .collect()
        };
        let (mut share, start) = (Share::default(), Instant::now());
        let mut revs = BTreeSet::new();
        let mut bytes = 0;
        for change in 0..60 {
            let now = start + Duration::from_secs(change.into());
            share.queue(queue(change), now);
            for turn in 0..4 {
                if let Some((_, part)) = share.next_part(now + QUEUE_PART_GAP * turn) {
                    bytes += serde_json::to_vec(&part).unwrap().len();
                    let ToGuest::Queue { rev, .. } = part else {
                        panic!("a queue part");
                    };
                    revs.insert(rev);
                }
            }
        }
        assert!((1..=6).contains(&revs.len()), "{revs:?}");
        assert!(bytes < 100_000, "{bytes} bytes in a minute");
        // Once it is calm, the newest queue goes.
        share.queue(queue(59), start + Duration::from_secs(120));
        assert_eq!(share.sent.as_ref(), Some(&queue(59)));
    }

    /// Fifty songs with the longest names the wire takes: the biggest queue there is.
    fn biggest_queue(id: u32) -> Vec<QueueSong> {
        let long = "\u{4e2d}".repeat(200);
        let song = Song::bounded(&long, &long, Some(&long), Some(200_000));
        (0..50)
            .map(|n| QueueSong {
                id: id + n,
                song: song.clone(),
                by: None,
            })
            .collect()
    }

    #[test]
    fn a_new_guest_gets_the_queue_alone_and_at_once_and_a_change_still_goes_to_everybody() {
        let (mut share, start) = (Share::default(), Instant::now());
        // Everything `share` has to send by `until`, from `from` on.
        fn drain(share: &mut Share, from: Instant, parts: u32) -> Vec<(Option<u8>, ToGuest)> {
            (0..parts)
                .filter_map(|n| share.next_part(from + QUEUE_PART_GAP * n))
                .collect()
        }
        share.welcome(0, false);
        share.queue(biggest_queue(1), start);
        let all = share.out.len() as u32;
        assert!(all > 4, "{all} parts");
        // The second guest comes while the first still gets its parts.
        assert_eq!(drain(&mut share, start, 3).len(), 3);
        share.welcome(1, true);
        let now = start + QUEUE_PART_GAP * 3;
        share.queue(biggest_queue(1), now);
        let went = drain(&mut share, now, 2 * all);
        let (alone, everybody): (Vec<_>, Vec<_>) =
            went.into_iter().partition(|(room, _)| room.is_some());
        assert!(alone.iter().all(|(room, _)| *room == Some(1)));
        assert_eq!(alone.len() as u32, all, "the whole queue for the new guest");
        assert_eq!(everybody.len() as u32, all - 3, "the first guest's rest");
        let mut heard = Heard::default();
        for (_, part) in alone.into_iter().chain(everybody) {
            let ToGuest::Queue {
                rev,
                from,
                total,
                songs,
            } = part
            else {
                panic!("a queue part");
            };
            heard.part(rev, from, total, songs);
        }
        assert_eq!(heard.items().len(), 50);
        // The queue changes in the quiet time after such a long one: a third guest gets what the others have at once,
        // and the change goes to all of them when its time has come.
        let now = start + Duration::from_secs(20);
        share.queue(biggest_queue(100), now);
        share.welcome(2, true);
        let went = drain(&mut share, now, 2 * all);
        assert_eq!(went.len() as u32, all);
        assert!(
            went.iter()
                .all(|(room, part)| *room == Some(2)
                    && matches!(part, ToGuest::Queue { rev: 1, .. }))
        );
        let quiet = share.quiet_until.expect("a long queue went");
        share.queue(biggest_queue(100), quiet);
        let went = drain(&mut share, quiet, 2 * all);
        assert_eq!(went.len() as u32, all);
        assert!(went.iter().all(|(room, part)| room.is_none()
            && matches!(part, ToGuest::Queue { rev: 2, .. })));
        // Nobody there but the new guest: the queue as it is now, without the wait.
        share.welcome(3, false);
        share.queue(biggest_queue(200), quiet);
        assert!(matches!(
            share.next_part(quiet + Duration::from_secs(60)),
            Some((None, ToGuest::Queue { rev: 3, .. }))
        ));
    }

    /// The server counts 8 MiB an hour for each guest's room, and lets a host open 30 rooms in ten minutes.
    #[test]
    fn people_who_come_and_go_don_t_use_up_the_limit_of_the_guest_who_stays() {
        let (mut share, start) = (Share::default(), Instant::now());
        share.welcome(0, false);
        let mut stays = 0;
        for step in 0..4 * 3600_u32 {
            let now = start + QUEUE_PART_GAP * step;
            // Every 20 seconds somebody else comes in, and the host's queue changes every second.
            if step % 80 == 79 {
                share.welcome(u8::try_from(step / 80 % 200 + 1).unwrap(), true);
            }
            if step % 4 == 0 {
                share.queue(biggest_queue(step), now);
            }
            if let Some((None, part)) = share.next_part(now) {
                // Sealed and written as text, in the server's message.
                stays += (serde_json::to_vec(&part).unwrap().len() + 16).div_ceil(3) * 4 + 64;
            }
        }
        assert!(stays > 1024 * 1024, "changes still arrive: {stays} bytes");
        assert!(stays < 5 * 1024 * 1024, "{stays} bytes in an hour");
    }

    #[test]
    fn a_guest_who_joins_or_comes_back_gets_the_hosts_queue_and_the_others_don_t_again() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        router.enable_addons();
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting(&mut listen);
        let queues = |listen: &mut Listen| -> Vec<u8> {
            party(listen)
                .heard
                .drain(..)
                .filter(|(_, kind)| *kind == "queue")
                .map(|(room, _)| room)
                .collect()
        };
        let mut now = Instant::now();
        listen.host_event(0, Event::Joined, &mut router);
        assert_eq!(queues(&mut listen), [0], "the first guest");
        add(&mut listen, &mut router, 0, 1, spotify_wire(1, "Next"));
        now += Duration::from_secs(30);
        listen.lead(&router, now);
        assert_eq!(queues(&mut listen), [0], "a change");
        // A second guest, who leaves and comes back in a new room, as after a lost connection.
        for _ in 0..2 {
            let next = party(&mut listen).next_id();
            party(&mut listen).add(party::tests::room());
            listen.host_event(next, Event::Joined, &mut router);
            now += Duration::from_secs(30);
            listen.lead(&router, now);
            assert_eq!(queues(&mut listen), [next], "only the guest who came in");
            assert_eq!(party(&mut listen).ended(next), party::Gone::One);
        }
        // Two there: a change goes to both.
        let next = party(&mut listen).next_id();
        party(&mut listen).add(party::tests::room());
        listen.host_event(next, Event::Joined, &mut router);
        now += Duration::from_secs(30);
        listen.lead(&router, now);
        queues(&mut listen);
        add(&mut listen, &mut router, 0, 2, spotify_wire(2, "Later"));
        now += Duration::from_secs(30);
        listen.lead(&router, now);
        assert_eq!(queues(&mut listen), [0, next]);
    }

    fn hosting(listen: &mut Listen) {
        hosting_on(listen, true);
    }

    fn hosting_on(listen: &mut Listen, over_internet: bool) {
        listen.role = Role::Leading(Box::new(Leading {
            party: Party::new(party::tests::room()),
            over_internet,
            joined: false,
            n: 0,
            entry: None,
            announced: false,
            shared: false,
            untitled: false,
            song: None,
            sent: None,
            off_ms: None,
            wrong_left: None,
            share: Share::default(),
            add: Who::All,
            invite: Who::Host,
            people_sent: None,
            people_at: None,
        }));
    }

    #[test]
    fn everybody_hears_everybody_s_name_each_guest_marked_and_the_host_first() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let mut listen = Listen::new(mpsc::channel().0, None);
        listen.set_me(Some(" Nate "), Some("nate"), Some("face:2"));
        hosting(&mut listen);
        listen.host_event(0, Event::Joined, &mut router);
        let next = party(&mut listen).next_id();
        party(&mut listen).add(party::tests::room());
        listen.host_event(next, Event::Joined, &mut router);
        listen.host_event(
            0,
            Event::Message(ToHost::Me {
                name: "Ana".into(),
                handle: Some("ana".into()),
                pic: Some("/media/p/AAAAAAAAAAAAAAAAAAAAA_.jpg".into()),
            }),
            &mut router,
        );
        party(&mut listen).heard.clear();
        listen.lead(&router, Instant::now() + PEOPLE_GAP);
        let heard: Vec<_> = party(&mut listen)
            .heard
            .drain(..)
            .filter(|(_, kind)| *kind == "people")
            .collect();
        assert_eq!(
            heard,
            [(0, "people"), (next, "people")],
            "each guest gets its own list"
        );
        let people = listen.status().people.unwrap();
        let names: Vec<_> = people
            .iter()
            .map(|p| (p.name.as_str(), p.host, p.me))
            .collect();
        assert_eq!(
            names,
            [
                ("Nate", true, true),
                ("Ana", false, false),
                ("Guest 2", false, false)
            ]
        );
        assert_eq!(
            people[0].pic.as_deref(),
            Some("face:2"),
            "a drawn face needs no download"
        );
        assert_eq!(
            people[1].pic, None,
            "a site picture waits for the account's fetcher"
        );
        // Nothing changed: the list doesn't go again.
        listen.lead(&router, Instant::now() + 2 * PEOPLE_GAP);
        assert!(
            !party(&mut listen)
                .heard
                .iter()
                .any(|(_, kind)| *kind == "people")
        );
    }

    /// The server ends a Mash past 20 messages a second, so one guest's many names must not reach the others one by one.
    #[test]
    fn a_guest_that_keeps_changing_its_name_costs_the_others_one_list_in_a_gap() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting(&mut listen);
        listen.host_event(0, Event::Joined, &mut router);
        let start = Instant::now() + PEOPLE_GAP;
        listen.lead(&router, start);
        party(&mut listen).heard.clear();
        for n in 0..40 {
            listen.host_event(
                0,
                Event::Message(ToHost::Me {
                    name: format!("Name {n}"),
                    handle: None,
                    pic: None,
                }),
                &mut router,
            );
            listen.lead(&router, start + Duration::from_millis(25 * n));
        }
        let lists = |listen: &mut Listen| {
            let heard = &party(listen).heard;
            heard.iter().filter(|(_, kind)| *kind == "people").count()
        };
        assert!(lists(&mut listen) <= 1, "{}", lists(&mut listen));
        party(&mut listen).heard.clear();
        listen.lead(&router, start + 2 * PEOPLE_GAP);
        assert_eq!(
            lists(&mut listen),
            1,
            "the last name goes once the gap is over"
        );
        let Role::Leading(leading) = &listen.role else {
            panic!("hosting");
        };
        let sent = leading.people_sent.as_ref().expect("a list");
        assert!(sent.iter().any(|person| person.name == "Name 39"));
    }

    /// The lists sent to each room since the last look, and the names in the newest one.
    fn lists_and_names(listen: &mut Listen) -> (Vec<u8>, Vec<String>) {
        let rooms = std::mem::take(&mut party(listen).heard)
            .into_iter()
            .filter_map(|(room, kind)| (kind == "people").then_some(room))
            .collect();
        let Role::Leading(leading) = &listen.role else {
            panic!("hosting");
        };
        let sent = leading.people_sent.iter().flatten();
        (rooms, sent.map(|person| person.name.clone()).collect())
    }

    fn named(name: &str) -> Event<ToHost> {
        Event::Message(ToHost::Me {
            name: name.into(),
            handle: None,
            pic: None,
        })
    }

    #[test]
    fn a_minute_of_new_names_costs_the_others_twelve_lists_and_the_last_one_arrives() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting(&mut listen);
        listen.host_event(0, Event::Joined, &mut router);
        let start = Instant::now() + PEOPLE_GAP;
        lists_and_names(&mut listen);
        // Twenty names a second for a minute, as many as the server lets through. They are set without the step that a
        // message takes at the real time, so that only the times below count.
        for n in 0..1200 {
            party(&mut listen).set_me(0, format!("Name {n}"), None, None);
            listen.lead(&router, start + Duration::from_millis(50 * n));
        }
        let (rooms, _) = lists_and_names(&mut listen);
        assert_eq!(rooms.len(), 12, "one list every five seconds");
        listen.lead(&router, start + Duration::from_secs(60) + PEOPLE_GAP);
        let (rooms, names) = lists_and_names(&mut listen);
        assert_eq!(rooms, [0]);
        assert_eq!(names, ["Host", "Name 1199"]);
    }

    #[test]
    fn somebody_who_joins_or_gives_a_name_right_after_a_list_is_in_the_next_one_for_everybody() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting(&mut listen);
        // The first guest comes: a list goes at once. Its name follows, and then a second guest with a name.
        listen.host_event(0, Event::Joined, &mut router);
        let first = Instant::now();
        assert_eq!(lists_and_names(&mut listen).0, [0]);
        listen.host_event(0, named("Ana"), &mut router);
        let second = party(&mut listen).next_id();
        party(&mut listen).add(party::tests::room());
        listen.host_event(second, Event::Joined, &mut router);
        // The song doesn't wait for the list.
        assert!(
            party(&mut listen)
                .heard
                .iter()
                .any(|(room, kind)| *room == second && matches!(*kind, "song" | "nothing"))
        );
        listen.host_event(second, named("Ben"), &mut router);
        assert!(lists_and_names(&mut listen).0.is_empty(), "within the gap");
        listen.lead(&router, first + PEOPLE_GAP);
        let (rooms, names) = lists_and_names(&mut listen);
        assert_eq!(
            rooms,
            [0, second],
            "one list with both names, also to the new guest"
        );
        assert_eq!(names, ["Host", "Ana", "Ben"]);
    }

    #[test]
    fn on_this_network_only_no_picture_is_asked_for_or_shown() {
        let mut listen = Listen::new(mpsc::channel().0, None);
        listen.set_me(
            Some("Nate"),
            None,
            Some("/media/p/AAAAAAAAAAAAAAAAAAAAA_.jpg"),
        );
        hosting_on(&mut listen, false);
        let mut router = Router::new(banana_host::HostMode::Demo);
        listen.host_event(0, Event::Joined, &mut router);
        let people = listen.status().people.unwrap();
        assert_eq!(people[0].pic, None);
        assert!(
            listen.wanted_pictures().is_empty(),
            "nothing asked of Banana's website"
        );
        // Over the internet the same picture is asked for, and shows once the account has it.
        hosting_on(&mut listen, true);
        listen.host_event(0, Event::Joined, &mut router);
        assert_eq!(
            listen.wanted_pictures(),
            ["/media/p/AAAAAAAAAAAAAAAAAAAAA_.jpg"]
        );
        let page = "/art/0123456789abcdef0123456789abcdef.jpg";
        listen.set_picture("/media/p/AAAAAAAAAAAAAAAAAAAAA_.jpg", page.into());
        assert_eq!(
            listen.status().people.unwrap()[0].pic.as_deref(),
            Some(page)
        );
        assert!(listen.wanted_pictures().is_empty());
    }

    /// Without room of its own, the page's list of fetched pictures would fill up after a few Mashes and stay full.
    #[test]
    fn every_mash_has_place_for_its_pictures() {
        let mut listen = Listen::new(mpsc::channel().0, None);
        let mut router = Router::new(banana_host::HostMode::Demo);
        for mash in 0..5 {
            listen.close();
            assert!(listen.pictures.is_empty());
            hosting(&mut listen);
            listen.host_event(0, Event::Joined, &mut router);
            while party(&mut listen).room_for_more() {
                let id = party(&mut listen).next_id();
                party(&mut listen).add(party::tests::room());
                listen.host_event(id, Event::Joined, &mut router);
            }
            for change in 0..3 {
                for id in party(&mut listen).guest_ids() {
                    let pic = party::tests::upload(1000 * mash + 100 * change + usize::from(id));
                    let me = ToHost::Me {
                        name: "Ana".into(),
                        handle: None,
                        pic,
                    };
                    listen.host_event(id, Event::Message(me), &mut router);
                }
                for site in listen.wanted_pictures() {
                    listen.set_picture(&site, format!("/art/{site}"));
                }
                let people = listen.status().people.unwrap();
                let drawn = people.iter().filter(|person| person.pic.is_some()).count();
                assert_eq!(
                    drawn,
                    if change < 2 { 7 } else { 0 },
                    "Mash {mash}, change {change}"
                );
                assert!(
                    listen.wanted_pictures().is_empty(),
                    "nothing is asked for again"
                );
            }
            assert_eq!(listen.pictures.len(), 14);
        }
    }

    /// The host of 0.2.2 passes on up to 16 pictures of one guest: the guest's own count keeps the others' places.
    #[test]
    fn a_guest_counts_the_pictures_of_each_person_itself() {
        let mut listen = Listen::new(mpsc::channel().0, None);
        let mut router = Router::new(banana_host::HostMode::Demo);
        listen.place = Some(internet::Place::ThisPc(1));
        listen.page(PageRequest::Join("K7MQ4-XP2RT9".into()));
        let now = listen.session;
        listen.handle(ListenMsg::Guest(now, Event::Joined), &mut router);
        let mut hear = |list: &[(u16, usize)]| -> Vec<bool> {
            let people = list
                .iter()
                .map(|(place, n)| {
                    let pic = party::tests::upload(*n);
                    Person::bounded(*place, "Ana", None, pic.as_deref(), *place == 0).unwrap()
                })
                .collect();
            let event = Event::Message(ToGuest::People { people });
            listen.handle(ListenMsg::Guest(now, event), &mut router);
            for site in listen.wanted_pictures() {
                listen.set_picture(&site, format!("/art/{site}"));
            }
            let people = listen.status().people.unwrap();
            people.iter().map(|person| person.pic.is_some()).collect()
        };
        assert_eq!(hear(&[(0, 500), (1, 0)]), [true, true]);
        for n in 1..20 {
            assert_eq!(hear(&[(0, 500), (1, n)]), [true, n < 2], "picture {n}");
        }
        // Six more people come, each with a picture and one change; then the first one comes back under a new number.
        let six = |from: usize| (2..8).map(move |place| (place, from + usize::from(place)));
        let list = |from| -> Vec<_> { [(0, 500), (1, 0)].into_iter().chain(six(from)).collect() };
        assert_eq!(hear(&list(600)), [true; 8]);
        assert_eq!(hear(&list(700)), [true; 8]);
        assert_eq!(hear(&[(0, 500), (8, 1)]), [true, true]);
        // A host that makes up new people for every list still ends at the limit of the Mash.
        for n in 0..40 {
            hear(&[(0, 500), (9 + n, 800 + usize::from(n))]);
        }
        assert_eq!(hear(&[(0, 500), (60, 999)]), [true, false]);
        assert_eq!(listen.pictures.len(), party::MAX_PICS);
    }

    #[test]
    fn only_the_host_s_rule_lets_a_guest_ask_for_a_code_and_only_the_asker_gets_it() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting(&mut listen);
        listen.host_event(0, Event::Joined, &mut router);
        let before = party(&mut listen).next_id();
        // The host's rule is "host": a guest's ask opens nothing.
        listen.host_event(0, Event::Message(ToHost::More), &mut router);
        assert_eq!(party(&mut listen).next_id(), before);
        assert_eq!(
            listen.status().rules,
            Some(Rules {
                add: "all",
                invite: "host"
            })
        );
        listen.page(PageRequest::Rules {
            add: Some(Who::Host),
            invite: Some(Who::All),
        });
        assert_eq!(
            listen.status().rules,
            Some(Rules {
                add: "host",
                invite: "all"
            })
        );
        // A room the guest asked for: its code goes to that guest only, and not after it left.
        party(&mut listen).add_for(party::tests::room(), Some(0));
        party(&mut listen).heard.clear();
        listen.host_event(before, Event::Code("K7MQ4-XP2RT9".into()), &mut router);
        assert_eq!(party(&mut listen).heard, [(0, "people"), (0, "code")]);
        assert_eq!(party(&mut listen).askers(before), [0]);
        party(&mut listen).ended(0);
        assert!(party(&mut listen).askers(before).is_empty());
    }

    const CODE: &str = "K7MQ4-XP2RT9";

    /// A host over the internet, through a server on this PC that isn't there, with one guest who may invite.
    fn inviting(router: &mut Router) -> (Listen, mpsc::Receiver<CoreMsg>) {
        let (tx, rx) = mpsc::channel();
        let mut listen = Listen::new(tx, None);
        listen.place = Some(internet::Place::ThisPc(1));
        hosting(&mut listen);
        listen.host_event(0, Event::Joined, router);
        listen.page(PageRequest::Rules {
            add: None,
            invite: Some(Who::All),
        });
        listen.lead(router, Instant::now());
        party(&mut listen).heard.clear();
        (listen, rx)
    }

    /// Guest `guest` asks for a code, and the server gives the room `code`. Returns the room.
    fn asks(listen: &mut Listen, guest: u8, code: &str, router: &mut Router) -> u8 {
        let room = party(listen).next_id();
        listen.host_event(guest, Event::Message(ToHost::More), router);
        listen.host_event(room, Event::Code(code.into()), router);
        room
    }

    /// Joins a further guest through a room of the host's own.
    fn one_more(listen: &mut Listen, router: &mut Router) -> u8 {
        let room = party(listen).next_id();
        party(listen).add(party::tests::room());
        listen.host_event(room, Event::Joined, router);
        room
    }

    fn heard_by(listen: &mut Listen, guest: u8) -> Vec<&'static str> {
        let heard = party(listen).heard.iter();
        heard
            .filter(|(room, _)| *room == guest)
            .map(|(_, kind)| *kind)
            .collect()
    }

    #[test]
    fn a_code_a_guest_got_ends_when_the_host_stops_guests_from_inviting() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let (mut listen, _rx) = inviting(&mut router);
        let room = asks(&mut listen, 0, CODE, &mut router);
        assert_eq!(
            listen.status().more.as_deref(),
            Some(CODE),
            "the host sees it too"
        );
        party(&mut listen).heard.clear();
        listen.page(PageRequest::Rules {
            add: None,
            invite: Some(Who::Host),
        });
        assert!(!party(&mut listen).knows(room), "its room is closed");
        assert_eq!(
            heard_by(&mut listen, 0),
            ["only the host invites"],
            "never an empty code"
        );
        assert_eq!(listen.status().more, None);
        // Somebody who got in at that very moment, and the end of the closed room, change nothing.
        listen.host_event(room, Event::Joined, &mut router);
        listen.host_event(room, Event::Ended(End::Closed), &mut router);
        assert_eq!(listen.status().connected, Some(1));
        // On again before the next look: every guest hears the rule again.
        listen.page(PageRequest::Rules {
            add: None,
            invite: Some(Who::All),
        });
        party(&mut listen).heard.clear();
        listen.lead(&router, Instant::now());
        assert!(heard_by(&mut listen, 0).contains(&"all invite"));
        assert_eq!(
            asks(&mut listen, 0, CODE, &mut router),
            room + 1,
            "a new room"
        );
    }

    #[test]
    fn the_host_keeps_its_own_code_when_no_guest_has_it() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let (mut listen, _rx) = inviting(&mut router);
        party(&mut listen).add(party::tests::room());
        let code = listen.status().more;
        assert!(code.is_some());
        listen.page(PageRequest::Rules {
            add: None,
            invite: Some(Who::Host),
        });
        assert_eq!(listen.status().more, code);
    }

    #[test]
    fn a_host_whose_guests_all_left_waits_on_with_a_new_code() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let (mut listen, _rx) = inviting(&mut router);
        let room = asks(&mut listen, 0, CODE, &mut router);
        listen.host_event(0, Event::Ended(End::Left), &mut router);
        assert_eq!(listen.status().code.as_deref(), Some(CODE));
        listen.page(PageRequest::Rules {
            add: None,
            invite: Some(Who::Host),
        });
        assert!(!party(&mut listen).knows(room));
        assert_eq!(listen.status().state, "waiting");
        listen.host_event(room + 1, Event::Code("AAAAA-BBBBBB".into()), &mut router);
        assert_eq!(listen.status().code.as_deref(), Some("AAAAA-BBBBBB"));
    }

    #[test]
    fn a_second_guest_who_asks_gets_the_code_that_waits() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let (mut listen, _rx) = inviting(&mut router);
        let second = one_more(&mut listen, &mut router);
        let third = one_more(&mut listen, &mut router);
        // The second one asks before the server gave the code, the first one again after it.
        let room = party(&mut listen).next_id();
        listen.host_event(0, Event::Message(ToHost::More), &mut router);
        party(&mut listen).heard.clear();
        listen.host_event(second, Event::Message(ToHost::More), &mut router);
        assert!(party(&mut listen).heard.is_empty(), "no code yet");
        listen.host_event(room, Event::Code(CODE.into()), &mut router);
        for guest in [0, second] {
            assert_eq!(heard_by(&mut listen, guest), ["people", "code"]);
        }
        listen.host_event(0, Event::Message(ToHost::More), &mut router);
        assert_eq!(
            heard_by(&mut listen, 0),
            ["people", "code", "people", "code"]
        );
        assert!(heard_by(&mut listen, third).is_empty(), "only who asked");
        assert_eq!(party(&mut listen).next_id(), room + 1, "one room for both");
        // Somebody comes with it: both hear the new list at once, which clears their code.
        party(&mut listen).heard.clear();
        listen.host_event(room, Event::Joined, &mut router);
        for guest in [0, second] {
            assert_eq!(heard_by(&mut listen, guest)[0], "people");
        }
    }

    #[test]
    fn a_code_that_ran_out_leaves_the_guest_who_asked_and_a_new_one_can_be_had() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let (mut listen, _rx) = inviting(&mut router);
        let room = asks(&mut listen, 0, CODE, &mut router);
        party(&mut listen).heard.clear();
        listen.host_event(room, Event::Ended(End::Expired), &mut router);
        assert_eq!(
            heard_by(&mut listen, 0),
            ["only the host invites", "all invite"]
        );
        party(&mut listen).heard.clear();
        let next = asks(&mut listen, 0, CODE, &mut router);
        assert_eq!(next, room + 1);
        assert_eq!(heard_by(&mut listen, 0), ["people", "code"]);
        // The invited person came and left again: that is no news about a code.
        listen.host_event(next, Event::Joined, &mut router);
        party(&mut listen).heard.clear();
        listen.host_event(next, Event::Ended(End::Left), &mut router);
        assert!(!heard_by(&mut listen, 0).contains(&"only the host invites"));
    }

    #[test]
    fn guests_open_at_most_sixteen_rooms_and_the_host_can_still_invite() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let (mut listen, _rx) = inviting(&mut router);
        for n in 1..=party::MAX_ASKED {
            let room = asks(&mut listen, 0, CODE, &mut router);
            assert_eq!(room, n);
            listen.lead(&router, Instant::now() + QUEUE_EVERY);
            assert_eq!(party(&mut listen).askers(room), [0], "room {n} is there");
            listen.host_event(room, Event::Joined, &mut router);
            listen.host_event(room, Event::Ended(End::Left), &mut router);
        }
        let next = party(&mut listen).next_id();
        listen.host_event(0, Event::Message(ToHost::More), &mut router);
        assert_eq!(party(&mut listen).next_id(), next, "no seventeenth");
        // The guests hear that only the host invites now; the host's own switch stays as it was.
        listen.lead(&router, Instant::now() + 2 * QUEUE_EVERY);
        let heard = heard_by(&mut listen, 0);
        let last = heard
            .iter()
            .rfind(|kind| kind.ends_with("invite") || kind.ends_with("invites"));
        assert_eq!(last, Some(&"only the host invites"));
        assert_eq!(listen.status().rules.unwrap().invite, "all");
        assert_eq!(
            listen.status().can,
            Some(Can {
                invite: true,
                add: true
            })
        );
        listen.page(PageRequest::More);
        assert_eq!(party(&mut listen).next_id(), next + 1);
        // While the host's own code waits, a guest who asks can have it.
        assert_eq!(party(&mut listen).ask(0).as_deref(), Some(""));
    }

    fn party(listen: &mut Listen) -> &mut Party {
        match &mut listen.role {
            Role::Leading(leading) => &mut leading.party,
            _ => panic!("not hosting"),
        }
    }

    fn tail_titles(router: &Router) -> Vec<String> {
        match router.snapshot() {
            QueueSnapshot::Open { tail, .. } => tail
                .iter()
                .map(|view| view.entry.track.title.as_str().to_owned())
                .collect(),
            QueueSnapshot::Locked { .. } => Vec::new(),
        }
    }

    fn add(listen: &mut Listen, router: &mut Router, room: u8, ask: u32, song: Song) {
        listen.host_event(room, Event::Message(ToHost::Add { ask, song }), router);
    }

    fn spotify_wire(n: u32, title: &str) -> Song {
        Song::bounded(title, "Band", None, Some(200_000)).on(ServiceSong::new(
            Service::Spotify,
            &format!("spotify:track:{n:0>22}"),
        ))
    }

    #[test]
    fn a_guests_song_joins_the_hosts_queue_only_by_the_hosts_rule_and_limit() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        router.enable_addons();
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting(&mut listen);
        listen.host_event(0, Event::Joined, &mut router);
        // A new Mash lets everybody add: the song goes to the end of the host's queue, by its Spotify id.
        add(
            &mut listen,
            &mut router,
            0,
            1,
            spotify_wire(1, "From A Guest"),
        );
        assert_eq!(tail_titles(&router), ["From A Guest"]);
        // A song the host has no way to play, here one from the guest's PC that the host doesn't have.
        add(
            &mut listen,
            &mut router,
            0,
            2,
            Song::bounded("Only On The Guest's PC", "Band", None, Some(100_000)),
        );
        assert_eq!(tail_titles(&router).len(), 1);
        // The host's switch: only the host.
        listen.page(PageRequest::Rules {
            add: Some(Who::Host),
            invite: None,
        });
        assert_eq!(
            listen.status().rules,
            Some(Rules {
                add: "host",
                invite: "host"
            })
        );
        add(&mut listen, &mut router, 0, 3, spotify_wire(3, "Refused"));
        assert_eq!(tail_titles(&router).len(), 1, "only the host adds now");
        // Everybody again: one guest adds at most ten songs a minute.
        listen.page(PageRequest::Rules {
            add: Some(Who::All),
            invite: None,
        });
        for n in 10..25 {
            add(
                &mut listen,
                &mut router,
                0,
                n,
                spotify_wire(n, &format!("Song {n}")),
            );
        }
        assert_eq!(
            tail_titles(&router).len(),
            ADDS_PER_GUEST - 1,
            "the first one and eight more: the one the host doesn't have counts too"
        );
        let Role::Leading(leading) = &listen.role else {
            panic!("hosting");
        };
        assert!(
            leading.party.heard.iter().all(|(room, _)| *room == 0),
            "answers go only to the guest who asked"
        );
    }

    #[test]
    fn the_page_sets_the_add_rule_and_sends_a_guests_song_only_in_their_checked_form() {
        let frame = |payload: &str| {
            format!(r#"{{"v":1,"id":3,"sender":"ui","op":"listenTogether","payload":{payload}}}"#)
        };
        assert_eq!(
            page_request(&frame(r#"{"do":"rules","add":"host"}"#)),
            Some(PageRequest::Rules {
                add: Some(Who::Host),
                invite: None
            })
        );
        let song = r#"{"title":"Tone","artist":"Band","durationMs":200000,"service":{"source":"spotify","id":"spotify:track:4cOdK2wGLETKBW3PvgPWqT"}}"#;
        assert!(matches!(
            page_request(&frame(&format!(r#"{{"do":"add","song":{song}}}"#))),
            Some(PageRequest::Add {
                follows: false,
                left: 0,
                ..
            })
        ));
        // Several songs of one press: each says whether another follows, the last one how many the page left out.
        assert!(matches!(
            page_request(&frame(&format!(
                r#"{{"do":"add","song":{song},"follows":true}}"#
            ))),
            Some(PageRequest::Add {
                follows: true,
                left: 0,
                ..
            })
        ));
        assert!(matches!(
            page_request(&frame(&format!(r#"{{"do":"add","song":{song},"left":4}}"#))),
            Some(PageRequest::Add {
                follows: false,
                left: 4,
                ..
            })
        ));
        // A song of this PC: its id is for this Banana alone, beside the song, and never with a service's.
        let mine = format!(r#""local":"l.{}""#, "a".repeat(32));
        let named = r#"{"title":"Tone","artist":"Band"}"#;
        assert!(matches!(
            page_request(&frame(&format!(r#"{{"do":"add","song":{named},{mine}}}"#))),
            Some(PageRequest::Add { local: Some(_), .. })
        ));
        for bad in [
            format!(r#"{{"do":"add","song":{song},{mine}}}"#),
            format!(r#"{{"do":"add","song":{{"title":"Tone","artist":"Band",{mine}}}}}"#),
            format!(r#"{{"do":"add","song":{named},"local":"C:\\x.flac"}}"#),
            format!(r#"{{"do":"leave",{mine}}}"#),
            r#"{"do":"rules","add":"anyone"}"#.to_owned(),
            r#"{"do":"rules"}"#.to_owned(),
            r#"{"do":"add","song":{"title":"","artist":"Band"}}"#.to_owned(),
            r#"{"do":"add","song":{"title":"x","artist":"a","file":"C:\\x.flac"}}"#.to_owned(),
            format!(r#"{{"do":"add","song":{song},"code":"ABC-DEF"}}"#),
            format!(r#"{{"do":"host","song":{song}}}"#),
            format!(r#"{{"do":"rules","add":"all","song":{song}}}"#),
            format!(r#"{{"do":"add","song":{song},"follows":true,"left":4}}"#),
            format!(r#"{{"do":"add","song":{song},"left":-1}}"#),
            r#"{"do":"leave","left":4}"#.to_owned(),
            r#"{"do":"more","follows":true}"#.to_owned(),
        ] {
            assert_eq!(page_request(&frame(&bad)), None, "{bad}");
        }
    }

    #[test]
    fn the_songs_of_one_press_are_told_together_with_how_many_the_host_took() {
        let answer = |n, of, taken, why| Some(AddAnswer { n, of, taken, why });
        let mut adds = OwnAdds::default();
        let ask = |adds: &mut OwnAdds, follows, left| {
            adds.song(follows, left);
            adds.ask()
        };
        // One song, as before.
        assert_eq!(ask(&mut adds, false, 0), 1);
        assert_eq!(adds.answer, None);
        adds.answered(1, None);
        assert_eq!(adds.answer, answer(1, 1, 1, None));
        // Fourteen songs: the page sends ten, and the host's limit still holds the first one.
        for n in 2..=11 {
            ask(&mut adds, n < 11, if n == 11 { 4 } else { 0 });
            // The host may answer the first songs before the page's last one is here.
            if n < 6 {
                adds.answered(n, None);
                assert_eq!(adds.answer, answer(1, 1, 1, None), "not yet: {n}");
            }
        }
        for n in 6..=10 {
            adds.answered(n, None);
        }
        assert_eq!(adds.answer, answer(1, 1, 1, None), "one is still out");
        adds.answered(11, Some(Refused::TooMany));
        assert_eq!(adds.answer, answer(2, 14, 9, Some("tooMany")));
        // An answer that comes twice, or to a song nobody asked for, counts for nothing.
        adds.answered(11, None);
        adds.answered(40, None);
        assert_eq!(adds.answer, answer(2, 14, 9, Some("tooMany")));
        // Two reasons: neither is named for all.
        ask(&mut adds, true, 0);
        ask(&mut adds, true, 0);
        ask(&mut adds, false, 0);
        adds.answered(12, Some(Refused::NotFound));
        adds.answered(13, None);
        adds.answered(14, Some(Refused::TooMany));
        assert_eq!(adds.answer, answer(3, 3, 1, None));
        // A host may refuse a later song before it has settled an earlier one.
        ask(&mut adds, true, 0);
        ask(&mut adds, false, 0);
        adds.answered(16, Some(Refused::TooMany));
        assert_eq!(adds.answer, answer(3, 3, 1, None), "one is still out");
        adds.answered(15, None);
        assert_eq!(adds.answer, answer(4, 2, 1, Some("tooMany")));
        // The host's rule changes in the middle: what went out still counts, what stayed here is refused.
        ask(&mut adds, true, 0);
        adds.song(false, 0);
        adds.stays("hostOnly");
        assert_eq!(
            adds.answer,
            answer(4, 2, 1, Some("tooMany")),
            "one is still out"
        );
        adds.answered(17, None);
        assert_eq!(adds.answer, answer(5, 2, 1, Some("hostOnly")));
    }

    #[test]
    fn a_guests_song_named_after_its_file_goes_nowhere_and_the_guest_hears_why() {
        let id = |n: char| LocalId::parse(&format!("l.{}", String::from(n).repeat(32))).unwrap();
        // Song `a` has a title of its own; the library named every other one after its file.
        let titled = id('a');
        let own: OwnTitle = Box::new(move |id, _| *id == titled);
        let named = |title: &str| Song::bounded(title, "Band", None, Some(200_000));
        let file = named("Holiday at Sam's 2026");
        let mut adds = OwnAdds::default();
        let mut goes = |song: &Song, local, allowed| {
            adds.song(false, 0);
            let sent = adds.goes(song.clone(), local, allowed, &own);
            let ask = sent.map(|add| {
                let ToHost::Add { ask, song: sent } = add else {
                    panic!("a song for the host");
                };
                assert_eq!(sent, *song);
                adds.answered(ask, None);
                ask
            });
            (ask, adds.answer.and_then(|answer| answer.why))
        };
        assert_eq!(goes(&file, Some(id('b')), true), (None, Some("untitled")));
        // Neither a song of this PC nor one of a service, such as an upload to Apple Music.
        assert_eq!(goes(&file, None, true), (None, Some("unshared")));
        let tone = named("Blue Monday");
        assert_eq!(goes(&tone, Some(id('a')), false), (None, Some("hostOnly")));
        // A song with a title goes, and one of a service by its id.
        assert_eq!(goes(&tone, Some(id('a')), true), (Some(1), None));
        assert_eq!(goes(&spotify_wire(1, "Tone"), None, true), (Some(2), None));
    }

    #[test]
    fn a_guest_who_joins_later_hears_the_song_alone_and_the_others_keep_theirs() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting(&mut listen);
        listen.host_event(0, Event::Joined, &mut router);
        let first: Vec<_> = party(&mut listen).heard.drain(..).collect();
        assert!(
            first
                .iter()
                .any(|(room, kind)| *room == 0 && matches!(*kind, "song" | "nothing")),
            "{first:?}"
        );
        let next = party(&mut listen).next_id();
        party(&mut listen).add(party::tests::room());
        listen.host_event(next, Event::Joined, &mut router);
        let later: Vec<_> = party(&mut listen).heard.drain(..).collect();
        assert!(
            later
                .iter()
                .any(|(room, kind)| *room == next && matches!(*kind, "song" | "nothing")),
            "{later:?}"
        );
        assert!(
            !later
                .iter()
                .any(|(room, kind)| *room == 0 && matches!(*kind, "song" | "nothing")),
            "the first guest doesn't hear the same song again: {later:?}"
        );
    }

    #[test]
    fn the_code_for_one_more_person_shows_while_its_room_waits() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let mut listen = Listen::new(mpsc::channel().0, None);
        hosting(&mut listen);
        listen.host_event(0, Event::Joined, &mut router);
        assert_eq!(
            listen.status().can,
            Some(Can {
                invite: true,
                add: true
            })
        );
        assert_eq!(listen.status().more, None);
        party(&mut listen).add(party::tests::room());
        let status = listen.status();
        assert_eq!(
            status.can,
            Some(Can {
                invite: true,
                add: true
            })
        );
        assert!(status.more.is_some_and(|code| !code.is_empty()));
    }

    /// A guest in a Mash whose host plays song `n`, which this side has as `matched`, one minute in.
    fn joined_guest(listen: &mut Listen, router: &mut Router, n: u32, matched: &TrackMeta) {
        let sockets = vec![std::net::SocketAddrV4::new(
            std::net::Ipv4Addr::LOCALHOST,
            9,
        )];
        let guest = net::join_on(Code::parse("ABC-DEF").expect("a code"), sockets, |_| {})
            .expect("a guest");
        let mut following = following(guest);
        following.joined = true;
        listen.role = Role::Following(Box::new(following));
        host_plays(listen, n, matched);
        listen.step(router, Instant::now());
    }

    /// The host moved on to song `n`, found here as `matched`.
    fn host_plays(listen: &mut Listen, n: u32, matched: &TrackMeta) {
        let at = listen.micros(Instant::now());
        let following = guest_side(listen);
        let song = Song::bounded(
            matched.title.as_str(),
            matched.artist.as_str(),
            None,
            Some(200_000),
        );
        following.song = Some((n, song));
        following.matched = Some(matched.clone());
        following.matched_n = Some(n);
        following.offset.add(at, at, at);
        following.state = Some(HostState {
            n,
            playing: true,
            pos_ms: 60_000,
            at_us: at,
        });
    }

    fn guest_side(listen: &mut Listen) -> &mut Following {
        match &mut listen.role {
            Role::Following(following) => following,
            _ => panic!("not a guest"),
        }
    }

    fn playing_title(router: &Router) -> Option<String> {
        now_of(router, Instant::now())
            .entry
            .map(|(_, track)| track.title.as_str().to_owned())
    }

    fn click(router: &mut Router, track: &TrackMeta) {
        router.allow_addon_track(track);
        router.relay(Inbound::Command(Command::PlayNow {
            track: track.clone(),
            origin: Origin::Pick,
        }));
    }

    fn guest_with(first: &TrackMeta) -> (Listen, Router) {
        let mut router = Router::new(banana_host::HostMode::Demo);
        router.enable_addons();
        let mut listen = Listen::new(mpsc::channel().0, None);
        router.allow_addon_track(first);
        joined_guest(&mut listen, &mut router, 1, first);
        (listen, router)
    }

    #[test]
    fn a_guest_plays_its_own_song_until_sync_brings_the_hosts_back() {
        let (hosts, mine, later) = (
            spotify_track(1, "Hosts"),
            spotify_track(2, "Mine"),
            spotify_track(3, "Later"),
        );
        let (mut listen, mut router) = guest_with(&hosts);
        assert_eq!(
            playing_title(&router).as_deref(),
            Some("Hosts"),
            "the guest follows"
        );
        assert!(
            !listen.status().own,
            "what the Mash loads is not the listener's choice"
        );
        guest_side(&mut listen).heard.part(1, 0, 0, Vec::new());
        assert!(listen.status().queue.is_some());
        assert!(listen.held);

        click(&mut router, &mine);
        listen.step(&mut router, Instant::now());
        assert_eq!(
            playing_title(&router).as_deref(),
            Some("Mine"),
            "it isn't taken away"
        );
        let status = listen.status();
        assert!(status.own);
        assert!(
            status.queue.is_none(),
            "Up next shows the guest's own songs"
        );
        assert_eq!(status.title.as_deref(), Some("Mine"));
        assert_eq!(
            status.host_song.map(|song| song.title).as_deref(),
            Some("Hosts")
        );
        assert!(!listen.held, "the guest's own queue goes on");

        // The host's next song changes only what the pop-up says.
        router.allow_addon_track(&later);
        host_plays(&mut listen, 2, &later);
        listen.step(&mut router, Instant::now() + Duration::from_secs(5));
        assert_eq!(playing_title(&router).as_deref(), Some("Mine"));
        assert_eq!(
            listen.status().host_song.map(|song| song.title).as_deref(),
            Some("Later")
        );

        assert_ne!(
            guest_side(&mut listen).told.map(|(n, _)| n),
            Some(2),
            "the host hears nothing about its songs meanwhile"
        );

        listen.handle(ListenMsg::Page(PageRequest::Sync), &mut router);
        assert_eq!(playing_title(&router).as_deref(), Some("Later"));
        let status = listen.status();
        assert!(!status.own && status.host_song.is_none());
        assert_eq!(status.title.as_deref(), Some("Later"));
        assert!(listen.held);
        listen.step(&mut router, Instant::now());
        listen.step(&mut router, Instant::now() + Duration::from_secs(5));
        assert_eq!(
            guest_side(&mut listen).told,
            Some((2, true)),
            "and hears it after Sync"
        );
        assert!(!listen.status().own, "the song Sync loaded is the host's");
    }

    #[test]
    fn the_hosts_song_clicked_by_the_guest_and_the_song_from_before_are_not_its_own() {
        let hosts = spotify_track(1, "Hosts");
        let (mut listen, mut router) = guest_with(&hosts);
        click(&mut router, &hosts);
        listen.step(&mut router, Instant::now());
        assert!(!listen.status().own);

        // A song that played before the join gives way to the host's.
        let mut router = Router::new(banana_host::HostMode::Demo);
        router.enable_addons();
        click(&mut router, &spotify_track(4, "Before"));
        router.allow_addon_track(&hosts);
        let mut listen = Listen::new(mpsc::channel().0, None);
        joined_guest(&mut listen, &mut router, 1, &hosts);
        assert_eq!(playing_title(&router).as_deref(), Some("Hosts"));
        assert!(!listen.status().own);
    }

    /// The host's song fails on the guest's side while the guest has songs waiting: its queue stands still, so none of
    /// them starts and counts as the listener's choice.
    #[test]
    fn a_hosts_song_that_fails_here_is_no_choice_of_the_listener() {
        use banana_core::player::PlayerReport;
        let (mut listen, mut router) = guest_with(&spotify_track(1, "Hosts"));
        let waiting = spotify_track(2, "Waiting");
        router.allow_addon_track(&waiting);
        router.relay(Inbound::Command(Command::AddToEnd { track: waiting }));
        listen.step(&mut router, Instant::now());
        let entry = now_of(&router, Instant::now()).entry.expect("a song").0;
        router.report_addon(PlayerReport::Started { entry });
        router.report_addon(PlayerReport::Failed {
            entry,
            reason: banana_core::player::UnavailableReason::Unknown,
        });
        listen.step(&mut router, Instant::now());
        assert_ne!(playing_title(&router).as_deref(), Some("Waiting"));
        assert!(!listen.status().own);
    }

    #[test]
    fn a_song_that_only_came_back_paused_is_not_the_listeners_choice() {
        let mut router = Router::new(banana_host::HostMode::Demo);
        router.enable_addons();
        let mut listen = Listen::new(mpsc::channel().0, None);
        joined_guest(&mut listen, &mut router, 1, &spotify_track(1, "Hosts"));
        let side = guest_side(&mut listen);
        side.seen = Some(None);
        side.own = None;
        let song = |playing| Now {
            entry: Some((EntryId::from_raw(77), spotify_track(3, "Saved"))),
            head: Some(Head {
                heard_ms: 5_000,
                since: Duration::ZERO,
                playing,
                now_ms: 5_000,
            }),
        };
        side.look(&song(false));
        assert!(side.own.is_none());
        side.seen = Some(None);
        side.look(&song(true));
        assert!(side.own.is_some());
    }

    #[test]
    fn a_host_that_stops_leaves_the_guests_own_song_alone() {
        let (mut listen, mut router) = guest_with(&spotify_track(1, "Hosts"));
        click(&mut router, &spotify_track(2, "Mine"));
        listen.step(&mut router, Instant::now());
        listen.guest_event(Event::Message(ToGuest::Nothing { n: 2 }), &mut router);
        let status = listen.status();
        assert!(status.own && status.host_song.is_none() && status.unshared);
        assert_eq!(playing_title(&router).as_deref(), Some("Mine"));
        assert_eq!(guest_side(&mut listen).hushed, None, "it was not paused");
    }

    #[test]
    fn the_page_hears_nothing_of_an_own_song_while_the_guest_follows() {
        let (listen, _router) = guest_with(&spotify_track(1, "Hosts"));
        let json = serde_json::to_string(&listen.status()).unwrap();
        assert!(
            !json.contains("own") && !json.contains("hostSong"),
            "{json}"
        );
    }

    /// A Spotify song with its title, artist, length and ISRC, as the host sends it.
    fn wire_song(n: u32) -> Song {
        Song::bounded(
            "Tone (feat. Guest)",
            "Test Artist feat. Guest",
            None,
            Some(200_000),
        )
        .on(Some(spotify_song(n)))
        .with_isrc(Some("USRC11700001"))
    }

    fn sent(ask: Option<Ask>) -> (u32, &'static str) {
        match ask.expect("an ask") {
            Ask::Song { lookup, source, .. } | Ask::Find { lookup, source, .. } => (lookup, source),
        }
    }

    #[test]
    fn a_song_the_hosts_service_cant_play_here_is_searched_on_at_most_one_other_service_in_order() {
        let (now, mut ids) = (Instant::now(), 0);
        let song = wire_song(1);
        let mut lookups = Lookups::default();
        let (id, source) = sent(lookups.step(1, Some(&song), false, LOOKUP_AFTER, now, &mut ids));
        assert_eq!(source, "spotify", "the host's own service first, by its id");
        assert_eq!(
            lookups.answer(id, &Looked::NotHere, now),
            Settled::Done(Some(Missing::NotHere))
        );
        assert!(!lookups.settled(1), "the other services come first");
        // Apple Music next, with the ISRC and the main artist and title only.
        let ask = lookups
            .step(1, Some(&song), false, LOOKUP_AFTER, now, &mut ids)
            .unwrap();
        assert_eq!(
            ask,
            Ask::Find {
                lookup: ids - 1,
                source: "apple",
                isrc: Some("USRC11700001".into()),
                term: "Test Artist Tone (feat. Guest)".into(),
            }
        );
        assert_eq!(lookups.why(), None, "still looking");
        assert_eq!(
            lookups.answer(ids - 1, &Looked::NotHere, now),
            Settled::Again
        );
        // Two services were asked: SoundCloud is not.
        assert_eq!(
            lookups.step(1, Some(&song), false, LOOKUP_AFTER, now, &mut ids),
            None
        );
        assert!(lookups.settled(1));
        assert_eq!(lookups.why(), Some(Missing::NoRecording));
        assert_eq!(missing_name(Missing::NoRecording), "noRecording");

        // Without Spotify here, Apple Music is off too: SoundCloud is searched, and finds it.
        let mut lookups = Lookups::default();
        let (id, _) =
            sent(lookups.step(2, Some(&wire_song(2)), false, LOOKUP_AFTER, now, &mut ids));
        lookups.answer(id, &Looked::NoService, now);
        let (apple, source) =
            sent(lookups.step(2, Some(&wire_song(2)), false, LOOKUP_AFTER, now, &mut ids));
        assert_eq!(source, "apple");
        assert_eq!(
            lookups.answer(apple, &Looked::NoService, now),
            Settled::Again
        );
        let (soundcloud, source) =
            sent(lookups.step(2, Some(&wire_song(2)), false, LOOKUP_AFTER, now, &mut ids));
        assert_eq!(source, "soundcloud");
        let track = TrackMeta {
            identity: TrackIdentity::Local(
                LocalId::parse(&format!("l.{}", "b".repeat(32))).unwrap(),
            ),
            library_id: None,
            title: "Tone".to_owned().into(),
            artist: "Test Artist".to_owned().into(),
            album: None,
            duration_ms: Some(200_000),
        };
        assert_eq!(
            lookups.answer(soundcloud, &Looked::Found(track), now),
            Settled::Done(None)
        );
        assert!(lookups.settled(2));

        // Nothing else is on: the line names the host's service, so the guest can turn it on.
        let mut lookups = Lookups::default();
        let (id, _) =
            sent(lookups.step(3, Some(&wire_song(3)), false, LOOKUP_AFTER, now, &mut ids));
        lookups.answer(id, &Looked::NoService, now);
        while let Some(ask) =
            lookups.step(3, Some(&wire_song(3)), false, LOOKUP_AFTER, now, &mut ids)
        {
            let (id, _) = sent(Some(ask));
            lookups.answer(id, &Looked::NoService, now);
        }
        assert!(lookups.settled(3));
        assert_eq!(lookups.why(), Some(Missing::NoService));

        // A song of the host's own files is never searched anywhere.
        let mut lookups = Lookups::default();
        let local = Song::bounded("Tone", "Test Artist", None, Some(200_000));
        assert_eq!(
            lookups.step(4, Some(&local), false, LOOKUP_AFTER, now, &mut ids),
            None
        );
    }

    #[test]
    fn a_service_that_signs_out_or_slows_down_is_left_alone_and_each_service_has_its_own_cap() {
        let (start, mut ids) = (Instant::now(), 0);
        let mut lookups = Lookups::default();
        // Spotify (the host's) is off here; Apple slows down on the first find and is not asked again this session.
        let (id, _) =
            sent(lookups.step(1, Some(&wire_song(1)), false, LOOKUP_AFTER, start, &mut ids));
        lookups.answer(id, &Looked::NoService, start);
        let (apple, _) =
            sent(lookups.step(1, Some(&wire_song(1)), false, LOOKUP_AFTER, start, &mut ids));
        lookups.answer(apple, &Looked::Limited, start);
        let (_, source) =
            sent(lookups.step(1, Some(&wire_song(1)), false, LOOKUP_AFTER, start, &mut ids));
        assert_eq!(source, "soundcloud");
        // SoundCloud gets at most ten requests a minute: songs after that wait for the minute.
        let mut finds = 1;
        for n in 2..40 {
            lookups.new_song();
            let now = start + Duration::from_secs(u64::from(n));
            let song = wire_song(n);
            let Some(Ask::Song { lookup, .. }) =
                lookups.step(n, Some(&song), false, LOOKUP_AFTER, now, &mut ids)
            else {
                continue;
            };
            lookups.answer(lookup, &Looked::NoService, now);
            if let Some(Ask::Find { lookup, source, .. }) =
                lookups.step(n, Some(&song), false, LOOKUP_AFTER, now, &mut ids)
            {
                assert_eq!(source, "soundcloud", "Apple stays left alone");
                finds += 1;
                lookups.answer(lookup, &Looked::NotHere, now);
            }
        }
        assert_eq!(finds, 10);
        let spent: u32 = lookups.spent.iter().map(|(_, _, cost)| cost).sum();
        assert!(spent <= REQUEST_CAP, "{spent}");
    }

    #[test]
    fn a_song_while_the_hosts_service_rests_is_settled_by_the_other_services() {
        let (start, mut ids) = (Instant::now(), 0);
        let mut lookups = Lookups::default();
        // Song 1: the guest's Spotify (the host's service) says slow down; nothing else is on.
        let (id, _) =
            sent(lookups.step(1, Some(&wire_song(1)), false, LOOKUP_AFTER, start, &mut ids));
        lookups.answer(id, &Looked::Limited, start);
        while let Some(ask) =
            lookups.step(1, Some(&wire_song(1)), false, LOOKUP_AFTER, start, &mut ids)
        {
            let (id, _) = sent(Some(ask));
            lookups.answer(id, &Looked::NoService, start);
        }
        assert!(lookups.settled(1));
        assert_eq!(lookups.why(), Some(Missing::SlowDown));
        // Song 2 while Spotify rests: Spotify isn't asked, the others are, and then the host may hear the guest lacks it.
        lookups.new_song();
        let now = start + Duration::from_secs(10);
        assert!(!lookups.settled(2), "not before the others answered");
        while let Some(ask) =
            lookups.step(2, Some(&wire_song(2)), false, LOOKUP_AFTER, now, &mut ids)
        {
            let (id, source) = sent(Some(ask));
            assert_ne!(source, "spotify", "Spotify rests");
            lookups.answer(id, &Looked::NoService, now);
        }
        assert!(lookups.settled(2));
        assert_eq!(lookups.why(), Some(Missing::SlowDown));
    }

    #[test]
    fn a_late_find_answer_is_put_down_to_its_service_and_one_find_is_out_at_a_time() {
        let (start, mut ids) = (Instant::now(), 0);
        let mut lookups = Lookups::default();
        // Song 1: Spotify (the host's) is off here, so Apple is asked.
        let (id, _) =
            sent(lookups.step(1, Some(&wire_song(1)), false, LOOKUP_AFTER, start, &mut ids));
        lookups.answer(id, &Looked::NoService, start);
        let (apple, source) =
            sent(lookups.step(1, Some(&wire_song(1)), false, LOOKUP_AFTER, start, &mut ids));
        assert_eq!(source, "apple");
        // The host moves on before Apple answers: song 2 sends no find while song 1's is out.
        lookups.new_song();
        let now = start + Duration::from_secs(2);
        let (id, _) =
            sent(lookups.step(2, Some(&wire_song(2)), false, LOOKUP_AFTER, now, &mut ids));
        lookups.answer(id, &Looked::NoService, now);
        assert_eq!(
            lookups.step(2, Some(&wire_song(2)), false, LOOKUP_AFTER, now, &mut ids),
            None
        );
        // Apple's late slow-down leaves Apple alone, not the host's Spotify, and says nothing about song 2.
        assert_eq!(lookups.answer(apple, &Looked::Limited, now), Settled::Stale);
        assert_eq!(lookups.resting_until, None);
        assert_eq!(lookups.stopped, None);
        let (soundcloud, source) =
            sent(lookups.step(2, Some(&wire_song(2)), false, LOOKUP_AFTER, now, &mut ids));
        assert_eq!(source, "soundcloud");
        // A find that timed out and answers later still counts for its own service only.
        let late = now + LOOKUP_WAIT;
        assert_eq!(
            lookups.step(2, Some(&wire_song(2)), false, LOOKUP_AFTER, late, &mut ids),
            None
        );
        assert_eq!(
            lookups.answer(soundcloud, &Looked::SignedOut, late),
            Settled::Stale
        );
        assert_eq!(lookups.stopped, None);
        assert!(lookups.elsewhere.stopped.contains(&Service::Soundcloud));
        assert!(lookups.elsewhere.stopped.contains(&Service::Apple));
        // Song 3: both are left alone for the session.
        lookups.new_song();
        let later = late + Duration::from_secs(2);
        let (id, _) =
            sent(lookups.step(3, Some(&wire_song(3)), false, LOOKUP_AFTER, later, &mut ids));
        lookups.answer(id, &Looked::NoService, later);
        assert_eq!(
            lookups.step(3, Some(&wire_song(3)), false, LOOKUP_AFTER, later, &mut ids),
            None
        );
    }

    #[test]
    fn the_search_holds_the_main_artist_and_the_title_and_fits_the_add_on() {
        let song = Song::bounded("Tone", "Lead, Second & Third", None, None);
        assert_eq!(search_term(&song), "Lead Tone");
        let song = Song::bounded("Tone", "Lead x Other", None, None);
        assert_eq!(search_term(&song), "Lead Tone");
        // Letters that grow or shrink in lower case never move the cut, nor panic.
        for (artist, lead) in [
            ("İİİİİ x b", "İİİİİ"),
            ("İİİİ x é", "İİİİ"),
            ("İREM DERİCİ x B", "İREM DERİCİ"),
            ("\u{212A}\u{212A} feat. Guest", "\u{212A}\u{212A}"),
            ("STRAẞẞ feat. Guest", "STRAẞẞ"),
            (
                format!("{} feat. Guest", "İ".repeat(10)).as_str(),
                "İ".repeat(10).as_str(),
            ),
        ] {
            let song = Song::bounded("Tone", artist, None, None);
            assert_eq!(search_term(&song), format!("{lead} Tone"), "{artist}");
        }
        let long = Song::bounded(&"é".repeat(150), "Lead", None, None);
        let term = search_term(&long);
        assert!(term.len() <= MAX_TERM_BYTES && term.starts_with("Lead é"));
        // A SoundCloud upload that names the artist in its title is searched by its title alone.
        let upload = |title: &str| {
            let mut song = Song::bounded(title, "Some Label", None, None);
            song.service = ServiceSong::new(
                Service::Soundcloud,
                "https://soundcloud.com/some-label/tone",
            );
            assert!(song.service.is_some());
            search_term(&song)
        };
        assert_eq!(upload("Lead - Tone"), "Lead - Tone");
        assert_eq!(
            upload("Tone - Live at Home"),
            "Some Label Tone - Live at Home"
        );
        assert_eq!(
            upload("Tone - 2011 Remaster"),
            "Some Label Tone - 2011 Remaster"
        );
        // A song of another service keeps its artist.
        let mut song = Song::bounded("Lead - Tone", "Other", None, None);
        song.service = ServiceSong::new(Service::Spotify, "spotify:track:4uLU6hMCjMI75M1A2tKUQC");
        assert_eq!(search_term(&song), "Other Lead - Tone");
    }

    #[test]
    fn a_host_that_floods_songs_gets_five_quick_lookups_a_minute_and_ten_in_all() {
        let (mut lookups, start, mut ids) = (Lookups::default(), Instant::now(), 0);
        let mut sent = 0;
        // A new song every second for two minutes, each looked at once it held a second: five lookups go out in each minute.
        let mut times = Vec::new();
        assert_eq!(
            lookups.step_direct(
                500,
                Some(&spotify_song(500)),
                false,
                LOOKUP_SOON - Duration::from_millis(1),
                start,
                &mut ids
            ),
            None,
            "not before it held a second"
        );
        for n in 0..120 {
            lookups.new_song();
            let now = start + Duration::from_secs(u64::from(n) + 1);
            let song = spotify_song(n);
            let soon = lookups.step_direct(n, Some(&song), false, LOOKUP_SOON, now, &mut ids);
            if let Some((id, ..)) = soon {
                times.push(now);
                lookups.answer(id, &Looked::NotHere, now);
            }
        }
        assert_eq!(times.len(), 2 * LOOKUP_SOON_CAP, "{times:?}");
        assert_eq!(
            times
                .iter()
                .filter(|at| at.duration_since(start) <= LOOKUP_WINDOW)
                .count(),
            LOOKUP_SOON_CAP,
            "exactly five in the first minute"
        );
        for (i, at) in times.iter().enumerate() {
            let within = times[i..]
                .iter()
                .filter(|later| later.duration_since(*at) < LOOKUP_WINDOW)
                .count();
            assert!(within <= LOOKUP_SOON_CAP, "{within} in a minute from {i}");
        }
        // Songs that stay five seconds: ten go out in the first minute, then the guest's line says why it waits.
        let later = start + Duration::from_secs(1_000);
        for n in 200..230 {
            lookups.new_song();
            let now = later + Duration::from_secs(u64::from(n - 200));
            let song = spotify_song(n);
            if let Some((id, source, target)) =
                lookups.step_direct(n, Some(&song), false, LOOKUP_AFTER, now, &mut ids)
            {
                assert_eq!((source, target.as_str()), ("spotify", song.id.as_str()));
                sent += 1;
                assert_eq!(
                    lookups.answer(id, &Looked::NotHere, now),
                    Settled::Done(Some(Missing::NotHere))
                );
                // Done on the host's service; the other services come next.
                assert!(lookups.direct_missed(n) && !lookups.settled(n));
            } else {
                assert_eq!(lookups.why, Some(Missing::TooMany), "song {n}");
            }
        }
        assert_eq!(sent, LOOKUP_CAP, "thirty songs in thirty seconds");
        // A minute on, the next song goes out again.
        let song = spotify_song(300);
        lookups.new_song();
        let ask = lookups.step_direct(
            300,
            Some(&song),
            false,
            LOOKUP_AFTER,
            later + LOOKUP_WINDOW + Duration::from_secs(10),
            &mut ids,
        );
        assert!(ask.is_some());
    }

    #[test]
    fn after_a_sign_out_nothing_more_is_looked_up_a_slow_down_rests_and_a_passing_failure_is_tried_three_times()
     {
        let (now, mut ids) = (Instant::now(), 0);
        {
            let (answer, stopped) = (Looked::SignedOut, Missing::SignedOut);
            let mut lookups = Lookups::default();
            let (id, ..) = lookups
                .step_direct(
                    1,
                    Some(&spotify_song(1)),
                    false,
                    LOOKUP_AFTER,
                    now,
                    &mut ids,
                )
                .unwrap();
            assert_eq!(
                lookups.answer(id, &answer, now),
                Settled::Done(Some(stopped))
            );
            lookups.new_song();
            assert_eq!(
                lookups.step_direct(
                    2,
                    Some(&spotify_song(2)),
                    false,
                    LOOKUP_AFTER,
                    now,
                    &mut ids
                ),
                None
            );
            assert_eq!(lookups.why, Some(stopped), "said again for the next song");
            assert!(lookups.direct_missed(2));
        }
        // A slow-down rests the lookups for a while, the next song's too, then the song that plays is asked for again.
        let mut lookups = Lookups::default();
        let (id, ..) = lookups
            .step_direct(1, Some(&spotify_song(1)), false, LOOKUP_SOON, now, &mut ids)
            .unwrap();
        assert_eq!(
            lookups.answer(id, &Looked::Limited, now),
            Settled::Done(Some(Missing::SlowDown))
        );
        assert_eq!(
            lookups.step_direct(
                1,
                Some(&spotify_song(1)),
                false,
                LOOKUP_AFTER,
                now,
                &mut ids
            ),
            None
        );
        lookups.new_song();
        let resting = now + LOOKUP_REST - Duration::from_secs(1);
        assert_eq!(
            lookups.step_direct(
                2,
                Some(&spotify_song(2)),
                false,
                LOOKUP_AFTER,
                resting,
                &mut ids
            ),
            None
        );
        assert_eq!(
            lookups.why,
            Some(Missing::SlowDown),
            "said for the next song"
        );
        let rested = now + LOOKUP_REST;
        let (mut id, ..) = lookups
            .step_direct(
                2,
                Some(&spotify_song(2)),
                false,
                LOOKUP_AFTER,
                rested,
                &mut ids,
            )
            .expect("asked again once the rest is over");
        // Each further slow-down in the session rests twice as long: 10, 20, 40, then 60 minutes, and no longer.
        let mut at = rested;
        for minutes in [10, 20, 40, 60, 60] {
            assert_eq!(
                lookups.answer(id, &Looked::Limited, at),
                Settled::Done(Some(Missing::SlowDown))
            );
            let rest = Duration::from_secs(minutes * 60);
            let almost = at + rest - Duration::from_secs(1);
            assert_eq!(
                lookups.step_direct(
                    2,
                    Some(&spotify_song(2)),
                    false,
                    LOOKUP_AFTER,
                    almost,
                    &mut ids
                ),
                None,
                "{minutes} minutes"
            );
            at += rest;
            id = lookups
                .step_direct(2, Some(&spotify_song(2)), false, LOOKUP_AFTER, at, &mut ids)
                .expect("after the rest")
                .0;
        }
        // A slow-down that answers a song the host has already moved on from still holds.
        let mut lookups = Lookups::default();
        let (id, ..) = lookups
            .step_direct(1, Some(&spotify_song(1)), false, LOOKUP_SOON, now, &mut ids)
            .unwrap();
        lookups.new_song();
        assert_eq!(lookups.answer(id, &Looked::Limited, now), Settled::Stale);
        assert_eq!(
            lookups.step_direct(
                2,
                Some(&spotify_song(2)),
                false,
                LOOKUP_AFTER,
                now,
                &mut ids
            ),
            None
        );
        assert_eq!(lookups.why, Some(Missing::SlowDown));
        let mut lookups = Lookups::default();
        let song = spotify_song(3);
        let (mut id, ..) = lookups
            .step_direct(3, Some(&song), false, LOOKUP_AFTER, now, &mut ids)
            .unwrap();
        for tries in 1..LOOKUP_TRIES {
            assert_eq!(lookups.answer(id, &Looked::Failed, now), Settled::Again);
            assert_eq!(
                lookups.step_direct(3, Some(&song), false, LOOKUP_AFTER, now, &mut ids),
                None,
                "not at once"
            );
            let again = now + LOOKUP_AGAIN * u32::from(tries);
            id = lookups
                .step_direct(3, Some(&song), false, LOOKUP_AFTER, again, &mut ids)
                .unwrap()
                .0;
        }
        assert_eq!(
            lookups.answer(id, &Looked::Failed, now),
            Settled::Done(Some(Missing::Failed))
        );
        assert_eq!(missing_name(Missing::Failed), "failed");
        assert_eq!(
            lookups.answer(id, &Looked::NotHere, now),
            Settled::Stale,
            "an answer counts once"
        );
        // A song of the guest's own files, or one without a service, is never looked up.
        let mut lookups = Lookups::default();
        assert_eq!(
            lookups.step_direct(4, Some(&spotify_song(4)), true, LOOKUP_AFTER, now, &mut ids),
            None
        );
        assert_eq!(
            lookups.step_direct(4, None, false, LOOKUP_AFTER, now, &mut ids),
            None
        );
    }

    #[test]
    fn the_host_shares_a_spotify_or_soundcloud_song_by_which_song_it_is_and_nothing_else_of_other_services()
     {
        use banana_core::ids::{AddonTrackRef, CatalogId, LocalId};
        use banana_core::soundcloud::Permalink;
        let local = TrackIdentity::Local(LocalId::parse(&format!("l.{}", "a".repeat(32))).unwrap());
        assert_eq!(
            shared_service(&local),
            Some(None),
            "a song of this PC, by its tags only"
        );
        let spotify = "spotify:track:4cOdK2wGLETKBW3PvgPWqT";
        let shared = shared_service(&TrackIdentity::Addon(
            AddonTrackRef::new("spotify", spotify).unwrap(),
        ));
        assert_eq!(
            shared,
            Some(Some(ServiceSong::new(Service::Spotify, spotify).unwrap()))
        );
        let link = "https://soundcloud.com/some-one/a-song";
        let shared = shared_service(&TrackIdentity::SoundCloud(Permalink::parse(link).unwrap()));
        assert_eq!(
            shared,
            Some(Some(ServiceSong::new(Service::Soundcloud, link).unwrap()))
        );
        let playlist = Permalink::parse("https://soundcloud.com/some-one/sets/a-list").unwrap();
        assert_eq!(shared_service(&TrackIdentity::SoundCloud(playlist)), None);
        let apple = TrackIdentity::Catalog(CatalogId::new("1440857781").unwrap());
        if cfg!(feature = "listen-apple") {
            assert_eq!(
                shared_service(&apple),
                Some(Some(
                    ServiceSong::new(Service::Apple, "1440857781").unwrap()
                )),
                "an Apple Music song by its catalogue number alone"
            );
        } else {
            assert_eq!(
                shared_service(&apple),
                None,
                "Apple Music songs stay unshared without the switch"
            );
        }
        let upload = TrackIdentity::LibraryUpload(
            banana_core::ids::LibraryId::new("i.KoJeg8VCZ5PRJ").unwrap(),
        );
        assert_eq!(shared_service(&upload), None, "an upload never leaves");
        assert_eq!(missing_name(Missing::NoService), "noService");
    }
    #[test]
    fn only_the_exact_page_frame_is_a_listen_request() {
        let frame = |payload: &str| {
            format!(r#"{{"v":1,"id":3,"sender":"ui","op":"listenTogether","payload":{payload}}}"#)
        };
        assert!(matches!(
            page_request(&frame(r#"{"do":"rules","invite":"all"}"#)),
            Some(PageRequest::Rules {
                add: None,
                invite: Some(Who::All)
            })
        ));
        for bad in [
            r#"{"do":"rules"}"#,
            r#"{"do":"rules","invite":"anyone"}"#,
            r#"{"do":"host","invite":"all"}"#,
            r#"{"do":"rules","add":"all","code":"X"}"#,
        ] {
            assert!(page_request(&frame(bad)).is_none(), "{bad}");
        }
        assert!(matches!(
            page_request(&frame(r#"{"do":"host"}"#)),
            Some(PageRequest::Host { internet: false })
        ));
        assert!(matches!(
            page_request(&frame(r#"{"do":"host","over":"internet"}"#)),
            Some(PageRequest::Host { internet: true })
        ));
        assert!(matches!(
            page_request(&frame(r#"{"do":"join","code":"ABC-DEF"}"#)),
            Some(PageRequest::Join(code)) if code == "ABC-DEF"
        ));
        assert!(matches!(
            page_request(&frame(r#"{"do":"sync"}"#)),
            Some(PageRequest::Sync)
        ));
        assert!(matches!(
            page_request(&frame(r#"{"do":"leave"}"#)),
            Some(PageRequest::Leave)
        ));
        for bad in [
            frame(r#"{"do":"seek"}"#),
            frame(r#"{"do":"host","port":1}"#),
            frame(r#"{"do":"host","over":"lan"}"#),
            frame(r#"{"do":"join","code":"ABC-DEF","over":"internet"}"#),
            frame(r#"{"do":"join"}"#),
            r#"{"v":1,"id":3,"sender":"shell","op":"listenTogether","payload":{"do":"host"}}"#
                .to_owned(),
            r#"{"v":1,"id":0,"sender":"ui","op":"listenTogether","payload":{"do":"host"}}"#
                .to_owned(),
            r#"{"v":1,"id":3,"sender":"ui","op":"togglePlay","payload":{}}"#.to_owned(),
            frame(&format!(r#"{{"do":"join","code":"{}"}}"#, "A".repeat(600))),
        ] {
            assert!(page_request(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_status_names_every_way_a_session_ends() {
        for end in [
            End::Closed,
            End::Left,
            End::Lost,
            End::Refused,
            End::TooManyTries,
            End::Expired,
            End::NotFound,
            End::WrongCode,
            End::PortBusy,
            End::Failed,
        ] {
            assert!(!reason(end).is_empty());
        }
    }

    #[test]
    fn a_new_listen_is_off_and_says_so_once() {
        let (tx, _rx) = mpsc::channel();
        let mut listen = Listen::new(tx, None);
        let first: serde_json::Value =
            serde_json::from_str(&listen.take_status().unwrap()).unwrap();
        assert_eq!(first["state"], "off");
        assert_eq!(first.get("code"), None);
        assert_eq!(listen.take_status(), None);
        listen.page(PageRequest::Status);
        assert!(listen.take_status().is_some());
        assert_eq!(listen.wake(Instant::now()), None);
    }

    #[test]
    fn a_link_only_offers_its_code_and_never_joins() {
        let (tx, _rx) = mpsc::channel();
        let mut listen = Listen::new(tx, None);
        listen.place = Some(internet::Place::ThisPc(1));
        let now = Instant::now();
        listen.link("banana-music://listen/k7mq4-xp2rt9", now);
        let status: serde_json::Value =
            serde_json::from_str(&listen.take_status().unwrap()).unwrap();
        assert_eq!(status["state"], "off", "nothing joins by itself");
        assert_eq!(status["offer"]["code"], "K7MQ4-XP2RT9");
        assert_eq!(status["offer"]["n"], 1);
        // The same link again at once counts once; later it is offered again.
        listen.link(
            "banana-music://listen/K7MQ4-XP2RT9",
            now + Duration::from_millis(300),
        );
        assert_eq!(listen.take_status(), None);
        listen.link(
            "banana-music://listen/K7MQ4-XP2RT9",
            now + Duration::from_secs(2),
        );
        assert!(listen.take_status().unwrap().contains(r#""n":2"#));
        // Anything else is not a link to Listen together.
        listen.link(
            "banana-music://listen/K7MQ4-XP2RT9?join=1",
            now + Duration::from_secs(4),
        );
        listen.link(
            "banana-music://song/k3v9x2m1qa",
            now + Duration::from_secs(4),
        );
        assert_eq!(listen.take_status(), None);
        // While a session runs a link changes nothing.
        listen.page(PageRequest::Join("K7MQ4-XP2RT9".into()));
        listen.take_status();
        listen.link(
            "banana-music://listen/AAAAA-XP2RT9",
            now + Duration::from_secs(6),
        );
        let status: serde_json::Value =
            serde_json::from_str(&listen.take_status().unwrap_or_else(|| "{}".into())).unwrap();
        assert!(status.get("offer").is_none(), "{status}");
    }

    #[test]
    fn a_guest_whose_invited_person_came_can_invite_again() {
        let mut listen = Listen::new(mpsc::channel().0, None);
        let mut router = Router::new(banana_host::HostMode::Demo);
        listen.place = Some(internet::Place::ThisPc(1));
        listen.page(PageRequest::Join("K7MQ4-XP2RT9".into()));
        let now = listen.session;
        let person = |place, host| Person::bounded(place, "Ana", None, None, host).unwrap();
        let people = |n: u16| ToGuest::People {
            people: (0..n).map(|place| person(place, place == 0)).collect(),
        };
        for event in [
            Event::Joined,
            Event::Message(people(2)),
            Event::Message(ToGuest::Code {
                code: "K7MQ4-XP2RT9".into(),
            }),
        ] {
            listen.handle(ListenMsg::Guest(now, event), &mut router);
        }
        assert_eq!(listen.status().more.as_deref(), Some("K7MQ4-XP2RT9"));
        // The same list again keeps the code on screen.
        listen.handle(
            ListenMsg::Guest(now, Event::Message(people(2))),
            &mut router,
        );
        assert!(listen.status().more.is_some());
        // The invited person came: the code is used up, and asking again gets a new one.
        listen.handle(
            ListenMsg::Guest(now, Event::Message(people(3))),
            &mut router,
        );
        assert_eq!(listen.status().more, None);
        // Also when another guest left in the same moment, so that the list is as long as before.
        let next = ToGuest::Code {
            code: "K7MQ4-XP2RT9".into(),
        };
        listen.handle(ListenMsg::Guest(now, Event::Message(next)), &mut router);
        let changed = ToGuest::People {
            people: vec![person(0, true), person(1, false), person(3, false)],
        };
        listen.handle(ListenMsg::Guest(now, Event::Message(changed)), &mut router);
        assert_eq!(listen.status().more, None);
    }

    /// A guest over the internet that has joined and hears `messages`.
    fn guest_that_hears(messages: Vec<ToGuest>) -> (Listen, Router) {
        let mut listen = Listen::new(mpsc::channel().0, None);
        let mut router = Router::new(banana_host::HostMode::Demo);
        listen.place = Some(internet::Place::ThisPc(1));
        listen.page(PageRequest::Join(CODE.into()));
        let now = listen.session;
        listen.handle(ListenMsg::Guest(now, Event::Joined), &mut router);
        for message in messages {
            listen.handle(ListenMsg::Guest(now, Event::Message(message)), &mut router);
        }
        (listen, router)
    }

    fn rules(invite: Who) -> ToGuest {
        ToGuest::Rules {
            add: Who::All,
            invite,
            repeat: wire::Repeat::Off,
        }
    }

    fn people_list(n: u16) -> ToGuest {
        let person = |place| Person::bounded(place, "Ana", None, None, place == 0).unwrap();
        ToGuest::People {
            people: (0..n).map(person).collect(),
        }
    }

    #[test]
    fn a_guest_forgets_a_code_nobody_used_after_ten_minutes_whatever_the_host_says() {
        let code = ToGuest::Code { code: CODE.into() };
        let (mut listen, _router) = guest_that_hears(vec![rules(Who::All), people_list(2), code]);
        let came = Instant::now();
        listen.drop_old_code(came + net::CODE_LIFETIME - Duration::from_secs(5));
        assert_eq!(listen.status().more.as_deref(), Some(CODE));
        listen.drop_old_code(came + net::CODE_LIFETIME);
        let status = listen.status();
        assert_eq!(status.more, None);
        assert_eq!(
            status.can.map(|can| can.invite),
            Some(true),
            "and can ask again"
        );
    }

    #[test]
    fn the_rule_off_and_on_clears_a_code_and_a_list_before_a_code_does_not() {
        let code = || ToGuest::Code { code: CODE.into() };
        let start = || vec![rules(Who::All), people_list(2), code()];
        // What the host sends when a code ran out.
        let mut messages = start();
        messages.extend([rules(Who::Host), rules(Who::All)]);
        let (listen, _router) = guest_that_hears(messages);
        assert_eq!(listen.status().more, None);
        assert_eq!(listen.status().can.map(|can| can.invite), Some(true));
        // What it sends with the next code: the new person first, and the held back list again later.
        let mut messages = start();
        messages.extend([people_list(3), code(), people_list(3)]);
        let (listen, _router) = guest_that_hears(messages);
        assert_eq!(listen.status().more.as_deref(), Some(CODE));
    }

    #[test]
    fn a_guest_is_offered_no_code_while_the_mash_is_full() {
        for (people, invite) in [(7, true), (8, false)] {
            let (listen, _router) = guest_that_hears(vec![rules(Who::All), people_list(people)]);
            assert_eq!(listen.status().can.map(|can| can.invite), Some(invite));
        }
    }

    #[test]
    fn an_event_of_an_earlier_session_changes_nothing() {
        let (tx, _rx) = mpsc::channel();
        let mut listen = Listen::new(tx, None);
        let mut router = Router::new(banana_host::HostMode::Demo);
        // A server on this PC that isn't there: the join's own thread fails on its own, and says so on `_rx`.
        listen.place = Some(internet::Place::ThisPc(1));
        listen.page(PageRequest::Join("K7MQ4-XP2RT9".into()));
        let now = listen.session;
        listen.handle(
            ListenMsg::Guest(now.wrapping_sub(1), Event::Ended(End::Lost)),
            &mut router,
        );
        let status = listen.take_status().unwrap();
        assert!(
            status.contains(r#""state":"joining""#),
            "the old session's end was ignored: {status}"
        );
        listen.handle(ListenMsg::Guest(now, Event::Ended(End::Lost)), &mut router);
        assert!(listen.take_status().unwrap().contains(r#""reason":"lost""#));
    }

    #[test]
    fn a_code_that_cannot_be_one_ends_the_join_at_once() {
        let (tx, _rx) = mpsc::channel();
        let mut listen = Listen::new(tx, None);
        listen.page(PageRequest::Join("hello".into()));
        let status = listen.take_status().unwrap();
        assert!(status.contains(r#""reason":"wrongCode""#), "{status}");
    }
    #[test]
    fn an_apple_music_lookup_goes_to_the_listeners_own_apple_music_and_its_answers_read_like_an_add_ons()
     {
        let mut router = Router::new(banana_host::HostMode::Demo);
        let expected = if cfg!(feature = "listen-apple") {
            Looked::NoService
        } else {
            Looked::NotHere
        };
        assert_eq!(ask_apple(&mut router, 1, "1440857781"), Some(expected));
        assert_eq!(
            ask_apple(&mut router, 2, "i.KoJeg8VCZ5PRJ"),
            Some(Looked::NotHere)
        );
        assert!(router.take_apple_requests().is_empty(), "nothing is asked");
        assert_eq!(
            apple_looked(AppleListenFound::NotConnected),
            Looked::SignedOut
        );
        assert_eq!(apple_looked(AppleListenFound::Off), Looked::NoService);
        assert_eq!(apple_looked(AppleListenFound::Failed), Looked::Failed);
        assert_eq!(apple_looked(AppleListenFound::NotHere), Looked::NotHere);
        assert_eq!(apple_looked(AppleListenFound::Limited), Looked::Limited);
    }

    #[test]
    fn apple_music_keeps_step_by_its_own_limits_and_the_log_holds_times_only() {
        use banana_core::ids::{CatalogId, LocalId};
        let apple = TrackIdentity::Catalog(CatalogId::new("1440857781").unwrap());
        let local = TrackIdentity::Local(LocalId::parse(&format!("l.{}", "a".repeat(32))).unwrap());
        assert_eq!(tuning_for(&apple), Tuning::APPLE);
        assert_eq!(tuning_for(&local), Tuning::LOCAL);
        let soundcloud = TrackIdentity::SoundCloud(
            banana_core::soundcloud::Permalink::parse("https://soundcloud.com/some-one/a-song")
                .unwrap(),
        );
        assert_eq!(tuning_for(&soundcloud), Tuning::SOUNDCLOUD);
        assert_eq!(
            delay_line(player_name(&apple), Learned::Started { ms: 1_480 }),
            "listen apple start 1480 ms"
        );
        assert_eq!(
            delay_line(
                player_name(&local),
                Learned::Seeked {
                    lead_ms: 400,
                    missed_ms: -320
                }
            ),
            "listen local seek took 720 ms (aimed 400 ms ahead, heard -320 ms off)"
        );
    }

    #[test]
    fn a_lookup_that_brings_no_answer_counts_as_failed_in_passing() {
        let (start, mut ids) = (Instant::now(), 0);
        let mut lookups = Lookups::default();
        let song = spotify_song(1);
        let (first, ..) = lookups
            .step_direct(1, Some(&song), false, LOOKUP_SOON, start, &mut ids)
            .unwrap();
        assert_eq!(
            lookups.step_direct(
                1,
                Some(&song),
                false,
                LOOKUP_SOON,
                start + LOOKUP_WAIT / 2,
                &mut ids
            ),
            None,
            "still waiting"
        );
        let silent = start + LOOKUP_WAIT;
        assert_eq!(
            lookups.step_direct(1, Some(&song), false, LOOKUP_SOON, silent, &mut ids),
            None
        );
        let (again, ..) = lookups
            .step_direct(
                1,
                Some(&song),
                false,
                LOOKUP_SOON,
                silent + LOOKUP_AGAIN,
                &mut ids,
            )
            .unwrap();
        assert_ne!(again, first);
        assert_eq!(
            lookups.answer(first, &Looked::NotHere, silent),
            Settled::Stale,
            "a late answer counts no more"
        );
    }
}
