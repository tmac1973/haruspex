//! Helpers shared by the unit tests.

use std::ops::Deref;
use std::path::{Path, PathBuf};

/// A scratch directory unique to one test, removed when it drops.
///
/// `tempfile` picks the name, so two `cargo test` runs at once (one per git
/// worktree) never share a directory and none pile up in the system temp dir.
/// It derefs to its path, so a test uses it where it would use a `PathBuf`;
/// keep it alive for as long as the directory is needed.
pub struct TestDir {
    path: PathBuf,
    _dir: tempfile::TempDir,
}

/// Make a fresh, empty directory; `name` only labels it for a human looking
/// in the temp dir. The path is canonical (no `/tmp` → `/private/tmp` symlink
/// on macOS, no `\\?\` on Windows) because many tests compare it with paths
/// the code under test has canonicalised.
pub fn temp_dir(name: &str) -> TestDir {
    let dir = tempfile::Builder::new()
        .prefix(&format!("haruspex_{name}_"))
        .tempdir()
        .unwrap();
    let path = crate::fs_tools::path::strip_verbatim(&dir.path().canonicalize().unwrap());
    TestDir { path, _dir: dir }
}

impl Deref for TestDir {
    type Target = PathBuf;

    fn deref(&self) -> &PathBuf {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

/// For APIs that take `impl Into<PathBuf>`.
impl From<&TestDir> for PathBuf {
    fn from(dir: &TestDir) -> PathBuf {
        dir.path.clone()
    }
}

/// A system program for a test to run, cleaned of an AppImage's environment
/// as the app's own spawns are, so the real-tool tests can run inside one.
pub fn host_command(program: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    crate::env_util::sanitize_appimage_env(&mut cmd);
    cmd
}

/// Whether `program` is on PATH and answers `-version`, for a real-tool test
/// to skip on a machine without it (the Windows and macOS runners have no
/// ffmpeg).
pub fn host_has(program: &str) -> bool {
    host_command(program)
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Fails unless `url` names a 40-hex commit after `resolve/`. A download on
/// `main` breaks a shipped release when upstream re-uploads a file under the
/// same name, because the hash built into the release goes stale (#1649).
pub fn assert_pins_a_revision(url: &str) {
    let rev = url
        .split("/resolve/")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default();
    assert!(
        rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()),
        "{url} must name a commit sha after resolve/, not {rev:?}"
    );
}

/// For each `(url, size, sha256)`, whether Hugging Face still serves that
/// file at that size and hash: one line per mismatch, empty when all match.
/// It stops at the redirect, whose `x-linked-size` and `x-linked-etag` (the
/// LFS oid, which is the file's sha256) describe the file without fetching
/// it. The same check as `haruspex-core`'s catalog test, for the downloads
/// this crate declares; the `Model registry drift` workflow runs both.
pub async fn hf_drift(targets: &[(&str, u64, &str)]) -> Vec<String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut checked = std::collections::HashSet::new();
    let mut failures = Vec::new();
    for &(url, expected_size, expected_sha) in targets {
        if !checked.insert(url) {
            continue;
        }
        let resp = match client.head(url).send().await {
            Ok(r) => r,
            Err(e) => {
                failures.push(format!("{url}: request failed: {e}"));
                continue;
            }
        };
        if !(resp.status().is_success() || resp.status().is_redirection()) {
            failures.push(format!("{url}: HTTP {}", resp.status()));
            continue;
        }
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.trim_matches('"').to_string())
        };
        let size = header("x-linked-size")
            .or_else(|| header("content-length"))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        if size != expected_size {
            failures.push(format!("{url}: declared {expected_size}, upstream {size}"));
        }
        let sha = header("x-linked-etag").unwrap_or_default();
        if sha != expected_sha {
            failures.push(format!(
                "{url}: declared sha256 {expected_sha}, upstream {sha}"
            ));
        }
    }
    failures
}
