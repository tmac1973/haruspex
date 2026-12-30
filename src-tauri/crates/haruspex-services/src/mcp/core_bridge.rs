//! Bridges connected [`McpSupervisor`] servers into `haruspex_core::tools::ToolRegistry`.
//!
//! Core decides how a call runs (`haruspex_core::tools::mcp`); this keeps what
//! it needs to know about each server's tools and makes the round trips.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use async_trait::async_trait;
use haruspex_core::tools::mcp::{
    offered_description, McpInputRequest, McpRound, McpToolBridge, McpToolInfo, McpToolPolicy,
};
use haruspex_core::tools::ToolDefinition;
use serde_json::{Map, Value};

use super::catalog::{self, Catalog, CatalogEntry};
use super::manifest::InstallManifest;
use super::server_config::{McpServerConfig, McpServerSource};
use super::types::{McpCallOutcome, McpToolDescriptor};
use super::McpSupervisor;
use crate::db::InstanceDb;

/// One server's tools: as the model is offered them, and as core runs them.
struct ServerTools {
    offered: Vec<ToolDefinition>,
    by_name: HashMap<String, McpToolInfo>,
    /// Its catalog entry, once its settings said which.
    entry: OnceLock<Option<CatalogEntry>>,
}

impl ServerTools {
    fn read_only(&self) -> impl Iterator<Item = &str> {
        let tools = self.by_name.values().filter(|t| t.read_only);
        tools.map(|t| t.tool_name.as_str())
    }
}

/// Caches discovered MCP tools per server and routes `mcp__<server>__<tool>`
/// calls from `haruspex-core` turns directly to [`McpSupervisor`] (no `AppHandle` needed).
pub struct SupervisorMcpBridge {
    supervisor: McpSupervisor,
    servers: RwLock<BTreeMap<String, ServerTools>>,
    /// Where [`McpToolBridge::default_tools`] reads a server's source (the
    /// settings) and what is installed for it (the servers' folder).
    defaults_from: RwLock<Option<(InstanceDb, PathBuf)>>,
    /// Server users' own servers' sources ([`SupervisorMcpBridge::note_source`]).
    own_sources: RwLock<HashMap<String, McpServerSource>>,
}

impl SupervisorMcpBridge {
    pub fn new(supervisor: McpSupervisor) -> Arc<Self> {
        Arc::new(Self {
            supervisor,
            servers: RwLock::new(BTreeMap::new()),
            defaults_from: RwLock::new(None),
            own_sources: RwLock::new(HashMap::new()),
        })
    }

    /// Read servers' catalog `defaultTools` through `db`'s Settings → MCP
    /// servers and the installs under `servers_root`.
    pub fn set_defaults_source(&self, db: InstanceDb, servers_root: PathBuf) {
        if let Ok(mut guard) = self.defaults_from.write() {
            *guard = Some((db, servers_root));
        }
    }

    /// Record `server_id`'s tools. `label` is its name in Settings → MCP
    /// servers; without one the id stands in.
    pub fn set_server_tools(
        &self,
        server_id: &str,
        label: Option<&str>,
        descriptors: &[McpToolDescriptor],
    ) {
        let label = label
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .unwrap_or(server_id);
        let mut offered = Vec::new();
        let mut by_name = HashMap::new();
        for d in descriptors {
            let prefixed = format!("mcp__{server_id}__{}", d.name);
            let description = d.description.as_deref().or(d.title.as_deref());
            offered.push(ToolDefinition::function(
                prefixed.clone(),
                offered_description(description, &d.name, label),
                d.input_schema.clone(),
            ));
            by_name.insert(
                prefixed,
                McpToolInfo {
                    server_id: server_id.to_string(),
                    server_label: label.to_string(),
                    tool_name: d.name.clone(),
                    title: d.title.clone(),
                    description: d.description.clone(),
                    read_only: d
                        .annotations
                        .as_ref()
                        .and_then(|a| a.read_only_hint)
                        .unwrap_or(false),
                    input_schema: d.input_schema.clone(),
                    policy: McpToolPolicy::Usual,
                },
            );
        }
        if let Ok(mut guard) = self.servers.write() {
            let entry = OnceLock::new();
            guard.insert(
                server_id.to_string(),
                ServerTools {
                    offered,
                    by_name,
                    entry,
                },
            );
        }
    }

    pub fn clear_server(&self, server_id: &str) {
        if let Ok(mut guard) = self.servers.write() {
            guard.remove(server_id);
        }
    }

    /// Where `server_id` came from, and the folder its install is in.
    fn source(&self, server_id: &str) -> Option<(McpServerSource, PathBuf)> {
        let (db, root) = self.defaults_from.read().ok().and_then(|g| g.clone())?;
        let noted = || self.own_sources.read().ok()?.get(server_id).cloned();
        let config = server_config(&db, server_id).map(|c| c.source);
        Some((config.or_else(noted)?, root.join(server_id)))
    }

