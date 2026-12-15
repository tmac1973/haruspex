pub mod catalog;
pub mod context;
pub mod integration;
// `kind` is also used by code_tools (the one-shot run_command shell routing).
pub mod kind;
// `platform` and `wsl_distros` are also used by code_tools (WSL sessions).
pub mod platform;
pub mod pty;
pub mod remote_bridge;
pub mod secret_prompt;
pub mod session;
pub mod winps;
pub mod wsl;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use crate::sync_util::LockExt;

use serde::Serialize;

pub use catalog::wsl_distros;
pub use context::{read_recent_history, SessionContext};
pub use integration::CapturedRegion;
use session::Session;
pub use session::{ExitEvent, OutputEvent, SessionId, ShellEvent, ShellIo};

/// A terminal's output and exit as core events (`shellOutput`, `shellExit`),
/// which a browser follows over `/api/v1/events`: the sink a binary with no
/// window hands its terminals. Output is always heard, since a browser that
/// comes back picks the session up again.
pub fn core_io(events: haruspex_core::events::EventBus, resource_dir: Option<PathBuf>) -> ShellIo {
    use haruspex_core::events::CoreEvent;
    ShellIo {
        sink: std::sync::Arc::new(move |event| {
            let core_event = match event {
                ShellEvent::Output(evt) => CoreEvent::ShellOutput {
                    session_id: evt.session_id.to_string(),
                    base64: evt.base64,
                },
                ShellEvent::Exit(evt) => CoreEvent::ShellExit {
                    session_id: evt.session_id.to_string(),
                },
            };
            events.publish(core_event);
            true
        }),
        resource_dir,
    }
}

#[derive(Clone, Default)]
pub struct ShellManager {
    pub sessions: std::sync::Arc<Mutex<HashMap<SessionId, Session>>>,
    next_id: std::sync::Arc<AtomicU32>,
    /// Chat threads handed off across windows during shell-tab detach /
    /// re-attach, keyed by PTY session id. In-memory only (a detached chat
    /// survives the move but not an app restart) — see plan Phase 3.
    pub chat_stash: std::sync::Arc<Mutex<HashMap<SessionId, String>>>,
    /// Serialized terminal grid snapshot (xterm SerializeAddon output) handed
    /// off alongside the chat, so the adopting window repaints history cleanly
    /// rather than replaying the raw byte stream (which reflows badly at a
    /// different window width). Keyed by PTY session id; consumed once.
    pub scrollback_stash: std::sync::Arc<Mutex<HashMap<SessionId, String>>>,
}

/// What a terminal starts: the program and its first arguments, where, and
/// as whom.
pub struct SpawnSpec {
    pub program: String,
    pub base_args: Vec<String>,
    /// The WSL distro, for a WSL terminal.
    pub wsl_distro: Option<String>,
    pub cwd: String,
    /// Add the OSC 133 hooks, for a shell we know.
    pub integration: bool,
    pub memory_limit_percent: Option<u8>,
    /// Run it in the command sandbox, seeing only these folders.
    pub confine: Option<crate::command_sandbox::Confine>,
    pub owner: Option<String>,
}

