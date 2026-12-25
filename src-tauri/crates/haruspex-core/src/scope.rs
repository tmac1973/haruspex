//! Whose data a request, turn or job works on (#1782).
//!
//! A [`UserScope`] is one user's view of the instance: their tables
//! ([`UserDb`]), their folders, and an event bus that stamps what it
//! publishes with them. [`UserScopes`] hands one out for a server user, or
//! the desktop's single one. Per-user tables have no method on
//! [`InstanceDb`], so code that reaches someone's data has to say whose.
//!
//! On the desktop, and on a server with no users, every scope is the data
//! folder's file and folder. A server with users gives each one
//! `users/<id>/` of their own (`crate::user_files`), behind the same calls.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::sync_util::LockExt;

use crate::db::{InstanceDb, UserDb};
use crate::events::EventBus;

/// One user's tables, folders and events.
#[derive(Clone)]
pub struct UserScope {
    /// The server user, or none for the desktop's one user and a server
    /// with no users.
    user_id: Option<Arc<str>>,
    /// Their tables.
    pub db: UserDb,
    /// Their folders.
    pub paths: UserPaths,
    /// The instance's events, stamped with them.
    pub events: EventBus,
}

impl std::fmt::Debug for UserScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserScope")
            .field("user_id", &self.user_id)
            .field("paths", &self.paths)
            .finish_non_exhaustive()
    }
}

impl UserScope {
    /// The server user this is, if any.
    pub fn user_id(&self) -> Option<&str> {
        self.user_id.as_deref()
    }
}

/// Where a user's files live. Each folder is named here, and made by
/// whatever first writes to it.
#[derive(Clone, Debug)]
pub struct UserPaths {
    /// Their data folder: the app's own on the desktop.
    pub root: PathBuf,
}

impl UserPaths {
    /// Files kept for their notebooks (`notebook_files::dir` makes it).
    pub fn notebook_files(&self) -> PathBuf {
        self.root.join("notebook_files")
    }

    /// The root of each notebook's scratch folder.
    pub fn notebook_work(&self) -> PathBuf {
        self.root.join("notebook_work")
    }

    /// Their saved voices.
    pub fn voices(&self) -> PathBuf {
        self.root.join("voices")
    }

    /// Their skills, with the shipped ones copied in.
    pub fn skills(&self) -> PathBuf {
        self.root.join("skills")
    }
}

/// Prepares a user's folder the first time it is opened in a run: the host
/// copies in the skills it ships.
pub type PrepareUser = Arc<dyn Fn(&UserPaths) + Send + Sync>;

/// Where each user's data is.
#[derive(Clone, Default)]
pub enum UserFilesMode {
    /// In the data folder's file and folder: the desktop, and a server with
    /// no users.
    #[default]
    Shared,
    /// In `users/<id>/` (`crate::user_files`), each folder made ready by
    /// `prepare` the first time it opens, and each user held to their
    /// `workspaces` folders.
    PerUser {
        prepare: Option<PrepareUser>,
        /// The folder their own folders are in (`crate::workspaces`).
        workspaces: Option<PathBuf>,
    },
}

/// Each server user's own file, opened when first asked for.
struct UserFiles {
    open: Mutex<HashMap<String, UserDb>>,
    prepare: Option<PrepareUser>,
}

/// Hands out each user's scope.
#[derive(Clone)]
pub struct UserScopes {
    db: Arc<InstanceDb>,
    events: EventBus,
    data_dir: PathBuf,
    /// Set on a server whose users have files of their own
    /// (`user_files::prepare`); none on the desktop and on a server with no
    /// users, where every scope is the data folder's.
    files: Option<Arc<UserFiles>>,
}

impl UserScopes {
    /// The instance's own database: its users and settings.
    pub fn instance(&self) -> &Arc<InstanceDb> {
        &self.db
    }

    /// Every scope over the data folder's file and folder: the desktop, and
    /// a server with no users.
    pub fn new(db: Arc<InstanceDb>, events: EventBus, data_dir: PathBuf) -> Self {
        Self {
            db,
            events,
            data_dir,
            files: None,
        }
    }

