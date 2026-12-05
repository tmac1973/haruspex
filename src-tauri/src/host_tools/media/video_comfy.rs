//! Video models on a ComfyUI server the user runs, as
//! `src/lib/videogen/comfyui/backend.ts` drives them.
//!
//! The model is a file on the server; its name says its family (Wan 2.2
//! TI2V 5B, Wan 2.2 I2V 14B, Wan 2.2 S2V or LTX-2.3, `families.ts`), which
//! says what it can do and which workflow runs it (`graphs.ts`, built here
//! as the window builds it). Pictures and speech go up from the caches to
//! the server's input folder (`/upload/image`); the graph is queued with
//! `POST /prompt`, followed in `/history` for up to an hour, and the clip is
//! downloaded from `/view` straight into the audio cache. The prompt's id is
//! reported as soon as it is queued, so a job can follow it again after a
//! restart ([`resume`]).
//!
//! The window follows progress over ComfyUI's WebSocket; nobody watches
//! here, so this polls, and reads the queue for whether the prompt waits or
//! runs. A stop takes the prompt off the queue, or interrupts it when it is
//! ours that is running (`image_comfy::cancel_prompt`).
//!
//! Installing a family's files (`provision.ts`) and the probe's node check
//! stay in the window: making a clip needs neither.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use haruspex_core::inference::CancellationToken;
use haruspex_core::job_video::{
    step_frames, CachedFile, VideoCaps, VideoError, VideoErrorKind, VideoJobHandle, VideoLimits,
    VideoPhase, VideoProgress, VideoRequest, VideoResult, VideoUpdate,
};
use serde_json::{json, Value};

use super::comfy_graph::{
    matches, options_in, pick_companion, rejection_message, run_failure, OutputImage,
};
use super::image_comfy::{call, cancel_prompt, queue_state, view_path};
use super::music::Server;
use super::video::{cache_url_of, what_was_made, Entry, Env, Listen, Run, SECTION};
use crate::comfy::{ComfyCall, ComfyError, FormShape, UploadCache, UploadFile};

/// The video backend this module speaks to.
pub const KIND: &str = "comfyui";

/// One clip, queue time included: a 14B clip on a busy card takes many
/// minutes (`VIDEO_TIMEOUT_MS`).
const VIDEO_TIMEOUT: Duration = Duration::from_secs(3600);
/// The node every graph saves its clip with (`OUTPUT_NODE`).
const OUTPUT_NODE: &str = "save";
const UPLOAD_ROUTE: &str = "/upload/image";
const AVI: &str = "video/x-msvideo";

// ---- Families -------------------------------------------------------------------

/// Which kind of video model a file is (`VideoFamily`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Wan22Ti2v5b,
    Wan22I2v14b,
    Wan22S2v,
    Ltx23,
}

/// First match wins. Wan 2.2 I2V 14B is its high-noise file; the low-noise
/// one is its companion (`FAMILY_PATTERNS`).
const FAMILY_PATTERNS: [(Family, &str); 4] = [
    (Family::Wan22Ti2v5b, "wan2[._]?2.*ti2v.*5b"),
    (Family::Wan22I2v14b, "wan2[._]?2.*i2v.*high[_-]?noise.*14b"),
    (Family::Wan22S2v, "wan2[._]?2.*s2v"),
    (Family::Ltx23, "ltx[-_]?2[._]?3.*\\.safetensors$"),
];

/// The family a model file belongs to, by its name (`videoFamilyOf`).
pub fn family_of(model: &str) -> Option<Family> {
    let name = model.rsplit(['/', '\\']).next().unwrap_or(model);
    FAMILY_PATTERNS
        .iter()
        .find(|(_, pattern)| matches(pattern, name))
        .map(|(family, _)| *family)
}

/// What each family can do and make (`FAMILY_CAPS`). ComfyUI reports no
/// video limits, so each family's are the defaults its own workflow template
/// uses, run on a 32 GB card.
pub fn caps_of(family: Family) -> VideoCaps {
    let limits =
        |size: &str, fps: u32, fixed: bool, frames: u32, most: u32, max: &str| VideoLimits {
            default_size: size.to_string(),
            default_fps: fps,
            fixed_fps: fixed.then_some(fps),
            default_frames: frames,
            max_frames: Some(most),
            max_size: Some(max.to_string()),
            max_pixel_frames: None,
            continues: None,
        };
    let wan = VideoCaps {
        text: false,
        start_image: true,
        end_image: false,
        speech: false,
        needs_speech: false,
        sound: false,
        references: false,
        limits: limits("832x480", 16, true, 81, 81, "1280x720"),
        continues: None,
        frame_step: 4,
        licence: "Apache 2.0".to_string(),
        commercial_use: Some(true),
    };
    match family {
        Family::Wan22Ti2v5b => VideoCaps {
            text: true,
            limits: limits("1280x704", 24, true, 121, 121, "1280x704"),
            ..wan
        },
        Family::Wan22I2v14b => VideoCaps {
            end_image: true,
            ..wan
        },
        Family::Wan22S2v => VideoCaps {
            speech: true,
            needs_speech: true,
            limits: limits("832x480", 16, true, 77, 77, "1280x720"),
            ..wan
        },
        Family::Ltx23 => VideoCaps {
            text: true,
            sound: true,
            limits: limits("1280x704", 24, false, 121, 241, "1920x1088"),
            frame_step: 8,
            licence: "LTX-2 Community License (commercial use only below its revenue threshold)"
                .to_string(),
            commercial_use: Some(false),
            ..wan
        },
    }
}

/// A loader input that names a file beside the model, and what the file it
/// should pick is called (`Wanted`).
struct Wanted {
    role: &'static str,
    class: &'static str,
    input: &'static str,
    patterns: &'static [&'static str],
    /// What the user reads when it is missing.
    label: &'static str,
}

const UMT5: Wanted = Wanted {
    role: "textEncoder",
    class: "CLIPLoader",
    input: "clip_name",
    patterns: &["umt5[_-]?xxl.*fp8", "umt5[_-]?xxl"],
    label: "the umt5-xxl text encoder",
};
const WAN21_VAE: Wanted = Wanted {
    role: "vae",
    class: "VAELoader",
    input: "vae_name",
    patterns: &["wan[_-]?2[._]?1[_-]?vae"],
    label: "the Wan 2.1 VAE",
};

/// The files each family loads beside its model, by role (`WANTED`).
fn wanted(family: Family) -> Vec<Wanted> {
    match family {
        Family::Wan22Ti2v5b => vec![
            UMT5,
            Wanted {
                role: "vae",
                class: "VAELoader",
                input: "vae_name",
                patterns: &["wan[_-]?2[._]?2[_-]?vae"],
                label: "the Wan 2.2 VAE",
            },
        ],
        Family::Wan22I2v14b => vec![
            UMT5,
            WAN21_VAE,
            Wanted {
                role: "lowNoise",
                class: "UNETLoader",
                input: "unet_name",
                patterns: &["wan2[._]?2.*i2v.*low[_-]?noise.*14b"],
                label: "the Wan 2.2 I2V 14B low-noise model",
            },
            Wanted {
                role: "loraHigh",
                class: "LoraLoaderModelOnly",
                input: "lora_name",
                patterns: &["wan2[._]?2.*i2v.*lightx2v.*high[_-]?noise"],
                label: "the lightx2v 4-step high-noise LoRA",
            },
            Wanted {
                role: "loraLow",
                class: "LoraLoaderModelOnly",
                input: "lora_name",
                patterns: &["wan2[._]?2.*i2v.*lightx2v.*low[_-]?noise"],
                label: "the lightx2v 4-step low-noise LoRA",
            },
        ],
        Family::Wan22S2v => vec![
            UMT5,
            WAN21_VAE,
            Wanted {
                role: "audioEncoder",
                class: "AudioEncoderLoader",
                input: "audio_encoder_name",
                patterns: &["wav2vec2[_-]?large"],
                label: "the wav2vec2 audio encoder",
            },
            Wanted {
                role: "lora",
                class: "LoraLoaderModelOnly",
                input: "lora_name",
                patterns: &["wan2[._]?2.*t2v.*lightx2v.*high[_-]?noise"],
                label: "the lightx2v 4-step LoRA",
            },
        ],
        Family::Ltx23 => vec![
            Wanted {
                role: "textEncoder",
                class: "LTXAVTextEncoderLoader",
                input: "text_encoder",
                patterns: &["gemma[_-]?3"],
                label: "the Gemma 3 text encoder",
            },
            Wanted {
                role: "lora",
                class: "LoraLoaderModelOnly",
                input: "lora_name",
                patterns: &["ltx[-_]?2[._]?3.*distilled"],
                label: "the LTX-2.3 distilled LoRA",
            },
            Wanted {
                role: "upscaler",
                class: "LatentUpscaleModelLoader",
                input: "model_name",
                patterns: &["ltx[-_]?2[._]?3.*spatial[-_]?upscaler"],
                label: "the LTX-2.3 spatial upscaler",
            },
        ],
    }
}

// ---- Graphs ---------------------------------------------------------------------

