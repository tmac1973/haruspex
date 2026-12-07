//! Tauri commands for the MCP client.
//!
//! Thin by design: every one of these resolves managed state and forwards to
//! [`McpSupervisor`]. The supervisor takes no `AppHandle`, so the logic behind
//! these commands is testable without a running Tauri app — this file is the
//! only place the two worlds meet.

use haruspex_core::tools::mcp::saved;
use serde_json::Value;
use std::collections::BTreeMap;
use tauri::State;

use super::catalog::{self, CatalogEntry, CompanionProbe};
use super::companion::{self, CompanionStatus};
use super::http;
use super::install::{self, McpInstaller};
use super::manifest::{self, InstallManifest, McpUpdateStatus};
use super::oauth;
use super::process::{McpSupervisor, SpawnConfig};
use super::server_config::McpServerConfig;
use super::server_config::McpServerSource;
use super::types::{McpCallOutcome, McpConnectionInfo, McpToolDescriptor};
use super::update;
use crate::proxy::ProxyConfig;
use crate::sidecar_util::SidecarStatus;
use tauri::{AppHandle, Emitter};

/// Carries the id of a server whose toolset changed under it.
pub const TOOLS_CHANGED_EVENT: &str = "mcp-tools-changed";

/// Bridge the supervisor's tool-change notifications to the frontend.
///
/// Returns the sender to hand to [`McpSupervisor::on_tools_changed`]. The
/// draining task lives as long as the app; it ends when the supervisor and
/// every session holding a clone of the sender are dropped.
///
/// Only the id crosses. Re-listing on this side would race the frontend's own
/// registry — which is the thing that actually decides what the model sees —
/// so the frontend asks for the new list when it is ready to install it.
pub fn spawn_tools_changed_bridge(app: AppHandle) -> tokio::sync::mpsc::UnboundedSender<String> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    tauri::async_runtime::spawn(async move {
        while let Some(id) = rx.recv().await {
            log::info!("mcp: server {id} says its tool list changed");
            let _ = app.emit(TOOLS_CHANGED_EVENT, id);
        }
    });
    tx
}

