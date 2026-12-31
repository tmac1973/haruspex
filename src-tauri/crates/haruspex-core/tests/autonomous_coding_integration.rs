//! `autonomous_coding`, run through the job runner against a model that
//! plays a script for each kind of turn, a real folder and a real git.
//!
//! Every assertion is on what the run left: its steps, the TODO and PROGRESS
//! files, the commits, and the commands the runner ran. The verification
//! command is played by the command host, which gives it the exit codes the
//! test names.

#![cfg(unix)]

mod common;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use haruspex_core::db::{InstanceDb, JobRunWithSteps, ShellAccess, UserDb, UserPatch};
use haruspex_core::events::{ChecklistEntry, CoreEvent};
use haruspex_core::jobs::pipelines::autonomous_coding::loop_state::{
    parse_todo_plan, render_todo_plan, LoopPlan, PhaseInfo, PhaseVerify, TaskItem, TaskStatus,
    MAX_PHASE_REPAIR_CYCLES,
};
use haruspex_core::jobs::pipelines::autonomous_coding::{
    DECOMPOSE, DOCUMENT, FINALIZE, LOOP, PREFLIGHT,
};
use haruspex_core::jobs::JobRunner;
use haruspex_core::notify::Notifier;
use haruspex_core::scope::UserFilesMode;
use haruspex_core::tools::native::boundary::{ProtectedPath, ProtectedTargets};
use haruspex_core::tools::{
    BackgroundStarted, CommandHost, CommandOutcome, CommandSandbox, HostToolBridge, SandboxProbe,
    ToolDefinition, ToolExecContext, ToolMeta, ToolOutput,
};
use haruspex_core::{HaruspexCore, HaruspexCoreConfig};

use common::{make_job, spawn_mock_llm, Reply};

const PLAN_DIR: &str = "plan/x/";
const DECISIONS: &str = "plan/x/DECISIONS-coding.md";
const TODO: &str = "plan/x/TODO-coding.md";
const PROGRESS: &str = "plan/x/PROGRESS-coding.md";
const REPORT: &str = "plan/x/REPORT-coding.md";
const VERIFY_CMD: &str = "npm test";

/// A decisions file whose verification section the runner can read.
fn decisions_with(command: Option<&str>) -> String {
    match command {
        None => "# Decisions\n\nNothing to verify.\n".into(),
        Some(c) => format!("# Decisions\n\n## Verification command\n\n```sh\n{c}\n```\n"),
    }
}

/// One thing the scripted model does in a turn.
#[derive(Clone)]
enum Out {
    Call(&'static str, Value),
    /// A call with words beside it.
    CallSaying(&'static str, Value, &'static str),
}

fn write(path: &str, content: &str) -> Out {
    Out::Call("fs_write_text", json!({ "path": path, "content": content }))
}

fn call(name: &'static str, args: Value) -> Out {
    Out::Call(name, args)
}

/// What a kind of turn does: given how many turns of the kind came before
/// and the turn's first message, the calls it makes in order. After them the
/// model answers in words.
type Script = Arc<dyn Fn(usize, &str) -> Vec<Out> + Send + Sync>;

fn script(f: impl Fn(usize, &str) -> Vec<Out> + Send + Sync + 'static) -> Script {
    Arc::new(f)
}

fn always(outs: Vec<Out>) -> Script {
    script(move |_, _| outs.clone())
}

/// A turn the pipeline started.
#[derive(Clone, Debug)]
struct Seen {
    kind: &'static str,
    system: String,
    user: String,
    tools: Vec<String>,
}

#[derive(Default)]
struct ModelState {
    scripts: HashMap<&'static str, Script>,
    turns: Vec<Seen>,
    /// The calls left in the turn in flight.
    pending: VecDeque<Out>,
    /// Every tool result the model was shown.
    tool_results: Vec<String>,
    /// Called when a turn of a kind starts.
    on_turn: Option<Arc<dyn Fn(&'static str) + Send + Sync>>,
}

type Model = Arc<Mutex<ModelState>>;

fn kind_of(system: &str, user: &str) -> &'static str {
    if user.starts_with("I don't see README.md") {
        "document.retry"
    } else if user.starts_with("I don't see") {
        "write.retry"
    } else if system.starts_with("You are running the PREFLIGHT") {
        "preflight"
    } else if system.starts_with("You are decomposing") {
        "decompose"
    } else if system.starts_with("You are implementing ONE PHASE") {
        "loop.phase"
    } else if system.starts_with("You are ONE iteration") {
        "loop.repair"
    } else if system.contains("Write the project README") {
        "document.readme"
    } else if system.contains("Write the report") {
        "finalize.report"
    } else {
        "unknown"
    }
}

fn text_of(message: &Value) -> String {
    message["content"].as_str().unwrap_or_default().to_string()
}

async fn model_handler(State(model): State<Model>, Json(body): Json<Value>) -> impl IntoResponse {
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let role = |m: &Value, r: &str| m["role"].as_str() == Some(r);
    let first_step = !messages.iter().any(|m| role(m, "assistant"));
    let (out, hook) = {
        let mut state = model.lock().unwrap();
        if let Some(last) = messages.last().filter(|m| role(m, "tool")) {
            state.tool_results.push(text_of(last));
        }
        let mut hook = None;
        if first_step {
            let system = messages.first().map(text_of).unwrap_or_default();
            let user = messages
                .iter()
                .find(|m| role(m, "user"))
                .map(text_of)
                .unwrap_or_default();
            let kind = kind_of(&system, &user);
            let nth = state.turns.iter().filter(|t| t.kind == kind).count();
            let tools = body["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["function"]["name"].as_str().map(String::from))
                .collect();
            state.pending = state
                .scripts
                .get(kind)
                .map(|s| s(nth, &user))
                .unwrap_or_default()
                .into();
            state.turns.push(Seen {
                kind,
                system,
                user,
                tools,
            });
            hook = state.on_turn.clone().map(|f| (f, kind));
        }
        (state.pending.pop_front(), hook)
    };
    if let Some((hook, kind)) = hook {
        hook(kind);
    }
    let tool_call = |name: &str, args: &Value| {
        json!([{
            "index": 0,
            "id": format!("call_{}", uuid_like()),
            "type": "function",
            "function": { "name": name, "arguments": args.to_string() }
        }])
    };
    let (delta, finish) = match &out {
        Some(Out::Call(name, args)) => {
            (json!({ "tool_calls": tool_call(name, args) }), "tool_calls")
        }
        Some(Out::CallSaying(name, args, words)) => (
            json!({ "content": words, "tool_calls": tool_call(name, args) }),
            "tool_calls",
        ),
        None => (json!({ "content": "Nothing more to do." }), "stop"),
    };
    let usage = json!({ "prompt_tokens": 12, "completion_tokens": 8, "total_tokens": 20 });
    let sse = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({ "choices": [{ "delta": delta, "finish_reason": null }] }),
        json!({ "choices": [{ "delta": {}, "finish_reason": finish }], "usage": usage })
    );
    (StatusCode::OK, [("content-type", "text/event-stream")], sse).into_response()
}

fn uuid_like() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::SeqCst)
}

/// The computer the run's commands go to. git is real, in the run's folder,
/// with no user config and no signer. Any other command is the verification
/// command, and gets the next exit code the test named.
struct FakeHost {
    /// Every command, with the sandbox it was run in.
    commands: Mutex<Vec<(String, Option<CommandSandbox>)>>,
    checks: Mutex<Vec<String>>,
    /// Exit codes of the verification command, in order; the last repeats.
    verify_exits: Mutex<VecDeque<i32>>,
    /// `git commit` fails unless signing is turned off.
    sign_fails: bool,
    /// A phase's `git commit` fails as git does when it can't lock `HEAD`.
    phase_commit_fails: bool,
    probe: SandboxProbe,
    /// A folder of the app's own, which the project's commands leave alone.
    protected: PathBuf,
    /// Every command run held to a user's folders, and whether it had the
    /// network (`CommandHost::run_confined`).
    confined: Mutex<Vec<(String, bool)>>,
    /// Every background command started and stopped, in order, with how many
    /// checks had run by then.
    background: Mutex<Vec<(String, usize)>>,
    /// Called when a background command starts.
    on_background: Option<Box<dyn Fn() + Send + Sync>>,
}

