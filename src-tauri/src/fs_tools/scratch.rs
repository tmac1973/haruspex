//! The model's scratch folder: one place outside the working directory where
//! the file tools may read and write.
//!
//! A model wants somewhere to put its own temporary files — a probe script,
//! a command's captured output, a commit message for `git commit -F`. The
//! working directory is the wrong place (it ends up in the user's project,
//! and tidying it up needs an `rm` the risk gate stops), and `/tmp` is shared
//! with every other app on the machine. So the app keeps a folder of its own,
//! `<app cache dir>/scratch/`, and [`resolve_in_workdir`] accepts an absolute
//! path inside it. The frontend gives each working directory a subfolder of
//! it (`src/lib/agent/scratch.ts`) and names that in the prompt.
//!
//! Subfolders nobody has touched for [`KEEP_FOR`] are removed at startup, so
//! the model never has to clean up after itself.
//!
//! [`resolve_in_workdir`]: super::path::resolve_in_workdir

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

/// How long an untouched subfolder is kept.
const KEEP_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The scratch root, canonicalized; unset until [`init`] runs (and in tests
/// that don't set it), when no path counts as scratch.
static ROOT: OnceLock<PathBuf> = OnceLock::new();

/// Create the scratch root under `cache_dir`, remove stale subfolders, and
/// remember it. Called once at startup; a failure leaves scratch off.
pub fn init(cache_dir: &Path) {
    let dir = cache_dir.join("scratch");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!("scratch folder {}: {e}", dir.display());
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    prune(&dir, SystemTime::now());
    match dir.canonicalize() {
        Ok(canonical) => {
            let _ = ROOT.set(canonical);
        }
        Err(e) => log::warn!("scratch folder {}: {e}", dir.display()),
    }
}

/// The scratch root, when there is one.
pub fn root() -> Option<&'static Path> {
    ROOT.get().map(PathBuf::as_path)
}

/// Whether `canonical` (already resolved, symlinks and all) lies inside a
/// subfolder of the scratch root. The root itself is not scratch: each
/// working directory gets its own subfolder.
pub fn contains(canonical: &Path) -> bool {
    root().is_some_and(|r| within(r, canonical))
}

fn within(root: &Path, canonical: &Path) -> bool {
    canonical.starts_with(root) && canonical != root
}

/// Remove each subfolder of `dir` whose newest entry is older than
/// [`KEEP_FOR`]. Best effort: anything that can't be read is left alone.
fn prune(dir: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Some(newest) = newest_mtime(&path) else {
            continue;
        };
        if now.duration_since(newest).is_ok_and(|age| age > KEEP_FOR) {
            if let Err(e) = std::fs::remove_dir_all(&path) {
                log::warn!("scratch folder {}: {e}", path.display());
            }
        }
    }
}

/// The newest modification time among `dir` and everything under it.
fn newest_mtime(dir: &Path) -> Option<SystemTime> {
    let mut newest = std::fs::symlink_metadata(dir).ok()?.modified().ok()?;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if let Ok(m) = meta.modified() {
                newest = newest.max(m);
            }
            // `DirEntry::metadata` doesn't follow symlinks, so a link out of
            // the folder is never walked.
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Some(newest)
}

/// The scratch root, for the frontend to build each working directory's
/// subfolder from. Null when it couldn't be created.
#[tauri::command]
pub fn agent_scratch_root() -> Option<String> {
    root().map(|r| {
        super::path::strip_verbatim(r)
            .to_string_lossy()
            .into_owned()
    })
}

/// Point the scratch root at a folder of this test process's own, once, and
/// return it. Every test that needs scratch shares it, since the root can be
/// set only once per process.
#[cfg(test)]
pub(crate) fn test_root() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    let dir = DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("haruspex-scratch-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    });
    let _ = ROOT.set(dir.canonicalize().unwrap());
    root().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_tools::path::resolve_in_workdir;

    #[test]
    fn the_path_check_reaches_scratch_and_nowhere_else_outside() {
        let root = test_root();
        let work = tempfile::tempdir().unwrap();
        let sub = root.join("proj-0000abcd");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("msg.txt"), "m").unwrap();

        let existing = sub.join("msg.txt");
        assert_eq!(
            resolve_in_workdir(work.path(), existing.to_str().unwrap()).unwrap(),
            existing
        );
        // A file the write will create, in a subfolder that doesn't exist yet.
        let new = root.join("proj-1111/deep/probe.py");
        assert_eq!(
            resolve_in_workdir(work.path(), new.to_str().unwrap()).unwrap(),
            new
        );
        // The root itself, a climb out of it, and a link out of it are not scratch.
        assert!(resolve_in_workdir(work.path(), root.to_str().unwrap()).is_err());
        let climb = format!("{}/proj-0000abcd/../../x", root.display());
        assert!(resolve_in_workdir(work.path(), &climb).is_err());
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), sub.join("out")).unwrap();
            let via = sub.join("out/secret.txt");
            assert!(resolve_in_workdir(work.path(), via.to_str().unwrap()).is_err());
        }
        // A relative path is still the working directory's.
        assert!(resolve_in_workdir(work.path(), "proj-0000abcd/msg.txt")
            .is_ok_and(|p| p.starts_with(work.path().canonicalize().unwrap())));
    }

    #[test]
    fn the_root_itself_is_not_scratch() {
        let root = Path::new("/c/scratch");
        assert!(!within(root, root));
        assert!(within(root, Path::new("/c/scratch/proj-1a2b/msg.txt")));
        assert!(!within(root, Path::new("/c/scratchy/msg.txt")));
        assert!(!within(root, Path::new("/c/db.sqlite")));
    }

    #[test]
    fn prune_removes_only_stale_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join("old");
        let fresh = dir.path().join("new");
        std::fs::create_dir_all(stale.join("deep")).unwrap();
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::write(stale.join("deep/a.txt"), "a").unwrap();
        std::fs::write(fresh.join("b.txt"), "b").unwrap();
        std::fs::write(dir.path().join("loose.txt"), "c").unwrap();

        // Everything was just written; pretend it is eight days later, but
        // touch `new` so it counts as used today.
        let later = SystemTime::now() + Duration::from_secs(8 * 24 * 60 * 60);
        let f = std::fs::File::options()
            .write(true)
            .open(fresh.join("b.txt"))
            .unwrap();
        f.set_modified(later).unwrap();

        prune(dir.path(), later);
        assert!(!stale.exists());
        assert!(fresh.join("b.txt").exists());
        assert!(dir.path().join("loose.txt").exists());
    }

    #[test]
    fn a_week_old_folder_with_a_fresh_file_deep_inside_stays() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("proj");
        std::fs::create_dir_all(sub.join("a/b")).unwrap();
        std::fs::write(sub.join("a/b/c.txt"), "c").unwrap();
        prune(dir.path(), SystemTime::now());
        assert!(sub.join("a/b/c.txt").exists());
    }
}
