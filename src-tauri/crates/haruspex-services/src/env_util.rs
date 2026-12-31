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
//! | `HARUSPEX_LOG_LEVEL` | at startup | Minimum Rust log level (`off`, `error`, `warn`, `info`, `debug`, `trace`; default `info`, [`log_level_override`]). A release build warns at startup when it is `debug` or `trace`. Debug builds also take `RUST_LOG` when this is unset; release builds ignore `RUST_LOG`, so a value inherited from a developer's shell can't turn on trace logging. |
//! | `HARUSPEX_BROWSER_PATH` | per search | Absolute path to an existing browser executable for the "browser" search provider, when Settings names none ([`browser_path_override`]). |
//! | `HARUSPEX_GITHUB_CLIENT_ID`, `HARUSPEX_GITHUB_CLIENT_SECRET` | at build time (`build.rs`, `option_env!` in `mcp/oauth.rs`) | The GitHub OAuth app MCP sign-in uses; unset means a build without GitHub sign-in. |
//!
//! `HARUSPEX_DEBUG_LOG_FILE` is no longer read: debug builds mirror the agent
//! debug log to disk regardless, and release builds never do, since it holds
//! the conversation. A release build warns at startup when it, or `RUST_LOG`,
//! is set ([`ignored_in_release`]).
//!
//! The rest of the `HARUSPEX_*` names in the source are test fixtures, read
//! only inside `#[cfg(test)]` (`HARUSPEX_PDEATH_CHILD`, `HARUSPEX_GOOGLE_TOKEN_FILE`,
//! `HARUSPEX_TILE_DIR` and the like). Conventions of the OS or of a library —
//! `HOME`, `PATH`, `SHELL`, `XDG_*`, `USERPROFILE`, `APPDIR`, `HF_HOME` — are
//! read where they are used, bar the home folder ([`home_dir`]).

pub use haruspex_core::host_util::home_dir;

/// [`home_dir`] as a string, for code that compares or rewrites text.
pub fn home_dir_string() -> Option<String> {
    home_dir().map(|p| p.to_string_lossy().into_owned())
}

/// Read only to say it is ignored (see the module docs).
pub const DEBUG_LOG_FILE_VAR: &str = "HARUSPEX_DEBUG_LOG_FILE";

/// See the table above.
pub const LOG_LEVEL_VAR: &str = "HARUSPEX_LOG_LEVEL";

/// Minimum Rust log level from `HARUSPEX_LOG_LEVEL` (or, in a debug build,
/// `RUST_LOG` as a fallback), if set to a valid `LevelFilter` name.
pub fn log_level_override() -> Option<log::LevelFilter> {
    log_level_from(
        std::env::var(LOG_LEVEL_VAR).ok(),
        std::env::var("RUST_LOG").ok(),
        cfg!(debug_assertions),
    )
}

fn log_level_from(
    own: Option<String>,
    rust_log: Option<String>,
    debug_build: bool,
) -> Option<log::LevelFilter> {
    let set = |v: Option<String>| v.filter(|s| !s.trim().is_empty());
    let raw = set(own).or_else(|| set(rust_log).filter(|_| debug_build))?;
    parse_log_level(&raw)
}

/// The variables set in this environment that a release build ignores, for
/// a warning at startup. Empty in a debug build.
pub fn ignored_in_release() -> Vec<&'static str> {
    if cfg!(debug_assertions) {
        return Vec::new();
    }
    [DEBUG_LOG_FILE_VAR, "RUST_LOG"]
        .into_iter()
        .filter(|name| std::env::var_os(name).is_some())
        .collect()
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

