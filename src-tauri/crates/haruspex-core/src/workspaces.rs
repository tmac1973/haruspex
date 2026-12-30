//! The folders each server user may work in (#1782): their chats', Code
//! sessions' and jobs' working folders, and what the folder picker shows.
//!
//! Each user has a folder of their own, `<workspaces>/<name>` (the server's
//! `--workspaces`, `/srv/haruspex` by default), and any more an admin gives
//! them (`users.workspace_roots`). A folder anywhere inside one of those is
//! theirs to pick, and so is `<root>-worktrees` beside it, where Code puts a
//! repository's worktrees. Admins aren't held to theirs: they already run
//! commands as the server. The desktop and a server with no users have no
//! workspaces, and every folder [`validate_remote_workdir`] allows stays open.
//!
//! The file tools stay inside their turn's working folder, and Python sees
//! only its own, so a working folder inside a user's roots keeps them there.

use std::path::{Path, PathBuf};

use crate::db::InstanceDb;
use crate::tools::native::fs::{validate_remote_parent, validate_remote_workdir};

/// Where users' folders go when the server isn't told.
pub const DEFAULT_BASE: &str = "/srv/haruspex";

/// The folder users' own folders are made in.
#[derive(Clone, Debug)]
pub struct Workspaces {
    base: PathBuf,
}

impl Workspaces {
    pub fn new(base: impl Into<PathBuf>) -> Self {
        Self { base: base.into() }
    }

    pub fn base(&self) -> &Path {
        &self.base
    }

    /// A user's own folder: `<base>/<name>` in lower case, or their id for a
    /// name that is only dots and would name no folder of its own.
    pub fn home_of(&self, name: &str, id: &str) -> PathBuf {
        let name = name.to_lowercase();
        if name.chars().all(|c| c == '.') {
            self.base.join(id)
        } else {
            self.base.join(name)
        }
    }

    /// Make each user's own folder that isn't there yet. One that can't be
    /// made is logged: that user can work only in the folders an admin gives
    /// them until it is.
    pub fn prepare(&self, db: &InstanceDb) -> Result<(), String> {
        for user in db.list_users()? {
            let home = self.home_of(&user.name, &user.id);
            if home.is_dir() {
                continue;
            }
            match std::fs::create_dir_all(&home) {
                Ok(()) => log::info!("[users] {}'s folder is {}", user.name, home.display()),
                Err(e) => log::warn!(
                    "[users] {}'s folder {} can't be made ({e}): make it, or start the server \
                     with --workspaces naming a folder it can write",
                    user.name,
                    home.display()
                ),
            }
        }
        Ok(())
    }

    /// User `user_id`'s own folder, an admin's too; `None` while it isn't
    /// there.
    pub fn own_folder(&self, db: &InstanceDb, user_id: &str) -> Result<Option<PathBuf>, String> {
        let user = db.get_user(user_id)?.ok_or("This user was removed.")?;
        Ok(Some(self.home_of(&user.name, &user.id)).filter(|p| p.is_dir()))
    }

    /// The folders user `user_id` may work in; `None` for an admin, who may
    /// work in any folder [`validate_remote_workdir`] allows.
    pub fn roots_for(
        &self,
        db: &InstanceDb,
        user_id: &str,
    ) -> Result<Option<Vec<PathBuf>>, String> {
        let user = db.get_user(user_id)?.ok_or("This user was removed.")?;
        if user.admin {
            return Ok(None);
        }
        let mut roots = vec![self.home_of(&user.name, &user.id)];
        roots.extend(user.workspace_roots.iter().map(PathBuf::from));
        Ok(Some(roots))
    }
}

/// `raw` as a working folder for someone held to `roots`: one
/// [`validate_remote_workdir`] allows, inside one of them when there are
/// any. Returns it canonical.
pub fn check_folder(
    raw: &str,
    data_dir: &Path,
    roots: Option<&[PathBuf]>,
) -> Result<PathBuf, String> {
    held_to(validate_remote_workdir(raw, data_dir)?, raw, roots)
}

