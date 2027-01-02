//! The 3D models job's `type_config`, read as
//! `src/lib/agent/jobs/types/model-generation/config.ts` reads it.

use serde_json::{Map, Value};

use crate::jobs::chain_model::{parse_chain_model, ModelColumns};
use crate::jobs::pipelines::asset_generation::config::parse_model_columns;
use crate::jobs::specs::assets::js_trim;

use super::route::ModelsFrom;
use super::spec::DEFAULT_MODELS_SPEC_PATH;

/// Whether the run stops after creation for a review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelRunMode {
    Attended,
    Unattended,
}

/// Model steps per creation or animation turn.
pub const DEFAULT_STAGE_TURNS: u32 = 40;
pub const MIN_STAGE_TURNS: u32 = 10;
pub const MAX_STAGE_TURNS: u32 = 120;

/// Turns per model before it is marked "needs work".
pub const DEFAULT_ROUNDS: u32 = 3;
pub const MIN_ROUNDS: u32 = 1;
pub const MAX_ROUNDS: u32 = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct ModelGenerationConfig {
    /// The spec file, relative to the working folder. `None` is the default
    /// path.
    pub spec_path: Option<String>,
    /// What to make, when there is no spec file yet. Kept as typed, not
    /// trimmed: line breaks in a description are content.
    pub description: Option<String>,
    /// Anything unrecognised reads as attended: a malformed config must not
    /// silently make a run unattended.
    pub run_mode: ModelRunMode,
    /// The model that builds each model. `None` is the job's own.
    pub create_model: Option<ModelColumns>,
    /// The model that writes the clips. `None` is the job's own.
    pub animate_model: Option<ModelColumns>,
    /// Which models the spec this job writes has made from pictures. Not in
    /// the editor yet.
    pub models_from: ModelsFrom,
    /// Offer the creation model the code-drawn texture tool. Off by default.
    pub allow_textures: bool,
    /// Let the creation model vary colours with `kit.createNoise`. Off by
    /// default: noise suits rock and bark, and turns a creature's skin
    /// blotchy.
    pub noise_colour: bool,
    /// Iterations for one creation turn.
    pub create_turns: u32,
    /// Iterations for one animation turn.
    pub animate_turns: u32,
    /// Turns per model (and per clip set) before it is marked "needs work".
    pub rounds: u32,
    /// Use git at all. On by default.
    pub use_git: bool,
    /// A coding run to start after this job. `None` for a standalone run.
    pub coding_run: Option<Map<String, Value>>,
    /// Whether a run started by hand still starts the coding run. A chained
    /// run always does. `None` means yes.
    pub hand_off: Option<bool>,
    /// Set by a chain: the planning job's name, for the coding job's name.
    pub chain_base_name: Option<String>,
    /// Set by a chain: the coding stage's model as planning resolved it.
    pub chain_coding_model: Option<ModelColumns>,
}

/// JavaScript's `Math.round`: halves go up.
fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

/// A number rounded into `[lo, hi]`, or `fallback` for anything that is not
/// one (`intOr`).
fn int_or(v: Option<&Value>, lo: u32, hi: u32, fallback: u32) -> u32 {
    match v.and_then(Value::as_f64).filter(|n| n.is_finite()) {
        Some(n) => js_round(n).clamp(f64::from(lo), f64::from(hi)) as u32,
        None => fallback,
    }
}

/// A string trimmed, or `None` when it is blank or not a string (`text`).
fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

