//! Shared infrastructure for sidecar process management.
//!
//! The sidecars (llama-server, whisper-server, koko, sd-server) share
//! lifecycle concerns: killing orphaned processes on their port, polling a
//! /health endpoint until ready, capturing ANSI-stripped log lines into a
//! ring buffer, and reporting a `Stopped | Starting | Ready | Error` status
//! to the UI. MCP servers share the status and the log buffer. This module
//! owns those primitives; the desktop app's `sidecar_util` re-exports them
//! and adds its resource and data folders.

use crate::process_util::{kill_pid, Signal};
use crate::sidecar_process::{sidecar_command, spawn_sidecar, SidecarChild, SidecarEvent};
use log::{error, info, log, warn, Level};
use serde::Serialize;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::Receiver;
use tokio::sync::Mutex;
use tokio::time::sleep;

/// Maximum entries kept in a sidecar's in-memory log ring buffer.
/// Constant rather than parameter because every consumer agreed on
/// 1000 before this consolidation.
pub const LOG_RING_BUFFER_SIZE: usize = 1000;

/// Unified lifecycle state for every sidecar.
///
/// Serialized with `#[serde(tag = "type", content = "message")]` so the
/// frontend can pattern-match by `payload.type === "Ready"` for unit
/// variants and `payload.type === "Error"` + `payload.message` for the
/// failure variant. `MicButton.svelte` and `llamaServer.svelte.ts` consume
/// this shape directly.
#[derive(Clone, Debug, Serialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "type", content = "message")]
pub enum SidecarStatus {
    Stopped,
    Starting,
    Ready,
    Error(String),
}

pub type LogBuffer = Arc<Mutex<VecDeque<String>>>;

pub fn new_log_buffer() -> LogBuffer {
    Arc::new(Mutex::new(VecDeque::with_capacity(LOG_RING_BUFFER_SIZE)))
}

/// Snapshot a sidecar's log ring buffer for the UI's log viewer.
pub async fn snapshot_logs(buf: &LogBuffer) -> Vec<String> {
    buf.lock().await.iter().cloned().collect()
}

/// Clear a sidecar's log ring buffer.
pub async fn clear_logs(buf: &LogBuffer) {
    buf.lock().await.clear();
}

/// Strip ANSI escape sequences (color codes, cursor moves) from a log
/// line so the UI's log viewer doesn't render `[31m...[0m` literally.
pub fn strip_ansi(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for esc_c in chars.by_ref() {
                if esc_c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            result.push(c);
        }
    }
    result
}

/// Append a log line to the ring buffer, evicting the oldest entry when
/// at capacity. ANSI is stripped on the way in.
pub fn push_log(buffer: &mut VecDeque<String>, line: &str) {
    if buffer.len() >= LOG_RING_BUFFER_SIZE {
        buffer.pop_front();
    }
    buffer.push_back(strip_ansi(line));
}

/// Default ports for the sidecars. Kept in one place so any process trying
/// to find a sidecar agrees on the number. Mirrored by `PORTS` in
/// `src/lib/ports.ts`.
pub mod ports {
    pub const LLAMA: u16 = 8765;
    pub const WHISPER: u16 = 8766;
    pub const TTS: u16 = 3001;
    /// Pocket TTS, while a conversation speaks with it.
    pub const POCKET: u16 = 3002;
    /// The bundled image engine (sd-server), when it runs.
    pub const IMAGE: u16 = 8767;
    /// A second whisper-server for the video tools, while they transcribe.
    pub const WHISPER_VIDEO: u16 = 8768;
    /// The llama-server that hears voice input with Cohere's Nano.
    pub const NANO: u16 = 8769;
}

/// Common timeouts. Tweak in one place rather than chasing magic
/// numbers across three sidecar files.
pub mod timing {
    use std::time::Duration;

    /// How long to sleep between successive `/health` polls.
    pub const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(500);

    /// Per-request timeout on a /health GET. Short because the endpoint
    /// is supposed to be cheap; if it isn't answering quickly the sidecar
    /// isn't really ready.
    pub const SHORT_HTTP_TIMEOUT: Duration = Duration::from_secs(2);

