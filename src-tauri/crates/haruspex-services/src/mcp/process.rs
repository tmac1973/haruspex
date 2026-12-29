//! Supervising MCP server child processes.
//!
//! Lifecycle before protocol. For a desktop app the servers that matter are
//! local stdio children, and lifecycle is the part that actually bites: a
//! crashed server that leaves the UI claiming "connected", a child that
//! outlives the app, a hang that never resolves. This module owns all of that
//! so Phase 03 can be about negotiation and nothing else.
//!
//! **Built around rmcp's transport, not a hand-rolled spawn.** rmcp's
//! [`TokioChildProcess`] spawns the child itself and owns its stdin/stdout —
//! those pipes *are* the protocol transport. The supervisor is therefore built
//! around that type, which shapes two things:
//!
//! - Only stderr is ours to read. stdout belongs to the transport.
//! - The child handle is not exposed, so `try_wait()` is unavailable. Exit is
//!   detected by **stderr reaching EOF**, which happens when the process dies.
//!   The tradeoff is that we log the child's own last words rather than a
//!   numeric exit status, and the log tail is what the UI shows anyway.
//!
//! **Ready means the protocol answered.** Not "the process is alive" — a server
//! that launches and then never speaks is exactly the failure a status dot must
//! not call healthy. `start` spawns the child and then negotiates; only a
//! completed negotiation reaches `Ready`, and the handle records which protocol
//! era and version it settled on. A server that never answers is killed at
//! [`timing::NEGOTIATION_DEADLINE`].
//!
//! Hangs *after* negotiation are a different failure, and per-request:
//! [`McpSupervisor::record_timeout`] fails one request but breaks the server
//! after three in a row.
//!
//! **Nothing auto-restarts.** A server that crashes on startup would spin
//! forever, burning CPU and filling the log ring. Restart is a user action.

use crate::sync_util::LockExt;
use log::{info, warn};
use rmcp::transport::TokioChildProcess;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Mutex;

use super::client::McpSession;
use super::companion::CompanionStatus;
use super::types::{McpCallOutcome, McpConnectionInfo, McpProtocolEra, McpToolDescriptor};
use crate::orphans::{self, RunningServer};
use crate::sidecar_util::{new_log_buffer, push_log, LogBuffer, SidecarStatus};
use std::path::Path;

pub mod timing {
    use std::time::Duration;

    /// How long a freshly spawned server has to complete MCP negotiation
    /// before it is killed and reported broken.
    ///
    /// Generous, because it covers rmcp's own 10s `server/discover` probe
    /// timeout plus the legacy `initialize` handshake that follows it — a
    /// silent legacy server spends the full probe timeout before the fallback
    /// even starts. Shorter than this and a legitimately slow legacy server
    /// would look dead.
    pub const NEGOTIATION_DEADLINE: Duration = Duration::from_secs(20);

    /// Upper bound on the whole stop sequence. Deliberately longer than the
    /// 3s rmcp spends waiting inside `graceful_shutdown` before it kills, so
    /// the graceful path gets to finish; if it does not, dropping the handle
    /// kills the child anyway.
    pub const STOP_GRACE: Duration = Duration::from_secs(5);
}

/// Consecutive request timeouts before a server is declared broken. One
/// timeout is a slow tool; three in a row is a server that has stopped
/// answering. Phase 03 feeds this from real requests.
pub const MAX_CONSECUTIVE_TIMEOUTS: u32 = 3;

/// Log lines quoted into an `Error` status. Enough to show the cause, short
/// enough to sit in a settings row.
const ERROR_TAIL_LINES: usize = 5;

/// Marks a line Haruspex wrote, as opposed to one the server printed.
///
/// A server's own output answers "what is this program saying"; it cannot
/// answer "what did we ask it to do", which is the question someone opens the
/// log for. Both go in one buffer so the two interleave in time order, and the
/// prefix is what lets the viewer show ours alone.
pub const APP_LOG_PREFIX: &str = "[haruspex]";

/// Everything needed to spawn — and later respawn — one server.
///
/// Phase 04 builds these from catalog entries and user configuration; nothing
/// stores them yet.
#[derive(Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct SpawnConfig {
    /// Stable id for this configured server. Also the key in the supervisor's
    /// map and in the orphan registry.
    pub id: String,
    /// Absolute path to the program. Never a bare name resolved off `PATH` —
    /// see `runtimes.rs` on why a `PATH` we do not control is a bug source.
    pub program: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    /// Explicit environment for the child, applied on top of a cleared
    /// environment.
    #[serde(default)]
    pub env: Vec<(String, String)>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
}

/// By hand: `env` carries resolved `$secret.*` values and proxy credentials,
/// so `{:?}` names the variables and flags but never prints secret values.
impl std::fmt::Debug for SpawnConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            id,
            program,
            args,
            env,
            cwd,
        } = self;
        let env: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        let args: Vec<String> = args
            .iter()
            .map(|a| {
                if !a.starts_with('-') {
                    crate::text_util::REDACTED.to_string()
                } else if let Some((flag, _)) = a.split_once('=') {
                    format!("{flag}={}", crate::text_util::REDACTED)
                } else {
                    a.clone()
                }
            })
            .collect();
        f.debug_struct("SpawnConfig")
            .field("id", id)
            .field("program", program)
            .field("args", &args)
            .field("env", &env)
            .field("cwd", cwd)
            .finish()
    }
}

/// One supervised server.
///
/// Deliberately does not hold the `SpawnConfig`: Phase 04 stores configuration
/// in settings, and a second copy here would be the one that goes stale. The
/// supervisor's job is the running process, not the record of how to make one.
struct ServerHandle {
    status: Arc<Mutex<SidecarStatus>>,
    log: LogBuffer,
    pid: Option<u32>,
    /// The negotiated MCP session, which owns the transport and with it the
    /// child. `Arc` so a tool call can be driven without holding the map's
    /// lock across the await — one slow tool must not freeze every other
    /// server's status query.
    session: Option<Arc<McpSession>>,
    /// What negotiation settled on. `None` until it succeeds.
    connection: Option<McpConnectionInfo>,
    /// Whether the third-party application this server bridges to is
    /// reachable. Beside the process status rather than inside it: the process
    /// is genuinely fine when this is `Disconnected`. See `companion.rs`.
    companion: CompanionStatus,
    consecutive_timeouts: u32,
    /// The folder a local server runs in, where it saves a file given a
    /// relative name. `None` for a remote one.
    folder: Option<PathBuf>,
}

/// Tauri-managed state: every MCP server this app has spawned.
///
/// Holds the orphan-registry path rather than an `AppHandle`, so the whole
/// supervisor can be driven in tests against a temp directory. Resolving that
/// path is the only thing it ever needed the handle for.
#[derive(Clone, Default)]
pub struct McpSupervisor {
    servers: Arc<Mutex<HashMap<String, ServerHandle>>>,
    registry_path: Option<PathBuf>,
    /// Server ids whose toolset changed under them, for whoever is listening.
    ///
    /// A channel rather than an `AppHandle` for the same reason the registry
    /// path is a path: it keeps the supervisor drivable in tests, where the
    /// receiver end is just read directly.
    tools_changed: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    /// Tool calls under way, by server id. An update refuses to stop a server
    /// with a call in flight. A std mutex because the guard that decrements
    /// it does so in `Drop`, which cannot await.
    in_flight: Arc<std::sync::Mutex<HashMap<String, u32>>>,
}

/// Counts one tool call for as long as it lives, so an error, an early return
/// or a cancelled future all give the count back.
struct InFlight {
    counts: Arc<std::sync::Mutex<HashMap<String, u32>>>,
    id: String,
}

impl InFlight {
    fn start(counts: &Arc<std::sync::Mutex<HashMap<String, u32>>>, id: &str) -> Self {
        let mut map = counts.lock_or_recover();
        *map.entry(id.to_string()).or_insert(0) += 1;
        Self {
            counts: Arc::clone(counts),
            id: id.to_string(),
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut map = self.counts.lock_or_recover();
        if let Some(n) = map.get_mut(&self.id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                map.remove(&self.id);
            }
        }
    }
}

