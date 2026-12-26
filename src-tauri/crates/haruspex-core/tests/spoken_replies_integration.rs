//! Turns that ask for a reply to be read aloud (`spoken`), in Chat, a
//! notebook's chat, the Shell and Code, and how an ended turn says whether
//! someone cancelled it.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::agent::{AgentTurnConfig, ChatMessage};
use haruspex_core::chat::turn::{NotebookMessage, TurnCaller};
use haruspex_core::chat::ChatTurnService;
use haruspex_core::code::CodeTurnService;
use haruspex_core::events::{CoreEvent, EventReceiver};
use haruspex_core::prompts::{SPOKEN_REPLY_HINT, WHOLE_REPLY_HINT};
use haruspex_core::settings::{put_section_value, section_for_app_key, SettingsSection};
use haruspex_core::shell::ShellTurnService;
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, FileConflictDecision, FileConflictRequest,
    HeadlessInteractionDelegate, InteractionDelegate, ReviewEditorRequest, ReviewEditorResponse,
    UserQuestionRequest,
};

use common::sse::{
    spawn_scripted_llm, spawn_scripted_llm_async, spawn_scripted_llm_with_status, sse_text,
    sse_tool, Recorded,
};
use common::{harness_with, Harness, Reply};

const SUMMARY: &str = "[Earlier conversation summary]\nThey compared two speakers.";
const WORDS: &str = "Which laptop should I get?";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Surface {
    Chat,
    Notebook,
    Shell,
    Code,
}

const SURFACES: [Surface; 4] = [
    Surface::Chat,
    Surface::Notebook,
    Surface::Shell,
    Surface::Code,
];

/// The four places a turn can be spoken in, on one core, each with what a
/// system prompt can hold after its opening: custom instructions, a skill,
/// the repository's own instructions, and the summary of earlier turns.
struct Surfaces {
    h: Harness,
    recorded: Recorded,
    chat: ChatTurnService,
    shell: ShellTurnService,
    code: CodeTurnService,
    notebook: String,
    repo: String,
}

impl Surfaces {
    async fn new() -> Self {
        let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Get the light one.")).await;
        let h = harness_with(vec![], Reply::Echo, 0, |_| {}).await;
        let mut descriptor = h.descriptor.clone();
        descriptor.base_url = base_url;

        let repo = h.workspace("repo");
        std::fs::write(repo.join("AGENTS.md"), "Always run cargo test.").unwrap();
        write_skill(&repo);
        let repo = repo.to_string_lossy().into_owned();
        put_section_value(
            &h.db,
            section_for_app_key("skills"),
            &json!({ "skills": { "trustedRepos": { &repo: { "trusted": true } } } }),
        )
        .unwrap();
        put_section_value(
            &h.db,
            SettingsSection::Inference,
            &json!({ "customSystemPrompt": "Answer in French." }),
        )
        .unwrap();
        put_section_value(&h.db, SettingsSection::Ui, &json!({ "deferTools": "on" })).unwrap();

        let notebook = h.user.notebook_create("Laptops", &[]).unwrap().id;
        let conversation = h.user.conversation_for_notebook(&notebook).unwrap();
        h.user
            .save_message(&conversation, "system", SUMMARY, None, None, None)
            .unwrap();

        let chat = ChatTurnService::new(h.core.clone());
        chat.set_test_descriptor(Some(descriptor.clone()));
        let shell = ShellTurnService::new(h.core.clone());
        shell.set_test_descriptor(Some(descriptor.clone()));
        let code = CodeTurnService::new(h.core.clone());
        code.set_test_descriptor(Some(descriptor));
        Self {
            h,
            recorded,
            chat,
            shell,
            code,
            notebook,
            repo,
        }
    }

