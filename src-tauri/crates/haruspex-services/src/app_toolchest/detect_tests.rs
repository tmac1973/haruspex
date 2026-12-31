use std::sync::{Arc, Mutex};

use axum::http::{header, HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use haruspex_core::settings::{put_section_value, SettingsSection};
use serde_json::json;

use super::*;
use crate::app_toolchest::test_support::Authority;

async fn serve(app: axum::Router) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await });
    port
}

fn answering(body: serde_json::Value) -> axum::Router {
    axum::Router::new().route(INFO, get(move || async move { axum::Json(body) }))
}

async fn info(name: &str, mcp_url: &str) -> u16 {
    serve(answering(
        json!({"name": name, "version": "0.1.0", "mcp_url": mcp_url}),
    ))
    .await
}

/// An App Toolchest over HTTPS that offers `ca_pem`, and the headers of each
/// request it got.
type Seen = Arc<Mutex<Vec<HeaderMap>>>;
fn private(ca_pem: String) -> (axum::Router, Seen) {
    let seen = Seen::default();
    let log = seen.clone();
    let app = axum::Router::new().route(
        INFO,
        get(move |headers: HeaderMap| {
            let host = headers[header::HOST].to_str().unwrap().to_string();
            log.lock().unwrap().push(headers);
            async move {
                axum::Json(json!({
                    "name": "app-toolchest", "version": "0.2.0",
                    "mcp_url": format!("https://{host}/mcp"), "server_id": "srv-1",
                    "tls": "private", "ca_pem": ca_pem, "ca_sha256": "not looked at",
                }))
            }
        }),
    );
    (app, seen)
}

#[tokio::test]
async fn an_app_toolchest_is_found_however_its_address_is_typed() {
    let port = info("app-toolchest", "http://127.0.0.1:8080/mcp").await;
    for typed in [
        format!("127.0.0.1:{port}"),
        format!(" http://127.0.0.1:{port}/ "),
        format!("http://127.0.0.1:{port}/apps/notes?tab=1"),
    ] {
        assert_eq!(
            probe(&typed, None).await.unwrap(),
            AppToolchestProbe {
                version: "0.1.0".into(),
                mcp_url: "http://127.0.0.1:8080/mcp".into(),
                other_address: None,
                toolchest_id: None,
                certificate: None,
            },
            "{typed}"
        );
    }
}

#[test]
fn an_address_without_a_scheme_or_port_is_tried_at_app_toolchests_own() {
    let asked = |typed: &str| -> Vec<String> {
        let all = places(typed).unwrap();
        all.iter().map(origin).collect()
    };
    assert_eq!(
        asked("hub.lan"),
        [
            "https://hub.lan",
            "http://hub.lan",
            "https://hub.lan:8443",
            "http://hub.lan:8080"
        ]
    );
    assert_eq!(
        asked("hub.lan:8080/apps"),
        ["https://hub.lan:8080", "http://hub.lan:8080"]
    );
    assert_eq!(
        asked("hub.lan:443"),
        ["https://hub.lan", "http://hub.lan:443"]
    );
    assert_eq!(asked("http://hub.lan"), ["http://hub.lan"]);
    assert_eq!(
        shown("hub.lan:443", &places("hub.lan:443").unwrap()),
        "hub.lan:443"
    );
    assert_eq!(shown("hub.lan", &places("hub.lan").unwrap()), "hub.lan");
}

#[tokio::test]
async fn one_set_up_for_another_address_says_which() {
    let port = info("app-toolchest", "https://hub.example.com/mcp").await;
    let found = probe(&format!("127.0.0.1:{port}"), None).await.unwrap();
    assert_eq!(
        found.other_address.as_deref(),
        Some("https://hub.example.com")
    );
}

#[tokio::test]
async fn localhost_by_another_name_is_the_same_computer() {
    let port = info("app-toolchest", "http://localhost:8080/mcp").await;
    let found = probe(&format!("127.0.0.1:{port}"), None).await.unwrap();
    assert_eq!(found.other_address, None);
    assert_eq!(found.mcp_url, "http://localhost:8080/mcp");
}

