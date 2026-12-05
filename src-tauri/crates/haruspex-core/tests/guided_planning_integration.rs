//! Guided planning in `haruspex-core`, end to end against a scripted model and
//! a scripted user: what it asks, what it writes, what it checks, and every
//! way a run stops.
//!
//! The cases are those of the TypeScript runner in
//! `src/lib/agent/jobs/types/guided-planning/pipeline.ts`.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::db::JobRunWithSteps;
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, InteractionDelegate, ReviewEditorRequest,
    ReviewEditorResponse, UserQuestionRequest,
};

use common::{harness_with, make_job, run_job, wait_for_run, Harness, Reply};

const OUT: &str = "plan/app/";
const OVERVIEW: &str = "plan/app/overview.md";
const PHASE_1: &str = "plan/app/phase-01-core.md";
const PHASE_2: &str = "plan/app/phase-02-ui.md";
const APPROVE: &str = "Approve";

/// A user who gives `answers` in order, then approves everything.
#[derive(Default)]
struct User {
    answers: Mutex<VecDeque<Result<String, String>>>,
    asked: Mutex<Vec<UserQuestionRequest>>,
}

impl User {
    fn answering(answers: &[&str]) -> Arc<Self> {
        Self::replying(answers.iter().map(|a| Ok(a.to_string())).collect())
    }

    fn replying(answers: Vec<Result<String, String>>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.into()),
            asked: Mutex::default(),
        })
    }

    fn asked(&self) -> Vec<UserQuestionRequest> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait]
impl InteractionDelegate for User {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        self.asked.lock().unwrap().push(req);
        let next = self.answers.lock().unwrap().pop_front();
        next.unwrap_or(Ok(APPROVE.into()))
    }

    async fn request_approval(
        &self,
        _: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }
}

/// What a question shows: the question and the text under it.
fn shown(q: &UserQuestionRequest) -> String {
    format!(
        "{}\n\n{}",
        q.question,
        q.body.as_deref().unwrap_or_default()
    )
}

fn text(s: &str) -> Reply {
    Reply::Text(s.into())
}

fn write(path: &str, content: &str) -> Reply {
    Reply::ToolCall(
        "fs_write_text",
        json!({ "path": path, "content": content }).to_string(),
    )
}

fn overview_with(command: &str) -> String {
    format!(
        "# App — Project Overview\n\n## Problem\nNo app.\n\n## Constraints\nNone.\n\n\
         ## Verification command\n\n```bash\n{command}\n```\n\n## Decisions\n- Shape: a CLI\n"
    )
}

/// A phase file that passes the write-time gate.
fn phase_file(nn: &str, title: &str) -> String {
    format!(
        "# Phase {nn} — {title}\n\nDepends on: none\nEnables: later phases\n\n## Goal\n\n{}\n\n\
         ## Files touched\n\n- `src/app.rs`\n\n## Steps\n\n1. Add the module and its types.\n\n\
         ## Build gate\n\n```\ncargo check\n```\n\n## Test plan\n\nRun the app.\n\n\
         ## Rollback\n\nRevert the commit.\n",
        "Specify the work of this phase in enough detail to build it. ".repeat(6)
    )
}

fn outline(phases: &[(&str, &str)]) -> Reply {
    let phases: Vec<Value> = phases
        .iter()
        .enumerate()
        .map(|(i, (title, summary))| {
            json!({ "id": format!("{:02}", i + 1), "title": title, "summary": summary })
        })
        .collect();
    Reply::ToolCall(
        "submit_plan_outline",
        json!({ "phases": phases }).to_string(),
    )
}

/// The model's side of an overview stage with no interview.
fn overview_script(command: &str) -> Vec<Reply> {
    vec![
        write(OVERVIEW, &overview_with(command)),
        text("Wrote the overview."),
    ]
}

/// The model's side of a run up to the end of the Planning stage: an
/// overview, a two-phase outline and both phase files.
fn script_through_planning() -> Vec<Reply> {
    let mut script = overview_script("cargo check");
    script.push(outline(&[("Core", "The engine."), ("UI", "The screens.")]));
    script.push(write(PHASE_1, &phase_file("01", "Core")));
    script.push(text("Wrote phase 01."));
    script.push(write(PHASE_2, &phase_file("02", "UI")));
    script.push(text("Wrote phase 02."));
    script
}

async fn harness(script: Vec<Reply>, fallback: Reply) -> Harness {
    let h = harness_with(script, fallback, 0, |_| {}).await;
    h
}

