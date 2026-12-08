//! The host's git for writing Code subtasks (`code::subtask_write`): each
//! works in a worktree of the session's folder, and its changes come back as
//! a patch. Git runs on the host (`code_tools/subtask_git.rs` in the app),
//! which also knows WSL. A leaf, so `core` can hold the host without
//! reaching into `code`.

use async_trait::async_trait;

/// A subtask's copy of the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtaskWorktree {
    /// The worktree's top folder, as git names it (a Linux path in WSL).
    pub path: String,
    /// Where the child works: the session's folder at the same place inside
    /// the worktree (the top when that subfolder isn't there).
    pub root: String,
    /// The snapshot commit it starts from; its diff is against this.
    pub base: String,
    /// The dependency folders linked in, by name.
    pub linked: Vec<String>,
}

/// A subtask's changes against its base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubtaskPatch {
    /// `git diff --binary`, paths relative to the repository top. Empty when
    /// nothing changed.
    pub patch: String,
    /// The files it touches, relative to the repository top.
    pub files: Vec<String>,
}

/// What applying a patch to the folder did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubtaskApplied {
    /// The folder has the changes.
    Applied { files: Vec<String> },
    /// Nothing was written: `files` clash, and `message` is git's account.
    Conflict { files: Vec<String>, message: String },
}

/// The host's git, for writing subtasks. `wsl` names the distro whose git
/// runs, for a folder in WSL; paths are then Linux paths in it.
#[async_trait]
pub trait SubtaskWorktreeHost: Send + Sync {
    /// A worktree for a subtask of `session_id`, from a snapshot of `folder`.
    async fn create(
        &self,
        folder: &str,
        session_id: &str,
        wsl: Option<&str>,
    ) -> Result<SubtaskWorktree, String>;
    /// The changes in the worktree at `path` since `base`.
    async fn diff(&self, path: &str, base: &str, wsl: Option<&str>)
        -> Result<SubtaskPatch, String>;
    /// Apply `patch` to `folder`, merging three ways when it changed since.
    async fn apply(
        &self,
        folder: &str,
        patch: &str,
        wsl: Option<&str>,
    ) -> Result<SubtaskApplied, String>;
    /// Remove the worktree at `path`, its links first.
    async fn discard(&self, path: &str, wsl: Option<&str>) -> Result<(), String>;
}
