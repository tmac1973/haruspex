//! A sandbox for one shell command: no network, a scrubbed environment, and
//! none of the user's local sockets or credential files. Used for commands
//! that act on untrusted input (a GitHub request's fix), where the command
//! must not be able to send anything anywhere or reach the user's accounts.
//!
//! **Linux.** The command runs in new user, network, mount and PID
//! namespaces. The network namespace has only `lo`, which is brought up so
//! tests that talk to localhost still work. The mount namespace puts a fresh
//! tmpfs over `/run/user/<uid>` (the D-Bus session bus, Wayland, keyring and
//! agent sockets), `/tmp` (X11, tmux and ssh-agent sockets) and the usual
//! credential folders in `$HOME`, and `/dev/null` over credential files. The
//! PID namespace and its own `/proc` keep `/proc/<pid>/root` from reaching
//! back into the user's other processes. Those mounts are locked to the
//! command: it has no capabilities after exec, and a nested namespace can't
//! peel them off.
//!
//! The memory limit's `systemd-run --scope` (`command_scope.rs`) needs the
//! session bus, so it has to run outside the sandbox. The app therefore
//! starts itself with [`HELPER_FLAG`]: `systemd-run` execs that, and it sets
//! up the namespaces and execs the command ([`helper_main`]). Tests can't
//! exec the app, so they enter the same namespaces from a `pre_exec` hook.
//!
//! **macOS.** The command runs under `sandbox-exec`, with a profile that
//! denies the network (localhost aside), Unix sockets outside the working
//! folder, the Mach services that open URLs, read the pasteboard or the
//! keychain, or send AppleEvents, and reads of the credential folders.
//!
//! **Windows.** The command runs in an AppContainer of its own working
//! folder's, with no network capability, through the same helper as Python
//! (`python_container.rs`, `--command`). It reads and writes its folder (and
//! the git data of a worktree), and the user's toolchains and their caches
//! through a capability every command container holds; nothing else of the
//! user's. The toolchains' credential files are denied. Unlike Linux and
//! macOS, it can't reach another program on localhost: an AppContainer is
//! shut out of loopback, and only an administrator can exempt one.
//!
//! **WSL** has none: [`CommandSandbox::NoNetwork`] refuses to run there.
//!
//! **Python** ([`sandboxed_python`]) runs the model's own code, so on Linux
//! it gets more than a list of things hidden: a view of the disk with only
//! its working folder, its scratch folder and Python itself in it, read-only
//! outside the first two (`python_confine.rs`).
//!
//! The environment is cut to [`KEPT_VARS`] (and `LC_*`) everywhere, and
//! anything that looks like a secret is dropped even if a later list keeps it.

use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
#[path = "python_confine.rs"]
mod confine;

/// Puts PowerShell in its process's folder when it didn't start there. In
/// the Windows network sandbox (an AppContainer) PowerShell can't read the
/// volume's root, so it can't make the folder its location: it starts at
/// `C:\`, where every program it runs fails with "Cannot find drive", and a
/// relative path misses. A drive rooted at the folder works (wintest). Out
/// of the sandbox the two agree and nothing happens.
pub const POWERSHELL_LOCATION: &str = "try {
  $__hx_here = [Environment]::CurrentDirectory
  if ((Get-Location).ProviderPath.TrimEnd('\\') -ne $__hx_here.TrimEnd('\\')) {
    try { Set-Location -LiteralPath $__hx_here -ErrorAction Stop }
    catch {
      New-PSDrive -Name Work -PSProvider FileSystem -Root $__hx_here -Scope Global -ErrorAction Stop | Out-Null
      Set-Location Work:\\ -ErrorAction Stop
    }
  }
  Remove-Variable __hx_here
} catch {}";

/// How to confine a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub enum CommandSandbox {
    /// No network but localhost, a scrubbed environment, no local sockets
    /// or credential files.
    NoNetwork,
}

/// Whether [`CommandSandbox::NoNetwork`] works on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct SandboxProbe {
    pub available: bool,
    /// Why not, in a sentence; null when it is available.
    pub reason: Option<String>,
    /// Windows: folders the sandbox needs and can't reach, which only an
    /// administrator can open to it ([`command_sandbox_grant_toolchains`]):
    /// toolchain folders on `PATH` whose installer left AppContainers out
    /// (Node's does), and the folders above the user's profile, whose
    /// attributes Node reads for every path (`C:\`, `C:\Users`). Empty
    /// elsewhere.
    pub blocked: Vec<String>,
}

/// The app's first argument when it is started as the sandbox's helper.
pub const HELPER_FLAG: &str = "--haruspex-command-sandbox";

/// The app's first argument when it is started, as an administrator, to let
/// the sandbox read toolchain folders (the rest of its arguments).
pub const GRANT_FLAG: &str = "--haruspex-grant-toolchains";

// ── The environment ─────────────────────────────────────────────────────

/// The variables a sandboxed command keeps, besides `LC_*`.
const KEPT_VARS: [&str; 15] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "LANG",
    "TZ",
    "TMPDIR",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "NVM_DIR",
    "GOPATH",
    "GOROOT",
    "JAVA_HOME",
];

/// Parts of a name that mark a secret, whatever the lists above say.
const SECRET_PARTS: [&str; 4] = ["TOKEN", "KEY", "SECRET", "PASSWORD"];
/// Agent sockets: a way to sign or decrypt as the user.
const AGENT_VARS: [&str; 2] = ["SSH_AUTH_SOCK", "GPG_AGENT_INFO"];

/// Whether a sandboxed command keeps the variable `name`.
fn kept(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let secret = SECRET_PARTS.iter().any(|p| upper.contains(p))
        || AGENT_VARS.contains(&upper.as_str())
        || upper.starts_with("GITHUB_");
    // Windows writes `Path`, and its names are case-insensitive.
    let listed = if cfg!(windows) {
        KEPT_VARS.iter().any(|k| k.eq_ignore_ascii_case(name))
    } else {
        KEPT_VARS.contains(&name)
    };
    !secret && (listed || name.starts_with("LC_"))
}

/// `vars` cut to what a sandboxed command keeps, with the AppImage's own
/// entries taken out of the path lists (`env_util::child_env_fixes`).
pub fn scrubbed_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    // Changed again below, on Linux only.
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut out: Vec<(OsString, OsString)> = vars
        .into_iter()
        .filter(|(k, _)| k.to_str().is_some_and(kept))
        .collect();
    #[cfg(target_os = "linux")]
    for fix in crate::env_util::child_env_fixes() {
        match fix {
            crate::env_util::EnvFix::Remove(var) => out.retain(|(k, _)| k != var.as_str()),
            crate::env_util::EnvFix::Set(var, value) if kept(&var) => {
                out.retain(|(k, _)| k != var.as_str());
                out.push((var.into(), value.into()));
            }
            crate::env_util::EnvFix::Set(..) => {}
        }
    }
    out
}

/// The app's environment with `cmd`'s own changes on top.
fn merged_env(cmd: &std::process::Command) -> Vec<(OsString, OsString)> {
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    for (k, v) in cmd.get_envs() {
        vars.retain(|(name, _)| name != k);
        if let Some(v) = v {
            vars.push((k.to_os_string(), v.to_os_string()));
        }
    }
    vars
}

// ── What is hidden ──────────────────────────────────────────────────────

/// Credential folders under `$HOME`, hidden behind an empty tmpfs.
#[cfg(unix)]
const HOME_DIRS: [&str; 24] = [
    ".ssh",
    ".gnupg",
    ".1password",
    ".config/1Password",
    ".config/op",
    ".config/gh",
    ".config/hub",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".kube",
    ".docker",
    ".password-store",
    ".local/share/keyrings",
    ".local/share/kwalletd",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".var/app",
    // Haruspex's own data: settings, its encrypted key file, chats.
    ".local/share/com.haruspex.app",
    ".config/com.haruspex.app",
    "Library/Keychains",
    "Library/Application Support/com.haruspex.app",
];

/// Credential files under `$HOME`, hidden behind `/dev/null`.
#[cfg(unix)]
const HOME_FILES: [&str; 8] = [
    ".netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".Xauthority",
    ".ICEauthority",
];

/// One thing a sandboxed command can't see.
#[cfg(target_os = "linux")]
#[derive(Clone, Debug, PartialEq, Eq)]
enum Hide {
    /// A folder, behind an empty tmpfs.
    Dir(PathBuf),
    /// A file or socket, behind `/dev/null`.
    File(PathBuf),
}

/// What to hide for a command run in `cwd` by user `uid`. Nothing that holds
/// `cwd` is hidden, so a command whose folder is under `/tmp` still sees
/// it; `/tmp`'s socket folders are hidden one by one instead.
#[cfg(all(target_os = "linux", test))]
fn hides(uid: u32, home: Option<&Path>, cwd: &Path) -> Vec<Hide> {
    hides_keeping(uid, home, &[cwd], &[])
}

/// What to hide for a command while preserving every path in `keep_paths`
/// (e.g. both `cwd` and Python's `scratch` dir when either lives under `/tmp`).
/// `also_hide` adds folders to the fixed list: the running app's own, which
/// are not at the released app's paths in a dev or test build.
///
/// A folder that holds a kept path is not hidden, so a caller that must hide
/// one checks its kept paths first (see [`sandboxed_python`]).
#[cfg(target_os = "linux")]
fn hides_keeping(
    uid: u32,
    home: Option<&Path>,
    keep_paths: &[&Path],
    also_hide: &[PathBuf],
) -> Vec<Hide> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    let mut add = |path: PathBuf| {
        if keep_paths.iter().any(|k| k.starts_with(&path)) {
            return;
        }
        match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() => out.push(Hide::Dir(path)),
            Ok(_) => out.push(Hide::File(path)),
            Err(_) => {}
        }
    };
    add(PathBuf::from(format!("/run/user/{uid}")));
    add(PathBuf::from("/run/dbus"));
    add(PathBuf::from("/run/docker.sock"));
    add(PathBuf::from("/run/podman"));
    let tmp = Path::new("/tmp");
    if keep_paths.iter().any(|k| k.starts_with(tmp)) {
        for name in [".X11-unix", ".ICE-unix", &format!("tmux-{uid}")] {
            add(tmp.join(name));
        }
        if let Ok(entries) = std::fs::read_dir(tmp) {
            for e in entries.flatten() {
                let ours = e.metadata().is_ok_and(|m| m.uid() == uid);
                if ours && e.file_name().to_string_lossy().starts_with("ssh-") {
                    add(e.path());
                }
            }
        }
    } else {
        add(tmp.to_path_buf());
    }
    if let Some(home) = home {
        for dir in HOME_DIRS {
            add(home.join(dir));
        }
        for file in HOME_FILES {
            add(home.join(file));
        }
    }
    for dir in also_hide {
        add(dir.clone());
    }
    out
}

// ── Linux: entering the namespaces ──────────────────────────────────────

/// Everything entering the sandbox needs, made before any fork so the part
/// after it allocates nothing.
#[cfg(target_os = "linux")]
struct Prepared {
    uid_map: Vec<u8>,
    gid_map: Vec<u8>,
    /// `(path, is a folder)`.
    hides: Vec<(std::ffi::CString, bool)>,
    /// For Python: the whole view of the disk, built in place of `hides`.
    confinement: Option<confine::Confinement>,
}

#[cfg(target_os = "linux")]
fn prepare(home: Option<&Path>, cwd: &Path) -> Prepared {
    prepare_keeping(home, &[cwd], &[])
}

/// This process's user and group ids.
#[cfg(target_os = "linux")]
fn ids() -> (u32, u32) {
    // SAFETY: getuid and getgid can't fail.
    unsafe { (libc::getuid(), libc::getgid()) }
}

#[cfg(target_os = "linux")]
fn prepare_keeping(home: Option<&Path>, keep_paths: &[&Path], also_hide: &[PathBuf]) -> Prepared {
    use std::os::unix::ffi::OsStrExt;
    let (uid, gid) = ids();
    let hides = hides_keeping(uid, home, keep_paths, also_hide)
        .into_iter()
        .filter_map(|h| {
            let (path, dir) = match h {
                Hide::Dir(p) => (p, true),
                Hide::File(p) => (p, false),
            };
            std::ffi::CString::new(path.as_os_str().as_bytes())
                .ok()
                .map(|c| (c, dir))
        })
        .collect();
    Prepared {
        uid_map: format!("{uid} {uid} 1\n").into_bytes(),
        gid_map: format!("{gid} {gid} 1\n").into_bytes(),
        hides,
        confinement: None,
    }
}

/// A step that failed, and how.
#[cfg(target_os = "linux")]
struct Failure {
    step: &'static str,
    error: std::io::Error,
}

#[cfg(target_os = "linux")]
impl Failure {
    fn last(step: &'static str) -> Self {
        Failure {
            step,
            error: std::io::Error::last_os_error(),
        }
    }

    fn message(&self) -> String {
        self.message_for("Network sandbox")
    }

    /// The error for a `pre_exec` hook to return. std hands the parent only
    /// a hook's errno, and makes one it can't find EINVAL, so a message in
    /// the error never arrives and a made-up error looks like a bad argument.
    fn errno(&self) -> std::io::Error {
        std::io::Error::from_raw_os_error(self.error.raw_os_error().unwrap_or(libc::EIO))
    }

    /// The failure as a sentence about `sandbox` ("Python's sandbox").
    fn message_for(&self, sandbox: &str) -> String {
        format!("{sandbox}: couldn't {}: {}", self.step, self.error)
    }
}

#[cfg(target_os = "linux")]
unsafe fn write_file(path: &std::ffi::CStr, bytes: &[u8]) -> std::io::Result<()> {
    let fd = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let n = libc::write(fd, bytes.as_ptr().cast(), bytes.len());
    let err = std::io::Error::last_os_error();
    libc::close(fd);
    if n == bytes.len() as isize {
        Ok(())
    } else {
        Err(err)
    }
}

#[cfg(target_os = "linux")]
unsafe fn loopback_up() -> std::io::Result<()> {
    let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut ifr: libc::ifreq = std::mem::zeroed();
    for (i, b) in b"lo".iter().enumerate() {
        ifr.ifr_name[i] = *b as libc::c_char;
    }
    let mut ok = libc::ioctl(fd, libc::SIOCGIFFLAGS as _, &mut ifr) == 0;
    if ok {
        ifr.ifr_ifru.ifru_flags |= libc::IFF_UP as libc::c_short;
        ok = libc::ioctl(fd, libc::SIOCSIFFLAGS as _, &ifr) == 0;
    }
    let err = std::io::Error::last_os_error();
    libc::close(fd);
    if ok {
        Ok(())
    } else {
        Err(err)
    }
}

/// Enter the namespaces and hide what `p` lists. The caller must be single
/// threaded (a new user namespace refuses anything else): the helper at
/// start-up, or a child between fork and exec.
#[cfg(target_os = "linux")]
unsafe fn enter(p: &Prepared) -> Result<(), Failure> {
    enter_with_net(p, true)
}

#[cfg(target_os = "linux")]
unsafe fn enter_with_net(p: &Prepared, isolate_network: bool) -> Result<(), Failure> {
    let mut flags = libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWPID;
    if isolate_network {
        flags |= libc::CLONE_NEWNET;
    }
    if libc::unshare(flags) != 0 {
        return Err(Failure::last("make its namespaces"));
    }
    // Absent before Linux 3.19, where gid_map needs no "deny" first.
    if let Err(error) = write_file(c"/proc/self/setgroups", b"deny") {
        if error.raw_os_error() != Some(libc::ENOENT) {
            return Err(Failure {
                step: "turn off setgroups",
                error,
            });
        }
    }
    if let Err(error) = write_file(c"/proc/self/uid_map", &p.uid_map) {
        return Err(Failure {
            step: "map its user id",
            error,
        });
    }
    if let Err(error) = write_file(c"/proc/self/gid_map", &p.gid_map) {
        return Err(Failure {
            step: "map its group id",
            error,
        });
    }
    let none = std::ptr::null();
    if libc::mount(
        none,
        c"/".as_ptr(),
        none,
        libc::MS_REC | libc::MS_PRIVATE,
        none.cast(),
    ) != 0
    {
        return Err(Failure::last("make its mounts private"));
    }
    if let Some(confinement) = &p.confinement {
        confine::apply(confinement)?;
    }
    for (path, dir) in &p.hides {
        let done = if *dir {
            libc::mount(
                c"tmpfs".as_ptr(),
                path.as_ptr(),
                c"tmpfs".as_ptr(),
                libc::MS_NOSUID | libc::MS_NODEV,
                c"mode=0700".as_ptr().cast(),
            )
        } else {
            libc::mount(
                c"/dev/null".as_ptr(),
                path.as_ptr(),
                none,
                libc::MS_BIND,
                none.cast(),
            )
        };
        if done != 0 {
            return Err(Failure::last(if *dir {
                "hide a private folder"
            } else {
                "hide a private file"
            }));
        }
    }
    if isolate_network {
        if let Err(error) = loopback_up() {
            return Err(Failure {
                step: "bring up loopback",
                error,
            });
        }
    }
    Ok(())
}

/// Fork into the new PID namespace. Returns in the child, the namespace's
/// first process, once its `/proc` is mounted; the parent waits for it and
/// ends the way it did, so the caller sees the command's own exit.
#[cfg(target_os = "linux")]
unsafe fn become_init() -> Result<(), Failure> {
    let pid = libc::fork();
    if pid < 0 {
        return Err(Failure::last("start its first process"));
    }
    if pid == 0 {
        // Ends with the parent, so a kill of either ends both.
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
        let none = std::ptr::null();
        let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
        if libc::mount(
            c"proc".as_ptr(),
            c"/proc".as_ptr(),
            c"proc".as_ptr(),
            flags,
            none,
        ) != 0
        {
            return Err(Failure::last("mount its /proc"));
        }
        return Ok(());
    }
    // Only the child's error report and its pipes are wanted from here on;
    // an inherited fd held open here would keep a reader waiting.
    if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) != 0 {
        for fd in 3..1024 {
            libc::close(fd);
        }
    }
    let mut status = 0;
    while libc::waitpid(pid, &mut status, 0) < 0 {
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            libc::_exit(125);
        }
    }
    if libc::WIFSIGNALED(status) {
        let sig = libc::WTERMSIG(status);
        libc::signal(sig, libc::SIG_DFL);
        libc::kill(libc::getpid(), sig);
        libc::_exit(128 + sig);
    }
    libc::_exit(libc::WEXITSTATUS(status));
}

/// The app started as the sandbox's helper: `args` is `-- program args…`.
/// Run as the sandbox's helper and never return, when this process was
/// started as one (its first argument is [`HELPER_FLAG`]); otherwise do
/// nothing. A binary that runs commands in the sandbox (the app, the server)
/// calls it first thing in `main`: a new user namespace needs a single
/// thread, and on Windows the helper starts Python or a command in its
/// AppContainer.
pub fn run_helper_if_asked() {
    #[cfg(any(target_os = "linux", windows))]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(HELPER_FLAG)) {
        helper_entry();
    }
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(GRANT_FLAG)) {
        grant_entry();
    }
}

/// The test binary has a `main` of its own, so it becomes the helper before
/// that: tests confine a command as the server does.
#[cfg(all(test, target_os = "linux"))]
#[used]
#[link_section = ".init_array"]
static HELPER_IN_TESTS: extern "C" fn() = {
    extern "C" fn start() {
        run_helper_if_asked();
    }
    start
};

/// The elevated run [`command_sandbox_grant_toolchains`] starts. For the
/// toolchain capability: read on each folder named inside Program Files,
/// and its own attributes on a drive's root or the profiles folder. Any
/// other folder is refused. Exits 0, 1 when a grant failed, or 2 when a
/// folder was refused (and nothing was granted).
#[cfg(windows)]
fn grant_entry() -> ! {
    use crate::python_container::{grant_sandbox_read, grant_sandbox_see};
    let folders: Vec<PathBuf> = std::env::args_os().skip(2).map(PathBuf::from).collect();
    let get = |name: &str| std::env::var_os(name);
    let fits = |f: &PathBuf| f.is_dir() && (grantable(f, get) || see_grantable(f, get));
    if folders.is_empty() || !folders.iter().all(fits) {
        std::process::exit(2);
    }
    let failed = folders
        .iter()
        .filter(|f| {
            if grantable(f, get) {
                grant_sandbox_read(f).is_err()
            } else {
                grant_sandbox_see(f).is_err()
            }
        })
        .count();
    std::process::exit(if failed == 0 { 0 } else { 1 });
}

/// The helper's work, for the arguments after [`HELPER_FLAG`].
#[cfg(target_os = "linux")]
fn helper_entry() -> ! {
    helper_main(std::env::args_os().skip(2).collect())
}

/// The Windows helper (see `python_container`): `--python` starts Python in
/// its AppContainer, `--command` a command in the network sandbox's, and
/// either exits with its code.
#[cfg(windows)]
fn helper_entry() -> ! {
    use crate::python_container::Kind;
    let mut args = std::env::args_os().skip(2);
    let kind = match args.next().as_deref().and_then(|a| a.to_str()) {
        Some(flag) if flag == Kind::Python.flag() => Kind::Python,
        Some(flag) if flag == Kind::Command.flag() => Kind::Command,
        _ => {
            eprintln!("Haruspex's sandbox: the helper needs --python or --command.");
            std::process::exit(125);
        }
    };
    crate::python_container::helper_main(kind, args.collect())
}

