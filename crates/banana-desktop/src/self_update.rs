//! Banana's own update, after the listener pressed Update. Nothing here runs before that click.
//!
//! A release carries `banana-update.json` (version, installer name, size and SHA-256) and `banana-update.json.sig`, an
//! Ed25519 signature over [`PURPOSE`] and the file's bytes, by Banana's own update key ([`UPDATE_PUBLIC_KEY`]), which
//! signs nothing else. The purpose words also keep it apart from any other signed file. Nothing in the file is read
//! before the signature holds.
//!
//! The installer goes into a new folder of its own, is opened again with only reading shared, and is checked on that
//! open handle. The handle stays open while Windows starts that same file, so nothing can swap it in between.
//!
//! The installer can't delete itself, so the Banana it installed does that ([`clear_used_later`]). One that didn't get
//! its version installed stays until the next press of Update, which always downloads again.

use crate::addons::install::Releases;
use banana_addon::{SignatureCheck, is_download_url, is_later_version, is_signed_by};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const REPO: &str = "banana-music/banana";
/// The Ed25519 public key of Banana's update file. Only the `release-sign` step of banana-music/banana holds its private
/// half. Changing it needs a Banana that people install by hand. Exactly one key: a test build has its own instead.
#[cfg(not(feature = "update-test"))]
pub const UPDATE_PUBLIC_KEY: [u8; 32] = [
    0x13, 0x3f, 0x03, 0x7f, 0xbd, 0x75, 0xa3, 0x31, 0x35, 0x5f, 0x8e, 0x67, 0x67, 0x54, 0x15, 0x56,
    0xbb, 0x9f, 0x4e, 0xa7, 0xf7, 0x2b, 0xff, 0xb1, 0x7e, 0x3a, 0x5f, 0x62, 0x6d, 0x4a, 0x1a, 0xe1,
];
/// The test copy's key, for the stand-in release on one PC. `tools/windows/package.ps1` refuses this feature.
#[cfg(feature = "update-test")]
pub const UPDATE_PUBLIC_KEY: [u8; 32] = [
    0xda, 0x67, 0xd5, 0xcc, 0x4e, 0xa5, 0xcc, 0x88, 0x26, 0xea, 0x93, 0xb6, 0xdb, 0x1c, 0xd1, 0xbf,
    0xa4, 0xfb, 0xc6, 0x9e, 0x21, 0xd8, 0xa3, 0xd4, 0x73, 0x96, 0x81, 0x84, 0x1d, 0xe8, 0x90, 0xa5,
];

/// True when `signature` is the update key's over exactly `message`. Verification only: nothing here can sign.
pub fn is_signed(message: &[u8], signature: &[u8]) -> bool {
    is_signed_by(&UPDATE_PUBLIC_KEY, message, signature)
}
pub const UPDATE_ASSET: &str = "banana-update.json";
pub const UPDATE_SIGNATURE_ASSET: &str = "banana-update.json.sig";
/// Put before the file's bytes for the signature. See the module text.
pub const PURPOSE: &[u8] = b"banana-update-v1\0";
pub const MAX_UPDATE_BYTES: usize = 4 * 1024;
pub const SIGNATURE_BYTES: usize = 64;
/// The largest installer Banana downloads. 0.2.0's is about 120 MB.
pub const MAX_SETUP_BYTES: u64 = 300 * 1024 * 1024;
const MAX_REDIRECTS: usize = 3;
/// The longest the whole download may take.
const LONGEST: Duration = Duration::from_secs(20 * 60);
const CHUNK_BYTES: usize = 64 * 1024;
/// How long after the page has loaded a used installer is deleted. The installer starts Banana as its last step, so it
/// has ended by then.
const SETTLE: Duration = Duration::from_secs(10);
/// What the installer gets: no windows, no questions, and Banana started again when it ends, in whichever version is
/// then installed. `/BananaRestart=1` is read by `tools/windows/banana.iss`.
pub const SETUP_ARGS: [&str; 4] = [
    "/VERYSILENT",
    "/SUPPRESSMSGBOXES",
    "/NORESTART",
    "/BananaRestart=1",
];

/// The name the installer carries, `tools/windows/package.ps1 -AppName`. A test copy built under another name changes
/// this, so it only ever takes its own installers.
pub const SETUP_APP: &str = "Banana";

/// Where the update downloads from: GitHub, with the time a large installer needs. A test copy reads its stand-in folder.
pub fn releases() -> std::sync::Arc<dyn Releases> {
    #[cfg(feature = "update-test")]
    if let Some(feed) = test_feed::from_env() {
        return std::sync::Arc::new(feed);
    }
    std::sync::Arc::new(crate::addons::install::GitHub::with_timeout(LONGEST))
}

