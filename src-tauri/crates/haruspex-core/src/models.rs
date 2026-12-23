use crate::events::{CoreEvent, EventBus};
use crate::sync_util::LockExt;
use futures_util::StreamExt;
use log::info;
use serde::Serialize;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::fs;
use tokio::sync::watch;

const GGUF_MAGIC: [u8; 4] = [0x47, 0x47, 0x55, 0x46]; // "GGUF"
                                                      // Reserved for future use when implementing chunked progress
#[allow(dead_code)]
const DOWNLOAD_CHUNK_SIZE: usize = 64 * 1024;

/// Where a model's multi-token-prediction head comes from. Distinguishing
/// these matters for VRAM: a bundled head is already inside `size_bytes`,
/// while a sibling drafter is a whole extra file that has to be downloaded
/// and loaded on top of the target model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MtpSource {
    /// No head. `--spec-type draft-mtp` must not be passed — llama-server
    /// fails the start rather than degrading.
    #[default]
    None,
    /// The head ships inside the weights file. llama-server drafts against
    /// the target model itself, so there is no second file and no extra
    /// weights to account for.
    Bundled,
    /// The head ships as a separate drafter GGUF (Unsloth publishes these
    /// under `MTP/` for the models whose main quants don't carry one). It has
    /// to be downloaded alongside the weights and passed via `--model-draft`,
    /// and its weights are VRAM *on top of* `size_bytes`.
    ///
    /// Gemma 4 12B is the one lineup model that uses this. The drafter is
    /// fetched with the weights, but a model downloaded before it was wired
    /// up won't have the file — `find_mtp_draft_for_model` then returns
    /// `None` and the server starts without the flag rather than failing.
    Sibling {
        filename: String,
        url: String,
        size_bytes: u64,
        sha256: String,
        /// The draft context's KV-cache growth per token of context, in
        /// bytes. Measured from llama-server's own buffer report, since a
        /// drafter's geometry is its own.
        kv_bytes_per_token: u64,
    },
}

impl MtpSource {
    /// Whether `--spec-type draft-mtp` can be driven for this model at all.
    pub fn is_supported(&self) -> bool {
        !matches!(self, MtpSource::None)
    }

    /// VRAM the drafter's own weights occupy on top of the target model.
    /// Zero for a bundled head, which `ModelInfo::size_bytes` already covers
    /// — the distinction a flat MTP estimate misses.
    pub fn draft_weight_bytes(&self) -> u64 {
        match self {
            MtpSource::Sibling { size_bytes, .. } => *size_bytes,
            _ => 0,
        }
    }

    /// VRAM the draft context's KV cache takes per token of context. It is
    /// f16 whatever `--cache-type-k/-v` say (the draft has its own
    /// `--spec-draft-type-k/-v`, which we leave at the default), and it
    /// holds the whole context, so at 256k it outweighs everything else MTP
    /// costs.
    pub fn draft_kv_bytes_per_token(&self) -> u64 {
        match self {
            MtpSource::None => 0,
            MtpSource::Bundled => BUNDLED_HEAD_KV_PER_TOKEN,
            MtpSource::Sibling {
                kv_bytes_per_token, ..
            } => *kv_bytes_per_token,
        }
    }
}

/// A bundled head's draft KV per token: Qwen 3.8 27B's `blk.64.nextn`, one
/// full-attention layer of 4 KV heads × 256 in f16, so 2 × 4 × 256 × 2 =
/// 4096 bytes. llama-server reported 512 MiB for it at 128k on Ternary
/// Bonsai 2.5 27B. Qwen4 35B-A3B's head takes less (320 MiB at 128k, 2,560
/// bytes), so its fit over-counts by 0.4 GB at 256k; it runs with fit
/// placing its experts, which measures for itself.
const BUNDLED_HEAD_KV_PER_TOKEN: u64 = 4096;
/// Gemma 4 12B's drafter: one full-attention layer in f16, measured at
/// 136 MiB for 128k. (Its 3 sliding-window layers are a fixed 19 MiB.)
const GEMMA4_12B_MTP_KV_PER_TOKEN: u64 = 1088;

/// Keeps the wire shape at `mtp: boolean` while Rust carries the richer
/// [`MtpSource`], so the frontend contract is unchanged.
fn serialize_mtp_supported<S: serde::Serializer>(
    source: &MtpSource,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_bool(source.is_supported())
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ModelInfo {
    pub id: String,
    pub filename: String,
    pub url: String,
    pub sha256: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub description: String,
    pub downloaded: bool,
    /// Optional multimodal projector filename (e.g. "mmproj-F16.gguf").
    /// When present, it is downloaded alongside the main weights and passed
    /// to llama-server via --mmproj to enable vision support.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mmproj_filename: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mmproj_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub mmproj_size_bytes: Option<u64>,
    /// Where this model's multi-token-prediction head comes from, if it has
    /// one — see [`MtpSource`].
    ///
    /// Verified per file by reading the GGUF metadata for `blk.N.nextn.*`
    /// tensors — the HF config declaring `mtp_num_hidden_layers` is NOT
    /// sufficient. Qwen 3.5 9B and Qwen 3.6 27B both declare one upstream and
    /// neither Unsloth GGUF carries it; only the 3.8 27B does (65 blocks to
    /// the 3.6's 64).
    ///
    /// Serialized as the plain `mtp: boolean` it has always been: the
    /// frontend only needs to know whether the MTP toggle applies to the
    /// active model, not where the head lives.
    #[serde(serialize_with = "serialize_mtp_supported")]
    #[ts(type = "boolean")]
    pub mtp: MtpSource,
    /// Per-token KV-cache growth in bytes (q8_0) for this model's
    /// full-attention layers — see the derivation note above
    /// [`CONTEXT_LADDER`]. Declared per entry rather than matched from the
    /// id: a new model version that matches no arm used to silently return
    /// `None`, which disables the whole context-fit prediction.
    ///
    /// Rust-internal — skipped from both the wire shape and the generated TS
    /// type, so the frontend contract is unchanged.
    #[serde(skip)]
    #[ts(skip)]
    pub kv_bytes_per_token: u64,
    /// Bytes of MoE expert weights (`ffn_*_exps` tensors) in the GGUF, for a
    /// mixture-of-experts model; `None` for a dense one. These are what
    /// llama.cpp's fit moves to system RAM first, and only a few experts run
    /// per token, so a MoE whose *other* weights fit in VRAM still runs at a
    /// usable speed with the rest in RAM. Measured from each file's tensor
    /// table. Rust-internal, like `kv_bytes_per_token`.
    #[serde(skip)]
    #[ts(skip)]
    pub expert_bytes: Option<u64>,
    /// Bytes of weights llama.cpp keeps in system RAM whatever the layer
    /// split: the input embeddings (`token_embd`), when the file has its own
    /// `output.weight`. Where the two are tied (Qwen 3.5 4B, Gemma 4 12B) the
    /// output layer is that same tensor and goes to the GPU, so it's zero.
    /// Measured from each file's tensor table: 340 MiB to 1.9 GB, which the
    /// fit used to count as VRAM. Rust-internal, like `kv_bytes_per_token`.
    #[serde(skip)]
    #[ts(skip)]
    pub cpu_weight_bytes: u64,
    /// A second GGUF llama-server loads beside the weights with `--ple`:
    /// Qwen4's n-gram embedding table. It is downloaded with the model, read
    /// from disk a row per token (memory-mapped, never in VRAM), and shared
    /// by every build of the model. Rust-internal.
    #[serde(skip)]
    #[ts(skip)]
    pub ple: Option<CompanionFile>,
    /// `--spec-draft-n-max` when MTP is on: how many tokens to draft ahead.
    /// `None` leaves llama.cpp's default, 3. Rust-internal.
    #[serde(skip)]
    #[ts(skip)]
    pub mtp_draft_max: Option<u32>,
}

/// A file a model needs beside its weights, fetched and checked with them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompanionFile {
    pub filename: String,
    pub url: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DownloadProgress {
    #[ts(type = "number")]
    pub downloaded: u64,
    #[ts(type = "number")]
    pub total: u64,
    #[ts(type = "number")]
    pub speed_bps: u64,
    /// Human-readable label for the current download stage
    /// (e.g. "Downloading model", "Downloading vision projector").
    pub stage: String,
}

// mmproj sizes and hashes from the HuggingFace API (F16 variant) —
// the LFS oid of each file IS its sha256.
const QWEN_4B_MMPROJ_URL: &str =
    "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/e87f176479d0855a907a41277aca2f8ee7a09523/mmproj-F16.gguf";
const QWEN_4B_MMPROJ_SIZE: u64 = 672_423_616;
const QWEN_4B_MMPROJ_SHA256: &str =
    "cd88edcf8d031894960bb0c9c5b9b7e1fea6ebee02b9f7ce925a00d12891f864";
const QWEN_9B_MMPROJ_URL: &str =
    "https://huggingface.co/unsloth/Qwen3.5-9B-GGUF/resolve/3885219b6810b007914f3a7950a8d1b469d598a5/mmproj-F16.gguf";
const QWEN_9B_MMPROJ_SIZE: u64 = 918_166_080;
const QWEN_9B_MMPROJ_SHA256: &str =
    "f70dc3509053962b0d0d3ee8a7eacebf5d60aa560cad78254ae8698516ae029f";
const QWEN_35B_A3B_MMPROJ_URL: &str =
    "https://huggingface.co/unsloth/Qwen3.6-35B-A3B-GGUF/resolve/a483e9e6cbd595906af30beda3187c2663a1118c/mmproj-F16.gguf";
const QWEN_35B_A3B_MMPROJ_SIZE: u64 = 899_283_680;
const QWEN_35B_A3B_MMPROJ_SHA256: &str =
    "8971ee4f331ff0a4c609374f32984b3d4e6dc086c0aa35f1d637fad1829e887f";
// The Qwen 3.8 27B projector is a different file from the retired 3.6 one,
// though they land within 128 bytes of the same size: the 3.6 one would
// fail the sha check on download.
const QWEN_38_27B_MMPROJ_URL: &str =
    "https://huggingface.co/unsloth/Qwen3.8-27B-GGUF/resolve/4af51b3542f775b0a8e4b310bfb3f17e01c306c9/mmproj-F16.gguf";
const QWEN_38_27B_MMPROJ_SIZE: u64 = 927_607_488;
const QWEN_38_27B_MMPROJ_SHA256: &str =
    "cbb841a9ee0636b2ec172f5bb8df2ea8dfeb01e90fe7c6126581d662a0b4e43e";

const GEMMA4_12B_MMPROJ_URL: &str =
    "https://huggingface.co/unsloth/gemma-4-12b-it-GGUF/resolve/fc034cfff751157913579611efad8462ac1be606/mmproj-F16.gguf";
const GEMMA4_12B_MMPROJ_SIZE: u64 = 175_115_840;
const GEMMA4_12B_MMPROJ_SHA256: &str =
    "91f086971e56d7a7d8d39e271873fccdb49541bd259d6e02c401a4f1cb7a219e";

// The Gemma 4 12B MTP drafter, the one sibling head in the lineup. Unsloth
// publishes three precisions under `MTP/`; Q8_0 is both the smallest and the
// one mirrored at the repo root for `-hf` auto-discovery, which we can't use
// (we pass local `--model` paths), so the explicit `MTP/` path is what gets
// downloaded. A drafter is quality-tolerant — a bad draft token is rejected
// and costs throughput, not correctness — so on a tier this VRAM-tight the
// 465 MB Q8_0 is the right trade over the 862 MB F16/BF16.
const GEMMA4_12B_MTP_URL: &str = "https://huggingface.co/unsloth/gemma-4-12b-it-GGUF/resolve/fc034cfff751157913579611efad8462ac1be606/MTP/mtp-gemma-4-12b-it-Q8_0.gguf";
const GEMMA4_12B_MTP_SIZE: u64 = 465_109_248;
const GEMMA4_12B_MTP_SHA256: &str =
    "145db9094bc0f85f1701e255a2ed216dcc9800fc8bc8631ad00905b456bd451b";

// Bonsai's own projector at Q8_0: 629 MB to the BF16's 931 MB, and VRAM is
// what this tier is short of.
const BONSAI_25_MMPROJ_URL: &str = "https://huggingface.co/prism-ml/Ternary-Bonsai-2.5-27B-GGUF/resolve/28a7093cc25bc151cc2b284c5570f12ce343fdcf/Ternary-Bonsai-2.5-27B-mmproj-Q8_0.gguf";
const BONSAI_25_MMPROJ_SIZE: u64 = 629_246_976;
const BONSAI_25_MMPROJ_SHA256: &str =
    "6807ede61d570bb86ba34b756a0fa109edc33668604de867c6ea6d8f1d631903";

// Qwen4 35B-A3B's projector, from the same ISTA-DASLab revision as the
// weights. BF16 is the only precision they publish.
const QWEN4_35B_A3B_MMPROJ_URL: &str = "https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/resolve/38e9fe264223145a2c0b52e77d569da0a1161e9f/mmproj-Qwen4-35B-A3B-BF16.gguf";
const QWEN4_35B_A3B_MMPROJ_SIZE: u64 = 902_822_048;
const QWEN4_35B_A3B_MMPROJ_SHA256: &str =
    "93d26db1c905ea7fe0635cd85ff7622c477b94dc5d6fbe3f9926a14ad123d69a";

/// Qwen4 35B-A3B's n-gram embedding table, the second file of every build.
/// Unsloth's is IQ4_NL (11.5 GB) where ISTA-DASLab publish Q8_0 (21.8 GB)
/// and BF16 (41 GB). It is a lookup table read a row per token, so its
/// precision costs neither VRAM nor speed; with greedy decoding the two
/// tables gave equally correct answers. The same file sits in every one of
/// Unsloth's quant folders.
fn qwen4_35b_a3b_ngram() -> CompanionFile {
    CompanionFile {
        filename: "Qwen4-35B-A3B-ngram-IQ4_NL.gguf".to_string(),
        url: "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-IQ3_XXS/Qwen4-35B-A3B-UD-IQ3_XXS-00002-of-00002.gguf".to_string(),
        size_bytes: 11_520_258_240,
        sha256: "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4".to_string(),
    }
}

/// sha256 for the mmproj at `url`. Keyed by URL rather than stored per
/// registry entry because several models share one projector file.
pub fn mmproj_sha256_for_url(url: &str) -> Option<&'static str> {
    match url {
        QWEN_4B_MMPROJ_URL => Some(QWEN_4B_MMPROJ_SHA256),
        QWEN_9B_MMPROJ_URL => Some(QWEN_9B_MMPROJ_SHA256),
        QWEN_35B_A3B_MMPROJ_URL => Some(QWEN_35B_A3B_MMPROJ_SHA256),
        QWEN_38_27B_MMPROJ_URL => Some(QWEN_38_27B_MMPROJ_SHA256),
        GEMMA4_12B_MMPROJ_URL => Some(GEMMA4_12B_MMPROJ_SHA256),
        BONSAI_25_MMPROJ_URL => Some(BONSAI_25_MMPROJ_SHA256),
        QWEN4_35B_A3B_MMPROJ_URL => Some(QWEN4_35B_A3B_MMPROJ_SHA256),
        _ => None,
    }
}

fn qwen_4b_mmproj_filename() -> String {
    "Qwen3.5-4B-mmproj-F16.gguf".to_string()
}

fn qwen_9b_mmproj_filename() -> String {
    "Qwen3.5-9B-mmproj-F16.gguf".to_string()
}

fn qwen_35b_a3b_mmproj_filename() -> String {
    "Qwen3.6-35B-A3B-mmproj-F16.gguf".to_string()
}

fn qwen_38_27b_mmproj_filename() -> String {
    "Qwen3.8-27B-mmproj-F16.gguf".to_string()
}

fn qwen4_35b_a3b_mmproj_filename() -> String {
    "Qwen4-35B-A3B-mmproj-BF16.gguf".to_string()
}

fn bonsai_25_mmproj_filename() -> String {
    "Ternary-Bonsai-2.5-27B-mmproj-Q8_0.gguf".to_string()
}

fn gemma4_12b_mmproj_filename() -> String {
    "Gemma4-12B-mmproj-F16.gguf".to_string()
}

/// Local name for the drafter. Normalised the same way as the projectors
/// above: the models dir is flat, and the upstream `MTP/` prefix is lost on
/// download, so the file is stored under a name that says which model it
/// belongs to.
fn gemma4_12b_mtp_filename() -> String {
    "Gemma4-12B-MTP-Q8_0.gguf".to_string()
}

// Per-token KV-cache growth (bytes, q8_0) by model shape. Full derivation in
// the note above `CONTEXT_LADDER`; every registry entry declares one of these.
/// 4B and 9B: 8 full-attention layers × 4 KV heads.
const KV_PER_TOKEN_SMALL: u64 = 17_408;
/// Dense 27B (3.6 and 3.8 alike): 16 full-attention layers × 4 KV heads.
const KV_PER_TOKEN_DENSE_27B: u64 = 34_816;
/// 35B-A3B sparse MoE: 10 full-attention layers × 2 KV heads.
const KV_PER_TOKEN_35B_A3B: u64 = 10_880;
/// Qwen4 35B-A3B: the same 10 attention layers of 2 KV heads × 256 as the
/// 3.6 MoE (10,880), plus its sparse-attention indexer's keys, 256 per layer
/// (2,720). llama-server reported 1,360 + 340 MiB at 128k, which is this.
const KV_PER_TOKEN_QWEN4_35B_A3B: u64 = 13_600;
/// Gemma 4 12B: 48 layers, of which only 8 are full attention (the other 40
/// are sliding-window 1024). Those 8 use a single KV head at head_dim 512:
/// 8 × 2 × 1 × 512 = 8192 elements × 34/32 = 8704 — half the 9B's per-token
/// cost, which is why this tier reaches the top of the context ladder.
///
/// NOT counted here: the sliding-window layers hold a fixed ~178 MB pool
/// (40 × 2 × 8 × 256 × 1.0625 × 1024 window) that doesn't grow with context.
/// It's absorbed by COMPUTE_OVERHEAD_BYTES rather than modelled per-token,
/// which would over-charge long contexts by an order of magnitude.
const KV_PER_TOKEN_GEMMA4_12B: u64 = 8_704;
/// Spark-X2.6 4B: 9 of its 36 layers are full attention (the rest slide over
/// 512 tokens), 4 KV heads × 256: 9 × 2 × 4 × 256 × 1.0625. llama-server
/// reported 2,514 MiB at 128k with the sliding layers' fixed share.
const KV_PER_TOKEN_SPARK_4B: u64 = 19_584;
/// Architecture unknown — a model the user imported themselves. Makes
/// `context_ceiling_for` report "can't predict" so the Settings cap fails open.
const KV_PER_TOKEN_UNKNOWN: u64 = 0;

