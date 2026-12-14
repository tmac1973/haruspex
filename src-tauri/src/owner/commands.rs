//! Settings → Remote control's commands: start and stop the owner API, and
//! add and revoke devices. What they do lives in
//! `haruspex_services::owner::api`.

use tauri::{AppHandle, Manager};

use super::clients::{OwnerClient, Scope};
use super::identity::InstanceIdentity;
use super::trust::TrustedHost;
pub use super::{
    create_client, pair_client, revoke_client, status, CreatedOwnerClient, OwnerApi,
    OwnerApiConfig, OwnerApiStatus,
};

/// [`super::reconcile`] for the app.
pub async fn reconcile(app: &AppHandle) -> Result<OwnerApiStatus, String> {
    super::reconcile(&app.state::<OwnerApi>(), &super::AppOwnerHost(app.clone())).await
}

#[tauri::command]
pub fn owner_api_status(api: tauri::State<'_, OwnerApi>) -> OwnerApiStatus {
    status(&api)
}

/// Which Haruspex this is: its install id and the computer's name.
#[tauri::command]
pub fn instance_identity(api: tauri::State<'_, OwnerApi>) -> InstanceIdentity {
    (*api.identity()).clone()
}

#[tauri::command]
pub fn owner_clients_list(api: tauri::State<'_, OwnerApi>) -> Result<Vec<OwnerClient>, String> {
    Ok(api.clients()?.list())
}

#[tauri::command]
pub fn owner_client_create(
    api: tauri::State<'_, OwnerApi>,
    name: String,
    scopes: Vec<Scope>,
) -> Result<CreatedOwnerClient, String> {
    create_client(&api, &name, &scopes, None)
}

/// A new pairing link for a device. Its token can't be shown again, so this
/// gives it a new one: whatever used the old token must use the new one.
#[tauri::command]
pub fn owner_client_pair(
    api: tauri::State<'_, OwnerApi>,
    id: String,
) -> Result<CreatedOwnerClient, String> {
    pair_client(&api, &id)
}

#[tauri::command]
pub fn owner_client_revoke(api: tauri::State<'_, OwnerApi>, id: String) -> Result<bool, String> {
    revoke_client(&api, &id)
}

/// The computers Settings lists as trusted, and where each was found.
#[tauri::command]
pub async fn owner_trusted_hosts(app: AppHandle) -> Vec<TrustedHost> {
    let trust = app.state::<OwnerApi>().trust();
    trust.resolve_all().await
}
