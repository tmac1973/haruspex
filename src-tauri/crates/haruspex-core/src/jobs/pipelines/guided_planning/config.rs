//! A guided planning job's settings, read as
//! `src/lib/agent/jobs/types/guided-planning/config.ts` reads them.

use serde_json::Value;

use super::checks::slugify;
use crate::jobs::chain_model::{parse_chain_model, ModelColumns};

/// Who is at the keyboard, and what happens after the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// A person answers the interview and approves each stage.
    Attended,
    /// As attended up to the outline, then no questions and no last approval.
    UnattendedPlan,
    /// As `UnattendedPlan`, and a coding job starts on the finished plan.
    UnattendedChain,
}

impl RunMode {
    /// The name the job editor shows, as step outputs quote it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Attended => "Attended",
            Self::UnattendedPlan => "Unattended plan",
            Self::UnattendedChain => "Unattended plan + code",
        }
    }
}

/// How hard the finished plan is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verification {
    /// Review and revise until clean, up to the round limit.
    Full,
    /// One review and one revision, not read again.
    Lite,
    /// No review.
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub initial_description: Option<String>,
    pub plan_output_dir: Option<String>,
    pub verification: Verification,
    pub web_research: bool,
    pub use_git: bool,
    pub generate_assets: bool,
    pub generate_models: bool,
    pub run_mode: RunMode,
    pub planning_skill: Option<String>,
    pub overview_only: bool,
    /// The chained coding job's model (`chain_models.coding`); `None` is this job's.
    pub chain_coding: Option<ModelColumns>,
    /// The chained asset job's model (`chain_models.assets`).
    pub chain_assets: Option<ModelColumns>,
    /// The 3D job's creation and animation models (`chain_models.models_create`,
    /// `chain_models.models_animate`), passed to that job.
    pub chain_models_create: Option<ModelColumns>,
    pub chain_models_animate: Option<ModelColumns>,
    /// The chained coding job's tool rounds a turn (`coding_run.max_turns`),
    /// passed on unclamped: the coding job's own parser clamps it.
    pub coding_max_turns: Option<i64>,
}

impl Config {
    pub fn parse(raw: &Value) -> Self {
        let text = |key: &str| {
            raw.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from)
        };
        let is_true = |key: &str| raw.get(key).and_then(Value::as_bool) == Some(true);
        let not_false = |key: &str| raw.get(key).and_then(Value::as_bool) != Some(false);
        let run_mode = match raw.get("run_mode").and_then(Value::as_str) {
            Some("unattended_plan") => RunMode::UnattendedPlan,
            Some("unattended_chain") => RunMode::UnattendedChain,
            _ => RunMode::Attended,
        };
        let verification = match raw.get("verification").and_then(Value::as_str) {
            Some("full") => Verification::Full,
            Some("lite") => Verification::Lite,
            Some("skip") => Verification::Skip,
            // Jobs saved before there were three modes.
            _ if is_true("skip_verification") => Verification::Skip,
            _ => Verification::Full,
        };
        // A chain hands the plan to a coding run with nobody reading it
        // first, so it is never left wholly unchecked.
        let verification = match (run_mode, verification) {
            (RunMode::UnattendedChain, Verification::Skip) => Verification::Lite,
            (_, v) => v,
        };
        Self {
            initial_description: text("initial_description"),
            plan_output_dir: text("plan_output_dir"),
            verification,
            web_research: not_false("web_research"),
            use_git: not_false("use_git"),
            generate_assets: is_true("generate_assets"),
            generate_models: is_true("generate_models"),
            run_mode,
            planning_skill: text("planning_skill")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            overview_only: is_true("overview_only"),
            chain_coding: raw
                .pointer("/chain_models/coding")
                .and_then(parse_chain_model),
            chain_assets: raw
                .pointer("/chain_models/assets")
                .and_then(parse_chain_model),
            chain_models_create: raw
                .pointer("/chain_models/models_create")
                .and_then(parse_chain_model),
            chain_models_animate: raw
                .pointer("/chain_models/models_animate")
                .and_then(parse_chain_model),
            coding_max_turns: raw
                .pointer("/coding_run/max_turns")
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite())
                .map(|n| n.round() as i64),
        }
    }

    /// The folder the plan is written to, relative to the working folder and
    /// ending in a slash: the configured one, or `plan/<job name>/`.
    pub fn output_dir(&self, job_name: &str) -> String {
        let configured = self.plan_output_dir.as_deref().map(str::trim).unwrap_or("");
        if !configured.is_empty() {
            return configured.to_string();
        }
        match slugify(job_name) {
            slug if slug.is_empty() => "plan/plan/".into(),
            slug => format!("plan/{slug}/"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_empty_config_is_an_attended_fully_verified_plan() {
        let cfg = Config::parse(&Value::Null);
        assert_eq!(cfg.run_mode, RunMode::Attended);
        assert_eq!(cfg.verification, Verification::Full);
        assert!(cfg.web_research && cfg.use_git);
        assert!(!cfg.generate_assets && !cfg.generate_models && !cfg.overview_only);
        assert_eq!(cfg.initial_description, None);
        assert_eq!(cfg.planning_skill, None);
    }

    #[test]
    fn the_old_skip_flag_still_turns_verification_off() {
        let cfg = Config::parse(&json!({ "skip_verification": true }));
        assert_eq!(cfg.verification, Verification::Skip);
        let named = Config::parse(&json!({ "skip_verification": true, "verification": "lite" }));
        assert_eq!(named.verification, Verification::Lite);
    }

    #[test]
    fn a_chain_is_never_left_unverified() {
        let cfg = Config::parse(&json!({ "run_mode": "unattended_chain", "verification": "skip" }));
        assert_eq!(cfg.verification, Verification::Lite);
        let plan = Config::parse(&json!({ "run_mode": "unattended_plan", "verification": "skip" }));
        assert_eq!(plan.verification, Verification::Skip);
    }

    #[test]
    fn the_plan_folder_comes_from_the_config_or_the_job_name() {
        let named = Config::parse(&json!({ "plan_output_dir": " docs/plan/ " }));
        assert_eq!(named.output_dir("Anything"), "docs/plan/");
        let cfg = Config::parse(&Value::Null);
        assert_eq!(cfg.output_dir("My App: v2!"), "plan/my-app-v2/");
        assert_eq!(cfg.output_dir("—"), "plan/plan/");
    }
}
