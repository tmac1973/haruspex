//! Research by email in `haruspex-core`, end to end against a scripted model
//! and a scripted mailbox: what it claims, what it leaves alone, what it
//! sends, and how a run cut off anywhere is picked up by the next.

mod common;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};

use haruspex_core::db::{EmailRequestPatch, EmailRequestRow, InstanceDb, NewEmailRequest, UserDb};
use haruspex_core::settings::{put_section_value, SettingsSection};
use haruspex_core::tools::native::email::{
    EmailListingSummary, EmailReplyRequest, EmailRequestCandidate, EmailService,
};

use common::{harness_with, job_input, result_of, run_job, wait_until, Harness, Reply};

const PHRASE: &str = "[ask]";
const HOUR_MS: i64 = 60 * 60 * 1000;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// What a move did, or that it failed.
#[derive(Clone, Copy)]
enum MoveResult {
    Moved,
    Gone,
    Fails,
}

/// A mailbox the test sets up and then inspects.
#[derive(Default)]
struct Mailbox {
    /// What the Inbox scan returns.
    candidates: Mutex<Vec<EmailRequestCandidate>>,
    /// Message-IDs with a copy in Sent.
    sent_copies: Mutex<HashSet<String>>,
    /// Body text by handle.
    bodies: Mutex<HashMap<String, String>>,
    /// What a move of each handle does; `Moved` when not set.
    move_results: Mutex<HashMap<String, MoveResult>>,
    /// Reply Message-IDs that have arrived.
    arrived: Mutex<HashSet<String>>,
    /// Sends that fail before one goes through.
    failing_sends: Mutex<u32>,
    /// Every call, in order: `scan`, `sent_has m1`, `body h1`, `move h1 haruspex`, `reply <id>`.
    calls: Mutex<Vec<String>>,
    /// Every reply sent.
    replies: Mutex<Vec<EmailReplyRequest>>,
}

impl Mailbox {
    fn log(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn replies(&self) -> Vec<EmailReplyRequest> {
        self.replies.lock().unwrap().clone()
    }

    /// Put a request in the Inbox, with a copy in Sent.
    fn deliver(&self, message_id: &str, subject: &str, body: &str) -> EmailRequestCandidate {
        let candidate = self.deliver_untrusted(message_id, subject, body);
        self.sent_copies
            .lock()
            .unwrap()
            .insert(message_id.to_string());
        candidate
    }

    /// Put a request in the Inbox that Sent has no copy of.
    fn deliver_untrusted(
        &self,
        message_id: &str,
        subject: &str,
        body: &str,
    ) -> EmailRequestCandidate {
        let handle = format!("h-{message_id}");
        let candidate = EmailRequestCandidate {
            handle: handle.clone(),
            message_id: message_id.to_string(),
            subject: subject.to_string(),
            from_address: "tim@example.com".into(),
            internal_date_ms: now_ms(),
            in_reply_to: None,
            references: Vec::new(),
            auth: None,
        };
        self.candidates.lock().unwrap().push(candidate.clone());
        self.bodies.lock().unwrap().insert(handle, body.to_string());
        candidate
    }
}

#[async_trait]
impl EmailService for Mailbox {
    async fn list_recent(
        &self,
        _account: Value,
        _hours: Option<u32>,
        _max_results: Option<u32>,
        _unseen_only: bool,
        _folder: Option<String>,
    ) -> Result<Vec<EmailListingSummary>, String> {
        Err("not used".into())
    }

    async fn read_message(&self, _account: Value, _message_id: &str) -> Result<String, String> {
        Err("not used".into())
    }

    async fn request_scan(
        &self,
        _account: Value,
        phrase: &str,
        _since_ms: i64,
    ) -> Result<Vec<EmailRequestCandidate>, String> {
        assert_eq!(phrase, PHRASE);
        self.log("scan".into());
        Ok(self.candidates.lock().unwrap().clone())
    }

