//! Built-in native Rust tool adapters registered in [`crate::tools::ToolRegistry`].

pub mod code_search;
pub mod docs;
pub mod fs;
pub mod interaction;

use std::sync::Arc;

use crate::tools::registry::{register_default_external_schemas, ToolRegistry};

/// Build a [`ToolRegistry`] populated with all built-in native Rust tools and
/// standard external WebView-hosted tool schemas.
pub fn default_tool_registry() -> ToolRegistry {
    let mut reg = ToolRegistry::new();
    reg.register_native(Arc::new(docs::HaruspexDocsTool));
    reg.register_native(Arc::new(fs::FsReadTextTool));
    reg.register_native(Arc::new(fs::FsWriteTextTool));
    reg.register_native(Arc::new(fs::FsEditTextTool));
    reg.register_native(Arc::new(fs::FsListDirTool));
    reg.register_native(Arc::new(code_search::CodeGrepTool));
    reg.register_native(Arc::new(code_search::CodeGlobTool));
    reg.register_native(Arc::new(interaction::AskUserQuestionTool));
    reg.register_native(Arc::new(interaction::CaptureScreenTool));
    reg.register_native(Arc::new(interaction::ShellRunCommandTool));
    register_default_external_schemas(&mut reg);
    reg
}
