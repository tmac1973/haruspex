//! Idle post-turn memory extraction scheduler coalescing work per conversation.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use tokio_util::sync::CancellationToken;

use crate::core::HaruspexCore;
use crate::inference::BackendDescriptor;
use crate::memory_pipeline::extraction::extract_and_store_memories;
use crate::sync_util::LockExt;

#[derive(Clone, Default)]
pub struct MemoryExtractionScheduler {
    in_flight: Arc<Mutex<HashSet<String>>>,
}

impl MemoryExtractionScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Schedule background extraction for `conversation_id` if one is not already running.
    pub fn schedule(
        &self,
        core: Arc<HaruspexCore>,
        conversation_id: String,
        transcript: String,
        descriptor: BackendDescriptor,
    ) {
        {
            let mut guard = self.in_flight.lock_or_recover();
            if !guard.insert(conversation_id.clone()) {
                return;
            }
        }
        let in_flight = self.in_flight.clone();
        tokio::spawn(async move {
            let _ = extract_and_store_memories(
                &core,
                &conversation_id,
                &transcript,
                descriptor,
                CancellationToken::new(),
            )
            .await;
            in_flight.lock_or_recover().remove(&conversation_id);
        });
    }
}
