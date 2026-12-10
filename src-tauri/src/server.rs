//! llama-server lives in `haruspex_services::server`; this adds the commands
//! and the app's [`LlamaHost`]: its window, its folders and its models.

pub use haruspex_services::server::*;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use log::warn;
use tauri::{AppHandle, Emitter, Manager};

use crate::models::ModelManager;

/// [`LlamaHost`] for the desktop app.
struct AppLlamaHost(AppHandle);

impl LlamaHost for AppLlamaHost {
    fn sidecars(&self) -> crate::sidecar_util::SidecarHost {
        crate::sidecar_util::sidecar_host(&self.0)
    }

    fn crash_log_dir(&self) -> Option<PathBuf> {
        crash_log_dir(&self.0)
    }

    fn emit(&self, event: &str, payload: serde_json::Value) {
        let _ = self.0.emit(event, payload);
    }

    fn find_mmproj(&self, model: &Path) -> Option<PathBuf> {
        self.0
            .try_state::<ModelManager>()
            .and_then(|mgr| mgr.find_mmproj_for_model(model))
    }

    fn find_mtp_draft(&self, model: &Path) -> Option<PathBuf> {
        self.0
            .try_state::<ModelManager>()
            .and_then(|mgr| mgr.find_mtp_draft_for_model(model))
    }

    fn active_model_path(&self, preferred: Option<&str>) -> Option<String> {
        self.0
            .try_state::<ModelManager>()
            .and_then(|mgr| mgr.active_model_path(preferred))
    }

    fn page_origin(&self) -> Option<String> {
        main_webview_origin(&self.0)
    }

    fn page_open(&self) -> bool {
        self.0.get_webview_window("main").is_some()
    }

    fn db(&self) -> Option<crate::db::Database> {
        self.0
            .try_state::<crate::db::Database>()
            .map(|db| db.inner().clone())
    }
}

/// The app's [`LlamaHost`].
pub fn llama_host(app: &AppHandle) -> Host {
    Arc::new(AppLlamaHost(app.clone()))
}

/// Where the crash log is kept: the platform log dir, else the app data dir.
/// Both are user-discoverable and survive a sidecar crash (the main app keeps
/// running).
fn crash_log_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_log_dir()
        .or_else(|_| app.path().app_data_dir())
        .ok()
}

/// The main webview's origin: read from the window when there is one, and
/// worked out from the app's configuration when there is not (a start into
/// the tray), so the server answers the page that opens later and no other.
fn main_webview_origin(app: &AppHandle) -> Option<String> {
    use tauri::Manager;
    let from_window = app
        .get_webview_window("main")
        .and_then(|w| w.url().ok())
        .and_then(|u| webview_origin(&u));
    let origin = from_window.or_else(|| expected_webview_origin(app));
    if origin.is_none() {
        warn!("Could not work out the main window's origin; llama-server CORS stays open");
    }
    origin
}

/// The origin the main window's page will have, for when no window is open
/// to ask: the dev server's in `tauri dev`, the platform's own in a built app.
fn expected_webview_origin(app: &AppHandle) -> Option<String> {
    let config = app.config();
    if tauri::is_dev() {
        return config.build.dev_url.as_ref().and_then(webview_origin);
    }
    let https = config
        .app
        .windows
        .iter()
        .find(|w| w.label == "main")
        .or_else(|| config.app.windows.first())
        .is_some_and(|w| w.use_https_scheme);
    let on_windows = cfg!(any(windows, target_os = "android"));
    Some(start_options::packaged_origin(on_windows, https).to_string())
}

// Tauri commands

// Each optional flag is its own IPC argument so the TS side can name them.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn start_server(
    app: AppHandle,
    state: tauri::State<'_, LlamaServer>,
    model_path: String,
    // Required: the TS caller always resolves this to `DEFAULT_CONTEXT_SIZE`
    // before invoking, so there's a single user-facing default (audit X4).
    ctx_size: u32,
    extra_args: Option<Vec<String>>,
    // The user's `mtpEnabled` preference. `None` (first-run setup, which
    // doesn't read settings) means "no objection" — the model's own capability
    // decides, which is the same answer the default preference gives.
    mtp: Option<bool>,
    // The user's "keep the vision projector in system RAM" preference.
    // `None` (first-run setup) means the default: projector on the GPU.
    mmproj_on_cpu: Option<bool>,
    // The user's "let models use system RAM" preference. `None` means off:
    // every layer pinned to VRAM.
    ram_offload: Option<bool>,
    // Concurrent streams, 1-4. `None` means 1.
    parallel: Option<u32>,
    // KV-cache quantization (`"q4_0"`, `"q8_0"`, `"f16"`). `None` means `"q8_0"`.
    kv_cache_quant: Option<String>,
) -> Result<(), String> {
    let defaults = StartOptions::default();
    let options = StartOptions {
        ctx_size,
        extra_args: extra_args.unwrap_or_default(),
        mtp: mtp.unwrap_or(defaults.mtp),
        mmproj_on_cpu: mmproj_on_cpu.unwrap_or(defaults.mmproj_on_cpu),
        ram_offload: ram_offload.unwrap_or(defaults.ram_offload),
        parallel: parallel.unwrap_or(defaults.parallel),
        kv_cache_quant: kv_cache_quant.unwrap_or(defaults.kv_cache_quant),
    };
    start_with_options(&llama_host(&app), &state, model_path, options).await
}

#[tauri::command]
pub fn get_llama_api_key() -> String {
    api_key().to_string()
}

#[tauri::command]
pub async fn stop_server(state: tauri::State<'_, LlamaServer>) -> Result<(), String> {
    state.stop().await
}

#[tauri::command]
pub async fn get_server_status(state: tauri::State<'_, LlamaServer>) -> Result<ServerStatus, ()> {
    Ok(state.get_status().await)
}

/// [`haruspex_services::server::auto_start_local_server_if_configured`] for
/// the app, at startup.
pub async fn auto_start_local_server_if_configured(app: AppHandle, db: crate::db::Database) {
    let Some(server) = app.try_state::<LlamaServer>() else {
        return;
    };
    haruspex_services::server::auto_start_local_server_if_configured(
        &llama_host(&app),
        &server,
        &db,
    )
    .await;
}

/// [`haruspex_services::server::restart_from_settings`] for the app.
pub async fn restart_from_settings(
    app: &AppHandle,
    db: &crate::db::Database,
) -> Result<Option<String>, String> {
    let server = app.state::<LlamaServer>();
    haruspex_services::server::restart_from_settings(&llama_host(app), &server, db).await
}

#[tauri::command]
pub async fn get_server_logs(state: tauri::State<'_, LlamaServer>) -> Result<Vec<String>, ()> {
    Ok(state.get_logs().await)
}

#[tauri::command]
pub async fn clear_server_logs(state: tauri::State<'_, LlamaServer>) -> Result<(), ()> {
    state.clear_logs().await;
    Ok(())
}

#[tauri::command]
pub async fn get_cpu_fallback_state(
    state: tauri::State<'_, LlamaServer>,
) -> Result<Option<GpuFallbackState>, ()> {
    Ok(state.get_cpu_fallback_state().await)
}

/// Read the persisted llama-server crash log (empty string if none yet).
#[tauri::command]
pub fn get_llama_crash_log(app: AppHandle) -> String {
    crash_telemetry::read(crash_log_dir(&app).as_deref())
}

/// Delete the persisted crash log.
#[tauri::command]
pub fn clear_llama_crash_log(app: AppHandle) {
    crash_telemetry::clear(crash_log_dir(&app).as_deref());
}