/// Wan's own negative prompt, from its templates.
const WAN_NEGATIVE: &str = "色调艳丽，过曝，静态，细节模糊不清，字幕，风格，作品，画作，画面，静止，整体发灰，最差质量，低质量，JPEG压缩残留，丑陋的，残缺的，多余的手指，画得不好的手部，画得不好的脸部，畸形的，毁容的，形态畸形的肢体，手指融合，静止不动的画面，杂乱的背景，三条腿，背景人很多，倒着走";
/// LTX-2.3's own negative prompt, from its templates.
const LTX_NEGATIVE: &str = "pc game, console game, video game, cartoon, childish, ugly";

/// What a graph is built from: the request, and the files on the server it
/// loads (`GraphInput`).
pub struct GraphInput<'a> {
    pub model: &'a str,
    pub companions: &'a BTreeMap<String, String>,
    pub prompt: &'a str,
    pub negative_prompt: &'a str,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: u32,
    pub seed: u64,
    /// Names in the server's input folder, once uploaded.
    pub start_image: Option<&'a str>,
    pub end_image: Option<&'a str>,
    pub audio: Option<&'a str>,
    /// Where the clip is saved on the server: `haruspex/<client id>`.
    pub prefix: &'a str,
}

impl GraphInput<'_> {
    fn companion(&self, role: &str) -> &str {
        self.companions.get(role).map_or("", String::as_str)
    }

    fn negative_or<'b>(&'b self, fallback: &'b str) -> &'b str {
        match self.negative_prompt.trim() {
            "" => fallback,
            own => own,
        }
    }
}

/// A reference to output `n` of node `id`.
fn at(id: &str, n: u32) -> Value {
    json!([id, n])
}

/// Decode in tiles, across the picture and across time: a whole clip decoded
/// at once ran out of memory on a 32 GB card (`tiledDecode`).
fn tiled_decode(samples: Value, vae: Value) -> Value {
    json!({ "class_type": "VAEDecodeTiled", "inputs": { "samples": samples, "vae": vae,
        "tile_size": 256, "overlap": 32, "temporal_size": 32, "temporal_overlap": 4 } })
}

fn save(prefix: &str) -> Value {
    json!({ "class_type": "SaveVideo", "inputs": { "video": at("video", 0),
        "filename_prefix": prefix, "format": "webm", "codec": "auto" } })
}

/// Wan's text encoder and both prompts (`wanText`), as nodes `clip`,
/// `positive` and `negative`.
fn wan_text(g: &mut Value, x: &GraphInput) {
    g["clip"] = json!({ "class_type": "CLIPLoader", "inputs": {
        "clip_name": x.companion("textEncoder"), "type": "wan", "device": "default" } });
    g["positive"] = json!({ "class_type": "CLIPTextEncode", "inputs": {
        "text": x.prompt, "clip": at("clip", 0) } });
    g["negative"] = json!({ "class_type": "CLIPTextEncode", "inputs": {
        "text": x.negative_or(WAN_NEGATIVE), "clip": at("clip", 0) } });
}

fn load_image(name: &str) -> Value {
    json!({ "class_type": "LoadImage", "inputs": { "image": name } })
}

/// Wan 2.2 TI2V 5B: a prompt, or a start picture, at 24 fps.
fn wan5b(x: &GraphInput) -> Value {
    let mut g = json!({
        "unet": { "class_type": "UNETLoader", "inputs": {
            "unet_name": x.model, "weight_dtype": "default" } },
        "vae": { "class_type": "VAELoader", "inputs": { "vae_name": x.companion("vae") } },
        "shift": { "class_type": "ModelSamplingSD3", "inputs": {
            "model": at("unet", 0), "shift": 8 } },
        "latent": { "class_type": "Wan22ImageToVideoLatent", "inputs": {
            "vae": at("vae", 0), "width": x.width, "height": x.height,
            "length": x.frames, "batch_size": 1 } },
        "sampler": { "class_type": "KSampler", "inputs": {
            "seed": x.seed, "steps": 20, "cfg": 5, "sampler_name": "uni_pc",
            "scheduler": "simple", "denoise": 1, "model": at("shift", 0),
            "positive": at("positive", 0), "negative": at("negative", 0),
            "latent_image": at("latent", 0) } },
        "decode": tiled_decode(at("sampler", 0), at("vae", 0)),
        "video": { "class_type": "CreateVideo", "inputs": {
            "images": at("decode", 0), "fps": x.fps } },
        OUTPUT_NODE: save(x.prefix),
    });
    wan_text(&mut g, x);
    if let Some(start) = x.start_image {
        g["start"] = load_image(start);
        g["latent"]["inputs"]["start_image"] = at("start", 0);
    }
    g
}

/// Wan 2.2 I2V 14B with the lightx2v 4-step LoRAs: two passes, the
/// high-noise model for the first two steps and the low-noise one for the
/// last two. With an end picture, first-last-frame conditioning.
fn wan14b(x: &GraphInput) -> Value {
    let pass = |model: &str, first: bool| {
        let pick = |a: Value, b: Value| if first { a } else { b };
        json!({ "class_type": "KSamplerAdvanced", "inputs": {
            "model": at(model, 0),
            "add_noise": pick(json!("enable"), json!("disable")),
            "noise_seed": pick(json!(x.seed), json!(0)),
            "steps": 4, "cfg": 1, "sampler_name": "euler", "scheduler": "simple",
            "positive": at("cond", 0), "negative": at("cond", 1),
            "latent_image": pick(at("cond", 2), at("highPass", 0)),
            "start_at_step": pick(json!(0), json!(2)),
            "end_at_step": pick(json!(2), json!(10000)),
            "return_with_leftover_noise": pick(json!("enable"), json!("disable")) } })
    };
    let mut g = json!({
        "high": { "class_type": "UNETLoader", "inputs": {
            "unet_name": x.model, "weight_dtype": "default" } },
        "low": { "class_type": "UNETLoader", "inputs": {
            "unet_name": x.companion("lowNoise"), "weight_dtype": "default" } },
        "loraHigh": { "class_type": "LoraLoaderModelOnly", "inputs": {
            "model": at("high", 0), "lora_name": x.companion("loraHigh"), "strength_model": 1 } },
        "loraLow": { "class_type": "LoraLoaderModelOnly", "inputs": {
            "model": at("low", 0), "lora_name": x.companion("loraLow"), "strength_model": 1 } },
        "shiftHigh": { "class_type": "ModelSamplingSD3", "inputs": {
            "model": at("loraHigh", 0), "shift": 5 } },
        "shiftLow": { "class_type": "ModelSamplingSD3", "inputs": {
            "model": at("loraLow", 0), "shift": 5 } },
        "vae": { "class_type": "VAELoader", "inputs": { "vae_name": x.companion("vae") } },
        "cond": { "class_type": "WanImageToVideo", "inputs": {
            "positive": at("positive", 0), "negative": at("negative", 0), "vae": at("vae", 0),
            "width": x.width, "height": x.height, "length": x.frames, "batch_size": 1 } },
        "highPass": pass("shiftHigh", true),
        "lowPass": pass("shiftLow", false),
        "decode": tiled_decode(at("lowPass", 0), at("vae", 0)),
        "video": { "class_type": "CreateVideo", "inputs": {
            "images": at("decode", 0), "fps": x.fps } },
        OUTPUT_NODE: save(x.prefix),
    });
    wan_text(&mut g, x);
    if let Some(start) = x.start_image {
        g["start"] = load_image(start);
        g["cond"]["inputs"]["start_image"] = at("start", 0);
    }
    if let Some(end) = x.end_image {
        g["end"] = load_image(end);
        g["cond"]["class_type"] = json!("WanFirstLastFrameToVideo");
        g["cond"]["inputs"]["end_image"] = at("end", 0);
    }
    g
}

/// Wan 2.2 S2V with the lightx2v 4-step LoRA: the person in the start
/// picture says the speech, in one chunk. As in the template, the first
/// latent frame is doubled before decoding and the first three pictures
/// dropped after.
fn wan_s2v(x: &GraphInput) -> Value {
    let mut g = json!({
        "unet": { "class_type": "UNETLoader", "inputs": {
            "unet_name": x.model, "weight_dtype": "default" } },
        "lora": { "class_type": "LoraLoaderModelOnly", "inputs": {
            "model": at("unet", 0), "lora_name": x.companion("lora"), "strength_model": 1 } },
        "shift": { "class_type": "ModelSamplingSD3", "inputs": {
            "model": at("lora", 0), "shift": 8 } },
        "vae": { "class_type": "VAELoader", "inputs": { "vae_name": x.companion("vae") } },
        "audioEncoder": { "class_type": "AudioEncoderLoader", "inputs": {
            "audio_encoder_name": x.companion("audioEncoder") } },
        "audio": { "class_type": "LoadAudio", "inputs": { "audio": x.audio.unwrap_or("") } },
        "encoded": { "class_type": "AudioEncoderEncode", "inputs": {
            "audio_encoder": at("audioEncoder", 0), "audio": at("audio", 0) } },
        "person": load_image(x.start_image.unwrap_or("")),
        "cond": { "class_type": "WanSoundImageToVideo", "inputs": {
            "positive": at("positive", 0), "negative": at("negative", 0), "vae": at("vae", 0),
            "width": x.width, "height": x.height, "length": x.frames, "batch_size": 1,
            "audio_encoder_output": at("encoded", 0), "ref_image": at("person", 0) } },
        "sampler": { "class_type": "KSampler", "inputs": {
            "seed": x.seed, "steps": 4, "cfg": 1, "sampler_name": "uni_pc",
            "scheduler": "simple", "denoise": 1, "model": at("shift", 0),
            "positive": at("cond", 0), "negative": at("cond", 1),
            "latent_image": at("cond", 2) } },
        "first": { "class_type": "LatentCut", "inputs": {
            "samples": at("sampler", 0), "dim": "t", "index": 0, "amount": 1 } },
        "joined": { "class_type": "LatentConcat", "inputs": {
            "samples1": at("first", 0), "samples2": at("sampler", 0), "dim": "t" } },
        "decode": tiled_decode(at("joined", 0), at("vae", 0)),
        "frames": { "class_type": "ImageFromBatch", "inputs": {
            "image": at("decode", 0), "batch_index": 3, "length": 4096 } },
        "video": { "class_type": "CreateVideo", "inputs": {
            "images": at("frames", 0), "fps": x.fps, "audio": at("audio", 0) } },
        OUTPUT_NODE: save(x.prefix),
    });
    wan_text(&mut g, x);
    g
}

