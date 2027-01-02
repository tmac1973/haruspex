//! Pure persistence DTOs shared between `db` and domain modules.
//!
//! Keeping these leaf data types inside `db::types` lets `db` stay a pure leaf
//! layer while domain modules (`tasks`, `proxy::stats`, `notebook_links`,
//! `integrations::email`, `code_tools`) re-export them with zero wire-format
//! or `ts-rs` drift.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Notebook link status ─────────────────────────────────────────────────

/// A link's verdict: `ok`, `broken` or `skipped`, and why.
#[derive(Clone, Debug, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct LinkStatus {
    pub url: String,
    pub state: String,
    pub status: String,
}

// ── Email authentication results ─────────────────────────────────────────

/// One method's outcome, as the card shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub enum AuthResult {
    Pass,
    /// Any result but pass or none: fail, softfail, neutral, temperror,
    /// permerror, policy, or a DKIM pass for a domain other than the From's.
    Fail,
    /// The header says the method wasn't checked, or doesn't mention it.
    None,
    /// The message carries no `Authentication-Results` at all.
    Absent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct AuthResults {
    pub dkim: AuthResult,
    pub spf: AuthResult,
    pub dmarc: AuthResult,
}

impl AuthResults {
    pub const ABSENT: AuthResults = AuthResults {
        dkim: AuthResult::Absent,
        spf: AuthResult::Absent,
        dmarc: AuthResult::Absent,
    };
}

// ── Code session location ────────────────────────────────────────────────

/// Where a session works: a host folder (`distro: None`) or a Linux path
/// inside a WSL distro.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeLocation {
    pub wsl_distro: Option<String>,
    pub root: String,
}

// ── Background task rows ─────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    VideoRender,
    Image,
    Music,
    Video,
    Sound,
    /// A 3D model made from a picture, or one being rigged.
    Model3d,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Pending,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn ended(self) -> bool {
        matches!(
            self,
            TaskState::Done | TaskState::Failed | TaskState::Cancelled
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum TaskFollower {
    /// Run and followed in this process.
    Rust,
    /// Followed by the main window's task runner.
    Frontend,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundTask {
    pub id: String,
    pub kind: TaskKind,
    /// `chat:<conversation id>` or `code:<session id>`: where its notice goes.
    pub owner: String,
    /// "Rendering ep012".
    pub label: String,
    pub state: TaskState,
    pub follower: TaskFollower,
    pub percent: Option<f64>,
    pub eta_secs: Option<f64>,
    pub phase: Option<String>,
    pub queue_position: Option<u32>,
    /// What to run and where; per kind.
    #[ts(type = "unknown")]
    pub spec: serde_json::Value,
    /// The server's reference to the job, once it has one.
    #[ts(type = "unknown")]
    pub handle: Option<serde_json::Value>,
    /// Per kind; set when it is done.
    #[ts(type = "unknown")]
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub log_tail: Option<String>,
    #[ts(type = "number")]
    pub started_ms: u64,
    #[ts(type = "number | null")]
    pub ended_ms: Option<u64>,
    /// Its owner has taken the notice of how it ended.
    pub notice_delivered: bool,
}

// ── Search stats & StatSink ──────────────────────────────────────────────

/// Why a search engine attempt didn't return usable results. Each kind
/// maps 1:1 to a `fail_*` column in `search_stats_engines`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum SearchFailureKind {
    /// Non-2xx HTTP status from the engine (429, 403, 503, etc.).
    Http,
    /// Engine returned 200 but the body is a bot-detection / captcha /
    /// cookie wall instead of search results.
    RateLimited,
    /// HTML structure didn't match our selectors — typically means the
    /// engine restructured its markup.
    Parse,
    /// Engine returned 200, parsed cleanly, but produced zero results.
    Empty,
    /// Engine returned 200 and parsed into well-formed results that are
    /// about something other than the query — a decoy SERP. See
    /// `proxy::relevance`.
    Irrelevant,
    /// reqwest connect/send error (DNS, TLS handshake, broken pipe, ...).
    Network,
    /// FETCH_TIMEOUT exceeded.
    Timeout,
    /// Anything else (uncategorized).
    Other,
}

impl SearchFailureKind {
    pub const ALL: &'static [SearchFailureKind] = &[
        SearchFailureKind::Http,
        SearchFailureKind::RateLimited,
        SearchFailureKind::Parse,
        SearchFailureKind::Empty,
        SearchFailureKind::Irrelevant,
        SearchFailureKind::Network,
        SearchFailureKind::Timeout,
        SearchFailureKind::Other,
    ];

    /// Column name in the `search_stats_engines` table.
    pub fn db_column(self) -> &'static str {
        match self {
            SearchFailureKind::Http => "fail_http",
            SearchFailureKind::RateLimited => "fail_rate_limited",
            SearchFailureKind::Parse => "fail_parse",
            SearchFailureKind::Empty => "fail_empty",
            SearchFailureKind::Irrelevant => "fail_irrelevant",
            SearchFailureKind::Network => "fail_network",
            SearchFailureKind::Timeout => "fail_timeout",
            SearchFailureKind::Other => "fail_other",
        }
    }
}

/// Incremental change to a single engine's lifetime stats row.
#[derive(Clone, Debug, Default)]
pub struct EngineStatDelta {
    pub attempt: bool,
    pub success: bool,
    pub latency_ms: u64,
    /// How long a failed attempt took (0 for a success).
    pub failure_latency_ms: u64,
    pub failure_column: Option<&'static str>,
    pub now_ms: i64,
    pub first_choice: bool,
    pub fallback: bool,
    pub fallback_success: bool,
}

