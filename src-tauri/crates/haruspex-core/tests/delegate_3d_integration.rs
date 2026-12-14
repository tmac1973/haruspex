//! `delegate_3d` against a mock model server and a stand-in for the window
//! that hosts `check_3d`: its own model and prompt, its file limit, the final
//! check on disk with one nudge, its caps, and its result.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use haruspex_core::code::delegate_3d::{execute_delegate_3d, NO_DELEGATE};
use haruspex_core::db::InstanceDb;
use haruspex_core::events::{CoreEvent, SubtaskCard};
use haruspex_core::settings::{get_section_value, put_section_value, section_for_app_key};
use haruspex_core::tools::{
    ExternalToolDelegate, HeadlessInteractionDelegate, ToolDefinition, ToolExecContext,
    ToolModeProfile, ToolOutput,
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

fn usage(cost: Option<f64>) -> Value {
    let mut u = json!({ "prompt_tokens": 1000, "completion_tokens": 500, "total_tokens": 1500 });
    if let Some(cost) = cost {
        u["cost"] = cost.into();
    }
    u
}

fn sse_text(text: &str, cost: Option<f64>) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "delta": { "content": text }, "finish_reason": null }] }),
        json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": usage(cost) })
    )
}

fn sse_tool(id: &str, name: &str, args: Value, cost: Option<f64>) -> String {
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
        json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }], "usage": usage(cost) })
    )
}

/// The window, as far as `check_3d` goes: what it was asked, as which
/// session, and the final checks' verdicts in turn.
struct FakeWindow {
    calls: Mutex<Vec<(String, Value)>>,
    verdicts: Mutex<Vec<Value>>,
}

impl FakeWindow {
    fn new(verdicts: Vec<Value>) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            verdicts: Mutex::new(verdicts),
        })
    }
}

#[async_trait]
impl ExternalToolDelegate for FakeWindow {
    fn supports(&self, tool_name: &str) -> bool {
        tool_name == "check_3d"
    }

    fn hosted_definitions(&self) -> Vec<ToolDefinition> {
        vec![ToolDefinition::function(
            "check_3d",
            "Check a 3D model.",
            json!({ "type": "object", "properties": { "path": { "type": "string" } } }),
        )]
    }

    async fn execute(
        &self,
        session_id: &str,
        _tool_name: &str,
        args: Value,
        _cancel: CancellationToken,
    ) -> Result<ToolOutput, String> {
        self.calls
            .lock()
            .unwrap()
            .push((session_id.to_string(), args.clone()));
        if args.get("verdict") == Some(&json!(true)) {
            let mut verdicts = self.verdicts.lock().unwrap();
            let v = if verdicts.len() > 1 {
                verdicts.remove(0)
            } else {
                verdicts[0].clone()
            };
            return Ok(ToolOutput::ok(v.to_string()));
        }
        Ok(ToolOutput::ok("Wrote assets/crate.glb.\nSize: 0.6 m"))
    }
}

fn clean() -> Value {
    json!({ "ok": true, "text": "Wrote assets/crate.glb.", "problems": [], "png": "data:image/png;base64,QUJD" })
}

fn failing() -> Value {
    json!({ "ok": false, "text": "Errors", "problems": ["- line 3: boom"], "png": null })
}

struct Setup {
    _dir: tempfile::TempDir,
    core: Arc<HaruspexCore>,
    db: Arc<InstanceDb>,
    folder: std::path::PathBuf,
}

fn save(db: &InstanceDb, key: &str, value: Value) {
    let section = section_for_app_key(key);
    let mut stored = get_section_value(db, section)
        .unwrap()
        .unwrap_or_else(|| json!({}));
    stored[key] = value;
    put_section_value(db, section, &stored).unwrap();
}

