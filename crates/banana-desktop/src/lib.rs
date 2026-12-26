#[cfg(all(feature = "cdp-test", not(debug_assertions)))]
compile_error!("the cdp-test feature is only allowed in debug builds");

#[cfg(all(feature = "apple-dev", not(debug_assertions)))]
compile_error!("the apple-dev feature is only allowed in debug builds");

// The Apple module is reached only through `core_thread::apple_side` (and the token importer binary). Some of its parts are
// used only by tests or later work, so keep dead-code warnings quiet here.
/// The Banana account, only in builds with the `accounts` feature.
#[cfg(all(feature = "accounts", windows))]
pub mod account;
#[allow(dead_code)]
pub mod apple;

pub mod addons;
#[cfg(windows)]
pub mod app_icon;
pub mod art;
pub mod bridge;
pub mod config;
pub mod core_thread;
pub mod diag_log;
mod discord_rpc;
#[cfg(windows)]
mod folder_watch;
pub mod library_host;
pub mod library_worker;
#[cfg(feature = "listen-together")]
pub mod listen;
pub mod listener;
mod lyrics_index;
mod lyrics_worker;
#[cfg(any(windows, target_os = "macos"))]
pub mod media;
mod online_lyrics;
#[cfg(any(windows, target_os = "macos"))]
pub mod responses;
pub mod roots;
pub mod self_update;
pub mod shell;
#[cfg(windows)]
pub mod signin_window;
pub mod soloist;
pub mod soundcloud;
#[cfg(windows)]
pub mod soundcloud_signin;
#[cfg(windows)]
pub mod spotify_signin;
pub mod start_watch;
#[cfg(windows)]
pub mod startup;
#[cfg(windows)]
pub mod taskbar;
pub mod theme_gallery;
pub mod themes;
#[cfg(windows)]
pub mod tray;
pub mod update_check;
#[cfg(windows)]
pub mod window_mode;

#[cfg(test)]
mod art_tests;
#[cfg(test)]
mod asset_tests;
#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod roots_tests;
#[cfg(all(test, windows))]
mod startup_tests;
#[cfg(test)]
mod tests;