impl McpSupervisor {
    pub fn new(registry_path: Option<PathBuf>) -> Self {
        Self {
            servers: Arc::new(Mutex::new(HashMap::new())),
            registry_path,
            tools_changed: None,
            in_flight: Arc::default(),
        }
    }

    /// How many tool calls to this server are under way. Every tool call any
    /// part of the app makes goes through [`Self::call_tool`].
    pub fn calls_in_flight(&self, id: &str) -> u32 {
        let map = self.in_flight.lock_or_recover();
        map.get(id).copied().unwrap_or(0)
    }

    /// Route `notifications/tools/list_changed` to this channel.
    ///
    /// Separate from `new` so the existing callers — and every test — keep
    /// working without one.
    pub fn on_tools_changed(mut self, tx: tokio::sync::mpsc::UnboundedSender<String>) -> Self {
        self.tools_changed = Some(tx);
        self
    }

    /// The client handler for one server, carrying its id so a notification
    /// arriving later can be attributed to it.
    fn client_for(&self, id: &str) -> super::client::HaruspexClient {
        super::client::HaruspexClient::new(id.to_string(), self.tools_changed.clone())
    }

    fn registry(&self) -> Option<&Path> {
        self.registry_path.as_deref()
    }

    /// The negotiated era and version for a connected server, for the UI.
    pub async fn connection(&self, id: &str) -> Option<McpConnectionInfo> {
        self.servers.lock().await.get(id)?.connection.clone()
    }

    /// The last known companion state. `Unknown` for a server with no companion
    /// at all, which the UI reads as "nothing to say".
    pub async fn companion(&self, id: &str) -> CompanionStatus {
        self.servers
            .lock()
            .await
            .get(id)
            .map(|h| h.companion.clone())
            .unwrap_or(CompanionStatus::Unknown)
    }

    pub async fn set_companion(&self, id: &str, status: CompanionStatus) {
        if let Some(handle) = self.servers.lock().await.get_mut(id) {
            handle.companion = status;
        }
    }

    /// The tools a connected server publishes.
    pub async fn list_tools(&self, id: &str) -> Result<Vec<McpToolDescriptor>, String> {
        let result = self.session(id).await?.list_tools().await;
        // The count is what answers "can the model see anything at all", which
        // is the first question when a server is up and nothing works.
        match &result {
            Ok(tools) => {
                self.note(id, &format!("tools/list -> {} tools", tools.len()))
                    .await
            }
            Err(e) => self.note(id, &format!("tools/list failed: {e}")).await,
        }
        result
    }

    /// One `tools/call` round trip. See `client.rs` on why a round trip rather
    /// than a completed call.
    pub async fn call_tool(
        &self,
        id: &str,
        name: &str,
        arguments: Option<serde_json::Map<String, serde_json::Value>>,
        input_responses: Option<std::collections::BTreeMap<String, serde_json::Value>>,
        request_state: Option<String>,
        can_ask: bool,
    ) -> Result<McpCallOutcome, String> {
        let _in_flight = InFlight::start(&self.in_flight, id);
        let started = std::time::Instant::now();
        let result = self
            .session(id)
            .await?
            .call_tool(name, arguments, input_responses, request_state, can_ask)
            .await;
        // Argument values are deliberately not logged: they carry whatever the
        // model put in them, which for these servers routinely includes
        // private content.
        let elapsed = started.elapsed().as_millis();
        self.note(
            id,
            &match &result {
                Ok(McpCallOutcome::Complete { is_error, .. }) => format!(
                    "{name} -> {} in {elapsed}ms",
                    if *is_error { "tool error" } else { "ok" }
                ),
                Ok(McpCallOutcome::InputRequired { .. }) => {
                    format!("{name} -> asked a question in {elapsed}ms")
                }
                Err(e) => format!("{name} -> failed in {elapsed}ms: {e}"),
            },
        )
        .await;
        match result {
            Err(e) if is_auth_required(&e) => Err(self.refused_for_sign_in(id).await),
            other => other,
        }
    }

    /// A call the server refused for want of a sign-in: one that lapsed, or
    /// one a server that lets anyone list its tools asks for only now
    /// (Google's Workspace servers, #1605). The server is stopped with the
    /// reason the row shows Sign in for, and the window is told to look
    /// again, as when a server's tools change. The call answers the model
    /// in words it can pass on.
    async fn refused_for_sign_in(&self, id: &str) -> String {
        let status = self.servers.lock().await.get(id).map(|h| h.status.clone());
        if let Some(status) = status {
            *status.lock().await = SidecarStatus::Error(sign_in_lapsed());
        }
        if let Some(tx) = &self.tools_changed {
            let _ = tx.send(id.to_string());
        }
        info!("mcp: remote server {id} refused a call until the user signs in");
        CALL_NEEDS_SIGN_IN.to_string()
    }

    /// Write one of our own lines into a server's log ring.
    ///
    /// Silently does nothing for a server we do not know, which is the right
    /// behaviour for a diagnostic: losing a log line must never be able to fail
    /// the operation it was describing.
    pub async fn note(&self, id: &str, message: &str) {
        let log = self.servers.lock().await.get(id).map(|h| h.log.clone());
        if let Some(log) = log {
            let mut buf = log.lock().await;
            push_log(&mut buf, &format!("{APP_LOG_PREFIX} {message}"));
        }
    }

    /// Clone the session handle out from under the lock, so a slow call cannot
    /// freeze status queries for every other server.
    async fn session(&self, id: &str) -> Result<Arc<McpSession>, String> {
        let servers = self.servers.lock().await;
        let handle = servers
            .get(id)
            .ok_or_else(|| format!("server {id} is not connected"))?;
        // A server that died keeps its session, whose every call then fails
        // with rmcp's bare "Transport closed". Its exit reason says more.
        if let SidecarStatus::Error(reason) = &*handle.status.lock().await {
            // Kept whole, so the window still sees the Sign in marker.
            if reason.starts_with(super::oauth::SIGN_IN_REQUIRED) {
                return Err(reason.clone());
            }
            return Err(format!("server is not running: {reason}"));
        }
        handle
            .session
            .clone()
            .ok_or_else(|| format!("server {id} is not connected"))
    }

    /// Spawn a server and wait out the settle window.
    ///
    /// Errors if the id is already running: restarting is [`Self::stop`] then
    /// `start`, so that the caller — and the user — decides.
    pub async fn start(&self, config: SpawnConfig) -> Result<(), String> {
        self.start_within(config, timing::NEGOTIATION_DEADLINE)
            .await
    }

