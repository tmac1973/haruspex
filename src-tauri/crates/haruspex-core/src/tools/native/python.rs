//! Native host-side sandboxed Python runner backed by bundled `uv` (or system
//! `python3` fallback in test/headless environments) with per-session scratch
//! isolation, env scrubbing, secret redaction, timeout/output caps, and
//! network-policy enforcement.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::secrets::SecretRedactor;
use crate::sync_util::LockExt;
use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput};
use crate::tools::native::python_proxy::{
    read_bounded_stream, ProxyEndpoint, PythonNetMode, PythonNetProxy,
};
use crate::tools::registry::{
    NativeTool, ToolDefinition, ToolExecContext, ToolMeta, ToolModeProfile,
};

/// Pinned core scientific packages installed lazily when `uv` bootstraps the
/// managed sandbox venv at `<app_data>/python-sandbox/`.
pub const CORE_PYTHON_PACKAGES: &[&str] = &[
    "numpy",
    "pandas",
    "matplotlib",
    "scipy",
    "pillow",
    "openpyxl",
    "python-docx",
    "requests",
];

/// Default execution timeout (seconds) for a single `run_python` call.
pub const DEFAULT_PYTHON_TIMEOUT_SECS: u64 = 60;
/// Hard upper bound on `timeout_secs` accepted from tool/RPC callers.
pub const MAX_PYTHON_TIMEOUT_SECS: u64 = 300;
/// Default cap on stdout and stderr captured per invocation (256 KB each).
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 256 * 1024;

/// `program`, with no console window of its own on Windows.
fn hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(program);
    crate::no_window::apply(cmd.as_std_mut());
    cmd
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PythonExecutionRequest {
    pub session_id: String,
    pub code: String,
    #[serde(default)]
    pub workdir: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub allow_network: bool,
    /// Optional explicit network mode (`none` | `internet` | `lan` | `all`).
    /// When omitted, `allow_network == true` maps to `internet` (not `all`),
    /// and `false` maps to `none`.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub net_mode: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PythonExecutionResult {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
    pub created_files: Vec<String>,
    #[serde(default)]
    pub image_data_urls: Vec<String>,
}

/// Pluggable OS-sandboxed Python executor. `haruspex-core` provides a default
/// [`UvPythonSandboxRunner`] with scrubbed env + isolated scratch dir, and
/// `src-tauri` can wrap it with OS-level `command_sandbox` (`bwrap`/Seatbelt/JobObject).
#[async_trait]
pub trait PythonSandboxRunner: Send + Sync {
    async fn run(
        &self,
        req: PythonExecutionRequest,
        redactor: &SecretRedactor,
        cancel: CancellationToken,
    ) -> Result<PythonExecutionResult, String>;

    async fn reset_session(&self, session_id: &str) -> Result<(), String>;

    /// Add `packages` to the environment every session runs in, and say what
    /// was installed. Runs on the host, outside the sandbox: a run cannot
    /// write to its own environment.
    async fn install_packages(
        &self,
        _packages: &[String],
        _cancel: CancellationToken,
    ) -> Result<String, String> {
        Err("This Python runtime cannot install packages.".into())
    }

    /// Sessions are gone (`session_ids`; none when the host is only tidying
    /// up): drop their scratch files, and let the sandbox give
    /// back what it holds on any folder outside `in_use` (the working
    /// folders sessions still name).
    async fn forget_sessions(&self, _session_ids: &[String], _in_use: Vec<PathBuf>) {}
}

/// Pluggable OS-level command sandbox wrapper injected by the host (`src-tauri`'s
/// `command_sandbox` using Linux user/mount/PID/net namespaces or macOS Seatbelt).
pub trait PythonCommandWrapper: Send + Sync {
    fn wrap_command(
        &self,
        cmd: Command,
        cwd: &Path,
        scratch: &Path,
        isolate_network: bool,
    ) -> Result<Command, String>;

    /// Give back what the sandbox holds on folders no session uses: on
    /// Windows, the AppContainer grants made on each working folder and on
    /// `python`'s environment and interpreter. `in_use` lists the folders to
    /// keep. Blocking; nothing to do where a sandbox leaves no trace.
    fn release_folders(&self, _in_use: &[PathBuf], _python: &Path) {}
}

/// Configuration for [`UvPythonSandboxRunner`].
#[derive(Clone)]
pub struct PythonSandboxConfig {
    pub venv_dir: PathBuf,
    pub scratch_root: PathBuf,
    pub uv_path: Option<PathBuf>,
    pub install_core_packages: bool,
    pub timeout_secs: u64,
    pub max_output_bytes: usize,
    pub command_wrapper: Option<Arc<dyn PythonCommandWrapper>>,
}

impl std::fmt::Debug for PythonSandboxConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PythonSandboxConfig")
            .field("venv_dir", &self.venv_dir)
            .field("scratch_root", &self.scratch_root)
            .field("uv_path", &self.uv_path)
            .field("install_core_packages", &self.install_core_packages)
            .field("timeout_secs", &self.timeout_secs)
            .field("max_output_bytes", &self.max_output_bytes)
            .field("has_command_wrapper", &self.command_wrapper.is_some())
            .finish()
    }
}

impl PythonSandboxConfig {
    /// A runner that keeps its environment and its scratch files in `root`.
    ///
    /// Sandboxed Python reads and writes this folder, so it must hold nothing
    /// else: a host that hides its own data from the sandbox cannot hide a
    /// folder the sandbox works in.
    pub fn in_dir(root: &Path) -> Self {
        Self {
            venv_dir: root.join("python-sandbox"),
            scratch_root: root.join("python-scratch"),
            uv_path: None,
            install_core_packages: true,
            timeout_secs: DEFAULT_PYTHON_TIMEOUT_SECS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            command_wrapper: None,
        }
    }
}

