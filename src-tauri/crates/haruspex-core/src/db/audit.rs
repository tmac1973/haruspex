//! The audit log: who did what to this instance, and from where.
//!
//! One row per sign-in, pairing, throttle, and call that changes state or
//! matters for security (`http_api::audit` says which). A row names the
//! caller (their user and device, with the names they had then), the
//! address the request came from, the command, the id it acted on and how
//! it ended. It never holds a secret, token, password or message: the
//! writers hand over names and ids only.
//!
//! It is bounded: rows older than [`KEEP_DAYS`] go, and past [`KEEP_ROWS`]
//! the oldest go, pruned as new ones come in.

use super::*;
use rusqlite::params;

/// How long a row is kept.
pub const KEEP_DAYS: i64 = 90;

/// The most rows kept.
pub const KEEP_ROWS: i64 = 50_000;

/// Prune every this many rows written, not on every one.
const PRUNE_EVERY: i64 = 100;

/// Who made a request, as the log names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditActor {
    /// A browser signed in with a name and password.
    User,
    /// A paired device (and its user, on a server with users).
    Device,
    /// A trusted computer, or an in-process caller with a token: nobody in
    /// particular.
    Trusted,
    /// Someone on the guest chat link.
    Guest,
    /// The server's own command line.
    Cli,
    /// Not signed in: a failed sign-in or pairing, or a throttled address.
    Anonymous,
}

impl AuditActor {
    fn as_str(self) -> &'static str {
        match self {
            AuditActor::User => "user",
            AuditActor::Device => "device",
            AuditActor::Trusted => "trusted",
            AuditActor::Guest => "guest",
            AuditActor::Cli => "cli",
            AuditActor::Anonymous => "anonymous",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "user" => AuditActor::User,
            "device" => AuditActor::Device,
            "trusted" => AuditActor::Trusted,
            "guest" => AuditActor::Guest,
            "cli" => AuditActor::Cli,
            _ => AuditActor::Anonymous,
        }
    }
}

/// How a call ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditOutcome {
    Ok,
    /// Not allowed: a wrong password or code, a missing scope, a throttle.
    Refused,
    /// Allowed, and it failed.
    Failed,
}

impl AuditOutcome {
    fn as_str(self) -> &'static str {
        match self {
            AuditOutcome::Ok => "ok",
            AuditOutcome::Refused => "refused",
            AuditOutcome::Failed => "failed",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "ok" => AuditOutcome::Ok,
            "refused" => AuditOutcome::Refused,
            _ => AuditOutcome::Failed,
        }
    }

    /// The outcome an HTTP status means.
    pub fn of_status(status: u16) -> Self {
        match status {
            200..=399 => AuditOutcome::Ok,
            401 | 403 | 429 => AuditOutcome::Refused,
            _ => AuditOutcome::Failed,
        }
    }
}

/// A row to write. `at` is filled in when it's left at 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAuditEntry {
    /// Unix milliseconds.
    pub at: i64,
    pub actor: AuditActor,
    pub user_id: Option<String>,
    pub user_name: Option<String>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    /// The client's address, after a trusted proxy's `X-Forwarded-For`.
    pub peer: Option<String>,
    /// The command (`settings_update_section`), or `sign_in`, `pair`,
    /// `throttled`.
    pub action: String,
    /// The id it acted on: a section, a user's or device's id, a job's id.
    pub target: Option<String>,
    pub outcome: AuditOutcome,
}

impl NewAuditEntry {
    pub fn new(actor: AuditActor, action: impl Into<String>, outcome: AuditOutcome) -> Self {
        Self {
            at: 0,
            actor,
            user_id: None,
            user_name: None,
            device_id: None,
            device_name: None,
            peer: None,
            action: action.into(),
            target: None,
            outcome,
        }
    }
}

/// A row as it is read back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub id: i64,
    /// Unix milliseconds.
    pub at: i64,
    pub actor: AuditActor,
    pub user_id: Option<String>,
    pub user_name: Option<String>,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub peer: Option<String>,
    pub action: String,
    pub target: Option<String>,
    pub outcome: AuditOutcome,
}

