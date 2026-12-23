//! Worktrees for job requests: a request works in a fresh worktree of the
//! user's checkout, at the tip of origin's default branch, and removes it
//! when it is done. Git runs on the host (`code_tools/job_worktree.rs` in
//! the app), which also knows WSL; core asks through [`JobWorktreeHost`].

use async_trait::async_trait;

/// A request's worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobWorktree {
    /// The worktree's top folder.
    pub path: String,
    /// Origin's default branch, without `origin/`.
    pub default_branch: String,
    /// `haruspex/*` branches on origin (as last fetched), without `origin/`.
    pub remote_haruspex_branches: Vec<String>,
    /// `haruspex/*` branches in use here: checked out in a worktree of the
    /// checkout, or with commits that aren't on origin.
    pub local_haruspex_branches: Vec<String>,
    /// Why the fetch failed, when it did; the worktree then starts from the
    /// last fetched tip.
    pub warning: Option<String>,
}

/// What a push sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobWorktreePush {
    /// The subjects of the commits pushed, oldest first.
    pub commit_subjects: Vec<String>,
}

/// The host's git, for job worktrees. Every call errs with git's own
/// message where there is one.
#[async_trait]
pub trait JobWorktreeHost: Send + Sync {
    /// The first of `roots` that is a checkout of `repo` (`owner/name`) on
    /// GitHub, or `None`.
    async fn find_checkout(&self, repo: &str, roots: &[String]) -> Option<String>;
    /// Fetch origin in `checkout`, then make the worktree for `key` at
    /// origin's default branch, replacing a left-over one of that name.
    async fn create(&self, checkout: &str, key: &str) -> Result<JobWorktree, String>;
    /// Check out the request branch `branch` in the worktree at `path`,
    /// starting at `from`, with no upstream. When the local `branch` is in
    /// use, it stays as it is and the worktree gets a stand-in for it.
    async fn branch(&self, path: &str, branch: &str, from: &str) -> Result<(), String>;
    /// Push the worktree's request branch for `issue` to origin as `branch`.
    /// Origin must be `repo`: only the commits since `base_ref`, as a fast-forward.
    async fn push(
        &self,
        path: &str,
        branch: &str,
        issue: i64,
        base_ref: &str,
        repo: &str,
    ) -> Result<JobWorktreePush, String>;
    /// Remove the worktree at `path`. Fine when it is already gone.
    async fn remove(&self, path: &str) -> Result<(), String>;
    /// [`Self::remove`], unless that would lose work: uncommitted or
    /// untracked files, or commits on no branch. False when it was kept.
    async fn remove_if_unused(&self, path: &str) -> Result<bool, String>;
}

/// The worktree key for one request: `<repo-name>-<issue>-<request id>`,
/// folder-safe (`jobWorktreeKey` in the window).
pub fn job_worktree_key(repo_name: &str, issue: i64, request_id: i64) -> String {
    let mut name = String::new();
    let mut dash = false;
    for c in repo_name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            name.push(c);
            dash = false;
        } else if !dash {
            name.push('-');
            dash = true;
        }
    }
    let name = name.trim_start_matches(['-', '.']).trim_end_matches('-');
    let name: String = name.chars().take(60).collect();
    let name = if name.is_empty() {
        "repo".to_string()
    } else {
        name
    };
    format!("{name}-{issue}-{request_id}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_folder_safe() {
        assert_eq!(job_worktree_key("Haruspex", 12, 3), "haruspex-12-3");
        assert_eq!(job_worktree_key("my repo!!x", 1, 2), "my-repo-x-1-2");
        assert_eq!(job_worktree_key("..-x", 1, 2), "x-1-2");
        assert_eq!(job_worktree_key("!!!", 1, 2), "repo-1-2");
    }
}
