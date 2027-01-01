//! Pluggable delegates for host-provided capabilities:
//! - [`ExternalToolDelegate`]: tools that run in the Desktop WebView (the office
//!   document builders, and whatever a Desktop turn declares through
//!   [`ExternalToolDelegate::hosted_definitions`]).
//! - [`InteractionDelegate`]: per-turn interactive prompts, approvals, previews,
//!   review editors, file-conflict resolution, and job proposals.
//! - [`ScreenCaptureService`]: OS/window-dependent screen capture injected by
//!   the desktop host (or a headless stub in tests/daemons).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// The office document builders: JavaScript that runs in the Desktop WebView.
/// Any turn may use them while a WebView is attached, so their schemas are
/// registered in Rust (`register_default_external_schemas`). `build_*` are
/// retired names the WebView still routes to them.
///
/// Every other WebView tool is declared per turn by the Desktop driver that
/// starts the turn ([`ExternalToolDelegate::hosted_definitions`]): its schema,
/// and whether the turn is offered it, come from the WebView's own registry.
pub const EXTERNAL_TOOL_NAMES: &[&str] = &[
    "fs_write_document",
    "fs_write_spreadsheet",
    "fs_write_slides",
    "build_pptx",
    "build_docx",
    "build_odt",
];

/// The media tools the Desktop WebView answers: the eight that generate, which
/// run nowhere else, and `save_generated`, which core runs itself when no
/// window is attached.
pub const MEDIA_GEN_TOOL_NAMES: &[&str] = &[
    "generate_image",
    "edit_image",
    "upscale_image",
    "generate_music",
    "edit_music",
    "generate_speech",
    "generate_video",
    "upscale_video",
    "save_generated",
];

/// Outcome of executing a tool (either native Rust or external delegate).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolOutput {
    pub content: String,
    #[serde(default)]
    pub is_error: bool,
    /// Image data URLs or cache URLs shown to the user on the tool's step
    /// (plots, generated pictures, a thumbnail). The model does not see these.
    #[serde(default)]
    pub images: Vec<String>,
    /// Pictures the tool hands the model to look at (a camera frame, a
    /// rendered page, a terminal capture). A vision model gets them as one
    /// `user` message after the round's tool results; see
    /// `agent::tool_images`.
    #[serde(default)]
    pub model_images: Vec<ModelImage>,
    /// Optional hero/fetched image URLs from web reads, eligible for markdown rendering without `image_search`.
    #[serde(default)]
    pub fetched_image_urls: Vec<String>,
    /// True when a web search or page read failed through no fault of the
    /// model (rate limit, 403, paywall), so stuckness ignores it. See
    /// [`ToolOutput::web_err`].
    #[serde(default)]
    pub is_blocked_web_read: bool,
    /// A longer text the turn keeps for `recall_result`, with its label: a
    /// subtask's whole report when `content` holds a cut one. The loop stores
    /// it and puts the archive id in place of [`RECALL_ID_SLOT`] in `content`.
    #[serde(skip)]
    pub keep_whole: Option<Box<(String, String)>>,
    /// A background task the call started, shown on its step as a card
    /// that follows it (the window's `{ kind: 'task' }` artifact).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<Box<crate::events::StepTask>>,
}

/// Where a result that keeps its whole text names the id that reads it back.
pub const RECALL_ID_SLOT: &str = "{recall_id}";

/// What a tool's result says where a picture it returned goes to the model.
/// The window's hosted tools write the same words (`agent/tools/mcp.ts`).
pub const IMAGE_ATTACHED_NOTE: &str = "[image attached: it follows the tool results]";

/// What that line becomes when the turn's model can't read images.
pub const IMAGE_OMITTED_NOTE: &str = "[image omitted: this model can't read images]";

/// One picture a tool hands the model, with the name it is listed under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelImage {
    /// What the picture is: a file path, a camera's name, "terminal".
    pub label: String,
    pub data_url: String,
}

