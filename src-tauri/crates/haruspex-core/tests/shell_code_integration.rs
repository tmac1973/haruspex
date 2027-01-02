//! Integration tests for `haruspex-core::shell` and `haruspex-core::code`
//! against a local mock `axum` SSE server.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use haruspex_core::code::{CodeSendTurnRequest, CodeTurnService};
use haruspex_core::db::InstanceDb;
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::shell::{ShellSendTurnRequest, ShellTerminalState, ShellTurnService};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, CheckpointDecision, CheckpointRequest, FileConflictDecision,
    FileConflictRequest, InteractionDelegate, ReviewEditorRequest, ReviewEditorResponse,
    UserQuestionRequest,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::sse::{
    spawn_scripted_llm, spawn_scripted_llm_async, sse_stream, sse_text, sse_tool, text_delta, usage,
};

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
        model_reasoning: Default::default(),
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
}

#[tokio::test]
async fn shell_turn_approves_command_and_injects_terminal_note_and_nested_guard() {
    let (base_url, recorded) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool("sc1", "run_command", json!({ "command": "ls -la" })),
        _ => sse_text("Listed directory."),
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("shell.db")).unwrap());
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
            user_id: None,
            denied_tools: Default::default(),
            command_reach: Default::default(),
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
            thinking_enabled: Some(false),
            project_instructions: Some(
                "PROJECT INSTRUCTIONS:\nRun the tests with make check.".into(),
            ),
            spoken: None,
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
    // The trusted repo's instructions the window sent reach the prompt.
    assert!(sys.contains("Run the tests with make check."));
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
    // The web tools reach the model, and the prompt says to use them.
    for tool in ["web_search", "fetch_url", "research_url"] {
        assert!(tool_names.contains(&tool), "{tool}");
    }
    assert!(sys.contains("`web_search`"));
}

/// Record the user's answer to "trust this repository's instructions?".
fn answer_repo_trust(db: &InstanceDb, repo: &std::path::Path, trusted: bool) {
    record_repo_trust(db, repo, &json!({ "trusted": trusted }));
}

/// Save `record` as that answer.
fn record_repo_trust(db: &InstanceDb, repo: &std::path::Path, record: &Value) {
    use haruspex_core::settings::{put_section_value, section_for_app_key};
    put_section_value(
        db,
        section_for_app_key("skills"),
        &json!({ "skills": { "trustedRepos": { repo.to_string_lossy(): record } } }),
    )
    .unwrap();
}

/// The system prompt of one Code turn in a repository whose `AGENTS.md` says
/// "Always run cargo test.", after `prepare` has had the database.
async fn code_system_prompt(prepare: impl FnOnce(&InstanceDb, &std::path::Path)) -> String {
    let request = code_first_request(prepare).await;
    request["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The first model request of that turn.
async fn code_first_request(prepare: impl FnOnce(&InstanceDb, &std::path::Path)) -> Value {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Done.")).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("AGENTS.md"), "Always run cargo test.").unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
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
            user_id: None,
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
            name_from: None,
            spoken: None,
            shown: None,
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
    let first = recorded.lock().unwrap()[0].clone();
    first
}

/// Settings → Inference → Max response tokens (file writes) is the Code tab's.
#[tokio::test]
async fn a_code_turn_may_write_as_much_as_the_file_write_setting_says() {
    use haruspex_core::settings::{put_section_value, section_for_app_key};
    let request = code_first_request(|db, _| {
        put_section_value(
            db,
            section_for_app_key("maxResponseTokensFileWrite"),
            &json!({ "maxResponseTokens": 1024, "maxResponseTokensFileWrite": 12_000 }),
        )
        .unwrap();
    })
    .await;
    assert_eq!(request["max_tokens"], 12_000);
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

/// Started where nobody can be asked again, a turn goes without all of it:
/// the skill nobody agreed to, and the `AGENTS.md` beside it.
#[tokio::test]
async fn a_repository_that_gained_a_skill_brings_a_code_turn_nothing() {
    for (known, agreed) in [(json!(["pulled"]), true), (json!([]), false)] {
        let prompt = code_system_prompt(|db, repo| {
            let skill = repo.join(".agents/skills/pulled");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: pulled\ndescription: From a pull.\n---\nSteps.",
            )
            .unwrap();
            let record = json!({ "trusted": true, "origin": null, "skills": known });
            record_repo_trust(db, repo, &record);
        })
        .await;
        assert_eq!(prompt.contains("`pulled` (project)"), agreed, "{prompt}");
        assert_eq!(prompt.contains("Always run cargo test."), agreed);
    }
}

#[tokio::test]
async fn code_turn_injects_agents_md_and_runs_a_subtask() {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Code analysis complete.")).await;

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("AGENTS.md"), "Always run cargo test.").unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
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
            user_id: None,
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
            name_from: None,
            spoken: None,
            shown: None,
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
}

#[tokio::test]
async fn code_and_shell_preserve_history_and_code_enforces_read_only() {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Noted.")).await;

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("hist.db")).unwrap());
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
                user_id: None,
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
                name_from: None,
                spoken: None,
                shown: None,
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
                user_id: None,
                denied_tools: Default::default(),
                command_reach: Default::default(),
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
                thinking_enabled: None,
                project_instructions: None,
                spoken: None,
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
    // No tool that writes a file. `run_command` stays: each command is
    // checked with the user (`approve_command`).
    assert!(
        !code_tool_names.contains(&"fs_write_text") && !code_tool_names.contains(&"fs_edit_text"),
        "a read-only Code turn has no file-writing tools, got: {code_tool_names:?}"
    );
    assert!(code_tool_names.contains(&"run_command"));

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
        user_id: None,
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
        name_from: None,
        spoken: None,
        shown: None,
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
        _: &haruspex_core::db::UserDb,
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
    async fn note_after(
        &self,
        _: &haruspex_core::db::UserDb,
        session: &str,
        turn_at: i64,
        _: &std::path::Path,
        paths: &[String],
    ) {
        self.saved
            .lock()
            .unwrap()
            .push(format!("after {session}@{turn_at} {}", paths.join(",")));
    }
    async fn record_changed(
        &self,
        _: &haruspex_core::db::UserDb,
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
    let (base_url, _) = spawn_scripted_llm(|idx, _| match idx {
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
    let db = Arc::new(InstanceDb::open(&data.path().join("code.db")).unwrap());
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
    let (base_url, _) = spawn_scripted_llm(|idx, _| match idx {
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
    let db = Arc::new(InstanceDb::open(&data.path().join("code.db")).unwrap());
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

#[tokio::test]
async fn a_wsl_session_works_in_its_distro_through_the_share() {
    let (base_url, recorded) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool("r1", "fs_read_text", json!({ "path": "README.md" })),
        1 => sse_tool("r2", "fs_read_text", json!({ "path": "/etc/passwd" })),
        2 => sse_tool("c1", "run_command", json!({ "command": "ls" })),
        _ => sse_text("Looked around."),
    })
    .await;
    let data = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&data.path().join("code.db")).unwrap());
    // The desktop's user's tables are in the same file.
    let row = haruspex_core::db::UserDb::open(&data.path().join("code.db"))
        .unwrap()
        .create_code_session_at(
            &haruspex_core::db::types::CodeLocation {
                wsl_distro: Some("Ubuntu-24.04".into()),
                root: "/home/tim/proj".into(),
            },
            None,
            None,
        )
        .unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        data.path().join("models"),
    )));
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    // A root that isn't a Linux path can't be in the distro.
    let mut bad = code_request(&row.id, std::path::Path::new("C:/proj"), "look");
    bad.checkpoint_at = None;
    let err = svc.send_turn(bad, None, None).unwrap_err();
    assert!(
        err.contains("not a folder in the WSL distro Ubuntu-24.04"),
        "{err}"
    );

    let mut req = code_request(&row.id, std::path::Path::new("/home/tim/proj"), "look");
    req.checkpoint_at = None;
    svc.send_turn(req, None, None).unwrap();
    turn_ended(&mut rx, &row.id).await;

    let bodies = recorded.lock().unwrap().clone();
    let prompt = bodies[0]["messages"][0]["content"].as_str().unwrap();
    assert!(prompt.contains("working in repository `/home/tim/proj`"));
    assert!(prompt.contains("inside the WSL distro Ubuntu-24.04: commands run there"));
    let tool_reply = |n: usize| {
        let messages = bodies[n]["messages"].as_array().unwrap();
        messages.last().unwrap()["content"]
            .as_str()
            .unwrap()
            .to_string()
    };
    // The share isn't there off Windows; what matters is the path it names
    // is the Linux one, relative to the root.
    let read = tool_reply(1);
    assert!(read.contains("Error reading README.md"), "{read}");
    let outside = tool_reply(2);
    assert!(outside.contains("is outside '/home/tim/proj'"), "{outside}");
    // With no app to run it, a WSL command is refused, never run here.
    let ran = tool_reply(3);
    assert!(ran.contains("need the app to run them"), "{ran}");
}

