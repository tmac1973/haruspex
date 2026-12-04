//! Resolving a path a tool was given inside the folder it may reach: the one
//! rule core's file tools (`tools/native/fs.rs`) and the app's
//! (`src/fs_tools/path.rs`) both keep.

use std::path::{Component, Path, PathBuf};

/// The refusal for a path outside the folder. The window turns it into advice
/// for the model (`OUTSIDE_FOLDER` in `src/lib/agent/tools/_helpers.ts`).
pub const ESCAPES_WORKDIR: &str = "path escapes working directory";

/// Resolve `path` to where the operating system would put it, even when its
/// last components do not exist yet.
///
/// The nearest ancestor that exists is canonicalized, so a link anywhere in
/// the prefix (`ws/link/new.txt`, `link -> ~/.ssh`) is followed before the
/// caller checks containment. "Exists" is asked without following links: a
/// link whose target is missing still exists as a link, and a write through it
/// would create that target wherever it points, so such a path is refused.
/// The part that doesn't exist may hold only plain names: a `..` there would
/// never be seen by `canonicalize`.
pub fn resolve_with_existing_ancestor(path: &Path) -> Result<PathBuf, String> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Ok(canon);
    }
    let cannot_resolve = || format!("cannot resolve path '{}'", path.display());
    let mut existing = path;
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while existing.as_os_str().is_empty() || existing.symlink_metadata().is_err() {
        let last = existing
            .components()
            .next_back()
            .ok_or_else(cannot_resolve)?;
        let Component::Normal(name) = last else {
            return Err(ESCAPES_WORKDIR.into());
        };
        tail.push(name.to_os_string());
        existing = existing.parent().ok_or_else(cannot_resolve)?;
    }
    let mut resolved = std::fs::canonicalize(existing).map_err(|_| {
        format!(
            "'{}' is a link to something that does not exist",
            existing.display()
        )
    })?;
    for seg in tail.into_iter().rev() {
        resolved.push(seg);
    }
    Ok(resolved)
}

/// `raw` resolved inside `root`, which it may not leave.
///
/// `raw` is relative to `root`, or absolute and inside it; `""` and `"."` are
/// `root` itself. A `..` anywhere is refused before anything is resolved,
/// splitting on both separators: on Windows `canonicalize` gives a verbatim
/// `\\?\` path, and a forward-slash tail joined to it doesn't normalize, so a
/// `..` can hide inside what `Path` takes for one component. Links are
/// followed (see [`resolve_with_existing_ancestor`]) before the containment
/// check, so none leads out.
pub fn resolve_within(root: &Path, raw: &str) -> Result<PathBuf, String> {
    let canon_root = std::fs::canonicalize(root)
        .map_err(|e| format!("Failed to canonicalize working directory: {e}"))?;
    if raw.is_empty() || raw == "." {
        return Ok(canon_root);
    }
    if raw.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(ESCAPES_WORKDIR.into());
    }
    let candidate = Path::new(raw);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        canon_root.join(candidate)
    };
    let resolved = resolve_with_existing_ancestor(&joined)?;
    if !resolved.starts_with(&canon_root) {
        return Err(ESCAPES_WORKDIR.into());
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let canon = std::fs::canonicalize(dir.path()).unwrap();
        (dir, canon)
    }

    #[test]
    fn a_path_inside_resolves_whether_or_not_it_exists() {
        let (_dir, root) = root();
        std::fs::write(root.join("a.txt"), "x").unwrap();
        assert_eq!(resolve_within(&root, "a.txt").unwrap(), root.join("a.txt"));
        assert_eq!(
            resolve_within(&root, "new/dir/b.txt").unwrap(),
            root.join("new/dir/b.txt")
        );
        assert_eq!(resolve_within(&root, ".").unwrap(), root);
        assert_eq!(resolve_within(&root, "").unwrap(), root);
        let abs = root.join("a.txt");
        assert_eq!(resolve_within(&root, abs.to_str().unwrap()).unwrap(), abs);
    }

    #[test]
    fn a_path_that_leaves_is_refused() {
        let (_dir, root) = root();
        std::fs::create_dir(root.join("sub")).unwrap();
        for raw in ["../x", "sub/../../x", "sub\\..\\x", "/etc/passwd"] {
            assert_eq!(
                resolve_within(&root, raw).unwrap_err(),
                ESCAPES_WORKDIR,
                "{raw}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_is_refused_and_a_dangling_one_too() {
        let (_dir, root) = root();
        let (_outside_dir, outside) = self::root();
        std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
        assert_eq!(
            resolve_within(&root, "out/new.txt").unwrap_err(),
            ESCAPES_WORKDIR
        );
        // A write through a link to nothing would create its target wherever
        // it points.
        std::os::unix::fs::symlink(outside.join("missing"), root.join("dangling")).unwrap();
        assert!(resolve_within(&root, "dangling")
            .unwrap_err()
            .contains("link to something that does not exist"));
        assert!(resolve_within(&root, "dangling/x.txt").is_err());
    }
}
