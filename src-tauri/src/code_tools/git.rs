pub use haruspex_services::code::git::*;

/// A Code session folder's git state; null without git or outside a repo.
/// `wsl_distro`: the git inside that distro, on a Linux `folder`.
#[tauri::command]
pub async fn code_git_status(
    folder: String,
    wsl_distro: Option<String>,
) -> Result<Option<GitStatus>, String> {
    status_in(&Place::new(wsl_distro), &folder).await
}

#[tauri::command]
pub async fn code_git_branches(
    folder: String,
    wsl_distro: Option<String>,
) -> Result<Vec<String>, String> {
    branches_in(&Place::new(wsl_distro), &folder).await
}

/// Check out a branch. Errs with git's own text when it refuses.
#[tauri::command]
pub async fn code_git_switch(
    folder: String,
    branch: String,
    wsl_distro: Option<String>,
) -> Result<(), String> {
    switch_in(&Place::new(wsl_distro), &folder, &branch).await
}

/// Create a branch at HEAD and check it out.
#[tauri::command]
pub async fn code_git_create_branch(
    folder: String,
    branch: String,
    from: Option<String>,
    wsl_distro: Option<String>,
) -> Result<(), String> {
    create_branch_in(&Place::new(wsl_distro), &folder, &branch, from.as_deref()).await
}

/// Remove a fork's worktree if it is clean; see [`remove_worktree`].
#[tauri::command]
pub async fn code_git_worktree_remove(
    path: String,
    wsl_distro: Option<String>,
) -> Result<WorktreeRemoval, String> {
    remove_worktree_in(&Place::new(wsl_distro), &path).await
}
