use std::io::Write;
use std::path::{Path, PathBuf};

use super::platform;

/// User-configured shell binary takes priority over $SHELL. Invalid
/// overrides (empty string, missing file) fall back to the default
/// detection so a bad setting doesn't break the Shell tab.
pub fn resolve_shell_with_override(override_path: Option<&str>) -> String {
    if let Some(path) = override_path {
        let trimmed = path.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_file() {
            return trimmed.to_string();
        }
    }
    // $SHELL is a Unix concept. On Windows it's usually unset, or inherited as
    // an MSYS path (e.g. /usr/bin/bash from Git Bash) that isn't a valid
    // Windows path — so skip it and go straight to the platform default.
    #[cfg(not(windows))]
    if let Ok(s) = std::env::var("SHELL") {
        if !s.is_empty() && Path::new(&s).is_file() {
            return s;
        }
    }
    // Platform default: /bin/bash on Linux, /bin/zsh on macOS, pwsh/powershell
    // on Windows.
    platform::default_shell()
}

/// Start directory for a new PTY, honouring a caller-supplied override.
///
/// Used by the Chat tab's "Open in shell" handoff so the shell starts where
/// the conversation's working directory points, rather than at $HOME — the
/// commands a chat answer suggests are usually relative to that directory.
/// An override that isn't an existing directory (deleted since it was set,
/// or on the other side of a WSL boundary) falls back to `resolve_cwd`, the
/// same as no override at all: a bad path must not break the Shell tab.
pub fn resolve_cwd_with_override(requested: Option<&str>) -> String {
    if let Some(path) = requested {
        let trimmed = path.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_dir() {
            return trimmed.to_string();
        }
    }
    resolve_cwd()
}

pub fn resolve_cwd() -> String {
    // Windows: the GUI app process has no useful $HOME (a Git-Bash-inherited
    // one is an MSYS path like /c/Users/tim that isn't a valid Windows path),
    // so use the user's profile directory.
    #[cfg(windows)]
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let s = profile.to_string_lossy().into_owned();
        if Path::new(&s).is_dir() {
            return s;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if Path::new(&home).is_dir() {
            return home;
        }
    }
    #[cfg(windows)]
    {
        "C:\\".to_string()
    }
    #[cfg(not(windows))]
    {
        "/".to_string()
    }
}

