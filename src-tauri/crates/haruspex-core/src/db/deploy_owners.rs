//! Which server user owns which App Toolchest app (`deploy_owners`). Only
//! apps of users who aren't admins have a row: one without belongs to the
//! admins. Who may do what with them is decided in haruspex-services'
//! `app_toolchest::access`; this only reads and writes the rows.

use super::*;
use rusqlite::params;

/// A user's app, or one being made for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeployOwner {
    /// Haruspex's own id for the request that made it.
    pub request_id: String,
    /// The id App Toolchest gives itself, which stays through a reconnect.
    pub server_id: String,
    /// The id App Toolchest gave the app: a later app of the same name has
    /// another. None while nobody knows yet whether the app was made, which
    /// gives its user no access to anything.
    pub app_id: Option<String>,
    pub app: String,
    /// Who it belongs to. They may be gone.
    pub user_id: String,
    /// RFC 3339.
    pub created_at: String,
}

/// An app `user_id` had, whose old access is still to be ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeployCleanup {
    pub server_id: String,
    pub app_id: String,
    pub app: String,
    /// Who had it. They may be gone.
    pub user_id: String,
    /// Whether the app has a new git token since.
    pub replaced: bool,
}

/// Leave the apps of `user_id` to the admins, and what is to be ended of them
/// for later. Part of the change that takes them away.
pub(super) fn release(tx: &rusqlite::Transaction<'_>, user_id: &str) -> Result<(), String> {
    take(tx, "user_id = ?1", params![user_id])
}

fn take(
    tx: &rusqlite::Transaction<'_>,
    of: &str,
    params: impl rusqlite::Params + Copy,
) -> Result<(), String> {
    let fail = |e: rusqlite::Error| format!("Changing an app's owner failed: {e}");
    tx.execute(
        &format!(
            "INSERT OR REPLACE INTO deploy_cleanups (server_id, app_id, app, user_id, created_at)
             SELECT server_id, app_id, app, user_id, strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
             FROM deploy_owners WHERE {of} AND app_id IS NOT NULL"
        ),
        params,
    )
    .map_err(fail)?;
    tx.execute(&format!("DELETE FROM deploy_owners WHERE {of}"), params)
        .map(|_| ())
        .map_err(fail)
}

const COLUMNS: &str = "request_id, server_id, app_id, app, user_id, created_at";
const PENDING: &str = "pending";
const OWNED: &str = "owned";

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DeployOwner> {
    Ok(DeployOwner {
        request_id: row.get(0)?,
        server_id: row.get(1)?,
        app_id: row.get(2)?,
        app: row.get(3)?,
        user_id: row.get(4)?,
        created_at: row.get(5)?,
    })
}

impl InstanceDb {
    /// Keep a place for the app `row` asks for, unless its user has `limit`
    /// or more on that server already, the ones being made included. Counted
    /// and written in one go, so two requests can't both take the last one.
    pub fn claim_deploy_app(&self, row: &DeployOwner, limit: u32) -> Result<bool, String> {
        let fail = |e: rusqlite::Error| format!("Saving an app's owner failed: {e}");
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(fail)?;
        let has: u32 = tx
            .query_row(
                "SELECT COUNT(*) FROM deploy_owners WHERE server_id = ?1 AND user_id = ?2",
                params![row.server_id, row.user_id],
                |r| r.get(0),
            )
            .map_err(fail)?;
        if has >= limit {
            return Ok(false);
        }
        tx.execute(
            &format!(
                "INSERT INTO deploy_owners ({COLUMNS}, state)
                 VALUES (?1, ?2, NULL, ?3, ?4, ?5, '{PENDING}')"
            ),
            params![
                row.request_id,
                row.server_id,
                row.app,
                row.user_id,
                row.created_at
            ],
        )
        .map_err(fail)?;
        tx.commit().map_err(fail)?;
        Ok(true)
    }

    /// The app the request asked for was made, as `app_id`.
    pub fn own_deploy_app(&self, request_id: &str, app_id: &str) -> Result<(), String> {
        let changed = self
            .conn()
            .execute(
                &format!(
                    "UPDATE deploy_owners SET app_id = ?2, state = '{OWNED}' WHERE request_id = ?1"
                ),
                params![request_id, app_id],
            )
            .map_err(|e| format!("Saving an app's owner failed: {e}"))?;
        match changed {
            0 => Err("Haruspex lost track of who asked for this app.".into()),
            _ => Ok(()),
        }
    }

    /// Forget a request: it made no app, or the app is gone.
    pub fn drop_deploy_app(&self, request_id: &str) -> Result<(), String> {
        self.conn()
            .execute(
                "DELETE FROM deploy_owners WHERE request_id = ?1",
                params![request_id],
            )
            .map(|_| ())
            .map_err(|e| format!("Forgetting an app's owner failed: {e}"))
    }