/// Discover a `uv` binary on `PATH` or common user install locations (`~/.local/bin/uv`, `~/.cargo/bin/uv`).
pub fn discover_uv_binary() -> Option<PathBuf> {
    let mut probe = std::process::Command::new("uv");
    crate::no_window::apply(&mut probe);
    if probe
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from("uv"));
    }
    if let Some(home) = crate::host_util::home_dir() {
        for rel in [".local/bin/uv", ".cargo/bin/uv"] {
            let cand = home.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Managed `uv` virtual-environment Python runner with lazy bootstrap.
pub struct UvPythonSandboxRunner {
    cfg: PythonSandboxConfig,
    python_bin: OnceCell<PathBuf>,
}

impl UvPythonSandboxRunner {
    pub fn new(cfg: PythonSandboxConfig) -> Self {
        Self {
            cfg,
            python_bin: OnceCell::new(),
        }
    }

    fn sanitize_session_id(session_id: &str) -> String {
        let cleaned: String = session_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(64)
            .collect();
        if cleaned.is_empty() {
            "default".to_string()
        } else {
            cleaned
        }
    }

    fn session_dir(&self, session_id: &str) -> PathBuf {
        self.cfg
            .scratch_root
            .join(Self::sanitize_session_id(session_id))
    }

    fn venv_python_path(venv_dir: &Path) -> PathBuf {
        #[cfg(windows)]
        {
            venv_dir.join("Scripts").join("python.exe")
        }
        #[cfg(not(windows))]
        {
            venv_dir.join("bin").join("python")
        }
    }

    async fn ensure_python_bin(&self) -> Result<PathBuf, String> {
        self.python_bin
            .get_or_try_init(|| async {
                let venv_py = Self::venv_python_path(&self.cfg.venv_dir);
                let marker = self.cfg.venv_dir.join(".haruspex_packages_v2");
                if venv_py.is_file() {
                    if self.cfg.install_core_packages && !marker.is_file() {
                        if let Some(uv) = &self.cfg.uv_path {
                            let uv_ok = uv.is_file() || uv.as_os_str() == "uv";
                            if uv_ok {
                                let status = hidden(uv)
                                    .arg("pip")
                                    .arg("install")
                                    .arg("--python")
                                    .arg(&venv_py)
                                    .args(CORE_PYTHON_PACKAGES)
                                    .status()
                                    .await;
                                if matches!(status, Ok(s) if s.success()) {
                                    let _ = tokio::fs::write(&marker, b"ok").await;
                                }
                            }
                        }
                    }
                    return Ok(venv_py);
                }
                if let Some(uv) = &self.cfg.uv_path {
                    let uv_ok = uv.is_file() || uv.as_os_str() == "uv";
                    if uv_ok {
                        if let Some(parent) = self.cfg.venv_dir.parent() {
                            let _ = tokio::fs::create_dir_all(parent).await;
                        }
                        let venv_status = hidden(uv)
                            .arg("venv")
                            .arg(&self.cfg.venv_dir)
                            .status()
                            .await;
                        if matches!(venv_status, Ok(s) if s.success()) && venv_py.is_file() {
                            if self.cfg.install_core_packages {
                                let status = hidden(uv)
                                    .arg("pip")
                                    .arg("install")
                                    .arg("--python")
                                    .arg(&venv_py)
                                    .args(CORE_PYTHON_PACKAGES)
                                    .status()
                                    .await;
                                if matches!(status, Ok(s) if s.success()) {
                                    let _ = tokio::fs::write(&marker, b"ok").await;
                                }
                            }
                            return Ok(venv_py);
                        }
                    }
                }
                // Fallback to system python3 / python (for CI/test environments where bundled uv is a stub).
                for candidate in ["python3", "python"] {
                    // The interpreter itself, as it names itself: `python3` on
                    // PATH may be a script that runs it (a pyenv or asdf
                    // shim), whose target is in a folder the sandbox hides.
                    let out = hidden(candidate)
                        .args(["-c", "import sys; print(sys.executable)"])
                        .output()
                        .await;
                    if let Some(out) = out.ok().filter(|o| o.status.success()) {
                        let real = String::from_utf8_lossy(&out.stdout).trim().to_string();
                        return Ok(if Path::new(&real).is_absolute() {
                            PathBuf::from(real)
                        } else {
                            PathBuf::from(candidate)
                        });
                    }
                }
                Err("Python runtime unavailable (bundled uv and system python3 not found)".into())
            })
            .await
            .cloned()
    }

    fn list_files_snapshot(dir: &Path) -> HashMap<String, Option<SystemTime>> {
        let mut out = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if !name.starts_with(".haruspex_") {
                        let mtime = entry.metadata().ok().and_then(|m| m.modified().ok());
                        out.insert(name.to_string(), mtime);
                    }
                }
            }
        }
        out
    }

    fn diff_new_or_modified(
        dir: &Path,
        before: &HashMap<String, Option<SystemTime>>,
        after: &HashMap<String, Option<SystemTime>>,
    ) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for (name, after_mtime) in after {
            let changed = match before.get(name) {
                None => true,
                Some(before_mtime) => before_mtime != after_mtime,
            };
            if changed {
                out.push(dir.join(name));
            }
        }
        out
    }

    fn encode_image_artifact(path: &Path) -> Option<String> {
        const MAX_IMAGE_BYTES: u64 = 2 * 1024 * 1024;
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        let mime = match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            _ => return None,
        };
        let meta = std::fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_IMAGE_BYTES {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        Some(format!("data:{mime};base64,{b64}"))
    }
}

#[async_trait]
impl PythonSandboxRunner for UvPythonSandboxRunner {
    async fn run(
        &self,
        req: PythonExecutionRequest,
        redactor: &SecretRedactor,
        cancel: CancellationToken,
    ) -> Result<PythonExecutionResult, String> {
        let python = self.ensure_python_bin().await?;
        let scratch = self.session_dir(&req.session_id);
        tokio::fs::create_dir_all(&scratch)
            .await
            .map_err(|e| format!("failed to create python scratch dir: {e}"))?;

        let cwd = req
            .workdir
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| scratch.clone());

        let before_scratch = Self::list_files_snapshot(&scratch);
        let before_cwd = if cwd != scratch {
            Some(Self::list_files_snapshot(&cwd))
        } else {
            None
        };
        let run_id = uuid::Uuid::new_v4().simple().to_string();
        let script_path = scratch.join(format!(".haruspex_run_{run_id}.py"));

        // Auto-save matplotlib figures both on `plt.show()` AND at process exit so
        // charts surface as inline artifacts even when scripts call `plt.show(); plt.close()`.
        let scratch_json = serde_json::to_string(&scratch.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "\"\"".into());
        let mpl_hook = format!(
            "import atexit as _hs_atexit, builtins as _hs_builtins, os as _hs_os, sys as _hs_sys\n\
             _hs_fig_idx = 0\n\
             _hs_saved_figs = set()\n\
             def _hs_save_open_figs(_plt=None):\n\
             \x20   global _hs_fig_idx\n\
             \x20   if _plt is None:\n\
             \x20       _plt = _hs_sys.modules.get('matplotlib.pyplot')\n\
             \x20   if _plt is None:\n\
             \x20       return\n\
             \x20   for _num in list(_plt.get_fignums()):\n\
             \x20       _fig = _plt.figure(_num)\n\
             \x20       if id(_fig) in _hs_saved_figs:\n\
             \x20           continue\n\
             \x20       _hs_fig_idx += 1\n\
             \x20       try:\n\
             \x20           _fig.savefig(_hs_os.path.join({scratch_json}, f'_haruspex_chart_{run_id}_{{_hs_fig_idx}}.png'), dpi=150, bbox_inches='tight')\n\
             \x20           _hs_saved_figs.add(id(_fig))\n\
             \x20       except Exception:\n\
             \x20           pass\n\
             def _hs_patch_plt(_plt):\n\
             \x20   _orig_show = getattr(_plt, 'show', None)\n\
             \x20   if _orig_show is None or getattr(_orig_show, '_hs_wrapped', False):\n\
             \x20       return\n\
             \x20   def _hs_show(*a, **k):\n\
             \x20       _hs_save_open_figs(_plt)\n\
             \x20       return _orig_show(*a, **k)\n\
             \x20   _hs_show._hs_wrapped = True\n\
             \x20   _plt.show = _hs_show\n\
             _hs_orig_import = _hs_builtins.__import__\n\
             def _hs_import(name, globals=None, locals=None, fromlist=(), level=0):\n\
             \x20   _mod = _hs_orig_import(name, globals, locals, fromlist, level)\n\
             \x20   _plt = _hs_sys.modules.get('matplotlib.pyplot')\n\
             \x20   if _plt is not None:\n\
             \x20       _hs_patch_plt(_plt)\n\
             \x20   return _mod\n\
             _hs_builtins.__import__ = _hs_import\n\
             _hs_atexit.register(_hs_save_open_figs)\n"
        );
        // Determine network access policy (`none` | `internet` | `lan` | `all`).
        let net_mode = match req.net_mode.as_deref() {
            Some(raw) => PythonNetMode::parse(raw),
            None => {
                if req.allow_network {
                    PythonNetMode::Internet
                } else {
                    PythonNetMode::None
                }
            }
        };

