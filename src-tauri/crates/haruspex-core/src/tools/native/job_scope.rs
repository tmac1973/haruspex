//! What a job turn that works in a project adds to its tool calls: a folder
//! its writes are held to, commands that never wait on a person who is not
//! there, and the sandbox a confined run puts every command through.
//!
//! A command that reaches outside the project, or looks destructive, is
//! refused when the turn is unattended and asked about when a person is
//! there.

use std::sync::{Arc, Mutex, OnceLock};

use regex::Regex;
use serde_json::{json, Value};

use crate::sync_util::LockExt;
use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ToolOutput};
use crate::tools::deploy::{DeployCaller, DeployHost};
use crate::tools::native::boundary::check_boundary;
use crate::tools::native::interaction::{
    background_started, format_outcome, run_without_host, setting, DEFAULT_COMMAND_TIMEOUT_SECS,
};
use crate::tools::native::skill_copy::{files_of, COPY_SKILL_FILES_TOOL};
use crate::tools::registry::{CommandHost, CommandSandbox, ToolExecContext};

/// A command a job turn refused because it reached outside the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedCommand {
    pub command: String,
    pub reasons: Vec<String>,
}

/// The commands a run refused at the project boundary, for its report.
pub type RefusalLog = Arc<Mutex<Vec<RefusedCommand>>>;

/// The ids of the background commands a turn started.
pub type StartedLog = Arc<Mutex<Vec<String>>>;

/// How one job turn's writes and commands are held. Set on
/// `AgentTurnConfig::job_scope`.
#[derive(Clone, Debug, Default)]
pub struct JobTurnScope {
    /// The only folder (or file) the turn may write, relative to the working
    /// folder. `None` or empty: no limit beyond the working folder.
    pub write_root: Option<String>,
    /// A person is there to answer: a command that needs asking about is
    /// asked about. Otherwise it is refused.
    pub attended: bool,
    /// Every command of the turn runs through this sandbox.
    pub sandbox: Option<CommandSandbox>,
    /// Where a command refused at the boundary is noted.
    pub refusals: RefusalLog,
    /// Where a background command's id is noted. Set for a turn that has the
    /// tools to read and stop one, by a caller that stops what the turn
    /// leaves running. `None`: the turn may start none.
    pub background: Option<StartedLog>,
}

/// Whether the relative path `rel` stays inside `root`. An absolute path and
/// one with `..` never do. Mirrors `isUnderWriteRoot` in `fs-write.ts`.
pub fn is_under_write_root(rel: &str, root: &str) -> bool {
    let slashed = rel.replace('\\', "/");
    let drive = slashed.as_bytes().get(1) == Some(&b':')
        && slashed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic());
    if slashed.starts_with('/') || drive {
        return false;
    }
    let collapse = |s: &str| {
        s.split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    };
    let mut path = slashed.as_str();
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.trim_start_matches('/');
    }
    let path = collapse(path);
    if path.split('/').any(|part| part == "..") {
        return false;
    }
    let root = root.replace('\\', "/");
    let root = collapse(
        root.strip_prefix('.')
            .filter(|r| r.starts_with('/'))
            .unwrap_or(&root),
    );
    path == root || path.starts_with(&format!("{root}/"))
}

/// Whether `path` is inside the model's scratch folder `scratch`.
fn is_scratch_path(path: &str, scratch: Option<&str>) -> bool {
    let Some(scratch) = scratch.filter(|s| !s.trim().is_empty()) else {
        return false;
    };
    let path = path.trim().replace('\\', "/");
    if path.split('/').any(|part| part == "..") {
        return false;
    }
    let root = format!("{}/", scratch.replace('\\', "/").trim_end_matches('/'));
    path.starts_with(&root) && path.len() > root.len()
}

