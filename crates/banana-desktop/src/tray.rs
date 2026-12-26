//! System tray icon and menu (tray-icon 0.28.0, muda 0.22.2).
//!
//! The menu comes from `banana_os::TRAY_MENU_ITEMS`, so ids, labels and order
//! have one source. Events map back through `banana_os::tray_menu_id_to_action`.
//!
//! Integration surface for `main.rs`:
//!
//! 1. Call [`Tray::new`] once on the main thread, after the window exists and
//!    while the tao event loop is about to run. The tray window needs this
//!    thread's message loop.
//! 2. Keep the returned [`Tray`] alive for the whole run. Dropping it removes
//!    the icon.
//! 3. `dispatch` runs on the main thread, inside the window procedure of the
//!    tray's hidden window, so it must be cheap and must not block. Forward
//!    the action through the event loop proxy, and ignore the send result.
//!    The closure must never panic.
//! 4. [`Tray`] is not `Send` (it holds an `Rc`), so it lives on the main thread
//!    for its whole life and must not be moved into the core thread or the
//!    bridge. The only thing that leaves the main thread is the proxy.
//!
//! Failure policy: a tray failure is non-fatal. If [`Tray::new`] returns an
//! error, log the error text by name (no secrets are involved), continue
//! without a tray icon and keep the window usable. There is no tray exit code.
//!
//! `MenuEvent::set_event_handler` replaces any earlier handler. The
//! `TrayIconEvent::set_event_handler` slot is a `OnceLock`: only the first
//! call in a process takes effect, so a second `Tray::new` keeps the first
//! tray handler and its dispatch closure.

use banana_core::session::QueueSnapshot;
use banana_os::{TRAY_MENU_ITEMS, TrayAction, tray_menu_id_to_action};
use std::sync::Arc;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::shell::{APP_ICON_ORDINAL, CHRISTMAS_ICON_ORDINAL, TRAY_ICON_ORDINAL};

const ICON_SIZE: u32 = 32;
/// The tray cut of the brand icon is drawn for 16 px.
const TRAY_ICON_PX: u32 = 16;
const TOOLTIP: &str = "Banana";
/// Menu id of the Now Playing line. No action maps to it, and the item is disabled, so a click does nothing.
const NOW_PLAYING_ID: &str = "now_playing";
/// The longest Now Playing line, in characters, before it is cut with "...".
const NOW_PLAYING_MAX_CHARS: usize = 96;

/// The tray icon. Keeps the native icon alive until it is dropped.
pub struct Tray {
    icon: TrayIcon,
    playback: TrayPlayback,
    /// The Christmas theme is on: its icon stands in for both of the others.
    christmas: bool,
    menu: Menu,
    now_playing: MenuItem,
    now_playing_rule: PredefinedMenuItem,
    now_playing_state: NowPlayingLine,
}

impl std::fmt::Debug for Tray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tray").finish_non_exhaustive()
    }
}

