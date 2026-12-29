//! An App Toolchest for the tests: its MCP endpoint, with canned answers.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use crate::mcp::http::HttpConfig;
use crate::mcp::McpSupervisor;
use crate::proxy::ProxyUse;

#[derive(Clone)]
pub struct Mock {
    pub can_create: bool,
    /// Whether it has `job_status`.
    pub jobs: bool,
    /// Whether calls are let through; connecting always is.
    pub signed_in: bool,
}

impl Default for Mock {
    fn default() -> Self {
        Self {
            can_create: true,
            jobs: true,
            signed_in: true,
        }
    }
}

pub struct Running(tokio::task::JoinHandle<()>);

impl Running {
    /// Take the server down, its open connections included.
    pub async fn stop(self) {
        self.0.abort();
        let _ = self.0.await;
    }
}

/// A supervisor connected to `mock` as the server `at`.
pub async fn connected(mock: Mock) -> (McpSupervisor, Running) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let polls = Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new().route(
        "/mcp",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let (mock, polls) = (mock.clone(), polls.clone());
            async move { answer(&mock, &polls, &body) }
        }),
    );
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let sup = McpSupervisor::new(None);
    sup.connect_remote(
        "at",
        &HttpConfig::bearer(&url, None),
        None,
        None,
        ProxyUse::Never,
    )
    .await
    .unwrap();
    (sup, Running(task))
}

fn answer(mock: &Mock, polls: &AtomicUsize, body: &Value) -> Response {
    let id = body.get("id").cloned();
    let ok = |result: Value| {
        // Closed after each answer, so a stopped server is really gone.
        (
            [(header::CONNECTION, "close")],
            axum::Json(json!({"jsonrpc": "2.0", "id": id, "result": result})),
        )
            .into_response()
    };
    match body["method"].as_str() {
        Some("initialize") => ok(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "app-toolchest", "version": "0"}
        })),
        Some("tools/list") => {
            let mut names = vec!["apps_list", "apps_create"];
            if mock.jobs {
                names.push("job_status");
            }
            let tools: Vec<Value> = names
                .iter()
                .map(|n| json!({"name": n, "inputSchema": {"type": "object"}}))
                .collect();
            ok(json!({ "tools": tools }))
        }
        Some("tools/call") if !mock.signed_in => (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, r#"Bearer realm="at""#)],
        )
            .into_response(),
        Some("tools/call") => {
            let args = &body["params"]["arguments"];
            match tool(mock, polls, body["params"]["name"].as_str().unwrap(), args) {
                Ok(v) => ok(json!({"content": [{"type": "text", "text": v.to_string()}]})),
                Err(e) => ok(json!({
                    "isError": true, "content": [{"type": "text", "text": e}]
                })),
            }
        }
        _ if id.is_none() => StatusCode::ACCEPTED.into_response(),
        _ => axum::Json(json!({
            "jsonrpc": "2.0", "id": id,
            "error": {"code": -32601, "message": "Method not found"}
        }))
        .into_response(),
    }
}

fn tool(mock: &Mock, polls: &AtomicUsize, name: &str, args: &Value) -> Result<Value, String> {
    Ok(match name {
        "apps_list" => json!({
            "canCreateApps": mock.can_create,
            "apps": [{
                "name": "notes", "status": "hibernating", "previewUrl": "http://p",
                "liveUrl": null, "previewCommit": null, "liveCommit": null, "mood": 7
            }]
        }),
        "templates_list" => json!({"templates": [{
            "id": "static", "title": "Static", "description": "d", "stack": "s",
            "backend": null, "version": "1.0.0", "supports_empty": true
        }]}),
        "apps_create" => json!({"job_id": "j1", "status": "queued", "app": args["name"]}),
        "job_status" if args["job_id"] == "odd" => json!({
            "job_id": "odd", "type": "teleport", "app": "notes", "status": "folding",
            "step": "unfold", "result": {"any": ["thing"]}, "error": null
        }),
        "job_status" => {
            assert_eq!(args["wait_sec"], 20);
            let status = match polls.fetch_add(1, Ordering::SeqCst) {
                0 => "running",
                _ => "succeeded",
            };
            json!({
                "job_id": "j1", "type": "create", "app": "notes", "status": status,
                "step": null, "result": null, "error": null
            })
        }
        "app_connect" if args["app"] == "odd" => json!("s3cret-token"),
        "app_connect" => json!({
            "app": "notes", "git_url": "http://h/git/notes.git", "username": "toolchest",
            "token": "s3cret-token", "clone_command": "git clone x"
        }),
        "app_status" => json!({
            "app": "notes", "status": "running", "split_data": true, "container": {}
        }),
        "app_sync_status" => json!({
            "app": "notes", "state": "synced", "mainHead": "abc", "previewCommit": "abc"
        }),
        "app_promote" => return Err("Nothing to promote.".into()),
        other => return Err(format!("no tool {other}")),
    })
}