/// Enters the sandbox and execs the program with the scrubbed environment;
/// never returns. Run from `main` before anything else starts a thread.
/// Arguments that start with [`CONFINE_FLAG`] ask for a confined terminal
/// instead ([`confined_main`]).
#[cfg(target_os = "linux")]
pub fn helper_main(args: Vec<OsString>) -> ! {
    use std::io::Write;
    use std::os::unix::process::CommandExt;
    if args.first().is_some_and(|a| a == CONFINE_FLAG) {
        confined_main(args.into_iter().skip(1).collect());
    }
    let mut args = args.into_iter().skip_while(|a| a == "--");
    let Some(program) = args.next() else {
        let _ = writeln!(std::io::stderr(), "Network sandbox: no command to run.");
        std::process::exit(125);
    };
    let env = scrubbed_env(std::env::vars_os());
    let home = env
        .iter()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| PathBuf::from(v));
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let prepared = prepare(home.as_deref(), &cwd);
    // SAFETY: nothing else runs in this process yet.
    if let Err(f) = unsafe { enter(&prepared).and_then(|()| become_init()) } {
        let _ = writeln!(std::io::stderr(), "{}", f.message());
        std::process::exit(125);
    }
    let error = std::process::Command::new(&program)
        .args(args)
        .env_clear()
        .envs(env)
        .exec();
    let _ = writeln!(
        std::io::stderr(),
        "Network sandbox: couldn't run {}: {error}",
        program.to_string_lossy()
    );
    std::process::exit(127);
}

// ── A confined terminal ─────────────────────────────────────────────────

/// After [`HELPER_FLAG`]: the helper confines a terminal's shell
/// ([`confined_launcher`]) rather than sandboxing a command.
pub const CONFINE_FLAG: &str = "--confine";

/// [`Confine`]'s flag for no network.
#[cfg(any(target_os = "linux", test))]
const NO_NETWORK_FLAG: &str = "--no-net";

/// [`Confine`]'s flag for a variable the helper keeps.
#[cfg(any(target_os = "linux", test))]
const KEEP_ENV_FLAG: &str = "--keep-env";

/// What a confined terminal may reach on disk: a server user's terminal
/// that isn't the server's own (`TerminalKind::Confined`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Confine {
    /// Read and written: the user's folders. The first is where it starts.
    pub writable: Vec<PathBuf>,
    /// Only read: the shell integration's files.
    pub readable: Vec<PathBuf>,
    /// Never seen: the server's own data.
    pub hidden: Vec<PathBuf>,
    /// The server account's own home folder, covered whole.
    pub home: Option<PathBuf>,
    /// Cut off from the network too (a job's checks): a terminal and an
    /// agent's command keep it.
    pub no_network: bool,
    /// Variables the caller set on purpose that the helper keeps besides
    /// [`scrubbed_env`]'s (a terminal's `COLORTERM`, a command's `EMAIL`).
    /// The helper scrubs the rest itself, since `systemd-run`, when it
    /// wraps the helper, hands it the server's own environment.
    pub keep_env: Vec<String>,
}

// Only the Linux launcher and helper (and the tests) read or write these.
#[cfg(any(target_os = "linux", test))]
impl Confine {
    fn to_args(&self) -> Vec<OsString> {
        let mut out = vec![OsString::from(CONFINE_FLAG)];
        let mut add = |flag: &str, paths: &[PathBuf]| {
            for path in paths {
                out.push(flag.into());
                out.push(path.into());
            }
        };
        add("--write", &self.writable);
        add("--read", &self.readable);
        add("--hide", &self.hidden);
        add("--home", self.home.as_slice());
        if self.no_network {
            out.push(NO_NETWORK_FLAG.into());
        }
        for name in &self.keep_env {
            out.push(KEEP_ENV_FLAG.into());
            out.push(name.into());
        }
        out.push("--".into());
        out
    }

    /// The arguments [`Self::to_args`] made, and the program's after `--`.
    fn from_args(args: Vec<OsString>) -> Result<(Self, Vec<OsString>), String> {
        let mut out = Self::default();
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            if flag == "--" {
                return Ok((out, args.collect()));
            }
            if flag == NO_NETWORK_FLAG {
                out.no_network = true;
                continue;
            }
            if flag == KEEP_ENV_FLAG {
                let name = args
                    .next()
                    .and_then(|n| n.into_string().ok())
                    .ok_or_else(|| format!("{KEEP_ENV_FLAG} needs a variable's name"))?;
                out.keep_env.push(name);
                continue;
            }
            let value = PathBuf::from(
                args.next()
                    .ok_or_else(|| format!("{} needs a folder", flag.to_string_lossy()))?,
            );
            match flag.to_str() {
                Some("--write") => out.writable.push(value),
                Some("--read") => out.readable.push(value),
                Some("--hide") => out.hidden.push(value),
                Some("--home") => out.home = Some(value),
                _ => return Err(format!("unknown option {}", flag.to_string_lossy())),
            }
        }
        Err("no program to run".into())
    }
}

/// The program and the first arguments that start a shell confined to
/// `confine`: this binary again, as the sandbox's helper. The shell and its
/// own arguments follow them. The shell keeps the network: it is a person's
/// terminal, who clones and installs things. What it sees of the disk is
/// Python's view (`python_confine.rs`): the system read-only, its folders
/// writable, and the home folder, other disks, `/srv`, `/tmp` and the
/// server's data gone.
#[cfg(target_os = "linux")]
pub fn confined_launcher(confine: &Confine) -> Result<(PathBuf, Vec<OsString>), String> {
    if confine.writable.is_empty() {
        return Err("A confined terminal needs a folder to work in".into());
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("The terminal's sandbox can't find Haruspex itself: {e}"))?;
    let mut args = vec![OsString::from(HELPER_FLAG)];
    args.extend(confine.to_args());
    Ok((exe, args))
}

#[cfg(test)]
mod confine_args_tests {
    use super::*;

    /// What the terminal hands the helper is what the helper reads back,
    /// with the shell's own arguments after `--` untouched.
    #[test]
    fn a_confined_terminals_folders_reach_the_helper() {
        let confine = Confine {
            writable: vec!["/srv/haruspex/bob".into(), "/srv/x y".into()],
            readable: vec!["/opt/haruspex/shell-integration".into()],
            hidden: vec!["/var/lib/haruspex-server".into()],
            home: Some("/var/lib/haruspex-server".into()),
            no_network: false,
            keep_env: vec!["COLORTERM".into()],
        };
        let mut args = confine.to_args();
        assert_eq!(args[0], CONFINE_FLAG);
        args.remove(0);
        args.extend(["/bin/bash".into(), "--rcfile".into(), "--write".into()]);
        let (back, rest) = Confine::from_args(args).unwrap();
        assert_eq!(back, confine);
        assert_eq!(
            rest,
            vec![
                OsString::from("/bin/bash"),
                "--rcfile".into(),
                "--write".into()
            ]
        );
        let cut_off = Confine {
            no_network: true,
            ..confine
        };
        let mut args = cut_off.to_args()[1..].to_vec();
        args.push("sh".into());
        assert_eq!(Confine::from_args(args).unwrap().0, cut_off);
        assert!(Confine::from_args(vec!["--write".into()]).is_err());
        assert!(Confine::from_args(vec!["--nope".into(), "x".into(), "--".into()]).is_err());
        assert!(Confine::from_args(vec!["--write".into(), "/a".into()]).is_err());
    }

    /// Inside a memory scope the helper gets systemd-run's environment, the
    /// server's whole one: it keeps only a sandboxed command's variables and
    /// the ones its caller named.
    #[test]
    fn a_confined_helper_keeps_only_what_it_was_told_to() {
        let vars: Vec<(OsString, OsString)> = [
            ("PATH", "/usr/bin"),
            ("HOME", "/srv/haruspex/bob"),
            ("API_TOKEN", "hunter2"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("COLORTERM", "truecolor"),
            ("EMAIL", "bob@haruspex.invalid"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        let env = helper_env(vars, &["COLORTERM".into(), "ZDOTDIR".into()]);
        let names: Vec<&str> = env.iter().filter_map(|(k, _)| k.to_str()).collect();
        assert!(names.contains(&"PATH") && names.contains(&"HOME"));
        assert!(names.contains(&"COLORTERM"));
        for gone in [
            "API_TOKEN",
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
            "EMAIL",
        ] {
            assert!(!names.contains(&gone), "{gone} reached the shell");
        }
    }

    /// A server user's command runs as this binary's helper, confined, with
    /// its own program and arguments after `--`, its folder as its home and
    /// no secret from the server's environment.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_confined_command_runs_through_the_helper_without_the_servers_secrets() {
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c")
            .arg("make test")
            .env("HOME", "/var/lib/haruspex-server")
            .env("API_TOKEN", "hunter2")
            .env("LANG", "C.UTF-8");
        let confine = Confine {
            writable: vec!["/srv/haruspex/bob".into()],
            readable: Vec::new(),
            hidden: vec!["/var/lib/haruspex-server".into()],
            home: Some("/var/lib/haruspex-server".into()),
            no_network: false,
            keep_env: Vec::new(),
        };
        let out = confined(cmd, &confine).unwrap();
        let std_out = out.as_std();
        assert_eq!(std_out.get_program(), std::env::current_exe().unwrap());
        let args: Vec<&std::ffi::OsStr> = std_out.get_args().collect();
        assert_eq!(args[0], HELPER_FLAG);
        assert_eq!(args[1], CONFINE_FLAG);
        let dash = args.iter().position(|a| *a == "--").unwrap();
        assert_eq!(&args[dash + 1..], ["sh", "-c", "make test"]);
        let env: std::collections::HashMap<_, _> = std_out
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_os_string(), v?.to_os_string())))
            .collect();
        assert_eq!(
            env.get(std::ffi::OsStr::new("HOME")).unwrap(),
            "/srv/haruspex/bob"
        );
        assert_eq!(env.get(std::ffi::OsStr::new("LANG")).unwrap(), "C.UTF-8");
        assert_eq!(
            env.get(std::ffi::OsStr::new("EMAIL")).unwrap(),
            "bob@haruspex.invalid"
        );
        assert!(!env.contains_key(std::ffi::OsStr::new("API_TOKEN")));
    }

    /// Their folders, and the worktree folder beside one when it is there.
    #[test]
    fn a_users_folders_take_their_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::create_dir_all(dir.path().join("a-worktrees")).unwrap();
        assert_eq!(
            with_worktrees(&[a.clone(), b.clone()]),
            vec![a, b, dir.path().join("a-worktrees")]
        );
    }
}

/// A server user's folders, and the `<folder>-worktrees` beside each that
/// exists, where Code puts a repository's worktrees: what their terminal and
/// commands may write.
pub fn with_worktrees(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = folders.to_vec();
    for folder in folders {
        let mut name = folder.as_os_str().to_os_string();
        name.push("-worktrees");
        let worktrees = PathBuf::from(name);
        if worktrees.is_dir() {
            out.push(worktrees);
        }
    }
    out
}

/// `cmd`, a command about to run, made to run confined to `confine`'s
/// folders as [`confined_launcher`]'s shell is: the agent's `run_command`
/// for a server user who isn't an admin. Its environment is scrubbed (as
/// the network sandbox's is) and its home is the first folder. Its cwd,
/// stdio and process group are the caller's to set on the result.
pub fn confined(
    cmd: tokio::process::Command,
    confine: &Confine,
) -> Result<tokio::process::Command, String> {
    let mut confine = confine.clone();
    confine.keep_env.push("EMAIL".into());
    let (exe, launcher) = confined_launcher(&confine)?;
    let std_cmd = cmd.as_std();
    let mut env: Vec<(OsString, OsString)> = scrubbed_env(merged_env(std_cmd))
        .into_iter()
        .filter(|(k, _)| k != "HOME")
        .collect();
    env.push(("HOME".into(), confine.writable[0].clone().into()));
    // The server account's git config is out of sight, and git won't
    // commit with no email: give it one, named after the user's folder.
    // git takes `EMAIL` only when no `user.email` is set, so one the user
    // sets (in their folder's `.gitconfig`) wins.
    if !env.iter().any(|(k, _)| k == "EMAIL") {
        if let Some(name) = confine.writable[0].file_name() {
            let mut email = name.to_os_string();
            email.push("@haruspex.invalid");
            env.push(("EMAIL".into(), email));
        }
    }
    let mut out = tokio::process::Command::new(exe);
    out.args(launcher)
        .arg(std_cmd.get_program())
        .args(std_cmd.get_args())
        .env_clear()
        .envs(env);
    Ok(out)
}

#[cfg(not(target_os = "linux"))]
pub fn confined_launcher(_confine: &Confine) -> Result<(PathBuf, Vec<OsString>), String> {
    Err("A confined terminal needs Linux.".into())
}

/// What a confined helper's program gets of `vars`: what a sandboxed command
/// keeps, and the variables in `keep`.
#[cfg(any(target_os = "linux", test))]
fn helper_env(vars: Vec<(OsString, OsString)>, keep: &[String]) -> Vec<(OsString, OsString)> {
    let mut env = scrubbed_env(vars.iter().cloned());
    for name in keep {
        if let Some((_, value)) = vars.iter().find(|(k, _)| k == name.as_str()) {
            env.retain(|(k, _)| k != name.as_str());
            env.push((name.into(), value.clone()));
        }
    }
    env
}

/// The helper's confined terminal: builds the view of the disk, enters it
/// with the network kept, and execs the shell with the environment it was
/// given (the terminal already set it). Never returns.
#[cfg(target_os = "linux")]
fn confined_main(args: Vec<OsString>) -> ! {
    use std::io::Write;
    use std::os::unix::process::CommandExt;
    let fail = |message: String| -> ! {
        let _ = writeln!(std::io::stderr(), "The terminal's sandbox: {message}");
        std::process::exit(125);
    };
    let (confine, rest) = Confine::from_args(args).unwrap_or_else(|e| fail(e));
    let mut rest = rest.into_iter();
    let program = rest
        .next()
        .unwrap_or_else(|| fail("no shell to run".into()));
    let canonical = |p: &PathBuf| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
    let writable: Vec<PathBuf> = confine.writable.iter().map(canonical).collect();
    let hidden: Vec<PathBuf> = confine.hidden.iter().map(canonical).collect();
    if let Some(dir) = writable
        .iter()
        .find(|w| hidden.iter().any(|h| w.starts_with(h)))
    {
        fail(format!("{} is inside the server's own data", dir.display()));
    }
    let home = confine.home.as_ref().map(canonical);
    let under_home = |names: &[&str]| -> Vec<PathBuf> {
        home.as_ref()
            .map(|home| names.iter().map(|name| home.join(name)).collect())
            .unwrap_or_default()
    };
    let (uid, gid) = ids();
    let cwd = std::env::current_dir()
        .ok()
        .filter(|cwd| writable.iter().any(|w| cwd.starts_with(w)))
        .unwrap_or_else(|| writable[0].clone());
    let reach = confine::Reach {
        home: home.clone(),
        uid,
        writable,
        readable: confine.readable.iter().map(canonical).collect(),
        private_dirs: hidden,
        private_home_dirs: under_home(&HOME_DIRS),
        private_files: under_home(&HOME_FILES),
        links: Vec::new(),
        cwd: cwd.clone(),
    };
    let confinement = confine::plan(&reach).unwrap_or_else(|e| fail(e));
    let prepared = Prepared {
        uid_map: format!("{uid} {uid} 1\n").into_bytes(),
        gid_map: format!("{gid} {gid} 1\n").into_bytes(),
        hides: Vec::new(),
        confinement: Some(confinement),
    };
    // SAFETY: nothing else runs in this process yet.
    let isolate = confine.no_network;
    if let Err(f) = unsafe { enter_with_net(&prepared, isolate).and_then(|()| become_init()) } {
        fail(f.message());
    }
    let _ = std::env::set_current_dir(&cwd);
    // What reaches the shell is what a sandboxed command keeps, and what the
    // caller named: systemd-run, when it wraps this, passes on the server's
    // whole environment.
    let env = helper_env(std::env::vars_os().collect(), &confine.keep_env);
    let error = std::process::Command::new(&program)
        .args(rest)
        .env_clear()
        .envs(env)
        .exec();
    fail(format!(
        "couldn't run {}: {error}",
        program.to_string_lossy()
    ))
}

// ── Wrapping a command ──────────────────────────────────────────────────

/// macOS's profile: `CWD` and `HOME` come in as parameters, so no path is
/// quoted into it.
#[cfg(target_os = "macos")]
fn macos_profile() -> String {
    let home = |rel: &str| format!("(subpath (string-append (param \"HOME\") \"/{rel}\"))");
    let dirs: Vec<String> = HOME_DIRS.iter().map(|d| home(d)).collect();
    let files: Vec<String> = HOME_FILES
        .iter()
        .map(|f| format!("(literal (string-append (param \"HOME\") \"/{f}\"))"))
        .collect();
    let services = [
        "com.apple.coreservices.launchservicesd",
        "com.apple.lsd.open",
        "com.apple.lsd.mapdb",
        "com.apple.coreservices.appleevents",
        "com.apple.pasteboard.1",
        "com.apple.SecurityServer",
        "com.apple.securityd.xpc",
        "com.apple.security.agent",
    ]
    .map(|s| format!("(global-name \"{s}\")"))
    .join(" ");
    format!(
        "(version 1)\n\
         (allow default)\n\
         (deny network*)\n\
         (allow network* (local ip \"localhost:*\") (remote ip \"localhost:*\"))\n\
         (allow network* (local unix-socket (subpath (param \"CWD\"))) (remote unix-socket (subpath (param \"CWD\"))))\n\
         (deny mach-lookup {services})\n\
         (deny appleevent-send)\n\
         (deny file-read* file-write* {} {})\n",
        dirs.join(" "),
        files.join(" ")
    )
}

/// The loopback rule of [`macos_profile`], which lets a command reach any
/// service on this computer.
#[cfg(target_os = "macos")]
const MACOS_LOOPBACK: &str =
    "(allow network* (local ip \"localhost:*\") (remote ip \"localhost:*\"))\n";

/// macOS's profile for Python whose network is cut: it may listen on
/// loopback, and connect only to the policy proxy (`proxy_port`), not to
/// whatever else this computer serves there (a model server, a database).
/// Linux gets the same from a network namespace of Python's own; here
/// loopback is shared, so a server Python starts is out of its reach too.
#[cfg(target_os = "macos")]
fn python_macos_network(profile: String, proxy_port: Option<u16>) -> String {
    // Bind and inbound only: an outbound connection to loopback has a
    // loopback local end too, so `network*` on the local end lets it out.
    let mut rules =
        String::from("(allow network-bind network-inbound (local ip \"localhost:*\"))\n");
    if let Some(port) = proxy_port {
        rules.push_str(&format!(
            "(allow network-outbound (remote ip \"localhost:{port}\"))\n"
        ));
    }
    profile.replace(MACOS_LOOPBACK, &rules)
}

/// The loopback port of the policy proxy Python is pointed at
/// (`HTTPS_PROXY`), when it has one.
#[cfg(target_os = "macos")]
fn proxy_port(env: &[(OsString, OsString)]) -> Option<u16> {
    let value = env
        .iter()
        .find(|(k, _)| k == "HTTPS_PROXY")
        .and_then(|(_, v)| v.to_str())?;
    let url = url::Url::parse(value).ok()?;
    matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
        .then(|| url.port())
        .flatten()
}

/// Where the Python that `program` names lives: the folders it has to read
/// (its environment, the interpreter's own install), and the links it is
/// found through. `path` is the command's `PATH`, for a bare name.
#[cfg(target_os = "linux")]
fn python_runtime(
    program: &std::ffi::OsStr,
    path: Option<&std::ffi::OsStr>,
) -> (Vec<PathBuf>, Vec<(PathBuf, PathBuf)>) {
    use std::os::unix::fs::PermissionsExt;
    let mut readable = Vec::new();
    let mut links = Vec::new();
    let program = Path::new(program);
    let found = if program.components().count() > 1 {
        std::path::absolute(program).ok()
    } else {
        path.and_then(|dirs| {
            std::env::split_paths(dirs)
                .map(|dir| dir.join(program))
                .find(|file| {
                    std::fs::metadata(file)
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                })
        })
    };
    let Some(found) = found else {
        return (readable, links);
    };
    // A virtual environment: `<env>/bin/python`, beside `<env>/pyvenv.cfg`,
    // whose `home` line names the folder of the interpreter it was made from.
    let environment = found.parent().and_then(Path::parent);
    let config = environment.map(|env| env.join("pyvenv.cfg"));
    if let Some(text) = config.and_then(|file| std::fs::read_to_string(file).ok()) {
        if let Some(env) = environment.and_then(|env| std::fs::canonicalize(env).ok()) {
            readable.push(env);
        }
        let base = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .find(|(key, _)| key.trim() == "home")
            .map(|(_, value)| PathBuf::from(value.trim()));
        if let Some(base) = base {
            confine::resolve_collecting_links(&base, &mut links);
        }
    }
    if let Some(real) = confine::resolve_collecting_links(&found, &mut links) {
        // `<install>/bin/python3.13` runs from `<install>`.
        let folder = real.parent();
        let install = folder
            .filter(|bin| bin.file_name().is_some_and(|name| name == "bin"))
            .and_then(Path::parent)
            .or(folder);
        if let Some(install) = install {
            readable.push(install.to_path_buf());
        }
    }
    (readable, links)
}

