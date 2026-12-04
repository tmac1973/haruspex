pub(crate) mod catalog;
mod context;
mod integration;
// `kind` is also used by code_tools (the one-shot run_command shell routing).
pub(crate) mod kind;
// `platform` and `wsl_distros` are also used by code_tools (WSL sessions).
pub(crate) mod platform;
mod pty;
pub(crate) mod remote_bridge;
mod session;
mod winps;
mod wsl;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use crate::sync_util::LockExt;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

pub(crate) use catalog::wsl_distros;
use context::{read_recent_history, SessionContext};
pub use integration::CapturedRegion;
use session::Session;
pub use session::SessionId;

#[derive(Clone, Default)]
pub struct ShellManager {
    sessions: std::sync::Arc<Mutex<HashMap<SessionId, Session>>>,
    next_id: std::sync::Arc<AtomicU32>,
    /// Chat threads handed off across windows during shell-tab detach /
    /// re-attach, keyed by PTY session id. In-memory only (a detached chat
    /// survives the move but not an app restart) — see plan Phase 3.
    chat_stash: std::sync::Arc<Mutex<HashMap<SessionId, String>>>,
    /// Serialized terminal grid snapshot (xterm SerializeAddon output) handed
    /// off alongside the chat, so the adopting window repaints history cleanly
    /// rather than replaying the raw byte stream (which reflows badly at a
    /// different window width). Keyed by PTY session id; consumed once.
    scrollback_stash: std::sync::Arc<Mutex<HashMap<SessionId, String>>>,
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
    fn spawn_session(
        &self,
        app: AppHandle,
        cols: u16,
        rows: u16,
        shell_override: Option<String>,
        selection: Option<kind::ShellSelection>,
        cwd_override: Option<String>,
        memory_limit_percent: Option<u8>,
    ) -> Result<ShellSpawnResult, String> {
        let id = self.alloc_id();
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
        let integration_dir = integration_dir(&app);
        let session = Session::spawn(
            app,
            id,
            &program,
            &cwd,
            integration_dir.as_deref(),
            &base_args,
            wsl_distro.as_deref(),
            cols,
            rows,
            memory_limit_percent.and_then(crate::command_scope::limit_bytes),
        )?;
        let context = session.context.clone();
        self.sessions.lock_or_recover().insert(id, session);
        Ok(ShellSpawnResult {
            session_id: id,
            context,
        })
    }