        // For `internet` and `lan`, run a host-side policy-enforcing HTTP/HTTPS CONNECT
        // proxy so normal Python HTTP/HTTPS calls work while blocking raw-socket bypasses
        // and forbidden destinations (loopback/localhost, and LAN in `internet` mode).
        let use_os_sandbox = self.cfg.command_wrapper.is_some();
        let isolate_network = !matches!(net_mode, PythonNetMode::All);
        // A Windows AppContainer can't reach this computer's loopback at all,
        // so even `all` goes through the proxy there, which lets it through.
        let via_proxy = matches!(net_mode, PythonNetMode::Internet | PythonNetMode::Lan)
            || (cfg!(windows) && use_os_sandbox && matches!(net_mode, PythonNetMode::All));
        let mut _proxy_guard: Option<PythonNetProxy> = None;
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut proxy_preamble = String::new();
        let mut direct_proxy_url: Option<String> = None;

        if via_proxy {
            #[cfg(unix)]
            let started = if use_os_sandbox && cfg!(target_os = "linux") {
                let sock_path = scratch.join(format!(".haruspex_net_{run_id}.sock"));
                PythonNetProxy::start_unix(&sock_path, net_mode)
            } else {
                PythonNetProxy::start_tcp(net_mode).await
            };
            #[cfg(windows)]
            let started = if use_os_sandbox {
                PythonNetProxy::start_pipe(net_mode)
            } else {
                PythonNetProxy::start_tcp(net_mode).await
            };
            #[cfg(not(any(unix, windows)))]
            let started = PythonNetProxy::start_tcp(net_mode).await;
            #[cfg(test)]
            let started = if tests::FAIL_PROXY_START.with(std::cell::Cell::get) {
                drop(started);
                Err("refused by the test".to_string())
            } else {
                started
            };

            match started {
                Ok(proxy) => {
                    match &proxy.endpoint {
                        #[cfg(unix)]
                        ProxyEndpoint::UnixSocket(sock_path) => {
                            let sock_json =
                                serde_json::to_string(&sock_path.to_string_lossy().into_owned())
                                    .unwrap_or_else(|_| "\"\"".into());
                            // Inside Linux CLONE_NEWNET, bridge 127.0.0.1:<ephemeral> -> host UDS
                            // policy proxy so standard HTTP_PROXY/HTTPS_PROXY libraries work
                            // seamlessly while direct raw sockets have no network route out.
                            proxy_preamble = format!(
                                "import os as _hnp_os, socket as _hnp_sock, threading as _hnp_thr\n\
                                 def _hnp_start_bridge(_uds_path):\n\
                                 \x20   # A socket address holds 107 bytes; reach it through a handle on its folder.\n\
                                 \x20   _uds_dir = _hnp_os.open(_hnp_os.path.dirname(_uds_path), _hnp_os.O_RDONLY | _hnp_os.O_DIRECTORY)\n\
                                 \x20   _uds_short = '/proc/self/fd/' + str(_uds_dir) + '/' + _hnp_os.path.basename(_uds_path)\n\
                                 \x20   _srv = _hnp_sock.socket(_hnp_sock.AF_INET, _hnp_sock.SOCK_STREAM)\n\
                                 \x20   _srv.setsockopt(_hnp_sock.SOL_SOCKET, _hnp_sock.SO_REUSEADDR, 1)\n\
                                 \x20   _srv.bind(('127.0.0.1', 0))\n\
                                 \x20   _srv.listen(32)\n\
                                 \x20   _port = _srv.getsockname()[1]\n\
                                 \x20   def _pump(a, b):\n\
                                 \x20       try:\n\
                                 \x20           while True:\n\
                                 \x20               _d = a.recv(16384)\n\
                                 \x20               if not _d: break\n\
                                 \x20               b.sendall(_d)\n\
                                 \x20       except Exception: pass\n\
                                 \x20       finally:\n\
                                 \x20           try: b.shutdown(_hnp_sock.SHUT_WR)\n\
                                 \x20           except Exception: pass\n\
                                 \x20   def _handle(_cli):\n\
                                 \x20       try:\n\
                                 \x20           _up = _hnp_sock.socket(_hnp_sock.AF_UNIX, _hnp_sock.SOCK_STREAM)\n\
                                 \x20           _up.connect(_uds_short)\n\
                                 \x20       except Exception:\n\
                                 \x20           _cli.close(); return\n\
                                 \x20       _t1 = _hnp_thr.Thread(target=_pump, args=(_cli, _up), daemon=True)\n\
                                 \x20       _t2 = _hnp_thr.Thread(target=_pump, args=(_up, _cli), daemon=True)\n\
                                 \x20       _t1.start(); _t2.start(); _t1.join(); _t2.join()\n\
                                 \x20       _cli.close(); _up.close()\n\
                                 \x20   def _accept():\n\
                                 \x20       while True:\n\
                                 \x20           try:\n\
                                 \x20               _c, _ = _srv.accept()\n\
                                 \x20               _hnp_thr.Thread(target=_handle, args=(_c,), daemon=True).start()\n\
                                 \x20           except Exception: break\n\
                                 \x20   _hnp_thr.Thread(target=_accept, daemon=True).start()\n\
                                 \x20   return f'http://127.0.0.1:{{_port}}'\n\
                                 _hnp_url = _hnp_start_bridge({sock_json})\n\
                                 for _k in ('HTTP_PROXY', 'HTTPS_PROXY', 'http_proxy', 'https_proxy'):\n\
                                 \x20   _hnp_os.environ[_k] = _hnp_url\n"
                            );
                        }
                        #[cfg(windows)]
                        ProxyEndpoint::Pipe(pipe) => {
                            proxy_preamble = windows_pipe_bridge(pipe, proxy.key().unwrap_or(""));
                        }
                        ProxyEndpoint::Tcp(_) => {
                            direct_proxy_url = proxy.tcp_url();
                        }
                    }
                    _proxy_guard = Some(proxy);
                }
                // Never run without the proxy. The OS sandbox would leave
                // Python with no network at all (Linux's network namespace,
                // macOS's profile with no proxy port, Windows' isolated
                // AppContainer), but a runner with no `command_wrapper` would
                // run it with the open network its mode was meant to limit.
                Err(e) => {
                    log::error!("[python-sandbox] failed to start policy proxy: {e}");
                    return Err(format!(
                        "Python didn't run: its network policy proxy failed to start ({e})"
                    ));
                }
            }
        }