impl ShellManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn write_input(&self, session_id: SessionId, data: &[u8]) -> Result<(), String> {
        self.with_session(session_id, |s| s.write(data))
    }

    /// The session's most recent command: the one still running if there is
    /// one, else the last to finish. `None` before anything has run.
    pub fn last_region(&self, session_id: SessionId) -> Result<Option<CapturedRegion>, String> {
        self.with_session(session_id, |s| {
            Ok(s.capture_recent_commands_with_pending(1, 0).pop())
        })
    }

    /// How many commands the session has finished since it started.
    pub fn completed_total(&self, session_id: SessionId) -> Result<u64, String> {
        self.with_session(session_id, |s| Ok(s.completed_command_total()))
    }

    fn alloc_id(&self) -> SessionId {
        self.next_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Allocate an id, resolve the spawn target, start a `Session`, register it,
    /// and return the spawn result. Shared by `shell_spawn` and `shell_restart`
    /// (which only differs by first dropping the old session) so the 9-arg
    /// `Session::spawn` call lives in one place. `cwd_override` is the Chat
    /// tab's working directory on the "Open in shell" path; None means $HOME.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_session(
        &self,
        io: ShellIo,
        cols: u16,
        rows: u16,
        shell_override: Option<String>,
        selection: Option<kind::ShellSelection>,
        cwd_override: Option<String>,
        memory_limit_percent: Option<u8>,
        // The server user whose terminal it is (see `Session::owner`).
        owner: Option<String>,
    ) -> Result<ShellSpawnResult, String> {
        let (program, mut base_args, wsl_distro) = resolve_spawn_target(selection, shell_override);
        // A WSL tab opened at a Linux folder (a Code session's): the distro
        // starts there; the host can't stat it, so its own cwd is the default.
        let linux_cwd = wsl_cwd(wsl_distro.as_deref(), cwd_override.as_deref());
        if let Some(dir) = linux_cwd {
            base_args.extend(["--cd".to_string(), dir.to_string()]);
        }
        let cwd = match linux_cwd {
            Some(_) => pty::resolve_cwd(),
            None => pty::resolve_cwd_with_override(cwd_override.as_deref()),
        };
        self.spawn_with(
            io,
            cols,
            rows,
            SpawnSpec {
                program,
                base_args,
                wsl_distro,
                cwd,
                integration: true,
                memory_limit_percent,
                confine: None,
                owner,
            },
        )
    }

    /// Start a terminal as `spec` says.
    pub fn spawn_with(
        &self,
        io: ShellIo,
        cols: u16,
        rows: u16,
        spec: SpawnSpec,
    ) -> Result<ShellSpawnResult, String> {
        let id = self.alloc_id();
        let integration_dir = spec
            .integration
            .then(|| integration_dir(io.resource_dir.as_deref()))
            .flatten();
        let mut session = Session::spawn(
            io,
            id,
            &spec.program,
            &spec.cwd,
            integration_dir.as_deref(),
            &spec.base_args,
            spec.wsl_distro.as_deref(),
            cols,
            rows,
            spec.memory_limit_percent
                .and_then(crate::command_scope::limit_bytes),
            spec.confine.as_ref(),
        )?;
        session.owner = spec.owner;
        let context = session.context.clone();
        self.sessions.lock_or_recover().insert(id, session);
        Ok(ShellSpawnResult {
            session_id: id,
            context,
        })
    }

    /// Whether the terminal `id` is there and is `owner`'s.
    pub fn owned_by(&self, id: SessionId, owner: Option<&str>) -> bool {
        self.sessions
            .lock_or_recover()
            .get(&id)
            .is_some_and(|s| s.owner.as_deref() == owner)
    }

    /// Run `f` against the session for `id` under the sessions lock. Shared
    /// by every read-only command; mutating commands (`shell_spawn`,
    /// `shell_kill`, `shell_restart`) keep their own locking path.
    pub fn with_session<T>(
        &self,
        id: SessionId,
        f: impl FnOnce(&Session) -> Result<T, String>,
    ) -> Result<T, String> {
        let sessions = self.sessions.lock_or_recover();
        let session = sessions
            .get(&id)
            .ok_or_else(|| "shell session not found".to_string())?;
        f(session)
    }

    /// Close every terminal of server user `owner`, when they are removed.
    /// Returns the ids closed, for the caller to end their Shell turns.
    pub fn close_owners(&self, owner: &str) -> Vec<SessionId> {
        let mut sessions = self.sessions.lock_or_recover();
        let ids: Vec<SessionId> = sessions
            .iter()
            .filter(|(_, s)| s.owner.as_deref() == Some(owner))
            .map(|(id, _)| *id)
            .collect();
        // Dropping a session kills it.
        for id in &ids {
            sessions.remove(id);
        }
        ids
    }

    pub fn shutdown_all(&self) {
        self.sessions.lock_or_recover().clear();
    }
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct ShellSpawnResult {
    pub session_id: SessionId,
    pub context: SessionContext,
}

/// The shell-integration scripts: the source tree in a debug build, else
/// under `resource_dir`.
pub fn integration_dir(resource_dir: Option<&std::path::Path>) -> Option<PathBuf> {
    // In dev the source tree is authoritative and always current. A staged
    // resource copy under target/ can be stale — e.g. it has the older
    // bash/zsh hooks but not a newly-added haruspex.ps1 — and would otherwise
    // shadow the source dir, so check the source FIRST in debug builds.
    #[cfg(debug_assertions)]
    {
        let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../resources")
            .join("shell-integration");
        // Without its `..`: a confined terminal's sandbox can't walk the
        // folders it hides.
        if let Ok(dev) = dev.canonicalize() {
            return Some(dev);
        }
    }
    let resource_dir = resource_dir?;
    let candidate = resource_dir.join("resources/shell-integration");
    if candidate.is_dir() {
        return Some(candidate);
    }
    // Tauri 2 sometimes flattens the resource layout; try the leaf name too.
    let candidate = resource_dir.join("shell-integration");
    if candidate.is_dir() {
        return Some(candidate);
    }
    // Fallback: the source tree path relative to the manifest dir (also covers
    // any release edge case where the bundled resources aren't found).
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../resources")
        .join("shell-integration");
    if dev.is_dir() {
        return Some(dev);
    }
    None
}