/// Undo what an npm script put into Haruspex's own environment, so no
/// child process inherits it. `main` calls it first, before any thread
/// starts (`set_var` is not thread-safe).
///
/// `npm run tauri dev` starts the app as an npm script, and npm hands it
/// a `PATH` led by `node_modules/.bin` of Haruspex's checkout and every
/// folder above it, plus npm's `node-gyp-bin`, and exports `npm_*`
/// variables and `INIT_CWD`. Every command a Code session ran then found
/// Haruspex's own eslint, prettier and vitest through `which` and ran
/// them, and the boundary check stopped each one as reaching outside the
/// project; `npm_config_local_prefix` and `npm_config_engine_strict` from
/// Haruspex's `.npmrc` reached the user's own `npm install` too.
///
/// Does nothing unless `npm_lifecycle_event` says an npm script started
/// the app, so an installed app keeps the environment it was given.
pub fn drop_npm_launch_env() {
    let Some(fix) = npm_launch_fix(std::env::vars_os()) else {
        return;
    };
    for var in fix.remove {
        std::env::remove_var(var);
    }
    if let Some((var, value)) = fix.path {
        std::env::set_var(var, value);
    }
}

/// What [`drop_npm_launch_env`] changes, worked out from the variables.
#[derive(Debug, Default, PartialEq)]
struct NpmLaunchFix {
    remove: Vec<std::ffi::OsString>,
    /// `PATH` (by the name it has, `Path` on Windows) without npm's entries.
    path: Option<(std::ffi::OsString, std::ffi::OsString)>,
}

fn npm_launch_fix(
    vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Option<NpmLaunchFix> {
    let vars: Vec<_> = vars.collect();
    let get = |name: &str| vars.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    get("npm_lifecycle_event")?;
    let node = get("npm_node_execpath");
    let mut fix = NpmLaunchFix::default();
    for (key, value) in &vars {
        let name = key.to_string_lossy();
        let npm_node = name == "NODE" && node == Some(value);
        if name.starts_with("npm_") || name == "INIT_CWD" || npm_node {
            fix.remove.push(key.clone());
        }
    }
    if let Some((key, value)) = vars.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")) {
        // npm puts its entries in front; the user's own come after, and a
        // `node_modules/.bin` the user put on PATH themself is kept.
        let kept: Vec<_> = std::env::split_paths(value)
            .skip_while(|p| p.ends_with("node_modules/.bin") || p.ends_with("node-gyp-bin"))
            .collect();
        if let Ok(joined) = std::env::join_paths(kept) {
            if &joined != value {
                fix.path = Some((key.clone(), joined));
            }
        }
    }
    Some(fix)
}

/// One correction to apply to a child process's environment.
///
/// Returned by [`child_env_fixes`]. The receiver types differ per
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

/// The corrections a child process's environment needs: the GPU
/// [`crate::webkit_gpu`] chose for the app's own windows is not for the
/// user's programs, and what AppImage's AppRun set is undone.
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
/// tell that AppRun exported both. Outside an AppImage (`APPDIR` unset:
/// dev mode, the .deb and the .rpm) only the GPU is taken out.
#[cfg(target_os = "linux")]
pub fn child_env_fixes() -> Vec<EnvFix> {
    let mut fixes = match std::env::var("APPDIR") {
        Ok(appdir) if !appdir.is_empty() => fixes_for(std::env::vars(), &appdir),
        _ => Vec::new(),
    };
    fixes.extend(gpu_fix(crate::webkit_gpu::chosen()));
    fixes
}

