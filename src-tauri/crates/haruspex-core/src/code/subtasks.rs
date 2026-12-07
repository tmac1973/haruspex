//! Parallel `delegate` subtask manager with per-subtask `CancellationToken`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use crate::agent::AgentTurnConfig;
use crate::core::HaruspexCore;
use crate::inference::BackendDescriptor;
use crate::sync_util::LockExt;
use crate::tools::{HeadlessInteractionDelegate, ToolModeProfile};

#[derive(Clone, Default)]
pub struct SubtaskManager {
    active: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl SubtaskManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel_subtask(&self, subtask_id: &str) -> bool {
        if let Some(tok) = self.active.lock_or_recover().remove(subtask_id) {
            tok.cancel();
            true
        } else {
            false
        }
    }

    /// Execute a read-only delegated subtask in `workdir` with its own cancellation token.
    pub async fn run_subtask(
        &self,
        core: &HaruspexCore,
        subtask_id: String,
        descriptor: BackendDescriptor,
        workdir: Option<PathBuf>,
        prompt: String,
        parent_cancel: CancellationToken,
    ) -> Result<String, String> {
        let token = parent_cancel.child_token();
        self.active
            .lock_or_recover()
            .insert(subtask_id.clone(), token.clone());

        let mut cfg = AgentTurnConfig::new(subtask_id.clone(), subtask_id.clone(), descriptor);
        cfg.profile = ToolModeProfile::Code;
        // Nobody is at a sub-agent to approve a call: no MCP tools, as the
        // window's own non-interactive turns have none.
        cfg.mcp_allowlist = Some(Default::default());
        cfg.workdir = workdir;
        cfg.max_iterations = Some(8);

        let res = core
            .run_ephemeral(
                cfg,
                "You are a focused read-only research subtask. Inspect the codebase and return a concise, verified answer.",
                prompt,
                Arc::new(HeadlessInteractionDelegate),
                None,
                token,
            )
            .await
            .map(|r| r.final_answer)
            .map_err(|e| e.to_string());

        self.active.lock_or_recover().remove(&subtask_id);
        res
    }
}
