//! In-memory app log capture.
//!
//! Implements a custom `log::Log` that writes log records to both stderr
//! (for dev / terminal-launched use) and an in-memory ring buffer that the
//! UI can display via the Log Viewer. This covers any log output from the
//! main Rust process — PDF extraction errors, file tool failures, database
//! issues, proxy errors, etc. — that previously had no user-visible surface.
//!
//! Every line has the shapes credentials take blanked as it is logged
//! (`text_util::redact_secrets`: `Bearer …`, `token=…`, URL userinfo), so a
//! careless `log::` call can't put one on stderr, which a packaged app may
//! hand to the system journal, or in the buffer. That pass takes no lock, so
//! logging from inside `secrets` is safe. `get_app_logs` also blanks every
//! secret value seen this session as it hands the buffer to the webview.

use log::{Level, LevelFilter, Log, Metadata, Record};
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once, OnceLock};

use crate::sync_util::LockExt;

const RING_CAPACITY: usize = 2000;

static BUFFER: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn buffer() -> &'static Mutex<VecDeque<String>> {
    BUFFER.get_or_init(|| Mutex::new(VecDeque::with_capacity(RING_CAPACITY)))
}

struct AppLogger {
    level: LevelFilter,
}

/// Message prefixes that indicate the line is sidecar stdout/stderr
/// being passed through the `log` crate. These already appear in their
/// own dedicated log viewer tabs (LLM / Speech / Video whisper / TTS /
/// Image), so we filter them out of the App log tab to keep it focused on
/// the main app's own activity (PDF extraction, file tools, agent loop,
/// errors, etc.).
///
/// Note: this only affects the in-memory buffer that the App tab reads.
/// The lines are still printed to stderr for dev / terminal users, and
/// they still flow into the per-sidecar ring buffers in server.rs /
/// whisper.rs / tts.rs / image_engine.rs. App messages about a sidecar must
/// not start with one of these, or they vanish from the App tab.
const SIDECAR_PASSTHROUGH_PREFIXES: &[&str] = &[
    "llama-server:",
    "llama-server stderr:",
    "whisper-server:",
    "whisper-video:",
    "nano-server:",
    "koko:",
    "sd-server:",
];

fn is_sidecar_passthrough(message: &str) -> bool {
    SIDECAR_PASSTHROUGH_PREFIXES
        .iter()
        .any(|prefix| message.starts_with(prefix))
}

/// Dependencies whose warnings say nothing the user can act on, so only
/// their errors are logged. html5ever warns once per misplaced node when a
/// fetched page or email has a malformed table ("foster parenting not
/// implemented"), which floods the log with hundreds of identical lines.
const QUIET_TARGETS: &[&str] = &["html5ever"];

fn is_quiet_dependency(target: &str, level: Level) -> bool {
    level > Level::Error
        && QUIET_TARGETS.iter().any(|quiet| {
            target
                .strip_prefix(quiet)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
        })
}

impl Log for AppLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level && !is_quiet_dependency(metadata.target(), metadata.level())
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }

        let level_tag = match record.level() {
            Level::Error => "ERROR",
            Level::Warn => "WARN ",
            Level::Info => "INFO ",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        };
        keep_line(level_tag, record.target(), &record.args().to_string());
    }

    fn flush(&self) {}
}

thread_local! {
    /// Set while this thread is in [`keep_line`], so a panic there is not
    /// logged through it again (its buffer lock may be the one held).
    static LOGGING: Cell<bool> = const { Cell::new(false) };
}

/// Clears [`LOGGING`] when [`keep_line`] ends, by return or by unwinding.
struct LoggingGuard;

impl Drop for LoggingGuard {
    fn drop(&mut self) {
        LOGGING.with(|l| l.set(false));
    }
}

/// Blank the credentials in `message`, mirror it to stderr, and keep it for
/// the App log viewer unless it is a sidecar's own output.
fn keep_line(level_tag: &str, target: &str, message: &str) {
    LOGGING.with(|l| l.set(true));
    let _guard = LoggingGuard;
    let ts = timestamp();
    let known = crate::secrets::known_values();
    let message = crate::text_util::redact_secrets(message, &known);
    let line = format!("[{}] [{}] [{}] {}", ts, level_tag, target, message);

    // Mirror to stderr for dev / terminal launches (always — terminal
    // users want to see everything in one stream)
    mirror_line(&mut std::io::stderr(), &line);

    // Push into the ring buffer for the App log viewer tab — but skip
    // sidecar passthrough lines since they're already shown in their
    // own dedicated tabs. This keeps the App tab focused on what's
    // actually happening in the Rust app itself.
    if is_sidecar_passthrough(&message) {
        return;
    }

    if let Ok(mut buf) = buffer().lock() {
        if buf.len() >= RING_CAPACITY {
            buf.pop_front();
        }
        buf.push_back(line);
    }
}

