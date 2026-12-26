//! What the user sends into a running turn is kept in the saved chat, between
//! the message that opened the turn and its answer, for Chat and a notebook's
//! chat, with no window there to save it. Code and the Shell keep their own
//! threads, and get it from what the turn leaves them.

mod common;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::chat::turn::{NotebookMessage, TurnCaller};
use haruspex_core::chat::{ChatSendTurnRequest, ChatTurnService};
use haruspex_core::code::{CodeSendTurnRequest, CodeTurnService};
use haruspex_core::db::{InstanceDb, UserDb};
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, CheckpointDecision, CheckpointRequest, FileConflictDecision,
    FileConflictRequest, InteractionDelegate, ReviewEditorRequest, ReviewEditorResponse,
    UserQuestionRequest,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::sse::{spawn_scripted_llm_with_status, sse_text, sse_tool};

const CHAT: &str = "conv-s";
const STOPPED_NOTE: &str = "[Note from Haruspex] Your previous turn ended before you answered";

fn mock_descriptor(base_url: String) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-chat-model".into(),
        calibration_key: Some("mock-chat".into()),
        context_size: 65_536,
        vision: true,
        qwen_tuning: false,
        sampling_family: None,
        discovered_sampling: None,
        reasoning_mode: ReasoningMode::None,
        reasoning_supported: false,
        reasoning_effort: None,
        allow_parallel: true,
        parallel_slots: Some(4),
        model_reasoning: Default::default(),
        lane_model: None,
    }
}

/// Answers a question the model asks, and a checkpoint with `decision`.
struct Answers {
    decision: CheckpointDecision,
}

#[async_trait]
impl InteractionDelegate for Answers {
    async fn ask_user(
        &self,
        _: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        Ok("Yes.".into())
    }
    async fn request_approval(
        &self,
        _: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Err("not asked here".into())
    }
    async fn open_review_editor(
        &self,
        _: ReviewEditorRequest,
        _: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        Err("not asked here".into())
    }
    async fn resolve_file_conflict(
        &self,
        _: FileConflictRequest,
        _: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        Err("not asked here".into())
    }
    async fn request_checkpoint(
        &self,
        _: CheckpointRequest,
        _: CancellationToken,
    ) -> Result<CheckpointDecision, String> {
        Ok(self.decision.clone())
    }
}

/// What the scripted model does at one of its calls.
type Script = dyn Fn(usize, &ChatTurnService) -> (axum::http::StatusCode, String) + Send + Sync;

struct Rig {
    _dir: tempfile::TempDir,
    core: Arc<HaruspexCore>,
    svc: Arc<ChatTurnService>,
    user: UserDb,
    asked: Arc<Mutex<Vec<Value>>>,
}

