//! The account's calls to the Banana website, one at a time on a thread of their own, and the browser sign-in: PKCE
//! (S256) with the answer coming to `127.0.0.1` on a random port, one answer, then closed (RFC 8252). Banana never sees
//! the listener's Google, Discord or email sign-in.

use super::leaving::Leaving;
use super::{AccountMsg, Kind, Site};
use crate::core_thread::CoreMsg;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// How long the browser has to come back.
const SIGN_IN_FOR: Duration = Duration::from_secs(600);
/// The browser's whole request to `127.0.0.1` must fit in this.
const MAX_REQUEST: usize = 4096;
/// The time one connection has for its whole request.
const CONNECTION_FOR: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER: u64 = 1024 * 1024;
/// Cancels the key the call carries.
pub const REVOKE: &str = "/api/v1/device/revoke";

#[derive(Debug)]
pub enum Job {
    /// One sign-in, with its own number and cancel switch, so a cancelled one can't end the next.
    SignIn {
        attempt: u32,
        cancel: Arc<AtomicBool>,
    },
    Call {
        kind: Kind,
        method: &'static str,
        path: String,
        body: Option<String>,
        token: Zeroizing<String>,
        /// Sent as `If-None-Match`, for an answer that may not have changed.
        etag: Option<String>,
    },
    /// The last calls when Banana ends, one after the other. Once the site can't be reached the rest is left out.
    /// `telling` is dropped after them.
    Last {
        calls: Vec<LastCall>,
        telling: mpsc::Sender<()>,
    },
}

/// One of the last calls. Nobody waits for its answer.
#[derive(Debug)]
pub struct LastCall {
    pub method: &'static str,
    pub path: &'static str,
    body: Option<String>,
    token: Zeroizing<String>,
}

impl LastCall {
    pub fn new(
        method: &'static str,
        path: &'static str,
        body: Option<String>,
        token: Zeroizing<String>,
    ) -> Self {
        Self {
            method,
            path,
            body,
            token,
        }
    }
}

impl Job {
    pub fn call(
        kind: Kind,
        method: &'static str,
        path: &str,
        body: Option<String>,
        token: Zeroizing<String>,
    ) -> Self {
        Self::Call {
            kind,
            method,
            path: path.to_owned(),
            body,
            token,
            etag: None,
        }
    }

    /// The same call, asking for an answer only when it changed since `etag`.
    pub fn with_etag(mut self, tag: Option<String>) -> Self {
        if let Self::Call { etag, .. } = &mut self {
            *etag = tag;
        }
        self
    }

    pub fn kind(&self) -> Option<Kind> {
        match self {
            Self::SignIn { .. } | Self::Last { .. } => None,
            Self::Call { kind, .. } => Some(*kind),
        }
    }
}

#[derive(Debug)]
pub enum Done {
    /// The address the browser opens. Shown to the page only in test builds against a server on this PC.
    Connect {
        attempt: u32,
        url: String,
    },
    SignedIn {
        attempt: u32,
        token: Zeroizing<String>,
        handle: String,
        name: String,
    },
    SignInFailed {
        attempt: u32,
    },
    /// The answer to a call. A failure to reach the site is status 0.
    Answer {
        kind: Kind,
        status: u16,
        body: String,
        /// The answer's `ETag`, when it had a short plain one.
        etag: Option<String>,
    },
}

/// The proxy rules of Banana's other requests: `HTTPS_PROXY` and its relatives, else the one set in Windows. A test
/// server on this PC is reached directly.
pub(super) fn agent(site: &Site, longest: Duration) -> ureq::Agent {
    agent_with(
        site,
        longest,
        if site.local {
            None
        } else {
            banana_api::system_proxy()
        },
    )
}

pub(super) fn agent_with(
    site: &Site,
    longest: Duration,
    proxy: Option<ureq::Proxy>,
) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(!site.local)
        .proxy(proxy)
        .tls_config(banana_api::windows_roots())
        .max_redirects(0)
        .http_status_as_error(false)
        .max_response_header_size(32 * 1024)
        .timeout_global(Some(longest))
        .user_agent("Banana")
        .build()
        .new_agent()
}

fn client() -> String {
    format!("banana-desktop/{}", env!("CARGO_PKG_VERSION"))
}

