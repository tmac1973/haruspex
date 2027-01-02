//! What asks and what doesn't, through core's own registry: each tool and
//! push against a mock App Toolchest with real git.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use haruspex_core::settings::{get_section_value, put_section_value, SettingsSection};
use haruspex_core::tools::deploy::{DeployCaller, DeployHost};
use haruspex_core::tools::mcp::McpToolBridge;
use haruspex_core::tools::native::boundary::ProtectedTargets;
use haruspex_core::tools::native::job_scope::JobTurnScope;
use haruspex_core::tools::registry::{CommandHost, CommandOutcome, ToolExecContext};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, CancellationToken, InteractionDelegate,
    NoopScreenCaptureService, ToolModeProfile, ToolOutput, ToolRegistry, UserQuestionRequest,
};
use serde_json::{json, Value};

use super::deploy_tests::{git, Bench};
use super::rules::DeployRules;
use crate::mcp::core_bridge::SupervisorMcpBridge;
use crate::mcp::types::{McpToolAnnotations, McpToolDescriptor};

/// Someone who says no to everything, or isn't there.
#[derive(Default)]
pub(super) struct Asked {
    pub away: bool,
    pub yes: bool,
    pub payloads: Mutex<Vec<Value>>,
}

#[async_trait]
impl InteractionDelegate for Asked {
    fn can_answer(&self, _: &str) -> bool {
        !self.away
    }
    async fn ask_user(
        &self,
        _: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        Err("not asked here".into())
    }
    async fn request_approval(
        &self,
        req: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        self.payloads.lock().unwrap().push(req.payload);
        Ok(match self.yes {
            true => ApprovalDecision::Approved,
            false => ApprovalDecision::Denied { reason: None },
        })
    }
}

/// Runs no command, and says it did.
struct Host;

#[async_trait]
impl CommandHost for Host {
    fn protected_targets(&self) -> ProtectedTargets {
        ProtectedTargets {
            home: "/home/u".into(),
            paths: Vec::new(),
            ports: Vec::new(),
            scratch_root: None,
        }
    }
    async fn run(
        &self,
        _: &str,
        _: &Path,
        _: u64,
        _: CancellationToken,
    ) -> Result<CommandOutcome, String> {
        Ok(CommandOutcome {
            stdout: "ran".into(),
            exit_code: Some(0),
            ..CommandOutcome::default()
        })
    }
}

/// What a call in `folder` runs with, as the user `bus` is stamped with.
pub(super) fn context(
    b: &Bench,
    bus: haruspex_core::events::EventBus,
    who: Arc<dyn InteractionDelegate>,
    folder: &str,
) -> ToolExecContext {
    ToolExecContext {
        descriptor: None,
        user_images: Vec::new(),
        user_audio: Vec::new(),
        skills: None,
        session_id: "s".into(),
        turn_id: "t".into(),
        profile: ToolModeProfile::Code,
        pty_session: None,
        deep_research: false,
        read_only: false,
        workdir: Some(folder.into()),
        db: Some(b.d.scopes.instance().clone()),
        user_db: None,
        user_paths: None,
        bus,
        redactor: haruspex_core::secrets::SecretRedactor::new(),
        screen: Arc::new(NoopScreenCaptureService),
        interaction: who,
        external: None,
        cancel: CancellationToken::new(),
    }
}

struct Desk {
    b: Bench,
    rules: Arc<DeployRules>,
    bridge: Arc<SupervisorMcpBridge>,
    tools: ToolRegistry,
    root: String,
}

pub(super) fn tool(name: &str, read_only: bool) -> McpToolDescriptor {
    McpToolDescriptor {
        name: name.into(),
        title: None,
        description: None,
        input_schema: json!({"type": "object"}),
        annotations: read_only.then_some(McpToolAnnotations {
            title: None,
            read_only_hint: Some(true),
            destructive_hint: None,
            idempotent_hint: None,
            open_world_hint: None,
        }),
    }
}