impl Tray {
    /// Registers the event handlers, then builds the icon with its menu.
    /// Left clicks on the icon map to [`TrayAction::ShowWindow`]. The menu opens
    /// on right click. An `Err` is non-fatal for the app: log it and run without
    /// a tray icon (see the module docs).
    pub fn new(
        dispatch: impl Fn(TrayAction) + Send + Sync + 'static,
        christmas: bool,
    ) -> Result<Self, String> {
        let dispatch = Arc::new(dispatch);

        let menu_dispatch = Arc::clone(&dispatch);
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some(action) = tray_menu_id_to_action(event.id.as_ref()) {
                menu_dispatch(action);
            }
        })));
        let click_dispatch = Arc::clone(&dispatch);
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let Some(action) = tray_event_to_action(&event) {
                click_dispatch(action);
            }
        }));

        let menu = Menu::new();
        for (id, label) in menu_entries() {
            menu.append(&MenuItem::with_id(id, label, true, None))
                .map_err(|_| "Banana could not build its tray menu.".to_owned())?;
        }
        let icon = tray_icon_image(false, christmas)?;
        // The menu handle is shared (muda keeps it behind an Rc), so this clone edits the menu the tray shows.
        let shown_menu = menu.clone();
        let tray = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip(TOOLTIP)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|_| "Banana could not create its tray icon.".to_owned())?;
        Ok(Self {
            icon: tray,
            playback: TrayPlayback::default(),
            christmas,
            menu: shown_menu,
            now_playing: MenuItem::with_id(NOW_PLAYING_ID, "", false, None),
            now_playing_rule: PredefinedMenuItem::separator(),
            now_playing_state: NowPlayingLine::default(),
        })
    }

    /// Follows playback: the icon turns yellow while music plays, and the menu opens with "Now Playing: Artist - Title"
    /// while a song plays. Each part retries on the next snapshot when it fails. The error is a fixed name for the log,
    /// never track data.
    pub fn on_snapshot(&mut self, snapshot: &QueueSnapshot) -> Result<(), &'static str> {
        let christmas = self.christmas;
        let icon = self.playback.apply(snapshot, |playing| {
            let image = tray_icon_image(playing, christmas).map_err(|_| "tray icon image")?;
            self.icon
                .set_icon(Some(image))
                .map_err(|_| "TrayIcon::set_icon")
        });
        let (menu, item, rule) = (&self.menu, &self.now_playing, &self.now_playing_rule);
        let line =
            self.now_playing_state
                .apply(now_playing_label(snapshot), |change| match change {
                    LineChange::Show(text) => {
                        item.set_text(text);
                        // Take out whatever a half-done earlier change left, so the pair is never added twice.
                        remove_present(menu, &[item, rule])?;
                        menu.prepend_items(&[item, rule])
                            .map_err(|_| "tray menu now playing")
                    }
                    LineChange::Retitle(text) => {
                        item.set_text(text);
                        Ok(())
                    }
                    LineChange::Hide => remove_present(menu, &[item, rule]),
                });
        icon.and(line)
    }

    /// Puts the Christmas icon in the tray, or the usual ones back, when the theme changes.
    pub fn set_christmas(&mut self, on: bool) -> Result<(), &'static str> {
        if self.christmas == on {
            return Ok(());
        }
        let image = tray_icon_image(self.playback.0, on).map_err(|_| "tray icon image")?;
        self.icon
            .set_icon(Some(image))
            .map_err(|_| "TrayIcon::set_icon")?;
        self.christmas = on;
        Ok(())
    }
}

/// Removes each of `items` that is in `menu`. An item that is already gone is not an error, so a removal that
/// stopped halfway finishes on the next try.
fn remove_present(
    menu: &Menu,
    items: &[&dyn tray_icon::menu::IsMenuItem],
) -> Result<(), &'static str> {
    for item in items {
        let id = item.id();
        if menu.items().iter().any(|present| present.id() == id) {
            menu.remove(*item).map_err(|_| "tray menu now playing")?;
        }
    }
    Ok(())
}

/// What the Now Playing line must do to match the latest snapshot.
#[derive(Debug, PartialEq, Eq)]
enum LineChange<'a> {
    /// Put the line (and its separator) at the top of the menu with this text.
    Show(&'a str),
    /// The line is shown: change its text.
    Retitle(&'a str),
    /// Take the line and its separator out of the menu.
    Hide,
}

/// The Now Playing text the menu shows, or None when the line is not in the menu.
#[derive(Debug, Default)]
struct NowPlayingLine(Option<String>);

impl NowPlayingLine {
    /// Brings the menu to `wanted` with at most one change. The state moves only when the change worked, so a failure
    /// is tried again on the next snapshot.
    fn apply<E>(
        &mut self,
        wanted: Option<String>,
        change: impl FnOnce(LineChange<'_>) -> Result<(), E>,
    ) -> Result<(), E> {
        match (&self.0, &wanted) {
            (None, None) => return Ok(()),
            (Some(shown), Some(text)) if shown == text => return Ok(()),
            (None, Some(text)) => change(LineChange::Show(text))?,
            (Some(_), Some(text)) => change(LineChange::Retitle(text))?,
            (Some(_), None) => change(LineChange::Hide)?,
        }
        self.0 = wanted;
        Ok(())
    }
}

/// "Now Playing: Artist - Title" while a song is confirmed playing, the same moment the tray icon turns yellow;
/// None while paused, stopped, starting, locked or empty. Line breaks, tabs and other control characters become
/// spaces, so the menu shows one line, and `&` is doubled because Windows menus treat a single one as a shortcut
/// marker.
fn now_playing_label(snapshot: &QueueSnapshot) -> Option<String> {
    let QueueSnapshot::Open {
        current: Some(current),
        playing: true,
        play_pending: false,
        ..
    } = snapshot
    else {
        return None;
    };
    let track = &current.entry.track;
    let title = one_line(track.title.as_str());
    let artist = one_line(track.artist.as_str());
    let song = match (artist.is_empty(), title.is_empty()) {
        (_, true) => return None,
        (true, false) => title,
        (false, false) => format!("{artist} - {title}"),
    };
    let mut line = format!("Now Playing: {song}");
    if line.chars().count() > NOW_PLAYING_MAX_CHARS {
        line = line
            .chars()
            .take(NOW_PLAYING_MAX_CHARS - 3)
            .collect::<String>();
        line = line.trim_end().to_owned() + "...";
    }
    Some(line.replace('&', "&&"))
}

/// Collapses every run of whitespace or control characters to one space and trims the ends.
fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Default)]
struct TrayPlayback(bool);

