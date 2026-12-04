//! The pipelines the Rust runner does not own (#1541). They are ports in
//! progress, reachable only when a test opts in with `set_allow_unported`.
//! These tests hold each one to a single rule: a run never reports success
//! for work it did not do.

mod common;

use serde_json::{json, Value};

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
