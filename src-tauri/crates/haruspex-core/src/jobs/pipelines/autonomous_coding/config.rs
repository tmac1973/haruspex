//! The `type_config` of an autonomous-coding job. Mirrors `config.ts`.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SigningFallback {
    /// Commit with signing off when signing fails.
    Unsigned,
    /// Never commit unsigned: the work stays in the working tree.
    Skip,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodingConfig {
    /// The folder of plan files, relative to the working folder.
    pub plan_dir: Option<String>,
    pub signing_fallback: Option<SigningFallback>,
    /// Start a new branch for the run. `None` is yes.
    pub create_branch: Option<bool>,
    /// Use git at all. `None` is yes.
    pub use_git: Option<bool>,
    /// What a planning review found and did not fix, for preflight to settle.
    pub open_findings: Vec<String>,
    /// The asset spec a chained asset run wrote.
    pub asset_spec_path: Option<String>,
    /// Spec ids the asset run could not produce.
    pub missing_assets: Vec<String>,
    pub models_spec_path: Option<String>,
    pub missing_models: Vec<String>,
    /// Offer web search to preflight. `None` is yes.
    pub web_research: Option<bool>,
    /// Settle every decision in preflight without asking. `None` is no.
    pub mute_preflight: Option<bool>,
    /// Tool rounds one coding turn may take, 50 to 600. `None` is 200.
    pub max_turns: Option<u32>,
    /// A confined run: project tools only, every command sandboxed.
    pub confined: Option<bool>,
    /// Write the project's README at the end. `None` is yes; a GitHub fix
    /// turns it off, so its pull request holds only the fix.
    pub write_readme: Option<bool>,
}

pub const DEFAULT_MAX_TURNS: u32 = 200;
pub const MIN_MAX_TURNS: u32 = 50;
pub const MAX_MAX_TURNS: u32 = 600;

fn text_list(raw: &Value, key: &str) -> Vec<String> {
    raw.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .collect()
}

fn trimmed(raw: &Value, key: &str) -> Option<String> {
    raw.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Read a job's `type_config`. Anything of the wrong type is as if absent.
pub fn parse_config(raw: &Value) -> CodingConfig {
    let flag = |key: &str| raw.get(key).and_then(Value::as_bool);
    CodingConfig {
        plan_dir: raw
            .get("plan_dir")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from),
        signing_fallback: match raw.get("signing_fallback").and_then(Value::as_str) {
            Some("skip") => Some(SigningFallback::Skip),
            Some("unsigned") => Some(SigningFallback::Unsigned),
            _ => None,
        },
        create_branch: flag("create_branch"),
        use_git: flag("use_git"),
        open_findings: text_list(raw, "open_findings"),
        asset_spec_path: trimmed(raw, "asset_spec_path"),
        missing_assets: text_list(raw, "missing_assets"),
        models_spec_path: trimmed(raw, "models_spec_path"),
        missing_models: text_list(raw, "missing_models"),
        web_research: flag("web_research"),
        mute_preflight: flag("mute_preflight"),
        max_turns: raw
            .get("max_turns")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite())
            .map(|n| {
                (n.round() as i64).clamp(i64::from(MIN_MAX_TURNS), i64::from(MAX_MAX_TURNS)) as u32
            }),
        confined: flag("confined"),
        write_readme: flag("write_readme"),
    }
}

/// The plan folder with a slash at its end, for building paths.
pub fn normalize_plan_dir(dir: &str) -> String {
    let d = dir.trim();
    if d.ends_with('/') {
        d.to_string()
    } else {
        format!("{d}/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nothing_stored_gives_every_default() {
        assert_eq!(parse_config(&Value::Null), CodingConfig::default());
        assert_eq!(parse_config(&json!([1, 2])), CodingConfig::default());
    }

    #[test]
    fn each_field_is_read_and_a_wrong_type_is_as_if_absent() {
        let cfg = parse_config(&json!({
            "plan_dir": "plan/x",
            "signing_fallback": "skip",
            "create_branch": false,
            "use_git": "no",
            "open_findings": ["one", " ", 3, "two"],
            "asset_spec_path": "  assets/spec.json ",
            "missing_assets": ["sword"],
            "models_spec_path": "",
            "missing_models": "none",
            "web_research": false,
            "mute_preflight": true,
            "max_turns": 120.4,
            "confined": true
        }));
        assert_eq!(cfg.plan_dir.as_deref(), Some("plan/x"));
        assert_eq!(cfg.signing_fallback, Some(SigningFallback::Skip));
        assert_eq!(cfg.create_branch, Some(false));
        assert_eq!(cfg.use_git, None);
        assert_eq!(cfg.open_findings, vec!["one", "two"]);
        assert_eq!(cfg.asset_spec_path.as_deref(), Some("assets/spec.json"));
        assert_eq!(cfg.missing_assets, vec!["sword"]);
        assert_eq!(cfg.models_spec_path, None);
        assert!(cfg.missing_models.is_empty());
        assert_eq!(cfg.web_research, Some(false));
        assert_eq!(cfg.mute_preflight, Some(true));
        assert_eq!(cfg.max_turns, Some(120));
        assert_eq!(cfg.confined, Some(true));
    }

    #[test]
    fn an_empty_plan_dir_and_an_unknown_fallback_are_absent() {
        let cfg = parse_config(&json!({ "plan_dir": "", "signing_fallback": "maybe" }));
        assert_eq!(cfg.plan_dir, None);
        assert_eq!(cfg.signing_fallback, None);
    }

    #[test]
    fn max_turns_is_held_between_fifty_and_six_hundred() {
        let turns = |n: Value| parse_config(&json!({ "max_turns": n })).max_turns;
        assert_eq!(turns(json!(10)), Some(50));
        assert_eq!(turns(json!(5000)), Some(600));
        assert_eq!(turns(json!("200")), None);
    }

    #[test]
    fn the_plan_dir_always_ends_in_one_slash() {
        assert_eq!(normalize_plan_dir(" plan/x "), "plan/x/");
        assert_eq!(normalize_plan_dir("plan/x/"), "plan/x/");
    }
}
