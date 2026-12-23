//! Persistence for Code-tab sessions, keyed by id.
//!
//! A session is identified by its id, never by its folder: two sessions may
//! work in the same project, and a fork shares its source's root. `root` is
//! fixed at creation and is the session's boundary for its whole life.
//!
//! The thread is one JSON blob (a `CodeSessionSnapshot`, see
//! `src/lib/code/session.ts`) rewritten after every turn: a snapshot cannot
//! half-apply, and the write has to happen per turn because a shutdown hook
//! never runs when the power goes.
//! The snapshot's index-keyed sidecars (steps, stats, stops) have no home in
//! the `messages` table, and nothing queries inside a thread.
//!
//! Rust parses the snapshot in exactly one place, `fork_thread`, and only as
//! far as it needs to cut a prefix: the version, `messages`, the four
//! index-keyed maps, and `compaction`'s cut. Everything else is passed through
//! untouched.

use super::types::CodeLocation;
use super::*;
use rusqlite::{params, OptionalExtension};
use serde_json::{Map, Value};

/// Must match `CODE_SESSION_VERSION` in `src/lib/code/session.ts`. A fork of
/// a thread written under another version is refused rather than guessed at.
pub const CODE_SESSION_VERSION: u64 = 1;

/// The snapshot fields keyed by message index (as JSON object keys, so
/// stringified integers). A fork keeps only the entries below its cut.
const INDEX_KEYED_MAPS: [&str; 4] = [
    "messageSteps",
    "messageStats",
    "messageStops",
    "messageHistorySent",
];

/// One row of the session sidebar. Never carries the thread: the list is
/// read on every sidebar render and threads can be large.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CodeSessionSummary {
    pub id: String,
    pub title: String,
    pub root: String,
    /// See [`CodeSessionRow::wsl_distro`].
    pub wsl_distro: Option<String>,
    #[ts(type = "number")]
    pub updated_at: i64,
    pub forked_from: Option<String>,
    pub read_only: bool,
    /// The git worktree Haruspex made for this session (a fork), if any.
    pub worktree: Option<String>,
}

/// A full session row.
#[derive(Clone, Debug, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CodeSessionRow {
    pub id: String,
    /// `''` until the first turn names the session.
    pub title: String,
    /// Canonical project folder, fixed for the session's life. A Linux path
    /// when `wsl_distro` is set.
    pub root: String,
    /// The WSL distro `root` is inside (Windows only); `null` for a folder on
    /// the host. See `command_run/wsl.rs`.
    pub wsl_distro: Option<String>,
    /// JSON `BackendOverride`; `null` means the global backend.
    pub backend: Option<String>,
    /// `null` means the global reasoning effort.
    pub reasoning_effort: Option<String>,
    /// `CodeSessionSnapshot` JSON.
    pub thread: String,
    pub forked_from: Option<String>,
    /// Message index in the source the fork was cut at.
    #[ts(type = "number | null")]
    pub forked_at: Option<i64>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    /// May read and search, not write: a fork that shares its source's folder.
    pub read_only: bool,
    /// The top folder of the git worktree Haruspex made for this session (a
    /// worktree fork). Deleting the session offers to remove it.
    pub worktree: Option<String>,
    /// Other sessions' changed-file notices up to this time (ms) have been
    /// given to this one's agent. `null` for a session saved before this
    /// was kept: its `updated_at` stands in.
    #[ts(type = "number | null")]
    pub notices_seen_at: Option<i64>,
    /// The checked-out branch the agent was last told or saw. `null`: never
    /// told; `''`: told there was none (not a repo).
    pub agent_branch: Option<String>,
    /// JSON array of the helper ids this session offers; `null` means the
    /// ones switched on in Settings → Code → Helpers.
    pub helpers: Option<String>,
    /// JSON object of this session's own helper settings, keyed by helper id
    /// (`{"3d":{"backend":…}}`); `null` means Settings → Code → Helpers.
    pub helper_config: Option<String>,
    /// JSON array of MCP server ids this session offers; `null` means the
    /// servers with Code enabled in Settings → MCP servers.
    pub mcp_servers: Option<String>,
    /// Whether the agent's file tools may reach outside `root`; `null` means
    /// Settings → Code → Files outside the folder.
    pub outside_folder: Option<bool>,
}

