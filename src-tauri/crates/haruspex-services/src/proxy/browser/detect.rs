//! Finding a Chromium-family browser the user already has installed.
//!
//! Browser-assisted search drives whatever Chrome/Chromium/Brave/Edge is on the
//! machine rather than bundling one (150-300 MB and a patch cadence, to reach
//! users who mostly already have a browser). That makes detection the feature's
//! whole dependency surface, so it is explicit rather than clever: an override
//! first, then a per-OS candidate list, then *verification* — running
//! `--version` and requiring Chromium-family output, because a file existing is
//! not evidence it runs. On Windows the version comes from the executable's
//! version resource instead: Chrome there ignores `--version` and opens a
//! browser window.

use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Command;
#[cfg(not(windows))]
use std::time::Duration;

/// A browser we found and confirmed runs.
#[derive(Clone, Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DetectedBrowser {
    /// Absolute path to the executable we would launch.
    pub path: String,
    /// Its version, e.g. "Google Chrome 151.0.7922.137": the first line of
    /// `--version`, or on Windows the executable's product name and version.
    pub version: String,
    /// True when this came from the settings override or the env var, so the
    /// UI can explain a choice the user might not remember making.
    pub from_override: bool,
    /// Why the browser path in settings didn't work, when detection went on
    /// to find this one instead: the user should hear their path was wrong.
    pub override_error: Option<String>,
}

/// Why detection failed, with the ground it covered — a bare "not found" turns
/// every support question into a guessing game.
#[derive(Clone, Debug, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BrowserDetectionFailure {
    /// Every location tried, in order, for the UI to show verbatim.
    pub searched: Vec<String>,
    /// Set when an override was configured but didn't verify — a stale
    /// override should read as a broken setting, not as "no browser here".
    pub override_error: Option<String>,
}

pub type DetectionResult = Result<DetectedBrowser, BrowserDetectionFailure>;

/// Long enough for a cold binary on a slow disk, short enough that a wrapper
/// script waiting on a missing snap doesn't hang the Settings page.
#[cfg(not(windows))]
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// Substrings that mark `--version` output as Chromium-family. Firefox and
/// Safari are not candidates: neither speaks CDP.
const CHROMIUM_MARKERS: &[&str] = &["Chrome", "Chromium", "Brave", "Edg"];

/// Executables to try on `PATH` (Linux/BSD).
#[cfg(all(unix, not(target_os = "macos")))]
const PATH_CANDIDATES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "brave-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
];

/// Absolute paths worth trying when `PATH` misses — packages that install
/// outside `/usr/bin`, plus the snap shim.
///
/// Flatpak is deliberately absent. `flatpak run com.brave.Browser
/// --headless=new --user-data-dir=... --dump-dom` hung until killed during
/// investigation: the sandbox will not cooperate with an external profile
/// directory. Detecting it would hand the user a browser that never returns.
#[cfg(all(unix, not(target_os = "macos")))]
const ABSOLUTE_CANDIDATES: &[&str] = &[
    "/opt/google/chrome/chrome",
    "/opt/microsoft/msedge/msedge",
    "/opt/brave.com/brave/brave-browser",
    "/usr/lib64/chromium-browser/chromium-browser",
    "/usr/lib/chromium-browser/chromium-browser",
    "/usr/bin/chromium",
    "/snap/bin/chromium",
];

#[cfg(target_os = "macos")]
const PATH_CANDIDATES: &[&str] = &[];

/// macOS keeps browsers in app bundles; the binary sits inside `MacOS/`.
/// Checked system-wide first, then per-user, since a user install shadows
/// nothing but is the only copy on a locked-down machine.
#[cfg(target_os = "macos")]
const ABSOLUTE_CANDIDATES: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

#[cfg(target_os = "windows")]
const PATH_CANDIDATES: &[&str] = &["chrome.exe", "msedge.exe"];

#[cfg(target_os = "windows")]
const ABSOLUTE_CANDIDATES: &[&str] = &[];

/// Home-relative candidates (expanded at runtime). macOS user-installed
/// bundles; on Windows, Chrome's per-user install location.
fn home_relative_candidates() -> Vec<PathBuf> {
    let Some(home) = crate::env_util::home_dir() else {
        return Vec::new();
    };
    #[cfg(target_os = "macos")]
    let rel: &[&str] = &[
        "Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "Applications/Chromium.app/Contents/MacOS/Chromium",
        "Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        "Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ];
    #[cfg(target_os = "windows")]
    let rel: &[&str] = &[
        "AppData/Local/Google/Chrome/Application/chrome.exe",
        "AppData/Local/Chromium/Application/chrome.exe",
        "AppData/Local/BraveSoftware/Brave-Browser/Application/brave.exe",
    ];
    #[cfg(all(unix, not(target_os = "macos")))]
    let rel: &[&str] = &[];
    rel.iter().map(|r| home.join(r)).collect()
}

