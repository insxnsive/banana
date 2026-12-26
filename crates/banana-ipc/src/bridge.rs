use crate::{
    IpcError, MAX_FRAME_BYTES, OpName, Outbound, PROTOCOL_VERSION, Sender, TrayActionWire, encode,
    frame,
};
use serde_json::{Value, json};

/// The origin the web view gives a page served under the `banana` scheme. WebView2 turns the scheme into an `https`
/// host; WKWebView keeps it. Everything that checks the page's address takes it from here.
#[cfg(not(target_os = "macos"))]
macro_rules! ui_origin {
    () => {
        "https://banana.localhost"
    };
}
#[cfg(target_os = "macos")]
macro_rules! ui_origin {
    () => {
        "banana://localhost"
    };
}

pub const UI_ORIGIN: &str = ui_origin!();
/// `bridge.js` is a function of the page's origin; the script ends with its call.
pub const BRIDGE_INIT_SCRIPT: &str =
    concat!(include_str!("bridge.js"), "(\"", ui_origin!(), "\");\n");

const TOKEN: u64 = 1_000;
const BURST: u64 = 240 * TOKEN;
// One token is 1,000 units, so 120 units per millisecond is 120 tokens per second.
const REFILL_PER_MS: u64 = 120;

#[derive(Debug)]
pub struct RateLimiter {
    balance: u64,
    last_ms: u64,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self {
            balance: BURST,
            last_ms: 0,
        }
    }

    fn take(&mut self, now_ms: u64) -> bool {
        let elapsed = now_ms.saturating_sub(self.last_ms);
        self.last_ms = self.last_ms.max(now_ms);
        self.balance = self
            .balance
            .saturating_add(elapsed.saturating_mul(REFILL_PER_MS))
            .min(BURST);
        if self.balance < TOKEN {
            return false;
        }
        self.balance -= TOKEN;
        true
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    Origin,
    TooLarge,
    Rate,
}

pub fn admit(
    source_uri: &str,
    body: &str,
    limiter: &mut RateLimiter,
    now_ms: u64,
) -> Result<Vec<u8>, Reject> {
    if source_uri != UI_ORIGIN
        && !source_uri
            .strip_prefix(UI_ORIGIN)
            .is_some_and(|rest| rest.starts_with('/'))
    {
        return Err(Reject::Origin);
    }
    if body.len() > MAX_FRAME_BYTES {
        return Err(Reject::TooLarge);
    }
    if !limiter.take(now_ms) {
        return Err(Reject::Rate);
    }
    frame(body.as_bytes()).map_err(|_| Reject::TooLarge)
}

pub fn to_ui_script(msg: &Outbound) -> Result<Option<String>, IpcError> {
    if matches!(msg, Outbound::Player(_)) {
        return Ok(None);
    }

    let bytes = encode(msg)?;
    let body = std::str::from_utf8(&bytes[4..]).expect("serialized JSON is UTF-8");
    let mut script = String::with_capacity(body.len() + "window.__bananaReceive();".len());
    script.push_str("window.__bananaReceive(");
    for ch in body.chars() {
        script.push_str(match ch {
            '<' => r"\u003c",
            '>' => r"\u003e",
            '&' => r"\u0026",
            '\u{2028}' => r"\u2028",
            '\u{2029}' => r"\u2029",
            _ => {
                script.push(ch);
                continue;
            }
        });
    }
    script.push_str(");");
    Ok(Some(script))
}

pub fn encode_shell_activate(id: u32) -> Result<Vec<u8>, IpcError> {
    encode_shell(id, OpName::Activate, json!({}))
}

pub fn encode_shell_tray_action(id: u32, action: TrayActionWire) -> Result<Vec<u8>, IpcError> {
    encode_shell(id, OpName::TrayAction, json!({ "action": action }))
}

pub fn encode_shell_window_closed(id: u32) -> Result<Vec<u8>, IpcError> {
    encode_shell(id, OpName::WindowClosed, json!({}))
}

pub fn encode_shell_quit(id: u32) -> Result<Vec<u8>, IpcError> {
    encode_shell(id, OpName::Quit, json!({}))
}

fn encode_shell(id: u32, op: OpName, payload: Value) -> Result<Vec<u8>, IpcError> {
    let envelope = json!({
        "v": PROTOCOL_VERSION,
        "id": id,
        "sender": Sender::Shell,
        "op": op,
        "payload": payload
    });
    let body = serde_json::to_vec(&envelope).map_err(|_| IpcError::Schema)?;
    frame(&body)
}