fn setup(base_url: Option<&str>, delegate: Value) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("code.db")).unwrap());
    let folder = dir.path().join("proj");
    std::fs::create_dir_all(folder.join("assets")).unwrap();
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db.clone(),
        dir.path().join("models"),
    )));
    let mut config = delegate;
    if let Some(url) = base_url {
        config["backend"] = json!({ "baseUrl": url, "modelId": "mock-3d" });
    }
    save(&db, "codeHelpers", json!({ "3d": true }));
    save(&db, "codeHelperConfig", json!({ "3d": config }));
    Setup {
        _dir: dir,
        core,
        db,
        folder,
    }
}

fn ctx(s: &Setup, window: Option<Arc<FakeWindow>>) -> ToolExecContext {
    ToolExecContext {
        session_id: "code-1".into(),
        turn_id: format!("code-turn-{}", uuid::Uuid::new_v4()),
        profile: ToolModeProfile::Code,
        pty_session: None,
        deep_research: false,
        read_only: false,
        workdir: Some(s.folder.clone()),
        db: Some(s.db.clone()),
        user_db: Some(s.core.scopes.local().db),
        user_paths: Some(s.core.scopes.local().paths),
        bus: s.core.events.clone(),
        redactor: s.core.redactor.clone(),
        screen: s.core.screen.clone(),
        interaction: Arc::new(HeadlessInteractionDelegate),
        external: window.map(|w| w as Arc<dyn ExternalToolDelegate>),
        cancel: CancellationToken::new(),
        user_images: Vec::new(),
        user_audio: Vec::new(),
        descriptor: None,
    }
}

const MODULE: &str = "export default function build(THREE) { return new THREE.Group(); }";

fn cards(rx: &mut haruspex_core::events::EventReceiver) -> Vec<SubtaskCard> {
    let mut out = Vec::new();
    while let Some(ev) = rx.try_recv() {
        if let CoreEvent::SubtaskUpdate { subtask, .. } = ev.event {
            out.push(*subtask);
        }
    }
    out
}

