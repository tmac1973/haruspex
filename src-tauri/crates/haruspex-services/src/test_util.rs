//! Helpers shared by the unit tests.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A scratch directory unique to one test, removed when it drops. Its path
/// is canonical, as `src-tauri/src/test_util.rs` makes the app's.
pub struct TestDir {
    path: PathBuf,
    _dir: tempfile::TempDir,
}

pub fn temp_dir(name: &str) -> TestDir {
    let dir = tempfile::Builder::new()
        .prefix(&format!("haruspex_{name}_"))
        .tempdir()
        .unwrap();
    let path = crate::file_util::strip_verbatim(&dir.path().canonicalize().unwrap());
    TestDir { path, _dir: dir }
}

impl Deref for TestDir {
    type Target = PathBuf;

    fn deref(&self) -> &PathBuf {
        &self.path
    }
}

impl AsRef<std::path::Path> for TestDir {
    fn as_ref(&self) -> &std::path::Path {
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
    crate::env_util::sanitize_child_env(&mut cmd);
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

/// A script that runs as `name` in `dir`.
///
/// On Unix the script is put in place by `install`, a child process, so this
/// process never holds a write fd on it. Writing it here would race the other
/// tests' spawns: a child forked while the fd is open keeps a copy until it
/// execs, and running the script then fails with ETXTBSY.
pub fn make_exe(dir: &Path, name: &str, script: &str) -> PathBuf {
    let path = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    #[cfg(unix)]
    {
        let src = dir.join(format!(".{name}.src"));
        std::fs::write(&src, script).unwrap();
        let status = std::process::Command::new("install")
            .args(["-m", "755"])
            .arg(&src)
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success(), "install {}", path.display());
        std::fs::remove_file(&src).unwrap();
    }
    #[cfg(not(unix))]
    std::fs::write(&path, script).unwrap();
    path
}

/// Whether the render `cmd` runs with melt succeeds. melt can hang as it
/// starts (`video::tasks::START_LIMIT` says why), so each of three starts has
/// a limit, far above what any test's render takes.
pub async fn melt_renders(cmd: impl Into<tokio::process::Command>) -> bool {
    let mut cmd = cmd.into();
    cmd.kill_on_drop(true);
    for _ in 0..3 {
        if let Ok(status) = tokio::time::timeout(Duration::from_secs(120), cmd.status()).await {
            return status.unwrap().success();
        }
        eprintln!("melt hung; starting it again");
    }
    panic!("melt hung three times");
}