impl ToolOutput {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            images: Vec::new(),
            model_images: Vec::new(),
            fetched_image_urls: Vec::new(),
            is_blocked_web_read: false,
            keep_whole: None,
            task: None,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            content: message.into(),
            is_error: true,
            images: Vec::new(),
            model_images: Vec::new(),
            fetched_image_urls: Vec::new(),
            is_blocked_web_read: false,
            keep_whole: None,
            task: None,
        }
    }

    /// A web search or page read the other end refused or failed. It shows as
    /// an error, but doesn't count toward the streak that stops a turn: the
    /// model did nothing wrong, and may well find another source.
    pub fn web_err(message: impl Into<String>) -> Self {
        Self {
            is_blocked_web_read: true,
            ..Self::err(message)
        }
    }

    /// A result whose picture both the user (on the step) and the model see:
    /// what a tool that looks at something returns.
    pub fn with_picture(
        content: impl Into<String>,
        label: impl Into<String>,
        data_url: impl Into<String>,
    ) -> Self {
        let data_url = data_url.into();
        Self {
            images: vec![data_url.clone()],
            model_images: vec![ModelImage {
                label: label.into(),
                data_url,
            }],
            ..Self::ok(content)
        }
    }
}

/// Pluggable delegate for tools that run outside Rust, in the Desktop WebView.
#[async_trait]
pub trait ExternalToolDelegate: Send + Sync {
    /// Returns true if this delegate handles `tool_name`.
    fn supports(&self, tool_name: &str) -> bool;

    /// The tools this delegate hosts for the one turn it is bound to, beyond
    /// the registry's own. They are offered to the model as given and run
    /// through [`ExternalToolDelegate::execute`]. Empty for a delegate that is
    /// not bound to a turn, so a remote or unattended turn is offered none.
    fn hosted_definitions(&self) -> Vec<crate::tools::ToolDefinition> {
        Vec::new()
    }

    /// Whether `tool_name` is one of [`ExternalToolDelegate::hosted_definitions`].
    /// A hosted tool runs here even when the registry has one of that name.
    fn hosts(&self, tool_name: &str) -> bool {
        self.hosted_definitions()
            .iter()
            .any(|d| d.function.name == tool_name)
    }

    /// Execute `tool_name` with JSON `args` for `session_id`.
    async fn execute(
        &self,
        session_id: &str,
        tool_name: &str,
        args: Value,
        cancel: CancellationToken,
    ) -> Result<ToolOutput, String>;
}

/// Structured user question payload for `ask_user_question`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UserQuestionRequest {
    pub session_id: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub multi_select: bool,
    /// What the window shows under an option's label, by label: a
    /// description, and which one is the suggested choice. An option with no
    /// entry here shows its label alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_details: Vec<QuestionOptionDetail>,
    /// A picture the question is about, shown above it. Some questions
    /// cannot be answered from words ("approve this style").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<QuestionImage>,
    /// Longer markdown shown under the question (a model's open problems),
    /// for what one short sentence cannot hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Who asks, when it isn't Haruspex: an MCP server's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// The button that turns the question down and lets the turn go on. Its
    /// answer is this label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decline: Option<String>,
}

/// One option's description and mark (`UserQuestionOption`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOptionDetail {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
}

/// A picture in the image cache, by hash, with what the window needs to
/// show it (`registerLocalImage`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionImage {
    pub hash: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

/// Structured approval request (e.g. shell command, email send, destructive action).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub session_id: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    /// This once. Also what a client that doesn't say for how long sends.
    Approved,
    /// For the rest of the chat: "Allow for this chat" on the Python prompt.
    ApprovedForChat,
    Denied {
        reason: Option<String>,
    },
    TimedOut,
}

/// Request to open an interactive review editor (e.g. email draft, document diff).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewEditorRequest {
    pub session_id: String,
    pub kind: String,
    pub payload: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReviewEditorResponse {
    pub accepted: bool,
    pub payload: Value,
}

/// Request to resolve a file conflict before overwriting.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileConflictRequest {
    pub session_id: String,
    pub path: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileConflictDecision {
    Overwrite,
    KeepExisting,
    /// Leave the file and write beside it, under a name core picks.
    KeepBoth,
}