/// Windows program-files candidates. Edge ships with Windows 10+ and is
/// Chromium, so coverage on that platform is effectively total — which is why
/// the not-found copy there must not tell the user to install Chrome.
#[cfg(target_os = "windows")]
fn windows_program_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)"] {
        let Ok(base) = std::env::var(var) else {
            continue;
        };
        for rel in [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            r"Chromium\Application\chrome.exe",
        ] {
            out.push(PathBuf::from(&base).join(rel));
        }
    }
    out
}

/// The browser's version, e.g. "Google Chrome 151.0.7922.137", when the
/// binary is a Chromium-family browser.
pub fn verify(path: &Path) -> Result<String, String> {
    #[cfg(windows)]
    let version = version_resource(path)?;
    #[cfg(not(windows))]
    let version = run_version(path)?;
    chromium_version(path, version)
}

/// `version`, when it names a Chromium-family browser.
fn chromium_version(path: &Path, version: String) -> Result<String, String> {
    if version.is_empty() {
        return Err(format!("{} reported no version", path.display()));
    }
    if !CHROMIUM_MARKERS.iter().any(|m| version.contains(m)) {
        return Err(format!(
            "{} is not a Chromium-based browser (reported \"{}\")",
            path.display(),
            version
        ));
    }
    Ok(version)
}

/// The first line `--version` prints.
///
/// This is the step that makes detection trustworthy. A `chromium` on `PATH`
/// can be a wrapper script pointing at a snap that isn't installed, which
/// exists, is executable, and hangs — hence the timeout and the marker check
/// rather than trusting the filename.
#[cfg(not(windows))]
fn run_version(path: &Path) -> Result<String, String> {
    let mut child = Command::new(path)
        .arg("--version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("could not run {}: {}", path.display(), e))?;

    let deadline = std::time::Instant::now() + VERSION_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                return Err(format!("{} did not respond to --version", path.display()));
            }
            Err(e) => return Err(format!("{} failed: {}", path.display(), e)),
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("{} failed: {}", path.display(), e))?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string())
}

/// "<ProductName> <ProductVersion>" from the executable's version resource,
/// read without running it.
#[cfg(windows)]
fn version_resource(path: &Path) -> Result<String, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };

    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    if !path.is_file() {
        return Err(format!("could not run {}: no such file", path.display()));
    }
    let file = wide(path.as_os_str());
    let none = || format!("{} has no version information", path.display());
    let mut ignored = 0u32;
    // SAFETY: `file` is NUL-terminated; the buffer is the size the call asked for.
    let size = unsafe { GetFileVersionInfoSizeW(file.as_ptr(), &mut ignored) };
    if size == 0 {
        return Err(none());
    }
    let mut block = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(file.as_ptr(), 0, size, block.as_mut_ptr().cast()) } == 0 {
        return Err(none());
    }
    // One value from the block: a pointer into it and a length.
    let query = |key: &str| -> Option<(*const u8, u32)> {
        let key = wide(std::ffi::OsStr::new(key));
        let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        // SAFETY: `block` outlives every pointer read from it here.
        let ok = unsafe { VerQueryValueW(block.as_ptr().cast(), key.as_ptr(), &mut ptr, &mut len) };
        (ok != 0 && !ptr.is_null() && len > 0).then_some((ptr as *const u8, len))
    };
    let (ptr, len) = query("\\VarFileInfo\\Translation").ok_or_else(none)?;
    if len < 4 {
        return Err(none());
    }
    // SAFETY: at least one (language, code page) pair, as `len` says.
    let (lang, page) = unsafe {
        let pair = ptr as *const u16;
        (pair.read_unaligned(), pair.add(1).read_unaligned())
    };
    let text = |name: &str| -> Option<String> {
        let (ptr, len) = query(&format!("\\StringFileInfo\\{lang:04x}{page:04x}\\{name}"))?;
        // SAFETY: `len` UTF-16 units, the last of them usually the NUL.
        let units = unsafe { std::slice::from_raw_parts(ptr as *const u16, len as usize) };
        let s = String::from_utf16_lossy(units);
        Some(s.trim_end_matches('\0').trim().to_string())
    };
    let product = text("ProductName").unwrap_or_default();
    let version = text("ProductVersion").unwrap_or_default();
    Ok(format!("{product} {version}").trim().to_string())
}