/// Sniff the shell binary's basename to pick the right integration script.
pub fn shell_name(shell_path: &str) -> &str {
    Path::new(shell_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
}

/// Result of preparing the spawn environment for OSC 133 integration.
pub struct SpawnPlan {
    /// Arguments to pass to the shell (e.g. `--rcfile <path>` for bash).
    pub args: Vec<String>,
    /// Environment variables to override (e.g. ZDOTDIR for zsh).
    pub env: Vec<(String, String)>,
    /// Temp directories to keep alive until the session ends. They
    /// hold the wrapper rcfile / zdotdir contents.
    pub tempdirs: Vec<PathBuf>,
}

impl SpawnPlan {
    pub fn passthrough() -> Self {
        Self {
            args: Vec::new(),
            env: Vec::new(),
            tempdirs: Vec::new(),
        }
    }
}

/// Build a SpawnPlan that injects our OSC 133 hook for the given shell.
/// integration_dir must contain `haruspex.bash` / `haruspex.zsh`.
/// On failure (e.g. unknown shell, write error) returns a passthrough plan.
///
/// Platform login behavior is layered on top of the shell-specific plan:
/// `platform::login_args()` adds the login flag where the platform needs it
/// (macOS, so `path_helper`/login rc files populate PATH), and
/// `platform::login_env()` seeds PATH for shells we *don't* launch login
/// (macOS bash). Both are no-ops on Linux, so Linux plans are unchanged.
pub fn plan_integration(shell_path: &str, integration_dir: &Path) -> SpawnPlan {
    plan_integration_in(shell_path, integration_dir, None)
}

/// As [`plan_integration`], for a shell whose home folder is `home` rather
/// than this process's (a confined terminal's). Only bash's plan reads it.
pub fn plan_integration_in(
    shell_path: &str,
    integration_dir: &Path,
    home: Option<&Path>,
) -> SpawnPlan {
    let name = shell_name(shell_path);
    let login = !platform::login_args(shell_path).is_empty();
    let mut plan = match name {
        "bash" => plan_bash(integration_dir, home).unwrap_or_else(SpawnPlan::passthrough),
        "zsh" => plan_zsh(integration_dir, login).unwrap_or_else(SpawnPlan::passthrough),
        // PowerShell (matched case-insensitively — the basename carries `.exe`).
        // WSL (`wsl.exe`) falls through to passthrough here; its in-distro hook
        // is injected separately in 17d.
        other
            if {
                let lc = other.to_ascii_lowercase();
                lc == "pwsh.exe" || lc == "powershell.exe"
            } =>
        {
            plan_powershell(integration_dir).unwrap_or_else(SpawnPlan::passthrough)
        }
        other if other.eq_ignore_ascii_case("wsl.exe") => {
            plan_wsl(integration_dir).unwrap_or_else(SpawnPlan::passthrough)
        }
        _ => SpawnPlan::passthrough(),
    };
    plan.args.extend(platform::login_args(shell_path));
    plan.env.extend(platform::login_env(shell_path));
    plan
}

/// PowerShell OSC 133 injection: launch with our `haruspex.ps1` dot-sourced
/// after the user's profile. No tempdir/env needed — the script is a static
/// bundled resource. Passthrough if it's missing.
fn plan_powershell(integration_dir: &Path) -> Option<SpawnPlan> {
    let script = integration_dir.join("haruspex.ps1");
    if !script.is_file() {
        return None;
    }
    Some(SpawnPlan {
        args: super::winps::powershell_args(&script),
        env: Vec::new(),
        tempdirs: Vec::new(),
    })
}

/// WSL OSC 133 injection: run `bash --rcfile <wrapper>` inside the distro. The
/// wrapper lives on the Windows fs (reached via /mnt) and sources the user's
/// ~/.bashrc then haruspex.bash — reusing the Linux hook unchanged. Returns the
/// args that follow `wsl.exe -d <distro>`; passthrough if the hook or path
/// translation is unavailable.
fn plan_wsl(integration_dir: &Path) -> Option<SpawnPlan> {
    let hook = integration_dir.join("haruspex.bash");
    if !hook.is_file() {
        return None;
    }
    let hook_wsl = super::wsl::win_to_wsl_path(&hook.to_string_lossy())?;
    let dir = tempdir_in_session()?;
    let wrapper = dir.join("haruspex-wslrc");
    let mut contents = String::new();
    // Source the user's bashrc first (resolved inside the distro), then our
    // hook. The hook lives on the Windows fs (via /mnt) and may have CRLF line
    // endings depending on the user's git checkout — bash can't source those
    // directly (`syntax error near $'{\r'`), so strip CR via process
    // substitution. The wrapper itself is written with LF below.
    contents.push_str("[ -f \"$HOME/.bashrc\" ] && . \"$HOME/.bashrc\"\n");
    contents.push_str(&format!(
        "source <(tr -d '\\r' < {})\n",
        shell_quote(&hook_wsl)
    ));
    write_file(&wrapper, &contents).ok()?;
    let wrapper_wsl = super::wsl::win_to_wsl_path(&wrapper.to_string_lossy())?;
    Some(SpawnPlan {
        args: vec![
            "--".to_string(),
            "bash".to_string(),
            "--rcfile".to_string(),
            wrapper_wsl,
        ],
        env: Vec::new(),
        tempdirs: vec![dir],
    })
}

fn plan_bash(integration_dir: &Path, home: Option<&Path>) -> Option<SpawnPlan> {
    let hook = integration_dir.join("haruspex.bash");
    if !hook.is_file() {
        return None;
    }
    let dir = tempdir_in_session()?;
    let rcfile = dir.join("haruspex-bashrc");
    let home = home
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()));
    let user_bashrc = home.join(".bashrc");
    let mut contents = String::new();
    // Source the user's bashrc first if it exists, then our hook.
    if user_bashrc.is_file() {
        contents.push_str(&format!(
            "[ -f {} ] && . {}\n",
            shell_quote(&user_bashrc.to_string_lossy()),
            shell_quote(&user_bashrc.to_string_lossy())
        ));
    }
    contents.push_str(&format!(". {}\n", shell_quote(&hook.to_string_lossy())));
    write_file(&rcfile, &contents).ok()?;
    Some(SpawnPlan {
        args: vec!["--rcfile".to_string(), rcfile.to_string_lossy().to_string()],
        env: Vec::new(),
        tempdirs: vec![dir],
    })
}

