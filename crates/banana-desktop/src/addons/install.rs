//! Fetching an official add-on from its GitHub release and putting it in the add-ons folder.
//!
//! [`Installer::prepare`] runs on its own thread: it reads the newest release of the add-on's fixed repository, checks the
//! signed file list, downloads exactly the files it names into a staging folder and checks the result like any other
//! add-on. The supervisor then moves it into place on the core thread ([`swap_in`]), after stopping the old process.

use crate::diag_log::DiagLog;
use banana_addon::{
    INDEX_ASSET, IndexError, MANIFEST_FILE, MAX_INDEX_BYTES, MAX_MANIFEST_BYTES, Official,
    PackageFile, PackageIndex, Release as Record, SIGNATURE_ASSET, SIGNATURE_BYTES, SignatureCheck,
    asset_url, executable_path, folder_digest, hash_file, is_download_url, is_later_version,
    is_signed, latest_release_tag, latest_release_url, open_index, package_digest, parse_manifest,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The longest to wait for a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest with nothing arriving.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest a whole install may take.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The longest a check for a newer release may take: it reads three small files and at most one more.
const CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 3;
const CHUNK_BYTES: usize = 64 * 1024;
/// Staging and replaced folders. A name starting with `.` is never an add-on id, so discovery skips them.
const STAGING_PREFIX: &str = ".install-";
/// The installed folder while an update takes its place.
const OLD_PREFIX: &str = ".old-";
/// The folder of an add-on that is being uninstalled.
const REMOVED_PREFIX: &str = ".removed-";

/// One answer from a server. Redirects are not followed here, so the installer can check each address.
pub struct Reply {
    pub status: u16,
    pub location: Option<String>,
    pub body: Box<dyn Read + Send>,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Reply")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Where release files come from: GitHub, or a stand-in in tests.
pub trait Releases: Send + Sync {
    fn get(&self, url: &str, accept: &str) -> io::Result<Reply>;
}

/// GitHub over HTTPS, through the proxy of the PC when one is set. Banana sends only the word `Banana` about itself.
#[derive(Debug)]
pub struct GitHub {
    agent: ureq::Agent,
    log: Option<DiagLog>,
}

impl GitHub {
    pub fn new() -> Self {
        Self::with_timeout(INSTALL_TIMEOUT)
    }

    /// Like [`GitHub::new`], with the longest a whole request may take.
    pub fn with_timeout(longest: Duration) -> Self {
        Self {
            agent: ureq::Agent::config_builder()
                .https_only(true)
                .tls_config(banana_api::windows_roots())
                .max_redirects(0)
                .http_status_as_error(false)
                .max_response_header_size(32 * 1024)
                .input_buffer_size(banana_api::HTTP_INPUT_BUFFER)
                .output_buffer_size(banana_api::HTTP_OUTPUT_BUFFER)
                .timeout_connect(Some(CONNECT_TIMEOUT))
                .timeout_recv_response(Some(IDLE_TIMEOUT))
                .timeout_global(Some(longest))
                .user_agent("Banana")
                .build()
                .new_agent(),
            log: None,
        }
    }

    /// Notes each request that got no usable answer in `log`: the kind of failure or the status number, no address.
    pub fn logging_to(mut self, log: DiagLog) -> Self {
        self.log = Some(log);
        self
    }

    fn note(&self, what: &str, proxied: bool) {
        if let Some(log) = &self.log {
            let via = if proxied { " via=proxy" } else { "" };
            log.write(
                SystemTime::now(),
                &format!("github_request_failed {what}{via}"),
            );
        }
    }
}

/// The fixed word for why nothing came back. ureq's own text can name a host or a proxy, so it is never logged.
fn net_word(error: &ureq::Error) -> &'static str {
    use ureq::Error;
    match error {
        Error::HostNotFound => "dns",
        Error::Timeout(_) => "timeout",
        Error::Tls(_) | Error::Rustls(_) => "tls",
        // A refused certificate or a broken handshake arrives as bad data.
        Error::Io(error) if error.kind() == io::ErrorKind::InvalidData => "tls",
        Error::Io(_) | Error::ConnectionFailed => "connect",
        Error::ConnectProxyFailed(_) | Error::InvalidProxyUrl => "proxy",
        _ => "other",
    }
}

impl Default for GitHub {
    fn default() -> Self {
        Self::new()
    }
}

impl Releases for GitHub {
    fn get(&self, url: &str, accept: &str) -> io::Result<Reply> {
        // Read for each request, so a proxy that was just switched on or off counts.
        let proxy = banana_api::system_proxy();
        let proxied = proxy.is_some();
        let response = self
            .agent
            .get(url)
            .header("Accept", accept)
            .config()
            .proxy(proxy)
            .build()
            .call()
            .map_err(|error| {
                self.note(&format!("net={}", net_word(&error)), proxied);
                io::Error::other(error)
            })?;
        let status = response.status().as_u16();
        if status >= 400 {
            self.note(&format!("status={status}"), proxied);
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        Ok(Reply {
            status,
            location,
            body: Box::new(response.into_body().into_reader()),
        })
    }
}

/// Why an install did not happen. The page gets the fixed code and nothing from the release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The repository has no release yet. A normal state.
    NotPublished,
    /// Nothing came back from GitHub: no connection, or one that was refused on the way.
    Unreachable,
    /// GitHub answered that there were too many requests.
    RateLimited,
    /// GitHub, or something between it and the PC, answered that this request is not allowed.
    Refused,
    /// The download broke off, the server answered something unexpected, or the disk failed.
    Download,
    /// The file list is not signed by Banana's add-on key.
    Signature,
    /// The release is incomplete, or does not match its own file list, or is not a valid add-on.
    Package,
    /// The release is signed and complete, and its manifest asks for something this Banana does not know: it needs a
    /// newer Banana. Nothing is replaced.
    Newer,
    /// The release is below the add-on's lowest allowed version in the catalog: an old signed release served as the
    /// newest. Nothing is downloaded and nothing on disk changes.
    TooOld,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotPublished => "notPublished",
            Self::Unreachable => "unreachable",
            Self::RateLimited => "rateLimited",
            Self::Refused => "refused",
            Self::Download => "downloadFailed",
            Self::Signature => "badSignature",
            Self::Package => "badPackage",
            Self::Newer => "newerSchema",
            Self::TooOld => "tooOld",
        }
    }

    /// The failure an answer other than the expected one stands for.
    fn of_status(status: u16) -> Self {
        match status {
            429 => Self::RateLimited,
            403 => Self::Refused,
            _ => Self::Download,
        }
    }
}

