//! `audit` runs against a scripted model: the samples and what they submit,
//! the clusters each verification turn is asked about, the report and where
//! it goes, the stored findings, and how a failed or cancelled run is marked.

mod common;

use serde_json::{json, Value};

use haruspex_core::jobs::pipelines::audit::{
    DEFAULT_SAMPLE_INSTRUCTIONS, MAX_VERIFICATIONS, SYNTHESIS_PROMPT,
};

use common::{
    harness_with, make_job, result_of, run_job, wait_for_run, wait_until, Harness, Reply,
};

const PROMPT: &str = "Audit the repo";

async fn harness(script: Vec<Reply>, fallback: Reply) -> Harness {
    harness_with(script, fallback, 0, |_| {}).await
}

fn finding(file: &str, lines: &str, title: &str) -> Value {
    json!({ "file": file, "lines": lines, "title": title, "severity": "medium" })
}

fn findings(list: &[Value]) -> Reply {
    Reply::ToolCall("submit_findings", json!({ "findings": list }).to_string())
}

fn verdict(args: Value) -> Reply {
    Reply::ToolCall("submit_verdict", args.to_string())
}

fn audit_job(h: &Harness, config: Value) -> (i64, std::path::PathBuf) {
    let ws = h.workspace("repo");
    std::fs::write(ws.join("a.ts"), "export const a = 1;\n").unwrap();
    let job_id = make_job(&h.user, "audit", Some(&ws), Some(config), &[PROMPT]);
    (job_id, ws)
}

fn output(run: &haruspex_core::db::JobRunWithSteps, step: usize) -> &str {
    run.steps[step].output.as_deref().unwrap_or_default()
}

