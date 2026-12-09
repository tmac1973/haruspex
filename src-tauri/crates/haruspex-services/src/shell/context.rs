use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use super::platform;

/// Captured at PTY spawn time. Cheap to read but doesn't change for the
/// lifetime of the shell session — distro upgrades mid-session would
/// require respawning anyway.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct SessionContext {
    pub os: String,
    pub kernel: String,
    pub distro_id: Option<String>,
    pub distro_name: Option<String>,
    pub distro_version: Option<String>,
    pub shell_path: String,
    pub shell_name: String,
    pub shell_version: Option<String>,
    pub home: Option<String>,
    pub hostname: Option<String>,
}

impl SessionContext {
    pub fn capture(shell_path: &str, wsl_distro: Option<&str>) -> Self {
        // WSL sessions describe the distro, not the Windows host: probe inside
        // it via wsl.exe. Fall back to host capture if the probe fails.
        if let Some(distro) = wsl_distro {
            if let Some(ctx) = super::wsl::capture_context(distro) {
                return ctx;
            }
        }
        let kernel = uname_r();
        // OS / distro identity is platform-specific: Linux parses
        // /etc/os-release, macOS reads sw_vers. The kernel (uname -r),
        // shell, history, and hostname are captured the same way everywhere.
        let os_info = platform::capture_os();
        let os = os_info.os;
        let distro_id = os_info.distro_id;
        let distro_name = os_info.distro_name;
        let distro_version = os_info.distro_version;
        let shell_name = Path::new(shell_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(shell_path)
            .to_string();
        let shell_version = probe_shell_version(shell_path);
        Self {
            os,
            kernel,
            distro_id,
            distro_name,
            distro_version,
            shell_path: shell_path.to_string(),
            shell_name,
            shell_version,
            home: crate::env_util::home_dir_string(),
            hostname: hostname(),
        }
    }
}

#[cfg(not(windows))]
fn uname_r() -> String {
    Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Windows has no `uname`. Use the OS build string from `cmd /c ver`
/// (e.g. "10.0.22631.4317") as the kernel field.
#[cfg(windows)]
fn uname_r() -> String {
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "ver"]);
    platform::apply_no_window(&mut cmd);
    let out = cmd.output();
    let text = out
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if let (Some(start), Some(rel)) = (text.find('['), text.find(']')) {
        let inner = text[start + 1..rel].trim();
        let v = inner.strip_prefix("Version ").unwrap_or(inner).trim();
        if !v.is_empty() {
            return v.to_string();
        }
    }
    "unknown".to_string()
}

fn probe_shell_version(shell_path: &str) -> Option<String> {
    let name = Path::new(shell_path).file_name()?.to_str()?;
    // PowerShell doesn't have a reliable `--version` (5.1 doesn't support it);
    // ask $PSVersionTable instead.
    let lname = name.to_ascii_lowercase();
    if lname == "pwsh.exe" || lname == "powershell.exe" {
        return probe_powershell_version(shell_path);
    }
    // Most shells respond to --version on stdout; fish puts it there too.
    // bash prints to stdout; zsh prints to stdout; fish prints to stdout.
    let output = Command::new(shell_path).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    // Take just the first line; bash/zsh print a verbose banner.
    let first_line = text.lines().next().unwrap_or("").trim().to_string();
    if first_line.is_empty() {
        None
    } else {
        Some(format!("{name}: {first_line}"))
    }
}

/// Probe PowerShell's version via `$PSVersionTable` → e.g. "PowerShell 7.6.2".
fn probe_powershell_version(shell_path: &str) -> Option<String> {
    let mut cmd = Command::new(shell_path);
    cmd.args([
        "-NoProfile",
        "-NoLogo",
        "-Command",
        "$PSVersionTable.PSVersion.ToString()",
    ]);
    platform::apply_no_window(&mut cmd);
    let output = cmd.output().ok()?;
    let v = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if v.is_empty() {
        None
    } else {
        Some(format!("PowerShell {v}"))
    }
}

