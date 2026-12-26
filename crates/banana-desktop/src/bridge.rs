use crate::core_thread::{CoreHandle, CoreMsg};
use banana_ipc::{
    IpcError, MAX_FRAME_BYTES, OpName, Outbound, PROTOCOL_VERSION, RateLimiter, Reject, Sender,
    UI_ORIGIN, admit,
};
use banana_os::Frame;
use serde::Deserialize;
use std::{
    collections::VecDeque,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::Instant,
};

/// Only the page itself, the root of its origin, gets messages.
pub fn is_delivery_url(url: &str) -> bool {
    url.strip_suffix('/') == Some(UI_ORIGIN)
}

pub fn guard_delivery_script(script: &str) -> String {
    format!(r#"if (window.location.href === "{UI_ORIGIN}/") {{ {script} }}"#)
}

/// The local `windowTheme` payload: the page's current light/dark choice for the native window frame, `black` while
/// Blackout is on and `christmas` while Christmas is on. It never goes to the host. Only the exact UI envelope with these
/// booleans is accepted; anything else is not local and falls through to the normal IPC path.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WindowThemeEnvelope {
    v: u16,
    id: u32,
    sender: Sender,
    op: OpName,
    payload: WindowThemePayload,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowThemePayload {
    light: bool,
    #[serde(default)]
    black: bool,
    #[serde(default)]
    christmas: bool,
}

/// Returns the requested frame when `body` is a well-formed `windowTheme` frame from the UI; `None` for every
/// other message or a malformed one, which keeps its ordinary IPC handling.
pub fn window_theme(body: &str) -> Option<Frame> {
    if body.len() > MAX_FRAME_BYTES || !body.contains("\"windowTheme\"") {
        return None;
    }
    let envelope: WindowThemeEnvelope = serde_json::from_str(body).ok()?;
    if envelope.v != PROTOCOL_VERSION
        || envelope.sender != Sender::Ui
        || envelope.op != OpName::WindowTheme
        || envelope.id == 0
    {
        return None;
    }
    match envelope.payload {
        WindowThemePayload {
            light: true,
            black: true,
            ..
        }
        | WindowThemePayload {
            light: true,
            christmas: true,
            ..
        }
        | WindowThemePayload {
            black: true,
            christmas: true,
            ..
        } => None,
        WindowThemePayload { black: true, .. } => Some(Frame::Black),
        WindowThemePayload {
            christmas: true, ..
        } => Some(Frame::Christmas),
        WindowThemePayload { light: true, .. } => Some(Frame::Light),
        WindowThemePayload { .. } => Some(Frame::Dark),
    }
}

/// The local `windowMode` payload: the page's compact mini player on or off, and whether that window stays on top. Like
/// `windowTheme` it never goes to the host; only the exact UI envelope with the two booleans is accepted.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WindowModeEnvelope {
    v: u16,
    id: u32,
    sender: Sender,
    op: OpName,
    payload: WindowModePayload,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WindowModePayload {
    mini: bool,
    on_top: bool,
}

/// What the page asked of the native window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowMode {
    pub mini: bool,
    pub on_top: bool,
}

/// Returns the requested mode when `body` is a well-formed `windowMode` frame from the UI; `None` for every other message
/// or a malformed one, which keeps its ordinary IPC handling (and is refused there).
pub fn window_mode(body: &str) -> Option<WindowMode> {
    if body.len() > MAX_FRAME_BYTES || !body.contains("\"windowMode\"") {
        return None;
    }
    let envelope: WindowModeEnvelope = serde_json::from_str(body).ok()?;
    if envelope.v != PROTOCOL_VERSION
        || envelope.sender != Sender::Ui
        || envelope.op != OpName::WindowMode
        || envelope.id == 0
    {
        return None;
    }
    Some(WindowMode {
        mini: envelope.payload.mini,
        on_top: envelope.payload.on_top,
    })
}

/// A message the page sends to the native window itself; it never reaches the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalFrame {
    Theme(Frame),
    Window(WindowMode),
}

/// The local message in `body`, if it is one.
pub fn local_frame(body: &str) -> Option<LocalFrame> {
    window_theme(body)
        .map(LocalFrame::Theme)
        .or_else(|| window_mode(body).map(LocalFrame::Window))
}

