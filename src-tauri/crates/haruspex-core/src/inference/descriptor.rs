//! Backend provider descriptor resolution.
//!
//! Rust port of `src/lib/inference/descriptor.ts` — produces one self-contained
//! [`BackendDescriptor`] describing the target URL, API key, capability tier,
//! sampling family, reasoning/effort controls, and parallel slot budget.

use serde::{Deserialize, Serialize};

use crate::secrets::SecretStore;

use super::sampling::{resolve_effort, RemoteSamplingCaps, SamplingFamily};

pub const DEFAULT_LOCAL_LLAMA_URL: &str = "http://127.0.0.1:8765";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    Local,
    Remote,
    Openrouter,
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
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenRouterReasoningInfo {
    pub supported_efforts: Vec<String>,
    pub default_effort: String,
    pub mandatory: bool,
}

/// Snapshot of settings/runtime inputs needed to resolve a [`BackendDescriptor`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
    let table: &[(&str, SamplingFamily, bool, bool)] = &[
        ("qwen3827b", SamplingFamily::QwenDense27b, true, true),
        ("qwen3627b", SamplingFamily::QwenDense27b, true, false),
        ("qwen38", SamplingFamily::Qwen35, true, true),
        ("qwen36", SamplingFamily::Qwen35, true, false),
        ("qwen35", SamplingFamily::Qwen35, true, false),
        ("gemma4", SamplingFamily::Gemma4, false, false),
    ];
    for &(pat, family, qwen, has_38_effort) in table {
        if norm.contains(pat) {
            return Some(ModelTraits {
                family,
                qwen,
                effort: has_38_effort.then(qwen38_effort),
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
            let kwarg = if c.toggle.as_deref() == Some("reasoning_effort") {
                c.kwarg
                    .clone()
                    .unwrap_or_else(|| "reasoning_effort".to_string())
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
    if let Some(ov) = input
        .r#override
        .as_ref()
        .filter(|o| !o.base_url.trim().is_empty())
    {
        return resolve_override_descriptor(input, ov, secrets);
    }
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
        vision: true,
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
        lane_model: None,
    }
}

fn resolve_remote_descriptor(
    input: &ResolveDescriptorInput,
    remote_base: &str,
    secrets: Option<&dyn SecretStore>,
) -> BackendDescriptor {
    let openrouter = input.remote_backend_kind == "openrouter" || is_openrouter_url(remote_base);
    let traits = model_traits_from_id(&input.remote_model_id);
    let family = traits.as_ref().map(|t| t.family);
    let toolchest = input.remote_backend_kind == "llama-toolchest";

    let mut reasoning_mode = ReasoningMode::None;
    let mut reasoning_supported = false;
    let mut reasoning_effort: Option<EffortCaps> = None;

    if openrouter {
        if let Some(or_info) = input.openrouter_reasoning.as_ref() {
            let caps = EffortCaps {
                transport: "openrouter".into(),
                kwarg: None,
                levels: or_info.supported_efforts.clone(),
                model_default: Some(or_info.default_effort.clone()),
                mandatory: or_info.mandatory,
            };
            let effort = resolve_effort(Some(&caps), input.desired_reasoning_effort.as_deref())
                .unwrap_or_else(|| or_info.default_effort.clone());
            reasoning_supported = true;
            reasoning_mode = ReasoningMode::OpenrouterEffort {
                effort,
                mandatory: or_info.mandatory,
            };
            reasoning_effort = Some(caps);
        }
    } else if toolchest && input.remote_reasoning.is_some() {
        let caps = input.remote_reasoning.as_ref().unwrap();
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

    let kind = if openrouter {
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
    let openrouter = is_openrouter_url(&base);
    let model_id_raw = ov.model_id.as_deref().unwrap_or("").trim();
    let traits = model_traits_from_id(model_id_raw);
    let family = traits.as_ref().map(|t| t.family);
    let qwen_kwargs = !openrouter && family.is_some();

    let caps = if openrouter {
        None
    } else {
        ov.discovered.as_ref().and_then(|d| d.reasoning.as_ref())
    };
    let (reasoning_mode, reasoning_supported) = match caps {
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

    let reasoning_effort = if openrouter {
        None
    } else {
        effort_from_caps(caps, traits.as_ref())
    };

    let kind = if openrouter {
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
        lane_model: parallel.map(|_| model_id),
    }
}

/// Resolve the active [`BackendDescriptor`] directly from SQLite `app_settings`
/// (`SettingsSection::Inference` + `SettingsSection::Ui`) and the configured [`SecretStore`].
pub fn resolve_descriptor_from_db(
    db: &crate::db::Database,
    secrets: &dyn SecretStore,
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

    // Look up `remoteApiKeyId` directly or by matching `remoteBaseUrl` in `savedServers`.
    let norm_url = remote_base_url.trim_end_matches('/');
    let remote_api_key_id = get_str(backend, "remoteApiKeyId")
        .filter(|s| !s.is_empty())
        .or_else(|| {
            backend
                .and_then(|v| v.get("savedServers"))
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter().find_map(|srv| {
                        let url = srv
                            .get("url")
                            .or_else(|| srv.get("baseUrl"))
                            .and_then(|v| v.as_str())?
                            .trim_end_matches('/');
                        if !norm_url.is_empty() && url.eq_ignore_ascii_case(norm_url) {
                            srv.get("apiKeyId")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .map(|s| s.to_string())
                        } else {
                            None
                        }
                    })
                })
        });

    let remote_reasoning = backend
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
    let context_size = backend
        .and_then(|v| v.get("remoteContextSize"))
        .and_then(|v| v.as_u64())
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
    let desired_reasoning_effort =
        get_str(inf_section.as_ref(), "reasoningEffort").filter(|s| !s.is_empty());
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
        context_size,
        local_parallel_slots,
        lean_mode,
        desired_reasoning_effort,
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
}
