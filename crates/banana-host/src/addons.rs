//! The router's side of add-ons. The router does no I/O and starts nothing: it only checks that the desktop has an
//! add-on supervisor, then queues the page's requests for it. The desktop takes them with
//! [`crate::Router::take_addon_requests`] and answers with `addons` and `providerSearchResults` itself.
//!
//! A track that an add-on plays takes the same kind of route as a SoundCloud item: its player commands go to the
//! supervisor ([`crate::Router::take_addon_commands`]), which reports back with [`crate::Router::report_addon`]. The
//! page may only queue such a track from the router's own copy of an add-on search result.
//!
//! The same holds for a SoundCloud song that an add-on listed: the copy has the credit the song plays with, so it needs no
//! lookup before it is queued. Its cover arrives after the answer, and the router puts it on the queue entries itself.

use std::collections::{HashMap, VecDeque};

use banana_core::{
    ids::{EntryId, TrackIdentity},
    player::{PlayerCommand, PlayerReport, PlayerWindow, WindowSlot},
    queue::Origin,
    session::{EntryView, Input, QueueSnapshot},
    soundcloud::Permalink,
    track::TrackMeta,
};
use banana_ipc::{HomeShelf, LibraryList, Outbound, ProviderCover};

use crate::{Router, apple::is_art_path};

/// The most add-on tracks kept for queueing. A long SoundCloud catalog alone can bring 2000.
pub(crate) const MAX_ALLOWED_TRACKS: usize = 5000;
/// The most answers whose covers may still arrive.
const MAX_COVER_ANSWERS: usize = 100;

/// One page request for the add-on supervisor, in the order the page sent them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddonRequest {
    /// Search `source` for `query`. The answer is a `providerSearchResults` with `query_id`.
    Search {
        query_id: u32,
        source: String,
        query: String,
    },
    /// Find the artists, albums and playlists of `query`. The answer is a `providerSearchCatalog` with `query_id`.
    SearchCatalog {
        query_id: u32,
        source: String,
        query: String,
    },
    /// Look up one song of `source` by its reference, for a song kept from an earlier run that the listener pressed. The
    /// answer is a `providerLookup` with `query_id`; the song it gives may play.
    Lookup {
        query_id: u32,
        source: String,
        target: String,
    },
    /// Load an artist page from an add-on with `browse`. Answered by `providerArtist` with `query_id`. `shelf`: Home asked for
    /// it by itself, so it waits out a slow-down of the service.
    Artist {
        query_id: u32,
        source: String,
        target: String,
        shelf: bool,
    },
    /// Load an album or playlist page from an add-on with `browse`. Answered by `providerCollection` with `query_id`. With
    /// `cover_only` its tracks are left out and only its own picture is downloaded.
    Collection {
        query_id: u32,
        source: String,
        target: String,
        cover_only: bool,
    },
    /// Load one page of all an artist's tracks from an add-on with `browseTracks`. Answered by `providerArtistTracks`.
    ArtistTracks {
        query_id: u32,
        source: String,
        target: String,
        cursor: Option<String>,
    },
    /// Load one page of a list of the signed-in account from an add-on with `library`. Answered by `providerLibrary`.
    Library {
        query_id: u32,
        source: String,
        list: LibraryList,
        cursor: Option<String>,
    },
    /// Load one shelf of Home from an add-on with `home`. Answered by `providerHome`.
    Home {
        query_id: u32,
        source: String,
        shelf: HomeShelf,
    },
    /// Ask an add-on with `related` for songs similar to one track. Answered by `providerRelated`.
    Related {
        query_id: u32,
        source: String,
        target: String,
    },
    /// Turn an add-on on or off.
    SetEnabled { id: String, enabled: bool },
    /// Install an official add-on, or update it to its newest release.
    Install { id: String },
    /// Remove an installed add-on and its data.
    Uninstall { id: String },
    /// Sign in to, or out of, a running add-on's account. Signing out also cancels a waiting sign-in.
    Account { id: String, sign_in: bool },
    /// Open the sign-in link a running add-on gave. `auto`: without a click on Open link, which is only for the signed
    /// Last.fm add-on and Last.fm's own sign-in page.
    OpenSignIn { id: String, auto: bool },
    /// Debug builds only: look for newer releases of the installed official add-ons now.
    CheckUpdates,
    /// Settings opened: look for added or removed add-ons and send the list.
    Refresh,
}

