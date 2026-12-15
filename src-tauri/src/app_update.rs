//! Updating the app in place, from the header's "Update" button.
//!
//! The window learns that a release is out from GitHub's API
//! (`src/lib/updates.ts`); this module is asked only then. It reads the
//! release's `latest.json` (written by the release workflow) through Tauri's
//! updater, which checks every download against the minisign key in
//! `tauri.conf.json` before it installs anything.
//!
//! Only an install that owns its own files updates itself: the NSIS and MSI
//! installers, the macOS `.app` and an AppImage. A deb or rpm belongs to the
//! package manager (the plugin would ask for a password and run `dpkg` or
//! `rpm`, and the AUR repackages the deb), and a dev build has no bundle at
//! all, so those keep the link to the release page.

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::utils::config::BundleType;
use tauri::utils::platform::bundle_type;
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::Mutex;

/// The update a check found, kept for `app_update_install`.
#[derive(Default)]
pub struct PendingUpdate(Mutex<Option<Update>>);

/// What `app_update_check` found.
#[derive(Serialize, Clone, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateOffer {
    pub version: String,
}

/// Progress of `app_update_install`.
#[derive(Serialize, Clone, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateProgress {
    /// Bytes downloaded so far.
    #[ts(type = "number")]
    pub downloaded: u64,
    /// The download's size, when the server says.
    #[ts(type = "number | null")]
    pub total: Option<u64>,
    /// The download is checked and the update is being installed.
    pub installing: bool,
}

/// Whether this install can replace itself. A debug build never does: on
/// macOS it reports itself as an `.app` too.
fn self_updating(bundle: Option<BundleType>) -> bool {
    !cfg!(debug_assertions)
        && matches!(
            bundle,
            Some(BundleType::Nsis | BundleType::Msi | BundleType::App | BundleType::AppImage)
        )
}

/// Asks the updater for a newer release this install can apply. `None` when
/// there is none, or when this install updates through its package manager.
#[tauri::command]
pub async fn app_update_check(app: AppHandle) -> Result<Option<AppUpdateOffer>, String> {
    if !self_updating(bundle_type()) {
        return Ok(None);
    }
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;
    let offer = update.as_ref().map(|u| AppUpdateOffer {
        version: u.version.clone(),
    });
    *app.state::<PendingUpdate>().0.lock().await = update;
    Ok(offer)
}

/// Downloads the update the last check found, installs it and restarts.
///
/// The app's own work stops before the installer runs: on Windows the
/// installer replaces files the sidecars hold open, and the updater exits the
/// process itself once the installer has started, without Tauri's exit events.
/// Elsewhere the files are replaced first and the restart runs the usual exit.
#[tauri::command]
pub async fn app_update_install(
    app: AppHandle,
    on_progress: Channel<AppUpdateProgress>,
) -> Result<(), String> {
    let Some(update) = app.state::<PendingUpdate>().0.lock().await.take() else {
        return Err("No update to install. Check again.".into());
    };
    let mut downloaded: u64 = 0;
    let bytes = update
        .download(
            |chunk, total| {
                downloaded += chunk as u64;
                let _ = on_progress.send(AppUpdateProgress {
                    downloaded,
                    total,
                    installing: false,
                });
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    let _ = on_progress.send(AppUpdateProgress {
        downloaded,
        total: Some(downloaded),
        installing: true,
    });
    log::info!("installing Haruspex {}", update.version);

    if cfg!(target_os = "windows") {
        crate::stop_app_work(&app).await;
    }
    // On Windows this does not return when the installer starts.
    let installed = tauri::async_runtime::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()));
    if let Err(e) = installed {
        log::error!("update failed: {e}");
        if cfg!(target_os = "windows") {
            // The sidecars are already stopped: start again on the old version.
            app.request_restart();
        }
        return Err(e);
    }
    app.request_restart();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(not(debug_assertions))]
    fn only_self_contained_installs_update_themselves() {
        assert!(self_updating(Some(BundleType::Nsis)));
        assert!(self_updating(Some(BundleType::Msi)));
        assert!(self_updating(Some(BundleType::App)));
        assert!(self_updating(Some(BundleType::AppImage)));
        assert!(!self_updating(Some(BundleType::Deb)));
        assert!(!self_updating(Some(BundleType::Rpm)));
        assert!(!self_updating(None));
    }

    #[test]
    fn a_debug_build_never_updates_itself() {
        if cfg!(debug_assertions) {
            assert!(!self_updating(Some(BundleType::App)));
        }
    }
}
