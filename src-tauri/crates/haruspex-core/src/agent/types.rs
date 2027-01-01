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
    /// What a user sent: `text`, with `images` (data URLs) after it when
    /// there are any. Text alone stays a plain string.
    pub fn from_user_input(text: impl Into<String>, images: &[String]) -> Self {
        let text = text.into();
        if images.is_empty() {
            return MessageContent::Text(text);
        }
        let mut parts = Vec::with_capacity(images.len() + 1);
        if !text.is_empty() {
            parts.push(MessageContentPart::Text { text });
        }
        parts.extend(images.iter().map(|url| MessageContentPart::ImageUrl {
            image_url: ImageUrlPart { url: url.clone() },
        }));
        MessageContent::Parts(parts)
    }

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

    /// The pictures' URLs, in order.
    pub fn image_urls(&self) -> Vec<String> {
        match self {
            MessageContent::Text(_) => Vec::new(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    MessageContentPart::ImageUrl { image_url } => Some(image_url.url.clone()),
                    MessageContentPart::Text { .. } => None,
                })
                .collect(),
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

/// The audio-cache hashes of the files attached to the newest user message
/// that has any (`latestUserAudio`): its `Attached audio: ![name](url)`
/// lines, in order. What a music tool's "attached" names.
pub fn latest_user_audio(messages: &[ChatMessage]) -> Vec<String> {
    const PREFIX: &str = "Attached audio: ![";
    let hash_of = |line: &str| -> Option<String> {
        let rest = line.strip_prefix(PREFIX)?;
        let (name, url) = rest.split_once("](")?;
        let url = url.strip_suffix(')')?;
        if name.contains(']') || url.chars().any(char::is_whitespace) || url.contains(')') {
            return None;
        }
        let hash = [
            "haruspex-audio://localhost/",
            "http://haruspex-audio.localhost/",
        ]
        .iter()
        .find_map(|p| url.strip_prefix(p))?;
        (hash.len() == 64 && hash.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')))
            .then(|| hash.to_string())
    };
    messages
        .iter()
        .rev()
        .filter(|m| m.role == "user")
        .map(|m| m.text().lines().filter_map(hash_of).collect::<Vec<_>>())
        .find(|hashes| !hashes.is_empty())
        .unwrap_or_default()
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

#[derive(Debug, Default)]
struct Steering {
    messages: VecDeque<MessageContent>,
    interrupts: bool,
}

/// Thread-safe FIFO queue of user steering messages injected mid-turn, each
/// with any pictures the user attached to it.
#[derive(Clone, Debug, Default)]
pub struct SteeringQueue {
    inner: Arc<Mutex<Steering>>,
}

impl SteeringQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, message: impl Into<MessageContent>) {
        self.inner
            .lock_or_recover()
            .messages
            .push_back(message.into());
    }

    /// [`Self::push`] for words said over the reply: an answer that is being
    /// written ends there, and they are left for the next message.
    pub fn push_interrupting(&self, message: impl Into<MessageContent>) {
        let mut guard = self.inner.lock_or_recover();
        guard.messages.push_back(message.into());
        guard.interrupts = true;
    }

    /// Whether a message that waits was said over the reply.
    pub fn interrupts(&self) -> bool {
        self.inner.lock_or_recover().interrupts
    }

    pub fn drain_all(&self) -> Vec<MessageContent> {
        std::mem::take(&mut *self.inner.lock_or_recover())
            .messages
            .into()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock_or_recover().messages.is_empty()
    }
}

/// Asked after each tool batch, with that batch's calls (their names and
/// arguments): `true` ends the turn there, as a normal end, with no further
/// model call: no forced final tool and no wrap-up answer. For a stage whose
/// "done" is decided in code, so a model that has already passed cannot keep
/// polishing to its iteration cap. Mirrors `endTurnWhen` in the window's
/// `agent/loop.ts`, which is asked at the same point: after the batch's
/// results are in the transcript and a forced final tool has had its say,
/// before the stuck check and before the model sees the results.
///
/// The future is `'static`: a predicate that judges files on disk owns what
/// it reads (an `Arc`), since the turn's config outlives no borrow.
#[derive(Clone)]
pub struct EndTurnWhen(
    Arc<
        dyn Fn(
                Vec<crate::agent::parser::ResolvedToolCall>,
            ) -> futures_util::future::BoxFuture<'static, bool>
            + Send
            + Sync,
    >,
);

impl EndTurnWhen {
    pub fn new<F, Fut>(predicate: F) -> Self
    where
        F: Fn(Vec<crate::agent::parser::ResolvedToolCall>) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = bool> + Send + 'static,
    {
        Self(Arc::new(move |calls| Box::pin(predicate(calls))))
    }

    /// Whether the turn ends after a batch of `calls`.
    pub async fn ends_after(&self, calls: &[crate::agent::parser::ResolvedToolCall]) -> bool {
        (self.0)(calls.to_vec()).await
    }
}

impl std::fmt::Debug for EndTurnWhen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EndTurnWhen(..)")
    }
}

