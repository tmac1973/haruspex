//! Spawning a sidecar so that it cannot outlive the app.
//!
//! A plain spawn ties nothing to our lifetime. The Exit handler stops the
//! sidecars on a clean quit, but a crash, a SIGKILL or a `tauri dev` rebuild
//! skips it, and the sidecar runs on: an image engine held 9 GB of VRAM for
//! six hours that way. So [`sidecar_command`] builds the command (the binary
//! beside the executable, as Tauri's shell plugin found it) and this module
//! spawns it:
//!
//! - **Linux:** `PR_SET_PDEATHSIG` in the child, so the kernel sends SIGTERM
//!   when we die, however we die. The signal fires when the parent THREAD
//!   exits, not the process, so every spawn runs on one dedicated thread that
//!   lives as long as the app. A tokio worker or a blocking-pool thread would
//!   retire and take a healthy sidecar with it.
//! - **Windows:** every sidecar joins one Job Object created with
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Its handle is never closed, so the
//!   OS closes it when our process ends and kills the job's processes.
//! - **macOS:** no equivalent. The launch sweep (`orphans`) covers it.
//!
//! Every platform records the child in the `sidecars` orphan registry, so the
//! next launch can sweep whatever survived anyway.
//!
//! The events are [`SidecarEvent`]s, split into lines the way Tauri's shell
//! plugin split them (at `\n`, or `\r` when a chunk has none), so the
//! sidecars' log readers did not change when the plugin went.

#[cfg(windows)]
use log::warn;
use shared_child::SharedChild;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};
use std::sync::{mpsc, Arc, OnceLock};
use tokio::sync::mpsc::{channel, Receiver, Sender};

use crate::orphans::{self, RunningServer};

/// What a running sidecar reports: one line of output at a time, then how it
/// ended. Terminated comes after the last line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidecarEvent {
    /// One line of stdout, with its line ending.
    Stdout(Vec<u8>),
    /// One line of stderr, with its line ending.
    Stderr(Vec<u8>),
    /// The process exited: its code, or on Unix the signal that ended it.
    Terminated {
        code: Option<i32>,
        signal: Option<i32>,
    },
    /// Reading its output or waiting for it failed.
    Error(String),
}

/// The bundled `program` (`haruspex-llama-server`, …): beside the running
/// executable, or for a test binary in `target/<profile>/deps/`, one folder
/// up, as Tauri stages `bundle.externalBin`. Its output is piped and, on
/// Windows, it opens no console window.
pub fn sidecar_command(program: &str) -> Result<StdCommand, String> {
    let exe = std::env::current_exe().map_err(|e| format!("No executable path: {e}"))?;
    let exe_dir = exe
        .parent()
        .ok_or_else(|| "The executable has no folder".to_string())?;
    let base = if exe_dir.ends_with("deps") {
        exe_dir.parent().unwrap_or(exe_dir)
    } else {
        exe_dir
    };
    Ok(program_command(
        &base.join(crate::process_util::exe_name(program)),
    ))
}

/// A sidecar run from an explicit path, set up as [`sidecar_command`] sets
/// up a bundled one.
pub fn program_command(path: &Path) -> StdCommand {
    let mut cmd = StdCommand::new(path);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Chosen for the app's windows; llama-server's Vulkan would read it too.
    #[cfg(target_os = "linux")]
    if crate::webkit_gpu::chosen().is_some() {
        cmd.env_remove(crate::webkit_gpu::DRI_PRIME);
    }
    crate::process_util::apply_no_window(&mut cmd);
    cmd
}

/// A running sidecar. Replaces the plugin's `CommandChild`, which cannot be
/// built from outside the plugin.
#[derive(Debug)]
pub struct SidecarChild {
    inner: Arc<SharedChild>,
    id: &'static str,
    registry: Option<PathBuf>,
    /// Held open for the child's life, as the shell plugin did: a server that
    /// reads stdin would otherwise see EOF at once.
    _stdin: Option<std::process::ChildStdin>,
}

impl SidecarChild {
    pub fn pid(&self) -> u32 {
        self.inner.id()
    }

