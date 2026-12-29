//! Whether an App Toolchest answers at an address, before any sign-in.
//!
//! `GET /api/info` needs no token. It names the product, its version and the
//! MCP address the server was set up with. Tokens are valid for that address
//! only, so an answer that names another host is one to stop at.

use std::time::Duration;

use crate::net_util::is_loopback_host;
use crate::proxy::{apply_proxy, ProxyConfig};

/// Long enough for a server on the same network, short enough to wait for.
const TIMEOUT: Duration = Duration::from_secs(3);

/// The answer is three short fields.
const MAX_INFO_BYTES: u64 = 64 * 1024;

/// An App Toolchest that answered.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct AppToolchestProbe {
    pub version: String,
    /// Where its MCP endpoint is, by its own account.
    pub mcp_url: String,
    /// The address it is set up for, when that is on another host than the
    /// one asked: a sign-in would not work through this one.
    pub other_address: Option<String>,
}

#[derive(serde::Deserialize)]
struct Info {
    name: String,
    #[serde(default)]
    version: String,
    mcp_url: String,
}

/// Ask the server at `address` whether it is an App Toolchest. `address` is
/// what the user typed: a scheme is optional.
pub async fn probe(
    address: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<AppToolchestProbe, String> {
    let base = base_url(address)?;
    let info_url = base
        .join("api/info")
        .map_err(|e| format!("'{address}' is not an address: {e}"))?;
    let client = apply_proxy(
        reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none()),
        proxy,
    )?
    .build()
    .map_err(|e| format!("could not create an HTTP client: {e}"))?;
    let place = origin(&base);
    let nothing = || format!("Nothing answers at {place}.");
    let response = client.get(info_url).send().await.map_err(|e| {
        log::info!("app-toolchest: probe failed: {}", e.without_url());
        nothing()
    })?;
    let other = || format!("The server at {place} is not App Toolchest.");
    if !response.status().is_success() {
        return Err(other());
    }
    let body = crate::http_util::read_capped(response, MAX_INFO_BYTES)
        .await
        .map_err(|_| other())?;
    let info: Info = serde_json::from_slice(&body).map_err(|_| other())?;
    if info.name != super::ENTRY_ID {
        return Err(other());
    }
    let mcp = reqwest::Url::parse(&info.mcp_url)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
        .ok_or_else(|| format!("App Toolchest at {place} reports no usable MCP address."))?;
    Ok(AppToolchestProbe {
        version: info.version,
        other_address: (!same_host(&mcp, &base)).then(|| origin(&mcp)),
        mcp_url: mcp.to_string(),
    })
}

/// The address to ask, with `http://` for one typed without a scheme and
/// without a page's path: a copied `/apps/notes` still finds the server.
fn base_url(address: &str) -> Result<reqwest::Url, String> {
    let typed = address.trim();
    if typed.is_empty() {
        return Err("Enter the server's address.".into());
    }
    let full = match typed.contains("://") {
        true => typed.to_string(),
        false => format!("http://{typed}"),
    };
    crate::mcp::http::validate_url(&full)?;
    let mut url =
        reqwest::Url::parse(&full).map_err(|e| format!("'{typed}' is not an address: {e}"))?;
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Ok(url)
}

/// Whether two addresses are on one host. `localhost` and `127.0.0.1` are:
/// either way it is this computer, and the reported one is what's used.
fn same_host(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    let loopback = |u: &reqwest::Url| u.host_str().is_some_and(is_loopback_host);
    a.host_str() == b.host_str() || (loopback(a) && loopback(b))
}

/// `http://host:port`, as an address is shown.
fn origin(url: &reqwest::Url) -> String {
    url.origin().ascii_serialization()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;

    async fn serve(app: axum::Router) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await });
        port
    }

    async fn info(name: &str, mcp_url: &str) -> u16 {
        let body = serde_json::json!({"name": name, "version": "0.1.0", "mcp_url": mcp_url});
        serve(axum::Router::new().route("/api/info", get(move || async move { axum::Json(body) })))
            .await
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
                },
                "{typed}"
            );
        }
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
        let page = serve(axum::Router::new().route("/api/info", get(|| async { "<html>" }))).await;
        let missing = serve(axum::Router::new()).await;
        for port in [named, page, missing] {
            let err = probe(&format!("127.0.0.1:{port}"), None).await.unwrap_err();
            assert!(err.contains("is not App Toolchest"), "{err}");
        }
    }

    #[tokio::test]
    async fn a_silent_server_is_given_up_on() {
        let port = serve(axum::Router::new().route(
            "/api/info",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(60)).await;
                "late"
            }),
        ))
        .await;
        let started = std::time::Instant::now();
        let err = probe(&format!("127.0.0.1:{port}"), None).await.unwrap_err();
        assert!(err.contains("Nothing answers"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn an_address_that_is_not_one_is_refused() {
        for bad in ["", "   ", "file:///etc/passwd", "http://"] {
            assert!(probe(bad, None).await.is_err(), "{bad}");
        }
    }
}