    /// Give the app `row` names to its `user_id`, or with none to the admins.
    /// Refused for someone who may not deploy. Whether it changed hands.
    pub fn give_deploy_app(&self, row: &DeployOwner, to: Option<&str>) -> Result<bool, String> {
        let fail = |e: rusqlite::Error| format!("Changing an app's owner failed: {e}");
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(fail)?;
        // An admin has every app, so one given to them has no row.
        let to = match to {
            None => None,
            Some(id) => {
                let may = "SELECT admin, may_deploy FROM users WHERE id = ?1";
                let read = |r: &rusqlite::Row<'_>| Ok((r.get::<_, bool>(0)?, r.get::<_, bool>(1)?));
                match tx.query_row(may, [id], read).optional().map_err(fail)? {
                    Some((true, _)) => None,
                    Some((false, true)) => Some(id),
                    Some((false, false)) => return Err("They may not deploy.".into()),
                    None => return Err("No such user".into()),
                }
            }
        };
        let of = "server_id = ?1 AND app_id = ?2";
        let app = params![row.server_id, row.app_id];
        let owner = format!("SELECT user_id FROM deploy_owners WHERE {of}");
        let now: Option<String> = tx
            .query_row(&owner, app, |r| r.get(0))
            .optional()
            .map_err(fail)?;
        if now.as_deref() == to {
            return Ok(false);
        }
        take(&tx, of, app)?;
        if let Some(to) = to {
            tx.execute(
                &format!(
                    "INSERT INTO deploy_owners ({COLUMNS}, state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, '{OWNED}')"
                ),
                params![
                    row.request_id,
                    row.server_id,
                    row.app_id,
                    row.app,
                    to,
                    row.created_at
                ],
            )
            .map_err(fail)?;
        }
        tx.commit().map_err(fail)?;
        Ok(true)
    }

