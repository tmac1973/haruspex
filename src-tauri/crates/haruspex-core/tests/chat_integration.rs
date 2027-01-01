//! Integration tests for `haruspex-core::chat` against a local mock `axum`
//! SSE server. Memory has its own: `memory_integration.rs`.

mod common;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::chat::turn::NotebookMessage;
use haruspex_core::chat::{ChatSendTurnRequest, ChatTurnService};
use haruspex_core::db::InstanceDb;
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, ExternalToolDelegate, FileConflictDecision,
    FileConflictRequest, InteractionDelegate, ReviewEditorRequest, ReviewEditorResponse,
    ToolOutput, UserQuestionRequest,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::sse::{spawn_scripted_llm, spawn_scripted_llm_async, sse_text, sse_tool};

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
        vision: false,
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

struct TestExternalDelegate;

#[async_trait]
impl ExternalToolDelegate for TestExternalDelegate {
    fn supports(&self, tool_name: &str) -> bool {
        tool_name == "run_python" || tool_name == "build_pptx"
    }

    async fn execute(
        &self,
        _session_id: &str,
        tool_name: &str,
        args: Value,
        _cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        Ok(ToolOutput::ok(format!("ext({tool_name}): {args}")))
    }
}

struct TestInteractionDelegate {}

#[async_trait]
impl InteractionDelegate for TestInteractionDelegate {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _cancel: CancellationToken,
    ) -> Result<String, String> {
        Ok(format!("User answered: {}", req.question))
    }
    async fn request_approval(
        &self,
        _req: ApprovalRequest,
        _cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }
    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        _cancel: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        Ok(ReviewEditorResponse {
            accepted: true,
            payload: req.payload,
        })
    }
    async fn resolve_file_conflict(
        &self,
        _req: FileConflictRequest,
        _cancel: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        Ok(FileConflictDecision::Overwrite)
    }
}

#[tokio::test]
async fn chat_turn_streams_persists_and_invokes_delegates() {
    let (base_url, recorded) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool("c1", "run_python", json!({ "code": "print('chart')" })),
        1 => sse_tool("c2", "ask_user_question", json!({ "question": "Color?" })),
        _ => sse_text("All done with your chart!"),
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("chat.db")).unwrap());
    haruspex_core::db::UserDb::open(&dir.path().join("chat.db"))
        .unwrap()
        .insert_memory(
            "User prefers dark mode charts",
            "preference",
            &[],
            "none",
            None,
            "manual",
            100,
        )
        .unwrap();

    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    core.set_external_delegate(Some(Arc::new(TestExternalDelegate)));
    core.set_desktop_interaction_delegate(Some(Arc::new(TestInteractionDelegate {})));

    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    let ack = svc
        .send_turn(
            ChatSendTurnRequest {
                user_id: None,
                denied_tools: Default::default(),
                command_reach: Default::default(),
                conversation_id: "conv-1".into(),
                content: "Make a dark mode chart".into(),
                workdir: None,
                thinking_enabled: Some(false),
                reasoning_effort: None,
                custom_instructions: None,
                images: None,
                max_iterations: None,
                deep_research: None,
                spoken: None,
            },
            None,
            None,
        )
        .unwrap();
    assert_eq!(ack.conversation_id, "conv-1");

    // Wait for assistant message to be committed.
    for _ in 0..100 {
        let conv = core.scopes.local().db.get_conversation("conv-1").unwrap();
        if conv.messages.iter().any(|m| m.role == "assistant") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let conv = core.scopes.local().db.get_conversation("conv-1").unwrap();
    assert_eq!(conv.messages.len(), 2);
    assert_eq!(conv.messages[1].content, "All done with your chart!");

    // A core with no embedder recalls nothing: memory is off.
    let first = recorded.lock().unwrap()[0].to_string();
    assert!(!first.contains("User prefers dark mode charts"));
    assert!(!first.contains("\"remember_this\""));

    // Verify TurnComplete event fired.
    let mut saw_complete = false;
    while let Some(ev) = rx.try_recv() {
        if matches!(ev.event, CoreEvent::TurnComplete { ref session_id, .. } if session_id == "conv-1")
        {
            saw_complete = true;
        }
    }
    assert!(saw_complete);
}