/// Run a guided planning job with `config` in a fresh folder, `user` answering.
async fn run_with(
    h: &Harness,
    config: Value,
    user: &Arc<User>,
) -> (JobRunWithSteps, std::path::PathBuf) {
    let ws = h.workspace("ws");
    let mut config = config;
    config["plan_output_dir"] = json!(OUT);
    config["web_research"] = json!(false);
    let job_id = make_job(&h.db, "guided_planning", Some(&ws), Some(config), &[]);
    let run_id = h
        .runner
        .run_now_with_delegate(job_id, "manual", user.clone())
        .unwrap();
    (wait_for_run(&h.db, run_id).await, ws)
}

fn step_output(run: &JobRunWithSteps, ordering: usize) -> &str {
    run.steps[ordering].output.as_deref().unwrap_or_default()
}

/// The index of the first request whose last message contains `needle`.
fn request_asking(h: &Harness, needle: &str) -> usize {
    (0..h.llm.request_count())
        .find(|i| h.llm.prompt(*i).contains(needle))
        .unwrap_or_else(|| panic!("no request asked {needle:?}"))
}

#[tokio::test]
async fn an_attended_run_interviews_writes_reviews_and_asks_for_each_approval() {
    let ask = json!({
        "question": "What shape should the app take?",
        "options": ["A CLI", "A web app"]
    });
    let mut script = vec![Reply::ToolCall("ask_user_question", ask.to_string())];
    script.extend(script_through_planning());
    script.push(text("PLAN OK"));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&["A CLI"]);

    let (run, ws) = run_with(&h, json!({ "initial_description": "A todo app" }), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(run.result_json.is_none(), "the plan is the files");

    // The interview: the model's own question and options, one at a time,
    // and its answer handed back to the model.
    let asked = user.asked();
    assert_eq!(asked.len(), 4);
    assert_eq!(asked[0].question, "What shape should the app take?");
    assert_eq!(asked[0].options, ["A CLI", "A web app"]);
    assert_eq!(h.llm.prompt(0), "A todo app");
    assert!(h.llm.system_prompt(0).contains("This is STAGE 1 of"));
    assert_eq!(h.llm.prompt(1), "A CLI");
    let interview_tools = h.llm.tool_names(0);
    for tool in [
        "ask_user_question",
        "fs_write_text",
        "fs_edit_text",
        "fs_read_text",
    ] {
        assert!(interview_tools.iter().any(|t| t == tool), "{tool}");
    }
    assert!(!interview_tools.iter().any(|t| t.starts_with("web_")));

    // The three approvals: each shows what is under review.
    assert!(asked[1].question.starts_with(
        "I wrote the project overview to plan/app/overview.md. Review it, then approve to continue"
    ));
    assert!(shown(&asked[1]).contains("## Verification command"));
    assert_eq!(asked[1].options, [APPROVE, "I edited it myself — re-read"]);
    assert!(asked[2]
        .question
        .starts_with("Here's the plan outline — 2 phase(s), in dependency order."));
    assert!(shown(&asked[2]).contains("**Phase 01 — Core**\n\nThe engine."));
    assert_eq!(asked[2].options, [APPROVE]);
    assert!(shown(&asked[3]).contains("- `phase-01-core.md`\n- `phase-02-ui.md`"));
    assert_eq!(asked[3].options, [APPROVE, "I edited it myself — re-check"]);

    // The outline turn submits; it cannot write.
    let outline_at = request_asking(&h, "Now design the phased plan OUTLINE.");
    let outline_tools = h.llm.tool_names(outline_at);
    assert!(outline_tools.iter().any(|t| t == "submit_plan_outline"));
    assert!(!outline_tools.iter().any(|t| t == "fs_write_text"));

    // Each phase is written by its own turn, with the overview in its prompt.
    let write_at = request_asking(
        &h,
        "Now write ONLY Phase 02 — UI to `plan/app/phase-02-ui.md`.",
    );
    assert!(h
        .llm
        .prompt(write_at)
        .contains("Phase 01 — Core: The engine.\nPhase 02 — UI: The screens."));
    assert!(h.llm.system_prompt(write_at).contains("- Shape: a CLI"));
    assert!(h
        .llm
        .tool_names(write_at)
        .iter()
        .any(|t| t == "ask_user_question"));

    // The reviewer reads and nothing else.
    let review_at = request_asking(&h, "Review the phase files in plan/app/");
    let mut review_tools = h.llm.tool_names(review_at);
    review_tools.sort();
    assert_eq!(
        review_tools,
        ["code_glob", "code_grep", "fs_list_dir", "fs_read_text"]
    );

    assert!(ws.join(OVERVIEW).exists());
    assert_eq!(
        std::fs::read_to_string(ws.join(PHASE_2)).unwrap(),
        phase_file("02", "UI")
    );

    let titles: Vec<&str> = run
        .steps
        .iter()
        .map(|s| s.prompt_authored.as_str())
        .collect();
    assert_eq!(
        titles,
        [
            "Overview",
            "Outline",
            "Planning",
            "Verification",
            "Assets",
            "3D models",
            "Approval",
            "Handoff"
        ]
    );
    assert!(run.steps.iter().all(|s| s.status == "succeeded"));
    assert!(step_output(&run, 0)
        .starts_with("Overview approved → plan/app/overview.md\n\n---\n\nWrote the overview."));
    assert_eq!(step_output(&run, 1), "Outline approved — 2 phase(s)");
    assert!(step_output(&run, 2).starts_with("Wrote 2 phase file(s) to plan/app/"));
    assert!(step_output(&run, 3)
        .starts_with("Plan verified — dependency-ordered, no deferred decisions"));
    assert_eq!(
        step_output(&run, 4),
        "Skipped — asset generation is off for this job"
    );
    assert_eq!(
        step_output(&run, 5),
        "Skipped — 3D models are off for this job"
    );
    assert_eq!(step_output(&run, 6), "Plan approved → plan/app/");
    assert_eq!(step_output(&run, 7), "Skipped — run mode is \"Attended\"");
}

