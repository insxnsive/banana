//! Installing, updating and removing official add-ons, against a stand-in for GitHub and for the signature. The real
//! signature check is tested in banana-addon, on a real release.

use super::super::install::{Installer, Releases, Reply};
use super::*;
use sha2::{Digest, Sha256};

const ID: &str = "soundcloud-web";
const REPO: &str = "banana-music/banana-soundcloud";
const LATEST: &str = "https://github.com/banana-music/banana-soundcloud/releases/latest";
const RELEASES: &str = "https://github.com/banana-music/banana-soundcloud/releases";
const EXE: &str = "banana-soundcloud.exe";

/// Stands in for the release signature: the list's hash, twice, to have a signature's length.
fn stand_in(message: &[u8]) -> Vec<u8> {
    let hash = Sha256::digest(message);
    [hash.as_slice(), hash.as_slice()].concat()
}

fn signed(message: &[u8], signature: &[u8]) -> bool {
    signature == stand_in(message)
}

fn asset(tag: &str, name: &str) -> String {
    format!("https://github.com/{REPO}/releases/download/{tag}/{name}")
}

#[derive(Clone)]
enum Answer {
    Body(u16, Vec<u8>),
    Redirect(String),
    Offline,
    /// Sends nothing and never ends.
    Stall,
}

/// What the stand-in serves, and every address it was asked for.
#[derive(Clone, Default)]
struct FakeGitHub {
    answers: Arc<Mutex<HashMap<String, Answer>>>,
    asked: Arc<Mutex<Vec<String>>>,
    /// While held, no request is answered.
    gate: Arc<Mutex<()>>,
}

struct Never(mpsc::Receiver<()>);

impl Read for Never {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        let _ = self.0.recv();
        Ok(0)
    }
}

impl Releases for FakeGitHub {
    fn get(&self, url: &str, _accept: &str) -> io::Result<Reply> {
        self.asked.lock().unwrap().push(url.to_owned());
        drop(self.gate.lock());
        let answer = self.answers.lock().unwrap().get(url).cloned();
        let (status, location, body): (u16, Option<String>, Box<dyn Read + Send>) = match answer {
            None => (404, None, Box::new(io::empty())),
            Some(Answer::Body(status, body)) => (status, None, Box::new(io::Cursor::new(body))),
            Some(Answer::Redirect(to)) => (302, Some(to), Box::new(io::empty())),
            Some(Answer::Offline) => return Err(io::Error::other("offline")),
            Some(Answer::Stall) => {
                let (sender, receiver) = mpsc::channel();
                // Kept for the life of the test process, so the read stays blocked.
                std::mem::forget(sender);
                (200, None, Box::new(Never(receiver)))
            }
        };
        Ok(Reply {
            status,
            location,
            body,
        })
    }
}

/// A release as the add-on repository builds it.
struct Release {
    tag: String,
    manifest: Value,
    exe: Vec<u8>,
}

impl Release {
    fn new(version: &str, exe: &[u8]) -> Self {
        Self {
            tag: format!("v{version}"),
            manifest: json!({
                "schema": 1, "id": ID, "name": "SoundCloud (unofficial)", "version": version, "kind": "provider",
                "disclaimer": "Probably not allowed by the service. Use at your own risk.",
                "provider": {"source": "soundcloud", "executable": format!("bin/{EXE}"), "capabilities": ["search"]}
            }),
            exe: exe.to_vec(),
        }
    }

    fn files(&self) -> [(&'static str, String, Vec<u8>); 2] {
        [
            (EXE, format!("bin/{EXE}"), self.exe.clone()),
            (
                "addon.json",
                "addon.json".into(),
                serde_json::to_vec(&self.manifest).unwrap(),
            ),
        ]
    }

    fn index(&self) -> Vec<u8> {
        let files: Vec<Value> = self
            .files()
            .iter()
            .map(|(name, path, bytes)| {
                let hash: String = Sha256::digest(bytes)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                json!({"asset": name, "path": path, "size": bytes.len(), "sha256": hash})
            })
            .collect();
        serde_json::to_vec(&json!({
            "schema": 1, "id": ID, "version": self.manifest["version"], "files": files
        }))
        .unwrap()
    }

    /// Makes this the newest release.
    fn publish(&self, github: &FakeGitHub) {
        let index = self.index();
        let mut served = vec![
            ("banana-addon.json".to_owned(), index.clone()),
            ("banana-addon.json.sig".to_owned(), stand_in(&index)),
        ];
        served.extend(
            self.files()
                .map(|(name, _, bytes)| (name.to_owned(), bytes)),
        );
        let mut answers = github.answers.lock().unwrap();
        let tagged = format!("{RELEASES}/tag/{}", self.tag);
        answers.insert(LATEST.into(), Answer::Redirect(tagged));
        for (name, bytes) in served {
            answers.insert(asset(&self.tag, &name), Answer::Body(200, bytes));
        }
    }
}

fn set(github: &FakeGitHub, url: &str, answer: Answer) {
    github.answers.lock().unwrap().insert(url.into(), answer);
}

/// How long a download may send nothing: enough for a slow computer, and still short for the tests of one that stalls.
const IDLE: Duration = Duration::from_secs(2);

/// A supervisor that installs from `github`, with a fake process for the official SoundCloud add-on.
fn harness(tag: &str, github: &FakeGitHub) -> Harness {
    let mut harness = Harness::with_fakes(tag, &[], &[(ID, hello_search)]);
    harness.addons.installer =
        Some(Installer::new(Arc::new(github.clone()), signed).idle_timeout(IDLE));
    harness.addons.start(harness.now);
    harness
}

fn view_of<'a>(out: &'a [Outbound], id: &str) -> &'a AddonView {
    list(out)
        .unwrap()
        .iter()
        .find(|view| view.id == id)
        .unwrap()
}

impl Harness {
    fn install(&mut self, id: &str) -> Vec<Outbound> {
        self.request(AddonRequest::Install { id: id.into() })
    }

    /// Installs and waits for the install thread.
    fn installed(&mut self, id: &'static str) -> Vec<Outbound> {
        let out = self.install(id);
        assert_eq!(state_of(&out, id), Some((AddonState::Installing, None)));
        self.until(|out| {
            state_of(out, id).is_some_and(|(state, _)| state != AddonState::Installing)
        })
    }

    fn exe(&self) -> Option<Vec<u8>> {
        std::fs::read(self.folder(ID).join("bin").join(EXE)).ok()
    }