/// Given the user's own words each time a turn takes them in: what they sent
/// while it ran, or said when it stopped to ask. For a caller that saves its
/// thread as it goes (Chat). Words no model call takes never come here.
#[derive(Clone)]
pub struct OnUserWords(Arc<dyn Fn(&MessageContent) + Send + Sync>);

impl OnUserWords {
    pub fn new(keep: impl Fn(&MessageContent) + Send + Sync + 'static) -> Self {
        Self(Arc::new(keep))
    }

    pub fn taken(&self, words: &MessageContent) {
        (self.0)(words)
    }
}

impl std::fmt::Debug for OnUserWords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OnUserWords(..)")
    }
}

/// What a turn's last, tool-less call is told when a cap stopped it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapPrompts {
    /// Its rounds ran out (`max_iterations`).
    pub rounds: String,
    /// Its spend reached `max_cost_usd`.
    pub cost: String,
}

/// Configuration for a single [`super::loop_driver::run_agent_loop`] execution.
pub use crate::tools::reach::CommandReach;

#[derive(Clone, Debug)]
pub struct AgentTurnConfig {
    pub session_id: String,
    pub turn_id: String,
    pub descriptor: BackendDescriptor,
    pub profile: ToolModeProfile,
    /// The Shell tab terminal this turn drives, when it drives one.
    pub pty_session: Option<u32>,
    /// The turn is deep research: a search asks for more results.
    pub deep_research: bool,
    /// The turn only reads: see `ToolExecContext::read_only`.
    pub read_only: bool,
    pub workdir: Option<PathBuf>,
    /// Model calls the turn may make before it asks to go on; `None` is no limit.
    pub max_iterations: Option<u32>,
    pub max_response_tokens: u32,
    pub expects_file_output: bool,
    pub force_final_tool: Option<String>,
    /// Ends the turn after a tool batch when it says so; see [`EndTurnWhen`].
    pub end_turn_when: Option<EndTurnWhen>,
    pub thinking_enabled: bool,
    /// The level the turn asked for; empty sends the descriptor's own (see
    /// `model_call::chosen_effort`). One the model doesn't list is not sent.
    pub reasoning_effort: String,
    /// Where the sampling values come from; a job may choose.
    pub sampling: crate::inference::SamplingSource,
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
    /// Whether the turn has `deploy_push`: its project deploys to an app, for
    /// someone whose git can't push there.
    pub deploy_push: bool,
    /// Where this turn's commands run: as the app's own account, or held to
    /// a server user's folders. A sub-agent it starts gets the same.
    pub command_reach: CommandReach,
    /// The file tools may reach outside `workdir` (a Code session let out of
    /// its folder): each tool call runs in `path_util::with_folder_unconfined`.
    /// Never set for a turn whose `command_reach` is not the app's own.
    pub outside_folder: bool,
    /// A turn held to `tool_allowlist` still gets the tools its external
    /// delegate hosts under the names on the list. Off for a guest's turn,
    /// whose names must never reach the window's tools; on for the 3D
    /// delegate, whose `check_3d` runs in the window as its parent's.
    pub allowlist_keeps_hosted: bool,
    /// The only files the turn's tools may write, relative to its folder
    /// (a subtask profile's, such as the 3D delegate's). `None`: no limit.
    pub writable_paths: Option<Vec<String>>,
    /// The most the turn may spend in USD, by what the server reports for
    /// each call. `None`: no limit. A call with no reported cost counts 0.
    pub max_cost_usd: Option<f64>,
    /// What the tool-less last call is told when a cap stopped the turn;
    /// `None`: the generic message.
    pub cap_prompts: Option<CapPrompts>,
    /// Whether the turn holds its deferred tool families back until the
    /// model loads them (`agent::deferred::turn_defers_tools`). `None`: the
    /// small-lean tier does.
    pub defer_tools: Option<bool>,
    /// Lean mode, for a Chat turn with its user at it: the turn has the lean
    /// tools and no others (`tools::lean`). `None`: lean mode is off, or the
    /// turn isn't held to it.
    pub lean: Option<crate::tools::lean::LeanMode>,
    /// The registry's tools the user has switched off in Settings
    /// (`tools::settings_gates`). A tool the turn's window hosts under one of
    /// these names is not covered: that window applied the same settings when
    /// it chose what to host.
    pub switched_off_tools: std::collections::HashSet<String>,
    /// The MCP tools the turn may use, by full name (`mcp__<server>__<tool>`).
    /// `None`: every connected server's.
    pub mcp_allowlist: Option<std::collections::HashSet<String>>,
    /// Steering queue for mid-turn user injections.
    pub steering: SteeringQueue,
    /// Told the user's words as the turn takes them; see [`OnUserWords`].
    pub on_user_words: Option<OnUserWords>,
    /// Whether the turn's last call ran out of room, for the next one's fit.
    pub response_room: crate::agent::response_room::ResponseRoom,
    /// Where the loop records each message it appends, as appended, for a
    /// caller that keeps the thread itself (see `agent::transcript`).
    pub transcript: Option<crate::agent::transcript::TurnTranscript>,
    /// What the registry's write tools and commands go through in a Code
    /// turn: the folder's lease and the files kept for Rewind.
    pub write_guard: Option<std::sync::Arc<crate::code_writes::TurnWriteGuard>>,
    /// A job turn that works in a project: its write root, its commands'
    /// approval and sandbox (`tools::native::job_scope`).
    pub job_scope: Option<std::sync::Arc<crate::tools::native::job_scope::JobTurnScope>>,
    /// The skills the model may load and the conversation holds. Only a turn
    /// with a person at it has any; a job's and a subtask's have none, and
    /// no skill tools.
    pub skills: Option<std::sync::Arc<crate::tools::turn_skills::TurnSkills>>,
    /// Whose turn it is: its events are stamped with them, and its tools
    /// reach their data. None is the instance's own user
    /// ([`crate::scope::UserScopes::local`]): the desktop's, a server's with
    /// no users, and the instance's own turns (jobs, for now).
    pub scope: Option<crate::scope::UserScope>,
}

