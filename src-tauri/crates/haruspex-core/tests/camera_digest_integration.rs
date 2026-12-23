//! `camera_digest` in the Rust runner: only cameras set to Allow, only for
//! the local model or a server trusted in Settings → Cameras, flagged entries
//! first and dismissed ones not flagged, `camera_log` under the same gate,
//! the stored `{ summary, highlights }` result, and the email of the result.

mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};

use haruspex_core::db::{AlertLevel, NewCameraEvent};
use haruspex_core::inference::BackendKind;
use haruspex_core::settings::{put_section_value, SettingsSection};
use haruspex_core::time_util::now_ms;
use haruspex_core::tools::native::email::{EmailListingSummary, EmailService};

use common::{harness_with, make_job, result_of, run_job, Harness, Reply};

const NOT_LOCAL: &str =
    "Cameras only work with a model on this computer or a server trusted in Settings → Cameras.";

/// The alert emails a run sent: account, addresses, alert and pictures.
type Sent = Arc<Mutex<Vec<(Value, Vec<String>, Value, Vec<(String, String)>)>>>;

struct Outbox {
    sent: Sent,
    fail: bool,
}

#[async_trait]
impl EmailService for Outbox {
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

    async fn camera_alert_send(
        &self,
        account: Value,
        to: Vec<String>,
        alert: Value,
        pictures: Vec<(String, String)>,
    ) -> Result<String, String> {
        if self.fail {
            return Err("the server refused the message".into());
        }
        self.sent
            .lock()
            .unwrap()
            .push((account, to, alert, pictures));
        Ok("id@example.com".into())
    }
}

fn text(s: &str) -> Reply {
    Reply::Text(s.into())
}

fn digest_reply() -> Reply {
    text(
        r#"{"summary":"A parcel came.","flagged":[{"time":"03:10","camera":"Porch","text":"Glass broke."}],"highlights":[{"time":"14:03","camera":"Porch","text":"A parcel was left."}]}"#,
    )
}

/// A harness whose model is the local one, with a Porch camera set to Allow
/// and a Nursery camera set to Ask.
async fn harness(script: Vec<Reply>, fallback: Reply) -> (Harness, Sent) {
    harness_sending(script, fallback, false).await
}

async fn harness_sending(script: Vec<Reply>, fallback: Reply, fail: bool) -> (Harness, Sent) {
    let sent: Sent = Arc::default();
    let outbox = Arc::new(Outbox {
        sent: sent.clone(),
        fail,
    });
    let h = harness_with(script, fallback, 0, |config| config.email = Some(outbox)).await;
    let mut local = h.descriptor.clone();
    local.kind = BackendKind::Local;
    h.runner.set_test_descriptor(Some(local));
    save_cameras(&h, json!({}));
    (h, sent)
}

/// Settings → Cameras: the two cameras, and whatever else `more` holds.
fn save_cameras(h: &Harness, more: Value) {
    let mut section = json!({ "cameras": [
        { "id": "porch", "name": "Porch", "permission": "allow", "watcher": { "enabled": true } },
        { "id": "nursery", "name": "Nursery", "permission": "ask", "watcher": { "enabled": true } }
    ]});
    for (key, value) in more.as_object().unwrap() {
        section[key] = value.clone();
    }
    put_section_value(&h.db, SettingsSection::Cameras, &section).unwrap();
}

/// Log an entry `minutes_ago`; its id.
fn log_event(h: &Harness, camera_id: &str, caption: &str, minutes_ago: i64) -> i64 {
    let at = now_ms() - minutes_ago * 60_000;
    let id =
        h.db.insert_camera_event(&NewCameraEvent {
            camera_id: camera_id.into(),
            started_at: at,
            ended_at: at + 5_000,
            trigger: "motion".into(),
            level_db: -35.0,
            transcript: String::new(),
        })
        .unwrap();
    h.db.set_camera_event_caption(id, Some(caption)).unwrap();
    id
}

fn digest_job(h: &Harness, config: Value) -> i64 {
    make_job(&h.user, "camera_digest", None, Some(config), &[])
}

/// Everything request `index` sent the model, as one string.
fn sent_to_model(h: &Harness, index: usize) -> String {
    h.llm.request(index)["messages"].to_string()
}

