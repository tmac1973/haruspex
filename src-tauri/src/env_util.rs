//! Process-environment helpers: the environment variables Haruspex reads of
//! its own, and the corrections child processes need.
//!
//! ## Haruspex's own variables
//!
//! Every variable that changes how Haruspex behaves is read through an
//! accessor here, so this table is the whole list:
//!
//! | Variable | Read | Effect |
//! |---|---|---|
//! | `HARUSPEX_DEBUG_LOG_FILE` | at startup, any build | Mirror the agent debug log — prompts, tool output, model replies, clipped unless verbose payloads are on — to `agent-debug.log` in the app's log folder ([`debug_log_file_requested`]). Debug builds do this regardless. |
//! | `HARUSPEX_LOG_LEVEL` | at startup | Minimum Rust log level (`off`, `error`, `warn`, `info`, `debug`, `trace`; falls back to `RUST_LOG` when unset, default `info`, [`log_level_override`]). |
//! | `HARUSPEX_BROWSER_PATH` | per search | Absolute path to an existing browser executable for the "browser" search provider, when Settings names none ([`browser_path_override`]). |
//! | `HARUSPEX_GOOGLE_CLIENT_ID`, `HARUSPEX_GOOGLE_CLIENT_SECRET` | at build time (`option_env!`, `integrations/dav/google.rs`) | The Google sign-in client; unset means a build without Google sign-in. |
//!
//! The rest of the `HARUSPEX_*` names in the source are test fixtures, read
//! only inside `#[cfg(test)]` (`HARUSPEX_PDEATH_CHILD`, `HARUSPEX_GOOGLE_TOKEN_FILE`,
//! `HARUSPEX_TILE_DIR` and the like). Conventions of the OS or of a library —
//! `HOME`, `PATH`, `SHELL`, `XDG_*`, `USERPROFILE`, `APPDIR`, `HF_HOME` — are
//! read where they are used, bar the home folder ([`home_dir`]).

/// The user's home folder from the environment: `%USERPROFILE%` on Windows,
/// `$HOME` elsewhere. For code with no `AppHandle` to ask Tauri.
pub fn home_dir() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let key = "USERPROFILE";
    #[cfg(not(windows))]
    let key = "HOME";
    std::env::var_os(key).map(std::path::PathBuf::from)
}

/// [`home_dir`] as a string, for code that compares or rewrites text.
pub fn home_dir_string() -> Option<String> {
    home_dir().map(|p| p.to_string_lossy().into_owned())
}

/// See the table above.
pub const DEBUG_LOG_FILE_VAR: &str = "HARUSPEX_DEBUG_LOG_FILE";

/// Whether `HARUSPEX_DEBUG_LOG_FILE` asks for the debug log on disk. Any
/// value counts, as a release build has no other way to turn it on.
pub fn debug_log_file_requested() -> bool {
    std::env::var_os(DEBUG_LOG_FILE_VAR).is_some()
}

/// See the table above.
pub const LOG_LEVEL_VAR: &str = "HARUSPEX_LOG_LEVEL";

/// Minimum Rust log level from `HARUSPEX_LOG_LEVEL` (or `RUST_LOG` as a
/// fallback), if set to a valid `LevelFilter` name.
pub fn log_level_override() -> Option<log::LevelFilter> {
    let raw = std::env::var(LOG_LEVEL_VAR)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("RUST_LOG")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })?;
    parse_log_level(&raw)
}

fn parse_log_level(raw: &str) -> Option<log::LevelFilter> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" => Some(log::LevelFilter::Off),
        "error" => Some(log::LevelFilter::Error),
        "warn" | "warning" => Some(log::LevelFilter::Warn),
        "info" => Some(log::LevelFilter::Info),
        "debug" => Some(log::LevelFilter::Debug),
        "trace" => Some(log::LevelFilter::Trace),
        _ => None,
    }
}

/// See the table above.
pub const BROWSER_PATH_VAR: &str = "HARUSPEX_BROWSER_PATH";

/// The browser `HARUSPEX_BROWSER_PATH` names, if it names an absolute path to
/// an existing file. Relative paths and nonexistent targets are refused so an
/// untrusted environment value cannot hijack PATH lookup.
pub fn browser_path_override() -> Option<String> {
    let raw = std::env::var(BROWSER_PATH_VAR).ok()?;
    validate_browser_path_override(&raw)
}

fn validate_browser_path_override(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = std::path::Path::new(trimmed);
    if !path.is_absolute() || !path.is_file() {
        log::warn!(
            "ignoring {BROWSER_PATH_VAR}: expected an absolute path to an existing executable"
        );
        return None;
    }
    Some(trimmed.to_string())
}

