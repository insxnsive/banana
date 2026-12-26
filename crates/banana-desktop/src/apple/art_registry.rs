//! Which cover belongs to which Apple item, kept apart from the pages and queues that show it.
//!
//! * An [`ArtItem`] is the identity: the account epoch, the storefront, the namespace, the kind, Apple's own id and the role
//!   of the picture. Never a title, an ISRC, a playlist position or a page's handle.
//! * An asset is one checked image address under its canonical source key (the key [`MemoryArt`] stores it under). Songs of
//!   one album share it, so it is downloaded and leased once.
//! * An [`ArtBinding`] is what may leave the worker: an opaque token, a revision that rises when Apple names another image,
//!   a state and, while the bytes are held, the `/art/` path.
//!
//! A record outlives its bytes: a cover pushed out of memory is found again from here. Records nobody leases are bounded by
//! [`MAX_COLD_RECORDS`] and [`MAX_COLD_BYTES`]. Everything goes with the account. Addresses, ids and tokens never appear in
//! a `Debug` text or a log line; [`ArtCounters`] only counts.

use crate::art::{Held, MemoryArt, SMALL_COVER_SUFFIX};
use banana_apple::protocol::ArtworkUrl;
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::hash::BuildHasher;
use std::sync::Arc;
use std::time::Duration;

/// The most records kept that no queue entry or page leases.
pub(crate) const MAX_COLD_RECORDS: usize = 4096;
/// The most metadata bytes those records may hold.
pub(crate) const MAX_COLD_BYTES: usize = 4 * 1024 * 1024;
/// The most items pages may demand at once. Past it a demand is refused with a time to ask again.
pub(crate) const MAX_LIVE_DEMAND: usize = 512;
/// The most additions and removals in one demand batch.
pub(crate) const MAX_DEMAND_BATCH: usize = 64;
/// The most state updates one read returns.
pub(crate) const MAX_STATE_UPDATES: usize = 64;
/// The playing song and the first 25 after it keep their covers leased.
pub(crate) const MAX_QUEUE_LEASES: usize = 26;
/// The sides tried, in order, for a cover somebody demands: a smaller one only when the one before was too big.
pub(crate) const COVER_EDGES: [u16; 3] = [300, 200, 160];
/// How many times a failed download is tried again by itself.
pub(crate) const MAX_ART_RETRIES: u8 = 2;
/// How long an image that kept failing, or kept going missing, rests before it is asked for again.
pub(crate) const ART_COOLDOWN: Duration = Duration::from_secs(30);
/// How long the page waits before it repeats a demand that found no room.
pub(crate) const DEMAND_RETRY_AFTER: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ArtNamespace {
    Catalog,
    Library,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ArtResource {
    Song,
    Album,
    Playlist,
    Artist,
    Station,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ArtRole {
    Cover,
    Portrait,
    Banner,
    Logo,
}

/// The identity of one picture of one Apple item.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ArtItem {
    pub(crate) epoch: u64,
    /// The storefront of a catalog id. A library id belongs to the account, so it has none.
    pub(crate) storefront: Option<String>,
    pub(crate) namespace: ArtNamespace,
    pub(crate) resource: ArtResource,
    pub(crate) id: String,
    pub(crate) role: ArtRole,
}

/// The opaque name of a record for this session.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ArtToken([u8; 16]);

impl ArtToken {
    pub(crate) fn from_bytes(raw: [u8; 16]) -> Self {
        Self(raw)
    }

    pub(crate) fn bytes(self) -> [u8; 16] {
        self.0
    }
}

impl fmt::Debug for ArtToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ArtToken(..)")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ArtState {
    /// Known, and nobody has asked for the image. Also an item no answer has named a picture for yet.
    Registered,
    /// Waiting for a download slot, or downloading.
    Requested,
    /// Demanded, but the download queue is full. It is taken up by itself when there is room.
    Deferred,
    Ready,
    /// Apple named no image.
    Absent,
    /// The image can't be used: a refused address, not a picture, or too big at every side. Not tried again.
    Rejected,
    /// The token or revision is no longer current.
    Stale,
    /// The download failed. `retry_after` says when it may be tried again.
    TransientFailure,
}

/// Who needs an image, most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ArtPriority {
    Current,
    QueueVisible,
    QueueNext,
    Visible,
    Prefetch,
}

/// What may be told about one item's cover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ArtBinding {
    pub(crate) token: ArtToken,
    pub(crate) revision: u32,
    pub(crate) state: ArtState,
    pub(crate) path: Option<String>,
    pub(crate) retry_after: Option<Duration>,
}

