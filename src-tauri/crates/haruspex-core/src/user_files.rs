//! Each server user's own file and folders (#1782): `users/<id>/` in the
//! data folder, holding `haruspex.db` (their tables, `db::split`) and the
//! folders `scope::UserPaths` names.
//!
//! A server with no users keeps everything in the data folder, as the
//! desktop does. The first time it starts with users, [`prepare`] moves
//! what is there to the first admin, who owns everything that came before
//! users, as they own the devices paired before them. Users are added with
//! the server stopped (`docs/server.md`), so this happens at a start.
//!
//! The move can be stopped at any point and redone. Until
//! `users/layout.json` is written the data folder's file still holds
//! everything, so a later start copies it again; after, the file only has
//! user rows left to empty, which a later start finishes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db::split::{INSTANCE_TABLES, USER_TABLES};
use crate::db::InstanceDb;

/// The folder every user's own folder is in.
pub const USERS_DIR: &str = "users";

/// The record that the data folder's data was moved (`users/layout.json`).
const LAYOUT_FILE: &str = "layout.json";

/// A user's own file, in their folder.
pub const USER_DB: &str = "haruspex.db";

/// What moves from the data folder into the first admin's: the folders
/// `scope::UserPaths` names, the caches, the safety copies a notebook
/// restore takes, and the record of the skills copied in.
pub const USER_FOLDERS: &[&str] = &[
    "notebook_files",
    "notebook_work",
    "notebook_backups",
    "voices",
    "skills",
    "shipped-skills.json",
    "images",
    "audio",
];

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layout {
    version: u32,
    /// Who the data folder's data went to.
    moved_to: String,
    /// Whether the data folder's file has been emptied of it.
    instance_cleared: bool,
}

/// `users/` in `data_dir`.
pub fn users_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(USERS_DIR)
}

/// Whether `id` has the shape of a user id (a lowercase hyphenated UUID),
/// so it is safe to join to a path.
pub fn is_user_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.hyphenated().to_string() == id)
}

/// `users/<id>/` in `data_dir`; an error for an id that isn't one of ours,
/// so nothing but a user id is ever joined to the path.
pub fn user_dir(data_dir: &Path, id: &str) -> Result<PathBuf, String> {
    if is_user_id(id) {
        Ok(users_dir(data_dir).join(id))
    } else {
        Err(format!("{id} is not a user id."))
    }
}

fn layout_path(data_dir: &Path) -> PathBuf {
    users_dir(data_dir).join(LAYOUT_FILE)
}

fn read_layout(data_dir: &Path) -> Result<Option<Layout>, String> {
    let path = layout_path(data_dir);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("{} can't be read: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} can't be read: {e}", path.display())),
    }
}

/// Write the record so that a stop halfway leaves the old one or the new.
fn write_layout(data_dir: &Path, layout: &Layout) -> Result<(), String> {
    let path = layout_path(data_dir);
    let temp = path.with_extension("json.part");
    let text = serde_json::to_string_pretty(layout).map_err(|e| e.to_string())?;
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, &path)
    };
    write().map_err(|e| format!("{} can't be written: {e}", path.display()))
}

/// Whether this server keeps each user's data in their own folder, moving
/// the data folder's to the first admin the first time it has users. Call
/// it at start, before anything reads a user's data.
pub fn prepare(db: &InstanceDb, data_dir: &Path) -> Result<bool, String> {
    if let Some(layout) = read_layout(data_dir)? {
        if !layout.instance_cleared {
            finish(db, data_dir, layout)?;
        }
        return Ok(true);
    }
    if !db.has_users()? {
        return Ok(false);
    }
    let admin = db
        .list_users()?
        .into_iter()
        .find(|u| u.admin)
        .ok_or("This server has users but no admin.")?;
    move_to(db, data_dir, &admin.id)?;
    log::info!(
        "[users] the data that was here before there were users is now {}'s, in {}",
        admin.name,
        user_dir(data_dir, &admin.id)?.display()
    );
    Ok(true)
}

/// The first admin, who [`prepare`] gave the data from before there were
/// users; `None` on a server that never had users.
pub fn first_admin(data_dir: &Path) -> Result<Option<String>, String> {
    Ok(read_layout(data_dir)?.map(|layout| layout.moved_to))
}