#[tokio::test]
async fn a_read_subtask_cannot_write_is_told_to_report_and_its_report_is_cut() {
    let long_report = format!("src/lib.rs:1 {}", "x".repeat(4_200));
    let report = long_report.clone();
    let (base_url, recorded) = spawn_scripted_llm(move |idx, _| match idx {
        0 => sse_tool(
            "w1",
            "fs_write_text",
            json!({ "path": "notes.txt", "content": "hi" }),
        ),
        1 => sse_text("Done."),
        _ => sse_text(&report),
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let run = haruspex_core::code::subtasks::run_read_subtask(
        &core,
        "code-1",
        mock_descriptor(base_url),
        dir.path().to_path_buf(),
        "find the callers of open_pool",
        CancellationToken::new(),
    )
    .await
    .unwrap();

    assert!(
        !dir.path().join("notes.txt").exists(),
        "a read subtask wrote"
    );
    let calls = recorded.lock().unwrap().clone();
    assert_eq!(calls.len(), 3);
    // Offered no tool that writes.
    let offered: Vec<String> = calls[0]["tools"]
        .as_array()
        .map(|t| {
            t.iter()
                .filter_map(|d| d["function"]["name"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    for gone in ["fs_write_text", "fs_edit_text", "delegate"] {
        assert!(!offered.contains(&gone.to_string()), "{gone} offered");
    }
    let system = calls[0]["messages"][0]["content"].as_str().unwrap();
    assert!(system.contains("YOUR TASK:\nfind the callers of open_pool"));
    // "Done." is no report: it was asked once more.
    let last = calls[2]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(
        last["content"].as_str().unwrap(),
        haruspex_core::code::subtasks::NO_REPORT_NUDGE
    );
    assert!(!run.stopped);
    assert_eq!(run.whole.as_deref(), Some(long_report.as_str()));
    assert!(run
        .report
        .contains("[Report cut at 4,000 of 4,213 characters."));
}

#[tokio::test]
async fn a_subtasks_events_are_its_own_and_never_end_its_parents_turn() {
    let (base_url, _) =
        spawn_scripted_llm(|_, _| sse_text("src/db.rs:42 opens the pool; nothing else does."))
            .await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let mut rx = core.events.subscribe();
    let ctx = haruspex_core::tools::ToolExecContext {
        session_id: "code-1".into(),
        turn_id: "code-turn-1".into(),
        profile: haruspex_core::tools::ToolModeProfile::Code,
        pty_session: None,
        deep_research: false,
        read_only: false,
        workdir: Some(dir.path().to_path_buf()),
        db: Some(db),
        user_db: None,
        user_paths: None,
        bus: core.events.clone(),
        redactor: core.redactor.clone(),
        screen: core.screen.clone(),
        interaction: Arc::new(haruspex_core::tools::HeadlessInteractionDelegate),
        external: None,
        cancel: CancellationToken::new(),
        user_images: Vec::new(),
        user_audio: Vec::new(),
        skills: None,
        descriptor: Some(mock_descriptor(base_url)),
    };
    let out = haruspex_core::code::subtasks::execute_delegate(
        &core,
        &json!({ "task": "find who opens the pool", "label": "Pool" }),
        &ctx,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(
        out.content,
        "src/db.rs:42 opens the pool; nothing else does."
    );

    let mut completes = Vec::new();
    let mut cards = Vec::new();
    while let Some(ev) = rx.try_recv() {
        match ev.event {
            CoreEvent::TurnComplete { session_id, .. } => completes.push(session_id),
            CoreEvent::SubtaskUpdate {
                session_id,
                turn_id,
                subtask,
                ..
            } => {
                assert_eq!(session_id, "code-1");
                assert_eq!(turn_id, "code-turn-1");
                cards.push(*subtask);
            }
            _ => {}
        }
    }
    // Its card: waiting for a slot, running, then done with its report.
    let statuses: Vec<&str> = cards.iter().map(|c| c.status.as_str()).collect();
    assert_eq!(statuses, ["queued", "running", "done"]);
    let done = cards.last().unwrap();
    assert_eq!(done.label, "Pool");
    assert_eq!(done.task, "find who opens the pool");
    assert_eq!(
        done.report.as_deref(),
        Some("src/db.rs:42 opens the pool; nothing else does.")
    );
    assert!(done.started_at.is_some() && done.ended_at.is_some());
    assert_eq!(
        Some(done.session.as_str()),
        completes.first().map(String::as_str)
    );
    assert_eq!(completes.len(), 1);
    assert_ne!(
        completes[0], "code-1",
        "the subtask ended its parent's turn"
    );
    assert_eq!(
        haruspex_core::code::subtasks::subtask_parent(&completes[0]),
        Some("code-1")
    );
}

/// A stand-in for the host's git: a worktree is a copy of the folder's
/// files, a patch is the files that differ from the copy's start (as JSON),
/// and applying one clashes where the folder changed since.
#[derive(Default)]
struct FakeWorktrees {
    /// Each worktree's files as they were made.
    snapshots: Mutex<std::collections::HashMap<String, std::collections::HashMap<String, String>>>,
    discarded: Mutex<Vec<String>>,
}

fn files_in(dir: &std::path::Path) -> std::collections::HashMap<String, String> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_file())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read_to_string(e.path()).unwrap_or_default(),
            )
        })
        .collect()
}

#[async_trait]
impl haruspex_core::code::subtask_write::SubtaskWorktreeHost for FakeWorktrees {
    async fn create(
        &self,
        folder: &str,
        session_id: &str,
        _wsl: Option<&str>,
    ) -> Result<haruspex_core::code::subtask_write::SubtaskWorktree, String> {
        let path = format!("{folder}-worktrees/{session_id}-1");
        std::fs::create_dir_all(&path).unwrap();
        let files = files_in(std::path::Path::new(folder));
        for (name, text) in &files {
            std::fs::write(format!("{path}/{name}"), text).unwrap();
        }
        self.snapshots.lock().unwrap().insert(path.clone(), files);
        Ok(haruspex_core::code::subtask_write::SubtaskWorktree {
            root: path.clone(),
            path,
            base: "base".into(),
            linked: vec!["node_modules".into()],
        })
    }

    async fn diff(
        &self,
        path: &str,
        _base: &str,
        _wsl: Option<&str>,
    ) -> Result<haruspex_core::code::subtask_write::SubtaskPatch, String> {
        let start = self.snapshots.lock().unwrap()[path].clone();
        let changed: std::collections::BTreeMap<String, String> =
            files_in(std::path::Path::new(path))
                .into_iter()
                .filter(|(name, text)| start.get(name) != Some(text))
                .collect();
        Ok(haruspex_core::code::subtask_write::SubtaskPatch {
            files: changed.keys().cloned().collect(),
            patch: if changed.is_empty() {
                String::new()
            } else {
                json!({ "start": start, "changed": changed }).to_string()
            },
        })
    }

    async fn apply(
        &self,
        folder: &str,
        patch: &str,
        _wsl: Option<&str>,
    ) -> Result<haruspex_core::code::subtask_write::SubtaskApplied, String> {
        use haruspex_core::code::subtask_write::SubtaskApplied;
        let patch: Value = serde_json::from_str(patch).unwrap();
        let changed = patch["changed"].as_object().unwrap();
        let now = files_in(std::path::Path::new(folder));
        let clash: Vec<String> = changed
            .keys()
            .filter(|name| now.get(*name).map(String::as_str) != patch["start"][*name].as_str())
            .cloned()
            .collect();
        if !clash.is_empty() {
            return Ok(SubtaskApplied::Conflict {
                files: clash,
                message: "CONFLICT (content)".into(),
            });
        }
        for (name, text) in changed {
            std::fs::write(format!("{folder}/{name}"), text.as_str().unwrap()).unwrap();
        }
        Ok(SubtaskApplied::Applied {
            files: changed.keys().cloned().collect(),
        })
    }

    async fn discard(&self, path: &str, _wsl: Option<&str>) -> Result<(), String> {
        self.discarded.lock().unwrap().push(path.to_string());
        Ok(())
    }
}

/// A Code core with Settings → Code → Subtasks at Read and write, the fake
/// git, and a project folder holding `score.ts`.
fn writing_setup(
    base_url: String,
) -> (
    tempfile::TempDir,
    Arc<HaruspexCore>,
    Arc<FakeWorktrees>,
    std::path::PathBuf,
    haruspex_core::tools::ToolExecContext,
) {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::section_for_app_key("codeSubtasks"),
        &json!({ "codeSubtasks": "write" }),
    )
    .unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let git = Arc::new(FakeWorktrees::default());
    core.set_subtask_worktree_host(git.clone());
    let folder = dir.path().join("proj");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("score.ts"), "export const top = 0;\n").unwrap();
    let ctx = haruspex_core::tools::ToolExecContext {
        session_id: "code-1".into(),
        turn_id: "code-turn-1".into(),
        profile: haruspex_core::tools::ToolModeProfile::Code,
        pty_session: None,
        deep_research: false,
        read_only: false,
        workdir: Some(folder.clone()),
        db: Some(db),
        user_db: None,
        user_paths: None,
        bus: core.events.clone(),
        redactor: core.redactor.clone(),
        screen: core.screen.clone(),
        interaction: Arc::new(haruspex_core::tools::HeadlessInteractionDelegate),
        external: None,
        cancel: CancellationToken::new(),
        user_images: Vec::new(),
        user_audio: Vec::new(),
        skills: None,
        descriptor: Some(mock_descriptor(base_url)),
    };
    (dir, core, git, folder, ctx)
}

