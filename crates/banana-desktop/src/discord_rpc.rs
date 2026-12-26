//! Local Discord Rich Presence over Discord's named pipe (`\\?\pipe\discord-ipc-0`..`9`).
//!
//! Runs on its own thread with a single coalescing state slot, so the core thread and playback never block on pipe I/O.
//! Banana itself makes no network calls here and uses no tokens, bot accounts or secrets. When Discord is not running or
//! closes the pipe, the worker stays quiet and tries again lazily on a slow timer while the setting is on.
//!
//! Pictures go to Discord as public web addresses, which Discord then downloads: the album cover's address at Apple or
//! SoundCloud ([`public_cover`]) and Banana's logo at GitHub. Nothing is uploaded, and a cover from the user's own files
//! has no public address, so the logo stands in for it. The card's buttons open Banana's page and the song's public page
//! ([`song_link`]). What the card shows is the user's choice in Settings ([`DiscordCard`]).

use banana_core::{
    discord::{CardLine, CardTime, DiscordCard, MemberName, OpenSongIn, SmallImage, WhenPaused},
    ids::{EntryId, TrackIdentity},
    lyrics::{LyricLine, Lyrics, LyricsText},
    queue::Origin,
    session::{EntryView, QueueSnapshot},
};
use serde_json::{Map, Value, json};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Standard Discord local IPC opcodes.
const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;
const OP_PING: u32 = 3;
const OP_PONG: u32 = 4;

/// Maximum frames read while waiting for one RPC reply (skips/answers pings).
const MAX_REPLY_FRAMES: usize = 16;
/// Maximum time `Drop` waits for the RPC worker thread before detaching so quit cannot hang on a frozen pipe.
const STOP_JOIN_TIMEOUT: Duration = Duration::from_millis(500);
/// A line stays up this long at most when the next one is further off: a longer stretch is shown as the normal card.
const LINE_HOLD_MS: u32 = 8_000;
/// Updates of a window that a new lyric line may not use, kept free for a pause, a seek or a new song.
const KEPT_FOR_CHANGES: usize = 1;
/// Discord's Game SDK documentation allows 5 activity updates in 20 seconds; the RPC documentation names no number.
const UPDATE_LIMIT: usize = 5;
const UPDATE_WINDOW: Duration = Duration::from_secs(20);
/// Drift threshold above which a playing position update counts as a seek or Repeat One restart.
const SEEK_DRIFT_MS: u64 = 2000;
/// How far a playing song may be from where the card's own count has it before the worker hears about it.
const COUNT_DRIFT_MS: u32 = 100;

/// Hard cap on any reply read from the local pipe.
const MAX_FRAME_BYTES: usize = 64 * 1024;
/// Discord refuses an activity with a longer text field.
const MAX_FIELD_CHARS: usize = 128;
/// Discord refuses an activity with a one-character text field, which songs, artists and albums do have.
const MIN_FIELD_CHARS: usize = 2;
/// Makes a one-character field long enough for Discord without showing anything.
const INVISIBLE_PAD: char = '\u{200b}';
/// Discord refuses an activity with a longer picture address.
const MAX_IMAGE_URL_BYTES: usize = 300;
/// Discord's activity type for "Listening to Banana".
const LISTENING: u8 = 2;
/// Banana's picture for a song without a cover: the yellow wave on the ink tile, as the preview in Settings draws it. Both
/// pictures are files in the public repository, at a fixed commit so that moving one later does not break it.
const LOGO_URL: &str = "https://raw.githubusercontent.com/banana-music/banana/12825155c19e0c018ed33f1b0162fe2e108f47ff/assets/brand/app-icons/png/dark/icon-dark-discord-cover-512.png";
/// The same wave for the corner picture, which Discord crops to a tiny circle, small enough that no bar is clipped.
const SMALL_LOGO_URL: &str = "https://raw.githubusercontent.com/banana-music/banana/12825155c19e0c018ed33f1b0162fe2e108f47ff/assets/brand/app-icons/png/dark/icon-dark-discord-small-256.png";
const LOGO_TEXT: &str = "Banana";
const BANANA_BUTTON: &str = "Listen on Banana";
const BANANA_PAGE: &str = "https://github.com/banana-music/banana";
const SONG_BUTTON: &str = "Open Song";
/// Discord refuses an activity with a longer button address.
const MAX_BUTTON_URL_BYTES: usize = 512;
/// Slow lazy retry interval while Discord is not running and the switch is on.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(15);
/// Pipe indices Discord probes (`discord-ipc-0` through `discord-ipc-9`).
#[cfg(windows)]
const PIPE_SLOTS: u8 = 10;

/// Public Discord application ID, if supplied at build time (`BANANA_DISCORD_CLIENT_ID`).
/// No secret, token, or bot account is used or stored.
pub(crate) fn configured_client_id() -> Option<&'static str> {
    option_env!("BANANA_DISCORD_CLIENT_ID")
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit()))
}

/// Snapshot of what Banana wants shown in Discord, built strictly from data already in memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PresenceTrack {
    pub(crate) entry: EntryId,
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) album: Option<String>,
    pub(crate) playing: bool,
    pub(crate) elapsed_ms: Option<u32>,
    pub(crate) duration_ms: Option<u32>,
    /// The album cover's public address (see [`public_cover`]).
    pub(crate) cover: Option<String>,
    /// The public address of a picture of the artist, under the same rules as the cover.
    pub(crate) artist_picture: Option<String>,
    /// Where the Open Song button leads (see [`open_song`]).
    pub(crate) link: Option<String>,
    /// The user's choices, which are part of what is shown: a change is sent at once.
    pub(crate) card: DiscordCard,
    /// The song's timed lyrics, only while the card shows lyrics.
    pub(crate) lyrics: Option<Arc<Vec<LyricLine>>>,
}

/// The lines of timed lyrics, for the card. Plain lyrics have no line being sung.
pub(crate) fn timed_lines(lyrics: &Lyrics) -> Option<Arc<Vec<LyricLine>>> {
    match &lyrics.text {
        LyricsText::Synced(lines) => {
            // The card changes line by line, so it needs no word times.
            let line = |line: &LyricLine| LyricLine {
                at_ms: line.at_ms,
                text: line.text.clone(),
                words: Vec::new(),
            };
            Some(Arc::new(lines.iter().map(line).collect()))
        }
        LyricsText::Plain(_) => None,
    }
}

/// The line being sung at the song's position and the one after it, or `None` for the normal card: before the first
/// line, in a long stretch without words, after the last line, and whenever the song does not play.
fn sung(track: &PresenceTrack) -> Option<(&str, Option<&str>)> {
    let lines = track.lyrics.as_deref().filter(|_| track.card.live_lyrics)?;
    let now = track.elapsed_ms.filter(|_| track.playing)?;
    let next = lines.partition_point(|line| line.at_ms <= now);
    let at = next.checked_sub(1)?;
    let started = lines[at].at_ms;
    let until = lines.get(next).map(|line| line.at_ms);
    let long = until.is_none_or(|until| until - started > LINE_HOLD_MS);
    if long && now - started >= LINE_HOLD_MS {
        return None;
    }
    let words = |line: &&LyricLine| !line.text.trim().is_empty();
    // A short empty line keeps the words just sung; a long one is a break.
    let current = match lines[..=at].iter().rev().find(words) {
        Some(line) if words(&&lines[at]) || !long => line,
        _ => return None,
    };
    let following = lines[next..].iter().find(words);
    Some((current.text.trim(), following.map(|line| line.text.trim())))
}

/// The form of a cover's address that may go to Discord, or `None`. Only a plain `https` address on the public picture
/// hosts of Apple Music and SoundCloud passes, with no query or fragment, where a signed or personal address would carry
/// its key.
fn public_cover(address: &str) -> Option<String> {
    // The Apple player leaves the crop open in some addresses; `bb` is the plain square that Banana shows.
    let address = address.replace("{c}", "bb");
    let host = address.strip_prefix("https://")?.split('/').next()?;
    let soundcloud = host
        .strip_suffix(".sndcdn.com")
        .and_then(|edge| edge.strip_prefix('i'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let apple = host.strip_suffix(".mzstatic.com").is_some_and(|edge| {
        edge.split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    });
    let plain = address
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-._~:/%+,;=@!()".contains(&b));
    (plain && address.len() <= MAX_IMAGE_URL_BYTES && (apple || soundcloud)).then_some(address)
}

/// The public page of a song at the service it plays from, built only from the id or link Banana holds for it, or `None`.
/// Every form is plain: no query, and so no tracking or personal data. An Apple link names no country, which would be the
/// user's; Apple picks one. A SoundCloud [`Permalink`](banana_core::soundcloud::Permalink) is always a public page, never
/// a private share link with its secret part.
fn song_link(identity: &TrackIdentity, origin: &Origin) -> Option<String> {
    match (identity, origin) {
        // Of a playlist link, the page of the sound that is playing.
        (
            TrackIdentity::SoundCloud(_),
            Origin::SoundCloud {
                sound_url: Some(sound),
                ..
            },
        ) => Some(sound.as_str().to_owned()),
        (TrackIdentity::SoundCloud(link), _) if !link.is_playlist() => {
            Some(link.as_str().to_owned())
        }
        (TrackIdentity::Catalog(id), _) => {
            let id = id.as_str();
            (id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()))
                .then(|| format!("https://music.apple.com/song/{id}"))
        }
        (TrackIdentity::Addon(track), _) if track.source() == "spotify" => {
            let id = track.id().strip_prefix("spotify:track:")?;
            (id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
                .then(|| format!("https://open.spotify.com/track/{id}"))
        }
        _ => None,
    }
}

/// Where the Open Song button leads for the user's choice of service. A song that plays from another service, or from the
/// user's own files, opens a search for its title and artist there. Nothing is looked up for it.
fn open_song(
    choice: OpenSongIn,
    identity: &TrackIdentity,
    origin: &Origin,
    title: &str,
    artist: &str,
) -> Option<String> {
    let exact = song_link(identity, origin);
    let (site, search) = match choice {
        OpenSongIn::Match => return exact,
        OpenSongIn::Apple => (
            "https://music.apple.com/",
            "https://music.apple.com/search?term=",
        ),
        OpenSongIn::Soundcloud => (
            "https://soundcloud.com/",
            "https://soundcloud.com/search?q=",
        ),
        OpenSongIn::Spotify => (
            "https://open.spotify.com/",
            "https://open.spotify.com/search/",
        ),
    };
    exact
        .filter(|link| link.starts_with(site))
        .or_else(|| Some(search_page(search, &format!("{title} {artist}"))))
}

/// A search address: `text` percent-encoded after `base`, cut between characters where Discord's limit ends.
fn search_page(base: &str, text: &str) -> String {
    let mut url = base.to_owned();
    for c in text.trim().chars() {
        let mut encoded = String::new();
        for byte in c.encode_utf8(&mut [0; 4]).bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                encoded.push(char::from(byte));
            } else {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        }
        if url.len() + encoded.len() > MAX_BUTTON_URL_BYTES {
            break;
        }
        url.push_str(&encoded);
    }
    url
}

/// Extracts presence metadata from the live queue snapshot without making any provider calls.
/// Works for local tracks, Apple Music, and SoundCloud using whatever metadata Banana already holds. `address_of` gives
/// the web address of a cover Banana holds under an art path, and `artist_picture_of` that of the song's artist.
/// `None` while there is nothing to show, which is also a paused song the user hides.
pub(crate) fn presence_from_snapshot(
    snapshot: &QueueSnapshot,
    card: DiscordCard,
    address_of: impl Fn(&str) -> Option<String>,
    artist_picture_of: impl Fn(&TrackIdentity) -> Option<String>,
) -> Option<PresenceTrack> {
    let QueueSnapshot::Open {
        current: Some(entry),
        playing,
        position_ms,
        ..
    } = snapshot
    else {
        return None;
    };
    if !playing && card.when_paused == WhenPaused::Hide {
        return None;
    }
    let track = &entry.entry.track;
    let title = track.title.as_str().trim().to_owned();
    let artist = track.artist.as_str().trim().to_owned();
    if title.is_empty() && artist.is_empty() {
        return None;
    }
    let album = track
        .album
        .as_ref()
        .map(|a| a.as_str().trim().to_owned())
        .filter(|a| !a.is_empty());
    let art_path = art_path_of(entry);
    let link = open_song(
        card.open_song_in,
        &track.identity,
        &entry.entry.origin,
        &title,
        &artist,
    );
    Some(PresenceTrack {
        entry: entry.entry.id,
        card,
        artist_picture: artist_picture_of(&track.identity)
            .as_deref()
            .and_then(public_cover),
        link,
        lyrics: None,
        title,
        artist,
        album,
        playing: *playing,
        elapsed_ms: if *playing { Some(*position_ms) } else { None },
        duration_ms: track.duration_ms.filter(|ms| *ms > 0),
        cover: art_path
            .and_then(address_of)
            .as_deref()
            .and_then(public_cover),
    })
}

/// The picture Banana holds for an entry, under its own art path.
fn art_path_of(entry: &EntryView) -> Option<&str> {
    entry.art_url.as_deref().or(match &entry.entry.origin {
        Origin::SoundCloud { thumbnail_url, .. } => thumbnail_url.as_deref(),
        _ => None,
    })
}

/// What Settings shows of the card: a song with the user's choices, where it is, and the art path of its cover, which the
/// page may draw where Discord's web address may not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preview {
    track: PresenceTrack,
    position_ms: u32,
    art: Option<String>,
    /// The art path Banana holds the artist's picture at, once it has downloaded it (see [`ArtistPicture`]).
    artist_art: Option<String>,
    /// A sample song, shown before anything has been played.
    sample: bool,
    /// A song of the Apple Music account, which must not stay here after that account is gone.
    apple: bool,
}

