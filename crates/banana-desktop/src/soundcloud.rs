//! Low privilege transport for the isolated SoundCloud player document.

use banana_api::soundcloud::Permalink;
use serde::{Deserialize, Serialize};

#[cfg(any(windows, test))]
mod state;

#[cfg(windows)]
mod transport;
#[cfg(windows)]
pub use transport::{Player, WidgetTransport};

pub const PLAYER_CSP: &str = "default-src 'none'; script-src https://w.soundcloud.com/player/api.js; frame-src https://w.soundcloud.com/player/; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
#[cfg(any(windows, test))]
const PLAYER_SCRIPT: &str = include_str!("../assets/soundcloud/player.js");
#[cfg(windows)]
const OUTPUT_KIT: &str = include_str!("../../../apps/apple-player/web/output.js");
#[cfg(windows)]
const OUTPUT_SCRIPT: &str = include_str!("../assets/soundcloud/output.js");
#[cfg(any(windows, test))]
const PLAYER_ORIGIN: &str = "banana-soundcloud://localhost";
const PLAYER_URL: &str = "https://banana-soundcloud.localhost/";
pub const MAX_TIME_MS: u32 = 7 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WidgetCommand {
    Load {
        load_id: u32,
        permalink: Permalink,
        /// In thousandths, like `Volume`.
        volume: u16,
    },
    /// Loads the player of the song that comes next, so that song's `Load` finds it ready. It plays nothing and reports
    /// nothing until then. Without a link, the one that was loaded ahead is dropped.
    Prepare {
        permalink: Option<Permalink>,
    },
    Play,
    Pause,
    Seek {
        position_ms: u32,
    },
    /// In thousandths of the full volume. Finer than the listener's percent, for a smooth fade.
    Volume {
        permille: u16,
    },
    /// The song that plays goes on behind the next one, and reports nothing any more. Its page ends it by itself when
    /// nobody else does.
    Tail,
    TailVolume {
        permille: u16,
    },
    TailEnd,
    /// Asks the player for an [`WidgetEvent::Alive`].
    Check,
    Clear,
    /// The output device the song frame should play on. Answered with [`WidgetEvent::Output`].
    Output {
        seq: u32,
        device: Option<banana_playback::WebDevice>,
    },
    /// Reads the songs of a playlist in a hidden widget of its own, so a song that is playing is not disturbed. Answered
    /// by exactly one `Members` or `ListFailed` event with the same `list_id`.
    List {
        list_id: u32,
        permalink: Permalink,
    },
}