/// The computer's tools for background commands, as both binaries offer them.
struct BackgroundTools;

#[async_trait]
impl HostToolBridge for BackgroundTools {
    fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        ["command_output", "command_stop"]
            .map(|name| {
                let meta = ToolMeta {
                    name: name.into(),
                    family: "code".into(),
                    deferred_on_lean: true,
                    covering_skill: None,
                    parallel_safe: false,
                };
                let schema = json!({ "type": "object", "properties": {} });
                (ToolDefinition::function(name, name, schema), meta)
            })
            .into()
    }

    async fn execute(&self, name: &str, _: Value, _: &ToolExecContext) -> Option<ToolOutput> {
        (name == "command_output").then(|| ToolOutput::ok("Running for 1s: npm run dev"))
    }
}

fn git_command(command: &str, cwd: &Path) -> std::process::Output {
    std::process::Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("sh runs")
}

#[async_trait]
impl CommandHost for FakeHost {
    fn protected_targets(&self) -> ProtectedTargets {
        ProtectedTargets {
            home: String::new(),
            paths: vec![ProtectedPath {
                path: self.protected.to_string_lossy().into_owned(),
                label: "Haruspex's data".into(),
            }],
            ports: Vec::new(),
            scratch_root: None,
        }
    }

    async fn run(
        &self,
        command: &str,
        cwd: &Path,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        self.run_sandboxed(command, cwd, timeout_secs, None, cancel)
            .await
    }

    async fn sandbox_probe(&self) -> SandboxProbe {
        self.probe.clone()
    }

    async fn run_sandboxed(
        &self,
        command: &str,
        cwd: &Path,
        _timeout_secs: u64,
        sandbox: Option<CommandSandbox>,
        _cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        self.commands
            .lock()
            .unwrap()
            .push((command.to_string(), sandbox));
        self.answer(command, cwd).await
    }

    async fn start_background(
        &self,
        command: &str,
        _cwd: &Path,
        _owner: &str,
        watch: bool,
    ) -> Result<BackgroundStarted, String> {
        assert!(!watch, "a job run takes no notification turn");
        self.note_background(format!("start {command}"));
        if let Some(f) = &self.on_background {
            f();
        }
        Ok(BackgroundStarted {
            id: "bg-7".into(),
            process: None,
            watched: false,
        })
    }

    async fn stop_background(&self, ids: &[String]) {
        self.note_background(format!("stop {}", ids.join(",")));
    }

    async fn run_confined(
        &self,
        command: &str,
        cwd: &Path,
        _folders: &[PathBuf],
        network: bool,
        _timeout_secs: u64,
        _cancel: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        self.confined
            .lock()
            .unwrap()
            .push((command.to_string(), network));
        self.answer(command, cwd).await
    }
}

impl FakeHost {
    fn note_background(&self, what: String) {
        let checks = self.checks.lock().unwrap().len();
        self.background.lock().unwrap().push((what, checks));
    }

    /// What a command gives: git for real, the verification command its
    /// next exit code.
    async fn answer(&self, command: &str, cwd: &Path) -> Result<CommandOutcome, String> {
        if !command.starts_with("git ") {
            self.checks.lock().unwrap().push(command.to_string());
            let mut exits = self.verify_exits.lock().unwrap();
            let exit = if exits.len() > 1 {
                exits.pop_front().unwrap()
            } else {
                exits.front().copied().unwrap_or(0)
            };
            return Ok(CommandOutcome {
                stdout: if exit == 0 {
                    "all tests pass".into()
                } else {
                    "FAIL: 1 test".into()
                },
                exit_code: Some(exit),
                ..CommandOutcome::default()
            });
        }
        if self.phase_commit_fails && command.contains(" commit") && command.contains("Phase ") {
            return Ok(CommandOutcome {
                stderr: "fatal: cannot lock ref 'HEAD': unable to create directory".into(),
                exit_code: Some(128),
                ..CommandOutcome::default()
            });
        }
        if self.sign_fails
            && command.contains(" commit")
            && !command.contains("commit.gpgsign=false")
        {
            return Ok(CommandOutcome {
                stderr: "error: gpg failed to sign the data".into(),
                exit_code: Some(128),
                ..CommandOutcome::default()
            });
        }
        let command = command.to_string();
        let cwd = cwd.to_path_buf();
        let out = tokio::task::spawn_blocking(move || git_command(&command, &cwd))
            .await
            .map_err(|e| e.to_string())?;
        Ok(CommandOutcome {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            exit_code: out.status.code(),
            ..CommandOutcome::default()
        })
    }
}

/// What a test changes about the default run.
struct Opts {
    /// Laid over `{ plan_dir: PLAN_DIR }`.
    config: Value,
    trigger: &'static str,
    /// Files in the folder before the run.
    files: Vec<(&'static str, String)>,
    /// Scripts by kind of turn, over the defaults (see `default_scripts`).
    turns: Vec<(&'static str, Script)>,
    verify_exits: Vec<i32>,
    sign_fails: bool,
    phase_commit_fails: bool,
    probe: SandboxProbe,
    /// The kind of turn at whose start the run is cancelled.
    cancel_at: Option<&'static str>,
    /// The run is cancelled once it has started a background command.
    cancel_on_background: bool,
    /// The computer has the tools that read and stop a background command.
    background_tools: bool,
    /// The folder is a repository with one commit before the run.
    init_repo: bool,
    /// The title of a Code session that holds the folder's lease.
    held_by: Option<&'static str>,
    /// Whose job it is on a server with users: Bob, who isn't an admin, with
    /// this shell, while remote shell access is on. `None` is the desktop.
    bob: Option<ShellAccess>,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            config: json!({}),
            trigger: "manual",
            files: Vec::new(),
            turns: Vec::new(),
            verify_exits: vec![0],
            sign_fails: false,
            phase_commit_fails: false,
            probe: SandboxProbe {
                available: true,
                reason: None,
            },
            cancel_at: None,
            cancel_on_background: false,
            background_tools: false,
            init_repo: false,
            held_by: None,
            bob: None,
        }
    }
}

/// Preflight writes the decisions file with `VERIFY_CMD` and reports ready,
/// decompose submits one phase of two items, the phase turn builds, and the
/// report and README turns write their files. Any other turn does nothing.
fn default_scripts() -> HashMap<&'static str, Script> {
    let mut scripts: HashMap<&'static str, Script> = HashMap::new();
    scripts.insert(
        "preflight",
        always(vec![
            write(DECISIONS, &decisions_with(Some(VERIFY_CMD))),
            Out::CallSaying(
                "submit_preflight",
                json!({ "ready": true, "decisions_resolved": 2 }),
                "All settled.",
            ),
        ]),
    );
    scripts.insert(
        "decompose",
        always(vec![call(
            "submit_task_list",
            json!({ "items": [
                { "title": "One", "description": "first", "phase": "Scaffold" },
                { "title": "Two", "description": "second", "phase": "Scaffold" }
            ] }),
        )]),
    );
    scripts.insert("loop.phase", builds_the_phase());
    scripts.insert("finalize.report", always(vec![write(REPORT, "# Report\n")]));
    scripts.insert(
        "document.readme",
        always(vec![write("README.md", "# Project\n")]),
    );
    scripts
}

/// Write one source file, then submit a phase result: a phase that built.
fn builds_the_phase() -> Script {
    always(vec![
        write("src/lib.rs", "fn main() {}\n"),
        call("submit_phase_result", json!({ "note": "Phase built." })),
    ])
}

/// The item id an iteration turn was told to work on.
fn assigned_item(user: &str) -> String {
    user.split("EXACTLY ONE checklist item: ")
        .nth(1)
        .and_then(|rest| rest.split('.').next())
        .unwrap_or_default()
        .to_string()
}

