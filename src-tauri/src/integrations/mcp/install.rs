//! Installing a catalog server: the work is `haruspex_services::mcp::install`.
//! This file finds the app's folders for it and reports its progress to the
//! window.

pub use haruspex_services::mcp::install::*;

use super::process::SpawnConfig;
use super::server_config::McpServerConfig;
use crate::db::InstanceDb;
use crate::proxy::ProxyConfig;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

/// `<app_data>/mcp/servers/`.
pub fn servers_root(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(crate::app_paths::data_dir(app)?.join("mcp").join("servers"))
}

pub fn server_dir(app: &AppHandle, server_id: &str) -> Result<PathBuf, String> {
    Ok(servers_root(app)?.join(server_id))
}

/// The app's folders for an install, with progress sent to the window as
/// [`INSTALL_PROGRESS_EVENT`].
pub fn install_env(app: &AppHandle) -> Result<InstallEnv, String> {
    let emitter = app.clone();
    Ok(InstallEnv {
        servers_root: servers_root(app)?,
        npm: crate::runtimes::npm_places(app),
        progress: Arc::new(move |progress| {
            let _ = emitter.emit(INSTALL_PROGRESS_EVENT, progress);
        }),
    })
}

/// [`haruspex_services::mcp::install::spawn_config_for`] in the app's folder.
pub fn spawn_config_for(
    app: &AppHandle,
    config: &McpServerConfig,
    proxy: Option<&ProxyConfig>,
) -> Result<SpawnConfig, String> {
    let saved = haruspex_services::mcp::autostart::saved(&app.state::<InstanceDb>());
    let ca = saved.toolchest_ca();
    haruspex_services::mcp::install::spawn_config_for(
        &servers_root(app)?,
        config,
        proxy,
        ca.as_deref(),
    )
}

/// [`haruspex_services::mcp::install::setup_command_config`] in the app's folder.
pub fn setup_command_config(
    app: &AppHandle,
    config: &McpServerConfig,
    args: Vec<String>,
    proxy: Option<&ProxyConfig>,
) -> Result<SpawnConfig, String> {
    haruspex_services::mcp::install::setup_command_config(&servers_root(app)?, config, args, proxy)
}
