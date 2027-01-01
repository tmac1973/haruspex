//! Typed domain events emitted by `haruspex-core` onto the unified [`super::EventBus`].

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::SettingsSection;

/// Every event published onto [`super::EventBus`], serialized with a `"type"` tag.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum CoreEvent {
    /// Assistant content token delta streamed during a turn.
    TokenDelta {
        session_id: String,
        turn_id: String,
        delta: String,
        provisional: bool,
    },
    /// Assistant reasoning / thinking delta streamed during a turn.
    ReasoningDelta {
        session_id: String,
        turn_id: String,
        delta: String,
    },
    /// A new tool-calling round is starting within a turn.
    ToolRoundStart {
        session_id: String,
        turn_id: String,
        round: u32,
    },
    /// Tool execution lifecycle update (`running`, `progress`, `done`, `error`).
    ToolStep {
        session_id: String,
        turn_id: String,
        step_id: String,
        tool_name: String,
        status: String,
        #[ts(optional = nullable)]
        label: Option<String>,
        #[ts(optional = nullable)]
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable)]
        images: Option<Vec<String>>,
        /// What the step shows beyond its label: the memories a
        /// `memory_recall` step lists (`{"memories": [...]}`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable, type = "unknown")]
        args: Option<Value>,
        /// A background task the call started, which the step follows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable)]
        task: Option<StepTask>,
    },
    /// The turn took `count` steering messages into its next model call, in
    /// the order they were sent.
    SteeringTaken {
        session_id: String,
        turn_id: String,
        count: u32,
        /// The messages, as stored content: another page may have sent them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        messages: Option<Vec<String>>,
    },
    /// Loop recovery / self-check nudge notice.
    Nudge {
        session_id: String,
        turn_id: String,
        reason: String,
    },
    /// Interactive prompt (command approval, checkpoint, user question) waiting on a client.
    PromptRequest {
        session_id: String,
        prompt_id: String,
        kind: String,
        #[ts(type = "unknown")]
        payload: Value,
    },
    /// Interactive prompt resolved by a client.
    PromptResolved {
        session_id: String,
        prompt_id: String,
    },
    /// A turn completed (either normally or with a system stop reason).
    TurnComplete {
        session_id: String,
        turn_id: String,
        #[ts(optional = nullable)]
        stop_reason: Option<String>,
    },
    /// A `delegate` call's subtask changed: started, ended, or waits for a
    /// slot. `step_id` is the call's step in the parent turn; the subtask's
    /// own events carry `subtask.session`.
    SubtaskUpdate {
        session_id: String,
        turn_id: String,
        step_id: String,
        /// Boxed: the card is the largest of the events' payloads.
        subtask: Box<SubtaskCard>,
    },
    /// A turn failed with a scrubbed error message, or was cancelled.
    TurnError {
        session_id: String,
        turn_id: String,
        message: String,
        /// The turn was cancelled, by whoever, rather than failed. The
        /// message can't say so: it is worded several ways.
        cancelled: bool,
    },
    /// Token usage update reported by the inference backend.
    UsageUpdate {
        session_id: String,
        prompt_tokens: u32,
        completion_tokens: u32,
        total_tokens: u32,
        /// What the call cost in USD, when the server said (OpenRouter).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        cost: Option<f64>,
    },
    /// Context trimming or compaction occurred.
    ContextManaged {
        session_id: String,
        kind: String,
        detail: String,
    },
    /// Background job progress update.
    JobProgress {
        #[ts(type = "number")]
        job_id: i64,
        #[ts(type = "number")]
        run_id: i64,
        status: String,
        #[ts(optional = nullable)]
        detail: Option<String>,
        /// The running step's live checklist (the coding loop's items).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        checklist: Option<Vec<ChecklistEntry>>,
    },
    /// A notebook's cards changed outside the window (a core turn or job, or
    /// Remote control), so an open notebook reads them again.
    NotebookChanged {
        notebook_id: String,
        /// The cards added or changed; empty when that isn't known.
        card_ids: Vec<String>,
    },
    /// Core named a Code session after its first turn
    /// (`code::session_title`), so an open session and the list show it.
    CodeSessionRenamed { session_id: String, title: String },
    /// A turn runs in a Code session, for every page that has the session
    /// open to show it. `finished` is false when it starts, and true once it
    /// has ended and its messages are in the session's saved thread, for an
    /// open session to read again. A started one that no page sent (the turn
    /// that tells the session a watched background command has ended,
    /// `code::notice`) carries its opening message, for a page to follow the
    /// turn as its own.
    CodeSessionTurn {
        session_id: String,
        turn_id: String,
        finished: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        opening: Option<String>,
    },
    /// A Code session's pull request was read or changed: after each of the
    /// PR watcher's polls that reached it, even when nothing happened, and
    /// after a badge's switch. `error` is one sentence when GitHub couldn't
    /// be read. Its badge redraws from `row`.
    CodePrChanged {
        session_id: String,
        row: crate::db::CodeSessionPr,
        #[ts(optional = nullable)]
        error: Option<String>,
    },
    /// The PR watcher saw something happen on a Code session's pull request
    /// (merged, a check failed, a comment), for a notification.
    CodePrEvent {
        session_id: String,
        event: crate::db::types::PrEvent,
        row: crate::db::CodeSessionPr,
    },
    /// An App Toolchest app is being made for a project (`deploy_provision_start`):
    /// the operation moved to `step`, or its job moved on. How it ended is
    /// the call's own answer.
    DeployProgress {
        /// The operation's id, the caller's.
        id: String,
        app: String,
        step: DeployStep,
        /// What the server's job is doing, in its own word.
        #[ts(optional = nullable)]
        detail: Option<String>,
    },
    /// The user is publishing a project's app (`deploy_publish`), and the
    /// server's job moved on. How it ended is the call's own answer.
    DeployPublishing {
        /// The caller's id for it.
        id: String,
        app: String,
        /// What the job is doing, in the server's word.
        #[ts(optional = nullable)]
        step: Option<String>,
    },
    /// Core saved, rewrote or removed long-term memories (an extraction
    /// pass, or `remember_this`), so a shown count reads them again.
    MemoryChanged {},
    /// Local model download progress (replaces direct `AppHandle::emit("download-progress")`).
    DownloadProgress {
        id: String,
        #[ts(type = "number")]
        downloaded_bytes: u64,
        #[ts(type = "number")]
        total_bytes: u64,
        percent: f64,
        #[ts(optional = nullable)]
        file: Option<String>,
        /// Bytes a second, for the progress bar's speed.
        #[serde(default)]
        #[ts(type = "number")]
        speed_bps: u64,
        /// What is downloading ("Downloading model"), as the bar shows it.
        #[serde(default)]
        stage: String,
    },
    /// A background task (a clip, a picture, a song, a render) was created
    /// or changed in the desktop's registry, as a `BackgroundTask`, so a
    /// browser on Remote control can follow its card.
    TaskChanged {
        #[ts(type = "unknown")]
        task: Value,
    },
    /// What a server user may do changed: their open pages ask again.
    AccessChanged {},
    /// A settings section was updated in SQLite `app_settings`.
    SettingsChanged {
        section: String,
        /// Who changed it, so that they don't follow their own change:
        /// [`CoreEvent::BY_WINDOW`], or the id a browser page saved it with.
        /// None when Haruspex itself did, or a client that gave no id.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        by: Option<String>,
    },
    /// Interactive Shell PTY output bytes (base64-encoded), Owner-only.
    ShellOutput { session_id: String, base64: String },
    /// Interactive Shell PTY exited, Owner-only.
    ShellExit { session_id: String },
    /// Emitted to a lagging subscriber when events were dropped from the bounded ring.
    ResyncRequired {
        #[ts(type = "number")]
        last_seq: u64,
    },
}

