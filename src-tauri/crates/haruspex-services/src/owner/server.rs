//! The owner API over HTTP: engine operations as POSTs, engine events as SSE.
//!
//! Its own listener, apart from remote chat's guest server (`remote/`): that
//! one is for people the owner lets chat, this one for the owner's own
//! devices, and they want different networks and different rules. Every
//! request but `/api/v1/health` carries a device's token as
//! `Authorization: Bearer`, and every operation is checked against that
//! device's scopes (`clients.rs`).
//!
//! The web client (plan/archive/remote-api phase 4) is served from `/app/` and uses
//! a cookie instead, set by redeeming a one-time pairing code
//! (`pairing.rs`). A cookie alone is never enough: the request must also
//! carry `X-Haruspex: 1`, a header a page on another site can't add without
//! a CORS preflight this server never answers, and a request whose `Origin`
//! isn't its own `Host` is refused either way.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::IpAddr;
use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::mime::content_type;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, State};
use axum::http::header::{
    ACCEPT_RANGES, AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_RANGE,
    CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, HOST, LOCATION, ORIGIN, RANGE, SET_COOKIE,
};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;
use serde_json::{json, Value};
use tokio::sync::{broadcast, watch};

use super::clients::{required_scope, Clients, OwnerClient, Scope};
use super::identity::InstanceIdentity;
use super::pairing::PairingCodes;
use super::tls_listen::PeerAddr;
use super::trust::{host_is_ours, Trust};
use crate::blob_cache::is_valid_hash;
use crate::db::ImageRow;
use crate::sync_util::LockExt;

/// Largest operation body. A prompt is the only big thing in one.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// Failed tokens one address may send in a [`THROTTLE_WINDOW`] before it is
/// refused outright for the rest of it.
const THROTTLE_FAILURES: u32 = 10;
const THROTTLE_WINDOW: Duration = Duration::from_secs(60);

/// The web client's cookie: a device token, set by `/api/v1/pair`.
pub const OWNER_COOKIE: &str = "__Host-haruspex_owner";
use haruspex_core::access::AccessWatch;
use haruspex_core::http_api::auth::{CSRF_HEADER, SESSION_COOKIE};

/// The web client's pages: nothing but its own files, and no framing.
const WEB_CSP: &str = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
                       connect-src 'self'; frame-ancestors 'none'; form-action 'none'; base-uri 'none'";

pub use crate::server_util::BoxFuture;

/// What the server needs from the engine. The app's is `engine::request` and
/// `EngineHub::subscribe`; the tests' is a stub.
pub trait Dispatch: Send + Sync + 'static {
    fn op(&self, op: Value) -> BoxFuture<Result<Value, String>>;
    fn subscribe(&self) -> broadcast::Receiver<Value>;
    /// Whether a desktop window stands behind these routes. A server has none,
    /// and then `/api/v1/op/events` answers 404, which a page takes as "stop
    /// following": an empty stream that ends at once would have it ask again
    /// forever.
    fn has_window(&self) -> bool {
        true
    }
}

/// The desktop's image cache, read only: the pictures in an answer are
/// cached on the desktop, and its own `haruspex-img:` URLs mean nothing to
/// another computer's browser.
pub trait Images: Send + Sync + 'static {
    /// The cached image for each URL a message shows: a source URL the
    /// desktop fetched, or one of its own image URLs. Unknown URLs are left
    /// out; nothing is fetched.
    /// `user` is the caller's (`OwnerClient::user_id`): each method reads or
    /// keeps in that user's cache.
    fn lookup(&self, user: Option<&str>, urls: &[String]) -> Vec<(String, ImageRow)>;
    /// One image's type and bytes, by hash.
    fn bytes(&self, user: Option<&str>, hash: &str) -> Option<(String, Vec<u8>)>;
    /// Keep a picture a client sends, to attach to a message. Refused unless
    /// it decodes as one of the types a message can carry.
    fn store(&self, user: Option<&str>, bytes: Vec<u8>) -> Result<StoredImage, String>;
}

/// An uploaded picture, as `/api/v1/upload` answers.
#[derive(Debug, serde::Serialize)]
pub struct StoredImage {
    pub hash: String,
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

/// The desktop's audio cache, read only, for `/api/v1/audio/<hash>`.
pub trait Audio: Send + Sync + 'static {
    /// One cached file's type and path, by hash, in `user`'s cache (the
    /// caller's `OwnerClient::user_id`).
    fn file(&self, user: Option<&str>, hash: &str) -> Option<(String, PathBuf)>;
}

/// Most image URLs one lookup may ask about: a long chat's worth.
const MAX_IMAGE_LOOKUP: usize = 500;

/// The largest picture `/api/v1/upload` takes: a phone photo, with room.
const MAX_UPLOAD_BYTES: usize = 16 * 1024 * 1024;

/// How long a refused upload's body is read and thrown away (see [`discard`]).
const DISCARD_TIME: Duration = Duration::from_secs(10);

/// What the server serves from.
pub struct Services {
    pub dispatch: Arc<dyn Dispatch>,
    pub images: Arc<dyn Images>,
    pub audio: Arc<dyn Audio>,
    pub clients: Arc<Clients>,
    pub pairing: Arc<PairingCodes>,
    /// The built web client (`index.html` and its assets), if there is one.
    pub web_root: Option<PathBuf>,
    /// Who may connect without a token (`trust.rs`).
    pub trust: Arc<Trust>,
    /// Which Haruspex this is, answered by health (`identity.rs`).
    pub identity: Arc<InstanceIdentity>,
    /// Unified `haruspex-core` HTTP/SSE/SPA state (when `Some`, serves the
    /// unified SvelteKit SPA and `/api/v1/rpc/*`, `/api/v1/auth/*`, `/api/v1/media/*`).
    pub core_api: Option<haruspex_core::http_api::HttpApiState>,
    /// Whether the owner's devices get in: Settings → Remote control is on.
    /// Off, the server is there for guest chat only, and no owner credential
    /// or trusted address makes an owner.
    pub owner_access: bool,
    /// The server's users (`users.rs`); none in the desktop app. Once there
    /// is one, everyone signs in as somebody: a device belongs to a user, and
    /// a trusted computer, which is nobody, gets nothing.
    pub users: Option<Arc<super::users::Users>>,
    /// Reverse proxies whose `X-Forwarded-For` names the client
    /// (`forwarded.rs`); none in the desktop app.
    pub trusted_proxies: Arc<super::forwarded::TrustedProxies>,
    /// `/api/v1/metrics` and the HTTP counters (`metrics.rs`); none in the
    /// desktop app, or on a server with no metrics token.
    pub metrics: Option<Arc<super::metrics::Metrics>>,
    /// Code's web preview on this origin, `/preview/<token>/…`
    /// (`crate::preview`); none where nothing serves it.
    pub preview: Option<crate::preview::PreviewServer>,
    /// Background tasks, for a finished render's file
    /// (`/api/v1/task/<id>/file`); none where nothing renders.
    pub tasks: Option<crate::tasks::BackgroundTasks>,
}

#[derive(Clone)]
struct AppState {
    dispatch: Arc<dyn Dispatch>,
    images: Arc<dyn Images>,
    audio: Arc<dyn Audio>,
    clients: Arc<Clients>,
    pairing: Arc<PairingCodes>,
    web_root: Option<Arc<PathBuf>>,
    throttle: Arc<Throttle>,
    trust: Arc<Trust>,
    /// This computer's hostname, for the `Host` check on token-less requests.
    own_name: Option<Arc<str>>,
    identity: Arc<InstanceIdentity>,
    users: Option<Arc<super::users::Users>>,
    tasks: Option<crate::tasks::BackgroundTasks>,
    /// Core's access settings, read at each request: where owners may come
    /// from. None without core's API.
    auth: Option<haruspex_core::http_api::AuthConfig>,
    /// Whose Code sessions a browser downloads files of. None without core's
    /// API.
    core: Option<Arc<haruspex_core::HaruspexCore>>,
    /// Turns true on shutdown, which ends every event stream.
    stopping: watch::Receiver<bool>,
}

impl AppState {
    /// Whether owners may come in from `ip` now.
    fn owners_from(&self, ip: IpAddr) -> bool {
        self.auth
            .as_ref()
            .is_none_or(|auth| auth.owner_may_come_from(ip))
    }
}

