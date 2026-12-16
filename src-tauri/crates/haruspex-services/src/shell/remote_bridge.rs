//! Bridges `haruspex_core::http_api::ShellPtyBridge` and `ShellPtyExecutor`
//! to a [`ShellManager`].

use std::time::{Duration, Instant};

use async_trait::async_trait;
use haruspex_core::agent::iteration::current_step_progress;
use haruspex_core::http_api::{ShellPtyBridge, TerminalCaller, TerminalKind};
use haruspex_core::tools::{CancellationToken, ShellPtyExecutor};
use serde::Deserialize;
use serde_json::{json, Value};

use super::context::read_recent_history;
use super::secret_prompt::{SecretChange, SecretWatch, SECRET_WAIT_MAX, SECRET_WAIT_PREFIX};
use super::{catalog, kind, platform, SessionId, ShellContextResponse, ShellIo, ShellManager};
use crate::sync_util::LockExt;

/// Terminals for the HTTP API and for `run_command`, over `shell`, with
/// output and exits sent through `io`.
pub struct ShellPtyBridgeImpl {
    shell: ShellManager,
    io: ShellIo,
    /// A user's terminal's sink, whose events are theirs; without it every
    /// terminal uses `io`.
    io_for_user: Option<UserIo>,
    /// The server's own data, which a confined terminal never sees.
    hidden: Vec<std::path::PathBuf>,
    /// Where a `host_account` terminal's ssh keeps the server's host key.
    known_hosts: Option<std::path::PathBuf>,
}

type UserIo = std::sync::Arc<dyn Fn(&str) -> ShellIo + Send + Sync>;

impl ShellPtyBridgeImpl {
    pub fn new(shell: ShellManager, io: ShellIo) -> Self {
        Self {
            shell,
            io,
            io_for_user: None,
            hidden: Vec::new(),
            known_hosts: None,
        }
    }

    /// Folders no confined terminal sees: the server's own data.
    pub fn with_hidden(mut self, hidden: Vec<std::path::PathBuf>) -> Self {
        self.hidden = hidden;
        self
    }

    /// The file a `host_account` terminal's ssh keeps localhost's key in.
    pub fn with_known_hosts(mut self, path: std::path::PathBuf) -> Self {
        self.known_hosts = Some(path);
        self
    }

    /// Start `caller`'s kind of terminal. A confined or `host_account` one
    /// ignores the shell the browser asked for.
    #[allow(clippy::too_many_arguments)]
    fn spawn_for(
        &self,
        caller: &TerminalCaller,
        cols: u16,
        rows: u16,
        shell_override: Option<String>,
        selection: Option<kind::ShellSelection>,
        cwd: Option<String>,
        memory_limit_percent: Option<u8>,
    ) -> Result<super::ShellSpawnResult, String> {
        let io = self.io_for(caller.user_id.as_deref());
        let owner = caller.user_id.clone();
        let spec = match &caller.kind {
            TerminalKind::Own => {
                return self.shell.spawn_session(
                    io,
                    cols,
                    rows,
                    shell_override,
                    selection,
                    cwd,
                    memory_limit_percent,
                    owner,
                )
            }
            TerminalKind::Confined { folders } => confined_spec(
                folders,
                cwd.as_deref(),
                &self.hidden,
                memory_limit_percent,
                owner,
            )?,
            TerminalKind::HostAccount { login } => host_account_spec(
                login,
                self.known_hosts.as_deref(),
                memory_limit_percent,
                owner,
            ),
        };
        self.shell.spawn_with(io, cols, rows, spec)
    }

    /// Give a server user's terminals a sink of their own (their bus handle).
    pub fn with_user_io(
        mut self,
        io_for_user: impl Fn(&str) -> ShellIo + Send + Sync + 'static,
    ) -> Self {
        self.io_for_user = Some(std::sync::Arc::new(io_for_user));
        self
    }

    fn io_for(&self, user_id: Option<&str>) -> ShellIo {
        match (user_id, &self.io_for_user) {
            (Some(user), Some(io_for_user)) => io_for_user(user),
            _ => self.io.clone(),
        }
    }
}