/// The tag of the newest full release of `repo`, or None when it has none.
pub fn latest_tag(releases: &dyn Releases, repo: &str) -> Result<Option<String>, Failure> {
    let reply = releases
        .get(&latest_release_url(repo), "text/html")
        .map_err(|_| Failure::Unreachable)?;
    match reply.status {
        301 | 302 | 303 | 307 | 308 => reply
            .location
            .as_deref()
            .and_then(|to| latest_release_tag(repo, to))
            .map(|tag| tag.map(str::to_owned))
            .ok_or(Failure::Download),
        404 => Ok(None),
        status => Err(Failure::of_status(status)),
    }
}

/// What [`Installer::prepare`] made ready.
#[derive(Debug, PartialEq, Eq)]
pub enum Prepared {
    /// The installed files are already those of the newest release, or a later version is installed.
    UpToDate {
        /// Set only when the folder holds exactly the newest release's files, all checked against the signed list just
        /// now. An install made before Banana kept [`Enabled::mark_verified`] gets its record this way. None for a later
        /// version on disk, which nothing here vouches for.
        ///
        /// [`Enabled::mark_verified`]: banana_addon::Enabled::mark_verified
        signed: Option<Record>,
    },
    /// A checked add-on folder, ready for [`swap_in`].
    Staged {
        folder: PathBuf,
        /// What the signed list names, which the staged files were found to be. It is what gets recorded as
        /// [`Enabled::mark_verified`].
        ///
        /// [`Enabled::mark_verified`]: banana_addon::Enabled::mark_verified
        release: Record,
    },
}

/// The newest release: its tag, which is not checked until an address is built from it.
struct Release {
    tag_name: String,
}

/// The newest release and its checked file list.
struct Newest {
    release: Release,
    index: PackageIndex,
}

impl Release {
    /// The address of one asset of the release. It is built from the fixed repository, so an answer cannot send Banana
    /// anywhere else.
    fn address(&self, listed: &Official, name: &str) -> Result<String, Failure> {
        asset_url(listed.repo, &self.tag_name, name).ok_or(Failure::Package)
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Fetches and checks official releases.
#[derive(Clone)]
pub struct Installer {
    releases: Arc<dyn Releases>,
    signed: SignatureCheck,
    idle: Duration,
}

impl std::fmt::Debug for Installer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Installer").finish_non_exhaustive()
    }
}