    /// Run one turn in a fresh `name` (a notebook has the one chat), and
    /// return the request the model was sent. `spoken` is the request's
    /// field; None leaves it out.
    async fn turn(&self, surface: Surface, name: &str, spoken: Option<bool>) -> Value {
        let mut rx = self.h.core.events.subscribe();
        let history = json!([
            { "role": "system", "content": SUMMARY },
            { "role": "user", "content": "And the speakers?" },
            { "role": "assistant", "content": "The small one." }
        ]);
        let with_spoken = |mut req: Value| {
            if let Some(spoken) = spoken {
                req["spoken"] = json!(spoken);
            }
            req
        };
        let session = match surface {
            Surface::Chat => {
                let user = &self.h.user;
                user.create_conversation(name, "Laptops").unwrap();
                user.save_message(name, "system", SUMMARY, None, None, None)
                    .unwrap();
                let req = with_spoken(json!({
                    "conversationId": name,
                    "content": WORDS,
                    "workdir": self.repo,
                    "deepResearch": true,
                    "maxIterations": 7,
                }));
                let req = serde_json::from_value(req).unwrap();
                let ack = self.chat.send_turn(req, None, None).unwrap();
                ack.conversation_id
            }
            Surface::Notebook => {
                let ack = self
                    .chat
                    .send_notebook_turn(
                        &self.notebook,
                        NotebookMessage {
                            content: WORDS.into(),
                            spoken: spoken.unwrap_or(false),
                        },
                        None,
                        None,
                        Default::default(),
                        TurnCaller::window(),
                    )
                    .unwrap();
                ack.conversation_id
            }
            Surface::Shell => {
                let req = with_spoken(json!({
                    "sessionId": name,
                    "content": WORDS,
                    "cwd": self.repo,
                    "osName": "linux",
                    "shellKind": "fish",
                    "projectInstructions": "PROJECT INSTRUCTIONS:\nRun make check.",
                    "history": history,
                }));
                let req = serde_json::from_value(req).unwrap();
                self.shell.send_turn(req, None).unwrap().session_id
            }
            Surface::Code => {
                let req = with_spoken(json!({
                    "sessionId": name,
                    "repoRoot": self.repo,
                    "content": WORDS,
                    "customInstructions": "Keep the tests green.",
                    "maxIterations": 7,
                    "history": history,
                }));
                let req = serde_json::from_value(req).unwrap();
                self.code.send_turn(req, None, None).unwrap().session_id
            }
        };
        end_of(&mut rx, &session).await.expect("the turn answers");
        let sent = self.recorded.lock().unwrap().last().unwrap().clone();
        sent
    }
}

fn write_skill(repo: &Path) {
    let dir = repo.join(".agents/skills/packing");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: packing\ndescription: Pack a laptop for a trip.\n---\nUse a sleeve.\n",
    )
    .unwrap();
}

