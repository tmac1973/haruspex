//! The preview's one handler, `GET <token>/<path>`, in its two places.
//!
//! Every response says `no-store`, so a reload always shows the file as it
//! is now, and `no-referrer`, so the token in the address doesn't go to a
//! site the page links. Only GET and HEAD are answered.
//!
//! On the loopback listener, `frame-ancestors` limits which pages may frame
//! it to the ones the host names (Playwright opens it top-level, which
//! `frame-ancestors` doesn't govern), and a `Host` other than this port's
//! own loopback name is refused, so a web page that rebinds a hostname to
//! 127.0.0.1 can't read the folder.
//!
//! On the owner API's origin, under [`super::WEB_PREFIX`], the CSP also says
//! `sandbox`: the page gets an opaque origin, whether it is framed or opened
//! in a tab of its own. It can't read the web client's storage, script it,
//! or send the API's `SameSite=Strict` cookie, and a call it makes to
//! `/api` carries `Origin: null`, which the API refuses as cross-site.
//! `allow-same-origin` is left out on purpose. Since an opaque origin's
//! module scripts and `fetch()` of the page's own files are cross-origin,
//! those responses allow any origin: the token is what guards them.

use super::paths::{self, Refusal};
use super::Shared;
use axum::body::Body;
use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, HOST};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;
use std::sync::Arc;

/// Larger files aren't mockup assets.
const MAX_FILE: u64 = 64 * 1024 * 1024;

/// The owner API origin's policy: a sandbox with no `allow-same-origin`,
/// framed by the web client only.
pub(super) const WEB_CSP: &str = "sandbox allow-scripts allow-forms allow-modals allow-popups \
     allow-downloads; frame-ancestors 'self'";

#[derive(Clone)]
struct Loopback {
    shared: Arc<Shared>,
    port: u16,
}

pub(super) fn loopback_router(shared: Arc<Shared>, port: u16) -> Router {
    Router::new()
        .fallback(loopback)
        .with_state(Loopback { shared, port })
}

pub(super) fn web_router(shared: Arc<Shared>) -> Router {
    let prefix = super::WEB_PREFIX;
    Router::new()
        .route(&format!("{prefix}/{{*path}}"), axum::routing::any(web))
        .with_state(shared)
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    (
        status,
        [
            (CONTENT_TYPE, "text/plain; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        text,
    )
        .into_response()
}

async fn loopback(
    State(ctx): State<Loopback>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let host = headers
        .get(HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if host != format!("127.0.0.1:{}", ctx.port) && host != format!("localhost:{}", ctx.port) {
        return plain(StatusCode::MISDIRECTED_REQUEST, "Wrong host.");
    }
    let csp = ctx.shared.frame_ancestors;
    respond(&ctx.shared, &method, uri.path(), csp, false).await
}

async fn web(State(shared): State<Arc<Shared>>, method: Method, uri: Uri) -> Response {
    let path = uri
        .path()
        .strip_prefix(super::WEB_PREFIX)
        .unwrap_or_default();
    respond(&shared, &method, path, WEB_CSP, true).await
}

/// The file `path` (`/<token>/<rest>`, still percent-encoded) names.
async fn respond(
    shared: &Shared,
    method: &Method,
    path: &str,
    csp: &'static str,
    any_origin: bool,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return plain(StatusCode::METHOD_NOT_ALLOWED, "Only GET.");
    }
    let path = path.trim_start_matches('/');
    let (token, rest) = path.split_once('/').unwrap_or((path, ""));
    let Some(root) = shared.root_for(token) else {
        return plain(StatusCode::NOT_FOUND, "Not found.");
    };
    let Ok(rel) = urlencoding::decode(rest) else {
        return plain(StatusCode::NOT_FOUND, "Not found.");
    };
    let file = match paths::resolve(&root, &rel) {
        Ok(f) => f,
        Err(Refusal::NotFound) => return plain(StatusCode::NOT_FOUND, "Not found."),
        Err(_) => return plain(StatusCode::FORBIDDEN, "Not served."),
    };
    match tokio::fs::metadata(&file).await {
        Ok(m) if m.len() > MAX_FILE => {
            return plain(StatusCode::PAYLOAD_TOO_LARGE, "Too large to preview.")
        }
        Ok(_) => {}
        Err(_) => return plain(StatusCode::NOT_FOUND, "Not found."),
    }
    let Ok(bytes) = tokio::fs::read(&file).await else {
        return plain(StatusCode::NOT_FOUND, "Not found.");
    };
    shared.served(token, &file);
    let mut res = Response::new(if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes)
    });
    let h = res.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static(crate::mime::content_type(&file)),
    );
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("content-security-policy", HeaderValue::from_static(csp));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    if any_origin {
        h.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    }
    res
}

#[cfg(test)]
mod tests {
    use super::super::PreviewServer;
    use super::WEB_CSP;
    use std::fs;

