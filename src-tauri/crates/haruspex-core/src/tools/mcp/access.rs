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
use serde_json::{json, Value};

use super::McpToolBridge;
use crate::db::{InstanceDb, UserDb};
use crate::settings::{get_section_value, SettingsSection};
use crate::tools::deploy::user_tool;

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
        .map(|servers| parse_servers(servers))
        .unwrap_or_default()
}

/// `servers` as the rule reads them, leaving out one that doesn't parse.
fn parse_servers(servers: &[Value]) -> Vec<McpServerSettings> {
    servers
        .iter()
        .filter_map(|s| serde_json::from_value::<McpServerSettings>(s.clone()).ok())
        .filter(|s| !s.id.is_empty())
        .collect()
}

/// Whether `user_id` may use only the servers an admin shared, and their
/// own: anyone on a server with users who isn't an admin. The instance's
/// servers run with the credentials an admin set them up with, so an
/// unshared one is the admin's own account.
pub fn shared_only(db: &InstanceDb, user_id: Option<&str>) -> bool {
    match user_id {
        None => false,
        Some(id) => !matches!(db.get_user(id), Ok(Some(user)) if user.admin),
    }
}

/// Where a server user keeps the MCP servers they added for themselves: a
/// key of the Integrations section in their own file, beside their
/// personal keys and never one of them, so only their own saves
/// ([`put_own_servers`]) change it. Each is a remote server, run with the
/// token they gave it, kept as `u:<their id>:mcp:<server id>:token`.
pub const OWN_SERVERS_KEY: &str = "ownMcpServers";

/// The servers `user` added for themselves, as stored. None on the desktop
/// and on a server with no users, where their file is the instance's.
pub fn own_servers_json(instance: &InstanceDb, user: &UserDb) -> Vec<Value> {
    if user.same_file_as(instance) {
        return Vec::new();
    }
    get_section_value(&user.settings_file(), SettingsSection::Integrations)
        .ok()
        .flatten()
        .and_then(|section| section.get(OWN_SERVERS_KEY).cloned())
        .and_then(|own| match own {
            Value::Array(servers) => Some(servers),
            _ => None,
        })
        .unwrap_or_default()
}

