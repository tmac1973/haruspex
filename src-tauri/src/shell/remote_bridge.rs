//! Bridges `haruspex_core::http_api::ShellPtyBridge` to the host Tauri [`ShellManager`].

use std::time::{Duration, Instant};

use async_trait::async_trait;
use haruspex_core::http_api::ShellPtyBridge;
use haruspex_core::tools::{CancellationToken, ShellPtyExecutor};
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::AppHandle;

use super::context::read_recent_history;
use super::{catalog, kind, platform, SessionId, ShellContextResponse, ShellManager};
use crate::sync_util::LockExt;

pub struct TauriShellPtyBridge {
    shell: ShellManager,
    app: Option<AppHandle>,
}

impl TauriShellPtyBridge {
    pub fn new(shell: ShellManager, app: AppHandle) -> Self {
        Self {
            shell,
            app: Some(app),
        }
    }

    #[allow(dead_code)]
    pub fn headless(shell: ShellManager) -> Self {
        Self { shell, app: None }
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
        let state = &self.shell;
        let val = match cmd {
            "shell_platform_supported" => json!(platform::platform_supported()),
            "shell_list_shells" => json!(catalog::enumerate_shells()),
            "shell_spawn" => {
                let app = self
                    .app
                    .clone()
                    .ok_or_else(|| "PTY spawn requires Tauri AppHandle".to_string())?;
                let a: SpawnArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let res = state.spawn_session(
                    app,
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
                let app = self
                    .app
                    .clone()
                    .ok_or_else(|| "PTY restart requires Tauri AppHandle".to_string())?;
                let a: RestartArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                state.sessions.lock_or_recover().remove(&a.session_id);
                let res = state.spawn_session(
                    app,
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
                if let Some(app) = &self.app {
                    state.with_session(a.session_id, |s| {
                        s.mark_ready(app, a.session_id);
                        Ok(())
                    })?;
                }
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

fn is_fish_shell(shell_name: &str, shell_path: &str) -> bool {
    shell_name.eq_ignore_ascii_case("fish")
        || shell_path
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|b| b.eq_ignore_ascii_case("fish"))
}

fn format_rejected_line(said: &str, is_fish: bool) -> String {
    let mut out = String::from(
        "Exit code: none — the shell did not run this command; it rejected the line, and the line has been cleared from the prompt.",
    );
    let trimmed = said.trim();
    if !trimmed.is_empty() {
        out.push_str("\nShell output:\n");
        out.push_str(trimmed);
    }
    if is_fish {
        out.push_str(
            "\n\nThis terminal runs fish, which does not accept bash syntax. Rewrite the command in fish syntax (e.g. `$status` instead of `$?`, `set VAR val` instead of `VAR=val`, `for x in ...; ...; end`), or run it as `bash -c '…'`.",
        );
    }
    out
}

#[async_trait]
impl ShellPtyExecutor for TauriShellPtyBridge {
    async fn run_in_pty(
        &self,
        pty_session_id: u32,
        command: &str,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        let (prev_completed, prev_markers, prev_output, is_fish) = {
            let state = &self.shell;
            state.with_session(pty_session_id, |s| {
                if let Some(inflight) = s.pending_command_line() {
                    return Err(format!(
                        "The terminal is busy running `{inflight}` (still in progress), so a new command cannot run here yet."
                    ));
                }
                let completed = s.completed_command_total();
                let markers = s.marker_total();
                let out = s.output_bytes_total();
                let fish = is_fish_shell(&s.context.shell_name, &s.context.shell_path);
                // Bracketed paste + CR so fish/bash/zsh line editors don't mangle
                // quotes, autosuggestions, or syntax highlight reprints.
                let paste = format!("\x1b[200~{command}\x1b[201~\r");
                s.write(paste.as_bytes())?;
                Ok((completed, markers, out, fish))
            })?
        };

        let started = Instant::now();
        let timeout = Duration::from_secs(30);
        let mut last_bytes = prev_output;
        let mut last_growth = Instant::now();
        let mut prompt_only_polls: u8 = 0;

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = self.shell.with_session(pty_session_id, |s| s.write(b"\x03"));
                    return Err("Command cancelled".into());
                }
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }

            let state = &self.shell;
            let poll = state.with_session(pty_session_id, |s| {
                let completed = s.completed_command_total();
                let markers = s.marker_total();
                let cur_bytes = s.output_bytes_total();
                let pending = s.pending_command_line();

                if completed > prev_completed {
                    let captured = s.capture_recent_commands_with_pending(1, 0);
                    let region = captured.into_iter().last();
                    let exit_code = region.as_ref().and_then(|r| r.exit_code);
                    let text = region
                        .map(|r| r.output)
                        .filter(|t| !t.trim().is_empty())
                        .unwrap_or_else(|| s.output_text_since(prev_output, 16_384));
                    let formatted = match exit_code {
                        Some(code) if code != 0 => format!("Exit code: {code}\n{text}"),
                        _ => text,
                    };
                    return Ok(Some(formatted));
                }

                // Rejected-line detection (e.g. fish handed bash syntax like `$?` or `x=1`):
                // the prompt redrew (new markers) with no command in flight and no completion
                // over two polls. Read the complaint, then send Ctrl-C to clear fish's edit
                // buffer so the next pasted command doesn't concatenate onto the rejected line.
                if markers > prev_markers && pending.is_none() {
                    prompt_only_polls = prompt_only_polls.saturating_add(1);
                    if prompt_only_polls >= 2 {
                        let said = s.output_text_since(prev_output, 16_384);
                        let _ = s.write(b"\x03");
                        return Ok(Some(format_rejected_line(&said, is_fish)));
                    }
                } else {
                    prompt_only_polls = 0;
                }

                if cur_bytes > last_bytes {
                    last_bytes = cur_bytes;
                    last_growth = Instant::now();
                }

                // Fallback for shells without OSC 133 completion markers (or a parse error
                // that didn't emit a new prompt marker): after 1.5s of silence with no
                // running command, return output and clear the edit buffer if fish.
                if (last_bytes > prev_output
                    && pending.is_none()
                    && last_growth.elapsed() >= Duration::from_millis(1500))
                    || started.elapsed() >= timeout
                {
                    let said = s.output_text_since(prev_output, 16_384);
                    if is_fish && pending.is_none() {
                        let _ = s.write(b"\x03");
                        return Ok(Some(format_rejected_line(&said, true)));
                    }
                    return Ok(Some(said));
                }
                Ok(None)
            })?;

            if let Some(output) = poll {
                return Ok(output);
            }
        }
    }
}
