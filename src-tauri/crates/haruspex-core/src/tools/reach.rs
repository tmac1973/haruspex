//! Where a turn's commands run: as the app's own account, or held to a
//! server user's folders. The agent loop sets it around each tool call
//! (`agent::iteration`), so `run_command` and a sub-agent's turn read it
//! from the call they run in.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::tools::registry::{
    BackgroundStarted, CommandHost, CommandOutcome, CommandSandbox, SandboxProbe,
};

/// Where a turn's commands (`run_command`) run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CommandReach {
    /// As the app's own account: the desktop, a server with no users, an
    /// admin.
    #[default]
    Own,
    /// In the command sandbox, writing only in these folders (a server user
    /// who isn't an admin, `crate::workspaces`). A command whose folder is
    /// outside them doesn't run.
    Confined(Arc<Vec<PathBuf>>),
    /// None at all: a server user with no shell (Settings → Users → Shell),
    /// or any user who isn't an admin while remote shell access is off.
    Denied,
}

/// The tools that run something outside the Python sandbox: a command, a
/// terminal's keys, and a package's install (its build scripts run on the
/// host). A turn whose commands are [`CommandReach::Denied`] doesn't get
/// them.
pub const COMMAND_TOOLS: &[&str] = &[
    "run_command",
    "shell_input",
    "shell_interrupt",
    "install_package",
];

/// [`COMMAND_TOOLS`], as a turn's denied tools take them.
pub fn command_tools() -> impl Iterator<Item = String> {
    COMMAND_TOOLS.iter().map(|t| t.to_string())
}

tokio::task_local! {
    static REACH: CommandReach;
}

/// Run `fut` with `reach` as its commands' reach.
pub async fn with_reach<F: std::future::Future>(reach: CommandReach, fut: F) -> F::Output {
    REACH.scope(reach, fut).await
}

/// A turn that runs no command.
pub fn denied_policy() -> (HashSet<String>, CommandReach) {
    (command_tools().collect(), CommandReach::Denied)
}

/// A confined turn: `run_command` in `folders`; the terminal's own tools
/// too when `terminal` (a sandboxed user's Shell agent, whose terminal is
/// confined the same way).
pub fn confined_policy(
    folders: Vec<std::path::PathBuf>,
    terminal: bool,
) -> (HashSet<String>, CommandReach) {
    let mut denied: HashSet<String> = std::iter::once("install_package".to_string()).collect();
    if !terminal {
        denied.extend(["shell_input", "shell_interrupt"].map(String::from));
    }
    (denied, CommandReach::Confined(Arc::new(folders)))
}

/// The reach of the tool call running now; the app's own account outside a
/// model turn's tool call (a job's own steps).
pub fn current() -> CommandReach {
    REACH.try_with(Clone::clone).unwrap_or_default()
}

/// `host` as a turn or job with `reach` may use it. The app's own reach gets
/// it as it is. A confined one gets a host that runs every command in its
/// folders, however it is asked (`run`, `run_sandboxed`, in the background);
/// a denied one, or a confined one on a computer with no host, gets one that
/// runs nothing, so no caller falls back to running a command itself.
pub fn host_for(
    reach: &CommandReach,
    host: Option<Arc<dyn CommandHost>>,
) -> Option<Arc<dyn CommandHost>> {
    match (reach, host) {
        (CommandReach::Own, host) => host,
        (CommandReach::Confined(folders), Some(inner)) => Some(Arc::new(ConfinedHost {
            inner,
            folders: folders.clone(),
        })),
        (CommandReach::Confined(_), None) => Some(Arc::new(NoCommands(CANT_CONFINE))),
        (CommandReach::Denied, _) => Some(Arc::new(NoCommands(DENIED))),
    }
}

const DENIED: &str = "your account runs no commands on this server: an admin can give you a shell in Settings → Users";
const CANT_CONFINE: &str = "this computer can't hold a command to your folders";