#[derive(Debug, Default)]
struct Admission {
    limiter: RateLimiter,
    origin_drops: u64,
    rate_drops: u64,
}

#[derive(Debug)]
pub struct IpcBridge {
    clock: Instant,
    admission: Mutex<Admission>,
}

impl IpcBridge {
    pub fn new() -> Self {
        Self {
            clock: Instant::now(),
            admission: Mutex::default(),
        }
    }

    pub fn receive(&self, source_uri: &str, body: &str, core: &CoreHandle) {
        self.receive_with(source_uri, body, core, |_| {});
    }

    /// Admits one UI frame exactly like [`IpcBridge::receive`], then routes a valid local `windowTheme` message to
    /// `on_theme` instead of the core thread; every other frame goes to the core unchanged.
    pub fn receive_with<F: FnOnce(Frame)>(
        &self,
        source_uri: &str,
        body: &str,
        core: &CoreHandle,
        on_theme: F,
    ) {
        self.receive_local(source_uri, body, core, |frame| {
            if let LocalFrame::Theme(theme) = frame {
                on_theme(theme);
            }
        });
    }

    /// Admits one UI frame exactly like [`IpcBridge::receive`], then routes a valid local frame (`windowTheme` or
    /// `windowMode`) to `on_local` instead of the core thread; every other frame goes to the core unchanged.
    pub fn receive_local<F: FnOnce(LocalFrame)>(
        &self,
        source_uri: &str,
        body: &str,
        core: &CoreHandle,
        on_local: F,
    ) {
        let now_ms = self
            .clock
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        match self.admit_at(source_uri, body, now_ms) {
            Ok(frame) => {
                #[cfg(all(feature = "accounts", windows))]
                if let Some(request) = crate::account::page_request(body) {
                    let _ = core.send(CoreMsg::Account(crate::account::AccountMsg::Page(request)));
                    return;
                }
                #[cfg(feature = "listen-together")]
                if let Some(request) = crate::listen::page_request(body) {
                    let _ = core.send(CoreMsg::Listen(crate::listen::ListenMsg::Page(request)));
                    return;
                }
                if let Some(local) = local_frame(body) {
                    on_local(local);
                } else {
                    let _ = core.send(frame);
                }
            }
            Err(Reject::TooLarge) => {
                let _ = core.send(CoreMsg::ReplyError(IpcError::TooLarge));
            }
            Err(Reject::Origin | Reject::Rate) => {}
        }
    }

    pub(crate) fn admit_at(
        &self,
        source_uri: &str,
        body: &str,
        now_ms: u64,
    ) -> Result<CoreMsg, Reject> {
        let mut state = self
            .admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        admit(source_uri, body, &mut state.limiter, now_ms)
            .map(|bytes| CoreMsg::Frame(Sender::Ui, bytes))
            .inspect_err(|reject| match reject {
                Reject::Origin => state.origin_drops = state.origin_drops.saturating_add(1),
                Reject::Rate => state.rate_drops = state.rate_drops.saturating_add(1),
                Reject::TooLarge => {}
            })
    }

    pub fn drop_counts(&self) -> (u64, u64) {
        let state = self
            .admission
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        (state.origin_drops, state.rate_drops)
    }
}

impl Default for IpcBridge {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
pub struct ShellIds(AtomicU32);

impl ShellIds {
    pub fn next(&self) -> u32 {
        self.0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                Some(if id == u32::MAX { 1 } else { id + 1 })
            })
            .expect("counter always advances")
    }

    #[cfg(test)]
    pub(crate) fn seeded(id: u32) -> Self {
        Self(AtomicU32::new(id))
    }
}

impl Default for ShellIds {
    fn default() -> Self {
        Self(AtomicU32::new(1))
    }
}

/// What the window thread does on a probe tick.
#[derive(Debug, PartialEq, Eq)]
pub enum ProbeAction {
    /// Ask the page of this generation to answer.
    Send(u64),
    /// Build a new web view for this generation.
    Rebuild {
        generation: u64,
        count: u64,
        reason: RebuildReason,
    },
    /// A rebuild is due, but three came close together. The page is still asked to answer, and the next rebuild waits
    /// until `until_ms`. Banana never quits over this: the music plays on without the page.
    Held {
        generation: u64,
        until_ms: u64,
        reason: RebuildReason,
    },
}

