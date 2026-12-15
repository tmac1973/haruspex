//! The loopback server a headless `check_3d` page talks to.
//!
//! The page (`static/helpers/check3d-runner.js`) runs the same TypeScript as
//! the window's tool. It reads and writes the turn's files, runs build
//! modules in sandboxed frames and reports progress through this server.
//! One server serves one call, on `127.0.0.1:<random port>`, and stops when
//! the call ends.
//!
//! Every `/host/*` route needs the call's token in `x-hx-token`. The page
//! gets the token in its own URL (`/check3d?t=…`), and only the page knows
//! it. The two helper scripts and the frames need no token: the scripts are
//! the app's own, and a frame's id is random and lives only for the call.
//!
//! Paths follow the rules of the window's tool (`assetIo` in
//! `src/lib/agent/tools/_assetIo.ts`): `fs_read_bytes` and `fs_write_bytes`
//! against the turn's working folder, so a path outside it (or a link out of
//! it) is refused, and so is any write in a read-only session.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value};

use crate::sync_util::LockExt;

/// What the window's tool says when the session only reads
/// (`READ_ONLY_REFUSAL` in `src/lib/agent/tools/_codeTabProfile.ts`).
pub const READ_ONLY_REFUSAL: &str = "This session is read-only: it shares its folder with another session, so it can't write or edit files. Describe the change instead; the user can fork the session into its own worktree to make it.";

/// The header that carries the call's token.
pub const TOKEN_HEADER: &str = "x-hx-token";

/// The scripts the page and its frames load, by name.
pub const HELPER_SCRIPTS: &[&str] = &["three-kit.js", "check3d-runner.js"];

/// Room for a GLB with its textures, or a frame with its sources inlined.
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

/// The app's built frontend scripts (`static/helpers/`).
pub trait HelperAssets: Send + Sync {
    /// The bytes of `name` (one of [`HELPER_SCRIPTS`]), if the app has it.
    fn get(&self, name: &str) -> Option<Vec<u8>>;
}

/// Gets each stage of the call, as the page reports it.
pub type ProgressSink = Arc<dyn Fn(&str) + Send + Sync>;

/// What one call's server may do.
pub struct ServerConfig {
    /// The turn's working folder; `None` refuses every read and write.
    pub workdir: Option<PathBuf>,
    /// The session only reads: every write is refused.
    pub read_only: bool,
    pub assets: Arc<dyn HelperAssets>,
    pub progress: Option<ProgressSink>,
}

struct Shared {
    token: String,
    origin: String,
    config: ServerConfig,
    frames: Mutex<HashMap<String, String>>,
}

/// One running server. Dropping it stops the server and forgets its frames.
pub struct Check3dServer {
    shared: Arc<Shared>,
    task: tokio::task::JoinHandle<()>,
}

impl Check3dServer {
    /// Bind `127.0.0.1:0` and serve.
    pub async fn start(config: ServerConfig) -> Result<Self, String> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("could not open the 3D page's server: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = crate::hash_util::random_hex(32).map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            token,
            origin: format!("http://127.0.0.1:{port}"),
            config,
            frames: Mutex::default(),
        });
        let app = router(shared.clone());
        let task = tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                log::warn!("check_3d server stopped: {e}");
            }
        });
        Ok(Self { shared, task })
    }

    /// The page to open, with the token in its URL.
    pub fn page_url(&self) -> String {
        format!("{}/check3d?t={}", self.shared.origin, self.shared.token)
    }

    /// Forget the frames registered so far: a page that makes many calls
    /// (the models judge) would otherwise keep every build module it ran.
    pub fn clear_frames(&self) {
        self.shared.frames.lock_or_recover().clear();
    }

    #[cfg(test)]
    pub fn origin(&self) -> &str {
        &self.shared.origin
    }

    #[cfg(test)]
    pub fn token(&self) -> &str {
        &self.shared.token
    }
}

impl Drop for Check3dServer {
    fn drop(&mut self) {
        self.task.abort();
        self.shared.frames.lock_or_recover().clear();
    }
}

fn router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/check3d", get(page))
        .route("/helpers/{name}", get(helper))
        .route("/frame/{id}", get(frame))
        .route("/host/read", post(read))
        .route("/host/write", post(write))
        .route("/host/write-limit", post(write_limit))
        .route("/host/frame", post(register_frame))
        .route("/host/progress", post(progress))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(shared)
}

fn text(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        message.into(),
    )
        .into_response()
}

fn json_reply(value: Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        value.to_string(),
    )
        .into_response()
}

/// Whether the request carries the call's token.
fn authorised(shared: &Shared, headers: &HeaderMap) -> bool {
    headers
        .get(TOKEN_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t == shared.token)
}

fn forbidden() -> Response {
    text(StatusCode::FORBIDDEN, "This needs the call's token.")
}

