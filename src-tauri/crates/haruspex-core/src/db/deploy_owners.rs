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