    /// Sleep between `wait_for_port_release` polls.
    pub const PORT_RELEASE_INTERVAL: Duration = Duration::from_millis(100);

    /// Number of `wait_for_port_release` polls before giving up. 20 ×
    /// 100ms = 2s, matches the implicit cap the three sidecars used
    /// individually before this consolidation.
    pub const PORT_RELEASE_ATTEMPTS: usize = 20;

    /// Overall deadline for a sidecar to answer `/health` and report Ready,
    /// measured from process spawn. Suits the CPU-bound STT/TTS sidecars.
    pub const HEALTH_POLL_TIMEOUT: Duration = Duration::from_secs(30);

    /// Health deadline for the LLM server. It only catches a process that
    /// stays alive but never answers: a crash during the load is reported by
    /// the exit handler, which also runs the context-backoff and CPU-fallback
    /// retries only while the status is still `Starting`. A large model with a
    /// big KV cache can take minutes to load (an 18 GB 35B with a 64K context
    /// took over a minute right after a model switch), so this is generous.
    pub const HEALTH_POLL_TIMEOUT_SLOW: Duration = Duration::from_secs(10 * 60);
}

/// Build a reqwest::Client with a uniform timeout. The builder only
/// fails on configuration mistakes (e.g. invalid TLS roots), so an
/// expect() is sound — there is no runtime failure mode.
pub fn http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .expect("reqwest::Client::builder")
}

/// [`http_client`] that sends `Authorization: Bearer <key>` on every request,
/// for a sidecar started with a per-run key.
pub fn http_client_with_bearer(timeout: Duration, key: &str) -> reqwest::Client {
    let mut auth = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}"))
        .expect("a hex key is a valid header value");
    auth.set_sensitive(true);
    let headers = reqwest::header::HeaderMap::from_iter([(reqwest::header::AUTHORIZATION, auth)]);
    reqwest::Client::builder()
        .timeout(timeout)
        .default_headers(headers)
        .build()
        .expect("reqwest::Client::builder")
}

/// Loopback host every sidecar binds to (`--host`) and every local URL
/// points at. One definition so the bind arg and the URL host can't drift.
pub const LOOPBACK: &str = "127.0.0.1";

fn localhost(port: u16) -> String {
    format!("{LOOPBACK}:{port}")
}

/// `http://127.0.0.1:<port>` — the base URL every sidecar's local HTTP
/// endpoints hang off. One definition so the host/scheme can't drift.
pub fn base_url(port: u16) -> String {
    format!("http://{}", localhost(port))
}

/// `http://127.0.0.1:<port>/health` — the readiness endpoint.
pub fn health_url(port: u16) -> String {
    format!("{}/health", base_url(port))
}

/// Where bundled resources (`binaries/libs`, `binaries/espeak-ng-data`,
/// koko's model) are looked for, in order: in a debug build the source tree's
/// `src-tauri/` first, then the resource dir.
///
/// The source tree comes first because an unbundled build (`tauri build
/// --debug --no-bundle`, the e2e build) on a machine with the package
/// installed gets a `resource_dir` of `/usr/lib/Haruspex`, whose files belong
/// to another version. A release build never looks in the source tree, as
/// [`crate::runtimes::npm_cli_path`] doesn't.
pub fn resource_roots(resource_dir: Option<&Path>) -> Vec<PathBuf> {
    roots_from(resource_dir.map(Path::to_path_buf))
}

/// `src-tauri/`, where a debug build finds what the bundle would carry.
#[cfg(debug_assertions)]
pub fn source_root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| here.to_path_buf())
}

fn roots_from(resource_dir: Option<PathBuf>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(debug_assertions)]
    roots.push(source_root());
    if let Some(dir) = resource_dir {
        if !roots.contains(&dir) {
            roots.push(dir);
        }
    }
    roots
}

