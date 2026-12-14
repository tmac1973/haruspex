//! Tools a turn's external delegate hosts (`ExternalToolDelegate::hosted_definitions`):
//! offered with the delegate's schema, run in the delegate even when the
//! registry has a tool of that name, and their pictures shown to a model that
//! can see.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use haruspex_core::agent::{AgentTurnConfig, AgentTurnResult, ChatMessage};
use haruspex_core::db::InstanceDb;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::tools::{
    ExternalToolDelegate, HeadlessInteractionDelegate, ModelImage, NativeTool, StepTask,
    ToolDefinition, ToolExecContext, ToolMeta, ToolOutput, ToolRegistry,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

const PICTURE: &str = "data:image/png;base64,AAAA";

/// The requests the mock model was sent, in order.
type Recorded = Arc<Mutex<Vec<Value>>>;

#[derive(Clone)]
struct MockLlm {
    calls: Arc<AtomicUsize>,
    recorded: Recorded,
}

fn sse(delta: Value, finish: &str) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "delta": delta, "finish_reason": null }] }),
        json!({
            "choices": [{ "delta": {}, "finish_reason": finish }],
            "usage": { "prompt_tokens": 20, "completion_tokens": 10, "total_tokens": 30 }
        })
    )
}

/// First asked, the model calls `look`; asked again, it answers.
async fn completions(State(llm): State<MockLlm>, Json(body): Json<Value>) -> impl IntoResponse {
    let turn = llm.calls.fetch_add(1, Ordering::SeqCst);
    llm.recorded.lock().unwrap().push(body);
    let payload = if turn == 0 {
        let call = json!({
            "index": 0,
            "id": "call-look",
            "type": "function",
            "function": { "name": "look", "arguments": "{\"at\":\"porch\"}" }
        });
        sse(json!({ "tool_calls": [call] }), "tool_calls")
    } else {
        sse(json!({ "content": "Seen." }), "stop")
    };
    (
        StatusCode::OK,
        [("content-type", "text/event-stream")],
        payload,
    )
}

async fn spawn_mock_llm() -> (String, Recorded) {
    let recorded = Recorded::default();
    let llm = MockLlm {
        calls: Arc::new(AtomicUsize::new(0)),
        recorded: recorded.clone(),
    };
    let app = Router::new()
        .route("/v1/chat/completions", post(completions))
        .with_state(llm);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), recorded)
}

fn descriptor(base_url: String, vision: bool) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-model".into(),
        calibration_key: Some("mock".into()),
        context_size: 8192,
        vision,
        qwen_tuning: false,
        sampling_family: None,
        discovered_sampling: None,
        reasoning_mode: ReasoningMode::None,
        reasoning_supported: false,
        reasoning_effort: None,
        allow_parallel: true,
        parallel_slots: Some(2),
        lane_model: None,
    }
}

/// The registry's own `look`: what runs when no delegate hosts one.
struct NativeLook;

#[async_trait]
impl NativeTool for NativeLook {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function("look", "the registry's look", json!({ "type": "object" }))
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "look".into(),
            // A family no Settings switch turns off, so only hosting and
            // the allowlist decide what these tests see.
            family: "files".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, _args: Value, _ctx: &ToolExecContext) -> ToolOutput {
        ToolOutput::ok("looked from Rust")
    }
}

/// A delegate bound to one turn, hosting `look`.
#[derive(Default)]
struct HostingDelegate {
    ran: Mutex<Vec<(String, Value)>>,
}

#[async_trait]
impl ExternalToolDelegate for HostingDelegate {
    fn supports(&self, tool_name: &str) -> bool {
        self.hosts(tool_name)
    }

    fn hosted_definitions(&self) -> Vec<ToolDefinition> {
        vec![ToolDefinition::function(
            "look",
            "the window's look",
            json!({ "type": "object", "properties": { "at": { "type": "string" } } }),
        )]
    }

    async fn execute(
        &self,
        _session_id: &str,
        tool_name: &str,
        args: Value,
        _cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        self.ran.lock().unwrap().push((tool_name.to_string(), args));
        Ok(ToolOutput {
            model_images: vec![ModelImage {
                label: "camera Porch".into(),
                data_url: PICTURE.into(),
            }],
            task: Some(Box::new(StepTask {
                task_id: "video-1".into(),
                label: "Making Porch".into(),
            })),
            ..ToolOutput::ok("looked from the window")
        })
    }
}