    /// What a connect already under way for `id` came to: `Ok` once it is up,
    /// its error if it failed or was stopped.
    async fn outcome_of(id: &str, status: &Mutex<SidecarStatus>) -> Result<(), String> {
        // The other connect has its own deadline; this one only outlasts it.
        let deadline = tokio::time::Instant::now() + timing::NEGOTIATION_DEADLINE * 2;
        loop {
            match status.lock().await.clone() {
                SidecarStatus::Ready => return Ok(()),
                SidecarStatus::Error(e) => return Err(e),
                SidecarStatus::Starting if tokio::time::Instant::now() < deadline => {}
                _ => return Err(format!("server {id} did not connect")),
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// Connect to a server reached over HTTP rather than spawned.
    ///
    /// Everything after negotiation is identical, so this shares the handle
    /// shape, the status vocabulary and the session. What differs is what
    /// "running" means: there is no child, no pid and no stderr, so
    /// reachability replaces liveness and the log ring stays empty. A
    /// connection, TLS or HTTP failure all land in `Error` with the reason,
    /// and nothing retries in a loop.
    pub async fn connect_remote(
        &self,
        id: &str,
        config: &super::http::HttpConfig,
        signed_in: Option<rmcp::transport::auth::AuthorizationManager>,
        proxy: Option<&crate::proxy::ProxyConfig>,
        proxy_use: crate::proxy::ProxyUse,
    ) -> Result<(), String> {
        // Checked and claimed under one lock. At launch the app's auto-start
        // and the window both connect every saved server, so a second connect
        // can arrive while the first is negotiating: it waits for that one and
        // takes its result, and one that finds the server up has nothing to do.
        let status = {
            let mut servers = self.servers.lock().await;
            if let Some(existing) = servers.get(id) {
                let current = existing.status.lock().await.clone();
                match current {
                    SidecarStatus::Ready => return Ok(()),
                    SidecarStatus::Starting => {
                        let pending = existing.status.clone();
                        drop(servers);
                        return Self::outcome_of(id, &pending).await;
                    }
                    _ => {}
                }
            }
            let status = Arc::new(Mutex::new(SidecarStatus::Starting));
            servers.insert(
                id.to_string(),
                ServerHandle {
                    status: status.clone(),
                    log: new_log_buffer(),
                    pid: None,
                    session: None,
                    connection: None,
                    companion: CompanionStatus::Unknown,
                    consecutive_timeouts: 0,
                    folder: None,
                },
            );
            status
        };

        match tokio::time::timeout(
            timing::NEGOTIATION_DEADLINE,
            McpSession::connect_http(config, signed_in, proxy, proxy_use, self.client_for(id)),
        )
        .await
        {
            Ok(Ok(session)) => {
                let connection = session.info().clone();
                info!(
                    "mcp: remote server {id} ready ({:?} {})",
                    connection.era, connection.protocol_version
                );
                if let Some(handle) = self.servers.lock().await.get_mut(id) {
                    handle.session = Some(Arc::new(session));
                    handle.connection = Some(connection);
                }
                *status.lock().await = SidecarStatus::Ready;
                Ok(())
            }
            Ok(Err(e)) => {
                // The server's own words and its URL can carry a key
                // (`?api_key=…`, an echoed header).
                let e = crate::text_util::redact_secrets(&e, &[]);
                *status.lock().await = SidecarStatus::Error(e.clone());
                if is_auth_required(&e) {
                    // The everyday "not signed in yet": the caller checks
                    // whether a sign-in fixes it and shows Sign in.
                    info!("mcp: remote server {id} asks for a sign-in");
                } else {
                    warn!("mcp: remote server {id} failed to connect: {e}");
                }
                Err(e)
            }
            Err(_) => {
                let reason = format!(
                    "{} did not answer within {}s",
                    crate::text_util::redact_secrets(&config.url, &[]),
                    timing::NEGOTIATION_DEADLINE.as_secs()
                );
                *status.lock().await = SidecarStatus::Error(reason.clone());
                Err(reason)
            }
        }
    }

    /// [`Self::start`] with an explicit negotiation deadline. Private because
    /// the deadline is a property of the product, not of the caller; the tests
    /// shorten it so the "never answers" case does not cost 20 seconds.
    async fn start_within(
        &self,
        config: SpawnConfig,
        negotiation_deadline: std::time::Duration,
    ) -> Result<(), String> {
        {
            let servers = self.servers.lock().await;
            if let Some(existing) = servers.get(&config.id) {
                let status = existing.status.lock().await;
                if !matches!(*status, SidecarStatus::Stopped | SidecarStatus::Error(_)) {
                    return Err(format!("server {} is already running", config.id));
                }
            }
        }

        let status = Arc::new(Mutex::new(SidecarStatus::Starting));
        let log = new_log_buffer();
        let exited = Arc::new(AtomicBool::new(false));
        let secrets = Arc::new(secret_values(&config.env));

        let mut cmd = tokio::process::Command::new(&config.program);
        cmd.args(&config.args);
        // Windows: otherwise the server gets a console window of its own,
        // open on the user's screen for as long as the server runs.
        crate::process_util::apply_no_window(cmd.as_std_mut());
        // Cleared, not inherited: an MCP server must behave the same on the
        // user's machine as on ours, and the ambient environment is where that
        // guarantee goes to die. The catalog supplies what a server needs.
        cmd.env_clear();
        for (key, value) in os_essential_env(|var| std::env::var(var).ok()) {
            cmd.env(key, value);
        }
        for (key, value) in &config.env {
            cmd.env(key, value);
        }
        if let Some(cwd) = &config.cwd {
            cmd.current_dir(cwd);
        }

        let (process, stderr) = TokioChildProcess::builder(cmd)
            // rmcp inherits stderr by default, which would send a server's
            // diagnostics to our own console instead of its log ring.
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("could not start {}: {e}", config.program.display()))?;

        let pid = process.id();
        if let Some(pid) = pid {
            orphans::register(
                self.registry(),
                RunningServer {
                    id: config.id.clone(),
                    pid,
                    started_at: crate::time_util::now_secs_u64(),
                    program: config.program.to_string_lossy().to_string(),
                    owner: None,
                },
            );
        }

        if let Some(stderr) = stderr {
            spawn_stderr_reader(
                config.id.clone(),
                stderr,
                status.clone(),
                log.clone(),
                exited.clone(),
                secrets.clone(),
            );
        }

        let id = config.id.clone();
        self.servers.lock().await.insert(
            id.clone(),
            ServerHandle {
                status: status.clone(),
                log: log.clone(),
                pid,
                session: None,
                connection: None,
                companion: CompanionStatus::Unknown,
                consecutive_timeouts: 0,
                folder: config.cwd.clone().or_else(|| std::env::current_dir().ok()),
            },
        );

        // Built before negotiation because the handler is what receives the
        // server's notifications, and a server may fire one the moment it is
        // initialised.
        let client = self.client_for(&config.id);
        // Negotiation takes ownership of the transport, so a failure past this
        // point cannot hand the child back — dropping the transport kills it,
        // which is what we want for a server that will not speak.
        let negotiated =
            match tokio::time::timeout(negotiation_deadline, McpSession::connect(process, client))
                .await
            {
                Ok(Ok(session)) => Ok(session),
                Ok(Err(_)) if exited.load(Ordering::SeqCst) => {
                    // The child died rather than disagreeing with us; its own
                    // last words are the more useful diagnostic.
                    Err(format!(
                        "server exited on startup{}",
                        log_tail(&log, &secrets).await
                    ))
                }
                Ok(Err(e)) => Err(format!("{e}{}", log_tail(&log, &secrets).await)),
                Err(_) => Err(format!(
                    "server did not answer MCP within {}s{}",
                    negotiation_deadline.as_secs(),
                    log_tail(&log, &secrets).await
                )),
            };

        match negotiated {
            Ok(session) => {
                let connection = session.info().clone();
                info!(
                    "mcp: server {id} ready (pid {pid:?}, {:?} {})",
                    connection.era, connection.protocol_version
                );
                self.note(
                    &id,
                    &format!(
                        "connected · {} · MCP {}{}",
                        match connection.era {
                            McpProtocolEra::Modern => "stateless",
                            McpProtocolEra::Legacy => "handshake",
                        },
                        connection.protocol_version,
                        connection
                            .server_name
                            .as_deref()
                            .map(|n| format!(" · {n}"))
                            .unwrap_or_default()
                    ),
                )
                .await;
                if let Some(handle) = self.servers.lock().await.get_mut(&id) {
                    handle.session = Some(Arc::new(session));
                    handle.connection = Some(connection);
                }
                let mut current = status.lock().await;
                if matches!(*current, SidecarStatus::Starting) {
                    *current = SidecarStatus::Ready;
                }
                Ok(())
            }
            Err(reason) => {
                // Dropping the transport only SCHEDULES rmcp's kill on a
                // detached task, which never runs if the runtime is shutting
                // down (or, in tests, ends with the test) — the hung server was
                // left running every time. Kill it here, synchronously.
                if let Some(pid) = pid {
                    if !exited.load(Ordering::SeqCst) {
                        orphans::kill_pid(pid);
                    }
                }
                *status.lock().await = SidecarStatus::Error(reason.clone());
                orphans::deregister(self.registry(), &id);
                warn!("mcp: server {id} failed to start: {reason}");
                Err(reason)
            }
        }
    }

    /// Stop a server: graceful first, killed if it will not go.
    ///
    /// Idempotent — stopping something already stopped is not an error.
    pub async fn stop(&self, id: &str) -> Result<(), String> {
        let mut servers = self.servers.lock().await;
        let Some(handle) = servers.get_mut(id) else {
            return Ok(());
        };

        // Set Stopped *before* shutting down, so the stderr reader sees a
        // deliberate stop when the pipe closes and does not report a crash.
        *handle.status.lock().await = SidecarStatus::Stopped;
        handle.consecutive_timeouts = 0;

        handle.connection = None;
        handle.companion = CompanionStatus::Unknown;
        if let Some(session) = handle.session.take() {
            match Arc::into_inner(session) {
                Some(session) => {
                    if tokio::time::timeout(timing::STOP_GRACE, session.shutdown())
                        .await
                        .is_err()
                    {
                        warn!("mcp: {id} ignored the stop deadline; killing it");
                    }
                }
                // A tool call is still in flight and holds the other reference.
                // Dropping ours is enough: when the call finishes, the last
                // reference goes and rmcp's ChildWithCleanup kills the child.
                None => warn!("mcp: {id} stopped with a call in flight; it will be killed"),
            }
        }
        handle.pid = None;
        orphans::deregister(self.registry(), id);
        info!("mcp: server {id} stopped");
        drop(servers);
        self.note(id, "stopped").await;
        Ok(())
    }

    /// Stop every server. Used on app exit, from both the window-destroyed and
    /// run-exit paths — neither covers every quit on its own.
    pub async fn stop_all(&self) {
        let ids: Vec<String> = self.servers.lock().await.keys().cloned().collect();
        for id in ids {
            let _ = self.stop(&id).await;
        }
    }

    /// The folder server `id` runs in (see [`ServerHandle::folder`]).
    pub async fn folder(&self, id: &str) -> Option<PathBuf> {
        self.servers.lock().await.get(id)?.folder.clone()
    }

    /// The child's pid. Only the tests need it — the UI shows status and logs,
    /// not process identity.
    #[cfg(test)]
    pub async fn pid_for(&self, id: &str) -> Option<u32> {
        self.servers.lock().await.get(id)?.pid
    }

    pub async fn status(&self, id: &str) -> SidecarStatus {
        match self.servers.lock().await.get(id) {
            Some(handle) => handle.status.lock().await.clone(),
            None => SidecarStatus::Stopped,
        }
    }

    pub async fn logs(&self, id: &str) -> Vec<String> {
        let known = crate::secrets::known_values();
        match self.servers.lock().await.get(id) {
            Some(handle) => handle
                .log
                .lock()
                .await
                .iter()
                .map(|line| crate::text_util::redact_secrets(line, &known))
                .collect(),
            None => Vec::new(),
        }
    }

    pub async fn clear_logs(&self, id: &str) {
        if let Some(handle) = self.servers.lock().await.get(id) {
            handle.log.lock().await.clear();
        }
    }

    /// Record a request that timed out.
    ///
    /// A single timeout fails only that request — the server stays up, because
    /// one slow tool call is not a broken server. [`MAX_CONSECUTIVE_TIMEOUTS`]
    /// in a row is, and moves it to `Error`. Returns whether that happened.
    ///
    /// Unused until Phase 03 has requests to time out; the mechanism belongs
    /// here with the rest of the lifecycle.
    #[allow(dead_code)]
    pub async fn record_timeout(&self, id: &str) -> bool {
        let mut servers = self.servers.lock().await;
        let Some(handle) = servers.get_mut(id) else {
            return false;
        };
        handle.consecutive_timeouts += 1;
        if handle.consecutive_timeouts < MAX_CONSECUTIVE_TIMEOUTS {
            return false;
        }
        let mut status = handle.status.lock().await;
        if matches!(*status, SidecarStatus::Ready | SidecarStatus::Starting) {
            *status = SidecarStatus::Error(format!(
                "stopped responding after {MAX_CONSECUTIVE_TIMEOUTS} timed-out requests"
            ));
            warn!("mcp: server {id} stopped responding");
            return true;
        }
        false
    }

    /// Record a request that answered, clearing the timeout streak. Paired
    /// with [`Self::record_timeout`], and unused for the same reason.
    #[allow(dead_code)]
    pub async fn record_success(&self, id: &str) {
        if let Some(handle) = self.servers.lock().await.get_mut(id) {
            handle.consecutive_timeouts = 0;
        }
    }
}

/// Drain a child's stderr into its log ring, and treat EOF as the child
/// exiting.
///
/// This is the crash detector. rmcp does not hand back the child handle, so
/// there is nothing to `wait()` on; the pipe closing is the signal.
fn spawn_stderr_reader(
    id: String,
    stderr: tokio::process::ChildStderr,
    status: Arc<Mutex<SidecarStatus>>,
    log: LogBuffer,
    exited: Arc<AtomicBool>,
    secrets: Arc<Vec<String>>,
) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        loop {
            match lines.next_line().await {
                Ok(Some(line)) => {
                    let mut known = crate::secrets::known_values();
                    known.extend(secrets.iter().cloned());
                    let clean = crate::text_util::redact_secrets(&line, &known);
                    let mut buf = log.lock().await;
                    push_log(&mut buf, &clean);
                }
                Ok(None) => break,
                Err(e) => {
                    let mut buf = log.lock().await;
                    push_log(&mut buf, &format!("[stderr read failed: {e}]"));
                    break;
                }
            }
        }

        exited.store(true, Ordering::SeqCst);
        let mut current = status.lock().await;
        // A deliberate stop already set Stopped, and an existing Error has a
        // more specific reason than "it exited". Neither should be overwritten.
        if matches!(*current, SidecarStatus::Starting | SidecarStatus::Ready) {
            let reason = format!(
                "server exited unexpectedly{}",
                log_tail(&log, &secrets).await
            );
            warn!("mcp: server {id} exited unexpectedly");
            *current = SidecarStatus::Error(reason);
        }
    });
}

