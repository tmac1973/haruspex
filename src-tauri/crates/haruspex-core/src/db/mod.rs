//! SQLite persistence: the instance's file ([`InstanceDb`]) and each user's
//! ([`UserDb`]). Every file has the whole schema; `split` says which tables
//! each fills.
//!
//! Split by domain: this module owns the shared types, both handles, schema
//! migration, and the small `chrono_now` helper. The
//! per-domain method impls live in sibling files (`conversations`,
//! `stats`, `jobs`, `runs`), the Tauri command wrappers in `commands`,
//! and the test suite in `tests`. All are children of this module, so
//! they share access to the private `conn` field.

use log::info;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct MessageInput {
    pub role: String,
    pub content: String,
    pub tool_calls: Option<String>,
    pub tool_call_id: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub steps: Option<String>,
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    /// A turn finished here that the user hasn't opened the chat to see.
    pub unread: bool,
    /// The chat's working folder; `""` for none, null for a chat saved
    /// before each had its own.
    pub working_dir: Option<String>,
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DbMessage {
    #[ts(type = "number")]
    pub id: i64,
    pub conversation_id: String,
    pub role: String,
    pub content: String,
    pub tool_calls: Option<String>,
    pub tool_call_id: Option<String>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub sort_order: i64,
    /// JSON-serialized SearchStep[] captured for this assistant message.
    /// Holds image artifact data URLs + thumbDataUrl + HTML artifact
    /// bodies so the chat can re-render inline plots / DataFrames after
    /// app restart. Null for non-assistant rows.
    pub steps: Option<String>,
    /// The next message was sent while this one's turn ran, and that turn
    /// took it in ([`UserDb::save_steering`]). Only core asks.
    #[serde(skip)]
    #[ts(skip)]
    pub went_on: bool,
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ConversationWithMessages {
    pub id: String,
    pub title: String,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    pub messages: Vec<DbMessage>,
}

#[derive(Clone, Debug, Serialize)]
pub struct JobStep {
    pub id: i64,
    pub ordering: i64,
    pub prompt: String,
    pub deep_research: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct JobStepInput {
    pub prompt: String,
    pub deep_research: bool,
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct JobSummary {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub working_dir: String,
    pub auto_approve_tools: bool,
    /// `'research'` (the default, sequential-step pipeline) or `'audit'`
    /// (run one prompt N times, then cluster + verify into a meta-report).
    pub job_type: String,
    pub schedule_kind: String,
    pub schedule_config: Option<String>,
    #[ts(type = "number | null")]
    pub next_due_at: Option<i64>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    #[ts(type = "number")]
    pub step_count: i64,
    /// The job whose run created this one (guided planning → assets →
    /// coding), and that run. NULL for a job made by hand, and for one whose
    /// parent was deleted. The Jobs list nests a job under its parent.
    #[ts(type = "number | null")]
    pub parent_job_id: Option<i64>,
    #[ts(type = "number | null")]
    pub parent_run_id: Option<i64>,
    /// When the user archived the job; NULL when they haven't. The Jobs list
    /// hides it until "Show archived" is on.
    #[ts(type = "number | null")]
    pub archived_at: Option<i64>,
}

#[derive(Clone, Serialize)]
pub struct JobWithSteps {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub working_dir: String,
    pub auto_approve_tools: bool,
    pub job_type: String,
    pub schedule_kind: String,
    pub schedule_config: Option<String>,
    pub next_due_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    pub steps: Vec<JobStep>,
    /// Type-specific config as opaque JSON, owned entirely by the frontend's
    /// job-type modules (audit knobs, guided-planning seed, ...). Rust never
    /// parses it — adding a job type requires no Rust changes. The legacy
    /// per-type columns (audit_*, initial_description, plan_output_dir) were
    /// folded into this by a one-time migration and are dead: never read or
    /// written again, left in the schema because DROP COLUMN isn't worth the
    /// risk on user DBs.
    pub type_config: Option<String>,
    // Per-job remote model override (applies to every job type). When
    // `model_remote_base_url` is non-empty the job's model calls route to this
    // remote server/model instead of the global Settings backend. NULL/empty =
    // use Settings. Remote-only by design — local jobs follow Settings.
    /// Remote base URL (no trailing slash, no /v1). Empty/NULL = use Settings.
    pub model_remote_base_url: Option<String>,
    /// Optional Bearer token for the override server.
    pub model_remote_api_key: Option<String>,
    /// Reference to a key in the Settings API-key store (by id). When set,
    /// the runner resolves the actual key value from the store at request
    /// time. Takes precedence over the legacy inline `model_remote_api_key`.
    /// New jobs use this; `model_remote_api_key` is kept for migration.
    pub model_remote_api_key_id: Option<String>,
    /// Model ID sent to the override server.
    pub model_remote_model_id: Option<String>,
    /// Context window (tokens/request) of the override model, for budget +
    /// compaction math. NULL = fall back to the global active context size.
    pub model_remote_context_size: Option<i64>,
    /// Whether the override model accepts image input. NULL = inherit the
    /// global Settings vision capability; Some(false) hides vision tools.
    pub model_remote_vision_supported: Option<bool>,
    /// Advanced per-job model behavior as opaque JSON, owned entirely by the
    /// frontend (`$lib/agent/jobs/modelAdvanced`): the reasoning override, the
    /// sampling source + custom params, and the capabilities discovered by the
    /// last probe of the override server. Rust never parses it — same contract
    /// as [`JobWithSteps::type_config`]. NULL = every default.
    pub model_advanced: Option<String>,
}

impl std::fmt::Debug for JobWithSteps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobWithSteps")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("description", &self.description)
            .field("working_dir", &self.working_dir)
            .field("auto_approve_tools", &self.auto_approve_tools)
            .field("job_type", &self.job_type)
            .field("schedule_kind", &self.schedule_kind)
            .field("schedule_config", &self.schedule_config)
            .field("next_due_at", &self.next_due_at)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .field("steps", &self.steps)
            .field("type_config", &self.type_config)
            .field("model_remote_base_url", &self.model_remote_base_url)
            .field(
                "model_remote_api_key",
                &self
                    .model_remote_api_key
                    .as_deref()
                    .map(crate::text_util::redacted),
            )
            .field("model_remote_api_key_id", &self.model_remote_api_key_id)
            .field("model_remote_model_id", &self.model_remote_model_id)
            .field("model_remote_context_size", &self.model_remote_context_size)
            .field(
                "model_remote_vision_supported",
                &self.model_remote_vision_supported,
            )
            .field("model_advanced", &self.model_advanced)
            .finish()
    }
}

fn default_job_type() -> String {
    "research".to_string()
}

#[derive(Clone, Deserialize)]
pub struct JobInput {
    pub name: String,
    pub description: Option<String>,
    pub working_dir: String,
    pub auto_approve_tools: bool,
    #[serde(default = "default_job_type")]
    pub job_type: String,
    pub schedule_kind: String,
    pub schedule_config: Option<String>,
    /// Pre-computed unix ms when this job is next due. The frontend
    /// (jobs store) owns the date math so we don't need chrono on the
    /// Rust side. NULL for `manual` schedules.
    #[serde(default)]
    pub next_due_at: Option<i64>,
    /// Type-specific config JSON (see [`JobWithSteps::type_config`]).
    #[serde(default)]
    pub type_config: Option<String>,
    #[serde(default)]
    pub model_remote_base_url: Option<String>,
    #[serde(default)]
    pub model_remote_api_key: Option<String>,
    #[serde(default)]
    pub model_remote_api_key_id: Option<String>,
    #[serde(default)]
    pub model_remote_model_id: Option<String>,
    #[serde(default)]
    pub model_remote_context_size: Option<i64>,
    #[serde(default)]
    pub model_remote_vision_supported: Option<bool>,
    /// Advanced model behavior JSON (see [`JobWithSteps::model_advanced`]).
    #[serde(default)]
    pub model_advanced: Option<String>,
    /// See [`JobSummary::parent_job_id`]. Written on create only: an edit
    /// never moves a job to another parent.
    #[serde(default)]
    pub parent_job_id: Option<i64>,
    #[serde(default)]
    pub parent_run_id: Option<i64>,
}

impl std::fmt::Debug for JobInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobInput")
            .field("name", &self.name)
            .field("description", &self.description)
            .field("working_dir", &self.working_dir)
            .field("auto_approve_tools", &self.auto_approve_tools)
            .field("job_type", &self.job_type)
            .field("schedule_kind", &self.schedule_kind)
            .field("schedule_config", &self.schedule_config)
            .field("next_due_at", &self.next_due_at)
            .field("type_config", &self.type_config)
            .field("model_remote_base_url", &self.model_remote_base_url)
            .field(
                "model_remote_api_key",
                &self
                    .model_remote_api_key
                    .as_deref()
                    .map(crate::text_util::redacted),
            )
            .field("model_remote_api_key_id", &self.model_remote_api_key_id)
            .field("model_remote_model_id", &self.model_remote_model_id)
            .field("model_remote_context_size", &self.model_remote_context_size)
            .field(
                "model_remote_vision_supported",
                &self.model_remote_vision_supported,
            )
            .field("model_advanced", &self.model_advanced)
            .field("parent_job_id", &self.parent_job_id)
            .field("parent_run_id", &self.parent_run_id)
            .finish()
    }
}