/// Directories a bundled sidecar must search for its shared libraries:
/// the executable's own dir (dev: target/debug; prod: install bin dir)
/// plus each resource root's `binaries/libs`, and the resource dir. Order
/// matters — the exe dir wins so a dev symlink shadows a stale packaged copy.
pub fn library_paths(resource_dir: Option<&Path>) -> Vec<String> {
    let mut paths = Vec::new();
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            paths.push(exe_dir.to_string_lossy().to_string());
        }
    }
    let mut push = |dir: &std::path::Path| {
        let s = dir.to_string_lossy().to_string();
        if !paths.contains(&s) {
            paths.push(s);
        }
    };
    for root in resource_roots(resource_dir) {
        let libs_dir = root.join("binaries").join("libs");
        if libs_dir.exists() {
            push(&libs_dir);
        }
    }
    if let Some(resource_dir) = resource_dir {
        push(resource_dir);
    }
    paths
}

/// Apply the platform's shared-library search-path env var
/// (`LD_LIBRARY_PATH` on Linux, `DYLD_LIBRARY_PATH` on macOS, `PATH` on
/// Windows) to a sidecar command, appending any existing value so the
/// process still finds system libraries. Every sidecar spawn routes
/// through this so the path logic lives in exactly one place.
pub fn with_library_paths(cmd: &mut Command, resource_dir: Option<&Path>) {
    let (var, value) = library_path_env(library_paths(resource_dir));
    cmd.env(var, value);
}

/// The platform's shared-library search-path variable, and its value with
/// `dirs` searched first and the inherited value after them.
pub fn library_path_env(mut dirs: Vec<String>) -> (&'static str, String) {
    #[cfg(target_os = "linux")]
    let (var, sep) = ("LD_LIBRARY_PATH", ":");
    #[cfg(target_os = "macos")]
    let (var, sep) = ("DYLD_LIBRARY_PATH", ":");
    #[cfg(target_os = "windows")]
    let (var, sep) = ("PATH", ";");
    let existing = std::env::var(var).unwrap_or_default();
    if !existing.is_empty() {
        dirs.push(existing);
    }
    (var, dirs.join(sep))
}

/// Kill a sidecar's child process if one is running, clearing the handle.
/// No-op when nothing is running. The caller sets the status afterward
/// (the three sidecars track status differently enough that folding it in
/// here doesn't generalize cleanly).
pub async fn kill_child(child: &Mutex<Option<SidecarChild>>, name: &str) -> Result<(), String> {
    if let Some(c) = child.lock().await.take() {
        info!("Stopping {name}");
        c.kill()
            .map_err(|e| format!("Failed to kill {name}: {e}"))?;
    }
    Ok(())
}

/// The level a `tracing` line names (`<time>  INFO target: message`, maybe
/// coloured), or `None` for anything else: a panic, or a C++ sidecar's
/// own output.
fn tracing_level(line: &str) -> Option<Level> {
    let mut plain = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // An ANSI colour: ESC [ ... m
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
            }
        } else {
            plain.push(c);
        }
    }
    plain
        .split_whitespace()
        .take(3)
        .find_map(|word| match word {
            "ERROR" => Some(Level::Error),
            "WARN" => Some(Level::Warn),
            "INFO" => Some(Level::Info),
            "DEBUG" => Some(Level::Debug),
            "TRACE" => Some(Level::Trace),
            _ => None,
        })
}

