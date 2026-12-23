//! `haruspex-core::jobs` end to end, against a scripted model: the three
//! Rust-owned pipelines (research, email digest, news digest) and what they
//! leave in the database, the types the runner refuses, cancel, the queue,
//! and the scheduler with its two pauses.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use haruspex_core::db::{InstanceDb, JobInput, JobStepInput, UserDb};
use haruspex_core::events::CoreEvent;
use haruspex_core::jobs::{JobScheduler, RUST_OWNED_JOB_TYPES};
use haruspex_core::settings::{put_section_value, SettingsSection};
use haruspex_core::tools::native::email::{EmailListingSummary, EmailService};
use haruspex_core::tools::native::web::{WebFetchedPage, WebResearchService, WebSearchHit};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, CancellationToken, InteractionDelegate, UserQuestionRequest,
};

use common::{
    harness_with, job_input, make_job, result_of, wait_for_run, wait_until, Harness, Reply,
};

/// A harness whose core has an inbox and a web, and whose model echoes once
/// its script runs out.
async fn harness(script: Vec<Reply>, delay_ms: u64) -> Harness {
    harness_with(script, Reply::Echo, delay_ms, |config| {
        config.email = Some(Arc::new(TwoMessageInbox));
        config.web_research = Some(Arc::new(OneFeedWeb));
    })
    .await
}

/// An inbox that lists the same two unread messages for every account.
struct TwoMessageInbox;

#[async_trait]
impl EmailService for TwoMessageInbox {
    async fn list_recent(
        &self,
        account: Value,
        _hours: Option<u32>,
        _max_results: Option<u32>,
        _unseen_only: bool,
        _folder: Option<String>,
    ) -> Result<Vec<EmailListingSummary>, String> {
        let account_id = account["id"].as_str().unwrap_or_default().to_string();
        let listing = |message_id: &str, name: &str, subject: &str| EmailListingSummary {
            account_id: account_id.clone(),
            message_id: message_id.into(),
            from_name: name.into(),
            from_email: format!("{}@example.com", name.to_lowercase()),
            subject: subject.into(),
            date: "2026-12-01T09:00:00Z".into(),
            snippet: format!("About {subject}"),
        };
        Ok(vec![
            listing("m1", "Ann", "Invoice due"),
            listing("m2", "Bob", "Lunch?"),
        ])
    }

    async fn read_message(&self, _account: Value, _message_id: &str) -> Result<String, String> {
        Err("not used".into())
    }
}

const FEED_URL: &str = "https://news.example/rss";
const FEED: &str = r#"<rss><channel><title>Example News</title>
<item><title>Rust 2.0 released</title><link>https://news.example/rust</link><guid>g-rust</guid><description>&lt;p&gt;Big &amp;amp; fast&lt;/p&gt;</description></item>
<item><title>Weather</title><link>https://news.example/weather</link><guid>g-weather</guid></item>
</channel></rss>"#;

/// A web that serves one feed and fails every other address.
struct OneFeedWeb;

#[async_trait]
impl WebResearchService for OneFeedWeb {
    async fn search(
        &self,
        _q: &str,
        _r: Option<&str>,
        _deep: bool,
    ) -> Result<Vec<WebSearchHit>, String> {
        Err("not used".into())
    }
    async fn fetch_url(&self, _url: &str) -> Result<WebFetchedPage, String> {
        Err("not used".into())
    }
    async fn fetch_document(&self, url: &str) -> Result<String, String> {
        if url == FEED_URL {
            Ok(FEED.into())
        } else {
            Err("HTTP 503".into())
        }
    }
}

fn scheduled(mut input: JobInput, kind: &str, config: Option<&str>, due: i64) -> JobInput {
    input.schedule_kind = kind.into();
    input.schedule_config = config.map(String::from);
    input.next_due_at = Some(due);
    input
}

fn research_job(db: &UserDb, name: &str, steps: &[(&str, bool)]) -> i64 {
    let job_id = db.create_job(&job_input(name, "research")).unwrap();
    let steps: Vec<JobStepInput> = steps
        .iter()
        .map(|(prompt, deep_research)| JobStepInput {
            prompt: (*prompt).into(),
            deep_research: *deep_research,
        })
        .collect();
    db.replace_job_steps(job_id, &steps).unwrap();
    job_id
}

