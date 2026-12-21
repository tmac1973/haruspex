//! The preview's one handler, `GET <token>/<path>`, in its two places.
//!
//! Every response says `no-store`, so a reload always shows the file as it
//! is now, and `no-referrer`, so the token in the address doesn't go to a
//! site the page links. Only GET and HEAD are answered, bar the console
//! bridge's `POST <token>/.haruspex/console` on a loopback listener that
//! keeps the console (see `console`).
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
use super::{console, drive};
use axum::body::{Body, Bytes};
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
    body: Bytes,
) -> Response {
    let host = headers
        .get(HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if host != format!("127.0.0.1:{}", ctx.port) && host != format!("localhost:{}", ctx.port) {
        return plain(StatusCode::MISDIRECTED_REQUEST, "Wrong host.");
    }
    let inject = ctx.shared.keeps_console();
    if inject {
        if let Some(mut res) = drive_route(&ctx.shared, &method, uri.path(), &body).await {
            embeddable(res.headers_mut());
            return res;
        }
    }
    let bridged = if inject {
        bridge(&ctx.shared, &method, uri.path(), &body)
    } else {
        None
    };
    let mut res = match bridged {
        Some(res) => res,
        None => {
            let csp = ctx.shared.frame_ancestors;
            respond(&ctx.shared, &method, uri.path(), csp, false, inject).await
        }
    };
    embeddable(res.headers_mut());
    res
}

/// Lets the app's window frame a response. The window is cross-origin
/// isolated (`Cross-Origin-Embedder-Policy: credentialless`), and Chromium
/// (WebView2) then shows a cross-origin frame only when its response allows
/// any origin to embed it and opts in to the same isolation. WebKit doesn't
/// check, which is why the page always showed on Linux and macOS.
fn embeddable(h: &mut HeaderMap) {
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("cross-origin"),
    );
    h.insert(
        "cross-origin-embedder-policy",
        HeaderValue::from_static("credentialless"),
    );
}

/// The agent's actions, for a page to take, and what it did; `None` for
/// any other path.
async fn drive_route(
    shared: &Shared,
    method: &Method,
    path: &str,
    body: &[u8],
) -> Option<Response> {
    let path = path.trim_start_matches('/');
    let (token, rest) = path.split_once('/')?;
    if rest != drive::NEXT_PATH && rest != drive::REPLY_PATH {
        return None;
    }
    let Some(ch) = shared.channel(token) else {
        return Some(plain(StatusCode::NOT_FOUND, "Not found."));
    };
    if rest == drive::NEXT_PATH {
        if method != Method::GET {
            return Some(plain(StatusCode::METHOD_NOT_ALLOWED, "Only GET."));
        }
        return Some(match ch.next(drive::POLL).await {
            Some(json) => {
                let mut res = Response::new(Body::from(json));
                let h = res.headers_mut();
                h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
                res
            }
            None => StatusCode::NO_CONTENT.into_response(),
        });
    }
    if method != Method::POST {
        return Some(plain(StatusCode::METHOD_NOT_ALLOWED, "Only POST."));
    }
    if body.len() > drive::MAX_BODY {
        return Some(plain(StatusCode::PAYLOAD_TOO_LARGE, "Too large."));
    }
    Some(if ch.reply(body) {
        StatusCode::NO_CONTENT.into_response()
    } else {
        plain(StatusCode::BAD_REQUEST, "Not a reply.")
    })
}

/// The console bridge's script and the lines it sends, or `None` for any
/// other path.
fn bridge(shared: &Shared, method: &Method, path: &str, body: &[u8]) -> Option<Response> {
    let path = path.trim_start_matches('/');
    let (token, rest) = path.split_once('/')?;
    if rest == console::SCRIPT_PATH {
        if method != Method::GET && method != Method::HEAD {
            return Some(plain(StatusCode::METHOD_NOT_ALLOWED, "Only GET."));
        }
        if shared.root_for(token).is_none() {
            return Some(plain(StatusCode::NOT_FOUND, "Not found."));
        }
        let mut res = Response::new(if method == Method::HEAD {
            Body::empty()
        } else {
            Body::from(console::SCRIPT)
        });
        let h = res.headers_mut();
        h.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("text/javascript; charset=utf-8"),
        );
        h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        h.insert(
            "x-content-type-options",
            HeaderValue::from_static("nosniff"),
        );
        return Some(res);
    }
    if rest == console::POST_PATH {
        if method != Method::POST {
            return Some(plain(StatusCode::METHOD_NOT_ALLOWED, "Only POST."));
        }
        if body.len() > console::MAX_BODY {
            return Some(plain(StatusCode::PAYLOAD_TOO_LARGE, "Too large."));
        }
        return Some(if shared.logged(token, body) {
            StatusCode::NO_CONTENT.into_response()
        } else {
            plain(StatusCode::NOT_FOUND, "Not found.")
        });
    }
    None
}