fn user_texts(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| match &m["content"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .collect()
}

#[tokio::test]
async fn builds_on_its_own_model_is_nudged_once_by_the_final_check_and_reports() {
    let (url, recorded) = spawn_mock_llm(|idx, _| match idx {
        0 => sse_tool(
            "w1",
            "fs_write_text",
            json!({ "path": "assets/crate.js", "content": MODULE }),
            Some(0.01),
        ),
        1 => sse_tool(
            "c1",
            "check_3d",
            json!({ "path": "./assets/crate.js", "out": "assets/crate.glb", "height": 0.6, "clip": "Walk" }),
            Some(0.01),
        ),
        2 => sse_text("Built a crate.", Some(0.01)),
        _ => sse_text("Fixed line 3. A crate, 0.6 m.", Some(0.01)),
    })
    .await;
    let s = setup(Some(&url), json!({ "maxRounds": 20 }));
    let window = FakeWindow::new(vec![failing(), clean()]);
    let mut rx = s.core.events.subscribe();
    let out = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/crate.glb", "task": "A wooden crate, 0.6 m.", "label": "Crate", "wait": true }),
        &ctx(&s, Some(window.clone())),
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.starts_with(
            "3D delegate \"Crate\" (done, 2 tool calls):\n\nFixed line 3. A crate, 0.6 m.\n\nFinal check: clean.\nFiles: assets/crate.js."
        ),
        "{}",
        out.content
    );
    assert!(
        out.content.ends_with("Cost: $0.04 (6K tokens)."),
        "{}",
        out.content
    );
    // The final sheet goes to the parent, and on the step.
    assert_eq!(out.model_images.len(), 1);
    assert_eq!(out.model_images[0].label, "assets/crate.glb");
    assert_eq!(out.images, ["data:image/png;base64,QUJD"]);

    // Its calls ran on its own model, with its own prompt and tools.
    let bodies = recorded.lock().unwrap().clone();
    assert_eq!(bodies.len(), 4);
    assert!(bodies.iter().all(|b| b["model"] == "mock-3d"));
    let system = bodies[0]["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("You make one 3D asset"));
    let first = &user_texts(&bodies[0])[0];
    assert!(first.starts_with("A wooden crate, 0.6 m.\n\nFiles:\n- Build module: assets/crate.js"));
    let mut tools: Vec<String> = bodies[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap().to_string())
        .collect();
    tools.sort();
    for t in &tools {
        assert!(
            haruspex_core::code::delegate_3d::DELEGATE_3D_TOOLS.contains(&t.as_str()),
            "offered {t}"
        );
    }
    assert!(tools.contains(&"check_3d".to_string()));
    assert!(tools.contains(&"fs_write_text".to_string()));
    // Nudged once, with what the final check found.
    assert!(user_texts(&bodies[3])
        .last()
        .unwrap()
        .starts_with("The final check still fails:\n- line 3: boom\nFix them, run check_3d"));
    assert_eq!(
        std::fs::read_to_string(s.folder.join("assets/crate.js")).unwrap(),
        MODULE
    );

    // Its check_3d ran as the parent's session; the final checks kept its
    // options, without what only picks the sheet.
    let calls = window.calls.lock().unwrap().clone();
    assert!(calls.iter().all(|(session, _)| session == "code-1"));
    let finals: Vec<&Value> = calls
        .iter()
        .filter(|(_, a)| a["verdict"] == true)
        .map(|(_, a)| a)
        .collect();
    assert_eq!(finals.len(), 2);
    assert_eq!(
        *finals[0],
        json!({ "height": 0.6, "path": "assets/crate.js", "out": "assets/crate.glb", "verdict": true })
    );

    // Its card: running, then done with its report and the sheet.
    let cards = cards(&mut rx);
    let done = cards.last().unwrap();
    assert_eq!(cards[0].status, "queued");
    assert!(!done.background);
    assert_eq!(done.status, "done");
    assert!(done.own_model);
    assert_eq!(done.label, "Crate");
    assert_eq!(done.sheet.as_deref(), Some("data:image/png;base64,QUJD"));
    assert_eq!(
        haruspex_core::code::subtasks::subtask_parent(&done.session),
        Some("code-1")
    );
    // Its hold is given back.
    assert_eq!(
        haruspex_core::delegate_holds::holding(&s.folder.to_string_lossy(), "assets/crate.js"),
        None
    );
}

#[tokio::test]
async fn may_write_only_its_own_files() {
    let (url, recorded) = spawn_mock_llm(|idx, _| match idx {
        0 => sse_tool(
            "w1",
            "fs_write_text",
            json!({ "path": "src/main.js", "content": "x" }),
            None,
        ),
        _ => sse_text("Could not write main.js.", None),
    })
    .await;
    let s = setup(Some(&url), json!({}));
    let window = FakeWindow::new(vec![clean()]);
    let out = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/crate.glb", "task": "A crate.", "wait": true }),
        &ctx(&s, Some(window)),
    )
    .await;
    assert!(!s.folder.join("src/main.js").exists());
    let bodies = recorded.lock().unwrap().clone();
    let tool_result = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        tool_result.contains(
            "You may write only: assets/crate.js, assets/crate.anim.js, assets/crate.glb. Write src/main.js's content into one of those instead."
        ),
        "{tool_result}"
    );
    // Nothing was written: the final check says so, without asking the window.
    assert!(out
        .content
        .contains("Final check: errors remain:\n- The module was never written."));
    assert!(out.content.contains("Files: none written."));
    // Three calls: the write, its report, and one more after the nudge.
    assert!(out.content.ends_with("Tokens: 4.5K."), "{}", out.content);
}

