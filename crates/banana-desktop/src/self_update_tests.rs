use crate::addons::install::{Releases, Reply};
use crate::self_update::{
    Failed, MAX_SETUP_BYTES, PURPOSE, SETUP_ARGS, UPDATE_ASSET, UPDATE_SIGNATURE_ASSET, clear_used,
    open_update, prepare, setup_name,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{self, Cursor},
    path::{Path, PathBuf},
    sync::Mutex,
};

/// A stand-in for the Ed25519 check, as in the add-on installer's tests: the "signature" is the message's hash twice.
fn stand_in(message: &[u8]) -> Vec<u8> {
    let hash = Sha256::digest(message);
    [hash.as_slice(), hash.as_slice()].concat()
}

fn signed(message: &[u8], signature: &[u8]) -> bool {
    signature == stand_in(message)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn update_json(version: &str, file: &str, setup: &[u8]) -> Vec<u8> {
    format!(
        r#"{{"schema":1,"version":"{version}","file":"{file}","size":{},"sha256":"{}"}}"#,
        setup.len(),
        hex(&Sha256::digest(setup))
    )
    .into_bytes()
}

fn sign(bytes: &[u8]) -> Vec<u8> {
    stand_in(&[PURPOSE, bytes].concat())
}

fn url(version: &str, name: &str) -> String {
    format!("https://github.com/banana-music/banana/releases/download/v{version}/{name}")
}

#[derive(Default)]
struct Feed {
    files: Mutex<HashMap<String, Vec<u8>>>,
    offline: bool,
    /// Ends the installer's download after this many bytes.
    cut_after: Option<usize>,
}

impl Feed {
    fn put(&self, url: String, body: Vec<u8>) {
        self.files.lock().unwrap().insert(url, body);
    }

    fn release(version: &str, setup: &[u8]) -> Self {
        let feed = Self::default();
        let json = update_json(version, &setup_name("Banana", version), setup);
        feed.put(url(version, UPDATE_SIGNATURE_ASSET), sign(&json));
        feed.put(url(version, UPDATE_ASSET), json);
        feed.put(url(version, &setup_name("Banana", version)), setup.to_vec());
        feed
    }
}

impl Releases for Feed {
    fn get(&self, url: &str, _accept: &str) -> io::Result<Reply> {
        if self.offline {
            return Err(io::Error::other("offline"));
        }
        let files = self.files.lock().unwrap();
        let (status, mut body) = match files.get(url) {
            Some(body) => (200, body.clone()),
            None => (404, Vec::new()),
        };
        if let Some(cut) = self.cut_after
            && url.ends_with(".exe")
        {
            body.truncate(cut);
        }
        Ok(Reply {
            status,
            location: None,
            body: Box::new(Cursor::new(body)),
        })
    }
}

fn root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "banana-self-update-test-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    root
}

fn run(
    feed: &Feed,
    tag: &str,
    current: &str,
    name: &str,
) -> Result<crate::self_update::Ready, Failed> {
    prepare(
        feed,
        signed,
        tag,
        current,
        "Banana",
        &root(name),
        "one",
        |_| {},
    )
}

const SETUP: &[u8] = b"MZ stand-in installer bytes";

#[test]
fn a_signed_newer_release_is_downloaded_checked_and_held() {
    let feed = Feed::release("0.2.2", SETUP);
    let mut told = Vec::new();
    let ready = prepare(
        &feed,
        signed,
        "0.2.2",
        "0.2.1",
        "Banana",
        &root("good"),
        "one",
        |p| told.push(p),
    )
    .expect("ready");
    assert_eq!(ready.version, "0.2.2");
    assert_eq!(std::fs::read(&ready.path).unwrap(), SETUP);
    assert_eq!(told.last(), Some(&100));
    // Held: nobody can write or delete it while Banana has it open.
    assert!(
        std::fs::OpenOptions::new()
            .write(true)
            .open(&ready.path)
            .is_err()
    );
    assert!(std::fs::remove_file(&ready.path).is_err());
    let path = ready.path.clone();
    ready.discard();
    assert!(!path.exists());
}