/// Spawn the async task that drains a sidecar's `SidecarEvent` stream into
/// its log ring buffer and status. Shared by whisper-server and koko (the
/// llama-server reader is richer — GPU classify, crash telemetry, fallback —
/// and stays bespoke).
///
/// - stdout/stderr lines are logged and pushed to `log`. Stderr goes at
///   `stderr_level`: whisper-server writes routine progress there, while
///   sd-server and koko write their errors there. A `tracing` line (koko's)
///   goes at the level it names instead, its INFO at debug.
/// - if a stdout line contains any `ready_markers` substring, status flips
///   `Starting → Ready` (koko's "listening" sniff; pass `&[]` to disable).
/// - on `Terminated`, status flips to `Error` unless it was already `Stopped`.
pub fn spawn_log_reader(
    name: &'static str,
    mut rx: Receiver<SidecarEvent>,
    status: Arc<Mutex<SidecarStatus>>,
    log: LogBuffer,
    ready_markers: &'static [&'static str],
    stderr_level: Level,
) {
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            match event {
                SidecarEvent::Stderr(line) => {
                    let s = String::from_utf8_lossy(&line);
                    let trimmed = s.trim();
                    let level = match tracing_level(trimmed) {
                        // A Rust sidecar's own routine lines (koko's voice
                        // list, each request) are no warnings.
                        Some(Level::Info | Level::Debug | Level::Trace) => Level::Debug,
                        Some(level) => level,
                        None => stderr_level,
                    };
                    log!(level, "{name}: {}", trimmed);
                    let mut buf = log.lock().await;
                    push_log(&mut buf, trimmed);
                }
                SidecarEvent::Stdout(line) => {
                    let s = String::from_utf8_lossy(&line);
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        info!("{name}: {}", trimmed);
                        let mut buf = log.lock().await;
                        push_log(&mut buf, trimmed);
                    }
                    if ready_markers.iter().any(|m| trimmed.contains(m)) {
                        let mut st = status.lock().await;
                        if *st == SidecarStatus::Starting {
                            *st = SidecarStatus::Ready;
                            info!("{name} is ready");
                        }
                    }
                }
                SidecarEvent::Terminated { code, .. } => {
                    let code = code.unwrap_or(-1);
                    warn!("{name} exited with code: {}", code);
                    let mut buf = log.lock().await;
                    push_log(&mut buf, &format!("[terminated] code={}", code));
                    drop(buf);
                    let mut st = status.lock().await;
                    if *st != SidecarStatus::Stopped {
                        *st = SidecarStatus::Error(format!("Exited with code {}", code));
                    }
                }
                _ => {}
            }
        }
    });
}

/// Drive a plain `Arc<Mutex<SidecarStatus>>` from `Starting` to `Ready`
/// (on a successful health poll) or to `Error` (on timeout). Shared by the
/// sidecars whose status is a bare mutex; llama-server tracks status inside
/// a richer generation-guarded struct and handles this itself.
pub async fn drive_status_on_health(status: &Arc<Mutex<SidecarStatus>>, ok: bool, name: &str) {
    let mut s = status.lock().await;
    if ok {
        if *s == SidecarStatus::Starting {
            *s = SidecarStatus::Ready;
        }
    } else if *s == SidecarStatus::Starting {
        error!("{name} health check timed out");
        *s = SidecarStatus::Error("Health check timed out".to_string());
    }
}

/// Spawn the task that health-polls a freshly started sidecar and drives its
/// status from `Starting` to `Ready`, or to `Error` on timeout. It gives up
/// early if something else (a `stop()`, a ready marker in the log) moves the
/// status first. `accept_any` counts any HTTP answer, not just 2xx, as up.
pub fn watch_health(
    status: &Arc<Mutex<SidecarStatus>>,
    url: String,
    name: &'static str,
    timeout: Duration,
    accept_any: bool,
) {
    let status = Arc::clone(status);
    tokio::spawn(async move {
        let check = Arc::clone(&status);
        let ok = poll_health(&url, name, timeout, accept_any, move || {
            let s = Arc::clone(&check);
            async move { *s.lock().await == SidecarStatus::Starting }
        })
        .await;
        drive_status_on_health(&status, ok, name).await;
    });
}

/// Where a host keeps what a sidecar needs: its bundled resources (the
/// library search path) and the orphan registry it records spawns in.
#[derive(Clone, Debug, Default)]
pub struct SidecarHost {
    pub resource_dir: Option<PathBuf>,
    pub registry: Option<PathBuf>,
}

/// What differs between the sidecars that `start_sidecar` launches.
pub struct SidecarStart {
    /// The binary is `haruspex-<name>`.
    pub name: &'static str,
    /// The log and orphan-registry name: `name`, unless two instances of one
    /// binary run at once (voice input's whisper and the video tools').
    pub id: &'static str,
    pub port: u16,
    pub args: Vec<String>,
    /// Extra environment on top of the library search path.
    pub env: Vec<(&'static str, String)>,
    /// Stdout substrings that mean ready; see `spawn_log_reader`.
    pub ready_markers: &'static [&'static str],
    /// The level its stderr is logged at; see `spawn_log_reader`.
    pub stderr_level: Level,
    pub health_url: String,
    /// Count any HTTP answer as up; see `watch_health`.
    pub accept_any: bool,
    /// How long it may take to answer before it counts as failed.
    pub health_timeout: Duration,
}

