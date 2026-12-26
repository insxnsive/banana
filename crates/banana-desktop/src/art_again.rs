//! Gets a cover again whose bytes left memory because nobody used it for a while ([`crate::art::MemoryArt::rest`]).
//!
//! The address is the one Banana downloaded it from the first time, and it is checked in the same way. The size limits are
//! those of the picture servers' clients, and the lists keep their own. The picture goes back into memory only.

use crate::art::{ArtBody, ArtKey, ArtKind, ArtSource, Reply, Rested};
use banana_api::covers::HttpCovers;
use std::{
    collections::VecDeque,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

/// How many covers download at once.
const THREADS: usize = 4;
/// The wait before the one more try that a failed download gets.
const SECOND_TRY: Duration = Duration::from_secs(1);

/// Downloads one cover. Each thread has its own, which keeps the connections open from one cover to the next.
pub type Download = Box<dyn FnMut(&Rested) -> Option<(ArtKind, Vec<u8>)>>;
pub type Connect = fn() -> Download;

struct Job {
    key: ArtKey,
    kind: ArtKind,
    reply: Reply,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    threads: usize,
}

/// The covers to get again. Its threads start with the first one and end with the last.
pub struct Again {
    source: Arc<dyn ArtSource>,
    connect: Connect,
    queue: Mutex<Queue>,
}

impl Again {
    pub fn new(source: Arc<dyn ArtSource>, connect: Connect) -> Self {
        Self {
            source,
            connect,
            queue: Mutex::default(),
        }
    }

    /// Answers `reply` with the cover, or with nothing when it can't be downloaded now.
    pub fn get(self: &Arc<Self>, key: ArtKey, kind: ArtKind, reply: Reply) {
        let mut queue = self.lock();
        queue.jobs.push_back(Job { key, kind, reply });
        if queue.threads == THREADS {
            return;
        }
        let again = Arc::clone(self);
        let started = thread::Builder::new()
            .name("banana-art-again".into())
            .spawn(move || again.work())
            .is_ok();
        if started {
            queue.threads += 1;
        } else if queue.threads == 0 {
            let left = std::mem::take(&mut queue.jobs);
            drop(queue);
            left.into_iter().for_each(|job| (job.reply)(None));
        }
    }

    fn work(&self) {
        let mut web = (self.connect)();
        let mut apple = self.source.apple().map(|connect| connect());
        loop {
            let mut queue = self.lock();
            let Some(job) = queue.jobs.pop_front() else {
                queue.threads -= 1;
                return;
            };
            drop(queue);
            // Another request for the same cover may have brought it meanwhile.
            let bytes = self.source.bytes(&job.key, job.kind).map_or_else(
                || {
                    // Asked right before each try: its account or add-on may have gone while it waited.
                    let mut once = || {
                        let rested = self.source.rested(&job.key, job.kind)?;
                        let download = if rested.apple {
                            apple.as_mut()?
                        } else {
                            &mut web
                        };
                        let got = catch_unwind(AssertUnwindSafe(|| download(&rested)));
                        got.ok().flatten()
                    };
                    let (kind, bytes) = once().or_else(|| {
                        thread::sleep(SECOND_TRY);
                        once()
                    })?;
                    if kind != job.kind {
                        return None;
                    }
                    self.source.wake(&job.key, kind, &bytes);
                    Some(bytes)
                },
                |held| Some(held.to_vec()),
            );
            (job.reply)(bytes.map(|bytes| ArtBody {
                headers: job.kind.headers(),
                bytes,
                no_copy: None,
            }));
        }
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The covers of add-ons, from the picture servers of their own source. No other address is ever asked. Apple's covers come
/// through what the Apple module gave the store ([`crate::art::MemoryArt::get_apple_with`]).
pub fn from_the_web() -> Download {
    let mut covers = None;
    Box::new(move |rested| {
        let covers = covers.get_or_insert_with(HttpCovers::new);
        let cover = covers.fetch(&rested.address).ok()?;
        Some((cover.kind.into(), cover.bytes))
    })
}