#[tokio::test]
async fn shows_a_model_only_the_cameras_set_to_allow() {
    let (h, _) = harness(vec![], digest_reply()).await;
    log_event(&h, "porch", "DELIVERY_AT_THE_DOOR", 10);
    log_event(&h, "nursery", "BABY_ASLEEP", 5);

    let run = run_job(&h, digest_job(&h, json!({}))).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(h.llm.was_asked("DELIVERY_AT_THE_DOOR"));
    assert!(
        !h.llm.was_asked("BABY_ASLEEP"),
        "a camera set to Ask is never read by a job"
    );
    assert_eq!(run.steps[0].prompt_authored, "Gather");
    assert_eq!(run.steps[0].output.as_deref(), Some("- Porch: 1 entries"));

    // Chosen by name, the Ask camera is skipped with a note; alone, the run fails.
    let both = digest_job(&h, json!({ "cameras": ["nursery", "porch", "shed"] }));
    let run = run_job(&h, both).await;
    assert_eq!(
        run.steps[0].output.as_deref(),
        Some("- Skipped Nursery: set to Ask (Settings → Cameras)\n- A camera this job reads was removed in Settings → Cameras.\n- Porch: 1 entries")
    );
    let run = run_job(&h, digest_job(&h, json!({ "cameras": ["nursery"] }))).await;
    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("- Skipped Nursery: set to Ask (Settings → Cameras)\nNo camera to read: set one to Allow in Settings → Cameras.")
    );
}

#[tokio::test]
async fn refuses_a_server_that_is_not_trusted_and_runs_on_one_that_is() {
    let (h, _) = harness(vec![], digest_reply()).await;
    // The harness's model as a server: on this computer's network, not yet trusted.
    h.runner.set_test_descriptor(Some(h.descriptor.clone()));
    assert_eq!(h.descriptor.kind, BackendKind::Remote);
    log_event(&h, "porch", "DELIVERY_AT_THE_DOOR", 10);
    let job_id = digest_job(&h, json!({}));

    let run = run_job(&h, job_id).await;
    assert_eq!(run.status, "failed");
    assert_eq!(run.error.as_deref(), Some(NOT_LOCAL));
    assert_eq!(
        h.llm.request_count(),
        0,
        "nothing reaches a server not trusted"
    );

    save_cameras(
        &h,
        json!({ "cameraTrustedServers": [format!("{}/", h.descriptor.base_url)] }),
    );
    let run = run_job(&h, job_id).await;
    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(h.llm.was_asked("DELIVERY_AT_THE_DOOR"));
}

#[tokio::test]
async fn leads_with_flagged_entries_and_stores_the_digest() {
    let (h, _) = harness(vec![digest_reply()], Reply::Error).await;
    log_event(&h, "porch", "A van parks outside", 50);
    let urgent = log_event(&h, "porch", "GLASS_ON_THE_FLOOR", 40);
    h.db.set_camera_event_judgement(
        urgent,
        Some("GLASS_ON_THE_FLOOR"),
        AlertLevel::Urgent,
        "A window broke",
    )
    .unwrap();
    let dismissed = log_event(&h, "porch", "THE_CAT_AGAIN", 30);
    h.db.set_camera_event_judgement(
        dismissed,
        Some("THE_CAT_AGAIN"),
        AlertLevel::Unusual,
        "Movement at night",
    )
    .unwrap();
    h.db.dismiss_camera_event(dismissed, "the cat", now_ms())
        .unwrap();
    let job_id = digest_job(
        &h,
        json!({ "focus": "deliveries", "include_snapshot": true }),
    );

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(h.llm.request_count(), 1);
    assert_eq!(
        h.llm.tool_names(0),
        ["camera_log"],
        "no picture for a model that can't see"
    );
    assert!(h
        .llm
        .system_prompt(0)
        .starts_with("You summarise what a person's home cameras logged."));

    let prompt = h.llm.prompt(0);
    let (flagged, rest) = prompt
        .split_once("\n\nCamera log for Porch, from ")
        .unwrap();
    assert!(flagged.starts_with("Flagged entries (Unusual or Urgent), oldest first:\n\n"));
    assert!(flagged.ends_with("Seen: GLASS_ON_THE_FLOOR. Urgent: A window broke."));
    assert!(
        !flagged.contains("THE_CAT_AGAIN"),
        "a dismissed entry is not flagged"
    );
    assert!(rest.contains("(local time). 2 entries, oldest first:\n\n"));
    assert!(rest.contains("Seen: THE_CAT_AGAIN. Unusual: Movement at night. (dismissed)"));
    assert!(rest.contains("\n\nFocus: deliveries\n\nStart the summary with the flagged entries"));
    assert!(!rest.contains("camera_snapshot"));

    assert_eq!(
        result_of(&run),
        json!({
            "summary": "A parcel came.",
            "highlights": [{ "time": "14:03", "camera": "Porch", "text": "A parcel was left." }],
            "flagged": [{ "time": "03:10", "camera": "Porch", "text": "Glass broke." }]
        })
    );
    assert_eq!(run.steps[1].prompt_authored, "Summarise");
    assert_eq!(
        run.steps[1].output.as_deref(),
        Some("A parcel came.\n\nFlagged:\n- 03:10 · Porch — Glass broke.\n\nHighlights:\n- 14:03 · Porch — A parcel was left.\n\nSnapshot skipped: the model can't see images.")
    );
    assert!(run.steps[1].stats.is_some());
}

