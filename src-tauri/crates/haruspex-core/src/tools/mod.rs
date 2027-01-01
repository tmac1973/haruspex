//! Tool registry, pluggable delegates, and native Rust tool adapters.

pub mod check3d_history;
pub mod created_files;
pub mod delegates;
pub mod deploy;
pub mod file_conflict;
pub mod lean;
pub mod mcp;
pub mod native;
pub mod reach;
pub mod registry;
pub mod settings_gates;
pub mod turn_skills;

pub use crate::events::StepTask;
pub use delegates::{
    ApprovalDecision, ApprovalRequest, CheckpointDecision, CheckpointRequest, ExternalToolDelegate,
    FileConflictDecision, FileConflictRequest, HeadlessInteractionDelegate, InteractionDelegate,
    ModelImage, NoopScreenCaptureService, QuestionImage, QuestionOptionDetail, ReviewEditorRequest,
    ReviewEditorResponse, ScreenCaptureResult, ScreenCaptureService, ToolOutput,
    UserQuestionRequest, EXTERNAL_TOOL_NAMES, IMAGE_ATTACHED_NOTE, IMAGE_OMITTED_NOTE,
    MEDIA_GEN_TOOL_NAMES,
};
pub use registry::{
    default_external_schema, register_default_external_schemas, BackgroundStarted, CommandHost,
    CommandOutcome, CommandSandbox, HostToolBridge, McpToolBridge, NativeTool, SandboxProbe,
    ShellPtyExecutor, ToolDefinition, ToolExecContext, ToolFunctionDef, ToolMeta, ToolModeProfile,
    ToolPolicy, ToolRegistry, CODE_HELPER_FAMILY,
};
pub use tokio_util::sync::CancellationToken;