/// The steps of making an app for a project, in order.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum DeployStep {
    /// Asking App Toolchest for the app.
    Create,
    /// Its job setting the app up.
    Wait,
    /// Getting git access.
    Connect,
    /// Cloning the app, or adding it to the project's repository as a remote.
    Repository,
    /// Remembering which app the project deploys to.
    Save,
}

/// What a Code subtask's card shows that its own events don't.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SubtaskCard {
    /// The `delegate` call's id, the parent step's.
    pub id: String,
    /// The session the subtask runs as (`<parent>#subtask-<id>`).
    pub session: String,
    pub label: String,
    pub task: String,
    /// `read`, or `write` for one working in its own copy.
    pub mode: String,
    /// `queued` (waiting for a slot), `running`, `approval` (a command of
    /// its waits for the user), `done`, `stopped` or `failed`.
    pub status: String,
    #[ts(optional = nullable)]
    pub report: Option<String>,
    #[ts(optional = nullable)]
    pub error: Option<String>,
    #[ts(type = "number | null")]
    pub started_at: Option<i64>,
    #[ts(type = "number | null")]
    pub ended_at: Option<i64>,
    /// What became of a writing subtask's changes, once it has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub apply: Option<SubtaskApplyCard>,
    /// It runs on after the turn that started it.
    #[serde(default)]
    pub background: bool,
    /// A background subtask's result once it has ended, for the notification
    /// turn that hands it to the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub notice: Option<String>,
    /// It runs on a model of its own (the 3D delegate's), whose calls bring
    /// their own cost: the session's prices are another model's.
    #[serde(default)]
    pub own_model: bool,
    /// A picture for the card: the 3D delegate's final render sheet, as a
    /// PNG data URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sheet: Option<String>,
}