/// The artist's picture for the preview. The page may draw only Banana's own art, so the desktop downloads the picture
/// Discord is given and keeps the path here, one at a time and keyed by its address: an answer for a song that has gone
/// is dropped, and a failed download is not tried again until the address changes.
#[derive(Debug, Default)]
pub(crate) struct ArtistPicture {
    address: Option<String>,
    path: Option<String>,
}

impl ArtistPicture {
    /// The address to download now, if any: the preview draws `address` and it was not asked for yet, or its picture was
    /// dropped from the art store since.
    pub(crate) fn wanted(
        &mut self,
        address: Option<&str>,
        held: impl Fn(&str) -> bool,
    ) -> Option<String> {
        if self.address.as_deref() == address && self.path.as_deref().is_none_or(held) {
            return None;
        }
        self.address = address.map(str::to_owned);
        self.path = None;
        self.address.clone()
    }

    /// The download of `address` ended, at `path` or with no picture.
    pub(crate) fn arrived(&mut self, address: &str, path: Option<String>) {
        if self.address.as_deref() == Some(address) {
            self.path = path;
        }
    }

    /// Gives `preview` the picture of its own artist, when it is here.
    pub(crate) fn attach(&self, preview: &mut Preview) {
        preview.artist_art = preview
            .artist_address()
            .filter(|address| self.address.as_deref() == Some(*address))
            .and(self.path.clone());
    }
}

/// The sample song's cover: never sent to Discord, it only tells the page to draw a blank cover.
const SAMPLE_COVER: &str = "https://is1-ssl.mzstatic.com/image/thumb/sample/300x300bb.jpg";

/// The preview of the current song, built by [`presence_from_snapshot`] like the card itself. A song the user hides from
/// Discord while paused still has one: the page then says that nothing shows.
pub(crate) fn preview_from_snapshot(
    snapshot: &QueueSnapshot,
    card: DiscordCard,
    address_of: impl Fn(&str) -> Option<String>,
    artist_picture_of: impl Fn(&TrackIdentity) -> Option<String>,
) -> Option<Preview> {
    let shown = DiscordCard {
        when_paused: WhenPaused::Show,
        ..card
    };
    let track = presence_from_snapshot(snapshot, shown, address_of, artist_picture_of)?;
    let QueueSnapshot::Open {
        current: Some(entry),
        position_ms,
        ..
    } = snapshot
    else {
        return None;
    };
    Some(Preview {
        track: PresenceTrack { card, ..track },
        position_ms: *position_ms,
        art: art_path_of(entry).map(str::to_owned),
        artist_art: None,
        sample: false,
        apple: is_apple(entry),
    })
}

fn is_apple(view: &EntryView) -> bool {
    matches!(
        view.entry.track.identity,
        TrackIdentity::Catalog(_) | TrackIdentity::LibraryUpload(_)
    )
}

impl Preview {
    /// What stays in the preview when `snapshot` has no song to show: the last one, stopped. An Apple song stays only while one
    /// is current, since it leaves the queue when its account does.
    pub(crate) fn kept_after(self, snapshot: &QueueSnapshot, card: DiscordCard) -> Option<Self> {
        let current =
            matches!(snapshot, QueueSnapshot::Open { current: Some(view), .. } if is_apple(view));
        (!self.apple || current).then(|| self.stopped(card))
    }

    /// The address of the artist picture the card shows in its corner, when it shows one.
    pub(crate) fn artist_address(&self) -> Option<&str> {
        match self.track.card.small_image {
            SmallImage::Artist => self.track.artist_picture.as_deref(),
            SmallImage::Logo | SmallImage::None => None,
        }
    }

    /// The sample song the preview shows before anything has been played, under the user's choices like a real one. It is
    /// paused part way in, so its time stands still.
    pub(crate) fn sample(card: DiscordCard) -> Self {
        Self {
            track: PresenceTrack {
                entry: EntryId::from_raw(0),
                title: "Lovers Rock".into(),
                artist: "TV Girl".into(),
                album: Some("Who Really Cares".into()),
                playing: false,
                elapsed_ms: None,
                duration_ms: Some(213_000),
                cover: Some(SAMPLE_COVER.into()),
                artist_picture: None,
                link: Some(BANANA_PAGE.into()),
                card,
                lyrics: None,
            },
            position_ms: 84_000,
            art: None,
            artist_art: None,
            sample: true,
            apple: false,
        }
    }

    /// The timed lyrics of the previewed song, so the preview shows what the card shows. The sample song keeps none.
    pub(crate) fn set_lyrics(&mut self, lyrics: Option<Arc<Vec<LyricLine>>>) {
        if !self.sample {
            self.track.lyrics = lyrics;
        }
    }

    /// The last song, kept in the preview when nothing plays: no longer playing, and under the choices as they are now.
    pub(crate) fn stopped(mut self, card: DiscordCard) -> Self {
        self.track.card = card;
        self.track.playing = false;
        self.track.elapsed_ms = None;
        self
    }

    /// Whether the page needs this preview after `shown`, sent `since_ms` ago: anything on the card changed, or the song
    /// was moved. A playing song's position moving on with the clock is not a change, as on the card itself.
    pub(crate) fn differs_from(&self, shown: &Preview, since_ms: u64) -> bool {
        let still = |p: &Preview| PresenceTrack {
            elapsed_ms: None,
            ..p.track.clone()
        };
        if still(self) != still(shown)
            || sung(&self.track) != sung(&shown.track)
            || self.art != shown.art
            || self.artist_art != shown.artist_art
            || self.sample != shown.sample
        {
            return true;
        }
        let expected =
            u64::from(shown.position_ms) + if shown.track.playing { since_ms } else { 0 };
        expected.abs_diff(u64::from(self.position_ms)) > SEEK_DRIFT_MS
    }
}

/// What the page draws for the Discord card in Settings: the activities [`activity_payload`] builds for Discord from the
/// preview's song, as it would be playing and paused, so the preview cannot show other rules than the card. `paused` is
/// null when a paused song is hidden. `advancing` says whether the song plays, so the page moves the time on; `art` is the
/// cover's art path, which stands for the `cover` address, and `artistArt` the artist picture's, once Banana holds it;
/// `logo` and `smallLogo` are the addresses of Banana's pictures.
pub(crate) fn preview_payload(preview: Option<&Preview>, now_unix_ms: u64) -> Value {
    let Some(preview) = preview else {
        return Value::Null;
    };
    let activity = |playing: bool| {
        let track = PresenceTrack {
            playing,
            elapsed_ms: playing.then_some(preview.position_ms),
            ..preview.track.clone()
        };
        activity_payload(Some(&track), 0, 0, now_unix_ms)["args"]["activity"].take()
    };
    let paused = if preview.track.card.when_paused == WhenPaused::Hide {
        Value::Null
    } else {
        activity(false)
    };
    json!({
        "playing": activity(true),
        "paused": paused,
        "advancing": preview.track.playing,
        "sample": preview.sample,
        "now": now_unix_ms,
        "art": preview.art,
        "artistArt": preview.artist_art,
        "cover": preview.track.cover,
        "logo": LOGO_URL,
        "smallLogo": SMALL_LOGO_URL,
    })
}

/// A text field within Discord's length limits, or `None` for an empty one.
fn field(text: &str) -> Option<Value> {
    let mut out = clamp_chars(text, MAX_FIELD_CHARS);
    if out.is_empty() {
        return None;
    }
    if out.chars().count() < MIN_FIELD_CHARS {
        out.push(INVISIBLE_PAD);
    }
    Some(Value::String(out))
}

/// Truncates a string to at most `max_chars` Unicode scalars.
fn clamp_chars(text: &str, max_chars: usize) -> String {
    text.trim().chars().take(max_chars).collect()
}

/// Discord's `status_display_type`: which part of the activity the member list shows after "Listening to". It has no value
/// for the third line, so the first stands in for it.
fn member_name(name: MemberName, lines: &[(CardLine, &str)]) -> u8 {
    const NAME: u8 = 0;
    const STATE: u8 = 1;
    const DETAILS: u8 = 2;
    let wanted = match name {
        MemberName::Banana => return NAME,
        MemberName::Song => CardLine::Song,
        MemberName::Artist => CardLine::Artist,
    };
    match lines.iter().position(|(line, _)| *line == wanted) {
        Some(1) => STATE,
        _ => DETAILS,
    }
}

/// Builds a Discord `SET_ACTIVITY` payload: "Listening to Banana" with the song, the artist and the album under each other
/// in the user's order, beside the album cover. A line Banana does not know is left out and the next one moves up.
pub(crate) fn activity_payload(
    track: Option<&PresenceTrack>,
    pid: u32,
    request: u64,
    now_unix_ms: u64,
) -> Value {
    let activity = track.and_then(|t| {
        let card = t.card;
        let lines: Vec<(CardLine, &str)> = card
            .order
            .lines()
            .into_iter()
            .map(|line| {
                let text = match line {
                    CardLine::Song => t.title.as_str(),
                    CardLine::Artist => t.artist.as_str(),
                    CardLine::Album => t.album.as_deref().unwrap_or_default(),
                };
                (line, text)
            })
            .filter(|(_, text)| !text.is_empty())
            .collect();
        // With lyrics: the line being sung, the next one, then song and artist. The member list then says "Banana", so
        // it never shows a lyric line.
        let lyric = sung(t);
        let names = [t.title.as_str(), t.artist.as_str()]
            .into_iter()
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(" \u{00b7} ");
        let line = |at: usize| match lyric {
            Some((current, next)) => [current, next.unwrap_or_default(), names.as_str()][at],
            None => lines.get(at).map_or("", |(_, text)| text),
        };
        let member = if lyric.is_some() {
            MemberName::Banana
        } else {
            card.member_name
        };
        let mut obj = Map::new();
        obj.insert("type".into(), json!(LISTENING));
        obj.insert(
            "status_display_type".into(),
            json!(member_name(member, &lines)),
        );
        obj.insert("details".into(), field(line(0))?);
        let state = match (line(1), t.playing) {
            (second, true) => field(second),
            ("", false) => field("Paused"),
            // "Paused" stays readable after a line that is cut.
            (second, false) => {
                let suffix = " \u{00b7} Paused";
                let room = MAX_FIELD_CHARS - suffix.chars().count();
                field(&format!("{}{suffix}", clamp_chars(second, room)))
            }
        };
        if let Some(state) = state {
            obj.insert("state".into(), state);
        }

        // Discord shows the large picture's text as the third line of a Listening card.
        let mut assets = Map::new();
        if let Some(third) = field(line(2)) {
            assets.insert("large_text".into(), third);
        }
        let cover = t.cover.as_deref().filter(|_| card.cover);
        assets.insert("large_image".into(), json!(cover.unwrap_or(LOGO_URL)));
        let small = match (card.small_image, t.artist_picture.as_deref()) {
            (SmallImage::None, _) => None,
            (SmallImage::Artist, Some(picture)) => Some((picture, field(&t.artist))),
            // The logo is never there twice.
            _ => cover.map(|_| (SMALL_LOGO_URL, Some(json!(LOGO_TEXT)))),
        };
        if let Some((picture, text)) = small {
            assets.insert("small_image".into(), json!(picture));
            if let Some(text) = text {
                assets.insert("small_text".into(), text);
            }
        }
        obj.insert("assets".into(), Value::Object(assets));

        let mut buttons = Vec::new();
        if card.banana_button {
            buttons.push(json!({"label": BANANA_BUTTON, "url": BANANA_PAGE}));
        }
        if let Some(link) = t.link.as_ref().filter(|_| card.song_button) {
            buttons.push(json!({"label": SONG_BUTTON, "url": link}));
        }
        if !buttons.is_empty() {
            obj.insert("buttons".into(), Value::Array(buttons));
        }

        // With a start and an end Discord draws the bar, with the start alone the time passed. A paused song has neither, so
        // no clock runs. Discord has no time left on a Listening card: given the end alone, it counts up from the moment the
        // card changed, so that is never sent.
        if let Some(start) = start_ms(t, now_unix_ms) {
            let end = t
                .duration_ms
                .filter(|duration| t.elapsed_ms.is_some_and(|elapsed| elapsed < *duration))
                .map(|duration| start.saturating_add(u64::from(duration)));
            let mut ts = Map::new();
            ts.insert("start".into(), json!(start));
            if let Some(end) = end.filter(|_| card.time == CardTime::Bar) {
                ts.insert("end".into(), json!(end));
            }
            obj.insert("timestamps".into(), Value::Object(ts));
        }

        Some(Value::Object(obj))
    });

    json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": pid,
            "activity": activity,
        },
        "nonce": request.to_string(),
    })
}