/// Free the port, spawn the sidecar and start its log reader and health
/// watch, leaving the status at `Starting`. Shared by whisper-server and koko;
/// the caller stops its old child first.
pub async fn start_sidecar(
    host: &SidecarHost,
    spec: SidecarStart,
    child: &Mutex<Option<SidecarChild>>,
    status: &Arc<Mutex<SidecarStatus>>,
    log: &LogBuffer,
) -> Result<(), String> {
    let name = spec.id;
    kill_process_on_port(spec.port, name, host.registry.clone()).await?;
    *status.lock().await = SidecarStatus::Starting;

    let mut cmd = sidecar_command(&format!("haruspex-{}", spec.name))
        .map_err(|e| format!("Failed to create {name} sidecar: {e}"))?;
    cmd.args(&spec.args);
    with_library_paths(&mut cmd, host.resource_dir.as_deref());
    for (key, value) in spec.env {
        cmd.env(key, value);
    }

    let (rx, c) = spawn_sidecar(cmd, name, host.registry.clone())?;
    *child.lock().await = Some(c);

    spawn_log_reader(
        name,
        rx,
        Arc::clone(status),
        Arc::clone(log),
        spec.ready_markers,
        spec.stderr_level,
    );
    watch_health(
        status,
        spec.health_url,
        name,
        spec.health_timeout,
        spec.accept_any,
    );
    Ok(())
}

/// `Ok` when the sidecar is `Ready`; otherwise `Err(not_ready)`. The guard in
/// front of every request a sidecar serves.
pub async fn require_ready(status: &Mutex<SidecarStatus>, not_ready: &str) -> Result<(), String> {
    if *status.lock().await == SidecarStatus::Ready {
        Ok(())
    } else {
        Err(not_ready.to_string())
    }
}

/// Block briefly until `port` stops accepting connections. Used after
/// a kill to confirm the previous process actually let go before we
/// spawn its replacement.
pub async fn wait_for_port_release(port: u16) {
    for _ in 0..timing::PORT_RELEASE_ATTEMPTS {
        if std::net::TcpStream::connect(localhost(port)).is_err() {
            return;
        }
        sleep(timing::PORT_RELEASE_INTERVAL).await;
    }
    warn!("Failed to free port {port}");
}

/// If a process of ours is bound to `port`, terminate it and wait for the port
/// to release. No-op when the port is already free.
///
/// Only our own processes are killed: a binary run from our install directory,
/// or one the sidecar registry recorded at that pid. This used to kill whatever
/// held the port, which would take down a user's own llama-server on 8765.
/// A port held by something else is an error naming that program, so the
/// sidecar's start fails with a reason Settings can show.
pub async fn kill_process_on_port(
    port: u16,
    name: &str,
    registry: Option<std::path::PathBuf>,
) -> Result<(), String> {
    if std::net::TcpStream::connect(localhost(port)).is_err() {
        return Ok(());
    }
    warn!("Port {port} for {name} is occupied, checking who holds it");

    let our_dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let recorded = registry
        .as_deref()
        .map(crate::orphans::load)
        .unwrap_or_default();

    for pid in pids_on_port(port) {
        let command = crate::orphans::pid_command(pid);
        if !is_ours(pid, command.as_deref(), &our_dir, &recorded) {
            let held_by = command.unwrap_or_else(|| format!("pid {pid}"));
            warn!("Port {port} for {name} is held by {held_by}, not ours — not killing it");
            return Err(format!(
                "Port {port} is in use by another program ({held_by}), so {name} cannot start."
            ));
        }
        info!("Killing our stale {name} (pid {pid}) on port {port}");
        kill_pid(pid, Signal::Term, false);
    }

    wait_for_port_release(port).await;
    Ok(())
}

/// Is the process at `pid`, with this command line, one of ours?
fn is_ours(
    pid: u32,
    command: Option<&str>,
    our_dir: &str,
    recorded: &[crate::orphans::RunningServer],
) -> bool {
    let Some(command) = command else {
        return false;
    };
    (!our_dir.is_empty() && command.contains(our_dir))
        || recorded
            .iter()
            .any(|r| r.pid == pid && crate::orphans::command_matches(&r.program, Some(command)))
}

