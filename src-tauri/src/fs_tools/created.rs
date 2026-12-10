//! `haruspex_services::fs_tools::created`, with its Tauri commands.

pub use haruspex_services::fs_tools::created::*;

#[tauri::command]
pub fn fs_created_status(
    state: tauri::State<'_, CreatedFiles>,
    workdir: String,
    rel_path: String,
    scope: String,
) -> Result<String, String> {
    haruspex_services::fs_tools::created::fs_created_status(&state, workdir, rel_path, scope)
}

#[tauri::command]
pub fn fs_created_note(
    state: tauri::State<'_, CreatedFiles>,
    workdir: String,
    rel_path: String,
    scope: String,
) -> Result<(), String> {
    haruspex_services::fs_tools::created::fs_created_note(&state, workdir, rel_path, scope)
}

#[tauri::command]
pub fn fs_created_delete(
    state: tauri::State<'_, CreatedFiles>,
    workdir: String,
    rel_path: String,
    scope: String,
) -> Result<Option<String>, String> {
    haruspex_services::fs_tools::created::fs_created_delete(&state, workdir, rel_path, scope)
}

#[tauri::command]
pub fn fs_created_move(
    state: tauri::State<'_, CreatedFiles>,
    workdir: String,
    from: String,
    to: String,
    scope: String,
) -> Result<(), String> {
    haruspex_services::fs_tools::created::fs_created_move(&state, workdir, from, to, scope)
}