    /// Kill the process and drop it from the orphan registry.
    pub fn kill(self) -> std::io::Result<()> {
        orphans::deregister_pid(self.registry.as_deref(), self.id, self.pid());
        self.inner.kill()
    }
}

/// Where sidecars are recorded for the launch sweep, under `data_dir`.
/// `None` degrades the sweep and never fails a spawn.
pub fn sidecar_registry_in(data_dir: &Path) -> Option<PathBuf> {
    orphans::registry_path_in(data_dir, orphans::SIDECARS).ok()
}

type SpawnJob = Box<dyn FnOnce() + Send>;

/// The one thread every sidecar is spawned from. See the module docs for why
/// it must outlive every child.
fn spawner() -> &'static mpsc::Sender<SpawnJob> {
    static SPAWNER: OnceLock<mpsc::Sender<SpawnJob>> = OnceLock::new();
    SPAWNER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SpawnJob>();
        std::thread::Builder::new()
            .name("sidecar-spawner".into())
            .spawn(move || {
                for job in rx {
                    job();
                }
            })
            .expect("could not start the sidecar spawner thread");
        tx
    })
}

/// Spawn `cmd` as the sidecar `id`, tied to our lifetime and recorded in the
/// orphan registry at `registry`.
pub fn spawn_sidecar(
    mut std_cmd: StdCommand,
    id: &'static str,
    registry: Option<PathBuf>,
) -> Result<(Receiver<SidecarEvent>, SidecarChild), String> {
    std_cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    die_with_parent(&mut std_cmd);
    let program = std_cmd.get_program().to_string_lossy().into_owned();

    let (done_tx, done_rx) = mpsc::channel();
    spawner()
        .send(Box::new(move || {
            let _ = done_tx.send(SharedChild::spawn(&mut std_cmd));
        }))
        .map_err(|_| format!("{id}: the sidecar spawner thread is gone"))?;
    let child = done_rx
        .recv()
        .map_err(|_| format!("{id}: the sidecar spawner thread is gone"))?
        .map_err(|e| format!("Failed to spawn {id}: {e}"))?;
    let stdin = child.take_stdin();
    let child = Arc::new(child);
    let pid = child.id();

    join_kill_on_close_job(pid);
    orphans::register(
        registry.as_deref(),
        RunningServer {
            id: id.to_string(),
            pid,
            started_at: crate::time_util::now_secs_u64(),
            program,
            owner: None,
        },
    );

    let (tx, rx) = channel(1);
    // Terminated must come after the last output line, so the waiter joins
    // both readers (each ends when its pipe closes) before sending it. A lock
    // the readers take inside their own threads, as the shell plugin does,
    // leaves a window: a process that exits at once can let the waiter win
    // before a reader has started, and its output then arrives after
    // Terminated or not at all (seen on CI).
    let mut readers = Vec::new();
    if let Some(out) = child.take_stdout() {
        readers.push(spawn_reader(tx.clone(), out, SidecarEvent::Stdout));
    }
    if let Some(err) = child.take_stderr() {
        readers.push(spawn_reader(tx.clone(), err, SidecarEvent::Stderr));
    }
    let waiter = child.clone();
    let reg = registry.clone();
    std::thread::spawn(move || {
        let event = match waiter.wait() {
            Ok(status) => SidecarEvent::Terminated {
                code: status.code(),
                #[cfg(unix)]
                signal: std::os::unix::process::ExitStatusExt::signal(&status),
                #[cfg(not(unix))]
                signal: None,
            },
            Err(e) => SidecarEvent::Error(e.to_string()),
        };
        orphans::deregister_pid(reg.as_deref(), id, pid);
        for reader in readers {
            let _ = reader.join();
        }
        let _ = tx.blocking_send(event);
    });

    Ok((
        rx,
        SidecarChild {
            inner: child,
            id,
            registry,
            _stdin: stdin,
        },
    ))
}

fn spawn_reader<R: std::io::Read + Send + 'static>(
    tx: Sender<SidecarEvent>,
    pipe: R,
    wrap: fn(Vec<u8>) -> SidecarEvent,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        loop {
            let mut buf = Vec::new();
            match read_line(&mut reader, &mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    if tx.blocking_send(wrap(buf)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(SidecarEvent::Error(e.to_string()));
                    break;
                }
            }
        }
    })
}

