//! What a server user's agent may do with App Toolchest: every tool it has,
//! through core's own registry, against a mock. The admin's one sign-in would
//! let each of them reach any app.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use haruspex_core::db::types::CodeLocation;
use haruspex_core::db::{DeployOwner, UserPatch};
use haruspex_core::prompts::PushBy;
use haruspex_core::scope::UserScopes;
use haruspex_core::settings::{get_section_value, put_section_value, SettingsSection};
use haruspex_core::tools::deploy::{user_tool, DeployCaller, DeployHost, UserTool};
use haruspex_core::tools::mcp::access::{turn_mcp_tools, McpTurnScope};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, CancellationToken, InteractionDelegate, ToolOutput,
    ToolRegistry, UserQuestionRequest,
};
use serde_json::{json, Value};

use super::access_tests::People;
use super::deploy_tests::Bench;
use super::rules::DeployRules;
use super::rules_tests::{context, tool, Asked};
use crate::mcp::core_bridge::SupervisorMcpBridge;

/// The tools an agent may never use for someone who isn't an admin.
const REFUSED: [&str; 4] = ["app_connect", "app_exec", "apps_create", "apps_lookup"];

struct Listed {
    name: String,
    read_only: bool,
    app: bool,
}

/// App Toolchest's tools, from its `docs/reference/mcp-tools.md`: whether
/// each only reads, and whether it takes an `app`.
fn listed() -> Vec<Listed> {
    let all: Vec<Value> = serde_json::from_str(include_str!("fixtures/tools.json")).unwrap();
    all.iter()
        .map(|t| Listed {
            name: t["name"].as_str().unwrap().into(),
            read_only: t["readOnly"] == true,
            app: t["app"] == true,
        })
        .collect()
}

/// A server with an admin, `ann`, who has the app `admins`; `bob` with
/// `bobs`, `eve` with `eves`; and `kim`, who may not deploy.
struct Team {
    b: Bench,
    rules: Arc<DeployRules>,
    bridge: Arc<SupervisorMcpBridge>,
    tools: ToolRegistry,
}

impl Team {
    async fn new() -> Self {
        let mut b = Bench::new().await;
        let db = b.d.scopes.instance().clone();
        for name in ["ann", "bob", "eve", "kim"] {
            db.create_user(name, "h", name == "ann", 1).unwrap();
        }
        b.d.scopes = UserScopes::with_user_files(db, b.bus.clone(), b.d.data_dir.clone(), None);
        b.apps.list_all.store(true, Ordering::SeqCst);
        b.apps.add("admins");

        // An admin switched on what isn't on by itself.
        let db = b.d.scopes.instance();
        let mut set = get_section_value(db, SettingsSection::Integrations)
            .unwrap()
            .unwrap();
        let server = &mut set["integrations"]["mcp"]["servers"][0];
        server["toolEnabled"] = json!({ "app_exec": true, "brand_new": true });
        put_section_value(db, SettingsSection::Integrations, &set).unwrap();

        let bridge = SupervisorMcpBridge::new(b.d.mcp.clone());
        bridge.set_defaults_source((**db).clone(), "/nowhere".into());
        let mut all: Vec<_> = listed()
            .iter()
            .map(|t| tool(&t.name, t.read_only))
            .collect();
        all.push(tool("brand_new", true));
        bridge.set_server_tools("at", Some("App Toolchest"), &all);
        let rules = Arc::new(DeployRules::new(b.d.clone()));
        let tools = ToolRegistry::new();
        tools.set_mcp_bridge(bridge.clone());
        tools.set_deploy_host(rules.clone());
        let team = Self {
            b,
            rules,
            bridge,
            tools,
        };
        for name in ["bob", "eve"] {
            team.permit(name, true);
            team.give(name, &format!("{name}s"));
        }
        team
    }

    fn id(&self, name: &str) -> String {
        let users = self.b.d.scopes.instance().list_users().unwrap();
        users.into_iter().find(|u| u.name == name).unwrap().id
    }

    fn permit(&self, name: &str, may_deploy: bool) {
        let patch = UserPatch {
            may_deploy: Some(may_deploy),
            ..Default::default()
        };
        let db = self.b.d.scopes.instance();
        db.update_user(&self.id(name), &patch).unwrap();
    }

    /// A new app called `app`, which `name` made.
    fn give(&self, name: &str, app: &str) {
        let row = DeployOwner {
            request_id: uuid::Uuid::new_v4().to_string(),
            server_id: "srv-1".into(),
            app_id: None,
            app: app.into(),
            user_id: self.id(name),
            created_at: "2026-12-29T00:00:00Z".into(),
        };
        let db = self.b.d.scopes.instance();
        assert!(db.claim_deploy_app(&row, 5).unwrap());
        let id = self.b.apps.add(app);
        db.own_deploy_app(&row.request_id, &id).unwrap();
    }

