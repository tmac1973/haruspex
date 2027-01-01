//! What an administrator's browser does on a server with no window: the
//! commands Settings → Remote control runs in the desktop app, over
//! `/api/v1/rpc/{cmd}`. A device with Settings is the administrator here
//! (`AuthConfig::set_settings_administers`); every other command goes on to
//! the services' host commands.

use std::sync::{Arc, Weak};

use haruspex_core::events::CoreEvent;
use haruspex_core::http_api::{FolderArg, HostRpc, HostRpcAccess, HostRpcCaller, HostRpcFuture};
use haruspex_core::scope::UserScope;
use haruspex_core::settings::{get_section_value, put_section_value, SettingsSection};
use haruspex_services::app_toolchest::{apps, takeover};
use haruspex_services::owner::api::{self, OwnerApi, OwnerApiConfig};
use haruspex_services::owner::clients::{Clients, Scope};
use haruspex_services::owner::guest;
use haruspex_services::owner::host_rpc::EnvHostRpc;
use serde::Deserialize;
use serde_json::Value;

use crate::host::ServerHost;
use haruspex_core::rpc_args::{blocking, parse, to_json};

const COMMANDS: &[&str] = &[
    "owner_api_status",
    "owner_api_apply",
    "owner_clients_list",
    "owner_client_create",
    "owner_client_pair",
    "owner_client_revoke",
    "owner_trusted_hosts",
    "users_list",
    "user_add",
    "user_set_admin",
    "user_set_password",
    "user_remove",
    "user_set_folders",
    "user_set_shell",
    "user_set_deploy",
    "users_shell_options",
    "deployed_apps",
    "deployed_app_give",
    "audit_log_list",
    // Settings → Guest chat.
    "remote_start",
    "remote_stop",
    "remote_status",
    "remote_token",
    "remote_lan_address",
    "remote_link_qr",
    "remote_trusted_hosts",
    "remote_sessions",
    "remote_disconnect",
];