#[tokio::test]
async fn a_cost_cap_stops_it_with_a_last_call_for_its_report() {
    let (url, recorded) = spawn_mock_llm(|idx, _| match idx {
        0 => sse_tool(
            "w1",
            "fs_write_text",
            json!({ "path": "assets/crate.js", "content": MODULE }),
            Some(0.3),
        ),
        _ => sse_text("Built the crate; not checked.", Some(0.05)),
    })
    .await;
    let s = setup(Some(&url), json!({ "maxCostUsd": 0.25 }));
    let window = FakeWindow::new(vec![failing()]);
    let out = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/crate.glb", "task": "A crate.", "wait": true }),
        &ctx(&s, Some(window)),
    )
    .await;
    let bodies = recorded.lock().unwrap().clone();
    assert_eq!(bodies.len(), 2, "stopped after the cap, with one call more");
    assert!(bodies[1]["tools"].is_null() || bodies[1]["tools"].as_array().unwrap().is_empty());
    assert_eq!(
        user_texts(&bodies[1]).last().unwrap(),
        "You've reached this call's cost limit. Stop working and give your report now: what is built, what the last check said, and what is left."
    );
    // The agent hears it was the limit, so it doesn't just call again.
    assert!(
        out.content.contains(
            "it reached its cost limit of $0.25 (Settings → Code → Helpers → 3D) before it \
             finished. Do not call delegate_3d again for this asset unless the user asks"
        ),
        "{}",
        out.content
    );
    // No nudge after a cap: the report stands, with the check's verdict.
    assert!(out
        .content
        .contains("Built the crate; not checked.\n\nFinal check: errors remain:\n- line 3: boom"));
    assert!(
        out.content.ends_with("Cost: $0.35 (3K tokens)."),
        "{}",
        out.content
    );
}

#[tokio::test]
async fn refuses_without_a_model_in_a_read_only_session_and_on_a_held_or_foreign_file() {
    let s = setup(None, json!({}));
    let args = json!({ "path": "assets/crate.glb", "task": "A crate." });
    let out = execute_delegate_3d(&s.core, &args, &ctx(&s, None)).await;
    assert!(out.is_error);
    assert_eq!(out.content, format!("Error: {NO_DELEGATE}"));

    let s = setup(Some("http://127.0.0.1:9"), json!({}));
    let mut read_only = ctx(&s, None);
    read_only.read_only = true;
    let out = execute_delegate_3d(&s.core, &args, &read_only).await;
    assert_eq!(
        out.content,
        "Error: This session is read-only: delegate_3d writes files."
    );

    let bad = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/crate.png", "task": "A crate." }),
        &ctx(&s, None),
    )
    .await;
    assert!(bad.content.starts_with("Error: path must end in .glb"));
    let outside = execute_delegate_3d(
        &s.core,
        &json!({ "path": "/elsewhere/crate.glb", "task": "A crate." }),
        &ctx(&s, None),
    )
    .await;
    assert_eq!(
        outside.content,
        "Error: path must be inside the project folder."
    );

    // A module path holding some other script.
    std::fs::write(s.folder.join("assets/player.js"), "const speed = 3;").unwrap();
    let foreign = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/player.glb", "task": "A player." }),
        &ctx(&s, None),
    )
    .await;
    assert!(foreign.content.starts_with(
        "Error: assets/player.js already exists and is not a build or animation module"
    ));

    // A file another delegate holds.
    let folder = s.folder.to_string_lossy().to_string();
    let hold = haruspex_core::delegate_holds::hold_files(
        &folder,
        &["assets/crate.glb".to_string()],
        "Old crate",
        "code-2#subtask-x",
    );
    let busy = execute_delegate_3d(&s.core, &args, &ctx(&s, None)).await;
    assert_eq!(
        busy.content,
        "Error: The 3D delegate \"Old crate\" is still working on assets/crate.glb. Wait for its report, then call again with the same path to change the asset."
    );
    drop(hold);

    // An image it can't use.
    let image = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/crate.glb", "task": "A crate.", "images": ["refs/a.gif"] }),
        &ctx(&s, None),
    )
    .await;
    assert_eq!(
        image.content,
        "Error: refs/a.gif: images must be PNG, JPEG or WebP."
    );
}