impl Installer {
    /// Releases from GitHub, signed with Banana's add-on key.
    pub fn github() -> Self {
        Self::new(Arc::new(GitHub::new()), is_signed)
    }

    /// Like [`Installer::github`], with failed requests noted in `log`.
    pub fn github_logging_to(log: DiagLog) -> Self {
        Self::new(Arc::new(GitHub::new().logging_to(log)), is_signed)
    }

    pub fn new(releases: Arc<dyn Releases>, signed: SignatureCheck) -> Self {
        Self {
            releases,
            signed,
            idle: IDLE_TIMEOUT,
        }
    }

    /// Changes how long a download may stall, for tests.
    pub fn idle_timeout(mut self, idle: Duration) -> Self {
        self.idle = idle;
        self
    }

    /// Whether a newer release of `listed` than the installed one is out, and one this Banana can run: the version it
    /// offers. Newer means a later version number; the same version with different files on disk is not offered. It
    /// reads the newest release and its signed file list, and one small file the list names (the manifest, checked
    /// against its listed size and hash), and nothing is written. A release whose manifest this Banana cannot read (it
    /// needs a newer Banana), or that is not newer than what is installed, is not offered.
    pub fn check(&self, listed: &Official, addons_dir: &Path) -> Result<Option<String>, Failure> {
        let deadline = Instant::now() + CHECK_TIMEOUT;
        let newest = self.newest(listed, deadline)?;
        // A release below the add-on's lowest allowed version is never offered, even when it is newer than what is
        // installed. The installed add-on keeps working as it is.
        if !listed.allows_install(&newest.index.version) {
            return Ok(None);
        }
        // Only a strictly newer version is news. A release at the installed version never is, even when the files on disk
        // differ from it: that is a repair, which the user asks for with Reinstall (`prepare` still does it).
        let installed = read_manifest(&addons_dir.join(listed.id))
            .and_then(|bytes| parse_manifest(&bytes, listed.id).ok());
        if !installed.is_some_and(|one| is_later_version(&newest.index.version, &one.version)) {
            return Ok(None);
        }
        let file = newest
            .index
            .files
            .iter()
            .find(|file| file.path == Path::new(MANIFEST_FILE))
            .ok_or(Failure::Package)?;
        if file.size > MAX_MANIFEST_BYTES as u64 {
            return Ok(None);
        }
        let url = newest.release.address(listed, &file.asset)?;
        let bytes = self.small(&url, file.size, deadline, Failure::Package)?;
        if bytes.len() as u64 != file.size || hex_sha256(&bytes) != file.sha256 {
            return Err(Failure::Package);
        }
        Ok(parse_manifest(&bytes, listed.id)
            .ok()
            .filter(|manifest| {
                manifest.version == newest.index.version
                    && manifest.provider.source == listed.source
            })
            .map(|manifest| manifest.version))
    }

    /// The newest release of `listed` and its file list, after the signature and every check on the list.
    fn newest(&self, listed: &Official, deadline: Instant) -> Result<Newest, Failure> {
        let release = self.latest(listed)?;
        let index_url = release.address(listed, INDEX_ASSET)?;
        let signature_url = release.address(listed, SIGNATURE_ASSET)?;
        let bytes = self.small(
            &index_url,
            MAX_INDEX_BYTES as u64,
            deadline,
            Failure::Package,
        )?;
        let signature = self.small(
            &signature_url,
            SIGNATURE_BYTES as u64,
            deadline,
            Failure::Signature,
        )?;
        let index =
            open_index(self.signed, listed.id, &bytes, &signature).map_err(
                |error| match error {
                    IndexError::Signature => Failure::Signature,
                    IndexError::Package => Failure::Package,
                },
            )?;
        Ok(Newest { release, index })
    }