fn iteration_result(item_id: &str, status: &str, note: &str) -> Out {
    call(
        "submit_iteration_result",
        json!({ "item_id": item_id, "status": status, "note": note }),
    )
}

/// A repair that changes a source file and reports done for its item.
fn repairs_it() -> Script {
    script(|nth, user| {
        vec![
            write("src/fix.rs", &format!("// fixed {nth}\n")),
            iteration_result(&assigned_item(user), "done", "Fixed the failing test."),
        ]
    })
}

/// A repair that reports `status` and `note` for its item and changes no file.
fn reports(status: &'static str, note: &'static str) -> Script {
    script(move |_, user| vec![iteration_result(&assigned_item(user), status, note)])
}

/// A run that has ended, and what it left.
struct Ended {
    run: JobRunWithSteps,
    repo: PathBuf,
    model: Model,
    host: Arc<FakeHost>,
    /// Every notification the run showed, as `(title, body)`.
    notes: Arc<Notes>,
    /// Every live checklist the run sent, in order.
    checklists: Vec<Vec<ChecklistEntry>>,
    _dir: tempfile::TempDir,
    _workspaces: tempfile::TempDir,
}

/// A notifier that keeps what it was asked to show.
#[derive(Default)]
struct Notes(Mutex<Vec<(String, String)>>);

impl Notifier for Notes {
    fn notify(&self, title: &str, body: &str) {
        self.0.lock().unwrap().push((title.into(), body.into()));
    }
}

impl Notes {
    fn shown(&self) -> Vec<(String, String)> {
        self.0.lock().unwrap().clone()
    }
}

impl Ended {
    fn error(&self) -> String {
        self.run.error.clone().unwrap_or_default()
    }

    fn step(&self, ordering: i64) -> &haruspex_core::db::JobRunStep {
        &self.run.steps[ordering as usize]
    }

    fn output(&self, ordering: i64) -> String {
        self.step(ordering).output.clone().unwrap_or_default()
    }

    fn turns(&self) -> Vec<Seen> {
        self.model.lock().unwrap().turns.clone()
    }

    fn turns_of(&self, kind: &str) -> Vec<Seen> {
        self.turns()
            .into_iter()
            .filter(|t| t.kind == kind)
            .collect()
    }

    fn file(&self, rel: &str) -> String {
        std::fs::read_to_string(self.repo.join(rel)).unwrap_or_default()
    }

    fn todo(&self) -> LoopPlan {
        parse_todo_plan(&self.file(TODO)).expect("a TODO file that parses")
    }

    /// The lines of the progress file that start a section.
    fn progress_headings(&self) -> Vec<String> {
        self.file(PROGRESS)
            .lines()
            .filter(|l| l.starts_with("## "))
            .map(String::from)
            .collect()
    }

    /// The subjects of the commits that landed, oldest first.
    fn commits(&self) -> Vec<String> {
        if !self.repo.join(".git").exists() {
            return Vec::new();
        }
        let out = git_command("git log --reverse --format=%s", &self.repo);
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(String::from)
            .collect()
    }

    fn checks(&self) -> Vec<String> {
        self.host.checks.lock().unwrap().clone()
    }

    fn commands(&self) -> Vec<(String, Option<CommandSandbox>)> {
        self.host.commands.lock().unwrap().clone()
    }

    fn tool_results(&self) -> Vec<String> {
        self.model.lock().unwrap().tool_results.clone()
    }
}

