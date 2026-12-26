//! Starts the Apple side for the core thread: decides at startup what Apple Music can do this run, and when the helper may
//! start, wires the supervisor, the catalog and the worker together.
//!
//! The helper starts only when both gates are on ([`APPLE_ROUTE_READY`] and `APPLE_HOST_ENABLED`) and the helper is found next
//! to Banana. Otherwise the route only shows a typed status. No stored developer token is needed: the helper takes the one of
//! Apple's web player, and a stored one is only its fallback. The decision is [`plan`], a pure function, so the gate rule is
//! tested without starting anything.
//!
//! A helper that may start does so with Banana only when somebody may be signed in or a sign out is owed. Otherwise the card
//! shows signed out, and the helper starts when the listener presses Sign in ([`Waiting`]).

use super::catalog::{Catalog, HelperLink, LinkRecv};
use super::locate::{LocateError, locate};
use super::token::StoredTokenSource;
use super::worker::{ArtPipe, Worker, WorkerMsg, WorkerOut};
use crate::art::MemoryArt;
use crate::core_thread::{APPLE_ROUTE_READY, AppleLeft, AppleSide, AppleStart, CoreMsg};
use crate::{config, diag_log::DiagLog};
use banana_apple::art::HttpFetcher;
use banana_apple::machine::Policy;
use banana_apple::process::SpawnSpec;
use banana_apple::protocol::Command;
use banana_apple::supervisor::{
    CommandError, Handle, IssuedToken, SupervisorConfig, TokenError, TokenSource,
};
use banana_core::player::PlayerCommand;
use banana_host::{AppleEvent, AppleRequest};
use banana_ipc::{AppleReason, AppleState};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::{path::Path, time::SystemTime};

/// What Apple Music does this run.
#[derive(Debug)]
pub(crate) enum Plan {
    /// The helper can start with this spec, now or at a Sign in.
    Start(SpawnSpec),
    /// Show only this status; the helper does not start.
    Status(AppleState, Option<AppleReason>),
}

/// The startup decision. `None` while either gate is off: then nothing about Apple Music exists this run.
pub(crate) fn plan(
    route_ready: bool,
    host_enabled: bool,
    helper: Result<SpawnSpec, LocateError>,
) -> Option<Plan> {
    if !(route_ready && host_enabled) {
        return None;
    }
    Some(match helper {
        Err(LocateError::HelperMissing) => Plan::Status(AppleState::NotInstalled, None),
        Err(LocateError::Unverifiable) => {
            Plan::Status(AppleState::Unavailable, Some(AppleReason::ConfigureFailed))
        }
        Err(LocateError::UnsafePath | LocateError::Io(_)) => {
            Plan::Status(AppleState::Unavailable, Some(AppleReason::DataDirUnusable))
        }
        Ok(spec) => Plan::Start(spec),
    })
}

/// The supervisor handle shared by the catalog (its notices) and the worker (its diagnostics).
struct SharedHandle(Arc<Mutex<Handle>>);

fn lock(handle: &Mutex<Handle>) -> MutexGuard<'_, Handle> {
    handle.lock().unwrap_or_else(PoisonError::into_inner)
}

impl HelperLink for SharedHandle {
    fn send(&self, command: &Command) -> Result<u32, CommandError> {
        lock(&self.0).send(command)
    }

    fn try_notice(&self) -> LinkRecv {
        match lock(&self.0).notices().try_recv() {
            Ok(notice) => LinkRecv::Notice(notice),
            Err(TryRecvError::Empty) => LinkRecv::Empty,
            Err(TryRecvError::Disconnected) => LinkRecv::Closed,
        }
    }
}

/// An Apple side that only shows a status.
struct StatusOnly;

impl AppleSide for StatusOnly {
    fn wants_local(&self) -> bool {
        false
    }

    fn send(&mut self, _: Vec<AppleRequest>) {}
}

/// The running worker.
struct Live {
    tx: Sender<WorkerMsg>,
}

impl AppleSide for Live {
    fn wants_local(&self) -> bool {
        true
    }

