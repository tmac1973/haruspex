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
    AuthError, AuthorizationManager, AuthorizationMetadataResolution, AuthorizationRequest,
    AuthorizationSession, CredentialStore, InMemoryCredentialStore, OAuthClientConfig,
    StoredCredentials,
};
use serde::{Deserialize, Serialize};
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

/// The `secrets` key of the OAuth client a server signs in with.
pub const CLIENT_KEY: &str = "oauthClient";

/// The OAuth client a server's sign-in uses.
///
/// Kept apart from the tokens because it outlives them in one case and must
/// not in the other: an app the user registered with the service keeps its
/// ID through a sign-out, while one Haruspex registered itself is made fresh
/// for each sign-in's port and goes with it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientIdentity {
    pub client_id: String,
    /// Issued by the service: by its registration endpoint for a client
    /// Haruspex registered (Supabase issues one), or with the user's own app.
    /// rmcp does not keep it, so it is kept here for refreshes and
    /// revocation.
    #[serde(default)]
    pub client_secret: Option<String>,
    /// The callback port an app the user registered expects. Services make a
    /// user list the redirect URL exactly, so it cannot change per sign-in.
    #[serde(default)]
    pub port: Option<u16>,
    pub source: ClientSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClientSource {
    /// Haruspex registered it, by dynamic client registration.
    Registered,
    /// The user registered it with the service and entered its ID.
    User,
    /// Haruspex's own app with a service that lets no app register itself
    /// ([`built_in_client`]). Only its ID is stored: the secret is the
    /// build's, so a release that rotates it needs no new sign-in.
    BuiltIn,
}

/// One of Haruspex's own OAuth apps, compiled in by `build.rs`.
#[derive(Clone, Copy)]
pub struct BuiltInClient {
    /// The authorization server's `issuer`, which picks the app.
    pub issuer: &'static str,
    pub client_id: &'static str,
    pub client_secret: &'static str,
    /// What to ask for, instead of everything the server lists.
    pub scopes: &'static [&'static str],
}

/// Haruspex's own apps in this build. A build without `github-oauth.json`
/// has none, and GitHub's hosted server then asks for the user's own app.
///
/// The GitHub secret is compiled in, so anyone with the binary can read it.
/// That is a known trade-off, checked on 2026-12-21: GitHub's web flow wants
/// `client_secret` at the token exchange even with PKCE (it has no public
/// clients, for OAuth apps or GitHub Apps), and only the device flow works
/// with the client ID alone. Moving to the device flow would drop the secret
/// but change the sign-in: the user types a code on github.com instead of
/// approving a redirect, a flow that is easier to phish. What the secret
/// buys an attacker is limited, since every token still needs the user's
/// own consent in the browser; it lets someone pass their app off as
/// Haruspex on GitHub's consent page. Rotate it in `github-oauth.json` if it
/// is abused; a `BuiltIn` client stores only its ID, so no one signs in again.
fn built_in_clients() -> Vec<BuiltInClient> {
    let mut clients = Vec::new();
    if let (Some(client_id), Some(client_secret)) = (
        option_env!("HARUSPEX_GITHUB_CLIENT_ID"),
        option_env!("HARUSPEX_GITHUB_CLIENT_SECRET"),
    ) {
        clients.push(BuiltInClient {
            issuer: GITHUB_ISSUER,
            client_id,
            client_secret,
            // The server lists ten, write:packages, gist and notifications
            // among them. Reading repositories, issues and pull requests,
            // the catalog entry's default tools, needs these three; `repo`
            // is the only scope GitHub offers for private repositories.
            scopes: &["repo", "read:org", "read:user"],
        });
    }
    clients
}

/// The authorization server of GitHub's hosted MCP server
/// (`api.githubcopilot.com/mcp`), from its published metadata.
const GITHUB_ISSUER: &str = "https://github.com/login/oauth";

/// Haruspex's own app for the authorization server with `issuer`, if any.
pub fn built_in_client(issuer: Option<&str>) -> Option<BuiltInClient> {
    let issuer = issuer?.trim_end_matches('/');
    built_in_clients().into_iter().find(|c| c.issuer == issuer)
}

/// The secret a stored client signs in with: its own, or the build's for
/// Haruspex's own app.
fn secret_of(client: &ClientIdentity) -> Option<String> {
    match client.source {
        ClientSource::BuiltIn => built_in_clients()
            .into_iter()
            .find(|c| c.client_id == client.client_id)
            .map(|c| c.client_secret.to_string()),
        _ => client.client_secret.clone(),
    }
}

/// By hand, so a `{:?}` never prints the secret.
impl std::fmt::Debug for ClientIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientIdentity")
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self
                    .client_secret
                    .as_deref()
                    .map(crate::text_util::redacted),
            )
            .field("port", &self.port)
            .field("source", &self.source)
            .finish()
    }
}

/// Whose sign-in: server `id`'s, of the instance, or with an `owner` the one
/// a server user added for themselves. Theirs is kept under their prefix
/// (`server_config::own_secret_key`), and its requests reach only public
/// addresses, as their server's connection does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Whose<'a> {
    pub id: &'a str,
    pub owner: Option<&'a str>,
    /// The server's own authority (`own_ca`). Its sign-in is then at the
    /// server's own address, and nowhere else.
    pub ca: Option<&'a str>,
}

impl<'a> Whose<'a> {
    /// The instance's server `id`: the desktop's, and an admin's.
    pub fn instance(id: &'a str) -> Self {
        Self {
            id,
            owner: None,
            ca: None,
        }
    }

    /// `config`'s, by its owner: its sign-in group's when it shares one, so
    /// every server of the group signs in, refreshes and signs out as one.
    pub fn of(config: &'a super::server_config::McpServerConfig) -> Self {
        Self {
            id: config.sign_in_group.as_deref().unwrap_or(&config.id),
            owner: config.owner.as_deref(),
            ca: config.own_ca(),
        }
    }

    /// Where this sign-in's secret `key` is kept.
    fn key(self, key: &str) -> Result<String, String> {
        super::server_config::own_secret_key(self.owner, self.id, key)
    }

    /// Whether its requests reach only public addresses.
    fn public_only(self) -> bool {
        self.owner.is_some()
    }

    /// Whether the endpoints its server names are checked before use.
    fn confined(self) -> bool {
        self.public_only() || self.ca.is_some()
    }
}

fn client_key(server: Whose<'_>) -> Result<String, String> {
    server.key(CLIENT_KEY)
}

/// The client a server signs in with, when one is kept.
pub async fn load_client(server: Whose<'_>) -> Result<Option<ClientIdentity>, String> {
    match crate::secrets::get(&client_key(server)?).await? {
        Some(json) => serde_json::from_str(&json)
            .map(Some)
            .map_err(|e| format!("The saved sign-in app is unreadable: {e}")),
        None => Ok(None),
    }
}

pub async fn save_client(server: Whose<'_>, client: &ClientIdentity) -> Result<(), String> {
    let json = serde_json::to_string(client).map_err(|e| e.to_string())?;
    crate::secrets::set(&client_key(server)?, &json).await
}

pub async fn delete_client(server: Whose<'_>) -> Result<(), String> {
    crate::secrets::delete(&client_key(server)?).await
}

/// The user's own app, from what they typed. A blank secret keeps the one
/// already saved for their app, as the other secret fields do; a secret
/// Haruspex's own registration was issued is never carried over.
pub fn own_app(
    existing: Option<ClientIdentity>,
    client_id: &str,
    client_secret: Option<&str>,
    port: u16,
) -> Result<ClientIdentity, String> {
    let client_id = client_id.trim();
    if client_id.is_empty() {
        return Err("Enter the app's client ID.".into());
    }
    if port < 1024 {
        return Err("Use a port from 1024 to 65535.".into());
    }
    let kept = existing
        .filter(|c| c.source == ClientSource::User)
        .and_then(|c| c.client_secret);
    let client_secret = client_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(kept);
    Ok(ClientIdentity {
        client_id: client_id.to_string(),
        client_secret,
        port: Some(port),
        source: ClientSource::User,
    })
}