/// A header edit. Each field is three-state: absent leaves the column alone,
/// `null` clears it (back to the global setting), a value sets it. `title`
/// cannot be null (the column is NOT NULL), so it is only two-state.
#[derive(Clone, Debug, Default, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeSessionMetaPatch {
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "present")]
    #[ts(optional = nullable)]
    pub backend: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[ts(optional = nullable)]
    pub effort: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[ts(optional = nullable)]
    pub helpers: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[ts(optional = nullable)]
    pub helper_config: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[ts(optional = nullable)]
    pub mcp_servers: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    #[ts(optional = nullable)]
    pub outside_folder: Option<Option<bool>>,
}

/// How a save based on a stated version went (see
/// [`UserDb::save_code_session_from`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CodeSessionSaved {
    /// False: the session was saved from somewhere else since, and nothing
    /// was written.
    pub saved: bool,
    /// The session's version now: what the next save is based on.
    #[ts(type = "number")]
    pub updated_at: i64,
}

/// Marks a field that was present in the payload, `null` included, so
/// `#[serde(default)]` alone is what an absent field produces.
fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

const ROW_COLUMNS: &str = "id, title, root, backend, reasoning_effort, thread, \
     forked_from, forked_at, created_at, updated_at, read_only, worktree, \
     notices_seen_at, agent_branch, wsl_distro, helpers, helper_config, mcp_servers, \
     outside_folder";

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CodeSessionRow> {
    Ok(CodeSessionRow {
        id: row.get(0)?,
        title: row.get(1)?,
        root: row.get(2)?,
        backend: row.get(3)?,
        reasoning_effort: row.get(4)?,
        thread: row.get(5)?,
        forked_from: row.get(6)?,
        forked_at: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        read_only: row.get(10)?,
        worktree: row.get(11)?,
        notices_seen_at: row.get(12)?,
        agent_branch: row.get(13)?,
        wsl_distro: row.get(14)?,
        helpers: row.get(15)?,
        helper_config: row.get(16)?,
        mcp_servers: row.get(17)?,
        outside_folder: row.get(18)?,
    })
}

/// A random v4 UUID. `ring` is already ours (the secret store); not worth a
/// `uuid` dependency for sixteen bytes.
fn new_session_id() -> Result<String, String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut b = [0u8; 16];
    SystemRandom::new()
        .fill(&mut b)
        .map_err(|_| "Code session id: no randomness available".to_string())?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

/// The thread a new session starts with: a valid, empty snapshot, so a fork
/// or a load of a session that never ran a turn still parses.
fn empty_thread(now: i64) -> String {
    serde_json::json!({
        "version": CODE_SESSION_VERSION,
        "savedAt": now,
        "messages": [],
        "messageSteps": {},
        "messageStats": {},
        "messageStops": {},
        "messageHistorySent": {}
    })
    .to_string()
}