        // Defense-in-depth Python socket block when network is disabled.
        let net_block = if !matches!(net_mode, PythonNetMode::None) {
            String::new()
        } else {
            "import socket as _hs_sock\n\
             class _HsBlockedSocket(_hs_sock.socket):\n\
             \x20   def __init__(self, *a, **k): raise PermissionError('Network access is disabled in Python sandbox')\n\
             def _hs_block(*a, **k): raise PermissionError('Network access is disabled in Python sandbox')\n\
             _hs_sock.socket = _HsBlockedSocket\n\
             _hs_sock.create_connection = _hs_block\n"
                .to_string()
        };
        let full_source = format!("{mpl_hook}{proxy_preamble}{net_block}{}\n", req.code);
        tokio::fs::write(&script_path, &full_source)
            .await
            .map_err(|e| format!("failed to write python script: {e}"))?;

        let mut cmd = Command::new(&python);
        cmd.arg("-I")
            .arg(&script_path)
            .current_dir(&cwd)
            .env_clear()
            .env("HOME", &scratch)
            .env("TMPDIR", &scratch)
            .env("TEMP", &scratch)
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("MPLBACKEND", "Agg")
            .env("MPLCONFIGDIR", &scratch);
        if let Ok(path_env) = std::env::var("PATH") {
            cmd.env("PATH", path_env);
        }
        if matches!(net_mode, PythonNetMode::None) {
            cmd.env("HARUSPEX_NO_NETWORK", "1");
        } else {
            for var in [
                "SSL_CERT_FILE",
                "SSL_CERT_DIR",
                "REQUESTS_CA_BUNDLE",
                "CURL_CA_BUNDLE",
                "NO_PROXY",
            ] {
                if let Ok(val) = std::env::var(var) {
                    cmd.env(var, val);
                }
            }
            if let Some(ref purl) = direct_proxy_url {
                cmd.env("HTTP_PROXY", purl)
                    .env("HTTPS_PROXY", purl)
                    .env("http_proxy", purl)
                    .env("https_proxy", purl);
            } else if matches!(net_mode, PythonNetMode::All) {
                for var in ["HTTP_PROXY", "HTTPS_PROXY"] {
                    if let Ok(val) = std::env::var(var) {
                        // Never forward embedded proxy credentials (`user:pass@host`) into
                        // agent-executed Python scripts where `os.environ` can read them.
                        let scrubbed = strip_proxy_userinfo(&val);
                        if !scrubbed.is_empty() {
                            cmd.env(var, scrubbed);
                        }
                    }
                }
            }
        }

        if let Some(wrapper) = &self.cfg.command_wrapper {
            cmd = wrapper.wrap_command(cmd, &cwd, &scratch, isolate_network)?;
            cmd.current_dir(&cwd);
        }
        crate::no_window::apply(cmd.as_std_mut());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        {
            // Place the child in its own process group so timeout/cancel kills
            // all backgrounded grandchildren cleanly via `kill(-pgid, SIGKILL)`.
            cmd.process_group(0);
        }

        let timeout_secs = req
            .timeout_secs
            .unwrap_or(self.cfg.timeout_secs)
            .clamp(1, MAX_PYTHON_TIMEOUT_SECS);
        let timeout = Duration::from_secs(timeout_secs);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to execute python: {e}"))?;
        let child_pid = child.id();
        let max_bytes = self.cfg.max_output_bytes;
        let stdout_task = child
            .stdout
            .take()
            .map(|r| tokio::spawn(read_bounded_stream(r, max_bytes)));
        let stderr_task = child
            .stderr
            .take()
            .map(|r| tokio::spawn(read_bounded_stream(r, max_bytes)));

        let kill_group = |pid: Option<u32>| {
            #[cfg(unix)]
            if let Some(p) = pid {
                // SAFETY: `p` is the process group leader created by `process_group(0)`.
                unsafe {
                    libc::kill(-(p as libc::pid_t), libc::SIGKILL);
                }
            }
            #[cfg(not(unix))]
            let _ = pid;
        };

        let status = tokio::select! {
            _ = cancel.cancelled() => {
                kill_group(child_pid);
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = tokio::fs::remove_file(&script_path).await;
                return Err("Python execution cancelled".into());
            }
            res = tokio::time::timeout(timeout, child.wait()) => {
                match res {
                    Ok(Ok(s)) => s,
                    Ok(Err(e)) => {
                        kill_group(child_pid);
                        let _ = tokio::fs::remove_file(&script_path).await;
                        return Err(format!("failed waiting for python: {e}"));
                    }
                    Err(_) => {
                        kill_group(child_pid);
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        let _ = tokio::fs::remove_file(&script_path).await;
                        return Err(format!(
                            "Python execution timed out after {}s",
                            timeout.as_secs()
                        ));
                    }
                }
            }
        };

        // Ensure any straggler background children in the process group are reaped.
        kill_group(child_pid);
        let _ = tokio::fs::remove_file(&script_path).await;

        let (raw_stdout, stdout_trunc) = match stdout_task {
            Some(t) => t.await.unwrap_or_default(),
            None => (Vec::new(), false),
        };
        let (raw_stderr, stderr_trunc) = match stderr_task {
            Some(t) => t.await.unwrap_or_default(),
            None => (Vec::new(), false),
        };

        let after_scratch = Self::list_files_snapshot(&scratch);
        let mut created_paths: Vec<PathBuf> =
            Self::diff_new_or_modified(&scratch, &before_scratch, &after_scratch);
        if let Some(before_c) = &before_cwd {
            let after_c = Self::list_files_snapshot(&cwd);
            created_paths.extend(Self::diff_new_or_modified(&cwd, before_c, &after_c));
        }
        created_paths.sort();

        let mut image_data_urls = Vec::new();
        for p in &created_paths {
            if image_data_urls.len() >= 6 {
                break;
            }
            if let Some(data_url) = Self::encode_image_artifact(p) {
                image_data_urls.push(data_url);
            }
        }
        let created: Vec<String> = created_paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

