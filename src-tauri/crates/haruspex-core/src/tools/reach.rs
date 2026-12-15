//! Where a turn's commands run: as the app's own account, or held to a
//! server user's folders. The agent loop sets it around each tool call
//! (`agent::iteration`), so `run_command` and a sub-agent's turn read it
//! from the call they run in.

use std::path::PathBuf;
use std::sync::Arc;

/// Where a turn's commands (`run_command`) run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CommandReach {
    /// As the app's own account: the desktop, a server with no users, an
    /// admin.
    #[default]
    Own,
    /// In the command sandbox, writing only in these folders (a server user
    /// who isn't an admin, `crate::workspaces`). A command whose folder is
    /// outside them doesn't run.
    Confined(Arc<Vec<PathBuf>>),
}

tokio::task_local! {
    static REACH: CommandReach;
}

/// Run `fut` with `reach` as its commands' reach.
pub async fn with_reach<F: std::future::Future>(reach: CommandReach, fut: F) -> F::Output {
    REACH.scope(reach, fut).await
}

/// The reach of the tool call running now; the app's own account outside a
/// model turn's tool call (a job's own steps).
pub fn current() -> CommandReach {
    REACH.try_with(Clone::clone).unwrap_or_default()
}
