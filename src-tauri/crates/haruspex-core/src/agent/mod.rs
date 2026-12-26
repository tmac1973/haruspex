//! Pure Rust agent loop, tool-call parser, context budget, compaction,
//! heuristics, nudges, stuckness detection, deferred tools, and ephemeral turns.

pub mod compaction;
pub mod context_budget;
pub mod deferred;
pub mod ephemeral;
pub mod feedback_trace;
pub mod final_answer;
pub mod forced_final;
pub mod heuristics;
pub mod iteration;
pub mod loop_driver;
pub mod model_call;
pub mod nudges;
pub mod parser;
pub mod recall;
pub mod receipt;
pub mod recovery;
pub mod response_room;
pub mod skill_gate;
pub mod step_progress;
pub mod stored;
pub mod stuckness;
pub mod token_estimate;
pub mod tool_images;
pub mod transcript;
pub mod types;

pub use context_budget::{RecallArchive, TokenCalibrationMap};
pub use ephemeral::run_ephemeral_turn;
pub use loop_driver::{run_agent_loop, AgentRuntime};
pub use transcript::TurnTranscript;
pub use types::{
    AgentTurnConfig, AgentTurnResult, ChatMessage, CommandReach, EndTurnWhen, HostTurnOptions,
    ImageUrlPart, MessageContent, MessageContentPart, ModelResponse, OnUserWords, SteeringQueue,
    WireToolCall, WireToolCallFunction,
};