    /// Every entry of the add-ons folder, staging and replaced folders included.
    fn entries(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self._scratch.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

impl Harness {
    /// The program hash the user's choice is pinned to, if the add-on is on.
    fn pinned(&self, id: &str) -> Option<String> {
        self.store
            .saved()?
            .get("enabled")?
            .get(id)?
            .as_str()
            .map(str::to_owned)
    }
}

#[test]
fn installing_an_official_add_on_turns_it_on() {
    let github = FakeGitHub::default();
    let release = Release::new("0.2.0", b"first program");
    release.publish(&github);
    let mut harness = harness("install", &github);
    // Nothing is fetched until the user asks.
    harness.request(AddonRequest::Refresh);
    assert!(github.asked.lock().unwrap().is_empty());

    let out = harness.installed(ID);
    assert!(
        list(&out)
            .unwrap()
            .iter()
            .any(|view| view.id == ID && view.official)
    );
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.exe().as_deref(), Some(&b"first program"[..]));
    assert_eq!(harness.entries(), [ID]);
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
    // The choice is pinned to the program that was just checked.
    assert_eq!(harness.pinned(ID), Some(hex(b"first program")));
    assert_eq!(
        *github.asked.lock().unwrap(),
        [
            LATEST.to_owned(),
            asset("v0.2.0", "banana-addon.json"),
            asset("v0.2.0", "banana-addon.json.sig"),
            asset("v0.2.0", EXE),
            asset("v0.2.0", "addon.json"),
        ]
    );

    // Turned off and on again by hand, it still works.
    harness.switch(ID, false);
    harness.switch(ID, true);
    harness.until(has_state(ID, AddonState::On));
}

#[test]
fn a_first_install_turns_soundcloud_on_home_on_only_when_the_release_has_home() {
    for (capabilities, turned_on) in [
        (json!(["search"]), None),
        (json!(["search", "home"]), Some(true)),
    ] {
        let github = FakeGitHub::default();
        let mut release = Release::new("0.2.0", b"first program");
        release.manifest["provider"]["capabilities"] = capabilities;
        release.publish(&github);
        let mut harness = harness("first-home", &github);
        harness.installed(ID);
        assert_eq!(harness.addons.take_soundcloud_change(), turned_on);
    }
}

#[test]
fn an_update_of_a_running_add_on_keeps_it_on_with_the_new_program() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("update", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    Release::new("0.3.0", b"second program").publish(&github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 2);
    assert_eq!(harness.exe().as_deref(), Some(&b"second program"[..]));
    assert_eq!(harness.entries(), [ID]);
    assert_eq!(harness.pinned(ID), Some(hex(b"second program")));
    // Its data stays: an update is not an uninstall.
    assert!(harness.spy.removed.lock().unwrap().is_empty());
}

#[test]
fn an_update_that_keeps_the_executable_also_keeps_the_add_on_on() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let mut harness = harness("same-exe", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    Release::new("0.3.0", b"the program").publish(&github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 2);
}

#[test]
fn an_update_of_an_add_on_that_was_off_leaves_it_off() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("update-off", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    harness.switch(ID, false);

    Release::new("0.3.0", b"second program").publish(&github);
    let out = harness.installed(ID);
    assert_eq!(state_of(&out, ID), Some((AddonState::Off, None)));
    assert_eq!(harness.exe().as_deref(), Some(&b"second program"[..]));
    assert_eq!(harness.pinned(ID), None);
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 0);
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
}

#[test]
fn files_changed_any_other_way_than_an_install_are_still_found_and_stay_stopped() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("changed-by-hand", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    let saved = harness.store.read().unwrap().unwrap();
    harness.addons.shutdown();

    // The next launch finds the program different from the one that was checked: nothing starts it.
    let mut again = Harness::new("changed-by-hand-2", &[(ID, "soundcloud", hello_only)]);
    again.store.write_atomic(&saved).unwrap();
    std::fs::write(again.folder(ID).join("bin/addon.exe"), b"edited by hand").unwrap();
    let out = again.addons.start(again.now);
    assert_eq!(state_of(&out, ID), Some((AddonState::Changed, None)));
    assert_eq!(again.spy.launches.load(Ordering::SeqCst), 0);
}

#[test]
fn the_same_or_an_older_release_changes_nothing() {
    let github = FakeGitHub::default();
    Release::new("0.3.0", b"current program").publish(&github);
    let mut harness = harness("same", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    for release in [
        Release::new("0.3.0", b"current program"),
        // A signed but older release served as the newest one.
        Release::new("0.2.0", b"old program"),
    ] {
        release.publish(&github);
        github.asked.lock().unwrap().clear();
        let out = harness.installed(ID);
        assert_eq!(state_of(&out, ID), Some((AddonState::On, None)));
        assert_eq!(view_of(&out, ID).notice, Some("upToDate"));
        assert_eq!(harness.exe().as_deref(), Some(&b"current program"[..]));
        // The listing, the file list and its signature; no file.
        assert_eq!(github.asked.lock().unwrap().len(), 3);
    }
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);
    // The notice answered that request only.
    let out = harness.request(AddonRequest::Refresh);
    assert_eq!(view_of(&out, ID).notice, None);
}

#[test]
fn an_old_signed_release_served_as_latest_is_not_freshly_installed() {
    let github = FakeGitHub::default();
    let mut harness = harness("fresh-old", &github);
    for version in ["0.1.0", "0.1.1", "0.1.9"] {
        Release::new(version, b"old program").publish(&github);
        github.asked.lock().unwrap().clear();
        let out = harness.installed(ID);
        assert_eq!(
            state_of(&out, ID),
            Some((AddonState::Available, Some("tooOld"))),
            "{version}"
        );
        assert_eq!(view_of(&out, ID).version, "", "{version}");
        assert_eq!(harness.exe(), None, "{version}");
        assert!(
            harness.entries().is_empty(),
            "{version}: nothing is left on disk"
        );
        assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 0, "{version}");
        // Only the listing, the file list and its signature were read; no add-on file was downloaded.
        let asked = github.asked.lock().unwrap();
        assert_eq!(asked.as_slice(), &check_asks(&format!("v{version}"))[..3]);
    }
    // The allowed release installs and turns on as before.
    Release::new("0.2.0", b"new program").publish(&github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.exe().as_deref(), Some(&b"new program"[..]));
    assert!(harness.addons.is_verified(ID));
}

#[test]
fn a_working_install_is_left_alone_when_an_old_release_is_republished() {
    let github = FakeGitHub::default();
    Release::new("0.3.0", b"current program").publish(&github);
    let mut harness = harness("republished-old", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    Release::new("0.1.1", b"old program").publish(&github);
    github.asked.lock().unwrap().clear();
    let out = harness.installed(ID);
    assert_eq!(state_of(&out, ID), Some((AddonState::On, None)));
    assert_eq!(view_of(&out, ID).notice, Some("upToDate"));
    assert_eq!(harness.exe().as_deref(), Some(&b"current program"[..]));
    assert_eq!(
        *github.asked.lock().unwrap(),
        check_asks("v0.1.1")[..3],
        "the working install is not downloaded again"
    );
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);
    let out = harness.check(false);
    assert!(list(&out).is_none_or(|views| views.iter().all(|view| !view.update)));
    assert!(!view_of(&harness.addons.views(), ID).update);
}

