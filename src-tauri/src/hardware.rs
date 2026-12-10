//! `haruspex_services::hardware`, with its Tauri command.

pub use haruspex_services::hardware::*;

#[tauri::command]
pub async fn hardware_detect(app: tauri::AppHandle) -> HardwareInfo {
    detect(&crate::sidecar_util::sidecar_host(&app)).await
}