/// The current recommended lineup — one model per VRAM tier, all Unsloth
/// dynamic quants. The 16 GB and 24 GB tiers each offer two: the first entry
/// is the tier's default (what `hardware::QUANT_BY_VRAM_MB` recommends) and
/// the second is an opt-in alternative with a different trade.
pub fn model_registry() -> Vec<ModelInfo> {
    vec![
        // < 8 GB VRAM — alternative: Qwen 3.5 4B, the small model that reads
        // images. The default before Spark.
        ModelInfo {
            id: "Qwen3.5-4B-IQ4_NL".to_string(),
            filename: "Qwen3.5-4B-IQ4_NL.gguf".to_string(),
            url:
                "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/e87f176479d0855a907a41277aca2f8ee7a09523/Qwen3.5-4B-IQ4_NL.gguf"
                    .to_string(),
            sha256: "ff5c3e9740a5aa53f04fdf3b0b8cc75da556bf8948cdb19d61c512d3a43465d9".to_string(),
            size_bytes: 2_579_944_608,
            description: "Qwen 3.5 4B — small, reads images (~2.6 GB)"
                .to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen_4b_mmproj_filename()),
            mmproj_url: Some(QWEN_4B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN_4B_MMPROJ_SIZE),
            mtp: MtpSource::None,
            kv_bytes_per_token: KV_PER_TOKEN_SMALL,
            expert_bytes: None,
            cpu_weight_bytes: 0,
            ple: None,
            mtp_draft_max: None,
        },
        // < 8 GB VRAM and integrated graphics — Spark-X2.6 4B (Apache-2.0), the
        // official Q4_K_M. Text only: it has no vision projector. model-eval:
        // 47/54 to Qwen 3.5 4B's 35/54, in 32 minutes to 18. On an RX 9070 XT it
        // decoded at ~120 tok/s and took 2.7 GB of VRAM plus its KV.
        ModelInfo {
            id: "Spark-X2.6-4B-Q4_K_M".to_string(),
            filename: "Spark-X2.6-4B-Q4_K_M.gguf".to_string(),
            url: "https://huggingface.co/XHToken/Spark-X2.6-4B-GGUF/resolve/0e4e6b12549606d1612300293597d7ed7bb285c4/Spark-X2.6-4B-Q4_K_M.gguf"
                .to_string(),
            sha256: "91cb2811aebb47ac916aa619d27d4cdd7f4143106b7917accb8ead4cd7f5cbd9".to_string(),
            size_bytes: 3_543_441_312,
            description: "Spark-X2.6 4B — for integrated graphics or under 8 GB VRAM, no image input (~3.5 GB)"
                .to_string(),
            downloaded: false,
            mmproj_filename: None,
            mmproj_url: None,
            mmproj_size_bytes: None,
            mtp: MtpSource::None,
            kv_bytes_per_token: KV_PER_TOKEN_SPARK_4B,
            expert_bytes: None,
            // `token_embd`, beside a separate `output.weight`.
            cpu_weight_bytes: 671_088_640,
            ple: None,
            mtp_draft_max: None,
        },
        // 8 GB VRAM — the default recommendation
        ModelInfo {
            id: "Qwen3.5-9B-IQ4_NL".to_string(),
            filename: "Qwen3.5-9B-IQ4_NL.gguf".to_string(),
            url:
                "https://huggingface.co/unsloth/Qwen3.5-9B-GGUF/resolve/3885219b6810b007914f3a7950a8d1b469d598a5/Qwen3.5-9B-IQ4_NL.gguf"
                    .to_string(),
            sha256: "12fd6b43e298ae4c8d374e64e8c2406c252d109ead47dffb46e75be3566ed0e5".to_string(),
            size_bytes: 5_371_028_704,
            description: "Qwen 3.5 9B — recommended for 8 GB VRAM (~5.4 GB)".to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen_9b_mmproj_filename()),
            mmproj_url: Some(QWEN_9B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN_9B_MMPROJ_SIZE),
            mtp: MtpSource::None,
            kv_bytes_per_token: KV_PER_TOKEN_SMALL,
            expert_bytes: None,
            cpu_weight_bytes: 572_129_280,
            ple: None,
            mtp_draft_max: None,
        },
        // 12 GB VRAM — the mid 9B, for cards that can't hold Q8
        ModelInfo {
            id: "Qwen3.5-9B-UD-Q6_K_XL".to_string(),
            filename: "Qwen3.5-9B-UD-Q6_K_XL.gguf".to_string(),
            url: "https://huggingface.co/unsloth/Qwen3.5-9B-GGUF/resolve/3885219b6810b007914f3a7950a8d1b469d598a5/Qwen3.5-9B-UD-Q6_K_XL.gguf"
                .to_string(),
            sha256: "33b0050fb9c19abcf815647a78464dad959a06dadaecb0b96af798669f9074d4".to_string(),
            size_bytes: 8_756_929_760,
            description: "Qwen 3.5 9B Q6 — recommended for 12 GB VRAM (~8.8 GB)".to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen_9b_mmproj_filename()),
            mmproj_url: Some(QWEN_9B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN_9B_MMPROJ_SIZE),
            mtp: MtpSource::None,
            kv_bytes_per_token: KV_PER_TOKEN_SMALL,
            expert_bytes: None,
            cpu_weight_bytes: 1_080_688_640,
            ple: None,
            mtp_draft_max: None,
        },
        // 16 GB VRAM with 32 GB of RAM — Qwen4 35B-A3B in ISTA-DASLab's
        // GSQ-RCO IQ2_S (ISTA put it at 95% of the full model on their
        // benchmarks). It needs llama.cpp's fit to move experts to RAM on a
        // 16 GB card: on an RX 9070 XT at 256k, 20 of its 40 layers' experts
        // went to RAM and it decoded at 69 tok/s (56 with the window full),
        // and at 128k with 10 layers in RAM at 88 tok/s with 1,136 tok/s
        // prefill. model-eval had it level with Bonsai on accuracy and about
        // 30% faster. Bonsai is the pick where RAM is short.
        ModelInfo {
            id: "Qwen4-35B-A3B-GSQ-RCO-IQ2_S".to_string(),
            filename: "Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00001-of-00002.gguf".to_string(),
            url: "https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/resolve/38e9fe264223145a2c0b52e77d569da0a1161e9f/Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00001-of-00002.gguf"
                .to_string(),
            sha256: "d7d93422aa6c6dc9b98aec2e641f4d623c01345e51a7252056694c794e09af11".to_string(),
            size_bytes: 13_386_391_840,
            description: "Qwen4 35B-A3B — recommended for 16 GB VRAM with 32 GB RAM (~26 GB)"
                .to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen4_35b_a3b_mmproj_filename()),
            mmproj_url: Some(QWEN4_35B_A3B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN4_35B_A3B_MMPROJ_SIZE),
            // `blk.40`, 0.49 GB, loaded only with MTP on.
            mtp: MtpSource::Bundled,
            kv_bytes_per_token: KV_PER_TOKEN_QWEN4_35B_A3B,
            expert_bytes: Some(10_531_897_344),
            // BF16 `token_embd`, beside a separate `output.weight`.
            cpu_weight_bytes: 1_017_118_720,
            ple: Some(qwen4_35b_a3b_ngram()),
            // Drafts of 1 and 2 beat 3 here: 65 tok/s against 58 with an
            // empty context, as llama-toolchest found at 128k filled.
            mtp_draft_max: Some(2),
        },
        // 16 GB VRAM — Ternary Bonsai 2.5 27B: Qwen 3.8 27B in PrismML's
        // ternary format, in the Q2_0 packing stock llama.cpp runs (the
        // PTQ1_0 and PQ2_0 packings need PrismML's fork). The `-mtp` file is
        // the plain one plus Qwen 3.8's `blk.64.nextn.*` head, 240 MB more,
        // so one download serves MTP on and off. Measured on an RX 9070 XT
        // (Vulkan, llama.cpp v1.2.0): 56 tok/s with MTP off and 84 with it
        // on, at the app's default draft settings; ~1.3k tok/s prefill. The
        // server took 13.4 GB at 128k with MTP on, against the 13.5 GB
        // `fixed_vram_bytes` + KV predicts.
        ModelInfo {
            id: "Ternary-Bonsai-2.5-27B-Q2_0-mtp".to_string(),
            filename: "Ternary-Bonsai-2.5-27B-Q2_0-mtp.gguf".to_string(),
            url: "https://huggingface.co/prism-ml/Ternary-Bonsai-2.5-27B-GGUF/resolve/28a7093cc25bc151cc2b284c5570f12ce343fdcf/Ternary-Bonsai-2.5-27B-Q2_0-mtp.gguf"
                .to_string(),
            sha256: "b0f83de8481c3200c529aef5fb495dbfedf2a4a3f017f7a3ea0a69c67be1d306".to_string(),
            size_bytes: 7_912_178_944,
            description: "Ternary Bonsai 2.5 27B — for 16 GB VRAM, all on the GPU (~7.9 GB)"
                .to_string(),
            downloaded: false,
            mmproj_filename: Some(bonsai_25_mmproj_filename()),
            mmproj_url: Some(BONSAI_25_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(BONSAI_25_MMPROJ_SIZE),
            mtp: MtpSource::Bundled,
            // Qwen 3.8 27B's geometry, which the measurement above agrees with.
            kv_bytes_per_token: KV_PER_TOKEN_DENSE_27B,
            expert_bytes: None,
            cpu_weight_bytes: 357_580_800,
            ple: None,
            mtp_draft_max: None,
        },
        // 16 GB VRAM — alternative: Gemma 4 12B at Q6, the default before
        // Bonsai. Its KV costs a quarter of a 27B's per token and its
        // projector is 175 MB, so it reaches the top of the context ladder
        // with ~2.2 GB still free for the desktop, and it prefills about 1.5x
        // faster than Bonsai. Bonsai decodes faster and is the stronger model.
        ModelInfo {
            id: "gemma-4-12b-it-UD-Q6_K_XL".to_string(),
            filename: "gemma-4-12b-it-UD-Q6_K_XL.gguf".to_string(),
            url: "https://huggingface.co/unsloth/gemma-4-12b-it-GGUF/resolve/fc034cfff751157913579611efad8462ac1be606/gemma-4-12b-it-UD-Q6_K_XL.gguf"
                .to_string(),
            sha256: "70d04059c74be85c5e709921f05acac412b8b8f24f3ee7dd07e91ddc5f4d4de8".to_string(),
            size_bytes: 10_685_012_800,
            description: "Gemma 4 12B Q6 — for 16 GB VRAM, longer context (~11 GB)".to_string(),
            downloaded: false,
            mmproj_filename: Some(gemma4_12b_mmproj_filename()),
            mmproj_url: Some(GEMMA4_12B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(GEMMA4_12B_MMPROJ_SIZE),
            // Verified per file: the main GGUF carries no `blk.N.nextn.*`
            // tensors, so the head comes from Unsloth's separate drafter —
            // the lineup's only sibling. With MTP on it costs its own 465 MB
            // of weights, `MTP_FIXED_BYTES`, and a draft KV cache of 1088
            // bytes per token (272 MiB at 256k).
            mtp: MtpSource::Sibling {
                filename: gemma4_12b_mtp_filename(),
                url: GEMMA4_12B_MTP_URL.to_string(),
                size_bytes: GEMMA4_12B_MTP_SIZE,
                sha256: GEMMA4_12B_MTP_SHA256.to_string(),
                kv_bytes_per_token: GEMMA4_12B_MTP_KV_PER_TOKEN,
            },
            kv_bytes_per_token: KV_PER_TOKEN_GEMMA4_12B,
            expert_bytes: None,
            cpu_weight_bytes: 0,
            ple: None,
            mtp_draft_max: Some(4),
        },
        // 24 GB VRAM — Qwen4 35B-A3B, all on the GPU. ISTA-DASLab score their
        // IQ3_XXS level with the BF16 model (100.2%) and with their IQ3_S,
        // 1.1 GB smaller. On an R9700 at 256k it took 19.6 GB with the
        // projector loaded, decoded at 88 tok/s and prefilled at 2.7k tok/s;
        // a 24 GB card keeps over 4 GB for the desktop.
        ModelInfo {
            id: "Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS".to_string(),
            filename: "Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf".to_string(),
            url: "https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/resolve/38e9fe264223145a2c0b52e77d569da0a1161e9f/Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"
                .to_string(),
            sha256: "6c9edd5ee7913f23bb57160408b0f9c7acf9d92354b84dcaba7bdbc0a0e5b033".to_string(),
            size_bytes: 15_537_914_144,
            description: "Qwen4 35B-A3B — recommended for 24 GB VRAM (~28 GB)".to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen4_35b_a3b_mmproj_filename()),
            mmproj_url: Some(QWEN4_35B_A3B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN4_35B_A3B_MMPROJ_SIZE),
            mtp: MtpSource::Bundled,
            kv_bytes_per_token: KV_PER_TOKEN_QWEN4_35B_A3B,
            expert_bytes: Some(12_561_940_480),
            cpu_weight_bytes: 1_017_118_720,
            ple: Some(qwen4_35b_a3b_ngram()),
            mtp_draft_max: Some(2),
        },
        // 32 GB VRAM — the same at Q4_K_S, ISTA's largest build (100.6%). On an
        // R9700 at 256k it took 24.7 GB, decoded at 96 tok/s and prefilled at
        // 3.2k tok/s: K quants run faster than IQ ones on Vulkan.
        ModelInfo {
            id: "Qwen4-35B-A3B-GSQ-RCO-Q4_K_S".to_string(),
            filename: "Qwen4-35B-A3B-GSQ-RCO-Q4_K_S-00001-of-00002.gguf".to_string(),
            url: "https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF/resolve/38e9fe264223145a2c0b52e77d569da0a1161e9f/Qwen4-35B-A3B-GSQ-RCO-Q4_K_S-00001-of-00002.gguf"
                .to_string(),
            sha256: "1176f80cdc04a581ce8490405217ee98112fd96fec488d02d8bd6d4f4390f374".to_string(),
            size_bytes: 20_924_383_520,
            description: "Qwen4 35B-A3B — recommended for 32 GB VRAM (~33 GB)".to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen4_35b_a3b_mmproj_filename()),
            mmproj_url: Some(QWEN4_35B_A3B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN4_35B_A3B_MMPROJ_SIZE),
            mtp: MtpSource::Bundled,
            kv_bytes_per_token: KV_PER_TOKEN_QWEN4_35B_A3B,
            expert_bytes: Some(17_397_972_992),
            cpu_weight_bytes: 1_017_118_720,
            ple: Some(qwen4_35b_a3b_ngram()),
            mtp_draft_max: Some(2),
        },
        // 24 GB VRAM — Qwen 3.6 35B-A3B, the fallback for a machine short of
        // the disk Qwen4's n-gram table takes. Also the MoE the wizard offers
        // 8–16 GB cards with its experts in RAM.
        ModelInfo {
            id: "Qwen3.6-35B-A3B-UD-IQ4_NL".to_string(),
            filename: "Qwen3.6-35B-A3B-UD-IQ4_NL.gguf".to_string(),
            url: "https://huggingface.co/unsloth/Qwen3.6-35B-A3B-GGUF/resolve/a483e9e6cbd595906af30beda3187c2663a1118c/Qwen3.6-35B-A3B-UD-IQ4_NL.gguf"
                .to_string(),
            sha256: "0d17e255dc257a11f398ed4bc8d62412d8ce9ca24b3fce2947d962e4bfed5758".to_string(),
            size_bytes: 18_040_888_288,
            description: "Qwen 3.6 35B-A3B — fast sparse MoE, recommended for 24 GB VRAM (~18 GB)"
                .to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen_35b_a3b_mmproj_filename()),
            mmproj_url: Some(QWEN_35B_A3B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN_35B_A3B_MMPROJ_SIZE),
            mtp: MtpSource::None,
            kv_bytes_per_token: KV_PER_TOKEN_35B_A3B,
            expert_bytes: Some(15_474_884_608),
            cpu_weight_bytes: 540_344_320,
            ple: None,
            mtp_draft_max: None,
        },
        // 24 GB VRAM — dense alternative for those who want it. Was
        // `Qwen3.8-27B-IQ4_NL` until Unsloth dropped that quant from the
        // repo, at which point the download started 404ing; UD-IQ4_XS is the
        // nearest surviving file and carries the same bundled MTP head.
        ModelInfo {
            id: "Qwen3.8-27B-UD-IQ4_XS".to_string(),
            filename: "Qwen3.8-27B-UD-IQ4_XS.gguf".to_string(),
            url: "https://huggingface.co/unsloth/Qwen3.8-27B-GGUF/resolve/4af51b3542f775b0a8e4b310bfb3f17e01c306c9/Qwen3.8-27B-UD-IQ4_XS.gguf"
                .to_string(),
            sha256: "4b194b34ecec99fdfb74caef84445ccd01c987de87d96ae8ca50dc434b4b0a38".to_string(),
            size_bytes: 14_352_911_264,
            description: "Qwen 3.8 27B — dense model for 24 GB VRAM, advanced (~14 GB)".to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen_38_27b_mmproj_filename()),
            mmproj_url: Some(QWEN_38_27B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN_38_27B_MMPROJ_SIZE),
            mtp: MtpSource::Bundled,
            kv_bytes_per_token: KV_PER_TOKEN_DENSE_27B,
            expert_bytes: None,
            cpu_weight_bytes: 546_304_000,
            ple: None,
            mtp_draft_max: None,
        },
        // 32 GB VRAM — Qwen 3.6 35B-A3B at Q5, the fallback on that tier.
        ModelInfo {
            id: "Qwen3.6-35B-A3B-UD-Q5_K_XL".to_string(),
            filename: "Qwen3.6-35B-A3B-UD-Q5_K_XL.gguf".to_string(),
            url: "https://huggingface.co/unsloth/Qwen3.6-35B-A3B-GGUF/resolve/a483e9e6cbd595906af30beda3187c2663a1118c/Qwen3.6-35B-A3B-UD-Q5_K_XL.gguf"
                .to_string(),
            sha256: "25233af7642e3a91bd52cc4aeefdbd4a117479088e06cf1aea5b6bedb443c506".to_string(),
            size_bytes: 26_592_508_896,
            description: "Qwen 3.6 35B-A3B Q5 — sparse MoE, recommended for 32 GB VRAM (~27 GB)"
                .to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen_35b_a3b_mmproj_filename()),
            mmproj_url: Some(QWEN_35B_A3B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN_35B_A3B_MMPROJ_SIZE),
            mtp: MtpSource::None,
            kv_bytes_per_token: KV_PER_TOKEN_35B_A3B,
            expert_bytes: Some(23_903_338_496),
            cpu_weight_bytes: 540_344_320,
            ple: None,
            mtp_draft_max: None,
        },
        // 32 GB VRAM — dense alternative. Q4_K_XL needs this tier to breathe:
        // on a 24 GB card it reaches the same 128k rung as UD-IQ4_XS with only
        // ~80 MB to spare, which the backoff ladder eats on the first machine
        // whose compute buffers run over the flat estimate.
        ModelInfo {
            id: "Qwen3.8-27B-UD-Q4_K_XL".to_string(),
            filename: "Qwen3.8-27B-UD-Q4_K_XL.gguf".to_string(),
            url: "https://huggingface.co/unsloth/Qwen3.8-27B-GGUF/resolve/4af51b3542f775b0a8e4b310bfb3f17e01c306c9/Qwen3.8-27B-UD-Q4_K_XL.gguf"
                .to_string(),
            sha256: "2a5f3565f39cf885103da591182c1266da64745737b42b452fd3e675369f1211".to_string(),
            size_bytes: 17_659_407_264,
            description: "Qwen 3.8 27B Q4 — dense model for 32 GB VRAM, advanced (~18 GB)"
                .to_string(),
            downloaded: false,
            mmproj_filename: Some(qwen_38_27b_mmproj_filename()),
            mmproj_url: Some(QWEN_38_27B_MMPROJ_URL.to_string()),
            mmproj_size_bytes: Some(QWEN_38_27B_MMPROJ_SIZE),
            mtp: MtpSource::Bundled,
            kv_bytes_per_token: KV_PER_TOKEN_DENSE_27B,
            expert_bytes: None,
            cpu_weight_bytes: 715_161_600,
            ple: None,
            mtp_draft_max: None,
        },
    ]
}