/// The video latent with the start picture put in as node `id`, at
/// `strength`, when there is one (`ltxWithPicture`).
fn ltx_with_picture(
    g: &mut Value,
    id: &str,
    latent: Value,
    strength: f64,
    x: &GraphInput,
) -> Value {
    if x.start_image.is_none() {
        return latent;
    }
    g[id] = json!({ "class_type": "LTXVImgToVideoInplace", "inputs": {
        "vae": at("ckpt", 2), "image": at("picture", 0), "latent": latent,
        "strength": strength, "bypass": false } });
    at(id, 0)
}

/// LTX-2.3 with its distilled LoRA, video and sound together: sampled at
/// half size, then the video latent upscaled ×2 and refined in a short
/// second pass, as the template does. A start picture conditions both.
fn ltx23(x: &GraphInput) -> Value {
    // `Math.round` of a half: up.
    let half = |n: u32| n.div_ceil(2);
    let mut g = json!({
        // The checkpoint, LoRA, text and conditioning both passes use.
        "ckpt": { "class_type": "CheckpointLoaderSimple", "inputs": { "ckpt_name": x.model } },
        "lora": { "class_type": "LoraLoaderModelOnly", "inputs": {
            "model": at("ckpt", 0), "lora_name": x.companion("lora"), "strength_model": 0.5 } },
        "audioVae": { "class_type": "LTXVAudioVAELoader", "inputs": { "ckpt_name": x.model } },
        "text": { "class_type": "LTXAVTextEncoderLoader", "inputs": {
            "text_encoder": x.companion("textEncoder"), "ckpt_name": x.model,
            "device": "default" } },
        "positive": { "class_type": "CLIPTextEncode", "inputs": {
            "text": x.prompt, "clip": at("text", 0) } },
        "negative": { "class_type": "CLIPTextEncode", "inputs": {
            "text": x.negative_or(LTX_NEGATIVE), "clip": at("text", 0) } },
        "cond": { "class_type": "LTXVConditioning", "inputs": {
            "positive": at("positive", 0), "negative": at("negative", 0),
            "frame_rate": x.fps } },
        // Video and sound sampled together at half size.
        "empty": { "class_type": "EmptyLTXVLatentVideo", "inputs": {
            "width": half(x.width), "height": half(x.height), "length": x.frames,
            "batch_size": 1 } },
        "silence": { "class_type": "LTXVEmptyLatentAudio", "inputs": {
            "frames_number": x.frames, "frame_rate": x.fps, "batch_size": 1,
            "audio_vae": at("audioVae", 0) } },
        "sampler": { "class_type": "KSamplerSelect", "inputs": { "sampler_name": "euler" } },
        "firstGuider": { "class_type": "CFGGuider", "inputs": {
            "model": at("lora", 0), "positive": at("cond", 0), "negative": at("cond", 1),
            "cfg": 1 } },
        "firstNoise": { "class_type": "RandomNoise", "inputs": { "noise_seed": x.seed } },
        "firstSigmas": { "class_type": "ManualSigmas", "inputs": {
            "sigmas": "1.0, 0.99375, 0.9875, 0.98125, 0.975, 0.909375, 0.725, 0.421875, 0.0" } },
        "firstPass": { "class_type": "SamplerCustomAdvanced", "inputs": {
            "noise": at("firstNoise", 0), "guider": at("firstGuider", 0),
            "sampler": at("sampler", 0), "sigmas": at("firstSigmas", 0),
            "latent_image": at("firstAv", 0) } },
        "firstSplit": { "class_type": "LTXVSeparateAVLatent", "inputs": {
            "av_latent": at("firstPass", 0) } },
        // The video latent upscaled ×2 and refined, then decoded with its sound.
        "upscaler": { "class_type": "LatentUpscaleModelLoader", "inputs": {
            "model_name": x.companion("upscaler") } },
        "upscaled": { "class_type": "LTXVLatentUpsampler", "inputs": {
            "samples": at("firstSplit", 0), "upscale_model": at("upscaler", 0),
            "vae": at("ckpt", 2) } },
        "crop": { "class_type": "LTXVCropGuides", "inputs": {
            "positive": at("cond", 0), "negative": at("cond", 1),
            "latent": at("firstSplit", 0) } },
        "secondGuider": { "class_type": "CFGGuider", "inputs": {
            "model": at("lora", 0), "positive": at("crop", 0), "negative": at("crop", 1),
            "cfg": 1 } },
        "secondNoise": { "class_type": "RandomNoise", "inputs": { "noise_seed": 42 } },
        "secondSigmas": { "class_type": "ManualSigmas", "inputs": {
            "sigmas": "0.85, 0.7250, 0.4219, 0.0" } },
        "secondPass": { "class_type": "SamplerCustomAdvanced", "inputs": {
            "noise": at("secondNoise", 0), "guider": at("secondGuider", 0),
            "sampler": at("sampler", 0), "sigmas": at("secondSigmas", 0),
            "latent_image": at("secondAv", 0) } },
        "secondSplit": { "class_type": "LTXVSeparateAVLatent", "inputs": {
            "av_latent": at("secondPass", 0) } },
        "decode": tiled_decode(at("secondSplit", 0), at("ckpt", 2)),
        "sound": { "class_type": "LTXVAudioVAEDecode", "inputs": {
            "samples": at("secondSplit", 1), "audio_vae": at("audioVae", 0) } },
        "video": { "class_type": "CreateVideo", "inputs": {
            "images": at("decode", 0), "audio": at("sound", 0), "fps": x.fps } },
        OUTPUT_NODE: save(x.prefix),
    });
    if let Some(start) = x.start_image {
        g["load"] = load_image(start);
        g["scaled"] = json!({ "class_type": "ImageScale", "inputs": {
            "image": at("load", 0), "upscale_method": "lanczos",
            "width": x.width, "height": x.height, "crop": "center" } });
        g["picture"] = json!({ "class_type": "LTXVPreprocess", "inputs": {
            "image": at("scaled", 0), "img_compression": 18 } });
    }
    let first = ltx_with_picture(&mut g, "firstPicture", at("empty", 0), 0.7, x);
    g["firstAv"] = json!({ "class_type": "LTXVConcatAVLatent", "inputs": {
        "video_latent": first, "audio_latent": at("silence", 0) } });
    let second = ltx_with_picture(&mut g, "secondPicture", at("upscaled", 0), 1.0, x);
    g["secondAv"] = json!({ "class_type": "LTXVConcatAVLatent", "inputs": {
        "video_latent": second, "audio_latent": at("firstSplit", 1) } });
    g
}

/// The graph for `family` (`buildVideoGraph`).
pub fn build_graph(family: Family, x: &GraphInput) -> Value {
    match family {
        Family::Wan22Ti2v5b => wan5b(x),
        Family::Wan22I2v14b => wan14b(x),
        Family::Wan22S2v => wan_s2v(x),
        Family::Ltx23 => ltx23(x),
    }
}

// ---- The server -----------------------------------------------------------------

/// The shared client's words, for this section (`toVideoError`).
fn worded(message: &str) -> String {
    message
        .replace("The image backend", "ComfyUI")
        .replace("the image backend", "ComfyUI")
        .replace("Settings → Image generation", SECTION)
}

/// A failed call to `path` as a video error: a server that isn't there is
/// passed over, a refusal is said as ComfyUI said it.
fn video_error(e: ComfyError, path: &str) -> VideoError {
    match e {
        ComfyError::Cancelled => VideoError::cancelled(),
        ComfyError::Unreachable { message } => {
            VideoError::new(VideoErrorKind::Unreachable, worded(&message))
        }
        ComfyError::Timeout { message } => {
            VideoError::new(VideoErrorKind::Timeout, worded(&message))
        }
        ComfyError::Invalid { message } => {
            VideoError::new(VideoErrorKind::Rejected, worded(&message))
        }
        ComfyError::Rejected { status, body } => VideoError {
            status: Some(status),
            ..VideoError::new(
                VideoErrorKind::Rejected,
                worded(&rejection_message(path, status, &body)),
            )
        },
    }
}