/// One line into `buf`, ending at `\n`, or at `\r` when what is buffered
/// has no `\n` (a progress bar redrawing itself), with the ending kept. `0`
/// at end of input. Tauri's `read_line`, which the shell plugin split output
/// with.
fn read_line<R: BufRead + ?Sized>(r: &mut R, buf: &mut Vec<u8>) -> std::io::Result<usize> {
    let mut read = 0;
    loop {
        let (done, used) = {
            let available = match r.fill_buf() {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let end = available
                .iter()
                .position(|&b| b == b'\n')
                .or_else(|| available.iter().position(|&b| b == b'\r'));
            match end {
                Some(i) => {
                    buf.extend_from_slice(&available[..=i]);
                    (true, i + 1)
                }
                None => {
                    buf.extend_from_slice(available);
                    (false, available.len())
                }
            }
        };
        r.consume(used);
        read += used;
        if done || used == 0 {
            return Ok(read);
        }
    }
}

/// Linux: ask the kernel to SIGTERM the child when its parent thread (the
/// spawner, which lives as long as the app) dies.
#[cfg(target_os = "linux")]
fn die_with_parent(cmd: &mut StdCommand) {
    use std::os::unix::process::CommandExt;
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: only async-signal-safe calls (prctl, getppid) between fork and
    // exec, and no allocation.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // We died between fork and prctl: the signal will never come.
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn die_with_parent(_cmd: &mut StdCommand) {}

/// Windows: put the child in the app's kill-on-close job.
#[cfg(windows)]
fn join_kill_on_close_job(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    // The handle as an integer: raw handles are not Send. Zero means the job
    // could not be made, and every spawn then relies on the sweep.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            warn!("could not create the sidecar job object");
            return 0;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const core::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            warn!("could not make the sidecar job kill on close");
            CloseHandle(job);
            return 0;
        }
        job as usize
    });
    if job == 0 {
        return;
    }
    unsafe {
        let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            warn!("could not open sidecar pid {pid} to tie it to the app");
            return;
        }
        if AssignProcessToJobObject(job as _, process) == 0 {
            warn!("could not tie sidecar pid {pid} to the app's job");
        }
        CloseHandle(process);
    }
}