/// Encodes one Discord IPC frame (`[opcode: u32 LE][len: u32 LE][json bytes]`).
pub(crate) fn encode_frame(opcode: u32, payload: &Value) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(payload)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let len = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Reads and validates one Discord IPC frame from `reader`.
pub(crate) fn read_frame(reader: &mut impl Read) -> io::Result<(u32, Value)> {
    let mut header = [0u8; 8];
    reader.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "discord ipc frame exceeds cap",
        ));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    Ok((opcode, value))
}

#[cfg(windows)]
fn pipe_path(slot: u8) -> String {
    format!(r"\\?\pipe\discord-ipc-{slot}")
}

/// Opens the first available Discord named pipe (`\\?\pipe\discord-ipc-0`..`9`) on Windows.
#[cfg(windows)]
fn open_discord_pipe() -> Option<std::fs::File> {
    for slot in 0..PIPE_SLOTS {
        if let Ok(file) = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(pipe_path(slot))
        {
            return Some(file);
        }
    }
    None
}

#[cfg(not(windows))]
fn open_discord_pipe() -> Option<std::fs::File> {
    None
}

fn read_reply(pipe: &mut (impl Read + Write), request: Option<&str>) -> io::Result<Value> {
    for _ in 0..MAX_REPLY_FRAMES {
        let (op, reply) = read_frame(pipe)?;
        match op {
            OP_CLOSE => {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "discord closed pipe",
                ));
            }
            OP_PING => {
                let pong = encode_frame(OP_PONG, &reply)?;
                pipe.write_all(&pong)?;
                pipe.flush()?;
            }
            OP_FRAME => match request {
                None => return Ok(reply),
                Some(want) if reply.get("nonce").and_then(Value::as_str) == Some(want) => {
                    return Ok(reply);
                }
                Some(_) => {
                    // Ignore unrelated frames (e.g., DISPATCH events) until the matching reply arrives.
                }
            },
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected discord ipc opcode",
                ));
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "too many frames without matching reply",
    ))
}

fn send_handshake(pipe: &mut (impl Read + Write), client_id: &str) -> io::Result<()> {
    let hello = json!({"v": 1, "client_id": client_id});
    let frame = encode_frame(OP_HANDSHAKE, &hello)?;
    pipe.write_all(&frame)?;
    pipe.flush()?;
    read_reply(pipe, None).map(|_| ())
}

pub(crate) fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| d.as_millis().try_into().ok())
        .unwrap_or(0)
}

/// Sends one `SET_ACTIVITY` payload. `false` when Discord answers that it refuses it and keeps showing what it had.
fn send_payload(pipe: &mut (impl Read + Write), payload: &Value) -> io::Result<bool> {
    let frame = encode_frame(OP_FRAME, payload)?;
    pipe.write_all(&frame)?;
    pipe.flush()?;
    let reply = read_reply(pipe, payload["nonce"].as_str())?;
    Ok(reply.get("evt").and_then(Value::as_str) != Some("ERROR"))
}

/// The activity updates of the last window, so there are never more than Discord takes.
struct Pace {
    window: Duration,
    sent: VecDeque<Instant>,
}

impl Pace {
    fn new(window: Duration) -> Self {
        Self {
            window,
            sent: VecDeque::new(),
        }
    }

    /// How long until the next update may go, or `None` when it may go now. `keep` slots stay free for later.
    fn wait_keeping(&mut self, now: Instant, keep: usize) -> Option<Duration> {
        while self
            .sent
            .front()
            .is_some_and(|&at| now.saturating_duration_since(at) >= self.window)
        {
            self.sent.pop_front();
        }
        let full = self.sent.len().checked_sub(UPDATE_LIMIT - keep)?;
        let oldest_in_the_way = self.sent.get(full)?;
        Some((*oldest_in_the_way + self.window).saturating_duration_since(now))
    }

    fn wait(&mut self, now: Instant) -> Option<Duration> {
        self.wait_keeping(now, 0)
    }

    fn note(&mut self, now: Instant) {
        self.sent.push_back(now);
    }
}

/// Waits for a free slot unless the frame is not wanted any more: false when Banana is quitting, Discord was turned off,
/// or the wait outlived the card. A position that only moved on with the song is the same card.
fn wait_for_slot(
    shared: &(Mutex<SharedState>, Condvar),
    pace: &mut Pace,
    card: &Option<PresenceTrack>,
) -> bool {
    let (lock, cv) = shared;
    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut waited = false;
    loop {
        if state.stop
            || !state.enabled
            || (waited && comparable_track(&state.track) != comparable_track(card))
        {
            return false;
        }
        let Some(wait) = pace.wait(Instant::now()) else {
            return true;
        };
        waited = true;
        state = cv
            .wait_timeout_while(state, wait, |s| !s.stop && s.enabled)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

/// Shows `track`, or nothing. Discord refuses a whole card for one picture or button it does not accept, so the song and
/// the artist alone are tried next. When it refuses those too, the card is cleared, so an earlier song never stays up, and
/// the error makes the worker connect and try again after the usual wait. `false` when `slot` stopped it before Discord
/// took any form, so what was asked for is not on the card.
fn send_activity(
    pipe: &mut (impl Read + Write),
    track: Option<&PresenceTrack>,
    request: &mut u64,
    now_unix: u64,
    // Asked before every frame; false stops without sending it.
    slot: &mut dyn FnMut() -> bool,
) -> io::Result<bool> {
    let mut payload = |track: Option<&PresenceTrack>| {
        let payload = activity_payload(track, std::process::id(), *request, now_unix);
        *request = request.wrapping_add(1);
        payload
    };
    if !slot() {
        return Ok(false);
    }
    if send_payload(pipe, &payload(track))? {
        return Ok(true);
    }
    if let Some(shown) = track {
        // Without its pictures the lyric card would not name the song, so the second try is the normal card.
        let mut plain = payload(Some(&PresenceTrack {
            lyrics: None,
            ..shown.clone()
        }));
        if let Some(card) = plain["args"]["activity"].as_object_mut() {
            card.remove("assets");
            card.remove("buttons");
        }
        if !slot() {
            return Ok(false);
        }
        if send_payload(pipe, &plain)? {
            return Ok(true);
        }
        if !slot() {
            return Ok(false);
        }
        send_payload(pipe, &payload(None))?;
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "discord refused the activity",
    ))
}

/// Asks Discord to answer. A restarted Discord has closed the pipe, which shows only when something is sent.
fn ping(pipe: &mut (impl Read + Write)) -> io::Result<()> {
    pipe.write_all(&encode_frame(OP_PING, &json!({}))?)?;
    pipe.flush()?;
    for _ in 0..MAX_REPLY_FRAMES {
        let (op, reply) = read_frame(pipe)?;
        match op {
            OP_PONG => return Ok(()),
            OP_PING => {
                pipe.write_all(&encode_frame(OP_PONG, &reply)?)?;
                pipe.flush()?;
            }
            OP_FRAME => {}
            _ => break,
        }
    }
    Err(io::Error::new(
        io::ErrorKind::ConnectionReset,
        "discord did not answer the ping",
    ))
}

/// Coalesced state passed from the core thread to the Discord RPC thread.
#[derive(Default)]
struct SharedState {
    enabled: bool,
    track: Option<PresenceTrack>,
    /// When `track` was handed in: its elapsed time was true then.
    taken: Option<Instant>,
    stop: bool,
    version: u64,
}

impl SharedState {
    /// Whether `next` is the card held here, only further on in the playing song, where the count already has it. Live
    /// lyrics need every step: the worker looks for the next line when it is woken.
    fn counts_to(&self, next: &Option<PresenceTrack>) -> bool {
        let (Some(held), Some(next)) = (&self.track, next) else {
            return false;
        };
        if !(held.playing && next.playing) || next.lyrics.is_some() {
            return false;
        }
        let (Some(from), Some(there), Some(taken)) = (held.elapsed_ms, next.elapsed_ms, self.taken)
        else {
            return false;
        };
        let counted =
            from.saturating_add(u32::try_from(taken.elapsed().as_millis()).unwrap_or(u32::MAX));
        counted.abs_diff(there) <= COUNT_DRIFT_MS
            && *held
                == (PresenceTrack {
                    elapsed_ms: held.elapsed_ms,
                    ..next.clone()
                })
    }

    /// The wanted card with a playing song's elapsed time brought up to now, so an update held back for a slot still
    /// carries the moment the song really started.
    fn current_track(&self) -> Option<PresenceTrack> {
        let mut track = self.track.clone()?;
        if track.playing
            && let Some(taken) = self.taken
        {
            let age = u32::try_from(taken.elapsed().as_millis()).unwrap_or(u32::MAX);
            track.elapsed_ms = track.elapsed_ms.map(|elapsed| elapsed.saturating_add(age));
        }
        Some(track)
    }
}

/// Background worker that owns the optional Discord IPC named pipe.
pub(crate) struct DiscordPresence {
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl DiscordPresence {
    /// Starts the background worker only when a build-time client ID is configured.
    pub(crate) fn start() -> Self {
        let client_id = configured_client_id().map(str::to_owned);
        if client_id.is_none() {
            return Self {
                shared: Arc::new((Mutex::new(SharedState::default()), Condvar::new())),
                thread: None,
            };
        }
        Self::start_with(client_id, Box::new(open_discord_pipe), RECONNECT_INTERVAL)
    }

    pub(crate) fn start_with<P: Read + Write + Send + 'static>(
        client_id: Option<String>,
        opener: Box<dyn FnMut() -> Option<P> + Send>,
        reconnect_interval: Duration,
    ) -> Self {
        Self::start_paced(client_id, opener, reconnect_interval, UPDATE_WINDOW)
    }

    fn start_paced<P: Read + Write + Send + 'static>(
        client_id: Option<String>,
        opener: Box<dyn FnMut() -> Option<P> + Send>,
        reconnect_interval: Duration,
        window: Duration,
    ) -> Self {
        let shared = Arc::new((Mutex::new(SharedState::default()), Condvar::new()));
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("banana-discord-rpc".into())
            .spawn(move || {
                run_worker(
                    worker_shared,
                    client_id,
                    opener,
                    reconnect_interval,
                    Pace::new(window),
                )
            })
            .ok();
        Self { shared, thread }
    }

    /// Shows what the queue is at. While a song is still starting the card stays as it is: the song is not heard yet, and
    /// calling it paused would be wrong. When its player starts again in the middle of it, the card shows no time until it
    /// is heard, because Discord counts a time on by itself.
    pub(crate) fn show(
        &self,
        enabled: bool,
        snapshot: Option<&QueueSnapshot>,
        track: Option<PresenceTrack>,
    ) {
        let starting = match snapshot {
            Some(QueueSnapshot::Open {
                play_pending: true,
                current,
                position_ms,
                ..
            }) if enabled => current.as_ref().map(|view| (view.entry.id, *position_ms)),
            _ => return self.update(enabled, track),
        };
        // From its beginning it is a new start, as with Repeat one.
        if let Some((entry, 1..)) = starting
            && let Some(shown) = self.shown().filter(|shown| shown.entry == entry)
            && shown.playing
        {
            self.update(
                true,
                Some(PresenceTrack {
                    elapsed_ms: None,
                    ..shown
                }),
            );
        }
    }

    /// The card as it was last handed in.
    fn shown(&self) -> Option<PresenceTrack> {
        let state = self.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        state.track.clone()
    }

    /// Updates the desired state without ever blocking on the pipe.
    pub(crate) fn update(&self, enabled: bool, mut track: Option<PresenceTrack>) {
        let (lock, cv) = &*self.shared;
        let mut state = match lock.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        // Banana holds a limited number of pictures in memory. When the playing song's is dropped, its address still counts.
        if let (Some(next), Some(shown)) = (&mut track, &state.track)
            && next.entry == shown.entry
        {
            if next.cover.is_none() {
                next.cover.clone_from(&shown.cover);
            }
            if next.artist_picture.is_none() {
                next.artist_picture.clone_from(&shown.artist_picture);
            }
        }
        if state.enabled == enabled && (state.track == track || state.counts_to(&track)) {
            return;
        }
        state.enabled = enabled;
        state.track = if enabled { track } else { None };
        state.taken = Some(Instant::now());
        state.version = state.version.wrapping_add(1);
        cv.notify_one();
    }
}

