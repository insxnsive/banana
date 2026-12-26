use crate::account::{AccountMatch, AccountScoped, WipeReason};
use crate::history::{HISTORY_CAP, History};
use crate::ids::{EntryId, EntryIdAllocator, LocalId, SourceId, TrackIdentity};
use crate::notice::{Notice, NoticeKind};
use crate::player::{
    Availability, PlayerCommand, PlayerReport, PlayerWindow, UnavailableReason, WindowRev,
    WindowSlot,
};
use crate::queue::{
    Entry, Group, KeepQueueChoice, KeepQueuePrompt, MoveDirection, Origin, PromptId, QueueState,
    RepeatMode,
};
use crate::shuffle::shuffle;
use crate::track::{PlainText, SourceKind, SourceRef, TrackMeta};
use crate::undo::{
    RemovedRows, UNDO_DEPTH, UndoAction, UndoLabel, UndoScope, UndoToken, UndoUnavailable,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod apple;

#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub undo_depth: usize,         // UNDO_DEPTH (5)
    pub history_cap: usize,        // HISTORY_CAP (100)
    pub restart_threshold_ms: u32, // 3000: Previous restarts the song after this
    pub shuffle_seed: u64,         // injected; tests use a constant
}

/// Songs that may fail in a row before playback stops at one. A song that can't play is passed over, but a wider fault, such
/// as SoundCloud out of reach or a drive that is gone, must not run through the whole queue.
const MAX_FAILS_IN_A_ROW: u8 = 3;
/// The same for a song SoundCloud only previews. That says nothing about the next song, and one batch of Autoplay can hold
/// many, so this only ends a round of Repeat all that has nothing else.
const MAX_PREVIEWS_IN_A_ROW: u8 = 25;

/// One song of a SoundCloud playlist: its own track, credited to its own uploader, and the local art path it is served under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SoundCloudSong {
    pub track: TrackMeta,
    pub thumbnail_url: Option<String>,
}

/// Where a resolved SoundCloud link goes: the same three places a local song can be sent to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SoundCloudPlacement {
    /// Play next: behind the picks already waiting.
    #[default]
    Next,
    /// Add to queue: after every pick and the collection lane.
    End,
    /// Play now: it starts at once and the song playing moves to history; the queue stays as it is.
    Now,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase", tag = "type")]
