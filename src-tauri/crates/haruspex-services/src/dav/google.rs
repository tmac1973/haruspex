//! "Sign in with Google" for calendars and contacts.
//!
//! Google's data takes an OAuth bearer token instead of a password. Calendars
//! come from its Calendar API (`google_calendar.rs`) and contacts from its
//! People API (`google_contacts.rs`), both read-only. Haruspex registers one desktop OAuth client for everyone, so a
//! user's whole setup is a browser consent screen — no Cloud project of their
//! own. The flow is the installed-app one Google documents: a loopback
//! redirect to a port we listen on, PKCE, and a refresh token kept in the
//! secret store where a server account's password would be.
//!
//! The client comes from `google-oauth.json` at build time (see `build.rs`).
//! A build without it offers no Google sign-in rather than a broken one.
//!
//! A browser on another device (haruspex-server) can't reach this
//! computer's loopback port, so for it the sign-in starts here and hands the
//! consent URL back ([`browser_sign_in_start`]). With the built-in client,
//! a Desktop one that Google lets redirect only to `127.0.0.1`, the browser
//! lands on a page it can't load and the user pastes that address back
//! (`oauth_redirect::deliver_url`). A server may sign in with a Web client of
//! its own instead ([`use_own_client`]), which redirects to the owner API's
//! `/oauth/callback` and needs no paste.

use super::REQUEST_TIMEOUT;
use crate::proxy::{apply_proxy, ProxyConfig};
use crate::sync_util::LockExt;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";

/// Read-only calendars, read-only contacts, and who signed in.
const SCOPES: &str = "openid email \
    https://www.googleapis.com/auth/calendar.readonly \
    https://www.googleapis.com/auth/contacts.readonly";

const CALENDAR_SCOPE: &str = "https://www.googleapis.com/auth/calendar.readonly";

const CONTACTS_SCOPE: &str = "https://www.googleapis.com/auth/contacts.readonly";

/// Where calendar discovery starts for a Google account. Google serves no
/// `.well-known/caldav`, but this path answers the principal query, so the
/// usual principal → home-set ladder runs from here.
pub const CALDAV_BASE: &str = "https://apidata.googleusercontent.com/caldav/v2";

/// How long the browser consent may take before the sign-in gives up.
const CONSENT_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Client {
    id: String,
    secret: String,
    /// A Web client, whose redirect is an `https://` address, rather than a
    /// Desktop one, whose redirect is a loopback port.
    web: bool,
}

/// A client of the server's own, in place of the built-in one.
static OWN_CLIENT: OnceLock<Client> = OnceLock::new();

fn client() -> Option<Client> {
    if let Some(own) = OWN_CLIENT.get() {
        return Some(own.clone());
    }
    Some(Client {
        id: option_env!("HARUSPEX_GOOGLE_CLIENT_ID")?.to_string(),
        secret: option_env!("HARUSPEX_GOOGLE_CLIENT_SECRET")?.to_string(),
        web: false,
    })
}

/// Read the client JSON Google Cloud Console downloads: `{"web": {...}}`
/// for a Web application, `{"installed": {...}}` for a Desktop app.
fn parse_client(json: &str) -> Result<Client, String> {
    #[derive(Deserialize)]
    struct Keys {
        client_id: String,
        client_secret: String,
    }
    #[derive(Deserialize)]
    struct File {
        web: Option<Keys>,
        installed: Option<Keys>,
    }
    let file: File =
        serde_json::from_str(json).map_err(|e| format!("Not a Google OAuth client file: {e}"))?;
    let (keys, web) = match (file.web, file.installed) {
        (Some(k), _) => (k, true),
        (None, Some(k)) => (k, false),
        (None, None) => {
            return Err(
                "Not a Google OAuth client file: it has neither \"web\" nor \"installed\".".into(),
            )
        }
    };
    if keys.client_id.trim().is_empty() || keys.client_secret.trim().is_empty() {
        return Err("The Google OAuth client file has no client_id or client_secret.".into());
    }
    Ok(Client {
        id: keys.client_id.trim().to_string(),
        secret: keys.client_secret.trim().to_string(),
        web,
    })
}