#[cfg(not(windows))]
fn join_kill_on_close_job(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    /// A shell command line in the platform's own shell. `sh` and `sleep`
    /// are on GitHub's Windows runners only through Git Bash; an ordinary
    /// Windows machine has neither.
    fn shell(line: &str) -> std::process::Command {
        #[cfg(windows)]
        {
            let mut cmd = std::process::Command::new("cmd");
            cmd.args(["/C", line]);
            cmd
        }
        #[cfg(not(windows))]
        {
            let mut cmd = std::process::Command::new("sh");
            cmd.args(["-c", line]);
            cmd
        }
    }

    #[test]
    fn output_arrives_line_by_line_and_termination_comes_last() {
        let cmd = if cfg!(windows) {
            shell("echo one& echo two 1>&2& echo three& exit /b 3")
        } else {
            shell("echo one; echo two 1>&2; echo three; exit 3")
        };
        let (mut rx, _child) = spawn_std(cmd).unwrap();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let mut code = None;
        while let Some(ev) = rx.blocking_recv() {
            match ev {
                SidecarEvent::Stdout(l) => out.push(String::from_utf8_lossy(&l).trim().to_string()),
                SidecarEvent::Stderr(l) => err.push(String::from_utf8_lossy(&l).trim().to_string()),
                SidecarEvent::Terminated { code: c, .. } => {
                    code = c;
                    assert!(rx.try_recv().is_err(), "nothing after Terminated");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(out, ["one", "three"]);
        assert_eq!(err, ["two"]);
        assert_eq!(code, Some(3));
    }

    #[test]
    fn kill_stops_the_process_and_forgets_it() {
        let dir = temp_dir("sidecar_kill");
        let reg = dir.join("running.json");
        // About 30 s either way; the test kills it long before.
        let cmd = if cfg!(windows) {
            shell("ping -n 31 127.0.0.1 >nul")
        } else {
            shell("sleep 30")
        };
        let (_rx, child) = spawn_std_registered(cmd, Some(reg.clone())).unwrap();
        let pid = child.pid();
        assert_eq!(orphans::load(&reg)[0].pid, pid);
        child.kill().unwrap();
        assert!(orphans::load(&reg).is_empty());
    }

    /// The opt-in proof that matters: a sidecar whose app is SIGKILLed dies
    /// too. Re-runs this test binary as the "app" (`HARUSPEX_PDEATH_CHILD`),
    /// which spawns `sleep` through `spawn_sidecar`'s path, prints its pid and
    /// waits to be killed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_sidecar_dies_when_its_app_is_killed() {
        if std::env::var("HARUSPEX_PDEATH_CHILD").is_ok() {
            let mut cmd = std::process::Command::new("sleep");
            cmd.arg("60");
            let (_rx, child) = spawn_std(cmd).unwrap();
            println!("SLEEP_PID={}", child.pid());
            std::thread::sleep(std::time::Duration::from_secs(60));
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let mut app = std::process::Command::new(exe)
            .args([
                "--exact",
                "sidecar_process::tests::a_sidecar_dies_when_its_app_is_killed",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("HARUSPEX_PDEATH_CHILD", "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = std::io::BufRead::lines(BufReader::new(app.stdout.take().unwrap()));
        let pid: i32 = lines
            // libtest prints "test <name> ... " first, on the same line.
            .find_map(|l| {
                let l = l.ok()?;
                l[l.find("SLEEP_PID=")? + "SLEEP_PID=".len()..]
                    .trim()
                    .parse()
                    .ok()
            })
            .expect("the app printed its sidecar pid");
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "sidecar running");
        app.kill().unwrap(); // SIGKILL: no exit handler runs
        app.wait().unwrap();
        let gone = (0..50).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            // Reaped by init or a zombie of the dead app: either way not
            // running sleep any more.
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .map(|s| s.contains(") Z ") || !s.contains("(sleep)"))
                .unwrap_or(true)
        });
        assert!(gone, "sleep {pid} outlived its SIGKILLed app");
    }

    fn spawn_std(cmd: StdCommand) -> Result<(Receiver<SidecarEvent>, SidecarChild), String> {
        spawn_std_registered(cmd, None)
    }

    fn spawn_std_registered(
        cmd: StdCommand,
        registry: Option<PathBuf>,
    ) -> Result<(Receiver<SidecarEvent>, SidecarChild), String> {
        spawn_sidecar(cmd, "test-sidecar", registry)
    }

    #[test]
    fn lines_end_at_a_newline_or_else_a_carriage_return() {
        let mut r = BufReader::new(&b"one\ntwo\r\nthree"[..]);
        let mut lines = Vec::new();
        loop {
            let mut buf = Vec::new();
            if read_line(&mut r, &mut buf).unwrap() == 0 {
                break;
            }
            lines.push(String::from_utf8(buf).unwrap());
        }
        assert_eq!(lines, ["one\n", "two\r\n", "three"]);

        // A progress bar that only ever returns the carriage.
        let mut r = BufReader::new(&b"10%\r20%\r"[..]);
        let mut buf = Vec::new();
        read_line(&mut r, &mut buf).unwrap();
        assert_eq!(buf, b"10%\r");
    }

    #[test]
    fn a_sidecar_command_looks_beside_the_executable() {
        let cmd = sidecar_command("haruspex-nothing").unwrap();
        let path = PathBuf::from(cmd.get_program());
        // Beside the executable, or one folder up from a `deps` folder,
        // where cargo puts test binaries and Tauri doesn't stage sidecars.
        let exe = std::env::current_exe().unwrap();
        let exe_dir = exe.parent().unwrap();
        let expected = if exe_dir.ends_with("deps") {
            exe_dir.parent().unwrap()
        } else {
            exe_dir
        };
        assert_eq!(path.parent(), Some(expected));
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            crate::process_util::exe_name("haruspex-nothing")
        );
        assert!(spawn_sidecar(cmd, "nothing", None).is_err());
    }
}
