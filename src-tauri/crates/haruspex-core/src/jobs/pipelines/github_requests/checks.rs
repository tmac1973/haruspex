//! A fix plan's Checks: the build and test commands its `## Checks` section
//! names, run by Haruspex itself in the `NoNetwork` sandbox after the coding
//! run and before the push. The model's own word that the tests pass is not
//! enough to push on. The window's `checks.ts`.

use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::jobs::pipelines::autonomous_coding::plan_parse::extract_decision_command;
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

/// `text` quoted for a POSIX shell.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The last [`TAIL_LINES`] lines of the output, stderr after stdout.
pub fn output_tail(stdout: &str, stderr: &str) -> String {
    let all = format!("{}\n{}", stdout.trim_end(), stderr.trim_end());
    let lines: Vec<&str> = all.trim().split('\n').collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

/// Run the whole block as one `sh -e` script in `worktree`, network off, so
/// `cd`, comments and `\` continuations work as in a script and the first
/// failing command stops it.
pub async fn run_checks(
    host: &dyn CommandHost,
    worktree: &Path,
    block: &str,
    cancel: CancellationToken,
) -> Result<ChecksResult, String> {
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
    fn quoting_survives_a_single_quote() {
        assert_eq!(shell_quote("echo 'hi'"), r"'echo '\''hi'\'''");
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