#[tokio::test]
async fn a_flagged_entry_leads_however_many_came_after_it() {
    let (h, _) = harness(vec![], digest_reply()).await;
    let flag = |caption: &str, minutes_ago| {
        let id = log_event(&h, "porch", caption, minutes_ago);
        h.db.set_camera_event_judgement(id, Some(caption), AlertLevel::Urgent, "A window broke")
            .unwrap();
        id
    };
    flag("Glass on the floor", 1000);
    let dismissed = flag("A ball in the hedge", 990);
    h.db.dismiss_camera_event(dismissed, "", now_ms()).unwrap();
    for i in 0..200 {
        log_event(&h, "porch", "A car passes", 900 - i);
    }

    let job = digest_job(&h, json!({ "period": "last_24h" }));
    let run = run_job(&h, job).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let prompt = h.llm.prompt(0);
    let (flagged, rest) = prompt.split_once("Camera log for Porch").unwrap();
    assert!(flagged.starts_with("Flagged entries"));
    assert!(flagged.contains("Glass on the floor"));
    assert!(!rest.contains("Glass on the floor"));
    assert!(!prompt.contains("A ball in the hedge"));
    assert_eq!(run.steps[0].output.as_deref(), Some("- Porch: 201 entries"));
}

#[tokio::test]
async fn ends_an_empty_period_with_no_model_call_and_no_email() {
    let (h, sent) = harness(vec![], Reply::Error).await;
    // Older than the period.
    log_event(&h, "porch", "LAST_WEEK", 7 * 24 * 60);

    let run = run_job(&h, digest_job(&h, json!({ "email_result": true }))).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        result_of(&run),
        json!({ "summary": "Nothing was logged.", "highlights": [] })
    );
    assert_eq!(run.steps[1].output.as_deref(), Some("Nothing was logged."));
    assert_eq!(h.llm.request_count(), 0);
    assert!(sent.lock().unwrap().is_empty());
}

#[tokio::test]
async fn reads_since_the_last_run_that_succeeded() {
    let (h, _) = harness(vec![], digest_reply()).await;
    log_event(&h, "porch", "BEFORE_THE_FIRST_RUN", 10);
    let job_id = digest_job(&h, json!({ "period": "since_last_run" }));

    let first = run_job(&h, job_id).await;
    assert_eq!(first.status, "succeeded", "{:?}", first.error);
    assert!(h.llm.was_asked("BEFORE_THE_FIRST_RUN"));

    let second = run_job(&h, job_id).await;
    assert_eq!(
        result_of(&second)["summary"],
        "Nothing was logged.",
        "the second run reads only what came after the first"
    );
    // A job reading the last 24 hours sees it again.
    let day = run_job(&h, digest_job(&h, json!({ "period": "last_24h" }))).await;
    assert_eq!(result_of(&day)["summary"], "A parcel came.");
}

#[tokio::test]
async fn gives_camera_log_the_allow_cameras_only() {
    let (h, _) = harness(
        vec![
            Reply::ToolCall("camera_log", json!({ "camera": "Nursery" }).to_string()),
            Reply::ToolCall("camera_log", json!({ "since": "last 3 hours" }).to_string()),
            Reply::ToolCall(
                "camera_log",
                json!({ "camera": "porch", "query": "nothing-like-this" }).to_string(),
            ),
            digest_reply(),
        ],
        Reply::Error,
    )
    .await;
    log_event(&h, "porch", "DELIVERY_AT_THE_DOOR", 2);
    log_event(&h, "nursery", "BABY_ASLEEP", 1);

    let run = run_job(&h, digest_job(&h, json!({}))).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    // Named, an Ask camera is refused to a job.
    assert!(sent_to_model(&h, 1).contains(
        "This camera is set to Ask, so jobs can't use it. Set it to Allow in Settings → Cameras."
    ));
    // Unnamed, the log is read without it, and the model is told.
    let all = sent_to_model(&h, 2);
    assert!(all.contains("1 entry, newest first (local time):"));
    assert!(all.contains("Left out Nursery: set to Ask, so jobs can't read them."));
    assert!(sent_to_model(&h, 3)
        .contains("No entries in Porch's log matching \\\"nothing-like-this\\\" for that time."));
    assert!(
        !sent_to_model(&h, 3).contains("BABY_ASLEEP"),
        "no tool call showed the Ask camera's log"
    );
}

