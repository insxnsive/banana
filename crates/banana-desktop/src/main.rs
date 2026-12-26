#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            let message = error.message();
            let _ = writeln!(io::stderr().lock(), "{message}");
            #[cfg(windows)]
            banana_win32::message_box("Banana", &message);
            ExitCode::from(error.exit_code())
        }
    }
}

#[cfg(not(windows))]
fn run() -> Result<u8, banana_desktop::shell::StartupError> {
    Err(banana_desktop::shell::StartupError::Setup(
        "Banana Desktop requires Windows",
    ))
}

#[cfg(windows)]
use desktop::run;

#[cfg(windows)]
mod desktop {
    use banana_core::player::PlayerCommand;
    use banana_desktop::soundcloud::{WidgetSignal, WidgetTransport, windows::WidgetView};
    use banana_desktop::start_watch::{LATE_MESSAGE, StartLog, StartWatch};
    use banana_desktop::{
        addons::install::{GitHub, Releases},
        addons::{Addons, SignInWindowCommand, covers::Covers, launch::SandboxLauncher},
        app_icon,
        art::{self, ArtReader, ArtSources, MemoryArt},
        bridge::{
            EarlyAnswers, IpcBridge, LocalFrame, Probe, ProbeAction, SLOW_ANSWER_MS, UnseenPage,
            WindowMode, guard_delivery_script, is_delivery_url,
        },
        config,
        core_thread::{CoreEvent, CoreHandle, CoreMsg, SignInWindowInfo, StartupControl},
        diag_log::DiagLog,
        library_worker::{
            ART_DIR_NAME, DiskScanner, Indexes, LibrarySetup, SavedCache, native_engine,
        },
        listener::{ListenerData, SavedPage},
        media::SystemMediaControls,
        roots::validate_new_root,
        shell::{
            EXIT_FATAL, INSTANCE_APP_ID, MediaPipeline, StartupError, TrayRoute, close_action,
            closed_from_outside, route_tray,
        },
        soundcloud_signin::{self, CredentialSessions, SignInPoll, WindowOutcome},
        spotify_signin,
        startup::WindowsStartup,
        taskbar::{self, TaskbarControls},
        theme_gallery,
        themes::{self, InstalledThemes},
        tray::Tray,
        update_check,
        window_mode::WindowModes,
    };
    use banana_host::HostMode;
    use banana_ipc::{BRIDGE_INIT_SCRIPT, LibMode, Outbound, SoloistPage, UI_ORIGIN, to_ui_script};
    use banana_os::{CloseOutcome, InstanceGuard, InstanceOutcome, MediaKey, TrayAction};
    use banana_store::{FileBackend, ListenerStart, load_prefs, load_roots, roots_backend};
    use banana_win32::Win32InstanceGuard;
    use banana_win32::taskbar::{ThumbnailEvent, ThumbnailToolbar};
    use banana_win32::webview_failure::{WebViewFailure, on_process_failed};
    use banana_win32::window_chrome::{self, Frame};
    use std::{
        borrow::Cow,
        cell::{Cell, OnceCell, RefCell},
        collections::HashSet,
        ffi::c_void,
        io::{self, Write},
        path::{Path, PathBuf},
        rc::Rc,
        sync::Arc,
        time::{Duration, Instant, SystemTime},
    };
    use tao::{
        dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
        event::{Event, WindowEvent},
        event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget},
        platform::{
            run_return::EventLoopExtRunReturn,
            windows::{WindowBuilderExtWindows, WindowExtWindows},
        },
        window::{Window, WindowBuilder},
    };
    use wry::{
        MemoryUsageLevel, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView,
        WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows,
    };

    const BACKGROUND: (u8, u8, u8, u8) = window_chrome::DARK_BACKGROUND;
    const PROBE_INTERVAL: Duration = Duration::from_secs(2);
    /// How long the last save may take. Windows gives a program about five seconds at sign out.
    const LAST_SAVE_LIMIT: Duration = Duration::from_secs(3);
    /// How long the website and a Mash may take after that to hear that Banana ends. The window is gone by then.
    const LAST_WORD_LIMIT: Duration = Duration::from_secs(2);
    /// The same while Windows signs out or an update closes Banana: neither is held up for long.
    const LAST_WORD_LIMIT_WINDOWS: Duration = Duration::from_secs(1);
    /// The desktop app runs the demo engine until the live slice lands.
    const MODE: HostMode = HostMode::Demo;

    enum UserEvent {
        Deliver(Vec<Outbound>),
        /// The Banana account's status for its page script.
        #[cfg(all(feature = "accounts", windows))]
        Account(String),
        /// Listen together's status for its panel.
        #[cfg(feature = "listen-together")]
        Listen(String),
        SoundCloud(Vec<PlayerCommand>),
        SoundCloudFade(Vec<banana_host::SoundCloudFade>),
        SoundCloudOutput(banana_playback::WebOutput),
        /// From the SoundCloud player view with this number.
        SoundCloudSignal(u32, WidgetSignal),
        SoundCloudList(banana_host::ListRequest),
        Quit,
        PageLoad {
            generation: u64,
            finished: bool,
        },
        /// The page answered a probe. `page` is what it says of itself: `visible`, `hidden` (covered, minimized or
        /// in the tray) or `unknown`.
        ProbeCallback {
            generation: u64,
            page: &'static str,
        },
        /// WebView2 reported a failed process for the page of `generation`.
        ProcessFailed {
            generation: u64,
            failure: WebViewFailure,
            exit_code: Option<i32>,
        },
        Activate,
        Tray(TrayAction),
        TaskbarCreated(bool),
        MediaKey(MediaKey),
        Settings {
            keep_in_tray: bool,
            media_keys: bool,
        },
        /// The page switched between its dark and light theme; paint the native frame and window brush to match.
        WindowTheme(Frame),
        /// The page entered or left the compact mini player, or changed whether it stays on top.
        WindowMode(WindowMode),
        /// Open the folder picker; carries the saved folders to check the pick against.
        PickFolder(Vec<String>),
        /// A credit link the page asked to open; already passed `config::external_link`.
        OpenLink(String),
        /// Open the release page of this version, as the user asked.
        OpenReleasePage(String),
        /// Open the themes folder, as the listener asked.
        OpenThemesFolder,
        /// Open the file dialog for Soloist's zip.
        PickSoloist,
        /// Open one of Spotify's two pages for Soloist, as the user asked.
        OpenSoloistPage(SoloistPage),
        /// An add-on's sign-in link the user asked to open.
        OpenSignIn(String),
        /// Open, bring forward or close the SoundCloud sign-in window.
        SoundCloudSignIn(SignInWindowCommand),
        /// Open the Spotify add-on's own sign-in window on the waiting address, or close it when that sign-in ended.
        SignInWindow(Option<SignInWindowInfo>),
    }

    /// The open SoundCloud sign-in window and the add-on it signs in to.
    struct SoundCloudSignIn {
        id: String,
        window: soundcloud_signin::SignInWindow,
    }

    /// Closes the sign-in window and deletes its profile folder. A failure is logged by kind only.
    fn close_sign_in(open: SoundCloudSignIn) {
        if let Err(error) = open.window.close_and_clear_profile() {
            log(&format!(
                "soundcloud sign-in cleanup failed kind={:?}",
                error.kind()
            ));
        }
    }

    /// Opens a checked external link in the user's default browser, never in a
    /// Banana window. At most one a second, so a page cannot flood the browser.
    fn open_link(link: &str, last: &mut Option<Instant>) {
        let Some(link) = config::external_link(link) else {
            return;
        };
        if !link_allowed_now(last) {
            return;
        }
        // Hand the checked HTTPS URL straight to the shell (ShellExecuteW), as
        // `open_sign_in` does, instead of spawning explorer.exe.
        let spawn_guard = banana_win32::spawn_guard();
        let opened = banana_win32::open_https_url(link);
        drop(spawn_guard);
        if opened.is_err() {
            log("link open failed");
        }
    }

    /// Whether another link may open now, at most one a second.
    fn link_allowed_now(last: &mut Option<Instant>) -> bool {
        let now = Instant::now();
        if last.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1)) {
            return false;
        }
        *last = Some(now);
        true
    }

    /// Opens a release page of Banana's own repository. Only the version comes from GitHub, and only digits and dots of
    /// it: the address is built here.
    fn open_release_page(version: &str, last: &mut Option<Instant>) {
        let Some(link) = update_check::release_page(version) else {
            return;
        };
        if !link_allowed_now(last) {
            return;
        }
        let spawn_guard = banana_win32::spawn_guard();
        let opened = banana_win32::open_https_url(&link);
        drop(spawn_guard);
        if opened.is_err() {
            log("link open failed");
        }
    }

    /// Opens Banana's own themes folder in Explorer, and makes it first when it isn't there. The page names no path.
    fn open_themes_folder(app_dir: &Path, last: &mut Option<Instant>) {
        if !link_allowed_now(last) {
            return;
        }
        let Ok(folder) = themes::folder(app_dir) else {
            log("themes folder not made");
            return;
        };
        // Held for the same reason as in `open_link`.
        let spawn_guard = banana_win32::spawn_guard();
        let opened = banana_win32::open_folder(&folder);
        drop(spawn_guard);
        if opened.is_err() {
            log("themes folder open failed");
        }
    }

    /// Opens one of Spotify's two pages for Soloist. The addresses are fixed here.
    fn open_soloist_page(page: SoloistPage, last: &mut Option<Instant>) {
        if !link_allowed_now(last) {
            return;
        }
        let spawn_guard = banana_win32::spawn_guard();
        let opened = banana_win32::open_https_url(config::soloist_page(page));
        drop(spawn_guard);
        if opened.is_err() {
            log("link open failed");
        }
    }

    /// The zip, or `soloist.exe`, the user picks, starting in Downloads. In `cdp-test` builds
    /// `BANANA_TEST_PICK_SOLOIST` answers instead of the dialog.
    fn pick_soloist(window: &Window) -> Option<PathBuf> {
        if let Some(path) = config::test_pick_folder(
            std::env::var_os("BANANA_TEST_PICK_SOLOIST").as_deref(),
            cfg!(feature = "cdp-test"),
        ) {
            return Some(path);
        }
        let dialog = rfd::FileDialog::new()
            .set_title("Choose the Soloist zip")
            .set_parent(window)
            .add_filter("Soloist zip", &["zip"]);
        match std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Downloads")) {
            Some(downloads) if downloads.is_dir() => dialog.set_directory(downloads),
            _ => dialog,
        }
        .pick_file()
    }

    /// Opens an add-on's sign-in link in the default browser. The add-on chose the address, so it is checked again here:
    /// HTTPS only, plain URL characters and a normal host name. It goes to the shell directly, because explorer.exe does
    /// not pass a query string through reliably.
    fn open_sign_in(link: &str, last: &mut Option<Instant>) {
        if !banana_addon::is_sign_in_url(link) || !link_allowed_now(last) {
            return;
        }
        // Held for the same reason as in `open_link`.
        let spawn_guard = banana_win32::spawn_guard();
        let opened = banana_win32::open_https_url(link);
        drop(spawn_guard);
        if opened.is_err() {
            log("sign-in link open failed");
        }
    }

    /// The folder the user picks. In `cdp-test` builds `BANANA_TEST_PICK_FOLDER`
    /// answers instead of the dialog, so a test never waits for a person.
    fn pick_folder(window: &Window) -> Option<PathBuf> {
        if let Some(path) = config::test_pick_folder(
            std::env::var_os("BANANA_TEST_PICK_FOLDER").as_deref(),
            cfg!(feature = "cdp-test"),
        ) {
            return Some(path);
        }
        rfd::FileDialog::new()
            .set_title("Add a music folder")
            .set_parent(window)
            .pick_folder()
    }

    fn attach_taskbar(
        window: &Window,
        proxy: &EventLoopProxy<UserEvent>,
        mini: bool,
    ) -> Option<ThumbnailToolbar> {
        let taskbar_proxy = proxy.clone();
        match ThumbnailToolbar::new(window, &taskbar::ICONS, move |event| {
            let event = match event {
                ThumbnailEvent::Created => UserEvent::TaskbarCreated(mini),
                ThumbnailEvent::Click(id) => {
                    let Some(action) = taskbar::action(id) else {
                        return false;
                    };
                    UserEvent::Tray(action)
                }
            };
            let _ = taskbar_proxy.send_event(event);
            true
        }) {
            Ok(toolbar) => {
                if toolbar.message_filter_failed() {
                    log("taskbar message filter error ChangeWindowMessageFilterEx");
                }
                Some(toolbar)
            }
            Err(error) => {
                log(&format!("taskbar unavailable {error}"));
                None
            }
        }
    }

    // Field order is drop order: native controls go before the webview and window.
    struct DesktopView {
        media: Option<MediaPipeline<SystemMediaControls>>,
        tray: Option<Tray>,
        taskbar: Option<ThumbnailToolbar>,
        taskbar_controls: TaskbarControls,
        mini_taskbar: Option<ThumbnailToolbar>,
        mini_taskbar_controls: TaskbarControls,
        shell_errors: HashSet<&'static str>,
        webview: Option<WebView>,
        /// Set while nobody can see the page: its window is minimized or in the tray.
        unseen: Option<UnseenPage>,
        context: WebContext,
        window: Window,
        ipc: Rc<IpcBridge>,
        generation: Rc<Cell<u64>>,
        /// What the core answers while the page still loads.
        early: Rc<RefCell<EarlyAnswers>>,
        core: CoreHandle,
        proxy: EventLoopProxy<UserEvent>,
        /// Reads artwork files off the window thread; shared by every rebuild.
        art: Arc<ArtReader>,
        /// The listener's saved document, as every page load reads it.
        saved: SavedPage,
        /// The color themes found at this start.
        themes: InstalledThemes,
        /// The page's current theme, so a rebuilt webview starts with the matching background.
        frame: Frame,
        /// The library is the demo, whose albums the media controls do not name.
        demo: bool,
        /// Owns the separate mini window and remembers its position and size.
        modes: WindowModes,
    }

    fn ui_response(
        (status, headers, body): (u16, config::UiHeaders, Cow<'static, [u8]>),
    ) -> wry::http::Response<Cow<'static, [u8]>> {
        let mut response = wry::http::Response::builder().status(status);
        for &(name, value) in headers {
            response = response.header(name, value);
        }
        response.body(body).expect("static UI response is valid")
    }

    /// A motion clip, or a part of it. One that is not held gets the ordinary 404.
    fn clip_response(clip: Option<art::ClipBody>) -> wry::http::Response<Cow<'static, [u8]>> {
        let Some(clip) = clip else {
            return ui_response(art::response_parts("GET", art::MEDIA_PREFIX, None));
        };
        let mut response = wry::http::Response::builder()
            .status(clip.status)
            .header("Content-Type", "video/mp4")
            .header("X-Content-Type-Options", "nosniff")
            .header("Cache-Control", "no-store")
            .header("Accept-Ranges", "bytes");
        if let Some(range) = &clip.range {
            response = response.header("Content-Range", range);
        }
        response
            .body(Cow::Owned(clip.bytes))
            .expect("clip response is valid")
    }

    impl DesktopView {
        fn rebuild(&mut self, generation: u64) -> wry::Result<()> {
            self.generation.set(generation);
            drop(self.webview.take());

            let ipc = Rc::clone(&self.ipc);
            let active_generation = Rc::clone(&self.generation);
            let early = Rc::clone(&self.early);
            let core = self.core.clone();
            let proxy = self.proxy.clone();
            let local_proxy = self.proxy.clone();
            let art_reader = Arc::clone(&self.art);
            let saved = self.saved.clone();
            let themes = self.themes.clone();
            let link_proxy = self.proxy.clone();
            let background = window_chrome::for_theme(self.frame).background;
            let window = self.modes.active_window(&self.window);
            let builder = WebViewBuilder::new_with_web_context(&mut self.context)
                .with_background_color(background)
                .with_incognito(true)
                .with_devtools(false)
                .with_browser_accelerator_keys(false)
                .with_default_context_menus(false)
                .with_download_started_handler(|_, _| false)
                .with_additional_browser_args(config::browser_arguments())
                .with_https_scheme(true)
                .with_asynchronous_custom_protocol(
                    config::CUSTOM_SCHEME.into(),
                    move |_, request, responder| {
                        let uri = request.uri().to_string();
                        let method = request.method().as_str().to_owned();
                        if let Some(module) = saved
                            .serve(&method, &uri)
                            .or_else(|| themes.serve(&method, &uri))
                        {
                            responder.respond(ui_response(module));
                            return;
                        }
                        if let Some(key) = art::match_media_request(&method, &uri) {
                            let range = request
                                .headers()
                                .get("Range")
                                .and_then(|value| value.to_str().ok())
                                .map(str::to_owned);
                            art_reader.submit_clip(key, range, move |clip| {
                                responder.respond(clip_response(clip));
                            });
                            return;
                        }
                        // The page and fonts answer inline. Only an artwork URL
                        // goes to the reader thread, so no file read runs here.
                        if !art::is_art_request(&method, &uri) {
                            responder
                                .respond(ui_response(art::response_parts(&method, &uri, None)));
                            return;
                        }
                        let (reply_method, reply_uri) = (method.clone(), uri.clone());
                        art_reader.submit(&method, &uri, move |served| {
                            responder.respond(ui_response(art::response_parts(
                                &reply_method,
                                &reply_uri,
                                served,
                            )));
                        });
                    },
                )
                .with_navigation_handler(|uri| config::is_navigation_allowed(&uri))
                .with_new_window_req_handler(move |uri, _| {
                    if config::is_new_window_allowed(&uri) {
                        return NewWindowResponse::Allow;
                    }
                    // A link to a service page or to Banana's terms opens in the user's browser.
                    if let Some(link) = config::external_link(&uri) {
                        let _ = link_proxy.send_event(UserEvent::OpenLink(link.to_owned()));
                    }
                    NewWindowResponse::Deny
                })
                .with_ipc_handler(move |request| {
                    if active_generation.get() == generation {
                        early.borrow_mut().page_spoke(generation);
                        let local_proxy = local_proxy.clone();
                        ipc.receive_local(
                            &request.uri().to_string(),
                            request.body(),
                            &core,
                            move |frame| {
                                let _ = local_proxy.send_event(match frame {
                                    LocalFrame::Theme(frame) => UserEvent::WindowTheme(frame),
                                    LocalFrame::Window(mode) => UserEvent::WindowMode(mode),
                                });
                            },
                        );
                    }
                })
                .with_initialization_script(BRIDGE_INIT_SCRIPT);
            // The Banana account's page script, only in builds with the feature.
            #[cfg(all(feature = "accounts", windows))]
            let builder = builder.with_initialization_script(banana_desktop::account::PAGE_SCRIPT);
            // Listen together's panel, only in builds with the feature.
            #[cfg(feature = "listen-together")]
            let builder = builder.with_initialization_script(banana_desktop::listen::PANEL_SCRIPT);
            let webview = builder
                .with_on_page_load_handler(move |event, url| {
                    if is_ui_page(&url) {
                        let _ = proxy.send_event(UserEvent::PageLoad {
                            generation,
                            finished: matches!(event, PageLoadEvent::Finished),
                        });
                    }
                })
                .with_bounds(view_bounds(window.inner_size()))
                .with_url(config::INITIAL_URL)
                // Wry destroys the container HWND on drop in child mode. The Tao window can stay.
                .build_as_child(window)?;

            let failed_proxy = self.proxy.clone();
            if on_process_failed(&webview.webview(), move |failure, exit_code| {
                let _ = failed_proxy.send_event(UserEvent::ProcessFailed {
                    generation,
                    failure,
                    exit_code,
                });
            })
            .is_err()
            {
                // The probe still notices a page that stops answering, only later.
                log("webview process failure hook unavailable");
            }

            self.webview = Some(webview);
            // A new web view starts like one on screen.
            self.unseen = None;
            Ok(())
        }

        fn resize(&self, size: PhysicalSize<u32>) {
            if let Some(webview) = &self.webview {
                let _ = webview.set_bounds(view_bounds(size));
            }
        }

        /// Paints the native caption/frame, rounded corners and window/webview brush with the page's theme, so no
        /// mismatched strip shows around the edges in either theme.
        fn apply_window_theme(&mut self, frame: Frame) {
            self.frame = frame;
            let background = window_chrome::for_theme(frame).background;
            window_chrome::apply(&self.window, frame);
            self.window.set_background_color(Some(background));
            if let Some(mini) = self.modes.mini() {
                window_chrome::apply(mini, frame);
                mini.set_background_color(Some(background));
            }
            if let Some(webview) = &self.webview {
                let _ = webview.set_background_color(background);
            }
            // The Christmas theme brings its own icon for the title bar, the taskbar button and the tray.
            app_icon::apply(&self.window, self.window.scale_factor(), frame);
            if let Some(mini) = self.modes.mini() {
                app_icon::apply(mini, mini.scale_factor(), frame);
            }
            if let Some(tray) = self.tray.as_mut()
                && let Err(error) = tray.set_christmas(frame == Frame::Christmas)
            {
                log(&format!("tray icon failed: {error}"));
            }
        }

        /// Makes the system's media controls and the tray icon. That takes up to 30 ms, so it waits until the window
        /// shows. A failure only costs the media keys or the icon.
        fn add_system_controls(&mut self, start: &StartLog, media_keys: bool) {
            start.step("media controls");
            let proxy = self.proxy.clone();
            let attached =
                SystemMediaControls::new(self.window.hwnd() as *mut c_void).and_then(|controls| {
                    MediaPipeline::attach(
                        controls,
                        self.demo,
                        Box::new(move |key| {
                            let _ = proxy.send_event(UserEvent::MediaKey(key));
                        }),
                    )
                });
            match attached {
                Ok(mut media) => {
                    media.set_keys_enabled(media_keys);
                    self.media = Some(media);
                }
                Err(_) => log("media unavailable"),
            }

            start.step("tray");
            // Built once, on this thread: the tray handler slot accepts one registration.
            let proxy = self.proxy.clone();
            let tray = Tray::new(
                move |action| {
                    let _ = proxy.send_event(UserEvent::Tray(action));
                },
                self.frame == Frame::Christmas,
            );
            match tray {
                Ok(tray) => self.tray = Some(tray),
                Err(_) => log("tray unavailable"),
            }
        }

        fn active_window(&self) -> &Window {
            self.modes.active_window(&self.window)
        }

        fn request_page_window_mode(&self, mini: bool) {
            if let Some(webview) = &self.webview {
                let script = if mini {
                    "document.dispatchEvent(new Event('banana:open-mini'))"
                } else {
                    "document.dispatchEvent(new Event('banana:close-mini'))"
                };
                let _ = webview.evaluate_script(&guard_delivery_script(script));
            }
        }

        /// Moves the playing page into the mini window, or back to the main window.
        fn apply_window_mode(
            &mut self,
            target: &EventLoopWindowTarget<UserEvent>,
            mode: WindowMode,
            show: bool,
        ) {
            let Some(webview) = &self.webview else {
                return;
            };
            let result = (|| {
                if mode.mini {
                    self.modes.ensure_mini(target, &self.window, self.frame)?;
                    if self.mini_taskbar.is_none()
                        && let Some(mini) = self.modes.mini()
                    {
                        self.mini_taskbar = attach_taskbar(mini, &self.proxy, true);
                        self.mini_taskbar_controls = self.taskbar_controls.for_new_window();
                    }
                }
                self.modes
                    .apply(&self.window, webview, mode.mini, mode.on_top, show)
            })();
            if let Err(error) = result {
                self.log_shell_error(error);
                self.request_page_window_mode(self.modes.is_mini());
            } else {
                if self.modes.is_mini() {
                    self.taskbar_controls.hidden();
                } else {
                    self.mini_taskbar_controls.hidden();
                }
                self.resize(self.active_window().inner_size());
                // The other window may stand differently, such as a mini window that was minimized.
                self.follow_window(!show);
            }
        }

        fn deliver(&mut self, messages: Vec<Outbound>) {
            if let Some(webview) = &self.webview {
                if !webview.url().is_ok_and(|url| is_delivery_url(&url)) {
                    let _ = writeln!(
                        io::stderr().lock(),
                        "webview delivery dropped count={}",
                        messages.len()
                    );
                    return;
                }
                for message in messages {
                    if let Some(page) = &mut self.unseen
                        && !page.gets(&message, Instant::now())
                    {
                        continue;
                    }
                    if let Ok(Some(script)) = to_ui_script(&message) {
                        // The document URL can change without a WebView navigation.
                        let _ = webview.evaluate_script(&guard_delivery_script(&script));
                    }
                }
            }
        }

        /// Hands a status to the script that draws it, through its function in `window`.
        fn tell_script(&self, hears: &str, status: &str) {
            if let Some(webview) = &self.webview {
                let script = format!("window.{hears} && window.{hears}({status})");
                let _ = webview.evaluate_script(&guard_delivery_script(&script));
            }
        }

        fn probe(&self, generation: u64) {
            if let Some(webview) = &self.webview {
                let proxy = self.proxy.clone();
                // The answer is the page's own view of whether it is shown, mapped to a fixed word for the log.
                let _ = webview.evaluate_script_with_callback(
                    "document.visibilityState",
                    move |answer| {
                        let page = match answer.trim_matches('"') {
                            "visible" => "visible",
                            "hidden" => "hidden",
                            _ => "unknown",
                        };
                        let _ = proxy.send_event(UserEvent::ProbeCallback { generation, page });
                    },
                );
            }
        }

        /// Updates native controls even while the webview is loading.
        fn update_media(&mut self, messages: &[Outbound], now_ms: u64) {
            for message in messages {
                match message {
                    // The host sends its settings on every mode switch.
                    Outbound::Settings(settings) => {
                        self.demo = settings.mode == LibMode::Demo;
                        if let Some(media) = self.media.as_mut() {
                            media.set_demo_mode(self.demo);
                        }
                    }
                    Outbound::Snapshot(snapshot) => {
                        // The error is a fixed name; the Now Playing text never reaches the log.
                        if let Some(tray) = self.tray.as_mut()
                            && let Err(error) = tray.on_snapshot(snapshot)
                        {
                            self.log_shell_error(error);
                        }
                        if let Some(toolbar) = &self.taskbar
                            && let Err(error) = self.taskbar_controls.on_snapshot(toolbar, snapshot)
                        {
                            self.log_shell_error(error);
                        }
                        if let Some(toolbar) = &self.mini_taskbar
                            && let Err(error) =
                                self.mini_taskbar_controls.on_snapshot(toolbar, snapshot)
                        {
                            self.log_shell_error(error);
                        }
                        if let Some(media) = self.media.as_mut()
                            && let Some(error) = media.on_snapshot(snapshot, now_ms)
                        {
                            let _ = writeln!(io::stderr().lock(), "media error {error:?}");
                        }
                    }
                    Outbound::Position {
                        entry, position_ms, ..
                    } => {
                        if let Some(media) = self.media.as_mut()
                            && let Some(error) = media.on_position(*entry, *position_ms, now_ms)
                        {
                            let _ = writeln!(io::stderr().lock(), "media error {error:?}");
                        }
                    }
                    _ => {}
                }
            }
        }

        fn log_shell_error(&mut self, name: &'static str) {
            if self.shell_errors.insert(name) {
                log(&format!("shell control error {name}"));
            }
        }

        /// Tells the page the window went to the tray or came back: a hidden window does not change what the page
        /// reports of its own visibility.
        fn tell_page_tray(&self, hidden: bool) {
            if let Some(webview) = &self.webview {
                let event = if hidden {
                    "banana:tray-hidden"
                } else {
                    "banana:tray-shown"
                };
                let _ = webview
                    .evaluate_script(&format!("document.dispatchEvent(new Event('{event}'))"));
            }
        }

        /// Shows, restores and focuses the window, then resyncs the page.
        fn show_window(&mut self) {
            self.set_page_visible(true);
            let window = self.active_window();
            window.set_visible(true);
            window.set_minimized(false);
            window.set_focus();
            if let Some(webview) = &self.webview {
                let _ = webview.focus();
            }
            self.tell_page_tray(false);
            let _ = self.core.activate();
        }

        /// Tells the web view that its window is in the tray, or back. Hiding the window alone leaves the page
        /// believing it is on screen, and it goes on drawing its animations.
        fn set_page_visible(&mut self, visible: bool) {
            if let Some(webview) = &self.webview {
                let _ = webview.set_visible(visible);
            }
            self.set_seen(visible);
        }

        /// While nobody can see the page, WebView2 gives back the memory it can do without. Back in sight, the page gets
        /// the place in the song at once.
        fn set_seen(&mut self, seen: bool) {
            let place = self
                .unseen
                .take()
                .and_then(|page| page.place(Instant::now()));
            self.unseen = (!seen).then(UnseenPage::default);
            if let Some(webview) = &self.webview {
                let _ = webview.set_memory_usage_level(if seen {
                    MemoryUsageLevel::Normal
                } else {
                    MemoryUsageLevel::Low
                });
            }
            if let Some(place) = place {
                self.deliver(vec![place]);
            }
        }

        /// Notes when the page's window is minimized, which hides the page as the tray does (`hidden`), and when it is
        /// back. WebView2 stops drawing a minimized page by itself.
        fn follow_window(&mut self, hidden: bool) {
            let seen = !hidden && !self.active_window().is_minimized();
            if seen != self.unseen.is_none() {
                self.set_seen(seen);
            }
        }

        fn run_action(&mut self, action: TrayAction, ready: bool, hidden: &mut bool) {
            match route_tray(action) {
                TrayRoute::ShowWindow => {
                    // Before the first page load the window stays hidden, so no blank frame shows.
                    if ready {
                        *hidden = false;
                        self.show_window();
                    }
                }
                TrayRoute::Quit => {
                    // If the core thread is gone, nothing would answer the quit
                    // request and the hidden process would stay. Quit directly.
                    if self.core.quit().is_err() {
                        let _ = self.proxy.send_event(UserEvent::Quit);
                    }
                }
                TrayRoute::Core(wire) => {
                    let _ = self.core.tray_action(wire);
                }
            }
        }
    }

    /// The hidden SoundCloud player with number `id`; what it says comes back as `SoundCloudSignal`.
    /// Where the theme gallery's list comes from, or `None` while the gallery is off. A test build can point it at a
    /// stand-in server on this PC with `BANANA_TEST_THEME_GALLERY=http://127.0.0.1:<port>`.
    fn gallery_source(diag: &DiagLog) -> Option<Arc<dyn Releases>> {
        #[cfg(feature = "cdp-test")]
        if let Some(stand_in) = std::env::var("BANANA_TEST_THEME_GALLERY")
            .ok()
            .and_then(|base| theme_gallery::StandIn::new(&base))
        {
            return Some(Arc::new(stand_in));
        }
        theme_gallery::PUBLIC.then(|| {
            let github = GitHub::with_timeout(Duration::from_secs(30)).logging_to(diag.clone());
            Arc::new(github) as Arc<dyn Releases>
        })
    }

    fn open_soundcloud(
        id: u32,
        target: &EventLoopWindowTarget<UserEvent>,
        app_dir: &Path,
        device: bool,
        proxy: &EventLoopProxy<UserEvent>,
    ) -> Option<WidgetView> {
        let proxy = proxy.clone();
        WidgetView::new(target, app_dir, device, move |signal| {
            let _ = proxy.send_event(UserEvent::SoundCloudSignal(id, signal));
        })
        .ok()
    }

    fn is_ui_page(url: &str) -> bool {
        url.strip_suffix('/') == Some(UI_ORIGIN)
    }

    fn view_bounds(size: PhysicalSize<u32>) -> Rect {
        Rect {
            position: PhysicalPosition::new(0, 0).into(),
            size: size.into(),
        }
    }

    fn elapsed_ms(clock: Instant) -> u64 {
        clock.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
    }

    fn log(line: &str) {
        let _ = writeln!(io::stderr().lock(), "{line}");
    }

    /// Writes a web view line to stderr and to the log file (diag_log.rs), with how the window stands.
    fn note(diag: &DiagLog, window: &Window, hidden: bool, line: &str) {
        let shown = if hidden {
            "tray"
        } else if window.is_minimized() {
            "minimized"
        } else {
            "shown"
        };
        let focused = if window.is_focused() { "yes" } else { "no" };
        let line = format!("{line} window={shown} focused={focused}");
        log(&line);
        diag.write(SystemTime::now(), &line);
    }

    pub(super) fn run() -> Result<u8, StartupError> {
        for (name, _) in std::env::vars_os() {
            // Match the name even when the value contains invalid Unicode.
            let name = name.to_string_lossy();
            if config::check_webview2_env([(name.as_ref(), "")], cfg!(feature = "cdp-test"))
                .is_err()
            {
                return Err(StartupError::Env(name.into_owned()));
            }
        }

        // A `banana-music://listen/…` link Windows started Banana with. Only its code is ever used, and only to fill the
        // join field.
        #[cfg(feature = "listen-together")]
        let link = std::env::args_os()
            .skip(1)
            .filter_map(|arg| arg.into_string().ok())
            .find(|arg| banana_listen::relay::parse_link(arg).is_some());

        // Bound first, so it drops last and holds the instance mutex for the whole run.
        let mut guard = Win32InstanceGuard::new();
        let test_dir = std::env::var_os("BANANA_DATA_DIR");
        let instance = config::instance_id(
            INSTANCE_APP_ID,
            test_dir.as_deref(),
            cfg!(feature = "cdp-test"),
        );
        let name_suffix = config::test_suffix(test_dir.as_deref(), cfg!(feature = "cdp-test"));
        match guard.acquire(&instance) {
            Ok(InstanceOutcome::Primary) => {}
            Ok(InstanceOutcome::ForwardedToPrimary) => {
                // Banana is open already: it gets the link, and this start ends.
                #[cfg(feature = "listen-together")]
                if let Some(link) = &link {
                    let _ = banana_win32::link::send_link(link);
                }
                return Ok(0);
            }
            Err(_) => return Err(StartupError::Setup("single instance check")),
        }

        // The Volume mixer would list these two by the names in their files. Without it Banana works the same.
        let _ = banana_win32::audio_sessions::name_helper_sessions(&config::MIXER_NAMES);

        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .filter(|path| Path::new(path).is_absolute())
            .ok_or(StartupError::Setup("local app data folder"))?;
        let data_dir = config::ui_data_directory(Path::new(&local_app_data));
        if wry::webview_version().is_err() {
            return Err(StartupError::WebView2Missing);
        }
        // Before anything of this run is written: whether an earlier run left its web view profile.
        let profile_existed = data_dir.exists();
        std::fs::create_dir_all(&data_dir)
            .map_err(|_| StartupError::Setup("web view profile folder"))?;

        // Settings load before the window exists, so the first close and the
        // first media key already follow them. A bad file loads the defaults.
        let app_dir = config::app_data_directory(
            Path::new(&local_app_data),
            test_dir.as_deref(),
            cfg!(feature = "cdp-test"),
        );
        // Before the log below is written, so a first start finds nothing of an earlier one.
        banana_desktop::listener::note_earlier_run(banana_desktop::listener::earlier_run(
            &app_dir,
            profile_existed,
        ));
        let diag = DiagLog::new(&app_dir);
        diag.write(SystemTime::now(), "banana started");
        let start = StartLog::new(diag.clone());
        // Dropped when the page has loaded. The window thread can be stuck by then, so the question comes from another
        // thread and a yes ends the process.
        let mut start_watch = StartWatch::spawn(
            diag.clone(),
            || banana_win32::ask_box("Banana", LATE_MESSAGE),
            || std::process::exit(EXIT_FATAL.into()),
        );
        start.step("settings");
        // A crash or a cleanup that failed can leave the SoundCloud sign-in profile behind, still signed in. It goes
        // before any window opens. One a web view is using, in another Windows session, stays.
        if let Err(error) = soundcloud_signin::clear_leftover_at_start(&app_dir) {
            log(&format!(
                "soundcloud sign-in leftover cleanup failed kind={:?}",
                error.kind()
            ));
        }
        // The Spotify one goes too, on a thread so the start does not wait. Opening a Spotify sign-in window waits for
        // this thread, so it can never delete the profile that window makes.
        let mut spotify_cleanup = {
            let app_dir = app_dir.clone();
            std::thread::Builder::new()
                .name("spotify-signin-cleanup".into())
                .spawn(move || {
                    if let Err(error) = spotify_signin::clear_leftover_at_start(&app_dir) {
                        log(&format!(
                            "spotify sign-in leftover cleanup failed kind={:?}",
                            error.kind()
                        ));
                    }
                })
                .ok()
        };
        let prefs_store = FileBackend::new(app_dir.join(config::PREFS_FILE));
        let (prefs, prefs_warning) = load_prefs(&prefs_store);
        if prefs_warning.is_some() {
            log("settings reset to defaults");
            // A copy stays for anyone who wants to look, before the next change saves the defaults over it.
            if prefs_store.keep_damaged_copy().is_err() {
                log("settings copy not kept");
            }
        }
        // The saved music folders and the scan cache load now too; the core
        // thread installs the cached library and starts a background rescan.
        let roots_store = roots_backend(app_dir.join(config::LIBRARY_FILE));
        let (roots, roots_warning) = load_roots(&roots_store);
        if roots_warning.is_some() {
            log("library folders reset to defaults");
        }
        let indexes = Indexes::new();
        let library = LibrarySetup {
            roots,
            roots_store: Box::new(roots_store),
            cache: SavedCache::load(&app_dir),
            data_dir: app_dir.clone(),
            art_dir: app_dir.join(ART_DIR_NAME),
            indexes: Arc::clone(&indexes),
            scanner: Arc::new(DiskScanner),
            scan_options: banana_library::ScanOptions {
                prefer_embedded: prefs.prefer_embedded_art,
            },
            engine: Box::new(|indexes| native_engine(indexes)),
        };
        let mut keep_in_tray = prefs.close_to_tray;
        let mut media_keys = prefs.media_keys;
        let mut soundcloud = WidgetTransport::new(prefs.volume, prefs.muted);
        banana_desktop::soundcloud::windows::clear_device_profiles(&app_dir);

        let mut builder = EventLoopBuilder::<UserEvent>::with_user_event();
        let slot: Rc<OnceCell<EventLoopProxy<UserEvent>>> = Rc::default();
        let hook_slot = Rc::clone(&slot);
        // The window of the last close request that came through the queue, as another program's does.
        let posted_close: Rc<Cell<Option<isize>>> = Rc::default();
        let seen_close = Rc::clone(&posted_close);
        banana_win32::install_activation_hook(
            &mut builder,
            banana_win32::activate_message_id(),
            move || {
                if let Some(proxy) = hook_slot.get() {
                    let _ = proxy.send_event(UserEvent::Activate);
                }
            },
            move |window| seen_close.set(Some(window)),
        );
        let mut event_loop = builder.build();
        // A close that reaches tao's hidden window while Windows runs a loop of its own (a drag, an open menu) must not
        // end that window either: without it Banana can't end.
        if !banana_win32::guard_loop_window() {
            log("loop window guard not installed");
        }
        let proxy = event_loop.create_proxy();
        let _ = slot.set(proxy.clone());

        start.step("window");
        let window = WindowBuilder::new()
            .with_title(config::WINDOW_TITLE)
            .with_window_classname(config::WINDOW_CLASS)
            // The sidebar is a fixed 240 px, so below 720 px the main area gets too narrow to use.
            .with_min_inner_size(LogicalSize::new(720.0, 560.0))
            .with_inner_size(LogicalSize::new(1366.0, 860.0))
            .with_background_color(BACKGROUND)
            .with_visible(false)
            .build(&event_loop)
            .map_err(|error| {
                start.failed("window", &format!("{error:?}"));
                StartupError::Setup("window")
            })?;
        // Match the native caption, border and rounded outer corners to the app's surface before the hidden window
        // is ever shown; the page sends its saved theme once loaded.
        window_chrome::apply(&window, Frame::Dark);
        app_icon::apply(&window, window.scale_factor(), Frame::Dark);

        let taskbar = attach_taskbar(&window, &proxy, false);

        // The Apple artwork shares the one in-memory art route with SoundCloud and the add-ons.
        let memory_art = Arc::new(MemoryArt::default());
        let addon_art = Arc::clone(&memory_art);
        start.step("core");
        let core_proxy = proxy.clone();
        let apple = banana_desktop::core_thread::apple_side(
            Path::new(&local_app_data),
            Arc::clone(&memory_art),
        );
        let (core, worker) = CoreHandle::spawn_desktop_with_apple(
            MODE,
            prefs,
            Box::new(prefs_store),
            Some(library),
            Some(Arc::clone(&memory_art)),
            apple,
            move |event| {
                core_proxy
                    .send_event(match event {
                        CoreEvent::Deliver(messages) => UserEvent::Deliver(messages),
                        #[cfg(feature = "listen-together")]
                        CoreEvent::Listen(status) => UserEvent::Listen(status),
                        CoreEvent::SoundCloud(commands) => UserEvent::SoundCloud(commands),
                        CoreEvent::SoundCloudFade(steps) => UserEvent::SoundCloudFade(steps),
                        CoreEvent::SoundCloudOutput(output) => UserEvent::SoundCloudOutput(output),
                        CoreEvent::SoundCloudList(request) => UserEvent::SoundCloudList(request),
                        CoreEvent::Settings {
                            keep_in_tray,
                            media_keys,
                        } => UserEvent::Settings {
                            keep_in_tray,
                            media_keys,
                        },
                        CoreEvent::PickFolder { roots } => UserEvent::PickFolder(roots),
                        CoreEvent::OpenReleasePage(version) => UserEvent::OpenReleasePage(version),
                        CoreEvent::OpenThemesFolder => UserEvent::OpenThemesFolder,
                        CoreEvent::PickSoloist => UserEvent::PickSoloist,
                        CoreEvent::OpenSoloistPage(page) => UserEvent::OpenSoloistPage(page),
                        CoreEvent::OpenSignIn(link) => UserEvent::OpenSignIn(link),
                        CoreEvent::SoundCloudSignIn(command) => {
                            UserEvent::SoundCloudSignIn(command)
                        }
                        CoreEvent::SignInWindow(window) => UserEvent::SignInWindow(window),
                        #[cfg(all(feature = "accounts", windows))]
                        CoreEvent::Account(status) => UserEvent::Account(status),
                        CoreEvent::Quit => UserEvent::Quit,
                    })
                    .is_ok()
            },
            |_| {},
        )
        .map_err(|_| {
            start.failed("core", "");
            StartupError::Setup("core thread")
        })?;
        // Told once the page has loaded: what is sent before its first message is dropped.
        let mut settings_reset = prefs_warning.is_some();
        let mut first_load = true;
        // The switch for opening Banana when Windows starts. Without the program's own path the setting stays locked.
        if let Some(entry) = WindowsStartup::for_current_exe() {
            let _ = core.send(CoreMsg::Startup(StartupControl(Box::new(entry))));
        }

        // Lets the core ask GitHub about newer releases: once at launch while the switch is on, and on Check now.
        let check: Arc<dyn banana_desktop::addons::install::Releases> = Arc::new(
            banana_desktop::addons::install::GitHub::with_timeout(Duration::from_secs(20))
                .logging_to(diag.clone()),
        );
        // A test copy asks its stand-in release folder instead.
        #[cfg(feature = "update-test")]
        let check: Arc<dyn banana_desktop::addons::install::Releases> =
            match banana_desktop::self_update::test_feed::from_env() {
                Some(feed) => Arc::new(feed),
                None => check,
            };
        let _ = core.enable_update_check(check);

        // The theme gallery, while it is switched on. It asks for nothing until the listener opens it.
        let gallery = gallery_source(&diag);
        let gallery_on = gallery.is_some();
        if let Some(releases) = gallery {
            let _ = core.enable_theme_gallery(releases);
        }

        // Sent before the page exists, so its first document finds the file ready.
        let (listener, listener_start) = ListenerData::open(&app_dir);
        if !matches!(listener_start, ListenerStart::Fresh | ListenerStart::Loaded) {
            log(&format!("listener data start={listener_start:?}"));
        }
        let saved = listener.page();
        // Christmas saved as the theme: its frame and icons from the start, so the yellow icon never shows first. The
        // window is still hidden here.
        let start_frame = if listener.starts_in_christmas() {
            Frame::Christmas
        } else {
            Frame::Dark
        };
        if start_frame == Frame::Christmas {
            window_chrome::apply(&window, start_frame);
            window.set_background_color(Some(window_chrome::for_theme(start_frame).background));
            app_icon::apply(&window, window.scale_factor(), start_frame);
        }
        let _ = core.send(CoreMsg::Listener(Box::new(listener)));
        #[cfg(feature = "listen-together")]
        {
            use banana_desktop::listen::ListenMsg;
            // Links from later starts come to this window.
            let link_core = core.clone();
            let _ = banana_win32::link::LinkReceiver::install(&window, move |link| {
                let _ = link_core.send(CoreMsg::Listen(ListenMsg::Link(link.to_owned())));
            });
            if let Some(link) = link {
                let _ = core.send(CoreMsg::Listen(ListenMsg::Link(link)));
            }
            // Windows opens these links with this Banana, for this user. A test copy never changes it.
            if !cfg!(feature = "cdp-test")
                && let Some(exe) = std::env::current_exe()
                    .ok()
                    .and_then(|p| p.into_os_string().into_string().ok())
            {
                let _ = banana_win32::link::register_link_scheme(
                    banana_listen::relay::LINK_SCHEME,
                    "URL:Banana",
                    &exe,
                );
            }
        }

        // The artwork route reads through the same indexes the scan swaps, so a
        // finished scan changes what it serves without any message to this thread.
        let covers = Arc::new(ArtSources::new(indexes, memory_art));
        let art = ArtReader::spawn(covers, |cover| {
            banana_win32::small_jpeg(cover, art::SMALL_COVER_EDGE)
        })
        .map_err(|_| {
            start.failed("art reader", "");
            StartupError::Setup("art reader")
        })?;

        let mut view = DesktopView {
            media: None,
            tray: None,
            taskbar,
            taskbar_controls: TaskbarControls::default(),
            mini_taskbar: None,
            mini_taskbar_controls: TaskbarControls::default(),
            shell_errors: HashSet::new(),
            webview: None,
            unseen: None,
            context: WebContext::new(Some(data_dir)),
            window,
            ipc: Rc::default(),
            generation: Rc::default(),
            early: Rc::default(),
            core,
            proxy,
            art: Arc::new(art),
            saved,
            themes: InstalledThemes::new(&themes::read(&app_dir), gallery_on),
            frame: start_frame,
            demo: matches!(MODE, HostMode::Demo),
            modes: WindowModes::new(&app_dir),
        };
        let clock = Instant::now();
        let mut probe = Probe::default();
        start.step("web view");
        view.rebuild(probe.generation()).map_err(|error| {
            start.failed("web view", &error.to_string());
            StartupError::Setup("web view")
        })?;
        start.step("page");
        probe.expect_load(elapsed_ms(clock));

        let mut next_probe = clock + PROBE_INTERVAL;
        // True while a due rebuild waits (ProbeAction::Held), so the log says so once.
        let mut held = false;
        let mut ready = false;
        // True while the user has the window hidden in the tray.
        let mut hidden = false;
        // When a credit link last opened in the browser.
        let mut last_link: Option<Instant> = None;
        // The SoundCloud sign-in window while it is open.
        let mut sc_sign_in: Option<SoundCloudSignIn> = None;
        // The Spotify add-on's sign-in window while it is open. Its own WebView2 profile is removed when it closes.
        let mut sign_in_window: Option<spotify_signin::SignInWindow> = None;
        // Handed to the core thread when the page first loads, so add-ons start after the window is up.
        let mut addons = Some(Box::new(
            Addons::new(
                &app_dir,
                Box::new(SandboxLauncher { name_suffix }),
                view.core.addon_sink(),
            )
            .with_covers(Covers::new(addon_art))
            .trusting_test_copies(cfg!(feature = "cdp-test"))
            .with_sessions(Box::new(CredentialSessions::new(&app_dir, name_suffix)))
            .with_spotify_route(banana_desktop::soloist::SpotifyRoute::new(
                &app_dir,
                Box::new(banana_desktop::soloist::JobLauncher),
            )),
        ));
        let core = view.core.clone();
        let mut last_word_until = Instant::now();
        let status = event_loop.run_return(|event, target, control_flow| {
            // Banana's own Quit, or a closed window. Windows ends the loop without it.
            let leaving = matches!(control_flow, ControlFlow::ExitWithCode(_));
            *control_flow = ControlFlow::WaitUntil(next_probe);
            match event {
                Event::NewEvents(_) if Instant::now() >= next_probe => {
                    let now = Instant::now();
                    let now_ms = elapsed_ms(clock);
                    let device = soundcloud.wants_device();
                    let open = |id| open_soundcloud(id, target, &app_dir, device, &view.proxy);
                    if let Some(report) = soundcloud.tick(now, open) {
                        let _ = view.core.send(CoreMsg::SoundCloudReport(report));
                    }
                    if let Some(listing) = soundcloud.take_listing() {
                        let _ = view.core.send(CoreMsg::SoundCloudListing(listing));
                    }
                    // The sign-in window is read on this beat. A new session goes to the core thread, which hands it
                    // to the add-on; the window and its profile go at once.
                    if let Some(open) = &sc_sign_in
                        && let SignInPoll::SignedIn(token) = open.window.poll()
                    {
                        let token = banana_addon::AccountToken::new(token.expose());
                        if let Some(open) = sc_sign_in.take() {
                            let id = open.id.clone();
                            close_sign_in(open);
                            let _ = view.core.send(CoreMsg::SoundCloudSignInToken { id, token });
                        }
                    }
                    if let Some(opened) = &sign_in_window {
                        opened.tidy_popup();
                    }
                    next_probe = now + PROBE_INTERVAL;
                    *control_flow = ControlFlow::WaitUntil(next_probe);
                    probe.in_sight(view.unseen.is_none());
                    match probe.deadline(now_ms) {
                        ProbeAction::Send(generation) => {
                            held = false;
                            view.probe(generation);
                        }
                        ProbeAction::Rebuild {
                            generation,
                            count,
                            reason,
                        } => {
                            held = false;
                            ready = false;
                            note(
                                &diag,
                                view.active_window(),
                                hidden,
                                &format!("webview rebuild count={count} {}", reason.describe()),
                            );
                            if view.rebuild(generation).is_err() {
                                // No web view can be made at all: that is the one failure Banana stops for.
                                note(
                                    &diag,
                                    view.active_window(),
                                    hidden,
                                    &format!("webview rebuild failed count={count}, exiting"),
                                );
                                *control_flow = ControlFlow::ExitWithCode(EXIT_FATAL.into());
                            } else {
                                probe.expect_load(now_ms);
                            }
                        }
                        ProbeAction::Held {
                            generation,
                            until_ms,
                            reason,
                        } => {
                            // Three rebuilds came close together. The music plays on; the page is asked again
                            // and the next rebuild waits.
                            if !held {
                                held = true;
                                note(
                                    &diag,
                                    view.active_window(),
                                    hidden,
                                    &format!(
                                        "webview rebuild held wait_ms={} {}",
                                        until_ms.saturating_sub(now_ms),
                                        reason.describe()
                                    ),
                                );
                            }
                            view.probe(generation);
                        }
                    }
                }
                #[cfg(all(feature = "accounts", windows))]
                Event::UserEvent(UserEvent::Account(status)) => {
                    if ready {
                        view.tell_script("__bananaAccount", &status);
                    } else {
                        let mut early = view.early.borrow_mut();
                        early.keep_status(probe.generation(), "__bananaAccount", status);
                    }
                }
                Event::UserEvent(UserEvent::Deliver(messages)) => {
                    view.update_media(&messages, elapsed_ms(clock));
                    if ready {
                        view.deliver(messages);
                    } else {
                        view.early.borrow_mut().keep(probe.generation(), messages);
                    }
                }
                #[cfg(feature = "listen-together")]
                Event::UserEvent(UserEvent::Listen(status)) => {
                    if ready {
                        view.tell_script("__bananaListen", &status);
                    } else {
                        let mut early = view.early.borrow_mut();
                        early.keep_status(probe.generation(), "__bananaListen", status);
                    }
                }
                Event::UserEvent(UserEvent::TaskbarCreated(mini)) => {
                    let (toolbar, controls) = if mini {
                        (&view.mini_taskbar, &mut view.mini_taskbar_controls)
                    } else {
                        (&view.taskbar, &mut view.taskbar_controls)
                    };
                    if !hidden
                        && mini == view.modes.is_mini()
                        && let Some(toolbar) = toolbar
                        && let Err(error) = controls.created(toolbar)
                    {
                        view.log_shell_error(error);
                    }
                }
                Event::UserEvent(UserEvent::SoundCloud(commands)) => {
                    for command in commands {
                        let device = soundcloud.wants_device();
                        let open = |id| open_soundcloud(id, target, &app_dir, device, &view.proxy);
                        if let Some(report) = soundcloud.command(command, open) {
                            let _ = view.core.send(CoreMsg::SoundCloudReport(report));
                        }
                    }
                    if let Some(listing) = soundcloud.take_listing() {
                        let _ = view.core.send(CoreMsg::SoundCloudListing(listing));
                    }
                }
                Event::UserEvent(UserEvent::SoundCloudFade(steps)) => {
                    for step in steps {
                        let device = soundcloud.wants_device();
                        let open = |id| open_soundcloud(id, target, &app_dir, device, &view.proxy);
                        if let Some(report) = soundcloud.fade(step, open) {
                            let _ = view.core.send(CoreMsg::SoundCloudReport(report));
                        }
                    }
                }
                Event::UserEvent(UserEvent::SoundCloudList(request)) => {
                    let device = soundcloud.wants_device();
                    soundcloud.list(request, |id| {
                        open_soundcloud(id, target, &app_dir, device, &view.proxy)
                    });
                    if let Some(listing) = soundcloud.take_listing() {
                        let _ = view.core.send(CoreMsg::SoundCloudListing(listing));
                    }
                }
                Event::UserEvent(UserEvent::SoundCloudOutput(output)) => {
                    let device = output.device.is_some();
                    let open = |id| open_soundcloud(id, target, &app_dir, device, &view.proxy);
                    if let Some(report) = soundcloud.set_output(output, open) {
                        let _ = view.core.send(CoreMsg::SoundCloudReport(report));
                    }
                }
                Event::UserEvent(UserEvent::SoundCloudSignal(id, signal)) => {
                    let device = soundcloud.wants_device();
                    let report = match signal {
                        WidgetSignal::Event(event) => soundcloud.event(id, event),
                        WidgetSignal::Lost(kind) => {
                            note(
                                &diag,
                                &view.window,
                                hidden,
                                &format!("soundcloud player process failed kind={kind}"),
                            );
                            soundcloud.lost(id, |id| {
                                open_soundcloud(id, target, &app_dir, device, &view.proxy)
                            })
                        }
                    };
                    if let Some((seq, ok)) = soundcloud.take_output_status() {
                        let _ = view.core.send(CoreMsg::SoundCloudOutput { seq, ok });
                    }
                    if let Some(report) = report {
                        let _ = view.core.send(CoreMsg::SoundCloudReport(report));
                    }
                    if let Some(listing) = soundcloud.take_listing() {
                        let _ = view.core.send(CoreMsg::SoundCloudListing(listing));
                    }
                }
                Event::UserEvent(UserEvent::Quit) => *control_flow = ControlFlow::Exit,
                Event::UserEvent(UserEvent::ProbeCallback { generation, page }) => {
                    if let Some(waited_ms) = probe.callback(generation, elapsed_ms(clock))
                        && waited_ms >= SLOW_ANSWER_MS
                    {
                        note(
                            &diag,
                            view.active_window(),
                            hidden,
                            &format!("webview slow answer waited_ms={waited_ms} page={page}"),
                        );
                    }
                }
                Event::UserEvent(UserEvent::ProcessFailed {
                    generation,
                    failure,
                    exit_code,
                }) => {
                    let current = generation == probe.generation();
                    let code = exit_code.map_or_else(|| "none".to_owned(), |code| code.to_string());
                    note(
                        &diag,
                        view.active_window(),
                        hidden,
                        &format!(
                            "webview process failed kind={} exit_code={code} current={current}",
                            failure.name()
                        ),
                    );
                    if failure.page_lost() {
                        probe.process_exited(generation);
                    }
                }
                Event::UserEvent(UserEvent::PageLoad {
                    generation,
                    finished,
                }) if generation == probe.generation() => {
                    ready = finished;
                    if ready {
                        // The first thing the page gets, before the window shows.
                        let early = view.early.borrow_mut().take(generation);
                        view.deliver(early);
                        let statuses = view.early.borrow_mut().take_statuses(generation);
                        for (hears, status) in statuses {
                            view.tell_script(hears, &status);
                        }
                        drop(start_watch.take());
                        if std::mem::take(&mut settings_reset) {
                            let _ = view.core.send(CoreMsg::SettingsReset);
                        }
                        if std::mem::take(&mut first_load) {
                            banana_desktop::self_update::clear_used_later();
                        }
                        if let Some(load_ms) = probe.page_loaded(generation, elapsed_ms(clock)) {
                            note(
                                &diag,
                                view.active_window(),
                                hidden,
                                &format!(
                                    "webview page loaded generation={generation} load_ms={load_ms}"
                                ),
                            );
                        }
                        // A page that loads again (a rebuilt web view) starts in the normal window, so a window left
                        // small by the old page's mini player is put back.
                        view.apply_window_mode(
                            target,
                            WindowMode {
                                mini: false,
                                on_top: false,
                            },
                            !hidden,
                        );
                        // A rebuild while the window sits in the tray must not pop it open.
                        if !hidden {
                            view.active_window().set_visible(true);
                        } else {
                            view.set_page_visible(false);
                            view.tell_page_tray(true);
                        }
                        let _ = view.core.activate();
                        // Only at the first load.
                        if let Some(supervisor) = addons.take() {
                            let _ = view.core.send(CoreMsg::Addons(supervisor));
                            // In time for the snapshot asked for above, which is an event of its own.
                            view.add_system_controls(&start, media_keys);
                        }
                    }
                }
                Event::UserEvent(UserEvent::Activate) => {
                    if ready {
                        hidden = false;
                        view.show_window();
                    }
                }
                Event::UserEvent(UserEvent::Tray(action)) => {
                    view.run_action(action, ready, &mut hidden);
                }
                Event::UserEvent(UserEvent::Settings {
                    keep_in_tray: keep,
                    media_keys: keys,
                }) => {
                    keep_in_tray = keep;
                    media_keys = keys;
                    if let Some(media) = view.media.as_mut() {
                        media.set_keys_enabled(keys);
                    }
                }
                Event::UserEvent(UserEvent::WindowTheme(frame)) => {
                    view.apply_window_theme(frame);
                }
                Event::UserEvent(UserEvent::WindowMode(mode)) => {
                    view.apply_window_mode(target, mode, !hidden);
                }
                Event::UserEvent(UserEvent::PickFolder(roots)) => {
                    // The dialog is modal over the window; it ends before the next event.
                    if let Some(picked) = pick_folder(&view.window) {
                        match validate_new_root(&roots, &picked) {
                            Ok(root) => {
                                let _ = view.core.send(CoreMsg::RootAdded(root));
                            }
                            Err(reason) => {
                                log(&format!("folder not added reason={reason:?}"));
                                let _ = view.core.send(CoreMsg::RootRefused(reason));
                            }
                        }
                    }
                    // Whatever the outcome, the core may accept the next request.
                    let _ = view.core.send(CoreMsg::PickerClosed);
                }
                Event::UserEvent(UserEvent::OpenLink(link)) => open_link(&link, &mut last_link),
                Event::UserEvent(UserEvent::OpenReleasePage(version)) => {
                    open_release_page(&version, &mut last_link);
                }
                Event::UserEvent(UserEvent::OpenThemesFolder) => {
                    open_themes_folder(&app_dir, &mut last_link);
                }
                Event::UserEvent(UserEvent::PickSoloist) => {
                    // Modal over the window, like the folder picker.
                    let picked = pick_soloist(&view.window);
                    let _ = view.core.send(CoreMsg::SoloistPicked(picked));
                }
                Event::UserEvent(UserEvent::OpenSoloistPage(page)) => {
                    open_soloist_page(page, &mut last_link);
                }
                Event::UserEvent(UserEvent::OpenSignIn(link)) => {
                    open_sign_in(&link, &mut last_link);
                }
                Event::UserEvent(UserEvent::SoundCloudSignIn(command)) => match command {
                    // The window may have closed while this was on its way: then there is nothing to raise.
                    SignInWindowCommand::Raise => {
                        if let Some(open) = &sc_sign_in {
                            open.window.focus();
                        }
                    }
                    SignInWindowCommand::Open(id) => {
                        match soundcloud_signin::SignInWindow::open(target, &app_dir) {
                            Ok(window) => sc_sign_in = Some(SoundCloudSignIn { id, window }),
                            Err(error) => {
                                let _ = soundcloud_signin::clear_profile_dir(&app_dir);
                                log(&format!(
                                    "soundcloud sign-in window unavailable reason={error:?}"
                                ));
                                let _ = view
                                    .core
                                    .send(CoreMsg::SoundCloudSignInClosed { id, failed: true });
                            }
                        }
                    }
                    SignInWindowCommand::Close => {
                        if let Some(open) = sc_sign_in.take() {
                            close_sign_in(open);
                        }
                        // An Uninstall may wait for this; it deletes the profile folder again and stops if it cannot.
                        let _ = view.core.send(CoreMsg::SoundCloudSignInCleared);
                    }
                },
                // The sign-in window and its popup take their own events, before the main window's arms below.
                Event::WindowEvent {
                    window_id,
                    ref event,
                    ..
                } if sc_sign_in
                    .as_ref()
                    .is_some_and(|open| open.window.owns(window_id)) =>
                {
                    let outcome = sc_sign_in
                        .as_mut()
                        .map(|open| open.window.window_event(target, window_id, event));
                    if outcome == Some(WindowOutcome::Cancelled)
                        && let Some(open) = sc_sign_in.take()
                    {
                        let id = open.id.clone();
                        close_sign_in(open);
                        let _ = view
                            .core
                            .send(CoreMsg::SoundCloudSignInClosed { id, failed: false });
                    }
                }
                // The Spotify sign-in popup takes its own events, before the main window's arms below.
                Event::WindowEvent {
                    window_id,
                    ref event,
                    ..
                } if sign_in_window
                    .as_ref()
                    .is_some_and(|opened| opened.owns_popup(window_id)) =>
                {
                    if let Some(opened) = &mut sign_in_window {
                        opened.popup_event(target, event);
                    }
                }
                Event::UserEvent(UserEvent::SignInWindow(window)) => {
                    match window {
                        Some(info) if sign_in_window.is_none() => {
                            if let Some(cleanup) = spotify_cleanup.take() {
                                let _ = cleanup.join();
                            }
                            // Spotify's login failed with "Something went wrong." in Banana's own window, while
                            // the same page works in a normal browser. So the waiting address opens in the system
                            // browser, the same path Open link uses, and Settings shows the address and code. Only an
                            // HTTPS Spotify address is opened on its own.
                            if spotify_signin::allowed_navigation(&info.url) {
                                open_sign_in(&info.url, &mut last_link);
                            } else {
                                log("spotify sign-in address refused");
                            }
                        }
                        Some(_) => {}
                        None => {
                            if let Some(opened) = sign_in_window.take()
                                && let Err(error) = opened.close_and_clear_profile()
                            {
                                log(&format!(
                                    "spotify sign-in profile cleanup failed kind={:?}",
                                    error.kind()
                                ));
                            }
                        }
                    }
                }
                Event::UserEvent(UserEvent::MediaKey(key)) => {
                    let action = view
                        .media
                        .as_mut()
                        .and_then(|media| media.on_key(key, elapsed_ms(clock)));
                    if let Some(action) = action {
                        view.run_action(action, ready, &mut hidden);
                    }
                }
                Event::WindowEvent {
                    window_id,
                    event: WindowEvent::Resized(size),
                    ..
                } if window_id == view.active_window().id() => {
                    view.resize(size);
                    view.follow_window(hidden);
                }
                Event::WindowEvent {
                    window_id,
                    event:
                        WindowEvent::ScaleFactorChanged {
                            scale_factor,
                            new_inner_size,
                        },
                    ..
                } if window_id == view.active_window().id() => {
                    app_icon::apply(view.active_window(), scale_factor, view.frame);
                    view.resize(*new_inner_size);
                }
                Event::WindowEvent {
                    window_id,
                    event: WindowEvent::Focused(true),
                    ..
                } if window_id == view.active_window().id() => {
                    if let Some(webview) = &view.webview {
                        let _ = webview.focus();
                    }
                }
                Event::WindowEvent {
                    window_id,
                    event: WindowEvent::CloseRequested,
                    ..
                } if sign_in_window
                    .as_ref()
                    .is_some_and(|opened| opened.window_id() == window_id) =>
                {
                    // Closing the window by hand cancels the waiting sign-in; the add-on drops its side on sign-out.
                    if let Some(opened) = sign_in_window.take()
                        && let Err(error) = opened.close_and_clear_profile()
                    {
                        log(&format!(
                            "spotify sign-in profile cleanup failed kind={:?}",
                            error.kind()
                        ));
                    }
                    let _ = view.core.send(CoreMsg::SignInWindowClosed);
                }
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    window_id,
                    ..
                } if closed_from_outside(
                    view.modes.is_mini(),
                    window_id == view.window.id(),
                    view.modes.mini().is_some_and(|mini| {
                        mini.id() == window_id && posted_close.take() == Some(mini.hwnd())
                    }),
                ) =>
                {
                    // Ends Banana whatever "Keep in tray" says; the mini window's place is saved on the way out.
                    let _ = view.core.window_closed();
                    let _ = view.core.quit();
                    *control_flow = ControlFlow::Exit;
                }
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    window_id,
                    ..
                } if window_id == view.active_window().id() => {
                    if view.modes.is_mini() {
                        view.apply_window_mode(
                            target,
                            WindowMode {
                                mini: false,
                                on_top: false,
                            },
                            !hidden,
                        );
                        if !view.modes.is_mini() {
                            view.request_page_window_mode(false);
                        }
                        return;
                    }
                    let _ = view.core.window_closed();
                    match close_action(view.tray.is_some(), keep_in_tray) {
                        CloseOutcome::HideToTray => {
                            hidden = true;
                            view.taskbar_controls.hidden();
                            view.mini_taskbar_controls.hidden();
                            view.active_window().set_visible(false);
                            view.set_page_visible(false);
                            view.tell_page_tray(true);
                        }
                        CloseOutcome::EndSession => {
                            let _ = view.core.quit();
                            *control_flow = ControlFlow::Exit;
                        }
                    }
                }
                // The one place for the last save. Tao sends this once on every way out: on a normal quit, and when
                // Windows signs out or an update closes Banana. Then tao ends the process right after this, so
                // nothing below `run_return` runs.
                Event::LoopDestroyed => {
                    if view.modes.is_mini() {
                        view.modes.remember();
                    }
                    // Before the window goes: Banana opened again from here on waits for this one to end.
                    guard.ending(&instance);
                    view.active_window().set_visible(false);
                    drop(view.tray.take());
                    if !core.save_and_stop(LAST_SAVE_LIMIT) {
                        log("the last save did not finish in time");
                    }
                    if leaving {
                        last_word_until = Instant::now() + LAST_WORD_LIMIT;
                    } else {
                        core.wait_told(LAST_WORD_LIMIT_WINDOWS);
                    }
                }
                _ => {}
            }
        });

        // A sign-in window still open at exit closes and takes its own profile folder with it.
        if let Some(open) = sc_sign_in.take() {
            close_sign_in(open);
        }
        if let Some(opened) = sign_in_window.take() {
            let _ = opened.close_and_clear_profile();
        }
        // Its song ends now, as the others do with the core thread.
        drop(soundcloud);
        let _ = worker.join();
        // Release native controls while the window exists, then the webview and
        // window, and the instance mutex last.
        drop(view.media.take());
        drop(view.tray.take());
        drop(view.taskbar.take());
        drop(view.mini_taskbar.take());
        drop(view.webview.take());
        drop(view);
        core.wait_told(last_word_until.saturating_duration_since(Instant::now()));
        drop(guard);

        if status == i32::from(EXIT_FATAL) {
            banana_win32::message_box(
                "Banana",
                "Banana stopped because its web view kept failing. Start Banana again.",
            );
        }
        Ok(u8::try_from(status).unwrap_or(1))
    }
}
