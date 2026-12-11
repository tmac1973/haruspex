pub use haruspex_services::code::subtask_git::*;

use super::git::Place;

/// A worktree for a writing subtask of `session_id`, made from a snapshot of
/// `folder` as it is now, with the folder's ignored dependency folders linked
/// in. `wsl_distro`: the git inside that distro, on a Linux `folder`.
#[tauri::command]
pub async fn code_subtask_worktree_create(
    folder: String,
    session_id: String,
    wsl_distro: Option<String>,
) -> Result<SubtaskWorktree, String> {
    create_in(&Place::new(wsl_distro), &folder, &session_id).await
}

/// The changes in the subtask worktree at `path` since `base`.
#[tauri::command]
pub async fn code_subtask_worktree_diff(
    path: String,
    base: String,
    wsl_distro: Option<String>,
) -> Result<SubtaskPatch, String> {
    diff_in(&Place::new(wsl_distro), &path, &base).await
}

/// Apply a subtask's patch to `folder`'s working tree, merging three ways
/// when the folder changed meanwhile. A conflict writes nothing.
#[tauri::command]
pub async fn code_subtask_apply(
    folder: String,
    patch: String,
    wsl_distro: Option<String>,
) -> Result<SubtaskApply, String> {
    apply_in(&Place::new(wsl_distro), &folder, &patch).await
}

/// Remove a subtask worktree, its links first.
#[tauri::command]
pub async fn code_subtask_worktree_discard(
    path: String,
    wsl_distro: Option<String>,
) -> Result<(), String> {
    discard_in(&Place::new(wsl_distro), &path).await
}

/// Remove every subtask worktree `session_id` made in `folder`'s repository.
#[tauri::command]
pub async fn code_subtask_worktrees_discard_session(
    folder: String,
    session_id: String,
    wsl_distro: Option<String>,
) -> Result<(), String> {
    discard_session_in(&Place::new(wsl_distro), &folder, &session_id).await
}