/// The child writes `score.ts` in its copy, then reports.
fn writer_script(idx: usize, _: &Value) -> String {
    match idx {
        0 => sse_tool(
            "w1",
            "fs_write_text",
            json!({ "path": "score.ts", "content": "export const top = 10;\n" }),
        ),
        _ => sse_text("score.ts now keeps the top ten; nothing else changed."),
    }
}

fn write_cards(
    rx: &mut haruspex_core::events::EventReceiver,
) -> Vec<haruspex_core::events::SubtaskCard> {
    let mut cards = Vec::new();
    while let Some(ev) = rx.try_recv() {
        if let CoreEvent::SubtaskUpdate { subtask, .. } = ev.event {
            cards.push(*subtask);
        }
    }
    cards
}

#[tokio::test]
async fn a_writing_subtask_works_in_its_own_copy_and_its_changes_are_applied() {
    let (base_url, recorded) = spawn_scripted_llm(writer_script).await;
    let (_dir, core, git, folder, ctx) = writing_setup(base_url);
    let mut rx = core.events.subscribe();
    let out = haruspex_core::code::subtasks::execute_delegate(
        &core,
        &json!({ "task": "Keep the top ten scores.", "mode": "write", "label": "scores" }),
        &ctx,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(out
        .content
        .starts_with("score.ts now keeps the top ten; nothing else changed."));
    assert!(
        out.content.ends_with(
            "Its changes are applied to the folder: score.ts. Check them before building on them."
        ),
        "{}",
        out.content
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("score.ts")).unwrap(),
        "export const top = 10;\n"
    );
    // Its copy is gone once its changes are in.
    assert_eq!(git.discarded.lock().unwrap().len(), 1);

    // It was told it writes in its own copy, sharing node_modules.
    let first = recorded.lock().unwrap()[0].clone();
    let system = first["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(system.contains("This folder is your own copy of the project"));
    assert!(system.contains("node_modules is shared with the original folder"));
    assert!(system.contains("-worktrees/code-1-1"));

    let cards = write_cards(&mut rx);
    let statuses: Vec<&str> = cards.iter().map(|c| c.status.as_str()).collect();
    assert_eq!(statuses.first(), Some(&"queued"));
    assert_eq!(statuses.last(), Some(&"done"));
    let done = cards.last().unwrap();
    assert_eq!(done.mode, "write");
    let apply = done.apply.as_ref().expect("what became of its changes");
    assert_eq!(apply.status, "applied");
    assert_eq!(apply.files, ["score.ts"]);
}

#[tokio::test]
async fn a_writing_subtask_that_clashes_keeps_its_copy_and_hands_over_the_patch() {
    let (base_url, _) = spawn_scripted_llm(writer_script).await;
    let (_dir, core, git, folder, ctx) = writing_setup(base_url);
    // The folder changes while the subtask works: before its report, the
    // parent edits the same file.
    let changing = folder.clone();
    let (base_url2, _) = spawn_scripted_llm(move |idx, body| {
        if idx == 1 {
            std::fs::write(changing.join("score.ts"), "export const top = 3;\n").unwrap();
        }
        writer_script(idx, body)
    })
    .await;
    let ctx = haruspex_core::tools::ToolExecContext {
        descriptor: Some(mock_descriptor(base_url2)),
        ..ctx
    };
    let mut rx = core.events.subscribe();
    let out = haruspex_core::code::subtasks::execute_delegate(
        &core,
        &json!({ "task": "Keep the top ten scores.", "mode": "write", "label": "scores" }),
        &ctx,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.contains("Its changes were NOT applied"),
        "{}",
        out.content
    );
    assert!(out.content.contains("(score.ts). CONFLICT (content)"));
    assert!(out.content.contains("Its copy is kept at"));
    assert!(
        out.content.contains("export const top = 10;"),
        "the patch is handed over"
    );
    // The folder keeps the parent's change, and the copy is kept.
    assert_eq!(
        std::fs::read_to_string(folder.join("score.ts")).unwrap(),
        "export const top = 3;\n"
    );
    assert!(git.discarded.lock().unwrap().is_empty());
    let apply = write_cards(&mut rx).last().unwrap().apply.clone().unwrap();
    assert_eq!(apply.status, "conflict");
    assert!(apply.worktree.unwrap().ends_with("-worktrees/code-1-1"));
}

#[tokio::test]
async fn a_writer_that_changed_nothing_is_told_once_to_make_the_change() {
    let (base_url, recorded) = spawn_scripted_llm(|idx, body| match idx {
        0 => sse_text("Let me write the module now."),
        _ => writer_script(idx - 1, body),
    })
    .await;
    let (_dir, core, _git, folder, mut ctx) = writing_setup(base_url);
    ctx.turn_id = "code-turn-reviewed".into();
    let wrote = folder.join("notes.md");
    haruspex_core::tools::file_conflict::wrote(&ctx, &wrote);
    let refused =
        || haruspex_core::tools::file_conflict::repeat_refusal(&ctx, "notes.md", &wrote).is_some();
    assert!(refused());
    let out = haruspex_core::code::subtasks::execute_delegate(
        &core,
        &json!({ "task": "Keep the top ten scores.", "mode": "write" }),
        &ctx,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(!refused(), "a subtask's report counts as a check");
    let calls = recorded.lock().unwrap().clone();
    let nudge = calls[1]["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        nudge.starts_with("You stopped before doing the task: you haven't changed any files yet.")
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("score.ts")).unwrap(),
        "export const top = 10;\n"
    );
}

#[tokio::test]
async fn mode_write_is_refused_where_it_isnt_offered() {
    let (base_url, _) = spawn_scripted_llm(writer_script).await;
    let (_dir, core, git, _folder, mut ctx) = writing_setup(base_url);
    let args = json!({ "task": "Keep the top ten scores.", "mode": "write" });
    ctx.read_only = true;
    let out = haruspex_core::code::subtasks::execute_delegate(&core, &args, &ctx).await;
    assert_eq!(
        out.content,
        "Error: This session is read-only: use mode \"read\"."
    );
    ctx.read_only = false;
    haruspex_core::settings::put_section_value(
        ctx.db.as_deref().unwrap(),
        haruspex_core::settings::section_for_app_key("codeSubtasks"),
        &json!({ "codeSubtasks": "read" }),
    )
    .unwrap();
    let out = haruspex_core::code::subtasks::execute_delegate(&core, &args, &ctx).await;
    assert!(out
        .content
        .starts_with("Error: Write subtasks are off (Settings → Code → Subtasks)"));
    assert!(git.snapshots.lock().unwrap().is_empty(), "no copy was made");
}

/// The cards published for `code-1` until one carries a notice, or 10 s.
async fn until_notice(
    rx: &mut haruspex_core::events::EventReceiver,
) -> Vec<haruspex_core::events::SubtaskCard> {
    let mut cards = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
            Ok(Some(ev)) => {
                if let CoreEvent::SubtaskUpdate { subtask, .. } = ev.event {
                    let done = subtask.notice.is_some();
                    cards.push(*subtask);
                    if done {
                        return cards;
                    }
                }
            }
            Ok(None) => break,
            Err(_) => {}
        }
    }
    panic!("no notice came: {cards:?}");
}

