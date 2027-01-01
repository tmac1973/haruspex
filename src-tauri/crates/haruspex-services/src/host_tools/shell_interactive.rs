//! `shell_read`, `shell_input` and `shell_interrupt`: the tools a Shell tab
//! turn uses on the program running in its terminal.
//!
//! `run_command` runs a command to its end. That leaves two cases it cannot
//! handle on the one live terminal: a program that never exits (a server)
//! holds the shell, and an interactive one (gdb, a REPL, a `[y/N]` prompt)
//! waits for input `run_command` cannot give. These tools read what such a
//! program printed, type into it, and stop it.
//!
//! A turn reaches only its own terminal: the session comes from the turn
//! (`ToolExecContext::pty_session`), never from the model's arguments.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::Value;
use tokio::time::Instant;

use crate::shell::{CapturedRegion, SessionId, ShellManager};
use crate::sync_util::LockExt;

/// Output up to this size goes to the model whole.
const INLINE_OUTPUT_MAX_BYTES: usize = 16 * 1024;

const SETTLE_POLL: Duration = Duration::from_millis(150);
const SETTLE_MAX: Duration = Duration::from_secs(6);
const INTERRUPT_POLL: Duration = Duration::from_millis(150);
const INTERRUPT_MAX: Duration = Duration::from_secs(4);

/// What the tools need from a terminal. A trait so the tests can script one.
pub trait Terminal: Send + Sync {
    /// The most recent command: the running one if there is one, else the last
    /// to finish. `None` before anything has run.
    fn last_region(&self, session: SessionId) -> Result<Option<CapturedRegion>, String>;
    /// How many commands have finished since the session started.
    fn completed_total(&self, session: SessionId) -> Result<u64, String>;
    fn write(&self, session: SessionId, data: &[u8]) -> Result<(), String>;
}

impl Terminal for ShellManager {
    fn last_region(&self, session: SessionId) -> Result<Option<CapturedRegion>, String> {
        ShellManager::last_region(self, session)
    }
    fn completed_total(&self, session: SessionId) -> Result<u64, String> {
        ShellManager::completed_total(self, session)
    }
    fn write(&self, session: SessionId, data: &[u8]) -> Result<(), String> {
        self.write_input(session, data)
    }
}

/// The interactive shell tools over one [`Terminal`].
pub struct ShellInteractive<T: Terminal> {
    terminal: T,
    /// Per session: the running program's output as far as the model has been
    /// shown it. A later read returns only what came after. Inside a long
    /// `ssh` session the running program is the ssh and its output is the
    /// whole remote session; returned in full on every read, a few dozen reads
    /// fill a context window.
    shown: Mutex<HashMap<SessionId, String>>,
}

impl<T: Terminal> ShellInteractive<T> {
    pub fn new(terminal: T) -> Self {
        Self {
            terminal,
            shown: Mutex::new(HashMap::new()),
        }
    }

