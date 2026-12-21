//! What the job tests share: a scripted model on a local port, a core and a
//! runner pointed at it, and the small helpers that make and await runs.

// Each test binary uses its own part of this module.
#![allow(dead_code)]

pub mod sse;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use haruspex_core::db::{InstanceDb, JobInput, JobRunWithSteps, JobStepInput, UserDb};
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::jobs::JobRunner;
use haruspex_core::scope::UserScope;
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

/// What the scripted model does with one request.
#[derive(Clone)]
pub enum Reply {
    /// Answer with this text.
    Text(String),
    /// Answer "Report for: <the last message>".
    Echo,
    /// Call this tool with these JSON arguments, and say nothing.
    ToolCall(&'static str, String),
    /// Fail the request.
    Error,
}

#[derive(Clone)]
pub struct MockLlm {
    /// Replies in order. Once they run out, every request gets `fallback`.
    pub script: Arc<Mutex<VecDeque<Reply>>>,
    fallback: Reply,
    /// The body of every request received.
    requests: Arc<Mutex<Vec<Value>>>,
    delay_ms: u64,
    /// Requests that have arrived, counted before their delay.
    received: Arc<AtomicUsize>,
    in_flight: Arc<AtomicUsize>,
    pub max_concurrent: Arc<AtomicUsize>,
}

impl MockLlm {
    /// The last message of request `index`, as the model saw it.
    pub fn prompt(&self, index: usize) -> String {
        last_message(&self.requests.lock().unwrap()[index])
    }

    /// The system prompt of request `index`.
    pub fn system_prompt(&self, index: usize) -> String {
        self.requests.lock().unwrap()[index]["messages"][0]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The body of request `index`, as it was sent.
    pub fn request(&self, index: usize) -> Value {
        self.requests.lock().unwrap()[index].clone()
    }

    /// How many requests have arrived, answered or not.
    pub fn received_count(&self) -> usize {
        self.received.load(Ordering::SeqCst)
    }

    /// How many requests are being answered now.
    pub fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }

    pub fn request_count(&self) -> usize {
        self.requests.lock().unwrap().len()
    }

    /// The names of the tools request `index` offered the model.
    pub fn tool_names(&self, index: usize) -> Vec<String> {
        self.requests.lock().unwrap()[index]["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|t| t["function"]["name"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether any request's last message contains `needle`.
    pub fn was_asked(&self, needle: &str) -> bool {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .any(|r| last_message(r).contains(needle))
    }
}

fn last_message(request: &Value) -> String {
    request["messages"]
        .as_array()
        .and_then(|m| m.last())
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
        .to_string()
}

async fn mock_handler(State(llm): State<MockLlm>, Json(body): Json<Value>) -> impl IntoResponse {
    llm.received.fetch_add(1, Ordering::SeqCst);
    let cur = llm.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
    llm.max_concurrent.fetch_max(cur, Ordering::SeqCst);
    if llm.delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(llm.delay_ms)).await;
    }
    llm.in_flight.fetch_sub(1, Ordering::SeqCst);

    let prompt = last_message(&body);
    llm.requests.lock().unwrap().push(body);
    let reply = llm
        .script
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or_else(|| llm.fallback.clone());
    let (delta, finish) = match reply {
        Reply::Text(text) => (sse::text_delta(&text), "stop"),
        Reply::Echo => (sse::text_delta(&format!("Report for: {prompt}")), "stop"),
        Reply::ToolCall(name, arguments) => (
            json!({ "tool_calls": [{
                "index": 0,
                "id": "call_1",
                "type": "function",
                "function": { "name": name, "arguments": arguments }
            }]}),
            "tool_calls",
        ),
        Reply::Error => {
            return (StatusCode::INTERNAL_SERVER_ERROR, "the model fell over").into_response()
        }
    };
    let sse = sse::sse_stream(&[delta], finish, Some(sse::usage(12, 8)));
    (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
}

/// Start a scripted model. `delay_ms` is how long each request takes.
pub async fn spawn_mock_llm(
    script: Vec<Reply>,
    fallback: Reply,
    delay_ms: u64,
) -> (BackendDescriptor, MockLlm) {
    let llm = MockLlm {
        script: Arc::new(Mutex::new(script.into())),
        fallback,
        requests: Arc::new(Mutex::new(Vec::new())),
        delay_ms,
        received: Arc::new(AtomicUsize::new(0)),
        in_flight: Arc::new(AtomicUsize::new(0)),
        max_concurrent: Arc::new(AtomicUsize::new(0)),
    };
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_handler))
        .with_state(llm.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let descriptor = BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url: format!("http://{addr}"),
        api_key: None,
        api_key_error: None,
        model_id: "mock-job-model".into(),
        calibration_key: Some("mock-job".into()),
        context_size: 32_768,
        vision: false,
        qwen_tuning: false,
        sampling_family: None,
        discovered_sampling: None,
        reasoning_mode: ReasoningMode::None,
        reasoning_supported: false,
        reasoning_effort: None,
        allow_parallel: true,
        parallel_slots: Some(4),
        model_reasoning: Default::default(),
        lane_model: None,
    };
    (descriptor, llm)
}