#[derive(Debug, Default)]
pub(crate) struct Addons {
    /// The desktop runs a supervisor. Without one both add-on ops are refused, and Settings asks for nothing.
    pub(crate) enabled: bool,
    pub(crate) requests: Vec<AddonRequest>,
    /// Soloist's setup steps and switch, which go to the desktop's Spotify route and not to the supervisor.
    pub(crate) soloist: Vec<banana_ipc::SoloistOp>,
    /// The entry an add-on plays now.
    pub(crate) active: Option<EntryId>,
    commands: Vec<PlayerCommand>,
    tracks: HashMap<TrackIdentity, Listed>,
    /// Counts the tracks an answer named, so the one named longest ago is dropped first.
    named: u64,
    answers: VecDeque<Answer>,
    /// A cover arrived for a SoundCloud song, so the queue may look different.
    covers_due: bool,
}

#[derive(Debug)]
struct Listed {
    track: TrackMeta,
    named: u64,
    /// The local path of the cover, once it is here.
    art: Option<String>,
    /// The local path of the bigger cover a SoundCloud song got when it played (see [`Router::take_soundcloud_cover`]).
    larger: Option<String>,
}

/// Which SoundCloud song each cover of an answer belongs to, by the place `providerSearchArt` or `providerBrowseArt` gives.
#[derive(Debug)]
struct Answer {
    query_id: u32,
    browse: bool,
    songs: Vec<Option<TrackIdentity>>,
}

impl Addons {
    /// Puts the volume first among the commands, for the supervisor's first play.
    pub(crate) fn start_at_volume(&mut self, percent: u8, muted: bool) {
        self.commands
            .push(PlayerCommand::SetVolume { percent, muted });
    }

    /// The router's copy of an add-on track, or `None` for one no add-on search gave.
    pub(crate) fn allowed_track(&self, identity: &TrackIdentity) -> Option<&TrackMeta> {
        self.tracks.get(identity).map(|listed| &listed.track)
    }

    fn allow(&mut self, track: &TrackMeta) {
        match &track.identity {
            TrackIdentity::Addon(_) => {}
            TrackIdentity::SoundCloud(link) if !link.is_playlist() => {}
            _ => return,
        }
        self.named += 1;
        let (art, larger) = self
            .tracks
            .remove(&track.identity)
            .map(|old| (old.art, old.larger))
            .unwrap_or_default();
        if self.tracks.len() >= MAX_ALLOWED_TRACKS
            && let Some(oldest) = self
                .tracks
                .iter()
                .min_by_key(|(_, listed)| listed.named)
                .map(|(identity, _)| identity.clone())
        {
            self.tracks.remove(&oldest);
        }
        self.tracks.insert(
            track.identity.clone(),
            Listed {
                track: track.clone(),
                named: self.named,
                art,
                larger,
            },
        );
    }

    /// The SoundCloud song behind a link, when an answer named it since Banana started: a list of saved songs that plays
    /// again asks its add-on for none of them twice. It counts as named now, so it is not the next one dropped.
    pub(crate) fn named_song(&mut self, source: &str, link: &str) -> Option<TrackMeta> {
        if source != "soundcloud" {
            return None;
        }
        // Only the link as the page wrote it: the page takes no other for an answer.
        let permalink = Permalink::parse(link)
            .ok()
            .filter(|parsed| parsed.as_str() == link)?;
        let track = self
            .allowed_track(&TrackIdentity::SoundCloud(permalink))?
            .clone();
        self.allow(&track);
        Some(track)
    }

    /// Remembers which songs the covers of an answer will be for.
    fn expect_covers(&mut self, query_id: u32, browse: bool, tracks: &[TrackMeta]) {
        // Place 0 of a page is its own picture.
        let songs: Vec<_> = std::iter::repeat_n(None, usize::from(browse))
            .chain(tracks.iter().map(|track| {
                matches!(track.identity, TrackIdentity::SoundCloud(_))
                    .then(|| track.identity.clone())
            }))
            .collect();
        if songs.iter().all(Option::is_none) {
            return;
        }
        if self.answers.len() >= MAX_COVER_ANSWERS {
            self.answers.pop_front();
        }
        self.answers.push_back(Answer {
            query_id,
            browse,
            songs,
        });
    }

