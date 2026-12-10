//! `haruspex_services::fs_tools::scratch`, with its Tauri commands.

pub use haruspex_services::fs_tools::scratch::*;

#[tauri::command]
pub fn agent_scratch_root() -> Option<String> {
    haruspex_services::fs_tools::scratch::agent_scratch_root()
}