pub struct Running {
    pub port: u16,
    pub bind_all: bool,
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Running {
    /// Ask the server to stop, without waiting for it.
    pub fn stop(&self) {
        let _ = self.shutdown.send(true);
    }

    /// Turns true when the server is asked to stop.
    pub fn stopping(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    /// Stop, and return once the port is free: Settings restarts the server
    /// on the same port when another setting changes, and binding before the
    /// old one let go failed with "address already in use".
    pub async fn shutdown(mut self) {
        self.stop();
        crate::server_util::join_or_abort(&mut self.task).await;
    }
}

/// Bind and serve HTTPS with `tls`. Returns once the socket is listening.
pub async fn start(
    services: Services,
    port: u16,
    bind_all: bool,
    tls: Arc<rustls::ServerConfig>,
) -> Result<Running, String> {
    let core_api = services.core_api;
    let owner_access = services.owner_access;
    let proxies = services.trusted_proxies;
    let metrics = services.metrics;
    let preview = services.preview;
    let router = |stopping| {
        let state = AppState {
            stopping,
            dispatch: services.dispatch,
            images: services.images,
            audio: services.audio,
            clients: services.clients,
            pairing: services.pairing,
            web_root: services.web_root.map(Arc::new),
            throttle: Arc::new(Throttle::default()),
            trust: services.trust,
            own_name: super::trust::system_hostname().map(Arc::from),
            identity: services.identity,
            users: services.users,
            tasks: services.tasks,
            auth: core_api.as_ref().map(|core| core.auth.clone()),
            core: core_api.as_ref().map(|api| api.core.clone()),
        };
        if let Some(core_state) = core_api {
            let core_state = core_state.with_stopping(state.stopping.clone());
            /// A device's role: its scopes, and its id for the log. With
            /// `administers` (a server with no window), Settings makes it
            /// the administrator. On a server with users it is its user's,
            /// with Settings only for an admin's; `None` for one that
            /// belongs to nobody there.
            fn role_of_client(
                client: &super::clients::OwnerClient,
                administers: bool,
                users: Option<&super::users::Users>,
            ) -> Option<haruspex_core::http_api::Role> {
                let (scopes, user_id) = match users.filter(|u| u.any()) {
                    Some(users) => {
                        let user = client.user_id.as_deref().and_then(|id| users.get(id));
                        let scopes = super::users::device_scopes(&client.scopes, user.as_ref())?;
                        (scopes, user.map(|u| u.id))
                    }
                    None => (client.scopes.clone(), None),
                };
                let read = scopes.contains(&super::clients::Scope::Read);
                let drive = scopes.contains(&super::clients::Scope::Drive);
                let approve = scopes.contains(&super::clients::Scope::Approve);
                let settings = scopes.contains(&super::clients::Scope::Settings);
                Some(
                    haruspex_core::http_api::Role::owner_device(
                        haruspex_core::http_api::OwnerScopes {
                            read: read || drive || approve || settings,
                            drive,
                            approve,
                            settings,
                            admin: settings && administers,
                        },
                        client.id.clone(),
                    )
                    .for_user(user_id),
                )
            }
            let administers = core_state.auth.settings_administers();
            struct OwnerTrustChecker {
                trust: Arc<Trust>,
                own_name: Option<Arc<str>>,
                users: Option<Arc<super::users::Users>>,
            }
            impl haruspex_core::http_api::PeerTrustChecker for OwnerTrustChecker {
                fn trusted_role(
                    &self,
                    peer_ip: IpAddr,
                    headers: &HeaderMap,
                ) -> Option<haruspex_core::http_api::Role> {
                    // A trusted computer is no one, and on a server with
                    // users everyone is someone.
                    if self.users.as_ref().is_some_and(|u| u.any())
                        || !self.trust.trusts_cached(peer_ip)
                    {
                        return None;
                    }
                    let host = headers
                        .get(HOST)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    let access = self.trust.access();
                    if !host_is_ours(host, self.own_name.as_deref(), access.extra_host.as_deref()) {
                        return None;
                    }
                    Some(haruspex_core::http_api::Role::owner_with_scopes(
                        // Everything a device can do, bar changing settings
                        // unless Settings → Remote control allows that too.
                        haruspex_core::http_api::OwnerScopes {
                            read: true,
                            drive: true,
                            approve: true,
                            settings: access.trusted_settings,
                            // A trusted computer is no one in particular.
                            admin: false,
                        },
                    ))
                }
            }
            struct OwnerTokenValidator {
                clients: Arc<Clients>,
                administers: bool,
                users: Option<Arc<super::users::Users>>,
            }
            impl haruspex_core::http_api::TokenValidator for OwnerTokenValidator {
                fn validate(&self, candidate: &str) -> Option<haruspex_core::http_api::Role> {
                    // A browser signed in with a password.
                    if let Some(user) = self.users.as_ref().and_then(|u| u.signed_in(candidate)) {
                        return Some(super::users::user_role(&user, self.administers));
                    }
                    let client = self.clients.authenticate(candidate)?;
                    role_of_client(&client, self.administers, self.users.as_deref())
                }
                fn still_valid(&self, candidate: &str) -> Option<haruspex_core::http_api::Role> {
                    let user = self.users.as_ref();
                    if let Some(user) = user.and_then(|u| u.still_signed_in(candidate)) {
                        return Some(super::users::user_role(&user, self.administers));
                    }
                    let client = self.clients.still_valid(candidate)?;
                    role_of_client(&client, self.administers, self.users.as_deref())
                }
            }
            struct OwnerPasswordLogin {
                users: Arc<super::users::Users>,
                administers: bool,
            }
            impl haruspex_core::http_api::PasswordLogin for OwnerPasswordLogin {
                fn enabled(&self) -> bool {
                    self.users.any()
                }
                fn sign_in(
                    &self,
                    name: &str,
                    password: &str,
                ) -> Option<(String, haruspex_core::http_api::Role)> {
                    let (token, user) = self.users.sign_in(name, password)?;
                    log::info!("[owner] {} signed in", user.name);
                    Some((token, super::users::user_role(&user, self.administers)))
                }
                fn sign_out(&self, token: &str) {
                    self.users.sign_out(token);
                }
            }
            struct OwnerPairingRedeemer {
                pairing: Arc<PairingCodes>,
                clients: Arc<Clients>,
                administers: bool,
                users: Option<Arc<super::users::Users>>,
            }
            impl haruspex_core::http_api::TokenRedeemer for OwnerPairingRedeemer {
                fn redeem(
                    &self,
                    candidate: &str,
                ) -> Option<(String, haruspex_core::http_api::Role)> {
                    let tok = self.pairing.redeem(candidate)?;
                    // Re-verify the underlying device token so revoked devices cannot
                    // redeem an old pairing code, and inherit the device's exact scopes.
                    let client = self.clients.authenticate(&tok)?;
                    let role = role_of_client(&client, self.administers, self.users.as_deref())?;
                    Some((tok, role))
                }
            }

            // Who did what, from where (`audit.rs`).
            core_state
                .auth
                .set_audit(Some(Arc::new(super::audit::OwnerAudit::new(
                    (*core_state.core.db).clone(),
                    state.clients.clone(),
                    state.users.clone(),
                ))));
            if owner_access {
                core_state
                    .auth
                    .set_peer_trust(Some(Arc::new(OwnerTrustChecker {
                        trust: state.trust.clone(),
                        own_name: state.own_name.clone(),
                        users: state.users.clone(),
                    })));
                core_state
                    .auth
                    .set_token_validator(Some(Arc::new(OwnerTokenValidator {
                        clients: state.clients.clone(),
                        administers,
                        users: state.users.clone(),
                    })));
                core_state
                    .auth
                    .set_token_redeemer(Some(Arc::new(OwnerPairingRedeemer {
                        pairing: state.pairing.clone(),
                        clients: state.clients.clone(),
                        administers,
                        users: state.users.clone(),
                    })));
                core_state
                    .auth
                    .set_password_login(state.users.clone().map(|users| {
                        Arc::new(OwnerPasswordLogin { users, administers })
                            as Arc<dyn haruspex_core::http_api::PasswordLogin>
                    }));
            } else {
                // Guest chat alone: nobody becomes an owner.
                core_state.auth.set_peer_trust(None);
                core_state.auth.set_token_validator(None);
                core_state.auth.set_token_redeemer(None);
                core_state.auth.set_password_login(None);
            }

            async fn inject_peer_ip(
                mut req: axum::extract::Request,
                next: axum::middleware::Next,
            ) -> Response {
                if let Some(ConnectInfo(PeerAddr(addr))) =
                    req.extensions().get::<ConnectInfo<PeerAddr>>().copied()
                {
                    req.extensions_mut()
                        .insert(haruspex_core::http_api::PeerIp(addr.ip()));
                }
                next.run(req).await
            }

            // The owner API's own routes are for owners only, and from this
            // computer only while Remote control asks for that.
            async fn where_owners_may(
                State(state): State<AppState>,
                req: axum::extract::Request,
                next: axum::middleware::Next,
            ) -> Response {
                let from = req.extensions().get::<ConnectInfo<PeerAddr>>();
                if from.is_none_or(|ConnectInfo(PeerAddr(addr))| state.owners_from(addr.ip())) {
                    next.run(req).await
                } else {
                    StatusCode::UNAUTHORIZED.into_response()
                }
            }
            let legacy_meta = Router::new()
                .route("/api/v1/health", get(health))
                .route("/api/v1/pair", post(pair))
                .route("/api/v1/logout", post(logout))
                .route("/api/v1/op", post(op))
                // The windows' engine events. Core owns `/api/v1/events`; a
                // browser follows this one for the window's own prompts.
                .route("/api/v1/op/events", get(events))
                .route("/api/v1/images", post(images))
                .route("/api/v1/image/{hash}", get(image))
                .route("/api/v1/upload", post(upload))
                .route("/api/v1/audio/{hash}", get(audio))
                .route("/api/v1/task/{id}/file", get(task_file))
                .route("/api/v1/code-session/{id}/download", get(session_download))
                .layer(axum::middleware::from_fn_with_state(
                    state.clone(),
                    where_owners_may,
                ))
                .with_state(state);
            let router = haruspex_core::http_api::build_router(core_state);
            let router = if owner_access {
                router.merge(legacy_meta)
            } else {
                router
            };
            // A browser's OAuth sign-in comes back here (oauth_redirect.rs):
            // a provider's redirect carries no session, so this answers any
            // address the API listens on; the sign-in's state guards it.
            let router = if owner_access {
                router.route(
                    crate::oauth_redirect::CALLBACK_PATH,
                    get(crate::oauth_redirect::callback),
                )
            } else {
                router
            };
            // A Code session's pages, for its owner's browser: each address
            // is a session's own token, and the page runs sandboxed in an
            // origin of its own (`preview::http`).
            let router = match (owner_access, &preview) {
                (true, Some(preview)) => router.merge(preview.web_router()),
                _ => router,
            };
            return router
                .layer(axum::middleware::from_fn(inject_peer_ip))
                .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
                .layer(axum::middleware::map_response(no_referrer));
        }
        Router::new()
            .route("/", get(to_app))
            .route("/app", get(to_app))
            .route("/app/", get(web_index))
            .route("/app/{*path}", get(web_file))
            .route("/api/v1/health", get(health))
            .route("/api/v1/pair", post(pair))
            .route("/api/v1/logout", post(logout))
            .route("/api/v1/op", post(op))
            .route("/api/v1/events", get(events))
            .route("/api/v1/images", post(images))
            .route("/api/v1/image/{hash}", get(image))
            .route("/api/v1/upload", post(upload))
            .route("/api/v1/audio/{hash}", get(audio))
            .route("/api/v1/task/{id}/file", get(task_file))
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .layer(axum::middleware::map_response(no_referrer))
            .with_state(state)
    };
    // Outermost: every layer and route inside reads the client's address.
    let router = move |stopping| {
        let router = router(stopping);
        let router = match &metrics {
            Some(m) => super::metrics::mount(router, m.clone()),
            None => router,
        };
        if proxies.is_empty() {
            router
        } else {
            router.layer(axum::middleware::from_fn_with_state(
                proxies,
                super::forwarded::rewrite_peer,
            ))
        }
    };
    let super::tls_listen::Serving {
        port,
        shutdown,
        task,
    } = super::tls_listen::serve("owner", port, bind_all, tls, router).await?;
    Ok(Running {
        port,
        bind_all,
        shutdown,
        task,
    })
}

// --- auth ---------------------------------------------------------------------

/// Failed tokens per address, so guessing is slow. A token already counted
/// in the window isn't counted again: a page with a stale cookie brings it
/// on every call, while someone guessing brings a new one each time.
#[derive(Default)]
struct Throttle {
    failures: Mutex<HashMap<IpAddr, Failures>>,
    keys: std::collections::hash_map::RandomState,
}

struct Failures {
    start: Instant,
    count: u32,
    tokens: Vec<u64>,
}

impl Throttle {
    fn blocked(&self, ip: IpAddr) -> bool {
        let map = self.failures.lock_or_recover();
        matches!(map.get(&ip), Some(f) if f.count >= THROTTLE_FAILURES && f.start.elapsed() < THROTTLE_WINDOW)
    }

    /// Count a failure, with the token that failed when there was one.
    fn fail(&self, ip: IpAddr, token: Option<&str>) {
        use std::hash::BuildHasher;
        let mut map = self.failures.lock_or_recover();
        if map.len() > 1024 {
            map.retain(|_, f| f.start.elapsed() < THROTTLE_WINDOW);
        }
        let fresh = || Failures {
            start: Instant::now(),
            count: 0,
            tokens: Vec::new(),
        };
        let entry = map.entry(ip).or_insert_with(fresh);
        if entry.start.elapsed() >= THROTTLE_WINDOW {
            *entry = fresh();
        }
        if let Some(token) = token {
            let key = self.keys.hash_one(token);
            if entry.tokens.contains(&key) {
                return;
            }
            entry.tokens.push(key);
        }
        entry.count += 1;
    }
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// A browser page on another site calling in: its `Origin` names somewhere
/// other than the `Host` it is calling.
pub fn cross_site(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let host = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let authority = origin.split_once("://").map(|(_, a)| a).unwrap_or(origin);
    !authority.eq_ignore_ascii_case(host)
}

/// Why a request is refused: its status and what to tell the caller.
type Refusal = (StatusCode, &'static str);

/// The device making the request, or why it is refused.
///
/// `X-Haruspex` is required with a cookie or no token at all, except on
/// `GET /api/v1/image/…`: an `<img>` can't add a header. That route only
/// reads, by a hash nobody can guess, and `SameSite=Strict` keeps the cookie
/// off another site's requests.
async fn authorise(
    state: &AppState,
    ip: IpAddr,
    headers: &HeaderMap,
) -> Result<OwnerClient, Refusal> {
    authorise_with(state, ip, headers, true).await
}

async fn authorise_with(
    state: &AppState,
    ip: IpAddr,
    headers: &HeaderMap,
    need_header: bool,
) -> Result<OwnerClient, Refusal> {
    if cross_site(headers) {
        return Err((StatusCode::FORBIDDEN, "cross-site requests are refused"));
    }
    if state.throttle.blocked(ip) {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "too many wrong tokens; wait a minute",
        ));
    }
    // Again, after the routes' own check: a stream's watch has started by now.
    if !state.owners_from(ip) {
        return Err((StatusCode::UNAUTHORIZED, "only this computer may connect"));
    }
    let has_header = !need_header || headers.get(CSRF_HEADER).is_some_and(|v| v == "1");
    let bearer = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let token = match bearer {
        Some(t) => Some(t.to_string()),
        // The page pairs through core now (`/api/v1/auth/session`), which
        // keeps the same device token in its own cookie.
        None => match cookie(headers, OWNER_COOKIE).or_else(|| cookie(headers, SESSION_COOKIE)) {
            Some(t) if has_header => Some(t),
            Some(_) => return Err((StatusCode::FORBIDDEN, "missing X-Haruspex header")),
            None => None,
        },
    };
    let users = state.users.as_deref().filter(|u| u.any());
    if let Some(client) = token
        .as_deref()
        .and_then(|t| signed_in_client(state, users, t, true))
    {
        return Ok(client);
    }
    // No token, or one that no longer works: a trusted computer needs none,
    // unless the server has users.
    if users.is_none() && state.trust.trusts(ip).await {
        if !has_header {
            return Err((StatusCode::FORBIDDEN, "missing X-Haruspex header"));
        }
        let host = headers
            .get(HOST)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let extra = state.trust.access().extra_host;
        if !host_is_ours(host, state.own_name.as_deref(), extra.as_deref()) {
            return Err((
                StatusCode::FORBIDDEN,
                "this computer isn't known by that name: add it as the link address in Settings → Remote control",
            ));
        }
        return Ok(trusted_client(ip, state.trust.access().trusted_settings));
    }
    // Only a wrong token is a guess; a page not signed in yet brings none.
    if let Some(token) = token.as_deref() {
        state.throttle.fail(ip, Some(token));
    }
    Err((StatusCode::UNAUTHORIZED, "a device token is needed"))
}

/// Whether an open event stream's request would still be let in to read.
/// Neither a use of its token nor an attempt: nothing is noted or counted.
fn may_still_read(state: &AppState, ip: IpAddr, headers: &HeaderMap) -> bool {
    if !state.owners_from(ip) {
        return false;
    }
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string)
        .or_else(|| cookie(headers, OWNER_COOKIE))
        .or_else(|| cookie(headers, SESSION_COOKIE));
    let users = state.users.as_deref().filter(|u| u.any());
    if let Some(client) = token.and_then(|t| signed_in_client(state, users, &t, false)) {
        return client.scopes.contains(&Scope::Read);
    }
    let host = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    users.is_none()
        && state.trust.trusts_cached(ip)
        && host_is_ours(
            host,
            state.own_name.as_deref(),
            state.trust.access().extra_host.as_deref(),
        )
}

/// The device, or signed-in user, a token is. On a server with users a
/// device is its user's, with Settings only for an admin's. Not `in_use`,
/// the token is only looked at.
fn signed_in_client(
    state: &AppState,
    users: Option<&super::users::Users>,
    token: &str,
    in_use: bool,
) -> Option<OwnerClient> {
    let device = || {
        if in_use {
            state.clients.authenticate(token)
        } else {
            state.clients.still_valid(token)
        }
    };
    let Some(users) = users else {
        return device();
    };
    let user = if in_use {
        users.signed_in(token)
    } else {
        users.still_signed_in(token)
    };
    if let Some(user) = user {
        let scopes = super::users::user_scopes(&user, true);
        return Some(OwnerClient {
            id: format!("user:{}", user.id),
            name: user.name,
            scopes: Scope::ALL
                .into_iter()
                .filter(|s| scopes.settings || *s != Scope::Settings)
                .collect(),
            created_at: user.created_at,
            last_seen: None,
            user_id: Some(user.id),
        });
    }
    let mut client = device()?;
    let user = client.user_id.as_deref().and_then(|id| users.get(id));
    client.scopes = super::users::device_scopes(&client.scopes, user.as_ref())?;
    Some(client)
}

/// A computer let in without a token: everything a device may do, and
/// settings only when Settings → Remote control lets them.
fn trusted_client(ip: IpAddr, settings: bool) -> OwnerClient {
    OwnerClient {
        id: format!("trusted:{ip}"),
        name: ip.to_string(),
        scopes: Scope::ALL
            .into_iter()
            .filter(|s| settings || *s != Scope::Settings)
            .collect(),
        created_at: 0,
        last_seen: None,
        user_id: None,
    }
}

/// A cookie's value from the `Cookie` header, or headers: HTTP/2 may send
/// one per cookie. Guest chat (`remote/auth.rs`) reads its cookie here too.
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| k.trim() == name)
        .map(|(_, v)| v.trim().to_string())
}