struct Run {
    result: AgentTurnResult,
    requests: Vec<Value>,
    delegate: Arc<HostingDelegate>,
}

/// One turn against the mock model, with `NativeLook` registered and a
/// `HostingDelegate` as the turn's external delegate.
async fn run_turn(vision: bool, configure: impl FnOnce(&mut AgentTurnConfig)) -> Run {
    let (base_url, recorded) = spawn_mock_llm().await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("test.db")).unwrap());
    let mut registry = ToolRegistry::new();
    registry.register_native(Arc::new(NativeLook));
    let mut cfg = HaruspexCoreConfig::headless(db, dir.path().join("models"));
    cfg.tools = Some(registry);
    let core = HaruspexCore::new(cfg);

    let delegate = Arc::new(HostingDelegate::default());
    let mut turn = AgentTurnConfig::new("s", "t", descriptor(base_url, vision));
    configure(&mut turn);
    let result = core
        .run_agent_turn(
            turn,
            vec![ChatMessage::user("who is at the door?")],
            Arc::new(HeadlessInteractionDelegate),
            Some(delegate.clone()),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let requests = recorded.lock().unwrap().clone();
    Run {
        result,
        requests,
        delegate,
    }
}

fn offered(request: &Value, name: &str) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter(|t| t["function"]["name"] == name)
                .map(|t| {
                    t["function"]["description"]
                        .as_str()
                        .unwrap_or("")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

fn tool_result(request: &Value) -> String {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .unwrap_or_default()
}

fn pictures(request: &Value) -> Vec<&Value> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user" && m["content"].is_array())
        .collect()
}

#[tokio::test]
async fn a_hosted_tool_replaces_the_registrys_and_runs_in_the_delegate() {
    let run = run_turn(true, |_| {}).await;

    // Offered once, with the delegate's schema rather than the registry's.
    assert_eq!(offered(&run.requests[0], "look"), ["the window's look"]);
    // Run by the delegate, with the model's arguments.
    let ran = run.delegate.ran.lock().unwrap().clone();
    assert_eq!(ran, [("look".to_string(), json!({ "at": "porch" }))]);
    assert_eq!(tool_result(&run.requests[1]), "looked from the window");
    assert_eq!(run.result.final_answer, "Seen.");
}

#[tokio::test]
async fn a_task_the_call_started_is_kept_on_its_step_as_a_card() {
    let run = run_turn(true, |_| {}).await;

    let step = run
        .result
        .tool_steps
        .iter()
        .find(|s| s.tool_name == "look")
        .unwrap();
    let artifacts = serde_json::to_value(step.artifacts.as_ref().unwrap()).unwrap();
    // The window's `{ kind: 'task' }` artifact, which `TaskCard` follows.
    assert_eq!(
        artifacts,
        json!([{ "kind": "task", "taskId": "video-1", "label": "Making Porch" }])
    );
}

#[tokio::test]
async fn a_tools_picture_follows_its_result_for_a_model_that_sees() {
    let run = run_turn(true, |_| {}).await;

    let messages = run.requests[1]["messages"].as_array().unwrap();
    let result_at = messages.iter().position(|m| m["role"] == "tool").unwrap();
    let picture = &messages[result_at + 1];
    assert_eq!(picture["role"], "user");
    let text = picture["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("[Images from your tool calls]"), "{text}");
    assert!(text.ends_with("1. camera Porch"), "{text}");
    assert_eq!(picture["content"][1]["image_url"]["url"], PICTURE);
}

#[tokio::test]
async fn a_model_that_cannot_see_is_sent_no_picture() {
    let run = run_turn(false, |_| {}).await;

    assert_eq!(tool_result(&run.requests[1]), "looked from the window");
    assert!(pictures(&run.requests[1]).is_empty());
}

#[tokio::test]
async fn a_turn_held_to_an_allowlist_is_offered_nothing_hosted() {
    let run = run_turn(true, |turn| {
        turn.tool_allowlist = Some(["look".to_string()].into());
    })
    .await;

    // The guest's `look` is the registry's, offered and run: the window's
    // tools are not for it, even under a name its list allows.
    assert_eq!(offered(&run.requests[0], "look"), ["the registry's look"]);
    assert_eq!(tool_result(&run.requests[1]), "looked from Rust");
    assert!(run.delegate.ran.lock().unwrap().is_empty());
}
