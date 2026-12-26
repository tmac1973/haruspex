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
use serde::{Deserialize, Serialize};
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
#[derive(Clone, Copy)]
pub struct SpeechDownload {
    pub url: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

/// What the video tools, the cameras and saved voices hear with until
/// large-v3-turbo is downloaded.
pub const WHISPER_BASE: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en.bin",
    size_bytes: 147_964_211,
    sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
};

/// The video tools' transcription model, and voice input's for the languages
/// Cohere's Nano doesn't know.
pub const WHISPER_VIDEO: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
    size_bytes: 1_624_555_275,
    sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
};

/// The speech detector voice input's whisper runs before transcribing.
pub const WHISPER_VAD: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v6.2.0.bin",
    size_bytes: 885_098,
    sha256: "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
};

/// Cohere Transcribe 2 Nano (Apache 2.0), which hears voice input
/// ([`crate::stt`]): the model that writes.
pub const NANO_MODEL: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF/resolve/b136349f147af4160b079e667e00601eda37a4a8/cohere-transcribe-2.0-nano-Q8_0.gguf",
    size_bytes: 89_564_544,
    sha256: "f74c2d3aad7fd4d21a35d4f073c52f773174f23f08e45714310defbc5ca711b7",
};

/// The part of Cohere's Nano that listens.
pub const NANO_MMPROJ: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF/resolve/b136349f147af4160b079e667e00601eda37a4a8/mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf",
    size_bytes: 383_457_888,
    sha256: "8d63b09ac86cea21f190e35a3e7dabd0a1357499590fa9c7984c6e72c51ef90c",
};

/// Kyutai's Pocket TTS (CC BY 4.0), which speaks conversations
/// ([`crate::pocket_tts`]): the English model that can't copy a voice.
pub const POCKET_MODEL: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/kyutai/pocket-tts-without-voice-cloning/resolve/a7056f505a4a8ca72d8b5fb1440071d6f1a35739/languages/english/model.safetensors",
    size_bytes: 219_029_196,
    sha256: "4c56cbd171c63e8a26ea61f5d48b8a0cd8f3c51f4652c0ab9a19bfcced8c931d",
};

pub const POCKET_TOKENIZER: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/kyutai/pocket-tts-without-voice-cloning/resolve/00eac05ed3d16bdc3f6b5d598874019c34a89214/languages/english/tokenizer.json",
    size_bytes: 245_020,
    sha256: "f498428e1eafee50492f7be13dc9bfafcfc12e508cd0eb1b01c92ecd5d8c6687",
};

/// Kyutai's voices whose recordings allow any use: CC BY 4.0, and CC0 for
/// Bill and Caro.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum PresetVoice {
    Alba,
    #[default]
    Anna,
    Azelma,
    Charles,
    Eponine,
    Bill,
    Caro,
}

macro_rules! pocket_voice {
    ($file:literal, $size:literal, $sha256:literal) => {
        SpeechDownload {
            url: concat!(
                "https://huggingface.co/kyutai/pocket-tts-without-voice-cloning/resolve/a3055dcb533cf2ec90458008a01e7cef550bae2a/languages/english/embeddings/",
                $file,
                ".safetensors"
            ),
            size_bytes: $size,
            sha256: $sha256,
        }
    };
}

impl PresetVoice {
    pub const ALL: [Self; 7] = [
        Self::Alba,
        Self::Anna,
        Self::Azelma,
        Self::Charles,
        Self::Eponine,
        Self::Bill,
        Self::Caro,
    ];

    /// The name that a setting has for it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Alba => "alba",
            Self::Anna => "anna",
            Self::Azelma => "azelma",
            Self::Charles => "charles",
            Self::Eponine => "eponine",
            Self::Bill => "bill",
            Self::Caro => "caro",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.name() == name)
    }

    fn file_name(self) -> String {
        format!("{}.safetensors", self.name())
    }

    pub const fn download(self) -> SpeechDownload {
        match self {
            Self::Alba => pocket_voice!(
                "alba",
                6_244_152,
                "4206b7194018c7e345e5cfd99f147caad36285df858ea153d0188c40d9f261e5"
            ),
            Self::Anna => pocket_voice!(
                "anna",
                7_620_408,
                "4f1a928fc92ae04367324cc5d880745c1e6680bd56bf99e5d26a1e80c2cff421"
            ),
            Self::Azelma => pocket_voice!(
                "azelma",
                7_178_040,
                "cc09e106a1acf5fe0b4c5de61b2b7686080b7bab853f9c11bfef219801bf3126"
            ),
            Self::Charles => pocket_voice!(
                "charles",
                6_195_000,
                "21806203b56a8ee954b66a33fcdea636c67cd54760f20f12f7586062d9455337"
            ),
            Self::Eponine => pocket_voice!(
                "eponine",
                6_932_280,
                "897d1d697e433f4ac1f0a8957fd2d69b073e316935c681fe488a7bf63a2b9a7b"
            ),
            Self::Bill => pocket_voice!(
                "bill_boerst",
                6_539_064,
                "063b245f60f682a2403e4c61d2e8754e0a2916d75b2cd515cc97355a9e7a10a8"
            ),
            Self::Caro => pocket_voice!(
                "caro_davy",
                5_064_504,
                "971a47f7e655e4e377915b2862f2b1242aa4f27659ed936c85387bc2dfe17595"
            ),
        }
    }
}