fn digest_job(db: &UserDb, job_type: &str, config: Value) -> i64 {
    let mut input = job_input(job_type, job_type);
    input.type_config = Some(config.to_string());
    db.create_job(&input).unwrap()
}

fn add_email_account(db: &InstanceDb) {
    put_section_value(
        db,
        SettingsSection::Integrations,
        &json!({ "integrations": { "email": { "accounts": [
            { "id": "acct", "label": "Work", "enabled": true }
        ]}}}),
    )
    .unwrap();
}

#[tokio::test]
async fn research_feeds_each_step_the_output_of_the_one_before() {
    let h = harness(vec![Reply::Text("Findings A".into())], 0).await;
    let job_id = research_job(
        &h.user,
        "Chain",
        &[("Find A", false), ("Summarise it", true)],
    );

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "succeeded");
    assert_eq!(h.llm.prompt(0), "Find A");
    assert_eq!(h.llm.prompt(1), "Findings A\n\nSummarise it");
    assert_eq!(run.steps.len(), 2);
    assert_eq!(run.steps[0].status, "succeeded");
    assert_eq!(run.steps[0].output.as_deref(), Some("Findings A"));
    assert_eq!(run.steps[1].prompt_rendered, "Findings A\n\nSummarise it");
    assert_eq!(
        run.steps[1].output.as_deref(),
        Some("Report for: Findings A\n\nSummarise it")
    );
    assert_eq!(
        run.steps[0].stats.as_ref().map(|s| s.model_calls),
        Some(1),
        "a step records what it spent"
    );
    assert!(
        run.result_json.is_none(),
        "a research run stores no result, as its steps are the result"
    );
}

#[tokio::test]
async fn a_failed_research_step_is_the_one_marked_failed_and_later_steps_stay_pending() {
    // Step one answers; after that the model is down for good, however often
    // the client tries again.
    let mut script = vec![Reply::Echo];
    script.extend(std::iter::repeat_n(Reply::Error, 20));
    let h = harness(script, 0).await;
    let job_id = research_job(
        &h.user,
        "Breaks",
        &[("One", false), ("Two", false), ("Three", false)],
    );

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "failed");
    assert!(run.error.is_some());
    let statuses: Vec<&str> = run.steps.iter().map(|s| s.status.as_str()).collect();
    assert_eq!(statuses, vec!["succeeded", "failed", "pending"]);
    assert!(run.steps[1].error.is_some());
    let asked_step_three = (0..h.llm.request_count()).any(|i| h.llm.prompt(i).ends_with("Three"));
    assert!(!asked_step_three, "step three never ran");
}

#[tokio::test]
async fn a_research_job_with_no_steps_does_not_start() {
    let h = harness(vec![], 0).await;
    let job_id = h.user.create_job(&job_input("Empty", "research")).unwrap();

    let err = h.runner.run_now(&h.scope(), job_id, "manual").unwrap_err();

    assert_eq!(err, "This job has no steps.");
    assert!(h.user.list_job_runs(job_id).unwrap().is_empty());
}

#[tokio::test]
async fn email_digest_keeps_only_listed_mail_and_shows_what_imap_said() {
    let pick = json!({ "items": [
        { "id": "acct|m1", "why": "A bill is due" },
        { "id": "acct|made-up", "why": "Not a real message" }
    ]});
    let h = harness(vec![Reply::Text(format!("```json\n{pick}\n```"))], 0).await;
    add_email_account(&h.db);
    let job_id = digest_job(
        &h.user,
        "email_digest",
        json!({ "accountIds": ["acct", "gone"], "rule": "bills", "hours": 12, "max": 5 }),
    );

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let prompts: Vec<&str> = run
        .steps
        .iter()
        .map(|s| s.prompt_authored.as_str())
        .collect();
    assert_eq!(prompts, vec!["Fetch", "Pick"]);
    let fetched = run.steps[0].output.as_deref().unwrap();
    assert!(fetched.contains("- Work: 2 unread"));
    assert!(fetched.contains("was removed in Settings → Integrations → Email"));

    assert!(h.llm.prompt(0).contains("Important means: bills"));
    assert!(h.llm.prompt(0).contains("1. id: acct|m1"));

    let result = result_of(&run);
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "the made-up id is dropped");
    assert_eq!(items[0]["id"], "acct|m1");
    assert_eq!(items[0]["why"], "A bill is due");
    assert_eq!(items[0]["source"]["subject"], "Invoice due");
    assert_eq!(items[0]["source"]["from"], "Ann <ann@example.com>");
    assert_eq!(items[0]["source"]["messageId"], "m1");

    let picked = run.steps[1].output.as_deref().unwrap();
    assert!(picked.contains("- Invoice due — A bill is due"));
    assert!(picked.contains("Ignored 1 id(s) the model made up."));
}