impl Desk {
    /// A project that deploys to the app `notes`.
    async fn new() -> Self {
        let b = Bench::new().await;
        let root = b.make("notes", "notes").await.root.unwrap();
        let db = b.d.scopes.instance();
        // Everything a user can switch off is off.
        let mut set = get_section_value(db, SettingsSection::Integrations)
            .unwrap()
            .unwrap();
        let named = [
            "app_promote",
            "app_rollback",
            "app_exec",
            "app_restart",
            "job_cancel",
        ];
        set["integrations"]["mcp"]["alwaysAllow"] = named
            .map(|t| json!({"serverId": "at", "toolName": t}))
            .to_vec()
            .into();
        put_section_value(db, SettingsSection::Integrations, &set).unwrap();
        let code = haruspex_core::settings::section_for_app_key("codeAutoApprove");
        put_section_value(db, code, &json!({"codeAutoApprove": true})).unwrap();

        let bridge = SupervisorMcpBridge::new(b.d.mcp.clone());
        bridge.set_defaults_source((**db).clone(), PathBuf::from("/nowhere"));
        let all = [
            ("apps_list", true),
            ("brand_new", true),
            ("unmarked", false),
            ("apps_create", false),
            ("app_connect", false),
            ("app_promote", false),
            ("app_rollback", false),
            ("app_exec", false),
            ("app_restart", false),
            ("app_backup", false),
            ("job_cancel", false),
        ];
        let all: Vec<_> = all.iter().map(|(n, r)| tool(n, *r)).collect();
        bridge.set_server_tools("at", Some("App Toolchest"), &all);
        let rules = Arc::new(DeployRules::new(b.d.clone()));
        let tools = ToolRegistry::new();
        tools.set_mcp_bridge(bridge.clone());
        tools.set_deploy_host(rules.clone());
        tools.set_command_host(Arc::new(Host));
        Self {
            b,
            rules,
            bridge,
            tools,
            root,
        }
    }

    fn data(&self, split: Option<bool>, published: bool) {
        *self.b.apps.split.lock().unwrap() = split;
        *self.b.apps.live.lock().unwrap() = published.then(|| "a".repeat(40));
    }

    fn ctx(&self, who: Arc<Asked>, folder: &str) -> ToolExecContext {
        let bus = haruspex_core::events::EventBus::new(4);
        context(&self.b, bus, who, folder)
    }

    /// Call `name` as `who`, from `folder`: the result, and what was asked.
    async fn call(
        &self,
        who: Asked,
        folder: &str,
        name: &str,
        args: Value,
    ) -> (ToolOutput, Vec<Value>) {
        let who = Arc::new(who);
        let ctx = self.ctx(who.clone(), folder);
        let out = self.tools.execute(name, args, &ctx).await;
        let asked = who.payloads.lock().unwrap().clone();
        (out, asked)
    }

    /// Whether `tool` ran without a question, for someone who would say no.
    async fn free(&self, folder: &str, tool: &str, args: Value) -> bool {
        let name = format!("mcp__at__{tool}");
        let (out, asked) = self.call(Asked::default(), folder, &name, args).await;
        assert_eq!(out.is_error, !asked.is_empty(), "{tool}: {}", out.content);
        assert!(asked.iter().all(|a| a["alwaysAsk"] == true), "{asked:?}");
        asked.is_empty()
    }

    /// The reasons a command is asked about; none when it just runs.
    async fn asks(&self, command: &str) -> Vec<String> {
        let args = json!({ "command": command });
        let (out, asked) = self
            .call(Asked::default(), &self.root, "run_command", args)
            .await;
        assert_eq!(
            out.is_error,
            !asked.is_empty(),
            "{command}: {}",
            out.content
        );
        let Some(asked) = asked.first() else {
            return Vec::new();
        };
        assert_eq!(asked["alwaysAsk"], true, "{command}");
        serde_json::from_value(asked["reasons"].clone()).unwrap()
    }

