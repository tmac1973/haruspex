//! A Code session's work on its folder outside the turn itself: git, file
//! checkpoints for Rewind, the writer lease and change notices between
//! sessions, job and subtask worktrees, new projects, and the host core's Code turns
//! write through (`write_host`).

pub mod checkout;
pub mod checkpoints;
pub mod files;
pub mod folders;
pub mod git;
pub mod github_pr;
pub mod job_worktree;
pub mod origin;
pub mod project;
pub mod subtask_git;
pub mod write_host;