/// Write `line` to `out`, ignoring a failed write. Not `eprintln!`, which
/// panics when stderr can't be written: once whatever read the pipe exits
/// (the `tauri dev` CLI after its dev server stops), every log call panics,
/// and a command that logs dies without ever answering its `invoke`.
fn mirror_line(out: &mut impl std::io::Write, line: &str) {
    let _ = writeln!(out, "{line}");
}

/// Log-consistent timestamp (`YYYY-MM-DD HH:MM:SS`, UTC).
pub fn timestamp() -> String {
    crate::time_util::log_timestamp()
}

/// Initialize the global logger. Call once at app startup, before any
/// code that logs. Safe to call multiple times — subsequent calls are
/// no-ops if a logger is already installed.
pub fn init() {
    let level = crate::env_util::log_level_override().unwrap_or(LevelFilter::Info);
    let logger = Box::new(AppLogger { level });
    // Ignore error — set_boxed_logger fails if a logger is already set,
    // which is fine in tests or if the Tauri log plugin was initialized first.
    let _ = log::set_boxed_logger(logger);
    log::set_max_level(level);
    install_panic_hook();
    warn_about_release_environment(level);
    #[cfg(target_os = "linux")]
    if let Some(gpu) = crate::webkit_gpu::chosen() {
        log::info!("[gpu] the windows draw on {gpu}, where the monitors are");
    }
}

/// A release build says at startup what it ignores, and when its log will
/// hold more than usual.
fn warn_about_release_environment(level: LevelFilter) {
    for name in crate::env_util::ignored_in_release() {
        log::warn!("[env] {name} is set but ignored: this is a release build");
    }
    if !cfg!(debug_assertions) && level >= LevelFilter::Debug {
        log::warn!(
            "[env] {} = {level}: the log will hold request details",
            crate::env_util::LOG_LEVEL_VAR
        );
    }
}

/// The data folder whose `agent-debug.log` a panic is written to as well,
/// once startup knows it ([`log_panics_in`]).
static PANIC_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Write panics to `data_dir`'s `agent-debug.log` too, with a backtrace,
/// when that file is on for this build. The first call wins.
pub fn log_panics_in(data_dir: &Path) {
    let _ = PANIC_DATA_DIR.set(data_dir.to_path_buf());
}

/// Keep every panic in the App log, with its thread and where it happened,
/// and in `agent-debug.log` when that is on; then do what the default hook
/// does (print to stderr, and a backtrace when `RUST_BACKTRACE` asks).
/// Without this a panic went only to stderr, which a packaged app's user
/// never sees, and a turn's own guard (`run_agent_turn`) has the message but
/// not the place. Installed once, however often [`init`] is called.
fn install_panic_hook() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !LOGGING.with(Cell::get) {
                record_panic(info);
            }
            default(info);
        }));
    });
}

fn record_panic(info: &std::panic::PanicHookInfo<'_>) {
    let thread = std::thread::current();
    let summary = panic_summary(
        thread.name().unwrap_or("unnamed"),
        info.location().map(ToString::to_string).as_deref(),
        info.payload_as_str(),
    );
    keep_line("ERROR", "panic", &summary);
    if !debug_log_file_enabled() {
        return;
    }
    let Some(dir) = PANIC_DATA_DIR.get() else {
        return;
    };
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    let lines = panic_debug_lines(&timestamp(), &summary, &backtrace);
    if let Ok(path) = debug_log_path_in(dir) {
        let known = crate::secrets::known_values();
        let _ = append_debug_lines(&path, &lines, &known, DEBUG_LOG_CAP);
    }
}

/// One line for a panic, as the default hook words it.
fn panic_summary(thread: &str, location: Option<&str>, message: Option<&str>) -> String {
    format!(
        "thread '{thread}' panicked at {}: {}",
        location.unwrap_or("an unknown place"),
        message.unwrap_or("(no message)")
    )
}

/// What `agent-debug.log` gets for a panic: its summary, then the backtrace
/// indented under it.
fn panic_debug_lines(ts: &str, summary: &str, backtrace: &str) -> Vec<String> {
    std::iter::once(format!("[{ts}] [panic] {summary}"))
        .chain(
            backtrace
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| format!("    {l}")),
        )
        .collect()
}

/// Return a snapshot of the current log buffer (oldest first).
pub fn get_logs() -> Vec<String> {
    buffer().lock_or_recover().iter().cloned().collect()
}

/// The buffer for the App log viewer, with every secret value seen this
/// session blanked too: the webview may hold none of them.
pub fn get_app_logs() -> Vec<String> {
    let known = crate::secrets::known_values();
    get_logs()
        .iter()
        .map(|line| crate::text_util::redact_secrets(line, &known))
        .collect()
}

