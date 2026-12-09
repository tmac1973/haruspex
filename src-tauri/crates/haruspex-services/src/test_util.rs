//! Helpers shared by the unit tests.

use std::ops::Deref;
use std::path::PathBuf;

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