/// Which rows to read, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditQuery {
    /// Unix milliseconds: rows at or after it.
    #[serde(default)]
    pub since: Option<i64>,
    /// A user's id or name (any case), or a device's id or name.
    #[serde(default)]
    pub who: Option<String>,
    /// At most this many; 0 or none is 200.
    #[serde(default)]
    pub limit: Option<u32>,
}

const COLUMNS: &str =
    "id, at, actor, user_id, user_name, device_id, device_name, peer, action, target, outcome";

fn entry_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<AuditEntry> {
    Ok(AuditEntry {
        id: r.get(0)?,
        at: r.get(1)?,
        actor: AuditActor::parse(&r.get::<_, String>(2)?),
        user_id: r.get(3)?,
        user_name: r.get(4)?,
        device_id: r.get(5)?,
        device_name: r.get(6)?,
        peer: r.get(7)?,
        action: r.get(8)?,
        target: r.get(9)?,
        outcome: AuditOutcome::parse(&r.get::<_, String>(10)?),
    })
}

impl InstanceDb {
    /// Write one row, and now and then drop the rows past the limits.
    pub fn audit_add(&self, e: &NewAuditEntry) -> Result<(), String> {
        let at = if e.at > 0 {
            e.at
        } else {
            chrono::Utc::now().timestamp_millis()
        };
        let conn = self.conn();
        conn.execute(
            "INSERT INTO audit_log (at, actor, user_id, user_name, device_id, device_name,
                                    peer, action, target, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                at,
                e.actor.as_str(),
                e.user_id,
                e.user_name,
                e.device_id,
                e.device_name,
                e.peer,
                e.action,
                e.target,
                e.outcome.as_str(),
            ],
        )
        .map_err(|err| format!("Audit log write failed: {err}"))?;
        let id = conn.last_insert_rowid();
        if id % PRUNE_EVERY == 0 {
            prune(&conn, id, chrono::Utc::now().timestamp_millis())?;
        }
        Ok(())
    }

    /// Rows that match `q`, newest first.
    pub fn audit_list(&self, q: &AuditQuery) -> Result<Vec<AuditEntry>, String> {
        let limit = match q.limit {
            Some(n) if n > 0 => n,
            _ => 200,
        };
        let conn = self.conn();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM audit_log
                 WHERE (?1 IS NULL OR at >= ?1)
                   AND (?2 IS NULL
                        OR user_id = ?2 OR user_name = ?2 COLLATE NOCASE
                        OR device_id = ?2 OR device_name = ?2 COLLATE NOCASE)
                 ORDER BY id DESC LIMIT ?3"
            ))
            .map_err(|e| format!("Audit log query failed: {e}"))?;
        let rows = stmt
            .query_map(params![q.since, q.who, limit], entry_row)
            .map_err(|e| format!("Audit log query failed: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("Audit log query failed: {e}"))
    }
}