/// `raw` as the folder a new project called `name` goes in
/// ([`validate_remote_parent`]), held to `roots` as in [`check_folder`].
pub fn check_parent(
    raw: &str,
    name: &str,
    data_dir: &Path,
    roots: Option<&[PathBuf]>,
) -> Result<PathBuf, String> {
    held_to(validate_remote_parent(raw, name, data_dir)?, raw, roots)
}

fn held_to(canon: PathBuf, raw: &str, roots: Option<&[PathBuf]>) -> Result<PathBuf, String> {
    match roots {
        Some(roots) if !inside(&canon, roots) => Err(format!(
            "Error: '{}' is outside your folders ({}); an admin can add one in Settings → Users",
            raw.trim(),
            shown(roots)
        )),
        _ => Ok(canon),
    }
}

/// Whether `canon` is in one of `roots`, or in the `-worktrees` folder
/// beside one (`tools::native::fs::inside_folders`).
pub fn inside(canon: &Path, roots: &[PathBuf]) -> bool {
    crate::tools::native::fs::inside_folders(canon, roots)
}

/// `roots` for a message.
fn shown(roots: &[PathBuf]) -> String {
    roots
        .iter()
        .map(|r| r.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_users_folder_is_named_after_them() {
        let w = Workspaces::new("/srv/haruspex");
        assert_eq!(w.home_of("Bob", "id-1"), PathBuf::from("/srv/haruspex/bob"));
        assert_eq!(w.home_of("..", "id-1"), PathBuf::from("/srv/haruspex/id-1"));
        assert_eq!(w.home_of(".", "id-1"), PathBuf::from("/srv/haruspex/id-1"));
    }

    #[test]
    fn a_folder_must_be_in_ones_roots_or_their_worktrees() {
        let base = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let bob = base.path().join("bob");
        let project = bob.join("project");
        let worktree = base.path().join("bob-worktrees").join("fix");
        let ann = base.path().join("ann");
        for dir in [&project, &worktree, &ann] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let roots = vec![bob.clone()];
        let ok = |p: &Path| check_folder(&p.to_string_lossy(), data.path(), Some(&roots));
        assert!(ok(&bob).is_ok());
        assert!(ok(&project).is_ok());
        assert!(ok(&worktree).is_ok());
        let err = ok(&ann).unwrap_err();
        assert!(err.contains("outside your folders"), "{err}");
        // `bob2` only starts with bob's name.
        let bob2 = base.path().join("bob2");
        std::fs::create_dir_all(&bob2).unwrap();
        assert!(ok(&bob2).is_err());
        // Out through a link.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&ann, bob.join("to-ann")).unwrap();
            assert!(ok(&bob.join("to-ann")).is_err());
        }
        // Someone held to no roots goes anywhere the check allows.
        assert!(check_folder(&ann.to_string_lossy(), data.path(), None).is_ok());
    }

    #[test]
    fn an_admin_has_a_folder_of_their_own_once_it_is_made() {
        let base = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let ann = db.create_user("Ann", "hash", true, 1).unwrap();
        let w = Workspaces::new(base.path());
        assert_eq!(w.own_folder(&db, &ann.id).unwrap(), None);
        w.prepare(&db).unwrap();
        assert_eq!(
            w.own_folder(&db, &ann.id).unwrap(),
            Some(base.path().join("ann"))
        );
        assert!(w.own_folder(&db, "gone").is_err());
    }

    #[test]
    fn an_admin_is_held_to_no_folders() {
        let db = InstanceDb::open_in_memory();
        let ann = db.create_user("Ann", "hash", true, 1).unwrap();
        let bob = db.create_user("Bob", "hash", false, 2).unwrap();
        let w = Workspaces::new("/srv/haruspex");
        assert_eq!(w.roots_for(&db, &ann.id).unwrap(), None);
        assert_eq!(
            w.roots_for(&db, &bob.id).unwrap(),
            Some(vec![PathBuf::from("/srv/haruspex/bob")])
        );
        db.update_user(
            &bob.id,
            &crate::db::UserPatch {
                workspace_roots: Some(vec!["/data/shared".into()]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            w.roots_for(&db, &bob.id).unwrap(),
            Some(vec![
                PathBuf::from("/srv/haruspex/bob"),
                PathBuf::from("/data/shared")
            ])
        );
        assert!(w.roots_for(&db, "gone").is_err());
    }
}