/// What only the host that starts a turn decides for it: the Desktop window,
/// through its own commands. Never read from an HTTP request, so a remote
/// client cannot point its turn at another model or widen its tools.
#[derive(Clone, Debug, Default)]
pub struct HostTurnOptions {
    /// The MCP tools the turn may use, by full name: what Settings → MCP
    /// servers allows this tab and session. `None`: core reads the same
    /// settings itself (`tools::mcp::access`).
    pub mcp_tools: Option<std::collections::HashSet<String>>,
    /// The model the turn runs on instead of the one in Settings (a Code
    /// session's own model).
    pub backend: Option<crate::inference::BackendOverride>,
    /// The label of the window the turn was started in. What the turn holds
    /// for that window (a folder's lease) is given up if the window closes.
    pub window: Option<String>,
    /// Core starts the turn itself, with no page asking (`code::notice`): it
    /// says so and saves the turn on its own.
    pub notice: bool,
}

impl HostTurnOptions {
    /// The turn's model: the host's override when it gave one, else Settings.
    /// What the override leaves out (a Code session saves only its server and
    /// model) comes from Settings, as the window resolves it.
    pub fn descriptor(
        &self,
        db: &crate::db::InstanceDb,
        secrets: &dyn crate::secrets::SecretStore,
    ) -> BackendDescriptor {
        crate::inference::resolve_override_from_db(db, secrets, self.backend.as_ref())
    }
}

impl AgentTurnConfig {
    /// Whether the turn's file tools may leave `workdir`: asked for, and the
    /// turn runs as the app's own account. A server user confined to their
    /// folders never gets it, whatever their session says.
    pub fn reaches_outside_folder(&self) -> bool {
        self.outside_folder && matches!(self.command_reach, CommandReach::Own)
    }