/// Where each update gets a new folder: inside the listener's own temporary folder, which only they can reach.
pub fn folder_root() -> PathBuf {
    std::env::temp_dir().join("banana-update")
}

/// A new random name for this update's folder.
pub fn folder_name() -> String {
    match banana_win32::random_bytes::<12>() {
        Some(bytes) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
        None => format!(
            "{:x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ),
    }
}

/// The signed facts about one release's installer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    pub version: String,
    pub file: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    schema: u32,
    version: String,
    file: String,
    size: u64,
    sha256: String,
}

/// Why no update was started. Each has one short line on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    /// No answer from GitHub.
    Offline,
    /// The release has no signed update file.
    NotSigned,
    /// The signature is not ours over these bytes.
    Signature,
    /// Signed, but not a newer Banana of this name, or the installer differs from what is signed.
    Refused,
    /// A download that broke off or came back wrong.
    Download,
    /// The folder or the file could not be written.
    Disk,
    /// Windows would not start the installer.
    Start,
}

impl Failed {
    /// The word the page knows.
    pub fn word(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::NotSigned => "notSigned",
            Self::Signature => "badSignature",
            Self::Refused => "refused",
            Self::Download => "download",
            Self::Disk => "disk",
            Self::Start => "start",
        }
    }
}

/// The installer's file name for `app` and `version`, as `tools/windows/banana.iss` names it.
pub fn setup_name(app: &str, version: &str) -> String {
    format!("{app}-Setup-{version}.exe")
}

fn release_url(version: &str, name: &str) -> String {
    format!("https://github.com/{REPO}/releases/download/v{version}/{name}")
}

fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Checks the signature over [`PURPOSE`] and exactly `bytes`, then reads them as the update of `tag` for this Banana
/// (`current`, named `app`). Only a strictly later version with the installer name of this app passes.
pub fn open_update(
    signed: SignatureCheck,
    bytes: &[u8],
    signature: &[u8],
    tag: &str,
    current: &str,
    app: &str,
) -> Result<Signed, Failed> {
    if bytes.len() > MAX_UPDATE_BYTES || signature.len() != SIGNATURE_BYTES {
        return Err(Failed::Signature);
    }
    let message = [PURPOSE, bytes].concat();
    if !signed(&message, signature) {
        return Err(Failed::Signature);
    }
    let raw: Raw = serde_json::from_slice(bytes).map_err(|_| Failed::Refused)?;
    let fits = raw.schema == 1
        && raw.version == tag
        && is_later_version(&raw.version, current)
        && raw.file == setup_name(app, &raw.version)
        && raw.size > 0
        && raw.size <= MAX_SETUP_BYTES
        && is_hash(&raw.sha256);
    if !fits {
        return Err(Failed::Refused);
    }
    Ok(Signed {
        version: raw.version,
        file: raw.file,
        size: raw.size,
        sha256: raw.sha256,
    })
}

/// The body of a release file, after at most [`MAX_REDIRECTS`] redirects, each to a GitHub download host.
fn open(
    releases: &dyn Releases,
    url: &str,
    missing: Failed,
) -> Result<Box<dyn Read + Send>, Failed> {
    let mut url = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        if !is_download_url(&url) {
            break;
        }
        let reply = releases
            .get(&url, "application/octet-stream")
            .map_err(|_| Failed::Offline)?;
        match reply.status {
            200 => return Ok(reply.body),
            301 | 302 | 303 | 307 | 308 => url = reply.location.ok_or(Failed::Download)?,
            404 => return Err(missing),
            _ => return Err(Failed::Download),
        }
    }
    Err(Failed::Download)
}

fn small(
    releases: &dyn Releases,
    url: &str,
    max: usize,
    missing: Failed,
) -> Result<Vec<u8>, Failed> {
    let mut all = Vec::new();
    open(releases, url, missing)?
        .take(max as u64 + 1)
        .read_to_end(&mut all)
        .map_err(|_| Failed::Download)?;
    if all.len() > max {
        return Err(Failed::Refused);
    }
    Ok(all)
}

/// An installer that passed every check, held open so it cannot change before it is started.
#[derive(Debug)]
pub struct Ready {
    pub version: String,
    pub path: PathBuf,
    folder: PathBuf,
    held: File,
}