fn unconfigured(message: String) -> VideoError {
    VideoError::new(VideoErrorKind::Unconfigured, message)
}

fn rejected(message: impl Into<String>) -> VideoError {
    VideoError::new(VideoErrorKind::Rejected, message)
}

/// One call that a stop drops, through the client's cancel table.
async fn stoppable<T, F>(
    mut call: ComfyCall,
    cancel: &CancellationToken,
    send: impl FnOnce(ComfyCall) -> F,
) -> Result<T, VideoError>
where
    F: std::future::Future<Output = Result<T, ComfyError>>,
{
    let id = uuid::Uuid::new_v4().to_string();
    let path = call.path.clone();
    call.id = Some(id.clone());
    tokio::select! {
        _ = cancel.cancelled() => {
            crate::comfy::comfy_cancel(id);
            Err(VideoError::cancelled())
        }
        out = send(call) => out.map_err(|e| video_error(e, &path)),
    }
}

async fn get_json(
    server: &Server,
    path: &str,
    cancel: &CancellationToken,
) -> Result<Value, VideoError> {
    stoppable(
        call(server, "GET", path, None),
        cancel,
        crate::comfy::comfy_json,
    )
    .await
}

/// The files `family` loads beside its model, by role, from what the server
/// has; and the labels of those it lacks (`resolveCompanions`).
async fn resolve_companions(
    server: &Server,
    family: Family,
    cancel: &CancellationToken,
) -> Result<(BTreeMap<String, String>, Vec<&'static str>), VideoError> {
    let mut lists: BTreeMap<(&str, &str), Vec<String>> = BTreeMap::new();
    let mut found = BTreeMap::new();
    let mut missing = Vec::new();
    for w in wanted(family) {
        let key = (w.class, w.input);
        if let std::collections::btree_map::Entry::Vacant(slot) = lists.entry(key) {
            let info = get_json(server, &format!("/object_info/{}", w.class), cancel).await?;
            slot.insert(options_in(&info, w.class, w.input));
        }
        match pick_companion(&lists[&key], w.patterns) {
            Some(hit) => {
                found.insert(w.role.to_string(), hit);
            }
            None => missing.push(w.label),
        }
    }
    Ok((found, missing))
}

/// Upload a cached file into the server's input folder as `name`; what
/// `LoadImage` or `LoadAudio` takes (`uploadImage`, `uploadCachedAudio`).
/// `overwrite`, so the unique name is kept as it is.
async fn upload(
    server: &Server,
    file: &CachedFile,
    cache: UploadCache,
    name: String,
    run: Run<'_>,
) -> Result<String, VideoError> {
    let env = run.env;
    let parts = crate::comfy::resolve_uploads(
        &env.db,
        &env.audio_dir,
        &env.image_dir,
        vec![UploadFile {
            field: "image".to_string(),
            filename: name,
            hash: Some(file.hash.clone()),
            cache: Some(cache),
            bytes: None,
        }],
    )
    .map_err(|e| video_error(e, UPLOAD_ROUTE))?;
    let body = json!({ "overwrite": "true" });
    let answer = stoppable(
        call(server, "POST", UPLOAD_ROUTE, Some(body)),
        run.cancel,
        |c| crate::comfy::upload_json(c, crate::comfy::COMFYUI, parts, FormShape::Fields),
    )
    .await?;
    let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or("");
    if text("name").is_empty() {
        let what = match cache {
            UploadCache::Image => "the picture",
            UploadCache::Audio => "the speech",
        };
        return Err(rejected(format!(
            "ComfyUI did not say where it put {what}."
        )));
    }
    Ok(match text("subfolder") {
        "" => text("name").to_string(),
        sub => format!("{sub}/{}", text("name")),
    })
}

/// Every file a finished prompt's `output_node` saved, whatever its kind
/// (`historyFiles`): the core SaveVideo node lists a clip under `images`,
/// other savers under `gifs`, `videos` or `audio`. `None` while it runs.
fn history_files(
    history: &Value,
    prompt_id: &str,
    output_node: &str,
) -> Result<Option<Vec<OutputImage>>, String> {
    let run = &history[prompt_id];
    if let Some(failure) = run_failure(run) {
        return Err(failure);
    }
    if run["outputs"].is_null() {
        return Ok(None);
    }
    let out = &run["outputs"][output_node];
    let field = |file: &Value, key: &str, default: &str| {
        file.get(key)
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_string()
    };
    let files: Vec<OutputImage> = ["images", "gifs", "videos", "audio"]
        .iter()
        .filter_map(|key| out.get(key).and_then(Value::as_array))
        .flatten()
        .filter(|file| file.is_object())
        .map(|file| OutputImage {
            filename: field(file, "filename", ""),
            subfolder: field(file, "subfolder", ""),
            kind: field(file, "type", "output"),
        })
        .collect();
    if files.is_empty() {
        return Err(format!(
            "The workflow finished but node \"{output_node}\" saved no files."
        ));
    }
    Ok(Some(files))
}

/// Whether our prompt waits or runs, from the queue; `None` when the queue
/// can't be read or no longer has it.
async fn progress_of(server: &Server, prompt_id: &str) -> Option<VideoProgress> {
    let (running, pending) = queue_state(server).await?;
    if running.iter().any(|id| id == prompt_id) {
        return Some(VideoProgress::phase(VideoPhase::Generating));
    }
    let ahead = pending.iter().position(|id| id == prompt_id)?;
    Some(VideoProgress {
        ahead: (ahead > 0).then_some(ahead as u32),
        ..VideoProgress::phase(VideoPhase::Queued)
    })
}

/// Poll a queued prompt's history until it finishes; the files its output
/// node saved (`awaitPrompt`). A stop or the deadline takes the prompt off
/// the server.
async fn follow(
    server: &Server,
    prompt_id: &str,
    output_node: &str,
    on: Listen<'_>,
    cancel: &CancellationToken,
    poll: Duration,
) -> Result<Vec<OutputImage>, VideoError> {
    let started = Instant::now();
    let path = format!("/history/{}", urlencoding::encode(prompt_id));
    let mut heard: Option<VideoProgress> = None;
    loop {
        if started.elapsed() > VIDEO_TIMEOUT {
            cancel_prompt(server, prompt_id).await;
            return Err(VideoError::new(
                VideoErrorKind::Timeout,
                format!(
                    "ComfyUI did not finish within {}s.",
                    VIDEO_TIMEOUT.as_secs()
                ),
            ));
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                cancel_prompt(server, prompt_id).await;
                return Err(VideoError::cancelled());
            }
            _ = tokio::time::sleep(poll) => {}
        }
        if let Some(now) = progress_of(server, prompt_id).await {
            if heard.as_ref() != Some(&now) {
                on(VideoUpdate::Progress(now.clone()));
                heard = Some(now);
            }
        }
        let history = crate::comfy::comfy_json(call(server, "GET", &path, None))
            .await
            .map_err(|e| video_error(e, &path))?;
        match history_files(&history, prompt_id, output_node) {
            Ok(Some(files)) => return Ok(files),
            Ok(None) => continue,
            Err(failed) => return Err(rejected(failed)),
        }
    }
}

/// The clip in the server's output folder, into the audio cache; what was
/// made (`keep`). `model` is what the answer names.
async fn keep(
    server: &Server,
    file: &OutputImage,
    req: &VideoRequest,
    frames: u32,
    model: &str,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    let Run {
        owner,
        on,
        cancel,
        env,
    } = run;
    on(VideoUpdate::Progress(VideoProgress::phase(
        VideoPhase::Saving,
    )));
    let url = format!(
        "{}{}",
        server.base_url.trim().trim_end_matches('/'),
        view_path(file)
    );
    let mime = if file.filename.to_lowercase().ends_with(".mp4") {
        "video/mp4"
    } else {
        "video/webm"
    };
    let kept_as = (
        owner.conversation_id.as_deref(),
        owner.code_session_id.as_deref(),
    );
    let title = Some(req.title.clone()).filter(|t| !t.is_empty());
    let stored = tokio::select! {
        _ = cancel.cancelled() => return Err(VideoError::cancelled()),
        stored = crate::audio_cache::commands::store_url_in(
            &env.db,
            &env.audio_dir,
            &url,
            &server.api_key,
            Some(mime),
            title.clone(),
            kept_as.0,
            kept_as.1,
        ) => stored,
    }
    .map_err(rejected)?;
    let mut stored = stored;
    if stored.mime == AVI {
        stored = crate::video::commands::cache_webm_in(
            &env.db,
            &env.audio_dir,
            &stored.hash,
            title,
            kept_as,
            &env.overrides,
        )
        .await
        .map_err(rejected)?;
    }
    let made = what_was_made(
        env,
        &stored.hash,
        (req.width, req.height, frames, f64::from(req.fps)),
    )
    .await;
    Ok(VideoResult {
        url: cache_url_of(&stored.hash),
        hash: stored.hash,
        mime: stored.mime,
        width: made.width,
        height: made.height,
        frames: made.frames,
        fps: made.fps,
        seed: req.seed,
        model: model.to_string(),
        has_audio: made.has_audio,
        cost_usd: None,
        kept: false,
        continued: false,
        held: None,
    })
}