/// Prepare a zsh integration plan. We override ZDOTDIR to a temp dir whose
/// startup files stand in for the user's, then hand the user's own folder
/// back:
///
/// - `.zshenv` runs the user's `.zshenv` with their ZDOTDIR (it may move it,
///   as `ZDOTDIR=~/.config/zsh` does) and notes where it ended up;
/// - `.zprofile`, read only when `login` is true (macOS launches `zsh -l`),
///   runs the user's, so their PATH setup (nvm, pyenv, …) is there.
///   `/etc/zprofile` is read regardless of ZDOTDIR, so `path_helper` (and
///   `/opt/homebrew/bin`) is already on PATH by then;
/// - `.zshrc` puts the user's ZDOTDIR back, runs their `.zshrc` and then our
///   OSC 133 hook. zsh reads `.zlogin` after `.zshrc`, so a login shell gets
///   the user's own `.zlogin` from their folder.
///
/// With ZDOTDIR left on the temp dir, zsh skipped the user's `.zshenv`, and
/// anything that writes beside `${ZDOTDIR:-~}` (`p10k configure`, a
/// completion dump) wrote into the temp dir.
fn plan_zsh(integration_dir: &Path, login: bool) -> Option<SpawnPlan> {
    let hook = integration_dir.join("haruspex.zsh");
    if !hook.is_file() {
        return None;
    }
    let dir = tempdir_in_session()?;
    let user_zdotdir = std::env::var("ZDOTDIR").ok().filter(|s| !s.is_empty());
    let zdotdir = write_zsh_shims(&dir, &hook, user_zdotdir.as_deref(), login)?;
    Some(SpawnPlan {
        args: Vec::new(),
        env: vec![("ZDOTDIR".to_string(), zdotdir.to_string_lossy().to_string())],
        tempdirs: vec![dir],
    })
}

/// Write the stand-in startup files under `dir` (see `plan_zsh`) and return
/// the folder ZDOTDIR points at. `user_zdotdir` is the ZDOTDIR the app was
/// started with, if any.
fn write_zsh_shims(
    dir: &Path,
    hook: &Path,
    user_zdotdir: Option<&str>,
    login: bool,
) -> Option<PathBuf> {
    let zdotdir = dir.join("zdotdir");
    std::fs::create_dir_all(&zdotdir).ok()?;
    let ours = shell_quote(&zdotdir.to_string_lossy());
    let start = match user_zdotdir {
        Some(z) => format!("ZDOTDIR={}\n", shell_quote(z)),
        None => "unset ZDOTDIR\n".to_string(),
    };
    // The user's folder, and whether they set one: an unset ZDOTDIR is put
    // back unset, as zsh would have it.
    let note = "HARUSPEX_USER_ZDOTDIR=\"${ZDOTDIR:-$HOME}\"\n\
                HARUSPEX_USER_ZDOTDIR_SET=${ZDOTDIR+1}\n";
    let zshenv = format!(
        "{start}[ -f \"${{ZDOTDIR:-$HOME}}/.zshenv\" ] && . \"${{ZDOTDIR:-$HOME}}/.zshenv\"\n\
         {note}export ZDOTDIR={ours}\n"
    );
    write_file(&zdotdir.join(".zshenv"), &zshenv).ok()?;
    let give_back = "if [ -n \"$HARUSPEX_USER_ZDOTDIR_SET\" ]; then \
                     export ZDOTDIR=\"$HARUSPEX_USER_ZDOTDIR\"; else unset ZDOTDIR; fi\n";
    if login {
        let zprofile = format!(
            "{give_back}[ -f \"${{ZDOTDIR:-$HOME}}/.zprofile\" ] && . \"${{ZDOTDIR:-$HOME}}/.zprofile\"\n\
             {note}export ZDOTDIR={ours}\n"
        );
        write_file(&zdotdir.join(".zprofile"), &zprofile).ok()?;
    }
    let zshrc = format!(
        "{give_back}unset HARUSPEX_USER_ZDOTDIR HARUSPEX_USER_ZDOTDIR_SET\n\
         [ -f \"${{ZDOTDIR:-$HOME}}/.zshrc\" ] && . \"${{ZDOTDIR:-$HOME}}/.zshrc\"\n\
         . {}\n",
        shell_quote(&hook.to_string_lossy())
    );
    write_file(&zdotdir.join(".zshrc"), &zshrc).ok()?;
    Some(zdotdir)
}

fn tempdir_in_session() -> Option<PathBuf> {
    let base = std::env::temp_dir();
    for _ in 0..16 {
        let name = format!("haruspex-shell-{}", rand_suffix());
        let candidate = base.join(name);
        if std::fs::create_dir(&candidate).is_ok() {
            return Some(candidate);
        }
    }
    None
}

fn rand_suffix() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let now = crate::time_util::now_nanos();
    format!("{:x}-{:x}-{}", now, n, std::process::id())
}