/// `DRI_PRIME` goes only when we set it: the user's own reaches their
/// programs.
#[cfg(target_os = "linux")]
fn gpu_fix(chosen: Option<&str>) -> Option<EnvFix> {
    chosen.map(|_| EnvFix::Remove(crate::webkit_gpu::DRI_PRIME.into()))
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

/// Apply [`child_env_fixes`] to a std `Command` (a tokio one through
/// `as_std_mut`). Every host child that may run the user's own tools needs
/// it: the URL opener, the Code tab's commands, git, the video tools'
/// ffmpeg and melt. The PTY spawn in `shell/session.rs` applies the same
/// fixes to its own builder.
#[cfg(target_os = "linux")]
pub fn sanitize_child_env(cmd: &mut std::process::Command) {
    for fix in child_env_fixes() {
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
pub fn sanitize_child_env(_cmd: &mut std::process::Command) {}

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
    use log::LevelFilter;

    #[test]
    fn rust_log_is_a_fallback_in_debug_builds_only() {
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            log_level_from(None, some("trace"), true),
            Some(LevelFilter::Trace)
        );
        assert_eq!(log_level_from(None, some("trace"), false), None);
        // Haruspex's own variable wins, and counts in every build.
        assert_eq!(
            log_level_from(some("warn"), some("trace"), false),
            Some(LevelFilter::Warn)
        );
        assert_eq!(
            log_level_from(some(" "), some("debug"), true),
            Some(LevelFilter::Debug)
        );
        assert_eq!(log_level_from(some("loud"), None, true), None);
    }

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

    #[test]
    fn children_lose_only_a_gpu_we_chose() {
        assert_eq!(
            gpu_fix(Some("pci-0000_03_00_0")),
            Some(EnvFix::Remove("DRI_PRIME".into()))
        );
        assert_eq!(gpu_fix(None), None);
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

    fn os_vars(vars: &[(&str, String)]) -> impl Iterator<Item = (OsString, OsString)> {
        vars.iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn path_of(dirs: &[&str]) -> String {
        std::env::join_paths(dirs).unwrap().into_string().unwrap()
    }

    use std::ffi::OsString;

    /// What `npm run tauri dev` hands the app, trimmed.
    #[test]
    fn an_npm_launch_loses_npms_path_entries_and_variables() {
        let path = path_of(&[
            "/src/haruspex/node_modules/.bin",
            "/src/node_modules/.bin",
            "/node_modules/.bin",
            "/usr/lib/node_modules/npm/node_modules/@npmcli/run-script/lib/node-gyp-bin",
            "/home/me/.local/bin",
            "/home/me/tool/node_modules/.bin",
            "/usr/bin",
        ]);
        let vars = [
            ("PATH", path),
            ("npm_lifecycle_event", "tauri".to_string()),
            ("npm_config_local_prefix", "/src/haruspex".to_string()),
            ("npm_node_execpath", "/usr/bin/node".to_string()),
            ("NODE", "/usr/bin/node".to_string()),
            ("INIT_CWD", "/src/haruspex".to_string()),
            ("HOME", "/home/me".to_string()),
            ("EDITOR", "vi".to_string()),
        ];
        let fix = npm_launch_fix(os_vars(&vars)).unwrap();
        let removed: Vec<_> = fix.remove.iter().map(|k| k.to_str().unwrap()).collect();
        assert_eq!(
            removed,
            [
                "npm_lifecycle_event",
                "npm_config_local_prefix",
                "npm_node_execpath",
                "NODE",
                "INIT_CWD"
            ]
        );
        let kept = path_of(&[
            "/home/me/.local/bin",
            "/home/me/tool/node_modules/.bin",
            "/usr/bin",
        ]);
        assert_eq!(fix.path, Some(("PATH".into(), kept.into())));
    }

    #[test]
    fn without_an_npm_script_nothing_changes() {
        let vars = [
            ("PATH", path_of(&["/x/node_modules/.bin", "/usr/bin"])),
            ("npm_config_prefix", "/home/me/.npm-global".to_string()),
        ];
        assert_eq!(npm_launch_fix(os_vars(&vars)), None);
    }

    #[test]
    fn a_node_the_user_set_is_kept() {
        let vars = [
            ("npm_lifecycle_event", "tauri".to_string()),
            ("npm_node_execpath", "/usr/bin/node".to_string()),
            ("NODE", "/opt/node/bin/node".to_string()),
            ("PATH", path_of(&["/usr/bin"])),
        ];
        let fix = npm_launch_fix(os_vars(&vars)).unwrap();
        assert!(!fix.remove.iter().any(|k| k == "NODE"));
        assert_eq!(fix.path, None);
    }
}
