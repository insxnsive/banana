use banana_apple::integrity::{HelperFiles, PROGRAM};
use banana_apple::process::SpawnSpec;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// The files of the packaged helper with their hashes. `build.rs` copies in the list that `tools/windows/package.ps1` writes; it
/// is empty in every other build.
const HELPER_FILES: &str = include_str!(concat!(env!("OUT_DIR"), "/apple_helper_files.txt"));

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LocateError {
    HelperMissing,
    /// A helper lies next to Banana, but this build has no list to check it with, so it must not start.
    Unverifiable,
    UnsafePath,
    Io(io::ErrorKind),
}

pub(crate) fn locate(local_app_data: &Path) -> Result<SpawnSpec, LocateError> {
    let data_dir = data_directory(
        local_app_data,
        cfg!(feature = "apple-dev"),
        cfg!(feature = "cdp-test"),
    )?;
    if cfg!(feature = "apple-dev") {
        let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/apple-player");
        let electron = app.join("node_modules/electron/dist/electron.exe");
        return resolve_helper(&electron, &app, data_dir, None);
    }
    let executable = std::env::current_exe().map_err(|error| LocateError::Io(error.kind()))?;
    bundled_helper(&executable, data_dir, HELPER_FILES)
}

fn bundled_helper(
    executable: &Path,
    data_dir: PathBuf,
    files: &str,
) -> Result<SpawnSpec, LocateError> {
    let directory = executable.parent().ok_or(LocateError::UnsafePath)?;
    let directory = canonical(directory)?;
    let bundle = directory.join("apple-player");
    let mut spec = resolve_helper(
        &bundle.join(PROGRAM),
        &bundle.join("app"),
        data_dir,
        Some(&directory),
    )?;
    spec.files = Some(HelperFiles::parse(files).ok_or(LocateError::Unverifiable)?);
    Ok(spec)
}

fn resolve_helper(
    electron: &Path,
    app: &Path,
    data_dir: PathBuf,
    bundle_root: Option<&Path>,
) -> Result<SpawnSpec, LocateError> {
    let electron_exe = canonical(electron)?;
    let app_dir = canonical(app)?;
    if let Some(root) = bundle_root {
        let root = canonical(root)?;
        for path in [&electron_exe, &app_dir] {
            if !path.starts_with(&root) || path == &root || has_node_modules(path) {
                return Err(LocateError::UnsafePath);
            }
        }
    }
    if !electron_exe.is_file() || !app_dir.is_dir() {
        return Err(LocateError::HelperMissing);
    }
    Ok(SpawnSpec {
        electron_exe: without_verbatim_prefix(electron_exe),
        app_dir: without_verbatim_prefix(app_dir),
        data_dir,
        files: None,
    })
}

fn canonical(path: &Path) -> Result<PathBuf, LocateError> {
    fs::canonicalize(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => LocateError::HelperMissing,
        kind => LocateError::Io(kind),
    })
}

/// `fs::canonicalize` answers in the verbatim form (`\\?\C:\...`). Widevine's VMP check does not verify an electron.exe started
/// by such a path (castLabs VMP Lab reports PLATFORM_TAMPERED for the same signed build that is PLATFORM_SOFTWARE_VERIFIED by
/// its plain path), and Apple then refuses every licence. Plain drive and UNC paths go back to their usual form only when the
/// plain spelling fits the 259 UTF-16 code unit limit and resolves back to the same canonical target; any other verbatim
/// path, a longer path, and a spelling whose plain form names another target stay as they are.
fn without_verbatim_prefix(path: PathBuf) -> PathBuf {
    let Some(plain) = plain_path(&path) else {
        return path;
    };
    match fs::canonicalize(&plain) {
        Ok(target) if target == path => plain,
        _ => path,
    }
}

fn plain_path(path: &Path) -> Option<PathBuf> {
    use std::path::Prefix;
    const MAX_PLAIN_PATH: usize = 259;
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return None;
    };
    let head = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => format!("{}:", char::from(drive)),
        Prefix::VerbatimUNC(server, share) => match (server.to_str(), share.to_str()) {
            (Some(server), Some(share)) => format!(r"\\{server}\{share}"),
            _ => return None,
        },
        _ => return None,
    };
    let mut plain = PathBuf::from(head);
    plain.push(components.as_path());
    if plain.as_os_str().to_string_lossy().encode_utf16().count() > MAX_PLAIN_PATH {
        return None;
    }
    Some(plain)
}

fn has_node_modules(path: &Path) -> bool {
    path.components().any(|part| match part {
        Component::Normal(name) => name.eq_ignore_ascii_case("node_modules"),
        _ => false,
    })
}

