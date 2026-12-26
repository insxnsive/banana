//! Whether a song from this PC has a title of its own, so that a file's name never leaves the PC as if it were a title.
//!
//! The library names a song without a title tag after its file. A title that differs from the file's name is the song's
//! own; one that is the same counts only when the file's tag says it too. A library saved by Banana 0.2.4 or older does not
//! say where such a title came from. Then the tag of that one file is read, once in a Mash and only when the song is about
//! to be shared: reading a whole library again for this would take minutes on a slow drive.

use super::{own_title, wire};
use crate::library_worker::Indexes;
use banana_core::ids::LocalId;
use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

/// A song waits this long for its file. A drive that sleeps or a share that is gone must not hold the Mash up.
const READ_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum Tag {
    Asked(Instant),
    /// Whether it says the same as the file's name.
    Read(bool),
    /// The file could not be read.
    Failed,
}

type Tags = Arc<Mutex<HashMap<LocalId, Tag>>>;

#[derive(Default)]
pub(super) struct Titles {
    /// None without a library. There are no songs from this PC to share then.
    paths: Option<Arc<Indexes>>,
    tags: Tags,
    /// The thread that reads the files, from the first song that needs it.
    files: Mutex<Option<mpsc::Sender<(LocalId, PathBuf)>>>,
}

impl Titles {
    pub(super) fn new(paths: Option<Arc<Indexes>>) -> Self {
        Self {
            paths,
            ..Self::default()
        }
    }

    fn tags(&self) -> MutexGuard<'_, HashMap<LocalId, Tag>> {
        self.tags.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the song may go to the other Banana under this title, as far as is known now. Reads no file.
    pub(super) fn own(&self, id: &LocalId, title: &str) -> bool {
        let Some((path, tag_names_file)) = self.paths.as_ref().and_then(|paths| paths.titled(id))
        else {
            return false;
        };
        own_title(&path, title)
            || !title.trim().is_empty()
                && tag_names_file
                    .unwrap_or_else(|| matches!(self.tags().get(id), Some(Tag::Read(true))))
    }

    /// Asks the song's file where the title came from, when only the file can tell. True while the answer is awaited.
    pub(super) fn ask(&self, id: &LocalId, title: &str) -> bool {
        let Some((path, None)) = self.paths.as_ref().and_then(|paths| paths.titled(id)) else {
            return false;
        };
        if own_title(&path, title) {
            return false;
        }
        match self.tags().get(id) {
            Some(Tag::Asked(at)) => return at.elapsed() < READ_WAIT,
            Some(_) => return false,
            None => {}
        }
        self.tags().insert(id.clone(), Tag::Asked(Instant::now()));
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        if files.is_none() {
            *files = read_on_a_thread(Arc::clone(&self.tags));
        }
        let asked = files
            .as_ref()
            .is_some_and(|files| files.send((id.clone(), path)).is_ok());
        if !asked {
            self.tags().insert(id.clone(), Tag::Failed);
        }
        asked
    }

    /// A press on Add tries a file again that could not be read before.
    pub(super) fn again(&self, id: &LocalId) {
        let mut tags = self.tags();
        if matches!(tags.get(id), Some(Tag::Failed)) {
            tags.remove(id);
        }
    }

    /// For one look at the host's queue: like [`Titles::own`], and asks for the first songs, as many as the guests see.
    pub(super) fn own_in_queue(self: &Arc<Self>) -> super::OwnTitle {
        let titles = Arc::clone(self);
        let left = Cell::new(wire::MAX_QUEUE);
        Box::new(move |id, title| {
            if left.get() > 0 {
                left.set(left.get() - 1);
                titles.ask(id, title);
            }
            titles.own(id, title)
        })
    }

    /// The Mash is over: the next one asks the files again.
    pub(super) fn forget(&self) {
        self.tags().clear();
    }
}

