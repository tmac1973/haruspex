//! A model on a local port that a test scripts with a closure, and the
//! OpenAI-style SSE bodies it answers with.
//!
//! `common::spawn_mock_llm` replays a list of [`super::Reply`]s for the job
//! tests. This one is for tests that pick each answer from the request.

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use futures_util::future::BoxFuture;
use futures_util::FutureExt;
use serde_json::{json, Value};
use tokio::net::TcpListener;

/// Every request body the model received, in order.
pub type Recorded = Arc<Mutex<Vec<Value>>>;

type ScriptFn = Arc<dyn Fn(usize, Value) -> BoxFuture<'static, (StatusCode, String)> + Send + Sync>;

#[derive(Clone)]
struct ScriptState {
    calls: Arc<AtomicUsize>,
    recorded: Recorded,
    script: ScriptFn,
}

async fn scripted_handler(
    State(state): State<ScriptState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    let idx = state.calls.fetch_add(1, Ordering::SeqCst);
    state.recorded.lock().unwrap().push(body.clone());
    let (status, payload) = (state.script)(idx, body).await;
    let content_type = if status.is_success() {
        "text/event-stream"
    } else {
        "application/json"
    };
    (status, [("content-type", content_type)], payload)
}

/// Start a model that answers request number `idx` (from 0) with whatever
/// the future `script` returns for it resolves to, so a test can hold an
/// answer back until it is ready. A status other than success is sent as
/// JSON. Returns its base URL and the requests it records.
pub async fn spawn_scripted_llm_async<F, Fut>(script: F) -> (String, Recorded)
where
    F: Fn(usize, Value) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = (StatusCode, String)> + Send + 'static,
{
    let recorded = Recorded::default();
    let state = ScriptState {
        calls: Arc::new(AtomicUsize::new(0)),
        recorded: recorded.clone(),
        script: Arc::new(move |idx, body| script(idx, body).boxed()),
    };
    let app = Router::new()
        .route("/v1/chat/completions", post(scripted_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), recorded)
}

/// Start a model that answers request number `idx` (from 0) with whatever
/// `script` returns for it. A status other than success is sent as JSON.
/// Returns its base URL and the requests it records.
pub async fn spawn_scripted_llm_with_status(
    script: impl Fn(usize, &Value) -> (StatusCode, String) + Send + Sync + 'static,
) -> (String, Recorded) {
    let script = Arc::new(script);
    spawn_scripted_llm_async(move |idx, body| {
        let reply = script(idx, &body);
        async move { reply }
    })
    .await
}

/// [`spawn_scripted_llm_with_status`] for a script that always succeeds.
pub async fn spawn_scripted_llm(
    script: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
) -> (String, Recorded) {
    spawn_scripted_llm_with_status(move |idx, body| (StatusCode::OK, script(idx, body))).await
}

/// A `usage` block.
pub fn usage(prompt: u64, completion: u64) -> Value {
    json!({
        "prompt_tokens": prompt,
        "completion_tokens": completion,
        "total_tokens": prompt + completion
    })
}

/// A delta that says `text`.
pub fn text_delta(text: &str) -> Value {
    json!({ "content": text })
}

/// A delta that calls each `(id, name, arguments)` in turn.
pub fn tool_calls_delta(calls: &[(&str, &str, Value)]) -> Value {
    let calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(i, (id, name, args))| {
            json!({
                "index": i,
                "id": id,
                "type": "function",
                "function": { "name": name, "arguments": serde_json::to_string(args).unwrap() }
            })
        })
        .collect();
    json!({ "tool_calls": calls })
}

/// One streamed answer: a chunk for each delta, then one that ends with
/// `finish` and carries `usage` when there is one, then `[DONE]`.
pub fn sse_stream(deltas: &[Value], finish: &str, usage: Option<Value>) -> String {
    let mut out = String::new();
    for delta in deltas {
        let chunk = json!({ "choices": [{ "delta": delta, "finish_reason": null }] });
        out.push_str(&format!("data: {chunk}\n\n"));
    }
    let mut last = json!({ "choices": [{ "delta": {}, "finish_reason": finish }] });
    if let Some(usage) = usage {
        last["usage"] = usage;
    }
    out.push_str(&format!("data: {last}\n\ndata: [DONE]\n\n"));
    out
}

/// An answer that says `text`, with a usage block.
pub fn sse_text(text: &str) -> String {
    sse_stream(&[text_delta(text)], "stop", Some(usage(20, 10)))
}

/// An answer that calls one tool, with no usage block.
pub fn sse_tool(id: &str, name: &str, args: Value) -> String {
    sse_stream(&[tool_calls_delta(&[(id, name, args)])], "tool_calls", None)
}