#[test]
fn a_changed_byte_in_the_installer_is_refused_and_removed() {
    let feed = Feed::release("0.2.2", SETUP);
    let mut changed = SETUP.to_vec();
    changed[3] ^= 1;
    feed.put(url("0.2.2", "Banana-Setup-0.2.2.exe"), changed);
    let root = root("byte");
    assert_eq!(
        prepare(
            &feed,
            signed,
            "0.2.2",
            "0.2.1",
            "Banana",
            &root,
            "one",
            |_| {}
        )
        .unwrap_err(),
        Failed::Refused
    );
    assert!(!root.join("one").exists());
}

#[test]
fn a_wrong_signature_is_refused_before_anything_downloads() {
    let feed = Feed::release("0.2.2", SETUP);
    let json = update_json("0.2.2", "Banana-Setup-0.2.2.exe", SETUP);
    let mut bad = sign(&json);
    bad[0] ^= 1;
    feed.put(url("0.2.2", UPDATE_SIGNATURE_ASSET), bad);
    let root = root("sig");
    assert_eq!(
        prepare(
            &feed,
            signed,
            "0.2.2",
            "0.2.1",
            "Banana",
            &root,
            "one",
            |_| {}
        )
        .unwrap_err(),
        Failed::Signature
    );
    assert!(!root.exists());
}

#[test]
fn an_add_on_style_signature_over_the_bare_file_never_counts() {
    let json = update_json("0.2.2", "Banana-Setup-0.2.2.exe", SETUP);
    let bare = stand_in(&json);
    assert_eq!(
        open_update(signed, &json, &bare, "0.2.2", "0.2.1", "Banana").unwrap_err(),
        Failed::Signature
    );
}

#[test]
fn an_add_on_file_list_signed_as_an_update_is_not_an_update() {
    let list = br#"{"schema":1,"id":"soundcloud-web","version":"0.2.2","files":[]}"#;
    assert_eq!(
        open_update(signed, list, &sign(list), "0.2.2", "0.2.1", "Banana").unwrap_err(),
        Failed::Refused
    );
}

#[test]
fn the_same_or_a_lower_version_is_refused() {
    for (tag, current) in [("0.2.1", "0.2.1"), ("0.2.0", "0.2.1"), ("0.1.9", "0.2.1")] {
        let json = update_json(tag, &setup_name("Banana", tag), SETUP);
        assert_eq!(
            open_update(signed, &json, &sign(&json), tag, current, "Banana").unwrap_err(),
            Failed::Refused,
            "{tag} over {current}"
        );
    }
}

#[test]
fn an_older_signed_file_under_a_newer_tag_is_refused() {
    let old = update_json("0.2.0", "Banana-Setup-0.2.0.exe", SETUP);
    assert_eq!(
        open_update(signed, &old, &sign(&old), "0.2.2", "0.2.1", "Banana").unwrap_err(),
        Failed::Refused
    );
}