/// The risky patterns a command matches, each as the sentence the user reads.
/// The list is `riskyCommands.ts`'s.
pub fn risk_descriptions(command: &str) -> Vec<&'static str> {
    static PATTERNS: OnceLock<Vec<(Vec<Regex>, bool, &'static str)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        // Each entry: its patterns, whether all of them must match, and the sentence.
        let any = |ps: &[&str], text: &'static str| {
            (
                ps.iter()
                    .map(|p| Regex::new(p).unwrap())
                    .collect::<Vec<_>>(),
                false,
                text,
            )
        };
        let all = |ps: &[&str], text: &'static str| {
            (
                ps.iter()
                    .map(|p| Regex::new(p).unwrap())
                    .collect::<Vec<_>>(),
                true,
                text,
            )
        };
        vec![
            any(&[r"(^|[\s|&;`(])sudo\b"], "Runs as root"),
            any(
                &[r"(^|[\s|&;`(])rm\s+(-[a-zA-Z]*[rRfF]|[^|]*\s-[a-zA-Z]*[rRfF])"],
                "Recursive force-delete (rm -rf / rm -r)",
            ),
            any(
                &[r"(^|[\s|&;`(])dd\s+.*\bof="],
                "dd writes raw blocks — wrong of= can wipe a disk",
            ),
            any(
                &[r"(^|[\s|&;`(])mkfs(\.\w+)?\b"],
                "mkfs creates a filesystem — destroys existing data on the target",
            ),
            any(
                &[r"\b(curl|wget|fetch)\b[^|]*\|\s*(sudo\s+)?(sh|bash|zsh)\b"],
                "Executes a remote script — trust the source",
            ),
            any(&[r">>?\s*/etc/"], "Writes a file under /etc"),
            any(
                &[r#"(^|[\s|&;`(])git(\.exe)?\s+(-\S+\s+("[^"]*"\s+|'[^']*'\s+|[^-\s]\S*\s+)?)*push\s+([^|&;\n]*\s)?(--force(-with-lease)?\b|-[a-zA-Z]*f[a-zA-Z]*(\s|$)|['"]?\+\S)"#],
                "Force-pushes over what the remote has",
            ),
            any(
                &[r"\b--no-preserve-root\b"],
                "--no-preserve-root removes the safety net protecting /",
            ),
            any(
                &[r"(^|[\s|&;`(])(reboot|poweroff|shutdown|halt)\b"],
                "reboot / poweroff / shutdown / halt — disrupts the session",
            ),
            any(
                &[
                    r"(^|[\s|&;`(])(pkill|killall)\b",
                    r"(^|[\s|&;`(])kill\s+-9\b",
                ],
                "pkill / killall / kill -9 can take down running services",
            ),
            any(
                &[r"(?i)(^|[\s|&;`(])diskutil\s+(erase(disk|volume)|apfs\s+(delete|erase)\w*)"],
                "diskutil eraseDisk / apfs deleteContainer destroys a volume (macOS)",
            ),
            any(
                &[r"(^|[\s|&;`(])launchctl\s+(remove|unload|bootout)\b"],
                "launchctl remove/unload can disable a system or login service (macOS)",
            ),
            all(
                &[
                    r"(?i)(^|[\s|&;`(])(remove-item|rmdir|rd)\b",
                    r"(?i)\s-r(e(c(u(rse?)?)?)?)?\b",
                    r"(?i)\s-f(o(rce)?)?\b",
                ],
                "Remove-Item -Recurse -Force deletes a whole tree without prompting (PowerShell)",
            ),
            any(
                &[r"(?i)(^|[\s|&;`(])(format-volume|clear-disk|diskpart)\b"],
                "Format-Volume / Clear-Disk / diskpart destroys data on the target (Windows)",
            ),
            any(
                &[r"(?i)(^|[\s|&;`(])set-executionpolicy\b"],
                "Set-ExecutionPolicy lowers PowerShell script-execution protection",
            ),
            any(
                &[r"(?i)(^|[\s|&;`(])reg(\.exe)?\s+delete\b"],
                "reg delete removes registry keys — can break Windows or installed apps",
            ),
            any(
                &[r"(?i)(^|[\s|&;`(])(stop-computer|restart-computer)\b"],
                "Stop-Computer / Restart-Computer powers off or reboots the machine (Windows)",
            ),
        ]
    });
    let trimmed = command.trim();
    patterns
        .iter()
        .filter(|(res, need_all, _)| {
            if *need_all {
                res.iter().all(|re| re.is_match(trimmed))
            } else {
                res.iter().any(|re| re.is_match(trimmed))
            }
        })
        .map(|(_, _, text)| *text)
        .collect()
}

/// What an unattended turn is told about a command that left the project.
pub fn boundary_refusal(reasons: &[String]) -> String {
    format!(
        "Error: Command blocked: it reaches outside this project ({}). \
         The project directory is your boundary — if you are blocked by something \
         outside it, say so in your report instead of working around it. Do not retry \
         this command.",
        reasons.join("; ")
    )
}

