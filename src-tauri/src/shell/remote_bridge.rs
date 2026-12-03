//! Bridges `haruspex_core::http_api::ShellPtyBridge` to the host Tauri [`ShellManager`].

use std::time::{Duration, Instant};

use async_trait::async_trait;
use haruspex_core::http_api::ShellPtyBridge;
use haruspex_core::tools::{CancellationToken, ShellPtyExecutor};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use super::context::read_recent_history;
use super::{catalog, kind, platform, SessionId, ShellContextResponse, ShellManager};
use crate::sync_util::LockExt;

pub struct TauriShellPtyBridge {
    app: AppHandle,
}

impl TauriShellPtyBridge {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpawnArgs {
    cols: u16,
    rows: u16,
    #[serde(default)]
    shell_override: Option<String>,
    #[serde(default)]
    selection: Option<kind::ShellSelection>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    memory_limit_percent: Option<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestartArgs {
    session_id: SessionId,
    cols: u16,
    rows: u16,
    #[serde(default)]
    shell_override: Option<String>,
    #[serde(default)]
    selection: Option<kind::ShellSelection>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    memory_limit_percent: Option<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteArgs {
    session_id: SessionId,
    data: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResizeArgs {
    session_id: SessionId,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionIdArgs {
    session_id: SessionId,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecentCmdsArgs {
    session_id: SessionId,
    #[serde(default = "default_limit")]
    limit: usize,
    #[serde(default)]
    pending_from: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecentHistoryArgs {
    session_id: SessionId,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    20
}

impl ShellPtyBridge for TauriShellPtyBridge {
    fn dispatch(&self, cmd: &str, args: Value) -> Result<Option<Value>, String> {
        let state = self.app.state::<ShellManager>();
        let val = match cmd {
            "shell_platform_supported" => json!(platform::platform_supported()),
            "shell_list_shells" => json!(catalog::enumerate_shells()),
            "shell_spawn" => {
                let a: SpawnArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let res = state.spawn_session(
                    self.app.clone(),
                    a.cols,
                    a.rows,
                    a.shell_override,
                    a.selection,
                    a.cwd,
                    a.memory_limit_percent,
                )?;
                json!(res)
            }
            "shell_restart" => {
                let a: RestartArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                state.sessions.lock_or_recover().remove(&a.session_id);
                let res = state.spawn_session(
                    self.app.clone(),
                    a.cols,
                    a.rows,
                    a.shell_override,
                    a.selection,
                    a.cwd,
                    a.memory_limit_percent,
                )?;
                json!(res)
            }
            "shell_write" => {
                let a: WriteArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                state.with_session(a.session_id, |s| s.write(a.data.as_bytes()))?;
                Value::Null
            }
            "shell_mark_ready" => {
                let a: SessionIdArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                state.with_session(a.session_id, |s| {
                    s.mark_ready(&self.app, a.session_id);
                    Ok(())
                })?;
                Value::Null
            }
            "shell_resize" => {
                let a: ResizeArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                state.with_session(a.session_id, |s| s.resize(a.cols, a.rows))?;
                Value::Null
            }
            "shell_kill" => {
                let a: SessionIdArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                state.sessions.lock_or_recover().remove(&a.session_id);
                Value::Null
            }
            "shell_get_context" => {
                let a: SessionIdArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let ctx = state.with_session(a.session_id, |s| {
                    Ok(ShellContextResponse {
                        context: s.context.clone(),
                        current_cwd: s.current_cwd(),
                        marker_count: s.marker_count(),
                        completed_commands: s.completed_command_count(),
                        completed_total: s.completed_command_total(),
                        marker_total: s.marker_total(),
                        output_total: s.output_bytes_total(),
                    })
                })?;
                json!(ctx)
            }
            "shell_get_recent_commands" => {
                let a: RecentCmdsArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let regions =
                    state.with_session(a.session_id, |s| {
                        Ok(s.capture_recent_commands_with_pending(
                            a.limit,
                            a.pending_from.unwrap_or(0),
                        ))
                    })?;
                json!(regions)
            }
            "shell_get_recent_history" => {
                let a: RecentHistoryArgs =
                    serde_json::from_value(args).map_err(|e| e.to_string())?;
                let lines = state.with_session(a.session_id, |s| {
                    Ok(read_recent_history(&s.context.shell_name, a.limit))
                })?;
                json!(lines)
            }
            "shell_pending_command" => {
                let a: SessionIdArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let pending = state.with_session(a.session_id, |s| Ok(s.pending_command_line()))?;
                json!(pending)
            }
            "shell_get_scrollback" => {
                let a: SessionIdArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let b64 = state.with_session(a.session_id, |s| Ok(s.scrollback_base64()))?;
                json!(b64)
            }
            "shell_take_scrollback" => {
                let a: SessionIdArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                json!(state
                    .scrollback_stash
                    .lock_or_recover()
                    .remove(&a.session_id))
            }
            "shell_take_chat" => {
                let a: SessionIdArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                json!(state.chat_stash.lock_or_recover().remove(&a.session_id))
            }
            _ => return Ok(None),
        };
        Ok(Some(val))
    }
}

#[async_trait]
impl ShellPtyExecutor for TauriShellPtyBridge {
    async fn run_in_pty(
        &self,
        pty_session_id: u32,
        command: &str,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let (prev_completed, prev_output) = {
            let state = self.app.state::<ShellManager>();
            state.with_session(pty_session_id, |s| {
                let completed = s.completed_command_total();
                let out = s.output_bytes_total();
                let line = format!("{command}\n");
                s.write(line.as_bytes())?;
                Ok((completed, out))
            })?
        };

        let started = Instant::now();
        let timeout = Duration::from_secs(30);
        let mut last_bytes = prev_output;
        let mut last_growth = Instant::now();

        loop {
            tokio::select! {
                _ = cancel.cancelled() => return Err("Command cancelled".into()),
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }

            let state = self.app.state::<ShellManager>();
            let poll = state.with_session(pty_session_id, |s| {
                let completed = s.completed_command_total();
                let cur_bytes = s.output_bytes_total();
                if completed > prev_completed {
                    let captured = s.capture_recent_commands_with_pending(1, 0);
                    let text = captured
                        .into_iter()
                        .last()
                        .map(|r| r.output)
                        .filter(|t| !t.trim().is_empty())
                        .unwrap_or_else(|| s.output_text_since(prev_output, 16_384));
                    return Ok(Some(text));
                }
                if cur_bytes > last_bytes {
                    last_bytes = cur_bytes;
                    last_growth = Instant::now();
                }
                if (last_bytes > prev_output
                    && last_growth.elapsed() >= Duration::from_millis(1500))
                    || started.elapsed() >= timeout
                {
                    return Ok(Some(s.output_text_since(prev_output, 16_384)));
                }
                Ok(None)
            })?;

            if let Some(output) = poll {
                return Ok(output);
            }
        }
    }
}