#[test]
fn another_installer_name_size_or_extra_field_is_refused() {
    let cases: Vec<Vec<u8>> = vec![
        update_json("0.2.2", "Banana install test-Setup-0.2.2.exe", SETUP),
        update_json("0.2.2", "..\\Banana-Setup-0.2.2.exe", SETUP),
        format!(r#"{{"schema":1,"version":"0.2.2","file":"Banana-Setup-0.2.2.exe","size":{},"sha256":"{}"}}"#, MAX_SETUP_BYTES + 1, "a".repeat(64)).into_bytes(),
        format!(r#"{{"schema":1,"version":"0.2.2","file":"Banana-Setup-0.2.2.exe","size":5,"sha256":"{}","url":"https://x"}}"#, "a".repeat(64)).into_bytes(),
        format!(r#"{{"schema":2,"version":"0.2.2","file":"Banana-Setup-0.2.2.exe","size":5,"sha256":"{}"}}"#, "a".repeat(64)).into_bytes(),
        format!(r#"{{"schema":1,"version":"0.2.2","file":"Banana-Setup-0.2.2.exe","size":5,"sha256":"{}"}}"#, "A".repeat(64)).into_bytes(),
    ];
    for json in cases {
        assert_eq!(
            open_update(signed, &json, &sign(&json), "0.2.2", "0.2.1", "Banana").unwrap_err(),
            Failed::Refused,
            "{}",
            String::from_utf8_lossy(&json)
        );
    }
}

#[test]
fn a_release_without_the_signed_file_is_not_signed() {
    let feed = Feed::default();
    feed.put(url("0.2.2", "Banana-Setup-0.2.2.exe"), SETUP.to_vec());
    assert_eq!(
        run(&feed, "0.2.2", "0.2.1", "unsigned").unwrap_err(),
        Failed::NotSigned
    );
}

#[test]
fn offline_and_a_download_that_breaks_off_leave_nothing_behind() {
    let offline = Feed {
        offline: true,
        ..Feed::default()
    };
    assert_eq!(
        run(&offline, "0.2.2", "0.2.1", "offline").unwrap_err(),
        Failed::Offline
    );
    let mut cut = Feed::release("0.2.2", SETUP);
    cut.cut_after = Some(5);
    let root = root("cut");
    assert_eq!(
        prepare(
            &cut,
            signed,
            "0.2.2",
            "0.2.1",
            "Banana",
            &root,
            "one",
            |_| {}
        )
        .unwrap_err(),
        Failed::Download
    );
    assert!(!root.join("one").exists());
}

#[test]
fn what_an_earlier_update_left_is_removed_and_each_update_gets_a_new_folder() {
    let feed = Feed::release("0.2.2", SETUP);
    let root = root("again");
    std::fs::create_dir_all(root.join("old")).unwrap();
    std::fs::write(root.join("old").join("Banana-Setup-0.2.1.exe"), b"old").unwrap();
    let ready = prepare(
        &feed,
        signed,
        "0.2.2",
        "0.2.1",
        "Banana",
        &root,
        "new",
        |_| {},
    )
    .expect("ready");
    assert!(!root.join("old").exists());
    assert_eq!(ready.path, root.join("new").join("Banana-Setup-0.2.2.exe"));
    ready.discard();
}

#[test]
fn the_installer_runs_silently_and_asks_for_banana_back() {
    assert_eq!(
        SETUP_ARGS,
        [
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/BananaRestart=1"
        ]
    );
}

#[test]
#[cfg(not(feature = "update-test"))]
fn a_public_build_checks_with_banana_s_own_update_key_only() {
    assert_eq!(crate::self_update::SETUP_APP, "Banana");
    assert_eq!(
        crate::self_update::UPDATE_PUBLIC_KEY[..4],
        [0x13, 0x3f, 0x03, 0x7f],
        "the update key changed: that needs a Banana that people install by hand"
    );
    assert_ne!(
        crate::self_update::UPDATE_PUBLIC_KEY,
        banana_addon::PUBLIC_KEY
    );
    // A real signature check: a made-up signature never passes.
    assert!(!crate::self_update::is_signed(
        b"banana-update-v1\0{}",
        &[0u8; 64]
    ));
}

/// Writes `file` in the folder `folder` under `root`, as an update leaves its installer, and returns its path.
fn left(root: &Path, folder: &str, file: &str) -> PathBuf {
    let folder = root.join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join(file);
    std::fs::write(&path, SETUP).unwrap();
    path
}

#[test]
fn the_installed_version_deletes_its_installer_and_older_ones() {
    let root = root("used");
    let used = left(&root, "a1", "Banana-Setup-0.2.5.exe");
    let older = left(&root, "b2", "Banana-Setup-0.2.3.exe");
    clear_used(&root, "Banana", "0.2.5");
    assert!(!used.exists() && !older.exists());
    assert!(!root.join("a1").exists() && !root.join("b2").exists());
    // Nothing left to do, and no folder at all, are both fine.
    clear_used(&root, "Banana", "0.2.5");
    std::fs::remove_dir(&root).unwrap();
    clear_used(&root, "Banana", "0.2.5");
}

#[test]
fn an_installer_that_did_not_get_its_version_in_stays_and_update_downloads_again() {
    let root = root("failed");
    let failed = left(&root, "a1", "Banana-Setup-0.2.2.exe");
    clear_used(&root, "Banana", "0.2.1");
    assert!(failed.exists());
    let feed = Feed::release("0.2.2", SETUP);
    let ready = prepare(
        &feed,
        signed,
        "0.2.2",
        "0.2.1",
        "Banana",
        &root,
        "b2",
        |_| {},
    )
    .expect("ready");
    assert!(!failed.exists());
    assert_eq!(ready.path, root.join("b2").join("Banana-Setup-0.2.2.exe"));
    ready.discard();
}

#[test]
fn only_this_apps_installers_are_deleted() {
    let root = root("others");
    let used = left(&root, "a1", "Banana-Setup-0.2.4.exe");
    let mut others = vec![
        left(&root, "a1", "notes.txt"),
        left(&root, "b2", "Banana-Setup-.exe"),
        left(&root, "b2", "Banana-Setup-0.2.4.exe.txt"),
        left(&root, "b2", "Banana-Setup-0.2.x.exe"),
        left(&root, "b2", "Banana install test-Setup-0.2.4.exe"),
        left(&root, "c3/deeper", "Banana-Setup-0.2.4.exe"),
    ];
    // Not in a folder of its own, and a folder with an installer's name.
    std::fs::write(root.join("Banana-Setup-0.2.4.exe"), SETUP).unwrap();
    others.push(root.join("Banana-Setup-0.2.4.exe"));
    std::fs::create_dir_all(root.join("d4").join("Banana-Setup-0.2.4.exe")).unwrap();
    others.push(root.join("d4").join("Banana-Setup-0.2.4.exe"));
    clear_used(&root, "Banana", "0.2.5");
    assert!(!used.exists());
    let feed = Feed::release("0.2.6", SETUP);
    prepare(
        &feed,
        signed,
        "0.2.6",
        "0.2.5",
        "Banana",
        &root,
        "e5",
        |_| {},
    )
    .expect("ready")
    .discard();
    for other in others {
        assert!(other.exists(), "{}", other.display());
    }
}

#[cfg(windows)]
fn junction(at: &Path, to: &Path) {
    let spawn_guard = banana_win32::spawn_guard();
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(at)
        .arg(to)
        .output()
        .unwrap();
    drop(spawn_guard);
    assert!(made.status.success(), "mklink /J works without elevation");
}

#[cfg(windows)]
#[test]
fn a_junction_is_not_followed() {
    let outside = root("outside");
    let kept = left(&outside, "a1", "Banana-Setup-0.2.4.exe");
    // In place of an update's folder.
    let real = root("junction");
    std::fs::create_dir_all(&real).unwrap();
    junction(&real.join("b2"), &outside.join("a1"));
    clear_used(&real, "Banana", "0.2.5");
    assert!(kept.exists());
    assert!(real.join("b2").exists());
    // In place of the folder for all updates.
    let linked = root("linked");
    junction(&linked, &outside);
    clear_used(&linked, "Banana", "0.2.5");
    assert!(kept.exists());
    // The same installer in a real folder does go.
    clear_used(&outside, "Banana", "0.2.5");
    assert!(!kept.exists());
    std::fs::remove_dir(&linked).unwrap();
}

#[cfg(windows)]
#[test]
fn an_installer_that_runs_or_is_open_stays_until_a_later_start() {
    let root = root("running");
    let open = left(&root, "a1", "Banana-Setup-0.2.4.exe");
    let running = left(&root, "b2", "Banana-Setup-0.2.5.exe");
    // A Windows program that runs until it is stopped stands in for the installer.
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    std::fs::copy(windows.join("System32").join("ping.exe"), &running).unwrap();
    let spawn_guard = banana_win32::spawn_guard();
    let mut setup = std::process::Command::new(&running)
        .args(["-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    drop(spawn_guard);
    let reader = std::fs::File::open(&open).unwrap();
    clear_used(&root, "Banana", "0.2.5");
    let stayed = (open.exists(), running.exists());
    setup.kill().unwrap();
    setup.wait().unwrap();
    drop(reader);
    assert_eq!(stayed, (true, true));
    // Windows can hold on to an ended program for a moment.
    for _ in 0..50 {
        clear_used(&root, "Banana", "0.2.5");
        if !running.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(!open.exists() && !running.exists());
}
