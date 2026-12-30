//! The people who sign in to a server, and their signed-in browsers.
//!
//! A server with no users works as it always has: paired devices and
//! trusted computers. Its first user turns it multi-user (`has_users`).
//! The desktop app never has users.
//!
//! Only a password's hash is kept (argon2, made in `haruspex-services`'
//! `owner::users`), and only a login token's SHA-256: neither is a secret,
//! and a lost one is replaced rather than recovered.

use super::*;
use rusqlite::{params, OptionalExtension};

/// What a user who isn't an admin may do in the Shell tab's terminal
/// (`docs/server.md`). An admin's terminal is always the server's own
/// account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ShellAccess {
    #[default]
    Off,
    /// A terminal in the command sandbox, seeing only the user's workspaces.
    Sandboxed,
    /// A terminal as the user's own login on the server, over ssh.
    HostAccount,
}

impl ShellAccess {
    fn as_str(self) -> &'static str {
        match self {
            ShellAccess::Off => "off",
            ShellAccess::Sandboxed => "sandboxed",
            ShellAccess::HostAccount => "host_account",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "sandboxed" => ShellAccess::Sandboxed,
            "host_account" => ShellAccess::HostAccount,
            _ => ShellAccess::Off,
        }
    }
}

/// A user as Settings shows them. Never carries the password's hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct User {
    pub id: String,
    /// What they sign in with; unique, ignoring case.
    pub name: String,
    /// Instance settings, models, API keys, users and MCP installs.
    pub admin: bool,
    pub shell: ShellAccess,
    /// The folders Code and chat may work in, beyond the user's default.
    pub workspace_roots: Vec<String>,
    /// The login on the server a `host_account` terminal signs in to over
    /// ssh. Haruspex keeps no password for it.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_login: Option<String>,
    /// Whether they may make and publish App Toolchest apps of their own.
    /// An admin always may.
    #[serde(default)]
    pub may_deploy: bool,
    /// Unix seconds.
    #[ts(type = "number")]
    pub created_at: i64,
}

/// A change to a user; `None` leaves a field as it is.
#[derive(Clone, Debug, Default, Deserialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UserPatch {
    #[serde(default)]
    #[ts(optional)]
    pub admin: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub shell: Option<ShellAccess>,
    #[serde(default)]
    #[ts(optional)]
    pub workspace_roots: Option<Vec<String>>,
    /// An empty one clears it.
    #[serde(default)]
    #[ts(optional)]
    pub host_login: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub may_deploy: Option<bool>,
}

const USER_COLUMNS: &str =
    "id, name, admin, shell, workspace_roots, created_at, host_login, may_deploy";
/// How many [`USER_COLUMNS`] there are: a query that selects more reads them
/// from here on.
const USER_COLUMN_COUNT: usize = 8;

fn user_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    let roots: String = r.get(4)?;
    Ok(User {
        id: r.get(0)?,
        name: r.get(1)?,
        admin: r.get::<_, i64>(2)? != 0,
        shell: ShellAccess::parse(&r.get::<_, String>(3)?),
        workspace_roots: serde_json::from_str(&roots).unwrap_or_default(),
        host_login: r.get(6)?,
        may_deploy: r.get::<_, i64>(7)? != 0,
        created_at: r.get(5)?,
    })
}