/// One correction to apply to a child process's environment.
///
/// Returned by [`appimage_env_fixes`]. The receiver types differ per
/// caller (`std::process::Command` in `links.rs`,
/// `portable_pty::CommandBuilder` in `shell/session.rs`), so this
/// returns the decisions and each caller applies them to its own
/// builder.
#[cfg(target_os = "linux")]
#[derive(Debug, PartialEq)]
pub enum EnvFix {
    /// Remove the variable from the child's environment.
    Remove(String),
    /// Set the variable to the given cleaned value.
    Set(String, String),
}

/// Variables that point into `$APPDIR` and are left alone: `PATH` (its
/// `$APPDIR/usr/bin` holds only `haruspex-*` sidecars, named so they collide
/// with nothing), the working directory, and AppImage's own description of
/// itself.
#[cfg(target_os = "linux")]
const KEPT: &[&str] = &["PATH", "PWD", "OWD", "APPDIR", "APPIMAGE", "ARGV0"];

/// Compute the corrections needed to undo AppImage's AppRun env mangling
/// for a child process.
///
/// AppImage's AppRun, and the linuxdeploy GTK and GStreamer hooks it
/// sources, point some twenty variables into the mounted `$APPDIR` so the
/// main binary finds its bundled payload; every child process then
/// inherits them, which breaks programs that expect the system layout:
///
///   - `LD_LIBRARY_PATH` gets `$APPDIR/usr/lib` prepended, so children
///     load AppImage-bundled libs (libssl, libpcre2, libmpg123, …) that
///     ABI-collide with their own: the system ffmpeg won't start
///     ("libopenmpt.so.0: undefined symbol: mpg123_open_handle64").
///   - `QT_PLUGIN_PATH`, `GTK_PATH`, `GIO_MODULE_DIR`,
///     `GDK_PIXBUF_MODULE_FILE` and the like make a Qt or GTK program
///     (melt, Kdenlive, a file manager) load the AppImage's modules.
///   - `PYTHONHOME` / `PYTHONPATH` point at `$APPDIR/usr/`, which
///     bundles no Python stdlib — any `python` run by a child fails to
///     even initialize ("Could not find platform independent
///     libraries"), and the mount vanishes once the app exits.
///   - `PYTHONDONTWRITEBYTECODE=1` is exported alongside them.
///
/// Every variable but those in [`KEPT`] loses its `$APPDIR` entries,
/// keeping the ones the user had; one left with nothing is removed.
/// `PYTHONDONTWRITEBYTECODE` goes with an AppImage-set `PYTHONHOME`, the
/// tell that AppRun exported both. Returns no fixes when not running
/// inside an AppImage (`APPDIR` unset), so dev mode and .deb / .rpm
/// installs are unaffected.
#[cfg(target_os = "linux")]
pub fn appimage_env_fixes() -> Vec<EnvFix> {
    match std::env::var("APPDIR") {
        Ok(appdir) if !appdir.is_empty() => fixes_for(std::env::vars(), &appdir),
        _ => Vec::new(),
    }
}

#[cfg(target_os = "linux")]
fn fixes_for(vars: impl Iterator<Item = (String, String)>, appdir: &str) -> Vec<EnvFix> {
    let mut fixes = Vec::new();
    for (var, value) in vars {
        if KEPT.contains(&var.as_str()) || !value.contains(appdir) {
            continue;
        }
        if var == "PYTHONHOME" {
            fixes.push(EnvFix::Remove("PYTHONDONTWRITEBYTECODE".into()));
        }
        fixes.push(path_list_fix(var, &value, appdir));
    }
    fixes
}

