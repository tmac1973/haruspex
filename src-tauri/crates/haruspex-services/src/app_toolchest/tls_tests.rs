//! A server with a certificate authority of its own: what trusts it, and
//! that nothing else does. The real git goes over TLS too.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use serde_json::json;

use super::deploy_tests::{commit_and_push, git, Bench};
use super::mock::{connect, serve, Mock};
use super::provision::DeployOutcome;
use super::targets;
use super::test_support::Authority;
use crate::mcp::oauth::{manager, needs_sign_in, Whose};
use crate::proxy::ProxyUse;

/// Counts the requests that get through.
fn counting(answer: axum::response::Response) -> (axum::Router, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let (parts, _) = answer.into_parts();
    let count = hits.clone();
    let app = axum::Router::new().fallback(move || {
        count.fetch_add(1, Ordering::SeqCst);
        let (status, headers) = (parts.status, parts.headers.clone());
        async move { (status, headers) }
    });
    (app, hits)
}

#[tokio::test]
async fn it_connects_with_the_accepted_authority_and_no_other() {
    let authority = Authority::new();
    let (base, _running) = serve(Mock::default(), Some(&authority)).await;
    let mcp = connect(&base, Some(&authority.pem())).await.unwrap();
    let state = super::status(&mcp, "at").await.state;
    assert_eq!(state, super::AppToolchestState::Ready);
    assert!(connect(&base, None).await.is_err());
    assert!(connect(&base, Some(&Authority::new().pem())).await.is_err());
}

#[tokio::test]
async fn nothing_is_sent_to_a_server_whose_authority_changed() {
    let (accepted, now) = (Authority::new(), Authority::new());
    let (app, hits) = counting(StatusCode::UNAUTHORIZED.into_response());
    let serving = now.serve(app).await;
    let base = format!("https://127.0.0.1:{}", serving.port);
    let pem = accepted.pem();
    assert!(connect(&base, Some(&pem)).await.is_err());
    let whose = Whose {
        ca: Some(&pem),
        ..Whose::instance("tls-changed")
    };
    let url = format!("{base}/mcp");
    assert!(manager(&url, whose, None, ProxyUse::Never).await.is_err());
    needs_sign_in(&url, whose, false, None, ProxyUse::Never).await;
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_authority_is_not_trusted_at_another_address() {
    let authority = Authority::new();
    let (app, hits) = counting(StatusCode::OK.into_response());
    let other = authority.serve(app).await;
    let to = format!("https://127.0.0.1:{}/mcp", other.port);
    let (app, asked) =
        counting((StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, to)]).into_response());
    let serving = authority.serve(app).await;
    let base = format!("https://127.0.0.1:{}", serving.port);
    assert!(connect(&base, Some(&authority.pem())).await.is_err());
    assert!(asked.load(Ordering::SeqCst) > 0);
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

/// The sign-in's metadata, with the token endpoint at `token` when given.
fn signing_in(token: Option<&'static str>) -> axum::Router {
    axum::Router::new().fallback(move |uri: axum::http::Uri, headers: HeaderMap| async move {
        let base = format!("https://{}", headers[header::HOST].to_str().unwrap());
        if uri.path().contains("oauth-protected-resource") {
            let about = json!({"resource": format!("{base}/mcp"), "authorization_servers": [base]});
            return axum::Json(about).into_response();
        }
        if !uri.path().contains("oauth-authorization-server") {
            return StatusCode::NOT_FOUND.into_response();
        }
        let token = token.map_or(format!("{base}/token"), String::from);
        axum::Json(json!({
            "issuer": base, "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": token, "registration_endpoint": format!("{base}/register"),
            "response_types_supported": ["code"], "code_challenge_methods_supported": ["S256"],
        }))
        .into_response()
    })
}