/// Auto-start startable MCP servers directly in Rust from SQLite
/// `SettingsSection::Integrations` (`integrations.mcp.servers`) so MCP tools
/// are available in tray/headless mode before any WebView window opens.
pub async fn auto_start_enabled_servers(
    app: AppHandle,
    db: crate::db::Database,
    supervisor: McpSupervisor,
    bridge: std::sync::Arc<super::core_bridge::SupervisorMcpBridge>,
) {
    let Some(integrations) = haruspex_core::settings::get_section_value(
        &db,
        haruspex_core::settings::SettingsSection::Integrations,
    )
    .ok()
    .flatten() else {
        return;
    };
    let proxy = integrations
        .get("proxy")
        .and_then(|v| serde_json::from_value::<ProxyConfig>(v.clone()).ok());
    let Some(servers_val) = integrations
        .get("integrations")
        .and_then(|v| v.get("mcp"))
        .and_then(|v| v.get("servers"))
        .and_then(Value::as_array)
    else {
        return;
    };

    for raw in servers_val {
        let Ok(config) = serde_json::from_value::<McpServerConfig>(raw.clone()) else {
            continue;
        };
        // As the window starts them: enabled, with the setup finished.
        if !config.is_startable() {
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
        match config.resolved().await {
            Ok(resolved) => match install::spawn_config_for(&app, &resolved, proxy.as_ref()) {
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
            },
            Err(e) => {
                log::warn!("[mcp] headless secret resolution skipped for '{id}': {e}");
            }
        }
    }
}

/// Build a configured server's spawn configuration, stored secrets included,
/// and start it. Resolves once it is `Ready` or has failed; a slow legacy
/// handshake can take a few seconds.
///
/// One command rather than "get the spawn config, then start it": the
/// configuration carries the resolved secrets in its environment, and handing
/// it to the webview and back put every one of them across IPC twice.
#[tauri::command]
pub async fn mcp_start_server(
    app: AppHandle,
    supervisor: State<'_, McpSupervisor>,
    config: McpServerConfig,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    let config = config.resolved().await?;
    let spawn = install::spawn_config_for(&app, &config, proxy.as_ref())?;
    supervisor.start(spawn).await
}

#[tauri::command]
pub async fn mcp_stop_server(
    supervisor: State<'_, McpSupervisor>,
    bridge: State<'_, std::sync::Arc<super::core_bridge::SupervisorMcpBridge>>,
    id: String,
) -> Result<(), String> {
    bridge.clear_server(&id);
    supervisor.stop(&id).await
}

#[tauri::command]
pub async fn mcp_server_status(
    supervisor: State<'_, McpSupervisor>,
    id: String,
) -> Result<SidecarStatus, String> {
    Ok(supervisor.status(&id).await)
}

/// The negotiated era and version, or `None` if the server is not connected.
/// The settings row shows this: when a server misbehaves, "which protocol is it
/// actually speaking" is the first question.
#[tauri::command]
pub async fn mcp_connection_info(
    supervisor: State<'_, McpSupervisor>,
    id: String,
) -> Result<Option<McpConnectionInfo>, String> {
    Ok(supervisor.connection(&id).await)
}

#[tauri::command]
pub async fn mcp_list_tools(
    supervisor: State<'_, McpSupervisor>,
    bridge: State<'_, std::sync::Arc<super::core_bridge::SupervisorMcpBridge>>,
    id: String,
    label: Option<String>,
) -> Result<Vec<McpToolDescriptor>, String> {
    let tools = supervisor.list_tools(&id).await?;
    // The server's name, for a core turn's approval prompt and its tools'
    // descriptions.
    bridge.set_server_tools(&id, label.as_deref(), &tools);
    Ok(tools)
}

/// One `tools/call` round trip.
///
/// May answer with [`McpCallOutcome::InputRequired`] rather than a result: a
/// modern server can ask a question mid-call. Answer it and call again with the
/// same `name` and `arguments` plus `input_responses` and the `request_state`
/// handed back. The round-trip cap belongs to the caller driving that loop.
#[tauri::command]
pub async fn mcp_call_tool(
    supervisor: State<'_, McpSupervisor>,
    id: String,
    name: String,
    arguments: Option<serde_json::Map<String, Value>>,
    input_responses: Option<BTreeMap<String, Value>>,
    request_state: Option<String>,
) -> Result<McpCallOutcome, String> {
    supervisor
        .call_tool(&id, &name, arguments, input_responses, request_state)
        .await
}

/// Make a fresh folder inside server `id`'s own for a file a Playwright tool
/// saves by name, and answer the name to send in place of the model's;
/// `None` when the server has no folder here (a remote one). See
/// `haruspex_core::tools::mcp::saved`.
#[tauri::command]
pub async fn mcp_saved_file_stage(
    supervisor: State<'_, McpSupervisor>,
    id: String,
    filename: String,
) -> Result<Option<String>, String> {
    let Some(folder) = supervisor.folder(&id).await else {
        return Ok(None);
    };
    saved::stage(&folder, &filename).map(Some)
}

/// Move a staged file into `workdir` at `rel_path`, as the other fs writes
/// do: inside the folder, and an existing file replaced only with
/// `overwrite`. Read here, so a large file never crosses the bridge.
#[tauri::command]
pub async fn mcp_saved_file_save(
    supervisor: State<'_, McpSupervisor>,
    id: String,
    staged: String,
    workdir: String,
    rel_path: String,
    overwrite: Option<bool>,
) -> Result<(), String> {
    let folder = supervisor
        .folder(&id)
        .await
        .ok_or_else(|| "the server has stopped.".to_string())?;
    let result = save_staged(&folder, &staged, &workdir, &rel_path, overwrite).await;
    saved::discard(&folder, &staged);
    result
}

async fn save_staged(
    folder: &std::path::Path,
    staged: &str,
    workdir: &str,
    rel_path: &str,
    overwrite: Option<bool>,
) -> Result<(), String> {
    use crate::fs_tools::path::{
        refuse_if_exists, resolve_in_workdir, workdir_path_for_write, write_bytes_to_workdir,
    };
    let source = saved::staged_path(folder, staged)?;
    let workdir = workdir_path_for_write(workdir)?;
    let resolved = resolve_in_workdir(&workdir, rel_path)?;
    refuse_if_exists(&resolved, overwrite, rel_path)?;
    let bytes = tokio::fs::read(&source)
        .await
        .map_err(|_| "the server saved no file.".to_string())?;
    write_bytes_to_workdir(&resolved, &bytes).await
}

/// Copy each file a result links in server `id`'s own output folder (one
/// Playwright named itself) into `.haruspex/playwright/` in `workdir`, and
/// answer the text with the links pointing there. See
/// `haruspex_core::tools::mcp::saved::bring_outputs`.
#[tauri::command]
pub async fn mcp_outputs_bring(
    supervisor: State<'_, McpSupervisor>,
    id: String,
    text: String,
    workdir: String,
) -> Result<String, String> {
    let Some(folder) = supervisor.folder(&id).await else {
        return Ok(text);
    };
    let workdir = crate::fs_tools::path::workdir_path_for_write(&workdir)?;
    tokio::task::spawn_blocking(move || saved::bring_outputs(&text, &folder, &workdir))
        .await
        .map_err(|e| e.to_string())
}

/// Remove a staged file that will not be saved.
#[tauri::command]
pub async fn mcp_saved_file_discard(
    supervisor: State<'_, McpSupervisor>,
    id: String,
    staged: String,
) -> Result<(), String> {
    if let Some(folder) = supervisor.folder(&id).await {
        saved::discard(&folder, &staged);
    }
    Ok(())
}

#[tauri::command]
pub async fn mcp_server_logs(
    supervisor: State<'_, McpSupervisor>,
    id: String,
) -> Result<Vec<String>, String> {
    Ok(supervisor.logs(&id).await)
}

#[tauri::command]
pub async fn mcp_clear_server_logs(
    supervisor: State<'_, McpSupervisor>,
    id: String,
) -> Result<(), String> {
    supervisor.clear_logs(&id).await;
    Ok(())
}

/// The bundled catalog, for the browser in Settings.
///
/// Parsed on every call rather than cached: it is a small compiled-in string,
/// and a cache would be one more thing to invalidate for no measurable gain.
#[tauri::command]
pub async fn mcp_catalog() -> Result<Vec<CatalogEntry>, String> {
    Ok(catalog::load()?.entries)
}

/// Install a catalog entry for a configured server, streaming progress on
/// `mcp-install-progress`.
#[tauri::command]
pub async fn mcp_install_server(
    app: AppHandle,
    installer: State<'_, McpInstaller>,
    entry_id: String,
    server_id: String,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    let catalog = catalog::load()?;
    let entry = catalog
        .entry(&entry_id)
        .ok_or_else(|| format!("no catalog entry named '{entry_id}'"))?;
    installer
        .install(&app, entry, &server_id, proxy.as_ref())
        .await?;
    Ok(())
}

/// What is installed for each catalog server, by server id.
///
/// Servers whose directory is missing, and custom and remote servers, are left
/// out: there is no install to describe. An install that predates manifests
/// gets one here, from what is on disk.
#[tauri::command]
pub async fn mcp_installed_manifests(
    app: AppHandle,
    servers: Vec<McpServerConfig>,
) -> Result<BTreeMap<String, InstallManifest>, String> {
    let catalog = catalog::load()?;
    let mut out = BTreeMap::new();
    for server in servers {
        let McpServerSource::Catalog { entry_id } = &server.source else {
            continue;
        };
        let dir = install::server_dir(&app, &server.id)?;
        if !dir.is_dir() {
            continue;
        }
        match manifest::load_or_backfill(&dir, entry_id, catalog.entry(entry_id)) {
            Ok(m) => {
                out.insert(server.id, m);
            }
            Err(e) => log::warn!("mcp: no install manifest for {}: {e}", server.id),
        }
    }
    Ok(out)
}

/// For each catalog server, whether a newer pin is available and whether the
/// installed version is blocked.
///
/// Left out: custom and remote servers, servers whose directory is missing,
/// and servers whose entry has left the catalog — there is nothing to update
/// any of them to.
#[tauri::command]
pub async fn mcp_update_status(
    app: AppHandle,
    servers: Vec<McpServerConfig>,
) -> Result<Vec<McpUpdateStatus>, String> {
    let catalog = catalog::load()?;
    let mut out = Vec::new();
    for server in servers {
        let McpServerSource::Catalog { entry_id } = &server.source else {
            continue;
        };
        let dir = install::server_dir(&app, &server.id)?;
        if !dir.is_dir() {
            continue;
        }
        let current = catalog.entry(entry_id);
        match manifest::load_or_backfill(&dir, entry_id, current) {
            Ok(m) => out.extend(manifest::update_status(&server.id, &m, current)),
            Err(e) => log::warn!("mcp: no update status for {}: {e}", server.id),
        }
    }
    Ok(out)
}

/// Install a catalog server's current pin beside its installed version. The
/// server keeps running; [`mcp_update_swap`] puts the new version in place.
/// Progress streams on `mcp-install-progress`, as for an install.
#[tauri::command]
pub async fn mcp_update_stage(
    app: AppHandle,
    installer: State<'_, McpInstaller>,
    entry_id: String,
    server_id: String,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    let catalog = catalog::load()?;
    let entry = catalog
        .entry(&entry_id)
        .ok_or_else(|| format!("no catalog entry named '{entry_id}'"))?;
    installer
        .stage_update(&app, entry, &server_id, proxy.as_ref())
        .await
}

/// Put a staged update in place, carrying the user's files across. The caller
/// has stopped the server; the old version waits until
/// [`mcp_update_commit`] or [`mcp_update_rollback`].
#[tauri::command]
pub async fn mcp_update_swap(
    app: AppHandle,
    entry_id: String,
    server_id: String,
) -> Result<(), String> {
    let dir = install::server_dir(&app, &server_id)?;
    let catalog = catalog::load()?;
    let installed = manifest::load_or_backfill(&dir, &entry_id, catalog.entry(&entry_id))?;
    update::swap(&dir, &installed.package_files)
}

/// Keep the new version.
#[tauri::command]
pub async fn mcp_update_commit(app: AppHandle, server_id: String) -> Result<(), String> {
    update::commit(&install::server_dir(&app, &server_id)?)
}

/// Put the old version back, from wherever the update stopped, and drop the
/// staged install.
#[tauri::command]
pub async fn mcp_update_rollback(app: AppHandle, server_id: String) -> Result<(), String> {
    update::rollback(&install::server_dir(&app, &server_id)?).map(|_| ())
}

/// Undo updates a previous run left half done. Called at launch, before any
/// server starts. Returns the ids whose old version was restored.
#[tauri::command]
pub async fn mcp_update_recover(app: AppHandle) -> Result<Vec<String>, String> {
    Ok(update::recover(&install::servers_root(&app)?))
}

/// Tool calls under way to a server. An update checks this after withdrawing
/// the server's tools and before stopping it.
#[tauri::command]
pub async fn mcp_calls_in_flight(
    supervisor: State<'_, McpSupervisor>,
    server_id: String,
) -> Result<u32, String> {
    Ok(supervisor.calls_in_flight(&server_id))
}

/// Which of these paths are directories that exist — for an update to drop
/// the addon projects that have gone before listing the rest.
#[tauri::command]
pub async fn mcp_existing_dirs(paths: Vec<String>) -> Result<Vec<String>, String> {
    Ok(paths
        .into_iter()
        .filter(|p| std::path::Path::new(p).is_dir())
        .collect())
}

/// Stop an install in flight. The staging directory goes with it, so a retry
/// starts clean.
#[tauri::command]
pub async fn mcp_cancel_install(installer: State<'_, McpInstaller>) -> Result<(), String> {
    installer.cancel().await;
    Ok(())
}

/// Remove a server's directory. Idempotent: the caller drops the settings entry
/// separately, and either order has to work.
#[tauri::command]
pub async fn mcp_uninstall_server(app: AppHandle, server_id: String) -> Result<(), String> {
    install::uninstall(&app, &server_id).await
}

/// Where a server's files live, for the file step of guided setup and for a
/// "show me the folder" affordance.
#[tauri::command]
pub async fn mcp_server_dir(app: AppHandle, server_id: String) -> Result<String, String> {
    Ok(install::server_dir(&app, &server_id)?
        .to_string_lossy()
        .to_string())
}

/// Copy a file the user picked in the setup wizard into the server's directory.
#[tauri::command]
pub async fn mcp_place_setup_file(
    app: AppHandle,
    server_id: String,
    source_path: String,
    filename: String,
) -> Result<(), String> {
    install::place_setup_file(
        &app,
        &server_id,
        std::path::Path::new(&source_path),
        &filename,
    )
    .await
}

/// Install a companion application's addon into a project directory the user
/// picked, for a guided-setup `addon` step.
///
/// Takes the step's position rather than its contents: the archive URL and its
/// checksum then come from the bundled catalog on this side of the IPC
/// boundary, so the frontend cannot be talked into fetching something else.
#[tauri::command]
pub async fn mcp_install_addon(
    app: AppHandle,
    installer: State<'_, McpInstaller>,
    entry_id: String,
    step_index: usize,
    target_dir: String,
    proxy: Option<ProxyConfig>,
) -> Result<String, String> {
    let catalog = catalog::load()?;
    let spec = addon_step(&catalog, &entry_id, step_index)?;
    let installed = installer
        .install_addon(
            &app,
            &spec,
            std::path::Path::new(&target_dir),
            proxy.as_ref(),
        )
        .await?;
    Ok(installed.to_string_lossy().to_string())
}

/// Run a guided-setup `command` step and return everything it printed.
///
/// Runs to completion rather than streaming: these are one-shot auth flows that
/// hand off to a browser and then finish, and the output only matters
/// afterwards — when it says whether the sign-in worked. Both streams come
/// back, because the useful line is as often on stderr as on stdout and the
/// user should not have to know which.
#[tauri::command]
pub async fn mcp_run_setup_command(
    app: AppHandle,
    config: McpServerConfig,
    args: Vec<String>,
    proxy: Option<ProxyConfig>,
) -> Result<String, String> {
    // A setup command is usually a sign-in that talks to the service, so it
    // needs the proxy as much as the server does.
    let config = config.resolved().await?;
    let spawn = install::setup_command_config(&app, &config, args, proxy.as_ref())?;
    run_setup(&spawn).await
}

/// Look up a catalog entry's addon step by position.
fn addon_step<'a>(
    catalog: &'a catalog::Catalog,
    entry_id: &str,
    step_index: usize,
) -> Result<install::AddonSpec<'a>, String> {
    let entry = catalog
        .entry(entry_id)
        .ok_or_else(|| format!("no catalog entry named '{entry_id}'"))?;
    let Some(catalog::SetupStep::Addon {
        label,
        url,
        sha256,
        marker,
        install_path,
        ..
    }) = entry.setup.get(step_index)
    else {
        return Err(format!(
            "step {step_index} of {entry_id} is not an addon step"
        ));
    };
    Ok(install::AddonSpec {
        label,
        url,
        sha256,
        marker,
        install_path,
    })
}

