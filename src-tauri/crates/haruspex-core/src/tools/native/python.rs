//! Native host-side sandboxed Python runner backed by bundled `uv` (or system
//! `python3` fallback in test/headless environments) with per-session scratch
//! isolation, env scrubbing, secret redaction, timeout/output caps, and
//! network-policy enforcement.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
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
use crate::tools::delegates::ToolOutput;
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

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
/// Default cap on combined stdout/stderr captured per invocation.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 256 * 1024;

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
}

/// Configuration for [`UvPythonSandboxRunner`].
#[derive(Clone, Debug)]
pub struct PythonSandboxConfig {
    pub venv_dir: PathBuf,
    pub scratch_root: PathBuf,
    pub uv_path: Option<PathBuf>,
    pub install_core_packages: bool,
    pub timeout_secs: u64,
    pub max_output_bytes: usize,
}

impl PythonSandboxConfig {
    pub fn for_data_dir(data_dir: &Path) -> Self {
        Self {
            venv_dir: data_dir.join("python-sandbox"),
            scratch_root: data_dir.join("python-scratch"),
            uv_path: None,
            install_core_packages: true,
            timeout_secs: DEFAULT_PYTHON_TIMEOUT_SECS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

/// Discover a `uv` binary on `PATH` or common user install locations (`~/.local/bin/uv`, `~/.cargo/bin/uv`).
pub fn discover_uv_binary() -> Option<PathBuf> {
    if std::process::Command::new("uv")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from("uv"));
    }
    if let Ok(home) = std::env::var("HOME") {
        for rel in [".local/bin/uv", ".cargo/bin/uv"] {
            let cand = PathBuf::from(&home).join(rel);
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
                                let status = Command::new(uv)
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
                        let venv_status = Command::new(uv)
                            .arg("venv")
                            .arg(&self.cfg.venv_dir)
                            .status()
                            .await;
                        if matches!(venv_status, Ok(s) if s.success()) && venv_py.is_file() {
                            if self.cfg.install_core_packages {
                                let status = Command::new(uv)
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
                    let ok = Command::new(candidate)
                        .arg("--version")
                        .output()
                        .await
                        .map(|o| o.status.success())
                        .unwrap_or(false);
                    if ok {
                        return Ok(PathBuf::from(candidate));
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

    fn truncate_output(raw: &[u8], cap: usize) -> String {
        if raw.len() <= cap {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            let mut s = String::from_utf8_lossy(&raw[..cap]).into_owned();
            s.push_str("\n...[output truncated]");
            s
        }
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
        // Enforce network-disabled policy inside Python when allow_network is false.
        // Subclass `socket.socket` rather than replacing it with a function so modules
        // like `ssl` / `urllib3` that subclass `socket.socket` can still be imported.
        let net_block = if req.allow_network {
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
        let full_source = format!("{mpl_hook}{net_block}{}\n", req.code);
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
            .env("MPLCONFIGDIR", &scratch)
            .kill_on_drop(true);
        if let Ok(path_env) = std::env::var("PATH") {
            cmd.env("PATH", path_env);
        }
        if !req.allow_network {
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

        let timeout = Duration::from_secs(req.timeout_secs.unwrap_or(self.cfg.timeout_secs).max(1));
        let output_res = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = tokio::fs::remove_file(&script_path).await;
                return Err("Python execution cancelled".into());
            }
            res = tokio::time::timeout(timeout, cmd.output()) => res,
        };

        let _ = tokio::fs::remove_file(&script_path).await;

        let output = match output_res {
            Ok(Ok(o)) => o,
            Ok(Err(e)) => return Err(format!("failed to execute python: {e}")),
            Err(_) => {
                return Err(format!(
                    "Python execution timed out after {}s",
                    timeout.as_secs()
                ))
            }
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

        let stdout = redactor.redact(&Self::truncate_output(
            &output.stdout,
            self.cfg.max_output_bytes,
        ));
        let stderr = redactor.redact(&Self::truncate_output(
            &output.stderr,
            self.cfg.max_output_bytes,
        ));
        let exit_code = output.status.code().unwrap_or(-1);

        Ok(PythonExecutionResult {
            ok: output.status.success(),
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

/// Native `run_python` tool executing inside [`PythonSandboxRunner`].
pub struct RunPythonTool {
    runner: Arc<dyn PythonSandboxRunner>,
}

impl RunPythonTool {
    pub fn new(runner: Arc<dyn PythonSandboxRunner>) -> Self {
        Self { runner }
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
                    "timeout_secs": { "type": "integer", "description": "Optional timeout in seconds" }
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
        let integrations = ctx.db.as_ref().and_then(|db| {
            crate::settings::get_section_value(db, crate::settings::SettingsSection::Integrations)
                .ok()
                .flatten()
        });
        let allow_network = integrations
            .as_ref()
            .and_then(|v| v.get("sandboxNetAccess"))
            .and_then(|v| v.as_str())
            .map(|mode| !matches!(mode, "none" | "off" | "disabled"))
            .unwrap_or(true);
        let configured_timeout = integrations
            .as_ref()
            .and_then(|v| v.get("sandboxTimeoutSeconds"))
            .and_then(|v| v.as_u64());
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .or(configured_timeout);
        let req = PythonExecutionRequest {
            session_id: ctx.session_id.clone(),
            code: code.to_string(),
            workdir: ctx
                .workdir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            timeout_secs,
            allow_network,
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
