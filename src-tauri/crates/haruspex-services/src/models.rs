//! The app's models: [`haruspex_core::models`] with its downloads going
//! through Settings → Network's proxy and reporting to a progress sink, and
//! the speech models' downloads. The app's `models` adds the Tauri commands.

pub use crate::whisper::WHISPER_VIDEO_MODEL;
use haruspex_core::events::EventBus;
pub use haruspex_core::models::{
    context_ceiling_for, context_ceiling_for_model, context_if_fits, expert_offload_context,
    fit_options, imported_model_info, ram_offload_budget, ram_offload_context,
    recommended_context_for, wizard_mtp_for, ActiveDownload, DownloadProgress, FitOptions,
    ModelInfo, ProgressSink, VerifiedFile, MIN_CONTEXT,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

pub struct ModelManager {
    core: haruspex_core::models::ModelManager,
    proxy: Arc<Mutex<Option<crate::proxy::ProxyConfig>>>,
}

impl ModelManager {
    /// The models in `<data_dir>/models/`, announcing on `bus`.
    pub fn new_in(data_dir: &Path, bus: EventBus) -> Self {
        Self {
            core: haruspex_core::models::ModelManager::new(data_dir.join("models"), bus),
            proxy: Arc::new(Mutex::new(None)),
        }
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

    pub async fn download_model(
        &self,
        sink: ProgressSink<'_>,
        model_id: &str,
    ) -> Result<PathBuf, String> {
        let client = self.build_client().await?;
        self.core
            .download_model(&client, Some(sink), model_id)
            .await
    }

    pub async fn download_set(
        &self,
        sink: ProgressSink<'_>,
        key: &str,
        proxy: Option<crate::proxy::ProxyConfig>,
        files: &[VerifiedFile<'_>],
    ) -> Result<(), String> {
        self.set_proxy(proxy).await;
        let client = self.build_client().await?;
        self.core
            .download_set(&client, Some(sink), key, files)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn download_to_partial(
        &self,
        sink: ProgressSink<'_>,
        url: &str,
        partial_path: &Path,
        final_path: &Path,
        expected_size: u64,
        stage_label: &str,
        sha_check: Option<(&str, &str)>,
    ) -> Result<(), String> {
        let client = self.build_client().await?;
        self.core
            .download_to_partial(
                &client,
                Some(sink),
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

/// Whether the setup wizard leaves MTP on for `model_id` at `context_size`
/// on a GPU with `vram_mb`; on when the memory is unknown. See
/// [`wizard_mtp_for`].
pub fn models_wizard_mtp(model_id: &str, vram_mb: Option<u64>, context_size: u32) -> bool {
    vram_mb.is_none_or(|mb| wizard_mtp_for(model_id, mb * 1024 * 1024, context_size))
}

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
pub fn context_fit_ceiling(
    state: &ModelManager,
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
    if let Some(ceiling) = context_ceiling_for(&registry_id(&model_id), vram_bytes, opts) {
        return Some(ceiling);
    }
    let imported_path = state.models_dir().join(format!("{model_id}.gguf"));
    if imported_path.is_file() {
        let info = imported_model_info(&imported_path);
        return context_ceiling_for_model(&info, vram_bytes, opts);
    }
    None
}

/// The context registry model `model_id` gets on a GPU with `vram_mb` once
/// its experts may use this machine's system RAM, when VRAM alone gives it
/// less; `None` when it doesn't need system RAM. See [`ram_offload_context`].
pub fn models_ram_offload_context(
    model_id: &str,
    vram_mb: Option<u64>,
    mtp: Option<bool>,
    mmproj_on_cpu: Option<bool>,
    parallel: Option<u32>,
    kv_cache_quant: Option<String>,
) -> Option<u32> {
    let opts = fit_options(mtp, mmproj_on_cpu, Some(true), parallel, kv_cache_quant);
    ram_offload_context(
        &registry_id(model_id),
        vram_mb? * 1024 * 1024,
        opts.ram_budget_bytes,
        opts,
    )
}

/// The registry id of `name`, which the window gives as the active model's
/// file name less `.gguf`: for a model split in parts that is the first
/// part's name (`…-00001-of-00002`), not its id. Anything else as it is.
fn registry_id(name: &str) -> String {
    let file = format!("{name}.gguf");
    haruspex_core::models::model_registry()
        .into_iter()
        .find(|m| m.id == name || m.filename == file)
        .map_or_else(|| name.to_string(), |m| m.id)
}

pub fn download_status(state: &ModelManager) -> Option<String> {
    state.active_download()
}

pub async fn import_model(state: &ModelManager, path: String) -> Result<ModelInfo, String> {
    state.import_model(&path).await
}

pub fn get_models_dir(state: &ModelManager) -> String {
    state.models_dir().to_string_lossy().to_string()
}

pub async fn has_any_model(state: &ModelManager) -> bool {
    let _ = state.ensure_models_dir().await;
    state.find_any_model().is_some()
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

pub fn get_active_model_path(
    state: &ModelManager,
    preferred_filename: Option<String>,
) -> Option<String> {
    state.active_model_path(preferred_filename.as_deref())
}

pub async fn delete_model(state: &ModelManager, filename: String) -> Result<(), String> {
    state.delete_model(&filename).await
}

/// A speech model's file. The URL names the Hugging Face commit that holds
/// the file `sha256` describes, so a re-upload under the same name on `main`
/// cannot make a shipped hash stale (#1649, #1654).
pub struct SpeechDownload {
    pub url: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

/// Speech-to-text for the mic button.
pub const WHISPER_BASE: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en.bin",
    size_bytes: 147_964_211,
    sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
};

/// The video tools' transcription model.
pub const WHISPER_VIDEO: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
    size_bytes: 1_624_555_275,
    sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
};

/// The speech detector the video tools run before transcribing.
pub const WHISPER_VAD: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v6.2.0.bin",
    size_bytes: 885_098,
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
};

/// Tells a finished sentence from a pause ([`crate::voice::turn`]).
pub const TURN_MODEL: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/pipecat-ai/smart-turn-v3/resolve/f766f81d3cfdf7737ac64aad813d91bbfd56bf93/smart-turn-v3.2-cpu.onnx",
    size_bytes: 8_679_182,
    sha256: "2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f",
};

pub fn get_whisper_model_path(state: &ModelManager) -> Option<String> {
    let path = state.models_dir().join("whisper").join("ggml-base.en.bin");
    path.exists().then(|| path.to_string_lossy().to_string())
}

pub fn whisper_video_model_path(state: &ModelManager) -> Option<String> {
    let path = state.models_dir().join("whisper").join(WHISPER_VIDEO_MODEL);
    path.exists().then(|| path.to_string_lossy().to_string())
}

pub const WHISPER_VAD_MODEL: &str = "ggml-silero-v6.2.0.bin";

pub fn whisper_vad_model_path(state: &ModelManager) -> Option<String> {
    let path = state.models_dir().join("whisper").join(WHISPER_VAD_MODEL);
    path.exists().then(|| path.to_string_lossy().to_string())
}

pub const TURN_MODEL_FILE: &str = "smart-turn-v3.2-cpu.onnx";

pub fn voice_turn_model_path(state: &ModelManager) -> Option<String> {
    let path = state.models_dir().join("voice").join(TURN_MODEL_FILE);
    path.exists().then(|| path.to_string_lossy().to_string())
}

/// Download the turn detector into `<models>/voice/`, unless it is there;
/// its path.
pub async fn voice_turn_model_download(
    models: &ModelManager,
    sink: ProgressSink<'_>,
) -> Result<String, String> {
    let labels = (
        "Downloading the turn detector",
        "Verifying the turn detector",
    );
    download_speech(models, sink, "voice", TURN_MODEL_FILE, &TURN_MODEL, labels).await
}

/// Download whisper file `name` (`d`) into `<models>/whisper/`, unless it
/// is there; its path. `labels` name the download and its check.
pub async fn download_whisper(
    models: &ModelManager,
    sink: ProgressSink<'_>,
    name: &str,
    d: &SpeechDownload,
    labels: (&str, &str),
) -> Result<String, String> {
    download_speech(models, sink, "whisper", name, d, labels).await
}

/// [`download_whisper`], into `<models>/<folder>/`.
async fn download_speech(
    models: &ModelManager,
    sink: ProgressSink<'_>,
    folder: &str,
    name: &str,
    d: &SpeechDownload,
    labels: (&str, &str),
) -> Result<String, String> {
    let dir = models.models_dir().join(folder);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Failed to create the {folder} models folder: {e}"))?;
    let final_path = dir.join(name);
    if final_path.exists() {
        return Ok(final_path.to_string_lossy().to_string());
    }
    let partial_path = dir.join(format!("{name}.partial"));
    models.reset_cancel().await;
    models
        .download_to_partial(
            sink,
            d.url,
            &partial_path,
            &final_path,
            d.size_bytes,
            labels.0,
            Some((d.sha256, labels.1)),
        )
        .await?;
    Ok(final_path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEECH_DOWNLOADS: [&SpeechDownload; 4] =
        [&WHISPER_BASE, &WHISPER_VIDEO, &WHISPER_VAD, &TURN_MODEL];

    /// The window names a split model by its first part's file name.
    #[test]
    fn a_split_model_is_found_by_its_first_part() {
        let part = "Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00001-of-00002";
        assert_eq!(registry_id(part), "Qwen4-35B-A3B-GSQ-RCO-IQ2_S");
        assert_eq!(registry_id("my-import"), "my-import");
    }

    /// Every speech download names the commit its hash was read from
    /// (#1654), and saves under the name the app looks for.
    #[test]
    fn speech_urls_pin_a_revision() {
        for d in SPEECH_DOWNLOADS {
            crate::registry_check::assert_pins_a_revision(d.url);
            assert_eq!(d.sha256.len(), 64, "{}", d.url);
        }
        assert!(WHISPER_BASE.url.ends_with("/ggml-base.en.bin"));
        assert!(WHISPER_VIDEO
            .url
            .ends_with(&format!("/{WHISPER_VIDEO_MODEL}")));
        assert!(WHISPER_VAD.url.ends_with(&format!("/{WHISPER_VAD_MODEL}")));
        assert!(TURN_MODEL.url.ends_with(&format!("/{TURN_MODEL_FILE}")));
    }

    /// Every speech download still exists upstream at the declared size and
    /// hash. Network-dependent, so `#[ignore]`d: the `Model registry drift`
    /// workflow runs it nightly with `-- --ignored registry_urls`.
    #[tokio::test]
    #[ignore]
    async fn speech_registry_urls_resolve_at_the_declared_size() {
        let targets: Vec<(&str, u64, &str)> = SPEECH_DOWNLOADS
            .iter()
            .map(|d| (d.url, d.size_bytes, d.sha256))
            .collect();
        let failures = crate::registry_check::hf_drift(&targets).await;
        assert!(
            failures.is_empty(),
            "registry drift:\n  {}",
            failures.join("\n  ")
        );
    }
}