/// The pids listening on `port`.
fn pids_on_port(port: u16) -> Vec<u32> {
    #[cfg(unix)]
    let pids = std::process::Command::new("lsof")
        .args(["-t", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default();
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    #[cfg(windows)]
    let pids = std::process::Command::new("netstat")
        .args(["-ano"])
        .creation_flags(crate::process_util::CREATE_NO_WINDOW)
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| l.contains(&format!(":{port} ")) && l.contains("LISTENING"))
                .filter_map(|l| l.split_whitespace().last()?.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    pids
}

/// Poll `url` (typically a `/health` endpoint) until it returns 2xx,
/// the caller's `keep_going` predicate returns false, or `timeout`
/// elapses. Returns true on a successful poll, false on caller-abort
/// or timeout.
///
/// The caller is responsible for transitioning status on success —
/// this function only reports the outcome. `keep_going` is invoked
/// *before* each sleep+poll, so a caller that wants to short-circuit
/// when status moves away from `Starting` can do so without racing
/// the loop body.
///
/// `accept_any` treats *any* HTTP response as success rather than only
/// 2xx — koko's root endpoint may answer 4xx yet still mean "process is
/// up", so its readiness backstop sets this true.
pub async fn poll_health<F, Fut>(
    url: &str,
    name: &'static str,
    timeout: Duration,
    accept_any: bool,
    keep_going: F,
) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let client = http_client(timing::SHORT_HTTP_TIMEOUT);
    poll_health_with(&client, url, name, timeout, accept_any, keep_going).await
}

/// [`poll_health`] with a client of the caller's, for a sidecar whose
/// readiness route wants a key.
pub async fn poll_health_with<F, Fut>(
    client: &reqwest::Client,
    url: &str,
    name: &'static str,
    timeout: Duration,
    accept_any: bool,
    mut keep_going: F,
) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let attempts = (timeout.as_millis() / timing::HEALTH_POLL_INTERVAL.as_millis()) as usize;
    for _ in 0..attempts {
        if !keep_going().await {
            return false;
        }
        sleep(timing::HEALTH_POLL_INTERVAL).await;
        if let Ok(resp) = client.get(url).send().await {
            if resp.status().is_success() || accept_any {
                info!("{name} health check passed");
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tracing_line_is_logged_at_its_own_level() {
        use log::Level;
        let coloured = "\x1b[2m1797451470.840\x1b[0m \x1b[32m INFO\x1b[0m \x1b[2mkoko\x1b[0m: \
                        Initializing TTS instance [00] (1/2)";
        assert_eq!(super::tracing_level(coloured), Some(Level::Info));
        assert_eq!(
            super::tracing_level("1797451470.84  WARN kokoros: voice missing"),
            Some(Level::Warn)
        );
        assert_eq!(
            super::tracing_level("1797451470.84 ERROR koko: no model"),
            Some(Level::Error)
        );
        // Not a tracing line: the sidecar's stderr level stands.
        assert_eq!(
            super::tracing_level("thread 'main' panicked at src/main.rs:12: INFO"),
            None
        );
        assert_eq!(
            super::tracing_level("whisper_init_from_file: loading"),
            None
        );
    }

    #[test]
    fn library_path_env_searches_the_given_dirs_first() {
        let (var, value) = library_path_env(vec!["/first".into(), "/second".into()]);
        #[cfg(target_os = "linux")]
        assert_eq!(var, "LD_LIBRARY_PATH");
        #[cfg(target_os = "macos")]
        assert_eq!(var, "DYLD_LIBRARY_PATH");
        #[cfg(target_os = "windows")]
        assert_eq!(var, "PATH");
        let sep = if cfg!(windows) { ";" } else { ":" };
        assert!(value.starts_with(&format!("/first{sep}/second")), "{value}");
    }

    use super::*;
    use crate::orphans::RunningServer;

    fn record(pid: u32, program: &str) -> RunningServer {
        RunningServer {
            id: "sd-server".into(),
            pid,
            started_at: 0,
            program: program.into(),
            owner: None,
        }
    }

    // Tests build with debug assertions, so the source tree is a root.
    #[test]
    fn the_source_tree_comes_before_an_installed_package() {
        let tree = source_root();
        assert!(tree.join("tauri.conf.json").is_file(), "{}", tree.display());
        let installed = PathBuf::from("/usr/lib/Haruspex");
        assert_eq!(
            roots_from(Some(installed.clone())),
            vec![tree.clone(), installed]
        );
        assert_eq!(roots_from(Some(tree.clone())), vec![tree.clone()]);
        assert_eq!(roots_from(None), vec![tree]);
    }

    #[test]
    fn our_install_directory_makes_a_process_ours() {
        let dir = "/opt/haruspex";
        assert!(is_ours(
            7,
            Some("/opt/haruspex/llama-server --port 8765"),
            dir,
            &[]
        ));
        assert!(!is_ours(
            7,
            Some("/usr/bin/llama-server --port 8765"),
            dir,
            &[]
        ));
        assert!(
            !is_ours(7, None, dir, &[]),
            "a vanished process is not ours to kill"
        );
    }

    #[test]
    fn a_recorded_pid_is_ours_only_while_it_runs_what_we_recorded() {
        // An AppImage mounts at a new path every launch, so an orphan from the
        // last one is not under today's directory; the registry vouches for it.
        let rec = [record(7, "/tmp/.mount_abc/sd-server")];
        assert!(is_ours(
            7,
            Some("/tmp/.mount_abc/sd-server --listen-port 8767"),
            "/tmp/.mount_new",
            &rec
        ));
        assert!(
            !is_ours(7, Some("/usr/bin/firefox"), "/tmp/.mount_new", &rec),
            "pid reused"
        );
        assert!(
            !is_ours(
                8,
                Some("/tmp/.mount_abc/sd-server"),
                "/tmp/.mount_new",
                &rec
            ),
            "other pid"
        );
    }

    #[test]
    fn an_empty_install_directory_matches_nothing() {
        assert!(!is_ours(7, Some("/anything"), "", &[]));
    }

    /// Someone else's server on the port is left running and named.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_port_held_by_another_program_is_left_alone() {
        if std::process::Command::new("lsof")
            .arg("-v")
            .output()
            .is_err()
        {
            return; // no lsof: the holder cannot be found on this machine
        }
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let Ok(mut other) = std::process::Command::new("python3")
            .args([
                "-c",
                &format!(
                    "import socket,time;s=socket.socket();s.bind(('127.0.0.1',{port}));s.listen();time.sleep(30)"
                ),
            ])
            .spawn()
        else {
            return; // no python3: nothing to hold the port with
        };
        // Wait until python3 is genuinely listening, and say so when it never
        // is. `kill_process_on_port` returns `Ok(())` the moment nothing holds
        // the port, so a holder that has not come up yet does not fail this
        // test's subject — it panics on `expect_err` with `not ours: ()`, which
        // names neither the port nor Python. The budget was one second, which a
        // cold interpreter on a loaded CI runner can miss.
        //
        // The early-exit check matters as much as the budget: the port is found
        // by binding a probe listener and dropping it, so python3 can lose the
        // race for it and die with "Address already in use" — and then waiting
        // longer cannot help.
        let mut held = false;
        for _ in 0..200 {
            if std::net::TcpStream::connect(localhost(port)).is_ok() {
                held = true;
                break;
            }
            if let Ok(Some(status)) = other.try_wait() {
                eprintln!("skipping: python3 exited before binding {port} ({status})");
                return;
            }
            sleep(Duration::from_millis(50)).await;
        }
        if !held {
            eprintln!("skipping: python3 never bound {port} within 10s");
            let _ = other.kill();
            let _ = other.wait();
            return;
        }

        let err = kill_process_on_port(port, "test-sidecar", None)
            .await
            .expect_err("a port held by python3 must be reported, not killed");
        // Named by its command line, whatever the platform calls Python
        // (macOS: ".../Python.app/Contents/MacOS/Python").
        assert!(
            err.contains("another program") && err.to_lowercase().contains("python"),
            "{err}"
        );
        assert!(
            other.try_wait().unwrap().is_none(),
            "python3 must still be running"
        );
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
