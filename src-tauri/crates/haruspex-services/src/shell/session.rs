use crate::sync_util::LockExt;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose;
use base64::Engine;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;

use super::context::SessionContext;
use super::integration::{CapturedRegion, Integration};
use super::pty::{plan_integration_in, SpawnPlan};
use crate::command_scope::{self, TerminalScope};

pub type SessionId = u32;

/// The terminal printed something, as base64.
#[derive(Serialize, Clone, Debug)]
pub struct OutputEvent {
    pub session_id: SessionId,
    pub base64: String,
}

/// The terminal's shell exited.
#[derive(Serialize, Clone, Debug)]
pub struct ExitEvent {
    pub session_id: SessionId,
}

/// Where a terminal's output and exit go: the window's events and core's
/// event bus in the desktop app, core's bus alone in a server.
#[derive(Clone, Debug)]
pub enum ShellEvent {
    Output(OutputEvent),
    Exit(ExitEvent),
}

/// What a terminal needs from the process hosting it: somewhere to send its
/// output and exit (`sink` returns false once nobody can hear it, and the
/// reader stops), and the app's resource folder, for the shell-integration
/// scripts.
#[derive(Clone)]
pub struct ShellIo {
    pub sink: std::sync::Arc<dyn Fn(ShellEvent) -> bool + Send + Sync>,
    pub resource_dir: Option<std::path::PathBuf>,
}

/// Buffers PTY output until the frontend has wired up its `shell://output`
/// listener AND the xterm `onData` reply path. Without this, output the
/// shell emits during the spawn→attach gap (notably fish's startup Primary
/// Device Attributes query) is delivered to no listener and lost, so the
/// query goes unanswered and fish stalls ~10s on a compatibility check.
struct ReplayState {
    ready: bool,
    buffer: Vec<u8>,
}

/// How much raw terminal output to retain for scrollback replay. When a
/// shell tab is detached into its own window, the new webview's fresh xterm
/// has no history (the painted lines lived in the old webview's DOM). The
/// PTY itself never restarts, so cwd / env / running processes are intact —
/// this ring just lets the new window repaint recent output before going
/// live. 256 KiB is enough for a few screenfuls without unbounded growth.
const SCROLLBACK_CAP: usize = 256 * 1024;

/// Bounded FIFO of recent raw PTY bytes for detach/re-attach scrollback.
struct ScrollbackRing {
    buf: VecDeque<u8>,
}

