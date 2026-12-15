//! Terminals live in `haruspex-services` (see its `shell` module), so a
//! server with no window runs them the same way. This module re-exports it
//! and adds the window's commands, which send a terminal's output both to
//! the window (`shell://output`, `shell://exit`) and to core's event bus.

pub use haruspex_services::shell::*;

use crate::sync_util::LockExt;
use tauri::{AppHandle, Emitter, Manager, State};

/// How a terminal started from this app reports: to the window and to core's
/// event bus (for a browser on Remote control). Output stops being read once
/// the window can't take it.
pub fn shell_io(app: &AppHandle) -> ShellIo {
    let handle = app.clone();
    ShellIo {
        sink: std::sync::Arc::new(move |event| {
            let core = handle.try_state::<std::sync::Arc<haruspex_core::HaruspexCore>>();
            match event {
                ShellEvent::Output(evt) => {
                    if let Some(core) = &core {
                        core.events
                            .publish(haruspex_core::events::CoreEvent::ShellOutput {
                                session_id: evt.session_id.to_string(),
                                base64: evt.base64.clone(),
                            });
                    }
                    handle.emit("shell://output", evt).is_ok()
                }
                ShellEvent::Exit(evt) => {
                    if let Some(core) = &core {
                        core.events
                            .publish(haruspex_core::events::CoreEvent::ShellExit {
                                session_id: evt.session_id.to_string(),
                            });
                    }
                    let _ = handle.emit("shell://exit", evt);
                    true
                }
            }
        }),
        resource_dir: app.path().resource_dir().ok(),
    }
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
        shell_io(&app),
        cols,
        rows,
        shell_override,
        selection,
        cwd,
        memory_limit_percent,
        None,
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
        session.mark_ready(&shell_io(&app), session_id);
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
        shell_io(&app),
        cols,
        rows,
        shell_override,
        selection,
        cwd,
        memory_limit_percent,
        None,
    )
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
    let path = integration_dir(app.path().resource_dir().ok().as_deref())?.join(file);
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
