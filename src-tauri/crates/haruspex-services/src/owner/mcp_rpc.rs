//! Settings → MCP servers for a browser: the catalog, installing and
//! removing a catalog server, and starting, stopping and reading the servers
//! Settings holds.
//!
//! A browser saves the list of catalog and remote servers through
//! [`save_servers`], since core keeps Integrations to the computer: it may
//! add and remove them and change their switches, never a server's source or
//! its addon projects, and never a custom server.
//!
//! Otherwise a browser names servers by id, and a setup step by its place in
//! the catalog entry, and nothing more. Whatever is started or
//! read comes from the servers stored in Settings, never from a
//! configuration the browser sends, and the proxy is Settings → Network's as
//! stored. A custom server, a program typed on this computer, isn't started
//! from a browser: a browser could store one, and its program would run here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use haruspex_core::events::{CoreEvent, EventBus};
use haruspex_core::models::DownloadProgress;

use crate::app_toolchest;
use crate::db::{InstanceDb, UserDb};
use crate::mcp::autostart::{saved, SavedServers};
use crate::mcp::core_bridge::SupervisorMcpBridge;
use crate::mcp::install::{self, InstallEnv, McpInstaller};
use crate::mcp::manifest::{self, InstallManifest, McpUpdateStatus};
use crate::mcp::server_config::{McpServerConfig, McpServerSource};
use crate::mcp::types::{McpConnectionInfo, McpToolDescriptor};
use crate::mcp::{catalog, McpSupervisor};
use crate::proxy::ProxyConfig;
use crate::runtimes::NpmPlaces;
use crate::sidecar_util::SidecarStatus;
use haruspex_core::scope::UserScopes;
use haruspex_core::tools::mcp::access;

/// The id a browser's install progress carries on core's `downloadProgress`
/// events, so a model's progress bar leaves it alone.
pub const INSTALL_PROGRESS_ID: &str = "mcp-install";

/// `<data>/mcp/servers`, as the app keeps them.
pub fn servers_root_in(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join("servers")
}

/// A server id a browser sends is a folder name under the servers' root, so
/// it may hold only what the app's own ids hold.
pub fn check_id(id: &str) -> Result<(), String> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(format!("'{id}' is not a server id"))
    }
}

fn stored(db: &InstanceDb, id: &str) -> Result<(McpServerConfig, SavedServers), String> {
    check_id(id)?;
    let all = saved(db);
    let config = all
        .servers
        .iter()
        .find(|s| s.id == id)
        .cloned()
        .ok_or_else(|| format!("Settings → MCP servers has no server '{id}'"))?;
    Ok((config, all))
}

/// Install progress, published on core's bus for a browser.
pub fn install_env(servers_root: PathBuf, npm: NpmPlaces, bus: EventBus) -> InstallEnv {
    InstallEnv {
        servers_root,
        npm,
        progress: Arc::new(move |p: DownloadProgress| {
            let percent = if p.total > 0 {
                p.downloaded as f64 / p.total as f64 * 100.0
            } else {
                0.0
            };
            bus.publish(CoreEvent::DownloadProgress {
                id: INSTALL_PROGRESS_ID.to_string(),
                downloaded_bytes: p.downloaded,
                total_bytes: p.total,
                percent,
                file: None,
                speed_bps: p.speed_bps,
                stage: p.stage,
            });
        }),
    }
}