fn server_of(entry: &Entry) -> Server {
    Server {
        base_url: entry.url.trim().to_string(),
        api_key: entry.api_key.clone(),
    }
}

/// `entry`'s family, or why it can't make anything (`familyOf`).
fn ready_family(entry: &Entry) -> Result<Family, VideoError> {
    if entry.url.trim().is_empty() {
        return Err(unconfigured(format!(
            "No ComfyUI server is set — {SECTION}."
        )));
    }
    let model = entry.model.trim();
    if model.is_empty() {
        return Err(unconfigured(format!(
            "{} has no model chosen — {SECTION}.",
            entry.name
        )));
    }
    family_of(model)
        .ok_or_else(|| unconfigured(format!("{model} is not a video model Haruspex can run.")))
}

/// What `entry`'s model can do: its family's, without asking the server
/// (`capabilities()`).
pub(super) async fn capabilities(
    entry: &Entry,
    _env: &Env,
    _cancel: &CancellationToken,
) -> Result<VideoCaps, VideoError> {
    ready_family(entry).map(caps_of)
}

/// Upload what `req` sends, run its family's graph and keep the clip
/// (`generateOn`).
pub(super) async fn generate(
    entry: &Entry,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
    let family = ready_family(entry)?;
    let caps = caps_of(family);
    let server = server_of(entry);
    let model = entry.model.trim();
    let (found, missing) = resolve_companions(&server, family, run.cancel).await?;
    if !missing.is_empty() {
        return Err(unconfigured(format!(
            "Missing on the server: {}. {SECTION} → Install adds them.",
            missing.join(", ")
        )));
    }
    if req.audio.is_some() && !caps.speech {
        return Err(rejected(format!(
            "{} can't make someone speak.",
            entry.name
        )));
    }
    if req.end_image.is_some() && !caps.end_image {
        return Err(rejected(format!("{} can't end on a picture.", entry.name)));
    }
    // Unique per clip, so two at once aren't confused on the server.
    let client_id = uuid::Uuid::new_v4().to_string();
    let mut pictures = [None, None];
    for (slot, (file, role)) in pictures
        .iter_mut()
        .zip([(&req.start_image, "start"), (&req.end_image, "end")])
    {
        if let Some(file) = file {
            let name = format!("haruspex-{role}-{client_id}.png");
            *slot = Some(upload(&server, file, UploadCache::Image, name, run).await?);
        }
    }
    let [start, end] = pictures;
    let audio = match &req.audio {
        Some(file) => {
            let ext = file
                .name
                .rsplit_once('.')
                .map(|(_, ext)| ext)
                .filter(|ext| !ext.is_empty())
                .unwrap_or("wav");
            let name = format!("haruspex-speech-{client_id}.{ext}");
            Some(upload(&server, file, UploadCache::Audio, name, run).await?)
        }
        None => None,
    };
    let most = caps.limits.max_frames.unwrap_or(req.frames);
    let frames = step_frames(req.frames.min(most), caps.frame_step);
    let prefix = format!("haruspex/{client_id}");
    let graph = build_graph(
        family,
        &GraphInput {
            model,
            companions: &found,
            prompt: &req.prompt,
            negative_prompt: &req.negative_prompt,
            width: req.width,
            height: req.height,
            frames,
            fps: req.fps,
            seed: req.seed,
            start_image: start.as_deref(),
            end_image: end.as_deref(),
            audio: audio.as_deref(),
            prefix: &prefix,
        },
    );
    // Not stoppable: a prompt sent and abandoned would still run. A stop
    // while it is being sent takes it off the queue once it is there.
    let body = json!({ "prompt": graph, "client_id": client_id });
    let sent = crate::comfy::comfy_json(call(&server, "POST", "/prompt", Some(body)))
        .await
        .map_err(|e| video_error(e, "/prompt"))?;
    let prompt_id = sent
        .get("prompt_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| rejected("ComfyUI queued nothing for this workflow."))?
        .to_string();
    if run.cancel.is_cancelled() {
        cancel_prompt(&server, &prompt_id).await;
        return Err(VideoError::cancelled());
    }
    let handle = VideoJobHandle {
        backend: KIND.to_string(),
        base_url: server.base_url.clone(),
        id: prompt_id.clone(),
        model: model.to_string(),
        key_id: entry.key_id.clone(),
        entry_id: entry.id.clone(),
        extra: BTreeMap::from([
            ("clientId".to_string(), client_id.clone()),
            ("outputNode".to_string(), OUTPUT_NODE.to_string()),
            ("frames".to_string(), frames.to_string()),
        ]),
    };
    (run.on)(VideoUpdate::Handed(handle.clone()));
    (run.on)(VideoUpdate::Progress(VideoProgress::phase(
        VideoPhase::Queued,
    )));
    let files = follow(
        &server,
        &prompt_id,
        OUTPUT_NODE,
        run.on,
        run.cancel,
        run.env.poll * 2,
    )
    .await?;
    let made = keep(&server, &files[0], req, frames, &entry.name, run).await?;
    Ok((made, Some(handle)))
}

/// Follow a prompt an earlier run sent, on the server its handle names
/// (`resume`). `entry` is the model it was sent for, when it still is.
pub(super) async fn resume(
    entry: Option<&Entry>,
    handle: &VideoJobHandle,
    api_key: &str,
    req: &VideoRequest,
    run: Run<'_>,
) -> Result<VideoResult, VideoError> {
    let server = Server {
        base_url: handle.base_url.clone(),
        api_key: api_key.to_string(),
    };
    let output_node = handle
        .extra
        .get("outputNode")
        .map_or(OUTPUT_NODE, String::as_str);
    let frames = handle
        .extra
        .get("frames")
        .and_then(|f| f.parse::<u32>().ok())
        .filter(|f| *f > 0)
        .unwrap_or(req.frames);
    let name = entry
        .filter(|e| e.id == handle.entry_id && e.model.trim() == handle.model)
        .map_or(handle.model.as_str(), |e| e.name.as_str());
    // Neither waiting, running nor in the history: the server has lost it
    // (restarted, or its history was cleared).
    let path = format!("/history/{}", urlencoding::encode(&handle.id));
    let done = get_json(&server, &path, run.cancel)
        .await
        .ok()
        .and_then(|h| history_files(&h, &handle.id, output_node).ok().flatten());
    let files = match done {
        Some(files) => files,
        None => {
            if let Some((running, pending)) = queue_state(&server).await {
                if !running.iter().chain(&pending).any(|id| *id == handle.id) {
                    return Err(VideoError {
                        status: Some(404),
                        ..rejected("ComfyUI no longer has this job.")
                    });
                }
            }
            follow(
                &server,
                &handle.id,
                output_node,
                run.on,
                run.cancel,
                run.env.poll * 2,
            )
            .await?
        }
    };
    keep(&server, &files[0], req, frames, name, run).await
}

/// ComfyUI keeps nothing for a later clip, so there is nothing to let go of.
pub(super) async fn release(_handle: &VideoJobHandle, _api_key: &str) {}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::body::Bytes;
    use axum::extract::{Path, Query, State};
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    use axum::{Json, Router};

    use super::super::video::{generate_passing_on, route, runs_here, Owner};
    use super::super::video_toolchest::fake::caches;
    use super::*;

    const TI2V: &str = "wan2.2_ti2v_5B_fp16.safetensors";
    const I2V_HIGH: &str = "wan2.2_i2v_high_noise_14B_fp8_scaled.safetensors";
    const I2V_LOW: &str = "wan2.2_i2v_low_noise_14B_fp8_scaled.safetensors";
    const S2V: &str = "wan2.2_s2v_14B_bf16.safetensors";
    const LTX: &str = "ltx-2.3-22b-dev-fp8.safetensors";

    /// What the fake server was asked, and how it answers.
    #[derive(Default)]
    struct Seen {
        prompts: Vec<Value>,
        uploads: Vec<String>,
        polls: usize,
        /// History polls that say "not yet" before the clip is there.
        not_yet: usize,
        running: bool,
        /// The queue is empty and the history too: a lost prompt.
        lost: bool,
        interrupted: Vec<Value>,
        deleted: Vec<Value>,
        refuse: Option<Value>,
        /// Loaders that list nothing.
        bare: Vec<&'static str>,
    }

    type Shared = Arc<Mutex<Seen>>;

    fn object_info(node: &str, bare: bool) -> Value {
        let (input, names): (&str, Vec<&str>) = match node {
            "UNETLoader" => ("unet_name", vec![TI2V, I2V_HIGH, I2V_LOW, S2V]),
            "CheckpointLoaderSimple" => ("ckpt_name", vec![LTX]),
            "CLIPLoader" => ("clip_name", vec!["umt5_xxl_fp8_e4m3fn_scaled.safetensors"]),
            "VAELoader" => (
                "vae_name",
                vec!["wan2.2_vae.safetensors", "wan_2.1_vae.safetensors"],
            ),
            "LoraLoaderModelOnly" => (
                "lora_name",
                vec![
                    "wan2.2_i2v_lightx2v_4steps_lora_v1_high_noise.safetensors",
                    "wan2.2_i2v_lightx2v_4steps_lora_v1_low_noise.safetensors",
                    "wan2.2_t2v_lightx2v_4steps_lora_v1.1_high_noise.safetensors",
                    "ltx-2.3-22b-distilled-lora-384.safetensors",
                ],
            ),
            "AudioEncoderLoader" => (
                "audio_encoder_name",
                vec!["wav2vec2_large_english_fp16.safetensors"],
            ),
            "LTXAVTextEncoderLoader" => {
                ("text_encoder", vec!["gemma_3_12B_it_fp4_mixed.safetensors"])
            }
            "LatentUpscaleModelLoader" => (
                "model_name",
                vec!["ltx-2.3-spatial-upscaler-x2-1.0.safetensors"],
            ),
            _ => ("x", vec![]),
        };
        let names = if bare { vec![] } else { names };
        json!({ node: { "input": { "required": { input: [names] } } } })
    }

    async fn server(seen: Shared) -> String {
        let app = Router::new()
            .route(
                "/object_info/{node}",
                get(
                    |State(seen): State<Shared>, Path(node): Path<String>| async move {
                        let bare = seen.lock().unwrap().bare.contains(&node.as_str());
                        Json(object_info(&node, bare))
                    },
                ),
            )
            .route(
                "/upload/image",
                post(|State(seen): State<Shared>, body: Bytes| async move {
                    let text = String::from_utf8_lossy(&body).into_owned();
                    let name = text
                        .split("filename=\"")
                        .nth(1)
                        .and_then(|rest| rest.split('"').next())
                        .unwrap_or("")
                        .to_string();
                    assert!(text.contains("name=\"overwrite\"\r\n\r\ntrue"), "{text}");
                    seen.lock().unwrap().uploads.push(text);
                    Json(json!({ "name": name, "subfolder": "", "type": "input" }))
                }),
            )
            .route(
                "/prompt",
                post(
                    |State(seen): State<Shared>, Json(body): Json<Value>| async move {
                        let mut s = seen.lock().unwrap();
                        s.prompts.push(body);
                        match s.refuse.clone() {
                            Some(refusal) => (StatusCode::BAD_REQUEST, Json(refusal)),
                            None => (StatusCode::OK, Json(json!({ "prompt_id": "p-1" }))),
                        }
                    },
                ),
            )
            .route(
                "/history/{id}",
                get(
                    |State(seen): State<Shared>, Path(id): Path<String>| async move {
                        let mut s = seen.lock().unwrap();
                        s.polls += 1;
                        if s.lost || s.polls <= s.not_yet {
                            return Json(json!({}));
                        }
                        Json(
                            json!({ id: { "status": { "status_str": "success", "completed": true },
                            "outputs": { "save": { "images": [
                                { "filename": "haruspex/clip_00001_.webm", "subfolder": "",
                                  "type": "output", "animated": [true] }
                            ] } } } }),
                        )
                    },
                ),
            )
            .route(
                "/view",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(
                        q.get("filename").map(String::as_str),
                        Some("haruspex/clip_00001_.webm")
                    );
                    (
                        [(axum::http::header::CONTENT_TYPE, "video/webm")],
                        b"WEBM clip".to_vec(),
                    )
                }),
            )
            .route(
                "/queue",
                get(|State(seen): State<Shared>| async move {
                    let s = seen.lock().unwrap();
                    if s.lost {
                        Json(json!({ "queue_running": [], "queue_pending": [] }))
                    } else if s.running {
                        Json(json!({ "queue_running": [[0, "p-1"]], "queue_pending": [] }))
                    } else {
                        Json(json!({ "queue_running": [[0, "other"]],
                            "queue_pending": [[1, "x"], [2, "p-1"]] }))
                    }
                })
                .post(
                    |State(seen): State<Shared>, Json(body): Json<Value>| async move {
                        seen.lock().unwrap().deleted.push(body);
                        Json(json!({}))
                    },
                ),
            )
            .route(
                "/interrupt",
                post(
                    |State(seen): State<Shared>, Json(body): Json<Value>| async move {
                        seen.lock().unwrap().interrupted.push(body);
                        Json(json!({}))
                    },
                ),
            )
            .with_state(seen);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    fn entry(id: &str, url: &str, model: &str) -> Entry {
        Entry {
            id: id.to_string(),
            name: id.to_string(),
            backend: KIND.to_string(),
            url: url.to_string(),
            key_id: "k".to_string(),
            model: model.to_string(),
            ..Entry::default()
        }
    }

    fn request() -> VideoRequest {
        VideoRequest {
            title: "Fox".into(),
            prompt: "a fox runs".into(),
            width: 1280,
            height: 704,
            frames: 49,
            fps: 24,
            seed: 7,
            ..VideoRequest::default()
        }
    }

    fn run_with<'a>(
        owner: &'a Owner,
        on: Listen<'a>,
        cancel: &'a CancellationToken,
        env: &'a Env,
    ) -> Run<'a> {
        Run {
            owner,
            on,
            cancel,
            env,
        }
    }

    /// The one node of `class` in the graph sent.
    fn node_of<'a>(graph: &'a Value, class: &str) -> &'a Value {
        graph
            .as_object()
            .unwrap()
            .values()
            .find(|n| n["class_type"] == class)
            .unwrap_or_else(|| panic!("no {class} in {graph}"))
    }

    fn png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn a_file_s_name_says_its_family_and_the_family_its_caps() {
        assert_eq!(family_of(TI2V), Some(Family::Wan22Ti2v5b));
        assert_eq!(
            family_of(&format!("video/{I2V_HIGH}")),
            Some(Family::Wan22I2v14b)
        );
        // The low-noise file is a companion, not a model.
        assert_eq!(family_of(I2V_LOW), None);
        assert_eq!(family_of(S2V), Some(Family::Wan22S2v));
        assert_eq!(family_of(LTX), Some(Family::Ltx23));
        assert_eq!(family_of("ltx-2.3-22b.gguf"), None);
        assert_eq!(family_of("sd15.safetensors"), None);

        let ti2v = caps_of(Family::Wan22Ti2v5b);
        assert!(ti2v.text && ti2v.start_image && !ti2v.end_image && !ti2v.sound);
        assert_eq!(
            (ti2v.limits.default_size.as_str(), ti2v.limits.fixed_fps),
            ("1280x704", Some(24))
        );
        assert_eq!((ti2v.limits.max_frames, ti2v.frame_step), (Some(121), 4));
        assert_eq!(
            (ti2v.licence.as_str(), ti2v.commercial_use),
            ("Apache 2.0", Some(true))
        );
        let i2v = caps_of(Family::Wan22I2v14b);
        assert!(!i2v.text && i2v.start_image && i2v.end_image);
        assert_eq!(
            (i2v.limits.default_fps, i2v.limits.default_frames),
            (16, 81)
        );
        assert_eq!(i2v.limits.max_size.as_deref(), Some("1280x720"));
        let s2v = caps_of(Family::Wan22S2v);
        assert!(s2v.speech && s2v.needs_speech && !s2v.text);
        assert_eq!(s2v.limits.max_frames, Some(77));
        let ltx = caps_of(Family::Ltx23);
        assert!(ltx.text && ltx.sound && !ltx.end_image);
        assert_eq!(
            (ltx.frame_step, ltx.limits.max_frames, ltx.limits.fixed_fps),
            (8, Some(241), None)
        );
        assert_eq!(ltx.commercial_use, Some(false));
        assert!(ltx.licence.starts_with("LTX-2 Community License"));
    }

    #[tokio::test]
    async fn caps_say_what_is_not_set_up_without_asking_the_server() {
        let c = caches();
        let cancel = CancellationToken::new();
        // Nothing listens on port 9: a probe would fail as unreachable.
        let away = "http://127.0.0.1:9";
        let caps = capabilities(&entry("w", away, TI2V), &c.env, &cancel)
            .await
            .unwrap();
        assert!(caps.text);
        let no_model = capabilities(&entry("Comfy", away, ""), &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            no_model.message,
            "Comfy has no model chosen — Settings → Video generation."
        );
        assert!(no_model.pass_over());
        let unknown = capabilities(&entry("w", away, "sd15.safetensors"), &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            unknown.message,
            "sd15.safetensors is not a video model Haruspex can run."
        );
        let no_url = capabilities(&entry("w", " ", TI2V), &c.env, &cancel)
            .await
            .unwrap_err();
        assert_eq!(
            no_url.message,
            "No ComfyUI server is set — Settings → Video generation."
        );
        assert_eq!(no_url.kind, VideoErrorKind::Unconfigured);
    }

    #[tokio::test]
    async fn a_text_clip_runs_the_ti2v_graph_and_is_kept() {
        let seen: Shared = Arc::new(Mutex::new(Seen {
            not_yet: 2,
            ..Seen::default()
        }));
        let base = server(seen.clone()).await;
        let c = caches();
        let heard = Mutex::new(Vec::new());
        let on = |u: VideoUpdate| heard.lock().unwrap().push(u);
        let cancel = CancellationToken::new();
        let (made, handle) = generate(
            &entry("wan", &base, TI2V),
            &request(),
            run_with(&c.owner, &on, &cancel, &c.env),
        )
        .await
        .unwrap();

        let s = seen.lock().unwrap();
        assert!(s.uploads.is_empty());
        let sent = &s.prompts[0];
        let client_id = sent["client_id"].as_str().unwrap();
        let graph = &sent["prompt"];
        assert_eq!(node_of(graph, "UNETLoader")["inputs"]["unet_name"], TI2V);
        assert_eq!(
            node_of(graph, "VAELoader")["inputs"]["vae_name"],
            "wan2.2_vae.safetensors"
        );
        assert_eq!(
            node_of(graph, "CLIPLoader")["inputs"]["clip_name"],
            "umt5_xxl_fp8_e4m3fn_scaled.safetensors"
        );
        assert_eq!(graph["positive"]["inputs"]["text"], "a fox runs");
        // No negative prompt asked for: Wan's own.
        assert_eq!(graph["negative"]["inputs"]["text"], WAN_NEGATIVE);
        let latent = &node_of(graph, "Wan22ImageToVideoLatent")["inputs"];
        assert_eq!(
            (&latent["width"], &latent["height"], &latent["length"]),
            (&json!(1280), &json!(704), &json!(49))
        );
        assert!(latent.get("start_image").is_none());
        assert_eq!(node_of(graph, "KSampler")["inputs"]["seed"], 7);
        assert_eq!(node_of(graph, "CreateVideo")["inputs"]["fps"], 24);
        let save = &graph[OUTPUT_NODE];
        assert_eq!(save["class_type"], "SaveVideo");
        assert_eq!(
            save["inputs"]["filename_prefix"],
            format!("haruspex/{client_id}")
        );
        assert_eq!(s.polls, 3, "two not-yets, then done");

        assert_eq!(made.model, "wan");
        assert_eq!((made.width, made.height, made.frames), (1280, 704, 49));
        assert_eq!((made.seed, made.mime.as_str()), (7, "video/webm"));
        assert!(made.url.ends_with(&made.hash));
        let bytes =
            crate::audio_cache::commands::read_bytes(&c.env.db, &c.env.audio_dir, &made.hash)
                .unwrap();
        assert_eq!(bytes, b"WEBM clip");

        let handle = handle.unwrap();
        assert_eq!((handle.backend.as_str(), handle.id.as_str()), (KIND, "p-1"));
        assert_eq!(
            (handle.model.as_str(), handle.entry_id.as_str()),
            (TI2V, "wan")
        );
        assert_eq!(handle.extra["clientId"], client_id);
        assert_eq!(handle.extra["frames"], "49");
        let heard = heard.lock().unwrap().clone();
        assert_eq!(heard[0], VideoUpdate::Handed(handle));
        // Second of those waiting: one ahead of it.
        assert!(heard.contains(&VideoUpdate::Progress(VideoProgress {
            ahead: Some(1),
            ..VideoProgress::phase(VideoPhase::Queued)
        })));
        assert_eq!(
            heard.last(),
            Some(&VideoUpdate::Progress(VideoProgress::phase(
                VideoPhase::Saving
            )))
        );
    }

    #[tokio::test]
    async fn a_start_picture_is_uploaded_and_frames_fit_the_family() {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let base = server(seen.clone()).await;
        let c = caches();
        let picture = crate::image_cache::commands::store_generated(
            &c.env.db,
            &c.env.image_dir,
            &png(),
            "image/png".into(),
            4,
            2,
            None,
        )
        .unwrap();
        let req = VideoRequest {
            start_image: Some(CachedFile {
                name: "fox.png".into(),
                hash: picture,
            }),
            // Past the 5B's 121 and off its step: cut to fit.
            frames: 200,
            ..request()
        };
        let cancel = CancellationToken::new();
        let (made, _) = generate(
            &entry("wan", &base, TI2V),
            &req,
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap();
        assert_eq!(made.frames, 121);
        let s = seen.lock().unwrap();
        assert_eq!(s.uploads.len(), 1);
        assert!(s.uploads[0].contains("name=\"image\"; filename=\"haruspex-start-"));
        assert!(s.uploads[0].contains("PNG"));
        let graph = &s.prompts[0]["prompt"];
        let start = graph["start"]["inputs"]["image"].as_str().unwrap();
        assert!(
            start.starts_with("haruspex-start-") && start.ends_with(".png"),
            "{start}"
        );
        assert_eq!(
            graph["latent"]["inputs"]["start_image"],
            json!(["start", 0])
        );
        assert_eq!(graph["latent"]["inputs"]["length"], 121);
    }

    #[tokio::test]
    async fn speech_goes_up_and_into_the_s2v_graph() {
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let base = server(seen.clone()).await;
        let c = caches();
        let picture = crate::image_cache::commands::store_generated(
            &c.env.db,
            &c.env.image_dir,
            &png(),
            "image/png".into(),
            4,
            2,
            None,
        )
        .unwrap();
        let speech = crate::audio_cache::commands::store_bytes(
            &c.env.db,
            &c.env.audio_dir,
            b"RIFF fake speech",
            "audio/wav",
            None,
            None,
        )
        .unwrap();
        let req = VideoRequest {
            start_image: Some(CachedFile {
                name: "face.png".into(),
                hash: picture,
            }),
            audio: Some(CachedFile {
                name: "line.mp3".into(),
                hash: speech.hash,
            }),
            width: 832,
            height: 480,
            frames: 77,
            fps: 16,
            ..request()
        };
        let cancel = CancellationToken::new();
        generate(
            &entry("s2v", &base, S2V),
            &req,
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap();
        {
            let s = seen.lock().unwrap();
            assert_eq!(s.uploads.len(), 2);
            assert!(s.uploads[1].contains("RIFF fake speech"));
            let graph = &s.prompts[0]["prompt"];
            let audio = graph["audio"]["inputs"]["audio"].as_str().unwrap();
            assert!(
                audio.starts_with("haruspex-speech-") && audio.ends_with(".mp3"),
                "{audio}"
            );
            assert!(graph["person"]["inputs"]["image"]
                .as_str()
                .unwrap()
                .starts_with("haruspex-start-"));
            let cond = &node_of(graph, "WanSoundImageToVideo")["inputs"];
            assert_eq!((&cond["length"], &cond["width"]), (&json!(77), &json!(832)));
            assert_eq!(
                node_of(graph, "AudioEncoderLoader")["inputs"]["audio_encoder_name"],
                "wav2vec2_large_english_fp16.safetensors"
            );
            assert_eq!(
                graph["lora"]["inputs"]["lora_name"],
                "wan2.2_t2v_lightx2v_4steps_lora_v1.1_high_noise.safetensors"
            );
            assert_eq!(graph["video"]["inputs"]["audio"], json!(["audio", 0]));

            // A model that can't speak is refused before anything is sent.
        }
        let e = generate(
            &entry("wan", &base, TI2V),
            &req,
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(e.message, "wan can't make someone speak.");
        assert_eq!(seen.lock().unwrap().prompts.len(), 1);
    }

    #[test]
    fn the_14b_ends_on_a_picture_and_ltx_samples_at_half_size() {
        let found: BTreeMap<String, String> = [
            ("lowNoise", I2V_LOW),
            ("loraHigh", "hi.safetensors"),
            ("loraLow", "lo.safetensors"),
            ("vae", "v"),
            ("textEncoder", "t"),
            ("lora", "l"),
            ("upscaler", "u"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let x = GraphInput {
            model: I2V_HIGH,
            companions: &found,
            prompt: "p",
            negative_prompt: " blur ",
            width: 832,
            height: 480,
            frames: 81,
            fps: 16,
            seed: 9,
            start_image: Some("a.png"),
            end_image: Some("b.png"),
            audio: None,
            prefix: "haruspex/x",
        };
        let g = build_graph(Family::Wan22I2v14b, &x);
        assert_eq!(g["cond"]["class_type"], "WanFirstLastFrameToVideo");
        assert_eq!(g["cond"]["inputs"]["end_image"], json!(["end", 0]));
        assert_eq!(g["low"]["inputs"]["unet_name"], I2V_LOW);
        assert_eq!(g["highPass"]["inputs"]["noise_seed"], 9);
        assert_eq!(g["lowPass"]["inputs"]["noise_seed"], 0);
        assert_eq!(
            g["lowPass"]["inputs"]["latent_image"],
            json!(["highPass", 0])
        );
        assert_eq!(g["negative"]["inputs"]["text"], "blur");
        let plain = build_graph(
            Family::Wan22I2v14b,
            &GraphInput {
                end_image: None,
                ..x
            },
        );
        assert_eq!(plain["cond"]["class_type"], "WanImageToVideo");

        let ltx = build_graph(
            Family::Ltx23,
            &GraphInput {
                model: LTX,
                width: 1281,
                start_image: None,
                end_image: None,
                ..x
            },
        );
        assert_eq!(ltx["empty"]["inputs"]["width"], 641);
        assert_eq!(ltx["empty"]["inputs"]["height"], 240);
        assert!(ltx.get("firstPicture").is_none());
        assert_eq!(
            ltx["firstAv"]["inputs"]["video_latent"],
            json!(["empty", 0])
        );
        assert_eq!(ltx["video"]["inputs"]["audio"], json!(["sound", 0]));
        assert_eq!(ltx["firstNoise"]["inputs"]["noise_seed"], 9);
        let with = build_graph(
            Family::Ltx23,
            &GraphInput {
                model: LTX,
                end_image: None,
                ..x
            },
        );
        assert_eq!(
            with["secondAv"]["inputs"]["video_latent"],
            json!(["secondPicture", 0])
        );
        assert_eq!(with["load"]["inputs"]["image"], "a.png");
    }

    #[tokio::test]
    async fn a_rejected_graph_stops_and_a_missing_file_passes_over() {
        let seen: Shared = Arc::new(Mutex::new(Seen {
            refuse: Some(
                json!({ "error": { "message": "Prompt outputs failed validation" },
                "node_errors": { "save": { "class_type": "SaveVideo",
                    "errors": [{ "type": "required_input_missing",
                        "message": "Required input is missing", "details": "video" }] } } }),
            ),
            ..Seen::default()
        }));
        let base = server(seen.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let heard = Mutex::new(Vec::new());
        let on = |u: VideoUpdate| heard.lock().unwrap().push(u);
        let e = generate(
            &entry("wan", &base, TI2V),
            &request(),
            run_with(&c.owner, &on, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, VideoErrorKind::Rejected);
        assert_eq!(e.status, Some(400));
        assert_eq!(e.message, "ComfyUI refused /prompt: SaveVideo — video.");
        assert!(!e.pass_over());
        assert!(heard.lock().unwrap().is_empty(), "never handed over");

        seen.lock().unwrap().bare = vec!["AudioEncoderLoader"];
        let e = generate(
            &entry("s2v", &base, S2V),
            &request(),
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(
            e.message,
            "Missing on the server: the wav2vec2 audio encoder. Settings → Video generation → Install adds them."
        );
        assert!(e.pass_over());
    }

    #[tokio::test]
    async fn a_stop_takes_ours_off_the_queue_or_interrupts_it() {
        for running in [false, true] {
            let seen: Shared = Arc::new(Mutex::new(Seen {
                not_yet: usize::MAX,
                running,
                ..Seen::default()
            }));
            let base = server(seen.clone()).await;
            let c = caches();
            let cancel = CancellationToken::new();
            let stop = cancel.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(80)).await;
                stop.cancel();
            });
            let e = generate(
                &entry("wan", &base, TI2V),
                &request(),
                run_with(&c.owner, &|_| {}, &cancel, &c.env),
            )
            .await
            .unwrap_err();
            assert_eq!(e.kind, VideoErrorKind::Cancelled);
            let s = seen.lock().unwrap();
            if running {
                assert_eq!(s.interrupted, vec![json!({ "prompt_id": "p-1" })]);
                assert!(s.deleted.is_empty());
            } else {
                assert_eq!(s.deleted, vec![json!({ "delete": ["p-1"] })]);
                assert!(s.interrupted.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn a_prompt_is_followed_again_from_its_handle() {
        let seen: Shared = Arc::new(Mutex::new(Seen {
            not_yet: 1,
            running: true,
            ..Seen::default()
        }));
        let base = server(seen.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let handle = VideoJobHandle {
            backend: KIND.into(),
            base_url: base.clone(),
            id: "p-1".into(),
            model: TI2V.into(),
            entry_id: "wan".into(),
            extra: BTreeMap::from([
                ("outputNode".to_string(), OUTPUT_NODE.to_string()),
                ("frames".to_string(), "33".to_string()),
            ]),
            ..VideoJobHandle::default()
        };
        let wan = entry("wan", &base, TI2V);
        let run = run_with(&c.owner, &|_| {}, &cancel, &c.env);
        let made = resume(Some(&wan), &handle, "", &request(), run)
            .await
            .unwrap();
        assert_eq!((made.model.as_str(), made.frames), ("wan", 33));
        // A model since changed is named by its file.
        let made = resume(None, &handle, "", &request(), run).await.unwrap();
        assert_eq!(made.model, TI2V);

        seen.lock().unwrap().lost = true;
        let e = resume(Some(&wan), &handle, "", &request(), run)
            .await
            .unwrap_err();
        assert_eq!(e.message, "ComfyUI no longer has this job.");
        assert_eq!(e.status, Some(404));
    }

    #[tokio::test]
    async fn a_server_that_is_away_is_passed_over() {
        let c = caches();
        let cancel = CancellationToken::new();
        let e = generate(
            &entry("wan", "http://127.0.0.1:9", TI2V),
            &request(),
            run_with(&c.owner, &|_| {}, &cancel, &c.env),
        )
        .await
        .unwrap_err();
        assert_eq!(e.kind, VideoErrorKind::Unreachable, "{e}");
        assert!(e.pass_over());
        assert!(!e.message.contains("image backend"), "{e}");
    }

    #[tokio::test]
    async fn the_router_runs_a_comfyui_model_here() {
        assert!(runs_here(KIND));
        let seen: Shared = Arc::new(Mutex::new(Seen::default()));
        let base = server(seen.clone()).await;
        let c = caches();
        let cancel = CancellationToken::new();
        let need = haruspex_core::job_video::VideoNeed {
            text: true,
            sound: true,
            ..Default::default()
        };
        // The away one passes over; the 5B can't make sound; LTX can.
        let on = [
            entry("away", "http://127.0.0.1:9", "nope.safetensors"),
            entry("wan", &base, TI2V),
            entry("ltx", &base, LTX),
        ];
        let routed = route(&on, &need, None, &[], &c.env, &cancel).await.unwrap();
        assert_eq!(routed.entry.id, "ltx");
        assert!(routed.caps.sound);
        let req = VideoRequest {
            frames: 50,
            ..request()
        };
        let run = run_with(&c.owner, &|_| {}, &cancel, &c.env);
        let passed = generate_passing_on(&on, routed, &req, false, true, run)
            .await
            .unwrap();
        assert_eq!(passed.made.model, "ltx");
        // In eights: 50 frames come down to 49.
        assert_eq!(passed.made.frames, 49);
        let s = seen.lock().unwrap();
        let graph = &s.prompts[0]["prompt"];
        assert_eq!(graph["ckpt"]["inputs"]["ckpt_name"], LTX);
        assert_eq!(
            graph["text"]["inputs"]["text_encoder"],
            "gemma_3_12B_it_fp4_mixed.safetensors"
        );
        assert_eq!(
            graph["upscaler"]["inputs"]["model_name"],
            "ltx-2.3-spatial-upscaler-x2-1.0.safetensors"
        );
        assert_eq!(graph["empty"]["inputs"]["length"], 49);
    }

    /// One second of clip on a real ComfyUI, at the family's default size:
    /// `HARUSPEX_VIDEO_COMFY=http://host:8188 cargo test -- --ignored
    /// live_comfy_clip` (`HARUSPEX_VIDEO_COMFY_MODEL` names the diffusion
    /// file; Wan 2.2 TI2V 5B by default). `HARUSPEX_LIVE_OUT` keeps the clip.
    #[tokio::test]
    #[ignore]
    async fn live_comfy_clip() {
        let var = |k: &str, or: &str| std::env::var(k).unwrap_or_else(|_| or.to_string());
        let base = var("HARUSPEX_VIDEO_COMFY", "http://asmodean:8188");
        let model = var("HARUSPEX_VIDEO_COMFY_MODEL", TI2V);
        let live = entry("live", &base, &model);
        let mut c = caches();
        c.env.poll = super::super::video::POLL;
        let cancel = CancellationToken::new();
        let caps = capabilities(&live, &c.env, &cancel).await.unwrap();
        let fit = haruspex_core::job_video::fit_clip(
            &caps.limits,
            &model,
            Some(1.0),
            false,
            caps.frame_step,
        );
        let req = VideoRequest {
            title: "Live".into(),
            prompt: "a red fox trots through fresh snow, side view".into(),
            width: fit.width,
            height: fit.height,
            frames: fit.frames,
            fps: fit.fps,
            seed: 7,
            ..VideoRequest::default()
        };
        let last = Mutex::new(String::new());
        let on = |u: VideoUpdate| {
            let line = format!("{u:?}");
            let mut last = last.lock().unwrap();
            if *last != line {
                eprintln!("{line}");
                *last = line;
            }
        };
        let started = std::time::Instant::now();
        let (made, _) = generate(&live, &req, run_with(&c.owner, &on, &cancel, &c.env))
            .await
            .unwrap();
        eprintln!("{made:?} in {:?}", started.elapsed());
        if let Ok(out) = std::env::var("HARUSPEX_LIVE_OUT") {
            std::fs::create_dir_all(&out).unwrap();
            for file in std::fs::read_dir(&c.env.audio_dir).unwrap().flatten() {
                if file.file_name().to_string_lossy().starts_with(&made.hash) {
                    let to = std::path::Path::new(&out).join(file.file_name());
                    std::fs::copy(file.path(), &to).unwrap();
                    eprintln!("kept {}", to.display());
                }
            }
        }
    }
}