/// A host whose every command runs in the command sandbox, held to
/// `folders` (`CommandHost::run_confined`). A run that asks for the network
/// sandbox gets no network either.
struct ConfinedHost {
    inner: Arc<dyn CommandHost>,
    folders: Arc<Vec<PathBuf>>,
}

impl ConfinedHost {
    /// `cwd`, if it is one of the folders or inside one.
    fn check(&self, cwd: &Path) -> Result<(), String> {
        let canon = std::fs::canonicalize(cwd).map_err(|e| format!("{}: {e}", cwd.display()))?;
        if crate::tools::native::fs::inside_folders(&canon, &self.folders) {
            Ok(())
        } else {
            Err(format!("{} is outside your folders", cwd.display()))
        }
    }
}

#[async_trait]
impl CommandHost for ConfinedHost {
    fn protected_targets(&self) -> crate::tools::native::boundary::ProtectedTargets {
        self.inner.protected_targets()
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

    async fn sandbox_probe(&self) -> SandboxProbe {
        self.inner.sandbox_probe().await
    }

    async fn start_background(
        &self,
        command: &str,
        cwd: &Path,
        owner: &str,
        watch: bool,
    ) -> Result<BackgroundStarted, String> {
        self.check(cwd)?;
        self.inner
            .start_background_confined(command, cwd, owner, watch, &self.folders)
            .await
    }

    async fn stop_background(&self, ids: &[String]) {
        self.inner.stop_background(ids).await;
    }

    async fn run_confined(
        &self,
        command: &str,
        cwd: &Path,
        folders: &[PathBuf],
        network: bool,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        // Never wider than this host's own folders.
        if folders.iter().any(|f| !self.folders.contains(f)) {
            return Err(CANT_CONFINE.into());
        }
        self.check(cwd)?;
        self.inner
            .run_confined(command, cwd, folders, network, timeout_secs, cancel)
            .await
    }

    async fn start_background_confined(
        &self,
        command: &str,
        cwd: &Path,
        owner: &str,
        watch: bool,
        _folders: &[PathBuf],
    ) -> Result<BackgroundStarted, String> {
        self.start_background(command, cwd, owner, watch).await
    }

    async fn run_sandboxed(
        &self,
        command: &str,
        cwd: &Path,
        timeout_secs: u64,
        sandbox: Option<CommandSandbox>,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        self.check(cwd)?;
        self.inner
            .run_confined(
                command,
                cwd,
                &self.folders,
                sandbox.is_none(),
                timeout_secs,
                cancel,
            )
            .await
    }
}

/// A host that runs nothing, saying why.
struct NoCommands(&'static str);

#[async_trait]
impl CommandHost for NoCommands {
    fn protected_targets(&self) -> crate::tools::native::boundary::ProtectedTargets {
        Default::default()
    }

    async fn run(
        &self,
        _command: &str,
        _cwd: &Path,
        _timeout_secs: u64,
        _cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        Err(self.0.into())
    }

    async fn sandbox_probe(&self) -> SandboxProbe {
        SandboxProbe {
            available: false,
            reason: Some(self.0.into()),
        }
    }

    async fn start_background(
        &self,
        _command: &str,
        _cwd: &Path,
        _owner: &str,
        _watch: bool,
    ) -> Result<BackgroundStarted, String> {
        Err(self.0.into())
    }

    async fn run_confined(
        &self,
        _command: &str,
        _cwd: &Path,
        _folders: &[PathBuf],
        _network: bool,
        _timeout_secs: u64,
        _cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        Err(self.0.into())
    }

    async fn start_background_confined(
        &self,
        _command: &str,
        _cwd: &Path,
        _owner: &str,
        _watch: bool,
        _folders: &[PathBuf],
    ) -> Result<BackgroundStarted, String> {
        Err(self.0.into())
    }

    async fn run_sandboxed(
        &self,
        _command: &str,
        _cwd: &Path,
        _timeout_secs: u64,
        _sandbox: Option<CommandSandbox>,
        _cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        Err(self.0.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A host that records how it was asked to run each command.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    fn outcome() -> CommandOutcome {
        CommandOutcome {
            stdout: String::new(),
            stderr: String::new(),
            exit_code: Some(0),
            killed: false,
            duration_ms: 0,
            out_of_memory: false,
            stopped_background: false,
        }
    }

    impl Recorder {
        fn note(&self, line: String) {
            self.0.lock().unwrap().push(line);
        }
    }

    #[async_trait]
    impl CommandHost for Recorder {
        fn protected_targets(&self) -> crate::tools::native::boundary::ProtectedTargets {
            Default::default()
        }
        async fn run(
            &self,
            command: &str,
            _: &Path,
            _: u64,
            _: CancellationToken,
        ) -> Result<CommandOutcome, String> {
            self.note(format!("own {command}"));
            Ok(outcome())
        }
        async fn run_confined(
            &self,
            command: &str,
            _: &Path,
            folders: &[PathBuf],
            network: bool,
            _: u64,
            _: CancellationToken,
        ) -> Result<CommandOutcome, String> {
            self.note(format!(
                "confined {command} folders={} network={network}",
                folders.len()
            ));
            Ok(outcome())
        }
        async fn start_background_confined(
            &self,
            command: &str,
            _: &Path,
            _: &str,
            _: bool,
            _: &[PathBuf],
        ) -> Result<BackgroundStarted, String> {
            self.note(format!("background confined {command}"));
            Ok(BackgroundStarted {
                id: "b".into(),
                process: None,
                watched: false,
            })
        }
        async fn stop_background(&self, ids: &[String]) {
            self.note(format!("stop {}", ids.join(",")));
        }
    }

    /// However a confined run's host is asked to run a command, it runs
    /// held to the run's folders, without the network when the network
    /// sandbox was asked for, and never in a folder outside them. A run
    /// with no commands runs none, with a host or without one.
    #[tokio::test]
    async fn a_confined_runs_commands_stay_in_its_folders() {
        let dir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(base.join("bob/proj")).unwrap();
        std::fs::create_dir_all(base.join("ann")).unwrap();
        let recorder = Arc::new(Recorder::default());
        let inner: Arc<dyn CommandHost> = recorder.clone();
        let reach = CommandReach::Confined(Arc::new(vec![base.join("bob")]));
        let host = host_for(&reach, Some(inner.clone())).unwrap();
        let proj = base.join("bob/proj");
        let cancel = CancellationToken::new;
        host.run("a", &proj, 5, cancel()).await.unwrap();
        host.run_sandboxed("b", &proj, 5, Some(CommandSandbox::NoNetwork), cancel())
            .await
            .unwrap();
        host.start_background("c", &proj, "o", false).await.unwrap();
        host.stop_background(&["b".into()]).await;
        assert!(host.run("d", &base.join("ann"), 5, cancel()).await.is_err());
        assert!(host
            .run_confined("e", &proj, std::slice::from_ref(&base), true, 5, cancel())
            .await
            .is_err());
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [
                "confined a folders=1 network=true",
                "confined b folders=1 network=false",
                "background confined c",
                "stop b",
            ]
        );

        let own = host_for(&CommandReach::Own, Some(inner.clone())).unwrap();
        own.run("f", &proj, 5, cancel()).await.unwrap();
        assert_eq!(recorder.0.lock().unwrap().last().unwrap(), "own f");

        for (reach, host) in [
            (CommandReach::Denied, Some(inner)),
            (CommandReach::Denied, None),
            (reach, None),
        ] {
            let host = host_for(&reach, host).expect("never none: no caller runs it itself");
            assert!(host.run("g", &proj, 5, cancel()).await.is_err());
            assert!(host
                .run_sandboxed("g", &proj, 5, None, cancel())
                .await
                .is_err());
            assert!(host.start_background("g", &proj, "o", false).await.is_err());
            assert!(!host.sandbox_probe().await.available);
        }
        assert_eq!(recorder.0.lock().unwrap().len(), 5);
    }
}