/// A user-saved catalog prompt. `scope` is "audit" | "research" | "any".
#[derive(Clone, Debug, Serialize)]
pub struct SavedPrompt {
    pub id: i64,
    pub name: String,
    pub scope: String,
    pub prompt: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SavedPromptInput {
    pub name: String,
    pub scope: String,
    pub prompt: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct JobRunSummary {
    pub id: i64,
    pub job_id: i64,
    pub status: String,
    pub trigger: String,
    pub queued_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
    /// Serialized guided_planning resume state (stage, milestone, approved
    /// outline). NULL for non-guided runs.
    pub planning_state: Option<String>,
    /// The model, reasoning settings and context window this run executed
    /// under. All NULL for runs that predate the recording.
    pub model_id: Option<String>,
    pub model_thinking: Option<bool>,
    pub model_effort: Option<String>,
    pub context_size: Option<i64>,
    /// A Home card job's validated result (`{ items: [...] }`), as JSON; null
    /// for every other run.
    pub result_json: Option<String>,
}

/// Token and timing totals for one finished step, summed across every model
/// call it made. `None` throughout when the step ran no model calls — a
/// checkpoint stage waiting on the user, say — so the UI can render "—"
/// rather than a row of confident zeros.
///
/// `tokens_prompt` is tokens *processed*: one step is many independent turns
/// and each re-sends its own prompt, so this counts re-sends by design. It is
/// not context size, and `peak_prompt_tokens` is what answers "how close to
/// the window did this get".
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StepStats {
    pub tokens_prompt: i64,
    pub tokens_completion: i64,
    pub tokens_reasoning: i64,
    /// Whether `tokens_reasoning` came from the backend rather than the
    /// client's character-ratio estimate.
    pub tokens_reasoning_exact: bool,
    pub peak_prompt_tokens: i64,
    pub model_calls: i64,
    pub reasoning_ms: i64,
    pub total_ms: i64,
    /// Per-turn-kind breakdown of the same totals, as JSON, or None for a step
    /// recorded before the breakdown existed. Opaque here on purpose: the
    /// shape is the client's (`TurnKindStats`), and a column per kind would
    /// need a migration every time a pipeline names a new one.
    pub turn_stats: Option<String>,
    /// Times the step's conversation was trimmed or fitted to the window.
    #[serde(default)]
    pub trim_events: i64,
    /// The worst of those cuts: "trim", "fit" or "forced"; None when there
    /// were none.
    #[serde(default)]
    pub pressure_max: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct JobRunStep {
    pub id: i64,
    pub run_id: i64,
    pub ordering: i64,
    pub prompt_authored: String,
    pub prompt_rendered: String,
    pub status: String,
    pub output: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
    /// `None` for steps that ran no model calls, and for every step recorded
    /// before token accounting existed.
    pub stats: Option<StepStats>,
}

#[derive(Clone, Debug, Serialize)]
pub struct JobRunWithSteps {
    pub id: i64,
    pub job_id: i64,
    pub status: String,
    pub trigger: String,
    pub queued_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
    pub planning_state: Option<String>,
    pub model_id: Option<String>,
    pub model_thinking: Option<bool>,
    pub model_effort: Option<String>,
    pub context_size: Option<i64>,
    /// A Home card job's validated result (`{ items: [...] }`), as JSON; null
    /// for every other run.
    pub result_json: Option<String>,
    pub steps: Vec<JobRunStep>,
}

/// One remembered fact, as the frontend sees it.
///
/// The embedding is deliberately absent: it is several KB of f32 per row that
/// no caller outside Rust can do anything with, and shipping it over IPC
/// would make listing the manager UI's rows cost megabytes.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct MemoryMeta {
    pub id: String,
    pub content: String,
    pub category: String,
    pub source_conversation_id: Option<String>,
    /// Title of the conversation this was learned from, when that
    /// conversation still exists. None once it has been deleted — the memory
    /// outlives its source by design, so the manager can say "a deleted chat"
    /// rather than pretending the provenance is unknown.
    pub source_title: Option<String>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub last_seen_at: i64,
    #[ts(type = "number")]
    pub use_count: i64,
    /// How this memory came to exist: `"extracted"` when the background pass
    /// distilled it from a finished conversation, `"explicit"` when the user
    /// asked for it in so many words and the model called `remember_this`.
    ///
    /// Shown in the manager because the two deserve different scrutiny: one
    /// the user said, the other the app inferred.
    pub origin: String,
}

/// A search hit: the memory plus why it was returned.
///
/// `score` is the reranked value actually used for ordering (similarity
/// discounted by age), not raw cosine — Phase 05 shows it to answer "why did
/// it say that?", and showing a number the ranking did not use would be a
/// lie with extra steps.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct MemoryHit {
    #[serde(flatten)]
    #[ts(flatten)]
    pub memory: MemoryMeta,
    pub score: f32,
    pub similarity: f32,
}

/// Two stored memories that read alike: a duplicate candidate for the
/// tidy-up in Settings → Memory.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct MemoryPair {
    pub a: MemoryMeta,
    pub b: MemoryMeta,
    pub similarity: f32,
}

/// Per-conversation memory state: the incognito flag and the extraction
/// watermark, read together because every caller needs both.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct MemoryCursor {
    pub memory_enabled: bool,
    #[ts(type = "number")]
    pub memory_extracted_to: i64,
}

/// Lock a connection, recovering from a poisoned mutex (see
/// [`InstanceDb::conn`]).
fn lock_conn(conn: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    conn.lock().unwrap_or_else(|poisoned| {
        log::warn!("recovered from a poisoned DB connection mutex");
        poisoned.into_inner()
    })
}

/// One user's tables: their chats, Code sessions, media, jobs, notebooks,
/// memories and the rest of what is theirs (`split::USER_TABLES`). Reached
/// only through a
/// [`crate::scope::UserScope`], so a query for someone's data can't forget
/// whose it is: [`InstanceDb`] has no method for these tables.
///
/// On the desktop, and on a server with no users, it is the same connection
/// as the [`InstanceDb`]. A server with users opens one for each user, in
/// `users/<id>/haruspex.db` (`crate::user_files`).
#[derive(Clone)]
pub struct UserDb {
    conn: Arc<Mutex<Connection>>,
}

impl UserDb {
    /// The user tables of `db`'s file: the desktop's one user, whose data
    /// shares the instance's file. Only [`crate::scope::UserScopes`] makes one.
    pub(crate) fn over(db: &InstanceDb) -> UserDb {
        UserDb {
            conn: db.conn.clone(),
        }
    }

    /// Open (or create) a user's own file at `db_path`, as [`InstanceDb::open`]
    /// does.
    pub fn open(db_path: &Path) -> Result<UserDb, String> {
        InstanceDb::open(db_path).map(|db| UserDb { conn: db.conn })
    }

    /// An in-memory file with the schema applied, for tests.
    pub fn open_in_memory() -> UserDb {
        UserDb {
            conn: InstanceDb::open_in_memory().conn,
        }
    }

    /// Run a blocking closure on Tokio's blocking pool, as [`InstanceDb::run`].
    pub async fn run<F, T>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&UserDb) -> Result<T, String> + Send + 'static,
        T: Send + 'static,
    {
        let db = self.clone();
        tokio::task::spawn_blocking(move || f(&db))
            .await
            .map_err(|e| format!("Database task failed: {e}"))?
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        lock_conn(&self.conn)
    }

    /// Whether `other` is the same file, for a test that holds the desktop's
    /// one-file layout.
    pub fn same_file_as(&self, other: &InstanceDb) -> bool {
        Arc::ptr_eq(&self.conn, &other.conn)
    }

    /// This file's `app_settings`, where a server user keeps their personal
    /// settings (`settings::personal`). On the desktop it is the instance's.
    pub(crate) fn settings_file(&self) -> InstanceDb {
        InstanceDb {
            conn: self.conn.clone(),
        }
    }
}

/// The instance's own file: its settings, users, search statistics, camera
/// events and peer lists (`split::INSTANCE_TABLES`), and on the desktop
/// everything else too, through [`UserDb`]. A cloneable handle to one
/// SQLite connection: cloning shares the connection (and its mutex), so the
/// same handle can be managed as Tauri state *and* registered as the
/// proxy's `StatSink`.
#[derive(Clone)]
pub struct InstanceDb {
    conn: Arc<Mutex<Connection>>,
}