/// A database, a core, a runner pointed at a scripted model, and a folder.
pub struct Harness {
    pub dir: tempfile::TempDir,
    pub db: Arc<InstanceDb>,
    /// The instance's own user's tables, where the jobs are.
    pub user: UserDb,
    pub core: Arc<HaruspexCore>,
    pub runner: Arc<JobRunner>,
    pub llm: MockLlm,
    pub descriptor: BackendDescriptor,
}

impl Harness {
    /// The instance's own user, whose jobs these are.
    pub fn scope(&self) -> UserScope {
        self.core.scopes.local()
    }

    /// A fresh working folder inside the harness's own.
    pub fn workspace(&self, name: &str) -> std::path::PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }
}

/// Build a harness. `configure` may add services to the core's config.
pub async fn harness_with(
    script: Vec<Reply>,
    fallback: Reply,
    delay_ms: u64,
    configure: impl FnOnce(&mut HaruspexCoreConfig),
) -> Harness {
    let (descriptor, llm) = spawn_mock_llm(script, fallback, delay_ms).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("jobs.db")).unwrap());
    let mut config = HaruspexCoreConfig::headless(db.clone(), dir.path().join("models"));
    configure(&mut config);
    let core = Arc::new(HaruspexCore::new(config));
    let runner = Arc::new(JobRunner::new(core.clone()));
    runner.set_test_descriptor(Some(descriptor.clone()));
    Harness {
        dir,
        db,
        user: core.scopes.local().db,
        core,
        runner,
        llm,
        descriptor,
    }
}

pub fn job_input(name: &str, job_type: &str) -> JobInput {
    JobInput {
        name: name.into(),
        description: None,
        working_dir: String::new(),
        auto_approve_tools: true,
        job_type: job_type.into(),
        schedule_kind: "manual".into(),
        schedule_config: None,
        next_due_at: None,
        type_config: None,
        model_remote_base_url: None,
        model_remote_api_key: None,
        model_remote_model_id: None,
        model_remote_context_size: None,
        model_remote_vision_supported: None,
        model_remote_api_key_id: None,
        model_advanced: None,
        parent_job_id: None,
        parent_run_id: None,
    }
}

/// Make a job of `job_type` with a working folder, a config and step prompts.
pub fn make_job(
    db: &UserDb,
    job_type: &str,
    working_dir: Option<&std::path::Path>,
    config: Option<Value>,
    steps: &[&str],
) -> i64 {
    let mut input = job_input(job_type, job_type);
    input.description = Some(format!("A {job_type} brief"));
    input.working_dir = working_dir
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    input.type_config = config.map(|c| c.to_string());
    let job_id = db.create_job(&input).unwrap();
    if !steps.is_empty() {
        let steps: Vec<JobStepInput> = steps
            .iter()
            .map(|prompt| JobStepInput {
                prompt: (*prompt).into(),
                deep_research: false,
            })
            .collect();
        db.replace_job_steps(job_id, &steps).unwrap();
    }
    job_id
}

pub async fn wait_for_run(db: &UserDb, run_id: i64) -> JobRunWithSteps {
    for _ in 0..250 {
        let run = db.get_job_run(run_id).unwrap();
        if run.status != "queued" && run.status != "running" {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("run {run_id} did not finish in time");
}

/// Wait for `cond` to hold, checking every 10 ms; panic with `what` after
/// five seconds.
pub async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Run job `job_id` by hand and wait for it to end.
pub async fn run_job(h: &Harness, job_id: i64) -> JobRunWithSteps {
    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    wait_for_run(&h.user, run_id).await
}

pub fn result_of(run: &JobRunWithSteps) -> Value {
    serde_json::from_str(run.result_json.as_deref().expect("a stored result")).unwrap()
}

/// `haruspex_docs` that panics, as `fs_read_text` once did on a backwards
/// line range. Every kind of turn offers that tool.
pub struct PanickingDocs;

#[async_trait::async_trait]
impl haruspex_core::tools::NativeTool for PanickingDocs {
    fn definition(&self) -> haruspex_core::tools::ToolDefinition {
        haruspex_core::tools::ToolDefinition::function(
            "haruspex_docs",
            "panics",
            json!({ "type": "object", "properties": {} }),
        )
    }

    fn meta(&self) -> haruspex_core::tools::ToolMeta {
        haruspex_core::tools::ToolMeta {
            name: "haruspex_docs".into(),
            family: "docs".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(
        &self,
        _args: Value,
        _ctx: &haruspex_core::tools::ToolExecContext,
    ) -> haruspex_core::tools::ToolOutput {
        panic!("slice index starts at 99 but ends at 60");
    }
}

/// A headless core whose `haruspex_docs` panics.
pub fn core_whose_tool_panics(dir: &std::path::Path) -> Arc<HaruspexCore> {
    let db = Arc::new(InstanceDb::open(&dir.join("panic.db")).unwrap());
    let mut tools = haruspex_core::tools::native::default_tool_registry();
    tools.register_native(Arc::new(PanickingDocs));
    let mut config = HaruspexCoreConfig::headless(db, dir.join("models"));
    config.tools = Some(tools);
    Arc::new(HaruspexCore::new(config))
}

/// Whether a turn's error says it was the panic that ended it.
pub fn says_it_panicked(error: &str) -> bool {
    error.contains("internal error") && error.contains("slice index starts at 99")
}
