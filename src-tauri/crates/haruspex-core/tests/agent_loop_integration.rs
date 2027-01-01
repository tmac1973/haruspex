//! Mock-LLM integration tests for `HaruspexCore` and `run_agent_loop`
//! against a local `axum` SSE server.

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::StatusCode;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::agent::{AgentTurnConfig, ChatMessage};
use haruspex_core::db::InstanceDb;
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::tools::native::default_tool_registry;
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, CheckpointDecision, CheckpointRequest, ExternalToolDelegate,
    FileConflictDecision, FileConflictRequest, HeadlessInteractionDelegate, InteractionDelegate,
    NativeTool, ReviewEditorRequest, ReviewEditorResponse, ToolDefinition, ToolExecContext,
    ToolMeta, ToolModeProfile, ToolOutput, ToolRegistry, UserQuestionRequest,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::sse::{
    spawn_scripted_llm_with_status, sse_stream, text_delta, tool_calls_delta, usage,
};

fn sse_text(chunks: &[&str]) -> String {
    let deltas: Vec<Value> = chunks.iter().map(|c| text_delta(c)).collect();
    sse_stream(&deltas, "stop", Some(usage(20, 10)))
}

fn sse_tool_calls(calls: &[(&str, &str, Value)]) -> String {
    sse_stream(
        &[tool_calls_delta(calls)],
        "tool_calls",
        Some(usage(30, 15)),
    )
}

fn test_descriptor(base_url: String, tier: ModelCapabilityTier) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: tier,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-model".into(),
        calibration_key: Some("mock".into()),
        context_size: 8192,
        vision: false,
        qwen_tuning: false,
        sampling_family: None,
        discovered_sampling: None,
        reasoning_mode: ReasoningMode::None,
        reasoning_supported: false,
        reasoning_effort: None,
        allow_parallel: true,
        parallel_slots: Some(2),
        model_reasoning: Default::default(),
        lane_model: None,
    }
}

fn make_core(tools: Option<ToolRegistry>) -> (tempfile::TempDir, HaruspexCore) {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("test.db")).unwrap());
    let mut cfg = HaruspexCoreConfig::headless(db, dir.path().join("models"));
    cfg.tools = tools;
    (dir, HaruspexCore::new(cfg))
}

struct StubTool {
    name: &'static str,
    family: &'static str,
    deferred: bool,
    parallel_safe: bool,
    output: String,
}

#[async_trait]
impl NativeTool for StubTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            self.name,
            "stub tool",
            json!({ "type": "object", "properties": { "url": { "type": "string" } } }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: self.name.into(),
            family: self.family.into(),
            deferred_on_lean: self.deferred,
            parallel_safe: self.parallel_safe,
        }
    }

    async fn execute(&self, _args: Value, _ctx: &ToolExecContext) -> ToolOutput {
        ToolOutput::ok(self.output.clone())
    }
}

struct MockExternalDelegate;

#[async_trait]
impl ExternalToolDelegate for MockExternalDelegate {
    fn supports(&self, tool_name: &str) -> bool {
        tool_name == "build_pptx"
    }

    async fn execute(
        &self,
        _session_id: &str,
        _tool_name: &str,
        args: Value,
        _cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        let title = args
            .get("spec")
            .and_then(|v| v.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        Ok(ToolOutput::ok(format!("pptx_ok: {title}")))
    }
}

struct TaggedInteractionDelegate {
    tag: String,
}

#[async_trait]
impl InteractionDelegate for TaggedInteractionDelegate {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _cancel: CancellationToken,
    ) -> Result<String, String> {
        Ok(format!("answer-from-{}:{}", self.tag, req.question))
    }
    async fn request_approval(
        &self,
        _req: ApprovalRequest,
        _cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }
    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        _cancel: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        Ok(ReviewEditorResponse {
            accepted: true,
            payload: req.payload,
        })
    }
    async fn resolve_file_conflict(
        &self,
        _req: FileConflictRequest,
        _cancel: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        Ok(FileConflictDecision::Overwrite)
    }
}