    fn take_covers(&mut self, query_id: u32, browse: bool, covers: &[ProviderCover]) {
        let Some(answer) = self
            .answers
            .iter()
            .rev()
            .find(|answer| answer.query_id == query_id && answer.browse == browse)
        else {
            return;
        };
        for cover in covers {
            let song = answer.songs.get(cover.index as usize);
            if cover.of.is_none()
                && is_art_path(&cover.art_url)
                && let Some(listed) = song
                    .and_then(Option::as_ref)
                    .and_then(|song| self.tracks.get_mut(song))
                && listed.art.as_ref() != Some(&cover.art_url)
            {
                listed.art = Some(cover.art_url.clone());
                self.covers_due = true;
            }
        }
    }

    /// Puts the covers of SoundCloud songs that an add-on listed on their queue entries. A link that was looked up has its
    /// own. A song queued by its link gets the bigger cover once that is here, the size a lookup gives.
    pub(crate) fn soundcloud_art(&self, snapshot: &mut QueueSnapshot) {
        let QueueSnapshot::Open {
            current,
            picks,
            lane,
            tail,
            ..
        } = snapshot
        else {
            return;
        };
        for view in current.iter_mut().chain(picks).chain(lane).chain(tail) {
            if let EntryView {
                entry,
                art_url: art_url @ None,
                ..
            } = view
                && matches!(entry.track.identity, TrackIdentity::SoundCloud(_))
                && let Some(listed) = self.tracks.get(&entry.track.identity)
            {
                *art_url = match (&entry.origin, &listed.larger) {
                    (
                        Origin::SoundCloud {
                            thumbnail_url: Some(_),
                            ..
                        },
                        _,
                    ) => None,
                    (Origin::SoundCloud { .. }, Some(path)) => Some(path.clone()),
                    _ => listed.art.clone(),
                };
            }
        }
    }

    /// True for a listed song whose bigger cover is not here, or not `held` any more.
    pub(crate) fn wants_larger(
        &mut self,
        song: &TrackIdentity,
        held: impl Fn(&str) -> bool,
    ) -> bool {
        self.tracks.get_mut(song).is_some_and(|listed| {
            listed.larger = listed.larger.take().filter(|path| held(path));
            listed.larger.is_none()
        })
    }

    pub(crate) fn larger_cover(&mut self, song: &TrackIdentity, path: String) {
        if is_art_path(&path)
            && let Some(listed) = self.tracks.get_mut(song)
        {
            listed.larger = Some(path);
            self.covers_due = true;
        }
    }

    /// The same split as the SoundCloud route: an add-on item goes to the supervisor, and the engine sees only the
    /// contiguous prefix before one, so it can neither buffer past it nor report a start for it.
    pub(crate) fn route(
        &mut self,
        command: &PlayerCommand,
        unavailable: bool,
    ) -> Option<PlayerCommand> {
        match command {
            PlayerCommand::LoadWindow(window) => {
                let current = window.current.as_ref().filter(|slot| is_addon(slot));
                let previous = std::mem::replace(&mut self.active, current.map(|slot| slot.entry));
                if let Some(slot) = current {
                    if unavailable {
                        self.commands.push(PlayerCommand::ResetSession);
                    } else {
                        self.commands.push(PlayerCommand::LoadWindow(PlayerWindow {
                            current: Some(slot.clone()),
                            next: [None, None],
                            ..window.clone()
                        }));
                    }
                    return previous.is_none().then_some({
                        PlayerCommand::LoadWindow(PlayerWindow {
                            current: None,
                            next: [None, None],
                            playing: false,
                            position_ms: 0,
                            rev: window.rev,
                        })
                    });
                }
                if previous.is_some() {
                    self.commands.push(PlayerCommand::ResetSession);
                }
                let mut window = window.clone();
                if let Some(index) = window
                    .next
                    .iter()
                    .position(|slot| slot.as_ref().is_some_and(is_addon))
                {
                    window.next[index..].fill(None);
                }
                Some(PlayerCommand::LoadWindow(window))
            }
            PlayerCommand::ResetSession => {
                if self.active.take().is_some() {
                    self.commands.push(PlayerCommand::ResetSession);
                }
                Some(PlayerCommand::ResetSession)
            }
            // The supervisor keeps the volume for the next play.
            PlayerCommand::SetVolume { .. } => {
                self.commands.push(command.clone());
                Some(command.clone())
            }
            _ if self.active.is_some() => {
                if !unavailable {
                    self.commands.push(command.clone());
                }
                None
            }
            _ => Some(command.clone()),
        }
    }
}

