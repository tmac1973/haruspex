//! `run_command` outside a terminal: Haruspex's own boundary, and the runner
//! the coding tools have always used (a fresh shell, a memory ceiling, and a
//! kill that takes the whole process tree). The desktop app and the server
//! each build one with their own folders.

use std::path::Path;

use async_trait::async_trait;
use haruspex_core::db::InstanceDb;
use haruspex_core::inference::CancellationToken;
use haruspex_core::settings::{get_section_value, section_for_app_key};
use haruspex_core::tools::native::boundary::{ProtectedPath, ProtectedPort, ProtectedTargets};
use haruspex_core::tools::{
    BackgroundStarted, CommandHost, CommandOutcome, CommandSandbox, SandboxProbe,
};
use serde_json::Value;

use crate::command_run::background::{BgWatch, CodeBgManager};
use crate::command_run::{self as code_tools, OwnDir};
use crate::shell::kind::ShellSelection;

/// The share of memory a command may use when Settings has never said.
const DEFAULT_MEMORY_LIMIT_PERCENT: u8 = 50;

/// Sends a watched background command to whoever follows its session (the
/// app's window, or the server's `command_watch::BgWatcher`); false when
/// nothing will.
pub type WatchSink = std::sync::Arc<dyn Fn(BgWatch) -> bool + Send + Sync>;

pub struct OsCommandHost {
    db: InstanceDb,
    bg: CodeBgManager,
    /// The binary's own folders, which an unattended command may not name.
    own: Vec<OwnDir>,
    home: Option<std::path::PathBuf>,
    watch: WatchSink,
}

impl OsCommandHost {
    /// `own` lists the binary's folders; `watch` passes on a background
    /// command a turn asked to watch.
    pub fn new(
        db: InstanceDb,
        bg: CodeBgManager,
        own: Vec<OwnDir>,
        home: Option<std::path::PathBuf>,
        watch: WatchSink,
    ) -> Self {
        Self {
            db,
            bg,
            own,
            home,
            watch,
        }
    }

    fn setting(&self, key: &str) -> Option<Value> {
        get_section_value(&self.db, section_for_app_key(key))
            .ok()
            .flatten()
            .and_then(|section| section.get(key).cloned())
    }

    /// Settings → Shell → Memory limit, as a share of RAM.
    fn memory_limit_percent(&self) -> u8 {
        self.setting("commandMemoryLimitPercent")
            .and_then(|v| v.as_u64())
            .and_then(|percent| u8::try_from(percent).ok())
            .unwrap_or(DEFAULT_MEMORY_LIMIT_PERCENT)
    }

    /// The ports of the ComfyUI servers Settings → Image generation names
    /// that run on this computer: the user's, but Haruspex's to guard.
    fn local_image_backend_ports(&self) -> Vec<code_tools::ProtectedPort> {
        let models = self.setting("imageModels");
        let mut ports: Vec<u16> = models
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|model| model.get("backend").and_then(Value::as_str) == Some("comfyui"))
            .filter(|model| model.get("enabled").and_then(Value::as_bool) != Some(false))
            .filter_map(|model| model.get("url").and_then(Value::as_str))
            .filter_map(local_port)
            .collect();
        ports.sort_unstable();
        ports.dedup();
        ports
            .into_iter()
            .map(|port| code_tools::ProtectedPort {
                port,
                label: "image backend".into(),
            })
            .collect()
    }
}

/// The PowerShell a command in `cwd` runs in: on Windows, the one
/// `run_command_capture` picks for a host folder, which falls back to
/// `powershell.exe` (5.1) when it finds none. None off Windows, and for a
/// WSL session's folder, whose commands run in its distro's bash.
fn powershell_for(cwd: &Path) -> Option<haruspex_core::prompts::powershell::PowerShell> {
    use haruspex_core::prompts::powershell::PowerShell;
    if !cfg!(windows) || crate::wsl_path::parse_wsl_unc(&cwd.to_string_lossy()).is_some() {
        return None;
    }
    Some(match crate::shell::catalog::agent_powershell() {
        Some(ps) if ps.pwsh => PowerShell::V7,
        _ => PowerShell::V5,
    })
}

