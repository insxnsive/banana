use std::{
    borrow::Cow,
    path::{Path, PathBuf},
};

pub const CUSTOM_SCHEME: &str = "banana";
pub const INITIAL_URL: &str = "banana://localhost/";
/// The page's origin as the web view reports it, which differs per system. `banana-ipc` holds the only copy.
pub use banana_ipc::UI_ORIGIN;
pub const ORIGIN_ALLOWLIST: &[&str] = &[UI_ORIGIN];
pub const WINDOW_CLASS: &str = "Banana.Main";
pub const WINDOW_TITLE: &str = "Banana";
/// The Banana website, for the account and for Listen together over the internet. A build may name another with
/// `BANANA_ACCOUNT_SITE` (https only). This is the only place the address is written.
#[cfg(any(feature = "accounts", feature = "listen-together"))]
pub const SITE: &str = "https://bananatunes.com";
/// What the Windows Volume mixer shows for the programs that play Apple Music and the SoundCloud widget.
#[cfg(windows)]
pub const MIXER_NAMES: [banana_win32::audio_sessions::HelperName; 3] = [
    banana_win32::audio_sessions::HelperName {
        program: "BananaMusicPlayer.exe",
        name: "Banana Music Player",
    },
    // The same player in a debug build with `apple-dev`.
    banana_win32::audio_sessions::HelperName {
        program: "electron.exe",
        name: "Banana Music Player",
    },
    banana_win32::audio_sessions::HelperName {
        program: "msedgewebview2.exe",
        name: "Banana SoundCloud",
    },
];

/// The one policy for the page. It is sent as a header on every UI response and
/// is not repeated in a `<meta>` tag. Scripts and styles come only from the
/// app's own files: no inline script or style, no eval, no `data:` or `blob:`. The
/// only media is an artist page's motion header, served from memory at `/media/`.
pub const CSP_HEADER: &str = concat!(
    "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; ",
    "connect-src 'none'; media-src 'self'; object-src 'none'; frame-src 'none'; worker-src 'none'; ",
    "base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
);