#[test]
fn an_old_install_from_before_the_floor_keeps_working_and_updates_to_an_allowed_release() {
    let github = FakeGitHub::default();
    let old = Release::new("0.1.0", b"old program");
    old.publish(&github);
    let mut harness = Harness::with_fakes("old-before-floor", &[], &[(ID, hello_search)]);
    // An add-on installed by a Banana before the floor existed: 0.1.0 on disk and turned on.
    for (_, path, bytes) in old.files() {
        let file = harness.folder(ID).join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, bytes).unwrap();
    }
    harness.addons.enabled.turn_on(ID, hex(b"old program"));
    let _ = harness.addons.save();
    let out = harness.addons.start(harness.now);
    assert_eq!(state_of(&out, ID), Some((AddonState::Starting, None)));
    let out = harness.until(has_state(ID, AddonState::On));
    assert_eq!(state_of(&out, ID), Some((AddonState::On, None)));
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);
    harness.addons.installer =
        Some(Installer::new(Arc::new(github.clone()), signed).idle_timeout(IDLE));

    // 0.1.1 is newer than what is installed but below the floor: it is not offered as an update.
    Release::new("0.1.1", b"still old program").publish(&github);
    let out = harness.check(false);
    assert!(list(&out).is_none_or(|views| views.iter().all(|view| !view.update)));
    assert!(!view_of(&harness.addons.views(), ID).update);
    // Even asked for, the old release is refused and the running add-on is untouched with the plain reason on it.
    let out = harness.installed(ID);
    assert_eq!(state_of(&out, ID), Some((AddonState::On, Some("tooOld"))));
    assert_eq!(harness.exe().as_deref(), Some(&b"old program"[..]));
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);

    // Once the allowed 0.2.0 release is latest, the check offers it and the update installs and starts.
    Release::new("0.2.0", b"new program").publish(&github);
    let out = harness.check(false);
    assert!(view_of(&out, ID).update);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.exe().as_deref(), Some(&b"new program"[..]));
    assert!(harness.addons.is_verified(ID));
}

#[test]
fn every_way_a_release_can_be_wrong_installs_nothing_and_says_which_kind() {
    let good = || Release::new("0.2.0", b"the program");
    let exe = asset("v0.2.0", EXE);
    type Break = Box<dyn Fn(&FakeGitHub)>;
    let cases: Vec<(&str, &str, Break)> = vec![
        (
            "no release yet",
            "notPublished",
            Box::new(|github| set(github, LATEST, Answer::Redirect(RELEASES.into()))),
        ),
        (
            "no repository",
            "notPublished",
            Box::new(|github| set(github, LATEST, Answer::Body(404, Vec::new()))),
        ),
        (
            "too many requests",
            "rateLimited",
            Box::new(|github| set(github, LATEST, Answer::Body(429, Vec::new()))),
        ),
        (
            "not allowed",
            "refused",
            Box::new(|github| set(github, LATEST, Answer::Body(403, Vec::new()))),
        ),
        (
            "offline",
            "unreachable",
            Box::new(|github| set(github, LATEST, Answer::Offline)),
        ),
        (
            "moved repository",
            "downloadFailed",
            Box::new(|github| {
                let elsewhere = "https://github.com/someone/else/releases/tag/v0.2.0";
                set(github, LATEST, Answer::Redirect(elsewhere.into()));
            }),
        ),
        (
            "a page instead of a redirect",
            "downloadFailed",
            Box::new(|github| set(github, LATEST, Answer::Body(200, b"<html>".to_vec()))),
        ),
        (
            "a tag that is not one",
            "badPackage",
            Box::new(|github| {
                let odd = format!("{RELEASES}/tag/v0.2.0/../../../evil");
                set(github, LATEST, Answer::Redirect(odd));
            }),
        ),
        (
            "no file list",
            "badPackage",
            Box::new(|github| {
                let list = asset("v0.2.0", "banana-addon.json");
                set(github, &list, Answer::Body(404, Vec::new()));
            }),
        ),
        (
            "another signature",
            "badSignature",
            Box::new(|github| {
                set(
                    github,
                    &asset("v0.2.0", "banana-addon.json.sig"),
                    Answer::Body(200, vec![1; 64]),
                );
            }),
        ),
        (
            "signature too long",
            "badSignature",
            Box::new(|github| {
                set(
                    github,
                    &asset("v0.2.0", "banana-addon.json.sig"),
                    Answer::Body(200, vec![1; 65]),
                );
            }),
        ),
        (
            "file list changed",
            "badSignature",
            Box::new(|github| {
                let other = Release::new("0.2.0", b"something else").index();
                set(
                    github,
                    &asset("v0.2.0", "banana-addon.json"),
                    Answer::Body(200, other),
                );
            }),
        ),
        (
            "file list too big",
            "badPackage",
            Box::new(|github| {
                set(
                    github,
                    &asset("v0.2.0", "banana-addon.json"),
                    Answer::Body(200, vec![b' '; 70_000]),
                );
            }),
        ),
        (
            "wrong content",
            "badPackage",
            Box::new({
                let exe = exe.clone();
                move |github| set(github, &exe, Answer::Body(200, b"the progrAm".to_vec()))
            }),
        ),
        (
            "file longer than listed",
            "badPackage",
            Box::new({
                let exe = exe.clone();
                move |github| {
                    set(
                        github,
                        &exe,
                        Answer::Body(200, b"the program and more".to_vec()),
                    )
                }
            }),
        ),
        (
            "file cut short",
            "badPackage",
            Box::new({
                let exe = exe.clone();
                move |github| set(github, &exe, Answer::Body(200, b"the".to_vec()))
            }),
        ),
        (
            "listed asset missing",
            "badPackage",
            Box::new({
                let exe = exe.clone();
                move |github| set(github, &exe, Answer::Body(404, Vec::new()))
            }),
        ),
        (
            "too many requests for a file",
            "rateLimited",
            Box::new({
                let exe = exe.clone();
                move |github| set(github, &exe, Answer::Body(429, Vec::new()))
            }),
        ),
        (
            "redirect off GitHub",
            "downloadFailed",
            Box::new({
                let exe = exe.clone();
                move |github| {
                    set(
                        github,
                        &exe,
                        Answer::Redirect("https://example.invalid/a.exe".into()),
                    );
                    set(
                        github,
                        "https://example.invalid/a.exe",
                        Answer::Body(200, b"the program".to_vec()),
                    );
                }
            }),
        ),
        (
            "redirects without end",
            "downloadFailed",
            Box::new({
                let exe = exe.clone();
                move |github| set(github, &exe, Answer::Redirect(exe_again()))
            }),
        ),
        (
            "a download that stalls",
            "downloadFailed",
            Box::new({
                let exe = exe.clone();
                move |github| set(github, &exe, Answer::Stall)
            }),
        ),
    ];
    for (what, problem, break_it) in cases {
        let github = FakeGitHub::default();
        good().publish(&github);
        break_it(&github);
        let mut harness = harness(&format!("bad-{}", what.replace(' ', "-")), &github);
        let out = harness.installed(ID);
        assert_eq!(
            state_of(&out, ID),
            Some((AddonState::Available, Some(problem))),
            "{what}"
        );
        assert!(
            harness.entries().is_empty(),
            "{what}: {:?}",
            harness.entries()
        );
        assert!(
            github
                .asked
                .lock()
                .unwrap()
                .iter()
                .all(|url| !url.starts_with("https://example.invalid")),
            "{what}"
        );
    }
}

fn exe_again() -> String {
    asset("v0.2.0", EXE)
}