impl ScrollbackRing {
    fn new() -> Self {
        Self {
            buf: VecDeque::new(),
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        self.buf.extend(bytes.iter().copied());
        if self.buf.len() > SCROLLBACK_CAP {
            let overflow = self.buf.len() - SCROLLBACK_CAP;
            self.buf.drain(0..overflow);
        }
    }

    fn snapshot(&self) -> Vec<u8> {
        self.buf.iter().copied().collect()
    }
}

type SharedMaster = Arc<Mutex<Box<dyn MasterPty + Send>>>;
type SharedChild = Arc<Mutex<Box<dyn portable_pty::Child + Send + Sync>>>;

/// How long a WSL tab closed while its distro boots waits for the shell's
/// first prompt before it is ended anyway.
const WSL_BOOT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

pub struct Session {
    pub context: SessionContext,
    /// Shared with a deferred close (see `kill`), which must keep the pseudo
    /// console open: closing it ends the `wsl.exe` it hosts.
    master: SharedMaster,
    writer: Mutex<Box<dyn Write + Send>>,
    child: SharedChild,
    /// Runs in a WSL distro: see `kill`.
    wsl: bool,
    integration: Arc<Mutex<Integration>>,
    replay: Arc<Mutex<ReplayState>>,
    scrollback: Arc<Mutex<ScrollbackRing>>,
    // Kept alive so the rcfile / zdotdir survive for the shell's
    // lifetime. Cleaned up in Drop.
    _tempdirs: Vec<PathBuf>,
    /// The memory-limited scope the shell runs in, when it has one.
    memory: Option<TerminalScope>,
    /// The server user whose terminal this is: only they reach it. None on
    /// the desktop and a server with no users.
    pub owner: Option<String>,
}

/// Strip the GPU chosen for our own windows (`webkit_gpu`) and
/// AppImage-mangled variables out of the spawned shell's env.
/// Without this, an AppImage build leaks its munged LD_LIBRARY_PATH and
/// PYTHONHOME / PYTHONPATH into the shell, so the shell (and tools it
/// runs) load the AppImage's bundled libs instead of the system ones —
/// e.g. fish warning `libpcre2-8.so.0: no version information available`,
/// or `python` failing to start because PYTHONHOME points into the
/// AppImage mount. Outside an AppImage (APPDIR unset: dev mode and
/// .deb / .rpm installs) those are left alone. The
/// decisions live in `env_util` (shared with the URL opener in
/// `links.rs`); this just applies them to a portable_pty CommandBuilder.
#[cfg(target_os = "linux")]
fn sanitize_child_env(cmd: &mut CommandBuilder) {
    use crate::env_util::EnvFix;
    for fix in crate::env_util::child_env_fixes() {
        match fix {
            EnvFix::Remove(var) => cmd.env_remove(var),
            EnvFix::Set(var, value) => cmd.env(var, value),
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn sanitize_child_env(_cmd: &mut CommandBuilder) {}

impl Session {
    // A spawn naturally takes many knobs (shell, cwd, integration, base args,
    // geometry); bundling them into a struct would just move the noise.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        io: ShellIo,
        id: SessionId,
        shell: &str,
        cwd: &str,
        integration_dir: Option<&std::path::Path>,
        // Leading args that come before any integration args — e.g.
        // `-d <distro>` for a `wsl.exe` session. Empty for a plain shell.
        base_args: &[String],
        // The WSL distro name when this is a WSL session, so context is probed
        // inside the distro rather than the Windows host. None otherwise.
        wsl_distro: Option<&str>,
        cols: u16,
        rows: u16,
        // The ceiling for everything run in this terminal, in bytes. None for
        // no ceiling, and ignored where scopes aren't available.
        memory_limit: Option<u64>,
        // Run the shell in the command sandbox, seeing only these folders:
        // a server user's terminal that isn't the server's own.
        confine: Option<&crate::command_sandbox::Confine>,
    ) -> Result<Self, String> {
        // A confined shell's home is the first folder it may write.
        let confined_home = confine.and_then(|c| c.writable.first());
        let plan = integration_dir
            .map(|d| plan_integration_in(shell, d, confined_home.map(PathBuf::as_path)))
            .unwrap_or_else(SpawnPlan::passthrough);
        let launcher = match confine {
            Some(c) => {
                let mut c = c.clone();
                c.readable
                    .extend(integration_dir.map(std::path::Path::to_path_buf));
                c.readable.extend(plan.tempdirs.iter().cloned());
                // The helper scrubs the environment: these are set below.
                c.keep_env.push("COLORTERM".into());
                c.keep_env
                    .extend(plan.env.iter().map(|(name, _)| name.clone()));
                Some(crate::command_sandbox::confined_launcher(&c)?)
            }
            None => None,
        };

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("openpty failed: {e}"))?;

        // In a scope, systemd-run execs the shell in place: the PTY's child,
        // its PID and its process group are the shell's own.
        let scoped = memory_limit.and_then(|limit| command_scope::terminal(&id.to_string(), limit));
        let (mut cmd, memory) = match scoped {
            Some((args, scope)) => {
                let mut cmd = CommandBuilder::new("systemd-run");
                cmd.args(args);
                if let Some((exe, args)) = &launcher {
                    cmd.arg(exe);
                    cmd.args(args);
                }
                cmd.arg(shell);
                (cmd, Some(scope))
            }
            None => match &launcher {
                Some((exe, args)) => {
                    let mut cmd = CommandBuilder::new(exe);
                    cmd.args(args);
                    cmd.arg(shell);
                    (cmd, None)
                }
                None => (CommandBuilder::new(shell), None),
            },
        };
        cmd.cwd(cwd);
        // A confined shell gets only what follows, not the server's own
        // environment, and its folder as its home.
        if launcher.is_some() {
            cmd.env_clear();
            // systemd-run reaches the user's service manager through these;
            // the sandbox's helper drops them before the shell starts.
            if memory.is_some() {
                for var in ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
                    if let Some(v) = std::env::var_os(var) {
                        cmd.env(var, v);
                    }
                }
            }
        }
        for var in &["HOME", "USER", "LOGNAME", "PATH", "LANG", "LC_ALL"] {
            if let Ok(v) = std::env::var(var) {
                cmd.env(var, v);
            }
        }
        if let Some(home) = confined_home {
            cmd.env("HOME", home);
            cmd.env("SHELL", shell);
        }
        // The frontend is always an xterm.js emulator, so advertise its real
        // capabilities. Don't inherit the parent process's TERM: GUI launchers,
        // IDEs and build tools often set TERM=dumb, which breaks curses/TUI apps.
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        sanitize_child_env(&mut cmd);
        // While Settings → Video editing is on, the bundled ffmpeg, ffprobe
        // and melt come first on PATH. Not in WSL, whose PATH is Linux's; and
        // a session keeps the PATH it started with.
        if wsl_distro.is_none() {
            for (k, v) in crate::media_env::shell_env(std::env::var_os("PATH").as_deref()) {
                cmd.env(k, v);
            }
        }
        for (k, v) in &plan.env {
            cmd.env(k, v);
        }
        // Base args (e.g. `wsl -d <distro>`) come before integration args.
        for arg in base_args {
            cmd.arg(arg);
        }
        for arg in &plan.args {
            cmd.arg(arg);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("spawn shell failed: {e}"))?;
        drop(pair.slave);

        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("take_writer failed: {e}"))?;
        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("clone_reader failed: {e}"))?;