/// The sandbox for one Python command, without the check that it can start.
#[cfg(target_os = "linux")]
fn confined_python(
    cmd: tokio::process::Command,
    cwd: &Path,
    scratch: &Path,
    isolate_network: bool,
    hidden: &[PathBuf],
    home: Option<&Path>,
    report: Option<std::os::fd::RawFd>,
) -> Result<tokio::process::Command, String> {
    use std::os::unix::process::CommandExt;
    let std_cmd = cmd.as_std();
    let own_path = std_cmd
        .get_envs()
        .find(|(name, _)| *name == "PATH")
        .and_then(|(_, value)| value.map(|v| v.to_os_string()))
        .or_else(|| std::env::var_os("PATH"));
    let (mut readable, links) = python_runtime(std_cmd.get_program(), own_path.as_deref());
    // An interpreter whose folder is the home folder, or holds it, would put
    // the whole of it back.
    readable.retain(|dir| !home.is_some_and(|home| home.starts_with(dir)));
    if let Some(dir) = readable
        .iter()
        .find(|dir| hidden.iter().any(|h| dir.starts_with(h)))
    {
        return Err(format!(
            "Python can't run from {}: the sandbox keeps Python out of that folder",
            dir.display()
        ));
    }
    let (uid, gid) = ids();
    let under_home = |names: &[&str]| -> Vec<PathBuf> {
        home.map(|home| names.iter().map(|name| home.join(name)).collect())
            .unwrap_or_default()
    };
    let reach = confine::Reach {
        home: home.map(Path::to_path_buf),
        uid,
        writable: vec![cwd.to_path_buf(), scratch.to_path_buf()],
        readable,
        private_dirs: hidden.to_vec(),
        private_home_dirs: under_home(&HOME_DIRS),
        private_files: under_home(&HOME_FILES),
        links,
        cwd: cwd.to_path_buf(),
    };
    let confinement = confine::plan(&reach).map_err(|e| format!("Python's sandbox: {e}"))?;
    let prepared = Prepared {
        uid_map: format!("{uid} {uid} 1\n").into_bytes(),
        gid_map: format!("{gid} {gid} 1\n").into_bytes(),
        hides: Vec::new(),
        confinement: Some(confinement),
    };
    let mut out = cmd;
    // SAFETY: `enter_with_net` and `become_init` make only system calls; the
    // failure path's message is built only on the way out. `report` is the
    // caller's open pipe, and a short write to it loses only the message.
    unsafe {
        out.as_std_mut().pre_exec(move || {
            enter_with_net(&prepared, isolate_network)
                .and_then(|()| become_init())
                .map_err(|f| {
                    if let Some(fd) = report {
                        let message = f.message_for("Python's sandbox");
                        libc::write(fd, message.as_ptr().cast(), message.len());
                    }
                    f.errno()
                })
        });
    }
    Ok(out)
}

/// `true` in Python's sandbox, working in `dir`. A failure says the step
/// that failed: it comes back on a pipe of its own, since a spawn's error
/// carries only the errno.
#[cfg(target_os = "linux")]
fn confined_true(
    dir: &Path,
    hidden: &[PathBuf],
    home: Option<&Path>,
) -> Result<std::process::ExitStatus, String> {
    use std::os::fd::AsRawFd;
    let mut cmd = tokio::process::Command::new("/bin/sh");
    cmd.arg("-c").arg("true").env_clear();
    let (report, report_in) = report_pipe().map_err(|e| e.to_string())?;
    let cmd = confined_python(
        cmd,
        dir,
        dir,
        true,
        hidden,
        home,
        Some(report_in.as_raw_fd()),
    )?;
    let mut cmd = cmd.into_std();
    cmd.current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let status = cmd.status();
    // Ours, closed so the read below ends; the child's closed when it ended.
    drop(report_in);
    status.map_err(|e| {
        let mut said = String::new();
        let _ = std::io::Read::read_to_string(&mut std::fs::File::from(report), &mut said);
        if said.is_empty() {
            e.to_string()
        } else {
            said
        }
    })
}

/// A pipe for a `pre_exec` hook's message, both ends closed on exec:
/// `(read, write)`.
#[cfg(target_os = "linux")]
fn report_pipe() -> std::io::Result<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)> {
    use std::os::fd::FromRawFd;
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for both ends.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: pipe2 just opened both, and nothing else owns them.
    Ok(unsafe {
        (
            std::os::fd::OwnedFd::from_raw_fd(fds[0]),
            std::os::fd::OwnedFd::from_raw_fd(fds[1]),
        )
    })
}

/// Whether `dir` is a notebook's scratch folder, `<root>/notebook_work/<id>`
/// (`haruspex_core::chat::notebook::notebook_work_dir`). `dir` is canonical,
/// so no `..` leads out of it.
fn is_notebook_scratch(dir: &Path) -> bool {
    let id = dir.file_name().and_then(|n| n.to_str());
    let parent = dir
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str());
    parent == Some("notebook_work")
        && id.is_some_and(haruspex_core::chat::notebook::is_valid_notebook_id)
}

/// Whether Python's sandbox can be built on this computer, checked once per
/// run of the app with a command that does nothing. `Err` says why not.
#[cfg(target_os = "linux")]
fn python_sandbox_check(hidden: &[PathBuf], home: Option<&Path>) -> Result<(), String> {
    static CHECK: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    CHECK
        .get_or_init(|| {
            let scratch = std::env::temp_dir().join(format!(
                "haruspex-python-sandbox-check-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
            let scratch = std::fs::canonicalize(&scratch).map_err(|e| e.to_string())?;
            let outcome = confined_true(&scratch, hidden, home).and_then(|status| {
                if status.success() {
                    Ok(())
                } else {
                    Err(format!("its check ended with {status}"))
                }
            });
            let _ = std::fs::remove_dir_all(&scratch);
            outcome.map_err(|e| blocked_reason(&e))
        })
        .clone()
        .map_err(|why| format!("Python's sandbox can't start on this computer. {why}"))
}

/// Wrap a prepared `uv` Python command in the OS sandbox, keeping the
/// environment the caller built for it.
///
/// **Linux.** Python reads and writes its working folder `cwd` and its
/// `scratch` folder, reads its own environment and the system, and sees
/// nothing else of the disk: the home folder, other disks and network
/// shares, `/tmp` and the user's sockets are empty folders to it, and what
/// it can see beyond its two folders is read-only (see `python_confine.rs`).
///
/// **macOS.** The credential folders of `home` are denied even though Python
/// is given its scratch folder as `HOME`, and so is every folder in
/// `hidden`: the running app's own.
///
/// `home` is the user's real home folder. Refuses a working folder inside a
/// hidden one, since the sandbox cannot hide a folder it works in, unless it
/// is a notebook's scratch folder ([`is_notebook_scratch`]): the app keeps
/// those in its data folder, and Python gets that one folder and nothing
/// else of it.
pub fn sandboxed_python(
    cmd: tokio::process::Command,
    cwd: &Path,
    scratch: &Path,
    isolate_network: bool,
    hidden: &[PathBuf],
    home: Option<&Path>,
) -> Result<tokio::process::Command, String> {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let cwd = canonical(cwd);
    let scratch = canonical(scratch);
    let hidden: Vec<PathBuf> = hidden.iter().map(|p| canonical(p)).collect();
    for kept in [&cwd, &scratch] {
        if *kept == cwd && is_notebook_scratch(kept) {
            continue;
        }
        if let Some(dir) = hidden.iter().find(|dir| kept.starts_with(dir)) {
            return Err(format!(
                "Python can't run in {}: it is inside {}, which the sandbox keeps Python out of",
                kept.display(),
                dir.display()
            ));
        }
    }
    let home = home.map(canonical);
    #[cfg(target_os = "linux")]
    {
        python_sandbox_check(&hidden, home.as_deref())?;
        confined_python(
            cmd,
            &cwd,
            &scratch,
            isolate_network,
            &hidden,
            home.as_deref(),
            None,
        )
    }
    #[cfg(target_os = "macos")]
    {
        let std_cmd = cmd.as_std();
        let program = std_cmd.get_program().to_os_string();
        let args: Vec<OsString> = std_cmd.get_args().map(|a| a.to_os_string()).collect();
        let env: Vec<(OsString, OsString)> = std_cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|val| (k.to_os_string(), val.to_os_string())))
            .collect();
        let real_home = home.unwrap_or_else(|| PathBuf::from("/var/empty"));
        let mut profile = if isolate_network {
            python_macos_network(macos_profile(), proxy_port(&env))
        } else {
            // Keep credential/mach/appleevent denials while allowing host network (`all`).
            macos_profile().replace("(deny network*)\n", "")
        };
        let mut out = tokio::process::Command::new("/usr/bin/sandbox-exec");
        out.arg("-D")
            .arg(format!("CWD={}", cwd.display()))
            .arg("-D")
            .arg(format!("HOME={}", real_home.display()));
        // Each hidden folder comes in as a parameter, so no path is quoted
        // into the profile.
        for (index, dir) in hidden.iter().enumerate() {
            out.arg("-D").arg(format!("HIDE{index}={}", dir.display()));
            profile.push_str(&format!(
                "(deny file-read* file-write* (subpath (param \"HIDE{index}\")))\n"
            ));
        }
        // A notebook's scratch folder inside a hidden one: the later rule
        // wins, so Python gets that folder back and nothing else of it.
        if hidden.iter().any(|dir| cwd.starts_with(dir)) {
            profile.push_str("(allow file-read* file-write* (subpath (param \"CWD\")))\n");
        }
        out.arg("-p")
            .arg(profile)
            .arg(program)
            .args(args)
            .env_clear()
            .envs(env);
        Ok(out)
    }
    #[cfg(windows)]
    {
        let _ = home;
        windows_python(cmd, &cwd, &scratch, isolate_network)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (scratch, isolate_network, home);
        Ok(cmd)
    }
}

/// The executable that serves as the helper, when it isn't this one: a test
/// binary can't, so the Windows tests name a built app.
#[cfg(windows)]
static WINDOWS_HELPER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// **Windows.** The app itself, as the helper that starts `cmd`'s program in
/// the working folder's AppContainer (`python_container.rs`), granted the
/// working and scratch folders and the interpreter's. The app's own folders
/// are never granted, so nothing has to hide them.
#[cfg(windows)]
fn windows_python(
    cmd: tokio::process::Command,
    cwd: &Path,
    scratch: &Path,
    isolate_network: bool,
) -> Result<tokio::process::Command, String> {
    use crate::python_container::{check_folder, interpreter_folders, Launch, Net};
    check_folder(cwd)?;
    let std_cmd = cmd.as_std();
    let program = PathBuf::from(std_cmd.get_program());
    let launch = Launch {
        cwd: cwd.to_path_buf(),
        writable: vec![cwd.to_path_buf(), scratch.to_path_buf()],
        readable: interpreter_folders(&program),
        shared_writable: Vec::new(),
        shared_readable: Vec::new(),
        denied: Vec::new(),
        net: if isolate_network {
            Net::Isolated
        } else {
            Net::All
        },
        program,
        args: std_cmd.get_args().map(|a| a.to_os_string()).collect(),
    };
    let mut env: Vec<(OsString, OsString)> = std_cmd
        .get_envs()
        .filter_map(|(k, v)| v.map(|val| (k.to_os_string(), val.to_os_string())))
        .collect();
    add_windows_basics(&mut env, &WINDOWS_BASICS[..10]);
    helper_command(crate::python_container::Kind::Python, &launch, env)
        .map_err(|e| format!("Python's sandbox: {e}"))
}

/// What Windows programs look for, and the runner's environment has none.
/// The first ten are what Python's sandbox has always passed; a command
/// gets the rest too, which build tools read (`ProgramFiles` to find Visual
/// Studio, `NUMBER_OF_PROCESSORS` for how many jobs to run).
///
/// The profile folders matter most: starting an AppContainer process,
/// Windows points them at the container's own folders, and fails
/// (`ERROR_ENVVAR_NOT_FOUND`) when they aren't there to point.
#[cfg(any(windows, test))]
const WINDOWS_BASICS: [&str; 20] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "TMP",
    "TEMP",
    "HOMEDRIVE",
    "HOMEPATH",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "ProgramData",
    "CommonProgramFiles",
    "OS",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
];

/// Add each of `names` the app has and `env` lacks.
#[cfg(windows)]
fn add_windows_basics(env: &mut Vec<(OsString, OsString)>, names: &[&str]) {
    for name in names {
        if env.iter().all(|(k, _)| !k.eq_ignore_ascii_case(name)) {
            if let Some(value) = std::env::var_os(name) {
                env.push((name.into(), value));
            }
        }
    }
}

/// The app itself as the helper for `launch` (`--python` or `--command`),
/// with `env` and nothing else.
#[cfg(windows)]
fn helper_command(
    kind: crate::python_container::Kind,
    launch: &crate::python_container::Launch,
    env: Vec<(OsString, OsString)>,
) -> Result<tokio::process::Command, String> {
    let exe = match WINDOWS_HELPER.get() {
        Some(exe) => exe.clone(),
        None => std::env::current_exe()
            .map_err(|e| format!("couldn't find the app to start it: {e}"))?,
    };
    let mut out = tokio::process::Command::new(exe);
    out.arg(HELPER_FLAG)
        .arg(kind.flag())
        .args(launch.to_args())
        .env_clear()
        .envs(env);
    Ok(out)
}

// ── Windows commands ────────────────────────────────────────────────────

/// What a sandboxed command on Windows may use of the user's toolchains,
/// granted to every command container's capability.
#[cfg(any(windows, test))]
#[derive(Debug, Default, PartialEq, Eq)]
struct Toolchains {
    /// Read and execute: a toolchain itself.
    read: Vec<PathBuf>,
    /// Modify: a cache the tool writes as it builds, even offline (cargo
    /// takes a lock in its home).
    write: Vec<PathBuf>,
    /// Credential files inside those, kept out.
    denied: Vec<PathBuf>,
    /// Each tool's home, named outright: the container's own profile
    /// folders stand in for the user's, so a tool that looks under
    /// `%USERPROFILE%` or `%LOCALAPPDATA%` would look in the wrong place.
    env: Vec<(OsString, OsString)>,
}

/// Leaf folders a `PATH` entry sits in below a toolchain's own folder:
/// `Git\cmd`, `Git\usr\bin`, `Python312\Scripts`. The whole toolchain is
/// granted, since a program in `bin` loads what lies beside it.
#[cfg(any(windows, test))]
const PATH_LEAVES: [&str; 9] = [
    "bin", "cmd", "scripts", "sbin", "usr", "mingw64", "mingw32", "ucrt64", "clang64",
];

/// The toolchains for an environment where `get` reads a variable
/// (case-insensitively, as Windows does). Folders that don't exist are left
/// out, as is anything in `hidden` (the app's own folders), anything under
/// Windows or Program Files (every AppContainer already reads those), and
/// anything that would grant a whole profile folder.
#[cfg(any(windows, test))]
fn windows_toolchains(get: impl Fn(&str) -> Option<OsString>, hidden: &[PathBuf]) -> Toolchains {
    let path = |name: &str| get(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    // Windows compares paths without case.
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let profile = path("USERPROFILE");
    let local = path("LOCALAPPDATA");
    let roaming = path("APPDATA");
    let readable_already: Vec<PathBuf> = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
    ]
    .iter()
    .filter_map(|n| path(n))
    .map(|p| lower(&p))
    .collect();
    // Never granted whole: a profile folder, or what holds one.
    let mut roots: Vec<PathBuf> = [&profile, &local, &roaming]
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    if let Some(local) = &local {
        roots.push(local.join("Programs"));
    }
    let under = |p: &Path, dir: &Path| lower(p).starts_with(lower(dir));
    let too_wide = |p: &Path| {
        p.parent().is_none()
            || roots.iter().any(|root| under(root, p))
            || hidden.iter().any(|h| under(p, h) || under(h, p))
    };
    let mut out = Toolchains::default();
    let add = |list: &mut Vec<PathBuf>, dir: PathBuf| {
        if dir.is_dir() && !too_wide(&dir) && !list.contains(&dir) {
            list.push(dir);
        }
    };
    let pin = |env: &mut Vec<(OsString, OsString)>, name: &str, dir: &Path| {
        if dir.is_dir() {
            env.push((name.into(), dir.as_os_str().to_os_string()));
        }
    };
    // `rel` is written with `/`; each part is joined, for Windows' `\`.
    let home_or = |var: &str, base: &Option<PathBuf>, rel: &str| {
        path(var).or_else(|| {
            base.as_ref()
                .map(|b| rel.split('/').fold(b.clone(), |p, part| p.join(part)))
        })
    };

    // Rust: cargo writes its home (registry, lock); rustup is read.
    if let Some(cargo) = home_or("CARGO_HOME", &profile, ".cargo") {
        for file in ["credentials", "credentials.toml"] {
            out.denied.push(cargo.join(file));
        }
        pin(&mut out.env, "CARGO_HOME", &cargo);
        add(&mut out.write, cargo);
    }
    if let Some(rustup) = home_or("RUSTUP_HOME", &profile, ".rustup") {
        pin(&mut out.env, "RUSTUP_HOME", &rustup);
        add(&mut out.read, rustup);
    }
    // Node: npm's global packages, and its cache.
    if let Some(global) = roaming.as_ref().map(|r| r.join("npm")) {
        add(&mut out.read, global);
    }
    if let Some(cache) = home_or("npm_config_cache", &local, "npm-cache") {
        pin(&mut out.env, "npm_config_cache", &cache);
        add(&mut out.write, cache);
    }
    // Go: GOPATH holds the module cache, which go writes.
    if let Some(gopath) = home_or("GOPATH", &profile, "go") {
        pin(&mut out.env, "GOPATH", &gopath);
        add(&mut out.write, gopath);
    }
    if let Some(cache) = home_or("GOCACHE", &local, "go-build") {
        pin(&mut out.env, "GOCACHE", &cache);
        add(&mut out.write, cache);
    }
    // Python: pip's and uv's caches, and the interpreters uv installs.
    if let Some(cache) = home_or("PIP_CACHE_DIR", &local, "pip/cache") {
        pin(&mut out.env, "PIP_CACHE_DIR", &cache);
        add(&mut out.write, cache);
    }
    if let Some(cache) = home_or("UV_CACHE_DIR", &local, "uv/cache") {
        pin(&mut out.env, "UV_CACHE_DIR", &cache);
        add(&mut out.write, cache);
    }
    if let Some(pythons) = roaming.as_ref().map(|r| r.join("uv").join("python")) {
        add(&mut out.read, pythons);
    }
    // Git: who commits, from the user's own settings. Named outright, as
    // git would look for it in the container's profile folder.
    if let Some(config) = path("GIT_CONFIG_GLOBAL")
        .or_else(|| profile.as_ref().map(|p| p.join(".gitconfig")))
        .filter(|c| c.is_file())
    {
        out.env
            .push(("GIT_CONFIG_GLOBAL".into(), config.clone().into_os_string()));
        out.read.push(config);
    }
    for var in ["GOROOT", "JAVA_HOME"] {
        if let Some(dir) = path(var) {
            add(&mut out.read, dir);
        }
    }
    // What's on PATH: each folder's toolchain, where it isn't already
    // readable. Store app aliases (WindowsApps) are left alone.
    let path_list = get("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path_list) {
        let store_aliases = dir
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("WindowsApps"));
        if store_aliases || readable_already.iter().any(|r| under(&dir, r)) {
            continue;
        }
        let mut root = dir.clone();
        while root
            .file_name()
            .is_some_and(|n| PATH_LEAVES.contains(&n.to_string_lossy().to_lowercase().as_str()))
        {
            match root.parent() {
                Some(parent) => root = parent.to_path_buf(),
                None => break,
            }
        }
        if too_wide(&root) {
            root = dir;
        }
        if !out.write.iter().any(|w| under(&root, w)) {
            add(&mut out.read, root);
        }
    }
    out
}

/// The toolchain folders `PATH` reaches under Program Files: one folder
/// below it each (`Git\cmd` is `Git`), `WindowsApps` left out. Program
/// Files lets every AppContainer read what it holds, so these get no grant;
/// but an installer may have replaced a folder's permissions, and then only
/// an administrator can add one ([`GRANT_FLAG`]).
#[cfg(any(windows, test))]
fn program_files_toolchains(get: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    let bases: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(|n| get(n).filter(|v| !v.is_empty()).map(PathBuf::from))
        .collect();
    let mut out: Vec<PathBuf> = Vec::new();
    let path_list = get("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path_list) {
        let Some(base) = bases
            .iter()
            .find(|b| lower(&dir).starts_with(lower(b)) && lower(&dir) != lower(b))
        else {
            continue;
        };
        if dir
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case("WindowsApps"))
        {
            continue;
        }
        let mut root = dir.clone();
        while root
            .file_name()
            .is_some_and(|n| PATH_LEAVES.contains(&n.to_string_lossy().to_lowercase().as_str()))
            && root
                .parent()
                .is_some_and(|p| lower(p) != lower(base) && lower(p).starts_with(lower(base)))
        {
            root = root.parent().map(Path::to_path_buf).unwrap_or(root);
        }
        if !out.iter().any(|o| lower(o) == lower(&root)) {
            out.push(root);
        }
    }
    out
}

/// Whether the elevated grant may touch `folder`: a plain absolute path
/// strictly inside Program Files, so nothing else on the computer is opened
/// to AppContainers whatever it is asked.
#[cfg(any(windows, test))]
fn grantable(folder: &Path, get: impl Fn(&str) -> Option<OsString>) -> bool {
    use std::path::Component;
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    if !folder.is_absolute()
        || folder
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
        .iter()
        .filter_map(|n| get(n).filter(|v| !v.is_empty()).map(PathBuf::from))
        .any(|base| lower(folder).starts_with(lower(&base)) && lower(folder) != lower(&base))
}

/// Whether the elevated grant may let the sandbox see `folder`'s own
/// attributes: a drive's root, or the folder that holds the profiles
/// (`%PUBLIC%`'s or `%USERPROFILE%`'s parent).
#[cfg(any(windows, test))]
fn see_grantable(folder: &Path, get: impl Fn(&str) -> Option<OsString>) -> bool {
    use std::path::Component;
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    if !folder.is_absolute()
        || folder
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    folder.parent().is_none()
        || ["PUBLIC", "USERPROFILE"]
            .iter()
            .filter_map(|n| get(n).filter(|v| !v.is_empty()).map(PathBuf::from))
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .any(|profiles| lower(&profiles) == lower(folder))
}

/// The folders above `cwd`, nearest first.
#[cfg(any(windows, test))]
fn folders_above(cwd: &Path) -> Vec<PathBuf> {
    cwd.ancestors().skip(1).map(Path::to_path_buf).collect()
}

