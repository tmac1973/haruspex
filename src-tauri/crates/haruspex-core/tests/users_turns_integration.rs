//! The browser's chat and Code calls on a server with users: a turn is
//! steered, watched and stopped by its own user only, and what a page sends
//! with a call is used or refused, never dropped.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{extract::State, routing::post, Json, Router};
use haruspex_core::chat::ChatTurnService;
use haruspex_core::code::CodeTurnService;
use haruspex_core::db::InstanceDb;
use haruspex_core::events::{CoreEvent, EventReceiver};
use haruspex_core::http_api::{
    build_router, AuthConfig, FolderArg, HostRpc, HostRpcAccess, HostRpcCaller, HostRpcFuture,
    HttpApiState, Role, TokenValidator,
};
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::jobs::JobRunner;
use haruspex_core::scope::UserFilesMode;
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

/// Name and id: a user's name is their token.
struct Users(Vec<(String, String)>);

impl TokenValidator for Users {
    fn validate(&self, candidate: &str) -> Option<Role> {
        let (_, id) = self.0.iter().find(|(name, _)| name == candidate)?;
        Some(Role::owner_all().for_user(Some(id.clone())))
    }
}

/// A model that holds each answer until `gate` lets it go. With
/// `tool_first` its first answer calls a tool, so the turn asks it again.
#[derive(Clone)]
struct Model {
    requests: Arc<Mutex<Vec<Value>>>,
    gate: Arc<Semaphore>,
    tool_first: Arc<AtomicBool>,
}

async fn answer(
    State(m): State<Model>,
    Json(body): Json<Value>,
) -> impl axum::response::IntoResponse {
    let first = {
        let mut requests = m.requests.lock().unwrap();
        requests.push(body);
        requests.len() == 1
    };
    m.gate.acquire().await.unwrap().forget();
    let tool = first && m.tool_first.load(Ordering::SeqCst);
    let (delta, finish) = if tool {
        let call = json!({ "index": 0, "id": "t1", "type": "function",
            "function": { "name": "no_such_tool", "arguments": "{}" } });
        (json!({ "tool_calls": [call] }), "tool_calls")
    } else {
        (json!({ "content": "the answer" }), "stop")
    };
    let chunk = json!({ "choices": [{ "delta": delta, "finish_reason": null }] });
    let last = json!({ "choices": [{ "delta": {}, "finish_reason": finish }] });
    (
        [("content-type", "text/event-stream")],
        format!("data: {chunk}\n\ndata: {last}\n\ndata: [DONE]\n\n"),
    )
}

/// A host with one command that names a folder, which answers with the
/// one it was given.
struct FolderHost;

impl HostRpc for FolderHost {
    fn access(&self, cmd: &str) -> Option<HostRpcAccess> {
        (cmd == "test_make_in").then_some(HostRpcAccess::Drive)
    }

    fn folder_arg(&self, _cmd: &str) -> Option<FolderArg> {
        Some(FolderArg::NewIn {
            parent: "parent",
            name: "name",
        })
    }

    fn call(&self, _cmd: &str, _args: Value, caller: HostRpcCaller) -> HostRpcFuture {
        Box::pin(async move { Ok(json!(caller.folder)) })
    }
}

struct Server {
    dir: tempfile::TempDir,
    url: String,
    core: Arc<HaruspexCore>,
    code: Arc<CodeTurnService>,
    model: Model,
}

async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

