//! Backend provider descriptor resolution.
//!
//! Rust port of `src/lib/inference/descriptor.ts` — produces one self-contained
//! [`BackendDescriptor`] describing the target URL, API key, capability tier,
//! sampling family, reasoning/effort controls, and parallel slot budget.

use serde::{Deserialize, Serialize};

use crate::secrets::SecretStore;

use super::sampling::{resolve_effort, RemoteSamplingCaps, SamplingFamily};

pub const DEFAULT_LOCAL_LLAMA_URL: &str = "http://127.0.0.1:8765";

/// The key the bundled llama-server demands on every request but `/health`,
/// made fresh for each run of the app. Services start llama-server with it
/// (`server::api_key`), and every turn core runs against the Local backend
/// sends it: one key, kept here, so the two can't drift apart.
pub fn local_llama_api_key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| crate::hash_util::random_hex(32).expect("the OS random source failed"))
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    Local,
    Remote,
    Openrouter,
    /// The Anthropic Messages API (`api.anthropic.com`), spoken through
    /// [`Wire::Anthropic`](super::client::Wire::Anthropic).
    Anthropic,
}

impl BackendKind {
    /// The protocol requests to this backend speak.
    pub fn wire(self) -> super::client::Wire {
        match self {
            BackendKind::Anthropic => super::client::Wire::Anthropic,
            _ => super::client::Wire::OpenAi,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub enum ModelCapabilityTier {
    #[serde(rename = "small-lean")]
    SmallLean,
    #[default]
    #[serde(rename = "medium")]
    Medium,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ReasoningMode {
    None,
    TemplateKwarg { kwarg: String },
    OpenrouterEffort { effort: String, mandatory: bool },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct EffortCaps {
    pub transport: String,
    pub kwarg: Option<String>,
    pub levels: Vec<String>,
    pub model_default: Option<String>,
    pub mandatory: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub struct RemoteReasoningCaps {
    pub supported: bool,
    #[serde(default)]
    pub toggle: Option<String>,
    #[serde(default)]
    pub kwarg: Option<String>,
    #[serde(default)]
    pub effort_levels: Vec<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
    /// The model refuses to stop reasoning (OpenRouter's `mandatory`).
    #[serde(default)]
    pub mandatory: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct DiscoveredCaps {
    #[serde(default)]
    pub reasoning: Option<RemoteReasoningCaps>,
    #[serde(default)]
    pub sampling: Option<RemoteSamplingCaps>,
    #[serde(default)]
    pub parallel: Option<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct BackendOverride {
    pub base_url: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub api_key: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub api_key_id: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub model_id: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub context_size: Option<u32>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub vision_supported: Option<bool>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub discovered: Option<DiscoveredCaps>,
}

/// A model's own reasoning choice, saved with it in Settings (a saved
/// server's model, or a local model by file name). A `None` takes Settings →
/// Inference → Model defaults; a turn's own choice outranks both.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelReasoning {
    #[ts(optional = nullable)]
    pub thinking: Option<bool>,
    #[ts(optional = nullable)]
    pub effort: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct BackendDescriptor {
    pub kind: BackendKind,
    pub capability_tier: ModelCapabilityTier,
    pub base_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub api_key_error: Option<String>,
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub calibration_key: Option<String>,
    pub context_size: u32,
    pub vision: bool,
    pub qwen_tuning: bool,
    pub sampling_family: Option<SamplingFamily>,
    pub discovered_sampling: Option<RemoteSamplingCaps>,
    pub reasoning_mode: ReasoningMode,
    pub reasoning_supported: bool,
    pub reasoning_effort: Option<EffortCaps>,
    pub allow_parallel: bool,
    pub parallel_slots: Option<u32>,
    pub lane_model: Option<String>,
    /// The resolved model's own reasoning choice; see [`ModelReasoning`].
    #[serde(default)]
    pub model_reasoning: ModelReasoning,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterReasoningInfo {
    pub supported_efforts: Vec<String>,
    pub default_effort: String,
    pub mandatory: bool,
}

/// Snapshot of settings/runtime inputs needed to resolve a [`BackendDescriptor`].
///
/// `Default` matches the serde defaults: vision on, a 32K context, one local
/// slot. A derived one gave `vision: false` and a context of 0, so a turn
/// resolved from an override and `..Default::default()` dropped every picture
/// a tool returned while the tool's result said one was attached (#1555).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveDescriptorInput {
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub remote_base_url: String,
    #[serde(default)]
    pub remote_model_id: String,
    #[serde(default)]
    pub remote_backend_kind: String,
    #[serde(default)]
    pub remote_api_key: Option<String>,
    #[serde(default)]
    pub remote_api_key_id: Option<String>,
    #[serde(default)]
    pub remote_reasoning: Option<RemoteReasoningCaps>,
    #[serde(default)]
    pub remote_sampling: Option<RemoteSamplingCaps>,
    #[serde(default)]
    pub remote_parallel: Option<u32>,
    #[serde(default)]
    pub allow_parallel_inference: bool,
    #[serde(default)]
    pub local_base_url: Option<String>,
    #[serde(default)]
    pub local_api_key: Option<String>,
    #[serde(default)]
    pub active_local_model_filename: String,
    #[serde(default = "default_context_size")]
    pub context_size: u32,
    #[serde(default = "default_true")]
    pub vision: bool,
    #[serde(default = "default_one")]
    pub local_parallel_slots: u32,
    #[serde(default)]
    pub lean_mode: bool,
    #[serde(default)]
    pub desired_reasoning_effort: Option<String>,
    #[serde(default)]
    pub openrouter_reasoning: Option<OpenRouterReasoningInfo>,
    #[serde(default)]
    pub r#override: Option<BackendOverride>,
    /// The resolved model's own reasoning choice, carried onto the descriptor.
    /// `desired_reasoning_effort` should already prefer its effort.
    #[serde(default)]
    pub model_reasoning: ModelReasoning,
}

impl Default for ResolveDescriptorInput {
    fn default() -> Self {
        Self {
            mode: String::new(),
            remote_base_url: String::new(),
            remote_model_id: String::new(),
            remote_backend_kind: String::new(),
            remote_api_key: None,
            remote_api_key_id: None,
            remote_reasoning: None,
            remote_sampling: None,
            remote_parallel: None,
            allow_parallel_inference: false,
            local_base_url: None,
            local_api_key: None,
            active_local_model_filename: String::new(),
            context_size: default_context_size(),
            vision: default_true(),
            local_parallel_slots: default_one(),
            lean_mode: false,
            desired_reasoning_effort: None,
            openrouter_reasoning: None,
            r#override: None,
            model_reasoning: ModelReasoning::default(),
        }
    }
}

fn default_context_size() -> u32 {
    32_768
}
fn default_true() -> bool {
    true
}
fn default_one() -> u32 {
    1
}

#[derive(Clone, Debug)]
struct ModelTraits {
    family: SamplingFamily,
    qwen: bool,
    effort: Option<EffortCaps>,
    /// Ships no vision projector, so the local server takes no images.
    text_only: bool,
}

fn qwen38_effort() -> EffortCaps {
    EffortCaps {
        transport: "template-kwarg".into(),
        kwarg: Some("reasoning_effort".into()),
        levels: vec!["low".into(), "medium".into(), "xhigh".into()],
        model_default: Some("xhigh".into()),
        mandatory: false,
    }
}

/// Qwen4's levels, less `off`: that is thinking off, which goes as
/// `enable_thinking: false`, and the template rejects the two together.
fn qwen4_effort() -> EffortCaps {
    EffortCaps {
        transport: "template-kwarg".into(),
        kwarg: Some("reasoning_effort".into()),
        levels: vec!["low".into(), "high".into(), "xhigh".into()],
        model_default: Some("high".into()),
        mandatory: false,
    }
}

/// Spark-X2.6's template takes `high` (its default) and `low`; no thinking
/// is `enable_thinking: false`.
fn spark_effort() -> EffortCaps {
    EffortCaps {
        transport: "template-kwarg".into(),
        kwarg: Some("reasoning_effort".into()),
        levels: vec!["low".into(), "high".into()],
        model_default: Some("high".into()),
        mandatory: false,
    }
}

fn normalize_id(id: &str) -> String {
    id.to_ascii_lowercase()
        .chars()
        .filter(|c| !matches!(c, '.' | '-' | '_' | ' '))
        .collect()
}

fn model_traits_from_id(id: &str) -> Option<ModelTraits> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let norm = normalize_id(trimmed);
    type Effort = Option<fn() -> EffortCaps>;
    const Q38: Effort = Some(qwen38_effort);
    let table: &[(&str, SamplingFamily, bool, Effort)] = &[
        ("qwen4", SamplingFamily::Qwen4, true, Some(qwen4_effort)),
        ("qwen3827b", SamplingFamily::QwenDense27b, true, Q38),
        // Ternary Bonsai 2.5 27B: Qwen 3.8 27B quantized, with no "qwen" in
        // its name. Same template and published sampling.
        ("bonsai25", SamplingFamily::QwenDense27b, true, Q38),
        ("qwen3627b", SamplingFamily::QwenDense27b, true, None),
        ("qwen38", SamplingFamily::Qwen35, true, Q38),
        ("qwen36", SamplingFamily::Qwen35, true, None),
        ("qwen35", SamplingFamily::Qwen35, true, None),
        ("gemma4", SamplingFamily::Gemma4, false, None),
        ("sparkx26", SamplingFamily::Spark, false, Some(spark_effort)),
    ];
    for &(pat, family, qwen, effort) in table {
        if norm.contains(pat) {
            return Some(ModelTraits {
                family,
                qwen,
                effort: effort.map(|f| f()),
                text_only: family == SamplingFamily::Spark,
            });
        }
    }
    None
}

/// True when `base_url` points at OpenRouter (`openrouter.ai`).
pub fn is_openrouter_url(base_url: &str) -> bool {
    let lower = base_url.trim().to_ascii_lowercase();
    lower.contains("://openrouter.ai") || lower.contains(".openrouter.ai")
}

/// True when `base_url` points at the Anthropic API (`api.anthropic.com`).
pub fn is_anthropic_url(base_url: &str) -> bool {
    let lower = base_url.trim().to_ascii_lowercase();
    let host = lower
        .split_once("://")
        .map_or(lower.as_str(), |(_, rest)| rest)
        .split(['/', ':'])
        .next()
        .unwrap_or("");
    host == "api.anthropic.com"
}

/// Effort for an Anthropic model, from what the probe saved: the levels its
/// model card lists, sent as `reasoning.effort` (the adapter turns that into
/// `output_config.effort`). `mandatory` is false so that thinking off sends
/// `none`, which the adapter makes the lowest level: current Claude models
/// can't stop thinking.
fn anthropic_reasoning(
    caps: Option<&RemoteReasoningCaps>,
    desired: Option<&str>,
) -> (ReasoningMode, bool, Option<EffortCaps>) {
    let Some(c) = caps.filter(|c| c.supported && !c.effort_levels.is_empty()) else {
        return (ReasoningMode::None, false, None);
    };
    let effort_caps = EffortCaps {
        transport: "openrouter".into(),
        kwarg: None,
        levels: c.effort_levels.clone(),
        model_default: c.default_effort.clone(),
        mandatory: false,
    };
    let effort = resolve_effort(Some(&effort_caps), desired)
        .or_else(|| c.default_effort.clone())
        .unwrap_or_else(|| "high".into());
    (
        ReasoningMode::OpenrouterEffort {
            effort,
            mandatory: false,
        },
        true,
        Some(effort_caps),
    )
}

/// Parse a parameter count in billions from a model filename or ID (e.g. `9B`, `35B-A3B`, `4.5b`).
pub fn parse_params_b(id: &str) -> Option<f64> {
    let bytes = id.as_bytes();
    for i in 0..bytes.len() {
        if !bytes[i].is_ascii_digit() {
            continue;
        }
        if i > 0 && (bytes[i - 1].is_ascii_alphanumeric()) {
            continue;
        }
        let mut end = i;
        let mut seen_dot = false;
        while end < bytes.len() {
            if bytes[end].is_ascii_digit() {
                end += 1;
            } else if bytes[end] == b'.' && !seen_dot {
                seen_dot = true;
                end += 1;
            } else {
                break;
            }
        }
        if end < bytes.len() && bytes[end].eq_ignore_ascii_case(&b'b') {
            let after = end + 1;
            if after == bytes.len() || !bytes[after].is_ascii_alphabetic() {
                if let Ok(val) = id[i..end].parse::<f64>() {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn resolve_capability_tier(
    lean_mode: bool,
    kind: BackendKind,
    model_identity: &str,
) -> ModelCapabilityTier {
    if lean_mode {
        return ModelCapabilityTier::SmallLean;
    }
    let id = model_identity.trim();
    if id.is_empty() {
        return if kind == BackendKind::Local {
            ModelCapabilityTier::SmallLean
        } else {
            ModelCapabilityTier::Medium
        };
    }
    if let Some(b) = parse_params_b(id) {
        if b <= 9.0 {
            return ModelCapabilityTier::SmallLean;
        }
    }
    ModelCapabilityTier::Medium
}

fn normalize_base_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

/// The secret store's name for a key saved in Settings → API keys, less its id.
pub const API_KEY_SECRET_PREFIX: &str = "apikey:";

fn resolve_api_key(
    key_id: Option<&str>,
    inline_key: Option<&str>,
    secrets: Option<&dyn SecretStore>,
) -> (Option<String>, Option<String>) {
    if let (Some(id), Some(store)) = (key_id.filter(|s| !s.trim().is_empty()), secrets) {
        // Settings → API keys keeps each key under `apikey:<id>`
        // (`src/lib/stores/apiKeySecrets.ts`).
        let store_key = if id.contains(':') {
            id.to_string()
        } else {
            format!("{API_KEY_SECRET_PREFIX}{id}")
        };
        match store.get_secret(&store_key) {
            Ok(Some(v)) if !v.trim().is_empty() => return (Some(v.trim().to_string()), None),
            Ok(_) => {
                if let Some(inline) = inline_key.map(str::trim).filter(|s| !s.is_empty()) {
                    return (Some(inline.to_string()), None);
                }
                return (
                    None,
                    Some(format!(
                        "The API key \"{id}\" is missing from the secret store. Enter it again in Settings → API keys."
                    )),
                );
            }
            Err(_) => {
                if let Some(inline) = inline_key.map(str::trim).filter(|s| !s.is_empty()) {
                    return (Some(inline.to_string()), None);
                }
                return (
                    None,
                    Some(format!(
                        "Haruspex could not read the API key \"{id}\" from the secret store. Enter it again in Settings → API keys."
                    )),
                );
            }
        }
    }
    let key = inline_key
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (key, None)
}

fn effort_from_caps(
    caps: Option<&RemoteReasoningCaps>,
    traits: Option<&ModelTraits>,
) -> Option<EffortCaps> {
    if let Some(c) = caps {
        if c.supported && !c.effort_levels.is_empty() {
            // llama-toolchest sends `kwarg: ""` with this toggle: an empty
            // name is none, or the level goes to `chat_template_kwargs[""]`.
            let kwarg = if c.toggle.as_deref() == Some("reasoning_effort") {
                c.kwarg
                    .as_deref()
                    .map(str::trim)
                    .filter(|k| !k.is_empty())
                    .unwrap_or("reasoning_effort")
                    .to_string()
            } else {
                "reasoning_effort".to_string()
            };
            return Some(EffortCaps {
                transport: "template-kwarg".into(),
                kwarg: Some(kwarg),
                levels: c.effort_levels.clone(),
                model_default: c.default_effort.clone(),
                mandatory: false,
            });
        }
    }
    traits.and_then(|t| t.effort.clone())
}

/// Resolve a self-contained [`BackendDescriptor`] from settings and optional override.
pub fn resolve_backend_descriptor(
    input: &ResolveDescriptorInput,
    secrets: Option<&dyn SecretStore>,
) -> BackendDescriptor {
    let mut d = if let Some(ov) = input
        .r#override
        .as_ref()
        .filter(|o| !o.base_url.trim().is_empty())
    {
        resolve_override_descriptor(input, ov, secrets)
    } else {
        let remote_base = if input.mode == "remote" {
            normalize_base_url(&input.remote_base_url)
        } else {
            String::new()
        };
        if remote_base.is_empty() {
            resolve_local_descriptor(input)
        } else {
            resolve_remote_descriptor(input, &remote_base, secrets)
        }
    };
    d.model_reasoning = input.model_reasoning.clone();
    d
}

/// OpenRouter's reasoning info from the caps saved with a model, when they
/// list levels (`openRouterModelCaps` saves them from the catalog).
fn openrouter_info(caps: Option<&RemoteReasoningCaps>) -> Option<OpenRouterReasoningInfo> {
    let caps = caps.filter(|c| c.supported && !c.effort_levels.is_empty())?;
    Some(OpenRouterReasoningInfo {
        supported_efforts: caps.effort_levels.clone(),
        default_effort: caps
            .default_effort
            .clone()
            .unwrap_or_else(|| caps.effort_levels[0].clone()),
        mandatory: caps.mandatory,
    })
}

/// An OpenRouter model's mode, support and effort caps, at `desired` when it
/// lists it, else at its own default.
fn openrouter_reasoning(
    info: &OpenRouterReasoningInfo,
    desired: Option<&str>,
) -> (ReasoningMode, bool, Option<EffortCaps>) {
    let caps = EffortCaps {
        transport: "openrouter".into(),
        kwarg: None,
        levels: info.supported_efforts.clone(),
        model_default: Some(info.default_effort.clone()),
        mandatory: info.mandatory,
    };
    let effort =
        resolve_effort(Some(&caps), desired).unwrap_or_else(|| info.default_effort.clone());
    let mode = ReasoningMode::OpenrouterEffort {
        effort,
        mandatory: info.mandatory,
    };
    (mode, true, Some(caps))
}

fn resolve_local_descriptor(input: &ResolveDescriptorInput) -> BackendDescriptor {
    let active_file = input.active_local_model_filename.trim();
    let traits = model_traits_from_id(active_file);
    let is_bootstrap = active_file.is_empty();
    let family = traits
        .as_ref()
        .map(|t| t.family)
        .or_else(|| is_bootstrap.then_some(SamplingFamily::Qwen35));
    let qwen_tuning = traits.as_ref().map(|t| t.qwen).unwrap_or(is_bootstrap);
    let has_template_thinking = traits.is_some() || is_bootstrap;
    let slots = input.local_parallel_slots.clamp(1, 4);

    BackendDescriptor {
        kind: BackendKind::Local,
        capability_tier: resolve_capability_tier(input.lean_mode, BackendKind::Local, active_file),
        base_url: input
            .local_base_url
            .as_deref()
            .map(normalize_base_url)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_LOCAL_LLAMA_URL.to_string()),
        api_key: input
            .local_api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        api_key_error: None,
        model_id: "default".into(),
        calibration_key: Some(format!("local:{active_file}")),
        context_size: input.context_size.max(1),
        vision: !traits.as_ref().is_some_and(|t| t.text_only),
        qwen_tuning,
        sampling_family: family,
        discovered_sampling: None,
        reasoning_mode: if has_template_thinking {
            ReasoningMode::TemplateKwarg {
                kwarg: "enable_thinking".into(),
            }
        } else {
            ReasoningMode::None
        },
        reasoning_supported: has_template_thinking,
        reasoning_effort: traits.and_then(|t| t.effort),
        allow_parallel: slots > 1,
        parallel_slots: Some(slots),
        model_reasoning: Default::default(),
        lane_model: None,
    }
}

fn resolve_remote_descriptor(
    input: &ResolveDescriptorInput,
    remote_base: &str,
    secrets: Option<&dyn SecretStore>,
) -> BackendDescriptor {
    let anthropic = input.remote_backend_kind == "anthropic" || is_anthropic_url(remote_base);
    let openrouter =
        !anthropic && (input.remote_backend_kind == "openrouter" || is_openrouter_url(remote_base));
    let traits = model_traits_from_id(&input.remote_model_id);
    let family = traits.as_ref().map(|t| t.family);
    let toolchest = input.remote_backend_kind == "llama-toolchest";

    let mut reasoning_mode = ReasoningMode::None;
    let mut reasoning_supported = false;
    let mut reasoning_effort: Option<EffortCaps> = None;

    if anthropic {
        (reasoning_mode, reasoning_supported, reasoning_effort) = anthropic_reasoning(
            input.remote_reasoning.as_ref(),
            input.desired_reasoning_effort.as_deref(),
        );
    } else if openrouter {
        // Core has no OpenRouter catalog; the levels saved with the model
        // (`reasoningCaps`, from the catalog when it was picked) stand in.
        let info = input
            .openrouter_reasoning
            .clone()
            .or_else(|| openrouter_info(input.remote_reasoning.as_ref()));
        if let Some(info) = info {
            (reasoning_mode, reasoning_supported, reasoning_effort) =
                openrouter_reasoning(&info, input.desired_reasoning_effort.as_deref());
        }
    } else if let (true, Some(caps)) = (toolchest, input.remote_reasoning.as_ref()) {
        reasoning_supported = caps.supported;
        if caps.supported && caps.toggle.as_deref() == Some("chat_template_kwargs") {
            if let Some(kw) = caps.kwarg.as_ref().filter(|s| !s.is_empty()) {
                reasoning_mode = ReasoningMode::TemplateKwarg { kwarg: kw.clone() };
            }
        }
        reasoning_effort = effort_from_caps(Some(caps), traits.as_ref());
    } else if family.is_some() {
        reasoning_supported = true;
        reasoning_mode = ReasoningMode::TemplateKwarg {
            kwarg: "enable_thinking".into(),
        };
        reasoning_effort = traits.as_ref().and_then(|t| t.effort.clone());
    }

    let kind = if anthropic {
        BackendKind::Anthropic
    } else if openrouter {
        BackendKind::Openrouter
    } else {
        BackendKind::Remote
    };
    let (api_key, api_key_error) = resolve_api_key(
        input.remote_api_key_id.as_deref(),
        input.remote_api_key.as_deref(),
        secrets,
    );
    let model_id = if input.remote_model_id.trim().is_empty() {
        "default".to_string()
    } else {
        input.remote_model_id.trim().to_string()
    };
    let parallel_slots = if toolchest {
        input.remote_parallel
    } else {
        None
    };

    BackendDescriptor {
        kind,
        capability_tier: resolve_capability_tier(input.lean_mode, kind, &input.remote_model_id),
        base_url: remote_base.to_string(),
        api_key,
        api_key_error,
        model_id: model_id.clone(),
        calibration_key: Some(format!("{remote_base}|{model_id}")),
        context_size: input.context_size.max(1),
        vision: input.vision,
        qwen_tuning: traits.as_ref().is_some_and(|t| t.qwen),
        sampling_family: family,
        discovered_sampling: if toolchest {
            input.remote_sampling.clone()
        } else {
            None
        },
        reasoning_mode,
        reasoning_supported,
        reasoning_effort,
        allow_parallel: input.allow_parallel_inference,
        parallel_slots,
        model_reasoning: Default::default(),
        lane_model: if parallel_slots.is_some() {
            Some(model_id)
        } else {
            None
        },
    }
}

fn resolve_override_descriptor(
    input: &ResolveDescriptorInput,
    ov: &BackendOverride,
    secrets: Option<&dyn SecretStore>,
) -> BackendDescriptor {
    let base = normalize_base_url(&ov.base_url);
    let anthropic = is_anthropic_url(&base);
    let openrouter = is_openrouter_url(&base);
    let model_id_raw = ov.model_id.as_deref().unwrap_or("").trim();
    let traits = model_traits_from_id(model_id_raw);
    let family = traits.as_ref().map(|t| t.family);
    let qwen_kwargs = !openrouter && family.is_some();

    let discovered = ov.discovered.as_ref().and_then(|d| d.reasoning.as_ref());
    // OpenRouter's caps say which effort levels it takes, never a template
    // kwarg: they drive its `reasoning.effort` and nothing else.
    let caps = if openrouter { None } else { discovered };
    let or_reasoning = openrouter
        .then(|| openrouter_info(discovered))
        .flatten()
        .map(|info| openrouter_reasoning(&info, input.desired_reasoning_effort.as_deref()));
    let (anthropic_mode, anthropic_supported, anthropic_effort) = if anthropic {
        anthropic_reasoning(caps, input.desired_reasoning_effort.as_deref())
    } else {
        (ReasoningMode::None, false, None)
    };
    let (reasoning_mode, reasoning_supported) = match caps {
        _ if anthropic => (anthropic_mode, anthropic_supported),
        _ if or_reasoning.is_some() => or_reasoning
            .as_ref()
            .map(|(m, s, _)| (m.clone(), *s))
            .unwrap_or((ReasoningMode::None, false)),
        None => (
            if qwen_kwargs {
                ReasoningMode::TemplateKwarg {
                    kwarg: "enable_thinking".into(),
                }
            } else {
                ReasoningMode::None
            },
            qwen_kwargs,
        ),
        Some(c) => {
            let drivable = c.supported
                && c.toggle.as_deref() == Some("chat_template_kwargs")
                && c.kwarg.as_deref().is_some_and(|s| !s.is_empty());
            (
                if drivable {
                    ReasoningMode::TemplateKwarg {
                        kwarg: c.kwarg.clone().unwrap(),
                    }
                } else {
                    ReasoningMode::None
                },
                c.supported,
            )
        }
    };

    let reasoning_effort = if anthropic {
        anthropic_effort
    } else if openrouter {
        or_reasoning.and_then(|(_, _, e)| e)
    } else {
        effort_from_caps(caps, traits.as_ref())
    };

    let kind = if anthropic {
        BackendKind::Anthropic
    } else if openrouter {
        BackendKind::Openrouter
    } else {
        BackendKind::Remote
    };
    let (api_key, api_key_error) =
        resolve_api_key(ov.api_key_id.as_deref(), ov.api_key.as_deref(), secrets);
    let model_id = if model_id_raw.is_empty() {
        "default".to_string()
    } else {
        model_id_raw.to_string()
    };
    let parallel = if openrouter {
        None
    } else {
        ov.discovered.as_ref().and_then(|d| d.parallel)
    };

    BackendDescriptor {
        kind,
        capability_tier: resolve_capability_tier(input.lean_mode, kind, model_id_raw),
        base_url: base.clone(),
        api_key,
        api_key_error,
        model_id: model_id.clone(),
        calibration_key: Some(format!("{base}|{model_id}")),
        context_size: ov
            .context_size
            .filter(|&n| n > 0)
            .unwrap_or(input.context_size)
            .max(1),
        vision: ov.vision_supported.unwrap_or(input.vision),
        qwen_tuning: traits.as_ref().is_some_and(|t| t.qwen),
        sampling_family: family,
        discovered_sampling: ov.discovered.as_ref().and_then(|d| d.sampling.clone()),
        reasoning_mode,
        reasoning_supported,
        reasoning_effort,
        allow_parallel: parallel
            .map(|p| p > 1)
            .unwrap_or(input.allow_parallel_inference),
        parallel_slots: parallel,
        model_reasoning: Default::default(),
        lane_model: parallel.map(|_| model_id),
    }
}

/// Resolve the active [`BackendDescriptor`] directly from SQLite `app_settings`
/// (`SettingsSection::Inference` + `SettingsSection::Ui`) and the configured [`SecretStore`].
/// What Settings saved about one model on one server (`remoteServers`, kept
/// by `src/lib/stores/savedServers.ts`): its probed or typed vision and
/// context size. Both `None` when the server or model isn't saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedModelFacts {
    pub vision: Option<bool>,
    pub context_size: Option<u32>,
    /// What a probe said about the model's reasoning (`reasoningCaps`).
    pub reasoning_caps: Option<RemoteReasoningCaps>,
    /// The user's own choice for the model (`thinking`, `effort`).
    pub reasoning: ModelReasoning,
}

/// A saved server's key, as `serverKey` in `savedServers.ts` makes it: no
/// trailing slash and no `/v1`.
fn saved_server_key(url: &str) -> String {
    let s = url.trim().trim_end_matches('/');
    s.strip_suffix("/v1")
        .unwrap_or(s)
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

/// The saved server at `url` in `backend` (the `inferenceBackend` settings
/// object); `findServer` in `savedServers.ts`.
fn saved_server<'a>(
    backend: Option<&'a serde_json::Value>,
    url: &str,
) -> Option<&'a serde_json::Value> {
    let key = saved_server_key(url);
    if key.is_empty() {
        return None;
    }
    backend?
        .get("remoteServers")?
        .as_array()?
        .iter()
        .find(|srv| {
            srv.get("url")
                .and_then(|u| u.as_str())
                .is_some_and(|u| saved_server_key(u) == key)
        })
}

/// The id of the API key kept on the saved server at `url`; `serverKeyId` in
/// `savedServers.ts`.
fn saved_server_key_id(backend: Option<&serde_json::Value>, url: &str) -> Option<String> {
    let id = saved_server(backend, url)?.get("apiKeyId")?.as_str()?;
    (!id.is_empty()).then(|| id.to_string())
}

/// The facts `backend` (the `inferenceBackend` settings object) saved for
/// `model_id` on the server at `url`; `modelFacts` in `savedServers.ts`.
pub fn saved_model_facts(
    backend: Option<&serde_json::Value>,
    url: &str,
    model_id: &str,
) -> SavedModelFacts {
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return SavedModelFacts::default();
    }
    let facts = saved_server(backend, url)
        .and_then(|srv| srv.get("models"))
        .and_then(|models| models.get(model_id));
    SavedModelFacts {
        vision: facts
            .and_then(|f| f.get("vision"))
            .and_then(|v| v.as_bool()),
        context_size: facts
            .and_then(|f| f.get("contextSize"))
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0)
            .map(|n| n.min(u32::MAX as u64) as u32),
        reasoning_caps: facts
            .and_then(|f| f.get("reasoningCaps"))
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        reasoning: model_reasoning_of(facts),
    }
}

/// The `thinking` and `effort` an entry saved (a saved server's model, or a
/// local model in `localModelReasoning`); a blank effort is none.
fn model_reasoning_of(entry: Option<&serde_json::Value>) -> ModelReasoning {
    ModelReasoning {
        thinking: entry
            .and_then(|f| f.get("thinking"))
            .and_then(|v| v.as_bool()),
        effort: entry
            .and_then(|f| f.get("effort"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(String::from),
    }
}

/// The reasoning choice Settings saved for the local model `filename`
/// (`localModelReasoning` in the inference section).
pub fn local_model_reasoning(
    inference: Option<&serde_json::Value>,
    filename: &str,
) -> ModelReasoning {
    let filename = filename.trim();
    if filename.is_empty() {
        return ModelReasoning::default();
    }
    model_reasoning_of(
        inference
            .and_then(|v| v.get("localModelReasoning"))
            .and_then(|m| m.get(filename)),
    )
}

/// The Settings backend, from the settings in `db`.
pub fn resolve_descriptor_from_db(
    db: &crate::db::InstanceDb,
    secrets: &dyn SecretStore,
) -> BackendDescriptor {
    resolve_override_from_db(db, secrets, None)
}

/// `ov` when it names a server, else the Settings backend; what `ov` leaves
/// blank comes from Settings as `resolveBackendDescriptor` in
/// `src/lib/inference/descriptor.ts` takes it: its saved server's API key, and
/// the vision and context size saved for its server and model, then the
/// Settings backend's own.
///
/// The window resolves a Code session's or a job's model this way, so core
/// must too: it is what decides whether the pictures a tool returns reach the
/// model, and the window's hosted tools tell the model a picture follows when
/// the window thinks it can see.
pub fn resolve_override_from_db(
    db: &crate::db::InstanceDb,
    secrets: &dyn SecretStore,
    ov: Option<&BackendOverride>,
) -> BackendDescriptor {
    let inf_section =
        crate::settings::get_section_value(db, crate::settings::SettingsSection::Inference)
            .ok()
            .flatten();
    let ui_section = crate::settings::get_section_value(db, crate::settings::SettingsSection::Ui)
        .ok()
        .flatten();
    let backend = inf_section
        .as_ref()
        .and_then(|v| v.get("inferenceBackend"))
        .or(inf_section.as_ref());

    let get_str = |obj: Option<&serde_json::Value>, key: &str| -> Option<String> {
        obj.and_then(|v| v.get(key))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    };
    let mode = get_str(backend, "mode").unwrap_or_else(|| "local".to_string());
    let remote_base_url = get_str(backend, "remoteBaseUrl").unwrap_or_default();
    let remote_model_id = get_str(backend, "remoteModelId").unwrap_or_default();
    let remote_backend_kind = get_str(backend, "remoteBackendKind").unwrap_or_default();
    let remote_api_key = get_str(backend, "remoteApiKey").filter(|s| !s.is_empty());

    // The key is kept on the saved server (`remoteServers`).
    let remote_api_key_id = get_str(backend, "remoteApiKeyId")
        .filter(|s| !s.is_empty())
        .or_else(|| saved_server_key_id(backend, &remote_base_url));

    let probed_reasoning = backend
        .and_then(|v| v.get("remoteReasoning"))
        .and_then(|v| serde_json::from_value::<RemoteReasoningCaps>(v.clone()).ok());
    let remote_sampling = backend
        .and_then(|v| v.get("remoteSampling"))
        .and_then(|v| serde_json::from_value::<RemoteSamplingCaps>(v.clone()).ok());
    let remote_parallel = backend
        .and_then(|v| v.get("remoteParallel"))
        .and_then(|v| v.as_u64())
        .map(|n| n as u32);
    let allow_parallel_inference = backend
        .and_then(|v| v.get("allowParallelInference"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    // In remote mode, what was saved for the active server and model comes
    // first (`globalContextSize` / `globalVision` in descriptor.ts). A remote
    // model can see unless its saved entry says it can't; local always can.
    let remote_mode = mode == "remote";
    let active_facts = if remote_mode {
        saved_model_facts(backend, &remote_base_url, &remote_model_id)
    } else {
        SavedModelFacts::default()
    };
    // What the probe saved for the active model, ahead of the last probe's
    // caps: those may be another model's after Saved servers → Use.
    let remote_reasoning = active_facts.reasoning_caps.clone().or(probed_reasoning);
    let vision = active_facts.vision != Some(false);
    let context_size = active_facts
        .context_size
        .map(u64::from)
        .or_else(|| {
            backend
                .and_then(|v| v.get("remoteContextSize"))
                .and_then(|v| v.as_u64())
        })
        .or_else(|| {
            inf_section
                .as_ref()
                .and_then(|v| v.get("contextSize"))
                .and_then(|v| v.as_u64())
        })
        .map(|n| n as u32)
        .unwrap_or(32_768);
    let active_local_model_filename =
        get_str(inf_section.as_ref(), "activeLocalModelFilename").unwrap_or_default();
    let local_parallel_slots = inf_section
        .as_ref()
        .and_then(|v| v.get("localParallelSlots"))
        .and_then(|v| v.as_u64())
        .map(|n| n as u32)
        .unwrap_or(1);
    // The model a turn will run on, and so whose saved reasoning choice
    // applies: the override's, else the Settings model (`modelReasoningFor`
    // in descriptor.ts).
    let ov = ov.filter(|o| !o.base_url.trim().is_empty());
    let ov_facts =
        ov.map(|o| saved_model_facts(backend, &o.base_url, o.model_id.as_deref().unwrap_or("")));
    let model_reasoning = match (&ov_facts, remote_mode) {
        (Some(f), _) => f.reasoning.clone(),
        // Remote with a blank URL runs the local model, as in descriptor.ts.
        (None, true) if !remote_base_url.trim().is_empty() => active_facts.reasoning.clone(),
        (None, _) => local_model_reasoning(inf_section.as_ref(), &active_local_model_filename),
    };
    let desired_reasoning_effort = model_reasoning
        .effort
        .clone()
        .or_else(|| get_str(inf_section.as_ref(), "reasoningEffort").filter(|s| !s.is_empty()));
    let lean_mode = ui_section
        .as_ref()
        .and_then(|v| v.get("leanMode"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let input = ResolveDescriptorInput {
        mode,
        remote_base_url,
        remote_model_id,
        remote_backend_kind,
        remote_api_key,
        remote_api_key_id,
        remote_reasoning,
        remote_sampling,
        remote_parallel,
        allow_parallel_inference,
        active_local_model_filename,
        local_api_key: Some(local_llama_api_key().to_string()),
        context_size,
        local_parallel_slots,
        lean_mode,
        desired_reasoning_effort,
        vision,
        r#override: ov.zip(ov_facts).map(|(ov, facts)| {
            // A job saved before its model was probed carries no reasoning
            // caps; the ones the probe saved for the model stand in.
            let discovered = match (ov.discovered.clone(), facts.reasoning_caps) {
                (Some(d), caps) => Some(DiscoveredCaps {
                    reasoning: d.reasoning.or(caps),
                    ..d
                }),
                (None, Some(caps)) => Some(DiscoveredCaps {
                    reasoning: Some(caps),
                    sampling: None,
                    parallel: None,
                }),
                (None, None) => None,
            };
            // A session's model names only its server; the key is the saved
            // server's, unless the override brings its own.
            let has = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.trim().is_empty());
            let api_key_id = if has(&ov.api_key_id) || has(&ov.api_key) {
                ov.api_key_id.clone()
            } else {
                saved_server_key_id(backend, &ov.base_url)
            };
            BackendOverride {
                api_key_id,
                context_size: ov.context_size.filter(|&n| n > 0).or(facts.context_size),
                vision_supported: ov.vision_supported.or(facts.vision),
                discovered,
                ..ov.clone()
            }
        }),
        model_reasoning,
        ..Default::default()
    };
    resolve_backend_descriptor(&input, Some(secrets))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecretStore;

    #[test]
    fn local_gemma4_sets_gemma_family_without_qwen_tuning() {
        let input = ResolveDescriptorInput {
            mode: "local".into(),
            active_local_model_filename: "gemma-4-12b-it-Q4_K_M.gguf".into(),
            context_size: 32_768,
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, None);
        assert_eq!(d.kind, BackendKind::Local);
        assert_eq!(d.capability_tier, ModelCapabilityTier::Medium);
        assert!(!d.qwen_tuning);
        assert_eq!(d.sampling_family, Some(SamplingFamily::Gemma4));
        assert!(d.reasoning_supported);
        assert_eq!(
            d.reasoning_mode,
            ReasoningMode::TemplateKwarg {
                kwarg: "enable_thinking".into()
            }
        );
    }

    #[test]
    fn local_unrecognized_gguf_gets_no_hardcoded_qwen_profile() {
        let input = ResolveDescriptorInput {
            mode: "local".into(),
            active_local_model_filename: "mistral-small-24b-Q4_K_M.gguf".into(),
            context_size: 32_768,
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, None);
        assert!(!d.qwen_tuning);
        assert_eq!(d.sampling_family, None);
        assert!(!d.reasoning_supported);
        assert_eq!(d.reasoning_mode, ReasoningMode::None);
    }

    #[test]
    fn local_qwen38_27b_exposes_dense_profile_and_effort_levels() {
        let input = ResolveDescriptorInput {
            mode: "local".into(),
            active_local_model_filename: "unsloth-Qwen3.8-27B-IQ4_NL.gguf".into(),
            context_size: 65_536,
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, None);
        assert!(d.qwen_tuning);
        assert_eq!(d.sampling_family, Some(SamplingFamily::QwenDense27b));
        let effort = d.reasoning_effort.expect("qwen 3.8 effort");
        assert_eq!(effort.levels, vec!["low", "medium", "xhigh"]);
        assert_eq!(effort.model_default.as_deref(), Some("xhigh"));
    }

    #[test]
    fn local_bonsai_25_is_a_qwen38_27b() {
        let input = ResolveDescriptorInput {
            mode: "local".into(),
            active_local_model_filename: "Ternary-Bonsai-2.5-27B-Q2_0-mtp.gguf".into(),
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, None);
        assert!(d.qwen_tuning);
        assert_eq!(d.sampling_family, Some(SamplingFamily::QwenDense27b));
        assert_eq!(d.capability_tier, ModelCapabilityTier::Medium);
        let effort = d.reasoning_effort.expect("qwen 3.8 effort");
        assert_eq!(effort.levels, vec!["low", "medium", "xhigh"]);
    }

    /// Spark-X2.6 4B: its own sampling, effort `low`/`high`, and no images,
    /// since it ships no vision projector.
    #[test]
    fn local_spark_is_text_only_with_its_own_levels() {
        let input = ResolveDescriptorInput {
            mode: "local".into(),
            active_local_model_filename: "Spark-X2.6-4B-Q4_K_M.gguf".into(),
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, None);
        assert!(!d.qwen_tuning);
        assert!(!d.vision);
        assert_eq!(d.sampling_family, Some(SamplingFamily::Spark));
        let effort = d.reasoning_effort.expect("spark effort");
        assert_eq!(effort.levels, vec!["low", "high"]);
        assert_eq!(effort.model_default.as_deref(), Some("high"));
        // Everything else still takes images.
        let qwen = ResolveDescriptorInput {
            mode: "local".into(),
            active_local_model_filename: "Qwen3.5-4B-IQ4_NL.gguf".into(),
            ..Default::default()
        };
        assert!(resolve_backend_descriptor(&qwen, None).vision);
    }

    #[test]
    fn local_qwen4_has_its_own_family_and_levels() {
        let input = ResolveDescriptorInput {
            mode: "local".into(),
            active_local_model_filename: "Qwen4-35B-A3B-GSQ-RCO-IQ2_S-00001-of-00002.gguf".into(),
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, None);
        assert!(d.qwen_tuning);
        assert_eq!(d.sampling_family, Some(SamplingFamily::Qwen4));
        let effort = d.reasoning_effort.expect("qwen4 effort");
        // No `off`: that is thinking off, sent as `enable_thinking: false`.
        assert_eq!(effort.levels, vec!["low", "high", "xhigh"]);
        assert_eq!(effort.model_default.as_deref(), Some("high"));
    }

    #[test]
    fn empty_toolchest_kwarg_sends_reasoning_effort() {
        // llama-toolchest sends `kwarg: ""` when the toggle is
        // reasoning_effort; a kwarg named "" would make the level do nothing.
        for kwarg in [Some(""), Some("  "), None] {
            let caps = RemoteReasoningCaps {
                supported: true,
                toggle: Some("reasoning_effort".into()),
                kwarg: kwarg.map(Into::into),
                effort_levels: vec!["low".into(), "medium".into(), "high".into()],
                default_effort: None,
                mandatory: false,
            };
            let effort = effort_from_caps(Some(&caps), None).expect("effort caps");
            assert_eq!(
                effort.kwarg.as_deref(),
                Some("reasoning_effort"),
                "kwarg {kwarg:?}"
            );
        }
        let named = RemoteReasoningCaps {
            supported: true,
            toggle: Some("reasoning_effort".into()),
            kwarg: Some("effort".into()),
            effort_levels: vec!["low".into()],
            default_effort: None,
            mandatory: false,
        };
        let effort = effort_from_caps(Some(&named), None).expect("effort caps");
        assert_eq!(effort.kwarg.as_deref(), Some("effort"));
    }

    fn claude_caps() -> RemoteReasoningCaps {
        RemoteReasoningCaps {
            supported: true,
            toggle: Some("effort".into()),
            kwarg: None,
            effort_levels: vec![
                "low".into(),
                "medium".into(),
                "high".into(),
                "xhigh".into(),
                "max".into(),
            ],
            default_effort: Some("medium".into()),
            mandatory: false,
        }
    }

    #[test]
    fn anthropic_is_told_by_its_host() {
        assert!(is_anthropic_url("https://api.anthropic.com"));
        assert!(is_anthropic_url("https://API.anthropic.com/v1/"));
        assert!(is_anthropic_url("api.anthropic.com:443"));
        assert!(!is_anthropic_url("https://api.anthropic.com.evil.example"));
        assert!(!is_anthropic_url("https://openrouter.ai/api"));
    }

    #[test]
    fn remote_anthropic_speaks_messages_with_its_probed_effort() {
        let input = ResolveDescriptorInput {
            mode: "remote".into(),
            remote_base_url: "https://api.anthropic.com".into(),
            remote_model_id: "claude-opus-5-5".into(),
            remote_backend_kind: "anthropic".into(),
            remote_api_key: Some("sk-ant-x".into()),
            remote_reasoning: Some(claude_caps()),
            desired_reasoning_effort: Some("xhigh".into()),
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, None);
        assert_eq!(d.kind, BackendKind::Anthropic);
        assert_eq!(d.kind.wire(), super::super::client::Wire::Anthropic);
        assert_eq!(d.capability_tier, ModelCapabilityTier::Medium);
        assert!(d.reasoning_supported);
        assert_eq!(
            d.reasoning_mode,
            ReasoningMode::OpenrouterEffort {
                effort: "xhigh".into(),
                mandatory: false
            }
        );
        let effort = d.reasoning_effort.unwrap();
        assert_eq!(effort.levels.len(), 5);
        assert_eq!(effort.model_default.as_deref(), Some("medium"));
        assert!(!d.qwen_tuning && d.sampling_family.is_none());

        // An unknown level falls back to the model's default.
        let odd = ResolveDescriptorInput {
            desired_reasoning_effort: Some("minimal".into()),
            ..input
        };
        assert_eq!(
            resolve_backend_descriptor(&odd, None).reasoning_mode,
            ReasoningMode::OpenrouterEffort {
                effort: "medium".into(),
                mandatory: false
            }
        );
    }

    #[test]
    fn an_anthropic_override_is_anthropic_and_a_bare_one_sends_no_effort() {
        let input = ResolveDescriptorInput {
            r#override: Some(BackendOverride {
                base_url: "https://api.anthropic.com".into(),
                model_id: Some("claude-sonnet-5-5".into()),
                discovered: Some(DiscoveredCaps {
                    reasoning: Some(claude_caps()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, None);
        assert_eq!(d.kind, BackendKind::Anthropic);
        assert!(matches!(
            d.reasoning_mode,
            ReasoningMode::OpenrouterEffort { .. }
        ));

        let bare = ResolveDescriptorInput {
            r#override: Some(BackendOverride {
                base_url: "https://api.anthropic.com".into(),
                model_id: Some("claude-sonnet-5-5".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&bare, None);
        assert_eq!(d.kind, BackendKind::Anthropic);
        assert_eq!(d.reasoning_mode, ReasoningMode::None);
        assert!(d.reasoning_effort.is_none());
    }

    #[test]
    fn small_local_model_and_lean_mode_map_to_small_lean_tier() {
        let small = ResolveDescriptorInput {
            mode: "local".into(),
            active_local_model_filename: "Qwen3.5-9B-Q4_K_M.gguf".into(),
            ..Default::default()
        };
        assert_eq!(
            resolve_backend_descriptor(&small, None).capability_tier,
            ModelCapabilityTier::SmallLean
        );

        let lean = ResolveDescriptorInput {
            mode: "remote".into(),
            remote_base_url: "https://openrouter.ai/api".into(),
            remote_model_id: "anthropic/claude-sonnet-4".into(),
            lean_mode: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_backend_descriptor(&lean, None).capability_tier,
            ModelCapabilityTier::SmallLean
        );
    }

    #[test]
    fn remote_openrouter_resolves_effort_and_secret_store_key() {
        let secrets = MemorySecretStore::new().with_secret("apikey:or-main", "sk-or-secret-999");
        let input = ResolveDescriptorInput {
            mode: "remote".into(),
            remote_base_url: "https://openrouter.ai/api".into(),
            remote_model_id: "openai/o3-mini".into(),
            remote_backend_kind: "openrouter".into(),
            remote_api_key_id: Some("or-main".into()),
            desired_reasoning_effort: Some("high".into()),
            openrouter_reasoning: Some(OpenRouterReasoningInfo {
                supported_efforts: vec!["low".into(), "medium".into(), "high".into()],
                default_effort: "medium".into(),
                mandatory: true,
            }),
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, Some(&secrets));
        assert_eq!(d.kind, BackendKind::Openrouter);
        assert_eq!(d.api_key.as_deref(), Some("sk-or-secret-999"));
        assert_eq!(d.api_key_error, None);
        assert_eq!(
            d.reasoning_mode,
            ReasoningMode::OpenrouterEffort {
                effort: "high".into(),
                mandatory: true
            }
        );
    }

    #[test]
    fn missing_secret_store_key_reports_api_key_error() {
        let secrets = MemorySecretStore::new();
        let input = ResolveDescriptorInput {
            mode: "remote".into(),
            remote_base_url: "https://api.example.com".into(),
            remote_model_id: "gpt-4o".into(),
            remote_api_key_id: Some("missing-key".into()),
            ..Default::default()
        };
        let d = resolve_backend_descriptor(&input, Some(&secrets));
        assert_eq!(d.api_key, None);
        assert!(d
            .api_key_error
            .as_deref()
            .is_some_and(|m| m.contains("missing from the secret store")));
    }

    /// Settings with the session's server saved, its model probed as `vision`.
    fn db_with_saved_model(mode: &str, vision: bool) -> crate::db::InstanceDb {
        let db = crate::db::InstanceDb::open_in_memory();
        crate::settings::put_section_value(
            &db,
            crate::settings::SettingsSection::Inference,
            &serde_json::json!({
                "contextSize": 16384,
                "inferenceBackend": {
                    "mode": mode,
                    "remoteBaseUrl": "http://compute:3000",
                    "remoteModelId": "flash",
                    "remoteServers": [{
                        "url": "http://compute:3000",
                        "models": { "flash": { "vision": vision, "contextSize": 524288 } }
                    }]
                }
            }),
        )
        .unwrap();
        db
    }

    fn session_model() -> BackendOverride {
        BackendOverride {
            base_url: "http://compute:3000/v1/".into(),
            model_id: Some("flash".into()),
            ..Default::default()
        }
    }

    /// Settings where each model carries its own reasoning choice: Claude on a
    /// saved server, and a local Qwen 3.8 by file name.
    fn db_with_model_reasoning(mode: &str) -> crate::db::InstanceDb {
        let db = crate::db::InstanceDb::open_in_memory();
        crate::settings::put_section_value(
            &db,
            crate::settings::SettingsSection::Inference,
            &serde_json::json!({
                "thinkingEnabled": true,
                "reasoningEffort": "max",
                "activeLocalModelFilename": "unsloth-Qwen3.8-27B-IQ4_NL.gguf",
                "localModelReasoning": {
                    "unsloth-Qwen3.8-27B-IQ4_NL.gguf": { "thinking": null, "effort": "low" }
                },
                "inferenceBackend": {
                    "mode": mode,
                    "remoteBaseUrl": "https://api.anthropic.com",
                    "remoteModelId": "claude-sonnet-5-5",
                    "remoteBackendKind": "anthropic",
                    "remoteReasoning": null,
                    "remoteServers": [{
                        "url": "https://api.anthropic.com",
                        "models": {
                            "claude-sonnet-5-5": {
                                "contextSize": 1000000,
                                "thinking": false,
                                "effort": "medium",
                                "reasoningCaps": {
                                    "supported": true,
                                    "default_enabled": true,
                                    "toggle": "effort",
                                    "kwarg": null,
                                    "effort_levels": ["low", "medium", "high", "xhigh", "max"],
                                    "default_effort": "high"
                                }
                            },
                            "claude-haiku-5-5": { "effort": "" }
                        }
                    }]
                }
            }),
        )
        .unwrap();
        db
    }

    #[test]
    fn a_saved_models_own_reasoning_outranks_model_defaults() {
        let db = db_with_model_reasoning("remote");
        let d = resolve_descriptor_from_db(&db, &MemorySecretStore::new());
        assert_eq!(d.kind, BackendKind::Anthropic);
        assert_eq!(
            d.model_reasoning,
            ModelReasoning {
                thinking: Some(false),
                effort: Some("medium".into())
            }
        );
        // The caps the probe saved for the model drive its effort, though
        // the last probe's (`remoteReasoning`) are gone.
        assert_eq!(
            d.reasoning_mode,
            ReasoningMode::OpenrouterEffort {
                effort: "medium".into(),
                mandatory: false
            }
        );
        assert_eq!(d.reasoning_effort.map(|c| c.levels.len()), Some(5));
    }

    /// Settings on OpenRouter, its model saved with the catalog's levels and
    /// its own effort.
    fn db_on_openrouter(mandatory: bool) -> crate::db::InstanceDb {
        let db = crate::db::InstanceDb::open_in_memory();
        crate::settings::put_section_value(
            &db,
            crate::settings::SettingsSection::Inference,
            &serde_json::json!({
                "reasoningEffort": "minimal",
                "inferenceBackend": {
                    "mode": "remote",
                    "remoteBaseUrl": "https://openrouter.ai/api",
                    "remoteModelId": "openai/gpt-6",
                    "remoteBackendKind": "openrouter",
                    "remoteServers": [{
                        "url": "https://openrouter.ai/api",
                        "hidden": true,
                        "models": {
                            "openai/gpt-6": {
                                "effort": "low",
                                "reasoningCaps": {
                                    "supported": true,
                                    "default_enabled": true,
                                    "toggle": "effort",
                                    "effort_levels": ["none", "low", "medium", "high"],
                                    "default_effort": "medium",
                                    "mandatory": mandatory
                                }
                            }
                        }
                    }]
                }
            }),
        )
        .unwrap();
        db
    }

    /// Core has no OpenRouter catalog, so its turns sent no effort at all.
    #[test]
    fn openrouter_takes_its_effort_from_the_caps_saved_with_the_model() {
        let d = resolve_descriptor_from_db(&db_on_openrouter(false), &MemorySecretStore::new());
        assert_eq!(d.kind, BackendKind::Openrouter);
        assert_eq!(
            d.reasoning_mode,
            ReasoningMode::OpenrouterEffort {
                effort: "low".into(),
                mandatory: false
            }
        );
        assert_eq!(d.reasoning_effort.map(|c| c.levels.len()), Some(4));

        let d = resolve_descriptor_from_db(&db_on_openrouter(true), &MemorySecretStore::new());
        assert!(matches!(
            d.reasoning_mode,
            ReasoningMode::OpenrouterEffort {
                mandatory: true,
                ..
            }
        ));
    }

    #[test]
    fn an_openrouter_override_takes_the_caps_saved_with_its_model() {
        let ov = BackendOverride {
            base_url: "https://openrouter.ai/api/v1".into(),
            model_id: Some("openai/gpt-6".into()),
            ..Default::default()
        };
        let d = resolve_override_from_db(
            &db_on_openrouter(false),
            &MemorySecretStore::new(),
            Some(&ov),
        );
        assert_eq!(d.kind, BackendKind::Openrouter);
        assert!(d.reasoning_supported);
        assert_eq!(
            d.reasoning_mode,
            ReasoningMode::OpenrouterEffort {
                effort: "low".into(),
                mandatory: false
            }
        );
        // No caps saved: nothing to drive, as before.
        let bare = BackendOverride {
            model_id: Some("other/model".into()),
            ..ov
        };
        let d = resolve_override_from_db(
            &db_on_openrouter(false),
            &MemorySecretStore::new(),
            Some(&bare),
        );
        assert_eq!(d.reasoning_mode, ReasoningMode::None);
    }

    #[test]
    fn a_local_model_takes_its_reasoning_by_file_name() {
        let db = db_with_model_reasoning("local");
        let d = resolve_descriptor_from_db(&db, &MemorySecretStore::new());
        assert_eq!(d.kind, BackendKind::Local);
        assert_eq!(d.model_reasoning.effort.as_deref(), Some("low"));
        assert_eq!(d.model_reasoning.thinking, None);
    }

    #[test]
    fn an_override_takes_its_models_reasoning_and_saved_caps() {
        let db = db_with_model_reasoning("local");
        let ov = BackendOverride {
            base_url: "https://api.anthropic.com/v1".into(),
            model_id: Some("claude-sonnet-5-5".into()),
            ..Default::default()
        };
        let d = resolve_override_from_db(&db, &MemorySecretStore::new(), Some(&ov));
        assert_eq!(d.kind, BackendKind::Anthropic);
        assert_eq!(d.model_reasoning.thinking, Some(false));
        assert!(d.reasoning_supported, "the saved caps stand in for a probe");
        // A blank effort saved for a model is none: Model defaults apply.
        let haiku = BackendOverride {
            model_id: Some("claude-haiku-5-5".into()),
            ..ov
        };
        let d = resolve_override_from_db(&db, &MemorySecretStore::new(), Some(&haiku));
        assert_eq!(d.model_reasoning, ModelReasoning::default());
    }

    #[test]
    fn the_default_input_matches_the_serde_defaults() {
        let built = ResolveDescriptorInput::default();
        let parsed: ResolveDescriptorInput = serde_json::from_str("{}").unwrap();
        assert!(built.vision && parsed.vision);
        assert_eq!(built.context_size, parsed.context_size);
        assert_eq!(built.local_parallel_slots, parsed.local_parallel_slots);
    }

    /// A chat turn on Amazon Bedrock failed with "Authorization header is
    /// missing": the key is kept on the saved server (`remoteServers`), and
    /// this looked for it under a name Settings never wrote.
    #[test]
    fn the_settings_backend_takes_its_key_from_its_saved_server() {
        let db = crate::db::InstanceDb::open_in_memory();
        crate::settings::put_section_value(
            &db,
            crate::settings::SettingsSection::Inference,
            &serde_json::json!({
                "inferenceBackend": {
                    "mode": "remote",
                    "remoteBaseUrl": "https://bedrock-runtime.us-west-2.amazonaws.com/openai",
                    "remoteModelId": "qwen.qwen3-32b-v1:0",
                    "remoteServers": [
                        { "url": "http://other:1", "apiKeyId": "wrong", "models": {} },
                        {
                            "url": "https://Bedrock-Runtime.us-west-2.amazonaws.com/openai/v1/",
                            "apiKeyId": "key_1",
                            "models": {}
                        }
                    ]
                }
            }),
        )
        .unwrap();
        let secrets = crate::secrets::MemorySecretStore::new()
            .with_secret("apikey:key_1", "bedrock-secret")
            .with_secret("apikey:wrong", "other-secret");
        let d = resolve_descriptor_from_db(&db, &secrets);
        assert_eq!(d.api_key.as_deref(), Some("bedrock-secret"));
        assert_eq!(d.api_key_error, None);
    }

    /// A Code session on Claude failed with "x-api-key header is required"
    /// while Settings was on another server: a session saves only its server
    /// and model, and the server's saved key was never looked up.
    #[test]
    fn a_session_model_takes_its_key_from_its_saved_server() {
        let db = crate::db::InstanceDb::open_in_memory();
        crate::settings::put_section_value(
            &db,
            crate::settings::SettingsSection::Inference,
            &serde_json::json!({
                "inferenceBackend": {
                    "mode": "remote",
                    "remoteBaseUrl": "http://compute:3000",
                    "remoteModelId": "flash",
                    "remoteServers": [
                        { "url": "http://compute:3000", "apiKeyId": "key_box", "models": {} },
                        {
                            "url": "https://api.anthropic.com",
                            "apiKeyId": "key_claude",
                            "models": {}
                        }
                    ]
                }
            }),
        )
        .unwrap();
        let secrets = crate::secrets::MemorySecretStore::new()
            .with_secret("apikey:key_box", "box-secret")
            .with_secret("apikey:key_claude", "claude-secret")
            .with_secret("apikey:key_own", "own-secret");
        let session = BackendOverride {
            base_url: "https://api.anthropic.com/v1/".into(),
            model_id: Some("claude-sonnet-5-6".into()),
            ..Default::default()
        };
        let key = |ov: &BackendOverride| {
            let d = resolve_override_from_db(&db, &secrets, Some(ov));
            assert_eq!(d.api_key_error, None);
            d.api_key
        };
        assert_eq!(key(&session).as_deref(), Some("claude-secret"));

        // A key the override brings itself wins, by id or inline.
        let by_id = BackendOverride {
            api_key_id: Some("key_own".into()),
            ..session.clone()
        };
        assert_eq!(key(&by_id).as_deref(), Some("own-secret"));
        let inline = BackendOverride {
            api_key: Some("inline-secret".into()),
            ..session.clone()
        };
        assert_eq!(key(&inline).as_deref(), Some("inline-secret"));

        // A server that isn't saved gets no other server's key.
        let unsaved = BackendOverride {
            base_url: "https://api.anthropic.com.example.net".into(),
            ..session
        };
        assert_eq!(key(&unsaved), None);
    }

    #[test]
    fn a_local_backend_from_settings_sends_the_llama_server_key() {
        let db = crate::db::InstanceDb::open_in_memory();
        crate::settings::put_section_value(
            &db,
            crate::settings::SettingsSection::Inference,
            &serde_json::json!({ "inferenceBackend": { "mode": "local" } }),
        )
        .unwrap();
        let secrets = crate::secrets::MemorySecretStore::new();
        let d = resolve_descriptor_from_db(&db, &secrets);
        assert_eq!(d.kind, BackendKind::Local);
        assert_eq!(d.api_key.as_deref(), Some(local_llama_api_key()));
        assert_eq!(local_llama_api_key().len(), 64);
    }

    #[test]
    fn saved_facts_match_the_server_however_its_url_is_written() {
        let backend = serde_json::json!({
            "remoteServers": [{ "url": "http://Compute:3000", "models": { "m": { "vision": false, "contextSize": 4096 } } }]
        });
        let facts = saved_model_facts(Some(&backend), "http://compute:3000/v1/", "m");
        assert_eq!(facts.vision, Some(false));
        assert_eq!(facts.context_size, Some(4096));
        assert_eq!(
            saved_model_facts(Some(&backend), "http://compute:3000", "other"),
            SavedModelFacts::default()
        );
    }

    /// #1555: a Code session that names its own model saves only the server
    /// and model. Core resolved that with a derived `Default` (no vision), so
    /// it dropped every screenshot the window's Playwright tool returned while
    /// the result told the model one followed, and the model made one up.
    #[test]
    fn a_session_model_takes_vision_and_context_from_its_saved_server() {
        let secrets = crate::secrets::MemorySecretStore::new();
        let db = db_with_saved_model("local", true);
        let d = resolve_override_from_db(&db, &secrets, Some(&session_model()));
        assert!(d.vision);
        assert_eq!(d.context_size, 524288);

        let blind = db_with_saved_model("local", false);
        assert!(!resolve_override_from_db(&blind, &secrets, Some(&session_model())).vision);
    }

    #[test]
    fn a_session_model_keeps_what_it_says_itself() {
        let secrets = crate::secrets::MemorySecretStore::new();
        let db = db_with_saved_model("local", true);
        let own = BackendOverride {
            vision_supported: Some(false),
            context_size: Some(8192),
            ..session_model()
        };
        let d = resolve_override_from_db(&db, &secrets, Some(&own));
        assert!(!d.vision);
        assert_eq!(d.context_size, 8192);
    }

    #[test]
    fn an_unsaved_session_model_falls_back_to_the_settings_backend() {
        let secrets = crate::secrets::MemorySecretStore::new();
        let db = db_with_saved_model("local", false);
        let other = BackendOverride {
            base_url: "http://elsewhere:8080".into(),
            model_id: Some("x".into()),
            ..Default::default()
        };
        let d = resolve_override_from_db(&db, &secrets, Some(&other));
        // Settings is local, which always sees, with its 16K context.
        assert!(d.vision);
        assert_eq!(d.context_size, 16384);
    }

    #[test]
    fn the_settings_remote_model_takes_its_saved_vision_and_context() {
        let secrets = crate::secrets::MemorySecretStore::new();
        let d = resolve_descriptor_from_db(&db_with_saved_model("remote", true), &secrets);
        assert_eq!(d.kind, BackendKind::Remote);
        assert!(d.vision);
        assert_eq!(d.context_size, 524288);
        let blind = resolve_descriptor_from_db(&db_with_saved_model("remote", false), &secrets);
        assert!(!blind.vision);
    }
}
