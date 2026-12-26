# AGENTS.md

Banana is a Windows music player. A Rust desktop shell (tao and wry on WebView2) serves a build-free ES module UI from memory and plays local files natively. SoundCloud links play in an isolated widget window. Apple Music is on in every build and starts its helper when the helper is installed (see Traps).

Read this file first. Use the map to go straight to the file you need instead of searching the tree.

## Commands

Run these before you ask for a merge. CI runs the same set on `windows-latest`.

```
npm test                                   # UI, Apple helper and token server tests (Node 22.23.4, no packages to install)
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
git diff --check
```

- Focused Rust tests: `cargo test --locked -p <crate>`, or a module, for example `cargo test --locked -p banana-desktop --lib apple::worker::tests`.
- Run the app: `cargo run -p banana-desktop` (Windows only). `--bin banana-musickit-token` stores an Apple developer token from stdin.
- Helper tests on their own: `cd apps/apple-player && npm test`. The root `npm test` already includes them.
- One helper test, the Electron build check, is skipped when the castLabs Electron build is not downloaded. It shows as 1 skipped in both runs. That is expected.
- Toolchain: Rust 1.97.1 from `rust-toolchain.toml`, edition 2024.

## Map

```
crates/        Rust workspace (15 crates, listed below)
ui/            The page: index.html, js/, styles/, fonts/, img/. Served as is, no bundler
tests/ui/      Node tests for ui/js (node:test, a fake DOM in env.mjs)
apps/apple-player/   Hidden castLabs Electron helper that runs MusicKit JS, NDJSON over stdio (PROTOCOL.md)
apps/apple-token-server/  Cloudflare Worker that signs backup Apple tokens with the owner's key. Not part of the app
tools/windows/       package.ps1 builds the Windows installer (docs/windows-installer.md). It publishes nothing
tools/macos/         package.sh builds Banana.app for macOS (docs/macos-app.md). It publishes nothing
tools/fixtures/      make-fixtures.mjs writes the audio fixtures for banana-library tests
assets/brand/  Logo sources
docs/          Developer guides (architecture, ui, ipc, local-playback, apple-music, addons, windows-installer, macos-app), the product plan and the rights study
.github/       CI (ci.yml) and CodeQL (codeql.yml, codeql/codeql-config.yml)
```

### Crates

| Crate | What lives there |
|---|---|
| `banana-desktop` | The app binary. `main.rs` window and event loop, `bridge.rs` page messages in and the page liveness check, `diag_log.rs` the web view log file, `start_watch.rs` the start steps in that log and the question when no window comes, `core_thread.rs` the thread that owns the router, `config.rs` served files and CSP, `art.rs` the `/art/` route, `library_worker.rs` scanning and the local playback runtime, `soundcloud.rs` the widget window, `media.rs` Windows media controls, `tray.rs`, `taskbar.rs`, `themes.rs` reads the listener's color themes, `addons.rs` + `addons/` the add-on supervisor, its sandboxed launcher and the official add-on installer, `apple/` the Apple side |
| `banana-listen` | Listen together on one network, behind `banana-desktop`'s `listen-together` feature (in the installer's build since 0.2.0): the one-time code, SPAKE2 pairing and sealed frames (`crypt.rs`), the messages (`wire.rs`), discovery and the link threads (`net.rs`), clock offset and the guest's corrections (`clock.rs`), song matching. The desktop side is `banana-desktop/src/listen.rs` |
| `banana-addon` | Optional add-ons (docs/addons.md): `manifest.rs` checks, `discover.rs` finding them, `store.rs` which are on and their pinned hashes, `protocol.rs` the stdio frames, `track.rs` checking their tracks, `catalog.rs` the official add-ons and their signed release lists. No I/O beyond reading add-on folders |
| `banana-account` | A Banana account in the app, without I/O: when a play counts, what a song may tell the website, the outbox of plays and like changes, merging likes from both sides, and the `banana-music://song/{id}` link parser. Wired to nothing yet |
| `banana-host` | `Router`: decodes page messages, owns the session, returns outbound messages. No I/O. `local.rs` library queries, `apple.rs` + `apple/` the Apple route, `queue_art.rs` queue covers, `stream_fade.rs` the fade between Apple Music and SoundCloud songs |
| `banana-ipc` | The message format with the page. `bridge.js` is the script injected into the page, `lib.rs` inbound and outbound types and size limits |
| `banana-core` | Session, queue, history, shuffle, undo, player commands and reports, sound settings. `ids.rs`, `track.rs`, `account.rs`, `secret.rs` are frozen contracts |
| `banana-audio` | Native playback: Symphonia decode, Opus through libopus (`opus.rs`), cpal output, equalizer and limiter (`dsp.rs`), loudness, crossfade curve (`fade.rs`) |
| `banana-playback` | The `PlaybackEngine` trait the router drives, and a virtual-time fake engine for Demo mode and tests |
| `banana-library` | Bounded folder scanning, tags and covers (lofty), the library cache |
| `banana-api` | Apple catalog client traits and JSON parsing (`apple_json.rs` + `apple_json/`), SoundCloud oEmbed |
| `banana-apple` | Spawns and supervises the Apple helper, its protocol, cover downloads. Enabled by `APPLE_HOST_ENABLED` |
| `banana-auth` | Developer and user token separation, credential store |
| `banana-store` | Preferences, resume state, in-memory search index |
| `banana-os` | Media control, single instance and tray contracts, window themes, redacted diagnostics |
| `banana-win32` | The only crate with `unsafe`: message box, single-instance guard and activation, process spawning in a job object, the add-on AppContainer (`sandbox.rs`), Credential Manager, folder watch, WASAPI exclusive mode, names of the helpers in the Volume mixer (`audio_sessions.rs`), taskbar, start at sign in, window chrome, work area and the WebView2 process failure hook |

