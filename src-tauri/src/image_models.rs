//! The bundled engine's image models, with licensing as a first-class field.
//!
//! Separate from [`crate::models`]'s registry rather than a `family` variant
//! inside it: an LLM entry carries a vision projector, an MTP source and a
//! KV-cache growth rate, none of which mean anything here, while an image
//! entry carries a licence and several files with distinct roles.
//!
//! Each entry is a SET of files — the diffusion model, its text encoder, its
//! VAE and, for Ming, a tokenizer — because both models this engine runs ship
//! them separately. SD1.5 and SDXL, the single-file checkpoints this catalogue
//! started with, are gone: their output was not worth shipping
//! (`plan/archive/local-image-generation/measurements-phase-24-gguf.md`).
//!
//! The weights are GGUF, not the int8/bf16 safetensors ComfyUI uses. On Vulkan
//! without bf16 support those ran at ~40-120 s a step; GGUF runs a 1024 sheet
//! in about 35-50 s. Ming has no published GGUF, so ours is converted from
//! Comfy-Org's bf16 files and hosted on Hugging Face (MIT permits it).
//!
//! Downloads go through `ModelManager::download_into`, so progress, resume,
//! cancellation and the SHA-256 check behave exactly as they do for an LLM.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::AppHandle;

use crate::models::{ModelManager, VerifiedFile};

/// Where image weights live, under the shared models directory. Each entry
/// gets its own folder beneath this.
pub const IMAGE_SUBDIR: &str = "image";

/// What a file is for. Each maps to one sd-server flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum ImageFileRole {
    Diffusion,
    TextEncoder,
    Vae,
    Tokenizer,
    /// The text encoder's vision weights, which Qwen-Image 2.1 edits with.
    Vision,
}

impl ImageFileRole {
    /// The sd-server flag that takes this file.
    pub fn flag(self) -> &'static str {
        match self {
            Self::Diffusion => "--diffusion-model",
            Self::TextEncoder => "--llm",
            Self::Vae => "--vae",
            Self::Tokenizer => "--tokenizer",
            Self::Vision => "--llm_vision",
        }
    }
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ImageModelFile {
    pub role: ImageFileRole,
    pub filename: String,
    pub url: String,
    pub sha256: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    /// Not needed to draw: a model is `downloaded` without it, and runs
    /// without it. Qwen's vision weights, which only editing needs, so a
    /// download made before they were listed keeps working.
    pub optional: bool,
}

/// One downloadable model.
///
/// Every field here is read by something. `license` and `license_url` are
/// shown; `commercial_use` is acted on, because a licence string alone leaves
/// the judgement to whoever reads it and most users will not.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ImageModelInfo {
    pub id: String,
    /// The family `image/comfyui/families.ts` names: how a request is built.
    pub family: String,
    pub description: String,
    /// One short sentence, per the project's UI copy rule. The full text sits
    /// behind `license_url`.
    pub license: String,
    pub license_url: String,
    /// Acted on, not merely displayed: a `false` entry is never recommended
    /// and the UI asks for confirmation before downloading it.
    pub commercial_use: bool,
    /// The edge it generates at natively. Sheets are drawn at 1024.
    #[ts(type = "number")]
    pub native_edge: u32,
    /// Approximate VRAM to run it, for the recommendation and the warning.
    #[ts(type = "number")]
    pub vram_mb: u32,
    pub files: Vec<ImageModelFile>,
    /// Sum of `files`.
    #[ts(type = "number")]
    pub size_bytes: u64,
    /// True when every file it needs to draw is on disk.
    pub downloaded: bool,
    /// True when it can edit pictures with what is on disk: it lists vision
    /// weights and they are there.
    pub can_edit: bool,
}

/// A model's licence: the one-line summary shown, the full text's URL, and
/// whether commercial use is allowed. Shared with `comfy_models`, which
/// installs the same two models for ComfyUI, so the two cannot disagree.
pub struct Licence {
    pub text: &'static str,
    pub url: &'static str,
    pub commercial_use: bool,
}

pub const MING_LICENCE: Licence = Licence {
    text: "MIT — commercial use allowed.",
    url: "https://huggingface.co/inclusionAI/Ming-Image-0.2-Design",
    commercial_use: true,
};

/// Turbo's, which is the base model's word for word.
pub const QWEN21_LICENCE: Licence = Licence {
    text: "Qwen Research License — research and evaluation only.",
    url: "https://huggingface.co/Qwen/Qwen-Image-2.1-Turbo/blob/main/LICENSE",
    commercial_use: false,
};