#[tokio::test]
async fn a_pick_that_cannot_be_read_is_asked_again_and_then_fails_the_run() {
    let h = harness(
        vec![
            Reply::Text("I think the first one matters.".into()),
            Reply::Text("Still no JSON, sorry.".into()),
        ],
        0,
    )
    .await;
    add_email_account(&h.db);
    let job_id = digest_job(&h.user, "email_digest", json!({ "accountIds": ["acct"] }));

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(
        run.status, "failed",
        "an unreadable pick is not an empty one"
    );
    assert_eq!(run.error.as_deref(), Some("The reply has no JSON object."));
    assert_eq!(run.steps[0].status, "succeeded");
    assert_eq!(run.steps[1].status, "failed");
    assert_eq!(h.llm.request_count(), 2);
    assert!(h
        .llm
        .prompt(1)
        .contains("Your last reply could not be used: The reply has no JSON object."));
    assert!(run.result_json.is_none());
}

#[tokio::test]
async fn an_email_digest_with_no_mail_asks_no_model() {
    let h = harness(vec![], 0).await;
    let job_id = digest_job(&h.user, "email_digest", json!({ "accountIds": [] }));

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "succeeded");
    assert_eq!(run.steps[0].output.as_deref(), Some("No accounts to read."));
    assert_eq!(
        run.steps[1].output.as_deref(),
        Some("No unread mail to pick from.")
    );
    assert_eq!(result_of(&run), json!({ "items": [] }));
    assert_eq!(h.llm.request_count(), 0);
}

#[tokio::test]
async fn news_digest_reads_feeds_through_the_web_service_and_shows_what_the_feed_said() {
    // An item's id is the first 16 hex characters of SHA-256 over its feed's
    // URL and its guid: the same from one fetch to the next, so the card can
    // tell which headlines are new.
    let id: String = Sha256::digest(format!("{FEED_URL}\ng-rust").as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    let pick = json!({ "items": [{ "id": id, "summary": "Rust ships 2.0" }] });
    let h = harness(vec![Reply::Text(pick.to_string())], 0).await;
    let job_id = digest_job(
        &h.user,
        "news_digest",
        json!({ "feeds": [FEED_URL, "https://down.example/rss"], "interests": "rust" }),
    );

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let fetched = run.steps[0].output.as_deref().unwrap();
    assert!(fetched.contains("- Example News: 2 items"));
    assert!(fetched.contains("- Skipped https://down.example/rss: HTTP 503"));

    let prompt = h.llm.prompt(0);
    assert!(prompt.starts_with("Here are 2 news items."));
    assert!(prompt.contains(&format!(
        "id: {id}\n   Rust 2.0 released (Example News)\n   Big & fast"
    )));
    assert!(prompt.contains("Which of them match these interests: rust"));

    let result = result_of(&run);
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], id.as_str());
    assert_eq!(items[0]["summary"], "Rust ships 2.0");
    assert_eq!(items[0]["source"]["title"], "Rust 2.0 released");
    assert_eq!(items[0]["source"]["link"], "https://news.example/rust");
    assert_eq!(items[0]["source"]["source"], "Example News");
    assert_eq!(items[0]["source"]["excerpt"], "Big & fast");
    assert_eq!(
        run.steps[1].output.as_deref(),
        Some("- Rust 2.0 released — Rust ships 2.0")
    );
}

#[tokio::test]
async fn the_runner_refuses_every_type_it_does_not_own() {
    let h = harness(vec![], 0).await;
    let job_id = h
        .user
        .create_job(&job_input("Not here", "no_such_type"))
        .unwrap();
    assert!(!h.runner.owns_job(&h.scope(), job_id));
    let err = h.runner.run_now(&h.scope(), job_id, "manual").unwrap_err();
    assert!(err.contains("no no_such_type job type"), "{err}");
    assert!(h.user.list_job_runs(job_id).unwrap().is_empty());
    for job_type in RUST_OWNED_JOB_TYPES {
        let job_id = h.user.create_job(&job_input("Here", job_type)).unwrap();
        assert!(h.runner.owns_job(&h.scope(), job_id));
    }
    assert!(!h.runner.owns_job(&h.scope(), 9_999), "a job that is gone");
    assert_eq!(h.llm.request_count(), 0);
}