#[test]
fn a_redirect_to_a_github_download_host_is_followed() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let stored = "https://release-assets.githubusercontent.com/file?token=abc%2F1";
    set(
        &github,
        &asset("v0.2.0", EXE),
        Answer::Redirect(stored.into()),
    );
    set(&github, stored, Answer::Body(200, b"the program".to_vec()));
    let mut harness = harness("redirect", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.exe().as_deref(), Some(&b"the program"[..]));
}

#[test]
fn a_release_whose_manifest_is_not_the_listed_add_on_is_refused() {
    for (what, change, problem) in [
        ("another id", ("id", json!("other")), "badPackage"),
        ("another version", ("version", json!("9.9.9")), "badPackage"),
        // A field this Banana does not know: written for a newer one, not damaged.
        ("unknown field", ("extra", json!(true)), "newerSchema"),
        (
            "unknown capability",
            (
                "provider",
                json!({"source": "soundcloud", "executable": format!("bin/{EXE}"), "capabilities": ["browse", "teleport"]}),
            ),
            "newerSchema",
        ),
    ] {
        let github = FakeGitHub::default();
        let mut release = Release::new("0.2.0", b"the program");
        let (field, value) = change;
        release.manifest[field] = value;
        // The list still says 0.2.0, so only the manifest is wrong.
        let listed = json!("0.2.0");
        let mut index: Value = serde_json::from_slice(&release.index()).unwrap();
        index["version"] = listed;
        release.publish(&github);
        let index = serde_json::to_vec(&index).unwrap();
        set(
            &github,
            &asset("v0.2.0", "banana-addon.json.sig"),
            Answer::Body(200, stand_in(&index)),
        );
        set(
            &github,
            &asset("v0.2.0", "banana-addon.json"),
            Answer::Body(200, index),
        );
        let mut harness = harness(&format!("manifest-{}", what.replace(' ', "-")), &github);
        let out = harness.installed(ID);
        assert_eq!(
            state_of(&out, ID),
            Some((AddonState::Available, Some(problem))),
            "{what}"
        );
        assert!(harness.entries().is_empty(), "{what}");
    }
}

#[test]
fn a_failed_update_leaves_the_add_on_running_with_the_reason_on_it() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("failed-update", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    set(&github, LATEST, Answer::Offline);
    let out = harness.installed(ID);
    assert_eq!(
        state_of(&out, ID),
        Some((AddonState::On, Some("unreachable")))
    );
    assert_eq!(harness.exe().as_deref(), Some(&b"first program"[..]));
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);
    // Switching it clears the old reason.
    let out = harness.switch(ID, false);
    assert_eq!(state_of(&out, ID), Some((AddonState::Off, None)));
}

#[test]
fn an_add_on_that_crashed_during_a_failed_update_is_started_again() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let mut harness = harness("crash-in-update", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    let slot = harness.addons.slots.get_mut(ID).unwrap();
    slot.running.as_mut().unwrap().process.kill();
    harness.addons.tick(harness.now);

    set(&github, LATEST, Answer::Offline);
    harness.install(ID);
    let due = harness.now + RESTART_PAUSES[0];
    harness.addons.tick(due);
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
    harness.until(has_state(ID, AddonState::Failed));
    harness.addons.tick(due);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 2);
}

#[test]
fn installs_run_one_at_a_time_and_the_switch_and_uninstall_wait() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("one-at-a-time", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    let saved = harness.store.saved();
    Release::new("0.3.0", b"second program").publish(&github);
    github.asked.lock().unwrap().clear();

    let held = github.gate.lock().unwrap();
    harness.install(ID);
    harness.install("spotify-librespot");
    // Asking twice queues once.
    let out = harness.install("spotify-librespot");
    for id in [ID, "spotify-librespot"] {
        assert_eq!(state_of(&out, id), Some((AddonState::Installing, None)));
    }
    assert_eq!(harness.addons.installing.len(), 2);
    let out = harness.switch(ID, true);
    assert_eq!(state_of(&out, ID), Some((AddonState::Installing, None)));
    let out = harness.uninstall(ID);
    assert_eq!(state_of(&out, ID), Some((AddonState::Installing, None)));
    assert_eq!(harness.store.saved(), saved);
    drop(held);

    harness.until(|out| {
        state_of(out, "spotify-librespot").is_some_and(|(state, _)| state == AddonState::Available)
    });
    assert_eq!(harness.exe().as_deref(), Some(&b"second program"[..]));
    // The second one was asked for only after every file of the first.
    let asked = github.asked.lock().unwrap();
    assert_eq!(asked.len(), 6);
    assert!(
        asked[..5]
            .iter()
            .all(|url| url.contains("banana-soundcloud"))
    );
    assert!(asked[5].contains("banana-spotify"));
}

#[test]
fn uninstall_stops_the_add_on_and_removes_its_folder_choice_and_data() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let mut harness = harness("remove", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    let out = harness.uninstall(ID);
    assert_eq!(state_of(&out, ID), Some((AddonState::Available, None)));
    assert!(harness.entries().is_empty());
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 0);
    assert_eq!(*harness.spy.removed.lock().unwrap(), [ID]);
    assert_eq!(harness.store.saved().unwrap(), json!({"enabled": {}}));

    // Installed again it is a new install, and an install turns it on.
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 2);
}

#[test]
fn a_copied_in_add_on_can_be_uninstalled_and_is_not_official() {
    let mut harness = Harness::new("manual", &[("mine", "soundcloud", hello_only)]);
    let out = harness.addons.start(harness.now);
    assert!(
        list(&out)
            .unwrap()
            .iter()
            .any(|view| view.id == "mine" && !view.official)
    );
    let out = harness.uninstall("mine");
    assert_eq!(state_of(&out, "mine"), None);
    assert!(harness.entries().is_empty());
}

impl Harness {
    /// The executable hash recorded for the add-on as installed from a signed release, if any.
    fn verified_hash(&self, id: &str) -> Option<String> {
        self.store
            .saved()?
            .get("verified")?
            .get(id)?
            .get("executable")?
            .as_str()
            .map(str::to_owned)
    }
}

#[test]
fn an_install_records_the_signed_program_and_only_that_program_counts_as_official() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("verified", &github);
    assert!(!harness.addons.is_verified(ID));
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert!(harness.addons.is_verified(ID));
    assert_eq!(harness.verified_hash(ID), Some(hex(b"first program")));

    // Turned off and on again, the same program is still the signed one.
    harness.switch(ID, false);
    assert!(
        !harness.addons.is_verified(ID),
        "a stopped add-on proves nothing"
    );
    harness.switch(ID, true);
    harness.until(has_state(ID, AddonState::On));
    assert!(harness.addons.is_verified(ID));

    // An update records its own program, and an update of an add-on that was off records it too.
    Release::new("0.3.0", b"second program").publish(&github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert!(harness.addons.is_verified(ID));
    assert_eq!(harness.verified_hash(ID), Some(hex(b"second program")));
    harness.switch(ID, false);
    Release::new("0.4.0", b"third program").publish(&github);
    harness.installed(ID);
    assert_eq!(harness.verified_hash(ID), Some(hex(b"third program")));
    harness.switch(ID, true);
    harness.until(has_state(ID, AddonState::On));
    assert!(harness.addons.is_verified(ID));
}