pub enum Command {
    PlayNext {
        track: TrackMeta,
    },
    /// One song of a long Play next list, sent in order and in batches: with `join` false it starts a run at the front of the
    /// picks, with `join` true it lands right behind the last song of that run (at the front when the run is gone), so a later
    /// batch plays after the songs sent before it and ahead of every older queue entry.
    PlayNextRun {
        track: TrackMeta,
        join: bool,
    },
    /// One drop in display order. Without an anchor it goes at the absolute end.
    InsertBefore {
        tracks: Vec<TrackMeta>,
        before: Option<EntryId>,
    },
    /// Add to queue: the track plays after every pick and the whole collection lane.
    AddToEnd {
        track: TrackMeta,
    },
    /// Append one song Banana chose itself, without a notice or an undo step.
    AppendAutoplay {
        track: TrackMeta,
        /// A related song after a search pick rather than an Autoplay one.
        #[serde(default)]
        related: bool,
    },
    /// Append one artist catalog result without a notice or an undo step.
    AppendArtistTrack {
        track: TrackMeta,
    },
    /// Clear every upcoming entry. The current song keeps playing; one Undo step restores them.
    ClearQueue,
    /// Listen together follows another Banana: the queue stands still. The current song stops at its end, nothing of
    /// the listener's own queue starts or is lined up for a gapless start, and the queue stays as it is until this is
    /// off again. No UI payload can construct this command.
    HoldQueue {
        on: bool,
    },
    /// A link resolved by the native host. No UI payload can construct this command.
    QueueSoundCloud {
        track: TrackMeta,
        thumbnail_url: Option<String>,
        #[serde(default)]
        placement: SoundCloudPlacement,
    },
    /// The songs of a SoundCloud playlist link, each already credited to its own uploader by the native host. They go
    /// where `placement` says as one run, in playlist order. No UI payload can construct this command.
    QueueSoundCloudPlaylist {
        /// The playlist's own title, for the notice. `None` when SoundCloud gave none.
        title: Option<PlainText>,
        songs: Vec<SoundCloudSong>,
        #[serde(default)]
        placement: SoundCloudPlacement,
    },
    PlayNow {
        track: TrackMeta,
        origin: Origin,
    },
    StartCollection {
        source: SourceRef,
        tracks: Vec<TrackMeta>,
        start_at: u32,
        /// The listener clicked this very song, not Play or Shuffle of the collection.
        #[serde(default)]
        picked: bool,
    },
    /// Start a list the page put together, such as a playlist made in Banana or a filtered table: its first song plays now
    /// and the rest become the collection lane, so Repeat all and Shuffle treat it like an album. It takes the place of
    /// what was left of the collection before it; songs the listener queued stay. `list` is the page's number for it.
    StartList {
        list: u32,
        source: SourceRef,
        tracks: Vec<TrackMeta>,
        /// See [`Command::StartCollection`].
        #[serde(default)]
        picked: bool,
    },
    /// More songs of the list started last, in order. Ignored once that list was cleared, undone or replaced.
    /// With `earlier` they are songs from before the one it started on: Repeat all plays them from its next round on.
    ExtendList {
        list: u32,
        tracks: Vec<TrackMeta>,
        #[serde(default)]
        earlier: bool,
    },
    ResolveKeepQueue {
        prompt: PromptId,
        choice: KeepQueueChoice,
    },
    Move {
        entry: EntryId,
        direction: MoveDirection,
    },
    /// Drag reorder in one step: `entry` lands just before `before`, or at the end of its own source run when `before` is
    /// absent. Both must sit in the same group and share a source, or the whole command is refused. One Undo step and one
    /// notice, however far the entry travels.
    MoveTo {
        entry: EntryId,
        #[serde(default)]
        before: Option<EntryId>,
    },
    Remove {
        entry: EntryId,
    },
    /// Remove the selected occurrences together, with one notice and one Undo step.
    RemoveMany {
        entries: Vec<EntryId>,
    },
    Jump {
        entry: EntryId,
    },
    Next,
    Previous,
    TogglePlay,
    SeekPreview {
        position_ms: u32,
    },
    SeekCommit {
        position_ms: u32,
    },
    SeekCancel,
    SetShuffle {
        on: bool,
    },
    SetRepeat {
        mode: RepeatMode,
    },
    Undo {
        scope: UndoScope,
    },
    RetryEntry {
        entry: EntryId,
    },
    SkipUnavailable {
        entry: EntryId,
    },
    SetVolume {
        percent: u8,
        muted: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountEvent {
    /// Authorization expired or was revoked. Pause and lock.
    Suspended,
    /// New authorization finished; evidence compared by the caller.
    Reauthorized {
        result: AccountMatch,
    },
    SignedOut,
    /// The Apple Music sign-in expired. Its songs are set aside; the rest of the queue goes on.
    AppleExpired,
    /// The account of the expired sign-in is confirmed: its songs come back, paused.
    AppleConfirmed,
    /// Every Apple Music song leaves the session for good. The rest of the queue goes on.
    AppleRemoved {
        reason: WipeReason,
    },
}

/// Local queue and committed position, independent of the engine and UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResumeState {
    pub current: Option<LocalId>,
    pub position_ms: u32,
    pub up_next: Vec<LocalId>,
    /// Places in `up_next` of the songs Banana added itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto: Vec<u32>,
    /// The places in `auto` that hold related songs rather than Autoplay ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<u32>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Command(Command),
    Player(PlayerReport),
    Account(AccountEvent),
    /// Apple keeps the song `from` under another id now.
    SongMoved {
        from: TrackIdentity,
        to: TrackIdentity,
    },
    Tick {
        now_ms: u64,
    },
    RestorePaused {
        current: Option<TrackMeta>,
        position_ms: u32,
        up_next: Vec<TrackMeta>,
        auto: Vec<u32>,
        related: Vec<u32>,
        shuffle: bool,
        repeat: RepeatMode,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    State(QueueSnapshot),
    /// Only the place in the current song moved, so the queue is not sent again.
    Position {
        entry: EntryId,
        position_ms: u32,
    },
    Player(PlayerCommand),
    Prompt(KeepQueuePrompt),
    Notice(Notice),
    /// The app coordinates the remaining account-scoped components and publishes
    /// this completion only after their wipe has finished.
    Wiped(WipeReason),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryView {
    pub entry: Entry,
    pub availability: Availability,
    /// Artwork the host fetched for this entry, as an `/art/` route path. The core never sets it; the host adds it to the
    /// current Apple item's view.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub art_url: Option<String>,
    /// The id the song had when it was queued, when Apple has since given it another one. The page shows the row that
    /// still lists the old id as the one that plays.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub moved_from: Option<TrackIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
#[expect(
    clippy::large_enum_variant,
    reason = "the public contract carries these values inline"
)]
pub enum QueueSnapshot {
    /// Account suspended or signed out: no queue contents leave the core.
    Locked { rev: u64 },
    Open {
        rev: u64,
        current: Option<EntryView>,
        /// Confirmed playback: Apple Music, SoundCloud and add-on items report true only after their player confirms a start.
        playing: bool,
        /// An Apple Music, SoundCloud or add-on item has play intent but its player has not reported a start yet. The page
        /// keeps Pause as the action and shows a brief Starting state without letting the clock rise.
        #[serde(default)]
        play_pending: bool,
        /// The song plays but its sound stands still: an Apple song waiting for data, or a SoundCloud song whose widget said
        /// play before its position moved. The page's clock, and with it the lyrics, waits at `position_ms`. Nothing else
        /// changes: the song still counts as playing.
        #[serde(default)]
        held: bool,
        position_ms: u32,
        /// The current song fades in over the end of the one before it, for this long from its start. Absent once the mix is
        /// over, and for every song that starts without one.
        #[serde(skip_serializing_if = "Option::is_none", default)]
        crossfade_ms: Option<u32>,
        picks: Vec<EntryView>,
        lane: Vec<EntryView>,
        /// Add to queue entries, after the picks and the collection lane.
        #[serde(default)]
        tail: Vec<EntryView>,
        lane_source: Option<SourceRef>,
        upcoming_count: u32,
        next_two_confirmed: bool,
        shuffle: bool,
        repeat: RepeatMode,
        /// Label of the newest effective step, for the global Undo button.
        undo: Option<UndoLabel>,
        can_next: bool,
        can_edit: bool,
        /// Previous can go back a song (history non-empty). Can become false again.
        has_history: bool,
        /// True after the first advance in this session; never reverts until a wipe.
        /// Drives the Home heading "Start here" vs "In rotation".
        ever_advanced: bool,
    },
}

impl QueueSnapshot {
    /// A copy with the lists of Up next left empty.
    pub fn without_queue(&self) -> Self {
        match self {
            Self::Locked { rev } => Self::Locked { rev: *rev },
            Self::Open {
                rev,
                current,
                playing,
                play_pending,
                held,
                position_ms,
                crossfade_ms,
                picks: _,
                lane: _,
                tail: _,
                lane_source,
                upcoming_count,
                next_two_confirmed,
                shuffle,
                repeat,
                undo,
                can_next,
                can_edit,
                has_history,
                ever_advanced,
            } => Self::Open {
                rev: *rev,
                current: current.clone(),
                playing: *playing,
                play_pending: *play_pending,
                held: *held,
                position_ms: *position_ms,
                crossfade_ms: *crossfade_ms,
                picks: Vec::new(),
                lane: Vec::new(),
                tail: Vec::new(),
                lane_source: lane_source.clone(),
                upcoming_count: *upcoming_count,
                next_two_confirmed: *next_two_confirmed,
                shuffle: *shuffle,
                repeat: *repeat,
                undo: undo.clone(),
                can_next: *can_next,
                can_edit: *can_edit,
                has_history: *has_history,
                ever_advanced: *ever_advanced,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CoreError {
    #[error("entry is not upcoming")]
    UnknownEntry,
    #[error("move would leave its group or source")]
    CrossGroupMove,
    #[error("the prompt is no longer current")]
    StalePrompt,
    #[error("the account is locked")]
    AccountLocked,
    #[error("collection is empty")]
    EmptyCollection,
    #[error("start position is out of range")]
    StartOutOfRange,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            undo_depth: UNDO_DEPTH,
            history_cap: HISTORY_CAP,
            restart_threshold_ms: 3000,
            shuffle_seed: 0,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
enum AccountState {
    #[default]
    SignedOut,
    Active,
    Suspended,
}

#[derive(Debug)]
struct PendingCollection {
    id: PromptId,
    source: SourceRef,
    tracks: Vec<TrackMeta>,
    start_at: u32,
    picked: bool,
}

/// The list that [`Command::ExtendList`] may still add songs to.
#[derive(Debug)]
struct OpenList {
    list: u32,
    source: SourceRef,
    /// The place in the list of the next song.
    position: u32,
    /// The step that puts back the collection this list replaced.
    undo: Option<UndoToken>,
}

/// The songs of the collection that Repeat all plays in its next round, in order: the ones that were played, or jumped over,
/// since this round began. In front of them stand the `ahead` songs from before the one the collection started on, which this
/// round leaves out.
#[derive(Clone, Debug, Default, PartialEq)]
struct Round {
    songs: Vec<Entry>,
    ahead: usize,
    /// Shuffle was on in this round, so the order the songs were played in is not the order of the list.
    shuffled: bool,
    /// The Apple songs of this very round are set aside. A round that begins later never has it.
    apple_aside: bool,
}

impl Round {
    fn log(&mut self, entry: &Entry) {
        if entry.group() == Group::Lane && !self.songs.iter().any(|item| item.id == entry.id) {
            self.songs.push(entry.clone());
        }
    }

    fn retain(&mut self, keep: impl Fn(EntryId) -> bool) {
        self.ahead = self.songs[..self.ahead]
            .iter()
            .filter(|entry| keep(entry.id))
            .count();
        self.songs.retain(|entry| keep(entry.id));
    }
}

#[derive(Debug)]
struct UndoStep {
    token: UndoToken,
    label: UndoLabel,
    action: UndoAction,
}

#[derive(Debug)]
struct SlotStatus {
    entered_at: WindowRev,
    confirmed: bool,
}

#[derive(Debug)]
struct SeekPreview {
    position_ms: u32,
    original_ms: u32,
}

#[derive(Debug, Default)]
struct Changes {
    state: bool,
    position: bool,
    window: bool,
    players: Vec<PlayerCommand>,
    prompt: Option<KeepQueuePrompt>,
    notice: Option<Notice>,
    wiped: Option<WipeReason>,
}

impl Changes {
    fn load(&mut self) {
        self.state = true;
        self.window = true;
    }

    fn say(&mut self, kind: NoticeKind, undo: Option<UndoToken>) {
        self.notice = Some(Notice { kind, undo });
    }
}

/// How many entries keep the id their song had before Apple moved it.
const MOVED_FROM_CAP: usize = 512;

#[derive(Debug, Default)]
pub struct Session {
    config: SessionConfig,
    account: AccountState,
    pending_restart_notice: bool,
    queue: QueueState,
    ids: EntryIdAllocator,
    id_base: u64,
    last_id: u64,
    history: History,
    undo: Vec<UndoStep>,
    last_undo: u64,
    evicted_through: u64,
    pending: Option<PendingCollection>,
    open_list: Option<OpenList>,
    /// Songs that failed in a row, see [`MAX_FAILS_IN_A_ROW`].
    fails_in_a_row: u8,
    /// See [`MAX_PREVIEWS_IN_A_ROW`].
    previews_in_a_row: u8,
    /// The song the listener started by hand, until it plays. When it fails it stays, with its reason.
    by_hand: Option<EntryId>,
    /// The catalog said before the turn of the current song that the storefront does not have it.
    foretold_missing: bool,
    last_prompt: u64,
    lane_seq: u64,
    shuffle: bool,
    shuffle_generation: u64,
    repeat: RepeatMode,
    round: Round,
    /// The rounds that a new collection or a cleared queue put away, for the Undo steps that bring them back.
    replaced_rounds: Vec<(UndoToken, Round, BTreeMap<EntryId, EntryId>)>,
    /// While the last song of a round plays, the next round already waits in the lane: each of its songs, with the song of
    /// `round` it stands for. Empty again as soon as one of them plays.
    next_round: BTreeMap<EntryId, EntryId>,
    playing: bool,
    position_ms: u32,
    seek_preview: Option<SeekPreview>,
    ended: bool,
    awaiting_handoff: bool,
    external_started: bool,
    /// The current Apple item reported Started since it became current and playing was requested.
    apple_started: bool,
    /// The started song's sound stands still, so the page's clock waits (see `QueueSnapshot::Open::held`). For a
    /// SoundCloud song it holds the position at which the widget said play, until a position after it comes.
    sound_held: Option<u32>,
    replaying_current: bool,
    /// The song that fades in now, or is about to start, and for how long.
    crossfade: Option<(EntryId, u32)>,
    ever_advanced: bool,
    rev: u64,
    /// `rev` as it was after the last change that was more than the song's place.
    state_rev: u64,
    window_rev: u64,
    slot_status: BTreeMap<EntryId, SlotStatus>,
    unavailable: BTreeMap<TrackIdentity, UnavailableReason>,
    windows: VecDeque<Vec<Entry>>,
    /// See [`Command::HoldQueue`].
    held: bool,
    /// The last song of the Play next run in progress (see [`Command::PlayNextRun`]). Only trusted while it is still among the picks.
    run_tail: Option<EntryId>,
    /// The Apple songs of an expired sign-in. While this is set no Apple song can be added.
    apple_aside: Option<apple::AppleSongs>,
    /// The id each entry had when it was queued, for the entries whose song Apple moved to another id. At most
    /// [`MOVED_FROM_CAP`], the newest entries.
    moved_from: BTreeMap<EntryId, TrackIdentity>,
}

impl Session {
    pub fn new(config: SessionConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn handle(&mut self, input: Input) -> Vec<Effect> {
        let mut changes = Changes::default();
        match input {
            Input::Command(command) => match self.validate(&command) {
                Ok(()) => self.command(command, &mut changes),
                Err(CoreError::UnknownEntry) if command == Command::Next => {
                    changes.say(NoticeKind::EndOfQueue, None)
                }
                Err(_) => {}
            },
            Input::Account(event) => self.account(event, &mut changes),
            Input::Player(PlayerReport::EngineRestarted) => self.engine_restarted(&mut changes),
            Input::Player(report) if self.account == AccountState::Active => {
                self.player(report, &mut changes)
            }
            Input::Tick { .. } if self.account == AccountState::Active && self.awaiting_handoff => {
                self.advance(&mut changes)
            }
            Input::Tick { .. } => self.replaying_current = false,
            Input::Player(_) => {}
            Input::SongMoved { from, to } => {
                if self.account == AccountState::Active {
                    self.song_moved(&from, &to, &mut changes);
                }
            }
            Input::RestorePaused {
                current,
                position_ms,
                up_next,
                auto,
                related,
                shuffle,
                repeat,
            } => {
                if self.account == AccountState::Active
                    && self.queue.current.is_none()
                    && self.queue.upcoming().next().is_none()
                {
                    self.shuffle = shuffle;
                    self.repeat = repeat;
                    // The saved songs come back as one collection, so Shuffle and Repeat All treat them like any
                    // album or playlist. The page names it "Your last queue", which is all it knows about it.
                    let source = SourceRef {
                        kind: SourceKind::Library,
                        id: SourceId::new("library").expect("a fixed valid id"),
                        title: PlainText::sanitize("Your last queue"),
                    };
                    let mut position = 0_u32;
                    let mut entry_of = |session: &mut Self, track: TrackMeta| {
                        let entry = session.new_entry(
                            track,
                            Origin::Source {
                                source: source.clone(),
                                position,
                                lane_seq: 0,
                            },
                        );
                        position += 1;
                        entry
                    };
                    let current = current.map(|track| entry_of(self, track));
                    let (mut lane, mut tail) = (Vec::new(), Vec::new());
                    for (index, track) in up_next.into_iter().enumerate() {
                        if auto.contains(&(index as u32)) {
                            let origin = if related.contains(&(index as u32)) {
                                Origin::Related
                            } else {
                                Origin::Auto
                            };
                            tail.push(self.new_entry(track, origin));
                        } else {
                            lane.push(entry_of(self, track));
                        }
                    }
                    if let Some(entry) = &current {
                        // The song that was playing is part of the round Repeat All starts again.
                        self.round.log(entry);
                        self.queue.played.insert(entry.id);
                    }
                    self.queue.current = current;
                    self.queue.lane = lane;
                    self.queue.tail = tail;
                    self.queue.lane_source = Some(source);
                    self.playing = false;
                    self.position_ms = if self.queue.current.is_some() {
                        self.clamp_position(position_ms)
                    } else {
                        0
                    };
                    // Banana closed after the last song had ended: Play starts it over, as it did before.
                    self.ended = self.queue.current.as_ref().is_some_and(|entry| {
                        (entry.track.duration_ms).is_some_and(|end| self.position_ms >= end)
                    });
                    changes.load();
                }
            }
        }
        let window = changes.window.then(|| self.build_window());
        let mut effects = Vec::new();
        if changes.state {
            self.rev += 1;
            self.state_rev = self.rev;
            effects.push(Effect::State(self.snapshot()));
        } else if changes.position
            && let Some(entry) = &self.queue.current
        {
            self.rev += 1;
            effects.push(Effect::Position {
                entry: entry.id,
                position_ms: self.shown_position_ms(),
            });
        }
        effects.extend(window.map(|window| Effect::Player(PlayerCommand::LoadWindow(window))));
        effects.extend(changes.players.into_iter().map(Effect::Player));
        effects.extend(changes.prompt.map(Effect::Prompt));
        effects.extend(changes.wiped.map(Effect::Wiped));
        effects.extend(changes.notice.map(Effect::Notice));
        effects
    }

    /// Changes with every committed change to the queue, the shown state and the reported position, so the host can skip
    /// samples that did not change.
    pub fn resume_revision(&self) -> u64 {
        self.rev
    }

    /// Like [`Session::resume_revision`], but it stays the same while only the song's place moves.
    pub fn state_revision(&self) -> u64 {
        self.state_rev
    }

    /// Whether anything is playing or waiting in Up next.
    pub fn has_queue(&self) -> bool {
        self.queue.current.is_some() || self.queue.upcoming().next().is_some()
    }

    /// Whether a song follows the current one by itself: the next one in the queue, or the same one again with Repeat one.
    pub fn continues(&self) -> bool {
        self.queue.current.is_some()
            && (self.repeat == RepeatMode::One || self.queue.waiting().next().is_some())
    }

    /// The entry after the current one that a blend can start early. None with Repeat one, and none that cannot be played.
    pub fn follower(&self) -> Option<&Entry> {
        if self.queue.current.is_none() || self.repeat == RepeatMode::One {
            return None;
        }
        // A song that was passed over keeps its row in front, but gets no turn.
        let next = self.queue.waiting().next()?;
        (!self.unavailable.contains_key(&next.track.identity)).then_some(next)
    }

    /// What is worth keeping across a restart, and what the host needs to decide when to keep it: the current entry, whether
    /// it plays, and the local part of the queue. Apple Music, SoundCloud and add-on entries are left out. Songs are kept only while
    /// the current song is a local one: with an Apple Music, SoundCloud or add-on song current, or none, only Shuffle and Repeat
    /// are kept, so local songs left waiting behind it never come back as the queue. At most `limit` songs of Up next are
    /// kept.
    pub fn resume_state(&self, limit: usize) -> Option<(Option<EntryId>, bool, ResumeState)> {
        if self.account != AccountState::Active {
            return None;
        }
        fn local(entry: &Entry) -> Option<LocalId> {
            match &entry.track.identity {
                TrackIdentity::Local(id) => Some(id.clone()),
                _ => None,
            }
        }
        let entry = self.queue.current.as_ref();
        let current = entry.and_then(local);
        let (mut up_next, mut auto, mut related) = (Vec::new(), Vec::new(), Vec::new());
        if current.is_some() {
            let locals = self
                .queue
                .upcoming()
                .filter_map(|entry| local(entry).map(|id| (entry, id)));
            for (entry, id) in locals.take(limit) {
                if entry.origin.is_banana() {
                    auto.push(up_next.len() as u32);
                }
                if entry.origin == Origin::Related {
                    related.push(up_next.len() as u32);
                }
                up_next.push(id);
            }
        }
        Some((
            entry.map(|entry| entry.id),
            self.playing,
            ResumeState {
                position_ms: if current.is_some() {
                    self.position_ms
                } else {
                    0
                },
                up_next,
                auto,
                related,
                current,
                shuffle: self.shuffle,
                repeat: self.repeat,
            },
        ))
    }

    /// The caller can report the redacted error for a rejected command.
    pub fn validate(&self, command: &Command) -> Result<(), CoreError> {
        if self.account != AccountState::Active {
            return Err(CoreError::AccountLocked);
        }
        if self.is_apple_locked(command) {
            return Err(CoreError::AccountLocked);
        }
        use Command::*;
        match command {
            StartCollection {
                tracks, start_at, ..
            } => {
                if tracks.is_empty() {
                    return Err(CoreError::EmptyCollection);
                }
                if *start_at as usize >= tracks.len() {
                    return Err(CoreError::StartOutOfRange);
                }
            }
            StartList { tracks, .. } | ExtendList { tracks, .. } if tracks.is_empty() => {
                return Err(CoreError::EmptyCollection);
            }
            ResolveKeepQueue { prompt, .. }
                if self
                    .pending
                    .as_ref()
                    .is_none_or(|pending| pending.id != *prompt) =>
            {
                return Err(CoreError::StalePrompt);
            }
            InsertBefore { tracks, before } => {
                if tracks.is_empty() {
                    return Err(CoreError::EmptyCollection);
                }
                if before.is_some_and(|id| self.queue.find(id).is_none()) {
                    return Err(CoreError::UnknownEntry);
                }
            }
            Move { entry, direction } => {
                let (group, index) = self.queue.find(*entry).ok_or(CoreError::UnknownEntry)?;
                let items = self.queue.group(group);
                let other = match direction {
                    MoveDirection::Up => index.checked_sub(1),
                    MoveDirection::Down => index.checked_add(1),
                }
                .and_then(|index| items.get(index));
                if other.is_none_or(|other| other.source() != items[index].source()) {
                    return Err(CoreError::CrossGroupMove);
                }
            }
            MoveTo { entry, before } => {
                let (group, index) = self.queue.find(*entry).ok_or(CoreError::UnknownEntry)?;
                if let Some(before) = before {
                    let (before_group, at) =
                        self.queue.find(*before).ok_or(CoreError::UnknownEntry)?;
                    let items = self.queue.group(group);
                    if before_group != group || items[at].source() != items[index].source() {
                        return Err(CoreError::CrossGroupMove);
                    }
                }
            }
            RemoveMany { entries } => {
                let selected: BTreeSet<_> = entries.iter().copied().collect();
                if entries.len() < 2
                    || selected.len() != entries.len()
                    || self
                        .queue
                        .upcoming()
                        .filter(|e| selected.contains(&e.id))
                        .count()
                        != entries.len()
                {
                    return Err(CoreError::UnknownEntry);
                }
            }
            Remove { entry } | Jump { entry } | SkipUnavailable { entry }
                if self.queue.find(*entry).is_none() =>
            {
                return Err(CoreError::UnknownEntry);
            }
            RetryEntry { entry } if self.entry(*entry).is_none() => {
                return Err(CoreError::UnknownEntry);
            }
            Next if self.queue.waiting().next().is_none() => return Err(CoreError::UnknownEntry),
            _ => {}
        }
        Ok(())
    }

    /// The current entry and the ones after it, in order, without building a snapshot. Nothing while the account is not
    /// active, like [`Session::snapshot`].
    pub fn queue_entries(&self) -> (Option<&Entry>, impl Iterator<Item = &Entry>) {
        let open = self.account == AccountState::Active;
        (
            self.queue.current.as_ref().filter(|_| open),
            self.queue.upcoming().filter(move |_| open),
        )
    }

    /// Tests the visible current occurrence without constructing a queue snapshot.
    pub fn is_visible_current(&self, entry: EntryId) -> bool {
        self.account == AccountState::Active && self.current_is(entry)
    }

    pub fn snapshot(&self) -> QueueSnapshot {
        self.build_snapshot(true)
    }

    /// The current song as it is really heard: its entry, whether its player says it plays, and where it is. A drag of
    /// the seek bar is left out.
    pub fn heard(&self) -> Option<(&Entry, bool, u32)> {
        if self.account != AccountState::Active {
            return None;
        }
        let playing = self.playing
            && !self.ended
            && (!self.current_is_external() || self.external_started)
            && (!self.current_is_apple() || self.apple_started);
        let current = self.queue.current.as_ref()?;
        Some((current, playing, self.position_ms))
    }

    /// [`Session::snapshot`] with the lists of Up next left empty, for a reader of the current song only.
    pub fn snapshot_of_current(&self) -> QueueSnapshot {
        self.build_snapshot(false)
    }

    /// The place in the song as the page shows it: where a drag of the seek bar is, while there is one.
    fn shown_position_ms(&self) -> u32 {
        self.seek_preview
            .as_ref()
            .map_or(self.position_ms, |preview| preview.position_ms)
    }

    fn build_snapshot(&self, with_queue: bool) -> QueueSnapshot {
        if self.account != AccountState::Active {
            return QueueSnapshot::Locked { rev: self.rev };
        }
        let view = |entry: &Entry| EntryView {
            entry: entry.clone(),
            availability: self.availability(entry),
            art_url: None,
            moved_from: self.moved_from.get(&entry.id).cloned(),
        };
        let list = |entries: &[Entry]| match with_queue {
            true => entries.iter().map(view).collect(),
            false => Vec::new(),
        };
        let upcoming_count =
            (self.queue.picks.len() + self.queue.lane.len() + self.queue.tail.len()) as u32;
        let next_two_confirmed = self
            .queue
            .waiting()
            .take(2)
            .filter(|entry| self.availability(entry) == Availability::Confirmed)
            .count()
            == 2;
        QueueSnapshot::Open {
            rev: self.rev,
            current: self.queue.current.as_ref().map(view),
            playing: self.playing
                && (!self.current_is_external() || self.external_started)
                && (!self.current_is_apple() || self.apple_started),
            play_pending: self.playing
                && !self.ended
                && ((self.current_is_apple() && !self.apple_started)
                    || (self.current_is_external() && !self.external_started)),
            held: self.sound_held.is_some()
                && self.playing
                && !self.ended
                && ((self.current_is_apple() && self.apple_started)
                    || (self.current_is_external() && self.external_started)),
            position_ms: self.shown_position_ms(),
            crossfade_ms: self
                .crossfade
                .filter(|(entry, _)| self.current_is(*entry))
                .map(|(_, ms)| ms),
            picks: list(&self.queue.picks),
            lane: list(&self.queue.lane),
            tail: list(&self.queue.tail),
            lane_source: self.queue.lane_source.clone(),
            upcoming_count,
            next_two_confirmed,
            shuffle: self.shuffle,
            repeat: self.repeat,
            undo: self
                .undo
                .iter()
                .rev()
                .find(|step| step.action.would_change(&self.queue).is_none())
                .map(|step| step.label.clone()),
            can_next: self.queue.waiting().next().is_some(),
            can_edit: upcoming_count > 0,
            has_history: !self.history.is_empty(),
            ever_advanced: self.ever_advanced,
        }
    }

    fn entry(&self, id: EntryId) -> Option<&Entry> {
        self.queue
            .current
            .iter()
            .chain(self.queue.upcoming())
            .find(|entry| entry.id == id)
    }

    fn new_entry(&mut self, track: TrackMeta, origin: Origin) -> Entry {
        self.last_id = self
            .id_base
            .checked_add(self.ids.allocate().get())
            .expect("EntryId space exhausted");
        let origin = match origin {
            Origin::Source {
                source, position, ..
            } => {
                self.lane_seq += 1;
                Origin::Source {
                    source,
                    position,
                    lane_seq: self.lane_seq,
                }
            }
            Origin::Inserted { source, group, .. } => {
                self.lane_seq += 1;
                Origin::Inserted {
                    source,
                    group,
                    lane_seq: self.lane_seq,
                }
            }
            origin @ (Origin::Pick
            | Origin::Queued
            | Origin::Auto
            | Origin::Related
            | Origin::SoundCloud { .. }) => origin,
        };
        Entry {
            id: EntryId::from_raw(self.last_id),
            track,
            origin,
        }
    }
}

/// Songs that play outside the engine, one at a time, through their own player: the SoundCloud widget or an add-on.
fn plays_externally(identity: &TrackIdentity) -> bool {
    matches!(
        identity,
        TrackIdentity::SoundCloud(_) | TrackIdentity::Addon(_)
    )
}

impl Session {
    fn command(&mut self, command: Command, changes: &mut Changes) {
        match command {
            Command::PlayNext { track } => self.queue_pick(track, Origin::Pick, changes),
            Command::PlayNextRun { track, join } => self.queue_pick_run(track, join, changes),
            Command::InsertBefore { tracks, before } => self.insert_before(tracks, before, changes),
            Command::AddToEnd { track } => {
                self.queue_add_to_end(track, Origin::Queued, true, changes);
            }
            Command::AppendArtistTrack { track } => {
                self.queue_add_to_end(track, Origin::Queued, false, changes);
            }
            Command::AppendAutoplay { track, related } => {
                let origin = if related {
                    Origin::Related
                } else {
                    Origin::Auto
                };
                self.queue_add_to_end(track, origin, false, changes);
            }
            Command::ClearQueue => self.clear_queue(changes),
            Command::HoldQueue { on } => {
                if self.held != on {
                    self.held = on;
                    // The player's window loses or gets back the songs after the current one.
                    changes.load();
                }
            }
            Command::QueueSoundCloud {
                track,
                thumbnail_url,
                placement,
            } => {
                let origin = |queued| Origin::SoundCloud {
                    thumbnail_url,
                    sound_url: None,
                    queued,
                };
                match placement {
                    SoundCloudPlacement::Next => self.queue_pick(track, origin(false), changes),
                    SoundCloudPlacement::End => {
                        self.queue_add_to_end(track, origin(true), true, changes);
                    }
                    SoundCloudPlacement::Now => self.play_now(track, origin(false), changes),
                }
            }
            Command::QueueSoundCloudPlaylist {
                title,
                songs,
                placement,
            } => {
                self.queue_soundcloud_playlist(title, songs, placement, changes);
            }
            Command::PlayNow { track, origin } => self.play_now(track, origin, changes),
            Command::StartCollection {
                source,
                tracks,
                start_at,
                picked,
            } => {
                self.last_prompt += 1;
                let pending = PendingCollection {
                    id: PromptId(self.last_prompt),
                    source,
                    tracks,
                    start_at,
                    picked,
                };
                // Songs that get no turn, and Autoplay's, are no reason to ask.
                if self.queue.waiting().all(|entry| entry.origin.is_banana()) {
                    self.pending = None;
                    self.start_collection(pending, false, changes);
                } else {
                    changes.prompt = Some(self.prompt(&pending));
                    self.pending = Some(pending);
                }
            }
            Command::StartList {
                list,
                source,
                tracks,
                picked,
            } => self.start_list(list, source, tracks, picked, changes),
            Command::ExtendList {
                list,
                tracks,
                earlier,
            } => self.extend_list(list, tracks, earlier, changes),
            Command::ResolveKeepQueue { choice, .. } => {
                if let Some(pending) = self.pending.take() {
                    match choice {
                        KeepQueueChoice::AddOnlyNew | KeepQueueChoice::AddAll => {
                            self.append_collection(pending, choice, changes)
                        }
                        KeepQueueChoice::StartInstead => {
                            self.start_collection(pending, true, changes)
                        }
                        KeepQueueChoice::Cancel => {}
                    }
                }
            }
            Command::Move { entry, direction } => self.move_entry(entry, direction, changes),
            Command::MoveTo { entry, before } => self.move_entry_to(entry, before, changes),
            Command::Remove { entry } => self.remove_entry(entry, false, changes),
            Command::RemoveMany { entries } => self.remove_many(entries, changes),
            Command::SkipUnavailable { entry } => {
                if self.entry(entry).is_some_and(|entry| {
                    matches!(self.availability(entry), Availability::Unavailable { .. })
                }) {
                    self.remove_entry(entry, true, changes);
                }
            }
            Command::Jump { entry } => self.jump(entry, changes),
            Command::Next => self.advance(changes),
            Command::Previous => self.previous(changes),
            Command::TogglePlay => self.toggle_play(changes),
            Command::SeekPreview { position_ms } => {
                if self.queue.current.is_some() {
                    let position_ms = self.clamp_position(position_ms);
                    let preview = self.seek_preview.get_or_insert(SeekPreview {
                        position_ms,
                        original_ms: self.position_ms,
                    });
                    preview.position_ms = position_ms;
                    changes.position = true;
                }
            }
            Command::SeekCommit { position_ms } => self.seek(position_ms, changes),
            Command::SeekCancel => {
                if let Some(preview) = self.seek_preview.take() {
                    self.position_ms = preview.original_ms;
                    changes.position = true;
                }
            }
            Command::SetShuffle { on } if self.shuffle != on => {
                self.shuffle = on;
                if on {
                    self.round.shuffled = true;
                    if self.repeat == RepeatMode::All && self.next_round.is_empty() {
                        // Every song of the list once: the ones before the start join what is left of this round.
                        let ahead = std::mem::take(&mut self.round.ahead);
                        self.queue.lane.extend(self.round.songs.drain(..ahead));
                    }
                    self.shuffle_generation += 1;
                    shuffle(
                        &mut self.queue.lane,
                        self.config.shuffle_seed ^ self.shuffle_generation,
                    );
                } else {
                    self.queue.lane.sort_by_key(Entry::lane_seq);
                }
                changes.load();
            }
            Command::SetShuffle { .. } => {}
            Command::SetRepeat { mode } if self.repeat != mode => {
                if mode == RepeatMode::Off {
                    // A round that has begun plays to its end.
                    self.take_back_next_round();
                }
                self.repeat = mode;
                self.refill();
                changes.load();
            }
            Command::SetRepeat { .. } => {}
            Command::Undo { scope } => self.undo(scope, changes),
            Command::RetryEntry { entry } => self.retry(entry, changes),
            Command::SetVolume { percent, muted } => {
                changes.players.push(PlayerCommand::SetVolume {
                    percent: percent.min(100),
                    muted,
                })
            }
        }
    }

    fn existing_identities(&self) -> BTreeSet<&TrackIdentity> {
        self.queue
            .current
            .iter()
            .chain(self.queue.chosen())
            .map(|entry| &entry.track.identity)
            .collect()
    }

    fn prompt(&self, pending: &PendingCollection) -> KeepQueuePrompt {
        let existing = self.existing_identities();
        let already_queued = pending
            .tracks
            .iter()
            .filter(|track| existing.contains(&track.identity))
            .count() as u32;
        KeepQueuePrompt {
            id: pending.id,
            source: pending.source.clone(),
            total: pending.tracks.len() as u32,
            already_queued,
            surviving_picks: self
                .queue
                .chosen()
                .filter(|entry| entry.group() != Group::Lane)
                .count() as u32,
            only_new_enabled: pending
                .tracks
                .iter()
                .any(|track| !existing.contains(&track.identity)),
        }
    }

    fn append_collection(
        &mut self,
        pending: PendingCollection,
        choice: KeepQueueChoice,
        changes: &mut Changes,
    ) {
        let mut seen: BTreeSet<_> = self.existing_identities().into_iter().cloned().collect();
        let mut entries: Vec<_> = pending
            .tracks
            .into_iter()
            .enumerate()
            .filter(|(_, track)| {
                choice == KeepQueueChoice::AddAll || seen.insert(track.identity.clone())
            })
            .map(|(position, track)| {
                self.new_entry(
                    track,
                    Origin::Source {
                        source: pending.source.clone(),
                        position: position as u32,
                        lane_seq: 0,
                    },
                )
            })
            .collect();
        if entries.is_empty() {
            changes.say(NoticeKind::NothingNew, None);
            return;
        }
        if self.shuffle {
            shuffle(
                &mut entries,
                self.config.shuffle_seed ^ self.shuffle_generation,
            );
        }
        let added = entries.len() as u32;
        let undo = self.record(
            UndoLabel::PlaylistAddition {
                source_title: pending.source.title,
                added,
            },
            UndoAction::RemoveInserted {
                entries: entries.iter().map(|entry| entry.id).collect(),
            },
        );
        // Added to the end means the absolute end: while the Add to queue tail holds songs, appended collection rows join
        // after it (they still carry their Source origin, so Remove, Move and Undo work by EntryId). With no tail the
        // existing lane behaviour is unchanged.
        self.take_back_next_round();
        if self.queue.tail.is_empty() {
            self.queue.lane.append(&mut entries);
        } else {
            self.queue.tail.append(&mut entries);
        }
        changes.load();
        changes.say(NoticeKind::AddedToEnd { added }, undo);
    }

    fn start_collection(
        &mut self,
        pending: PendingCollection,
        record: bool,
        changes: &mut Changes,
    ) {
        self.open_list = None;
        self.fails_in_a_row = 0;
        self.previews_in_a_row = 0;
        // Repeat all starts this collection again, not the songs of the one before it.
        self.take_back_next_round();
        let replaced = std::mem::take(&mut self.round);
        self.round.shuffled = self.shuffle;
        // Unshuffled, the collection runs forward from the start, and Repeat all begins its next round at the top. Shuffled, the start plays first and
        // every other song of the collection follows in random order, including the ones before it, so
        // a shuffle that starts on the last song still has a queue.
        let (previous, playing, position_ms) =
            (self.queue.current.clone(), self.playing, self.position_ms);
        let autos = self.take_autoplay();
        let start_at = pending.start_at as usize;
        let mut tracks: Vec<_> = pending.tracks.into_iter().enumerate().collect();
        let mut before: Vec<_> = tracks.drain(..start_at.min(tracks.len())).collect();
        if self.shuffle {
            tracks.append(&mut before);
        }
        let following = tracks.len().saturating_sub(1);
        let mut entries = tracks.into_iter().chain(before).map(|(position, track)| {
            self.new_entry(
                track,
                Origin::Source {
                    source: pending.source.clone(),
                    position: position as u32,
                    lane_seq: 0,
                },
            )
        });
        let Some(first) = entries.next() else { return };
        let mut lane: Vec<_> = entries.by_ref().take(following).collect();
        self.round.songs = entries.collect();
        self.round.ahead = self.round.songs.len();
        if self.shuffle {
            shuffle(
                &mut lane,
                self.config.shuffle_seed ^ self.shuffle_generation,
            );
        }
        let added = std::iter::once(first.id)
            .chain(lane.iter().chain(&self.round.songs).map(|entry| entry.id))
            .collect();
        let previous_lane = std::mem::replace(&mut self.queue.lane, lane);
        let previous_source = self.queue.lane_source.replace(pending.source.clone());
        let label = UndoLabel::PlaylistChange {
            new_source_title: pending.source.title.clone(),
            previous_source_title: previous_source
                .as_ref()
                .map(|source| source.title.clone())
                .filter(|title| !title.as_str().is_empty()),
        };
        let returned = previous_lane
            .iter()
            .map(|entry| entry.id)
            .filter(|id| self.queue.played.contains(id))
            .collect();
        let source = UndoAction::RestoreSource {
            added,
            previous_lane,
            previous_source,
            returned,
        };
        let undo = match autos {
            Some(autos) => self.record(
                label,
                UndoAction::RestoreStart {
                    started: first.id,
                    previous,
                    playing,
                    position_ms,
                    autos,
                    taken: None,
                    source: Some(Box::new(source)),
                },
            ),
            None if record => self.record(label, source),
            None => None,
        };
        self.keep_round(undo, replaced, BTreeMap::new());
        let first_id = first.id;
        self.start(first, true, changes);
        self.by_hand = pending.picked.then_some(first_id);
        changes.say(
            NoticeKind::Started {
                source_title: pending.source.title,
            },
            undo,
        );
    }

    fn start_list(
        &mut self,
        list: u32,
        source: SourceRef,
        tracks: Vec<TrackMeta>,
        picked: bool,
        changes: &mut Changes,
    ) {
        // A question about another collection is out of date now.
        self.pending = None;
        let position = tracks.len() as u32;
        let pending = PendingCollection {
            id: PromptId(self.last_prompt),
            source: source.clone(),
            tracks,
            start_at: 0,
            picked,
        };
        let replaces = !self.queue.lane.is_empty();
        self.start_collection(pending, replaces, changes);
        self.open_list = Some(OpenList {
            list,
            source,
            position,
            undo: changes.notice.as_ref().and_then(|notice| notice.undo),
        });
    }

    fn extend_list(
        &mut self,
        list: u32,
        tracks: Vec<TrackMeta>,
        earlier: bool,
        changes: &mut Changes,
    ) {
        let Some(mut open) = self.open_list.take_if(|open| open.list == list) else {
            return;
        };
        let mut entries = Vec::with_capacity(tracks.len());
        for track in tracks {
            let origin = Origin::Source {
                source: open.source.clone(),
                position: open.position,
                lane_seq: 0,
            };
            open.position += 1;
            entries.push(self.new_entry(track, origin));
        }
        // One Undo takes back the whole list, whichever message a song came in.
        if let Some(step) = self
            .undo
            .iter_mut()
            .find(|step| Some(step.token) == open.undo)
            && let Some(added) = step.action.added_by_start()
        {
            added.extend(entries.iter().map(|entry| entry.id));
        }
        self.open_list = Some(open);
        // The new songs belong to this round and to the next one.
        self.take_back_next_round();
        if self.shuffle {
            self.mix_into_lane(entries);
        } else if earlier {
            let at = self.round.ahead;
            self.round.ahead += entries.len();
            self.round.songs.splice(at..at, entries);
        } else {
            self.queue.lane.append(&mut entries);
        }
        self.refill();
        changes.load();
    }

    /// Puts each entry at a random place in the lane. The songs that already wait there keep their order.
    fn mix_into_lane(&mut self, entries: Vec<Entry>) {
        let waiting = std::mem::take(&mut self.queue.lane);
        let mut order: Vec<Option<Entry>> = waiting.iter().map(|_| None).collect();
        order.extend(entries.into_iter().map(Some));
        self.shuffle_generation += 1;
        shuffle(
            &mut order,
            self.config.shuffle_seed ^ self.shuffle_generation,
        );
        let mut waiting = waiting.into_iter();
        self.queue.lane = order
            .into_iter()
            .filter_map(|entry| entry.or_else(|| waiting.next()))
            .collect();
    }

    fn move_entry(&mut self, id: EntryId, direction: MoveDirection, changes: &mut Changes) {
        let Some((group, index)) = self.queue.find(id) else {
            return;
        };
        let other = match direction {
            MoveDirection::Up => index - 1,
            MoveDirection::Down => index + 1,
        };
        let items = self.queue.group_mut(group);
        let neighbor = items[other].id;
        let title = items[index].track.title.clone();
        let id_moved = items[index].id;
        items.swap(index, other);
        self.claim(id_moved);
        let offset = match group {
            Group::Picks => 0,
            Group::Lane => self.queue.picks.len(),
            Group::Tail => self.queue.picks.len() + self.queue.lane.len(),
        };
        let undo = self.record(
            UndoLabel::Move {
                title: title.clone(),
            },
            UndoAction::Swap { a: id, b: neighbor },
        );
        changes.load();
        changes.say(
            NoticeKind::Moved {
                title,
                position: (offset + other + 1) as u32,
            },
            undo,
        );
    }

    /// The drag reorder: one move, one Undo record that puts the entry back before the neighbour it had, one notice.
    fn move_entry_to(&mut self, id: EntryId, before: Option<EntryId>, changes: &mut Changes) {
        let Some((group, index, _)) = self.queue.move_target(id, before) else {
            return;
        };
        let items = self.queue.group(group);
        let source = items[index].source();
        let title = items[index].track.title.clone();
        let back = items
            .get(index + 1)
            .filter(|next| next.source() == source)
            .map(|next| next.id);
        let Some((group, dest)) = self.queue.move_before(id, before) else {
            return;
        };
        self.claim(id);
        let position = (self.queue.group_offset(group) + dest + 1) as u32;
        let undo = self.record(
            UndoLabel::Move {
                title: title.clone(),
            },
            UndoAction::MoveBack {
                entry: id,
                before: back,
            },
        );
        changes.load();
        changes.say(NoticeKind::Moved { title, position }, undo);
    }

    fn remove_entry(&mut self, id: EntryId, skip: bool, changes: &mut Changes) {
        let Some((group, index)) = self.queue.find(id) else {
            return;
        };
        let items = self.queue.group_mut(group);
        let prev_neighbor = index.checked_sub(1).map(|previous| items[previous].id);
        let next_neighbor = items.get(index + 1).map(|entry| entry.id);
        let entry = items.remove(index);
        // Previous can put an already played occurrence back in Up next.
        let was_played = self.queue.played.contains(&entry.id);
        let title = entry.track.title.clone();
        let label = if skip {
            UndoLabel::SkipUnavailable {
                title: title.clone(),
            }
        } else {
            UndoLabel::Removal {
                title: title.clone(),
            }
        };
        let undo = self.record(
            label,
            UndoAction::Reinsert {
                entry,
                group,
                prev_neighbor,
                next_neighbor,
                was_last: next_neighbor.is_none(),
                was_played,
            },
        );
        self.refill();
        changes.load();
        changes.say(NoticeKind::Removed { title }, undo);
    }

    fn remove_many(&mut self, entries: Vec<EntryId>, changes: &mut Changes) {
        let count = entries.len() as u32;
        let selected = entries.into_iter().collect();
        let queue = &mut self.queue;
        let action = UndoAction::RestoreSelection {
            picks: RemovedRows::take(&mut queue.picks, &selected, &queue.played),
            lane: RemovedRows::take(&mut queue.lane, &selected, &queue.played),
            tail: RemovedRows::take(&mut queue.tail, &selected, &queue.played),
            lane_source: queue.lane_source.clone(),
        };
        let undo = self.record(UndoLabel::Selection { count }, action);
        // Like Clear, do not repopulate an emptied queue from the round.
        if self.queue.upcoming().next().is_none() {
            self.put_round_away(undo);
        }
        changes.load();
        changes.say(NoticeKind::RemovedMany { count }, undo);
    }

    fn jump(&mut self, id: EntryId, changes: &mut Changes) {
        let Some((group, index)) = self.queue.find(id) else {
            return;
        };
        let (picks, lane, tail) = match group {
            Group::Picks => (
                self.queue.picks.drain(..index).collect::<Vec<_>>(),
                Vec::new(),
                Vec::new(),
            ),
            Group::Lane => (
                std::mem::take(&mut self.queue.picks),
                self.queue.lane.drain(..index).collect(),
                Vec::new(),
            ),
            Group::Tail => (
                std::mem::take(&mut self.queue.picks),
                std::mem::take(&mut self.queue.lane),
                self.queue.tail.drain(..index).collect(),
            ),
        };
        let Some(target) = self.queue.remove(id) else {
            return;
        };
        if let Some(current) = self.queue.current.take() {
            self.history
                .push(current, self.config.history_cap.min(HISTORY_CAP));
        }
        for entry in picks.iter().chain(&lane).chain(&tail) {
            self.history
                .push(entry.clone(), self.config.history_cap.min(HISTORY_CAP));
        }
        // Songs jumped over still belong to their round. Those of a next round that never begins stay out of this one.
        let begins = self.next_round.contains_key(&id);
        if begins {
            self.begin_round();
        }
        for entry in &lane {
            if self.next_round.contains_key(&entry.id) == begins {
                self.round.log(entry);
            }
        }
        if begins || group == Group::Tail {
            self.next_round.clear();
        }
        let label = picks
            .first()
            .or_else(|| lane.first())
            .or_else(|| tail.first())
            .map(|first| UndoLabel::Jump {
                skipped: (picks.len() + lane.len() + tail.len()) as u32,
                first_title: first.track.title.clone(),
            });
        let returned = self.played_among(&[&picks, &lane, &tail]);
        let undo = label.and_then(|label| {
            self.record(
                label,
                UndoAction::RestoreSkipped {
                    picks,
                    lane,
                    tail,
                    returned,
                },
            )
        });
        let title = target.track.title.clone();
        self.start(target, true, changes);
        self.by_hand = Some(id);
        changes.say(NoticeKind::Jumped { title }, undo);
    }

    fn insert_before(
        &mut self,
        tracks: Vec<TrackMeta>,
        before: Option<EntryId>,
        changes: &mut Changes,
    ) {
        // Validation and insertion happen on the same thread. Never turn a stale anchor into an append.
        if before.is_none() {
            self.take_back_next_round();
        }
        let (group, at) = match before {
            Some(id) => self.queue.find(id).expect("validated upcoming entry"),
            None => (Group::Tail, self.queue.tail.len()),
        };
        let origin = match self.queue.group(group).get(at).and_then(Entry::source) {
            Some(source) => Origin::Inserted {
                source: source.clone(),
                group,
                lane_seq: 0,
            },
            None if group == Group::Picks => Origin::Pick,
            None => Origin::Queued,
        };
        let position = (self.queue.group_offset(group) + at + 1) as u32;
        let count = tracks.len() as u32;
        let entries: Vec<_> = tracks
            .into_iter()
            .map(|t| self.new_entry(t, origin.clone()))
            .collect();
        let undo = self.record(
            UndoLabel::Insertion { count },
            UndoAction::RemoveInserted {
                entries: entries.iter().map(|e| e.id).collect(),
            },
        );
        self.queue.group_mut(group).splice(at..at, entries);
        changes.load();
        changes.say(NoticeKind::Inserted { count, position }, undo);
    }

    /// Starts `track` at once. When the first song up next is the same track, that entry is the one that starts.
    fn play_now(&mut self, track: TrackMeta, origin: Origin, changes: &mut Changes) {
        let (previous, playing, position_ms) =
            (self.queue.current.clone(), self.playing, self.position_ms);
        let autos = self.take_autoplay();
        let first = self
            .queue
            .upcoming()
            .next()
            .filter(|entry| entry.track.identity == track.identity)
            .map(|entry| entry.id);
        let place = first.and_then(|id| self.queue.find(id));
        let queued = first.and_then(|id| self.queue.remove(id));
        let taken = queued
            .clone()
            .zip(place)
            .map(|(entry, (group, index))| Box::new((group, index, entry)));
        let entry = queued.unwrap_or_else(|| self.new_entry(track, origin));
        let started = entry.id;
        self.start(entry, true, changes);
        self.by_hand = Some(started);
        if let Some(autos) = autos {
            let count = autos.len() as u32;
            let undo = self.record(
                UndoLabel::AutoplayCleared { count },
                UndoAction::RestoreStart {
                    started,
                    previous,
                    playing,
                    position_ms,
                    autos,
                    taken,
                    source: None,
                },
            );
            changes.say(NoticeKind::AutoplayCleared { count }, undo);
        }
    }

    /// Takes the songs Banana added out of Up next, for a new start. `None` when there are none.
    fn take_autoplay(&mut self) -> Option<RemovedRows> {
        if let Some(songs) = &mut self.apple_aside {
            songs.drop_autoplay();
        }
        let autos: BTreeSet<_> = self
            .queue
            .tail
            .iter()
            .filter(|entry| entry.origin.is_banana())
            .map(|entry| entry.id)
            .collect();
        (!autos.is_empty())
            .then(|| RemovedRows::take(&mut self.queue.tail, &autos, &self.queue.played))
    }

    /// A song Banana added that the listener moved by hand is theirs.
    fn claim(&mut self, id: EntryId) {
        if let Some(entry) = self
            .queue
            .tail
            .iter_mut()
            .find(|entry| entry.id == id && entry.origin.is_banana())
        {
            entry.origin = Origin::Queued;
        }
    }

    fn queue_add_to_end(
        &mut self,
        track: TrackMeta,
        origin: Origin,
        manual: bool,
        changes: &mut Changes,
    ) {
        let entry = self.new_entry(track, origin);
        if manual {
            let title = entry.track.title.clone();
            let undo = self.record(
                UndoLabel::PlayNext {
                    title: title.clone(),
                },
                UndoAction::RemoveInserted {
                    entries: vec![entry.id],
                },
            );
            changes.say(NoticeKind::AddedAtEnd { title }, undo);
        }
        // It plays before the collection starts again, also when the next round waits already.
        self.take_back_next_round();
        self.queue.tail.push(entry);
        changes.load();
    }

    fn clear_queue(&mut self, changes: &mut Changes) {
        self.open_list = None;
        if let Some(songs) = &mut self.apple_aside {
            songs.clear_upcoming();
        }
        let picks = std::mem::take(&mut self.queue.picks);
        let lane = std::mem::take(&mut self.queue.lane);
        let tail = std::mem::take(&mut self.queue.tail);
        let count = (picks.len() + lane.len() + tail.len()) as u32;
        if count == 0 {
            return;
        }
        let returned = self.played_among(&[&picks, &lane, &tail]);
        let undo = self.record(
            UndoLabel::Clear { cleared: count },
            UndoAction::RestoreSkipped {
                picks,
                lane,
                tail,
                returned,
            },
        );
        self.put_round_away(undo);
        changes.load();
        changes.say(NoticeKind::Cleared { count }, undo);
    }
}

impl Session {
    /// A song of a Play next run: the first goes to the front like any pick, each next one right behind the one before it.
    fn queue_pick_run(&mut self, track: TrackMeta, join: bool, changes: &mut Changes) {
        let at = if join {
            self.run_tail
                .and_then(|tail| self.queue.picks.iter().position(|entry| entry.id == tail))
                .map_or(0, |index| index + 1)
        } else {
            0
        };
        let then = self
            .queue
            .waiting()
            .next()
            .map(|entry| entry.track.title.clone());
        let entry = self.new_entry(track, Origin::Pick);
        let (id, title) = (entry.id, entry.track.title.clone());
        let undo = self.record(
            UndoLabel::PlayNext {
                title: title.clone(),
            },
            UndoAction::RemoveInserted { entries: vec![id] },
        );
        self.queue.picks.insert(at, entry);
        self.run_tail = Some(id);
        changes.load();
        changes.say(NoticeKind::Added { title, then }, undo);
    }

    /// A playlist's songs go in together, in playlist order, with one notice and one Undo step. Each is an ordinary
    /// SoundCloud entry of its own link, so it plays, ends and hands over to the next like any other. Next puts them
    /// ahead of the older picks, End at the end of the queue, and Now starts the first and puts the rest up next.
    fn queue_soundcloud_playlist(
        &mut self,
        title: Option<PlainText>,
        songs: Vec<SoundCloudSong>,
        placement: SoundCloudPlacement,
        changes: &mut Changes,
    ) {
        let Some(first) = songs.first().map(|song| song.track.title.clone()) else {
            return;
        };
        let then = self
            .queue
            .waiting()
            .next()
            .map(|entry| entry.track.title.clone());
        let mut entries: Vec<Entry> = songs
            .into_iter()
            .map(|song| {
                self.new_entry(
                    song.track,
                    Origin::SoundCloud {
                        thumbnail_url: song.thumbnail_url,
                        sound_url: None,
                        queued: placement == SoundCloudPlacement::End,
                    },
                )
            })
            .collect();
        let title = title.unwrap_or(first);
        if placement == SoundCloudPlacement::Now {
            // A new start like any other: the songs Autoplay picked leave, and one Undo step puts everything back.
            let (previous, playing, position_ms) =
                (self.queue.current.clone(), self.playing, self.position_ms);
            let autos = self.take_autoplay();
            let current = entries.remove(0);
            let started = current.id;
            let rest = entries.iter().map(|entry| entry.id).collect();
            for (at, entry) in entries.into_iter().enumerate() {
                self.queue.picks.insert(at, entry);
            }
            self.start(current, true, changes);
            if let Some(autos) = autos {
                let count = autos.len() as u32;
                let undo = self.record(
                    UndoLabel::AutoplayCleared { count },
                    UndoAction::RestoreStart {
                        started,
                        previous,
                        playing,
                        position_ms,
                        autos,
                        taken: None,
                        source: Some(Box::new(UndoAction::RemoveInserted { entries: rest })),
                    },
                );
                changes.say(NoticeKind::AutoplayCleared { count }, undo);
            }
            return;
        }
        let undo = self.record(
            UndoLabel::PlayNext {
                title: title.clone(),
            },
            UndoAction::RemoveInserted {
                entries: entries.iter().map(|entry| entry.id).collect(),
            },
        );
        if placement == SoundCloudPlacement::End {
            // The absolute end: a round of Repeat all that waits already comes after these songs.
            self.take_back_next_round();
            self.queue.tail.append(&mut entries);
            changes.say(NoticeKind::AddedAtEnd { title }, undo);
        } else {
            for (at, entry) in entries.into_iter().enumerate() {
                self.queue.picks.insert(at, entry);
            }
            changes.say(NoticeKind::Added { title, then }, undo);
        }
        changes.load();
    }

    fn queue_pick(&mut self, track: TrackMeta, origin: Origin, changes: &mut Changes) {
        let then = self
            .queue
            .waiting()
            .next()
            .map(|entry| entry.track.title.clone());
        let entry = self.new_entry(track, origin);
        let title = entry.track.title.clone();
        let undo = self.record(
            UndoLabel::PlayNext {
                title: title.clone(),
            },
            UndoAction::RemoveInserted {
                entries: vec![entry.id],
            },
        );
        self.queue.picks.insert(0, entry);
        changes.load();
        changes.say(NoticeKind::Added { title, then }, undo);
    }

    pub fn current_unavailable(&self) -> bool {
        self.queue
            .current
            .as_ref()
            .is_some_and(|entry| self.unavailable.contains_key(&entry.track.identity))
    }

    /// Whether a song plays or is on its way to: a streamed one counts from Play on, before it is heard and before
    /// [`Session::snapshot`] calls it playing.
    pub fn wants_to_play(&self) -> bool {
        self.account == AccountState::Active && self.playing && self.queue.current.is_some()
    }

    fn current_is_external(&self) -> bool {
        self.queue
            .current
            .as_ref()
            .is_some_and(|entry| plays_externally(&entry.track.identity))
    }

    fn current_is_apple(&self) -> bool {
        self.queue
            .current
            .as_ref()
            .is_some_and(|entry| matches!(entry.track.identity, TrackIdentity::Catalog(_)))
    }

    fn current_is_soundcloud(&self) -> bool {
        self.queue
            .current
            .as_ref()
            .is_some_and(|entry| matches!(entry.track.identity, TrackIdentity::SoundCloud(_)))
    }

    fn start(&mut self, entry: Entry, playing: bool, changes: &mut Changes) {
        if self.next_round.contains_key(&entry.id) {
            self.begin_round();
            self.next_round.clear();
        }
        self.round.log(&entry);
        self.play_entry(entry, playing, changes);
    }

    /// Makes `entry` the current one without counting it for Repeat all.
    fn play_entry(&mut self, entry: Entry, playing: bool, changes: &mut Changes) {
        let id = entry.id;
        // Its player finds out whether it plays, so a song that failed before, or that the catalog warned about, gets a try.
        let warned = self.unavailable.remove(&entry.track.identity);
        self.foretold_missing = warned == Some(UnavailableReason::NotInStorefront);
        self.queue.passed.remove(&id);
        // Its mark is gone from every row of the song, so a row that was passed over would look like one that waits.
        self.drop_passed(&entry.track.identity);
        self.by_hand = None;
        if let Some(old) = self.queue.current.replace(entry) {
            self.history
                .push(old, self.config.history_cap.min(HISTORY_CAP));
        }
        self.history.remove(id);
        self.queue.played.insert(id);
        // It plays again, so an earlier step must not put it back.
        for step in &mut self.undo {
            step.action.played_now(id);
        }
        self.position_ms = 0;
        self.seek_preview = None;
        self.ended = false;
        self.awaiting_handoff = false;
        self.replaying_current = false;
        self.playing = playing;
        self.external_started = false;
        self.apple_started = false;
        self.sound_held = None;
        self.ever_advanced = true;
        self.refill();
        changes.load();
    }

    /// The song about to play is the first of the round that waited in the lane.
    fn begin_round(&mut self) {
        self.round = Round {
            shuffled: self.shuffle,
            ..Round::default()
        };
    }

    /// Takes a next round that has not begun out of the lane again, before something goes in front of it or Repeat all goes
    /// off. Its songs that the listener removed meanwhile do not come back.
    fn take_back_next_round(&mut self) {
        let waiting = std::mem::take(&mut self.next_round);
        if waiting.is_empty() {
            return;
        }
        let mut kept: BTreeSet<EntryId> = BTreeSet::new();
        self.queue.lane.retain(|entry| {
            let song = waiting.get(&entry.id);
            kept.extend(song);
            song.is_none()
        });
        self.round.retain(|id| kept.contains(&id));
    }

    /// The queue was emptied on purpose: Repeat all has nothing to play again, unless Undo brings the songs back.
    fn put_round_away(&mut self, undo: Option<UndoToken>) {
        let next_round = std::mem::take(&mut self.next_round);
        let round = std::mem::take(&mut self.round);
        self.round.shuffled = self.shuffle;
        self.keep_round(undo, round, next_round);
    }

    fn keep_round(
        &mut self,
        undo: Option<UndoToken>,
        round: Round,
        next_round: BTreeMap<EntryId, EntryId>,
    ) {
        let steps = &self.undo;
        self.replaced_rounds
            .retain(|(token, ..)| steps.iter().any(|step| step.token == *token));
        self.replaced_rounds
            .extend(undo.map(|token| (token, round, next_round)));
    }

    fn refill(&mut self) {
        // The Add to queue tail plays before a repeated collection restarts: never refill while it still holds songs.
        let passed = |entry: &Entry| self.queue.passed.contains(&entry.id);
        if self.repeat != RepeatMode::All
            || !self.queue.lane.iter().all(passed)
            || !self.queue.tail.iter().all(passed)
        {
            return;
        }
        self.take_back_next_round();
        if self.round.songs.is_empty() {
            return;
        }
        self.shuffle_generation += 1;
        let mut songs = self.round.songs.clone();
        if self.round.shuffled {
            songs[self.round.ahead..].sort_by_key(Entry::lane_seq);
        }
        let mut lane = Vec::with_capacity(songs.len());
        for song in songs {
            let entry = self.new_entry(song.track, song.origin);
            // The page's rows still list the id from before Apple moved the song, in every round.
            if let Some(from) = self.moved_from.get(&song.id).cloned() {
                self.remember_moved_from(entry.id, &from);
            }
            self.next_round.insert(entry.id, song.id);
            lane.push(entry);
        }
        if self.shuffle {
            shuffle(
                &mut lane,
                self.config.shuffle_seed ^ self.shuffle_generation,
            );
        }
        // Songs that could not play keep their row in front of the new round.
        self.queue.lane.append(&mut lane);
    }

    fn advance(&mut self, changes: &mut Changes) {
        self.refill();
        let id = self.queue.waiting().next().map(|entry| entry.id);
        if let Some(entry) = id.and_then(|id| self.queue.remove(id)) {
            self.start(entry, true, changes);
        } else {
            self.awaiting_handoff = false;
            self.replaying_current = false;
            self.playing = false;
            self.external_started = false;
            self.apple_started = false;
            self.sound_held = None;
            changes.load();
            changes.say(NoticeKind::EndOfQueue, None);
        }
    }

    fn previous(&mut self, changes: &mut Changes) {
        if self.position_ms > self.config.restart_threshold_ms || self.history.is_empty() {
            self.seek(0, changes);
            return;
        }
        if let Some(previous) = self.history.pop() {
            self.queue.remove(previous.id);
            if let Some(displaced) = self.queue.current.take().filter(|_| !self.ended) {
                self.queue.group_mut(displaced.group()).insert(0, displaced);
            }
            // Its round has it already, and a song of an earlier round or another collection must not join this one.
            let id = previous.id;
            self.play_entry(previous, self.playing, changes);
            self.by_hand = Some(id);
        }
    }

    fn clamp_position(&self, position_ms: u32) -> u32 {
        self.queue
            .current
            .as_ref()
            .and_then(|entry| entry.track.duration_ms)
            .map_or(position_ms, |duration| duration.min(position_ms))
    }

    fn seek(&mut self, position_ms: u32, changes: &mut Changes) {
        if self.queue.current.is_some() {
            let position_ms = self.clamp_position(position_ms);
            self.position_ms = position_ms;
            self.crossfade = None;
            self.seek_preview = None;
            self.ended = false;
            self.awaiting_handoff = false;
            self.replaying_current = false;
            changes.state = true;
            changes.players.push(PlayerCommand::Seek { position_ms });
        }
    }

    fn toggle_play(&mut self, changes: &mut Changes) {
        if self.queue.current.is_none() {
            if self.queue.waiting().next().is_some() {
                self.advance(changes);
            }
            return;
        }
        if self.ended {
            self.seek(0, changes);
        }
        self.playing = !self.playing;
        self.external_started = false;
        self.apple_started = false;
        self.sound_held = None;
        changes.state = true;
        if self.playing
            && let Some(current) = &self.queue.current
        {
            self.by_hand = Some(current.id);
            // Play on a song that failed tries it again, also from a media key. The window carries the play.
            if self.unavailable.remove(&current.track.identity).is_some() {
                self.slot_status.remove(&current.id);
                changes.load();
                return;
            }
        }
        changes.players.push(if self.playing {
            PlayerCommand::Play
        } else {
            PlayerCommand::Pause
        });
    }

    /// The songs in `groups` that have played and are upcoming again, for an Undo step to put back.
    fn played_among(&self, groups: &[&[Entry]]) -> BTreeSet<EntryId> {
        (groups.iter().copied().flatten())
            .map(|entry| entry.id)
            .filter(|id| self.queue.played.contains(id))
            .collect()
    }

    fn record(&mut self, label: UndoLabel, action: UndoAction) -> Option<UndoToken> {
        let limit = self.config.undo_depth.min(UNDO_DEPTH);
        if limit == 0 {
            return None;
        }
        self.last_undo += 1;
        let token = UndoToken(self.last_undo);
        if self.undo.len() == limit {
            self.evicted_through = self.undo.remove(0).token.0;
        }
        self.undo.push(UndoStep {
            token,
            label,
            action,
        });
        Some(token)
    }

    fn undo(&mut self, scope: UndoScope, changes: &mut Changes) {
        if let UndoScope::Notice(token) = scope {
            let matching = self.undo.iter().find(|step| step.token == token);
            let why = match matching {
                Some(step) if self.undo.last().is_some_and(|last| last.token == token) => {
                    step.action.would_change(&self.queue)
                }
                Some(_) => Some(UndoUnavailable::Superseded),
                None if token.0 != 0 && token.0 <= self.evicted_through => {
                    Some(UndoUnavailable::Evicted)
                }
                None => Some(UndoUnavailable::NoEffect),
            };
            if let Some(why) = why {
                changes.say(
                    NoticeKind::UndoUnavailable {
                        why,
                        title: matching.map(|step| step.label.title()),
                    },
                    None,
                );
                return;
            }
        } else {
            while self
                .undo
                .last()
                .is_some_and(|step| step.action.would_change(&self.queue).is_some())
            {
                self.undo.pop();
                changes.state = true;
            }
        }

        let Some(step) = self.undo.pop() else {
            changes.say(NoticeKind::NothingToUndo, None);
            return;
        };
        self.open_list.take_if(|open| open.undo == Some(step.token));
        if let Some(at) = self
            .replaced_rounds
            .iter()
            .position(|(token, ..)| *token == step.token)
        {
            let (_, mut round, next_round) = self.replaced_rounds.remove(at);
            self.take_back_next_round();
            if !matches!(
                step.action,
                UndoAction::RestoreSource { .. }
                    | UndoAction::RestoreStart {
                        source: Some(_),
                        ..
                    }
            ) {
                // Back from a cleared queue: what has played since still belongs to the round.
                for entry in &self.round.songs {
                    round.log(entry);
                }
            }
            self.round = round;
            self.next_round = next_round;
        } else if step
            .action
            .puts_back()
            .iter()
            .any(|id| !self.next_round.contains_key(id))
        {
            // The song belongs to this round, or plays before the next one.
            self.take_back_next_round();
        }
        let position = match step.action {
            UndoAction::RestoreStart {
                previous,
                playing,
                position_ms,
                autos,
                taken,
                source,
                ..
            } => {
                if let Some(source) = source {
                    source.apply(&mut self.queue);
                }
                // The songs added for the song being left go too.
                self.queue.tail.retain(|entry| !entry.origin.is_banana());
                // Without a song to go back to, the taken one stays current.
                if previous.is_some()
                    && let Some(taken) = taken
                {
                    let (group, index, entry) = *taken;
                    self.queue.played.remove(&entry.id);
                    let items = self.queue.group_mut(group);
                    items.insert(index.min(items.len()), entry);
                }
                autos.restore(&mut self.queue.tail);
                if let Some(previous) = previous {
                    // Taken first, so the song being left does not go into history.
                    self.queue.current = None;
                    // Previous can have put it back in Up next since.
                    self.queue.remove(previous.id);
                    self.start(previous, playing, changes);
                    self.position_ms = position_ms;
                }
                None
            }
            action => action.apply(&mut self.queue),
        };
        self.refill();

        changes.load();
        changes.say(
            NoticeKind::UndoApplied {
                label: step.label,
                current_title: self
                    .queue
                    .current
                    .as_ref()
                    .map(|entry| entry.track.title.clone()),
                position,
            },
            None,
        );
    }

    fn availability(&self, entry: &Entry) -> Availability {
        if let Some(&reason) = self.unavailable.get(&entry.track.identity) {
            return Availability::Unavailable { reason };
        }
        if plays_externally(&entry.track.identity) && !self.current_is(entry.id) {
            return Availability::Queued;
        }
        match self.slot_status.get(&entry.id) {
            Some(status) if status.confirmed => Availability::Confirmed,
            Some(_) => Availability::Checking,
            None => Availability::Queued,
        }
    }

    fn build_window(&mut self) -> PlayerWindow {
        self.window_rev += 1;
        let rev = WindowRev(self.window_rev);
        let current = self.queue.current.as_ref();
        let mut upcoming = self.queue.waiting().filter(|_| !self.held);
        let next = [upcoming.next(), upcoming.next()];
        let entries: Vec<_> = current
            .into_iter()
            .chain(next.into_iter().flatten())
            .cloned()
            .collect();
        self.slot_status
            .retain(|id, _| entries.iter().any(|entry| entry.id == *id));
        for entry in &entries {
            self.slot_status.entry(entry.id).or_insert(SlotStatus {
                entered_at: rev,
                confirmed: false,
            });
        }
        if self.windows.len() == 2 {
            self.windows.pop_front();
        }
        self.windows.push_back(entries);
        let slot = |entry: &Entry| WindowSlot {
            entry: entry.id,
            track: entry.track.clone(),
        };
        PlayerWindow {
            rev,
            current: current.map(slot),
            next: next.map(|entry| entry.map(slot)),
            playing: self.playing,
            position_ms: self.position_ms,
        }
    }

    fn retry(&mut self, id: EntryId, changes: &mut Changes) {
        if let Some(identity) = self.entry(id).map(|entry| entry.track.identity.clone()) {
            let failed = self.unavailable.remove(&identity).is_some();
            let rows: Vec<EntryId> = self
                .queue
                .current
                .iter()
                .chain(self.queue.upcoming())
                .filter(|entry| entry.track.identity == identity)
                .map(|entry| entry.id)
                .collect();
            for row in rows {
                self.slot_status.remove(&row);
                self.queue.passed.remove(&row);
            }
            if self.current_is(id) {
                self.by_hand = Some(id);
                // The failure stopped the music, so another try starts it. The window carries the play.
                if failed && !self.playing {
                    self.playing = true;
                    self.external_started = false;
                    self.apple_started = false;
                    self.sound_held = None;
                    changes.state = true;
                }
            }
            changes.load();
        }
    }

    /// Every row of the song takes its new id and is checked again. Its title, artist and library id stay the listener's.
    fn song_moved(&mut self, from: &TrackIdentity, to: &TrackIdentity, changes: &mut Changes) {
        let is_current =
            (self.queue.current.as_ref()).is_some_and(|current| current.track.identity == *from);
        // It plays after all: another id would only load it again.
        if from == to || is_current && self.apple_started {
            return;
        }
        let queue = &mut self.queue;
        let mut moved = Vec::new();
        for entry in (queue.current.iter_mut())
            .chain(&mut queue.picks)
            .chain(&mut queue.lane)
            .chain(&mut queue.tail)
            .filter(|entry| entry.track.identity == *from)
        {
            entry.track.identity = to.clone();
            moved.push(entry.id);
        }
        for id in &moved {
            self.slot_status.remove(id);
            self.queue.passed.remove(id);
        }
        let played_moved = self.history.edit(|played| {
            let mut ids = Vec::new();
            for entry in played {
                if entry.track.identity == *from {
                    entry.track.identity = to.clone();
                    ids.push(entry.id);
                }
            }
            ids
        });
        // A song of this round can be gone from the history already. The next round still takes the old id from it.
        let mut in_round = Vec::new();
        for entry in &mut self.round.songs {
            if entry.track.identity == *from {
                entry.track.identity = to.clone();
                in_round.push(entry.id);
            }
        }
        for id in moved.iter().chain(&played_moved).chain(&in_round) {
            self.remember_moved_from(*id, from);
        }
        self.unavailable.remove(from);
        if is_current {
            self.foretold_missing = false;
        }
        if !moved.is_empty() {
            changes.load();
        }
    }

    /// The first id is the one the page's rows list, also when Apple moves the song a second time. Entries that left keep
    /// theirs, so an Undo that brings them back finds it. The oldest go past the limit.
    fn remember_moved_from(&mut self, id: EntryId, from: &TrackIdentity) {
        self.moved_from.entry(id).or_insert_with(|| from.clone());
        while self.moved_from.len() > MOVED_FROM_CAP {
            self.moved_from.pop_first();
        }
    }

    fn current_is(&self, entry: EntryId) -> bool {
        self.queue
            .current
            .as_ref()
            .is_some_and(|current| current.id == entry)
    }

    fn player(&mut self, report: PlayerReport, changes: &mut Changes) {
        if let PlayerReport::Started { entry } | PlayerReport::Ended { entry } = &report
            && self.current_is(*entry)
        {
            self.fails_in_a_row = 0;
            self.previews_in_a_row = 0;
            self.by_hand = None;
        }
        match report {
            PlayerReport::Ready => changes.load(),
            PlayerReport::Accepted { rev, entry } => {
                if let Some(status) = self.slot_status.get_mut(&entry) {
                    if rev >= status.entered_at && rev.0 <= self.window_rev && !status.confirmed {
                        status.confirmed = true;
                        changes.state = true;
                    }
                }
            }
            PlayerReport::Rejected { rev, entry, reason } => {
                if self
                    .slot_status
                    .get(&entry)
                    .is_some_and(|status| rev >= status.entered_at && rev.0 <= self.window_rev)
                {
                    // Banana's own player refuses the song whose turn it is in the same way as the ones after it.
                    if self.current_is(entry) && !self.current_is_apple() {
                        self.failed_at_turn(entry, reason, changes);
                    } else {
                        self.reject(entry, reason, changes);
                    }
                }
            }
            PlayerReport::Failed { entry, reason } if self.current_is(entry) => {
                // The catalog said before its turn that the storefront does not have the song. A failure without a reason
                // of its own does not take that away.
                let reason = if self.foretold_missing && reason == UnavailableReason::Unknown {
                    UnavailableReason::NotInStorefront
                } else {
                    reason
                };
                self.failed_at_turn(entry, reason, changes);
            }
            PlayerReport::Crossfade { entry, duration_ms } => {
                if duration_ms > 0 {
                    self.crossfade = Some((entry, duration_ms));
                } else if self.crossfade.is_some_and(|(fading, _)| fading == entry) {
                    self.crossfade = None;
                } else {
                    return;
                }
                changes.state = self.current_is(entry);
            }
            PlayerReport::Started { entry }
                if self.current_is(entry) && self.current_is_external() =>
            {
                self.external_started = self.playing;
                // The SoundCloud widget says play up to a second or more before its sound moves (measured 1.4 s on
                // 24 Dec 2026). Its clock waits for the first position after this one.
                self.sound_held = self.current_is_soundcloud().then_some(self.position_ms);
                changes.state = true;
            }
            PlayerReport::Started { entry }
                if self.current_is(entry) && self.current_is_apple() =>
            {
                // A new start: whatever held the sound before is over, and the engine says again if it waits.
                if self.sound_held.take().is_some() {
                    changes.state = true;
                }
                // It plays, so a late word of the catalog that it can't was wrong.
                if let Some(current) = &self.queue.current
                    && self.unavailable.remove(&current.track.identity).is_some()
                {
                    changes.state = true;
                }
                let confirmed = self.playing && !self.apple_started;
                self.apple_started = self.playing;
                if confirmed {
                    changes.state = true;
                }
            }
            PlayerReport::Loading { entry }
                if self.current_is(entry) && self.current_is_apple() =>
            {
                changes.state |= std::mem::take(&mut self.apple_started);
                self.sound_held = None;
            }
            PlayerReport::Loading { entry }
                if self.current_is(entry) && self.current_is_external() =>
            {
                changes.state |= std::mem::take(&mut self.external_started);
                self.sound_held = None;
            }
            PlayerReport::Duration { entry, duration_ms }
                if self.current_is(entry) && self.current_is_external() =>
            {
                if let Some(current) = &mut self.queue.current {
                    current.track.duration_ms = Some(duration_ms);
                }
                self.position_ms = self.clamp_position(self.position_ms);
                changes.state = true;
            }
            // A playlist entry shows the sound playing now and credits its
            // uploader. The playlist title moves to the album line once.
            PlayerReport::Sound {
                entry,
                title,
                uploader,
                permalink,
            } if self.current_is(entry) => {
                if let Some(current) = &mut self.queue.current
                    && matches!(&current.track.identity, TrackIdentity::SoundCloud(link) if link.is_playlist())
                    && let Origin::SoundCloud { sound_url, .. } = &mut current.origin
                {
                    if current.track.album.is_none() {
                        current.track.album = Some(current.track.title.clone());
                    }
                    current.track.title = title;
                    current.track.artist = uploader;
                    *sound_url = permalink;
                    changes.state = true;
                }
            }
            PlayerReport::Started { entry } if !self.replaying_current => {
                self.started(entry, changes)
            }
            PlayerReport::Position { entry, position_ms } if self.current_is(entry) => {
                self.replaying_current = false;
                self.position_ms = self.clamp_position(position_ms);
                changes.position = self.seek_preview.is_none();
                // A SoundCloud song's sound moved (a seek counts too): its clock goes on from here.
                if self.current_is_soundcloud()
                    && self.sound_held.is_some_and(|from| position_ms != from)
                {
                    self.sound_held = None;
                    changes.state = true;
                }
            }
            PlayerReport::Held { entry, held }
                if self.current_is(entry) && self.current_is_apple() =>
            {
                let was = self.sound_held.is_some();
                self.sound_held = held.then_some(self.position_ms);
                changes.state |= was != held;
            }
            // Only Apple's player pauses by itself. The others answer a Pause, and Play was pressed since.
            PlayerReport::Paused { entry, .. }
                if self.current_is(entry) && self.playing && !self.current_is_apple() => {}
            PlayerReport::Paused { entry, position_ms }
            | PlayerReport::PausedElsewhere { entry, position_ms }
                if self.current_is(entry) =>
            {
                self.position_ms = self.clamp_position(position_ms);
                self.playing = false;
                self.external_started = false;
                self.apple_started = false;
                self.sound_held = None;
                changes.state = true;
            }
            PlayerReport::Ended { entry } if self.current_is(entry) => self.ended(changes),
            _ => {}
        }
    }

    fn engine_restarted(&mut self, changes: &mut Changes) {
        self.playing = false;
        self.external_started = false;
        self.apple_started = false;
        self.sound_held = None;
        self.seek_preview = None;
        self.awaiting_handoff = false;
        self.replaying_current = false;
        self.crossfade = None;
        self.slot_status.clear();
        self.windows.clear();
        match self.account {
            AccountState::Active => {
                changes.load();
                changes.say(NoticeKind::PlayerRestarted, None);
            }
            AccountState::Suspended => self.pending_restart_notice = true,
            AccountState::SignedOut => {}
        }
    }

    /// The current song can't play. When that is about this song alone and its turn came by itself, the next one starts and
    /// this one keeps its marked row in Up next. A song the listener started, Repeat one and the last song stay where they are.
    fn failed_at_turn(&mut self, id: EntryId, reason: UnavailableReason, changes: &mut Changes) {
        // Held for Listen together, the queue stands still here too, as at a song's end.
        let goes_on = !self.held
            && self.playing
            && self.by_hand != Some(id)
            && self.repeat != RepeatMode::One
            && reason.is_of_the_song()
            && self.queue.waiting().next().is_some();
        self.reject(id, reason, changes);
        if !goes_on {
            return;
        }
        let (count, max) = if reason == UnavailableReason::SoundCloudPreview {
            (&mut self.previews_in_a_row, MAX_PREVIEWS_IN_A_ROW)
        } else {
            (&mut self.fails_in_a_row, MAX_FAILS_IN_A_ROW)
        };
        *count += 1;
        if *count >= max {
            *count = 0;
            return;
        }
        let Some(entry) = self.queue.current.take() else {
            return;
        };
        let title = entry.track.title.clone();
        self.pass_over(entry);
        self.advance(changes);
        changes.say(NoticeKind::PassedOver { title, reason }, None);
    }

    /// Keeps the song in Up next without another turn. One row for each song is enough, however often it comes round.
    fn pass_over(&mut self, entry: Entry) {
        self.drop_passed(&entry.track.identity);
        self.queue.pass_over(entry);
    }

    /// Takes the rows of a song that were passed over out of Up next.
    fn drop_passed(&mut self, identity: &TrackIdentity) {
        let rows: Vec<EntryId> = self
            .queue
            .upcoming()
            .filter(|item| self.queue.passed.contains(&item.id) && item.track.identity == *identity)
            .map(|item| item.id)
            .collect();
        for id in rows {
            self.queue.remove(id);
            self.queue.passed.remove(&id);
        }
    }

    fn reject(&mut self, id: EntryId, reason: UnavailableReason, changes: &mut Changes) {
        if let Some(identity) = self.entry(id).map(|entry| entry.track.identity.clone()) {
            self.unavailable.insert(identity, reason);
            if self.current_is(id) {
                self.playing = false;
                self.external_started = false;
                self.apple_started = false;
                self.sound_held = None;
            }
            changes.state = true;
        }
    }

    /// The song whose turn comes before the upcoming song `id`, when the player has refused it for a reason of its own.
    fn refused_before(&self, id: EntryId) -> Option<(EntryId, UnavailableReason)> {
        self.queue.find(id)?;
        let next = self.queue.waiting().next().filter(|next| next.id != id)?;
        let reason = *self.unavailable.get(&next.track.identity)?;
        reason.is_of_the_song().then_some((next.id, reason))
    }

    fn started(&mut self, id: EntryId, changes: &mut Changes) {
        if self.current_is(id) {
            return;
        }
        // An occurrence that was already current and has been left (Next, Previous, Jump) is not a
        // handoff: the device plays out audio it was handed before a pause, so its Started report can
        // arrive after the command that replaced it. Only an occurrence still in the queue, or one that
        // never became current, can be one the engine moved on to.
        if self.queue.played.contains(&id) && self.queue.find(id).is_none() {
            return;
        }
        let planned = self.queue.waiting().next().map(|entry| entry.id);
        // The engine may have buffered an earlier order. Hand control back
        // to the queue if it would skip over the widget handoff.
        if planned != Some(id)
            && self
                .queue
                .waiting()
                .take(2)
                .any(|entry| plays_externally(&entry.track.identity))
        {
            return;
        }
        // Banana's own player goes past a file it could not open, so that song's turn is over without a report.
        let mut passed = None;
        while let Some((next, reason)) = self.refused_before(id) {
            let Some(entry) = self.queue.remove(next) else {
                break;
            };
            if self.next_round.contains_key(&next) {
                self.begin_round();
                self.next_round.clear();
            }
            self.round.log(&entry);
            passed = Some((entry.track.title.clone(), reason));
            self.pass_over(entry);
        }
        let title = if let Some(entry) = self.queue.remove(id) {
            let title = entry.track.title.clone();
            self.start(entry, true, changes);
            title
        } else {
            // The engine had it ready when it left the queue: removed, or part of a next round that was taken back. It plays,
            // but Repeat all does not count it, because the round has its own entry for every song that still belongs to it.
            let mut handed = self.windows.iter().rev().flatten();
            let Some(entry) = handed.find(|entry| entry.id == id).cloned() else {
                return;
            };
            let title = entry.track.title.clone();
            self.play_entry(entry, true, changes);
            title
        };
        if let Some((title, reason)) = passed {
            changes.say(NoticeKind::PassedOver { title, reason }, None);
        } else if planned != Some(id) {
            changes.say(NoticeKind::PlaybackCorrected { now_title: title }, None);
        }
    }

    fn ended(&mut self, changes: &mut Changes) {
        self.external_started = false;
        self.apple_started = false;
        self.sound_held = None;
        self.ended = true;
        self.seek_preview = None;
        if let Some(duration) = self
            .queue
            .current
            .as_ref()
            .and_then(|entry| entry.track.duration_ms)
        {
            self.position_ms = duration;
        }
        // Held for Listen together: the song stops at its end and the queue stays where it is.
        if self.held {
            self.playing = false;
            changes.state = true;
            return;
        }
        if self.repeat == RepeatMode::One {
            // Invalidates a Started report already queued for the old handoff.
            // The seek to the reloaded occurrence acknowledges the replay.
            changes.load();
            self.seek(0, changes);
            self.replaying_current = true;
            changes.players.push(PlayerCommand::Play);
        } else if self.queue.waiting().next().is_some()
            || self
                .windows
                .iter()
                .flatten()
                .any(|entry| !self.queue.played.contains(&entry.id))
        {
            // Give a buffered Started report precedence over the planned next occurrence.
            self.awaiting_handoff = true;
            changes.state = true;
        } else {
            self.advance(changes);
        }
    }

    fn account(&mut self, event: AccountEvent, changes: &mut Changes) {
        match event {
            AccountEvent::Suspended if self.account == AccountState::Active => {
                self.account = AccountState::Suspended;
                self.playing = false;
                self.external_started = false;
                self.apple_started = false;
                self.sound_held = None;
                self.seek_preview = None;
                self.awaiting_handoff = false;
                self.replaying_current = false;
                changes.state = true;
                changes.players.push(PlayerCommand::Pause);
                changes.say(NoticeKind::AccountSuspended, None);
            }
            AccountEvent::Suspended => {}
            AccountEvent::Reauthorized {
                result: AccountMatch::Confirmed,
            } if self.account == AccountState::Active => {}
            AccountEvent::Reauthorized { result } => {
                if self.account == AccountState::SignedOut || result == AccountMatch::Confirmed {
                    self.account = AccountState::Active;
                    self.playing = false;
                    self.external_started = false;
                    self.apple_started = false;
                    self.sound_held = None;
                    changes.load();
                    if std::mem::take(&mut self.pending_restart_notice) {
                        changes.say(NoticeKind::PlayerRestarted, None);
                    }
                } else {
                    let reason = if result == AccountMatch::Different {
                        WipeReason::AccountChanged
                    } else {
                        WipeReason::AccountUnmatched
                    };
                    self.wipe(reason, changes);
                    self.account = AccountState::Active;
                }
            }
            AccountEvent::SignedOut => self.wipe(WipeReason::SignOut, changes),
            _ if self.account != AccountState::Active => {}
            AccountEvent::AppleExpired => self.set_apple_aside(changes),
            AccountEvent::AppleConfirmed => self.restore_apple(changes),
            AccountEvent::AppleRemoved { reason } => self.remove_apple(reason, changes),
        }
    }

    fn wipe(&mut self, reason: WipeReason, changes: &mut Changes) {
        changes.players.push(PlayerCommand::Pause);
        self.wipe_account_state(reason);
        changes.state = true;
        changes.players.push(PlayerCommand::ResetSession);
        changes.wiped = Some(reason);
        changes.say(NoticeKind::AccountCleared { reason }, None);
    }
}

impl AccountScoped for Session {
    fn wipe_account_state(&mut self, _reason: WipeReason) {
        // The new allocator reserves IDs already issued to other accounts.
        let empty = Self {
            id_base: self.last_id,
            last_id: self.last_id,
            rev: self.rev,
            state_rev: self.state_rev,
            window_rev: self.window_rev,
            last_prompt: self.last_prompt,
            last_undo: self.last_undo,
            ..Self::new(self.config.clone())
        };
        *self = empty;
    }
}

pub fn run_loop(
    mut session: Session,
    rx: std::sync::mpsc::Receiver<Input>,
    mut sink: impl FnMut(Effect),
) {
    for input in rx {
        for effect in session.handle(input) {
            sink(effect);
        }
    }
}

#[cfg(test)]
mod tests;