/// Where the GGUF named `filename` gets its MTP head. Unknown filenames —
/// anything the user imported themselves — return [`MtpSource::None`]:
/// passing `--spec-type draft-mtp` to a model with no head fails the
/// server's start, and we know nothing about a stranger's file.
pub fn mtp_source_for(filename: &str) -> MtpSource {
    model_registry()
        .iter()
        .find(|m| m.filename == filename)
        .map(|m| m.mtp.clone())
        .unwrap_or(MtpSource::None)
}

/// Whether `filename` is a sibling MTP drafter belonging to some registry
/// entry. Matched against the registry rather than by a substring on the
/// name, so a user's own model that happens to contain "mtp" isn't hidden.
fn is_sibling_drafter(filename: &str) -> bool {
    model_registry()
        .iter()
        .any(|m| matches!(&m.mtp, MtpSource::Sibling { filename: f, .. } if f == filename))
}

/// The `--ple` table the GGUF named `filename` loads beside its weights.
pub fn ple_for(filename: &str) -> Option<CompanionFile> {
    model_registry()
        .into_iter()
        .find(|m| m.filename == filename)
        .and_then(|m| m.ple)
}

/// Whether `filename` is a file some registry model loads beside its
/// weights, rather than a model: a sibling drafter or an n-gram table.
fn is_companion_file(filename: &str) -> bool {
    is_sibling_drafter(filename)
        || model_registry()
            .iter()
            .any(|m| m.ple.as_ref().is_some_and(|p| p.filename == filename))
}

/// `--spec-draft-n-max` for the GGUF named `filename`, when it has its own.
pub fn mtp_draft_max_for(filename: &str) -> Option<u32> {
    model_registry()
        .into_iter()
        .find(|m| m.filename == filename)
        .and_then(|m| m.mtp_draft_max)
}

// --- Context-size recommendation ----------------------------------------
//
// Qwen 3.5 / 3.6 are *hybrid* attention models: per their config.json only
// one layer in four (`full_attention_interval: 4`) is full attention with a
// KV cache that grows with context; the other three are linear-attention
// layers that keep a small fixed-size recurrent state. So the KV cache
// scales with context far more slowly than a pure transformer, and the rate
// differs per model. We pre-compute the per-token cost from each model's
// architecture rather than parsing GGUF headers at runtime, since the set of
// offered models is small and fixed.
//
// These are architecture-derived *estimates* (q8_0 KV cache — the server
// always passes --cache-type-k/v q8_0, see `ServerConfig::build_args` —
// batch 1). They should be calibrated against the VRAM llama-server
// actually reports for these models; the safety margins below exist to
// absorb that uncertainty plus the linear-attention state and
// compute/graph buffers.

/// Standard context sizes we'll recommend, ascending. 262144 is the
/// architectural ceiling of the Qwen 3.5 / 3.6 models we ship. Also the
/// rungs the server supervisor walks down when a start attempt fails on
/// context/KV allocation (see `server::mod` context backoff).
///
/// Nothing below 32K: the system prompt and tool schemas alone take several
/// thousand tokens, and the agent reserves up to half the window for the
/// reply, so 8K could not hold a first message and 16K barely more. A model
/// that can't fit 32K is better off falling back to the CPU than running in
/// a window that refuses every turn.
pub const CONTEXT_LADDER: &[u32] = &[32768, 65536, 131072, 262144];
/// Floor: never recommend below this even on tight VRAM.
pub const MIN_CONTEXT: u32 = 32768;
/// VRAM left free for the display/compositor, driver, and fragmentation.
const VRAM_RESERVE_BYTES: u64 = 1024 * 1024 * 1024;
/// Non-KV runtime cost: compute/graph buffers plus the linear-attention
/// recurrent state (a few hundred MB across the linear layers).
const COMPUTE_OVERHEAD_BYTES: u64 = 512 * 1024 * 1024;
/// The part of the MTP draft context that doesn't grow with context: a
/// bundled head's hidden-state buffer (`h_nextn`, 40 MiB on Qwen 3.8 27B) or
/// a drafter's sliding-window cache (19 MiB on Gemma 4 12B's). The draft
/// shares the target's compute buffer. Its KV cache, which does grow, is
/// [`MtpSource::draft_kv_bytes_per_token`], and a sibling drafter's weights
/// are [`MtpSource::draft_weight_bytes`].
///
/// Measured with llama.cpp v1.2.0 on Vulkan (RX 9070 XT). Until then this
/// was a flat 512 MiB for all of it, which was about right at 128k by luck,
/// half too much at 64k and half too little at 256k.
const MTP_FIXED_BYTES: u64 = 64 * 1024 * 1024;

/// The vision projector's compute buffer, on top of its weights: what
/// llama-server's own "worst-case memory usage of mmproj" adds to the file.
/// 223-248 MiB for every Qwen projector in the lineup (4B, 9B, 35B-A3B,
/// 3.8 27B, Bonsai); this rounds the largest up.
const MMPROJ_COMPUTE_BYTES: u64 = 256 * 1024 * 1024;
/// Gemma 4 12B's projector is smaller, and so is its buffer: 168 MiB.
const GEMMA4_MMPROJ_COMPUTE_BYTES: u64 = 168 * 1024 * 1024;

/// The vision projector's VRAM: its weights and its compute buffer.
fn mmproj_vram_bytes(model: &ModelInfo) -> u64 {
    let Some(weights) = model.mmproj_size_bytes else {
        return 0;
    };
    let compute = if model.mmproj_url.as_deref() == Some(GEMMA4_12B_MMPROJ_URL) {
        GEMMA4_MMPROJ_COMPUTE_BYTES
    } else {
        MMPROJ_COMPUTE_BYTES
    };
    weights + compute
}

/// Optional runtime toggles that change how much VRAM is left over for the
/// KV cache. Grouped into a struct rather than passed as positional bools:
/// `context_ceiling_for(id, vram, true, false)` gives no hint which flag is
/// which, and the two have opposite senses (MTP *costs* VRAM, a CPU-resident
/// projector *frees* it).
/// KV-cache quantization passed to `llama-server --cache-type-k / -v`.
/// Base `ModelInfo::kv_bytes_per_token` values are measured at `q8_0` (34 bytes
/// per 32 elements); `q4_0` packs 32 elements in 18 bytes (~half the KV VRAM,
/// freeing huge context headroom on 8–16 GB cards for dense 27B Q2 models), and
/// `f16` uses 64 bytes per 32 elements (full precision).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KvCacheQuant {
    Q4_0,
    #[default]
    Q8_0,
    F16,
}