/// Drop rows older than [`KEEP_DAYS`] before `now`, and all but the newest
/// [`KEEP_ROWS`] up to row `last`.
fn prune(conn: &Connection, last: i64, now: i64) -> Result<(), String> {
    let cutoff = now - KEEP_DAYS * 86_400_000;
    conn.execute(
        "DELETE FROM audit_log WHERE at < ?1 OR id <= ?2",
        params![cutoff, last - KEEP_ROWS],
    )
    .map(|_| ())
    .map_err(|e| format!("Audit log prune failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(action: &str) -> NewAuditEntry {
        NewAuditEntry::new(AuditActor::Device, action, AuditOutcome::Ok)
    }

    #[test]
    fn rows_come_back_newest_first_and_filtered() {
        let db = InstanceDb::open_in_memory();
        let mut a = entry("settings_update_section");
        a.at = 1_000;
        a.user_id = Some("u1".into());
        a.user_name = Some("Ann".into());
        a.device_id = Some("d1".into());
        a.device_name = Some("laptop".into());
        a.peer = Some("192.0.2.4".into());
        a.target = Some("inference".into());
        db.audit_add(&a).unwrap();
        let mut b = NewAuditEntry::new(AuditActor::Anonymous, "sign_in", AuditOutcome::Refused);
        b.at = 2_000;
        db.audit_add(&b).unwrap();

        let all = db.audit_list(&AuditQuery::default()).unwrap();
        assert_eq!(
            all.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(),
            ["sign_in", "settings_update_section"]
        );
        let first = &all[1];
        assert_eq!(first.actor, AuditActor::Device);
        assert_eq!(first.device_name.as_deref(), Some("laptop"));
        assert_eq!(first.peer.as_deref(), Some("192.0.2.4"));
        assert_eq!(first.target.as_deref(), Some("inference"));
        assert_eq!(all[0].outcome, AuditOutcome::Refused);

        let since = AuditQuery {
            since: Some(1_500),
            ..Default::default()
        };
        assert_eq!(db.audit_list(&since).unwrap().len(), 1);
        for who in ["ann", "u1", "LAPTOP", "d1"] {
            let q = AuditQuery {
                who: Some(who.into()),
                ..Default::default()
            };
            let found = db.audit_list(&q).unwrap();
            assert_eq!(found.len(), 1, "{who}");
            assert_eq!(found[0].action, "settings_update_section");
        }
        let one = AuditQuery {
            limit: Some(1),
            ..Default::default()
        };
        assert_eq!(db.audit_list(&one).unwrap()[0].action, "sign_in");
    }

    #[test]
    fn a_row_without_a_time_gets_now() {
        let db = InstanceDb::open_in_memory();
        db.audit_add(&entry("secret_set")).unwrap();
        let at = db.audit_list(&AuditQuery::default()).unwrap()[0].at;
        assert!((chrono::Utc::now().timestamp_millis() - at).abs() < 60_000);
    }

    #[test]
    fn old_rows_and_rows_past_the_cap_are_pruned() {
        let db = InstanceDb::open_in_memory();
        let now = 100 * 86_400_000;
        let mut old = entry("old");
        old.at = now - (KEEP_DAYS + 1) * 86_400_000;
        db.audit_add(&old).unwrap();
        let mut recent = entry("recent");
        recent.at = now - 86_400_000;
        db.audit_add(&recent).unwrap();
        db.with_conn(|c| prune(c, 2, now)).unwrap();
        let left = db.audit_list(&AuditQuery::default()).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].action, "recent");

        // Past the cap, only the newest KEEP_ROWS up to `last` stay.
        db.with_conn(|c| prune(c, KEEP_ROWS + 2, now)).unwrap();
        assert!(db.audit_list(&AuditQuery::default()).unwrap().is_empty());
    }

    #[test]
    fn writes_prune_as_they_go() {
        let db = InstanceDb::open_in_memory();
        let mut old = entry("old");
        old.at = 1;
        db.audit_add(&old).unwrap();
        for _ in 1..PRUNE_EVERY {
            db.audit_add(&entry("new")).unwrap();
        }
        let q = AuditQuery {
            limit: Some(1000),
            ..Default::default()
        };
        let left = db.audit_list(&q).unwrap();
        assert_eq!(left.len() as i64, PRUNE_EVERY - 1);
        assert!(left.iter().all(|e| e.action == "new"));
    }

    #[test]
    fn outcomes_follow_the_status() {
        assert_eq!(AuditOutcome::of_status(200), AuditOutcome::Ok);
        assert_eq!(AuditOutcome::of_status(403), AuditOutcome::Refused);
        assert_eq!(AuditOutcome::of_status(429), AuditOutcome::Refused);
        assert_eq!(AuditOutcome::of_status(400), AuditOutcome::Failed);
        assert_eq!(AuditOutcome::of_status(500), AuditOutcome::Failed);
    }
}