/// One call. Returns the status (0 when the site couldn't be reached), the body and the answer's ETag.
pub(super) fn call(
    agent: &ureq::Agent,
    site: &Site,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
    etag: Option<&str>,
) -> (u16, String, Option<String>) {
    let url = format!("{}{path}", site.base);
    let bearer = token.map(|t| Zeroizing::new(format!("Bearer {t}")));
    let result = match (method, body) {
        ("GET" | "DELETE", None) => {
            let mut request = if method == "GET" {
                agent.get(&url)
            } else {
                agent.delete(&url)
            }
            .header("Banana-Client", client());
            if let Some(bearer) = &bearer {
                request = request.header("Authorization", bearer.as_str());
            }
            if let Some(etag) = etag {
                request = request.header("If-None-Match", etag);
            }
            request.call()
        }
        (method, body) => {
            let mut request = match method {
                "PUT" => agent.put(&url),
                _ => agent.post(&url),
            }
            .header("Banana-Client", client())
            .header("Content-Type", "application/json");
            if let Some(bearer) = &bearer {
                request = request.header("Authorization", bearer.as_str());
            }
            request.send(body.unwrap_or("{}"))
        }
    };
    match result {
        Ok(mut response) => {
            let status = response.status().as_u16();
            let etag = response
                .headers()
                .get("etag")
                .and_then(|v| v.to_str().ok())
                .filter(|v| v.len() <= 100 && v.bytes().all(|b| b.is_ascii_graphic()))
                .map(str::to_owned);
            let text = response
                .body_mut()
                .with_config()
                .limit(MAX_ANSWER)
                .read_to_string()
                .unwrap_or_default();
            (status, text, etag)
        }
        Err(_) => (0, String::new(), None),
    }
}

/// Whether the answer to [`REVOKE`] ends it: the site has cancelled the key, or doesn't know it any more.
pub fn key_is_over(status: u16) -> bool {
    matches!(status, 200..=299 | 401)
}

/// Starts the worker. `None` when the thread can't start: then the account part stays away.
pub fn start(
    site: Site,
    back: mpsc::Sender<CoreMsg>,
    leaving: Leaving,
) -> Option<mpsc::Sender<Job>> {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("banana-account".into())
        .spawn(move || {
            let agent = agent(&site, CALL_TIMEOUT);
            // One call with a key. A key that is over is taken out here: when Banana ends, nobody else hears the answer.
            let send =
                |method: &str, path: &str, body: Option<&str>, key: &str, etag: Option<&str>| {
                    let answer = call(&agent, &site, method, path, body, Some(key), etag);
                    if path == REVOKE && key_is_over(answer.0) {
                        leaving.cancelled(key);
                    }
                    answer
                };
            for job in rx {
                let done = match job {
                    Job::SignIn { attempt, cancel } => {
                        sign_in(&agent, &site, &back, attempt, &cancel)
                    }
                    Job::Call {
                        kind,
                        method,
                        path,
                        body,
                        token,
                        etag,
                    } => {
                        let (status, body, etag) =
                            send(method, &path, body.as_deref(), &token, etag.as_deref());
                        Done::Answer {
                            kind,
                            status,
                            body,
                            etag,
                        }
                    }
                    Job::Last { calls, telling } => {
                        for last in calls {
                            // The call before these has done it.
                            if last.path == REVOKE && !leaving.waits(&last.token) {
                                continue;
                            }
                            let body = last.body.as_deref();
                            let (status, ..) =
                                send(last.method, last.path, body, &last.token, None);
                            if status == 0 {
                                break;
                            }
                        }
                        drop(telling);
                        continue;
                    }
                };
                // When Banana ends nobody listens any more, and the last calls still wait here.
                let _ = back.send(CoreMsg::Account(AccountMsg::Net(done)));
            }
        })
        .ok()?;
    Some(tx)
}