/// The refusal for a device without `scope`, if it hasn't got it.
fn missing(client: &OwnerClient, scope: Scope) -> Option<Response> {
    let what = match scope {
        Scope::Read => "read sessions",
        Scope::Drive => "drive sessions",
        Scope::Approve => "answer prompts",
        Scope::Settings => "change settings",
    };
    (!client.scopes.contains(&scope)).then(|| {
        refuse(
            StatusCode::FORBIDDEN,
            &format!("this device may not {what}"),
        )
    })
}

// --- handlers -------------------------------------------------------------------

/// Redeem a pairing code for the device cookie. Open, like health, but a
/// wrong code counts as a wrong token for the throttle.
async fn pair(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if cross_site(&headers) {
        return refuse(StatusCode::FORBIDDEN, "cross-site requests are refused");
    }
    if state.throttle.blocked(peer.ip()) {
        return refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "too many wrong codes; wait a minute",
        );
    }
    let code = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| v.get("code").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let Some(token) = state.pairing.redeem(&code) else {
        state.throttle.fail(peer.ip(), None);
        return refuse(
            StatusCode::UNAUTHORIZED,
            "that link has expired or was used already: make a new one in Settings → Remote control",
        );
    };
    let cookie = format!(
        "{OWNER_COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=31536000"
    );
    let mut response = Json(json!({ "ok": true })).into_response();
    response
        .headers_mut()
        .insert(SET_COOKIE, cookie.parse().expect("token is hex"));
    response
}

async fn logout() -> Response {
    let mut response = Json(json!({ "ok": true })).into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        format!("{OWNER_COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0")
            .parse()
            .expect("static cookie"),
    );
    response
}

async fn to_app() -> Response {
    (StatusCode::FOUND, [(LOCATION, "/app/")]).into_response()
}

async fn web_index(State(state): State<AppState>) -> Response {
    web(&state, "")
}

async fn web_file(State(state): State<AppState>, Path(path): Path<String>) -> Response {
    web(&state, &path)
}

const NOT_BUILT: &str = "the web client isn't built into this copy of Haruspex";

/// The web client's files. A path naming no file is the app's own route, so
/// it gets `index.html`; a path that tries to leave the folder gets nothing.
fn web(state: &AppState, path: &str) -> Response {
    let Some(root) = state.web_root.as_deref() else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, NOT_BUILT);
    };
    let Some(rel) = safe_relative(path) else {
        return refuse(StatusCode::NOT_FOUND, "no such file");
    };
    let candidate = root.join(&rel);
    let (file, is_index) = if !rel.as_os_str().is_empty() && candidate.is_file() {
        (candidate, false)
    } else if rel.extension().is_some() {
        // An asset that isn't there, not a page.
        return refuse(StatusCode::NOT_FOUND, "no such file");
    } else {
        (root.join("index.html"), true)
    };
    let Ok(bytes) = std::fs::read(&file) else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, NOT_BUILT);
    };
    let mut response = bytes.into_response();
    let h = response.headers_mut();
    h.insert(
        CONTENT_TYPE,
        content_type(&file).parse().expect("static type"),
    );
    h.insert(
        CONTENT_SECURITY_POLICY,
        WEB_CSP.parse().expect("static csp"),
    );
    // Vite names assets by their hash, so only the page itself goes stale.
    let cache = if is_index {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };
    h.insert(CACHE_CONTROL, cache.parse().expect("static header"));
    response
}

/// `path` as a relative path inside the web root, or `None` if any part of
/// it would leave it (`..`, an absolute path, a drive, a backslash).
fn safe_relative(path: &str) -> Option<PathBuf> {
    if path.contains('\\') || path.contains('\0') {
        return None;
    }
    let mut out = PathBuf::new();
    for c in FsPath::new(path).components() {
        match c {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

/// Open, with no token: another Haruspex reads it before trusting this one.
async fn health(State(state): State<AppState>) -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "instanceId": state.identity.id,
        "name": state.identity.name,
    }))
}

/// Why the engine refused, as a status: a window that never answered, the
/// engine switched off, or the operation itself turned down.
fn engine_status(error: &str) -> StatusCode {
    if error.contains("no answer from the window") {
        StatusCode::GATEWAY_TIMEOUT
    } else if error.contains("the engine is off") {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::CONFLICT
    }
}

async fn op(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let client = match authorise(&state, peer.ip(), &headers).await {
        Ok(c) => c,
        Err((status, why)) => return refuse(status, why),
    };
    let Ok(op) = serde_json::from_slice::<Value>(&body) else {
        return refuse(StatusCode::BAD_REQUEST, "the body is not JSON");
    };
    let kind = op.get("type").and_then(Value::as_str).unwrap_or_default();
    let Some(scope) = required_scope(kind) else {
        return refuse(StatusCode::BAD_REQUEST, &format!("no operation {kind:?}"));
    };
    if let Some(r) = missing(&client, scope) {
        return r;
    }
    match state.dispatch.op(op).await {
        Ok(value) => Json(json!({ "value": value })).into_response(),
        Err(e) => refuse(
            engine_status(&e),
            &crate::text_util::redact_secrets(&e, &crate::secrets::known_values()),
        ),
    }
}

