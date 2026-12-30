//! A Code turn in a project that deploys to an App Toolchest app: what it is
//! told, and which of that server's tools it gets.

mod common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Map, Value};

use haruspex_core::agent::HostTurnOptions;
use haruspex_core::code::CodeTurnService;
use haruspex_core::events::CoreEvent;
use haruspex_core::prompts::{DeployNote, PushBy};
use haruspex_core::settings::{put_section_value, SettingsSection};
use haruspex_core::tools::deploy::{DeployCaller, DeployHost, DeployRule, DEPLOY_PUSH};
use haruspex_core::tools::mcp::{McpRound, McpToolBridge, McpToolInfo};
use haruspex_core::tools::reach::denied_policy;
use haruspex_core::tools::ToolDefinition;

use common::sse::{spawn_scripted_llm, sse_text};
use common::{harness_with, Reply};

/// App Toolchest (`at`), and another server the session chose (`other`).
struct Servers;

#[async_trait]
impl McpToolBridge for Servers {
    fn list_tools_sync(&self) -> Vec<ToolDefinition> {
        ["at__app_status", "at__app_promote", "other__ping"]
            .map(|n| ToolDefinition::function(format!("mcp__{n}"), "d", json!({"type": "object"})))
            .to_vec()
    }
    fn tool_info(&self, name: &str) -> Option<McpToolInfo> {
        let (server, tool) = name.strip_prefix("mcp__")?.split_once("__")?;
        Some(McpToolInfo {
            server_id: server.into(),
            server_label: server.into(),
            tool_name: tool.into(),
            title: None,
            description: None,
            read_only: tool != "app_promote",
            input_schema: json!({"type": "object"}),
            policy: Default::default(),
        })
    }
    fn default_tools(&self, _: &str) -> Vec<String> {
        ["app_status", "app_promote", "ping"]
            .map(String::from)
            .to_vec()
    }
    async fn call_round(
        &self,
        _: &str,
        _: &str,
        _: Value,
        _: Option<Map<String, Value>>,
        _: Option<String>,
        _: bool,
    ) -> Result<McpRound, String> {
        Err("not called".into())
    }
}

/// Knows the projects in folders whose name ends in `mine`. Those of `held`
/// have no git access of their own.
struct Targets;

#[async_trait]
impl DeployHost for Targets {
    async fn note(&self, caller: &DeployCaller) -> Option<DeployNote> {
        let root = &caller.at.as_ref()?.root;
        let mine = root.ends_with("mine");
        let held = root.ends_with("held-mine");
        mine.then(|| DeployNote {
            server_id: "at".into(),
            app: "notes".into(),
            branch: "main".into(),
            push: if held { PushBy::Tool } else { PushBy::Git },
            ..DeployNote::default()
        })
    }
    async fn check(&self, _: &McpToolInfo, _: &Value, _: &DeployCaller) -> Result<(), String> {
        Ok(())
    }
    async fn rule(
        &self,
        _: &McpToolInfo,
        _: &Value,
        _: &DeployCaller,
    ) -> Result<DeployRule, String> {
        Err("not called".into())
    }
    async fn push_question(&self, _: &str, _: &DeployCaller) -> Option<String> {
        None
    }
}

/// The system prompt and MCP tools of a turn in the folder `project`, as the
/// window (which names only the session's own server) or without one.
async fn turn(
    project: &str,
    read_only: bool,
    window: bool,
    defer: &str,
) -> (String, HashSet<String>) {
    turn_that(project, read_only, window, defer, true).await
}

