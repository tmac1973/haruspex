//! The coding tools' background processes live in `haruspex-services`
//! (`command_run::background`), so the server runs them too. The app keeps
//! its Tauri commands.

pub use haruspex_services::command_run::background::*;

#[tauri::command]
pub async fn code_bg_start(
    state: tauri::State<'_, CodeBgManager>,
    owner: String,
    cwd: String,
    wsl_distro: Option<String>,
    command: String,
    memory_limit_percent: Option<u8>,
    log_cap_mb: Option<u32>,
) -> Result<BgStarted, String> {
    match log_cap_bytes(log_cap_mb) {
        Some(cap) => {
            state
                .start_with_log_cap(owner, cwd, wsl_distro, command, memory_limit_percent, cap)
                .await
        }
        None => {
            state
                .start(owner, cwd, wsl_distro, command, memory_limit_percent)
                .await
        }
    }
}

#[tauri::command]
pub fn code_bg_status(
    state: tauri::State<'_, CodeBgManager>,
    owner: Option<String>,
) -> Vec<BgProcess> {
    state.status(owner.as_deref())
}

#[tauri::command]
pub fn code_bg_tail(
    state: tauri::State<'_, CodeBgManager>,
    id: String,
    bytes: Option<u64>,
) -> Result<String, String> {
    state.tail(&id, bytes)
}

#[tauri::command]
pub async fn code_bg_stop(
    state: tauri::State<'_, CodeBgManager>,
    id: String,
) -> Result<(), String> {
    state.stop(&id).await
}

/// Stop everything a session started; for when it closes or is deleted.
#[tauri::command]
pub async fn code_bg_stop_owner(
    state: tauri::State<'_, CodeBgManager>,
    owner: String,
) -> Result<u32, String> {
    Ok(state.stop_owner(&owner).await as u32)
}