#[tokio::test]
async fn a_run_announces_queued_running_and_how_it_ended() {
    let h = harness(vec![], 0).await;
    let mut events = h.core.events.subscribe();
    let job_id = research_job(&h.user, "Events", &[("One", false)]);

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    wait_for_run(&h.user, run_id).await;

    let mut statuses = Vec::new();
    while let Some(ev) = events.try_recv() {
        if let CoreEvent::JobProgress {
            run_id: id, status, ..
        } = ev.event
        {
            if id == run_id && statuses.last() != Some(&status) {
                statuses.push(status);
            }
        }
    }
    assert_eq!(statuses, vec!["queued", "running", "succeeded"]);
    assert!(h.runner.list_active(None).is_empty());
}

#[tokio::test]
async fn a_users_run_is_theirs_to_see_and_cancel_and_says_whose_it_is() {
    let h = harness(vec![], 500).await;
    let ann = h.core.scopes.get(Some("ann")).unwrap();
    let mut events = h.core.events.subscribe();
    let job_id = research_job(&ann.db, "Ann's", &[("One", false)]);

    let run_id = h.runner.run_now(&ann, job_id, "manual").unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(h.runner.list_active(Some("ann")).len(), 1);
    assert!(
        h.runner.list_active(None).is_empty(),
        "not the instance's own"
    );
    assert!(!h.runner.cancel_run(None, run_id), "someone else's run");
    assert!(h.runner.cancel_run(Some("ann"), run_id));
    assert_eq!(wait_for_run(&ann.db, run_id).await.status, "cancelled");

    let mut whose = Vec::new();
    while let Some(ev) = events.try_recv() {
        if matches!(ev.event, CoreEvent::JobProgress { run_id: id, .. } if id == run_id) {
            whose.push(ev.user_id);
        }
    }
    assert!(whose.len() >= 3, "queued, running and cancelled: {whose:?}");
    assert!(whose.iter().all(|u| u.as_deref() == Some("ann")));
}

/// Removing a user stops their runs, and only theirs.
#[tokio::test]
async fn stopping_a_user_cancels_their_runs_and_no_one_elses() {
    let h = harness(vec![], 500).await;
    let ann = h.core.scopes.get(Some("ann")).unwrap();
    let bob = h.core.scopes.get(Some("bob")).unwrap();
    let anns = research_job(&ann.db, "Ann's", &[("One", false)]);
    let bobs = research_job(&bob.db, "Bob's", &[("One", false)]);
    let ann_run = h.runner.run_now(&ann, anns, "manual").unwrap();
    let bob_run = h.runner.run_now(&bob, bobs, "manual").unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;

    assert_eq!(h.runner.stop_user("ann"), 1);
    assert_eq!(wait_for_run(&ann.db, ann_run).await.status, "cancelled");
    assert_eq!(h.runner.list_active(Some("bob")).len(), 1, "Bob's goes on");
    assert_eq!(wait_for_run(&bob.db, bob_run).await.status, "succeeded");
    assert_eq!(h.runner.stop_user("ann"), 0);
}

/// Jobs → One run at a time holds each person to one run at a time; one
/// person's run never waits for another's.
#[tokio::test]
async fn one_at_a_time_is_each_users_own() {
    let h = harness(vec![], 300).await;
    put_section_value(
        &h.core.db,
        SettingsSection::Ui,
        &serde_json::json!({ "jobsOneAtATime": true }),
    )
    .unwrap();
    let ann = h.core.scopes.get(Some("ann")).unwrap();
    let bob = h.core.scopes.get(Some("bob")).unwrap();
    let first = research_job(&ann.db, "First", &[("One", false)]);
    let second = research_job(&ann.db, "Second", &[("Two", false)]);
    let bobs = research_job(&bob.db, "Bob's", &[("Three", false)]);
    h.runner.run_now(&ann, first, "manual").unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    h.runner.run_now(&ann, second, "manual").unwrap();
    h.runner.run_now(&bob, bobs, "manual").unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;

    let status = |user| -> Vec<String> {
        h.runner
            .list_active(Some(user))
            .into_iter()
            .map(|r| r.status)
            .collect()
    };
    assert_eq!(status("ann"), ["running", "queued"]);
    assert_eq!(status("bob"), ["running"]);
}