/// Run a setup command to completion in exactly the environment `spawn`
/// gives it, and fold both output streams into the answer.
async fn run_setup(spawn: &SpawnConfig) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(&spawn.program);
    cmd.args(&spawn.args);
    crate::shell::platform::apply_no_window(cmd.as_std_mut());
    cmd.env_clear();
    for (key, value) in &spawn.env {
        cmd.env(key, value);
    }
    if let Some(cwd) = &spawn.cwd {
        cmd.current_dir(cwd);
    }
    let output = cmd
        .output()
        .await
        .map_err(|e| format!("could not run {}: {e}", spawn.program.display()))?;

    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    let mut secrets = super::process::secret_values(&spawn.env);
    secrets.extend(crate::secrets::known_values());
    let text = crate::text_util::redact_secrets(&text, &secrets);
    if output.status.success() {
        Ok(text)
    } else if text.trim().is_empty() {
        Err(format!("the command exited with {}", output.status))
    } else {
        Err(text)
    }
}

/// Probe a server's companion application and record the answer.
///
/// Called on start, from the row's "Check again" control, on a slow poll while
/// the settings panel is open, and after a failed tool call — a failed call is
/// the strongest signal the companion dropped, and re-probing there turns the
/// model's error into a specific one.
///
/// A server with no companion answers `Unknown`, which the UI reads as "nothing
/// to say" rather than as a problem.
#[tauri::command]
pub async fn mcp_probe_companion(
    supervisor: State<'_, McpSupervisor>,
    id: String,
    entry_id: Option<String>,
) -> Result<CompanionStatus, String> {
    let Some(entry_id) = entry_id else {
        return Ok(CompanionStatus::Unknown);
    };
    let catalog = catalog::load()?;
    let Some(companion) = catalog.entry(&entry_id).and_then(|e| e.companion.clone()) else {
        return Ok(CompanionStatus::Unknown);
    };

    let status = match &companion.probe {
        CompanionProbe::Tcp { host, port } => {
            if companion::probe_tcp(host, *port).await {
                CompanionStatus::Connected
            } else {
                CompanionStatus::Disconnected {
                    hint: companion.hint.clone(),
                }
            }
        }
        CompanionProbe::Tool {
            tool,
            disconnected_error,
        } => {
            // The safety rule, enforced against what this server actually
            // published rather than against the catalog's word for it: a probe
            // runs unprompted, so it must never reach a tool the approval gate
            // would have asked about.
            let tools = supervisor.list_tools(&id).await?;
            let annotations: Vec<(String, Option<bool>)> = tools
                .iter()
                .map(|t| {
                    (
                        t.name.clone(),
                        t.annotations.as_ref().and_then(|a| a.read_only_hint),
                    )
                })
                .collect();
            let entry = catalog
                .entry(&entry_id)
                .ok_or_else(|| format!("no catalog entry named '{entry_id}'"))?;
            catalog::validate_probe_tool(entry, &annotations)?;

            let called = supervisor
                .call_tool(&id, tool, None, None, None)
                .await
                .map(|_| ());
            companion::classify_tool_probe(called, disconnected_error, &companion.hint)
        }
    };

    supervisor.set_companion(&id, status.clone()).await;
    Ok(status)
}

