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

    assert!(asked.load(Ordering::SeqCst) >= 1);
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

#[tokio::test]
async fn all_upgraded_pipelines_produce_real_artefacts_and_scheduler_honors_pauses() {
    let (base_url, recorded, _verify_calls) = spawn_mock_llm().await;
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("AGENTS.md"), "Keep modules small.").unwrap();
    std::fs::write(ws.join("main.rs"), "fn main() {}\n").unwrap();

    let db = Arc::new(Database::open(&dir.path().join("artefacts.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let runner = Arc::new(JobRunner::new(core.clone()));
    runner.set_test_descriptor(Some(mock_descriptor(base_url)));

    let ws_str = ws.to_string_lossy().into_owned();

    // 1. Audit: 2 samples + 1 verify step, real StepStats.model_calls & AUDIT.md artefact.
    let mut audit_in = job_input("Repo Audit", "audit", &ws_str);
    audit_in.type_config = Some(json!({ "num_runs": 2, "focus": "Check safety" }).to_string());
    let audit_id = db.create_job(&audit_in).unwrap();
    let audit_run = runner.run_now(audit_id, "manual").unwrap();
    assert_eq!(wait_done(&db, audit_run).await, "succeeded");
    let audit_detail = db.get_job_run(audit_run).unwrap();
    assert_eq!(
        audit_detail.steps.len(),
        3,
        "2 sample steps + 1 verify step"
    );
    for s in &audit_detail.steps[..2] {
        assert_eq!(
            s.stats.as_ref().map(|st| st.model_calls),
            Some(1),
            "sample step must record model_calls"
        );
    }
    assert!(ws.join("AUDIT.md").is_file(), "audit must write AUDIT.md");

    // 2. Camera digest: empty DB returns no-events notice; real SQLite event reaches LLM.
    let cam_id = db
        .create_job(&job_input("Porch Digest", "camera_digest", ""))
        .unwrap();
    let cam_empty_run = runner.run_now(cam_id, "manual").unwrap();
    assert_eq!(wait_done(&db, cam_empty_run).await, "succeeded");
    let empty_res = db.get_job_run(cam_empty_run).unwrap().result_json.unwrap();
    assert!(empty_res.contains("No camera events recorded"));

    let now = haruspex_core::time_util::now_ms();
    let ev_id = db
        .insert_camera_event(&haruspex_core::db::NewCameraEvent {
            camera_id: "front-door".into(),
            started_at: now - 60_000,
            ended_at: now - 50_000,
            trigger: "motion".into(),
            level_db: -35.0,
            transcript: String::new(),
        })
        .unwrap();
    db.set_camera_event_caption(ev_id, Some("DELIVERY_TRUCK_ARRIVED"))
        .unwrap();
    let cam_real_run = runner.run_now(cam_id, "manual").unwrap();
    assert_eq!(wait_done(&db, cam_real_run).await, "succeeded");
    assert!(
        recorded
            .lock()
            .unwrap()
            .iter()
            .any(|req| req.to_string().contains("DELIVERY_TRUCK_ARRIVED")),
        "camera_digest must pass real SQLite camera events to the model"
    );

    // 3. GitHub requests writes GITHUB_TRIAGE.md.
    let gh_id = db
        .create_job(&job_input("GH Triage", "github_requests", &ws_str))
        .unwrap();
    let gh_run = runner.run_now(gh_id, "manual").unwrap();
    assert_eq!(wait_done(&db, gh_run).await, "succeeded");
    assert!(ws.join("GITHUB_TRIAGE.md").is_file());

    // 4. Guided planning writes plan/overview.md.
    let gp_id = db
        .create_job(&job_input("Plan Feature", "guided_planning", &ws_str))
        .unwrap();
    let gp_run = runner.run_now(gp_id, "manual").unwrap();
    assert_eq!(wait_done(&db, gp_run).await, "succeeded");
    assert!(ws.join("plan").join("overview.md").is_file());

    // 5. Autonomous coding refuses missing workdir, succeeds with workdir & verifyCommand.
    let ac_bad = db
        .create_job(&job_input("No Dir Coding", "autonomous_coding", ""))
        .unwrap();
    let ac_bad_run = runner.run_now(ac_bad, "manual").unwrap();
    assert_eq!(wait_done(&db, ac_bad_run).await, "failed");

    let mut ac_ok = job_input("Good Coding", "autonomous_coding", &ws_str);
    ac_ok.type_config = Some(json!({ "verifyCommand": "true" }).to_string());
    let ac_ok_id = db.create_job(&ac_ok).unwrap();
    let ac_ok_run = runner.run_now(ac_ok_id, "manual").unwrap();
    assert_eq!(wait_done(&db, ac_ok_run).await, "succeeded");
    assert!(ws.join("CODING_PROGRESS.md").is_file());
    let ac_res = db.get_job_run(ac_ok_run).unwrap().result_json.unwrap();
    assert!(ac_res.contains("PASSED"));

    // 6. Model generation writes models/spec.json and valid models/model.obj.
    let mg_id = db
        .create_job(&job_input("3D Crate", "model_generation", &ws_str))
        .unwrap();
    let mg_run = runner.run_now(mg_id, "manual").unwrap();
    assert_eq!(wait_done(&db, mg_run).await, "succeeded");
    assert!(ws.join("models").join("spec.json").is_file());
    let obj_text = std::fs::read_to_string(ws.join("models").join("model.obj")).unwrap();
    assert!(obj_text.contains("v ") && obj_text.contains("f "));

    // 7. Asset generation writes assets/assets_manifest.json.
    let ag_id = db
        .create_job(&job_input("UI Pack", "asset_generation", &ws_str))
        .unwrap();
    let ag_run = runner.run_now(ag_id, "manual").unwrap();
    assert_eq!(wait_done(&db, ag_run).await, "succeeded");
    assert!(ws.join("assets").join("assets_manifest.json").is_file());

    // 8. Video sequence writes video_sequence/storyboard.json.
    let vs_id = db
        .create_job(&job_input("Promo Reel", "video_sequence", &ws_str))
        .unwrap();
    let vs_run = runner.run_now(vs_id, "manual").unwrap();
    assert_eq!(wait_done(&db, vs_run).await, "succeeded");
    assert!(ws.join("video_sequence").join("storyboard.json").is_file());

    // 9. Scheduler honors pausedByLean and pausedWithHome.
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Inference,
        &json!({ "leanMode": true }),
    )
    .unwrap();
    assert!(!haruspex_core::jobs::scheduler::is_paused_by_lean(
        &db, "research"
    ));
    assert!(haruspex_core::jobs::scheduler::is_paused_by_lean(
        &db, "audit"
    ));

    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Ui,
        &json!({ "homeEnabled": false }),
    )
    .unwrap();
    assert!(haruspex_core::jobs::scheduler::is_paused_with_home(
        &db,
        "news_digest"
    ));
    assert!(haruspex_core::jobs::scheduler::is_paused_with_home(
        &db,
        "camera_digest"
    ));
    assert!(!haruspex_core::jobs::scheduler::is_paused_with_home(
        &db, "research"
    ));
}

