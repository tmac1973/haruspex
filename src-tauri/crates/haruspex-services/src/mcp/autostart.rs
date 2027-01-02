//! Starting the MCP servers the user turned on, with no window.

use super::core_bridge::SupervisorMcpBridge;
use super::install::spawn_config_for;
use super::process::McpSupervisor;
use super::server_config::{McpServerConfig, McpServerSource};
use crate::db::InstanceDb;
use crate::proxy::ProxyConfig;
use crate::sidecar_util::SidecarStatus;
use serde_json::Value;
use std::path::Path;

/// Auto-start startable MCP servers directly in Rust from SQLite
/// `SettingsSection::Integrations` (`integrations.mcp.servers`) so MCP tools
/// are available in tray/headless mode before any WebView window opens.
pub async fn start_enabled(
    db: &InstanceDb,
    servers_root: &Path,
    supervisor: &McpSupervisor,
    bridge: &SupervisorMcpBridge,
) {
    start_where(db, servers_root, supervisor, bridge, |_| true).await;
}

/// [`start_enabled`], for the servers `which` picks.
pub async fn start_where(
    db: &InstanceDb,
    servers_root: &Path,
    supervisor: &McpSupervisor,
    bridge: &SupervisorMcpBridge,
    which: impl Fn(&McpServerConfig) -> bool,
) {
    let saved = saved(db);
    let ca = saved.toolchest_ca();
    let proxy = saved.proxy;
    for config in saved.servers {
        // As the window starts them: enabled, with the setup finished.
        if !config.is_startable() || !which(&config) {
            continue;
        }
        let id = config.id.clone();
        let label = config.label.clone();
        // Skip if already running or connecting.
        if matches!(
            supervisor.status(&id).await,
            SidecarStatus::Ready | SidecarStatus::Starting
        ) {
            continue;
        }
        // A remote server connects; there is nothing to launch for one.
        if matches!(config.source, McpServerSource::Remote { .. }) {
            match super::remote::connect(supervisor, config, proxy.as_ref()).await {
                Ok(()) => {
                    if let Ok(tools) = supervisor.list_tools(&id).await {
                        bridge.set_server_tools(&id, Some(&label), &tools);
                    }
                }
                Err(e) => log::warn!("[mcp] headless connect failed for '{id}': {e}"),
            }
            continue;
        }
        match config.resolved().await {
            Ok(resolved) => {
                match spawn_config_for(servers_root, &resolved, proxy.as_ref(), ca.as_deref()) {
                    Ok(spawn) => match supervisor.start(spawn).await {
                        Ok(()) => {
                            if let Ok(tools) = supervisor.list_tools(&id).await {
                                bridge.set_server_tools(&id, Some(&label), &tools);
                            }
                        }
                        Err(e) => {
                            log::warn!("[mcp] headless auto-start failed for '{id}': {e}");
                        }
                    },
                    Err(e) => {
                        log::warn!("[mcp] headless spawn config skipped for '{id}': {e}");
                    }
                }
            }
            Err(e) => {
                log::warn!("[mcp] headless secret resolution skipped for '{id}': {e}");
            }
        }
    }
}

/// Settings → MCP servers as stored, with Settings → Network's proxy.
#[derive(Default)]
pub struct SavedServers {
    pub servers: Vec<McpServerConfig>,
    pub proxy: Option<ProxyConfig>,
}

impl SavedServers {
    /// The authority accepted for the connected App Toolchest.
    pub fn toolchest_ca(&self) -> Option<String> {
        self.servers
            .iter()
            .find_map(|s| s.own_ca())
            .map(str::to_string)
    }
}

/// The servers and proxy stored in SQLite (`integrations.mcp.servers`,
/// `proxy`). An entry that doesn't parse is left out.
pub fn saved(db: &InstanceDb) -> SavedServers {
    let Some(integrations) = haruspex_core::settings::get_section_value(
        db,
        haruspex_core::settings::SettingsSection::Integrations,
    )
    .ok()
    .flatten() else {
        return SavedServers::default();
    };
    let proxy = integrations
        .get("proxy")
        .and_then(|v| serde_json::from_value::<ProxyConfig>(v.clone()).ok());
    let servers = integrations
        .get("integrations")
        .and_then(|v| v.get("mcp"))
        .and_then(|v| v.get("servers"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|raw| serde_json::from_value::<McpServerConfig>(raw.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    SavedServers { servers, proxy }
}
