//! The IPC surface between the webview and the guest chat server.
//!
//! The window starts and stops the server when Settings → Guest chat changes
//! (it owns the settings, and mints the link's token), and reads who is
//! connected. Turns are not its business: [`super::turns`] runs them in
//! `haruspex-core`, and this module only tells the window what guests are
//! doing, for the panel in Settings.
//!
//! The server is also started here from the saved settings when the app
//! starts ([`start_from_settings`]), so guests are served with no window open.
//!
//! All of these are `async` deliberately: a synchronous `#[tauri::command]`
//! runs on the main thread, where any stall shows up as a frozen window. None
//! of these block, but the async form removes the question.

use std::sync::Arc;

use haruspex_core::settings::{get_section_value, SettingsSection};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::owner::trust::{OwnerAccess, TrustedHost};
use crate::tts::TtsEngine;

use super::link::{self, QrMatrix};
use super::relay::SessionInfo;
use super::server::{self, BoxFuture, RemoteConfig, RemoteStatus};
use super::turns::{GuestActivity, GuestSurface, GuestTurns};
use super::RemoteServer;

/// Emitted to the windows for each thing a guest's turn does, for Settings →
/// Guest chat's panel and the sidebar (`src/lib/remote/activityEvents.ts`).
pub const EVENT_ACTIVITY: &str = "remote://activity";

/// Where the link's token is kept in the secret store
/// (`src/lib/stores/remoteSecrets.ts`).
const TOKEN_SECRET: &str = "remote:token";

/// The port guest chat is served on when Settings has never named one.
const DEFAULT_PORT: u16 = 8787;

/// What guest turns need from the running app: the speech engine the owner's
/// own Listen button uses, and the windows to tell.
struct AppSurface(AppHandle);

impl GuestSurface for AppSurface {
    fn ensure_speech(&self) -> BoxFuture<Result<(), String>> {
        let app = self.0.clone();
        Box::pin(async move {
            let engine = app.state::<TtsEngine>();
            if engine.is_ready().await {
                return Ok(());
            }
            log::info!("[remote] starting the speech engine for a guest");
            engine
                .start_and_wait(&app)
                .await
                .map_err(|_| "the speech engine did not become ready".to_string())
        })
    }

    fn activity(&self, activity: GuestActivity) {
        // With no window open there is nobody to tell, which is not an error.
        let _ = self.0.emit(EVENT_ACTIVITY, activity);
    }
}

/// Start the server on `config`, or leave it be when it already runs on it.
async fn start(
    app: &AppHandle,
    state: &RemoteServer,
    config: RemoteConfig,
) -> Result<RemoteStatus, String> {
    // Who can connect, and the link address, change in place: no restart,
    // nobody dropped — unless the certificate has to grow to cover the name.
    state.trust().set(config.access.clone());
    // The owner API's certificate, made on first use if that has never run.
    let owner = app.state::<crate::owner::OwnerApi>();
    let remote_control = owner.extra_host();
    let extras: Vec<&str> = [&config.access.extra_host, &remote_control]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let identity = owner.certificate(&extras)?;
    if state.matches(&config) && state.status().fingerprint.as_ref() == Some(&identity.fingerprint)
    {
        return Ok(state.status());
    }
    // Stop first: rebinding the same port while the old listener holds it is
    // the obvious way for a port change to fail on the way back.
    state.shutdown().await;
    let tls = server::Tls {
        config: crate::owner::tls::server_config(&identity)?,
        fingerprint: identity.fingerprint,
    };
    let turns = Arc::new(GuestTurns::new(
        app.state::<Arc<haruspex_core::HaruspexCore>>()
            .inner()
            .clone(),
        app.state::<Arc<haruspex_core::chat::ChatTurnService>>()
            .inner()
            .clone(),
        state.relay(),
        Arc::new(AppSurface(app.clone())),
    ));
    let running = server::start(turns.clone(), state.relay(), state.trust(), config, tls).await?;
    state.install(running, turns);
    Ok(state.status())
}

/// The name in Settings → Guest chat → Link address, however it was typed
/// (`box.lan`, `https://box.lan:8787/`), or `None` when there is none.
fn link_host_name(raw: &str) -> Option<String> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let with_scheme = if text.contains("://") {
        text.to_string()
    } else {
        format!("https://{text}")
    };
    let host = url::Url::parse(&with_scheme).ok()?.host_str()?.to_string();
    let host = host.trim_end_matches('.');
    (!host.is_empty()).then(|| host.to_string())
}