fn data_directory(
    local_app_data: &Path,
    apple_dev: bool,
    cdp_test: bool,
) -> Result<PathBuf, LocateError> {
    if !local_app_data.is_absolute()
        || local_app_data
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return Err(LocateError::UnsafePath);
    }
    let folder = if apple_dev || cdp_test {
        "apple-player-dev"
    } else {
        "apple-player"
    };
    Ok(local_app_data.join("Banana").join(folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str, max_utf16_units: usize) -> Self {
            let name = format!("bl-{tag}-{}", std::process::id());
            let mut candidates: Vec<PathBuf> = std::env::temp_dir()
                .ancestors()
                .map(Path::to_path_buf)
                .collect();
            if let Ok(cwd) = std::env::current_dir() {
                candidates.extend(cwd.ancestors().map(Path::to_path_buf));
            }
            let mut roots: Vec<PathBuf> = Vec::new();
            for candidate in candidates {
                if candidate.as_os_str().is_empty() || !candidate.is_absolute() {
                    continue;
                }
                let Ok(canonical) = fs::canonicalize(&candidate) else {
                    continue;
                };
                let root = without_verbatim_prefix(canonical);
                if root.as_os_str().to_string_lossy().starts_with(r"\\?\") || roots.contains(&root)
                {
                    continue;
                }
                roots.push(root);
            }
            for root in roots {
                let extra = 1 + utf16_len(Path::new(&name));
                if utf16_len(&root) + extra > max_utf16_units {
                    continue;
                }
                let path = root.join(&name);
                let _ = fs::remove_dir_all(&path);
                let _ = fs::remove_dir_all(verbatim_path(&path));
                if fs::create_dir(&path).is_ok() {
                    return Self(path);
                }
            }
            panic!("no writable temporary root within {max_utf16_units} UTF-16 units for {name}");
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
            let _ = fs::remove_dir_all(verbatim_path(&self.0));
        }
    }

    fn verbatim_path(path: &Path) -> PathBuf {
        PathBuf::from(format!(r"\\?\{}", path.display()))
    }

    fn utf16_len(path: &Path) -> usize {
        path.as_os_str().to_string_lossy().encode_utf16().count()
    }

    fn launcher_path(path: &Path) -> PathBuf {
        without_verbatim_prefix(canonical(path).unwrap())
    }

    fn list() -> String {
        format!("{} {PROGRAM}\n", "ab".repeat(32))
    }

    #[test]
    fn a_found_helper_needs_a_list_of_its_files() {
        let scratch = Scratch::new("list", 200);
        let bundle = scratch.path().join("apple-player");
        let executable = scratch.path().join("banana.exe");
        let data = scratch.path().join("profile");
        // With no helper at all the answer stays "not installed", list or not.
        assert_eq!(
            bundled_helper(&executable, data.clone(), "").unwrap_err(),
            LocateError::HelperMissing
        );
        fs::create_dir_all(bundle.join("app")).unwrap();
        fs::write(bundle.join(PROGRAM), []).unwrap();
        for unusable in ["", "not a list"] {
            assert_eq!(
                bundled_helper(&executable, data.clone(), unusable).unwrap_err(),
                LocateError::Unverifiable
            );
        }
        let spec = bundled_helper(&executable, data, &list()).unwrap();
        assert!(spec.files.is_some(), "the supervisor checks the files");
    }

    #[test]
    fn data_directory_keeps_release_dev_and_cdp_outside_webview() {
        let local = std::env::temp_dir();
        for (apple_dev, cdp_test, expected) in [
            (false, false, "apple-player"),
            (true, false, "apple-player-dev"),
            (false, true, "apple-player-dev"),
        ] {
            let data = data_directory(&local, apple_dev, cdp_test).unwrap();
            assert_eq!(data, local.join("Banana").join(expected));
            assert!(!data.starts_with(local.join("Banana/WebView2")));
        }
        for bad in [PathBuf::from("relative"), local.join("../other")] {
            assert_eq!(
                data_directory(&bad, false, false),
                Err(LocateError::UnsafePath)
            );
        }
    }

    #[test]
    fn bundled_helper_reports_missing_and_checks_resolved_paths() {
        let scratch = Scratch::new("bundle", 200);
        let root = scratch.path().join("install");
        let executable = root.join("banana.exe");
        let bundle = root.join("apple-player");
        let electron = bundle.join(PROGRAM);
        let app = bundle.join("app");
        let data = scratch.path().join("profile");
        fs::create_dir_all(&app).unwrap();
        assert_eq!(
            bundled_helper(&executable, data.clone(), &list()).unwrap_err(),
            LocateError::HelperMissing
        );
        fs::write(&electron, []).unwrap();
        let spec = bundled_helper(&executable, data.clone(), &list()).unwrap();
        assert_eq!(spec.electron_exe, launcher_path(&electron));
        assert_eq!(spec.app_dir, launcher_path(&app));
        assert_eq!(spec.data_dir, data);
        assert!(!data.exists());

        let canonical_root = canonical(&root).unwrap();
        let outside = scratch.path().join("install-other");
        let modules = bundle.join("NODE_MODULES");
        for unsafe_app in [&outside, &modules, &root] {
            fs::create_dir_all(unsafe_app).unwrap();
            assert_eq!(
                resolve_helper(&electron, unsafe_app, data.clone(), Some(&canonical_root))
                    .unwrap_err(),
                LocateError::UnsafePath
            );
        }
        assert!(resolve_helper(&electron, &modules, data, None).is_ok());
    }

    #[test]
    fn resolved_helper_paths_are_not_verbatim() {
        // Widevine's VMP check fails for an electron.exe started by a \\?\ path (castLabs VMP Lab: PLATFORM_TAMPERED for the
        // same signed build that is PLATFORM_SOFTWARE_VERIFIED by its plain path), and Apple then refuses every licence.
        let scratch = Scratch::new("plain", 240);
        let resolved = launcher_path(scratch.path());
        assert!(
            !resolved.as_os_str().to_string_lossy().starts_with(r"\\?\"),
            "{}",
            resolved.display()
        );
        assert!(resolved.is_absolute() && resolved.is_dir());
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "paths like these exist only on Windows")]
    fn plain_path_only_rewrites_drive_and_unc_prefixes_within_the_utf16_limit() {
        for (given, expected) in [
            (
                r"\\?\C:\Banana\apple-player\electron.exe",
                Some(r"C:\Banana\apple-player\electron.exe"),
            ),
            (r"\\?\d:\x", Some(r"d:\x")),
            (
                r"\\?\UNC\server\share\Banana\electron.exe",
                Some(r"\\server\share\Banana\electron.exe"),
            ),
            (r"C:\Banana\electron.exe", None),
            (r"\\?\Volume{0b1f}\Banana\electron.exe", None),
            (r"\\.\C:\x", None),
        ] {
            assert_eq!(
                plain_path(Path::new(given)),
                expected.map(PathBuf::from),
                "{given}"
            );
        }
        for unchanged in [
            r"C:\Banana\electron.exe",
            r"\\?\Volume{0b1f}\Banana\electron.exe",
            r"\\.\C:\x",
        ] {
            assert_eq!(
                without_verbatim_prefix(PathBuf::from(unchanged)),
                PathBuf::from(unchanged),
                "{unchanged}"
            );
        }
        // The limit counts UTF-16 code units, not UTF-8 bytes: 133 accented units convert.
        let accented = format!(r"\\?\C:\{}", "\u{1E01}".repeat(130));
        let converted = plain_path(Path::new(&accented)).expect("133 UTF-16 units fit");
        assert_eq!(utf16_len(&converted), 133);
        assert!(converted.as_os_str().to_string_lossy().len() > 259);
        // 259 plain units convert; 260 keep the prefix.
        for (units, converts) in [(259usize, true), (260, false)] {
            let given = format!(r"\\?\C:\{}", "a".repeat(units - 3));
            assert_eq!(plain_path(Path::new(&given)).is_some(), converts, "{units}");
        }
        let long = format!(r"\\?\C:\{}", "a".repeat(300));
        assert_eq!(
            without_verbatim_prefix(PathBuf::from(&long)),
            PathBuf::from(&long)
        );
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "paths like these exist only on Windows")]
    fn bundled_helper_near_the_path_limit_compares_canonical_paths() {
        let scratch = Scratch::new("limit-bundle", 240);
        let filler_len = 248 - utf16_len(scratch.path()) - 1;
        assert!(filler_len > 0 && filler_len <= 255);
        let root = scratch.path().join("r".repeat(filler_len));
        assert_eq!(utf16_len(&root), 248);
        fs::create_dir(&root).unwrap();
        let bundle_plain = root.join("apple-player");
        let bundle_verbatim = verbatim_path(&bundle_plain);
        fs::create_dir(&bundle_verbatim).unwrap();
        fs::create_dir(bundle_verbatim.join("app")).unwrap();
        fs::write(bundle_verbatim.join(PROGRAM), []).unwrap();
        let data = scratch.path().join("profile");

        let spec = bundled_helper(&root.join("banana.exe"), data, &list()).unwrap();
        let electron_canonical = fs::canonicalize(bundle_verbatim.join(PROGRAM)).unwrap();
        let app_canonical = fs::canonicalize(bundle_verbatim.join("app")).unwrap();
        assert_eq!(spec.electron_exe, electron_canonical);
        assert_eq!(spec.app_dir, app_canonical);
        assert_eq!(utf16_len(&bundle_plain.join(PROGRAM)), 283);
        assert_eq!(utf16_len(&bundle_plain.join("app")), 265);
        for kept in [&spec.electron_exe, &spec.app_dir] {
            assert!(
                kept.as_os_str().to_string_lossy().starts_with(r"\\?\"),
                "{}",
                kept.display()
            );
        }
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "paths like these exist only on Windows")]
    fn trailing_dot_plain_spelling_keeps_the_canonical_target() {
        let scratch = Scratch::new("dot", 240);
        let plain = scratch.path().join("music");
        let dotted_verbatim = verbatim_path(&scratch.path().join("music."));
        fs::create_dir(&plain).unwrap();
        fs::create_dir(&dotted_verbatim).unwrap();
        fs::write(plain.join("marker"), "plain").unwrap();
        fs::write(dotted_verbatim.join("marker"), "dotted").unwrap();

        let canonical_dotted = fs::canonicalize(&dotted_verbatim).unwrap();
        let kept = without_verbatim_prefix(canonical_dotted);
        assert!(
            kept.as_os_str().to_string_lossy().starts_with(r"\\?\"),
            "{}",
            kept.display()
        );
        assert_eq!(fs::read_to_string(kept.join("marker")).unwrap(), "dotted");

        let canonical_plain = fs::canonicalize(&plain).unwrap();
        let converted = without_verbatim_prefix(canonical_plain.clone());
        assert!(
            !converted.as_os_str().to_string_lossy().starts_with(r"\\?\"),
            "{}",
            converted.display()
        );
        assert_eq!(fs::canonicalize(&converted).unwrap(), canonical_plain);
        assert_eq!(
            fs::read_to_string(converted.join("marker")).unwrap(),
            "plain"
        );
    }

    #[test]
    fn accented_path_of_133_utf16_units_is_passed_plain() {
        // This root leaves room for the 133-unit path while keeping its UTF-8 spelling over 259 bytes.
        let scratch = Scratch::new("accent", 68);
        let remaining = 133usize
            .checked_sub(utf16_len(scratch.path()) + 1)
            .expect("scratch fits the fixture");
        assert!(remaining > 0);
        let dir = scratch.path().join("\u{1E01}".repeat(remaining));
        fs::create_dir(&dir).unwrap();
        assert_eq!(utf16_len(&dir), 133);
        assert!(dir.as_os_str().to_string_lossy().len() > 259);
        let canonical_dir = fs::canonicalize(&dir).unwrap();
        let resolved = without_verbatim_prefix(canonical_dir.clone());
        assert!(
            !resolved.as_os_str().to_string_lossy().starts_with(r"\\?\"),
            "{}",
            resolved.display()
        );
        assert_eq!(utf16_len(&resolved), 133);
        assert_eq!(fs::canonicalize(&resolved).unwrap(), canonical_dir);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "paths like these exist only on Windows")]
    fn plain_path_limit_is_259_utf16_units_on_disk() {
        let scratch = Scratch::new("limit-fs", 240);
        for (total, converts) in [(259usize, true), (260usize, false)] {
            let remaining = total
                .checked_sub(utf16_len(scratch.path()) + 1)
                .expect("scratch path is short");
            assert!(remaining > 0 && remaining <= 255);
            let dir = scratch.path().join("b".repeat(remaining));
            assert_eq!(utf16_len(&dir), total);
            let verbatim = verbatim_path(&dir);
            if converts {
                fs::create_dir(&dir).unwrap();
            } else {
                fs::create_dir(&verbatim).unwrap();
            }
            let canonical_dir = if converts {
                fs::canonicalize(&dir).unwrap()
            } else {
                fs::canonicalize(&verbatim).unwrap()
            };
            let resolved = without_verbatim_prefix(canonical_dir.clone());
            let is_verbatim = resolved.as_os_str().to_string_lossy().starts_with(r"\\?\");
            assert_eq!(!is_verbatim, converts, "{total}: {}", resolved.display());
            if converts {
                assert_eq!(fs::canonicalize(&resolved).unwrap(), canonical_dir);
            } else {
                assert_eq!(resolved, canonical_dir);
            }
        }
    }

    #[test]
    fn default_build_has_apple_enabled() {
        assert!(std::hint::black_box(banana_apple::APPLE_HOST_ENABLED));
        // The route gate and its pairing test live in the wiring.
        assert!(std::hint::black_box(crate::core_thread::APPLE_ROUTE_READY));
    }
}