impl Ready {
    /// Starts the installer while the checked file is still held, then lets go of it. The installer closes Banana.
    pub fn start(self) -> Result<(), Failed> {
        // Every process start holds this, so the installer can't inherit the helper's pipe ends.
        let spawn_guard = banana_win32::spawn_guard();
        let started = std::process::Command::new(&self.path)
            .args(SETUP_ARGS)
            .spawn();
        drop(spawn_guard);
        drop(self.held);
        match started {
            Ok(_) => Ok(()),
            Err(_) => {
                let _ = fs::remove_dir_all(&self.folder);
                Err(Failed::Start)
            }
        }
    }

    /// Takes the downloaded installer away again.
    pub fn discard(self) {
        drop(self.held);
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// Opens `path` for reading with only reading shared: while it is open nobody can write, rename or delete it.
fn hold(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

/// Opens exactly `path`, not what a link or junction there points at, and lets others do only what `share` allows.
fn pin(path: &Path, write: bool, share: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(!write).write(write);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // The first one opens folders too.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options
            .share_mode(share)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(windows))]
    let _ = share;
    options.open(path)
}

/// A real folder, held so that nobody can rename it or put a junction in its place meanwhile.
fn pin_folder(path: &Path) -> Option<File> {
    const FILE_SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    let held = pin(path, false, FILE_SHARE_READ_WRITE).ok()?;
    held.metadata().ok()?.is_dir().then_some(held)
}

/// The version in the name of one of `app`'s installers, else nothing.
fn setup_version<'a>(app: &str, name: &'a str) -> Option<&'a str> {
    let version = name
        .strip_prefix(app)?
        .strip_prefix("-Setup-")?
        .strip_suffix(".exe")?;
    let plain = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    version.split('.').all(plain).then_some(version)
}

/// Deletes `app`'s installers in the folders right under `root` whose version `done` accepts, then the folder of each if
/// nothing else is in it. Everything else there stays, and so does an installer that runs or that anyone has open.
fn clear(root: &Path, app: &str, done: impl Fn(&str) -> bool) {
    let Some(_root) = pin_folder(root) else {
        return;
    };
    for folder in fs::read_dir(root).into_iter().flatten().flatten() {
        let folder = folder.path();
        let Some(held) = pin_folder(&folder) else {
            continue;
        };
        let mut cleared = false;
        for file in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = file.file_name();
            if name
                .to_str()
                .and_then(|name| setup_version(app, name))
                .is_some_and(&done)
            {
                cleared |= remove_unused(&file.path()).is_ok();
            }
        }
        drop(held);
        if cleared {
            // Fails when something else is in there.
            let _ = fs::remove_dir(&folder);
        }
    }
}

/// Deletes a file nobody uses. Windows refuses to open a running program for writing, and this open also fails while
/// anyone else reads or writes the file.
fn remove_unused(path: &Path) -> io::Result<()> {
    const FILE_SHARE_DELETE: u32 = 0x4;
    let held = pin(path, true, FILE_SHARE_DELETE)?;
    if !held.metadata()?.is_file() {
        return Err(io::Error::other("not a file"));
    }
    fs::remove_file(path)
}

/// Deletes the installers of `app` under `root` that did their work: those of `current`, the version that runs now, and
/// of older ones. A newer one stays: its update failed, was stopped or still runs.
pub fn clear_used(root: &Path, app: &str, current: &str) {
    clear(root, app, |version| {
        version == current || is_later_version(current, version)
    });
}

/// [`clear_used`] for this Banana, on a thread of its own a little after the page has loaded. What can't be deleted now
/// is tried again at the next start.
pub fn clear_used_later() {
    let _ = std::thread::Builder::new()
        .name("banana-update-cleanup".into())
        .spawn(|| {
            std::thread::sleep(SETTLE);
            clear_used(&folder_root(), SETUP_APP, env!("CARGO_PKG_VERSION"));
        });
}

fn digest(file: &mut File) -> io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; CHUNK_BYTES];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > MAX_SETUP_BYTES {
            return Err(io::Error::other("too big"));
        }
        hasher.update(&buffer[..read]);
    }
    let hash = hasher.finalize();
    Ok((size, hash.iter().map(|b| format!("{b:02x}")).collect()))
}