    async fn call_as(
        &self,
        name: Option<&str>,
        who: Arc<dyn InteractionDelegate>,
        tool: &str,
        args: Value,
    ) -> ToolOutput {
        let id = name.map(|n| self.id(n));
        let bus = self.b.bus.for_user(id.as_deref());
        let ctx = context(&self.b, bus, who, "/nowhere");
        let tool = format!("mcp__at__{tool}");
        self.tools.execute(&tool, args, &ctx).await
    }

    /// `name`'s agent calls `tool`; they say yes to whatever is asked.
    async fn call(&self, name: &str, tool: &str, args: Value) -> ToolOutput {
        let yes = Asked {
            yes: true,
            ..Asked::default()
        };
        self.call_as(Some(name), Arc::new(yes), tool, args).await
    }

    fn offered(&self, name: Option<&str>) -> Vec<String> {
        let id = name.map(|n| self.id(n));
        let scope = McpTurnScope::Code {
            servers: None,
            read_only: false,
        };
        let db = self.b.d.scopes.instance();
        let user = self.b.d.scopes.get(id.as_deref()).unwrap().db;
        let on = turn_mcp_tools(db, Some(&*self.bridge), &scope, id.as_deref(), &user);
        let mut on: Vec<String> = on
            .iter()
            .map(|t| t.trim_start_matches("mcp__at__").to_string())
            .collect();
        on.sort();
        on
    }
}

