//! An App Toolchest for the tests: its MCP endpoint, with canned answers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::test_support::{Authority, Serving};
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
    /// Makes apps and serves their git repositories, for the deploy tests.
    pub apps: Option<Arc<Apps>>,
}

impl Default for Mock {
    fn default() -> Self {
        Self {
            can_create: true,
            jobs: true,
            signed_in: true,
            apps: None,
        }
    }
}

pub enum Running {
    Plain(tokio::task::JoinHandle<()>),
    Tls(Serving),
}

impl Running {
    /// Take the server down, its open connections included.
    pub async fn stop(self) {
        match self {
            Self::Plain(task) => {
                task.abort();
                let _ = task.await;
            }
            Self::Tls(serving) => {
                let _ = serving.shutdown.send(true);
                let _ = serving.task.await;
            }
        }
    }
}

/// A supervisor connected to `mock` as the server `at`.
pub async fn connected(mock: Mock) -> (McpSupervisor, Running) {
    let (base, running) = serve(mock, None).await;
    (connect(&base, None).await.unwrap(), running)
}

/// A supervisor connected to the mock at `base` as the server `at`, which
/// trusts `ca` for it.
pub async fn connect(base: &str, ca: Option<&str>) -> Result<McpSupervisor, String> {
    let sup = McpSupervisor::new(None);
    let config = HttpConfig::bearer(&format!("{base}/mcp"), None).own_ca(ca);
    sup.connect_remote("at", &config, None, None, ProxyUse::Never)
        .await?;
    Ok(sup)
}