/// The services' host commands, and the administrator's on top.
pub struct ServerHostRpc {
    pub services: EnvHostRpc,
    pub host: ServerHost,
    /// Settings → Skills and Settings → Cameras.
    pub settings: crate::settings_rpc::SettingsRpc,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateArgs {
    name: String,
    scopes: Vec<Scope>,
    /// The user the device belongs to, on a server with users.
    #[serde(default)]
    user_id: Option<String>,
}

#[derive(Deserialize)]
struct RemoteStartArgs {
    config: guest::RemoteConfig,
}

#[derive(Deserialize)]
struct TextArgs {
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionArgs {
    session_id: String,
}

#[derive(Deserialize)]
struct IdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoveArgs {
    id: String,
    /// Delete their folder and their saved secrets too.
    #[serde(default)]
    delete_data: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetShellArgs {
    id: String,
    shell: haruspex_core::db::ShellAccess,
    /// The login a `host_account` terminal signs in to; left out, it stays.
    #[serde(default)]
    host_login: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetDeployArgs {
    id: String,
    may_deploy: bool,
}

#[derive(Deserialize)]
struct SetFoldersArgs {
    id: String,
    /// The folders beyond their own the user may work in.
    folders: Vec<String>,
}

#[derive(Deserialize)]
struct AddUserArgs {
    name: String,
    password: String,
    #[serde(default)]
    admin: bool,
}

#[derive(Deserialize)]
struct SetAdminArgs {
    id: String,
    admin: bool,
}

#[derive(Deserialize)]
struct SetPasswordArgs {
    id: String,
    password: String,
}

impl HostRpc for ServerHostRpc {
    fn access(&self, cmd: &str) -> Option<HostRpcAccess> {
        if COMMANDS.contains(&cmd) {
            return Some(HostRpcAccess::Admin);
        }
        crate::settings_rpc::access(cmd).or_else(|| self.services.access(cmd))
    }

    fn folder_arg(&self, cmd: &str) -> Option<FolderArg> {
        crate::settings_rpc::folder_arg(cmd).or_else(|| self.services.folder_arg(cmd))
    }

    fn call(&self, cmd: &str, args: Value, caller: HostRpcCaller) -> HostRpcFuture {
        if crate::settings_rpc::access(cmd).is_some() {
            let settings = self.settings.clone();
            let cmd = cmd.to_string();
            return Box::pin(async move { settings.call(&cmd, args, caller).await });
        }
        if !COMMANDS.contains(&cmd) {
            return self.services.call(cmd, args, caller);
        }
        let host = self.host.clone();
        let cmd = cmd.to_string();
        Box::pin(async move {
            let owner = host
                .0
                .owner_api
                .get()
                .and_then(Weak::upgrade)
                .ok_or("Remote control isn't running.")?;
            call(&host, &owner, &cmd, args).await
        })
    }
}

async fn call(
    host: &ServerHost,
    owner: &Arc<OwnerApi>,
    cmd: &str,
    args: Value,
) -> Result<Value, String> {
    match cmd {
        "owner_api_status" => to_json(with_command_line(host, api::status(owner))),
        "owner_clients_list" => to_json(owner.clients()?.list()),
        "owner_client_create" => {
            let a: CreateArgs = parse(args)?;
            to_json(create_device(host, owner, a)?)
        }
        "owner_client_pair" => to_json(api::pair_client(owner, &parse::<IdArgs>(args)?.id)?),
        "owner_client_revoke" => to_json(api::revoke_client(owner, &parse::<IdArgs>(args)?.id)?),
        "owner_trusted_hosts" => to_json(owner.trust().resolve_all().await),
        "users_list" | "user_add" | "user_set_admin" | "user_set_password" | "user_remove" => {
            let (removed, delete_data) = match cmd {
                "user_remove" => {
                    let a = parse::<RemoveArgs>(args.clone())?;
                    (Some(a.id), a.delete_data)
                }
                _ => (None, false),
            };
            let removed_scope = removed
                .as_deref()
                .and_then(|id| host.0.core.scopes.get(Some(id)).ok());
            // A removed user's own MCP servers stop, and their tokens go.
            let own_servers = removed
                .as_deref()
                .zip(removed_scope.as_ref())
                .map(|(id, scope)| {
                    haruspex_services::owner::mcp_rpc::own_servers(&host.0.db, id, &scope.db)
                })
                .unwrap_or_default();
            let deploy = host.0.deploy();
            let git_access = removed
                .as_deref()
                .map(|id| takeover::access_of(&deploy, id));
            let users = haruspex_services::owner::users::Users::new(host.0.db.clone());
            let mut out = users_call(users, &*owner.clients()?, cmd, args).await?;
            if let Some(id) = removed {
                haruspex_services::owner::mcp_rpc::forget_own_servers(
                    &host.0.db,
                    &host.0.mcp,
                    &host.0.mcp_bridge,
                    &own_servers,
                )
                .await;
                // Their apps are the admins' already.
                takeover::forget_access(&deploy, &git_access.unwrap_or_default()).await;
                takeover::finish_soon(&deploy);
                if let Some(scope) = &removed_scope {
                    stop_users_work(&host.0, &id, scope).await;
                    if delete_data {
                        wait_for_users_work(&host.0, &id, scope).await;
                    }
                }
                forget_user(&host.0.core.scopes, &host.0.folders.data, &id, !delete_data);
                if delete_data {
                    out = to_json(delete_users_data(&host.0, &id).await?)?;
                }
            }
            if cmd == "user_add" {
                if let Some(workspaces) = &host.0.core.workspaces {
                    workspaces.prepare(&host.0.db)?;
                }
            }
            if cmd == "user_add" && !host.0.core.scopes.has_user_files() {
                log::info!(
                    "[admin] users get data of their own at the next start; until then they \
                     share what is here"
                );
            }
            Ok(out)
        }
        "user_set_folders" => {
            let a: SetFoldersArgs = parse(args)?;
            to_json(set_folders(host, a)?)
        }
        "user_set_shell" => {
            let a: SetShellArgs = parse(args)?;
            to_json(set_shell(host, a)?)
        }
        "user_set_deploy" => to_json(set_deploy(host, &parse(args)?)?),
        "users_shell_options" => to_json(shell_options()),
        "deployed_apps" => to_json(apps::everyones(&host.0.deploy()).await?),
        "deployed_app_give" => to_json(apps::give(&host.0.deploy(), parse(args)?).await?),
        // Who did what (`haruspex-server audit` reads the same rows).
        "audit_log_list" => {
            let q: haruspex_core::db::AuditQuery = parse(args)?;
            let db = host.0.db.clone();
            to_json(blocking(move || db.audit_list(&q)).await?)
        }
        // The page sends what it wants, but the server always serves, and the
        // command line's port and --bind-all win: it goes by the saved
        // settings, as at start.
        "owner_api_apply" => apply(host, owner).await,
        "remote_start"
        | "remote_stop"
        | "remote_status"
        | "remote_token"
        | "remote_lan_address"
        | "remote_link_qr"
        | "remote_trusted_hosts"
        | "remote_sessions"
        | "remote_disconnect" => guest_call(host, owner, cmd, args).await,
        other => Err(format!("Unknown RPC command: {other}")),
    }
}

/// Settings → Guest chat, as the window's `remote_*` commands do it
/// (`src-tauri/src/remote/commands.rs`). Turning it on or off changes nothing
/// else the server serves: the port and network stay the command line's and
/// Remote control's (`OwnerApi::set_guest_opens_network`).
pub(crate) async fn guest_call(
    host: &ServerHost,
    owner: &Arc<OwnerApi>,
    cmd: &str,
    args: Value,
) -> Result<Value, String> {
    let s = &host.0;
    let guests = s.auth.guests();
    match cmd {
        "remote_start" | "remote_stop" => {
            let config = match cmd {
                "remote_start" => Some(parse::<RemoteStartArgs>(args)?.config),
                _ => None,
            };
            to_json(guest_apply(host, owner, config).await?)
        }
        "remote_status" => to_json(guest::status(owner, guests)),
        // The link holds it, and an administrator shares the link.
        "remote_token" => to_json(guest::saved_token(&s.db).await),
        "remote_lan_address" => to_json(guest::lan_address().map(|ip| ip.to_string())),
        "remote_link_qr" => to_json(guest::qr_matrix(&parse::<TextArgs>(args)?.text)?),
        "remote_trusted_hosts" => to_json(owner.guest_trust().resolve_all().await),
        "remote_sessions" => to_json(guest::sessions(guests, &s.chat)),
        "remote_disconnect" => {
            let id = parse::<SessionArgs>(args)?.session_id;
            guest::disconnect(guests, &s.chat, &id);
            Ok(Value::Null)
        }
        other => Err(format!("Unknown RPC command: {other}")),
    }
}

/// Turn guest chat on with `config`, or off. Who's trusted and the link's
/// token change in place; a new link address changes the certificate and
/// restarts the server, which would cut off the very request asking for it,
/// so then the change waits until this answer is sent, as `owner_api_apply`
/// does. The answer is the status the page will find. If the server can't
/// change as asked, guest chat goes back to how it was.
async fn guest_apply(
    host: &ServerHost,
    owner: &Arc<OwnerApi>,
    config: Option<guest::RemoteConfig>,
) -> Result<guest::RemoteStatus, String> {
    let on = config.is_some();
    let previous = owner
        .wanted_guest
        .lock()
        .map_err(|_| "Guest chat's settings are locked".to_string())?
        .clone();
    guest::want(owner, config)?;
    let extra_host =
        |w: &Option<api::GuestWanted>| w.as_ref().and_then(|g| g.access.extra_host.clone());
    let wanted_host = extra_host(
        &owner
            .wanted_guest
            .lock()
            .map_err(|e| e.to_string())?
            .clone(),
    );
    let restarts = extra_host(&previous) != wanted_host;
    let guests = host.0.auth.guests();
    if !restarts {
        api::reconcile(owner, host).await?;
        log::info!("[admin] guest chat is {}", if on { "on" } else { "off" });
        return Ok(guest::status(owner, guests));
    }
    let later = (host.clone(), owner.clone());
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let (host, owner) = later;
        let Err(e) = api::reconcile(&owner, &host).await else {
            log::info!("[admin] guest chat is {}", if on { "on" } else { "off" });
            return;
        };
        log::error!("[server] guest chat could not change as asked: {e}");
        if let Ok(mut w) = owner.wanted_guest.lock() {
            *w = previous;
        }
        if let Err(e) = api::reconcile(&owner, &host).await {
            log::error!("[server] guest chat could not go back either: {e}");
        }
    });
    let mut status = guest::status(owner, guests);
    status.running = on && api::status(owner).running;
    if !status.running {
        (
            status.port,
            status.bind_all,
            status.fingerprint,
            status.sessions,
        ) = (None, false, None, 0);
    } else {
        let server = api::status(owner);
        (status.port, status.bind_all) = (server.port, server.bind_all);
        // The certificate is about to change: the next status has it.
        status.fingerprint = None;
    }
    Ok(status)
}

/// Which terminals this server can give a user who isn't an admin.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ShellOptions {
    /// The command sandbox needs Linux.
    sandboxed: bool,
    /// A `host_account` terminal needs ssh and an sshd on this computer.
    host_account: bool,
}

fn shell_options() -> ShellOptions {
    ShellOptions {
        sandboxed: cfg!(target_os = "linux"),
        host_account: host_shell_ready().is_ok(),
    }
}

/// Whether a `host_account` terminal can start here: `ssh` on PATH, and
/// something listening on localhost's ssh port.
fn host_shell_ready() -> Result<(), String> {
    let on_path = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("ssh").is_file()));
    if !on_path {
        return Err("A host account shell needs ssh, which isn't installed on the server".into());
    }
    let port = std::net::SocketAddr::from(([127, 0, 0, 1], 22));
    std::net::TcpStream::connect_timeout(&port, std::time::Duration::from_secs(1))
        .map(drop)
        .map_err(|_| "A host account shell needs sshd running on the server".to_string())
}

