//! Running a detected browser headless, and cleaning up after it.
//!
//! Every flag here was earned during investigation; the comments say which
//! failure each one prevents, because all of them fail *silently* — the wrong
//! flag set produces an empty page rather than an error, which reads exactly
//! like a site that returned nothing.

use super::detect::DetectedBrowser;
use crate::orphans::Owner;
use crate::proxy::bypass::{parse_bypass_list, BypassEntry};
use crate::proxy::ProxyConfig;
use log::{info, warn};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// How long to wait for the browser to write its DevToolsActivePort file and
/// answer on the debugging port. Generous: a cold Chrome on a slow disk is the
/// worst case, and measured warm start is 0.19s.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);

/// Prefix for the throwaway profile directory. Also the marker used to sweep
/// browsers left behind by a crash — matching on this rather than on the
/// process name is what keeps the user's own Chrome untouched.
pub(crate) const PROFILE_PREFIX: &str = "haruspex-browser-";

/// Makes two profiles started in the same nanosecond different.
static PROFILE_COUNTER: AtomicU32 = AtomicU32::new(0);

/// The flags for a browser that draws WebGL (`check_3d`).
///
/// Headless Chromium has no GPU here (on Linux it reaches one only through a
/// display, see `integrations::mcp::install`), and recent Chrome no longer
/// falls back to SwiftShader for WebGL unless told to: WebGL is just missing.
/// ANGLE on SwiftShader draws it on the CPU, which is slower than a GPU but
/// works on every machine and needs no display. `check_3d` draws a few still sheets,
/// not a running scene, so the CPU is fast enough.
///
/// A tab opened by CDP can count as hidden, and a hidden page's timers and
/// animation frames are throttled; the three `disable-*background*` flags
/// keep a render from stalling for that.
pub(crate) const WEBGL_ARGS: &[&str] = &[
    "--use-angle=swiftshader",
    "--enable-unsafe-swiftshader",
    "--ignore-gpu-blocklist",
    "--enable-webgl",
    "--window-size=1280,1024",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
    // Everything it loads is on loopback; no system proxy has a say.
    "--no-proxy-server",
    "--mute-audio",
];

/// A running headless browser, owned by the caller. Dropping it kills the
/// process and removes the profile.
pub(crate) struct BrowserProcess {
    child: Option<Child>,
    profile_dir: PathBuf,
    /// Debugging port the browser actually bound (never assumed).
    pub(crate) port: u16,
    /// Set once `close()` has run, so `Drop` does not repeat the work.
    closed: bool,
}

/// A plausible desktop Chrome user-agent for the detected version.
///
/// **Load-bearing, not cosmetic.** Without `--user-agent` the browser
/// advertises `HeadlessChrome/...`, and Startpage responds by silently
/// redirecting to its homepage: zero results, no error, nothing in the logs to
/// explain it. With an ordinary Chrome UA the identical URL renders ten
/// results. The major version is taken from the browser we actually launched
/// so the claim stays plausible as it updates, rather than pinning a number
/// that ages into a lie.
pub(super) fn user_agent_for(version_line: &str) -> String {
    let major = version_line
        .split_whitespace()
        .find_map(|token| token.split('.').next()?.parse::<u32>().ok())
        .unwrap_or(151);
    #[cfg(target_os = "windows")]
    let platform = "Windows NT 10.0; Win64; x64";
    #[cfg(target_os = "macos")]
    let platform = "Macintosh; Intel Mac OS X 10_15_7";
    #[cfg(all(unix, not(target_os = "macos")))]
    let platform = "X11; Linux x86_64";
    format!(
        "Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/{major}.0.0.0 Safari/537.36"
    )
}

