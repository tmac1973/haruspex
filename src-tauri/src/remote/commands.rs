//! Settings → Guest chat's commands.
//!
//! Guest chat is served by the one HTTPS server Remote control uses too
//! (`owner::commands::reconcile`), on its port; core admits each guest, runs
//! its turns and keeps its limits (`haruspex_core::http_api::guests`). The
//! window turns guest chat on and off when Settings changes (it owns the
//! settings, and mints the link's token), and reads who is here.
//!
//! Guest chat is also turned on here from the saved settings when the app
//! starts ([`start_from_settings`]), so guests are served with no window open.
//!
//! All of these are `async` deliberately: a synchronous `#[tauri::command]`
//! runs on the main thread, where any stall shows up as a frozen window.

use std::sync::Arc;

use tauri::{AppHandle, Manager};

use crate::owner::trust::TrustedHost;
use crate::owner::OwnerApi;

use super::link::{self, QrMatrix};

use haruspex_services::owner::guest;
pub use haruspex_services::owner::guest::{RemoteConfig, RemoteStatus, SessionInfo};

fn guests(app: &AppHandle) -> haruspex_core::http_api::Guests {
    app.state::<haruspex_core::http_api::AuthConfig>()
        .guests()
        .clone()
}

fn chat(app: &AppHandle) -> Arc<haruspex_core::chat::ChatTurnService> {
    app.state::<Arc<haruspex_core::chat::ChatTurnService>>()
        .inner()
        .clone()
}

fn status(app: &AppHandle) -> RemoteStatus {
    guest::status(&app.state::<OwnerApi>(), &guests(app))
}

/// Turn guest chat on with `config`, or leave it be when it already is.
async fn start(app: &AppHandle, config: RemoteConfig) -> Result<RemoteStatus, String> {
    guest::want(&app.state::<OwnerApi>(), Some(config))?;
    crate::net_commands::serve(app).await?;
    Ok(status(app))
}

/// Turn guest chat on if Settings has it on, from what is saved: for a start
/// with no window, where no page will ask for it. A window that opens later
/// asks again with the same settings, which changes nothing.
///
/// Does nothing when guest chat is off, or has no link yet: the token is
/// minted by Settings the first time it is turned on.
pub async fn start_from_settings(app: AppHandle) {
    let db = app.state::<crate::db::InstanceDb>().inner().clone();
    let Some(config) = guest::saved_config(&db).await else {
        return;
    };
    match start(&app, config).await {
        Ok(s) => log::info!("[remote] guest chat is on port {:?}", s.port),
        // A port already in use is the likely case, and it must not take the
        // app down with it: guest chat stays off until Settings is applied.
        Err(e) => log::warn!("[remote] guest chat did not start: {e}"),
    }
}

#[tauri::command]
pub async fn remote_start(app: AppHandle, config: RemoteConfig) -> Result<RemoteStatus, String> {
    start(&app, config).await
}

#[tauri::command]
pub async fn remote_stop(app: AppHandle) -> Result<RemoteStatus, String> {
    guest::want(&app.state::<OwnerApi>(), None)?;
    crate::net_commands::serve(&app).await?;
    Ok(status(&app))
}

#[tauri::command]
pub async fn remote_status(app: AppHandle) -> Result<RemoteStatus, String> {
    Ok(status(&app))
}

/// The address to hand out, or `None` on a machine with no route to a network.
/// The settings page says so plainly rather than showing `127.0.0.1`, which
/// would look like a working link and reach nobody.
#[tauri::command]
pub async fn remote_lan_address() -> Result<Option<String>, String> {
    Ok(link::lan_address().map(|ip| ip.to_string()))
}

/// The link as a QR code, because the guest is holding a phone and the token is
/// 32 characters of noise.
#[tauri::command]
pub async fn remote_link_qr(text: String) -> Result<QrMatrix, String> {
    link::qr_matrix(&text)
}

/// The computers Settings → Guest chat lets in without the link, and where
/// each was found.
#[tauri::command]
pub async fn remote_trusted_hosts(app: AppHandle) -> Result<Vec<TrustedHost>, String> {
    Ok(app.state::<OwnerApi>().guest_trust().resolve_all().await)
}

#[tauri::command]
pub async fn remote_sessions(app: AppHandle) -> Result<Vec<SessionInfo>, String> {
    Ok(guest::sessions(&guests(&app), &chat(&app)))
}

/// Stop one guest's turn and forget them; the link still lets them back in.
#[tauri::command]
pub async fn remote_disconnect(app: AppHandle, session_id: String) -> Result<(), String> {
    guest::disconnect(&guests(&app), &chat(&app), &session_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::remote::activity::GuestActivity;
    use serde_json::json;

    #[test]
    fn the_panel_is_told_what_a_guest_does_by_field_name() {
        // `src/lib/remote/activityEvents.ts` reads these payloads.
        let prompt = GuestActivity::Prompt {
            session_id: "s1".into(),
            label: Some("Dave".into()),
            prompt: "hi".into(),
            conversation_id: "guest-s1-0".into(),
            title: "Dave: hi".into(),
        };
        assert_eq!(
            serde_json::to_value(prompt).unwrap(),
            json!({
                "kind": "prompt",
                "sessionId": "s1",
                "label": "Dave",
                "prompt": "hi",
                "conversationId": "guest-s1-0",
                "title": "Dave: hi"
            })
        );
        let finished = GuestActivity::Finished {
            session_id: "s1".into(),
            failed: true,
            text: "no model".into(),
        };
        assert_eq!(
            serde_json::to_value(finished).unwrap(),
            json!({ "kind": "finished", "sessionId": "s1", "failed": true, "text": "no model" })
        );
    }
}