/// A published weight file: URL, SHA-256 and size from the publisher's
/// Hugging Face metadata.
pub struct WeightFile {
    pub url: &'static str,
    pub sha256: &'static str,
    pub size_bytes: u64,
}

/// The VAEs, which both engines load as the same bf16 safetensors.
pub const MING_VAE: WeightFile = WeightFile {
    url: "https://huggingface.co/Comfy-Org/Ming-Image/resolve/6d403d8d73dcad7de33d60c856ceeb1e6a90e591/vae/ming_image_vae_bf16.safetensors",
    sha256: "7f5bed402dc8c77dc2e0ab1929a85d4df433b7cf7b599dfa8c353da98db0b90a",
    size_bytes: 253_816_696,
};

pub const QWEN21_VAE: WeightFile = WeightFile {
    url: "https://huggingface.co/Comfy-Org/Qwen-Image-2.1/resolve/a8342359c61979b06a8dafb1a47991fe1f30e994/vae/qwen_image_2.1_vae_bf16.safetensors",
    sha256: "bb21f7473051e1ac368515dd3f2e15cd44d7a11748ee8823e1ddca3e4876b7c9",
    size_bytes: 675_509_688,
};

/// The upscaler the bundled engine runs `/sdcpp/v1/upscale` with: Real-ESRGAN
/// x4plus, the general model for photos and art. The Hugging Face copy is the
/// official v0.1.0 release byte for byte (same SHA-256).
pub const UPSCALER: WeightFile = WeightFile {
    url: "https://huggingface.co/lllyasviel/Annotators/resolve/982e7edaec38759d914a963c48c4726685de7d96/RealESRGAN_x4plus.pth",
    sha256: "4fa0d38905f75ac06eb49a7951b426670021be3018265fd191d2125df9d682f1",
    size_bytes: 67_040_989,
};

pub const UPSCALER_LICENCE: Licence = Licence {
    text: "BSD 3-Clause — commercial use allowed.",
    url: "https://github.com/xinntao/Real-ESRGAN/blob/master/LICENSE",
    commercial_use: true,
};

/// Where the upscaler lives: a folder of its own, which sd-server scans
/// (`--hires-upscalers-dir`).
pub fn upscaler_dir(models_dir: &Path) -> PathBuf {
    models_dir.join(IMAGE_SUBDIR).join("upscalers")
}

pub fn upscaler_path(models_dir: &Path) -> PathBuf {
    upscaler_dir(models_dir).join(filename_of(UPSCALER.url))
}

/// The noise levels Qwen-Image-2.1 Turbo was distilled to sample at.
pub const QWEN21_TURBO_SIGMAS: &str =
    "1.0,0.978453,0.95418,0.926626,0.89508,0.845148,0.704534,0.414568,0.0";

/// The file name a download is saved under: the URL's last segment.
pub fn filename_of(url: &str) -> String {
    url.rsplit('/').next().unwrap_or(url).to_string()
}

const MING_GGUF: &str =
    "https://huggingface.co/voltaire321/Ming-Image-0.2-Design-GGUF/resolve/a40ba9fcac522e70ead12440d97751f8a745fbf2";

fn file(role: ImageFileRole, url: &str, sha256: &str, size_bytes: u64) -> ImageModelFile {
    ImageModelFile {
        role,
        filename: filename_of(url),
        url: url.to_string(),
        sha256: sha256.to_string(),
        size_bytes,
        optional: false,
    }
}

/// A file a model can run without (see [`ImageModelFile::optional`]).
fn optional(file: ImageModelFile) -> ImageModelFile {
    ImageModelFile {
        optional: true,
        ..file
    }
}

fn entry(
    id: &str,
    family: &str,
    description: &str,
    licence: &Licence,
    vram_mb: u32,
    files: Vec<ImageModelFile>,
) -> ImageModelInfo {
    ImageModelInfo {
        id: id.into(),
        family: family.into(),
        description: description.into(),
        license: licence.text.into(),
        license_url: licence.url.into(),
        commercial_use: licence.commercial_use,
        native_edge: 1024,
        vram_mb,
        size_bytes: files
            .iter()
            .filter(|f| !f.optional)
            .map(|f| f.size_bytes)
            .sum(),
        files,
        downloaded: false,
        can_edit: false,
    }
}