fn write_file(path: &Path, contents: &str) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    f.write_all(contents.as_bytes())
}

/// Single-quote a path for safe interpolation into a shell sourcing line.
fn shell_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run zsh as the Shell tab starts it, from a fake home, and print what
    /// the startup files left behind. None when zsh isn't installed.
    fn zsh_session(home: &Path, user_zdotdir: Option<&str>, login: bool) -> Option<String> {
        let found = std::process::Command::new("zsh").arg("--version").output();
        if !found.map(|o| o.status.success()).unwrap_or(false) {
            return None;
        }
        let dir = home.join("plan");
        std::fs::create_dir_all(&dir).unwrap();
        let hook = dir.join("haruspex.zsh");
        std::fs::write(&hook, "HOOKED=1\n").unwrap();
        let zdotdir = write_zsh_shims(&dir, &hook, user_zdotdir, login).unwrap();
        let mut cmd = std::process::Command::new("zsh");
        if login {
            cmd.arg("-l");
        }
        let out = cmd
            .args([
                "-i",
                "-c",
                "print -r -- \"env=$FROM_ENV rc=$FROM_RC profile=$FROM_PROFILE \
                    login=$FROM_LOGIN hook=$HOOKED zdotdir=${ZDOTDIR-unset} \
                    left=${HARUSPEX_USER_ZDOTDIR-none}\"",
            ])
            .env_clear()
            .env("HOME", home)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("ZDOTDIR", &zdotdir)
            .output()
            .unwrap();
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    #[test]
    fn zsh_runs_the_users_zshenv_and_gets_its_zdotdir_back() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        std::fs::write(h.join(".zshenv"), "FROM_ENV=1\n").unwrap();
        std::fs::write(h.join(".zshrc"), "FROM_RC=1\n").unwrap();
        let Some(got) = zsh_session(h, None, false) else {
            return;
        };
        assert_eq!(
            got, "env=1 rc=1 profile= login= hook=1 zdotdir=unset left=none",
            "an unset ZDOTDIR is put back unset"
        );
    }

    #[test]
    fn zsh_follows_a_zdotdir_the_users_zshenv_moves() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let conf = h.join(".config/zsh");
        std::fs::create_dir_all(&conf).unwrap();
        std::fs::write(
            h.join(".zshenv"),
            format!("FROM_ENV=1\nZDOTDIR={}\n", conf.display()),
        )
        .unwrap();
        for (name, var) in [
            (".zshrc", "FROM_RC"),
            (".zprofile", "FROM_PROFILE"),
            (".zlogin", "FROM_LOGIN"),
        ] {
            std::fs::write(conf.join(name), format!("{var}=1\n")).unwrap();
        }
        let Some(got) = zsh_session(h, None, true) else {
            return;
        };
        assert_eq!(
            got,
            format!(
                "env=1 rc=1 profile=1 login=1 hook=1 zdotdir={} left=none",
                conf.display()
            )
        );
    }

    #[test]
    fn shell_quote_handles_apostrophes() {
        assert_eq!(shell_quote("plain"), "'plain'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("/home/tim"), "'/home/tim'");
    }

    #[test]
    fn shell_name_returns_basename() {
        assert_eq!(shell_name("/usr/bin/bash"), "bash");
        assert_eq!(shell_name("/bin/zsh"), "zsh");
        assert_eq!(shell_name("fish"), "fish");
    }

    #[test]
    fn cwd_override_accepts_a_real_directory() {
        let dir = std::env::temp_dir();
        let path = dir.to_string_lossy().into_owned();
        assert_eq!(resolve_cwd_with_override(Some(&path)), path);
        // Surrounding whitespace shouldn't defeat the directory check.
        let padded = format!("  {path}  ");
        assert_eq!(resolve_cwd_with_override(Some(&padded)), path);
    }

    #[test]
    fn cwd_override_falls_back_when_unusable() {
        // None, blank, a path that doesn't exist, and a path that exists but
        // is a file all fall back to the default rather than failing the spawn.
        let default = resolve_cwd();
        assert_eq!(resolve_cwd_with_override(None), default);
        assert_eq!(resolve_cwd_with_override(Some("   ")), default);
        assert_eq!(
            resolve_cwd_with_override(Some("/nonexistent/haruspex/handoff")),
            default
        );
        let dir = crate::test_util::temp_dir("cwd_override");
        let file = dir.join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            resolve_cwd_with_override(Some(&file.to_string_lossy())),
            default
        );
    }
}