    /// Run `name` if it is one of these tools.
    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        ctx: &ToolExecContext,
    ) -> Option<ToolOutput> {
        if !matches!(name, "shell_read" | "shell_input" | "shell_interrupt") {
            return None;
        }
        let Some(session) = ctx.pty_session else {
            return Some(ToolOutput::err(format!(
                "Error: {name} only works in a live terminal session — there is no interactive process to control here."
            )));
        };
        let result = match name {
            "shell_read" => self.read(session, flag(args, "full")).await,
            "shell_input" => {
                let text = args.get("text").and_then(Value::as_str).unwrap_or("");
                // `enter` defaults to true: only an explicit false sends raw keys.
                let enter = args.get("enter").and_then(Value::as_bool) != Some(false);
                self.input(session, text, enter, ctx).await
            }
            _ => self.interrupt(session, flag(args, "force"), ctx).await,
        };
        Some(result.unwrap_or_else(|e| ToolOutput::err(format!("Error: {name} failed: {e}"))))
    }

    async fn read(&self, session: SessionId, full: bool) -> Result<ToolOutput, String> {
        let Some(region) = self.terminal.last_region(session)? else {
            return Ok(ToolOutput::ok(
                "The terminal is idle at a prompt; nothing has run yet.",
            ));
        };
        if !region.pending {
            self.forget(session);
            let header = format!(
                "Last command finished (exit {}). Output:",
                region
                    .exit_code
                    .map_or_else(|| "unknown".to_string(), |c| c.to_string())
            );
            let body = region.output.trim_end();
            return Ok(ToolOutput::ok(if body.is_empty() {
                format!("{header} (no output).")
            } else {
                with_output(&header, body).await
            }));
        }
        let command = if region.command_line.is_empty() {
            "A command"
        } else {
            &region.command_line
        };
        let (unseen, only_new) = self.unseen(session, &region.output, full);
        let body = unseen.trim_end();
        let header = if only_new {
            format!("`{command}` is still running. Output since you last saw it:")
        } else {
            format!("`{command}` is still running. Output so far:")
        };
        Ok(ToolOutput::ok(if !body.is_empty() {
            with_output(&header, body).await
        } else if only_new {
            format!("{header} (none — pass full: true to see all of it again).")
        } else {
            format!("{header} (no output yet — it may be waiting for input).")
        }))
    }

    async fn input(
        &self,
        session: SessionId,
        text: &str,
        enter: bool,
        ctx: &ToolExecContext,
    ) -> Result<ToolOutput, String> {
        // Only a running program takes input. At an idle prompt this would type
        // a command and run it, past `run_command`'s approval.
        let before = self.terminal.last_region(session)?;
        let Some(before) = before.filter(|r| r.pending) else {
            return Ok(ToolOutput::err(
                "Error: Nothing is currently running or waiting for input in the terminal. shell_input only feeds an already-running interactive program. To run a command, use run_command (which goes through the safety check).",
            ));
        };
        let mut data = text.as_bytes().to_vec();
        if enter {
            data.push(b'\n');
        }
        self.terminal.write(session, &data)?;
        let (produced, still_running) = self.settle(session, &before.output, ctx).await?;
        let what = if text.is_empty() {
            "Sent Enter".to_string()
        } else {
            format!("Sent `{text}`")
        };
        let header = if still_running {
            format!("{what}. Output since:")
        } else {
            format!("{what}. The program then exited. Output:")
        };
        let body = produced.trim_end();
        Ok(ToolOutput::ok(if body.is_empty() {
            format!("{header} (no new output).")
        } else {
            with_output(&header, body).await
        }))
    }

    async fn interrupt(
        &self,
        session: SessionId,
        force: bool,
        ctx: &ToolExecContext,
    ) -> Result<ToolOutput, String> {
        let was_running = self
            .terminal
            .last_region(session)?
            .is_some_and(|r| r.pending);
        let before = self.terminal.completed_total(session)?;
        // Ctrl-\ (SIGQUIT) for a program that ignores Ctrl-C (SIGINT).
        let (key, label): (&[u8], &str) = if force {
            (b"\x1c", "Ctrl-\\ (SIGQUIT)")
        } else {
            (b"\x03", "Ctrl-C (SIGINT)")
        };
        self.terminal.write(session, key)?;
        if !was_running {
            return Ok(ToolOutput::ok(format!(
                "Sent {label}, but nothing was running — the terminal was already idle at a prompt."
            )));
        }
        if self.wait_for_completion(session, before, ctx).await? {
            self.forget(session);
            let header =
                format!("Sent {label}; the program stopped and the terminal is free again.");
            let region = self.terminal.last_region(session)?;
            let body = region.as_ref().map_or("", |r| r.output.trim_end());
            return Ok(ToolOutput::ok(if body.is_empty() {
                header
            } else {
                with_output(&format!("{header} Final output:"), body).await
            }));
        }
        let next = if force {
            "If it stays stuck, ask the user to use the terminal Restart button."
        } else {
            "Try shell_interrupt again with force:true."
        };
        Ok(ToolOutput::ok(format!(
            "Sent {label}, but the program is still running after {}s — it may be ignoring the signal. {next}",
            INTERRUPT_MAX.as_secs()
        )))
    }

    /// What of a running program's `output` to report: all of it, or only what
    /// the model has not been shown. Records `output` as shown either way.
    fn unseen(&self, session: SessionId, output: &str, full: bool) -> (String, bool) {
        let previous = self
            .shown
            .lock_or_recover()
            .insert(session, output.to_string());
        match previous {
            Some(shown) if !full && !shown.is_empty() => {
                match output.strip_prefix(shown.as_str()) {
                    Some(rest) => (rest.to_string(), true),
                    // The output ring rotated past what was shown.
                    None => (output.to_string(), false),
                }
            }
            _ => (output.to_string(), false),
        }
    }

    fn forget(&self, session: SessionId) {
        self.shown.lock_or_recover().remove(&session);
    }

    /// After input, wait until the running program's output stops growing
    /// (the same across two polls), the program exits, or the wait runs out.
    /// Returns what appeared after `baseline`, and whether it is still running.
    async fn settle(
        &self,
        session: SessionId,
        baseline: &str,
        ctx: &ToolExecContext,
    ) -> Result<(String, bool), String> {
        let deadline = Instant::now() + SETTLE_MAX;
        let mut previous = String::new();
        let mut stable = 0;
        loop {
            pause(SETTLE_POLL, ctx).await?;
            let region = self.terminal.last_region(session)?;
            let current = region.as_ref().map_or("", |r| r.output.as_str());
            if !region.as_ref().is_some_and(|r| r.pending) {
                self.forget(session);
                return Ok((after(current, baseline).to_string(), false));
            }
            stable = if current == previous { stable + 1 } else { 0 };
            if stable >= 2 || Instant::now() >= deadline {
                // The model now has everything up to here.
                self.shown
                    .lock_or_recover()
                    .insert(session, current.to_string());
                return Ok((after(current, baseline).to_string(), true));
            }
            previous = current.to_string();
        }
    }

    /// Wait for one more command to finish: the foreground program died and
    /// the shell gave its prompt back.
    async fn wait_for_completion(
        &self,
        session: SessionId,
        before: u64,
        ctx: &ToolExecContext,
    ) -> Result<bool, String> {
        let deadline = Instant::now() + INTERRUPT_MAX;
        loop {
            pause(INTERRUPT_POLL, ctx).await?;
            if self.terminal.completed_total(session)? > before {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
        }
    }
}