#[tokio::test]
async fn another_product_is_refused() {
    let named = info("llama-toolchest", "http://127.0.0.1/mcp").await;
    let page = serve(axum::Router::new().route(INFO, get(|| async { "<html>" }))).await;
    let missing = serve(axum::Router::new()).await;
    for port in [named, page, missing] {
        let err = probe(&format!("127.0.0.1:{port}"), None).await.unwrap_err();
        assert!(err.contains("is not App Toolchest"), "{err}");
    }
}

#[test]
fn an_ip_address_gets_the_hint_to_use_the_name() {
    let said = |at: &str| match not_it(&Url::parse(at).unwrap()) {
        No::Other(said) => said,
        no => panic!("{no:?}"),
    };
    assert!(said("http://192.168.1.20:8080").ends_with("App Toolchest was set up with."));
    for at in ["http://hub.lan:8080", "http://127.0.0.1:8080"] {
        assert!(said(at).ends_with("is not App Toolchest."), "{at}");
    }
}

#[tokio::test]
async fn a_silent_server_is_given_up_on() {
    let port = serve(axum::Router::new().route(
        INFO,
        get(|| async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            "late"
        }),
    ))
    .await;
    let started = std::time::Instant::now();
    let err = probe(&format!("127.0.0.1:{port}"), None).await.unwrap_err();
    assert_eq!(err, format!("Nothing answers at 127.0.0.1:{port}."));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[tokio::test]
async fn an_address_that_is_not_one_is_refused() {
    for bad in ["", "   ", "file:///etc/passwd", "http://"] {
        assert!(probe(bad, None).await.is_err(), "{bad}");
    }
}

#[tokio::test]
async fn an_authority_of_its_own_is_offered_with_its_fingerprint() {
    let authority = Authority::new();
    let (app, seen) = private(authority.pem());
    let serving = authority.serve(app).await;
    let port = serving.port;
    // Plain HTTP on that port is sent on to HTTPS, as App Toolchest does.
    for typed in [
        format!("127.0.0.1:{port}"),
        format!("https://127.0.0.1:{port}"),
        format!("http://127.0.0.1:{port}"),
    ] {
        let found = probe(&typed, None).await.unwrap();
        assert_eq!(found.mcp_url, format!("https://127.0.0.1:{port}/mcp"));
        assert_eq!(found.other_address, None, "{typed}");
        assert_eq!(found.toolchest_id.as_deref(), Some("srv-1"));
        let offered = found.certificate.unwrap();
        let ca = OwnCa::parse(&authority.pem()).unwrap();
        assert_eq!(offered.ca_pem, ca.pem());
        assert_eq!(offered.fingerprint, ca.fingerprint());
        assert_eq!(offered.replaces, None);
    }
    for headers in seen.lock().unwrap().iter() {
        assert!(!headers.contains_key(header::AUTHORIZATION));
        assert!(!headers.contains_key(header::COOKIE));
    }
}

#[tokio::test]
async fn an_authority_everybody_trusts_needs_no_question() {
    let authority = Authority::new();
    let (app, _) = private(authority.pem());
    let serving = authority.serve(app).await;
    let public = OwnCa::parse(&authority.pem()).unwrap().certificate();
    let typed = format!("127.0.0.1:{}", serving.port);
    let found = probe_with(&typed, None, &[public.unwrap()]).await.unwrap();
    assert_eq!(found.certificate, None);
}

#[tokio::test]
async fn a_certificate_that_does_not_hold_is_never_offered() {
    // The authority it names didn't sign its certificate.
    let (named, signing) = (Authority::new(), Authority::new());
    let (app, _) = private(named.pem());
    let mismatched = signing.serve(app).await;

    let (app, _) = private(signing.pem());
    let expired = signing.serve_for(-1, app).await;

    // It names none, or something that is none.
    let silent = signing
        .serve(answering(
            json!({"name": "app-toolchest", "mcp_url": "https://127.0.0.1/mcp"}),
        ))
        .await;
    let (app, _) = private("nonsense".into());
    let garbled = signing.serve(app).await;

    for (serving, why) in [
        (&mismatched, "isn't signed by the authority it names"),
        (&expired, "has expired"),
        (&silent, "names no authority of its own"),
        (&garbled, "names no authority of its own"),
    ] {
        let err = probe(&format!("127.0.0.1:{}", serving.port), None)
            .await
            .unwrap_err();
        assert!(err.contains(why), "{err}");
    }
}