/// What an unattended turn is told about a risky command.
pub fn risky_refusal(descriptions: &[&str]) -> String {
    format!(
        "Error: Command blocked ({}): risky commands are unavailable \
         in unattended runs — there is nobody present to approve them. Take a safer \
         route: prefer the fs_* tools for file work, and avoid destructive commands. \
         Scratch files themselves are fine — write them to the scratch folder your \
         instructions name and leave them there rather than cleaning up; the cleanup \
         is what gets blocked. Do not retry this command.",
        descriptions.join("; ")
    )
}

impl JobTurnScope {
    /// The refusal for a write to `path`, when the turn's write root does not
    /// hold it. Mirrors `writeRootError`.
    pub fn write_refusal(&self, path: &str, scratch: Option<&str>) -> Option<String> {
        let root = self.write_root.as_deref().map(str::trim)?;
        if root.is_empty() || is_under_write_root(path, root) || is_scratch_path(path, scratch) {
            return None;
        }
        let shown = if path.is_empty() {
            "(empty path)"
        } else {
            path
        };
        // A root can be one file.
        let last = root.rsplit('/').next().unwrap_or(root);
        let one_file = last.rfind('.').is_some_and(|dot| dot + 1 < last.len());
        Some(if one_file {
            format!("Error: This turn may only write {root}. Refusing to write \"{shown}\" — write {root} instead.")
        } else {
            format!(
                "Error: This run may only write inside {root}. Refusing to write \"{shown}\" — put the file under {root}."
            )
        })
    }

    async fn ask(
        &self,
        command: &str,
        reasons: Vec<String>,
        always_ask: bool,
        ctx: &ToolExecContext,
    ) -> Result<(), ToolOutput> {
        let decision = ctx
            .interaction
            .request_approval(
                ApprovalRequest {
                    session_id: ctx.session_id.clone(),
                    kind: "command".into(),
                    title: "Run shell command".into(),
                    detail: command.to_string(),
                    payload: json!({
                        "command": command,
                        "reasons": reasons,
                        "alwaysAsk": always_ask,
                    }),
                },
                ctx.cancel.clone(),
            )
            .await;
        match decision {
            Ok(ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat) => Ok(()),
            Ok(ApprovalDecision::Denied { reason }) => Err(ToolOutput::err(format!(
                "Command denied by the user{}",
                reason.map(|r| format!(": {r}")).unwrap_or_default()
            ))),
            Ok(ApprovalDecision::TimedOut) => Err(ToolOutput::err("Command approval timed out")),
            Err(e) => Err(ToolOutput::err(format!("Approval error: {e}"))),
        }
    }

    /// The boundary first, ahead of every shortcut; then the risk check.
    async fn approve(
        &self,
        command: &str,
        ctx: &ToolExecContext,
        host: Option<&dyn CommandHost>,
        deploy: Option<&dyn DeployHost>,
    ) -> Result<(), ToolOutput> {
        let root = ctx.workdir.as_ref().map(|p| p.to_string_lossy());
        let mut boundary = host.map_or_else(Vec::new, |host| {
            check_boundary(command, &host.protected_targets(), root.as_deref())
        });
        let push = match deploy {
            Some(deploy) => deploy.push_question(command, &DeployCaller::of(ctx)).await,
            None => None,
        };
        if let (Some(why), true, false) = (&push, boundary.is_empty(), self.attended) {
            return Err(ToolOutput::err(format!(
                "Error: Command blocked: {why}. Nobody is here to approve that. Leave the push to \
                 the user and say so in your report."
            )));
        }
        boundary.extend(push);
        let risk = risk_descriptions(command);
        if !boundary.is_empty() {
            if !self.attended {
                if let Ok(mut log) = self.refusals.lock() {
                    log.push(RefusedCommand {
                        command: command.to_string(),
                        reasons: boundary.clone(),
                    });
                }
                return Err(ToolOutput::err(boundary_refusal(&boundary)));
            }
            let mut reasons = boundary;
            reasons.extend(risk.iter().map(|r| (*r).to_string()));
            return self.ask(command, reasons, true, ctx).await;
        }
        let never_ask = setting(ctx, "codeAutoApprove").and_then(|v| v.as_bool()) == Some(true);
        if never_ask || risk.is_empty() {
            return Ok(());
        }
        if !self.attended {
            return Err(ToolOutput::err(risky_refusal(&risk)));
        }
        let reasons = risk.iter().map(|r| (*r).to_string()).collect();
        self.ask(command, reasons, false, ctx).await
    }