/// The flags that send the browser through the search proxy: none when no
/// manual proxy is set.
///
/// Chrome cannot take a password on the command line (it asks for one in a
/// dialog a headless browser never shows), so a proxy that needs one is
/// refused here. The caller falls back to the plain rotation, which does use
/// it, rather than searching around the proxy.
///
/// Chrome already reaches loopback directly unless told `<-loopback>`, which
/// matches the carve-out `apply_proxy` makes.
pub(crate) fn proxy_args(proxy: Option<&ProxyConfig>) -> Result<Vec<String>, String> {
    let Some(cfg) = proxy.filter(|c| c.mode == "manual" && !c.url.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    let parsed = url::Url::parse(cfg.url.trim()).map_err(|_| "the proxy URL is not valid")?;
    if !parsed.username().is_empty() || parsed.password().is_some() || cfg.password_ref.is_some() {
        return Err(
            "Browser search cannot use a proxy that needs a password; using the standard \
             rotation instead."
                .to_string(),
        );
    }
    let scheme = match parsed.scheme() {
        // Chrome's socks5 already resolves names at the proxy.
        "socks5h" => "socks5",
        s => s,
    };
    let host = parsed.host_str().ok_or("the proxy URL has no host")?;
    let server = match parsed.port_or_known_default() {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    };
    let mut args = vec![format!("--proxy-server={server}")];
    let bypass = chrome_bypass_list(&parse_bypass_list(&cfg.bypass));
    if !bypass.is_empty() {
        args.push(format!("--proxy-bypass-list={bypass}"));
    }
    Ok(args)
}

/// The Proxy Bypass List in Chrome's syntax. A host entry matches the host
/// and its subdomains, as it does for every other request.
fn chrome_bypass_list(entries: &[BypassEntry]) -> String {
    let mut rules = Vec::new();
    for entry in entries {
        match entry {
            BypassEntry::Cidr(net) => rules.push(net.to_string()),
            BypassEntry::Ip(std::net::IpAddr::V6(ip)) => rules.push(format!("[{ip}]")),
            BypassEntry::Ip(ip) => rules.push(ip.to_string()),
            BypassEntry::Host(host) => {
                rules.push(host.clone());
                rules.push(format!("*.{host}"));
            }
        }
    }
    rules.join(";")
}

impl BrowserProcess {
    /// Launch `browser` headless for search and wait until its debugging port
    /// answers. `extra_args` are [`proxy_args`].
    pub(super) fn launch(browser: &DetectedBrowser, extra_args: &[String]) -> Result<Self, String> {
        let mut args = vec![
            "--disable-gpu".to_string(),
            format!("--user-agent={}", user_agent_for(&browser.version)),
        ];
        args.extend_from_slice(extra_args);
        Self::spawn(browser, &args)
    }

    /// Launch `browser` headless to draw WebGL ([`WEBGL_ARGS`]), and wait
    /// until its debugging port answers.
    pub(crate) fn launch_for_webgl(browser: &DetectedBrowser) -> Result<Self, String> {
        let args: Vec<String> = WEBGL_ARGS.iter().map(|a| a.to_string()).collect();
        Self::spawn(browser, &args)
    }

    fn spawn(browser: &DetectedBrowser, args: &[String]) -> Result<Self, String> {
        let profile_dir = std::env::temp_dir().join(profile_name(
            crate::orphans::this_app(),
            PROFILE_COUNTER.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&profile_dir)
            .map_err(|e| format!("could not create browser profile dir: {e}"))?;

        let child = Command::new(&browser.path)
            .arg("--headless=new")
            // Never the user's profile: Chrome refuses to open one already in
            // use, and inheriting their cookies would leak session state to
            // every site we scrape.
            .arg(format!("--user-data-dir={}", profile_dir.display()))
            // 0 = let the OS choose; the real port is read back from
            // DevToolsActivePort rather than guessed, so we can't race another
            // process for a hard-coded number.
            .arg("--remote-debugging-port=0")
            // Chrome >=111 rejects the CDP WebSocket handshake with a 403
            // without this.
            .arg("--remote-allow-origins=*")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--disable-extensions")
            .arg("--disable-background-networking")
            .args(args)
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not launch {}: {e}", browser.path))?;

        let mut process = Self {
            child: Some(child),
            profile_dir,
            port: 0,
            closed: false,
        };
        process.port = process.wait_for_port()?;
        info!(
            "headless browser: launched {} on debug port {}",
            browser.path, process.port
        );
        Ok(process)
    }

    /// Read the port the browser bound, from the file it writes into the
    /// profile once the debugging server is listening.
    fn wait_for_port(&mut self) -> Result<u16, String> {
        let port_file = self.profile_dir.join("DevToolsActivePort");
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            if let Some(child) = self.child.as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(format!("browser exited during startup ({status})"));
                }
            }
            if let Ok(contents) = std::fs::read_to_string(&port_file) {
                if let Some(port) = parse_devtools_port(&contents) {
                    return Ok(port);
                }
            }
            if Instant::now() >= deadline {
                return Err("browser did not open a debugging port in time".to_string());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

impl BrowserProcess {
    /// Ask the browser to shut itself down, and wait for it to go.
    ///
    /// Killing the child handle is not enough and never was: Chrome re-execs
    /// during startup, so the process we spawned exits almost immediately and
    /// the real browser runs on reparented to init. `kill()` then lands on a
    /// pid that is already gone, and ten processes holding a gigabyte survive
    /// — observed directly after an integration run.
    ///
    /// `Browser.close` goes to the browser itself over CDP, which tears down
    /// its own tree (zygotes, renderers, GPU process) the way a user quitting
    /// it would. `Drop` keeps the kill as a backstop for the case where the
    /// browser is already unreachable.
    pub(crate) async fn close(&mut self) {
        let closed = self.request_close().await;
        if let Err(e) = &closed {
            warn!("browser search: graceful close failed ({e}) — falling back to kill");
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        remove_profile_with_retry(&self.profile_dir);
        self.closed = true;
    }

    async fn request_close(&self) -> Result<(), String> {
        let version: serde_json::Value =
            reqwest::get(format!("http://127.0.0.1:{}/json/version", self.port))
                .await
                .map_err(|e| format!("browser not answering: {e}"))?
                .json()
                .await
                .map_err(|e| format!("no version info: {e}"))?;
        let ws = version
            .get("webSocketDebuggerUrl")
            .and_then(|v| v.as_str())
            .ok_or("no debugger URL")?;
        let mut conn = super::cdp::CdpConnection::connect(ws).await?;
        // Browser.close returns as the browser is going away, so a transport
        // error here is success rather than failure.
        let _ = conn.call("Browser.close", serde_json::json!({})).await;

        // Give the tree a moment to actually exit before the caller decides
        // whether to kill.
        for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if reqwest::get(format!("http://127.0.0.1:{}/json/version", self.port))
                .await
                .is_err()
            {
                return Ok(());
            }
        }
        Err("browser still listening after close".to_string())
    }
}

/// First line of `DevToolsActivePort` is the port; the second is the browser's
/// WebSocket path. A truncated file mid-write must read as "not ready yet"
/// rather than as an error, so parsing failure is `None`.
pub(super) fn parse_devtools_port(contents: &str) -> Option<u16> {
    contents.lines().next()?.trim().parse().ok()
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        // Backstop only. `close()` is the real path — see its doc comment for
        // why killing the child handle alone leaves the browser running.
        warn!("browser search: dropped without a graceful close; killing");
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        remove_profile_with_retry(&self.profile_dir);
    }
}

/// Remove a profile directory, retrying briefly.
///
/// Waiting on the parent is not the same as the profile being closed: Chrome
/// runs a tree of zygote and renderer processes that keep writing for a
/// fraction of a second after the parent dies, and `remove_dir_all` then fails
/// with "directory not empty". Observed leaving ~250 MB behind on the first
/// implementation, which is what `sweep_stale_profiles` was meant to be a
/// backstop for rather than the primary mechanism.
fn remove_profile_with_retry(dir: &std::path::Path) {
    const ATTEMPTS: usize = 8;
    for attempt in 0..ATTEMPTS {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) if attempt + 1 == ATTEMPTS => {
                // Not fatal: the next start's sweep collects it. Worth a line,
                // because these are hundreds of MB each.
                warn!(
                    "browser search: could not remove profile {} after {ATTEMPTS} attempts: {e}",
                    dir.display()
                );
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// The profile folder's name: the app that owns the browser (its pid and
/// start time), then a counter. The owner is how a later start tells an
/// orphan from another running app's browser; see [`sweep_orphaned_browsers`].
fn profile_name(owner: Option<Owner>, n: u32) -> String {
    let Owner { pid, started } = owner.unwrap_or(Owner {
        pid: std::process::id(),
        started: 0,
    });
    format!("{PROFILE_PREFIX}{pid}-{started}-{n}")
}

/// The app that owns a profile, read back from [`profile_name`]. `None` for
/// a name in the older form, which carried no owner, or one whose owner's
/// start time was unknown.
fn profile_owner(name: &str) -> Option<Owner> {
    let mut parts = name.strip_prefix(PROFILE_PREFIX)?.split('-');
    let pid = parts.next()?.parse().ok()?;
    let started = parts.next()?.parse().ok().filter(|&s| s != 0)?;
    parts.next()?.parse::<u32>().ok()?;
    parts.next().is_none().then_some(Owner { pid, started })
}

/// The search profile a browser process runs on, from its command line.
///
/// Searched for inside each argument, not matched as one: Chromium rewrites
/// its process title on Linux, so `/proc` shows the whole command line as a
/// single argument with spaces between the parts. The value runs to the next
/// ` --`, so a temp folder with a space in it (Windows) still reads whole.
fn profile_of(cmd: &[String]) -> Option<String> {
    const FLAG: &str = "--user-data-dir=";
    cmd.iter().find_map(|arg| {
        arg.match_indices(FLAG).find_map(|(at, _)| {
            let value = arg[at + FLAG.len()..].split(" --").next()?;
            let value = value.trim().trim_matches('"');
            // Either separator: a Windows path read on any platform.
            let name = value.rsplit(['/', '\\']).next()?;
            name.starts_with(PROFILE_PREFIX).then(|| name.to_string())
        })
    })
}

/// Whether a search browser on `profile` was left behind by an app that has
/// gone. A profile that names its owner is an orphan when that app is not
/// running. One in the older form names none, so its processes' parents
/// decide: a browser with a Haruspex parent is a live app's, one whose
/// browser process was left to init or a user subreaper is an orphan.
fn is_orphan(
    profile: &str,
    owner_alive: impl Fn(&Owner) -> bool,
    parent_is_haruspex: bool,
) -> bool {
    match profile_owner(profile) {
        Some(owner) => Some(owner) != crate::orphans::this_app() && !owner_alive(&owner),
        None => !parent_is_haruspex,
    }
}

/// Kill search browsers that an app which has since gone left running, and
/// remove their profiles. Ctrl-C on `tauri dev`, a crash or a SIGKILL never
/// runs [`BrowserProcess::close`], and each one left behind holds hundreds of
/// MB until the machine reboots. Run once at startup, before this app
/// launches a browser of its own.
///
/// Matches on the profile folder in the command line, never on the program:
/// the user's own Chrome is never a candidate.
pub(crate) fn sweep_orphaned_browsers() {
    let Ok(mut sys) = sysinfo::System::new() else {
        return;
    };
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
    );
    let orphans = orphaned_browsers(&sys);
    let mut killed = 0;
    for (_, pids) in &orphans {
        killed += pids
            .iter()
            .filter(|pid| sys.process(**pid).is_some_and(|p| p.kill()))
            .count();
    }
    if killed > 0 {
        info!(
            "browser search: killed {killed} process(es) of {} orphaned browser(s)",
            orphans.len()
        );
    }
    let profiles = orphans.into_iter().map(|(profile, _)| profile);
    for profile in profiles {
        remove_profile_with_retry(&std::env::temp_dir().join(profile));
    }
}

/// The search browsers an app that has gone left running: each profile and
/// its processes.
fn orphaned_browsers(sys: &sysinfo::System) -> Vec<(String, Vec<sysinfo::Pid>)> {
    // Grouped by profile: a browser's zygotes and renderers carry its
    // profile too, and their parent is the browser, not the app. A profile is
    // live when any of its processes has a Haruspex parent.
    let mut by_profile: std::collections::BTreeMap<String, (Vec<sysinfo::Pid>, bool)> =
        Default::default();
    for (pid, process) in sys.processes() {
        // sysinfo lists each thread on Linux too; killing the process is
        // enough.
        if process.thread_kind().is_some() {
            continue;
        }
        let cmd: Vec<String> = process
            .cmd()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let Some(profile) = profile_of(&cmd) else {
            continue;
        };
        let parent_is_haruspex = process
            .parent()
            .and_then(|parent| sys.process(parent))
            .is_some_and(|p| p.name().to_string_lossy().contains("haruspex"));
        let entry = by_profile.entry(profile).or_default();
        entry.0.push(*pid);
        entry.1 |= parent_is_haruspex;
    }
    by_profile
        .into_iter()
        .filter(|(profile, (_, live_parent))| {
            is_orphan(profile, crate::orphans::owner_alive, *live_parent)
        })
        .map(|(profile, (pids, _))| (profile, pids))
        .collect()
}

/// Remove profile directories left by a previous run that crashed before it
/// could clean up. Each is hundreds of MB, and nothing else will ever collect
/// them.
///
/// Matches on the profile-name prefix, never on process name: the user's own
/// Chrome must never be a candidate for cleanup.
pub(crate) fn sweep_stale_profiles() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(PROFILE_PREFIX) {
            continue;
        }
        // A profile that names its owner is stale once that app has gone.
        // The older form names none: age is the safe proxy there, and an hour
        // is far longer than any search burst.
        let owner_gone = profile_owner(name).is_some_and(|o| {
            Some(o) != crate::orphans::this_app() && !crate::orphans::owner_alive(&o)
        });
        let stale = owner_gone
            || entry
                .metadata()
                .and_then(|m| m.modified())
                .map(|t| {
                    t.elapsed()
                        .map(|d| d > Duration::from_secs(3600))
                        .unwrap_or(false)
                })
                .unwrap_or(false);
        if stale {
            if let Err(e) = std::fs::remove_dir_all(entry.path()) {
                warn!("browser search: stale profile cleanup failed: {e}");
            } else {
                info!(
                    "browser search: removed stale profile {}",
                    entry.path().display()
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_names_its_owner() {
        let owner = Owner {
            pid: 4242,
            started: 1_790_000_000,
        };
        let name = profile_name(Some(owner), 7);
        assert_eq!(name, "haruspex-browser-4242-1790000000-7");
        assert_eq!(profile_owner(&name), Some(owner));
        // The older form, and an owner whose start time was unknown.
        assert_eq!(profile_owner("haruspex-browser-1206478077"), None);
        assert_eq!(profile_owner(&profile_name(None, 1)), None);
    }

    #[test]
    fn a_browser_is_found_by_its_profile_folder_only() {
        let cmd = |a: &str| vec!["/usr/lib/chromium/chromium".to_string(), a.to_string()];
        let found = |c: Vec<String>| profile_of(&c);
        assert_eq!(
            found(cmd("--user-data-dir=/tmp/haruspex-browser-1-2-3")).as_deref(),
            Some("haruspex-browser-1-2-3")
        );
        assert_eq!(
            found(cmd("--user-data-dir=/home/me/.config/chromium")),
            None
        );
        assert_eq!(found(cmd("--headless=new")), None);
        // Chromium's rewritten title on Linux: one argument.
        let title = "/usr/lib/chromium/chromium --headless=new \
                     --user-data-dir=/tmp/haruspex-browser-1515156281 --remote-debugging-port=0";
        assert_eq!(
            found(vec![title.to_string()]).as_deref(),
            Some("haruspex-browser-1515156281")
        );
        let windows = r#"chrome.exe --user-data-dir="C:\Users\A B\AppData\Local\Temp\haruspex-browser-9-8-7" --no-first-run"#;
        assert_eq!(
            found(vec![windows.to_string()]).as_deref(),
            Some("haruspex-browser-9-8-7")
        );
    }

    /// Lists what the startup sweep would kill on this machine, and kills
    /// nothing. `cargo test -- --ignored --nocapture orphan_dry_run`.
    #[test]
    #[ignore]
    fn orphan_dry_run() {
        let mut sys = sysinfo::System::new().unwrap();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
        );
        for (profile, pids) in orphaned_browsers(&sys) {
            eprintln!("orphan {profile}: {} process(es)", pids.len());
        }
    }

    #[test]
    fn a_browser_is_an_orphan_only_when_its_app_is_gone() {
        let named = "haruspex-browser-4242-1790000000-1";
        assert!(is_orphan(named, |_| false, true), "its owner is gone");
        assert!(
            !is_orphan(named, |_| true, false),
            "another app still runs it"
        );

        let older = "haruspex-browser-1206478077";
        assert!(is_orphan(older, |_| true, false), "left to init");
        assert!(!is_orphan(older, |_| false, true), "a running app's child");
    }

    fn manual(url: &str, bypass: &str) -> ProxyConfig {
        ProxyConfig {
            mode: "manual".to_string(),
            url: url.to_string(),
            bypass: bypass.to_string(),
            password_ref: None,
        }
    }

    #[test]
    fn no_manual_proxy_adds_no_flags() {
        assert!(proxy_args(None).unwrap().is_empty());
        let off = ProxyConfig {
            mode: "none".to_string(),
            ..manual("http://p:3128", "")
        };
        assert!(proxy_args(Some(&off)).unwrap().is_empty());
    }

    #[test]
    fn a_manual_proxy_becomes_proxy_server_and_bypass_flags() {
        let cfg = manual(
            "socks5h://proxy.lan:1080",
            "example.com, 10.0.0.0/8\n192.168.1.5 ::1",
        );
        assert_eq!(
            proxy_args(Some(&cfg)).unwrap(),
            vec![
                "--proxy-server=socks5://proxy.lan:1080".to_string(),
                "--proxy-bypass-list=example.com;*.example.com;10.0.0.0/8;192.168.1.5;[::1]"
                    .to_string(),
            ]
        );
        let plain = manual("http://proxy.lan", "");
        assert_eq!(
            proxy_args(Some(&plain)).unwrap(),
            vec!["--proxy-server=http://proxy.lan:80".to_string()]
        );
    }

    #[test]
    fn a_proxy_with_a_password_is_refused_rather_than_skipped() {
        assert!(proxy_args(Some(&manual("http://me:secret@p:3128", ""))).is_err());
        let stored = ProxyConfig {
            password_ref: Some("proxy:search".to_string()),
            ..manual("http://me@p:3128", "")
        };
        assert!(proxy_args(Some(&stored)).is_err());
    }

    #[test]
    fn devtools_port_reads_the_first_line() {
        assert_eq!(
            parse_devtools_port("57321\n/devtools/browser/abc-123\n"),
            Some(57321)
        );
    }

    /// The file is written in two steps, so a read can land mid-write. That
    /// has to read as "not ready", never as a failure.
    #[test]
    fn devtools_port_tolerates_a_partial_file() {
        assert_eq!(parse_devtools_port(""), None);
        assert_eq!(parse_devtools_port("\n"), None);
        assert_eq!(parse_devtools_port("not-a-port\n"), None);
    }

    /// Without this the browser announces HeadlessChrome and Startpage
    /// silently serves its homepage instead of results.
    #[test]
    fn user_agent_is_plausible_and_tracks_the_detected_version() {
        let ua = user_agent_for("Google Chrome 151.0.7922.137");
        assert!(ua.contains("Chrome/151.0.0.0"), "{ua}");
        assert!(!ua.contains("Headless"), "{ua}");
        assert!(ua.starts_with("Mozilla/5.0 ("), "{ua}");
    }

    #[test]
    fn user_agent_falls_back_when_the_version_is_unparseable() {
        let ua = user_agent_for("some unexpected output");
        assert!(ua.contains("Chrome/151.0.0.0"), "{ua}");
    }

    #[test]
    fn user_agent_handles_other_vendors() {
        // Chromium and Brave report differently; the major version is still
        // the first number in the line.
        assert!(user_agent_for("Chromium 151.0.7922.71").contains("Chrome/151"));
        assert!(user_agent_for("Brave Browser 1.93.134").contains("Chrome/1."));
    }
}
