//! Settings → MCP servers, for a turn no window started.
//!
//! A turn the Desktop window starts names the MCP tools it may use
//! (`HostTurnOptions::mcp_tools`), decided by the window's registry filters
//! (`src/lib/agent/tools/_mcpNames.ts`). A turn from Remote control, the API
//! or a job has no window to ask, so core decides the same list here from
//! the same settings: the servers on for the turn's surface, and each one's
//! tools that are switched on. Without it such a turn was offered every tool
//! of every connected server, switched off or not.
//!
//! The rule, as `allowedMcpServerIds`, `isMcpToolEnabled` and the registry's
//! policy have it:
//!
//! - A server counts only while it is enabled and its setup is complete.
//! - Chat uses the servers with Chat access, and none in lean mode.
//! - A Code session uses its own list, or the servers with Code access when
//!   it has none. A read-only session gets only the tools a server marks
//!   read-only.
//! - A Shell tab with Full access uses the servers with Shell access; a
//!   read-only one gets none.
//! - A tool is on when the user switched it on, off when they switched it
//!   off, and otherwise on only when the catalog entry lists it in its tested
//!   `defaultTools`.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::Value;

use super::McpToolBridge;
use crate::db::InstanceDb;
use crate::settings::{get_section_value, SettingsSection};

/// The turn an MCP tool list is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpTurnScope {
    /// A Chat turn with someone at it.
    Chat,
    /// A Code session's turn. `servers` is the session's own list of server
    /// ids; `None` means the servers with Code access.
    Code {
        servers: Option<Vec<String>>,
        read_only: bool,
    },
    /// A Shell tab's turn.
    Shell { full_access: bool },
    /// A turn nobody is at: a sub-agent, or anything else run in the
    /// background. It gets no MCP tools unless its own allowlist names them.
    Unattended,
}

/// Which agent surfaces a server is on for. A field the settings leave out
/// takes the default (`DEFAULT_MCP_ACCESS`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct McpServerAccess {
    pub chat: bool,
    pub code: bool,
    pub shell: bool,
}

impl Default for McpServerAccess {
    fn default() -> Self {
        Self {
            chat: true,
            code: true,
            shell: false,
        }
    }
}

/// What the rule reads of one server in `integrations.mcp.servers`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct McpServerSettings {
    pub id: String,
    pub enabled: bool,
    pub setup_complete: bool,
    /// Absent fields fill from the defaults, as in the window.
    pub access: McpServerAccess,
    /// The user's own choice per tool, by the tool's own name.
    pub tool_enabled: HashMap<String, bool>,
    /// Everyone on a server with users may use it, not only admins.
    pub shared: bool,
}

impl McpServerSettings {
    /// Enabled, with its setup finished: a server that should be running.
    pub fn startable(&self) -> bool {
        self.enabled && self.setup_complete
    }

    /// Whether `tool` is switched on: the user's choice, else whether the
    /// catalog's `defaults` list it.
    pub fn tool_on(&self, tool: &str, defaults: &[String]) -> bool {
        match self.tool_enabled.get(tool) {
            Some(on) => *on,
            None => defaults.iter().any(|d| d == tool),
        }
    }
}

