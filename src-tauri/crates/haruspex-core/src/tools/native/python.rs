//! Native host-side sandboxed Python runner backed by bundled `uv` (or system
//! `python3` fallback in test/headless environments) with per-session scratch
//! isolation, env scrubbing, secret redaction, timeout/output caps, and
//! network-policy enforcement.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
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
                if venv_py.is_file() {
                    return Ok(venv_py);
                }
                if let Some(uv) = &self.cfg.uv_path {
                    if uv.is_file() {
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
                                let _ = Command::new(uv)
                                    .arg("pip")
                                    .arg("install")
                                    .arg("--python")
                                    .arg(&venv_py)
                                    .args(CORE_PYTHON_PACKAGES)
                                    .status()
                                    .await;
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

    fn list_files_snapshot(dir: &Path) -> HashSet<String> {
        let mut out = HashSet::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if !name.starts_with(".haruspex_") {
                        out.insert(name.to_string());
                    }
                }
            }
        }
        out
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

        let before = Self::list_files_snapshot(&scratch);
        let script_path = scratch.join(format!(".haruspex_run_{}.py", uuid::Uuid::new_v4()));

        // Enforce network-disabled policy inside Python when allow_network is false.
        let prelude = if req.allow_network {
            String::new()
        } else {
            "import socket as _hs_sock\n\
             def _hs_block(*a, **k): raise PermissionError('Network access is disabled in Python sandbox')\n\
             _hs_sock.socket = _hs_block\n\
             _hs_sock.create_connection = _hs_block\n"
                .to_string()
        };
        let full_source = format!("{prelude}{}\n", req.code);
        tokio::fs::write(&script_path, &full_source)
            .await
            .map_err(|e| format!("failed to write python script: {e}"))?;

        let cwd = req
            .workdir
            .as_deref()
            .filter(|p| !p.trim().is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| scratch.clone());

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
            .kill_on_drop(true);
        if let Ok(path_env) = std::env::var("PATH") {
            cmd.env("PATH", path_env);
        }
        if !req.allow_network {
            cmd.env("HARUSPEX_NO_NETWORK", "1");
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

        let after = Self::list_files_snapshot(&scratch);
        let mut created: Vec<String> = after
            .difference(&before)
            .map(|name| scratch.join(name).to_string_lossy().into_owned())
            .collect();
        created.sort();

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
        let timeout_secs = args.get("timeout_secs").and_then(|v| v.as_u64());
        let req = PythonExecutionRequest {
            session_id: ctx.session_id.clone(),
            code: code.to_string(),
            workdir: ctx
                .workdir
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            timeout_secs,
            allow_network: false,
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
                if res.ok {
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
                }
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