    fn site() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("site/css")).unwrap();
        fs::write(dir.path().join("site/index.html"), "<p>x</p>").unwrap();
        fs::write(dir.path().join("site/css/a.css"), "p{}").unwrap();
        fs::write(dir.path().join(".env"), "KEY=1").unwrap();
        dir
    }

    async fn serving() -> (tempfile::TempDir, PreviewServer, String) {
        let dir = site();
        let server = PreviewServer::default();
        let url = server
            .serve("t", &dir.path().to_string_lossy(), "site/index.html")
            .await
            .unwrap();
        let base = url.trim_end_matches("site/index.html").to_string();
        (dir, server, base)
    }

    #[tokio::test]
    async fn files_come_with_their_type_and_headers() {
        let (_dir, server, base) = serving().await;
        let r = reqwest::get(format!("{base}site/css/a.css")).await.unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-type"], "text/css; charset=utf-8");
        assert_eq!(r.headers()["cache-control"], "no-store");
        assert_eq!(
            r.headers()["content-security-policy"],
            "frame-ancestors 'none'"
        );
        assert!(r.headers().get("access-control-allow-origin").is_none());
        let r = reqwest::get(format!("{base}site/")).await.unwrap();
        assert_eq!(r.headers()["content-type"], "text/html; charset=utf-8");
        assert_eq!(r.text().await.unwrap(), "<p>x</p>");
        server.stop("t");
    }

    #[tokio::test]
    async fn the_host_names_its_own_frame_ancestors() {
        let dir = site();
        let server = PreviewServer::new("frame-ancestors tauri://localhost");
        let url = server
            .serve("t", &dir.path().to_string_lossy(), "site/index.html")
            .await
            .unwrap();
        let r = reqwest::get(url).await.unwrap();
        assert_eq!(
            r.headers()["content-security-policy"],
            "frame-ancestors tauri://localhost"
        );
        server.stop("t");
    }

    /// The status for `GET <base path><rest>`, sent byte for byte.
    async fn raw(base: &str, rest: &str) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let after = base.strip_prefix("http://").unwrap();
        let (host, path) = after.split_once('/').unwrap();
        let mut s = tokio::net::TcpStream::connect(host).await.unwrap();
        let req =
            format!("GET /{path}{rest} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        s.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out[9..12].parse().unwrap()
    }

    #[tokio::test]
    async fn refusals() {
        let (_dir, server, base) = serving().await;
        let status =
            |url: String| async move { reqwest::get(url).await.unwrap().status().as_u16() };
        let origin = base.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
        assert_eq!(
            status(format!("{origin}/wrongtoken/site/index.html")).await,
            404
        );
        assert_eq!(status(format!("{base}.env")).await, 403);
        // A client normalises `%2e%2e` away; send it as a raw request line.
        assert_eq!(raw(&base, "%2e%2e/%2e%2e/etc/passwd").await, 403);
        assert_eq!(raw(&base, "..%2f..%2fetc/passwd").await, 403);
        assert_eq!(raw(&base, "site%5c..%5c..%5cx").await, 403);
        assert_eq!(status(format!("{base}site/nope.css")).await, 404);

        let client = reqwest::Client::new();
        let r = client
            .post(format!("{base}site/index.html"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 405);
        let r = client
            .get(format!("{base}site/index.html"))
            .header("host", "evil.example:80")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 421);
        server.stop("t");
    }

    /// The web router on a port of its own, as the owner API would merge it.
    async fn web_origin(server: &PreviewServer) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = server.web_router();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        format!("http://127.0.0.1:{port}")
    }

    #[tokio::test]
    async fn the_web_origin_serves_the_same_token_in_a_sandbox() {
        let dir = site();
        let server = PreviewServer::default();
        let served = server
            .map("t", &dir.path().to_string_lossy(), "site/index.html")
            .unwrap();
        let origin = web_origin(&server).await;
        let page = format!("{origin}{}", served.web_path());
        // Through any `Host`: a reverse proxy names the server as it likes.
        let r = reqwest::Client::new()
            .get(&page)
            .header("host", "haruspex.example")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-security-policy"], WEB_CSP);
        assert!(WEB_CSP.starts_with("sandbox "));
        assert!(!WEB_CSP.contains("allow-same-origin"));
        assert_eq!(r.headers()["access-control-allow-origin"], "*");
        assert_eq!(r.headers()["referrer-policy"], "no-referrer");
        assert_eq!(r.text().await.unwrap(), "<p>x</p>");

        let css = page.replace("index.html", "css/a.css");
        assert_eq!(reqwest::get(&css).await.unwrap().status(), 200);
        let status = |url: String| async move { reqwest::get(url).await.unwrap().status() };
        assert_eq!(
            status(format!("{origin}/preview/nope/site/index.html")).await,
            404
        );
        assert_eq!(status(format!("{origin}/preview/")).await, 404);
        let env = page.replace("site/index.html", ".env");
        assert_eq!(status(env).await, 403);
        let r = reqwest::Client::new().post(&page).send().await.unwrap();
        assert_eq!(r.status(), 405);

        // Stopped, the address is gone here too.
        server.stop("t");
        assert_eq!(status(page).await, 404);
    }
}
