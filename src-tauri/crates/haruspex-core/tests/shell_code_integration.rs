//! Integration tests for `haruspex-core::shell` and `haruspex-core::code`
//! against a local mock `axum` SSE server.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use haruspex_core::code::{run_check_3d, CodeSendTurnRequest, CodeTurnService};
use haruspex_core::db::Database;
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::shell::{ShellSendTurnRequest, ShellTerminalState, ShellTurnService};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, ExternalToolDelegate, FileConflictDecision,
    FileConflictRequest, InteractionDelegate, JobProposalRequest, PreviewRequest,
    ReviewEditorRequest, ReviewEditorResponse, ToolOutput, UserQuestionRequest,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

type ScriptFn = Arc<dyn Fn(usize, &Value) -> String + Send + Sync>;

#[derive(Clone)]
struct MockState {
    calls: Arc<AtomicUsize>,
    recorded: Arc<Mutex<Vec<Value>>>,
    script: ScriptFn,
}

async fn mock_handler(
    State(state): State<MockState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let idx = state.calls.fetch_add(1, Ordering::SeqCst);
    state.recorded.lock().unwrap().push(body.clone());
    let sse = (state.script)(idx, &body);
    (StatusCode::OK, [("content-type", "text/event-stream")], sse)
}

async fn spawn_mock_llm(
    script: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<Value>>>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let state = MockState {
        calls: Arc::new(AtomicUsize::new(0)),
        recorded: recorded.clone(),
        script: Arc::new(script),
    };
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), recorded)
}

fn sse_text(text: &str) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "delta": { "content": text }, "finish_reason": null }] }),
        json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 15, "completion_tokens": 8, "total_tokens": 23 } })
    )
}

fn sse_tool(id: &str, name: &str, args: Value) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": id,
                        "type": "function",
                        "function": { "name": name, "arguments": serde_json::to_string(&args).unwrap() }
                    }]
                },
                "finish_reason": null
            }]
        }),
        json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] })
    )
}

fn mock_descriptor(base_url: String) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-shell-code".into(),
        calibration_key: Some("mock-sc".into()),
        context_size: 32_768,
        vision: false,
        qwen_tuning: false,
        sampling_family: None,
        discovered_sampling: None,
        reasoning_mode: ReasoningMode::None,
        reasoning_supported: false,
        reasoning_effort: None,
        allow_parallel: true,
        parallel_slots: Some(4),
        lane_model: None,
    }
}

