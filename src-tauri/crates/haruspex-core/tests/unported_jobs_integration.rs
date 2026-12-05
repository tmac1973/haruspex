//! The pipelines the Rust runner does not own (#1541). They are ports in
//! progress, reachable only when a test opts in with `set_allow_unported`.
//! These tests hold each one to a single rule: a run never reports success
//! for work it did not do.

mod common;

use serde_json::json;

use common::{harness_with, make_job, run_job, Harness, Reply};

async fn harness(script: Vec<Reply>, fallback: Reply) -> Harness {
    let h = harness_with(script, fallback, 0, |_| {}).await;
    h.runner.set_allow_unported(true);
    h
}

fn text(s: &str) -> Reply {
    Reply::Text(s.into())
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
