//! Backend commands for the Code tab: one-shot host command execution
//! (`run_command_capture` / `run_command_cancel`) plus gitignore-aware
//! content search (`code_grep`) and file globbing (`code_glob`), which live
//! in [`search`].
//!
//! These run **on the host** as the app user — there is no sandbox. They back
//! a deliberately lean Code-mode toolset; the heavy lifting (risk gating,
//! output truncation, approval) lives in the TS tool wrappers. Everything here
//! returns locations/exit-codes, never whole file bodies, to keep model
//! context small.

pub mod background;
pub mod checkout;
pub mod checkpoints;
pub mod claims;
pub mod core_write_host;
pub mod folders;
pub mod git;
pub mod github_pr;
pub mod job_worktree;
pub mod origin;
pub mod rank;
pub mod search;
pub mod subtask_git;
pub mod wsl;

pub use haruspex_services::command_run::*;

/// Run `command` once in a fresh shell rooted at `cwd` (see
/// `haruspex_services::command_run`).
#[tauri::command]
pub async fn run_command_capture(
    command: String,
    cwd: String,
    timeout_secs: Option<u64>,
    command_id: String,
    shell: Option<crate::shell::kind::ShellSelection>,
    memory_limit_percent: Option<u8>,
    sandbox: Option<crate::command_sandbox::CommandSandbox>,
) -> Result<RunCommandResult, String> {
    haruspex_services::command_run::run_command_capture(
        command,
        cwd,
        timeout_secs,
        command_id,
        shell,
        memory_limit_percent,
        sandbox,
    )
    .await
}

/// Kill a running `run_command_capture` by its `command_id`.
#[tauri::command]
pub async fn run_command_cancel(command_id: String) -> Result<(), String> {
    haruspex_services::command_run::run_command_cancel(command_id).await
}

/// The PowerShell a Code session in a Windows folder runs its commands in.
#[tauri::command]
pub async fn code_powershell(use_store: bool) -> Option<crate::shell::catalog::AgentPowershell> {
    haruspex_services::command_run::code_powershell(use_store).await
}

/// The app's own folders, for [`protected_targets`].
pub fn app_own_dirs(app: &tauri::AppHandle) -> Vec<OwnDir> {
    use tauri::Manager;
    let p = app.path();
    vec![
        OwnDir {
            path: p.app_data_dir().ok(),
            label: "data directory",
            only_if_ours: false,
        },
        OwnDir {
            path: p.app_config_dir().ok(),
            label: "settings directory",
            only_if_ours: false,
        },
        OwnDir {
            path: p.app_cache_dir().ok(),
            label: "cache directory",
            only_if_ours: false,
        },
        OwnDir {
            path: p.app_log_dir().ok(),
            label: "log directory",
            only_if_ours: false,
        },
        OwnDir {
            path: p.resource_dir().ok(),
            label: "install directory",
            only_if_ours: true,
        },
    ]
}

/// Haruspex's own directories and local services. The frontend's boundary
/// check (`src/lib/shell/boundary.ts`) refuses an unattended command that
/// names one of them.
#[tauri::command]
pub fn app_protected_targets(
    app: tauri::AppHandle,
    extra_ports: Vec<ProtectedPort>,
) -> ProtectedTargets {
    use tauri::Manager;
    protected_targets(app_own_dirs(&app), app.path().home_dir().ok(), extra_ports)
}

#[tauri::command]
pub async fn code_write_overflow(content: String) -> Result<String, String> {
    let nanos = crate::time_util::now_nanos();
    let path = std::env::temp_dir().join(format!("haruspex-run-output-{nanos}.txt"));
    tokio::fs::write(&path, content)
        .await
        .map_err(|e| format!("Failed to write overflow file: {e}"))?;
    Ok(path.to_string_lossy().into_owned())
}