/// Cut a snapshot to messages `[0, at)`, keeping only the sidecar entries for
/// those indices, and the compaction only when its summary still covers a
/// prefix of them. Errors on a snapshot of another version, a malformed one,
/// or `at` past the end — a fork the caller asked for at a message that does
/// not exist is a bug upstream, not something to round down silently.
pub fn fork_thread(thread: &str, at: usize) -> Result<String, String> {
    let mut snap: Map<String, Value> = serde_json::from_str(thread)
        .map_err(|e| format!("Code session thread is not a JSON object: {e}"))?;
    match snap.get("version").and_then(Value::as_u64) {
        Some(CODE_SESSION_VERSION) => {}
        other => {
            return Err(format!(
                "Code session thread version {} is not {CODE_SESSION_VERSION}",
                other.map_or_else(|| "missing".to_string(), |v| v.to_string())
            ))
        }
    }
    let messages = snap
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .ok_or("Code session thread has no messages array")?;
    if at > messages.len() {
        return Err(format!(
            "Fork point {at} is past the end of a {}-message thread",
            messages.len()
        ));
    }
    messages.truncate(at);

    for key in INDEX_KEYED_MAPS {
        let kept = match snap.get(key) {
            Some(Value::Object(map)) => map
                .iter()
                .filter(|(k, _)| k.parse::<usize>().is_ok_and(|i| i < at))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            // Absent or null: decode treats both as empty; write it explicitly.
            _ => Map::new(),
        };
        snap.insert(key.to_string(), Value::Object(kept));
    }

    // `compaction` summarises messages `[0, compaction.at)`. A fork that keeps
    // all of those keeps the summary; one that cuts inside them would hand
    // the model a summary of messages it no longer has, so it goes.
    let summary_kept = snap
        .get("compaction")
        .and_then(|c| c.get("at"))
        .and_then(Value::as_u64)
        .is_some_and(|cut| cut <= at as u64);
    if !summary_kept {
        snap.remove("compaction");
    }
    // The tokens and cost counted so far were spent by the source; a fork
    // counts its own.
    snap.remove("usage");
    Ok(Value::Object(snap).to_string())
}

/// `"<title> (fork)"`, without a leading space for a session not yet named.
pub fn fork_title(title: &str) -> String {
    if title.is_empty() {
        "(fork)".to_string()
    } else {
        format!("{title} (fork)")
    }
}

/// The root to store for `location`: a host folder canonical (it must be an
/// existing directory), a WSL root as given. `what` starts the error.
fn stored_root(location: &CodeLocation, what: &str) -> Result<String, String> {
    let root = &location.root;
    if location.wsl_distro.is_some() {
        if !root.starts_with('/') {
            return Err(format!("{what} {root} is not a Linux path"));
        }
        return Ok(root.clone());
    }
    let canonical = std::fs::canonicalize(root).map_err(|e| format!("{what} {root}: {e}"))?;
    if !canonical.is_dir() {
        return Err(format!("{what} {root} is not a folder"));
    }
    // `C:\proj`, not `\\?\C:\proj`: the root reaches the prompt, links and git.
    crate::file_util::strip_verbatim(&canonical)
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| format!("{what} {root} is not valid UTF-8"))
}

/// Whether `root` is `dir` or inside it, comparing whole components. Both
/// are stored roots: canonical host paths, or Linux paths in one distro.
fn root_is_within(root: &str, dir: &str) -> bool {
    std::path::Path::new(root).starts_with(std::path::Path::new(dir))
}

