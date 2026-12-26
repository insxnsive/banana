//! Asks LRCLIB for lyrics on a thread of its own. One request at a time, only the newest job, and only while its song is
//! still wanted. Answers are kept in memory until Banana closes (nothing on disk, nothing in the log), and nothing is sent
//! while the server asked for a pause.
//!
//! A song LRCLIB does not know by its exact names gets one search. That is a request of its own, with the same space before
//! it, and a newer song takes its place like it takes the place of any other waiting job.

use banana_api::lrclib::{Answer, Lookup, Lrclib, Song};
use banana_core::{ids::EntryId, lyrics::Lyrics};
use std::{
    collections::{HashMap, VecDeque},
    hash::{BuildHasher, RandomState},
    io,
    panic::{self, AssertUnwindSafe},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const USER_AGENT: &str = concat!(
    "Banana/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/banana-music/banana)"
);
/// LRCLIB asks for a short delay between requests.
const SPACING: Duration = Duration::from_millis(500);
/// The answers kept, oldest forgotten first.
const KEPT: usize = 200;

/// What the page is told: the lyrics, or none, or that LRCLIB could not be asked.
pub type Outcome = Result<Option<Lyrics>, ()>;

pub struct OnlineLyrics {
    jobs: mpsc::Sender<(EntryId, Song)>,
    allowed: Arc<AtomicBool>,
    /// The songs still current or next. `None` until the first call, when every job is wanted.
    wanted: Arc<Mutex<Option<Vec<EntryId>>>>,
}

impl OnlineLyrics {
    /// `report` runs on the worker thread. It returns false when nobody listens any more, which ends the worker.
    pub fn spawn(report: impl Fn(EntryId, Outcome) -> bool + Send + 'static) -> io::Result<Self> {
        let client = Lrclib::new(USER_AGENT);
        Self::spawn_with(move |song, lookup| client.ask(song, lookup), report)
    }

    fn spawn_with(
        fetch: impl Fn(&Song, Lookup) -> Answer + Send + 'static,
        report: impl Fn(EntryId, Outcome) -> bool + Send + 'static,
    ) -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<(EntryId, Song)>();
        let allowed = Arc::new(AtomicBool::new(true));
        let switch = Arc::clone(&allowed);
        let wanted: Arc<Mutex<Option<Vec<EntryId>>>> = Arc::default();
        let still = Arc::clone(&wanted);
        thread::Builder::new()
            .name("banana-lrclib".into())
            .spawn(move || {
                let mut cache = Cache::default();
                let mut blocked_until = Instant::now();
                let mut next_send = Instant::now();
                // The song whose search is still to be sent.
                let mut again = None;
                while let Some(mut job) = again.take().or_else(|| queue.recv().ok()) {
                    // Waits out the space between requests before choosing, so a newer song takes the place of this one.
                    // A kept answer sends nothing and waits for nothing.
                    loop {
                        while let Ok(newer) = queue.try_recv() {
                            job = newer;
                        }
                        let wait = next_send.saturating_duration_since(Instant::now());
                        if wait.is_zero()
                            || matches!(cache.answers.get(&job.1), Some(Kept::Answer(_)))
                        {
                            break;
                        }
                        thread::sleep(wait);
                    }
                    // A job queued before the switch was turned off, or for a song since skipped, is not sent.
                    let skipped = still
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .as_ref()
                        .is_some_and(|wanted| !wanted.contains(&job.0));
                    if !switch.load(Ordering::SeqCst) || skipped {
                        continue;
                    }
                    let (entry, song) = job;
                    let lookup = match cache.answers.get(&song) {
                        Some(Kept::Answer(kept)) => {
                            if !report(entry, Ok(kept.clone())) {
                                break;
                            }
                            continue;
                        }
                        Some(Kept::Unknown) => Lookup::Search,
                        None => Lookup::Exact,
                    };
                    let outcome = if Instant::now() < blocked_until {
                        Err(())
                    } else {
                        let answer = panic::catch_unwind(AssertUnwindSafe(|| fetch(&song, lookup)))
                            .unwrap_or(Answer::Failed);
                        next_send = Instant::now() + SPACING;
                        match answer {
                            Answer::Found(lyrics) => Ok(cache.keep(song, Some(lyrics))),
                            Answer::Unknown if lookup == Lookup::Exact => {
                                cache.put(song.clone(), Kept::Unknown);
                                again = Some((entry, song));
                                continue;
                            }
                            Answer::Unknown | Answer::Instrumental => Ok(cache.keep(song, None)),
                            Answer::Wait(wait) => {
                                blocked_until = Instant::now() + jittered(wait);
                                Err(())
                            }
                            Answer::Failed => Err(()),
                        }
                    };
                    if !report(entry, outcome) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            jobs,
            allowed,
            wanted,
        })
    }

    /// Follows the listener's switch.
    pub fn allow(&self, on: bool) {
        self.allowed.store(on, Ordering::SeqCst);
    }

    /// Names the entries a waiting lookup may still be sent for.
    pub fn want(&self, entries: Vec<EntryId>) {
        *self.wanted.lock().unwrap_or_else(PoisonError::into_inner) = Some(entries);
    }

    pub fn find(&self, entry: EntryId, song: Song) {
        let _ = self.jobs.send((entry, song));
    }
}

/// Up to 30 percent longer, so many copies refused at once do not come back at once.
fn jittered(wait: Duration) -> Duration {
    let part = RandomState::new().hash_one(0_u8) % 301;
    wait + wait.mul_f64(part as f64 / 1000.0)
}

/// What is remembered about a song.
enum Kept {
    /// LRCLIB does not know the exact names, and the search has no answer yet.
    Unknown,
    Answer(Option<Lyrics>),
}

#[derive(Default)]
struct Cache {
    answers: HashMap<Song, Kept>,
    order: VecDeque<Song>,
}

impl Cache {
    fn keep(&mut self, song: Song, lyrics: Option<Lyrics>) -> Option<Lyrics> {
        self.put(song, Kept::Answer(lyrics.clone()));
        lyrics
    }

    fn put(&mut self, song: Song, kept: Kept) {
        // A song that is already there keeps its place in the order.
        if self.answers.insert(song.clone(), kept).is_some() {
            return;
        }
        self.order.push_back(song);
        if self.order.len() > KEPT
            && let Some(oldest) = self.order.pop_front()
        {
            self.answers.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::PATIENCE;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn song(title: &str) -> Song {
        Song {
            title: title.into(),
            artist: "The Test Kettles".into(),
            album: None,
            duration_secs: 90,
        }
    }

    fn worker(answer: Answer) -> (OnlineLyrics, mpsc::Receiver<Outcome>, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let (tx, rx) = mpsc::channel();
        let worker = OnlineLyrics::spawn_with(
            move |_, _| {
                count.fetch_add(1, Ordering::SeqCst);
                answer.clone()
            },
            move |_, outcome| tx.send(outcome).is_ok(),
        )
        .expect("a thread");
        (worker, rx, asked)
    }

    fn entry() -> EntryId {
        EntryId::from_raw(1)
    }

    fn next(rx: &mpsc::Receiver<Outcome>) -> Outcome {
        rx.recv_timeout(PATIENCE).expect("an answer")
    }

    #[test]
    fn not_found_is_remembered_and_a_failure_is_not() {
        // An unknown song costs two requests, once. An instrumental is an answer, so it is not searched for.
        for (answer, requests) in [(Answer::Unknown, 2), (Answer::Instrumental, 1)] {
            let (lyrics, answers, asked) = worker(answer);
            for _ in 0..2 {
                lyrics.find(entry(), song("one"));
                assert_eq!(next(&answers), Ok(None));
            }
            assert_eq!(asked.load(Ordering::SeqCst), requests);
        }

        let (lyrics, answers, asked) = worker(Answer::Failed);
        for _ in 0..2 {
            lyrics.find(entry(), song("one"));
            assert_eq!(next(&answers), Err(()));
        }
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn nothing_is_sent_while_the_server_asked_for_a_pause() {
        let (lyrics, answers, asked) = worker(Answer::Wait(Duration::from_secs(60)));
        lyrics.find(entry(), song("one"));
        assert_eq!(next(&answers), Err(()));
        lyrics.find(entry(), song("two"));
        assert_eq!(next(&answers), Err(()));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_job_for_a_song_no_longer_wanted_is_not_sent() {
        let (lyrics, answers, asked) = worker(Answer::Instrumental);
        lyrics.want(vec![EntryId::from_raw(2)]);
        lyrics.find(entry(), song("skipped"));
        lyrics.find(EntryId::from_raw(2), song("playing"));
        assert_eq!(next(&answers), Ok(None));
        lyrics.want(Vec::new());
        lyrics.find(entry(), song("skipped too"));
        assert!(answers.recv_timeout(Duration::from_millis(700)).is_err());
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_job_still_queued_when_the_switch_goes_off_is_not_sent() {
        let (started, starts) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let (tx, answers) = mpsc::channel();
        let lyrics = OnlineLyrics::spawn_with(
            move |song, _| {
                let _ = started.send(song.title.clone());
                let _ = released.recv_timeout(PATIENCE);
                Answer::Instrumental
            },
            move |_, outcome| tx.send(outcome).is_ok(),
        )
        .expect("a thread");
        lyrics.find(entry(), song("one"));
        assert_eq!(starts.recv_timeout(PATIENCE).as_deref(), Ok("one"));
        lyrics.find(entry(), song("two"));
        lyrics.allow(false);
        release.send(()).expect("the worker");
        assert_eq!(next(&answers), Ok(None));
        assert!(starts.recv_timeout(Duration::from_secs(2)).is_err());
    }

    /// The title and kind of a request, and when it was sent.
    type Sent = (String, Lookup, Instant);

    /// A worker whose requests the test sees and answers one by one.
    fn by_hand() -> (
        OnlineLyrics,
        mpsc::Receiver<Sent>,
        mpsc::Sender<Answer>,
        mpsc::Receiver<Outcome>,
    ) {
        let (started, starts) = mpsc::channel();
        let (reply, replies) = mpsc::channel();
        let (tx, answers) = mpsc::channel();
        let lyrics = OnlineLyrics::spawn_with(
            move |song, lookup| {
                let _ = started.send((song.title.clone(), lookup, Instant::now()));
                replies.recv_timeout(PATIENCE).unwrap_or(Answer::Failed)
            },
            move |_, outcome| tx.send(outcome).is_ok(),
        )
        .expect("a thread");
        (lyrics, starts, reply, answers)
    }

    #[test]
    fn an_unknown_song_is_searched_for_once_after_the_usual_space() {
        let (lyrics, starts, reply, answers) = by_hand();
        lyrics.find(entry(), song("one"));
        let (_, lookup, _) = starts.recv_timeout(PATIENCE).expect("a request");
        assert_eq!(lookup, Lookup::Exact);
        let answered = Instant::now();
        reply.send(Answer::Unknown).expect("the worker");
        let (title, lookup, at) = starts.recv_timeout(PATIENCE).expect("a search");
        assert_eq!((title.as_str(), lookup), ("one", Lookup::Search));
        assert!(at.duration_since(answered) >= SPACING);
        // Nothing is reported in between, and a search that fails is tried again without the first request.
        assert!(answers.try_recv().is_err());
        reply.send(Answer::Failed).expect("the worker");
        assert_eq!(next(&answers), Err(()));
        lyrics.find(entry(), song("one"));
        let (_, lookup, _) = starts.recv_timeout(PATIENCE).expect("a search");
        assert_eq!(lookup, Lookup::Search);
        reply.send(Answer::Unknown).expect("the worker");
        assert_eq!(next(&answers), Ok(None));
    }

    #[test]
    fn a_newer_song_goes_before_a_waiting_search() {
        let (lyrics, starts, reply, answers) = by_hand();
        lyrics.find(entry(), song("next"));
        starts.recv_timeout(PATIENCE).expect("a request");
        lyrics.want(vec![EntryId::from_raw(2)]);
        lyrics.find(EntryId::from_raw(2), song("playing"));
        reply.send(Answer::Unknown).expect("the worker");
        let (title, lookup, _) = starts.recv_timeout(PATIENCE).expect("a request");
        assert_eq!((title.as_str(), lookup), ("playing", Lookup::Exact));
        reply.send(Answer::Instrumental).expect("the worker");
        assert_eq!(next(&answers), Ok(None));
        // The search of the song that was passed over is never sent.
        assert!(starts.recv_timeout(SPACING * 2).is_err());
    }

    #[test]
    fn no_search_is_sent_once_the_song_or_the_switch_is_gone() {
        for skipped in [true, false] {
            let (lyrics, starts, reply, answers) = by_hand();
            lyrics.find(entry(), song("one"));
            starts.recv_timeout(PATIENCE).expect("a request");
            if skipped {
                lyrics.want(Vec::new());
            } else {
                lyrics.allow(false);
            }
            reply.send(Answer::Unknown).expect("the worker");
            assert!(starts.recv_timeout(SPACING * 2).is_err());
            assert!(answers.try_recv().is_err());
        }
    }

    #[test]
    fn a_pause_the_server_asks_for_holds_the_search_back_too() {
        let (lyrics, starts, reply, answers) = by_hand();
        lyrics.find(entry(), song("one"));
        starts.recv_timeout(PATIENCE).expect("a request");
        reply.send(Answer::Unknown).expect("the worker");
        starts.recv_timeout(PATIENCE).expect("a search");
        reply
            .send(Answer::Wait(Duration::from_secs(60)))
            .expect("the worker");
        assert_eq!(next(&answers), Err(()));
        lyrics.find(entry(), song("one"));
        assert_eq!(next(&answers), Err(()));
        assert!(starts.try_recv().is_err());
    }

    #[test]
    fn the_user_agent_names_the_app_and_its_page() {
        assert!(USER_AGENT.starts_with("Banana/"));
        assert!(USER_AGENT.ends_with("(https://github.com/banana-music/banana)"));
        assert!(!USER_AGENT.contains('@'));
        for _ in 0..50 {
            let wait = jittered(Duration::from_secs(10));
            assert!(wait >= Duration::from_secs(10) && wait <= Duration::from_secs(13));
        }
    }
}