    fn send(&mut self, requests: Vec<AppleRequest>) {
        let _ = self.tx.send(WorkerMsg::Requests(requests));
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // The worker ends, which drops the catalog and the last handle, which shuts the supervisor down.
        let _ = self.tx.send(WorkerMsg::Stop);
    }
}

/// Starts the worker and gives it these messages first. `None` when it could not start.
type LateStart = Box<dyn FnOnce(Vec<WorkerMsg>) -> Option<Box<dyn AppleSide>> + Send>;

/// Nobody is signed in: the helper starts when the listener presses Sign in.
struct Waiting {
    start: Option<LateStart>,
    running: Option<Box<dyn AppleSide>>,
    /// The newest volume, for the worker once it runs.
    volume: Option<AppleRequest>,
    /// The newest output device, likewise. The router hands it over only when it changes.
    output: Option<AppleRequest>,
    core: Sender<CoreMsg>,
}

impl Waiting {
    fn new(core: Sender<CoreMsg>, start: LateStart) -> Self {
        status(&core, AppleState::SignedOut, None);
        Self {
            start: Some(start),
            running: None,
            volume: None,
            output: None,
            core,
        }
    }
}

impl AppleSide for Waiting {
    fn wants_local(&self) -> bool {
        true
    }

    fn send(&mut self, requests: Vec<AppleRequest>) {
        if let Some(running) = &mut self.running {
            return running.send(requests);
        }
        let mut first = Vec::new();
        for request in requests {
            match request {
                AppleRequest::Player(PlayerCommand::SetVolume { .. }) => {
                    self.volume = Some(request);
                }
                AppleRequest::Output(_) => self.output = Some(request),
                AppleRequest::SignIn => first.push(WorkerMsg::SignInWhenReady),
                AppleRequest::SignOut => first.push(WorkerMsg::Requests(vec![request])),
                // The router asks for songs, pages and covers only while somebody is signed in. What still comes, such as an
                // empty list of queue covers, expects no answer.
                _ => {}
            }
        }
        if first.is_empty() {
            return;
        }
        let Some(start) = self.start.take() else {
            return;
        };
        let settings: Vec<_> = [self.volume.take(), self.output.take()]
            .into_iter()
            .flatten()
            .collect();
        if !settings.is_empty() {
            first.insert(0, WorkerMsg::Requests(settings));
        }
        self.running = start(first);
        if self.running.is_none() {
            status(
                &self.core,
                AppleState::Unavailable,
                Some(AppleReason::HelperFailing),
            );
        }
    }
}

/// Whether the helper starts with Banana. Without its profile folder there is no sign-in to find, whatever was remembered. A
/// folder and nothing remembered is an earlier version's, so the helper has to say.
fn starts_now(left: AppleLeft, data_dir: &Path) -> bool {
    match left {
        AppleLeft::SignOutOwed => true,
        AppleLeft::MaybeSignedIn => data_dir.try_exists().unwrap_or(true),
        AppleLeft::SignedOut => false,
    }
}

fn status(core: &Sender<CoreMsg>, state: AppleState, reason: Option<AppleReason>) {
    let _ = core.send(CoreMsg::Apple(AppleEvent::Status { state, reason }));
}

/// The Apple side's builder, or `None` while either gate is off. `local_app_data` is `%LOCALAPPDATA%`; `art` is the
/// desktop's in-memory art store, served on the `/art/` route.
pub(crate) fn starter(local_app_data: PathBuf, art: Arc<MemoryArt>) -> Option<AppleStart> {
    starter_with(
        APPLE_ROUTE_READY,
        banana_apple::APPLE_HOST_ENABLED,
        || locate(&local_app_data),
        art,
    )
}