    /// Run `f` against the session for `id` under the sessions lock. Shared
    /// by every read-only command; mutating commands (`shell_spawn`,
    /// `shell_kill`, `shell_restart`) keep their own locking path.
    fn with_session<T>(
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

fn integration_dir(app: &AppHandle) -> Option<PathBuf> {
    // In dev the source tree is authoritative and always current. A staged
    // resource copy under target/ can be stale — e.g. it has the older
    // bash/zsh hooks but not a newly-added haruspex.ps1 — and would otherwise
    // shadow the source dir, so check the source FIRST in debug builds.
    #[cfg(debug_assertions)]
    {
        let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("shell-integration");
        if dev.is_dir() {
            return Some(dev);
        }
    }
    let resource_dir = app.path().resource_dir().ok()?;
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
        .join("resources")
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
fn resolve_spawn_target(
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

// Over clippy's limit for the same reason as `shell_restart` below.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn shell_spawn(
    app: AppHandle,
    state: State<'_, ShellManager>,
    cols: u16,
    rows: u16,
    shell_override: Option<String>,
    selection: Option<kind::ShellSelection>,
    cwd: Option<String>,
    // Settings → Shell's memory limit, as a share of RAM; None or 0 for none.
    memory_limit_percent: Option<u8>,
) -> Result<ShellSpawnResult, String> {
    state.spawn_session(
        app,
        cols,
        rows,
        shell_override,
        selection,
        cwd,
        memory_limit_percent,
    )
}

#[tauri::command]
pub fn shell_write(
    state: State<'_, ShellManager>,
    session_id: SessionId,
    data: String,
) -> Result<(), String> {
    state.with_session(session_id, |session| session.write(data.as_bytes()))
}

/// Called by the frontend once it has attached its `shell://output`
/// listener and the xterm reply path. Flushes output buffered during the
/// spawn→attach gap so startup terminal queries (e.g. fish's Primary
/// Device Attributes probe) reach xterm and get answered.
#[tauri::command]
pub fn shell_mark_ready(
    app: AppHandle,
    state: State<'_, ShellManager>,
    session_id: SessionId,
) -> Result<(), String> {
    state.with_session(session_id, |session| {
        session.mark_ready(&app, session_id);
        Ok(())
    })
}

#[tauri::command]
pub fn shell_resize(
    state: State<'_, ShellManager>,
    session_id: SessionId,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state.with_session(session_id, |session| session.resize(cols, rows))
}

#[tauri::command]
pub fn shell_kill(state: State<'_, ShellManager>, session_id: SessionId) -> Result<(), String> {
    let mut sessions = state.sessions.lock_or_recover();
    sessions.remove(&session_id);
    Ok(())
}

/// Kill the given session and start a fresh one with the same id-namespace
/// allocator. Returns the new session id + freshly captured context (so a
/// kernel/distro upgrade since the last spawn picks up here too) the same
/// way shell_spawn does. Used by the "Restart shell" UI affordance — also
/// the recovery path when the integration script gets updated and the user
/// needs a new bash session to source it.
// One over clippy's limit, like `Session::spawn` it delegates to: the spawn
// knobs are a flat set the frontend passes by name, and bundling them into a
// struct would only move the same fields behind an extra nesting level.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn shell_restart(
    app: AppHandle,
    state: State<'_, ShellManager>,
    session_id: SessionId,
    cols: u16,
    rows: u16,
    shell_override: Option<String>,
    selection: Option<kind::ShellSelection>,
    cwd: Option<String>,
    memory_limit_percent: Option<u8>,
) -> Result<ShellSpawnResult, String> {
    // Drop the old session (its Drop impl kills the PTY + cleans tempdirs).
    {
        let mut sessions = state.sessions.lock_or_recover();
        sessions.remove(&session_id);
    }
    state.spawn_session(
        app,
        cols,
        rows,
        shell_override,
        selection,
        cwd,
        memory_limit_percent,
    )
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

/// None for a terminal without a ceiling, or when the count can't be read.
#[tauri::command]
pub fn shell_memory_status(
    state: State<'_, ShellManager>,
    session_id: SessionId,
) -> Result<Option<ShellMemoryStatus>, String> {
    state.with_session(session_id, |session| {
        Ok(session
            .memory_status()
            .map(|(limit, kills)| ShellMemoryStatus {
                limit_mb: (limit / (1024 * 1024)) as u32,
                oom_kills: kills,
            }))
    })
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

#[tauri::command]
pub fn shell_get_context(
    state: State<'_, ShellManager>,
    session_id: SessionId,
) -> Result<ShellContextResponse, String> {
    state.with_session(session_id, |session| {
        Ok(ShellContextResponse {
            context: session.context.clone(),
            current_cwd: session.current_cwd(),
            marker_count: session.marker_count(),
            completed_commands: session.completed_command_count(),
            completed_total: session.completed_command_total(),
            marker_total: session.marker_total(),
            output_total: session.output_bytes_total(),
        })
    })
}

/// What the terminal printed since `from` (an `output_total` watermark), as
/// clean text, capped to the last few KB. For output no command region holds:
/// `run_command` reads it when the shell redraws its prompt without running
/// the line it was sent (fish rejecting bash syntax, say).
#[tauri::command]
pub fn shell_output_since(
    state: State<'_, ShellManager>,
    session_id: SessionId,
    from: u64,
) -> Result<String, String> {
    const MAX_BYTES: usize = 4096;
    state.with_session(session_id, |session| {
        Ok(session.output_text_since(from, MAX_BYTES))
    })
}

#[tauri::command]
pub fn shell_get_recent_commands(
    state: State<'_, ShellManager>,
    session_id: SessionId,
    limit: usize,
    pending_from: Option<u64>,
) -> Result<Vec<CapturedRegion>, String> {
    state.with_session(session_id, |session| {
        // Include the in-flight command so asking about something still
        // running attaches its output-so-far, not just completed commands.
        // `pending_from` is the caller's watermark into that in-flight
        // command's output: a long `ssh` session is a single command whose
        // output grows for as long as it runs, so each turn asks only for
        // what has arrived since the last one.
        Ok(session.capture_recent_commands_with_pending(limit, pending_from.unwrap_or(0)))
    })
}

/// The command line of the session's in-flight command, or None when the
/// shell is sitting at its own prompt.
///
/// The paste path uses this to decide whether bracketed-paste guards are safe:
/// they're only correct when OUR shell's line editor is the thing reading them.
/// Deliberately separate from `shell_get_recent_commands`, which would
/// serialize the in-flight command's entire output just to answer this.
#[tauri::command]
pub fn shell_pending_command(
    state: State<'_, ShellManager>,
    session_id: SessionId,
) -> Result<Option<String>, String> {
    state.with_session(session_id, |session| Ok(session.pending_command_line()))
}

/// Absolute path of the OSC 133 hook script for `shell`, or None when we don't
/// ship one for it.
///
/// Sessions get their hook at spawn time (`pty::plan_integration`), but the
/// terminal can step into a shell that never went through it — `bash` typed at
/// a fish prompt. That inner shell emits no markers, so command capture stops
/// working and the terminal looks permanently busy running `bash`. run_command
/// sources this file into it to turn the markers back on.
#[tauri::command]
pub fn shell_integration_hook(app: AppHandle, shell: String) -> Option<String> {
    let file = match shell.as_str() {
        "bash" => "haruspex.bash",
        "zsh" => "haruspex.zsh",
        _ => return None,
    };
    let path = integration_dir(&app)?.join(file);
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn shell_get_recent_history(
    state: State<'_, ShellManager>,
    session_id: SessionId,
    limit: usize,
) -> Result<Vec<String>, String> {
    state.with_session(session_id, |session| {
        Ok(read_recent_history(&session.context.shell_name, limit))
    })
}

/// Recent raw terminal output (base64) for the given session, used to
/// repaint a detached window's fresh xterm before it subscribes to live
/// output. The PTY is untouched — this is purely cosmetic history.
#[tauri::command]
pub fn shell_get_scrollback(
    state: State<'_, ShellManager>,
    session_id: SessionId,
) -> Result<String, String> {
    state.with_session(session_id, |session| Ok(session.scrollback_base64()))
}

/// Stash a shell tab's chat thread (JSON) so the window taking over the
/// session can re-hydrate it. Overwrites any prior stash for this id.
#[tauri::command]
pub fn shell_stash_chat(
    state: State<'_, ShellManager>,
    session_id: SessionId,
    chat: String,
) -> Result<(), String> {
    state.chat_stash.lock_or_recover().insert(session_id, chat);
    Ok(())
}

/// Take (and clear) a stashed chat thread for the given session id.
#[tauri::command]
pub fn shell_take_chat(
    state: State<'_, ShellManager>,
    session_id: SessionId,
) -> Result<Option<String>, String> {
    Ok(state.chat_stash.lock_or_recover().remove(&session_id))
}

/// Stash a serialized terminal-grid snapshot for cross-window handoff.
#[tauri::command]
pub fn shell_stash_scrollback(
    state: State<'_, ShellManager>,
    session_id: SessionId,
    data: String,
) -> Result<(), String> {
    state
        .scrollback_stash
        .lock_or_recover()
        .insert(session_id, data);
    Ok(())
}

/// Take (and clear) a stashed terminal-grid snapshot for the given session.
#[tauri::command]
pub fn shell_take_scrollback(
    state: State<'_, ShellManager>,
    session_id: SessionId,
) -> Result<Option<String>, String> {
    Ok(state.scrollback_stash.lock_or_recover().remove(&session_id))
}

/// The shells the user can pick in the toolbar: on Windows, PowerShell 7 /
/// Windows PowerShell / each WSL2 distro (uninstalled ones greyed-out with an
/// install hint); on other platforms, a single native entry. Never errors.
#[tauri::command]
pub fn shell_list_shells() -> Vec<catalog::ShellCatalogEntry> {
    catalog::enumerate_shells()
}

/// Returns whether the Shell tab is supported on the current host. Linux,
/// macOS, and Windows (PowerShell over ConPTY + WSL2) are supported; other
/// platforms aren't. The frontend uses this to swap the xterm mount for a
/// placeholder. Delegates to the per-OS `platform` module so the gate lives in
/// one place.
#[tauri::command]
pub fn shell_platform_supported() -> bool {
    platform::platform_supported()
}

#[cfg(test)]
mod tests {
    use super::wsl_cwd;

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