fn url_safe(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn sign_in(
    agent: &ureq::Agent,
    site: &Site,
    back: &mpsc::Sender<CoreMsg>,
    attempt: u32,
    cancel: &AtomicBool,
) -> Done {
    let failed = Done::SignInFailed { attempt };
    if cancel.load(Ordering::SeqCst) {
        return failed;
    }
    let (Some(secret), Some(state)) = (
        banana_win32::random_bytes::<32>(),
        banana_win32::random_bytes::<16>(),
    ) else {
        return failed;
    };
    let verifier = Zeroizing::new(url_safe(&secret[..]));
    let challenge = url_safe(&Sha256::digest(verifier.as_bytes()));
    let state = url_safe(&state[..]);
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        return failed;
    };
    let Ok(port) = listener.local_addr().map(|a| a.port()) else {
        return failed;
    };
    if listener.set_nonblocking(true).is_err() {
        return failed;
    }
    let url = format!(
        "{}/connect?client=banana-desktop&challenge={challenge}&state={state}&port={port}&device=Windows%20PC",
        site.base
    );
    let _ = back.send(CoreMsg::Account(AccountMsg::Net(Done::Connect {
        attempt,
        url: url.clone(),
    })));
    if !site.local && banana_win32::open_https_url(&url).is_err() {
        return failed;
    }
    let Some(code) = wait_for_browser(&listener, &state, cancel) else {
        return failed;
    };
    drop(listener);
    let body =
        serde_json::json!({"code": code.as_str(), "verifier": verifier.as_str()}).to_string();
    let (status, text, _) = call(
        agent,
        site,
        "POST",
        "/api/v1/device/token",
        Some(&body),
        None,
        None,
    );
    if status != 200 {
        return failed;
    }
    let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let get = |k: &str| value.get(k).and_then(serde_json::Value::as_str);
    match get("token")
        .filter(|t| (1..=512).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic()))
    {
        Some(token) => Done::SignedIn {
            attempt,
            token: Zeroizing::new(token.to_owned()),
            handle: get("handle").unwrap_or("").chars().take(40).collect(),
            name: get("name").unwrap_or("").chars().take(80).collect(),
        },
        None => failed,
    }
}

/// Waits for the one request to `/done` with the right `state`, and answers the browser. Anything else on the port is
/// told no and ignored. Ends after ten minutes or a cancel.
fn wait_for_browser(
    listener: &TcpListener,
    state: &str,
    cancel: &AtomicBool,
) -> Option<Zeroizing<String>> {
    let until = Instant::now() + SIGN_IN_FOR;
    while Instant::now() < until && !cancel.load(Ordering::SeqCst) {
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if let Some(code) = answer_browser(stream, state, cancel, until) {
            return Some(code);
        }
    }
    None
}

/// One connection to the port. It has [`CONNECTION_FOR`] in all for its request, so a slow one can't hold the sign-in
/// past a cancel or past its ten minutes.
pub(super) fn answer_browser(
    mut stream: TcpStream,
    state: &str,
    cancel: &AtomicBool,
    until: Instant,
) -> Option<Zeroizing<String>> {
    stream.set_nonblocking(false).ok()?;
    let ends = (Instant::now() + CONNECTION_FOR).min(until);
    let mut request = Vec::new();
    let mut chunk = [0; 1024];
    while request.len() < MAX_REQUEST && !request.windows(4).any(|w| w == b"\r\n\r\n") {
        let left = ends.checked_duration_since(Instant::now())?;
        if cancel.load(Ordering::SeqCst) || left.is_zero() {
            return None;
        }
        // Short reads, so a cancel is seen within a quarter second.
        stream
            .set_read_timeout(Some(left.min(Duration::from_millis(250))))
            .ok()?;
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(_) => return None,
        };
        if n == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..n]);
    }
    let code = std::str::from_utf8(&request)
        .ok()
        .and_then(|text| code_from(text, state));
    let page = if code.is_some() {
        "Banana is connected. You can close this tab."
    } else {
        "This page is only for Banana."
    };
    let reply = format!(
        "HTTP/1.1 {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
        if code.is_some() {
            "200 OK"
        } else {
            "400 Bad Request"
        },
        page.len()
    );
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = stream.write_all(reply.as_bytes());
    code
}

/// The code in `GET /done?code=..&state=.. HTTP/1.1`, when `state` is the one Banana made.
pub(super) fn code_from(request: &str, state: &str) -> Option<Zeroizing<String>> {
    let line = request.lines().next()?;
    let target = line.strip_prefix("GET ")?.strip_suffix(" HTTP/1.1")?;
    let query = target.strip_prefix("/done?")?;
    let mut code = None;
    let mut seen_state = None;
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("code", value)) if code.is_none() => code = Some(value),
            Some(("state", value)) if seen_state.is_none() => seen_state = Some(value),
            _ => return None,
        }
    }
    let code = code?;
    let plain = |v: &str| {
        (1..=512).contains(&v.len())
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
    };
    (seen_state? == state && plain(code)).then(|| Zeroizing::new(code.to_owned()))
}