impl Drop for DiscordPresence {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.shared;
            let mut state = match lock.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            state.stop = true;
            state.enabled = false;
            state.track = None;
            state.version = state.version.wrapping_add(1);
            cv.notify_one();
        }
        if let Some(handle) = self.thread.take() {
            // Bounded wait so a frozen Discord pipe can never block quit indefinitely.
            let deadline = Instant::now() + STOP_JOIN_TIMEOUT;
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

/// When a playing track started, in Unix milliseconds, if its elapsed time is known and the card shows a time.
fn start_ms(track: &PresenceTrack, now_unix_ms: u64) -> Option<u64> {
    let elapsed_ms = track
        .elapsed_ms
        .filter(|_| track.playing && track.card.time != CardTime::Off)?;
    Some(now_unix_ms.saturating_sub(u64::from(elapsed_ms)))
}

/// Returns true when the desired track differs from what was last sent (including seeks / Repeat One restarts).
fn needs_update(
    sent_once: bool,
    last_sent: &Option<PresenceTrack>,
    last_sent_start: Option<u64>,
    next: &Option<PresenceTrack>,
    now_unix: u64,
) -> bool {
    if !sent_once
        || comparable_track(next) != comparable_track(last_sent)
        || next.as_ref().and_then(sung) != last_sent.as_ref().and_then(sung)
    {
        return true;
    }
    moved(last_sent_start, next, now_unix)
}

/// True when the song's start as Discord has it no longer fits: a seek, a Repeat one restart, or a time that appeared or
/// went.
fn moved(last_sent_start: Option<u64>, next: &Option<PresenceTrack>, now_unix: u64) -> bool {
    let start = next.as_ref().and_then(|track| start_ms(track, now_unix));
    match (last_sent_start, start) {
        (Some(prev), Some(curr)) => prev.abs_diff(curr) > SEEK_DRIFT_MS,
        (None, Some(_)) | (Some(_), None) => true,
        (None, None) => false,
    }
}

/// Everything Discord shows except the position, which moves all the time (see `start_ms`).
fn comparable_track(track: &Option<PresenceTrack>) -> Option<PresenceTrack> {
    track.clone().map(|track| PresenceTrack {
        elapsed_ms: None,
        lyrics: None,
        ..track
    })
}

fn run_worker<P: Read + Write + Send + 'static>(
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    client_id: Option<String>,
    mut opener: Box<dyn FnMut() -> Option<P> + Send>,
    reconnect_interval: Duration,
    mut pace: Pace,
) {
    let mut pipe: Option<P> = None;
    let mut last_sent: Option<PresenceTrack> = None;
    let mut last_sent_start: Option<u64> = None;
    let mut sent_once = false;
    // Numbers each request, so its reply can be told from others. Discord calls the field `nonce`; it protects nothing.
    let mut request: u64 = 1;
    let mut next_connect = Instant::now();
    // When the pipe was last known to work.
    let mut last_heard = Instant::now();

    loop {
        let now_unix = unix_now_ms();
        let (enabled, track, stop) = {
            let (lock, cv) = &*shared;
            let mut state = match lock.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if !state.stop && client_id.is_none() {
                // No client ID configured: sleep cleanly until stopped or updated, never busy-loop.
                let seen = state.version;
                state = cv
                    .wait_while(state, |s| !s.stop && s.version == seen)
                    .unwrap_or_else(|e| e.into_inner());
            } else if !state.stop && pipe.is_none() && state.enabled {
                let now = Instant::now();
                if now < next_connect {
                    let wait = next_connect.saturating_duration_since(now);
                    let seen = state.version;
                    let (guard, _) = cv
                        .wait_timeout_while(state, wait, |s| !s.stop && s.version == seen)
                        .unwrap_or_else(|e| e.into_inner());
                    state = guard;
                }
            } else if !state.stop
                && (state.enabled == pipe.is_some())
                && (!state.enabled
                    || !needs_update(
                        sent_once,
                        &last_sent,
                        last_sent_start,
                        &state.current_track(),
                        now_unix,
                    ))
            {
                let seen = state.version;
                let changed = |s: &mut SharedState| !s.stop && s.version == seen;
                state = if pipe.is_some() && last_sent.is_some() {
                    // A card is up: wake to check the connection even when nothing changes.
                    let wait = reconnect_interval.saturating_sub(last_heard.elapsed());
                    cv.wait_timeout_while(state, wait, changed)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                } else {
                    cv.wait_while(state, changed)
                        .unwrap_or_else(|e| e.into_inner())
                };
            }
            (state.enabled, state.current_track(), state.stop)
        };

        if !enabled || stop {
            if let Some(mut handle) = pipe.take() {
                // Clearing the card never waits for a slot; it still counts towards the ones that follow.
                let _ = send_activity(&mut handle, None, &mut request, unix_now_ms(), &mut || {
                    pace.note(Instant::now());
                    true
                });
            }
            last_sent = None;
            last_sent_start = None;
            sent_once = false;
            if stop {
                break;
            }
            continue;
        }

        let Some(id) = client_id.as_deref() else {
            continue;
        };

        if pipe.is_none() {
            if Instant::now() < next_connect {
                continue;
            }
            match opener() {
                Some(mut handle) => {
                    if send_handshake(&mut handle, id).is_ok() {
                        pipe = Some(handle);
                        sent_once = false;
                        last_sent_start = None;
                    } else {
                        next_connect = Instant::now() + reconnect_interval;
                        continue;
                    }
                }
                None => {
                    next_connect = Instant::now() + reconnect_interval;
                    continue;
                }
            }
        }

        let send_unix = unix_now_ms();
        if !needs_update(sent_once, &last_sent, last_sent_start, &track, send_unix) {
            if last_sent.is_some()
                && last_heard.elapsed() >= reconnect_interval
                && let Some(handle) = pipe.as_mut()
            {
                if ping(handle).is_ok() {
                    last_heard = Instant::now();
                } else {
                    // Connect again at once; the card is sent anew to the new connection.
                    pipe = None;
                    last_sent = None;
                    last_sent_start = None;
                    sent_once = false;
                }
            }
            continue;
        }

        // A new lyric line alone leaves a slot free; a pause, a seek or a new song may use every one.
        let only_words = sent_once
            && comparable_track(&track) == comparable_track(&last_sent)
            && !moved(last_sent_start, &track, send_unix);
        let keep = if only_words { KEPT_FOR_CHANGES } else { 0 };
        // No slot free: wait, then start over, so only the newest state is sent.
        if let Some(wait) = pace.wait_keeping(Instant::now(), keep) {
            let (lock, cv) = &*shared;
            let state = lock.lock().unwrap_or_else(|e| e.into_inner());
            drop(
                cv.wait_timeout_while(state, wait, |s| {
                    !s.stop
                        && s.enabled
                        && comparable_track(&s.track) == comparable_track(&track)
                        && !(only_words
                            && moved(last_sent_start, &s.current_track(), unix_now_ms()))
                })
                .unwrap_or_else(|e| e.into_inner()),
            );
            continue;
        }

        if let Some(handle) = pipe.as_mut() {
            let mut slot = || {
                let free = wait_for_slot(&shared, &mut pace, &track);
                if free {
                    pace.note(Instant::now());
                }
                free
            };
            match send_activity(handle, track.as_ref(), &mut request, send_unix, &mut slot) {
                Ok(true) => {
                    last_heard = Instant::now();
                    last_sent_start = track.as_ref().and_then(|track| start_ms(track, send_unix));
                    last_sent = track;
                    sent_once = true;
                }
                // Given up before Discord took it: the next turn looks at the newest state.
                Ok(false) => {}
                Err(_) => {
                    // Pipe closed or errored, or every form refused: drop quietly and reconnect lazily later.
                    pipe = None;
                    last_sent = None;
                    last_sent_start = None;
                    sent_once = false;
                    next_connect = Instant::now() + reconnect_interval;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use banana_core::{
        discord::LineOrder,
        ids::{EntryId, LocalId, TrackIdentity},
        player::Availability,
        queue::{Entry, Origin, RepeatMode},
        session::EntryView,
        track::{PlainText, TrackMeta},
    };
    use std::io::Cursor;

    fn sample_snapshot(
        title: &str,
        artist: &str,
        album: Option<&str>,
        playing: bool,
        position_ms: u32,
        duration_ms: Option<u32>,
    ) -> QueueSnapshot {
        QueueSnapshot::Open {
            rev: 1,
            current: Some(EntryView {
                entry: Entry {
                    id: EntryId::from_raw(1),
                    track: TrackMeta {
                        identity: TrackIdentity::Local(
                            LocalId::try_from("l.0123456789abcdef0123456789abcdef".to_owned())
                                .expect("valid id"),
                        ),
                        library_id: None,
                        title: PlainText::sanitize(title),
                        artist: PlainText::sanitize(artist),
                        album: album.map(PlainText::sanitize),
                        duration_ms,
                    },
                    origin: Origin::Pick,
                },
                availability: Availability::Confirmed,
                art_url: None,
                moved_from: None,
            }),
            playing,
            play_pending: false,
            held: false,
            position_ms,
            crossfade_ms: None,
            picks: Vec::new(),
            lane: Vec::new(),
            tail: Vec::new(),
            lane_source: None,
            upcoming_count: 0,
            next_two_confirmed: false,
            shuffle: false,
            repeat: RepeatMode::Off,
            undo: None,
            can_next: false,
            can_edit: true,
            has_history: false,
            ever_advanced: false,
        }
    }

    #[test]
    fn frame_round_trip_and_size_cap() {
        let payload = json!({"v": 1, "client_id": "123456"});
        let bytes = encode_frame(OP_HANDSHAKE, &payload).expect("encode");
        let (op, decoded) = read_frame(&mut Cursor::new(&bytes)).expect("decode");
        assert_eq!(op, OP_HANDSHAKE);
        assert_eq!(decoded, payload);

        let mut huge = Vec::new();
        huge.extend_from_slice(&OP_FRAME.to_le_bytes());
        huge.extend_from_slice(&((MAX_FRAME_BYTES as u32) + 1).to_le_bytes());
        assert!(read_frame(&mut Cursor::new(&huge)).is_err());
    }

    const COVER: &str = "https://is1-ssl.mzstatic.com/image/thumb/Music/a/cover.jpg/300x300bb.jpg";

    fn no_art(_: &str) -> Option<String> {
        None
    }

    fn song() -> PresenceTrack {
        PresenceTrack {
            lyrics: None,
            entry: EntryId::from_raw(1),
            title: "Midnight City".into(),
            artist: "M83".into(),
            album: Some("Hurry Up, We're Dreaming".into()),
            playing: true,
            elapsed_ms: Some(45_250),
            duration_ms: Some(243_000),
            cover: Some(COVER.into()),
            link: Some("https://music.apple.com/song/1487438787".into()),
            artist_picture: None,
            card: DiscordCard::default(),
        }
    }

    fn with(card: DiscordCard) -> PresenceTrack {
        PresenceTrack { card, ..song() }
    }

    fn activity(track: &PresenceTrack) -> Value {
        activity_payload(Some(track), 42, 7, 1_000_000)["args"]["activity"].clone()
    }

    #[test]
    fn a_playing_song_is_listening_with_song_artist_album_cover_and_a_time_bar() {
        let payload = activity_payload(Some(&song()), 42, 7, 1_000_000);
        assert_eq!(payload["cmd"], "SET_ACTIVITY");
        assert_eq!(payload["args"]["pid"], 42);
        assert_eq!(
            payload["args"]["activity"],
            json!({
                "type": 2,
                "status_display_type": 2,
                "details": "Midnight City",
                "state": "M83",
                "assets": {
                    "large_image": COVER,
                    "large_text": "Hurry Up, We're Dreaming",
                    "small_image": SMALL_LOGO_URL,
                    "small_text": "Banana",
                },
                "buttons": [
                    {"label": "Listen on Banana", "url": "https://github.com/banana-music/banana"},
                    {"label": "Open Song", "url": "https://music.apple.com/song/1487438787"},
                ],
                // Milliseconds: 45.25 s in, 243 s long.
                "timestamps": {"start": 954_750, "end": 1_197_750},
            })
        );
        // An unknown length still counts up, without a bar.
        let endless = activity(&PresenceTrack {
            duration_ms: None,
            ..song()
        });
        assert_eq!(endless["timestamps"], json!({"start": 954_750}));
    }

    #[test]
    fn a_paused_song_says_so_and_has_no_clock() {
        let paused = PresenceTrack {
            playing: false,
            elapsed_ms: None,
            ..song()
        };
        let shown = activity(&paused);
        assert_eq!(shown["state"], "M83 \u{00b7} Paused");
        assert!(shown.get("timestamps").is_none());
        assert_eq!(shown["assets"]["large_image"], COVER);
        let nobody = activity(&PresenceTrack {
            artist: String::new(),
            ..paused.clone()
        });
        assert_eq!(nobody["state"], "Hurry Up, We're Dreaming \u{00b7} Paused");
        let bare = activity(&PresenceTrack {
            artist: String::new(),
            album: None,
            ..paused.clone()
        });
        assert_eq!(bare["state"], "Paused");
        let long = activity(&PresenceTrack {
            artist: "a".repeat(200),
            ..paused
        });
        let state = long["state"].as_str().unwrap();
        assert!(state.ends_with("a \u{00b7} Paused"));
        assert_eq!(state.chars().count(), 128);

        assert!(activity_payload(None, 42, 9, 1_000)["args"]["activity"].is_null());
    }

    #[test]
    fn the_time_choice_sends_both_ends_the_start_or_none() {
        let times = |time, track: PresenceTrack| {
            let card = DiscordCard { time, ..track.card };
            let shown = activity(&PresenceTrack { card, ..track });
            shown.get("timestamps").cloned().unwrap_or_default()
        };
        let (start, end) = (954_750, 1_197_750);
        assert_eq!(
            times(CardTime::Bar, song()),
            json!({"start": start, "end": end})
        );
        assert_eq!(times(CardTime::Passed, song()), json!({"start": start}));
        assert_eq!(times(CardTime::Off, song()), Value::Null);
        // A song of unknown length has no bar, so it counts up.
        let endless = PresenceTrack {
            duration_ms: None,
            ..song()
        };
        assert_eq!(times(CardTime::Bar, endless), json!({"start": start}));
        let paused = PresenceTrack {
            playing: false,
            elapsed_ms: None,
            ..song()
        };
        assert_eq!(times(CardTime::Passed, paused), Value::Null);
    }

    #[test]
    fn the_lines_follow_the_order_and_the_member_list_name_follows_its_line() {
        use LineOrder::{AlbumArtistSong, ArtistSongAlbum, SongArtistAlbum};
        let shown = |order, member_name| {
            let shown = activity(&with(DiscordCard {
                order,
                member_name,
                ..DiscordCard::default()
            }));
            let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
            (
                [
                    text(&shown["details"]),
                    text(&shown["state"]),
                    text(&shown["assets"]["large_text"]),
                ],
                shown["status_display_type"].clone(),
            )
        };
        let (song_line, artist, album) = ("Midnight City", "M83", "Hurry Up, We're Dreaming");
        for (order, name, lines, kind) in [
            (
                SongArtistAlbum,
                MemberName::Song,
                [song_line, artist, album],
                2,
            ),
            (
                SongArtistAlbum,
                MemberName::Artist,
                [song_line, artist, album],
                1,
            ),
            (
                SongArtistAlbum,
                MemberName::Banana,
                [song_line, artist, album],
                0,
            ),
            (
                ArtistSongAlbum,
                MemberName::Song,
                [artist, song_line, album],
                1,
            ),
            (
                ArtistSongAlbum,
                MemberName::Artist,
                [artist, song_line, album],
                2,
            ),
            // Discord cannot name the third line, so the first stands in.
            (
                AlbumArtistSong,
                MemberName::Song,
                [album, artist, song_line],
                2,
            ),
        ] {
            let (seen, seen_kind) = shown(order, name);
            assert_eq!(seen, lines, "{order:?}");
            assert_eq!(seen_kind, kind, "{order:?} {name:?}");
        }
        // Without an album the other lines move up, and the name stays on its line.
        let single = activity(&PresenceTrack {
            album: None,
            ..with(DiscordCard {
                order: AlbumArtistSong,
                ..DiscordCard::default()
            })
        });
        assert_eq!(single["details"], "M83");
        assert_eq!(single["state"], "Midnight City");
        assert_eq!(single["status_display_type"], 1);
        assert!(single["assets"].get("large_text").is_none());
    }

    #[test]
    fn the_pictures_and_buttons_follow_the_choices() {
        const ARTIST: &str = "https://is1-ssl.mzstatic.com/image/thumb/a/artist.jpg/300x300bb.jpg";
        let pictures = |small_image, cover, artist_picture: Option<&str>| {
            let shown = activity(&PresenceTrack {
                artist_picture: artist_picture.map(str::to_owned),
                ..with(DiscordCard {
                    small_image,
                    cover,
                    ..DiscordCard::default()
                })
            });
            let picture = |key: &str| shown["assets"].get(key).cloned().unwrap_or_default();
            [
                picture("large_image"),
                picture("small_image"),
                picture("small_text"),
            ]
        };
        let (cover, logo, small) = (json!(COVER), json!(LOGO_URL), json!(SMALL_LOGO_URL));
        let banana = json!("Banana");
        assert_eq!(
            pictures(SmallImage::Artist, true, Some(ARTIST)),
            [cover.clone(), json!(ARTIST), json!("M83")]
        );
        // The logo until there is an artist picture, and if there never is one.
        assert_eq!(
            pictures(SmallImage::Artist, true, None),
            [cover.clone(), small, banana]
        );
        assert_eq!(
            pictures(SmallImage::None, true, Some(ARTIST)),
            [cover, Value::Null, Value::Null]
        );
        // Without the cover the logo is the large picture, and never the small one as well.
        assert_eq!(
            pictures(SmallImage::Logo, false, None),
            [logo.clone(), Value::Null, Value::Null]
        );
        assert_eq!(
            pictures(SmallImage::Artist, false, Some(ARTIST)),
            [logo, json!(ARTIST), json!("M83")]
        );

        let labels = |banana_button, song_button| {
            let shown = activity(&with(DiscordCard {
                banana_button,
                song_button,
                ..DiscordCard::default()
            }));
            shown.get("buttons").map(|buttons| {
                let buttons = buttons.as_array().expect("buttons").iter();
                buttons
                    .map(|button| button["label"].clone())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(labels(true, false), Some(vec![json!("Listen on Banana")]));
        assert_eq!(labels(false, true), Some(vec![json!("Open Song")]));
        assert_eq!(labels(false, false), None);
    }

    #[test]
    fn open_song_in_a_chosen_service_is_the_song_there_or_a_search() {
        use banana_core::ids::CatalogId;
        let apple = TrackIdentity::Catalog(CatalogId::new("1487438787").expect("id"));
        let local = TrackIdentity::Local(
            LocalId::try_from("l.0123456789abcdef0123456789abcdef".to_owned()).expect("id"),
        );
        let open = |choice, song: &TrackIdentity, title: &str, artist: &str| {
            open_song(choice, song, &Origin::Pick, title, artist)
        };
        let song = "https://music.apple.com/song/1487438787";
        assert_eq!(
            open(OpenSongIn::Match, &apple, "Song", "M83").as_deref(),
            Some(song)
        );
        assert_eq!(open(OpenSongIn::Match, &local, "Song", "M83"), None);
        assert_eq!(
            open(OpenSongIn::Apple, &apple, "Song", "M83").as_deref(),
            Some(song)
        );
        for (choice, page) in [
            (
                OpenSongIn::Apple,
                "https://music.apple.com/search?term=Me%20%26%20You%3F%20M83",
            ),
            (
                OpenSongIn::Soundcloud,
                "https://soundcloud.com/search?q=Me%20%26%20You%3F%20M83",
            ),
            (
                OpenSongIn::Spotify,
                "https://open.spotify.com/search/Me%20%26%20You%3F%20M83",
            ),
        ] {
            assert_eq!(
                open(choice, &local, "Me & You?", "M83").as_deref(),
                Some(page)
            );
        }
        assert_eq!(
            open(OpenSongIn::Spotify, &apple, "A/B #1", "\u{017b}").as_deref(),
            Some("https://open.spotify.com/search/A%2FB%20%231%20%C5%BB")
        );
        // Cut to Discord's limit, never inside a character.
        let long = open(OpenSongIn::Spotify, &local, &"\u{1f34c}".repeat(200), "").expect("page");
        assert!(long.len() <= MAX_BUTTON_URL_BYTES && long.len() > MAX_BUTTON_URL_BYTES - 12);
        assert!(long.ends_with("%F0%9F%8D%8C"));
    }

    #[test]
    fn the_settings_preview_is_the_card_discord_gets_playing_and_paused() {
        let card = DiscordCard {
            time: CardTime::Passed,
            ..DiscordCard::default()
        };
        let snapshot = |playing| {
            sample_snapshot(
                "Song",
                "Artist",
                Some("Album"),
                playing,
                30_000,
                Some(200_000),
            )
        };
        let now = 1_000_000;
        let preview = |playing, card| {
            preview_from_snapshot(&snapshot(playing), card, no_art, |_| None).expect("a song")
        };
        let payload = preview_payload(Some(&preview(true, card)), now);
        // Exactly what goes to Discord for the same song, playing and paused.
        let sent = |playing| {
            let track = presence_from_snapshot(&snapshot(playing), card, no_art, |_| None);
            activity_payload(track.as_ref(), 1, 2, now)["args"]["activity"].clone()
        };
        assert_eq!(payload["playing"], sent(true));
        assert_eq!(payload["paused"], sent(false));
        assert_eq!(payload["advancing"], true);
        assert_eq!(payload["logo"], LOGO_URL);
        // A paused song still has a playing preview, with its place in the song.
        let paused = preview_payload(Some(&preview(false, card)), now);
        assert_eq!(paused["playing"], sent(true));
        assert_eq!(paused["advancing"], false);
        // Hidden while paused: Discord gets nothing, and the preview says so.
        let hide = DiscordCard {
            when_paused: WhenPaused::Hide,
            ..card
        };
        assert!(presence_from_snapshot(&snapshot(false), hide, no_art, |_| None).is_none());
        let hidden = preview_payload(Some(&preview(false, hide)), now);
        assert!(hidden["paused"].is_null());
        assert!(hidden["playing"].is_object());
        assert!(preview_payload(None, now).is_null());
    }

    #[test]
    fn the_preview_gets_the_artist_picture_banana_downloaded_for_its_own_song() {
        const A: &str = "https://i1.sndcdn.com/avatars-a-t300x300.jpg";
        const B: &str = "https://i1.sndcdn.com/avatars-b-t300x300.jpg";
        const PATH: &str = "/art/0123456789abcdef0123456789abcdef.jpg";
        let card = DiscordCard {
            small_image: SmallImage::Artist,
            ..DiscordCard::default()
        };
        let preview = |artist: &'static str, card| {
            let snapshot = sample_snapshot("Song", "Artist", None, true, 1_000, Some(200_000));
            preview_from_snapshot(&snapshot, card, no_art, move |_| Some(artist.to_owned()))
                .expect("a song")
        };
        let held = |_: &str| true;
        let mut picture = ArtistPicture::default();
        let first = preview(A, card);
        assert_eq!(
            picture.wanted(first.artist_address(), held).as_deref(),
            Some(A)
        );
        assert_eq!(picture.wanted(first.artist_address(), held), None, "once");
        let mut shown = first.clone();
        picture.attach(&mut shown);
        assert!(
            preview_payload(Some(&shown), 0)["artistArt"].is_null(),
            "loading"
        );
        picture.arrived(A, Some(PATH.to_owned()));
        let mut arrived = first.clone();
        picture.attach(&mut arrived);
        assert!(arrived.differs_from(&shown, 0), "the page is told it came");
        assert_eq!(preview_payload(Some(&arrived), 0)["artistArt"], PATH);
        assert_eq!(picture.wanted(first.artist_address(), held), None);
        // Dropped from the art store: fetched again.
        assert_eq!(
            picture.wanted(first.artist_address(), |_| false).as_deref(),
            Some(A)
        );

        // The next song's artist: a late answer for the old one never lands on it.
        let second = preview(B, card);
        assert_eq!(
            picture.wanted(second.artist_address(), held).as_deref(),
            Some(B)
        );
        picture.arrived(A, Some(PATH.to_owned()));
        let mut next = second.clone();
        picture.attach(&mut next);
        assert!(preview_payload(Some(&next), 0)["artistArt"].is_null());
        // A failed download keeps the drawn figure and is not tried again.
        picture.arrived(B, None);
        assert_eq!(picture.wanted(second.artist_address(), held), None);

        // Only the Artist choice draws it, and the sample song has none.
        let logo = preview(A, DiscordCard::default());
        assert_eq!(logo.artist_address(), None);
        assert_eq!(Preview::sample(card).artist_address(), None);
        assert_eq!(picture.wanted(None, held), None);
    }

    #[test]
    fn the_logos_are_the_dark_pictures_pinned_to_one_commit() {
        for (url, name) in [
            (LOGO_URL, "icon-dark-discord-cover-512.png"),
            (SMALL_LOGO_URL, "icon-dark-discord-small-256.png"),
        ] {
            let rest = url
                .strip_prefix("https://raw.githubusercontent.com/banana-music/banana/")
                .expect("the public repository");
            let (commit, path) = rest.split_once('/').expect("a path");
            assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()));
            assert_eq!(path, format!("assets/brand/app-icons/png/dark/{name}"));
        }
    }

    #[test]
    fn before_any_song_the_preview_is_a_sample_under_the_same_rules() {
        let card = DiscordCard {
            order: LineOrder::ArtistSongAlbum,
            time: CardTime::Passed,
            ..DiscordCard::default()
        };
        let sample = Preview::sample(card);
        let payload = preview_payload(Some(&sample), 1_000_000);
        assert_eq!(payload["sample"], true);
        assert_eq!(payload["advancing"], false);
        // The activity code draws it like any song: the chosen order and time, the cover with the small logo, both buttons.
        let playing = &payload["playing"];
        assert_eq!(playing["details"], "TV Girl");
        assert_eq!(playing["state"], "Lovers Rock");
        assert_eq!(playing["timestamps"], json!({"start": 1_000_000 - 84_000}));
        assert_eq!(playing["assets"]["large_image"], SAMPLE_COVER);
        assert_eq!(playing["assets"]["small_image"], SMALL_LOGO_URL);
        assert_eq!(playing["buttons"].as_array().map(Vec::len), Some(2));
        assert!(payload["art"].is_null());
        let covered = DiscordCard {
            cover: false,
            ..card
        };
        assert_eq!(
            preview_payload(Some(&Preview::sample(covered)), 0)["playing"]["assets"]["large_image"],
            LOGO_URL
        );
        // A real song replaces it.
        let snapshot = sample_snapshot("Song", "Artist", None, true, 1_000, Some(200_000));
        let real = preview_from_snapshot(&snapshot, card, no_art, |_| None).expect("a song");
        assert!(real.differs_from(&sample, 0));
        assert_eq!(preview_payload(Some(&real), 0)["sample"], false);
    }

    #[test]
    fn an_apple_song_leaves_the_preview_when_it_leaves_the_queue() {
        use banana_core::ids::CatalogId;
        let card = DiscordCard::default();
        for apple in [true, false] {
            let mut snapshot = sample_snapshot("Song", "Artist", None, true, 1_000, Some(200_000));
            if apple
                && let QueueSnapshot::Open {
                    current: Some(view),
                    ..
                } = &mut snapshot
            {
                view.entry.track.identity =
                    TrackIdentity::Catalog(CatalogId::new("1487438787").expect("id"));
            }
            let kept = preview_from_snapshot(&snapshot, card, no_art, |_| None).expect("a song");
            assert!(kept.clone().kept_after(&snapshot, card).is_some());
            let mut empty = snapshot;
            if let QueueSnapshot::Open { current, .. } = &mut empty {
                *current = None;
            }
            assert_eq!(kept.kept_after(&empty, card).is_some(), !apple);
        }
    }

    #[test]
    fn the_preview_is_sent_again_only_for_a_change_or_a_jump() {
        let preview = |playing, position, card| {
            let snapshot =
                sample_snapshot("Song", "Artist", None, playing, position, Some(200_000));
            preview_from_snapshot(&snapshot, card, no_art, |_| None).expect("a song")
        };
        let card = DiscordCard::default();
        let shown = preview(true, 10_000, card);
        // Playing on with the clock is no change; a seek is.
        assert!(!preview(true, 15_000, card).differs_from(&shown, 5_000));
        assert!(preview(true, 60_000, card).differs_from(&shown, 5_000));
        assert!(preview(false, 15_000, card).differs_from(&shown, 5_000));
        let hide = DiscordCard {
            when_paused: WhenPaused::Hide,
            ..card
        };
        assert!(preview(true, 15_000, hide).differs_from(&shown, 5_000));
        // A paused song stays where it is.
        let paused = preview(false, 15_000, card);
        assert!(!preview(false, 15_000, card).differs_from(&paused, 60_000));
        // The last song, kept when nothing plays, stops.
        let kept = shown.stopped(hide);
        assert_eq!(preview_payload(Some(&kept), 0)["advancing"], false);
        assert!(preview_payload(Some(&kept), 0)["paused"].is_null());
    }

    #[test]
    fn a_paused_song_can_be_hidden_and_a_new_choice_is_sent_at_once() {
        let snapshot = |playing| sample_snapshot("Song", "Artist", None, playing, 1_000, None);
        let hide = DiscordCard {
            when_paused: WhenPaused::Hide,
            ..DiscordCard::default()
        };
        let shown =
            |playing, card| presence_from_snapshot(&snapshot(playing), card, no_art, |_| None);
        assert!(shown(false, DiscordCard::default()).is_some());
        assert!(shown(false, hide).is_none());
        assert!(shown(true, hide).is_some());

        let sent = Some(song());
        let start = start_ms(&song(), 1_000_000);
        let changed = Some(with(DiscordCard {
            banana_button: false,
            ..DiscordCard::default()
        }));
        assert!(!needs_update(true, &sent, start, &sent, 1_000_000));
        assert!(needs_update(true, &sent, start, &changed, 1_000_000));
    }

    #[test]
    fn a_song_without_a_public_cover_shows_the_logo_once() {
        let local = activity(&PresenceTrack {
            cover: None,
            ..song()
        });
        assert_eq!(
            local["assets"],
            json!({"large_image": LOGO_URL, "large_text": "Hurry Up, We're Dreaming"})
        );
    }

    #[test]
    fn open_song_goes_to_the_songs_public_page_or_is_left_out() {
        use banana_core::{
            ids::{AddonTrackRef, CatalogId, LibraryId},
            soundcloud::Permalink,
        };
        let page = |link: &str| Permalink::parse(link).expect("permalink");
        let soundcloud = |sound: Option<&str>| Origin::SoundCloud {
            thumbnail_url: None,
            sound_url: sound.map(page),
            queued: false,
        };
        let catalog = |id: &str| TrackIdentity::Catalog(CatalogId::new(id).expect("id"));
        let addon = |source: &str, id: &str| {
            TrackIdentity::Addon(AddonTrackRef::new(source, id).expect("track"))
        };
        let track = TrackIdentity::SoundCloud(page("https://soundcloud.com/artist/song"));
        let playlist = TrackIdentity::SoundCloud(page("https://soundcloud.com/artist/sets/mix"));
        let local = LocalId::try_from("l.0123456789abcdef0123456789abcdef".to_owned()).unwrap();
        for (identity, origin, link) in [
            (
                catalog("1487438787"),
                Origin::Pick,
                Some("https://music.apple.com/song/1487438787"),
            ),
            (
                track,
                soundcloud(None),
                Some("https://soundcloud.com/artist/song"),
            ),
            (
                playlist.clone(),
                soundcloud(Some("https://soundcloud.com/other/sound")),
                Some("https://soundcloud.com/other/sound"),
            ),
            (
                addon("spotify", "spotify:track:4uLU6hMCjMI75M1A2tKUQC"),
                Origin::Pick,
                Some("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"),
            ),
            // The playlist's page is not the song's.
            (playlist, soundcloud(None), None),
            // A song of the user's own library or files, an id that is no public song, and a service Banana has no page for.
            (
                TrackIdentity::LibraryUpload(LibraryId::new("i.AbC123").expect("id")),
                Origin::Pick,
                None,
            ),
            (TrackIdentity::Local(local), Origin::Pick, None),
            (catalog("i.AbC123"), Origin::Pick, None),
            (
                addon("spotify", "spotify:episode:4uLU6hMCjMI75M1A2tKUQC"),
                Origin::Pick,
                None,
            ),
            (addon("spotify", "spotify:track:short"), Origin::Pick, None),
            (addon("deezer", "deezer:track:1"), Origin::Pick, None),
        ] {
            assert_eq!(
                song_link(&identity, &origin).as_deref(),
                link,
                "{identity:?}"
            );
        }
        let without = activity(&PresenceTrack {
            link: None,
            ..song()
        });
        assert_eq!(
            without["buttons"],
            json!([{"label": "Listen on Banana", "url": "https://github.com/banana-music/banana"}])
        );
    }

    /// Discord refuses the whole activity for one bad field, and the song before would then stay on show.
    #[test]
    fn every_field_stays_within_discords_limits() {
        let short = activity(&PresenceTrack {
            title: "X".into(),
            artist: "\u{00f7}".into(),
            album: Some("=".into()),
            ..song()
        });
        assert_eq!(short["details"], "X\u{200b}");
        assert_eq!(short["state"], "\u{00f7}\u{200b}");
        assert_eq!(short["assets"]["large_text"], "=\u{200b}");
        let long = activity(&PresenceTrack {
            title: "\u{1f525}".repeat(200),
            ..song()
        });
        assert_eq!(long["details"], "\u{1f525}".repeat(128));
        // No title: the artist is the header and the album moves up, so no line is repeated or empty.
        let untitled = activity(&PresenceTrack {
            title: String::new(),
            ..song()
        });
        assert_eq!(untitled["details"], "M83");
        assert_eq!(untitled["state"], "Hurry Up, We're Dreaming");
        assert!(untitled["assets"].get("large_text").is_none());
        assert!(LOGO_URL.len().max(SMALL_LOGO_URL.len()) <= MAX_IMAGE_URL_BYTES);
        for label in [BANANA_BUTTON, SONG_BUTTON] {
            assert!((1..=32).contains(&label.len()));
        }
    }

    #[test]
    fn only_plain_addresses_on_the_public_cover_hosts_reach_discord() {
        for ok in [
            COVER,
            "https://i1.sndcdn.com/artworks-Bj0-u2GPCg-t500x500.jpg",
        ] {
            assert_eq!(public_cover(ok).as_deref(), Some(ok));
        }
        assert_eq!(
            public_cover("https://is1-ssl.mzstatic.com/image/thumb/a/b/300x300{c}.jpg").as_deref(),
            Some("https://is1-ssl.mzstatic.com/image/thumb/a/b/300x300bb.jpg")
        );
        let long = format!("https://is1-ssl.mzstatic.com/{}.jpg", "a".repeat(300));
        for refused in [
            "http://is1-ssl.mzstatic.com/a.jpg",
            "https://is1-ssl.mzstatic.com/a.jpg?token=secret",
            "https://is1-ssl.mzstatic.com/a.jpg#x",
            "https://is1-ssl.mzstatic.com/{w}x{h}bb.jpg",
            "https://user:pw@is1-ssl.mzstatic.com/a.jpg",
            "https://is1-ssl.mzstatic.com.evil.test/a.jpg",
            "https://store-033.blobstore.apple.com/a.jpg",
            "https://i1.sndcdn.com.evil.test/a.jpg",
            "https://i1.sndcdn.com:444/a.jpg",
            "https://user@i1.sndcdn.com/a.jpg",
            "https://cf-media.sndcdn.com/a.mp3",
            "/art/0123456789abcdef0123456789abcdef.jpg",
            r"C:\Music\cover.jpg",
            "file:///C:/Music/cover.jpg",
            "",
            long.as_str(),
        ] {
            assert_eq!(public_cover(refused), None, "{refused}");
        }
    }

    #[test]
    fn the_snapshot_gives_the_song_and_the_address_of_the_cover_it_shows() {
        let snapshot = |origin: Origin, art_url: Option<&str>| {
            let mut snapshot = sample_snapshot("Song", "Artist", None, true, 1_000, Some(60_000));
            if let QueueSnapshot::Open {
                current: Some(view),
                ..
            } = &mut snapshot
            {
                view.entry.origin = origin;
                view.art_url = art_url.map(str::to_owned);
            }
            snapshot
        };
        let address_of = |path: &str| (path == "/art/a.jpg").then(|| COVER.to_owned());
        let cover = |snapshot: &QueueSnapshot| {
            presence_from_snapshot(snapshot, DiscordCard::default(), address_of, |_| None)
                .expect("track")
                .cover
        };
        let soundcloud = |thumbnail: &str| Origin::SoundCloud {
            thumbnail_url: Some(thumbnail.into()),
            sound_url: None,
            queued: false,
        };
        assert_eq!(
            cover(&snapshot(Origin::Pick, Some("/art/a.jpg"))).as_deref(),
            Some(COVER)
        );
        assert_eq!(
            cover(&snapshot(soundcloud("/art/a.jpg"), None)).as_deref(),
            Some(COVER)
        );
        assert_eq!(cover(&snapshot(soundcloud("/art/gone.jpg"), None)), None);
        assert_eq!(cover(&snapshot(Origin::Pick, None)), None);

        let locked = QueueSnapshot::Locked { rev: 2 };
        assert!(
            presence_from_snapshot(&locked, DiscordCard::default(), no_art, |_| None).is_none()
        );
        let unnamed = sample_snapshot("", "", None, true, 0, None);
        assert!(
            presence_from_snapshot(&unnamed, DiscordCard::default(), no_art, |_| None).is_none()
        );
    }

    #[test]
    fn a_cover_dropped_from_memory_stays_while_its_song_plays() {
        let presence = DiscordPresence {
            shared: Arc::default(),
            thread: None,
        };
        let shown = || presence.shared.0.lock().unwrap().track.clone().unwrap();
        presence.update(true, Some(song()));
        presence.update(
            true,
            Some(PresenceTrack {
                cover: None,
                ..song()
            }),
        );
        assert_eq!(shown().cover.as_deref(), Some(COVER));
        // The next song never takes it over.
        presence.update(
            true,
            Some(PresenceTrack {
                entry: EntryId::from_raw(2),
                cover: None,
                ..song()
            }),
        );
        assert_eq!(shown().cover, None);
    }

    #[test]
    fn a_refused_card_falls_back_then_clears_and_is_tried_again() {
        use std::net::{TcpListener, TcpStream};
        use std::sync::mpsc;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake server");
        let addr = listener.local_addr().expect("local addr");
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            // Per connection, whether Discord accepts each activity in turn.
            for answers in [&[false, true, false, false, true][..], &[true, true][..]] {
                let (mut pipe, _) = listener.accept().expect("accept client");
                read_frame(&mut pipe).expect("read handshake");
                let ready = json!({"cmd": "DISPATCH", "evt": "READY"});
                pipe.write_all(&encode_frame(OP_FRAME, &ready).unwrap())
                    .expect("write ready");
                for accepted in answers {
                    let (_, msg) = read_frame(&mut pipe).expect("read activity");
                    let evt = if *accepted {
                        Value::Null
                    } else {
                        json!("ERROR")
                    };
                    let reply = json!({"cmd": "SET_ACTIVITY", "evt": evt, "nonce": msg["nonce"]});
                    pipe.write_all(&encode_frame(OP_FRAME, &reply).unwrap())
                        .expect("write reply");
                    let _ = tx.send(msg["args"]["activity"].clone());
                }
            }
        });
        // A short window: this test is about refusals and sends more than five frames.
        let presence = DiscordPresence::start_paced(
            Some("1234567890".into()),
            Box::new(move || TcpStream::connect(addr).ok()),
            Duration::from_millis(50),
            Duration::from_millis(50),
        );
        let next = || rx.recv_timeout(Duration::from_secs(10)).expect("activity");

        // The full card is refused, so the song goes out alone and that is what Discord shows.
        presence.update(true, Some(song()));
        assert!(next().get("assets").is_some());
        let plain = next();
        assert_eq!(plain["details"], "Midnight City");
        assert_eq!(plain["state"], "M83");
        assert!(plain.get("assets").is_none() && plain.get("buttons").is_none());

        // Both forms of the next song are refused: the earlier song is taken down.
        let second = PresenceTrack {
            entry: EntryId::from_raw(2),
            title: "Wait".into(),
            ..song()
        };
        presence.update(true, Some(second));
        assert_eq!(next()["details"], "Wait");
        assert_eq!(next()["details"], "Wait");
        assert!(next().is_null());

        // It is not taken for shown: after the wait, a new connection gets the full card again.
        let again = next();
        assert_eq!(again["details"], "Wait");
        assert!(again.get("assets").is_some());

        drop(presence);
        assert!(next().is_null());
        server.join().expect("server");
    }

    #[test]
    fn worker_handshakes_updates_clears_and_shuts_down_over_fake_pipe() {
        use std::net::{TcpListener, TcpStream};
        use std::sync::mpsc;

        // Loopback byte stream exercises the exact framing, handshake, activity, clear, and shutdown loop without unsafe.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake server");
        let addr = listener.local_addr().expect("local addr");
        let (tx, rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut pipe, _) = listener.accept().expect("accept client");
            let (op, hello) = read_frame(&mut pipe).expect("read handshake");
            assert_eq!(op, OP_HANDSHAKE);
            assert_eq!(hello["v"], 1);
            assert_eq!(hello["client_id"], "1234567890");
            let ready = encode_frame(OP_FRAME, &json!({"cmd": "DISPATCH", "evt": "READY"}))
                .expect("encode ready");
            pipe.write_all(&ready).expect("write ready");
            pipe.flush().expect("flush ready");

            // Read playing, paused, and clear frames, echoing nonce and verifying PING->PONG on the first reply.
            for idx in 0..3 {
                let (op, msg) = read_frame(&mut pipe).expect("read frame");
                assert_eq!(op, OP_FRAME);
                let nonce = msg["nonce"].clone();
                let _ = tx.send(msg);
                if idx == 0 {
                    let ping = encode_frame(OP_PING, &json!({"k": "hi"})).expect("encode ping");
                    pipe.write_all(&ping).expect("write ping");
                    pipe.flush().expect("flush ping");
                    let (pong_op, pong) = read_frame(&mut pipe).expect("read pong");
                    assert_eq!(pong_op, OP_PONG);
                    assert_eq!(pong["k"], "hi");
                }
                let ack = encode_frame(
                    OP_FRAME,
                    &json!({"cmd": "SET_ACTIVITY", "evt": null, "nonce": nonce}),
                )
                .expect("encode ack");
                pipe.write_all(&ack).expect("write ack");
                pipe.flush().expect("flush ack");
            }
        });

        let presence = DiscordPresence::start_with(
            Some("1234567890".into()),
            Box::new(move || TcpStream::connect(addr).ok()),
            Duration::from_millis(50),
        );

        presence.update(
            true,
            Some(PresenceTrack {
                lyrics: None,
                entry: EntryId::from_raw(1),
                cover: None,
                link: None,
                artist_picture: None,
                card: DiscordCard::default(),
                title: "Track One".into(),
                artist: "Artist One".into(),
                album: Some("Album One".into()),
                playing: true,
                elapsed_ms: Some(12_000),
                duration_ms: Some(180_000),
            }),
        );
        let first = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("playing msg");
        assert_eq!(first["args"]["activity"]["details"], "Track One");
        assert_eq!(first["args"]["activity"]["type"], 2);
        assert_eq!(first["args"]["activity"]["state"], "Artist One");
        assert!(first["args"]["activity"]["timestamps"]["start"].is_number());

        presence.update(
            true,
            Some(PresenceTrack {
                lyrics: None,
                entry: EntryId::from_raw(1),
                cover: None,
                link: None,
                artist_picture: None,
                card: DiscordCard::default(),
                title: "Track One".into(),
                artist: "Artist One".into(),
                album: Some("Album One".into()),
                playing: false,
                elapsed_ms: None,
                duration_ms: Some(180_000),
            }),
        );
        let second = rx.recv_timeout(Duration::from_secs(3)).expect("paused msg");
        assert_eq!(
            second["args"]["activity"]["state"],
            "Artist One \u{00b7} Paused"
        );
        assert!(second["args"]["activity"]["timestamps"].is_null());

        // Switching off clears the activity.
        presence.update(false, None);
        let third = rx.recv_timeout(Duration::from_secs(3)).expect("clear msg");
        assert!(third["args"]["activity"].is_null());

        drop(presence);
        server.join().expect("server thread");
    }

    #[test]
    fn no_client_id_stays_idle_without_spinning() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        let presence = DiscordPresence::start_with(
            None,
            Box::new(move || {
                calls_ref.fetch_add(1, Ordering::SeqCst);
                None::<std::net::TcpStream>
            }),
            Duration::from_millis(20),
        );
        presence.update(
            true,
            Some(PresenceTrack {
                lyrics: None,
                entry: EntryId::from_raw(1),
                cover: None,
                link: None,
                artist_picture: None,
                card: DiscordCard::default(),
                title: "Idle Track".into(),
                artist: "Artist".into(),
                album: None,
                playing: true,
                elapsed_ms: Some(1_000),
                duration_ms: Some(120_000),
            }),
        );
        thread::sleep(Duration::from_millis(120));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "opener must never run without client ID"
        );
        drop(presence);
    }

    #[test]
    fn a_fifth_update_fills_the_window_and_the_next_waits_for_the_oldest_to_leave() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut pace = Pace::new(UPDATE_WINDOW);
        for second in 0..5 {
            assert_eq!(pace.wait(at(second)), None);
            pace.note(at(second));
        }
        assert_eq!(pace.wait(at(5)), Some(Duration::from_secs(15)));
        assert_eq!(pace.wait(at(20)), None);
        pace.note(at(20));
        assert_eq!(pace.wait(at(20)), Some(Duration::from_secs(1)));
        // A quiet spell empties the window, so the first change after it goes at once.
        assert_eq!(pace.wait(at(120)), None);
        // Clears go over the limit; the next update waits until there is room again.
        for _ in 0..7 {
            pace.note(at(200));
        }
        assert_eq!(pace.wait(at(210)), Some(Duration::from_secs(10)));
    }

    /// A Discord that accepts everything and reports the activity of each update, null for a clear.
    fn accepting_discord() -> (std::net::SocketAddr, std::sync::mpsc::Receiver<Value>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake server");
        let addr = listener.local_addr().expect("local addr");
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let (mut pipe, _) = listener.accept().expect("accept client");
            read_frame(&mut pipe).expect("handshake");
            let ready = encode_frame(OP_FRAME, &json!({"cmd": "DISPATCH", "evt": "READY"}))
                .expect("encode ready");
            pipe.write_all(&ready).expect("write ready");
            while let Ok((op, message)) = read_frame(&mut pipe) {
                if op == OP_PING {
                    let pong = encode_frame(OP_PONG, &message).expect("encode pong");
                    if pipe.write_all(&pong).is_err() {
                        break;
                    }
                    continue;
                }
                let ack = encode_frame(
                    OP_FRAME,
                    &json!({"cmd": "SET_ACTIVITY", "evt": null, "nonce": message["nonce"]}),
                )
                .expect("encode ack");
                let activity = message["args"]["activity"].clone();
                if pipe.write_all(&ack).is_err() || tx.send(activity).is_err() {
                    break;
                }
            }
        });
        (addr, rx)
    }

    fn paced(window: Duration) -> (DiscordPresence, std::sync::mpsc::Receiver<Value>) {
        let (addr, rx) = accepting_discord();
        let presence = DiscordPresence::start_paced(
            Some("1234567890".into()),
            Box::new(move || std::net::TcpStream::connect(addr).ok()),
            Duration::from_millis(50),
            window,
        );
        (presence, rx)
    }

    fn numbered(number: u32) -> PresenceTrack {
        PresenceTrack {
            title: format!("Song {number}"),
            ..song()
        }
    }

    #[test]
    fn the_card_stays_as_it_is_while_the_next_song_starts() {
        let (presence, updates) = paced(Duration::from_secs(2));
        let wait = Duration::from_secs(10);
        presence.update(true, Some(numbered(1)));
        assert_eq!(
            updates.recv_timeout(wait).expect("first")["details"],
            "Song 1"
        );
        let mut snapshot = sample_snapshot("Song 2", "Artist", None, false, 0, None);
        if let QueueSnapshot::Open { play_pending, .. } = &mut snapshot {
            *play_pending = true;
        }
        let paused = PresenceTrack {
            playing: false,
            elapsed_ms: None,
            ..numbered(2)
        };
        presence.show(true, Some(&snapshot), Some(paused));
        assert!(updates.recv_timeout(Duration::from_millis(300)).is_err());
        presence.show(true, None, Some(numbered(2)));
        assert_eq!(
            updates.recv_timeout(wait).expect("next")["details"],
            "Song 2"
        );
    }

    #[test]
    fn the_card_shows_no_time_while_the_songs_player_starts_again() {
        let (presence, updates) = paced(Duration::from_secs(2));
        let next = || {
            updates
                .recv_timeout(Duration::from_secs(10))
                .expect("a card")
        };
        let starting = |position_ms| {
            let mut snapshot = sample_snapshot("Song 1", "Artist", None, false, position_ms, None);
            if let QueueSnapshot::Open { play_pending, .. } = &mut snapshot {
                *play_pending = true;
            }
            let track = presence_from_snapshot(&snapshot, DiscordCard::default(), no_art, |_| None);
            (snapshot, track.expect("a song"))
        };
        let (_, song) = starting(42_000);
        let plays = PresenceTrack {
            playing: true,
            elapsed_ms: Some(42_000),
            ..song
        };
        presence.update(true, Some(plays.clone()));
        assert!(next()["timestamps"]["start"].is_u64());
        // From its beginning, as with Repeat one, the card stays as it is.
        let (snapshot, track) = starting(0);
        presence.show(true, Some(&snapshot), Some(track));
        assert!(updates.recv_timeout(Duration::from_millis(300)).is_err());
        for _ in 0..2 {
            let (snapshot, track) = starting(42_000);
            presence.show(true, Some(&snapshot), Some(track));
        }
        let card = next();
        assert_eq!(card["details"], "Song 1");
        assert_eq!(card.get("timestamps"), None);
        assert!(!card.to_string().contains("Paused"));
        presence.show(true, None, Some(plays));
        assert!(next()["timestamps"]["start"].is_u64());
    }

    #[test]
    fn a_card_comes_back_after_discord_restarts_with_nothing_new_to_send() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind fake server");
        let addr = listener.local_addr().expect("local addr");
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            // The first Discord goes away after one card; the second is the restarted one.
            for _ in 0..2 {
                let (mut pipe, _) = listener.accept().expect("accept client");
                read_frame(&mut pipe).expect("handshake");
                let ready = encode_frame(OP_FRAME, &json!({"cmd": "DISPATCH", "evt": "READY"}))
                    .expect("encode ready");
                pipe.write_all(&ready).expect("write ready");
                let (_, message) = read_frame(&mut pipe).expect("card");
                let ack = encode_frame(OP_FRAME, &json!({"nonce": message["nonce"]}))
                    .expect("encode ack");
                pipe.write_all(&ack).expect("ack");
                let _ = tx.send(message["args"]["activity"]["details"].clone());
            }
        });
        let presence = DiscordPresence::start_with(
            Some("1234567890".into()),
            Box::new(move || std::net::TcpStream::connect(addr).ok()),
            Duration::from_millis(100),
        );
        presence.update(
            true,
            Some(PresenceTrack {
                playing: false,
                elapsed_ms: None,
                ..numbered(1)
            }),
        );
        let wait = Duration::from_secs(10);
        assert_eq!(rx.recv_timeout(wait).expect("first"), "Song 1");
        assert_eq!(rx.recv_timeout(wait).expect("again"), "Song 1");
    }

    #[test]
    fn a_song_that_plays_on_wakes_the_worker_only_when_something_changed() {
        let (presence, _updates) = paced(Duration::from_secs(2));
        let version = || presence.shared.0.lock().unwrap().version;
        let at = |elapsed_ms| PresenceTrack {
            playing: true,
            elapsed_ms: Some(elapsed_ms),
            ..song()
        };
        presence.update(true, Some(at(10_000)));
        // The song goes on from a minute ago, so the test needs no real time.
        let later = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        let first = version();
        presence.shared.0.lock().unwrap().taken = Some(later);
        presence.update(true, Some(at(70_000)));
        assert_eq!(version(), first, "where the count has it");
        presence.update(true, Some(at(71_000)));
        assert_eq!(version(), first + 1, "a second off");
        let paused = PresenceTrack {
            playing: false,
            ..at(71_000)
        };
        presence.update(true, Some(paused));
        assert_eq!(version(), first + 2, "paused");
        presence.update(
            true,
            Some(PresenceTrack {
                title: "Another".into(),
                ..at(71_000)
            }),
        );
        assert_eq!(version(), first + 3, "another song");
        // With live lyrics every step counts: the next line may be due.
        presence.update(true, Some(singing(1_000)));
        let sings = version();
        presence.shared.0.lock().unwrap().taken = Some(later);
        presence.update(true, Some(singing(61_000)));
        assert_eq!(version(), sings + 1);
        drop(presence);
    }

    #[test]
    fn skipping_fast_sends_five_updates_and_then_only_the_newest() {
        let (presence, updates) = paced(Duration::from_secs(2));
        let next = || {
            updates
                .recv_timeout(Duration::from_secs(10))
                .expect("update")
        };
        for number in 1..=5 {
            presence.update(true, Some(numbered(number)));
            assert_eq!(next()["details"], format!("Song {number}"));
        }
        for number in 6..=9 {
            presence.update(true, Some(numbered(number)));
        }
        assert!(updates.recv_timeout(Duration::from_millis(300)).is_err());
        assert_eq!(next()["details"], "Song 9");
        assert!(updates.recv_timeout(Duration::from_millis(300)).is_err());
        drop(presence);
    }

    #[test]
    fn a_held_back_update_still_says_when_the_song_started() {
        let (presence, updates) = paced(Duration::from_secs(2));
        let next = || {
            updates
                .recv_timeout(Duration::from_secs(10))
                .expect("update")
        };
        for number in 1..=5 {
            presence.update(true, Some(numbered(number)));
            next();
        }
        let started = unix_now_ms() - 10_000;
        presence.update(
            true,
            Some(PresenceTrack {
                playing: true,
                elapsed_ms: Some(10_000),
                ..numbered(6)
            }),
        );
        let held = next();
        let start = held["timestamps"]["start"].as_u64().expect("a start time");
        assert!(start.abs_diff(started) < 500, "{start} vs {started}");
        drop(presence);
    }

    #[test]
    fn a_refused_cards_second_try_is_dropped_when_the_song_changes_while_it_waits() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let (tx, updates) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let (mut pipe, _) = listener.accept().expect("accept");
            read_frame(&mut pipe).expect("handshake");
            let ready = encode_frame(OP_FRAME, &json!({"cmd": "DISPATCH", "evt": "READY"}))
                .expect("encode ready");
            pipe.write_all(&ready).expect("write ready");
            while let Ok((_, message)) = read_frame(&mut pipe) {
                let activity = message["args"]["activity"].clone();
                let evt = (activity["details"] == "Song 5").then_some("ERROR");
                let ack = encode_frame(
                    OP_FRAME,
                    &json!({"cmd": "SET_ACTIVITY", "evt": evt, "nonce": message["nonce"]}),
                )
                .expect("encode ack");
                if pipe.write_all(&ack).is_err() || tx.send(activity).is_err() {
                    break;
                }
            }
        });
        let presence = DiscordPresence::start_paced(
            Some("1234567890".into()),
            Box::new(move || std::net::TcpStream::connect(addr).ok()),
            Duration::from_millis(50),
            Duration::from_secs(2),
        );
        let next = || {
            updates
                .recv_timeout(Duration::from_secs(10))
                .expect("update")
        };
        // The fifth card takes the last slot and is refused, so its second try has to wait.
        for number in 1..=5 {
            presence.update(true, Some(numbered(number)));
            assert_eq!(next()["details"], format!("Song {number}"));
        }
        presence.update(true, Some(numbered(6)));
        assert_eq!(next()["details"], "Song 6");
        drop(presence);
    }

    #[test]
    fn a_refused_cards_second_try_still_goes_while_the_song_plays_on() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let (tx, updates) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let (mut pipe, _) = listener.accept().expect("accept");
            read_frame(&mut pipe).expect("handshake");
            let ready = encode_frame(OP_FRAME, &json!({"cmd": "DISPATCH", "evt": "READY"}))
                .expect("encode ready");
            pipe.write_all(&ready).expect("write ready");
            while let Ok((_, message)) = read_frame(&mut pipe) {
                let activity = message["args"]["activity"].clone();
                let evt = (activity["details"] == "Song 5").then_some("ERROR");
                let ack = encode_frame(
                    OP_FRAME,
                    &json!({"cmd": "SET_ACTIVITY", "evt": evt, "nonce": message["nonce"]}),
                )
                .expect("encode ack");
                if pipe.write_all(&ack).is_err() || tx.send(activity).is_err() {
                    break;
                }
            }
        });
        let presence = DiscordPresence::start_paced(
            Some("1234567890".into()),
            Box::new(move || std::net::TcpStream::connect(addr).ok()),
            Duration::from_millis(50),
            Duration::from_secs(2),
        );
        let next = || {
            updates
                .recv_timeout(Duration::from_secs(10))
                .expect("update")
        };
        for number in 1..=4 {
            presence.update(true, Some(numbered(number)));
            next();
        }
        let playing = |elapsed_ms| PresenceTrack {
            playing: true,
            elapsed_ms: Some(elapsed_ms),
            ..numbered(5)
        };
        let began = Instant::now();
        presence.update(true, Some(playing(0)));
        assert!(next()["assets"].is_object());
        // The core reports the position four times a second while the plain card waits for a slot.
        let plain = loop {
            let elapsed = u32::try_from(began.elapsed().as_millis()).expect("short");
            presence.update(true, Some(playing(elapsed)));
            if let Ok(card) = updates.recv_timeout(Duration::from_millis(100)) {
                break card;
            }
            assert!(began.elapsed() < Duration::from_secs(10), "never sent");
        };
        assert_eq!(plain["details"], "Song 5");
        assert!(plain["assets"].is_null(), "{plain}");
        drop(presence);
    }

    /// Made up lines: two close together, a short empty one, a long break and a last one.
    fn singing(elapsed_ms: u32) -> PresenceTrack {
        let line = |at_ms, text: &str| LyricLine {
            at_ms,
            text: text.into(),
            words: Vec::new(),
        };
        PresenceTrack {
            playing: true,
            elapsed_ms: Some(elapsed_ms),
            lyrics: Some(Arc::new(vec![
                line(5_000, "Paper boats at noon"),
                line(8_000, "the rain came after three"),
                line(11_000, ""),
                line(13_000, "one boat for the river"),
                line(16_000, ""),
                line(40_000, "one boat for the sea"),
            ])),
            card: DiscordCard {
                live_lyrics: true,
                ..DiscordCard::default()
            },
            ..song()
        }
    }

    #[test]
    fn live_lyrics_show_the_line_being_sung_and_the_next_with_song_and_artist_under_them() {
        let card = activity(&singing(9_000));
        assert_eq!(card["details"], "the rain came after three");
        assert_eq!(card["state"], "one boat for the river");
        let song = song();
        assert_eq!(
            card["assets"]["large_text"],
            format!("{} \u{00b7} {}", song.title, song.artist)
        );
        // The member list says Banana, never a line.
        assert_eq!(card["status_display_type"], 0);
        // A short empty line keeps the words just sung.
        assert_eq!(
            activity(&singing(12_000))["details"],
            "the rain came after three"
        );
    }

    #[test]
    fn the_normal_card_shows_where_there_is_no_line_being_sung() {
        let normal = song().title;
        // Before the first line, in a long break, and long after the last.
        for at in [1_000, 17_000, 30_000, 49_000] {
            assert_eq!(activity(&singing(at))["details"], normal, "at {at}");
        }
        assert_eq!(
            activity(&singing(47_000))["details"],
            "one boat for the sea"
        );
        let paused = PresenceTrack {
            playing: false,
            elapsed_ms: None,
            ..singing(9_000)
        };
        assert_eq!(activity(&paused)["details"], normal);
        let off = PresenceTrack {
            card: DiscordCard::default(),
            ..singing(9_000)
        };
        assert_eq!(activity(&off)["details"], normal);
    }

    #[test]
    fn a_new_line_is_an_update_and_leaves_one_slot_for_changes() {
        let now = 1_000_000;
        let shown = Some(singing(6_000));
        let start = shown.as_ref().and_then(|track| start_ms(track, now));
        let later = |ms: u32| Some(singing(6_000 + ms));
        assert!(!needs_update(
            true,
            &shown,
            start,
            &later(1_000),
            now + 1_000
        ));
        assert!(needs_update(
            true,
            &shown,
            start,
            &later(3_000),
            now + 3_000
        ));

        let mut pace = Pace::new(UPDATE_WINDOW);
        let at = Instant::now();
        for _ in 0..UPDATE_LIMIT - KEPT_FOR_CHANGES {
            pace.note(at);
        }
        assert!(pace.wait_keeping(at, KEPT_FOR_CHANGES).is_some());
        assert!(pace.wait(at).is_none());
    }

    #[test]
    fn turning_off_or_quitting_clears_the_card_without_waiting_for_a_slot() {
        let (presence, updates) = paced(Duration::from_secs(60));
        let next = || {
            updates
                .recv_timeout(Duration::from_secs(3))
                .expect("update")
        };
        for number in 1..=5 {
            presence.update(true, Some(numbered(number)));
            next();
        }
        presence.update(true, Some(numbered(6)));
        presence.update(false, None);
        assert!(next().is_null());

        let (presence, updates) = paced(Duration::from_secs(60));
        let next = || {
            updates
                .recv_timeout(Duration::from_secs(3))
                .expect("update")
        };
        for number in 1..=5 {
            presence.update(true, Some(numbered(number)));
            next();
        }
        presence.update(true, Some(numbered(6)));
        let quitting = Instant::now();
        drop(presence);
        assert!(quitting.elapsed() < STOP_JOIN_TIMEOUT + Duration::from_millis(200));
        assert!(next().is_null());
    }

    #[test]
    fn drop_returns_within_bound_when_pipe_hangs() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind hanging server");
        let addr = listener.local_addr().expect("local addr");
        let (accepted_tx, accepted_rx) = std::sync::mpsc::channel();
        let _server = thread::spawn(move || {
            let (conn, _) = listener.accept().expect("accept");
            let _ = accepted_tx.send(());
            // Hold the connection open and never reply to handshake or clear frames.
            thread::sleep(Duration::from_secs(5));
            drop(conn);
        });
        let presence = DiscordPresence::start_with(
            Some("1234567890".into()),
            Box::new(move || TcpStream::connect(addr).ok()),
            Duration::from_secs(15),
        );
        presence.update(
            true,
            Some(PresenceTrack {
                lyrics: None,
                entry: EntryId::from_raw(1),
                cover: None,
                link: None,
                artist_picture: None,
                card: DiscordCard::default(),
                title: "Hung Track".into(),
                artist: "Artist".into(),
                album: None,
                playing: true,
                elapsed_ms: Some(0),
                duration_ms: Some(60_000),
            }),
        );
        accepted_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("client connected");
        let started = Instant::now();
        drop(presence);
        assert!(
            started.elapsed() < Duration::from_millis(1_500),
            "Drop must detach after its bounded wait instead of hanging on a frozen pipe"
        );
    }

    #[test]
    fn seek_or_restart_triggers_update_while_normal_tick_does_not() {
        let track_a = Some(PresenceTrack {
            lyrics: None,
            entry: EntryId::from_raw(1),
            cover: None,
            link: None,
            artist_picture: None,
            card: DiscordCard::default(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: None,
            playing: true,
            elapsed_ms: Some(10_000),
            duration_ms: Some(200_000),
        });
        let sent_start = start_ms(track_a.as_ref().unwrap(), 1_000_000);
        // Normal playback 1 second later: the start has not moved.
        let tick = PresenceTrack {
            elapsed_ms: Some(11_000),
            ..track_a.clone().unwrap()
        };
        assert!(!needs_update(
            true,
            &track_a,
            sent_start,
            &Some(tick.clone()),
            1_001_000
        ));
        // Seek backward / Repeat One restart: the start jumps.
        let seek = Some(PresenceTrack {
            elapsed_ms: Some(0),
            ..track_a.clone().unwrap()
        });
        assert!(needs_update(true, &track_a, sent_start, &seek, 1_001_000));
        // A cover or a length that arrives later is sent too.
        for later in [
            PresenceTrack {
                cover: Some(COVER.into()),
                ..tick.clone()
            },
            PresenceTrack {
                duration_ms: Some(210_000),
                ..tick
            },
        ] {
            assert!(needs_update(
                true,
                &track_a,
                sent_start,
                &Some(later),
                1_001_000
            ));
        }
    }
}