/// How `session`'s turn ends: `Err` with the words of its `TurnError`, and
/// whether that says it was cancelled.
async fn end_of(rx: &mut EventReceiver, session: &str) -> Result<(), (String, bool)> {
    for _ in 0..500 {
        while let Some(ev) = rx.try_recv() {
            match ev.event {
                CoreEvent::TurnComplete { session_id, .. } if session_id == session => {
                    return Ok(())
                }
                CoreEvent::TurnError {
                    session_id,
                    message,
                    cancelled,
                    ..
                } if session_id == session => return Err((message, cancelled)),
                _ => {}
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the turn of {session} never ended");
}

fn system_prompt(request: &Value) -> &str {
    request["messages"][0]["content"].as_str().unwrap()
}

/// All of a request but its messages: the tools, the limits, the thinking.
fn without_messages(request: &Value) -> Value {
    let mut rest = request.clone();
    rest.as_object_mut().unwrap().remove("messages");
    rest
}

#[tokio::test]
async fn a_spoken_turns_prompt_ends_with_the_hint_and_nothing_else_changes() {
    let s = Surfaces::new().await;
    for surface in SURFACES {
        let absent = s.turn(surface, "absent", None).await;
        let typed = s.turn(surface, "typed", Some(false)).await;
        let spoken = s.turn(surface, "spoken", Some(true)).await;
        let again = s.turn(surface, "again", Some(true)).await;

        let today = system_prompt(&absent);
        assert!(!today.contains(SPOKEN_REPLY_HINT), "{surface:?}: {today}");
        assert!(today.ends_with(SUMMARY), "{surface:?}: {today}");
        assert_eq!(system_prompt(&typed), today, "{surface:?}");
        assert_eq!(
            system_prompt(&spoken),
            format!("{today}\n\n{SPOKEN_REPLY_HINT}"),
            "{surface:?}"
        );
        // The same on every turn, so the model server's cache holds.
        assert_eq!(system_prompt(&again), system_prompt(&spoken));
        for other in [&typed, &spoken] {
            assert_eq!(
                without_messages(other),
                without_messages(&absent),
                "{surface:?}"
            );
        }
        // The model is sent the user's words, and no more.
        let last = spoken["messages"].as_array().unwrap().last().unwrap();
        assert_eq!(last["content"], WORDS, "{surface:?}");
    }
}

#[tokio::test]
async fn with_whole_replies_read_a_spoken_turn_is_told_so_and_a_typed_one_nothing() {
    let s = Surfaces::new().await;
    for surface in SURFACES {
        let before = s.turn(surface, "before", None).await;
        let read_all = |on: bool| {
            let choice = json!({ "conversationReadAll": on });
            put_section_value(&s.h.db, SettingsSection::Media, &choice).unwrap();
        };
        read_all(true);
        let typed = s.turn(surface, "typed", Some(false)).await;
        let spoken = s.turn(surface, "spoken", Some(true)).await;
        read_all(false);

        let today = system_prompt(&before);
        assert_eq!(system_prompt(&typed), today, "{surface:?}");
        assert_eq!(
            system_prompt(&spoken),
            format!("{today}\n\n{WHOLE_REPLY_HINT}"),
            "{surface:?}"
        );
        assert_eq!(
            without_messages(&spoken),
            without_messages(&before),
            "{surface:?}"
        );
    }
}

#[tokio::test]
async fn nothing_a_spoken_turn_leaves_behind_has_the_hint() {
    let s = Surfaces::new().await;
    for surface in SURFACES {
        s.turn(surface, "spoken", Some(true)).await;
    }
    // The answer is saved just after the turn's end is told.
    let notebook = s.h.user.conversation_for_notebook(&s.notebook).unwrap();
    for conversation in ["spoken", notebook.as_str()] {
        let said = || {
            let messages = s.h.user.get_conversation(conversation).unwrap().messages;
            messages.into_iter().map(|m| m.content).collect::<Vec<_>>()
        };
        common::wait_until("the answer is saved", || said().len() == 3).await;
        assert_eq!(said(), [SUMMARY, WORDS, "Get the light one."]);
    }
    // The Shell and Code keep their own threads, from what the turn added.
    let shell = s.shell.turn_outcome(None, "spoken").unwrap().added;
    let code = s.code.turn_outcome("spoken").unwrap().added;
    for added in [shell, code] {
        let said: Vec<_> = added.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(said, ["Get the light one."]);
    }
    // Nor is it in any file, where the user's words are.
    let on_disk = |text: &str| {
        files_under(s.h.dir.path()).iter().any(|file| {
            let bytes = std::fs::read(file).unwrap();
            bytes.windows(text.len()).any(|w| w == text.as_bytes())
        })
    };
    assert!(on_disk(WORDS));
    assert!(!on_disk(&SPOKEN_REPLY_HINT[..48]));
}

fn files_under(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.path().is_dir() {
            files.extend(files_under(&entry.path()));
        } else {
            files.push(entry.path());
        }
    }
    files
}

/// A Chat service whose model is at `base_url` and answers one request at a
/// time.
async fn chat_on(base_url: String) -> (Harness, ChatTurnService) {
    let h = harness_with(vec![], Reply::Echo, 0, |_| {}).await;
    let mut descriptor = h.descriptor.clone();
    descriptor.base_url = base_url;
    descriptor.parallel_slots = Some(1);
    let chat = ChatTurnService::new(h.core.clone());
    chat.set_test_descriptor(Some(descriptor));
    (h, chat)
}

fn send(chat: &ChatTurnService, conversation: &str) {
    let req = json!({ "conversationId": conversation, "content": WORDS });
    chat.send_turn(serde_json::from_value(req).unwrap(), None, None)
        .unwrap();
}

/// Wait for an event of `session`'s that `is` accepts.
async fn until(rx: &mut EventReceiver, what: &str, is: impl Fn(&CoreEvent) -> bool) {
    common::wait_until(what, || {
        std::iter::from_fn(|| rx.try_recv()).any(|ev| is(&ev.event))
    })
    .await;
}

#[tokio::test]
async fn a_turn_cancelled_while_it_is_queued_says_so() {
    // The first turn holds the model's one slot.
    let (base_url, recorded) = spawn_scripted_llm_async(|_, _| async {
        tokio::time::sleep(Duration::from_secs(30)).await;
        (StatusCode::OK, sse_text("Late."))
    })
    .await;
    let (h, chat) = chat_on(base_url).await;
    let mut rx = h.core.events.subscribe();
    send(&chat, "first");
    common::wait_until("the first turn is asked", || {
        recorded.lock().unwrap().len() == 1
    })
    .await;
    send(&chat, "second");
    until(
        &mut rx,
        "the second turn starts",
        |ev| matches!(ev, CoreEvent::ToolRoundStart { session_id, .. } if session_id == "second"),
    )
    .await;
    assert!(chat.cancel_turn("second"));

    let (message, cancelled) = end_of(&mut rx, "second").await.unwrap_err();
    assert_eq!(message, "Turn cancelled while queued");
    assert!(cancelled);
    assert_eq!(recorded.lock().unwrap().len(), 1, "it never got the slot");
    chat.cancel_turn("first");
}

#[tokio::test]
async fn a_turn_cancelled_while_it_streams_says_so() {
    use futures_util::StreamExt;
    // One word, and then nothing more.
    let app = axum::Router::new().route(
        "/v1/chat/completions",
        axum::routing::post(|| async {
            let delta = json!({ "choices": [{ "delta": { "content": "Well" } }] });
            let first = Ok::<_, std::io::Error>(format!("data: {delta}\n\n"));
            let words = futures_util::stream::iter([first]).chain(futures_util::stream::pending());
            (
                [("content-type", "text/event-stream")],
                axum::body::Body::from_stream(words),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });

    let (h, chat) = chat_on(base_url).await;
    let mut rx = h.core.events.subscribe();
    send(&chat, "c");
    until(&mut rx, "the first word", |ev| {
        matches!(ev, CoreEvent::TokenDelta { .. })
    })
    .await;
    assert!(chat.cancel_turn("c"));

    let (message, cancelled) = end_of(&mut rx, "c").await.unwrap_err();
    assert_eq!(message, "Stream cancelled");
    assert!(cancelled);
}

/// A user who stops the turn when it asks them something.
struct StopsWhenAsked(CancellationToken);

#[async_trait]
impl InteractionDelegate for StopsWhenAsked {
    async fn ask_user(
        &self,
        _: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        self.0.cancel();
        Ok("Never mind.".into())
    }
    async fn request_approval(
        &self,
        req: ApprovalRequest,
        cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        HeadlessInteractionDelegate
            .request_approval(req, cancel)
            .await
    }
    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        cancel: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        HeadlessInteractionDelegate
            .open_review_editor(req, cancel)
            .await
    }
    async fn resolve_file_conflict(
        &self,
        req: FileConflictRequest,
        cancel: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        HeadlessInteractionDelegate
            .resolve_file_conflict(req, cancel)
            .await
    }
}

#[tokio::test]
async fn a_turn_cancelled_between_its_steps_says_so() {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| {
        sse_tool("q", "ask_user_question", json!({ "question": "How big?" }))
    })
    .await;
    let (h, _) = chat_on(base_url.clone()).await;
    let mut descriptor = h.descriptor.clone();
    descriptor.base_url = base_url;
    let mut rx = h.core.events.subscribe();
    let cancel = CancellationToken::new();
    let ended = h
        .core
        .run_agent_turn(
            AgentTurnConfig::new("s", "t", descriptor),
            vec![ChatMessage::user(WORDS)],
            Arc::new(StopsWhenAsked(cancel.clone())),
            None,
            cancel,
        )
        .await;
    assert!(ended.unwrap_err().is_cancelled());

    let (message, cancelled) = end_of(&mut rx, "s").await.unwrap_err();
    assert_eq!(message, "Turn cancelled");
    assert!(cancelled);
    assert_eq!(recorded.lock().unwrap().len(), 1, "no second step");
}

/// A failure is told from a cancel by its kind, whatever its words.
#[tokio::test]
async fn a_turn_the_model_server_refuses_was_not_cancelled() {
    let why = "The request was cancelled: no such model";
    let (base_url, _) = spawn_scripted_llm_with_status(move |_, _| {
        let refusal = json!({ "error": { "message": why } });
        (StatusCode::BAD_REQUEST, refusal.to_string())
    })
    .await;
    let (h, chat) = chat_on(base_url).await;
    let mut rx = h.core.events.subscribe();
    send(&chat, "c");
    let ended = end_of(&mut rx, "c").await;
    assert_eq!(ended, Err((why.to_string(), false)));
}
