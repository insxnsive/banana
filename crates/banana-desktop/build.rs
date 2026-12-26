//! Build script for the desktop shell.
//!
//! 1. Writes the compile-time table of every UI file the window serves
//!    (`UI_ASSETS`, included by `src/config.rs`). Each body is an
//!    `include_bytes!`, so nothing is read from disk at runtime.
//! 2. Copies in the list of the packaged Apple helper's files (`src/apple/locate.rs`),
//!    or an empty one when this build is not for packaging.
//! 3. On Windows, embeds the icons into the executable. `banana.rc` assigns
//!    ordinals 1 and 2 to the app icons and 101 through 109 to the thumbnail controls.
//!    The name and version that Windows shows for the file come from the package version.
// A build script talks to Cargo through stdout, so the print lint does not apply.
#![allow(clippy::print_stdout)]

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// The UI folder, relative to this crate.
const UI_DIR: &str = "../../ui";
/// Every served URL starts with this. The document root is exactly `{URL_ORIGIN}/`.
const URL_ORIGIN: &str = "banana://localhost";
/// The only file served at `/`. It is never served under its own name.
const ROOT_FILE: &str = "index.html";

/// The file types the window serves, by exact lowercase extension. An unknown
/// extension fails the build instead of shipping a file without a known type.
const MIME_TYPES: &[(&str, &str)] = &[
    ("html", "text/html; charset=utf-8"),
    ("js", "text/javascript; charset=utf-8"),
    ("css", "text/css; charset=utf-8"),
    ("woff2", "font/woff2"),
    ("svg", "image/svg+xml"),
    ("png", "image/png"),
];

/// Files that live in `ui/` but are deliberately not served: the font license
/// texts that sit next to the fonts. Anything else in `ui/` is served or fails the build.
const NOT_SERVED: &[&str] = &["fonts/OFL-Inter.txt", "fonts/OFL-SpaceGrotesk.txt"];

fn main() {
    ui_assets();
    apple_helper_files();
    #[cfg(windows)]
    windows_icons();
    #[cfg(windows)]
    windows_version();
}

/// Set by `tools/windows/package.ps1` to the list of the helper's files it is about to package.
const HELPER_FILES_ENV: &str = "BANANA_APPLE_HELPER_FILES";

fn apple_helper_files() {
    println!("cargo:rerun-if-env-changed={HELPER_FILES_ENV}");
    let list = std::env::var_os(HELPER_FILES_ENV).map_or_else(String::new, |path| {
        let path = PathBuf::from(path);
        println!("cargo:rerun-if-changed={}", path.display());
        let list = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("banana-desktop: cannot read {}: {e}", path.display()));
        assert!(
            !list.trim().is_empty(),
            "banana-desktop: {HELPER_FILES_ENV} names an empty list"
        );
        list
    });
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    fs::write(out_dir.join("apple_helper_files.txt"), list).expect("write the helper file list");
}

/// A path component of a served file: ASCII letters, digits, `.`, `_` and `-`,
/// starting with a letter, digit or `_`, with no `..` and no trailing dot. This
/// keeps every URL free of anything that needs escaping or could be normalised.
fn valid_component(name: &str) -> bool {
    let mut chars = name.chars();
    let starts_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    starts_ok
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        && !name.contains("..")
        && !name.ends_with('.')
}

/// Collects the relative, `/`-separated path of every file under `dir`.
fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("banana-desktop: cannot read {}: {e}", dir.display()))
        .map(|entry| entry.expect("banana-desktop: cannot read a ui/ entry"))
        .collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        assert!(
            valid_component(&name),
            "banana-desktop: ui/{rel} has a name the asset table refuses. Use ASCII letters, digits, '.', '_' and '-', starting with a letter or digit, with no '..'.",
        );
        let kind = entry
            .file_type()
            .unwrap_or_else(|e| panic!("banana-desktop: cannot stat ui/{rel}: {e}"));
        assert!(
            !kind.is_symlink(),
            "banana-desktop: ui/{rel} is a symlink or junction; the asset table only embeds real files.",
        );
        if kind.is_dir() {
            walk(&entry.path(), &rel, out);
        } else {
            assert!(kind.is_file(), "banana-desktop: ui/{rel} is not a file");
            out.push(rel);
        }
    }
}