/// The port of `url` when it names this computer. `0.0.0.0` is how a server
/// bound to every interface is often written.
fn local_port(url: &str) -> Option<u16> {
    let url = url::Url::parse(url.trim()).ok()?;
    let local = match url.host()? {
        url::Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(ip) => ip.is_loopback() || ip.is_unspecified(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    };
    local.then(|| url.port_or_known_default()).flatten()
}

/// The folders of `own` a server user's command doesn't see: all but the
/// install directory. That one holds the released program and no one's data,
/// the sandbox makes it read-only, and the container image's `node` and `npm`
/// run from it. A sandboxed terminal sees it too.
fn hidden_from_users(own: &[OwnDir]) -> Vec<std::path::PathBuf> {
    own.iter()
        .filter(|d| !d.only_if_ours)
        .filter_map(|d| d.path.clone())
        .collect()
}

impl OsCommandHost {
    /// What a server user's command may reach: their folders and the
    /// worktrees beside them; never the app's data or its account's home.
    fn confine(
        &self,
        folders: &[std::path::PathBuf],
        network: bool,
    ) -> crate::command_sandbox::Confine {
        crate::command_sandbox::Confine {
            writable: crate::command_sandbox::with_worktrees(folders),
            readable: Vec::new(),
            hidden: hidden_from_users(&self.own),
            home: self.home.clone(),
            no_network: !network,
            keep_env: Vec::new(),
        }
    }

    /// A command's capture to its end, or its cancel's.
    async fn finish(
        &self,
        capture: impl std::future::Future<Output = Result<crate::command_run::RunCommandResult, String>>,
        command_id: String,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        tokio::pin!(capture);
        let result = tokio::select! {
            result = &mut capture => result,
            _ = cancel.cancelled() => {
                // Kills the process tree; the capture then ends with what it had.
                if let Err(e) = code_tools::run_command_cancel(command_id).await {
                    log::warn!("[run_command] cancel failed: {e}");
                }
                capture.await
            }
        }?;
        Ok(CommandOutcome {
            stdout: result.stdout,
            stderr: result.stderr,
            exit_code: result.exit_code,
            killed: result.killed,
            duration_ms: result.duration_ms,
            out_of_memory: result.out_of_memory,
            stopped_background: result.stopped_background,
        })
    }

    /// A background command, confined when `confine` is given.
    async fn start_background_in(
        &self,
        command: &str,
        cwd: &Path,
        owner: &str,
        watch: bool,
        confine: Option<crate::command_sandbox::Confine>,
    ) -> Result<BackgroundStarted, String> {
        let (cwd, wsl_distro) = match crate::wsl_path::parse_wsl_unc(&cwd.to_string_lossy()) {
            Some((distro, linux)) => (linux, Some(distro)),
            None => (cwd.to_string_lossy().into_owned(), None),
        };
        let in_wsl = wsl_distro.is_some();
        let memory_limit = self.memory_limit_percent();
        let log_cap = code_tools::background::log_cap_bytes(
            self.setting("codeBgLogCapMb")
                .and_then(|v| v.as_u64())
                .and_then(|mb| u32::try_from(mb).ok()),
        );
        let manager = &self.bg;
        let (owner, command) = (owner.to_string(), command.to_string());
        let started = match (confine, log_cap) {
            (Some(confine), cap) => {
                if in_wsl {
                    return Err("A command held to your folders can't run in WSL.".into());
                }
                manager
                    .start_confined(
                        owner.clone(),
                        cwd,
                        command.clone(),
                        Some(memory_limit),
                        cap,
                        confine,
                    )
                    .await
            }
            (None, Some(cap)) => {
                manager
                    .start_with_log_cap(
                        owner.clone(),
                        cwd,
                        wsl_distro,
                        command.clone(),
                        Some(memory_limit),
                        cap,
                    )
                    .await
            }
            (None, None) => {
                manager
                    .start(
                        owner.clone(),
                        cwd,
                        wsl_distro,
                        command.clone(),
                        Some(memory_limit),
                    )
                    .await
            }
        }?;
        // Whoever follows the session (the app's window, or the server's
        // `command_watch`) sends the turn a watch promises. This runs in the
        // turn's tool call, so the turn's user and policy are at hand.
        use haruspex_core::agent::iteration as call;
        let watched = watch
            && (self.watch)(BgWatch {
                owner,
                process_id: started.id.clone(),
                command,
                log_path: started.log_path.clone(),
                started_at_ms: haruspex_core::time_util::now_ms_u64(),
                user: call::current_turn_user(),
                denied_tools: call::current_denied_tools(),
                reach: call::current_command_reach(),
            });
        Ok(BackgroundStarted {
            // A WSL command's pid is the Windows relay, which `kill` in Linux
            // can't reach.
            process: (!in_wsl).then(|| format!("PID {}", started.pid)),
            id: started.id,
            watched,
        })
    }
}

#[async_trait]
impl CommandHost for OsCommandHost {
    fn protected_targets(&self) -> ProtectedTargets {
        let own = code_tools::protected_targets(
            self.own.clone(),
            self.home.clone(),
            self.local_image_backend_ports(),
        );
        ProtectedTargets {
            home: own.home,
            paths: own
                .paths
                .into_iter()
                .map(|p| ProtectedPath {
                    path: p.path,
                    label: p.label,
                })
                .collect(),
            ports: own
                .ports
                .into_iter()
                .map(|p| ProtectedPort {
                    port: p.port,
                    label: p.label,
                })
                .collect(),
            scratch_root: crate::fs_tools::scratch::root()
                .map(|root| root.to_string_lossy().into_owned()),
        }
    }

    async fn run(
        &self,
        command: &str,
        cwd: &Path,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        self.run_sandboxed(command, cwd, timeout_secs, None, cancel)
            .await
    }

    fn powershell(&self, cwd: &Path) -> Option<haruspex_core::prompts::powershell::PowerShell> {
        powershell_for(cwd)
    }

    async fn start_background(
        &self,
        command: &str,
        cwd: &Path,
        owner: &str,
        watch: bool,
    ) -> Result<BackgroundStarted, String> {
        self.start_background_in(command, cwd, owner, watch, None)
            .await
    }

    async fn start_background_confined(
        &self,
        command: &str,
        cwd: &Path,
        owner: &str,
        watch: bool,
        folders: &[std::path::PathBuf],
    ) -> Result<BackgroundStarted, String> {
        let confine = self.confine(folders, true);
        self.start_background_in(command, cwd, owner, watch, Some(confine))
            .await
    }

    async fn stop_background(&self, ids: &[String]) {
        self.bg.stop_all_of(ids).await;
    }

    async fn run_confined(
        &self,
        command: &str,
        cwd: &Path,
        folders: &[std::path::PathBuf],
        network: bool,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        let command_id = uuid::Uuid::new_v4().to_string();
        let capture = crate::command_run::run_command_capture_confined(
            command.to_string(),
            cwd.to_string_lossy().into_owned(),
            Some(timeout_secs),
            command_id.clone(),
            Some(self.memory_limit_percent()),
            self.confine(folders, network),
        );
        self.finish(capture, command_id, cancel).await
    }

    async fn sandbox_probe(&self) -> SandboxProbe {
        let probe = crate::command_sandbox::command_sandbox_probe().await;
        SandboxProbe {
            available: probe.available,
            reason: probe.reason,
        }
    }

    async fn run_sandboxed(
        &self,
        command: &str,
        cwd: &Path,
        timeout_secs: u64,
        sandbox: Option<CommandSandbox>,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        let sandbox = sandbox.map(|kind| match kind {
            CommandSandbox::NoNetwork => crate::command_sandbox::CommandSandbox::NoNetwork,
        });
        let command_id = uuid::Uuid::new_v4().to_string();
        let memory_limit = self.memory_limit_percent();
        // A WSL session's folder comes as its distro's share: the command
        // runs in the distro, in the Linux folder.
        let (cwd, shell) = match crate::wsl_path::parse_wsl_unc(&cwd.to_string_lossy()) {
            Some((distro, linux)) => (linux, Some(ShellSelection::Wsl { distro })),
            None => (cwd.to_string_lossy().into_owned(), None),
        };
        let capture = code_tools::run_command_capture(
            command.to_string(),
            cwd,
            Some(timeout_secs),
            command_id.clone(),
            shell,
            Some(memory_limit),
            sandbox,
        );
        self.finish(capture, command_id, cancel).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wsl_folder_or_a_unix_one_runs_no_powershell() {
        let share = Path::new(r"\\wsl.localhost\Ubuntu\home\tim\proj");
        assert_eq!(powershell_for(share), None);
        let host = std::env::temp_dir();
        assert_eq!(powershell_for(&host).is_some(), cfg!(windows));
    }

    #[test]
    fn a_users_command_sees_the_program_but_not_its_data() {
        let dir = |path: &str, label, only_if_ours| OwnDir {
            path: Some(path.into()),
            label,
            only_if_ours,
        };
        let own = [
            dir("/var/lib/haruspex-server", "data directory", false),
            dir("/var/cache/haruspex", "cache directory", false),
            dir("/opt/haruspex-server", "install directory", true),
        ];
        assert_eq!(
            hidden_from_users(&own),
            [
                Path::new("/var/lib/haruspex-server"),
                Path::new("/var/cache/haruspex")
            ]
        );
    }

    /// Only what was named is stopped, with everything it started.
    #[cfg(unix)]
    #[tokio::test]
    async fn stopping_background_commands_ends_what_they_started() {
        let dir = tempfile::tempdir().unwrap();
        let bg = CodeBgManager::new(dir.path().join("logs"), None);
        let host = OsCommandHost::new(
            InstanceDb::open_in_memory(),
            bg.clone(),
            Vec::new(),
            None,
            std::sync::Arc::new(|_| false),
        );
        let start = |command: &'static str| {
            let host = &host;
            let cwd = dir.path();
            async move {
                let started = host.start_background(command, cwd, "job-1-run-1", false);
                started.await.unwrap().id
            }
        };
        let server = start("sleep 60 & echo $! > child; wait").await;
        let other = start("sleep 60").await;
        let child = dir.path().join("child");
        let mut pid = None;
        for _ in 0..100 {
            pid = std::fs::read_to_string(&child)
                .ok()
                .and_then(|text| text.trim().parse::<i32>().ok());
            if pid.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let pid = pid.expect("the server started its child");
        // SAFETY: signal 0 only asks whether the process is there.
        let alive = || unsafe { libc::kill(pid, 0) == 0 };
        assert!(alive());

        host.stop_background(&[server, "bg-gone".into()]).await;
        for _ in 0..100 {
            if !alive() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(!alive(), "its child is still running");
        let left: Vec<String> = bg.status(None).into_iter().map(|p| p.id).collect();
        assert_eq!(left, [other]);
        bg.stop_all().await;
    }

    #[test]
    fn only_a_server_on_this_computer_has_a_port_to_guard() {
        assert_eq!(local_port("http://127.0.0.1:8188"), Some(8188));
        assert_eq!(local_port(" http://localhost:8188/ "), Some(8188));
        assert_eq!(local_port("http://0.0.0.0:9000"), Some(9000));
        assert_eq!(local_port("http://[::1]:8188"), Some(8188));
        assert_eq!(local_port("https://localhost"), Some(443));
        assert_eq!(local_port("http://asmodean:8188"), None);
        assert_eq!(local_port("http://192.168.1.20:8188"), None);
        assert_eq!(local_port("not a url"), None);
    }
}