/// Settings → Users → Shell: what a user's terminal runs as, and for a
/// `host_account` one, the login it signs in to.
fn set_shell(host: &ServerHost, a: SetShellArgs) -> Result<haruspex_core::db::User, String> {
    use haruspex_core::db::{valid_host_login, ShellAccess};
    let login = a.host_login.as_deref().map(str::trim);
    if let Some(login) = login.filter(|l| !l.is_empty()) {
        if !valid_host_login(login) {
            return Err(format!(
                "'{login}' isn't a login name: lowercase letters, digits, - and _"
            ));
        }
    }
    if a.shell == ShellAccess::HostAccount {
        let current = host.0.db.get_user(&a.id)?.ok_or("No such user")?;
        let will_have = match login {
            Some(l) => !l.is_empty(),
            None => current.host_login.is_some(),
        };
        if !will_have {
            return Err("A host account shell needs the login it signs in to".into());
        }
        host_shell_ready()?;
    }
    if a.shell == ShellAccess::Sandboxed && !cfg!(target_os = "linux") {
        return Err("A sandboxed shell needs Linux".into());
    }
    let patch = haruspex_core::db::UserPatch {
        shell: Some(a.shell),
        host_login: login.map(str::to_string),
        ..Default::default()
    };
    let user = host.0.db.update_user(&a.id, &patch)?;
    log::info!(
        "[admin] {}'s shell is now {:?}{}",
        user.name,
        user.shell,
        user.host_login
            .as_deref()
            .map(|l| format!(" (login {l})"))
            .unwrap_or_default()
    );
    Ok(user)
}