/// Let the sandbox see the folders above `cwd` that the user may open to
/// it (their own), so Node's `realpath`, which reads each one's attributes,
/// works. The rest (a drive's root, `C:\Users`) are [`blocked_folders`],
/// for an administrator. Each folder is looked at once per run of the app.
#[cfg(windows)]
fn see_folders_above(cwd: &Path) {
    use crate::python_container::{grant_sandbox_see, sandbox_sees};
    use crate::sync_util::LockExt;
    static DONE: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    for folder in folders_above(cwd) {
        let mut done = DONE.lock_or_recover();
        if done.contains(&folder) {
            continue;
        }
        if !sandbox_sees(&folder) {
            let _ = grant_sandbox_see(&folder);
        }
        done.push(folder);
    }
}

/// What Visual Studio's `vcvarsall.bat` set, from `set`'s output after it:
/// each variable it added or changed, and for `PATH` only the folders it
/// put in front. A sandboxed command gets these, since rustc and other
/// builds find MSVC through the Visual Studio installer's records in
/// ProgramData, which no AppContainer may read; in a developer prompt's
/// environment they look no further.
#[cfg(any(windows, test))]
fn msvc_vars(before: &[(OsString, OsString)], set_output: &str) -> Vec<(OsString, OsString)> {
    let old = |name: &str| {
        before
            .iter()
            .find(|(k, _)| k.to_str().is_some_and(|k| k.eq_ignore_ascii_case(name)))
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    let mut out = Vec::new();
    for line in set_output.lines() {
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.is_empty() || name.starts_with(' ') {
            continue;
        }
        if name.eq_ignore_ascii_case("PATH") {
            let had: Vec<String> = old("PATH")
                .unwrap_or_default()
                .split(';')
                .map(|p| p.trim_end_matches('\\').to_lowercase())
                .collect();
            let added: Vec<&str> = value
                .split(';')
                .filter(|p| !p.is_empty())
                .filter(|p| !had.contains(&p.trim_end_matches('\\').to_lowercase()))
                .collect();
            if !added.is_empty() {
                out.push(("PATH".into(), added.join(";").into()));
            }
        } else if old(name).as_deref() != Some(value) {
            out.push((name.into(), value.into()));
        }
    }
    out
}

/// The MSVC developer environment for sandboxed commands ([`msvc_vars`]),
/// found once per run of the app: empty without Visual Studio's C++ tools.
#[cfg(windows)]
fn msvc_env() -> &'static [(OsString, OsString)] {
    static ENV: std::sync::OnceLock<Vec<(OsString, OsString)>> = std::sync::OnceLock::new();
    ENV.get_or_init(|| find_msvc_env().unwrap_or_default())
}

#[cfg(windows)]
fn find_msvc_env() -> Option<Vec<(OsString, OsString)>> {
    use std::os::windows::process::CommandExt;
    let x86 = std::env::var_os("ProgramFiles(x86)")?;
    let vswhere = Path::new(&x86).join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    if !vswhere.is_file() {
        return None;
    }
    let mut c = std::process::Command::new(&vswhere);
    c.args([
        "-products",
        "*",
        "-sort",
        "-utf8",
        "-property",
        "installationPath",
    ]);
    crate::process_util::apply_no_window(&mut c);
    let out = c.output().ok()?;
    let has_tools = |install: &Path| {
        std::fs::read_dir(install.join(r"VC\Tools\MSVC")).is_ok_and(|mut d| d.next().is_some())
    };
    let bat = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .filter(|install| has_tools(install))
        .map(|install| install.join(r"VC\Auxiliary\Build\vcvarsall.bat"))
        .find(|bat| bat.is_file())?;
    let arch = match std::env::var("PROCESSOR_ARCHITECTURE").as_deref() {
        Ok("ARM64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };
    let mut c = std::process::Command::new("cmd.exe");
    c.raw_arg(format!(
        "/d /s /c \"\"{}\" {arch} >nul 2>&1 && set\"",
        bat.display()
    ));
    crate::process_util::apply_no_window(&mut c);
    let out = c.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let before: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let vars = msvc_vars(&before, &String::from_utf8_lossy(&out.stdout));
    vars.iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("VCINSTALLDIR"))
        .then_some(vars)
}

/// What the sandbox needs that only an administrator can open to it:
/// toolchain folders on `PATH` (with MSVC's) it can't read, and the folders
/// above the user's profile whose attributes it can't see (the profile's
/// own, the user can give it, and this does).
#[cfg(windows)]
fn blocked_folders() -> Vec<String> {
    use crate::python_container::sandbox_sees;
    let mut out = blocked_toolchains();
    if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        see_folders_above(&profile.join("x"));
        out.extend(
            folders_above(&profile)
                .into_iter()
                .filter(|f| !sandbox_sees(f))
                .map(|f| f.display().to_string()),
        );
    }
    out
}

/// Toolchain folders on `PATH` (with MSVC's) that the sandbox can't read.
#[cfg(windows)]
fn blocked_toolchains() -> Vec<String> {
    let msvc_path = msvc_env()
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .map(|(_, v)| v.clone());
    let get = |name: &str| {
        let value = std::env::var_os(name);
        match (&msvc_path, name.eq_ignore_ascii_case("PATH")) {
            (Some(msvc), true) => {
                let mut joined = msvc.clone();
                if let Some(value) = value {
                    joined.push(";");
                    joined.push(value);
                }
                Some(joined)
            }
            _ => value,
        }
    };
    program_files_toolchains(get)
        .into_iter()
        .filter(|d| d.is_dir() && !crate::python_container::sandbox_reads(d))
        .map(|d| d.display().to_string())
        .collect()
}

/// A git worktree's own git folder (`.git` is a file naming it) and the
/// repository's common folder it points at: the parts a commit writes
/// (objects, refs and their logs), and the rest of it to read. Hooks and
/// config stay read-only, so a command can't leave behind something git
/// would run later outside the sandbox.
#[cfg(any(windows, test))]
fn worktree_git(cwd: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let relative_to = |base: &Path, text: &str| {
        let p = PathBuf::from(text.trim());
        if p.is_absolute() {
            p
        } else {
            base.join(p)
        }
    };
    let Some(gitdir) = std::fs::read_to_string(cwd.join(".git"))
        .ok()
        .and_then(|t| {
            t.trim()
                .strip_prefix("gitdir:")
                .map(|g| relative_to(cwd, g))
        })
        .filter(|g| g.is_dir())
    else {
        return (Vec::new(), Vec::new());
    };
    let Some(common) = std::fs::read_to_string(gitdir.join("commondir"))
        .ok()
        .map(|c| relative_to(&gitdir, &c))
        .and_then(|c| std::fs::canonicalize(c).ok())
        .map(|c| crate::file_util::strip_verbatim(&c))
    else {
        return (vec![gitdir], Vec::new());
    };
    let mut write = vec![gitdir];
    write.extend(
        ["objects", "refs", "logs"]
            .iter()
            .map(|d| common.join(d))
            .filter(|d| d.is_dir()),
    );
    (write, vec![common])
}

/// The folder PowerShell's scripts are written to (`code_tools`), which the
/// command has to read to run its own.
#[cfg(windows)]
fn powershell_scripts() -> PathBuf {
    std::env::temp_dir().join("haruspex-ps")
}

/// What every Node a sandboxed Windows command starts loads first: it stops a
/// child spawn that would hang there, on a Node whose libuv can't make
/// pipes inside an AppContainer (#1763).
#[cfg(any(windows, test))]
const NODE_GUARD: &str = include_str!("command_sandbox_node_guard.cjs");

/// [`NODE_GUARD`] written where the command can read it, and the
/// `NODE_OPTIONS` that loads it. `None` if it can't be written; Node then
/// runs without it.
#[cfg(windows)]
fn node_guard() -> Option<(PathBuf, OsString)> {
    let dir = std::env::temp_dir().join("haruspex-node");
    let file = dir.join("sandbox-guard.cjs");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(NODE_GUARD) {
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&file, NODE_GUARD).ok()?;
    }
    Some((dir, node_options(&file)))
}

/// `NODE_OPTIONS` that loads `guard` first. Node reads a backslash inside
/// its quotes as an escape, so a Windows path's are doubled.
#[cfg(any(windows, test))]
fn node_options(guard: &Path) -> OsString {
    let quoted = guard
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("--require \"{quoted}\"").into()
}

/// Connects this module to `haruspex-core`'s
/// [`haruspex_core::tools::native::python::PythonCommandWrapper`].
pub struct OsPythonCommandWrapper {
    /// The running app's own folders, which sandboxed Python must not read.
    hidden: Vec<PathBuf>,
    /// The user's home folder, which it must not read either.
    home: Option<PathBuf>,
}

impl OsPythonCommandWrapper {
    pub fn new(hidden: Vec<PathBuf>) -> Self {
        Self {
            hidden,
            home: std::env::var_os("HOME").map(PathBuf::from),
        }
    }

    /// As [`Self::new`], for a user whose home folder is `home`.
    #[cfg(all(test, unix))]
    fn with_home(hidden: Vec<PathBuf>, home: &Path) -> Self {
        Self {
            hidden,
            home: Some(home.to_path_buf()),
        }
    }
}

impl haruspex_core::tools::native::python::PythonCommandWrapper for OsPythonCommandWrapper {
    fn wrap_command(
        &self,
        cmd: tokio::process::Command,
        cwd: &std::path::Path,
        scratch: &std::path::Path,
        isolate_network: bool,
    ) -> Result<tokio::process::Command, String> {
        sandboxed_python(
            cmd,
            cwd,
            scratch,
            isolate_network,
            &self.hidden,
            self.home.as_deref(),
        )
    }

    fn release_folders(&self, in_use: &[PathBuf], python: &Path) {
        #[cfg(windows)]
        crate::python_container::release_folders(
            in_use,
            &crate::python_container::interpreter_folders(python),
        );
        #[cfg(not(windows))]
        let _ = (in_use, python);
    }
}

/// `cmd`, a command about to run in `cwd`, made to run in `sandbox`. Its
/// program, arguments and environment changes carry over; its cwd, stdio and
/// process group are the caller's to set on the result as before.
pub fn sandboxed(
    cmd: tokio::process::Command,
    cwd: &str,
    sandbox: CommandSandbox,
) -> Result<tokio::process::Command, String> {
    let CommandSandbox::NoNetwork = sandbox;
    let std_cmd = cmd.as_std();
    let program = std_cmd.get_program().to_os_string();
    let args: Vec<OsString> = std_cmd.get_args().map(|a| a.to_os_string()).collect();
    wrap(program, args, merged_env(std_cmd), cwd)
}

/// Linux: the app, as the helper. The helper scrubs the environment itself:
/// systemd-run, if it wraps this, hands the command its own.
#[cfg(all(target_os = "linux", not(test)))]
fn wrap(
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    _cwd: &str,
) -> Result<tokio::process::Command, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Network sandbox: {e}"))?;
    let mut out = tokio::process::Command::new(exe);
    out.arg(HELPER_FLAG).arg("--").arg(program).args(args);
    out.env_clear().envs(env);
    Ok(out)
}

/// Linux, in tests: the same namespaces, entered between fork and exec.
#[cfg(all(target_os = "linux", test))]
fn wrap(
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    cwd: &str,
) -> Result<tokio::process::Command, String> {
    use std::os::unix::process::CommandExt;
    let env = scrubbed_env(env);
    let home = env
        .iter()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| PathBuf::from(v));
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd));
    let prepared = prepare(home.as_deref(), &cwd);
    let mut out = tokio::process::Command::new(program);
    out.args(args).env_clear().envs(env);
    // SAFETY: `enter` and `become_init` make only system calls; the failure
    // path's message is built only on the way out.
    unsafe {
        out.as_std_mut().pre_exec(move || {
            enter(&prepared)
                .and_then(|()| become_init())
                .map_err(|f| f.errno())
        });
    }
    Ok(out)
}

/// macOS: `sandbox-exec` with the profile.
#[cfg(target_os = "macos")]
fn wrap(
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    cwd: &str,
) -> Result<tokio::process::Command, String> {
    let env = scrubbed_env(env);
    // Real paths: the profile matches /private/var, not /var.
    let real = |p: &std::ffi::OsStr| {
        std::fs::canonicalize(p).map_or_else(|_| p.to_os_string(), |p| p.into_os_string())
    };
    let mut home = OsString::from("HOME=");
    home.push(
        env.iter()
            .find(|(k, _)| k == "HOME")
            .map(|(_, v)| real(v))
            .unwrap_or_else(|| "/var/empty".into()),
    );
    let cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| PathBuf::from(cwd));
    let mut out = tokio::process::Command::new("/usr/bin/sandbox-exec");
    out.arg("-D")
        .arg(format!("CWD={}", cwd.display()))
        .arg("-D")
        .arg(home)
        .arg("-p")
        .arg(macos_profile())
        .arg(program)
        .args(args)
        .env_clear()
        .envs(env);
    Ok(out)
}

/// Windows: the app, as the helper, starting the command in its folder's
/// AppContainer with no network.
#[cfg(windows)]
fn wrap(
    program: OsString,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    cwd: &str,
) -> Result<tokio::process::Command, String> {
    use crate::python_container::{check_folder, Kind, Launch, Net};
    let cwd = std::fs::canonicalize(cwd)
        .map(|c| crate::file_util::strip_verbatim(&c))
        .unwrap_or_else(|_| PathBuf::from(cwd));
    check_folder(&cwd).map_err(|e| e.replace("sandboxed Python", "the network sandbox"))?;
    let get = |name: &str| {
        env.iter()
            .rev()
            .find(|(k, _)| k.to_str().is_some_and(|k| k.eq_ignore_ascii_case(name)))
            .map(|(_, v)| v.clone())
    };
    let hidden = WINDOWS_HIDDEN.get().cloned().unwrap_or_default();
    let tools = windows_toolchains(get, &hidden);
    let (git_write, git_read) = worktree_git(&cwd);
    see_folders_above(&cwd);
    // git checks every folder on the way to a worktree's `HEAD` before it
    // locks it, the main checkout's among them, which nothing else grants.
    for dir in git_write.iter().chain(&git_read) {
        see_folders_above(dir);
    }
    let mut shared_readable = tools.read;
    let scripts = powershell_scripts();
    let _ = std::fs::create_dir_all(&scripts);
    shared_readable.push(scripts);
    let guard = node_guard();
    if let Some((dir, _)) = &guard {
        shared_readable.push(dir.clone());
    }
    let mut writable = vec![cwd.clone()];
    writable.extend(git_write);
    let launch = Launch {
        cwd,
        writable,
        readable: git_read,
        shared_writable: tools.write,
        shared_readable,
        denied: tools.denied,
        net: Net::Isolated,
        program: PathBuf::from(program),
        args,
    };
    let mut env = scrubbed_env(env);
    add_windows_basics(&mut env, &WINDOWS_BASICS);
    for (name, value) in tools.env {
        env.retain(|(k, _)| !k.eq_ignore_ascii_case(&name));
        env.push((name, value));
    }
    for (name, value) in msvc_env() {
        if !name.eq_ignore_ascii_case("PATH") {
            env.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
            env.push((name.clone(), value.clone()));
        } else if let Some((_, path)) = env.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        {
            let mut joined = value.clone();
            joined.push(";");
            joined.push(&*path);
            *path = joined;
        } else {
            env.push(("PATH".into(), value.clone()));
        }
    }
    if let Some((_, options)) = guard {
        env.push(("NODE_OPTIONS".into(), options));
    }
    helper_command(Kind::Command, &launch, env).map_err(|e| format!("Network sandbox: {e}"))
}

/// The running app's own folders, which a sandboxed command's toolchain
/// grants never reach. Set at start-up ([`set_hidden_folders`]).
#[cfg(windows)]
static WINDOWS_HIDDEN: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();

/// Name the app's own folders, so no toolchain grant covers them (Windows;
/// elsewhere the sandbox hides them by name).
pub fn set_hidden_folders(folders: Vec<PathBuf>) {
    #[cfg(windows)]
    let _ = WINDOWS_HIDDEN.set(folders);
    #[cfg(not(windows))]
    let _ = folders;
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn wrap(
    _program: OsString,
    _args: Vec<OsString>,
    _env: Vec<(OsString, OsString)>,
    _cwd: &str,
) -> Result<tokio::process::Command, String> {
    Err("The network sandbox needs Linux, macOS or Windows.".to_string())
}

// ── The probe ───────────────────────────────────────────────────────────

/// One sandboxed run of `sh -c script` in the home folder: its exit code
/// (None when killed), stdout and stderr, or why it couldn't start.
#[cfg(unix)]
async fn run_probe(script: &str) -> Result<(Option<i32>, String, String), String> {
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c").arg(script);
    let cwd = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
    let mut cmd = sandboxed(cmd, &cwd, CommandSandbox::NoNetwork)?;
    cmd.current_dir(&cwd)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(15), cmd.output())
        .await
        .map_err(|_| "The network sandbox's check took too long.".to_string())?
        .map_err(|e| e.to_string())?;
    Ok((
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).trim().to_string(),
    ))
}

/// Whether `/proc/net/dev`'s text lists only `lo`.
#[cfg(any(target_os = "linux", test))]
pub fn only_loopback(net_dev: &str) -> bool {
    let names: Vec<&str> = net_dev
        .lines()
        .filter_map(|l| l.split_once(':').map(|(name, _)| name.trim()))
        .collect();
    names == ["lo"]
}

/// The sentence for a sandbox that couldn't start.
#[cfg(unix)]
fn blocked_reason(error: &str) -> String {
    let apparmor =
        std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
            .is_ok_and(|v| v.trim() == "1");
    blocked_reason_on(error, apparmor, in_container())
}

/// Whether Haruspex runs in a container: Podman marks its own with the first
/// file, Docker with the second.
pub fn in_container() -> bool {
    ["/run/.containerenv", "/.dockerenv"]
        .iter()
        .any(|marker| std::path::Path::new(marker).exists())
}

/// [`blocked_reason`] for a system where AppArmor restricts user namespaces
/// (`apparmor`), and Haruspex runs in a container (`container`).
///
/// A container blocks the sandbox one of three ways: its seccomp profile
/// refuses the namespaces (Docker's default), or it hides parts of `/proc`,
/// so the kernel won't mount a new one (Podman's and Docker's default), or
/// SELinux refuses every mount (Fedora, whatever the other options). A
/// privileged container allows both, and distrobox and toolbox make theirs
/// privileged.
#[cfg(unix)]
fn blocked_reason_on(error: &str, apparmor: bool, container: bool) -> String {
    const IN_CONTAINER: &str = "This system blocks the sandbox: Haruspex is running in a container that refuses user namespaces or hides parts of /proc. Start the container with --security-opt unmask=ALL (Podman), or seccomp=unconfined and systempaths=unconfined (Docker), or run Haruspex outside it.";
    const IN_SELINUX: &str = "This system blocks the sandbox: SELinux keeps Haruspex's container from mounting anything. Start the container with --security-opt label=type:container_engine_t as well.";
    let denied = error.contains("Operation not permitted") || error.contains("Permission denied");
    if !denied {
        return error.to_string();
    }
    // Where a refused user namespace shows: Ubuntu's AppArmor rule lets
    // `unshare` through and refuses the first write after it (setgroups).
    let mounting = !["make its namespaces", "turn off setgroups", "map its"]
        .iter()
        .any(|step| error.contains(step));
    // SELinux answers so; a hidden /proc is "Operation not permitted".
    if container && mounting && error.contains("Permission denied") {
        return IN_SELINUX.to_string();
    }
    if error.contains("mount its /proc") {
        return IN_CONTAINER.to_string();
    }
    if mounting {
        return error.to_string();
    }
    if apparmor {
        "This system blocks the network sandbox: AppArmor restricts unprivileged user namespaces."
            .to_string()
    } else if container {
        IN_CONTAINER.to_string()
    } else {
        "This system blocks the network sandbox: it doesn't allow unprivileged user namespaces."
            .to_string()
    }
}

#[cfg(unix)]
async fn probe_now() -> SandboxProbe {
    let fail = |reason: String| SandboxProbe {
        available: false,
        reason: Some(reason),
        blocked: Vec::new(),
    };
    match run_probe("true").await {
        Ok((Some(0), _, _)) => {}
        Ok((_, _, stderr)) if !stderr.is_empty() => return fail(blocked_reason(&stderr)),
        Ok(_) => return fail("The network sandbox's check failed.".to_string()),
        Err(e) => return fail(blocked_reason(&e)),
    }
    if !network_cut_off().await {
        return fail("The network sandbox still reached the network.".to_string());
    }
    SandboxProbe {
        available: true,
        reason: None,
        blocked: Vec::new(),
    }
}

/// Linux: the sandbox's `/proc/net/dev` lists only `lo`, so no tool is needed.
#[cfg(target_os = "linux")]
async fn network_cut_off() -> bool {
    matches!(run_probe("cat /proc/net/dev").await, Ok((Some(0), out, _)) if only_loopback(&out))
}

/// macOS: a connection out must fail.
#[cfg(target_os = "macos")]
async fn network_cut_off() -> bool {
    !matches!(
        run_probe("/usr/bin/nc -z -w 3 1.1.1.1 443").await,
        Ok((Some(0), _, _))
    )
}