/// One batch of a page's demand. A batch whose sequence is not newer than the last one is ignored.
#[derive(Clone, Debug, Default)]
pub(crate) struct ArtDemand {
    pub(crate) sequence: u64,
    pub(crate) add: Vec<(ArtToken, u32, ArtPriority)>,
    pub(crate) remove: Vec<ArtToken>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ArtDemandReply {
    /// `false`: the whole batch was ignored (old sequence, or too large).
    pub(crate) accepted: bool,
    /// Tokens or revisions that are no longer current.
    pub(crate) stale: Vec<ArtToken>,
    /// Tokens refused because too many are demanded; ask again after `retry_after`.
    pub(crate) refused: Vec<ArtToken>,
    pub(crate) retry_after: Option<Duration>,
}

/// Which page bindings the host needs again. A new account or a token older than our history needs every page.
pub(crate) enum PageArtReplay {
    All,
    Items(HashSet<u64>),
}

/// How a background cover download ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ArtFetched {
    Stored(String),
    /// Over the cover byte limit.
    TooBig,
    /// The bytes are not a JPEG or PNG.
    Rejected,
    /// The store was emptied while it ran, so its bytes were refused.
    Stale,
    Failed,
}

/// Anonymous totals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ArtCounters {
    pub(crate) registered: u64,
    pub(crate) absent: u64,
    /// Answers without artwork that did not replace a known image.
    pub(crate) sparse_kept: u64,
    pub(crate) requested: u64,
    pub(crate) joined: u64,
    pub(crate) deferred: u64,
    pub(crate) evicted: u64,
    pub(crate) missed: u64,
    pub(crate) recovered: u64,
    pub(crate) stale: u64,
    pub(crate) rejected: u64,
    pub(crate) failed: u64,
}

struct Record {
    item: ArtItem,
    revision: u32,
    /// The source key of the image, or why there is none.
    asset: Result<String, ArtState>,
    /// Set while the item is the playing song or one of the next ones.
    queued: Option<ArtPriority>,
    /// Set while a page demands it.
    demand: Option<ArtPriority>,
    /// Whether this record holds a lease on the stored bytes of `asset`.
    leases_bytes: bool,
    tick: u64,
    bytes: usize,
}

impl Record {
    fn priority(&self) -> Option<ArtPriority> {
        match (self.queued, self.demand) {
            (Some(queued), Some(demand)) => Some(queued.min(demand)),
            (queued, demand) => queued.or(demand),
        }
    }
}

struct Asset {
    url: ArtworkUrl,
    tokens: HashSet<ArtToken>,
    state: ArtState,
    /// The last path this image was served under.
    path: Option<String>,
    /// Index into [`COVER_EDGES`].
    edge: usize,
    failures: u8,
    not_before: Option<Duration>,
    last_miss: Option<Duration>,
    /// How often the page could not show bytes that are still held.
    broken: u8,
    /// A path was reported missing and the image has not come back yet.
    missing: bool,
}

pub(crate) struct ArtRegistry {
    store: Arc<MemoryArt>,
    max_bytes: usize,
    epoch: u64,
    seeds: (RandomState, RandomState),
    next: u64,
    tick: u64,
    records: HashMap<ArtToken, Record>,
    by_item: HashMap<ArtItem, ArtToken>,
    assets: HashMap<String, Asset>,
    by_path: HashMap<String, String>,
    /// Records nobody leases, least recently used first.
    cold: BTreeMap<u64, ArtToken>,
    cold_bytes: usize,
    /// Recent evictions, oldest first. Keep only the opaque token and a fingerprint, never an id or URL.
    evicted: VecDeque<(ArtToken, u64)>,
    demanded: HashSet<ArtToken>,
    queued: HashSet<ArtToken>,
    sequence: Option<u64>,
    /// Sources that need a download now.
    wanted: VecDeque<String>,
    deferred: Vec<String>,
    retries: Vec<(Duration, String)>,
    changed: VecDeque<ArtToken>,
    /// A record was added or got another image since [`ArtRegistry::take_fresh`].
    fresh: bool,
    pub(crate) retry_base: Duration,
    counters: ArtCounters,
}

impl fmt::Debug for ArtRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ArtRegistry")
            .field("records", &self.records.len())
            .field("assets", &self.assets.len())
            .field("counters", &self.counters)
            .finish_non_exhaustive()
    }
}

/// The same picture as it is where a square cover has this side, or `None` when the address is not an Apple rendition. A
/// banner or a wordmark is not square: it shrinks by as much as a cover does and keeps its shape.
fn at_edge(url: &ArtworkUrl, edge: u16) -> Option<ArtworkUrl> {
    let text = url.as_str();
    let path_end = text.find(['?', '#']).unwrap_or(text.len());
    let (path, suffix) = text.split_at(path_end);
    if !path.contains(".mzstatic.com/image/thumb/") {
        return None;
    }
    let (directories, file) = path.rsplit_once('/')?;
    let width = file.find(|c: char| !c.is_ascii_digit())?;
    let rest = file[width..].strip_prefix('x')?;
    let height = rest.find(|c: char| !c.is_ascii_digit())?;
    let (wide, high): (u32, u32) = (file[..width].parse().ok()?, rest[..height].parse().ok()?);
    let (wide, high) = if wide == high {
        (u32::from(edge), u32::from(edge))
    } else {
        let side = |side: u32| Some(side.checked_mul(edge.into())? / u32::from(COVER_EDGES[0]));
        (side(wide)?, side(high)?)
    };
    if wide == 0 || high == 0 {
        return None;
    }
    ArtworkUrl::parse(&format!(
        "{directories}/{wide}x{high}{}{suffix}",
        &rest[height..]
    ))
}