/// Sign in with the client in `json` (Google's download, see
/// [`parse_client`]) rather than the built-in one, for as long as this
/// process runs. A server calls it once at start. Tokens one client issued
/// don't refresh with another, so accounts signed in before must sign in
/// again.
pub fn use_own_client(json: &str) -> Result<(), String> {
    let client = parse_client(json)?;
    OWN_CLIENT
        .set(client)
        .map_err(|_| "A Google OAuth client is already set.".to_string())
}

/// What a finished sign-in hands back.
pub struct Grant {
    pub email: String,
    pub refresh_token: String,
    pub calendars: bool,
    pub contacts: bool,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
    id_token: Option<String>,
    scope: Option<String>,
}

/// Longest a message of Google's may be in an error of ours: long enough for
/// "API has not been used in project … before or it is disabled", short
/// enough that a page of HTML can't fill Settings.
const UPSTREAM_MESSAGE_CHARS: usize = 300;

#[derive(Deserialize)]
struct TokenError {
    error: String,
    error_description: Option<String>,
}

/// What a finished consent hands back, before a caller checks its scopes.
pub struct Consent {
    pub email: String,
    pub refresh_token: String,
    /// The scopes Google granted, space-separated.
    pub granted: String,
}

/// Run the consent flow: open the browser, wait for Google to redirect back,
/// and trade the code for a refresh token.
pub async fn sign_in(proxy: Option<&ProxyConfig>) -> Result<Grant, String> {
    grant_of(consent(SCOPES, proxy).await?)
}

/// A granted consent's scopes checked: calendars, contacts or both.
fn grant_of(consent: Consent) -> Result<Grant, String> {
    let grant = Grant {
        email: consent.email,
        calendars: has_scope(&consent.granted, CALENDAR_SCOPE),
        contacts: has_scope(&consent.granted, CONTACTS_SCOPE),
        refresh_token: consent.refresh_token,
    };
    if !grant.calendars && !grant.contacts {
        return Err(
            "Google signed in without calendar or contacts access. Sign in again and tick both boxes."
                .into(),
        );
    }
    Ok(grant)
}

/// The consent flow for `scopes`, with no opinion on what was granted.
pub async fn consent(scopes: &str, proxy: Option<&ProxyConfig>) -> Result<Consent, String> {
    let client = client().ok_or("This build of Haruspex has no Google sign-in.")?;
    let (listener, port) = crate::loopback::bind("Google").await?;
    let redirect_uri = format!("http://127.0.0.1:{port}");

    let verifier = random_token(48)?;
    let state = random_token(24)?;
    let url = consent_url(
        &client.id,
        scopes,
        &redirect_uri,
        &challenge(&verifier),
        &state,
    );
    crate::links::open_in_browser(&url)?;

    let code = tokio::time::timeout(CONSENT_TIMEOUT, receive_code(&listener, &state))
        .await
        .map_err(|_| "Google sign-in timed out. Try again.".to_string())??;
    exchange(&client, &code, &redirect_uri, &verifier, proxy).await
}

