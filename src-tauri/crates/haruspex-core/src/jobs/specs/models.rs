//! The 3D models spec guided planning writes from a finished plan.
//!
//! The plan's models stage ends with a `submit_plan_model_spec` call. This
//! module turns that call's arguments into the models spec's text: it
//! derives the spec, checks it, and renders it exactly as the window does.
//!
//! The tool, the derivation, the check and the rendering are the 3D models
//! job's own (`tools`, `derive`, `validate` and `write` in
//! `jobs::pipelines::model_generation`), so a plan's spec and a job's cannot
//! drift apart. This module keeps the summary guided planning's overview
//! lists.

use serde_json::Value;

use crate::jobs::pipelines::model_generation::derive::derive_plan_model_spec as derive_spec;
use crate::jobs::pipelines::model_generation::validate::validate_model_spec;
use crate::jobs::pipelines::model_generation::write::render_model_spec;

pub use crate::jobs::pipelines::model_generation::route::ModelsFrom;
pub use crate::jobs::pipelines::model_generation::spec::{MAX_ENTRIES, RIG_PARTS_LINES};
pub use crate::jobs::pipelines::model_generation::tools::{
    submit_plan_model_spec_tool, SUBMIT_PLAN_MODEL_SPEC_TOOL,
};

/// One model, as the overview's table lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelSummary {
    pub id: String,
    pub height_m: f64,
    /// Clip names, in order.
    pub clips: Vec<String>,
}

/// What a submitted list makes.
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedModelSpec {
    pub entries: Vec<ModelSummary>,
    /// Ids rejected for an unusable shape (derivePlanModelSpec's `rejected`).
    pub rejected: Vec<String>,
    /// `validateModelSpec`'s problems; empty when valid. Empty too when there are no entries.
    pub problems: Vec<String>,
    /// The file text `renderModelSpec` writes; meaningful only when there are entries and no
    /// problems.
    pub rendered: String,
}