    fn commit(&self, file: &str) {
        let path = Path::new(&self.root).join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, uuid::Uuid::new_v4().to_string()).unwrap();
        assert!(git(&self.root, &["add", "."]).0);
        assert!(git(&self.root, &["commit", "-q", "-m", file]).0);
    }

    fn push(&self) {
        let (ok, said) = git(&self.root, &["push", "-q", "toolchest", "main"]);
        assert!(ok, "{said}");
    }

    fn other_folder(&self) -> String {
        let dir = self.b.dir.path().join("elsewhere");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(git(&dir.to_string_lossy(), &["init", "-q", "-b", "main"]).0);
        dir.to_string_lossy().into_owned()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_tool_is_not_there_and_a_new_read_only_one_is_on() {
    let d = Desk::new().await;
    let offered = d.bridge.list_tools_sync();
    let offered: Vec<&str> = offered.iter().map(|t| t.function.name.as_str()).collect();
    for hidden in ["apps_create", "app_connect"] {
        let name = format!("mcp__at__{hidden}");
        assert!(!offered.contains(&name.as_str()));
        let yes = Asked {
            yes: true,
            ..Asked::default()
        };
        let (out, _) = d.call(yes, &d.root, &name, json!({"app": "notes"})).await;
        assert!(out.is_error, "{}", out.content);
    }
    // Once each, for the project itself.
    assert_eq!(d.b.apps.called("apps_create"), 1);
    assert_eq!(d.b.apps.called("app_connect"), 1);
    let shown = d.bridge.without_hidden(
        "at",
        vec![tool("apps_create", false), tool("db_query", true)],
    );
    assert_eq!(shown.len(), 1);

    let on = d.bridge.default_tools("at");
    for name in ["apps_list", "brand_new", "app_promote", "app_restart"] {
        assert!(on.iter().any(|t| t == name), "{name}");
    }
    for name in ["app_exec", "unmarked"] {
        assert!(!on.iter().any(|t| t == name), "{name}");
    }
    assert!(d.bridge.runs_in_core("mcp__at__apps_list"));
    assert!(!d.bridge.runs_in_core("mcp__other__apps_list"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_tools_run_on_the_projects_own_app_only() {
    let d = Desk::new().await;
    d.data(Some(true), true);
    let (root, notes) = (d.root.clone(), json!({"app": "notes"}));
    assert!(d.free(&root, "app_backup", notes.clone()).await);
    assert!(d.free(&root, "app_restart", notes.clone()).await);
    assert!(!d.free(&root, "app_restart", json!({"app": "shop"})).await);
    assert!(!d.free(&root, "app_restart", json!({})).await);
    let elsewhere = d.other_folder();
    assert!(!d.free(&elsewhere, "app_backup", notes.clone()).await);

    // Shared data that is live: a restart may migrate it.
    for split in [Some(false), None] {
        d.data(split, true);
        assert!(!d.free(&root, "app_restart", notes.clone()).await);
        assert!(d.free(&root, "app_backup", notes.clone()).await);
        d.data(split, false);
        assert!(d.free(&root, "app_restart", notes.clone()).await);
    }
    d.b.apps.fail_next("app_status");
    assert!(!d.free(&root, "app_restart", notes).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_runs_in_the_projects_own_unpublished_app_only() {
    let d = Desk::new().await;
    let root = d.root.clone();
    let exec = |app: &str| json!({"app": app, "command": "ls"});
    let why = |args: Value, folder: String| {
        let d = &d;
        async move {
            let who = Asked::default();
            let (_, asked) = d.call(who, &folder, "mcp__at__app_exec", args).await;
            asked[0]["why"].as_str().unwrap_or_default().to_string()
        }
    };
    d.data(Some(true), false);
    assert!(d.free(&root, "app_exec", exec("notes")).await);
    assert!(!d.free(&root, "app_exec", exec("shop")).await);
    assert!(why(exec("shop"), root.clone()).await.contains("deploy"));
    assert!(!d.free(&d.other_folder(), "app_exec", exec("notes")).await);

    // Live is in the same container, whoever's data is whose.
    d.data(Some(true), true);
    assert!(!d.free(&root, "app_exec", exec("notes")).await);
    assert!(why(exec("notes"), root.clone()).await.contains("published"));

    // Not known whether it is published.
    d.data(Some(true), false);
    d.b.apps.fail_next("app_status");
    assert!(!d.free(&root, "app_exec", exec("notes")).await);

    // Nobody to ask: refused, as before.
    let away = Asked {
        away: true,
        ..Asked::default()
    };
    let (out, _) = d
        .call(away, &root, "mcp__at__app_exec", exec("notes"))
        .await;
    assert!(out.is_error, "{}", out.content);

    let code = haruspex_core::settings::section_for_app_key("codeAutoApprove");
    let off = json!({"codeAutoApprove": false});
    put_section_value(d.b.d.scopes.instance(), code, &off).unwrap();
    assert!(!d.free(&root, "app_exec", exec("notes")).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_stops_only_the_jobs_it_started() {
    let d = Desk::new().await;
    d.data(Some(true), true);
    let root = d.root.clone();
    let cancel = json!({"job_id": "job-app_restart"});
    assert!(!d.free(&root, "job_cancel", cancel.clone()).await);
    assert!(d.free(&root, "app_restart", json!({"app": "notes"})).await);
    // It ran: the mock has nothing to stop, which is its own answer.
    let name = "mcp__at__job_cancel";
    let (out, asked) = d.call(Asked::default(), &root, name, cancel).await;
    assert!(asked.is_empty());
    assert!(out.content.contains("It ended."), "{}", out.content);
    assert!(!d.free(&root, "job_cancel", json!({"job_id": "x"})).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publishing_asks_for_one_exact_commit() {
    let d = Desk::new().await;
    let head = d.b.apps.head("notes").unwrap();
    let promote = |args: Value, yes| {
        let who = Asked {
            yes,
            ..Asked::default()
        };
        d.call(who, &d.root, "mcp__at__app_promote", args)
    };
    for args in [
        json!({"app": "notes"}),
        json!({"app": "notes", "ref": "main"}),
    ] {
        let (_, asked) = promote(args, false).await;
        assert_eq!(asked[0]["args"], json!({"app": "notes", "ref": head}));
        assert_eq!(asked[0]["alwaysAsk"], true);
        let why = asked[0]["why"].as_str().unwrap();
        assert!(why.contains(&head[..10]), "{why}");
        assert!(why.contains("to http://notes.localhost."), "{why}");
    }
    assert_eq!(d.b.apps.called("app_promote"), 0);
    let other = "b".repeat(40);
    let (out, asked) = promote(json!({"app": "notes", "ref": other}), true).await;
    assert_eq!(asked[0]["args"]["ref"], other);
    assert!(!out.is_error);
    for name in ["feature", "HEAD", &head[..10], "main~1"] {
        let (out, asked) = promote(json!({"app": "notes", "ref": name}), true).await;
        assert!(asked.is_empty());
        assert!(out.content.contains("full commit id"), "{}", out.content);
    }
    assert_eq!(d.b.apps.called("app_promote"), 1);

    // Nobody there, or a session with no such project: never without a yes.
    let away = Asked {
        away: true,
        yes: true,
        ..Asked::default()
    };
    let args = json!({"app": "notes"});
    let (out, asked) = d.call(away, &d.root, "mcp__at__app_promote", args).await;
    assert!(out.is_error && asked.is_empty());
    let (root, exec) = (d.other_folder(), json!({"app": "notes", "command": "ls"}));
    assert!(!d.free(&root, "app_exec", exec).await);
    assert_eq!(d.b.apps.called("app_promote"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_push_during_the_question_leaves_the_commit_as_it_was() {
    struct Pushes(Arc<Desk>, Mutex<Vec<Value>>);
    #[async_trait]
    impl InteractionDelegate for Pushes {
        async fn ask_user(
            &self,
            _: UserQuestionRequest,
            _: CancellationToken,
        ) -> Result<String, String> {
            Err("not asked here".into())
        }
        async fn request_approval(
            &self,
            req: ApprovalRequest,
            _: CancellationToken,
        ) -> Result<ApprovalDecision, String> {
            self.0.commit("later.txt");
            self.0.push();
            self.1.lock().unwrap().push(req.payload);
            Ok(ApprovalDecision::Approved)
        }
    }
    let d = Arc::new(Desk::new().await);
    let before = d.b.apps.head("notes").unwrap();
    let mut ctx = d.ctx(Arc::default(), &d.root);
    ctx.interaction = Arc::new(Pushes(d.clone(), Mutex::default()));
    let args = json!({"app": "notes"});
    let out = d.tools.execute("mcp__at__app_promote", args, &ctx).await;
    assert!(!out.is_error, "{}", out.content);
    assert_ne!(d.b.apps.head("notes").unwrap(), before);
    assert_eq!(d.b.apps.last_args("app_promote")["ref"], before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_back_names_the_version_it_goes_to() {
    let d = Desk::new().await;
    let back = |args: Value| async {
        let name = "mcp__at__app_rollback";
        let yes = Asked {
            yes: true,
            ..Asked::default()
        };
        let (out, asked) = d.call(yes, &d.root, name, args).await;
        (out.is_error, asked.first().map(|a| a["args"].clone()))
    };
    *d.b.apps.promotions.lock().unwrap() = json!([{"id": 1, "commit": "aa", "status": "live"}]);
    assert_eq!(back(json!({"app": "notes"})).await, (true, None));
    *d.b.apps.promotions.lock().unwrap() = json!([
        {"id": 9, "commit": "ff", "status": "failed"},
        {"id": 8, "commit": "bb", "status": "live"},
        {"id": 7, "commit": "bb", "status": "superseded"},
        {"id": 6, "commit": "aa", "status": "superseded"},
        {"id": 5, "commit": "99", "status": "superseded"}
    ]);
    let to = |id: i64| (false, Some(json!({"app": "notes", "promotion_id": id})));
    assert_eq!(back(json!({"app": "notes"})).await, to(6));
    let named = json!({"app": "notes", "promotion_id": 5});
    assert_eq!(back(named).await, to(5));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_push_asks_only_when_it_may_reach_live_data() {
    let d = Desk::new().await;
    let push = "git push toolchest main";
    let none = Vec::<String>::new();
    let touches = |why: &[String]| why.iter().any(|w| w.starts_with("changes pb_migrations"));
    let may = |why: &[String]| why.iter().any(|w| w.starts_with("may push"));

    // Data of its own, or nothing live: pushing is never asked about.
    d.commit("pb_migrations/1.js");
    for (split, published) in [(Some(true), true), (Some(false), false), (None, false)] {
        d.data(split, published);
        assert_eq!(d.asks(push).await, none);
        assert_eq!(d.asks("git commit -am x && git push").await, none);
    }

    // No data at all, so none to share.
    d.data(Some(false), true);
    *d.b.apps.backend.lock().unwrap() = Some("none");
    assert_eq!(d.asks(push).await, none);
    *d.b.apps.backend.lock().unwrap() = Some("pocketbase");

    let url = d.b.apps.git_url("notes");
    for command in [
        push,
        "git push",
        "git push toolchest HEAD:main 2>&1 | tail",
        &format!("git push {url} main"),
        &format!("git push {} main", url.replace("127.0.0.1", "localhost")),
    ] {
        assert!(touches(&d.asks(command).await), "{command}");
    }
    let forced = d.asks("git push --force toolchest main").await;
    assert!(touches(&forced) && forced.len() == 2, "{forced:?}");
    d.data(None, true);
    assert!(touches(&d.asks(push).await));
    d.data(Some(false), true);
    // Taken back in a later commit, it still runs on the way.
    assert!(git(&d.root, &["rm", "-q", "-r", "pb_migrations"]).0);
    assert!(git(&d.root, &["commit", "-q", "-m", "gone"]).0);
    assert!(touches(&d.asks(push).await));
    d.push();

    // Nothing of the database in it.
    d.commit("src/app.js");
    assert_eq!(d.asks(push).await, none);
    assert_eq!(d.asks("git push").await, none);
    for command in [
        "git add . && git commit -m x && git push",
        "git merge feature && git push toolchest main",
        "git push toolchest $BRANCH",
        "git push --all toolchest",
        "git push toolchest no-such-branch",
    ] {
        assert!(may(&d.asks(command).await), "{command}");
    }
    d.b.apps.fail_next("app_sync_status");
    assert!(may(&d.asks(push).await));

    // Another remote is none of the app's business.
    let elsewhere = d.other_folder();
    assert!(git(&d.root, &["remote", "add", "origin", &elsewhere]).0);
    d.commit("pb_hooks/a.js");
    assert_eq!(d.asks("git push origin main").await, none);
    assert!(touches(&d.asks("git push toolchest main").await));

    // From another project's folder, by the way it goes to the app.
    let command = format!("cd \"{}\" && git push toolchest main", d.root);
    let args = json!({ "command": command });
    let (_, asked) = d
        .call(Asked::default(), &elsewhere, "run_command", args)
        .await;
    assert_eq!(asked.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_is_told_of_its_app_and_of_a_linked_worktree() {
    let d = Desk::new().await;
    d.data(Some(true), true);
    let note = |folder: &str| {
        let caller = DeployCaller::new("s", None, Some(Path::new(folder)));
        let rules = d.rules.clone();
        async move { rules.note(&caller).await }
    };
    let own = note(&d.root).await.unwrap();
    assert_eq!((own.server_id.as_str(), own.app.as_str()), ("at", "notes"));
    assert!(!own.shares_live_data && !own.linked_worktree);
    d.data(Some(false), true);
    assert!(note(&d.root).await.unwrap().shares_live_data);
    let tree = d.b.dir.path().join("tree").to_string_lossy().into_owned();
    assert!(git(&d.root, &["worktree", "add", "-q", "-b", "fix", &tree]).0);
    assert!(note(&tree).await.unwrap().linked_worktree);
    assert_eq!(note(&d.other_folder()).await, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_nobody_watches_may_not_push_to_live_data() {
    let d = Desk::new().await;
    d.commit("pb_migrations/1.js");
    let ctx = d.ctx(Arc::default(), &d.root);
    let push = json!({"command": "git push toolchest main"});
    let run = |attended| {
        let scope = JobTurnScope {
            attended,
            ..JobTurnScope::default()
        };
        let (push, ctx, host, rules) = (&push, &ctx, Arc::new(Host), d.rules.clone());
        async move {
            let out = scope.intercept("run_command", push, ctx, Some(host), Some(rules));
            out.await.unwrap()
        }
    };
    d.data(Some(true), true);
    assert!(run(false).await.content.contains("ran"));
    d.data(Some(false), true);
    let out = run(false).await;
    assert!(out.is_error && out.content.contains("Nobody is here"));
    let out = run(true).await;
    assert!(
        out.content.contains("denied by the user"),
        "{}",
        out.content
    );
}