/// Apply [`appimage_env_fixes`] to a std `Command` (a tokio one through
/// `as_std_mut`). Every host child that may run the user's own tools needs
/// it: the URL opener, the Code tab's commands, git, the video tools'
/// ffmpeg and melt. The PTY spawn in `shell/session.rs` applies the same
/// fixes to its own builder.
#[cfg(target_os = "linux")]
pub fn sanitize_appimage_env(cmd: &mut std::process::Command) {
    for fix in appimage_env_fixes() {
        match fix {
            EnvFix::Remove(var) => {
                cmd.env_remove(var);
            }
            EnvFix::Set(var, value) => {
                cmd.env(var, value);
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn sanitize_appimage_env(_cmd: &mut std::process::Command) {}

/// Strip `$APPDIR`-prefixed entries from a colon-separated path list (a
/// single path is a list of one), removing the variable outright when
/// nothing survives.
#[cfg(target_os = "linux")]
fn path_list_fix(var: String, value: &str, appdir: &str) -> EnvFix {
    let cleaned: Vec<&str> = value
        .split(':')
        .filter(|p| !p.is_empty() && !p.starts_with(appdir))
        .collect();
    if cleaned.is_empty() {
        EnvFix::Remove(var)
    } else {
        EnvFix::Set(var, cleaned.join(":"))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    const APPDIR: &str = "/tmp/.mount_Haruspx";

    #[test]
    fn path_list_all_appimage_entries_removes_var() {
        // AppRun's exact shape: bundled entry plus a trailing colon from
        // appending an empty inherited value.
        let fix = path_list_fix(
            "PYTHONPATH".into(),
            "/tmp/.mount_Haruspx/usr/share/pyshared/:",
            APPDIR,
        );
        assert_eq!(fix, EnvFix::Remove("PYTHONPATH".into()));
    }

    #[test]
    fn path_list_keeps_user_entries() {
        let fix = path_list_fix(
            "LD_LIBRARY_PATH".into(),
            "/tmp/.mount_Haruspx/usr/lib:/opt/mylibs:/tmp/.mount_Haruspx/usr/lib/x86_64",
            APPDIR,
        );
        assert_eq!(
            fix,
            EnvFix::Set("LD_LIBRARY_PATH".into(), "/opt/mylibs".into())
        );
    }

    #[test]
    fn path_list_empty_value_removes_var() {
        let fix = path_list_fix("LD_LIBRARY_PATH".into(), "", APPDIR);
        assert_eq!(fix, EnvFix::Remove("LD_LIBRARY_PATH".into()));
    }

    /// What AppRun and linuxdeploy's GTK hook hand the app, trimmed.
    #[test]
    fn every_variable_into_the_mount_is_undone_but_path() {
        let m = APPDIR;
        let vars = [
            ("PATH", format!("{m}/usr/bin/:/usr/bin")),
            ("PWD", format!("{m}/usr")),
            ("LD_LIBRARY_PATH", format!("{m}/usr/lib/:{m}/lib/:")),
            (
                "QT_PLUGIN_PATH",
                format!("{m}/usr/lib/qt5/plugins/:/opt/qt"),
            ),
            (
                "GDK_PIXBUF_MODULE_FILE",
                format!("{m}//usr/lib/loaders.cache"),
            ),
            (
                "XDG_DATA_DIRS",
                format!("{m}/usr/share/:/usr/local/share:/usr/share"),
            ),
            ("PYTHONHOME", format!("{m}/usr/")),
            ("PYTHONDONTWRITEBYTECODE", "1".to_string()),
            ("HOME", "/home/tim".to_string()),
        ];
        let fixes = fixes_for(vars.into_iter().map(|(k, v)| (k.to_string(), v)), APPDIR);
        let set = |k: &str, v: &str| EnvFix::Set(k.into(), v.into());
        let remove = |k: &str| EnvFix::Remove(k.into());
        assert_eq!(
            fixes,
            vec![
                remove("LD_LIBRARY_PATH"),
                set("QT_PLUGIN_PATH", "/opt/qt"),
                remove("GDK_PIXBUF_MODULE_FILE"),
                set("XDG_DATA_DIRS", "/usr/local/share:/usr/share"),
                remove("PYTHONDONTWRITEBYTECODE"),
                remove("PYTHONHOME"),
            ]
        );
    }
}

#[cfg(test)]
mod common_tests {
    use super::*;

    #[test]
    fn browser_path_override_requires_existing_absolute_file() {
        assert_eq!(validate_browser_path_override(""), None);
        assert_eq!(validate_browser_path_override("chromium"), None);
        assert_eq!(
            validate_browser_path_override("/nonexistent/haruspex-test-browser-bin"),
            None
        );
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            validate_browser_path_override(dir.path().to_str().unwrap()),
            None
        );
        let bin = dir.path().join("browser");
        std::fs::write(&bin, b"").unwrap();
        assert_eq!(
            validate_browser_path_override(bin.to_str().unwrap()),
            Some(bin.to_string_lossy().into_owned())
        );
    }

    #[test]
    fn parse_log_level_accepts_known_levels() {
        assert_eq!(parse_log_level("debug"), Some(log::LevelFilter::Debug));
        assert_eq!(parse_log_level(" WARN "), Some(log::LevelFilter::Warn));
        assert_eq!(parse_log_level("warning"), Some(log::LevelFilter::Warn));
        assert_eq!(parse_log_level("invalid"), None);
    }
}