/// [`starter`] with the gates and the startup read passed in, so a test can see whether it happens.
fn starter_with(
    route_ready: bool,
    host_enabled: bool,
    helper: impl FnOnce() -> Result<SpawnSpec, LocateError>,
    art: Arc<MemoryArt>,
) -> Option<AppleStart> {
    // The gates first: with either off, startup reads nothing about Apple Music.
    if !(route_ready && host_enabled) {
        return None;
    }
    let decided = plan(route_ready, host_enabled, helper())?;
    Some(Box::new(
        move |core: Sender<CoreMsg>, left: AppleLeft| -> Box<dyn AppleSide> {
            match decided {
                Plan::Status(state, reason) => {
                    status(&core, state, reason);
                    Box::new(StatusOnly)
                }
                Plan::Start(spec) if !starts_now(left, &spec.data_dir) => {
                    let to_core = core.clone();
                    Box::new(Waiting::new(
                        core,
                        Box::new(move |first| {
                            let live = start(spec, art, to_core)?;
                            for message in first {
                                let _ = live.tx.send(message);
                            }
                            Some(Box::new(live))
                        }),
                    ))
                }
                Plan::Start(spec) => match start(spec, art, core.clone()) {
                    Some(live) => Box::new(live),
                    None => {
                        status(
                            &core,
                            AppleState::Unavailable,
                            Some(AppleReason::HelperFailing),
                        );
                        Box::new(StatusOnly)
                    }
                },
            }
        },
    ))
}

/// A token source that tells the worker the lifetime of every stored token it mints, so the card's expiry warning follows the
/// token each helper is configured with, a rotated one too. The warning goes away when the helper says it uses the web
/// player's token instead.
struct ReportingTokens<T: TokenSource> {
    inner: T,
    worker: Sender<WorkerMsg>,
}

impl<T: TokenSource> TokenSource for ReportingTokens<T> {
    fn mint(&mut self) -> Result<IssuedToken, TokenError> {
        let issued = self.inner.mint()?;
        let _ = self
            .worker
            .send(WorkerMsg::TokenLifetime(issued.expires_in));
        Ok(issued)
    }
}

/// The worker lines written to the log file. They are made of fixed words, numbers and MusicKit's short reason codes, never a
/// title, id or address.
fn kept_in_the_log(line: &str) -> bool {
    [
        "apple browse ",
        "apple cover lookup failed",
        "apple playback fail",
        "apple play refused",
    ]
    .iter()
    .any(|start| line.starts_with(start))
}