    /// Each server user in `users/<id>/` of their own (`user_files`), their
    /// folder made ready by `prepare` the first time it opens.
    pub fn with_user_files(
        db: Arc<InstanceDb>,
        events: EventBus,
        data_dir: PathBuf,
        prepare: Option<PrepareUser>,
    ) -> Self {
        Self {
            files: Some(Arc::new(UserFiles {
                open: Mutex::new(HashMap::new()),
                prepare,
            })),
            ..Self::new(db, events, data_dir)
        }
    }

    /// Whether each user has a file and folder of their own.
    pub fn has_user_files(&self) -> bool {
        self.files.is_some()
    }

    /// The scope of `user_id`, or with none the instance's own user's
    /// ([`Self::local`]).
    pub fn get(&self, user_id: Option<&str>) -> Result<UserScope, String> {
        match (&self.files, user_id) {
            (Some(files), Some(id)) => self.own(files, id),
            (Some(_), None) => Ok(self.local()),
            (None, _) => Ok(self.shared(user_id)),
        }
    }

    /// Every user's scope, for work that spans them: the scheduler, the
    /// watchers, sweeps of what is still in use. A user whose file can't be
    /// opened is left out, and logged.
    pub fn all(&self) -> Vec<UserScope> {
        if self.files.is_none() {
            return vec![self.local()];
        }
        let users = self.db.list_users().unwrap_or_else(|e| {
            log::warn!("[users] the users can't be listed: {e}");
            Vec::new()
        });
        users
            .iter()
            .filter_map(|u| {
                self.get(Some(&u.id))
                    .map_err(|e| log::warn!("[users] {}'s data can't be opened: {e}", u.name))
                    .ok()
            })
            .collect()
    }

    /// The instance's own user: the desktop's one user, and whose work no
    /// one in particular started (a guest's chat, a watcher with no owner).
    /// On a server with users that is the first admin, who also owns the
    /// devices and data from before there were users.
    pub fn local(&self) -> UserScope {
        let Some(files) = &self.files else {
            return self.shared(None);
        };
        let admin = self
            .db
            .list_users()
            .ok()
            .and_then(|users| users.into_iter().find(|u| u.admin));
        match admin.map(|a| self.own(files, &a.id)) {
            Some(Ok(scope)) => scope,
            Some(Err(e)) => {
                log::warn!("[users] the first admin's data can't be opened: {e}");
                self.shared(None)
            }
            None => {
                log::warn!("[users] this server has no admin to own its work");
                self.shared(None)
            }
        }
    }

    /// Stop holding `user_id`'s file open: they were removed. Their folder
    /// stays.
    pub fn forget(&self, user_id: &str) {
        if let Some(files) = &self.files {
            files.open.lock_or_recover().remove(user_id);
        }
    }

    /// A scope over the data folder's file and folder.
    fn shared(&self, user_id: Option<&str>) -> UserScope {
        UserScope {
            user_id: user_id.map(Arc::from),
            db: UserDb::over(&self.db),
            paths: UserPaths {
                root: self.data_dir.clone(),
            },
            events: self.events.for_user(user_id),
        }
    }