/// Tells a finished sentence from a pause ([`crate::voice::turn`]).
pub const TURN_MODEL: SpeechDownload = SpeechDownload {
    url: "https://huggingface.co/pipecat-ai/smart-turn-v3/resolve/f766f81d3cfdf7737ac64aad813d91bbfd56bf93/smart-turn-v3.2-cpu.onnx",
    size_bytes: 8_679_182,
    sha256: "2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f",
};

pub fn whisper_video_model_path(state: &ModelManager) -> Option<String> {
    let path = state.models_dir().join("whisper").join(WHISPER_VIDEO_MODEL);
    path.exists().then(|| path.to_string_lossy().to_string())
}

pub const WHISPER_VAD_MODEL: &str = "ggml-silero-v6.2.0.bin";

/// Where the speech detector whisper hears voice input with is, once it is
/// downloaded.
pub fn whisper_vad_model_path(models_dir: &Path) -> Option<PathBuf> {
    let path = models_dir.join("whisper").join(WHISPER_VAD_MODEL);
    path.exists().then_some(path)
}

pub async fn whisper_vad_model_download(
    models: &ModelManager,
    sink: ProgressSink<'_>,
) -> Result<PathBuf, String> {
    let labels = (
        "Downloading the speech detector",
        "Verifying the speech detector",
    );
    download_whisper(models, sink, WHISPER_VAD_MODEL, &WHISPER_VAD, labels).await
}

/// The small English whisper model.
pub const WHISPER_BASE_MODEL: &str = "ggml-base.en.bin";

/// whisper base.en, downloaded unless it is there. A download holds the one
/// slot, so it is refused while another runs.
pub async fn whisper_base_ready(
    models: &ModelManager,
    sink: ProgressSink<'_>,
) -> Result<PathBuf, String> {
    whisper_ready(models, sink, WHISPER_BASE_MODEL, &WHISPER_BASE).await
}

/// whisper large-v3-turbo, as [`whisper_base_ready`].
pub async fn whisper_turbo_ready(
    models: &ModelManager,
    sink: ProgressSink<'_>,
) -> Result<PathBuf, String> {
    whisper_ready(models, sink, WHISPER_VIDEO_MODEL, &WHISPER_VIDEO).await
}

async fn whisper_ready(
    models: &ModelManager,
    sink: ProgressSink<'_>,
    name: &str,
    d: &SpeechDownload,
) -> Result<PathBuf, String> {
    let path = models.models_dir().join("whisper").join(name);
    if path.exists() {
        return Ok(path);
    }
    let _slot = models.begin_download(&format!("whisper:{name}"))?;
    let labels = ("Downloading speech model", "Verifying speech model");
    download_whisper(models, sink, name, d, labels).await
}

/// Cohere Nano's two files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NanoFiles {
    pub model: PathBuf,
    pub mmproj: PathBuf,
}

const NANO_FOLDER: &str = "speech/cohere-nano";
const NANO_MODEL_FILE: &str = "cohere-transcribe-2.0-nano-Q8_0.gguf";
const NANO_MMPROJ_FILE: &str = "mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf";

/// Cohere Nano's files, once both are downloaded.
pub fn nano_files(models_dir: &Path) -> Option<NanoFiles> {
    let dir = models_dir.join("speech").join("cohere-nano");
    let files = NanoFiles {
        model: dir.join(NANO_MODEL_FILE),
        mmproj: dir.join(NANO_MMPROJ_FILE),
    };
    (files.model.exists() && files.mmproj.exists()).then_some(files)
}