/// The shipped catalogue. Every `sha256` and `size_bytes` was read from the
/// publisher's Hugging Face metadata (the LFS `oid`), and the GGUFs were
/// checked byte-for-byte against the files measured.
pub fn image_registry() -> Vec<ImageModelInfo> {
    use ImageFileRole::*;
    vec![
        entry(
            "ming",
            "ming",
            "Ming-Image 0.2 Design — transparent sprites, the default (~17 GB)",
            &MING_LICENCE,
            // Measured on 0.1: 7.2 GB peak with the text encoder on the CPU,
            // which then needs ~10 GB of RAM. 0.2 is a retrain of the same
            // architecture, at the same file sizes.
            //
            // 0.2 replaced 0.1 under the same id, so a choice made in
            // Settings survives. Its text encoder has to go with it: 0.1's
            // loads, but the connector changed and the pictures differ.
            8_192,
            vec![
                file(
                    Diffusion,
                    &format!("{MING_GGUF}/ming_image_0.2_design-Q8_0.gguf"),
                    "0092ee7718e9a727914112d8055b0fd0f7aac06c77b4df9e3163cd9dd5fb1a86",
                    6_541_979_936,
                ),
                file(
                    TextEncoder,
                    &format!("{MING_GGUF}/ming_image_0.2_ling_mini_2.0-Q4_K.gguf"),
                    "2a85b53ced2da004e6db6a0ee91b75f7a179329f8f4f70fb94b754c8f3894ca2",
                    10_518_620_224,
                ),
                file(Vae, MING_VAE.url, MING_VAE.sha256, MING_VAE.size_bytes),
                file(
                    Tokenizer,
                    "https://huggingface.co/inclusionAI/Ming-Image-0.2-Design/resolve/0d203f806e99f4979d26ea3d19f60a7bd4f2292b/mllm/tokenizer.json",
                    "e7ff01708d504f7bf4dbf7f5815adde57bab9a40e7f563ab6ad1acace4464917",
                    12_210_709,
                ),
            ],
        ),
        entry(
            "qwen21",
            "qwen21_turbo",
            "Qwen-Image 2.1 Turbo — transparent by prompt, non-commercial (~10 GB)",
            &QWEN21_LICENCE,
            10_240,
            vec![
                // Turbo, not the base model: 8 steps against 25, 19 s a 1024
                // image against 49, and no worse (`measurements-qwen-turbo.md`).
                // The id stays `qwen21` so a choice made in Settings survives.
                file(
                    Diffusion,
                    "https://huggingface.co/unsloth/Qwen-Image-2.1-Turbo-GGUF/resolve/5d1f9f759ea877ae556cda88dbec958b62ad3809/qwen-image-2.1-turbo-Q4_K_M.gguf",
                    "8940e8b522af886e0c0f5afddf720e82dd223cb9a43580b5f61c4d740452ac20",
                    4_199_565_120,
                ),
                file(
                    TextEncoder,
                    "https://huggingface.co/Qwen/Qwen3-VL-8B-Instruct-GGUF/resolve/f982a07559d4a2f6c8744d840bf6fccab30eea96/Qwen3VL-8B-Instruct-Q4_K_M.gguf",
                    "67d1659bfe71b89d50b45a4ad1a9e5b997e5bb16ce5da66a6a6167abd569e9e2",
                    5_027_784_800,
                ),
                file(Vae, QWEN21_VAE.url, QWEN21_VAE.sha256, QWEN21_VAE.size_bytes),
                // For editing: sd-server's Qwen 2.1 edit wants the text
                // encoder's vision weights (`--llm_vision`). F16, as sd.cpp's
                // docs name; Turbo edited with it on a 16 GB card, 30 s at
                // 1024×768, peaking at 12.8 GB with the desktop.
                optional(file(
                    Vision,
                    "https://huggingface.co/Qwen/Qwen3-VL-8B-Instruct-GGUF/resolve/f982a07559d4a2f6c8744d840bf6fccab30eea96/mmproj-Qwen3VL-8B-Instruct-F16.gguf",
                    "ca524100ebf825c9a870db1c580d03879e0da0ab2541697e2458e64891cf9d38",
                    1_159_029_824,
                )),
            ],
        ),
    ]
}

/// The entry to suggest. Only one can be: Qwen-Image-2.1 may not be used
/// commercially, and a model that cannot be is never recommended.
pub fn recommended_id(_vram_mb: u32) -> &'static str {
    "ming"
}