/// `mock` at an address of its own: over HTTPS with a certificate `authority`
/// signed, when there is one.
pub async fn serve(mock: Mock, authority: Option<&Authority>) -> (String, Running) {
    let polls = Arc::new(AtomicUsize::new(0));
    let apps = mock.apps.clone();
    let named = mock.apps.clone();
    let app = axum::Router::new().route(
        "/mcp",
        axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
            let (mock, polls) = (mock.clone(), polls.clone());
            async move {
                let answer = answer(&mock, &polls, &body);
                let tool = body["params"]["name"].as_str().unwrap_or_default();
                match &mock.apps {
                    Some(apps) => apps.deliver(tool, answer).await,
                    None => answer,
                }
            }
        }),
    );
    let app = app.fallback(move |req: axum::extract::Request| {
        let apps = apps.clone();
        async move {
            match apps {
                Some(apps) => apps.git(req).await,
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    let (base, running) = match authority {
        Some(authority) => {
            let serving = authority.serve(app).await;
            let base = format!("https://127.0.0.1:{}", serving.port);
            (base, Running::Tls(serving))
        }
        None => {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let task = tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            (base, Running::Plain(task))
        }
    };
    if let Some(apps) = named {
        apps.move_to(&base);
    }
    (base, running)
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
            let mut names = vec!["apps_list", "apps_create", "apps_lookup"];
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
            if let Some(apps) = &mock.apps {
                if apps.away.load(Ordering::SeqCst) {
                    return StatusCode::BAD_GATEWAY.into_response();
                }
                if apps.drop_poll.load(Ordering::SeqCst) && body["params"]["name"] == "job_status" {
                    apps.drop_poll.store(false, Ordering::SeqCst);
                    return StatusCode::BAD_GATEWAY.into_response();
                }
            }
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
    match &mock.apps {
        Some(apps) if name != "templates_list" => return apps.tool(name, args),
        _ => {}
    }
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
        }, {"id": "next", "from": "a later server"}]}),
        "apps_create" => json!({"job_id": "j1", "status": "queued", "app": args["name"]}),
        "job_status" if args["job_id"] == "odd" => json!({
            "job_id": "odd", "type": "teleport", "app": "notes", "status": "folding",
            "step": "unfold", "result": {"any": ["thing"]}, "error": null
        }),
        "job_status" => {
            assert_eq!(args["wait_sec"], 2);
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

/// The apps of a mock that makes them: each a bare repository, reached over
/// HTTP with the tokens `app_connect` gave out.
pub struct Apps {
    dir: tempfile::TempDir,
    base: Mutex<String>,
    tokens: Mutex<HashMap<String, Vec<String>>>,
    /// Tools that fail the next time they are called.
    fail: Mutex<Vec<&'static str>>,
    /// Tools whose next answer gets lost, though they do their work.
    lose: Mutex<Vec<&'static str>>,
    /// The tool whose next answer waits for the permit.
    delay: Mutex<Option<(&'static str, Arc<tokio::sync::Notify>)>>,
    /// Each app's id, also while it is being made.
    ids: Mutex<HashMap<String, String>>,
    /// The id of the app each request made.
    requests: Mutex<HashMap<String, String>>,
    /// The apps this connection may not use.
    pub no_access: Mutex<Vec<String>>,
    /// Whether an app whose job fails stays, which is rare.
    pub keep_failed: AtomicBool,
    /// Whether `apps_list` names every app there is.
    pub list_all: AtomicBool,
    /// The app whose job is still going, until it is cancelled.
    held: Mutex<Option<String>>,
    hold: AtomicBool,
    /// Whether the next creation's job ends in an error.
    fail_job: AtomicBool,
    /// Whether the next `job_status` gets no answer from App Toolchest.
    pub drop_poll: AtomicBool,
    /// Whether it answers nothing at all.
    pub away: AtomicBool,
    job: Mutex<Value>,
    /// What `app_status` says of the data, and of the live commit.
    pub split: Mutex<Option<bool>>,
    pub backend: Mutex<Option<&'static str>>,
    pub live: Mutex<Option<String>>,
    pub promotions: Mutex<Value>,
    /// What `app_sync_status` says instead of `synced`, and its last job.
    pub sync: Mutex<Option<(&'static str, Value)>>,
    /// The arguments of the last call of each tool.
    args: Mutex<HashMap<String, Value>>,
    pub calls: Mutex<Vec<String>>,
}

impl Apps {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            dir: tempfile::tempdir().unwrap(),
            base: Mutex::default(),
            tokens: Mutex::default(),
            fail: Mutex::default(),
            lose: Mutex::default(),
            delay: Mutex::default(),
            ids: Mutex::default(),
            requests: Mutex::default(),
            no_access: Mutex::default(),
            keep_failed: AtomicBool::new(false),
            list_all: AtomicBool::new(false),
            held: Mutex::default(),
            hold: AtomicBool::new(false),
            fail_job: AtomicBool::new(false),
            drop_poll: AtomicBool::new(false),
            away: AtomicBool::new(false),
            job: Mutex::default(),
            split: Mutex::default(),
            backend: Mutex::default(),
            live: Mutex::default(),
            promotions: Mutex::default(),
            sync: Mutex::default(),
            args: Mutex::default(),
            calls: Mutex::default(),
        })
    }

    pub fn fail_next(&self, tool: &'static str) {
        self.fail.lock().unwrap().push(tool);
    }

    /// The next answer of `tool` gets lost.
    pub fn lose_next(&self, tool: &'static str) {
        self.lose.lock().unwrap().push(tool);
    }

    /// The next answer of `tool` comes once the result is notified.
    pub fn delay_next(&self, tool: &'static str) -> Arc<tokio::sync::Notify> {
        let go = Arc::new(tokio::sync::Notify::new());
        *self.delay.lock().unwrap() = Some((tool, go.clone()));
        go
    }

    async fn deliver(&self, tool: &str, answer: Response) -> Response {
        let wait = {
            let mut delay = self.delay.lock().unwrap();
            match &*delay {
                Some((name, _)) if *name == tool => delay.take(),
                _ => None,
            }
        };
        if let Some((_, go)) = wait {
            go.notified().await;
        }
        let mut lose = self.lose.lock().unwrap();
        match lose.iter().position(|t| *t == tool) {
            Some(at) => {
                lose.remove(at);
                StatusCode::BAD_GATEWAY.into_response()
            }
            None => answer,
        }
    }

    /// Delete `app`, as App Toolchest's own pages do.
    pub fn delete(&self, app: &str) {
        self.ids.lock().unwrap().remove(app);
        self.tokens.lock().unwrap().remove(app);
        let _ = std::fs::remove_dir_all(self.repo(app));
    }

    /// Finish the job that was held.
    pub fn finish_held(&self) {
        let app = self.held.lock().unwrap().take().unwrap();
        self.make(&app, false);
        self.job.lock().unwrap()["status"] = json!("succeeded");
    }

    /// `apps_lookup` for the app that has `id`.
    fn found(&self, id: Option<&String>, none: &str) -> Value {
        let ids = self.ids.lock().unwrap();
        let app = ids.iter().find(|(_, i)| Some(*i) == id).map(|(app, _)| app);
        let Some(app) = app else {
            return json!({ "result": none });
        };
        if self.no_access.lock().unwrap().contains(app) {
            return json!({"result": "no_access", "app_id": id});
        }
        let status = match self.held.lock().unwrap().as_ref() {
            Some(held) if held == app => "creating",
            _ => "running",
        };
        json!({"result": "exists", "app": app, "app_id": id, "status": status})
    }

    /// An app somebody made, with its id.
    pub fn add(&self, app: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.ids.lock().unwrap().insert(app.into(), id.clone());
        self.make(app, false);
        id
    }

    /// The next creation's job ends in an error.
    pub fn fail_next_job(&self) {
        self.fail_job.store(true, Ordering::SeqCst);
    }

    /// The next creation's job goes on until it is cancelled.
    pub fn hold_next_job(&self) {
        self.hold.store(true, Ordering::SeqCst);
    }

    /// Have its repositories at `base` from now on.
    pub fn move_to(&self, base: &str) {
        *self.base.lock().unwrap() = base.to_string();
    }

    pub fn git_url(&self, app: &str) -> String {
        format!("{}/git/{app}.git", self.base.lock().unwrap())
    }

    pub fn tokens(&self, app: &str) -> Vec<String> {
        self.tokens
            .lock()
            .unwrap()
            .get(app)
            .cloned()
            .unwrap_or_default()
    }

    /// Revoke every token of `app`, as App Toolchest's Connections page does.
    pub fn revoke_all(&self, app: &str) {
        self.tokens.lock().unwrap().remove(app);
    }

    /// What `tool` was last called with.
    pub fn last_args(&self, tool: &str) -> Value {
        self.args.lock().unwrap()[tool].clone()
    }

    /// How often `tool` was called.
    pub fn called(&self, tool: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| *c == tool)
            .count()
    }

    pub fn repo(&self, app: &str) -> std::path::PathBuf {
        self.dir.path().join(format!("{app}.git"))
    }

    /// The commit at the head of the app's main.
    pub fn head(&self, app: &str) -> Option<String> {
        let out = std::process::Command::new("git")
            .args(["rev-parse", "--verify", "-q", "main"])
            .current_dir(self.repo(app))
            .output()
            .unwrap();
        let ok = out.status.success();
        ok.then(|| String::from_utf8(out.stdout).unwrap().trim().to_string())
    }

    fn make(&self, app: &str, empty: bool) {
        let git = |dir: &std::path::Path, args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(ok.status.success(), "{ok:?}");
        };
        let bare = self.repo(app);
        std::fs::create_dir(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare", "-b", "main"]);
        git(&bare, &["config", "http.receivepack", "true"]);
        if !empty {
            let work = tempfile::tempdir().unwrap();
            git(work.path(), &["init", "-q", "-b", "main"]);
            std::fs::write(work.path().join("AGENTS.md"), "rules\n").unwrap();
            git(work.path(), &["add", "."]);
            git(work.path(), &["commit", "-q", "-m", "starter"]);
            git(work.path(), &["push", "-q", bare.to_str().unwrap(), "main"]);
        }
    }

    fn tool(&self, name: &str, args: &Value) -> Result<Value, String> {
        self.calls.lock().unwrap().push(name.to_string());
        self.args.lock().unwrap().insert(name.into(), args.clone());
        {
            let mut fail = self.fail.lock().unwrap();
            if let Some(at) = fail.iter().position(|t| *t == name) {
                fail.remove(at);
                return Err(format!("{name} went wrong"));
            }
        }
        let app = args["app"].as_str().unwrap_or_default().to_string();
        let ended = |status: &str, error: Value| {
            json!({"job_id": "j", "type": "create", "status": status, "step": "build",
                "result": null, "error": error})
        };
        Ok(match name {
            "apps_create" => {
                let app = args["name"].as_str().unwrap().to_string();
                if self.ids.lock().unwrap().contains_key(&app) {
                    return Err(format!("The name {app} is taken."));
                }
                let id = uuid::Uuid::new_v4().to_string();
                self.ids.lock().unwrap().insert(app.clone(), id.clone());
                if let Some(request) = args["request_id"].as_str() {
                    let mut requests = self.requests.lock().unwrap();
                    requests.insert(request.into(), id.clone());
                }
                *self.job.lock().unwrap() = if self.fail_job.swap(false, Ordering::SeqCst) {
                    if !self.keep_failed.load(Ordering::SeqCst) {
                        self.ids.lock().unwrap().remove(&app);
                    }
                    ended("failed", json!("The build failed."))
                } else if self.hold.swap(false, Ordering::SeqCst) {
                    *self.held.lock().unwrap() = Some(app);
                    ended("running", Value::Null)
                } else {
                    self.make(&app, args["empty"] == true);
                    ended("succeeded", Value::Null)
                };
                json!({"job_id": "j", "status": "queued", "app_id": id})
            }
            "apps_lookup" => match args["request_id"].as_str() {
                Some(request) => {
                    let id = self.requests.lock().unwrap().get(request).cloned();
                    self.found(id.as_ref(), "unknown")
                }
                None => self.found(args["app_id"].as_str().map(String::from).as_ref(), "gone"),
            },
            "job_status" => self.job.lock().unwrap().clone(),
            "job_cancel" => {
                let app = self.held.lock().unwrap().take().ok_or("It ended.")?;
                // A promotion's app is there, and stays.
                if !self.repo(&app).exists() {
                    self.ids.lock().unwrap().remove(&app);
                }
                *self.job.lock().unwrap() = ended("cancelled", Value::Null);
                ended("running", Value::Null)
            }
            "app_connect" => {
                if !self.repo(&app).exists() {
                    return Err(format!("No app {app}."));
                }
                let token = format!("tok-{app}-{}", uuid::Uuid::new_v4());
                let mut all = self.tokens.lock().unwrap();
                let tokens = all.entry(app.clone()).or_default();
                if args["replace"] == true {
                    tokens.clear();
                }
                tokens.push(token.clone());
                json!({"app": app, "git_url": self.git_url(&app), "username": "toolchest",
                    "token": token})
            }
            "app_sync_status" => {
                let head = self.head(&app);
                let state = if head.is_some() {
                    "synced"
                } else {
                    "waiting_for_first_push"
                };
                let (state, job) = self
                    .sync
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or((state, json!(null)));
                json!({"app": app, "state": state, "mainHead": head, "previewCommit": head,
                    "lastJob": job})
            }
            "app_promotions" => json!({"app": app, "promotions": *self.promotions.lock().unwrap()}),
            "apps_list" if self.list_all.load(Ordering::SeqCst) => {
                let ids = self.ids.lock().unwrap();
                let apps = ids
                    .iter()
                    .map(|(app, id)| json!({"name": app, "app_id": id}));
                json!({"apps": apps.collect::<Vec<_>>(), "hint": "admins, eves"})
            }
            // Whatever was made, the connection may use only this one.
            "apps_list" => json!({"canCreateApps": true, "apps": [{"name": "notes"}]}),
            "app_promote" => {
                let commit = args["ref"].clone();
                *self.job.lock().unwrap() = if self.fail_job.swap(false, Ordering::SeqCst) {
                    let mut job = ended("failed", json!("The build failed."));
                    job["log_tail"] = json!("src/main.ts: oops\n");
                    job
                } else if self.hold.swap(false, Ordering::SeqCst) {
                    *self.held.lock().unwrap() = Some(app);
                    ended("running", Value::Null)
                } else {
                    *self.live.lock().unwrap() = commit.as_str().map(String::from);
                    ended("succeeded", Value::Null)
                };
                json!({"job_id": format!("job-{name}")})
            }
            "app_restart" => json!({"job_id": format!("job-{name}")}),
            "app_exec" | "app_backup" | "app_rollback" => json!({"ok": true}),
            "app_status" => json!({"app": app, "status": "running",
                "app_id": self.ids.lock().unwrap().get(&app),
                "backend": *self.backend.lock().unwrap(),
                "split_data": *self.split.lock().unwrap(),
                "liveCommit": *self.live.lock().unwrap(),
                "previewUrl": format!("http://{app}-preview.localhost"),
                "liveUrl": format!("http://{app}.localhost")}),
            "app_logs"
            | "app_backups"
            | "preview_url"
            | "preview_screenshot"
            | "preview_console"
            | "pb_collections"
            | "pb_records"
            | "pb_migrations"
            | "db_query"
            | "template_guide"
            | "pb_migration_example" => json!({"tool": name}),
            other => return Err(format!("no tool {other}")),
        })
    }

    /// `git http-backend`, let in with one of the app's tokens.
    async fn git(&self, req: axum::extract::Request) -> Response {
        use base64::Engine;
        use tokio::io::AsyncWriteExt;
        let (parts, body) = req.into_parts();
        let path = parts.uri.path().to_string();
        let app = path
            .strip_prefix("/git/")
            .and_then(|p| p.split_once(".git/"))
            .map(|(app, _)| app.to_string())
            .unwrap_or_default();
        let header = |name: &str| {
            parts
                .headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        let let_in = self.tokens(&app).iter().any(|t| {
            let basic = base64::engine::general_purpose::STANDARD.encode(format!("toolchest:{t}"));
            header("authorization") == format!("Basic {basic}")
        });
        if !let_in {
            return (
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, r#"Basic realm="toolchest""#)],
            )
                .into_response();
        }
        let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        let mut child = tokio::process::Command::new("git")
            .arg("http-backend")
            .env("GIT_PROJECT_ROOT", self.dir.path())
            .env("GIT_HTTP_EXPORT_ALL", "1")
            .env("REMOTE_USER", "toolchest")
            .env("REQUEST_METHOD", parts.method.as_str())
            .env("PATH_INFO", path.trim_start_matches("/git"))
            .env("QUERY_STRING", parts.uri.query().unwrap_or_default())
            .env("CONTENT_TYPE", header("content-type"))
            .env("CONTENT_LENGTH", body.len().to_string())
            .env("HTTP_CONTENT_ENCODING", header("content-encoding"))
            .env("GIT_PROTOCOL", header("git-protocol"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let _ = stdin.write_all(&body).await;
        drop(stdin);
        let out = child.wait_with_output().await.unwrap().stdout;
        let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let mut response = Response::builder();
        for line in String::from_utf8_lossy(&out[..split]).lines() {
            let (name, value) = line.split_once(": ").unwrap();
            response = match name {
                "Status" => response.status(value[..3].parse::<u16>().unwrap()),
                _ => response.header(name, value),
            };
        }
        response
            .body(axum::body::Body::from(out[split + 4..].to_vec()))
            .unwrap()
    }
}
