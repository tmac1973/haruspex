//! Integration tests for `haruspex-core::jobs` covering all 8 unattended pipelines,
//! SQLite persistence, `CoreEvent::JobProgress` transitions, cancellation, `1x`
//! serialization, and `JobScheduler` ticks.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use haruspex_core::db::{Database, JobInput};
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::jobs::{JobRunner, JobScheduler, RUST_OWNED_JOB_TYPES};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

#[derive(Clone)]
struct MockState {
    delay_ms: u64,
    in_flight: Arc<AtomicUsize>,
    max_concurrent: Arc<AtomicUsize>,
}

async fn mock_handler(
    State(state): State<MockState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let cur = state.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
    state.max_concurrent.fetch_max(cur, Ordering::SeqCst);
    if state.delay_ms > 0 {
        tokio::time::sleep(Duration::from_millis(state.delay_ms)).await;
    }
    state.in_flight.fetch_sub(1, Ordering::SeqCst);

    let prompt = body["messages"]
        .as_array()
        .and_then(|arr| arr.last())
        .and_then(|m| m["content"].as_str())
        .unwrap_or("job");
    let sse = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "delta": { "content": format!("Report for: {prompt}") }, "finish_reason": null }] }),
        json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 12, "completion_tokens": 8, "total_tokens": 20 } })
    );
    (StatusCode::OK, [("content-type", "text/event-stream")], sse)
}

async fn spawn_mock_llm(delay_ms: u64) -> (String, Arc<AtomicUsize>) {
    let max_concurrent = Arc::new(AtomicUsize::new(0));
    let state = MockState {
        delay_ms,
        in_flight: Arc::new(AtomicUsize::new(0)),
        max_concurrent: max_concurrent.clone(),
    };
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), max_concurrent)
}

fn mock_descriptor(base_url: String) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-job-model".into(),
        calibration_key: Some("mock-job".into()),
        context_size: 8192,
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

fn make_job_input(name: &str, job_type: &str, next_due_at: Option<i64>) -> JobInput {
    JobInput {
        name: name.into(),
        description: Some(format!("Test {job_type} job")),
        working_dir: String::new(),
        auto_approve_tools: true,
        job_type: job_type.into(),
        schedule_kind: if next_due_at.is_some() {
            "interval".into()
        } else {
            "manual".into()
        },
        schedule_config: if next_due_at.is_some() {
            Some(r#"{"everyMinutes": 30}"#.into())
        } else {
            None
        },
        next_due_at,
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

async fn wait_for_run_done(db: &Database, run_id: i64) -> String {
    for _ in 0..100 {
        let run = db.get_job_run(run_id).unwrap();
        if run.status != "queued" && run.status != "running" {
            return run.status;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("run {run_id} did not finish in time");
}

#[tokio::test]
async fn all_eight_unattended_pipelines_execute_and_persist_results() {
    let (base_url, _) = spawn_mock_llm(0).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&dir.path().join("jobs.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let runner = Arc::new(JobRunner::new(core.clone()));
    runner.set_test_descriptor(Some(mock_descriptor(base_url)));

    let mut rx = core.events.subscribe();
    let ws_dir = dir.path().join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_str = ws_dir.to_string_lossy().into_owned();
    for &job_type in RUST_OWNED_JOB_TYPES {
        let mut input = make_job_input(&format!("Job {job_type}"), job_type, None);
        if job_type == "autonomous_coding" {
            input.working_dir = ws_str.clone();
        }
        let job_id = db.create_job(&input).unwrap();
        let run_id = runner.run_now(job_id, "manual").unwrap();
        let status = wait_for_run_done(&db, run_id).await;
        assert_eq!(status, "succeeded", "pipeline {job_type} failed");

        let run = db.get_job_run(run_id).unwrap();
        let res_json = run.result_json.expect("expected result_json");
        assert!(res_json.contains(job_type));
        if matches!(
            job_type,
            "email_digest" | "news_digest" | "email_research" | "camera_digest"
        ) {
            assert!(res_json.contains("\"items\":[]"));
        } else {
            assert!(!res_json.is_empty());
        }
    }

    let mut succeeded_events = 0usize;
    while let Some(ev) = rx.try_recv() {
        if matches!(ev.event, CoreEvent::JobProgress { ref status, .. } if status == "succeeded") {
            succeeded_events += 1;
        }
    }
    assert_eq!(succeeded_events, RUST_OWNED_JOB_TYPES.len());
}

#[tokio::test]
async fn cancel_run_aborts_in_flight_job_and_marks_cancelled() {
    let (base_url, _) = spawn_mock_llm(500).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&dir.path().join("cancel.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let runner = Arc::new(JobRunner::new(core.clone()));
    runner.set_test_descriptor(Some(mock_descriptor(base_url)));

    let job_id = db
        .create_job(&make_job_input("Slow Research", "research", None))
        .unwrap();
    let run_id = runner.run_now(job_id, "manual").unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(runner.cancel_run(run_id));

    let status = wait_for_run_done(&db, run_id).await;
    assert_eq!(status, "cancelled");
}

#[tokio::test]
async fn serialize_all_enforces_one_run_at_a_time_and_scheduler_ticks_due_jobs() {
    let (base_url, max_concurrent) = spawn_mock_llm(80).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&dir.path().join("sched.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let runner = Arc::new(JobRunner::new(core.clone()));
    runner.set_test_descriptor(Some(mock_descriptor(base_url)));
    runner.set_serialize_all(true);

    let j1 = db
        .create_job(&make_job_input("Due 1", "news_digest", Some(1000)))
        .unwrap();
    let j2 = db
        .create_job(&make_job_input("Due 2", "research", Some(1000)))
        .unwrap();
    // Interactive-only job (guided_planning) must be skipped by the unattended scheduler.
    let j_interactive = db
        .create_job(&make_job_input(
            "Interactive Plan",
            "guided_planning",
            Some(1000),
        ))
        .unwrap();

    let scheduler = Arc::new(JobScheduler::new(core.clone(), runner.clone()));
    let enqueued = scheduler.tick_at(2000);
    assert_eq!(enqueued, 2);

    // Wait for both runs to finish.
    let r1 = db.list_job_runs(j1).unwrap()[0].id;
    let r2 = db.list_job_runs(j2).unwrap()[0].id;
    assert_eq!(wait_for_run_done(&db, r1).await, "succeeded");
    assert_eq!(wait_for_run_done(&db, r2).await, "succeeded");
    assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);
    assert!(db.list_job_runs(j_interactive).unwrap().is_empty());

    // Next due time was stepped forward past 2000.
    let updated_j1 = db.get_job(j1).unwrap();
    assert!(updated_j1.next_due_at.unwrap() > 2000);
}