/// Trade a consent's code for the refresh token and who signed in.
async fn exchange(
    client: &Client,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<Consent, String> {
    let response = http(proxy)?
        .post(TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form(&[
            ("code", code),
            ("client_id", client.id.as_str()),
            ("client_secret", client.secret.as_str()),
            ("redirect_uri", redirect_uri),
            ("grant_type", "authorization_code"),
            ("code_verifier", verifier),
        ]))
        .send()
        .await
        .map_err(|e| format!("Could not reach Google: {}", e.without_url()))?;
    let tokens = read_tokens(response).await?;

    let refresh_token = tokens
        .refresh_token
        .clone()
        .ok_or("Google did not grant lasting access. Try signing in again.")?;
    let email = tokens
        .id_token
        .as_deref()
        .and_then(email_from_id_token)
        .ok_or("Google did not say which account signed in.")?;
    let granted = tokens.scope.clone().unwrap_or_default();
    cache_token(&refresh_token, &tokens);
    Ok(Consent {
        email,
        refresh_token,
        granted,
    })
}

/// A current access token for a stored refresh token, refreshed when the
/// cached one is about to lapse.
pub async fn access_token(
    refresh_token: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<String, String> {
    if let Some(token) = cached_token(refresh_token) {
        return Ok(token);
    }
    let client = client().ok_or("This build of Haruspex has no Google sign-in.")?;
    let response = http(proxy)?
        .post(TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form(&[
            ("refresh_token", refresh_token),
            ("client_id", client.id.as_str()),
            ("client_secret", client.secret.as_str()),
            ("grant_type", "refresh_token"),
        ]))
        .send()
        .await
        .map_err(|e| format!("Could not reach Google: {}", e.without_url()))?;
    let tokens = read_tokens(response).await?;
    cache_token(refresh_token, &tokens);
    Ok(tokens.access_token)
}

/// Tell Google to forget a refresh token. Best effort: the token is deleted
/// locally either way, and an already-revoked one is not an error.
pub async fn revoke(refresh_token: &str, proxy: Option<&ProxyConfig>) {
    cache().lock_or_recover().remove(refresh_token);
    if let Ok(http) = http(proxy) {
        let _ = http
            .post(REVOKE_URL)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(form(&[("token", refresh_token)]))
            .send()
            .await;
    }
}

fn consent_url(
    client_id: &str,
    scopes: &str,
    redirect_uri: &str,
    challenge: &str,
    state: &str,
) -> String {
    let mut url = url::Url::parse(AUTH_URL).expect("the auth URL is valid");
    url.query_pairs_mut()
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair(
            "scope",
            &scopes.split_whitespace().collect::<Vec<_>>().join(" "),
        )
        .append_pair("code_challenge", challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state)
        // A refresh token, every time: without `prompt=consent` Google gives
        // one only on the first grant, and a re-sign-in would come back empty.
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent");
    url.into()
}

/// Wait for the browser to come back with `?code=…&state=…`.
async fn receive_code(listener: &tokio::net::TcpListener, state: &str) -> Result<String, String> {
    redirect_code(crate::loopback::receive(listener, "/", Some(state), "Google").await?)
}

/// The code in Google's answer, or why there is none.
fn redirect_code(redirect: crate::loopback::Redirect) -> Result<String, String> {
    use crate::loopback::Redirect;
    match redirect {
        Redirect::Answer(params) => params
            .get("code")
            .cloned()
            .ok_or_else(|| "Google sent no code.".to_string()),
        Redirect::Denied => Err("Google sign-in was cancelled.".into()),
        Redirect::Failed(error) => Err(format!("Google sign-in failed: {error}")),
    }
}

async fn read_tokens(response: reqwest::Response) -> Result<TokenResponse, String> {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if status.is_success() {
        return serde_json::from_str(&text)
            .map_err(|_| "Google's token answer could not be read.".to_string());
    }
    let error: Option<TokenError> = serde_json::from_str(&text).ok();
    Err(match error {
        Some(e) if e.error == "invalid_grant" => "Google access has expired or was removed. \
             Sign in again in Settings → Integrations → Calendar & Contacts."
            .into(),
        Some(e) if e.error == "access_denied" => {
            "Google sign-in was cancelled, or access wasn't granted.".into()
        }
        // Google's own words, but cleaned: it is text from another server,
        // headed for Settings and the app log.
        Some(e) => format!(
            "Google refused the sign-in: {}",
            crate::text_util::upstream_message(
                e.error_description.as_deref().unwrap_or(&e.error),
                UPSTREAM_MESSAGE_CHARS
            )
        ),
        None => format!("Google answered HTTP {}.", status.as_u16()),
    })
}

/// An `application/x-www-form-urlencoded` body.
fn form(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

fn has_scope(granted: &str, scope: &str) -> bool {
    granted.split_whitespace().any(|s| s == scope)
}

/// The `email` claim of an ID token. Not verified: the token came straight
/// from Google's token endpoint over TLS, and it only labels the account.
fn email_from_id_token(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    claims.get("email")?.as_str().map(str::to_string)
}

/// PKCE's S256 challenge for a verifier.
fn challenge(verifier: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest.as_ref())
}

/// `bytes` of OS randomness, URL-safe.
fn random_token(bytes: usize) -> Result<String, String> {
    use ring::rand::SecureRandom;
    let mut buf = vec![0u8; bytes];
    ring::rand::SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "Could not get randomness for the sign-in.".to_string())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

fn http(proxy: Option<&ProxyConfig>) -> Result<reqwest::Client, String> {
    apply_proxy(reqwest::Client::builder().timeout(REQUEST_TIMEOUT), proxy)?
        .build()
        .map_err(|e| format!("could not create an HTTP client: {e}"))
}

/// GET a Google API with the access token and decode its JSON. `service`
/// ("Google Calendar", "Google Contacts") names the API in every error.
pub(super) async fn get_json<T: serde::de::DeserializeOwned>(
    url: impl reqwest::IntoUrl,
    access_token: &str,
    proxy: Option<&ProxyConfig>,
    service: &str,
) -> Result<T, String> {
    let response = http(proxy)?
        .get(url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|e| format!("Could not reach {service}: {}", e.without_url()))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(describe_api_error(service, status.as_u16(), &text));
    }
    serde_json::from_str(&text).map_err(|_| format!("{service}'s answer could not be read."))
}

/// Google's own message, which names the actual cause ("API has not been
/// used in project …", "insufficient permissions") better than a status code.
fn describe_api_error(service: &str, status: u16, body: &str) -> String {
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string));
    match message {
        Some(m) => format!(
            "{service} refused the request (HTTP {status}): {}",
            crate::text_util::upstream_message(&m, UPSTREAM_MESSAGE_CHARS)
        ),
        None => format!("{service} answered HTTP {status}."),
    }
}