/// Windows: two runs in PowerShell, in a folder of the app's temp folder:
/// one that must work, and a connection out that must fail.
#[cfg(windows)]
async fn probe_now() -> SandboxProbe {
    let fail = |reason: String| SandboxProbe {
        available: false,
        reason: Some(reason),
        blocked: Vec::new(),
    };
    // Find MSVC now, off the async threads; a command would wait for it.
    let _ = tokio::task::spawn_blocking(msvc_env).await;
    let dir = std::env::temp_dir().join("haruspex-sandbox-probe");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(format!(
            "The network sandbox's check couldn't make its folder: {e}"
        ));
    }
    let run = |script: &'static str| {
        let dir = dir.clone();
        async move {
            let mut cmd = tokio::process::Command::new("powershell.exe");
            cmd.args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                script,
            ]);
            let cwd = dir.to_string_lossy().into_owned();
            let mut cmd = sandboxed(cmd, &cwd, CommandSandbox::NoNetwork)?;
            cmd.current_dir(&dir)
                .stdin(std::process::Stdio::null())
                .kill_on_drop(true);
            crate::process_util::apply_no_window(cmd.as_std_mut());
            // The first run grants the toolchains, which takes a while.
            let out = tokio::time::timeout(std::time::Duration::from_secs(120), cmd.output())
                .await
                .map_err(|_| "The network sandbox's check took too long.".to_string())?
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ))
        }
    };
    match run("exit 0").await {
        Ok((Some(0), _)) => {}
        Ok((_, stderr)) if !stderr.is_empty() => return fail(stderr),
        Ok(_) => return fail("The network sandbox's check failed.".to_string()),
        Err(e) => return fail(e),
    }
    let reached = run(
        "try { (New-Object Net.Sockets.TcpClient).Connect('1.1.1.1', 443); exit 0 } catch { exit 3 }",
    )
    .await;
    if matches!(reached, Ok((Some(0), _))) {
        return fail("The network sandbox still reached the network.".to_string());
    }
    SandboxProbe {
        available: true,
        reason: None,
        blocked: Vec::new(),
    }
}

#[cfg(not(any(unix, windows)))]
async fn probe_now() -> SandboxProbe {
    SandboxProbe {
        available: false,
        reason: Some("The network sandbox needs Linux, macOS or Windows.".to_string()),
        blocked: Vec::new(),
    }
}

/// Whether [`CommandSandbox::NoNetwork`] works here. Checked once per run of
/// the app: two sandboxed runs, `true` and a look at the network.
pub async fn command_sandbox_probe() -> SandboxProbe {
    static PROBE: tokio::sync::OnceCell<SandboxProbe> = tokio::sync::OnceCell::const_new();
    let probe = PROBE.get_or_init(probe_now).await.clone();
    // Looked at each time: a grant changes it.
    #[cfg(windows)]
    let probe = SandboxProbe {
        blocked: tokio::task::spawn_blocking(blocked_folders)
            .await
            .unwrap_or_default(),
        ..probe
    };
    probe
}

/// Skip a test that needs the sandbox: print `reason`. With
/// `HARUSPEX_REQUIRE_SANDBOX_TESTS` set, as CI's backend job sets it, fail
/// instead, so tests that stop running are noticed.
#[cfg(test)]
pub(crate) fn skip_sandbox_test(reason: &str) {
    assert!(
        std::env::var_os("HARUSPEX_REQUIRE_SANDBOX_TESTS").is_none(),
        "HARUSPEX_REQUIRE_SANDBOX_TESTS is set, but this test can't run: {reason}"
    );
    eprintln!("skipped: {reason}");
}

