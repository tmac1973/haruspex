//! Tool registry, pluggable delegates, and native Rust tool adapters.

pub mod delegates;
pub mod native;
pub mod registry;

pub use delegates::{
    ApprovalDecision, ApprovalRequest, ExternalToolDelegate, FileConflictDecision,
    FileConflictRequest, HeadlessInteractionDelegate, InteractionDelegate, JobProposalRequest,
    NoopScreenCaptureService, PreviewRequest, ReviewEditorRequest, ReviewEditorResponse,
    ScreenCaptureResult, ScreenCaptureService, ToolOutput, UserQuestionRequest,
    EXTERNAL_TOOL_NAMES,
};
pub use registry::{
    register_default_external_schemas, McpToolBridge, NativeTool, ToolDefinition, ToolExecContext,
    ToolFunctionDef, ToolMeta, ToolModeProfile, ToolPolicy, ToolRegistry,
};