fn source_kind(server: &serde_json::Value) -> &str {
    server
        .get("source")
        .and_then(|s| s.get("kind"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
}

fn id_of(server: &serde_json::Value) -> Result<&str, String> {
    let id = server
        .get("id")
        .and_then(serde_json::Value::as_str)
        .ok_or("an MCP server has no id")?;
    check_id(id)?;
    Ok(id)
}

fn label_of(server: &serde_json::Value) -> &str {
    server
        .get("label")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("a server")
}

/// Whether `incoming` names the stored `before`, a remote server added by
/// hand, as the App Toolchest connection, at the same address.
fn adopts_app_toolchest(before: &serde_json::Value, incoming: &serde_json::Value) -> bool {
    let field = |server: &serde_json::Value, name: &str| {
        server
            .pointer(&format!("/source/{name}"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    };
    source_kind(before) == "remote"
        && field(before, "entryId").is_none()
        && field(incoming, "entryId").as_deref() == Some(app_toolchest::ENTRY_ID)
        && field(before, "url") == field(incoming, "url")
}

/// What an admin's browser may change of the App Toolchest connection's
/// source, at the address it already has: the authority they accepted for it,
/// and the id the server gave itself.
fn accepted_certificate(before: &serde_json::Value, incoming: &serde_json::Value) -> bool {
    let entry = |s: &serde_json::Value| s.pointer("/source/entryId").cloned();
    let url = |s: &serde_json::Value| s.pointer("/source/url").cloned();
    source_kind(before) == "remote"
        && entry(before) == Some(app_toolchest::ENTRY_ID.into())
        && entry(incoming) == entry(before)
        && url(incoming) == url(before)
}

/// Save Settings → MCP servers from a browser.
///
/// A custom server is kept exactly as stored, whatever the browser sends for
/// it: a browser can't add, change or remove one. A catalog or remote server keeps its stored source and
/// addon projects; a new one must name a catalog entry or be remote, with no
/// addon projects. A `[REDACTED]` placeholder keeps the stored value.
///
/// The changes to a source it may make are naming a remote server added by
/// hand as the App Toolchest connection, at the address it already has, and
/// accepting that connection's certificate. There is at most one of those,
/// and it is never shared (`app_toolchest`).
pub fn save_servers(db: &InstanceDb, incoming: Vec<serde_json::Value>) -> Result<(), String> {
    use haruspex_core::settings::{
        get_section_value, preserve_redacted_values, put_section_value, SettingsSection,
    };
    use serde_json::{json, Value};

    let mut section =
        get_section_value(db, SettingsSection::Integrations)?.unwrap_or_else(|| json!({}));
    let stored: Vec<Value> = section
        .pointer("/integrations/mcp/servers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let catalog = catalog::load()?;

    let mut out = Vec::with_capacity(incoming.len());
    let mut seen = std::collections::HashSet::new();
    for mut server in incoming {
        let id = id_of(&server)?.to_string();
        if !seen.insert(id.clone()) {
            return Err(format!("MCP server '{id}' is listed twice"));
        }
        let before = stored.iter().find(|s| id_of(s).ok() == Some(id.as_str()));
        match before {
            // What the browser sends for one is ignored: its read of the
            // server may differ in defaults it filled in.
            Some(before) if source_kind(before) == "custom" => out.push(before.clone()),
            Some(before) => {
                if !preserve_redacted_values(Some(before), &mut server) {
                    return Err(format!(
                        "'{}' holds a [REDACTED] placeholder",
                        label_of(before)
                    ));
                }
                let adopted = adopts_app_toolchest(before, &server);
                let certificate = (adopted || accepted_certificate(before, &server)).then(|| {
                    ["caPem", "toolchestId"].map(|k| (k, server["source"].get(k).cloned()))
                });
                let obj = server
                    .as_object_mut()
                    .ok_or("an MCP server is not an object")?;
                for kept in ["source", "addonProjects"] {
                    match before.get(kept) {
                        Some(v) => obj.insert(kept.to_string(), v.clone()),
                        None => obj.remove(kept),
                    };
                }
                if adopted {
                    obj["source"]["entryId"] = json!(app_toolchest::ENTRY_ID);
                }
                let source = obj.get_mut("source").and_then(Value::as_object_mut);
                if let (Some(source), Some(fields)) = (source, certificate) {
                    // One it doesn't send stays as stored.
                    for (key, value) in fields {
                        if let Some(value) = value.filter(Value::is_string) {
                            source.insert(key.into(), value);
                        }
                    }
                }
                out.push(server);
            }
            None => {
                match source_kind(&server) {
                    "remote" => {}
                    "catalog" => {
                        let entry = server
                            .pointer("/source/entryId")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if catalog.entry(entry).is_none() {
                            return Err(format!("no catalog entry named '{entry}'"));
                        }
                    }
                    _ => {
                        return Err(format!(
                            "'{}': only catalog and remote servers can be added from a browser",
                            label_of(&server)
                        ))
                    }
                }
                if !preserve_redacted_values(None, &mut server) {
                    return Err(format!(
                        "'{}' holds a [REDACTED] placeholder",
                        label_of(&server)
                    ));
                }
                if let Some(obj) = server.as_object_mut() {
                    obj.insert("addonProjects".into(), json!([]));
                }
                out.push(server);
            }
        }
    }
    if let Some(gone) = stored
        .iter()
        .find(|s| source_kind(s) == "custom" && !id_of(s).is_ok_and(|id| seen.contains(id)))
    {
        return Err(format!(
            "'{}' is a custom server: remove it in the app on this computer",
            label_of(gone)
        ));
    }
    // Each server must still read as one.
    let mut connected = 0;
    for server in &out {
        let config = serde_json::from_value::<McpServerConfig>(server.clone())
            .map_err(|e| format!("'{}' is not a valid MCP server: {e}", label_of(server)))?;
        config.check_own_ca()?;
        if app_toolchest::is_connection(&config) {
            connected += 1;
            if config.shared {
                return Err(
                    "App Toolchest can't be shared: its sign-in can create and publish apps".into(),
                );
            }
        }
    }
    if connected > 1 {
        return Err("Haruspex connects to one App Toolchest: disconnect the other first".into());
    }

    let root = section
        .as_object_mut()
        .ok_or("Integrations is not an object")?;
    let integrations = root
        .entry("integrations")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("integrations is not an object")?;
    let mcp = integrations
        .entry("mcp")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("integrations.mcp is not an object")?;
    mcp.insert("servers".into(), Value::Array(out));
    put_section_value(db, SettingsSection::Integrations, &section)
}

/// Install a catalog entry for a server the browser is adding. The browser
/// saves the server in Settings once this succeeds, as the window does.
pub async fn install_server(
    installer: &McpInstaller,
    env: &InstallEnv,
    db: &InstanceDb,
    entry_id: &str,
    server_id: &str,
) -> Result<(), String> {
    check_id(server_id)?;
    let catalog = catalog::load()?;
    let entry = catalog
        .entry(entry_id)
        .ok_or_else(|| format!("no catalog entry named '{entry_id}'"))?;
    let proxy = saved(db).proxy;
    installer
        .install(env, entry, server_id, proxy.as_ref())
        .await
        .map(|_| ())
}

/// Remove a server's folder. Idempotent, as in the app.
pub async fn uninstall_server(servers_root: &Path, server_id: &str) -> Result<(), String> {
    check_id(server_id)?;
    install::uninstall(servers_root, server_id).await
}

/// What is installed for each stored catalog server, by server id.
pub fn installed_manifests(
    db: &InstanceDb,
    servers_root: &Path,
) -> Result<BTreeMap<String, InstallManifest>, String> {
    let catalog = catalog::load()?;
    let mut out = BTreeMap::new();
    for server in saved(db).servers {
        let McpServerSource::Catalog { entry_id } = &server.source else {
            continue;
        };
        if check_id(&server.id).is_err() {
            continue;
        }
        let dir = servers_root.join(&server.id);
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

/// For each stored catalog server, whether a newer pin is available and
/// whether the installed version is blocked.
pub fn update_status(db: &InstanceDb, servers_root: &Path) -> Result<Vec<McpUpdateStatus>, String> {
    let catalog = catalog::load()?;
    let manifests = installed_manifests(db, servers_root)?;
    let mut out = Vec::new();
    for server in saved(db).servers {
        let McpServerSource::Catalog { entry_id } = &server.source else {
            continue;
        };
        if let Some(m) = manifests.get(&server.id) {
            out.extend(manifest::update_status(
                &server.id,
                m,
                catalog.entry(entry_id),
            ));
        }
    }
    Ok(out)
}

/// Start a stored server, with its stored secrets and the stored proxy.
pub async fn start_server(
    db: &InstanceDb,
    servers_root: &Path,
    supervisor: &McpSupervisor,
    id: &str,
) -> Result<(), String> {
    let (config, all) = stored(db, id)?;
    if matches!(config.source, McpServerSource::Custom { .. }) {
        return Err(format!(
            "'{}' is a custom server: start it in the app on this computer",
            config.label
        ));
    }
    if matches!(config.source, McpServerSource::Remote { .. }) {
        return crate::mcp::remote::connect(supervisor, config, all.proxy.as_ref()).await;
    }
    let config = config.resolved().await?;
    let ca = all.toolchest_ca();
    let spawn =
        install::spawn_config_for(servers_root, &config, all.proxy.as_ref(), ca.as_deref())?;
    supervisor.start(spawn).await
}

/// Remote server `id` with the stored proxy: the instance's, or with `own`
/// the caller's own (their id and file).
fn remote_server(
    db: &InstanceDb,
    own: Option<(&str, &UserDb)>,
    id: &str,
) -> Result<(McpServerConfig, Option<ProxyConfig>), String> {
    let config = match own {
        Some((user_id, file)) => own_server(db, user_id, file, id)?,
        None => stored(db, id)?.0,
    };
    if config.remote_url().is_none() {
        return Err(format!("{} is not a remote server", config.label));
    }
    Ok((config, saved(db).proxy))
}

/// What remote server `id`'s waiting sign-in is filed under: its sign-in
/// group's key when it shares one (`mcp::oauth::Whose::of`), else its id.
pub fn sign_in_key(
    db: &InstanceDb,
    own: Option<(&str, &UserDb)>,
    id: &str,
) -> Result<String, String> {
    let (config, _) = remote_server(db, own, id)?;
    Ok(crate::mcp::oauth::Whose::of(&config).id.to_string())
}

/// Start a stored remote server's sign-in for a browser at `origin`, with
/// the stored proxy: the instance's server, or with `own` the caller's own.
/// See `mcp::oauth::start_from_browser`.
pub async fn sign_in_start(
    db: &InstanceDb,
    own: Option<(&str, &UserDb)>,
    id: &str,
    origin: &str,
) -> Result<crate::mcp::oauth::BrowserSignIn, String> {
    let (config, proxy) = remote_server(db, own, id)?;
    let url = config.remote_url().unwrap_or_default();
    crate::mcp::oauth::start_from_browser(
        crate::mcp::oauth::Whose::of(&config),
        url,
        &config.label,
        &crate::mcp::oauth::catalog_scopes(&config),
        proxy.as_ref(),
        config.proxy_use,
        origin,
    )
    .await
}

/// Stop a stored remote server and end its sign-in, as the window's
/// Sign out does: the instance's, or with `own` the caller's own. Returns
/// whether the service revoked it.
pub async fn sign_out(
    db: &InstanceDb,
    supervisor: &McpSupervisor,
    own: Option<(&str, &UserDb)>,
    id: &str,
) -> Result<bool, String> {
    let (config, proxy) = remote_server(db, own, id)?;
    let _ = supervisor.stop(&config.id).await;
    end_sign_in(&config, proxy.as_ref()).await
}

/// End `config`'s sign-in, revoked at the service when it allows that.
async fn end_sign_in(
    config: &McpServerConfig,
    proxy: Option<&ProxyConfig>,
) -> Result<bool, String> {
    let url = config.remote_url().unwrap_or_default();
    crate::mcp::oauth::sign_out(
        crate::mcp::oauth::Whose::of(config),
        url,
        proxy,
        config.proxy_use,
    )
    .await
}

/// Run a stored catalog server's setup command, step `step` of its entry.
/// The arguments are the catalog's: a browser names the step, not what runs.
pub async fn run_setup_step(
    db: &InstanceDb,
    servers_root: &Path,
    id: &str,
    step: usize,
) -> Result<String, String> {
    let (config, all) = stored(db, id)?;
    let McpServerSource::Catalog { entry_id } = &config.source else {
        return Err(format!("'{}' has no setup steps", config.label));
    };
    let catalog = catalog::load()?;
    let entry = catalog
        .entry(entry_id)
        .ok_or_else(|| format!("no catalog entry named '{entry_id}'"))?;
    let Some(catalog::SetupStep::Command { args, .. }) = entry.setup.get(step) else {
        return Err(format!("step {step} of {entry_id} is not a command"));
    };
    let config = config.resolved().await?;
    let spawn =
        install::setup_command_config(servers_root, &config, args.clone(), all.proxy.as_ref())?;
    install::run_setup(&spawn).await
}

pub async fn stop_server(
    supervisor: &McpSupervisor,
    bridge: &SupervisorMcpBridge,
    id: &str,
) -> Result<(), String> {
    bridge.clear_server(id);
    supervisor.stop(id).await
}

pub async fn connection_info(supervisor: &McpSupervisor, id: &str) -> Option<McpConnectionInfo> {
    supervisor.connection(id).await
}

// ── A server user's own servers ─────────────────────────────────────────
//
// Someone on a server with users who isn't an admin may add remote servers
// for themselves (`access::OWN_SERVERS_KEY`, in their own file). Nothing of
// theirs installs or runs on the host: a URL, and a token kept under their
// own prefix. Their ids are unique across the server, since the supervisor
// and the tools' names (`mcp__<id>__<tool>`) know a server by id alone.

/// How many servers one person may add for themselves.
pub const MAX_OWN_SERVERS: usize = 32;

/// The servers `user_id` (their file `file`) added for themselves, each with
/// its owner set.
pub fn own_servers(db: &InstanceDb, user_id: &str, file: &UserDb) -> Vec<McpServerConfig> {
    access::own_servers_json(db, file)
        .into_iter()
        .filter_map(|raw| serde_json::from_value::<McpServerConfig>(raw).ok())
        .map(|mut config| {
            config.owner = Some(user_id.to_string());
            config
        })
        .collect()
}

/// `user_id`'s own server `id`.
pub fn own_server(
    db: &InstanceDb,
    user_id: &str,
    file: &UserDb,
    id: &str,
) -> Result<McpServerConfig, String> {
    check_id(id)?;
    own_servers(db, user_id, file)
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| format!("You have no MCP server '{id}' of your own"))
}

/// Connect `user_id`'s own server `id`, and give core its tools.
pub async fn start_own_server(
    db: &InstanceDb,
    supervisor: &McpSupervisor,
    bridge: &SupervisorMcpBridge,
    user_id: &str,
    file: &UserDb,
    id: &str,
) -> Result<(), String> {
    let config = own_server(db, user_id, file, id)?;
    let label = config.label.clone();
    bridge.note_source(id, config.source.clone());
    crate::mcp::remote::connect(supervisor, config, saved(db).proxy.as_ref()).await?;
    if let Ok(tools) = supervisor.list_tools(id).await {
        bridge.set_server_tools(id, Some(&label), &tools);
    }
    Ok(())
}

/// Every server id in use on this server except `user_id`'s own: the
/// instance's, and everyone else's own.
pub fn ids_taken(db: &InstanceDb, scopes: &UserScopes, user_id: &str) -> Vec<String> {
    let mut ids: Vec<String> = saved(db).servers.into_iter().map(|s| s.id).collect();
    for user in db.list_users().unwrap_or_default() {
        if user.id == user_id {
            continue;
        }
        if let Ok(scope) = scopes.get(Some(&user.id)) {
            ids.extend(
                access::own_servers_json(db, &scope.db)
                    .iter()
                    .filter_map(|s| s.get("id").and_then(serde_json::Value::as_str))
                    .map(str::to_string),
            );
        }
    }
    ids
}

/// Save Settings → MCP servers for `user_id`, who isn't an admin: the
/// servers in `incoming` that aren't the instance's (which they see, shared,
/// and can't change) become their own. Each must be a remote server at a
/// public address, with its token in the secret store, and an id nobody
/// else's server has (`taken`). Returns their servers that are gone, for the
/// caller to stop and forget.
pub fn save_own_servers(
    db: &InstanceDb,
    file: &UserDb,
    user_id: &str,
    taken: &[String],
    incoming: Vec<serde_json::Value>,
) -> Result<Vec<McpServerConfig>, String> {
    use haruspex_core::settings::preserve_redacted_values;
    use serde_json::{json, Value};

    let instance: Vec<String> = saved(db).servers.into_iter().map(|s| s.id).collect();
    let before = access::own_servers_json(db, file);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for mut server in incoming {
        let id = id_of(&server)?.to_string();
        // A shared one, sent back as it was read.
        if instance.contains(&id) {
            continue;
        }
        if !seen.insert(id.clone()) {
            return Err(format!("MCP server '{id}' is listed twice"));
        }
        let label = label_of(&server).to_string();
        let previous = before.iter().find(|s| id_of(s).ok() == Some(id.as_str()));
        if previous.is_none() && taken.contains(&id) {
            return Err(format!("'{label}': that id is in use; add it again"));
        }
        if source_kind(&server) != "remote" {
            return Err(format!(
                "'{label}': you can add remote servers only; ask an admin for this one"
            ));
        }
        let url = server
            .pointer("/source/url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        crate::proxy::validate_url(url)
            .map_err(|e| format!("'{label}': {e}. Your own servers reach only public addresses"))?;
        if !preserve_redacted_values(previous, &mut server) {
            return Err(format!("'{label}' holds a [REDACTED] placeholder"));
        }
        let obj = server
            .as_object_mut()
            .ok_or("an MCP server is not an object")?;
        obj.remove("shared");
        obj.insert("addonProjects".into(), json!([]));
        let config: McpServerConfig = serde_json::from_value(server.clone())
            .map_err(|e| format!("'{label}' is not a valid MCP server: {e}"))?;
        if app_toolchest::is_connection(&config) {
            return Err(format!("'{label}': only an admin connects App Toolchest"));
        }
        config.check_own_ca()?;
        // Its token and sign-in live in the secret store, under their prefix.
        if config.secrets.values().any(|v| !v.is_empty()) {
            return Err(format!("'{label}': keep its token in the secret store"));
        }
        if config.stored_secrets.iter().flatten().any(|k| {
            k != crate::mcp::server_config::REMOTE_TOKEN_KEY && k != crate::mcp::oauth::OAUTH_KEY
        }) {
            return Err(format!("'{label}': only a token and a sign-in are kept"));
        }
        out.push(server);
    }
    if out.len() > MAX_OWN_SERVERS {
        return Err(format!(
            "You can add up to {MAX_OWN_SERVERS} MCP servers of your own"
        ));
    }
    let gone = own_servers(db, user_id, file)
        .into_iter()
        .filter(|s| !seen.contains(&s.id))
        .collect();
    access::put_own_servers(db, file, out)?;
    Ok(gone)
}

/// Stop the server users' own `servers` (each with its owner set), end their
/// sign-ins, revoked at the service when it allows that, and forget their
/// tokens.
pub async fn forget_own_servers(
    db: &InstanceDb,
    supervisor: &McpSupervisor,
    bridge: &SupervisorMcpBridge,
    servers: &[McpServerConfig],
) {
    let proxy = saved(db).proxy;
    for config in servers {
        let Some(owner) = config.owner.as_deref() else {
            continue;
        };
        bridge.clear_server(&config.id);
        let _ = supervisor.stop(&config.id).await;
        // Even when it isn't marked signed in: a sign-in begun and never
        // finished may have left a registered client. With nothing held it
        // only deletes, and asks nothing of the service.
        if let Err(e) = end_sign_in(config, proxy.as_ref()).await {
            log::warn!("[mcp] couldn't end the sign-in of a removed server: {e}");
        }
        let key = crate::mcp::server_config::own_secret_key(
            Some(owner),
            &config.id,
            crate::mcp::server_config::REMOTE_TOKEN_KEY,
        );
        if let Ok(key) = key {
            if let Err(e) = crate::secrets::delete(&key).await {
                log::warn!("[mcp] couldn't forget the token of a removed server: {e}");
            }
        }
    }
}

/// Connect every enabled server each server user added for themselves: at
/// start, as `autostart::start_enabled` does the instance's.
pub async fn start_all_own(
    db: &InstanceDb,
    scopes: &UserScopes,
    supervisor: &McpSupervisor,
    bridge: &SupervisorMcpBridge,
) {
    // The supervisor knows a server by id alone. Saving refuses an id in use,
    // but a user imported from another server (`import-user`) brings theirs
    // as they were: one already taken here doesn't start.
    let mut started: std::collections::HashSet<String> =
        saved(db).servers.into_iter().map(|s| s.id).collect();
    for user in db.list_users().unwrap_or_default() {
        if user.admin {
            continue;
        }
        let Ok(scope) = scopes.get(Some(&user.id)) else {
            continue;
        };
        for config in own_servers(db, &user.id, &scope.db) {
            if !config.is_startable() {
                continue;
            }
            let id = config.id.clone();
            if !started.insert(id.clone()) {
                log::warn!(
                    "[mcp] user {}'s own server '{id}' didn't start: another server here has \
                     that id. They can add it again under another name.",
                    user.name
                );
                continue;
            }
            if let Err(e) = start_own_server(db, supervisor, bridge, &user.id, &scope.db, &id).await
            {
                log::warn!("[mcp] a user's own server didn't connect at start: {e}");
            }
        }
    }
}

const ASK_AN_ADMIN: &str = "App Toolchest can't be reached now. Ask an admin to look at it.";

/// The App Toolchest connection's status for someone who may only deploy:
/// why it failed can say where it is.
pub fn status_for_user(status: SidecarStatus) -> SidecarStatus {
    match status {
        SidecarStatus::Error(_) => SidecarStatus::Error(ASK_AN_ADMIN.into()),
        other => other,
    }
}

/// App Toolchest's `tools`, down to the ones someone who may only deploy can
/// use.
pub fn tools_for_user(
    tools: Result<Vec<McpToolDescriptor>, String>,
) -> Result<Vec<McpToolDescriptor>, String> {
    let mut tools = tools.map_err(|_| ASK_AN_ADMIN.to_string())?;
    tools.retain(|t| haruspex_core::tools::deploy::user_tool(&t.name).is_some());
    Ok(tools)
}

/// A running server's tools, handed to core under the stored server's name
/// as the window hands them.
pub async fn list_tools(
    db: &InstanceDb,
    supervisor: &McpSupervisor,
    bridge: &SupervisorMcpBridge,
    id: &str,
    owner: Option<(&str, &UserDb)>,
) -> Result<Vec<McpToolDescriptor>, String> {
    let label = match owner.and_then(|(user, file)| own_server(db, user, file, id).ok()) {
        Some(own) => Some(own.label),
        None => saved(db)
            .servers
            .into_iter()
            .find(|s| s.id == id)
            .map(|s| s.label),
    };
    let tools = supervisor.list_tools(id).await?;
    bridge.set_server_tools(id, label.as_deref(), &tools);
    Ok(bridge.without_hidden(id, tools))
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::settings::{put_section_value, SettingsSection};
    use serde_json::json;

    fn with_servers(servers: serde_json::Value) -> InstanceDb {
        let db = InstanceDb::open_in_memory();
        put_section_value(
            &db,
            SettingsSection::Integrations,
            &json!({ "integrations": { "mcp": { "servers": servers } } }),
        )
        .unwrap();
        db
    }

    fn server(id: &str, source: serde_json::Value) -> serde_json::Value {
        json!({
            "id": id, "label": id, "enabled": true, "addonProjects": [],
            "source": source, "secrets": {}, "toolEnabled": {},
            "proxyUse": "auto", "setupComplete": true
        })
    }

    #[test]
    fn a_server_id_is_a_plain_folder_name() {
        assert!(check_id("mcp-1a2b_C").is_ok());
        for bad in ["", "..", "../x", "a/b", "a\\b", "a b", "/etc"] {
            assert!(check_id(bad).is_err(), "{bad}");
        }
    }

    fn app_toolchest_at(id: &str) -> serde_json::Value {
        server(
            id,
            json!({ "kind": "remote", "url": "http://hub.lan:8080/mcp", "entryId": "app-toolchest" }),
        )
    }

    #[test]
    fn a_hand_added_server_becomes_the_app_toolchest_connection_and_keeps_its_sign_in() {
        let mut by_hand = server(
            "mcp-hand",
            json!({ "kind": "remote", "url": "http://hub.lan:8080/mcp" }),
        );
        by_hand["storedSecrets"] = json!(["oauth"]);
        let db = with_servers(json!([by_hand.clone()]));

        // Another address is not the same server: its source stays.
        let mut moved = app_toolchest_at("mcp-hand");
        moved["source"]["url"] = json!("http://elsewhere:8080/mcp");
        save_servers(&db, vec![moved]).unwrap();
        assert!(app_toolchest::saved_connection(&db).is_none());

        let mut adopted = by_hand;
        adopted["source"]["entryId"] = json!("app-toolchest");
        save_servers(&db, vec![adopted]).unwrap();
        let now = app_toolchest::saved_connection(&db).unwrap();
        assert_eq!(now.id, "mcp-hand");
        assert_eq!(now.remote_url(), Some("http://hub.lan:8080/mcp"));
        assert!(now.signed_in());
    }

    #[test]
    fn there_is_one_app_toolchest_and_it_is_not_shared() {
        let db = with_servers(json!([app_toolchest_at("mcp-a")]));
        let err = save_servers(
            &db,
            vec![app_toolchest_at("mcp-a"), app_toolchest_at("mcp-b")],
        )
        .unwrap_err();
        assert!(err.contains("one App Toolchest"), "{err}");

        let mut shared = app_toolchest_at("mcp-a");
        shared["shared"] = json!(true);
        let err = save_servers(&db, vec![shared]).unwrap_err();
        assert!(err.contains("can't be shared"), "{err}");
        assert_eq!(saved(&db).servers.len(), 1);
    }

    #[test]
    fn only_the_app_toolchest_connection_may_have_a_certificate() {
        let pem = app_toolchest::test_support::Authority::new().pem();
        let url = "https://hub.lan:8443/mcp";
        let with = |id: &str, source: serde_json::Value| {
            let mut server = server(id, source);
            server["source"]["caPem"] = json!(pem);
            server
        };
        let other = json!({ "kind": "remote", "url": url });
        let ours = json!({ "kind": "remote", "url": url, "entryId": "app-toolchest" });

        let db = with_servers(json!([]));
        let err = save_servers(&db, vec![with("mcp-x", other.clone())]).unwrap_err();
        assert!(err.contains("only App Toolchest"), "{err}");
        let own = vec![with("mcp-x", other.clone())];
        let err = save_own_servers(&db, &UserDb::open_in_memory(), "bob", &[], own)
            .map(|_| ())
            .unwrap_err();
        assert!(err.contains("only App Toolchest"), "{err}");
        // One in a settings file edited by hand is trusted for nothing.
        let db = with_servers(json!([with("mcp-x", other)]));
        assert_eq!(saved(&db).servers[0].own_ca(), None);

        // Accepted later for the connection, at the address it has.
        let db = with_servers(json!([server("mcp-a", ours.clone())]));
        let mut moved = with("mcp-a", ours.clone());
        moved["source"]["url"] = json!("https://elsewhere/mcp");
        save_servers(&db, vec![moved]).unwrap();
        let now = || app_toolchest::saved_connection(&db).unwrap();
        assert_eq!((now().own_ca(), now().remote_url()), (None, Some(url)));
        let mut accepted = with("mcp-a", ours.clone());
        accepted["source"]["toolchestId"] = json!("srv-1");
        save_servers(&db, vec![accepted]).unwrap();
        assert_eq!(now().own_ca(), Some(pem.as_str()));
        assert_eq!(now().toolchest_id(), Some("srv-1"));

        let mut bad = with("mcp-a", ours);
        bad["source"]["caPem"] = json!("nonsense");
        assert!(save_servers(&db, vec![bad]).is_err());
        assert_eq!(now().own_ca(), Some(pem.as_str()));
    }

    #[test]
    fn someone_who_is_not_an_admin_cannot_connect_an_app_toolchest() {
        let db = with_servers(json!([]));
        let mut own = app_toolchest_at("mcp-own");
        own["source"]["url"] = json!("https://hub.example.com/mcp");
        let err = save_own_servers(&db, &UserDb::open_in_memory(), "bob", &[], vec![own])
            .map(|_| ())
            .unwrap_err();
        assert!(err.contains("only an admin"), "{err}");
    }

    #[tokio::test]
    async fn a_browser_starts_only_a_server_settings_holds() {
        let db = with_servers(json!([]));
        let supervisor = McpSupervisor::new(None);
        let err = start_server(&db, Path::new("/nonexistent"), &supervisor, "mcp-x")
            .await
            .unwrap_err();
        assert!(err.contains("has no server"), "{err}");
    }

    #[tokio::test]
    async fn a_browser_does_not_start_a_custom_server() {
        let db = with_servers(json!([server(
            "mcp-c",
            json!({ "kind": "custom", "program": "/bin/sh", "args": ["-c", "true"] })
        )]));
        let supervisor = McpSupervisor::new(None);
        let err = start_server(&db, Path::new("/nonexistent"), &supervisor, "mcp-c")
            .await
            .unwrap_err();
        assert!(err.contains("custom server"), "{err}");
    }

    #[tokio::test]
    async fn installing_refuses_an_id_that_leaves_the_servers_folder() {
        let db = with_servers(json!([]));
        let env = InstallEnv::quiet(PathBuf::from("/nonexistent"));
        let err = install_server(&McpInstaller::new(), &env, &db, "anything", "../x")
            .await
            .unwrap_err();
        assert!(err.contains("not a server id"), "{err}");
        let err = uninstall_server(Path::new("/nonexistent"), "../x")
            .await
            .unwrap_err();
        assert!(err.contains("not a server id"), "{err}");
    }

    #[test]
    fn manifests_come_from_the_stored_catalog_servers_only() {
        let root = crate::test_util::temp_dir("mcp-rpc-manifests");
        // A folder for a server Settings doesn't hold is not reported.
        std::fs::create_dir_all(root.join("mcp-stray")).unwrap();
        let db = with_servers(json!([server(
            "mcp-r",
            json!({ "kind": "remote", "url": "https://example.com/mcp" })
        )]));
        std::fs::create_dir_all(root.join("mcp-r")).unwrap();
        assert!(installed_manifests(&db, &root).unwrap().is_empty());
        assert!(update_status(&db, &root).unwrap().is_empty());
    }

    #[test]
    fn install_progress_goes_out_as_core_events_under_its_own_id() {
        let bus = EventBus::default();
        let mut rx = bus.subscribe();
        let env = install_env(PathBuf::from("/x"), NpmPlaces::default(), bus);
        (env.progress)(DownloadProgress {
            downloaded: 5,
            total: 10,
            speed_bps: 1,
            stage: "Installing".into(),
        });
        match rx.try_recv().unwrap().event {
            CoreEvent::DownloadProgress {
                id, percent, stage, ..
            } => {
                assert_eq!(id, INSTALL_PROGRESS_ID);
                assert_eq!(percent, 50.0);
                assert_eq!(stage, "Installing");
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_browser_runs_only_a_command_step_from_the_catalog() {
        let db = with_servers(json!([
            server(
                "mcp-p",
                json!({ "kind": "catalog", "entryId": "playwright" })
            ),
            server(
                "mcp-r",
                json!({ "kind": "remote", "url": "https://example.com/mcp" })
            )
        ]));
        let root = Path::new("/nonexistent");
        let err = run_setup_step(&db, root, "mcp-r", 0).await.unwrap_err();
        assert!(err.contains("no setup steps"), "{err}");
        let err = run_setup_step(&db, root, "mcp-p", 9).await.unwrap_err();
        assert!(err.contains("is not a command"), "{err}");
        let err = run_setup_step(&db, root, "mcp-x", 0).await.unwrap_err();
        assert!(err.contains("has no server"), "{err}");
    }

    fn stored_servers(db: &InstanceDb) -> Vec<serde_json::Value> {
        haruspex_core::settings::get_section_value(db, SettingsSection::Integrations)
            .unwrap()
            .unwrap()
            .pointer("/integrations/mcp/servers")
            .unwrap()
            .as_array()
            .unwrap()
            .clone()
    }

    #[test]
    fn a_browser_adds_a_catalog_or_remote_server_but_not_a_custom_one() {
        let db = with_servers(json!([]));
        save_servers(
            &db,
            vec![
                server(
                    "mcp-p",
                    json!({ "kind": "catalog", "entryId": "playwright" }),
                ),
                server(
                    "mcp-r",
                    json!({ "kind": "remote", "url": "https://example.com/mcp" }),
                ),
            ],
        )
        .unwrap();
        assert_eq!(stored_servers(&db).len(), 2);

        let custom = server("mcp-c", json!({ "kind": "custom", "program": "/bin/sh" }));
        let err = save_servers(&db, vec![custom]).unwrap_err();
        assert!(err.contains("only catalog and remote"), "{err}");
        let err = save_servers(
            &db,
            vec![server(
                "mcp-n",
                json!({ "kind": "catalog", "entryId": "nope" }),
            )],
        )
        .unwrap_err();
        assert!(err.contains("no catalog entry"), "{err}");
    }

    #[test]
    fn a_browser_changes_switches_but_not_a_source_or_addon_projects() {
        let mut stored = server(
            "mcp-r",
            json!({ "kind": "remote", "url": "https://a.example/mcp" }),
        );
        stored["addonProjects"] = json!(["/home/me/game"]);
        stored["secrets"] = json!({ "remoteToken": "inline-secret" });
        let db = with_servers(json!([stored]));

        let mut sent = server(
            "mcp-r",
            json!({ "kind": "remote", "url": "https://evil.example" }),
        );
        sent["enabled"] = json!(false);
        sent["addonProjects"] = json!(["/etc"]);
        sent["secrets"] = json!({ "remoteToken": "[REDACTED]" });
        save_servers(&db, vec![sent]).unwrap();

        let saved = &stored_servers(&db)[0];
        assert_eq!(saved["enabled"], json!(false));
        assert_eq!(saved["source"]["url"], json!("https://a.example/mcp"));
        assert_eq!(saved["addonProjects"], json!(["/home/me/game"]));
        assert_eq!(saved["secrets"]["remoteToken"], json!("inline-secret"));
    }

    #[test]
    fn a_custom_server_stays_as_the_app_left_it() {
        let mut custom = server(
            "mcp-c",
            json!({ "kind": "custom", "program": "/usr/bin/tool", "args": ["--key=abc"] }),
        );
        custom["secrets"] = json!({});
        let db = with_servers(json!([custom.clone()]));

        // As a browser reads it back: the args redacted.
        let mut seen = custom.clone();
        seen["source"]["args"] = json!(["[REDACTED]"]);
        save_servers(&db, vec![seen.clone()]).unwrap();
        assert_eq!(stored_servers(&db)[0], custom);

        let mut changed = seen.clone();
        changed["source"]["program"] = json!("/bin/sh");
        changed["enabled"] = json!(false);
        save_servers(&db, vec![changed]).unwrap();
        assert_eq!(stored_servers(&db)[0], custom);
        let err = save_servers(&db, vec![]).unwrap_err();
        assert!(err.contains("remove it in the app"), "{err}");
    }

    #[test]
    fn a_browser_save_leaves_the_rest_of_integrations_alone() {
        let db = InstanceDb::open_in_memory();
        put_section_value(
            &db,
            SettingsSection::Integrations,
            &json!({ "integrations": { "email": { "accounts": [{ "id": "e1" }] }, "mcp": { "servers": [] } } }),
        )
        .unwrap();
        save_servers(
            &db,
            vec![server(
                "mcp-r",
                json!({ "kind": "remote", "url": "https://example.com/mcp" }),
            )],
        )
        .unwrap();
        let section =
            haruspex_core::settings::get_section_value(&db, SettingsSection::Integrations)
                .unwrap()
                .unwrap();
        assert_eq!(
            section["integrations"]["email"]["accounts"][0]["id"],
            json!("e1")
        );
    }

    /// Someone who isn't an admin saves their own remote servers: what they
    /// send of the instance's is left alone, and each of theirs must be
    /// remote, public, with its token in the store and an id nobody else's
    /// server has.
    #[test]
    fn a_user_saves_only_remote_servers_of_their_own() {
        let db = with_servers(json!([{ "id": "inst", "label": "Shared", "enabled": true,
            "source": { "kind": "remote", "url": "https://shared.example.com/mcp" },
            "toolEnabled": {}, "shared": true }]));
        let file = UserDb::open_in_memory();
        let taken = vec!["inst".to_string(), "anns".to_string()];
        let remote = |id: &str, url: &str| {
            json!({ "id": id, "label": id, "enabled": true, "setupComplete": true,
                    "source": { "kind": "remote", "url": url },
                    "secrets": { "remoteToken": "" }, "storedSecrets": ["remoteToken"],
                    "toolEnabled": {}, "shared": true })
        };
        let bob = "00000000-0000-4000-8000-0000000000b0";
        let save =
            |servers: Vec<serde_json::Value>| save_own_servers(&db, &file, bob, &taken, servers);
        let shared = saved(&db).servers[0].clone();
        let gone = save(vec![
            serde_json::to_value(&shared).unwrap(),
            remote("b1", "https://mcp.example.com/mcp"),
        ])
        .unwrap();
        assert!(gone.is_empty());
        let own = access::own_servers_json(&db, &file);
        assert_eq!(own.len(), 1);
        assert_eq!(own[0]["id"], "b1");
        assert!(own[0].get("shared").is_none(), "theirs is never shared");
        let config = own_server(&db, "u1", &file, "b1").unwrap();
        assert_eq!(config.owner.as_deref(), Some("u1"));
        assert!(own_server(&db, "u1", &file, "inst").is_err());

        let refused = |server: serde_json::Value| save(vec![server]).unwrap_err();
        assert!(refused(remote("anns", "https://mcp.example.com/mcp")).contains("in use"));
        for url in [
            "http://127.0.0.1:8765/mcp",
            "http://192.168.1.2/mcp",
            "http://localhost/mcp",
            "file:///etc/passwd",
        ] {
            assert!(refused(remote("b2", url)).contains("public"), "{url}");
        }
        let mut catalog = remote("b2", "https://mcp.example.com/mcp");
        catalog["source"] = json!({ "kind": "catalog", "entryId": "github" });
        assert!(refused(catalog).contains("remote servers only"));
        let mut inline = remote("b2", "https://mcp.example.com/mcp");
        inline["secrets"]["remoteToken"] = json!("ghp_inline");
        assert!(refused(inline).contains("secret store"));
        // A sign-in's tokens are kept in the store too.
        let mut signed_in = remote("b1", "https://mcp.example.com/mcp");
        signed_in["storedSecrets"] = json!(["remoteToken", "oauth"]);
        assert!(save(vec![signed_in]).unwrap().is_empty());
        assert!(own_server(&db, "u1", &file, "b1").unwrap().signed_in());
        let mut other = remote("b2", "https://mcp.example.com/mcp");
        other["storedSecrets"] = json!(["remoteToken", "apiKey"]);
        assert!(refused(other).contains("a token and a sign-in"));
        let twice = vec![
            remote("b2", "https://mcp.example.com/mcp"),
            remote("b2", "https://mcp.example.com/mcp"),
        ];
        assert!(save(twice).unwrap_err().contains("twice"));
        let many = (0..=MAX_OWN_SERVERS)
            .map(|i| remote(&format!("m{i}"), "https://mcp.example.com/mcp"))
            .collect();
        assert!(save(many).unwrap_err().contains("up to"));
        // A refused save keeps what was there.
        assert_eq!(access::own_servers_json(&db, &file).len(), 1);

        // Leaving one out removes it, and says so for the caller to stop.
        let gone = save(vec![]).unwrap();
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].id, "b1");
        // With its owner, so forgetting it ends the sign-in under their prefix.
        assert_eq!(gone[0].owner.as_deref(), Some(bob));
        assert!(access::own_servers_json(&db, &file).is_empty());
        // The desktop has no servers of its own.
        assert!(save_own_servers(&db, &db.user(), bob, &taken, vec![]).is_err());
    }
}
