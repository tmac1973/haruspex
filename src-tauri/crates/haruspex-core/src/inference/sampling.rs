//! Model sampling profiles and reasoning effort resolution.
//!
//! Mirrors `src/lib/stores/settings/inference.ts` so Rust-side inference calls
//! apply identical temperature, top_p, top_k, min_p, and presence_penalty rules.

use serde::{Deserialize, Serialize};

use super::descriptor::{BackendDescriptor, EffortCaps};

/// Tuned built-in sampling profile families.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, ts_rs::TS)]
#[ts(export)]
pub enum SamplingFamily {
    #[serde(rename = "qwen3.5")]
    Qwen35,
    #[serde(rename = "qwen-dense-27b")]
    QwenDense27b,
    #[serde(rename = "qwen4")]
    Qwen4,
    #[serde(rename = "spark")]
    Spark,
    #[serde(rename = "gemma4")]
    Gemma4,
}

/// Resolved OpenAI-compatible sampling fields (absent fields are omitted on the wire).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct SamplingParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub top_k: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub min_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub presence_penalty: Option<f64>,
}

/// Where a turn's sampling values come from. A job chooses, in its
/// `model_advanced`; every other turn uses the profile.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SamplingSource {
    /// The app's profile: the server's published presets over the built-in
    /// family values.
    #[default]
    Profile,
    /// Send none, so the serving backend's own configuration applies.
    Server,
    /// These values as given. A blank one is not sent, and not filled in.
    Custom(SamplingParams),
}

/// Discovered preset from a `llama-toolchest` probe.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct RemoteSamplingPreset {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub top_p: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub top_k: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub min_p: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub presence_penalty: Option<f64>,
}

/// Sampling capabilities discovered from a `llama-toolchest` probe.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, ts_rs::TS)]
#[ts(export)]
pub struct RemoteSamplingCaps {
    #[serde(default)]
    pub default: SamplingParams,
    #[serde(default)]
    pub presets: Vec<RemoteSamplingPreset>,
}

/// Context for resolving sampling parameters on a single request.
#[derive(Clone, Copy, Debug, Default)]
pub struct SamplingOptions {
    pub thinking_enabled: bool,
    pub code_context: bool,
}

fn qwen_non_thinking() -> SamplingParams {
    SamplingParams {
        temperature: Some(0.7),
        top_p: Some(0.8),
        top_k: Some(20),
        min_p: Some(0.0),
        presence_penalty: Some(1.5),
    }
}

fn gemma4_profile() -> SamplingParams {
    SamplingParams {
        temperature: Some(1.0),
        top_p: Some(0.95),
        top_k: Some(64),
        min_p: None,
        presence_penalty: None,
    }
}

/// Built-in family sampling profile. Returns empty [`SamplingParams`] when
/// `family` is `None` (unrecognized remote or unrecognized local GGUF), so the
/// serving backend's own defaults apply cleanly.
pub fn builtin_sampling_params(
    family: Option<SamplingFamily>,
    opts: SamplingOptions,
) -> SamplingParams {
    let Some(family) = family else {
        return SamplingParams::default();
    };
    match family {
        SamplingFamily::Gemma4 => gemma4_profile(),
        // Spark-X2.6's card: one profile, top-k off, thinking or not.
        SamplingFamily::Spark => SamplingParams {
            temperature: Some(1.0),
            top_p: Some(0.95),
            top_k: Some(0),
            min_p: Some(0.0),
            presence_penalty: Some(0.0),
        },
        SamplingFamily::Qwen35 => {
            if !opts.thinking_enabled {
                return qwen_non_thinking();
            }
            if opts.code_context {
                SamplingParams {
                    temperature: Some(0.6),
                    top_p: Some(0.95),
                    top_k: Some(20),
                    min_p: Some(0.0),
                    presence_penalty: Some(0.0),
                }
            } else {
                SamplingParams {
                    temperature: Some(1.0),
                    top_p: Some(0.95),
                    top_k: Some(20),
                    min_p: Some(0.0),
                    presence_penalty: Some(1.5),
                }
            }
        }
        // Qwen4's card gives one thinking profile, with no numbers for code.
        SamplingFamily::Qwen4 => {
            if !opts.thinking_enabled {
                return qwen_non_thinking();
            }
            SamplingParams {
                temperature: Some(1.0),
                top_p: Some(0.95),
                top_k: Some(20),
                min_p: Some(0.0),
                presence_penalty: Some(0.0),
            }
        }
        SamplingFamily::QwenDense27b => {
            if !opts.thinking_enabled {
                return qwen_non_thinking();
            }
            SamplingParams {
                temperature: Some(if opts.code_context { 0.6 } else { 1.0 }),
                top_p: Some(0.95),
                top_k: Some(20),
                min_p: Some(0.0),
                presence_penalty: Some(0.0),
            }
        }
    }
}

