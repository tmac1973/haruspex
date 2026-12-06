//! Live terminal state note injection (placed on the newest user message for
//! KV-cache stability) and nested `ssh`/container session detection.

use serde::{Deserialize, Serialize};

/// Live terminal context captured from the Shell tab's PTY before a turn.
#[derive(Clone, Debug, Default, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellTerminalState {
    #[serde(default)]
    #[ts(optional = nullable)]
    pub cwd: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub last_command: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub last_exit_code: Option<i32>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub recent_output: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub foreground_process: Option<String>,
}

/// Detect whether the active PTY appears to be inside a nested remote/container
/// shell (`ssh`, `docker exec`, `podman exec`, `kubectl exec`, `distrobox`).
/// When true, local filesystem writes (`fs_write_*`, `fs_edit_text`) are refused
/// because local paths do not correspond to the remote/container filesystem.
pub fn detect_nested_session(state: &ShellTerminalState) -> Option<&'static str> {
    let candidates = [
        state.foreground_process.as_deref().unwrap_or(""),
        state.last_command.as_deref().unwrap_or(""),
    ];
    for text in candidates {
        let lower = text.to_ascii_lowercase();
        if lower.contains("ssh ") || lower == "ssh" {
            return Some("ssh");
        }
        if lower.contains("docker exec") || lower.contains("docker run") {
            return Some("docker");
        }
        if lower.contains("podman exec") || lower.contains("podman run") {
            return Some("podman");
        }
        if lower.contains("kubectl exec") {
            return Some("kubectl");
        }
        if lower.contains("distrobox enter") {
            return Some("distrobox");
        }
    }
    None
}

/// Shell-specific syntax guidance appended to the Shell system prompt.
pub fn shell_syntax_hint(shell_kind: &str) -> String {
    if let Some(ps) = crate::prompts::powershell::PowerShell::from_shell_name(shell_kind) {
        return crate::prompts::powershell::powershell_rules(ps);
    }
    let base = shell_kind
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shell_kind)
        .to_ascii_lowercase();
    let hint = match base.as_str() {
        "fish" => "Active shell is `fish` (NOT POSIX/bash): use `$status` instead of `$?`, `set VAR val` instead of `VAR=val`, `for x in ...; ...; end` instead of `do ... done`, and avoid bash heredocs (`<<EOF`). For complex POSIX scripts, run `bash -c '...'`.",
        _ => "Active shell is POSIX (`bash`/`zsh`/`sh`): standard POSIX pipelines, quoting, and `&&` chaining apply.",
    };
    hint.to_string()
}

/// Format the live terminal state note prepended to the newest user message
/// (never the system prompt, so earlier turns remain a cached KV prefix).
pub fn build_shell_terminal_note(state: &ShellTerminalState) -> Option<String> {
    let mut lines = Vec::new();
    if let Some(cwd) = state.cwd.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("cwd: {cwd}"));
    }
    if let Some(proc_name) = state
        .foreground_process
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        lines.push(format!("foreground: {proc_name}"));
    }
    if let Some(cmd) = state
        .last_command
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        lines.push(format!("last_command: {cmd}"));
    }
    if let Some(code) = state.last_exit_code {
        lines.push(format!("last_exit_code: {code}"));
    }
    if let Some(nested) = detect_nested_session(state) {
        lines.push(format!(
            "nested_session: {nested} (local filesystem write tools are disabled)"
        ));
    }
    if let Some(out) = state
        .recent_output
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let tail: String = out
            .chars()
            .rev()
            .take(1500)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        lines.push(format!("recent_output:\n```\n{tail}\n```"));
    }
    if lines.is_empty() {
        None
    } else {
        Some(format!("[Terminal state]\n{}", lines.join("\n")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_nested_ssh_and_formats_shell_hints() {
        let st = ShellTerminalState {
            cwd: Some("/home/tim".into()),
            foreground_process: Some("ssh prod-box".into()),
            ..Default::default()
        };
        assert_eq!(detect_nested_session(&st), Some("ssh"));
        let note = build_shell_terminal_note(&st).unwrap();
        assert!(note.contains("nested_session: ssh"));
        assert!(shell_syntax_hint("fish").contains("set VAR val"));
        assert!(shell_syntax_hint("powershell").contains("$env:VAR"));
        // `powershell` is Windows PowerShell 5.1, which has no `&&`; `pwsh` is 7.
        assert!(shell_syntax_hint("powershell").contains("no && or ||"));
        assert!(!shell_syntax_hint("pwsh").contains("no && or ||"));
        assert!(shell_syntax_hint("pwsh.exe").contains("PowerShell 7"));
        assert!(shell_syntax_hint("bash").contains("POSIX"));
    }
}