#[test]
fn a_failed_or_refused_release_records_nothing() {
    let github = FakeGitHub::default();
    let release = Release::new("0.2.0", b"first program");
    release.publish(&github);
    // The program on offer is not the one the signed list names.
    set(
        &github,
        &asset("v0.2.0", EXE),
        Answer::Body(200, b"a different program".to_vec()),
    );
    let mut harness = harness("verified-refused", &github);
    let out = harness.installed(ID);
    assert_eq!(
        state_of(&out, ID).map(|(state, _)| state),
        Some(AddonState::Available)
    );
    assert_eq!(harness.verified_hash(ID), None);
    assert!(!harness.addons.is_verified(ID));
}

#[test]
fn files_changed_by_hand_after_an_install_never_count_as_official() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("verified-edited", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    let saved = harness.store.read().unwrap().unwrap();
    harness.addons.shutdown();

    let mut again = Harness::new("verified-edited-2", &[(ID, "soundcloud", hello_only)]);
    again.store.write_atomic(&saved).unwrap();
    std::fs::write(again.folder(ID).join("bin/addon.exe"), b"edited by hand").unwrap();
    let out = again.addons.start(again.now);
    assert_eq!(state_of(&out, ID), Some((AddonState::Changed, None)));
    // The user may still turn it on, as with any add-on. It runs, but not as the signed release.
    again.switch(ID, true);
    again.until(has_state(ID, AddonState::On));
    assert!(!again.addons.is_verified(ID));
}

#[test]
fn a_copied_in_folder_with_an_official_id_is_not_official() {
    let mut harness = Harness::new("verified-copied", &[(ID, "soundcloud", hello_only)]);
    let out = harness.addons.start(harness.now);
    // Its id is in Banana's list, so the page lists it as an official add-on.
    assert!(view_of(&out, ID).official);
    harness.switch(ID, true);
    harness.until(has_state(ID, AddonState::On));
    assert!(!harness.addons.is_verified(ID));
    assert_eq!(harness.verified_hash(ID), None);
    assert!(harness.pinned(ID).is_some());
}

#[test]
fn uninstalling_forgets_the_release_record_so_a_copy_put_there_later_is_not_official() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let mut harness = harness("verified-uninstall", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert!(harness.verified_hash(ID).is_some());

    harness.uninstall(ID);
    assert_eq!(harness.verified_hash(ID), None);
    assert_eq!(harness.store.saved().unwrap(), json!({"enabled": {}}));
    assert!(!harness.addons.is_verified(ID));
}

#[test]
fn only_the_hash_the_signed_list_names_for_the_executable_can_be_recorded() {
    use super::super::install::{Failure, signed_executable};
    let scratch = Scratch::new("signed-executable");
    let file = scratch.0.join(EXE);
    std::fs::write(&file, b"the program").unwrap();
    let relative = std::path::Path::new("bin").join(EXE);
    let index = |path: &std::path::Path, bytes: &[u8]| banana_addon::PackageIndex {
        version: "0.2.0".into(),
        files: vec![banana_addon::PackageFile {
            asset: EXE.into(),
            path: path.to_path_buf(),
            size: bytes.len() as u64,
            sha256: hex(bytes),
        }],
    };
    // The record is the list's hash, found on disk. Windows does not tell `Bin` from `bin`.
    let upper = std::path::Path::new("Bin").join(EXE);
    assert_eq!(
        signed_executable(&file, &upper, &index(&relative, b"the program")),
        Ok(hex(b"the program"))
    );
    // A file that differs from the list, and an executable the list does not name, are refused.
    assert_eq!(
        signed_executable(&file, &relative, &index(&relative, b"other bytes")),
        Err(Failure::Package)
    );
    assert_eq!(
        signed_executable(
            &file,
            &relative,
            &index(std::path::Path::new("other.exe"), b"the program")
        ),
        Err(Failure::Package)
    );
}

#[test]
fn files_changed_beside_the_program_after_an_install_stop_it_counting_as_official() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let mut harness = harness("launch-package", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    let folder = harness.folder(ID);
    let manifest = std::fs::read(folder.join("addon.json")).unwrap();
    let library = folder.join("bin").join("version.dll");
    let restart = |harness: &mut Harness| {
        harness.switch(ID, false);
        let out = harness.switch(ID, true);
        if !has_state(ID, AddonState::On)(&out) {
            harness.until(has_state(ID, AddonState::On));
        }
    };

    // The program is untouched, so the add-on still runs; it only loses what is reserved for the release.
    std::fs::write(&library, b"planted").unwrap();
    restart(&mut harness);
    assert!(!harness.addons.is_verified(ID));
    assert!(view_of(&harness.addons.views(), ID).unverified);

    std::fs::remove_file(&library).unwrap();
    restart(&mut harness);
    assert!(harness.addons.is_verified(ID));

    // A listed file that is not the program counts too.
    std::fs::write(
        folder.join("addon.json"),
        [manifest, b" ".to_vec()].concat(),
    )
    .unwrap();
    restart(&mut harness);
    assert!(!harness.addons.is_verified(ID));

    // Reinstall puts the release back.
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert!(harness.addons.is_verified(ID));
}

/// An add-on as an earlier Banana left it: the release's files are installed and on, with no record.
fn installed_before_the_record(tag: &str, github: &FakeGitHub) -> Harness {
    Release::new("0.2.0", b"the program").publish(github);
    let mut harness = harness(tag, github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert!(harness.addons.enabled.forget_verified(ID));
    harness.switch(ID, false);
    let out = harness.switch(ID, true);
    let out = if has_state(ID, AddonState::On)(&out) {
        out
    } else {
        harness.until(has_state(ID, AddonState::On))
    };
    assert!(view_of(&out, ID).unverified);
    assert!(!harness.addons.is_verified(ID));
    harness
}

fn exe_downloads(github: &FakeGitHub) -> usize {
    let asked = github.asked.lock().unwrap();
    asked.iter().filter(|url| url.ends_with(EXE)).count()
}

#[test]
fn reinstall_verifies_a_current_install_without_downloading_it_again() {
    let github = FakeGitHub::default();
    let mut harness = installed_before_the_record("migrate", &github);
    let downloads = exe_downloads(&github);
    let launches = harness.spy.launches.load(Ordering::SeqCst);

    harness.installed(ID);
    let out = harness.addons.views();
    assert_eq!(view_of(&out, ID).notice, Some("upToDate"));
    harness.until(has_state(ID, AddonState::On));
    assert!(harness.addons.is_verified(ID));
    assert!(!view_of(&harness.addons.views(), ID).unverified);
    assert_eq!(harness.verified_hash(ID), Some(hex(b"the program")));
    assert_eq!(exe_downloads(&github), downloads);
    // The running process started without the record, so it started again.
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), launches + 1);
}

