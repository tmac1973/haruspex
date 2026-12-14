//! What an administrator's browser does on a server with no window: the
//! commands Settings → Remote control runs in the desktop app, over
//! `/api/v1/rpc/{cmd}`. A device with Settings is the administrator here
//! (`AuthConfig::set_settings_administers`); every other command goes on to
//! the services' host commands.

use std::sync::{Arc, Weak};

use haruspex_core::events::CoreEvent;
use haruspex_core::http_api::{HostRpc, HostRpcAccess, HostRpcFuture};
use haruspex_core::settings::{get_section_value, put_section_value, SettingsSection};
use haruspex_services::owner::api::{self, OwnerApi, OwnerApiConfig};
use haruspex_services::owner::clients::Scope;
use haruspex_services::owner::host_rpc::EnvHostRpc;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

use crate::host::ServerHost;

const COMMANDS: &[&str] = &[
    "owner_api_status",
    "owner_api_apply",
    "owner_clients_list",
    "owner_client_create",
    "owner_client_pair",
    "owner_client_revoke",
    "owner_trusted_hosts",
];

/// The services' host commands, and the administrator's on top.
pub struct ServerHostRpc {
    pub services: EnvHostRpc,
    pub host: ServerHost,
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
struct IdArgs {
    id: String,
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("Invalid arguments: {e}"))
}

fn to_json<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

impl HostRpc for ServerHostRpc {
    fn access(&self, cmd: &str) -> Option<HostRpcAccess> {
        if COMMANDS.contains(&cmd) {
            return Some(HostRpcAccess::Admin);
        }
        self.services.access(cmd)
    }

    fn call(&self, cmd: &str, args: Value) -> HostRpcFuture {
        if !COMMANDS.contains(&cmd) {
            return self.services.call(cmd, args);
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
        "owner_api_status" => to_json(api::status(owner)),
        "owner_clients_list" => to_json(owner.clients()?.list()),
        "owner_client_create" => {
            let a: CreateArgs = parse(args)?;
            to_json(create_device(host, owner, a)?)
        }
        "owner_client_pair" => to_json(api::pair_client(owner, &parse::<IdArgs>(args)?.id)?),
        "owner_client_revoke" => to_json(api::revoke_client(owner, &parse::<IdArgs>(args)?.id)?),
        "owner_trusted_hosts" => to_json(owner.trust().resolve_all().await),
        // The page sends what it wants, but the server always serves, and the
        // command line's port and --bind-all win: it goes by the saved
        // settings, as at start.
        "owner_api_apply" => apply(host, owner).await,
        other => Err(format!("Unknown RPC command: {other}")),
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
    let mut status = api::status(owner);
    status.port = Some(wanted.port);
    status.bind_all = wanted.bind_all;
    to_json(status)
}