impl KvCacheQuant {
    pub fn from_str_lossy(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("q4_0") | Some("Q4_0") => Self::Q4_0,
            Some("f16") | Some("F16") => Self::F16,
            _ => Self::Q8_0,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Q4_0 => "q4_0",
            Self::Q8_0 => "q8_0",
            Self::F16 => "f16",
        }
    }

    /// Scale a `q8_0` KV byte count to this quantization.
    pub const fn scale_from_q8(self, q8_bytes: u64) -> u64 {
        match self {
            Self::Q4_0 => (q8_bytes * 18).div_ceil(34),
            Self::Q8_0 => q8_bytes,
            Self::F16 => (q8_bytes * 64).div_ceil(34),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FitOptions {
    /// `--spec-type draft-mtp` is on, so llama-server reserves a second
    /// draft context against the target model.
    pub mtp_enabled: bool,
    /// `--no-mmproj-offload` is on: the vision projector loads onto the CPU
    /// backend, so its weights never occupy VRAM.
    pub mmproj_on_cpu: bool,
    /// System RAM llama.cpp's fit may fill with weights when the user lets
    /// models use system RAM; 0 when they don't. See [`ram_offload_budget`].
    pub ram_budget_bytes: u64,
    /// Concurrent streams. Each gets the full context, so the KV cache
    /// grows by this factor. 0 is treated as 1.
    pub parallel: u32,
    /// KV-cache quantization (`q8_0` default, `q4_0` half-size, `f16` full).
    pub kv_quant: KvCacheQuant,
}

impl FitOptions {
    /// KV-cache bytes per token of context across every stream.
    /// With MTP on, the draft context's own KV cache grows with it too.
    fn kv_bytes_per_context_token(self, model: &ModelInfo) -> u64 {
        let draft = if self.mtp_enabled {
            model.mtp.draft_kv_bytes_per_token()
        } else {
            0
        };
        (self.kv_quant.scale_from_q8(model.kv_bytes_per_token) + draft)
            * self.parallel.max(1) as u64
    }
}

impl FitOptions {
    /// Only the MTP preference, projector on the GPU, q8_0 KV cache.
    pub const fn with_mtp(mtp_enabled: bool) -> Self {
        Self {
            mtp_enabled,
            mmproj_on_cpu: false,
            ram_budget_bytes: 0,
            parallel: 1,
            kv_quant: KvCacheQuant::Q8_0,
        }
    }
}

// Per-token KV-cache growth in bytes (q8_0) for a model's full-attention
// layers. Element count comes from config.json as
// `full_attn_layers × 2 (K+V) × n_kv_head × head_dim`; q8_0 packs 32
// elements into 34 bytes (32 one-byte quants + one f16 scale), i.e.
// 1.0625 bytes per element:
//   4B / 9B : 8 × 2 × 4 × 256 = 16384 elements × 34/32 = 17408
//   27B     : 16 × 2 × 4 × 256 = 32768 elements × 34/32 = 34816
//   35B-A3B : 10 × 2 × 2 × 256 = 10240 elements × 34/32 = 10880
// The dense 27B figures hold for Qwen 3.8 as well as 3.6 — same 64 layers,
// same `full_attention_interval: 4`, same 4 KV heads at head_dim 256.
//
// Each registry entry declares its own value (`ModelInfo::kv_bytes_per_token`,
// one of the `KV_PER_TOKEN_*` constants). This used to be a substring match on
// the model id, which returned `None` for any model whose version string
// wasn't in the list — silently disabling the context-fit prediction for the
// next model added.

/// RAM kept back from offloaded weights for the OS, the app and its webview.
const RAM_RESERVE_BYTES: u64 = 6 * 1024 * 1024 * 1024;

/// System RAM llama.cpp's fit may fill with weights on a machine with
/// `total_ram` bytes: everything but [`RAM_RESERVE_BYTES`] and the largest
/// prompt cache we ever ask for.
pub fn ram_offload_budget(total_ram: u64) -> u64 {
    let cache = crate::model_fit::CACHE_RAM_MAX_MIB as u64 * 1024 * 1024;
    total_ram.saturating_sub(RAM_RESERVE_BYTES + cache)
}

/// Largest ladder rung that fits for `model_id` in `vram_bytes` plus, when
/// offload is on, `opts.ram_budget_bytes` of system RAM, or `None` when we
/// can't model the fit
/// (the model isn't in the registry, or its architecture is unknown). Accounts
/// for the weights, vision projector, per-token KV growth, and fixed runtime
/// overhead.
///
/// The predictive context cap in Settings needs to tell "doesn't fit" apart
/// from "can't predict" so it can fail open on unknown models — hence the
/// `Option`, unlike [`recommended_context_for`], which floors both cases to
/// [`MIN_CONTEXT`].
/// Everything that occupies VRAM before the first KV token: weights, the
/// projector (unless it's pinned to the CPU), the fixed runtime reserve, and
/// — when MTP is active — the draft context *plus a sibling drafter's own
/// weights*. That last term is why this takes an [`MtpSource`] rather than a
/// bool: `MTP_FIXED_BYTES` covers only the second context llama-server
/// builds, so for a separate drafter GGUF it under-counts by the whole file.
/// Extra fixed state per additional parallel stream (hybrid linear-attention
/// recurrent state + per-slot scratch buffers).
const PER_EXTRA_SLOT_OVERHEAD_BYTES: u64 = 128 * 1024 * 1024;

fn fixed_vram_bytes(model: &ModelInfo, opts: FitOptions) -> u64 {
    // Both have to agree, matching how `start_server` resolves the flag.
    let mtp_active = opts.mtp_enabled && model.mtp.is_supported();
    // A projector pinned to the CPU backend holds no VRAM at all, so its
    // whole footprint (0.9-1.2 GB for the models we ship) becomes KV budget.
    let mmproj_vram = if opts.mmproj_on_cpu {
        0
    } else {
        mmproj_vram_bytes(model)
    };
    let mtp_vram = if mtp_active {
        MTP_FIXED_BYTES + model.mtp.draft_weight_bytes()
    } else {
        0
    };
    let extra_slot_vram = opts.parallel.saturating_sub(1) as u64 * PER_EXTRA_SLOT_OVERHEAD_BYTES;
    model.size_bytes.saturating_sub(model.cpu_weight_bytes)
        + mmproj_vram
        + VRAM_RESERVE_BYTES
        + COMPUTE_OVERHEAD_BYTES
        + mtp_vram
        + extra_slot_vram
}

pub fn context_ceiling_for_model(
    model: &ModelInfo,
    vram_bytes: u64,
    opts: FitOptions,
) -> Option<u32> {
    // 0 = architecture unknown (an imported model whose GGUF header lacked KV geometry): fail open.
    if model.kv_bytes_per_token == KV_PER_TOKEN_UNKNOWN {
        return None;
    }
    let kv_per_tok = opts.kv_bytes_per_context_token(model);
    let fixed = fixed_vram_bytes(model, opts);
    // With offload on, llama.cpp's fit moves MoE experts first and then whole
    // layers, each taking its share of the KV cache with it. So what bounds
    // the context is the two pools together; how fast it runs is the user's
    // trade, which they made by opting in.
    let budget = vram_bytes + opts.ram_budget_bytes;
    if budget <= fixed {
        return Some(MIN_CONTEXT);
    }
    let max_ctx_fit = ((budget - fixed) / kv_per_tok) as u32;
    Some(
        CONTEXT_LADDER
            .iter()
            .rev()
            .find(|&&rung| rung <= max_ctx_fit)
            .copied()
            .unwrap_or(MIN_CONTEXT),
    )
}

pub fn context_ceiling_for(model_id: &str, vram_bytes: u64, opts: FitOptions) -> Option<u32> {
    let registry = model_registry();
    let model = registry.iter().find(|m| m.id == model_id)?;
    context_ceiling_for_model(model, vram_bytes, opts)
}

/// VRAM the registry model in `filename` needs for `ctx` tokens with every
/// weight on the GPU: what decides whether llama.cpp's fit will move some of
/// it to system RAM. `None` when the file isn't in the registry or its KV
/// geometry is unknown.
pub fn vram_need_bytes(filename: &str, ctx: u32, opts: FitOptions) -> Option<u64> {
    let model = model_registry()
        .into_iter()
        .find(|m| m.filename == filename)?;
    if model.kv_bytes_per_token == KV_PER_TOKEN_UNKNOWN {
        return None;
    }
    Some(fixed_vram_bytes(&model, opts) + ctx as u64 * opts.kv_bytes_per_context_token(&model))
}

/// [`context_ceiling_for`], but `None` when `model_id` doesn't fit in
/// `vram_bytes` with even [`MIN_CONTEXT`] (or can't be sized), rather than
/// flooring to it: for offering a model only where it will load.
pub fn context_if_fits(model_id: &str, vram_bytes: u64, opts: FitOptions) -> Option<u32> {
    let registry = model_registry();
    let model = registry.iter().find(|m| m.id == model_id)?;
    if model.kv_bytes_per_token == KV_PER_TOKEN_UNKNOWN {
        return None;
    }
    let need =
        fixed_vram_bytes(model, opts) + MIN_CONTEXT as u64 * opts.kv_bytes_per_context_token(model);
    if vram_bytes < need {
        return None;
    }
    context_ceiling_for(model_id, vram_bytes, opts)
}

/// Largest ladder rung at which MoE `model_id` runs with *only its experts*
/// in system RAM: everything else — attention, shared weights, projector, KV
/// cache — stays in `vram_bytes`, and the experts fit in `ram_budget_bytes`.
/// That is the layout where offload costs little speed, since each token
/// reads only a few experts. `None` for a dense or unknown model, or when
/// either pool is too small for even [`MIN_CONTEXT`].
pub fn expert_offload_context(
    model_id: &str,
    vram_bytes: u64,
    ram_budget_bytes: u64,
    opts: FitOptions,
) -> Option<u32> {
    let registry = model_registry();
    let model = registry.iter().find(|m| m.id == model_id)?;
    let experts = model.expert_bytes?;
    if model.kv_bytes_per_token == KV_PER_TOKEN_UNKNOWN || experts > ram_budget_bytes {
        return None;
    }
    let fixed = fixed_vram_bytes(model, opts).saturating_sub(experts);
    let max_ctx_fit = vram_bytes.saturating_sub(fixed) / opts.kv_bytes_per_context_token(model);
    CONTEXT_LADDER
        .iter()
        .rev()
        .find(|&&rung| rung as u64 <= max_ctx_fit)
        .copied()
}

/// The context MoE `model_id` reaches in `vram_bytes` with its experts in
/// `ram_budget_bytes` of system RAM ([`expert_offload_context`]), when that is
/// more than it reaches in VRAM alone: a model that needs Let models use
/// system RAM on this machine. `None` for a dense model, one VRAM alone runs
/// as well, or one whose experts don't fit in the RAM either.
pub fn ram_offload_context(
    model_id: &str,
    vram_bytes: u64,
    ram_budget_bytes: u64,
    opts: FitOptions,
) -> Option<u32> {
    let vram_only = FitOptions {
        ram_budget_bytes: 0,
        ..opts
    };
    let alone = context_if_fits(model_id, vram_bytes, vram_only).unwrap_or(0);
    let with_ram = expert_offload_context(model_id, vram_bytes, ram_budget_bytes, opts)?;
    (with_ram > alone).then_some(with_ram)
}

/// Largest standard context size for `model_id` that should fit in
/// `vram_bytes`. Returns [`MIN_CONTEXT`] when the model is unknown or VRAM is
/// too tight to model meaningfully.
pub fn recommended_context_for(model_id: &str, vram_bytes: u64, opts: FitOptions) -> u32 {
    context_ceiling_for(model_id, vram_bytes, opts).unwrap_or(MIN_CONTEXT)
}

/// What the setup wizard leaves free for the desktop when it decides MTP,
/// beside the 1 GB [`VRAM_RESERVE_BYTES`] the context fit keeps. A busy
/// desktop with the Haruspex window open held 2.8 GB of a 16 GB card, and
/// once llama-server's share left less than that, prefill fell from about
/// 1,270 to 70 tok/s: llama.cpp doesn't fail there, so the backoff ladder
/// never steps in.
const WIZARD_DESKTOP_BYTES: u64 = 3 * 1024 * 1024 * 1024;

/// Whether the setup wizard should leave MTP on for `model_id` at `context`
/// in `vram_bytes`. Off only when the draft context is what takes the model
/// past [`WIZARD_DESKTOP_BYTES`] of headroom, so a 16 GB card keeps the
/// bigger context and gives up the decode speedup (Ternary Bonsai 27B: 128k,
/// 13.4 GB with MTP and 12.7 GB without). On when there is room either way,
/// or no room either way, since then MTP isn't what decides it. Models
/// without a head say yes: the setting is inert for them.
pub fn wizard_mtp_for(model_id: &str, vram_bytes: u64, context: u32) -> bool {
    wizard_mtp_with(model_id, vram_bytes, context, FitOptions::with_mtp(true))
}

/// [`wizard_mtp_for`] with the projector placement and KV-cache type the
/// wizard chose (`base`; its `mtp_enabled` is ignored).
pub fn wizard_mtp_with(model_id: &str, vram_bytes: u64, context: u32, base: FitOptions) -> bool {
    let registry = model_registry();
    let Some(model) = registry.iter().find(|m| m.id == model_id) else {
        return true;
    };
    if !model.mtp.is_supported() || model.kv_bytes_per_token == KV_PER_TOKEN_UNKNOWN {
        return true;
    }
    let need = |mtp: bool| {
        let opts = FitOptions {
            mtp_enabled: mtp,
            ..base
        };
        fixed_vram_bytes(model, opts) - VRAM_RESERVE_BYTES
            + WIZARD_DESKTOP_BYTES
            + context as u64 * opts.kv_bytes_per_context_token(model)
    };
    need(true) <= vram_bytes || need(false) > vram_bytes
}

pub struct ModelManager {
    models_dir: PathBuf,
    cancel_flag: watch::Sender<bool>,
    /// What is downloading now, if anything. See [`ModelManager::begin_download`].
    active: Arc<std::sync::Mutex<Option<String>>>,
    bus: EventBus,
}

/// Optional progress sink called alongside [`EventBus`] publication.
pub type ProgressSink<'a> = &'a (dyn Fn(DownloadProgress) + Send + Sync);

fn publish_progress(
    bus: Option<&EventBus>,
    sink: Option<ProgressSink<'_>>,
    id: &str,
    file: Option<&str>,
    progress: DownloadProgress,
) {
    if let Some(bus) = bus {
        let percent = if progress.total > 0 {
            (progress.downloaded as f64 / progress.total as f64) * 100.0
        } else {
            0.0
        };
        bus.publish(CoreEvent::DownloadProgress {
            id: id.to_string(),
            downloaded_bytes: progress.downloaded,
            total_bytes: progress.total,
            percent,
            file: file.map(str::to_string),
            speed_bps: progress.speed_bps,
            stage: progress.stage.clone(),
        });
    }
    if let Some(sink) = sink {
        sink(progress);
    }
}

/// Holds the download slot; frees it when dropped — done, failed or cancelled.
pub struct ActiveDownload {
    slot: Arc<std::sync::Mutex<Option<String>>>,
}

impl Drop for ActiveDownload {
    fn drop(&mut self) {
        *self.slot.lock_or_recover() = None;
    }
}

/// Take the one download slot for `key`, or say what holds it.
///
/// One download at a time: the cancel flag and the progress events are shared,
/// so two at once could not be told apart or cancelled separately — and two of
/// the SAME model would both append to one `.partial`, corrupting it. That
/// happened as soon as Settings could be left and reopened mid-download, which
/// forgets the first and offers the button again.
fn take_slot(
    slot: &Arc<std::sync::Mutex<Option<String>>>,
    key: &str,
) -> Result<ActiveDownload, String> {
    let mut held = slot.lock_or_recover();
    if let Some(other) = held.as_deref() {
        return Err(if other == key {
            "This model is already downloading.".to_string()
        } else {
            format!("Another download is running ({other}) — wait for it or cancel it.")
        });
    }
    *held = Some(key.to_string());
    Ok(ActiveDownload {
        slot: Arc::clone(slot),
    })
}

/// Total expected size for a (possibly resumed) download. When resuming, the
/// server's `Content-Length` covers only the *remaining* bytes, so add what's
/// already on disk; fall back to the registry's expected size when the server
/// omits `Content-Length`.
fn resume_total_size(existing_size: u64, content_length: Option<u64>, expected_size: u64) -> u64 {
    if existing_size > 0 {
        existing_size + content_length.unwrap_or(expected_size.saturating_sub(existing_size))
    } else {
        content_length.unwrap_or(expected_size)
    }
}

/// Bytes/sec for the current session — excludes the pre-existing resumed
/// bytes so a resumed download doesn't report an inflated initial speed.
fn download_speed_bps(downloaded: u64, existing_size: u64, elapsed_secs: f64) -> u64 {
    if elapsed_secs > 0.0 {
        (downloaded.saturating_sub(existing_size) as f64 / elapsed_secs) as u64
    } else {
        0
    }
}

/// How long a download waits for the server before it gives up. What has
/// arrived stays on disk, so the next try goes on from there.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// Wait for the server's next answer, but no longer than [`STALL_TIMEOUT`],
/// and stop at once on Cancel.
async fn next_or_cancel<T>(
    next: impl Future<Output = T>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<T, String> {
    tokio::select! {
        biased;
        Ok(_) = cancel.wait_for(|c| *c) => Err("Download cancelled".to_string()),
        got = tokio::time::timeout(STALL_TIMEOUT, next) => {
            got.map_err(|_| "Download stalled: the server stopped sending.".to_string())
        }
    }
}

/// The file's full size as a 416 answer states it (`Content-Range: bytes */N`).
fn size_from_unsatisfied_range(response: &reqwest::Response) -> Option<u64> {
    response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)?
        .to_str()
        .ok()?
        .strip_prefix("bytes */")?
        .parse()
        .ok()
}

/// One file of a [`ModelManager::download_set`]: where it comes from, where
/// it goes, and what it must hash to.
pub struct VerifiedFile<'a> {
    pub url: &'a str,
    pub dir: &'a Path,
    pub filename: &'a str,
    pub size_bytes: u64,
    pub sha256: &'a str,
}

/// Build a [`ModelInfo`] for a user-imported `.gguf` on disk by reading its
/// GGUF header metadata (architecture, KV geometry, bundled MTP).
pub fn imported_model_info(path: &Path) -> ModelInfo {
    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let id = filename
        .strip_suffix(".gguf")
        .or_else(|| filename.strip_suffix(".GGUF"))
        .unwrap_or(&filename)
        .to_string();
    let size_bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let meta = crate::gguf::read_metadata(path);
    let (description, mtp, kv_bytes_per_token) = match meta {
        Some(m) => (
            m.summary_description(),
            if m.has_mtp() {
                MtpSource::Bundled
            } else {
                MtpSource::None
            },
            m.kv_bytes_per_token_q8().unwrap_or(KV_PER_TOKEN_UNKNOWN),
        ),
        None => (
            "Imported model".to_string(),
            MtpSource::None,
            KV_PER_TOKEN_UNKNOWN,
        ),
    };
    ModelInfo {
        id,
        filename,
        url: String::new(),
        sha256: String::new(),
        size_bytes,
        description,
        downloaded: true,
        mmproj_filename: None,
        mmproj_url: None,
        mmproj_size_bytes: None,
        mtp,
        kv_bytes_per_token,
        expert_bytes: None,
        cpu_weight_bytes: 0,
        ple: None,
        mtp_draft_max: None,
    }
}

/// The projector among `names` (files in the models folder) that belongs to
/// `model_filename`, a GGUF with no lineup entry: one named
/// `<prefix>-mmproj….gguf` where the model's own name starts `<prefix>-`.
/// The longest prefix wins, so `Qwen3.5-9B-Q4_K_M.gguf` takes
/// `Qwen3.5-9B-mmproj-F16.gguf` over a `Qwen3.5-mmproj-F16.gguf`.
fn projector_named_for(
    model_filename: &str,
    names: impl Iterator<Item = String>,
) -> Option<String> {
    names
        .filter(|name| name.ends_with(".gguf"))
        .filter_map(|name| {
            let prefix = name.split_once("-mmproj")?.0;
            let fits = !prefix.is_empty()
                && model_filename
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with('-'));
            fits.then(|| (prefix.len(), name.clone()))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, name)| name)
}

impl ModelManager {
    pub fn new(models_dir: PathBuf, bus: EventBus) -> Self {
        Self {
            models_dir,
            cancel_flag: watch::Sender::new(false),
            active: Arc::new(std::sync::Mutex::new(None)),
            bus,
        }
    }

    pub fn event_bus(&self) -> &EventBus {
        &self.bus
    }

    /// Take the download slot for `key` (`llm:<id>`, `image:<id>`, `comfy:<family>`).
    pub fn begin_download(&self, key: &str) -> Result<ActiveDownload, String> {
        take_slot(&self.active, key)
    }

    /// What is downloading now, for a screen opened after the download began.
    pub fn active_download(&self) -> Option<String> {
        self.active.lock_or_recover().clone()
    }

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    pub async fn ensure_models_dir(&self) -> Result<(), String> {
        fs::create_dir_all(&self.models_dir)
            .await
            .map_err(|e| format!("Failed to create models directory: {}", e))
    }