/// Everything after the click and before the start: reads the signed file of release `v{tag}`, downloads its installer
/// into a new folder under `root` named `name`, and checks it. `percent` hears the download's progress.
#[allow(clippy::too_many_arguments)]
pub fn prepare(
    releases: &dyn Releases,
    signed: SignatureCheck,
    tag: &str,
    current: &str,
    app: &str,
    root: &Path,
    name: &str,
    mut percent: impl FnMut(u8),
) -> Result<Ready, Failed> {
    let deadline = Instant::now() + LONGEST;
    let bytes = small(
        releases,
        &release_url(tag, UPDATE_ASSET),
        MAX_UPDATE_BYTES,
        Failed::NotSigned,
    )?;
    let signature = small(
        releases,
        &release_url(tag, UPDATE_SIGNATURE_ASSET),
        SIGNATURE_BYTES,
        Failed::NotSigned,
    )?;
    let update = open_update(signed, &bytes, &signature, tag, current, app)?;
    fs::create_dir_all(root).map_err(|_| Failed::Disk)?;
    // What an earlier update left, in any version: it is never used again.
    clear(root, app, |_| true);
    let folder = root.join(name);
    // A new folder each time: an old one with that name is not reused.
    fs::create_dir(&folder).map_err(|_| Failed::Disk)?;
    // Our own name for it, never the file's: the signed name was only compared.
    let path = folder.join(setup_name(app, &update.version));
    let fetched = fetch(releases, &update, &path, deadline, &mut percent);
    let held = fetched.and_then(|()| {
        let mut held = hold(&path).map_err(|_| Failed::Disk)?;
        match digest(&mut held) {
            Ok((size, hash)) if size == update.size && hash == update.sha256 => Ok(held),
            Ok(_) | Err(_) => Err(Failed::Refused),
        }
    });
    match held {
        Ok(held) => Ok(Ready {
            version: update.version,
            path,
            folder,
            held,
        }),
        Err(failed) => {
            let _ = fs::remove_dir_all(&folder);
            Err(failed)
        }
    }
}

fn fetch(
    releases: &dyn Releases,
    update: &Signed,
    path: &Path,
    deadline: Instant,
    percent: &mut impl FnMut(u8),
) -> Result<(), Failed> {
    let mut body = open(
        releases,
        &release_url(&update.version, &update.file),
        Failed::Download,
    )?;
    let mut out = File::create_new(path).map_err(|_| Failed::Disk)?;
    let mut buffer = vec![0; CHUNK_BYTES];
    let mut got = 0u64;
    let mut told = u8::MAX;
    loop {
        if Instant::now() >= deadline {
            return Err(Failed::Download);
        }
        let read = body.read(&mut buffer).map_err(|_| Failed::Download)?;
        if read == 0 {
            break;
        }
        got += read as u64;
        if got > update.size {
            return Err(Failed::Refused);
        }
        out.write_all(&buffer[..read]).map_err(|_| Failed::Disk)?;
        let now = (got * 100 / update.size) as u8;
        if now != told {
            told = now;
            percent(now);
        }
    }
    out.sync_all().map_err(|_| Failed::Disk)?;
    if got != update.size {
        return Err(Failed::Download);
    }
    Ok(())
}

/// A stand-in release on this PC for the test copy: a folder with `latest.txt` (the tag) and `v<version>\<file>`.
/// Only in builds with the `update-test` feature, which `tools/windows/package.ps1` refuses.
#[cfg(feature = "update-test")]
pub mod test_feed {
    use crate::addons::install::{Releases, Reply};
    use std::{io, path::PathBuf};

    #[derive(Debug)]
    pub struct FolderFeed(pub PathBuf);

    impl Releases for FolderFeed {
        fn get(&self, url: &str, _accept: &str) -> io::Result<Reply> {
            let latest = format!("https://github.com/{}/releases/latest", super::REPO);
            let download = format!("https://github.com/{}/releases/download/", super::REPO);
            let (status, location, body) = if url == latest {
                let tag = std::fs::read_to_string(self.0.join("latest.txt"))?;
                let to = format!(
                    "https://github.com/{}/releases/tag/{}",
                    super::REPO,
                    tag.trim()
                );
                (302, Some(to), Vec::new())
            } else if let Some(rest) = url.strip_prefix(&download)
                && !rest.contains("..")
                && let Ok(body) = std::fs::read(self.0.join(rest.replace('/', "\\")))
            {
                (200, None, body)
            } else {
                (404, None, Vec::new())
            };
            Ok(Reply {
                status,
                location,
                body: Box::new(io::Cursor::new(body)),
            })
        }
    }

    /// The feed named by `BANANA_UPDATE_TEST_FEED`, when set.
    pub fn from_env() -> Option<FolderFeed> {
        std::env::var_os("BANANA_UPDATE_TEST_FEED").map(|folder| FolderFeed(PathBuf::from(folder)))
    }
}

#[cfg(test)]
#[path = "self_update_tests.rs"]
mod tests;
