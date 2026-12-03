//! Built-in native Rust tool adapters registered in [`crate::tools::ToolRegistry`].

pub mod code_search;
pub mod docs;
pub mod fs;
pub mod interaction;
pub mod python;

use std::sync::Arc;

use crate::tools::native::python::{
    PythonSandboxConfig, PythonSandboxRunner, UvPythonSandboxRunner,
};
use crate::tools::registry::{register_default_external_schemas, ToolRegistry};

/// Build a [`ToolRegistry`] populated with all built-in native Rust tools
/// (including host-side sandboxed `run_python`) and Desktop-only external tool schemas.
pub fn default_tool_registry() -> ToolRegistry {
    let default_dir = std::env::temp_dir().join("haruspex-python");
    let runner = Arc::new(UvPythonSandboxRunner::new(
        PythonSandboxConfig::for_data_dir(&default_dir),
    ));
    default_tool_registry_with_python(runner)
}

/// Build a [`ToolRegistry`] with an explicitly configured [`PythonSandboxRunner`].
pub fn default_tool_registry_with_python(python: Arc<dyn PythonSandboxRunner>) -> ToolRegistry {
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
    reg.register_native(Arc::new(python::RunPythonTool::new(python.clone())));
    reg.register_native(Arc::new(python::ResetPythonTool::new(python)));
    register_default_external_schemas(&mut reg);
    reg
}