/// Per-engine stats fields shared by the session and lifetime rows.
#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
pub struct EngineStatsCore {
    pub engine: String,
    #[ts(type = "number")]
    pub attempts: u64,
    #[ts(type = "number")]
    pub successes: u64,
    #[ts(type = "number")]
    pub total_latency_ms: u64,
    #[ts(type = "number")]
    pub max_latency_ms: u64,
    /// Time spent on failed attempts. A failure can cost far more than a
    /// success (a render that waits for results that never come), and the
    /// success-only mean hid it.
    #[ts(type = "number")]
    pub total_failure_latency_ms: u64,
    #[ts(type = "number | null")]
    pub last_success_at: Option<i64>,
    #[ts(type = "number | null")]
    pub last_failure_at: Option<i64>,
    #[ts(type = "number")]
    pub first_choice_attempts: u64,
    #[ts(type = "number")]
    pub fallback_attempts: u64,
    #[ts(type = "number")]
    pub fallback_successes: u64,
}

/// Snapshot of a single engine's lifetime stats row.
#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct EngineLifetimeStats {
    #[serde(flatten)]
    #[ts(flatten)]
    pub core: EngineStatsCore,
    #[ts(type = "number")]
    pub fail_http: u64,
    #[ts(type = "number")]
    pub fail_rate_limited: u64,
    #[ts(type = "number")]
    pub fail_parse: u64,
    #[ts(type = "number")]
    pub fail_empty: u64,
    #[ts(type = "number")]
    pub fail_irrelevant: u64,
    #[ts(type = "number")]
    pub fail_network: u64,
    #[ts(type = "number")]
    pub fail_timeout: u64,
    #[ts(type = "number")]
    pub fail_other: u64,
}

#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct LifetimeStatsSnapshot {
    pub engines: Vec<EngineLifetimeStats>,
    #[ts(as = "HashMap<String, u32>")]
    pub globals: HashMap<String, u64>,
}

/// One engine's outcomes on one local day.
#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DailyEngineStats {
    /// Local date, `YYYY-MM-DD`.
    pub day: String,
    pub engine: String,
    #[ts(type = "number")]
    pub attempts: u64,
    #[ts(type = "number")]
    pub successes: u64,
    #[ts(type = "number")]
    pub fail_rate_limited: u64,
    #[ts(type = "number")]
    pub fail_empty: u64,
    /// Every other failure kind: HTTP, parse, irrelevant, network, timeout.
    #[ts(type = "number")]
    pub fail_other: u64,
}

/// A day's global counters (`total_queries`, `all_engines_failed`, …).
#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DailyGlobal {
    pub day: String,
    pub key: String,
    #[ts(type = "number")]
    pub value: u64,
}

#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DailyStatsSnapshot {
    /// Newest day first.
    pub engines: Vec<DailyEngineStats>,
    pub globals: Vec<DailyGlobal>,
}

/// Lifetime persistence seam for search stats.
pub trait StatSink: Send + Sync {
    fn record_engine(&self, engine: &str, delta: &EngineStatDelta);
    fn record_global(&self, counter: &str);
    fn lifetime_snapshot(&self) -> Result<LifetimeStatsSnapshot, String>;
    fn reset_lifetime(&self) -> Result<(), String>;
    fn daily_snapshot(&self, _days: u32) -> Result<DailyStatsSnapshot, String> {
        Ok(DailyStatsSnapshot::default())
    }
}

// ── GitHub PR snapshot & event rows ──────────────────────────────────────

/// One pull request: `owner/name` (lowercase) and its number.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrRef {
    pub repo: String,
    #[ts(type = "number")]
    pub number: u64,
}

/// Which backend answers for a PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum PrVia {
    Gh,
    Mcp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

/// A check's outcome, folded to what the watcher acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Pending,
    Success,
    Failure,
}

/// Whether the PR merges into its base without conflicts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum Mergeable {
    Clean,
    Conflicting,
    Unknown,
}

/// One check on the PR's head commit: a CI job (check run) or a commit status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrCheck {
    pub name: String,
    pub state: CheckState,
    pub required: bool,
    #[ts(type = "number | null")]
    pub run_id: Option<u64>,
    #[ts(type = "number | null")]
    pub job_id: Option<u64>,
    pub url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum CommentKind {
    Conversation,
    Review,
    ReviewThread,
}

/// A comment someone left on the PR.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrComment {
    pub id: String,
    pub author: String,
    pub is_bot: bool,
    pub body: String,
    pub url: String,
    pub created_at: String,
    pub kind: CommentKind,
}

/// What a PR looks like now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PrSnapshot {
    pub pr: PrRef,
    pub node_id: String,
    pub url: String,
    pub title: String,
    pub state: PrState,
    pub head_branch: String,
    pub head_sha: String,
    pub base_branch: String,
    pub mergeable: Mergeable,
    pub checks: Vec<PrCheck>,
    pub comments: Vec<PrComment>,
    pub auto_merge_enabled: bool,
    pub is_merge_queue: bool,
    pub merge_queue_base: bool,
    pub author: String,
    pub fetched_at: String,
}

/// Something about a PR that changed since the last poll.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PrEvent {
    ChecksFailed {
        head_sha: String,
        checks: Vec<PrCheck>,
    },
    ChecksPassed {
        head_sha: String,
    },
    Conflict {
        head_sha: String,
    },
    Comments {
        comments: Vec<PrComment>,
    },
    Merged,
    Closed,
}