    /// Read `tools`' catalog entry. Kept once the server's source is known:
    /// a turn asks for every tool it is offered.
    fn with_entry<T>(
        &self,
        server_id: &str,
        tools: &ServerTools,
        read: impl FnOnce(&CatalogEntry) -> T,
    ) -> Option<T> {
        if tools.entry.get().is_none() {
            let (source, dir) = self.source(server_id)?;
            let _ = tools.entry.set(entry_for(&source, &dir, bundled_catalog()));
        }
        tools.entry.get()?.as_ref().map(read)
    }

    /// `tools` of `server_id` without the ones its catalog entry hides: what
    /// Settings lists.
    pub fn without_hidden(
        &self,
        server_id: &str,
        mut tools: Vec<McpToolDescriptor>,
    ) -> Vec<McpToolDescriptor> {
        let entry = self
            .source(server_id)
            .and_then(|(source, dir)| entry_for(&source, &dir, bundled_catalog()));
        if let Some(entry) = entry {
            tools.retain(|t| !entry.hidden_tools.contains(&t.name));
        }
        tools
    }

    /// Remember where `server_id` came from, for its catalog's default
    /// tools: a server user's own server, which the instance's settings
    /// don't hold.
    pub fn note_source(&self, server_id: &str, source: McpServerSource) {
        if let Ok(mut guard) = self.own_sources.write() {
            guard.insert(server_id.to_string(), source);
        }
    }
}

impl From<super::types::McpInputRequest> for McpInputRequest {
    fn from(r: super::types::McpInputRequest) -> Self {
        Self {
            key: r.key,
            payload: r.payload,
            field_order: r.field_order,
        }
    }
}

/// `server_id`'s configuration in Settings → MCP servers.
fn server_config(db: &InstanceDb, server_id: &str) -> Option<McpServerConfig> {
    let section = haruspex_core::settings::get_section_value(
        db,
        haruspex_core::settings::SettingsSection::Integrations,
    )
    .ok()
    .flatten()?;
    section
        .pointer("/integrations/mcp/servers")?
        .as_array()?
        .iter()
        .filter(|s| s.get("id").and_then(Value::as_str) == Some(server_id))
        .find_map(|s| serde_json::from_value(s.clone()).ok())
}

/// The server of `mcp__<server>__<tool>`.
fn server_of(prefixed_name: &str) -> Option<&str> {
    Some(prefixed_name.strip_prefix("mcp__")?.split_once("__")?.0)
}

/// The bundled catalog, parsed once.
fn bundled_catalog() -> Option<&'static Catalog> {
    static CATALOG: OnceLock<Option<Catalog>> = OnceLock::new();
    CATALOG.get_or_init(|| catalog::load().ok()).as_ref()
}

/// The catalog entry of a server from `source`, installed in `dir`: its
/// install's own copy, else the catalog's, as the window resolves them
/// (`installedDefaultTools`). None for a server added by hand.
fn entry_for(
    source: &McpServerSource,
    dir: &Path,
    catalog: Option<&Catalog>,
) -> Option<CatalogEntry> {
    let from_catalog = |entry_id: &str| catalog.and_then(|c| c.entry(entry_id)).cloned();
    match source {
        McpServerSource::Catalog { entry_id } => match InstallManifest::read(dir) {
            Ok(Some(manifest)) => Some(manifest.entry),
            _ => from_catalog(entry_id),
        },
        McpServerSource::Remote {
            entry_id: Some(entry_id),
            ..
        } => from_catalog(entry_id),
        _ => None,
    }
}

#[async_trait]
impl McpToolBridge for SupervisorMcpBridge {
    fn default_tools(&self, server_id: &str) -> Vec<String> {
        let entry = self
            .source(server_id)
            .and_then(|(source, dir)| entry_for(&source, &dir, bundled_catalog()));
        let Some(entry) = entry else {
            return Vec::new();
        };
        let mut on = entry.default_tools;
        if entry.read_only_tools_on {
            if let Some(server) = self
                .servers
                .read()
                .ok()
                .as_ref()
                .and_then(|g| g.get(server_id))
            {
                on.extend(server.read_only().map(str::to_string));
            }
        }
        on
    }

    fn runs_in_core(&self, prefixed_name: &str) -> bool {
        let Some(server_id) = server_of(prefixed_name) else {
            return false;
        };
        self.servers.read().is_ok_and(|servers| {
            servers.get(server_id).is_some_and(|s| {
                self.with_entry(server_id, s, CatalogEntry::has_tool_rules) == Some(true)
            })
        })
    }