#[test]
fn reinstall_replaces_a_folder_holding_more_than_the_release_before_verifying_it() {
    let github = FakeGitHub::default();
    let mut harness = installed_before_the_record("migrate-extra", &github);
    let extra = harness.folder(ID).join("bin").join("planted.dll");
    std::fs::write(&extra, b"not part of the release").unwrap();
    let downloads = exe_downloads(&github);

    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert!(!extra.exists());
    assert_eq!(exe_downloads(&github), downloads + 1);
    assert!(harness.addons.is_verified(ID));
}

#[test]
fn a_version_later_than_the_release_is_left_alone_and_gets_no_record() {
    let github = FakeGitHub::default();
    let mut harness = installed_before_the_record("migrate-later", &github);
    std::fs::write(
        harness.folder(ID).join("addon.json"),
        serde_json::to_vec(&Release::new("0.3.0", b"").manifest).unwrap(),
    )
    .unwrap();

    harness.installed(ID);
    assert_eq!(
        view_of(&harness.addons.views(), ID).notice,
        Some("upToDate")
    );
    assert_eq!(harness.verified_hash(ID), None);
    assert!(!harness.addons.is_verified(ID));
    assert!(view_of(&harness.addons.views(), ID).unverified);
}

#[test]
fn folders_left_by_an_interrupted_install_are_removed_at_start() {
    let mut harness = Harness::new("leftovers", &[("mine", "soundcloud", hello_only)]);
    for name in [
        ".install-soundcloud-web-1",
        ".old-soundcloud-web-1",
        ".old-mine-1-a-0",
        ".removed-soundcloud-web-1-a-0",
        ".keep",
    ] {
        std::fs::create_dir_all(harness._scratch.0.join(name).join("bin")).unwrap();
    }
    harness.addons.start(harness.now);
    assert_eq!(harness.entries(), [".keep", "mine"]);
}

#[test]
fn an_update_cut_off_between_its_two_moves_loses_nothing() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let mut harness = harness("cut-off", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    harness.switch(ID, false);
    harness.settled();
    let dir = harness._scratch.0.clone();
    let aside = |time: &str| dir.join(format!(".old-{ID}-7-{time}-0"));
    std::fs::create_dir_all(aside("9")).unwrap();
    std::fs::rename(harness.folder(ID), aside("1a")).unwrap();

    // While Banana still runs, it is not taken for an add-on the user deleted.
    harness.request(AddonRequest::Refresh);
    assert!(harness.spy.removed.lock().unwrap().is_empty());
    // The next start puts the newest one back, with its record.
    harness.addons.start(harness.now);
    assert_eq!(harness.entries(), [ID]);
    assert_eq!(harness.exe().as_deref(), Some(&b"the program"[..]));
    assert!(harness.verified_hash(ID).is_some());
    assert!(harness.spy.removed.lock().unwrap().is_empty());

    // An uninstall takes what an update left with it, so nothing comes back.
    std::fs::create_dir_all(aside("2b")).unwrap();
    harness.uninstall(ID);
    harness.addons.start(harness.now);
    assert!(harness.entries().is_empty(), "{:?}", harness.entries());
    assert_eq!(*harness.spy.removed.lock().unwrap(), [ID]);
}

/// A program can keep a file of the old copy open after an update, so that copy cannot be deleted yet.
#[cfg(windows)]
#[test]
fn an_old_copy_still_in_use_does_not_bring_a_removed_add_on_back() {
    use std::os::windows::fs::OpenOptionsExt;
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let mut harness = harness("stuck-old", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    let old = harness._scratch.0.join(format!(".old-{ID}-7-1a-0"));
    std::fs::create_dir_all(old.join("bin")).unwrap();
    std::fs::copy(
        harness.folder(ID).join("addon.json"),
        old.join("addon.json"),
    )
    .unwrap();
    let held = old.join("bin").join("held.dll");
    std::fs::write(&held, b"in use").unwrap();
    let open = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&held)
        .unwrap();

    harness.uninstall(ID);
    assert!(held.exists());
    assert_eq!(*harness.spy.removed.lock().unwrap(), [ID]);
    harness.addons.start(harness.now);
    assert!(!harness.folder(ID).exists());
    // Once nothing uses it any more, the next start deletes it.
    drop(open);
    harness.addons.start(harness.now);
    assert!(harness.entries().is_empty(), "{:?}", harness.entries());
}

impl Harness {
    /// Runs an update check now and feeds its events until it is finished.
    fn check(&mut self, manual: bool) -> Vec<Outbound> {
        self.addons.check_updates(manual, self.now);
        self.finish_check()
    }

    /// Feeds the events of the check that is running until it is finished.
    fn finish_check(&mut self) -> Vec<Outbound> {
        let mut out = Vec::new();
        let give_up = Instant::now() + PATIENCE;
        while self.addons.checking {
            let left = give_up.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "the check never ended; got {out:?}");
            if let Ok(event) = self.events.recv_timeout(left) {
                out.extend(self.addons.event(event, self.now));
            }
        }
        out
    }
}

/// The addresses a check asks for: where the newest release is, the file list and its signature, and the manifest. Never a program.
fn check_asks(tag: &str) -> Vec<String> {
    vec![
        LATEST.to_owned(),
        asset(tag, "banana-addon.json"),
        asset(tag, "banana-addon.json.sig"),
        asset(tag, "addon.json"),
    ]
}

#[test]
fn a_check_shows_a_newer_release_without_downloading_or_installing_it() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-newer", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    Release::new("0.3.0", b"second program").publish(&github);
    github.asked.lock().unwrap().clear();
    let out = harness.check(false);
    assert!(view_of(&out, ID).update);
    assert_eq!(view_of(&out, ID).state, AddonState::On);
    assert_eq!(*github.asked.lock().unwrap(), check_asks("v0.3.0"));
    // Nothing was installed or restarted: the user clicks Update for that.
    assert_eq!(harness.exe().as_deref(), Some(&b"first program"[..]));
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
    assert_eq!(harness.entries(), [ID]);

    let out = harness.installed(ID);
    assert!(!view_of(&out, ID).update);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.exe().as_deref(), Some(&b"second program"[..]));
    // Asked again, the same release is no longer news.
    let out = harness.check(false);
    assert!(list(&out).is_none_or(|views| views.iter().all(|view| !view.update)));
}