/// Resolve an executable name against `PATH`.
fn which(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Locate a usable browser: override, then per-OS candidates, each verified.
///
/// `override_path` comes from settings. An override that fails verification is
/// reported as an override error rather than silently falling through to
/// detection — a user who typed a path deserves to hear that it was wrong, not
/// to wonder why a different browser is being driven.
pub fn detect(override_path: Option<&str>) -> DetectionResult {
    let mut searched: Vec<String> = Vec::new();
    let mut override_error = None;

    let explicit = override_path
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        // `HARUSPEX_BROWSER_PATH`, checked before any detection.
        .or_else(crate::env_util::browser_path_override);

    if let Some(path) = explicit {
        searched.push(path.clone());
        match verify(Path::new(&path)) {
            Ok(version) => {
                return Ok(DetectedBrowser {
                    path,
                    version,
                    from_override: true,
                    override_error: None,
                })
            }
            Err(e) => override_error = Some(e),
        }
    }

    let mut candidates: Vec<PathBuf> = PATH_CANDIDATES.iter().filter_map(|n| which(n)).collect();
    candidates.extend(ABSOLUTE_CANDIDATES.iter().map(PathBuf::from));
    candidates.extend(home_relative_candidates());
    #[cfg(target_os = "windows")]
    candidates.extend(windows_program_candidates());

    for candidate in candidates {
        if !candidate.is_file() {
            continue;
        }
        let shown = candidate.display().to_string();
        if searched.contains(&shown) {
            continue;
        }
        searched.push(shown.clone());
        if let Ok(version) = verify(&candidate) {
            return Ok(DetectedBrowser {
                path: shown,
                version,
                from_override: false,
                override_error,
            });
        }
    }

    // Nothing on disk matched; still report the names we looked for so the UI
    // can say more than "not found".
    if searched.is_empty() {
        searched.extend(PATH_CANDIDATES.iter().map(|s| s.to_string()));
        searched.extend(ABSOLUTE_CANDIDATES.iter().map(|s| s.to_string()));
    }
    Err(BrowserDetectionFailure {
        searched,
        override_error,
    })
}

/// A platform with no candidates could never detect a browser, and the mistake
/// would be a `cfg` block added without a list — invisible until someone runs
/// that build. Compile-time, because it is knowable at compile time.
const _: () = assert!(
    PATH_CANDIDATES.len() + ABSOLUTE_CANDIDATES.len() > 0,
    "this platform has no browser candidates to search"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_must_name_a_chromium_browser() {
        let p = Path::new("browser");
        for ok in [
            "Google Chrome 151.0.7922.137",
            "Microsoft Edge 150.0",
            "Chromium 153.0",
            "Brave Browser 1.80",
        ] {
            assert_eq!(chromium_version(p, ok.into()).as_deref(), Ok(ok));
        }
        assert!(chromium_version(p, "Mozilla Firefox 140.0".into())
            .unwrap_err()
            .contains("not a Chromium"));
        assert!(chromium_version(p, String::new())
            .unwrap_err()
            .contains("no version"));
    }

    /// Read from the file, never run: Notepad would open a window.
    #[cfg(windows)]
    #[test]
    fn on_windows_the_version_comes_from_the_file() {
        let notepad = Path::new(r"C:\Windows\System32\notepad.exe");
        let err = verify(notepad).expect_err("notepad is not a browser");
        assert!(
            err.contains("not a Chromium") && err.contains("Microsoft"),
            "{err}"
        );
        let me = std::env::current_exe().unwrap();
        assert!(verify(&me).unwrap_err().contains("no version information"));
    }

    /// A binary that exists and runs is not necessarily a browser we can drive.
    #[test]
    fn verify_rejects_a_non_browser() {
        let sh = Path::new("/bin/echo");
        if !sh.is_file() {
            return; // not on this platform; nothing to assert
        }
        // `echo --version` prints "--version", which carries no marker.
        let err = verify(sh).expect_err("echo must not pass as a browser");
        assert!(
            err.contains("not a Chromium-based browser") || err.contains("reported no version"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn verify_reports_a_missing_binary_rather_than_panicking() {
        let err = verify(Path::new("/nonexistent/browser-xyz")).expect_err("must fail");
        assert!(err.contains("could not run"), "unexpected error: {err}");
    }

    /// The failure has to carry where it looked; "not found" alone turns every
    /// support question into a guessing game.
    #[test]
    fn failure_lists_the_locations_searched() {
        // An override that cannot verify: detection continues, but the override
        // error is preserved so a stale setting reads as a broken setting.
        // On a machine with a real browser, detection finds it, and still
        // says the override was wrong.
        match detect(Some("/nonexistent/browser-xyz")) {
            Err(failure) => {
                assert!(!failure.searched.is_empty());
                assert!(failure.override_error.is_some());
            }
            Ok(found) => {
                assert!(!found.from_override);
                assert!(
                    found.override_error.is_some(),
                    "a broken override went unmentioned"
                );
            }
        }
    }
}