    fn list_tools_sync(&self) -> Vec<ToolDefinition> {
        let Ok(servers) = self.servers.read() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (id, server) in servers.iter() {
            let hidden = self
                .with_entry(id, server, |e| e.hidden_tools.clone())
                .unwrap_or_default();
            out.extend(
                server
                    .offered
                    .iter()
                    .filter(|d| {
                        let tool = server.by_name.get(&d.function.name);
                        !tool.is_some_and(|t| hidden.contains(&t.tool_name))
                    })
                    .cloned(),
            );
        }
        out
    }

    fn tool_info(&self, prefixed_name: &str) -> Option<McpToolInfo> {
        let server_id = server_of(prefixed_name)?;
        let servers = self.servers.read().ok()?;
        let server = servers.get(server_id)?;
        let mut info = server.by_name.get(prefixed_name)?.clone();
        let has = |list: &[String]| list.contains(&info.tool_name);
        let rule = self.with_entry(server_id, server, |e| {
            if has(&e.hidden_tools) {
                None
            } else if has(&e.always_ask_tools) {
                Some(McpToolPolicy::AlwaysAsk)
            } else if has(&e.project_tools) {
                Some(McpToolPolicy::Project)
            } else {
                Some(McpToolPolicy::Usual)
            }
        });
        // A hidden tool isn't there, whoever names it.
        info.policy = rule.unwrap_or(Some(McpToolPolicy::Usual))?;
        Some(info)
    }

    async fn call_round(
        &self,
        server_id: &str,
        tool_name: &str,
        args: Value,
        input_responses: Option<Map<String, Value>>,
        request_state: Option<String>,
        can_ask: bool,
    ) -> Result<McpRound, String> {
        let outcome = self
            .supervisor
            .call_tool(
                server_id,
                tool_name,
                args.as_object().cloned(),
                input_responses.map(|m| m.into_iter().collect()),
                request_state,
                can_ask,
            )
            .await?;
        Ok(match outcome {
            McpCallOutcome::Complete {
                content,
                structured_content,
                is_error,
            } => McpRound::Complete {
                content,
                structured: structured_content,
                is_error,
            },
            McpCallOutcome::InputRequired {
                requests,
                request_state,
            } => McpRound::InputRequired {
                requests: requests.into_iter().map(Into::into).collect(),
                request_state,
            },
        })
    }

    async fn server_folder(&self, server_id: &str) -> Option<std::path::PathBuf> {
        self.supervisor.folder(server_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_tools_for(
        source: &McpServerSource,
        dir: &Path,
        catalog: Option<&Catalog>,
    ) -> Vec<String> {
        entry_for(source, dir, catalog)
            .map(|e| e.default_tools)
            .unwrap_or_default()
    }

    fn catalog_source(entry_id: &str) -> McpServerSource {
        McpServerSource::Catalog {
            entry_id: entry_id.into(),
        }
    }

    #[test]
    fn an_install_without_a_manifest_takes_the_catalogs_defaults() {
        let catalog = catalog::load().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let expected = catalog.entry("github").unwrap().default_tools.clone();
        assert!(!expected.is_empty());
        let got = default_tools_for(&catalog_source("github"), dir.path(), Some(&catalog));
        assert_eq!(got, expected);
    }

    #[test]
    fn an_installs_own_manifest_wins_over_the_catalog() {
        let catalog = catalog::load().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut entry = catalog.entry("github").unwrap().clone();
        entry.default_tools = vec!["only_this".into()];
        InstallManifest::for_install(dir.path(), &entry)
            .unwrap()
            .write(dir.path())
            .unwrap();
        let got = default_tools_for(&catalog_source("github"), dir.path(), Some(&catalog));
        assert_eq!(got, ["only_this"]);
    }

    #[test]
    fn a_remote_server_reads_its_entry_and_a_hand_added_one_has_none() {
        let catalog = catalog::load().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let notion = McpServerSource::Remote {
            url: "https://example.invalid/mcp".into(),
            entry_id: Some("notion".into()),
            ca_pem: None,
            toolchest_id: None,
        };
        assert_eq!(
            default_tools_for(&notion, dir.path(), Some(&catalog)),
            catalog.entry("notion").unwrap().default_tools
        );
        let by_url = McpServerSource::Remote {
            url: "https://example.invalid/mcp".into(),
            entry_id: None,
            ca_pem: None,
            toolchest_id: None,
        };
        assert!(default_tools_for(&by_url, dir.path(), Some(&catalog)).is_empty());
        let custom = McpServerSource::Custom {
            program: "x".into(),
            args: Vec::new(),
        };
        assert!(default_tools_for(&custom, dir.path(), Some(&catalog)).is_empty());
    }
}