/// The `path` of a JSON body, trimmed.
fn path_of(body: &[u8]) -> Result<String, &'static str> {
    let value: Value = serde_json::from_slice(body).map_err(|_| "The body is not JSON.")?;
    value
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .ok_or("The body names no path.")
}

async fn page(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if q.get("t") != Some(&shared.token) {
        return forbidden();
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        "<!doctype html><meta charset=\"utf-8\"><script src=\"/helpers/check3d-runner.js\"></script>",
    )
        .into_response()
}

async fn helper(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> Response {
    if !HELPER_SCRIPTS.contains(&name.as_str()) {
        return text(StatusCode::NOT_FOUND, "No such helper.");
    }
    match shared.config.assets.get(&name) {
        Some(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                // A frame runs in an opaque origin: it may load the kit
                // however its page asks to.
                (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            ],
            bytes,
        )
            .into_response(),
        None => text(
            StatusCode::NOT_FOUND,
            format!("{name} is not in this build of the app."),
        ),
    }
}

/// What a frame may do: run the model's build module and the bundled kit,
/// and draw. It reaches neither this server's other routes nor the network.
/// The window's frames get `artifact_csp` (`artifact_frame.rs`); this is that
/// policy with this origin's kit in place of the app's origins, and with no
/// `https:` sources, since a build module loads nothing from the web.
pub fn frame_csp(origin: &str) -> String {
    format!(
        "default-src 'none'; \
         script-src 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' blob: data: \
         {origin}/helpers/three-kit.js; \
         style-src 'unsafe-inline'; \
         img-src data: blob:; \
         font-src data:; \
         connect-src blob: data:; \
         worker-src blob:; \
         frame-src 'none'; \
         form-action 'none'; \
         base-uri 'none'"
    )
}

async fn frame(State(shared): State<Arc<Shared>>, Path(id): Path<String>) -> Response {
    let html = shared.frames.lock_or_recover().get(&id).cloned();
    match html {
        Some(html) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8".to_string()),
                (header::CACHE_CONTROL, "no-store".to_string()),
                (header::CONTENT_SECURITY_POLICY, frame_csp(&shared.origin)),
            ],
            html,
        )
            .into_response(),
        None => text(StatusCode::NOT_FOUND, "No such frame."),
    }
}

