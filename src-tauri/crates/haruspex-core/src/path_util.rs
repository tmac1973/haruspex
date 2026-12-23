//! Resolving a path a tool was given inside the folder it may reach: the one
//! rule core's file tools (`tools/native/fs.rs`) and the app's
//! (`src/fs_tools/path.rs`) both keep.
//!
//! A Code session the user let out of its folder (Settings → Code → Files
//! outside the folder, or the session's own switch) runs its tool calls in
//! [`with_folder_unconfined`]: there a path may lead anywhere.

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

/// `path`, or the first of `name-2.ext`, `name-3.ext`, … beside it that
/// `taken` says is free: what "Keep both" writes to.
pub fn free_name(
    path: &str,
    taken: impl Fn(&str) -> Result<bool, String>,
) -> Result<String, String> {
    if !taken(path)? {
        return Ok(path.to_string());
    }
    let named = Path::new(path);
    let stem = named.file_stem().and_then(|s| s.to_str()).unwrap_or(path);
    let ext = named
        .extension()
        .and_then(|s| s.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let parent = named
        .parent()
        .and_then(|p| p.to_str())
        .filter(|p| !p.is_empty())
        .map(|p| format!("{}/", p.trim_end_matches('/')))
        .unwrap_or_default();
    for n in 2..=1000 {
        let candidate = format!("{parent}{stem}-{n}{ext}");
        if !taken(&candidate)? {
            return Ok(candidate);
        }
    }
    Err(format!(
        "Couldn't find an available filename after trying 999 variants of {path}"
    ))
}

tokio::task_local! {
    static UNCONFINED: bool;
}

/// Run `fut` with the folder limit lifted when `on`: a path given to a file
/// tool may then lead out of its folder. Code turns only, and never a server
/// user confined to their folders (`code::turn`).
pub async fn with_folder_unconfined<F: std::future::Future>(on: bool, fut: F) -> F::Output {
    UNCONFINED.scope(on, fut).await
}

/// Whether the tool call running now may reach outside its folder. False
/// outside [`with_folder_unconfined`], and so in a blocking thread a tool
/// spawned: the limit fails closed.
pub fn folder_unconfined() -> bool {
    UNCONFINED.try_with(|on| *on).unwrap_or(false)
}

/// `raw` taken from `root` when relative, with `.` and `..` worked out by
/// name, as a shell would. Both separators split a relative path, so it
/// joins a Windows verbatim root cleanly.
fn joined_lexically(root: &Path, raw: &str) -> PathBuf {
    let candidate = Path::new(raw);
    let mut out = if candidate.is_absolute() {
        PathBuf::new()
    } else {
        root.to_path_buf()
    };
    let parts: Vec<Component> = if candidate.is_absolute() {
        candidate.components().collect()
    } else {
        raw.split(['/', '\\'])
            .map(|seg| match seg {
                "" | "." => Component::CurDir,
                ".." => Component::ParentDir,
                name => Component::Normal(std::ffi::OsStr::new(name)),
            })
            .collect()
    };
    for part in parts {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                // The root stays: `/..` is `/`.
                if out.parent().is_some() {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `raw` resolved from `root` with no limit on where it leads: what
/// [`resolve_within`] gives in [`with_folder_unconfined`].
pub fn resolve_unconfined(root: &Path, raw: &str) -> Result<PathBuf, String> {
    let canon_root = std::fs::canonicalize(root)
        .map_err(|e| format!("Failed to canonicalize working directory: {e}"))?;
    if raw.is_empty() || raw == "." {
        return Ok(canon_root);
    }
    if let Some(home) = home_relative(raw)? {
        return resolve_with_existing_ancestor(&home);
    }
    resolve_with_existing_ancestor(&joined_lexically(&canon_root, raw))
}

/// `raw` under the home folder when it starts with `~`, as a shell would take
/// it: the model writes home paths that way. None for any other path.
fn home_relative(raw: &str) -> Result<Option<PathBuf>, String> {
    let rest = raw
        .strip_prefix("~/")
        .or_else(|| raw.strip_prefix("~\\"))
        .or((raw == "~").then_some(""));
    let Some(rest) = rest else {
        return Ok(None);
    };
    let home = crate::host_util::home_dir().ok_or("cannot find the home folder")?;
    Ok(Some(joined_lexically(&home, rest)))
}

/// `raw` resolved inside `root`, which it may not leave.
///
/// `raw` is relative to `root`, or absolute and inside it; `""` and `"."` are
/// `root` itself, and `~/…` is in the home folder. A `..` anywhere is refused before anything is resolved,
/// splitting on both separators: on Windows `canonicalize` gives a verbatim
/// `\\?\` path, and a forward-slash tail joined to it doesn't normalize, so a
/// `..` can hide inside what `Path` takes for one component. Links are
/// followed (see [`resolve_with_existing_ancestor`]) before the containment
/// check, so none leads out. In [`with_folder_unconfined`] it may lead out
/// ([`resolve_unconfined`]).
pub fn resolve_within(root: &Path, raw: &str) -> Result<PathBuf, String> {
    if folder_unconfined() {
        return resolve_unconfined(root, raw);
    }
    let canon_root = std::fs::canonicalize(root)
        .map_err(|e| format!("Failed to canonicalize working directory: {e}"))?;
    if raw.is_empty() || raw == "." {
        return Ok(canon_root);
    }
    if raw.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(ESCAPES_WORKDIR.into());
    }
    // `~/x` is the home folder's, here as when unconfined, so a path there is
    // refused as outside the folder rather than missing inside it.
    let candidate = Path::new(raw);
    let joined = if let Some(home) = home_relative(raw)? {
        home
    } else if candidate.is_absolute() {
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

    #[test]
    fn a_home_path_is_the_home_folders_and_so_refused_unless_inside() {
        let (_dir, root) = root();
        std::fs::create_dir(root.join("~")).unwrap();
        // A folder named `~` in the root is not where `~/x` leads.
        assert_eq!(
            resolve_within(&root, "~/x.txt").unwrap_err(),
            ESCAPES_WORKDIR
        );
        assert_eq!(resolve_within(&root, "~").unwrap_err(), ESCAPES_WORKDIR);
        // Its name with no separator after it is still a plain name.
        assert_eq!(resolve_within(&root, "~x").unwrap(), root.join("~x"));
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

    #[tokio::test]
    async fn an_unconfined_call_reaches_outside_and_a_confined_one_still_does_not() {
        let (_dir, root) = root();
        let (_outside_dir, outside) = self::root();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(outside.join("notes.txt"), "x").unwrap();
        let abs = outside.join("notes.txt");
        let abs = abs.to_str().unwrap().to_string();
        let sibling = format!(
            "sub/../../{}/notes.txt",
            outside.file_name().unwrap().to_str().unwrap()
        );
        let (a, b, inside) = with_folder_unconfined(true, async {
            (
                resolve_within(&root, &abs),
                resolve_within(&root, &sibling),
                resolve_within(&root, "sub/new.txt"),
            )
        })
        .await;
        assert_eq!(a.unwrap(), outside.join("notes.txt"));
        assert_eq!(b.unwrap(), outside.join("notes.txt"));
        assert_eq!(inside.unwrap(), root.join("sub/new.txt"));
        // Off, and outside the scope, the limit holds.
        let off = with_folder_unconfined(false, async { resolve_within(&root, &abs) }).await;
        assert_eq!(off.unwrap_err(), ESCAPES_WORKDIR);
        assert_eq!(resolve_within(&root, &abs).unwrap_err(), ESCAPES_WORKDIR);
    }
}
