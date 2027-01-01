//! Integration tests for `haruspex-core::http_api` covering Owner/Guest auth,
//! Guest scope isolation, `WebInteractionDelegate` prompt round-trip, `SecretRedactor`
//! error scrubbing, SSE `Last-Event-ID` resync, and 2-hop peer-to-peer turn execution.

mod common;

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{json, Value};
use tokio::net::TcpListener;

use haruspex_core::chat::ChatTurnService;
use haruspex_core::db::InstanceDb;
use haruspex_core::events::CoreEvent;
use haruspex_core::http_api::{build_router, AuthConfig, HttpApiState, PeerTurnRequest};
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::jobs::JobRunner;
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::sse::{spawn_scripted_llm, sse_stream, sse_tool, text_delta};

fn mock_llm_reply(idx: usize, body: &Value) -> String {
    let has_tool = body["messages"]
        .as_array()
        .map(|arr| arr.iter().any(|m| m["role"] == "tool"))
        .unwrap_or(false);
    let first_user = body["messages"]
        .as_array()
        .and_then(|arr| arr.iter().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .unwrap_or("");

    if first_user == "ask-me" && !has_tool {
        sse_tool(
            "wp1",
            "ask_user_question",
            json!({ "question": "Pick a color" }),
        )
    } else if has_tool {
        let last = body["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap_or("");
        sse_stream(&[text_delta(&format!("Got: {last}"))], "stop", None)
    } else {
        let reply = format!("Peer reply #{idx}: {first_user}");
        sse_stream(&[text_delta(&reply)], "stop", None)
    }
}

async fn spawn_mock_llm() -> String {
    spawn_scripted_llm(mock_llm_reply).await.0
}

fn mock_descriptor(base_url: String) -> BackendDescriptor {
    BackendDescriptor {
        kind: BackendKind::Remote,
        capability_tier: ModelCapabilityTier::Medium,
        base_url,
        api_key: None,
        api_key_error: None,
        model_id: "mock-http".into(),
        calibration_key: Some("mock-http".into()),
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

/// Takes `echo` uploads and says what it was given.
struct StubUploads;

impl haruspex_core::http_api::UploadResolver for StubUploads {
    fn upload(
        &self,
        _user: Option<&str>,
        kind: &str,
        name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Option<Result<Value, String>> {
        match kind {
            "echo" => Some(Ok(
                json!({ "name": name, "mime": mime, "size": bytes.len() }),
            )),
            "refuse" => Some(Err("No thanks.".into())),
            _ => None,
        }
    }
}

/// Answers `host_echo` (reads) and `host_poke` (changes), as the desktop
/// answers its own commands.
struct StubHostRpc;

impl haruspex_core::http_api::HostRpc for StubHostRpc {
    fn access(&self, cmd: &str) -> Option<haruspex_core::http_api::HostRpcAccess> {
        use haruspex_core::http_api::HostRpcAccess;
        match cmd {
            "host_echo" => Some(HostRpcAccess::Read),
            "host_poke" => Some(HostRpcAccess::Drive),
            "host_admin" => Some(HostRpcAccess::Admin),
            _ => None,
        }
    }

    fn folder_arg(&self, _: &str) -> Option<haruspex_core::http_api::FolderArg> {
        None
    }

    fn call(
        &self,
        cmd: &str,
        args: Value,
        _: haruspex_core::http_api::HostRpcCaller,
    ) -> haruspex_core::http_api::HostRpcFuture {
        let cmd = cmd.to_string();
        Box::pin(async move {
            if args.get("fail").is_some() {
                return Err("The host said no.".to_string());
            }
            Ok(json!({ "cmd": cmd, "args": args }))
        })
    }
}

/// Reads text aloud as `WAV:<chars>:<voice>`, and fails on "fail".
struct StubSpeech;

impl haruspex_core::http_api::Speech for StubSpeech {
    fn speak(&self, text: String, voice: Option<String>) -> haruspex_core::http_api::SpeechFuture {
        Box::pin(async move {
            if text == "fail" {
                return Err("The speech engine didn't start.".to_string());
            }
            let voice = voice.as_deref().unwrap_or("default");
            Ok(format!("WAV:{}:{voice}", text.chars().count()).into_bytes())
        })
    }
}

struct StubMediaResolver;

impl haruspex_core::http_api::MediaResolver for StubMediaResolver {
    fn load_media(&self, _: Option<&str>, kind: &str, id: &str) -> Option<(Vec<u8>, String)> {
        match (kind, id) {
            ("images", "owner-img") => Some((b"OWNER-PNG".to_vec(), "image/png".into())),
            ("images", "guest-img") => Some((b"GUEST-PNG".to_vec(), "image/png".into())),
            ("notebook-files", "nb-file") => {
                Some((b"NOTEBOOK-PDF".to_vec(), "application/pdf".into()))
            }
            _ => None,
        }
    }

    fn guest_can_access(&self, conversation_id: &str, kind: &str, id: &str) -> bool {
        conversation_id == "guest-conv" && kind == "images" && id == "guest-img"
    }
}

async fn spawn_api_node(
    llm_url: &str,
) -> (tempfile::TempDir, String, Arc<HaruspexCore>, AuthConfig) {
    spawn_api_node_from(llm_url, None).await
}

/// [`spawn_api_node`] with every request coming from `peer`, as the real
/// listener records it.
async fn spawn_api_node_from(
    llm_url: &str,
    peer: Option<std::net::IpAddr>,
) -> (tempfile::TempDir, String, Arc<HaruspexCore>, AuthConfig) {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(InstanceDb::open(&dir.path().join("api.db")).unwrap());
    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let user = core.scopes.local().db;
    user.create_conversation("owner-conv", "Owner Chat")
        .unwrap();
    user.create_conversation("guest-conv", "Guest Chat")
        .unwrap();
    let chat = Arc::new(ChatTurnService::new(core.clone()));
    chat.set_test_descriptor(Some(mock_descriptor(llm_url.to_string())));
    let jobs = Arc::new(JobRunner::new(core.clone()));

    let auth = AuthConfig::new();
    auth.add_owner_token("owner-tok-123");
    auth.add_guest_token(
        "guest-tok-456",
        "guest-conv",
        vec!["web_search".into(), "ask_user_question".into()],
    );

    let spa_dir = dir.path().join("spa");
    std::fs::create_dir_all(spa_dir.join("assets")).unwrap();
    std::fs::write(
        spa_dir.join("index.html"),
        "<!doctype html><div id=app></div>",
    )
    .unwrap();
    std::fs::write(spa_dir.join("assets/app.js"), "console.log('haruspex');").unwrap();

    let state = HttpApiState::new(core.clone(), chat, jobs, auth.clone())
        .with_media(Arc::new(StubMediaResolver))
        .with_uploads(Arc::new(StubUploads))
        .with_host_rpc(Arc::new(StubHostRpc))
        .with_speech(Arc::new(StubSpeech))
        .with_spa_dir(spa_dir);
    // The owner server's own limit for every other route, as it wraps the
    // router (`haruspex-services` `owner::server`).
    let mut router = build_router(state).layer(axum::extract::DefaultBodyLimit::max(64 * 1024));
    if let Some(ip) = peer {
        router = router.layer(axum::Extension(haruspex_core::http_api::PeerIp(ip)));
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (dir, format!("http://{addr}"), core, auth)
}

#[tokio::test]
async fn owner_and_guest_auth_isolation_web_prompts_and_peer_turn() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, core, auth) = spawn_api_node(&llm_url).await;
    let client = reqwest::Client::new();

    // 1. Unauthenticated -> 401.
    let unauth = client
        .get(format!("{api_url}/api/v1/home"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Owner accesses /home, /jobs, /settings, /conversations.
    let home = client
        .get(format!("{api_url}/api/v1/home"))
        .bearer_auth("owner-tok-123")
        .send()
        .await
        .unwrap();
    assert_eq!(home.status(), StatusCode::OK);
    let home_json: Value = home.json().await.unwrap();
    assert_eq!(home_json["conversations"].as_array().unwrap().len(), 2);

    // 3. Guest is forbidden from /home, /jobs, /settings, and owner-conv.
    for path in [
        "/api/v1/home",
        "/api/v1/jobs",
        "/api/v1/settings",
        "/api/v1/conversations/owner-conv",
    ] {
        let resp = client
            .get(format!("{api_url}{path}"))
            .bearer_auth("guest-tok-456")
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "guest should be forbidden on {path}"
        );
    }

    // 4. Guest sees only their own conversation.
    let guest_convs: Value = client
        .get(format!("{api_url}/api/v1/conversations"))
        .bearer_auth("guest-tok-456")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(guest_convs.as_array().unwrap().len(), 1);
    assert_eq!(guest_convs[0]["id"], "guest-conv");

    // 5. Web ask_user_question round-trip via WebInteractionDelegate + /api/v1/prompts/reply.
    let mut rx = core.events.subscribe();
    let send_resp = client
        .post(format!("{api_url}/api/v1/chat/send"))
        .bearer_auth("guest-tok-456")
        .json(&json!({ "conversationId": "guest-conv", "content": "ask-me" }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), StatusCode::OK);

    // Wait for PromptRequest event on EventBus, then resolve via HTTP /api/v1/prompts/reply.
    let mut prompt_id = None;
    for _ in 0..100 {
        while let Some(ev) = rx.try_recv() {
            if let CoreEvent::PromptRequest {
                session_id,
                prompt_id: pid,
                ..
            } = ev.event
            {
                if session_id == "guest-conv" {
                    prompt_id = Some(pid);
                }
            }
        }
        if prompt_id.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let pid = prompt_id.expect("expected PromptRequest event");

    // An owner's device that may drive sessions but not approve cannot answer
    // for the user, and the prompt stays open for someone who can.
    struct DriveOnly;
    impl haruspex_core::http_api::TokenValidator for DriveOnly {
        fn validate(&self, candidate: &str) -> Option<haruspex_core::http_api::Role> {
            (candidate == "drive-only-tok").then(|| {
                haruspex_core::http_api::Role::owner_with_scopes(
                    haruspex_core::http_api::OwnerScopes::READ_DRIVE,
                )
            })
        }
    }
    auth.set_token_validator(Some(Arc::new(DriveOnly)));
    let unapproved = client
        .post(format!("{api_url}/api/v1/prompts/reply"))
        .bearer_auth("drive-only-tok")
        .json(&json!({
            "promptId": pid,
            "sessionId": "guest-conv",
            "payload": { "answer": "red" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unapproved.status(), StatusCode::FORBIDDEN);

    let reply_resp = client
        .post(format!("{api_url}/api/v1/prompts/reply"))
        .bearer_auth("guest-tok-456")
        .json(&json!({
            "promptId": pid,
            "sessionId": "guest-conv",
            "payload": { "answer": "blue" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reply_resp.status(), StatusCode::OK);

    // Wait for assistant reply to commit with "Got: blue".
    for _ in 0..100 {
        let conv = core
            .scopes
            .local()
            .db
            .get_conversation("guest-conv")
            .unwrap();
        if conv.messages.iter().any(|m| m.role == "assistant") {
            assert!(conv.messages.last().unwrap().content.contains("Got: blue"));
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 6. Direct 2-hop Rust<->Rust peer turn execution (ignores attacker-supplied URL, uses host backend).
    let peer_resp: Value = client
        .post(format!("{api_url}/api/v1/peer/turn"))
        .bearer_auth("owner-tok-123")
        .json(&PeerTurnRequest {
            prompt: "hello peer".into(),
            system_prompt: None,
            descriptor: Some(mock_descriptor("http://127.0.0.1:1".into())),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(peer_resp["answer"].as_str().unwrap().contains("hello peer"));
}

#[tokio::test]
async fn cookie_auth_rpc_dispatch_rbac_and_media_isolation() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, _core, _auth) = spawn_api_node(&llm_url).await;
    let client = reqwest::Client::new();

    // 1. Exchange Owner token for HttpOnly SameSite=Strict session cookie.
    let login_owner = client
        .post(format!("{api_url}/api/v1/auth/session"))
        .json(&json!({ "token": "owner-tok-123" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_owner.status(), StatusCode::OK);
    let owner_cookie = login_owner
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(owner_cookie.contains("__Host-haruspex_session=owner-tok-123"));
    assert!(owner_cookie.contains("HttpOnly"));
    assert!(owner_cookie.contains("SameSite=Strict"));

    // 2. Owner cookie WITHOUT X-Haruspex header is rejected (CSRF defence).
    let missing_csrf = client
        .post(format!("{api_url}/api/v1/rpc/home_snapshot"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=owner-tok-123",
        )
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_csrf.status(), StatusCode::FORBIDDEN);

    // Owner calls /api/v1/rpc/home_snapshot (with X-Haruspex: 1) and /api/v1/media/images/owner-img via cookie.
    let home_rpc = client
        .post(format!("{api_url}/api/v1/rpc/home_snapshot"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=owner-tok-123",
        )
        .header("X-Haruspex", "1")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(home_rpc.status(), StatusCode::OK);
    let owner_img = client
        .get(format!("{api_url}/api/v1/media/images/owner-img"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=owner-tok-123",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(owner_img.status(), StatusCode::OK);
    assert_eq!(
        owner_img
            .headers()
            .get(reqwest::header::X_CONTENT_TYPE_OPTIONS)
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(owner_img.bytes().await.unwrap().as_ref(), b"OWNER-PNG");
    // A notebook's files, which a browser's notebook pictures and Save a copy read.
    let nb_file = client
        .get(format!("{api_url}/api/v1/media/notebook-files/nb-file"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=owner-tok-123",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(nb_file.status(), StatusCode::OK);
    assert_eq!(nb_file.bytes().await.unwrap().as_ref(), b"NOTEBOOK-PDF");

    // 3. Guest cookie can read own conversation + own image, but gets 403 on owner RPCs & owner image.
    let guest_conv = client
        .post(format!("{api_url}/api/v1/rpc/db_get_conversation"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=guest-tok-456",
        )
        .header("X-Haruspex", "1")
        .json(&json!({ "id": "guest-conv" }))
        .send()
        .await
        .unwrap();
    assert_eq!(guest_conv.status(), StatusCode::OK);

    let guest_other = client
        .post(format!("{api_url}/api/v1/rpc/db_get_conversation"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=guest-tok-456",
        )
        .header("X-Haruspex", "1")
        .json(&json!({ "id": "owner-conv" }))
        .send()
        .await
        .unwrap();
    assert_eq!(guest_other.status(), StatusCode::FORBIDDEN);

    let guest_settings = client
        .post(format!("{api_url}/api/v1/rpc/settings_get_all"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=guest-tok-456",
        )
        .header("X-Haruspex", "1")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(guest_settings.status(), StatusCode::FORBIDDEN);

    let guest_own_img = client
        .get(format!("{api_url}/api/v1/media/images/guest-img"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=guest-tok-456",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(guest_own_img.status(), StatusCode::OK);

    let guest_owner_img = client
        .get(format!("{api_url}/api/v1/media/images/owner-img"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=guest-tok-456",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(guest_owner_img.status(), StatusCode::FORBIDDEN);
    let guest_nb_file = client
        .get(format!("{api_url}/api/v1/media/notebook-files/nb-file"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=guest-tok-456",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(guest_nb_file.status(), StatusCode::FORBIDDEN);

    // 4. Unified SvelteKit SPA static serving + CSP frame-ancestors 'none' + client-route fallback + /api/ 404.
    let index_resp = client.get(format!("{api_url}/")).send().await.unwrap();
    assert_eq!(index_resp.status(), StatusCode::OK);
    assert_eq!(
        index_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("frame-ancestors 'none'")
    );
    assert_eq!(
        index_resp
            .headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert!(index_resp.text().await.unwrap().contains("id=app"));

    let asset_resp = client
        .get(format!("{api_url}/assets/app.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(asset_resp.status(), StatusCode::OK);
    assert!(asset_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("javascript"));

    let spa_route = client
        .get(format!("{api_url}/chat/guest-conv"))
        .send()
        .await
        .unwrap();
    assert_eq!(spa_route.status(), StatusCode::OK);
    assert!(spa_route.text().await.unwrap().contains("id=app"));

    let api_missing = client
        .get(format!("{api_url}/api/v1/does-not-exist"))
        .send()
        .await
        .unwrap();
    assert_eq!(api_missing.status(), StatusCode::NOT_FOUND);

    // 5. Security guards: internal & remote settings sections rejected with 403.
    for sec in ["owner_tls", "owner_clients"] {
        let get_sec = client
            .post(format!("{api_url}/api/v1/rpc/settings_get_section"))
            .header(
                reqwest::header::COOKIE,
                "__Host-haruspex_session=owner-tok-123",
            )
            .header("X-Haruspex", "1")
            .json(&json!({ "section": sec }))
            .send()
            .await
            .unwrap();
        assert_eq!(get_sec.status(), StatusCode::FORBIDDEN);

        let put_sec = client
            .post(format!("{api_url}/api/v1/rpc/settings_update_section"))
            .header(
                reqwest::header::COOKIE,
                "__Host-haruspex_session=owner-tok-123",
            )
            .header("X-Haruspex", "1")
            .json(&json!({ "section": sec, "value": {} }))
            .send()
            .await
            .unwrap();
        assert_eq!(put_sec.status(), StatusCode::FORBIDDEN);
    }

    // Remote section and desktop-only keys (ownerApiAllowShell, sandboxNetAccess, binary paths) refused.
    let put_remote = client
        .post(format!("{api_url}/api/v1/rpc/settings_update_section"))
        .bearer_auth("owner-tok-123")
        .json(&json!({ "section": "remote", "value": { "ownerApiAllowShell": true } }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_remote.status(), StatusCode::FORBIDDEN);

    let put_browser_path = client
        .post(format!("{api_url}/api/v1/rpc/settings_update_section"))
        .bearer_auth("owner-tok-123")
        .json(&json!({ "section": "integrations", "value": { "browserPath": "/bin/sh" } }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_browser_path.status(), StatusCode::FORBIDDEN);

    let put_sandbox_net = client
        .post(format!("{api_url}/api/v1/rpc/settings_update_section"))
        .bearer_auth("owner-tok-123")
        .json(&json!({ "section": "integrations", "value": { "sandboxNetAccess": "all" } }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_sandbox_net.status(), StatusCode::FORBIDDEN);

    // 6. Remote shell gate: shell_*, core_run_python, core_reset_python all 403 when ownerApiAllowShell is false.
    for (cmd, body) in [
        ("shell_list_shells", json!({})),
        (
            "core_run_python",
            json!({ "sessionId": "s1", "code": "print(1)", "allowNetwork": false }),
        ),
        ("core_reset_python", json!({ "sessionId": "s1" })),
    ] {
        let denied = client
            .post(format!("{api_url}/api/v1/rpc/{cmd}"))
            .header(
                reqwest::header::COOKIE,
                "__Host-haruspex_session=owner-tok-123",
            )
            .header("X-Haruspex", "1")
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(
            denied.status(),
            StatusCode::FORBIDDEN,
            "{cmd} should be forbidden when remote shell is disabled"
        );
    }

    // 7. Cross-site Origin check -> 403.
    let cross_origin = client
        .post(format!("{api_url}/api/v1/rpc/home_snapshot"))
        .bearer_auth("owner-tok-123")
        .header(reqwest::header::ORIGIN, "https://evil.example")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_origin.status(), StatusCode::FORBIDDEN);

    // 8. Owner RPCs across notebooks, jobs, and code dispatch cleanly.
    let nb_create = client
        .post(format!("{api_url}/api/v1/rpc/notebook_create"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=owner-tok-123",
        )
        .header("X-Haruspex", "1")
        .json(&json!({ "title": "HTTP Test NB", "tags": ["audit"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(nb_create.status(), StatusCode::OK);
    let nb_list = client
        .post(format!("{api_url}/api/v1/rpc/notebook_list"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=owner-tok-123",
        )
        .header("X-Haruspex", "1")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(nb_list.status(), StatusCode::OK);
    assert!(nb_list.text().await.unwrap().contains("HTTP Test NB"));

    let jobs_list = client
        .post(format!("{api_url}/api/v1/rpc/db_list_jobs"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=owner-tok-123",
        )
        .header("X-Haruspex", "1")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(jobs_list.status(), StatusCode::OK);

    let code_list = client
        .post(format!("{api_url}/api/v1/rpc/code_session_list"))
        .header(
            reqwest::header::COOKIE,
            "__Host-haruspex_session=owner-tok-123",
        )
        .header("X-Haruspex", "1")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(code_list.status(), StatusCode::OK);
}

/// A server with no window: a device with Settings administers it, and may
/// change what a browser otherwise can't; one without Settings may not.
#[tokio::test]
async fn an_administrator_device_changes_what_stays_on_the_computer() {
    use haruspex_core::http_api::{OwnerScopes, Role, TokenValidator};

    struct AdminValidator;
    impl TokenValidator for AdminValidator {
        fn validate(&self, candidate: &str) -> Option<Role> {
            let admin = OwnerScopes {
                admin: true,
                ..OwnerScopes::ALL
            };
            match candidate {
                "admin-tok" => Some(Role::owner_device(admin, "dev-admin")),
                "settings-tok" => Some(Role::owner_device(OwnerScopes::ALL, "dev-settings")),
                _ => None,
            }
        }
    }

    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, core, auth) = spawn_api_node(&llm_url).await;
    auth.set_token_validator(Some(Arc::new(AdminValidator)));
    let client = reqwest::Client::new();
    let rpc = |tok: &'static str, cmd: &'static str, args: Value| {
        client
            .post(format!("{api_url}/api/v1/rpc/{cmd}"))
            .bearer_auth(tok)
            .json(&args)
            .send()
    };

    // The session says which device this is and that it administers.
    let session: Value = client
        .get(format!("{api_url}/api/v1/session"))
        .bearer_auth("admin-tok")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(session["role"], "owner");
    assert_eq!(session["scopes"]["admin"], true);
    assert_eq!(session["device_id"], "dev-admin");

    let remote = json!({ "section": "remote", "value": { "ownerApiBindAll": true } });
    let refused = rpc("settings-tok", "settings_update_section", remote.clone())
        .await
        .unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let saved = rpc("admin-tok", "settings_update_section", remote)
        .await
        .unwrap();
    assert_eq!(saved.status(), StatusCode::OK);
    let stored = haruspex_core::settings::get_section_value(
        &core.db,
        haruspex_core::settings::SettingsSection::Remote,
    )
    .unwrap()
    .unwrap();
    assert_eq!(stored["ownerApiBindAll"], true);

    let denied = rpc("settings-tok", "host_admin", json!({})).await.unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let allowed = rpc("admin-tok", "host_admin", json!({})).await.unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);
}

#[tokio::test]
async fn scoped_tokens_redacted_settings_merge_and_remote_workdir_checks() {
    use haruspex_core::http_api::{OwnerScopes, Role, TokenValidator};

    struct ScopedValidator;
    impl TokenValidator for ScopedValidator {
        fn validate(&self, candidate: &str) -> Option<Role> {
            match candidate {
                "read-only-tok" => Some(Role::owner_with_scopes(OwnerScopes::READ_ONLY)),
                "drive-no-settings-tok" => Some(Role::owner_with_scopes(OwnerScopes::READ_DRIVE)),
                _ => None,
            }
        }
    }

    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, core, auth) = spawn_api_node(&llm_url).await;
    auth.set_token_validator(Some(Arc::new(ScopedValidator)));
    let client = reqwest::Client::new();

    // Read-only device can list conversations & read settings, but cannot drive or write settings.
    let read_ok = client
        .post(format!("{api_url}/api/v1/rpc/db_list_conversations"))
        .bearer_auth("read-only-tok")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(read_ok.status(), StatusCode::OK);

    let read_drive_denied = client
        .post(format!("{api_url}/api/v1/rpc/notebook_create"))
        .bearer_auth("read-only-tok")
        .json(&json!({ "title": "Nope", "tags": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(read_drive_denied.status(), StatusCode::FORBIDDEN);

    // Drive-without-Settings (e.g. trusted LAN with trusted_settings=false) can drive, cannot write settings.
    let drive_ok = client
        .post(format!("{api_url}/api/v1/rpc/notebook_create"))
        .bearer_auth("drive-no-settings-tok")
        .json(&json!({ "title": "Allowed", "tags": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(drive_ok.status(), StatusCode::OK);

    let drive_settings_denied = client
        .post(format!("{api_url}/api/v1/rpc/settings_update_section"))
        .bearer_auth("drive-no-settings-tok")
        .json(&json!({ "section": "ui", "value": { "theme": "dark" } }))
        .send()
        .await
        .unwrap();
    assert_eq!(drive_settings_denied.status(), StatusCode::FORBIDDEN);

    // A browser's file upload: Drive needed, the name and type decoded, the
    // host's refusals and unknown kinds passed on.
    let upload =
        |tok: &'static str, kind: &'static str, name: &'static str, body: &'static [u8]| {
            client
                .post(format!("{api_url}/api/v1/upload/{kind}"))
                .bearer_auth(tok)
                .header("X-Haruspex", "1")
                .header("X-Name", name)
                .header("X-Mime", "text%2Fcsv")
                .body(body)
                .send()
        };
    let up_denied = upload("read-only-tok", "echo", "a.csv", b"x")
        .await
        .unwrap();
    assert_eq!(up_denied.status(), StatusCode::FORBIDDEN);
    let up_ok = upload("drive-no-settings-tok", "echo", "Big%20Cats.csv", b"a,b\n")
        .await
        .unwrap();
    assert_eq!(up_ok.status(), StatusCode::OK);
    assert_eq!(
        up_ok.json::<Value>().await.unwrap(),
        json!({ "name": "Big Cats.csv", "mime": "text/csv", "size": 4 })
    );
    let up_refused = upload("drive-no-settings-tok", "refuse", "a.csv", b"x")
        .await
        .unwrap();
    assert_eq!(up_refused.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        up_refused.json::<Value>().await.unwrap()["error"],
        "No thanks."
    );
    let up_unknown = upload("drive-no-settings-tok", "nope", "a.csv", b"x")
        .await
        .unwrap();
    assert_eq!(up_unknown.status(), StatusCode::NOT_FOUND);
    let up_empty = upload("drive-no-settings-tok", "echo", "a.csv", b"")
        .await
        .unwrap();
    assert_eq!(up_empty.status(), StatusCode::BAD_REQUEST);
    let up_pathy = upload("drive-no-settings-tok", "echo", "..%2Fa.csv", b"x")
        .await
        .unwrap();
    assert_eq!(up_pathy.status(), StatusCode::BAD_REQUEST);

    // Home's Jobs card asks for recent runs by the window's command name.
    for cmd in ["db_job_runs_list_recent", "db_recent_runs_list"] {
        let recent = client
            .post(format!("{api_url}/api/v1/rpc/{cmd}"))
            .bearer_auth("read-only-tok")
            .json(&json!({ "limit": 5 }))
            .send()
            .await
            .unwrap();
        assert_eq!(recent.status(), StatusCode::OK, "{cmd}");
        assert!(recent.json::<Value>().await.unwrap().is_array(), "{cmd}");
    }

    // The host's own commands: core checks the role the host asks for, then
    // passes the call and its arguments on.
    let host = |tok: &'static str, cmd: &'static str, args: Value| {
        client
            .post(format!("{api_url}/api/v1/rpc/{cmd}"))
            .bearer_auth(tok)
            .json(&args)
            .send()
    };
    let read = host("read-only-tok", "host_echo", json!({ "id": "v1" }))
        .await
        .unwrap();
    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(
        read.json::<Value>().await.unwrap(),
        json!({ "cmd": "host_echo", "args": { "id": "v1" } })
    );
    let poke_denied = host("read-only-tok", "host_poke", json!({})).await.unwrap();
    assert_eq!(poke_denied.status(), StatusCode::FORBIDDEN);
    let poke_ok = host("drive-no-settings-tok", "host_poke", json!({}))
        .await
        .unwrap();
    assert_eq!(poke_ok.status(), StatusCode::OK);
    let poke_err = host(
        "drive-no-settings-tok",
        "host_poke",
        json!({ "fail": true }),
    )
    .await
    .unwrap();
    assert_eq!(poke_err.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        poke_err.json::<Value>().await.unwrap()["error"],
        "The host said no."
    );
    let not_host = host("drive-no-settings-tok", "host_nope", json!({}))
        .await
        .unwrap();
    assert_eq!(not_host.status(), StatusCode::NOT_FOUND);

    // The browser's folder picker: a device that may drive lists a folder's
    // subfolders; a read-only one may not.
    let pick_root = tempfile::tempdir().unwrap();
    std::fs::create_dir(pick_root.path().join("project")).unwrap();
    std::fs::write(pick_root.path().join("notes.txt"), "x").unwrap();
    let list_args = json!({ "path": pick_root.path().to_string_lossy() });
    let list_denied = client
        .post(format!("{api_url}/api/v1/rpc/host_folder_list"))
        .bearer_auth("read-only-tok")
        .json(&list_args)
        .send()
        .await
        .unwrap();
    assert_eq!(list_denied.status(), StatusCode::FORBIDDEN);
    let listed = client
        .post(format!("{api_url}/api/v1/rpc/host_folder_list"))
        .bearer_auth("drive-no-settings-tok")
        .json(&list_args)
        .send()
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let listing: serde_json::Value = listed.json().await.unwrap();
    assert_eq!(listing["folders"], json!(["project"]));

    // Its New folder: the same rule, and the reply is the new folder's path.
    let create_args = json!({ "parent": pick_root.path().to_string_lossy(), "name": "fresh" });
    let create_denied = client
        .post(format!("{api_url}/api/v1/rpc/host_folder_create"))
        .bearer_auth("read-only-tok")
        .json(&create_args)
        .send()
        .await
        .unwrap();
    assert_eq!(create_denied.status(), StatusCode::FORBIDDEN);
    assert!(!pick_root.path().join("fresh").exists());
    let created = client
        .post(format!("{api_url}/api/v1/rpc/host_folder_create"))
        .bearer_auth("drive-no-settings-tok")
        .json(&create_args)
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let made: String = created.json().await.unwrap();
    assert!(made.ends_with("fresh"), "{made}");
    assert!(pick_root.path().join("fresh").is_dir());

    // Redacted settings round-trip preserves inline secrets instead of overwriting with [REDACTED].
    core.redactor.register("super-secret-proxy-pass");
    haruspex_core::settings::put_section_value(
        &core.db,
        haruspex_core::settings::SettingsSection::Integrations,
        &json!({
            "proxy": { "mode": "custom", "url": "http://alice:super-secret-proxy-pass@proxy:8080" },
            "memoryEnabled": true
        }),
    )
    .unwrap();
    let write_back = client
        .post(format!("{api_url}/api/v1/rpc/settings_update_section"))
        .bearer_auth("owner-tok-123")
        .json(&json!({
            "section": "integrations",
            "value": {
                "proxy": { "mode": "custom", "url": "http://alice:[REDACTED]@proxy:8080" },
                "memoryEnabled": false
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(write_back.status(), StatusCode::OK);
    let stored = haruspex_core::settings::get_section_value(
        &core.db,
        haruspex_core::settings::SettingsSection::Integrations,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        stored["proxy"]["url"],
        "http://alice:super-secret-proxy-pass@proxy:8080"
    );
    assert_eq!(stored["memoryEnabled"], false);

    // Remote workdir validation blocks filesystem root `/`.
    let root_wd = client
        .post(format!(
            "{api_url}/api/v1/rpc/db_set_conversation_working_dir"
        ))
        .bearer_auth("owner-tok-123")
        .json(&json!({ "id": "owner-conv", "path": "/" }))
        .send()
        .await
        .unwrap();
    assert_eq!(root_wd.status(), StatusCode::FORBIDDEN);

    // A browser runs the window's chat store, which uses the window's names.
    let window_wd = client
        .post(format!("{api_url}/api/v1/rpc/conversation_set_working_dir"))
        .bearer_auth("owner-tok-123")
        .json(&json!({ "id": "owner-conv", "path": "/" }))
        .send()
        .await
        .unwrap();
    assert_eq!(window_wd.status(), StatusCode::FORBIDDEN);
    let unread = client
        .post(format!("{api_url}/api/v1/rpc/conversation_set_unread"))
        .bearer_auth("owner-tok-123")
        .json(&json!({ "id": "owner-conv", "unread": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(unread.status(), StatusCode::OK);
    let listed = core.scopes.local().db.list_conversations().unwrap();
    assert!(listed.iter().any(|c| c.id == "owner-conv" && c.unread));
}

/// The value of the `name` cookie a response sets.
fn set_cookie(resp: &reqwest::Response, name: &str) -> Option<String> {
    resp.headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with(&format!("{name}=")))
        .map(str::to_string)
}

fn cookie_pair(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap().to_string()
}

#[tokio::test]
async fn guest_chat_link_cookie_chats_names_and_limits() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, core, auth) = spawn_api_node(&llm_url).await;
    let client = reqwest::Client::new();
    let session = |body: Value| {
        client
            .post(format!("{api_url}/api/v1/auth/session"))
            .json(&body)
            .send()
    };

    // Off: the link is nobody's credential.
    let off = session(json!({ "token": "guest-link-tok" })).await.unwrap();
    assert_eq!(off.status(), StatusCode::UNAUTHORIZED);

    auth.guests().set_link(Some("guest-link-tok".into()));
    let wrong = session(json!({ "token": "guest-link-nope" }))
        .await
        .unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);

    // The link: a lax, month-long guest cookie and a guest's role.
    let joined = session(json!({ "token": "guest-link-tok" })).await.unwrap();
    assert_eq!(joined.status(), StatusCode::OK);
    let set = set_cookie(&joined, "__Host-haruspex_guest").expect("guest cookie");
    assert!(
        set.contains("SameSite=Lax") && set.contains("Max-Age=2592000"),
        "{set}"
    );
    assert!(set_cookie(&joined, "__Host-haruspex_session").is_none());
    let role: Value = joined.json().await.unwrap();
    assert_eq!(role["role"], "guest");
    let conv = role["conversation_id"].as_str().unwrap().to_string();
    assert!(conv.starts_with("guest-") && conv.ends_with("-0"), "{conv}");
    assert!(role["allowed_tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t == "web_search"));
    let cookie = cookie_pair(&set);

    let as_guest = |method: reqwest::Method, path: &str, cookie: &str| {
        client
            .request(method, format!("{api_url}{path}"))
            .header("Cookie", cookie.to_string())
            .header("X-Haruspex", "1")
    };
    let me: Value = as_guest(reqwest::Method::GET, "/api/v1/session", &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(me["conversation_id"], conv);
    // No owner's data, and no cookie use without the CSRF header.
    let home = as_guest(reqwest::Method::GET, "/api/v1/home", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(home.status(), StatusCode::FORBIDDEN);
    let bare = client
        .post(format!("{api_url}/api/v1/rpc/db_get_conversation"))
        .header("Cookie", cookie.clone())
        .json(&json!({ "id": conv }))
        .send()
        .await
        .unwrap();
    assert_eq!(bare.status(), StatusCode::FORBIDDEN);

    // A name titles the chat.
    let named: Value = as_guest(reqwest::Method::POST, "/api/v1/guest/name", &cookie)
        .json(&json!({ "name": "  Ana\n" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(named["name"], "Ana");
    let sent = as_guest(reqwest::Method::POST, "/api/v1/rpc/chat_send_turn", &cookie)
        .json(&json!({ "conversationId": conv, "content": "hello there" }))
        .send()
        .await
        .unwrap();
    assert_eq!(sent.status(), StatusCode::OK);
    let saved = core.scopes.local().db.get_conversation(&conv).unwrap();
    assert_eq!(saved.title, "Ana: hello there");
    // Another chat is not this guest's; a long message is refused.
    let other = as_guest(reqwest::Method::POST, "/api/v1/rpc/chat_send_turn", &cookie)
        .json(&json!({ "conversationId": "owner-conv", "content": "hi" }))
        .send()
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::FORBIDDEN);
    let long = "x".repeat(33 * 1024);
    let too_long = as_guest(reqwest::Method::POST, "/api/v1/chat/send", &cookie)
        .json(&json!({ "conversationId": conv, "content": long }))
        .send()
        .await
        .unwrap();
    assert_eq!(too_long.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // New chat: the cookie moves on to the next conversation.
    let next = as_guest(reqwest::Method::POST, "/api/v1/guest/new-chat", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(next.status(), StatusCode::OK);
    let next_cookie = cookie_pair(&set_cookie(&next, "__Host-haruspex_guest").unwrap());
    let next_role: Value = next.json().await.unwrap();
    let next_conv = next_role["conversation_id"].as_str().unwrap();
    assert!(
        next_conv.ends_with("-1") && next_conv != conv,
        "{next_conv}"
    );
    assert_eq!(next_role["name"], "Ana");

    // The owner's list has the guest; rotating the link ends the cookie.
    assert_eq!(auth.guests().list().len(), 1);
    auth.guests().set_link(Some("guest-link-new".into()));
    let rotated = as_guest(reqwest::Method::GET, "/api/v1/session", &next_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(rotated.status(), StatusCode::UNAUTHORIZED);
}

struct TrustLoopback;

impl haruspex_core::http_api::GuestTrust for TrustLoopback {
    fn trusted(&self, peer_ip: std::net::IpAddr, _: &axum::http::HeaderMap) -> bool {
        peer_ip.is_loopback()
    }
}

#[tokio::test]
async fn guest_chat_lets_a_trusted_address_in_without_the_link_up_to_eight() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, _core, auth) =
        spawn_api_node_from(&llm_url, Some("127.0.0.1".parse().unwrap())).await;
    let client = reqwest::Client::new();
    let ask = || {
        client
            .get(format!("{api_url}/api/v1/session"))
            .header("X-Haruspex", "1")
            .send()
    };
    // Guest chat on, but no trust: a stranger is turned away.
    auth.guests().set_link(Some("guest-link-tok".into()));
    assert_eq!(ask().await.unwrap().status(), StatusCode::UNAUTHORIZED);

    auth.guests().set_trust(Some(Arc::new(TrustLoopback)));
    for _ in 0..haruspex_core::http_api::guests::MAX_GUESTS {
        let joined = ask().await.unwrap();
        assert_eq!(joined.status(), StatusCode::OK);
        assert!(set_cookie(&joined, "__Host-haruspex_guest").is_some());
    }
    assert_eq!(
        ask().await.unwrap().status(),
        StatusCode::SERVICE_UNAVAILABLE
    );

    // An owner's token still makes an owner, however trusted the address.
    let owner: Value = client
        .get(format!("{api_url}/api/v1/session"))
        .bearer_auth("owner-tok-123")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(owner["role"], "owner");
}

#[tokio::test]
async fn speak_reads_an_answer_aloud_for_a_guest() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, _core, auth) = spawn_api_node(&llm_url).await;
    auth.guests().set_link(Some("guest-link-tok".into()));
    let client = reqwest::Client::new();
    let joined = client
        .post(format!("{api_url}/api/v1/auth/session"))
        .json(&json!({ "token": "guest-link-tok" }))
        .send()
        .await
        .unwrap();
    let cookie = cookie_pair(&set_cookie(&joined, "__Host-haruspex_guest").unwrap());
    let speak = |body: Value, cookie: Option<&str>| {
        let mut req = client
            .post(format!("{api_url}/api/v1/speak"))
            .header("X-Haruspex", "1")
            .json(&body);
        if let Some(c) = cookie {
            req = req.header("Cookie", c.to_string());
        }
        req.send()
    };

    let heard = speak(json!({ "text": "Hello there" }), Some(&cookie))
        .await
        .unwrap();
    assert_eq!(heard.status(), StatusCode::OK);
    assert_eq!(heard.headers()["content-type"], "audio/wav");
    assert_eq!(heard.headers()["cache-control"], "no-store");
    assert_eq!(heard.bytes().await.unwrap(), "WAV:11:default");

    // A long answer is cut to its start, not refused.
    let long = speak(json!({ "text": "a".repeat(5000) }), Some(&cookie))
        .await
        .unwrap();
    assert_eq!(long.bytes().await.unwrap(), "WAV:4000:default");

    // A guest hears the default voice, whatever it asks for.
    let picked = speak(json!({ "text": "Hi", "voice": "am_adam" }), Some(&cookie))
        .await
        .unwrap();
    assert_eq!(picked.bytes().await.unwrap(), "WAV:2:default");

    // The owner's own browser hears Settings → Audio's voice; a name koko
    // couldn't take falls back to the default.
    let as_owner = |body: Value| {
        client
            .post(format!("{api_url}/api/v1/speak"))
            .header("X-Haruspex", "1")
            .bearer_auth("owner-tok-123")
            .json(&body)
            .send()
    };
    let mine = as_owner(json!({ "text": "Hi", "voice": "af_sky.4+af_nicole.5" }))
        .await
        .unwrap();
    assert_eq!(mine.bytes().await.unwrap(), "WAV:2:af_sky.4+af_nicole.5");
    let odd = as_owner(json!({ "text": "Hi", "voice": "../x y" }))
        .await
        .unwrap();
    assert_eq!(odd.bytes().await.unwrap(), "WAV:2:default");

    let empty = speak(json!({ "text": "  " }), Some(&cookie)).await.unwrap();
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
    let failed = speak(json!({ "text": "fail" }), Some(&cookie))
        .await
        .unwrap();
    assert_eq!(failed.status(), StatusCode::SERVICE_UNAVAILABLE);
    let nobody = speak(json!({ "text": "hi" }), None).await.unwrap();
    assert_eq!(nobody.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn owners_stay_local_while_guest_chat_opens_the_port() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, _core, auth) =
        spawn_api_node_from(&llm_url, Some("192.168.1.5".parse().unwrap())).await;
    let client = reqwest::Client::new();
    let as_owner = || {
        client
            .get(format!("{api_url}/api/v1/session"))
            .bearer_auth("owner-tok-123")
            .send()
    };
    assert_eq!(as_owner().await.unwrap().status(), StatusCode::OK);

    // Remote control on this computer only, guest chat on the network.
    auth.set_owner_local_only(true);
    auth.guests().set_link(Some("guest-link-tok".into()));
    assert_eq!(as_owner().await.unwrap().status(), StatusCode::UNAUTHORIZED);
    // A guest from the same address still gets in.
    let joined = client
        .post(format!("{api_url}/api/v1/auth/session"))
        .json(&json!({ "token": "guest-link-tok" }))
        .send()
        .await
        .unwrap();
    assert_eq!(joined.status(), StatusCode::OK);
    let cookie = cookie_pair(&set_cookie(&joined, "__Host-haruspex_guest").unwrap());
    let guest = client
        .get(format!("{api_url}/api/v1/session"))
        .header("Cookie", cookie)
        .header("X-Haruspex", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(guest.status(), StatusCode::OK);

    auth.set_owner_local_only(false);
    assert_eq!(as_owner().await.unwrap().status(), StatusCode::OK);
}

/// Trusts every address as an owner, as "My whole network" does.
struct TrustEveryoneAsOwner;

impl haruspex_core::http_api::PeerTrustChecker for TrustEveryoneAsOwner {
    fn trusted_role(
        &self,
        _: std::net::IpAddr,
        _: &axum::http::HeaderMap,
    ) -> Option<haruspex_core::http_api::Role> {
        Some(haruspex_core::http_api::Role::owner_all())
    }
}

#[tokio::test]
async fn a_trusted_owner_who_opens_the_guest_link_stays_the_owner() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, _core, auth) =
        spawn_api_node_from(&llm_url, Some("192.168.1.5".parse().unwrap())).await;
    auth.guests().set_link(Some("guest-link-tok".into()));
    auth.set_peer_trust(Some(Arc::new(TrustEveryoneAsOwner)));
    let client = reqwest::Client::new();
    let joined = client
        .post(format!("{api_url}/api/v1/auth/session"))
        .json(&json!({ "token": "guest-link-tok" }))
        .send()
        .await
        .unwrap();
    let cookie = cookie_pair(&set_cookie(&joined, "__Host-haruspex_guest").unwrap());
    let role = || async {
        client
            .get(format!("{api_url}/api/v1/session"))
            .header("Cookie", cookie.clone())
            .header("X-Haruspex", "1")
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["role"]
            .clone()
    };
    assert_eq!(role().await, "owner");

    // Owners from this computer only: the network address is a guest again.
    auth.set_owner_local_only(true);
    assert_eq!(role().await, "guest");
}

/// Vectors by meaning, for two meanings: loudness, and anything else.
struct LoudEmbedder;

impl haruspex_core::memory_embedder::MemoryEmbedder for LoudEmbedder {
    fn model_name(&self) -> &str {
        "loud-test"
    }
    fn available(&self) -> bool {
        true
    }
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        Ok(texts
            .iter()
            .map(|t| {
                let t = t.to_lowercase();
                if t.contains("loud") || t.contains("noisy") {
                    vec![1.0, 0.0]
                } else {
                    vec![0.0, 1.0]
                }
            })
            .collect())
    }
}

#[tokio::test]
async fn a_browsers_notebook_search_finds_by_meaning_when_it_asks() {
    let llm = spawn_mock_llm().await;
    let (_dir, api_url, core, _auth) = spawn_api_node(&llm).await;
    core.set_memory_embedder(Arc::new(LoudEmbedder));
    let nb = core
        .scopes
        .local()
        .db
        .notebook_create("Room notes", &[])
        .unwrap();
    core.scopes
        .local()
        .db
        .notebook_card_add(
            &nb.id,
            None,
            &haruspex_core::db::NewCard {
                kind: "text".into(),
                title: "Speakers".into(),
                body: "The speakers are far too loud at night.".into(),
                meta: "{}".into(),
                rows: None,
            },
            r#"{"kind":"user"}"#,
        )
        .unwrap();
    let embedder = LoudEmbedder;
    let embed = |t: &[String]| haruspex_core::memory_embedder::MemoryEmbedder::embed(&embedder, t);
    core.scopes
        .local()
        .db
        .notebook_embed_pending(&embed, "loud-test", 50)
        .unwrap();

    let client = reqwest::Client::new();
    let search = |semantic: bool| {
        client
            .post(format!("{api_url}/api/v1/rpc/notebook_search"))
            .bearer_auth("owner-tok-123")
            .json(&json!({ "query": "noisy", "limit": 5, "semantic": semantic }))
            .send()
    };
    let off: Value = search(false).await.unwrap().json().await.unwrap();
    assert_eq!(off, json!([]));
    let on: Value = search(true).await.unwrap().json().await.unwrap();
    assert_eq!(on[0]["notebook_title"], "Room notes", "{on}");
    assert_eq!(on[0]["card_title"], "Speakers", "{on}");
}

#[tokio::test]
async fn an_owner_sends_pictures_larger_than_the_servers_body_limit() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, _core, _auth) = spawn_api_node(&llm_url).await;
    let client = reqwest::Client::new();
    let send = |token: Option<&'static str>, body: Value| {
        let mut req = client
            .post(format!("{api_url}/api/v1/rpc/chat_send_turn"))
            .header("X-Haruspex", "1")
            .json(&body);
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        req.send()
    };
    // The server answers and closes with the body unread. Windows then resets
    // the connection, which can reach a client still sending before the answer.
    let refused = |res: reqwest::Result<reqwest::Response>, status: StatusCode| match res {
        Ok(res) => assert_eq!(res.status(), status),
        Err(e) => assert!(cfg!(windows) && e.is_request(), "{e:?}"),
    };
    // A photo as the input box attaches it: a data URL far past 64 KB.
    let picture = format!("data:image/jpeg;base64,{}", "A".repeat(1_048_576));
    let owner = send(
        Some("owner-tok-123"),
        json!({ "req": {
            "conversationId": "owner-conv",
            "content": "What is in this picture?",
            "images": [picture]
        } }),
    )
    .await
    .unwrap();
    assert_eq!(owner.status(), StatusCode::OK);

    // Nobody else gets a large body read: a guest is held to text...
    let guest = send(
        Some("guest-tok-456"),
        json!({ "conversationId": "guest-conv", "content": "x".repeat(100 * 1024) }),
    )
    .await;
    refused(guest, StatusCode::PAYLOAD_TOO_LARGE);
    // ...and a caller with no token is refused before the body is read.
    let stranger = send(
        None,
        json!({ "conversationId": "owner-conv", "content": "x".repeat(1_048_576) }),
    )
    .await;
    refused(stranger, StatusCode::UNAUTHORIZED);

    // Arguments that aren't JSON are still refused as the extractor did.
    let not_json = client
        .post(format!("{api_url}/api/v1/rpc/home_snapshot"))
        .header("X-Haruspex", "1")
        .bearer_auth("owner-tok-123")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(not_json.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

/// One user, `ann` with `long enough`, whose sign-ins are kept here.
#[derive(Default)]
struct OneUser {
    signed_in: std::sync::Mutex<Vec<String>>,
}

impl OneUser {
    fn role() -> haruspex_core::http_api::Role {
        haruspex_core::http_api::Role::owner_all().for_user(Some("ann-id".into()))
    }
}

impl haruspex_core::http_api::PasswordLogin for OneUser {
    fn enabled(&self) -> bool {
        true
    }
    fn sign_in(
        &self,
        name: &str,
        password: &str,
    ) -> Option<(String, haruspex_core::http_api::Role)> {
        (name == "ann" && password == "long enough").then(|| {
            let token = format!("hsu_{}", self.signed_in.lock().unwrap().len());
            self.signed_in.lock().unwrap().push(token.clone());
            (token, Self::role())
        })
    }
    fn sign_out(&self, token: &str) {
        self.signed_in.lock().unwrap().retain(|t| t != token);
    }
}

impl haruspex_core::http_api::TokenValidator for OneUser {
    fn validate(&self, candidate: &str) -> Option<haruspex_core::http_api::Role> {
        self.signed_in
            .lock()
            .unwrap()
            .iter()
            .any(|t| t == candidate)
            .then(Self::role)
    }
}

#[tokio::test]
async fn a_user_signs_in_with_a_password_for_thirty_days_and_out_again() {
    let llm_url = spawn_mock_llm().await;
    let peer = "192.0.2.7".parse().unwrap();
    let (_dir, api_url, _core, auth) = spawn_api_node_from(&llm_url, Some(peer)).await;
    let client = reqwest::Client::new();
    let login = |name: &str, password: &str| {
        client
            .post(format!("{api_url}/api/v1/auth/login"))
            .header("X-Haruspex", "1")
            .json(&json!({ "name": name, "password": password }))
            .send()
    };

    // No users: nothing to sign in as, and the page isn't offered a form.
    assert_eq!(
        login("ann", "long enough").await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    let anon: Value = client
        .get(format!("{api_url}/api/v1/session"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(anon["passwordLogin"], false);

    let users = Arc::new(OneUser::default());
    auth.set_password_login(Some(users.clone()));
    auth.set_token_validator(Some(users.clone()));
    let anon: Value = client
        .get(format!("{api_url}/api/v1/session"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(anon["passwordLogin"], true);

    let wrong = login("ann", "wrong").await.unwrap();
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    assert!(set_cookie(&wrong, "__Host-haruspex_session").is_none());

    let ok = login("ann", "long enough").await.unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let set = set_cookie(&ok, "__Host-haruspex_session").unwrap();
    assert!(set.contains("Max-Age=2592000"), "{set}");
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Strict"),
        "{set}"
    );
    let role: Value = ok.json().await.unwrap();
    assert_eq!(role["user_id"], "ann-id");
    assert_eq!(
        role["window"], true,
        "the desktop's page follows its window"
    );
    let cookie = cookie_pair(&set);

    // Each page load sets the cookie for another 30 days. A server with no
    // window says so.
    auth.set_settings_administers(true);
    let again = client
        .get(format!("{api_url}/api/v1/session"))
        .header("Cookie", &cookie)
        .header("X-Haruspex", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), StatusCode::OK);
    assert!(set_cookie(&again, "__Host-haruspex_session")
        .unwrap()
        .contains("Max-Age=2592000"));
    let role: Value = again.json().await.unwrap();
    assert_eq!(role["window"], false);

    // Signing out ends the sign-in on the server, not only in the browser.
    let out = client
        .post(format!("{api_url}/api/v1/auth/logout"))
        .header("Cookie", &cookie)
        .header("X-Haruspex", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(out.status(), StatusCode::OK);
    assert!(users.signed_in.lock().unwrap().is_empty());
    let gone = client
        .get(format!("{api_url}/api/v1/session"))
        .header("Cookie", &cookie)
        .header("X-Haruspex", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(gone.status(), StatusCode::UNAUTHORIZED);
    // The dead cookie goes, so the page's next calls don't bring it.
    assert!(set_cookie(&gone, "__Host-haruspex_session")
        .unwrap()
        .contains("Max-Age=0"));
    // A page bringing it again and again isn't locked out of signing in.
    for _ in 0..12 {
        let _ = client
            .get(format!("{api_url}/api/v1/session"))
            .header("Cookie", &cookie)
            .header("X-Haruspex", "1")
            .send()
            .await
            .unwrap();
    }
    assert_eq!(
        login("ann", "long enough").await.unwrap().status(),
        StatusCode::OK
    );

    // Wrong passwords count toward the address's throttle.
    for _ in 0..12 {
        let _ = login("ann", "wrong").await.unwrap();
    }
    assert_eq!(
        login("ann", "long enough").await.unwrap().status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// The first frame of an event stream opened with `last_id`: its event name
/// and id.
async fn first_frame(api_url: &str, last_id: Option<&str>) -> (String, String) {
    let mut req = reqwest::Client::new()
        .get(format!("{api_url}/api/v1/events"))
        .bearer_auth("owner-tok-123");
    if let Some(id) = last_id {
        req = req.header("Last-Event-ID", id);
    }
    let mut resp = req.send().await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let frame = String::from_utf8(resp.chunk().await.unwrap().unwrap().to_vec()).unwrap();
    let field = |name: &str| {
        frame
            .lines()
            .find_map(|l| l.strip_prefix(name))
            .unwrap_or_else(|| panic!("no {name} in {frame}"))
            .trim()
            .to_string()
    };
    (field("event:"), field("id:"))
}

#[tokio::test]
async fn a_page_that_missed_events_or_a_restart_is_told_to_read_again() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, core, _auth) = spawn_api_node(&llm_url).await;
    let publish = |core: &HaruspexCore| {
        core.events
            .publish(haruspex_core::events::CoreEvent::SettingsChanged {
                section: "ui".into(),
                by: None,
            });
    };
    publish(&core);
    let (event, id) = first_frame(&api_url, None).await;
    assert_eq!(event, "ready");
    // Nothing missed.
    assert_eq!(first_frame(&api_url, Some(&id)).await.0, "ready");
    publish(&core);
    let (event, later) = first_frame(&api_url, Some(&id)).await;
    assert_eq!(event, "resync");
    assert_ne!(later, id);

    // After a restart the count starts again: behind it, level with it and
    // past it, the page's number is from another run.
    let (_dir2, restarted, core2, _auth2) = spawn_api_node(&llm_url).await;
    for _ in 0..3 {
        assert_eq!(first_frame(&restarted, Some(&later)).await.0, "resync");
        publish(&core2);
    }
    // As are the plain numbers pages had before an update.
    assert_eq!(first_frame(&restarted, Some("3")).await.0, "resync");
}

/// The other pages and the windows follow a change, the page that made it
/// doesn't.
#[tokio::test]
async fn a_change_to_the_settings_says_which_page_made_it() {
    use haruspex_core::events::CoreEvent;
    use haruspex_core::settings::SettingsSection;
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, core, _auth) = spawn_api_node(&llm_url).await;
    let mut events = core.events.subscribe();
    let client = reqwest::Client::new();
    let rpc = |cmd: &'static str, args: Value| {
        client
            .post(format!("{api_url}/api/v1/rpc/{cmd}"))
            .bearer_auth("owner-tok-123")
            .json(&args)
            .send()
    };
    for (given, carried) in [
        (json!("page-1"), Some("page-1")),
        (Value::Null, None),
        // The windows would leave a change that passed for theirs.
        (json!(CoreEvent::BY_WINDOW), None),
        (json!("x".repeat(65)), None),
    ] {
        let args = json!({ "section": "ui", "payload": { "theme": "dark" }, "by": given });
        let saved = rpc("settings_update_section", args).await.unwrap();
        assert_eq!(saved.status(), StatusCode::OK);
        assert_eq!(
            events.recv().await.unwrap().event,
            CoreEvent::SettingsChanged {
                section: "ui".into(),
                by: carried.map(str::to_string),
            }
        );
    }
    let reset = rpc("settings_reset_defaults", json!({})).await.unwrap();
    assert_eq!(reset.status(), StatusCode::OK);
    for section in SettingsSection::FRONTEND_SECTIONS {
        assert_eq!(
            events.recv().await.unwrap().event,
            CoreEvent::settings_changed_by_page(*section, None)
        );
    }
}

#[tokio::test]
async fn signing_out_removes_every_cookie_that_lets_a_browser_in() {
    let llm_url = spawn_mock_llm().await;
    let (_dir, api_url, _core, _auth) = spawn_api_node(&llm_url).await;
    let out = reqwest::Client::new()
        .post(format!("{api_url}/api/v1/auth/logout"))
        .header("Cookie", "__Host-haruspex_session=owner-tok-123")
        .send()
        .await
        .unwrap();
    assert_eq!(out.status(), StatusCode::OK);
    for name in ["__Host-haruspex_session", "__Host-haruspex_guest"] {
        let set = set_cookie(&out, name).unwrap_or_else(|| panic!("{name} stays"));
        assert!(set.contains("Max-Age=0"), "{set}");
    }
}

/// Keeps what would go in the audit log.
#[derive(Default)]
struct Recorded(std::sync::Mutex<Vec<haruspex_core::http_api::AuditEvent>>);

impl haruspex_core::http_api::AuditSink for Recorded {
    fn record(&self, event: haruspex_core::http_api::AuditEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Recorded {
    fn take(&self) -> Vec<haruspex_core::http_api::AuditEvent> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[tokio::test]
async fn the_audit_log_gets_who_did_what_and_from_where() {
    use haruspex_core::db::AuditOutcome;
    let llm_url = spawn_mock_llm().await;
    let peer: std::net::IpAddr = "192.0.2.9".parse().unwrap();
    let (_dir, api_url, core, auth) = spawn_api_node_from(&llm_url, Some(peer)).await;
    let log = Arc::new(Recorded::default());
    auth.set_audit(Some(log.clone()));
    core.db.create_user("ann", "h", true, 0).unwrap();
    let client = reqwest::Client::new();
    let rpc = |cmd: &str, args: Value| {
        client
            .post(format!("{api_url}/api/v1/rpc/{cmd}"))
            .bearer_auth("owner-tok-123")
            .json(&args)
            .send()
    };

    // A settings write is recorded by its section, never its value.
    rpc(
        "settings_update_section",
        json!({ "section": "network", "value": { "proxy": { "password": "p4ss" } } }),
    )
    .await
    .unwrap();
    // Reading isn't.
    rpc("settings_get_all", json!({})).await.unwrap();
    let rows = log.take();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(row.action, "settings_update_section");
    assert_eq!(row.target.as_deref(), Some("network"));
    assert_eq!(row.peer, Some(peer));
    assert!(row.role.as_ref().is_some_and(|r| r.is_owner()));
    assert!(!format!("{row:?}").contains("p4ss"));

    // An administrator's command refused to someone who isn't one.
    let refused = rpc("host_admin", json!({})).await.unwrap();
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let rows = log.take();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].action, "host_admin");
    assert_eq!(rows[0].outcome, AuditOutcome::Refused);

    // Sign-ins: the name is kept only when it's a user's.
    let users = Arc::new(OneUser::default());
    auth.set_password_login(Some(users.clone()));
    let login = |name: &str, password: &str| {
        client
            .post(format!("{api_url}/api/v1/auth/login"))
            .header("X-Haruspex", "1")
            .json(&json!({ "name": name, "password": password }))
            .send()
    };
    login("ann", "long enough").await.unwrap();
    login("ann", "wrong").await.unwrap();
    login("hunter2", "x").await.unwrap();
    let rows = log.take();
    let sign_ins: Vec<_> = rows
        .iter()
        .map(|r| (r.action.as_str(), r.outcome, r.target.as_deref()))
        .collect();
    assert_eq!(
        sign_ins,
        [
            ("sign_in", AuditOutcome::Ok, None),
            ("sign_in", AuditOutcome::Refused, Some("ann")),
            ("sign_in", AuditOutcome::Refused, None),
        ]
    );
    assert_eq!(
        rows[0].role.as_ref().and_then(|r| r.user_id()),
        Some("ann-id")
    );

    // A wrong pairing code, then the throttle, once, when it locks the
    // address out.
    client
        .post(format!("{api_url}/api/v1/auth/session"))
        .json(&json!({ "token": "not-a-code" }))
        .send()
        .await
        .unwrap();
    for _ in 0..12 {
        login("ann", "wrong").await.unwrap();
    }
    let rows = log.take();
    assert_eq!(rows[0].action, "pair");
    assert_eq!(rows[0].outcome, AuditOutcome::Refused);
    let throttled: Vec<_> = rows.iter().filter(|r| r.action == "throttled").collect();
    assert_eq!(throttled.len(), 1, "{rows:?}");
    assert_eq!(throttled[0].peer, Some(peer));
}
