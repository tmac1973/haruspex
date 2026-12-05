//! The asset job's `type_config`, read as
//! `src/lib/agent/jobs/types/asset-generation/config.ts` reads it.

use serde_json::{Map, Value};

use super::spec::DEFAULT_SPEC_PATH;
use crate::jobs::chain_model::ModelColumns;

pub use crate::image_ops::profile::MAX_GENERATION_EDGE;

/// Which checkpoints the run stops at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetRunMode {
    Attended,
    /// Accepts the style anchor without asking.
    Unattended,
}

impl AssetRunMode {
    /// The name the job editor shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Attended => "Attended",
            Self::Unattended => "Unattended",
        }
    }
}

pub const DEFAULT_MAX_ATTEMPTS: u32 = 3;
pub const DEFAULT_ANCHOR_ATTEMPTS: u32 = 5;
pub const DEFAULT_CONCURRENCY: u32 = 1;
/// On by default. It only runs when the job's model can see.
pub const DEFAULT_VISION_JUDGE: bool = true;
/// 64, not 32: on Ming-Image sheets, characters, vehicles and buildings turn
/// to mush at 32. 32 stays available per spec and per entry.
pub const DEFAULT_TARGET_SIZE: u32 = 64;
/// Tiles drawn per code-drawn texture, unless the job says otherwise.
pub const DEFAULT_TEXTURE_VARIANTS: u32 = 4;
pub const MAX_TEXTURE_VARIANTS: u32 = 8;
pub const MIN_TARGET_SIZE: u32 = 8;
pub const MAX_TARGET_SIZE: u32 = 512;

#[derive(Clone, Debug, PartialEq)]
pub struct AssetGenerationConfig {
    /// The spec file, relative to the working folder. `None` is the default path.
    pub spec_path: Option<String>,
    /// What to make, when there is no spec file yet.
    pub description: Option<String>,
    /// Anything unrecognised reads as attended: a malformed config must not
    /// make a run unattended.
    pub run_mode: AssetRunMode,
    /// Output edge in pixels, a power of two in 8-512.
    pub target_size: Option<u32>,
    /// Per-entry generation retries.
    pub max_attempts: Option<u32>,
    /// How many times the style anchor may be made again. Apart from
    /// `max_attempts` on purpose.
    pub anchor_attempts: Option<u32>,
    /// Requests to the image backend at once.
    pub concurrency: Option<u32>,
    /// Score each asset against the anchor with a vision model.
    pub vision_judge: Option<bool>,
    pub use_git: Option<bool>,
    /// Draw textures in code from a recipe. `None` (an older job) means no.
    pub code_textures: Option<bool>,
    /// Tiles per code-drawn texture, 1 to 8.
    pub texture_variants: Option<u32>,
    /// A coding run to start after this job. `None` for a standalone run.
    pub coding_run: Option<Map<String, Value>>,
    /// Whether a run started by hand still starts the coding run. `None` means yes.
    pub hand_off: Option<bool>,
    /// Set by a chain: the planning job's name, for the coding job's name.
    pub chain_base_name: Option<String>,
    /// Set by a chain: the coding stage's model as planning resolved it.
    /// All-empty columns are valid and mean the Settings model.
    pub chain_coding_model: Option<ModelColumns>,
    /// Set by a chain: a job to start instead of the coding run.
    pub chain_next_job_id: Option<i64>,
}

/// JavaScript's `Math.round`: halves go up.
fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

/// A number rounded into `[lo, hi]`, or `None` for anything that is not one.
fn optional_int(v: Option<&Value>, lo: u32, hi: u32) -> Option<u32> {
    let n = v?.as_f64().filter(|n| n.is_finite())?;
    Some(js_round(n).clamp(lo as f64, hi as f64) as u32)
}

fn optional_bool(v: Option<&Value>) -> Option<bool> {
    v.and_then(Value::as_bool)
}

/// The nearest power of two, clamped. A hand-edited 30 becomes 32.
fn clamp_power_of_two(v: Option<&Value>) -> Option<u32> {
    let n = optional_int(v, MIN_TARGET_SIZE, MAX_TARGET_SIZE)?;
    let exp = js_round((n as f64).log2());
    Some(
        2f64.powf(exp)
            .clamp(MIN_TARGET_SIZE as f64, MAX_TARGET_SIZE as f64) as u32,
    )
}