#[tokio::test]
async fn a_run_nobody_can_answer_fails_before_it_asks_the_model_anything() {
    let h = harness(vec![], text("unexpected request")).await;
    let ws = h.workspace("ws");
    let job_id = make_job(&h.db, "guided_planning", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some(
            "Guided planning asks questions as it goes, and nobody can answer this run. \
             Start it from the Haruspex window."
        )
    );
    assert_eq!(h.llm.request_count(), 0);
    assert!(!ws.join("plan").exists());
}

#[tokio::test]
async fn a_model_that_never_writes_the_overview_fails_the_run_after_three_reminders() {
    let h = harness(vec![], text("I have written the overview.")).await;
    let user = User::answering(&[]);

    let (run, ws) = run_with(&h, json!({}), &user).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some(
            "The overview was never written to plan/app/overview.md after 3 attempts. The \
             selected model may be too small to follow the write step reliably — try a larger \
             model."
        )
    );
    assert_eq!(h.llm.request_count(), 4);
    assert_eq!(h.llm.prompt(0), "Plan this project.");
    assert!(h.llm.prompt(1).starts_with(
        "I don't see plan/app/overview.md on disk yet — you may have described writing"
    ));
    assert!(user.asked().is_empty(), "nothing to approve");
    assert!(!ws.join(OVERVIEW).exists());
    assert_eq!(run.steps[0].status, "failed");
}

#[tokio::test]
async fn the_overview_is_revised_and_re_read_until_the_user_approves_it() {
    let mut script = overview_script("cargo check");
    script.push(write(OVERVIEW, &overview_with("cargo test")));
    script.push(text("Changed the command."));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&["Use cargo test", "I edited it myself — re-read"]);

    let (run, ws) = run_with(&h, json!({ "overview_only": true }), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let asked = user.asked();
    assert_eq!(asked.len(), 3);
    assert!(shown(&asked[0]).contains("then approve to finish"));
    assert!(shown(&asked[0]).contains("cargo check"));
    // After the revision, and again after the re-read, the user sees the file as it is.
    assert!(shown(&asked[1]).contains("cargo test"));
    assert!(shown(&asked[2]).contains("cargo test"));
    let revise_at = request_asking(
        &h,
        "Please revise the overview. The user asked for: Use cargo test",
    );
    assert!(h
        .llm
        .system_prompt(revise_at)
        .starts_with("You are revising the project overview you already wrote."));
    assert!(h
        .llm
        .system_prompt(0)
        .contains("no stage 2 in this session"));
    // Overview only: one step, and nothing after it.
    assert_eq!(run.steps.len(), 1);
    assert_eq!(h.llm.request_count(), 4);
    assert!(std::fs::read_to_string(ws.join(OVERVIEW))
        .unwrap()
        .contains("cargo test"));
}