fn flag(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool) == Some(true)
}

/// Sleep for `period`, or stop early with an error when the turn is cancelled.
async fn pause(period: Duration, ctx: &ToolExecContext) -> Result<(), String> {
    tokio::select! {
        _ = ctx.cancel.cancelled() => Err("cancelled".into()),
        _ = tokio::time::sleep(period) => Ok(()),
    }
}

/// What `current` holds beyond `baseline`; all of it when the output ring
/// rotated past the baseline.
fn after<'a>(current: &'a str, baseline: &str) -> &'a str {
    if baseline.is_empty() {
        return current;
    }
    current.strip_prefix(baseline).unwrap_or(current)
}

/// `header`, then `body`: whole when it fits, else its head and tail with the
/// full text saved to a file the model can read.
async fn with_output(header: &str, body: &str) -> String {
    let Some(shortened) = head_and_tail(body, INLINE_OUTPUT_MAX_BYTES) else {
        return format!("{header}\n{body}");
    };
    match crate::command_run::write_overflow(body.to_string()).await {
        Ok(path) => format!(
            "{header}\n{shortened}\nFull output ({} bytes) saved to {path} — read it with fs_read_text (offset/limit).",
            body.len()
        ),
        // The marker inside `shortened` still says what was dropped.
        Err(_) => format!("{header}\n{shortened}"),
    }
}