/// The folder an entry's files live in.
pub fn model_dir(models_dir: &Path, id: &str) -> PathBuf {
    models_dir.join(IMAGE_SUBDIR).join(id)
}

/// The catalogue with `downloaded` filled in from disk.
pub fn catalogue_with_state(models_dir: &Path) -> Vec<ImageModelInfo> {
    image_registry()
        .into_iter()
        .map(|mut m| {
            let dir = model_dir(models_dir, &m.id);
            let on_disk = |f: &ImageModelFile| dir.join(&f.filename).is_file();
            m.downloaded = m.files.iter().filter(|f| !f.optional).all(on_disk);
            m.can_edit = m.downloaded
                && m.files
                    .iter()
                    .any(|f| f.role == ImageFileRole::Vision && on_disk(f));
            m
        })
        .collect()
}

/// What sd-server needs to load an entry: each file's flag and path, plus the
/// entry's own options. `None` for an unknown id or a set missing a file it
/// needs; an optional file is passed only when it is there.
pub fn engine_args(models_dir: &Path, id: &str) -> Option<Vec<String>> {
    let entry = image_registry().into_iter().find(|m| m.id == id)?;
    let dir = model_dir(models_dir, id);
    let mut args = Vec::new();
    for f in &entry.files {
        let path = dir.join(&f.filename);
        if !path.is_file() {
            if f.optional {
                continue;
            }
            return None;
        }
        args.push(f.role.flag().to_string());
        args.push(path.to_string_lossy().to_string());
    }
    args.extend(engine_options(&entry));
    // The upscaler, when it is downloaded; any model can be upscaled with.
    // `--model-dir` too: a DGL script (how the engine upscales) may load
    // models only from under a model root, and the upscalers directory does
    // not count as one.
    if upscaler_path(models_dir).is_file() {
        let dir = upscaler_dir(models_dir).to_string_lossy().to_string();
        args.push("--hires-upscalers-dir".to_string());
        args.push(dir.clone());
        args.push("--model-dir".to_string());
        args.push(dir);
    }
    Some(args)
}

/// The sd-server flags an entry runs with besides its files. Shared with
/// `crate::lemonade`, whose sd-cpp recipe runs the same build of the same
/// engine on the same files.
pub fn engine_options(entry: &ImageModelInfo) -> Vec<String> {
    let mut args = Vec::new();
    // Flash attention in the diffusion model: measured with it for both.
    args.push("--diffusion-fa".to_string());
    // Ming's text encoder on the CPU. Faster, not slower: with it on the GPU
    // sd.cpp keeps its 9.3 GB of weights in RAM and copies them over each
    // time — 39 s a sheet and 9.4 GB of VRAM, against 27 s and 7.2 GB.
    if entry.family == "ming" {
        args.push("--backend".to_string());
        args.push("te=cpu".to_string());
    }
    // Turbo's own schedule (`sample_sigmas` in its `model_index.json`), which
    // overrides the step count. sd.cpp's default schedule at 8 steps drew
    // grainier pictures and seamed textures worse
    // (`plan/archive/local-image-generation/measurements-qwen-turbo.md`). A partial
    // repaint starts part way down it, as with any schedule.
    if entry.family == "qwen21_turbo" {
        args.push("--sigmas".to_string());
        args.push(QWEN21_TURBO_SIGMAS.to_string());
    }
    // Encoding a 1024 image untiled needs several GB on top of the weights.
    // Qwen's VAE (Wan's) needs ~5.4 GB with only ~4 GB left on a 16 GB card:
    // every img2img — the seam pass on a texture — failed at once with "vae
    // encode compute failed". Ming fits only while the desktop leaves it
    // room: on 2026-10-05, with ~6.5 GB free, its 1024 img2img (every
    // transparent sprite sheet) failed in 0.2 s with "generate_image returned
    // no results", first now and then and then every time, while 512 and
    // txt2img still worked. Tiled, both fit.
    args.push("--vae-tiling".to_string());
    args
}

// Tauri commands

#[tauri::command]
pub fn image_models(state: tauri::State<'_, ModelManager>) -> Vec<ImageModelInfo> {
    catalogue_with_state(state.models_dir())
}

#[tauri::command]
pub async fn image_model_recommended(vram_mb: u32) -> String {
    recommended_id(vram_mb).to_string()
}