/// Why a web view is rebuilt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildReason {
    /// The page did not answer for `waited_ms`.
    Unanswered { waited_ms: u64 },
    /// The page did not finish loading in `waited_ms`.
    LoadTimeout { waited_ms: u64 },
    /// WebView2 said the page's process or its browser process ended.
    ProcessExited,
}

impl RebuildReason {
    /// The reason as it is written to the log.
    pub fn describe(self) -> String {
        match self {
            Self::Unanswered { waited_ms } => format!("reason=unanswered waited_ms={waited_ms}"),
            Self::LoadTimeout { waited_ms } => format!("reason=load_timeout waited_ms={waited_ms}"),
            Self::ProcessExited => "reason=process_exited".to_owned(),
        }
    }
}

/// Watches that the page still runs. The window thread calls [`Probe::deadline`] every two seconds and sends the page
/// a tiny script; the answer comes back through [`Probe::callback`].
///
/// WebView2 slows a page down a lot when its window is covered by other windows or minimized, and Windows gives it
/// less CPU while another app (a game) is busy. A healthy page can then take several seconds to answer. So a page is
/// rebuilt only after it has not answered for [`UNANSWERED_LIMIT_MS`], after a load that never finishes, or after
/// WebView2 reports that its process ended. Rebuilds are limited to [`REBUILDS_PER_WINDOW`] in
/// [`REBUILD_WINDOW_MS`]; past that the next one waits. Nothing here ever ends the app.
#[derive(Debug, Default)]
pub struct Probe {
    generation: u64,
    /// When the oldest probe that has not been answered yet was sent.
    unanswered_since: Option<u64>,
    /// When `deadline` last ran, to notice time the window thread or the whole PC stood still.
    last_tick: Option<u64>,
    rebuilds: u64,
    recent_rebuilds: VecDeque<u64>,
    /// Start of the current generation's page load. `None` means no load is awaited.
    load_started: Option<u64>,
    /// WebView2 reported that the current page's process ended.
    exited: bool,
}

/// A loaded page that has not answered for this long is rebuilt. A page that is only slowed down answers well within
/// it; one that is really stuck is recovered.
pub const UNANSWERED_LIMIT_MS: u64 = 30_000;
/// A page that has not finished loading after this long is rebuilt.
pub const PAGE_LOAD_DEADLINE_MS: u64 = 30_000;
/// The first load of the process gets a longer budget: a cold WebView2 profile
/// on a slow disk can take well over 15 s.
pub const FIRST_LOAD_DEADLINE_MS: u64 = 60_000;
/// A gap this long between two ticks (they come every two seconds) means the window thread or the whole PC stood
/// still, as in sleep. That time says nothing about the page, so the waits start again.
pub const CLOCK_JUMP_MS: u64 = 10_000;
/// At most this many rebuilds in [`REBUILD_WINDOW_MS`]; the next one waits until the oldest is that old.
pub const REBUILDS_PER_WINDOW: usize = 3;
pub const REBUILD_WINDOW_MS: u64 = 10 * 60_000;
/// An answer that took at least this long is written to the log. Before, a page that took this long was rebuilt.
pub const SLOW_ANSWER_MS: u64 = 4_000;

impl Probe {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Starts the page-load clock for the current generation. Call it after
    /// every webview build. Without it the load deadline stays off.
    pub fn expect_load(&mut self, now_ms: u64) {
        self.load_started = Some(now_ms);
    }

    /// Marks the page of `generation` as loaded and returns how long the load took. Older generations are ignored.
    /// The page is given a fresh wait from here: what it did not answer while loading belongs to the load.
    pub fn page_loaded(&mut self, generation: u64, now_ms: u64) -> Option<u64> {
        if generation != self.generation {
            return None;
        }
        self.unanswered_since = None;
        self.load_started.take().map(|at| now_ms.saturating_sub(at))
    }

    /// The page of `generation` answered. Returns how long the oldest unanswered probe waited. Older generations are
    /// ignored.
    pub fn callback(&mut self, generation: u64, now_ms: u64) -> Option<u64> {
        if generation != self.generation {
            return None;
        }
        self.unanswered_since
            .take()
            .map(|at| now_ms.saturating_sub(at))
    }