impl ModelGenerationConfig {
    /// Read the config. Anything that is not an object reads as an empty
    /// one, so a bad config behaves like no config.
    pub fn parse(raw: &Value) -> Self {
        let get = |key: &str| raw.as_object().and_then(|o| o.get(key));
        Self {
            spec_path: text(get("spec_path")),
            description: text(get("description"))
                .and_then(|_| get("description")?.as_str().map(String::from)),
            run_mode: match get("run_mode").and_then(Value::as_str) {
                Some("unattended") => ModelRunMode::Unattended,
                _ => ModelRunMode::Attended,
            },
            create_model: get("create_model").and_then(parse_chain_model),
            animate_model: get("animate_model").and_then(parse_chain_model),
            models_from: ModelsFrom::parse(get("models_from").and_then(Value::as_str)),
            // Opt-in: only an explicit true turns it on.
            allow_textures: get("allow_textures").and_then(Value::as_bool) == Some(true),
            noise_colour: get("noise_colour").and_then(Value::as_bool) == Some(true),
            create_turns: int_or(
                get("create_turns"),
                MIN_STAGE_TURNS,
                MAX_STAGE_TURNS,
                DEFAULT_STAGE_TURNS,
            ),
            animate_turns: int_or(
                get("animate_turns"),
                MIN_STAGE_TURNS,
                MAX_STAGE_TURNS,
                DEFAULT_STAGE_TURNS,
            ),
            rounds: int_or(get("rounds"), MIN_ROUNDS, MAX_ROUNDS, DEFAULT_ROUNDS),
            use_git: get("use_git").and_then(Value::as_bool) != Some(false),
            coding_run: get("coding_run").and_then(Value::as_object).cloned(),
            hand_off: get("hand_off").and_then(Value::as_bool),
            chain_base_name: text(get("chain_base_name")),
            chain_coding_model: parse_model_columns(get("chain_coding_model")),
        }
    }