/// What became of a writing subtask's changes.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub struct SubtaskApplyCard {
    /// `none` (it changed nothing), `applied`, `conflict` (they clash with the
    /// folder's; its copy is kept), `discarded` (it stopped or failed) or
    /// `kept` (they couldn't be applied; its copy is kept).
    pub status: String,
    /// The files its changes touch, relative to the repository.
    pub files: Vec<String>,
    /// Its kept copy of the project, for a conflict or `kept`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree: Option<String>,
    /// Git's account of a conflict, or why they weren't applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
}

/// The longest page id an event carries on.
const MAX_BY: usize = 64;

impl CoreEvent {
    /// The desktop's own windows, as who changed a setting
    /// ([`CoreEvent::SettingsChanged`]).
    pub const BY_WINDOW: &'static str = "window";

    /// What a browser changed in `section`, `by` the id its page gave. No page
    /// passes for the window, which would then miss the change.
    pub fn settings_changed_by_page(section: SettingsSection, by: Option<String>) -> Self {
        Self::SettingsChanged {
            section: section.as_str().to_string(),
            by: by.filter(|id| id.len() <= MAX_BY && id != Self::BY_WINDOW),
        }
    }
}

/// One line of a running step's live checklist.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct ChecklistEntry {
    pub label: String,
    /// `todo`, `running`, `done` or `blocked`.
    pub status: String,
    /// A short note after the label ("attempt 2/3").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
}

/// Envelope carrying a monotonically increasing sequence number alongside a [`CoreEvent`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct SequencedEvent {
    #[ts(type = "number")]
    pub seq: u64,
    pub event: CoreEvent,
    /// The server user whose work this is (a turn they started, a shell they
    /// opened), stamped by the bus handle it was published through
    /// ([`super::EventBus::for_user`]). None: the instance's own (models,
    /// server status, jobs), and everything on the desktop or a server with
    /// no users.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub user_id: Option<String>,
}

/// A background task a step shows, by its id in the task registry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct StepTask {
    pub task_id: String,
    pub label: String,
}
