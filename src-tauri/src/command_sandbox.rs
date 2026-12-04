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
//! **Windows** (and WSL) has none: [`CommandSandbox::NoNetwork`] refuses to
//! run anything there.
//!
//! The environment is cut to [`KEPT_VARS`] (and `LC_*`) everywhere, and
//! anything that looks like a secret is dropped even if a later list keeps it.

use serde::{Deserialize, Serialize};
use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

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
}

/// The app's first argument when it is started as the sandbox's helper.
pub const HELPER_FLAG: &str = "--haruspex-command-sandbox";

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
#[cfg_attr(not(unix), allow(dead_code))]
fn kept(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let secret = SECRET_PARTS.iter().any(|p| upper.contains(p))
        || AGENT_VARS.contains(&upper.as_str())
        || upper.starts_with("GITHUB_");
    !secret && (KEPT_VARS.contains(&name) || name.starts_with("LC_"))
}

#[cfg_attr(not(unix), allow(dead_code))]
/// `vars` cut to what a sandboxed command keeps, with the AppImage's own
/// entries taken out of the path lists (`env_util::appimage_env_fixes`).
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
    for fix in crate::env_util::appimage_env_fixes() {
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
}

#[cfg(target_os = "linux")]
fn prepare(home: Option<&Path>, cwd: &Path) -> Prepared {
    prepare_keeping(home, &[cwd], &[])
}