impl ArtRegistry {
    pub(crate) fn new(store: Arc<MemoryArt>, max_bytes: usize) -> Self {
        Self {
            epoch: store.epoch(),
            store,
            max_bytes,
            seeds: (RandomState::new(), RandomState::new()),
            next: 0,
            tick: 0,
            records: HashMap::new(),
            by_item: HashMap::new(),
            assets: HashMap::new(),
            by_path: HashMap::new(),
            cold: BTreeMap::new(),
            cold_bytes: 0,
            evicted: VecDeque::new(),
            demanded: HashSet::new(),
            queued: HashSet::new(),
            sequence: None,
            wanted: VecDeque::new(),
            deferred: Vec::new(),
            retries: Vec::new(),
            changed: VecDeque::new(),
            fresh: false,
            retry_base: Duration::from_secs(1),
            counters: ArtCounters::default(),
        }
    }

    /// Forgets every record, lease and demand with the account they belong to. Call after the store's own purge.
    pub(crate) fn reset(&mut self) {
        let counters = self.counters;
        let retry_base = self.retry_base;
        *self = Self::new(Arc::clone(&self.store), self.max_bytes);
        self.counters = counters;
        self.retry_base = retry_base;
    }

    /// Takes the store's purge when the records stay: the same account goes on, so its queue and pages keep their tokens.
    /// Takes every byte lease again and asks again for the covers somebody needs. Call once right after
    /// [`MemoryArt::clear_thumbs`], which dropped all leases. A download that was running ends as [`ArtFetched::Stale`].
    pub(crate) fn store_cleared(&mut self, now: Duration) {
        for record in self.records.values().filter(|record| record.leases_bytes) {
            if let Ok(source) = &record.asset {
                self.store.lease(source);
            }
        }
        let lost: Vec<String> = self
            .assets
            .iter()
            .filter(|(_, asset)| asset.state == ArtState::Ready)
            .map(|(source, _)| source.clone())
            .collect();
        for source in lost {
            if self.priority(&source).is_some() {
                self.want_source(&source, now);
                self.note_source_changed(&source);
            }
        }
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch
    }

    pub(crate) fn counters(&self) -> ArtCounters {
        self.counters
    }

