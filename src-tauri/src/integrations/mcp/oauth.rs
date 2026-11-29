//! Signing in to a remote MCP server in the browser.
//!
//! Most hosted MCP servers (Notion, Linear, Sentry, Stripe, Suno, …) take the
//! OAuth flow from the MCP authorization spec instead of a key a user can
//! paste. rmcp's `auth` feature does the protocol: metadata discovery, client
//! registration, PKCE, the code exchange and refresh. This module supplies
//! what rmcp leaves to the app: where tokens are kept, the loopback redirect,
//! the browser, and the proxy.
//!
//! # One flow for every server
//!
//! Nothing here is per vendor. A server is offered a sign-in when it answers
//! an anonymous `initialize` with `401` and a `Bearer` challenge, which is how
//! the spec says to ask. Haruspex registers itself as a public native client
//! called "Haruspex" by dynamic client registration; 23 of 30 servers probed
//! for #1452 allow that. Servers that need a pre-registered client (GitHub,
//! Asana, HubSpot, Box) and client ID metadata documents are later work there.
//!
//! # Bind, then register
//!
//! The redirect is `http://127.0.0.1:<port>/callback` on a port bound before
//! anything is sent, and a fresh registration is made with that exact port at
//! every sign-in. Suno rejects any port but the registered one, so a
//! registration must never be reused with a different port. Refreshing a
//! token does not involve the redirect, so this costs nothing afterwards.
//!
//! # Where tokens live
//!
//! In the secret store under `mcp:<id>:oauth`, as one JSON value: the client
//! ID and rmcp's token response. Rust writes and reads it; the webview never
//! sees it, and only lists the key in the server's `storedSecrets` so that
//! removing the server deletes it like any other secret.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tokio::net::TcpListener;

use rmcp::transport::auth::{
    AuthError, AuthorizationManager, AuthorizationRequest, AuthorizationSession, CredentialStore,
    StoredCredentials,
};
use tokio::sync::oneshot;

use crate::loopback::{self, Redirect};
use crate::proxy::{apply_proxy_with, ProxyConfig, ProxyUse};
use crate::sync_util::LockExt;

/// The `secrets` key a signed-in server's tokens are kept under.
pub const OAUTH_KEY: &str = "oauth";

/// What a refused connection starts with when signing in would fix it. The
/// frontend shows a Sign in button instead of the error (`mcpServers.svelte.ts`),
/// as it does for `BLOCKED_VERSION:`.
pub const SIGN_IN_REQUIRED: &str = "SIGN_IN_REQUIRED:";

/// The name Haruspex registers under, and the one a server's consent page
/// shows.
const CLIENT_NAME: &str = "Haruspex";

const CALLBACK_PATH: &str = "/callback";

/// How long the browser consent may take before the sign-in gives up.
const CONSENT_TIMEOUT: Duration = Duration::from_secs(300);

/// For discovery, registration and token requests. Shorter than the MCP
/// transport's, since none of these runs a tool.
const OAUTH_TIMEOUT: Duration = Duration::from_secs(30);

/// One server's tokens in the secret store.
struct SecretCredentialStore {
    key: String,
}

impl SecretCredentialStore {
    fn new(server_id: &str) -> Self {
        Self {
            key: super::server_config::secret_store_key(server_id, OAUTH_KEY),
        }
    }
}

fn store_error(e: impl std::fmt::Display) -> AuthError {
    AuthError::CredentialStoreError(e.to_string())
}

#[async_trait::async_trait]
impl CredentialStore for SecretCredentialStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let Some(json) = crate::secrets::get(&self.key).await.map_err(store_error)? else {
            return Ok(None);
        };
        serde_json::from_str(&json).map(Some).map_err(store_error)
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let json = serde_json::to_string(&credentials).map_err(store_error)?;
        crate::secrets::set(&self.key, &json)
            .await
            .map_err(store_error)
    }

    async fn clear(&self) -> Result<(), AuthError> {
        crate::secrets::delete(&self.key).await.map_err(store_error)
    }
}