    /// User `id`'s own file and folder, opened (and prepared) the first time.
    fn own(&self, files: &UserFiles, id: &str) -> Result<UserScope, String> {
        let root = crate::user_files::user_dir(&self.data_dir, id)?;
        let paths = UserPaths { root };
        let db = {
            let mut open = files.open.lock_or_recover();
            match open.get(id) {
                Some(db) => db.clone(),
                None => {
                    if self.db.get_user(id)?.is_none() {
                        return Err(format!("There is no user {id}."));
                    }
                    let db = UserDb::open(&paths.root.join(crate::user_files::USER_DB))?;
                    if let Some(prepare) = &files.prepare {
                        prepare(&paths);
                    }
                    open.insert(id.to_string(), db.clone());
                    db
                }
            }
        };
        Ok(UserScope {
            user_id: Some(Arc::from(id)),
            db,
            paths,
            events: self.events.for_user(Some(id)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::CoreEvent;

    #[test]
    fn the_desktops_one_user_shares_the_instances_file() {
        let db = Arc::new(InstanceDb::open_in_memory());
        let scopes = UserScopes::new(db.clone(), EventBus::default(), "/data".into());
        let local = scopes.local();
        assert!(local.db.same_file_as(&db));
        assert_eq!(local.user_id(), None);
        assert_eq!(local.paths.root, PathBuf::from("/data"));
        assert!(scopes.get(None).unwrap().db.same_file_as(&db));
    }

    #[test]
    fn a_users_folders_are_under_their_root() {
        let paths = UserPaths {
            root: "/u/ann".into(),
        };
        assert_eq!(
            paths.notebook_files(),
            PathBuf::from("/u/ann/notebook_files")
        );
        assert_eq!(paths.notebook_work(), PathBuf::from("/u/ann/notebook_work"));
        assert_eq!(paths.voices(), PathBuf::from("/u/ann/voices"));
        assert_eq!(paths.skills(), PathBuf::from("/u/ann/skills"));
    }

    #[test]
    fn a_users_scope_stamps_what_it_publishes() {
        let bus = EventBus::default();
        let mut rx = bus.subscribe();
        let scopes = UserScopes::new(Arc::new(InstanceDb::open_in_memory()), bus, "/d".into());
        let ann = scopes.get(Some("ann")).unwrap();
        assert_eq!(ann.user_id(), Some("ann"));
        ann.events.publish(CoreEvent::TurnError {
            session_id: "c".into(),
            turn_id: "t".into(),
            message: "e".into(),
            cancelled: false,
        });
        assert_eq!(rx.try_recv().unwrap().user_id.as_deref(), Some("ann"));
        scopes.local().events.publish(CoreEvent::TurnError {
            session_id: "c".into(),
            turn_id: "t".into(),
            message: "e".into(),
            cancelled: false,
        });
        assert_eq!(rx.try_recv().unwrap().user_id, None);
    }

    /// A server with Ann (admin, first) and Bob, each in their own folder;
    /// `prepared` counts the folders made ready.
    fn server(dir: &std::path::Path) -> (UserScopes, String, String, Arc<Mutex<Vec<PathBuf>>>) {
        let db = Arc::new(InstanceDb::open(&dir.join("haruspex.db")).unwrap());
        let ann = db.create_user("ann", "h", true, 1).unwrap().id;
        let bob = db.create_user("bob", "h", false, 2).unwrap().id;
        let prepared: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
        let seen = prepared.clone();
        let scopes = UserScopes::with_user_files(
            db,
            EventBus::default(),
            dir.to_path_buf(),
            Some(Arc::new(move |paths: &UserPaths| {
                seen.lock().unwrap().push(paths.root.clone())
            })),
        );
        (scopes, ann, bob, prepared)
    }

    #[test]
    fn each_server_user_has_their_own_file_and_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (scopes, ann, bob, prepared) = server(dir.path());
        let a = scopes.get(Some(&ann)).unwrap();
        let b = scopes.get(Some(&bob)).unwrap();
        assert_eq!(a.paths.root, dir.path().join("users").join(&ann));
        assert_eq!(b.user_id(), Some(bob.as_str()));
        a.db.create_conversation("c1", "Ann's").unwrap();
        assert!(b.db.list_conversations().unwrap().is_empty());
        // The same user's file again, prepared only once.
        let again = scopes.get(Some(&ann)).unwrap();
        assert_eq!(again.db.list_conversations().unwrap().len(), 1);
        assert_eq!(prepared.lock().unwrap().len(), 2);
        // Work no one in particular started is the first admin's.
        assert_eq!(scopes.local().db.list_conversations().unwrap().len(), 1);
        assert_eq!(scopes.get(None).unwrap().user_id(), Some(ann.as_str()));
        let all: Vec<_> = scopes.all().iter().map(|s| s.paths.root.clone()).collect();
        assert_eq!(all, [a.paths.root.clone(), b.paths.root.clone()]);
    }

    #[test]
    fn a_server_opens_no_file_for_someone_who_isnt_a_user() {
        let dir = tempfile::tempdir().unwrap();
        let (scopes, ann, _, _) = server(dir.path());
        let stranger = "6f1c2a4e-0b7d-4c3e-9a51-2d8e7f6b1c90";
        assert!(scopes.get(Some(stranger)).is_err());
        assert!(scopes.get(Some("../ann")).is_err());
        assert!(!dir.path().join("users").join(stranger).exists());
        // A removed user's file is let go; their folder stays.
        scopes.get(Some(&ann)).unwrap();
        scopes.forget(&ann);
        assert!(dir
            .path()
            .join("users")
            .join(&ann)
            .join("haruspex.db")
            .is_file());
    }
}