#[tokio::test]
async fn a_verification_command_naming_a_missing_file_is_sent_back_before_approval() {
    let mut script = overview_script("python3 -m py_compile app.py");
    script.push(write(
        OVERVIEW,
        &overview_with("python3 -m compileall -q ."),
    ));
    script.push(text("Replaced the command."));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&[]);

    let (run, _) = run_with(&h, json!({ "overview_only": true }), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let repair_at = request_asking(&h, "The overview needs one fix");
    let repair = h.llm.prompt(repair_at);
    assert!(
        repair.contains(
            "runs `python3 -m py_compile app.py`, which names `app.py` — a file that does not exist"
        ),
        "{repair}"
    );
    // The user is shown the repaired overview, not the guess.
    let asked = user.asked();
    assert_eq!(asked.len(), 1);
    assert!(shown(&asked[0]).contains("compileall"));
    assert_eq!(h.llm.request_count(), 4, "one repair, since it worked");
}

#[tokio::test]
async fn a_model_that_never_submits_an_outline_fails_the_run() {
    let h = harness(
        overview_script("cargo check"),
        text("Here is the outline: 1. Core"),
    )
    .await;
    let user = User::answering(&[]);

    let (run, ws) = run_with(&h, json!({}), &user).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some(
            "The model never produced a plan outline (no submit_plan_outline call) after 3 \
             attempts. The selected model may be too small for guided planning — try a larger \
             model."
        )
    );
    assert!(h.llm.was_asked("You did not call submit_plan_outline"));
    assert_eq!(run.steps[0].status, "succeeded");
    assert_eq!(run.steps[1].status, "failed");
    assert!(ws.join(OVERVIEW).exists(), "the approved overview stays");
    assert_eq!(
        user.asked().len(),
        1,
        "only the overview was up for approval"
    );
}

#[tokio::test]
async fn an_outline_that_builds_its_tests_last_is_sent_back_and_a_user_change_resubmits_it() {
    let mut script = overview_script("python3 -m pytest -q");
    script.push(outline(&[
        ("Core", "The engine."),
        ("Pytest suite", "All the tests."),
    ]));
    script.push(outline(&[
        ("Core and its tests", "The engine."),
        ("UI", "The screens."),
    ]));
    script.push(outline(&[("Core and its tests", "The engine.")]));
    script.push(write(
        "plan/app/phase-01-core-and-its-tests.md",
        &phase_file("01", "Core and its tests"),
    ));
    script.push(text("Wrote phase 01."));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&[APPROVE, "Drop the UI phase"]);

    let (run, _) = run_with(&h, json!({ "verification": "skip" }), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let repair_at = request_asking(&h, "The outline needs one fix");
    let repair = h.llm.prompt(repair_at);
    assert!(repair.contains("phase 02 (\"Pytest suite\") is where this plan creates its tests"));
    assert!(repair.contains("so phase(s) 01 would be verified"));
    assert!(h
        .llm
        .system_prompt(repair_at)
        .starts_with("You are revising the implementation-plan OUTLINE."));
    let asked = user.asked();
    // The user never sees the outline the runner sent back.
    assert!(shown(&asked[1]).contains("2 phase(s)"));
    assert!(shown(&asked[1]).contains("Core and its tests"));
    assert!(!shown(&asked[1]).contains("Pytest suite"));
    assert!(h
        .llm
        .was_asked("Please revise the outline. The user asked for: Drop the UI phase"));
    assert!(shown(&asked[2]).contains("1 phase(s)"));
    assert_eq!(step_output(&run, 1), "Outline approved — 1 phase(s)");
    assert_eq!(
        step_output(&run, 3),
        "Skipped — verification is off for this job"
    );
}

#[tokio::test]
async fn a_phase_file_that_stays_malformed_fails_the_run_and_names_the_problem() {
    let mut script = overview_script("cargo check");
    script.push(outline(&[("Core", "The engine.")]));
    script.push(write(PHASE_1, "# Phase 01 — Core\n\nDepends on: none\n"));
    let h = harness(script, text("Done.")).await;
    let user = User::answering(&[]);

    let (run, _) = run_with(&h, json!({}), &user).await;

    assert_eq!(run.status, "failed");
    let error = run.error.unwrap();
    assert!(
        error.starts_with(
            "Phase 01 (plan/app/phase-01-core.md) was still not written correctly after 3 \
             attempts — plan/app/phase-01-core.md is only 35 characters long"
        ),
        "{error}"
    );
    assert!(error.ends_with("try a larger model."));
    let retry_at = request_asking(&h, "Phase 01 is not correctly written");
    assert!(h
        .llm
        .prompt(retry_at)
        .contains("it looks truncated or empty. Do NOT ask questions."));
    assert_eq!(run.steps[2].status, "failed");
    assert_eq!(user.asked().len(), 2, "the plan never reached approval");
}