/// Resolve a spawn request to `(program, leading-args, wsl_distro)`. A
/// `selection` from the picker (Windows) wins; otherwise fall back to the legacy
/// `shell_override` string path (Linux/macOS), which takes no base args.
/// `wsl_distro` is `Some` only for a WSL selection, so context capture can probe
/// inside the distro.
pub fn resolve_spawn_target(
    selection: Option<kind::ShellSelection>,
    shell_override: Option<String>,
) -> (String, Vec<String>, Option<String>) {
    match selection {
        Some(sel) => {
            let distro = match &sel {
                kind::ShellSelection::Wsl { distro } => Some(distro.clone()),
                _ => None,
            };
            let spec = sel.to_spec();
            (spec.program, spec.args, distro)
        }
        None => (
            pty::resolve_shell_with_override(shell_override.as_deref()),
            Vec::new(),
            None,
        ),
    }
}

/// The Linux folder a WSL tab should start in: `cwd` when the tab runs in a
/// distro and `cwd` is a Linux path. None otherwise (a host folder, or none).
fn wsl_cwd<'a>(wsl_distro: Option<&str>, cwd: Option<&'a str>) -> Option<&'a str> {
    wsl_distro?;
    cwd.map(str::trim).filter(|c| c.starts_with('/'))
}

/// A terminal's memory ceiling and its count of processes killed for going
/// over it. The agent reads the count before and after a command it runs.
#[derive(Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ShellMemoryStatus {
    pub limit_mb: u32,
    #[ts(type = "number")]
    pub oom_kills: u64,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ShellContextResponse {
    pub context: SessionContext,
    pub current_cwd: Option<String>,
    /// Number of OSC 133 markers seen in the session ring so far.
    /// 0 means the shell-integration script almost certainly didn't
    /// load — the badge in the sidebar surfaces this to the user.
    #[ts(type = "number")]
    pub marker_count: usize,
    /// Number of complete B→C→D cycles available to the auto-attach.
    /// Distinct from marker_count because A+B pairs (prompt redraws
    /// without a following command) inflate marker_count but don't
    /// contribute to captures. When this is 0 but marker_count > 0,
    /// the integration is loaded but the user hasn't run anything
    /// yet in this session — the badge calls that out.
    #[ts(type = "number")]
    pub completed_commands: usize,
    /// Monotonic lifetime count of completed commands — never caps when the
    /// marker ring saturates. The Run auto-submit polls this to detect the
    /// command it launched finishing (marker_count can't, once saturated).
    #[ts(type = "number")]
    pub completed_total: u64,
    /// Monotonic lifetime count of ALL markers, for the same reason. A prompt
    /// redraw emits A+B and no D, so `completed_total` can't see it; the
    /// nested-shell hook check in run_command watches this instead.
    #[ts(type = "number")]
    pub marker_total: u64,
    /// Absolute end offset of the terminal output seen so far. Taken before a
    /// write and passed to `shell_output_since` to read what followed it.
    #[ts(type = "number")]
    pub output_total: u64,
}

#[cfg(test)]
mod tests {
    use super::wsl_cwd;

    #[test]
    fn a_terminal_with_no_window_reports_through_core_events() {
        use super::{core_io, ExitEvent, OutputEvent, ShellEvent};
        use haruspex_core::events::{CoreEvent, EventBus};
        let bus = EventBus::default();
        let mut rx = bus.subscribe();
        let io = core_io(bus.clone(), None);
        assert!((io.sink)(ShellEvent::Output(OutputEvent {
            session_id: 7,
            base64: "aGk=".into(),
        })));
        assert!((io.sink)(ShellEvent::Exit(ExitEvent { session_id: 7 })));
        match rx.try_recv().map(|e| e.event) {
            Some(CoreEvent::ShellOutput { session_id, base64 }) => {
                assert_eq!((session_id.as_str(), base64.as_str()), ("7", "aGk="));
            }
            other => panic!("expected the output, got {other:?}"),
        }
        assert!(matches!(
            rx.try_recv().map(|e| e.event),
            Some(CoreEvent::ShellExit { session_id }) if session_id == "7"
        ));
    }

    #[test]
    fn only_a_wsl_tab_starts_in_a_linux_folder() {
        assert_eq!(
            wsl_cwd(Some("Ubuntu"), Some("/home/tim/p")),
            Some("/home/tim/p")
        );
        assert_eq!(wsl_cwd(Some("Ubuntu"), Some(r"C:\Users\tim")), None);
        assert_eq!(wsl_cwd(Some("Ubuntu"), None), None);
        assert_eq!(wsl_cwd(None, Some("/home/tim/p")), None);
    }
}