fn read_on_a_thread(tags: Tags) -> Option<mpsc::Sender<(LocalId, PathBuf)>> {
    let (files, asked) = mpsc::channel::<(LocalId, PathBuf)>();
    std::thread::Builder::new()
        .name("banana-titles".into())
        .spawn(move || {
            for (id, path) in asked {
                let tag = banana_library::read_tag_names_file(&path).map_or(Tag::Failed, Tag::Read);
                tags.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id, tag);
            }
        })
        .ok()
        .map(|_| files)
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::library_worker::Indexes;
    use banana_library::{ScanCache, scan};
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    struct Music(PathBuf);

    impl Music {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("banana-titles-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("music")).unwrap();
            Self(dir)
        }

        /// A copy of a test file under another name.
        fn add(&self, fixture: &str, name: &str) {
            let from = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../banana-library/tests/fixtures/good")
                .join(fixture);
            fs::copy(from, self.0.join("music").join(name)).unwrap();
        }

        fn scan(&self, previous: &ScanCache) -> ScanCache {
            let roots = [self.0.join("music")];
            let art = self.0.join("art");
            scan(&roots, previous, &art, &AtomicBool::new(false), |_| {}).cache
        }

        /// The library as Banana 0.2.4 saved it: without where a title comes from.
        fn saved_by_0_2_4(&self) -> ScanCache {
            self.scan(&ScanCache::default()).save(&self.0).unwrap();
            let file = self.0.join("library-cache.json");
            let mut saved: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            for record in saved["records"].as_object_mut().unwrap().values_mut() {
                let song = record["track"]["Ok"].as_object_mut().unwrap();
                song.remove("title_tagged");
            }
            fs::write(&file, serde_json::to_vec(&saved).unwrap()).unwrap();
            ScanCache::load(&self.0)
        }
    }

    impl Drop for Music {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A guest in a Mash with this library, and the id and title of each of its songs.
    fn guest(music: &Music, cache: &ScanCache) -> (Listen, Router, Vec<(LocalId, String)>) {
        let (library, paths, art) = cache
            .snapshot(&[music.0.join("music")], &music.0.join("art"))
            .expect("the saved library fits its folder");
        let indexes = Indexes::new();
        indexes.swap(paths, art);
        let mut listen = Listen::new(mpsc::channel().0, None);
        listen.read_titles_from(Some(Arc::clone(&indexes)));
        let sockets = vec![std::net::SocketAddrV4::new(
            std::net::Ipv4Addr::LOCALHOST,
            9,
        )];
        let link = net::join_on(Code::parse("ABC-DEF").expect("a code"), sockets, |_| {})
            .expect("a guest");
        let mut side = following(link);
        side.joined = true;
        side.add_all = true;
        listen.role = Role::Following(Box::new(side));
        let songs = library
            .songs
            .iter()
            .map(|song| {
                (
                    LocalId::parse(&song.id).unwrap(),
                    song.title.as_str().to_owned(),
                )
            })
            .collect();
        (listen, Router::new(banana_host::HostMode::Demo), songs)
    }

    /// Adds the songs in one press, and tells how many went to the host and why the last one that didn't stayed here.
    fn add(
        listen: &mut Listen,
        router: &mut Router,
        songs: &[(LocalId, String)],
    ) -> (u32, Option<&'static str>) {
        let before = own_adds(listen).asked;
        for (n, (id, title)) in songs.iter().enumerate() {
            let song = Song::bounded(title, "Banana Synth", None, Some(1_000));
            listen.handle(
                ListenMsg::Page(PageRequest::Add {
                    song: Box::new(song),
                    local: Some(id.clone()),
                    follows: n + 1 < songs.len(),
                    left: 0,
                }),
                router,
            );
        }
        let start = Instant::now();
        while !own_adds(listen).held.is_empty() {
            assert!(start.elapsed() < Duration::from_secs(20), "no answer");
            std::thread::sleep(Duration::from_millis(5));
            listen.step(router, Instant::now());
        }
        // The host takes what reaches it.
        let adds = own_adds(listen);
        for ask in before + 1..=adds.asked {
            adds.answered(ask, None);
        }
        let answer = adds.answer.expect("the page hears of the press");
        assert_eq!(answer.of as usize, songs.len());
        assert_eq!(answer.taken, adds.asked - before);
        (answer.taken, answer.why)
    }

    fn own_adds(listen: &mut Listen) -> &mut OwnAdds {
        match &mut listen.role {
            Role::Following(following) => &mut following.heard.adds,
            _ => panic!("not a guest"),
        }
    }
    #[test]
    fn a_guest_adds_a_song_whose_title_is_also_its_file_name() {
        let music = Music::new("tagged");
        music.add("tone.mp3", "440 Hz Tone.mp3");
        let cache = music.scan(&ScanCache::default());
        let (mut listen, mut router, songs) = guest(&music, &cache);
        assert_eq!(songs[0].1, "440 Hz Tone", "the tag's title");
        assert_eq!(add(&mut listen, &mut router, &songs), (1, None));
    }

    #[test]
    fn a_song_the_library_named_after_its_file_stays_here() {
        let music = Music::new("untagged");
        music.add("untagged.flac", "Holiday at Sam's 2026.flac");
        let cache = music.scan(&ScanCache::default());
        let (mut listen, mut router, songs) = guest(&music, &cache);
        assert_eq!(songs[0].1, "Holiday at Sam's 2026", "the file's name");
        assert_eq!(add(&mut listen, &mut router, &songs), (0, Some("untitled")));
    }

    #[test]
    fn a_library_saved_by_0_2_4_asks_the_file_of_the_song_that_is_added() {
        let music = Music::new("saved");
        music.add("tone.mp3", "440 Hz Tone.mp3");
        music.add("untagged.flac", "Holiday at Sam's 2026.flac");
        let cache = music.saved_by_0_2_4();
        let (mut listen, mut router, mut songs) = guest(&music, &cache);
        songs.sort_by(|a, b| a.1.cmp(&b.1));
        let (tone, holiday) = (songs[0].clone(), songs[1].clone());
        assert_eq!(tone.1, "440 Hz Tone");
        assert!(!listen.titles.own(&tone.0, &tone.1), "nobody knows yet");
        assert_eq!(
            add(&mut listen, &mut router, std::slice::from_ref(&tone)),
            (1, None)
        );
        assert_eq!(
            add(&mut listen, &mut router, std::slice::from_ref(&holiday)),
            (0, Some("untitled"))
        );
        // One press with both, and a file that is gone: only what the tag names goes.
        fs::remove_file(music.0.join("music").join("440 Hz Tone.mp3")).unwrap();
        assert_eq!(
            add(&mut listen, &mut router, &[tone.clone(), holiday]),
            (1, Some("untitled")),
            "known in this Mash"
        );
        listen.titles.forget();
        assert_eq!(
            add(&mut listen, &mut router, &[tone]),
            (0, Some("untitled")),
            "without its file nobody can tell"
        );
    }

    #[test]
    fn a_file_name_from_before_the_song_got_its_title_stays_here() {
        let music = Music::new("renamed");
        // The queue still holds the song under its file's name; the library has read the new title since.
        music.add("tone.mp3", "Holiday at Sam's 2026.mp3");
        for cache in [music.scan(&ScanCache::default()), music.saved_by_0_2_4()] {
            let (mut listen, mut router, songs) = guest(&music, &cache);
            assert_eq!(songs[0].1, "440 Hz Tone");
            let old = [(songs[0].0.clone(), "Holiday at Sam's 2026".to_owned())];
            assert_eq!(add(&mut listen, &mut router, &old), (0, Some("untitled")));
            assert_eq!(add(&mut listen, &mut router, &songs), (1, None));
        }
    }

    /// Whether the host shares the song with this file once it plays, and the titles its guests see up next.
    fn hosted(fixture: &str, name: &str) -> (Option<String>, bool, Vec<String>) {
        let music = Music::new(name);
        music.add(
            fixture,
            &format!("{name}.{}", fixture.rsplit('.').next().unwrap()),
        );
        let cache = music.saved_by_0_2_4();
        let (mut listen, _, songs) = guest(&music, &cache);
        let (library, _, _) = cache
            .snapshot(&[music.0.join("music")], &music.0.join("art"))
            .unwrap();
        let engine = banana_playback::FakePlaybackEngine::new(Default::default());
        let mut router = Router::with_local(Box::new(engine), library);
        let track = router.local_songs().next().expect("the song").clone();
        assert_eq!(track.title.as_str(), songs[0].1);
        for command in [
            Command::PlayNow {
                track: track.clone(),
                origin: Origin::Pick,
            },
            Command::AddToEnd { track },
        ] {
            router.relay(Inbound::Command(command));
        }
        super::super::tests::hosting(&mut listen);
        listen.host_event(0, Event::Joined, &mut router);
        let start = Instant::now();
        let mut now = start;
        loop {
            listen.step(&mut router, now);
            let Role::Leading(leading) = &listen.role else {
                panic!("not hosting");
            };
            if leading.announced && now > start + Duration::from_secs(5) {
                let next = leading.share.sent.iter().flatten();
                return (
                    leading.song.as_ref().map(|song| song.title.clone()),
                    leading.untitled,
                    next.map(|queued| queued.song.title.clone()).collect(),
                );
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no song");
            std::thread::sleep(Duration::from_millis(5));
            now += Duration::from_millis(50);
        }
    }

    #[test]
    fn a_host_shares_a_song_whose_title_is_also_its_file_name() {
        let tone = "440 Hz Tone".to_owned();
        assert_eq!(
            hosted("tone.mp3", "440 Hz Tone"),
            (Some(tone.clone()), false, vec![tone])
        );
        assert_eq!(
            hosted("untagged.flac", "Holiday at Sam's 2026"),
            (None, true, Vec::new())
        );
    }
}