/// Download every file of one entry that is not already on disk, each
/// verified. Progress arrives as `download-progress` events, one file at a time.
#[tauri::command]
pub async fn image_model_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    id: String,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<(), String> {
    let entry = image_registry()
        .into_iter()
        .find(|m| m.id == id)
        .ok_or_else(|| format!("Unknown image model: {id}"))?;
    let dir = model_dir(state.models_dir(), &id);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let files: Vec<VerifiedFile> = entry
        .files
        .iter()
        .map(|f| VerifiedFile {
            url: &f.url,
            dir: &dir,
            filename: &f.filename,
            size_bytes: f.size_bytes,
            sha256: &f.sha256,
        })
        .collect();
    state
        .download_set(&app, &format!("image:{id}"), proxy, &files)
        .await?;
    remove_stale(&dir, &entry);
    Ok(())
}

/// Delete what an entry's folder holds that the entry no longer lists: the
/// weights a catalogue change replaced (Qwen's base model, when its entry
/// moved to Turbo), which would otherwise sit there unused at several GB.
/// Only after a complete download, so nothing is half-written.
fn remove_stale(dir: &Path, entry: &ImageModelInfo) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for e in read.flatten() {
        let name = e.file_name();
        let listed = entry.files.iter().any(|f| name == f.filename.as_str());
        if !listed && e.path().is_file() {
            if let Err(err) = std::fs::remove_file(e.path()) {
                log::warn!("Could not remove {}: {err}", e.path().display());
            }
        }
    }
}

/// The upscaler, for Settings → Image generation → Bundled engine.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct UpscalerInfo {
    pub filename: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub license: String,
    pub license_url: String,
    pub downloaded: bool,
}

#[tauri::command]
pub fn image_upscaler(state: tauri::State<'_, ModelManager>) -> UpscalerInfo {
    UpscalerInfo {
        filename: filename_of(UPSCALER.url),
        size_bytes: UPSCALER.size_bytes,
        license: UPSCALER_LICENCE.text.into(),
        license_url: UPSCALER_LICENCE.url.into(),
        downloaded: upscaler_path(state.models_dir()).is_file(),
    }
}

/// Download the upscaler, verified, with `download-progress` events.
#[tauri::command]
pub async fn image_upscaler_download(
    app: AppHandle,
    state: tauri::State<'_, ModelManager>,
    proxy: Option<crate::proxy::ProxyConfig>,
) -> Result<(), String> {
    let dir = upscaler_dir(state.models_dir());
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let filename = filename_of(UPSCALER.url);
    let file = VerifiedFile {
        url: UPSCALER.url,
        dir: &dir,
        filename: &filename,
        size_bytes: UPSCALER.size_bytes,
        sha256: UPSCALER.sha256,
    };
    state
        .download_set(&app, "image:upscaler", proxy, std::slice::from_ref(&file))
        .await
}

/// Delete the upscaler. The engine restarts without it on its next start,
/// since its arguments change.
#[tauri::command]
pub async fn image_upscaler_delete(state: tauri::State<'_, ModelManager>) -> Result<(), String> {
    let path = upscaler_path(state.models_dir());
    if path.is_file() {
        std::fs::remove_file(&path)
            .map_err(|e| format!("Could not delete {}: {e}", path.display()))?;
    }
    Ok(())
}