/// Access tokens by refresh token, in memory only. An hour each; refreshed a
/// minute early so a request never goes out with one about to lapse.
fn cache() -> &'static Mutex<HashMap<String, (String, Instant)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (String, Instant)>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cache_token(refresh_token: &str, tokens: &TokenResponse) {
    let life = Duration::from_secs(tokens.expires_in.unwrap_or(3600).saturating_sub(60));
    cache().lock_or_recover().insert(
        refresh_token.to_string(),
        (tokens.access_token.clone(), Instant::now() + life),
    );
}

fn cached_token(refresh_token: &str) -> Option<String> {
    let cache = cache().lock_or_recover();
    let (token, expires) = cache.get(refresh_token)?;
    (Instant::now() < *expires).then(|| token.clone())
}

/// What the settings card needs after a sign-in. The refresh token itself
/// stays in Rust: it goes to the secret store (session memory where nothing
/// lasting works), and only its key comes back.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GoogleSignIn {
    pub email: String,
    pub password_ref: String,
    pub has_calendars: bool,
    pub has_contacts: bool,
}

/// Whether this build can sign in to Google at all.
pub fn google_sign_in_available() -> bool {
    client().is_some()
}

/// Sign a calendar account in to Google and keep its refresh token.
pub async fn google_sign_in(
    account_id: String,
    proxy: Option<ProxyConfig>,
) -> Result<GoogleSignIn, String> {
    let grant = sign_in(proxy.as_ref()).await?;
    let key = super::account::secret_key(&account_id);
    crate::secrets::webview_set(key.clone(), grant.refresh_token).await?;
    Ok(GoogleSignIn {
        email: grant.email,
        password_ref: key,
        has_calendars: grant.calendars,
        has_contacts: grant.contacts,
    })
}

/// Revoke a Google account's access when it is removed.
pub async fn google_sign_out(
    account: super::account::DavAccount,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    if let Ok(resolved) = account.stored_secret().await {
        revoke(&resolved, proxy.as_ref()).await;
    }
    Ok(())
}

/// A sign-in a browser started, for it to open.
#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct GoogleBrowserSignIn {
    /// Google's consent page.
    pub url: String,
    /// Whether the user must paste back the address the browser ends on:
    /// the client only redirects to a loopback port, which the browser can't
    /// load unless it runs on this computer.
    pub paste: bool,
}

/// How long a browser's consent may take: it may include a paste.
const BROWSER_CONSENT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

type SignInTask = tokio::task::JoinHandle<Result<GoogleSignIn, String>>;

/// A browser's sign-in while it runs. The task goes to whoever waits; the
/// abort handle stays, so Cancel still stops it while the browser waits.
struct Running {
    abort: tokio::task::AbortHandle,
    task: Option<SignInTask>,
}

impl Running {
    fn new(task: SignInTask) -> Self {
        Self {
            abort: task.abort_handle(),
            task: Some(task),
        }
    }
}

