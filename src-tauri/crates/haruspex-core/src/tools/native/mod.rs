//! Built-in native Rust tool adapters registered in [`crate::tools::ToolRegistry`].

pub mod boundary;
pub mod camera;
pub mod code_search;
pub mod deploy_push;
pub mod docs;
pub mod draw_texture;
pub mod email;
pub mod feedback;
pub mod fs;
pub mod fs_extra;
pub mod interaction;
pub mod job_scope;
pub mod make_asset;
pub mod media_gen;
pub mod memory;
pub mod model_3d_gen;
pub mod notebooks;
pub mod python;
pub mod python_proxy;
pub mod skill_copy;
pub mod skills;
pub mod todo;
pub mod web;

use std::path::PathBuf;
use std::sync::Arc;

use crate::tools::native::email::{EmailService, NoopEmailService};
use crate::tools::native::python::{
    PythonSandboxConfig, PythonSandboxRunner, UvPythonSandboxRunner,
};
use crate::tools::native::web::{NoopWebResearchService, WebResearchService};
use crate::tools::registry::{register_default_external_schemas, ToolRegistry};

/// Build a [`ToolRegistry`] populated with all built-in native Rust tools
/// (including host-side sandboxed `run_python` and `web_search`/`fetch_url`)
/// and Desktop-only external tool schemas.
pub fn default_tool_registry() -> ToolRegistry {
    let default_dir = std::env::temp_dir().join("haruspex-python");
    let runner = Arc::new(UvPythonSandboxRunner::new(PythonSandboxConfig::in_dir(
        &default_dir,
    )));
    default_tool_registry_with_services(
        runner,
        Arc::new(NoopWebResearchService),
        Arc::new(NoopEmailService),
    )
}

/// Build a [`ToolRegistry`] with an explicitly configured [`PythonSandboxRunner`].
pub fn default_tool_registry_with_python(python: Arc<dyn PythonSandboxRunner>) -> ToolRegistry {
    default_tool_registry_with_services(
        python,
        Arc::new(NoopWebResearchService),
        Arc::new(NoopEmailService),
    )
}

/// Build a [`ToolRegistry`] with explicitly configured Python, web-research, and email services.
pub fn default_tool_registry_with_services(
    python: Arc<dyn PythonSandboxRunner>,
    web_research: Arc<dyn WebResearchService>,
    email: Arc<dyn EmailService>,
) -> ToolRegistry {
    default_tool_registry_full(
        python,
        web_research,
        email,
        std::env::temp_dir().join("haruspex-data"),
    )
}

/// Build a [`ToolRegistry`] with all core services, and `data_dir` for the
/// tools that keep files there (`haruspex_feedback`, skills, `save_generated`).
pub fn default_tool_registry_full(
    python: Arc<dyn PythonSandboxRunner>,
    web_research: Arc<dyn WebResearchService>,
    email: Arc<dyn EmailService>,
    data_dir: PathBuf,
) -> ToolRegistry {
    let mut reg = ToolRegistry::new();
    reg.register_native(Arc::new(docs::HaruspexDocsTool));
    reg.register_native(Arc::new(feedback::HaruspexFeedbackTool::new(
        data_dir.clone(),
    )));
    reg.register_native(Arc::new(web::WebSearchTool::new(web_research.clone())));
    reg.register_native(Arc::new(web::FetchUrlTool::new(web_research.clone())));
    reg.register_native(Arc::new(web::ResearchUrlTool::new(web_research.clone())));
    reg.register_native(Arc::new(web::ImageSearchTool::new(web_research.clone())));
    reg.register_native(Arc::new(web::FetchUrlImagesTool::new(web_research)));
    reg.register_native(Arc::new(email::EmailListRecentTool::new(email.clone())));
    reg.register_native(Arc::new(email::EmailReadTool::new(email.clone())));
    reg.register_native(Arc::new(email::EmailReadFullTool::new(email)));
    reg.register_native(Arc::new(fs::FsReadTextTool));
    let python_linter = reg.python_linter_slot();
    reg.register_native(Arc::new(fs::FsWriteTextTool::new(python_linter.clone())));
    reg.register_native(Arc::new(fs::FsEditTextTool::new(python_linter.clone())));
    reg.register_native(Arc::new(fs::FsListDirTool));
    reg.register_native(Arc::new(fs_extra::FsDeleteTool));
    reg.register_native(Arc::new(fs_extra::FsMoveTool));
    reg.register_native(Arc::new(fs_extra::FsReadImageTool));
    reg.register_native(Arc::new(draw_texture::DrawTextureTool));
    reg.register_native(Arc::new(deploy_push::DeployPushTool));
    reg.register_native(Arc::new(todo::TodoWriteTool));
    reg.register_native(Arc::new(code_search::CodeGrepTool));
    reg.register_native(Arc::new(code_search::CodeGlobTool));
    reg.register_native(Arc::new(code_search::SearchCodeTool));
    reg.register_native(Arc::new(interaction::AskUserQuestionTool));
    reg.register_native(Arc::new(interaction::CaptureScreenTool));
    reg.register_native(Arc::new(interaction::ShellRunCommandTool));
    let memory_embedder = reg.memory_embedder_slot();
    reg.register_native(Arc::new(memory::RememberThisTool::new(memory_embedder)));
    reg.register_native(Arc::new(skills::LoadSkillTool::new()));
    reg.register_native(Arc::new(skills::ReadSkillFileTool::new()));
    reg.register_native(Arc::new(skill_copy::CopySkillFilesTool));
    reg.register_native(Arc::new(skills::CreateSkillTool::new()));
    reg.register_native(Arc::new(skills::UpdateSkillTool::new()));
    reg.register_native(Arc::new(skills::WriteAgentsMdTool));
    reg.register_native(Arc::new(python::RunPythonTool::new(
        python.clone(),
        python_linter,
    )));
    reg.register_native(Arc::new(python::ResetPythonTool::new(python.clone())));
    let notebook_python = python.clone();
    reg.register_native(Arc::new(python::InstallPackageTool::new(python)));
    reg.register_native(Arc::new(camera::CameraLogTool));
    reg.register_native(Arc::new(notebooks::NotebookListTool));
    reg.register_native(Arc::new(notebooks::NotebookReadTool));
    reg.register_native(Arc::new(notebooks::NotebookSearchTool::new(
        reg.memory_embedder_slot(),
    )));
    reg.register_native(Arc::new(notebooks::NotebookCreateTool));
    reg.register_native(Arc::new(notebooks::NotebookAddCardTool::new(
        notebook_python.clone(),
    )));
    reg.register_native(Arc::new(notebooks::NotebookEditCardTool::new(
        notebook_python,
    )));
    reg.register_native(Arc::new(notebooks::NotebookDeleteCardTool));
    reg.register_native(Arc::new(notebooks::NotebookMoveCardTool));
    reg.register_native(Arc::new(notebooks::NotebookTableRowsTool));
    reg.register_native(Arc::new(notebooks::NotebookTableColumnsTool));
    media_gen::register_media_tools(&mut reg, data_dir);
    register_default_external_schemas(&mut reg);
    reg
}