/// A spec from guided planning's models stage, checked and rendered.
///
/// The ids are the plan's, so they are checked rather than slugified. A refused
/// id, or a second entry with the same id, goes to `rejected` instead. Every model
/// is made in code: planning has no choice of its own yet.
pub fn derive_plan_model_spec(payload: &Value) -> DerivedModelSpec {
    let derived = derive_spec(payload, ModelsFrom::Code);
    let spec = derived.spec;
    let problems = if spec.entries.is_empty() {
        Vec::new()
    } else {
        validate_model_spec(&spec)
    };
    DerivedModelSpec {
        entries: spec
            .entries
            .iter()
            .map(|e| ModelSummary {
                id: e.id.clone(),
                height_m: e.height_m,
                clips: e.clips.iter().map(|c| c.name.clone()).collect(),
            })
            .collect(),
        rejected: derived.rejected,
        problems,
        rendered: render_model_spec(&spec),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    #[test]
    fn keeps_the_plans_ids_and_gives_each_its_folder() {
        let d = derive_plan_model_spec(&json!({
            "style": " low-poly ",
            "entries": [{
                "id": "goblin",
                "title": "Goblin",
                "description": "Green.",
                "height_m": 1.1,
                "parts": ["Hip_L"],
                "clips": [{ "name": "Walk", "seconds": 1, "action": "walks" }]
            }]
        }));
        assert!(d.rejected.is_empty());
        assert!(d.problems.is_empty());
        assert_eq!(
            d.entries,
            vec![ModelSummary {
                id: "goblin".to_string(),
                height_m: 1.1,
                clips: vec!["Walk".to_string()],
            }]
        );
        assert!(d.rendered.contains("\"style\": \"low-poly\""));
        assert!(d
            .rendered
            .contains("\"dir\": \"assets/generated/model/goblin/\""));
        // A clip named Walk loops unless told otherwise.
        assert!(d.rendered.contains("\"loop\": true"));
    }

    #[test]
    fn rejects_an_id_it_would_have_to_change_and_a_duplicate() {
        let e = json!({ "title": "X", "description": "x", "height_m": 1 });
        let with = |id: &str| {
            let mut v = e.clone();
            v["id"] = json!(id);
            v
        };
        let d = derive_plan_model_spec(&json!({
            "entries": [with("Big Crate"), with("crate"), with("crate"), e]
        }));
        let ids: Vec<&str> = d.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["crate"]);
        assert_eq!(
            d.rejected,
            vec!["Big Crate", "crate", "(an entry with no id)"]
        );
    }

    #[test]
    fn reads_anything_but_a_list_of_entries_as_none() {
        let d = derive_plan_model_spec(&json!({ "entries": "[{\"id\":\"a\"}]" }));
        assert!(d.entries.is_empty());
        // No entries is not a problem here; the caller decides what none means.
        assert!(d.problems.is_empty());
    }

    #[test]
    fn drops_non_objects_and_blank_parts() {
        let d = derive_plan_model_spec(&json!({
            "style": "s",
            "entries": [1, null, {
                "id": "rock", "title": "Rock", "height_m": "2",
                "parts": [" ", "Lid", 3],
                "clips": [{ "name": "Open", "seconds": "0.5", "action": "opens" }, "x"]
            }]
        }));
        assert_eq!(d.entries.len(), 1);
        assert_eq!(d.entries[0].height_m, 2.0);
        assert!(d.problems.is_empty(), "{:?}", d.problems);
        assert!(d
            .rendered
            .contains("\"parts\": [\n        \"Lid\"\n      ]"));
        assert!(d.rendered.contains("\"seconds\": 0.5"));
    }

    #[test]
    fn reports_problems_for_a_bad_entry() {
        let d = derive_plan_model_spec(&json!({
            "style": "s",
            "entries": [{ "id": "imp", "height_m": 0, "clips": [{ "name": "Idle" }] }]
        }));
        assert_eq!(
            d.problems,
            vec![
                "imp: height_m must be between 0.05 and 50 metres.",
                "imp: clip \"Idle\" must last between 0.2 and 10 seconds.",
                "imp: has clips but no parts for them to move.",
            ]
        );
    }

    #[test]
    fn renders_a_moving_model_and_a_static_prop_exactly() {
        let d = derive_plan_model_spec(&json!({
            "style": "low-poly",
            "entries": [
                {
                    "id": "imp",
                    "title": "Imp",
                    "description": "A small red imp.",
                    "height_m": 1.8,
                    "parts": ["Pelvis", "Wing_L"],
                    "clips": [
                        { "name": "Fly", "seconds": 2, "airborne": true, "action": "flaps" },
                        {
                            "name": "Bite",
                            "seconds": 0.5,
                            "loop": false,
                            "action": "snaps \"hard\""
                        }
                    ]
                },
                {
                    "id": "crate",
                    "title": "Crate",
                    "description": "A wooden crate.",
                    "height_m": 1
                }
            ]
        }));
        assert!(d.problems.is_empty(), "{:?}", d.problems);
        let expected = r#"{
  "version": 1,
  "style": "low-poly",
  "entries": [
    {
      "id": "imp",
      "title": "Imp",
      "description": "A small red imp.",
      "height_m": 1.8,
      "parts": [
        "Pelvis",
        "Wing_L"
      ],
      "clips": [
        {
          "name": "Fly",
          "seconds": 2,
          "loop": true,
          "airborne": true,
          "action": "flaps"
        },
        {
          "name": "Bite",
          "seconds": 0.5,
          "loop": false,
          "action": "snaps \"hard\""
        }
      ],
      "dir": "assets/generated/model/imp/"
    },
    {
      "id": "crate",
      "title": "Crate",
      "description": "A wooden crate.",
      "height_m": 1,
      "parts": [],
      "clips": [],
      "dir": "assets/generated/model/crate/"
    }
  ]
}
"#;
        assert_eq!(d.rendered, expected);
    }

    #[test]
    fn renders_no_entries_as_an_empty_list() {
        let d = derive_plan_model_spec(&json!({ "style": "s", "entries": [] }));
        assert_eq!(
            d.rendered,
            "{\n  \"version\": 1,\n  \"style\": \"s\",\n  \"entries\": []\n}\n"
        );
    }

    #[test]
    fn offers_the_plan_tool_with_an_id() {
        let tool = submit_plan_model_spec_tool(ModelsFrom::Code);
        assert_eq!(tool.function.name, SUBMIT_PLAN_MODEL_SPEC_TOOL);
        let items = &tool.function.parameters["properties"]["entries"]["items"];
        assert_eq!(
            items["required"],
            json!(["id", "title", "description", "height_m"])
        );
        assert_eq!(
            items["properties"]["clips"]["items"]["required"][2],
            "action"
        );
    }

    #[test]
    fn lists_both_rigs_in_the_parts_rule() {
        assert_eq!(RIG_PARTS_LINES.len(), 6);
        assert!(RIG_PARTS_LINES[1].ends_with("Knee_R, Foot_R."));
        assert!(RIG_PARTS_LINES[3].ends_with("Knee_HR, Foot_HR."));
    }
}