async fn events(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
) -> Response {
    // Before the check, so no change after it is missed.
    let access = AccessWatch::start();
    let client = match authorise(&state, peer.ip(), &headers).await {
        Ok(c) => c,
        Err((status, why)) => return refuse(status, why),
    };
    if let Some(r) = missing(&client, Scope::Read) {
        return r;
    }
    if !state.dispatch.has_window() {
        return refuse(StatusCode::NOT_FOUND, "This Haruspex runs with no window.");
    }
    let session = cookie(&headers, SESSION_COOKIE);
    let (events, stopping) = (state.dispatch.subscribe(), state.stopping.clone());
    let allowed = move || may_still_read(&state, peer.ip(), &headers);
    let mut response = Sse::new(event_stream(events, stopping, access, session, allowed))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
        .into_response();
    response
        .headers_mut()
        .insert(CACHE_CONTROL, "no-store".parse().expect("static header"));
    response
}

/// Which of the URLs in a page's messages the desktop has cached, so the
/// page can show them (`GET /api/v1/image/…`).
async fn images(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let client = match authorise(&state, peer.ip(), &headers).await {
        Ok(c) => c,
        Err((status, why)) => return refuse(status, why),
    };
    if let Some(r) = missing(&client, Scope::Read) {
        return r;
    }
    let urls: Vec<String> = match serde_json::from_slice::<Value>(&body) {
        Ok(v) => v
            .get("urls")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .take(MAX_IMAGE_LOOKUP)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        Err(_) => return refuse(StatusCode::BAD_REQUEST, "the body is not JSON"),
    };
    let (source, user) = (state.images.clone(), client.user_id.clone());
    let found = tokio::task::spawn_blocking(move || source.lookup(user.as_deref(), &urls))
        .await
        .unwrap_or_default();
    let map: serde_json::Map<String, Value> = found
        .into_iter()
        .filter_map(|(url, row)| serde_json::to_value(row).ok().map(|v| (url, v)))
        .collect();
    Json(json!({ "images": map })).into_response()
}

/// Keep a picture for a message to carry: the body is its bytes, and the
/// answer its hash, which `chat.send` and `session.send` take in `images`.
/// The body is read only once the client is known, and is not held to the
/// small limit the other routes have.
async fn upload(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> Response {
    let client = match authorise(&state, peer.ip(), &headers).await {
        Ok(c) => c,
        Err((status, why)) => {
            discard(body).await;
            return refuse(status, why);
        }
    };
    if let Some(r) = missing(&client, Scope::Drive) {
        discard(body).await;
        return r;
    }
    let Ok(bytes) = axum::body::to_bytes(body, MAX_UPLOAD_BYTES).await else {
        return refuse(
            StatusCode::PAYLOAD_TOO_LARGE,
            "a picture can be at most 16 MB",
        );
    };
    let (source, user) = (state.images.clone(), client.user_id.clone());
    let stored = tokio::task::spawn_blocking(move || source.store(user.as_deref(), bytes.to_vec()))
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    match stored {
        Ok(image) => Json(image).into_response(),
        Err(why) => refuse(StatusCode::UNPROCESSABLE_ENTITY, &why),
    }
}

/// Read a refused upload's body and drop it, up to [`MAX_UPLOAD_BYTES`] or
/// [`DISCARD_TIME`], whichever comes first.
///
/// Answered with its body unread, hyper closes the connection with the rest
/// of the photo still in the socket, and closing a socket that holds unread
/// data sends a reset. Windows then drops the refusal the client had not yet
/// read and reports `WSAECONNABORTED` (10053) instead, so a stale token looks
/// like a network error. Reading the body first lets the answer arrive. The
/// bytes are never looked at, and the caps keep a client without a token
/// from holding the connection open with an endless body.
async fn discard(body: axum::body::Body) {
    use futures_util::StreamExt;
    let mut frames = body.into_data_stream();
    let drain = async {
        let mut read = 0;
        while let Some(Ok(chunk)) = frames.next().await {
            read += chunk.len();
            if read > MAX_UPLOAD_BYTES {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(DISCARD_TIME, drain).await;
}

/// One cached image.
async fn image(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
    Path(hash): Path<String>,
) -> Response {
    let client = match authorise_with(&state, peer.ip(), &headers, false).await {
        Ok(c) => c,
        Err((status, why)) => return refuse(status, why),
    };
    if let Some(r) = missing(&client, Scope::Read) {
        return r;
    }
    if !is_valid_hash(&hash) {
        return refuse(StatusCode::NOT_FOUND, "no such image");
    }
    let (source, user) = (state.images.clone(), client.user_id.clone());
    let found = tokio::task::spawn_blocking(move || source.bytes(user.as_deref(), &hash))
        .await
        .ok()
        .flatten();
    let Some((mime, bytes)) = found else {
        return refuse(StatusCode::NOT_FOUND, "no such image");
    };
    let mut response = bytes.into_response();
    let h = response.headers_mut();
    if let Ok(v) = mime.parse() {
        h.insert(CONTENT_TYPE, v);
    }
    // Content-addressed, so it never changes; private, as it's the owner's.
    h.insert(
        CACHE_CONTROL,
        "private, max-age=31536000, immutable"
            .parse()
            .expect("static header"),
    );
    h.insert(
        "x-content-type-options",
        "nosniff".parse().expect("static header"),
    );
    response
}

/// One cached audio file, or the part of it `Range` asks for, so a page's
/// player can seek. Authorised like an image: a cookie is enough, since an
/// `<audio>` element can't add headers.
async fn audio(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
    Path(hash): Path<String>,
) -> Response {
    use crate::audio_cache::range::{self, Slice};
    let client = match authorise_with(&state, peer.ip(), &headers, false).await {
        Ok(c) => c,
        Err((status, why)) => return refuse(status, why),
    };
    if let Some(r) = missing(&client, Scope::Read) {
        return r;
    }
    if !is_valid_hash(&hash) {
        return refuse(StatusCode::NOT_FOUND, "no such audio");
    }
    let wanted = headers
        .get(RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let (source, user) = (state.audio.clone(), client.user_id.clone());
    let found = tokio::task::spawn_blocking(move || {
        let (mime, path) = source.file(user.as_deref(), &hash)?;
        range::read(&path, wanted.as_deref())
            .ok()
            .map(|s| (mime, s))
    })
    .await
    .ok()
    .flatten();
    let Some((mime, slice)) = found else {
        return refuse(StatusCode::NOT_FOUND, "no such audio");
    };
    let mut response = match slice {
        Slice::Whole(bytes) => bytes.into_response(),
        Slice::Part {
            bytes,
            start,
            end,
            total,
        } => {
            let mut r = (StatusCode::PARTIAL_CONTENT, bytes).into_response();
            if let Ok(v) = format!("bytes {start}-{end}/{total}").parse() {
                r.headers_mut().insert(CONTENT_RANGE, v);
            }
            r
        }
        Slice::Unsatisfiable { total } => {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(v) = format!("bytes */{total}").parse() {
                r.headers_mut().insert(CONTENT_RANGE, v);
            }
            return r;
        }
    };
    let h = response.headers_mut();
    if let Ok(v) = mime.parse() {
        h.insert(CONTENT_TYPE, v);
    }
    h.insert(ACCEPT_RANGES, "bytes".parse().expect("static header"));
    h.insert(
        CACHE_CONTROL,
        "private, max-age=31536000, immutable"
            .parse()
            .expect("static header"),
    );
    h.insert(
        "x-content-type-options",
        "nosniff".parse().expect("static header"),
    );
    response
}

/// Bytes read from disk per chunk of a streamed file.
const STREAM_CHUNK: usize = 256 * 1024;

/// A finished render, whole or the part `Range` asks for, so a browser's
/// player can play and seek it. Renders run to hundreds of MB, so the file
/// is streamed rather than read in. Which file comes from the task's own
/// record (`video::tasks::render_file`), never the request, and only the
/// asking user's tasks count. A cookie is enough, as for audio: a `<video>`
/// element can't add headers.
async fn task_file(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let client = match authorise_with(&state, peer.ip(), &headers, false).await {
        Ok(c) => c,
        Err((status, why)) => return refuse(status, why),
    };
    if let Some(r) = missing(&client, Scope::Read) {
        return r;
    }
    let nothing = || refuse(StatusCode::NOT_FOUND, "no such file");
    let Some(tasks) = state.tasks.as_ref() else {
        return nothing();
    };
    let tasks = tasks.for_user(client.user_id.as_deref());
    let Ok(Some((mime, path))) =
        tokio::task::spawn_blocking(move || crate::video::tasks::render_file(&tasks, &id)).await
    else {
        return nothing();
    };
    let Ok(file) = tokio::fs::File::open(&path).await else {
        return nothing();
    };
    send_file(file, mime, &headers).await
}

/// `file` as `mime`, whole or the part `Range` asks for, read as it is sent.
async fn send_file(mut file: tokio::fs::File, mime: &str, headers: &HeaderMap) -> Response {
    use crate::audio_cache::range;
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let nothing = || refuse(StatusCode::NOT_FOUND, "no such file");
    let Ok(total) = file.metadata().await.map(|m| m.len()) else {
        return nothing();
    };
    let wanted = headers.get(RANGE).and_then(|v| v.to_str().ok());
    let (status, start, len) = match range::parse(wanted, total) {
        Err(()) => {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(v) = format!("bytes */{total}").parse() {
                r.headers_mut().insert(CONTENT_RANGE, v);
            }
            return r;
        }
        Ok(None) => (StatusCode::OK, 0, total),
        Ok(Some((a, b))) => (StatusCode::PARTIAL_CONTENT, a, b - a + 1),
    };
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return nothing();
    }
    let chunks = futures_util::stream::unfold(
        (file.take(len), vec![0u8; STREAM_CHUNK]),
        |(mut reader, mut buf)| async move {
            match reader.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => Some((
                    Ok::<_, std::io::Error>(Bytes::copy_from_slice(&buf[..n])),
                    (reader, buf),
                )),
                Err(e) => Some((Err(e), (reader, buf))),
            }
        },
    );
    let mut response = (status, axum::body::Body::from_stream(chunks)).into_response();
    let h = response.headers_mut();
    if status == StatusCode::PARTIAL_CONTENT {
        if let Ok(v) = format!("bytes {start}-{}/{total}", start + len - 1).parse() {
            h.insert(CONTENT_RANGE, v);
        }
    }
    if let Ok(v) = len.to_string().parse() {
        h.insert(axum::http::header::CONTENT_LENGTH, v);
    }
    if let Ok(v) = mime.parse() {
        h.insert(CONTENT_TYPE, v);
    }
    h.insert(ACCEPT_RANGES, "bytes".parse().expect("static header"));
    // A file may be made again under the same name: don't keep it.
    h.insert(
        CACHE_CONTROL,
        "private, no-cache".parse().expect("static header"),
    );
    h.insert(
        "x-content-type-options",
        "nosniff".parse().expect("static header"),
    );
    response
}

#[derive(serde::Deserialize)]
struct DownloadQuery {
    /// From the session's folder; empty is the folder itself.
    #[serde(default)]
    path: String,
}

/// A file from one of the caller's Code sessions, or a folder as a zip
/// (`code::files`). A cookie is enough, as for a render: the browser fetches
/// a download by itself. Always an attachment of no particular type, so a
/// project's page never runs on this origin.
async fn session_download(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<PeerAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    axum::extract::Query(query): axum::extract::Query<DownloadQuery>,
) -> Response {
    use crate::code::files::{self, Download};
    let client = match authorise_with(&state, peer.ip(), &headers, false).await {
        Ok(c) => c,
        Err((status, why)) => return refuse(status, why),
    };
    if let Some(r) = missing(&client, Scope::Read) {
        return r;
    }
    let nothing = || refuse(StatusCode::NOT_FOUND, "no such file");
    let Some(core) = state.core.clone() else {
        return nothing();
    };
    let found = tokio::task::spawn_blocking(move || {
        let user = client.user_id.as_deref();
        let session = core.scopes.get(user)?.db.load_code_session(&id)?;
        let distro = session.wsl_distro.as_deref();
        let folder = haruspex_core::wsl_path::session_folder(&session.root, distro)?;
        let root = core.folder_for(user, &folder.to_string_lossy())?;
        files::download(&root, &query.path).map(|found| (root, found))
    })
    .await;
    let (mut response, name) = match found {
        Ok(Ok((_, Download::File { name, file }))) => {
            let file = tokio::fs::File::from_std(file);
            let sent = send_file(file, "application/octet-stream", &headers).await;
            (sent, name)
        }
        Ok(Ok((root, Download::Folder { name, dir }))) => {
            let zip = format!("{name}.zip");
            (send_zip(root, dir, name), zip)
        }
        Ok(Err(e)) => {
            log::warn!("[owner] a download was refused: {e}");
            return nothing();
        }
        Err(_) => return nothing(),
    };
    let as_attachment = format!(
        "attachment; filename*=UTF-8''{}",
        urlencoding::encode(&name)
    );
    if let Ok(v) = as_attachment.parse() {
        response.headers_mut().insert(CONTENT_DISPOSITION, v);
    }
    response
}

/// The zip of `dir`, sent while it is written, so its size doesn't matter
/// and nothing is kept. A browser that stops the download stops the writing;
/// a file that can't be finished breaks the download off.
fn send_zip(root: PathBuf, dir: PathBuf, name: String) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(2);
    tokio::task::spawn_blocking(move || {
        let out = std::io::BufWriter::with_capacity(STREAM_CHUNK, ChannelWriter(tx.clone()));
        let done = crate::code::files::write_zip(&root, &dir, &name, out)
            .and_then(|mut out| std::io::Write::flush(&mut out));
        if let Err(e) = done {
            log::warn!("[owner] a folder's download stopped: {e}");
            let _ = tx.blocking_send(Err(e));
        }
    });
    let chunks = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|chunk| (chunk, rx))
    });
    let mut response = axum::body::Body::from_stream(chunks).into_response();
    let h = response.headers_mut();
    h.insert(
        CONTENT_TYPE,
        "application/zip".parse().expect("static header"),
    );
    h.insert(
        CACHE_CONTROL,
        "private, no-store".parse().expect("static header"),
    );
    h.insert(
        "x-content-type-options",
        "nosniff".parse().expect("static header"),
    );
    response
}