/// A server with the users `ann` and `bob`, each with a file and a folder
/// of their own.
async fn server() -> Server {
    let model = Model {
        requests: Default::default(),
        gate: Arc::new(Semaphore::new(0)),
        tool_first: Default::default(),
    };
    let llm = serve(
        Router::new()
            .route("/v1/chat/completions", post(answer))
            .with_state(model.clone()),
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let db = Arc::new(InstanceDb::open(&data.join("haruspex.db")).unwrap());
    let mut users = Vec::new();
    for name in ["ann", "bob"] {
        let id = db.create_user(name, "h", false, 0).unwrap().id;
        users.push((name.to_string(), id));
        std::fs::create_dir_all(dir.path().join("ws").join(name)).unwrap();
    }
    let mut cfg = HaruspexCoreConfig::headless(db, data.join("models"));
    cfg.user_files = UserFilesMode::PerUser {
        prepare: None,
        workspaces: Some(dir.path().join("ws")),
    };
    let core = Arc::new(HaruspexCore::new(cfg));
    let descriptor = BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url: llm,
        api_key: None,
        api_key_error: None,
        model_id: "mock".into(),
        calibration_key: Some("mock".into()),
        context_size: 32_768,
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
    };
    let chat = Arc::new(ChatTurnService::new(core.clone()));
    chat.set_test_descriptor(Some(descriptor.clone()));
    let code = Arc::new(CodeTurnService::new(core.clone()));
    code.set_test_descriptor(Some(descriptor));
    let auth = AuthConfig::new();
    auth.set_token_validator(Some(Arc::new(Users(users))));
    let jobs = Arc::new(JobRunner::new(core.clone()));
    let state = HttpApiState::new(core.clone(), chat, jobs, auth)
        .with_code(code.clone())
        .with_host_rpc(Arc::new(FolderHost));
    let url = serve(build_router(state)).await;
    Server {
        dir,
        url,
        core,
        code,
        model,
    }
}

impl Server {
    async fn post(&self, who: &str, path: &str, args: Value) -> Result<Value, String> {
        let res = reqwest::Client::new()
            .post(format!("{}{path}", self.url))
            .header("X-Haruspex", "1")
            .bearer_auth(who)
            .json(&args)
            .send()
            .await
            .unwrap();
        let ok = res.status().is_success();
        let body: Value = res.json().await.unwrap();
        if ok {
            Ok(body)
        } else {
            Err(body["error"].as_str().unwrap_or("?").to_string())
        }
    }

    async fn rpc(&self, who: &str, cmd: &str, args: Value) -> Result<Value, String> {
        self.post(who, &format!("/api/v1/rpc/{cmd}"), args).await
    }

    async fn ok(&self, who: &str, cmd: &str, args: Value) -> Value {
        self.rpc(who, cmd, args)
            .await
            .unwrap_or_else(|e| panic!("{who} {cmd}: {e}"))
    }