    pub(crate) fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether no download is asked for, deferred or waiting for its retry.
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        self.wanted.is_empty() && self.deferred.is_empty() && self.retries.is_empty()
    }

    /// Whether something new was registered since the last call.
    pub(crate) fn take_fresh(&mut self) -> bool {
        std::mem::take(&mut self.fresh)
    }

    // ---------- records ----------

    /// Binds `item` to the image at `source`, or records that it has none (`Err` says whether Apple named none or an
    /// address that may not be fetched). An answer without an image never replaces a known one.
    pub(crate) fn register(
        &mut self,
        item: ArtItem,
        image: Result<(String, ArtworkUrl), ArtState>,
    ) -> Option<ArtToken> {
        if item.epoch != self.epoch {
            self.counters.stale += 1;
            return None;
        }
        let Some(&token) = self.by_item.get(&item) else {
            let token = self.fresh_token();
            self.counters.registered += 1;
            self.fresh = true;
            self.by_item.insert(item.clone(), token);
            self.records.insert(
                token,
                Record {
                    item,
                    revision: 1,
                    asset: Err(ArtState::Absent),
                    queued: None,
                    demand: None,
                    leases_bytes: false,
                    tick: 0,
                    bytes: 0,
                },
            );
            self.attach(token, image);
            self.touch(token);
            self.evict_cold();
            return Some(token);
        };
        let known = self.records.get(&token).map(|record| &record.asset);
        match (&image, known) {
            (Err(_), Some(Ok(_))) => self.counters.sparse_kept += 1,
            (Ok((source, _)), Some(Ok(known))) if source == known => {}
            (Err(reason), Some(Err(known))) if reason == known => {}
            _ => {
                self.detach(token);
                if let Some(record) = self.records.get_mut(&token) {
                    record.revision = record.revision.wrapping_add(1);
                }
                self.attach(token, image);
                self.fresh = true;
                if self.is_wanted(token) {
                    self.note_changed(token);
                }
            }
        }
        self.touch(token);
        self.evict_cold();
        Some(token)
    }

    /// Like [`ArtRegistry::register`], for an address the player reported: it only fills a gap, since the catalog's own
    /// template is the better source.
    pub(crate) fn register_if_unbound(&mut self, item: ArtItem, source: String, url: ArtworkUrl) {
        let bound = self
            .by_item
            .get(&item)
            .and_then(|token| self.records.get(token))
            .is_some_and(|record| record.asset.is_ok());
        if !bound {
            self.register(item, Ok((source, url)));
        }
    }

    /// Gives an item a token before any answer has said which picture it has, so a queue entry has one at once.
    /// [`ArtRegistry::unknown`] lists the ones to look up.
    pub(crate) fn register_unknown(&mut self, item: ArtItem) {
        if !self.by_item.contains_key(&item) {
            self.register(item, Err(ArtState::Registered));
        }
    }

    /// The catalog songs somebody needs whose picture no answer has named yet, most urgent first.
    pub(crate) fn unknown(&self) -> Vec<&str> {
        let mut found: Vec<(ArtPriority, u64, &str)> = self
            .queued
            .union(&self.demanded)
            .filter_map(|token| {
                let record = self.records.get(token)?;
                let song = record.item.namespace == ArtNamespace::Catalog
                    && record.item.resource == ArtResource::Song;
                (song && record.asset == Err(ArtState::Registered)).then_some((
                    record.priority()?,
                    record.tick,
                    record.item.id.as_str(),
                ))
            })
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, _, id)| id).collect()
    }

    pub(crate) fn is_unknown(&self, token: ArtToken) -> bool {
        self.records
            .get(&token)
            .is_some_and(|record| record.asset == Err(ArtState::Registered))
    }

    pub(crate) fn token_of(&self, item: &ArtItem) -> Option<ArtToken> {
        self.by_item.get(item).copied()
    }

    /// Whether the record names an image.
    pub(crate) fn has_image(&self, token: ArtToken) -> bool {
        self.records
            .get(&token)
            .is_some_and(|record| record.asset.is_ok())
    }

    /// What is known about a token now. The path is only given while its bytes are held.
    pub(crate) fn binding(&self, token: ArtToken, now: Duration) -> ArtBinding {
        let mut binding = ArtBinding {
            token,
            revision: 0,
            state: ArtState::Stale,
            path: None,
            retry_after: None,
        };
        let Some(record) = self.records.get(&token) else {
            return binding;
        };
        binding.revision = record.revision;
        let source = match &record.asset {
            Ok(source) => source,
            Err(reason) => {
                binding.state = *reason;
                return binding;
            }
        };
        let Some(asset) = self.assets.get(source) else {
            return binding;
        };
        binding.state = asset.state;
        if asset.state == ArtState::Rejected {
            return binding;
        }
        if let Held::Path(path) = self.held(source)
            && !self.waits(asset, &path, now)
        {
            binding.state = ArtState::Ready;
            binding.path = Some(path);
        } else if asset.state == ArtState::Ready {
            binding.state = ArtState::Registered;
        } else if asset.state == ArtState::TransientFailure {
            binding.retry_after = Some(asset.not_before.unwrap_or(now).saturating_sub(now));
        }
        binding
    }

    /// Whether the image at `path` rests, could not be downloaded again just now and has to wait for its next try.
    fn waits(&self, asset: &Asset, path: &str, now: Duration) -> bool {
        asset.state == ArtState::TransientFailure
            && asset.not_before.is_some_and(|at| at > now)
            && !self.store.has_bytes(path)
    }

    /// The checked address behind a path, also after its bytes were pushed out of memory.
    pub(crate) fn origin_of(&self, path: &str) -> Option<&ArtworkUrl> {
        let source = self.by_path.get(path)?;
        self.assets.get(source).map(|asset| &asset.url)
    }

    /// A cover within the byte limit held for `source`, at the usual side or a smaller one.
    pub(crate) fn held(&self, source: &str) -> Held {
        match self.store.held_within(source, self.max_bytes) {
            Held::Path(path) => Held::Path(path),
            other => match self
                .store
                .held_within(&format!("{source}{SMALL_COVER_SUFFIX}"), self.max_bytes)
            {
                Held::Path(path) => Held::Path(path),
                _ => other,
            },
        }
    }

    // ---------- leases and demand ----------

    /// Makes `tokens` the covers of the playing song (the first, when `current`) and the songs after it, and releases the
    /// ones that left.
    pub(crate) fn pin_queue(&mut self, tokens: &[(ArtToken, ArtPriority)], now: Duration) {
        let mut next: HashMap<ArtToken, ArtPriority> = HashMap::new();
        for (token, priority) in tokens.iter().take(MAX_QUEUE_LEASES) {
            if self.records.contains_key(token) {
                let entry = next.entry(*token).or_insert(*priority);
                *entry = (*entry).min(*priority);
            }
        }
        let gone: Vec<ArtToken> = self
            .queued
            .iter()
            .filter(|token| !next.contains_key(token))
            .copied()
            .collect();
        for token in gone {
            self.queued.remove(&token);
            self.set_lease(token, |record| record.queued = None);
        }
        for (token, priority) in next {
            let known = !self.queued.insert(token);
            self.set_lease(token, |record| record.queued = Some(priority));
            if !known {
                self.want(token, now);
            }
        }
        self.evict_cold();
    }

    /// Asks again for pinned covers whose downloads all failed, once their rest is over.
    pub(crate) fn rearm_pins(&mut self, now: Duration) {
        let rested: Vec<String> = self
            .queued
            .iter()
            .filter_map(|token| self.records.get(token)?.asset.as_ref().ok())
            .filter(|source| {
                self.assets.get(*source).is_some_and(|asset| {
                    asset.state == ArtState::TransientFailure
                        && asset.not_before.is_none_or(|at| at <= now)
                })
            })
            .cloned()
            .collect();
        for source in rested {
            self.want_source(&source, now);
        }
    }

    /// Releases everything the page asked for: that page is gone, and the next one counts its batches from the start.
    pub(crate) fn release_demand(&mut self) {
        self.sequence = None;
        for token in std::mem::take(&mut self.demanded) {
            self.set_lease(token, |record| record.demand = None);
        }
        self.evict_cold();
    }

    /// Applies one batch of a page's demand. A page can't claim the priority of the playing or next songs.
    pub(crate) fn apply_demand(&mut self, demand: ArtDemand, now: Duration) -> ArtDemandReply {
        let mut reply = ArtDemandReply::default();
        if demand.add.len() + demand.remove.len() > MAX_DEMAND_BATCH
            || self.sequence.is_some_and(|last| demand.sequence <= last)
        {
            self.counters.stale += 1;
            return reply;
        }
        self.sequence = Some(demand.sequence);
        reply.accepted = true;
        for token in demand.remove {
            if self.demanded.remove(&token) {
                self.set_lease(token, |record| record.demand = None);
            }
        }
        for (token, revision, priority) in demand.add {
            if self
                .records
                .get(&token)
                .is_none_or(|record| record.revision != revision)
            {
                self.counters.stale += 1;
                reply.stale.push(token);
                continue;
            }
            if !self.demanded.contains(&token) && self.demanded.len() >= MAX_LIVE_DEMAND {
                reply.refused.push(token);
                reply.retry_after = Some(DEMAND_RETRY_AFTER);
                continue;
            }
            self.demanded.insert(token);
            let priority = priority.max(ArtPriority::QueueVisible);
            self.set_lease(token, |record| record.demand = Some(priority));
            self.want(token, now);
        }
        self.evict_cold();
        reply
    }

    /// The page could not show `path`. `false` when the report names something no longer current. Bytes that are gone are
    /// downloaded again, at most once per [`ART_COOLDOWN`], also those of a cover that rests; bytes that are held but can't be
    /// shown twice are given up.
    pub(crate) fn report_miss(
        &mut self,
        token: ArtToken,
        revision: u32,
        path: &str,
        now: Duration,
    ) -> bool {
        let source = self
            .records
            .get(&token)
            .filter(|record| record.revision == revision)
            .and_then(|record| record.asset.as_ref().ok())
            .cloned();
        let Some((source, asset)) =
            source.and_then(|source| self.assets.get_mut(&source).map(|asset| (source, asset)))
        else {
            self.counters.stale += 1;
            return false;
        };
        if asset.path.as_deref() != Some(path) || asset.state == ArtState::Rejected {
            self.counters.stale += 1;
            return false;
        }
        self.counters.missed += 1;
        if self.store.has_bytes(path) {
            asset.broken += 1;
            if asset.broken > 1 {
                asset.state = ArtState::Rejected;
                self.counters.rejected += 1;
            }
            self.note_source_changed(&source);
            return true;
        }
        asset.path = None;
        asset.missing = true;
        let rest = asset
            .last_miss
            .map(|last| last + ART_COOLDOWN)
            .filter(|until| *until > now);
        match rest {
            Some(until) => {
                asset.state = ArtState::TransientFailure;
                asset.not_before = Some(until);
                self.retries.push((until, source.clone()));
            }
            None => {
                asset.last_miss = Some(now);
                asset.state = ArtState::Registered;
                asset.failures = 0;
                asset.not_before = None;
            }
        }
        self.by_path.remove(path);
        self.note_source_changed(&source);
        if rest.is_none() && self.priority(&source).is_some() {
            self.want_source(&source, now);
        }
        true
    }

    /// States that changed for leased items since the last call, at most [`MAX_STATE_UPDATES`]; the rest wait.
    pub(crate) fn take_updates(&mut self, now: Duration) -> Vec<ArtBinding> {
        let count = self.changed.len().min(MAX_STATE_UPDATES);
        let tokens: Vec<ArtToken> = self.changed.drain(..count).collect();
        tokens
            .into_iter()
            .map(|token| self.binding(token, now))
            .collect()
    }

    // ---------- downloads ----------

    /// The most urgent need for the image at `source`, or `None` when nothing leases it.
    pub(crate) fn priority(&self, source: &str) -> Option<ArtPriority> {
        self.assets
            .get(source)?
            .tokens
            .iter()
            .filter_map(|token| self.records.get(token)?.priority())
            .min()
    }

    /// The next source that needs a download, with its address.
    pub(crate) fn next_wanted(&mut self) -> Option<(String, ArtworkUrl)> {
        while let Some(source) = self.wanted.pop_front() {
            if self.priority(&source).is_some()
                && let Some(asset) = self.assets.get(&source)
                && asset.state == ArtState::Requested
            {
                let url = asset.url.clone();
                return Some((source, url));
            }
        }
        None
    }

    /// The download queue has no room for `source`: it stays demanded and is handed out again by
    /// [`ArtRegistry::next_deferred`].
    pub(crate) fn defer(&mut self, source: &str) {
        if let Some(asset) = self.assets.get_mut(source)
            && asset.state != ArtState::Deferred
        {
            asset.state = ArtState::Deferred;
            self.counters.deferred += 1;
            self.deferred.push(source.to_owned());
            self.note_source_changed(source);
        }
    }

    /// The most urgent deferred source, oldest first, now that there is room. One nobody needs any more stops waiting, so
    /// whoever asks for it again has it downloaded.
    pub(crate) fn next_deferred(&mut self) -> Option<ArtworkUrl> {
        for source in std::mem::take(&mut self.deferred) {
            let needed = self.priority(&source).is_some();
            let Some(asset) = self.assets.get_mut(&source) else {
                continue;
            };
            if asset.state != ArtState::Deferred {
                continue;
            }
            if needed {
                self.deferred.push(source);
            } else {
                asset.state = ArtState::Registered;
            }
        }
        let best = (0..self.deferred.len())
            .min_by_key(|&index| (self.priority(&self.deferred[index]), index))?;
        let source = self.deferred.remove(best);
        let asset = self.assets.get_mut(&source)?;
        asset.state = ArtState::Requested;
        Some(asset.url.clone())
    }

    /// The address to download for `source` now, and whether it is a smaller side than usual. Only a demanded cover is
    /// ever tried at a smaller side.
    pub(crate) fn rendition(&self, source: &str, url: ArtworkUrl) -> (ArtworkUrl, bool) {
        if self.priority(source).is_some()
            && let Some(asset) = self.assets.get(source)
            && asset.edge > 0
            && let Some(small) = at_edge(&asset.url, COVER_EDGES[asset.edge])
        {
            return (small, true);
        }
        (url, false)
    }

    /// Takes the end of a download of `source`. An image too big for a cover is wanted at a smaller side next.
    pub(crate) fn settle(&mut self, source: &str, fetched: &ArtFetched, now: Duration) {
        if !self.assets.contains_key(source) {
            return;
        }
        if let Held::Path(path) = self.held(source) {
            return self.ready(source, path);
        }
        let demanded = self.priority(source).is_some();
        let jitter = (self.seeds.0.hash_one((source, now)) % 512) as u32;
        let Some(asset) = self.assets.get_mut(source) else {
            return;
        };
        match fetched {
            // It says nothing about the image, so it only frees a source that was waiting for it.
            ArtFetched::Stale if asset.state != ArtState::Requested => return,
            ArtFetched::Rejected => {
                asset.state = ArtState::Rejected;
                self.counters.rejected += 1;
            }
            _ if !demanded => asset.state = ArtState::Registered,
            ArtFetched::Stored(_) | ArtFetched::TooBig => {
                // The playing song's own picture is the usual side: a smaller one that waits was not tried by it.
                let next = match fetched {
                    ArtFetched::Stored(_) => asset.edge.max(1),
                    _ => asset.edge + 1,
                };
                if COVER_EDGES
                    .get(next)
                    .is_some_and(|edge| at_edge(&asset.url, *edge).is_some())
                {
                    asset.edge = next;
                    asset.state = ArtState::Requested;
                    self.wanted.push_front(source.to_owned());
                } else {
                    asset.state = ArtState::Rejected;
                    self.counters.rejected += 1;
                }
            }
            ArtFetched::Stale => {
                asset.state = ArtState::Requested;
                self.wanted.push_back(source.to_owned());
            }
            ArtFetched::Failed => {
                self.counters.failed += 1;
                asset.state = ArtState::TransientFailure;
                asset.failures = asset.failures.saturating_add(1);
                let wait = if asset.failures <= MAX_ART_RETRIES {
                    // One base interval, then four, each with up to half again on top so retries spread out.
                    let wait = self.retry_base * 4u32.pow(u32::from(asset.failures) - 1);
                    let wait = wait + wait * jitter / 1024;
                    self.retries.push((now + wait, source.to_owned()));
                    wait
                } else {
                    ART_COOLDOWN
                };
                asset.not_before = Some(now + wait);
            }
        }
        self.note_source_changed(source);
    }

    /// Asks again for failed images whose wait is over and that somebody still needs.
    pub(crate) fn rearm(&mut self, now: Duration) {
        if self.retries.iter().all(|(due, _)| *due > now) {
            return;
        }
        let (due, later) = std::mem::take(&mut self.retries)
            .into_iter()
            .partition(|(due, _)| *due <= now);
        self.retries = later;
        let due: Vec<(Duration, String)> = due;
        for (_, source) in due {
            if self.priority(&source).is_some() {
                self.want_source(&source, now);
            }
        }
    }

    fn want(&mut self, token: ArtToken, now: Duration) {
        let source = match self.records.get(&token).map(|record| &record.asset) {
            Some(Ok(source)) => source.clone(),
            _ => return self.note_changed(token),
        };
        self.want_source(&source, now);
        // The one who asks hears the state in any case, also when nothing changed for the others.
        self.note_changed(token);
    }

    fn want_source(&mut self, source: &str, now: Duration) {
        let held = self.held(source);
        let waits = matches!(&held, Held::Path(path)
            if self.assets.get(source).is_some_and(|asset| self.waits(asset, path, now)));
        let Some(asset) = self.assets.get_mut(source) else {
            return;
        };
        if asset.state == ArtState::Rejected {
            return;
        }
        if let Held::Path(path) = held {
            if !waits {
                self.ready(source, path);
            }
            return;
        }
        match asset.state {
            ArtState::Requested | ArtState::Deferred => {
                self.counters.joined += 1;
                // It may have been dropped from the download queue when its last lease went.
                if asset.state == ArtState::Requested {
                    self.wanted.push_back(source.to_owned());
                }
                return;
            }
            ArtState::TransientFailure if asset.not_before.is_some_and(|at| at > now) => return,
            _ => {}
        }
        if asset.failures > MAX_ART_RETRIES {
            asset.failures = 0;
        }
        asset.not_before = None;
        // An image held for the playing song can be too big for a cover: the usual side is known not to fit.
        if held == Held::TooBig && asset.edge == 0 {
            if at_edge(&asset.url, COVER_EDGES[1]).is_none() {
                asset.state = ArtState::Rejected;
                self.counters.rejected += 1;
                return self.note_source_changed(source);
            }
            asset.edge = 1;
        }
        asset.state = ArtState::Requested;
        self.counters.requested += 1;
        self.wanted.push_back(source.to_owned());
    }

    fn ready(&mut self, source: &str, path: String) {
        let Some(asset) = self.assets.get_mut(source) else {
            return;
        };
        if asset.state == ArtState::Rejected {
            return;
        }
        let changed = asset.state != ArtState::Ready || asset.path.as_ref() != Some(&path);
        asset.state = ArtState::Ready;
        asset.failures = 0;
        asset.not_before = None;
        if std::mem::take(&mut asset.missing) {
            self.counters.recovered += 1;
        }
        if let Some(old) = asset.path.replace(path.clone())
            && old != path
        {
            self.by_path.remove(&old);
        }
        self.by_path.insert(path, source.to_owned());
        if changed {
            self.note_source_changed(source);
        }
    }

    // ---------- bookkeeping ----------

    fn fresh_token(&mut self) -> ArtToken {
        self.next = self.next.wrapping_add(1);
        let mut raw = [0u8; 16];
        raw[..8].copy_from_slice(&self.seeds.0.hash_one(self.next).to_le_bytes());
        raw[8..].copy_from_slice(&self.seeds.1.hash_one(self.next).to_le_bytes());
        ArtToken(raw)
    }

    pub(crate) fn is_wanted(&self, token: ArtToken) -> bool {
        self.records
            .get(&token)
            .is_some_and(|record| record.priority().is_some())
    }

    fn note_changed(&mut self, token: ArtToken) {
        if self.is_wanted(token) && !self.changed.contains(&token) {
            self.changed.push_back(token);
        }
    }

    fn note_source_changed(&mut self, source: &str) {
        let Some(asset) = self.assets.get(source) else {
            return;
        };
        let tokens: Vec<ArtToken> = asset.tokens.iter().copied().collect();
        for token in tokens {
            self.note_changed(token);
        }
    }

    fn attach(&mut self, token: ArtToken, image: Result<(String, ArtworkUrl), ArtState>) {
        let Some(record) = self.records.get_mut(&token) else {
            return;
        };
        // Every record is charged for its whole image address, shared or not, so the bound errs on the small side.
        let mut bytes = std::mem::size_of::<Record>()
            + std::mem::size_of::<ArtItem>()
            + 2 * record.item.id.len();
        match image {
            Ok((source, url)) => {
                bytes += std::mem::size_of::<Asset>() + 2 * source.len() + url.as_str().len();
                record.asset = Ok(source.clone());
                self.assets
                    .entry(source)
                    .or_insert_with(|| Asset {
                        url,
                        tokens: HashSet::new(),
                        state: ArtState::Registered,
                        path: None,
                        edge: 0,
                        failures: 0,
                        not_before: None,
                        last_miss: None,
                        broken: 0,
                        missing: false,
                    })
                    .tokens
                    .insert(token);
            }
            Err(reason) => {
                match reason {
                    ArtState::Rejected => self.counters.rejected += 1,
                    ArtState::Absent => self.counters.absent += 1,
                    _ => {}
                }
                record.asset = Err(reason);
            }
        }
        if self.cold.contains_key(&record.tick) {
            self.cold_bytes = self.cold_bytes - record.bytes + bytes;
        }
        record.bytes = bytes;
        self.sync_byte_lease(token);
        // A leased item that got another image asks for it at the next turn of the worker.
        if self.is_wanted(token)
            && let Some(Ok(source)) = self.records.get(&token).map(|record| record.asset.clone())
        {
            self.retries.push((Duration::ZERO, source));
        }
    }

    fn detach(&mut self, token: ArtToken) {
        let Some(record) = self.records.get_mut(&token) else {
            return;
        };
        let Ok(source) = std::mem::replace(&mut record.asset, Err(ArtState::Absent)) else {
            return;
        };
        if std::mem::take(&mut record.leases_bytes) {
            self.store.release(&source);
        }
        if let Some(asset) = self.assets.get_mut(&source) {
            asset.tokens.remove(&token);
            if asset.tokens.is_empty()
                && let Some(asset) = self.assets.remove(&source)
                && let Some(path) = asset.path
            {
                self.by_path.remove(&path);
            }
        }
    }

    fn set_lease(&mut self, token: ArtToken, change: impl FnOnce(&mut Record)) {
        let Some(record) = self.records.get_mut(&token) else {
            return;
        };
        change(record);
        self.sync_byte_lease(token);
        self.touch(token);
    }

    /// Prefetch keeps its record but not its bytes: it must never hold memory a visible cover needs.
    fn sync_byte_lease(&mut self, token: ArtToken) {
        let Some(record) = self.records.get_mut(&token) else {
            return;
        };
        let wants = record
            .priority()
            .is_some_and(|priority| priority < ArtPriority::Prefetch);
        if let Ok(source) = &record.asset
            && wants != record.leases_bytes
        {
            if wants {
                self.store.lease(source);
            } else {
                self.store.release(source);
            }
            record.leases_bytes = wants;
        }
    }

    /// Marks the record as just used, and moves it in or out of the cold list as its leases say.
    fn touch(&mut self, token: ArtToken) {
        let Some(record) = self.records.get_mut(&token) else {
            return;
        };
        if self.cold.remove(&record.tick).is_some() {
            self.cold_bytes -= record.bytes;
        }
        self.tick += 1;
        record.tick = self.tick;
        if record.priority().is_none() {
            self.cold.insert(record.tick, token);
            self.cold_bytes += record.bytes;
        }
    }

    /// An old token can be reported more than once, including after its replacement reached another page.
    pub(crate) fn page_replay(&self, forgotten: &[ArtToken]) -> PageArtReplay {
        let mut items = HashSet::new();
        for token in forgotten {
            let Some((_, key)) = self.evicted.iter().rev().find(|(old, _)| old == token) else {
                return PageArtReplay::All;
            };
            items.insert(*key);
        }
        PageArtReplay::Items(items)
    }

    /// A collision can only include an extra slot. Binding still uses the full item and its own source.
    pub(crate) fn should_replay(&self, replay: &PageArtReplay, item: &ArtItem) -> bool {
        match replay {
            PageArtReplay::All => true,
            PageArtReplay::Items(items) => items.contains(&self.by_item.hasher().hash_one(item)),
        }
    }

    fn evict_cold(&mut self) {
        while self.cold.len() > MAX_COLD_RECORDS || self.cold_bytes > MAX_COLD_BYTES {
            let Some((_, token)) = self.cold.pop_first() else {
                return;
            };
            self.detach(token);
            if let Some(record) = self.records.remove(&token) {
                self.cold_bytes -= record.bytes;
                self.by_item.remove(&record.item);
                // Remember up to one full set of live demands. Reset drops the history with the account.
                if self.evicted.len() == MAX_LIVE_DEMAND {
                    self.evicted.pop_front();
                }
                let key = self.by_item.hasher().hash_one(&record.item);
                self.evicted.push_back((token, key));
                self.counters.evicted += 1;
            }
        }
    }
}