impl TrayPlayback {
    fn apply<E>(
        &mut self,
        snapshot: &QueueSnapshot,
        set_icon: impl FnOnce(bool) -> Result<(), E>,
    ) -> Result<(), E> {
        let playing = matches!(
            snapshot,
            QueueSnapshot::Open {
                current: Some(_),
                playing: true,
                play_pending: false,
                ..
            }
        );
        if self.0 != playing {
            set_icon(playing)?;
            self.0 = playing;
        }
        Ok(())
    }
}

fn icon_ordinal(playing: bool, christmas: bool) -> u16 {
    if christmas {
        CHRISTMAS_ICON_ORDINAL
    } else if playing {
        APP_ICON_ORDINAL
    } else {
        TRAY_ICON_ORDINAL
    }
}

fn tray_icon_image(playing: bool, christmas: bool) -> Result<Icon, String> {
    Icon::from_resource(
        icon_ordinal(playing, christmas),
        Some((TRAY_ICON_PX, TRAY_ICON_PX)),
    )
    .or_else(|_| {
        let mut pixels = icon_rgba();
        if !playing {
            for pixel in pixels.chunks_exact_mut(4).filter(|pixel| pixel[3] != 0) {
                let shade = if pixel[0] == 250 { 45 } else { 16 };
                pixel[..3].fill(shade);
            }
        }
        Icon::from_rgba(pixels, ICON_SIZE, ICON_SIZE)
            .map_err(|_| "Banana could not build its tray icon.".to_owned())
    })
}

/// Menu entries as (id, label), in display order.
pub fn menu_entries() -> impl Iterator<Item = (&'static str, &'static str)> {
    TRAY_MENU_ITEMS.iter().map(|(id, label, _)| (*id, *label))
}

/// A left button release on the icon shows the window. Everything else is ignored.
pub fn tray_event_to_action(event: &TrayIconEvent) -> Option<TrayAction> {
    match event {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } => Some(TrayAction::ShowWindow),
        _ => None,
    }
}