/// The last recorded companion state, without probing again.
#[tauri::command]
pub async fn mcp_companion_status(
    supervisor: State<'_, McpSupervisor>,
    id: String,
) -> Result<CompanionStatus, String> {
    Ok(supervisor.companion(&id).await)
}

/// Connect to a server reached over the network.
///
/// Separate from `mcp_start_server` rather than folded into it: a remote server
/// has no spawn configuration at all — no program, no arguments, no environment
/// — and threading an empty one through the stdio path would mean every caller
/// carrying a shape that means nothing for half its cases.
#[tauri::command]
pub async fn mcp_connect_remote_server(
    supervisor: State<'_, McpSupervisor>,
    config: McpServerConfig,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    if !config.is_startable() {
        return Err(format!("{} is turned off", config.label));
    }
    let config = config.resolved().await?;
    let url = config
        .remote_url()
        .ok_or_else(|| format!("{} is not a remote server", config.label))?;
    let proxy = proxy.as_ref();
    let signed_in = config.signed_in();
    let manager = if signed_in {
        Some(
            oauth::signed_in_manager(url, &config.id, &config.label, proxy, config.proxy_use)
                .await?,
        )
    } else {
        None
    };
    let http = http::HttpConfig::bearer(url, config.remote_token());
    let result = supervisor
        .connect_remote(&config.id, &http, manager, proxy, config.proxy_use)
        .await;
    // A pasted token is the user's choice of credential; a server that
    // refuses one is reported as it is, not turned into a sign-in.
    let may_sign_in = signed_in || http.auth_header.is_none();
    if result.is_err()
        && may_sign_in
        && oauth::needs_sign_in(
            url,
            signed_in.then_some(config.id.as_str()),
            proxy,
            config.proxy_use,
        )
        .await
    {
        return Err(oauth::sign_in_required(&config.label));
    }
    result
}