/// Starts the supervisor, the catalog and the worker thread.
fn start(spec: SpawnSpec, art: Arc<MemoryArt>, core: Sender<CoreMsg>) -> Option<Live> {
    let config = SupervisorConfig {
        spec,
        policy: Policy {
            refused_token_waits: banana_apple::process::token_server().is_some(),
            ..Policy::default()
        },
        app_name: "Banana".into(),
        app_build: env!("CARGO_PKG_VERSION").into(),
    };
    // The worker's channel first, so the lifetime of the first token waits there until the worker runs.
    let (tx, rx) = mpsc::channel();
    let tokens = ReportingTokens {
        inner: StoredTokenSource::new(),
        worker: tx.clone(),
    };
    let handle = banana_apple::supervisor::start(config, tokens).ok()?;
    let commander = handle.sender();
    let handle = Arc::new(Mutex::new(handle));
    let (notices, answers) = (tx.clone(), tx.clone());
    let catalog = Catalog::new(
        SharedHandle(Arc::clone(&handle)),
        move |notice| {
            let _ = notices.send(WorkerMsg::Notice(notice));
        },
        move || {
            let _ = answers.send(WorkerMsg::Answered);
        },
    )
    .ok()?;
    let diagnostics = Box::new(move || lock(&handle).diagnostics());
    let worker = Worker::new(
        commander,
        catalog,
        diagnostics,
        ArtPipe {
            fetcher: Arc::new(HttpFetcher::new()),
            store: art,
        },
        tx.clone(),
    );
    // A release build has no console: without the file, why a list or a cover failed would be gone.
    let diag = config::base_data_directory().map(|base| {
        DiagLog::new(&config::app_data_directory(
            &base,
            std::env::var_os("BANANA_DATA_DIR").as_deref(),
            cfg!(feature = "cdp-test"),
        ))
    });
    std::thread::Builder::new()
        .name("apple-worker".into())
        .spawn(move || {
            worker.run(rx, |out| {
                core.send(match out {
                    WorkerOut::Event(event) => CoreMsg::Apple(event),
                    WorkerOut::Log(line) => {
                        if let Some(diag) = diag.as_ref().filter(|_| kept_in_the_log(&line)) {
                            diag.write(SystemTime::now(), &line);
                        }
                        CoreMsg::AppleLog(line)
                    }
                    WorkerOut::SignOutOwed(owed) => CoreMsg::AppleSignOutOwed(owed),
                    WorkerOut::SignedIn(signed_in) => CoreMsg::AppleSignedIn(signed_in),
                })
                .is_ok()
            });
        })
        .ok()?;
    Some(Live { tx })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Sol (98ec8ea) finding 4: every token the supervisor mints, a rotated one too, reports its lifetime to the worker.
    #[test]
    fn every_minted_token_reports_its_lifetime_to_the_worker() {
        struct Rotating(Vec<Duration>);
        impl TokenSource for Rotating {
            fn mint(&mut self) -> Result<IssuedToken, TokenError> {
                let expires_in = self.0.pop().ok_or(TokenError)?;
                Ok(IssuedToken {
                    token: banana_core::secret::Secret::new("t".to_owned()),
                    expires_in,
                })
            }
        }
        let (tx, rx) = mpsc::channel();
        let day = Duration::from_secs(86_400);
        let mut tokens = ReportingTokens {
            inner: Rotating(vec![day * 60, day]),
            worker: tx,
        };
        assert!(tokens.mint().is_ok());
        assert!(tokens.mint().is_ok());
        assert!(tokens.mint().is_err(), "a failed mint reports nothing");
        let lifetimes: Vec<Duration> = rx
            .try_iter()
            .map(|message| match message {
                WorkerMsg::TokenLifetime(left) => left,
                _ => panic!("only lifetimes"),
            })
            .collect();
        assert_eq!(lifetimes, [day, day * 60]);
    }

    fn spec() -> SpawnSpec {
        SpawnSpec {
            electron_exe: PathBuf::from("C:/Banana/apple-player/electron.exe"),
            app_dir: PathBuf::from("C:/Banana/apple-player/app"),
            data_dir: PathBuf::from("C:/Users/x/AppData/Local/Banana/apple-player"),
            files: None,
        }
    }

    #[test]
    fn the_helper_starts_with_banana_only_when_a_sign_in_may_exist() {
        let root = std::env::temp_dir().join(format!("banana-apple-left-{}", std::process::id()));
        let missing = root.join("missing");
        std::fs::create_dir_all(&root).unwrap();
        assert!(starts_now(AppleLeft::MaybeSignedIn, &root));
        assert!(!starts_now(AppleLeft::MaybeSignedIn, &missing));
        assert!(!starts_now(AppleLeft::SignedOut, &root));
        assert!(starts_now(AppleLeft::SignOutOwed, &missing));
        std::fs::remove_dir_all(&root).unwrap();
    }

    fn volume(percent: u8) -> AppleRequest {
        AppleRequest::Player(PlayerCommand::SetVolume {
            percent,
            muted: false,
        })
    }

    #[test]
    fn a_waiting_side_starts_the_helper_once_at_a_sign_in_with_the_newest_volume_and_output() {
        struct Running(Sender<Vec<AppleRequest>>);
        impl AppleSide for Running {
            fn wants_local(&self) -> bool {
                true
            }
            fn send(&mut self, requests: Vec<AppleRequest>) {
                self.0.send(requests).unwrap();
            }
        }
        let (core, to_core) = mpsc::channel();
        let (started_tx, started) = mpsc::channel();
        let (later_tx, later) = mpsc::channel();
        let mut side = Waiting::new(
            core,
            Box::new(move |first| {
                started_tx.send(first).unwrap();
                Some(Box::new(Running(later_tx)))
            }),
        );
        assert!(side.wants_local());
        assert!(matches!(
            to_core.try_recv(),
            Ok(CoreMsg::Apple(AppleEvent::Status {
                state: AppleState::SignedOut,
                reason: None
            }))
        ));
        let output = |seq| AppleRequest::Output(banana_playback::WebOutput { seq, device: None });
        side.send(vec![volume(20), output(1), AppleRequest::Retry]);
        side.send(vec![
            volume(30),
            output(2),
            AppleRequest::CancelArtistMotion,
        ]);
        assert!(started.try_recv().is_err(), "nothing starts by itself");
        side.send(vec![AppleRequest::SignIn]);
        let first = started.try_recv().expect("started");
        assert!(matches!(
            first.as_slice(),
            [WorkerMsg::Requests(seed), WorkerMsg::SignInWhenReady] if *seed == [volume(30), output(2)]
        ));
        side.send(vec![AppleRequest::SignIn]);
        assert_eq!(later.try_recv().unwrap(), [AppleRequest::SignIn]);
        assert!(to_core.try_recv().is_err());
    }

    #[test]
    fn a_waiting_side_whose_helper_cannot_start_says_so() {
        let (core, to_core) = mpsc::channel();
        let mut side = Waiting::new(core, Box::new(|_| None));
        side.send(vec![AppleRequest::SignIn]);
        assert!(matches!(
            to_core.try_iter().last(),
            Some(CoreMsg::Apple(AppleEvent::Status {
                state: AppleState::Unavailable,
                reason: Some(AppleReason::HelperFailing)
            }))
        ));
        side.send(vec![AppleRequest::SignIn]);
    }

    /// The two gates flip together, in one commit, with the UI that shows Apple Music.
    #[test]
    fn the_route_gate_and_the_helper_gate_are_one_switch() {
        let route = std::hint::black_box(APPLE_ROUTE_READY);
        let host = std::hint::black_box(banana_apple::APPLE_HOST_ENABLED);
        assert_eq!(
            route, host,
            "APPLE_ROUTE_READY and APPLE_HOST_ENABLED flip together"
        );
        if route {
            let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui/js");
            let mut found = false;
            for entry in std::fs::read_dir(ui).expect("ui/js").flatten() {
                let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
                found |= text.contains("appleStatus") && text.contains("appleSearch");
            }
            assert!(
                found,
                "the route is on, so the UI must show the Apple card and search"
            );
        }
    }

    #[test]
    fn the_default_build_turns_both_gates_on() {
        assert!(std::hint::black_box(APPLE_ROUTE_READY));
        assert!(std::hint::black_box(banana_apple::APPLE_HOST_ENABLED));
        // With both gates on, startup builds the Apple side even when no helper is installed; the plan then shows a status.
        let started = starter(std::env::temp_dir(), Arc::new(MemoryArt::default()));
        assert!(
            started.is_some(),
            "the route gate is on, so startup builds the Apple side"
        );
        // Even with a helper, a gate that is off means no plan, so `supervisor::start` is never reached.
        for (route, host) in [(false, false), (true, false), (false, true)] {
            assert!(plan(route, host, Ok(spec())).is_none(), "{route} {host}");
        }
    }

    /// Security (16597d4): a gate that is off means startup does not even look for the helper.
    #[test]
    fn with_a_gate_off_startup_reads_nothing() {
        for (route, host) in [(false, false), (true, false), (false, true)] {
            let started = starter_with(
                route,
                host,
                || panic!("the helper was looked for with a gate off"),
                Arc::new(MemoryArt::default()),
            );
            assert!(started.is_none(), "{route} {host}");
        }
    }

    /// The status a plan shows, or `None` when it starts the helper.
    fn shown(helper: Result<SpawnSpec, LocateError>) -> Option<(AppleState, Option<AppleReason>)> {
        match plan(true, true, helper).expect("both gates on") {
            Plan::Start(_) => None,
            Plan::Status(state, reason) => Some((state, reason)),
        }
    }

    /// The web player's token comes from the helper, so a PC with no stored token starts it too.
    #[test]
    fn the_helper_can_start_whenever_it_is_found() {
        use AppleReason as R;
        use AppleState as S;
        assert!(matches!(
            plan(true, true, Ok(spec())),
            Some(Plan::Start(started)) if started.electron_exe == spec().electron_exe
        ));
        assert_eq!(
            shown(Err(LocateError::HelperMissing)),
            Some((S::NotInstalled, None))
        );
        assert_eq!(
            shown(Err(LocateError::Unverifiable)),
            Some((S::Unavailable, Some(R::ConfigureFailed)))
        );
        assert_eq!(
            shown(Err(LocateError::UnsafePath)),
            Some((S::Unavailable, Some(R::DataDirUnusable)))
        );
    }
}