#[tokio::test]
async fn cancelling_a_run_marks_it_and_its_step_cancelled() {
    let h = harness(vec![], 500).await;
    let job_id = research_job(&h.user, "Slow", &[("One", false)]);

    let run_id = h.runner.run_now(&h.scope(), job_id, "manual").unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(h.runner.list_active(None)[0].status, "running");
    assert!(h.runner.cancel_run(None, run_id));
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "cancelled");
    assert_eq!(run.steps[0].status, "cancelled");
    assert!(!h.runner.cancel_run(None, run_id), "it is no longer active");
}

#[tokio::test]
async fn one_at_a_time_never_overlaps_and_a_manual_run_jumps_a_scheduled_one() {
    let h = harness(vec![], 80).await;
    h.runner.set_serialize_all(true);
    let first = research_job(&h.user, "First", &[("One", false)]);
    let scheduled_job = research_job(&h.user, "Scheduled", &[("Two", false)]);
    let manual = research_job(&h.user, "Manual", &[("Three", false)]);

    let r1 = h.runner.run_now(&h.scope(), first, "manual").unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let r2 = h
        .runner
        .run_now(&h.scope(), scheduled_job, "scheduled")
        .unwrap();
    let r3 = h.runner.run_now(&h.scope(), manual, "manual").unwrap();
    let queued: Vec<(i64, String, String)> = h
        .runner
        .list_active(None)
        .into_iter()
        .map(|r| (r.run_id, r.status, r.trigger))
        .collect();
    assert_eq!(
        queued,
        vec![
            (r1, "running".to_string(), "manual".to_string()),
            (r2, "queued".to_string(), "scheduled".to_string()),
            (r3, "queued".to_string(), "manual".to_string()),
        ]
    );

    let (run2, run3) = tokio::join!(wait_for_run(&h.user, r2), wait_for_run(&h.user, r3));
    wait_for_run(&h.user, r1).await;

    assert_eq!(h.llm.max_concurrent.load(Ordering::SeqCst), 1);
    assert!(
        run3.started_at.unwrap() <= run2.started_at.unwrap(),
        "the run started by hand goes ahead of the scheduled one"
    );
}

fn status_of(h: &Harness, run_id: i64) -> String {
    h.user.get_job_run(run_id).unwrap().status
}

/// A second run of a busy job waits for the first; a run of another job doesn't
/// wait behind it.
#[tokio::test]
async fn a_blocked_run_does_not_hold_back_another_job() {
    let h = harness(vec![], 800).await;
    let busy = research_job(&h.user, "Busy", &[("One", false)]);
    let other = research_job(&h.user, "Other", &[("Two", false)]);

    let first = h.runner.run_now(&h.scope(), busy, "scheduled").unwrap();
    wait_until("the first run starts", || status_of(&h, first) == "running").await;
    let again = h.runner.run_now(&h.scope(), busy, "manual").unwrap();
    let beside = h.runner.run_now(&h.scope(), other, "scheduled").unwrap();
    wait_until("the other job starts", || {
        status_of(&h, beside) == "running"
    })
    .await;

    assert_eq!(status_of(&h, first), "running");
    assert_eq!(status_of(&h, again), "queued");
    for run in [first, again, beside] {
        assert_eq!(wait_for_run(&h.user, run).await.status, "succeeded");
    }
}

/// Someone who never answers, and how often they were asked.
#[derive(Default)]
struct SilentUser(AtomicUsize);

#[async_trait]
impl InteractionDelegate for SilentUser {
    async fn ask_user(
        &self,
        _req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        cancel.cancelled().await;
        Err("cancelled".into())
    }

    async fn request_approval(
        &self,
        _req: ApprovalRequest,
        _cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }
}