    async fn request_sent_has(
        &self,
        _account: Value,
        message_id: &str,
        _phrase: &str,
    ) -> Result<bool, String> {
        self.log(format!("sent_has {message_id}"));
        Ok(self.sent_copies.lock().unwrap().contains(message_id))
    }

    async fn request_move(
        &self,
        _account: Value,
        handle: &str,
        ignored: bool,
    ) -> Result<bool, String> {
        let folder = if ignored { "ignored" } else { "haruspex" };
        self.log(format!("move {handle} {folder}"));
        let result = self
            .move_results
            .lock()
            .unwrap()
            .get(handle)
            .copied()
            .unwrap_or(MoveResult::Moved);
        match result {
            MoveResult::Moved => Ok(true),
            MoveResult::Gone => Ok(false),
            MoveResult::Fails => Err("IMAP said no".into()),
        }
    }

    async fn request_reply(&self, account: Value, reply: EmailReplyRequest) -> Result<(), String> {
        assert_eq!(account["id"], "acct");
        self.log(format!("reply {}", reply.reply_message_id));
        let mut failing = self.failing_sends.lock().unwrap();
        if *failing > 0 {
            *failing -= 1;
            return Err("SMTP said no".into());
        }
        self.replies.lock().unwrap().push(reply);
        Ok(())
    }

    async fn request_body(&self, _account: Value, handle: &str) -> Result<String, String> {
        self.log(format!("body {handle}"));
        self.bodies
            .lock()
            .unwrap()
            .get(handle)
            .cloned()
            .ok_or_else(|| "no such message".to_string())
    }

    async fn request_reply_seen(
        &self,
        _account: Value,
        reply_message_id: &str,
    ) -> Result<bool, String> {
        self.log(format!("reply_seen {reply_message_id}"));
        Ok(self.arrived.lock().unwrap().contains(reply_message_id))
    }
}

struct Fixture {
    h: Harness,
    mail: Arc<Mailbox>,
    job_id: i64,
}

fn account(send_enabled: bool) -> Value {
    json!({
        "id": "acct",
        "label": "Work",
        "emailAddress": "tim@example.com",
        "enabled": true,
        "sendEnabled": send_enabled
    })
}

fn save_accounts(db: &InstanceDb, accounts: Value) {
    put_section_value(
        db,
        SettingsSection::Integrations,
        &json!({ "integrations": { "email": { "accounts": accounts } } }),
    )
    .unwrap();
}

fn make_job(db: &UserDb, config: Value) -> i64 {
    let mut input = job_input("Ask by email", "email_research");
    input.type_config = Some(config.to_string());
    db.create_job(&input).unwrap()
}

/// The answer the model gives every request, unless a test says otherwise.
fn the_answer() -> Reply {
    Reply::Text("It is 42.\n\n## Sources\n[1] Guide — https://guide.example".into())
}

/// A job on the Work account, and a model that gives `reply` to every request.
async fn fixture_with(reply: Reply, config: Value) -> Fixture {
    let mail = Arc::new(Mailbox::default());
    let service = mail.clone();
    let h = harness_with(Vec::new(), reply, 0, move |cfg| {
        cfg.email = Some(service);
    })
    .await;
    save_accounts(&h.db, json!([account(true)]));
    let job_id = make_job(&h.user, config);
    Fixture { h, mail, job_id }
}

async fn fixture() -> Fixture {
    fixture_with(
        the_answer(),
        json!({ "accountId": "acct", "phrase": PHRASE }),
    )
    .await
}

impl Fixture {
    /// Make a row look as if it was first seen `age_ms` ago. The database has
    /// no call for this, so it goes in through a connection of the test's own.
    fn first_seen_ago(&self, id: i64, age_ms: i64) {
        let conn = rusqlite::Connection::open(self.h.dir.path().join("jobs.db")).unwrap();
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        conn.execute(
            "UPDATE email_requests SET first_seen_at = ?1 WHERE id = ?2",
            rusqlite::params![now_ms() - age_ms, id],
        )
        .unwrap();
    }