fn hostname() -> Option<String> {
    if let Ok(h) = std::env::var("HOSTNAME") {
        if !h.is_empty() {
            return Some(h);
        }
    }
    // Windows sets COMPUTERNAME — read it directly to avoid spawning (and
    // flashing) hostname.exe.
    #[cfg(windows)]
    if let Ok(h) = std::env::var("COMPUTERNAME") {
        if !h.is_empty() {
            return Some(h);
        }
    }
    Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Best-effort read of the user's shell history. Returns at most `n`
/// most-recent commands. Empty Vec on failure or unrecognized shell.
pub fn read_recent_history(shell_name: &str, n: usize) -> Vec<String> {
    let Some(path) = history_path(shell_name) else {
        return Vec::new();
    };
    read_history_from(&path, shell_name, n)
}

fn read_history_from(path: &Path, shell_name: &str, n: usize) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let lines: Vec<&str> = match shell_name {
        "zsh" => parse_zsh_history(&text),
        _ => text.lines().filter(|l| !l.is_empty()).collect(),
    };
    let start = lines.len().saturating_sub(n);
    let known = crate::secrets::known_values();
    lines[start..]
        .iter()
        .map(|s| crate::text_util::redact_secrets(s, &known))
        .collect()
}

fn history_path(shell_name: &str) -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    let home_dir = PathBuf::from(&home);
    // Honor HISTFILE only when it resolves to an existing regular file under $HOME.
    if let Ok(h) = std::env::var("HISTFILE") {
        if !h.is_empty() {
            let candidate = PathBuf::from(h);
            if let (Ok(canon_home), Ok(canon_file)) = (
                std::fs::canonicalize(&home_dir),
                std::fs::canonicalize(&candidate),
            ) {
                if canon_file.starts_with(&canon_home) && canon_file.is_file() {
                    return Some(canon_file);
                }
            }
        }
    }
    let file = match shell_name {
        "bash" => ".bash_history",
        "zsh" => ".zsh_history",
        "fish" => return Some(home_dir.join(".local/share/fish/fish_history")),
        _ => return None,
    };
    Some(home_dir.join(file))
}

/// zsh history lines optionally start with `: <timestamp>:<duration>;<cmd>`.
/// Multi-line commands use `\` continuation. Keep it simple: take the
/// command after the first `;` if the line starts with `:`, otherwise
/// take the whole line.
fn parse_zsh_history(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix(':') {
            if let Some((_, cmd)) = rest.split_once(';') {
                out.push(cmd);
                continue;
            }
        }
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_zsh_history_with_timestamps() {
        let text = ": 1700000000:0;ls -la\n\n: 1700000010:1;echo a:b;echo c\nplain command\n";
        let lines = parse_zsh_history(text);
        assert_eq!(lines, vec!["ls -la", "echo a:b;echo c", "plain command"]);
    }

    #[test]
    fn read_history_from_returns_last_n_entries_and_handles_missing_files() {
        let dir =
            std::env::temp_dir().join(format!("haruspex-shell-ctx-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let bash_file = dir.join("bash_history");
        let zsh_file = dir.join("zsh_history");
        fs::write(&bash_file, "cmd1\n\ncmd2\ncmd3\ncmd4\n").unwrap();
        fs::write(
            &zsh_file,
            ": 1700000001:0;first\n: 1700000002:0;second\n: 1700000003:0;third\n",
        )
        .unwrap();

        assert_eq!(
            read_history_from(&bash_file, "bash", 2),
            vec!["cmd3", "cmd4"]
        );
        assert_eq!(
            read_history_from(&bash_file, "bash", 0),
            Vec::<String>::new()
        );
        assert_eq!(
            read_history_from(&zsh_file, "zsh", 2),
            vec!["second", "third"]
        );
        assert_eq!(
            read_history_from(&dir.join("does-not-exist"), "bash", 5),
            Vec::<String>::new()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_extracts_shell_basename_and_tolerates_missing_binary() {
        let ctx = SessionContext::capture("/nonexistent/path/to/mysh", None);
        assert!(!ctx.os.is_empty());
        assert!(!ctx.kernel.is_empty());
        assert_eq!(ctx.shell_path, "/nonexistent/path/to/mysh");
        assert_eq!(ctx.shell_name, "mysh");
        assert_eq!(ctx.shell_version, None);
    }
}
