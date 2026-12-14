//! Top-level Tauri command orchestration spanning `owner`, `peers`, and `remote`.
//!
//! Kept outside `owner/` so `owner` never imports `peers` or `remote`.

use crate::owner::commands::{reconcile, OwnerApiConfig, OwnerApiStatus};
use crate::owner::trust::OwnerAccess;
use crate::owner::OwnerApi;
use crate::sync_util::LockExt;
use haruspex_core::settings::{get_section_value, SettingsSection};
use serde_json::Value;
use tauri::{AppHandle, Manager};

/// The port Remote control listens on until Settings names another
/// (`ownerApiPort` in `src/lib/stores/settings/defaults.ts`).
const DEFAULT_OWNER_API_PORT: u16 = 8788;

/// Start, restart or stop the API to match `config`, and say over mDNS that
/// it's here while it listens on every network (`peers/mdns.rs`).
#[tauri::command]
pub async fn owner_api_apply(
    app: AppHandle,
    config: OwnerApiConfig,
) -> Result<OwnerApiStatus, String> {
    apply(&app, config).await
}

async fn apply(app: &AppHandle, config: OwnerApiConfig) -> Result<OwnerApiStatus, String> {
    *app.state::<OwnerApi>().wanted_owner.lock_or_recover() = Some(config);
    serve(app).await
}

/// Serve what Settings → Remote control and Settings → Guest chat ask for
/// now, and advertise Remote control to match.
pub(crate) async fn serve(app: &AppHandle) -> Result<OwnerApiStatus, String> {
    let result = reconcile(app).await;
    let everywhere = app
        .state::<OwnerApi>()
        .wanted_owner
        .lock_or_recover()
        .as_ref()
        .is_some_and(|c| c.enabled && c.bind_all);
    advertise(app, result.as_ref().ok(), everywhere);
    result
}

/// Say over mDNS that Remote control is here while it lets owners in on
/// every network; guest chat alone isn't for other computers to find.
pub(crate) fn advertise(app: &AppHandle, status: Option<&OwnerApiStatus>, owner_everywhere: bool) {
    let mdns = app.state::<crate::peers::mdns::Mdns>();
    match status
        .filter(|_| owner_everywhere)
        .and_then(|s| s.port.filter(|_| s.bind_all))
    {
        Some(port) => mdns.advertise(&app.state::<OwnerApi>().identity(), port),
        None => mdns.unadvertise(),
    }
}

/// The host in Settings → Remote control → Link address, with its port when
/// it names one: what `new URL(base).host` gives the page (`linkHost` in
/// `src/lib/owner/service.ts`). `None` for an empty or unreadable address.
fn link_host(base: &str) -> Option<String> {
    let url = url::Url::parse(base.trim()).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

/// What Settings → Remote control asks for, read from the saved settings as
/// the page reads them (`applyOwnerApi`). `None` while Remote control is off.
fn owner_config_from_settings(remote: &Value) -> Option<OwnerApiConfig> {
    if remote.get("ownerApiEnabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let parsed = |key: &str| remote.get(key).cloned();
    Some(OwnerApiConfig {
        enabled: true,
        port: parsed("ownerApiPort")
            .and_then(|port| port.as_u64())
            .and_then(|port| u16::try_from(port).ok())
            .unwrap_or(DEFAULT_OWNER_API_PORT),
        bind_all: parsed("ownerApiBindAll")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        access: OwnerAccess {
            mode: parsed("ownerApiAccess")
                .and_then(|mode| serde_json::from_value(mode).ok())
                .unwrap_or_default(),
            trusted_hosts: parsed("ownerApiTrustedHosts")
                .and_then(|hosts| serde_json::from_value(hosts).ok())
                .unwrap_or_default(),
            extra_host: remote
                .get("ownerApiLinkBase")
                .and_then(Value::as_str)
                .and_then(link_host),
            trusted_settings: parsed("ownerApiTrustedSettings")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        },
    })
}

/// Start Remote control if Settings has it on, from what is saved: for a
/// start with no window, where no page will ask for it. A window that opens
/// later asks again with the same settings, which restarts nothing.
pub async fn owner_api_start_from_settings(app: AppHandle) {
    let db = app.state::<crate::db::InstanceDb>().inner().clone();
    let remote = match get_section_value(&db, SettingsSection::Remote) {
        Ok(Some(remote)) => remote,
        Ok(None) => return,
        Err(e) => {
            log::warn!("[owner] could not read the Remote control settings: {e}");
            return;
        }
    };
    let Some(config) = owner_config_from_settings(&remote) else {
        return;
    };
    let port = config.port;
    match apply(&app, config).await {
        Ok(_) => log::info!("[owner] Remote control is on port {port}"),
        // A port already in use is the likely case, and it must not take the
        // app down: Remote control stays off until Settings is applied.
        Err(e) => log::warn!("[owner] Remote control did not start: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::trust::AccessMode;
    use serde_json::json;

    #[test]
    fn remote_control_starts_from_the_saved_settings_as_the_page_would_start_it() {
        // Off, and never saved, both mean no server.
        assert!(owner_config_from_settings(&json!({})).is_none());
        assert!(owner_config_from_settings(&json!({ "ownerApiEnabled": false })).is_none());

        // On, with nothing else saved: the defaults.
        let plain = owner_config_from_settings(&json!({ "ownerApiEnabled": true })).unwrap();
        assert_eq!((plain.port, plain.bind_all), (8788, false));
        assert_eq!(plain.access, OwnerAccess::default());

        let full = owner_config_from_settings(&json!({
            "ownerApiEnabled": true,
            "ownerApiPort": 9443,
            "ownerApiBindAll": true,
            "ownerApiAccess": "trusted",
            "ownerApiTrustedHosts": ["laptop.lan", "10.0.0.7"],
            "ownerApiLinkBase": "https://box.lan:9443/",
            "ownerApiTrustedSettings": true
        }))
        .unwrap();
        assert_eq!((full.port, full.bind_all), (9443, true));
        assert_eq!(
            full.access,
            OwnerAccess {
                mode: AccessMode::Trusted,
                trusted_hosts: vec!["laptop.lan".into(), "10.0.0.7".into()],
                extra_host: Some("box.lan:9443".into()),
                trusted_settings: true,
            }
        );
    }

    #[test]
    fn the_link_address_gives_its_host_and_any_port_it_names() {
        assert_eq!(link_host("https://box.lan").as_deref(), Some("box.lan"));
        assert_eq!(
            link_host(" https://box.lan:8788/x ").as_deref(),
            Some("box.lan:8788")
        );
        // The scheme's own port is not part of the host, as in a browser.
        assert_eq!(link_host("https://box.lan:443").as_deref(), Some("box.lan"));
        assert_eq!(link_host(""), None);
        assert_eq!(link_host("box.lan"), None);
    }
}