/// Sign-ins a browser started, by [`browser_key`], until they end.
fn browser_sign_ins() -> &'static Mutex<HashMap<String, Running>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, Running>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// A browser sign-in's key: the account, and the server user it is for, so
/// no one waits on or cancels another's.
fn browser_key(owner: Option<&str>, account_id: &str) -> String {
    format!("{}\n{account_id}", owner.unwrap_or_default())
}

/// Start a sign-in for a browser at `origin` (its `location.origin`). The
/// browser opens the URL this returns, then calls [`browser_sign_in_wait`].
/// The refresh token is kept for `owner`, the server user signing in (none
/// on a server with no users).
pub async fn browser_sign_in_start(
    account_id: String,
    origin: String,
    owner: Option<String>,
    proxy: Option<ProxyConfig>,
) -> Result<GoogleBrowserSignIn, String> {
    let client = client().ok_or("This build of Haruspex has no Google sign-in.")?;
    let password_ref = super::account::secret_key(&account_id);
    let stored_key = crate::secrets::owned_key(owner.as_deref(), &password_ref)?;
    // A Web client comes back to the owner API; a Desktop one to a loopback
    // port, which only a browser on this computer reaches: the rest paste.
    let (listener, redirect_uri) = if client.web {
        (None, crate::oauth_redirect::redirect_uri(&origin)?)
    } else {
        let (listener, port) = crate::loopback::bind("Google").await?;
        (Some(listener), format!("http://127.0.0.1:{port}"))
    };
    let verifier = random_token(48)?;
    let state = random_token(24)?;
    let url = consent_url(
        &client.id,
        SCOPES,
        &redirect_uri,
        &challenge(&verifier),
        &state,
    );
    let answer = crate::oauth_redirect::expect(&state);
    let paste = !client.web;
    let task = tokio::spawn(async move {
        let wait = async {
            let redirect = match &listener {
                Some(listener) => tokio::select! {
                    r = answer => r.map_err(|_| "Google sign-in was stopped.".to_string())?,
                    r = crate::loopback::receive(listener, "/", Some(&state), "Google") => r?,
                },
                None => answer
                    .await
                    .map_err(|_| "Google sign-in was stopped.".to_string())?,
            };
            redirect_code(redirect)
        };
        let code = tokio::time::timeout(BROWSER_CONSENT_TIMEOUT, wait)
            .await
            .map_err(|_| "Google sign-in timed out. Try again.".to_string())??;
        let consent = exchange(&client, &code, &redirect_uri, &verifier, proxy.as_ref()).await?;
        let grant = grant_of(consent)?;
        crate::secrets::set(&stored_key, &grant.refresh_token).await?;
        Ok(GoogleSignIn {
            email: grant.email,
            password_ref,
            has_calendars: grant.calendars,
            has_contacts: grant.contacts,
        })
    });
    let key = browser_key(owner.as_deref(), &account_id);
    if let Some(old) = browser_sign_ins()
        .lock_or_recover()
        .insert(key, Running::new(task))
    {
        old.abort.abort();
    }
    Ok(GoogleBrowserSignIn { url, paste })
}

/// Wait for the sign-in [`browser_sign_in_start`] began for this account.
pub async fn browser_sign_in_wait(
    account_id: &str,
    owner: Option<&str>,
) -> Result<GoogleSignIn, String> {
    let key = browser_key(owner, account_id);
    let task = browser_sign_ins()
        .lock_or_recover()
        .get_mut(&key)
        .and_then(|r| r.task.take())
        .ok_or("No Google sign-in is running for that account. Start it again.")?;
    let abort = task.abort_handle();
    let outcome = task.await;
    // Forget it, unless a new sign-in for this account took its place.
    let mut running = browser_sign_ins().lock_or_recover();
    if running
        .get(&key)
        .is_some_and(|r| r.abort.id() == abort.id())
    {
        running.remove(&key);
    }
    drop(running);
    match outcome {
        Ok(result) => result,
        Err(e) if e.is_cancelled() => Err("Google sign-in was cancelled.".into()),
        Err(e) => Err(format!("Google sign-in stopped: {e}")),
    }
}