/// Hands what is written to a response's stream, waiting while it is full.
struct ChannelWriter(tokio::sync::mpsc::Sender<std::io::Result<Bytes>>);

impl std::io::Write for ChannelWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .blocking_send(Ok(Bytes::copy_from_slice(bytes)))
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `ready` first, so a client knows it is connected, then every engine event.
/// A reader that falls behind is told `resync-all` and asks for snapshots of
/// the sessions it follows (`session.resync`). The stream ends when the
/// server stops, so an open page never holds a stopping server up; the page
/// reconnects to whatever starts next. It ends too when its browser, holding
/// the session cookie `session`, signs out, or `allowed` says no after a
/// change to who may connect.
fn event_stream(
    rx: broadcast::Receiver<Value>,
    stopping: watch::Receiver<bool>,
    access: AccessWatch,
    session: Option<String>,
    allowed: impl FnMut() -> bool + Send + 'static,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let ready = Some(json!({ "type": "ready" }));
    futures_util::stream::unfold(
        (rx, stopping, access, session, allowed, ready),
        |(mut rx, mut stopping, mut access, session, mut allowed, mut pending)| async move {
            let event = match pending.take() {
                Some(first) => first,
                // In this order: nothing sent after access ended goes out.
                None => tokio::select! {
                    biased;
                    _ = stopping.wait_for(|stop| *stop) => return None,
                    () = access.ended(session.as_deref(), &mut allowed) => return None,
                    next = rx.recv() => match next {
                        Ok(event) => event,
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            json!({ "type": "resync-all" })
                        }
                        Err(broadcast::error::RecvError::Closed) => return None,
                    },
                },
            };
            let state = (rx, stopping, access, session, allowed, pending);
            Some((Ok(sse(&event)), state))
        },
    )
}

fn sse(event: &Value) -> Event {
    Event::default().data(event.to_string())
}

