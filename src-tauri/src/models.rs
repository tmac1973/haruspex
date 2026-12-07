//! Thin Tauri wrapper around [`haruspex_core::models`].
//!
//! Keeps Tauri `#[tauri::command]` bindings, `AppHandle` path resolution,
//! `"download-progress"` window event emission, and app proxy client wiring
//! outside `haruspex-core`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use log::info;
use tauri::{AppHandle, Emitter, Manager};
use tokio::fs;
use tokio::sync::Mutex;

use haruspex_core::events::EventBus;
pub use haruspex_core::models::{
    context_ceiling_for, context_ceiling_for_model, context_if_fits, expert_offload_context,
    fit_options, imported_model_info, mtp_source_for, ram_offload_budget, recommended_context_for,
    ActiveDownload, DownloadProgress, FitOptions, KvCacheQuant, ModelInfo, MtpSource, VerifiedFile,
    CONTEXT_LADDER, MIN_CONTEXT,
};

pub struct ModelManager {
    core: haruspex_core::models::ModelManager,
    proxy: Arc<Mutex<Option<crate::proxy::ProxyConfig>>>,
}

impl ModelManager {
    pub fn with_bus(app: &AppHandle, bus: EventBus) -> Result<Self, String> {
        let models_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to resolve app data dir: {e}"))?
            .join("models");
        Ok(Self {
            core: haruspex_core::models::ModelManager::new(models_dir, bus),
            proxy: Arc::new(Mutex::new(None)),
        })
    }

    async fn build_client(&self) -> Result<reqwest::Client, String> {
        crate::proxy::apply_proxy(reqwest::Client::builder(), self.proxy.lock().await.as_ref())?
            .build()
            .map_err(|e| format!("Failed to create HTTP client: {e}"))
    }

    pub fn begin_download(&self, key: &str) -> Result<ActiveDownload, String> {
        self.core.begin_download(key)
    }

    pub fn active_download(&self) -> Option<String> {
        self.core.active_download()
    }

    pub fn models_dir(&self) -> &Path {
        self.core.models_dir()
    }

    pub async fn ensure_models_dir(&self) -> Result<(), String> {
        self.core.ensure_models_dir().await
    }

    pub async fn list_models(&self) -> Vec<ModelInfo> {
        self.core.list_models().await
    }

    pub fn find_any_model(&self) -> Option<PathBuf> {
        self.core.find_any_model()
    }

    pub fn find_mmproj_for_model(&self, model_path: &Path) -> Option<PathBuf> {
        self.core.find_mmproj_for_model(model_path)
    }

    pub fn find_mtp_draft_for_model(&self, model_path: &Path) -> Option<PathBuf> {
        self.core.find_mtp_draft_for_model(model_path)
    }

    pub async fn set_proxy(&self, proxy: Option<crate::proxy::ProxyConfig>) {
        *self.proxy.lock().await = proxy;
    }

    pub async fn reset_cancel(&self) {
        self.core.reset_cancel().await;
    }

    pub async fn cancel_download(&self) {
        self.core.cancel_download().await;
    }

    pub async fn import_model(&self, source_path: &str) -> Result<ModelInfo, String> {
        self.core.import_model(source_path).await
    }

    pub async fn delete_model(&self, filename: &str) -> Result<(), String> {
        self.core.delete_model(filename).await
    }

    pub async fn download_model(&self, app: &AppHandle, model_id: &str) -> Result<PathBuf, String> {
        let client = self.build_client().await?;
        let app_clone = app.clone();
        let sink = move |p: DownloadProgress| {
            let _ = app_clone.emit("download-progress", p);
        };
        self.core
            .download_model(&client, Some(&sink), model_id)
            .await
    }