#[tokio::test]
async fn a_background_subtask_returns_at_once_and_outlives_its_turn() {
    let (base_url, _) =
        spawn_scripted_llm(|_, _| sse_text("src/db.rs:42 opens the pool; nothing else does."))
            .await;
    let (_dir, core, _git, _folder, ctx) = writing_setup(base_url);
    let mut rx = core.events.subscribe();
    let out = haruspex_core::code::subtasks::execute_delegate(
        &core,
        &json!({ "task": "find who opens the pool", "label": "Pool", "background": true }),
        &ctx,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(out
        .content
        .starts_with("Started subtask \"Pool\" in the background"));
    // The turn ends; the subtask runs on.
    ctx.cancel.cancel();
    let cards = until_notice(&mut rx).await;
    assert!(cards.iter().all(|c| c.background));
    let last = cards.last().unwrap();
    assert_eq!(last.status, "done");
    assert_eq!(
        last.notice.as_deref(),
        Some("Subtask \"Pool\" (done):\n\nsrc/db.rs:42 opens the pool; nothing else does.")
    );
}

#[tokio::test]
async fn a_long_background_report_is_cut_with_no_recall_and_shown_whole_on_its_card() {
    let long = format!(
        "src/db.rs:42 opens the pool. {}",
        "More detail. ".repeat(400)
    );
    let reply = long.clone();
    let (base_url, _) = spawn_scripted_llm(move |_, _| sse_text(&reply)).await;
    let (_dir, core, _git, _folder, ctx) = writing_setup(base_url);
    let mut rx = core.events.subscribe();
    let _ = haruspex_core::code::subtasks::execute_delegate(
        &core,
        &json!({ "task": "find who opens the pool", "label": "Pool", "background": true }),
        &ctx,
    )
    .await;
    ctx.cancel.cancel();
    let last = until_notice(&mut rx).await.pop().unwrap();
    assert_eq!(last.status, "done");
    let notice = last.notice.unwrap();
    // Its notice turn keeps no whole, so nothing offers to read one back.
    assert!(notice.contains("[Report cut at 4,000 of"), "{notice}");
    assert!(!notice.contains("recall_result"), "{notice}");
    assert!(!notice.contains("{recall_id}"), "{notice}");
    assert_eq!(last.report.as_deref(), Some(long.trim()));
}

#[tokio::test]
async fn a_background_subtask_stops_only_from_its_card() {
    // A model that never answers: the subtask runs until it is stopped.
    let (base_url, _) = spawn_scripted_llm(|_, _| {
        std::thread::sleep(Duration::from_secs(30));
        sse_text("late")
    })
    .await;
    let (_dir, core, _git, _folder, ctx) = writing_setup(base_url);
    let mut rx = core.events.subscribe();
    let _ = haruspex_core::code::subtasks::execute_delegate(
        &core,
        &json!({ "task": "find who opens the pool", "label": "Pool", "background": true }),
        &ctx,
    )
    .await;
    let mut id = None;
    while id.is_none() {
        if let Some(ev) = rx.recv().await {
            if let CoreEvent::SubtaskUpdate { subtask, .. } = ev.event {
                if subtask.status == "running" {
                    id = Some(subtask.id);
                }
            }
        }
    }
    assert!(haruspex_core::code::subtasks::stop_subtask(&id.unwrap()));
    let last = until_notice(&mut rx).await.pop().unwrap();
    assert_eq!(last.status, "stopped");
    assert_eq!(
        last.notice.as_deref(),
        Some("Subtask \"Pool\" was stopped by the user; do not start it again.")
    );
}

#[tokio::test]
async fn a_subtask_stopped_from_its_card_tells_the_agent_not_to_start_it_again() {
    let (base_url, _) = spawn_scripted_llm(|_, _| {
        std::thread::sleep(Duration::from_secs(30));
        sse_text("late")
    })
    .await;
    let (_dir, core, _git, _folder, ctx) = writing_setup(base_url);
    let mut rx = core.events.subscribe();
    let stop = async {
        loop {
            if let Some(ev) = rx.recv().await {
                if let CoreEvent::SubtaskUpdate { subtask, .. } = ev.event {
                    if subtask.status == "running" {
                        assert!(haruspex_core::code::subtasks::stop_subtask(&subtask.id));
                        return;
                    }
                }
            }
        }
    };
    let args = json!({ "task": "find who opens the pool", "label": "Pool" });
    let (out, ()) = tokio::join!(
        haruspex_core::code::subtasks::execute_delegate(&core, &args, &ctx),
        stop
    );
    assert!(
        out.content
            .starts_with("Subtask \"Pool\" was stopped by the user; do not start it again."),
        "{}",
        out.content
    );
}

#[tokio::test]
async fn background_is_refused_outside_a_code_session() {
    let (base_url, _) = spawn_scripted_llm(writer_script).await;
    let (_dir, core, _git, _folder, mut ctx) = writing_setup(base_url);
    ctx.session_id = "job-3-run-9".into();
    let out = haruspex_core::code::subtasks::execute_delegate(
        &core,
        &json!({ "task": "look", "background": true }),
        &ctx,
    )
    .await;
    assert_eq!(
        out.content,
        "Error: Background subtasks are not available here; leave background off."
    );
}

/// Send one turn in a new session, naming it from `name_from`, and return
/// the events core sent until it named the session or gave up waiting.
async fn name_a_session(title_before: &str, name_from: Option<&str>) -> (String, Vec<String>) {
    name_a_session_with(title_before, name_from, |_| {
        sse_text("Title: \"Fix the build.\"")
    })
    .await
}

/// [`name_a_session`] on a model that answers the naming call with whatever
/// `title_reply` returns for its request.
async fn name_a_session_with(
    title_before: &str,
    name_from: Option<&str>,
    title_reply: impl Fn(&Value) -> String + Send + Sync + 'static,
) -> (String, Vec<String>) {
    let (base_url, _recorded) = spawn_scripted_llm(move |_, req| {
        let system = req["messages"][0]["content"].as_str().unwrap_or_default();
        if system.starts_with("You name coding sessions") {
            title_reply(req)
        } else {
            sse_text("Done.")
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    // The desktop's user's tables are in the same file.
    let user = haruspex_core::db::UserDb::open(&dir.path().join("code.db")).unwrap();
    let row = user
        .create_code_session(&dir.path().to_string_lossy(), None, None)
        .unwrap();
    if !title_before.is_empty() {
        let patch = haruspex_core::db::code_sessions::CodeSessionMetaPatch {
            title: Some(title_before.into()),
            ..Default::default()
        };
        user.update_code_session_meta(&row.id, &patch).unwrap();
    }
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();
    svc.send_turn(
        CodeSendTurnRequest {
            user_id: None,
            session_id: row.id.clone(),
            repo_root: dir.path().to_string_lossy().into_owned(),
            content: "the build fails".into(),
            thinking_enabled: Some(false),
            reasoning_effort: None,
            images: None,
            history: None,
            read_only: false,
            custom_instructions: None,
            max_iterations: None,
            title: None,
            checkpoint_at: None,
            name_from: name_from.map(String::from),
            spoken: None,
            shown: None,
        },
        None,
        None,
    )
    .unwrap();
    let mut renamed = Vec::new();
    let mut complete_at = None;
    let mut reply = String::new();
    for i in 0..150 {
        while let Some(ev) = rx.try_recv() {
            match ev.event {
                CoreEvent::CodeSessionRenamed { session_id, title } if session_id == row.id => {
                    renamed.push(title)
                }
                CoreEvent::TokenDelta {
                    session_id, delta, ..
                } if session_id == row.id => reply.push_str(&delta),
                CoreEvent::TurnComplete { .. } => complete_at = Some(i),
                _ => {}
            }
        }
        // Named, or the turn has been over for a while with no name.
        if !renamed.is_empty() || complete_at.is_some_and(|at| i > at + 15) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The naming call's words are not the session's: a spoken conversation
    // would read them out.
    assert_eq!(reply, "Done.");
    let title = user.load_code_session(&row.id).unwrap().title;
    (title, renamed)
}

#[tokio::test]
async fn core_names_a_code_session_after_its_first_turn() {
    let (title, renamed) = name_a_session("", Some("fix the build")).await;
    assert_eq!(title, "Fix the build");
    assert_eq!(renamed, vec!["Fix the build".to_string()]);

    // A slash command saved as the title is no name.
    let (title, _) = name_a_session("/init", Some("fix the build")).await;
    assert_eq!(title, "Fix the build");

    // A name the user gave stays.
    let (title, renamed) = name_a_session("Lint fixes", Some("fix the build")).await;
    assert_eq!(title, "Lint fixes");
    assert!(renamed.is_empty());

    // A turn that names nothing leaves the session unnamed.
    let (title, renamed) = name_a_session("", None).await;
    assert_eq!(title, "");
    assert!(renamed.is_empty());
}

/// A model that can't stop thinking spends the naming call's room on it
/// first: a real one took up to 2,513 tokens over a title.
#[tokio::test]
async fn a_model_that_always_thinks_still_names_the_session() {
    const THINKS: u64 = 2_600;
    let (title, renamed) = name_a_session_with("", Some("fix the build"), |req| {
        let room = req["max_tokens"].as_u64().unwrap();
        let thought = json!({ "reasoning_content": "The build fails, so..." });
        if room < THINKS {
            return sse_stream(&[thought], "length", Some(usage(20, room)));
        }
        let deltas = [thought, text_delta("Repair the broken build")];
        sse_stream(&deltas, "stop", Some(usage(20, THINKS)))
    })
    .await;
    assert_eq!(title, "Repair the broken build");
    assert_eq!(renamed, vec!["Repair the broken build".to_string()]);
}

/// A Code turn that may not run commands (a server user who isn't an
/// admin, or the remote shell off) can't get one run through a subtask
/// either: `delegate`'s child is denied what its parent was.
#[tokio::test]
async fn a_subtask_never_gets_a_tool_its_parent_was_denied() {
    let (base_url, recorded) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool(
            "d1",
            "delegate",
            json!({ "task": "run the tests and say what fails", "label": "Tests" }),
        ),
        1 => sse_text("Couldn't run them: I have no tool that runs commands."),
        _ => sse_text("The subtask couldn't run the tests."),
    })
    .await;
    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&data.path().join("code.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        data.path().join("models"),
    )));
    core.tools
        .set_host_bridge(Arc::new(DelegateBridge(Arc::downgrade(&core))));
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    let mut req = code_request("no-cmds", repo.path(), "check the tests");
    req.checkpoint_at = None;
    let denied: std::collections::HashSet<String> = ["run_command", "install_package"]
        .into_iter()
        .map(String::from)
        .collect();
    svc.send_turn_with_denied_tools(req, None, None, denied, Default::default())
        .unwrap();
    turn_ended(&mut rx, "no-cmds").await;

    let reqs = recorded.lock().unwrap().clone();
    let offered = |r: &Value| -> Vec<String> {
        r["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t["function"]["name"].as_str().map(String::from))
            .collect()
    };
    let child = reqs
        .iter()
        .find(|r| {
            r["messages"][0]["content"]
                .as_str()
                .is_some_and(|s| s.contains("YOUR TASK"))
        })
        .expect("the subtask asked its model");
    let child_tools = offered(child);
    assert!(
        child_tools.iter().any(|t| t == "fs_read_text"),
        "the subtask has its other tools: {child_tools:?}"
    );
    for gone in ["run_command", "install_package"] {
        assert!(
            !offered(&reqs[0]).iter().any(|t| t == gone),
            "parent offered {gone}"
        );
        assert!(
            !child_tools.iter().any(|t| t == gone),
            "subtask offered {gone}"
        );
    }
}

/// Offers `delegate`, run as services' host bridge runs it.
struct DelegateBridge(std::sync::Weak<HaruspexCore>);

#[async_trait]
impl haruspex_core::tools::HostToolBridge for DelegateBridge {
    fn definitions(
        &self,
    ) -> Vec<(
        haruspex_core::tools::ToolDefinition,
        haruspex_core::tools::ToolMeta,
    )> {
        vec![(
            haruspex_core::tools::ToolDefinition::function(
                "delegate",
                "Hand a task to a subtask.",
                json!({
                    "type": "object",
                    "properties": { "task": { "type": "string" }, "label": { "type": "string" } },
                    "required": ["task"]
                }),
            ),
            haruspex_core::tools::ToolMeta {
                name: "delegate".into(),
                family: "code".into(),
                deferred_on_lean: false,
                parallel_safe: true,
            },
        )]
    }

    async fn execute(
        &self,
        name: &str,
        args: Value,
        ctx: &haruspex_core::tools::ToolExecContext,
    ) -> Option<haruspex_core::tools::ToolOutput> {
        let core = self.0.upgrade()?;
        (name == "delegate")
            .then_some(haruspex_core::code::subtasks::execute_delegate(&core, &args, ctx).await)
    }
}

/// Holds every approval until the turn is cancelled, so a turn stays running.
struct HoldingDelegate;

#[async_trait]
impl InteractionDelegate for HoldingDelegate {
    async fn ask_user(
        &self,
        _: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        cancel.cancelled().await;
        Err("cancelled".into())
    }
    async fn request_approval(
        &self,
        _: ApprovalRequest,
        cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        cancel.cancelled().await;
        Err("cancelled".into())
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
}

/// Two users' Shell tabs with no terminal share a name, so their sessions
/// share an id: each one's turn is still their own to steer and cancel, and
/// removing a user cancels only theirs.
#[tokio::test]
async fn users_shell_tabs_of_one_name_keep_their_own_turns() {
    let (base_url, _) =
        spawn_scripted_llm(|_, _| sse_tool("h1", "run_command", json!({ "command": "ls" }))).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("shell.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = ShellTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let sid = "shell-Shell 1";
    let send = |user: &str| {
        svc.send_turn(
            ShellSendTurnRequest {
                user_id: Some(user.into()),
                denied_tools: Default::default(),
                command_reach: Default::default(),
                session_id: sid.into(),
                content: "list files".into(),
                cwd: dir.path().to_string_lossy().into_owned(),
                os_name: "linux".into(),
                shell_kind: "bash".into(),
                full_access: true,
                terminal_state: None,
                history: None,
                images: None,
                thinking_enabled: Some(false),
                project_instructions: None,
                spoken: None,
            },
            Some(Arc::new(HoldingDelegate)),
        )
        .unwrap()
        .turn_id
    };
    let ann = send("ann");
    let bob = send("bob");
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        svc.turn_running(Some("ann"), sid, &ann),
        "Bob's turn didn't replace Ann's"
    );
    assert!(svc.turn_running(Some("bob"), sid, &bob));
    assert!(!svc.turn_running(Some("cat"), sid, &ann));
    assert!(!svc.cancel_turn(Some("cat"), sid), "Cat has no turn there");
    assert!(!svc.steer_turn(Some("cat"), sid, "rm -rf".into(), false));

    assert!(svc.cancel_turn(Some("bob"), sid));
    assert_eq!(svc.cancel_user("ann"), 1);
    for _ in 0..100 {
        if !svc.turn_running(Some("ann"), sid, &ann) && !svc.turn_running(Some("bob"), sid, &bob) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!svc.turn_running(Some("ann"), sid, &ann));
    assert!(!svc.turn_running(Some("bob"), sid, &bob));
}

/// A terminal bridge with every terminal there, and each one the caller's.
struct AnyTerminal;

impl haruspex_core::http_api::ShellPtyBridge for AnyTerminal {
    fn dispatch(
        &self,
        _: &str,
        _: Value,
        _: &haruspex_core::http_api::TerminalCaller,
    ) -> Result<Option<Value>, String> {
        Ok(Some(Value::Null))
    }
}

/// A page that closes ends its terminals and sends nothing more, so the turn
/// in one ends with it, and the turn in another goes on.
#[tokio::test]
async fn closing_a_terminal_stops_the_turn_in_it() {
    use haruspex_core::http_api::{rpc_shell, AuthConfig, HttpApiState, Role};
    let (base_url, _) =
        spawn_scripted_llm(|_, _| sse_tool("h1", "run_command", json!({ "command": "ls" }))).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("shell.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Remote,
        &json!({ "ownerApiAllowShell": true }),
    )
    .unwrap();
    let svc = Arc::new(ShellTurnService::new(core.clone()));
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let chat = Arc::new(haruspex_core::chat::ChatTurnService::new(core.clone()));
    let jobs = Arc::new(haruspex_core::jobs::JobRunner::new(core.clone()));
    let state = HttpApiState::new(core, chat, jobs, AuthConfig::new())
        .with_shell(svc.clone())
        .with_shell_pty(Arc::new(AnyTerminal));
    let send = |terminal: &str| {
        let req = ShellSendTurnRequest {
            user_id: None,
            denied_tools: Default::default(),
            command_reach: Default::default(),
            session_id: terminal.into(),
            content: "list files".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
            os_name: "linux".into(),
            shell_kind: "bash".into(),
            full_access: true,
            terminal_state: None,
            history: None,
            images: None,
            thinking_enabled: Some(false),
            project_instructions: None,
            spoken: None,
        };
        let ack = svc.send_turn(req, Some(Arc::new(HoldingDelegate)));
        ack.unwrap().turn_id
    };
    let (closed, other) = (send("7"), send("8"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(svc.turn_running(None, "7", &closed));

    let args = json!({ "sessionId": 7 });
    let answer = rpc_shell::dispatch(&state, &Role::owner_all(), "shell_kill", args).unwrap();
    assert_eq!(answer.status(), 200);
    for _ in 0..100 {
        if !svc.turn_running(None, "7", &closed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!svc.turn_running(None, "7", &closed));
    assert!(svc.turn_running(None, "8", &other));
}

/// Starts terminal 7, and counts the terminals it is told to close.
#[derive(Default)]
struct OneTerminal {
    closed: Arc<std::sync::Mutex<Vec<Value>>>,
}

impl haruspex_core::http_api::ShellPtyBridge for OneTerminal {
    fn dispatch(
        &self,
        cmd: &str,
        args: Value,
        _: &haruspex_core::http_api::TerminalCaller,
    ) -> Result<Option<Value>, String> {
        if cmd == "shell_kill" {
            self.closed.lock().unwrap().push(args);
        }
        Ok(Some(json!({ "sessionId": 7 })))
    }
}

/// A browser that crashed sends nothing, so its event stream is how the
/// server knows: once it has been closed for a while, its terminals end.
#[tokio::test]
async fn a_page_that_vanished_ends_its_terminals() {
    use haruspex_core::http_api::{rpc_shell, AuthConfig, HttpApiState, Pages, Role};
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("shell.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Remote,
        &json!({ "ownerApiAllowShell": true }),
    )
    .unwrap();
    let chat = Arc::new(haruspex_core::chat::ChatTurnService::new(core.clone()));
    let jobs = Arc::new(haruspex_core::jobs::JobRunner::new(core.clone()));
    let pty = OneTerminal::default();
    let closed = pty.closed.clone();
    let mut state =
        HttpApiState::new(core, chat, jobs, AuthConfig::new()).with_shell_pty(Arc::new(pty));
    state.pages = Pages::with_grace(Duration::from_millis(200));

    let stream = state.pages.stream(None, "page-1");
    for args in [json!({ "page": "page-1" }), json!({})] {
        // The second is a script's, which names no page.
        let answer = rpc_shell::dispatch(&state, &Role::owner_all(), "shell_spawn", args);
        assert_eq!(answer.unwrap().status(), 200);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(closed.lock().unwrap().is_empty(), "the page is there");
    drop(stream);
    for _ in 0..250 {
        if !closed.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(*closed.lock().unwrap(), vec![json!({ "sessionId": 7 })]);
}

/// Says "check the journal" at a checkpoint.
struct SteeringDelegate;

#[async_trait]
impl InteractionDelegate for SteeringDelegate {
    async fn ask_user(
        &self,
        _: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        Err("not asked here".into())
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
        Ok(CheckpointDecision::Continue {
            extra_steps: Some(20),
            steering: Some("check the journal".into()),
            images: Vec::new(),
        })
    }
}

/// The tab keeps the thread, so a later turn knows what this one read only
/// from what core hands back: the calls, their results, what the user said at
/// a checkpoint, and the answer, for the tab's own user.
#[tokio::test]
async fn a_shell_turn_leaves_its_messages_and_the_next_one_is_sent_them() {
    let (base_url, recorded) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool("s1", "fs_list_dir", json!({ "path": "." })),
        1 => sse_text("Two files."),
        _ => sse_text("As I said."),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("nginx.conf"), "listen 80;").unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("shell.db")).unwrap());
    haruspex_core::settings::put_section_value(
        &db,
        haruspex_core::settings::section_for_app_key("shellMaxIterations"),
        &json!({ "shellMaxIterationsEnabled": true, "shellMaxIterations": 1 }),
    )
    .unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = ShellTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();
    let sid = "sh-keep";
    let send = |content: &str, history| {
        svc.send_turn(
            ShellSendTurnRequest {
                user_id: Some("ann".into()),
                denied_tools: Default::default(),
                command_reach: Default::default(),
                session_id: sid.into(),
                content: content.into(),
                cwd: dir.path().to_string_lossy().into_owned(),
                os_name: "linux".into(),
                shell_kind: "bash".into(),
                full_access: false,
                terminal_state: None,
                history,
                images: None,
                thinking_enabled: Some(false),
                project_instructions: None,
                spoken: None,
            },
            Some(Arc::new(SteeringDelegate)),
        )
        .unwrap()
        .turn_id
    };
    assert!(svc.turn_outcome(Some("ann"), sid).is_none());

    let turn_id = send("what is here?", None);
    turn_ended(&mut rx, sid).await;
    for _ in 0..100 {
        if svc
            .turn_outcome(Some("ann"), sid)
            .is_some_and(|o| o.finished)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let outcome = svc.turn_outcome(Some("ann"), sid).unwrap();
    assert!(outcome.finished);
    assert_eq!(outcome.turn_id, turn_id);
    let roles: Vec<&str> = outcome.added.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, ["assistant", "tool", "user", "assistant"]);
    assert_eq!(outcome.added[0].tool_calls.as_ref().unwrap()[0].id, "s1");
    assert_eq!(outcome.added[1].tool_call_id.as_deref(), Some("s1"));
    assert!(outcome.added[1].content.contains("nginx.conf"));
    assert_eq!(outcome.added[2].content, "check the journal");
    assert_eq!(outcome.from_user, [2]);
    assert_eq!(outcome.added[3].content, "Two files.");
    assert!(
        svc.turn_outcome(Some("bob"), sid).is_none(),
        "another user's tab of the same name"
    );
    assert!(svc.turn_outcome(None, sid).is_none());
    // The tab keeps the thread: core saves none of it.
    let ann = core.scopes.get(Some("ann")).unwrap().db;
    assert!(ann.get_conversation(sid).is_err());

    // Sent back as the next turn's history, the model is shown all of it.
    send("say that again", Some(outcome.added));
    turn_ended(&mut rx, sid).await;
    let reqs = recorded.lock().unwrap();
    let messages = reqs.last().unwrap()["messages"].as_array().unwrap().clone();
    let result = messages
        .iter()
        .find(|m| m["role"] == "tool")
        .expect("the earlier result");
    assert_eq!(result["tool_call_id"], "s1");
    assert!(result["content"].as_str().unwrap().contains("nginx.conf"));

    // Nothing is kept of a user who is removed.
    svc.cancel_user("ann");
    assert!(svc.turn_outcome(Some("ann"), sid).is_none());
}

/// The server's notice turn for a watched background command: core runs it
/// with the session's saved thread as history, adds it to that thread, and
/// says so before and after for an open page.
#[tokio::test]
async fn a_notice_turn_runs_from_the_saved_thread_and_is_saved_into_it() {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("The build passed.")).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    let user = haruspex_core::db::UserDb::open(&dir.path().join("code.db")).unwrap();
    // Outside the data folder, as a session's folder must be.
    let repo_dir = tempfile::tempdir().unwrap();
    let repo = repo_dir.path().to_path_buf();
    let row = user
        .create_code_session(&repo.to_string_lossy(), None, None)
        .unwrap();
    let thread = json!({
        "version": 1,
        "savedAt": 0,
        "messages": [
            { "role": "user", "content": "build it in the background" },
            { "role": "assistant", "content": "Started; I'll hear when it ends." }
        ],
        "messageSteps": {}, "messageStats": {}, "messageStops": {}, "messageHistorySent": {}
    });
    user.save_code_session(&row.id, &thread.to_string(), None)
        .unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    let notice = "A background command you started with watch has finished.\n\n$ make";
    let end = svc
        .run_notice_turn(None, &row.id, (notice.into(), vec![]), Default::default())
        .await;
    assert_eq!(end, haruspex_core::code::NoticeEnd::Saved);

    // The model saw the thread, then the notice.
    let sent = recorded.lock().unwrap()[0]["messages"].clone();
    let texts: Vec<&str> = sent
        .as_array()
        .unwrap()
        .iter()
        .skip(1)
        .map(|m| m["content"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(
        texts,
        [
            "build it in the background",
            "Started; I'll hear when it ends.",
            notice
        ]
    );

    let saved: Value =
        serde_json::from_str(&user.load_code_session(&row.id).unwrap().thread).unwrap();
    let messages = saved["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[2], json!({ "role": "user", "content": notice }));
    assert_eq!(
        messages[3],
        json!({ "role": "assistant", "content": "The build passed." })
    );

    let mut told = Vec::new();
    while let Some(ev) = rx.try_recv() {
        if let CoreEvent::CodeSessionTurn {
            session_id,
            finished,
            opening,
            ..
        } = ev.event
        {
            told.push((session_id, finished, opening));
        }
    }
    // The start carries the opening, for an open page to follow the turn.
    assert_eq!(
        told,
        [
            (row.id.clone(), false, Some(notice.to_string())),
            (row.id.clone(), true, None)
        ]
    );

    // A session that is gone has nobody to tell.
    let end = svc
        .run_notice_turn(
            None,
            "no-such-session",
            (notice.into(), vec![]),
            Default::default(),
        )
        .await;
    assert!(matches!(end, haruspex_core::code::NoticeEnd::Gone(_)));
}

/// Auto-fix asks after its turn whether someone stopped it.
#[tokio::test]
async fn a_stopped_code_turn_is_told_from_one_that_ended() {
    let (base_url, recorded) = spawn_scripted_llm_async(|n, _| async move {
        if n > 0 {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
        (axum::http::StatusCode::OK, sse_text("Done."))
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    let user = haruspex_core::db::UserDb::open(&dir.path().join("code.db")).unwrap();
    let repo_dir = tempfile::tempdir().unwrap();
    let id = user
        .create_code_session(&repo_dir.path().to_string_lossy(), None, None)
        .unwrap()
        .id;
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let svc = CodeTurnService::new(core);
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let run = || svc.run_notice_turn(None, &id, ("Fix it.".into(), vec![]), Default::default());

    assert!(!svc.last_turn_stopped(&id), "no turn yet");
    run().await;
    assert!(!svc.last_turn_stopped(&id));

    let stop = async {
        while recorded.lock().unwrap().len() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(!svc.last_turn_stopped(&id), "still running");
        assert!(svc.cancel_turn(&id));
    };
    tokio::join!(run(), stop);
    assert!(svc.last_turn_stopped(&id));
}

/// A notice turn has no window to name the session's model, so core reads
/// the one the session saved instead of the one in Settings.
#[tokio::test]
async fn a_notice_turn_runs_on_the_sessions_own_model() {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Heard.")).await;
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    let user = haruspex_core::db::UserDb::open(&dir.path().join("code.db")).unwrap();
    let repo_dir = tempfile::tempdir().unwrap();
    let backend = json!({ "baseUrl": base_url, "modelId": "session-model" }).to_string();
    let row = user
        .create_code_session(&repo_dir.path().to_string_lossy(), Some(&backend), None)
        .unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    // No test descriptor: the turn resolves its model as a real one does.
    let svc = CodeTurnService::new(core);

    let end = svc
        .run_notice_turn(
            None,
            &row.id,
            ("A task ended.".into(), vec![]),
            Default::default(),
        )
        .await;
    assert_eq!(end, haruspex_core::code::NoticeEnd::Saved);
    assert_eq!(recorded.lock().unwrap()[0]["model"], "session-model");
}

#[tokio::test]
async fn a_code_turn_whose_tool_panics_still_ends_and_says_why() {
    let (base_url, _) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool("c1", "haruspex_docs", json!({})),
        _ => sse_text("unreachable"),
    })
    .await;
    let data = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let core = common::core_whose_tool_panics(data.path());
    let svc = CodeTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    svc.send_turn(code_request("boom", repo.path(), "go"), None, None)
        .unwrap();
    turn_ended(&mut rx, "boom").await;
    for _ in 0..100 {
        if !svc.session_busy("boom") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        !svc.session_busy("boom"),
        "a panicked turn left its session busy"
    );
    let outcome = svc.turn_outcome("boom").unwrap();
    assert!(outcome.finished);
    let error = outcome.error.unwrap_or_default();
    assert!(common::says_it_panicked(&error), "got: {error}");
}

#[tokio::test]
async fn a_shell_turn_whose_tool_panics_still_ends_and_says_why() {
    let (base_url, _) = spawn_scripted_llm(|idx, _| match idx {
        0 => sse_tool("s1", "haruspex_docs", json!({})),
        _ => sse_text("unreachable"),
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let core = common::core_whose_tool_panics(dir.path());
    let svc = ShellTurnService::new(core.clone());
    svc.set_test_descriptor(Some(mock_descriptor(base_url)));
    let mut rx = core.events.subscribe();

    svc.send_turn(
        ShellSendTurnRequest {
            user_id: None,
            denied_tools: Default::default(),
            command_reach: Default::default(),
            session_id: "sh-boom".into(),
            content: "what is this".into(),
            cwd: dir.path().to_string_lossy().into_owned(),
            os_name: "linux".into(),
            shell_kind: "bash".into(),
            full_access: false,
            terminal_state: None,
            history: None,
            images: None,
            thinking_enabled: Some(false),
            project_instructions: None,
            spoken: None,
        },
        None,
    )
    .unwrap();
    let mut error = None;
    for _ in 0..200 {
        while let Some(ev) = rx.try_recv() {
            if let CoreEvent::TurnError {
                session_id,
                message,
                ..
            } = ev.event
            {
                if session_id == "sh-boom" {
                    error = Some(message);
                }
            }
        }
        if error.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let error = error.expect("the shell turn never ended");
    assert!(common::says_it_panicked(&error), "got: {error}");
}