/// Keep `servers` as the ones `user` added for themselves. The caller has
/// checked each (`haruspex_services::owner::mcp_rpc::save_own_servers`).
pub fn put_own_servers(
    instance: &InstanceDb,
    user: &UserDb,
    servers: Vec<Value>,
) -> Result<(), String> {
    if user.same_file_as(instance) {
        return Err("Only a server user has servers of their own.".into());
    }
    let file = user.settings_file();
    let mut section = match get_section_value(&file, SettingsSection::Integrations)? {
        Some(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    section.insert(OWN_SERVERS_KEY.to_string(), Value::Array(servers));
    crate::settings::put_section_value(
        &file,
        SettingsSection::Integrations,
        &Value::Object(section),
    )
}

/// The catalog entry the App Toolchest connection keeps.
const APP_TOOLCHEST: &str = "app-toolchest";

fn is_app_toolchest(server: &Value) -> bool {
    let source = |key: &str| server.pointer(key).and_then(Value::as_str);
    source("/source/kind") == Some("remote") && source("/source/entryId") == Some(APP_TOOLCHEST)
}

/// Whether `user_id` has an admin's permission to deploy.
fn may_deploy(instance: &InstanceDb, user_id: Option<&str>) -> bool {
    user_id.is_some_and(|id| matches!(instance.get_user(id), Ok(Some(u)) if u.may_deploy))
}

/// The App Toolchest connection as someone who may only deploy reads it: its
/// name, where it is on, and the switches of the tools they may use. Nothing
/// says where it is or how Haruspex signs in to it. It reads as shared, so
/// their Settings show it as an admin's to change.
fn app_toolchest_for_user(server: &Value) -> Value {
    let mut shown = json!({
        "source": { "kind": "remote", "url": "", "entryId": APP_TOOLCHEST },
        "secrets": {}, "toolEnabled": {}, "proxyUse": "auto", "addonProjects": [],
        "shared": true,
    });
    for key in ["id", "label", "enabled", "setupComplete", "access"] {
        if let Some(value) = server.get(key) {
            shown[key] = value.clone();
        }
    }
    if let Some(Value::Object(switches)) = server.get("toolEnabled") {
        let theirs = switches.iter().filter(|(t, _)| user_tool(t).is_some());
        shown["toolEnabled"] = theirs.map(|(t, on)| (t.clone(), on.clone())).collect();
    }
    shown
}

/// The id of the App Toolchest connection, when `user_id` isn't an admin and
/// may deploy to it. They use it through `tools::deploy` alone, so it isn't
/// [`server_usable`] to them.
pub fn deploy_server(instance: &InstanceDb, user_id: Option<&str>) -> Option<String> {
    if !shared_only(instance, user_id) || !may_deploy(instance, user_id) {
        return None;
    }
    let configured = configured_json(instance);
    let server = configured.iter().find(|s| is_app_toolchest(s))?;
    Some(server.get("id")?.as_str()?.to_string())
}

fn configured_json(instance: &InstanceDb) -> Vec<Value> {
    get_section_value(instance, SettingsSection::Integrations)
        .ok()
        .flatten()
        .and_then(|v| v.pointer("/integrations/mcp/servers").cloned())
        .and_then(|v| match v {
            Value::Array(servers) => Some(servers),
            _ => None,
        })
        .unwrap_or_default()
}

/// The servers `user_id` may use, as stored: every configured one, or, for
/// a [`shared_only`] user, the shared ones and their own after them. One who
/// may deploy also gets App Toolchest, as [`app_toolchest_for_user`] shows it.
pub fn servers_json_for(instance: &InstanceDb, user_id: Option<&str>, user: &UserDb) -> Vec<Value> {
    let configured = configured_json(instance);
    if !shared_only(instance, user_id) {
        return configured;
    }
    let deploys = may_deploy(instance, user_id);
    let mut servers: Vec<Value> = configured
        .into_iter()
        .filter_map(|s| match is_app_toolchest(&s) {
            true => deploys.then(|| app_toolchest_for_user(&s)),
            false => (s.get("shared").and_then(Value::as_bool) == Some(true)).then_some(s),
        })
        .collect();
    servers.extend(own_servers_json(instance, user));
    servers
}

/// [`servers_json_for`], read as the rule reads them.
pub fn read_mcp_servers_for(
    instance: &InstanceDb,
    user_id: Option<&str>,
    user: &UserDb,
) -> Vec<McpServerSettings> {
    parse_servers(&servers_json_for(instance, user_id, user))
}

/// Whether `user_id`'s work may call server `server_id` (a turn, a job, the
/// PR watcher, a browser reading its log): always, but for a
/// [`shared_only`] user only a shared server or one of their own. Never App
/// Toolchest, whose every call to one of its tools is checked instead
/// ([`deploy_server`]).
pub fn server_usable(
    instance: &InstanceDb,
    user_id: Option<&str>,
    user: &UserDb,
    server_id: &str,
) -> bool {
    !shared_only(instance, user_id)
        || read_mcp_servers_for(instance, user_id, user)
            .iter()
            .any(|s| s.id == server_id && !is_connection(instance, server_id))
}

/// Whether `server_id` is the App Toolchest connection.
fn is_connection(instance: &InstanceDb, server_id: &str) -> bool {
    configured_json(instance)
        .iter()
        .any(|s| is_app_toolchest(s) && s.get("id").and_then(Value::as_str) == Some(server_id))
}

/// Whether `server_id` is one `user` added for themselves.
pub fn is_own_server(instance: &InstanceDb, user: &UserDb, server_id: &str) -> bool {
    own_servers_json(instance, user)
        .iter()
        .any(|s| s.get("id").and_then(Value::as_str) == Some(server_id))
}

/// `integrations`, the Integrations section, as `user_id` reads it: its
/// server list is [`servers_json_for`] theirs.
pub fn show_servers_for(
    instance: &InstanceDb,
    user_id: Option<&str>,
    user: &UserDb,
    integrations: &mut Value,
) {
    if !shared_only(instance, user_id) {
        return;
    }
    let servers = servers_json_for(instance, user_id, user);
    if let Some(object) = integrations.as_object_mut() {
        object.remove(OWN_SERVERS_KEY);
        let mcp = object
            .entry("integrations")
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .map(|i| {
                i.entry("mcp")
                    .or_insert_with(|| Value::Object(Default::default()))
            });
        if let Some(Value::Object(mcp)) = mcp {
            mcp.insert("servers".into(), Value::Array(servers));
        }
    }
}

/// `snapshot` (every section, as a browser loads them) for `user_id`: see
/// [`show_servers_for`].
pub fn show_servers_in_snapshot(
    instance: &InstanceDb,
    user_id: Option<&str>,
    user: &UserDb,
    snapshot: &mut crate::settings::SettingsSnapshot,
) {
    if let Some(integrations) = snapshot
        .sections
        .get_mut(SettingsSection::Integrations.as_str())
    {
        show_servers_for(instance, user_id, user, integrations);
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
    user: &UserDb,
) -> HashSet<String> {
    let Some(bridge) = bridge else {
        return HashSet::new();
    };
    if *scope == McpTurnScope::Unattended {
        return HashSet::new();
    }
    // A server not theirs to use isn't in the list, so neither its tools
    // nor a Code session's own pick of it count.
    let servers = read_mcp_servers_for(db, user_id, user);
    let mut connected = connected_tools(bridge);
    if let Some(id) = deploy_server(db, user_id) {
        connected.retain(|t| t.server_id != id || user_tool(&t.tool_name).is_some());
    }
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

    /// Someone an admin lets deploy sees that App Toolchest is there, not
    /// where it is or how it is signed in to; it is never shared.
    #[test]
    fn a_user_who_may_deploy_sees_app_toolchest_without_its_address() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open(&dir.path().join("s.db")).unwrap();
        // Marked shared by hand, which Settings refuses.
        let integrations = json!({ "integrations": { "mcp": { "servers": [{
            "id": "at", "label": "App Toolchest", "enabled": true, "setupComplete": true,
            "shared": true, "access": { "chat": false, "code": true, "shell": false },
            "source": { "kind": "remote", "url": "https://apps.example.test/mcp",
                        "entryId": APP_TOOLCHEST, "caPem": "PEM", "toolchestId": "srv" },
            "secrets": { "remoteToken": "tok" }, "storedSecrets": ["oauth"],
            "signInGroup": "g", "oauthScopes": ["s"], "proxyUse": "never", "later": "x",
            "toolEnabled": { "app_logs": false, "app_exec": true }
        }] } } });
        crate::settings::put_section_value(&db, SettingsSection::Integrations, &integrations)
            .unwrap();
        let id = |name: &str, admin| db.create_user(name, "h", admin, 0).unwrap().id;
        let (ann, bob) = (id("ann", true), id("bob", false));
        let file = UserDb::open_in_memory();
        let seen = |user: &str| servers_json_for(&db, Some(user), &file);
        assert!(seen(&bob).is_empty());
        assert_eq!(deploy_server(&db, Some(&bob)), None);

        let patch = crate::db::UserPatch {
            may_deploy: Some(true),
            ..Default::default()
        };
        for user in [&ann, &bob] {
            db.update_user(user, &patch).unwrap();
        }
        assert_eq!(
            seen(&bob),
            [json!({
                "id": "at", "label": "App Toolchest", "enabled": true, "setupComplete": true,
                "access": { "chat": false, "code": true, "shell": false },
                "source": { "kind": "remote", "url": "", "entryId": APP_TOOLCHEST },
                "secrets": {}, "toolEnabled": { "app_logs": false },
                "proxyUse": "auto", "addonProjects": [], "shared": true
            })]
        );
        assert_eq!(deploy_server(&db, Some(&bob)).as_deref(), Some("at"));
        // Only the checked way in is open to them.
        assert!(!server_usable(&db, Some(&bob), &file, "at"));

        let whole = integrations["integrations"]["mcp"]["servers"][0].clone();
        assert_eq!(seen(&ann), std::slice::from_ref(&whole));
        assert_eq!(servers_json_for(&db, None, &db.user()), [whole]);
        for user in [Some(ann.as_str()), None, Some("gone")] {
            assert_eq!(deploy_server(&db, user), None);
        }
        assert!(server_usable(&db, Some(&ann), &file, "at"));
        assert!(server_usable(&db, None, &db.user(), "at"));
        assert!(seen("gone").is_empty());
    }

    /// On a server with users, someone who isn't an admin uses and sees
    /// only the servers an admin shared, and their own; an admin, the
    /// desktop and a server with no users use the configured ones.
    #[test]
    fn a_user_who_isnt_an_admin_gets_shared_servers_and_their_own() {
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
        let (ann_db, bob_db) = (UserDb::open_in_memory(), UserDb::open_in_memory());
        let bobs = json!({ "id": "bobs", "enabled": true, "setupComplete": true,
                           "source": { "kind": "remote", "url": "https://mcp.example.test/" } });
        put_own_servers(&db, &bob_db, vec![bobs.clone()]).unwrap();
        // The desktop's file is the instance's: nobody there has their own.
        let desktop = db.user();
        assert!(put_own_servers(&db, &desktop, vec![bobs.clone()]).is_err());

        let ids = |user: Option<&str>, file: &UserDb| -> Vec<String> {
            read_mcp_servers_for(&db, user, file)
                .into_iter()
                .map(|s| s.id)
                .collect()
        };
        assert_eq!(ids(None, &desktop), ["mine", "ours"]);
        assert_eq!(ids(Some(&ann), &ann_db), ["mine", "ours"]);
        assert_eq!(ids(Some(&bob), &bob_db), ["ours", "bobs"]);
        // Someone the server doesn't know gets nothing unshared.
        assert_eq!(ids(Some("gone"), &ann_db), ["ours"]);
        assert!(is_own_server(&db, &bob_db, "bobs"));
        assert!(!is_own_server(&db, &ann_db, "bobs"));

        assert!(server_usable(&db, None, &desktop, "mine"));
        assert!(server_usable(&db, Some(&ann), &ann_db, "mine"));
        assert!(!server_usable(&db, Some(&bob), &bob_db, "mine"));
        assert!(server_usable(&db, Some(&bob), &bob_db, "ours"));
        assert!(server_usable(&db, Some(&bob), &bob_db, "bobs"));
        assert!(!server_usable(&db, Some(&bob), &bob_db, "nowhere"));
        // Nobody else's work reaches Bob's own.
        assert!(!server_usable(&db, Some("gone"), &ann_db, "bobs"));

        // A Code session's own pick of an unshared server offers nothing.
        let connected = [
            tool("mine", "t", true),
            tool("ours", "t", true),
            tool("bobs", "t", true),
        ];
        let pick = McpTurnScope::Code {
            servers: Some(vec!["mine".into(), "ours".into(), "bobs".into()]),
            read_only: false,
        };
        let on_all = |_: &str| vec!["t".to_string()];
        let offered = |user: Option<&str>, file: &UserDb| {
            let servers = read_mcp_servers_for(&db, user, file);
            names(allowed_tools(&servers, &pick, false, &connected, &on_all))
        };
        assert_eq!(
            offered(Some(&bob), &bob_db),
            ["mcp__bobs__t", "mcp__ours__t"]
        );
        assert_eq!(
            offered(Some(&ann), &ann_db),
            ["mcp__mine__t", "mcp__ours__t"]
        );

        // Bob's settings list the shared one and his own; Ann's, the
        // configured ones.
        let listed = |user: &str, file: &UserDb| {
            let mut snapshot = crate::settings::load_all_frontend(&db).unwrap();
            show_servers_in_snapshot(&db, Some(user), file, &mut snapshot);
            snapshot.sections["integrations"]["integrations"]["mcp"]["servers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(listed(&ann, &ann_db), ["mine", "ours"]);
        assert_eq!(listed(&bob, &bob_db), ["ours", "bobs"]);
        let mut section = json!({ OWN_SERVERS_KEY: [bobs], "memoryEnabled": true });
        show_servers_for(&db, Some(&bob), &bob_db, &mut section);
        assert!(section.get(OWN_SERVERS_KEY).is_none());
        assert_eq!(section["integrations"]["mcp"]["servers"][1]["id"], "bobs");
    }
}