/// What Settings → Guest chat asks for, read from the saved settings, with
/// `token` as the link's secret. `None` when guest chat is off.
fn config_from_settings(remote: &Value, token: String) -> Option<RemoteConfig> {
    if remote.get("remoteAccessEnabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let port = remote
        .get("remoteAccessPort")
        .and_then(Value::as_u64)
        .and_then(|port| u16::try_from(port).ok())
        .unwrap_or(DEFAULT_PORT);
    let access = OwnerAccess {
        mode: remote
            .get("remoteAccessMode")
            .cloned()
            .and_then(|mode| serde_json::from_value(mode).ok())
            .unwrap_or_default(),
        trusted_hosts: remote
            .get("remoteAccessTrustedHosts")
            .cloned()
            .and_then(|hosts| serde_json::from_value(hosts).ok())
            .unwrap_or_default(),
        extra_host: remote
            .get("remoteAccessLinkHost")
            .and_then(Value::as_str)
            .and_then(link_host_name),
        // Guests have no settings to change.
        trusted_settings: false,
    };
    Some(RemoteConfig {
        port,
        token,
        // The entire point is reaching this computer from another one.
        bind_all: true,
        access,
    })
}

/// Start guest chat if Settings has it on, from what is saved: for a start
/// with no window, where no page will ask for it. A window that opens later
/// asks again with the same settings, which changes nothing.
///
/// Does nothing when guest chat is off, or has no link yet: the token is
/// minted by Settings the first time it is turned on.
pub async fn start_from_settings(app: AppHandle) {
    let db = app.state::<crate::db::Database>().inner().clone();
    let remote = match get_section_value(&db, SettingsSection::Remote) {
        Ok(Some(remote)) => remote,
        Ok(None) => return,
        Err(e) => {
            log::warn!("[remote] could not read the guest chat settings: {e}");
            return;
        }
    };
    let stored = match crate::secrets::get(TOKEN_SECRET).await {
        Ok(stored) => stored,
        Err(e) => {
            log::warn!("[remote] could not read the guest link's token: {e}");
            None
        }
    };
    // Kept inline in the settings only where no secret store works.
    let token = stored
        .or_else(|| {
            remote
                .get("remoteAccessToken")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    if token.trim().is_empty() {
        return;
    }
    let Some(config) = config_from_settings(&remote, token) else {
        return;
    };
    let port = config.port;
    match start(&app, &app.state::<RemoteServer>(), config).await {
        Ok(_) => log::info!("[remote] guest chat is on port {port}"),
        // A port already in use is the likely case, and it must not take the
        // app down with it: guest chat stays off until Settings is applied.
        Err(e) => log::warn!("[remote] guest chat did not start: {e}"),
    }
}

#[tauri::command]
pub async fn remote_start(
    app: AppHandle,
    state: State<'_, RemoteServer>,
    config: RemoteConfig,
) -> Result<RemoteStatus, String> {
    start(&app, &state, config).await
}

#[tauri::command]
pub async fn remote_stop(state: State<'_, RemoteServer>) -> Result<RemoteStatus, String> {
    state.shutdown().await;
    Ok(state.status())
}

#[tauri::command]
pub async fn remote_status(state: State<'_, RemoteServer>) -> Result<RemoteStatus, String> {
    Ok(state.status())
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
pub async fn remote_trusted_hosts(
    state: State<'_, RemoteServer>,
) -> Result<Vec<TrustedHost>, String> {
    Ok(state.trust().resolve_all().await)
}

#[tauri::command]
pub async fn remote_sessions(state: State<'_, RemoteServer>) -> Result<Vec<SessionInfo>, String> {
    Ok(state.relay().sessions())
}

/// Throw one guest off without disturbing anyone else.
#[tauri::command]
pub async fn remote_disconnect(
    state: State<'_, RemoteServer>,
    session_id: String,
) -> Result<(), String> {
    if let Some(turn_id) = state.relay().disconnect(&session_id) {
        state.cancel_turn(&turn_id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::trust::AccessMode;
    use serde_json::json;

    #[test]
    fn a_link_address_is_read_however_it_was_typed() {
        assert_eq!(link_host_name("box.lan").as_deref(), Some("box.lan"));
        assert_eq!(
            link_host_name(" https://box.lan:8787/ ").as_deref(),
            Some("box.lan")
        );
        assert_eq!(link_host_name("box.lan.").as_deref(), Some("box.lan"));
        assert_eq!(link_host_name(""), None);
        assert_eq!(link_host_name("not a host"), None);
    }

    #[test]
    fn guest_chat_starts_from_the_saved_settings_only_when_it_is_on() {
        let saved = json!({
            "remoteAccessEnabled": true,
            "remoteAccessPort": 9000,
            "remoteAccessMode": "trusted",
            "remoteAccessTrustedHosts": ["phone.lan"],
            "remoteAccessLinkHost": "https://box.lan:9000/"
        });
        let config = config_from_settings(&saved, "tok".into()).unwrap();
        assert_eq!(config.port, 9000);
        assert_eq!(config.token, "tok");
        assert!(config.bind_all);
        assert_eq!(config.access.mode, AccessMode::Trusted);
        assert_eq!(config.access.trusted_hosts, ["phone.lan"]);
        assert_eq!(config.access.extra_host.as_deref(), Some("box.lan"));
        assert!(!config.access.trusted_settings);

        // Never saved: the defaults Settings shows.
        let bare =
            config_from_settings(&json!({ "remoteAccessEnabled": true }), "tok".into()).unwrap();
        assert_eq!(bare.port, 8787);
        assert_eq!(bare.access.mode, AccessMode::Tokens);

        assert!(
            config_from_settings(&json!({ "remoteAccessEnabled": false }), "t".into()).is_none()
        );
        assert!(config_from_settings(&json!({}), "t".into()).is_none());
    }

    #[test]
    fn the_panel_is_told_what_a_guest_does_by_field_name() {
        // `src/lib/remote/activityEvents.ts` reads these payloads.
        let prompt = GuestActivity::Prompt {
            session_id: "s1".into(),
            label: Some("Dave".into()),
            prompt: "hi".into(),
            conversation_id: "remote-s1".into(),
            title: "Dave: hi".into(),
        };
        assert_eq!(
            serde_json::to_value(prompt).unwrap(),
            json!({
                "kind": "prompt",
                "sessionId": "s1",
                "label": "Dave",
                "prompt": "hi",
                "conversationId": "remote-s1",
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