/// Sign in to a remote server in the browser and keep its tokens.
///
/// Returns once the browser came back and the tokens are saved; the frontend
/// then lists the key (`mcpSecrets.ts`) and connects. A second call for the
/// same server ends the first.
#[tauri::command]
pub async fn mcp_remote_sign_in(
    config: McpServerConfig,
    proxy: Option<ProxyConfig>,
) -> Result<(), String> {
    let url = config
        .remote_url()
        .ok_or_else(|| format!("{} is not a remote server", config.label))?;
    oauth::sign_in(
        &config.id,
        url,
        &config.label,
        proxy.as_ref(),
        config.proxy_use,
    )
    .await
}

/// Stop a sign-in that is waiting for the browser.
#[tauri::command]
pub fn mcp_remote_sign_in_cancel(id: String) {
    oauth::cancel(&id);
}

/// End a remote server's sign-in: revoke it at the service when the service
/// allows that, and forget it here either way. Returns whether the service
/// revoked it, so the row can say when the user has to remove Haruspex in
/// the service's own settings.
#[tauri::command]
pub async fn mcp_remote_sign_out(
    config: McpServerConfig,
    proxy: Option<ProxyConfig>,
) -> Result<bool, String> {
    let url = config
        .remote_url()
        .ok_or_else(|| format!("{} is not a remote server", config.label))?;
    oauth::sign_out(&config.id, url, proxy.as_ref(), config.proxy_use).await
}