#[tokio::test]
async fn an_unattended_lite_run_revises_once_and_approves_itself() {
    let problems = "- (a) phase-02-ui.md: depends on phase 03, which does not exist";
    let mut script = script_through_planning();
    script.push(text(problems));
    script.push(write(PHASE_2, &phase_file("02", "UI, revised")));
    script.push(text("Fixed the dependency."));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&[]);
    let config = json!({ "run_mode": "unattended_plan", "verification": "lite", "use_git": false });

    let (run, ws) = run_with(&h, config, &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    // The overview and the outline still need a person; the plan does not.
    assert_eq!(user.asked().len(), 2);
    let write_at = request_asking(&h, "Now write ONLY Phase 01");
    assert!(!h
        .llm
        .tool_names(write_at)
        .iter()
        .any(|t| t == "ask_user_question"));
    assert!(!h.llm.system_prompt(write_at).contains("## Commit"));
    let revise_at = request_asking(&h, "A reviewer found problems with the phase files.");
    assert!(h.llm.prompt(revise_at).ends_with(problems));
    assert!(h
        .llm
        .system_prompt(revise_at)
        .starts_with("You are revising the phased implementation plan."));
    assert!(step_output(&run, 3).starts_with(
        "Verification: lite (1 round) — revised once for 1 blocking, 0 advisory, not re-checked."
    ));
    assert_eq!(
        step_output(&run, 6),
        "Approved automatically — run mode is \"Unattended plan\""
    );
    assert_eq!(
        step_output(&run, 7),
        "Skipped — run mode is \"Unattended plan\""
    );
    assert!(std::fs::read_to_string(ws.join(PHASE_2))
        .unwrap()
        .contains("UI, revised"));
    // One review only: nothing read the revision.
    assert_eq!(h.llm.request_count(), revise_at + 2);
}

#[tokio::test]
async fn a_full_review_stops_when_a_revision_writes_nothing() {
    let mut script = script_through_planning();
    script.push(text("- (b) phase-01-core.md: step 2 says TBD"));
    script.push(text("I see nothing to change."));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&[]);

    let (run, _) = run_with(&h, json!({ "run_mode": "unattended_plan" }), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(step_output(&run, 3).starts_with(
        "Verification finished with problems still open — 1 blocking, 0 advisory. Review \
         before approving:\n\n- (b) phase-01-core.md: step 2 says TBD"
    ));
    assert!(!h.llm.was_asked("unexpected"));
}

#[tokio::test]
async fn a_review_that_breaks_fails_its_step_and_the_run_goes_on_unverified() {
    let mut script = script_through_planning();
    script.push(Reply::Error);
    let h = harness(script, Reply::Error).await;
    let user = User::answering(&[]);

    let (run, _) = run_with(&h, json!({ "run_mode": "unattended_plan" }), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(run.steps[3].status, "failed");
    assert!(run.steps[3].error.is_some());
    assert_eq!(run.steps[7].status, "succeeded");
}

#[tokio::test]
async fn a_change_asked_for_at_the_last_approval_is_made_and_reviewed_once_more() {
    let mut script = script_through_planning();
    script.push(text("PLAN OK"));
    script.push(write(PHASE_1, &phase_file("01", "Core, with logging")));
    script.push(text("Added logging."));
    script.push(text("PLAN OK"));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&[APPROVE, APPROVE, "Add logging to phase 01"]);

    let (run, _) = run_with(&h, json!({}), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(user.asked().len(), 4, "asked again after the change");
    let revise_at = request_asking(
        &h,
        "Please revise the phased plan. The user asked for: Add logging",
    );
    assert!(h
        .llm
        .prompt(revise_at + 2)
        .starts_with("Review the phase files in plan/app/"));
    assert_eq!(h.llm.request_count(), revise_at + 3);
    assert!(step_output(&run, 6).starts_with("Plan approved → plan/app/\n\n---\n\nAdded logging."));
}

#[tokio::test]
async fn dismissing_a_question_cancels_the_run_and_a_broken_one_fails_it() {
    let h = harness(overview_script("cargo check"), text("unexpected request")).await;
    let user = User::replying(vec![Err("Cancelled".into())]);
    let (run, ws) = run_with(&h, json!({}), &user).await;
    assert_eq!(run.status, "cancelled");
    assert!(ws.join(OVERVIEW).exists());
    assert_eq!(h.llm.request_count(), 2, "nothing ran after the question");

    let h = harness(overview_script("cargo check"), text("unexpected request")).await;
    let user = User::replying(vec![Err("Prompt channel closed".into())]);
    let (run, _) = run_with(&h, json!({}), &user).await;
    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("The run stopped because a question could not be asked: Prompt channel closed")
    );
    assert_eq!(h.llm.request_count(), 2);
}

// ── The chain into coding, and a planning skill ─────────────────────────