/// [`turn`], which may run commands only with `shell`.
async fn turn_that(
    project: &str,
    read_only: bool,
    window: bool,
    defer: &str,
    shell: bool,
) -> (String, HashSet<String>) {
    let (base_url, recorded) = spawn_scripted_llm(|_, _| sse_text("Done.")).await;
    let h = harness_with(vec![], Reply::Echo, 0, |_| {}).await;
    let on = |id: &str| json!({ "id": id, "enabled": true, "setupComplete": true });
    put_section_value(
        &h.db,
        SettingsSection::Integrations,
        &json!({ "integrations": { "mcp": { "servers": [on("at"), on("other")] } } }),
    )
    .unwrap();
    put_section_value(&h.db, SettingsSection::Ui, &json!({ "deferTools": defer })).unwrap();
    h.core.tools.set_mcp_bridge(Arc::new(Servers));
    h.core.tools.set_deploy_host(Arc::new(Targets));
    let mut descriptor = h.descriptor.clone();
    descriptor.base_url = base_url;
    let code = CodeTurnService::new(h.core.clone());
    code.set_test_descriptor(Some(descriptor));

    let root = h.workspace(project).to_string_lossy().into_owned();
    let own = Some(r#"["other"]"#.to_string());
    let session = h.user.create_code_session(&root, None, None).unwrap().id;
    let patch = serde_json::from_value(json!({ "mcpServers": own })).unwrap();
    h.user.update_code_session_meta(&session, &patch).unwrap();
    let host = HostTurnOptions {
        mcp_tools: window.then(|| HashSet::from(["mcp__other__ping".to_string()])),
        ..HostTurnOptions::default()
    };
    let mut rx = h.core.events.subscribe();
    let req = json!({
        "sessionId": session, "repoRoot": root, "content": "Hello", "readOnly": read_only,
    });
    let req = serde_json::from_value(req).unwrap();
    if shell {
        code.send_turn_as_host(req, None, None, host).unwrap();
    } else {
        let (denied, reach) = denied_policy();
        code.send_turn_with_denied_tools(req, None, None, denied, reach)
            .unwrap();
    }
    let ended = async {
        loop {
            match rx.try_recv().map(|e| e.event) {
                Some(CoreEvent::TurnComplete { .. }) => return,
                Some(CoreEvent::TurnError { message, .. }) => panic!("{message}"),
                Some(_) => {}
                None => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), ended)
        .await
        .expect("the turn ends");
    let sent = recorded.lock().unwrap()[0].clone();
    let tools = sent["tools"].as_array().unwrap().iter();
    let tools = tools
        .filter_map(|t| t["function"]["name"].as_str())
        .filter(|n| n.starts_with("mcp__") || *n == DEPLOY_PUSH)
        .map(str::to_string)
        .collect();
    let system = sent["messages"][0]["content"].as_str().unwrap().to_string();
    (system, tools)
}

fn names(list: &[&str]) -> HashSet<String> {
    list.iter().map(|n| format!("mcp__{n}")).collect()
}

#[tokio::test]
async fn a_project_with_an_app_gets_its_server_beside_the_sessions_own() {
    let all = names(&["other__ping", "at__app_status", "at__app_promote"]);
    for window in [false, true] {
        let (system, tools) = turn("mine", false, window, "off").await;
        assert!(system.starts_with("You are Haruspex Code Assistant"));
        assert!(system.contains("App Toolchest app `notes`"), "{system}");
        assert_eq!(tools, all, "window: {window}");
    }
    // One that only reads gets the tools that only read.
    let (_, tools) = turn("mine", true, false, "off").await;
    assert_eq!(tools, names(&["other__ping", "at__app_status"]));
}

#[tokio::test]
async fn only_a_turn_whose_git_cant_push_gets_the_tool_that_does() {
    // The others are above: none of them has it.
    let (system, tools) = turn("held-mine", false, false, "off").await;
    assert!(tools.contains(DEPLOY_PUSH), "{tools:?}");
    assert!(system.contains("call `deploy_push`") && !system.contains("git push"));
    let (system, tools) = turn("held-mine", true, false, "off").await;
    assert!(!tools.contains(DEPLOY_PUSH), "{tools:?}");
    assert!(system.contains("only reads") && !system.contains("deploy_push"));
}

#[tokio::test]
async fn a_turn_without_a_shell_gets_the_tool_whatever_its_git_can_do() {
    let (system, tools) = turn_that("mine", false, false, "off", false).await;
    assert!(tools.contains(DEPLOY_PUSH), "{tools:?}");
    assert!(system.contains("call `deploy_push`") && !system.contains("git push"));
    let (system, tools) = turn_that("mine", true, false, "off", false).await;
    assert!(!tools.contains(DEPLOY_PUSH), "{tools:?}");
    assert!(system.contains("only reads") && !system.contains("deploy_push"));
}

#[tokio::test]
async fn a_project_without_one_keeps_to_the_sessions_servers() {
    let (system, tools) = turn("another", false, false, "off").await;
    assert!(!system.contains("App Toolchest"));
    assert_eq!(tools, names(&["other__ping"]));
}

#[tokio::test]
async fn a_turn_that_loads_tools_when_needed_is_told_of_the_added_server() {
    let (system, tools) = turn("mine", false, false, "on").await;
    assert!(tools.is_empty());
    assert!(system.contains("mcp-at"), "{system}");
    let (system, _) = turn("another", false, false, "on").await;
    assert!(!system.contains("mcp-at"));
}