    pub fn new(
        session_id: impl Into<String>,
        turn_id: impl Into<String>,
        descriptor: BackendDescriptor,
    ) -> Self {
        // The model's own choice until the turn names one; an empty effort
        // sends the level the descriptor resolved.
        let thinking_enabled = descriptor.model_reasoning.thinking.unwrap_or(true);
        let reasoning_effort = descriptor
            .model_reasoning
            .effort
            .clone()
            .unwrap_or_default();
        Self {
            session_id: session_id.into(),
            turn_id: turn_id.into(),
            descriptor,
            profile: ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: None,
            max_iterations: Some(16),
            max_response_tokens: 8192,
            expects_file_output: false,
            force_final_tool: None,
            end_turn_when: None,
            thinking_enabled,
            reasoning_effort,
            sampling: crate::inference::SamplingSource::Profile,
            override_tools: None,
            record_only_tools: false,
            tool_allowlist: None,
            denied_tools: std::collections::HashSet::new(),
            deploy_push: false,
            command_reach: CommandReach::Own,
            outside_folder: false,
            allowlist_keeps_hosted: false,
            writable_paths: None,
            max_cost_usd: None,
            cap_prompts: None,
            defer_tools: None,
            lean: None,
            switched_off_tools: std::collections::HashSet::new(),
            mcp_allowlist: None,
            steering: SteeringQueue::new(),
            on_user_words: None,
            response_room: Default::default(),
            transcript: None,
            write_guard: None,
            job_scope: None,
            skills: None,
            scope: None,
        }
    }

    /// The server user the turn is for, if any.
    pub fn user_id(&self) -> Option<&str> {
        self.scope.as_ref().and_then(|s| s.user_id())
    }

    /// Whether lean mode lets the turn have `tool_name`. A file tool also
    /// needs a working folder, and a picture a model that can see it: each
    /// schema the model can't use costs a slow machine time.
    fn lean_allows(&self, tool_name: &str) -> bool {
        self.lean.is_none_or(|lean| {
            lean.offers(tool_name)
                && (self.workdir.is_some() || !tool_name.starts_with("fs_"))
                && (self.descriptor.vision || tool_name != "fs_read_image")
        })
    }

    /// True if `tool_name` is allowed by lean mode, `denied_tools`, `mcp_allowlist` and
    /// `tool_allowlist`.
    pub fn is_tool_permitted(&self, tool_name: &str) -> bool {
        if tool_name == crate::tools::deploy::DEPLOY_PUSH && !self.deploy_push {
            return false;
        }
        if self.denied_tools.contains(tool_name) || !self.lean_allows(tool_name) {
            return false;
        }
        if tool_name.starts_with("mcp__") {
            if let Some(mcp) = &self.mcp_allowlist {
                if !mcp.contains(tool_name) {
                    return false;
                }
            }
        }
        if let Some(allow) = &self.tool_allowlist {
            return allow.contains(tool_name);
        }
        true
    }

    /// [`Self::is_tool_permitted`] for a tool the registry would run: one
    /// switched off in Settings is not permitted either, nor a skill tool in
    /// a turn with no use for it.
    pub fn is_registry_tool_permitted(&self, tool_name: &str) -> bool {
        use crate::tools::turn_skills::{LOAD_SKILL, READ_SKILL_FILE};
        let skills_allow = match &self.skills {
            Some(skills) => skills.has_tool(tool_name),
            None => !matches!(tool_name, LOAD_SKILL | READ_SKILL_FILE),
        };
        skills_allow
            && self.is_tool_permitted(tool_name)
            && !self.switched_off_tools.contains(tool_name)
    }

    /// True if `tool_name` is in `override_tools`, or no override is set.
    pub fn is_in_override_tools(&self, tool_name: &str) -> bool {
        self.override_tools
            .as_ref()
            .is_none_or(|defs| defs.iter().any(|d| d.function.name == tool_name))
    }
}

