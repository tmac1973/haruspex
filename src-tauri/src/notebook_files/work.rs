//! Each notebook's scratch folder, `<app_data>/notebook_work/<id>`: the
//! working folder a notebook's agent chat writes files in (a deck, a
//! spreadsheet) when the user has not picked one. What the agent keeps goes
//! into the notebook as an attachment card, which copies it into the file
//! store, so a scratch folder holds nothing a card needs. `sweep` removes
//! the folders of notebooks that are gone.

use crate::blob_cache;
use crate::db::Database;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

pub fn root(app: &AppHandle) -> Result<PathBuf, String> {
    blob_cache::cache_dir(app, "notebook_work", "notebook work")
}

/// A notebook id as `new_id` makes them: short, lowercase hex. The
/// path-traversal guard: nothing else is ever joined to the root.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The scratch folder for `id`, made if it is not there yet.
pub fn dir_for(root: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_valid_id(id) {
        return Err(format!("{id} is not a notebook id."));
    }
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Remove the scratch folders of notebooks that no longer exist (purged,
/// or never there), and anything else in the root. Run at startup, after
/// the Trash purge.
pub fn sweep(db: &Database, root: &Path) -> Result<(), String> {
    let entries = std::fs::read_dir(root).map_err(|e| format!("Could not scan {root:?}: {e}"))?;
    let names: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
        .collect();
    let ids: Vec<String> = names
        .iter()
        .filter(|(n, p)| is_valid_id(n) && p.is_dir())
        .map(|(n, _)| n.clone())
        .collect();
    let present = db.notebook_ids_present(&ids)?;
    for (name, path) in names {
        if present.contains(&name) {
            continue;
        }
        let removed = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(e) = removed {
            log::warn!("could not remove notebook work folder {name}: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn ids_are_short_hex_only() {
        assert!(is_valid_id("a1b2c3d4"));
        for bad in [
            "",
            "..",
            "../x",
            "a/b",
            "/etc",
            "a1b2 c3",
            "zz",
            &"a".repeat(33),
        ] {
            assert!(!is_valid_id(bad), "{bad:?} passed");
        }
    }

    #[test]
    fn dir_for_makes_the_folder_and_refuses_paths() {
        let root = temp_dir("nb-work");
        let dir = dir_for(&root, "abcd1234").unwrap();
        assert!(dir.is_dir());
        assert_eq!(dir, root.join("abcd1234"));
        assert!(dir_for(&root, "../abcd").is_err());
        assert!(!root.parent().unwrap().join("abcd").exists());
    }

    #[test]
    fn sweep_keeps_live_notebooks_and_removes_the_rest() {
        let db = Database::open_in_memory();
        let nb = db.notebook_create("Keep", &[]).unwrap();
        let root = temp_dir("nb-work-sweep");
        let kept = dir_for(&root, &nb.id).unwrap();
        std::fs::write(kept.join("deck.pptx"), b"x").unwrap();
        let gone = dir_for(&root, "deadbeef").unwrap();
        std::fs::write(gone.join("old.pptx"), b"x").unwrap();
        std::fs::write(root.join("stray.txt"), b"x").unwrap();

        sweep(&db, &root).unwrap();

        assert!(kept.join("deck.pptx").is_file());
        assert!(!gone.exists());
        assert!(!root.join("stray.txt").exists());
    }
}