/// Interactive checkpoint request when the agent loop hits a step limit or stuckness.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRequest {
    pub session_id: String,
    /// Says whose turn it is too: a chat's and a Code session's ids look alike.
    pub turn_id: String,
    /// `"step_limit"` or `"stuck"`.
    pub kind: String,
    pub steps_taken: u32,
    pub step_budget: Option<u32>,
    pub step_increment: Option<u32>,
    pub reason: Option<String>,
    pub detail: Option<String>,
}

/// User decision at an interactive loop checkpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CheckpointDecision {
    Continue {
        #[serde(default, alias = "extraSteps")]
        extra_steps: Option<u32>,
        #[serde(default)]
        steering: Option<String>,
        /// Pictures the user sent with it, as data URLs.
        #[serde(default)]
        images: Vec<String>,
    },
    Unlimited {
        #[serde(default)]
        steering: Option<String>,
        #[serde(default)]
        images: Vec<String>,
    },
    WrapUp,
}

/// Per-turn interactive delegate. Every turn entrypoint receives its own
/// `Arc<dyn InteractionDelegate>` so concurrent Desktop turns, unattended jobs,
/// and Owner/Guest web turns never hijack one another.
#[async_trait]
pub trait InteractionDelegate: Send + Sync {
    /// Whether a person can answer `ask_user`. A job that cannot work without
    /// answers reads this to fail before it starts, not partway through.
    fn can_ask(&self) -> bool {
        true
    }

    /// Whether someone can answer a prompt from `session_id` now: a window
    /// that asks may have been closed to the tray.
    fn can_answer(&self, _session_id: &str) -> bool {
        self.can_ask()
    }

    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String>;

    async fn request_approval(
        &self,
        req: ApprovalRequest,
        cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String>;

    async fn request_checkpoint(
        &self,
        _req: CheckpointRequest,
        _cancel: CancellationToken,
    ) -> Result<CheckpointDecision, String> {
        Ok(CheckpointDecision::WrapUp)
    }

    /// Whether [`Self::open_review_editor`] can open files of the working
    /// folder in an editor (`kind: "workdir_files"`): the desktop window can.
    fn can_edit_files(&self) -> bool {
        false
    }

    /// Show the user something to read, change, and accept or refuse. An
    /// error when nobody can be shown it: a refusal is the user's own.
    async fn open_review_editor(
        &self,
        _req: ReviewEditorRequest,
        _cancel: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        Err("there is nowhere to show it for review here".into())
    }

    async fn resolve_file_conflict(
        &self,
        _req: FileConflictRequest,
        _cancel: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        Ok(FileConflictDecision::KeepExisting)
    }
}

/// Default non-interactive delegate used by unattended background jobs and headless tests.
#[derive(Clone, Debug, Default)]
pub struct HeadlessInteractionDelegate;

#[async_trait]
impl InteractionDelegate for HeadlessInteractionDelegate {
    fn can_ask(&self) -> bool {
        false
    }

    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _cancel: CancellationToken,
    ) -> Result<String, String> {
        Err(format!(
            "Interactive user question '{}' is unavailable in headless mode",
            req.question
        ))
    }

    async fn request_approval(
        &self,
        _req: ApprovalRequest,
        _cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Denied {
            reason: Some("Approval unavailable in headless mode".into()),
        })
    }
}

/// Captured screen frame returned by [`ScreenCaptureService`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScreenCaptureResult {
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    pub description: String,
}

/// OS/window-dependent screen capture capability injected by the host.
#[async_trait]
pub trait ScreenCaptureService: Send + Sync {
    async fn capture_screen(&self, target: Option<&str>) -> Result<ScreenCaptureResult, String>;
}

/// Stub screen capture service for headless daemons and unit tests.
#[derive(Clone, Debug, Default)]
pub struct NoopScreenCaptureService;

#[async_trait]
impl ScreenCaptureService for NoopScreenCaptureService {
    async fn capture_screen(&self, _target: Option<&str>) -> Result<ScreenCaptureResult, String> {
        Err("Screen capture is unavailable in headless mode".into())
    }
}