    /// WebView2 reported that the page of `generation` lost its process. The next tick rebuilds it.
    pub fn process_exited(&mut self, generation: u64) {
        if generation == self.generation {
            self.exited = true;
        }
    }

    pub fn deadline(&mut self, now_ms: u64) -> ProbeAction {
        if self
            .last_tick
            .is_some_and(|last| now_ms.saturating_sub(last) >= CLOCK_JUMP_MS)
        {
            if self.unanswered_since.is_some() {
                self.unanswered_since = Some(now_ms);
            }
            if self.load_started.is_some() {
                self.load_started = Some(now_ms);
            }
        }
        self.last_tick = Some(now_ms);

        let budget = if self.rebuilds == 0 {
            FIRST_LOAD_DEADLINE_MS
        } else {
            PAGE_LOAD_DEADLINE_MS
        };
        let waited = |since: Option<u64>| since.map(|at| now_ms.saturating_sub(at));
        let reason = if self.exited {
            Some(RebuildReason::ProcessExited)
        } else if let Some(waited_ms) = waited(self.load_started) {
            // While the page loads, only the load deadline counts.
            (waited_ms >= budget).then_some(RebuildReason::LoadTimeout { waited_ms })
        } else {
            waited(self.unanswered_since)
                .filter(|&waited_ms| waited_ms >= UNANSWERED_LIMIT_MS)
                .map(|waited_ms| RebuildReason::Unanswered { waited_ms })
        };
        let Some(reason) = reason else {
            self.unanswered_since.get_or_insert(now_ms);
            return ProbeAction::Send(self.generation);
        };

        while self
            .recent_rebuilds
            .front()
            .is_some_and(|&at| now_ms.saturating_sub(at) >= REBUILD_WINDOW_MS)
        {
            self.recent_rebuilds.pop_front();
        }
        if self.recent_rebuilds.len() >= REBUILDS_PER_WINDOW {
            let until_ms = self
                .recent_rebuilds
                .front()
                .map_or(now_ms, |&at| at + REBUILD_WINDOW_MS);
            self.unanswered_since.get_or_insert(now_ms);
            return ProbeAction::Held {
                generation: self.generation,
                until_ms,
                reason,
            };
        }

        self.exited = false;
        self.unanswered_since = None;
        self.load_started = None;
        self.rebuilds += 1;
        self.recent_rebuilds.push_back(now_ms);
        self.generation += 1;
        ProbeAction::Rebuild {
            generation: self.generation,
            count: self.rebuilds,
            reason,
        }
    }
}

/// What the core says to a page that listens already but has not finished loading.
///
/// A page asks for the library and the settings as soon as its scripts run. WebView2 calls the load finished only when
/// the fonts and pictures are there too, and the window shows then. The answers wait here for that moment. Handed over at
/// once, they would add their covers to what the load waits for, and the window would show later.
#[derive(Debug, Default)]
pub struct EarlyAnswers {
    /// The web view whose page has sent a message. Before its first one, a page has no listener.
    listens: Option<u64>,
    waiting: Vec<Outbound>,
}

impl EarlyAnswers {
    /// The page of `generation` sent a message, so its scripts run.
    pub fn page_spoke(&mut self, generation: u64) {
        if self.listens != Some(generation) {
            self.listens = Some(generation);
            // What is left was for the page of a web view that is gone.
            self.waiting.clear();
        }
    }

    /// Keeps `messages` for the page of `generation`, which still loads.
    pub fn keep(&mut self, generation: u64, messages: Vec<Outbound>) {
        if self.listens == Some(generation) {
            // A place in the song is out of date by then. The snapshot after the load brings the new one.
            self.waiting.extend(
                messages
                    .into_iter()
                    .filter(|message| !matches!(message, Outbound::Position { .. })),
            );
        }
    }

    /// The page of `generation` has loaded: what waited for it, in the order it came.
    pub fn take(&mut self, generation: u64) -> Vec<Outbound> {
        if self.listens == Some(generation) {
            std::mem::take(&mut self.waiting)
        } else {
            Vec::new()
        }
    }
}