/// A server that sends every question to `to`.
#[tokio::test]
async fn one_that_is_off_behind_its_caddy_is_not_blamed_on_the_certificate() {
    use axum::http::StatusCode;
    let off = || axum::Router::new().fallback(|| async { StatusCode::BAD_GATEWAY });
    let secure = Authority::new().serve(off()).await;
    let plain = serve(off()).await;
    for address in [
        format!("https://127.0.0.1:{}", secure.port),
        format!("http://127.0.0.1:{plain}"),
    ] {
        let err = probe(&address, None).await.unwrap_err();
        assert!(err.contains("the server behind it doesn't"), "{err}");
    }
}

fn sending_to(to: String) -> axum::Router {
    axum::Router::new().fallback(move || async move {
        (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, to)]).into_response()
    })
}

#[tokio::test]
async fn a_redirect_to_another_host_is_offered_and_not_followed() {
    let to = "https://hub.example.invalid:8443".to_string();
    let port = serve(sending_to(format!("{to}{INFO}"))).await;
    let found = probe(&format!("127.0.0.1:{port}"), None).await.unwrap();
    assert_eq!(found.other_address, Some(to));
    assert_eq!(found.certificate, None);
}

#[tokio::test]
async fn one_redirect_on_the_host_is_followed_and_no_second() {
    let last = info("app-toolchest", "http://127.0.0.1:8080/mcp").await;
    let first = serve(sending_to(format!("http://127.0.0.1:{last}{INFO}"))).await;
    assert!(probe(&format!("127.0.0.1:{first}"), None).await.is_ok());

    let before = serve(sending_to(format!("http://127.0.0.1:{first}{INFO}"))).await;
    let login = serve(sending_to("/login".into())).await;
    for port in [before, login] {
        let err = probe(&format!("127.0.0.1:{port}"), None).await.unwrap_err();
        assert!(err.contains("is not App Toolchest"), "{err}");
    }
}

#[tokio::test]
async fn a_changed_authority_shows_the_one_accepted_before() {
    let (old, new) = (Authority::new(), Authority::new());
    let (app, _) = private(new.pem());
    let serving = new.serve(app).await;
    let base = format!("https://127.0.0.1:{}", serving.port);
    let with = |url: String, ca: String| {
        let db = InstanceDb::open_in_memory();
        let saved = json!({ "integrations": { "mcp": { "servers": [{
            "id": "at", "label": "App Toolchest", "enabled": true, "addonProjects": [],
            "source": { "kind": "remote", "url": url, "entryId": "app-toolchest", "caPem": ca },
            "secrets": {}, "toolEnabled": {}, "proxyUse": "auto", "setupComplete": true
        }] } } });
        put_section_value(&db, SettingsSection::Integrations, &saved).unwrap();
        db
    };
    let replaces = |db: InstanceDb| {
        let base = base.clone();
        async move {
            let found = probe_for(&db, &base).await.unwrap();
            found.certificate.unwrap().replaces
        }
    };
    let before = OwnCa::parse(&old.pem()).unwrap().fingerprint();
    let here = format!("{base}/mcp");
    assert_eq!(replaces(with(here.clone(), old.pem())).await, Some(before));
    assert_eq!(replaces(with(here, new.pem())).await, None);
    // The saved one is of another server.
    let elsewhere = "https://hub.lan:8443/mcp".to_string();
    assert_eq!(replaces(with(elsewhere, old.pem())).await, None);
}

/// What a real server says: `APP_TOOLCHEST=host cargo test
/// app_toolchest::detect::tests::live -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "asks a server of your own"]
async fn live_probe() {
    let address = std::env::var("APP_TOOLCHEST").unwrap();
    println!("{:#?}", probe(&address, None).await);
}