/// The client every OAuth request goes through: the user's proxy, and no
/// redirects followed, since a token endpoint that redirects is not one to
/// send a code to.
fn oauth_http(proxy: Option<&ProxyConfig>, proxy_use: ProxyUse) -> Result<reqwest::Client, String> {
    apply_proxy_with(
        reqwest::Client::builder()
            .timeout(OAUTH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none()),
        proxy,
        proxy_use,
    )?
    .build()
    .map_err(|e| format!("could not create an HTTP client: {e}"))
}

/// An rmcp manager for `url` that keeps `server_id`'s tokens in the secret
/// store.
async fn manager(
    url: &str,
    server_id: &str,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> Result<AuthorizationManager, String> {
    super::http::validate_url(url)?;
    let mut manager = AuthorizationManager::new(url.trim())
        .await
        .map_err(|e| describe(&e))?;
    manager
        .with_client(oauth_http(proxy, proxy_use)?)
        .map_err(|e| describe(&e))?;
    manager.set_credential_store(SecretCredentialStore::new(server_id));
    Ok(manager)
}

/// A manager holding `server_id`'s saved sign-in, for the transport to take
/// tokens from. An error starting [`SIGN_IN_REQUIRED`] when there is none, or
/// it was made against an authorization server the MCP server no longer uses.
pub async fn signed_in_manager(
    url: &str,
    server_id: &str,
    label: &str,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> Result<AuthorizationManager, String> {
    let mut manager = manager(url, server_id, proxy, proxy_use).await?;
    if manager
        .initialize_from_store()
        .await
        .map_err(|e| describe(&e))?
    {
        Ok(manager)
    } else {
        Err(sign_in_required(label))
    }
}

/// The refusal the frontend turns into a Sign in button.
pub fn sign_in_required(label: &str) -> String {
    format!("{SIGN_IN_REQUIRED}{label} needs you to sign in.")
}

/// Sign-ins waiting for the browser, by server id, so a second click or a
/// Cancel ends the first instead of leaving it holding a port for five
/// minutes.
/// Each entry carries its attempt's number, so an attempt that ends only
/// removes its own.
type Pending = Mutex<HashMap<String, (u64, oneshot::Sender<()>)>>;

fn pending() -> &'static Pending {
    static PENDING: OnceLock<Pending> = OnceLock::new();
    PENDING.get_or_init(Default::default)
}

static NEXT_ATTEMPT: AtomicU64 = AtomicU64::new(0);

/// Drop a finished attempt's entry, only if it is still its own: a second
/// click has already replaced it with one that must stay cancellable.
fn finish_attempt(server_id: &str, attempt: u64) {
    let mut waiting = pending().lock_or_recover();
    if waiting.get(server_id).is_some_and(|(a, _)| *a == attempt) {
        waiting.remove(server_id);
    }
}

/// Stop a sign-in that is waiting for the browser. Nothing happens when none
/// is.
pub fn cancel(server_id: &str) {
    if let Some((_, stop)) = pending().lock_or_recover().remove(server_id) {
        let _ = stop.send(());
    }
}

/// Run the browser sign-in for one server and keep its tokens.
///
/// Registers a fresh client for this sign-in's port, opens the consent page,
/// waits for the redirect, and trades the code for tokens, which rmcp saves
/// through [`SecretCredentialStore`].
pub async fn sign_in(
    server_id: &str,
    url: &str,
    label: &str,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> Result<(), String> {
    let manager = manager(url, server_id, proxy, proxy_use).await?;
    let (session, listener) = begin(manager, label).await?;

    let (stop, stopped) = oneshot::channel();
    cancel(server_id);
    let attempt = NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed);
    pending()
        .lock_or_recover()
        .insert(server_id.to_string(), (attempt, stop));

    let outcome = async {
        crate::links::open_in_browser(session.get_authorization_url())?;
        tokio::select! {
            answer = tokio::time::timeout(
                CONSENT_TIMEOUT,
                loopback::receive(&listener, CALLBACK_PATH, None, label),
            ) => answer.map_err(|_| "Sign-in timed out. Try again.".to_string())?,
            _ = stopped => Err("Sign-in was cancelled.".to_string()),
        }
    }
    .await;
    finish_attempt(server_id, attempt);

    let params = match outcome? {
        Redirect::Answer(params) => params,
        Redirect::Denied => return Err("Sign-in was cancelled.".into()),
        Redirect::Failed(error) => return Err(format!("{label} refused the sign-in: {error}")),
    };
    let code = params.get("code").map(String::as_str).unwrap_or_default();
    let state = params.get("state").map(String::as_str).unwrap_or_default();
    session
        .handle_callback_with_issuer(code, state, params.get("iss").map(String::as_str))
        .await
        .map_err(|e| describe(&e))?;
    Ok(())
}

/// Everything before the browser: bind the redirect port, find the server's
/// authorization server, and register a client for that exact port. Returns
/// the session holding the consent URL, and the listener the browser will
/// come back to.
async fn begin(
    mut manager: AuthorizationManager,
    label: &str,
) -> Result<(AuthorizationSession, TcpListener), String> {
    let (listener, port) = loopback::bind(label).await?;
    let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");

    let resolution = manager.resolve_metadata().await.map_err(|e| describe(&e))?;
    // rmcp falls back to guessing endpoints from the URL. A server that
    // publishes no metadata is not one to send a user's browser to.
    if !resolution.source.is_discovered() {
        return Err(format!(
            "{label} does not offer a sign-in Haruspex can use."
        ));
    }
    manager.set_metadata(resolution.metadata);

    let request = AuthorizationRequest::new(&redirect_uri).with_client_name(CLIENT_NAME);
    let session = AuthorizationSession::new(manager, request)
        .await
        .map_err(|(_, e)| describe(&e))?;
    Ok((session, listener))
}

/// End a server's sign-in: ask the service to revoke Haruspex's tokens, then
/// forget them here. Returns whether the service took the revocation.
///
/// The local copy goes whatever the service says. Revoking is best effort:
/// a service that publishes no revocation endpoint, or cannot be reached,
/// leaves Haruspex listed in its own settings until the user removes it
/// there. Removing it from a service's web page is not always enough on its
/// own; Notion's kept the grant working in the #1452 tests.
pub async fn sign_out(
    server_id: &str,
    url: &str,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> Result<bool, String> {
    cancel(server_id);
    let store = SecretCredentialStore::new(server_id);
    let revoked = match store.load().await {
        Ok(Some(stored)) => revoke(url, server_id, &stored, proxy, proxy_use).await,
        _ => false,
    };
    store.clear().await.map_err(|e| describe(&e))?;
    Ok(revoked)
}

/// RFC 7009 revocation of a sign-in's tokens, refresh token first, since
/// revoking it ends the whole grant on most servers. `true` when the server
/// published an endpoint and accepted the refresh token's revocation (or,
/// with none, the access token's).
async fn revoke(
    url: &str,
    server_id: &str,
    stored: &StoredCredentials,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> bool {
    let Ok(manager) = manager(url, server_id, proxy, proxy_use).await else {
        return false;
    };
    let Ok(resolution) = manager.resolve_metadata().await else {
        return false;
    };
    if !resolution.source.is_discovered() {
        return false;
    }
    let Some(endpoint) = revocation_endpoint(&resolution.metadata.additional_fields) else {
        return false;
    };
    let Ok(client) = oauth_http(proxy, proxy_use) else {
        return false;
    };
    let tokens = serde_json::to_value(&stored.token_response).unwrap_or_default();
    let mut revoked = false;
    for hint in ["refresh_token", "access_token"] {
        let Some(token) = tokens.get(hint).and_then(|v| v.as_str()) else {
            continue;
        };
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("token", token)
            .append_pair("token_type_hint", hint)
            .append_pair("client_id", &stored.client_id)
            .finish();
        let accepted = client
            .post(endpoint.as_str())
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if !accepted {
            log::warn!(
                "mcp: {} did not accept revoking the {hint}",
                crate::text_util::url_for_log(&endpoint)
            );
        }
        revoked |= accepted;
        // The refresh token's revocation ends the grant; the access token is
        // only sent on its own when there was no refresh token.
        if accepted {
            break;
        }
    }
    revoked
}

/// The `revocation_endpoint` from authorization-server metadata, when it is
/// an https URL. A plain-http one would send tokens in the clear.
fn revocation_endpoint(fields: &HashMap<String, serde_json::Value>) -> Option<String> {
    let endpoint = fields.get("revocation_endpoint")?.as_str()?;
    let parsed = url::Url::parse(endpoint).ok()?;
    (parsed.scheme() == "https").then(|| endpoint.to_string())
}

/// Whether a refused connection would work after a sign-in.
///
/// Asked only after a connection failed, so the cost is one more request on a
/// path that is already an error. Signed in, a sign-in that rmcp can no
/// longer refresh is the answer. Otherwise the server is asked directly: an
/// `initialize` carrying the current token, or none, answered `401` with a
/// `Bearer` challenge, is the spec's way of saying "sign in".
pub async fn needs_sign_in(
    url: &str,
    signed_in_as: Option<&str>,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> bool {
    let token = match signed_in_as {
        Some(server_id) => {
            let Ok(manager) = manager(url, server_id, proxy, proxy_use).await else {
                return false;
            };
            match manager.get_access_token().await {
                Ok(token) => Some(token),
                Err(AuthError::AuthorizationRequired) => return true,
                Err(_) => return false,
            }
        }
        None => None,
    };
    let Ok(client) = oauth_http(proxy, proxy_use) else {
        return false;
    };
    let mut request = client
        .post(url.trim())
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .body(INITIALIZE);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    match request.send().await {
        Ok(response) => is_bearer_challenge(
            response.status().as_u16(),
            response
                .headers()
                .get(reqwest::header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok()),
        ),
        Err(_) => false,
    }
}

/// The smallest `initialize` a server will judge.
const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"Haruspex","version":"0"}}}"#;

/// `401` with a `Bearer` challenge. A `401` with no challenge, or a `Basic`
/// one, wants a key or a password, not a sign-in.
fn is_bearer_challenge(status: u16, www_authenticate: Option<&str>) -> bool {
    status == 401
        && www_authenticate
            .is_some_and(|h| h.trim_start().to_ascii_lowercase().starts_with("bearer"))
}

/// rmcp's error in words for the row. Its own messages are written for
/// developers; the ones a user can act on are reworded.
fn describe(e: &AuthError) -> String {
    let text = match e {
        AuthError::RegistrationFailed(detail) => {
            format!("The server would not register Haruspex as an app: {detail}")
        }
        AuthError::NoAuthorizationSupport => "The server does not offer a sign-in.".into(),
        AuthError::PkceUnsupported => {
            "The server's sign-in does not support PKCE, which Haruspex requires.".into()
        }
        AuthError::TokenExchangeFailed(detail) => {
            format!("The server did not accept the sign-in: {detail}")
        }
        other => other.to_string(),
    };
    crate::text_util::redact_secrets(&text, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bearer_401_asks_for_a_sign_in() {
        assert!(is_bearer_challenge(
            401,
            Some(
                r#"Bearer resource_metadata="https://x.test/.well-known/oauth-protected-resource""#
            )
        ));
        assert!(is_bearer_challenge(401, Some("bearer realm=\"x\"")));
        assert!(!is_bearer_challenge(401, None));
        assert!(!is_bearer_challenge(401, Some("Basic realm=\"x\"")));
        assert!(!is_bearer_challenge(
            403,
            Some("Bearer error=\"insufficient_scope\"")
        ));
        assert!(!is_bearer_challenge(500, Some("Bearer")));
    }

    #[test]
    fn the_refusal_carries_the_marker_the_frontend_reads() {
        let e = sign_in_required("Suno");
        assert!(e.starts_with(SIGN_IN_REQUIRED), "{e}");
        assert!(e.ends_with("Suno needs you to sign in."), "{e}");
    }

    #[tokio::test]
    async fn tokens_round_trip_through_the_secret_store() {
        let store = SecretCredentialStore::new("oauth-test-round-trip");
        let credentials =
            StoredCredentials::new("client-1".into(), None, vec!["read".into()], None);
        crate::secrets::seed_for_test(&store.key, &serde_json::to_string(&credentials).unwrap());
        let loaded = store.load().await.unwrap().unwrap();
        assert_eq!(loaded.client_id, "client-1");
        assert_eq!(loaded.granted_scopes, vec!["read".to_string()]);
    }

    #[test]
    fn only_an_https_revocation_endpoint_is_used() {
        let fields = |v: &str| HashMap::from([("revocation_endpoint".into(), v.into())]);
        assert_eq!(
            revocation_endpoint(&fields("https://mcp.notion.com/token")).as_deref(),
            Some("https://mcp.notion.com/token")
        );
        assert_eq!(revocation_endpoint(&fields("http://x.test/revoke")), None);
        assert_eq!(revocation_endpoint(&fields("not a url")), None);
        assert_eq!(revocation_endpoint(&HashMap::new()), None);
    }

    #[test]
    fn tokens_are_kept_under_the_server_s_own_key() {
        assert_eq!(SecretCredentialStore::new("abc").key, "mcp:abc:oauth");
    }

    #[test]
    fn a_finished_attempt_leaves_a_newer_one_cancellable() {
        let (first, _) = oneshot::channel();
        pending()
            .lock_or_recover()
            .insert("race".into(), (1, first));
        // A second click replaces the entry; the first attempt then ends and
        // must not take the second's with it.
        let (second, mut second_stopped) = oneshot::channel();
        pending()
            .lock_or_recover()
            .insert("race".into(), (2, second));
        finish_attempt("race", 1);
        cancel("race");
        assert!(second_stopped.try_recv().is_ok());
    }

    /// Against Linear's real server: it asks for a sign-in, publishes its
    /// metadata, registers Haruspex for this port, and hands back a consent
    /// URL with PKCE that comes back to it. Registers one throwaway client and
    /// opens no browser.
    /// `cargo test oauth::tests::live -- --ignored`.
    #[tokio::test]
    #[ignore = "reaches mcp.linear.app"]
    async fn live_linear_registers_and_builds_a_consent_url() {
        const URL: &str = "https://mcp.linear.app/mcp";
        assert!(needs_sign_in(URL, None, None, ProxyUse::Auto).await);

        let manager = manager(URL, "live-linear", None, ProxyUse::Auto)
            .await
            .unwrap();
        let (session, listener) = begin(manager, "Linear").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let consent = url::Url::parse(session.get_authorization_url()).unwrap();
        let params: HashMap<_, _> = consent.query_pairs().into_owned().collect();
        assert_eq!(
            params["redirect_uri"],
            format!("http://127.0.0.1:{port}/callback")
        );
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["response_type"], "code");
        assert!(!params["client_id"].is_empty());
        assert!(params.contains_key("state"));
    }

    /// The whole sign-in against a real server, by hand: opens your browser,
    /// waits for you to approve Haruspex, trades the code, keeps the tokens,
    /// connects through the signed-in transport and lists the tools, then
    /// refreshes the token and connects again. Signs out at the end.
    ///
    /// Defaults to Linear; set `HARUSPEX_LIVE_MCP_URL` for another server.
    /// The tokens go through the real secret store (the keychain when it
    /// works) under a throwaway server id, and are deleted afterwards.
    ///
    /// `cargo test live_full_sign_in -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "opens a browser and needs a person to approve"]
    async fn live_full_sign_in() {
        let url = std::env::var("HARUSPEX_LIVE_MCP_URL")
            .unwrap_or_else(|_| "https://mcp.linear.app/mcp".into());
        let id = format!("live-sign-in-{}", uuid::Uuid::new_v4());
        let data = tempfile::tempdir().unwrap();
        crate::secrets::init(data.path().to_path_buf());

        let outcome = live_sign_in_and_use(&url, &id).await;
        let store = SecretCredentialStore::new(&id);
        let before = store.load().await.unwrap();
        // Revoking leaves no "Haruspex" behind in the service's own settings.
        let revoked = sign_out(&id, &url, None, ProxyUse::Auto).await.unwrap();
        eprintln!("signed out; the service accepted the revocation: {revoked}");
        assert!(
            store.load().await.unwrap().is_none(),
            "signing out left the tokens behind"
        );
        let refused = match (revoked, before) {
            (true, Some(old)) => refresh_is_refused(&url, &id, old).await,
            _ => Ok(()),
        };
        outcome.unwrap();
        refused.unwrap();
    }

    /// Put revoked tokens back for a moment and check the service refuses to
    /// refresh them: proof the revocation took, not only that it answered OK.
    async fn refresh_is_refused(url: &str, id: &str, old: StoredCredentials) -> Result<(), String> {
        let store = SecretCredentialStore::new(id);
        store.save(old).await.map_err(|e| e.to_string())?;
        let result = async {
            let manager = signed_in_manager(url, id, "Live test", None, ProxyUse::Auto).await?;
            Ok::<_, String>(manager.refresh_token().await)
        }
        .await;
        store.clear().await.map_err(|e| e.to_string())?;
        match result? {
            Ok(_) => Err("the service still refreshed a revoked sign-in".into()),
            Err(e) => {
                eprintln!("the revoked refresh token is refused: {e}");
                Ok(())
            }
        }
    }

    async fn live_sign_in_and_use(url: &str, id: &str) -> Result<(), String> {
        let auto = ProxyUse::Auto;
        if !needs_sign_in(url, None, None, auto).await {
            return Err(format!("{url} did not ask for a sign-in"));
        }
        eprintln!("Approve Haruspex in the browser window that opens (5 minutes)…");
        sign_in(id, url, "Live test", None, auto).await?;
        let stored = SecretCredentialStore::new(id)
            .load()
            .await
            .map_err(|e| e.to_string())?
            .ok_or("no tokens were saved")?;
        eprintln!(
            "signed in: client {}, scopes {:?}, refresh token: {}",
            stored.client_id,
            stored.granted_scopes,
            // oauth2's accessor is on a trait rmcp does not re-export.
            serde_json::to_value(&stored.token_response)
                .ok()
                .is_some_and(|v| v.get("refresh_token").is_some())
        );

        let connect_and_list = |round: &'static str| async move {
            let supervisor = super::super::McpSupervisor::new(None);
            let manager = signed_in_manager(url, id, "Live test", None, auto).await?;
            let http = super::super::http::HttpConfig::bearer(url, None);
            supervisor
                .connect_remote(id, &http, Some(manager), None, auto)
                .await?;
            let tools = supervisor.list_tools(id).await?;
            let _ = supervisor.stop(id).await;
            if tools.is_empty() {
                return Err(format!("{round}: the server listed no tools"));
            }
            let names: Vec<_> = tools.iter().take(8).map(|t| t.name.as_str()).collect();
            eprintln!("{round}: {} tools, e.g. {names:?}", tools.len());
            Ok::<(), String>(())
        };
        connect_and_list("first connection").await?;
        if needs_sign_in(url, Some(id), None, auto).await {
            return Err("still asked for a sign-in after signing in".into());
        }

        let manager = signed_in_manager(url, id, "Live test", None, auto).await?;
        match manager.refresh_token().await {
            Ok(_) => {
                eprintln!("refreshed the token");
                connect_and_list("after the refresh").await?;
            }
            Err(AuthError::AuthorizationRequired) => {
                eprintln!("the server gave no refresh token, so there is nothing to refresh");
            }
            Err(e) => return Err(format!("refresh failed: {e}")),
        }
        Ok(())
    }

    /// Hugging Face answers an anonymous `initialize`, so it is not offered a
    /// sign-in. `cargo test oauth::tests::live -- --ignored`.
    #[tokio::test]
    #[ignore = "reaches huggingface.co"]
    async fn live_a_server_that_answers_anonymously_is_not_offered_a_sign_in() {
        assert!(!needs_sign_in("https://huggingface.co/mcp", None, None, ProxyUse::Auto).await);
    }
}