    pub async fn download_set(
        &self,
        app: &AppHandle,
        key: &str,
        proxy: Option<crate::proxy::ProxyConfig>,
        files: &[VerifiedFile<'_>],
    ) -> Result<(), String> {
        self.set_proxy(proxy).await;
        let client = self.build_client().await?;
        let app_clone = app.clone();
        let sink = move |p: DownloadProgress| {
            let _ = app_clone.emit("download-progress", p);
        };
        self.core
            .download_set(&client, Some(&sink), key, files)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_to_partial(
        &self,
        app: &AppHandle,
        url: &str,
        partial_path: &Path,
        final_path: &Path,
        expected_size: u64,
        stage_label: &str,
        sha_check: Option<(&str, &str)>,
    ) -> Result<(), String> {
        let client = self.build_client().await?;
        let app_clone = app.clone();
        let sink = move |p: DownloadProgress| {
            let _ = app_clone.emit("download-progress", p);
        };
        self.core
            .download_to_partial(
                &client,
                Some(&sink),
                url,
                partial_path,
                final_path,
                expected_size,
                stage_label,
                sha_check,
            )
            .await
    }
}

// Tauri commands

#[tauri::command]
pub async fn list_models(state: tauri::State<'_, ModelManager>) -> Result<Vec<ModelInfo>, ()> {
    Ok(state.list_models().await)
}

#[tauri::command]
pub fn recommended_context_size(
    model_id: String,
    vram_mb: Option<u64>,
    mtp: Option<bool>,
    mmproj_on_cpu: Option<bool>,
    ram_offload: Option<bool>,
    parallel: Option<u32>,
    kv_cache_quant: Option<String>,
) -> u32 {
    let opts = fit_options(mtp, mmproj_on_cpu, ram_offload, parallel, kv_cache_quant);
    match vram_mb {
        Some(mb) => recommended_context_for(&model_id, mb * 1024 * 1024, opts),
        None => MIN_CONTEXT,
    }
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn context_fit_ceiling(
    state: tauri::State<'_, ModelManager>,
    model_id: String,
    vram_mb: Option<u64>,
    mtp: Option<bool>,
    mmproj_on_cpu: Option<bool>,
    ram_offload: Option<bool>,
    parallel: Option<u32>,
    kv_cache_quant: Option<String>,
) -> Option<u32> {
    let opts = fit_options(mtp, mmproj_on_cpu, ram_offload, parallel, kv_cache_quant);
    let vram_bytes = vram_mb? * 1024 * 1024;
    if let Some(ceiling) = context_ceiling_for(&model_id, vram_bytes, opts) {
        return Some(ceiling);
    }
    let imported_path = state.models_dir().join(format!("{model_id}.gguf"));
    if imported_path.is_file() {
        let info = imported_model_info(&imported_path);
        return context_ceiling_for_model(&info, vram_bytes, opts);
    }
    None
}

#[tauri::command]
pub async fn download_model(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    model_id: String,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<String, String> {
    let _slot = state.begin_download(&format!("llm:{model_id}"))?;
    state.set_proxy(proxy).await;
    let path = state.download_model(&app, &model_id).await?;
    Ok(path.to_string_lossy().to_string())
}

#[tauri::command]
pub fn download_status(state: tauri::State<'_, ModelManager>) -> Option<String> {
    state.active_download()
}

#[tauri::command]
pub async fn cancel_download(state: tauri::State<'_, ModelManager>) -> Result<(), ()> {
    state.cancel_download().await;
    Ok(())
}

#[tauri::command]
pub async fn import_model(
    state: tauri::State<'_, ModelManager>,
    path: String,
) -> Result<ModelInfo, String> {
    state.import_model(&path).await
}

#[tauri::command]
pub fn get_models_dir(state: tauri::State<'_, ModelManager>) -> String {
    state.models_dir().to_string_lossy().to_string()
}

#[tauri::command]
pub async fn has_any_model(state: tauri::State<'_, ModelManager>) -> Result<bool, ()> {
    let _ = state.ensure_models_dir().await;
    Ok(state.find_any_model().is_some())
}

impl ModelManager {
    /// The model to start: `preferred` (the one the user last made active)
    /// when it is still on disk, else any installed model.
    pub fn active_model_path(&self, preferred: Option<&str>) -> Option<String> {
        if let Some(name) = preferred.filter(|s| !s.is_empty()) {
            let path = self.models_dir().join(name);
            if path.exists() {
                return Some(path.to_string_lossy().to_string());
            }
        }
        self.find_any_model()
            .map(|p| p.to_string_lossy().to_string())
    }
}

#[tauri::command]
pub fn get_active_model_path(
    state: tauri::State<'_, ModelManager>,
    preferred_filename: Option<String>,
) -> Option<String> {
    state.active_model_path(preferred_filename.as_deref())
}

#[tauri::command]
pub async fn delete_model(
    state: tauri::State<'_, ModelManager>,
    filename: String,
) -> Result<(), String> {
    state.delete_model(&filename).await
}

/// A whisper.cpp download. The URL names the Hugging Face commit that holds
/// the file `sha256` describes, so a re-upload under the same name on `main`
/// cannot make a shipped hash stale (#1649, #1654).
pub struct WhisperDownload {
    pub url: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

/// Speech-to-text for the mic button.
pub const WHISPER_BASE: WhisperDownload = WhisperDownload {
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en.bin",
    size_bytes: 147_964_211,
    sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
};

/// The video tools' transcription model.
pub const WHISPER_VIDEO: WhisperDownload = WhisperDownload {
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
    size_bytes: 1_624_555_275,
    sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
};

/// The speech detector the video tools run before transcribing.
pub const WHISPER_VAD: WhisperDownload = WhisperDownload {
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v6.2.0.bin",
    size_bytes: 885_098,
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
};

#[tauri::command]
pub fn get_whisper_model_path(state: tauri::State<'_, ModelManager>) -> Option<String> {
    let path = state.models_dir().join("whisper").join("ggml-base.en.bin");
    path.exists().then(|| path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn download_whisper_model(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
) -> Result<String, String> {
    let whisper_dir = state.models_dir().join("whisper");
    fs::create_dir_all(&whisper_dir)
        .await
        .map_err(|e| format!("Failed to create whisper dir: {}", e))?;

    let final_path = whisper_dir.join("ggml-base.en.bin");
    if final_path.exists() {
        return Ok(final_path.to_string_lossy().to_string());
    }

    let partial_path = whisper_dir.join("ggml-base.en.bin.partial");

    state.reset_cancel().await;
    state
        .download_to_partial(
            &app,
            WHISPER_BASE.url,
            &partial_path,
            &final_path,
            WHISPER_BASE.size_bytes,
            "Downloading speech model",
            Some((WHISPER_BASE.sha256, "Verifying speech model")),
        )
        .await?;

    info!("Whisper model downloaded successfully");
    Ok(final_path.to_string_lossy().to_string())
}

pub const WHISPER_VIDEO_MODEL: &str = "ggml-large-v3-turbo.bin";

#[tauri::command]
pub fn whisper_video_model_path(state: tauri::State<'_, ModelManager>) -> Option<String> {
    let path = state.models_dir().join("whisper").join(WHISPER_VIDEO_MODEL);
    path.exists().then(|| path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn whisper_video_model_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
) -> Result<String, String> {
    let whisper_dir = state.models_dir().join("whisper");
    fs::create_dir_all(&whisper_dir)
        .await
        .map_err(|e| format!("Failed to create whisper dir: {}", e))?;
    let final_path = whisper_dir.join(WHISPER_VIDEO_MODEL);
    if final_path.exists() {
        return Ok(final_path.to_string_lossy().to_string());
    }
    let partial_path = whisper_dir.join(format!("{WHISPER_VIDEO_MODEL}.partial"));
    state.reset_cancel().await;
    state
        .download_to_partial(
            &app,
            WHISPER_VIDEO.url,
            &partial_path,
            &final_path,
            WHISPER_VIDEO.size_bytes,
            "Downloading the transcription model",
            Some((WHISPER_VIDEO.sha256, "Verifying the transcription model")),
        )
        .await?;
    info!("Video whisper model downloaded");
    Ok(final_path.to_string_lossy().to_string())
}

pub const WHISPER_VAD_MODEL: &str = "ggml-silero-v6.2.0.bin";

#[tauri::command]
pub fn whisper_vad_model_path(state: tauri::State<'_, ModelManager>) -> Option<String> {
    let path = state.models_dir().join("whisper").join(WHISPER_VAD_MODEL);
    path.exists().then(|| path.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn whisper_vad_model_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
) -> Result<String, String> {
    let whisper_dir = state.models_dir().join("whisper");
    fs::create_dir_all(&whisper_dir)
        .await
        .map_err(|e| format!("Failed to create whisper dir: {}", e))?;
    let final_path = whisper_dir.join(WHISPER_VAD_MODEL);
    if final_path.exists() {
        return Ok(final_path.to_string_lossy().to_string());
    }
    let partial_path = whisper_dir.join(format!("{WHISPER_VAD_MODEL}.partial"));
    state.reset_cancel().await;
    state
        .download_to_partial(
            &app,
            WHISPER_VAD.url,
            &partial_path,
            &final_path,
            WHISPER_VAD.size_bytes,
            "Downloading the speech detector",
            Some((WHISPER_VAD.sha256, "Verifying the speech detector")),
        )
        .await?;
    info!("Whisper VAD model downloaded");
    Ok(final_path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHISPER_DOWNLOADS: [&WhisperDownload; 3] = [&WHISPER_BASE, &WHISPER_VIDEO, &WHISPER_VAD];

    /// Every whisper download names the commit its hash was read from
    /// (#1654), and saves under the name the app looks for.
    #[test]
    fn whisper_urls_pin_a_revision() {
        for d in WHISPER_DOWNLOADS {
            crate::test_util::assert_pins_a_revision(d.url);
            assert_eq!(d.sha256.len(), 64, "{}", d.url);
        }
        assert!(WHISPER_BASE.url.ends_with("/ggml-base.en.bin"));
        assert!(WHISPER_VIDEO
            .url
            .ends_with(&format!("/{WHISPER_VIDEO_MODEL}")));
        assert!(WHISPER_VAD.url.ends_with(&format!("/{WHISPER_VAD_MODEL}")));
    }

    /// Every whisper download still exists upstream at the declared size and
    /// hash. Network-dependent, so `#[ignore]`d: the `Model registry drift`
    /// workflow runs it nightly with `-- --ignored registry_urls`.
    #[tokio::test]
    #[ignore]
    async fn whisper_registry_urls_resolve_at_the_declared_size() {
        let targets: Vec<(&str, u64, &str)> = WHISPER_DOWNLOADS
            .iter()
            .map(|d| (d.url, d.size_bytes, d.sha256))
            .collect();
        let failures = crate::test_util::hf_drift(&targets).await;
        assert!(
            failures.is_empty(),
            "registry drift:\n  {}",
            failures.join("\n  ")
        );
    }
}