/// 32x32 RGBA pixels: a yellow disc with a dark center, transparent outside.
pub fn icon_rgba() -> Vec<u8> {
    const YELLOW: [u8; 4] = [250, 204, 21, 255];
    const BROWN: [u8; 4] = [120, 80, 10, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    let mut rgba = Vec::with_capacity((ICON_SIZE * ICON_SIZE * 4) as usize);
    let size = ICON_SIZE as i32;
    for y in 0..size {
        for x in 0..size {
            // Pixel centers against the middle of the grid, in half pixels squared.
            let dx = 2 * x + 1 - size;
            let dy = 2 * y + 1 - size;
            let distance = dx * dx + dy * dy;
            let pixel = if distance <= 30 * 30 {
                if distance <= 12 * 12 { BROWN } else { YELLOW }
            } else {
                CLEAR
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;
    use tray_icon::Rect;
    use tray_icon::TrayIconId;
    use tray_icon::dpi::PhysicalPosition;

    fn song(playing: bool, artist: &str, title: &str) -> QueueSnapshot {
        use banana_core::track::PlainText;
        let mut snapshot = crate::shell::tests::open(playing, 0);
        let QueueSnapshot::Open {
            current: Some(current),
            ..
        } = &mut snapshot
        else {
            unreachable!();
        };
        current.entry.track.artist = PlainText::sanitize(artist);
        current.entry.track.title = PlainText::sanitize(title);
        snapshot
    }

    #[test]
    fn now_playing_line_reads_artist_dash_title_only_while_a_song_plays() {
        assert_eq!(
            now_playing_label(&song(true, "Loathe", "Is It Really You?")).as_deref(),
            Some("Now Playing: Loathe - Is It Really You?")
        );
        // Paused, starting (Apple pending), stopped, locked: no line.
        assert_eq!(
            now_playing_label(&song(false, "Loathe", "Is It Really You?")),
            None
        );
        let mut pending = song(false, "Loathe", "Is It Really You?");
        let QueueSnapshot::Open { play_pending, .. } = &mut pending else {
            unreachable!();
        };
        *play_pending = true;
        assert_eq!(now_playing_label(&pending), None);
        let mut empty = song(true, "Loathe", "Is It Really You?");
        let QueueSnapshot::Open { current, .. } = &mut empty else {
            unreachable!();
        };
        *current = None;
        assert_eq!(now_playing_label(&empty), None);
        assert_eq!(now_playing_label(&QueueSnapshot::Locked { rev: 4 }), None);
    }

    #[test]
    fn now_playing_line_is_one_safe_menu_line() {
        // Line and paragraph separators (which track text keeps) and runs of spaces collapse to one space.
        assert_eq!(
            now_playing_label(&song(
                true,
                "North\u{2028}Hall",
                "Blue   Hour \u{2029}  (Live)"
            ))
            .as_deref(),
            Some("Now Playing: North Hall - Blue Hour (Live)")
        );
        assert_eq!(one_line(" a\r\n\tb\u{0085}c  "), "a b c");
        // A single & would underline the next letter in a Windows menu.
        assert_eq!(
            now_playing_label(&song(true, "Simon & Garfunkel", "Me & You")).as_deref(),
            Some("Now Playing: Simon && Garfunkel - Me && You")
        );
        // No artist: the title alone. No title: no line.
        assert_eq!(
            now_playing_label(&song(true, "", "Untitled")).as_deref(),
            Some("Now Playing: Untitled")
        );
        assert_eq!(now_playing_label(&song(true, "Someone", "")), None);
        // A long line is cut on a character boundary and marked.
        let long = now_playing_label(&song(true, "Artist", &"\u{00e9}".repeat(300))).unwrap();
        assert!(long.ends_with("..."), "{long}");
        assert!(long.chars().count() <= NOW_PLAYING_MAX_CHARS, "{long}");
        assert!(long.starts_with("Now Playing: Artist - \u{00e9}"));
    }

    #[test]
    fn now_playing_menu_changes_only_when_the_line_changes_and_retries_failures() {
        let mut line = NowPlayingLine::default();
        let mut log = Vec::new();
        let mut step = |line: &mut NowPlayingLine, wanted: Option<&str>, fail: bool| {
            line.apply(wanted.map(str::to_owned), |change| {
                log.push(format!("{change:?}"));
                if fail { Err("menu") } else { Ok(()) }
            })
        };
        step(&mut line, None, false).unwrap();
        step(&mut line, Some("Now Playing: A - One"), false).unwrap();
        step(&mut line, Some("Now Playing: A - One"), false).unwrap();
        step(&mut line, Some("Now Playing: B - Two"), false).unwrap();
        // A failed hide keeps the line shown and is tried again.
        assert_eq!(step(&mut line, None, true), Err("menu"));
        step(&mut line, None, false).unwrap();
        step(&mut line, None, false).unwrap();
        // A failed show is tried again as a show, never as a retitle.
        assert_eq!(
            step(&mut line, Some("Now Playing: C - Three"), true),
            Err("menu")
        );
        step(&mut line, Some("Now Playing: C - Three"), false).unwrap();
        assert_eq!(
            log,
            [
                r#"Show("Now Playing: A - One")"#,
                r#"Retitle("Now Playing: B - Two")"#,
                "Hide",
                "Hide",
                r#"Show("Now Playing: C - Three")"#,
                r#"Show("Now Playing: C - Three")"#,
            ]
        );
    }

    #[test]
    fn now_playing_item_maps_to_no_action() {
        assert_eq!(tray_menu_id_to_action(NOW_PLAYING_ID), None);
        assert!(menu_entries().all(|(id, _)| id != NOW_PLAYING_ID));
    }

    #[test]
    fn tray_keeps_the_dark_icon_until_playback_is_confirmed_and_dedupes_updates() {
        use crate::shell::tests::open;

        assert_eq!(
            (icon_ordinal(false, false), icon_ordinal(true, false)),
            (2, 1)
        );
        assert_eq!(
            (icon_ordinal(false, true), icon_ordinal(true, true)),
            (3, 3)
        );
        let mut playback = TrayPlayback::default();
        let mut transition = |snapshot: &QueueSnapshot| {
            let mut update = None;
            playback
                .apply(snapshot, |playing| {
                    update = Some(playing);
                    Ok::<_, ()>(())
                })
                .unwrap();
            update
        };
        let mut pending = open(false, 0);
        let QueueSnapshot::Open { play_pending, .. } = &mut pending else {
            unreachable!();
        };
        *play_pending = true;
        assert_eq!(transition(&pending), None);
        assert_eq!(transition(&open(true, 0)), Some(true));
        assert_eq!(transition(&open(true, 120)), None);
        assert_eq!(transition(&open(false, 120)), Some(false));
        assert_eq!(transition(&QueueSnapshot::Locked { rev: 2 }), None);
        assert_eq!(transition(&open(true, 0)), Some(true));
        let mut empty = open(false, 0);
        let QueueSnapshot::Open { current, .. } = &mut empty else {
            unreachable!();
        };
        *current = None;
        assert_eq!(transition(&empty), Some(false));
        assert_eq!(transition(&empty), None);
        assert_eq!(transition(&open(true, 0)), Some(true));
        assert_eq!(transition(&QueueSnapshot::Locked { rev: 3 }), Some(false));
    }

    #[test]
    fn failed_tray_icon_updates_are_retried_on_the_next_snapshot() {
        use crate::shell::tests::open;

        let mut playback = TrayPlayback::default();
        let snapshot = open(true, 0);
        assert_eq!(
            playback.apply(&snapshot, |_| Err("tray unavailable")),
            Err("tray unavailable")
        );
        let mut attempted = None;
        playback
            .apply(&snapshot, |playing| {
                attempted = Some(playing);
                Ok::<_, ()>(())
            })
            .unwrap();
        assert_eq!(attempted, Some(true));
        playback
            .apply(&snapshot, |_| -> Result<(), ()> {
                panic!("already updated")
            })
            .unwrap();
    }

    fn click(button: MouseButton, button_state: MouseButtonState) -> TrayIconEvent {
        TrayIconEvent::Click {
            id: TrayIconId::new("banana"),
            position: PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
            button,
            button_state,
        }
    }

    #[test]
    fn t_menu_entries_follow_the_contract_order_and_map_back() {
        let entries: Vec<_> = menu_entries().collect();
        assert_eq!(
            entries,
            [
                ("show", "Show"),
                ("play_pause", "Play/Pause"),
                ("next", "Next"),
                ("previous", "Previous"),
                ("quit", "Quit"),
            ]
        );
        let actions: Vec<_> = entries
            .iter()
            .map(|(id, _)| tray_menu_id_to_action(id))
            .collect();
        assert_eq!(
            actions,
            [
                Some(TrayAction::ShowWindow),
                Some(TrayAction::PlayPause),
                Some(TrayAction::Next),
                Some(TrayAction::Previous),
                Some(TrayAction::Quit),
            ]
        );
        assert_eq!(tray_menu_id_to_action("unknown"), None);
        assert_eq!(tray_menu_id_to_action(""), None);
    }

    #[test]
    fn t_left_button_release_shows_the_window_and_other_clicks_do_nothing() {
        assert_eq!(
            tray_event_to_action(&click(MouseButton::Left, MouseButtonState::Up)),
            Some(TrayAction::ShowWindow)
        );
        for (button, state) in [
            (MouseButton::Left, MouseButtonState::Down),
            (MouseButton::Right, MouseButtonState::Up),
            (MouseButton::Middle, MouseButtonState::Up),
        ] {
            assert_eq!(tray_event_to_action(&click(button, state)), None);
        }
        let hover = TrayIconEvent::Enter {
            id: TrayIconId::new("banana"),
            position: PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
        };
        assert_eq!(tray_event_to_action(&hover), None);
    }

    #[test]
    fn t_icon_buffer_is_a_valid_two_tone_32x32_rgba_image() {
        let rgba = icon_rgba();
        assert_eq!(rgba.len(), 32 * 32 * 4);
        let pixel = |x: usize, y: usize| &rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(pixel(0, 0)[3], 0, "corner is transparent");
        assert_eq!(pixel(16, 16)[3], 255, "center is opaque");
        assert_ne!(
            pixel(16, 16),
            pixel(16, 3),
            "center and rim differ in color"
        );
        assert_eq!(pixel(16, 3)[3], 255, "rim is opaque");
        Icon::from_rgba(rgba, 32, 32).expect("tray-icon accepts the buffer");
    }
}