async fn audit_tool_mock_handler(Json(body): Json<Value>) -> impl IntoResponse {
    let has_verdict = body["tools"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .any(|t| t["function"]["name"] == "submit_verdict")
        })
        .unwrap_or(false);
    let (tool_name, args) = if has_verdict {
        ("submit_verdict", r#"{"verdict":"pass","summary":"Clean"}"#)
    } else {
        ("submit_findings", r#"{"findings":[]}"#)
    };
    let sse = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": tool_name, "arguments": args }
                    }]
                },
                "finish_reason": null
            }]
        }),
        json!({
            "choices": [{ "delta": {}, "finish_reason": "tool_calls" }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 8, "total_tokens": 20 }
        })
    );
    (StatusCode::OK, [("content-type", "text/event-stream")], sse)
}

#[tokio::test]
async fn audit_forced_submit_findings_completes_in_one_model_call() {
    let app = Router::new().route("/v1/chat/completions", post(audit_tool_mock_handler));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("repo");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::write(ws.join("lib.rs"), "pub fn ok() {}\n").unwrap();

    let db = Arc::new(Database::open(&dir.path().join("audit.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let runner = Arc::new(JobRunner::new(core));
    runner.set_test_descriptor(Some(mock_descriptor(format!("http://{addr}"))));

    let mut inp = job_input("Audit One Call", "audit", &ws.to_string_lossy());
    inp.type_config = Some(json!({ "num_runs": 2 }).to_string());
    let job_id = db.create_job(&inp).unwrap();
    let run_id = runner.run_now(job_id, "manual").unwrap();
    assert_eq!(wait_done(&db, run_id).await, "succeeded");

    let run = db.get_job_run(run_id).unwrap();
    // 2 sample steps + 1 synthesis/verification step (matches e2e/app/specs/audit.e2e.mjs).
    assert_eq!(run.steps.len(), 3);
    for st in &run.steps[..run.steps.len() - 1] {
        let stats = st.stats.as_ref().expect("audit step must persist stats");
        assert_eq!(
            stats.model_calls, 1,
            "forced final tool must complete each audit sample in 1 model call"
        );
    }
}
