//! OpenAI-compatible inference HTTP/SSE client (which also speaks the
//! Anthropic Messages API behind the same interface), backend descriptor
//! resolver, and model sampling profiles.

pub mod anthropic;
pub mod client;
pub mod descriptor;
pub mod errors;
pub mod sampling;
pub mod sse;

pub use tokio_util::sync::CancellationToken;

pub use client::{ChatRequest, InferenceClient, InferenceTlsMode, Wire};
pub use descriptor::{
    is_anthropic_url, is_openrouter_url, local_llama_api_key, local_model_reasoning,
    parse_params_b, resolve_backend_descriptor, resolve_descriptor_from_db,
    resolve_override_from_db, saved_model_facts, BackendDescriptor, BackendKind, BackendOverride,
    DiscoveredCaps, EffortCaps, ModelCapabilityTier, ModelReasoning, OpenRouterReasoningInfo,
    ReasoningMode, RemoteReasoningCaps, ResolveDescriptorInput, SavedModelFacts,
    DEFAULT_LOCAL_LLAMA_URL,
};
pub use errors::{extract_error_message, parse_context_overflow, InferenceError};
pub use sampling::{
    builtin_sampling_params, resolve_effort, resolve_sampling_params, RemoteSamplingCaps,
    RemoteSamplingPreset, SamplingFamily, SamplingOptions, SamplingParams, SamplingSource,
};
pub use sse::{
    parse_sse_data, PromptTimings, ServedBy, SseLineParser, StreamChunk, StreamDelta, StreamUsage,
    ToolCallDelta, ToolCallFunctionDelta,
};