    /// Gets the newest release of `listed` ready to move into `addons_dir`. Nothing outside a new staging folder is
    /// written, and that folder is removed again on any failure.
    pub fn prepare(&self, listed: &Official, addons_dir: &Path) -> Result<Prepared, Failure> {
        let deadline = Instant::now() + INSTALL_TIMEOUT;
        let newest = self.newest(listed, deadline)?;
        let index = &newest.index;
        let folder = addons_dir.join(listed.id);
        // An update never goes back. A later version on disk was not checked against anything, so it gets no record.
        if is_later_installed(&folder, listed.id, &index.version) {
            return Ok(Prepared::UpToDate { signed: None });
        }
        // An old signed release served as the newest one is never freshly installed. A folder already holding a later
        // version was handled above, and any installed add-on keeps working; this refuses a fresh install or a
        // downgrade before anything is downloaded.
        if !listed.allows_install(&index.version) {
            return Err(Failure::TooOld);
        }
        // A folder that is exactly the release needs no download. Anything less, such as one file more, is replaced.
        if let Ok(release) = check_staged(&folder, listed, index) {
            return Ok(Prepared::UpToDate {
                signed: Some(release),
            });
        }
        let urls: Vec<String> = index
            .files
            .iter()
            .map(|file| newest.release.address(listed, &file.asset))
            .collect::<Result<_, _>>()?;

        fs::create_dir_all(addons_dir).map_err(|_| Failure::Download)?;
        let staging = addons_dir.join(unique(STAGING_PREFIX, listed.id));
        fs::create_dir(&staging).map_err(|_| Failure::Download)?;
        let staged = index
            .files
            .iter()
            .zip(&urls)
            .try_for_each(|(file, url)| self.file(url, file, &staging, deadline))
            .and_then(|()| check_staged(&staging, listed, index));
        match staged {
            Ok(release) => Ok(Prepared::Staged {
                folder: staging,
                release,
            }),
            Err(failure) => {
                let _ = fs::remove_dir_all(&staging);
                Err(failure)
            }
        }
    }

    fn latest(&self, listed: &Official) -> Result<Release, Failure> {
        let tag_name =
            latest_tag(self.releases.as_ref(), listed.repo)?.ok_or(Failure::NotPublished)?;
        Ok(Release { tag_name })
    }

    /// The body of a release file, after at most [`MAX_REDIRECTS`] redirects, each to a GitHub download host.
    fn open(&self, url: &str, deadline: Instant) -> Result<Box<dyn Read + Send>, Failure> {
        let mut url = url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            if !is_download_url(&url) || Instant::now() >= deadline {
                break;
            }
            let reply = self
                .releases
                .get(&url, "application/octet-stream")
                .map_err(|_| Failure::Unreachable)?;
            match reply.status {
                200 => return Ok(reply.body),
                301 | 302 | 303 | 307 | 308 => url = reply.location.ok_or(Failure::Download)?,
                // The release is there and this file of it is not.
                404 => return Err(Failure::Package),
                status => return Err(Failure::of_status(status)),
            }
        }
        Err(Failure::Download)
    }

    /// A small release file, whole. Over `max` bytes is `too_big`.
    fn small(
        &self,
        url: &str,
        max: u64,
        deadline: Instant,
        too_big: Failure,
    ) -> Result<Vec<u8>, Failure> {
        let body = self.open(url, deadline)?;
        self.collect(body, max, deadline, too_big)
    }

    fn collect(
        &self,
        body: Box<dyn Read + Send>,
        max: u64,
        deadline: Instant,
        too_big: Failure,
    ) -> Result<Vec<u8>, Failure> {
        let mut all = Vec::new();
        self.read(body, deadline, |chunk| {
            if all.len() as u64 + chunk.len() as u64 > max {
                return Err(too_big);
            }
            all.extend_from_slice(chunk);
            Ok(())
        })?;
        Ok(all)
    }

    /// Downloads one listed file into `staging`, hashing as it arrives, and stops at the first byte over its size.
    fn file(
        &self,
        url: &str,
        file: &PackageFile,
        staging: &Path,
        deadline: Instant,
    ) -> Result<(), Failure> {
        let path = staging.join(&file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|_| Failure::Download)?;
        }
        // `create_new` never overwrites a file or follows a link that is already there.
        let mut out = fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| Failure::Download)?;
        let body = self.open(url, deadline)?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        self.read(body, deadline, |chunk| {
            total += chunk.len() as u64;
            if total > file.size {
                return Err(Failure::Package);
            }
            hasher.update(chunk);
            out.write_all(chunk).map_err(|_| Failure::Download)
        })?;
        out.sync_all().map_err(|_| Failure::Download)?;
        let hex: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        (total == file.size && hex == file.sha256)
            .then_some(())
            .ok_or(Failure::Package)
    }

    /// Hands `each` the body as it arrives. Reading happens on a second thread, so a server that goes quiet is given up
    /// on after the idle time even though the read itself is still blocked; the request's own limit ends that thread.
    fn read(
        &self,
        mut body: Box<dyn Read + Send>,
        deadline: Instant,
        mut each: impl FnMut(&[u8]) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        let (sender, chunks) = mpsc::sync_channel::<io::Result<Vec<u8>>>(4);
        thread::Builder::new()
            .name("banana-addon-download".into())
            .spawn(move || {
                loop {
                    let mut chunk = vec![0; CHUNK_BYTES];
                    let next = match body.read(&mut chunk) {
                        Ok(read) => {
                            chunk.truncate(read);
                            Ok(chunk)
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(error) => Err(error),
                    };
                    // An empty chunk is the end.
                    let last = !matches!(&next, Ok(chunk) if !chunk.is_empty());
                    if sender.send(next).is_err() || last {
                        return;
                    }
                }
            })
            .map_err(|_| Failure::Download)?;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match chunks.recv_timeout(self.idle.min(left)) {
                Ok(Ok(chunk)) if chunk.is_empty() => return Ok(()),
                Ok(Ok(chunk)) => each(&chunk)?,
                _ => return Err(Failure::Download),
            }
        }
    }
}