/// SQL: whether the message column `content` is in the stored form of a
/// message with pictures (`agent::stored::MULTIMODAL_PREFIX`). As bytes,
/// because SQLite's text functions stop at the prefix's NUL.
fn is_multimodal(content: &str) -> String {
    format!("substr(CAST({content} AS BLOB), 1, 4) = x'004D4D00'")
}

/// SQL: the words in the message column `content`, for chat search. What
/// `agent::stored::decode_stored_message_content` reads as text, in plain SQL
/// so that the trigger works in anything that opens the file.
fn said_text(content: &str) -> String {
    let json = format!("CAST(substr(CAST({content} AS BLOB), 5) AS TEXT)");
    format!(
        "CASE WHEN {} AND json_valid({json}) THEN coalesce((
             SELECT group_concat(CASE part.type WHEN 'object' THEN
                 CASE json_extract(part.value, '$.type') WHEN 'text' THEN
                     json_extract(part.value, '$.text') END END, char(10))
             FROM json_each({json}) AS part), '')
         ELSE {content} END",
        is_multimodal(content)
    )
}

impl InstanceDb {
    /// An in-memory database with the schema applied, for tests.
    pub fn open_in_memory() -> InstanceDb {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        let db = InstanceDb {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate().unwrap();
        db.with_conn(schema::set_version).unwrap();
        db
    }

    /// Open (or create) the SQLite database at `db_path` with WAL mode and
    /// schema migrations applied.
    pub fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create database directory: {}", e))?;
        }

        let conn =
            Connection::open(db_path).map_err(|e| format!("Failed to open database: {}", e))?;