/// A login a `host_account` terminal may sign in to: a portable unix user
/// name, which can't be taken for one of ssh's options.
pub fn valid_host_login(login: &str) -> bool {
    let mut chars = login.chars();
    (1..=32).contains(&login.len())
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

/// A name a user may have: 1–64 characters, letters, digits, `.`, `_`, `-`.
pub fn valid_user_name(name: &str) -> bool {
    (1..=64).contains(&name.chars().count())
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl InstanceDb {
    /// Whether this server has users, which makes it multi-user.
    pub fn has_users(&self) -> Result<bool, String> {
        self.conn()
            .query_row("SELECT EXISTS (SELECT 1 FROM users)", [], |r| {
                r.get::<_, i64>(0)
            })
            .map(|n| n != 0)
            .map_err(|e| format!("Users query failed: {e}"))
    }

    /// Every user, oldest first.
    pub fn list_users(&self) -> Result<Vec<User>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {USER_COLUMNS} FROM users ORDER BY created_at, rowid"
            ))
            .map_err(|e| format!("Users query failed: {e}"))?;
        let rows = stmt
            .query_map([], user_row)
            .map_err(|e| format!("Users query failed: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("Users query failed: {e}"))
    }

    pub fn get_user(&self, id: &str) -> Result<Option<User>, String> {
        self.conn()
            .query_row(
                &format!("SELECT {USER_COLUMNS} FROM users WHERE id = ?1"),
                params![id],
                user_row,
            )
            .optional()
            .map_err(|e| format!("User query failed: {e}"))
    }

    /// A user by the name they sign in with, ignoring case, and their
    /// password's hash.
    pub fn user_for_login(&self, name: &str) -> Result<Option<(User, String)>, String> {
        let name = name.trim();
        let conn = self.conn();
        let find = |name: &str| {
            conn.query_row(
                &format!(
                    "SELECT {USER_COLUMNS}, password_hash FROM users
                     WHERE name = ?1 COLLATE NOCASE"
                ),
                params![name],
                |r| Ok((user_row(r)?, r.get::<_, String>(USER_COLUMN_COUNT)?)),
            )
            .optional()
            .map_err(|e| format!("User query failed: {e}"))
        };
        if let Some(found) = find(name)? {
            return Ok(Some(found));
        }
        // NOCASE knows only ASCII's cases. Names that differ in another
        // letter's case could both be added once: each still signs in as it
        // is written, and a spelling that could be either is nobody's.
        match names_like(&conn, name)?.as_slice() {
            [only] => find(only),
            _ => Ok(None),
        }
    }

    /// Add a user. Refused when the name is taken (ignoring case) or not one
    /// a user may have.
    pub fn create_user(
        &self,
        name: &str,
        password_hash: &str,
        admin: bool,
        now: i64,
    ) -> Result<User, String> {
        let name = name.trim();
        if !valid_user_name(name) {
            return Err(
                "A user name is 1 to 64 letters, digits, dots, dashes or underscores".into(),
            );
        }
        let user = User {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.to_string(),
            admin,
            shell: ShellAccess::Off,
            workspace_roots: Vec::new(),
            host_login: None,
            may_deploy: false,
            created_at: now,
        };
        let conn = self.conn();
        if !names_like(&conn, name)?.is_empty() {
            return Err(format!("There is already a user called {name}"));
        }
        conn.execute(
            "INSERT INTO users (id, name, password_hash, admin, shell, workspace_roots,
                                created_at, password_changed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, '[]', ?6, ?6)",
            params![
                user.id,
                user.name,
                password_hash,
                admin as i64,
                user.shell.as_str(),
                now
            ],
        )
        .map_err(|e| format!("Adding the user failed: {e}"))?;
        Ok(user)
    }

    /// Replace a user's password and sign out every browser they had.
    pub fn set_user_password(&self, id: &str, password_hash: &str, now: i64) -> Result<(), String> {
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("Password change failed: {e}"))?;
        let changed = tx
            .execute(
                "UPDATE users SET password_hash = ?2, password_changed_at = ?3 WHERE id = ?1",
                params![id, password_hash, now],
            )
            .map_err(|e| format!("Password change failed: {e}"))?;
        if changed == 0 {
            return Err("No such user".into());
        }
        tx.execute("DELETE FROM user_logins WHERE user_id = ?1", params![id])
            .map_err(|e| format!("Password change failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("Password change failed: {e}"))
    }

    /// Change what a user may do. Refused when it would leave no admin. One
    /// who may no longer deploy loses their apps to the admins for good.
    pub fn update_user(&self, id: &str, patch: &UserPatch) -> Result<User, String> {
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("User update failed: {e}"))?;
        let changed = tx
            .execute(
                "UPDATE users SET
                    admin = COALESCE(?2, admin),
                    shell = COALESCE(?3, shell),
                    workspace_roots = COALESCE(?4, workspace_roots),
                    host_login = CASE WHEN ?5 IS NULL THEN host_login ELSE NULLIF(?5, '') END,
                    may_deploy = COALESCE(?6, may_deploy)
                 WHERE id = ?1",
                params![
                    id,
                    patch.admin.map(i64::from),
                    patch.shell.map(ShellAccess::as_str),
                    patch
                        .workspace_roots
                        .as_ref()
                        .map(|r| serde_json::to_string(r).unwrap_or_else(|_| "[]".into())),
                    patch.host_login.as_deref(),
                    patch.may_deploy.map(i64::from)
                ],
            )
            .map_err(|e| format!("User update failed: {e}"))?;
        if changed == 0 {
            return Err("No such user".into());
        }
        refuse_no_admin(&tx)?;
        if patch.may_deploy == Some(false) {
            deploy_owners::release(&tx, id)?;
        }
        let user = tx
            .query_row(
                &format!("SELECT {USER_COLUMNS} FROM users WHERE id = ?1"),
                params![id],
                user_row,
            )
            .map_err(|e| format!("User update failed: {e}"))?;
        tx.commit()
            .map_err(|e| format!("User update failed: {e}"))?;
        Ok(user)
    }

    /// Remove a user and sign out their browsers. Refused for the last admin,
    /// even as the last user: a server back to no users would let trusted
    /// computers in again, which nobody should do by removing themselves.
    /// Their devices are the caller's to revoke (`owner::clients`), and their
    /// App Toolchest apps are the admins' from here on.
    pub fn delete_user(&self, id: &str) -> Result<bool, String> {
        let mut conn = self.conn();
        let tx = conn
            .transaction()
            .map_err(|e| format!("Removing the user failed: {e}"))?;
        tx.execute("DELETE FROM user_logins WHERE user_id = ?1", params![id])
            .map_err(|e| format!("Removing the user failed: {e}"))?;
        let removed = tx
            .execute("DELETE FROM users WHERE id = ?1", params![id])
            .map_err(|e| format!("Removing the user failed: {e}"))?;
        let admins: i64 = tx
            .query_row("SELECT COUNT(*) FROM users WHERE admin = 1", [], |r| {
                r.get(0)
            })
            .map_err(|e| format!("Removing the user failed: {e}"))?;
        if removed > 0 && admins == 0 {
            return Err("The last admin can't be removed: make someone else an admin first".into());
        }
        deploy_owners::release(&tx, id)?;
        tx.commit()
            .map_err(|e| format!("Removing the user failed: {e}"))?;
        Ok(removed > 0)
    }

    /// Keep a new sign-in: the SHA-256 of its token, good until `expires_at`.
    pub fn create_user_login(
        &self,
        token_hash: &str,
        user_id: &str,
        now: i64,
        expires_at: i64,
    ) -> Result<(), String> {
        let conn = self.conn();
        // Gone sign-ins go whenever a new one is kept.
        conn.execute(
            "DELETE FROM user_logins WHERE expires_at <= ?1",
            params![now],
        )
        .map_err(|e| format!("Sign-in failed: {e}"))?;
        conn.execute(
            "INSERT INTO user_logins (token_hash, user_id, created_at, last_seen, expires_at)
             VALUES (?1, ?2, ?3, ?3, ?4)",
            params![token_hash, user_id, now, expires_at],
        )
        .map_err(|e| format!("Sign-in failed: {e}"))?;
        Ok(())
    }

    /// The user a sign-in belongs to, while it hasn't expired. A sign-in used
    /// more than `refresh_after` seconds since it was last extended runs
    /// until `now + lifetime` from now on, so one in use never expires.
    pub fn user_for_login_token(
        &self,
        token_hash: &str,
        now: i64,
        lifetime: i64,
        refresh_after: i64,
    ) -> Result<Option<User>, String> {
        let conn = self.conn();
        let found = conn
            .query_row(
                &format!(
                    "SELECT {}, l.last_seen FROM user_logins l JOIN users u ON u.id = l.user_id
                     WHERE l.token_hash = ?1 AND l.expires_at > ?2",
                    USER_COLUMNS
                        .split(", ")
                        .map(|c| format!("u.{c}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                params![token_hash, now],
                |r| Ok((user_row(r)?, r.get::<_, i64>(USER_COLUMN_COUNT)?)),
            )
            .optional()
            .map_err(|e| format!("Sign-in query failed: {e}"))?;
        let Some((user, last_seen)) = found else {
            return Ok(None);
        };
        if now - last_seen >= refresh_after {
            conn.execute(
                "UPDATE user_logins SET last_seen = ?2, expires_at = ?3 WHERE token_hash = ?1",
                params![token_hash, now, now + lifetime],
            )
            .map_err(|e| format!("Sign-in update failed: {e}"))?;
        }
        Ok(Some(user))
    }

    /// Sign out one browser.
    pub fn delete_user_login(&self, token_hash: &str) -> Result<(), String> {
        self.conn()
            .execute(
                "DELETE FROM user_logins WHERE token_hash = ?1",
                params![token_hash],
            )
            .map(|_| ())
            .map_err(|e| format!("Sign-out failed: {e}"))
    }
}

/// The users' names that are `name`, ignoring case in every alphabet.
fn names_like(conn: &rusqlite::Connection, name: &str) -> Result<Vec<String>, String> {
    let wanted = name.to_lowercase();
    let mut stmt = conn
        .prepare("SELECT name FROM users")
        .map_err(|e| format!("Users query failed: {e}"))?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("Users query failed: {e}"))?;
    Ok(names
        .into_iter()
        .filter(|n| n.to_lowercase() == wanted)
        .collect())
}

/// Fail when users exist and none is an admin: nobody could manage them.
fn refuse_no_admin(conn: &rusqlite::Connection) -> Result<(), String> {
    let (users, admins): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(admin), 0) FROM users",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| format!("Users query failed: {e}"))?;
    if users > 0 && admins == 0 {
        return Err("A server with users needs at least one admin".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> InstanceDb {
        InstanceDb::open_in_memory()
    }

    #[test]
    fn a_name_is_unique_ignoring_case() {
        let db = db();
        assert!(!db.has_users().unwrap());
        let ann = db.create_user("Ann", "h1", true, 1).unwrap();
        assert!(db.has_users().unwrap());
        assert!(db.create_user("ann", "h2", false, 2).is_err());
        assert!(db.create_user("bad name", "h", false, 2).is_err());
        assert!(db.create_user("", "h", false, 2).is_err());
        let (found, hash) = db.user_for_login(" ANN ").unwrap().unwrap();
        assert_eq!(found, ann);
        assert_eq!(hash, "h1");
        assert!(db.user_for_login("bob").unwrap().is_none());
    }

    #[test]
    fn case_is_ignored_in_letters_with_accents_too() {
        let db = db();
        let elodie = db.create_user("Élodie", "h1", true, 1).unwrap();
        assert!(db.create_user("élodie", "h2", false, 2).is_err());
        for typed in ["Élodie", "élodie", " ÉLODIE "] {
            let (found, _) = db.user_for_login(typed).unwrap().unwrap();
            assert_eq!(found, elodie, "{typed}");
        }
        // Another letter is another name.
        assert!(db.user_for_login("elodie").unwrap().is_none());
        db.create_user("Elodie", "h3", false, 3).unwrap();
    }

    #[test]
    fn users_whose_names_differ_only_in_an_accented_letters_case_keep_their_own() {
        let db = db();
        let small = db.create_user("émile", "h1", true, 1).unwrap();
        // As one could be added before: past the check, not the index.
        db.conn()
            .execute(
                "INSERT INTO users (id, name, password_hash, created_at, password_changed_at)
                 VALUES ('big', 'Émile', 'h2', 2, 2)",
                [],
            )
            .unwrap();
        let find = |typed: &str| db.user_for_login(typed).unwrap();
        assert_eq!(find("émile").unwrap(), (small, "h1".into()));
        let (big, hash) = find("Émile").unwrap();
        assert_eq!((big.id.as_str(), hash.as_str()), ("big", "h2"));
        // The rest in either case still finds its own, as it always did.
        assert_eq!(find("ÉMILE").unwrap().0.id, "big");
        assert_eq!(db.list_users().unwrap().len(), 2);
    }

    #[test]
    fn a_name_that_could_be_two_users_is_neither() {
        let db = db();
        for (id, name) in [("a", "éÉ"), ("b", "Éé")] {
            db.conn()
                .execute(
                    "INSERT INTO users (id, name, password_hash, created_at, password_changed_at)
                     VALUES (?1, ?2, 'h', 1, 1)",
                    params![id, name],
                )
                .unwrap();
        }
        assert!(db.user_for_login("éé").unwrap().is_none());
        assert_eq!(db.user_for_login("Éé").unwrap().unwrap().0.id, "b");
    }

    #[test]
    fn the_last_admin_stays() {
        let db = db();
        let ann = db.create_user("ann", "h", true, 1).unwrap();
        let bob = db.create_user("bob", "h", false, 2).unwrap();
        let demote = UserPatch {
            admin: Some(false),
            ..Default::default()
        };
        assert!(db.update_user(&ann.id, &demote).is_err());
        assert!(db.delete_user(&ann.id).is_err());
        assert!(db.get_user(&ann.id).unwrap().unwrap().admin);

        let promoted = db
            .update_user(
                &bob.id,
                &UserPatch {
                    admin: Some(true),
                    shell: Some(ShellAccess::Sandboxed),
                    workspace_roots: Some(vec!["/srv/a".into()]),
                    host_login: Some("bob".into()),
                    may_deploy: Some(true),
                },
            )
            .unwrap();
        assert!(promoted.admin && promoted.may_deploy && !bob.may_deploy);
        assert_eq!(promoted.shell, ShellAccess::Sandboxed);
        assert_eq!(promoted.workspace_roots, vec!["/srv/a".to_string()]);
        assert_eq!(promoted.host_login.as_deref(), Some("bob"));
        // Left out, it stays; empty, it goes.
        let same = db.update_user(&bob.id, &UserPatch::default()).unwrap();
        assert_eq!(same.host_login.as_deref(), Some("bob"));
        assert!(same.may_deploy);
        let cleared = db
            .update_user(
                &bob.id,
                &UserPatch {
                    host_login: Some(String::new()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(cleared.host_login, None);
        let promoted = db
            .update_user(
                &bob.id,
                &UserPatch {
                    host_login: Some("bob".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(db.delete_user(&ann.id).unwrap());
        assert_eq!(db.list_users().unwrap(), vec![promoted.clone()]);
        // The last admin stays even as the last user: no users would let
        // trusted computers back in.
        assert!(db.delete_user(&bob.id).is_err());
        assert_eq!(db.list_users().unwrap(), vec![promoted]);
    }

    #[test]
    fn the_column_count_matches_the_columns() {
        assert_eq!(USER_COLUMNS.split(',').count(), USER_COLUMN_COUNT);
    }

    #[test]
    fn a_host_login_is_a_plain_unix_name() {
        for ok in ["bob", "_svc", "a-b_1"] {
            assert!(valid_host_login(ok), "{ok}");
        }
        for bad in [
            "",
            "-oProxyCommand=x",
            "Bob",
            "1bob",
            "bob@host",
            "a b",
            &"a".repeat(33),
        ] {
            assert!(!valid_host_login(bad), "{bad}");
        }
    }

    #[test]
    fn a_sign_in_slides_and_ends() {
        let db = db();
        let ann = db.create_user("ann", "h", true, 0).unwrap();
        let day = 86_400;
        db.create_user_login("t1", &ann.id, 0, 30 * day).unwrap();
        let find = |now| db.user_for_login_token("t1", now, 30 * day, 60).unwrap();
        // Used on day 29, it runs to day 59.
        assert_eq!(find(29 * day).unwrap().id, ann.id);
        assert!(find(58 * day).is_some());
        assert!(find(200 * day).is_none());

        db.create_user_login("t2", &ann.id, 0, 30 * day).unwrap();
        db.delete_user_login("t2").unwrap();
        assert!(db.user_for_login_token("t2", 1, day, 60).unwrap().is_none());
    }

    #[test]
    fn a_new_password_signs_everyone_out() {
        let db = db();
        let ann = db.create_user("ann", "old", true, 0).unwrap();
        db.create_user_login("t", &ann.id, 0, 100).unwrap();
        db.set_user_password(&ann.id, "new", 5).unwrap();
        assert!(db.user_for_login_token("t", 1, 100, 60).unwrap().is_none());
        assert_eq!(db.user_for_login("ann").unwrap().unwrap().1, "new");
        assert!(db.set_user_password("nobody", "x", 5).is_err());
    }

    #[test]
    fn removing_a_user_signs_them_out() {
        let db = db();
        db.create_user("ann", "h", true, 0).unwrap();
        let bob = db.create_user("bob", "h", false, 0).unwrap();
        db.create_user_login("t", &bob.id, 0, 100).unwrap();
        assert!(db.delete_user(&bob.id).unwrap());
        assert!(db.user_for_login_token("t", 1, 100, 60).unwrap().is_none());
    }
}