/// One served file: the full URL exactly as the webview hands it to the
/// protocol handler, its `Content-Type`, and its bytes.
pub type UiAsset = (&'static str, &'static str, &'static [u8]);

// `UI_ASSETS`: every file under `ui/` that the window serves, built by build.rs
// with `include_bytes!`. `banana://localhost/` is `ui/index.html`; no other URL
// maps to it. The font license texts in `ui/fonts` are the only files left out.
include!(concat!(env!("OUT_DIR"), "/ui_assets.rs"));

pub type UiHeaders = &'static [(&'static str, &'static str)];

pub const MIME_HTML: &str = "text/html; charset=utf-8";
pub const MIME_JS: &str = "text/javascript; charset=utf-8";
pub const MIME_CSS: &str = "text/css; charset=utf-8";
pub const MIME_WOFF2: &str = "font/woff2";
pub const MIME_SVG: &str = "image/svg+xml";
pub const MIME_PNG: &str = "image/png";

/// The headers every UI response carries, then its own `Content-Type`.
macro_rules! ui_headers {
    ($mime:expr) => {
        &[
            ("Content-Type", $mime),
            ("Content-Security-Policy", CSP_HEADER),
            ("X-Content-Type-Options", "nosniff"),
            ("Cache-Control", "no-store"),
            ("Referrer-Policy", "no-referrer"),
        ]
    };
}

const HTML_HEADERS: UiHeaders = ui_headers!(MIME_HTML);
pub const JS_HEADERS: UiHeaders = ui_headers!(MIME_JS);
const CSS_HEADERS: UiHeaders = ui_headers!(MIME_CSS);
const WOFF2_HEADERS: UiHeaders = ui_headers!(MIME_WOFF2);
const SVG_HEADERS: UiHeaders = ui_headers!(MIME_SVG);
const PNG_HEADERS: UiHeaders = ui_headers!(MIME_PNG);
const NOT_FOUND_HEADERS: UiHeaders = &[
    ("Content-Security-Policy", CSP_HEADER),
    ("X-Content-Type-Options", "nosniff"),
    ("Cache-Control", "no-store"),
    ("Referrer-Policy", "no-referrer"),
];

/// The headers for a table entry's `Content-Type`. The type is never guessed
/// from the bytes or the URL. A type with no entry here is not served.
fn headers_for(mime: &str) -> Option<UiHeaders> {
    match mime {
        MIME_HTML => Some(HTML_HEADERS),
        MIME_JS => Some(JS_HEADERS),
        MIME_CSS => Some(CSS_HEADERS),
        MIME_WOFF2 => Some(WOFF2_HEADERS),
        MIME_SVG => Some(SVG_HEADERS),
        MIME_PNG => Some(PNG_HEADERS),
        _ => None,
    }
}

/// Serves the UI by exact URL match against [`UI_ASSETS`]: `GET` only, no path
/// parsing, no query strings or fragments, no percent-decoding, no directory
/// index and no fallback to the file system. Everything else is the same 404.
pub fn serve_ui_asset(method: &str, uri: &str) -> (u16, UiHeaders, &'static [u8]) {
    if method != "GET" {
        return (404, NOT_FOUND_HEADERS, b"");
    }
    UI_ASSETS
        .iter()
        .find(|(url, _, _)| *url == uri)
        .and_then(|(_, mime, body)| headers_for(mime).map(|headers| (200, headers, *body)))
        .unwrap_or((404, NOT_FOUND_HEADERS, b""))
}

pub fn is_navigation_allowed(uri: &str) -> bool {
    uri.strip_suffix('/') == Some(UI_ORIGIN)
}

pub fn is_new_window_allowed(_uri: &str) -> bool {
    false
}

/// The SoundCloud home page, the target of the bare logo link.
pub const SOUNDCLOUD_HOME: &str = "https://soundcloud.com/";

/// Spotify's page for one step of the Soloist guide: its downloads, or the listener's own key in the developer
/// dashboard. The page that asks names the step; these addresses are all it can open.
pub fn soloist_page(page: banana_ipc::SoloistPage) -> &'static str {
    match page {
        banana_ipc::SoloistPage::Download => {
            "https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates"
        }
        banana_ipc::SoloistPage::Key => "https://developer.spotify.com/dashboard",
    }
}

/// Banana's terms and privacy policy, linked in Settings.
const LASTFM_HOME: &str = "https://www.last.fm/";
const BANANA_DOCUMENTS: [&str; 2] = [
    "https://github.com/banana-music/banana/blob/main/TERMS.md",
    "https://github.com/banana-music/banana/blob/main/PRIVACY.md",
];

/// A link the page may open in the user's browser (never in a Banana window):
/// the SoundCloud home page, a public track or playlist page in the exact
/// canonical form the host uses, the page of one Apple Music song, or of one
/// Spotify song, artist or album, in the exact form the page builds, and
/// Banana's own terms and privacy policy. Everything else returns `None`.
pub fn external_link(uri: &str) -> Option<&str> {
    // Last.fm's terms ask for a link back beside its credit.
    if uri == LASTFM_HOME
        || uri == SOUNDCLOUD_HOME
        || BANANA_DOCUMENTS.contains(&uri)
        || is_service_page(uri)
    {
        return Some(uri);
    }
    if banana_addon::canonical_soundcloud_user(uri).as_deref() == Some(uri) {
        return Some(uri);
    }
    let link = banana_api::soundcloud::Permalink::parse(uri).ok()?;
    (link.as_str() == uri).then_some(uri)
}