        let mut stdout_str = String::from_utf8_lossy(&raw_stdout).into_owned();
        if stdout_trunc {
            stdout_str.push_str(&format!("\n...[truncated at {max_bytes} bytes]"));
        }
        let mut stderr_str = String::from_utf8_lossy(&raw_stderr).into_owned();
        if stderr_trunc {
            stderr_str.push_str(&format!("\n...[truncated at {max_bytes} bytes]"));
        }
        let stdout = redactor.redact(&stdout_str);
        let stderr = redactor.redact(&stderr_str);
        let exit_code = status.code().unwrap_or(-1);

        Ok(PythonExecutionResult {
            ok: status.success(),
            stdout,
            stderr,
            exit_code,
            created_files: created,
            image_data_urls,
        })
    }

    async fn reset_session(&self, session_id: &str) -> Result<(), String> {
        let scratch = self.session_dir(session_id);
        if scratch.exists() {
            tokio::fs::remove_dir_all(&scratch)
                .await
                .map_err(|e| format!("failed to reset python scratch dir: {e}"))?;
        }
        Ok(())
    }

    async fn forget_sessions(&self, session_ids: &[String], mut in_use: Vec<PathBuf>) {
        for id in session_ids {
            let scratch = self.session_dir(id);
            if let Err(e) = tokio::fs::remove_dir_all(&scratch).await {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("[python] couldn't remove a session's scratch folder: {e}");
                }
            }
        }
        let Some(wrapper) = self.cfg.command_wrapper.clone() else {
            return;
        };
        // Sessions of other kinds (jobs) run in their scratch folders, which
        // stay while their files do.
        if let Ok(entries) = std::fs::read_dir(&self.cfg.scratch_root) {
            in_use.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
        let python = Self::venv_python_path(&self.cfg.venv_dir);
        let _ =
            tokio::task::spawn_blocking(move || wrapper.release_folders(&in_use, &python)).await;
    }

    async fn install_packages(
        &self,
        packages: &[String],
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let python = self.ensure_python_bin().await?;
        let venv_python = Self::venv_python_path(&self.cfg.venv_dir);
        let uv = self.cfg.uv_path.as_ref().filter(|_| python == venv_python);
        let Some(uv) = uv else {
            // The system Python a build without uv falls back to is not ours to change.
            return Err("Packages can't be installed: Haruspex's own Python is not set up.".into());
        };
        let mut install = hidden(uv);
        install
            .args(uv_install_args(&venv_python, packages))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output = tokio::select! {
            _ = cancel.cancelled() => return Err("Installation cancelled".into()),
            done = tokio::time::timeout(INSTALL_TIMEOUT, install.output()) => match done {
                Ok(output) => output.map_err(|e| format!("Failed to run uv: {e}"))?,
                Err(_) => return Err(format!(
                    "Installation timed out after {}s",
                    INSTALL_TIMEOUT.as_secs()
                )),
            },
        };
        if output.status.success() {
            Ok(format!("Installed: {}", packages.join(", ")))
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!(
                "Package installation failed: {}",
                crate::text_util::truncate_with_note(stderr.trim(), 4_000)
                    .unwrap_or_else(|| stderr.trim().to_string())
            ))
        }
    }
}

/// How long one `install_package` may take.
const INSTALL_TIMEOUT: Duration = Duration::from_secs(300);

/// The `uv` arguments that install `packages` for the interpreter at
/// `venv_python`. Wheels only: building a package from source runs its build
/// script, and this runs on the host, outside the sandbox.
fn uv_install_args(venv_python: &Path, packages: &[String]) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "pip".into(),
        "install".into(),
        "--python".into(),
        venv_python.into(),
        "--only-binary".into(),
        ":all:".into(),
        "--".into(),
    ];
    args.extend(packages.iter().map(std::ffi::OsString::from));
    args
}

/// Python that, inside a Windows AppContainer, serves `127.0.0.1:<port>` and
/// forwards each connection to the policy proxy's named pipe, then points
/// `HTTP(S)_PROXY` at it with the run's `key`. A container can serve and reach
/// its own loopback, though no other program's.
///
/// The pipe is opened for overlapped I/O (`_winapi`, as
/// `multiprocessing.connection` does): on a handle opened the plain way a
/// write waits behind a pending read, and a tunnel needs both at once.
#[cfg(windows)]
fn windows_pipe_bridge(pipe: &str, key: &str) -> String {
    let pipe_json = serde_json::to_string(pipe).unwrap_or_else(|_| "\"\"".into());
    let key_json = serde_json::to_string(key).unwrap_or_else(|_| "\"\"".into());
    format!(
        "import os as _hnp_os, socket as _hnp_sock, threading as _hnp_thr, _winapi as _hnp_w\n\
         _HNP_PIPE = {pipe_json}\n\
         def _hnp_open():\n\
         \x20   for _ in range(50):\n\
         \x20       try:\n\
         \x20           return _hnp_w.CreateFile(_HNP_PIPE, _hnp_w.GENERIC_READ | _hnp_w.GENERIC_WRITE, 0, _hnp_w.NULL, _hnp_w.OPEN_EXISTING, _hnp_w.FILE_FLAG_OVERLAPPED, _hnp_w.NULL)\n\
         \x20       except OSError as _e:\n\
         \x20           if getattr(_e, 'winerror', 0) != 231: raise\n\
         \x20           _hnp_w.WaitNamedPipe(_HNP_PIPE, 1000)\n\
         \x20   raise OSError('the network proxy is busy')\n\
         def _hnp_up(_cli, _h):\n\
         \x20   try:\n\
         \x20       while True:\n\
         \x20           _d = _cli.recv(16384)\n\
         \x20           if not _d: break\n\
         \x20           _ov, _ = _hnp_w.WriteFile(_h, _d, overlapped=True)\n\
         \x20           _ov.GetOverlappedResult(True)\n\
         \x20   except Exception: pass\n\
         def _hnp_down(_cli, _h):\n\
         \x20   try:\n\
         \x20       while True:\n\
         \x20           _ov, _ = _hnp_w.ReadFile(_h, 16384, overlapped=True)\n\
         \x20           _n, _ = _ov.GetOverlappedResult(True)\n\
         \x20           if not _n: break\n\
         \x20           _cli.sendall(_ov.getbuffer())\n\
         \x20   except Exception: pass\n\
         \x20   finally:\n\
         \x20       try: _cli.shutdown(_hnp_sock.SHUT_WR)\n\
         \x20       except Exception: pass\n\
         def _hnp_handle(_cli):\n\
         \x20   try:\n\
         \x20       _h = _hnp_open()\n\
         \x20   except Exception:\n\
         \x20       _cli.close(); return\n\
         \x20   _t = _hnp_thr.Thread(target=_hnp_up, args=(_cli, _h), daemon=True)\n\
         \x20   _t.start(); _hnp_down(_cli, _h); _t.join(1)\n\
         \x20   _hnp_w.CloseHandle(_h); _cli.close()\n\
         _hnp_srv = _hnp_sock.socket(_hnp_sock.AF_INET, _hnp_sock.SOCK_STREAM)\n\
         _hnp_srv.bind(('127.0.0.1', 0))\n\
         _hnp_srv.listen(32)\n\
         def _hnp_accept():\n\
         \x20   while True:\n\
         \x20       try:\n\
         \x20           _c, _ = _hnp_srv.accept()\n\
         \x20           _hnp_thr.Thread(target=_hnp_handle, args=(_c,), daemon=True).start()\n\
         \x20       except Exception: break\n\
         _hnp_thr.Thread(target=_hnp_accept, daemon=True).start()\n\
         _hnp_url = f'http://haruspex:{{{key_json}}}@127.0.0.1:{{_hnp_srv.getsockname()[1]}}'\n\
         for _k in ('HTTP_PROXY', 'HTTPS_PROXY', 'http_proxy', 'https_proxy'):\n\
         \x20   _hnp_os.environ[_k] = _hnp_url\n"
    )
}

