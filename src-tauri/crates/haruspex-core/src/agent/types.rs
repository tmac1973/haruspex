//! Core message, tool-call, turn-config, and steering types for the Rust agent loop.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::inference::{BackendDescriptor, ServedBy, StreamUsage};
use crate::sync_util::LockExt;
use crate::tools::{ToolDefinition, ToolModeProfile};

/// Multimodal content part (`text` or `image_url`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MessageContentPart {
    Text { text: String },
    ImageUrl { image_url: ImageUrlPart },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageUrlPart {
    pub url: String,
}

/// Message content: plain string or multimodal array of parts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<MessageContentPart>),
}

impl MessageContent {
    pub fn text(&self) -> String {
        match self {
            MessageContent::Text(s) => s.clone(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    MessageContentPart::Text { text } => Some(text.as_str()),
                    MessageContentPart::ImageUrl { .. } => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    pub fn image_count(&self) -> usize {
        match self {
            MessageContent::Text(_) => 0,
            MessageContent::Parts(parts) => parts
                .iter()
                .filter(|p| matches!(p, MessageContentPart::ImageUrl { .. }))
                .count(),
        }
    }
}

impl From<&str> for MessageContent {
    fn from(s: &str) -> Self {
        MessageContent::Text(s.to_string())
    }
}

impl From<String> for MessageContent {
    fn from(s: String) -> Self {
        MessageContent::Text(s)
    }
}

/// Wire-format OpenAI tool call on an assistant message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: WireToolCallFunction,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireToolCallFunction {
    pub name: String,
    pub arguments: String,
}

/// OpenAI-compatible chat message carried through the agent loop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: MessageContent,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<WireToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_details: Option<Vec<Value>>,
    #[serde(skip_serializing)]
    pub served_by: Option<ServedBy>,
}

impl ChatMessage {
    pub fn system(content: impl Into<MessageContent>) -> Self {
        Self {
            role: "system".into(),
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
            reasoning_details: None,
            served_by: None,
        }
    }

    pub fn user(content: impl Into<MessageContent>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
            reasoning_details: None,
            served_by: None,
        }
    }

    pub fn assistant(content: impl Into<MessageContent>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            tool_calls: None,
            tool_call_id: None,
            reasoning_details: None,
            served_by: None,
        }
    }

    pub fn assistant_with_tools(content: Option<String>, calls: Vec<WireToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: MessageContent::Text(content.unwrap_or_default()),
            tool_calls: Some(calls),
            tool_call_id: None,
            reasoning_details: None,
            served_by: None,
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: MessageContent::Text(content.into()),
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
            reasoning_details: None,
            served_by: None,
        }
    }

    pub fn text(&self) -> String {
        self.content.text()
    }
}

/// Assembled response from a single model call (streaming or non-streaming).
#[derive(Clone, Debug, Default)]
pub struct ModelResponse {
    pub content: Option<String>,
    pub reasoning: Option<String>,
    pub tool_calls: Vec<WireToolCall>,
    pub finish_reason: String,
    pub usage: Option<StreamUsage>,
    pub reasoning_details: Option<Vec<Value>>,
    pub served_by: Option<ServedBy>,
}

/// Thread-safe FIFO queue of user steering messages injected mid-turn.
#[derive(Clone, Debug, Default)]
pub struct SteeringQueue {
    inner: Arc<Mutex<VecDeque<String>>>,
}

impl SteeringQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, message: impl Into<String>) {
        self.inner.lock_or_recover().push_back(message.into());
    }

    pub fn drain_all(&self) -> Vec<String> {
        let mut guard = self.inner.lock_or_recover();
        guard.drain(..).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock_or_recover().is_empty()
    }
}

/// Configuration for a single [`super::loop_driver::run_agent_loop`] execution.
#[derive(Clone, Debug)]
pub struct AgentTurnConfig {
    pub session_id: String,
    pub turn_id: String,
    pub descriptor: BackendDescriptor,
    pub profile: ToolModeProfile,
    /// The Shell tab terminal this turn drives, when it drives one.
    pub pty_session: Option<u32>,
    pub workdir: Option<PathBuf>,
    pub max_iterations: u32,
    pub max_response_tokens: u32,
    pub expects_file_output: bool,
    pub force_final_tool: Option<String>,
    pub thinking_enabled: bool,
    pub reasoning_effort: String,
    /// Optional explicit tool definitions overriding `ToolRegistry::offered_definitions`.
    /// When set, the list is exhaustive: a call to any other tool is refused.
    pub override_tools: Option<Vec<ToolDefinition>>,
    /// True when `override_tools` are schemas only. The caller reads the
    /// model's arguments from the transcript, and no call reaches the registry,
    /// whatever its name. Set for turns whose tool list comes from outside.
    pub record_only_tools: bool,
    /// Optional strict allowlist of permitted tool names (e.g. for `Role::Guest`).
    pub tool_allowlist: Option<std::collections::HashSet<String>>,
    /// Tool names explicitly denied for this turn (e.g. `run_command` when remote shell is disabled).
    pub denied_tools: std::collections::HashSet<String>,
    /// Steering queue for mid-turn user injections.
    pub steering: SteeringQueue,
    /// Optional skill contents keyed by slug, inlined when `load_tools` loads a family.
    pub skill_docs: std::collections::HashMap<String, String>,
}

impl AgentTurnConfig {
    pub fn new(
        session_id: impl Into<String>,
        turn_id: impl Into<String>,
        descriptor: BackendDescriptor,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            turn_id: turn_id.into(),
            descriptor,
            profile: ToolModeProfile::Chat,
            pty_session: None,
            workdir: None,
            max_iterations: 16,
            max_response_tokens: 8192,
            expects_file_output: false,
            force_final_tool: None,
            thinking_enabled: true,
            reasoning_effort: "medium".into(),
            override_tools: None,
            record_only_tools: false,
            tool_allowlist: None,
            denied_tools: std::collections::HashSet::new(),
            steering: SteeringQueue::new(),
            skill_docs: std::collections::HashMap::new(),
        }
    }

    /// True if `tool_name` is allowed by both `denied_tools` and `tool_allowlist`.
    pub fn is_tool_permitted(&self, tool_name: &str) -> bool {
        if self.denied_tools.contains(tool_name) {
            return false;
        }
        if let Some(allow) = &self.tool_allowlist {
            return allow.contains(tool_name);
        }
        true
    }

    /// True if `tool_name` is in `override_tools`, or no override is set.
    pub fn is_in_override_tools(&self, tool_name: &str) -> bool {
        self.override_tools
            .as_ref()
            .is_none_or(|defs| defs.iter().any(|d| d.function.name == tool_name))
    }
}

/// Persisted visual artifact on a tool step (matches frontend `Artifact` image variant).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedArtifact {
    pub kind: String,
    pub mime: String,
    pub data_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
}

/// Persisted tool-execution step matching the frontend `SearchStep` schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedToolStep {
    pub id: String,
    pub tool_name: String,
    pub query: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifacts: Option<Vec<PersistedArtifact>>,
}

/// Outcome returned by [`super::loop_driver::run_agent_loop`].
#[derive(Clone, Debug)]
pub struct AgentTurnResult {
    pub final_answer: String,
    pub messages: Vec<ChatMessage>,
    pub iterations: u32,
    pub tool_calls_executed: u32,
    pub stop_reason: Option<String>,
    pub last_usage: Option<StreamUsage>,
    pub tool_steps: Vec<PersistedToolStep>,
}