/// What a process needs from Windows itself, kept through `env_clear`.
///
/// Without `SystemRoot`, Windows can't load the system's random number
/// generator: Node aborts on its first line (`Assertion failed:
/// ncrypto::CSPRNG`), and so did every npm-packaged server. `TEMP` and `TMP`
/// keep a server's scratch files out of `C:\Windows`. These describe the OS,
/// not the user's shell, so they don't undo what clearing is for; a value the
/// server's own environment sets still wins, being applied after.
const WINDOWS_ESSENTIAL_VARS: &[&str] = &["SystemRoot", "windir", "TEMP", "TMP"];

/// [`WINDOWS_ESSENTIAL_VARS`] that are set, on Windows; nothing elsewhere.
fn os_essential_env(get: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    if !cfg!(windows) {
        return Vec::new();
    }
    WINDOWS_ESSENTIAL_VARS
        .iter()
        .filter_map(|var| {
            get(var)
                .filter(|v| !v.is_empty())
                .map(|v| (var.to_string(), v))
        })
        .collect()
}

/// The values in a server's environment that are credentials: what a
/// variable named like one holds (`GITHUB_TOKEN`, `API_KEY`, a resolved
/// `$secret.*`). Used to scrub stderr, setup output, and crash tails before
/// they reach Settings, the webview, or the app log.
pub fn secret_values(env: &[(String, String)]) -> Vec<String> {
    const MARKERS: &[&str] = &[
        "TOKEN",
        "KEY",
        "SECRET",
        "PASS",
        "AUTH",
        "CREDENTIAL",
        "COOKIE",
    ];
    env.iter()
        .filter(|(k, _)| {
            let k = k.to_ascii_uppercase();
            MARKERS.iter().any(|m| k.contains(m))
        })
        .map(|(_, v)| v.clone())
        .collect()
}

/// The server's last few stderr lines, for an error message, with anything
/// that looks like a credential redacted (`text_util::redact_secrets`): third-
/// party output, headed for Settings and the app log, which goes into the
/// diagnostics bundle. The server's own log in the Log Viewer keeps the raw
/// lines.
async fn log_tail(log: &LogBuffer, secrets: &[String]) -> String {
    let buf = log.lock().await;
    let lines: Vec<String> = buf
        .iter()
        .rev()
        .take(ERROR_TAIL_LINES)
        .rev()
        .cloned()
        .collect();
    if lines.is_empty() {
        String::new()
    } else {
        format!(
            ": {}",
            crate::text_util::redact_secrets(&lines.join(" | "), secrets)
        )
    }
}

/// Whether a failed connection was the server asking for a sign-in: rmcp's
/// `StreamableHttpError::AuthRequired`, which it words "Auth required".
pub(crate) fn is_auth_required(error: &str) -> bool {
    error.contains("Auth required")
}