#[tokio::test]
async fn a_chain_starts_a_coding_job_on_the_reviewed_plan() {
    let mut script = script_through_planning();
    script.push(text("PLAN OK"));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&[]);
    let config = json!({
        "run_mode": "unattended_chain",
        "chain_models": { "coding": {
            "model_remote_base_url": "http://coder:3000",
            "model_remote_model_id": "coder-35b"
        } },
        "coding_run": { "max_turns": 120 }
    });

    let (run, ws) = run_with(&h, config, &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let handoff = step_output(&run, 7);
    assert!(
        handoff.starts_with("Started coding job ")
            && handoff.ends_with(
                "on the plan in plan/app/, on coder-35b. The last review found nothing outstanding."
            ),
        "{handoff}"
    );
    let jobs = h.db.list_jobs().unwrap();
    let coding = jobs
        .iter()
        .find(|j| j.job_type == "autonomous_coding")
        .expect("a coding job");
    assert_eq!(coding.name, "guided_planning — coding");
    assert_eq!(coding.parent_job_id, Some(run.job_id));
    let job = h.db.get_job(coding.id).unwrap();
    assert_eq!(job.working_dir, ws.to_string_lossy());
    assert_eq!(job.model_remote_model_id.as_deref(), Some("coder-35b"));
    let cfg: Value = serde_json::from_str(job.type_config.as_deref().unwrap()).unwrap();
    assert_eq!(cfg["plan_dir"], OUT);
    assert_eq!(cfg["max_turns"], 120);
    assert_eq!(cfg["open_findings"], json!([]));
    let runs = h.db.list_job_runs(coding.id).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].trigger, "chained");
    h.runner.cancel_run(runs[0].id);
    wait_for_run(&h.db, runs[0].id).await;
}

#[tokio::test]
async fn a_chain_whose_review_broke_starts_nothing() {
    let mut script = script_through_planning();
    script.push(Reply::Error);
    let h = harness(script, Reply::Error).await;
    let user = User::answering(&[]);

    let (run, _) = run_with(&h, json!({ "run_mode": "unattended_chain" }), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        step_output(&run, 7),
        "Not started — verification did not run, so nothing has checked this plan"
    );
    assert!(!h
        .db
        .list_jobs()
        .unwrap()
        .iter()
        .any(|j| j.job_type == "autonomous_coding"));
}

#[tokio::test]
async fn a_planning_skill_shapes_the_interview_the_outline_and_the_review() {
    let mut script = script_through_planning();
    script.push(text("PLAN OK"));
    let h = harness(script, text("unexpected request")).await;
    let dir = h.core.data_dir.join("skills").join("web-game");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: web-game\ndescription: Games for the browser\n---\n\n# Web game\n\n## Questions\n\n- Which engine?\n\n## Plan requirements\n\n- Phase 01 sets up the test runner.\n",
    )
    .unwrap();
    let user = User::answering(&[]);
    let config = json!({ "run_mode": "unattended_plan", "planning_skill": "web-game" });

    let (run, _) = run_with(&h, config, &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let first = step_output(&run, 0).lines().next().unwrap_or_default();
    assert_eq!(
        first,
        "Overview approved → plan/app/overview.md · planning skill: web-game"
    );
    assert!(h
        .llm
        .system_prompt(0)
        .contains("<skill_content name=\"web-game\">\n# Web game"));
    let outline = (0..h.llm.request_count())
        .find(|i| {
            h.llm
                .system_prompt(*i)
                .contains("submit_plan_outline` exactly once")
        })
        .unwrap();
    assert!(h
        .llm
        .system_prompt(outline)
        .ends_with("- Phase 01 sets up the test runner."));
    let review = (0..h.llm.request_count())
        .find(|i| h.llm.system_prompt(*i).contains("INDEPENDENT reviewer"))
        .unwrap();
    let reviewer = h.llm.system_prompt(review);
    assert!(reviewer.contains("exactly five kinds"));
    assert!(reviewer.contains("--- PLAN REQUIREMENTS (from the planning skill the user chose) ---\n- Phase 01 sets up the test runner."));
}

#[tokio::test]
async fn a_planning_skill_that_cannot_be_found_fails_the_run_before_any_turn() {
    let h = harness(vec![], text("unexpected request")).await;
    let user = User::answering(&[]);

    let (run, _) = run_with(&h, json!({ "planning_skill": "nope" }), &user).await;

    assert_eq!(run.status, "failed");
    let error = run.error.unwrap();
    assert!(
        error.starts_with("Couldn't read the planning skill \"nope\": no skill named \"nope\"."),
        "{error}"
    );
    assert_eq!(h.llm.request_count(), 0);
}