#[cfg(target_os = "linux")]
fn prepare_keeping(home: Option<&Path>, keep_paths: &[&Path], also_hide: &[PathBuf]) -> Prepared {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: getuid and getgid can't fail.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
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
        format!("Network sandbox: couldn't {}: {}", self.step, self.error)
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
/// Enters the sandbox and execs the program with the scrubbed environment;
/// never returns. Run from `main` before anything else starts a thread.
#[cfg(target_os = "linux")]
pub fn helper_main(args: Vec<OsString>) -> ! {
    use std::io::Write;
    use std::os::unix::process::CommandExt;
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

/// Wrap a prepared `uv` Python command in the OS sandbox, keeping the
/// environment the caller built for it. The credential folders of the real
/// `$HOME` are hidden even though Python is given its scratch folder as
/// `HOME`, and so is every folder in `hidden`: the running app's own.
///
/// Refuses a working folder inside a hidden one, since the sandbox cannot
/// hide a folder it works in.
pub fn sandboxed_python(
    cmd: tokio::process::Command,
    cwd: &Path,
    scratch: &Path,
    isolate_network: bool,
    hidden: &[PathBuf],
) -> Result<tokio::process::Command, String> {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let cwd = canonical(cwd);
    let scratch = canonical(scratch);
    let hidden: Vec<PathBuf> = hidden.iter().map(|p| canonical(p)).collect();
    for kept in [&cwd, &scratch] {
        if let Some(dir) = hidden.iter().find(|dir| kept.starts_with(dir)) {
            return Err(format!(
                "Python can't run in {}: it is inside {}, which the sandbox keeps Python out of",
                kept.display(),
                dir.display()
            ));
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let real_home = std::env::var_os("HOME").map(PathBuf::from);
        let prepared = prepare_keeping(real_home.as_deref(), &[&cwd, &scratch], &hidden);
        let mut out = cmd;
        // SAFETY: `enter_with_net` and `become_init` only invoke async-signal-safe syscalls.
        unsafe {
            out.as_std_mut().pre_exec(move || {
                enter_with_net(&prepared, isolate_network)
                    .and_then(|()| become_init())
                    .map_err(|f| std::io::Error::new(f.error.kind(), f.message()))
            });
        }
        Ok(out)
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
        let real_home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|p| canonical(&p))
            .unwrap_or_else(|| PathBuf::from("/var/empty"));
        let mut profile = if isolate_network {
            macos_profile()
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
        out.arg("-p")
            .arg(profile)
            .arg(program)
            .args(args)
            .env_clear()
            .envs(env);
        Ok(out)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (scratch, isolate_network);
        Ok(cmd)
    }
}

/// Connects this module to `haruspex-core`'s
/// [`haruspex_core::tools::native::python::PythonCommandWrapper`].
pub struct OsPythonCommandWrapper {
    /// The running app's own folders, which sandboxed Python must not read.
    hidden: Vec<PathBuf>,
}

impl OsPythonCommandWrapper {
    pub fn new(hidden: Vec<PathBuf>) -> Self {
        Self { hidden }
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
        sandboxed_python(cmd, cwd, scratch, isolate_network, &self.hidden)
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
                .map_err(|f| std::io::Error::new(f.error.kind(), f.message()))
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

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn wrap(
    _program: OsString,
    _args: Vec<OsString>,
    _env: Vec<(OsString, OsString)>,
    _cwd: &str,
) -> Result<tokio::process::Command, String> {
    Err("The network sandbox needs Linux or macOS.".to_string())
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
fn only_loopback(net_dev: &str) -> bool {
    let names: Vec<&str> = net_dev
        .lines()
        .filter_map(|l| l.split_once(':').map(|(name, _)| name.trim()))
        .collect();
    names == ["lo"]
}

/// The sentence for a sandbox that couldn't start.
#[cfg(unix)]
fn blocked_reason(error: &str) -> String {
    let namespaces = error.contains("make its namespaces") || error.contains("map its");
    let denied = error.contains("Operation not permitted") || error.contains("Permission denied");
    if namespaces && denied {
        let apparmor =
            std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
                .is_ok_and(|v| v.trim() == "1");
        return if apparmor {
            "This system blocks the network sandbox: AppArmor restricts unprivileged user namespaces.".to_string()
        } else {
            "This system blocks the network sandbox: it doesn't allow unprivileged user namespaces."
                .to_string()
        };
    }
    error.to_string()
}

#[cfg(unix)]
async fn probe_now() -> SandboxProbe {
    let fail = |reason: String| SandboxProbe {
        available: false,
        reason: Some(reason),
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

#[cfg(not(unix))]
async fn probe_now() -> SandboxProbe {
    SandboxProbe {
        available: false,
        reason: Some("The network sandbox needs Linux or macOS.".to_string()),
    }
}

/// Whether [`CommandSandbox::NoNetwork`] works here. Checked once per run of
/// the app: two sandboxed runs, `true` and a look at the network.
#[tauri::command]
pub async fn command_sandbox_probe() -> SandboxProbe {
    static PROBE: tokio::sync::OnceCell<SandboxProbe> = tokio::sync::OnceCell::const_new();
    PROBE.get_or_init(probe_now).await.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[tokio::test]
    async fn a_wsl_command_is_refused_without_running() {
        let err = crate::code_tools::run_command_capture(
            "echo hi".to_string(),
            "/home/me".to_string(),
            Some(5),
            "sbx-wsl".to_string(),
            Some(crate::shell::kind::ShellSelection::Wsl {
                distro: "Ubuntu".to_string(),
            }),
            None,
            Some(CommandSandbox::NoNetwork),
        )
        .await
        .unwrap_err();
        assert!(err.contains("WSL"), "{err}");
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
                eprintln!("skipped: {}", probe.reason.unwrap_or_default());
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
            if !available().await
                || std::process::Command::new("python3")
                    .arg("-V")
                    .output()
                    .is_err()
            {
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
        /// The Tauri command's own path. No memory limit: in tests the
        /// namespaces are entered from a `pre_exec` hook, which systemd-run's
        /// wrapper doesn't carry (the app's helper is plain argv).
        async fn capture(command: &str, sandbox: Option<CommandSandbox>) -> String {
            let dir = temp_dir("sbx_capture");
            let res = crate::code_tools::run_command_capture(
                command.to_string(),
                dir.to_string_lossy().into_owned(),
                Some(10),
                format!("sbx-{}", std::process::id()),
                None,
                None,
                sandbox,
            )
            .await
            .unwrap();
            assert_eq!(res.exit_code, Some(0), "{}", res.stderr);
            res.stdout
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn run_command_capture_runs_in_the_sandbox_only_when_asked() {
            if !available().await {
                return;
            }
            let inside = capture("cat /proc/net/dev", Some(CommandSandbox::NoNetwork)).await;
            assert!(only_loopback(&inside), "{inside}");
            let outside = capture("cat /proc/net/dev", None).await;
            assert!(!only_loopback(&outside), "the host has only lo:\n{outside}");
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
        #[tokio::test]
        async fn os_python_command_wrapper_isolates_netns_and_hides_credentials() {
            if !available().await {
                return;
            }
            use haruspex_core::secrets::SecretRedactor;
            use haruspex_core::tools::native::python::{
                PythonExecutionRequest, PythonSandboxConfig, PythonSandboxRunner,
                UvPythonSandboxRunner,
            };
            let dir = temp_dir("sbx_py");
            // Stands in for the app's data folder, in a build whose folder is
            // not at the released app's path.
            let app_data = temp_dir("sbx_py_app_data");
            std::fs::write(app_data.join("haruspex.db"), b"chats").unwrap();
            let mut cfg = PythonSandboxConfig::in_dir(&dir);
            cfg.install_core_packages = false;
            cfg.command_wrapper = Some(std::sync::Arc::new(OsPythonCommandWrapper::new(vec![
                app_data.to_path_buf(),
            ])));
            let runner = UvPythonSandboxRunner::new(cfg);
            let redactor = SecretRedactor::new();

            // 1. In `internet` mode, the kernel netns has only `lo` (no raw host network),
            //    HTTP_PROXY points to our UDS bridge, and ~/.ssh is empty/hidden.
            let real_home = std::env::var("HOME").unwrap_or_default();
            let app_data_path = app_data.to_string_lossy().into_owned();
            let code = format!(
                "import os\n\
                 with open('/proc/net/dev') as f:\n\
                 \x20   print('NETDEV:', [l.split(':')[0].strip() for l in f.readlines()[2:] if ':' in l])\n\
                 print('HAS_PROXY:', bool(os.environ.get('HTTP_PROXY')))\n\
                 ssh_dir = os.path.join({real_home:?}, '.ssh')\n\
                 print('SSH_ENTRIES:', len(os.listdir(ssh_dir)) if os.path.isdir(ssh_dir) else 0)\n\
                 print('APP_DATA_ENTRIES:', len(os.listdir({app_data_path:?})))\n"
            );
            let res = runner
                .run(
                    PythonExecutionRequest {
                        session_id: "os-sbx-1".into(),
                        code,
                        workdir: None,
                        timeout_secs: Some(15),
                        allow_network: true,
                        net_mode: Some("internet".into()),
                    },
                    &redactor,
                    haruspex_core::tools::CancellationToken::new(),
                )
                .await
                .unwrap();
            assert!(res.ok, "stderr: {}", res.stderr);
            assert!(
                res.stdout.contains("NETDEV: ['lo']"),
                "expected isolated netns with only lo, got: {}",
                res.stdout
            );
            assert!(
                res.stdout.contains("HAS_PROXY: True"),
                "expected HTTP_PROXY UDS bridge, got: {}",
                res.stdout
            );
            assert!(
                res.stdout.contains("SSH_ENTRIES: 0"),
                "expected real ~/.ssh hidden behind empty tmpfs, got: {}",
                res.stdout
            );
            assert!(
                res.stdout.contains("APP_DATA_ENTRIES: 0"),
                "expected the app's data folder hidden, got: {}",
                res.stdout
            );

            // 2. A working folder inside the app's data would stop it being
            //    hidden, so the run is refused.
            let inside = app_data.join("project");
            std::fs::create_dir(&inside).unwrap();
            let refused = runner
                .run(
                    PythonExecutionRequest {
                        session_id: "os-sbx-2".into(),
                        code: "print('ran')".into(),
                        workdir: Some(inside.to_string_lossy().into_owned()),
                        timeout_secs: Some(15),
                        allow_network: false,
                        net_mode: None,
                    },
                    &redactor,
                    haruspex_core::tools::CancellationToken::new(),
                )
                .await;
            match refused {
                Err(e) => assert!(e.contains("keeps Python out of"), "{e}"),
                Ok(res) => panic!("ran inside the app's data: {}", res.stdout),
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