pub fn clear_app_logs() {
    buffer().lock_or_recover().clear();
}

/// Where dev builds mirror the webview's agent debug log (`debugLog.ts`),
/// so a session can be read after the fact instead of being copied out of the
/// Log Viewer before the app closes. Never in release builds: a whole agent
/// turn's log is large, and it holds the conversation.
const DEBUG_LOG_FILE: &str = "agent-debug.log";

/// Past this the file is rotated to `agent-debug.log.1`, replacing the old one.
const DEBUG_LOG_CAP: u64 = 20 * 1024 * 1024;

pub fn debug_log_file_enabled() -> bool {
    cfg!(debug_assertions)
}

/// The mirror file under `data_dir` (`logs/agent-debug.log`), its folder created.
pub fn debug_log_path_in(data_dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let dir = data_dir.join("logs");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    Ok(dir.join(DEBUG_LOG_FILE))
}

/// Append `lines` to `path`, rotating it first when it has grown past `cap`.
/// Each line goes through [`crate::text_util::redact_secrets`] with `known`,
/// as a feedback report does: the lines hold prompts and tool output, which
/// can carry a key the user pasted. The file is created readable by the owner
/// only on Unix.
fn append_debug_lines(
    path: &std::path::Path,
    lines: &[String],
    known: &[String],
    cap: u64,
) -> std::io::Result<()> {
    use std::io::Write;
    if std::fs::metadata(path).is_ok_and(|m| m.len() > cap) {
        std::fs::rename(path, path.with_extension("log.1"))?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    // A file an older build created stays as it was without this.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    let mut out = String::new();
    for line in lines {
        out.push_str(&crate::text_util::redact_secrets(line, known));
        out.push('\n');
    }
    file.write_all(out.as_bytes())
}

/// The mirror file's path under `data_dir`, or None when mirroring is off
/// for this build.
pub fn debug_log_file_path_in(data_dir: &std::path::Path) -> Result<Option<String>, String> {
    if !debug_log_file_enabled() {
        return Ok(None);
    }
    Ok(Some(
        debug_log_path_in(data_dir)?.to_string_lossy().into_owned(),
    ))
}

/// Note the webview's `inline` secrets, then append `lines` to the mirror
/// file under `data_dir` when mirroring is on.
pub fn debug_log_append_in(
    data_dir: &std::path::Path,
    lines: Vec<String>,
    inline: Option<Vec<String>>,
) -> Result<(), String> {
    crate::secrets::note_values(&inline.unwrap_or_default());
    if !debug_log_file_enabled() || lines.is_empty() {
        return Ok(());
    }
    let path = debug_log_path_in(data_dir)?;
    let known = crate::secrets::known_values();
    append_debug_lines(&path, &lines, &known, DEBUG_LOG_CAP).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Calendar math moved to crate::time_util — tested there.

    /// Stderr after its reader is gone: every write fails with EPIPE.
    struct ClosedPipe;

    impl std::io::Write for ClosedPipe {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn a_panic_is_kept_in_the_app_log_with_its_thread_and_place() {
        install_panic_hook();
        let joined = std::thread::Builder::new()
            .name("panic-hook-test".into())
            .spawn(|| panic!("slice index starts at 99 but ends at 60"))
            .unwrap()
            .join();
        assert!(joined.is_err());
        let line = get_logs()
            .into_iter()
            .rfind(|l| l.contains("panic-hook-test"))
            .expect("the panic was not logged");
        assert!(line.contains("[ERROR] [panic]"), "{line}");
        assert!(line.contains("app_log.rs:"), "{line}");
        assert!(line.contains("starts at 99 but ends at 60"), "{line}");
    }

    #[test]
    fn a_panic_summary_names_what_it_lacks() {
        assert_eq!(
            panic_summary("worker", None, None),
            "thread 'worker' panicked at an unknown place: (no message)"
        );
    }

    #[test]
    fn the_debug_log_gets_the_backtrace_under_the_summary() {
        let lines = panic_debug_lines(
            "t",
            "thread 'x' panicked at a.rs:1:2: boom",
            "  0: f\n\n  1: g\n",
        );
        assert_eq!(
            lines,
            [
                "[t] [panic] thread 'x' panicked at a.rs:1:2: boom",
                "      0: f",
                "      1: g"
            ]
        );
    }

    #[test]
    fn a_closed_stderr_does_not_panic_the_logging_call() {
        mirror_line(&mut ClosedPipe, "[t] [INFO ] [x] Fetching URL");
    }

    #[test]
    fn a_mirrored_line_ends_in_a_newline() {
        let mut out = Vec::new();
        mirror_line(&mut out, "[t] [INFO ] [x] hello");
        assert_eq!(out, b"[t] [INFO ] [x] hello\n");
    }

    #[test]
    fn a_logged_credential_is_blanked_before_it_is_kept() {
        let logger = AppLogger {
            level: LevelFilter::Info,
        };
        logger.log(
            &Record::builder()
                .level(Level::Warn)
                .target("haruspex::test")
                .args(format_args!(
                    "request failed: Authorization: Bearer sk-live-abc123def456 to https://bob:hunter22@api.example/v1"
                ))
                .build(),
        );
        let line = get_logs()
            .into_iter()
            .rfind(|l| l.contains("request failed"))
            .unwrap();
        assert!(!line.contains("sk-live-abc123def456"), "{line}");
        assert!(!line.contains("hunter22"), "{line}");
        assert!(line.contains("api.example"), "{line}");
    }

    #[test]
    fn the_viewer_gets_known_secret_values_blanked_too() {
        crate::secrets::note_values(&["plain-secret-value-42".to_string()]);
        buffer()
            .lock_or_recover()
            .push_back("[t] [INFO ] [x] connected with plain-secret-value-42".into());
        let shown = get_app_logs();
        let line = shown
            .iter()
            .rfind(|l| l.contains("connected with"))
            .unwrap();
        assert!(!line.contains("plain-secret-value-42"), "{line}");
    }

    #[test]
    fn sidecar_passthrough_filter_catches_every_sidecar() {
        assert!(is_sidecar_passthrough(
            "llama-server: srv  log_server: model loaded"
        ));
        assert!(is_sidecar_passthrough(
            "llama-server stderr: srv update_slots: kv cache rm"
        ));
        assert!(is_sidecar_passthrough(
            "whisper-server: whisper_init_from_file_no_state"
        ));
        assert!(is_sidecar_passthrough("koko: starting kokoros"));
        assert!(is_sidecar_passthrough(
            "whisper-video: [00:00:01.000 --> 00:00:03.000]  Hello"
        ));
        assert!(is_sidecar_passthrough("sd-server: loading model"));
    }

    #[test]
    fn sidecar_passthrough_filter_does_not_catch_app_messages() {
        assert!(!is_sidecar_passthrough(
            "Starting llama-server with args: [...]"
        ));
        assert!(!is_sidecar_passthrough("PDFium initialized from /path"));
        assert!(!is_sidecar_passthrough(
            "Auto-search rotation order for 'foo': [...]"
        ));
        assert!(!is_sidecar_passthrough(
            "find_mmproj_for_model returned None"
        ));
        // Edge case: a message that mentions a sidecar name but isn't passthrough
        assert!(!is_sidecar_passthrough(
            "Spawning llama-server child process"
        ));
    }

    #[test]
    fn quiet_dependencies_log_only_errors() {
        assert!(is_quiet_dependency("html5ever::tree_builder", Level::Warn));
        assert!(is_quiet_dependency("html5ever", Level::Info));
        assert!(!is_quiet_dependency(
            "html5ever::tree_builder",
            Level::Error
        ));
        assert!(!is_quiet_dependency("html5everything", Level::Warn));
        assert!(!is_quiet_dependency(
            "haruspex::proxy::extract",
            Level::Warn
        ));
    }

    #[test]
    fn debug_lines_append_and_rotate_past_the_cap() {
        let dir = crate::test_util::temp_dir("debuglog");
        let path = dir.join(DEBUG_LOG_FILE);
        append_debug_lines(&path, &["one".into(), "two".into()], &[], 1024).unwrap();
        append_debug_lines(&path, &["three".into()], &[], 1024).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\nthree\n");
        // Over the cap: the next append starts a fresh file and keeps one old one.
        append_debug_lines(&path, &["four".into()], &[], 4).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "four\n");
        assert_eq!(
            std::fs::read_to_string(dir.join("agent-debug.log.1")).unwrap(),
            "one\ntwo\nthree\n"
        );
    }

    #[test]
    fn debug_lines_are_redacted() {
        let dir = crate::test_util::temp_dir("debuglog-redact");
        let path = dir.join(DEBUG_LOG_FILE);
        let lines = [
            "tool output: Authorization: Bearer abc123def456".to_string(),
            "the user pasted my-stored-key-value here".to_string(),
            "plain line".to_string(),
        ];
        append_debug_lines(&path, &lines, &["my-stored-key-value".into()], 1024).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("abc123def456"), "{text}");
        assert!(!text.contains("my-stored-key-value"), "{text}");
        assert!(text.contains("plain line"));
        assert_eq!(text.matches(crate::text_util::REDACTED).count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn debug_log_is_created_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_util::temp_dir("debuglog-mode");
        let path = dir.join(DEBUG_LOG_FILE);
        append_debug_lines(&path, &["one".into()], &[], 1024).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