    fn row(&self, message_id: &str) -> EmailRequestRow {
        self.h
            .user
            .email_request_get(self.job_id, message_id)
            .unwrap()
            .unwrap_or_else(|| panic!("no row for {message_id}"))
    }

    /// Record a request as an earlier run left it.
    fn leave_row(&self, message_id: &str, state: &str, patch: EmailRequestPatch) -> i64 {
        self.h
            .user
            .email_request_insert(&NewEmailRequest {
                job_id: self.job_id,
                message_id: message_id.into(),
                thread_id: message_id.into(),
                references: Vec::new(),
                subject: format!("{PHRASE} {message_id}"),
                state: "waiting_sent".into(),
                reason: None,
                auth: None,
                run_id: None,
            })
            .unwrap();
        let id = self.row(message_id).id;
        self.h
            .user
            .email_request_update(
                id,
                &EmailRequestPatch {
                    state: Some(state.into()),
                    ..patch
                },
            )
            .unwrap();
        id
    }
}

#[tokio::test]
async fn a_trusted_request_is_claimed_moved_before_research_and_answered() {
    let f = fixture().await;
    f.mail.deliver(
        "m1@x",
        "[ask] Meaning of life",
        "What is the meaning of life?\n\n-- \nTim",
    );

    let run = run_job(&f.h, f.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    // The move comes before any model call, and the reply after it.
    let calls = f.mail.calls();
    assert_eq!(
        calls[..4],
        [
            "scan",
            "sent_has m1@x",
            "body h-m1@x",
            "move h-m1@x haruspex"
        ]
    );
    assert!(calls[4].starts_with("reply "));
    // The model was asked the question alone: no signature, no phrase.
    assert_eq!(f.h.llm.prompt(0), "What is the meaning of life?");
    assert!(f.h.llm.system_prompt(0).contains("arrived by email"));

    let replies = f.mail.replies();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].request_message_id, "m1@x");
    assert_eq!(replies[0].subject, "[ask] Meaning of life");
    assert!(replies[0].text.contains("It is 42."));
    assert!(replies[0].html.contains("It is 42."));
    assert!(replies[0].reply_message_id.ends_with("@example.com"));

    let row = f.row("m1@x");
    assert_eq!(row.state, "answered");
    assert_eq!(
        row.question.as_deref(),
        Some("What is the meaning of life?")
    );
    assert_eq!(row.attempts, 1);
    assert_eq!(row.send_attempts, 1);

    assert_eq!(
        result_of(&run),
        json!({
            "items": [{ "id": row.id.to_string(), "subject": "Meaning of life" }],
            "answered": 1, "failed": 0, "ignored": 0, "waiting": 0
        })
    );
    assert_eq!(run.steps[0].prompt_rendered, "Check");
    assert_eq!(
        run.steps[0].output.as_deref(),
        Some("1 message(s) with the phrase in the Inbox.\n- Picked up \"Meaning of life\".")
    );
    assert_eq!(
        run.steps[1].output.as_deref(),
        Some("- Meaning of life: answered.")
    );
}

#[tokio::test]
async fn the_research_turn_is_offered_only_the_web_tools() {
    let f = fixture().await;
    f.mail.deliver("m1@x", "[ask] q", "A question");
    run_job(&f.h, f.job_id).await;
    let offered = f.h.llm.tool_names(0);
    for name in &offered {
        assert!(
            [
                "web_search",
                "fetch_url",
                "research_url",
                "haruspex_docs",
                "recall_result"
            ]
            .contains(&name.as_str()),
            "offered {name}"
        );
    }
    assert!(offered.iter().any(|n| n == "web_search"));
}

#[tokio::test]
async fn it_refuses_to_run_with_a_working_directory_before_reading_any_mail() {
    let f = fixture().await;
    let mut input = job_input("With a folder", "email_research");
    input.type_config = Some(json!({ "accountId": "acct", "phrase": PHRASE }).to_string());
    input.working_dir = f.h.workspace("proj").to_string_lossy().into_owned();
    let job_id = f.h.user.create_job(&input).unwrap();

    let run = run_job(&f.h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("A Research by email job has no working directory. Clear it in the editor.")
    );
    assert!(f.mail.calls().is_empty());
}