/// `text` cut to its first and last `max_bytes / 2` bytes, with a marker in
/// between that says how much is gone. `None` when it already fits.
fn head_and_tail(text: &str, max_bytes: usize) -> Option<String> {
    if text.len() <= max_bytes {
        return None;
    }
    let half = max_bytes / 2;
    let mut head_end = half;
    while !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len() - half;
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    Some(format!(
        "{}\n[... {} bytes omitted ...]\n{}",
        &text[..head_end],
        tail_start - head_end,
        &text[tail_start..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::events::EventBus;
    use haruspex_core::inference::CancellationToken;
    use haruspex_core::secrets::SecretRedactor;
    use haruspex_core::tools::{
        HeadlessInteractionDelegate, NoopScreenCaptureService, ToolModeProfile,
    };
    use serde_json::json;
    use std::sync::Arc;

    /// How the fake program reacts to something typed at it.
    type Reaction = Box<dyn Fn(&FakeTerminal) + Send + Sync>;

    /// A terminal whose state the test sets, and which records what is typed.
    #[derive(Default)]
    struct FakeTerminal {
        region: Mutex<Option<CapturedRegion>>,
        completed: Mutex<u64>,
        written: Mutex<Vec<Vec<u8>>>,
        /// Applied to the state on each write, to play the program's reaction.
        on_write: Mutex<Option<Reaction>>,
    }

    impl FakeTerminal {
        fn set(&self, command: &str, output: &str, pending: bool) {
            *self.region.lock().unwrap() = Some(CapturedRegion {
                command_line: command.into(),
                output: output.into(),
                exit_code: (!pending).then_some(0),
                cwd: None,
                truncated: false,
                pending,
                output_start: 0,
                output_end: output.len() as u64,
            });
        }
    }

    impl Terminal for Arc<FakeTerminal> {
        fn last_region(&self, _: SessionId) -> Result<Option<CapturedRegion>, String> {
            Ok(self.region.lock().unwrap().clone())
        }
        fn completed_total(&self, _: SessionId) -> Result<u64, String> {
            Ok(*self.completed.lock().unwrap())
        }
        fn write(&self, _: SessionId, data: &[u8]) -> Result<(), String> {
            self.written.lock().unwrap().push(data.to_vec());
            if let Some(react) = self.on_write.lock().unwrap().as_ref() {
                react(self);
            }
            Ok(())
        }
    }

    fn ctx(pty_session: Option<u32>) -> ToolExecContext {
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
            session_id: "s".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Shell,
            pty_session,
            deep_research: false,
            read_only: false,
            workdir: None,
            db: None,
            user_db: None,
            user_paths: None,
            bus: EventBus::default(),
            redactor: SecretRedactor::new(),
            screen: Arc::new(NoopScreenCaptureService),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            cancel: CancellationToken::new(),
        }
    }

    fn tools() -> (Arc<FakeTerminal>, ShellInteractive<Arc<FakeTerminal>>) {
        let terminal = Arc::new(FakeTerminal::default());
        (terminal.clone(), ShellInteractive::new(terminal))
    }

    async fn run(
        tools: &ShellInteractive<Arc<FakeTerminal>>,
        name: &str,
        args: Value,
        ctx: &ToolExecContext,
    ) -> ToolOutput {
        tools.execute(name, &args, ctx).await.expect("a shell tool")
    }

    #[tokio::test]
    async fn a_turn_without_a_terminal_reaches_none() {
        let (terminal, tools) = tools();
        terminal.set("python", ">>> ", true);
        // The model cannot name a session: one in the arguments is ignored.
        let out = run(
            &tools,
            "shell_input",
            json!({ "text": "import os", "session_id": 1 }),
            &ctx(None),
        )
        .await;
        assert!(out.is_error);
        assert!(out
            .content
            .contains("only works in a live terminal session"));
        assert!(terminal.written.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn input_is_refused_at_an_idle_prompt() {
        let (terminal, tools) = tools();
        // Nothing has run yet.
        let out = run(
            &tools,
            "shell_input",
            json!({ "text": "rm -rf ~" }),
            &ctx(Some(1)),
        )
        .await;
        assert!(out.is_error, "{}", out.content);
        // The last command has finished.
        terminal.set("ls", "a\nb\n", false);
        let out = run(
            &tools,
            "shell_input",
            json!({ "text": "rm -rf ~" }),
            &ctx(Some(1)),
        )
        .await;
        assert!(out.is_error);
        assert!(out.content.contains("use run_command"));
        assert!(terminal.written.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn input_reaches_a_running_program_and_returns_what_followed() {
        let (terminal, tools) = tools();
        terminal.set("python", ">>> ", true);
        *terminal.on_write.lock().unwrap() =
            Some(Box::new(|t| t.set("python", ">>> 1+1\n2\n>>> ", true)));
        let out = run(
            &tools,
            "shell_input",
            json!({ "text": "1+1" }),
            &ctx(Some(1)),
        )
        .await;
        assert!(!out.is_error, "{}", out.content);
        assert_eq!(terminal.written.lock().unwrap()[0], b"1+1\n");
        assert!(out.content.starts_with("Sent `1+1`. Output since:"));
        assert!(out.content.contains("1+1\n2\n>>>"));
        // What the program had printed before the input is not repeated.
        assert!(!out.content.contains(">>> 1+1\n2\n>>> \n>>>"));
    }

    #[tokio::test(start_paused = true)]
    async fn enter_false_sends_raw_keys() {
        let (terminal, tools) = tools();
        terminal.set("less", "page one", true);
        run(
            &tools,
            "shell_input",
            json!({ "text": "q", "enter": false }),
            &ctx(Some(1)),
        )
        .await;
        assert_eq!(terminal.written.lock().unwrap()[0], b"q");
    }

    #[tokio::test]
    async fn read_returns_only_new_output_of_a_running_program() {
        let (terminal, tools) = tools();
        terminal.set("npm run dev", "ready\n", true);
        let first = run(&tools, "shell_read", json!({}), &ctx(Some(1))).await;
        assert!(first.content.contains("Output so far:"));
        assert!(first.content.contains("ready"));

        terminal.set("npm run dev", "ready\nGET /\n", true);
        let second = run(&tools, "shell_read", json!({}), &ctx(Some(1))).await;
        assert!(second.content.contains("Output since you last saw it:"));
        assert!(second.content.contains("GET /"));
        assert!(!second.content.contains("ready"));

        let again = run(&tools, "shell_read", json!({}), &ctx(Some(1))).await;
        assert!(again.content.contains("(none — pass full: true"));

        let full = run(&tools, "shell_read", json!({ "full": true }), &ctx(Some(1))).await;
        assert!(full.content.contains("ready\nGET /"));
    }

    #[tokio::test]
    async fn read_reports_a_finished_command_with_its_exit_code() {
        let (terminal, tools) = tools();
        terminal.set("make", "built\n", false);
        let out = run(&tools, "shell_read", json!({}), &ctx(Some(1))).await;
        assert_eq!(
            out.content,
            "Last command finished (exit 0). Output:\nbuilt"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn interrupt_reports_whether_the_program_stopped() {
        let (terminal, tools) = tools();
        terminal.set("sleep 100", "", true);
        *terminal.on_write.lock().unwrap() = Some(Box::new(|t| {
            *t.completed.lock().unwrap() += 1;
            t.set("sleep 100", "^C\n", false);
        }));
        let out = run(&tools, "shell_interrupt", json!({}), &ctx(Some(1))).await;
        assert_eq!(terminal.written.lock().unwrap()[0], b"\x03");
        assert!(out.content.contains("the program stopped"));

        // A program that ignores the signal.
        let (terminal, tools) = tools_ignoring_signals();
        let out = run(&tools, "shell_interrupt", json!({}), &ctx(Some(1))).await;
        assert!(out.content.contains("still running after 4s"));
        assert!(out.content.contains("force:true"));
        let out = run(
            &tools,
            "shell_interrupt",
            json!({ "force": true }),
            &ctx(Some(1)),
        )
        .await;
        assert_eq!(terminal.written.lock().unwrap()[1], b"\x1c");
        assert!(out.content.contains("Restart button"));
    }

    fn tools_ignoring_signals() -> (Arc<FakeTerminal>, ShellInteractive<Arc<FakeTerminal>>) {
        let (terminal, tools) = tools();
        terminal.set("stubborn", "", true);
        (terminal, tools)
    }

    #[tokio::test]
    async fn interrupt_at_an_idle_prompt_says_so() {
        let (terminal, tools) = tools();
        terminal.set("ls", "a\n", false);
        let out = run(&tools, "shell_interrupt", json!({}), &ctx(Some(1))).await;
        assert!(out.content.contains("nothing was running"));
    }

    #[test]
    fn long_output_keeps_its_head_and_tail() {
        assert_eq!(head_and_tail("short", 16), None);
        let text = format!("{}{}", "a".repeat(20), "z".repeat(20));
        let cut = head_and_tail(&text, 16).unwrap();
        assert!(cut.starts_with("aaaaaaaa\n[... 24 bytes omitted ...]\n"));
        assert!(cut.ends_with("zzzzzzzz"));
        // A cut never lands inside a character.
        let cut = head_and_tail(&"é".repeat(40), 15).unwrap();
        assert!(cut.starts_with("ééé\n"));
    }
}
