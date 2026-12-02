//! Top-level Tauri command orchestration spanning `owner`, `peers`, and `remote`.
//!
//! Kept outside `owner/` so `owner` never imports `peers` or `remote`.

use crate::owner::commands::{apply_with_extra_host, OwnerApiConfig, OwnerApiStatus};
use crate::owner::OwnerApi;
use tauri::{AppHandle, Manager};

/// Start, restart or stop the API to match `config`, and say over mDNS that
/// it's here while it listens on every network (`peers/mdns.rs`).
#[tauri::command]
pub async fn owner_api_apply(
    app: AppHandle,
    config: OwnerApiConfig,
) -> Result<OwnerApiStatus, String> {
    let guest_extra_host = if config.enabled {
        app.state::<crate::remote::RemoteServer>()
            .trust()
            .access()
            .extra_host
    } else {
        None
    };
    let result = apply_with_extra_host(&app, config, guest_extra_host).await;
    let mdns = app.state::<crate::peers::mdns::Mdns>();
    match result
        .as_ref()
        .ok()
        .and_then(|s| s.port.filter(|_| s.bind_all))
    {
        Some(port) => mdns.advertise(&app.state::<OwnerApi>().identity(), port),
        None => mdns.unadvertise(),
    }
    result
}