/// Strip any embedded `user:pass@` credentials from a proxy URL before exposing it
/// to sandboxed Python code via `HTTP_PROXY` / `HTTPS_PROXY`.
fn strip_proxy_userinfo(url: &str) -> String {
    let trimmed = url.trim();
    let Some(scheme_end) = trimmed.find("://") else {
        return trimmed.to_string();
    };
    let after_scheme = &trimmed[scheme_end + 3..];
    let authority_end = after_scheme.find('/').unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let Some(at) = authority.rfind('@') else {
        return trimmed.to_string();
    };
    format!(
        "{}{}{}",
        &trimmed[..scheme_end + 3],
        &authority[at + 1..],
        &after_scheme[authority_end..]
    )
}

/// Settings → Chat → Python Sandbox's Approval prompt and Network access when
/// nothing is saved: the window saves only what the user changed. As
/// `defaults.ts` has them.
pub(crate) const DEFAULT_APPROVAL: &str = "once-per-chat";
const DEFAULT_NET_ACCESS: &str = "lan";

/// Whether this call is a job run's, which never asks: writing the job
/// approved its tools. A coding run's turns have the Code profile.
fn in_job(ctx: &ToolExecContext) -> bool {
    match ctx.profile {
        ToolModeProfile::Job => true,
        ToolModeProfile::Code => crate::tools::created_files::job_run_of(&ctx.session_id).is_some(),
        _ => false,
    }
}

/// The chats whose user chose "Allow for this chat" for Python, until the app
/// closes.
fn allowed_chats() -> &'static Mutex<HashSet<String>> {
    static ALLOWED: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    ALLOWED.get_or_init(Default::default)
}

/// The chat `ctx`'s Python is allowed for: a subtask's is its parent's.
fn chat_of(ctx: &ToolExecContext) -> &str {
    crate::tools::settings_gates::subtask_parent(&ctx.session_id).unwrap_or(&ctx.session_id)
}

/// Whether Python in this chat runs without asking under "once per chat".
pub(crate) fn allowed_for_chat(ctx: &ToolExecContext) -> bool {
    allowed_chats().lock_or_recover().contains(chat_of(ctx))
}

/// The user allowed Python for the rest of this chat.
pub(crate) fn allow_for_chat(ctx: &ToolExecContext) {
    allowed_chats()
        .lock_or_recover()
        .insert(chat_of(ctx).to_string());
}

/// Native `run_python` tool executing inside [`PythonSandboxRunner`].
pub struct RunPythonTool {
    runner: Arc<dyn PythonSandboxRunner>,
    lint: crate::python_lint::PythonLinterSlot,
}

impl RunPythonTool {
    pub fn new(
        runner: Arc<dyn PythonSandboxRunner>,
        lint: crate::python_lint::PythonLinterSlot,
    ) -> Self {
        Self { runner, lint }
    }
}

#[async_trait]
impl NativeTool for RunPythonTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "run_python",
            "Execute Python code in the sandboxed host Python environment and return stdout, stderr, and created output files.",
            json!({
                "type": "object",
                "properties": {
                    "code": { "type": "string", "description": "Python source code to execute" },
                    "timeout_secs": { "type": "integer", "description": "Optional timeout in seconds (1–300, default 60)" }
                },
                "required": ["code"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "run_python".into(),
            family: "python".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(code) = args.get("code").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: code");
        };
        // Before the approval prompt: nobody is asked about code that won't run.
        if let Some(failure) = crate::python_lint::pre_run_failure(&self.lint, code).await {
            return ToolOutput::err(failure);
        }
        let integrations = ctx.db.as_ref().and_then(|db| {
            crate::settings::get_section_value(db, crate::settings::SettingsSection::Integrations)
                .ok()
                .flatten()
        });
        let approval_mode = integrations
            .as_ref()
            .and_then(|v| v.get("sandboxApproval"))
            .and_then(|v| v.as_str())
            .unwrap_or(DEFAULT_APPROVAL);
        let needs_approval = !in_job(ctx)
            && match approval_mode {
                "every-run" => true,
                "once-per-chat" => !allowed_for_chat(ctx),
                _ => false,
            };
        if needs_approval {
            let req = ApprovalRequest {
                session_id: ctx.session_id.clone(),
                kind: "sandbox".into(),
                title: "Run Python code in sandbox".into(),
                detail: code.chars().take(400).collect(),
                payload: json!({ "code": code, "mode": approval_mode }),
            };
            match ctx
                .interaction
                .request_approval(req, ctx.cancel.clone())
                .await
            {
                Ok(ApprovalDecision::Approved) => {}
                Ok(ApprovalDecision::ApprovedForChat) => {
                    if approval_mode == "once-per-chat" {
                        allow_for_chat(ctx);
                    }
                }
                Ok(ApprovalDecision::Denied { reason }) => {
                    return ToolOutput::err(
                        reason.unwrap_or_else(|| "User denied running Python code.".into()),
                    );
                }
                Ok(ApprovalDecision::TimedOut) => {
                    return ToolOutput::err("Approval timed out for running Python code.");
                }
                Err(e) => return ToolOutput::err(format!("Approval failed: {e}")),
            }
        }
        let net_mode_str = integrations
            .as_ref()
            .and_then(|v| v.get("sandboxNetAccess"))
            .and_then(|v| v.as_str())
            .unwrap_or(DEFAULT_NET_ACCESS)
            .to_string();
        let allow_network = !matches!(PythonNetMode::parse(&net_mode_str), PythonNetMode::None);
        let configured_timeout = integrations
            .as_ref()
            .and_then(|v| v.get("sandboxTimeoutSeconds"))
            .and_then(|v| v.as_u64());
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .or(configured_timeout)
            .map(|t| t.clamp(1, MAX_PYTHON_TIMEOUT_SECS));
        let req = PythonExecutionRequest {
            session_id: ctx.session_id.clone(),
            code: code.to_string(),
            // A WSL session's folder is inside its distro, where Python on
            // this computer (and its sandbox) can't work: the scratch folder.
            workdir: ctx
                .workdir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .filter(|p| crate::wsl_path::parse_wsl_unc(p).is_none()),
            timeout_secs,
            allow_network,
            net_mode: Some(net_mode_str),
        };
        match self
            .runner
            .run(req, &ctx.redactor, ctx.cancel.clone())
            .await
        {
            Ok(res) => {
                let mut text = String::new();
                if !res.stdout.is_empty() {
                    text.push_str(&res.stdout);
                }
                if !res.stderr.is_empty() {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str("stderr:\n");
                    text.push_str(&res.stderr);
                }
                if !res.created_files.is_empty() {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str("created_files:\n");
                    for f in &res.created_files {
                        text.push_str("- ");
                        text.push_str(f);
                        text.push('\n');
                    }
                }
                let mut out = if res.ok {
                    ToolOutput::ok(if text.is_empty() {
                        "(no output)".into()
                    } else {
                        text
                    })
                } else {
                    ToolOutput::err(if text.is_empty() {
                        format!("Python exited with code {}", res.exit_code)
                    } else {
                        text
                    })
                };
                out.images = res.image_data_urls;
                out
            }
            Err(e) => ToolOutput::err(e),
        }
    }
}