/// Settings → Users → May deploy. Off, their apps are the admins' at once, and
/// what their projects still hold is ended after that.
fn set_deploy(host: &ServerHost, a: &SetDeployArgs) -> Result<haruspex_core::db::User, String> {
    let patch = haruspex_core::db::UserPatch {
        may_deploy: Some(a.may_deploy),
        ..Default::default()
    };
    let user = host.0.db.update_user(&a.id, &patch)?;
    let may = if user.may_deploy { "may" } else { "may not" };
    log::info!("[admin] {} {may} deploy to App Toolchest", user.name);
    let deploy = host.0.deploy();
    takeover::tell(&deploy, &user.id);
    if !user.may_deploy {
        takeover::finish_soon(&deploy);
    }
    Ok(user)
}

/// Settings → Users → Folders: the folders beyond their own a user may work
/// in. Each must be one a remote client may name as a working folder.
fn set_folders(host: &ServerHost, a: SetFoldersArgs) -> Result<haruspex_core::db::User, String> {
    let mut folders = Vec::new();
    for raw in a.folders.iter().map(|f| f.trim()).filter(|f| !f.is_empty()) {
        let canon =
            haruspex_core::tools::native::fs::validate_remote_workdir(raw, &host.0.folders.data)?;
        let canon = canon.to_string_lossy().into_owned();
        if !folders.contains(&canon) {
            folders.push(canon);
        }
    }
    let patch = haruspex_core::db::UserPatch {
        workspace_roots: Some(folders),
        ..Default::default()
    };
    let user = host.0.db.update_user(&a.id, &patch)?;
    log::info!(
        "[admin] {} may also work in {:?}",
        user.name,
        user.workspace_roots
    );
    Ok(user)
}