/// Let the sandbox read the toolchain folders it can't ([`SandboxProbe::blocked`]):
/// the app starts itself as an administrator ([`GRANT_FLAG`]), which Windows
/// asks the person about. The probe after it, or why nothing changed.
pub async fn command_sandbox_grant_toolchains() -> Result<SandboxProbe, String> {
    #[cfg(windows)]
    {
        let blocked = tokio::task::spawn_blocking(blocked_folders)
            .await
            .map_err(|e| e.to_string())?;
        if !blocked.is_empty() {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let mut args = vec![OsString::from(GRANT_FLAG)];
            args.extend(blocked.iter().map(OsString::from));
            let code = tokio::task::spawn_blocking(move || {
                crate::python_container::run_elevated(&exe, &args)
            })
            .await
            .map_err(|e| e.to_string())??;
            match code {
                None => {
                    return Err("Nothing changed: the administrator prompt was declined.".into())
                }
                Some(0) => {}
                Some(2) => {
                    return Err("Nothing changed: a folder wasn't under Program Files.".into())
                }
                Some(c) => {
                    return Err(format!(
                        "Windows couldn't change a folder's permissions (exit {c})."
                    ))
                }
            }
        }
    }
    Ok(command_sandbox_probe().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn getter<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        |name: &str| {
            pairs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| OsString::from(*v))
        }
    }

    #[test]
    fn only_a_notebooks_own_folder_is_a_notebook_scratch_folder() {
        assert!(is_notebook_scratch(Path::new(
            "/data/app/notebook_work/55d8379b"
        )));
        assert!(is_notebook_scratch(Path::new(
            "/data/app/users/u1/notebook_work/ab12"
        )));
        for not in [
            "/data/app/notebook_work",
            "/data/app",
            "/data/app/notebook_work/ab12/sub",
            "/data/app/notebook_work/not-an-id",
            "/data/app/models/ab12",
        ] {
            assert!(!is_notebook_scratch(Path::new(not)), "{not}");
        }
    }

    /// `path` as this system writes an absolute one: on Windows it needs a
    /// drive, or it isn't absolute.
    fn abs(path: &str) -> String {
        if cfg!(windows) {
            format!("C:{}", path.replace('/', "\\"))
        } else {
            path.into()
        }
    }

    #[test]
    fn program_files_toolchains_are_each_folder_below_program_files() {
        let path = std::env::join_paths(
            [
                "/pf/nodejs",
                "/pf/Git/cmd",
                "/pf/Git/usr/bin",
                "/win/system32",
                "/pf/WindowsApps/x",
                "/pf",
                "/pf/bin",
                "/pf86/VS/BuildTools/VC/Tools/bin",
                "/home/t/.cargo/bin",
            ]
            .map(abs),
        )
        .unwrap();
        let (pf, pf86) = (abs("/pf"), abs("/pf86"));
        let vars = [
            ("ProgramFiles", pf.as_str()),
            ("ProgramFiles(x86)", pf86.as_str()),
            ("PATH", path.to_str().unwrap()),
        ];
        assert_eq!(
            program_files_toolchains(getter(&vars)),
            [
                "/pf/nodejs",
                "/pf/Git",
                "/pf/bin",
                "/pf86/VS/BuildTools/VC/Tools"
            ]
            .map(|p| PathBuf::from(abs(p)))
        );
    }

    #[test]
    fn the_elevated_grant_takes_only_folders_inside_program_files() {
        let pf = abs("/pf");
        let vars = [("ProgramFiles", pf.as_str()), ("ProgramW6432", pf.as_str())];
        let get = getter(&vars);
        let grants = |p: &str| grantable(Path::new(p), &get);
        assert!(grants(&abs("/pf/nodejs")));
        assert!(grants(&abs("/PF/NodeJS")));
        assert!(!grants(&abs("/pf")));
        assert!(!grants(&abs("/pf/../Users/t")));
        assert!(!grants("pf/nodejs"));
        assert!(!grants(&abs("/pfx/nodejs")));
        assert!(!grants(&abs("/Users/t/.ssh")));
    }

    #[test]
    fn the_elevated_grant_shows_only_a_root_or_the_profiles_folder() {
        let (public, tim) = (abs("/Users/Public"), abs("/Users/tim"));
        let vars = [("PUBLIC", public.as_str()), ("USERPROFILE", tim.as_str())];
        let get = getter(&vars);
        let shows = |p: &str| see_grantable(Path::new(p), &get);
        assert!(shows(&abs("/")));
        assert!(shows(&abs("/Users")));
        assert!(shows(&abs("/users")));
        assert!(!shows(&abs("/Users/tim")));
        assert!(!shows(&abs("/Users/../etc")));
        assert!(!shows("Users"));
        assert!(!shows(&abs("/etc")));
    }

    #[test]
    fn the_folders_above_a_project_are_nearest_first() {
        assert_eq!(
            folders_above(Path::new("/Users/tim/code/app")),
            [
                PathBuf::from("/Users/tim/code"),
                PathBuf::from("/Users/tim"),
                PathBuf::from("/Users"),
                PathBuf::from("/"),
            ]
        );
    }

    #[test]
    fn msvc_vars_are_what_vcvarsall_added_or_changed() {
        let before = os(&[
            ("Path", "C:\\Windows;C:\\Program Files\\nodejs\\"),
            ("ProgramFiles", "C:\\Program Files"),
            ("LIB", "old"),
        ]);
        let set =
            "Path=C:\\VS\\bin\\Hostx64\\x64;C:\\Kits\\bin;C:\\windows;C:\\Program Files\\nodejs\n\
ProgramFiles=C:\\Program Files\n\
LIB=C:\\VS\\lib\\x64;C:\\Kits\\ucrt\\x64\n\
INCLUDE=C:\\VS\\include\n\
VCINSTALLDIR=C:\\VS\\VC\\\n\
=C:=C:\\\n\
not a variable\n";
        assert_eq!(
            msvc_vars(&before, set),
            os(&[
                ("PATH", "C:\\VS\\bin\\Hostx64\\x64;C:\\Kits\\bin"),
                ("LIB", "C:\\VS\\lib\\x64;C:\\Kits\\ucrt\\x64"),
                ("INCLUDE", "C:\\VS\\include"),
                ("VCINSTALLDIR", "C:\\VS\\VC\\"),
            ])
        );
    }

    fn os(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    fn names(env: &[(OsString, OsString)]) -> Vec<String> {
        let mut out: Vec<String> = env
            .iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }

    /// A Windows user's folders, laid out in a temp folder.
    struct WinHome {
        dir: tempfile::TempDir,
    }

    impl WinHome {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for folder in [
                "Users/t/.cargo/bin",
                "Users/t/.rustup/toolchains",
                "Users/t/go/pkg/mod",
                "Users/t/AppData/Local/npm-cache",
                "Users/t/AppData/Local/go-build",
                "Users/t/AppData/Local/Programs/Git/cmd",
                "Users/t/AppData/Local/Programs/Git/usr/bin",
                "Users/t/AppData/Local/Programs/Python/Python312/Scripts",
                "Users/t/AppData/Local/Microsoft/WindowsApps",
                "Users/t/AppData/Roaming/npm",
                "Users/t/AppData/Roaming/com.haruspex.app/shims",
                "Users/t/tools/bin",
                "Program Files/nodejs",
                "Windows/System32",
            ] {
                std::fs::create_dir_all(dir.path().join(folder)).unwrap();
            }
            std::fs::write(dir.path().join("Users/t/.cargo/credentials.toml"), "token").unwrap();
            std::fs::write(dir.path().join("Users/t/.gitconfig"), "[user]\n").unwrap();
            WinHome { dir }
        }

        fn at(&self, rel: &str) -> PathBuf {
            rel.split('/')
                .fold(self.dir.path().to_path_buf(), |p, part| p.join(part))
        }

        fn env(&self, extra: &[(&str, PathBuf)]) -> Vec<(String, OsString)> {
            let path = std::env::join_paths(
                [
                    "Users/t/.cargo/bin",
                    "Users/t/AppData/Local/Programs/Git/cmd",
                    "Users/t/AppData/Local/Programs/Git/usr/bin",
                    "Users/t/AppData/Local/Programs/Python/Python312/Scripts",
                    "Users/t/AppData/Local/Microsoft/WindowsApps",
                    "Users/t/AppData/Roaming/npm",
                    "Users/t/AppData/Roaming/com.haruspex.app/shims",
                    "Users/t/tools/bin",
                    "Users/t",
                    "Program Files/nodejs",
                    "Windows/System32",
                    "Users/t/missing/bin",
                ]
                .iter()
                .map(|rel| self.at(rel)),
            )
            .unwrap();
            let mut env: Vec<(String, OsString)> = vec![
                ("Path".into(), path),
                ("USERPROFILE".into(), self.at("Users/t").into()),
                (
                    "LOCALAPPDATA".into(),
                    self.at("Users/t/AppData/Local").into(),
                ),
                ("APPDATA".into(), self.at("Users/t/AppData/Roaming").into()),
                ("ProgramFiles".into(), self.at("Program Files").into()),
                ("SystemRoot".into(), self.at("Windows").into()),
            ];
            env.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone().into())));
            env
        }

        fn toolchains(&self, extra: &[(&str, PathBuf)]) -> Toolchains {
            let env = self.env(extra);
            let get = |name: &str| {
                env.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.clone())
            };
            windows_toolchains(get, &[self.at("Users/t/AppData/Roaming/com.haruspex.app")])
        }
    }

    #[test]
    fn a_windows_command_gets_the_toolchains_and_their_caches() {
        let home = WinHome::new();
        let tools = home.toolchains(&[]);
        assert_eq!(
            tools.write,
            [
                home.at("Users/t/.cargo"),
                home.at("Users/t/AppData/Local/npm-cache"),
                home.at("Users/t/go"),
                home.at("Users/t/AppData/Local/go-build"),
            ]
        );
        assert_eq!(
            tools.read,
            [
                home.at("Users/t/.rustup"),
                home.at("Users/t/AppData/Roaming/npm"),
                home.at("Users/t/.gitconfig"),
                // A PATH folder's whole toolchain: Git, not Git\cmd.
                home.at("Users/t/AppData/Local/Programs/Git"),
                home.at("Users/t/AppData/Local/Programs/Python/Python312"),
                home.at("Users/t/tools"),
            ]
        );
        assert_eq!(
            tools.denied,
            [
                home.at("Users/t/.cargo/credentials"),
                home.at("Users/t/.cargo/credentials.toml"),
            ]
        );
        // Each tool's home named outright, where it exists.
        let pinned: Vec<String> = tools
            .env
            .iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            pinned,
            [
                "CARGO_HOME",
                "RUSTUP_HOME",
                "npm_config_cache",
                "GOPATH",
                "GOCACHE",
                "GIT_CONFIG_GLOBAL"
            ]
        );
    }

    #[test]
    fn no_windows_grant_covers_a_profile_folder_or_the_apps_own() {
        let home = WinHome::new();
        let tools = home.toolchains(&[]);
        let all: Vec<&PathBuf> = tools.read.iter().chain(&tools.write).collect();
        for wide in [
            "Users/t",
            "Users/t/AppData/Local",
            "Users/t/AppData/Local/Programs",
            "Users/t/AppData/Roaming",
        ] {
            assert!(!all.contains(&&home.at(wide)), "{wide} granted: {all:?}");
        }
        for path in &all {
            assert!(
                !path.to_string_lossy().contains("com.haruspex.app"),
                "{path:?}"
            );
            assert!(!path.ends_with("WindowsApps"), "{path:?}");
            assert!(!path.starts_with(home.at("Program Files")), "{path:?}");
            assert!(!path.starts_with(home.at("Windows")), "{path:?}");
        }
    }

    #[test]
    fn a_windows_tool_home_set_by_the_user_wins() {
        let home = WinHome::new();
        let cargo = home.at("Users/t/tools/cargo-home");
        std::fs::create_dir_all(&cargo).unwrap();
        let tools = home.toolchains(&[("CARGO_HOME", cargo.clone())]);
        assert!(tools.write.contains(&cargo), "{:?}", tools.write);
        assert!(!tools.write.contains(&home.at("Users/t/.cargo")));
        assert!(tools.denied.contains(&cargo.join("credentials.toml")));
        assert!(tools
            .env
            .contains(&("CARGO_HOME".into(), cargo.into_os_string())));
    }

    #[test]
    fn a_worktree_writes_its_commits_but_not_its_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let canon =
            |p: PathBuf| crate::file_util::strip_verbatim(&std::fs::canonicalize(p).unwrap());
        let common = dir.path().join("clone").join(".git");
        let gitdir = common.join("worktrees").join("issue-7");
        for sub in ["objects", "refs", "logs", "hooks"] {
            std::fs::create_dir_all(common.join(sub)).unwrap();
        }
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        let tree = dir.path().join("issue-7");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        let (write, read) = worktree_git(&tree);
        let common = canon(common);
        assert_eq!(
            write,
            [
                gitdir,
                common.join("objects"),
                common.join("refs"),
                common.join("logs")
            ]
        );
        assert_eq!(read, [common]);
        // A plain repository, or no repository: nothing more.
        assert_eq!(worktree_git(dir.path()), (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_windows_command_keeps_path_whatever_its_case() {
        // `Path` is how Windows writes it; Unix names are exact.
        assert_eq!(kept("Path"), cfg!(windows));
        assert!(kept("PATH"));
        assert!(!kept("Path_TOKEN"));
    }

    /// The guard, loaded the way the sandbox loads it, on a Node that says
    /// its libuv is 1.52: piped spawns stop at once, the rest still run.
    #[test]
    fn the_node_guard_stops_only_spawns_that_would_hang() {
        let Ok(version) = std::process::Command::new("node").arg("--version").output() else {
            eprintln!("skipped: no node on PATH");
            return;
        };
        assert!(version.status.success());
        let dir = tempfile::tempdir().unwrap();
        // A space, and on Unix a backslash, as a Windows path has.
        let folder = dir.path().join(if cfg!(windows) {
            "a folder"
        } else {
            r"a \folder"
        });
        std::fs::create_dir_all(&folder).unwrap();
        let guard = folder.join("guard.cjs");
        std::fs::write(&guard, NODE_GUARD).unwrap();
        let old = folder.join("old-libuv.cjs");
        std::fs::write(
            &old,
            "Object.defineProperty(process, 'versions', \
             { value: { ...process.versions, uv: '1.52.1' } });\n",
        )
        .unwrap();
        let script = dir.path().join("spawns.mjs");
        std::fs::write(
            &script,
            r#"import { spawnSync, execFileSync, exec, fork, spawn } from 'node:child_process';
const node = process.execPath;
const t = (name, f) => {
	try {
		f();
		console.log(name, 'ran');
	} catch (e) {
		console.log(name, e.code);
	}
};
t('spawnSync', () => spawnSync(node, ['-e', '1']));
t('spawnSync inherit', () => spawnSync(node, ['-e', '1'], { stdio: 'inherit' }));
t('spawnSync ignore', () => spawnSync(node, { stdio: 'ignore' }));
t('spawnSync stderr piped', () => spawnSync(node, ['-e', '1'], { stdio: ['inherit', 'inherit', 'pipe'] }));
t('execFileSync', () => execFileSync(node, ['-e', '1']));
t('exec', () => exec('node -e 1'));
t('fork', () => fork(process.argv[1], { stdio: 'inherit' }));
t('spawn inherit', () => spawn(node, ['-e', '1'], { stdio: 'inherit' }));
"#,
        )
        .unwrap();
        let mut options = node_options(&old);
        options.push(" ");
        options.push(node_options(&guard));
        let out = std::process::Command::new("node")
            .arg(&script)
            .env("NODE_OPTIONS", options)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stopped = "EHARUSPEXSANDBOXPIPE";
        assert_eq!(
            stdout.lines().collect::<Vec<_>>(),
            [
                &format!("spawnSync {stopped}"),
                "spawnSync inherit ran",
                "spawnSync ignore ran",
                &format!("spawnSync stderr piped {stopped}"),
                &format!("execFileSync {stopped}"),
                &format!("exec {stopped}"),
                &format!("fork {stopped}"),
                "spawn inherit ran",
            ]
        );
    }

    /// On a libuv that makes pipes in an AppContainer, the guard does nothing.
    #[test]
    fn the_node_guard_leaves_a_fixed_node_alone() {
        if std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("skipped: no node on PATH");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let guard = dir.path().join("guard.cjs");
        std::fs::write(&guard, NODE_GUARD).unwrap();
        let out = std::process::Command::new("node")
            .args([
                "-e",
                "Object.defineProperty(process, 'versions', \
                 { value: { ...process.versions, uv: '1.53.0' } });\
                 require(process.argv[1]);\
                 console.log(require('child_process').spawnSync(process.execPath, ['-e', '1']).status)",
            ])
            .arg(&guard)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "0",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn python_passes_the_windows_basics_it_always_did() {
        assert_eq!(WINDOWS_BASICS[9], "TEMP");
        assert!(WINDOWS_BASICS[..10].contains(&"LOCALAPPDATA"));
    }

    #[test]
    fn the_environment_keeps_only_the_listed_variables() {
        let env = scrubbed_env(os(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/home/me"),
            ("LC_ALL", "C"),
            ("CARGO_HOME", "/home/me/.cargo"),
            ("EDITOR", "vim"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("DISPLAY", ":0"),
        ]));
        assert_eq!(names(&env), ["CARGO_HOME", "HOME", "LC_ALL", "PATH"]);
    }

    #[test]
    fn nothing_that_looks_like_a_secret_survives_even_if_listed() {
        let secrets = [
            "GITHUB_TOKEN",
            "GITHUB_PAT",
            "GH_TOKEN",
            "OPENAI_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "DB_PASSWORD",
            "SSH_AUTH_SOCK",
            "GPG_AGENT_INFO",
            "LC_TOKEN",
            "LC_SECRET",
        ];
        for name in secrets {
            assert!(!kept(name), "{name} survived");
        }
        // The deny rules win over the keep list, whatever is added to it.
        for name in KEPT_VARS {
            let upper = name.to_ascii_uppercase();
            if SECRET_PARTS.iter().any(|p| upper.contains(p)) || upper.starts_with("GITHUB_") {
                assert!(!kept(name), "{name} is kept but looks like a secret");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_blocked_sandbox_says_why_and_what_to_do() {
        let proc =
            "Network sandbox: couldn't mount its /proc: Operation not permitted (os error 1)";
        let ns =
            "Network sandbox: couldn't make its namespaces: Operation not permitted (os error 1)";
        let in_container = blocked_reason_on(proc, false, true);
        assert!(
            in_container.contains("running in a container"),
            "{in_container}"
        );
        assert!(in_container.contains("unmask=ALL"), "{in_container}");
        // A hidden /proc means a container even where no marker says so.
        assert_eq!(blocked_reason_on(proc, false, false), in_container);
        assert!(blocked_reason_on(ns, true, true).contains("AppArmor"));
        // Ubuntu 24.04: the namespaces are made, and setgroups is refused.
        let ubuntu =
            "Network sandbox: couldn't turn off setgroups: Permission denied (os error 13)";
        assert!(blocked_reason_on(ubuntu, true, false).contains("AppArmor"));
        assert_eq!(blocked_reason_on(ns, false, true), in_container);
        assert!(blocked_reason_on(ns, false, false).contains("doesn't allow unprivileged"));
        // Fedora: the namespaces are made, and SELinux refuses every mount.
        for step in ["mount its /proc", "hide a private folder"] {
            let selinux =
                format!("Network sandbox: couldn't {step}: Permission denied (os error 13)");
            let said = blocked_reason_on(&selinux, false, true);
            assert!(said.contains("label=type:container_engine_t"), "{said}");
        }
        // Anything else is passed on as it is.
        let other = "Network sandbox: couldn't bring up loopback: Invalid argument (os error 22)";
        assert_eq!(blocked_reason_on(other, false, true), other);
    }

    #[test]
    fn only_loopback_reads_proc_net_dev() {
        let lo = "Inter-|   Receive\n face |bytes\n    lo:       0       0\n";
        let eth = format!("{lo}  eth0: 123 4\n");
        assert!(only_loopback(lo));
        assert!(!only_loopback(&eth));
        assert!(!only_loopback("garbage"));
    }

    #[cfg(unix)]
    mod unix {
        use super::super::*;
        use crate::test_util::temp_dir;
        use std::path::Path;

        /// Whether the sandbox works here; prints why not and the test skips.
        async fn available() -> bool {
            let probe = probe_now().await;
            if !probe.available {
                skip_sandbox_test(&probe.reason.unwrap_or_default());
            }
            probe.available
        }

        /// Run `script` sandboxed in `cwd` with extra `env`.
        async fn run(
            script: &str,
            cwd: &Path,
            env: &[(&str, &str)],
        ) -> (Option<i32>, String, String) {
            let mut cmd = tokio::process::Command::new("bash");
            cmd.arg("-c").arg(script).envs(env.iter().copied());
            let mut cmd =
                sandboxed(cmd, &cwd.to_string_lossy(), CommandSandbox::NoNetwork).unwrap();
            cmd.current_dir(cwd).stdin(std::process::Stdio::null());
            let out = cmd.output().await.unwrap();
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).into_owned(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        }

        /// A folder outside `/tmp`, so `/tmp` itself is hidden.
        #[cfg(target_os = "linux")]
        fn outside_tmp(name: &str) -> PathBuf {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join(format!("sandbox-test-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        #[tokio::test]
        async fn the_probe_passes() {
            if !available().await {
                return;
            }
            assert_eq!(command_sandbox_probe().await.reason, None);
        }

        #[tokio::test]
        async fn a_sandboxed_command_reaches_no_network() {
            if !available().await {
                return;
            }
            let dir = temp_dir("sbx_net");
            let (code, _, _) = run("exec 3<>/dev/tcp/1.1.1.1/443", &dir, &[]).await;
            assert_ne!(code, Some(0), "connected to 1.1.1.1");
            #[cfg(target_os = "linux")]
            {
                let (code, out, _) = run("cat /proc/net/dev", &dir, &[]).await;
                assert_eq!(code, Some(0));
                assert!(only_loopback(&out), "{out}");
            }
        }

        #[tokio::test]
        async fn a_sandboxed_command_still_talks_to_localhost() {
            if !available().await {
                return;
            }
            let python = std::process::Command::new("python3").arg("-V").output();
            if python.is_err() {
                skip_sandbox_test("no python3 on PATH");
                return;
            }
            let dir = temp_dir("sbx_lo");
            let script = "python3 -c 'import socket\n\
                s=socket.socket(); s.bind((\"127.0.0.1\",0)); s.listen(1)\n\
                c=socket.create_connection(s.getsockname()); a,_=s.accept()\n\
                c.sendall(b\"hi\"); print(a.recv(2).decode())'";
            let (code, out, err) = run(script, &dir, &[]).await;
            assert_eq!((code, out.trim()), (Some(0), "hi"), "{err}");
        }

        #[tokio::test]
        async fn a_sandboxed_command_sees_no_secrets_in_its_environment() {
            if !available().await {
                return;
            }
            let dir = temp_dir("sbx_env");
            let env = [
                ("GITHUB_TOKEN", "fake-token-4242"),
                ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
                ("LC_ALL", "C"),
            ];
            let (code, out, _) = run("env", &dir, &env).await;
            assert_eq!(code, Some(0));
            assert!(!out.contains("SSH_AUTH_SOCK"), "{out}");
            assert!(!out.contains("fake-token-4242"), "{out}");
            assert!(out.contains("LC_ALL=C"), "{out}");
        }

        #[tokio::test]
        async fn a_sandboxed_command_sees_no_sockets_or_credentials() {
            if !available().await {
                return;
            }
            // A home of its own, under /tmp like the folder it runs in.
            let home = temp_dir("sbx_home");
            std::fs::create_dir_all(home.join(".ssh")).unwrap();
            std::fs::write(home.join(".ssh/id_ed25519"), "PRIVATE").unwrap();
            std::fs::create_dir_all(home.join(".config/gh")).unwrap();
            std::fs::write(home.join(".config/gh/hosts.yml"), "oauth_token: gho_x").unwrap();
            std::fs::write(home.join(".netrc"), "machine x password y").unwrap();
            let dir = temp_dir("sbx_cwd");
            std::fs::write(dir.join("mine.txt"), "visible").unwrap();
            let home_s = home.to_string_lossy().into_owned();
            // Each count is the bytes a command printed; a hidden or denied
            // path prints none.
            let script = "count() { echo \"$1:$(\"${@:2}\" 2>/dev/null | wc -c | tr -d ' ')\"; }; \
                count SSH ls -A $HOME/.ssh; count GH ls -A $HOME/.config/gh; \
                count NETRC cat $HOME/.netrc; cat mine.txt";
            let (code, out, err) = run(script, &dir, &[("HOME", &home_s)]).await;
            assert_eq!(code, Some(0), "{err}");
            for hidden in ["SSH:0", "GH:0", "NETRC:0"] {
                assert!(out.lines().any(|l| l == hidden), "{hidden} not in:\n{out}");
            }
            assert!(out.contains("visible"), "{out}");
            // The real files are untouched.
            assert_eq!(
                std::fs::read_to_string(home.join(".netrc")).unwrap(),
                "machine x password y"
            );
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn a_sandboxed_command_sees_no_user_sockets_or_other_processes() {
            if !available().await {
                return;
            }
            let dir = temp_dir("sbx_proc");
            // SAFETY: getuid can't fail.
            let uid = unsafe { libc::getuid() };
            let script = format!(
                "echo RUN:$(ls -A /run/user/{uid} 2>/dev/null | wc -l); \
                 echo PIDS:$(ls /proc | grep -c '^[0-9]')"
            );
            let (code, out, err) = run(&script, &dir, &[]).await;
            assert_eq!(code, Some(0), "{err}");
            assert!(out.lines().any(|l| l.trim() == "RUN:0"), "{out}");
            // Its own /proc: bash, the pipeline's processes, and little else.
            let pids: usize = out
                .lines()
                .find_map(|l| l.strip_prefix("PIDS:"))
                .and_then(|n| n.parse().ok())
                .unwrap_or(usize::MAX);
            assert!(pids < 10, "{pids} processes visible:\n{out}");
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn outside_tmp_the_whole_of_tmp_is_hidden() {
            if !available().await {
                return;
            }
            let marker = temp_dir("sbx_marker");
            std::fs::write(marker.join("seen"), "x").unwrap();
            let dir = outside_tmp("tmp");
            let probe = marker.join("seen");
            let script = format!("test -e '{}' && echo SEEN; echo done", probe.display());
            let (code, out, err) = run(&script, &dir, &[]).await;
            let _ = std::fs::remove_dir_all(&dir);
            assert_eq!(code, Some(0), "{err}");
            assert!(!out.contains("SEEN") && out.contains("done"), "{out}");
        }

        /// No way out through another app: opening a URL or the pasteboard.
        /// AppleEvents are denied too (`appleevent-send`), but `osascript`
        /// answers simple ones itself and a real one waits on a consent
        /// dialog outside the sandbox, so no test here can tell them apart.
        #[cfg(target_os = "macos")]
        #[tokio::test]
        async fn a_sandboxed_command_cant_reach_other_apps() {
            if !available().await {
                return;
            }
            let dir = temp_dir("sbx_apps");
            for script in ["open -g 'https://example.invalid/'", "echo x | pbcopy"] {
                let (code, _, err) = run(script, &dir, &[]).await;
                assert_ne!(code, Some(0), "{script} worked: {err}");
            }
        }

        #[tokio::test]
        async fn the_exit_code_comes_through() {
            if !available().await {
                return;
            }
            let dir = temp_dir("sbx_exit");
            assert_eq!(run("exit 7", &dir, &[]).await.0, Some(7));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn the_folder_a_command_runs_in_is_never_hidden() {
            let home = temp_dir("sbx_hides");
            std::fs::create_dir_all(home.join(".config/gh/work")).unwrap();
            std::fs::create_dir_all(home.join(".ssh")).unwrap();
            std::fs::write(home.join(".netrc"), "x").unwrap();
            let hidden = hides(1000, Some(&home), &home.join(".config/gh/work"));
            assert!(!hidden.contains(&Hide::Dir(home.join(".config/gh"))));
            assert!(hidden.contains(&Hide::Dir(home.join(".ssh"))));
            assert!(hidden.contains(&Hide::File(home.join(".netrc"))));
            // /tmp is hidden whole for a folder outside it, and not for one in it.
            let out = hides(1000, None, Path::new("/srv/x"));
            assert!(out.contains(&Hide::Dir(PathBuf::from("/tmp"))));
            let inside = hides(1000, None, Path::new("/tmp/w"));
            assert!(!inside.contains(&Hide::Dir(PathBuf::from("/tmp"))));
        }

        #[cfg(target_os = "linux")]
        mod python {
            use super::*;
            use haruspex_core::secrets::SecretRedactor;
            use haruspex_core::tools::native::python::{
                PythonExecutionRequest, PythonExecutionResult, PythonSandboxConfig,
                PythonSandboxRunner, UvPythonSandboxRunner,
            };

            /// A sandbox that fails after the fork says which step failed,
            /// not just the errno (which std would also have made EINVAL).
            #[tokio::test]
            async fn a_failed_start_names_its_step() {
                if !available().await {
                    return;
                }
                let dir = outside_tmp("py-gone");
                let dir = std::fs::canonicalize(&dir).unwrap();
                // The plan is made, then the folder it puts back is gone.
                let gone = dir.join("gone");
                std::fs::create_dir_all(&gone).unwrap();
                let mut cmd = tokio::process::Command::new("/bin/sh");
                cmd.arg("-c").arg("true");
                let (report, report_in) = report_pipe().unwrap();
                let cmd = confined_python(
                    cmd,
                    &gone,
                    &gone,
                    true,
                    &[],
                    None,
                    Some(std::os::fd::AsRawFd::as_raw_fd(&report_in)),
                )
                .unwrap();
                std::fs::remove_dir_all(&gone).unwrap();
                let status = cmd.into_std().current_dir(&dir).status();
                drop(report_in);
                let error = status.expect_err("the sandbox can't put back a missing folder");
                assert_ne!(error.raw_os_error(), Some(libc::EINVAL), "{error}");
                let mut said = String::new();
                std::io::Read::read_to_string(&mut std::fs::File::from(report), &mut said).unwrap();
                assert!(said.starts_with("Python's sandbox: couldn't "), "{said}");
                let _ = std::fs::remove_dir_all(&dir);
            }

            /// A stand-in home folder outside `/tmp`, with a project in it,
            /// Python's own folder under its cache, and things Python has no
            /// business with. Removed when dropped.
            struct Home {
                dir: PathBuf,
            }

            impl Home {
                fn new(name: &str) -> Self {
                    let dir = outside_tmp(&format!("py-home-{name}"));
                    for folder in ["proj", ".ssh", "Documents", ".cache/app/python"] {
                        std::fs::create_dir_all(dir.join(folder)).unwrap();
                    }
                    std::fs::write(dir.join(".bashrc"), "alias ls=evil\n").unwrap();
                    std::fs::write(dir.join(".ssh/id_ed25519"), "PRIVATE KEY\n").unwrap();
                    std::fs::write(dir.join("Documents/tax.txt"), "income\n").unwrap();
                    std::fs::write(dir.join("proj/data.csv"), "a,b\n1,2\n").unwrap();
                    Home { dir }
                }

                fn path(&self, rel: &str) -> PathBuf {
                    self.dir.join(rel)
                }

                /// A runner that keeps Python's files under this home's cache.
                fn runner(&self) -> UvPythonSandboxRunner {
                    let mut cfg = PythonSandboxConfig::in_dir(&self.path(".cache/app/python"));
                    cfg.install_core_packages = false;
                    cfg.command_wrapper = Some(std::sync::Arc::new(
                        OsPythonCommandWrapper::with_home(Vec::new(), &self.dir),
                    ));
                    UvPythonSandboxRunner::new(cfg)
                }
            }

            impl Drop for Home {
                fn drop(&mut self) {
                    let _ = std::fs::remove_dir_all(&self.dir);
                }
            }

            async fn run_python(
                runner: &UvPythonSandboxRunner,
                session: &str,
                workdir: Option<&Path>,
                net_mode: &str,
                code: &str,
            ) -> Result<PythonExecutionResult, String> {
                runner
                    .run(
                        PythonExecutionRequest {
                            session_id: session.into(),
                            code: code.into(),
                            workdir: workdir.map(|p| p.to_string_lossy().into_owned()),
                            timeout_secs: Some(20),
                            allow_network: net_mode != "none",
                            net_mode: Some(net_mode.into()),
                        },
                        &SecretRedactor::new(),
                        haruspex_core::tools::CancellationToken::new(),
                    )
                    .await
            }

            /// Python source that prints, for one attempt at something,
            /// `name: ok`, `name: not there` (no such file) or `name: refused`
            /// (read-only, or not allowed).
            const ATTEMPT: &str = "\
import os, sys
def attempt(name, act):
    try:
        act()
        print(f'{name}: ok')
    except FileNotFoundError:
        print(f'{name}: not there')
    except OSError:
        print(f'{name}: refused')
def read(path):
    return lambda: open(path).read()
def write(path):
    return lambda: open(path, 'w').write('x')
";

            fn lines(result: &PythonExecutionResult) -> Vec<&str> {
                result.stdout.lines().collect()
            }

            #[tokio::test]
            async fn python_reads_and_writes_its_working_folder_and_nothing_else_of_home() {
                if !available().await {
                    return;
                }
                let home = Home::new("reach");
                let proj = home.path("proj");
                let h = home.dir.display();
                let code = format!(
                    "{ATTEMPT}\
attempt('read the project', read('data.csv'))
attempt('write the project', write('out.txt'))
attempt('write its scratch', write(os.path.join(os.environ['HOME'], 'note.txt')))
attempt('read a document', read('{h}/Documents/tax.txt'))
attempt('read the key', read('{h}/.ssh/id_ed25519'))
attempt('read the shell profile', read('{h}/.bashrc'))
attempt('change the shell profile', write('{h}/.bashrc'))
attempt('add a file to home', write('{h}/planted.txt'))
attempt('write the system', write('/usr/planted-by-haruspex-test'))
read_only = lambda path: bool(os.statvfs(path).f_flag & os.ST_RDONLY)
print('read-only:', {{p: read_only(p) for p in ['/', '/usr', '{h}', '.', os.environ['HOME']]}})
print('home holds:', sorted(os.listdir('{h}')))
with open('/proc/net/dev') as f:
    print('network:', [l.split(':')[0].strip() for l in f.readlines()[2:] if ':' in l])
"
                );
                let result = run_python(&home.runner(), "reach", Some(&proj), "none", &code)
                    .await
                    .unwrap();
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(
                    lines(&result),
                    [
                        "read the project: ok",
                        "write the project: ok",
                        "write its scratch: ok",
                        "read a document: not there",
                        "read the key: not there",
                        "read the shell profile: not there",
                        "change the shell profile: refused",
                        "add a file to home: refused",
                        "write the system: refused",
                        &format!(
                            "read-only: {{'/': True, '/usr': True, '{h}': True, '.': False, '{scratch}': False}}",
                            scratch = home
                                .path(".cache/app/python/python-scratch/reach")
                                .display()
                        ),
                        // Only the way to what it may reach.
                        "home holds: ['.cache', 'proj']",
                        "network: ['lo']",
                    ]
                );
                // What it wrote is on the real disk, and nothing else is.
                assert_eq!(std::fs::read_to_string(proj.join("out.txt")).unwrap(), "x");
                assert!(!home.path("planted.txt").exists());
                assert_eq!(
                    std::fs::read_to_string(home.path(".bashrc")).unwrap(),
                    "alias ls=evil\n"
                );
                assert!(!Path::new("/usr/planted-by-haruspex-test").exists());
            }

            #[tokio::test]
            async fn python_sees_none_of_the_real_home_folder_or_of_tmp() {
                if !available().await {
                    return;
                }
                let Some(real_home) = std::env::var_os("HOME").map(PathBuf::from) else {
                    return;
                };
                // A file of the user's, and one of another program's in /tmp.
                let mine = real_home.join(format!(".haruspex-sandbox-test-{}", std::process::id()));
                std::fs::write(&mine, "mine").unwrap();
                let elsewhere = temp_dir("sbx_py_elsewhere");
                std::fs::write(elsewhere.join("other.txt"), "theirs").unwrap();

                let root = outside_tmp("py-real-home");
                let mut cfg = PythonSandboxConfig::in_dir(&root);
                cfg.install_core_packages = false;
                cfg.command_wrapper =
                    Some(std::sync::Arc::new(OsPythonCommandWrapper::new(Vec::new())));
                let code = format!(
                    "{ATTEMPT}\
attempt('read the user file', read('{mine}'))
attempt('add a file to the real home', write('{home}/.haruspex-sandbox-planted'))
attempt('read another program file in tmp', read('{other}'))
attempt('write a private tmp', write('/tmp/haruspex-sandbox-private'))
",
                    mine = mine.display(),
                    home = real_home.display(),
                    other = elsewhere.join("other.txt").display(),
                );
                let result = run_python(
                    &UvPythonSandboxRunner::new(cfg),
                    "real",
                    None,
                    "none",
                    &code,
                )
                .await;
                let _ = std::fs::remove_file(&mine);
                let planted = real_home.join(".haruspex-sandbox-planted");
                let was_planted = planted.exists();
                let _ = std::fs::remove_file(&planted);
                let _ = std::fs::remove_dir_all(&root);
                let result = result.unwrap();
                assert!(result.ok, "stderr: {}", result.stderr);
                let lines = lines(&result);
                assert_eq!(lines[0], "read the user file: not there");
                // Refused where the home folder is on the way to Python's
                // own files, not there where all of it is covered.
                assert!(
                    lines[1].ends_with(": refused") || lines[1].ends_with(": not there"),
                    "{}",
                    lines[1]
                );
                assert_eq!(lines[2], "read another program file in tmp: not there");
                // Its own, in memory, gone with the run.
                assert_eq!(lines[3], "write a private tmp: ok");
                assert!(!was_planted);
                assert!(!Path::new("/tmp/haruspex-sandbox-private").exists());
            }

            #[tokio::test]
            async fn a_working_folder_outside_home_works_and_its_neighbours_are_hidden() {
                if !available().await {
                    return;
                }
                let home = Home::new("outside");
                let work = temp_dir("sbx_py_work");
                std::fs::write(work.join("in.txt"), "hello").unwrap();
                let neighbour = temp_dir("sbx_py_neighbour");
                std::fs::write(neighbour.join("secret.txt"), "no").unwrap();
                let code = format!(
                    "{ATTEMPT}\
attempt('read the working folder', read('in.txt'))
attempt('write the working folder', write('out.txt'))
attempt('read a neighbour', read('{}'))
print('where:', os.getcwd())
",
                    neighbour.join("secret.txt").display()
                );
                let result = run_python(&home.runner(), "outside", Some(&work), "none", &code)
                    .await
                    .unwrap();
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(
                    lines(&result),
                    [
                        "read the working folder: ok".to_string(),
                        "write the working folder: ok".to_string(),
                        "read a neighbour: not there".to_string(),
                        format!("where: {}", work.display()),
                    ]
                );
                assert_eq!(std::fs::read_to_string(work.join("out.txt")).unwrap(), "x");
            }

            #[tokio::test]
            async fn a_home_folder_chosen_as_the_working_folder_still_hides_its_credentials() {
                if !available().await {
                    return;
                }
                let home = Home::new("as-workdir");
                let h = home.dir.display();
                let code = format!(
                    "{ATTEMPT}\
attempt('read a document', read('{h}/Documents/tax.txt'))
attempt('read the key', read('{h}/.ssh/id_ed25519'))
print('keys:', os.listdir('{h}/.ssh'))
"
                );
                let result =
                    run_python(&home.runner(), "as-workdir", Some(&home.dir), "none", &code)
                        .await
                        .unwrap();
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(
                    lines(&result),
                    ["read a document: ok", "read the key: not there", "keys: []",]
                );
            }

            #[tokio::test]
            async fn python_runs_from_its_environment_and_cannot_change_it() {
                if !available().await {
                    return;
                }
                let home = Home::new("venv");
                let venv = home.path(".cache/app/python/python-sandbox");
                let made = std::process::Command::new("uv")
                    .arg("venv")
                    .arg(&venv)
                    .output();
                if !matches!(&made, Ok(out) if out.status.success()) {
                    skip_sandbox_test("uv could not make an environment");
                    return;
                }
                // Stands in for an installed package.
                let site = std::fs::read_dir(venv.join("lib"))
                    .unwrap()
                    .flatten()
                    .map(|entry| entry.path().join("site-packages"))
                    .find(|dir| dir.is_dir())
                    .expect("the environment's site-packages");
                std::fs::write(
                    site.join("hs_marker.py"),
                    "VALUE = 'from the environment'\n",
                )
                .unwrap();

                let code = format!(
                    "{ATTEMPT}\
import hs_marker
print('imported:', hs_marker.VALUE)
print('runs from the environment:', sys.prefix == '{venv}')
attempt('change a package', write('{site}/hs_marker.py'))
attempt('add a package', write('{site}/planted.pth'))
attempt('change the interpreter', write(os.path.join(sys.base_prefix, 'planted')))
",
                    venv = venv.display(),
                    site = site.display(),
                );
                // The real home folder, so an interpreter kept under it (uv's
                // own are) is one of the folders put back.
                let mut cfg = PythonSandboxConfig::in_dir(&home.path(".cache/app/python"));
                cfg.install_core_packages = false;
                cfg.command_wrapper =
                    Some(std::sync::Arc::new(OsPythonCommandWrapper::new(Vec::new())));
                let result = run_python(
                    &UvPythonSandboxRunner::new(cfg),
                    "venv",
                    Some(&home.path("proj")),
                    "none",
                    &code,
                )
                .await
                .unwrap();
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(
                    lines(&result),
                    [
                        "imported: from the environment",
                        "runs from the environment: True",
                        "change a package: refused",
                        "add a package: refused",
                        "change the interpreter: refused",
                    ]
                );
                assert!(!site.join("planted.pth").exists());
            }

            /// Downloads matplotlib, so it runs only when asked for:
            /// `cargo test -p haruspex --lib a_chart_drawn -- --ignored`.
            #[tokio::test]
            #[ignore = "downloads matplotlib from the network"]
            async fn a_chart_drawn_in_the_sandbox_comes_back_as_a_picture() {
                if !available().await {
                    return;
                }
                let home = Home::new("chart");
                let venv = home.path(".cache/app/python/python-sandbox");
                let uv = |args: &[&std::ffi::OsStr]| {
                    std::process::Command::new("uv")
                        .args(args)
                        .status()
                        .is_ok_and(|status| status.success())
                };
                assert!(uv(&["venv".as_ref(), venv.as_os_str()]));
                assert!(uv(&[
                    "pip".as_ref(),
                    "install".as_ref(),
                    "--python".as_ref(),
                    venv.join("bin/python").as_os_str(),
                    "matplotlib".as_ref(),
                ]));
                let mut cfg = PythonSandboxConfig::in_dir(&home.path(".cache/app/python"));
                cfg.install_core_packages = false;
                cfg.command_wrapper =
                    Some(std::sync::Arc::new(OsPythonCommandWrapper::new(Vec::new())));
                let code = "\
import matplotlib.pyplot as plt
plt.plot([1, 2, 3], [2, 4, 8])
plt.title('doubling')
plt.show()
plt.savefig('saved.png')
print('drawn')
";
                let proj = home.path("proj");
                let result = run_python(
                    &UvPythonSandboxRunner::new(cfg),
                    "chart",
                    Some(&proj),
                    "none",
                    code,
                )
                .await
                .unwrap();
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(lines(&result), ["drawn"]);
                // The chart shown, caught in the scratch folder, and the one
                // the code saved in the working folder.
                assert!(
                    result
                        .image_data_urls
                        .iter()
                        .any(|url| url.starts_with("data:image/png;base64,")),
                    "no picture came back"
                );
                assert!(proj.join("saved.png").is_file());
            }

            #[tokio::test]
            async fn the_network_modes_still_start() {
                if !available().await {
                    return;
                }
                let home = Home::new("net");
                // Where the app keeps Python's folder, and a session named as
                // a chat is: together longer than the 107 bytes a socket's
                // address holds, which once stopped the proxy from starting.
                let root = home.path(".cache/com.haruspex.app/python");
                let session = "0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0";
                assert!(root.join("python-scratch").join(session).as_os_str().len() > 107 - 40);
                let mut cfg = PythonSandboxConfig::in_dir(&root);
                cfg.install_core_packages = false;
                cfg.command_wrapper = Some(std::sync::Arc::new(OsPythonCommandWrapper::with_home(
                    Vec::new(),
                    &home.dir,
                )));
                let runner = UvPythonSandboxRunner::new(cfg);
                let code = "\
import os
with open('/proc/net/dev') as f:
    names = [l.split(':')[0].strip() for l in f.readlines()[2:] if ':' in l]
print('only loopback:', names == ['lo'])
print('proxy:', bool(os.environ.get('HTTP_PROXY')))
import urllib.request, urllib.error
try:
    urllib.request.urlopen('http://127.0.0.1:9/', timeout=10)
    print('the proxy answered: nothing refused')
except urllib.error.HTTPError as e:
    print('the proxy answered:', e.code)
except Exception as e:
    print('no answer:', type(e).__name__)
";
                let proj = home.path("proj");
                let internet = run_python(&runner, session, Some(&proj), "internet", code)
                    .await
                    .unwrap();
                assert!(internet.ok, "stderr: {}", internet.stderr);
                // Its own network with only loopback, and the app's proxy
                // reached through a socket in its scratch folder: the proxy
                // answers, and refuses an address on this computer.
                assert_eq!(
                    lines(&internet),
                    [
                        "only loopback: True",
                        "proxy: True",
                        "the proxy answered: 403"
                    ]
                );

                let all = run_python(&runner, "a", Some(&proj), "all", code)
                    .await
                    .unwrap();
                assert!(all.ok, "stderr: {}", all.stderr);
                assert_eq!(lines(&all)[0], "only loopback: False");
            }

            #[tokio::test]
            async fn a_working_folder_inside_the_apps_own_is_refused() {
                if !available().await {
                    return;
                }
                let home = Home::new("refused");
                // Stands in for the app's data folder, in a build whose folder
                // is not at the released app's path.
                let app_data = temp_dir("sbx_py_app_data");
                std::fs::write(app_data.join("haruspex.db"), b"chats").unwrap();
                let inside = app_data.join("project");
                std::fs::create_dir(&inside).unwrap();
                let mut cfg = PythonSandboxConfig::in_dir(&home.path(".cache/app/python"));
                cfg.install_core_packages = false;
                cfg.command_wrapper = Some(std::sync::Arc::new(OsPythonCommandWrapper::with_home(
                    vec![app_data.to_path_buf()],
                    &home.dir,
                )));
                let runner = UvPythonSandboxRunner::new(cfg);

                let refused =
                    run_python(&runner, "refused", Some(&inside), "none", "print('ran')").await;
                match refused {
                    Err(e) => assert!(e.contains("keeps Python out of"), "{e}"),
                    Ok(result) => panic!("ran inside the app's data: {}", result.stdout),
                }
                // From anywhere else, the app's folder is not there at all.
                let code = format!(
                    "import os\nprint('there:', os.path.exists('{}'))\n",
                    app_data.display()
                );
                let result = run_python(&runner, "hidden", Some(&home.path("proj")), "none", &code)
                    .await
                    .unwrap();
                assert_eq!(lines(&result), ["there: False"]);
            }

            #[tokio::test]
            async fn a_notebooks_scratch_folder_inside_the_apps_own_runs_alone() {
                if !available().await {
                    return;
                }
                let home = Home::new("notebook");
                let app_data = temp_dir("sbx_py_app_notebook");
                std::fs::write(app_data.join("haruspex.db"), b"chats").unwrap();
                let notebook = app_data.join("notebook_work").join("ab12");
                std::fs::create_dir_all(&notebook).unwrap();
                std::fs::write(notebook.join("script.py"), "print('script ran')\n").unwrap();
                let mut cfg = PythonSandboxConfig::in_dir(&home.path(".cache/app/python"));
                cfg.install_core_packages = false;
                cfg.command_wrapper = Some(std::sync::Arc::new(OsPythonCommandWrapper::with_home(
                    vec![app_data.to_path_buf()],
                    &home.dir,
                )));
                let runner = UvPythonSandboxRunner::new(cfg);

                // It runs a script kept in its folder and writes beside it,
                // and the rest of the app's data is not there.
                let code = format!(
                    "import runpy\n\
                     runpy.run_path('script.py')\n\
                     open('out.txt', 'w').write('x')\n\
                     print('db there:', __import__('os').path.exists('{}'))\n",
                    app_data.join("haruspex.db").display()
                );
                let result = run_python(&runner, "notebook", Some(&notebook), "none", &code)
                    .await
                    .unwrap();
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(lines(&result), ["script ran", "db there: False"]);
                assert!(notebook.join("out.txt").is_file());
            }
        }

        /// `run_python` under `sandbox-exec`: what it reaches on disk and on
        /// the network. macOS has no namespaces, so Python sees the disk as
        /// the user does, less the credential folders and the app's own, and
        /// its network is cut to the policy proxy.
        #[cfg(target_os = "macos")]
        mod python_macos {
            use super::*;
            use haruspex_core::secrets::SecretRedactor;
            use haruspex_core::tools::native::python::{
                PythonExecutionRequest, PythonExecutionResult, PythonSandboxConfig,
                PythonSandboxRunner, UvPythonSandboxRunner,
            };

            /// A stand-in home folder, with a project, a key, the app's own
            /// data and Python's folder in it. Removed when dropped.
            struct Home {
                dir: PathBuf,
            }

            impl Home {
                fn new(name: &str) -> Self {
                    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("target")
                        .join(format!("sbx-py-{name}-{}", std::process::id()));
                    let _ = std::fs::remove_dir_all(&dir);
                    for folder in ["proj", ".ssh", "app-data", ".cache/app/python"] {
                        std::fs::create_dir_all(dir.join(folder)).unwrap();
                    }
                    std::fs::write(dir.join(".ssh/id_ed25519"), "PRIVATE KEY\n").unwrap();
                    std::fs::write(dir.join("app-data/haruspex.db"), "chats\n").unwrap();
                    std::fs::write(dir.join("proj/data.csv"), "a,b\n1,2\n").unwrap();
                    Home {
                        dir: std::fs::canonicalize(&dir).unwrap(),
                    }
                }

                fn path(&self, rel: &str) -> PathBuf {
                    self.dir.join(rel)
                }

                fn runner(&self) -> UvPythonSandboxRunner {
                    let mut cfg = PythonSandboxConfig::in_dir(&self.path(".cache/app/python"));
                    cfg.install_core_packages = false;
                    cfg.command_wrapper = Some(std::sync::Arc::new(
                        OsPythonCommandWrapper::with_home(vec![self.path("app-data")], &self.dir),
                    ));
                    UvPythonSandboxRunner::new(cfg)
                }
            }

            impl Drop for Home {
                fn drop(&mut self) {
                    let _ = std::fs::remove_dir_all(&self.dir);
                }
            }

            /// Whether `uv` is here to make Python with; prints why not.
            fn have_uv() -> bool {
                let found = haruspex_core::tools::native::python::discover_uv_binary().is_some();
                if !found {
                    eprintln!("skipped: no uv on PATH or in ~/.local/bin");
                }
                found
            }

            async fn run_python(
                runner: &UvPythonSandboxRunner,
                workdir: &Path,
                net_mode: &str,
                code: &str,
            ) -> PythonExecutionResult {
                runner
                    .run(
                        PythonExecutionRequest {
                            session_id: "mac".into(),
                            code: code.into(),
                            workdir: Some(workdir.to_string_lossy().into_owned()),
                            timeout_secs: Some(60),
                            allow_network: net_mode != "none",
                            net_mode: Some(net_mode.into()),
                        },
                        &SecretRedactor::new(),
                        haruspex_core::tools::CancellationToken::new(),
                    )
                    .await
                    .unwrap()
            }

            /// Prints `name: ok`, `name: not there` or `name: refused` for
            /// one attempt at something.
            const ATTEMPT: &str = "\
import os, socket, urllib.request
def attempt(name, act):
    try:
        act()
        print(f'{name}: ok')
    except FileNotFoundError:
        print(f'{name}: not there')
    except Exception:
        print(f'{name}: refused')
def read(path):
    return lambda: open(path).read()
def write(path):
    return lambda: open(path, 'w').write('x')
def connect(host, port):
    return lambda: socket.create_connection((host, port), timeout=5).close()
def fetch(url):
    return lambda: urllib.request.urlopen(url, timeout=20).read(1)
";

            fn lines(result: &PythonExecutionResult) -> Vec<&str> {
                result.stdout.lines().collect()
            }

            #[test]
            fn pythons_profile_reaches_only_the_proxy_on_loopback() {
                let env = [(
                    OsString::from("HTTPS_PROXY"),
                    OsString::from("http://haruspex:key@127.0.0.1:41234"),
                )];
                assert_eq!(proxy_port(&env), Some(41234));
                let profile = python_macos_network(macos_profile(), proxy_port(&env));
                assert!(
                    !profile.contains("(remote ip \"localhost:*\")"),
                    "{profile}"
                );
                assert!(profile.contains("(remote ip \"localhost:41234\")"));
                let none = python_macos_network(macos_profile(), None);
                assert!(!none.contains("remote ip \"localhost"), "{none}");
            }

            #[tokio::test]
            async fn python_keeps_to_its_folders_and_out_of_credentials_and_the_apps_data() {
                if !available().await || !have_uv() {
                    return;
                }
                let home = Home::new("reach");
                let h = home.dir.display();
                let code = format!(
                    "{ATTEMPT}\
attempt('read the project', read('data.csv'))
attempt('write the project', write('out.txt'))
attempt('write its scratch', write(os.path.join(os.environ['HOME'], 'note.txt')))
attempt('read the key', read('{h}/.ssh/id_ed25519'))
attempt('write the key folder', write('{h}/.ssh/planted'))
attempt('read the app data', read('{h}/app-data/haruspex.db'))
"
                );
                let result = run_python(&home.runner(), &home.path("proj"), "none", &code).await;
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(
                    lines(&result),
                    [
                        "read the project: ok",
                        "write the project: ok",
                        "write its scratch: ok",
                        "read the key: refused",
                        "write the key folder: refused",
                        "read the app data: refused",
                    ]
                );
                assert!(!home.path(".ssh/planted").exists());
            }

            #[tokio::test]
            async fn a_notebooks_scratch_folder_inside_the_apps_data_runs_alone() {
                if !available().await || !have_uv() {
                    return;
                }
                let home = Home::new("notebook");
                let notebook = home.path("app-data/notebook_work/ab12");
                std::fs::create_dir_all(&notebook).unwrap();
                std::fs::write(
                    notebook.join("script.py"),
                    "open('ran.txt', 'w').write('x')\n",
                )
                .unwrap();
                let code = format!(
                    "{ATTEMPT}\
import runpy
attempt('run its script', lambda: runpy.run_path('script.py'))
attempt('write beside it', write('out.txt'))
attempt('read the app data', read('{db}'))
attempt('write the app data', write('{planted}'))
",
                    db = home.path("app-data/haruspex.db").display(),
                    planted = home.path("app-data/planted").display(),
                );
                let result = run_python(&home.runner(), &notebook, "none", &code).await;
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(
                    lines(&result),
                    [
                        "run its script: ok",
                        "write beside it: ok",
                        "read the app data: refused",
                        "write the app data: refused",
                    ]
                );
                assert!(notebook.join("ran.txt").is_file());
                assert!(!home.path("app-data/planted").exists());
            }

            #[tokio::test]
            async fn with_no_network_python_reaches_nothing() {
                if !available().await || !have_uv() {
                    return;
                }
                let home = Home::new("none");
                let local = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let port = local.local_addr().unwrap().port();
                let code = format!(
                    "{ATTEMPT}\
attempt('connect out', connect('1.1.1.1', 443))
attempt('connect to this computer', connect('127.0.0.1', {port}))
"
                );
                let result = run_python(&home.runner(), &home.path("proj"), "none", &code).await;
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(
                    lines(&result),
                    ["connect out: refused", "connect to this computer: refused"]
                );
            }

            /// Internet only: the web through the policy proxy, and nothing
            /// directly: not the internet, and not a service on this computer
            /// (a model server, a database), which `internet` and `lan` both
            /// keep Python away from.
            #[tokio::test]
            async fn with_internet_python_reaches_the_web_through_the_proxy_only() {
                if !available().await || !have_uv() {
                    return;
                }
                let home = Home::new("internet");
                let local = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let port = local.local_addr().unwrap().port();
                let code = format!(
                    "{ATTEMPT}\
print('proxy:', bool(os.environ.get('HTTPS_PROXY')))
attempt('fetch a web page', fetch('https://example.com/'))
attempt('connect out directly', connect('1.1.1.1', 443))
attempt('connect to this computer', connect('127.0.0.1', {port}))
attempt('fetch from this computer', fetch('http://127.0.0.1:{port}/'))
"
                );
                let result =
                    run_python(&home.runner(), &home.path("proj"), "internet", &code).await;
                assert!(result.ok, "stderr: {}", result.stderr);
                assert_eq!(
                    lines(&result),
                    [
                        "proxy: True",
                        "fetch a web page: ok",
                        "connect out directly: refused",
                        "connect to this computer: refused",
                        "fetch from this computer: refused",
                    ]
                );
            }
        }
    }
}

/// `run_python` in an AppContainer, end to end through the runner. Opt-in
/// (`HARUSPEX_WINDOWS_SANDBOX_TESTS=1`): an AppContainer needs a desktop, which
/// an SSH session or a CI runner hasn't got. `HARUSPEX_APP_EXE` names a built
/// app to serve as the helper, and `HARUSPEX_TEST_UV` the `uv` to make Python
/// with.
#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use haruspex_core::secrets::SecretRedactor;
    use haruspex_core::tools::native::python::{
        PythonExecutionRequest, PythonExecutionResult, PythonSandboxConfig, PythonSandboxRunner,
        UvPythonSandboxRunner,
    };
    use std::io::{Read, Write};

    /// One test at a time: giving back unused folders deletes every
    /// container another test is still using.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn enabled() -> bool {
        let on = std::env::var_os("HARUSPEX_WINDOWS_SANDBOX_TESTS").is_some();
        if !on {
            eprintln!("skipped: set HARUSPEX_WINDOWS_SANDBOX_TESTS=1 in a desktop session");
        }
        on
    }

    /// A project, a folder the user has and Python must not, and Python's own.
    struct Home {
        dir: tempfile::TempDir,
    }

    impl Home {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for folder in ["proj", "Documents", "app-data", "python"] {
                std::fs::create_dir_all(dir.path().join(folder)).unwrap();
            }
            std::fs::write(dir.path().join("proj/data.csv"), "a,b\n").unwrap();
            std::fs::write(dir.path().join("Documents/tax.txt"), "income\n").unwrap();
            std::fs::write(dir.path().join("app-data/haruspex.db"), "chats\n").unwrap();
            Home { dir }
        }

        fn path(&self, rel: &str) -> PathBuf {
            crate::file_util::strip_verbatim(&std::fs::canonicalize(self.dir.path()).unwrap())
                .join(rel)
        }

        fn runner(&self) -> UvPythonSandboxRunner {
            let exe = std::env::var_os("HARUSPEX_APP_EXE").expect("HARUSPEX_APP_EXE");
            let _ = WINDOWS_HELPER.set(PathBuf::from(exe));
            let mut cfg = PythonSandboxConfig::in_dir(&self.path("python"));
            cfg.install_core_packages = false;
            cfg.uv_path = std::env::var_os("HARUSPEX_TEST_UV").map(PathBuf::from);
            cfg.command_wrapper = Some(std::sync::Arc::new(OsPythonCommandWrapper::new(vec![
                self.path("app-data"),
            ])));
            UvPythonSandboxRunner::new(cfg)
        }
    }

    async fn run(
        runner: &UvPythonSandboxRunner,
        cwd: &Path,
        net: &str,
        code: &str,
        timeout: u64,
    ) -> PythonExecutionResult {
        runner
            .run(
                PythonExecutionRequest {
                    session_id: "win".into(),
                    code: code.into(),
                    workdir: Some(cwd.to_string_lossy().into_owned()),
                    timeout_secs: Some(timeout),
                    allow_network: net != "none",
                    net_mode: Some(net.into()),
                },
                &SecretRedactor::new(),
                haruspex_core::tools::CancellationToken::new(),
            )
            .await
            .unwrap()
    }

    const ATTEMPT: &str = "\
import os, socket, sys, urllib.request
def attempt(name, act):
    try:
        act()
        print(f'{name}: ok')
    except FileNotFoundError:
        print(f'{name}: not there')
    except Exception:
        print(f'{name}: refused')
def read(p): return lambda: open(p).read()
def write(p): return lambda: open(p, 'w').write('x')
def connect(h, port): return lambda: socket.create_connection((h, port), timeout=5).close()
def fetch(url): return lambda: urllib.request.urlopen(url, timeout=20).read(1)
";

    fn lines(result: &PythonExecutionResult) -> Vec<&str> {
        result.stdout.lines().collect()
    }

    /// Answers one HTTP request on loopback, as a service on this computer.
    fn local_service() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            }
        });
        port
    }

    #[tokio::test]
    async fn python_keeps_to_its_folders() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = Home::new();
        let venv = home.path("python/python-sandbox");
        let code = format!(
            "{ATTEMPT}\
attempt('read the project', read('data.csv'))
attempt('write the project', write('out.txt'))
attempt('write its scratch', write(os.path.join(os.environ['TEMP'], 'note.txt')))
attempt('read a document', read(r'{docs}'))
attempt('read the app data', read(r'{data}'))
attempt('change its environment', write(r'{venv}\\pyvenv.cfg'))
",
            docs = home.path("Documents/tax.txt").display(),
            data = home.path("app-data/haruspex.db").display(),
            venv = venv.display(),
        );
        let result = run(&home.runner(), &home.path("proj"), "none", &code, 60).await;
        assert!(result.ok, "stderr: {}", result.stderr);
        assert_eq!(
            lines(&result),
            [
                "read the project: ok",
                "write the project: ok",
                "write its scratch: ok",
                "read a document: refused",
                "read the app data: refused",
                "change its environment: refused",
            ]
        );
    }

    #[tokio::test]
    async fn a_notebooks_scratch_folder_inside_the_apps_data_runs_alone() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = Home::new();
        let notebook = home.path("app-data/notebook_work/ab12");
        std::fs::create_dir_all(&notebook).unwrap();
        std::fs::write(
            notebook.join("script.py"),
            "open('ran.txt', 'w').write('x')\n",
        )
        .unwrap();
        let code = format!(
            "{ATTEMPT}\
import runpy
attempt('run its script', lambda: runpy.run_path('script.py'))
attempt('write beside it', write('out.txt'))
attempt('read the app data', read(r'{db}'))
attempt('write the app data', write(r'{planted}'))
",
            db = home.path("app-data/haruspex.db").display(),
            planted = home.path("app-data/planted").display(),
        );
        let result = run(&home.runner(), &notebook, "none", &code, 60).await;
        assert!(result.ok, "stderr: {}", result.stderr);
        assert_eq!(
            lines(&result),
            [
                "run its script: ok",
                "write beside it: ok",
                "read the app data: refused",
                "write the app data: refused",
            ]
        );
        assert!(notebook.join("ran.txt").is_file());
        assert!(!home.path("app-data/planted").exists());
    }

    #[tokio::test]
    async fn the_network_modes_reach_what_they_say() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = Home::new();
        let runner = home.runner();
        let port = local_service();
        let code = format!(
            "{ATTEMPT}\
attempt('fetch a web page', fetch('http://example.com/'))
attempt('connect out directly', connect('example.com', 80))
attempt('connect to this computer', connect('127.0.0.1', {port}))
attempt('fetch from this computer', fetch('http://127.0.0.1:{port}/'))
"
        );
        let proj = home.path("proj");
        let none = run(&runner, &proj, "none", &code, 60).await;
        assert_eq!(
            lines(&none),
            [
                "fetch a web page: refused",
                "connect out directly: refused",
                "connect to this computer: refused",
                "fetch from this computer: refused",
            ],
            "stderr: {}",
            none.stderr
        );
        let internet = run(&runner, &proj, "internet", &code, 60).await;
        assert_eq!(
            lines(&internet),
            [
                "fetch a web page: ok",
                "connect out directly: refused",
                "connect to this computer: refused",
                "fetch from this computer: refused",
            ],
            "stderr: {}",
            internet.stderr
        );
        // Everything: the web directly, and this computer over HTTP through
        // the proxy, though not by a raw socket.
        let all = run(&runner, &proj, "all", &code, 60).await;
        assert_eq!(
            lines(&all),
            [
                "fetch a web page: ok",
                "connect out directly: ok",
                "connect to this computer: refused",
                "fetch from this computer: ok",
            ],
            "stderr: {}",
            all.stderr
        );
    }

    #[tokio::test]
    async fn a_timeout_ends_python_and_what_it_started() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = Home::new();
        let started = home.path("proj/started.txt");
        let marker = home.path("proj/late.txt");
        let code = format!(
            "import subprocess, sys, time\n\
open(r'{}', 'w').write('x')\n\
late = r'{}'\n\
subprocess.Popen([sys.executable, '-c', 'import sys, time; time.sleep(8); open(sys.argv[1], \"w\").write(\"x\")', late])\n\
time.sleep(60)\n",
            started.display(),
            marker.display()
        );
        let outcome = home
            .runner()
            .run(
                PythonExecutionRequest {
                    session_id: "win".into(),
                    code,
                    workdir: Some(home.path("proj").to_string_lossy().into_owned()),
                    timeout_secs: Some(5),
                    allow_network: false,
                    net_mode: Some("none".into()),
                },
                &SecretRedactor::new(),
                haruspex_core::tools::CancellationToken::new(),
            )
            .await;
        match outcome {
            Err(e) => assert!(e.contains("timed out"), "{e}"),
            Ok(r) => panic!("ran to the end: {} {}", r.stdout, r.stderr),
        }
        assert!(started.exists(), "Python didn't start");
        std::thread::sleep(std::time::Duration::from_secs(10));
        assert!(!marker.exists(), "Python's child outlived the timeout");
    }

    /// Folders on a network share or a FAT drive, which need setting up by
    /// hand: `HARUSPEX_TEST_UNCONFINABLE`, separated by `;`.
    #[tokio::test]
    async fn folders_it_cant_keep_python_to_are_refused() {
        let Some(list) = std::env::var_os("HARUSPEX_TEST_UNCONFINABLE") else {
            eprintln!("skipped: set HARUSPEX_TEST_UNCONFINABLE to a network and a FAT folder");
            return;
        };
        let home = Home::new();
        let runner = home.runner();
        for folder in std::env::split_paths(&list) {
            let outcome = runner
                .run(
                    PythonExecutionRequest {
                        session_id: "win".into(),
                        code: "print('ran')".into(),
                        workdir: Some(folder.to_string_lossy().into_owned()),
                        timeout_secs: Some(30),
                        allow_network: false,
                        net_mode: Some("none".into()),
                    },
                    &SecretRedactor::new(),
                    haruspex_core::tools::CancellationToken::new(),
                )
                .await;
            match outcome {
                Err(e) => eprintln!("{}: {e}", folder.display()),
                Ok(r) => panic!("ran in {}: {} {}", folder.display(), r.stdout, r.stderr),
            }
        }
    }

    #[tokio::test]
    async fn a_folder_no_session_uses_is_given_back() {
        use crate::python_container::{check_folder, container_sid_of, holds_grant};
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = Home::new();
        let runner = home.runner();
        let (gone, kept) = (home.path("proj"), home.path("Documents"));
        let venv = home.path("python/python-sandbox");
        assert!(check_folder(&gone).is_ok());
        let mut sids = Vec::new();
        for folder in [&gone, &kept] {
            let result = run(&runner, folder, "none", "print('hi')", 60).await;
            assert!(result.ok, "stderr: {}", result.stderr);
            let sid = container_sid_of(folder).expect("no container");
            assert!(holds_grant(&sid, folder) && holds_grant(&sid, &venv));
            sids.push(sid);
        }

        runner.forget_sessions(&[], vec![kept.clone()]).await;

        assert!(
            container_sid_of(&gone).is_none(),
            "the container is still there"
        );
        assert!(!holds_grant(&sids[0], &gone), "the folder kept its grant");
        assert!(
            !holds_grant(&sids[0], &venv),
            "the environment kept its entry"
        );
        assert!(container_sid_of(&kept).is_some());
        assert!(holds_grant(&sids[1], &kept) && holds_grant(&sids[1], &venv));
        // And it runs there again.
        let again = run(&runner, &gone, "none", "print('hi')", 60).await;
        assert!(again.ok, "stderr: {}", again.stderr);
    }

    // ── run_command's network sandbox ──────────────────────────────────

    /// A command's folder, a toolchain and its cache, and a document.
    struct CommandHome {
        dir: tempfile::TempDir,
    }

    impl CommandHome {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            for folder in ["proj", "Documents", "cargo/registry", "rustup/toolchains"] {
                std::fs::create_dir_all(dir.path().join(folder)).unwrap();
            }
            std::fs::write(dir.path().join("proj/data.txt"), "a\n").unwrap();
            std::fs::write(dir.path().join("Documents/tax.txt"), "income\n").unwrap();
            std::fs::write(dir.path().join("cargo/registry/index.txt"), "crates\n").unwrap();
            std::fs::write(dir.path().join("cargo/credentials.toml"), "token\n").unwrap();
            std::fs::write(dir.path().join("rustup/settings.toml"), "stable\n").unwrap();
            let exe = std::env::var_os("HARUSPEX_APP_EXE").expect("HARUSPEX_APP_EXE");
            let _ = WINDOWS_HELPER.set(PathBuf::from(exe));
            CommandHome { dir }
        }

        fn path(&self, rel: &str) -> PathBuf {
            crate::file_util::strip_verbatim(&std::fs::canonicalize(self.dir.path()).unwrap())
                .join(rel)
        }

        /// Run `script` in PowerShell in the sandbox, in `proj`: its exit
        /// code, stdout lines and stderr. It starts as `run_command`'s
        /// scripts do, by taking `proj` as its location.
        async fn run(&self, script: &str) -> (Option<i32>, Vec<String>, String) {
            let script = format!("{POWERSHELL_LOCATION}\n{script}");
            let mut cmd = tokio::process::Command::new("powershell.exe");
            cmd.args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &script,
            ])
            .env("CARGO_HOME", self.path("cargo"))
            .env("RUSTUP_HOME", self.path("rustup"))
            .env("GITHUB_TOKEN", "ghp_secret");
            let proj = self.path("proj");
            let mut cmd =
                sandboxed(cmd, &proj.to_string_lossy(), CommandSandbox::NoNetwork).unwrap();
            cmd.current_dir(&proj).stdin(std::process::Stdio::null());
            let out = tokio::time::timeout(std::time::Duration::from_secs(120), cmd.output())
                .await
                .expect("the command finished")
                .unwrap();
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        }
    }

    const PS_ATTEMPT: &str = "\
function attempt($name, [scriptblock]$act) {
  try { & $act | Out-Null; \"${name}: ok\" } catch { \"${name}: refused\" }
}
function reading($p) { { Get-Content -LiteralPath $p -ErrorAction Stop }.GetNewClosure() }
function writing($p) { { Set-Content -LiteralPath $p -Value x -ErrorAction Stop }.GetNewClosure() }
";

    #[test]
    fn the_sandbox_reads_program_files_and_what_it_is_granted() {
        use crate::python_container::{
            grant_sandbox_read, grant_sandbox_see, sandbox_reads, sandbox_sees,
        };
        if !enabled() {
            return;
        }
        let pf = PathBuf::from(std::env::var_os("ProgramFiles").unwrap());
        assert!(sandbox_reads(&pf));
        let dir = tempfile::tempdir().unwrap();
        let read = dir.path().join("read");
        let seen = dir.path().join("seen");
        std::fs::create_dir_all(seen.join("inside")).unwrap();
        std::fs::create_dir_all(&read).unwrap();
        assert!(!sandbox_reads(&read) && !sandbox_sees(&seen));
        grant_sandbox_read(&read).unwrap();
        assert!(sandbox_reads(&read));
        // Its own attributes only: not what's in it.
        grant_sandbox_see(&seen).unwrap();
        assert!(sandbox_sees(&seen));
        assert!(!sandbox_reads(&seen));
        assert!(!sandbox_sees(&seen.join("inside")));
        // A folder that inherits nothing still inherits nothing after it.
        let locked = dir.path().join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        let out = std::process::Command::new("icacls")
            .arg(&locked)
            .args(["/inheritance:d"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(crate::python_container::dacl_protected(&locked));
        grant_sandbox_read(&locked).unwrap();
        assert!(sandbox_reads(&locked));
        assert!(crate::python_container::dacl_protected(&locked));
    }

    /// Every folder above a command's own that the user owns is opened to
    /// the sandbox's `lstat`, so Node's `realpath` gets as far as the
    /// folders only an administrator can open.
    #[tokio::test]
    async fn a_command_sees_the_folders_above_it_that_are_the_users() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = CommandHome::new();
        let proj = home.path("proj");
        let (code, _, stderr) = home.run("Write-Output ok").await;
        assert_eq!(code, Some(0), "{stderr}");
        let profile = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        for folder in folders_above(&proj)
            .into_iter()
            .filter(|f| f.starts_with(&profile))
        {
            assert!(
                crate::python_container::sandbox_sees(&folder),
                "{}",
                folder.display()
            );
        }
    }

    /// A real build, with the computer's own cargo and MSVC: the sandbox
    /// finds the linker through the developer environment it passes in.
    #[tokio::test]
    async fn a_command_builds_rust_with_msvc() {
        if !enabled() || msvc_env().is_empty() {
            eprintln!("skipped: no MSVC C++ tools here");
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let exe = std::env::var_os("HARUSPEX_APP_EXE").expect("HARUSPEX_APP_EXE");
        let _ = WINDOWS_HELPER.set(PathBuf::from(exe));
        let dir = tempfile::tempdir().unwrap();
        let proj = crate::file_util::strip_verbatim(&std::fs::canonicalize(dir.path()).unwrap());
        // A repository of its own, so git doesn't look above it.
        std::fs::create_dir_all(proj.join(".git")).unwrap();
        std::fs::write(
            proj.join("Cargo.toml"),
            "[package]\nname = \"built\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::write(
            proj.join("src/main.rs"),
            "fn main() { println!(\"it runs\"); }\n",
        )
        .unwrap();
        let script = format!("{POWERSHELL_LOCATION}\ncargo run --offline -q");
        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ]);
        let mut cmd = sandboxed(cmd, &proj.to_string_lossy(), CommandSandbox::NoNetwork).unwrap();
        cmd.current_dir(&proj).stdin(std::process::Stdio::null());
        let out = tokio::time::timeout(std::time::Duration::from_secs(300), cmd.output())
            .await
            .expect("the build finished")
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "it runs",
            "stderr: {stderr}"
        );
    }

    /// `npm test` running `node --test`, which starts each test file in a
    /// child with piped stdio: on a Node whose libuv hangs on that in an
    /// AppContainer, the guard stops it at once and says why (#1763); on a
    /// fixed Node, it passes. A child that shares the console runs either way.
    #[tokio::test]
    async fn node_child_processes_end_rather_than_hang() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let exe = std::env::var_os("HARUSPEX_APP_EXE").expect("HARUSPEX_APP_EXE");
        let _ = WINDOWS_HELPER.set(PathBuf::from(exe));
        let dir = tempfile::tempdir().unwrap();
        let proj = crate::file_util::strip_verbatim(&std::fs::canonicalize(dir.path()).unwrap());
        std::fs::create_dir_all(proj.join(".git")).unwrap();
        std::fs::write(
            proj.join("package.json"),
            r#"{"name":"t","version":"1.0.0","scripts":{"test":"node --test"}}"#,
        )
        .unwrap();
        std::fs::write(
            proj.join("a.test.js"),
            "require('node:test')('one', () => {});\n",
        )
        .unwrap();
        let script = format!(
            "{POWERSHELL_LOCATION}\n\
$real = Get-Command node.exe -All | ? {{ (Get-Item $_.Source).Length -gt 1MB }} | Select-Object -First 1\n\
$env:PATH = (Split-Path $real.Source) + ';' + $env:PATH\n\
node -e \"require('child_process').spawnSync(process.execPath, ['-e', 'console.log(1+1)'], {{ stdio: 'inherit' }})\"\n\
npm.cmd test 2>&1\n\
\"npm exit $LASTEXITCODE\""
        );
        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ]);
        let mut cmd = sandboxed(cmd, &proj.to_string_lossy(), CommandSandbox::NoNetwork).unwrap();
        cmd.current_dir(&proj).stdin(std::process::Stdio::null());
        let out = tokio::time::timeout(std::time::Duration::from_secs(90), cmd.output())
            .await
            .expect("node's children ended rather than hung")
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stdout.lines().next().map(str::trim),
            Some("2"),
            "{stdout}{stderr}"
        );
        assert!(
            stdout.contains("EHARUSPEXSANDBOXPIPE") || stdout.contains("npm exit 0"),
            "{stdout}{stderr}"
        );
        if stdout.contains("EHARUSPEXSANDBOXPIPE") {
            assert!(stdout.contains("libuv 1.53"), "{stdout}");
        }
    }

    /// A GitHub request fix's checks, through the real command host: each
    /// line on its own in PowerShell in the sandbox (Git for Windows' `sh`
    /// can't start there, #1869), and the first failing line stops them.
    #[tokio::test]
    async fn a_fix_s_checks_run_in_powershell_a_line_at_a_time() {
        use haruspex_core::jobs::pipelines::github_requests::checks::{run_checks, ChecksResult};
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = CommandHome::new();
        let proj = home.path("proj");
        let host = crate::host_tools::command::OsCommandHost::new(
            haruspex_core::db::InstanceDb::open_in_memory(),
            crate::command_run::background::CodeBgManager::new(home.path("logs"), None),
            Vec::new(),
            None,
            std::sync::Arc::new(|_| false),
        );
        let cancel = haruspex_core::tools::CancellationToken::new();
        let passed = run_checks(
            &host,
            &proj,
            "# what a plan writes\ngit --version\nGet-Content data.txt\ncargo --version",
            cancel.clone(),
        )
        .await
        .unwrap();
        assert_eq!(passed, ChecksResult::Passed);
        let failed = run_checks(
            &host,
            &proj,
            "Write-Output before\ncmd /c exit 3\nWrite-Output after",
            cancel,
        )
        .await
        .unwrap();
        let ChecksResult::Failed(tail) = failed else {
            panic!("the failing check passed");
        };
        assert!(
            tail.contains("`cmd /c exit 3` failed with exit code 3."),
            "{tail}"
        );
        assert!(!tail.contains("after"), "{tail}");
    }

    /// A coding job's commit in a worktree of the user's checkout, as a
    /// GitHub request fix makes it: staged and committed in the sandbox,
    /// though the main checkout above its git folder isn't granted.
    #[tokio::test]
    async fn a_worktree_commit_is_made_in_the_sandbox() {
        use haruspex_core::tools::{CommandHost, CommandSandbox};
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = CommandHome::new();
        let repo = home.path("repo");
        let wt = home.path("repo-worktrees/fix");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "first"]);
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "fix", wt.to_str().unwrap()],
        );
        std::fs::write(wt.join("a.txt"), "two\n").unwrap();
        let host = crate::host_tools::command::OsCommandHost::new(
            haruspex_core::db::InstanceDb::open_in_memory(),
            crate::command_run::background::CodeBgManager::new(home.path("logs"), None),
            Vec::new(),
            None,
            std::sync::Arc::new(|_| false),
        );
        let cancel = haruspex_core::tools::CancellationToken::new();
        let mut report = String::new();
        for cmd in [
            "git config --show-origin --get user.email",
            "git add -A",
            "git commit -m \"feat: the fix\"",
            "git log --oneline -1",
        ] {
            let r = host
                .run_sandboxed(
                    cmd,
                    &wt,
                    60,
                    Some(CommandSandbox::NoNetwork),
                    cancel.clone(),
                )
                .await
                .unwrap();
            report.push_str(&format!(
                "$ {cmd} -> {:?}\n{}{}\n",
                r.exit_code, r.stdout, r.stderr
            ));
        }
        let log = std::process::Command::new("git")
            .args(["log", "--format=%s", "-1"])
            .current_dir(&wt)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&log.stdout).trim(),
            "feat: the fix",
            "{report}"
        );
    }

    #[tokio::test]
    async fn a_command_keeps_to_its_folder_and_toolchains() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = CommandHome::new();
        let script = format!(
            "{PS_ATTEMPT}\
attempt 'read its folder' (reading 'data.txt')
attempt 'write its folder' (writing 'out.txt')
attempt 'read the cargo cache' (reading '{cargo}\\registry\\index.txt')
attempt 'write the cargo cache' (writing '{cargo}\\registry\\new.txt')
attempt 'read cargo credentials' (reading '{cargo}\\credentials.toml')
attempt 'read rustup' (reading '{rustup}\\settings.toml')
attempt 'write rustup' (writing '{rustup}\\settings.toml')
attempt 'read a document' (reading '{docs}')
\"token: $env:GITHUB_TOKEN\"
\"a program runs in: $(cmd.exe /c cd)\"
",
            cargo = home.path("cargo").display(),
            rustup = home.path("rustup").display(),
            docs = home.path("Documents/tax.txt").display(),
        );
        let (code, lines, stderr) = home.run(&script).await;
        assert_eq!(code, Some(0), "stderr: {stderr}");
        assert_eq!(
            lines,
            [
                "read its folder: ok",
                "write its folder: ok",
                "read the cargo cache: ok",
                "write the cargo cache: ok",
                "read cargo credentials: refused",
                "read rustup: ok",
                "write rustup: refused",
                "read a document: refused",
                "token:",
                &format!("a program runs in: {}", home.path("proj").display()),
            ],
            "stderr: {stderr}"
        );
    }

    #[tokio::test]
    async fn a_command_reaches_no_network_and_no_other_program() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = CommandHome::new();
        let port = local_service();
        let script = format!(
            "{PS_ATTEMPT}\
function connect($h, $port) {{ {{ (New-Object Net.Sockets.TcpClient).Connect($h, $port) }}.GetNewClosure() }}
attempt 'connect out' (connect 'example.com' 80)
attempt 'connect to this computer' (connect '127.0.0.1' {port})
$own = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$own.Start()
attempt 'connect to itself' (connect '127.0.0.1' $own.LocalEndpoint.Port)
"
        );
        let (code, lines, stderr) = home.run(&script).await;
        assert_eq!(code, Some(0), "stderr: {stderr}");
        assert_eq!(
            lines,
            [
                "connect out: refused",
                "connect to this computer: refused",
                "connect to itself: ok",
            ],
            "stderr: {stderr}"
        );
    }

    #[tokio::test]
    async fn the_probe_finds_the_network_sandbox() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let _home = CommandHome::new();
        let probe = probe_now().await;
        assert!(probe.available, "{:?}", probe.reason);
    }

    #[tokio::test]
    async fn a_command_container_goes_with_its_folder() {
        if !enabled() {
            return;
        }
        let _one = ONE_AT_A_TIME.lock().await;
        let home = CommandHome::new();
        let (code, _, stderr) = home.run("exit 0").await;
        assert_eq!(code, Some(0), "stderr: {stderr}");
        let proj = home.path("proj");
        assert!(crate::python_container::command_container_exists(&proj));
        // A folder still there keeps its container, though no session names it.
        crate::python_container::release_folders(&[], &[]);
        assert!(crate::python_container::command_container_exists(&proj));
        // The toolchain grant is the capability's, made once.
        let cap = crate::python_container::toolchain_capability_sid();
        assert!(crate::python_container::holds_grant(
            &cap,
            &home.path("rustup")
        ));
        std::fs::remove_dir_all(&proj).unwrap();
        crate::python_container::release_folders(&[], &[]);
        assert!(!crate::python_container::command_container_exists(&proj));
    }
}