fn is_addon(slot: &WindowSlot) -> bool {
    matches!(slot.track.identity, TrackIdentity::Addon(_))
}

impl Router {
    /// Remembers one add-on track that the listener's own add-on gave for Listen together, so it may play like a search
    /// result. Tracks of no add-on are not taken.
    pub fn allow_addon_track(&mut self, track: &TrackMeta) {
        self.addons.allow(track);
    }

    /// Remembers the add-on tracks of search and browse results on their way to the page.
    pub fn allow_addon_tracks(&mut self, messages: &[Outbound]) {
        for message in messages {
            let (query_id, browse, tracks) = match message {
                Outbound::ProviderSearchResults {
                    query_id, tracks, ..
                } => (*query_id, false, tracks),
                Outbound::ProviderArtist {
                    query_id, tracks, ..
                }
                | Outbound::ProviderCollection {
                    query_id, tracks, ..
                }
                | Outbound::ProviderArtistTracks {
                    query_id, tracks, ..
                }
                | Outbound::ProviderLibrary {
                    query_id, tracks, ..
                }
                | Outbound::ProviderHome {
                    query_id, tracks, ..
                }
                | Outbound::ProviderRelated {
                    query_id, tracks, ..
                } => (*query_id, true, tracks),
                Outbound::ProviderLookup {
                    track: Some(track), ..
                } => {
                    // The add-on's own answer, as for a search result: the song may play from now on.
                    self.addons.allow(track);
                    continue;
                }
                Outbound::ProviderSearchArt {
                    query_id, covers, ..
                } => {
                    self.addons.take_covers(*query_id, false, covers);
                    continue;
                }
                Outbound::ProviderBrowseArt {
                    query_id, covers, ..
                } => {
                    self.addons.take_covers(*query_id, true, covers);
                    continue;
                }
                _ => continue,
            };
            for track in tracks {
                self.addons.allow(track);
            }
            self.addons.expect_covers(query_id, browse, tracks);
        }
    }

    /// The queue again when covers of its SoundCloud songs arrived since the last call. Asked once per tick, so covers
    /// that come one by one do not each send the whole queue.
    pub(crate) fn soundcloud_covers(&mut self) -> Option<Outbound> {
        if !std::mem::take(&mut self.addons.covers_due) {
            return None;
        }
        let (current, upcoming) = self.session.queue_entries();
        current
            .into_iter()
            .chain(upcoming)
            .any(|entry| matches!(entry.track.identity, TrackIdentity::SoundCloud(_)))
            .then(|| self.snapshot_message(self.session.snapshot()))
    }

    pub fn take_addon_commands(&mut self) -> Vec<PlayerCommand> {
        std::mem::take(&mut self.addons.commands)
    }

    /// What the add-on playing the current entry did. A report for any other entry is stale.
    pub fn report_addon(&mut self, report: PlayerReport) -> Vec<Outbound> {
        let entry = match report {
            PlayerReport::Accepted { entry, .. }
            | PlayerReport::Started { entry }
            | PlayerReport::Loading { entry }
            | PlayerReport::Paused { entry, .. }
            | PlayerReport::PausedElsewhere { entry, .. }
            | PlayerReport::Duration { entry, .. }
            | PlayerReport::Position { entry, .. }
            | PlayerReport::Ended { entry }
            | PlayerReport::Failed { entry, .. } => entry,
            _ => return Vec::new(),
        };
        if self.addons.active != Some(entry) {
            return Vec::new();
        }
        if matches!(report, PlayerReport::Failed { .. }) {
            self.addons.commands.push(PlayerCommand::ResetSession);
        }
        self.apply(Input::Player(report)).0
    }
}