        let integration = Arc::new(Mutex::new(Integration::new()));
        let replay = Arc::new(Mutex::new(ReplayState {
            ready: false,
            buffer: Vec::new(),
        }));
        let scrollback = Arc::new(Mutex::new(ScrollbackRing::new()));
        spawn_reader_thread(
            io,
            id,
            reader,
            integration.clone(),
            replay.clone(),
            scrollback.clone(),
        );

        let context = SessionContext::capture(shell, wsl_distro);

        Ok(Session {
            context,
            master: Arc::new(Mutex::new(pair.master)),
            writer: Mutex::new(writer),
            child: Arc::new(Mutex::new(child)),
            wsl: wsl_distro.is_some(),
            integration,
            replay,
            scrollback,
            _tempdirs: plan.tempdirs,
            memory,
            owner: None,
        })
    }

    /// The terminal's memory ceiling in bytes, and how many processes the
    /// kernel has killed in it for going over; None without a ceiling.
    pub fn memory_status(&self) -> Option<(u64, u64)> {
        let scope = self.memory.as_ref()?;
        Some((scope.limit_bytes, scope.oom_kills()?))
    }

    /// Signal that the frontend has attached its output listener and reply
    /// path. Flushes any output buffered during the spawn→attach gap, then
    /// switches the reader thread to live emission. Idempotent.
    pub fn mark_ready(&self, io: &ShellIo, id: SessionId) {
        let mut r = self.replay.lock_or_recover();
        if r.ready {
            return;
        }
        if !r.buffer.is_empty() {
            let b64 = general_purpose::STANDARD.encode(&r.buffer);
            let _ = (io.sink)(ShellEvent::Output(OutputEvent {
                session_id: id,
                base64: b64,
            }));
            r.buffer.clear();
        }
        r.ready = true;
    }

    pub fn write(&self, bytes: &[u8]) -> Result<(), String> {
        let mut w = self.writer.lock_or_recover();
        w.write_all(bytes)
            .map_err(|e| format!("write failed: {e}"))?;
        w.flush().map_err(|e| format!("flush failed: {e}"))?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        let master = self.master.lock_or_recover();
        master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("resize failed: {e}"))
    }

    /// End the shell. A WSL tab whose shell hasn't drawn its first prompt is
    /// still booting its distro, and killing a `wsl.exe` then, with another
    /// starting beside it, has left the WSL service failing every call until
    /// `wsl --shutdown` (see `code_tools::wsl::GroupState`). So that one is
    /// ended once the prompt appears, or after [`WSL_BOOT_WAIT`], by a thread
    /// that keeps its pseudo console open meanwhile.
    pub fn kill(&self) {
        if self.wsl && !self.shell_started() {
            let (master, child, integration) = (
                self.master.clone(),
                self.child.clone(),
                self.integration.clone(),
            );
            when_started(
                move || prompt_seen(&integration),
                WSL_BOOT_WAIT,
                move || {
                    let _ = child.lock_or_recover().kill();
                    drop(master);
                },
            );
            return;
        }
        let _ = self.child.lock_or_recover().kill();
    }

    /// The shell has drawn a prompt: for a WSL tab, its distro is up.
    fn shell_started(&self) -> bool {
        prompt_seen(&self.integration)
    }

    /// Recent completed commands plus the in-flight command (if one is
    /// running) so the auto-attach can include what the user just started.
    /// `pending_from` watermarks the in-flight command's output — see
    /// `Integration::pending_command`.
    pub fn capture_recent_commands_with_pending(
        &self,
        limit: usize,
        pending_from: u64,
    ) -> Vec<CapturedRegion> {
        self.integration
            .lock_or_recover()
            .capture_recent_commands_with_pending(limit, pending_from)
    }

    /// Command line of the in-flight command, or None at the prompt.
    pub fn pending_command_line(&self) -> Option<String> {
        self.integration.lock_or_recover().pending_command_line()
    }

    pub fn output_bytes_total(&self) -> u64 {
        self.integration.lock_or_recover().output_bytes_total()
    }

    pub fn output_text_since(&self, from: u64, max_bytes: usize) -> String {
        self.integration
            .lock_or_recover()
            .output_text_since(from, max_bytes)
    }

    pub fn marker_count(&self) -> usize {
        self.integration.lock_or_recover().markers().count()
    }

    pub fn completed_command_count(&self) -> usize {
        self.integration.lock_or_recover().completed_command_count()
    }

    /// Monotonic count of completed commands over the session's lifetime
    /// (never caps when the marker ring saturates). Used by the Run
    /// auto-submit to detect that the command it ran has finished.
    pub fn completed_command_total(&self) -> u64 {
        self.integration.lock_or_recover().output_end_total()
    }

    /// Monotonic count of every OSC 133 marker over the session's lifetime
    /// (never caps when the ring saturates). run_command polls this to tell
    /// whether a hook it sourced into a nested shell actually took.
    pub fn marker_total(&self) -> u64 {
        self.integration.lock_or_recover().marker_total()
    }

    pub fn current_cwd(&self) -> Option<String> {
        self.integration
            .lock_or_recover()
            .current_cwd()
            .map(|s| s.to_string())
    }

    /// Recent raw terminal output (base64) for repainting a detached window's
    /// fresh xterm before it goes live.
    pub fn scrollback_base64(&self) -> String {
        let bytes = self.scrollback.lock_or_recover().snapshot();
        general_purpose::STANDARD.encode(&bytes)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.kill();
        for dir in &self._tempdirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// Run `then` on a thread of its own once `started()` is true, or after
/// `wait` at the latest.
fn when_started(
    started: impl Fn() -> bool + Send + 'static,
    wait: std::time::Duration,
    then: impl FnOnce() + Send + 'static,
) {
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + wait;
        while std::time::Instant::now() < deadline && !started() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        then();
    });
}

