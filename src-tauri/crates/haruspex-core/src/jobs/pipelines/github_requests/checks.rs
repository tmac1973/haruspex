//! A fix plan's Checks: the build and test commands its `## Checks` section
//! names, run by Haruspex itself in the `NoNetwork` sandbox after the coding
//! run and before the push. The model's own word that the tests pass is not
//! enough to push on.
//!
//! On Windows they run in PowerShell, one line at a time: Git for Windows'
//! `sh` is not on `PATH`, and its msys runtime can't start in the sandbox's
//! AppContainer (#1869). A worktree in WSL runs in the distro, in `sh`.

use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::jobs::pipelines::autonomous_coding::plan_parse::extract_decision_command;
use crate::text_util::shell_quote;
use crate::tools::{CommandHost, CommandSandbox};

use super::prompt::CHECKS_HEADING;

/// The longest the checks may run.
pub const CHECKS_TIMEOUT_SECS: u64 = 1800;
/// How much of the output a failure comment quotes.
pub const TAIL_LINES: usize = 40;

/// How the checks went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChecksResult {
    Passed,
    /// The end of the output, for the failure comment.
    Failed(String),
}

/// The plan's Checks block, or `None` when it has none (or an empty one).
pub fn checks_block(plan: &str) -> Option<String> {
    extract_decision_command(plan, CHECKS_HEADING)
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty())
}