/// Persisted artifact on a tool step (matches the frontend `Artifact`): a
/// picture (`kind: "image"`, with `mime` and `dataUrl`), or a background task
/// the step follows (`kind: "task"`, with `taskId` and `label`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedArtifact {
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mime: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub data_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl PersistedArtifact {
    /// The card for a background task a step started.
    pub fn task(task: &crate::events::StepTask) -> Self {
        Self {
            kind: "task".into(),
            mime: String::new(),
            data_url: String::new(),
            alt: None,
            task_id: Some(task.task_id.clone()),
            label: Some(task.label.clone()),
        }
    }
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
    /// What the turn's model calls cost in all, in US dollars; `None` when
    /// no call reported a cost (a local or self-hosted server).
    pub spent_usd: Option<f64>,
    /// Tokens the turn's model calls used in all.
    pub spent_tokens: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_user_message_with_audio_names_the_attached_files() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let user = |text: String| ChatMessage::user(text.as_str());
        let messages = vec![
            user(format!("old\n\nAttached audio: ![old.mp3](haruspex-audio://localhost/{a})")),
            ChatMessage::assistant("ok"),
            user(format!(
                "jazz it\n\nAttached audio: ![song.flac](http://haruspex-audio.localhost/{b})\nAttached audio: ![two.mp3](haruspex-audio://localhost/{a})"
            )),
            user("and again".to_string()),
        ];
        // The last message names none, so the one before it counts.
        assert_eq!(latest_user_audio(&messages), [b.clone(), a.clone()]);
        // A line that only looks like one, or a hash of the wrong shape, isn't.
        let fake = vec![user(format!(
            "Attached audio: ![x](https://example.com/{a})\nAttached audio: ![y](haruspex-audio://localhost/xyz)\nsee Attached audio: ![z](haruspex-audio://localhost/{a})"
        ))];
        assert!(latest_user_audio(&fake).is_empty());
        assert!(latest_user_audio(&[]).is_empty());
    }
    use crate::inference::{BackendKind, ModelCapabilityTier, ReasoningMode};

    #[test]
    fn a_confined_turn_never_reaches_outside_its_folder() {
        let mut cfg = config();
        assert!(!cfg.reaches_outside_folder(), "off unless asked");
        cfg.outside_folder = true;
        assert!(cfg.reaches_outside_folder());
        cfg.command_reach = CommandReach::Confined(std::sync::Arc::new(vec![]));
        assert!(!cfg.reaches_outside_folder());
        cfg.command_reach = CommandReach::Denied;
        assert!(!cfg.reaches_outside_folder());
    }

    fn config() -> AgentTurnConfig {
        AgentTurnConfig::new(
            "s",
            "t",
            BackendDescriptor {
                kind: BackendKind::Remote,
                capability_tier: ModelCapabilityTier::Medium,
                base_url: "http://127.0.0.1:1".into(),
                api_key: None,
                api_key_error: None,
                model_id: "m".into(),
                calibration_key: None,
                context_size: 8192,
                vision: false,
                qwen_tuning: false,
                sampling_family: None,
                discovered_sampling: None,
                reasoning_mode: ReasoningMode::None,
                reasoning_supported: false,
                reasoning_effort: None,
                allow_parallel: true,
                parallel_slots: None,
                model_reasoning: Default::default(),
                lane_model: None,
            },
        )
    }

    #[test]
    fn user_input_is_plain_text_until_it_carries_a_picture() {
        assert_eq!(
            MessageContent::from_user_input("hello", &[]),
            MessageContent::Text("hello".into())
        );
        let with_picture =
            MessageContent::from_user_input("see", &["data:image/png;base64,AAAA".to_string()]);
        assert_eq!(with_picture.text(), "see");
        assert_eq!(with_picture.image_count(), 1);
        assert_eq!(with_picture.image_urls().len(), 1);
        assert!(MessageContent::Text("hi".into()).image_urls().is_empty());
        // A picture sent with no words is the picture alone, not an empty text part.
        let only_picture =
            MessageContent::from_user_input("", &["data:image/png;base64,AAAA".to_string()]);
        assert_eq!(only_picture, {
            MessageContent::Parts(vec![MessageContentPart::ImageUrl {
                image_url: ImageUrlPart {
                    url: "data:image/png;base64,AAAA".into(),
                },
            }])
        });
    }

    #[test]
    fn steering_keeps_the_pictures_sent_with_it() {
        let queue = SteeringQueue::new();
        queue.push("just words");
        queue.push(MessageContent::from_user_input(
            "and this",
            &["data:image/png;base64,AAAA".to_string()],
        ));
        let drained = queue.drain_all();
        assert_eq!(drained[0], MessageContent::Text("just words".into()));
        assert_eq!(drained[1].image_count(), 1);
        assert!(queue.is_empty());
    }

    #[test]
    fn an_mcp_allowlist_limits_mcp_tools_and_nothing_else() {
        let mut cfg = config();
        assert!(cfg.is_tool_permitted("mcp__github__list_issues"));

        cfg.mcp_allowlist = Some(["mcp__github__list_issues".to_string()].into());
        assert!(cfg.is_tool_permitted("mcp__github__list_issues"));
        assert!(!cfg.is_tool_permitted("mcp__github__delete_repo"));
        assert!(!cfg.is_tool_permitted("mcp__other__anything"));
        assert!(cfg.is_tool_permitted("fs_read_text"));

        // An empty list is "no MCP tools", not "no limit".
        cfg.mcp_allowlist = Some(Default::default());
        assert!(!cfg.is_tool_permitted("mcp__github__list_issues"));
    }
}