#[tokio::test]
async fn an_ephemeral_turn_stops_when_cancelled_by_its_request_id() {
    // A model that takes the request and never answers.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((sock, _)) = listener.accept().await {
            held.push(sock);
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("eph.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = Arc::new(ChatTurnService::new(core));
    svc.set_test_descriptor(Some(mock_descriptor(format!("http://{addr}"))));
    assert!(!svc.cancel_ephemeral("draft-1"), "nothing runs yet");

    let run = {
        let svc = svc.clone();
        tokio::spawn(async move {
            svc.run_ephemeral(haruspex_core::chat::CoreEphemeralTurnRequest {
                system_prompt: "Write a reply.".into(),
                user_message: "Hi".into(),
                max_tokens: None,
                thinking_enabled: Some(false),
                max_iterations: Some(1),
                force_final_tool: None,
                override_tools: None,
                request_id: Some("draft-1".into()),
            })
            .await
        })
    };
    let mut cancelled = false;
    for _ in 0..100 {
        if svc.cancel_ephemeral("draft-1") {
            cancelled = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(cancelled, "the running turn was found by its id");
    let res = tokio::time::timeout(Duration::from_secs(5), run)
        .await
        .expect("the turn ends once cancelled")
        .unwrap();
    assert!(res.is_err(), "a cancelled turn gives no reply");
    assert!(!svc.cancel_ephemeral("draft-1"), "its entry is gone");
}

/// A core on a file with one chat, `conv-c`, of `turns` questions and answers
/// of about `bytes` each. Every answer has a step.
fn long_chat(
    turns: usize,
    bytes: usize,
) -> (
    tempfile::TempDir,
    Arc<HaruspexCore>,
    haruspex_core::db::UserDb,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("compact.db");
    let db = Arc::new(InstanceDb::open(&path).unwrap());
    // The desktop user's chats, in the same file.
    let user = haruspex_core::db::UserDb::open(&path).unwrap();
    user.create_conversation("conv-c", "Compact test").unwrap();
    for i in 0..turns {
        for (role, text, steps) in [
            ("user", format!("question {i} "), None),
            (
                "assistant",
                format!("answer {i} "),
                Some(r#"[{"id":"s","toolName":"web_search","query":"q","status":"done"}]"#),
            ),
        ] {
            let text = text + &"a ".repeat(bytes / 2);
            user.save_message("conv-c", role, &text, None, None, steps)
                .unwrap();
        }
    }
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    (dir, core, user)
}

#[tokio::test]
async fn a_summary_joins_the_chat_and_every_message_and_step_stays() {
    let (dir, core, user) = long_chat(10, 400);
    let meanwhile = haruspex_core::db::UserDb::open(&dir.path().join("compact.db")).unwrap();
    let (base_url, _) = spawn_scripted_llm(move |_, _| {
        // Sent from another window while the summary is written.
        meanwhile
            .save_message("conv-c", "user", "one more", None, None, None)
            .unwrap();
        sse_text("They talked.")
    })
    .await;
    let svc = ChatTurnService::new(core);
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));

    let summary = svc.compact_conversation("conv-c", None).await.unwrap();
    // As the window recognises one (`agent/summaryMessage.ts`).
    assert_eq!(summary, "[Earlier conversation summary]\nThey talked.");

    let messages = user.get_conversation("conv-c").unwrap().messages;
    let (summaries, said): (Vec<_>, Vec<_>) = messages.iter().partition(|m| m.role == "system");
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].content, summary);
    assert_eq!(said.len(), 21);
    assert_eq!(said[20].content, "one more");
    assert!(said[..20]
        .iter()
        .all(|m| m.steps.is_some() == (m.role == "assistant")));
}