/// A confined terminal: bash (sh without it) in the command sandbox,
/// writing only in `folders` and their worktree folders, starting in `cwd`
/// when that is inside them.
fn confined_spec(
    folders: &[std::path::PathBuf],
    cwd: Option<&str>,
    hidden: &[std::path::PathBuf],
    memory_limit_percent: Option<u8>,
    owner: Option<String>,
) -> Result<super::SpawnSpec, String> {
    let first = folders
        .first()
        .ok_or("None of your folders is there yet: ask an admin to make it.")?;
    let start = cwd
        .and_then(|c| std::fs::canonicalize(c).ok())
        .filter(|c| haruspex_core::workspaces::inside(c, folders))
        .unwrap_or_else(|| first.clone());
    // Code puts a repository's worktrees beside it, in `<folder>-worktrees`.
    let writable = crate::command_sandbox::with_worktrees(folders);
    let program = ["/bin/bash", "/usr/bin/bash", "/bin/sh"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .unwrap_or("/bin/sh");
    Ok(super::SpawnSpec {
        program: program.to_string(),
        base_args: Vec::new(),
        wsl_distro: None,
        cwd: start.to_string_lossy().into_owned(),
        integration: true,
        memory_limit_percent,
        confine: Some(crate::command_sandbox::Confine {
            writable,
            readable: Vec::new(),
            hidden: hidden.to_vec(),
            home: std::env::var_os("HOME").map(std::path::PathBuf::from),
            no_network: false,
            keep_env: Vec::new(),
        }),
        owner,
    })
}

/// A `host_account` terminal: ssh to `login` on this server. sshd asks for
/// the password or takes the key; the agent and every forwarding are off.
fn host_account_spec(
    login: &str,
    known_hosts: Option<&std::path::Path>,
    memory_limit_percent: Option<u8>,
    owner: Option<String>,
) -> super::SpawnSpec {
    let mut base_args: Vec<String> = [
        "-t",
        "-a",
        "-x",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "StrictHostKeyChecking=accept-new",
    ]
    .map(String::from)
    .to_vec();
    if let Some(file) = known_hosts {
        base_args.push("-o".into());
        base_args.push(format!("UserKnownHostsFile={}", file.display()));
    }
    // `login` is a plain unix name (`db::valid_host_login`), so it can't
    // be taken for an option.
    base_args.extend(["-l".to_string(), login.to_string(), "localhost".to_string()]);
    super::SpawnSpec {
        program: "ssh".into(),
        base_args,
        wsl_distro: None,
        cwd: super::pty::resolve_cwd(),
        integration: false,
        memory_limit_percent,
        confine: None,
        owner,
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

impl ShellPtyBridge for ShellPtyBridgeImpl {
    fn dispatch(
        &self,
        cmd: &str,
        args: Value,
        caller: &TerminalCaller,
    ) -> Result<Option<Value>, String> {
        let state = &self.shell;
        let user_id = caller.user_id.as_deref();
        // A terminal is its user's alone: someone else's is "not found".
        if let Some(id) = args
            .get("sessionId")
            .and_then(Value::as_u64)
            .and_then(|id| SessionId::try_from(id).ok())
        {
            if cmd != "shell_take_scrollback"
                && cmd != "shell_take_chat"
                && !state.owned_by(id, user_id)
            {
                return Err("shell session not found".into());
            }
        }
        let own = caller.kind == TerminalKind::Own;
        let val = match cmd {
            "shell_platform_supported" => json!(platform::platform_supported()),
            "shell_list_shells" => json!(catalog::enumerate_shells()),
            "shell_spawn" => {
                let a: SpawnArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                let res = self.spawn_for(
                    caller,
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
                let res = self.spawn_for(
                    caller,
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
                // What it buffered goes out through its user's sink, as the
                // rest of its output does.
                let io = self.io_for(user_id);
                state.with_session(a.session_id, |s| {
                    s.mark_ready(&io, a.session_id);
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
                // The history file is the server account's own, not a
                // confined or ssh terminal's.
                if !own {
                    return Ok(Some(json!([])));
                }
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
                // Only the window stashes (a detached terminal's), and only
                // for itself.
                if user_id.is_some() {
                    return Ok(Some(Value::Null));
                }
                json!(state
                    .scrollback_stash
                    .lock_or_recover()
                    .remove(&a.session_id))
            }
            "shell_take_chat" => {
                let a: SessionIdArgs = serde_json::from_value(args).map_err(|e| e.to_string())?;
                if user_id.is_some() {
                    return Ok(Some(Value::Null));
                }
                json!(state.chat_stash.lock_or_recover().remove(&a.session_id))
            }
            _ => return Ok(None),
        };
        Ok(Some(val))
    }

    fn owns(&self, session_id: u32, user_id: Option<&str>) -> bool {
        self.shell.owned_by(session_id, user_id)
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

/// What a command whose password never came gives back.
fn format_no_password(said: &str) -> String {
    format!(
        "Command still waiting for a password after {} minutes; the user hasn't typed it. Ask them to type it in the terminal, then use shell_read to see the result, or shell_interrupt to give up.\nOutput so far:\n{}",
        SECRET_WAIT_MAX.as_secs() / 60,
        said.trim()
    )
}

/// What a command that outlived its wait gives back: it still holds the
/// terminal, and how to reach it.
fn format_still_running(said: &str, timeout: Duration) -> String {
    let mut out = format!(
        "Command still running after {}s; it holds the terminal. Use shell_read to watch its output, shell_input to send it input, or shell_interrupt to stop it. Do not run it again.",
        timeout.as_secs()
    );
    let trimmed = said.trim();
    out.push_str("\nOutput so far:");
    out.push_str(if trimmed.is_empty() { " (none)" } else { "\n" });
    out.push_str(trimmed);
    out
}

#[async_trait]
impl ShellPtyExecutor for ShellPtyBridgeImpl {
    async fn run_in_pty(
        &self,
        pty_session_id: u32,
        command: &str,
        timeout: Duration,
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
        // The command is in the terminal: its step says so, and the window
        // lets the user type into it (a password, a [y/N]) until it is done.
        let progress = current_step_progress();
        if let Some(progress) = &progress {
            progress.report(command);
        }

        // Pushed out while the command waits at a password prompt.
        let mut deadline = Instant::now() + timeout;
        let mut secret = SecretWatch::new(prev_output);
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
                // The shell marks its prompts and commands (OSC 133): what it
                // did is read from the marks, never from a quiet terminal.
                let marked = markers > 0;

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

                // A password prompt stops the clock: the user is the one typing.
                let change = secret.poll(cur_bytes, || s.output_text_since(prev_output, 4_096));
                if let Some(progress) = &progress {
                    match change {
                        SecretChange::Waiting(prompt) => {
                            progress.report(&format!("{SECRET_WAIT_PREFIX}{prompt}"));
                        }
                        SecretChange::Resumed => progress.report(command),
                        SecretChange::None => {}
                    }
                }
                if let Some(waited) = secret.waiting_for() {
                    if waited >= SECRET_WAIT_MAX {
                        let said = s.output_text_since(prev_output, 16_384);
                        return Ok(Some(format_no_password(&said)));
                    }
                    deadline = deadline.max(Instant::now() + timeout);
                }

                // A shell that marks nothing: after 1.5s of silence with output, take
                // what it printed, clearing fish's edit buffer. A marked shell is never
                // read this way: a quiet command (`… | tail`) is still running.
                let quiet = !marked
                    && secret.waiting_for().is_none()
                    && last_bytes > prev_output
                    && pending.is_none()
                    && last_growth.elapsed() >= Duration::from_millis(1500);
                if quiet || (!marked && Instant::now() >= deadline) {
                    let said = s.output_text_since(prev_output, 16_384);
                    if is_fish && pending.is_none() {
                        let _ = s.write(b"\x03");
                        return Ok(Some(format_rejected_line(&said, true)));
                    }
                    return Ok(Some(said));
                }
                if Instant::now() >= deadline {
                    let said = s.output_text_since(prev_output, 16_384);
                    return Ok(Some(format_still_running(&said, timeout)));
                }
                Ok(None)
            })?;

            if let Some(output) = poll {
                return Ok(output);
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use haruspex_core::events::{CoreEvent, EventBus};
    use std::path::{Path, PathBuf};

    /// A user's terminal, from spawn to exit, early output included, is
    /// theirs on the event stream; a terminal nobody in particular opened
    /// (the desktop, a server with no users) is nobody's.
    #[test]
    fn a_users_terminal_output_is_stamped_with_them_from_the_first_byte() {
        let bus = EventBus::default();
        let mut rx = bus.subscribe();
        let users_bus = bus.clone();
        let bridge = ShellPtyBridgeImpl::new(
            ShellManager::default(),
            super::super::core_io(bus.clone(), None),
        )
        .with_user_io(move |user| super::super::core_io(users_bus.for_user(Some(user)), None));

        let spawn = |user: Option<&str>| -> SessionId {
            let caller = TerminalCaller {
                user_id: user.map(str::to_string),
                kind: TerminalKind::Own,
            };
            let user = &caller;
            let res = bridge
                .dispatch(
                    "shell_spawn",
                    json!({ "cols": 80, "rows": 24, "shellOverride": "/bin/sh" }),
                    user,
                )
                .unwrap()
                .unwrap();
            let id: SessionId = serde_json::from_value(res["sessionId"].clone()).unwrap();
            // Output it makes before the page is ready is held, then sent.
            std::thread::sleep(Duration::from_millis(200));
            bridge
                .dispatch("shell_mark_ready", json!({ "sessionId": id }), user)
                .unwrap();
            bridge
                .dispatch(
                    "shell_write",
                    json!({ "sessionId": id, "data": "echo stamped\nexit\n" }),
                    user,
                )
                .unwrap();
            id
        };
        let anns = spawn(Some("ann")).to_string();
        let nobodys = spawn(None).to_string();

        let mut by_session: std::collections::HashMap<String, Vec<Option<String>>> =
            Default::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut exits = 0;
        while exits < 2 && Instant::now() < deadline {
            match rx.try_recv() {
                Some(ev) => {
                    let id = match &ev.event {
                        CoreEvent::ShellOutput { session_id, .. } => session_id.clone(),
                        CoreEvent::ShellExit { session_id } => {
                            exits += 1;
                            session_id.clone()
                        }
                        _ => continue,
                    };
                    by_session.entry(id).or_default().push(ev.user_id);
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        assert_eq!(exits, 2, "both terminals should exit");
        let ann = &by_session[&anns];
        assert!(ann.len() >= 2, "output and exit: {ann:?}");
        assert!(ann.iter().all(|u| u.as_deref() == Some("ann")), "{ann:?}");
        assert!(by_session[&nobodys].iter().all(Option::is_none));
    }

    /// A bash terminal with its prompt marked (OSC 133), ready for a command.
    fn marked_bash() -> Option<(ShellPtyBridgeImpl, SessionId)> {
        if !Path::new("/bin/bash").exists() {
            return None;
        }
        let bridge = ShellPtyBridgeImpl::new(
            ShellManager::default(),
            super::super::core_io(EventBus::default(), None),
        );
        let res = bridge
            .dispatch(
                "shell_spawn",
                json!({ "cols": 80, "rows": 24, "shellOverride": "/bin/bash" }),
                &caller(None),
            )
            .unwrap()
            .unwrap();
        let id: SessionId = serde_json::from_value(res["sessionId"].clone()).unwrap();
        bridge
            .dispatch(
                "shell_mark_ready",
                json!({ "sessionId": id }),
                &caller(None),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while bridge
            .shell
            .with_session(id, |s| Ok(s.marker_total()))
            .unwrap()
            == 0
        {
            assert!(Instant::now() < deadline, "bash never drew a marked prompt");
            std::thread::sleep(Duration::from_millis(50));
        }
        Some((bridge, id))
    }

    /// A command that prints nothing for a while (`… | tail`) is still
    /// running: it used to be read as a finished one after 1.5 s of quiet.
    #[tokio::test]
    async fn a_quiet_command_is_waited_for() {
        let Some((bridge, id)) = marked_bash() else {
            return;
        };
        let out = bridge
            .run_in_pty(
                id,
                "sleep 2 | tail -1; echo finished",
                Duration::from_secs(20),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(out.contains("finished"), "{out}");
    }

    /// One that outlives its wait is said to be running, not done.
    #[tokio::test]
    async fn a_command_past_its_timeout_is_still_running() {
        let Some((bridge, id)) = marked_bash() else {
            return;
        };
        let out = bridge
            .run_in_pty(
                id,
                "sleep 30",
                Duration::from_secs(1),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(out.starts_with("Command still running after 1s"), "{out}");
        let busy = bridge
            .shell
            .with_session(id, |s| Ok(s.pending_command_line()));
        assert_eq!(busy.unwrap().as_deref(), Some("sleep 30"));
    }

    /// A command at a password prompt outlives its timeout: the user is the
    /// one typing, and it ends when they have.
    #[tokio::test]
    async fn a_password_prompt_stops_the_clock() {
        let Some((bridge, id)) = marked_bash() else {
            return;
        };
        let bridge = std::sync::Arc::new(bridge);
        let runner = bridge.clone();
        let run = tokio::spawn(async move {
            runner
                .run_in_pty(
                    id,
                    "read -rs -p 'Password: ' pw; echo; echo \"got ${#pw}\"",
                    Duration::from_secs(1),
                    CancellationToken::new(),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!run.is_finished(), "a waiting prompt is not a timeout");
        bridge
            .shell
            .with_session(id, |s| s.write(b"hunter2\r"))
            .unwrap();
        let out = tokio::time::timeout(Duration::from_secs(10), run)
            .await
            .expect("the command ends once the password is in")
            .unwrap()
            .unwrap();
        assert!(out.contains("got 7"), "{out}");
        assert!(!out.contains("hunter2"), "{out}");
    }

    fn caller(user: Option<&str>) -> TerminalCaller {
        TerminalCaller {
            user_id: user.map(str::to_string),
            kind: TerminalKind::Own,
        }
    }

    /// Someone else's terminal is not there: not to write to, resize, read
    /// or kill, whoever opened it.
    #[test]
    fn a_terminal_is_its_users_alone() {
        let bus = EventBus::default();
        let bridge = ShellPtyBridgeImpl::new(
            ShellManager::default(),
            super::super::core_io(bus.clone(), None),
        );
        let spawn = |user: Option<&str>| -> SessionId {
            let res = bridge
                .dispatch(
                    "shell_spawn",
                    json!({ "cols": 80, "rows": 24, "shellOverride": "/bin/sh" }),
                    &caller(user),
                )
                .unwrap()
                .unwrap();
            serde_json::from_value(res["sessionId"].clone()).unwrap()
        };
        let anns = spawn(Some("ann"));
        let nobodys = spawn(None);
        for (id, who) in [(anns, Some("bob")), (anns, None), (nobodys, Some("ann"))] {
            for cmd in [
                "shell_write",
                "shell_resize",
                "shell_get_scrollback",
                "shell_kill",
            ] {
                let err = bridge
                    .dispatch(
                        cmd,
                        json!({ "sessionId": id, "data": "x", "cols": 1, "rows": 1 }),
                        &caller(who),
                    )
                    .unwrap_err();
                assert_eq!(err, "shell session not found", "{cmd} by {who:?}");
            }
        }
        bridge
            .dispatch(
                "shell_kill",
                json!({ "sessionId": anns }),
                &caller(Some("ann")),
            )
            .unwrap();
        bridge
            .dispatch("shell_kill", json!({ "sessionId": nobodys }), &caller(None))
            .unwrap();
    }

    /// A confined terminal starts in the folder asked for only when it is one
    /// of theirs, and may also write the worktrees Code puts beside one.
    #[test]
    fn a_confined_terminal_writes_only_in_its_folders() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let bob = base.join("bob");
        let proj = bob.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(base.join("bob-worktrees")).unwrap();
        std::fs::create_dir_all(base.join("ann")).unwrap();
        let hidden = vec![base.join("data")];
        let folders = vec![bob.clone()];

        let spec =
            confined_spec(&folders, proj.to_str(), &hidden, None, Some("bob".into())).unwrap();
        assert_eq!(spec.cwd, proj.to_string_lossy());
        assert_eq!(spec.owner.as_deref(), Some("bob"));
        let confine = spec.confine.unwrap();
        assert_eq!(
            confine.writable,
            vec![bob.clone(), base.join("bob-worktrees")]
        );
        assert_eq!(confine.hidden, hidden);

        for elsewhere in [base.join("ann"), base.clone(), PathBuf::from("/etc")] {
            let spec = confined_spec(&folders, elsewhere.to_str(), &hidden, None, None).unwrap();
            assert_eq!(spec.cwd, bob.to_string_lossy(), "{}", elsewhere.display());
        }
        assert!(confined_spec(&[], None, &hidden, None, None).is_err());
    }

    /// ssh to the user's own login, with nothing of the server's forwarded.
    #[test]
    fn a_host_account_terminal_is_ssh_to_their_login() {
        let spec = host_account_spec("bob", Some(Path::new("/data/known_hosts")), Some(50), None);
        assert_eq!(spec.program, "ssh");
        assert!(!spec.integration);
        assert!(spec.confine.is_none());
        let args = spec.base_args.join(" ");
        for wanted in [
            "-t",
            "-a",
            "-x",
            "ClearAllForwardings=yes",
            "UserKnownHostsFile=/data/known_hosts",
        ] {
            assert!(args.contains(wanted), "{wanted} in {args}");
        }
        assert!(args.ends_with("-l bob localhost"), "{args}");
    }
}