/// Delete an entry's files. Stopping the engine first is the caller's job —
/// the engine holds them open while it runs.
#[tauri::command]
pub async fn image_model_delete(
    state: tauri::State<'_, ModelManager>,
    id: String,
) -> Result<(), String> {
    if !image_registry().iter().any(|m| m.id == id) {
        return Err(format!("Unknown image model: {id}"));
    }
    let dir = model_dir(state.models_dir(), &id);
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir)
            .map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    /// Every download names the commit its hash was read from (#1654).
    #[test]
    fn urls_pin_a_revision() {
        for m in image_registry() {
            for f in &m.files {
                crate::test_util::assert_pins_a_revision(&f.url);
            }
        }
        crate::test_util::assert_pins_a_revision(UPSCALER.url);
    }

    /// Every download still exists upstream at the declared size and hash.
    /// Network-dependent, so `#[ignore]`d: the `Model registry drift`
    /// workflow runs it nightly with `-- --ignored registry_urls`.
    #[tokio::test]
    #[ignore]
    async fn registry_urls_resolve_at_the_declared_size() {
        let registry = image_registry();
        let mut targets: Vec<(&str, u64, &str)> = registry
            .iter()
            .flat_map(|m| &m.files)
            .map(|f| (f.url.as_str(), f.size_bytes, f.sha256.as_str()))
            .collect();
        targets.push((UPSCALER.url, UPSCALER.size_bytes, UPSCALER.sha256));
        let failures = crate::test_util::hf_drift(&targets).await;
        assert!(
            failures.is_empty(),
            "registry drift:\n  {}",
            failures.join("\n  ")
        );
    }

    #[test]
    fn every_file_can_be_downloaded_and_verified() {
        // A missing checksum means an unverified multi-gigabyte download, and
        // a missing size means no progress bar.
        for m in image_registry() {
            assert!(!m.files.is_empty(), "{}", m.id);
            for f in &m.files {
                assert!(f.url.starts_with("https://huggingface.co/"), "{}", f.url);
                assert!(f.url.ends_with(&f.filename), "{}", f.url);
                assert_eq!(f.sha256.len(), 64, "{}", f.filename);
                assert!(f.sha256.chars().all(|c| c.is_ascii_hexdigit()));
                assert!(f.size_bytes > 0, "{}", f.filename);
            }
            // What drawing needs; optional files are offered on their own.
            assert_eq!(
                m.size_bytes,
                m.files
                    .iter()
                    .filter(|f| !f.optional)
                    .map(|f| f.size_bytes)
                    .sum::<u64>()
            );
        }
    }

    #[test]
    fn every_entry_has_the_files_its_family_needs() {
        use ImageFileRole::*;
        for m in image_registry() {
            let roles: Vec<ImageFileRole> = m.files.iter().map(|f| f.role).collect();
            for need in [Diffusion, TextEncoder, Vae] {
                assert!(roles.contains(&need), "{}: {need:?}", m.id);
            }
            // Ming's Ling text encoder carries no tokenizer of its own.
            assert_eq!(m.family == "ming", roles.contains(&Tokenizer), "{}", m.id);
        }
    }

    #[test]
    fn every_entry_states_a_licence_and_whether_it_may_be_sold() {
        for m in image_registry() {
            assert!(!m.license.is_empty(), "{}", m.id);
            assert!(m.license_url.starts_with("https://"), "{}", m.id);
        }
        let r = image_registry();
        assert!(r.iter().find(|m| m.id == "ming").unwrap().commercial_use);
        assert!(!r.iter().find(|m| m.id == "qwen21").unwrap().commercial_use);
    }

    #[test]
    fn ids_are_unique() {
        let mut ids: Vec<String> = image_registry().into_iter().map(|m| m.id).collect();
        let before = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), before);
    }

    #[test]
    fn a_model_that_cannot_be_sold_is_never_recommended() {
        for vram in [0u32, 8_192, 16_384, 65_536] {
            let id = recommended_id(vram);
            let entry = image_registry().into_iter().find(|m| m.id == id).unwrap();
            assert!(entry.commercial_use, "{id} was recommended at {vram} MB");
        }
    }

    #[test]
    fn an_entry_is_downloaded_only_when_every_file_is_there() {
        let dir = temp_dir("partial");
        let m = image_registry()
            .into_iter()
            .find(|m| m.id == "ming")
            .unwrap();
        let sub = model_dir(&dir, "ming");
        std::fs::create_dir_all(&sub).unwrap();
        for f in &m.files[..m.files.len() - 1] {
            std::fs::write(sub.join(&f.filename), b"x").unwrap();
        }
        let ming = |d: &Path| {
            catalogue_with_state(d)
                .into_iter()
                .find(|m| m.id == "ming")
                .unwrap()
        };
        assert!(!ming(&dir).downloaded, "one file short");
        assert!(engine_args(&dir, "ming").is_none());
        std::fs::write(sub.join(&m.files.last().unwrap().filename), b"x").unwrap();
        assert!(ming(&dir).downloaded);
    }

    /// Qwen draws without its vision weights, as a download from before they
    /// were listed has none, and edits once they are there.
    #[test]
    fn qwen_draws_without_its_vision_weights_and_edits_with_them() {
        let dir = temp_dir("vision");
        let m = image_registry()
            .into_iter()
            .find(|m| m.id == "qwen21")
            .unwrap();
        let vision = m
            .files
            .iter()
            .find(|f| f.role == ImageFileRole::Vision)
            .unwrap();
        assert!(vision.optional);
        let sub = model_dir(&dir, "qwen21");
        std::fs::create_dir_all(&sub).unwrap();
        for f in m.files.iter().filter(|f| !f.optional) {
            std::fs::write(sub.join(&f.filename), b"x").unwrap();
        }
        let qwen = || {
            catalogue_with_state(&dir)
                .into_iter()
                .find(|m| m.id == "qwen21")
                .unwrap()
        };
        assert!(qwen().downloaded);
        assert!(!qwen().can_edit);
        let args = engine_args(&dir, "qwen21").unwrap();
        assert!(!args.contains(&"--llm_vision".to_string()));

        std::fs::write(sub.join(&vision.filename), b"x").unwrap();
        assert!(qwen().can_edit);
        let args = engine_args(&dir, "qwen21").unwrap();
        let at = args.iter().position(|a| a == "--llm_vision").unwrap();
        assert!(args[at + 1].ends_with("mmproj-Qwen3VL-8B-Instruct-F16.gguf"));
        // Ming lists no vision weights, so it never edits here.
        assert!(
            !catalogue_with_state(&dir)
                .into_iter()
                .find(|m| m.id == "ming")
                .unwrap()
                .can_edit
        );
    }

    /// The upscaler's folder goes to sd-server only once the upscaler is in it.
    #[test]
    fn the_engine_gets_the_upscaler_folder_once_it_is_downloaded() {
        let dir = temp_dir("upscaler");
        let m = image_registry()
            .into_iter()
            .find(|m| m.id == "ming")
            .unwrap();
        let sub = model_dir(&dir, "ming");
        std::fs::create_dir_all(&sub).unwrap();
        for f in &m.files {
            std::fs::write(sub.join(&f.filename), b"x").unwrap();
        }
        let args = engine_args(&dir, "ming").unwrap();
        assert!(!args.contains(&"--hires-upscalers-dir".to_string()));
        std::fs::create_dir_all(upscaler_dir(&dir)).unwrap();
        std::fs::write(upscaler_path(&dir), b"x").unwrap();
        let args = engine_args(&dir, "ming").unwrap();
        let at = args
            .iter()
            .position(|a| a == "--hires-upscalers-dir")
            .unwrap();
        assert_eq!(args[at + 1], upscaler_dir(&dir).to_string_lossy());
        // The DGL upscale loads it, and DGL loads only from a model root.
        let root = args.iter().position(|a| a == "--model-dir").unwrap();
        assert_eq!(args[root + 1], upscaler_dir(&dir).to_string_lossy());
        assert!(UPSCALER.url.ends_with("RealESRGAN_x4plus.pth"));
        assert_eq!(UPSCALER.sha256.len(), 64);
    }

    #[test]
    fn a_finished_download_removes_what_the_entry_no_longer_lists() {
        let dir = temp_dir("stale");
        let m = image_registry()
            .into_iter()
            .find(|m| m.id == "qwen21")
            .unwrap();
        let sub = model_dir(&dir, "qwen21");
        std::fs::create_dir_all(&sub).unwrap();
        for f in &m.files {
            std::fs::write(sub.join(&f.filename), b"x").unwrap();
        }
        // The base model the entry listed before it moved to Turbo.
        std::fs::write(sub.join("qwen_image_2.1-Q4_K.gguf"), b"x").unwrap();
        remove_stale(&sub, &m);
        assert!(!sub.join("qwen_image_2.1-Q4_K.gguf").exists());
        assert!(m.files.iter().all(|f| sub.join(&f.filename).is_file()));
    }

    /// A 0.1 install does not pass for 0.2: 0.1's text encoder runs with
    /// 0.2's model but draws differently. Its files go once 0.2 is down,
    /// bar the VAE and tokenizer, which the two share.
    #[test]
    fn ming_0_1_files_are_not_0_2_and_go_after_its_download() {
        let dir = temp_dir("ming01");
        let sub = model_dir(&dir, "ming");
        std::fs::create_dir_all(&sub).unwrap();
        let old = [
            "ming_image_0.1_design-Q8_0.gguf",
            "ming_ling_mini_2.0-Q4_K.gguf",
            "ming_image_vae_bf16.safetensors",
            "tokenizer.json",
        ];
        for f in old {
            std::fs::write(sub.join(f), b"x").unwrap();
        }
        let ming = || {
            catalogue_with_state(&dir)
                .into_iter()
                .find(|m| m.id == "ming")
                .unwrap()
        };
        assert!(!ming().downloaded);
        for f in &ming().files {
            std::fs::write(sub.join(&f.filename), b"x").unwrap();
        }
        remove_stale(&sub, &ming());
        assert!(!sub.join(old[0]).exists());
        assert!(!sub.join(old[1]).exists());
        assert!(sub.join(old[2]).is_file() && sub.join(old[3]).is_file());
        assert!(ming().downloaded);
    }

    #[test]
    fn the_engine_gets_one_flag_per_file_in_the_entrys_own_folder() {
        let dir = temp_dir("args");
        let m = image_registry()
            .into_iter()
            .find(|m| m.id == "ming")
            .unwrap();
        let sub = model_dir(&dir, "ming");
        std::fs::create_dir_all(&sub).unwrap();
        for f in &m.files {
            std::fs::write(sub.join(&f.filename), b"x").unwrap();
        }
        let args = engine_args(&dir, "ming").unwrap();
        let after = |flag: &str| args[args.iter().position(|a| a == flag).unwrap() + 1].clone();
        // Component-wise, so it holds with Windows separators too.
        assert!(Path::new(&after("--diffusion-model")).ends_with(
            Path::new("image")
                .join("ming")
                .join("ming_image_0.2_design-Q8_0.gguf")
        ));
        assert!(after("--llm").ends_with("ming_image_0.2_ling_mini_2.0-Q4_K.gguf"));
        assert!(after("--vae").ends_with("ming_image_vae_bf16.safetensors"));
        assert!(after("--tokenizer").ends_with("tokenizer.json"));
        assert!(args.contains(&"--diffusion-fa".to_string()));
        assert_eq!(
            after("--backend"),
            "te=cpu",
            "Ming's text encoder runs on the CPU"
        );
        assert!(engine_args(&dir, "not-a-model").is_none());
    }

    #[test]
    fn both_families_encode_in_tiles() {
        // Neither VAE reliably encodes a 1024 image untiled beside its weights
        // on a 16 GB card; img2img (seams, transparent sheets) failed.
        let dir = temp_dir("tiling");
        for id in ["ming", "qwen21"] {
            let m = image_registry().into_iter().find(|m| m.id == id).unwrap();
            let sub = model_dir(&dir, id);
            std::fs::create_dir_all(&sub).unwrap();
            for f in &m.files {
                std::fs::write(sub.join(&f.filename), b"x").unwrap();
            }
        }
        let tiles = |id: &str| {
            engine_args(&dir, id)
                .unwrap()
                .contains(&"--vae-tiling".into())
        };
        assert!(tiles("qwen21"));
        assert!(tiles("ming"));
    }

    #[test]
    fn qwen_samples_on_turbos_own_schedule_and_ming_does_not() {
        let dir = temp_dir("sigmas");
        for id in ["ming", "qwen21"] {
            let m = image_registry().into_iter().find(|m| m.id == id).unwrap();
            let sub = model_dir(&dir, id);
            std::fs::create_dir_all(&sub).unwrap();
            for f in &m.files {
                std::fs::write(sub.join(&f.filename), b"x").unwrap();
            }
        }
        let qwen = engine_args(&dir, "qwen21").unwrap();
        let at = qwen.iter().position(|a| a == "--sigmas").unwrap();
        assert_eq!(qwen[at + 1], QWEN21_TURBO_SIGMAS);
        // Eight steps: nine noise levels, ending at zero.
        let levels: Vec<f32> = QWEN21_TURBO_SIGMAS
            .split(',')
            .map(|v| v.parse().unwrap())
            .collect();
        assert_eq!(levels.len(), 9);
        assert_eq!(levels.last(), Some(&0.0));
        assert!(levels.windows(2).all(|w| w[0] > w[1]));
        assert!(!engine_args(&dir, "ming")
            .unwrap()
            .contains(&"--sigmas".into()));
    }

    #[test]
    fn both_engines_sample_turbo_on_the_same_schedule() {
        let graph: serde_json::Value = serde_json::from_str(include_str!(
            "../../src/lib/image/comfyui/templates/qwen21_turbo_t2i.json"
        ))
        .unwrap();
        let comfy: Vec<f32> = graph["11"]["inputs"]["sigmas"]
            .as_str()
            .unwrap()
            .split(',')
            .map(|v| v.trim().parse().unwrap())
            .collect();
        let ours: Vec<f32> = QWEN21_TURBO_SIGMAS
            .split(',')
            .map(|v| v.parse().unwrap())
            .collect();
        assert_eq!(comfy, ours);
    }
}
