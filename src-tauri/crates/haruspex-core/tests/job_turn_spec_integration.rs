//! What a job pipeline can ask of one turn beyond its prompts and tools: end
//! it from code after a tool batch, hold its writes to one folder, and run it
//! on a model other than the job's. The 3D models job's stage turns need all
//! three (`runJobTurn` in the window: `endTurnWhen`, `writeRoot`, `model`).

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::json;
use tokio_util::sync::CancellationToken;

use common::{harness_with, make_job, spawn_mock_llm, Harness, Reply};
use haruspex_core::agent::EndTurnWhen;
use haruspex_core::code::CodeWriteGuard;
use haruspex_core::jobs::chain_model::ModelColumns;
use haruspex_core::jobs::pipelines::{PipelineContext, TurnSpec, TurnTools};
use haruspex_core::tools::HeadlessInteractionDelegate;

fn call(name: &'static str, args: serde_json::Value) -> Reply {
    Reply::ToolCall(name, args.to_string())
}

/// A pipeline context for a job working in `ws`, on the harness's model.
fn context(h: &Harness, ws: &std::path::Path) -> PipelineContext {
    let job_id = make_job(&h.user, "model_generation", Some(ws), None, &[]);
    PipelineContext::new(
        h.core.clone(),
        h.scope(),
        h.user.get_job(job_id).unwrap(),
        1,
        h.descriptor.clone(),
        Arc::new(HeadlessInteractionDelegate),
        Arc::new(CodeWriteGuard::new()),
        CancellationToken::new(),
    )
}

#[tokio::test]
async fn a_turn_ends_after_the_batch_its_predicate_passes_with_no_further_call() {
    let h = harness_with(
        vec![
            call("fs_list_dir", json!({ "path": "." })),
            Reply::Text("Still here.".into()),
        ],
        Reply::Text("Still here.".into()),
        0,
        |_| {},
    )
    .await;
    let ws = h.workspace("ws");
    let ctx = context(&h, &ws);
    let asked = Arc::new(AtomicUsize::new(0));
    let seen = asked.clone();

    let mut spec = TurnSpec::new("end", "You list folders.", "List the folder.");
    spec.tools = TurnTools::Only(&["fs_list_dir"]);
    spec.end_turn_when = Some(EndTurnWhen::new(move |calls| {
        let seen = seen.clone();
        async move {
            seen.fetch_add(1, Ordering::SeqCst);
            calls
                .iter()
                .any(|c| c.name == "fs_list_dir" && c.arguments["path"] == ".")
        }
    }));
    let res = ctx.run(spec).await.unwrap();

    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(h.llm.request_count(), 1, "no call after the batch");
    assert_eq!(res.stop_reason, None, "a normal end, not a stop");
    assert_eq!(res.final_answer, "");
    assert!(res.messages.iter().any(|m| m.role == "tool"));
}

#[tokio::test]
async fn a_predicate_that_says_no_lets_the_turn_go_on() {
    let h = harness_with(
        vec![call("fs_list_dir", json!({ "path": "." }))],
        Reply::Text("Listed it.".into()),
        0,
        |_| {},
    )
    .await;
    let ws = h.workspace("ws");
    let ctx = context(&h, &ws);

    let mut spec = TurnSpec::new("go-on", "You list folders.", "List the folder.");
    spec.tools = TurnTools::Only(&["fs_list_dir"]);
    spec.end_turn_when = Some(EndTurnWhen::new(|_| async { false }));
    let res = ctx.run(spec).await.unwrap();

    assert_eq!(h.llm.request_count(), 2);
    assert_eq!(res.final_answer, "Listed it.");
}

#[tokio::test]
async fn a_write_outside_the_turns_root_is_refused() {
    let h = harness_with(
        vec![
            call(
                "fs_write_text",
                json!({ "path": "other/knight.js", "content": "x" }),
            ),
            call(
                "fs_write_text",
                json!({ "path": "models/knight/knight.js", "content": "y" }),
            ),
        ],
        Reply::Text("Done.".into()),
        0,
        |_| {},
    )
    .await;
    let ws = h.workspace("ws");
    let ctx = context(&h, &ws);

    let mut spec = TurnSpec::new("root", "You write models.", "Write the knight.");
    spec.tools = TurnTools::Only(&["fs_write_text"]);
    spec.write_root = Some("models/knight".into());
    let res = ctx.run(spec).await.unwrap();

    assert!(!ws.join("other/knight.js").exists());
    assert_eq!(
        std::fs::read_to_string(ws.join("models/knight/knight.js")).unwrap(),
        "y"
    );
    let refusal = res
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| m.text())
        .find(|t| t.contains("Refusing"))
        .expect("the outside write was refused");
    assert!(
        refusal.contains(
            "This run may only write inside models/knight. Refusing to write \
             \"other/knight.js\" — put the file under models/knight."
        ),
        "{refusal}"
    );
}

#[tokio::test]
async fn a_turn_with_its_own_model_runs_there_and_not_on_the_jobs() {
    let h = harness_with(vec![], Reply::Text("Job model.".into()), 0, |_| {}).await;
    let (stage, stage_llm) = spawn_mock_llm(vec![], Reply::Text("Stage model.".into()), 0).await;
    let ws = h.workspace("ws");
    let ctx = context(&h, &ws);

    let mut spec = TurnSpec::new("model", "You build models.", "Build it.");
    spec.tools = TurnTools::None;
    spec.model = Some(ModelColumns {
        base_url: Some(stage.base_url.clone()),
        model_id: Some("stage-model".into()),
        context_size: Some(65_536),
        ..ModelColumns::default()
    });
    let res = ctx.run(spec).await.unwrap();

    assert_eq!(res.final_answer, "Stage model.");
    assert_eq!(h.llm.request_count(), 0);
    assert_eq!(stage_llm.request_count(), 1);
    assert_eq!(stage_llm.request(0)["model"], "stage-model");

    // Without one, the job's model.
    let res = ctx
        .run(TurnSpec::new("job", "You build models.", "Build it."))
        .await
        .unwrap();
    assert_eq!(res.final_answer, "Job model.");
}