/// The name Haruspex registers under, and the one a server's consent page
/// shows.
const CLIENT_NAME: &str = "Haruspex";

const CALLBACK_PATH: &str = "/callback";

/// How long the browser consent may take before the sign-in gives up.
const CONSENT_TIMEOUT: Duration = Duration::from_secs(300);

/// Longer for a browser elsewhere, which may have to copy an address back.
const BROWSER_CONSENT_TIMEOUT: Duration = Duration::from_secs(600);

/// For discovery, registration and token requests. Shorter than the MCP
/// transport's, since none of these runs a tool.
const OAUTH_TIMEOUT: Duration = Duration::from_secs(30);

/// One server's tokens in the secret store.
struct SecretCredentialStore {
    key: String,
}

impl SecretCredentialStore {
    fn new(server: Whose<'_>) -> Result<Self, String> {
        Ok(Self {
            key: server.key(OAUTH_KEY)?,
        })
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
fn oauth_http(
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
    server: Whose<'_>,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(OAUTH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    builder = super::own_ca::trust(builder, server.ca)?;
    if server.public_only() {
        // A server user's own server names its authorization server, which
        // may be anywhere: only public addresses when a name is looked up
        // (a literal address is checked by `public_url`).
        builder = builder.dns_resolver(crate::proxy::public_only_resolver(proxy));
    }
    apply_proxy_with(builder, proxy, proxy_use)?
        .build()
        .map_err(|e| format!("could not create an HTTP client: {e}"))
}

/// `url`, when `server`'s requests may reach it: any http(s) URL, or for a
/// server user's own server a public one.
fn public_url(server: Whose<'_>, url: &str) -> Result<(), String> {
    super::http::validate_url(url)?;
    if server.public_only() {
        crate::proxy::validate_url(url.trim())
            .map_err(|e| format!("{e}: your own MCP servers reach only public addresses"))?;
    }
    Ok(())
}

/// An rmcp manager for `url` that keeps `server_id`'s tokens in the secret
/// store.
pub(crate) async fn manager(
    url: &str,
    server: Whose<'_>,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> Result<AuthorizationManager, String> {
    public_url(server, url)?;
    let mut manager = AuthorizationManager::new(url.trim())
        .await
        .map_err(|e| describe(&e))?;
    manager
        .with_client(oauth_http(proxy, proxy_use, server)?)
        .map_err(|e| describe(&e))?;
    manager.set_credential_store(SecretCredentialStore::new(server)?);
    if server.confined() {
        // Checked now, so a sign-in restored from the store refreshes only
        // at the endpoints checked here (rmcp keeps metadata already set).
        let resolution = resolve_metadata(&manager, server, url).await?;
        manager.set_metadata(resolution.metadata);
    }
    Ok(manager)
}

/// `manager`'s authorization-server metadata. For a server user's own server,
/// every endpoint in it must be a public address: rmcp checks the issuer's
/// host, but not the endpoints the issuer then names. For one with its own
/// authority, every endpoint must be at the address `url` is at: the client
/// that asks them trusts that authority.
async fn resolve_metadata(
    manager: &AuthorizationManager,
    server: Whose<'_>,
    url: &str,
) -> Result<AuthorizationMetadataResolution, String> {
    let resolution = manager.resolve_metadata().await.map_err(|e| describe(&e))?;
    if server.confined() {
        let m = &resolution.metadata;
        let endpoints = [Some(&m.authorization_endpoint), Some(&m.token_endpoint)]
            .into_iter()
            .chain([m.registration_endpoint.as_ref(), m.issuer.as_ref()])
            .flatten()
            .cloned()
            .chain(revocation_endpoint(&m.additional_fields));
        for endpoint in endpoints {
            public_url(server, &endpoint)?;
            if server.ca.is_some() && !super::own_ca::same_origin(&endpoint, url) {
                return Err("The server's sign-in is at another address.".into());
            }
        }
    }
    Ok(resolution)
}

/// A manager holding `server_id`'s saved sign-in, for the transport to take
/// tokens from. An error starting [`SIGN_IN_REQUIRED`] when there is none, or
/// it was made against an authorization server the MCP server no longer uses.
pub async fn signed_in_manager(
    url: &str,
    server: Whose<'_>,
    label: &str,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> Result<AuthorizationManager, String> {
    let mut manager = manager(url, server, proxy, proxy_use).await?;
    if !manager
        .initialize_from_store()
        .await
        .map_err(|e| describe(&e))?
    {
        return Err(sign_in_required(label));
    }
    // rmcp restores only the client ID. A client with a secret needs it
    // back, or its refresh is refused and the user is asked to sign in again
    // after every restart.
    if let Some(client) = load_client(server).await? {
        if let Some(secret) = secret_of(&client) {
            manager
                .configure_client(
                    OAuthClientConfig::new(
                        client.client_id,
                        format!("http://127.0.0.1{CALLBACK_PATH}"),
                    )
                    .with_client_secret(secret),
                )
                .map_err(|e| describe(&e))?;
        }
    }
    Ok(manager)
}

/// The refusal the frontend turns into a Sign in button.
pub fn sign_in_required(label: &str) -> String {
    format!("{SIGN_IN_REQUIRED}{label} needs you to sign in.")
}

/// What `config`'s sign-in asks for: the scopes chosen when it was added,
/// else the reading `scopes` of the catalog entry it was added from. Empty
/// for a server added by URL, or from an entry that names none, and rmcp
/// then asks for what the server lists.
pub fn catalog_scopes(config: &super::server_config::McpServerConfig) -> Vec<String> {
    match &config.oauth_scopes {
        Some(chosen) if !chosen.is_empty() => chosen.clone(),
        _ => entry_sign_in(config).scopes,
    }
}

/// Whether `config`'s catalog entry says to connect only once signed in.
pub fn sign_in_first(config: &super::server_config::McpServerConfig) -> bool {
    entry_sign_in(config).first
}

/// What a remote catalog entry says about signing in to it.
#[derive(Debug, Default, PartialEq, Eq)]
struct EntrySignIn {
    scopes: Vec<String>,
    first: bool,
}

fn entry_sign_in(config: &super::server_config::McpServerConfig) -> EntrySignIn {
    let super::server_config::McpServerSource::Remote {
        entry_id: Some(id), ..
    } = &config.source
    else {
        return EntrySignIn::default();
    };
    match super::catalog::load() {
        Ok(catalog) => sign_in_of(&catalog, id),
        Err(_) => EntrySignIn::default(),
    }
}

/// What catalog entry `id` says about signing in, if it is a remote one.
fn sign_in_of(catalog: &super::catalog::Catalog, id: &str) -> EntrySignIn {
    match catalog.entry(id).map(|e| &e.acquisition) {
        Some(super::catalog::Acquisition::Remote {
            scopes,
            sign_in_first,
            ..
        }) => EntrySignIn {
            scopes: scopes.clone().unwrap_or_default(),
            first: sign_in_first.unwrap_or(false),
        },
        _ => EntrySignIn::default(),
    }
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
    server: Whose<'_>,
    url: &str,
    label: &str,
    scopes: &[String],
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> Result<(), String> {
    let server_id = server.id;
    let manager = manager(url, server, proxy, proxy_use).await?;
    let begun = begin(manager, server, url, label, scopes, Back::Loopback).await?;
    let (session, authorization_url) = (begun.session, begun.authorization_url);
    let listener = begun.listener.ok_or("No port to listen on.")?;

    let (stop, stopped) = oneshot::channel();
    cancel(server_id);
    let attempt = NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed);
    pending()
        .lock_or_recover()
        .insert(server_id.to_string(), (attempt, stop));

    let outcome = async {
        crate::links::open_in_browser(&authorization_url)?;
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
/// authorization server, and settle which client signs in. Returns the
/// session holding the consent URL, and the listener the browser will come
/// back to.
///
/// The client is, in the MCP spec's order: the user's own app when they
/// entered one, on its fixed port; else Haruspex's own app for this
/// authorization server when the build has one ([`built_in_client`], GitHub),
/// asking only for its scopes; else Haruspex's client ID metadata
/// document ([`CLIENT_METADATA_URL`]) when the server fetches those; else a
/// registration for this sign-in's port, keeping whatever the service
/// issues, secret included (rmcp would register too, but forgets the
/// secret, which leaves a service like Supabase unable to refresh after a
/// restart). A service with none of them gets a message that names the fix.
async fn begin(
    mut manager: AuthorizationManager,
    server: Whose<'_>,
    url: &str,
    label: &str,
    scopes: &[String],
    back: Back,
) -> Result<Begun, String> {
    let server_id = server.id;
    let own = load_client(server)
        .await?
        .filter(|c| c.source == ClientSource::User);
    let fixed_port = own.as_ref().and_then(|c| c.port);
    let (listener, port) = match (&back, fixed_port) {
        (Back::Loopback, Some(port)) => (Some(bind_fixed(port, label).await?), port),
        (Back::Loopback, None) => {
            let (l, p) = bind_preferred(server_id, label).await?;
            (Some(l), p)
        }
        // Nothing to bind: the browser that asked isn't on this computer.
        (Back::Origin(_), port) => (None, port.unwrap_or_else(|| preferred_port(server_id))),
    };
    let loopback_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");
    let origin_uri = match &back {
        Back::Origin(uri) => Some(uri.clone()),
        Back::Loopback => None,
    };

    let resolution = resolve_metadata(&manager, server, url).await?;
    // rmcp falls back to guessing endpoints from the URL. A server that
    // publishes no metadata is not one to send a user's browser to.
    if !resolution.source.is_discovered() {
        return Err(format!(
            "{label} does not offer a sign-in Haruspex can use."
        ));
    }
    let can_register = resolution.metadata.registration_endpoint.is_some();
    let takes_document = supports_client_metadata_document(&resolution.metadata.additional_fields);
    let built_in = built_in_client(resolution.metadata.issuer.as_deref());
    let authorization_endpoint = resolution.metadata.authorization_endpoint.clone();
    manager.set_metadata(resolution.metadata);

    let scopes: Vec<String> = match (&own, built_in) {
        (None, Some(app)) => app.scopes.iter().map(|s| s.to_string()).collect(),
        _ => scopes.to_vec(),
    };
    let mut redirect_uri = loopback_uri.clone();
    let client = match (own, built_in) {
        (Some(client), _) => client,
        (None, Some(app)) => {
            let client = ClientIdentity {
                client_id: app.client_id.to_string(),
                client_secret: None,
                port: None,
                source: ClientSource::BuiltIn,
            };
            save_client(server, &client).await?;
            client
        }
        // A browser elsewhere: register its own address when the service
        // lets apps register, ahead of the document, which only lists the
        // loopback redirect.
        (None, None) if can_register && origin_uri.is_some() => {
            let uri = origin_uri.clone().unwrap_or_default();
            let config = manager
                .register_client(CLIENT_NAME, &uri, &[])
                .await
                .map_err(|e| describe(&e))?;
            let client = ClientIdentity {
                client_id: config.client_id,
                client_secret: config.client_secret,
                port: None,
                source: ClientSource::Registered,
            };
            save_client(server, &client).await?;
            redirect_uri = uri;
            client
        }
        (None, None) if takes_document => {
            // A client this server registered for an earlier sign-in would
            // be put back over the document's ID on the next restart.
            delete_client(server).await?;
            // Not stored: the document's ID needs no secret to restore.
            ClientIdentity {
                client_id: CLIENT_METADATA_URL.to_string(),
                client_secret: None,
                port: None,
                source: ClientSource::Registered,
            }
        }
        (None, None) if can_register => {
            let config = manager
                .register_client(CLIENT_NAME, &redirect_uri, &[])
                .await
                .map_err(|e| describe(&e))?;
            let client = ClientIdentity {
                client_id: config.client_id,
                client_secret: config.client_secret,
                port: None,
                source: ClientSource::Registered,
            };
            save_client(server, &client).await?;
            client
        }
        (None, None) => return Err(needs_own_app(label)),
    };

    let secret = secret_of(&client);
    let mut request = AuthorizationRequest::new(&redirect_uri)
        .with_client_name(CLIENT_NAME)
        .with_preregistered_client(client.client_id);
    if let Some(secret) = secret {
        request = request.with_client_secret(secret);
    }
    if !scopes.is_empty() {
        request = request.with_scopes(scopes);
    }
    let session = AuthorizationSession::new(manager, request)
        .await
        .map_err(|(_, e)| describe(&e))?;
    // The browser lands on a loopback page it can't load, and the user
    // pastes that address back.
    let paste = origin_uri.is_some_and(|o| o != redirect_uri);
    let authorization_url =
        with_offline_access(session.get_authorization_url(), &authorization_endpoint);
    Ok(Begun {
        session,
        authorization_url,
        listener,
        paste,
    })
}

/// What [`begin`] settles: the session, the consent page to open, the
/// listener the browser comes back to on this computer, and whether a
/// browser elsewhere must paste back the address it ends on.
struct Begun {
    session: AuthorizationSession,
    authorization_url: String,
    listener: Option<TcpListener>,
    paste: bool,
}

/// Google's consent page, made to give a refresh token. Google gives one
/// only to a sign-in that asks with `access_type=offline`, and after the
/// first consent only with `prompt=consent` as well. It lists no
/// `offline_access` scope, so rmcp never asks for one, and without these a
/// Workspace server's sign-in lasts an hour (#1605). Any other
/// authorization server's page is left as it is.
fn with_offline_access(authorization_url: &str, authorization_endpoint: &str) -> String {
    let is_google = reqwest::Url::parse(authorization_endpoint)
        .is_ok_and(|e| e.host_str() == Some("accounts.google.com"));
    let Ok(mut url) = reqwest::Url::parse(authorization_url) else {
        return authorization_url.to_string();
    };
    if !is_google {
        return authorization_url.to_string();
    }
    let has = |key: &str| url.query_pairs().any(|(k, _)| k == key);
    let missing: Vec<(&str, &str)> = [("access_type", "offline"), ("prompt", "consent")]
        .into_iter()
        .filter(|(k, _)| !has(k))
        .collect();
    url.query_pairs_mut().extend_pairs(missing);
    url.into()
}

/// Where a sign-in's answer comes back.
enum Back {
    /// This computer's browser, to a loopback port bound here.
    Loopback,
    /// A browser elsewhere, to this redirect URI on the owner API
    /// ([`crate::oauth_redirect`]).
    Origin(String),
}

/// A sign-in a browser elsewhere started: the consent page for it to open,
/// and whether it must paste back the address it ends on.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserSignIn {
    pub authorization_url: String,
    pub paste: bool,
}

/// How each browser sign-in ended, by server id, until its browser asks.
type Outcomes = Mutex<HashMap<String, (u64, oneshot::Receiver<Result<(), String>>)>>;

fn outcomes() -> &'static Outcomes {
    static OUTCOMES: OnceLock<Outcomes> = OnceLock::new();
    OUTCOMES.get_or_init(Default::default)
}

/// Start a sign-in for a browser on another device, whose page is at
/// `origin`. Returns the consent page for that browser to open; the answer
/// comes back to the owner API's callback (or as a pasted address), and
/// [`wait_from_browser`] says how it ended. A second start for the same
/// server ends the first, as in [`sign_in`].
pub async fn start_from_browser(
    server: Whose<'_>,
    url: &str,
    label: &str,
    scopes: &[String],
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
    origin: &str,
) -> Result<BrowserSignIn, String> {
    let server_id = server.id;
    let redirect = crate::oauth_redirect::redirect_uri(origin)?;
    let manager = manager(url, server, proxy, proxy_use).await?;
    let Begun {
        session,
        authorization_url,
        paste,
        ..
    } = begin(manager, server, url, label, scopes, Back::Origin(redirect)).await?;
    let answer =
        crate::oauth_redirect::expect(&crate::oauth_redirect::state_of(&authorization_url)?);

    let (stop, stopped) = oneshot::channel();
    cancel(server_id);
    let attempt = NEXT_ATTEMPT.fetch_add(1, Ordering::Relaxed);
    pending()
        .lock_or_recover()
        .insert(server_id.to_string(), (attempt, stop));
    let (done, outcome) = oneshot::channel();
    outcomes()
        .lock_or_recover()
        .insert(server_id.to_string(), (attempt, outcome));

    let (id, label) = (server_id.to_string(), label.to_string());
    tokio::spawn(async move {
        let result = async {
            let redirect = tokio::select! {
                got = tokio::time::timeout(BROWSER_CONSENT_TIMEOUT, answer) => match got {
                    Ok(Ok(r)) => r,
                    Ok(Err(_)) => return Err("Sign-in was cancelled.".to_string()),
                    Err(_) => return Err("Sign-in timed out. Try again.".to_string()),
                },
                _ = stopped => return Err("Sign-in was cancelled.".to_string()),
            };
            let params = match redirect {
                Redirect::Answer(params) => params,
                Redirect::Denied => return Err("Sign-in was cancelled.".into()),
                Redirect::Failed(e) => return Err(format!("{label} refused the sign-in: {e}")),
            };
            let code = params.get("code").map(String::as_str).unwrap_or_default();
            let state = params.get("state").map(String::as_str).unwrap_or_default();
            session
                .handle_callback_with_issuer(code, state, params.get("iss").map(String::as_str))
                .await
                .map(|_| ())
                .map_err(|e| describe(&e))
        }
        .await;
        finish_attempt(&id, attempt);
        let _ = done.send(result);
    });
    Ok(BrowserSignIn {
        authorization_url,
        paste,
    })
}

/// How the browser sign-in for `server_id` ended, once it has.
pub async fn wait_from_browser(server_id: &str) -> Result<(), String> {
    let outcome = outcomes().lock_or_recover().remove(server_id);
    match outcome {
        Some((_, rx)) => rx
            .await
            .unwrap_or_else(|_| Err("Sign-in was cancelled.".to_string())),
        None => Err("No sign-in is waiting for this server.".into()),
    }
}

/// Haruspex's client ID metadata document, served from the website
/// (`site/oauth/client.json`). A server that supports these fetches it to
/// learn who Haruspex is, so its URL is the client ID. Preferred over
/// registering: one identity instead of a new "Haruspex" in the service's
/// settings at every sign-in, and no fixed port (Suno pins a registered
/// client to one, but takes any port with the document). Probed on #1452:
/// Suno, Notion, Linear, Sentry, Hugging Face, Canva, Neon, Todoist and
/// Granola take it with any loopback port and refuse a document that does
/// not exist.
pub const CLIENT_METADATA_URL: &str = "https://haruspex.spronglehump.com/oauth/client.json";

/// Whether the authorization server says it fetches client ID metadata
/// documents.
fn supports_client_metadata_document(fields: &HashMap<String, serde_json::Value>) -> bool {
    fields
        .get("client_id_metadata_document_supported")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// The message for a service that lets no app register itself (Asana,
/// HubSpot, Box): the user registers Haruspex there and enters its ID.
pub fn needs_own_app(label: &str) -> String {
    format!(
        "{label} doesn't let apps register themselves. Register Haruspex with it, then enter \
         the app's details under Your own app."
    )
}

/// The loopback port a server's sign-ins use, from its id: the same every
/// time, in the dynamic range (49152–65535). Notion lists a client per
/// redirect port and turns them all back on at each sign-in, so a new
/// random port per sign-in grew its list by one each time (#1452).
/// FNV-1a rather than `DefaultHasher`, which may change between Rust
/// releases and so move every server's port.
fn preferred_port(server_id: &str) -> u16 {
    let hash = server_id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    49152 + (hash % 16384) as u16
}

/// A listener on the server's own port, or any free one when something
/// else holds it: a sign-in that works beats a tidy list.
async fn bind_preferred(server_id: &str, label: &str) -> Result<(TcpListener, u16), String> {
    let port = preferred_port(server_id);
    match TcpListener::bind(("127.0.0.1", port)).await {
        Ok(listener) => Ok((listener, port)),
        Err(_) => loopback::bind(label).await,
    }
}

/// A listener on the port the user's own app was registered with.
async fn bind_fixed(port: u16, label: &str) -> Result<TcpListener, String> {
    TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| {
        format!(
            "Could not listen for {label}'s answer on port {port}, the port your app is \
             registered with: {e}. Close whatever is using it, or register a different port."
        )
    })
}

/// End a server's sign-in: ask the service to revoke Haruspex's tokens, then
/// forget them here. Returns whether the revocation took: the service
/// accepted it, and the old refresh token no longer refreshes
/// ([`still_refreshes`]).
///
/// The local copy goes whatever the service says. Revoking is best effort:
/// a service that publishes no revocation endpoint, or cannot be reached,
/// leaves Haruspex listed in its own settings until the user removes it
/// there. Removing it from a service's web page is not always enough on its
/// own; Notion's kept the grant working in the #1452 tests.
pub async fn sign_out(
    server: Whose<'_>,
    url: &str,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> Result<bool, String> {
    let server_id = server.id;
    cancel(server_id);
    let store = SecretCredentialStore::new(server)?;
    let client = load_client(server).await.ok().flatten();
    let secret = client.as_ref().and_then(secret_of);
    let revoked = match store.load().await {
        Ok(Some(stored)) => {
            revoke(url, server, &stored, secret.as_deref(), proxy, proxy_use).await
                && !still_refreshes(url, server, &stored, secret.as_deref(), proxy, proxy_use).await
        }
        _ => false,
    };
    store.clear().await.map_err(|e| describe(&e))?;
    // A client Haruspex registered was for this sign-in's port only, and
    // its own app is picked again at the next sign-in; the user's own app
    // is theirs to keep.
    if client.is_some_and(|c| c.source != ClientSource::User) {
        delete_client(server).await?;
    }
    Ok(revoked)
}

/// Whether a refresh token the service just said it revoked still works.
///
/// Suno's revocation endpoint answers OK and then keeps refreshing the token
/// (#1452), so an OK alone isn't proof. One refresh, through a store in
/// memory so nothing it hands back is kept, settles it. When the service does
/// refresh, the new tokens are revoked in turn, best effort, so the check
/// leaves no more access behind than it found. `false` when there is no
/// refresh token to try, or the refresh fails for any reason.
async fn still_refreshes(
    url: &str,
    server: Whose<'_>,
    stored: &StoredCredentials,
    client_secret: Option<&str>,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> bool {
    let has_refresh = serde_json::to_value(&stored.token_response)
        .ok()
        .is_some_and(|v| v.get("refresh_token").is_some());
    if !has_refresh {
        return false;
    }
    let Ok(mut manager) = manager(url, server, proxy, proxy_use).await else {
        return false;
    };
    let memory = InMemoryCredentialStore::new();
    if memory.save(stored.clone()).await.is_err() {
        return false;
    }
    manager.set_credential_store(memory.clone());
    if !manager.initialize_from_store().await.unwrap_or(false) {
        return false;
    }
    if let Some(secret) = client_secret {
        let config = OAuthClientConfig::new(
            stored.client_id.clone(),
            format!("http://127.0.0.1{CALLBACK_PATH}"),
        )
        .with_client_secret(secret);
        if manager.configure_client(config).is_err() {
            return false;
        }
    }
    if manager.refresh_token().await.is_err() {
        return false;
    }
    log::warn!(
        "mcp: {} still refreshed a sign-in it said it revoked",
        crate::text_util::url_for_log(url)
    );
    if let Ok(Some(fresh)) = memory.load().await {
        let _ = revoke(url, server, &fresh, client_secret, proxy, proxy_use).await;
    }
    true
}

/// RFC 7009 revocation of a sign-in's tokens, refresh token first, since
/// revoking it ends the whole grant on most servers. `true` when the server
/// published an endpoint and accepted the refresh token's revocation (or,
/// with none, the access token's).
async fn revoke(
    url: &str,
    server: Whose<'_>,
    stored: &StoredCredentials,
    client_secret: Option<&str>,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> bool {
    let Ok(manager) = manager(url, server, proxy, proxy_use).await else {
        return false;
    };
    let Ok(resolution) = resolve_metadata(&manager, server, url).await else {
        return false;
    };
    if !resolution.source.is_discovered() {
        return false;
    }
    let Some(endpoint) = revocation_endpoint(&resolution.metadata.additional_fields) else {
        return false;
    };
    let Ok(client) = oauth_http(proxy, proxy_use, server) else {
        return false;
    };
    let tokens = serde_json::to_value(&stored.token_response).unwrap_or_default();
    let mut revoked = false;
    for hint in ["refresh_token", "access_token"] {
        let Some(token) = tokens.get(hint).and_then(|v| v.as_str()) else {
            continue;
        };
        // In a block: the serializer is not `Send`, and must not live across
        // the request below.
        let body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("token", token)
                .append_pair("token_type_hint", hint)
                .append_pair("client_id", &stored.client_id);
            // A confidential client authenticates the revocation as it does a
            // refresh (client_secret_post, which every such server here takes).
            if let Some(secret) = client_secret {
                form.append_pair("client_secret", secret);
            }
            form.finish()
        };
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
/// an https URL, or on this computer, as App Toolchest's is. Any other
/// plain-http one would send tokens in the clear.
fn revocation_endpoint(fields: &HashMap<String, serde_json::Value>) -> Option<String> {
    let endpoint = fields.get("revocation_endpoint")?.as_str()?;
    let parsed = url::Url::parse(endpoint).ok()?;
    let on_this_computer = parsed.scheme() == "http"
        && parsed
            .host_str()
            .is_some_and(crate::net_util::is_loopback_host);
    (parsed.scheme() == "https" || on_this_computer).then(|| endpoint.to_string())
}

/// Whether a refused connection would work after a sign-in.
///
/// Whether a token that could not be had means the user must sign in again.
/// rmcp says so for no refresh token and for a standard `invalid_grant`. A
/// refresh the server answered with something that isn't a token means the
/// same: GitHub answers a stale refresh token `200` with a
/// `bad_refresh_token` body, which oauth2 reports as a parse failure and rmcp
/// as worth retrying, so the row showed that error with Sign out beside it.
/// A refresh that never reached the server (oauth2's "Request failed") stays
/// an error: signing in again would not help.
fn refresh_lapsed(e: &AuthError) -> bool {
    match e {
        AuthError::AuthorizationRequired => true,
        AuthError::TokenRefreshFailed(detail) => detail.contains("Failed to parse server response"),
        _ => false,
    }
}

/// Asked only after a connection failed, so the cost is one more request on a
/// path that is already an error. Signed in, a sign-in that rmcp can no
/// longer refresh is the answer. Otherwise the server is asked directly: an
/// `initialize` carrying the current token, or none, answered `401` with a
/// `Bearer` challenge, is the spec's way of saying "sign in".
pub async fn needs_sign_in(
    url: &str,
    server: Whose<'_>,
    signed_in: bool,
    proxy: Option<&ProxyConfig>,
    proxy_use: ProxyUse,
) -> bool {
    if public_url(server, url).is_err() {
        return false;
    }
    let token = match signed_in {
        true => {
            let Ok(manager) = manager(url, server, proxy, proxy_use).await else {
                return false;
            };
            match manager.get_access_token().await {
                Ok(token) => Some(token),
                Err(e) => return refresh_lapsed(&e),
            }
        }
        false => None,
    };
    let Ok(client) = oauth_http(proxy, proxy_use, server) else {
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
    fn google_s_consent_page_asks_for_a_refresh_token() {
        let google = "https://accounts.google.com/o/oauth2/v2/auth";
        let url = with_offline_access(&format!("{google}?client_id=c&scope=a+b&state=s"), google);
        let pairs: HashMap<String, String> = reqwest::Url::parse(&url)
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
        assert_eq!(pairs["access_type"], "offline");
        assert_eq!(pairs["prompt"], "consent");
        // What rmcp put there is kept as it was.
        assert_eq!(pairs["scope"], "a b");
        assert_eq!(pairs["state"], "s");
    }

    #[test]
    fn google_s_own_choices_are_not_doubled() {
        let google = "https://accounts.google.com/o/oauth2/v2/auth";
        let url = with_offline_access(&format!("{google}?prompt=select_account"), google);
        let parsed = reqwest::Url::parse(&url).unwrap();
        let prompts: Vec<_> = parsed
            .query_pairs()
            .filter(|(k, _)| k == "prompt")
            .collect();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].1, "select_account");
        assert!(parsed
            .query_pairs()
            .any(|(k, v)| k == "access_type" && v == "offline"));
    }

    #[test]
    fn other_consent_pages_are_left_alone() {
        let page = "https://mcp.notion.com/authorize?client_id=c&state=s";
        assert_eq!(
            with_offline_access(page, "https://mcp.notion.com/authorize"),
            page
        );
        // A page that only claims Google in its path or query is not Google's.
        let page = "https://evil.test/accounts.google.com?state=s";
        assert_eq!(with_offline_access(page, page), page);
    }

    #[test]
    fn a_sign_in_follows_what_its_catalog_entry_says() {
        let catalog = super::super::catalog::parse(
            r#"{"entries":[
                {"id":"g","name":"G","description":"d","homepage":"https://g.test","icon":"table",
                 "acquisition":{"kind":"remote","url":"https://g.test/mcp",
                    "scopes":["https://www.googleapis.com/auth/drive.readonly"],
                    "signInFirst":true},
                 "defaultTools":["search_files"]},
                {"id":"n","name":"N","description":"d","homepage":"https://n.test","icon":"table",
                 "acquisition":{"kind":"remote","url":"https://n.test/mcp"},
                 "defaultTools":["search"]}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            sign_in_of(&catalog, "g"),
            EntrySignIn {
                scopes: vec!["https://www.googleapis.com/auth/drive.readonly".into()],
                first: true
            }
        );
        assert_eq!(sign_in_of(&catalog, "n"), EntrySignIn::default());
        assert_eq!(sign_in_of(&catalog, "gone"), EntrySignIn::default());
    }

    #[test]
    fn a_suite_s_servers_share_one_sign_in_and_their_chosen_scopes() {
        let config: super::super::server_config::McpServerConfig =
            serde_json::from_value(serde_json::json!({
                "id": "drive-1", "label": "Google Drive", "enabled": true,
                "source": {"kind": "remote", "url": "https://drivemcp.googleapis.com/mcp/v1",
                           "entryId": "google-drive"},
                "signInGroup": "google-1",
                "oauthScopes": ["https://www.googleapis.com/auth/drive"]
            }))
            .unwrap();
        assert_eq!(Whose::of(&config).id, "google-1");
        assert_eq!(
            Whose::of(&config).key(OAUTH_KEY).unwrap(),
            Whose::instance("google-1").key(OAUTH_KEY).unwrap()
        );
        // What was chosen at adding wins over the entry's reading scopes.
        assert_eq!(
            catalog_scopes(&config),
            ["https://www.googleapis.com/auth/drive"]
        );
        assert!(sign_in_first(&config));

        let mut alone = config.clone();
        alone.sign_in_group = None;
        alone.oauth_scopes = None;
        assert_eq!(Whose::of(&alone).id, "drive-1");
        assert_eq!(
            catalog_scopes(&alone),
            ["https://www.googleapis.com/auth/drive.readonly"]
        );
    }

    #[test]
    fn a_server_added_by_url_names_no_scopes() {
        let config: super::super::server_config::McpServerConfig =
            serde_json::from_value(serde_json::json!({
                "id": "x", "label": "X", "enabled": true,
                "source": {"kind": "remote", "url": "https://x.test/mcp"}
            }))
            .unwrap();
        assert!(catalog_scopes(&config).is_empty());
        assert!(!sign_in_first(&config));
    }

    #[test]
    fn the_refusal_carries_the_marker_the_frontend_reads() {
        let e = sign_in_required("Suno");
        assert!(e.starts_with(SIGN_IN_REQUIRED), "{e}");
        assert!(e.ends_with("Suno needs you to sign in."), "{e}");
    }

    #[tokio::test]
    async fn tokens_round_trip_through_the_secret_store() {
        let store = SecretCredentialStore::new(Whose::instance("oauth-test-round-trip")).unwrap();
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
        assert_eq!(
            revocation_endpoint(&fields("http://localhost:8080/revoke")).as_deref(),
            Some("http://localhost:8080/revoke")
        );
        assert_eq!(revocation_endpoint(&fields("not a url")), None);
        assert_eq!(revocation_endpoint(&HashMap::new()), None);
    }

    fn registered(secret: Option<&str>) -> ClientIdentity {
        ClientIdentity {
            client_id: "dcr-1".into(),
            client_secret: secret.map(str::to_string),
            port: None,
            source: ClientSource::Registered,
        }
    }

    #[test]
    fn the_user_s_own_app_needs_an_id_and_a_usable_port() {
        let app = own_app(None, "  abc  ", Some(" s3cret "), 8765).unwrap();
        assert_eq!(app.client_id, "abc");
        assert_eq!(app.client_secret.as_deref(), Some("s3cret"));
        assert_eq!(app.port, Some(8765));
        assert_eq!(app.source, ClientSource::User);
        assert!(own_app(None, " ", None, 8765)
            .unwrap_err()
            .contains("client ID"));
        assert!(own_app(None, "abc", None, 80).unwrap_err().contains("1024"));
    }

    #[test]
    fn a_blank_secret_keeps_the_user_s_but_never_a_registered_one() {
        let mine = own_app(None, "abc", Some("kept"), 8765).unwrap();
        let again = own_app(Some(mine), "abc", Some(""), 9000).unwrap();
        assert_eq!(again.client_secret.as_deref(), Some("kept"));
        assert_eq!(again.port, Some(9000));

        let switched = own_app(Some(registered(Some("theirs"))), "abc", None, 8765).unwrap();
        assert_eq!(switched.client_secret, None);
    }

    #[test]
    fn a_client_s_debug_hides_its_secret() {
        let shown = format!("{:?}", registered(Some("sb_secret_value")));
        assert!(!shown.contains("sb_secret_value"), "{shown}");
        assert!(shown.contains("dcr-1"), "{shown}");
    }

    #[test]
    fn a_client_round_trips_as_stored() {
        let client = registered(Some("x"));
        let json = serde_json::to_string(&client).unwrap();
        assert!(json.contains(r#""source":"registered""#), "{json}");
        assert_eq!(
            serde_json::from_str::<ClientIdentity>(&json).unwrap(),
            client
        );
    }

    /// The client ID metadata document the website serves. A server that
    /// supports them fetches it by its URL, which is also the client ID, so a
    /// document that names another URL, or a confidential client, is refused.
    #[test]
    fn the_client_metadata_document_names_itself_and_a_public_native_client() {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../../../../../site/oauth/client.json")).unwrap();
        assert_eq!(doc["client_id"], CLIENT_METADATA_URL);
        assert_eq!(doc["client_name"], CLIENT_NAME);
        assert_eq!(doc["token_endpoint_auth_method"], "none");
        assert_eq!(doc["application_type"], "native");
        // RFC 8252: a loopback redirect is registered without a port, and
        // the port of each sign-in may vary.
        assert_eq!(
            doc["redirect_uris"],
            serde_json::json!([format!("http://127.0.0.1{CALLBACK_PATH}")])
        );
        assert_eq!(
            doc["grant_types"],
            serde_json::json!(["authorization_code", "refresh_token"])
        );
    }

    #[test]
    fn only_an_explicit_true_means_a_server_takes_the_document() {
        let fields = |v: serde_json::Value| {
            HashMap::from([("client_id_metadata_document_supported".to_string(), v)])
        };
        assert!(supports_client_metadata_document(&fields(
            serde_json::json!(true)
        )));
        assert!(!supports_client_metadata_document(&fields(
            serde_json::json!(false)
        )));
        assert!(!supports_client_metadata_document(&fields(
            serde_json::json!("true")
        )));
        assert!(!supports_client_metadata_document(&HashMap::new()));
    }

    #[test]
    fn a_built_in_app_is_picked_by_issuer_and_asks_only_for_its_scopes() {
        assert!(built_in_client(None).is_none());
        assert!(built_in_client(Some("https://auth.example.test")).is_none());
        // Compiled in only when this checkout has github-oauth.json.
        let github = built_in_client(Some("https://github.com/login/oauth/"));
        assert_eq!(
            github.is_some(),
            option_env!("HARUSPEX_GITHUB_CLIENT_ID").is_some()
        );
        if let Some(app) = github {
            assert_eq!(app.scopes, ["repo", "read:org", "read:user"]);
        }
    }

    #[test]
    fn a_built_in_client_s_secret_comes_from_the_build_not_the_store() {
        let stored = ClientIdentity {
            client_id: "not-one-of-ours".into(),
            client_secret: Some("stale".into()),
            port: None,
            source: ClientSource::BuiltIn,
        };
        assert_eq!(secret_of(&stored), None);
        let user = ClientIdentity {
            source: ClientSource::User,
            ..stored
        };
        assert_eq!(secret_of(&user).as_deref(), Some("stale"));
    }

    #[test]
    fn a_server_signs_in_on_the_same_port_every_time() {
        let a = preferred_port("8c8a4f0e-0d7b-4c1e-9f3a-111111111111");
        assert_eq!(a, preferred_port("8c8a4f0e-0d7b-4c1e-9f3a-111111111111"));
        assert!((49152..=65535).contains(&a));
        // Pinned, so a change to the hash can't silently move every
        // server's port (and its entry in a service's client list).
        assert_eq!(preferred_port("notion"), 56164);
        let ports: std::collections::BTreeSet<u16> = (0..50)
            .map(|i| preferred_port(&format!("server-{i}")))
            .collect();
        assert!(ports.len() > 45, "{} distinct of 50", ports.len());
    }

    #[tokio::test]
    async fn a_busy_preferred_port_falls_back_to_any_free_one() {
        let id = "busy-port-test";
        let held = TcpListener::bind(("127.0.0.1", preferred_port(id))).await;
        let (_listener, port) = bind_preferred(id, "Test").await.unwrap();
        if held.is_ok() {
            assert_ne!(port, preferred_port(id));
        }
    }

    /// A loopback authorization server for `still_refreshes`: it publishes
    /// metadata and answers a refresh with new tokens or `invalid_grant`.
    /// Returns the MCP URL. It publishes no revocation endpoint.
    async fn fake_auth_server(refreshes: bool) -> String {
        use axum::routing::{get, post};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (prm_base, as_base) = (base.clone(), base.clone());
        let app = axum::Router::new()
            .route(
                "/.well-known/oauth-protected-resource/mcp",
                get(move || {
                    let b = prm_base.clone();
                    async move {
                        axum::Json(serde_json::json!({
                            "resource": format!("{b}/mcp"),
                            "authorization_servers": [b]
                        }))
                    }
                }),
            )
            .route(
                "/.well-known/oauth-authorization-server",
                get(move || {
                    let b = as_base.clone();
                    async move {
                        axum::Json(serde_json::json!({
                            "issuer": b,
                            "authorization_endpoint": format!("{b}/authorize"),
                            "token_endpoint": format!("{b}/token"),
                            "code_challenge_methods_supported": ["S256"]
                        }))
                    }
                }),
            )
            .route(
                "/token",
                post(move || async move {
                    if refreshes {
                        Ok(axum::Json(serde_json::json!({
                            "access_token": "a2", "token_type": "bearer",
                            "refresh_token": "r2", "expires_in": 3600
                        })))
                    } else {
                        Err((
                            axum::http::StatusCode::BAD_REQUEST,
                            axum::Json(serde_json::json!({"error": "invalid_grant"})),
                        ))
                    }
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("{base}/mcp")
    }

    fn old_tokens() -> StoredCredentials {
        let token: rmcp::transport::auth::OAuthTokenResponse =
            serde_json::from_value(serde_json::json!({
                "access_token": "a1", "token_type": "bearer",
                "refresh_token": "r1", "expires_in": 3600
            }))
            .unwrap();
        StoredCredentials::new("client-1".into(), Some(token), Vec::new(), None)
    }

    #[tokio::test]
    async fn a_refused_old_token_means_the_revocation_took() {
        let url = fake_auth_server(false).await;
        assert!(
            !still_refreshes(
                &url,
                Whose::instance("srv"),
                &old_tokens(),
                None,
                None,
                ProxyUse::Auto
            )
            .await
        );
    }

    #[tokio::test]
    async fn a_service_that_still_refreshes_did_not_revoke() {
        let url = fake_auth_server(true).await;
        assert!(
            still_refreshes(
                &url,
                Whose::instance("srv"),
                &old_tokens(),
                None,
                None,
                ProxyUse::Auto
            )
            .await
        );
    }

    #[tokio::test]
    async fn without_a_refresh_token_there_is_nothing_to_try() {
        let url = fake_auth_server(true).await;
        let mut stored = old_tokens();
        stored.token_response = None;
        assert!(
            !still_refreshes(
                &url,
                Whose::instance("srv"),
                &stored,
                None,
                None,
                ProxyUse::Auto
            )
            .await
        );
    }

    #[test]
    fn tokens_are_kept_under_the_server_s_own_key() {
        assert_eq!(
            SecretCredentialStore::new(Whose::instance("abc"))
                .unwrap()
                .key,
            "mcp:abc:oauth"
        );
        assert_eq!(
            client_key(Whose::instance("abc")).unwrap(),
            "mcp:abc:oauthClient"
        );
    }

    /// A server user's own server signs in under their prefix, and only at
    /// public addresses.
    #[tokio::test]
    async fn an_own_servers_sign_in_is_theirs_and_public() {
        let bob = "00000000-0000-4000-8000-0000000000b0";
        let own = Whose {
            id: "bobs",
            owner: Some(bob),
            ca: None,
        };
        assert_eq!(
            SecretCredentialStore::new(own).unwrap().key,
            format!("u:{bob}:mcp:bobs:oauth")
        );
        assert_eq!(
            client_key(own).unwrap(),
            format!("u:{bob}:mcp:bobs:oauthClient")
        );
        assert!(client_key(Whose {
            id: "bobs",
            owner: Some("not a user"),
            ca: None,
        })
        .is_err());

        for url in [
            "http://127.0.0.1:9/mcp",
            "http://192.168.1.2/mcp",
            "http://localhost/mcp",
        ] {
            assert!(public_url(own, url).is_err(), "{url}");
            assert!(public_url(Whose::instance("x"), url).is_ok(), "{url}");
            assert!(
                manager(url, own, None, ProxyUse::Auto).await.is_err(),
                "{url}"
            );
            assert!(
                !needs_sign_in(url, own, false, None, ProxyUse::Auto).await,
                "{url}"
            );
        }
        assert!(public_url(own, "https://mcp.example.com/mcp").is_ok());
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
        assert!(needs_sign_in(URL, Whose::instance("srv"), false, None, ProxyUse::Auto).await);

        let manager = manager(URL, Whose::instance("live-linear"), None, ProxyUse::Auto)
            .await
            .unwrap();
        let id = format!("live-linear-{}", uuid::Uuid::new_v4());
        let begun = begin(
            manager,
            Whose::instance(&id),
            URL,
            "Linear",
            &[],
            Back::Loopback,
        )
        .await;
        let kept = load_client(Whose::instance(&id)).await;
        delete_client(Whose::instance(&id)).await.unwrap();
        let Begun {
            session,
            listener,
            paste,
            ..
        } = begun.unwrap();
        let listener = listener.unwrap();
        assert!(!paste);
        // Linear fetches client ID metadata documents, so nothing is
        // registered and nothing kept.
        assert!(kept.unwrap().is_none());

        let port = listener.local_addr().unwrap().port();
        let consent = url::Url::parse(session.get_authorization_url()).unwrap();
        let params: HashMap<_, _> = consent.query_pairs().into_owned().collect();
        assert_eq!(
            params["redirect_uri"],
            format!("http://127.0.0.1:{port}/callback")
        );
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["response_type"], "code");
        assert_eq!(params["client_id"], CLIENT_METADATA_URL);
        assert!(params.contains_key("state"));
    }

    /// For a browser on another device, Linear (which takes both a document
    /// and a registration) gets a registration for that browser's HTTPS
    /// address on a private network, and the consent URL comes back to it:
    /// no loopback, nothing to paste. Registers one throwaway client.
    /// `cargo test oauth::tests::live -- --ignored`.
    #[tokio::test]
    #[ignore = "reaches mcp.linear.app"]
    async fn live_linear_registers_a_browsers_own_address() {
        const URL: &str = "https://mcp.linear.app/mcp";
        let id = format!("live-linear-origin-{}", uuid::Uuid::new_v4());
        let manager = manager(URL, Whose::instance(&id), None, ProxyUse::Auto)
            .await
            .unwrap();
        let redirect = crate::oauth_redirect::redirect_uri("https://192.168.1.50:8788").unwrap();
        let begun = begin(
            manager,
            Whose::instance(&id),
            URL,
            "Linear",
            &[],
            Back::Origin(redirect.clone()),
        )
        .await;
        let kept = load_client(Whose::instance(&id)).await;
        delete_client(Whose::instance(&id)).await.unwrap();
        let Begun {
            session,
            listener,
            paste,
            ..
        } = begun.unwrap();
        assert!(listener.is_none());
        assert!(!paste);
        assert_eq!(kept.unwrap().unwrap().source, ClientSource::Registered);
        let consent = url::Url::parse(session.get_authorization_url()).unwrap();
        let params: HashMap<_, _> = consent.query_pairs().into_owned().collect();
        assert_eq!(params["redirect_uri"], redirect);
    }

    /// A server that registers clients but fetches no metadata documents
    /// (Stripe) gets a registration for this sign-in's port, which is kept.
    /// Registers one throwaway client. `cargo test oauth::tests::live -- --ignored`.
    #[tokio::test]
    #[ignore = "reaches mcp.stripe.com"]
    async fn live_stripe_registers_and_keeps_the_client() {
        const URL: &str = "https://mcp.stripe.com";
        let id = format!("live-stripe-{}", uuid::Uuid::new_v4());
        let manager = manager(URL, Whose::instance(&id), None, ProxyUse::Auto)
            .await
            .unwrap();
        let begun = begin(
            manager,
            Whose::instance(&id),
            URL,
            "Stripe",
            &[],
            Back::Loopback,
        )
        .await;
        let kept = load_client(Whose::instance(&id)).await;
        delete_client(Whose::instance(&id)).await.unwrap();
        let Begun { session, .. } = begun.unwrap();
        let kept = kept.unwrap().expect("the registered client was not kept");
        assert_eq!(kept.source, ClientSource::Registered);
        assert_ne!(kept.client_id, CLIENT_METADATA_URL);
        let consent = url::Url::parse(session.get_authorization_url()).unwrap();
        let params: HashMap<_, _> = consent.query_pairs().into_owned().collect();
        assert_eq!(params["client_id"], kept.client_id);
    }

    /// A service with no registration endpoint (Asana) is told the fix, not
    /// sent through a registration that cannot work.
    /// `cargo test oauth::tests::live -- --ignored`.
    #[tokio::test]
    #[ignore = "reaches mcp.asana.com"]
    async fn live_asana_asks_for_the_user_s_own_app() {
        const URL: &str = "https://mcp.asana.com/v2/mcp";
        let id = format!("live-asana-{}", uuid::Uuid::new_v4());
        let manager = manager(URL, Whose::instance(&id), None, ProxyUse::Auto)
            .await
            .unwrap();
        let err = begin(
            manager,
            Whose::instance(&id),
            URL,
            "Asana",
            &[],
            Back::Loopback,
        )
        .await
        .err()
        .unwrap();
        assert_eq!(err, needs_own_app("Asana"));
        assert!(load_client(Whose::instance(&id)).await.unwrap().is_none());
    }

    /// Google's Workspace servers (Drive here) let no app register, so the
    /// user brings their own; the consent page asks for the scopes the
    /// catalog names, not every one Drive lists, and for a refresh token.
    /// Opens no browser and keeps nothing.
    /// `cargo test oauth::tests::live -- --ignored`.
    #[tokio::test]
    #[ignore = "reaches drivemcp.googleapis.com"]
    async fn live_google_drive_asks_for_named_scopes_and_a_refresh_token() {
        const URL: &str = "https://drivemcp.googleapis.com/mcp/v1";
        let id = format!("live-google-{}", uuid::Uuid::new_v4());
        let own = own_app(None, "spike.apps.googleusercontent.com", Some("s"), 53682).unwrap();
        save_client(Whose::instance(&id), &own).await.unwrap();
        let manager = manager(URL, Whose::instance(&id), None, ProxyUse::Auto)
            .await
            .unwrap();
        let readonly = "https://www.googleapis.com/auth/drive.readonly".to_string();
        let begun = begin(
            manager,
            Whose::instance(&id),
            URL,
            "Google Drive",
            std::slice::from_ref(&readonly),
            Back::Loopback,
        )
        .await;
        delete_client(Whose::instance(&id)).await.unwrap();
        let Begun {
            authorization_url, ..
        } = begun.unwrap();
        let consent = url::Url::parse(&authorization_url).unwrap();
        assert_eq!(consent.host_str(), Some("accounts.google.com"));
        let params: HashMap<_, _> = consent.query_pairs().into_owned().collect();
        assert_eq!(params["client_id"], "spike.apps.googleusercontent.com");
        assert_eq!(params["scope"], readonly);
        assert_eq!(params["access_type"], "offline");
        assert_eq!(params["prompt"], "consent");
        assert_eq!(params["redirect_uri"], "http://127.0.0.1:53682/callback");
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
        let store = SecretCredentialStore::new(Whose::instance(&id)).unwrap();
        let before = store.load().await.unwrap();
        // Revoking leaves no "Haruspex" behind in the service's own settings.
        let revoked = sign_out(Whose::instance(&id), &url, None, ProxyUse::Auto)
            .await
            .unwrap();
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
        let store = SecretCredentialStore::new(Whose::instance(id)).unwrap();
        store.save(old).await.map_err(|e| e.to_string())?;
        let result = async {
            let manager =
                signed_in_manager(url, Whose::instance(id), "Live test", None, ProxyUse::Auto)
                    .await?;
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
        if !needs_sign_in(url, Whose::instance(id), false, None, auto).await {
            return Err(format!("{url} did not ask for a sign-in"));
        }
        eprintln!("Approve Haruspex in the browser window that opens (5 minutes)…");
        sign_in(Whose::instance(id), url, "Live test", &[], None, auto).await?;
        let stored = SecretCredentialStore::new(Whose::instance(id))
            .unwrap()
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
            let manager =
                signed_in_manager(url, Whose::instance(id), "Live test", None, auto).await?;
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
            // For picking a catalog entry's tested defaults: every tool,
            // marked when the server says it only reads.
            if std::env::var_os("HARUSPEX_LIVE_MCP_ALL_TOOLS").is_some() {
                for tool in &tools {
                    let read_only = tool
                        .annotations
                        .as_ref()
                        .and_then(|a| a.read_only_hint)
                        .unwrap_or(false);
                    eprintln!(
                        "  {}{}",
                        tool.name,
                        if read_only { "  (read-only)" } else { "" }
                    );
                }
            }
            Ok::<(), String>(())
        };
        connect_and_list("first connection").await?;
        if needs_sign_in(url, Whose::instance(id), true, None, auto).await {
            return Err("still asked for a sign-in after signing in".into());
        }

        let manager = signed_in_manager(url, Whose::instance(id), "Live test", None, auto).await?;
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

    #[test]
    fn a_refresh_the_server_answers_with_no_token_asks_for_a_sign_in() {
        assert!(refresh_lapsed(&AuthError::AuthorizationRequired));
        // GitHub's `200 {"error":"bad_refresh_token"}`, as oauth2 words it.
        let unreadable = AuthError::TokenRefreshFailed("Failed to parse server response".into());
        assert!(refresh_lapsed(&unreadable));
        // Offline: a sign-in would not help.
        let offline = AuthError::TokenRefreshFailed("Request failed".into());
        assert!(!refresh_lapsed(&offline));
        assert!(!refresh_lapsed(&AuthError::InternalError("x".into())));
    }

    /// Hugging Face answers an anonymous `initialize`, so it is not offered a
    /// sign-in. `cargo test oauth::tests::live -- --ignored`.
    #[tokio::test]
    #[ignore = "reaches huggingface.co"]
    async fn live_a_server_that_answers_anonymously_is_not_offered_a_sign_in() {
        assert!(
            !needs_sign_in(
                "https://huggingface.co/mcp",
                Whose::instance("hf"),
                false,
                None,
                ProxyUse::Auto
            )
            .await
        );
    }
}
