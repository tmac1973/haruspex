//! Storage for the pull request a Code session is bound to
//! (`code_session_prs`). The rules (binding, polling, Auto-fix) are
//! `code_tools/github_pr`'s; this only reads and writes the row.

use super::*;
use crate::code_tools::github_pr::{PrSnapshot, PrVia};
use rusqlite::{params, OptionalExtension};

/// A session's bound PR, and what the watcher keeps about it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct CodeSessionPr {
    pub session_id: String,
    /// `owner/name`, lowercase.
    pub repo: String,
    #[ts(type = "number")]
    pub number: u64,
    pub url: String,
    pub head_branch: String,
    /// The backend the watcher uses for it.
    pub via: PrVia,
    /// The GitHub MCP server's id, from the frontend's settings, for the
    /// MCP backend; None when it isn't set up.
    pub mcp_server_id: Option<String>,
    /// The account the backend was signed in as when the PR was bound. Its
    /// own comments never wake the session.
    pub login: String,
    /// That account may push to the PR's branch (Auto-fix needs it).
    pub can_push: bool,
    pub auto_fix: bool,
    pub auto_merge: bool,
    /// The last poll's answer; None until the first.
    pub snapshot: Option<PrSnapshot>,
    /// The watcher's memory of what it has already reported.
    #[ts(type = "unknown")]
    pub seen: serde_json::Value,
    /// Events held for Auto-fix.
    #[ts(type = "unknown")]
    pub pending: serde_json::Value,
    /// Auto-fix tries per problem.
    #[ts(type = "unknown")]
    pub tries: serde_json::Value,
    /// RFC 3339 times.
    pub quiet_since: Option<String>,
    pub next_poll_at: Option<String>,
    pub bound_at: String,
}

impl CodeSessionPr {
    /// A new binding: switches off, nothing seen or held yet.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: &str,
        snapshot: PrSnapshot,
        via: PrVia,
        mcp_server_id: Option<String>,
        login: String,
        can_push: bool,
        bound_at: String,
    ) -> Self {
        Self {
            session_id: session_id.to_string(),
            repo: snapshot.pr.repo.clone(),
            number: snapshot.pr.number,
            url: snapshot.url.clone(),
            head_branch: snapshot.head_branch.clone(),
            via,
            mcp_server_id,
            login,
            can_push,
            auto_fix: false,
            auto_merge: false,
            snapshot: Some(snapshot),
            seen: serde_json::json!({}),
            pending: serde_json::json!([]),
            tries: serde_json::json!({}),
            quiet_since: None,
            next_poll_at: None,
            bound_at,
        }
    }

    /// Its PR is open, or hasn't been read yet.
    pub fn is_open(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_none_or(|s| s.state == crate::code_tools::github_pr::PrState::Open)
    }
}

const COLUMNS: &str = "session_id, repo, number, url, head_branch, via, mcp_server_id, login, \
     can_push, auto_fix, auto_merge, snapshot, seen, pending, tries, quiet_since, next_poll_at, \
     bound_at";

fn via_text(via: PrVia) -> &'static str {
    match via {
        PrVia::Gh => "gh",
        PrVia::Mcp => "mcp",
    }
}

fn json_text<T: Serialize>(v: &T) -> Result<String, String> {
    serde_json::to_string(v).map_err(|e| e.to_string())
}

/// A JSON column that no longer parses reads as its empty value rather than
/// failing every read of the row.
fn json_or(text: Option<String>, empty: serde_json::Value) -> serde_json::Value {
    text.and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(empty)
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CodeSessionPr> {
    let via: String = row.get(5)?;
    let number: i64 = row.get(2)?;
    let snapshot: Option<String> = row.get(11)?;
    Ok(CodeSessionPr {
        session_id: row.get(0)?,
        repo: row.get(1)?,
        number: number.max(0) as u64,
        url: row.get(3)?,
        head_branch: row.get(4)?,
        via: if via == "mcp" { PrVia::Mcp } else { PrVia::Gh },
        mcp_server_id: row.get(6)?,
        login: row.get(7)?,
        can_push: row.get(8)?,
        auto_fix: row.get(9)?,
        auto_merge: row.get(10)?,
        snapshot: snapshot.and_then(|s| serde_json::from_str(&s).ok()),
        seen: json_or(row.get(12)?, serde_json::json!({})),
        pending: json_or(row.get(13)?, serde_json::json!([])),
        tries: json_or(row.get(14)?, serde_json::json!({})),
        quiet_since: row.get(15)?,
        next_poll_at: row.get(16)?,
        bound_at: row.get(17)?,
    })
}

impl Database {
    pub fn code_session_pr(&self, session_id: &str) -> Result<Option<CodeSessionPr>, String> {
        self.conn()
            .query_row(
                &format!("SELECT {COLUMNS} FROM code_session_prs WHERE session_id = ?1"),
                params![session_id],
                read_row,
            )
            .optional()
            .map_err(|e| format!("Reading a session's PR failed: {e}"))
    }

    /// Bind `row`'s PR to its session, replacing any PR bound before.
    pub fn put_code_session_pr(&self, row: &CodeSessionPr) -> Result<(), String> {
        let snapshot = row.snapshot.as_ref().map(json_text).transpose()?;
        self.conn()
            .execute(
                &format!(
                    "INSERT OR REPLACE INTO code_session_prs ({COLUMNS})
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                             ?16, ?17, ?18)"
                ),
                params![
                    row.session_id,
                    row.repo,
                    row.number as i64,
                    row.url,
                    row.head_branch,
                    via_text(row.via),
                    row.mcp_server_id,
                    row.login,
                    row.can_push,
                    row.auto_fix,
                    row.auto_merge,
                    snapshot,
                    json_text(&row.seen)?,
                    json_text(&row.pending)?,
                    json_text(&row.tries)?,
                    row.quiet_since,
                    row.next_poll_at,
                    row.bound_at,
                ],
            )
            .map_err(|e| format!("Saving a session's PR failed: {e}"))?;
        Ok(())
    }

    pub fn delete_code_session_pr(&self, session_id: &str) -> Result<(), String> {
        self.conn()
            .execute(
                "DELETE FROM code_session_prs WHERE session_id = ?1",
                params![session_id],
            )
            .map_err(|e| format!("Unlinking a session's PR failed: {e}"))?;
        Ok(())
    }
}