/// The configured servers, as Settings → MCP servers stores them. A server
/// whose entry does not parse is left out.
pub fn read_mcp_servers(db: &InstanceDb) -> Vec<McpServerSettings> {
    let section = get_section_value(db, SettingsSection::Integrations)
        .ok()
        .flatten();
    section
        .as_ref()
        .and_then(|v| v.pointer("/integrations/mcp/servers"))
        .and_then(Value::as_array)
        .map(|servers| {
            servers
                .iter()
                .filter_map(|s| serde_json::from_value::<McpServerSettings>(s.clone()).ok())
                .filter(|s| !s.id.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Whether `user_id` may use only the servers an admin shared: anyone on a
/// server with users who isn't an admin. The servers run with the
/// credentials an admin set them up with, so an unshared one is the admin's
/// own account.
pub fn shared_only(db: &InstanceDb, user_id: Option<&str>) -> bool {
    match user_id {
        None => false,
        Some(id) => !matches!(db.get_user(id), Ok(Some(user)) if user.admin),
    }
}

/// Whether `user_id`'s work may call server `server_id` (a turn, a job, the
/// PR watcher): always, but for [`shared_only`] users, only a shared server.
pub fn server_usable(db: &InstanceDb, user_id: Option<&str>, server_id: &str) -> bool {
    !shared_only(db, user_id)
        || read_mcp_servers(db)
            .iter()
            .any(|s| s.id == server_id && s.shared)
}

/// The configured servers `user_id` may use (see [`shared_only`]).
pub fn read_mcp_servers_for(db: &InstanceDb, user_id: Option<&str>) -> Vec<McpServerSettings> {
    let servers = read_mcp_servers(db);
    if shared_only(db, user_id) {
        servers.into_iter().filter(|s| s.shared).collect()
    } else {
        servers
    }
}

/// `integrations`, the Integrations section, as someone who may use only
/// shared servers reads it: with the rest left out of its server list.
pub fn hide_unshared(integrations: &mut Value) {
    if let Some(Value::Array(servers)) = integrations.pointer_mut("/integrations/mcp/servers") {
        servers.retain(|s| s.get("shared").and_then(Value::as_bool) == Some(true));
    }
}

/// `snapshot` (every section, as a browser loads them) for `user_id`: see
/// [`hide_unshared`].
pub fn hide_unshared_for(
    db: &InstanceDb,
    user_id: Option<&str>,
    snapshot: &mut crate::settings::SettingsSnapshot,
) {
    if shared_only(db, user_id) {
        if let Some(integrations) = snapshot
            .sections
            .get_mut(SettingsSection::Integrations.as_str())
        {
            hide_unshared(integrations);
        }
    }
}

/// Settings → General → Lean mode.
fn lean_mode(db: &InstanceDb) -> bool {
    get_section_value(db, SettingsSection::Ui)
        .ok()
        .flatten()
        .and_then(|ui| ui.get("leanMode").and_then(Value::as_bool))
        .unwrap_or(false)
}

/// The ids of the servers `scope` may use, of `servers`.
pub fn allowed_server_ids(
    servers: &[McpServerSettings],
    scope: &McpTurnScope,
    lean: bool,
) -> HashSet<String> {
    let startable = servers.iter().filter(|s| s.startable());
    let ids = |keep: &dyn Fn(&McpServerSettings) -> bool| {
        startable
            .clone()
            .filter(|s| keep(s))
            .map(|s| s.id.clone())
            .collect()
    };
    match scope {
        McpTurnScope::Unattended => HashSet::new(),
        McpTurnScope::Chat if lean => HashSet::new(),
        McpTurnScope::Chat => ids(&|s| s.access.chat),
        McpTurnScope::Code {
            servers: Some(list),
            ..
        } => ids(&|s| list.contains(&s.id)),
        McpTurnScope::Code { servers: None, .. } => ids(&|s| s.access.code),
        McpTurnScope::Shell { full_access: false } => HashSet::new(),
        McpTurnScope::Shell { full_access: true } => ids(&|s| s.access.shell),
    }
}

/// One connected server's tool, as the rule needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectedMcpTool {
    /// `mcp__<server>__<tool>`.
    pub name: String,
    pub server_id: String,
    pub tool_name: String,
    /// The server marks it `readOnlyHint`.
    pub read_only: bool,
}

/// The connected tools `scope` may use, by full name.
///
/// `defaults` gives a server's catalog `defaultTools`.
pub fn allowed_tools<'a>(
    servers: &[McpServerSettings],
    scope: &McpTurnScope,
    lean: bool,
    connected: impl IntoIterator<Item = &'a ConnectedMcpTool>,
    defaults: &dyn Fn(&str) -> Vec<String>,
) -> HashSet<String> {
    let allowed = allowed_server_ids(servers, scope, lean);
    let read_only_only = matches!(
        scope,
        McpTurnScope::Code {
            read_only: true,
            ..
        }
    );
    let mut defaults_of: HashMap<&str, Vec<String>> = HashMap::new();
    let mut out = HashSet::new();
    for tool in connected {
        if !allowed.contains(&tool.server_id) || (read_only_only && !tool.read_only) {
            continue;
        }
        let Some(server) = servers.iter().find(|s| s.id == tool.server_id) else {
            continue;
        };
        let defaults = defaults_of
            .entry(tool.server_id.as_str())
            .or_insert_with(|| defaults(&tool.server_id));
        if server.tool_on(&tool.tool_name, defaults) {
            out.insert(tool.name.clone());
        }
    }
    out
}

/// The connected tools of `bridge`, as [`allowed_tools`] reads them.
fn connected_tools(bridge: &dyn McpToolBridge) -> Vec<ConnectedMcpTool> {
    bridge
        .list_tools_sync()
        .into_iter()
        .filter_map(|def| {
            let name = def.function.name;
            let info = bridge.tool_info(&name)?;
            Some(ConnectedMcpTool {
                server_id: info.server_id,
                tool_name: info.tool_name,
                read_only: info.read_only,
                name,
            })
        })
        .collect()
}

/// The MCP tools a turn `scope` no window started may use, by full name:
/// what a window would name for it in `HostTurnOptions::mcp_tools`, from the
/// same settings. Empty without a bridge.
pub fn turn_mcp_tools(
    db: &InstanceDb,
    bridge: Option<&dyn McpToolBridge>,
    scope: &McpTurnScope,
    user_id: Option<&str>,
) -> HashSet<String> {
    let Some(bridge) = bridge else {
        return HashSet::new();
    };
    if *scope == McpTurnScope::Unattended {
        return HashSet::new();
    }
    // A server not theirs to use isn't in the list, so neither its tools
    // nor a Code session's own pick of it count.
    let servers = read_mcp_servers_for(db, user_id);
    let connected = connected_tools(bridge);
    allowed_tools(&servers, scope, lean_mode(db), &connected, &|id| {
        bridge.default_tools(id)
    })
}

/// A Code session's own MCP server list, from its stored JSON
/// (`code_sessions.mcp_servers`). `None`: the session has none of its own.
pub fn code_session_servers(stored: Option<&str>) -> Option<Vec<String>> {
    serde_json::from_str::<Vec<String>>(stored?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn server(id: &str, value: Value) -> McpServerSettings {
        let mut v = value;
        v["id"] = json!(id);
        serde_json::from_value(v).unwrap()
    }

    fn on(id: &str) -> McpServerSettings {
        server(id, json!({ "enabled": true, "setupComplete": true }))
    }

    fn tool(server: &str, name: &str, read_only: bool) -> ConnectedMcpTool {
        ConnectedMcpTool {
            name: format!("mcp__{server}__{name}"),
            server_id: server.into(),
            tool_name: name.into(),
            read_only,
        }
    }

    fn names(set: HashSet<String>) -> Vec<String> {
        let mut v: Vec<String> = set.into_iter().collect();
        v.sort();
        v
    }

    fn no_defaults(_: &str) -> Vec<String> {
        Vec::new()
    }

    #[test]
    fn absent_access_takes_the_windows_defaults() {
        let s = on("a");
        assert_eq!(s.access, McpServerAccess::default());
        assert!(s.access.chat && s.access.code && !s.access.shell);
        let partial = server(
            "b",
            json!({ "enabled": true, "setupComplete": true, "access": { "shell": true } }),
        );
        assert!(partial.access.chat && partial.access.code && partial.access.shell);
    }

    #[test]
    fn a_server_counts_only_when_enabled_and_set_up() {
        let servers = vec![
            on("ready"),
            server("off", json!({ "enabled": false, "setupComplete": true })),
            server(
                "halfway",
                json!({ "enabled": true, "setupComplete": false }),
            ),
        ];
        let ids = allowed_server_ids(&servers, &McpTurnScope::Chat, false);
        assert_eq!(names(ids), ["ready"]);
    }

    #[test]
    fn each_surface_reads_its_own_access_switch() {
        let servers = vec![
            server(
                "chat_only",
                json!({ "enabled": true, "setupComplete": true,
                        "access": { "chat": true, "code": false, "shell": false } }),
            ),
            server(
                "everywhere",
                json!({ "enabled": true, "setupComplete": true,
                        "access": { "chat": true, "code": true, "shell": true } }),
            ),
            on("defaults"),
        ];
        let chat = allowed_server_ids(&servers, &McpTurnScope::Chat, false);
        assert_eq!(names(chat), ["chat_only", "defaults", "everywhere"]);
        let code = McpTurnScope::Code {
            servers: None,
            read_only: false,
        };
        assert_eq!(
            names(allowed_server_ids(&servers, &code, false)),
            ["defaults", "everywhere"]
        );
        let full = McpTurnScope::Shell { full_access: true };
        assert_eq!(
            names(allowed_server_ids(&servers, &full, false)),
            ["everywhere"]
        );
        let read_only = McpTurnScope::Shell { full_access: false };
        assert!(allowed_server_ids(&servers, &read_only, false).is_empty());
    }

    #[test]
    fn lean_chat_and_unattended_turns_get_no_servers() {
        let servers = vec![on("a")];
        assert!(allowed_server_ids(&servers, &McpTurnScope::Chat, true).is_empty());
        assert!(allowed_server_ids(&servers, &McpTurnScope::Unattended, false).is_empty());
        // Lean mode is a Chat setting: Code keeps its servers.
        let code = McpTurnScope::Code {
            servers: None,
            read_only: false,
        };
        assert_eq!(names(allowed_server_ids(&servers, &code, true)), ["a"]);
    }

    #[test]
    fn a_code_sessions_own_list_wins_but_never_starts_a_disabled_server() {
        let servers = vec![
            server(
                "no_code",
                json!({ "enabled": true, "setupComplete": true, "access": { "code": false } }),
            ),
            on("default_code"),
            server("off", json!({ "enabled": false, "setupComplete": true })),
        ];
        let scope = McpTurnScope::Code {
            servers: Some(vec!["no_code".into(), "off".into()]),
            read_only: false,
        };
        assert_eq!(
            names(allowed_server_ids(&servers, &scope, false)),
            ["no_code"]
        );
        let none = McpTurnScope::Code {
            servers: Some(Vec::new()),
            read_only: false,
        };
        assert!(allowed_server_ids(&servers, &none, false).is_empty());
    }

    #[test]
    fn a_tool_is_on_by_the_users_choice_else_the_catalog_default() {
        let servers = vec![server(
            "notion",
            json!({ "enabled": true, "setupComplete": true,
                    "toolEnabled": { "notion-fetch": false, "notion-create-pages": true } }),
        )];
        let connected = [
            tool("notion", "notion-search", true),
            tool("notion", "notion-fetch", true),
            tool("notion", "notion-create-pages", false),
            tool("notion", "notion-query-database-view", true),
        ];
        let defaults = |_: &str| vec!["notion-search".to_string(), "notion-fetch".to_string()];
        let allowed = allowed_tools(&servers, &McpTurnScope::Chat, false, &connected, &defaults);
        assert_eq!(
            names(allowed),
            [
                "mcp__notion__notion-create-pages",
                "mcp__notion__notion-search"
            ]
        );
    }

    #[test]
    fn a_tool_nobody_vouched_for_stays_off() {
        let servers = vec![on("custom")];
        let connected = [tool("custom", "anything", false)];
        let allowed = allowed_tools(
            &servers,
            &McpTurnScope::Chat,
            false,
            &connected,
            &no_defaults,
        );
        assert!(allowed.is_empty());
    }

    #[test]
    fn a_read_only_code_session_keeps_only_read_only_tools() {
        let servers = vec![server(
            "gh",
            json!({ "enabled": true, "setupComplete": true,
                    "toolEnabled": { "get_issue": true, "create_issue": true } }),
        )];
        let connected = [
            tool("gh", "get_issue", true),
            tool("gh", "create_issue", false),
        ];
        let read_only = McpTurnScope::Code {
            servers: None,
            read_only: true,
        };
        let allowed = allowed_tools(&servers, &read_only, false, &connected, &no_defaults);
        assert_eq!(names(allowed), ["mcp__gh__get_issue"]);
        let writable = McpTurnScope::Code {
            servers: None,
            read_only: false,
        };
        let allowed = allowed_tools(&servers, &writable, false, &connected, &no_defaults);
        assert_eq!(
            names(allowed),
            ["mcp__gh__create_issue", "mcp__gh__get_issue"]
        );
    }

    #[test]
    fn a_connected_server_missing_from_settings_offers_nothing() {
        let connected = [tool("ghost", "x", true)];
        let allowed = allowed_tools(&[], &McpTurnScope::Chat, false, &connected, &|_| {
            vec!["x".to_string()]
        });
        assert!(allowed.is_empty());
    }

    #[test]
    fn settings_are_read_from_the_integrations_section() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&dir.path().join("s.db")).unwrap();
        assert!(read_mcp_servers(&db).is_empty());
        crate::settings::put_section_value(
            &db,
            SettingsSection::Integrations,
            &json!({ "integrations": { "mcp": { "servers": [
                { "id": "a", "label": "A", "enabled": true, "setupComplete": true,
                  "source": { "kind": "custom", "program": "x" },
                  "toolEnabled": { "t": true } },
                { "label": "no id" }
            ] } } }),
        )
        .unwrap();
        let servers = read_mcp_servers(&db);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].id, "a");
        assert!(servers[0].tool_on("t", &[]));
        assert!(!lean_mode(&db));
        crate::settings::put_section_value(&db, SettingsSection::Ui, &json!({ "leanMode": true }))
            .unwrap();
        assert!(lean_mode(&db));
    }

    /// On a server with users, someone who isn't an admin uses and sees
    /// only the servers an admin shared; an admin, the desktop and a server
    /// with no users use them all.
    #[test]
    fn a_user_who_isnt_an_admin_gets_only_shared_servers() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&dir.path().join("s.db")).unwrap();
        let integrations = json!({ "integrations": { "mcp": { "servers": [
            { "id": "mine", "enabled": true, "setupComplete": true },
            { "id": "ours", "enabled": true, "setupComplete": true, "shared": true }
        ] } } });
        crate::settings::put_section_value(&db, SettingsSection::Integrations, &integrations)
            .unwrap();
        let ann = db.create_user("ann", "h", true, 0).unwrap().id;
        let bob = db.create_user("bob", "h", false, 0).unwrap().id;

        let ids = |user: Option<&str>| -> Vec<String> {
            read_mcp_servers_for(&db, user)
                .into_iter()
                .map(|s| s.id)
                .collect()
        };
        assert_eq!(ids(None), ["mine", "ours"]);
        assert_eq!(ids(Some(&ann)), ["mine", "ours"]);
        assert_eq!(ids(Some(&bob)), ["ours"]);
        // Someone the server doesn't know gets nothing unshared.
        assert_eq!(ids(Some("gone")), ["ours"]);

        assert!(server_usable(&db, None, "mine"));
        assert!(server_usable(&db, Some(&ann), "mine"));
        assert!(!server_usable(&db, Some(&bob), "mine"));
        assert!(server_usable(&db, Some(&bob), "ours"));
        assert!(!server_usable(&db, Some(&bob), "nowhere"));

        // A Code session's own pick of an unshared server offers nothing.
        let connected = [tool("mine", "t", true), tool("ours", "t", true)];
        let pick = McpTurnScope::Code {
            servers: Some(vec!["mine".into(), "ours".into()]),
            read_only: false,
        };
        let on_all = |_: &str| vec!["t".to_string()];
        let servers = read_mcp_servers_for(&db, Some(&bob));
        assert_eq!(
            names(allowed_tools(&servers, &pick, false, &connected, &on_all)),
            ["mcp__ours__t"]
        );

        // Bob's settings list only the shared one.
        let mut section = integrations.clone();
        hide_unshared(&mut section);
        assert_eq!(
            section["integrations"]["mcp"]["servers"],
            json!([integrations["integrations"]["mcp"]["servers"][1]])
        );
        let mut snapshot = crate::settings::load_all_frontend(&db).unwrap();
        hide_unshared_for(&db, Some(&ann), &mut snapshot);
        let listed = |snap: &crate::settings::SettingsSnapshot| {
            snap.sections["integrations"]["integrations"]["mcp"]["servers"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(listed(&snapshot), 2);
        hide_unshared_for(&db, Some(&bob), &mut snapshot);
        assert_eq!(listed(&snapshot), 1);
    }
}
