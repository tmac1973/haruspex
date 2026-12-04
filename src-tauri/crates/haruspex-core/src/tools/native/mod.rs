//! Built-in native Rust tool adapters registered in [`crate::tools::ToolRegistry`].

pub mod code_search;
pub mod docs;
pub mod email;
pub mod feedback;
pub mod fs;
pub mod fs_extra;
pub mod interaction;
pub mod media_gen;
pub mod memory;
pub mod notebooks;
pub mod python;
pub mod python_proxy;
pub mod skills;
pub mod web;

use std::path::PathBuf;
use std::sync::Arc;

use crate::secrets::{MemorySecretStore, SecretStore};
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
    let runner = Arc::new(UvPythonSandboxRunner::new(
        PythonSandboxConfig::for_data_dir(&default_dir),
    ));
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
        Arc::new(MemorySecretStore::default()),
    )
}

/// Build a [`ToolRegistry`] with all core services plus `data_dir` and `secrets`
/// for headless media generation and `haruspex_feedback`.
pub fn default_tool_registry_full(
    python: Arc<dyn PythonSandboxRunner>,
    web_research: Arc<dyn WebResearchService>,
    email: Arc<dyn EmailService>,
    data_dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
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
    reg.register_native(Arc::new(email::EmailReadFullTool::new(email.clone())));
    reg.register_native(Arc::new(email::EmailSummarizeMessageTool::new(email)));
    reg.register_native(Arc::new(email::EmailComposeTool));
    reg.register_native(Arc::new(fs::FsReadTextTool));
    reg.register_native(Arc::new(fs::FsWriteTextTool));
    reg.register_native(Arc::new(fs::FsEditTextTool));
    reg.register_native(Arc::new(fs::FsListDirTool));
    reg.register_native(Arc::new(fs_extra::FsDeleteTool));
    reg.register_native(Arc::new(fs_extra::FsMoveTool));
    reg.register_native(Arc::new(fs_extra::FsDownloadUrlTool));
    reg.register_native(Arc::new(fs_extra::FsReadImageTool));
    reg.register_native(Arc::new(code_search::CodeGrepTool));
    reg.register_native(Arc::new(code_search::CodeGlobTool));
    reg.register_native(Arc::new(code_search::SearchCodeTool));
    reg.register_native(Arc::new(interaction::AskUserQuestionTool));
    reg.register_native(Arc::new(interaction::CaptureScreenTool));
    reg.register_native(Arc::new(interaction::ShellRunCommandTool));
    reg.register_native(Arc::new(interaction::ShowPreviewTool));
    reg.register_native(Arc::new(interaction::OpenInEditorTool));
    reg.register_native(Arc::new(interaction::OpenInShellTool));
    reg.register_native(Arc::new(interaction::ProposeJobTool));
    reg.register_native(Arc::new(memory::RememberThisTool));
    reg.register_native(Arc::new(skills::LoadSkillTool::new(data_dir.clone())));
    reg.register_native(Arc::new(skills::ReadSkillFileTool::new(data_dir.clone())));
    reg.register_native(Arc::new(skills::CreateSkillTool::new(data_dir.clone())));
    reg.register_native(Arc::new(skills::UpdateSkillTool::new(data_dir.clone())));
    reg.register_native(Arc::new(skills::WriteAgentsMdTool));
    reg.register_native(Arc::new(python::RunPythonTool::new(python.clone())));
    reg.register_native(Arc::new(python::ResetPythonTool::new(python.clone())));
    reg.register_native(Arc::new(python::InstallPackageTool::new(python)));
    reg.register_native(Arc::new(notebooks::NotebookListTool));
    reg.register_native(Arc::new(notebooks::NotebookReadTool));
    reg.register_native(Arc::new(notebooks::NotebookSearchTool));
    reg.register_native(Arc::new(notebooks::NotebookCreateTool));
    reg.register_native(Arc::new(notebooks::NotebookAddCardTool));
    reg.register_native(Arc::new(notebooks::NotebookEditCardTool));
    reg.register_native(Arc::new(notebooks::NotebookDeleteCardTool));
    reg.register_native(Arc::new(notebooks::NotebookMoveCardTool));
    reg.register_native(Arc::new(notebooks::NotebookTableRowsTool));
    reg.register_native(Arc::new(notebooks::NotebookTableColumnsTool));
    for tool in media_gen::build_media_gen_tools(data_dir, secrets) {
        reg.register_native(tool);
    }
    register_default_external_schemas(&mut reg);
    reg
}
