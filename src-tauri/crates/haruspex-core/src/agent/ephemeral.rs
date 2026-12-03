//! Ephemeral single-turn helper (`run_ephemeral_turn`) for background jobs,
//! title generation, summarization, and side-channel evaluations.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::agent::loop_driver::{run_agent_loop, AgentRuntime};
use crate::agent::types::{AgentTurnConfig, AgentTurnResult, ChatMessage};
use crate::inference::InferenceError;
use crate::tools::{ExternalToolDelegate, InteractionDelegate};

/// Run an ephemeral (non-persisted) turn with an explicit per-turn `InteractionDelegate`.
pub async fn run_ephemeral_turn(
    config: AgentTurnConfig,
    system_prompt: impl Into<String>,
    user_prompt: impl Into<String>,
    runtime: &AgentRuntime<'_>,
    interaction: Arc<dyn InteractionDelegate>,
    external: Option<Arc<dyn ExternalToolDelegate>>,
    cancel: CancellationToken,
) -> Result<AgentTurnResult, InferenceError> {
    let messages = vec![
        ChatMessage::system(system_prompt.into()),
        ChatMessage::user(user_prompt.into()),
    ];
    run_agent_loop(config, messages, runtime, interaction, external, cancel).await
}
