//! Integration tests for the 5 heavy multi-stage job pipelines in `haruspex-core`:
//! `autonomous_coding`, `guided_planning`, `asset_generation`, `model_generation`, `video_sequence`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use haruspex_core::db::{Database, JobInput};
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::jobs::JobRunner;
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, ExternalToolDelegate, FileConflictDecision,
    FileConflictRequest, HeadlessInteractionDelegate, InteractionDelegate, JobProposalRequest,
    PreviewRequest, ReviewEditorRequest, ReviewEditorResponse, ToolOutput, UserQuestionRequest,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

#[derive(Clone)]
struct MockState {
    recorded: Arc<Mutex<Vec<Value>>>,
    verify_calls: Arc<AtomicUsize>,
}

async fn mock_handler(
    State(state): State<MockState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    state.recorded.lock().unwrap().push(body.clone());
    let prompt = body["messages"]
        .as_array()
        .and_then(|arr| arr.last())
        .and_then(|m| m["content"].as_str())
        .unwrap_or("");
    let reply = if prompt.contains("Reply with `VERIFIED`") {
        let n = state.verify_calls.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            "Improved plan v2".to_string()
        } else {
            "VERIFIED".to_string()
        }
    } else {
        format!(
            "Output for: {}",
            prompt.chars().take(60).collect::<String>()
        )
    };
    let sse = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "delta": { "content": reply }, "finish_reason": null }] }),
        json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 10, "completion_tokens": 10, "total_tokens": 20 } })
    );
    (StatusCode::OK, [("content-type", "text/event-stream")], sse)
}

async fn spawn_mock_llm() -> (String, Arc<Mutex<Vec<Value>>>, Arc<AtomicUsize>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let verify_calls = Arc::new(AtomicUsize::new(0));
    let state = MockState {
        recorded: recorded.clone(),
        verify_calls: verify_calls.clone(),
    };
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), recorded, verify_calls)
}

fn mock_descriptor(base_url: String) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-heavy".into(),
        calibration_key: Some("mock-heavy".into()),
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
        lane_model: None,
    }
}

fn job_input(name: &str, job_type: &str, working_dir: &str) -> JobInput {
    JobInput {
        name: name.into(),
        description: Some(format!("Heavy {job_type} brief")),
        working_dir: working_dir.into(),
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

async fn wait_done(db: &Database, run_id: i64) -> String {
    for _ in 0..100 {
        let r = db.get_job_run(run_id).unwrap();
        if r.status != "queued" && r.status != "running" {
            return r.status;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("run {run_id} timed out");
}

struct InteractivePlanningDelegate {
    asked: Arc<AtomicUsize>,
}

#[async_trait]
impl InteractionDelegate for InteractivePlanningDelegate {
    async fn ask_user(
        &self,
        _: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Ok("Ship in 2 phases with full tests".into())
    }
    async fn request_approval(
        &self,
        _: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }
    async fn show_preview(&self, _: PreviewRequest) -> Result<(), String> {
        Ok(())
    }
    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        _: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        Ok(ReviewEditorResponse {
            accepted: true,
            payload: req.payload,
        })
    }
    async fn resolve_file_conflict(
        &self,
        _: FileConflictRequest,
        _: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        Ok(FileConflictDecision::Overwrite)
    }
    async fn propose_job(
        &self,
        _: JobProposalRequest,
        _: CancellationToken,
    ) -> Result<bool, String> {
        Ok(true)
    }
}

struct Mock3dExt {
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl ExternalToolDelegate for Mock3dExt {
    fn supports(&self, tool_name: &str) -> bool {
        tool_name == "render_3d_preview"
    }
    async fn execute(
        &self,
        _: &str,
        _: &str,
        _: Value,
        _: CancellationToken,
    ) -> Result<ToolOutput, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ToolOutput::ok("3D preview verified OK"))
    }
}

#[tokio::test]
async fn heavy_pipelines_execute_with_delegates_and_isolation() {
    let (base_url, recorded, verify_calls) = spawn_mock_llm().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("AGENTS.md"), "Use cargo clippy.").unwrap();

    let db = Arc::new(Database::open(&dir.path().join("heavy.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let ext_calls = Arc::new(AtomicUsize::new(0));
    core.set_external_delegate(Some(Arc::new(Mock3dExt {
        calls: ext_calls.clone(),
    })));

    let runner = Arc::new(JobRunner::new(core.clone()));
    runner.set_test_descriptor(Some(mock_descriptor(base_url)));

    // 1. Guided planning with interactive delegate + headless run in parallel (isolation check).
    let gp_id = db
        .create_job(&job_input("Plan App", "guided_planning", ""))
        .unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let gp_run = runner
        .run_now_with_delegate(
            gp_id,
            "manual",
            Arc::new(InteractivePlanningDelegate {
                asked: asked.clone(),
            }),
        )
        .unwrap();

    // 2. Model generation invoking ExternalToolDelegate("render_3d_preview").
    let mg_id = db
        .create_job(&job_input("Build Chair", "model_generation", ""))
        .unwrap();
    let mg_run = runner
        .run_now_with_delegate(mg_id, "manual", Arc::new(HeadlessInteractionDelegate))
        .unwrap();

    // 3. Autonomous coding with AGENTS.md.
    let ac_id = db
        .create_job(&job_input(
            "Code Repo",
            "autonomous_coding",
            &dir.path().to_string_lossy(),
        ))
        .unwrap();
    let ac_run = runner.run_now(ac_id, "manual").unwrap();

    // 4. Asset generation & 5. Video sequence.
    let ag_id = db
        .create_job(&job_input("Icons", "asset_generation", ""))
        .unwrap();
    let vs_id = db
        .create_job(&job_input("Intro Clip", "video_sequence", ""))
        .unwrap();
    let ag_run = runner.run_now(ag_id, "manual").unwrap();
    let vs_run = runner.run_now(vs_id, "manual").unwrap();

    for run_id in [gp_run, mg_run, ac_run, ag_run, vs_run] {
        assert_eq!(wait_done(&db, run_id).await, "succeeded");
    }

    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(verify_calls.load(Ordering::SeqCst), 2);
    assert_eq!(ext_calls.load(Ordering::SeqCst), 1);

    let mg_res = db.get_job_run(mg_run).unwrap().result_json.unwrap();
    assert!(mg_res.contains("3D preview verified OK"));

    let saw_agents_md = recorded.lock().unwrap().iter().any(|req| {
        req["messages"][0]["content"]
            .as_str()
            .map(|s| s.contains("Use cargo clippy."))
            .unwrap_or(false)
    });
    assert!(saw_agents_md);
}
