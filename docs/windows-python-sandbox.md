# Windows Python sandbox

How `run_python` is confined on Windows, and why. Built for #1545; the code is
`src-tauri/src/python_container.rs` and its `windows.rs`, with the wrapper in
`command_sandbox.rs` (`windows_python`) and the pipe proxy in
`haruspex-core`'s `python_proxy.rs`.

On Linux and macOS, `run_python` runs the model's code in a sandbox that keeps
it to its working folder and cuts its network to the policy proxy
(`command_sandbox.rs`, `python_confine.rs`). On Windows it runs with the
user's full access. It now runs in an AppContainer, the same isolation Store
apps get. What follows was measured on wintest (Windows 11, an ordinary user,
no elevation) before it was built, and the tests below hold it to that.

## What an AppContainer gives us

A process started in an AppContainer runs with a token that carries a
package SID of its own. The file system, the registry, named pipes and the
network all check that SID, and almost nothing grants it access. Measured
with a probe on wintest, from the logged-in desktop session:

- It reads and writes only folders granted to its SID. The user's
  Documents, `.ssh`, home folder listing, and a stand-in for the app's data
  were all refused; system files (`C:\Windows\win.ini`) stay readable, as on
  Linux.
- `TEMP` and `LOCALAPPDATA` are redirected to the container's own profile
  folder, so a library writing to its temp folder writes somewhere
  harmless.
- With no network capability it reaches nothing outside, and it can never
  reach another process on loopback. It can talk to itself on loopback (its
  own server and client), and it can open a named pipe whose DACL names its
  SID.
- With the `internetClient` capability it reaches the internet.
- Killing the process that holds its job object (kill-on-close) took Python
  and the child it had started down with it.

The python.org interpreter and a `uv`-managed venv both run, `ssl` loads,
and the venv can't be written. Over SSH none of that holds: the session's
window station gives an AppContainer no desktop, so anything that loads
`user32` (the venv launcher, OpenSSL) fails with `0xC0000142`. Tests have to
run in the desktop session, as `scripts/ci-runner`'s UI suites already do.

## The design

**One container per working folder.** The container's name is derived from
the folder (`Haruspex.Python.<hash>`), so two sessions on one project share
it and a session on another project can't read this one. A conversation
with no working folder gets one per scratch folder. A profile is made with
`CreateAppContainerProfile` the first time and found with
`DeriveAppContainerSidFromAppContainerName` after that.

**Grants, made once and kept.** Before a run, the container's SID is given
an inheritable entry, by `SetNamedSecurityInfoW` on the top folder, which
Windows propagates to what is already inside:

| Folder                                             | Access           |
| -------------------------------------------------- | ---------------- |
| The working folder                                 | modify           |
| The run's scratch folder                           | modify           |
| The venv                                           | read and execute |
| The interpreter the venv points at, links resolved | read and execute |

Granting a 50,000-file tree this way took 4 s; `icacls /T` took 23 s.
Since a grant persists, that cost is paid on a folder's first Python run,
not every run. The interpreter has to be the resolved one: `uv` reaches
`cpython-3.12-…` through a junction, and a grant on the junction doesn't
reach the real folder (Python then fails at start-up).

**Grants come off when no session uses the folder.** Each profile's
description is its working folder. When a chat or Code session is deleted,
from the window or Remote control, and at every start-up, core
(`forget_python_sessions`) lists the folders that chats and Code sessions
still name, plus the scratch folders left, and `release_folders` deletes every
`Haruspex.Python.*` profile outside that list, taking its grant off its
folder. Entries on the shared venv and interpreter whose AppContainer SID
has no profile any more come off too, in one pass per folder. A deleted
session's scratch folder goes with it, on every system. A dev build and an
installed app on one machine share profiles, so each removes the other's;
the next run grants the folder again, with the same SID, since a container's
SID comes from its name.

The app's own folders need no hiding: they're never granted. A working
folder inside one is refused, as on Linux.

**A helper process launches it.** `CreateProcess` with
`PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` can't be expressed as a
`tokio::process::Command`, which is what `PythonCommandWrapper` returns. As
on Linux, the app runs itself as the helper (`HELPER_FLAG`): the wrapper
returns a command for the app's own executable, and the helper creates the
container, makes the grants, starts Python suspended in a kill-on-close job,
resumes it, and exits with its exit code. Python inherits the helper's
standard handles, so output capture and the runner's timeout (which kills
the helper, and through the job everything under it) work as they do now.
Python is started with `CREATE_NO_WINDOW`, since the app is a GUI program
and a console window would otherwise flash up.

The helper's environment is the runner's, which is cut down, plus
`SystemRoot` and the like and the profile folders (`USERPROFILE`, `APPDATA`,
`LOCALAPPDATA`, `TMP`, `TEMP`). Windows repoints those at the container's own
folders as it starts the process, and without them `CreateProcess` fails
with `ERROR_ENVVAR_NOT_FOUND`.

**Network through the policy proxy, by named pipe.** For **Internet only**
and **Internet and local network**, the container gets no network
capability, and the policy proxy (`python_proxy.rs`) listens on a named pipe
that any AppContainer may open (`ALL APPLICATION PACKAGES`, at low
integrity). The core doesn't know the container's SID; the pipe is keyed
instead, as the TCP proxy is, so another container that finds it gets a 403. Python reaches it the way it does on
Linux: the preamble starts a server on `127.0.0.1` inside the container and
forwards each connection to the pipe, and `HTTP(S)_PROXY` point at that
server. The proxy then enforces internet versus LAN after DNS, exactly as it
does for Linux, and applies Settings → Network → Network Proxy upstream.

The forwarding has to use overlapped I/O (`_winapi` with
`FILE_FLAG_OVERLAPPED`, what `multiprocessing.connection` uses). A pipe
opened with plain `open()` is half-duplex in practice: a write waits behind
a pending read, which was measured to block indefinitely.

**Everything, including this computer** gets `internetClient` and
`privateNetworkClientServer`, and the proxy in its `all` mode for loopback.
Only HTTP reaches this computer there, through the proxy: a raw socket to a
local service can't, because exempting a container from loopback isolation
needs an administrator. That's a difference from Linux and macOS that the
`search-and-network` guide page would have to state.

**No network** gets no capability and no proxy.

## What it doesn't cover

- Folders on a network drive (an AppContainer can't open them) or on a drive
  that holds no permissions (FAT32, exFAT). `check_folder` refuses the run
  with a message before the helper starts, rather than running unconfined.
- `run_command` (`CommandSandbox::NoNetwork`) still refuses to run on
  Windows. The helper doesn't fit it as it is: `NoNetwork` promises only no
  network, but an AppContainer also shuts out the user's files, so `cargo`
  and `npm` would lose their toolchains (`~\.cargo`, `~\.rustup`,
  `AppData`) unless those were granted too.
- Files Python creates are owned by the user and carry the container's
  entry by inheritance; removing the grant clears it from those too.

## Testing

Unit tests for the parts that don't need Windows (container naming, the
grant list, link resolution). The behaviour itself runs as `#[cfg(windows)]`
tests mirroring the Linux and macOS ones (what Python reaches on disk and on
the network, that the venv can't be changed, that a timeout kills its
children). They need a desktop, which neither `remote-test.sh windows
unit` (it runs over SSH) nor a GitHub Windows runner has, so they are
opt-in (`HARUSPEX_WINDOWS_SANDBOX_TESTS=1`). Run them on wintest with
`scripts/ci-runner/remote-test.sh windows sandbox`, which starts them in the
desktop session.