    /// What is left to end on the server that calls itself `server_id`,
    /// oldest first.
    pub fn deploy_cleanups(&self, server_id: &str) -> Result<Vec<DeployCleanup>, String> {
        let fail = |e: rusqlite::Error| format!("Reading the apps to clean up failed: {e}");
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT server_id, app_id, app, user_id, replaced FROM deploy_cleanups
                 WHERE server_id = ?1 ORDER BY created_at, app_id, user_id",
            )
            .map_err(fail)?;
        let read = |r: &rusqlite::Row<'_>| {
            Ok(DeployCleanup {
                server_id: r.get(0)?,
                app_id: r.get(1)?,
                app: r.get(2)?,
                user_id: r.get(3)?,
                replaced: r.get(4)?,
            })
        };
        let rows = stmt.query_map([server_id], read).map_err(fail)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(fail)
    }

    /// The app has a new git token: everyone who had it before has none.
    pub fn deploy_token_replaced(&self, server_id: &str, app_id: &str) -> Result<(), String> {
        self.conn()
            .execute(
                "UPDATE deploy_cleanups SET replaced = 1 WHERE server_id = ?1 AND app_id = ?2",
                params![server_id, app_id],
            )
            .map(|_| ())
            .map_err(|e| format!("Saving an app's clean-up failed: {e}"))
    }

    /// Nothing is left to end for `done`, unless the app was taken from them
    /// again meanwhile.
    pub fn drop_deploy_cleanup(&self, done: &DeployCleanup) -> Result<(), String> {
        self.conn()
            .execute(
                "DELETE FROM deploy_cleanups
                 WHERE server_id = ?1 AND app_id = ?2 AND user_id = ?3 AND replaced = 1",
                params![done.server_id, done.app_id, done.user_id],
            )
            .map(|_| ())
            .map_err(|e| format!("Saving an app's clean-up failed: {e}"))
    }

    /// Everyone's apps on the server that calls itself `server_id`, oldest
    /// first.
    pub fn deploy_owners(&self, server_id: &str) -> Result<Vec<DeployOwner>, String> {
        let fail = |e: rusqlite::Error| format!("Reading the apps' owners failed: {e}");
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM deploy_owners WHERE server_id = ?1
                 ORDER BY created_at, request_id"
            ))
            .map_err(fail)?;
        let rows = stmt.query_map([server_id], read_row).map_err(fail)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(request: &str, server: &str, user: &str) -> DeployOwner {
        DeployOwner {
            request_id: request.into(),
            server_id: server.into(),
            app_id: None,
            app: format!("app-{request}"),
            user_id: user.into(),
            created_at: "2026-12-29T00:00:00Z".into(),
        }
    }

    #[test]
    fn a_place_is_kept_until_the_limit_and_freed_again() {
        let db = InstanceDb::open_in_memory();
        assert!(db.claim_deploy_app(&row("1", "s", "bob"), 2).unwrap());
        db.own_deploy_app("1", "id-1").unwrap();
        // One being made counts as well.
        assert!(db.claim_deploy_app(&row("2", "s", "bob"), 2).unwrap());
        assert!(!db.claim_deploy_app(&row("3", "s", "bob"), 2).unwrap());
        // Each person and each server has its own count.
        assert!(db.claim_deploy_app(&row("4", "s", "eve"), 2).unwrap());
        assert!(db.claim_deploy_app(&row("5", "t", "bob"), 2).unwrap());
        db.drop_deploy_app("2").unwrap();
        assert!(db.claim_deploy_app(&row("3", "s", "bob"), 2).unwrap());

        let all = db.deploy_owners("s").unwrap();
        let ids: Vec<_> = all.iter().map(|o| o.app_id.as_deref()).collect();
        assert_eq!(ids, [Some("id-1"), None, None]);
    }

    fn left(db: &InstanceDb) -> Vec<(String, String, bool)> {
        let all = db.deploy_cleanups("s").unwrap().into_iter();
        all.map(|c| (c.app, c.user_id, c.replaced)).collect()
    }

    #[test]
    fn whoever_may_no_longer_deploy_loses_their_apps_for_good() {
        let db = InstanceDb::open_in_memory();
        let user = |name: &str, admin| db.create_user(name, "h", admin, 1).unwrap().id;
        user("ann", true);
        let (bob, eve) = (user("bob", false), user("eve", false));
        let may = |id: &str, may_deploy| {
            let patch = UserPatch {
                may_deploy: Some(may_deploy),
                ..Default::default()
            };
            db.update_user(id, &patch).unwrap();
        };
        for (request, id) in [("1", &bob), ("2", &bob), ("3", &eve)] {
            may(id, true);
            assert!(db.claim_deploy_app(&row(request, "s", id), 5).unwrap());
        }
        db.own_deploy_app("1", "id-1").unwrap();
        db.own_deploy_app("3", "id-3").unwrap();

        may(&bob, false);
        may(&bob, true);
        let owners = db.deploy_owners("s").unwrap();
        assert_eq!(owners.len(), 1, "{owners:?}");
        // The one that was being made has nothing to end.
        assert_eq!(left(&db), [("app-1".into(), bob.clone(), false)]);
        assert!(db.own_deploy_app("2", "id-2").is_err());
        // Any other change leaves them alone.
        db.update_user(&eve, &UserPatch::default()).unwrap();
        assert_eq!(db.deploy_owners("s").unwrap().len(), 1);

        db.delete_user(&eve).unwrap();
        assert!(db.deploy_owners("s").unwrap().is_empty());
        assert_eq!(left(&db)[1].1, eve);
    }

    #[test]
    fn an_app_is_given_to_someone_who_may_deploy() {
        let db = InstanceDb::open_in_memory();
        let user = |name: &str, admin| db.create_user(name, "h", admin, 1).unwrap().id;
        let (ann, bob, eve) = (user("ann", true), user("bob", false), user("eve", false));
        let app = DeployOwner {
            app_id: Some("id-1".into()),
            ..row("1", "s", "")
        };
        // An admin's: it has no row, and nobody else had it.
        assert!(db.give_deploy_app(&app, Some(&bob)).is_err());
        assert!(db.give_deploy_app(&app, Some("nobody")).is_err());
        let patch = UserPatch {
            may_deploy: Some(true),
            ..Default::default()
        };
        for id in [&bob, &eve] {
            db.update_user(id, &patch).unwrap();
        }
        assert!(!db.give_deploy_app(&app, None).unwrap());
        assert!(!db.give_deploy_app(&app, Some(&ann)).unwrap());
        assert!(db.give_deploy_app(&app, Some(&bob)).unwrap());
        assert!(!db.give_deploy_app(&app, Some(&bob)).unwrap());
        assert!(left(&db).is_empty());

        assert!(db.give_deploy_app(&app, Some(&eve)).unwrap());
        assert_eq!(db.deploy_owners("s").unwrap()[0].user_id, eve);
        db.deploy_token_replaced("s", "id-1").unwrap();
        let first = db.deploy_cleanups("s").unwrap().remove(0);
        // Back, and taken again: it is to be done again.
        assert!(db.give_deploy_app(&app, Some(&bob)).unwrap());
        assert!(db.give_deploy_app(&app, Some(&ann)).unwrap());
        assert!(db.deploy_owners("s").unwrap().is_empty());
        db.drop_deploy_cleanup(&first).unwrap();
        assert_eq!(left(&db).len(), 2);
        db.deploy_token_replaced("s", "id-1").unwrap();
        db.drop_deploy_cleanup(&first).unwrap();
        assert_eq!(left(&db), [("app-1".into(), eve, true)]);
    }

    #[test]
    fn an_app_has_one_owner_and_an_unknown_request_none() {
        let db = InstanceDb::open_in_memory();
        for (request, user) in [("1", "bob"), ("2", "eve")] {
            assert!(db.claim_deploy_app(&row(request, "s", user), 5).unwrap());
        }
        db.own_deploy_app("1", "id-1").unwrap();
        assert!(db.own_deploy_app("2", "id-1").is_err());
        assert!(db.own_deploy_app("nobody's", "id-2").is_err());
    }
}