/// Resolve sampling params for `descriptor`, preferring `discovered_sampling`
/// presets (from a `llama-toolchest` probe) layered over built-in profiles.
pub fn resolve_sampling_params(
    descriptor: &BackendDescriptor,
    opts: SamplingOptions,
) -> SamplingParams {
    let fallback = builtin_sampling_params(descriptor.sampling_family, opts);
    let Some(caps) = descriptor.discovered_sampling.as_ref() else {
        return fallback;
    };

    let by_name = |name: &str| caps.presets.iter().find(|p| p.name == name);
    let preset = if opts.thinking_enabled {
        if opts.code_context {
            by_name("thinking-coding").or_else(|| by_name("thinking"))
        } else {
            by_name("thinking")
        }
    } else {
        by_name("non-thinking")
    };

    SamplingParams {
        temperature: preset
            .and_then(|p| p.temperature)
            .or(caps.default.temperature)
            .or(fallback.temperature),
        top_p: preset
            .and_then(|p| p.top_p)
            .or(caps.default.top_p)
            .or(fallback.top_p),
        top_k: preset
            .and_then(|p| p.top_k)
            .or(caps.default.top_k)
            .or(fallback.top_k),
        min_p: preset
            .and_then(|p| p.min_p)
            .or(caps.default.min_p)
            .or(fallback.min_p),
        presence_penalty: preset
            .and_then(|p| p.presence_penalty)
            .or(caps.default.presence_penalty)
            .or(fallback.presence_penalty),
    }
}

/// Validate a desired effort level against `caps.levels`. Returns `None` if
/// the model does not advertise the requested level (never sends an unknown
/// level that could trigger a template 500).
pub fn resolve_effort(caps: Option<&EffortCaps>, desired: Option<&str>) -> Option<String> {
    let caps = caps?;
    let desired = desired?.trim();
    if desired.is_empty() {
        return None;
    }
    caps.levels
        .iter()
        .find(|lvl| lvl.eq_ignore_ascii_case(desired))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qwen35_profiles_match_published_cards() {
        let gen = builtin_sampling_params(
            Some(SamplingFamily::Qwen35),
            SamplingOptions {
                thinking_enabled: true,
                code_context: false,
            },
        );
        assert_eq!(gen.temperature, Some(1.0));
        assert_eq!(gen.presence_penalty, Some(1.5));

        let code = builtin_sampling_params(
            Some(SamplingFamily::Qwen35),
            SamplingOptions {
                thinking_enabled: true,
                code_context: true,
            },
        );
        assert_eq!(code.temperature, Some(0.6));
        assert_eq!(code.presence_penalty, Some(0.0));

        let non = builtin_sampling_params(
            Some(SamplingFamily::Qwen35),
            SamplingOptions {
                thinking_enabled: false,
                code_context: true,
            },
        );
        assert_eq!(non.temperature, Some(0.7));
        assert_eq!(non.top_p, Some(0.8));
        assert_eq!(non.presence_penalty, Some(1.5));
    }

    #[test]
    fn qwen_dense_27b_uses_zero_presence_penalty_when_thinking() {
        let gen = builtin_sampling_params(
            Some(SamplingFamily::QwenDense27b),
            SamplingOptions {
                thinking_enabled: true,
                code_context: false,
            },
        );
        assert_eq!(gen.temperature, Some(1.0));
        assert_eq!(gen.presence_penalty, Some(0.0));
    }

    #[test]
    fn gemma4_uses_top_k_64_and_no_presence_penalty() {
        let p = builtin_sampling_params(
            Some(SamplingFamily::Gemma4),
            SamplingOptions {
                thinking_enabled: true,
                code_context: true,
            },
        );
        assert_eq!(p.temperature, Some(1.0));
        assert_eq!(p.top_p, Some(0.95));
        assert_eq!(p.top_k, Some(64));
        assert_eq!(p.min_p, None);
        assert_eq!(p.presence_penalty, None);
    }

    #[test]
    fn unrecognized_family_yields_empty_params() {
        let p = builtin_sampling_params(
            None,
            SamplingOptions {
                thinking_enabled: true,
                code_context: false,
            },
        );
        assert_eq!(p, SamplingParams::default());
    }

    #[test]
    fn resolve_effort_rejects_unadvertised_levels() {
        let caps = EffortCaps {
            transport: "template-kwarg".into(),
            kwarg: Some("reasoning_effort".into()),
            levels: vec!["low".into(), "medium".into(), "xhigh".into()],
            model_default: Some("xhigh".into()),
            mandatory: false,
        };
        assert_eq!(
            resolve_effort(Some(&caps), Some("medium")).as_deref(),
            Some("medium")
        );
        assert_eq!(resolve_effort(Some(&caps), Some("high")), None);
        assert_eq!(resolve_effort(None, Some("medium")), None);
    }
}
