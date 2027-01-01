//! `command_output` and `command_stop` for a core Code turn: the background
//! commands `run_command` started (`CommandHost::start_background`), each
//! session seeing only its own, worded as the window's tools word them
//! (`src/lib/agent/tools/command.ts`).

use haruspex_core::tools::{ToolExecContext, ToolOutput};
use serde_json::Value;

use crate::command_run::background::{BgProcess, CodeBgManager};

/// How much of a log `command_output` returns unless asked, and at most.
const OUTPUT_DEFAULT_BYTES: u64 = 8192;
const OUTPUT_MAX_BYTES: u64 = 65536;

/// One of this session's background processes, or why there isn't one.
fn own_process(
    bg: &CodeBgManager,
    args: &Value,
    ctx: &ToolExecContext,
    tool: &str,
) -> Result<BgProcess, String> {
    let id = args
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| format!("Error: {tool} requires an id."))?;
    bg.status(Some(&ctx.session_id))
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| {
            format!("No background command with id {id} in this session. It may have been stopped.")
        })
}

/// How a process is named: its PID, or its Linux process group.
fn process_label(p: &BgProcess) -> Option<String> {
    match (&p.wsl_distro, p.wsl_pgid) {
        (None, _) => Some(format!("PID {}", p.pid)),
        (Some(distro), Some(pgid)) => Some(format!("process group {pgid} in {distro}")),
        (Some(_), None) => None,
    }
}

/// "Running for 12s (PID 4242): …" / "Finished with exit code 1: …".
pub fn describe(p: &BgProcess, now_ms: u64) -> String {
    if p.running {
        let secs = now_ms.saturating_sub(p.started_at).div_ceil(1000);
        return match process_label(p) {
            Some(label) => format!("Running for {secs}s ({label}): {}", p.command),
            None => format!("Running for {secs}s: {}", p.command),
        };
    }
    if p.out_of_memory {
        return format!(
            "Stopped for going over its memory limit: {}\nKilled: this command went over its memory limit, so the system stopped it. Something it runs allocates without bound: a loop that never ends while it appends, runaway recursion, or loading far more data than intended. It will fail the same way again, so do not re-run it unchanged. Find the cause first, for example by running the failing tests one at a time with a short timeout.",
            p.command
        );
    }
    match p.exit_code {
        Some(code) => format!("Finished with exit code {code}: {}", p.command),
        None => format!("Finished, killed by a signal: {}", p.command),
    }
}

pub fn command_output(bg: &CodeBgManager, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let proc = match own_process(bg, args, ctx, "command_output") {
        Ok(p) => p,
        Err(e) => return ToolOutput::err(e),
    };
    let bytes = args
        .get("bytes")
        .and_then(Value::as_u64)
        .filter(|b| *b > 0)
        .map_or(OUTPUT_DEFAULT_BYTES, |b| b.min(OUTPUT_MAX_BYTES));
    let tail = match bg.tail(&proc.id, Some(bytes)) {
        Ok(tail) => tail,
        Err(e) => return ToolOutput::err(e),
    };
    let status = describe(&proc, haruspex_core::time_util::now_ms_u64());
    let tail = tail.trim_end();
    ToolOutput::ok(if tail.trim().is_empty() {
        format!("{status}\n\n(no output yet)")
    } else {
        format!("{status}\n\nLast output:\n{tail}")
    })
}

pub async fn command_stop(bg: &CodeBgManager, args: &Value, ctx: &ToolExecContext) -> ToolOutput {
    let proc = match own_process(bg, args, ctx, "command_stop") {
        Ok(p) => p,
        Err(e) => return ToolOutput::err(e),
    };
    match bg.stop(&proc.id).await {
        Ok(()) => ToolOutput::ok(format!("Stopped {}: {}", proc.id, proc.command)),
        Err(e) => ToolOutput::err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(running: bool, exit_code: Option<i32>) -> BgProcess {
        BgProcess {
            id: "bg-1".into(),
            owner: "s1".into(),
            command: "npm run dev".into(),
            cwd: "/proj".into(),
            wsl_distro: None,
            pid: 4242,
            wsl_group: Default::default(),
            job: None,
            wsl_pgid: None,
            started_at: 1_000,
            running,
            exit_code,
            out_of_memory: false,
            log_path: "/tmp/bg-1.log".into(),
        }
    }

    #[test]
    fn a_process_is_described_as_the_window_describes_it() {
        assert_eq!(
            describe(&process(true, None), 13_000),
            "Running for 12s (PID 4242): npm run dev"
        );
        assert_eq!(
            describe(&process(false, Some(1)), 13_000),
            "Finished with exit code 1: npm run dev"
        );
        assert_eq!(
            describe(&process(false, None), 13_000),
            "Finished, killed by a signal: npm run dev"
        );
        let mut wsl = process(true, None);
        wsl.wsl_distro = Some("Ubuntu".into());
        assert_eq!(describe(&wsl, 13_000), "Running for 12s: npm run dev");
        wsl.wsl_pgid = Some(77);
        assert_eq!(
            describe(&wsl, 13_000),
            "Running for 12s (process group 77 in Ubuntu): npm run dev"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_session_reads_and_stops_only_its_own_background_commands() {
        use haruspex_core::tools::{HeadlessInteractionDelegate, NoopScreenCaptureService};
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let bg = CodeBgManager::new(dir.path().join("logs"), None);
        let cwd = dir.path().to_string_lossy().into_owned();
        let theirs = bg
            .start("other".into(), cwd.clone(), None, "sleep 30".into(), None)
            .await
            .unwrap();
        let mine = bg
            .start("s1".into(), cwd, None, "echo hello; sleep 30".into(), None)
            .await
            .unwrap();
        let ctx = ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
            session_id: "s1".into(),
            turn_id: "t1".into(),
            profile: haruspex_core::tools::ToolModeProfile::Code,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: Some(dir.path().to_path_buf()),
            interaction: Arc::new(HeadlessInteractionDelegate),
            external: None,
            screen: Arc::new(NoopScreenCaptureService),
            db: None,
            user_db: None,
            user_paths: None,
            bus: haruspex_core::events::EventBus::default(),
            redactor: haruspex_core::secrets::SecretRedactor::new(),
            cancel: haruspex_core::inference::CancellationToken::new(),
        };

        for out in [
            command_output(&bg, &serde_json::json!({ "id": theirs.id }), &ctx),
            command_stop(&bg, &serde_json::json!({ "id": theirs.id }), &ctx).await,
        ] {
            assert!(out.is_error, "{}", out.content);
            assert!(out.content.contains("in this session"), "{}", out.content);
        }
        assert!(bg.status(Some("other"))[0].running, "theirs was left alone");

        let mut out = command_output(&bg, &serde_json::json!({ "id": mine.id }), &ctx);
        for _ in 0..50 {
            if out.content.contains("Last output:") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            out = command_output(&bg, &serde_json::json!({ "id": mine.id }), &ctx);
        }
        assert!(out.content.starts_with("Running for"), "{}", out.content);
        assert!(
            out.content.contains("Last output:\nhello"),
            "{}",
            out.content
        );
        let stopped = command_stop(&bg, &serde_json::json!({ "id": mine.id }), &ctx).await;
        assert!(stopped.content.starts_with(&format!("Stopped {}", mine.id)));
        bg.stop_owner("other").await;
    }
}