#[tokio::test]
async fn it_refuses_to_run_beside_an_older_job_on_the_same_account() {
    let f = fixture().await;
    let second = make_job(
        &f.h.user,
        json!({ "accountId": "acct", "phrase": "[other]" }),
    );

    let run = run_job(&f.h, second).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error,
        Some(format!(
            "Job {} already reads Work; an account can have only one Research by email job.",
            f.job_id
        ))
    );
    assert!(f.mail.calls().is_empty());
    // The older job is not stopped by the newer one.
    assert_eq!(run_job(&f.h, f.job_id).await.status, "succeeded");
}

#[tokio::test]
async fn it_says_why_the_account_cannot_be_used() {
    let f = fixture().await;
    save_accounts(&f.h.db, json!([account(false)]));
    assert_eq!(
        run_job(&f.h, f.job_id).await.error.as_deref(),
        Some("Allow sending is off for Work — Settings → Integrations → Email.")
    );
    save_accounts(&f.h.db, json!([]));
    assert_eq!(
        run_job(&f.h, f.job_id).await.error.as_deref(),
        Some("The email account was removed — Settings → Integrations → Email.")
    );
    let no_phrase = make_job(&f.h.user, json!({ "accountId": "other", "phrase": " " }));
    assert_eq!(
        run_job(&f.h, no_phrase).await.error.as_deref(),
        Some("This job has no trigger phrase.")
    );
}

#[tokio::test]
async fn a_request_waits_for_its_sent_copy_then_is_ignored_and_moved_to_ignored() {
    let f = fixture().await;
    f.mail
        .deliver_untrusted("m1@x", "[ask] spoofed?", "Do a thing");

    let run = run_job(&f.h, f.job_id).await;
    assert_eq!(f.row("m1@x").state, "waiting_sent");
    assert_eq!(result_of(&run)["waiting"], 1);
    assert_eq!(f.h.llm.request_count(), 0);
    assert!(run.steps[0]
        .output
        .as_deref()
        .unwrap()
        .ends_with("1 waiting for a copy in Sent."));

    // An hour on, with still no copy in Sent.
    f.first_seen_ago(f.row("m1@x").id, HOUR_MS + 1000);
    let run = run_job(&f.h, f.job_id).await;
    let row = f.row("m1@x");
    assert_eq!(
        (row.state.as_str(), row.reason.as_deref()),
        ("ignored", Some("no_sent_copy"))
    );
    assert!(f.mail.calls().contains(&"move h-m1@x ignored".to_string()));
    assert_eq!(result_of(&run)["ignored"], 1);
    assert_eq!(f.h.llm.request_count(), 0);
    assert!(f.mail.replies().is_empty());
}

#[tokio::test]
async fn a_sent_copy_found_after_the_hour_still_gets_an_answer() {
    let f = fixture().await;
    f.mail.deliver_untrusted("m1@x", "[ask] late", "A question");
    run_job(&f.h, f.job_id).await;
    assert_eq!(f.row("m1@x").state, "waiting_sent");

    // The computer slept; meanwhile the phone saved its copy.
    f.mail.sent_copies.lock().unwrap().insert("m1@x".into());
    f.first_seen_ago(f.row("m1@x").id, 2 * HOUR_MS);
    let run = run_job(&f.h, f.job_id).await;

    assert_eq!(f.row("m1@x").state, "answered");
    assert_eq!(result_of(&run)["ignored"], 0);
    assert_eq!(f.mail.replies().len(), 1);
}