/// The status of a server that refused a call until the user signs in. The
/// window turns the marker into a Sign in button, beside the server's name.
fn sign_in_lapsed() -> String {
    format!(
        "{}This server needs you to sign in.",
        super::oauth::SIGN_IN_REQUIRED
    )
}

/// What a call refused that way tells the model.
const CALL_NEEDS_SIGN_IN: &str = "This MCP server needs the user to sign in. Ask them to \
     sign in under Settings → MCP servers; calling it again before then fails the same way.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sign_in_request_is_told_apart_from_a_failure() {
        // What rmcp says when a server answers 401 to an anonymous connect.
        assert!(is_auth_required(
            "MCP negotiation failed: Send message error Transport [rmcp::transport::worker::\
             WorkerTransport<...>] error: Auth required, when send discover request"
        ));
        assert!(!is_auth_required(
            "mcp.example.test did not answer within 20s"
        ));
    }

    #[test]
    fn a_cleared_environment_keeps_what_windows_itself_needs() {
        let env = os_essential_env(|var| match var {
            "SystemRoot" => Some(r"C:\Windows".into()),
            "TEMP" => Some(String::new()),
            "PATH" => Some(r"C:\bin".into()),
            _ => None,
        });
        if cfg!(windows) {
            // Without SystemRoot, node aborts before running a line.
            assert_eq!(env, vec![("SystemRoot".into(), r"C:\Windows".into())]);
        } else {
            assert!(env.is_empty(), "{env:?}");
        }
    }

    #[test]
    fn debug_names_env_variables_and_flags_but_never_prints_their_values() {
        let spawn = SpawnConfig {
            id: "s".into(),
            program: "/bin/srv".into(),
            args: vec![
                "stdio".into(),
                "--api-key=sk-supersecret".into(),
                "--token".into(),
                "tok-hidden".into(),
            ],
            env: vec![("GITHUB_TOKEN".into(), "ghp_secret".into())],
            cwd: None,
        };
        let shown = format!("{spawn:?}");
        assert!(shown.contains("GITHUB_TOKEN"), "{shown}");
        assert!(shown.contains("--api-key=[redacted]"), "{shown}");
        assert!(shown.contains("--token"), "{shown}");
        assert!(!shown.contains("ghp_secret"), "{shown}");
        assert!(!shown.contains("sk-supersecret"), "{shown}");
        assert!(!shown.contains("tok-hidden"), "{shown}");
    }
    use crate::mcp::types::McpProtocolEra;
    use std::time::Duration;

    /// Locate a fixture script, or `None` when the bundled Node is a CI
    /// placeholder rather than a real interpreter. Skipping beats a failure
    /// that says nothing about our code.
    fn fixture_config(id: &str, script: &str, mode: &str) -> Option<SpawnConfig> {
        let node = crate::runtimes::node_path().ok()?;
        let usable = std::process::Command::new(&node)
            .arg("--version")
            .output()
            .is_ok_and(|out| {
                out.status.success() && String::from_utf8_lossy(&out.stdout).starts_with('v')
            });
        if !usable {
            eprintln!("skipping: no usable bundled node (run ./scripts/fetch-node.sh)");
            return None;
        }
        // The app crate's fixtures, shared with its own tests.
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests")
            .join("fixtures")
            .join(script);
        assert!(path.is_file(), "fixture missing at {}", path.display());
        Some(SpawnConfig {
            id: id.to_string(),
            program: node,
            args: vec![path.to_string_lossy().to_string(), mode.to_string()],
            env: Vec::new(),
            cwd: None,
        })
    }

    /// The protocol-speaking fixture, one mode per branch of the connection
    /// sequence.
    fn era_config(id: &str, mode: &str) -> Option<SpawnConfig> {
        fixture_config(id, "mcp-era-server.js", mode)
    }

    /// The protocol-*less* fixture from Phase 02: useful precisely because it
    /// never answers MCP.
    fn echo_config(id: &str, mode: &str) -> Option<SpawnConfig> {
        fixture_config(id, "mcp-echo-server.js", mode)
    }

    fn supervisor() -> McpSupervisor {
        // No registry path: orphan recording is exercised in orphans.rs, and a
        // test writing to the real app data dir would be a surprise.
        McpSupervisor::new(None)
    }

    /// Spawn a fixture the way `start` does, for the tests that exercise the
    /// stderr reader on its own.
    fn spawn_fixture(
        config: &SpawnConfig,
    ) -> (TokioChildProcess, Option<tokio::process::ChildStderr>) {
        let mut cmd = tokio::process::Command::new(&config.program);
        cmd.args(&config.args);
        cmd.env_clear();
        cmd.envs(os_essential_env(|var| std::env::var(var).ok()));
        TokioChildProcess::builder(cmd)
            .stderr(Stdio::piped())
            .spawn()
            .expect("fixture should spawn")
    }

    // ---- negotiation -----------------------------------------------------

    #[tokio::test]
    async fn a_modern_server_negotiates_the_stateless_revision() {
        let Some(config) = era_config("modern", "modern") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.expect("modern server should start");
        assert_eq!(sup.status("modern").await, SidecarStatus::Ready);

        let info = sup.connection("modern").await.expect("connected");
        assert_eq!(info.era, McpProtocolEra::Modern);
        assert_eq!(info.protocol_version, "2026-07-28");
        assert_eq!(info.server_name.as_deref(), Some("fixture-modern"));
        sup.stop("modern").await.unwrap();
    }

    #[tokio::test]
    async fn a_handshake_server_falls_back_and_still_lists_tools() {
        let Some(config) = era_config("legacy", "legacy") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.expect("legacy server should start");

        let info = sup.connection("legacy").await.expect("connected");
        assert_eq!(info.era, McpProtocolEra::Legacy);
        assert_eq!(info.protocol_version, "2025-11-25");

        let tools = sup.list_tools("legacy").await.expect("tools/list");
        assert_eq!(tools.len(), 2, "the fallback must not cost us discovery");
        sup.stop("legacy").await.unwrap();
    }

    #[tokio::test]
    async fn the_fallback_is_not_keyed_to_one_error_code() {
        // The spec is explicit: legacy servers answer an unknown
        // pre-`initialize` method with implementation-defined errors, or with
        // nothing at all. Keying the fallback to -32601 would strand the rest.
        for mode in ["legacy", "legacy-32602"] {
            let Some(config) = era_config(mode, mode) else {
                return;
            };
            let sup = supervisor();
            sup.start(config)
                .await
                .unwrap_or_else(|e| panic!("{mode} should have fallen back: {e}"));
            assert_eq!(
                sup.connection(mode).await.expect("connected").era,
                McpProtocolEra::Legacy,
                "{mode} should have been classified as legacy"
            );
            sup.stop(mode).await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_version_mismatch_retries_once_and_stays_modern() {
        // A recognised modern error identifies a *modern* server. Retry at a
        // version it named; do not fall back to `initialize`.
        let Some(config) = era_config("mismatch", "version-mismatch") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.expect("the retry should succeed");
        let info = sup.connection("mismatch").await.expect("connected");
        assert_eq!(
            info.era,
            McpProtocolEra::Modern,
            "a version disagreement is not a reason to drop to the handshake"
        );
        sup.stop("mismatch").await.unwrap();
    }

    #[tokio::test]
    async fn a_version_dead_end_fails_rather_than_falling_back() {
        let Some(config) = era_config("deadend", "version-dead-end") else {
            return;
        };
        let sup = supervisor();
        let err = sup
            .start(config)
            .await
            .expect_err("no mutually supported version exists");
        assert!(
            matches!(sup.status("deadend").await, SidecarStatus::Error(_)),
            "a dead end must not leave the server looking healthy"
        );
        assert!(!err.is_empty());
    }

    #[tokio::test]
    async fn a_server_that_never_speaks_mcp_is_killed_at_the_deadline() {
        // The echo fixture answers no protocol at all. rmcp's probe times out,
        // the legacy fallback gets no answer either, and negotiation fails —
        // which is the whole point of Ready meaning "the protocol answered".
        let Some(config) = echo_config("mute", "hang") else {
            return;
        };
        let sup = supervisor();
        // Shortened: the real deadline has to outlast rmcp's own 10s probe
        // timeout plus a legacy handshake, and waiting that out here would
        // dominate the suite.
        let err = sup
            .start_within(config, Duration::from_secs(2))
            .await
            .expect_err("nothing answered");
        assert!(
            matches!(sup.status("mute").await, SidecarStatus::Error(_)),
            "got {err}"
        );
        // Killed, not merely abandoned: this test used to leave one hung
        // fixture behind per run.
        #[cfg(unix)]
        {
            let pid = sup.pid_for("mute").await.expect("it was spawned");
            // SIGKILL is delivered at once, but under load the process can take
            // a moment to finish dying.
            let mut alive = true;
            for _ in 0..40 {
                alive = pid_is_alive(pid);
                if !alive {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(
                !alive,
                "the hung server {pid} is still running 2 s after the deadline"
            );
        }
    }

    #[tokio::test]
    async fn a_server_that_exits_on_startup_reports_its_own_last_words() {
        let Some(config) = echo_config("dead", "exit-immediately") else {
            return;
        };
        let sup = supervisor();
        let err = sup.start(config).await.expect_err("it exited");
        assert!(
            err.contains("exiting immediately"),
            "the server's stderr is the useful diagnostic here, got {err:?}"
        );
    }

    // ---- discovery -------------------------------------------------------

    #[tokio::test]
    async fn annotations_survive_discovery_including_their_absence() {
        let Some(config) = era_config("tools", "modern") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();
        let tools = sup.list_tools("tools").await.unwrap();

        let annotated = tools.iter().find(|t| t.name == "read_thing").unwrap();
        let a = annotated.annotations.as_ref().expect("server sent some");
        assert_eq!(a.read_only_hint, Some(true));
        assert_eq!(a.idempotent_hint, Some(true));
        assert_eq!(
            a.destructive_hint, None,
            "an unsent hint must not become false on the way through"
        );

        let bare = tools
            .iter()
            .find(|t| t.name == "unannotated_thing")
            .unwrap();
        assert!(
            bare.annotations.is_none(),
            "no annotations is a different statement from empty annotations"
        );
        assert!(
            bare.input_schema.get("type").is_some(),
            "the schema must reach the model as the server published it"
        );
        sup.stop("tools").await.unwrap();
    }

    #[tokio::test]
    async fn a_server_that_changes_its_toolset_says_which_one_did() {
        // Godot gates 27 of its 29 toolsets off and reveals one when the model
        // calls godot_enable_toolset, firing this notification. Without it the
        // newly enabled tools stay invisible until the server is restarted.
        let Some(config) = era_config("changed", "list-changed") else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let sup = McpSupervisor::new(None).on_tools_changed(tx);
        sup.start(config).await.unwrap();
        sup.call_tool("changed", "read_thing", None, None, None, false)
            .await
            .unwrap();

        let id = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("the notification should arrive promptly")
            .expect("the channel should still be open");
        // The id is the whole payload: one handler belongs to one session, and
        // without it the frontend cannot tell which registry to refresh.
        assert_eq!(id, "changed");
        sup.stop("changed").await.unwrap();
    }

    #[tokio::test]
    async fn a_supervisor_with_nobody_listening_still_works() {
        // The channel is optional, and a server firing the notification into
        // nothing must not fail the call that triggered it.
        let Some(config) = era_config("quiet", "list-changed") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();
        sup.call_tool("quiet", "read_thing", None, None, None, false)
            .await
            .expect("the call succeeds whether or not anyone wants the notification");
        sup.stop("quiet").await.unwrap();
    }

    // ---- calling ---------------------------------------------------------

    #[tokio::test]
    async fn a_tool_call_completes() {
        let Some(config) = era_config("call", "modern") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();
        let outcome = sup
            .call_tool("call", "read_thing", None, None, None, false)
            .await
            .unwrap();
        let McpCallOutcome::Complete { content, .. } = outcome else {
            panic!("expected a completed call, got {outcome:?}");
        };
        assert!(content.to_string().contains("called read_thing"));
        sup.stop("call").await.unwrap();
    }

    #[tokio::test]
    async fn an_mrtr_question_is_returned_rather_than_answered_here() {
        // The MRTR loop belongs above this layer, where the existing
        // ask-the-user machinery already is. This layer's job is to hand the
        // question up without losing anything, and to accept the answer back.
        let Some(config) = era_config("mrtr", "mrtr") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();

        let first = sup
            .call_tool("mrtr", "read_thing", None, None, None, false)
            .await
            .unwrap();
        let McpCallOutcome::InputRequired {
            requests,
            request_state,
        } = first
        else {
            panic!("expected a question, got {first:?}");
        };
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].key, "q1");
        assert_eq!(requests[0].method.as_deref(), Some("elicitation/create"));
        assert_eq!(
            request_state.as_deref(),
            Some("opaque-state-1"),
            "the opaque state must come back untouched"
        );

        let answers = std::collections::BTreeMap::from([(
            "q1".to_string(),
            serde_json::json!({ "action": "accept", "content": { "project": "haruspex" } }),
        )]);
        let second = sup
            .call_tool(
                "mrtr",
                "read_thing",
                None,
                Some(answers),
                request_state,
                true,
            )
            .await
            .unwrap();
        let McpCallOutcome::Complete { content, .. } = second else {
            panic!("the retry should complete, got {second:?}");
        };
        assert!(content.to_string().contains("haruspex"));
        sup.stop("mrtr").await.unwrap();
    }

    #[tokio::test]
    async fn a_server_that_checks_asks_only_when_somebody_can_answer() {
        // What the official SDKs do: no question to a client that hasn't
        // said, with this call, that it takes one.
        let Some(config) = era_config("strict", "mrtr-strict") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();

        let refused = sup
            .call_tool("strict", "read_thing", None, None, None, false)
            .await
            .expect_err("nobody can answer");
        assert!(refused.contains("nobody is available"), "got {refused}");

        let asked = sup
            .call_tool("strict", "read_thing", None, None, None, true)
            .await
            .unwrap();
        let McpCallOutcome::InputRequired { requests, .. } = asked else {
            panic!("expected a question, got {asked:?}");
        };
        // Not in the order of the alphabet, which is the payload's.
        assert_eq!(requests[0].field_order, ["project", "branch"]);
        sup.stop("strict").await.unwrap();
    }

    #[tokio::test]
    async fn a_call_dropped_while_the_server_works_is_cancelled_there() {
        let Some(config) = era_config("slow", "never-answers") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();
        for can_ask in [false, true] {
            let before = cancels(&sup).await;
            let call = sup.call_tool("slow", "read_thing", None, None, None, can_ask);
            let waited = tokio::time::timeout(Duration::from_millis(300), call).await;
            assert!(waited.is_err(), "the fixture never answers");
            let told = async {
                while cancels(&sup).await == before {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(5), told)
                .await
                .unwrap_or_else(|_| panic!("the server wasn't told (can_ask: {can_ask})"));
        }
        sup.stop("slow").await.unwrap();
    }

    /// How often the `never-answers` fixture was told to give up a call.
    async fn cancels(sup: &McpSupervisor) -> usize {
        let logs = sup.logs("slow").await;
        logs.iter()
            .filter(|l| l.contains("fixture: call cancelled"))
            .count()
    }

    #[tokio::test]
    async fn a_legacy_server_asking_a_question_fails_the_call_and_survives() {
        // Legacy servers ask by sending their own request. There is no legacy
        // question path by design, so the call must fail with a reason the
        // model can relay — not hang, and not take the server down.
        let Some(config) = era_config("elicit", "legacy-elicit") else {
            return;
        };
        let sup = supervisor();
        sup.start(config)
            .await
            .expect("it is a working legacy server");
        assert_eq!(
            sup.connection("elicit").await.unwrap().era,
            McpProtocolEra::Legacy
        );

        let result = tokio::time::timeout(
            Duration::from_secs(10),
            sup.call_tool("elicit", "read_thing", None, None, None, false),
        )
        .await
        .expect("the call must fail rather than hang");
        assert!(result.is_err(), "expected a failed call, got {result:?}");

        assert_eq!(
            sup.status("elicit").await,
            SidecarStatus::Ready,
            "one refused question is not a reason to tear the server down"
        );
        sup.stop("elicit").await.unwrap();
    }

    #[tokio::test]
    async fn our_own_side_of_the_conversation_reaches_the_log() {
        // A server's stderr says what that program is saying; it cannot say
        // what we asked it to do, which is the question the log gets opened
        // for. Both live in one buffer so they interleave in time order.
        let Some(config) = era_config("noted", "modern") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();
        sup.list_tools("noted").await.unwrap();
        sup.call_tool("noted", "read_thing", None, None, None, false)
            .await
            .unwrap();

        let ours: Vec<String> = sup
            .logs("noted")
            .await
            .into_iter()
            .filter(|l| l.starts_with(APP_LOG_PREFIX))
            .collect();
        let joined = ours.join("\n");
        assert!(joined.contains("connected"), "got {joined}");
        assert!(
            joined.contains("MCP 2026-07-28"),
            "the era is worth recording"
        );
        assert!(joined.contains("2 tools"), "got {joined}");
        assert!(joined.contains("read_thing -> ok in"), "got {joined}");

        sup.stop("noted").await.unwrap();
        let after = sup.logs("noted").await.join("\n");
        assert!(after.contains("stopped"));
    }

    #[tokio::test]
    async fn a_failed_call_records_why_without_recording_the_arguments() {
        // Arguments carry whatever the model put in them, which for these
        // servers routinely includes private content.
        let Some(config) = era_config("failing", "legacy-elicit") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();
        let _ = sup
            .call_tool("failing", "read_thing", None, None, None, false)
            .await;

        let joined = sup.logs("failing").await.join("\n");
        assert!(joined.contains("read_thing -> failed in"), "got {joined}");
        sup.stop("failing").await.unwrap();
    }

    #[tokio::test]
    async fn a_note_for_an_unknown_server_is_dropped_rather_than_failing() {
        // Losing a log line must never be able to fail the operation it was
        // describing.
        let sup = supervisor();
        sup.note("ghost", "something happened").await;
        assert!(sup.logs("ghost").await.is_empty());
    }

    #[tokio::test]
    async fn calling_a_server_that_is_not_connected_says_so() {
        let sup = supervisor();
        let err = sup
            .call_tool("ghost", "read_thing", None, None, None, false)
            .await
            .expect_err("nothing is connected");
        assert!(err.contains("not connected"), "got {err}");
        assert!(sup.list_tools("ghost").await.is_err());
        assert!(sup.connection("ghost").await.is_none());
    }

    #[test]
    fn calls_in_flight_count_each_call_and_give_it_back_when_it_ends() {
        let sup = supervisor();
        let first = InFlight::start(&sup.in_flight, "srv");
        let second = InFlight::start(&sup.in_flight, "srv");
        let _other = InFlight::start(&sup.in_flight, "other");
        assert_eq!(sup.calls_in_flight("srv"), 2);
        drop(first);
        assert_eq!(sup.calls_in_flight("srv"), 1);
        drop(second);
        assert_eq!(sup.calls_in_flight("srv"), 0);
        assert_eq!(sup.calls_in_flight("other"), 1);
    }

    #[tokio::test]
    async fn a_failed_call_is_no_longer_in_flight() {
        let sup = supervisor();
        let _ = sup
            .call_tool("ghost", "read_thing", None, None, None, false)
            .await;
        assert_eq!(sup.calls_in_flight("ghost"), 0);
    }

    // ---- lifecycle -------------------------------------------------------

    #[tokio::test]
    async fn stopping_disconnects_and_leaves_no_child_behind() {
        let Some(config) = era_config("bye", "modern") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.unwrap();
        let pid = sup.pid_for("bye").await.expect("a spawned child has a pid");

        sup.stop("bye").await.unwrap();
        assert_eq!(sup.status("bye").await, SidecarStatus::Stopped);
        assert!(sup.connection("bye").await.is_none());

        #[cfg(unix)]
        {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(!pid_is_alive(pid), "pid {pid} survived the stop");
        }
        let _ = pid;
    }

    #[tokio::test]
    async fn starting_a_running_server_twice_is_refused() {
        let Some(config) = era_config("dup", "modern") else {
            return;
        };
        let sup = supervisor();
        sup.start(config.clone()).await.unwrap();
        let err = sup.start(config).await.expect_err("already running");
        assert!(err.contains("already running"), "got {err}");
        sup.stop("dup").await.unwrap();
    }

    /// Is this pid a live process? `kill -0` succeeds for a zombie too, so the
    /// check goes through `ps`, which reports state. Unix only; the Windows
    /// equivalent is a manual step in the phase's test plan.
    #[cfg(unix)]
    fn pid_is_alive(pid: u32) -> bool {
        let Ok(out) = std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "state="])
            .output()
        else {
            return false;
        };
        let state = String::from_utf8_lossy(&out.stdout);
        let state = state.trim();
        // Z is a reaped-but-not-collected corpse, not a running server.
        !state.is_empty() && !state.starts_with('Z')
    }

    // ---- stderr, logs and crash detection --------------------------------

    #[tokio::test]
    async fn a_servers_stderr_reaches_its_log_ring_and_is_bounded() {
        let Some(config) = echo_config("noisy", "noisy") else {
            return;
        };
        let (process, stderr) = spawn_fixture(&config);
        let status = Arc::new(Mutex::new(SidecarStatus::Ready));
        let log = new_log_buffer();
        let exited = Arc::new(AtomicBool::new(false));
        spawn_stderr_reader(
            "noisy".into(),
            stderr.expect("stderr is piped"),
            status,
            log.clone(),
            exited,
            Arc::default(),
        );
        tokio::time::sleep(Duration::from_millis(300)).await;
        let lines: Vec<String> = log.lock().await.iter().cloned().collect();
        assert!(
            lines.len() >= 50,
            "expected the noisy output, got {}",
            lines.len()
        );
        assert!(
            lines.len() <= crate::sidecar_util::LOG_RING_BUFFER_SIZE,
            "the ring buffer must bound the log"
        );
        drop(process);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_server_killed_from_outside_reports_error_not_a_stale_ready() {
        // The failure this guards against: the user kills a server from a task
        // manager, and Settings keeps showing a green dot while every tool call
        // fails. SIGKILL gives the child no chance to say anything, so the only
        // signal is its stderr pipe closing.
        let Some(config) = echo_config("killed", "normal") else {
            return;
        };
        let (process, stderr) = spawn_fixture(&config);
        let pid = process.id().expect("a spawned child has a pid");
        let status = Arc::new(Mutex::new(SidecarStatus::Ready));
        let exited = Arc::new(AtomicBool::new(false));
        spawn_stderr_reader(
            "killed".into(),
            stderr.expect("stderr is piped"),
            status.clone(),
            new_log_buffer(),
            exited,
            Arc::default(),
        );

        assert!(std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .expect("kill should run")
            .success());

        // Poll rather than sleep a fixed span: the reader wakes on pipe close,
        // which is fast but not instant.
        let mut observed = SidecarStatus::Ready;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            observed = status.lock().await.clone();
            if !matches!(observed, SidecarStatus::Ready) {
                break;
            }
        }
        assert!(
            matches!(observed, SidecarStatus::Error(_)),
            "an externally killed server must not stay Ready, got {observed:?}"
        );
        drop(process);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_call_to_a_server_that_died_says_it_exited_not_transport_closed() {
        // What the Home GitHub card showed after a second launch's orphan
        // sweep killed the first launch's server: "Transport closed", once per
        // call, with nothing about why.
        let Some(config) = era_config("died", "modern") else {
            return;
        };
        let sup = supervisor();
        sup.start(config).await.expect("modern server should start");
        let pid = sup
            .pid_for("died")
            .await
            .expect("a running server has a pid");
        assert!(std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .expect("kill should run")
            .success());
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if matches!(sup.status("died").await, SidecarStatus::Error(_)) {
                break;
            }
        }
        let err = sup
            .call_tool("died", "echo", None, None, None, false)
            .await
            .expect_err("a dead server cannot answer");
        assert!(err.contains("exited unexpectedly"), "{err}");
        sup.stop("died").await.unwrap();
    }

    #[tokio::test]
    async fn a_deliberate_stop_is_not_reported_as_a_crash() {
        let Some(config) = echo_config("stopped", "normal") else {
            return;
        };
        let (mut process, stderr) = spawn_fixture(&config);
        let status = Arc::new(Mutex::new(SidecarStatus::Ready));
        spawn_stderr_reader(
            "stopped".into(),
            stderr.expect("stderr is piped"),
            status.clone(),
            new_log_buffer(),
            Arc::new(AtomicBool::new(false)),
            Arc::default(),
        );

        // What `stop` does: mark Stopped before shutting anything down, so the
        // stderr EOF that follows is understood as deliberate.
        *status.lock().await = SidecarStatus::Stopped;
        let _ = tokio::time::timeout(timing::STOP_GRACE, process.graceful_shutdown()).await;
        drop(process);
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert_eq!(
            *status.lock().await,
            SidecarStatus::Stopped,
            "a user-initiated stop must not surface as an error"
        );
    }

    // ---- hang handling ---------------------------------------------------

    #[tokio::test]
    async fn timeouts_only_break_a_server_once_they_repeat() {
        let sup = supervisor();
        let status = Arc::new(Mutex::new(SidecarStatus::Ready));
        sup.servers.lock().await.insert(
            "s".into(),
            ServerHandle {
                status: status.clone(),
                log: new_log_buffer(),
                pid: None,
                session: None,
                connection: None,
                companion: CompanionStatus::Unknown,
                consecutive_timeouts: 0,
                folder: None,
            },
        );

        for _ in 1..MAX_CONSECUTIVE_TIMEOUTS {
            assert!(!sup.record_timeout("s").await);
            assert_eq!(sup.status("s").await, SidecarStatus::Ready);
        }
        assert!(sup.record_timeout("s").await);
        assert!(matches!(sup.status("s").await, SidecarStatus::Error(_)));
    }

    #[tokio::test]
    async fn a_successful_request_clears_the_timeout_streak() {
        let sup = supervisor();
        sup.servers.lock().await.insert(
            "s".into(),
            ServerHandle {
                status: Arc::new(Mutex::new(SidecarStatus::Ready)),
                log: new_log_buffer(),
                pid: None,
                session: None,
                connection: None,
                companion: CompanionStatus::Unknown,
                consecutive_timeouts: 0,
                folder: None,
            },
        );

        for _ in 1..MAX_CONSECUTIVE_TIMEOUTS {
            sup.record_timeout("s").await;
        }
        sup.record_success("s").await;
        // The streak restarted, so the next timeout must not be the fatal one.
        assert!(!sup.record_timeout("s").await);
        assert_eq!(sup.status("s").await, SidecarStatus::Ready);
    }

    #[tokio::test]
    async fn an_unknown_server_reads_as_stopped_rather_than_failing() {
        let sup = supervisor();
        assert_eq!(sup.status("nope").await, SidecarStatus::Stopped);
        assert!(sup.logs("nope").await.is_empty());
        assert!(!sup.record_timeout("nope").await);
    }

    #[tokio::test]
    async fn the_log_tail_redacts_credentials_before_it_becomes_an_error() {
        let env = vec![
            (
                "GITHUB_TOKEN".to_string(),
                "ghp_not_a_real_one_000000".to_string(),
            ),
            ("API_KEY".to_string(), "plain-key-123".to_string()),
            ("LOG_LEVEL".to_string(), "debug".to_string()),
        ];
        let secrets = secret_values(&env);
        assert_eq!(secrets.len(), 2, "only credential-named variables");
        let log = new_log_buffer();
        {
            let mut buf = log.lock().await;
            push_log(&mut buf, "auth failed with key plain-key-123");
            push_log(
                &mut buf,
                "using token ghp_not_a_real_one_000000 at debug level",
            );
            push_log(&mut buf, "Authorization: Bearer abc.def.ghi");
        }
        let tail = log_tail(&log, &secrets).await;
        assert!(!tail.contains("plain-key-123"), "{tail}");
        assert!(!tail.contains("ghp_not_a_real_one"), "{tail}");
        assert!(!tail.contains("abc.def.ghi"), "{tail}");
        // Ordinary words survive, including a variable's non-secret value.
        assert!(tail.contains("debug level"), "{tail}");
        // The raw lines stay in the server's own log.
        assert!(log.lock().await.iter().any(|l| l.contains("plain-key-123")));
    }

    #[tokio::test]
    async fn the_log_tail_is_bounded_and_omitted_when_empty() {
        let log = new_log_buffer();
        assert_eq!(log_tail(&log, &[]).await, "");
        {
            let mut buf = log.lock().await;
            for i in 0..20 {
                push_log(&mut buf, &format!("line {i}"));
            }
        }
        let tail = log_tail(&log, &[]).await;
        assert!(
            tail.contains("line 19"),
            "the tail should be the newest lines"
        );
        assert!(!tail.contains("line 14"), "the tail should be bounded");
        assert_eq!(tail.matches(" | ").count(), ERROR_TAIL_LINES - 1);
    }

    /// A server that, like Google's Workspace servers, lets anyone
    /// `initialize` and list its tools and refuses a call with a Bearer
    /// challenge (#1605).
    async fn serve_sign_in_at_call() -> String {
        use axum::http::{header, StatusCode};
        use axum::response::IntoResponse;
        async fn mcp(axum::Json(body): axum::Json<serde_json::Value>) -> axum::response::Response {
            let id = body.get("id").cloned();
            let ok = |result: serde_json::Value| {
                axum::Json(serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result}))
                    .into_response()
            };
            match body["method"].as_str() {
                Some("initialize") => ok(serde_json::json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fake", "version": "0"}
                })),
                Some("tools/list") => ok(serde_json::json!({"tools": [{
                    "name": "read_thing",
                    "inputSchema": {"type": "object"}
                }]})),
                Some("tools/call") => (
                    StatusCode::UNAUTHORIZED,
                    [(
                        header::WWW_AUTHENTICATE,
                        r#"Bearer realm="https://accounts.test/""#,
                    )],
                )
                    .into_response(),
                // A notification has no id and wants no answer.
                _ if id.is_none() => StatusCode::ACCEPTED.into_response(),
                _ => axum::Json(serde_json::json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": {"code": -32601, "message": "Method not found"}
                }))
                .into_response(),
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new().route("/mcp", axum::routing::post(mcp));
        tokio::spawn(async move { axum::serve(listener, app).await });
        format!("http://{addr}/mcp")
    }

    #[tokio::test]
    async fn two_connects_at_once_both_end_connected() {
        let url = serve_sign_in_at_call().await;
        let sup = McpSupervisor::new(None);
        let http = super::super::http::HttpConfig::bearer(&url, None);
        let never = crate::proxy::ProxyUse::Never;
        let (a, b) = tokio::join!(
            sup.connect_remote("g", &http, None, None, never),
            sup.connect_remote("g", &http, None, None, never)
        );
        assert_eq!((a, b), (Ok(()), Ok(())));
        assert_eq!(sup.status("g").await, SidecarStatus::Ready);
        // And one that finds it up leaves it as it is.
        sup.connect_remote("g", &http, None, None, never)
            .await
            .unwrap();
        assert_eq!(sup.list_tools("g").await.unwrap().len(), 1);
        let _ = sup.stop("g").await;
    }

    #[tokio::test]
    async fn a_call_refused_for_a_sign_in_asks_for_one() {
        let url = serve_sign_in_at_call().await;
        let (tx, mut changed) = tokio::sync::mpsc::unbounded_channel();
        let sup = McpSupervisor::new(None).on_tools_changed(tx);
        let http = super::super::http::HttpConfig::bearer(&url, None);
        sup.connect_remote("g", &http, None, None, crate::proxy::ProxyUse::Never)
            .await
            .unwrap();
        assert_eq!(sup.list_tools("g").await.unwrap().len(), 1);

        let err = sup
            .call_tool("g", "read_thing", None, None, None, false)
            .await
            .unwrap_err();
        assert_eq!(err, CALL_NEEDS_SIGN_IN);
        // The row is told, and finds the marker it shows Sign in for.
        assert_eq!(changed.try_recv().unwrap(), "g");
        assert_eq!(
            sup.status("g").await,
            SidecarStatus::Error(sign_in_lapsed())
        );
        let listed = sup.list_tools("g").await.unwrap_err();
        assert!(
            listed.starts_with(super::super::oauth::SIGN_IN_REQUIRED),
            "{listed}"
        );
        let _ = sup.stop("g").await;
    }
}