    /// `run_command` as a job turn runs it: never in a terminal, through the
    /// turn's sandbox when it has one.
    pub async fn run_command(
        &self,
        args: &Value,
        ctx: &ToolExecContext,
        host: Option<Arc<dyn CommandHost>>,
        deploy: Option<Arc<dyn DeployHost>>,
    ) -> ToolOutput {
        let command = match args.get("command").and_then(Value::as_str) {
            Some(c) if !c.trim().is_empty() => c.trim().to_string(),
            _ => return ToolOutput::err("Error: missing required argument 'command'"),
        };
        let asked = |key: &str| args.get(key).and_then(Value::as_bool) == Some(true);
        let watch = asked("watch");
        let background = watch || asked("background");
        if background {
            if self.sandbox.is_some() {
                return ToolOutput::err(
                    "Error: A command of this run cannot be started in the background: it runs in a sandbox.",
                );
            }
            if self.background.is_none() || host.is_none() {
                return ToolOutput::err(
                    "Error: This turn cannot start a command in the background; run it in the foreground.",
                );
            }
        }
        if let Err(refusal) = self
            .approve(&command, ctx, host.as_deref(), deploy.as_deref())
            .await
        {
            return refusal;
        }
        if let (true, Some(host), Some(started)) = (background, &host, &self.background) {
            return start_background(&command, watch, ctx, host.as_ref(), started).await;
        }
        let outcome = match &host {
            Some(host) => {
                let Some(cwd) = ctx.workdir.as_deref() else {
                    return ToolOutput::err("Error: No working directory set.");
                };
                let timeout_secs = args
                    .get("timeout_secs")
                    .and_then(Value::as_u64)
                    .filter(|secs| *secs > 0)
                    .or_else(|| setting(ctx, "codeRunCommandTimeoutSecs").and_then(|v| v.as_u64()))
                    .unwrap_or(DEFAULT_COMMAND_TIMEOUT_SECS);
                host.run_sandboxed(
                    &command,
                    cwd,
                    timeout_secs,
                    self.sandbox,
                    ctx.cancel.clone(),
                )
                .await
            }
            None if self.sandbox.is_some() => {
                Err("the command sandbox is not available here".to_string())
            }
            None => run_without_host(&command, ctx).await,
        };
        match outcome {
            Ok(outcome) => format_outcome(&outcome, &ctx.redactor),
            Err(e) => ToolOutput::err(format!("Error: run_command failed: {e}")),
        }
    }

    /// Answer the call `name` here when the scope has something to say about
    /// it: a write outside the write root is refused, and `run_command` runs
    /// by the job's rules. `None` lets the call go on as usual.
    pub async fn intercept(
        &self,
        name: &str,
        args: &Value,
        ctx: &ToolExecContext,
        host: Option<Arc<dyn CommandHost>>,
        deploy: Option<Arc<dyn DeployHost>>,
    ) -> Option<ToolOutput> {
        match name {
            "fs_write_text" | "fs_edit_text" => {
                let path = args.get("path").and_then(Value::as_str).unwrap_or("");
                let scratch = host
                    .as_ref()
                    .and_then(|host| host.protected_targets().scratch_root);
                self.write_refusal(path, scratch.as_deref())
                    .map(ToolOutput::err)
            }
            COPY_SKILL_FILES_TOOL => {
                let scratch = host
                    .as_ref()
                    .and_then(|host| host.protected_targets().scratch_root);
                files_of(args)
                    .iter()
                    .find_map(|path| self.write_refusal(path, scratch.as_deref()))
                    .map(ToolOutput::err)
            }
            "run_command" => Some(self.run_command(args, ctx, host, deploy).await),
            _ => None,
        }
    }
}

