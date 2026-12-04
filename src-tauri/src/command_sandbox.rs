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
    // failure path's message is built only on the way out.
    unsafe {
        out.as_std_mut().pre_exec(move || {
            enter_with_net(&prepared, isolate_network)
                .and_then(|()| become_init())
                .map_err(|f| std::io::Error::new(f.error.kind(), f.message_for("Python's sandbox")))
        });
    }
    Ok(out)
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
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.arg("-c").arg("true").env_clear();
            let outcome = confined_python(cmd, &scratch, &scratch, true, hidden, home)
                .and_then(|cmd| {
                    let mut cmd = cmd.into_std();
                    cmd.current_dir(&scratch)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                    cmd.status().map_err(|e| e.to_string())
                })
                .and_then(|status| {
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
/// hidden one, since the sandbox cannot hide a folder it works in.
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
    // Windows programs look for these, and the runner's environment has none.
    // The profile folders matter more: starting an AppContainer process,
    // Windows points them at the container's own folders, and fails
    // (`ERROR_ENVVAR_NOT_FOUND`) when they aren't there to point.
    for name in [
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
    ] {
        if env.iter().all(|(k, _)| !k.eq_ignore_ascii_case(name)) {
            if let Some(value) = std::env::var_os(name) {
                env.push((name.into(), value));
            }
        }
    }
    let exe = match WINDOWS_HELPER.get() {
        Some(exe) => exe.clone(),
        None => std::env::current_exe()
            .map_err(|e| format!("Python's sandbox: couldn't find the app to start it: {e}"))?,
    };
    let mut out = tokio::process::Command::new(exe);
    out.arg(HELPER_FLAG)
        .arg("--python")
        .args(launch.to_args())
        .env_clear()
        .envs(env);
    Ok(out)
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
    let apparmor =
        std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
            .is_ok_and(|v| v.trim() == "1");
    // Podman marks its containers with the first, Docker with the second.
    let container = ["/run/.containerenv", "/.dockerenv"]
        .iter()
        .any(|marker| Path::new(marker).exists());
    blocked_reason_on(error, apparmor, container)
}

/// [`blocked_reason`] for a system where AppArmor restricts user namespaces
/// (`apparmor`), and Haruspex runs in a container (`container`).
///
/// A container blocks the sandbox one of two ways: its seccomp profile
/// refuses the namespaces (Docker's default), or it hides parts of `/proc`,
/// so the kernel won't mount a new one (Podman's and Docker's default). A
/// privileged container allows both, and distrobox and toolbox make theirs
/// privileged.
#[cfg(unix)]
fn blocked_reason_on(error: &str, apparmor: bool, container: bool) -> String {
    const IN_CONTAINER: &str = "This system blocks the network sandbox: Haruspex is running in a container. Run it outside the container, or in distrobox or toolbox.";
    let denied = error.contains("Operation not permitted") || error.contains("Permission denied");
    if !denied {
        return error.to_string();
    }
    if error.contains("mount its /proc") {
        return IN_CONTAINER.to_string();
    }
    // Where a refused user namespace shows: Ubuntu's AppArmor rule lets
    // `unshare` through and refuses the first write after it (setgroups).
    let namespace_step = ["make its namespaces", "turn off setgroups", "map its"]
        .iter()
        .any(|step| error.contains(step));
    if !namespace_step {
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
        assert!(
            in_container.contains("distrobox or toolbox"),
            "{in_container}"
        );
        // A hidden /proc means a container even where no marker says so.
        assert_eq!(blocked_reason_on(proc, false, false), in_container);
        assert!(blocked_reason_on(ns, true, true).contains("AppArmor"));
        // Ubuntu 24.04: the namespaces are made, and setgroups is refused.
        let ubuntu =
            "Network sandbox: couldn't turn off setgroups: Permission denied (os error 13)";
        assert!(blocked_reason_on(ubuntu, true, false).contains("AppArmor"));
        assert_eq!(blocked_reason_on(ns, false, true), in_container);
        assert!(blocked_reason_on(ns, false, false).contains("doesn't allow unprivileged"));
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
        mod python {
            use super::*;
            use haruspex_core::secrets::SecretRedactor;
            use haruspex_core::tools::native::python::{
                PythonExecutionRequest, PythonExecutionResult, PythonSandboxConfig,
                PythonSandboxRunner, UvPythonSandboxRunner,
            };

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
                    eprintln!("skipped: uv could not make an environment");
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
}