#[tokio::test]
async fn asks_once_more_when_the_reply_cannot_be_used() {
    let (h, _) = harness(
        vec![text("It was a quiet day."), digest_reply()],
        Reply::Error,
    )
    .await;
    log_event(&h, "porch", "DELIVERY_AT_THE_DOOR", 10);
    let job_id = digest_job(&h, json!({}));

    let run = run_job(&h, job_id).await;
    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(h.llm.prompt(1).ends_with(
        "Your last reply could not be used: The reply has no JSON object. Reply again with only the JSON object."
    ));

    // A second reply that can't be used fails the step with why.
    let (h, _) = harness(vec![], text(r#"{"highlights":[]}"#)).await;
    log_event(&h, "porch", "DELIVERY_AT_THE_DOOR", 10);
    let run = run_job(&h, digest_job(&h, json!({}))).await;
    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("The reply must be an object with a \"summary\" string.")
    );
    assert_eq!(h.llm.request_count(), 2);
}

/// Alerts on, to one address, from an account that can send.
fn set_up_alerts(h: &Harness, enabled: bool, send_enabled: bool) {
    save_cameras(
        h,
        json!({ "cameraAlerts": { "enabled": enabled, "to": ["me@example.com"], "accountId": "acct" } }),
    );
    put_section_value(
        &h.db,
        SettingsSection::Integrations,
        &json!({ "integrations": { "email": { "accounts": [
            { "id": "acct", "email": "home@example.com", "enabled": true, "sendEnabled": send_enabled }
        ] } } }),
    )
    .unwrap();
}

#[tokio::test]
async fn emails_the_result_to_the_alert_addresses() {
    let (h, sent) = harness(vec![], digest_reply()).await;
    set_up_alerts(&h, true, true);
    log_event(&h, "porch", "A van parks outside", 50);
    let urgent = log_event(&h, "porch", "Glass on the floor", 40);
    h.db.set_camera_event_judgement(
        urgent,
        Some("Glass on the floor"),
        AlertLevel::Urgent,
        "A window broke",
    )
    .unwrap();
    h.db.set_camera_event_thumb(urgent, "/thumbs/urgent.jpg")
        .unwrap();

    let run = run_job(&h, digest_job(&h, json!({ "email_result": true }))).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let sent = sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    let (account, to, alert, pictures) = &sent[0];
    // The account and the addresses come from Settings, never from an entry.
    assert_eq!(account["id"], "acct");
    assert_eq!(to, &["me@example.com"]);
    assert_eq!(
        alert,
        &json!({
            "kind": "digest",
            "lines": [
                "Camera digest for Porch.",
                "",
                "A parcel came.",
                "",
                "Flagged:",
                "- 03:10 · Porch — Glass broke.",
                "",
                "Highlights:",
                "- 14:03 · Porch — A parcel was left."
            ],
            "eventIds": [urgent]
        })
    );
    assert_eq!(
        pictures,
        &[(
            format!("event-{urgent}.jpg"),
            "/thumbs/urgent.jpg".to_string()
        )]
    );
    assert!(!run.steps[1]
        .output
        .as_deref()
        .unwrap()
        .contains("Email not sent"));
}

#[tokio::test]
async fn says_why_the_result_was_not_emailed() {
    for (enabled, send_enabled, fail, why) in [
        (
            false,
            true,
            false,
            "Email not sent: alerts are off (Settings → Cameras → Alerts)",
        ),
        (
            true,
            false,
            false,
            "Email not sent: the account can't send (Settings → Integrations → Email)",
        ),
        (
            true,
            true,
            true,
            "Email not sent: the server refused the message",
        ),
    ] {
        let (h, sent) = harness_sending(vec![], digest_reply(), fail).await;
        set_up_alerts(&h, enabled, send_enabled);
        log_event(&h, "porch", "A van parks outside", 50);

        let run = run_job(&h, digest_job(&h, json!({ "email_result": true }))).await;

        // The digest itself still stands.
        assert_eq!(run.status, "succeeded", "{:?}", run.error);
        assert!(
            run.steps[1]
                .output
                .as_deref()
                .unwrap()
                .ends_with(&format!("\n\n{why}")),
            "{:?}",
            run.steps[1].output
        );
        assert!(sent.lock().unwrap().is_empty());
    }
}