/// `Referrer-Policy: no-referrer` on every page and answer this server or the
/// guest-chat server sends. A link that carried a token or pairing code in
/// its URL must not hand it to whatever site a page links out to.
pub async fn no_referrer(mut res: axum::response::Response) -> axum::response::Response {
    res.headers_mut().insert(
        axum::http::header::REFERRER_POLICY,
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::clients::Scope;

    /// The engine, as the server sees it: answers from a script, events from a
    /// channel the test publishes on.
    struct Stub {
        events: broadcast::Sender<Value>,
        window: std::sync::atomic::AtomicBool,
        reply: Mutex<Result<Value, String>>,
        seen: Mutex<Vec<Value>>,
    }

    impl Dispatch for Stub {
        fn op(&self, op: Value) -> BoxFuture<Result<Value, String>> {
            self.seen.lock_or_recover().push(op);
            let reply = self.reply.lock_or_recover().clone();
            Box::pin(async move { reply })
        }
        fn subscribe(&self) -> broadcast::Receiver<Value> {
            self.events.subscribe()
        }
        fn has_window(&self) -> bool {
            self.window.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// One cached image: `https://example.com/cat.png`, hash `aa…`.
    struct StubImages;

    fn cat_hash() -> String {
        "a".repeat(64)
    }

    fn cat_row() -> ImageRow {
        ImageRow {
            hash: cat_hash(),
            source_url: "https://example.com/cat.png".into(),
            source: "web".into(),
            mime: "image/png".into(),
            width: 2,
            height: 2,
            bytes: 4,
            license: None,
            attribution: None,
            description_url: None,
            embeddable: true,
            created_at: 0,
            last_used_at: 0,
        }
    }

    /// One cached song, `cc…`, the bytes `0123456789`.
    #[derive(Default)]
    struct StubAudio {
        dir: std::sync::OnceLock<crate::test_util::TestDir>,
    }

    fn song_hash() -> String {
        "c".repeat(64)
    }

    impl Audio for StubAudio {
        fn file(&self, _: Option<&str>, hash: &str) -> Option<(String, PathBuf)> {
            if hash != song_hash() {
                return None;
            }
            let dir = self.dir.get_or_init(|| {
                let d = crate::test_util::temp_dir("owner_audio");
                std::fs::write(d.join("song"), b"0123456789").unwrap();
                d
            });
            Some(("audio/mpeg".into(), dir.join("song")))
        }
    }

    impl Images for StubImages {
        fn lookup(&self, _: Option<&str>, urls: &[String]) -> Vec<(String, ImageRow)> {
            urls.iter()
                .filter(|u| *u == "https://example.com/cat.png")
                .map(|u| (u.clone(), cat_row()))
                .collect()
        }
        fn bytes(&self, _: Option<&str>, hash: &str) -> Option<(String, Vec<u8>)> {
            (hash == cat_hash()).then(|| ("image/png".into(), vec![1, 2, 3, 4]))
        }
        fn store(&self, _: Option<&str>, bytes: Vec<u8>) -> Result<StoredImage, String> {
            if !bytes.starts_with(b"\x89PNG") {
                return Err("Image failed to decode".into());
            }
            Ok(StoredImage {
                hash: cat_hash(),
                mime: "image/png".into(),
                width: 2,
                height: 3,
            })
        }
    }

    fn test_tls() -> Arc<rustls::ServerConfig> {
        let names = crate::owner::tls::names_for(Some("box"), &[]);
        let ips = ["127.0.0.1".parse().unwrap()];
        let id =
            crate::owner::tls::generate(&names, &ips, time::OffsetDateTime::now_utc()).unwrap();
        crate::owner::tls::server_config(&id).unwrap()
    }

    #[tokio::test]
    async fn plain_http_is_sent_to_https_and_the_cookie_is_secure() {
        let h = serve().await;
        let port = h.running.port;
        let plain = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let r = plain
            .get(format!("http://127.0.0.1:{port}/app/?a=1"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 308);
        assert_eq!(
            r.headers()[LOCATION],
            format!("https://127.0.0.1:{port}/app/?a=1").as_str()
        );
        let code = h.pairing.issue(&h.token(&[Scope::Read])).unwrap();
        let r = h
            .http
            .post(format!("{}/api/v1/pair", h.base))
            .json(&json!({ "code": code }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let cookie = r.headers()[SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("; Secure"), "{cookie}");
        h.running.stop();
    }

    /// A client that connects and says nothing doesn't stop the next one.
    #[tokio::test]
    async fn a_silent_connection_holds_nobody_up() {
        let h = serve().await;
        let _silent = tokio::net::TcpStream::connect(("127.0.0.1", h.running.port))
            .await
            .unwrap();
        let r = tokio::time::timeout(
            Duration::from_secs(3),
            h.http.get(format!("{}/api/v1/health", h.base)).send(),
        )
        .await
        .expect("held up")
        .unwrap();
        assert_eq!(r.status(), 200);
        h.running.stop();
    }

    struct Harness {
        base: String,
        stub: Arc<Stub>,
        clients: Arc<Clients>,
        pairing: Arc<PairingCodes>,
        trust: Arc<Trust>,
        identity: Arc<InstanceIdentity>,
        running: Running,
        http: reqwest::Client,
        _web: crate::test_util::TestDir,
    }

    async fn serve() -> Harness {
        serve_with(None).await
    }

    async fn serve_with(users: Option<Arc<crate::owner::users::Users>>) -> Harness {
        serve_behind(users, Default::default()).await
    }

    async fn serve_behind(
        users: Option<Arc<crate::owner::users::Users>>,
        trusted_proxies: Arc<crate::owner::forwarded::TrustedProxies>,
    ) -> Harness {
        serve_full(users, trusted_proxies, None).await
    }

    async fn serve_full(
        users: Option<Arc<crate::owner::users::Users>>,
        trusted_proxies: Arc<crate::owner::forwarded::TrustedProxies>,
        tasks: Option<crate::tasks::BackgroundTasks>,
    ) -> Harness {
        let (events, _) = broadcast::channel(4);
        let stub = Arc::new(Stub {
            events,
            window: std::sync::atomic::AtomicBool::new(true),
            reply: Mutex::new(Ok(json!({ "started": true }))),
            seen: Mutex::new(Vec::new()),
        });
        let clients = Arc::new(Clients::in_memory());
        let pairing = Arc::new(PairingCodes::default());
        let trust = Arc::new(Trust::default());
        let identity = Arc::new(InstanceIdentity {
            id: "6f9619ff-8b86-4011-b42d-00c04fc964ff".into(),
            name: "desk-pc".into(),
        });
        let web = crate::test_util::temp_dir("owner_web");
        std::fs::create_dir_all(web.join("assets")).unwrap();
        std::fs::write(web.join("index.html"), "<!doctype html><title>web</title>").unwrap();
        std::fs::write(web.join("assets/app-1.js"), "console.log(1)").unwrap();
        let services = Services {
            dispatch: stub.clone(),
            images: Arc::new(StubImages),
            audio: Arc::new(StubAudio::default()),
            clients: clients.clone(),
            pairing: pairing.clone(),
            web_root: Some(web.to_path_buf()),
            trust: trust.clone(),
            identity: identity.clone(),
            core_api: None,
            owner_access: true,
            users,
            trusted_proxies,
            metrics: None,
            preview: None,
            tasks,
        };
        let running = start(services, 0, false, test_tls()).await.unwrap();
        Harness {
            base: format!("https://127.0.0.1:{}", running.port),
            stub,
            clients,
            pairing,
            trust,
            identity,
            running,
            // Our own certificate: the owner's browser accepts it once.
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .danger_accept_invalid_certs(true)
                .build()
                .unwrap(),
            _web: web,
        }
    }

    impl Harness {
        fn token(&self, scopes: &[Scope]) -> String {
            self.clients.create("Test", scopes, None).unwrap().1
        }

        async fn op(&self, token: &str, body: Value) -> reqwest::Response {
            self.http
                .post(format!("{}/api/v1/op", self.base))
                .bearer_auth(token)
                .json(&body)
                .send()
                .await
                .unwrap()
        }
    }

    #[tokio::test]
    async fn a_page_finds_and_shows_the_desktops_cached_images() {
        let h = serve().await;
        let token = h.token(&[Scope::Read]);
        let r = h
            .http
            .post(format!("{}/api/v1/images", h.base))
            .bearer_auth(&token)
            .json(
                &json!({ "urls": ["https://example.com/cat.png", "https://example.com/dog.png"] }),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let body: Value = r.json().await.unwrap();
        let images = body["images"].as_object().unwrap();
        assert_eq!(images.len(), 1);
        assert_eq!(images["https://example.com/cat.png"]["hash"], cat_hash());

        let r = h
            .http
            .get(format!("{}/api/v1/image/{}", h.base, cat_hash()))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()[CONTENT_TYPE], "image/png");
        assert_eq!(r.bytes().await.unwrap().as_ref(), &[1, 2, 3, 4]);

        for bad in ["b".repeat(64), "..%2Fsecret".into(), "short".into()] {
            let r = h
                .http
                .get(format!("{}/api/v1/image/{bad}", h.base))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 404, "{bad}");
        }
        h.running.stop();
    }

    #[tokio::test]
    async fn audio_is_served_whole_or_by_range_to_a_device() {
        let h = serve().await;
        let url = format!("{}/api/v1/audio/{}", h.base, song_hash());
        assert_eq!(h.http.get(&url).send().await.unwrap().status(), 401);
        let token = h.token(&[Scope::Read]);
        let cookie = format!("{OWNER_COOKIE}={token}");

        let r = h
            .http
            .get(&url)
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()[CONTENT_TYPE], "audio/mpeg");
        assert_eq!(r.headers()[ACCEPT_RANGES], "bytes");
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"0123456789");

        let r = h
            .http
            .get(&url)
            .header(COOKIE, &cookie)
            .header(RANGE, "bytes=2-4")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(r.headers()[CONTENT_RANGE], "bytes 2-4/10");
        assert_eq!(r.bytes().await.unwrap().as_ref(), b"234");

        let r = h
            .http
            .get(&url)
            .header(COOKIE, &cookie)
            .header(RANGE, "bytes=50-")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 416);

        let other = format!("{}/api/v1/audio/{}", h.base, "d".repeat(64));
        let r = h
            .http
            .get(&other)
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);
        h.running.stop();
    }

    #[tokio::test]
    async fn a_finished_render_streams_whole_or_by_range_to_a_device() {
        use crate::tasks::{BackgroundTasks, TaskFollower, TaskKind, TaskPatch, TaskState};
        let wd = crate::test_util::temp_dir("owner_render");
        let file = wd.join("a.mp4");
        // Bigger than one chunk, so the stream runs more than once.
        let body: Vec<u8> = (0..STREAM_CHUNK * 2 + 10)
            .map(|i| (i % 251) as u8)
            .collect();
        std::fs::write(&file, &body).unwrap();
        let tasks = BackgroundTasks::new(None, Arc::new(|_, _| {}), Arc::new(|_| {}));
        let id = tasks
            .create(
                TaskKind::VideoRender,
                "chat:test",
                "Rendering a",
                TaskFollower::Rust,
                json!({ "workingDir": wd.to_string_lossy() }),
            )
            .id;
        tasks
            .update(
                &id,
                TaskPatch {
                    state: Some(TaskState::Done),
                    result: Some(json!({
                        "path": "a.mp4",
                        "absPath": file.to_string_lossy(),
                        "check": null
                    })),
                    ..Default::default()
                },
            )
            .unwrap();
        let h = serve_full(None, Default::default(), Some(tasks)).await;
        let url = format!("{}/api/v1/task/{id}/file", h.base);
        assert_eq!(h.http.get(&url).send().await.unwrap().status(), 401);
        let cookie = format!("{OWNER_COOKIE}={}", h.token(&[Scope::Read]));

        let r = h
            .http
            .get(&url)
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()[CONTENT_TYPE], "video/mp4");
        assert_eq!(r.headers()[ACCEPT_RANGES], "bytes");
        assert_eq!(r.bytes().await.unwrap().as_ref(), body.as_slice());

        let r = h
            .http
            .get(&url)
            .header(COOKIE, &cookie)
            .header(RANGE, "bytes=100-199")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        let total = body.len();
        assert_eq!(
            r.headers()[CONTENT_RANGE],
            format!("bytes 100-199/{total}").as_str()
        );
        assert_eq!(r.bytes().await.unwrap().as_ref(), &body[100..200]);

        let r = h
            .http
            .get(&url)
            .header(COOKIE, &cookie)
            .header(RANGE, "bytes=-10")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 206);
        assert_eq!(r.bytes().await.unwrap().as_ref(), &body[total - 10..]);

        let r = h
            .http
            .get(&url)
            .header(COOKIE, &cookie)
            .header(RANGE, format!("bytes={total}-"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 416);

        let other = format!("{}/api/v1/task/nope/file", h.base);
        let r = h
            .http
            .get(&other)
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);
        h.running.stop();
    }

    #[tokio::test]
    async fn no_task_registry_means_no_render_file() {
        let h = serve().await;
        let cookie = format!("{OWNER_COOKIE}={}", h.token(&[Scope::Read]));
        let url = format!("{}/api/v1/task/x/file", h.base);
        let r = h
            .http
            .get(&url)
            .header(COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);
        h.running.stop();
    }

    #[tokio::test]
    async fn a_driving_device_uploads_a_picture_bigger_than_an_operation() {
        let h = serve().await;
        let url = format!("{}/api/v1/upload", h.base);
        // Past the 64 KB the other routes take, as a photo is.
        let mut png = b"\x89PNG".to_vec();
        png.resize(MAX_BODY_BYTES * 4, 0);
        let r = h.http.post(&url).body(png.clone()).send().await.unwrap();
        assert_eq!(r.status(), 401);
        let reader = h.token(&[Scope::Read]);
        let r = h
            .http
            .post(&url)
            .bearer_auth(&reader)
            .body(png.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);

        let driver = h.token(&[Scope::Drive]);
        let r = h
            .http
            .post(&url)
            .bearer_auth(&driver)
            .body(png)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["hash"], cat_hash());
        assert_eq!(body["mime"], "image/png");

        let r = h
            .http
            .post(&url)
            .bearer_auth(&driver)
            .body("not a picture")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 422);
        let r = h
            .http
            .post(&url)
            .bearer_auth(&driver)
            .body(vec![0u8; MAX_UPLOAD_BYTES + 1])
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 413);
        h.running.stop();
    }

    #[tokio::test]
    async fn a_refused_upload_at_the_cap_still_gets_its_answer() {
        let h = serve().await;
        let url = format!("{}/api/v1/upload", h.base);
        let photo = vec![0u8; MAX_UPLOAD_BYTES];
        let r = h.http.post(&url).body(photo.clone()).send().await.unwrap();
        assert_eq!(r.status(), 401);
        let reader = h.token(&[Scope::Read]);
        let r = h
            .http
            .post(&url)
            .bearer_auth(&reader)
            .body(photo)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
        h.running.stop();
    }

    #[tokio::test]
    async fn an_image_needs_a_device_but_not_the_header() {
        let h = serve().await;
        let url = format!("{}/api/v1/image/{}", h.base, cat_hash());
        let r = h.http.get(&url).send().await.unwrap();
        assert_eq!(r.status(), 401);
        // The web page's cookie, as an <img> sends it: no X-Haruspex.
        let token = h.token(&[Scope::Read]);
        let r = h
            .http
            .get(&url)
            .header(COOKIE, format!("{OWNER_COOKIE}={token}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        // The lookup is an ordinary call: a cookie alone isn't enough there.
        let r = h
            .http
            .post(format!("{}/api/v1/images", h.base))
            .header(COOKIE, format!("{OWNER_COOKIE}={token}"))
            .json(&json!({ "urls": [] }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
        h.running.stop();
    }

    #[tokio::test]
    async fn health_is_open_and_the_rest_needs_a_token() {
        let h = serve().await;
        let r = h
            .http
            .get(format!("{}/api/v1/health", h.base))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["referrer-policy"], "no-referrer");
        let body: Value = r.json().await.unwrap();
        assert_eq!(body["instanceId"], h.identity.id);
        assert_eq!(body["name"], h.identity.name);
        let r = h.op("", json!({ "type": "sessions.list" })).await;
        assert_eq!(r.status(), 401);
        // A refusal carries it too: every response does.
        assert_eq!(r.headers()["referrer-policy"], "no-referrer");
        let r = h.op("hsx_nope", json!({ "type": "sessions.list" })).await;
        assert_eq!(r.status(), 401);
        let r = h
            .http
            .get(format!("{}/api/v1/events", h.base))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401);
        assert!(h.stub.seen.lock_or_recover().is_empty());
        h.running.stop();
    }

    #[tokio::test]
    async fn an_operation_reaches_the_engine_and_its_answer_comes_back() {
        let h = serve().await;
        let token = h.token(&Scope::ALL);
        let r = h
            .op(
                &token,
                json!({ "type": "session.send", "id": "s1", "text": "hi" }),
            )
            .await;
        assert_eq!(r.status(), 200);
        let body: Value = r.json().await.unwrap();
        assert_eq!(body, json!({ "value": { "started": true } }));
        assert_eq!(h.stub.seen.lock_or_recover()[0]["text"], "hi");
        h.running.stop();
    }

    #[tokio::test]
    async fn each_operation_needs_its_scope() {
        let h = serve().await;
        let reader = h.token(&[Scope::Read]);
        assert_eq!(
            h.op(&reader, json!({ "type": "sessions.list" }))
                .await
                .status(),
            200
        );
        let r = h
            .op(
                &reader,
                json!({ "type": "session.send", "id": "s1", "text": "x" }),
            )
            .await;
        assert_eq!(r.status(), 403);
        let r = h
            .op(
                &reader,
                json!({ "type": "prompts.answer", "promptId": "main:1" }),
            )
            .await;
        assert_eq!(r.status(), 403);
        let driver = h.token(&[Scope::Drive]);
        let r = h
            .http
            .get(format!("{}/api/v1/events", h.base))
            .bearer_auth(&driver);
        assert_eq!(r.send().await.unwrap().status(), 403);
        // Only the one that was allowed reached the engine.
        assert_eq!(h.stub.seen.lock_or_recover().len(), 1);
        h.running.stop();
    }

    #[tokio::test]
    async fn an_unknown_operation_or_a_bad_body_is_refused() {
        let h = serve().await;
        let token = h.token(&Scope::ALL);
        assert_eq!(
            h.op(&token, json!({ "type": "session.explode" }))
                .await
                .status(),
            400
        );
        let r = h
            .http
            .post(format!("{}/api/v1/op", h.base))
            .bearer_auth(&token)
            .body("not json")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400);
        let big = "x".repeat(MAX_BODY_BYTES + 1);
        let r = h
            .op(
                &token,
                json!({ "type": "session.send", "id": "s", "text": big }),
            )
            .await;
        assert_eq!(r.status(), 413);
        h.running.stop();
    }

    #[tokio::test]
    async fn engine_refusals_keep_their_meaning() {
        let h = serve().await;
        let token = h.token(&Scope::ALL);
        let cases = [
            ("session s is not open: open it first", 409),
            ("no answer from the window in 10s", 504),
            ("the engine is off", 503),
        ];
        for (error, status) in cases {
            *h.stub.reply.lock_or_recover() = Err(error.into());
            let r = h
                .op(&token, json!({ "type": "session.get", "id": "s" }))
                .await;
            assert_eq!(r.status(), status, "{error}");
            let body: Value = r.json().await.unwrap();
            assert_eq!(body["error"], error);
        }
        h.running.stop();
    }

    #[tokio::test]
    async fn a_page_on_another_site_is_refused() {
        let h = serve().await;
        let token = h.token(&Scope::ALL);
        let r = h
            .http
            .post(format!("{}/api/v1/op", h.base))
            .bearer_auth(&token)
            .header("Origin", "http://evil.example")
            .json(&json!({ "type": "sessions.list" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 403);
        // Its own origin is fine.
        let own = h.base.clone();
        let r = h
            .http
            .post(format!("{}/api/v1/op", h.base))
            .bearer_auth(&token)
            .header("Origin", own)
            .json(&json!({ "type": "sessions.list" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        h.running.stop();
    }

    #[tokio::test]
    async fn guessing_tokens_gets_throttled() {
        let h = serve().await;
        let good = h.token(&Scope::ALL);
        // One stale token, brought over and over, is one failure.
        for _ in 0..THROTTLE_FAILURES * 2 {
            let r = h.op("hsx_stale", json!({ "type": "sessions.list" })).await;
            assert_eq!(r.status(), 401);
        }
        for i in 1..THROTTLE_FAILURES {
            let r = h
                .op(&format!("hsx_guess{i}"), json!({ "type": "sessions.list" }))
                .await;
            assert_eq!(r.status(), 401);
        }
        let r = h.op("hsx_guess", json!({ "type": "sessions.list" })).await;
        assert_eq!(r.status(), 429);
        // Even the right token waits out the minute from that address.
        let r = h.op(&good, json!({ "type": "sessions.list" })).await;
        assert_eq!(r.status(), 429);
        h.running.stop();
    }

    /// Behind a trusted proxy, each client is throttled on its own address.
    #[tokio::test]
    async fn behind_a_proxy_each_client_is_throttled_apart() {
        use crate::owner::forwarded::TrustedProxies;
        let proxy = TrustedProxies::parse_one("127.0.0.1").unwrap();
        let h = serve_behind(None, Arc::new(TrustedProxies::new(vec![proxy]))).await;
        let good = h.token(&Scope::ALL);
        let op_from = |client: &'static str, token: String| {
            h.http
                .post(format!("{}/api/v1/op", h.base))
                .bearer_auth(token)
                .header("X-Forwarded-For", client)
                .json(&json!({ "type": "sessions.list" }))
                .send()
        };
        for i in 0..THROTTLE_FAILURES {
            let r = op_from("198.51.100.4", format!("hsx_guess{i}"))
                .await
                .unwrap();
            assert_eq!(r.status(), 401);
        }
        let r = op_from("198.51.100.4", good.clone()).await.unwrap();
        assert_eq!(r.status(), 429);
        // Another client behind the same proxy isn't held up.
        let r = op_from("198.51.100.5", good.clone()).await.unwrap();
        assert_eq!(r.status(), 200);
        // Nor is the proxy's own address.
        let r = h.op(&good, json!({ "type": "sessions.list" })).await;
        assert_eq!(r.status(), 200);
        h.running.stop();
    }

    #[tokio::test]
    async fn asking_with_no_token_is_not_a_guess() {
        let h = serve().await;
        let good = h.token(&Scope::ALL);
        let bare = || {
            h.http
                .post(format!("{}/api/v1/op", h.base))
                .header("X-Haruspex", "1")
                .json(&json!({ "type": "sessions.list" }))
                .send()
        };
        for _ in 0..THROTTLE_FAILURES * 2 {
            assert_eq!(bare().await.unwrap().status(), 401);
        }
        let r = h.op(&good, json!({ "type": "sessions.list" })).await;
        assert_ne!(r.status(), 429);
        h.running.stop();
    }

    /// Read SSE `data:` lines until `n` events have come, or time runs out.
    async fn read_events(r: reqwest::Response, n: usize) -> Vec<Value> {
        let mut out = Vec::new();
        let mut buf = String::new();
        let mut stream = r.bytes_stream();
        use futures_util::StreamExt;
        let deadline = tokio::time::sleep(Duration::from_secs(5));
        tokio::pin!(deadline);
        while out.len() < n {
            tokio::select! {
                chunk = stream.next() => {
                    let Some(Ok(chunk)) = chunk else { break };
                    buf.push_str(&String::from_utf8_lossy(&chunk));
                    while let Some(i) = buf.find("\n\n") {
                        let frame: String = buf.drain(..i + 2).collect();
                        for line in frame.lines() {
                            if let Some(data) = line.strip_prefix("data:") {
                                out.push(serde_json::from_str(data.trim()).unwrap());
                            }
                        }
                    }
                }
                _ = &mut deadline => break,
            }
        }
        out
    }

    #[tokio::test]
    async fn events_stream_after_ready() {
        let h = serve().await;
        let token = h.token(&[Scope::Read]);
        let r = h
            .http
            .get(format!("{}/api/v1/events", h.base))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let stub = h.stub.clone();
        tokio::spawn(async move {
            // After the subscriber exists.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = stub
                .events
                .send(json!({ "seq": 1, "type": "status", "sessionId": "s" }));
        });
        let got = read_events(r, 2).await;
        assert_eq!(got[0]["type"], "ready");
        assert_eq!(got[1]["type"], "status");
        h.running.stop();
    }

    #[tokio::test]
    async fn a_reader_that_falls_behind_is_told_to_resync() {
        let h = serve().await;
        let token = h.token(&[Scope::Read]);
        let r = h
            .http
            .get(format!("{}/api/v1/events", h.base))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        let stub = h.stub.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            // Capacity 4: ten at once overflow before the stream reads.
            for seq in 0..10 {
                let _ = stub.events.send(json!({ "seq": seq, "type": "live" }));
            }
        });
        let got = read_events(r, 3).await;
        assert!(got.iter().any(|e| e["type"] == "resync-all"), "{got:?}");
        h.running.stop();
    }

    /// Pair with a fresh device; the cookie to send back.
    async fn paired(h: &Harness, scopes: &[Scope]) -> String {
        let token = h.token(scopes);
        let code = h.pairing.issue(&token).unwrap();
        let r = h
            .http
            .post(format!("{}/api/v1/pair", h.base))
            .json(&json!({ "code": code }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let set = r.headers()[SET_COOKIE].to_str().unwrap().to_string();
        assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"));
        set.split(';').next().unwrap().to_string()
    }

    #[tokio::test]
    async fn a_pairing_code_buys_a_cookie_once() {
        let h = serve().await;
        let token = h.token(&Scope::ALL);
        let code = h.pairing.issue(&token).unwrap();
        let pair = || {
            h.http
                .post(format!("{}/api/v1/pair", h.base))
                .json(&json!({ "code": code }))
                .send()
        };
        let r = pair().await.unwrap();
        assert_eq!(r.status(), 200);
        assert!(r.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("; Secure"));
        assert_eq!(pair().await.unwrap().status(), 401);
        h.running.stop();
    }

    #[tokio::test]
    async fn with_no_window_the_events_route_says_so_once() {
        // A page stops following on 404; an empty stream that closes at once
        // had it list the window's prompts again every few seconds. (With no
        // core API in this harness, the handler sits at `/api/v1/events`.)
        let h = serve().await;
        let token = h.token(&Scope::ALL);
        let events = || {
            h.http
                .get(format!("{}/api/v1/events", h.base))
                .bearer_auth(&token)
                .send()
        };
        h.stub
            .window
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(events().await.unwrap().status(), 404);
        h.stub
            .window
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(events().await.unwrap().status(), 200);
        h.running.stop();
    }

    #[tokio::test]
    async fn a_page_signed_in_through_core_reaches_the_owner_routes() {
        // The page redeems its pairing link at core's `/api/v1/auth/session`
        // and holds `__Host-haruspex_session`; the window's prompts (`/api/v1/op`,
        // `/api/v1/op/events`) must take it as they take `__Host-haruspex_owner`.
        let h = serve().await;
        let token = h.token(&Scope::ALL);
        let op = |cookie: String| {
            h.http
                .post(format!("{}/api/v1/op", h.base))
                .header(COOKIE, cookie)
                .header("X-Haruspex", "1")
                .json(&json!({ "type": "sessions.list" }))
                .send()
        };
        assert_ne!(
            op(format!("{SESSION_COOKIE}={token}"))
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            op(format!("{SESSION_COOKIE}=nope")).await.unwrap().status(),
            401
        );
        h.running.stop();
    }

    #[tokio::test]
    async fn a_cookie_needs_the_header_and_its_own_origin() {
        let h = serve().await;
        let cookie = paired(&h, &Scope::ALL).await;
        let send = |header: bool, origin: Option<&str>| {
            let mut req = h
                .http
                .post(format!("{}/api/v1/op", h.base))
                .header("Cookie", cookie.clone())
                .json(&json!({ "type": "sessions.list" }));
            if header {
                req = req.header("X-Haruspex", "1");
            }
            if let Some(o) = origin {
                req = req.header("Origin", o.to_string());
            }
            req.send()
        };
        // The cookie alone, as a forged form or fetch from elsewhere would send it.
        assert_eq!(send(false, None).await.unwrap().status(), 403);
        assert_eq!(send(true, None).await.unwrap().status(), 200);
        let own = h.base.clone();
        assert_eq!(send(true, Some(&own)).await.unwrap().status(), 200);
        let other = send(true, Some("http://evil.example")).await.unwrap();
        assert_eq!(other.status(), 403);
        h.running.stop();
    }

    #[tokio::test]
    async fn logging_out_clears_the_cookie() {
        let h = serve().await;
        let r = h
            .http
            .post(format!("{}/api/v1/logout", h.base))
            .send()
            .await
            .unwrap();
        assert!(r.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0"));
        h.running.stop();
    }

    #[tokio::test]
    async fn the_web_client_is_served_with_its_policy() {
        let h = serve().await;
        let r = h.http.get(format!("{}/", h.base)).send().await.unwrap();
        assert_eq!(r.status(), 302);
        assert_eq!(r.headers()[LOCATION], "/app/");
        for page in ["/app/", "/app/session/s1"] {
            let r = h
                .http
                .get(format!("{}{page}", h.base))
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 200, "{page}");
            assert!(r.headers()[CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("frame-ancestors 'none'"));
            assert_eq!(r.headers()[CACHE_CONTROL], "no-cache");
            assert!(r.text().await.unwrap().contains("<title>web</title>"));
        }
        let get = |path: &str| h.http.get(format!("{}{path}", h.base)).send();
        let js = get("/app/assets/app-1.js").await.unwrap();
        assert_eq!(js.status(), 200);
        assert!(js.headers()[CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/javascript"));
        assert_eq!(get("/app/assets/gone.js").await.unwrap().status(), 404);
        assert_eq!(get("/app/%2e%2e/secret.txt").await.unwrap().status(), 404);
        h.running.stop();
    }

    #[test]
    fn a_path_cannot_leave_the_web_folder() {
        assert_eq!(
            safe_relative("assets/a.js"),
            Some(PathBuf::from("assets/a.js"))
        );
        assert_eq!(safe_relative(""), Some(PathBuf::new()));
        assert_eq!(safe_relative("../x"), None);
        assert_eq!(safe_relative("a/../../x"), None);
        assert_eq!(safe_relative("/etc/passwd"), None);
        assert_eq!(safe_relative("a\\..\\x"), None);
    }

    #[tokio::test]
    async fn a_trusted_computer_needs_no_token_but_does_need_the_header_and_our_name() {
        use crate::owner::trust::{AccessMode, OwnerAccess};
        let h = serve().await;
        h.trust.set(OwnerAccess {
            mode: AccessMode::Trusted,
            trusted_hosts: vec!["127.0.0.1".into()],
            extra_host: None,
            trusted_settings: false,
        });
        let send = |header: bool, host: Option<&str>| {
            let mut req = h
                .http
                .post(format!("{}/api/v1/op", h.base))
                .json(&json!({ "type": "session.send", "id": "s", "text": "hi" }));
            if header {
                req = req.header("X-Haruspex", "1");
            }
            if let Some(host) = host {
                req = req.header("Host", host.to_string());
            }
            req.send()
        };
        assert_eq!(send(true, None).await.unwrap().status(), 200, "all scopes");
        assert_eq!(send(false, None).await.unwrap().status(), 403);
        let rebound = send(true, Some("evil.example:8788")).await.unwrap();
        assert_eq!(rebound.status(), 403);
        // Back to tokens only: the same request is refused.
        h.trust.set(OwnerAccess::default());
        assert_eq!(send(true, None).await.unwrap().status(), 401);
        h.running.stop();
    }

    #[tokio::test]
    async fn a_trusted_computer_changes_settings_only_when_let() {
        use crate::owner::trust::{AccessMode, OwnerAccess};
        let h = serve().await;
        let access = |trusted_settings| OwnerAccess {
            mode: AccessMode::Lan,
            trusted_settings,
            ..Default::default()
        };
        let get = || {
            h.http
                .post(format!("{}/api/v1/op", h.base))
                .header("X-Haruspex", "1")
                .json(&json!({ "type": "settings.get" }))
                .send()
        };
        h.trust.set(access(false));
        assert_eq!(get().await.unwrap().status(), 403);
        // Everything else a trusted computer could do, it still can.
        let r = h
            .http
            .post(format!("{}/api/v1/op", h.base))
            .header("X-Haruspex", "1")
            .json(&json!({ "type": "session.send", "id": "s", "text": "hi" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        h.trust.set(access(true));
        assert_eq!(get().await.unwrap().status(), 200);
        h.running.stop();
    }

    #[tokio::test]
    async fn on_a_server_with_users_everyone_signs_in_as_someone() {
        use crate::owner::trust::{AccessMode, OwnerAccess};
        let users = Arc::new(crate::owner::users::Users::new(
            crate::db::InstanceDb::open_in_memory(),
        ));
        let h = serve_with(Some(users.clone())).await;
        h.trust.set(OwnerAccess {
            mode: AccessMode::Lan,
            trusted_settings: true,
            ..Default::default()
        });
        let op = |token: Option<String>, kind: &str| {
            let mut req = h
                .http
                .post(format!("{}/api/v1/op", h.base))
                .header("X-Haruspex", "1")
                .json(&json!({ "type": kind, "id": "s", "text": "hi" }));
            if let Some(t) = token {
                req = req.bearer_auth(t);
            }
            req.send()
        };
        // No users yet: the trusted network gets in, as ever.
        assert_eq!(op(None, "session.send").await.unwrap().status(), 200);

        let ann = users.add("ann", "long enough", true).unwrap();
        let bob = users.add("bob", "long enough", false).unwrap();
        // Now nobody is somebody: the trusted network is refused.
        assert_eq!(op(None, "session.send").await.unwrap().status(), 401);

        // A device that belongs to nobody gets nothing.
        let unowned = h.token(&Scope::ALL);
        assert_eq!(
            op(Some(unowned), "session.send").await.unwrap().status(),
            401
        );
        // A non-admin's device keeps all but Settings; an admin's keeps it.
        let bobs = h
            .clients
            .create("Bob's", &Scope::ALL, Some(&bob.id))
            .unwrap()
            .1;
        assert_eq!(
            op(Some(bobs.clone()), "session.send")
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(op(Some(bobs), "settings.get").await.unwrap().status(), 403);
        let anns = h
            .clients
            .create("Ann's", &Scope::ALL, Some(&ann.id))
            .unwrap()
            .1;
        assert_eq!(op(Some(anns), "settings.get").await.unwrap().status(), 200);

        // A browser signed in with a password, as its cookie carries it.
        let (bob_login, _) = users.sign_in("bob", "long enough").unwrap();
        let r = h
            .http
            .post(format!("{}/api/v1/op", h.base))
            .header("X-Haruspex", "1")
            .header("Cookie", format!("__Host-haruspex_session={bob_login}"))
            .json(&json!({ "type": "session.send", "id": "s", "text": "hi" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(
            op(Some(bob_login), "settings.get").await.unwrap().status(),
            403
        );
        h.running.stop();
    }

    #[tokio::test]
    async fn anyone_on_the_network_includes_this_computer() {
        use crate::owner::trust::{AccessMode, OwnerAccess};
        let h = serve().await;
        h.trust.set(OwnerAccess {
            mode: AccessMode::Lan,
            ..Default::default()
        });
        let r = h
            .http
            .get(format!("{}/api/v1/events", h.base))
            .header("X-Haruspex", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        h.running.stop();
    }

    /// Settings restarts the server on a new port or network. With a web page
    /// following events, the old one must still let go of the port at once.
    #[tokio::test]
    async fn a_restart_on_the_same_port_works_with_a_page_following_events() {
        let h = serve().await;
        let token = h.token(&[Scope::Read]);
        let stream = h
            .http
            .get(format!("{}/api/v1/events", h.base))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(stream.status(), 200);
        let port = h.running.port;
        h.running.shutdown().await;
        let services = Services {
            dispatch: h.stub.clone(),
            images: Arc::new(StubImages),
            audio: Arc::new(StubAudio::default()),
            clients: h.clients.clone(),
            pairing: h.pairing.clone(),
            web_root: None,
            trust: h.trust.clone(),
            identity: h.identity.clone(),
            core_api: None,
            owner_access: true,
            users: None,
            trusted_proxies: Default::default(),
            metrics: None,
            preview: None,
            tasks: None,
        };
        let again = start(services, port, false, test_tls()).await;
        assert!(again.is_ok(), "{:?}", again.err());
        // And the page's stream ended rather than hanging on a dead server.
        let ended = tokio::time::timeout(Duration::from_secs(3), stream.bytes()).await;
        assert!(ended.is_ok(), "the old event stream never ended");
        again.unwrap().shutdown().await;
    }

    /// With a metrics token, the server answers `/api/v1/metrics` to it
    /// alone, and counts what it answers; a device token doesn't read it.
    #[tokio::test]
    async fn metrics_answer_their_own_token() {
        struct NoSamples;
        impl crate::owner::metrics::Source for NoSamples {
            fn samples(&self) -> BoxFuture<Vec<crate::owner::metrics::Sample>> {
                Box::pin(async { Vec::new() })
            }
        }
        let h = serve().await;
        let device = h.token(&Scope::ALL);
        h.running.shutdown().await;
        let token = "a-scraper-token-0123456789";
        let metrics = crate::owner::metrics::Metrics::new(token, Arc::new(NoSamples)).unwrap();
        let services = Services {
            dispatch: h.stub.clone(),
            images: Arc::new(StubImages),
            audio: Arc::new(StubAudio::default()),
            clients: h.clients.clone(),
            pairing: h.pairing.clone(),
            web_root: None,
            trust: h.trust.clone(),
            identity: h.identity.clone(),
            core_api: None,
            owner_access: true,
            users: None,
            trusted_proxies: Default::default(),
            metrics: Some(Arc::new(metrics)),
            preview: None,
            tasks: None,
        };
        let running = start(services, 0, false, test_tls()).await.unwrap();
        let base = format!("https://127.0.0.1:{}", running.port);
        let url = format!("{base}/api/v1/metrics");
        let health = h.http.get(format!("{base}/api/v1/health")).send();
        assert_eq!(health.await.unwrap().status(), 200);
        let r = h.http.get(&url).bearer_auth(&device).send().await.unwrap();
        assert_eq!(r.status(), 401, "a device token doesn't read metrics");
        let r = h.http.get(&url).bearer_auth(token).send().await.unwrap();
        assert_eq!(r.status(), 200);
        let body = r.text().await.unwrap();
        assert!(body.contains("haruspex_http_requests_total{code=\"2xx\"} 1\n"));
        assert!(body.contains("haruspex_http_auth_failures_total 1\n"));
        running.shutdown().await;
    }

    #[tokio::test]
    async fn a_stopped_server_stops_answering() {
        let h = serve().await;
        h.running.stop();
        let mut closed = false;
        for _ in 0..50 {
            if h.http
                .get(format!("{}/api/v1/health", h.base))
                .send()
                .await
                .is_err()
            {
                closed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(closed);
    }
}