/// Whether the installed version is later than `offered`, the release's.
fn is_later_installed(folder: &Path, id: &str, offered: &str) -> bool {
    read_manifest(folder)
        .and_then(|bytes| parse_manifest(&bytes, id).ok())
        .is_some_and(|installed| is_later_version(&installed.version, offered))
}

/// Whether two relative paths name the same file, the way Windows compares them.
fn same_path(one: &Path, other: &Path) -> bool {
    one.components().count() == other.components().count()
        && one
            .components()
            .zip(other.components())
            .all(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
}

/// The hash the signed list names for the executable at `relative`, once the file at `path` is found to have it. An
/// executable the list does not name, or one that differs on disk, is refused.
pub(super) fn signed_executable(
    path: &Path,
    relative: &Path,
    index: &PackageIndex,
) -> Result<String, Failure> {
    let entry = index
        .files
        .iter()
        .find(|file| same_path(&file.path, relative))
        .ok_or(Failure::Package)?;
    hash_file(path)
        .is_ok_and(|hash| hash == entry.sha256)
        .then(|| entry.sha256.clone())
        .ok_or(Failure::Package)
}

fn read_manifest(folder: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(folder.join(MANIFEST_FILE))
        .ok()?
        .take(MAX_MANIFEST_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// The checks every add-on gets, plus: the manifest is the listed add-on, at the release's version, serving its source.
/// The manifest's bytes match the signed list by now, so one this Banana cannot read was written for a newer Banana
/// (`Failure::Newer`), not damaged on the way. The folder must hold the listed files and nothing else. Returns the record
/// of the release.
fn check_staged(
    staging: &Path,
    listed: &Official,
    index: &PackageIndex,
) -> Result<Record, Failure> {
    let bytes = read_manifest(staging).ok_or(Failure::Package)?;
    // The id and version are read first and plainly, so a release that is some other add-on, or another version than
    // the list says, is never mistaken for one that only needs a newer Banana.
    let named: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| Failure::Package)?;
    if named.get("id").and_then(serde_json::Value::as_str) != Some(listed.id)
        || named.get("version").and_then(serde_json::Value::as_str) != Some(index.version.as_str())
    {
        return Err(Failure::Package);
    }
    let manifest = parse_manifest(&bytes, listed.id).map_err(|_| Failure::Newer)?;
    if manifest.provider.source != listed.source {
        return Err(Failure::Package);
    }
    let path = executable_path(staging, &manifest).map_err(|_| Failure::Package)?;
    let executable = signed_executable(&path, &manifest.provider.executable, index)?;
    let package = package_digest(
        index
            .files
            .iter()
            .map(|file| (file.path.as_path(), file.sha256.as_str())),
    )
    .ok_or(Failure::Package)?;
    // The same comparison every start makes ([`banana_addon::Enabled::is_verified`]).
    if folder_digest(staging).as_ref() != Some(&package) {
        return Err(Failure::Package);
    }
    Ok(Record {
        executable,
        package,
    })
}

/// A folder name in the add-ons folder that nothing else is using.
fn unique(prefix: &str, id: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}{id}-{}-{nanos:x}-{next}", std::process::id())
}

/// Renames, trying for a second more: Windows can keep a just ended program's file locked for a moment.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied && tries < 20 => {
                tries += 1;
                thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// Moves a staged folder to `addons_dir\<id>`, replacing what is there. On failure the old folder is put back and the
/// staged one removed. The add-on's process must have ended.
pub fn swap_in(addons_dir: &Path, id: &str, staged: &Path) -> io::Result<()> {
    let target = addons_dir.join(id);
    let old = match fs::symlink_metadata(&target) {
        Ok(_) => {
            let old = addons_dir.join(unique(OLD_PREFIX, id));
            if let Err(error) = rename(&target, &old) {
                let _ = fs::remove_dir_all(staged);
                return Err(error);
            }
            Some(old)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            let _ = fs::remove_dir_all(staged);
            return Err(error);
        }
    };
    if let Err(error) = rename(staged, &target) {
        if let Some(old) = &old {
            let _ = rename(old, &target);
        }
        let _ = fs::remove_dir_all(staged);
        return Err(error);
    }
    if let Some(old) = old {
        discard(&old);
    }
    Ok(())
}

/// Deletes a folder that is done with. Its manifest goes first: Windows keeps a folder while a program has a file in it
/// open, and without the manifest the rest is never put back as an add-on. The next start tries again.
fn discard(folder: &Path) {
    // Not through a link, which would delete the manifest of the folder it points to.
    if fs::symlink_metadata(folder).is_ok_and(|found| found.is_dir()) {
        let _ = fs::remove_file(folder.join(MANIFEST_FILE));
    }
    let _ = fs::remove_dir_all(folder);
}

/// Deletes `addons_dir\<id>`: moved aside first, so a half deleted folder is never read as an add-on. What updates left
/// of it goes too, or the next start would put it back.
pub fn remove_folder(addons_dir: &Path, id: &str) -> io::Result<()> {
    let removed = addons_dir.join(unique(REMOVED_PREFIX, id));
    rename(&addons_dir.join(id), &removed)?;
    let _ = fs::remove_dir_all(removed);
    for (name, _) in set_aside(addons_dir).iter().filter(|(_, of)| of == id) {
        discard(&addons_dir.join(name));
    }
    Ok(())
}

/// The folders an update moved aside, newest first, each with the id of its add-on. One without a manifest is only what
/// is left of a finished update, see [`discard`].
fn set_aside(addons_dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(addons_dir) else {
        return Vec::new();
    };
    let mut found: Vec<(u128, String, String)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join(MANIFEST_FILE).is_file())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            // `<id>-<process>-<time>-<count>`, see `unique`. An id can hold dashes itself.
            let mut parts = name.strip_prefix(OLD_PREFIX)?.rsplitn(4, '-');
            let time = u128::from_str_radix(parts.nth(1)?, 16).ok()?;
            let id = parts.nth(1)?.to_owned();
            Some((time, name, id))
        })
        .collect();
    found.sort_by_key(|(time, ..)| std::cmp::Reverse(*time));
    found.into_iter().map(|(_, name, id)| (name, id)).collect()
}

/// Whether the folder of add-on `id` is gone only because an update could not finish: [`remove_leftovers`] puts it back.
pub fn is_set_aside(addons_dir: &Path, id: &str) -> bool {
    set_aside(addons_dir).iter().any(|(_, of)| of == id)
}

/// Puts back an add-on whose update was cut off between moving the old folder away and the new one in, and removes the
/// staging and replaced folders an earlier run left behind.
pub fn remove_leftovers(addons_dir: &Path) {
    for (name, id) in set_aside(addons_dir) {
        let target = addons_dir.join(id);
        if matches!(fs::symlink_metadata(&target), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            let _ = rename(&addons_dir.join(name), &target);
        }
    }
    let kept: Vec<String> = set_aside(addons_dir)
        .into_iter()
        .filter(|(_, id)| !addons_dir.join(id).exists())
        .map(|(name, _)| name)
        .collect();
    let Ok(entries) = fs::read_dir(addons_dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let left = entry.file_name().to_str().is_some_and(|name| {
            [STAGING_PREFIX, OLD_PREFIX, REMOVED_PREFIX]
                .iter()
                .any(|prefix| name.starts_with(prefix))
                // One that could not be put back now is tried again at the next start.
                && !kept.iter().any(|one| one == name)
        });
        if left {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