struct ApprovalMockDelegate {
    approve: bool,
    seen_commands: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl InteractionDelegate for ApprovalMockDelegate {
    async fn ask_user(
        &self,
        _: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        Ok("yes".into())
    }
    async fn request_approval(
        &self,
        req: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        self.seen_commands.lock().unwrap().push(req.detail);
        if self.approve {
            Ok(ApprovalDecision::Approved)
        } else {
            Ok(ApprovalDecision::Denied {
                reason: Some("nope".into()),
            })
        }
    }
    async fn show_preview(&self, _: PreviewRequest) -> Result<(), String> {
        Ok(())
    }
    async fn open_review_editor(
        &self,
        req: ReviewEditorRequest,
        _: CancellationToken,
    ) -> Result<ReviewEditorResponse, String> {
        Ok(ReviewEditorResponse {
            accepted: true,
            payload: req.payload,
        })
    }
    async fn resolve_file_conflict(
        &self,
        _: FileConflictRequest,
        _: CancellationToken,
    ) -> Result<FileConflictDecision, String> {
        Ok(FileConflictDecision::Overwrite)
    }
    async fn propose_job(
        &self,
        _: JobProposalRequest,
        _: CancellationToken,
    ) -> Result<bool, String> {
        Ok(true)
    }
}

struct Mock3dDelegate;

#[async_trait]
impl ExternalToolDelegate for Mock3dDelegate {
    fn supports(&self, tool_name: &str) -> bool {
        tool_name == "render_3d_preview"
    }
    async fn execute(
        &self,
        _session_id: &str,
        _tool_name: &str,
        args: Value,
        _cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        Ok(ToolOutput::ok(format!("3d-rendered:{args}")))
    }
}

#[tokio::test]
async fn shell_turn_approves_command_and_injects_terminal_note_and_nested_guard() {
    let (base_url, recorded) = spawn_mock_llm(|idx, _| match idx {
        0 => sse_tool("sc1", "run_command", json!({ "command": "ls -la" })),
        _ => sse_text("Listed directory."),
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&dir.path().join("shell.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = ShellTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));

    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut rx = core.events.subscribe();

    svc.send_turn(
        ShellSendTurnRequest {
            session_id: "sh-1".into(),
            content: "list files".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
            os_name: "linux".into(),
            shell_kind: "fish".into(),
            full_access: true,
            terminal_state: Some(ShellTerminalState {
                cwd: Some("/srv".into()),
                foreground_process: Some("ssh prod".into()),
                last_exit_code: Some(0),
                ..Default::default()
            }),
            history: None,
            images: None,
        },
        Some(Arc::new(ApprovalMockDelegate {
            approve: true,
            seen_commands: seen.clone(),
        })),
    )
    .unwrap();

    // Wait for TurnComplete.
    let mut done = false;
    for _ in 0..100 {
        while let Some(ev) = rx.try_recv() {
            if matches!(ev.event, CoreEvent::TurnComplete { ref session_id, .. } if session_id == "sh-1")
            {
                done = true;
            }
        }
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(done);
    assert_eq!(seen.lock().unwrap().as_slice(), &["ls -la"]);

    let req0 = &recorded.lock().unwrap()[0];
    let sys = req0["messages"][0]["content"].as_str().unwrap();
    let usr = req0["messages"][1]["content"].as_str().unwrap();
    assert!(sys.contains("set VAR val"));
    assert!(usr.contains("[Terminal state]"));
    assert!(usr.contains("nested_session: ssh"));
    // Nested ssh must exclude fs_write_text from offered tools.
    let tool_names: Vec<&str> = req0["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"run_command"));
    assert!(!tool_names.contains(&"fs_write_text"));
}

/// Record the user's answer to "trust this repository's instructions?".
fn answer_repo_trust(db: &Database, repo: &std::path::Path, trusted: bool) {
    use haruspex_core::settings::{put_section_value, section_for_app_key};
    put_section_value(
        db,
        section_for_app_key("skills"),
        &json!({ "skills": { "trustedRepos": { repo.to_string_lossy(): { "trusted": trusted } } } }),
    )
    .unwrap();
}

/// The system prompt of one Code turn in a repository whose `AGENTS.md` says
/// "Always run cargo test.", after `prepare` has had the database.
async fn code_system_prompt(prepare: impl FnOnce(&Database, &std::path::Path)) -> String {
    let (base_url, recorded) = spawn_mock_llm(|_, _| sse_text("Done.")).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("AGENTS.md"), "Always run cargo test.").unwrap();
    let db = Arc::new(Database::open(&dir.path().join("code.db")).unwrap());
    prepare(&db, dir.path());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();
    svc.send_turn(
        CodeSendTurnRequest {
            session_id: "code-trust".into(),
            repo_root: dir.path().to_string_lossy().into_owned(),
            content: "inspect repo".into(),
            thinking_enabled: Some(false),
            reasoning_effort: None,
            images: None,
            history: None,
            read_only: false,
            custom_instructions: None,
            max_iterations: None,
            title: None,
            checkpoint_at: None,
        },
        None,
        None,
    )
    .unwrap();
    for _ in 0..100 {
        let done = std::iter::from_fn(|| rx.try_recv())
            .any(|ev| matches!(ev.event, CoreEvent::TurnComplete { .. }));
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let prompt = recorded.lock().unwrap()[0]["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_string();
    prompt
}

#[tokio::test]
async fn a_repository_instructions_reach_a_code_turn_only_once_trusted() {
    let never_asked = code_system_prompt(|_, _| {}).await;
    assert!(!never_asked.contains("Always run cargo test."));

    let refused = code_system_prompt(|db, repo| answer_repo_trust(db, repo, false)).await;
    assert!(!refused.contains("Always run cargo test."));

    let trusted = code_system_prompt(|db, repo| answer_repo_trust(db, repo, true)).await;
    assert!(trusted.contains("Always run cargo test."));
}

#[tokio::test]
async fn code_turn_injects_agents_md_runs_subtask_and_check_3d() {
    let (base_url, recorded) = spawn_mock_llm(|_, _| sse_text("Code analysis complete.")).await;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("AGENTS.md"), "Always run cargo test.").unwrap();
    let db = Arc::new(Database::open(&dir.path().join("code.db")).unwrap());
    answer_repo_trust(&db, dir.path(), true);
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let desc = mock_descriptor(base_url);
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(desc.clone()));
    let mut rx = core.events.subscribe();

    svc.send_turn(
        CodeSendTurnRequest {
            session_id: "code-1".into(),
            repo_root: dir.path().to_string_lossy().into_owned(),
            content: "inspect repo".into(),
            thinking_enabled: Some(false),
            reasoning_effort: None,
            images: None,
            history: None,
            read_only: false,
            custom_instructions: None,
            max_iterations: None,
            title: None,
            checkpoint_at: None,
        },
        None,
        None,
    )
    .unwrap();

    let mut done = false;
    for _ in 0..100 {
        while let Some(ev) = rx.try_recv() {
            if matches!(ev.event, CoreEvent::TurnComplete { ref session_id, .. } if session_id == "code-1")
            {
                done = true;
            }
        }
        if done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(done);
    let sys = recorded.lock().unwrap()[0]["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(sys.contains("Always run cargo test."));

    // Parallel subtask execution.
    let sub_out = svc
        .subtasks()
        .run_subtask(
            &core,
            "sub-1".into(),
            desc,
            Some(dir.path().to_path_buf()),
            "summarize".into(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(sub_out, "Code analysis complete.");

    // delegate_3d / check_3d invokes ExternalToolDelegate("render_3d_preview").
    let preview = run_check_3d(
        &Mock3dDelegate,
        "code-1",
        json!({ "mesh": "cube" }),
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(preview.content.contains("3d-rendered"));
}

#[tokio::test]
async fn code_and_shell_preserve_history_and_code_enforces_read_only() {
    let (base_url, recorded) = spawn_mock_llm(|_, _| sse_text("Noted.")).await;

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&dir.path().join("hist.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let desc = mock_descriptor(base_url);

    let code_svc = CodeTurnService::new(core.clone());
    code_svc.set_test_descriptor(Some(desc.clone()));
    let mut rx = core.events.subscribe();

    code_svc
        .send_turn(
            CodeSendTurnRequest {
                session_id: "code-ro".into(),
                repo_root: dir.path().to_string_lossy().into_owned(),
                content: "Second question".into(),
                thinking_enabled: Some(false),
                reasoning_effort: None,
                images: None,
                history: Some(vec![
                    haruspex_core::code::turn::TurnHistoryMessage {
                        role: "user".into(),
                        content: "PRIOR_CODE_TURN".into(),
                        tool_calls: None,
                        tool_call_id: None,
                    },
                    haruspex_core::code::turn::TurnHistoryMessage {
                        role: "assistant".into(),
                        content: "PRIOR_CODE_REPLY".into(),
                        tool_calls: None,
                        tool_call_id: None,
                    },
                ]),
                read_only: true,
                custom_instructions: Some("CUSTOM_CODE_RULE".into()),
                max_iterations: Some(4),
                title: None,
                checkpoint_at: None,
            },
            None,
            None,
        )
        .unwrap();

    let mut done = false;
    for _ in 0..100 {
        while let Some(ev) = rx.try_recv() {
            if matches!(ev.event, CoreEvent::TurnComplete { ref session_id, .. } if session_id == "code-ro")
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

    let shell_svc = ShellTurnService::new(core.clone());
    shell_svc.set_test_descriptor(Some(desc));
    shell_svc
        .send_turn(
            ShellSendTurnRequest {
                session_id: "sh-hist".into(),
                content: "Follow up".into(),
                cwd: dir.path().to_string_lossy().into_owned(),
                os_name: "linux".into(),
                shell_kind: "bash".into(),
                full_access: false,
                terminal_state: None,
                history: Some(vec![haruspex_core::code::turn::TurnHistoryMessage {
                    role: "user".into(),
                    content: "PRIOR_SHELL_TURN".into(),
                    tool_calls: None,
                    tool_call_id: None,
                }]),
                images: None,
            },
            None,
        )
        .unwrap();

    let mut shell_done = false;
    for _ in 0..100 {
        while let Some(ev) = rx.try_recv() {
            if matches!(ev.event, CoreEvent::TurnComplete { ref session_id, .. } if session_id == "sh-hist")
            {
                shell_done = true;
            }
        }
        if shell_done {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(shell_done);

    let reqs = recorded.lock().unwrap();
    let code_req = &reqs[0];
    assert!(code_req["messages"][0]["content"]
        .as_str()
        .unwrap()
        .contains("CUSTOM_CODE_RULE"));
    let code_msgs_str = code_req["messages"].to_string();
    assert!(code_msgs_str.contains("PRIOR_CODE_TURN"));
    assert!(code_msgs_str.contains("PRIOR_CODE_REPLY"));
    let code_tool_names: Vec<&str> = code_req["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(
        !code_tool_names.contains(&"run_command") && !code_tool_names.contains(&"fs_write_text"),
        "read_only Code turn must omit write/exec tools, got: {code_tool_names:?}"
    );

    let shell_msgs_str = reqs[1]["messages"].to_string();
    assert!(shell_msgs_str.contains("PRIOR_SHELL_TURN"));
}

/// Wait for `session`'s turn to end, whichever way.
async fn turn_ended(rx: &mut haruspex_core::events::EventReceiver, session: &str) {
    for _ in 0..200 {
        let ended = std::iter::from_fn(|| rx.try_recv()).any(|ev| match ev.event {
            CoreEvent::TurnComplete { session_id, .. }
            | CoreEvent::TurnError { session_id, .. } => session_id == session,
            _ => false,
        });
        if ended {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the turn of {session} never ended");
}

fn code_request(session: &str, repo: &std::path::Path, content: &str) -> CodeSendTurnRequest {
    CodeSendTurnRequest {
        session_id: session.into(),
        repo_root: repo.to_string_lossy().into_owned(),
        content: content.into(),
        thinking_enabled: Some(false),
        reasoning_effort: None,
        images: None,
        history: None,
        read_only: false,
        custom_instructions: None,
        max_iterations: None,
        title: Some(format!("{session}'s session")),
        checkpoint_at: Some(4),
    }
}

/// A host that keeps the leases as the core's own does, and records what it
/// is asked to save.
#[derive(Default)]
struct RecordingWriteHost {
    leases: haruspex_core::code::LocalCodeWriteHost,
    saved: Mutex<Vec<String>>,
}

#[async_trait]
impl haruspex_core::code::CodeWriteHost for RecordingWriteHost {
    async fn take_folder(
        &self,
        folder: &std::path::Path,
        session_id: &str,
        title: &str,
        owner: &str,
    ) -> Result<(), String> {
        self.leases
            .take_folder(folder, session_id, title, owner)
            .await
    }
    async fn release_folder(&self, session_id: &str) {
        self.saved
            .lock()
            .unwrap()
            .push(format!("release {session_id}"));
        self.leases.release_folder(session_id).await;
    }
    async fn save_before(
        &self,
        session: &str,
        turn_at: i64,
        _: &std::path::Path,
        paths: &[String],
    ) {
        self.saved
            .lock()
            .unwrap()
            .push(format!("before {session}@{turn_at} {}", paths.join(",")));
    }
    async fn note_after(&self, session: &str, turn_at: i64, _: &std::path::Path, paths: &[String]) {
        self.saved
            .lock()
            .unwrap()
            .push(format!("after {session}@{turn_at} {}", paths.join(",")));
    }
    async fn record_changed(
        &self,
        _: &std::path::Path,
        session: &str,
        title: &str,
        files: &[String],
    ) {
        self.saved
            .lock()
            .unwrap()
            .push(format!("changed {session} ({title}) x{}", files.len()));
    }
}

#[tokio::test]
async fn a_code_turn_leaves_its_messages_and_file_changes_and_saves_files_for_rewind() {
    let (base_url, _) = spawn_mock_llm(|idx, _| match idx {
        0 => sse_tool(
            "c1",
            "fs_write_text",
            json!({ "path": "notes.txt", "content": "second draft" }),
        ),
        _ => sse_text("Rewrote the notes."),
    })
    .await;
    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    std::fs::write(repo.path().join("notes.txt"), "first draft").unwrap();
    let db = Arc::new(Database::open(&data.path().join("code.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        data.path().join("models"),
    )));
    let host = Arc::new(RecordingWriteHost::default());
    core.set_code_write_host(host.clone());
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    assert!(svc.turn_outcome("one").is_none());
    let ack = svc
        .send_turn(
            code_request("one", repo.path(), "tidy the notes"),
            None,
            None,
        )
        .unwrap();
    turn_ended(&mut rx, "one").await;
    // The turn's task ends just after its last event.
    for _ in 0..100 {
        if svc.turn_outcome("one").is_some_and(|o| o.finished) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let outcome = svc.turn_outcome("one").unwrap();
    assert!(outcome.finished);
    assert_eq!(outcome.error, None);
    assert_eq!(outcome.stop_reason, None);
    assert!(outcome.from_user.is_empty());
    assert_eq!(outcome.turn_id, ack.turn_id);
    let roles: Vec<&str> = outcome.added.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, ["assistant", "tool", "assistant"]);
    // The call as the model made it, arguments and all.
    let call = &outcome.added[0].tool_calls.as_ref().unwrap()[0];
    assert_eq!(call.id, "c1");
    assert_eq!(call.function.name, "fs_write_text");
    assert_eq!(
        serde_json::from_str::<Value>(&call.function.arguments).unwrap(),
        json!({ "path": "notes.txt", "content": "second draft" })
    );
    assert_eq!(outcome.added[1].tool_call_id.as_deref(), Some("c1"));
    assert_eq!(outcome.added[2].content, "Rewrote the notes.");
    // What the file held before and after, for the diff card.
    assert_eq!(outcome.file_changes.len(), 1);
    assert_eq!(outcome.file_changes[0].path, "notes.txt");
    assert_eq!(
        outcome.file_changes[0].before.as_deref(),
        Some("first draft")
    );
    assert_eq!(
        outcome.file_changes[0].after.as_deref(),
        Some("second draft")
    );
    // Saved under the turn's opening message, told to the others, and the
    // folder given back.
    assert_eq!(
        *host.saved.lock().unwrap(),
        [
            "before one@4 notes.txt",
            "after one@4 notes.txt",
            "changed one (one's session) x1",
            "release one",
        ]
    );
}

#[tokio::test]
async fn a_second_session_cannot_write_a_folder_another_is_writing() {
    let (base_url, _) = spawn_mock_llm(|idx, _| match idx {
        0 => sse_tool(
            "c1",
            "fs_write_text",
            json!({ "path": "notes.txt", "content": "mine" }),
        ),
        _ => sse_text("Done."),
    })
    .await;
    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&data.path().join("code.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        data.path().join("models"),
    )));
    // Another session holds the folder: a turn in a window, say.
    core.code_write_host()
        .take_folder(repo.path(), "other", "Refactor", "main")
        .await
        .unwrap();
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    svc.send_turn(
        code_request("two", repo.path(), "write the notes"),
        None,
        None,
    )
    .unwrap();
    turn_ended(&mut rx, "two").await;

    let outcome = svc.turn_outcome("two").unwrap();
    assert_eq!(
        outcome.added[1].content,
        "Error: Another session (Refactor) is editing this folder right now; wait for it to finish, or work in a worktree."
    );
    assert!(!repo.path().join("notes.txt").exists());
    assert!(outcome.file_changes.is_empty());
}