#[tokio::test]
async fn streaming_answer_and_core_events() {
    let (base_url, _) =
        spawn_scripted_llm_with_status(|_, _| (StatusCode::OK, sse_text(&["Hello ", "world!"])))
            .await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();

    let cfg = AgentTurnConfig::new(
        "s1",
        "t1",
        test_descriptor(base_url, ModelCapabilityTier::Medium),
    );
    let res = core
        .run_agent_turn(
            cfg,
            vec![ChatMessage::user("hi")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.final_answer, "Hello world!");
    assert_eq!(res.iterations, 1);

    let mut saw_delta = false;
    let mut saw_complete = false;
    while let Some(ev) = rx.try_recv() {
        match ev.event {
            CoreEvent::TokenDelta { delta, .. } if delta == "Hello " => saw_delta = true,
            CoreEvent::TurnComplete { .. } => saw_complete = true,
            _ => {}
        }
    }
    assert!(saw_delta && saw_complete);
}

#[tokio::test]
async fn parallel_tool_batch_and_secret_redaction() {
    let secret = "sk-super-secret-value-99999";
    let (base_url, _) = spawn_scripted_llm_with_status(move |idx, _| match idx {
        0 => (
            StatusCode::OK,
            sse_tool_calls(&[
                ("c1", "fs_read_text", json!({ "path": "note.txt" })),
                ("c2", "haruspex_docs", json!({ "page": "getting-started" })),
            ]),
        ),
        _ => (StatusCode::OK, sse_text(&["Done reading."])),
    })
    .await;

    let (dir, core) = make_core(None);
    core.redactor.register(secret);
    std::fs::write(dir.path().join("note.txt"), format!("token={secret}")).unwrap();
    let mut rx = core.events.subscribe();

    let mut cfg = AgentTurnConfig::new(
        "s2",
        "t2",
        test_descriptor(base_url, ModelCapabilityTier::Medium),
    );
    cfg.workdir = Some(dir.path().to_path_buf());

    let res = core
        .run_agent_turn(
            cfg,
            vec![ChatMessage::user("read files")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.tool_calls_executed, 2);
    // Secret must be scrubbed from both persisted tool messages and EventBus payloads.
    for msg in &res.messages {
        assert!(
            !msg.text().contains(secret),
            "secret leaked in message history"
        );
    }
    while let Some(ev) = rx.try_recv() {
        let serialized = serde_json::to_string(&ev).unwrap();
        assert!(!serialized.contains(secret), "secret leaked in CoreEvent");
    }
}

#[tokio::test]
async fn load_tools_gives_a_family_whose_tool_use_tool_runs() {
    let (base_url, _) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (
            StatusCode::OK,
            sse_tool_calls(&[("c1", "load_tools", json!({ "families": ["slides_fam"] }))]),
        ),
        1 => (
            StatusCode::OK,
            sse_tool_calls(&[(
                "c2",
                "use_tool",
                json!({ "name": "make_deck", "arguments": {} }),
            )]),
        ),
        _ => (StatusCode::OK, sse_text(&["Deck created."])),
    })
    .await;

    let mut reg = default_tool_registry();
    reg.register_native(Arc::new(StubTool {
        name: "make_deck",
        family: "slides_fam",
        deferred: true,
        parallel_safe: false,
        output: "deck-ok".into(),
    }));
    let (_dir, core) = make_core(Some(reg));

    let cfg = AgentTurnConfig::new(
        "s3",
        "t3",
        test_descriptor(base_url, ModelCapabilityTier::SmallLean),
    );

    let res = core
        .run_agent_turn(
            cfg,
            vec![ChatMessage::user("make a slide deck")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.final_answer, "Deck created.");
    assert!(res
        .messages
        .iter()
        .any(|m| m.role == "tool" && m.text().contains("Loaded family 'slides_fam'")));
    assert!(res
        .messages
        .iter()
        .any(|m| m.role == "tool" && m.text().contains("deck-ok")));
}

#[tokio::test]
async fn fetched_hero_image_skips_phantom_nudge_while_hallucinated_image_triggers_it() {
    // Case A: fetched hero image skips phantom-image nudge.
    let (url_a, _) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (
            StatusCode::OK,
            sse_tool_calls(&[("c1", "fetch_url", json!({ "url": "https://example.com" }))]),
        ),
        _ => (
            StatusCode::OK,
            sse_text(&["![Hero](https://cdn.example.com/hero.jpg)"]),
        ),
    })
    .await;
    let mut reg_a = default_tool_registry();
    reg_a.register_native(Arc::new(StubTool {
        name: "fetch_url",
        family: "web",
        deferred: false,
        parallel_safe: true,
        output: "Page text\n[Image: https://cdn.example.com/hero.jpg]".into(),
    }));
    let (_dir_a, core_a) = make_core(Some(reg_a));
    let mut rx_a = core_a.events.subscribe();
    let res_a = core_a
        .run_agent_turn(
            AgentTurnConfig::new(
                "sa",
                "ta",
                test_descriptor(url_a, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("read page")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res_a.iterations, 2);
    while let Some(ev) = rx_a.try_recv() {
        assert!(!matches!(ev.event, CoreEvent::Nudge { reason, .. } if reason == "phantom_image"));
    }

    // Case B: hallucinated image triggers CoreEvent::Nudge { reason: "phantom_image" }.
    let (url_b, _) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (
            StatusCode::OK,
            sse_text(&["![Fake](https://upload.wikimedia.org/made_up.jpg)"]),
        ),
        1 => (
            StatusCode::OK,
            sse_tool_calls(&[("c1", "image_search", json!({ "query": "macaque" }))]),
        ),
        _ => (
            StatusCode::OK,
            sse_text(&["![Real](https://real.example.com/macaque.jpg)"]),
        ),
    })
    .await;
    let mut reg_b = default_tool_registry();
    reg_b.register_native(Arc::new(StubTool {
        name: "image_search",
        family: "web",
        deferred: false,
        parallel_safe: true,
        output: "thumb_url: https://real.example.com/macaque.jpg".into(),
    }));
    let (_dir_b, core_b) = make_core(Some(reg_b));
    let mut rx_b = core_b.events.subscribe();
    let res_b = core_b
        .run_agent_turn(
            AgentTurnConfig::new(
                "sb",
                "tb",
                test_descriptor(url_b, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("show me a picture of a macaque")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(res_b.final_answer.contains("real.example.com"));
    let mut saw_phantom_nudge = false;
    while let Some(ev) = rx_b.try_recv() {
        if matches!(ev.event, CoreEvent::Nudge { ref reason, .. } if reason == "phantom_image") {
            saw_phantom_nudge = true;
        }
    }
    assert!(saw_phantom_nudge);
}

/// A reply with nothing in it is asked again once, and the turn carries on.
#[tokio::test]
async fn an_empty_reply_is_asked_again() {
    let (base_url, _) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (StatusCode::OK, sse_stream(&[], "stop", Some(usage(20, 0)))),
        _ => (StatusCode::OK, sse_text(&["Here is the answer."])),
    })
    .await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();
    let res = core
        .run_agent_turn(
            AgentTurnConfig::new(
                "s-empty",
                "t-empty",
                test_descriptor(base_url, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("hello")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.final_answer, "Here is the answer.");
    let mut nudged = false;
    while let Some(ev) = rx.try_recv() {
        if matches!(ev.event, CoreEvent::Nudge { ref reason, .. } if reason == "empty_reply") {
            nudged = true;
        }
    }
    assert!(nudged);
}

/// A model that keeps sending nothing ends the turn with an error, not with
/// an empty answer that reads as a finished turn.
#[tokio::test]
async fn a_turn_that_stays_empty_ends_with_an_error() {
    let (base_url, _) = spawn_scripted_llm_with_status(|_, _| {
        (StatusCode::OK, sse_stream(&[], "stop", Some(usage(20, 0))))
    })
    .await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();
    let res = core
        .run_agent_turn(
            AgentTurnConfig::new(
                "s-blank",
                "t-blank",
                test_descriptor(base_url, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("hello")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await;
    assert!(res.is_err(), "an empty answer fails the turn");

    let mut errors = Vec::new();
    while let Some(ev) = rx.try_recv() {
        match ev.event {
            CoreEvent::TurnError { message, .. } => errors.push(message),
            CoreEvent::TurnComplete { .. } => panic!("an empty turn does not complete"),
            _ => {}
        }
    }
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("empty reply"), "{}", errors[0]);
}

/// A reply cut off at the output limit with only reasoning in it.
fn sse_thinking_cut_off() -> String {
    sse_stream(
        &[json!({ "reasoning_content": "Let me draft every file first..." })],
        "length",
        Some(usage(20, 8192)),
    )
}

/// A reply that ran out of room while thinking is asked to act, not sent to
/// a tool-less synthesis that would only think again.
#[tokio::test]
async fn a_reply_cut_off_while_thinking_is_asked_to_act() {
    let (base_url, recorded) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (StatusCode::OK, sse_thinking_cut_off()),
        _ => (StatusCode::OK, sse_text(&["Wrote the first file."])),
    })
    .await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();
    let res = core
        .run_agent_turn(
            AgentTurnConfig::new(
                "s-cut",
                "t-cut",
                test_descriptor(base_url, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("write the game")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.final_answer, "Wrote the first file.");
    let second = serde_json::to_string(&recorded.lock().unwrap()[1]["messages"]).unwrap();
    assert!(second.contains("ran out of room while you were still thinking"));
    let mut nudged = false;
    while let Some(ev) = rx.try_recv() {
        if matches!(ev.event, CoreEvent::Nudge { ref reason, .. } if reason == "thinking_cutoff") {
            nudged = true;
        }
    }
    assert!(nudged);
}

/// Claude's thinking summary arrives when its block ends, so a reply cut off
/// while thinking is blank. It is still asked to act, and a turn with no step
/// limit is never told it used up a tool budget.
#[tokio::test]
async fn a_blank_reply_cut_off_at_the_limit_is_asked_to_act_and_told_of_no_budget() {
    let (base_url, recorded) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0..=2 => (
            StatusCode::OK,
            sse_stream(&[], "length", Some(usage(20, 8192))),
        ),
        _ => (StatusCode::OK, sse_text(&["The sprites are done."])),
    })
    .await;
    let (_dir, core) = make_core(None);
    let mut cfg = AgentTurnConfig::new(
        "s-blank-cut",
        "t-blank-cut",
        test_descriptor(base_url, ModelCapabilityTier::Medium),
    );
    cfg.max_iterations = None;
    let res = core
        .run_agent_turn(
            cfg,
            vec![ChatMessage::user("write the game")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.final_answer, "The sprites are done.");
    let calls = recorded.lock().unwrap();
    assert_eq!(calls.len(), 4);
    let second = serde_json::to_string(&calls[1]["messages"]).unwrap();
    assert!(second.contains("ran out of room while you were still thinking"));
    let last = serde_json::to_string(&calls[3]["messages"]).unwrap();
    assert!(last.contains("Your last reply had no answer in it"));
    assert!(!last.contains("budget"), "{last}");
}

/// A model that only ever thinks until the limit ends the turn with an error
/// that says so.
#[tokio::test]
async fn a_turn_that_only_thinks_ends_with_an_error() {
    let (base_url, _) =
        spawn_scripted_llm_with_status(|_, _| (StatusCode::OK, sse_thinking_cut_off())).await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();
    let res = core
        .run_agent_turn(
            AgentTurnConfig::new(
                "s-think",
                "t-think",
                test_descriptor(base_url, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("write the game")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await;
    assert!(res.is_err(), "a turn with nothing written fails");

    let mut errors = Vec::new();
    let mut nudges = 0;
    while let Some(ev) = rx.try_recv() {
        match ev.event {
            CoreEvent::TurnError { message, .. } => errors.push(message),
            CoreEvent::Nudge { reason, .. } if reason == "thinking_cutoff" => nudges += 1,
            CoreEvent::TurnComplete { .. } => panic!("an empty turn does not complete"),
            _ => {}
        }
    }
    assert_eq!(nudges, 2);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("thinking"), "{}", errors[0]);
}

/// Steering waiting when a round starts goes into it, and the window is told
/// how many messages went in.
#[tokio::test]
async fn steering_taken_into_a_round_is_announced() {
    let (base_url, _) = spawn_scripted_llm_with_status(|_, _| {
        (StatusCode::OK, sse_text(&["Switched to the sprite sheet."]))
    })
    .await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();
    let cfg = AgentTurnConfig::new(
        "s-steer",
        "t-steer",
        test_descriptor(base_url, ModelCapabilityTier::Medium),
    );
    cfg.steering.push("use the sprite sheet");
    cfg.steering.push("and keep it small");
    core.run_agent_turn(
        cfg,
        vec![ChatMessage::user("make sprites")],
        Arc::new(HeadlessInteractionDelegate),
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();

    let mut taken = Vec::new();
    while let Some(ev) = rx.try_recv() {
        if let CoreEvent::SteeringTaken { count, turn_id, .. } = ev.event {
            taken.push((turn_id, count));
        }
    }
    assert_eq!(taken, vec![("t-steer".to_string(), 2)]);
}

/// A turn whose final answer fails still ends: a view that waits for the
/// turn's end (the Shell tab's prompt) would otherwise wait forever.
#[tokio::test]
async fn a_failed_final_synthesis_ends_the_turn_with_an_error() {
    let (base_url, _) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (
            StatusCode::OK,
            sse_tool_calls(&[("c1", "haruspex_docs", json!({ "page": "getting-started" }))]),
        ),
        _ => (
            StatusCode::BAD_REQUEST,
            json!({ "error": { "message": "the server refused" } }).to_string(),
        ),
    })
    .await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();

    let mut cfg = AgentTurnConfig::new(
        "s-synth",
        "t-synth",
        test_descriptor(base_url, ModelCapabilityTier::Medium),
    );
    cfg.max_iterations = Some(1);
    let res = core
        .run_agent_turn(
            cfg,
            vec![ChatMessage::user("read the guide")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await;
    assert!(res.is_err(), "the synthesis failed, so the turn fails");

    let mut errors = 0;
    while let Some(ev) = rx.try_recv() {
        match ev.event {
            CoreEvent::TurnError { turn_id, .. } if turn_id == "t-synth" => errors += 1,
            CoreEvent::TurnComplete { .. } => panic!("a failed turn does not complete"),
            _ => {}
        }
    }
    assert_eq!(errors, 1);
}

#[tokio::test]
async fn context_overflow_retries_during_final_synthesis_and_force_final_preserves_tools() {
    // Overflow retry during final synthesis.
    let (url_ov, _) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (
            StatusCode::BAD_REQUEST,
            json!({
                "error": {
                    "type": "exceed_context_size_error",
                    "message": "request exceeds the available context size",
                    "n_prompt_tokens": 9000,
                    "n_ctx": 8192
                }
            })
            .to_string(),
        ),
        _ => (StatusCode::OK, sse_text(&["Recovered after overflow."])),
    })
    .await;
    let (_d1, core_ov) = make_core(None);
    let res_ov = core_ov
        .run_agent_turn(
            AgentTurnConfig::new(
                "sov",
                "tov",
                test_descriptor(url_ov, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("long prompt")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res_ov.final_answer, "Recovered after overflow.");

    // force_final_tool preserves the full `tools` list on the wire.
    let (url_ff, recorded_ff) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (StatusCode::OK, sse_text(&["Investigating..."])),
        _ => (
            StatusCode::OK,
            sse_tool_calls(&[("cf", "submit_findings", json!({}))]),
        ),
    })
    .await;
    let mut reg_ff = default_tool_registry();
    reg_ff.register_native(Arc::new(StubTool {
        name: "submit_findings",
        family: "audit",
        deferred: false,
        parallel_safe: false,
        output: "submitted".into(),
    }));
    let (_d2, core_ff) = make_core(Some(reg_ff));
    let mut cfg_ff = AgentTurnConfig::new(
        "sff",
        "tff",
        test_descriptor(url_ff, ModelCapabilityTier::Medium),
    );
    cfg_ff.force_final_tool = Some("submit_findings".into());

    let res_ff = core_ff
        .run_agent_turn(
            cfg_ff,
            vec![ChatMessage::user("audit repo")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res_ff.tool_calls_executed, 1);
    let reqs = recorded_ff.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    let first_tools_len = reqs[0]["tools"].as_array().unwrap().len();
    let forced_tools_len = reqs[1]["tools"].as_array().unwrap().len();
    assert_eq!(first_tools_len, forced_tools_len);
    assert_eq!(
        reqs[1]["tool_choice"]["function"]["name"],
        "submit_findings"
    );
}

#[tokio::test]
async fn concurrent_turns_isolate_interaction_delegates_and_external_delegate_runs_python() {
    let (base_url, _) = spawn_scripted_llm_with_status(|idx, body| {
        let has_tool_result = body["messages"]
            .as_array()
            .map(|arr| arr.iter().any(|m| m["role"] == "tool"))
            .unwrap_or(false);
        if !has_tool_result {
            if body["messages"][0]["content"] == "python" {
                (
                    StatusCode::OK,
                    sse_tool_calls(&[(
                        "cp",
                        "build_pptx",
                        json!({ "spec": { "title": "deck42" } }),
                    )]),
                )
            } else {
                let q = body["messages"][0]["content"].as_str().unwrap_or("q");
                (
                    StatusCode::OK,
                    sse_tool_calls(&[(
                        if idx % 2 == 0 { "cq1" } else { "cq2" },
                        "ask_user_question",
                        json!({ "question": q }),
                    )]),
                )
            }
        } else {
            let last_tool = body["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_str()
                .unwrap_or("")
                .to_string();
            (StatusCode::OK, sse_text(&[&last_tool]))
        }
    })
    .await;

    let (_dir, core) = make_core(None);
    let core = Arc::new(core);
    core.set_external_delegate(Some(Arc::new(MockExternalDelegate)));

    let c1 = core.clone();
    let u1 = base_url.clone();
    let t1 = tokio::spawn(async move {
        c1.run_agent_turn(
            AgentTurnConfig::new(
                "s-a",
                "t-a",
                test_descriptor(u1, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("qA")],
            Arc::new(TaggedInteractionDelegate { tag: "A".into() }),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap()
    });

    let c2 = core.clone();
    let u2 = base_url.clone();
    let t2 = tokio::spawn(async move {
        c2.run_agent_turn(
            AgentTurnConfig::new(
                "s-b",
                "t-b",
                test_descriptor(u2, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("qB")],
            Arc::new(TaggedInteractionDelegate { tag: "B".into() }),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap()
    });

    let c3 = core.clone();
    let t3 = tokio::spawn(async move {
        c3.run_agent_turn(
            AgentTurnConfig::new(
                "s-py",
                "t-py",
                test_descriptor(base_url, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("python")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap()
    });

    let (r1, r2, r3) = tokio::join!(t1, t2, t3);
    assert_eq!(r1.unwrap().final_answer, "answer-from-A:qA");
    assert_eq!(r2.unwrap().final_answer, "answer-from-B:qB");
    assert_eq!(r3.unwrap().final_answer, "pptx_ok: deck42");
}

/// A registry with one terminal tool and one ordinary tool, each of which
/// would say so if it ran.
fn registry_with_shell_and_notes() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register_native(Arc::new(StubTool {
        name: "type_into_terminal",
        family: "shell",
        deferred: false,
        parallel_safe: false,
        output: "TERMINAL RAN".into(),
    }));
    registry.register_native(Arc::new(StubTool {
        name: "read_notes",
        family: "fs",
        deferred: false,
        parallel_safe: false,
        output: "NOTES RAN".into(),
    }));
    registry
}

/// Run one turn in which the model calls `tool`, and return every tool result.
async fn tool_results_for(
    tool: &'static str,
    configure: impl FnOnce(&mut AgentTurnConfig),
) -> String {
    let (base_url, _) = spawn_scripted_llm_with_status(move |idx, _| match idx {
        0 => (StatusCode::OK, sse_tool_calls(&[("c1", tool, json!({}))])),
        _ => (StatusCode::OK, sse_text(&["Done."])),
    })
    .await;
    let (_dir, core) = make_core(Some(registry_with_shell_and_notes()));
    let mut cfg = AgentTurnConfig::new(
        "gate",
        "gate-turn",
        test_descriptor(base_url, ModelCapabilityTier::Medium),
    );
    configure(&mut cfg);
    let res = core
        .run_agent_turn(
            cfg,
            vec![ChatMessage::user("go")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    res.messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.text())
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_tool_the_profile_was_never_offered_does_not_run() {
    // Chat turns are not offered the terminal, and naming it anyway gets nowhere.
    let chat = tool_results_for("type_into_terminal", |_| {}).await;
    assert!(chat.contains("not permitted"), "got: {chat}");
    assert!(!chat.contains("TERMINAL RAN"));

    let job = tool_results_for("type_into_terminal", |cfg| {
        cfg.profile = ToolModeProfile::Job;
    })
    .await;
    assert!(!job.contains("TERMINAL RAN"), "got: {job}");

    let guest = tool_results_for("read_notes", |cfg| {
        cfg.profile = ToolModeProfile::Guest;
    })
    .await;
    assert!(!guest.contains("NOTES RAN"), "got: {guest}");

    // The same call in a profile that has the terminal goes through.
    let shell = tool_results_for("type_into_terminal", |cfg| {
        cfg.profile = ToolModeProfile::Shell;
    })
    .await;
    assert!(shell.contains("TERMINAL RAN"), "got: {shell}");
}

#[tokio::test]
async fn an_explicit_tool_list_is_exhaustive() {
    let none = tool_results_for("read_notes", |cfg| {
        cfg.override_tools = Some(Vec::new());
    })
    .await;
    assert!(none.contains("not permitted"), "got: {none}");
    assert!(!none.contains("NOTES RAN"));

    let listed = tool_results_for("read_notes", |cfg| {
        cfg.override_tools = Some(vec![ToolDefinition::function(
            "read_notes",
            "stub tool",
            json!({ "type": "object", "properties": {} }),
        )]);
    })
    .await;
    assert!(listed.contains("NOTES RAN"), "got: {listed}");
}

#[tokio::test]
async fn record_only_tools_never_reach_the_registry() {
    // A caller-supplied schema named after a real tool is still only a schema.
    let recorded = tool_results_for("read_notes", |cfg| {
        cfg.override_tools = Some(vec![ToolDefinition::function(
            "read_notes",
            "caller's schema",
            json!({ "type": "object", "properties": {} }),
        )]);
        cfg.record_only_tools = true;
    })
    .await;
    assert!(recorded.contains("Submitted."), "got: {recorded}");
    assert!(!recorded.contains("NOTES RAN"));
}

#[tokio::test]
async fn a_tool_switched_off_in_settings_is_not_offered_and_does_not_run() {
    use haruspex_core::settings::{put_section_value, section_for_app_key};

    let (base_url, recorded) = spawn_scripted_llm_with_status(move |idx, _| match idx {
        0 => (
            StatusCode::OK,
            sse_tool_calls(&[("c1", "run_snake", json!({}))]),
        ),
        _ => (StatusCode::OK, sse_text(&["Done."])),
    })
    .await;
    let mut registry = ToolRegistry::new();
    registry.register_native(Arc::new(StubTool {
        name: "run_snake",
        family: "python",
        deferred: false,
        parallel_safe: false,
        output: "PYTHON RAN".into(),
    }));
    let (_dir, core) = make_core(Some(registry));
    put_section_value(
        &core.db,
        section_for_app_key("sandboxEnabled"),
        &json!({ "sandboxEnabled": false }),
    )
    .unwrap();

    let res = core
        .run_agent_turn(
            AgentTurnConfig::new(
                "off",
                "off-turn",
                test_descriptor(base_url, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("go")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let offered = serde_json::to_string(&recorded.lock().unwrap()[0]["tools"]).unwrap();
    assert!(!offered.contains("run_snake"), "offered: {offered}");
    let results: String = res
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.text())
        .collect();
    assert!(results.contains("not permitted"), "got: {results}");
    assert!(!results.contains("PYTHON RAN"));
}

struct KeepWholeTool;

#[async_trait]
impl NativeTool for KeepWholeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function("long_report", "stub", json!({ "type": "object" }))
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "long_report".into(),
            family: "core".into(),
            deferred_on_lean: false,
            parallel_safe: false,
        }
    }

    async fn execute(&self, _args: Value, _ctx: &ToolExecContext) -> ToolOutput {
        let mut out = ToolOutput::ok(format!(
            "the start… [recall_result with id \"{}\" reads it all]",
            haruspex_core::tools::delegates::RECALL_ID_SLOT
        ));
        out.keep_whole = Some(Box::new((
            "delegate(callers)".into(),
            "the whole report".into(),
        )));
        out
    }
}

#[tokio::test]
async fn a_result_that_keeps_its_whole_text_names_the_id_that_reads_it_back() {
    let (base_url, recorded) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (
            StatusCode::OK,
            sse_tool_calls(&[("c1", "long_report", json!({}))]),
        ),
        1 => (
            StatusCode::OK,
            sse_tool_calls(&[("c2", "recall_result", json!({ "id": "r1" }))]),
        ),
        _ => (StatusCode::OK, sse_text(&["Read it."])),
    })
    .await;
    let mut reg = default_tool_registry();
    reg.register_native(Arc::new(KeepWholeTool));
    let (_dir, core) = make_core(Some(reg));
    let res = core
        .run_agent_turn(
            AgentTurnConfig::new(
                "s9",
                "t9",
                test_descriptor(base_url, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("go")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.final_answer, "Read it.");
    let texts: Vec<String> = res.messages.iter().map(|m| m.text()).collect();
    assert!(texts
        .iter()
        .any(|t| t == "the start… [recall_result with id \"r1\" reads it all]"));
    assert!(texts.iter().any(|t| t.contains(
        "recall_result id=\"r1\" (delegate(callers)), lines 1–1 of 1:\n\nthe whole report"
    )));
    drop(recorded);
}

struct CallIdTool;

#[async_trait]
impl NativeTool for CallIdTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function("which_call", "stub", json!({ "type": "object" }))
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "which_call".into(),
            family: "core".into(),
            deferred_on_lean: false,
            parallel_safe: true,
        }
    }

    async fn execute(&self, _args: Value, _ctx: &ToolExecContext) -> ToolOutput {
        let id = haruspex_core::agent::iteration::current_tool_call_id().unwrap_or_default();
        if let Some(progress) = haruspex_core::agent::iteration::current_step_progress() {
            progress.report(&format!("working on {id}"));
        }
        ToolOutput::ok(format!("call={id}"))
    }
}

#[tokio::test]
async fn a_tool_knows_the_id_of_the_call_it_answers_alone_or_in_a_batch() {
    let (base_url, _) = spawn_scripted_llm_with_status(|idx, _| match idx {
        0 => (
            StatusCode::OK,
            sse_tool_calls(&[("solo", "which_call", json!({}))]),
        ),
        1 => (
            StatusCode::OK,
            sse_tool_calls(&[
                ("a1", "which_call", json!({})),
                ("b2", "which_call", json!({})),
            ]),
        ),
        _ => (StatusCode::OK, sse_text(&["ok"])),
    })
    .await;
    let mut reg = default_tool_registry();
    reg.register_native(Arc::new(CallIdTool));
    let (_dir, core) = make_core(Some(reg));
    let mut rx = core.events.subscribe();
    let res = core
        .run_agent_turn(
            AgentTurnConfig::new(
                "s10",
                "t10",
                test_descriptor(base_url, ModelCapabilityTier::Medium),
            ),
            vec![ChatMessage::user("go")],
            Arc::new(HeadlessInteractionDelegate),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let texts: Vec<String> = res.messages.iter().map(|m| m.text()).collect();
    for want in ["call=solo", "call=a1", "call=b2"] {
        assert!(
            texts.iter().any(|t| t.starts_with(want)),
            "{want}: {texts:?}"
        );
    }
    assert_eq!(
        haruspex_core::agent::iteration::current_tool_call_id(),
        None
    );
    // Each call's progress line went on its own step, which still runs.
    let mut lines = Vec::new();
    while let Some(ev) = rx.try_recv() {
        if let CoreEvent::ToolStep {
            step_id,
            status,
            detail,
            label,
            ..
        } = ev.event
        {
            if status == "progress" {
                assert_eq!(label.as_deref(), Some("which_call"));
                lines.push((step_id, detail.unwrap_or_default()));
            }
        }
    }
    lines.sort();
    let want: Vec<(String, String)> = ["a1", "b2", "solo"]
        .iter()
        .map(|id| (id.to_string(), format!("working on {id}")))
        .collect();
    assert_eq!(lines, want);
    assert!(haruspex_core::agent::iteration::current_step_progress().is_none());
}

/// Run one turn that asks "go" on `core` with `descriptor`.
async fn run_turn(
    core: &HaruspexCore,
    cfg: AgentTurnConfig,
    interaction: Arc<dyn InteractionDelegate>,
    cancel: CancellationToken,
) -> Result<haruspex_core::agent::AgentTurnResult, haruspex_core::inference::InferenceError> {
    core.run_agent_turn(
        cfg,
        vec![ChatMessage::user("go")],
        interaction,
        None,
        cancel,
    )
    .await
}

fn cut_text(text: &str) -> String {
    sse_stream(&[text_delta(text)], "length", Some(usage(20, 8192)))
}

fn medium(base_url: String) -> AgentTurnConfig {
    AgentTurnConfig::new(
        "s",
        "t",
        test_descriptor(base_url, ModelCapabilityTier::Medium),
    )
}

#[tokio::test]
async fn an_answer_cut_at_the_limit_goes_on_as_one_answer() {
    let (base_url, recorded) = spawn_scripted_llm_with_status(|idx, _| {
        (
            StatusCode::OK,
            match idx {
                0 => cut_text("One, tw"),
                1 => cut_text("o, thr"),
                _ => sse_text(&["ee."]),
            },
        )
    })
    .await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();
    let mut cfg = medium(base_url);
    let transcript = haruspex_core::agent::TurnTranscript::new();
    cfg.transcript = Some(transcript.clone());
    let done = run_turn(
        &core,
        cfg,
        Arc::new(HeadlessInteractionDelegate),
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(done.final_answer, "One, two, three.");
    assert_eq!(done.stop_reason, None);
    let asked = recorded.lock().unwrap()[1]["messages"].clone();
    assert_eq!(asked[1]["content"], "One, tw");
    assert!(asked[2]["content"].as_str().unwrap().contains("cut off"));
    // Kept as the one answer it is.
    let said: Vec<String> = done.messages.iter().map(|m| m.text()).collect();
    assert_eq!(said, ["go", "One, two, three."]);
    let kept: Vec<String> = transcript.appended().iter().map(|m| m.text()).collect();
    assert_eq!(kept, ["One, two, three."]);
    // A view starts a round's text again when one starts.
    let mut rounds = 0;
    while let Some(ev) = rx.try_recv() {
        rounds += usize::from(matches!(ev.event, CoreEvent::ToolRoundStart { .. }));
    }
    assert_eq!(rounds, 1);
}

#[tokio::test]
async fn an_answer_still_cut_after_five_more_replies_says_so() {
    let (base_url, recorded) =
        spawn_scripted_llm_with_status(|_, _| (StatusCode::OK, cut_text("more "))).await;
    let (_dir, core) = make_core(None);
    let mut cfg = medium(base_url);
    let run = |cfg| {
        run_turn(
            &core,
            cfg,
            Arc::new(HeadlessInteractionDelegate),
            CancellationToken::new(),
        )
    };
    let done = run(cfg.clone()).await.unwrap();
    assert_eq!(recorded.lock().unwrap().len(), 6);
    assert_eq!(done.final_answer, "more ".repeat(6).trim_end());
    assert_eq!(done.stop_reason.as_deref(), Some("length"));

    // No step left to go on with: what there is, and the reason.
    cfg.max_iterations = Some(1);
    let done = run(cfg).await.unwrap();
    assert_eq!(done.final_answer, "more");
    assert_eq!(done.stop_reason.as_deref(), Some("length"));
}

/// Presses Stop when it runs, and counts its runs.
struct StopTool {
    name: &'static str,
    parallel_safe: bool,
    cancel: CancellationToken,
    runs: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl NativeTool for StopTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(self.name, "stub", json!({ "type": "object" }))
    }
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: self.name.into(),
            family: "core".into(),
            deferred_on_lean: false,
            parallel_safe: self.parallel_safe,
        }
    }
    async fn execute(&self, _args: Value, _ctx: &ToolExecContext) -> ToolOutput {
        self.runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.cancel.cancel();
        ToolOutput::ok("ran")
    }
}

#[tokio::test]
async fn stop_keeps_the_rest_of_a_replys_calls_from_running() {
    for parallel_safe in [false, true] {
        let (base_url, recorded) = spawn_scripted_llm_with_status(|_, _| {
            (
                StatusCode::OK,
                sse_tool_calls(&[
                    ("a", "press_stop", json!({})),
                    ("b", "press_stop", json!({})),
                ]),
            )
        })
        .await;
        let cancel = CancellationToken::new();
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut registry = ToolRegistry::new();
        registry.register_native(Arc::new(StopTool {
            name: "press_stop",
            parallel_safe,
            cancel: cancel.clone(),
            runs: runs.clone(),
        }));
        let (_dir, core) = make_core(Some(registry));
        let ended = run_turn(
            &core,
            medium(base_url),
            Arc::new(HeadlessInteractionDelegate),
            cancel,
        )
        .await;
        assert!(ended.is_err());
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(recorded.lock().unwrap().len(), 1);
    }
}

/// Answers a pause with a picture and no words.
struct PictureAtPause;

#[async_trait]
impl InteractionDelegate for PictureAtPause {
    async fn ask_user(
        &self,
        _req: UserQuestionRequest,
        _cancel: CancellationToken,
    ) -> Result<String, String> {
        Err("not asked".into())
    }
    async fn request_approval(
        &self,
        _req: ApprovalRequest,
        _cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }
    async fn request_checkpoint(
        &self,
        _req: CheckpointRequest,
        _cancel: CancellationToken,
    ) -> Result<CheckpointDecision, String> {
        // As the window's reply arrives.
        Ok(serde_json::from_value(json!({
            "action": "continue", "extraSteps": 2, "images": ["data:image/png;base64,AAAA"]
        }))
        .unwrap())
    }
    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        _cancel: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        Ok(ReviewEditorResponse {
            accepted: true,
            payload: req.payload,
        })
    }
    async fn resolve_file_conflict(
        &self,
        _req: FileConflictRequest,
        _cancel: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        Ok(FileConflictDecision::Overwrite)
    }
}

#[tokio::test]
async fn a_picture_sent_at_a_pause_reaches_the_model() {
    let (base_url, recorded) = spawn_scripted_llm_with_status(|idx, _| {
        (
            StatusCode::OK,
            match idx {
                0 => sse_tool_calls(&[("a", "look", json!({}))]),
                _ => sse_text(&["Like that, then."]),
            },
        )
    })
    .await;
    let mut registry = ToolRegistry::new();
    registry.register_native(Arc::new(StubTool {
        name: "look",
        family: "core",
        deferred: false,
        parallel_safe: false,
        output: "seen".into(),
    }));
    let (_dir, core) = make_core(Some(registry));
    let mut cfg = medium(base_url);
    cfg.max_iterations = Some(1);
    run_turn(
        &core,
        cfg,
        Arc::new(PictureAtPause),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let last = recorded.lock().unwrap()[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .cloned()
        .unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(
        last["content"],
        json!([{ "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }])
    );
}

#[tokio::test]
async fn a_call_with_broken_arguments_is_asked_for_again() {
    let (base_url, recorded) = spawn_scripted_llm_with_status(|idx, _| {
        let broken = json!({ "tool_calls": [
            { "index": 0, "id": "a", "function": { "name": "look", "arguments": "{}" } },
            { "index": 1, "id": "b", "function": { "name": "look", "arguments": "{\"url\": " } }
        ] });
        (
            StatusCode::OK,
            match idx {
                0 => sse_stream(&[broken], "tool_calls", None),
                1 => sse_tool_calls(&[("c", "look", json!({}))]),
                _ => sse_text(&["Done."]),
            },
        )
    })
    .await;
    let mut registry = ToolRegistry::new();
    registry.register_native(Arc::new(StubTool {
        name: "look",
        family: "core",
        deferred: false,
        parallel_safe: true,
        output: "seen".into(),
    }));
    let (_dir, core) = make_core(Some(registry));
    let done = run_turn(
        &core,
        medium(base_url),
        Arc::new(HeadlessInteractionDelegate),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(done.final_answer, "Done.");
    assert_eq!(done.tool_calls_executed, 1);
    let told = recorded.lock().unwrap()[1]["messages"][1]["content"].to_string();
    assert!(told.contains("arguments of look"), "{told}");
}

#[tokio::test]
async fn lean_mode_is_not_offered_recall_result() {
    for lean in [false, true] {
        let (base_url, recorded) =
            spawn_scripted_llm_with_status(|_, _| (StatusCode::OK, sse_text(&["Hi."]))).await;
        let (_dir, core) = make_core(None);
        haruspex_core::settings::put_section_value(
            &core.db,
            haruspex_core::settings::SettingsSection::Ui,
            &json!({ "leanMode": lean }),
        )
        .unwrap();
        run_turn(
            &core,
            medium(base_url),
            Arc::new(HeadlessInteractionDelegate),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let tools = recorded.lock().unwrap()[0]["tools"].to_string();
        assert_eq!(tools.contains("recall_result"), !lean);
    }
}

/// A finished reply with reasoning and nothing else: no text, no call.
fn sse_only_reasons() -> String {
    sse_stream(
        &[json!({ "reasoning_content": "First I'll write the page, then the script." })],
        "stop",
        Some(usage(20, 40)),
    )
}

/// What a turn on `profile` did with a model that follows `script`.
struct Reasoned {
    result: haruspex_core::agent::AgentTurnResult,
    /// The bodies the model was sent.
    requests: Vec<Value>,
    /// How often the turn asked the model to go on after reasoning alone.
    asked: usize,
    /// The stop reason every client was told.
    told: Option<String>,
}

impl Reasoned {
    fn last_words(&self, request: usize) -> String {
        let messages = self.requests[request]["messages"].as_array().unwrap();
        messages.last().unwrap()["content"].to_string()
    }
}

/// Run a turn with one tool, `save_page`, and `submit_result` for a turn that
/// must end with it.
async fn reasoning_turn(
    profile: ToolModeProfile,
    lean: bool,
    change: impl FnOnce(&mut AgentTurnConfig),
    script: impl Fn(usize) -> String + Send + Sync + 'static,
) -> Reasoned {
    let (base_url, recorded) =
        spawn_scripted_llm_with_status(move |idx, _| (StatusCode::OK, script(idx))).await;
    let mut registry = ToolRegistry::new();
    for name in ["save_page", "submit_result"] {
        registry.register_native(Arc::new(StubTool {
            name,
            family: "core",
            deferred: false,
            parallel_safe: false,
            output: "ok".into(),
        }));
    }
    let (_dir, core) = make_core(Some(registry));
    haruspex_core::settings::put_section_value(
        &core.db,
        haruspex_core::settings::SettingsSection::Ui,
        &json!({ "leanMode": lean }),
    )
    .unwrap();
    let mut rx = core.events.subscribe();
    let mut cfg = medium(base_url);
    cfg.profile = profile;
    change(&mut cfg);
    let result = run_turn(
        &core,
        cfg,
        Arc::new(HeadlessInteractionDelegate),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    let (mut asked, mut told) = (0, None);
    while let Some(ev) = rx.try_recv() {
        match ev.event {
            CoreEvent::Nudge { reason, .. } if reason == "reasoning_only" => asked += 1,
            CoreEvent::TurnComplete { stop_reason, .. } => told = stop_reason,
            _ => {}
        }
    }
    let requests = recorded.lock().unwrap().clone();
    Reasoned {
        result,
        requests,
        asked,
        told,
    }
}

/// A Code turn whose model plans and then sends nothing is asked to go on,
/// and does the work. Lean mode changes nothing here.
#[tokio::test]
async fn a_code_turn_that_only_reasons_is_asked_to_go_on() {
    for lean in [false, true] {
        let turn = reasoning_turn(
            ToolModeProfile::Code,
            lean,
            |_| {},
            |idx| match idx {
                0 => sse_only_reasons(),
                1 => sse_tool_calls(&[("c1", "save_page", json!({}))]),
                _ => sse_text(&["The page is saved."]),
            },
        )
        .await;
        assert_eq!(turn.result.tool_calls_executed, 1, "lean {lean}");
        assert_eq!(turn.result.final_answer, "The page is saved.");
        assert_eq!((turn.asked, turn.told.clone()), (1, None));
        assert_eq!(turn.requests.len(), 3);
        assert!(turn.last_words(1).contains("only thinking in it"));
        assert!(turn.requests[1]["tools"].is_array(), "it can still act");
    }
}

/// A Code turn whose work is done answers when asked: no synthesis on top,
/// and nothing that says it stopped early.
#[tokio::test]
async fn a_finished_code_turn_that_only_reasons_answers_when_asked() {
    let turn = reasoning_turn(
        ToolModeProfile::Code,
        false,
        |_| {},
        |idx| match idx {
            0 => sse_tool_calls(&[("c1", "save_page", json!({}))]),
            1 => sse_only_reasons(),
            _ => sse_text(&["The page is saved."]),
        },
    )
    .await;
    assert_eq!(turn.result.final_answer, "The page is saved.");
    assert_eq!((turn.asked, turn.told), (1, None));
    assert_eq!(turn.result.stop_reason, None);
    assert_eq!(turn.requests.len(), 3);
}

/// Asked twice and no more, however much it does in between: then the answer
/// is written with no tools, and the turn still ends as a finished one.
#[tokio::test]
async fn a_code_turn_that_keeps_reasoning_stops_asking_and_writes_its_answer() {
    let always = reasoning_turn(
        ToolModeProfile::Code,
        false,
        |_| {},
        |idx| match idx {
            0..=2 => sse_only_reasons(),
            _ => sse_text(&["Nothing is written yet."]),
        },
    )
    .await;
    let between = reasoning_turn(
        ToolModeProfile::Code,
        false,
        |_| {},
        |idx| match idx {
            0 | 2 | 4 => sse_only_reasons(),
            1 | 3 => sse_tool_calls(&[("c1", "save_page", json!({ "url": idx }))]),
            _ => sse_text(&["Nothing is written yet."]),
        },
    )
    .await;
    for (turn, calls) in [(always, 4), (between, 6)] {
        assert_eq!(turn.asked, 2);
        assert_eq!(turn.requests.len(), calls);
        assert!(turn.requests[calls - 1].get("tools").is_none());
        assert!(turn.last_words(calls - 1).contains("had no answer in it"));
        assert_eq!(turn.result.final_answer, "Nothing is written yet.");
        assert_eq!(turn.result.stop_reason, None);
        assert_eq!(turn.told, None);
    }
}

/// A turn that must end with a tool is asked to go on too, and only then
/// made to call it: a job's step would otherwise report work it never did.
#[tokio::test]
async fn a_code_turn_with_a_forced_final_tool_is_asked_before_it_is_forced() {
    let forced = |cfg: &mut AgentTurnConfig| cfg.force_final_tool = Some("submit_result".into());
    let works = reasoning_turn(ToolModeProfile::Code, false, forced, |idx| match idx {
        0 => sse_only_reasons(),
        1 => sse_tool_calls(&[("c1", "save_page", json!({}))]),
        _ => sse_tool_calls(&[("c2", "submit_result", json!({}))]),
    })
    .await;
    assert_eq!((works.asked, works.result.tool_calls_executed), (1, 2));
    assert!(works
        .requests
        .iter()
        .all(|r| r.get("tool_choice").is_none()));

    let never = reasoning_turn(ToolModeProfile::Code, false, forced, |idx| match idx {
        0..=2 => sse_only_reasons(),
        _ => sse_tool_calls(&[("c2", "submit_result", json!({}))]),
    })
    .await;
    assert_eq!((never.asked, never.requests.len()), (2, 4));
    assert_eq!(
        never.requests[3]["tool_choice"]["function"]["name"],
        "submit_result"
    );
    assert_eq!(never.result.tool_calls_executed, 1);
}

/// Nothing is asked of a turn with no round or money left for the reply, or
/// with no tool to call.
#[tokio::test]
async fn a_code_turn_with_nothing_left_to_go_on_with_is_not_asked() {
    type Change = fn(&mut AgentTurnConfig);
    let cases: [(&str, Change, Option<&str>); 3] = [
        (
            "rounds",
            |c| c.max_iterations = Some(1),
            Some("max_iterations"),
        ),
        ("money", |c| c.max_cost_usd = Some(0.0001), None),
        ("tools", |c| c.override_tools = Some(Vec::new()), None),
    ];
    for (left, change, stop) in cases {
        let turn = reasoning_turn(ToolModeProfile::Code, false, change, |idx| match idx {
            0 => {
                let mut spent = usage(20, 40);
                spent["cost"] = json!(0.01);
                let thought = json!({ "reasoning_content": "First the page." });
                sse_stream(&[thought], "stop", Some(spent))
            }
            _ => sse_text(&["Nothing is written yet."]),
        })
        .await;
        assert_eq!((turn.asked, turn.requests.len()), (0, 2), "{left}");
        assert_eq!(turn.result.stop_reason.as_deref(), stop, "{left}");
    }
}

/// Every other turn goes straight to its answer, as a finished turn: a chat
/// reply that stayed in the reasoning only needs writing out.
#[tokio::test]
async fn a_turn_outside_code_that_only_reasons_has_its_answer_written() {
    for profile in [
        ToolModeProfile::Chat,
        ToolModeProfile::Shell,
        ToolModeProfile::Job,
        ToolModeProfile::Guest,
    ] {
        let turn = reasoning_turn(
            profile,
            false,
            |_| {},
            |idx| match idx {
                0 => sse_only_reasons(),
                _ => sse_text(&["It is a prime."]),
            },
        )
        .await;
        assert_eq!(turn.asked, 0, "{profile:?}");
        assert_eq!(turn.requests.len(), 2, "{profile:?}");
        assert!(turn.requests[0]["tools"].is_array(), "{profile:?}");
        assert!(turn.requests[1].get("tools").is_none(), "{profile:?}");
        assert_eq!(turn.result.final_answer, "It is a prime.");
        assert_eq!((turn.result.stop_reason, turn.told), (None, None));
    }
}

/// Reasoning a server leaves in the text, as a think block, counts the same.
#[tokio::test]
async fn a_think_block_alone_counts_as_only_reasoning() {
    let turn = reasoning_turn(
        ToolModeProfile::Code,
        false,
        |_| {},
        |idx| match idx {
            0 => sse_text(&["<think>First the page.</think>\n\n"]),
            1 => sse_tool_calls(&[("c1", "save_page", json!({}))]),
            _ => sse_text(&["The page is saved."]),
        },
    )
    .await;
    assert_eq!((turn.asked, turn.result.tool_calls_executed), (1, 1));
}

/// Every web call fails, as it does when sites and engines refuse us.
#[tokio::test]
async fn a_run_of_failed_web_calls_does_not_stop_the_turn() {
    let (base_url, _) = spawn_scripted_llm_with_status(|idx, _| {
        let url = format!("https://example.com/{idx}");
        let reply = match idx {
            0..=8 => match idx % 3 {
                0 => sse_tool_calls(&[("a", "web_search", json!({ "query": url }))]),
                1 => sse_tool_calls(&[("a", "fetch_url", json!({ "url": url }))]),
                _ => sse_tool_calls(&[("a", "research_url", json!({ "url": url }))]),
            },
            _ => sse_text(&["Nothing would load."]),
        };
        (StatusCode::OK, reply)
    })
    .await;
    let (_dir, core) = make_core(None);
    let mut rx = core.events.subscribe();
    let mut cfg = medium(base_url);
    cfg.max_iterations = Some(20);
    let done = run_turn(
        &core,
        cfg,
        Arc::new(HeadlessInteractionDelegate),
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert_eq!(done.stop_reason, None);
    assert_eq!(done.final_answer, "Nothing would load.");
    // They still show as failed.
    let mut failed = 0;
    while let Some(ev) = rx.try_recv() {
        failed += usize::from(
            matches!(ev.event, CoreEvent::ToolStep { ref status, .. } if status == "error"),
        );
    }
    assert_eq!(failed, 9);
}
