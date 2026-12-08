//! The files a running 3D delegate owns (`code::delegate_3d`). It writes
//! straight into the session's folder, so while it works any other write to
//! its build module, animation module or .glb is refused: the main agent's,
//! another session's on the same folder, or a second delegate's. Its own
//! writes pass, since they come from its own session.
//!
//! Keyed by the folder and the path in it, so sessions sharing a folder see
//! each other's holds. Each hold is given back when its run ends, however it
//! ends (the [`Hold`] is dropped). Mirrors the window's `delegateHolds.ts`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::sync_util::LockExt;

/// A path as the project names it: relative to `folder`, forward slashes, no
/// `./`. None when it is outside the folder (an absolute path elsewhere, or
/// one with `..`). The window's `writableKey`.
pub fn project_key(raw: &str, folder: &str) -> Option<String> {
    let slashed = raw.trim().replace('\\', "/");
    if slashed.is_empty() || slashed.split('/').any(|seg| seg == "..") {
        return None;
    }
    let root = folder_key(folder);
    let rel = if slashed.starts_with('/') || is_drive_path(&slashed) {
        let inside = slashed.strip_prefix(&root)?;
        inside.strip_prefix('/')?.to_string()
    } else {
        slashed
    };
    let parts: Vec<&str> = rel
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn is_drive_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// A folder as the holds name it: forward slashes, no trailing one.
fn folder_key(folder: &str) -> String {
    folder.replace('\\', "/").trim_end_matches('/').to_string()
}

struct Held {
    label: String,
    /// The session whose writes pass: the delegate's own.
    session: String,
    token: u64,
}

fn held() -> &'static Mutex<HashMap<String, Held>> {
    static HELD: OnceLock<Mutex<HashMap<String, Held>>> = OnceLock::new();
    HELD.get_or_init(Default::default)
}

fn key(folder: &str, rel: &str) -> String {
    format!("{}/{rel}", folder_key(folder))
}

/// Files held for one delegate run; given back when dropped.
pub struct Hold {
    keys: Vec<String>,
    token: u64,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut map = held().lock_or_recover();
        for k in &self.keys {
            if map.get(k).is_some_and(|h| h.token == self.token) {
                map.remove(k);
            }
        }
    }
}

/// Hold `rel_paths` (project keys) in `folder` for the delegate `label`,
/// whose session `session` may still write them.
pub fn hold_files(folder: &str, rel_paths: &[String], label: &str, session: &str) -> Hold {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let token = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let keys: Vec<String> = rel_paths.iter().map(|p| key(folder, p)).collect();
    let mut map = held().lock_or_recover();
    for k in &keys {
        map.insert(
            k.clone(),
            Held {
                label: label.to_string(),
                session: session.to_string(),
                token,
            },
        );
    }
    Hold { keys, token }
}

/// The label of the delegate holding `rel` in `folder`, or None.
pub fn holding(folder: &str, rel: &str) -> Option<String> {
    held()
        .lock_or_recover()
        .get(&key(folder, rel))
        .map(|h| h.label.clone())
}

/// What a write to a held file is told.
pub fn held_file_refusal(rel: &str, label: &str) -> String {
    format!(
        "{rel} belongs to the 3D delegate \"{label}\", which is still working on it. Wait for its report; to change the asset, call delegate_3d again with the same path once it has finished."
    )
}

/// Why `session` may not write `paths` (as a tool names them) in `folder`:
/// one is held by a delegate that is not this session. None when it may.
pub fn held_refusal(folder: &str, paths: &[String], session: &str) -> Option<String> {
    let map = held().lock_or_recover();
    paths.iter().find_map(|p| {
        let rel = project_key(p, folder)?;
        let h = map.get(&key(folder, &rel))?;
        (h.session != session).then(|| held_file_refusal(&rel, &h.label))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_path_inside_the_folder_relative_to_it() {
        assert_eq!(
            project_key("assets/crate.glb", "/p").as_deref(),
            Some("assets/crate.glb")
        );
        assert_eq!(
            project_key("./assets//crate.glb", "/p").as_deref(),
            Some("assets/crate.glb")
        );
        assert_eq!(
            project_key("/p/assets/crate.glb", "/p/").as_deref(),
            Some("assets/crate.glb")
        );
        assert_eq!(
            project_key("assets\\crate.glb", "/p").as_deref(),
            Some("assets/crate.glb")
        );
        assert_eq!(
            project_key("C:\\work\\p\\a.glb", "C:\\work\\p").as_deref(),
            Some("a.glb")
        );
    }

    #[test]
    fn has_no_name_for_a_path_outside_the_folder() {
        assert_eq!(project_key("/elsewhere/a.glb", "/p"), None);
        assert_eq!(project_key("/pp/a.glb", "/p"), None);
        assert_eq!(project_key("../a.glb", "/p"), None);
        assert_eq!(project_key("a/../../b.glb", "/p"), None);
        assert_eq!(project_key("", "/p"), None);
        assert_eq!(project_key("/p", "/p"), None);
    }

    #[test]
    fn refuses_others_writes_to_held_files_until_the_hold_ends() {
        let folder = "/holds-test/proj";
        let hold = hold_files(
            folder,
            &["assets/crate.js".into(), "assets/crate.glb".into()],
            "Crate",
            "s#subtask-1",
        );
        assert_eq!(
            holding(folder, "assets/crate.glb").as_deref(),
            Some("Crate")
        );
        let why = held_refusal(folder, &["./assets/crate.glb".into()], "s").unwrap();
        assert!(why.starts_with("assets/crate.glb belongs to the 3D delegate \"Crate\""));
        // Its own writes pass; files it doesn't hold, and other folders, too.
        assert_eq!(
            held_refusal(folder, &["assets/crate.glb".into()], "s#subtask-1"),
            None
        );
        assert_eq!(held_refusal(folder, &["assets/other.js".into()], "s"), None);
        assert_eq!(
            held_refusal("/holds-test/other", &["assets/crate.glb".into()], "s"),
            None
        );
        drop(hold);
        assert_eq!(holding(folder, "assets/crate.glb"), None);
        assert_eq!(
            held_refusal(folder, &["assets/crate.glb".into()], "s"),
            None
        );
    }

    #[test]
    fn a_newer_hold_on_the_same_file_outlives_an_older_ones_end() {
        let folder = "/holds-test/again";
        let first = hold_files(folder, &["a.js".into()], "One", "x");
        let second = hold_files(folder, &["a.js".into()], "Two", "y");
        drop(first);
        assert_eq!(holding(folder, "a.js").as_deref(), Some("Two"));
        drop(second);
        assert_eq!(holding(folder, "a.js"), None);
    }
}