fn prompt_seen(integration: &Mutex<Integration>) -> bool {
    integration.lock_or_recover().marker_total() > 0
}

fn spawn_reader_thread(
    io: ShellIo,
    id: SessionId,
    mut reader: Box<dyn Read + Send>,
    integration: Arc<Mutex<Integration>>,
    replay: Arc<Mutex<ReplayState>>,
    scrollback: Arc<Mutex<ScrollbackRing>>,
) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    integration.lock_or_recover().ingest(&buf[..n]);
                    // Retain raw output for detach/re-attach scrollback,
                    // regardless of ready state — a new window replays the
                    // full ring, not the spawn-gap replay buffer.
                    scrollback.lock_or_recover().push(&buf[..n]);
                    // Until the frontend marks itself ready, buffer output
                    // instead of emitting it to a listener that doesn't exist
                    // yet (which would silently drop it).
                    let mut emit_live = true;
                    {
                        let mut r = replay.lock_or_recover();
                        if !r.ready {
                            r.buffer.extend_from_slice(&buf[..n]);
                            emit_live = false;
                        }
                    }
                    if !emit_live {
                        continue;
                    }
                    let b64 = general_purpose::STANDARD.encode(&buf[..n]);
                    let heard = (io.sink)(ShellEvent::Output(OutputEvent {
                        session_id: id,
                        base64: b64,
                    }));
                    if !heard {
                        break;
                    }
                }
                Err(e) => {
                    log::warn!("shell session {id} read error: {e}");
                    break;
                }
            }
        }
        let _ = (io.sink)(ShellEvent::Exit(ExitEvent { session_id: id }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wsl_tab_closed_while_booting_ends_once_its_shell_is_up() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;
        let up = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let (u, e) = (up.clone(), ended.clone());
        when_started(
            move || u.load(Ordering::SeqCst),
            Duration::from_secs(30),
            move || e.store(true, Ordering::SeqCst),
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(!ended.load(Ordering::SeqCst), "ended while still booting");
        up.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        assert!(ended.load(Ordering::SeqCst), "not ended once up");

        // A shell that never draws a prompt is ended after the wait anyway.
        let ended = Arc::new(AtomicBool::new(false));
        let e = ended.clone();
        when_started(
            || false,
            Duration::from_millis(200),
            move || e.store(true, Ordering::SeqCst),
        );
        std::thread::sleep(Duration::from_millis(500));
        assert!(ended.load(Ordering::SeqCst));
    }

    #[test]
    fn ring_retains_recent_bytes_under_cap() {
        let mut ring = ScrollbackRing::new();
        ring.push(b"hello ");
        ring.push(b"world");
        assert_eq!(ring.snapshot(), b"hello world");
    }

    #[test]
    fn ring_evicts_oldest_past_cap() {
        let mut ring = ScrollbackRing::new();
        ring.push(&vec![b'a'; SCROLLBACK_CAP]);
        ring.push(&vec![b'b'; SCROLLBACK_CAP]);
        let snap = ring.snapshot();
        // Capped at SCROLLBACK_CAP; the first push is fully evicted by the
        // second, so only the newest bytes ('b') remain.
        assert_eq!(snap.len(), SCROLLBACK_CAP);
        assert!(snap.iter().all(|&b| b == b'b'));
    }
}