/// Settings → Remote control → Users. Hashing a password takes a while, so
/// the calls that do run off the async workers.
async fn users_call(
    users: haruspex_services::owner::users::Users,
    devices: &Clients,
    cmd: &str,
    args: Value,
) -> Result<Value, String> {
    match cmd {
        "users_list" => to_json(users.list()?),
        "user_add" => {
            let a: AddUserArgs = parse(args)?;
            let first = !users.any();
            let user = blocking(move || users.add(&a.name, &a.password, a.admin)).await?;
            // As on the command line: the first user takes the devices
            // paired before there were users.
            if first {
                devices.bind_unowned(&user.id)?;
            }
            log::info!("[admin] added user {}", user.name);
            to_json(user)
        }
        "user_set_admin" => {
            let a: SetAdminArgs = parse(args)?;
            let user = users.set_admin(&a.id, a.admin)?;
            log::info!(
                "[admin] {} is {}an admin",
                user.name,
                if user.admin { "" } else { "not " }
            );
            to_json(user)
        }
        "user_set_password" => {
            let a: SetPasswordArgs = parse(args)?;
            let id = a.id.clone();
            blocking(move || users.set_password(&a.id, &a.password)).await?;
            log::info!("[admin] new password for user {id}");
            Ok(Value::Null)
        }
        "user_remove" => {
            let a: IdArgs = parse(args)?;
            users.remove(&a.id)?;
            let gone = devices.revoke_user(&a.id)?;
            log::info!("[admin] removed user {} and {gone} device(s)", a.id);
            Ok(Value::Null)
        }
        other => Err(format!("Unknown RPC command: {other}")),
    }
}

/// Stop everything a removed user has going: their job runs and the
/// follow-ups of their mail, their inbox watchers, their terminals, their
/// turns, and their Code sessions' background commands. Their devices are
/// revoked already, so nothing new starts.
async fn stop_users_work(server: &crate::host::Server, id: &str, scope: &UserScope) {
    let runs = server.jobs.stop_user(id);
    server.email_watch.stop_user(id);
    let terminals = server.terminals.close_owners(id);
    // Their Shell turns, in those terminals and in tabs with none.
    let shell_turns = server.shell.cancel_user(id);
    for conversation in scope.db.list_conversations().unwrap_or_default() {
        server.chat.cancel_turn(&conversation.id);
    }
    let mut commands = 0;
    for session in scope.db.list_code_sessions().unwrap_or_default() {
        server.code.cancel_turn(&session.id);
        commands += server.code_bg.stop_owner(&session.id).await;
    }
    log::info!(
        "[admin] stopped user {id}'s work: {runs} job run(s), {} terminal(s), {shell_turns} \
         Shell turn(s), {commands} background command(s)",
        terminals.len()
    );
}