    /// The spec path a run will use (`resolveModelsSpecPath`).
    pub fn resolve_spec_path(&self) -> &str {
        self.spec_path
            .as_deref()
            .unwrap_or(DEFAULT_MODELS_SPEC_PATH)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn cfg(json: &str) -> ModelGenerationConfig {
        ModelGenerationConfig::parse(&serde_json::from_str(json).unwrap_or(Value::Null))
    }

    fn argon() -> Value {
        json!({
            "model_remote_base_url": "http://argon",
            "model_remote_api_key": null,
            "model_remote_api_key_id": "key-argon",
            "model_remote_model_id": "argon-4",
            "model_remote_context_size": 131072,
            "model_remote_vision_supported": true,
            "model_advanced": null
        })
    }

    #[test]
    fn gives_the_defaults_for_no_config() {
        assert_eq!(
            cfg("null"),
            ModelGenerationConfig {
                spec_path: None,
                description: None,
                run_mode: ModelRunMode::Attended,
                create_model: None,
                animate_model: None,
                models_from: ModelsFrom::Code,
                allow_textures: false,
                noise_colour: false,
                create_turns: DEFAULT_STAGE_TURNS,
                animate_turns: DEFAULT_STAGE_TURNS,
                rounds: DEFAULT_ROUNDS,
                use_git: true,
                coding_run: None,
                hand_off: None,
                chain_base_name: None,
                chain_coding_model: None,
            }
        );
    }

    #[test]
    fn behaves_like_no_config_when_the_json_is_malformed() {
        assert_eq!(cfg("{ not json"), cfg("null"));
        assert_eq!(cfg("[1, 2]"), cfg("null"));
    }

    #[test]
    fn reads_an_unrecognised_run_mode_as_attended() {
        assert_eq!(
            cfg(r#"{"run_mode": "unattended"}"#).run_mode,
            ModelRunMode::Unattended
        );
        assert_eq!(
            cfg(r#"{"run_mode": "overnight"}"#).run_mode,
            ModelRunMode::Attended
        );
        assert_eq!(cfg(r#"{"run_mode": 1}"#).run_mode, ModelRunMode::Attended);
    }

    #[test]
    fn reads_what_to_make_from_pictures() {
        let from = |json| cfg(json).models_from;
        assert_eq!(
            from(r#"{"models_from": "characters"}"#),
            ModelsFrom::Characters
        );
        assert_eq!(from(r#"{"models_from": "all"}"#), ModelsFrom::All);
        assert_eq!(from(r#"{"models_from": true}"#), ModelsFrom::Code);
    }

    #[test]
    fn clamps_the_limits_and_rounds_them_to_whole_numbers() {
        let low = cfg(r#"{"create_turns": 1, "animate_turns": -5, "rounds": 0}"#);
        assert_eq!(
            [low.create_turns, low.animate_turns, low.rounds],
            [MIN_STAGE_TURNS, MIN_STAGE_TURNS, MIN_ROUNDS]
        );
        let high = cfg(r#"{"create_turns": 900, "animate_turns": 500, "rounds": 40}"#);
        assert_eq!(
            [high.create_turns, high.animate_turns, high.rounds],
            [MAX_STAGE_TURNS, MAX_STAGE_TURNS, MAX_ROUNDS]
        );
        assert_eq!(cfg(r#"{"rounds": 2.6}"#).rounds, 3);
        assert_eq!(cfg(r#"{"rounds": 2.5}"#).rounds, 3);
        assert_eq!(cfg(r#"{"rounds": "4"}"#).rounds, DEFAULT_ROUNDS);
    }

    #[test]
    fn turns_textures_and_noise_on_only_for_true_and_git_off_only_for_false() {
        assert!(!cfg(r#"{"allow_textures": "yes"}"#).allow_textures);
        assert!(cfg(r#"{"allow_textures": true}"#).allow_textures);
        assert!(!cfg(r#"{"noise_colour": 1}"#).noise_colour);
        assert!(cfg(r#"{"noise_colour": true}"#).noise_colour);
        assert!(cfg(r#"{"use_git": 0}"#).use_git);
        assert!(!cfg(r#"{"use_git": false}"#).use_git);
    }

    #[test]
    fn reads_each_stage_model_whole_and_a_half_filled_one_as_the_jobs() {
        let c = ModelGenerationConfig::parse(&json!({
            "create_model": argon(),
            "animate_model": { "model_remote_base_url": "http://x" }
        }));
        let create = c.create_model.unwrap();
        assert_eq!(create.base_url.as_deref(), Some("http://argon"));
        assert_eq!(create.api_key_id.as_deref(), Some("key-argon"));
        assert_eq!(create.model_id.as_deref(), Some("argon-4"));
        assert_eq!(create.context_size, Some(131072));
        assert_eq!(create.vision_supported, Some(true));
        assert_eq!(c.animate_model, None);
    }

    #[test]
    fn reads_a_null_url_as_the_settings_model() {
        let c = cfg(r#"{"animate_model": {"model_remote_base_url": null}}"#);
        let m = c.animate_model.unwrap();
        assert_eq!(m.base_url, None);
    }

    #[test]
    fn treats_a_blank_spec_path_or_description_as_unset() {
        let c = cfg(r#"{"spec_path": "  ", "description": " "}"#);
        assert_eq!(c.spec_path, None);
        assert_eq!(c.description, None);
        assert_eq!(c.resolve_spec_path(), DEFAULT_MODELS_SPEC_PATH);
        assert_eq!(
            cfg(r#"{"spec_path": " plan/x/models.json "}"#).resolve_spec_path(),
            "plan/x/models.json"
        );
        // A description keeps its line breaks.
        assert_eq!(
            cfg(r#"{"description": " a knight\n and a crate "}"#)
                .description
                .as_deref(),
            Some(" a knight\n and a crate ")
        );
    }

    #[test]
    fn reads_what_a_chain_wrote() {
        let c = cfg(r#"{
            "coding_run": {"plan_dir": "plan/x/"},
            "hand_off": false,
            "chain_base_name": " Arena ",
            "chain_coding_model": {"model_remote_model_id": "coder"}
        }"#);
        assert_eq!(
            c.coding_run,
            json!({ "plan_dir": "plan/x/" }).as_object().cloned()
        );
        assert_eq!(c.hand_off, Some(false));
        assert_eq!(c.chain_base_name.as_deref(), Some("Arena"));
        assert_eq!(
            c.chain_coding_model.and_then(|m| m.model_id).as_deref(),
            Some("coder")
        );
    }

    #[test]
    fn degrades_a_malformed_coding_run_to_none() {
        assert_eq!(cfg(r#"{"coding_run":[]}"#).coding_run, None);
        assert_eq!(cfg(r#"{"coding_run":"x"}"#).coding_run, None);
    }
}