#[tokio::test]
async fn a_second_interview_waits_for_the_first_and_then_starts() {
    let question = json!({ "question": "Which shape?", "options": ["CLI", "GUI"] });
    let ask = Reply::ToolCall("ask_user_question", question.to_string());
    let h = harness_with(vec![], ask, 0, |_| {}).await;
    let user = Arc::new(SilentUser::default());
    let asked = || user.0.load(Ordering::SeqCst);
    let plan = |name: &str| {
        let dir = h.workspace(name);
        let config = json!({ "plan_output_dir": "plan", "web_research": false });
        let job = make_job(&h.user, "guided_planning", Some(&dir), Some(config), &[]);
        h.runner
            .run_now_with_delegate(&h.scope(), job, "manual", user.clone())
            .unwrap()
    };
    let first = plan("one");
    wait_until("the first interview asks", || asked() == 1).await;
    let second = plan("two");
    // A run that asks nothing starts beside the interview, past the queued one.
    let research = research_job(&h.user, "Quiet", &[("One", false)]);
    let quiet = h.runner.run_now(&h.scope(), research, "scheduled").unwrap();
    wait_until("the research starts", || status_of(&h, quiet) != "queued").await;
    assert_eq!((status_of(&h, second).as_str(), asked()), ("queued", 1));

    assert!(h.runner.cancel_run(None, first));
    wait_until("the second interview asks", || asked() == 2).await;
    assert_eq!(wait_for_run(&h.user, first).await.status, "cancelled");
    assert!(h.runner.cancel_run(None, second));
    wait_for_run(&h.user, second).await;
}

/// A mailbox whose code panics.
struct PanickingInbox;

#[async_trait]
impl EmailService for PanickingInbox {
    async fn list_recent(
        &self,
        _account: Value,
        _hours: Option<u32>,
        _max_results: Option<u32>,
        _unseen_only: bool,
        _folder: Option<String>,
    ) -> Result<Vec<EmailListingSummary>, String> {
        panic!("byte index 3 is not a char boundary");
    }

    async fn read_message(&self, _account: Value, _message_id: &str) -> Result<String, String> {
        Err("not used".into())
    }
}

#[tokio::test]
async fn a_run_whose_pipeline_panics_fails_and_its_job_can_run_again() {
    let h = harness_with(vec![], Reply::Echo, 0, |config| {
        config.email = Some(Arc::new(PanickingInbox));
    })
    .await;
    add_email_account(&h.db);
    let job = digest_job(&h.user, "email_digest", json!({ "accountIds": ["acct"] }));

    for _ in 0..2 {
        let run = common::run_job(&h, job).await;
        assert_eq!(run.status, "failed");
        let error = run.error.unwrap();
        assert!(error.contains("internal error") && error.contains("byte index 3"));
        assert_eq!(run.steps[0].status, "failed");
    }
    assert!(!h.runner.is_busy(&h.scope(), job));
}