/// Give a removed user's cancelled work up to [`WORK_ENDS_WITHIN`] to end,
/// so none of it writes into their folder once it is gone.
async fn wait_for_users_work(server: &crate::host::Server, id: &str, scope: &UserScope) {
    let conversations: Vec<String> = (scope.db.list_conversations().unwrap_or_default())
        .into_iter()
        .map(|c| c.id)
        .collect();
    let sessions: Vec<String> = (scope.db.list_code_sessions().unwrap_or_default())
        .into_iter()
        .map(|c| c.id)
        .collect();
    let busy = || {
        !server.jobs.list_active(Some(id)).is_empty()
            || server.shell.user_busy(id)
            || conversations
                .iter()
                .any(|c| server.chat.conversation_busy(c))
            || sessions.iter().any(|c| server.code.session_busy(c))
    };
    let until = std::time::Instant::now() + WORK_ENDS_WITHIN;
    while busy() {
        if std::time::Instant::now() >= until {
            log::warn!("[admin] user {id}'s work is still ending; deleting their data anyway");
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

const WORK_ENDS_WITHIN: std::time::Duration = std::time::Duration::from_secs(30);

/// Delete a removed user's folder and saved secrets (`users::delete_data`).
async fn delete_users_data(
    server: &crate::host::Server,
    id: &str,
) -> Result<crate::users::DeletedData, String> {
    let (data, own_folder, id) = (
        server.folders.data.clone(),
        server.core.scopes.has_user_files(),
        id.to_string(),
    );
    blocking(move || crate::users::delete_data(&data, &id, own_folder)).await
}

/// A removed user's file is no longer held open. Their folder stays, unless
/// it is being deleted, for an admin to keep or delete.
fn forget_user(
    scopes: &haruspex_core::scope::UserScopes,
    data: &std::path::Path,
    id: &str,
    kept: bool,
) {
    scopes.forget(id);
    if kept && scopes.has_user_files() {
        if let Ok(dir) = haruspex_core::user_files::user_dir(data, id) {
            log::info!(
                "[admin] user {id}'s data stays in {}: delete it to free the space",
                dir.display()
            );
        }
    }
}

/// Add a device. On a server with users it must belong to one of them.
fn create_device(
    host: &ServerHost,
    owner: &Arc<OwnerApi>,
    a: CreateArgs,
) -> Result<api::CreatedOwnerClient, String> {
    let users = haruspex_services::owner::users::Users::new(host.0.db.clone());
    let user_id = match (users.any(), a.user_id) {
        (false, _) => None,
        (true, Some(id)) if users.get(&id).is_some() => Some(id),
        (true, _) => return Err("Choose the user the device belongs to.".into()),
    };
    api::create_client(owner, &a.name, &a.scopes, user_id.as_deref())
}

/// Put Settings → Remote control's port and network back to what is being
/// served, so the page shows it and the next start doesn't fail the same way.
fn restore_saved(host: &ServerHost, served: &OwnerApiConfig) {
    let db = &host.0.db;
    let mut remote = get_section_value(db, SettingsSection::Remote)
        .ok()
        .flatten()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    remote.insert("ownerApiPort".into(), served.port.into());
    remote.insert("ownerApiBindAll".into(), served.bind_all.into());
    if let Err(e) = put_section_value(db, SettingsSection::Remote, &Value::Object(remote)) {
        log::error!("[server] could not put Remote control's settings back: {e}");
        return;
    }
    let _ = host.0.events.publish(CoreEvent::SettingsChanged {
        section: SettingsSection::Remote.as_str().to_string(),
    });
}

/// Serve as Settings → Remote control now says. A new port, network or
/// certificate restarts the server, which would cut off the very request
/// asking for it, so the change waits until this answer is sent; the answer
/// is the status the page will find. If the server can't start as asked (a
/// port in use), it goes back to how it was, so the administrator is never
/// locked out.
async fn apply(host: &ServerHost, owner: &Arc<OwnerApi>) -> Result<Value, String> {
    let cli = host.0.cli_owner.get().copied().unwrap_or_default();
    let wanted = crate::options::owner_config_with(&host.0.db, cli);
    let previous = owner
        .wanted_owner
        .lock()
        .map_err(|_| "Remote control's settings are locked".to_string())?
        .replace(wanted.clone());
    let later = (host.clone(), owner.clone());
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let (host, owner) = later;
        let Err(e) = api::reconcile(&owner, &host).await else {
            return;
        };
        log::error!("[server] Remote control could not change as asked: {e}");
        if let Some(previous) = &previous {
            restore_saved(&host, previous);
        }
        if let Ok(mut w) = owner.wanted_owner.lock() {
            *w = previous;
        }
        if let Err(e) = api::reconcile(&owner, &host).await {
            log::error!("[server] Remote control could not go back either: {e}");
        }
    });
    let mut status = with_command_line(host, api::status(owner));
    status.port = Some(wanted.port);
    status.bind_all = wanted.bind_all;
    to_json(status)
}

/// `status`, saying which of its port and network the command line fixes:
/// Settings → Remote control shows those as they are served, not as saved.
fn with_command_line(host: &ServerHost, mut status: api::OwnerApiStatus) -> api::OwnerApiStatus {
    let cli = host.0.cli_owner.get().copied().unwrap_or_default();
    status.fixed_port = cli.port.is_some();
    status.fixed_bind_all = cli.bind_all;
    status
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::db::InstanceDb;
    use haruspex_services::owner::users::Users;
    use serde_json::json;

    async fn run(
        users: &Users,
        devices: &Clients,
        cmd: &str,
        args: Value,
    ) -> Result<Value, String> {
        users_call(users.clone(), devices, cmd, args).await
    }

    #[tokio::test]
    async fn an_admin_adds_promotes_resets_and_removes_users() {
        let db = InstanceDb::open_in_memory();
        let users = Users::new(db);
        let devices = Clients::in_memory();
        let (old_phone, _) = devices.create("Old phone", &Scope::ALL, None).unwrap();

        // The first user is an admin, asked or not, and takes the old devices.
        let ann = run(
            &users,
            &devices,
            "user_add",
            json!({ "name": "Ann", "password": "long enough" }),
        )
        .await
        .unwrap();
        assert_eq!(ann["admin"], true);
        let ann_id = ann["id"].as_str().unwrap().to_string();
        let owner_of = |id: &str| {
            devices
                .list()
                .into_iter()
                .find(|c| c.id == id)
                .and_then(|c| c.user_id)
        };
        assert_eq!(owner_of(&old_phone.id).as_deref(), Some(ann_id.as_str()));

        let bob = run(
            &users,
            &devices,
            "user_add",
            json!({ "name": "bob", "password": "long enough" }),
        )
        .await
        .unwrap();
        assert_eq!(bob["admin"], false);
        let bob_id = bob["id"].as_str().unwrap().to_string();
        // Names are unique ignoring case, and passwords have a floor.
        assert!(run(
            &users,
            &devices,
            "user_add",
            json!({ "name": "BOB", "password": "long enough" })
        )
        .await
        .is_err());
        assert!(run(
            &users,
            &devices,
            "user_add",
            json!({ "name": "cy", "password": "short" })
        )
        .await
        .is_err());

        // The last admin stays one.
        assert!(run(
            &users,
            &devices,
            "user_set_admin",
            json!({ "id": ann_id, "admin": false })
        )
        .await
        .is_err());
        let bob = run(
            &users,
            &devices,
            "user_set_admin",
            json!({ "id": bob_id, "admin": true }),
        )
        .await
        .unwrap();
        assert_eq!(bob["admin"], true);

        // A new password signs bob out.
        let (token, _) = users.sign_in("bob", "long enough").unwrap();
        run(
            &users,
            &devices,
            "user_set_password",
            json!({ "id": bob_id, "password": "another one" }),
        )
        .await
        .unwrap();
        assert!(users.signed_in(&token).is_none());
        assert!(users.sign_in("bob", "another one").is_some());

        // Removing bob takes his devices and sign-ins with him.
        let (bobs_laptop, _) = devices
            .create("Laptop", &Scope::ALL, Some(&bob_id))
            .unwrap();
        run(&users, &devices, "user_remove", json!({ "id": bob_id }))
            .await
            .unwrap();
        assert!(devices.list().iter().all(|c| c.id != bobs_laptop.id));
        assert!(devices.list().iter().any(|c| c.id == old_phone.id));
        let listed = run(&users, &devices, "users_list", json!({}))
            .await
            .unwrap();
        assert_eq!(listed.as_array().unwrap().len(), 1);
        // And Ann, the last admin, can't be removed.
        assert!(
            run(&users, &devices, "user_remove", json!({ "id": ann_id }))
                .await
                .is_err()
        );
    }
}