/// Cohere Nano's files, downloaded unless they are there. A download holds
/// the one slot, so it is refused while another runs.
pub async fn nano_ready(
    models: &ModelManager,
    sink: ProgressSink<'_>,
) -> Result<NanoFiles, String> {
    if let Some(files) = nano_files(models.models_dir()) {
        return Ok(files);
    }
    let _slot = models.begin_download("speech:cohere-nano")?;
    let labels = (
        "Downloading the speech model (1 of 2)",
        "Verifying the speech model (1 of 2)",
    );
    let model = download_speech(
        models,
        sink,
        NANO_FOLDER,
        NANO_MODEL_FILE,
        &NANO_MODEL,
        labels,
    )
    .await?;
    let labels = (
        "Downloading the speech model (2 of 2)",
        "Verifying the speech model (2 of 2)",
    );
    let mmproj = download_speech(
        models,
        sink,
        NANO_FOLDER,
        NANO_MMPROJ_FILE,
        &NANO_MMPROJ,
        labels,
    )
    .await?;
    Ok(NanoFiles { model, mmproj })
}

const POCKET_FOLDER: &str = "voice/pocket";

/// Where Pocket TTS's files are kept.
pub fn pocket_dir(models_dir: &Path) -> PathBuf {
    models_dir.join("voice").join("pocket")
}

pub fn pocket_model_path(models_dir: &Path) -> PathBuf {
    pocket_dir(models_dir).join("model.safetensors")
}

pub fn pocket_tokenizer_path(models_dir: &Path) -> PathBuf {
    pocket_dir(models_dir).join("tokenizer.json")
}

pub fn preset_voice_path(models_dir: &Path, voice: PresetVoice) -> PathBuf {
    pocket_dir(models_dir).join(voice.file_name())
}

/// Pocket TTS's files, and `voice`'s when one is asked for, downloaded unless
/// they are there. A download holds the one slot, so it is refused while
/// another runs.
pub async fn pocket_ready(
    models: &ModelManager,
    sink: ProgressSink<'_>,
    voice: Option<PresetVoice>,
) -> Result<(), String> {
    let mut files = vec![
        ("model.safetensors".to_string(), POCKET_MODEL),
        ("tokenizer.json".to_string(), POCKET_TOKENIZER),
    ];
    files.extend(voice.map(|v| (v.file_name(), v.download())));
    let dir = pocket_dir(models.models_dir());
    files.retain(|(name, _)| !dir.join(name).exists());
    if files.is_empty() {
        return Ok(());
    }
    let _slot = models.begin_download("speech:pocket-tts")?;
    let of = files.len();
    for (at, (name, d)) in files.iter().enumerate() {
        let part = format!("the conversation voice ({} of {of})", at + 1);
        let labels = (format!("Downloading {part}"), format!("Verifying {part}"));
        let labels = (labels.0.as_str(), labels.1.as_str());
        download_speech(models, sink, POCKET_FOLDER, name, d, labels).await?;
    }
    Ok(())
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
    download_speech(models, sink, "voice", TURN_MODEL_FILE, &TURN_MODEL, labels)
        .await
        .map(|path| path.to_string_lossy().into_owned())
}

/// Download whisper file `name` (`d`) into `<models>/whisper/`, unless it
/// is there; its path. `labels` name the download and its check.
pub async fn download_whisper(
    models: &ModelManager,
    sink: ProgressSink<'_>,
    name: &str,
    d: &SpeechDownload,
    labels: (&str, &str),
) -> Result<PathBuf, String> {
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
) -> Result<PathBuf, String> {
    let dir = models.models_dir().join(folder);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Failed to create the {folder} models folder: {e}"))?;
    let final_path = dir.join(name);
    if final_path.exists() {
        return Ok(final_path);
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
    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech_downloads() -> Vec<SpeechDownload> {
        let voices = PresetVoice::ALL.map(PresetVoice::download);
        let models = [
            WHISPER_BASE,
            WHISPER_VIDEO,
            WHISPER_VAD,
            NANO_MODEL,
            NANO_MMPROJ,
            POCKET_MODEL,
            POCKET_TOKENIZER,
            TURN_MODEL,
        ];
        models.into_iter().chain(voices).collect()
    }

    /// The setting, the page and the file agree on each voice's name.
    #[test]
    fn preset_voices_go_by_one_name() {
        for voice in PresetVoice::ALL {
            let json = serde_json::to_value(voice).unwrap();
            assert_eq!(json, voice.name());
            assert_eq!(PresetVoice::named(voice.name()), Some(voice));
        }
        assert_eq!(PresetVoice::named("cosette"), None);
    }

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
        for d in speech_downloads() {
            crate::registry_check::assert_pins_a_revision(d.url);
            assert_eq!(d.sha256.len(), 64, "{}", d.url);
        }
        assert!(WHISPER_BASE
            .url
            .ends_with(&format!("/{WHISPER_BASE_MODEL}")));
        assert!(NANO_MODEL.url.ends_with(&format!("/{NANO_MODEL_FILE}")));
        assert!(NANO_MMPROJ.url.ends_with(&format!("/{NANO_MMPROJ_FILE}")));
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
        let targets: Vec<(&str, u64, &str)> = speech_downloads()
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