### UI (`ui/js`)

| Path | What lives there |
|---|---|
| `main.js` | Entry point, wires everything at load |
| `host.js`, `host/` | Talks to the shell through `window.banana`: commands out, snapshots in, browser preview without a host |
| `state.js`, `router.js` | Shared state and the view route |
| `views/` | One file per screen: home, library, album, artist, playlist, search, settings, sidebar, Apple pages |
| `player/` | Player bar, Now playing, mini and fullscreen players, sliders |
| `logic/` | Pure functions with no DOM: cleaning host data, search ranking, playlists, colors. Easiest place to test |
| `ui/` | Small DOM helpers: `dom.js`, menus, toasts, icons, `art.js` and `artRegistry.js` for covers, `titleAlign.js` lines big titles up with the text around them |
| `browse/` | Apple browse requests, responses and page updates |

Styles live in `ui/styles/`: `tokens.css` holds the design tokens, then one stylesheet per area. `ui/index.html` links each one and preloads every module.

Rust tests sit next to the code: `#[cfg(test)] mod tests` in the file, a `<name>_tests.rs` sibling, or `<name>/tests.rs` with modules by subject under `<name>/tests/`. UI tests are grouped by feature in `tests/ui/`, and `tests/ui/env.mjs` provides the browser stand-ins.

## How a click becomes sound

1. A view calls a command in `ui/js/host.js`, which calls `window.banana.<op>(payload)`.
2. `crates/banana-ipc/src/bridge.js` (injected at startup) posts `{v, id, sender, op, payload}` through `window.ipc.postMessage`.
3. `crates/banana-desktop/src/main.rs` receives it, `bridge.rs` checks size and rate, and hands it to the core thread (`core_thread.rs`).
4. `banana_host::Router::handle` decodes it with `banana-ipc` types and updates the `banana-core` session.
5. The router drives a `banana_playback::PlaybackEngine`. In Local mode that is `banana_audio::NativeEngine`, built by `native_engine` in `library_worker.rs`, which decodes and plays the file.
6. Reports come back through the router as outbound messages. The shell calls `window.__bananaReceive`, and `host.js` updates state and redraws the view.

## Rules

Always:
- Before you add or change anything in Settings, read [docs/settings-rules.md](docs/settings-rules.md) and follow it. Its checklist goes in the pull request.
- If a pull request adds, changes or removes something a listener can see or use, update [FEATURES.md](FEATURES.md) in that pull request. Keep entries alphabetical within each section. When an add-on release changes what listeners can do, update that add-on's subsection too. Skip this for fixes, refactors and tests that leave features unchanged.
- Keep moves and splits in commits of their own, apart from logic changes.
- Keep test counts from falling. A removed test needs a reason in the PR, such as its code being deleted.
- Before removing anything, show that nothing uses it: by name, through `UI_ASSETS`, behind a feature flag or in tests.
- Add a test with each behavior change in `tests/ui/` or next to the Rust code.

Ask first:
- Any change to the message format between `banana-ipc` and `ui/js/host.js`. Both sides must change in one PR.
- Any change to a file marked `FROZEN SHARED CONTRACT`.
- New dependencies, a new framework or a build step.
- Turning off the Apple gates.

Never:
- Commit secrets, tokens or local machine paths. The repository is public.
- Add AI or agent credit lines to commits, PR text or comments.
- Force push, bypass branch protection, or create releases or tags.
- Add inline scripts, inline styles, event handler attributes or remote URLs to the page. The CSP in `config.rs` blocks them and `asset_tests.rs` fails.
- Use `unsafe` outside `banana-win32`, or `println!`, `eprintln!` or `dbg!` (workspace lints). The few exceptions, such as `build.rs`, carry an explicit `#[allow]`.

## Traps

- **Two modes.** With no music folders the router runs in Demo mode: fixed demo data (`demo_library.rs`, mirrored from the page's fixture) and the fake engine. Local mode uses the scanned library and the native engine. Check which one a bug report is about.
- **Apple Music is on.** `APPLE_ROUTE_READY` in `crates/banana-desktop/src/core_thread.rs` and `APPLE_HOST_ENABLED` in `crates/banana-apple/src/lib.rs` are both `true` and must stay in sync. `banana-apple`'s `apple_host_is_on_and_references_stay_confined` test fails if anything outside `banana-desktop/src/apple` names the crate (besides the desktop Cargo dependency), or if anything besides the token importer and `core_thread.rs`'s single `apple::wiring::starter(` call reaches the Apple module. `#[allow(dead_code)]` on the desktop `apple` module hides code used only by tests or later work from the compiler, so check for callers by hand.
- **Every file in `ui/` is embedded.** `crates/banana-desktop/build.rs` builds `UI_ASSETS` from the folder. A file with an unknown extension fails the build.
- **Source checks read file text.** UI tests read `crates/banana-desktop/src/apple/worker.rs` for browse limits (`page_budget`, `extras_wait`, `load_more_cooldown`, page counts). `worker/tests/diagnostics.rs` lists every worker module for the Debug formatting scan, and a new file under `worker/` must be added there.
- **New bridge ops go in three places:** the `ops` list in `bridge.js`, `OpName` in `banana-ipc`, and the router.
- **Comments with work tags** such as `W2` or `W5-E` point to old planning items, not to anything in this repository.
- **SoundCloud** plays only behind `SOUNDCLOUD_ATTRIBUTION_READY`. The UI shows uploader and a non-clickable logo for every SoundCloud item, with the permalink in the right-click context menu, and tests pair the flag with that UI.