impl UserDb {
    /// Newest first, so the sidebar's most recent session leads its folder.
    pub fn list_code_sessions(&self) -> Result<Vec<CodeSessionSummary>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare(
                "SELECT id, title, root, updated_at, forked_from, read_only, worktree,
                    wsl_distro
                 FROM code_sessions ORDER BY updated_at DESC, id",
            )
            .map_err(|e| format!("Code session list failed: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(CodeSessionSummary {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    root: row.get(2)?,
                    updated_at: row.get(3)?,
                    forked_from: row.get(4)?,
                    read_only: row.get(5)?,
                    worktree: row.get(6)?,
                    wsl_distro: row.get(7)?,
                })
            })
            .map_err(|e| format!("Code session list failed: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Code session list failed: {e}"))
    }

    /// [`Self::create_code_session_at`] for a host folder.
    pub fn create_code_session(
        &self,
        root: &str,
        backend: Option<&str>,
        effort: Option<&str>,
    ) -> Result<CodeSessionRow, String> {
        let location = CodeLocation {
            wsl_distro: None,
            root: root.to_string(),
        };
        self.create_code_session_at(&location, backend, effort)
    }

    /// Create an empty session at `location`. A host folder must be an
    /// existing directory and is stored canonical, so two spellings of one
    /// folder group together in the sidebar; a WSL one must already be
    /// canonical (by `code_tools::wsl::resolve_location`, inside the distro).
    pub fn create_code_session_at(
        &self,
        location: &CodeLocation,
        backend: Option<&str>,
        effort: Option<&str>,
    ) -> Result<CodeSessionRow, String> {
        self.create_code_session_in(location, None, backend, effort)
    }

    /// [`Self::create_code_session_at`], recording `worktree` as the linked
    /// worktree made for the session (`location` is inside it).
    pub fn create_code_session_in(
        &self,
        location: &CodeLocation,
        worktree: Option<&str>,
        backend: Option<&str>,
        effort: Option<&str>,
    ) -> Result<CodeSessionRow, String> {
        let root = stored_root(location, "Code session folder")?;
        let now = chrono_now();
        let row = CodeSessionRow {
            id: new_session_id()?,
            title: String::new(),
            root,
            wsl_distro: location.wsl_distro.clone(),
            backend: backend.map(str::to_string),
            reasoning_effort: effort.map(str::to_string),
            thread: empty_thread(now),
            forked_from: None,
            forked_at: None,
            created_at: now,
            updated_at: now,
            read_only: false,
            worktree: worktree.map(str::to_string),
            notices_seen_at: None,
            agent_branch: None,
            helpers: None,
            helper_config: None,
            mcp_servers: None,
            outside_folder: None,
        };
        self.insert_code_session(&row)?;
        Ok(row)
    }

    fn insert_code_session(&self, row: &CodeSessionRow) -> Result<(), String> {
        let conn = self.conn();
        conn.execute(
            &format!(
                "INSERT INTO code_sessions ({ROW_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)"
            ),
            params![
                row.id,
                row.title,
                row.root,
                row.backend,
                row.reasoning_effort,
                row.thread,
                row.forked_from,
                row.forked_at,
                row.created_at,
                row.updated_at,
                row.read_only,
                row.worktree,
                row.notices_seen_at,
                row.agent_branch,
                row.wsl_distro,
                row.helpers,
                row.helper_config,
                row.mcp_servers,
                row.outside_folder
            ],
        )
        .map_err(|e| format!("Code session create failed: {e}"))?;
        Ok(())
    }

    pub fn load_code_session(&self, id: &str) -> Result<CodeSessionRow, String> {
        let conn = self.conn();
        conn.query_row(
            &format!("SELECT {ROW_COLUMNS} FROM code_sessions WHERE id = ?1"),
            params![id],
            read_row,
        )
        .optional()
        .map_err(|e| format!("Code session load failed: {e}"))?
        .ok_or_else(|| format!("Code session {id} not found"))
    }

    /// Write the thread after a turn, and the title when the turn named the
    /// session. Bumps `updated_at`.
    pub fn save_code_session(
        &self,
        id: &str,
        thread: &str,
        title: Option<&str>,
    ) -> Result<(), String> {
        self.save_code_session_from(id, thread, title, None)
            .map(|_| ())
    }

    /// [`Self::save_code_session`], only while the session is still at
    /// version `base`, the `updated_at` the thread was read or last saved
    /// at. A session open in two places would otherwise lose the turns the
    /// other one saved. Every save makes a later version, also within one
    /// millisecond or after the clock went back.
    pub fn save_code_session_from(
        &self,
        id: &str,
        thread: &str,
        title: Option<&str>,
        base: Option<i64>,
    ) -> Result<CodeSessionSaved, String> {
        let conn = self.conn();
        let failed = |e: rusqlite::Error| format!("Code session save failed: {e}");
        let written = conn
            .query_row(
                "UPDATE code_sessions
                 SET thread = ?2, title = COALESCE(?3, title),
                     updated_at = MAX(?4, updated_at + 1)
                 WHERE id = ?1 AND (?5 IS NULL OR updated_at = ?5)
                 RETURNING updated_at",
                params![id, thread, title, chrono_now(), base],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        if let Some(updated_at) = written {
            return Ok(CodeSessionSaved {
                saved: true,
                updated_at,
            });
        }
        let updated_at = conn
            .query_row(
                "SELECT updated_at FROM code_sessions WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?
            .ok_or_else(|| format!("Code session {id} not found"))?;
        Ok(CodeSessionSaved {
            saved: false,
            updated_at,
        })
    }

    /// Header edits (rename, per-session model) without rewriting the thread.
    /// Does not bump `updated_at`: renaming an old session should not lift it
    /// to the top of its folder as if it had been worked on.
    pub fn update_code_session_meta(
        &self,
        id: &str,
        patch: &CodeSessionMetaPatch,
    ) -> Result<(), String> {
        let conn = self.conn();
        let changed = conn
            .execute(
                "UPDATE code_sessions SET
                    title = COALESCE(?2, title),
                    backend = CASE WHEN ?3 THEN ?4 ELSE backend END,
                    reasoning_effort = CASE WHEN ?5 THEN ?6 ELSE reasoning_effort END,
                    helpers = CASE WHEN ?7 THEN ?8 ELSE helpers END,
                    helper_config = CASE WHEN ?9 THEN ?10 ELSE helper_config END,
                    mcp_servers = CASE WHEN ?11 THEN ?12 ELSE mcp_servers END,
                    outside_folder = CASE WHEN ?13 THEN ?14 ELSE outside_folder END
                 WHERE id = ?1",
                params![
                    id,
                    patch.title,
                    patch.backend.is_some(),
                    patch.backend.clone().flatten(),
                    patch.effort.is_some(),
                    patch.effort.clone().flatten(),
                    patch.helpers.is_some(),
                    patch.helpers.clone().flatten(),
                    patch.helper_config.is_some(),
                    patch.helper_config.clone().flatten(),
                    patch.mcp_servers.is_some(),
                    patch.mcp_servers.clone().flatten(),
                    patch.outside_folder.is_some(),
                    patch.outside_folder.flatten()
                ],
            )
            .map_err(|e| format!("Code session update failed: {e}"))?;
        if changed == 0 {
            return Err(format!("Code session {id} not found"));
        }
        Ok(())
    }

    /// What the session's agent has been told, saved with each turn (see
    /// [`CodeSessionRow::notices_seen_at`] and `agent_branch`). `None`
    /// leaves a column as it is.
    pub fn set_code_session_seen(
        &self,
        id: &str,
        notices_seen_at: Option<i64>,
        agent_branch: Option<&str>,
    ) -> Result<(), String> {
        if notices_seen_at.is_none() && agent_branch.is_none() {
            return Ok(());
        }
        let conn = self.conn();
        conn.execute(
            "UPDATE code_sessions SET
                notices_seen_at = COALESCE(?2, notices_seen_at),
                agent_branch = COALESCE(?3, agent_branch)
             WHERE id = ?1",
            params![id, notices_seen_at, agent_branch],
        )
        .map_err(|e| format!("Code session save failed: {e}"))?;
        Ok(())
    }

    /// [`Self::set_code_session_location`] for a host folder.
    #[cfg(test)]
    pub fn set_code_session_root(&self, id: &str, root: &str) -> Result<CodeSessionRow, String> {
        let location = CodeLocation {
            wsl_distro: None,
            root: root.to_string(),
        };
        self.set_code_session_location(id, &location)
    }

    /// Point a session at another folder, when its own is gone (deleted, a
    /// worktree removed, a drive unmounted). A host `root` must be an
    /// existing directory and is stored canonical, as at creation; a WSL one
    /// must already be canonical (see [`Self::create_code_session_at`]). The
    /// worktree it was made with is forgotten unless the new folder is inside
    /// it. Does not bump `updated_at`.
    pub fn set_code_session_location(
        &self,
        id: &str,
        location: &CodeLocation,
    ) -> Result<CodeSessionRow, String> {
        let new_root = stored_root(location, "Folder")?;
        let current = self.load_code_session(id)?;
        let worktree = current.worktree.filter(|wt| {
            current.wsl_distro == location.wsl_distro && root_is_within(&new_root, wt)
        });
        let conn = self.conn();
        conn.execute(
            "UPDATE code_sessions SET root = ?2, worktree = ?3, wsl_distro = ?4 WHERE id = ?1",
            params![id, new_root, worktree, location.wsl_distro],
        )
        .map_err(|e| format!("Code session update failed: {e}"))?;
        drop(conn);
        self.load_code_session(id)
    }

    /// Give `to` the songs and sounds of `from` that its thread shows, so
    /// they stay when `from` is deleted.
    fn copy_code_session_audio(&self, from: &str, to: &str) -> Result<(), String> {
        self.conn()
            .execute(
                "INSERT OR IGNORE INTO code_session_audio (code_session_id, audio_hash)
                 SELECT s.id, a.audio_hash
                 FROM code_session_audio a JOIN code_sessions s ON s.id = ?2
                 WHERE a.code_session_id = ?1 AND instr(s.thread, a.audio_hash) > 0",
                params![from, to],
            )
            .map_err(|e| format!("Failed to copy the Code session's audio: {e}"))?;
        Ok(())
    }

    /// The sessions forked from `id`.
    fn code_session_forks(&self, id: &str) -> Result<Vec<String>, String> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT id FROM code_sessions WHERE forked_from = ?1")
            .map_err(|e| format!("Code session forks failed: {e}"))?;
        let ids = stmt
            .query_map(params![id], |row| row.get(0))
            .and_then(|rows| rows.collect())
            .map_err(|e| format!("Code session forks failed: {e}"))?;
        Ok(ids)
    }

    /// Deleting a session that is already gone is not an error. Its forks
    /// keep the songs they show, also those made before a fork took them.
    pub fn delete_code_session(&self, id: &str) -> Result<(), String> {
        for fork in self.code_session_forks(id)? {
            self.copy_code_session_audio(id, &fork)?;
        }
        let conn = self.conn();
        conn.execute("DELETE FROM code_sessions WHERE id = ?1", params![id])
            .map_err(|e| format!("Code session delete failed: {e}"))?;
        Ok(())
    }

    /// A read-only session holding messages `[0, at)` of `id`, in the same
    /// folder, with the same backend and effort. `forked_from` is not a
    /// foreign key: the source may be deleted later and the fork stands on
    /// its own.
    pub fn fork_code_session(&self, id: &str, at: usize) -> Result<CodeSessionRow, String> {
        self.fork_code_session_into(id, at, None)
    }

    /// A fork, as [`Self::fork_code_session`]; with `into` = `(root,
    /// worktree)`, a writable one rooted in the worktree made for it.
    pub fn fork_code_session_into(
        &self,
        id: &str,
        at: usize,
        into: Option<(&str, &str)>,
    ) -> Result<CodeSessionRow, String> {
        let source = self.load_code_session(id)?;
        let now = chrono_now();
        let (root, read_only, worktree) = match into {
            Some((root, worktree)) => (root.to_string(), false, Some(worktree.to_string())),
            None => (source.root, true, None),
        };
        let row = CodeSessionRow {
            id: new_session_id()?,
            title: fork_title(&source.title),
            root,
            wsl_distro: source.wsl_distro,
            backend: source.backend,
            reasoning_effort: source.reasoning_effort,
            thread: fork_thread(&source.thread, at)?,
            forked_from: Some(source.id),
            forked_at: Some(at as i64),
            created_at: now,
            updated_at: now,
            read_only,
            worktree,
            // A fork is news to nobody yet: its `updated_at` stands in, and
            // its agent is told the branch afresh.
            notices_seen_at: None,
            agent_branch: None,
            helpers: source.helpers,
            helper_config: source.helper_config,
            mcp_servers: source.mcp_servers,
            outside_folder: source.outside_folder,
        };
        self.insert_code_session(&row)?;
        self.copy_code_session_images(id, &row.id)?;
        self.copy_code_session_audio(id, &row.id)?;
        Ok(row)
    }
}