/// The app a user registered with a service themselves, as the row shows
/// it. The secret never comes back to the webview, only whether there is one.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct OwnApp {
    pub client_id: String,
    pub has_secret: bool,
    pub port: u16,
}

/// The user's own app for a remote server, if they entered one.
#[tauri::command]
pub async fn mcp_remote_own_app(id: String) -> Result<Option<OwnApp>, String> {
    Ok(oauth::load_client(&id).await?.and_then(|c| {
        (c.source == oauth::ClientSource::User).then(|| OwnApp {
            client_id: c.client_id,
            has_secret: c.client_secret.is_some(),
            port: c.port.unwrap_or_default(),
        })
    }))
}

/// Sign in to a remote server with an app the user registered with the
/// service: for one that lets no app register itself (Asana, HubSpot, Box).
/// A blank secret keeps the one already saved, as the other secret fields do.
#[tauri::command]
pub async fn mcp_remote_set_own_app(
    id: String,
    client_id: String,
    client_secret: Option<String>,
    port: u16,
) -> Result<(), String> {
    let kept = oauth::load_client(&id).await?;
    let client = oauth::own_app(kept, &client_id, client_secret.as_deref(), port)?;
    oauth::save_client(&id, &client).await
}

/// Stop using the user's own app; the next sign-in registers Haruspex
/// itself where the service allows that.
#[tauri::command]
pub async fn mcp_remote_clear_own_app(id: String) -> Result<(), String> {
    oauth::delete_client(&id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_addon_step_comes_from_the_catalog_by_position() {
        let catalog = catalog::load().unwrap();
        let godot = catalog.entry("godot").unwrap();
        let index = godot
            .setup
            .iter()
            .position(|s| matches!(s, catalog::SetupStep::Addon { .. }))
            .unwrap();
        let spec = addon_step(&catalog, "godot", index).unwrap();
        assert!(spec.url.starts_with("https://"), "{}", spec.url);
        assert_eq!(spec.sha256.len(), 64);

        let err = addon_step(&catalog, "godot", 0).err().unwrap();
        assert!(err.contains("is not an addon step"), "{err}");
        assert!(addon_step(&catalog, "godot", 99).is_err());
        let err = addon_step(&catalog, "no-such-entry", 0).err().unwrap();
        assert!(err.contains("no catalog entry"), "{err}");
    }

    #[cfg(unix)]
    fn sh(script: &str, env: Vec<(String, String)>) -> SpawnConfig {
        SpawnConfig {
            id: "t".into(),
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            env,
            cwd: None,
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_setup_command_sees_only_the_environment_it_was_given() {
        std::env::set_var("HARUSPEX_SETUP_TEST_LEAK", "leaked");
        let out = run_setup(&sh(
            "echo \"given=$GIVEN leak=$HARUSPEX_SETUP_TEST_LEAK\"",
            vec![("GIVEN".into(), "yes".into())],
        ))
        .await
        .unwrap();
        assert_eq!(out.trim(), "given=yes leak=");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn both_streams_come_back_on_success_and_on_failure() {
        let ok = run_setup(&sh("echo out; echo err >&2", vec![]))
            .await
            .unwrap();
        assert_eq!(ok, "out\n\nerr\n");

        let failed = run_setup(&sh("echo signed out >&2; exit 3", vec![]))
            .await
            .unwrap_err();
        assert_eq!(failed.trim(), "signed out");

        let silent = run_setup(&sh("exit 4", vec![])).await.unwrap_err();
        assert!(silent.contains("exited with"), "{silent}");
    }

    #[tokio::test]
    async fn a_missing_program_is_reported_by_path() {
        let spawn = SpawnConfig {
            id: "t".into(),
            program: "/no/such/haruspex-setup-program".into(),
            args: vec![],
            env: vec![],
            cwd: None,
        };
        let err = run_setup(&spawn).await.unwrap_err();
        assert!(err.contains("haruspex-setup-program"), "{err}");
    }
}
