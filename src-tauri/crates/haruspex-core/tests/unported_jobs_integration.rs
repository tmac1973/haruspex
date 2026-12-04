//! The pipelines the Rust runner does not own (#1541). They are ports in
//! progress, reachable only when a test opts in with `set_allow_unported`.
//! These tests hold each one to a single rule: a run never reports success
//! for work it did not do.

mod common;

use serde_json::{json, Value};

use haruspex_core::db::NewCameraEvent;
use haruspex_core::inference::BackendKind;
use haruspex_core::settings::{put_section_value, SettingsSection};
use haruspex_core::time_util::now_ms;

use common::{harness_with, make_job, result_of, run_job, Harness, Reply};

async fn harness(script: Vec<Reply>, fallback: Reply) -> Harness {
    let h = harness_with(script, fallback, 0, |_| {}).await;
    h.runner.set_allow_unported(true);
    h
}

fn text(s: &str) -> Reply {
    Reply::Text(s.into())
}

#[tokio::test]
async fn model_generation_fails_when_the_model_returns_no_mesh() {
    let h = harness(vec![], text("A chair has four legs and a seat.")).await;
    let ws = h.workspace("ws");
    let job_id = make_job(&h.db, "model_generation", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("The run produced no mesh: there is no models/model.obj.")
    );
    assert!(
        !ws.join("models/model.obj").exists(),
        "no stand-in mesh is left behind"
    );
}

#[tokio::test]
async fn model_generation_saves_the_mesh_the_model_wrote() {
    let mesh = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3";
    let h = harness(
        vec![text(&format!("A triangle.\n```obj\n{mesh}\n```"))],
        Reply::Echo,
    )
    .await;
    let ws = h.workspace("ws");
    let job_id = make_job(&h.db, "model_generation", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        std::fs::read_to_string(ws.join("models/model.obj")).unwrap(),
        mesh
    );
    assert!(ws.join("models/spec.json").is_file());
}