/// Stop a browser's sign-in, if one is running for this account.
pub fn browser_sign_in_cancel(account_id: &str, owner: Option<&str>) {
    if let Some(running) = browser_sign_ins()
        .lock_or_recover()
        .remove(&browser_key(owner, account_id))
    {
        running.abort.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_own_client_file_says_whether_it_is_a_web_client() {
        let web = parse_client(r#"{"web":{"client_id":"w.apps","client_secret":"s","redirect_uris":["https://h/oauth/callback"]}}"#).unwrap();
        assert_eq!(
            web,
            Client {
                id: "w.apps".into(),
                secret: "s".into(),
                web: true
            }
        );
        let desktop =
            parse_client(r#"{"installed":{"client_id":"d.apps","client_secret":"s"}}"#).unwrap();
        assert!(!desktop.web);
        assert!(parse_client(r#"{"other":{}}"#).is_err());
        assert!(parse_client(r#"{"web":{"client_id":"","client_secret":"s"}}"#).is_err());
        assert!(parse_client("not json").is_err());
    }

    #[tokio::test]
    async fn waiting_on_a_browser_sign_in_is_for_its_own_user_only() {
        let key = browser_key(Some("ann"), "dav-1");
        let task = tokio::spawn(async {
            Ok(GoogleSignIn {
                email: "ann@example.com".into(),
                password_ref: "dav:dav-1".into(),
                has_calendars: true,
                has_contacts: false,
            })
        });
        browser_sign_ins()
            .lock_or_recover()
            .insert(key, Running::new(task));
        assert!(browser_sign_in_wait("dav-1", Some("bob")).await.is_err());
        assert!(browser_sign_in_wait("dav-1", None).await.is_err());
        let done = browser_sign_in_wait("dav-1", Some("ann")).await.unwrap();
        assert_eq!(done.email, "ann@example.com");
        assert!(
            browser_sign_in_wait("dav-1", Some("ann")).await.is_err(),
            "once"
        );
    }

    #[tokio::test]
    async fn cancel_stops_a_sign_in_the_browser_is_waiting_on() {
        let task: SignInTask = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
            Err("never".to_string())
        });
        browser_sign_ins()
            .lock_or_recover()
            .insert(browser_key(None, "dav-c"), Running::new(task));
        let waiting = tokio::spawn(browser_sign_in_wait("dav-c", None));
        tokio::time::sleep(Duration::from_millis(50)).await;
        browser_sign_in_cancel("dav-c", None);
        let outcome = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the wait ends")
            .unwrap();
        assert_eq!(
            outcome.err().as_deref(),
            Some("Google sign-in was cancelled.")
        );
        assert!(!browser_sign_ins()
            .lock_or_recover()
            .contains_key(&browser_key(None, "dav-c")));
    }

    #[test]
    fn googles_message_is_cleaned_before_it_is_shown() {
        let body = format!(
            r#"{{"error":{{"message":"bad\nrequest\twith token=abc123 and {}"}}}}"#,
            "x".repeat(400)
        );
        let err = describe_api_error("Google Calendar", 400, &body);
        assert!(!err.contains('\n') && !err.contains('\t'), "{err}");
        assert!(!err.contains("abc123"), "{err}");
        assert!(err.chars().count() < 420, "cut to a readable length: {err}");
        assert!(err.ends_with('…'), "{err}");
    }

    #[test]
    fn googles_own_error_message_is_kept() {
        let err = describe_api_error(
            "Google Calendar",
            403,
            r#"{"error":{"code":403,"message":"Google Calendar API has not been used in project 1 before or it is disabled."}}"#,
        );
        assert!(err.contains("has not been used"), "{err}");
        assert!(err.starts_with("Google Calendar refused"), "{err}");
    }

    #[test]
    fn api_error_without_a_message_names_the_status() {
        assert_eq!(
            describe_api_error("Google Contacts", 500, "not json"),
            "Google Contacts answered HTTP 500."
        );
    }

    #[test]
    fn the_consent_url_asks_for_offline_read_access_with_pkce() {
        let url = consent_url("id.apps", SCOPES, "http://127.0.0.1:5000", "chal", "st");
        let parsed = url::Url::parse(&url).unwrap();
        let q: HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(q["redirect_uri"], "http://127.0.0.1:5000");
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["access_type"], "offline");
        assert_eq!(q["prompt"], "consent");
        assert!(q["scope"].contains(CALENDAR_SCOPE));
        assert!(q["scope"].contains(CONTACTS_SCOPE));
        assert!(
            !q["scope"].contains("auth/calendar "),
            "read-only calendar only"
        );
    }

    #[test]
    fn the_pkce_challenge_matches_the_rfc_example() {
        // RFC 7636, Appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn a_refusal_at_the_consent_page_reads_as_cancelled() {
        use crate::loopback::{parse, Redirect};
        assert_eq!(
            redirect_code(parse("/?code=abc&state=st", "/", Some("st")).unwrap()),
            Ok("abc".into())
        );
        assert!(redirect_code(Redirect::Denied)
            .unwrap_err()
            .contains("cancelled"));
    }

    #[test]
    fn the_email_comes_from_the_id_token() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"email":"me@gmail.com","email_verified":true}"#);
        assert_eq!(
            email_from_id_token(&format!("h.{payload}.s")).as_deref(),
            Some("me@gmail.com")
        );
        assert_eq!(email_from_id_token("garbage"), None);
    }

    #[test]
    fn granted_scopes_are_matched_whole() {
        let granted = format!("openid {CALENDAR_SCOPE} email");
        assert!(has_scope(&granted, CALENDAR_SCOPE));
        assert!(!has_scope(&granted, CONTACTS_SCOPE));
    }

    #[test]
    fn a_cached_token_is_used_until_just_before_it_lapses() {
        let tokens = TokenResponse {
            access_token: "at".into(),
            expires_in: Some(3600),
            refresh_token: None,
            id_token: None,
            scope: None,
        };
        cache_token("rt-fresh", &tokens);
        assert_eq!(cached_token("rt-fresh").as_deref(), Some("at"));
        let lapsing = TokenResponse {
            expires_in: Some(30),
            ..tokens
        };
        cache_token("rt-lapsing", &lapsing);
        assert_eq!(cached_token("rt-lapsing"), None);
    }

    /// Sign in for real and run discovery against Google's DAV hosts. Opens a
    /// browser; the refresh token is kept in `HARUSPEX_GOOGLE_TOKEN_FILE` so a
    /// rerun skips the consent screen. Ignored by default: it needs a person.
    #[tokio::test]
    #[ignore]
    async fn live_google_sign_in_and_discovery() {
        use super::super::account::{DavAccount, DavKind};

        let file = std::env::var("HARUSPEX_GOOGLE_TOKEN_FILE").expect("HARUSPEX_GOOGLE_TOKEN_FILE");
        let refresh = match std::fs::read_to_string(&file) {
            Ok(t) => t.trim().to_string(),
            Err(_) => {
                let grant = sign_in(None).await.expect("sign-in");
                println!(
                    "signed in as {} (calendars {}, contacts {})",
                    grant.email, grant.calendars, grant.contacts
                );
                std::fs::write(&file, &grant.refresh_token).unwrap();
                grant.refresh_token
            }
        };
        let account = DavAccount {
            id: "live".into(),
            kind: Some(DavKind::Google),
            label: "Google".into(),
            enabled: true,
            address: std::env::var("HARUSPEX_GOOGLE_EMAIL").unwrap_or_default(),
            username: String::new(),
            password: refresh,
            password_ref: None,
            calendar_url: None,
            contacts_url: None,
            has_calendars: None,
            has_contacts: None,
            secret_owner: None,
        };
        let commands = super::super::commands::dav_list_events(
            vec![account.clone()],
            None,
            None,
            None,
            Some("UTC".into()),
            None,
        )
        .await
        .expect("events");
        let mut per_calendar = std::collections::BTreeMap::<String, usize>::new();
        for event in &commands.events {
            *per_calendar
                .entry(event.calendar_name.len().to_string())
                .or_default() += 1;
        }
        println!(
            "events in the default window: {} across {} calendars; problems: {:?}",
            commands.events.len(),
            per_calendar.len(),
            commands.problems
        );
        let contacts =
            super::super::commands::dav_search_contacts(vec![account], String::new(), None)
                .await
                .expect("contacts");
        println!(
            "contacts: {} (showing {}); problems: {:?}",
            contacts.total_matched,
            contacts.contacts.len(),
            contacts.problems
        );
    }
}