/// Copy the data folder's file and move its folders to user `id`.
fn move_to(db: &InstanceDb, data_dir: &Path, id: &str) -> Result<(), String> {
    let dir = user_dir(data_dir, id)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{} can't be made: {e}", dir.display()))?;
    // A copy an earlier, stopped move left: the data folder's is still whole.
    let path = dir.join(USER_DB);
    for leftover in ["", "-wal", "-shm"] {
        let file = PathBuf::from(format!("{}{leftover}", path.display()));
        if file.exists() {
            std::fs::remove_file(&file)
                .map_err(|e| format!("{} can't be replaced: {e}", file.display()))?;
        }
    }
    db.copy_into(&path)?;
    InstanceDb::open(&path)?.clear_tables(INSTANCE_TABLES)?;
    for name in USER_FOLDERS {
        let (from, to) = (data_dir.join(name), dir.join(name));
        if !from.exists() {
            continue;
        }
        if to.exists() {
            log::warn!(
                "[users] {} was not moved: {} is already there",
                from.display(),
                to.display()
            );
            continue;
        }
        std::fs::rename(&from, &to)
            .map_err(|e| format!("{} can't be moved to {}: {e}", from.display(), to.display()))?;
    }
    let layout = Layout {
        version: 1,
        moved_to: id.to_string(),
        instance_cleared: false,
    };
    write_layout(data_dir, &layout)?;
    finish(db, data_dir, layout)
}

/// Empty the data folder's file of what was moved.
fn finish(db: &InstanceDb, data_dir: &Path, layout: Layout) -> Result<(), String> {
    db.clear_tables(USER_TABLES)?;
    write_layout(
        data_dir,
        &Layout {
            instance_cleared: true,
            ..layout
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(dir: &Path) -> InstanceDb {
        InstanceDb::open(&dir.join("haruspex.db")).unwrap()
    }

    #[test]
    fn only_a_user_id_names_a_folder() {
        let data = Path::new("/data");
        let id = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            user_dir(data, &id).unwrap(),
            PathBuf::from(format!("/data/users/{id}"))
        );
        for bad in [
            "",
            "..",
            "../etc",
            "ann",
            &id.to_uppercase(),
            &id.replace('-', ""),
        ] {
            assert!(user_dir(data, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_server_with_no_users_keeps_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = server(dir.path());
        db.user().create_conversation("c1", "Hello").unwrap();
        assert!(!prepare(&db, dir.path()).unwrap());
        assert_eq!(db.user().list_conversations().unwrap().len(), 1);
        assert!(!users_dir(dir.path()).exists());
    }

    #[test]
    fn the_first_start_with_users_moves_everything_to_the_first_admin() {
        let dir = tempfile::tempdir().unwrap();
        let db = server(dir.path());
        db.user().create_conversation("c1", "Hello").unwrap();
        std::fs::create_dir_all(dir.path().join("images")).unwrap();
        std::fs::write(dir.path().join("images").join("a"), b"png").unwrap();
        std::fs::create_dir_all(dir.path().join("models")).unwrap();
        let ann = db.create_user("ann", "hash", true, 1).unwrap();
        db.create_user("bob", "hash", false, 2).unwrap();

        assert!(prepare(&db, dir.path()).unwrap());
        let theirs = user_dir(dir.path(), &ann.id).unwrap();
        let file = InstanceDb::open(&theirs.join(USER_DB)).unwrap();
        assert_eq!(file.user().list_conversations().unwrap().len(), 1);
        assert!(file.list_users().unwrap().is_empty());
        assert!(db.user().list_conversations().unwrap().is_empty());
        assert_eq!(db.list_users().unwrap().len(), 2);
        assert_eq!(
            std::fs::read(theirs.join("images").join("a")).unwrap(),
            b"png"
        );
        assert!(!dir.path().join("images").exists());
        // What every user shares stays.
        assert!(dir.path().join("models").is_dir());

        assert_eq!(first_admin(dir.path()).unwrap(), Some(ann.id.clone()));

        // Later starts change nothing.
        file.user().create_conversation("c2", "Again").unwrap();
        assert!(prepare(&db, dir.path()).unwrap());
        assert_eq!(file.user().list_conversations().unwrap().len(), 2);
    }

    #[test]
    fn a_move_stopped_after_its_record_is_finished_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let db = server(dir.path());
        db.user().create_conversation("c1", "Hello").unwrap();
        let ann = db.create_user("ann", "hash", true, 1).unwrap();
        std::fs::create_dir_all(users_dir(dir.path())).unwrap();
        write_layout(
            dir.path(),
            &Layout {
                version: 1,
                moved_to: ann.id,
                instance_cleared: false,
            },
        )
        .unwrap();

        assert!(prepare(&db, dir.path()).unwrap());
        assert!(db.user().list_conversations().unwrap().is_empty());
        assert!(read_layout(dir.path()).unwrap().unwrap().instance_cleared);
    }

    #[test]
    fn a_move_stopped_before_its_record_is_done_again_from_the_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = server(dir.path());
        db.user().create_conversation("c1", "Hello").unwrap();
        let ann = db.create_user("ann", "hash", true, 1).unwrap();
        // A copy from a move that stopped before its record.
        let theirs = user_dir(dir.path(), &ann.id).unwrap();
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join(USER_DB), b"half a copy").unwrap();

        assert!(prepare(&db, dir.path()).unwrap());
        let file = InstanceDb::open(&theirs.join(USER_DB)).unwrap();
        assert_eq!(file.user().list_conversations().unwrap().len(), 1);
    }
}