async fn web(State(shared): State<Arc<Shared>>, method: Method, uri: Uri) -> Response {
    let path = uri
        .path()
        .strip_prefix(super::WEB_PREFIX)
        .unwrap_or_default();
    respond(&shared, &method, path, WEB_CSP, true, false).await
}

/// The file `path` (`/<token>/<rest>`, still percent-encoded) names.
async fn respond(
    shared: &Shared,
    method: &Method,
    path: &str,
    csp: &'static str,
    any_origin: bool,
    inject: bool,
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
    let Ok(mut bytes) = tokio::fs::read(&file).await else {
        return plain(StatusCode::NOT_FOUND, "Not found.");
    };
    shared.served(token, &file);
    let content_type = crate::mime::content_type(&file);
    if inject && content_type.starts_with("text/html") {
        let src = format!("/{token}/{}", console::SCRIPT_PATH);
        bytes = console::inject(&bytes, &src);
    }
    let mut res = Response::new(if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes)
    });
    let h = res.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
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
    async fn every_answer_may_be_framed_by_a_cross_origin_isolated_window() {
        let (_dir, server, base) = serving().await;
        let console = PreviewServer::default().with_console();
        let dir = site();
        let url = console
            .serve("c", &dir.path().to_string_lossy(), "site/index.html")
            .await
            .unwrap();
        let script = format!(
            "{}{}",
            url.trim_end_matches("site/index.html"),
            super::console::SCRIPT_PATH
        );
        for url in [
            format!("{base}site/index.html"),
            format!("{base}site/css/a.css"),
            format!("{base}site/nope.html"),
            format!("{base}.env"),
            script,
        ] {
            let r = reqwest::get(&url).await.unwrap();
            assert_eq!(
                r.headers()["cross-origin-resource-policy"],
                "cross-origin",
                "{url}"
            );
            assert_eq!(
                r.headers()["cross-origin-embedder-policy"],
                "credentialless",
                "{url}"
            );
        }
        server.stop("t");
        console.stop("c");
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

    #[tokio::test]
    async fn a_server_that_keeps_the_console_injects_the_bridge_and_takes_its_lines() {
        let dir = site();
        let server = PreviewServer::default().with_console();
        let url = server
            .serve("t", &dir.path().to_string_lossy(), "site/index.html")
            .await
            .unwrap();
        let base = url.trim_end_matches("site/index.html").to_string();
        let token = base.trim_end_matches('/').rsplit('/').next().unwrap();
        let script = format!("/{token}/.haruspex/bridge.js");

        let page = reqwest::get(&url).await.unwrap().text().await.unwrap();
        assert_eq!(page, format!("<script src=\"{script}\"></script><p>x</p>"));
        let css = reqwest::get(format!("{base}site/css/a.css")).await.unwrap();
        assert_eq!(css.text().await.unwrap(), "p{}", "only HTML gets the tag");

        let js = reqwest::get(format!("{base}.haruspex/bridge.js"))
            .await
            .unwrap();
        assert_eq!(js.status(), 200);
        assert_eq!(
            js.headers()["content-type"],
            "text/javascript; charset=utf-8"
        );
        assert!(js.text().await.unwrap().contains("__haruspexConsole"));

        let client = reqwest::Client::new();
        let post = |body: &'static str| {
            client
                .post(format!("{base}.haruspex/console"))
                .header("content-type", "text/plain;charset=UTF-8")
                .body(body)
                .send()
        };
        let lines = r#"[{"k":"load","page":"/TOKEN/site/index.html"},{"k":"log","level":"warn","text":"careful"}]"#;
        let lines: &'static str = Box::leak(lines.replace("TOKEN", token).into_boxed_str());
        assert_eq!(post(lines).await.unwrap().status(), 204);
        let log = server.console("t").unwrap();
        assert_eq!(log.page, "site/index.html");
        assert_eq!(log.entries[0].text, "careful");
        assert_eq!(log.entries[0].level, "warn");

        let wrong = client
            .post(format!("{base}../nope/.haruspex/console"))
            .body("[]")
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), 404);
        assert!(server.console("other").is_none());
        server.stop("t");
    }

    #[tokio::test]
    async fn the_page_takes_the_agents_action_and_its_reply_comes_back() {
        use super::super::PageAction;
        use std::time::Duration;
        let dir = site();
        let server = PreviewServer::default().with_console();
        let url = server
            .serve("t", &dir.path().to_string_lossy(), "site/index.html")
            .await
            .unwrap();
        let base = url.trim_end_matches("site/index.html").to_string();
        let token = base
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap()
            .to_string();
        let client = reqwest::Client::new();

        let acting = tokio::spawn({
            let server = server.clone();
            async move {
                let click = PageAction {
                    action: "click".into(),
                    target: Some("e2".into()),
                    ..Default::default()
                };
                server.act("t", &click, Duration::from_secs(5)).await
            }
        });
        // The page: take the action, say it's leaving, then load the next.
        let next = client
            .get(format!("{base}.haruspex/next"))
            .send()
            .await
            .unwrap();
        assert_eq!(next.status(), 200);
        let action: serde_json::Value = next.json().await.unwrap();
        assert_eq!(action["action"], "click");
        assert_eq!(action["ref"], "e2");
        let reply = serde_json::json!({
            "id": action["id"], "ok": true, "text": "Clicked link \"Next\".", "navigating": true
        });
        let r = client
            .post(format!("{base}.haruspex/reply"))
            .body(reply.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 204);
        let load = format!(r#"[{{"k":"load","page":"/{token}/site/next.html"}}]"#);
        let r = client
            .post(format!("{base}.haruspex/console"))
            .body(load)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 204);

        let acted = acting.await.unwrap().unwrap();
        assert!(acted.reply.ok);
        assert_eq!(acted.reply.text, "Clicked link \"Next\".");
        assert_eq!(acted.page.as_deref(), Some("site/next.html"));

        // Nobody else's token, and nothing to queue from outside.
        let other = base.replace(&token, "nope");
        let r = client
            .get(format!("{other}.haruspex/next"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);
        let r = client
            .post(format!("{base}.haruspex/next"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 405);
        let r = client
            .post(format!("{base}.haruspex/reply"))
            .body("nonsense")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400);
        server.stop("t");
    }

    #[tokio::test]
    async fn an_action_no_page_takes_fails_in_time() {
        use super::super::PageAction;
        use std::time::Duration;
        let dir = site();
        let server = PreviewServer::default().with_console();
        server
            .serve("t", &dir.path().to_string_lossy(), "site/index.html")
            .await
            .unwrap();
        let read = PageAction {
            action: "read".into(),
            ..Default::default()
        };
        let err = server
            .act("t", &read, Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(err.contains("didn't take the action"), "{err}");
        let err = server
            .act("nobody", &read, Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(err.contains("call show_preview"), "{err}");
        let plain = PreviewServer::default();
        let err = plain
            .act("t", &read, Duration::from_millis(200))
            .await
            .unwrap_err();
        assert!(err.contains("call show_preview"), "{err}");
        server.stop("t");
    }

    #[tokio::test]
    async fn without_the_console_pages_are_served_as_they_are() {
        let (_dir, server, base) = serving().await;
        let page = reqwest::get(format!("{base}site/index.html"))
            .await
            .unwrap();
        assert_eq!(page.text().await.unwrap(), "<p>x</p>");
        let js = reqwest::get(format!("{base}.haruspex/bridge.js"))
            .await
            .unwrap();
        assert_eq!(js.status(), 403, "a hidden name, as any other");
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
        // A browser's page isn't cross-origin isolated: the site keeps its
        // own embedding rules.
        assert!(r.headers().get("cross-origin-embedder-policy").is_none());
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
