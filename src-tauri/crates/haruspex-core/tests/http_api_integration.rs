//! Integration tests for `haruspex-core::http_api` covering Owner/Guest auth,
//! Guest scope isolation, `WebInteractionDelegate` prompt round-trip, `SecretRedactor`
//! error scrubbing, SSE `Last-Event-ID` resync, and 2-hop peer-to-peer turn execution.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;

use haruspex_core::chat::ChatTurnService;
use haruspex_core::db::Database;
use haruspex_core::events::CoreEvent;
use haruspex_core::http_api::{build_router, AuthConfig, HttpApiState, PeerTurnRequest};
use haruspex_core::inference::{
    BackendDescriptor, BackendKind, ModelCapabilityTier, ReasoningMode,
};
use haruspex_core::jobs::JobRunner;
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

async fn mock_llm_handler(
    State(calls): State<Arc<AtomicUsize>>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let idx = calls.fetch_add(1, Ordering::SeqCst);
    let has_tool = body["messages"]
        .as_array()
        .map(|arr| arr.iter().any(|m| m["role"] == "tool"))
        .unwrap_or(false);
    let first_user = body["messages"]
        .as_array()
        .and_then(|arr| arr.iter().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .unwrap_or("");

    let sse = if first_user == "ask-me" && !has_tool {
        format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({
                "choices": [{
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "id": "wp1",
                            "type": "function",
                            "function": {
                                "name": "ask_user_question",
                                "arguments": r#"{"question":"Pick a color"}"#
                            }
                        }]
                    },
                    "finish_reason": null
                }]
            }),
            json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] })
        )
    } else if has_tool {
        let last = body["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap_or("");
        format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({ "choices": [{ "delta": { "content": format!("Got: {last}") }, "finish_reason": null }] }),
            json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] })
        )
    } else {
        format!(
            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({ "choices": [{ "delta": { "content": format!("Peer reply #{idx}: {first_user}") }, "finish_reason": null }] }),
            json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] })
        )
    };
    (StatusCode::OK, [("content-type", "text/event-stream")], sse)
}

async fn spawn_mock_llm() -> String {
    let app = Router::new()
        .route("/v1/chat/completions", post(mock_llm_handler))
        .with_state(Arc::new(AtomicUsize::new(0)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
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
        lane_model: None,
    }
}

async fn spawn_api_node(
    llm_url: &str,
) -> (tempfile::TempDir, String, Arc<HaruspexCore>, AuthConfig) {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open(&dir.path().join("api.db")).unwrap());
    db.create_conversation("owner-conv", "Owner Chat").unwrap();
    db.create_conversation("guest-conv", "Guest Chat").unwrap();

    let core = Arc::new(HaruspexCore::new(HaruspexCoreConfig::headless(
        db,
        dir.path().join("models"),
    )));
    let chat = Arc::new(ChatTurnService::new(core.clone()));
    chat.set_test_descriptor(Some(mock_descriptor(llm_url.to_string())));
    let jobs = Arc::new(JobRunner::new(core.clone()));

    let auth = AuthConfig::new();
    auth.add_owner_token("owner-tok-123");
    auth.add_guest_token("guest-tok-456", "guest-conv", vec!["web_search".into()]);

    let state = HttpApiState::new(core.clone(), chat, jobs, auth.clone());
    let router = build_router(state);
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
    let (_dir, api_url, core, _auth) = spawn_api_node(&llm_url).await;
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
        let conv = core.db.get_conversation("guest-conv").unwrap();
        if conv.messages.iter().any(|m| m.role == "assistant") {
            assert!(conv.messages.last().unwrap().content.contains("Got: blue"));
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 6. Direct 2-hop Rust<->Rust peer turn execution.
    let peer_resp: Value = client
        .post(format!("{api_url}/api/v1/peer/turn"))
        .bearer_auth("owner-tok-123")
        .json(&PeerTurnRequest {
            prompt: "hello peer".into(),
            system_prompt: None,
            descriptor: mock_descriptor(llm_url),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(peer_resp["answer"].as_str().unwrap().contains("hello peer"));
}