impl WidgetCommand {
    #[cfg(any(windows, test))]
    fn script(&self) -> Result<String, serde_json::Error> {
        // Only a fixed local function call is executable. All parameters are
        // serialized from typed values, and Permalink only admits ASCII slugs.
        let data = serde_json::to_string(self)?;
        Ok(format!(
            "if (location.href === '{PLAYER_URL}') window.__bananaSoundCloudCommand?.({data});"
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WidgetError {
    WidgetUnavailable,
    WidgetTimeout,
    WidgetError,
    IncompletePlayback,
    /// SoundCloud plays only the first 30 seconds of the song here.
    Preview,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WidgetEvent {
    BridgeReady {},
    Ready {
        load_id: u32,
    },
    Play {
        load_id: u32,
    },
    Pause {
        load_id: u32,
    },
    Finish {
        load_id: u32,
    },
    Progress {
        load_id: u32,
        position_ms: u32,
    },
    Duration {
        load_id: u32,
        duration_ms: u32,
    },
    Error {
        load_id: u32,
        reason: WidgetError,
    },
    /// The player answered [`WidgetCommand::Check`]: it works and is not paused, also when the song waits for the network.
    Alive {
        load_id: u32,
    },
    /// Whether the song frame plays on the output of command number `seq`.
    Output {
        seq: u32,
        ok: bool,
    },
    /// The sound playing now inside a playlist, for its credit. Text is
    /// literal and sanitized again into `PlainText` before it leaves the shell.
    Sound {
        load_id: u32,
        title: String,
        uploader: String,
        /// A link that is not a canonical public permalink (a private sound,
        /// for example) becomes `None`: the credit then links to the playlist.
        #[serde(deserialize_with = "public_permalink")]
        permalink: Option<Permalink>,
    },
    /// The songs a playlist lists, in order, at most [`MAX_LISTED_SONGS`] of them. `total` is how many it has.
    Members {
        list_id: u32,
        total: u32,
        members: Vec<WidgetMember>,
    },
    /// The playlist could not be read.
    ListFailed {
        list_id: u32,
    },
}

/// One song as the widget lists it. Text is literal, and a link that is not a canonical public permalink becomes `None`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WidgetMember {
    #[serde(deserialize_with = "public_permalink")]
    pub permalink: Option<Permalink>,
    pub title: String,
    pub uploader: String,
    pub artwork: Option<String>,
    pub access: WidgetAccess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WidgetAccess {
    Playable,
    Preview,
    Blocked,
}

/// What a widget view tells the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WidgetSignal {
    Event(WidgetEvent),
    /// A process the player needs ended, so it says nothing more. Carries the name for the log.
    Lost(String),
}

fn public_permalink<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Permalink>, D::Error> {
    let link = Option::<String>::deserialize(deserializer)?;
    Ok(link.and_then(|link| Permalink::parse(&link).ok()))
}

/// Control events are small. Only a sound credit carries text.
const MAX_EVENT_BYTES: usize = 256;
const MAX_SOUND_EVENT_BYTES: usize = 2048;
/// A playlist's songs come in one event: up to [`MAX_LISTED_SONGS`] songs. The page cuts what it sends to fit under
/// 500,000 bytes (`maxListingBytes` in `player.js`), so this limit is above everything the page may send. It is not
/// sized for 200 songs of the longest text, which the page trims instead.
const MAX_MEMBERS_EVENT_BYTES: usize = 512 * 1024;
const MAX_CREDIT_BYTES: usize = 512;
const MAX_ARTWORK_BYTES: usize = 512;
pub use banana_host::MAX_LISTED_SONGS;

impl WidgetEvent {
    pub fn load_id(&self) -> Option<u32> {
        match *self {
            Self::BridgeReady {}
            | Self::Members { .. }
            | Self::ListFailed { .. }
            | Self::Output { .. } => None,
            Self::Ready { load_id }
            | Self::Play { load_id }
            | Self::Pause { load_id }
            | Self::Finish { load_id }
            | Self::Progress { load_id, .. }
            | Self::Duration { load_id, .. }
            | Self::Error { load_id, .. }
            | Self::Alive { load_id }
            | Self::Sound { load_id, .. } => Some(load_id),
        }
    }

    /// The playlist reading an event answers, for the events that answer one.
    pub fn list_id(&self) -> Option<u32> {
        match *self {
            Self::Members { list_id, .. } | Self::ListFailed { list_id } => Some(list_id),
            _ => None,
        }
    }

    pub fn decode(source: &str, body: &str) -> Option<Self> {
        if source != PLAYER_URL || body.len() > MAX_MEMBERS_EVENT_BYTES {
            return None;
        }
        let event = serde_json::from_str::<Self>(body).ok()?;
        let credit = |text: &str| {
            text.len() <= MAX_CREDIT_BYTES
                && !banana_core::track::PlainText::sanitize(text)
                    .as_str()
                    .is_empty()
        };
        match &event {
            Self::Members {
                list_id,
                total,
                members,
            } => {
                // A song may have no text yet (the host then asks SoundCloud for it), but text is bounded.
                let bounded = members.iter().all(|member| {
                    member.title.len() <= MAX_CREDIT_BYTES
                        && member.uploader.len() <= MAX_CREDIT_BYTES
                        && member
                            .artwork
                            .as_ref()
                            .is_none_or(|art| art.len() <= MAX_ARTWORK_BYTES)
                });
                if *list_id == 0
                    || members.len() > MAX_LISTED_SONGS
                    || (*total as usize) < members.len()
                    || !bounded
                {
                    return None;
                }
                return Some(event);
            }
            _ if body.len() > MAX_SOUND_EVENT_BYTES => return None,
            Self::Sound {
                title, uploader, ..
            } if !credit(title) || !credit(uploader) => return None,
            Self::Sound { .. } => {}
            Self::ListFailed { list_id } if *list_id == 0 => return None,
            _ if body.len() > MAX_EVENT_BYTES => return None,
            Self::Duration { duration_ms, .. } if *duration_ms > MAX_TIME_MS => return None,
            Self::Progress { position_ms, .. } if *position_ms > MAX_TIME_MS => return None,
            _ => {}
        }
        (event.load_id() != Some(0)).then_some(event)
    }
}

#[cfg(any(windows, test))]
fn asset(method: &str, url: &str) -> Option<(&'static str, &'static [u8])> {
    if method != "GET" {
        return None;
    }
    match url.strip_prefix(PLAYER_ORIGIN)? {
        "/" => Some((
            "text/html; charset=utf-8",
            include_bytes!("../assets/soundcloud/player.html"),
        )),
        "/player.css" => Some((
            "text/css; charset=utf-8",
            include_bytes!("../assets/soundcloud/player.css"),
        )),
        _ => None,
    }
}

// The hidden player can draw in software. Letting WebView2 lower its
// priority can delay the first reply from the widget on a busy PC.
#[cfg(any(windows, test))]
fn player_browser_arguments(device: bool) -> String {
    format!(
        "--disable-gpu --disable-renderer-backgrounding \
         --autoplay-policy=no-user-gesture-required --disable-features={}{}",
        banana_os::CHROMIUM_DISABLE_MEDIA_FEATURES,
        if device {
            " --enable-features=SpeakerSelection"
        } else {
            ""
        }
    )
}

#[cfg(windows)]
pub mod windows {
    use super::state::BridgeState;
    use banana_win32::webview_failure::{WebViewFailure, on_process_failed};
    use std::{
        borrow::Cow,
        cell::{Cell, RefCell},
        path::Path,
        rc::Rc,
        time::{Duration, Instant},
    };
    use tao::{
        event_loop::EventLoopWindowTarget,
        window::{Window, WindowBuilder},
    };
    use wry::{
        NewWindowResponse, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
        WebViewExtWindows as _,
    };

    use super::{
        OUTPUT_KIT, OUTPUT_SCRIPT, PLAYER_CSP, PLAYER_SCRIPT, PLAYER_URL, WidgetCommand,
        WidgetEvent, WidgetSignal, asset,
    };

    const DEVICE_PROFILE: &str = "soundcloud-output";

    /// Removes a profile folder, unless a browser process still runs in it: that one holds its `lockfile`.
    fn remove_profile(profile: &Path) -> bool {
        match std::fs::remove_file(profile.join("EBWebView").join("lockfile")) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => false,
            _ => {
                let _ = std::fs::remove_dir_all(profile);
                !profile.exists()
            }
        }
    }

    /// Removes what the profiles for a chosen output device left behind. One that is still in use stays until the
    /// next time.
    pub fn clear_device_profiles(app_data: &Path) {
        let Ok(entries) = std::fs::read_dir(app_data.join("WebView2")) else {
            return;
        };
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(DEVICE_PROFILE)
            {
                remove_profile(&entry.path());
            }
        }
    }

    /// A profile folder with nothing left in it. The player before this one may still hold its own, so that one is
    /// passed over and never used again while it has files.
    fn fresh_device_profile(app_data: &Path) -> Option<std::path::PathBuf> {
        (0..32u8)
            .map(|number| {
                app_data
                    .join("WebView2")
                    .join(format!("{DEVICE_PROFILE}-{number}"))
            })
            .find(|profile| !profile.exists())
    }

    pub struct WidgetView {
        webview: WebView,
        _context: WebContext,
        _window: Window,
        state: Rc<RefCell<BridgeState>>,
    }

    impl std::fmt::Debug for WidgetView {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WidgetView").finish_non_exhaustive()
        }
    }

    impl WidgetView {
        pub fn new<T>(
            target: &EventLoopWindowTarget<T>,
            app_data: &Path,
            device: bool,
            deliver: impl Fn(WidgetSignal) + 'static,
        ) -> Result<Self, WidgetViewError> {
            let deliver = Rc::new(deliver);
            let lost = Rc::clone(&deliver);
            // A chosen output device needs a profile that is not InPrivate, or WebView2 does not let the page use it.
            // It always starts in an empty folder of its own, so nothing of SoundCloud's is carried over.
            // Also back on the Windows default, where the folders of an earlier choice have no more use.
            clear_device_profiles(app_data);
            let profile = if device {
                fresh_device_profile(app_data).ok_or(WidgetViewError::Profile)?
            } else {
                app_data.join("WebView2").join("soundcloud")
            };
            std::fs::create_dir_all(&profile).map_err(|_| WidgetViewError::Profile)?;
            let window = WindowBuilder::new()
                .with_title("Banana SoundCloud player")
                .with_visible(false)
                .build(target)
                .map_err(|_| WidgetViewError::Window)?;
            let mut context = WebContext::new(Some(profile));
            let state = Rc::new(RefCell::new(BridgeState::default()));
            let receive_state = Rc::clone(&state);
            let rate = Cell::new((Instant::now(), 0u8));
            let webview = WebViewBuilder::new_with_web_context(&mut context)
                .with_incognito(!device)
                .with_autoplay(true)
                .with_devtools(false)
                .with_browser_accelerator_keys(false)
                .with_default_context_menus(false)
                .with_download_started_handler(|_, _| false)
                .with_additional_browser_args(super::player_browser_arguments(device))
                .with_https_scheme(true)
                .with_custom_protocol("banana-soundcloud".into(), |_, request| {
                    let route = asset(request.method().as_str(), &request.uri().to_string());
                    let (status, mime, bytes) = route
                        .map_or((404, "text/plain", &[][..]), |(mime, bytes)| {
                            (200, mime, bytes)
                        });
                    wry::http::Response::builder()
                        .status(status)
                        .header("Content-Type", mime)
                        .header("Content-Security-Policy", PLAYER_CSP)
                        .header("Cache-Control", "no-store")
                        .header("X-Content-Type-Options", "nosniff")
                        .header(
                            "Permissions-Policy",
                            "camera=(), microphone=(), geolocation=(), display-capture=()",
                        )
                        .body(Cow::Borrowed(bytes))
                        .expect("static widget response")
                })
                // Only top-level navigation is accepted here. The frame policy
                // in PLAYER_CSP controls the third-party embed.
                .with_navigation_handler(|url| url == PLAYER_URL)
                .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
                .with_ipc_handler(move |request| {
                    if let Some(event) =
                        WidgetEvent::decode(&request.uri().to_string(), request.body())
                    {
                        let (start, count) = rate.get();
                        let now = Instant::now();
                        let (start, count) = if now.duration_since(start) >= Duration::from_secs(1)
                        {
                            (now, 0)
                        } else {
                            (start, count)
                        };
                        if count >= 40 {
                            return;
                        }
                        rate.set((start, count + 1));
                        if receive_state.borrow_mut().admits_event(&event) {
                            deliver(WidgetSignal::Event(event));
                        }
                    }
                })
                // WebView2 also injects initialization scripts into subframes.
                // The adapter's exact location guard limits it to the local page.
                .with_initialization_script(PLAYER_SCRIPT)
                // Both reach into the SoundCloud frame and do nothing anywhere else.
                .with_initialization_script(OUTPUT_KIT)
                .with_initialization_script(OUTPUT_SCRIPT)
                .with_url(format!("{}/", super::PLAYER_ORIGIN))
                .build(&window)
                .map_err(|_| WidgetViewError::WebView)?;
            if device {
                // Without the grant the frame finds no devices, says so, and plays on the default.
                let _ = banana_win32::webview_audio::allow_speaker_selection(
                    &webview.webview(),
                    PLAYER_URL.trim_end_matches('/'),
                );
            }
            // Without the hook the transport still notices a player that went quiet, only later.
            let _ = on_process_failed(&webview.webview(), move |failure, _| {
                // The embed runs in a frame, often with a process of its own. WebView2 names only frames that are
                // directly in this page, and PLAYER_CSP allows no other than the embed: the song's, the next song's loaded
                // ahead, or a playlist's being read. It does not say which, so each counts as the song's.
                if failure.page_lost() || failure == WebViewFailure::FrameExited {
                    lost(WidgetSignal::Lost(failure.name()));
                }
            });

            Ok(Self {
                webview,
                _context: context,
                _window: window,
                state,
            })
        }

        /// Send after BridgeReady arrives on the shell event loop.
        pub fn send(&self, command: &WidgetCommand) -> Result<(), WidgetViewError> {
            if !self.webview.url().is_ok_and(|url| url == PLAYER_URL) {
                return Err(WidgetViewError::Delivery);
            }
            if !self.state.borrow().admits_command(command) {
                return Err(WidgetViewError::Delivery);
            }
            let script = command.script().map_err(|_| WidgetViewError::Delivery)?;
            self.webview
                .evaluate_script(&script)
                .map_err(|_| WidgetViewError::Delivery)?;
            self.state.borrow_mut().sent(command);
            Ok(())
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum WidgetViewError {
        Profile,
        Window,
        WebView,
        Delivery,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_player_switches_stay_with_the_player_for_either_output() {
        let default = player_browser_arguments(false);
        let chosen = player_browser_arguments(true);
        assert_eq!(
            chosen,
            format!("{default} --enable-features=SpeakerSelection")
        );
        assert!(!default.contains("SpeakerSelection"));
        assert!(!default.contains("--disable-component-update"));
        for flag in ["--disable-gpu", "--disable-renderer-backgrounding"] {
            assert!(default.split_ascii_whitespace().any(|arg| arg == flag));
            assert!(!crate::config::browser_arguments().contains(flag));
            #[cfg(windows)]
            assert!(!crate::soundcloud_signin::browser_arguments().contains(flag));
        }
    }

    #[test]
    fn only_exact_get_assets_are_served() {
        assert!(asset("GET", &format!("{PLAYER_ORIGIN}/")).is_some());
        assert!(asset("GET", &format!("{PLAYER_ORIGIN}/player.css")).is_some());
        for path in [
            "/?query",
            "/player.js",
            "/../player.css",
            "/player.css?x",
            ".evil.test/",
        ] {
            assert!(asset("GET", &format!("{PLAYER_ORIGIN}{path}")).is_none());
        }
        assert!(asset("POST", &format!("{PLAYER_ORIGIN}/")).is_none());
        assert_eq!(
            PLAYER_CSP,
            "default-src 'none'; script-src https://w.soundcloud.com/player/api.js; frame-src https://w.soundcloud.com/player/; style-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
        );
        assert!(PLAYER_SCRIPT.contains(PLAYER_URL));
    }

    #[test]
    fn player_event_requires_exact_source_and_bounded_strict_json() {
        let ready = r#"{"type":"ready","loadId":1}"#;
        assert_eq!(
            WidgetEvent::decode(PLAYER_URL, ready),
            Some(WidgetEvent::Ready { load_id: 1 })
        );
        assert_eq!(
            WidgetEvent::decode("https://w.soundcloud.com/player/", ready),
            None
        );
        for body in [
            r#"{"type":"bridgeReady","loadId":1}"#,
            r#"{"type":"ready","loadId":0}"#,
            r#"{"type":"progress","loadId":1,"positionMs":-1}"#,
            r#"{"type":"progress","loadId":1,"positionMs":604800001}"#,
            r#"{"type":"duration","loadId":1,"durationMs":"1000"}"#,
            r#"{"type":"duration","loadId":1,"durationMs":42,"data":"stray"}"#,
            r#"{"type":"progress","loadId":1,"positionMs":1,"positionMs":2}"#,
            r#"{"type":"openFile","loadId":1}"#,
            r#"{"type":"error","loadId":1,"reason":"<script>"}"#,
        ] {
            assert_eq!(WidgetEvent::decode(PLAYER_URL, body), None, "{body}");
        }
        assert_eq!(
            WidgetEvent::decode(PLAYER_URL, &format!("{ready}{}", " ".repeat(257))),
            None
        );
    }

    #[test]
    fn sound_credit_is_bounded_literal_text_with_a_canonical_link() {
        let sound = r#"{"type":"sound","loadId":3,"title":"<b>Song</b>","uploader":"Guest","permalink":"https://soundcloud.com/guest/song"}"#;
        assert_eq!(
            WidgetEvent::decode(PLAYER_URL, sound),
            Some(WidgetEvent::Sound {
                load_id: 3,
                title: "<b>Song</b>".into(),
                uploader: "Guest".into(),
                permalink: Some(Permalink::parse("https://soundcloud.com/guest/song").unwrap()),
            })
        );
        for link in [
            "null",
            "\"https://example.test/a/b\"",
            "\"https://soundcloud.com/a/b?secret_token=s\"",
            "\"https://soundcloud.com/discover/sets\"",
            "42",
        ] {
            let body = format!(
                r#"{{"type":"sound","loadId":3,"title":"Song","uploader":"Guest","permalink":{link}}}"#
            );
            let decoded = WidgetEvent::decode(PLAYER_URL, &body);
            if link == "42" {
                assert_eq!(decoded, None);
            } else {
                assert!(
                    matches!(
                        decoded,
                        Some(WidgetEvent::Sound {
                            permalink: None,
                            ..
                        })
                    ),
                    "{link}"
                );
            }
        }
        let long = "x".repeat(513);
        for body in [
            r#"{"type":"sound","loadId":3,"title":"Song","uploader":" ","permalink":null}"#.to_owned(),
            r#"{"type":"sound","loadId":3,"title":"","uploader":"Guest","permalink":null}"#.to_owned(),
            r#"{"type":"sound","loadId":3,"title":"Song","uploader":"Guest"}"#.to_owned(),
            r#"{"type":"sound","loadId":3,"title":"Song","uploader":"Guest","permalink":null,"html":"x"}"#.to_owned(),
            r#"{"type":"sound","loadId":0,"title":"Song","uploader":"Guest","permalink":null}"#.to_owned(),
            format!(r#"{{"type":"sound","loadId":3,"title":"{long}","uploader":"Guest","permalink":null}}"#),
            format!(r#"{{"type":"ready","loadId":1,"pad":"{}"}}"#, " ".repeat(300)),
        ] {
            assert_eq!(WidgetEvent::decode(PLAYER_URL, &body), None, "{body}");
        }
    }

    #[test]
    fn a_playlist_listing_is_bounded_literal_data_for_one_reading() {
        let song = |link: &str, access: &str| {
            format!(
                r#"{{"permalink":{link},"title":"<b>One</b>","uploader":"A","artwork":null,"access":"{access}"}}"#
            )
        };
        let body = |list_id: u32, total: u32, songs: &str| {
            format!(
                r#"{{"type":"members","listId":{list_id},"total":{total},"members":[{songs}]}}"#
            )
        };
        let one = song("\"https://soundcloud.com/a/one\"", "playable");
        let Some(WidgetEvent::Members {
            list_id,
            total,
            members,
        }) = WidgetEvent::decode(
            PLAYER_URL,
            &body(2, 5, &format!("{one},{}", song("null", "preview"))),
        )
        else {
            panic!("a listing decodes");
        };
        assert_eq!((list_id, total, members.len()), (2, 5, 2));
        assert_eq!(members[0].title, "<b>One</b>");
        assert_eq!(members[0].access, WidgetAccess::Playable);
        assert_eq!(members[1].permalink, None);
        assert_eq!(members[1].access, WidgetAccess::Preview);
        // A page that is not a canonical public one is kept as no page at all.
        let odd = song(
            "\"https://soundcloud.com/a/one?secret_token=s\"",
            "playable",
        );
        assert!(matches!(
            WidgetEvent::decode(PLAYER_URL, &body(2, 1, &odd)),
            Some(WidgetEvent::Members { members, .. }) if members[0].permalink.is_none()
        ));
        let long = "x".repeat(MAX_CREDIT_BYTES + 1);
        let many = vec![one.as_str(); MAX_LISTED_SONGS + 1].join(",");
        let overlong = one.replace("<b>One</b>", &long);
        for bad in [
            body(0, 1, &one),
            body(2, 0, &one),
            body(2, 1, &song("null", "free")),
            body(2, 1, &one.replace("}", r#","html":"x"}"#)),
            body(2, 1, &overlong),
            body(2, 1000, &many),
            body(2, 1, &one).replace(r#""listId":2"#, r#""listId":"2""#),
        ] {
            assert_eq!(WidgetEvent::decode(PLAYER_URL, &bad), None, "{bad}");
        }
        assert_eq!(
            WidgetEvent::decode("https://w.soundcloud.com/player/", &body(2, 1, &one)),
            None
        );
        // The longest listing the page may send is received: 200 songs, each with 120 four-byte characters in its
        // title and uploader. (The page trims anything past 500,000 bytes before it sends.)
        let wide = "\u{1F3B5}".repeat(120);
        let longest = format!(
            r#"{{"permalink":"https://soundcloud.com/a/one","title":"{wide}","uploader":"{wide}","artwork":"https://i1.sndcdn.com/{}.jpg","access":"playable"}}"#,
            "x".repeat(480)
        );
        let all = vec![longest.as_str(); MAX_LISTED_SONGS].join(",");
        let full = body(2, 200, &all);
        assert!(
            full.len() > 190_000,
            "longer than the old limit: {}",
            full.len()
        );
        assert!(full.len() < 500_000);
        assert!(matches!(
            WidgetEvent::decode(PLAYER_URL, &full),
            Some(WidgetEvent::Members { members, .. }) if members.len() == MAX_LISTED_SONGS
        ));
        let huge = body(
            2,
            1,
            &format!("{one}{}", " ".repeat(MAX_MEMBERS_EVENT_BYTES)),
        );
        assert_eq!(WidgetEvent::decode(PLAYER_URL, &huge), None);
        // A listing names no load, only its own reading.
        let listing = WidgetEvent::decode(PLAYER_URL, &body(2, 1, &one)).unwrap();
        assert_eq!((listing.load_id(), listing.list_id()), (None, Some(2)));
        let failed = r#"{"type":"listFailed","listId":4}"#;
        assert_eq!(
            WidgetEvent::decode(PLAYER_URL, failed),
            Some(WidgetEvent::ListFailed { list_id: 4 })
        );
        for body in [
            r#"{"type":"listFailed","listId":0}"#,
            r#"{"type":"listFailed","listId":4,"reason":"x"}"#,
        ] {
            assert_eq!(WidgetEvent::decode(PLAYER_URL, body), None, "{body}");
        }
        // The command carries only a typed id and a canonical link.
        let command = WidgetCommand::List {
            list_id: 9,
            permalink: Permalink::parse("https://soundcloud.com/artist/sets/list").unwrap(),
        };
        assert_eq!(
            serde_json::to_value(&command).unwrap(),
            serde_json::json!({
                "type": "list",
                "listId": 9,
                "permalink": "https://soundcloud.com/artist/sets/list",
            })
        );
    }

    #[test]
    fn typed_command_encodes_as_camel_case_json() {
        let command = WidgetCommand::Load {
            load_id: 7,
            permalink: Permalink::parse("https://soundcloud.com/artist/sets/list").unwrap(),
            volume: 0,
        };
        assert_eq!(
            serde_json::to_value(&command).unwrap(),
            serde_json::json!({
                "type": "load",
                "loadId": 7,
                "permalink": "https://soundcloud.com/artist/sets/list",
                "volume": 0,
            })
        );
        assert!(
            command
                .script()
                .unwrap()
                .contains("window.__bananaSoundCloudCommand?.(")
        );
    }
}