/// A chat service whose model follows `script`, which may use the service: a
/// message sent as the model is called is one sent while the turn runs.
async fn rig(script: Box<Script>) -> Rig {
    let slot: Arc<OnceLock<Arc<ChatTurnService>>> = Arc::default();
    let service = slot.clone();
    let (base_url, asked) =
        spawn_scripted_llm_with_status(move |idx, _| script(idx, service.get().unwrap())).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("chat.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = Arc::new(ChatTurnService::new(core.clone()));
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let _ = slot.set(svc.clone());
    Rig {
        user: core.scopes.local().db.clone(),
        _dir: dir,
        core,
        svc,
        asked,
    }
}

fn ok(body: String) -> (axum::http::StatusCode, String) {
    (axum::http::StatusCode::OK, body)
}

/// A model call that leads to another: it asks the user something.
fn asks() -> (axum::http::StatusCode, String) {
    ok(sse_tool(
        "q",
        "ask_user_question",
        json!({ "question": "Go on?" }),
    ))
}

impl Rig {
    async fn ended(&self, conversation_id: &str) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while self.svc.conversation_busy(conversation_id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn ends");
    }

    /// Send `content`, with `decision` for any checkpoint, and wait for the end.
    async fn send_with(&self, content: &str, limit: Option<u32>, decision: CheckpointDecision) {
        let mut req: ChatSendTurnRequest =
            serde_json::from_value(json!({ "conversationId": CHAT, "content": content })).unwrap();
        req.max_iterations = limit;
        self.svc
            .send_turn(req, Some(Arc::new(Answers { decision })), None)
            .unwrap();
        self.ended(CHAT).await;
    }

    async fn send(&self, content: &str) {
        self.send_with(content, None, CheckpointDecision::WrapUp)
            .await;
    }

    /// The saved chat, as `role: content`.
    fn saved(&self, conversation_id: &str) -> Vec<String> {
        let conv = self.user.get_conversation(conversation_id).unwrap();
        conv.messages
            .iter()
            .map(|m| format!("{}: {}", m.role, m.content))
            .collect()
    }

    /// The user and assistant messages of the model's last call that have text.
    fn last_asked(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        asked.last().unwrap()["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] != "system" && m["role"] != "tool")
            .filter_map(|m| {
                Some(format!(
                    "{}: {}",
                    m["role"].as_str()?,
                    m["content"].as_str()?
                ))
            })
            .collect()
    }

    fn calls(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

#[tokio::test]
async fn steering_is_saved_between_the_message_and_the_answer_and_the_next_turn_has_it() {
    let rig = rig(Box::new(|idx, svc| match idx {
        0 => {
            assert!(svc.steer_turn(CHAT, "Skip the prices".into()));
            assert!(svc.steer_turn(CHAT, "And use a table".into()));
            asks()
        }
        1 => ok(sse_text("Organized, no prices.")),
        _ => ok(sse_text("You're welcome.")),
    }))
    .await;
    let mut rx = rig.core.events.subscribe();
    // Whoever is told that the turn took it can read it back at once.
    let user = rig.user.clone();
    let at_taken = tokio::spawn(async move {
        loop {
            let event = rx.recv().await.unwrap().event;
            if let CoreEvent::SteeringTaken { count, .. } = event {
                let saved = user.get_conversation(CHAT).unwrap().messages;
                return (count, saved.len());
            }
        }
    });

    rig.send("Organize this").await;
    assert_eq!(at_taken.await.unwrap(), (2, 3));
    let thread = [
        "user: Organize this",
        "user: Skip the prices",
        "user: And use a table",
        "assistant: Organized, no prices.",
    ];
    assert_eq!(rig.saved(CHAT), thread);

    rig.send("Thanks").await;
    let mut next = thread.to_vec();
    next.push("user: Thanks");
    assert_eq!(rig.last_asked(), next, "in order, with no note");
}

/// Core takes words during a turn's last model call and gives them to none.
/// Their sender sends them again or takes them back, so core must not keep them.
#[tokio::test]
async fn words_no_model_call_took_are_not_saved() {
    let rig = rig(Box::new(|_, svc| {
        assert!(svc.steer_turn(CHAT, "Too late".into()));
        ok(sse_text("Done."))
    }))
    .await;
    rig.send("Organize this").await;
    assert_eq!(rig.saved(CHAT), ["user: Organize this", "assistant: Done."]);
}

/// `text` a few characters at a time, as a model writes it, and then a call to
/// a tool when `then_asks`.
fn slowly(text: &str, then_asks: bool) -> (axum::http::StatusCode, String) {
    let chars: Vec<char> = text.chars().collect();
    let words = chars.chunks(10).map(|part| {
        let part: String = part.iter().collect();
        let chunk = json!({ "choices": [{ "delta": { "content": part } }] });
        format!("data: {chunk}\n\n")
    });
    let end = if then_asks { asks().1 } else { sse_text("") };
    ok(words.collect::<String>() + &end)
}

/// Say `words` over the reply.
fn talk_over(svc: &ChatTurnService, words: &str) {
    assert!(svc.steer_turn_with_images(CHAT, words.into(), &[], true));
}

#[tokio::test]
async fn talking_over_an_answer_ends_it_and_keeps_what_was_written() {
    let answer = "The first quarter went well. ".repeat(100);
    let whole = answer.clone();
    let rig = rig(Box::new(move |idx, svc| {
        if idx == 0 {
            talk_over(svc, "How many tests are there?");
        }
        slowly(&whole, false)
    }))
    .await;
    rig.send("Write the report").await;
    assert_eq!(rig.calls(), 1, "the turn is over");
    let saved = rig.saved(CHAT);
    // Not the words: they are their sender's to send as the next message.
    assert_eq!(saved.len(), 2, "{saved:?}");
    let kept = saved[1].strip_prefix("assistant: ").unwrap();
    assert!(answer.starts_with(kept));
    assert!(
        (400..500).contains(&kept.len()),
        "{} characters",
        kept.len()
    );

    // The next turn's answer is written to its end.
    rig.send("How many tests are there?").await;
    let next = format!("assistant: {}", answer.trim_end());
    assert_eq!(rig.saved(CHAT).pop(), Some(next));
}

/// A line that a model writes ahead of a tool is no answer, nor is a call that
/// it writes out: the turn goes on, and its next model call has the words.
#[tokio::test]
async fn talking_over_a_turn_that_still_works_steers_it() {
    let thoughts = format!("<think>{}</think>Let me look.", "Hm. ".repeat(200));
    for before_the_tool in ["Let me run the tests.", &thoughts] {
        let text = before_the_tool.to_string();
        let rig = rig(Box::new(move |idx, svc| match idx {
            0 => {
                talk_over(svc, "Only the unit tests");
                slowly(&text, true)
            }
            _ => slowly(&"All of them pass. ".repeat(50), false),
        }))
        .await;
        rig.send("Run the tests").await;
        assert_eq!(
            rig.saved(CHAT),
            [
                "user: Run the tests".to_string(),
                "user: Only the unit tests".to_string(),
                format!("assistant: {}", "All of them pass. ".repeat(50).trim_end()),
            ],
            "after {before_the_tool:.20}"
        );
    }
}

/// A typed message waits for the answer's end.
#[tokio::test]
async fn a_message_sent_during_an_answer_does_not_end_it() {
    let answer = "The first quarter went well. ".repeat(100);
    let whole = answer.clone();
    let rig = rig(Box::new(move |_, svc| {
        assert!(svc.steer_turn(CHAT, "Too late".into()));
        slowly(&whole, false)
    }))
    .await;
    rig.send("Write the report").await;
    let end = format!("assistant: {}", answer.trim_end());
    assert_eq!(rig.saved(CHAT).pop(), Some(end));
}

#[tokio::test]
async fn a_picture_sent_into_a_turn_is_saved_with_its_words() {
    const PICTURE: &str = "data:image/png;base64,iVBORw0KGgo=";
    let rig = rig(Box::new(|idx, svc| {
        if idx > 0 {
            return ok(sse_text("A cat."));
        }
        assert!(svc.steer_turn_with_images(CHAT, "Like this".into(), &[PICTURE.into()], false));
        asks()
    }))
    .await;
    rig.send("Draw a pet").await;
    let saved = rig.user.get_conversation(CHAT).unwrap().messages;
    // As a message that opens a turn is saved.
    assert_eq!(
        saved[1].content,
        haruspex_core::chat::turn::encode_stored_message_content("Like this", &[PICTURE.into()])
    );
}

#[tokio::test]
async fn guidance_given_at_a_step_limit_is_saved_in_its_place() {
    let words = || Some("Only the first page".to_string());
    for decision in [
        CheckpointDecision::Continue {
            extra_steps: None,
            steering: words(),
            images: Vec::new(),
        },
        CheckpointDecision::Unlimited {
            steering: words(),
            images: Vec::new(),
        },
    ] {
        let rig = rig(Box::new(|idx, _| match idx {
            0 => asks(),
            _ => ok(sse_text("Read it.")),
        }))
        .await;
        rig.send_with("Read the report", Some(1), decision).await;
        assert_eq!(
            rig.saved(CHAT),
            [
                "user: Read the report",
                "user: Only the first page",
                "assistant: Read it.",
            ]
        );
    }

    // Going on without a word saves none, nor the loop's own prompts.
    let rig = rig(Box::new(|idx, _| match idx {
        0 => asks(),
        _ => ok(sse_text("Read it.")),
    }))
    .await;
    let go_on = CheckpointDecision::Continue {
        extra_steps: None,
        steering: None,
        images: Vec::new(),
    };
    rig.send_with("Read the report", Some(1), go_on).await;
    assert_eq!(
        rig.saved(CHAT),
        ["user: Read the report", "assistant: Read it."]
    );
}

#[tokio::test]
async fn a_failed_turn_keeps_its_steering_and_a_retry_works_on_both_messages() {
    let rig = rig(Box::new(|idx, svc| match idx {
        0 => {
            assert!(svc.steer_turn(CHAT, "Skip the prices".into()));
            asks()
        }
        1 => (axum::http::StatusCode::BAD_REQUEST, "{}".into()),
        _ => ok(sse_text("Organized, no prices.")),
    }))
    .await;
    rig.send("Organize this").await;
    let asked = ["user: Organize this", "user: Skip the prices"];
    assert_eq!(rig.saved(CHAT), asked);

    // Retry sends the chat's last message again.
    rig.send("Skip the prices").await;
    assert_eq!(rig.last_asked(), asked, "both stand, with no note");
    let answered = [asked[0], asked[1], "assistant: Organized, no prices."];
    assert_eq!(rig.saved(CHAT), answered);

    // Retry of the answer cuts it first.
    rig.user.truncate_messages(CHAT, 2).unwrap();
    rig.send("Skip the prices").await;
    assert_eq!(rig.last_asked(), asked);

    // Edit of the steering cuts it, and sends other words in its place.
    rig.user.truncate_messages(CHAT, 1).unwrap();
    rig.send("Skip the dates").await;
    assert_eq!(rig.last_asked(), [asked[0], "user: Skip the dates"]);
}

#[tokio::test]
async fn a_message_after_a_steered_turn_that_failed_is_told_so() {
    let rig = rig(Box::new(|idx, svc| match idx {
        0 => {
            assert!(svc.steer_turn(CHAT, "Skip the prices".into()));
            asks()
        }
        1 => (axum::http::StatusCode::BAD_REQUEST, "{}".into()),
        _ => ok(sse_text("Hello.")),
    }))
    .await;
    rig.send("Organize this").await;
    rig.send("Never mind, say hello").await;
    let last = rig.last_asked().pop().unwrap();
    assert!(last.starts_with(&format!("user: {STOPPED_NOTE}")), "{last}");
}

#[tokio::test]
async fn a_notebooks_chat_keeps_its_steering_too() {
    let conversation: Arc<OnceLock<String>> = Arc::default();
    let id = conversation.clone();
    let rig = rig(Box::new(move |idx, svc| {
        if idx > 0 {
            return ok(sse_text("Added."));
        }
        assert!(svc.steer_turn(id.get().unwrap(), "As a checklist".into()));
        asks()
    }))
    .await;
    let nb = rig.user.notebook_create("Trip", &[]).unwrap();
    conversation.set(format!("notebook-{}", nb.id)).unwrap();
    let ack = rig
        .svc
        .send_notebook_turn(
            &nb.id,
            NotebookMessage {
                content: "Add what to pack".into(),
                spoken: false,
            },
            None,
            None,
            Default::default(),
            TurnCaller::window(),
        )
        .unwrap();
    rig.ended(&ack.conversation_id).await;
    assert!(rig.calls() > 1);
    assert_eq!(
        rig.saved(&ack.conversation_id),
        [
            "user: Add what to pack",
            "user: As a checklist",
            "assistant: Added.",
        ]
    );
}

/// A Code session saves its own thread, from what the turn leaves it: once,
/// and in no conversation.
#[tokio::test]
async fn a_code_turn_hands_its_steering_over_and_saves_it_nowhere_else() {
    const SESSION: &str = "code-s";
    let slot: Arc<OnceLock<Arc<CodeTurnService>>> = Arc::default();
    let service = slot.clone();
    let (base_url, _) = spawn_scripted_llm_with_status(move |idx, _| {
        if idx > 0 {
            return ok(sse_text("Tabs it is."));
        }
        let svc = service.get().unwrap();
        assert!(svc.steer_turn(SESSION, "Use tabs".into()));
        ok(sse_tool("l", "fs_list_dir", json!({ "path": "." })))
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    // Outside the data folder, as a session's folder must be.
    let repo = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = Arc::new(CodeTurnService::new(core.clone()));
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let _ = slot.set(svc.clone());
    let req: CodeSendTurnRequest = serde_json::from_value(json!({
        "sessionId": SESSION,
        "repoRoot": repo.path().to_string_lossy(),
        "content": "Format it",
    }))
    .unwrap();
    svc.send_turn(req, None, None).unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match svc.turn_outcome(SESSION) {
                Some(outcome) if outcome.finished => return outcome,
                _ => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    })
    .await
    .expect("the turn ends");
    let words: Vec<&str> = outcome
        .from_user
        .iter()
        .map(|i| outcome.added[*i].content.as_str())
        .collect();
    assert_eq!(words, ["Use tabs"]);
    let user = &core.scopes.local().db;
    assert!(user.get_conversation(SESSION).is_err());
    assert!(user.list_conversations().unwrap().is_empty());
}