/// `https://music.apple.com/<storefront>/song/<catalog id>` or
/// `https://open.spotify.com/<track, artist or album>/<22-character id>`: the
/// plain ASCII forms those pages use, with no query, fragment or extra segment.
fn is_service_page(uri: &str) -> bool {
    if let Some(rest) = uri.strip_prefix("https://music.apple.com/") {
        let mut parts = rest.split('/');
        return matches!(
            (parts.next(), parts.next(), parts.next(), parts.next()),
            (Some(storefront), Some("song"), Some(id), None)
                if storefront.len() == 2
                    && storefront.bytes().all(|b| b.is_ascii_lowercase())
                    && banana_ipc::is_apple_path_id(id)
        );
    }
    uri.strip_prefix("https://open.spotify.com/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(kind, id)| {
            matches!(kind, "track" | "artist" | "album")
                && id.len() == 22
                && id.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

pub fn browser_arguments() -> String {
    format!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,{}",
        banana_os::CHROMIUM_DISABLE_MEDIA_FEATURES
    )
}

pub fn check_webview2_env<'a, I>(vars: I, allow_cdp_test: bool) -> Result<(), String>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    for (name, _) in vars {
        let is_webview2 = name
            .get(..9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("WEBVIEW2_"));
        if !is_webview2 {
            continue;
        }
        if allow_cdp_test && name.eq_ignore_ascii_case("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
            continue;
        }
        return Err(format!(
            "refusing to start with environment variable {name} set"
        ));
    }
    Ok(())
}

/// The folder that holds Banana's own one: `%LOCALAPPDATA%` on Windows, `~/Library/Application Support` on macOS.
/// `None` when the system gives no full path, because a relative one would follow wherever Banana was started.
pub fn base_data_directory() -> Option<PathBuf> {
    base_data_from(if cfg!(target_os = "macos") {
        std::env::home_dir()
    } else {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    })
}

/// [`base_data_directory`] from what the system said: the home folder on macOS, the folder itself elsewhere.
pub(crate) fn base_data_from(system: Option<PathBuf>) -> Option<PathBuf> {
    let folder = system.filter(|path| path.is_absolute())?;
    Some(if cfg!(target_os = "macos") {
        folder.join("Library").join("Application Support")
    } else {
        folder
    })
}

/// Where Banana keeps its own files (`prefs.json`, `library.json`): `Banana` in `base`, the folder of
/// [`base_data_directory`]. Test builds (`allow_override`, the `cdp-test` feature) may point `BANANA_DATA_DIR` at
/// another absolute folder so a test run never touches the real settings. A relative override is ignored.
pub fn app_data_directory(
    base: &Path,
    override_dir: Option<&std::ffi::OsStr>,
    allow_override: bool,
) -> PathBuf {
    match override_dir.map(Path::new) {
        Some(dir) if allow_override && dir.is_absolute() => dir.to_path_buf(),
        _ => base.join("Banana"),
    }
}

/// The name of the single-instance lock. A test run with its own data folder (see [`app_data_directory`]) gets its own
/// lock, so it can run beside the listener's Banana and never brings that one forward.
pub fn instance_id(
    app_id: &'static str,
    override_dir: Option<&std::ffi::OsStr>,
    allow_override: bool,
) -> Cow<'static, str> {
    match test_suffix(override_dir, allow_override) {
        "" => Cow::Borrowed(app_id),
        suffix => Cow::Owned(format!("{app_id}{suffix}")),
    }
}

/// What a test run with its own data folder adds to the names Windows keeps once per user: the instance lock, an
/// add-on's sandbox and the saved SoundCloud sign-in. Empty for everyone else, whose names must never change.
pub fn test_suffix(override_dir: Option<&std::ffi::OsStr>, allow_override: bool) -> &'static str {
    match override_dir.map(Path::new) {
        Some(dir) if allow_override && dir.is_absolute() => ".Test",
        _ => "",
    }
}

/// The folder a test run picks instead of opening the dialog:
/// `BANANA_TEST_PICK_FOLDER`, honoured only in `cdp-test` builds (`allow_override`)
/// and only when it is an absolute path.
pub fn test_pick_folder(value: Option<&std::ffi::OsStr>, allow_override: bool) -> Option<PathBuf> {
    value
        .map(Path::new)
        .filter(|path| allow_override && path.is_absolute())
        .map(Path::to_path_buf)
}

pub const PREFS_FILE: &str = "prefs.json";
pub const LIBRARY_FILE: &str = "library.json";

pub fn ui_data_directory(local_app_data: &Path) -> PathBuf {
    local_app_data.join("Banana").join("WebView2").join("ui")
}