// ── The asset spec and the 3D model list ────────────────────────────────

fn submit(tool: &'static str, args: Value) -> Reply {
    Reply::ToolCall(tool, args.to_string())
}

fn with_an_image_model(h: &Harness) {
    haruspex_core::settings::put_section_value(
        &h.db,
        haruspex_core::settings::section_for_app_key("imageModels"),
        &json!({ "imageModels": [{ "id": "ming", "kind": "comfyui" }] }),
    )
    .unwrap();
}

#[tokio::test]
async fn an_attended_run_lists_its_3d_models_and_makes_their_job_for_the_user() {
    let mut script = script_through_planning();
    script.push(text("PLAN OK"));
    script.push(submit(
        "submit_plan_model_spec",
        json!({
            "style": "low-poly, flat colours",
            "entries": [
                { "id": "crate", "title": "Wooden crate", "description": "A plank box.", "height_m": 0.6 },
                { "id": "door", "title": "Door", "description": "An oak door.", "height_m": 2 }
            ]
        }),
    ));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&[]);

    let (run, ws) = run_with(&h, json!({ "generate_models": true }), &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        step_output(&run, 5).lines().next().unwrap(),
        "Wrote plan/app/models.json — 2 model(s): crate, door."
    );
    let spec = std::fs::read_to_string(ws.join("plan/app/models.json")).unwrap();
    assert!(
        spec.contains("\"id\": \"crate\"") && spec.ends_with("}\n"),
        "{spec}"
    );
    let overview = std::fs::read_to_string(ws.join(OVERVIEW)).unwrap();
    assert!(overview.contains("## 3D models"));
    assert!(overview.contains("| `crate` | 0.6 m | — |"), "{overview}");
    assert!(overview.contains("| `door` | 2 m | — |"), "{overview}");

    // Every planning turn knew the models were coming; the list turn is about nothing else.
    assert!(h
        .llm
        .system_prompt(0)
        .contains("3D MODELS ARE BUILT FOR THIS PLAN"));
    let list = request_asking(&h, "list the 3D models it needs");
    assert!(!h.llm.system_prompt(list).contains("3D MODELS ARE BUILT"));
    let mut offered = h.llm.tool_names(list);
    offered.sort();
    assert!(offered.contains(&"submit_plan_model_spec".to_string()));
    assert!(!offered
        .iter()
        .any(|t| t == "fs_write_text" || t == "ask_user_question"));

    let handoff = step_output(&run, 7);
    let made = h.db.list_jobs().unwrap();
    let models = made
        .iter()
        .find(|j| j.job_type == "model_generation")
        .expect("a 3D job");
    assert_eq!(
        handoff,
        format!(
            "Created 3D models job {} from plan/app/models.json; start it from the Jobs tab.",
            models.id
        )
    );
    let cfg: Value = serde_json::from_str(
        h.db.get_job(models.id)
            .unwrap()
            .type_config
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cfg["run_mode"], "attended");
    assert_eq!(cfg["spec_path"], "plan/app/models.json");
    assert!(
        h.db.list_job_runs(models.id).unwrap().is_empty(),
        "made, not started"
    );
}