/// Start `command` in the background for a job turn and note its id in
/// `log`. A `watch` is only a background command here: its notification is a
/// turn of the session, and a job run takes none.
async fn start_background(
    command: &str,
    watch: bool,
    ctx: &ToolExecContext,
    host: &dyn CommandHost,
    log: &StartedLog,
) -> ToolOutput {
    let Some(cwd) = ctx.workdir.as_deref() else {
        return ToolOutput::err("Error: No working directory set.");
    };
    match host
        .start_background(command, cwd, &ctx.session_id, false)
        .await
    {
        Ok(started) => {
            log.lock_or_recover().push(started.id.clone());
            let mut said = background_started(&started, false);
            if watch {
                said.push_str(
                    " No notification comes when it finishes: check on it with command_output.",
                );
            }
            said.push_str(" It is stopped when your turn ends.");
            ToolOutput::ok(said)
        }
        Err(e) => ToolOutput::err(format!("Error: run_command failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_stays_inside_its_root() {
        assert!(is_under_write_root("plan/x/DECISIONS.md", "plan/x/"));
        assert!(is_under_write_root("./plan//x/a.md", "./plan/x"));
        assert!(is_under_write_root("plan\\x\\a.md", "plan/x/"));
        assert!(is_under_write_root("plan/x", "plan/x/"));
        assert!(!is_under_write_root("plan/xy/a.md", "plan/x/"));
        assert!(!is_under_write_root("src/main.rs", "plan/x/"));
        assert!(!is_under_write_root("plan/x/../../etc", "plan/x/"));
        assert!(!is_under_write_root("/abs/plan/x/a.md", "plan/x/"));
        assert!(!is_under_write_root("C:\\plan\\x\\a.md", "plan/x/"));
    }

    #[test]
    fn a_write_outside_the_root_is_refused_with_where_to_put_it() {
        let scope = JobTurnScope {
            write_root: Some("plan/x/".into()),
            ..JobTurnScope::default()
        };
        assert_eq!(scope.write_refusal("plan/x/REPORT.md", None), None);
        assert_eq!(
            scope.write_refusal("src/a.rs", None).as_deref(),
            Some(
                "Error: This run may only write inside plan/x/. Refusing to write \"src/a.rs\" — put the file under plan/x/."
            )
        );
        // The scratch folder is always open.
        assert_eq!(
            scope.write_refusal("/cache/scratch/t.py", Some("/cache/scratch")),
            None
        );
        assert!(scope
            .write_refusal("/cache/scratch/../x", Some("/cache/scratch"))
            .is_some());
        let one_file = JobTurnScope {
            write_root: Some("plan/x/phase-01.md".into()),
            ..JobTurnScope::default()
        };
        assert_eq!(
            one_file.write_refusal("", None).as_deref(),
            Some(
                "Error: This turn may only write plan/x/phase-01.md. Refusing to write \"(empty path)\" — write plan/x/phase-01.md instead."
            )
        );
        // No root, no limit.
        assert_eq!(
            JobTurnScope::default().write_refusal("anywhere", None),
            None
        );
    }

    #[tokio::test]
    async fn a_skills_files_are_copied_only_inside_the_root() {
        let scope = JobTurnScope {
            write_root: Some("plan/x/".into()),
            ..JobTurnScope::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let ctx = crate::tools::native::fs::tests::ctx_for(dir.path());
        for (to, refused) in [("plan/x", false), ("plan", true), (".", true)] {
            let args = serde_json::json!({ "skill": "s", "files": ["a.js"], "to": to });
            let out = scope
                .intercept(COPY_SKILL_FILES_TOOL, &args, &ctx, None, None)
                .await;
            assert_eq!(out.is_some_and(|o| o.is_error), refused, "{to}");
        }
    }

    #[test]
    fn a_risky_command_is_named_by_what_it_does() {
        assert_eq!(
            risk_descriptions("rm -rf build"),
            vec!["Recursive force-delete (rm -rf / rm -r)"]
        );
        assert_eq!(
            risk_descriptions("sudo kill -9 12"),
            vec![
                "Runs as root",
                "pkill / killall / kill -9 can take down running services"
            ]
        );
        assert!(risk_descriptions("Remove-Item -Recurse -Force x").contains(
            &"Remove-Item -Recurse -Force deletes a whole tree without prompting (PowerShell)"
        ));
        assert!(risk_descriptions("Remove-Item x").is_empty());
        assert!(risk_descriptions("npm test").is_empty());
    }

    #[test]
    fn the_refusals_say_what_to_do_instead() {
        assert!(risky_refusal(&["Runs as root"]).starts_with(
            "Error: Command blocked (Runs as root): risky commands are unavailable in unattended runs"
        ));
        assert!(boundary_refusal(&["a".into(), "b".into()])
            .starts_with("Error: Command blocked: it reaches outside this project (a; b). The project directory is your boundary"));
    }
}