#[test]
fn a_check_never_offers_the_same_or_an_older_release() {
    let github = FakeGitHub::default();
    Release::new("0.3.0", b"current program").publish(&github);
    let mut harness = harness("check-older", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    for release in [
        Release::new("0.3.0", b"current program"),
        Release::new("0.2.0", b"old program"),
        Release::new("0.2.9", b"older program"),
    ] {
        release.publish(&github);
        let out = harness.check(false);
        assert!(
            list(&out).is_none_or(|views| views.iter().all(|view| !view.update)),
            "{}",
            release.tag
        );
        assert!(!view_of(&harness.addons.views(), ID).update);
    }
}

#[test]
fn a_check_does_not_offer_the_installed_version_when_local_files_differ_but_reinstall_repairs_them()
{
    let github = FakeGitHub::default();
    Release::new("0.3.0", b"current program").publish(&github);
    let mut harness = harness("check-same-version-differs", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    harness.addons.shutdown();

    // The program on disk is changed by hand, at the same version the release has.
    let mut again = Harness::with_fakes(
        "check-same-version-differs-2",
        &[(ID, "soundcloud", hello_search)],
        &[],
    );
    again.addons.installer =
        Some(Installer::new(Arc::new(github.clone()), signed).idle_timeout(IDLE));
    std::fs::write(again.folder(ID).join("bin").join(EXE), b"edited by hand").unwrap();
    std::fs::write(
        again.folder(ID).join("addon.json"),
        serde_json::to_vec(&Release::new("0.3.0", b"").manifest).unwrap(),
    )
    .unwrap();
    again.addons.start(again.now);
    let out = again.check(false);
    assert!(
        list(&out).is_none_or(|views| views.iter().all(|view| !view.update)),
        "the same version is not news, whatever is on disk"
    );
    assert!(!view_of(&again.addons.views(), ID).update);
    assert_eq!(again.exe().as_deref(), Some(&b"edited by hand"[..]));

    // An explicit Reinstall of that version still puts the release's files back.
    again.installed(ID);
    assert_eq!(again.exe().as_deref(), Some(&b"current program"[..]));
    assert!(!view_of(&again.addons.views(), ID).update);
}

#[test]
fn a_check_does_not_offer_a_release_this_banana_cannot_read_and_an_install_leaves_the_working_one()
{
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-unreadable", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    // Newer, correctly signed, but it names a capability this Banana does not know. (Browse was the one when this was
    // first written; this Banana reads it now, so the example is one no Banana knows yet.)
    let mut newer = Release::new("0.3.0", b"second program");
    newer.manifest["provider"]["capabilities"] = json!(["search", "teleport"]);
    newer.publish(&github);
    let out = harness.check(false);
    assert!(list(&out).is_none_or(|views| views.iter().all(|view| !view.update)));
    assert!(!view_of(&harness.addons.views(), ID).update);

    // Even asked for, the update is refused and the working add-on is not touched.
    let out = harness.installed(ID);
    assert_eq!(
        state_of(&out, ID),
        Some((AddonState::On, Some("newerSchema")))
    );
    assert_eq!(harness.exe().as_deref(), Some(&b"first program"[..]));
    assert_eq!(harness.entries(), [ID]);
    assert_eq!(harness.spy.live.load(Ordering::SeqCst), 1);
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
    assert_eq!(harness.pinned(ID), Some(hex(b"first program")));
}

#[test]
fn a_check_that_cannot_reach_github_says_nothing() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-offline", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    for answer in [
        Answer::Offline,
        Answer::Body(403, Vec::new()),
        Answer::Body(429, Vec::new()),
        Answer::Body(200, b"<html>".to_vec()),
        Answer::Stall,
    ] {
        set(&github, LATEST, answer);
        let out = harness.check(false);
        assert!(list(&out).is_none(), "{out:?}");
        let views = harness.addons.views();
        assert_eq!(state_of(&views, ID), Some((AddonState::On, None)));
        assert!(!view_of(&views, ID).update);
    }
}

#[test]
fn only_the_button_reports_what_it_found() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-manual", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));

    let out = harness.check(true);
    assert_eq!(view_of(&out, ID).notice, Some("upToDate"));
    set(&github, LATEST, Answer::Body(429, Vec::new()));
    let out = harness.check(true);
    assert_eq!(
        state_of(&out, ID),
        Some((AddonState::On, Some("rateLimited")))
    );
}

#[test]
fn the_button_is_offered_only_with_an_installer_and_an_installed_official_add_on() {
    let offered = |out: &[Outbound]| {
        out.iter().any(|message| {
            matches!(
                message,
                Outbound::Addons {
                    can_check_updates: true,
                    ..
                }
            )
        })
    };
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-flag", &github);
    assert!(!offered(&harness.request(AddonRequest::CheckUpdates)));
    assert!(github.asked.lock().unwrap().is_empty());
    harness.installed(ID);
    assert!(offered(&harness.request(AddonRequest::Refresh)));
    harness.addons.installer = None;
    assert!(!offered(&harness.request(AddonRequest::Refresh)));
}

/// How often the newest release was asked for so far.
fn looked_up(github: &FakeGitHub) -> usize {
    github
        .asked
        .lock()
        .unwrap()
        .iter()
        .filter(|url| *url == LATEST)
        .count()
}

#[test]
fn a_running_banana_looks_again_about_once_a_day_and_when_settings_opens() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-again", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    harness.check(false);
    let before = looked_up(&github);

    // Settings opened just after a check asks nothing.
    harness.request(AddonRequest::Refresh);
    harness.now += SETTINGS_CHECKS_AFTER - Duration::from_secs(1);
    harness.request(AddonRequest::Refresh);
    harness.addons.tick(harness.now);
    assert!(!harness.addons.checking);

    harness.now += Duration::from_secs(1);
    harness.request(AddonRequest::Refresh);
    assert!(harness.addons.checking);
    harness.finish_check();
    assert_eq!(looked_up(&github), before + 1);

    // A release that came out meanwhile shows up a day later. Days of sleep make one check, not one each.
    Release::new("0.3.0", b"second program").publish(&github);
    harness.now += CHECK_EVERY * 4;
    harness.addons.tick(harness.now);
    let out = harness.finish_check();
    assert!(view_of(&out, ID).update);
    harness.addons.tick(harness.now);
    assert!(!harness.addons.checking);
    assert_eq!(looked_up(&github), before + 2);
}

#[test]
fn a_check_with_no_answer_is_tried_again_after_an_hour_or_so() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-retry", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    set(&github, LATEST, Answer::Offline);
    assert!(list(&harness.check(false)).is_none());

    Release::new("0.3.0", b"second program").publish(&github);
    harness.now += RETRY_AFTER - Duration::from_secs(1);
    harness.addons.tick(harness.now);
    assert!(!harness.addons.checking);
    harness.now += RETRY_SPREAD + Duration::from_secs(2);
    harness.addons.tick(harness.now);
    let out = harness.finish_check();
    assert!(view_of(&out, ID).update);
}

#[test]
fn with_automatic_checks_off_only_the_button_asks() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-switch", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    set(&github, LATEST, Answer::Offline);
    harness.check(false);
    let before = looked_up(&github);

    // Off: not at start, not daily, not for Settings, and no retry of the one that failed.
    harness.addons.allow_auto_checks(false);
    harness.addons.start(harness.now);
    harness.now += CHECK_EVERY + CHECK_SPREAD;
    harness.addons.tick(harness.now);
    harness.request(AddonRequest::Refresh);
    assert!(!harness.addons.checking);
    assert_eq!(looked_up(&github), before);

    harness.request(AddonRequest::CheckUpdates);
    harness.finish_check();
    assert_eq!(looked_up(&github), before + 1);
    harness.now += RETRY_AFTER + RETRY_SPREAD;
    harness.addons.tick(harness.now);
    assert!(!harness.addons.checking);

    // On again: the one that is due goes out.
    harness.addons.allow_auto_checks(true);
    harness.addons.tick(harness.now);
    harness.finish_check();
    assert_eq!(looked_up(&github), before + 2);
}