/// The last [`TAIL_LINES`] lines of the output, stderr after stdout.
pub fn output_tail(stdout: &str, stderr: &str) -> String {
    let all = format!("{}\n{}", stdout.trim_end(), stderr.trim_end());
    let lines: Vec<&str> = all.trim().split('\n').collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

/// Whether `worktree`'s checks run in PowerShell, one line at a time: on
/// Windows, unless the worktree is in WSL.
pub fn checks_in_powershell(worktree: &Path) -> bool {
    cfg!(windows) && crate::wsl_path::parse_wsl_unc(&worktree.to_string_lossy()).is_none()
}

/// The block's commands for PowerShell: one a line, with blank lines and
/// `#` comments left out, and a line ending in a backtick joined to the next.
fn powershell_lines(block: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut pending = String::new();
    for line in block.lines() {
        let line = line.trim();
        if pending.is_empty() && (line.is_empty() || line.starts_with('#')) {
            continue;
        }
        match line.strip_suffix('`') {
            Some(start) => {
                pending.push_str(start.trim_end());
                pending.push(' ');
            }
            None => {
                pending.push_str(line);
                lines.push(std::mem::take(&mut pending).trim().to_string());
            }
        }
    }
    if !pending.trim().is_empty() {
        lines.push(pending.trim().to_string());
    }
    lines
}

/// Run the checks in `worktree`, network off. In `sh` the whole block is one
/// `sh -e` script, so `cd`, comments and `\` continuations work as in a
/// script; in PowerShell each line runs on its own from the worktree. Either
/// way the first failing command stops them.
pub async fn run_checks(
    host: &dyn CommandHost,
    worktree: &Path,
    block: &str,
    cancel: CancellationToken,
) -> Result<ChecksResult, String> {
    if checks_in_powershell(worktree) {
        return run_lines(host, worktree, &powershell_lines(block), cancel).await;
    }
    let r = host
        .run_sandboxed(
            &format!("sh -e -c {}", shell_quote(block)),
            worktree,
            CHECKS_TIMEOUT_SECS,
            Some(CommandSandbox::NoNetwork),
            cancel,
        )
        .await?;
    if r.exit_code == Some(0) && !r.killed {
        return Ok(ChecksResult::Passed);
    }
    let tail = output_tail(&r.stdout, &r.stderr);
    let why = if r.killed {
        format!("Stopped after {} minutes.", CHECKS_TIMEOUT_SECS / 60)
    } else {
        String::new()
    };
    let text = [tail, why]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    Ok(ChecksResult::Failed(if text.is_empty() {
        "(no output)".into()
    } else {
        text
    }))
}

/// Each line in turn, each from `worktree`, within [`CHECKS_TIMEOUT_SECS`] in
/// all; the first that fails stops them, with its output's tail.
async fn run_lines(
    host: &dyn CommandHost,
    worktree: &Path,
    lines: &[String],
    cancel: CancellationToken,
) -> Result<ChecksResult, String> {
    let started = std::time::Instant::now();
    for line in lines {
        let left = CHECKS_TIMEOUT_SECS.saturating_sub(started.elapsed().as_secs());
        if left == 0 {
            return Ok(ChecksResult::Failed(format!(
                "Stopped after {} minutes, before `{line}`.",
                CHECKS_TIMEOUT_SECS / 60
            )));
        }
        let r = host
            .run_sandboxed(
                line,
                worktree,
                left,
                Some(CommandSandbox::NoNetwork),
                cancel.clone(),
            )
            .await?;
        if r.exit_code == Some(0) && !r.killed {
            continue;
        }
        let how = if r.killed {
            format!("was stopped after {} minutes", CHECKS_TIMEOUT_SECS / 60)
        } else {
            match r.exit_code {
                Some(code) => format!("failed with exit code {code}"),
                None => "was ended".to_string(),
            }
        };
        let tail = output_tail(&r.stdout, &r.stderr);
        return Ok(ChecksResult::Failed(
            [tail, format!("`{line}` {how}.")]
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    Ok(ChecksResult::Passed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checks_block_is_the_fenced_commands() {
        let plan = "# Phase 01 — x\n\n## Checks\n\n```sh\nnpm test\n```\n";
        assert_eq!(checks_block(plan).as_deref(), Some("npm test"));
        assert_eq!(checks_block("# Phase 01 — x\n"), None);
    }

    #[test]
    fn powershell_gets_one_command_a_line() {
        let block =
            "# build first\ncargo build --offline\n\n  cargo test `\n    --offline\nnpm test";
        assert_eq!(
            powershell_lines(block),
            ["cargo build --offline", "cargo test --offline", "npm test"]
        );
        assert!(powershell_lines("\n# nothing\n").is_empty());
    }

    /// Runs every command it is given in the sandbox; one containing `fail`
    /// exits 2.
    #[derive(Default)]
    struct Lines(std::sync::Mutex<Vec<(String, Option<CommandSandbox>)>>);

    #[async_trait::async_trait]
    impl CommandHost for Lines {
        fn protected_targets(&self) -> crate::tools::native::boundary::ProtectedTargets {
            Default::default()
        }

        async fn run(
            &self,
            command: &str,
            cwd: &Path,
            timeout_secs: u64,
            cancel: CancellationToken,
        ) -> Result<crate::tools::CommandOutcome, String> {
            self.run_sandboxed(command, cwd, timeout_secs, None, cancel)
                .await
        }

        async fn run_sandboxed(
            &self,
            command: &str,
            _cwd: &Path,
            _timeout_secs: u64,
            sandbox: Option<CommandSandbox>,
            _cancel: CancellationToken,
        ) -> Result<crate::tools::CommandOutcome, String> {
            self.0.lock().unwrap().push((command.to_string(), sandbox));
            let failed = command.contains("fail");
            Ok(crate::tools::CommandOutcome {
                stdout: format!("ran {command}"),
                stderr: String::new(),
                exit_code: Some(if failed { 2 } else { 0 }),
                killed: false,
                duration_ms: 1,
                out_of_memory: false,
                stopped_background: false,
            })
        }
    }

    #[tokio::test]
    async fn lines_run_in_turn_in_the_sandbox_and_the_first_failure_stops_them() {
        let host = Lines::default();
        let lines = ["cargo build".to_string(), "cargo test".to_string()];
        let r = run_lines(&host, Path::new("w"), &lines, CancellationToken::new()).await;
        assert_eq!(r, Ok(ChecksResult::Passed));
        let ran = host.0.lock().unwrap().clone();
        assert_eq!(
            ran,
            [
                ("cargo build".to_string(), Some(CommandSandbox::NoNetwork)),
                ("cargo test".to_string(), Some(CommandSandbox::NoNetwork))
            ]
        );

        let host = Lines::default();
        let lines = ["a".to_string(), "fail b".to_string(), "c".to_string()];
        let r = run_lines(&host, Path::new("w"), &lines, CancellationToken::new()).await;
        assert_eq!(
            r,
            Ok(ChecksResult::Failed(
                "ran fail b\n`fail b` failed with exit code 2.".into()
            ))
        );
        assert_eq!(host.0.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_wsl_worktree_runs_in_sh_and_so_does_any_off_windows() {
        assert!(!checks_in_powershell(Path::new(
            r"\\wsl.localhost\Ubuntu\home\tim\proj"
        )));
        assert_eq!(
            checks_in_powershell(Path::new("/home/tim/proj")),
            cfg!(windows)
        );
    }

    #[test]
    fn the_tail_keeps_the_last_lines() {
        let out: Vec<String> = (0..50).map(|i| i.to_string()).collect();
        let tail = output_tail(&out.join("\n"), "err\n");
        assert!(
            tail.starts_with("11\n") && tail.ends_with("49\nerr"),
            "{tail}"
        );
        assert_eq!(output_tail("", ""), "");
    }
}