#[tokio::test]
async fn model_generation_refuses_a_block_that_is_not_a_mesh() {
    let h = harness(
        vec![text("```obj\n# a comment, no geometry\n```")],
        Reply::Echo,
    )
    .await;
    let ws = h.workspace("ws");
    let job_id = make_job(&h.db, "model_generation", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert!(run.error.unwrap().contains("not a mesh"));
}

#[tokio::test]
async fn asset_generation_fails_when_no_image_was_generated() {
    // No image backend is set up, so every `generate_image` call fails.
    let list = json!([{ "name": "icon", "prompt": "a flat app icon" }]).to_string();
    let h = harness(vec![text(&list)], Reply::Echo).await;
    let ws = h.workspace("ws");
    let job_id = make_job(&h.db, "asset_generation", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert!(
        run.error
            .as_deref()
            .unwrap()
            .starts_with("No image was generated (0 of 1)"),
        "{:?}",
        run.error
    );
    assert!(!ws.join("assets/icon.png").exists());
    // The manifest records the attempt, and says it did not work.
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(ws.join("assets/assets_manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["generated"], 0);
    assert_eq!(manifest["assets"][0]["ok"], false);
}

#[tokio::test]
async fn asset_generation_fails_when_the_model_lists_no_assets() {
    let h = harness(vec![], text("I would draw something nice.")).await;
    let ws = h.workspace("ws");
    let job_id = make_job(&h.db, "asset_generation", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("The model returned no asset list to generate from.")
    );
}

#[tokio::test]
async fn video_sequence_fails_when_no_video_was_produced() {
    // No video backend and no window: `generate_video` cannot run.
    let shots = json!([{ "id": "shot_01", "prompt": "a sunrise", "duration_secs": 5 }]).to_string();
    let h = harness(vec![text(&shots)], Reply::Echo).await;
    let ws = h.workspace("ws");
    let job_id = make_job(&h.db, "video_sequence", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert!(
        run.error
            .as_deref()
            .unwrap()
            .starts_with("No video was produced (0 of 1 clip(s) rendered)"),
        "{:?}",
        run.error
    );
    assert!(!ws.join("video_sequence/sequence.mp4").exists());
}

#[tokio::test]
async fn autonomous_coding_needs_a_working_folder() {
    let h = harness(vec![], Reply::Echo).await;
    let job_id = make_job(&h.db, "autonomous_coding", None, None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(h.llm.request_count(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn autonomous_coding_fails_when_its_check_still_fails_after_the_fix() {
    let h = harness(vec![], Reply::Echo).await;
    let ws = h.workspace("repo");
    let config =
        json!({ "phases": ["Add the feature"], "verifyCommand": "echo broken >&2; false" });
    let job_id = make_job(&h.db, "autonomous_coding", Some(&ws), Some(config), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    let error = run.error.unwrap();
    assert!(
        error.contains("still fails after Phase 1 and one fix attempt"),
        "{error}"
    );
    assert!(error.contains("broken"));
    assert!(h.llm.was_asked("Diagnose and fix the failure"));
    assert!(!ws.join("CODING_PROGRESS.md").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn autonomous_coding_runs_its_check_again_after_the_fix_turn() {
    let h = harness(vec![], Reply::Echo).await;
    let ws = h.workspace("repo");
    std::fs::write(ws.join("AGENTS.md"), "Keep modules small.").unwrap();
    // Fails the first time it runs and passes from then on.
    let config = json!({
        "phases": ["Add the feature"],
        "verifyCommand": "test -f .checked || { touch .checked; false; }"
    });
    let job_id = make_job(&h.db, "autonomous_coding", Some(&ws), Some(config), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(h.llm.system_prompt(0).contains("Keep modules small."));
    let progress = std::fs::read_to_string(ws.join("CODING_PROGRESS.md")).unwrap();
    assert!(progress.contains("PASSED after one fix"));
}

fn add_cameras(h: &Harness) {
    put_section_value(
        &h.db,
        SettingsSection::Cameras,
        &json!({ "cameras": [
            { "id": "porch", "name": "Porch", "permission": "allow" },
            { "id": "nursery", "name": "Nursery", "permission": "ask" }
        ]}),
    )
    .unwrap();
}

fn log_event(h: &Harness, camera_id: &str, caption: &str) {
    let now = now_ms();
    let id =
        h.db.insert_camera_event(&NewCameraEvent {
            camera_id: camera_id.into(),
            started_at: now - 60_000,
            ended_at: now - 50_000,
            trigger: "motion".into(),
            level_db: -35.0,
            transcript: String::new(),
        })
        .unwrap();
    h.db.set_camera_event_caption(id, Some(caption)).unwrap();
}

#[tokio::test]
async fn camera_digest_shows_a_model_only_the_cameras_set_to_allow() {
    let h = harness(vec![], Reply::Echo).await;
    let mut local = h.descriptor.clone();
    local.kind = BackendKind::Local;
    h.runner.set_test_descriptor(Some(local));
    add_cameras(&h);
    log_event(&h, "porch", "DELIVERY_AT_THE_DOOR");
    log_event(&h, "nursery", "BABY_ASLEEP");
    let job_id = make_job(&h.db, "camera_digest", None, None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(h.llm.was_asked("DELIVERY_AT_THE_DOOR"));
    assert!(
        !h.llm.was_asked("BABY_ASLEEP"),
        "a camera set to Ask is never read by a job"
    );
}

#[tokio::test]
async fn camera_digest_refuses_a_model_that_is_not_local() {
    let h = harness(vec![], Reply::Echo).await;
    add_cameras(&h);
    log_event(&h, "porch", "DELIVERY_AT_THE_DOOR");
    let job_id = make_job(&h.db, "camera_digest", None, None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("Camera logs are only shown to the local model.")
    );
    assert_eq!(h.llm.request_count(), 0);
}

#[tokio::test]
async fn github_requests_asks_no_model_when_nothing_is_tracked() {
    let h = harness(vec![], Reply::Echo).await;
    let ws = h.workspace("repo");
    let job_id = make_job(&h.db, "github_requests", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded");
    assert_eq!(result_of(&run)["summary"], "No open GitHub requests.");
    assert_eq!(h.llm.request_count(), 0, "nothing real to triage");
    assert!(!ws.join("GITHUB_TRIAGE.md").exists());
}

#[tokio::test]
async fn notebook_refresh_fails_when_its_notebook_is_gone() {
    let h = harness(vec![], Reply::Echo).await;
    let config = json!({ "notebookId": "no-such-notebook", "instruction": "Update the prices." });
    let job_id = make_job(&h.db, "notebook_refresh", None, Some(config), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("The notebook is in Trash or gone.")
    );
    assert_eq!(h.llm.request_count(), 0);
}