#[tokio::test]
async fn a_session_that_set_no_delegate_has_none_whatever_settings_say() {
    let s = setup(Some("http://127.0.0.1:9"), json!({}));
    let user = s.core.scopes.local().db;
    let row = user
        .create_code_session(&s.folder.to_string_lossy(), None, None)
        .unwrap();
    user.update_code_session_meta(
        &row.id,
        &haruspex_core::db::CodeSessionMetaPatch {
            helper_config: Some(Some(json!({ "3d": { "backend": null } }).to_string())),
            ..Default::default()
        },
    )
    .unwrap();
    let mut own = ctx(&s, None);
    own.session_id = row.id.clone();
    let out = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/crate.glb", "task": "A crate." }),
        &own,
    )
    .await;
    assert_eq!(out.content, format!("Error: {NO_DELEGATE}"));
}

/// The cards published until one carries its notice.
async fn until_notice(rx: &mut haruspex_core::events::EventReceiver) -> Vec<SubtaskCard> {
    let mut cards = Vec::new();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(std::time::Duration::from_millis(50), rx.recv()).await {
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
async fn runs_in_the_background_by_default_and_reports_in_its_cards_notice() {
    let (url, _) = spawn_mock_llm(|idx, _| match idx {
        0 => sse_tool(
            "w1",
            "fs_write_text",
            json!({ "path": "assets/crate.js", "content": MODULE }),
            None,
        ),
        _ => sse_text("Built a crate.", None),
    })
    .await;
    let s = setup(Some(&url), json!({ "maxRounds": 5 }));
    let mut rx = s.core.events.subscribe();
    let turn = ctx(&s, None);
    let out = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/crate.glb", "task": "A crate.", "label": "Crate" }),
        &turn,
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(
        out.content,
        "The 3D delegate is working on \"Crate\" (assets/crate.glb) in the background. Its report, with the final check, comes to you in a new turn when it finishes. Do not build this asset yourself, and do not write to its files meanwhile. Tell the user it has started, then carry on with other work or end your turn."
    );
    // Its turn's Stop leaves it running.
    turn.cancel.cancel();
    let cards = until_notice(&mut rx).await;
    let last = cards.last().unwrap();
    assert!(cards.iter().all(|c| c.background));
    assert_eq!(last.status, "done");
    let notice = last.notice.as_deref().unwrap();
    assert!(
        notice.starts_with("3D delegate \"Crate\" (done, 1 tool call):\n\nBuilt a crate."),
        "{notice}"
    );
    // No window and no browser here: the final check says what it needs.
    assert!(
        notice.contains("Final check: errors remain:\n- check_3d needs the Haruspex window open")
    );
    assert!(notice.contains("Files: assets/crate.js."));
    assert_eq!(
        std::fs::read_to_string(s.folder.join("assets/crate.js")).unwrap(),
        MODULE
    );
    // Its files are given back once it ends.
    assert_eq!(
        haruspex_core::delegate_holds::holding(&s.folder.to_string_lossy(), "assets/crate.js"),
        None
    );
}

#[tokio::test]
async fn a_background_delegate_stops_from_its_card_and_says_the_user_stopped_it() {
    let (url, _) = spawn_mock_llm(|_, _| {
        std::thread::sleep(std::time::Duration::from_millis(300));
        sse_tool("r1", "fs_list_dir", json!({ "path": "." }), None)
    })
    .await;
    let s = setup(Some(&url), json!({}));
    let mut rx = s.core.events.subscribe();
    let out = execute_delegate_3d(
        &s.core,
        &json!({ "path": "assets/crate.glb", "task": "A crate." }),
        &ctx(&s, None),
    )
    .await;
    assert!(!out.is_error, "{}", out.content);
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
    let cards = until_notice(&mut rx).await;
    let last = cards.last().unwrap();
    assert_eq!(last.status, "stopped");
    assert!(
        last.notice
            .as_deref()
            .unwrap()
            .contains("the user stopped it; do not start it again."),
        "{:?}",
        last.notice
    );
}
