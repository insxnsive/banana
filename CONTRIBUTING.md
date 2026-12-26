# Contributing to Banana

Banana is a Windows music player with a Rust desktop shell and a plain HTML, CSS and JavaScript interface. This page covers setup, building, the checks every change must pass and how pull requests work. For how the pieces fit together, read [docs/architecture.md](docs/architecture.md).

## Setup

Banana runs on Windows only. The code also builds on macOS, where the desktop binary exits with a message. CI runs on `windows-latest` and `macos-15`.

You need:

- **Rust** through [rustup](https://rustup.rs/) with the MSVC toolchain. `rust-toolchain.toml` pins Rust 1.97.1 with `clippy` and `rustfmt`, and rustup installs it on first use. The MSVC toolchain needs the Visual Studio C++ build tools and a Windows SDK, which also provides the resource compiler that embeds the app icons. Banana builds libopus with CMake. The C++ workload in the Visual Studio installer includes it. The build finds that copy by itself when the full Visual Studio is installed. With only the Build Tools, put `cmake.exe` on your `PATH`.
- **Node.js 22.** CI uses 22.23.4. The root `package.json` has no dependencies, so `npm test` works without an install.
- **The Microsoft Edge WebView2 runtime**, which the window uses to show the interface.

Apple Music uses the packaged helper when the [Windows installer](docs/windows-installer.md) put it next to Banana's program. Working on the helper, or running a debug build with the `apple-dev` feature, needs its own setup that downloads a pinned castLabs Electron build. See [docs/apple-music.md](docs/apple-music.md).

## Build and run

```
cargo run -p banana-desktop                      # debug build, starts Banana
cargo build -p banana-desktop --release          # target/release/banana.exe
```

The binary is called `banana`. A second binary, `banana-musickit-token`, stores an Apple Music developer token from stdin in Windows Credential Manager (`cargo run -p banana-desktop --bin banana-musickit-token`).

Banana keeps its settings and library files in `%LOCALAPPDATA%\Banana`. Without music folders it starts in Demo mode with built-in sample songs and a silent fake player. Add a folder in Settings to switch to your own files.

The interface in `ui/` has no build step. `crates/banana-desktop/build.rs` embeds every file under `ui/` into the binary, so a change to the interface needs a rebuild of the app to show up.

Banana refuses to start while any environment variable starting with `WEBVIEW2_` is set, and it names the variable in its error.

Two Cargo features exist for debug builds only, and a release build with either one fails to compile:

- `cdp-test` is for scripted runs of the real window. It allows `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` (for example a remote debugging port), `BANANA_DATA_DIR` for a separate data folder and `BANANA_TEST_PICK_FOLDER` to answer the folder picker. CI does not use it.
- `apple-dev` lets a debug build find a development copy of the Apple helper.

Three more are in every public build: the installer builds with `--features accounts,listen-together,listen-apple` (`tools/windows/package.ps1`). `accounts` is the Banana account with Friends, `listen-together` is Listen together, and `listen-apple` adds Apple Music songs to it. A plain `cargo build` leaves them out; add the same `--features` to try them.

## Tests and checks

CI runs these on every pull request. Run them before you ask for review:

```
npm test
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
git diff --check
```

- `npm test` runs the interface tests in `tests/ui/` and the Apple helper tests in `apps/apple-player/test/` with Node's built-in test runner. One helper test is skipped when the Electron build is not downloaded.
- To run one Rust crate or module: `cargo test --locked -p banana-host`, or `cargo test --locked -p banana-desktop --lib apple::worker::tests`.
- Workspace lints deny `dbg!`, `println!` and `eprintln!`. The few exceptions, such as `build.rs`, carry an explicit `#[allow]`. `unsafe` code is forbidden outside `banana-win32`.

Every behavior change comes with a test. Rust tests sit next to the code they test. A Rust test that needs Windows is marked `#[cfg_attr(not(windows), ignore = "the reason")]`, so the macOS job skips it. Interface tests import the page modules in Node with the browser stand-ins from `tests/ui/env.mjs`.

CI does not drive the native window or play through a real audio device, and nobody has run the Apple Music code against a live account. Try visual and audio changes in the running app.

## Pull requests

If a pull request adds, changes or removes something a listener can see or use, update [FEATURES.md](FEATURES.md) in that pull request. Keep entries alphabetical within each section. When an add-on release changes what listeners can do, update that add-on's subsection too. Skip this for fixes, refactors and tests that leave features unchanged.

1. Branch from the current `main`. Keep one concern per pull request.
2. Put file moves and splits in their own commits, apart from logic changes, so a reviewer can check the move separately.
3. Write commit subjects as a plain sentence in the imperative, for example "Move the Apple engine tests into modules by subject". Use the body to say why.
4. Open the pull request with what changed, why, and which checks you ran. Say what you could not test.
5. A pull request merges after a review approves its latest commit and CI passes. The branch must be up to date with `main`, so expect to merge `main` into it before the merge.

Do not force push a branch under review. Do not commit secrets, tokens or paths from your own machine: the repository is public.

Ask before you change the message format between the page and the app (see [docs/ipc.md](docs/ipc.md)), a file marked `FROZEN SHARED CONTRACT`, or the Apple gates, and before you add a dependency or a build step.

## Where things live

| Path | Contents |
|---|---|
| `crates/` | The Rust workspace: the desktop app, the router, playback, the library scanner and their contracts |
| `ui/` | The interface: `index.html`, `js/`, `styles/`, fonts and images |
| `tests/ui/` | Interface tests |
| `apps/apple-player/` | The Apple Music helper |
| `tools/windows/` | The script that builds the Windows installer |
| `tools/fixtures/` | The script that writes audio fixtures for the library tests |
| `docs/` | These developer docs, the product plan and the rights study |

[AGENTS.md](AGENTS.md) has a file-by-file map for each crate and interface folder. The guides in `docs/`:

- [Architecture](docs/architecture.md): the crates, the interface, the router and how they talk
- [Interface](docs/ui.md): the page's modules, styles and tests
- [Messages between the page and the app](docs/ipc.md)
- [Local playback](docs/local-playback.md): scanning, the audio engine and sound settings
- [Apple Music](docs/apple-music.md): the helper, the gates and covers
- [Windows installer](docs/windows-installer.md): building, signing and testing it