#[tokio::test]
async fn its_sign_in_stays_at_its_own_address() {
    let authority = Authority::new();
    let pem = authority.pem();
    for (token, fits) in [(None, true), (Some("https://127.0.0.1:9/token"), false)] {
        let serving = authority.serve(signing_in(token)).await;
        let url = format!("https://127.0.0.1:{}/mcp", serving.port);
        let whose = Whose {
            ca: Some(&pem),
            ..Whose::instance("tls-sign-in")
        };
        let done = manager(&url, whose, None, ProxyUse::Never).await;
        match done {
            Ok(_) => assert!(fits),
            Err(e) => assert!(!fits && e.contains("at another address"), "{e}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_pushes_over_tls_and_loses_the_certificate_with_the_app() {
    let authority = Authority::new();
    let b = Bench::with(Some(&authority)).await;
    let global = || git("/", &["config", "--global", "--list"]).1;
    let before = global();
    let made = b.make("game", "my game").await;
    assert_eq!(made.outcome, DeployOutcome::Done, "{made:?}");
    let (root, target) = (made.root.unwrap(), made.target.unwrap());
    assert_eq!(target.toolchest_id.as_deref(), Some("srv-1"));
    let (ok, said) = commit_and_push(&root, "a.txt");
    assert!(ok, "{said}");

    // For the app's address alone, and it is the setting that does it.
    let key = format!("http.{}.sslCAInfo", target.git_url);
    let file = git(&root, &["config", "--local", "--get", &key]).1;
    let file = std::path::PathBuf::from(file.trim());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), authority.pem());
    assert!(git(&root, &["ls-remote", "toolchest"]).0);
    let elsewhere = b.apps.git_url("other");
    let args = ["config", "--local", "--get-urlmatch", "http", &elsewhere];
    assert_eq!(git(&root, &args).1, "");
    let other = b.dir.path().join("other.pem");
    std::fs::write(&other, Authority::new().pem()).unwrap();
    let other = format!("{key}={}", other.display());
    let (ok, said) = git(&root, &["-c", &other, "ls-remote", "toolchest"]);
    assert!(!ok && said.to_lowercase().contains("certificate"), "{said}");

    // Accepted anew after the server changed it: a reconnect hands it on.
    let session = b.session(&root);
    std::fs::write(&file, "stale").unwrap();
    assert!(!git(&root, &["ls-remote", "toolchest"]).0);
    targets::reconnect(&b.d, &session).await.unwrap();
    let (ok, said) = commit_and_push(&root, "b.txt");
    assert!(ok, "{said}");

    targets::forget(&b.d, &session).await.unwrap();
    assert!(!file.exists());
    let left = git(&root, &["config", "--local", "--list"]).1;
    assert!(!left.contains(".sslcainfo"), "{left}");
    assert_eq!(global(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_follows_a_server_that_moved() {
    let mut b = Bench::new().await;
    b.set_toolchest_id(None);
    let root = b.make("game", "game").await.root.unwrap();
    let (ok, said) = commit_and_push(&root, "a.txt");
    assert!(ok, "{said}");
    let session = b.session(&root);

    // From http to https with its own authority. It gave no id before, so
    // the project's commits say that it is the same app.
    let authority = Authority::new();
    b.move_server(Some(&authority)).await;
    b.set_toolchest_id(Some("srv-1"));
    let moved = targets::reconnect(&b.d, &session).await.unwrap().target;
    let target = moved.unwrap();
    assert_eq!(target.git_url, b.apps.git_url("game"));
    assert!(target.git_url.starts_with("https://"));
    assert_eq!(target.toolchest_id.as_deref(), Some("srv-1"));
    let (ok, said) = commit_and_push(&root, "b.txt");
    assert!(ok, "{said}");

    // With an id on both sides, that decides: commits aren't asked for.
    b.move_server(None).await;
    let asked = b.apps.called("app_sync_status");
    targets::reconnect(&b.d, &session).await.unwrap();
    assert_eq!(b.apps.called("app_sync_status"), asked);
    assert!(commit_and_push(&root, "c.txt").0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_servers_app_of_the_same_name_is_left_alone() {
    let mut b = Bench::new().await;
    b.set_toolchest_id(None);
    let root = b.make("game", "game").await.root.unwrap();
    let session = b.session(&root);
    let url = |root: &str| git(root, &["remote", "get-url", "toolchest"]).1;
    let before = url(&root);

    let was = std::mem::replace(&mut b, Bench::new().await);
    // The other server has an app of that name, with commits of its own.
    // Two starters made in one second are one commit: theirs has gone on.
    let theirs = b.make("game", "theirs").await.root.unwrap();
    assert!(commit_and_push(&theirs, "theirs.txt").0);
    let tokens = b.apps.tokens("game");
    let mut d = was.d.clone();
    d.mcp = b.d.mcp.clone();
    was.save_connection(&b.apps, None, None);
    let err = targets::reconnect(&d, &session).await.unwrap_err();
    assert!(err.contains("none of the commits"), "{err}");

    // An id says so at once.
    was.save_connection(&b.apps, None, Some("srv-2"));
    let db = was.d.scopes.local().db;
    let mut target = db.deploy_targets().unwrap().remove(0);
    target.toolchest_id = Some("srv-1".into());
    db.put_deploy_target(&target).unwrap();
    let err = targets::reconnect(&d, &session).await.unwrap_err();
    assert!(err.contains("another App Toolchest"), "{err}");
    assert_eq!(url(&root), before);
    assert_eq!(b.apps.tokens("game"), tokens, "no token there was replaced");
}