async fn register_frame(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorised(&shared, &headers) {
        return forbidden();
    }
    let Ok(html) = String::from_utf8(body.to_vec()) else {
        return text(StatusCode::BAD_REQUEST, "The frame is not UTF-8 text.");
    };
    let id = match crate::hash_util::random_hex(16) {
        Ok(id) => id,
        Err(e) => return text(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    shared.frames.lock_or_recover().insert(id.clone(), html);
    json_reply(json!({ "url": format!("{}/frame/{id}", shared.origin) }))
}

async fn read(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorised(&shared, &headers) {
        return forbidden();
    }
    let path = match path_of(&body) {
        Ok(p) => p,
        Err(e) => return text(StatusCode::BAD_REQUEST, e),
    };
    let Some(workdir) = shared.config.workdir.as_ref() else {
        return text(StatusCode::BAD_REQUEST, "This turn has no working folder.");
    };
    let workdir = workdir.to_string_lossy().into_owned();
    match crate::fs_tools::bytes::fs_read_bytes(workdir, path).await {
        Ok(bytes) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/octet-stream")],
            bytes,
        )
            .into_response(),
        Err(e) => text(StatusCode::NOT_FOUND, e),
    }
}

/// Why this call may not write `path` at all, or `None`. With `bytes`, the
/// write itself; without, only its refusals.
async fn refusal(shared: &Shared, path: &str, bytes: Option<Vec<u8>>) -> Option<String> {
    if shared.config.read_only {
        return Some(READ_ONLY_REFUSAL.to_string());
    }
    let Some(workdir) = shared.config.workdir.as_ref() else {
        return Some("This turn has no working folder to write into.".to_string());
    };
    let workdir = workdir.to_string_lossy().into_owned();
    let dry_run = bytes.is_none();
    // The window's tool replaces the GLB it wrote last time, as here.
    crate::fs_tools::bytes::fs_write_bytes(
        workdir,
        path.to_string(),
        bytes.unwrap_or_default(),
        Some(true),
        Some(dry_run),
    )
    .await
    .err()
    .map(|e| format!("Could not write {path}: {e}"))
}

async fn write_limit(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorised(&shared, &headers) {
        return forbidden();
    }
    let path = match path_of(&body) {
        Ok(p) => p,
        Err(e) => return text(StatusCode::BAD_REQUEST, e),
    };
    json_reply(json!({ "refusal": refusal(&shared, &path, None).await }))
}

async fn write(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    if !authorised(&shared, &headers) {
        return forbidden();
    }
    let Some(path) = q.get("path").map(|p| p.trim()).filter(|p| !p.is_empty()) else {
        return text(StatusCode::BAD_REQUEST, "The query names no path.");
    };
    json_reply(json!({ "refusal": refusal(&shared, path, Some(body.to_vec())).await }))
}

async fn progress(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Bytes) -> Response {
    if !authorised(&shared, &headers) {
        return forbidden();
    }
    let stage = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.get("stage").and_then(Value::as_str).map(str::to_string));
    if let (Some(stage), Some(sink)) = (stage, shared.config.progress.as_ref()) {
        sink(&stage);
    }
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Assets;

    impl HelperAssets for Assets {
        fn get(&self, name: &str) -> Option<Vec<u8>> {
            (name == "three-kit.js").then(|| b"window.THREE = {};".to_vec())
        }
    }

    async fn server(workdir: Option<PathBuf>, read_only: bool) -> Check3dServer {
        Check3dServer::start(ServerConfig {
            workdir,
            read_only,
            assets: Arc::new(Assets),
            progress: None,
        })
        .await
        .unwrap()
    }

    fn post(s: &Check3dServer, route: &str, token: Option<&str>) -> reqwest::RequestBuilder {
        let req = reqwest::Client::new().post(format!("{}{route}", s.origin()));
        match token {
            Some(t) => req.header(TOKEN_HEADER, t),
            None => req,
        }
    }

    #[tokio::test]
    async fn every_host_route_needs_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let s = server(Some(dir.path().to_path_buf()), false).await;
        for route in [
            "/host/read",
            "/host/write?path=a.glb",
            "/host/write-limit",
            "/host/frame",
            "/host/progress",
        ] {
            for token in [None, Some("wrong")] {
                let r = post(&s, route, token)
                    .body(r#"{"path":"a.txt","stage":"x"}"#)
                    .send()
                    .await
                    .unwrap();
                assert_eq!(r.status(), 403, "{route} {token:?}");
            }
        }
        assert!(!dir.path().join("a.glb").exists());
    }

    #[tokio::test]
    async fn the_page_needs_its_token_in_the_url() {
        let s = server(None, false).await;
        let get = |url: String| async move { reqwest::get(url).await.unwrap() };
        assert_eq!(get(format!("{}/check3d", s.origin())).await.status(), 403);
        assert_eq!(
            get(format!("{}/check3d?t=nope", s.origin())).await.status(),
            403
        );
        let r = get(s.page_url()).await;
        assert_eq!(r.status(), 200);
        let body = r.text().await.unwrap();
        assert!(body.contains(r#"<script src="/helpers/check3d-runner.js"></script>"#));
    }

    #[tokio::test]
    async fn helpers_are_served_without_a_token_and_nothing_else_is() {
        let s = server(None, false).await;
        let r = reqwest::get(format!("{}/helpers/three-kit.js", s.origin()))
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["access-control-allow-origin"], "*");
        assert_eq!(r.text().await.unwrap(), "window.THREE = {};");
        // Missing from this build, and not a helper at all.
        for name in ["check3d-runner.js", "secrets.txt"] {
            let r = reqwest::get(format!("{}/helpers/{name}", s.origin()))
                .await
                .unwrap();
            assert_eq!(r.status(), 404, "{name}");
        }
    }

    #[tokio::test]
    async fn reads_stay_in_the_working_folder() {
        let outer = tempfile::tempdir().unwrap();
        let wd = outer.path().join("project");
        std::fs::create_dir_all(&wd).unwrap();
        std::fs::write(wd.join("box.js"), "export default 1").unwrap();
        std::fs::write(outer.path().join("secret.txt"), "no").unwrap();
        let s = server(Some(wd.clone()), false).await;
        let read = |path: String| {
            post(&s, "/host/read", Some(s.token()))
                .body(json!({ "path": path }).to_string())
                .send()
        };
        let r = read("box.js".into()).await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"export default 1");
        let abs = wd.join("box.js").to_string_lossy().into_owned();
        assert_eq!(read(abs).await.unwrap().status(), 200);
        for outside in [
            "../secret.txt".to_string(),
            outer
                .path()
                .join("secret.txt")
                .to_string_lossy()
                .into_owned(),
        ] {
            let r = read(outside.clone()).await.unwrap();
            assert!(r.status().is_client_error(), "{outside}");
            assert!(!r.text().await.unwrap().contains("no"));
        }
    }

    #[tokio::test]
    async fn a_refused_write_is_a_refusal_not_an_http_error() {
        let outer = tempfile::tempdir().unwrap();
        let wd = outer.path().join("project");
        std::fs::create_dir_all(&wd).unwrap();
        let s = server(Some(wd.clone()), false).await;
        let write = |path: &str| {
            post(&s, &format!("/host/write?path={path}"), Some(s.token()))
                .body(vec![1u8, 2, 3])
                .send()
        };
        let r = write("out/box.glb").await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "refusal": null }));
        assert_eq!(std::fs::read(wd.join("out/box.glb")).unwrap(), [1, 2, 3]);
        // Written again: the GLB is replaced, as in the window.
        let r = write("out/box.glb").await.unwrap();
        assert_eq!(r.json::<Value>().await.unwrap()["refusal"], Value::Null);

        let r = write("../escape.glb").await.unwrap();
        assert_eq!(r.status(), 200);
        let refusal = r.json::<Value>().await.unwrap()["refusal"].clone();
        assert!(refusal
            .as_str()
            .unwrap()
            .starts_with("Could not write ../escape.glb"));
        assert!(!outer.path().join("escape.glb").exists());
    }

    #[tokio::test]
    async fn a_read_only_session_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let s = server(Some(dir.path().to_path_buf()), true).await;
        let r = post(&s, "/host/write?path=box.glb", Some(s.token()))
            .body(vec![1u8])
            .send()
            .await
            .unwrap();
        assert_eq!(
            r.json::<Value>().await.unwrap()["refusal"],
            READ_ONLY_REFUSAL
        );
        assert!(!dir.path().join("box.glb").exists());
    }

    #[tokio::test]
    async fn the_write_limit_says_why_a_path_may_not_be_written_and_writes_nothing() {
        let outer = tempfile::tempdir().unwrap();
        let wd = outer.path().join("project");
        std::fs::create_dir_all(&wd).unwrap();
        let limit = |s: &Check3dServer, path: &str| {
            post(s, "/host/write-limit", Some(s.token()))
                .body(json!({ "path": path }).to_string())
                .send()
        };
        let s = server(Some(wd.clone()), false).await;
        let r = limit(&s, "box.glb").await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.json::<Value>().await.unwrap(), json!({ "refusal": null }));
        assert!(!wd.join("box.glb").exists(), "a check writes nothing");
        let r = limit(&s, "../box.glb").await.unwrap();
        let refusal = r.json::<Value>().await.unwrap()["refusal"].clone();
        assert!(
            refusal.as_str().unwrap().contains("../box.glb"),
            "{refusal}"
        );

        let ro = server(Some(wd.clone()), true).await;
        let r = limit(&ro, "box.glb").await.unwrap();
        assert_eq!(
            r.json::<Value>().await.unwrap()["refusal"],
            READ_ONLY_REFUSAL
        );
        let none = server(None, false).await;
        let r = limit(&none, "box.glb").await.unwrap();
        assert!(r.json::<Value>().await.unwrap()["refusal"].is_string());
    }

    #[tokio::test]
    async fn a_frame_is_served_with_its_policy_until_the_call_ends() {
        let s = server(None, false).await;
        let r = post(&s, "/host/frame", Some(s.token()))
            .body("<script>build()</script>")
            .send()
            .await
            .unwrap();
        let url = r.json::<Value>().await.unwrap()["url"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(url.starts_with(&format!("{}/frame/", s.origin())), "{url}");
        let r = reqwest::get(&url).await.unwrap();
        assert_eq!(r.status(), 200);
        let csp = r.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .to_string();
        assert!(
            csp.contains(&format!("{}/helpers/three-kit.js", s.origin())),
            "{csp}"
        );
        assert!(csp.contains("script-src 'unsafe-inline'"), "{csp}");
        assert!(csp.contains("blob:"), "{csp}");
        assert!(csp.contains("form-action 'none'"), "{csp}");
        assert!(!csp.contains("https:"), "{csp}");
        assert_eq!(r.text().await.unwrap(), "<script>build()</script>");
        assert_eq!(
            reqwest::get(format!("{}/frame/unknown", s.origin()))
                .await
                .unwrap()
                .status(),
            404
        );
        drop(s);
        // The listener closes on its own task: give a busy machine time.
        let mut stopped = false;
        for _ in 0..100 {
            if reqwest::get(&url).await.is_err() {
                stopped = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(stopped, "the server stops with the call");
    }

    #[tokio::test]
    async fn progress_reaches_the_sink() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = seen.clone();
        let s = Check3dServer::start(ServerConfig {
            workdir: None,
            read_only: false,
            assets: Arc::new(Assets),
            progress: Some(Arc::new(move |stage: &str| {
                sink.lock_or_recover().push(stage.to_string())
            })),
        })
        .await
        .unwrap();
        let r = post(&s, "/host/progress", Some(s.token()))
            .body(r#"{"stage":"Building"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 204);
        assert_eq!(*seen.lock_or_recover(), ["Building"]);
    }
}