#[test]
fn the_button_pressed_during_another_check_still_answers() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("check-queued", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    set(&github, LATEST, Answer::Offline);

    let gate = Arc::clone(&github.gate);
    let held = gate.lock().unwrap();
    harness.addons.check_updates(false, harness.now);
    let out = harness.request(AddonRequest::CheckUpdates);
    assert!(matches!(
        out.last(),
        Some(Outbound::Addons {
            checking_updates: true,
            ..
        })
    ));
    drop(held);
    let out = harness.finish_check();
    assert_eq!(
        state_of(&out, ID),
        Some((AddonState::On, Some("unreachable")))
    );
    assert!(matches!(
        out.last(),
        Some(Outbound::Addons {
            checking_updates: false,
            ..
        })
    ));

    // The next check that gets through takes the message away.
    Release::new("0.2.0", b"first program").publish(&github);
    let out = harness.check(false);
    assert_eq!(state_of(&out, ID), Some((AddonState::On, None)));
}

#[test]
fn start_checks_the_installed_official_add_ons_once() {
    let github = FakeGitHub::default();
    Release::new("0.3.0", b"second program").publish(&github);
    let mut harness = Harness::with_fakes("check-start", &[(ID, "soundcloud", hello_search)], &[]);
    harness.addons.installer =
        Some(Installer::new(Arc::new(github.clone()), signed).idle_timeout(IDLE));
    let out = harness.addons.start(harness.now);
    // The first list goes out at once, without waiting for GitHub.
    assert!(!view_of(&out, ID).update);
    let out = harness.until(|out| list(out).is_some_and(|views| views.iter().any(|v| v.update)));
    assert!(view_of(&out, ID).update);
    assert_eq!(*github.asked.lock().unwrap(), check_asks("v0.3.0"));
}

/// Installs the real SoundCloud release from GitHub with the built-in key. Run by hand:
/// `cargo test -p banana-desktop --lib installs_the_real_soundcloud_release -- --ignored`
#[test]
#[ignore]
fn installs_the_real_soundcloud_release() {
    let scratch = Scratch::new("real-release");
    let listed = banana_addon::official(ID).unwrap();
    let prepared = Installer::github().prepare(listed, &scratch.0).unwrap();
    let super::super::install::Prepared::Staged { folder: staged, .. } = prepared else {
        panic!("a fresh folder cannot be up to date: {prepared:?}");
    };
    super::super::install::swap_in(&scratch.0, ID, &staged).unwrap();
    let found = discover(&scratch.0);
    assert_eq!(found.len(), 1);
    assert!(found[0].manifest.is_ok());
    assert!(matches!(
        Installer::github().prepare(listed, &scratch.0),
        Ok(super::super::install::Prepared::UpToDate { signed: Some(_) })
    ));
}

#[test]
fn an_update_waits_for_a_stubborn_add_on_without_holding_up_anything() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("update-stubborn", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    harness.spy.stubborn.store(true, Ordering::SeqCst);

    Release::new("0.3.0", b"second program").publish(&github);
    harness.install(ID);
    let mut longest = Duration::ZERO;
    let give_up = Instant::now() + PATIENCE;
    let mut out = Vec::new();
    while !has_state(ID, AddonState::On)(&out) {
        assert!(Instant::now() < give_up, "timed out; got {out:?}");
        let Ok(event) = harness.events.recv_timeout(Duration::from_millis(50)) else {
            continue;
        };
        // The old program stays in place for as long as it runs.
        if harness.spy.live.load(Ordering::SeqCst) == 1 && !harness.addons.stopping.is_empty() {
            assert!(harness.exe().is_some());
        }
        let started = Instant::now();
        out.extend(harness.addons.event(event, harness.now));
        longest = longest.max(started.elapsed());
    }
    assert!(longest < BRIEF, "{longest:?}");
    assert_eq!(harness.exe().unwrap(), b"second program");
    assert!(harness.addons.is_verified(ID));
}

#[test]
fn a_new_install_never_gets_the_data_of_the_one_uninstalled_before() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"the program").publish(&github);
    let mut harness = harness("old-data", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    harness.spy.sandbox_in_use.store(true, Ordering::SeqCst);
    harness.uninstall(ID);

    let out = harness.installed(ID);
    assert_eq!(
        state_of(&out, ID),
        Some((AddonState::Available, Some("oldDataNotRemoved")))
    );
    // Nothing is left behind, and the old data is still on the list of what to remove.
    assert!(harness.entries().is_empty(), "{:?}", harness.entries());
    assert_eq!(
        harness.store.saved().unwrap(),
        json!({"enabled": {}, "sandboxed": [ID]})
    );
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);

    // Free again, the next try removes it first and then installs and starts the add-on.
    harness.spy.sandbox_in_use.store(false, Ordering::SeqCst);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(*harness.spy.removed.lock().unwrap(), [ID]);
    assert_eq!(harness.exe().as_deref(), Some(&b"the program"[..]));
    // An update keeps the data of the copy it replaces.
    harness.spy.sandbox_in_use.store(true, Ordering::SeqCst);
    Release::new("0.3.0", b"second program").publish(&github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    assert_eq!(harness.exe().as_deref(), Some(&b"second program"[..]));
}

#[test]
fn a_program_changed_while_the_old_one_still_ends_is_not_turned_on() {
    let github = FakeGitHub::default();
    Release::new("0.2.0", b"first program").publish(&github);
    let mut harness = harness("changed-in-wait", &github);
    harness.installed(ID);
    harness.until(has_state(ID, AddonState::On));
    harness.spy.stubborn.store(true, Ordering::SeqCst);

    Release::new("0.3.0", b"second program").publish(&github);
    harness.install(ID);
    while harness.addons.stopping.is_empty() {
        let event = harness.events.recv_timeout(PATIENCE).unwrap();
        harness.addons.event(event, harness.now);
    }
    let After::Install(Prepared::Staged { folder, .. }) = &harness.addons.stopping[ID].after else {
        panic!("the update does not wait");
    };
    std::fs::write(folder.join("bin").join(EXE), b"swapped").unwrap();

    let out = harness.settled();
    assert_eq!(state_of(&out, ID), Some((AddonState::Changed, None)));
    assert_eq!(harness.spy.launches.load(Ordering::SeqCst), 1);
    assert!(!harness.addons.is_verified(ID));
}

#[test]
fn uninstalling_the_spotify_add_on_asks_for_soloist_to_be_removed() {
    let mut harness = Harness::new("spotify-gone", &[("mine", "spotify", hello_only)]);
    harness.addons.start(harness.now);
    harness.addons.take_spotify_news();
    harness.uninstall("mine");
    assert_eq!(
        harness.addons.take_spotify_news(),
        [SpotifyNews::Uninstalled]
    );
    // Another source's add-on leaves Soloist alone.
    let mut harness = Harness::new("other-gone", &[("mine", "soundcloud", hello_only)]);
    harness.addons.start(harness.now);
    harness.uninstall("mine");
    assert_eq!(harness.addons.take_spotify_news(), []);
}