/// Send "and now?" in `conv-c` and wait for the turn to end.
async fn send_next(svc: &ChatTurnService) {
    let req: ChatSendTurnRequest =
        serde_json::from_value(json!({ "conversationId": "conv-c", "content": "and now?" }))
            .unwrap();
    let ack = svc.send_turn(req, None, None).unwrap();
    while svc.turn_running("conv-c", &ack.turn_id) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn the_next_turn_is_told_the_user_stopped_the_one_before_it_answered() {
    let (_dir, core, user) = long_chat(1, 20);
    let (base_url, recorded) = spawn_scripted_llm_async(|idx, _| async move {
        if idx == 0 {
            // Still thinking when the user stops it.
            std::future::pending::<()>().await;
        }
        (axum::http::StatusCode::OK, sse_text("Done."))
    })
    .await;
    let svc = ChatTurnService::new(core);
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));

    let req: ChatSendTurnRequest = serde_json::from_value(
        json!({ "conversationId": "conv-c", "content": "run the long build" }),
    )
    .unwrap();
    svc.send_turn(req, None, None).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while recorded.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(svc.cancel_turn("conv-c"));
        while svc.conversation_busy("conv-c") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the stopped turn ends");
    send_next(&svc).await;
    send_next(&svc).await;

    let sent: Vec<String> = recorded
        .lock()
        .unwrap()
        .iter()
        .map(|body| {
            let messages = body["messages"].as_array().unwrap();
            messages.last().unwrap()["content"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(sent.len(), 3);
    // The first followed an answer, and so did the last.
    assert_eq!(sent[0], "run the long build");
    assert!(
        sent[1].starts_with("[Note from Haruspex] Your previous turn ended before you answered"),
        "{}",
        sent[1]
    );
    assert!(sent[1].ends_with("\n\nand now?"), "{}", sent[1]);
    assert_eq!(sent[2], "and now?");
    // The chat keeps what was typed.
    let saved = user.get_conversation("conv-c").unwrap().messages;
    assert!(saved.iter().all(|m| !m.content.contains("Note from")));
}

fn is_summary_request(body: &Value) -> bool {
    body["messages"][1]["content"]
        .as_str()
        .is_some_and(|text| text.contains("<transcript>"))
}

#[tokio::test]
async fn a_chat_that_nearly_fills_the_window_is_summarised_before_the_next_answer() {
    let (_dir, core, user) = long_chat(40, 2_000);
    let (base_url, recorded) = spawn_scripted_llm(|_, body| {
        if is_summary_request(body) {
            sse_text("They asked forty things.")
        } else {
            sse_text("Sure.")
        }
    })
    .await;
    let mut descriptor = mock_descriptor(base_url);
    descriptor.context_size = 32_768;
    let svc = ChatTurnService::new(core);
    svc.set_test_descriptor(Some(descriptor));
    send_next(&svc).await;

    let calls = recorded.lock().unwrap().clone();
    let summaries = calls.iter().filter(|b| is_summary_request(b)).count();
    assert!(summaries > 1, "too long for one request: {summaries}");
    let asked = calls.last().unwrap()["messages"].as_array().unwrap();
    let system = asked[0]["content"].as_str().unwrap();
    assert!(system.contains("[Earlier conversation summary]\nThey asked forty things."));
    // One system message: some models' templates refuse a second.
    assert!(asked[1..].iter().all(|m| m["role"] != "system"));
    assert_eq!(asked[1]["role"], "user");
    let sent = json!(asked).to_string();
    assert!(!sent.contains("question 0 ") && sent.contains("question 39 "));
    assert!(!sent.contains("Older messages were dropped"));

    let messages = user.get_conversation("conv-c").unwrap().messages;
    assert_eq!(messages.iter().filter(|m| m.role != "system").count(), 82);
    assert_eq!(messages.last().unwrap().content, "Sure.");

    // The next turn goes on from that summary, without another.
    send_next(&svc).await;
    let calls = recorded.lock().unwrap().clone();
    assert_eq!(calls.len(), summaries + 2);
    assert!(calls.last().unwrap()["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("They asked forty things."));
}

#[tokio::test]
async fn a_chat_answers_without_a_summary_when_there_is_room_or_none_can_be_made() {
    // Room for all of it.
    let (_dir, core, _user) = long_chat(6, 400);
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Sure.")).await;
    let svc = ChatTurnService::new(core);
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    send_next(&svc).await;
    assert_eq!(recorded.lock().unwrap().len(), 1);

    // The summary's request fails: the turn still answers.
    let (_dir, core, user) = long_chat(40, 2_000);
    let (base_url, _) = common::sse::spawn_scripted_llm_with_status(|_, body| {
        if is_summary_request(body) {
            (axum::http::StatusCode::BAD_REQUEST, "{}".into())
        } else {
            (axum::http::StatusCode::OK, sse_text("Sure."))
        }
    })
    .await;
    let mut descriptor = mock_descriptor(base_url);
    descriptor.context_size = 32_768;
    let mut rx = core.events.subscribe();
    let svc = ChatTurnService::new(core);
    svc.set_test_descriptor(Some(descriptor));
    send_next(&svc).await;
    let messages = user.get_conversation("conv-c").unwrap().messages;
    assert_eq!(messages.len(), 82);
    assert_eq!(messages.last().unwrap().content, "Sure.");
    // The chat shows this line as it is.
    let mut said = Vec::new();
    while let Some(ev) = rx.try_recv() {
        if let CoreEvent::ContextManaged { kind, detail, .. } = ev.event {
            if kind == "fit" {
                said.push(detail);
            }
        }
    }
    assert_eq!(
        said,
        ["Left out the oldest messages to fit the model's context."]
    );
}

#[tokio::test]
async fn chat_turn_decodes_multimodal_respects_custom_prompt_and_memory_flag() {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Checked image.")).await;

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("chat_mm.db")).unwrap());
    haruspex_core::db::UserDb::open(&dir.path().join("chat_mm.db"))
        .unwrap()
        .insert_memory(
            "SECRET_SHOULD_NOT_RECALL",
            "fact",
            &[],
            "none",
            None,
            "manual",
            100,
        )
        .unwrap();
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Inference,
        &json!({ "customSystemPrompt": "ALWAYS_ANSWER_PIRATE" }),
    )
    .unwrap();
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Integrations,
        &json!({ "memoryEnabled": false }),
    )
    .unwrap();

    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    svc.send_turn(
        ChatSendTurnRequest {
            user_id: None,
            denied_tools: Default::default(),
            command_reach: Default::default(),
            conversation_id: "conv-mm".into(),
            content: "Describe this".into(),
            workdir: None,
            thinking_enabled: Some(false),
            reasoning_effort: None,
            custom_instructions: None,
            images: Some(vec!["data:image/png;base64,iVBORw0KGgo=".into()]),
            max_iterations: Some(3),
            deep_research: Some(false),
            spoken: None,
        },
        None,
        None,
    )
    .unwrap();

    let mut done = false;
    for _ in 0..100 {
        while let Some(ev) = rx.try_recv() {
            if matches!(ev.event, CoreEvent::TurnComplete { ref session_id, .. } if session_id == "conv-mm")
            {
                done = true;
            }
        }
        if done {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(done);

    {
        let reqs = recorded.lock().unwrap();
        let sys = reqs[0]["messages"][0]["content"].as_str().unwrap_or("");
        assert!(sys.contains("ALWAYS_ANSWER_PIRATE"));
        assert!(!sys.contains("SECRET_SHOULD_NOT_RECALL"));
        let user_content = &reqs[0]["messages"][1]["content"];
        assert!(
            user_content.is_array(),
            "multimodal user message must be sent as content array, got: {user_content}"
        );
        let parts = user_content.as_array().unwrap();
        assert!(parts.iter().any(|p| p["type"] == "image_url"));
    }

    // Verify core ephemeral turn works through ChatTurnService.
    let eph = svc
        .run_ephemeral(haruspex_core::chat::CoreEphemeralTurnRequest {
            system_prompt: "Be brief.".into(),
            user_message: "Say hi".into(),
            max_tokens: Some(32),
            thinking_enabled: Some(false),
            max_iterations: Some(1),
            force_final_tool: None,
            override_tools: None,
            request_id: None,
        })
        .await
        .unwrap();
    assert_eq!(eph.final_text, "Checked image.");
}

/// Run one chat turn against a model that answers at once, and return the
/// request it was sent.
async fn first_request(
    req: ChatSendTurnRequest,
    host: haruspex_core::agent::HostTurnOptions,
) -> Value {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Done.")).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("chat_host.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();
    let conversation = req.conversation_id.clone();
    svc.send_turn_as_host(req, None, None, host).unwrap();

    for _ in 0..100 {
        while let Some(ev) = rx.try_recv() {
            if matches!(ev.event, CoreEvent::TurnComplete { ref session_id, .. } if *session_id == conversation)
            {
                return recorded.lock().unwrap()[0].clone();
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the turn never completed");
}

fn plain_request(conversation_id: &str, deep_research: bool) -> ChatSendTurnRequest {
    ChatSendTurnRequest {
        user_id: None,
        denied_tools: Default::default(),
        command_reach: Default::default(),
        conversation_id: conversation_id.into(),
        content: "Compare the two".into(),
        workdir: None,
        thinking_enabled: Some(false),
        reasoning_effort: None,
        custom_instructions: None,
        images: None,
        max_iterations: None,
        deep_research: Some(deep_research),
        spoken: None,
    }
}

fn offered_tools(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn deep_research_reads_sources_with_research_url_and_is_told_to() {
    let normal = first_request(plain_request("conv-normal", false), Default::default()).await;
    let tools = offered_tools(&normal);
    assert!(tools.contains(&"fetch_url".to_string()));
    assert!(!normal["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("Research this thoroughly"));

    let deep = first_request(plain_request("conv-deep", true), Default::default()).await;
    let tools = offered_tools(&deep);
    assert!(tools.contains(&"research_url".to_string()));
    assert!(!tools.contains(&"fetch_url".to_string()));
    assert!(deep["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("use research_url (not fetch_url)"));
}

/// Start a notebook chat turn and wait for it to end; return every request
/// the model was sent.
async fn notebook_turn(
    script: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
    ui: impl FnOnce(&str) -> Value,
) -> (Vec<Value>, String, std::path::PathBuf, tempfile::TempDir) {
    let (base_url, recorded) = spawn_scripted_llm(script).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("notebook_chat.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    // The desktop user's scratch folders, under the data folder.
    let scratch = dir.path().join("notebook_work");
    let nb = core
        .scopes
        .local()
        .db
        .notebook_create("Speakers", &[])
        .unwrap();
    let card = haruspex_core::db::NewCard {
        kind: "text".into(),
        title: "Shortlist".into(),
        body: "JBL Flip 6 and the Soundcore Motion 300".into(),
        meta: "{}".into(),
        rows: None,
    };
    core.scopes
        .local()
        .db
        .notebook_card_add(&nb.id, None, &card, "{}")
        .unwrap();
    use haruspex_core::settings::{put_section_value, SettingsSection};
    put_section_value(&core.db, SettingsSection::Ui, &ui(&nb.id)).unwrap();
    put_section_value(
        &core.db,
        SettingsSection::Inference,
        &json!({ "customSystemPrompt": "Answer in French." }),
    )
    .unwrap();

    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();
    let ack = svc
        .send_notebook_turn(
            &nb.id,
            NotebookMessage {
                content: "What's in here?".into(),
                spoken: false,
            },
            None,
            None,
            Default::default(),
            haruspex_core::chat::turn::TurnCaller::window(),
        )
        .unwrap();
    for _ in 0..250 {
        while let Some(ev) = rx.try_recv() {
            if matches!(ev.event, CoreEvent::TurnComplete { ref session_id, .. } if *session_id == ack.conversation_id)
            {
                let sent = recorded.lock().unwrap().clone();
                return (sent, nb.id, scratch, dir);
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the notebook turn never completed");
}

fn system_text(request: &Value) -> String {
    request["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn a_notebook_turn_knows_its_notebook_works_in_its_scratch_folder_and_keeps_to_its_limit() {
    let ui = |_: &str| json!({ "notebooks": { "chatMaxIterations": 3, "chatMaxIterationsEnabled": true } });
    let (sent, id, scratch, _dir) = notebook_turn(
        |i, req| {
            if offered_tools(req).is_empty() {
                // The wrap-up call offers no tools, so it gets words.
                sse_text("Deux enceintes.")
            } else {
                sse_tool(&format!("c{i}"), "notebook_list", json!({}))
            }
        },
        ui,
    )
    .await;

    let system = system_text(&sent[0]);
    assert!(
        system.contains(&format!("notebook \"Speakers\" (id {id})")),
        "{system}"
    );
    assert!(
        system.contains("JBL Flip 6"),
        "the outline is in the prompt"
    );
    assert!(system.contains("this notebook's scratch folder"));
    assert!(
        system.contains("Answer in French."),
        "Settings' own instructions stay"
    );
    assert!(scratch.join(&id).is_dir(), "the scratch folder was made");
    // Settings → Notebooks → Max steps (3): three tool steps, then the call
    // that wraps up with no tools.
    assert_eq!(sent.len(), 4);
    assert!(offered_tools(&sent[3]).is_empty());
}

#[tokio::test]
async fn a_notebook_turn_works_in_the_folder_picked_for_it() {
    let picked = tempfile::tempdir().unwrap();
    let path = picked.path().to_string_lossy().to_string();
    let shown = path.clone();
    let ui = move |id: &str| json!({ "notebooks": { "folders": { id: path } } });
    let (sent, id, scratch, _dir) = notebook_turn(|_, _| sse_text("Two speakers."), ui).await;

    let system = system_text(&sent[0]);
    assert!(
        system.contains("one the user picked for this notebook's chat"),
        "{system}"
    );
    assert!(!system.contains("scratch folder"));
    assert!(system.contains(&shown), "the turn is told its folder");
    assert!(
        !scratch.join(&id).exists(),
        "no scratch folder when one was picked"
    );
}

/// The tool names and system prompt of one Chat turn's first request, with
/// Settings → General → Load tools when needed set to `defer`.
async fn chat_tools_with(defer: &str) -> (Vec<String>, String) {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Done.")).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("defer.db")).unwrap());
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Ui,
        &json!({ "deferTools": defer }),
    )
    .unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();
    svc.send_turn(
        ChatSendTurnRequest {
            user_id: None,
            denied_tools: Default::default(),
            command_reach: Default::default(),
            conversation_id: format!("conv-defer-{defer}"),
            content: "Hello".into(),
            workdir: Some(dir.path().to_string_lossy().into_owned()),
            thinking_enabled: Some(false),
            reasoning_effort: None,
            custom_instructions: None,
            images: None,
            max_iterations: None,
            deep_research: None,
            spoken: None,
        },
        None,
        None,
    )
    .unwrap();
    for _ in 0..100 {
        if std::iter::from_fn(|| rx.try_recv())
            .any(|ev| matches!(ev.event, CoreEvent::TurnComplete { .. }))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let body = recorded.lock().unwrap()[0].clone();
    let names = body["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let system = body["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    (names, system)
}

#[tokio::test]
async fn load_tools_when_needed_holds_back_the_guides_groups_and_nothing_else() {
    let (all, all_prompt) = chat_tools_with("off").await;
    let (held, held_prompt) = chat_tools_with("on").await;

    assert!(!all.contains(&"load_tools".to_string()));
    assert!(!all_prompt.contains("available via `load_tools`"));
    assert!(held.contains(&"load_tools".to_string()), "{held:?}");
    assert!(
        held_prompt.contains("available via `load_tools`"),
        "{held_prompt}"
    );

    // Off sends a group's tools; On holds them back and names the group.
    let group_tools = ["email_list_recent", "fs_delete", "capture_screen"];
    let sent: Vec<&str> = group_tools
        .iter()
        .copied()
        .filter(|t| all.contains(&t.to_string()))
        .collect();
    assert!(!sent.is_empty(), "{all:?}");
    for tool in &sent {
        assert!(!held.contains(&tool.to_string()), "{tool} held back");
    }
    // What the guide says is always sent stays: the guide itself, web, Python.
    for tool in ["haruspex_docs", "web_search", "fetch_url_images"] {
        assert_eq!(
            all.contains(&tool.to_string()),
            held.contains(&tool.to_string()),
            "{tool}"
        );
    }
    let line = held_prompt
        .lines()
        .find(|l| l.contains("available via `load_tools`"))
        .unwrap();
    assert!(
        !line.contains("docs") && !line.contains("memory") && !line.contains("skills"),
        "{line}"
    );
}

/// Two connected servers, as the host's MCP bridge reports them.
struct TwoServers;

#[async_trait]
impl haruspex_core::tools::McpToolBridge for TwoServers {
    fn list_tools_sync(&self) -> Vec<haruspex_core::tools::ToolDefinition> {
        [
            "notion__search",
            "notion__fetch",
            "notion__create",
            "off__ping",
        ]
        .iter()
        .map(|n| {
            haruspex_core::tools::ToolDefinition::function(
                format!("mcp__{n}"),
                "d",
                json!({ "type": "object" }),
            )
        })
        .collect()
    }
    fn tool_info(&self, name: &str) -> Option<haruspex_core::tools::mcp::McpToolInfo> {
        let (server, tool) = name.strip_prefix("mcp__")?.split_once("__")?;
        Some(haruspex_core::tools::mcp::McpToolInfo {
            server_id: server.into(),
            server_label: server.into(),
            tool_name: tool.into(),
            title: None,
            description: None,
            read_only: tool != "create",
            input_schema: json!({ "type": "object" }),
            policy: Default::default(),
        })
    }
    fn default_tools(&self, server_id: &str) -> Vec<String> {
        match server_id {
            "notion" => vec!["search".into(), "fetch".into()],
            _ => vec!["ping".into()],
        }
    }
    async fn call_round(
        &self,
        _: &str,
        _: &str,
        _: Value,
        _: Option<serde_json::Map<String, Value>>,
        _: Option<String>,
        _: bool,
    ) -> Result<haruspex_core::tools::mcp::McpRound, String> {
        Err("not called".into())
    }
}

/// Every request one Chat turn sends, with the two servers connected,
/// Settings → General → Load tools when needed at `defer`, and `host` as the
/// window's options (default: no window).
async fn mcp_turn(
    host: haruspex_core::agent::HostTurnOptions,
    defer: &str,
    script: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
) -> Vec<Value> {
    let (base_url, recorded) = spawn_scripted_llm(script).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("mcp.db")).unwrap());
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Integrations,
        &json!({ "integrations": { "mcp": { "servers": [
            { "id": "notion", "enabled": true, "setupComplete": true,
              "toolEnabled": { "fetch": false } },
            { "id": "off", "enabled": false, "setupComplete": true }
        ] } } }),
    )
    .unwrap();
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Ui,
        &json!({ "deferTools": defer }),
    )
    .unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    core.tools.set_mcp_bridge(Arc::new(TwoServers));
    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();
    svc.send_turn_as_host(plain_request("conv-mcp", false), None, None, host)
        .unwrap();
    for _ in 0..100 {
        if std::iter::from_fn(|| rx.try_recv())
            .any(|ev| matches!(ev.event, CoreEvent::TurnComplete { .. }))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let requests = recorded.lock().unwrap().clone();
    requests
}

/// The MCP tools in `request`, sorted.
fn mcp_names(request: &Value) -> Vec<String> {
    let mut names: Vec<String> = offered_tools(request)
        .into_iter()
        .filter(|n| n.starts_with("mcp__"))
        .collect();
    names.sort();
    names
}

/// The MCP tools one Chat turn's first request carries, sending every tool.
async fn chat_mcp_tools(host: haruspex_core::agent::HostTurnOptions) -> Vec<String> {
    mcp_names(&mcp_turn(host, "off", |_, _| sse_text("Done.")).await[0])
}

#[tokio::test]
async fn a_turn_no_window_started_is_offered_only_the_mcp_tools_switched_on() {
    // Search is a default; fetch is a default the user switched off; create
    // is neither; the other server is disabled.
    assert_eq!(
        chat_mcp_tools(Default::default()).await,
        ["mcp__notion__search"]
    );
    // A window's own list still decides its turns.
    let window = haruspex_core::agent::HostTurnOptions {
        mcp_tools: Some(["mcp__notion__create".to_string()].into()),
        ..Default::default()
    };
    assert_eq!(chat_mcp_tools(window).await, ["mcp__notion__create"]);
}

#[tokio::test]
async fn a_turn_that_defers_holds_each_mcp_server_back_until_it_is_loaded() {
    let requests = mcp_turn(Default::default(), "on", |turn, _| match turn {
        0 => sse_tool("c1", "load_tools", json!({ "families": ["mcp-notion"] })),
        _ => sse_text("Done."),
    })
    .await;
    assert!(requests.len() >= 2, "{} requests", requests.len());

    // Held back: listed by family, not sent.
    let first = &requests[0];
    assert!(mcp_names(first).is_empty(), "{:?}", mcp_names(first));
    assert!(offered_tools(first).contains(&"load_tools".to_string()));
    let system = first["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("mcp-notion"), "{system}");
    assert!(
        !system.contains("mcp-off"),
        "a disabled server isn't listed"
    );

    // Loaded: its schema comes back, and the next request sends it.
    let loaded = requests[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .and_then(|m| m["content"].as_str())
        .unwrap()
        .to_string();
    assert!(
        loaded.contains("Loaded family 'mcp-notion' (1 tools)"),
        "{loaded}"
    );
    assert!(loaded.contains("mcp__notion__search"), "{loaded}");
    assert!(
        !loaded.contains("mcp__notion__fetch"),
        "switched off: {loaded}"
    );
    assert_eq!(mcp_names(&requests[1]), ["mcp__notion__search"]);
}

#[tokio::test]
async fn a_users_turn_is_stamped_with_them_and_nobody_elses() {
    let (base_url, _recorded) = spawn_scripted_llm(|_, _| sse_text("Hello, Ann.")).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("chat.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    let mut req = plain_request("conv-ann", false);
    req.user_id = Some("ann".into());
    svc.send_turn(req, None, None).unwrap();
    for _ in 0..100 {
        let conv = core
            .scopes
            .get(Some("ann"))
            .unwrap()
            .db
            .get_conversation("conv-ann")
            .unwrap();
        if conv.messages.iter().any(|m| m.role == "assistant") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let mut events = Vec::new();
    while let Some(ev) = rx.try_recv() {
        events.push(ev);
    }
    // The turn's events, from start to finish, are Ann's.
    let turn: Vec<_> = events
        .iter()
        .filter(|e| {
            matches!(
                &e.event,
                CoreEvent::TokenDelta { .. } | CoreEvent::TurnComplete { .. }
            )
        })
        .collect();
    assert!(turn
        .iter()
        .any(|e| matches!(e.event, CoreEvent::TurnComplete { .. })));
    assert!(turn.iter().all(|e| e.user_id.as_deref() == Some("ann")));
    // A request from nowhere (the desktop) stamps nothing.
    core.events.publish(CoreEvent::SettingsChanged {
        section: "ui".into(),
        by: None,
    });
    assert_eq!(rx.try_recv().unwrap().user_id, None);
}

/// A background task's notice turn: core runs it in the chat and saves it,
/// so every page that has the chat open reads the same turn, once.
#[tokio::test]
async fn a_notice_turn_is_saved_into_the_chat_once() {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("The song is ready.")).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notice.db");
    let db = Arc::new(InstanceDb::open(&path).unwrap());
    let user = haruspex_core::db::UserDb::open(&path).unwrap();
    user.create_conversation("conv-n", "Songs").unwrap();
    user.save_message("conv-n", "user", "make me a song", None, None, None)
        .unwrap();
    user.save_message("conv-n", "assistant", "Started.", None, None, None)
        .unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    let notice = "Background task \"Song\" finished: Made \"Song\" (30 s, seed 1).";
    let run = || {
        svc.run_notice_turn(
            None,
            "conv-n",
            notice.into(),
            vec![],
            haruspex_core::chat::NoticePolicy::default(),
        )
    };
    assert_eq!(run().await, haruspex_core::code::NoticeEnd::Saved);

    let roles_and_text =
        |conv: haruspex_core::db::ConversationWithMessages| -> Vec<(String, String)> {
            conv.messages
                .into_iter()
                .map(|m| (m.role, m.content))
                .collect()
        };
    assert_eq!(
        roles_and_text(user.get_conversation("conv-n").unwrap()),
        [
            ("user".to_string(), "make me a song".to_string()),
            ("assistant".into(), "Started.".into()),
            ("user".into(), notice.into()),
            ("assistant".into(), "The song is ready.".into()),
        ]
    );
    // Every open page hears the turn end, and reads the chat again.
    let mut completed = false;
    while let Some(ev) = rx.try_recv() {
        if let CoreEvent::TurnComplete { session_id, .. } = ev.event {
            completed |= session_id == "conv-n";
        }
    }
    assert!(completed);

    // Asked again for the same notice once the chat has gone on: no second turn.
    assert_eq!(run().await, haruspex_core::code::NoticeEnd::Saved);
    assert_eq!(recorded.lock().unwrap().len(), 1);
    assert_eq!(user.get_conversation("conv-n").unwrap().messages.len(), 4);

    // A chat that is gone has nobody to tell.
    let end = svc
        .run_notice_turn(
            None,
            "no-such-chat",
            notice.into(),
            vec![],
            Default::default(),
        )
        .await;
    assert!(matches!(end, haruspex_core::code::NoticeEnd::Gone(_)));
}

/// With no model to answer, the notice turn fails and is tried again later;
/// the retry doesn't save the notice a second time.
#[tokio::test]
async fn a_notice_turn_that_failed_is_tried_again_without_saving_it_twice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notice-retry.db");
    let db = Arc::new(InstanceDb::open(&path).unwrap());
    let user = haruspex_core::db::UserDb::open(&path).unwrap();
    user.create_conversation("conv-r", "Songs").unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let svc = ChatTurnService::new(core.clone());
    // Nothing listens here.
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    svc.set_test_descriptor(Some(mock_descriptor(closed)));
    let notice = "Background task \"Song\" cancelled.";
    let run = || svc.run_notice_turn(None, "conv-r", notice.into(), vec![], Default::default());
    assert!(matches!(
        run().await,
        haruspex_core::code::NoticeEnd::Failed(_)
    ));

    let (base_url, _) = spawn_scripted_llm(|_, _| sse_text("Noted.")).await;
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    assert_eq!(run().await, haruspex_core::code::NoticeEnd::Saved);
    let messages = user.get_conversation("conv-r").unwrap().messages;
    let notices = messages.iter().filter(|m| m.content == notice).count();
    assert_eq!(notices, 1);
    assert_eq!(messages.last().unwrap().content, "Noted.");
}

#[tokio::test]
async fn a_chat_turn_whose_tool_panics_still_ends_and_says_why() {
    let (base_url, _) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool("h1", "haruspex_docs", json!({})),
        _ => sse_text("unreachable"),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let core = common::core_whose_tool_panics(dir.path());
    let svc = ChatTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    svc.send_turn(plain_request("conv-boom", false), None, None)
        .unwrap();
    let mut error = None;
    for _ in 0..200 {
        while let Some(ev) = rx.try_recv() {
            if let CoreEvent::TurnError {
                session_id,
                message,
                cancelled,
                ..
            } = ev.event
            {
                if session_id == "conv-boom" {
                    assert!(!cancelled, "it failed");
                    error = Some(message);
                }
            }
        }
        if error.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let error = error.expect("the chat turn never ended");
    assert!(common::says_it_panicked(&error), "got: {error}");
    for _ in 0..100 {
        if !svc.conversation_busy("conv-boom") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !svc.conversation_busy("conv-boom"),
        "a panicked turn left its chat busy"
    );
}