fn mime_for(rel: &str) -> &'static str {
    let ext = rel.rsplit_once('.').map(|(_, ext)| ext).unwrap_or_default();
    MIME_TYPES
        .iter()
        .find(|(known, _)| *known == ext)
        .map(|(_, mime)| *mime)
        .unwrap_or_else(|| {
            panic!(
                "banana-desktop: ui/{rel} has no known type. Served types: {}. Add the file to NOT_SERVED in build.rs only if it must stay out of the window.",
                MIME_TYPES
                    .iter()
                    .map(|(ext, _)| *ext)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
}

fn ui_assets() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={UI_DIR}");

    let ui = Path::new(UI_DIR);
    let mut files = Vec::new();
    walk(ui, "", &mut files);
    for rel in &files {
        println!("cargo:rerun-if-changed={UI_DIR}/{rel}");
    }
    assert!(
        files.iter().any(|f| f == ROOT_FILE),
        "banana-desktop: ui/{ROOT_FILE} is missing. It is the page the window opens at {URL_ORIGIN}/.",
    );
    let mut lowered: Vec<String> = files.iter().map(|f| f.to_ascii_lowercase()).collect();
    lowered.sort();
    assert!(
        lowered.windows(2).all(|w| w[0] != w[1]),
        "banana-desktop: two files in ui/ differ only by case",
    );

    // (url, relative file, mime), sorted by url so the table is stable.
    let mut table: Vec<(String, String, &'static str)> = files
        .iter()
        .filter(|rel| !NOT_SERVED.contains(&rel.as_str()))
        .map(|rel| {
            let url = if rel == ROOT_FILE {
                format!("{URL_ORIGIN}/")
            } else {
                format!("{URL_ORIGIN}/{rel}")
            };
            (url, rel.clone(), mime_for(rel))
        })
        .collect();
    table.sort();
    for skipped in NOT_SERVED {
        assert!(
            files.iter().any(|f| f == skipped),
            "banana-desktop: NOT_SERVED lists ui/{skipped}, which does not exist. Remove it from build.rs.",
        );
    }

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    let root = fs::read_to_string(Path::new(UI_DIR).join(ROOT_FILE)).expect("read UI index");
    let marker = "data-app-version=\"\"";
    assert_eq!(
        root.matches(marker).count(),
        1,
        "UI version slot must appear once"
    );
    let version = env!("CARGO_PKG_VERSION");
    let index = root.replace(marker, &format!("data-app-version=\"{version}\""));
    fs::write(out_dir.join(ROOT_FILE), index).expect("write UI index with package version");

    let mut code = String::from(
        "// Generated by build.rs from the files in ui/. Do not edit.\n\
         /// Every file the window serves: URL, `Content-Type`, body. Sorted by URL.\n\
         pub const UI_ASSETS: &[UiAsset] = &[\n",
    );
    for (url, rel, mime) in &table {
        if rel == ROOT_FILE {
            writeln!(
                code,
                "    (\"{url}\", \"{mime}\", include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{ROOT_FILE}\"))),"
            )
            .expect("writing to a String cannot fail");
            continue;
        }
        writeln!(
            code,
            "    (\"{url}\", \"{mime}\", include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/{UI_DIR}/{rel}\"))),"
        )
        .expect("writing to a String cannot fail");
    }
    code.push_str("];\n");

    let out = out_dir.join("ui_assets.rs");
    fs::write(&out, code)
        .unwrap_or_else(|e| panic!("banana-desktop: cannot write {}: {e}", out.display()));
}

#[cfg(windows)]
const ICONS: [&str; 12] = [
    "../../assets/brand/app-icons/windows/icon-yellow.ico",
    "../../assets/brand/app-icons/windows/icon-dark.ico",
    "../../assets/brand/seasonal/christmas-ice/app-icons/windows/icon-frozen-app.ico",
    "../../assets/brand/app-icons/windows/taskbar-previous.ico",
    "../../assets/brand/app-icons/windows/taskbar-play.ico",
    "../../assets/brand/app-icons/windows/taskbar-pause.ico",
    "../../assets/brand/app-icons/windows/taskbar-next.ico",
    "../../assets/brand/app-icons/windows/taskbar-shuffle.ico",
    "../../assets/brand/app-icons/windows/taskbar-shuffle-on.ico",
    "../../assets/brand/app-icons/windows/taskbar-repeat.ico",
    "../../assets/brand/app-icons/windows/taskbar-repeat-all.ico",
    "../../assets/brand/app-icons/windows/taskbar-repeat-one.ico",
];

#[cfg(windows)]
fn windows_icons() {
    println!("cargo:rerun-if-changed=banana.rc");
    println!("cargo:rerun-if-changed=banana.manifest");
    for icon in ICONS {
        println!("cargo:rerun-if-changed={icon}");
        assert!(
            Path::new(icon).is_file(),
            "banana-desktop: the icon file {icon} is missing. banana.rc needs it to embed the app icon.",
        );
    }
    embed_resource::compile("banana.rc", embed_resource::NONE)
        .manifest_required()
        .expect("banana-desktop: could not compile banana.rc into the executable");
}

/// What Windows shows in the file's properties, Task Manager and the installed apps list.
#[cfg(windows)]
fn windows_version() {
    let part = |name: &str| std::env::var(name).expect("set by Cargo");
    let version = part("CARGO_PKG_VERSION");
    let numbers = format!(
        "{},{},{},0",
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH")
    );
    let text = format!(
        r#"1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Banana Music"
      VALUE "FileDescription", "Banana"
      VALUE "FileVersion", "{version}"
      VALUE "ProductName", "Banana"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let file = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"))
        .join("banana_version.rc");
    fs::write(&file, text).expect("write the version resource");
    embed_resource::compile(&file, embed_resource::NONE)
        .manifest_required()
        .expect("banana-desktop: could not compile the version resource");
}