fn non_empty_or_none(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Resolved model columns handed from one stage to the next
/// (`parseModelColumns`). Unlike an override (`parse_chain_model`), all-empty
/// is valid: it is the Settings model. `None` only when absent or not an object.
pub fn parse_model_columns(raw: Option<&Value>) -> Option<ModelColumns> {
    let r = raw?.as_object()?;
    Some(ModelColumns {
        base_url: non_empty_or_none(r.get("model_remote_base_url")),
        api_key: non_empty_or_none(r.get("model_remote_api_key")),
        api_key_id: non_empty_or_none(r.get("model_remote_api_key_id")),
        model_id: non_empty_or_none(r.get("model_remote_model_id")),
        context_size: r
            .get("model_remote_context_size")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n > 0.0)
            .map(|n| n as i64),
        vision_supported: r
            .get("model_remote_vision_supported")
            .and_then(Value::as_bool),
        advanced: non_empty_or_none(r.get("model_advanced")),
    })
}

impl AssetGenerationConfig {
    /// Read the config. Anything that is not an object reads as an empty one.
    pub fn parse(raw: &Value) -> Self {
        let get = |key: &str| raw.get(key);
        let trimmed = |key: &str| {
            get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        };
        Self {
            spec_path: trimmed("spec_path"),
            description: get("description")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(String::from),
            run_mode: match get("run_mode").and_then(Value::as_str) {
                Some("unattended") => AssetRunMode::Unattended,
                _ => AssetRunMode::Attended,
            },
            target_size: clamp_power_of_two(get("target_size")),
            max_attempts: optional_int(get("max_attempts"), 1, 10),
            anchor_attempts: optional_int(get("anchor_attempts"), 1, 10),
            concurrency: optional_int(get("concurrency"), 1, 8),
            vision_judge: optional_bool(get("vision_judge")),
            use_git: optional_bool(get("use_git")),
            code_textures: optional_bool(get("code_textures")),
            texture_variants: optional_int(get("texture_variants"), 1, MAX_TEXTURE_VARIANTS),
            coding_run: get("coding_run").and_then(Value::as_object).cloned(),
            hand_off: optional_bool(get("hand_off")),
            chain_base_name: trimmed("chain_base_name"),
            chain_coding_model: parse_model_columns(get("chain_coding_model")),
            chain_next_job_id: get("chain_next_job_id")
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite() && n.fract() == 0.0 && *n > 0.0)
                .map(|n| n as i64),
        }
    }

    /// The spec path a run will use.
    pub fn resolve_spec_path(&self) -> &str {
        self.spec_path.as_deref().unwrap_or(DEFAULT_SPEC_PATH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(json: &str) -> AssetGenerationConfig {
        AssetGenerationConfig::parse(&serde_json::from_str(json).unwrap_or(Value::Null))
    }

    #[test]
    fn is_all_unset_from_an_empty_config() {
        let c = cfg("{}");
        assert_eq!(c.spec_path, None);
        assert_eq!(c.description, None);
        assert_eq!(c.target_size, None);
        assert_eq!(c.max_attempts, None);
        assert_eq!(c.anchor_attempts, None);
        assert_eq!(c.concurrency, None);
        assert_eq!(c.vision_judge, None);
        assert_eq!(c.use_git, None);
        assert_eq!(c.coding_run, None);
        // An older job never chose code textures; it keeps the image model.
        assert_eq!(c.code_textures, None);
        assert_eq!(c.texture_variants, None);
    }

    #[test]
    fn clamps_tile_variants_to_1_to_8() {
        assert_eq!(cfg(r#"{"texture_variants": 0}"#).texture_variants, Some(1));
        assert_eq!(cfg(r#"{"texture_variants": 20}"#).texture_variants, Some(8));
        assert_eq!(cfg(r#"{"code_textures": true}"#).code_textures, Some(true));
    }

    #[test]
    fn behaves_like_no_config_when_the_json_is_malformed() {
        assert_eq!(cfg("{ not json").run_mode, AssetRunMode::Attended);
    }

    #[test]
    fn falls_back_to_the_conventional_spec_path() {
        assert_eq!(cfg("{}").resolve_spec_path(), DEFAULT_SPEC_PATH);
        assert_eq!(
            cfg(r#"{"spec_path":"art/spec.json"}"#).resolve_spec_path(),
            "art/spec.json"
        );
    }

    #[test]
    fn run_mode_round_trips_both_modes() {
        assert_eq!(
            cfg(r#"{"run_mode":"unattended"}"#).run_mode,
            AssetRunMode::Unattended
        );
        assert_eq!(
            cfg(r#"{"run_mode":"attended"}"#).run_mode,
            AssetRunMode::Attended
        );
    }

    #[test]
    fn run_mode_reads_anything_unrecognised_as_attended() {
        for raw in [r#"{"run_mode":"yolo"}"#, r#"{"run_mode":true}"#, "{}"] {
            assert_eq!(cfg(raw).run_mode, AssetRunMode::Attended);
        }
    }

    #[test]
    fn target_size_clamps_a_hand_edited_value_to_the_nearest_power_of_two() {
        assert_eq!(cfg(r#"{"target_size":30}"#).target_size, Some(32));
        assert_eq!(cfg(r#"{"target_size":100}"#).target_size, Some(128));
    }

    #[test]
    fn target_size_clamps_to_the_permitted_range() {
        assert_eq!(
            cfg(r#"{"target_size":1}"#).target_size,
            Some(MIN_TARGET_SIZE)
        );
        assert_eq!(
            cfg(r#"{"target_size":99999}"#).target_size,
            Some(MAX_TARGET_SIZE)
        );
    }

    #[test]
    fn target_size_leaves_a_power_of_two_alone() {
        let json = format!(r#"{{"target_size":{DEFAULT_TARGET_SIZE}}}"#);
        assert_eq!(cfg(&json).target_size, Some(DEFAULT_TARGET_SIZE));
    }

    #[test]
    fn target_size_ignores_a_non_number() {
        assert_eq!(cfg(r#"{"target_size":"big"}"#).target_size, None);
    }

    #[test]
    fn attempt_budgets_are_independent_of_one_another() {
        let c = cfg(r#"{"max_attempts":9}"#);
        assert_eq!(c.max_attempts, Some(9));
        assert_eq!(c.anchor_attempts, None);
        let d = cfg(r#"{"anchor_attempts":2}"#);
        assert_eq!(d.anchor_attempts, Some(2));
        assert_eq!(d.max_attempts, None);
    }

    #[test]
    fn attempt_budgets_clamp_at_each_end() {
        assert_eq!(cfg(r#"{"max_attempts":0}"#).max_attempts, Some(1));
        assert_eq!(cfg(r#"{"max_attempts":50}"#).max_attempts, Some(10));
        assert_eq!(cfg(r#"{"anchor_attempts":0}"#).anchor_attempts, Some(1));
        assert_eq!(cfg(r#"{"anchor_attempts":50}"#).anchor_attempts, Some(10));
    }

    #[test]
    fn concurrency_clamps_to_something_a_single_gpu_can_survive() {
        assert_eq!(cfg(r#"{"concurrency":0}"#).concurrency, Some(1));
        assert_eq!(cfg(r#"{"concurrency":99}"#).concurrency, Some(8));
    }

    #[test]
    fn booleans_read_a_non_boolean_as_unset() {
        assert_eq!(cfg(r#"{"vision_judge":"yes"}"#).vision_judge, None);
        assert_eq!(cfg(r#"{"use_git":1}"#).use_git, None);
    }

    #[test]
    fn booleans_round_trip_both_values() {
        assert_eq!(cfg(r#"{"vision_judge":false}"#).vision_judge, Some(false));
        assert_eq!(cfg(r#"{"use_git":true}"#).use_git, Some(true));
    }

    #[test]
    fn coding_run_carries_a_nested_object_through() {
        let c = cfg(r#"{"coding_run":{"plan_dir":"plan/x/"}}"#);
        let run = c.coding_run.unwrap();
        assert_eq!(run.get("plan_dir"), Some(&Value::from("plan/x/")));
        assert_eq!(run.len(), 1);
    }

    #[test]
    fn coding_run_degrades_a_malformed_value_to_none() {
        for raw in [
            r#"{"coding_run":"nonsense"}"#,
            r#"{"coding_run":[]}"#,
            r#"{"coding_run":null}"#,
        ] {
            assert_eq!(cfg(raw).coding_run, None);
        }
    }

    #[test]
    fn hand_off_is_unset_when_absent() {
        assert_eq!(AssetGenerationConfig::parse(&Value::Null).hand_off, None);
    }

    #[test]
    fn hand_off_keeps_an_explicit_choice() {
        assert_eq!(cfg(r#"{"hand_off":false}"#).hand_off, Some(false));
        assert_eq!(cfg(r#"{"hand_off":true}"#).hand_off, Some(true));
    }

    #[test]
    fn chain_next_job_id_reads_a_job_id() {
        assert_eq!(
            cfg(r#"{"chain_next_job_id":42}"#).chain_next_job_id,
            Some(42)
        );
    }

    #[test]
    fn chain_next_job_id_is_unset_for_anything_but_a_positive_whole_number() {
        for raw in [
            "{}",
            r#"{"chain_next_job_id":"42"}"#,
            r#"{"chain_next_job_id":0}"#,
            r#"{"chain_next_job_id":1.5}"#,
        ] {
            assert_eq!(cfg(raw).chain_next_job_id, None);
        }
    }

    #[test]
    fn chain_coding_model_keeps_all_empty_columns() {
        // Unlike a stage override, all-empty columns are the Settings model.
        let c = cfg(r#"{"chain_coding_model":{"model_remote_base_url":null}}"#);
        assert_eq!(c.chain_coding_model, Some(ModelColumns::default()));
        assert_eq!(cfg(r#"{"chain_coding_model":[]}"#).chain_coding_model, None);
    }
}