#[tokio::test]
async fn a_chain_with_art_writes_the_spec_and_starts_the_asset_run_first() {
    let mut script = script_through_planning();
    script.push(text("PLAN OK"));
    script.push(submit(
        "submit_plan_asset_spec",
        json!({
            "style": "flat pixel art, thick outlines",
            "targetSize": 32,
            "anchorSheet": "items",
            "entries": [{ "id": "coin", "kind": "sprite", "prompt": "a gold coin", "sheet": "items" }]
        }),
    ));
    let h = harness(script, text("unexpected request")).await;
    with_an_image_model(&h);
    let user = User::answering(&[]);
    let config = json!({ "run_mode": "unattended_chain", "generate_assets": true });

    let (run, ws) = run_with(&h, config, &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        step_output(&run, 4).lines().next().unwrap(),
        "Wrote plan/app/assets.json — 1 asset(s): coin."
    );
    assert!(ws.join("plan/app/assets.json").is_file());
    let overview = std::fs::read_to_string(ws.join(OVERVIEW)).unwrap();
    assert!(overview.contains("## Assets\n"), "{overview}");
    assert!(overview.contains("| `coin` |"), "{overview}");
    assert!(h
        .llm
        .system_prompt(0)
        .contains("ART IS GENERATED FOR THIS PLAN"));

    // The asset run goes first, and starts the coding run itself when it is
    // done, on the coding stage's model and settings.
    let jobs = h.db.list_jobs().unwrap();
    let assets = jobs
        .iter()
        .find(|j| j.job_type == "asset_generation")
        .expect("an asset job");
    let cfg: Value = serde_json::from_str(
        h.db.get_job(assets.id)
            .unwrap()
            .type_config
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cfg["spec_path"], "plan/app/assets.json");
    assert_eq!(cfg["run_mode"], "unattended");
    assert_eq!(cfg["code_textures"], true);
    assert_eq!(cfg["target_size"], 32);
    assert_eq!(cfg["chain_base_name"], "guided_planning");
    assert_eq!(cfg["coding_run"]["plan_dir"], OUT);
    assert!(
        cfg.get("chain_next_job_id").is_none(),
        "no 3D run to start next"
    );
    let handoff = step_output(&run, 7);
    assert_eq!(
        handoff,
        format!(
            "Started asset job {} (run {}) on 1 asset(s) from plan/app/assets.json, on the \
             Settings model. It starts the coding run, on the Settings model, when it finishes.",
            assets.id,
            h.db.list_job_runs(assets.id).unwrap()[0].id
        )
    );
    assert!(
        !jobs.iter().any(|j| j.job_type == "autonomous_coding"),
        "the asset run makes it"
    );
    let runs = h.db.list_job_runs(assets.id).unwrap();
    h.runner.cancel_run(runs[0].id);
    wait_for_run(&h.db, runs[0].id).await;
}

#[tokio::test]
async fn a_chain_with_art_but_no_image_model_says_so() {
    let mut script = script_through_planning();
    script.push(text("PLAN OK"));
    let h = harness(script, text("unexpected request")).await;
    let user = User::answering(&[]);
    let config = json!({ "run_mode": "unattended_chain", "generate_assets": true });

    let (run, _) = run_with(&h, config, &user).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        step_output(&run, 4),
        "Skipped — run mode is \"Unattended plan + code\", so nothing would run it"
    );
    assert!(!h.llm.system_prompt(0).contains("ART IS GENERATED"));
    let handoff = step_output(&run, 7);
    assert!(
        handoff.contains(
            " Assets were requested but no image backend is configured, so none were generated."
        ),
        "{handoff}"
    );
    let coding =
        h.db.list_jobs()
            .unwrap()
            .into_iter()
            .find(|j| j.job_type == "autonomous_coding")
            .unwrap();
    let runs = h.db.list_job_runs(coding.id).unwrap();
    h.runner.cancel_run(runs[0].id);
    wait_for_run(&h.db, runs[0].id).await;
}

/// A user at the window, who has an editor: they open the overview in it,
/// then approve.
#[derive(Default)]
struct Editor {
    asked: Mutex<Vec<UserQuestionRequest>>,
    opened: Mutex<Vec<ReviewEditorRequest>>,
}

#[async_trait]
impl InteractionDelegate for Editor {
    fn can_edit_files(&self) -> bool {
        true
    }

    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        let first = self.asked.lock().unwrap().is_empty();
        self.asked.lock().unwrap().push(req);
        Ok(if first { "Edit here" } else { APPROVE }.into())
    }

    async fn request_approval(
        &self,
        _: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }

    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        _: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        self.opened.lock().unwrap().push(req);
        Ok(ReviewEditorResponse {
            accepted: true,
            payload: json!({}),
        })
    }
}

#[tokio::test]
async fn at_the_window_edit_here_opens_the_overview_in_the_editor_then_asks_again() {
    let h = harness(overview_script("cargo check"), text("unexpected request")).await;
    let user = Arc::new(Editor::default());
    let ws = h.workspace("ws");
    let config = json!({
        "overview_only": true,
        "plan_output_dir": OUT,
        "web_research": false,
    });
    let job_id = make_job(&h.db, "guided_planning", Some(&ws), Some(config), &[]);
    let run_id = h
        .runner
        .run_now_with_delegate(job_id, "manual", user.clone())
        .unwrap();
    let run = wait_for_run(&h.db, run_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let asked = user.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(
        asked[0].options,
        [APPROVE, "Edit here", "I edited it myself — re-read"]
    );
    assert_eq!(
        asked[0].option_details[1].description.as_deref(),
        Some("Open the overview in the editor.")
    );
    assert!(asked[0].option_details[0].recommended);
    assert!(asked[0].body.as_deref().unwrap().contains("cargo check"));
    let opened = user.opened.lock().unwrap().clone();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].kind, "workdir_files");
    assert_eq!(opened[0].payload["files"], json!([OVERVIEW]));
    assert_eq!(opened[0].payload["title"], "Project overview");
}