    /// The current lineup, downloaded or not, plus every other GGUF on disk:
    /// the user's own, and any model that has left the lineup.
    pub async fn list_models(&self) -> Vec<ModelInfo> {
        let mut registry = model_registry();
        for model in &mut registry {
            let path = self.models_dir.join(&model.filename);
            // Without its table the model can't start, so it isn't ready:
            // the download button then fetches what's missing.
            let table_ok = model
                .ple
                .as_ref()
                .is_none_or(|t| self.models_dir.join(&t.filename).exists());
            model.downloaded = path.exists() && table_ok;
        }
        // Surface user-imported standalone GGUFs with real header metadata so
        // they appear in Settings → Models alongside catalog models.
        let mut imported = Vec::new();
        if let Ok(mut entries) = fs::read_dir(&self.models_dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name().to_string_lossy().to_string();
                let is_standalone = name.ends_with(".gguf")
                    && !name.ends_with(".partial")
                    && !name.contains("mmproj")
                    && !is_companion_file(&name);
                if is_standalone && !registry.iter().any(|m| m.filename == name) {
                    imported.push(imported_model_info(&entry.path()));
                }
            }
        }
        imported.sort_by(|a, b| a.filename.cmp(&b.filename));
        registry.extend(imported);
        registry
    }

    #[allow(dead_code)]
    pub async fn list_downloaded(&self) -> Vec<String> {
        let mut downloaded = Vec::new();
        if let Ok(mut entries) = fs::read_dir(&self.models_dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.ends_with(".gguf") {
                    downloaded.push(name);
                }
            }
        }
        downloaded
    }

    #[allow(dead_code)]
    pub fn get_model_path(&self, filename: &str) -> PathBuf {
        self.models_dir.join(filename)
    }

    pub fn find_any_model(&self) -> Option<PathBuf> {
        if let Ok(entries) = std::fs::read_dir(&self.models_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                // Skip partial downloads, mmproj files, and MTP drafters —
                // none are standalone models. `read_dir` order is arbitrary,
                // so without the drafter check this could hand back a 465 MB
                // draft head as "the model" and start the server on it.
                if name.ends_with(".gguf")
                    && !name.ends_with(".partial")
                    && !name.contains("mmproj")
                    && !is_companion_file(&name)
                {
                    return Some(entry.path());
                }
            }
        }
        None
    }

    /// Given a path to a downloaded model weights file, return the path to
    /// its multimodal projector file if one exists on disk. A lineup model
    /// uses the projector its entry names, or none. Any other GGUF (the
    /// user's own, or one that has left the lineup) uses a projector on disk
    /// named after it: `Qwen3.5-9B-Q4_K_M.gguf` finds
    /// `Qwen3.5-9B-mmproj-F16.gguf`.
    pub fn find_mmproj_for_model(&self, model_path: &Path) -> Option<PathBuf> {
        let model_filename = model_path.file_name()?.to_string_lossy().to_string();
        let registry = model_registry();
        if let Some(entry) = registry.iter().find(|m| m.filename == model_filename) {
            let mmproj_path = self.models_dir.join(entry.mmproj_filename.as_ref()?);
            return mmproj_path.exists().then_some(mmproj_path);
        }
        let names = std::fs::read_dir(&self.models_dir)
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string());
        projector_named_for(&model_filename, names).map(|name| self.models_dir.join(name))
    }

    /// Path to the sibling MTP drafter for `model_path`, when the model uses
    /// one and it's actually on disk. `None` for a bundled head (nothing to
    /// pass) and for a model whose drafter hasn't been downloaded — the
    /// caller must then leave `--spec-type draft-mtp` off, since llama.cpp
    /// only auto-discovers the sibling for `-hf` downloads, never for the
    /// local `--model` paths we pass.
    pub fn find_mtp_draft_for_model(&self, model_path: &Path) -> Option<PathBuf> {
        let model_filename = model_path.file_name()?.to_string_lossy().to_string();
        let MtpSource::Sibling { filename, .. } = mtp_source_for(&model_filename) else {
            return None;
        };
        let draft_path = self.models_dir.join(filename);
        draft_path.exists().then_some(draft_path)
    }

    /// Path to the `--ple` table `model_path` loads, when the model has one
    /// and it is on disk.
    pub fn find_ple_for_model(&self, model_path: &Path) -> Option<PathBuf> {
        let model_filename = model_path.file_name()?.to_string_lossy().to_string();
        let table = self.models_dir.join(ple_for(&model_filename)?.filename);
        table.exists().then_some(table)
    }

    /// Core resumable download: streams `url` into `partial_path` (resuming from
    /// any bytes already there when the server honors a `Range` request), emits
    /// throttled `download-progress` events tagged `stage_label`, optionally
    /// verifies a SHA-256 over the completed file, then atomically renames it to
    /// `final_path`.
    ///
    /// Callers own the "already downloaded" short-circuit, creating the
    /// destination directory, and resetting `cancel_flag` before the call.
    /// `sha_check`, when `Some((hex, ui_label))`, is verified *before* the
    /// rename so a corrupt partial is never promoted to the final path.
    #[allow(clippy::too_many_arguments)]
    pub async fn download_to_partial(
        &self,
        client: &reqwest::Client,
        sink: Option<ProgressSink<'_>>,
        url: &str,
        partial_path: &Path,
        final_path: &Path,
        expected_size: u64,
        stage_label: &str,
        sha_check: Option<(&str, &str)>,
    ) -> Result<(), String> {
        let existing_size = if partial_path.exists() {
            fs::metadata(partial_path)
                .await
                .map(|m| m.len())
                .unwrap_or(0)
        } else {
            0
        };

        info!("{}: resume from {} bytes", stage_label, existing_size);

        let mut cancel = self.cancel_flag.subscribe();
        let mut request = client.get(url);
        if existing_size > 0 {
            request = request.header("Range", format!("bytes={}-", existing_size));
        }
        let mut response = next_or_cancel(request.send(), &mut cancel)
            .await?
            .map_err(|e| format!("Download failed: {}", e))?;

        // 416: nothing follows the bytes on disk. Either the partial is the
        // whole file (the app closed before the rename), or it isn't this
        // file's beginning and the download starts again.
        let mut whole = false;
        if existing_size > 0 && response.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            let full_size = size_from_unsatisfied_range(&response).unwrap_or(expected_size);
            whole = existing_size == full_size;
            info!("{stage_label}: 416 at {existing_size} of {full_size} bytes");
            if !whole {
                response = next_or_cancel(client.get(url).send(), &mut cancel)
                    .await?
                    .map_err(|e| format!("Download failed: {}", e))?;
            }
        }

        if !whole && !response.status().is_success() {
            return Err(format!(
                "Download failed with status: {}",
                response.status()
            ));
        }

        // Only treat this as a resume when the server actually honored the
        // Range header (206). A 200 means it's sending the whole file —
        // appending that to the partial would silently corrupt it (and the
        // corrupt file would pass the 4-byte GGUF magic check).
        let resumed = whole || (existing_size > 0 && response.status().as_u16() == 206);
        if existing_size > 0 && !resumed {
            info!(
                "{}: server ignored Range (status {}), restarting from zero",
                stage_label,
                response.status()
            );
        }
        let base_offset = if resumed { existing_size } else { 0 };

        let total_size = if whole {
            existing_size
        } else {
            resume_total_size(base_offset, response.content_length(), expected_size)
        };

        let mut open_opts = tokio::fs::OpenOptions::new();
        open_opts.create(true);
        if resumed {
            open_opts.append(true);
        } else {
            open_opts.write(true).truncate(true);
        }
        let mut file = open_opts
            .open(partial_path)
            .await
            .map_err(|e| format!("Failed to open file: {}", e))?;

        let mut downloaded = base_offset;
        let start_time = std::time::Instant::now();
        let mut last_progress_time = start_time;

        let download_id = self
            .active_download()
            .unwrap_or_else(|| stage_label.to_string());
        let file_name = final_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string());

        use tokio::io::AsyncWriteExt;
        let mut stream = response.bytes_stream();

        loop {
            // A 416's body is an error page, not the file.
            if whole {
                break;
            }
            let next = next_or_cancel(StreamExt::next(&mut stream), &mut cancel)
                .await
                .inspect_err(|e| info!("{stage_label}: {e}"))?;
            let Some(chunk_result) = next else { break };
            let chunk = chunk_result.map_err(|e| format!("Download error: {}", e))?;
            file.write_all(&chunk)
                .await
                .map_err(|e| format!("Write error: {}", e))?;

            downloaded += chunk.len() as u64;

            let now = std::time::Instant::now();
            if now.duration_since(last_progress_time).as_millis() >= 100 {
                let elapsed = now.duration_since(start_time).as_secs_f64();
                publish_progress(
                    Some(&self.bus),
                    sink,
                    &download_id,
                    file_name.as_deref(),
                    DownloadProgress {
                        downloaded,
                        total: total_size,
                        speed_bps: download_speed_bps(downloaded, base_offset, elapsed),
                        stage: stage_label.to_string(),
                    },
                );
                last_progress_time = now;
            }
        }

        file.flush()
            .await
            .map_err(|e| format!("Flush error: {}", e))?;
        drop(file);

        let elapsed = start_time.elapsed().as_secs_f64();
        publish_progress(
            Some(&self.bus),
            sink,
            &download_id,
            file_name.as_deref(),
            DownloadProgress {
                downloaded,
                total: total_size,
                speed_bps: download_speed_bps(downloaded, base_offset, elapsed),
                stage: stage_label.to_string(),
            },
        );

        if let Some((expected_sha, verify_label)) = sha_check {
            info!("{}: verifying SHA256...", stage_label);
            verify_sha256(
                partial_path,
                expected_sha,
                Some(&self.bus),
                sink,
                &download_id,
                file_name.as_deref(),
                verify_label,
            )
            .await?;
        }

        fs::rename(partial_path, final_path)
            .await
            .map_err(|e| format!("Failed to finalize download: {}", e))?;

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_file(
        &self,
        client: &reqwest::Client,
        sink: Option<ProgressSink<'_>>,
        url: &str,
        filename: &str,
        expected_size: u64,
        stage_label: &str,
    ) -> Result<(PathBuf, bool), String> {
        self.ensure_models_dir().await?;
        let final_path = self.models_dir.join(filename);
        let partial_path = self.models_dir.join(format!("{}.partial", filename));

        if final_path.exists() {
            info!("{} already downloaded: {}", stage_label, filename);
            return Ok((final_path, false));
        }

        self.download_to_partial(
            client,
            sink,
            url,
            &partial_path,
            &final_path,
            expected_size,
            stage_label,
            None,
        )
        .await?;

        info!("{} download complete: {}", stage_label, filename);
        Ok((final_path, true))
    }

    pub async fn download_model(
        &self,
        client: &reqwest::Client,
        sink: Option<ProgressSink<'_>>,
        model_id: &str,
    ) -> Result<PathBuf, String> {
        let registry = model_registry();
        let model = registry
            .iter()
            .find(|m| m.id == model_id)
            .ok_or_else(|| format!("Unknown model: {}", model_id))?
            .clone();

        self.reset_cancel().await;
        let dl_key = format!("llm:{model_id}");

        let (final_path, fetched) = self
            .download_file(
                client,
                sink,
                &model.url,
                &model.filename,
                model.size_bytes,
                "Downloading model",
            )
            .await?;

        if fetched && !model.sha256.is_empty() {
            info!("Verifying SHA256...");
            verify_sha256(
                &final_path,
                &model.sha256,
                Some(&self.bus),
                sink,
                &dl_key,
                Some(&model.filename),
                "Verifying model",
            )
            .await?;
        }

        if let (Some(mmproj_url), Some(mmproj_filename), Some(mmproj_size)) = (
            model.mmproj_url.as_ref(),
            model.mmproj_filename.as_ref(),
            model.mmproj_size_bytes,
        ) {
            let (mmproj_path, fetched) = self
                .download_file(
                    client,
                    sink,
                    mmproj_url,
                    mmproj_filename,
                    mmproj_size,
                    "Downloading vision projector",
                )
                .await?;
            if let Some(expected) = mmproj_sha256_for_url(mmproj_url).filter(|_| fetched) {
                info!("Verifying mmproj SHA256...");
                verify_sha256(
                    &mmproj_path,
                    expected,
                    Some(&self.bus),
                    sink,
                    &dl_key,
                    Some(mmproj_filename),
                    "Verifying vision projector",
                )
                .await?;
            }
        }

        if let Some(table) = &model.ple {
            let (table_path, fetched) = self
                .download_file(
                    client,
                    sink,
                    &table.url,
                    &table.filename,
                    table.size_bytes,
                    "Downloading n-gram table",
                )
                .await?;
            if fetched {
                info!("Verifying n-gram table SHA256...");
                verify_sha256(
                    &table_path,
                    &table.sha256,
                    Some(&self.bus),
                    sink,
                    &dl_key,
                    Some(&table.filename),
                    "Verifying n-gram table",
                )
                .await?;
            }
        }

        if let MtpSource::Sibling {
            filename,
            url,
            size_bytes,
            sha256,
            ..
        } = &model.mtp
        {
            let (draft_path, fetched) = self
                .download_file(
                    client,
                    sink,
                    url,
                    filename,
                    *size_bytes,
                    "Downloading MTP drafter",
                )
                .await?;
            if fetched && !sha256.is_empty() {
                info!("Verifying MTP drafter SHA256...");
                verify_sha256(
                    &draft_path,
                    sha256,
                    Some(&self.bus),
                    sink,
                    &dl_key,
                    Some(filename),
                    "Verifying MTP drafter",
                )
                .await?;
            }
        }

        Ok(final_path)
    }

    pub async fn reset_cancel(&self) {
        self.cancel_flag.send_replace(false);
    }

    pub async fn download_set(
        &self,
        client: &reqwest::Client,
        sink: Option<ProgressSink<'_>>,
        key: &str,
        files: &[VerifiedFile<'_>],
    ) -> Result<(), String> {
        let _slot = self.begin_download(key)?;
        self.reset_cancel().await;
        let count = files.len();
        for (i, f) in files.iter().enumerate() {
            let of = format!("{} of {count}: {}", i + 1, f.filename);
            self.download_into(
                client,
                sink,
                f.url,
                f.dir,
                f.filename,
                f.size_bytes,
                f.sha256,
                &format!("Downloading {of}"),
                &format!("Verifying {of}"),
            )
            .await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn download_into(
        &self,
        client: &reqwest::Client,
        sink: Option<ProgressSink<'_>>,
        url: &str,
        dir: &Path,
        filename: &str,
        expected_size: u64,
        sha256: &str,
        stage_label: &str,
        verify_label: &str,
    ) -> Result<PathBuf, String> {
        let final_path = dir.join(filename);
        if final_path.exists() {
            return Ok(final_path);
        }
        let partial_path = dir.join(format!("{filename}.partial"));
        self.download_to_partial(
            client,
            sink,
            url,
            &partial_path,
            &final_path,
            expected_size,
            stage_label,
            Some((sha256, verify_label)),
        )
        .await?;
        Ok(final_path)
    }

    pub async fn cancel_download(&self) {
        self.cancel_flag.send_replace(true);
    }

    pub async fn import_model(&self, source_path: &str) -> Result<ModelInfo, String> {
        let source = Path::new(source_path);

        if !source.exists() {
            return Err("File not found".to_string());
        }

        // Validate GGUF magic bytes
        validate_gguf(source).await?;

        let filename = source
            .file_name()
            .ok_or("Invalid filename")?
            .to_string_lossy()
            .to_string();

        self.ensure_models_dir().await?;
        let dest = self.models_dir.join(&filename);

        // The picked file may already be the one in the models folder, by its
        // own path or through a link: copying it onto itself would empty it.
        let in_place = match (
            fs::canonicalize(source).await,
            fs::canonicalize(&dest).await,
        ) {
            (Ok(from), Ok(to)) => from == to,
            _ => false,
        };
        if !in_place {
            // Copy beside it and rename: a hard link to the source is replaced
            // rather than written through, and a copy that fails leaves a
            // model of the same name as it was.
            let copying = self.models_dir.join(format!("{filename}.importing"));
            let _ = fs::remove_file(&copying).await;
            let copied = match fs::copy(source, &copying).await {
                Ok(_) => fs::rename(&copying, &dest).await,
                Err(e) => Err(e),
            };
            if let Err(e) = copied {
                let _ = fs::remove_file(&copying).await;
                return Err(format!("Failed to copy model: {}", e));
            }
        }

        info!("Imported model: {}", filename);

        Ok(imported_model_info(&dest))
    }

    #[allow(dead_code)]
    pub async fn delete_model(&self, filename: &str) -> Result<(), String> {
        let path = self.models_dir.join(filename);
        if path.exists() {
            fs::remove_file(&path)
                .await
                .map_err(|e| format!("Failed to delete model: {}", e))?;
            info!("Deleted model: {}", filename);
        }

        // Remove companion files (vision projector + sibling MTP drafter) when
        // no other still-downloaded registry model shares them.
        let registry = model_registry();
        if let Some(deleted) = registry.iter().find(|m| m.filename == filename) {
            let remaining: Vec<&ModelInfo> = registry
                .iter()
                .filter(|m| m.filename != filename && self.models_dir.join(&m.filename).exists())
                .collect();

            if let Some(mmproj) = &deleted.mmproj_filename {
                let still_used = remaining
                    .iter()
                    .any(|m| m.mmproj_filename.as_deref() == Some(mmproj.as_str()));
                if !still_used {
                    let mmproj_path = self.models_dir.join(mmproj);
                    if mmproj_path.exists() {
                        let _ = fs::remove_file(&mmproj_path).await;
                        info!("Deleted unreferenced mmproj: {}", mmproj);
                    }
                }
            }

            if let MtpSource::Sibling {
                filename: draft, ..
            } = &deleted.mtp
            {
                let still_used = remaining.iter().any(
                    |m| matches!(&m.mtp, MtpSource::Sibling { filename: f, .. } if f == draft),
                );
                if !still_used {
                    let draft_path = self.models_dir.join(draft);
                    if draft_path.exists() {
                        let _ = fs::remove_file(&draft_path).await;
                        info!("Deleted unreferenced sibling MTP drafter: {}", draft);
                    }
                }
            }

            if let Some(table) = &deleted.ple {
                let still_used = remaining
                    .iter()
                    .any(|m| m.ple.as_ref().is_some_and(|p| p.filename == table.filename));
                if !still_used {
                    let table_path = self.models_dir.join(&table.filename);
                    if table_path.exists() {
                        let _ = fs::remove_file(&table_path).await;
                        info!("Deleted unreferenced n-gram table: {}", table.filename);
                    }
                }
            }
        }
        Ok(())
    }
}

/// Streaming hash — model files run to ~38 GB, far too large for the
/// previous read-whole-file-into-memory approach.
///
/// When `app` is provided, emits throttled `download-progress` events tagged
/// with `stage_label` so the UI shows movement during the (multi-GB, tens of
/// seconds) verification pass instead of looking frozen after the download
/// bar hits 100%.
async fn compute_sha256(
    path: &Path,
    bus: Option<&EventBus>,
    sink: Option<ProgressSink<'_>>,
    id: &str,
    file: Option<&str>,
    stage_label: &str,
) -> Result<String, String> {
    let total = fs::metadata(path).await.map(|m| m.len()).unwrap_or(0);
    let start = std::time::Instant::now();
    let mut last_emit = start;

    let emit = |downloaded: u64, speed_bps: u64| {
        publish_progress(
            bus,
            sink,
            id,
            file,
            DownloadProgress {
                downloaded,
                total,
                speed_bps,
                stage: stage_label.to_string(),
            },
        );
    };
    emit(0, 0);

    crate::hash_util::sha256_file(path, |hashed| {
        let now = std::time::Instant::now();
        if now.duration_since(last_emit).as_millis() >= 100 {
            let elapsed = now.duration_since(start).as_secs_f64();
            let speed = if elapsed > 0.0 {
                (hashed as f64 / elapsed) as u64
            } else {
                0
            };
            emit(hashed, speed);
            last_emit = now;
        }
    })
    .await
    .map_err(|e| format!("Failed to read file for hashing: {}", e))
}

async fn verify_sha256(
    path: &Path,
    expected: &str,
    bus: Option<&EventBus>,
    sink: Option<ProgressSink<'_>>,
    id: &str,
    file: Option<&str>,
    stage_label: &str,
) -> Result<(), String> {
    let hash = compute_sha256(path, bus, sink, id, file, stage_label).await?;
    if !hash.eq_ignore_ascii_case(expected) {
        fs::remove_file(path).await.ok();
        return Err("Download verification failed: SHA256 mismatch".to_string());
    }
    Ok(())
}

async fn validate_gguf(path: &Path) -> Result<(), String> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("Failed to read file: {}", e))?;
    let mut magic = [0u8; 4];
    if file.read_exact(&mut magic).await.is_err() {
        return Err("File too small to be a valid GGUF".to_string());
    }
    if magic != GGUF_MAGIC {
        return Err("Not a valid GGUF file (wrong magic bytes)".to_string());
    }
    Ok(())
}