/// Native `reset_python` tool clearing the session's scratch directory.
pub struct ResetPythonTool {
    runner: Arc<dyn PythonSandboxRunner>,
}

impl ResetPythonTool {
    pub fn new(runner: Arc<dyn PythonSandboxRunner>) -> Self {
        Self { runner }
    }
}

#[async_trait]
impl NativeTool for ResetPythonTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "reset_python",
            "Reset the session's Python sandbox scratch directory.",
            json!({ "type": "object", "properties": {} }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "reset_python".into(),
            family: "python".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, _args: Value, ctx: &ToolExecContext) -> ToolOutput {
        match self.runner.reset_session(&ctx.session_id).await {
            Ok(()) => ToolOutput::ok("Python sandbox reset."),
            Err(e) => ToolOutput::err(e),
        }
    }
}

/// Native `install_package` tool installing a PyPI package inside the sandboxed Python environment.
pub struct InstallPackageTool {
    runner: Arc<dyn PythonSandboxRunner>,
}

impl InstallPackageTool {
    pub fn new(runner: Arc<dyn PythonSandboxRunner>) -> Self {
        Self { runner }
    }
}

#[async_trait]
impl NativeTool for InstallPackageTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "install_package",
            "Install one or more Python packages from PyPI for run_python to import (the user approves each install). Only packages with a prebuilt wheel install; one that must be built from source fails.",
            json!({
                "type": "object",
                "properties": {
                    "package": { "type": "string", "description": "Package name (e.g. 'scipy' or 'pandas')" },
                    "packages": { "type": "array", "items": { "type": "string" } }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "install_package".into(),
            family: "python".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let mut pkgs: Vec<String> = Vec::new();
        if let Some(p) = args.get("package").and_then(|v| v.as_str()) {
            if !p.trim().is_empty() {
                pkgs.push(p.trim().to_string());
            }
        }
        if let Some(arr) = args.get("packages").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    pkgs.push(s.to_string());
                }
            }
        }
        if pkgs.is_empty() {
            return ToolOutput::err("Error: missing required argument 'package' or 'packages'");
        }
        for p in &pkgs {
            if !p.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || matches!(c, '-' | '_' | '.' | '[' | ']' | '=' | '<' | '>' | ',' | '~')
            }) {
                return ToolOutput::err(format!("Error: invalid package specification '{p}'"));
            }
        }
        let decision = ctx
            .interaction
            .request_approval(
                ApprovalRequest {
                    session_id: ctx.session_id.clone(),
                    kind: "sandbox".into(),
                    title: "Install Python package".into(),
                    detail: format!("pip install {}", pkgs.join(" ")),
                    payload: json!({
                        "code": format!("pip install {}", pkgs.join(" ")),
                        "mode": "every-run"
                    }),
                },
                ctx.cancel.clone(),
            )
            .await;
        match decision {
            Ok(ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat) => {}
            Ok(ApprovalDecision::Denied { reason }) => {
                return ToolOutput::err(format!(
                    "Error: package installation denied ({})",
                    reason.unwrap_or_else(|| "denied".into())
                ));
            }
            Ok(ApprovalDecision::TimedOut) => {
                return ToolOutput::err("Error: package installation approval timed out");
            }
            Err(e) => return ToolOutput::err(format!("Error: {e}")),
        }
        match self
            .runner
            .install_packages(&pkgs, ctx.cancel.clone())
            .await
        {
            Ok(installed) => ToolOutput::ok(installed),
            Err(e) => ToolOutput::err(format!("Error: {}", ctx.redactor.redact(&e))),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        /// Makes this thread's next policy proxy fail to start.
        pub(super) static FAIL_PROXY_START: std::cell::Cell<bool> =
            const { std::cell::Cell::new(false) };
    }

    #[tokio::test]
    async fn a_run_whose_policy_proxy_fails_to_start_does_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = PythonSandboxConfig::in_dir(dir.path());
        cfg.uv_path = None;
        // An interpreter that must never be started.
        let python = UvPythonSandboxRunner::venv_python_path(&cfg.venv_dir);
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        std::fs::write(&python, b"").unwrap();
        let runner = UvPythonSandboxRunner::new(cfg);

        FAIL_PROXY_START.with(|fail| fail.set(true));
        let refused = runner
            .run(
                PythonExecutionRequest {
                    session_id: "chat-proxy".into(),
                    code: "print('ran')".into(),
                    workdir: None,
                    timeout_secs: None,
                    allow_network: true,
                    net_mode: Some("internet".into()),
                },
                &SecretRedactor::default(),
                CancellationToken::new(),
            )
            .await;
        FAIL_PROXY_START.with(|fail| fail.set(false));

        let message = refused.unwrap_err();
        assert!(message.contains("network policy proxy"), "{message}");
    }

    /// Records what it's asked to give back.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<(Vec<PathBuf>, PathBuf)>>);

    impl PythonCommandWrapper for Recorder {
        fn wrap_command(
            &self,
            cmd: Command,
            _cwd: &Path,
            _scratch: &Path,
            _isolate_network: bool,
        ) -> Result<Command, String> {
            Ok(cmd)
        }

        fn release_folders(&self, in_use: &[PathBuf], python: &Path) {
            self.0
                .lock()
                .unwrap()
                .push((in_use.to_vec(), python.to_path_buf()));
        }
    }

    #[tokio::test]
    async fn a_deleted_session_takes_its_scratch_folder_and_its_hold_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let recorder = Arc::new(Recorder::default());
        let mut cfg = PythonSandboxConfig::in_dir(dir.path());
        cfg.command_wrapper = Some(recorder.clone());
        let runner = UvPythonSandboxRunner::new(cfg.clone());
        let gone = cfg.scratch_root.join("chat-1");
        let job = cfg.scratch_root.join("job-7-run-1");
        std::fs::create_dir_all(&gone).unwrap();
        std::fs::create_dir_all(&job).unwrap();
        let project = dir.path().join("project");

        runner
            .forget_sessions(&["chat-1".to_string()], vec![project.clone()])
            .await;

        assert!(!gone.exists());
        let calls = recorder.0.lock().unwrap();
        let (in_use, python) = &calls[0];
        // The project a session still names, and the scratch folders left.
        assert!(
            in_use.contains(&project) && in_use.contains(&job),
            "{in_use:?}"
        );
        assert!(!in_use.contains(&gone));
        assert!(python.starts_with(&cfg.venv_dir));
    }

    #[test]
    fn packages_install_as_wheels_for_the_environments_own_interpreter() {
        let args = uv_install_args(
            Path::new("/cache/python/python-sandbox/bin/python"),
            &["scipy".to_string(), "pandas==2.1.0".to_string()],
        );
        assert_eq!(
            args,
            [
                "pip",
                "install",
                "--python",
                "/cache/python/python-sandbox/bin/python",
                "--only-binary",
                ":all:",
                // Nothing after this is read as an option.
                "--",
                "scipy",
                "pandas==2.1.0"
            ]
        );
    }

    #[tokio::test]
    async fn a_runtime_without_its_own_environment_installs_nothing() {
        // No uv: the runner falls back to the system's Python, which is not
        // the app's to add packages to.
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = PythonSandboxConfig::in_dir(dir.path());
        cfg.uv_path = None;
        let runner = UvPythonSandboxRunner::new(cfg);
        let refused = runner
            .install_packages(&["scipy".to_string()], CancellationToken::new())
            .await
            .unwrap_err();
        assert!(
            refused.contains("can't be installed") || refused.contains("unavailable"),
            "{refused}"
        );
    }

    /// Counts runs and gives back an empty success.
    #[derive(Default)]
    struct CountingRunner(std::sync::atomic::AtomicUsize, Mutex<Option<String>>);

    #[async_trait]
    impl PythonSandboxRunner for CountingRunner {
        async fn run(
            &self,
            req: PythonExecutionRequest,
            _redactor: &SecretRedactor,
            _cancel: CancellationToken,
        ) -> Result<PythonExecutionResult, String> {
            *self.1.lock().unwrap() = req.net_mode;
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(PythonExecutionResult {
                ok: true,
                stdout: "ran".into(),
                stderr: String::new(),
                exit_code: 0,
                created_files: Vec::new(),
                image_data_urls: Vec::new(),
            })
        }

        async fn reset_session(&self, _session_id: &str) -> Result<(), String> {
            Ok(())
        }
    }

    /// Approves everything, for the chat unless `once`, and keeps what it was
    /// asked.
    #[derive(Default)]
    pub(crate) struct Approver {
        pub asked: Mutex<Vec<ApprovalRequest>>,
        pub once: bool,
    }

    #[async_trait]
    impl crate::tools::InteractionDelegate for Approver {
        async fn ask_user(
            &self,
            _: crate::tools::UserQuestionRequest,
            _: CancellationToken,
        ) -> Result<String, String> {
            Err("not asked here".into())
        }

        async fn request_approval(
            &self,
            req: ApprovalRequest,
            _: CancellationToken,
        ) -> Result<ApprovalDecision, String> {
            self.asked.lock().unwrap().push(req);
            // As a client's reply is read.
            let reply = if self.once {
                "approved"
            } else {
                "approvedForChat"
            };
            serde_json::from_value(json!(reply)).map_err(|e| e.to_string())
        }
    }

    #[tokio::test]
    async fn python_allowed_once_asks_again_and_allowed_for_the_chat_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let tool = RunPythonTool::new(Arc::new(CountingRunner::default()), Arc::default());
        let run = |session: &'static str, once: bool| {
            let person = Arc::new(Approver {
                once,
                ..Approver::default()
            });
            let mut ctx = crate::tools::native::fs::tests::ctx_for(dir.path());
            ctx.session_id = session.into();
            ctx.interaction = person.clone();
            let tool = &tool;
            async move {
                let out = tool.execute(json!({ "code": "print(1)" }), &ctx).await;
                assert_eq!(out.content, "ran");
                let asked = person.asked.lock().unwrap().len();
                asked == 1
            }
        };
        assert!(run("allow-once", true).await);
        assert!(run("allow-once", true).await, "once is one run");
        assert!(run("allow-once", false).await);
        assert!(!run("allow-once", false).await, "the chat is allowed");
        // A subtask's Python is its session's; another chat's is not.
        assert!(!run("allow-once#subtask-1", true).await);
        assert!(run("allow-other", true).await);
    }

    #[tokio::test]
    async fn with_nothing_saved_python_asks_once_per_chat_and_a_job_never_does() {
        let dir = tempfile::tempdir().unwrap();
        let runner = Arc::new(CountingRunner::default());
        let tool = RunPythonTool::new(runner.clone(), Arc::default());
        for (profile, session, asks) in [
            (ToolModeProfile::Chat, "chat-1", 1),
            (ToolModeProfile::Code, "code-1", 1),
            (ToolModeProfile::Job, "job-1-run-2", 0),
            (ToolModeProfile::Code, "job-1-run-2", 0),
        ] {
            let person = Arc::new(Approver::default());
            let mut ctx = crate::tools::native::fs::tests::ctx_for(dir.path());
            ctx.profile = profile;
            ctx.session_id = session.into();
            ctx.interaction = person.clone();
            for _ in 0..2 {
                let out = tool.execute(json!({ "code": "print(1)" }), &ctx).await;
                assert_eq!(out.content, "ran");
            }
            let asked = person.asked.lock().unwrap();
            assert_eq!(asked.len(), asks, "{profile:?} {session}");
            if let Some(req) = asked.first() {
                assert_eq!(req.kind, "sandbox");
                let want = json!({ "code": "print(1)", "mode": "once-per-chat" });
                assert_eq!(req.payload, want);
            }
        }
        assert_eq!(runner.1.lock().unwrap().as_deref(), Some("lan"));
    }

    #[tokio::test]
    async fn code_the_linter_refuses_never_runs() {
        use crate::python_lint::tests::{diag, slot_with};
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = crate::tools::native::fs::tests::ctx_for(dir.path());
        ctx.interaction = Arc::new(Approver::default());
        let runner = Arc::new(CountingRunner::default());
        let code = json!({ "code": "print(x)" });

        let refused = RunPythonTool::new(runner.clone(), slot_with(vec![diag("F821", 1)]))
            .execute(code.clone(), &ctx)
            .await;
        assert!(refused.is_error);
        assert!(
            refused
                .content
                .contains("No code was executed:\n  line 1 [F821]"),
            "{}",
            refused.content
        );
        assert_eq!(runner.0.load(std::sync::atomic::Ordering::SeqCst), 0);

        for lint in [slot_with(Vec::new()), Arc::default()] {
            let ran = RunPythonTool::new(runner.clone(), lint)
                .execute(code.clone(), &ctx)
                .await;
            assert_eq!(ran.content, "ran");
        }
        assert_eq!(runner.0.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