    /// What the model was asked, once it has been asked `n` times.
    async fn asked(&self, n: usize) -> Vec<Value> {
        for _ in 0..500 {
            let all = self.model.requests.lock().unwrap().clone();
            if all.len() >= n {
                return all;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the model was not asked {n} times");
    }

    fn code_events(&self) -> EventReceiver {
        self.core.events.subscribe()
    }

    /// What the latest turn of `ann`'s session `id` left, once it is over.
    async fn finished(&self, id: &str) -> Value {
        for _ in 0..500 {
            let args = json!({ "sessionId": id });
            let seen = self.ok("ann", "code_turn_outcome", args).await;
            if seen["finished"] == true {
                return seen;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the turn did not end");
    }

    fn folder(&self, who: &str) -> String {
        let folder = self.dir.path().join("ws").join(who);
        folder.to_string_lossy().into_owned()
    }

    /// `ann`'s chat `c1`, answering.
    async fn anns_chat(&self) {
        let req = json!({ "req": { "conversationId": "c1", "content": "hi" } });
        self.ok("ann", "chat_send_turn", req).await;
        self.asked(1).await;
    }

    /// A Code session of `ann`'s with a turn running; returns its id.
    async fn anns_session(&self) -> String {
        let root = self.folder("ann");
        let row = self
            .ok("ann", "code_session_create", json!({ "root": root }))
            .await;
        let id = row["id"].as_str().unwrap().to_string();
        let req = json!({ "sessionId": id, "repoRoot": root, "content": "hi",
            "checkpointAt": 0 });
        self.ok("ann", "code_send_turn", json!({ "req": req }))
            .await;
        self.asked(1).await;
        id
    }
}

/// The next `CodeSessionTurn` of `session`: the turn's id, and whether it
/// has finished.
async fn next_turn_event(events: &mut EventReceiver, session: &str) -> (String, bool) {
    let next = async {
        loop {
            if let CoreEvent::CodeSessionTurn {
                session_id,
                turn_id,
                finished,
                ..
            } = events.recv().await.unwrap().event
            {
                if session_id == session {
                    return (turn_id, finished);
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .expect("the turn is told")
}

fn thread(messages: Value) -> String {
    json!({ "version": 1, "messages": messages }).to_string()
}

#[tokio::test]
async fn a_page_that_comes_late_reads_the_running_turn_and_is_told_when_it_is_saved() {
    let s = server().await;
    s.model.tool_first.store(true, Ordering::SeqCst);
    let mut events = s.code_events();
    let id = s.anns_session().await;
    let session = json!({ "sessionId": id });
    let (turn, finished) = next_turn_event(&mut events, &id).await;
    assert!(!finished);

    // It has called its tool, and waits for the model again.
    s.model.gate.add_permits(1);
    s.asked(2).await;
    let live = s.ok("ann", "code_turn_live", session.clone()).await;
    assert_eq!(live["turnId"], turn);
    assert_eq!(
        (&live["opening"], &live["at"]),
        (&json!("hi"), &json!(0)),
        "{live}"
    );
    assert_eq!(live["notice"], false);
    let kinds: Vec<&str> = live["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["type"].as_str())
        .collect();
    assert_eq!(
        kinds,
        ["toolRoundStart", "toolStep", "toolStep", "toolRoundStart"]
    );
    assert!(live["seq"].as_u64().unwrap() >= 5);
    let bobs = s.ok("bob", "code_turn_live", session.clone()).await;
    assert_eq!(bobs, Value::Null);

    s.model.gate.add_permits(10);
    let done = s.finished(&id).await;
    let over = s.ok("ann", "code_turn_live", session).await;
    assert_eq!(over, Value::Null);

    // Told only once the page that sent it has saved it.
    let quiet = tokio::time::timeout(
        Duration::from_millis(400),
        next_turn_event(&mut events, &id),
    );
    assert!(quiet.await.is_err());
    let mut messages = vec![json!({ "role": "user", "content": "hi" })];
    messages.push(
        json!({ "role": "assistant", "content": done["added"].as_array().unwrap()
        .last().unwrap()["content"] }),
    );
    let save = json!({ "id": id, "thread": thread(json!(messages)) });
    s.ok("ann", "code_session_save", save).await;
    assert_eq!(next_turn_event(&mut events, &id).await, (turn, true));
}

#[tokio::test]
async fn a_page_that_comes_late_finds_its_users_running_chats_and_reads_one() {
    let s = server().await;
    s.model.tool_first.store(true, Ordering::SeqCst);
    let chat = json!({ "conversationId": "c1" });
    let req = json!({ "req": { "conversationId": "c1", "content": "hi" } });
    let ack = s.ok("ann", "chat_send_turn", req).await;

    // It has called its tool, and waits for the model again.
    s.model.gate.add_permits(1);
    s.asked(2).await;
    let running = s.ok("ann", "chat_turns_active", json!({})).await;
    assert_eq!(running, json!([ack]));
    let live = s.ok("ann", "chat_turn_live", chat.clone()).await;
    assert_eq!(live["turnId"], ack["turnId"]);
    let kinds: Vec<&str> = live["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["type"].as_str())
        .collect();
    assert_eq!(
        kinds,
        ["toolRoundStart", "toolStep", "toolStep", "toolRoundStart"]
    );
    assert!(live["seq"].as_u64().unwrap() >= 4);

    // Another user learns neither that it runs nor what it does.
    let bobs = s.ok("bob", "chat_turns_active", json!({})).await;
    assert_eq!(bobs, json!([]));
    let bobs = s.ok("bob", "chat_turn_live", chat.clone()).await;
    assert_eq!(bobs, Value::Null);

    s.model.gate.add_permits(10);
    for _ in 0..500 {
        if s.ok("ann", "chat_turns_active", json!({})).await == json!([]) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let over = s.ok("ann", "chat_turn_live", chat).await;
    assert_eq!(over, Value::Null);
    let turn = ack["turnId"].as_str().unwrap();
    assert!(s.core.events.tape("c1", turn).is_none(), "it is dropped");
    // Nobody but core saved it.
    let saved = s
        .ok("ann", "db_get_conversation", json!({ "id": "c1" }))
        .await;
    assert_eq!(saved["messages"][1]["content"], "the answer", "{saved}");
}

#[tokio::test]
async fn a_turn_whose_page_is_gone_is_saved_by_core() {
    let s = server().await;
    s.code.set_test_save_wait(Duration::from_millis(100));
    let mut events = s.code_events();
    let id = s.anns_session().await;
    s.model.gate.add_permits(10);
    let (turn, _) = next_turn_event(&mut events, &id).await;
    assert_eq!(next_turn_event(&mut events, &id).await, (turn, true));
    let row = s.ok("ann", "code_session_load", json!({ "id": id })).await;
    let saved: Value = serde_json::from_str(row["thread"].as_str().unwrap()).unwrap();
    assert_eq!(
        saved["messages"],
        json!([
            { "role": "user", "content": "hi" },
            { "role": "assistant", "content": "the answer" }
        ])
    );
}

#[tokio::test]
async fn a_turn_another_page_replaces_says_so() {
    let s = server().await;
    let id = s.anns_session().await;
    let first = s
        .ok("ann", "code_turn_live", json!({ "sessionId": id }))
        .await;
    let req = json!({ "sessionId": id, "repoRoot": s.folder("ann"), "content": "mine" });
    let ack = s.ok("ann", "code_send_turn", json!({ "req": req })).await;
    let outcome = |turn: &Value| json!({ "sessionId": id, "turnId": turn });
    let mut seen = Value::Null;
    for _ in 0..500 {
        seen = s
            .ok("ann", "code_turn_outcome", outcome(&first["turnId"]))
            .await;
        if seen["finished"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        (&seen["finished"], &seen["replaced"]),
        (&json!(true), &json!(true))
    );
    let running = s
        .ok("ann", "code_turn_outcome", outcome(&ack["turnId"]))
        .await;
    assert_eq!(running["finished"], false);
    assert_eq!(running.get("replaced"), None);
}

#[tokio::test]
async fn one_page_gives_the_agent_a_background_subtasks_result() {
    let s = server().await;
    let id = s.anns_session().await;
    let take = json!({ "sessionId": id, "subtaskId": "call-1" });
    let bobs = s.ok("bob", "code_subtask_notice_take", take.clone()).await;
    assert_eq!(bobs, false);
    for first in [true, false] {
        let taken = s.ok("ann", "code_subtask_notice_take", take.clone()).await;
        assert_eq!(taken, first);
    }
}

const PICTURE: &str = "data:image/png;base64,STEERED";

#[tokio::test]
async fn a_chat_turn_answers_to_its_own_user() {
    let s = server().await;
    s.anns_chat().await;
    let steer = json!({ "conversationId": "c1", "message": "x" });
    let id = json!({ "conversationId": "c1" });

    let steered = s.ok("bob", "chat_steer_turn", steer.clone()).await;
    assert_eq!(steered, false);
    assert_eq!(s.ok("bob", "chat_cancel_turn", id.clone()).await, false);
    let web = s.post("bob", "/api/v1/chat/cancel", id.clone()).await;
    assert_ne!(web.unwrap_or_default()["cancelled"], true);
    let send = json!({ "req": { "conversationId": "c1", "content": "mine" } });
    assert!(s.rpc("bob", "chat_send_turn", send).await.is_err());

    assert_eq!(s.ok("ann", "chat_steer_turn", steer).await, true);
    assert_eq!(s.ok("ann", "chat_cancel_turn", id).await, true);
}

#[tokio::test]
async fn a_code_turn_answers_to_its_own_user() {
    let s = server().await;
    let id = s.anns_session().await;
    let session = json!({ "sessionId": id });
    let steer = json!({ "sessionId": id, "message": "x" });

    assert_eq!(s.ok("bob", "code_steer_turn", steer.clone()).await, false);
    assert_eq!(
        s.ok("bob", "code_cancel_turn", session.clone()).await,
        false
    );
    let seen = s.ok("bob", "code_turn_outcome", session.clone()).await;
    assert_eq!(seen, Value::Null);
    let send = json!({ "req": {
        "sessionId": id, "repoRoot": s.folder("bob"), "content": "mine" } });
    assert!(s.rpc("bob", "code_send_turn", send).await.is_err());

    assert_eq!(s.ok("ann", "code_steer_turn", steer).await, true);
    assert_eq!(s.ok("ann", "code_cancel_turn", session.clone()).await, true);
    for _ in 0..500 {
        if !s.code.session_busy(&id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Over, it is still only hers to read.
    let seen = s.ok("ann", "code_turn_outcome", session.clone()).await;
    assert_eq!(seen["finished"], true);
    assert_eq!(s.ok("bob", "code_turn_outcome", session).await, Value::Null);
}

#[tokio::test]
async fn a_picture_steered_into_a_turn_reaches_the_model() {
    for code in [false, true] {
        let s = server().await;
        s.model.tool_first.store(true, Ordering::SeqCst);
        let taken = if code {
            let id = s.anns_session().await;
            let steer = json!({ "sessionId": id, "message": "look", "images": [PICTURE] });
            s.ok("ann", "code_steer_turn", steer).await
        } else {
            s.anns_chat().await;
            let steer = json!({ "conversationId": "c1", "message": "look", "images": [PICTURE] });
            s.ok("ann", "chat_steer_turn", steer).await
        };
        assert_eq!(taken, true);
        s.model.gate.add_permits(10);
        let asked = s.asked(2).await[1].to_string();
        assert!(asked.contains("look") && asked.contains("STEERED"));
    }
}

#[tokio::test]
async fn a_code_save_says_when_the_session_was_saved_elsewhere() {
    let s = server().await;
    let root = json!({ "root": s.folder("ann") });
    let row = s.ok("ann", "code_session_create", root).await;
    let save = |text: &str| {
        json!({ "id": row["id"], "base": row["updated_at"], "thread":
            json!({ "version": 1, "messages": [{ "role": "user", "content": text }] }).to_string() })
    };
    let first = s.ok("ann", "code_session_save", save("one")).await;
    assert_eq!(first["saved"], true);
    let second = s.ok("ann", "code_session_save", save("two")).await;
    assert_eq!(second["saved"], false);
    assert_eq!(second["updated_at"], first["updated_at"]);
    let kept = s
        .ok("ann", "code_session_load", json!({ "id": row["id"] }))
        .await;
    assert!(kept["thread"].as_str().unwrap().contains("one"));
}

/// A host command that names a folder runs only in one the caller may use.
#[tokio::test]
async fn a_host_commands_folder_is_one_of_the_callers() {
    let s = server().await;
    let own = std::fs::canonicalize(s.folder("ann")).unwrap();
    let dotted = json!({ "parent": format!("{}/../ann", s.folder("ann")), "name": "x" });
    let given = s.ok("ann", "test_make_in", dotted).await;
    assert_eq!(given, json!(own));

    let theirs = json!({ "parent": s.folder("bob"), "name": "x" });
    let refused = s.rpc("ann", "test_make_in", theirs).await.unwrap_err();
    assert!(refused.contains("outside your folders"), "{refused}");
    for bad in [
        json!({ "name": "x" }),
        json!({ "parent": 1 }),
        json!([]),
        Value::Null,
    ] {
        assert!(s.rpc("ann", "test_make_in", bad).await.is_err());
    }
}

/// Core can't make a worktree, and a session or a fork in the folder itself
/// isn't what was asked for.
#[tokio::test]
async fn asking_for_a_worktree_is_refused() {
    let s = server().await;
    let root = s.folder("ann");
    let args = json!({ "root": root, "worktree": true });
    let refused = s.rpc("ann", "code_session_create", args).await;
    assert!(refused.unwrap_err().contains("worktree"));

    let args = json!({ "root": root, "worktree": false });
    let row = s.ok("ann", "code_session_create", args).await;
    let fork = |mode: &str| json!({ "id": row["id"], "at": 0, "mode": mode });
    let refused = s.rpc("ann", "code_session_fork", fork("worktree")).await;
    assert!(refused.unwrap_err().contains("worktree"));
    s.ok("ann", "code_session_fork", fork("readOnly")).await;
    let all = s.ok("ann", "code_session_list", json!({})).await;
    assert_eq!(all.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_page_asks_for_a_reply_to_be_read_aloud() {
    let s = server().await;
    let root = s.folder("ann");
    let id = |row: Value| row["id"].as_str().unwrap().to_string();
    let session = json!({ "root": root });
    let session = id(s.ok("ann", "code_session_create", session).await);
    let notebook = json!({ "title": "Laptops" });
    let notebook = id(s.ok("ann", "notebook_create", notebook).await);

    let chat = |spoken: bool| json!({ "req": { "conversationId": format!("c-{spoken}"), "content": "hi", "spoken": spoken } });
    let code = json!({ "req": { "sessionId": session, "repoRoot": root, "content": "hi", "spoken": true } });
    let note = json!({ "notebookId": notebook, "content": "hi", "spoken": true });
    for (n, (cmd, args, spoken)) in [
        ("chat_send_turn", chat(false), false),
        ("chat_send_turn", chat(true), true),
        ("code_send_turn", code, true),
        ("notebook_chat_send", note, true),
    ]
    .into_iter()
    .enumerate()
    {
        s.ok("ann", cmd, args).await;
        let asked = s.asked(n + 1).await;
        let system = asked[n]["messages"][0]["content"].as_str().unwrap();
        let told = system.ends_with(haruspex_core::prompts::SPOKEN_REPLY_HINT);
        assert_eq!(told, spoken, "{cmd}: {system}");
    }
}

/// Everyone's folder picker opens in their own folder. An admin can go up
/// from theirs, anyone else can't.
#[tokio::test]
async fn the_folder_picker_opens_in_ones_own_folder() {
    let s = server().await;
    let ann = s.core.db.list_users().unwrap();
    let ann = ann.iter().find(|u| u.name == "ann").unwrap();
    let admin = haruspex_core::db::UserPatch {
        admin: Some(true),
        ..Default::default()
    };
    s.core.db.update_user(&ann.id, &admin).unwrap();
    let own = |who: &str| {
        let folder = std::fs::canonicalize(s.folder(who)).unwrap();
        // Without Windows's `\\?\`, as the picker shows it.
        let folder = folder.to_string_lossy().into_owned();
        folder.trim_start_matches(r"\\?\").to_string()
    };
    for who in ["ann", "bob"] {
        let seen = s.ok(who, "host_folder_list", json!({})).await;
        assert_eq!(seen["path"], own(who));
        assert_eq!(seen["roots"][0], own(who));
        assert_eq!(seen["parent"].is_null(), who == "bob");
    }
}
