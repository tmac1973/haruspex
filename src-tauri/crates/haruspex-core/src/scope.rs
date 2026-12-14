//! Whose data a request, turn or job works on (#1782).
//!
//! A [`UserScope`] is one user's view of the instance: their tables
//! ([`UserDb`]), their folders, and an event bus that stamps what it
//! publishes with them. [`UserScopes`] hands one out for a server user, or
//! the desktop's single one. Per-user tables have no method on the instance's
//! [`Database`], so code that reaches someone's data has had to say whose.
//!
//! Today every scope shares the instance's file; a later step gives each
//! server user `users/<id>/` of their own, behind the same calls.

use std::path::PathBuf;
use std::sync::Arc;

use crate::db::{Database, UserDb};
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

/// Hands out each user's scope.
#[derive(Clone)]
pub struct UserScopes {
    db: Arc<Database>,
    events: EventBus,
    data_dir: PathBuf,
}

impl UserScopes {
    pub fn new(db: Arc<Database>, events: EventBus, data_dir: PathBuf) -> Self {
        Self {
            db,
            events,
            data_dir,
        }
    }

    /// The scope of `user_id`, or with none the instance's own user's: the
    /// desktop's, or a server's before it has users.
    pub fn get(&self, user_id: Option<&str>) -> Result<UserScope, String> {
        Ok(UserScope {
            user_id: user_id.map(Arc::from),
            db: UserDb::over(&self.db),
            paths: UserPaths {
                root: self.data_dir.clone(),
            },
            events: self.events.for_user(user_id),
        })
    }

    /// Every user's scope, for work that spans them (sweeps of what is still
    /// in use). Today every user shares one file, so that is the one scope.
    pub fn all(&self) -> Vec<UserScope> {
        vec![self.local()]
    }

    /// The instance's own user: the desktop's one user, and what work no one
    /// in particular started works on until it has an owner.
    pub fn local(&self) -> UserScope {
        UserScope {
            user_id: None,
            db: UserDb::over(&self.db),
            paths: UserPaths {
                root: self.data_dir.clone(),
            },
            events: self.events.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::CoreEvent;

    #[test]
    fn the_desktops_one_user_shares_the_instances_file() {
        let db = Arc::new(Database::open_in_memory());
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
        let scopes = UserScopes::new(Arc::new(Database::open_in_memory()), bus, "/d".into());
        let ann = scopes.get(Some("ann")).unwrap();
        assert_eq!(ann.user_id(), Some("ann"));
        ann.events.publish(CoreEvent::TurnError {
            session_id: "c".into(),
            turn_id: "t".into(),
            message: "e".into(),
        });
        assert_eq!(rx.try_recv().unwrap().user_id.as_deref(), Some("ann"));
        scopes.local().events.publish(CoreEvent::TurnError {
            session_id: "c".into(),
            turn_id: "t".into(),
            message: "e".into(),
        });
        assert_eq!(rx.try_recv().unwrap().user_id, None);
    }
}