        // Set pragmas for performance
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;
             PRAGMA busy_timeout=5000;",
        )
        .map_err(|e| format!("Failed to set pragmas: {}", e))?;

        // Refuse a file a newer build wrote, and copy an older one aside
        // before it changes. See db/schema.rs.
        let found = schema::stored_version(&conn)?;
        if found > schema::SCHEMA_VERSION {
            return Err(schema::newer_than_this_build(found, db_path));
        }
        if found < schema::SCHEMA_VERSION && !schema::is_empty(&conn)? {
            schema::back_up_before_upgrade(&conn, db_path, found)?;
        }

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.migrate()?;
        if found != schema::SCHEMA_VERSION {
            db.with_conn(schema::set_version)?;
        }

        info!(
            "Database initialized at {:?} (schema {})",
            db_path,
            schema::SCHEMA_VERSION
        );
        Ok(db)
    }

    /// Run a blocking database closure on Tokio's blocking thread pool so
    /// async callers never stall the runtime executor.
    pub async fn run<F, T>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&InstanceDb) -> Result<T, String> + Send + 'static,
        T: Send + 'static,
    {
        let db = self.clone();
        tokio::task::spawn_blocking(move || f(&db))
            .await
            .map_err(|e| format!("Database task failed: {e}"))?
    }

    /// Lock the connection, recovering from a poisoned mutex.
    ///
    /// A panic inside any DB critical section poisons the mutex. With the
    /// bare `.lock().unwrap()` that used to be at every call site, the first
    /// such panic would make every subsequent DB call panic too, taking down
    /// all persistence for the rest of the session. The SQLite handle stays
    /// valid across a panic — rusqlite `Transaction`s roll back on unwind —
    /// so we recover the guard instead of cascading.
    fn conn(&self) -> MutexGuard<'_, Connection> {
        lock_conn(&self.conn)
    }

    /// Run `f` on the connection while holding its lock.
    pub(crate) fn with_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        f(&self.conn())
    }

    /// This file's user tables, for a test of one file. Tests only: real
    /// code reaches a user's tables through their `scope::UserScope`.
    #[cfg(any(test, feature = "test-util"))]
    pub fn user(&self) -> UserDb {
        UserDb::over(self)
    }

    /// Bring the schema up to date. Every change here bumps
    /// `schema::SCHEMA_VERSION`; a test holds them together.
    pub fn migrate(&self) -> Result<(), String> {
        let conn = self.conn();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS conversations (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                tool_calls TEXT,
                tool_call_id TEXT,
                created_at INTEGER NOT NULL,
                sort_order INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_messages_conversation
                ON messages(conversation_id, sort_order);

            -- The Shell's old Code-mode threads, saved per working directory.
            -- The Shell no longer saves threads and the Code tab keeps its own
            -- sessions by id, so the table goes, with no import.
            DROP TABLE IF EXISTS shell_code_sessions;

            -- Code-tab sessions, keyed by id (never by folder). The thread is
            -- one snapshot blob; see db/code_sessions.rs. forked_from is not
            -- a foreign key: a fork outlives a deleted source.
            CREATE TABLE IF NOT EXISTS code_sessions (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                root TEXT NOT NULL,
                backend TEXT,
                reasoning_effort TEXT,
                thread TEXT NOT NULL,
                forked_from TEXT,
                forked_at INTEGER,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_code_sessions_root
                ON code_sessions(root, updated_at);

            -- Files one Code session's turn changed, for the other sessions in
            -- the folder; see code_tools/folders.rs. `files` is a JSON array of
            -- absolute paths. Dropped once every session they are news to has
            -- seen them, after a day, or past the newest 200.
            CREATE TABLE IF NOT EXISTS code_file_notices (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                folder TEXT NOT NULL,
                session_id TEXT NOT NULL,
                title TEXT NOT NULL,
                files TEXT NOT NULL,
                at INTEGER NOT NULL
            );

            -- What a file held before a Code session's turn first wrote or
            -- edited it, and what the turn's last write left; see
            -- code_tools/checkpoints.rs. `turn_at` is how many messages the
            -- thread held when the turn began. `before` is the bytes when
            -- before_kind is 'file'.
            CREATE TABLE IF NOT EXISTS code_checkpoints (
                session_id TEXT NOT NULL
                    REFERENCES code_sessions(id) ON DELETE CASCADE,
                turn_at INTEGER NOT NULL,
                path TEXT NOT NULL,
                before_kind TEXT NOT NULL,
                before BLOB,
                after TEXT,
                PRIMARY KEY (session_id, turn_at, path)
            );

            CREATE TABLE IF NOT EXISTS search_stats_engines (
                engine TEXT PRIMARY KEY,
                attempts INTEGER NOT NULL DEFAULT 0,
                successes INTEGER NOT NULL DEFAULT 0,
                fail_http INTEGER NOT NULL DEFAULT 0,
                fail_rate_limited INTEGER NOT NULL DEFAULT 0,
                fail_parse INTEGER NOT NULL DEFAULT 0,
                fail_empty INTEGER NOT NULL DEFAULT 0,
                fail_irrelevant INTEGER NOT NULL DEFAULT 0,
                fail_network INTEGER NOT NULL DEFAULT 0,
                fail_timeout INTEGER NOT NULL DEFAULT 0,
                fail_other INTEGER NOT NULL DEFAULT 0,
                total_latency_ms INTEGER NOT NULL DEFAULT 0,
                max_latency_ms INTEGER NOT NULL DEFAULT 0,
                total_failure_latency_ms INTEGER NOT NULL DEFAULT 0,
                last_success_at INTEGER,
                last_failure_at INTEGER,
                first_choice_attempts INTEGER NOT NULL DEFAULT 0,
                fallback_attempts INTEGER NOT NULL DEFAULT 0,
                fallback_successes INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS search_stats_globals (
                key TEXT PRIMARY KEY,
                value INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS search_stats_daily (
                day TEXT NOT NULL,
                engine TEXT NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                successes INTEGER NOT NULL DEFAULT 0,
                fail_rate_limited INTEGER NOT NULL DEFAULT 0,
                fail_empty INTEGER NOT NULL DEFAULT 0,
                fail_other INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (day, engine)
            );

            CREATE TABLE IF NOT EXISTS search_stats_daily_globals (
                day TEXT NOT NULL,
                key TEXT NOT NULL,
                value INTEGER NOT NULL,
                PRIMARY KEY (day, key)
            );

            CREATE TABLE IF NOT EXISTS jobs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                description TEXT,
                working_dir TEXT NOT NULL,
                auto_approve_tools INTEGER NOT NULL DEFAULT 0,
                schedule_kind TEXT NOT NULL DEFAULT 'manual',
                schedule_config TEXT,
                next_due_at INTEGER,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                job_type TEXT NOT NULL DEFAULT 'research',
                audit_num_runs INTEGER,
                audit_output_file TEXT,
                audit_read_only INTEGER NOT NULL DEFAULT 1,
                audit_max_iterations INTEGER,
                audit_sample_instructions TEXT,
                audit_verify_instructions TEXT,
                model_remote_base_url TEXT,
                model_remote_api_key TEXT,
                model_remote_model_id TEXT,
                model_remote_context_size INTEGER,
                model_remote_vision_supported INTEGER,
                initial_description TEXT,
                plan_output_dir TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_jobs_next_due
                ON jobs(next_due_at) WHERE next_due_at IS NOT NULL;

            CREATE TABLE IF NOT EXISTS job_steps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                ordering INTEGER NOT NULL,
                prompt TEXT NOT NULL,
                deep_research INTEGER NOT NULL DEFAULT 0
            );

            CREATE INDEX IF NOT EXISTS idx_job_steps_job
                ON job_steps(job_id, ordering);

            CREATE TABLE IF NOT EXISTS job_runs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                status TEXT NOT NULL,
                trigger TEXT NOT NULL,
                queued_at INTEGER NOT NULL,
                started_at INTEGER,
                finished_at INTEGER,
                error TEXT,
                planning_state TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_job_runs_job
                ON job_runs(job_id, queued_at DESC);

            CREATE TABLE IF NOT EXISTS job_run_steps (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                run_id INTEGER NOT NULL REFERENCES job_runs(id) ON DELETE CASCADE,
                ordering INTEGER NOT NULL,
                prompt_authored TEXT NOT NULL,
                prompt_rendered TEXT NOT NULL,
                status TEXT NOT NULL,
                output TEXT,
                started_at INTEGER,
                finished_at INTEGER,
                error TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_job_run_steps_run
                ON job_run_steps(run_id, ordering);

            CREATE TABLE IF NOT EXISTS memories (
                id TEXT PRIMARY KEY,
                content TEXT NOT NULL,
                category TEXT NOT NULL DEFAULT 'fact',
                embedding BLOB NOT NULL,
                embedding_model TEXT NOT NULL,
                source_conversation_id TEXT,
                created_at INTEGER NOT NULL,
                last_seen_at INTEGER NOT NULL,
                use_count INTEGER NOT NULL DEFAULT 0
            );

            CREATE INDEX IF NOT EXISTS idx_memories_model
                ON memories(embedding_model);

            CREATE TABLE IF NOT EXISTS prompt_catalog (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                scope TEXT NOT NULL,
                prompt TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_prompt_catalog_scope
                ON prompt_catalog(scope, name);

            CREATE TABLE IF NOT EXISTS images (
                hash TEXT PRIMARY KEY,
                source_url TEXT NOT NULL,
                source TEXT NOT NULL,
                mime TEXT NOT NULL,
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                bytes INTEGER NOT NULL,
                license TEXT,
                attribution TEXT,
                description_url TEXT,
                embeddable INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                last_used_at INTEGER NOT NULL
            );

            CREATE UNIQUE INDEX IF NOT EXISTS idx_images_source_url
                ON images(source_url);

            CREATE INDEX IF NOT EXISTS idx_images_last_used
                ON images(last_used_at);

            -- The other addresses a cached picture was seen at: images keeps
            -- only the first.
            CREATE TABLE IF NOT EXISTS image_urls (
                source_url TEXT PRIMARY KEY,
                hash TEXT NOT NULL REFERENCES images(hash) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_image_urls_hash ON image_urls(hash);

            CREATE TABLE IF NOT EXISTS conversation_images (
                conversation_id TEXT NOT NULL
                    REFERENCES conversations(id) ON DELETE CASCADE,
                image_hash TEXT NOT NULL
                    REFERENCES images(hash) ON DELETE CASCADE,
                PRIMARY KEY (conversation_id, image_hash)
            );

            CREATE INDEX IF NOT EXISTS idx_conversation_images_hash
                ON conversation_images(image_hash);

            -- The pictures a Code session's steps show by hash (a check_3d
            -- sheet, a screenshot), so the sweep keeps them while it lives.
            CREATE TABLE IF NOT EXISTS code_session_images (
                session_id TEXT NOT NULL
                    REFERENCES code_sessions(id) ON DELETE CASCADE,
                image_hash TEXT NOT NULL
                    REFERENCES images(hash) ON DELETE CASCADE,
                PRIMARY KEY (session_id, image_hash)
            );

            CREATE INDEX IF NOT EXISTS idx_code_session_images_hash
                ON code_session_images(image_hash);

            CREATE TABLE IF NOT EXISTS audio (
                hash TEXT PRIMARY KEY,
                mime TEXT NOT NULL,
                bytes INTEGER NOT NULL,
                duration_ms INTEGER,
                title TEXT,
                source TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                last_used_at INTEGER NOT NULL,
                credit_text TEXT,
                credit_url TEXT,
                score TEXT,
                job_server TEXT,
                job_model TEXT,
                job_id TEXT,
                job_at INTEGER
            );

            CREATE TABLE IF NOT EXISTS conversation_audio (
                conversation_id TEXT NOT NULL
                    REFERENCES conversations(id) ON DELETE CASCADE,
                audio_hash TEXT NOT NULL
                    REFERENCES audio(hash) ON DELETE CASCADE,
                PRIMARY KEY (conversation_id, audio_hash)
            );

            CREATE INDEX IF NOT EXISTS idx_conversation_audio_hash
                ON conversation_audio(audio_hash);

            CREATE TABLE IF NOT EXISTS code_session_audio (
                code_session_id TEXT NOT NULL
                    REFERENCES code_sessions(id) ON DELETE CASCADE,
                audio_hash TEXT NOT NULL
                    REFERENCES audio(hash) ON DELETE CASCADE,
                PRIMARY KEY (code_session_id, audio_hash)
            );

            CREATE INDEX IF NOT EXISTS idx_code_session_audio_hash
                ON code_session_audio(audio_hash);

            -- The pull request a Code session is bound to, and its watcher's
            -- state (code_session_prs::, code_tools/github_pr). One per
            -- session. seen, pending and tries are the watcher's and
            -- Auto-fix's JSON, here from the start so later phases of #1391
            -- need no migration.
            CREATE TABLE IF NOT EXISTS code_session_prs (
                session_id TEXT PRIMARY KEY
                    REFERENCES code_sessions(id) ON DELETE CASCADE,
                repo TEXT NOT NULL,
                number INTEGER NOT NULL,
                url TEXT NOT NULL,
                head_branch TEXT NOT NULL,
                via TEXT NOT NULL,
                mcp_server_id TEXT,
                login TEXT NOT NULL,
                can_push INTEGER NOT NULL,
                auto_fix INTEGER NOT NULL DEFAULT 0,
                auto_merge INTEGER NOT NULL DEFAULT 0,
                snapshot TEXT,
                seen TEXT NOT NULL DEFAULT '{}',
                pending TEXT NOT NULL DEFAULT '[]',
                tries TEXT NOT NULL DEFAULT '{}',
                quiet_since TEXT,
                next_poll_at TEXT,
                bound_at TEXT NOT NULL
            );

            -- Which App Toolchest app a repository deploys to
            -- (deploy_targets::). repo_dir is its shared .git folder, so its
            -- worktrees have one between them; wsl_distro is '' outside WSL.
            CREATE TABLE IF NOT EXISTS deploy_targets (
                id TEXT NOT NULL UNIQUE,
                repo_dir TEXT NOT NULL,
                wsl_distro TEXT NOT NULL DEFAULT '',
                server_id TEXT NOT NULL,
                app TEXT NOT NULL,
                template TEXT NOT NULL,
                git_url TEXT NOT NULL,
                preview_url TEXT,
                live_url TEXT,
                branch TEXT NOT NULL DEFAULT 'main',
                created_at TEXT NOT NULL,
                PRIMARY KEY (repo_dir, wsl_distro)
            );

            -- Which server user owns which App Toolchest app
            -- (deploy_owners::). server_id is the id App Toolchest gives
            -- itself. No foreign key: an app outlives its user.
            CREATE TABLE IF NOT EXISTS deploy_owners (
                request_id TEXT PRIMARY KEY,
                server_id TEXT NOT NULL,
                app_id TEXT,
                app TEXT NOT NULL,
                user_id TEXT NOT NULL,
                state TEXT NOT NULL,
                created_at TEXT NOT NULL,
                UNIQUE (server_id, app_id)
            );

            -- What is left to do since an app was taken from its owner
            -- (deploy_owners::). It has its rightful owner already; this ends
            -- what the one before still holds. replaced: the app's git token
            -- was.
            CREATE TABLE IF NOT EXISTS deploy_cleanups (
                server_id TEXT NOT NULL,
                app_id TEXT NOT NULL,
                app TEXT NOT NULL,
                user_id TEXT NOT NULL,
                replaced INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                PRIMARY KEY (server_id, app_id, user_id)
            );

            -- Background work a chat or Code session started (tasks::). No
            -- foreign key: an owner is a conversation or a Code session, and
            -- deleting one removes its tasks through the registry.
            CREATE TABLE IF NOT EXISTS background_tasks (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                owner TEXT NOT NULL,
                label TEXT NOT NULL,
                state TEXT NOT NULL,
                follower TEXT NOT NULL,
                spec TEXT NOT NULL,
                handle TEXT,
                result TEXT,
                error TEXT,
                log_tail TEXT,
                started_ms INTEGER NOT NULL,
                ended_ms INTEGER,
                notice_delivered INTEGER NOT NULL DEFAULT 0
            );

            CREATE INDEX IF NOT EXISTS idx_background_tasks_owner
                ON background_tasks(owner);

            -- The Home tab's cards (home_cards::), in display order. A card
            -- backed by a job keeps it in job_id; deleting the job leaves the
            -- card, which then says so.
            CREATE TABLE IF NOT EXISTS home_cards (
                id TEXT PRIMARY KEY,
                card_type TEXT NOT NULL,
                job_id INTEGER NULL REFERENCES jobs(id) ON DELETE SET NULL,
                position INTEGER NOT NULL,
                size TEXT NOT NULL DEFAULT 'normal',
                config TEXT NOT NULL DEFAULT '{}',
                notify INTEGER NOT NULL DEFAULT 0,
                last_result TEXT NULL,
                updated_at INTEGER NULL,
                created_at INTEGER NOT NULL
            );

            -- Each trusted computer's last-known session and chat lists
            -- (peer_lists::), JSON arrays the frontend writes, for drawing its
            -- section while it's offline. Keyed by its instance id.
            CREATE TABLE IF NOT EXISTS peer_lists (
                peer_id TEXT PRIMARY KEY,
                sessions TEXT NOT NULL,
                chats TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );

            -- The camera watcher's log (camera_events::): one row per stretch
            -- of motion or sound, with what was said and, once the model has
            -- looked, a caption. The thumbnail is a file under
            -- camera_events/<camera_id>/; thumb_path is '' until it is written.
            CREATE TABLE IF NOT EXISTS camera_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                camera_id TEXT NOT NULL,
                started_at INTEGER NOT NULL,
                ended_at INTEGER NOT NULL,
                \"trigger\" TEXT NOT NULL,
                level_db REAL NOT NULL,
                transcript TEXT NOT NULL DEFAULT '',
                caption TEXT NULL,
                caption_status TEXT NOT NULL DEFAULT 'pending',
                thumb_path TEXT NOT NULL DEFAULT ''
            );

            CREATE INDEX IF NOT EXISTS idx_camera_events_camera
                ON camera_events(camera_id, started_at);

            -- Research by email's record (email_requests::): one row per
            -- request a job has seen, ignored ones included. references_json
            -- and auth_json are JSON; thread_id is the root request's
            -- Message-ID.
            CREATE TABLE IF NOT EXISTS email_requests (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                message_id TEXT NOT NULL,
                thread_id TEXT NOT NULL,
                references_json TEXT NOT NULL DEFAULT '[]',
                subject TEXT NOT NULL,
                question TEXT NULL,
                answer TEXT NULL,
                reply_kind TEXT NULL,
                state TEXT NOT NULL,
                reason TEXT NULL,
                auth_json TEXT NULL,
                reply_message_id TEXT NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                send_attempts INTEGER NOT NULL DEFAULT 0,
                first_seen_at INTEGER NOT NULL,
                claimed_at INTEGER NULL,
                updated_at INTEGER NOT NULL,
                run_id INTEGER NULL,
                UNIQUE(job_id, message_id)
            );

            CREATE INDEX IF NOT EXISTS idx_email_requests_job
                ON email_requests(job_id, updated_at);
            CREATE INDEX IF NOT EXISTS idx_email_requests_reply
                ON email_requests(reply_message_id);

            -- GitHub requests' record (github_requests::): one row per
            -- /haruspex trigger comment a job has seen, ignored ones
            -- included. comment_id is GitHub's numeric comment id; state_at
            -- is when state last changed.
            CREATE TABLE IF NOT EXISTS github_requests (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                repo TEXT NOT NULL,
                issue_number INTEGER NOT NULL,
                comment_id INTEGER NOT NULL,
                comment_url TEXT NOT NULL,
                verb TEXT NOT NULL,
                notes TEXT NOT NULL DEFAULT '',
                state TEXT NOT NULL,
                reason TEXT NULL,
                claim_nonce TEXT NULL,
                claim_comment_id INTEGER NULL,
                post_nonce TEXT NULL,
                result_text TEXT NULL,
                result_comment_url TEXT NULL,
                pr_number INTEGER NULL,
                pr_url TEXT NULL,
                branch TEXT NULL,
                base_ref TEXT NULL,
                worktree TEXT NULL,
                run_id INTEGER NULL,
                chained_job_id INTEGER NULL,
                attempts INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                claimed_at INTEGER NULL,
                state_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                UNIQUE(job_id, comment_id)
            );

            CREATE INDEX IF NOT EXISTS idx_github_requests_job
                ON github_requests(job_id, updated_at);
            CREATE INDEX IF NOT EXISTS idx_github_requests_issue
                ON github_requests(repo, issue_number);

            -- Each GitHub requests job's last clean poll of each repo.
            CREATE TABLE IF NOT EXISTS github_request_cursors (
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                repo TEXT NOT NULL,
                polled_at INTEGER NOT NULL,
                PRIMARY KEY (job_id, repo)
            );

            -- Full-text search over what was said and seen, kept in step with
            -- camera_events by the triggers below.
            CREATE VIRTUAL TABLE IF NOT EXISTS camera_events_fts USING fts5(
                transcript, caption, content='camera_events', content_rowid='id'
            );

            CREATE TRIGGER IF NOT EXISTS camera_events_fts_insert
            AFTER INSERT ON camera_events BEGIN
                INSERT INTO camera_events_fts(rowid, transcript, caption)
                VALUES (new.id, new.transcript, coalesce(new.caption, ''));
            END;

            CREATE TRIGGER IF NOT EXISTS camera_events_fts_delete
            AFTER DELETE ON camera_events BEGIN
                INSERT INTO camera_events_fts(camera_events_fts, rowid, transcript, caption)
                VALUES ('delete', old.id, old.transcript, coalesce(old.caption, ''));
            END;

            CREATE TRIGGER IF NOT EXISTS camera_events_fts_update
            AFTER UPDATE OF transcript, caption ON camera_events BEGIN
                INSERT INTO camera_events_fts(camera_events_fts, rowid, transcript, caption)
                VALUES ('delete', old.id, old.transcript, coalesce(old.caption, ''));
                INSERT INTO camera_events_fts(rowid, transcript, caption)
                VALUES (new.id, new.transcript, coalesce(new.caption, ''));
            END;

            -- Full-text search over what was said in chats: the user's
            -- messages and the answers, not tool results. Its own copy (not
            -- external content), so tool rows never reach it; kept in step
            -- by the trigger below and index_said_text's, and filled once for
            -- older databases.
            CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                content, conversation_id UNINDEXED
            );

            CREATE TRIGGER IF NOT EXISTS messages_fts_delete
            AFTER DELETE ON messages BEGIN
                DELETE FROM messages_fts WHERE rowid = old.id;
            END;

            -- Notebooks (notebooks::). A notebook is an ordered list of
            -- cards; deleting either sets deleted_at (Trash) and the purge
            -- after 30 days removes the row.
            CREATE TABLE IF NOT EXISTS notebooks (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                deleted_at INTEGER NULL,
                links_checked_at INTEGER NULL
            );

            CREATE TABLE IF NOT EXISTS notebook_tags (
                notebook_id TEXT NOT NULL REFERENCES notebooks(id) ON DELETE CASCADE,
                tag TEXT NOT NULL,
                PRIMARY KEY (notebook_id, tag)
            );

            -- body: markdown (text) or code (python). meta: JSON — a table's
            -- columns, a python card's last output, a file's {hash,name,mime,size}.
            -- source: JSON {kind, ref?, label?} of whoever changed it last.
            CREATE TABLE IF NOT EXISTS notebook_cards (
                id TEXT PRIMARY KEY,
                notebook_id TEXT NOT NULL REFERENCES notebooks(id) ON DELETE CASCADE,
                position REAL NOT NULL,
                kind TEXT NOT NULL CHECK (kind IN
                    ('text','table','checklist','python','attachment','image','chart')),
                title TEXT NOT NULL DEFAULT '',
                body TEXT NOT NULL DEFAULT '',
                meta TEXT NOT NULL DEFAULT '{}',
                version INTEGER NOT NULL DEFAULT 1,
                source TEXT NOT NULL DEFAULT '{\"kind\":\"user\"}',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                deleted_at INTEGER NULL
            );

            CREATE INDEX IF NOT EXISTS idx_notebook_cards_notebook
                ON notebook_cards(notebook_id, position);

            -- A table or checklist card's rows; cells is JSON keyed by column id.
            CREATE TABLE IF NOT EXISTS notebook_rows (
                id TEXT PRIMARY KEY,
                card_id TEXT NOT NULL REFERENCES notebook_cards(id) ON DELETE CASCADE,
                position REAL NOT NULL,
                cells TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_notebook_rows_card
                ON notebook_rows(card_id, position);

            -- A card's earlier states (notebook_revisions::): the card and its
            -- rows as JSON, the last 50 per card.
            CREATE TABLE IF NOT EXISTS notebook_revisions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                card_id TEXT NOT NULL REFERENCES notebook_cards(id) ON DELETE CASCADE,
                created_at INTEGER NOT NULL,
                source TEXT NOT NULL,
                snapshot TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_notebook_revisions_card
                ON notebook_revisions(card_id, id);

            -- The dead-link check's results, per notebook and URL.
            CREATE TABLE IF NOT EXISTS notebook_link_status (
                notebook_id TEXT NOT NULL REFERENCES notebooks(id) ON DELETE CASCADE,
                url TEXT NOT NULL,
                ok INTEGER NOT NULL,
                status TEXT NOT NULL,
                checked_at INTEGER NOT NULL,
                PRIMARY KEY (notebook_id, url)
            );

            -- Semantic search's vectors, one per chunk of a card's text.
            CREATE TABLE IF NOT EXISTS notebook_embeddings (
                card_id TEXT NOT NULL REFERENCES notebook_cards(id) ON DELETE CASCADE,
                chunk INTEGER NOT NULL,
                notebook_id TEXT NOT NULL,
                text TEXT NOT NULL,
                embedding BLOB NOT NULL,
                embedding_model TEXT NOT NULL,
                content_hash TEXT NOT NULL,
                PRIMARY KEY (card_id, chunk)
            );

            CREATE INDEX IF NOT EXISTS idx_notebook_embeddings_model
                ON notebook_embeddings(embedding_model);

            -- Keyword search over notebooks: its own copy, written by the
            -- notebook write paths (the text is derived from JSON cells). A
            -- notebook's title is a row with card_id ''; a table row's text
            -- is a row with its row_id.
            CREATE VIRTUAL TABLE IF NOT EXISTS notebooks_fts USING fts5(
                text, notebook_id UNINDEXED, card_id UNINDEXED, row_id UNINDEXED
            );

            -- Unified versioned application settings (Phase 03): one row per
            -- domain section (`inference`, `ui`, `integrations`, `media`,
            -- `cameras`, `remote`, `code`, `shell`) or operational Rust store
            -- (`background`, `owner_clients`, `owner_tls`, `instance_identity`,
            -- `created_files`).
            CREATE TABLE IF NOT EXISTS app_settings (
                section TEXT PRIMARY KEY,
                schema_version INTEGER NOT NULL,
                payload TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            );

            -- A server's users (db/users.rs). None on the desktop, or on a
            -- server that has only paired devices. `workspace_roots` is a
            -- JSON array of folders.
            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                password_hash TEXT NOT NULL,
                admin INTEGER NOT NULL DEFAULT 0,
                shell TEXT NOT NULL DEFAULT 'off',
                workspace_roots TEXT NOT NULL DEFAULT '[]',
                created_at INTEGER NOT NULL,
                password_changed_at INTEGER NOT NULL
            );

            CREATE UNIQUE INDEX IF NOT EXISTS idx_users_name ON users(name COLLATE NOCASE);

            -- Browsers signed in with a password, by the SHA-256 of their
            -- cookie's token.
            CREATE TABLE IF NOT EXISTS user_logins (
                token_hash TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                created_at INTEGER NOT NULL,
                last_seen INTEGER NOT NULL,
                expires_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_user_logins_user ON user_logins(user_id);

            -- Who did what, from where (db/audit.rs): names and ids only,
            -- never a secret or a message. Pruned by age and count.
            CREATE TABLE IF NOT EXISTS audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                at INTEGER NOT NULL,
                actor TEXT NOT NULL,
                user_id TEXT,
                user_name TEXT,
                device_id TEXT,
                device_name TEXT,
                peer TEXT,
                action TEXT NOT NULL,
                target TEXT,
                outcome TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_audit_log_at ON audit_log(at);",
        )
        .map_err(|e| format!("Migration failed: {}", e))?;

        // Idempotent ALTERs for older DBs. SQLite has no ADD COLUMN IF NOT
        // EXISTS, so we swallow the duplicate-column error on re-runs. Existing
        // jobs predate the audit feature, so they backfill to job_type =
        // 'research' via the column default.
        for stmt in [
            "ALTER TABLE messages ADD COLUMN steps TEXT",
            // The message's turn went on to take in the next one, sent while
            // it ran: `UserDb::save_steering`.
            "ALTER TABLE messages ADD COLUMN went_on INTEGER NOT NULL DEFAULT 0",
            // The credit a song's model licence asks to show where it
            // plays (ACE Music's link to acemusic.ai); db/audio.rs.
            "ALTER TABLE audio ADD COLUMN credit_text TEXT",
            "ALTER TABLE audio ADD COLUMN credit_url TEXT",
            // The ABC score a song's model wrote for it (ACE Music), so a
            // later cover can follow its tune; db/audio.rs.
            "ALTER TABLE audio ADD COLUMN score TEXT",
            // The server job a song came from, while the server keeps it, so
            // a retake can start from it (ACE Music); db/audio.rs.
            "ALTER TABLE audio ADD COLUMN job_server TEXT",
            "ALTER TABLE audio ADD COLUMN job_model TEXT",
            "ALTER TABLE audio ADD COLUMN job_id TEXT",
            "ALTER TABLE audio ADD COLUMN job_at INTEGER",
            "ALTER TABLE jobs ADD COLUMN job_type TEXT NOT NULL DEFAULT 'research'",
            "ALTER TABLE jobs ADD COLUMN audit_num_runs INTEGER",
            "ALTER TABLE jobs ADD COLUMN audit_output_file TEXT",
            "ALTER TABLE jobs ADD COLUMN audit_read_only INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE jobs ADD COLUMN audit_max_iterations INTEGER",
            "ALTER TABLE jobs ADD COLUMN audit_sample_instructions TEXT",
            "ALTER TABLE jobs ADD COLUMN audit_verify_instructions TEXT",
            "ALTER TABLE jobs ADD COLUMN model_remote_base_url TEXT",
            "ALTER TABLE jobs ADD COLUMN model_remote_api_key TEXT",
            "ALTER TABLE jobs ADD COLUMN model_remote_api_key_id TEXT",
            "ALTER TABLE jobs ADD COLUMN model_remote_model_id TEXT",
            "ALTER TABLE jobs ADD COLUMN model_remote_context_size INTEGER",
            "ALTER TABLE jobs ADD COLUMN model_remote_vision_supported INTEGER",
            "ALTER TABLE jobs ADD COLUMN initial_description TEXT",
            "ALTER TABLE jobs ADD COLUMN plan_output_dir TEXT",
            "ALTER TABLE job_runs ADD COLUMN planning_state TEXT",
            "ALTER TABLE jobs ADD COLUMN type_config TEXT",
            "ALTER TABLE jobs ADD COLUMN model_advanced TEXT",
            // Per-step token accounting. All nullable: rows written before
            // this read back as "not recorded", which is a different thing
            // from a step that ran no model calls and spent zero.
            "ALTER TABLE job_run_steps ADD COLUMN tokens_prompt INTEGER",
            "ALTER TABLE job_run_steps ADD COLUMN tokens_completion INTEGER",
            "ALTER TABLE job_run_steps ADD COLUMN tokens_reasoning INTEGER",
            "ALTER TABLE job_run_steps ADD COLUMN tokens_reasoning_exact INTEGER",
            "ALTER TABLE job_run_steps ADD COLUMN peak_prompt_tokens INTEGER",
            "ALTER TABLE job_run_steps ADD COLUMN model_calls INTEGER",
            "ALTER TABLE job_run_steps ADD COLUMN reasoning_ms INTEGER",
            "ALTER TABLE job_run_steps ADD COLUMN total_ms INTEGER",
            // What the run actually ran on. Recorded per RUN, not read from
            // the job at display time: a job's model/reasoning settings can be
            // edited after a run finishes, and a token table attributed to the
            // wrong model is worse than one with no attribution at all.
            "ALTER TABLE job_runs ADD COLUMN model_id TEXT",
            "ALTER TABLE job_runs ADD COLUMN model_thinking INTEGER",
            "ALTER TABLE job_runs ADD COLUMN model_effort TEXT",
            "ALTER TABLE job_runs ADD COLUMN context_size INTEGER",
            "ALTER TABLE job_runs ADD COLUMN result_json TEXT",
            // Agentic memory, per conversation. Both land now so phases 03-05
            // need no further migration.
            //
            // memory_enabled: incognito is per chat and persisted, so it
            // survives a restart — a session-only toggle is a privacy footgun.
            // Default 1: an ordinary chat participates once the global switch
            // is on. Remote web-chat threads are created with 0, because a
            // guest must not seed the owner's memory (see the plan's D3).
            //
            // memory_extracted_to: the max message sort_order already
            // distilled. -1 means nothing yet, and sort_order starts at 0.
            "ALTER TABLE conversations ADD COLUMN memory_enabled INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE conversations ADD COLUMN memory_extracted_to INTEGER NOT NULL DEFAULT -1",
            // origin: "extracted" (the background pass distilled it) or
            // "explicit" (the user asked and remember_this wrote it). Default
            // "extracted" is right for every row written before this column
            // existed — the tool did not exist then.
            "ALTER TABLE memories ADD COLUMN origin TEXT NOT NULL DEFAULT 'extracted'",
            // Result sets that parsed cleanly but answered a different
            // question. Backfills to 0, which reads correctly: before this
            // column existed a decoy SERP was counted as a success, so no
            // historical row has one to report.
            "ALTER TABLE search_stats_engines ADD COLUMN fail_irrelevant INTEGER NOT NULL DEFAULT 0",
            // Time spent on failed attempts. Backfills to 0: no failure was
            // timed before it.
            "ALTER TABLE search_stats_engines ADD COLUMN total_failure_latency_ms INTEGER NOT NULL DEFAULT 0",
            // Per-turn-kind token/time split within a step, as JSON. Nullable:
            // steps recorded before it read back as "not measured", which is
            // different from a step whose turns were all one kind.
            "ALTER TABLE job_run_steps ADD COLUMN turn_stats TEXT",
            // Context pressure per step: how often the loop cut the
            // conversation to fit, and the worst cut ('trim' | 'fit' |
            // 'forced'). NULL for steps recorded before it.
            "ALTER TABLE job_run_steps ADD COLUMN trim_events INTEGER",
            "ALTER TABLE job_run_steps ADD COLUMN pressure_max TEXT",
            // Code sessions: a fork that shares its source's folder may only
            // read (0 for every session before forks had a choice), and a
            // worktree fork remembers the worktree it was given, so deleting
            // it can offer to remove that too.
            "ALTER TABLE code_sessions ADD COLUMN read_only INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE code_sessions ADD COLUMN worktree TEXT",
            // What a session's agent has been told, so a restart neither
            // repeats it nor loses what came since: other sessions' file
            // changes up to this time (NULL: `updated_at` stands in), and the
            // branch it last knew (NULL: never told, '': not a repo).
            "ALTER TABLE code_sessions ADD COLUMN notices_seen_at INTEGER",
            "ALTER TABLE code_sessions ADD COLUMN agent_branch TEXT",
            // The WSL distro a Windows session's Linux `root` is in; NULL for
            // a host folder (every session before Windows had the Code tab).
            "ALTER TABLE code_sessions ADD COLUMN wsl_distro TEXT",
            // Which job's run created this job, for nesting in the Jobs list.
            // No foreign key: deleting a parent un-nests its children
            // (`delete_job`) rather than deleting them.
            "ALTER TABLE jobs ADD COLUMN parent_job_id INTEGER",
            "ALTER TABLE jobs ADD COLUMN parent_run_id INTEGER",
            // A chat that finished a turn while another was open. Kept so a
            // notice turn that ran overnight still shows on the next launch.
            "ALTER TABLE conversations ADD COLUMN unread INTEGER NOT NULL DEFAULT 0",
            // Each chat's working folder ('' for none). NULL until the
            // frontend hands every older chat the folder they all shared.
            "ALTER TABLE conversations ADD COLUMN working_dir TEXT",
            // Dead column: specialists were removed, and nothing reads or
            // writes it. Left in place, as with the legacy job columns, so
            // old databases replay the step and a reverted build finds its
            // data.
            "ALTER TABLE code_sessions ADD COLUMN specialists TEXT",
            // The helper ids a Code session offers, as a JSON array; NULL
            // means the ones switched on in Settings → Code → Helpers.
            "ALTER TABLE code_sessions ADD COLUMN helpers TEXT",
            // A Code session's own helper settings, as a JSON object keyed by
            // helper id (the 3D delegate's model); NULL means Settings → Code
            // → Helpers for all of them.
            "ALTER TABLE code_sessions ADD COLUMN helper_config TEXT",
            "ALTER TABLE code_sessions ADD COLUMN mcp_servers TEXT",
            // Whether a Code session's file tools may reach outside its
            // folder (1 or 0); NULL means Settings → Code.
            "ALTER TABLE code_sessions ADD COLUMN outside_folder INTEGER",
            // Camera alerts (camera_events::): the judgement of an event,
            // 'normal', 'unusual' or 'urgent' (NULL until judged), why, and
            // when the user dismissed it, with their note.
            "ALTER TABLE camera_events ADD COLUMN alert_level TEXT",
            "ALTER TABLE camera_events ADD COLUMN alert_reason TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE camera_events ADD COLUMN dismissed_at INTEGER",
            "ALTER TABLE camera_events ADD COLUMN dismiss_note TEXT NOT NULL DEFAULT ''",
            // A notebook's own agent chat (notebooks::); NULL for every other
            // conversation, and those are the only ones Chat lists.
            "ALTER TABLE conversations ADD COLUMN notebook_id TEXT",
            // When the user archived a job (ms), NULL when not: the Jobs list
            // hides it until "Show archived" is on.
            "ALTER TABLE jobs ADD COLUMN archived_at INTEGER",
            // The login a user's `host_account` terminal signs in to over
            // ssh (db/users.rs); NULL when they have none.
            "ALTER TABLE users ADD COLUMN host_login TEXT",
            // The id the App Toolchest an app is on gives itself; NULL for
            // one made before it was kept.
            "ALTER TABLE deploy_targets ADD COLUMN toolchest_id TEXT",
            // Whether a user who isn't an admin may deploy to App Toolchest.
            "ALTER TABLE users ADD COLUMN may_deploy INTEGER NOT NULL DEFAULT 0",
        ] {
            if let Err(e) = conn.execute(stmt, []) {
                let msg = e.to_string();
                if !msg.contains("duplicate column name") {
                    return Err(format!("Migration ({stmt}) failed: {msg}"));
                }
            }
        }

        Self::migrate_type_config(&conn)?;
        Self::fill_messages_fts(&conn)?;
        Self::index_said_text(&conn)?;
        Self::widen_camera_events_fts(&conn)?;
        Self::widen_card_kinds(&conn)?;

        info!("Database migration complete");
        Ok(())
    }

    /// One-time data migration: fold the legacy per-type job columns into
    /// `type_config` JSON. Only touches rows that predate the column
    /// (`type_config IS NULL`), so it is idempotent; the JSON shapes must
    /// match what the frontend job-type modules' `configFromJob` parsers
    /// expect. The legacy columns are dead afterwards — never read or
    /// written again (dropping them isn't worth the risk on user DBs).
    /// Index the chats saved before `messages_fts` existed, once: an empty
    /// index beside saved messages means it was just made.
    fn fill_messages_fts(conn: &Connection) -> Result<(), String> {
        let indexed: i64 = conn
            .query_row("SELECT count(*) FROM messages_fts", [], |r| r.get(0))
            .map_err(|e| format!("Migration (chat search) failed: {e}"))?;
        if indexed > 0 {
            return Ok(());
        }
        conn.execute(
            &format!(
                "INSERT INTO messages_fts(rowid, content, conversation_id)
                 SELECT id, {}, conversation_id FROM messages
                 WHERE role IN ('user', 'assistant')",
                said_text("content")
            ),
            [],
        )
        .map_err(|e| format!("Migration (chat search) failed: {e}"))?;
        Ok(())
    }

    /// Index what a message with a picture says, not the JSON it is stored
    /// as. The first trigger indexed the stored form, so this replaces it and,
    /// once, re-indexes the messages it got wrong. All or nothing, so a stop
    /// halfway leaves the old index for the next start.
    fn index_said_text(conn: &Connection) -> Result<(), String> {
        let fail = |e: rusqlite::Error| format!("Migration (chat search) failed: {e}");
        let trigger: Option<String> = conn
            .query_row(
                "SELECT sql FROM sqlite_master
                 WHERE type = 'trigger' AND name = 'messages_fts_insert'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(fail)?;
        if trigger
            .as_ref()
            .is_some_and(|sql| sql.contains("json_each"))
        {
            return Ok(());
        }
        let tx = conn.unchecked_transaction().map_err(fail)?;
        tx.execute_batch(&format!(
            "DROP TRIGGER IF EXISTS messages_fts_insert;
             CREATE TRIGGER messages_fts_insert
             AFTER INSERT ON messages WHEN new.role IN ('user', 'assistant') BEGIN
                 INSERT INTO messages_fts(rowid, content, conversation_id)
                 VALUES (new.id, {}, new.conversation_id);
             END;",
            said_text("new.content")
        ))
        .map_err(fail)?;
        if trigger.is_some() {
            let with_picture = format!(
                "role IN ('user', 'assistant') AND {}",
                is_multimodal("content")
            );
            tx.execute_batch(&format!(
                "DELETE FROM messages_fts
                 WHERE rowid IN (SELECT id FROM messages WHERE {with_picture});
                 INSERT INTO messages_fts(rowid, content, conversation_id)
                 SELECT id, {}, conversation_id FROM messages WHERE {with_picture};",
                said_text("content")
            ))
            .map_err(fail)?;
        }
        tx.commit().map_err(fail)
    }

    /// Let `notebook_cards.kind` hold `chart`, once. SQLite can't change a
    /// CHECK in place, so the table is rebuilt the documented way: foreign
    /// keys off, copy into a new table, drop the old, rename. Rows,
    /// revisions and the chat keep pointing at `notebook_cards` by name.
    /// The columns must match the `CREATE TABLE notebook_cards` above.
    fn widen_card_kinds(conn: &Connection) -> Result<(), String> {
        let fail = |e: rusqlite::Error| format!("Migration (chart cards) failed: {e}");
        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'notebook_cards'",
                [],
                |r| r.get(0),
            )
            .map_err(fail)?;
        if sql.contains("'chart'") {
            return Ok(());
        }
        conn.execute_batch("PRAGMA foreign_keys=OFF;")
            .map_err(fail)?;
        let rebuilt = conn.execute_batch(
            "BEGIN;
             CREATE TABLE notebook_cards_new (
                 id TEXT PRIMARY KEY,
                 notebook_id TEXT NOT NULL REFERENCES notebooks(id) ON DELETE CASCADE,
                 position REAL NOT NULL,
                 kind TEXT NOT NULL CHECK (kind IN
                     ('text','table','checklist','python','attachment','image','chart')),
                 title TEXT NOT NULL DEFAULT '',
                 body TEXT NOT NULL DEFAULT '',
                 meta TEXT NOT NULL DEFAULT '{}',
                 version INTEGER NOT NULL DEFAULT 1,
                 source TEXT NOT NULL DEFAULT '{\"kind\":\"user\"}',
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL,
                 deleted_at INTEGER NULL
             );
             INSERT INTO notebook_cards_new
                 (id, notebook_id, position, kind, title, body, meta, version, source,
                  created_at, updated_at, deleted_at)
             SELECT id, notebook_id, position, kind, title, body, meta, version, source,
                    created_at, updated_at, deleted_at
             FROM notebook_cards;
             DROP TABLE notebook_cards;
             ALTER TABLE notebook_cards_new RENAME TO notebook_cards;
             CREATE INDEX IF NOT EXISTS idx_notebook_cards_notebook
                 ON notebook_cards(notebook_id, position);
             COMMIT;",
        );
        if rebuilt.is_err() {
            let _ = conn.execute_batch("ROLLBACK;");
        }
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(fail)?;
        rebuilt.map_err(fail)
    }

    /// Give `camera_events_fts` the alert reason as a third column, once.
    /// The table and triggers above are the two-column ones every database
    /// first had; this drops them and makes the three-column ones under the
    /// same names, so the `IF NOT EXISTS` above leaves them alone afterwards.
    fn widen_camera_events_fts(conn: &Connection) -> Result<(), String> {
        let fail = |e: rusqlite::Error| format!("Migration (camera log search) failed: {e}");
        let cols: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('camera_events_fts')",
                [],
                |r| r.get(0),
            )
            .map_err(fail)?;
        if cols >= 3 {
            return Ok(());
        }
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS camera_events_fts_insert;
             DROP TRIGGER IF EXISTS camera_events_fts_delete;
             DROP TRIGGER IF EXISTS camera_events_fts_update;
             DROP TABLE IF EXISTS camera_events_fts;

             CREATE VIRTUAL TABLE camera_events_fts USING fts5(
                 transcript, caption, alert_reason,
                 content='camera_events', content_rowid='id'
             );

             CREATE TRIGGER camera_events_fts_insert
             AFTER INSERT ON camera_events BEGIN
                 INSERT INTO camera_events_fts(rowid, transcript, caption, alert_reason)
                 VALUES (new.id, new.transcript, coalesce(new.caption, ''), new.alert_reason);
             END;

             CREATE TRIGGER camera_events_fts_delete
             AFTER DELETE ON camera_events BEGIN
                 INSERT INTO camera_events_fts(camera_events_fts, rowid, transcript, caption, alert_reason)
                 VALUES ('delete', old.id, old.transcript, coalesce(old.caption, ''), old.alert_reason);
             END;

             CREATE TRIGGER camera_events_fts_update
             AFTER UPDATE OF transcript, caption, alert_reason ON camera_events BEGIN
                 INSERT INTO camera_events_fts(camera_events_fts, rowid, transcript, caption, alert_reason)
                 VALUES ('delete', old.id, old.transcript, coalesce(old.caption, ''), old.alert_reason);
                 INSERT INTO camera_events_fts(rowid, transcript, caption, alert_reason)
                 VALUES (new.id, new.transcript, coalesce(new.caption, ''), new.alert_reason);
             END;

             INSERT INTO camera_events_fts(camera_events_fts) VALUES ('rebuild');",
        )
        .map_err(fail)
    }

    fn migrate_type_config(conn: &Connection) -> Result<(), String> {
        let mut stmt = conn
            .prepare(
                "SELECT id, job_type, audit_num_runs, audit_output_file, audit_read_only,
                        audit_max_iterations, audit_sample_instructions,
                        audit_verify_instructions, initial_description, plan_output_dir
                 FROM jobs
                 WHERE type_config IS NULL AND job_type IN ('audit', 'guided_planning')",
            )
            .map_err(|e| format!("type_config migration query failed: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                let id: i64 = row.get(0)?;
                let job_type: String = row.get(1)?;
                let json = if job_type == "audit" {
                    serde_json::json!({
                        "num_runs": row.get::<_, Option<i64>>(2)?,
                        "output_file": row.get::<_, Option<String>>(3)?,
                        "read_only": row.get::<_, i64>(4)? != 0,
                        "max_iterations": row.get::<_, Option<i64>>(5)?,
                        "sample_instructions": row.get::<_, Option<String>>(6)?,
                        "verify_instructions": row.get::<_, Option<String>>(7)?,
                    })
                } else {
                    serde_json::json!({
                        "initial_description": row.get::<_, Option<String>>(8)?,
                        "plan_output_dir": row.get::<_, Option<String>>(9)?,
                    })
                };
                Ok((id, json.to_string()))
            })
            .map_err(|e| format!("type_config migration read failed: {e}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("type_config migration row failed: {e}"))?;
        drop(stmt);

        for (id, json) in rows {
            conn.execute(
                "UPDATE jobs SET type_config = ?1 WHERE id = ?2",
                rusqlite::params![json, id],
            )
            .map_err(|e| format!("type_config migration update failed: {e}"))?;
        }
        Ok(())
    }
}

fn chrono_now() -> i64 {
    crate::time_util::now_ms()
}

mod api_key_refs;
mod audio;
mod audit;
mod camera_events;
mod code_checkpoints;
mod code_notices;
mod code_session_prs;
pub mod code_sessions;
mod conversations;
mod deploy_owners;
mod deploy_targets;
mod email_requests;
mod github_requests;
mod home_cards;
mod images;
mod jobs;
mod memories;
pub use memories::Learned;
mod notebook_backup;
pub mod notebook_revisions;
pub mod notebook_rows;
pub mod notebook_search;
pub mod notebook_semantic;
pub mod notebooks;
mod peer_lists;
mod prompts;
mod runs;
pub use runs::{settle_copied_run, COPIED_RUN_NOTE};
pub mod schema;
pub mod settings;
pub mod split;
mod stats;
mod tasks;
pub mod types;
pub mod users;
pub mod vector;

pub use api_key_refs::{api_key_references_of, ApiKeyReference};
pub use audio::{AudioCredit, AudioJob, AudioRow};
pub use audit::{AuditActor, AuditEntry, AuditOutcome, AuditQuery, NewAuditEntry};
pub use camera_events::{AlertLevel, CameraEvent, CameraEventFilter, HourCounts, NewCameraEvent};
pub use code_checkpoints::{CheckpointBefore, CheckpointRow};
pub use code_notices::StoredNotice;
pub use code_session_prs::{CodeSessionPr, CodeSessionPrPatch};
pub use code_sessions::{
    CodeSessionMetaPatch, CodeSessionRow, CodeSessionSaved, CodeSessionSummary,
};
pub use deploy_owners::{DeployCleanup, DeployOwner};
pub use deploy_targets::DeployTarget;
pub use email_requests::{EmailRequestPatch, EmailRequestRow, NewEmailRequest};
pub use github_requests::{
    GitHubRequestPatch, GitHubRequestPruned, GitHubRequestRow, NewGitHubRequest,
};
pub use home_cards::{HomeCard, RecentRun};
pub use images::ImageRow;
pub use notebook_backup::{BackupNotebook, RestoreCounts, RestoreMode};
pub use notebooks::NewCard;
pub use peer_lists::PeerLists;
pub use users::{valid_host_login, ShellAccess, User, UserPatch};

#[cfg(test)]
mod tests;