#[test]
fn every_tool_is_allowed_or_refused_by_name() {
    let all = listed();
    assert!(all.len() > 20);
    for t in &all {
        let name = t.name.as_str();
        match user_tool(name) {
            None => assert!(REFUSED.contains(&name), "{name}: say who may use it"),
            Some(how) => {
                assert!(!REFUSED.contains(&name), "{name}");
                assert_eq!(how == UserTool::OwnApp, t.app, "{name}");
            }
        }
    }
    for name in REFUSED {
        assert!(all.iter().any(|t| t.name == name), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permitted_users_turn_is_offered_the_allowed_tools_only() {
    let t = Team::new().await;
    let mut allowed: Vec<String> = listed()
        .into_iter()
        .map(|t| t.name)
        .filter(|n| !REFUSED.contains(&n.as_str()))
        .collect();
    allowed.sort();
    assert_eq!(t.offered(Some("bob")), allowed);
    assert!(t.offered(Some("kim")).is_empty());
    for admin in [Some("ann"), None] {
        let on = t.offered(admin);
        for tool in ["app_exec", "apps_lookup", "brand_new"] {
            assert!(on.iter().any(|t| t == tool), "{admin:?} {tool}");
        }
    }
    t.permit("bob", false);
    assert!(t.offered(Some("bob")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_that_isnt_allowed_never_reaches_the_server() {
    let t = Team::new().await;
    for tool in REFUSED.iter().chain(&["brand_new"]) {
        let out = t.call("bob", tool, json!({ "app": "bobs" })).await;
        assert!(out.is_error, "{tool}");
        assert_eq!(t.b.apps.called(tool), 0, "{tool}");
    }
    // An admin's agent still runs what it could.
    let out = t.call("ann", "app_exec", json!({ "app": "bobs" })).await;
    assert!(!out.is_error, "{}", out.content);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_tool_works_on_the_users_own_app_and_on_no_other() {
    let t = Team::new().await;
    *t.b.apps.promotions.lock().unwrap() = json!([
        { "id": 2, "commit": "b".repeat(40), "status": "live" },
        { "id": 1, "commit": "a".repeat(40), "status": "superseded" }
    ]);
    for listed in listed().iter().filter(|t| t.app) {
        let tool = listed.name.as_str();
        if REFUSED.contains(&tool) {
            continue;
        }
        let ok = t.call("bob", tool, json!({ "app": "bobs" })).await;
        assert!(!ok.is_error, "{tool}: {}", ok.content);
        assert!(t.b.apps.called(tool) > 0, "{tool}");
        // The desktop and an admin use any.
        for (who, app) in [(Some("ann"), "bobs"), (None, "eves")] {
            let yes = Asked {
                yes: true,
                ..Asked::default()
            };
            let args = json!({ "app": app });
            let out = t.call_as(who, Arc::new(yes), tool, args).await;
            assert!(!out.is_error, "{tool}: {}", out.content);
        }

        let before = t.b.apps.called(tool);
        let mut said = Vec::new();
        for app in ["eves", "admins", "nowhere"] {
            let out = t.call("bob", tool, json!({ "app": app })).await;
            assert!(out.is_error, "{tool} {app}");
            said.push(out.content.replace(app, "X"));
        }
        // Whether an app is there isn't told.
        said.dedup();
        assert_eq!(said.len(), 1, "{tool}: {said:?}");
        for args in [
            json!({}),
            json!({ "app": null }),
            json!({ "app": 7 }),
            json!({ "app": ["bobs"] }),
            json!({ "app": "Bobs" }),
            json!({ "app": "bobs " }),
            json!("bobs"),
        ] {
            let out = t.call("bob", tool, args.clone()).await;
            assert!(out.is_error, "{tool} {args}");
        }
        let out = t.call("kim", tool, json!({ "app": "bobs" })).await;
        assert!(out.content.contains("permission"), "{}", out.content);
        assert_eq!(t.b.apps.called(tool), before, "{tool}");
    }
    for tool in ["templates_list", "template_guide", "pb_migration_example"] {
        let out = t.call("bob", tool, json!({})).await;
        assert!(!out.is_error, "{tool}: {}", out.content);
        assert!(t.call("kim", tool, json!({})).await.is_error, "{tool}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_app_with_the_old_name_is_its_makers() {
    let t = Team::new().await;
    t.b.apps.delete("bobs");
    t.give("eve", "bobs");
    let args = json!({ "app": "bobs" });
    assert!(t.call("bob", "app_logs", args.clone()).await.is_error);
    assert!(!t.call("eve", "app_logs", args).await.is_error);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_answer_about_the_owner_is_a_no() {
    let t = Team::new().await;
    t.b.apps.fail_next("apps_lookup");
    let args = json!({ "app": "bobs" });
    assert!(t.call("bob", "app_logs", args.clone()).await.is_error);
    assert_eq!(t.b.apps.called("app_logs"), 0);
    assert!(!t.call("bob", "app_logs", args).await.is_error);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_list_of_apps_has_only_the_users_own() {
    let t = Team::new().await;
    let out = t.call("bob", "apps_list", json!({})).await;
    let said: Value = serde_json::from_str(&out.content).unwrap();
    assert_eq!(said["apps"].as_array().unwrap().len(), 1, "{said}");
    assert_eq!(said["apps"][0]["name"], "bobs");
    for other in ["eves", "admins"] {
        assert!(!out.content.contains(other), "{}", out.content);
        let all = t.call("ann", "apps_list", json!({})).await;
        assert!(all.content.contains(other), "{}", all.content);
    }

    // An older server gives no ids, so nobody's app can be told apart.
    t.b.apps.list_all.store(false, Ordering::SeqCst);
    let out = t.call("bob", "apps_list", json!({})).await;
    assert_eq!(out.content, r#"{"apps":[]}"#);

    // An answer in another shape, and what comes beside it.
    let info = t.tools.mcp_bridge().unwrap();
    let info = info.tool_info("mcp__at__apps_list").unwrap();
    let caller = |name: &str| DeployCaller::new("s", Some(&t.id(name)), None);
    for text in ["eves", r#"["eves"]"#, r#"{"apps":"eves"}"#] {
        let given = json!([{ "type": "text", "text": text }]);
        let beside = Some(json!({ "apps": ["eves"] }));
        let (content, rest) =
            t.rules
                .answer(&info, (given.clone(), beside.clone()), &caller("bob"));
        assert!(!content.to_string().contains("eves"), "{content}");
        assert_eq!(rest, None);
        let same = t
            .rules
            .answer(&info, (given.clone(), beside.clone()), &caller("ann"));
        assert_eq!(same, (given, beside));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_is_the_users_whose_call_started_it() {
    let t = Team::new().await;
    let job = json!({ "job_id": "job-app_restart" });
    for tool in ["job_status", "job_cancel"] {
        assert!(t.call("bob", tool, job.clone()).await.is_error, "{tool}");
        assert_eq!(t.b.apps.called(tool), 0);
    }
    t.call("bob", "app_restart", json!({ "app": "bobs" })).await;
    assert!(!t.call("bob", "job_status", job.clone()).await.is_error);
    // It reached the server, which has nothing to stop.
    let out = t.call("bob", "job_cancel", job.clone()).await;
    assert!(out.content.contains("It ended."), "{}", out.content);
    let (read, stopped) = (t.b.apps.called("job_status"), t.b.apps.called("job_cancel"));
    for tool in ["job_status", "job_cancel"] {
        assert!(t.call("eve", tool, job.clone()).await.is_error, "{tool}");
        for args in [json!({}), json!({ "job_id": 7 })] {
            assert!(t.call("bob", tool, args).await.is_error, "{tool}");
        }
    }
    assert_eq!(t.b.apps.called("job_status"), read);
    assert_eq!(t.b.apps.called("job_cancel"), stopped);
}

/// Someone who says yes after an admin withdrew their permission.
struct Withdrawn(Mutex<Option<Box<dyn FnOnce() + Send>>>);

#[async_trait]
impl InteractionDelegate for Withdrawn {
    fn can_answer(&self, _: &str) -> bool {
        true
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
        _: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        self.0.lock().unwrap().take().unwrap()();
        Ok(ApprovalDecision::Approved)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permission_withdrawn_holds_from_the_next_call_and_the_open_question() {
    let t = Team::new().await;
    let args = json!({ "app": "bobs" });
    assert!(!t.call("bob", "app_logs", args.clone()).await.is_error);
    t.permit("bob", false);
    let out = t.call("bob", "app_logs", args.clone()).await;
    assert!(out.content.contains("permission"), "{}", out.content);
    assert_eq!(t.b.apps.called("app_logs"), 1);

    t.permit("bob", true);
    let (db, id) = (t.b.d.scopes.instance().clone(), t.id("bob"));
    // What they had is the admins' now, until one gives it back.
    let out = t.call("bob", "app_logs", args.clone()).await;
    assert!(out.content.contains("no app called"), "{}", out.content);
    let app_id = db.deploy_cleanups("srv-1").unwrap().remove(0).app_id;
    let row = DeployOwner {
        request_id: "back".into(),
        server_id: "srv-1".into(),
        app_id: Some(app_id),
        app: "bobs".into(),
        user_id: String::new(),
        created_at: String::new(),
    };
    assert!(db.give_deploy_app(&row, Some(&id)).unwrap());
    let withdraw = move || {
        let patch = UserPatch {
            may_deploy: Some(false),
            ..Default::default()
        };
        db.update_user(&id, &patch).unwrap();
    };
    let who = Arc::new(Withdrawn(Mutex::new(Some(Box::new(withdraw)))));
    let out = t.call_as(Some("bob"), who, "app_promote", args).await;
    assert!(out.content.contains("permission"), "{}", out.content);
    assert_eq!(t.b.apps.called("app_promote"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publishing_asks_the_user_and_is_refused_with_nobody_there() {
    let t = Team::new().await;
    for tool in ["app_promote", "app_restart"] {
        let args = json!({ "app": "bobs" });
        let no = Arc::new(Asked::default());
        let out = t.call_as(Some("bob"), no.clone(), tool, args.clone()).await;
        assert!(out.content.contains("declined"), "{}", out.content);
        assert_eq!(no.payloads.lock().unwrap()[0]["alwaysAsk"], true);
        let away = Arc::new(Asked {
            away: true,
            yes: true,
            ..Asked::default()
        });
        let out = t.call_as(Some("bob"), away.clone(), tool, args).await;
        assert!(out.content.contains("nobody is here"), "{}", out.content);
        assert!(away.payloads.lock().unwrap().is_empty());
        assert_eq!(t.b.apps.called(tool), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_nobody_shared_is_refused_whatever_the_turn_was_given() {
    let t = Team::new().await;
    // Disconnected since: the tools are still known, the entry is gone.
    let none = json!({ "integrations": { "mcp": { "servers": [] } } });
    let db = t.b.d.scopes.instance();
    put_section_value(db, SettingsSection::Integrations, &none).unwrap();
    let out = t.call("bob", "app_logs", json!({ "app": "bobs" })).await;
    assert!(out.content.contains("isn't shared"), "{}", out.content);
    assert_eq!(t.b.apps.called("app_logs"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_users_turn_is_told_of_its_own_app_only() {
    let Some(p) = People::new().await else {
        return;
    };
    let project = p.project("bob", "game").await;
    let rules = DeployRules::new(p.b.d.clone());
    let at = |user: Option<String>| DeployCaller {
        session_id: "s".into(),
        user_id: user,
        at: Some(CodeLocation {
            wsl_distro: None,
            root: project.root.clone(),
        }),
    };
    let bob = p.id("bob");
    let note = rules.note(&at(Some(bob.clone()))).await.unwrap();
    assert_eq!((note.app.as_str(), note.push), ("game", PushBy::Tool));
    assert!(!haruspex_core::prompts::code::deploy_note(&note).contains("git push"));
    assert_eq!(rules.note(&at(Some(p.id("eve")))).await, None);

    // Its app is someone else's by now.
    let db = p.b.d.scopes.instance();
    let row = db.deploy_owners("srv-1").unwrap().remove(0);
    db.drop_deploy_app(&row.request_id).unwrap();
    assert_eq!(rules.note(&at(Some(bob))).await, None);

    let admins = p.project("ann", "admins").await;
    let caller = DeployCaller::new("s", Some(&p.id("ann")), Some(admins.root.as_ref()));
    let note = rules.note(&caller).await.unwrap();
    assert_eq!((note.app.as_str(), note.push), ("admins", PushBy::Git));
}
