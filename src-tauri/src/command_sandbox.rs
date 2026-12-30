//! The network sandbox for `run_command` and Python lives in
//! `haruspex-services` (`command_sandbox`), so the server binary confines them
//! too. The app keeps its Tauri command here.

pub use haruspex_services::command_sandbox::*;

/// Whether [`CommandSandbox::NoNetwork`] works here, for Settings.
#[tauri::command]
pub async fn command_sandbox_probe() -> SandboxProbe {
    haruspex_services::command_sandbox::command_sandbox_probe().await
}

/// Let the sandbox read the toolchain folders it can't, as an administrator
/// (Windows asks first), for Settings. The probe after it.
#[tauri::command]
pub async fn command_sandbox_grant_toolchains() -> Result<SandboxProbe, String> {
    haruspex_services::command_sandbox::command_sandbox_grant_toolchains().await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The services crate starts this program as the sandbox's helper, and
    /// a test binary has a `main` of its own: become the helper before it.
    #[cfg(target_os = "linux")]
    #[used]
    #[link_section = ".init_array"]
    static HELPER_IN_TESTS: extern "C" fn() = {
        extern "C" fn start() {
            haruspex_services::command_sandbox::run_helper_if_asked();
        }
        start
    };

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

    /// The Tauri command's own path, through the helper. No memory limit.
    #[cfg(target_os = "linux")]
    async fn capture(command: &str, sandbox: Option<CommandSandbox>) -> String {
        let dir = crate::test_util::temp_dir("sbx_capture");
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
        let probe = command_sandbox_probe().await;
        if !probe.available {
            let reason = probe.reason.unwrap_or_default();
            // CI sets it, so a test that stops running is noticed.
            assert!(
                std::env::var_os("HARUSPEX_REQUIRE_SANDBOX_TESTS").is_none(),
                "HARUSPEX_REQUIRE_SANDBOX_TESTS is set, but the sandbox can't run: {reason}"
            );
            eprintln!("skipped: {reason}");
            return;
        }
        let inside = capture("cat /proc/net/dev", Some(CommandSandbox::NoNetwork)).await;
        assert!(only_loopback(&inside), "{inside}");
        let outside = capture("cat /proc/net/dev", None).await;
        assert!(!only_loopback(&outside), "the host has only lo:\n{outside}");
    }
}