/// The fit commands' optional flags resolved to [`FitOptions`], reading
/// installed RAM only when offload is on.
pub fn fit_options(
    mtp: Option<bool>,
    mmproj_on_cpu: Option<bool>,
    ram_offload: Option<bool>,
    parallel: Option<u32>,
    kv_cache_quant: Option<String>,
) -> FitOptions {
    FitOptions {
        parallel: parallel
            .unwrap_or(1)
            .clamp(1, crate::model_fit::MAX_PARALLEL),
        mtp_enabled: mtp.unwrap_or(true),
        mmproj_on_cpu: mmproj_on_cpu.unwrap_or(false),
        ram_budget_bytes: if ram_offload.unwrap_or(false) {
            ram_offload_budget(crate::model_fit::total_ram_bytes())
        } else {
            0
        },
        kv_quant: KvCacheQuant::from_str_lossy(kv_cache_quant.as_deref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Measured on a 16 GB RX 9070 XT: at 128k, Bonsai's server took 13.4 GB
    /// with MTP and 12.7 GB without. MTP is what leaves less than the
    /// wizard's desktop allowance, so the wizard keeps 128k and turns it off.
    #[test]
    fn wizard_turns_mtp_off_only_where_it_costs_the_desktop() {
        let mb = 1024 * 1024;
        let bonsai = "Ternary-Bonsai-2.5-27B-Q2_0-mtp";
        let card16 = 16_303 * mb;
        let ctx = recommended_context_for(bonsai, card16, FitOptions::with_mtp(true));
        assert_eq!(ctx, 131_072);
        assert!(!wizard_mtp_for(bonsai, card16, ctx));
        // Room either way: a 24 GB card, or 64k on the 16 GB one.
        assert!(wizard_mtp_for(bonsai, 24_110 * mb, ctx));
        assert!(wizard_mtp_for(bonsai, card16, 65_536));
        // No room either way: MTP isn't what decides it.
        assert!(wizard_mtp_for(bonsai, 12_038 * mb, ctx));
        // No head, or a model we don't know: the setting is inert.
        assert!(wizard_mtp_for("Qwen3.5-9B-IQ4_NL", 8_188 * mb, 32_768));
        assert!(wizard_mtp_for("nope", card16, ctx));
        // The 24 GB dense alternative keeps MTP on its own tier.
        let q38 = "Qwen3.8-27B-UD-IQ4_XS";
        let card24 = 24_110 * mb;
        let c = recommended_context_for(q38, card24, FitOptions::with_mtp(true));
        assert!(wizard_mtp_for(q38, card24, c));
    }

    fn temp_dir(prefix: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("haruspex-core-{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn resume_total_size_fresh_download_uses_content_length() {
        assert_eq!(resume_total_size(0, Some(1000), 5000), 1000);
        assert_eq!(resume_total_size(0, None, 5000), 5000);
    }

    #[test]
    fn resume_total_size_resumed_adds_existing_to_remaining() {
        // Server reports only the remaining 600 bytes; 400 already on disk.
        assert_eq!(resume_total_size(400, Some(600), 1000), 1000);
        // No Content-Length → expected(1000) - existing(400) = 600 remaining.
        assert_eq!(resume_total_size(400, None, 1000), 1000);
    }

    #[test]
    fn resume_total_size_existing_beyond_expected_saturates() {
        assert_eq!(resume_total_size(1200, None, 1000), 1200);
    }

    #[test]
    fn download_speed_bps_basics() {
        assert_eq!(download_speed_bps(1000, 0, 0.0), 0); // no elapsed time
                                                         // 500 new bytes (downloaded 900, resumed-from 400) over 0.5s = 1000 B/s.
        assert_eq!(download_speed_bps(900, 400, 0.5), 1000);
    }

    /// No tier default may land on the context floor. A model whose weights
    /// crowd out the KV cache still "fits" as far as the picker is concerned,
    /// it just silently runs at 8k — which is the failure mode that makes a
    /// bigger model at a lower quant a bad trade.
    #[test]
    fn every_tier_default_clears_the_context_floor() {
        // (VRAM the tier targets, its default model) — cards report a little
        // under nominal, so use the same short values as the tier table.
        let tiers = [
            (8188u64, "Qwen3.5-9B-IQ4_NL"),
            (12038, "Qwen3.5-9B-UD-Q6_K_XL"),
            (16303, "gemma-4-12b-it-UD-Q6_K_XL"),
            (24110, "Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS"),
            (32510, "Qwen4-35B-A3B-GSQ-RCO-Q4_K_S"),
        ];
        for (vram_mb, id) in tiers {
            let ctx = recommended_context_for(
                id,
                vram_mb * 1024 * 1024,
                FitOptions::with_mtp(true), // the shipped default
            );
            assert!(
                ctx >= 32768,
                "{id} at {vram_mb} MB recommends only {ctx} — too tight for the tier"
            );
        }

        // The opt-in alternatives have to clear it too, or picking one
        // quietly halves the window. Each is paired with the tier it belongs
        // to, since that's the only VRAM it's offered at.
        let alternatives = [
            ("Qwen3.8-27B-UD-IQ4_XS", 24110u64),
            ("Qwen3.8-27B-UD-Q4_K_XL", 32510),
        ];
        for (id, vram_mb) in alternatives {
            let ctx =
                recommended_context_for(id, vram_mb * 1024 * 1024, FitOptions::with_mtp(true));
            assert!(ctx >= 32768, "{id} at {vram_mb} MB recommends only {ctx}");
        }
    }

    /// Every lineup URL still resolves upstream, at exactly the byte count
    /// and sha256 the registry declares. Network-dependent, so `#[ignore]`d —
    /// run with `cargo test -- --ignored registry_urls`.
    ///
    /// This is the check that would have caught Unsloth dropping the
    /// `Qwen3.8-27B-IQ4_NL` quant from its repo: the dense 24 GB pick 404'd
    /// for months and `model_registry_urls_are_valid` never noticed, because
    /// it only asserts the URL starts with huggingface.co. The hash check
    /// catches a re-upload under the same name, which Unsloth did to both
    /// Qwen 3.8 27B quants in November 2026: every fresh download then
    /// failed verification with a SHA256 mismatch (#1649).
    ///
    /// Every URL is now pinned to a revision (see
    /// `catalog_urls_pin_a_revision`), so a failure here means a pinned
    /// revision or file went away upstream, not that a shipped hash went
    /// stale. The `Model registry drift` workflow runs it nightly.
    #[tokio::test]
    #[ignore]
    async fn registry_urls_resolve_at_the_declared_size() {
        // Stop at HF's redirect: the 302 carries `x-linked-size` and
        // `x-linked-etag` (the LFS oid, which is the file's sha256); the CDN
        // response behind it does not.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let mut checked = std::collections::HashSet::new();
        let mut failures = Vec::new();

        for model in model_registry() {
            let mut targets = vec![(model.url.clone(), model.size_bytes, model.sha256.clone())];
            if let (Some(url), Some(size)) = (model.mmproj_url, model.mmproj_size_bytes) {
                let sha = mmproj_sha256_for_url(&url).unwrap_or_default().to_string();
                targets.push((url, size, sha));
            }
            // A drafter that 404s or changed size fails the download the same
            // way the weights would, so it needs the same guard.
            if let MtpSource::Sibling {
                url,
                size_bytes,
                sha256,
                ..
            } = &model.mtp
            {
                targets.push((url.clone(), *size_bytes, sha256.clone()));
            }
            for (url, expected, expected_sha) in targets {
                if !checked.insert(url.clone()) {
                    continue; // several models share one projector
                }
                let resp = match client.head(&url).send().await {
                    Ok(r) => r,
                    Err(e) => {
                        failures.push(format!("{}: request failed: {e}", url));
                        continue;
                    }
                };
                if !(resp.status().is_success() || resp.status().is_redirection()) {
                    failures.push(format!("{}: HTTP {}", url, resp.status()));
                    continue;
                }
                // A repo rename answers with a redirect to a path on
                // huggingface.co, whose headers describe the redirect page,
                // not the file (#1692).
                if resp.status().is_redirection() {
                    if let Some(path) = resp
                        .headers()
                        .get("location")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.strip_prefix('/'))
                    {
                        failures.push(format!(
                            "{url}: moved to https://huggingface.co/{path}; re-point the entry"
                        ));
                        continue;
                    }
                }
                // `content_length()` is None for a HEAD response, so read the
                // header. HF also exposes `x-linked-size` for LFS objects.
                let header = |name: &str| {
                    resp.headers()
                        .get(name)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                };
                let actual = header("x-linked-size")
                    .or_else(|| header("content-length"))
                    .unwrap_or(0);
                if actual != expected {
                    failures.push(format!("{}: declared {expected}, upstream {actual}", url));
                }
                let upstream_sha = resp
                    .headers()
                    .get("x-linked-etag")
                    .and_then(|v| v.to_str().ok())
                    .map(|v| v.trim_matches('"').to_string())
                    .unwrap_or_default();
                if upstream_sha != expected_sha {
                    failures.push(format!(
                        "{}: declared sha256 {expected_sha}, upstream {upstream_sha}",
                        url
                    ));
                }
            }
        }

        assert!(
            failures.is_empty(),
            "registry drift:\n  {}",
            failures.join("\n  ")
        );
    }

    #[test]
    fn model_registry_has_expected_entries() {
        let models = model_registry();
        assert_eq!(models.len(), 13);

        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert!(ids.contains(&"Qwen3.5-4B-IQ4_NL"));
        assert!(ids.contains(&"Spark-X2.6-4B-Q4_K_M"));
        assert!(ids.contains(&"Qwen3.5-9B-IQ4_NL"));
        assert!(ids.contains(&"Qwen3.5-9B-UD-Q6_K_XL"));
        // 16 GB: Qwen4 partly in RAM, or Bonsai on the GPU alone; Gemma 4
        // 12B as the opt-in.
        assert!(ids.contains(&"Qwen4-35B-A3B-GSQ-RCO-IQ2_S"));
        assert!(ids.contains(&"Ternary-Bonsai-2.5-27B-Q2_0-mtp"));
        assert!(ids.contains(&"gemma-4-12b-it-UD-Q6_K_XL"));
        // 24 GB: Qwen4, with Qwen 3.6 as the fallback and the dense opt-in.
        assert!(ids.contains(&"Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS"));
        assert!(ids.contains(&"Qwen4-35B-A3B-GSQ-RCO-Q4_K_S"));
        assert!(ids.contains(&"Qwen3.6-35B-A3B-UD-IQ4_NL"));
        assert!(ids.contains(&"Qwen3.8-27B-UD-IQ4_XS"));
        // 32 GB: same again, one quant up each.
        assert!(ids.contains(&"Qwen3.6-35B-A3B-UD-Q5_K_XL"));
        assert!(ids.contains(&"Qwen3.8-27B-UD-Q4_K_XL"));
    }

    /// The guard that earns the declared `kv_bytes_per_token` field: an entry
    /// added without one used to fall through the old substring match to
    /// `None`, which silently disabled context-fit prediction for that model.
    #[test]
    fn every_registry_entry_declares_kv_cost() {
        for model in model_registry() {
            assert_ne!(
                model.kv_bytes_per_token, KV_PER_TOKEN_UNKNOWN,
                "{} declares no per-token KV cost",
                model.id
            );
        }
    }

    /// Where each lineup model's MTP head comes from. Verified by reading the
    /// GGUF metadata of every lineup file for `blk.N.nextn.*` tensors: only
    /// the dense Qwen 3.8 27B quants carry one inline. The 9B quants, the 3.6
    /// 27B and the 35B-A3B carry none even though several of their HF configs
    /// declare `mtp_num_hidden_layers` / `nextn_predict_layers`, so a blanket
    /// `--spec-type draft-mtp` would fail the server's start on them.
    ///
    /// Gemma 4 12B carries none inline either, but Unsloth publishes a
    /// drafter as a separate file that fits inside the 16 GB tier's headroom
    /// — the lineup's one `Sibling`.
    #[test]
    fn mtp_head_source_is_declared_per_file() {
        const BUNDLED: &[&str] = &[
            "Qwen3.8-27B-UD-IQ4_XS",
            "Qwen3.8-27B-UD-Q4_K_XL",
            "Ternary-Bonsai-2.5-27B-Q2_0-mtp", // the `-mtp` file: 3.8's head at blk.64
            "Qwen4-35B-A3B-GSQ-RCO-IQ2_S",     // blk.40
            "Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS",
            "Qwen4-35B-A3B-GSQ-RCO-Q4_K_S",
        ];
        const SIBLING: &[&str] = &["gemma-4-12b-it-UD-Q6_K_XL"];
        for model in model_registry() {
            let id = model.id.as_str();
            if BUNDLED.contains(&id) {
                assert_eq!(model.mtp, MtpSource::Bundled, "{id} should be bundled");
            } else if SIBLING.contains(&id) {
                assert!(
                    matches!(model.mtp, MtpSource::Sibling { .. }),
                    "{id} should carry a sibling drafter"
                );
            } else {
                assert_eq!(model.mtp, MtpSource::None, "unexpected mtp source on {id}");
            }
        }
        assert!(mtp_source_for("Qwen3.8-27B-UD-IQ4_XS.gguf").is_supported());
        assert!(mtp_source_for("gemma-4-12b-it-UD-Q6_K_XL.gguf").is_supported());
        assert!(mtp_source_for("Ternary-Bonsai-2.5-27B-Q2_0-mtp.gguf").is_supported());
        assert!(!mtp_source_for("Qwen3.6-27B-IQ4_NL.gguf").is_supported());
        assert!(!mtp_source_for("Qwen3.5-9B-IQ4_NL.gguf").is_supported());
        // A GGUF the user dropped in themselves: we know nothing about it.
        assert!(!mtp_source_for("Some-Imported-Model.gguf").is_supported());
    }

    /// The drafter is a whole extra file in the 16 GB tier's headroom, so the
    /// thing to guard is that turning MTP on doesn't quietly cost a rung of
    /// context — the trade that made this tier pick a 12B in the first place.
    #[test]
    fn the_gemma_drafter_fits_without_costing_context() {
        let id = "gemma-4-12b-it-UD-Q6_K_XL";
        let vram = 16303 * 1024 * 1024u64; // a "16 GB" card, reported short
        let on = context_ceiling_for(id, vram, FitOptions::with_mtp(true)).unwrap();
        let off = context_ceiling_for(id, vram, FitOptions::default()).unwrap();
        assert_eq!(off, 262144, "the 12B should reach the top of the ladder");
        assert_eq!(on, off, "the drafter must not cost a rung of context");

        // And it is genuinely being charged for — an equality that held
        // because the weights were never counted would be worthless.
        let MtpSource::Sibling { size_bytes, .. } =
            mtp_source_for("gemma-4-12b-it-UD-Q6_K_XL.gguf")
        else {
            panic!("the 12B should carry a sibling drafter");
        };
        assert_eq!(size_bytes, GEMMA4_12B_MTP_SIZE);
        let registry = model_registry();
        let model = registry.iter().find(|m| m.id == id).unwrap();
        assert_eq!(
            fixed_vram_bytes(model, FitOptions::with_mtp(true))
                - fixed_vram_bytes(model, FitOptions::default()),
            MTP_FIXED_BYTES + GEMMA4_12B_MTP_SIZE
        );
    }

    #[test]
    fn a_model_off_the_lineup_finds_the_projector_named_after_it() {
        let names = || {
            [
                "Qwen3.5-9B-mmproj-F16.gguf",
                "Qwen3.5-mmproj-F16.gguf",
                "Qwen3.6-27B-mmproj-F16.gguf",
                "mmproj-F16.gguf",
                "Qwen3.5-9B-mmproj-F16.gguf.partial",
            ]
            .into_iter()
            .map(String::from)
        };
        assert_eq!(
            projector_named_for("Qwen3.5-9B-Q4_K_M.gguf", names()).as_deref(),
            Some("Qwen3.5-9B-mmproj-F16.gguf")
        );
        assert_eq!(
            projector_named_for("Qwen3.6-27B-IQ4_NL.gguf", names()).as_deref(),
            Some("Qwen3.6-27B-mmproj-F16.gguf")
        );
        // Sharing only the start of a word is no match.
        assert_eq!(projector_named_for("Qwen3.6-270M.gguf", names()), None);
        assert_eq!(projector_named_for("Llama-3-8B.gguf", names()), None);
    }

    /// A model that left the lineup keeps its vision through the projector
    /// named after it; a lineup model with none stays text-only.
    #[test]
    fn find_mmproj_for_a_retired_model_and_a_text_only_one() {
        let dir = temp_dir("projector_by_name");
        let mgr = ModelManager {
            models_dir: dir.clone(),
            cancel_flag: watch::Sender::new(false),
            bus: EventBus::default(),
            active: Arc::new(std::sync::Mutex::new(None)),
        };
        for name in [
            "Qwen3.5-9B-Q4_K_M.gguf",
            "Qwen3.5-9B-mmproj-F16.gguf",
            "Spark-X2.6-4B-Q4_K_M.gguf",
            "Spark-X2.6-4B-mmproj-F16.gguf",
        ] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        assert_eq!(
            mgr.find_mmproj_for_model(&dir.join("Qwen3.5-9B-Q4_K_M.gguf")),
            Some(dir.join("Qwen3.5-9B-mmproj-F16.gguf"))
        );
        assert_eq!(
            mgr.find_mmproj_for_model(&dir.join("Spark-X2.6-4B-Q4_K_M.gguf")),
            None
        );
    }

    /// Qwen4's n-gram table is not a model either, and a Qwen4 without it
    /// isn't downloaded: llama-server can't start it.
    #[tokio::test]
    async fn the_ngram_table_is_part_of_the_model_not_one() {
        let dir = temp_dir("ngram_table");
        let mgr = ModelManager {
            models_dir: dir.clone(),
            cancel_flag: watch::Sender::new(false),
            bus: EventBus::default(),
            active: Arc::new(std::sync::Mutex::new(None)),
        };
        let qwen4 = model_registry()
            .into_iter()
            .find(|m| m.id == "Qwen4-35B-A3B-GSQ-RCO-IQ2_S")
            .unwrap();
        let table = qwen4.ple.clone().expect("Qwen4 has an n-gram table");
        assert!(is_companion_file(&table.filename));
        assert_eq!(ple_for(&qwen4.filename), Some(table.clone()));
        assert_eq!(mtp_draft_max_for(&qwen4.filename), Some(2));

        let downloaded = |models: Vec<ModelInfo>| {
            models
                .into_iter()
                .find(|m| m.id == qwen4.id)
                .unwrap()
                .downloaded
        };
        fs::write(dir.join(&qwen4.filename), b"m").await.unwrap();
        assert!(!downloaded(mgr.list_models().await));
        assert_eq!(mgr.find_ple_for_model(&dir.join(&qwen4.filename)), None);
        fs::write(dir.join(&table.filename), b"t").await.unwrap();
        assert!(downloaded(mgr.list_models().await));
        assert_eq!(
            mgr.find_ple_for_model(&dir.join(&qwen4.filename)),
            Some(dir.join(&table.filename))
        );

        mgr.delete_model(&qwen4.filename).await.unwrap();
        assert!(!dir.join(&table.filename).exists());
    }

    /// A drafter sitting in the models dir is not a model. `read_dir` order is
    /// arbitrary, so first-run autodetect could otherwise start the server on
    /// a 465 MB draft head.
    #[test]
    fn drafter_files_are_not_mistaken_for_models() {
        assert!(is_sibling_drafter(&gemma4_12b_mtp_filename()));
        assert!(!is_sibling_drafter("gemma-4-12b-it-UD-Q6_K_XL.gguf"));
        assert!(!is_sibling_drafter("My-Own-mtp-Finetune.gguf"));
    }

    /// llama-server reserves a second context for the MTP draft before fitting
    /// the target, so the same VRAM buys less context with the flag on. Not
    /// modelling that would recommend a size that no longer fits, which shows
    /// up as a silent walk down the context-backoff ladder on every start.
    #[test]
    fn mtp_costs_context_only_for_the_model_that_uses_it() {
        let vram = 24 * 1024 * 1024 * 1024;
        let with =
            context_ceiling_for("Qwen3.8-27B-UD-IQ4_XS", vram, FitOptions::with_mtp(true)).unwrap();
        let without =
            context_ceiling_for("Qwen3.8-27B-UD-IQ4_XS", vram, FitOptions::default()).unwrap();
        assert!(
            with <= without,
            "MTP must not increase the predicted ceiling ({with} > {without})"
        );

        // A model with no head is unaffected by the preference either way.
        for id in ["Qwen3.6-35B-A3B-UD-IQ4_NL", "Qwen3.5-9B-UD-Q6_K_XL"] {
            assert_eq!(
                context_ceiling_for(id, vram, FitOptions::with_mtp(true)),
                context_ceiling_for(id, vram, FitOptions::default()),
                "{} has no MTP head and must not pay for one",
                id
            );
        }
    }

    /// Both dense 27B quants must predict a real context: the 3.8 id
    /// matched none of the old substring arms.
    #[test]
    fn dense_27b_context_ceiling_is_predictable() {
        let vram = 24 * 1024 * 1024 * 1024;
        for id in ["Qwen3.8-27B-UD-IQ4_XS", "Qwen3.8-27B-UD-Q4_K_XL"] {
            let ceiling = context_ceiling_for(id, vram, FitOptions::default());
            assert!(ceiling.is_some(), "{} should predict a context ceiling", id);
            assert!(ceiling.unwrap() > MIN_CONTEXT, "{} floored at MIN", id);
        }
    }

    #[test]
    fn recommended_context_grows_with_vram_and_clamps() {
        let gb = 1024 * 1024 * 1024u64;
        let id = "Qwen3.5-9B-IQ4_NL";

        // Too little to hold weights + overhead → floor.
        assert_eq!(
            recommended_context_for(id, 4 * gb, FitOptions::default()),
            MIN_CONTEXT
        );

        // More VRAM never recommends a smaller context.
        let c8 = recommended_context_for(id, 8 * gb, FitOptions::default());
        let c16 = recommended_context_for(id, 16 * gb, FitOptions::default());
        let c24 = recommended_context_for(id, 24 * gb, FitOptions::default());
        assert!(c8 <= c16 && c16 <= c24, "{c8} {c16} {c24}");

        // Results are real ladder rungs, never above the cap.
        for c in [c8, c16, c24] {
            assert!(CONTEXT_LADDER.contains(&c) || c == MIN_CONTEXT);
            assert!(c <= 262144);
        }

        // Unknown model → floor, not a panic.
        assert_eq!(
            recommended_context_for("nope", 24 * gb, FitOptions::default()),
            MIN_CONTEXT
        );
    }

    #[test]
    fn context_ceiling_distinguishes_cant_predict_from_doesnt_fit() {
        let gb = 1024 * 1024 * 1024u64;
        let id = "Qwen3.5-9B-UD-Q6_K_XL";

        // Unknown model → None ("can't predict" → UI leaves every size on).
        assert_eq!(
            context_ceiling_for("nope", 24 * gb, FitOptions::default()),
            None
        );

        // Known model, tight VRAM → Some(floor), NOT None. This is the case
        // that must ghost the big rungs rather than fail open.
        assert_eq!(
            context_ceiling_for(id, 4 * gb, FitOptions::default()),
            Some(MIN_CONTEXT)
        );

        // Known model, roomy VRAM → Some(rung) that's a real ladder entry and
        // at least as large as the tight-VRAM ceiling.
        let tight = context_ceiling_for(id, 12 * gb, FitOptions::default()).unwrap();
        let roomy = context_ceiling_for(id, 32 * gb, FitOptions::default()).unwrap();
        assert!(roomy >= tight, "{roomy} >= {tight}");
        assert!(CONTEXT_LADDER.contains(&roomy) || roomy == MIN_CONTEXT);

        // Ceiling and the recommendation stay in lockstep (one wraps the other).
        assert_eq!(
            recommended_context_for(id, 16 * gb, FitOptions::default()),
            context_ceiling_for(id, 16 * gb, FitOptions::default()).unwrap()
        );
    }

    /// Moving the vision projector to the CPU hands its whole footprint back
    /// to the KV cache, so the ceiling can only go up — never down.
    #[test]
    fn mmproj_on_cpu_never_lowers_the_ceiling() {
        let gb = 1024 * 1024 * 1024u64;
        let on_cpu = FitOptions {
            mmproj_on_cpu: true,
            ..Default::default()
        };
        for model in model_registry() {
            for vram in [8 * gb, 12 * gb, 16 * gb, 24 * gb] {
                let (Some(gpu), Some(cpu)) = (
                    context_ceiling_for(&model.id, vram, FitOptions::default()),
                    context_ceiling_for(&model.id, vram, on_cpu),
                ) else {
                    continue;
                };
                assert!(
                    cpu >= gpu,
                    "{} at {} GB: projector on CPU gave {cpu}, on GPU gave {gpu}",
                    model.id,
                    vram / gb
                );
            }
        }
    }

    /// A ModelInfo with the shape of a real lineup entry, for exercising the
    /// VRAM arithmetic against cases the registry doesn't hold yet.
    fn synthetic_model(mtp: MtpSource) -> ModelInfo {
        ModelInfo {
            id: "Synthetic-26B".to_string(),
            filename: "Synthetic-26B.gguf".to_string(),
            url: String::new(),
            sha256: String::new(),
            size_bytes: 13_597_177_568,
            description: String::new(),
            downloaded: false,
            mmproj_filename: None,
            mmproj_url: None,
            mmproj_size_bytes: Some(1_193_058_784),
            mtp,
            kv_bytes_per_token: KV_PER_TOKEN_35B_A3B,
            expert_bytes: None,
            cpu_weight_bytes: 0,
            ple: None,
            mtp_draft_max: None,
        }
    }

    /// The bug this enum exists to fix: `MTP_FIXED_BYTES` covers the draft
    /// *context*, so a drafter that ships as its own GGUF used to cost
    /// nothing in the fit — under-counting by the size of the whole file.
    #[test]
    fn sibling_drafter_weights_count_against_the_fit() {
        let draft_bytes = 461_766_816;
        let on = FitOptions::with_mtp(true);

        let bundled = fixed_vram_bytes(&synthetic_model(MtpSource::Bundled), on);
        let sibling = fixed_vram_bytes(
            &synthetic_model(MtpSource::Sibling {
                filename: "mtp.gguf".to_string(),
                url: String::new(),
                size_bytes: draft_bytes,
                sha256: String::new(),
                kv_bytes_per_token: 1088,
            }),
            on,
        );

        assert_eq!(
            sibling - bundled,
            draft_bytes,
            "a sibling drafter costs its own weights on top of the draft context"
        );

        // And a bundled head still costs only the draft context, so counting
        // the sibling didn't over-charge everything else.
        let off = fixed_vram_bytes(&synthetic_model(MtpSource::Bundled), FitOptions::default());
        assert_eq!(bundled - off, MTP_FIXED_BYTES);
    }

    /// The draft context holds the whole context in its own f16 KV cache, so
    /// MTP's cost grows with context instead of being a flat half gigabyte.
    #[test]
    fn mtp_draft_cache_grows_with_context() {
        let model = synthetic_model(MtpSource::Bundled);
        let on = FitOptions::with_mtp(true);
        let off = FitOptions::default();
        assert_eq!(
            on.kv_bytes_per_context_token(&model) - off.kv_bytes_per_context_token(&model),
            BUNDLED_HEAD_KV_PER_TOKEN
        );
        // 512 MiB at 128k, as llama-server reported for Bonsai's head.
        assert_eq!(131_072 * BUNDLED_HEAD_KV_PER_TOKEN, 512 * 1024 * 1024);
        // A model with no head pays nothing, whatever the preference says.
        let none = synthetic_model(MtpSource::None);
        assert_eq!(
            on.kv_bytes_per_context_token(&none),
            off.kv_bytes_per_context_token(&none)
        );
    }

    /// The projector costs its compute buffer as well as its weights, and
    /// neither when it's pinned to the CPU.
    #[test]
    fn projector_counts_its_compute_buffer() {
        let model = synthetic_model(MtpSource::None);
        let gpu = FitOptions::default();
        let cpu = FitOptions {
            mmproj_on_cpu: true,
            ..gpu
        };
        assert_eq!(
            fixed_vram_bytes(&model, gpu) - fixed_vram_bytes(&model, cpu),
            model.mmproj_size_bytes.unwrap() + MMPROJ_COMPUTE_BYTES
        );
    }

    /// The input embeddings stay in system RAM only when the output layer is
    /// a tensor of its own. Where the two are tied the GPU gets the tensor
    /// anyway, so a nonzero value there would over-promise context.
    #[test]
    fn only_untied_embeddings_stay_in_ram() {
        for m in model_registry() {
            assert!(m.cpu_weight_bytes < m.size_bytes / 4, "{}", m.id);
            let tied = m.id.starts_with("Qwen3.5-4B") || m.id.starts_with("gemma-4");
            assert_eq!(m.cpu_weight_bytes == 0, tied, "{}", m.id);
        }
    }

    /// What llama.cpp v1.2.0 took on a 16 GB RX 9070 XT (Vulkan, q8_0 KV,
    /// projector on the GPU), from its own buffer report or the driver's
    /// count. The fit may err high, which costs some context, but not low,
    /// which recommends a size that doesn't fit. Before the projector's
    /// compute, the draft cache and the RAM-resident embeddings were counted
    /// this was off by +1.1 GB on the 9B and -300 MiB on Gemma at 256k.
    #[test]
    fn fit_matches_measured_vram() {
        let mib = 1024 * 1024;
        let cases: &[(&str, u32, bool, u64)] = &[
            ("Qwen3.5-9B-IQ4_NL", 32_768, false, 6_435),
            ("Qwen3.5-9B-UD-Q6_K_XL", 32_768, false, 9_193),
            ("Qwen3.5-9B-UD-Q6_K_XL", 65_536, false, 9_749),
            ("Ternary-Bonsai-2.5-27B-Q2_0-mtp", 131_072, false, 12_611),
            ("Ternary-Bonsai-2.5-27B-Q2_0-mtp", 131_072, true, 13_398),
            ("gemma-4-12b-it-UD-Q6_K_XL", 131_072, false, 12_115),
            ("gemma-4-12b-it-UD-Q6_K_XL", 262_144, false, 13_315),
        ];
        let registry = model_registry();
        for &(id, context, mtp, measured_mib) in cases {
            let model = registry.iter().find(|m| m.id == id).unwrap();
            let opts = FitOptions::with_mtp(mtp);
            let predicted = (fixed_vram_bytes(model, opts) - VRAM_RESERVE_BYTES
                + context as u64 * opts.kv_bytes_per_context_token(model))
                / mib;
            let label = format!("{id} at {context}, MTP {mtp}: {predicted} vs {measured_mib}");
            assert!(predicted + 150 >= measured_mib, "under-counts: {label}");
            assert!(predicted <= measured_mib + 400, "over-counts: {label}");
        }
    }

    /// With MTP off nothing is loaded, so where the head lives is irrelevant.
    #[test]
    fn mtp_source_is_free_when_the_preference_is_off() {
        let off = FitOptions::default();
        let sibling = MtpSource::Sibling {
            filename: "mtp.gguf".to_string(),
            url: String::new(),
            size_bytes: 461_766_816,
            sha256: String::new(),
            kv_bytes_per_token: 1088,
        };
        assert_eq!(
            fixed_vram_bytes(&synthetic_model(sibling), off),
            fixed_vram_bytes(&synthetic_model(MtpSource::None), off)
        );
    }

    /// An imported model is a stranger's file: never claim it has a head.
    #[test]
    fn unknown_filenames_report_no_mtp_head() {
        assert_eq!(
            mtp_source_for("something-the-user-imported.gguf"),
            MtpSource::None
        );
        assert_eq!(
            mtp_source_for("Qwen3.8-27B-UD-IQ4_XS.gguf"),
            MtpSource::Bundled
        );
    }

    /// The 8 GB tier is the one that gains most: the 9B's 0.9 GB projector is
    /// worth a full rung of context there. Guards the wiring end to end —
    /// a flag that silently didn't reach `fixed` would leave these equal.
    #[test]
    fn mmproj_on_cpu_buys_context_on_the_default_tier() {
        let vram = 8188 * 1024 * 1024u64; // a "8 GB" card, reported short
        let id = "Qwen3.5-9B-IQ4_NL";
        let gpu = context_ceiling_for(id, vram, FitOptions::default()).unwrap();
        let cpu = context_ceiling_for(
            id,
            vram,
            FitOptions {
                mmproj_on_cpu: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(cpu > gpu, "expected a bigger ceiling, got {cpu} vs {gpu}");
    }

    /// Expert sizes are measured per file; a MoE entry without one can't be
    /// offered as an offload alternative, so catch the omission here.
    #[test]
    fn moe_entries_declare_their_expert_bytes() {
        for model in model_registry() {
            let moe = model.id.contains("-A3B");
            assert_eq!(model.expert_bytes.is_some(), moe, "{}", model.id);
            if let Some(experts) = model.expert_bytes {
                assert!(experts < model.size_bytes, "{}", model.id);
            }
        }
    }

    #[test]
    fn expert_offload_context_needs_a_moe_and_room_for_the_experts() {
        let gb = 1024 * 1024 * 1024u64;
        let moe = "Qwen3.6-35B-A3B-UD-IQ4_NL";
        let opts = FitOptions::default();
        // Dense: nothing to offload by expert.
        assert_eq!(
            expert_offload_context("Qwen3.8-27B-UD-IQ4_XS", 16 * gb, 24 * gb, opts),
            None
        );
        // 15.5 GB of experts don't fit in a 10 GB budget.
        assert_eq!(expert_offload_context(moe, 12 * gb, 10 * gb, opts), None);
        // An 8 GB card holds the 2.6 GB of non-expert weights, the projector
        // and a long KV cache: this model's KV is small (10 KB per token).
        let ctx = expert_offload_context(moe, 8 * gb, 24 * gb, opts).unwrap();
        assert!(ctx >= 65536, "got {ctx}");
        // A 4 GB card can't hold even the non-expert part with the projector.
        assert_eq!(expert_offload_context(moe, 4 * gb, 24 * gb, opts), None);
    }

    /// Qwen4 35B-A3B IQ2_S is the 16 GB card's pick with 32 GB of RAM: in
    /// VRAM alone it gets a smaller context, so the warning shows. Bigger
    /// cards, dense models and machines short of RAM get none.
    #[test]
    fn ram_offload_context_marks_a_moe_that_needs_system_ram() {
        let gb = 1024 * 1024 * 1024u64;
        let qwen4 = "Qwen4-35B-A3B-GSQ-RCO-IQ2_S";
        let opts = FitOptions::with_mtp(true);
        let ram32 = ram_offload_budget(32 * gb);
        let ctx = ram_offload_context(qwen4, 16 * gb, ram32, opts).unwrap();
        let alone = context_if_fits(qwen4, 16 * gb, opts).unwrap_or(0);
        assert!(ctx > alone, "{ctx} vs {alone}");
        assert_eq!(ram_offload_context(qwen4, 32 * gb, ram32, opts), None);
        assert_eq!(
            ram_offload_context(qwen4, 16 * gb, ram_offload_budget(16 * gb), opts),
            None
        );
        assert_eq!(
            ram_offload_context("Ternary-Bonsai-2.5-27B-Q2_0-mtp", 16 * gb, ram32, opts),
            None
        );
    }

    /// Every stream holds the full context, so two streams need twice the
    /// KV cache: the ceiling can only drop, by at most one rung per doubling.
    #[test]
    fn parallel_streams_share_the_kv_budget() {
        let gb = 1024 * 1024 * 1024u64;
        let id = "Qwen3.5-9B-UD-Q6_K_XL";
        let one = context_ceiling_for(id, 12 * gb, FitOptions::default()).unwrap();
        let two = context_ceiling_for(
            id,
            12 * gb,
            FitOptions {
                parallel: 2,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(two < one, "expected {two} < {one}");
        assert!(two >= one / 2 || two == MIN_CONTEXT, "{two} vs {one}");
    }

    #[test]
    fn ram_offload_budget_keeps_the_reserve_and_cache() {
        let gib = 1024 * 1024 * 1024u64;
        // 6 GiB reserve + 2 GiB prompt cache come off the top.
        assert_eq!(ram_offload_budget(32 * gib), 24 * gib);
        assert_eq!(ram_offload_budget(8 * gib), 0);
        assert_eq!(ram_offload_budget(4 * gib), 0);
    }

    /// Letting models use system RAM can only add room.
    #[test]
    fn ram_offload_never_lowers_the_ceiling() {
        let gb = 1024 * 1024 * 1024u64;
        let offload = FitOptions {
            ram_budget_bytes: 24 * gb,
            ..Default::default()
        };
        for model in model_registry() {
            for vram in [8 * gb, 12 * gb, 16 * gb, 24 * gb] {
                let (Some(vram_only), Some(with_ram)) = (
                    context_ceiling_for(&model.id, vram, FitOptions::default()),
                    context_ceiling_for(&model.id, vram, offload),
                ) else {
                    continue;
                };
                assert!(with_ram >= vram_only, "{} at {vram}", model.id);
            }
        }
    }

    /// The case offload exists for: the 18 GB MoE on a 12 GB card. VRAM alone
    /// can't hold the weights, so it floors; with 24 GB of RAM to spill into
    /// it reaches the 256K architectural limit.
    #[test]
    fn ram_offload_opens_the_moe_on_a_12gb_card() {
        let gb = 1024 * 1024 * 1024u64;
        let id = "Qwen3.6-35B-A3B-UD-IQ4_NL";
        assert_eq!(
            context_ceiling_for(id, 12 * gb, FitOptions::default()),
            Some(MIN_CONTEXT)
        );
        let offload = FitOptions {
            ram_budget_bytes: 24 * gb,
            ..Default::default()
        };
        assert_eq!(context_ceiling_for(id, 12 * gb, offload), Some(262144));
    }

    #[test]
    fn model_registry_urls_are_valid() {
        for model in model_registry() {
            assert!(
                model.url.starts_with("https://huggingface.co/"),
                "Invalid URL for {}: {}",
                model.id,
                model.url
            );
            assert!(
                model.url.ends_with(".gguf"),
                "URL should end with .gguf for {}",
                model.id
            );
        }
    }

    /// Every catalog URL names a Hugging Face commit, not `main`. A repo
    /// can re-upload a file under the same name, and then `main` serves
    /// bytes that fail the hash a shipped release declares (#1649). A
    /// pinned revision keeps that hash valid for good.
    #[test]
    fn catalog_urls_pin_a_revision() {
        let mut urls = Vec::new();
        for model in model_registry() {
            urls.push(model.url.clone());
            urls.extend(model.mmproj_url.clone());
            if let MtpSource::Sibling { url, .. } = &model.mtp {
                urls.push(url.clone());
            }
        }
        for url in urls {
            let rev = url
                .split("/resolve/")
                .nth(1)
                .and_then(|rest| rest.split('/').next())
                .unwrap_or_default();
            assert!(
                rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()),
                "{url} must name a commit sha after resolve/, not {rev:?}"
            );
        }
    }

    /// Every projector URL the catalog hands out has a hash: the lookup is
    /// keyed by URL, so an entry with its own literal URL would download
    /// unverified.
    #[test]
    fn every_mmproj_url_has_a_sha256() {
        for model in model_registry() {
            if let Some(url) = &model.mmproj_url {
                assert!(
                    mmproj_sha256_for_url(url).is_some(),
                    "{}: no sha256 for {url}",
                    model.id
                );
            }
        }
    }

    #[test]
    fn model_registry_sizes_reasonable() {
        for model in model_registry() {
            assert!(
                model.size_bytes > 1_000_000_000,
                "Model {} size too small: {}",
                model.id,
                model.size_bytes
            );
            assert!(
                model.size_bytes < 40_000_000_000,
                "Model {} size too large: {}",
                model.id,
                model.size_bytes
            );
        }
    }

    #[tokio::test]
    async fn validate_gguf_rejects_invalid_file() {
        let dir = temp_dir("gguf");

        let bad_file = dir.join("bad.gguf");
        fs::write(&bad_file, b"not a gguf file").await.unwrap();

        let result = validate_gguf(&bad_file).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("wrong magic bytes"));
    }

    #[tokio::test]
    async fn validate_gguf_accepts_valid_magic() {
        let dir = temp_dir("gguf_valid");

        let good_file = dir.join("good.gguf");
        let mut data = GGUF_MAGIC.to_vec();
        data.extend_from_slice(&[0u8; 100]); // pad with zeros
        fs::write(&good_file, &data).await.unwrap();

        let result = validate_gguf(&good_file).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn validate_gguf_rejects_too_small() {
        let dir = temp_dir("gguf_small");

        let small_file = dir.join("tiny.gguf");
        fs::write(&small_file, b"GG").await.unwrap();

        let result = validate_gguf(&small_file).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("too small"));
    }

    #[tokio::test]
    async fn compute_sha256_works() {
        let dir = temp_dir("sha256");

        let file = dir.join("test.bin");
        fs::write(&file, b"hello world").await.unwrap();

        let hash = compute_sha256(&file, None, None, "", None, "")
            .await
            .unwrap();
        assert_eq!(
            hash,
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
    }

    #[test]
    fn one_download_at_a_time_and_the_slot_frees_itself() {
        let slot = Arc::new(std::sync::Mutex::new(None));
        let held = take_slot(&slot, "image:ming").unwrap();
        assert_eq!(
            take_slot(&slot, "image:ming").err().unwrap(),
            "This model is already downloading."
        );
        assert!(take_slot(&slot, "llm:qwen")
            .err()
            .unwrap()
            .contains("Another download is running (image:ming)"));
        drop(held);
        assert!(
            take_slot(&slot, "llm:qwen").is_ok(),
            "freed when the first ended"
        );
    }

    #[tokio::test]
    async fn delete_model_cleans_unreferenced_mmproj_and_sibling_mtp_only() {
        let dir = temp_dir("delete_model_companions");
        let mgr = ModelManager {
            models_dir: dir.clone(),
            cancel_flag: watch::Sender::new(false),
            bus: EventBus::default(),
            active: Arc::new(std::sync::Mutex::new(None)),
        };

        // Gemma 4 12B has an exclusive mmproj and a sibling MTP drafter.
        let gemma = model_registry()
            .into_iter()
            .find(|m| m.id == "gemma-4-12b-it-UD-Q6_K_XL")
            .unwrap();
        let gemma_mmproj = gemma.mmproj_filename.clone().unwrap();
        let gemma_draft = match &gemma.mtp {
            MtpSource::Sibling { filename, .. } => filename.clone(),
            _ => panic!("expected Gemma 4 sibling MTP"),
        };
        fs::write(dir.join(&gemma.filename), b"m").await.unwrap();
        fs::write(dir.join(&gemma_mmproj), b"p").await.unwrap();
        fs::write(dir.join(&gemma_draft), b"d").await.unwrap();

        mgr.delete_model(&gemma.filename).await.unwrap();
        assert!(!dir.join(&gemma.filename).exists());
        assert!(!dir.join(&gemma_mmproj).exists());
        assert!(!dir.join(&gemma_draft).exists());

        // Two Qwen 3.5 9B quants share one mmproj: deleting the first keeps it,
        // deleting the second removes it.
        let q1 = model_registry()
            .into_iter()
            .find(|m| m.id == "Qwen3.5-9B-IQ4_NL")
            .unwrap();
        let q2 = model_registry()
            .into_iter()
            .find(|m| m.id == "Qwen3.5-9B-UD-Q6_K_XL")
            .unwrap();
        let shared_mmproj = q1.mmproj_filename.clone().unwrap();
        assert_eq!(q2.mmproj_filename.as_deref(), Some(shared_mmproj.as_str()));

        fs::write(dir.join(&q1.filename), b"1").await.unwrap();
        fs::write(dir.join(&q2.filename), b"2").await.unwrap();
        fs::write(dir.join(&shared_mmproj), b"p").await.unwrap();

        mgr.delete_model(&q1.filename).await.unwrap();
        assert!(!dir.join(&q1.filename).exists());
        assert!(dir.join(&shared_mmproj).exists());

        mgr.delete_model(&q2.filename).await.unwrap();
        assert!(!dir.join(&q2.filename).exists());
        assert!(!dir.join(&shared_mmproj).exists());
    }

    #[test]
    fn kv_cache_quant_scales_context_ceiling() {
        let model = model_registry()
            .into_iter()
            .find(|m| m.id == "Qwen3.8-27B-UD-IQ4_XS")
            .unwrap();
        // On a 24 GB card with a dense 27B model, q4_0 KV cache roughly doubles
        // KV headroom vs q8_0 and f16 halves it, shifting the context ceiling
        // across ladder rungs.
        let vram_bytes = 24_576_u64 * 1024 * 1024;
        let ceil_f16 = context_ceiling_for_model(
            &model,
            vram_bytes,
            FitOptions {
                kv_quant: KvCacheQuant::F16,
                ..Default::default()
            },
        );
        let ceil_q8 = context_ceiling_for_model(
            &model,
            vram_bytes,
            FitOptions {
                kv_quant: KvCacheQuant::Q8_0,
                ..Default::default()
            },
        );
        let ceil_q4 = context_ceiling_for_model(
            &model,
            vram_bytes,
            FitOptions {
                kv_quant: KvCacheQuant::Q4_0,
                ..Default::default()
            },
        );
        assert!(
            ceil_q4 >= ceil_q8 && ceil_q8 >= ceil_f16,
            "expected q4 ({ceil_q4:?}) >= q8 ({ceil_q8:?}) >= f16 ({ceil_f16:?})"
        );
        assert!(
            ceil_q4 > ceil_f16,
            "q4_0 should unlock strictly larger context than f16 on 24 GB ({ceil_q4:?} vs {ceil_f16:?})"
        );
    }

    const MODEL: &[u8] = b"GGUF-the-users-own-weights";

    #[tokio::test]
    async fn importing_a_file_already_in_the_models_folder_keeps_it() {
        let models = tempfile::tempdir().unwrap();
        let mgr = ModelManager::new(models.path().into(), EventBus::default());
        let own = models.path().join("own.gguf");
        std::fs::write(&own, MODEL).unwrap();

        let info = mgr.import_model(own.to_str().unwrap()).await.unwrap();
        assert_eq!(info.size_bytes, MODEL.len() as u64);
        assert_eq!(std::fs::read(&own).unwrap(), MODEL);

        // The same file, by another spelling of its path.
        let roundabout = models.path().join(".").join("own.gguf");
        mgr.import_model(roundabout.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&own).unwrap(), MODEL);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn importing_what_a_link_in_the_models_folder_points_at_keeps_it() {
        let (models, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mgr = ModelManager::new(models.path().into(), EventBus::default());
        for name in ["symlink.gguf", "hardlink.gguf"] {
            let source = other.path().join(name);
            std::fs::write(&source, MODEL).unwrap();
            let link = models.path().join(name);
            if name == "symlink.gguf" {
                std::os::unix::fs::symlink(&source, &link).unwrap();
            } else {
                std::fs::hard_link(&source, &link).unwrap();
            }

            mgr.import_model(source.to_str().unwrap()).await.unwrap();
            assert_eq!(std::fs::read(&source).unwrap(), MODEL, "{name}: source");
            assert_eq!(std::fs::read(&link).unwrap(), MODEL, "{name}: model");

            // The other way round: the link itself is picked.
            mgr.import_model(link.to_str().unwrap()).await.unwrap();
            assert_eq!(std::fs::read(&link).unwrap(), MODEL, "{name}: picked link");
        }
    }

    #[tokio::test]
    async fn importing_replaces_a_model_of_the_same_name_and_leaves_no_copy_behind() {
        let (models, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mgr = ModelManager::new(models.path().into(), EventBus::default());
        let source = other.path().join("m.gguf");
        std::fs::write(&source, MODEL).unwrap();
        std::fs::write(models.path().join("m.gguf"), b"GGUF-older").unwrap();
        // What an import cut short left.
        std::fs::write(models.path().join("m.gguf.importing"), b"GG").unwrap();

        mgr.import_model(source.to_str().unwrap()).await.unwrap();
        let names: Vec<_> = std::fs::read_dir(models.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["m.gguf"]);
        assert_eq!(std::fs::read(models.path().join("m.gguf")).unwrap(), MODEL);
        assert_eq!(std::fs::read(&source).unwrap(), MODEL);
    }

    fn served_file() -> Vec<u8> {
        "GGUF".repeat(25_000).into_bytes()
    }

    async fn serve(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/m.gguf", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    /// A file server that honours `Range`: 206, or 416 past the end, which
    /// names the full size when `states_size`.
    async fn serve_ranges(states_size: bool) -> String {
        use axum::http::{header, HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        serve(axum::Router::new().route(
            "/m.gguf",
            axum::routing::get(move |headers: HeaderMap| async move {
                let all = served_file();
                let from: Option<usize> = headers
                    .get(header::RANGE)
                    .and_then(|v| v.to_str().ok()?.strip_prefix("bytes=")?.strip_suffix('-'))
                    .and_then(|v| v.parse().ok());
                match from {
                    None => all.into_response(),
                    Some(n) if n < all.len() => {
                        (StatusCode::PARTIAL_CONTENT, all[n..].to_vec()).into_response()
                    }
                    Some(_) => {
                        let mut r =
                            (StatusCode::RANGE_NOT_SATISFIABLE, "past the end").into_response();
                        if states_size {
                            let range = format!("bytes */{}", all.len());
                            r.headers_mut()
                                .insert(header::CONTENT_RANGE, range.parse().unwrap());
                        }
                        r
                    }
                }
            }),
        ))
        .await
    }

    /// Download [`served_file`] over a `.partial` that already holds
    /// `partial`; what ends up at the final path.
    async fn download_over(partial: &[u8], states_size: bool, expected: u64) -> Vec<u8> {
        use sha2::Digest;
        let url = serve_ranges(states_size).await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("m.gguf.partial"), partial).unwrap();
        let sha: String = sha2::Sha256::digest(served_file())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let path = ModelManager::new(dir.path().into(), EventBus::default())
            .download_into(
                &reqwest::Client::new(),
                None,
                &url,
                dir.path(),
                "m.gguf",
                expected,
                &sha,
                "Downloading",
                "Verifying",
            )
            .await
            .unwrap();
        assert!(!dir.path().join("m.gguf.partial").exists());
        std::fs::read(path).unwrap()
    }

    #[tokio::test]
    async fn a_download_goes_on_from_whatever_partial_file_is_there() {
        let all = served_file();
        let size = all.len() as u64;
        // Half of it: resumed.
        assert_eq!(download_over(&all[..50_000], true, size).await, all);
        // All of it: the app closed while the file was being checked.
        assert_eq!(download_over(&all, true, size).await, all);
        assert_eq!(download_over(&all, false, size).await, all);
        // The catalogue's size is off, but the server's isn't.
        assert_eq!(download_over(&all, true, size + 7).await, all);
        // More than all of it: something else, so it starts again.
        let mut longer = all.clone();
        longer.extend_from_slice(b"more");
        assert_eq!(download_over(&longer, true, size).await, all);
        assert_eq!(download_over(&longer, false, size).await, all);
    }

    #[tokio::test]
    async fn cancel_ends_a_download_the_server_has_stopped_sending() {
        use axum::body::{Body, Bytes};
        let url = serve(axum::Router::new().route(
            "/m.gguf",
            axum::routing::get(|| async {
                let first =
                    futures_util::stream::iter([Ok::<_, std::io::Error>(Bytes::from("GGUF"))]);
                Body::from_stream(first.chain(futures_util::stream::pending()))
            }),
        ))
        .await;
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join("m.gguf.partial");
        let mgr = Arc::new(ModelManager::new(dir.path().into(), EventBus::default()));
        let job = tokio::spawn({
            let (mgr, dir) = (mgr.clone(), dir.path().to_path_buf());
            async move {
                let _slot = mgr.begin_download("llm:x").unwrap();
                mgr.download_into(
                    &reqwest::Client::new(),
                    None,
                    &url,
                    &dir,
                    "m.gguf",
                    1000,
                    "00",
                    "Downloading",
                    "Verifying",
                )
                .await
            }
        });
        while std::fs::metadata(&partial).map_or(0, |m| m.len()) < 4 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        mgr.cancel_download().await;
        let ended = tokio::time::timeout(Duration::from_secs(10), job)
            .await
            .expect("cancel ends the download")
            .unwrap();
        assert_eq!(ended.unwrap_err(), "Download cancelled");
        assert_eq!(mgr.active_download(), None);
        assert!(partial.exists(), "kept, to go on from");
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_server_is_given_up_on() {
        let (_cancel, mut rx) = watch::channel(false);
        let stalled = next_or_cancel(std::future::pending::<()>(), &mut rx).await;
        assert!(stalled.unwrap_err().contains("stalled"));
        let slow = tokio::time::sleep(STALL_TIMEOUT - Duration::from_secs(1));
        assert_eq!(next_or_cancel(slow, &mut rx).await, Ok(()));
    }
}
