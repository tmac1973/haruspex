pub use haruspex_services::code::job_worktree::*;

use super::git::Place;

/// A fresh detached worktree of `checkout` at origin's default branch (fetched
/// first), named for `key`, with the checkout's dependency folders linked in.
/// A left-over worktree of the same name is replaced.
#[tauri::command]
pub async fn job_worktree_create(
    checkout: String,
    key: String,
    wsl_distro: Option<String>,
) -> Result<JobWorktree, String> {
    create_in(&Place::new(wsl_distro), &checkout, &key).await
}

/// Check out `branch` (a request branch) in the job worktree at `path`,
/// starting at `from` (`origin/<branch>`), with no upstream.
#[tauri::command]
pub async fn job_worktree_branch(
    path: String,
    branch: String,
    from: String,
    wsl_distro: Option<String>,
) -> Result<(), String> {
    branch_in(&Place::new(wsl_distro), &path, &branch, &from).await
}

/// Push the job worktree's `branch` (a request branch for `issue`, checked
/// out there) to origin, which must be `repo` on GitHub. Only the commits
/// since `base_ref` go, and only as a fast-forward; a commit touching
/// `.haruspex-request/` stops it. A refused non-fast-forward errs with
/// [`PUSH_REJECTED`].
#[tauri::command]
pub async fn job_worktree_push(
    path: String,
    branch: String,
    issue: u64,
    base_ref: String,
    repo: String,
    wsl_distro: Option<String>,
) -> Result<JobWorktreePush, String> {
    push_in(
        &Place::new(wsl_distro),
        &path,
        &branch,
        issue,
        &base_ref,
        &repo,
    )
    .await
}

/// Remove the job worktree at `path`, its links first.
#[tauri::command]
pub async fn job_worktree_remove(path: String, wsl_distro: Option<String>) -> Result<(), String> {
    remove_in(&Place::new(wsl_distro), &path).await
}