#[tokio::test]
async fn a_run_plans_three_samples_and_a_synthesis_by_default() {
    let h = harness(vec![], findings(&[])).await;
    let ws = h.workspace("repo");
    let job_id = make_job(&h.user, "audit", Some(&ws), None, &[PROMPT]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let authored: Vec<&str> = run
        .steps
        .iter()
        .map(|s| s.prompt_authored.as_str())
        .collect();
    assert_eq!(authored, vec![PROMPT, PROMPT, PROMPT, SYNTHESIS_PROMPT]);
    assert_eq!(h.llm.request_count(), 3, "nothing to verify");
}

#[tokio::test]
async fn a_run_samples_verifies_and_writes_the_report() {
    let found = finding("src/a.ts", "3", "Duplicated parser");
    let h = harness(
        vec![
            findings(std::slice::from_ref(&found)),
            findings(&[found]),
            verdict(json!({ "verdict": "confirmed", "evidence": "seen" })),
        ],
        Reply::Echo,
    )
    .await;
    let (job_id, ws) = audit_job(&h, json!({ "num_runs": 2, "output_file": "AUDIT.md" }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(run.steps.len(), 3, "two samples and the synthesis");
    assert!(run.steps.iter().all(|s| s.status == "succeeded"));

    // Each sample is the job's prompt and the instructions, with the
    // read-only tools and the one it reports through.
    let sample_prompt = format!("{PROMPT}\n\n{DEFAULT_SAMPLE_INSTRUCTIONS}");
    assert_eq!(h.llm.prompt(0), sample_prompt);
    assert_eq!(h.llm.prompt(1), sample_prompt);
    assert_eq!(run.steps[0].prompt_rendered, sample_prompt);
    let mut tools = h.llm.tool_names(0);
    tools.sort();
    assert_eq!(
        tools,
        vec![
            "code_glob",
            "code_grep",
            "fs_list_dir",
            "fs_read_text",
            "recall_result",
            "submit_findings"
        ]
    );
    assert!(output(&run, 0).starts_with("**1 finding(s)**\n\n```json\n["));
    assert!(output(&run, 0).contains("\"title\": \"Duplicated parser\""));
    for sample in &run.steps[..2] {
        assert_eq!(sample.stats.as_ref().map(|s| s.model_calls), Some(1));
    }

    // One cluster, so one verification turn, about that finding.
    assert_eq!(h.llm.request_count(), 3);
    assert!(h.llm.prompt(2).starts_with(
        "Finding under review:\nLocation: src/a.ts:3\nClaim: Duplicated parser\n\nRigorously verify"
    ));
    let mut tools = h.llm.tool_names(2);
    tools.sort();
    assert_eq!(tools[tools.len() - 1], "submit_verdict");
    assert!(!tools.contains(&"submit_findings".to_string()));
    assert_eq!(run.steps[2].prompt_rendered, SYNTHESIS_PROMPT);
    assert_eq!(
        run.steps[2].stats.as_ref().map(|s| s.model_calls),
        Some(1),
        "the synthesis step counts its verification turns"
    );

    let report = std::fs::read_to_string(ws.join("AUDIT.md")).unwrap();
    assert!(report.starts_with("# Audit report: audit\n\n2 sample runs · **1 verified** finding of 1 distinct · 0 filtered out\n"));
    assert!(report.contains(
        "### 1. Duplicated parser\n\n`src/a.ts:3` · severity: medium · found by 2/2 runs\n"
    ));
    assert!(report.contains("> **Verification:** seen"));
    assert_eq!(
        output(&run, 2),
        format!("{report}\n\n_Report written to AUDIT.md._")
    );
    assert_eq!(
        result_of(&run),
        json!({
            "numRuns": 2,
            "findings": [{
                "title": "Duplicated parser",
                "location": "src/a.ts:3",
                "severity": "medium",
                "category": null,
                "consensus": 2,
                "verdict": "confirmed",
                "evidence": "seen",
                "detail": null
            }]
        })
    );
}

#[tokio::test]
async fn only_confirmed_findings_are_reported_as_verified() {
    let h = harness(
        vec![
            findings(&[
                finding("a.rs", "10", "shared dup"),
                finding("b.rs", "5", "one-off"),
            ]),
            findings(&[finding("a.rs", "11", "shared dup again")]),
            // The cluster two runs agreed on is verified first.
            verdict(json!({
                "verdict": "confirmed",
                "evidence": "both sites exist",
                "location": " a.rs:40-48 "
            })),
            verdict(json!({ "verdict": "refuted", "evidence": "no such code" })),
        ],
        Reply::Echo,
    )
    .await;
    let (job_id, _ws) = audit_job(&h, json!({ "num_runs": 2 }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(h.llm.request_count(), 4, "one verification per cluster");
    assert!(h.llm.prompt(2).contains("Location: a.rs:10-11\n"));
    assert!(h
        .llm
        .prompt(3)
        .contains("Location: b.rs:5\nClaim: one-off\n"));
    let report = output(&run, 2);
    assert!(report.contains("### 1. shared dup again"));
    assert!(report.contains("`a.rs:40-48` _(finding cited `a.rs:10-11`)_"));
    assert!(report.contains("found by 2/2 runs"));
    assert!(report.contains("## Filtered out (not verified)"));
    assert!(report.contains("- `b.rs:5` — one-off _(refuted)_ — no such code"));
    assert!(!report.contains("### 2."));
    let result = result_of(&run);
    assert_eq!(result["findings"][0]["location"], "a.rs:40-48");
    assert_eq!(result["findings"][1]["verdict"], "refuted");
}

#[tokio::test]
async fn a_cluster_with_no_verdict_is_uncertain_not_verified() {
    // The verification turn talks instead of submitting a verdict.
    let h = harness(
        vec![findings(&[finding("a.rs", "1", "maybe a bug")])],
        Reply::Text("It looks plausible to me.".into()),
    )
    .await;
    let (job_id, _ws) = audit_job(&h, json!({ "num_runs": 1 }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let report = output(&run, 1);
    assert!(report.contains("**0 verified** findings of 1 distinct · 1 filtered out"));
    assert!(report.contains("_No findings survived source verification._"));
    assert!(report.contains("- `a.rs:1` — maybe a bug _(uncertain)_"));
    assert_eq!(result_of(&run)["findings"][0]["verdict"], "uncertain");
    assert_eq!(result_of(&run)["findings"][0]["evidence"], Value::Null);
}

#[tokio::test]
async fn verification_stops_at_the_cap_and_keeps_the_rest_unverified() {
    let many: Vec<Value> = (0..MAX_VERIFICATIONS + 2)
        .map(|i| finding(&format!("f{i:02}.rs"), "1", &format!("t{i}")))
        .collect();
    let h = harness(
        vec![findings(&many)],
        verdict(json!({ "verdict": "confirmed" })),
    )
    .await;
    let (job_id, _ws) = audit_job(&h, json!({ "num_runs": 1 }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(h.llm.request_count(), 1 + MAX_VERIFICATIONS);
    let result = result_of(&run);
    let all = result["findings"].as_array().unwrap();
    assert_eq!(all.len(), MAX_VERIFICATIONS + 2);
    let confirmed = all.iter().filter(|f| f["verdict"] == "confirmed").count();
    assert_eq!(confirmed, MAX_VERIFICATIONS);
    let capped: Vec<&Value> = all.iter().filter(|f| f["verdict"] == "uncertain").collect();
    assert_eq!(capped.len(), 2);
    assert_eq!(
        capped[0]["evidence"],
        "Not verified — exceeded the 50-finding verification cap."
    );
}

#[tokio::test]
async fn the_jobs_own_instructions_replace_the_defaults() {
    let h = harness(
        vec![findings(&[finding("a.rs", "1", "x")])],
        verdict(json!({ "verdict": "refuted" })),
    )
    .await;
    let (job_id, _ws) = audit_job(
        &h,
        json!({
            "num_runs": 1,
            "sample_instructions": "CUSTOM SAMPLE GUIDANCE",
            "verify_instructions": "CUSTOM VERIFY RUBRIC"
        }),
    );

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        h.llm.prompt(0),
        format!("{PROMPT}\n\nCUSTOM SAMPLE GUIDANCE")
    );
    assert_eq!(
        h.llm.prompt(1),
        "Finding under review:\nLocation: a.rs:1\nClaim: x\n\nCUSTOM VERIFY RUBRIC"
    );
}

#[tokio::test]
async fn a_report_that_cannot_be_written_is_noted_and_the_run_still_succeeds() {
    let h = harness(vec![findings(&[])], Reply::Echo).await;
    let (job_id, ws) = audit_job(&h, json!({ "num_runs": 1, "output_file": "../outside.md" }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(output(&run, 1).contains("\n\n_Could not write ../outside.md: "));
    assert!(!ws.parent().unwrap().join("outside.md").exists());
}

#[tokio::test]
async fn no_file_is_written_when_the_job_names_none() {
    let h = harness(vec![findings(&[])], Reply::Echo).await;
    let (job_id, ws) = audit_job(&h, json!({ "num_runs": 1 }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(output(&run, 0), "**0 finding(s)**\n\n```json\n[]\n```");
    assert!(!output(&run, 1).contains("Report written"));
    assert_eq!(std::fs::read_dir(&ws).unwrap().count(), 1, "only a.ts");
    assert!(
        run.steps[1].stats.is_none(),
        "a synthesis with nothing to verify made no model call"
    );
    assert_eq!(result_of(&run), json!({ "numRuns": 1, "findings": [] }));
}

#[tokio::test]
async fn a_sample_that_fails_is_the_step_marked_failed() {
    let mut script = vec![findings(&[])];
    script.extend(std::iter::repeat_n(Reply::Error, 20));
    let h = harness(script, Reply::Error).await;
    let (job_id, _ws) = audit_job(&h, json!({ "num_runs": 3 }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert!(run.error.is_some());
    let statuses: Vec<&str> = run.steps.iter().map(|s| s.status.as_str()).collect();
    assert_eq!(statuses, vec!["succeeded", "failed", "pending", "pending"]);
    assert_eq!(run.steps[1].error, run.error);
    assert!(run.result_json.is_none());
}

#[tokio::test]
async fn a_verification_that_fails_marks_the_synthesis_step_failed() {
    let mut script = vec![findings(&[finding("a.rs", "1", "x")])];
    script.extend(std::iter::repeat_n(Reply::Error, 20));
    let h = harness(script, Reply::Error).await;
    let (job_id, _ws) = audit_job(&h, json!({ "num_runs": 1, "output_file": "AUDIT.md" }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    let statuses: Vec<&str> = run.steps.iter().map(|s| s.status.as_str()).collect();
    assert_eq!(statuses, vec!["succeeded", "failed"]);
    assert!(run.steps[1].error.is_some());
}

#[tokio::test]
async fn cancelling_during_a_sample_marks_the_run_and_that_step_cancelled() {
    let h = harness_with(vec![], findings(&[]), 500, |_| {}).await;
    let (job_id, _ws) = audit_job(&h, json!({ "num_runs": 3 }));

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    wait_until("the first sample reaches the model", || {
        h.llm.in_flight() == 1
    })
    .await;
    assert!(h.runner.cancel_run(None, run_id));
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "cancelled");
    assert_eq!(run.steps[0].status, "cancelled");
    assert_eq!(run.steps[1].status, "pending");
    // The run has ended, so no later sample can start: one request was all
    // it ever sent.
    assert!(!h.runner.is_busy(&h.scope(), job_id));
    assert_eq!(h.llm.received_count(), 1, "no later sample started");
}

// ── Saving to a notebook ────────────────────────────────────────────────

fn notebook_of(h: &Harness, id: &str) -> haruspex_core::db::notebooks::NotebookDetail {
    h.user.notebook_get(id).unwrap()
}

fn rows_of(h: &Harness, card_id: &str) -> Vec<Value> {
    h.user
        .notebook_rows_get(card_id, 0, 100)
        .unwrap()
        .iter()
        .map(|r| serde_json::from_str(&r.cells).unwrap())
        .collect()
}

#[tokio::test]
async fn a_run_that_asks_saves_its_findings_to_a_new_notebook_and_says_so() {
    let found = finding("src/a.ts", "3", "Duplicated parser");
    let h = harness(
        vec![
            findings(std::slice::from_ref(&found)),
            verdict(json!({ "verdict": "confirmed", "evidence": "seen" })),
        ],
        findings(&[]),
    )
    .await;
    let mut events = h.core.events.subscribe();
    let (job_id, _) = audit_job(&h, json!({ "num_runs": 1, "notebook_output": "new" }));

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let saved = &result_of(&run)["savedToNotebook"];
    let id = saved["notebookId"].as_str().expect("a notebook");
    assert!(saved["message"]
        .as_str()
        .unwrap()
        .starts_with("Saved audit's results to audit · "));
    let nb = notebook_of(&h, id);
    let titles: Vec<&str> = nb.cards.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, vec!["Audit summary", "Findings"]);
    let rows = rows_of(&h, &nb.cards[1].id);
    assert_eq!(rows[0]["finding"], "Duplicated parser");
    assert_eq!(rows[0]["triage"], "Open");

    // The window and remote clients are told, so an open notebook reloads.
    let mut told = false;
    while let Some(ev) = events.try_recv() {
        if let haruspex_core::events::CoreEvent::NotebookChanged {
            notebook_id,
            card_ids,
        } = ev.event
        {
            told |= notebook_id == id && card_ids.len() == 2;
        }
    }
    assert!(
        told,
        "a notebookChanged event for the new notebook and its cards"
    );
}

#[tokio::test]
async fn a_kept_notebook_is_updated_and_a_finding_gone_is_marked_not_found() {
    let found = finding("src/a.ts", "3", "Duplicated parser");
    let h = harness(
        vec![
            findings(std::slice::from_ref(&found)),
            verdict(json!({ "verdict": "confirmed", "evidence": "seen" })),
            findings(&[]),
        ],
        findings(&[]),
    )
    .await;
    let (job_id, _) = audit_job(&h, json!({ "num_runs": 1, "notebook_output": "one" }));

    let first = run_job(&h, job_id).await;
    assert_eq!(first.status, "succeeded", "{:?}", first.error);
    let id = result_of(&first)["savedToNotebook"]["notebookId"]
        .as_str()
        .unwrap()
        .to_string();
    let config: Value = serde_json::from_str(
        h.user
            .get_job(job_id)
            .unwrap()
            .type_config
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        config["notebook_output_id"],
        id.as_str(),
        "the job keeps its notebook"
    );
    assert_eq!(config["num_runs"], 1, "and the rest of its settings");

    let second = run_job(&h, job_id).await;
    assert_eq!(second.status, "succeeded", "{:?}", second.error);
    let saved = &result_of(&second)["savedToNotebook"];
    assert_eq!(saved["notebookId"], id.as_str(), "the same notebook");
    assert!(saved["message"]
        .as_str()
        .unwrap()
        .starts_with("Updated audit with"));
    let nb = notebook_of(&h, &id);
    assert!(
        nb.cards[0].body.starts_with("Last run "),
        "{}",
        nb.cards[0].body
    );
    let rows = rows_of(&h, &nb.cards[1].id);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["triage"], "Not found");
}

#[tokio::test]
async fn a_run_that_does_not_ask_saves_nothing() {
    let h = harness(vec![], findings(&[])).await;
    let (job_id, _) = audit_job(&h, json!({ "num_runs": 1 }));
    let run = run_job(&h, job_id).await;
    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(result_of(&run).get("savedToNotebook").is_none());
    assert!(h.user.notebook_list(false).unwrap().is_empty());
}