#[tokio::test]
async fn two_runs_of_one_job_wait_for_each_other_but_other_jobs_do_not() {
    let h = harness(vec![], 80).await;
    let job = research_job(&h.user, "Same", &[("One", false)]);
    let other = research_job(&h.user, "Other", &[("Two", false)]);

    let a = h.runner.run_now(&h.scope(), job, "manual").unwrap();
    let b = h.runner.run_now(&h.scope(), job, "manual").unwrap();
    let c = h.runner.run_now(&h.scope(), other, "manual").unwrap();
    let (ra, rb, _) = tokio::join!(
        wait_for_run(&h.user, a),
        wait_for_run(&h.user, b),
        wait_for_run(&h.user, c)
    );

    assert!(rb.started_at.unwrap() >= ra.finished_at.unwrap());
    assert_eq!(h.llm.max_concurrent.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_scheduler_runs_due_jobs_it_owns_and_leaves_the_rest_for_the_window() {
    let h = harness(vec![], 0).await;
    let scheduler = JobScheduler::new(h.core.clone(), h.runner.clone());
    let interval = research_job(&h.user, "Interval", &[("One", false)]);
    h.user
        .update_job(
            interval,
            &scheduled(
                job_input("Interval", "research"),
                "interval",
                Some(r#"{"minutes":30}"#),
                1_000,
            ),
        )
        .unwrap();
    let hourly = research_job(&h.user, "Hourly", &[("Two", false)]);
    h.user
        .update_job(
            hourly,
            &scheduled(job_input("Hourly", "research"), "hourly", None, 1_000),
        )
        .unwrap();
    // Every real type runs in the core now; one it doesn't know is the window's.
    let window_owned = h
        .user
        .create_job(&scheduled(
            job_input("Window only", "window_only_test"),
            "interval",
            Some(r#"{"minutes":30}"#),
            1_000,
        ))
        .unwrap();
    let not_due = research_job(&h.user, "Later", &[("Three", false)]);
    h.user
        .update_job(
            not_due,
            &scheduled(
                job_input("Later", "research"),
                "hourly",
                None,
                9_000_000_000_000,
            ),
        )
        .unwrap();

    let now = 1_800_000_000_000;
    assert_eq!(scheduler.tick_at(now), 2);

    for job_id in [interval, hourly] {
        let runs = h.user.list_job_runs(job_id).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].trigger, "scheduled");
        assert_eq!(wait_for_run(&h.user, runs[0].id).await.status, "succeeded");
    }
    let next_interval = h.user.get_job(interval).unwrap().next_due_at.unwrap();
    assert!(next_interval > now && next_interval <= now + 30 * 60_000);
    assert_eq!(
        h.user.get_job(hourly).unwrap().next_due_at,
        Some((now / 3_600_000 + 1) * 3_600_000),
        "an hourly job stays scheduled"
    );
    // The window's scheduler owns this one: untouched, and not run.
    assert_eq!(
        h.user.get_job(window_owned).unwrap().next_due_at,
        Some(1_000)
    );
    assert!(h.user.list_job_runs(window_owned).unwrap().is_empty());
    assert!(h.user.list_job_runs(not_due).unwrap().is_empty());

    assert_eq!(scheduler.tick_at(now + 1), 0, "nothing is due twice");
}

/// One research job on a Qwen-family model with a 256K window, with
/// `model_advanced` as given; the body of the request its turn sent.
async fn request_of_a_job_with(model_advanced: Option<Value>, settings: Option<Value>) -> Value {
    use haruspex_core::inference::SamplingFamily;
    let h = harness(vec![], 0).await;
    let mut descriptor = h.descriptor.clone();
    descriptor.context_size = 262_144;
    descriptor.sampling_family = Some(SamplingFamily::Qwen35);
    h.runner.set_test_descriptor(Some(descriptor));
    if let Some(settings) = settings {
        put_section_value(&h.db, SettingsSection::Inference, &settings).unwrap();
    }
    let job = research_job(&h.user, "Sampled", &[("One", false)]);
    let mut input = job_input("Sampled", "research");
    input.model_advanced = model_advanced.map(|v| v.to_string());
    h.user.update_job(job, &input).unwrap();
    let run_id = h.runner.run_now(&h.scope(), job, "manual").unwrap();
    assert_eq!(wait_for_run(&h.user, run_id).await.status, "succeeded");
    h.llm.request(0)
}

#[tokio::test]
async fn a_job_turn_samples_as_its_job_says() {
    // The profile, when the job says nothing: the family's tuned values.
    let profile = request_of_a_job_with(None, None).await;
    assert_eq!(profile["top_k"], json!(20));
    assert!(profile["temperature"].is_number());

    // The server's own values: nothing is sent, not even a null.
    let server =
        request_of_a_job_with(Some(json!({ "sampling": { "source": "server" } })), None).await;
    for key in ["temperature", "top_p", "top_k", "min_p", "presence_penalty"] {
        assert!(server.get(key).is_none(), "{key} was sent");
    }

    // The job's own values, and only the ones it set.
    let custom = request_of_a_job_with(
        Some(json!({
            "sampling": { "source": "custom", "params": { "temperature": 0.2, "top_k": 5 } }
        })),
        None,
    )
    .await;
    assert_eq!(custom["temperature"], json!(0.2));
    assert_eq!(custom["top_k"], json!(5));
    for key in ["top_p", "min_p", "presence_penalty"] {
        assert!(custom.get(key).is_none(), "{key} was filled in");
    }
}

#[tokio::test]
async fn a_job_turns_response_cap_grows_with_the_models_window() {
    // An eighth of a 256K window, over the 8K default.
    let scaled = request_of_a_job_with(None, None).await;
    assert_eq!(scaled["max_tokens"], json!(32_768));
    // A larger setting stands.
    let set = request_of_a_job_with(None, Some(json!({ "maxResponseTokens": 50_000 }))).await;
    assert_eq!(set["max_tokens"], json!(50_000));
}

/// `jobs_scheduler_sync` over HTTP holds only the runner. Waking the
/// scheduler through it runs a job made due since the last tick, long before
/// the next one.
#[tokio::test]
async fn a_schedule_sync_through_the_runner_wakes_the_scheduler() {
    let h = harness(vec![], 0).await;
    let scheduler = Arc::new(JobScheduler::new(h.core.clone(), h.runner.clone()));
    scheduler.start();
    // Let the first tick find nothing.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let job = research_job(&h.user, "Edited", &[("One", false)]);
    h.user
        .update_job(
            job,
            &scheduled(job_input("Edited", "research"), "hourly", None, 1_000),
        )
        .unwrap();
    assert!(h.user.list_job_runs(job).unwrap().is_empty());

    h.runner.sync_schedule();
    let mut runs = Vec::new();
    for _ in 0..250 {
        runs = h.user.list_job_runs(job).unwrap();
        if !runs.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    scheduler.stop();
    assert_eq!(runs.len(), 1, "the sync did not wake the scheduler");
    assert_eq!(runs[0].trigger, "scheduled");
    assert_eq!(wait_for_run(&h.user, runs[0].id).await.status, "succeeded");
}

#[tokio::test]
async fn lean_mode_pauses_every_type_but_research() {
    let h = harness(vec![], 0).await;
    let scheduler = JobScheduler::new(h.core.clone(), h.runner.clone());
    put_section_value(&h.db, SettingsSection::Ui, &json!({ "leanMode": true })).unwrap();
    let research = research_job(&h.user, "Research", &[("One", false)]);
    h.user
        .update_job(
            research,
            &scheduled(job_input("Research", "research"), "hourly", None, 1_000),
        )
        .unwrap();
    let news = h
        .user
        .create_job(&scheduled(
            job_input("News", "news_digest"),
            "hourly",
            None,
            1_000,
        ))
        .unwrap();

    assert_eq!(scheduler.tick_at(1_800_000_000_000), 1);

    assert_eq!(h.user.list_job_runs(research).unwrap().len(), 1);
    assert!(h.user.list_job_runs(news).unwrap().is_empty());
    assert!(
        h.user.get_job(news).unwrap().next_due_at.unwrap() > 1_000,
        "a skipped run still moves the job's due time on"
    );
    assert_eq!(
        h.runner.run_now(&h.scope(), news, "manual").unwrap_err(),
        "Lean mode pauses this job type."
    );
    let run_id = h.user.list_job_runs(research).unwrap()[0].id;
    wait_for_run(&h.user, run_id).await;
}

#[tokio::test]
async fn with_the_home_tab_off_only_a_cards_own_job_is_skipped() {
    let h = harness(vec![], 0).await;
    let scheduler = JobScheduler::new(h.core.clone(), h.runner.clone());
    put_section_value(&h.db, SettingsSection::Ui, &json!({ "homeTab": false })).unwrap();
    let news_job = |name: &str| {
        h.user
            .create_job(&scheduled(
                job_input(name, "news_digest"),
                "hourly",
                None,
                1_000,
            ))
            .unwrap()
    };
    let card_made = news_job("Made by a card");
    let card_given = news_job("Given to a card");
    let pinned = news_job("Pinned");
    let no_card = news_job("No card");
    h.user
        .create_home_card("c1", "news", Some(card_made), "normal", "{}")
        .unwrap();
    h.user
        .create_home_card(
            "c2",
            "news",
            Some(card_given),
            "normal",
            r#"{"existingJob":true}"#,
        )
        .unwrap();
    h.user
        .create_home_card("c3", "pinned_job", Some(pinned), "normal", "{}")
        .unwrap();

    assert_eq!(scheduler.tick_at(1_800_000_000_000), 3);

    assert!(h.user.list_job_runs(card_made).unwrap().is_empty());
    for job_id in [card_given, pinned, no_card] {
        let runs = h.user.list_job_runs(job_id).unwrap();
        assert_eq!(runs.len(), 1);
        wait_for_run(&h.user, runs[0].id).await;
    }
    // Run now still runs a paused card's job.
    let run_id = h.runner.run_now(&h.scope(), card_made, "manual").unwrap();
    wait_for_run(&h.user, run_id).await;
}