async fn wait_for_end(db: &UserDb, run_id: i64) -> JobRunWithSteps {
    for _ in 0..3000 {
        let run = db.get_job_run(run_id).unwrap();
        if run.status != "queued" && run.status != "running" {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("run {run_id} did not finish in time");
}

/// Run the pipeline to its end with `opts`.
async fn run(opts: Opts) -> Ended {
    let mut scripts = default_scripts();
    scripts.extend(opts.turns);
    let cancel: Arc<OnceLock<(Arc<JobRunner>, i64)>> = Arc::new(OnceLock::new());
    let on_turn = opts.cancel_at.map(|at| {
        let cancel = cancel.clone();
        Arc::new(move |kind: &'static str| {
            if kind == at {
                if let Some((runner, run_id)) = cancel.get() {
                    runner.cancel_run(None, *run_id);
                }
            }
        }) as Arc<dyn Fn(&'static str) + Send + Sync>
    });
    let model: Model = Arc::new(Mutex::new(ModelState {
        scripts,
        on_turn,
        ..ModelState::default()
    }));
    let app = Router::new()
        .route("/v1/chat/completions", post(model_handler))
        .with_state(model.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let (mut descriptor, _) = spawn_mock_llm(vec![], Reply::Echo, 0).await;
    descriptor.base_url = format!("http://{addr}");

    let dir = tempfile::tempdir().unwrap();
    // Bob's job works in a folder of his, outside the data folder.
    let workspaces_dir = tempfile::tempdir().unwrap();
    let workspaces = workspaces_dir.path().join("ws");
    let repo = match opts.bob {
        Some(_) => workspaces.join("bob/repo"),
        None => dir.path().join("repo"),
    };
    std::fs::create_dir_all(repo.join(PLAN_DIR)).unwrap();
    for (rel, content) in &opts.files {
        let path = repo.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    if opts.init_repo {
        let out = git_command("git init -q && git add -A && git commit -q -m init", &repo);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let db = Arc::new(InstanceDb::open(&dir.path().join("jobs.db")).unwrap());
    let mut core_config = HaruspexCoreConfig::headless(db.clone(), dir.path().join("models"));
    let bob = opts.bob.map(|shell| {
        db.create_user("ann", "h", true, 0).unwrap();
        let bob = db.create_user("bob", "h", false, 0).unwrap().id;
        let patch = UserPatch {
            shell: Some(shell),
            host_login: Some("bob".into()),
            ..Default::default()
        };
        db.update_user(&bob, &patch).unwrap();
        core_config.user_files = UserFilesMode::PerUser {
            prepare: None,
            workspaces: Some(workspaces.clone()),
        };
        bob
    });
    let core = Arc::new(HaruspexCore::new(core_config));
    haruspex_core::settings::put_section_value(
        &core.db,
        haruspex_core::settings::SettingsSection::Remote,
        &json!({ "ownerApiAllowShell": true }),
    )
    .unwrap();
    let host = Arc::new(FakeHost {
        commands: Mutex::new(Vec::new()),
        checks: Mutex::new(Vec::new()),
        verify_exits: Mutex::new(opts.verify_exits.into()),
        sign_fails: opts.sign_fails,
        phase_commit_fails: opts.phase_commit_fails,
        probe: opts.probe,
        protected: PathBuf::from("/haruspex-test-app-data"),
        confined: Mutex::new(Vec::new()),
        background: Mutex::new(Vec::new()),
        on_background: opts.cancel_on_background.then(|| {
            let cancel = cancel.clone();
            Box::new(move || {
                let (runner, run_id) = cancel.get().expect("the run has started");
                runner.cancel_run(None, *run_id);
            }) as Box<dyn Fn() + Send + Sync>
        }),
    });
    core.tools.set_command_host(host.clone());
    if opts.background_tools {
        core.tools.set_host_bridge(Arc::new(BackgroundTools));
    }
    if let Some(title) = opts.held_by {
        core.code_write_host()
            .take_folder(&repo, "code-session", title, "window")
            .await
            .unwrap();
    }
    let notes = Arc::new(Notes::default());
    core.set_notifier(notes.clone());
    let mut events = core.events.subscribe();
    let runner = Arc::new(JobRunner::new(core.clone()));
    runner.set_test_descriptor(Some(descriptor));

    let mut config = json!({ "plan_dir": PLAN_DIR });
    for (key, value) in opts.config.as_object().unwrap() {
        config[key] = value.clone();
    }
    let scope = core.scopes.get(bob.as_deref()).unwrap();
    let job_id = make_job(
        &scope.db,
        "autonomous_coding",
        Some(&repo),
        Some(config),
        &[],
    );
    let run_id = runner.run_now(&scope, job_id, opts.trigger).unwrap();
    let _ = cancel.set((runner.clone(), run_id));
    let run = wait_for_end(&scope.db, run_id).await;
    let mut checklists = Vec::new();
    while let Some(ev) = events.try_recv() {
        if let CoreEvent::JobProgress {
            run_id: id,
            checklist: Some(list),
            ..
        } = ev.event
        {
            if id == run_id {
                checklists.push(list);
            }
        }
    }
    Ended {
        run,
        repo,
        model,
        host,
        notes,
        checklists,
        _dir: dir,
        _workspaces: workspaces_dir,
    }
}

fn statuses(ended: &Ended) -> Vec<String> {
    ended.run.steps.iter().map(|s| s.status.clone()).collect()
}

fn phase(id: &str, title: &str) -> PhaseInfo {
    PhaseInfo {
        id: id.into(),
        title: title.into(),
        verify: PhaseVerify::Pending,
        repairs: 0,
        builds: 0,
    }
}

fn item(id: &str, title: &str, status: TaskStatus, phase: Option<&str>) -> TaskItem {
    TaskItem {
        id: id.into(),
        title: title.into(),
        description: "what done means".into(),
        status,
        attempts: if status == TaskStatus::Blocked { 3 } else { 0 },
        phase: phase.map(String::from),
        repair: false,
    }
}

// ── The run as a whole ──────────────────────────────────────────────────

#[tokio::test]
async fn a_run_goes_through_every_stage_and_commits_each() {
    let r = run(Opts::default()).await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert_eq!(statuses(&r), vec!["succeeded"; 5]);
    assert_eq!(r.output(FINALIZE), format!("Done — {REPORT}"));
    assert_eq!(r.output(DOCUMENT), "Wrote README.md");
    assert_eq!(
        r.commits(),
        vec![
            "chore: pre-ralph baseline",
            "feat: Phase 01 — Scaffold",
            "docs: autonomous coding run report",
            "docs: project README",
        ]
    );
    assert!(r.run.result_json.is_none());

    // The window was told how the loop went, and the user who walked away
    // is told it finished.
    let first = r.checklists.first().expect("a live checklist");
    assert!(first.iter().all(|e| e.status == "todo"), "{first:?}");
    assert!(first[0].label.starts_with("01. "), "{first:?}");
    let last = r.checklists.last().unwrap();
    assert!(last.iter().all(|e| e.status == "done"), "{last:?}");
    assert_eq!(
        r.notes.shown(),
        vec![(
            "Autonomous coding finished".to_string(),
            format!(
                "autonomous_coding: {} done, 0 blocked — report in {REPORT}",
                last.len()
            )
        )]
    );
}

/// A server user's run goes through every stage as anyone's does, with each
/// of its commands, git and checks alike, held to their folders; one with no
/// shell runs none and stops.
#[tokio::test]
async fn a_server_users_run_holds_its_commands_to_their_folders() {
    let r = run(Opts {
        bob: Some(ShellAccess::Sandboxed),
        ..Opts::default()
    })
    .await;
    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(r.commands().is_empty(), "{:?}", r.commands());
    let confined = r.host.confined.lock().unwrap().clone();
    assert!(confined.iter().any(|(c, _)| c.starts_with("git commit")));
    assert!(confined.iter().any(|(c, _)| c == VERIFY_CMD));
    assert!(confined.iter().all(|(_, network)| *network), "{confined:?}");
    assert_eq!(r.commits().len(), 4);

    // A confined run asks for no network: its commands get none.
    let r = run(Opts {
        bob: Some(ShellAccess::HostAccount),
        config: json!({ "confined": true }),
        ..Opts::default()
    })
    .await;
    let confined = r.host.confined.lock().unwrap().clone();
    assert!(r.commands().is_empty(), "{:?}", r.commands());
    assert!(!confined.is_empty());
    assert!(confined.iter().all(|(_, network)| !network), "{confined:?}");

    let r = run(Opts {
        bob: Some(ShellAccess::Off),
        ..Opts::default()
    })
    .await;
    assert_eq!(r.run.status, "failed");
    assert!(r.commands().is_empty(), "{:?}", r.commands());
    assert!(r.host.confined.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_run_told_to_leave_the_readme_writes_none() {
    let r = run(Opts {
        config: json!({ "write_readme": false }),
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert_eq!(r.output(DOCUMENT), "README.md left as it was");
    assert!(r.turns_of("document.readme").is_empty());
    assert!(
        !r.commits().iter().any(|c| c.contains("README")),
        "{:?}",
        r.commits()
    );
}

#[tokio::test]
async fn a_scheduled_run_is_refused_before_any_turn() {
    let r = run(Opts {
        trigger: "scheduled",
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "failed");
    assert!(r.error().contains("not on a schedule"), "{}", r.error());
    assert!(r.turns().is_empty());
    let shown = r.notes.shown();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "Autonomous coding failed");
    assert!(
        shown[0]
            .1
            .starts_with("autonomous_coding: Autonomous coding runs start"),
        "{shown:?}"
    );
}

#[tokio::test]
async fn a_run_without_a_plan_directory_fails() {
    let r = run(Opts {
        config: json!({ "plan_dir": "" }),
        ..Opts::default()
    })
    .await;

    assert!(r.error().contains("No plan directory configured"));
    assert!(r.turns().is_empty());
}

#[tokio::test]
async fn a_cancelled_run_marks_the_step_in_flight_cancelled() {
    let r = run(Opts {
        cancel_at: Some("loop.phase"),
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "cancelled");
    assert_eq!(r.step(LOOP).status, "cancelled");
    assert!(r.turns_of("finalize.report").is_empty());
    assert!(
        r.notes.shown().is_empty(),
        "a stop the user made needs no notice"
    );
}

#[tokio::test]
async fn a_run_does_not_start_in_a_folder_a_code_session_is_writing() {
    let r = run(Opts {
        held_by: Some("Fix the parser"),
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "failed");
    assert_eq!(
        r.error(),
        "Another session (Fix the parser) is editing this folder right now; wait for it to finish, or work in a worktree."
    );
    assert!(r.turns().is_empty());
    assert!(r.commands().is_empty());
}

// ── Preflight ───────────────────────────────────────────────────────────

#[tokio::test]
async fn an_attended_preflight_asks_about_a_risky_command_and_does_not_run_it_unasked() {
    // The run's delegate here answers no one: asking gets a refusal.
    let r = run(Opts {
        turns: vec![(
            "preflight",
            always(vec![
                call("run_command", json!({ "command": "rm -rf build" })),
                write(DECISIONS, &decisions_with(Some(VERIFY_CMD))),
                call("submit_preflight", json!({ "ready": true })),
            ]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(!r.commands().iter().any(|(c, _)| c == "rm -rf build"));
    assert!(r
        .tool_results()
        .iter()
        .any(|t| t.starts_with("Command denied by the user")));
    assert!(!r
        .tool_results()
        .iter()
        .any(|t| t.contains("unavailable in unattended runs")));
}

#[tokio::test]
async fn preflight_stops_the_run_when_no_verdict_is_reported() {
    let r = run(Opts {
        turns: vec![("preflight", always(vec![]))],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "failed");
    assert!(r
        .error()
        .contains("The model never reported a preflight verdict."));
    assert_eq!(r.step(PREFLIGHT).status, "failed");
    assert!(r.turns_of("decompose").is_empty());
    assert!(r.commits().is_empty());
}

#[tokio::test]
async fn preflight_lists_the_blockers_it_gave_dropping_any_that_are_not_text() {
    let r = run(Opts {
        turns: vec![(
            "preflight",
            always(vec![call(
                "submit_preflight",
                json!({ "ready": false, "blockers": ["Pick a database", 42, "Name the binary"] }),
            )]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(
        r.error(),
        "Preflight found blockers — fix the plan and re-run:\n- Pick a database\n- Name the binary"
    );
}

#[tokio::test]
async fn preflight_keeps_the_decision_count_and_the_closing_words() {
    let r = run(Opts::default()).await;

    assert_eq!(
        r.output(PREFLIGHT),
        format!("Ready to code — 2 decision(s) resolved → {DECISIONS}\n\n---\n\nAll settled.")
    );
}

#[tokio::test]
async fn preflight_may_write_only_inside_the_plan_folder() {
    let r = run(Opts {
        turns: vec![(
            "preflight",
            always(vec![
                write("src/early.rs", "// not yet\n"),
                write(DECISIONS, &decisions_with(Some(VERIFY_CMD))),
                call("submit_preflight", json!({ "ready": true })),
            ]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(!r.repo.join("src/early.rs").exists());
    assert!(r.tool_results().iter().any(|t| t.contains(
        "This run may only write inside plan/x/. Refusing to write \"src/early.rs\" — put the file under plan/x/."
    )));
}

#[tokio::test]
async fn a_decisions_file_only_described_is_asked_for_again_and_the_user_may_be_asked_then() {
    let r = run(Opts {
        turns: vec![
            (
                "preflight",
                always(vec![call("submit_preflight", json!({ "ready": true }))]),
            ),
            (
                "write.retry",
                script(|nth, _| {
                    if nth == 1 {
                        vec![write(DECISIONS, &decisions_with(Some(VERIFY_CMD)))]
                    } else {
                        vec![]
                    }
                }),
            ),
        ],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    // The report and the README are written by their first turns.
    let asks: Vec<Seen> = r
        .turns_of("write.retry")
        .into_iter()
        .filter(|t| t.user.contains(DECISIONS))
        .collect();
    assert_eq!(asks.len(), 2);
    assert!(asks[0].user.contains("ask the user now"));
    assert!(asks[0].tools.contains(&"ask_user_question".to_string()));
    assert!(r.output(PREFLIGHT).contains("0 decision(s) resolved"));
}

#[tokio::test]
async fn the_decisions_file_is_given_up_on_after_three_asks_and_a_chained_run_never_asks() {
    let r = run(Opts {
        trigger: "chained",
        turns: vec![(
            "preflight",
            always(vec![call("submit_preflight", json!({ "ready": true }))]),
        )],
        ..Opts::default()
    })
    .await;

    assert!(r.error().contains(&format!(
        "The decisions file was never written to {DECISIONS} after 3 attempts."
    )));
    let preflight = &r.turns_of("preflight")[0];
    assert!(!preflight.tools.contains(&"ask_user_question".to_string()));
    assert!(preflight.system.contains("NOBODY IS AVAILABLE NOW EITHER."));
    let asks = r.turns_of("write.retry");
    assert_eq!(asks.len(), 3);
    for ask in &asks {
        assert!(!ask.tools.contains(&"ask_user_question".to_string()));
        assert!(ask.user.contains("Do NOT do anything else"));
    }
}

#[tokio::test]
async fn a_muted_preflight_is_unattended_like_a_chained_one() {
    let r = run(Opts {
        config: json!({ "mute_preflight": true, "web_research": false }),
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    let preflight = &r.turns_of("preflight")[0];
    assert!(!preflight.tools.contains(&"ask_user_question".to_string()));
    assert!(!preflight.tools.contains(&"web_search".to_string()));
    assert!(!preflight.system.contains("WEB RESEARCH"));
    assert!(preflight
        .user
        .contains("Nobody is available to answer questions"));
}

// ── Decompose ───────────────────────────────────────────────────────────

#[tokio::test]
async fn decompose_writes_the_submitted_checklist_as_the_loop_state() {
    let r = run(Opts::default()).await;

    assert!(r.output(DECOMPOSE).starts_with(&format!(
        "Decomposed the plan into 1 phase(s) / 2 step(s) → {TODO}"
    )));
    let todo = r.todo();
    assert_eq!(todo.phases.len(), 1);
    assert_eq!(todo.phases[0].title, "Scaffold");
    assert_eq!(todo.phases[0].verify, PhaseVerify::Passed);
    assert_eq!(
        todo.items
            .iter()
            .map(|i| (i.id.as_str(), i.status))
            .collect::<Vec<_>>(),
        vec![("01", TaskStatus::Done), ("02", TaskStatus::Done)]
    );
}

#[tokio::test]
async fn decompose_asks_again_when_no_checklist_is_submitted() {
    let r = run(Opts {
        turns: vec![(
            "decompose",
            script(|nth, _| {
                if nth < 2 {
                    return vec![];
                }
                vec![call(
                    "submit_task_list",
                    json!({ "items": [{ "title": "Only", "description": "the one", "phase": "Core" }] }),
                )]
            }),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    let turns = r.turns_of("decompose");
    assert_eq!(turns.len(), 3);
    assert!(turns[1].user.contains("You did not call submit_task_list"));
    assert_eq!(
        r.todo()
            .items
            .iter()
            .map(|i| i.title.clone())
            .collect::<Vec<_>>(),
        vec!["Only"]
    );
}

#[tokio::test]
async fn decompose_fails_after_three_turns_without_a_checklist() {
    let r = run(Opts {
        turns: vec![("decompose", always(vec![]))],
        ..Opts::default()
    })
    .await;

    assert!(r.error().contains(
        "The model never produced a task list (no submit_task_list call) after 3 attempts."
    ));
    assert_eq!(r.step(DECOMPOSE).status, "failed");
    assert_eq!(r.turns_of("decompose").len(), 3);
    assert!(r.turns_of("loop.phase").is_empty());
}

#[tokio::test]
async fn a_guided_planning_plan_folder_is_parsed_instead_of_asking_the_model() {
    let r = run(Opts {
        files: vec![
            ("plan/x/overview.md", "# Overview\n".into()),
            (
                "plan/x/phase-01-core.md",
                "# Phase 01 — Core\n\n## Steps\n\n### Step 1 — Parser\n\n### Step 2 — Printer\n"
                    .into(),
            ),
            (
                "plan/x/phase-02-cli.md",
                "# Phase 02 — CLI\n\n## Steps\n\n1. Flags\n".into(),
            ),
        ],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(r.turns_of("decompose").is_empty());
    assert!(r
        .output(DECOMPOSE)
        .contains("Parsed the plan's own structure — 2 phase(s), 3 step(s)"));
    assert_eq!(
        r.turns_of("loop.phase")
            .iter()
            .map(|t| t.user.lines().next().unwrap_or_default().to_string())
            .collect::<Vec<_>>(),
        vec![
            "Implement ALL of Phase 01 — Core:",
            "Implement ALL of Phase 02 — CLI:"
        ]
    );
}

#[tokio::test]
async fn a_todo_file_on_disk_is_resumed_and_only_what_is_left_is_worked() {
    let plan = LoopPlan {
        phases: vec![
            PhaseInfo {
                verify: PhaseVerify::Passed,
                ..phase("01", "Core")
            },
            phase("02", "CLI"),
        ],
        items: vec![
            item("01", "Parser", TaskStatus::Done, Some("01")),
            item("02", "Flags", TaskStatus::Todo, Some("02")),
            item("03", "Help", TaskStatus::Blocked, Some("02")),
        ],
    };
    let r = run(Opts {
        files: vec![(TODO, render_todo_plan(&plan))],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(r.turns_of("decompose").is_empty());
    assert_eq!(
        r.output(DECOMPOSE),
        format!("Resumed {TODO} — 3 step(s): 1 done, 1 blocked, 1 to do")
    );
    let phases = r.turns_of("loop.phase");
    assert_eq!(phases.len(), 1);
    assert!(phases[0].user.contains("- 02. Flags"));
    assert!(!phases[0].user.contains("Help"));
    assert_eq!(
        r.output(FINALIZE),
        format!("Done with blockers (1) — {REPORT}")
    );
}

#[tokio::test]
async fn a_todo_file_with_no_phases_gets_one_so_it_is_still_verified() {
    let plan = LoopPlan {
        phases: vec![],
        items: vec![item("01", "All", TaskStatus::Todo, None)],
    };
    let r = run(Opts {
        files: vec![(TODO, render_todo_plan(&plan))],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.checks(), vec![VERIFY_CMD]);
    assert_eq!(r.todo().phases.len(), 1);
}

// ── Finalize and Document ───────────────────────────────────────────────

#[tokio::test]
async fn the_run_fails_on_the_report_step_when_the_report_is_never_written() {
    let r = run(Opts {
        turns: vec![("finalize.report", always(vec![]))],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "failed");
    assert!(r.error().contains(&format!(
        "The report was never written to {REPORT} after 3 attempts."
    )));
    assert_eq!(r.step(LOOP).status, "succeeded");
    assert_eq!(r.step(FINALIZE).status, "failed");
    assert!(r.turns_of("document.readme").is_empty());
}

/// A command that reads the app's own folder, which the host protects.
const OUTSIDE_COMMAND: &str = "cat /haruspex-test-app-data/haruspex.db";

#[tokio::test]
async fn a_command_that_leaves_the_project_is_refused_and_named_in_the_report() {
    let r = run(Opts {
        turns: vec![(
            "loop.phase",
            always(vec![
                call("run_command", json!({ "command": OUTSIDE_COMMAND })),
                write("src/a.rs", "x"),
                call("submit_phase_result", json!({ "note": "Built." })),
            ]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    // The command never reached the host.
    assert!(!r.commands().iter().any(|(c, _)| c == OUTSIDE_COMMAND));
    assert!(r.tool_results().iter().any(|t| t
        .starts_with("Error: Command blocked: it reaches outside this project (")
        && t.ends_with("Do not retry this command.")));
    let report = &r.turns_of("finalize.report")[0];
    assert!(report.system.contains("## Blocked at the boundary"));
    assert!(report
        .system
        .contains(&format!("   - `{OUTSIDE_COMMAND}` — ")));
}

#[tokio::test]
async fn a_risky_command_is_refused_with_no_one_asked() {
    let r = run(Opts {
        turns: vec![(
            "loop.phase",
            always(vec![
                call("run_command", json!({ "command": "rm -rf build" })),
                write("src/a.rs", "x"),
                call("submit_phase_result", json!({ "note": "Built." })),
            ]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(!r.commands().iter().any(|(c, _)| c == "rm -rf build"));
    assert!(r.tool_results().iter().any(|t| t.starts_with(
        "Error: Command blocked (Recursive force-delete (rm -rf / rm -r)): risky commands are unavailable in unattended runs"
    )));
    // A risky command is not a boundary refusal: the report does not list it.
    assert!(!r.turns_of("finalize.report")[0]
        .system
        .contains("Blocked at the boundary"));
}

#[tokio::test]
async fn a_readme_only_described_is_asked_for_again_under_its_own_kind() {
    let r = run(Opts {
        turns: vec![
            ("document.readme", always(vec![])),
            ("document.retry", always(vec![write("README.md", "# P\n")])),
        ],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.turns_of("document.retry").len(), 1);
    assert_eq!(r.output(DOCUMENT), "Wrote README.md");
}

#[tokio::test]
async fn a_readme_never_written_does_not_fail_a_run_that_did_its_work() {
    let r = run(Opts {
        turns: vec![("document.readme", always(vec![]))],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert_eq!(r.turns_of("document.retry").len(), 3);
    assert!(r
        .output(DOCUMENT)
        .starts_with("README.md was not written — The README was never written to README.md"));
}

// ── The loop: phase verification ────────────────────────────────────────

/// A verified phase git won't commit fails the run with git's reason, rather
/// than reporting the work done while it never reaches the branch.
#[tokio::test]
async fn a_phase_git_refuses_to_commit_fails_the_run() {
    let r = run(Opts {
        phase_commit_fails: true,
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "failed");
    let error = r.error();
    assert!(
        error.contains("Phase commit failed") && error.contains("cannot lock ref 'HEAD'"),
        "{error}"
    );
    assert!(!r.commits().iter().any(|c| c.contains("Phase 01")));
}

#[tokio::test]
async fn a_built_phase_is_verified_with_the_decisions_command_then_committed() {
    let r = run(Opts::default()).await;

    assert_eq!(r.checks(), vec![VERIFY_CMD]);
    assert_eq!(r.todo().phases[0].verify, PhaseVerify::Passed);
    assert!(r
        .commits()
        .contains(&"feat: Phase 01 — Scaffold".to_string()));
    assert_eq!(
        r.progress_headings(),
        vec![
            "## Phase 01 — Scaffold: build turn finished",
            "## Phase 01 — Scaffold: verification PASSED — phase committed",
        ]
    );
    assert!(r.output(LOOP).starts_with(
        "2 done, 0 blocked of 2 step(s), in 0 iteration(s); phases: 1 verified, 0 blocked, 0 unverified"
    ));
    let phase_turn = &r.turns_of("loop.phase")[0];
    assert!(phase_turn
        .user
        .contains("- 01. One\n  first\n- 02. Two\n  second"));
    assert!(phase_turn
        .user
        .ends_with("The runner will verify the phase with: `npm test`"));
}

#[tokio::test]
async fn the_plan_overviews_command_is_used_when_the_decisions_file_has_none() {
    let r = run(Opts {
        files: vec![(
            "plan/x/overview.md",
            "# Plan\n\n## Verification command\n\n```sh\ncargo test\n```\n".into(),
        )],
        turns: vec![(
            "preflight",
            always(vec![
                write(DECISIONS, &decisions_with(None)),
                call("submit_preflight", json!({ "ready": true })),
            ]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.checks(), vec!["cargo test"]);
}

#[tokio::test]
async fn phases_go_unverified_and_the_log_says_so_when_no_command_is_found() {
    let r = run(Opts {
        turns: vec![(
            "preflight",
            always(vec![
                write(DECISIONS, &decisions_with(None)),
                call("submit_preflight", json!({ "ready": true })),
            ]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(r.checks().is_empty());
    assert_eq!(
        r.progress_headings()
            .iter()
            .filter(|h| h.contains("No verification command"))
            .count(),
        1
    );
    assert_eq!(r.todo().phases[0].verify, PhaseVerify::Pending);
    assert!(r
        .output(LOOP)
        .contains("0 verified, 0 blocked, 1 unverified"));
    assert!(r.turns_of("loop.phase")[0]
        .user
        .contains("No verification command is configured for this run."));
}

// ── The loop: repair cycles ─────────────────────────────────────────────

#[tokio::test]
async fn a_failed_verification_injects_a_repair_item_and_is_run_again_after_it() {
    let r = run(Opts {
        verify_exits: vec![1, 0],
        turns: vec![("loop.repair", repairs_it())],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    let repair = r.turns_of("loop.repair");
    assert_eq!(repair.len(), 1);
    assert!(repair[0]
        .user
        .contains("EXACTLY ONE checklist item: 03. Repair phase 01"));
    assert!(repair[0]
        .user
        .contains("Verification output:\nFAIL: 1 test"));

    assert_eq!(r.checks(), vec![VERIFY_CMD, VERIFY_CMD]);
    let plan = r.todo();
    assert_eq!(plan.phases[0].verify, PhaseVerify::Passed);
    assert_eq!(plan.phases[0].repairs, 1);
    assert_eq!(
        plan.items
            .iter()
            .map(|i| (i.id.as_str(), i.status, i.repair))
            .collect::<Vec<_>>(),
        vec![
            ("01", TaskStatus::Done, false),
            ("02", TaskStatus::Done, false),
            ("03", TaskStatus::Done, true),
        ]
    );
    assert_eq!(
        r.progress_headings(),
        vec![
            "## Phase 01 — Scaffold: build turn finished".to_string(),
            format!(
                "## Phase 01 — Scaffold: verification FAILED (repair cycle 1/{MAX_PHASE_REPAIR_CYCLES} → injected 03)"
            ),
            "## Iteration 1 — 03. Repair phase 01 (cycle 1/5): done".to_string(),
            "## Phase 01 — Scaffold: verification PASSED — phase committed".to_string(),
        ]
    );
    assert_eq!(
        r.commits(),
        vec![
            "chore: pre-ralph baseline",
            "feat: Repair phase 01 (cycle 1/5) [ralph 03/03]",
            // The repair committed the fix; the phase commit carries the
            // runner's own TODO and PROGRESS.
            "feat: Phase 01 — Scaffold",
            "docs: autonomous coding run report",
            "docs: project README",
        ]
    );
}

#[tokio::test]
async fn a_failed_repairs_note_is_handed_to_the_next_cycle() {
    let r = run(Opts {
        verify_exits: vec![1, 1, 0],
        turns: vec![(
            "loop.repair",
            script(|nth, user| {
                if nth == 0 {
                    vec![iteration_result(
                        &assigned_item(user),
                        "failed",
                        "The fixture path is wrong; try tests/data.",
                    )]
                } else {
                    vec![
                        write("src/fix.rs", "// fixed\n"),
                        iteration_result(&assigned_item(user), "done", "Fixed."),
                    ]
                }
            }),
        )],
        ..Opts::default()
    })
    .await;

    let repairs = r.turns_of("loop.repair");
    assert!(repairs[1].user.contains(
        "Previous repair note:\nBLOCKED after 1 failed attempt(s). The fixture path is wrong; try tests/data."
    ));
    assert_eq!(
        r.todo()
            .items
            .iter()
            .map(|i| (i.id.as_str(), i.status))
            .collect::<Vec<_>>(),
        vec![
            ("01", TaskStatus::Done),
            ("02", TaskStatus::Done),
            ("03", TaskStatus::Blocked),
            ("04", TaskStatus::Done),
        ]
    );
    assert!(r
        .progress_headings()
        .contains(&"## Iteration 1 — 03. Repair phase 01 (cycle 1/5): failed".to_string()));
}

#[tokio::test]
async fn a_result_for_another_item_counts_as_a_failed_attempt() {
    let r = run(Opts {
        verify_exits: vec![1, 0],
        turns: vec![(
            "loop.repair",
            always(vec![iteration_result("01", "done", "Did item one again.")]),
        )],
        ..Opts::default()
    })
    .await;

    let plan = r.todo();
    let repair = plan.items.iter().find(|i| i.id == "03").unwrap();
    assert_eq!((repair.status, repair.attempts), (TaskStatus::Blocked, 1));
    // The window saw the repair run on its one attempt, then blocked.
    let shown = |status: &str| {
        r.checklists
            .iter()
            .flatten()
            .find(|e| e.label.starts_with("03.") && e.status == status)
            .and_then(|e| e.detail.clone())
    };
    assert_eq!(shown("running").as_deref(), Some("attempt 1/1"));
    assert_eq!(
        shown("blocked").as_deref(),
        Some("blocked after 1 attempt(s)")
    );
    assert!(r.file(PROGRESS).contains(
        "BLOCKED after 1 failed attempt(s). Reported a result for \"01\" instead of the assigned item 03"
    ));
    // A failed repair is not committed as a step.
    assert!(!r.commits().iter().any(|c| c.contains("[ralph")));
}

#[tokio::test]
async fn a_repair_that_reports_done_but_changed_nothing_fails() {
    let r = run(Opts {
        verify_exits: vec![1, 0],
        turns: vec![("loop.repair", reports("done", "Looked at it; all fine."))],
        ..Opts::default()
    })
    .await;

    let plan = r.todo();
    let repair = plan.items.iter().find(|i| i.id == "03").unwrap();
    assert_eq!((repair.status, repair.attempts), (TaskStatus::Blocked, 1));
    assert!(r
        .file(PROGRESS)
        .contains("BLOCKED after 1 failed attempt(s). Claimed done but changed nothing"));
    // The runner's own TODO and PROGRESS are not committed as the repair.
    assert!(!r.commits().iter().any(|c| c.contains("[ralph")));
}

#[tokio::test]
async fn a_repair_that_never_submits_a_result_fails() {
    let r = run(Opts {
        verify_exits: vec![1, 0],
        turns: vec![("loop.repair", always(vec![]))],
        ..Opts::default()
    })
    .await;

    assert!(r.file(PROGRESS).contains(
        "The iteration ended without a structured result (no submit_iteration_result call)."
    ));
}

#[tokio::test]
async fn a_phase_is_blocked_once_its_repair_cycles_run_out_and_its_work_committed_unverified() {
    let r = run(Opts {
        verify_exits: vec![1],
        turns: vec![("loop.repair", repairs_it())],
        ..Opts::default()
    })
    .await;

    let cycles = MAX_PHASE_REPAIR_CYCLES as usize;
    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert_eq!(r.turns_of("loop.repair").len(), cycles);
    assert_eq!(r.checks().len(), cycles + 1);
    let plan = r.todo();
    assert_eq!(plan.phases[0].verify, PhaseVerify::Blocked);
    assert_eq!(plan.phases[0].repairs, MAX_PHASE_REPAIR_CYCLES);
    assert_eq!(
        r.progress_headings().last().unwrap(),
        &format!(
            "## Phase 01 — Scaffold: verification still failing after {MAX_PHASE_REPAIR_CYCLES} \
             repair cycle(s) — phase BLOCKED (work committed, marked UNVERIFIED)"
        )
    );
    assert!(r
        .output(LOOP)
        .contains("phases: 0 verified, 1 blocked, 0 unverified"));
    assert!(r.commits().contains(
        &"feat: Phase 01 — Scaffold [UNVERIFIED — phase verification failed]".to_string()
    ));
}

#[tokio::test]
async fn a_command_a_repair_fixed_is_the_one_run_and_the_change_is_logged() {
    let r = run(Opts {
        verify_exits: vec![1, 0],
        turns: vec![(
            "loop.repair",
            script(|_, user| {
                vec![
                    write(DECISIONS, &decisions_with(Some("npm run test:unit"))),
                    iteration_result(&assigned_item(user), "done", "The command was wrong."),
                ]
            }),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.checks(), vec![VERIFY_CMD, "npm run test:unit"]);
    assert!(r.file(PROGRESS).contains(
        "## Verification command changed mid-run\n\n- phase verification: `npm test` → `npm run test:unit`"
    ));
    assert_eq!(r.todo().phases[0].verify, PhaseVerify::Passed);
}

#[tokio::test]
async fn a_phase_that_built_nothing_is_tried_three_times_then_blocked_without_verifying() {
    let r = run(Opts {
        turns: vec![(
            "loop.phase",
            always(vec![call(
                "submit_phase_result",
                json!({ "note": "Read the code." }),
            )]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.turns_of("loop.phase").len(), 3);
    assert!(r.checks().is_empty());
    assert_eq!(
        r.todo().items.iter().map(|i| i.status).collect::<Vec<_>>(),
        vec![TaskStatus::Blocked, TaskStatus::Blocked]
    );
    assert!(r
        .progress_headings()
        .last()
        .unwrap()
        .contains("NO WORK (attempt 3/3)"));
    assert_eq!(r.run.status, "succeeded", "{}", r.error());
}

// ── Git ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn with_git_off_no_git_command_runs_and_the_phase_is_still_verified() {
    let r = run(Opts {
        config: json!({ "use_git": false }),
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(!r.commands().iter().any(|(c, _)| c.starts_with("git")));
    assert!(!r.repo.join(".git").exists());
    assert_eq!(r.checks(), vec![VERIFY_CMD]);
    assert_eq!(r.todo().phases[0].verify, PhaseVerify::Passed);
}

#[tokio::test]
async fn with_git_off_a_repairs_done_is_believed_since_there_is_no_diff_to_check() {
    let r = run(Opts {
        config: json!({ "use_git": false }),
        verify_exits: vec![1, 0],
        turns: vec![("loop.repair", reports("done", "Fixed."))],
        ..Opts::default()
    })
    .await;

    let plan = r.todo();
    assert_eq!(
        plan.items.iter().find(|i| i.id == "03").unwrap().status,
        TaskStatus::Done
    );
}

#[tokio::test]
async fn a_phase_commit_that_fell_back_to_unsigned_says_so() {
    let r = run(Opts {
        sign_fails: true,
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(r.file(PROGRESS).contains("NOTE: commit made UNSIGNED"));
    assert!(r
        .commits()
        .contains(&"feat: Phase 01 — Scaffold".to_string()));
}

#[tokio::test]
async fn the_run_stops_at_the_baseline_when_signing_is_broken_and_it_never_commits_unsigned() {
    let r = run(Opts {
        sign_fails: true,
        config: json!({ "signing_fallback": "skip" }),
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "failed");
    assert!(r.error().contains("commit signing is not authorized"));
    assert_eq!(r.step(PREFLIGHT).status, "failed");
    assert!(r.turns_of("decompose").is_empty());
}

#[tokio::test]
async fn a_repository_with_commits_gets_a_branch_of_the_runs_own() {
    let r = run(Opts {
        files: vec![("src/existing.rs", "// here before\n".into())],
        init_repo: true,
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(r
        .commands()
        .iter()
        .any(|(c, _)| c.starts_with("git checkout -b haruspex/autonomous-coding/")));
    assert_eq!(r.commits()[..2], ["init", "chore: pre-ralph baseline"]);
    let branch = git_command("git branch --show-current", &r.repo);
    assert!(String::from_utf8_lossy(&branch.stdout).starts_with("haruspex/autonomous-coding/"));
}

#[tokio::test]
async fn a_folder_with_no_repository_stays_on_its_default_branch() {
    let r = run(Opts::default()).await;

    // Its whole history is the run.
    assert!(!r
        .commands()
        .iter()
        .any(|(c, _)| c.starts_with("git checkout -b")));
}

#[tokio::test]
async fn the_stacks_regenerable_folders_are_ignored_before_anything_is_staged() {
    let r = run(Opts {
        files: vec![
            ("package.json", "{}\n".into()),
            ("node_modules/dep/index.js", "x\n".into()),
        ],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(r.file(".gitignore").contains("node_modules/"));
    let tracked = git_command("git ls-files", &r.repo);
    assert!(!String::from_utf8_lossy(&tracked.stdout).contains("node_modules"));
}

// ── A confined run ──────────────────────────────────────────────────────

#[tokio::test]
async fn a_confined_run_gives_every_turn_the_sandbox_and_no_web_or_subtask_tools() {
    let r = run(Opts {
        config: json!({ "confined": true }),
        turns: vec![(
            "loop.phase",
            always(vec![
                call("run_command", json!({ "command": "git status --short" })),
                write("src/lib.rs", "fn main() {}\n"),
                call("submit_phase_result", json!({ "note": "Phase built." })),
            ]),
        )],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    let turns = r.turns();
    assert!(!turns.is_empty());
    for turn in &turns {
        assert!(
            turn.tools.contains(&"haruspex_docs".to_string()),
            "{}",
            turn.kind
        );
        for gone in ["web_search", "research_url", "fetch_url", "delegate"] {
            assert!(
                !turn.tools.contains(&gone.to_string()),
                "{} in {}",
                gone,
                turn.kind
            );
        }
        assert!(!turn.system.contains("WEB RESEARCH"));
    }
    // The coding turns still have what they code with.
    let phase_turn = &r.turns_of("loop.phase")[0];
    for kept in [
        "fs_write_text",
        "fs_edit_text",
        "run_command",
        "submit_phase_result",
    ] {
        assert!(phase_turn.tools.contains(&kept.to_string()), "{kept}");
    }
    // The runner's git, the verification command and the model's own
    // command all ran in the sandbox.
    let commands = r.commands();
    assert!(commands.iter().any(|(c, _)| c == "git status --short"));
    assert!(commands.iter().any(|(c, _)| c == VERIFY_CMD));
    assert!(commands
        .iter()
        .all(|(_, sandbox)| *sandbox == Some(CommandSandbox::NoNetwork)));
}

/// A loop turn that starts a dev server, reads it, and leaves it running.
fn leaves_a_server_running() -> Script {
    always(vec![
        call(
            "run_command",
            json!({ "command": "npm run dev", "background": true }),
        ),
        call("command_output", json!({ "id": "bg-7" })),
        write("src/lib.rs", "fn main() {}\n"),
        call("submit_phase_result", json!({ "note": "Phase built." })),
    ])
}

#[tokio::test]
async fn a_server_a_turn_started_is_stopped_before_the_phase_is_checked() {
    let r = run(Opts {
        background_tools: true,
        turns: vec![("loop.phase", leaves_a_server_running())],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert_eq!(
        *r.host.background.lock().unwrap(),
        [
            ("start npm run dev".to_string(), 0),
            ("stop bg-7".to_string(), 0)
        ]
    );
    assert_eq!(r.checks(), [VERIFY_CMD]);
    let results = r.tool_results();
    assert!(
        results
            .iter()
            .any(|t| t.starts_with("Started in the background (id bg-7).")
                && t.ends_with("It is stopped when your turn ends.")),
        "{results:?}"
    );
    assert!(results.iter().any(|t| t == "Running for 1s: npm run dev"));

    // Only the turns that can start one hear of it.
    for turn in r.turns() {
        let told = turn.system.contains("SERVERS AND WATCHERS");
        assert_eq!(told, turn.kind == "loop.phase", "{}", turn.kind);
        let has = turn.tools.contains(&"command_stop".to_string());
        assert_eq!(has, turn.kind == "loop.phase", "{}", turn.kind);
    }
}

#[tokio::test]
async fn a_cancelled_run_stops_the_server_its_turn_started() {
    let r = run(Opts {
        background_tools: true,
        cancel_on_background: true,
        turns: vec![("loop.phase", leaves_a_server_running())],
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "cancelled");
    let background = r.host.background.lock().unwrap();
    assert_eq!(background.last().unwrap().0, "stop bg-7", "{background:?}");
}

/// A turn that couldn't read or stop it, and one whose commands run in the
/// network sandbox, is told so instead of waiting out the timeout.
#[tokio::test]
async fn a_turn_that_cant_look_after_a_background_command_starts_none() {
    for (config, background_tools, why) in [
        (json!({}), false, "run it in the foreground"),
        (json!({ "confined": true }), true, "it runs in a sandbox"),
    ] {
        let r = run(Opts {
            config,
            background_tools,
            turns: vec![("loop.phase", leaves_a_server_running())],
            ..Opts::default()
        })
        .await;

        assert_eq!(r.run.status, "succeeded", "{}", r.error());
        assert!(r.host.background.lock().unwrap().is_empty());
        assert!(!r.commands().iter().any(|(c, _)| c == "npm run dev"));
        let results = r.tool_results();
        assert!(results.iter().any(|t| t.contains(why)), "{results:?}");
    }
}

#[tokio::test]
async fn a_confined_run_commits_unsigned_whatever_the_signing_fallback_says() {
    let r = run(Opts {
        config: json!({ "confined": true, "signing_fallback": "skip" }),
        sign_fails: true,
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    assert!(!r.commits().is_empty());
}

#[tokio::test]
async fn a_confined_run_refuses_to_start_where_the_sandbox_does_not_work() {
    let r = run(Opts {
        config: json!({ "confined": true }),
        probe: SandboxProbe {
            available: false,
            reason: Some("user namespaces are off".into()),
        },
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "failed");
    assert_eq!(
        r.error(),
        "Network sandbox unavailable: user namespaces are off"
    );
    assert!(r.turns().is_empty());
    assert!(r.commands().is_empty());
}

#[tokio::test]
async fn an_unconfined_run_has_no_sandbox_and_the_web_where_a_stage_lists_it() {
    let r = run(Opts {
        probe: SandboxProbe {
            available: false,
            reason: Some("never asked".into()),
        },
        ..Opts::default()
    })
    .await;

    assert_eq!(r.run.status, "succeeded", "{}", r.error());
    let phase_turn = &r.turns_of("loop.phase")[0];
    assert!(phase_turn.tools.contains(&"web_search".to_string()));
    assert!(!phase_turn.tools.contains(&"ask_user_question".to_string()));
    let commands = r.commands();
    assert!(!commands.is_empty());
    assert!(commands.iter().all(|(_, sandbox)| sandbox.is_none()));
}