#[tokio::test]
async fn an_answer_with_a_deep_heading_is_sent() {
    let f = fixture_with(
        Reply::Text("##### Notes\n#1 pick: blue\n\n## Sources\n[1] A — https://a.example".into()),
        json!({ "accountId": "acct", "phrase": PHRASE }),
    )
    .await;
    f.mail.deliver("m1@x", "[ask] colours", "Which?");

    let run = run_job(&f.h, f.job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(f.mail.replies()[0].html.contains("#1 pick: blue"));
}

#[tokio::test]
async fn a_waiting_row_over_an_hour_old_that_the_scan_no_longer_returns_is_ignored() {
    let f = fixture().await;
    let id = f.leave_row("gone@x", "waiting_sent", EmailRequestPatch::default());
    f.first_seen_ago(id, HOUR_MS + 1000);

    let run = run_job(&f.h, f.job_id).await;

    let row = f.row("gone@x");
    assert_eq!(
        (row.state.as_str(), row.reason.as_deref()),
        ("ignored", Some("no_sent_copy"))
    );
    assert_eq!(result_of(&run)["ignored"], 1);
}

#[tokio::test]
async fn with_a_daily_limit_of_one_it_claims_one_request_and_ignores_the_next() {
    let f = fixture_with(
        the_answer(),
        json!({ "accountId": "acct", "phrase": PHRASE, "dailyLimit": 1 }),
    )
    .await;
    f.mail.deliver("m1@x", "[ask] first", "One");
    // Requests are taken oldest first.
    let mut second = f.mail.deliver("m2@x", "[ask] second", "Two");
    second.internal_date_ms += 1000;
    f.mail.candidates.lock().unwrap()[1] = second;

    let run = run_job(&f.h, f.job_id).await;

    assert_eq!(f.row("m1@x").state, "answered");
    let second = f.row("m2@x");
    assert_eq!(
        (second.state.as_str(), second.reason.as_deref()),
        ("ignored", Some("daily_limit"))
    );
    assert!(run.steps[0]
        .output
        .as_deref()
        .unwrap()
        .contains("- Ignored \"second\": daily limit."));
    assert_eq!(f.mail.replies().len(), 1);
    assert_eq!(f.h.llm.request_count(), 1);
}

#[tokio::test]
async fn it_skips_its_own_reply_and_moves_a_handled_request_still_in_the_inbox() {
    let f = fixture().await;
    // An answered request whose move failed, and the reply to it, both in the Inbox.
    f.leave_row(
        "old@x",
        "answered",
        EmailRequestPatch {
            reply_message_id: Some("reply-1@example.com".into()),
            ..Default::default()
        },
    );
    f.mail.deliver("old@x", "[ask] old", "Old question");
    f.mail
        .deliver("reply-1@example.com", "Re: [ask] old", "The old answer");

    let run = run_job(&f.h, f.job_id).await;

    assert_eq!(run.status, "succeeded");
    let calls = f.mail.calls();
    assert_eq!(calls, ["scan", "move h-old@x haruspex"]);
    assert_eq!(f.h.llm.request_count(), 0);
    assert!(f.mail.replies().is_empty());
}

#[tokio::test]
async fn a_follow_up_joins_its_thread_and_carries_the_earlier_exchange() {
    let f = fixture().await;
    f.leave_row(
        "root@x",
        "answered",
        EmailRequestPatch {
            question: Some("What is the tallest tree?".into()),
            answer: Some("Hyperion.".into()),
            reply_kind: Some("answer".into()),
            reply_message_id: Some("reply-1@example.com".into()),
            ..Default::default()
        },
    );
    let mut follow_up = f.mail.deliver("m2@x", "Re: [ask] trees", "And the oldest?");
    follow_up.in_reply_to = Some("reply-1@example.com".into());
    follow_up.references = vec!["root@x".into(), "reply-1@example.com".into()];
    f.mail.candidates.lock().unwrap()[0] = follow_up;

    run_job(&f.h, f.job_id).await;

    assert_eq!(f.row("m2@x").thread_id, "root@x");
    let prompt = f.h.llm.prompt(0);
    assert!(prompt.starts_with("Earlier in this email thread:"));
    assert!(prompt.contains("Question: What is the tallest tree?"));
    assert!(prompt.contains("Your answer:\nHyperion."));
    assert!(prompt.ends_with("And the oldest?"));
    assert_eq!(
        f.mail.replies()[0].references,
        ["root@x", "reply-1@example.com"]
    );
}

fn sending_patch(send_attempts: i64) -> EmailRequestPatch {
    EmailRequestPatch {
        answer: Some("The answer.".into()),
        reply_kind: Some("answer".into()),
        reply_message_id: Some("reply-9@example.com".into()),
        send_attempts: Some(send_attempts),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_sending_row_whose_reply_arrived_is_answered_without_sending_again() {
    let f = fixture().await;
    f.leave_row("m1@x", "sending", sending_patch(1));
    f.mail
        .arrived
        .lock()
        .unwrap()
        .insert("reply-9@example.com".into());

    let run = run_job(&f.h, f.job_id).await;

    assert_eq!(f.row("m1@x").state, "answered");
    assert!(f.mail.replies().is_empty());
    assert_eq!(result_of(&run)["answered"], 1);
    assert_eq!(f.h.llm.request_count(), 0);
}

#[tokio::test]
async fn an_unseen_reply_is_resent_with_the_same_id_and_fails_after_three_sends() {
    let f = fixture().await;
    f.leave_row("m1@x", "sending", sending_patch(1));
    *f.mail.failing_sends.lock().unwrap() = 1;

    // The second send fails too: the row stays sending.
    let run = run_job(&f.h, f.job_id).await;
    assert_eq!(run.status, "succeeded");
    let row = f.row("m1@x");
    assert_eq!((row.state.as_str(), row.send_attempts), ("sending", 2));
    assert!(run.steps[1]
        .output
        .as_deref()
        .unwrap()
        .contains("couldn't send (SMTP said no)."));

    // The third goes, under the id the first one had.
    run_job(&f.h, f.job_id).await;
    assert_eq!(f.row("m1@x").state, "answered");
    assert_eq!(f.mail.replies()[0].reply_message_id, "reply-9@example.com");

    // A row already sent three times is given up on.
    let f = fixture().await;
    f.leave_row("m2@x", "sending", sending_patch(3));
    let run = run_job(&f.h, f.job_id).await;
    let row = f.row("m2@x");
    assert_eq!(
        (row.state.as_str(), row.reason.as_deref()),
        ("failed", Some("send_failed"))
    );
    assert!(f.mail.replies().is_empty());
    assert_eq!(result_of(&run)["failed"], 1);
    assert!(run.steps[1]
        .output
        .as_deref()
        .unwrap()
        .contains("gave up after 3 sends."));
}

#[tokio::test]
async fn a_request_cut_off_in_research_is_tried_once_more_then_gets_the_failure_note() {
    let f = fixture().await;
    let researching = |attempts| EmailRequestPatch {
        question: Some("Cut off question".into()),
        attempts: Some(attempts),
        claimed_at: Some(now_ms()),
        ..Default::default()
    };
    f.leave_row("m1@x", "researching", researching(1));

    run_job(&f.h, f.job_id).await;
    let row = f.row("m1@x");
    assert_eq!((row.state.as_str(), row.attempts), ("answered", 2));
    assert_eq!(f.h.llm.prompt(0), "Cut off question");

    // Cut off twice: no third try, a note instead.
    let f = fixture().await;
    f.leave_row("m2@x", "researching", researching(2));
    let run = run_job(&f.h, f.job_id).await;
    assert_eq!(f.h.llm.request_count(), 0);
    let row = f.row("m2@x");
    assert_eq!(
        (row.state.as_str(), row.reason.as_deref()),
        ("failed", Some("research_failed"))
    );
    assert!(f.mail.replies()[0]
        .text
        .contains("Haruspex couldn't answer this: the research was cut off twice."));
    assert_eq!(result_of(&run)["failed"], 1);
}

#[tokio::test]
async fn a_failed_research_turn_sends_the_failure_note() {
    let f = fixture_with(
        Reply::Error,
        json!({ "accountId": "acct", "phrase": PHRASE }),
    )
    .await;
    f.mail.deliver("m1@x", "[ask] q", "A question");

    let run = run_job(&f.h, f.job_id).await;

    assert_eq!(run.status, "succeeded");
    let row = f.row("m1@x");
    assert_eq!(
        (row.state.as_str(), row.reply_kind.as_deref()),
        ("failed", Some("failure"))
    );
    let reply = &f.mail.replies()[0];
    assert!(reply.text.contains("Haruspex couldn't answer this:"));
    assert!(!reply.text.contains("No sources were listed."));
    assert_eq!(
        run.steps[1].output.as_deref(),
        Some("- q: sent a failure note.")
    );
    assert_eq!(result_of(&run)["items"], json!([]));
}

#[tokio::test]
async fn a_failure_note_whose_state_was_not_saved_is_not_researched_again() {
    let f = fixture().await;
    // A crash between sending the note and marking the row failed.
    f.leave_row(
        "m1@x",
        "sending",
        EmailRequestPatch {
            answer: Some("Haruspex couldn't answer this: it broke.".into()),
            reply_kind: Some("failure".into()),
            reply_message_id: Some("reply-9@example.com".into()),
            send_attempts: Some(1),
            ..Default::default()
        },
    );
    f.mail
        .arrived
        .lock()
        .unwrap()
        .insert("reply-9@example.com".into());

    run_job(&f.h, f.job_id).await;

    assert_eq!(f.h.llm.request_count(), 0);
    let row = f.row("m1@x");
    assert_eq!(
        (row.state.as_str(), row.reason.as_deref()),
        ("failed", Some("research_failed"))
    );
}

#[tokio::test]
async fn mail_from_before_the_job_was_made_is_never_answered() {
    let f = fixture().await;
    let mut old = f.mail.deliver("m1@x", "[ask] old", "From last week");
    old.internal_date_ms = f.h.user.get_job(f.job_id).unwrap().created_at - 1;
    f.mail.candidates.lock().unwrap()[0] = old;

    run_job(&f.h, f.job_id).await;

    assert_eq!(f.mail.calls(), ["scan"]);
    assert!(f
        .h
        .user
        .email_request_get(f.job_id, "m1@x")
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_request_another_computer_moved_first_is_left_alone_for_good() {
    let f = fixture().await;
    f.mail.deliver("m1@x", "[ask] shared", "A question");
    f.mail
        .move_results
        .lock()
        .unwrap()
        .insert("h-m1@x".into(), MoveResult::Gone);

    let run = run_job(&f.h, f.job_id).await;

    let row = f.row("m1@x");
    assert_eq!(
        (row.state.as_str(), row.reason.as_deref()),
        ("ignored", Some("claimed_elsewhere"))
    );
    assert_eq!(f.h.llm.request_count(), 0);
    assert!(f.mail.replies().is_empty());
    assert!(run.steps[0]
        .output
        .as_deref()
        .unwrap()
        .contains("- Left \"shared\": another computer picked it up."));

    // The next run does not research it either: it is only moved again.
    run_job(&f.h, f.job_id).await;
    assert_eq!(f.h.llm.request_count(), 0);
}

fn finished_runs(f: &Fixture) -> usize {
    f.h.user
        .list_job_runs(f.job_id)
        .unwrap()
        .iter()
        .filter(|r| r.status == "succeeded")
        .count()
}

#[tokio::test]
async fn an_arrival_is_followed_up_until_the_sent_copy_lands() {
    use std::time::Duration;
    let f = fixture().await;
    f.h.runner
        .set_follow_up_delays(vec![Duration::from_millis(300), Duration::from_millis(600)]);
    // The request reaches the Inbox before its copy reaches Sent.
    f.mail
        .deliver_untrusted("m1@x", "[ask] early", "A question");

    let arrived_at = tokio::time::Instant::now();
    f.h.runner.request_arrived(&f.h.scope(), f.job_id);
    wait_until("the first run", || finished_runs(&f) == 1).await;
    assert_eq!(f.row("m1@x").state, "waiting_sent");

    // The copy lands; nothing wakes the watcher for it, the follow-up finds it.
    f.mail.sent_copies.lock().unwrap().insert("m1@x".into());
    wait_until("the follow-up answers it", || {
        f.row("m1@x").state == "answered"
    })
    .await;
    wait_until("the follow-up run ends", || finished_runs(&f) == 2).await;

    // Nothing waits any more, so the second follow-up starts no run. It is
    // due 600 ms after the arrival. Once that time has passed, yielding lets
    // it run on this one-thread runtime, and it starts any run before it
    // yields back, so after this it has looked and gone.
    tokio::time::sleep_until(arrived_at + Duration::from_millis(650)).await;
    for _ in 0..3 {
        tokio::task::yield_now().await;
    }
    let runs = f.h.user.list_job_runs(f.job_id).unwrap();
    assert_eq!(runs.len(), 2);
    assert!(runs.iter().all(|r| r.trigger == "email"));
}

#[tokio::test]
async fn an_arrival_while_the_job_runs_starts_one_more_run_after_it() {
    use std::time::Duration;
    let mail = Arc::new(Mailbox::default());
    let service = mail.clone();
    // A model slow enough for a second arrival to land mid-run.
    let h = harness_with(Vec::new(), the_answer(), 400, move |cfg| {
        cfg.email = Some(service);
    })
    .await;
    save_accounts(&h.db, json!([account(true)]));
    let job_id = make_job(&h.user, json!({ "accountId": "acct", "phrase": PHRASE }));
    let f = Fixture { h, mail, job_id };
    f.h.runner
        .set_follow_up_delays(vec![Duration::from_millis(900)]);
    f.mail.deliver("m1@x", "[ask] first", "One");

    f.h.runner.request_arrived(&f.h.scope(), f.job_id);
    wait_until("the first request is claimed", || {
        f.mail.calls().iter().any(|c| c.starts_with("move "))
    })
    .await;
    // A second request arrives while the first is researched.
    f.mail.deliver("m2@x", "[ask] second", "Two");
    f.h.runner.request_arrived(&f.h.scope(), f.job_id);

    // No second run beside the first: the job has one run at a time.
    assert_eq!(f.h.user.list_job_runs(f.job_id).unwrap().len(), 1);
    wait_until("the second is answered", || {
        f.h.user
            .email_request_get(f.job_id, "m2@x")
            .unwrap()
            .is_some_and(|r| r.state == "answered")
    })
    .await;
    assert_eq!(f.row("m1@x").state, "answered");
    assert_eq!(f.h.user.list_job_runs(f.job_id).unwrap().len(), 2);
}

#[tokio::test]
async fn a_request_whose_move_fails_is_still_answered() {
    let f = fixture().await;
    f.mail.deliver("m1@x", "[ask] q", "A question");
    f.mail
        .move_results
        .lock()
        .unwrap()
        .insert("h-m1@x".into(), MoveResult::Fails);

    run_job(&f.h, f.job_id).await;

    assert_eq!(f.row("m1@x").state, "answered");
    assert_eq!(f.mail.replies().len(), 1);
}

#[tokio::test]
async fn a_request_cut_off_mid_claim_is_researched_though_the_scan_no_longer_returns_it() {
    let f = fixture().await;
    // Claimed (claimed_at set) but never marked researching, and gone from the Inbox.
    f.leave_row(
        "m1@x",
        "waiting_sent",
        EmailRequestPatch {
            question: Some("Half-claimed question".into()),
            claimed_at: Some(now_ms()),
            ..Default::default()
        },
    );

    run_job(&f.h, f.job_id).await;

    assert_eq!(f.h.llm.prompt(0), "Half-claimed question");
    let row = f.row("m1@x");
    assert_eq!((row.state.as_str(), row.attempts), ("answered", 1));
}
