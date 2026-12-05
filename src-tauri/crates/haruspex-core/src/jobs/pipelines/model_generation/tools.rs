//! The 3D models job's own forced tools, and the parser of the spec stage's
//! call. Ports `src/lib/agent/jobs/types/model-generation/tools.ts`.
//!
//! A forced tool's schema is the contract between a prompt and a parser, so
//! both live in this folder. Each schema is the TypeScript's, string for
//! string. No registry tool backs them: a turn offers one and forces it, and
//! the loop records the call without running anything. In the window the
//! tool replies "Spec recorded."; the runner writes the file.
//!
//! Two tools for the reason the 2D job has two: a standalone run has no plan
//! to take ids from (`submit_model_spec`), a planned one does
//! (`submit_plan_model_spec`, guided planning's models stage).

use std::collections::HashSet;

use serde_json::{json, Map, Value};

use crate::jobs::specs::assets::js_trim;
use crate::tools::ToolDefinition;

use super::derive::{model_entry_of, objects};
use super::spec::{unique_id, ModelSpec};

pub const SUBMIT_MODEL_SPEC_TOOL: &str = "submit_model_spec";
pub const SUBMIT_PLAN_MODEL_SPEC_TOOL: &str = "submit_plan_model_spec";

/// What both tools reply when they run.
pub const SPEC_RECORDED: &str = "Spec recorded.";

/// The `style` property both tools share.
fn style_property() -> Value {
    json!({
        "type": "string",
        "description": "One line every model shares, e.g. \"low-poly, flat colours, chunky \
            proportions\". No subject, no camera."
    })
}

/// One model's fields, shared by both submit tools (`ENTRY_PROPERTIES`).
fn entry_properties() -> Map<String, Value> {
    let props = json!({
        "title": {
            "type": "string",
            "description": "What it is, e.g. \"Goblin\". Two or three words."
        },
        "description": {
            "type": "string",
            "description": "What it looks like: shape, parts, colours. One or two sentences."
        },
        "height_m": {
            "type": "number",
            "description": "Overall height in metres, e.g. 1.8 for a person."
        },
        "parts": {
            "type": "array",
            "items": { "type": "string" },
            "description": "Animated models only: the pivot names at its joints, as Side_Part, \
                e.g. \"Pelvis\", \"Hip_L\", \"Knee_L\", \"Foot_L\", \"Shoulder_R\", \"Hand_R\", \
                \"Neck\". Empty for a static prop."
        },
        "clips": {
            "type": "array",
            "description": "Animated models only. Empty for a static prop.",
            "items": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "e.g. \"Idle\", \"Walk\", \"Attack\"."
                    },
                    "seconds": { "type": "number", "description": "Length, 0.2 to 10." },
                    "loop": { "type": "boolean", "description": "Whether it cycles." },
                    "airborne": {
                        "type": "boolean",
                        "description": "Whether it leaves the floor on purpose (a flight, a \
                            jump). Leave it out to go by the name."
                    },
                    "action": {
                        "type": "string",
                        "description": "What happens, e.g. \"swings the club down from overhead\"."
                    }
                },
                "required": ["name", "seconds", "action"]
            }
        }
    });
    match props {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// The spec stage's tool. No `id` and no `dir`: the runner assigns both
/// ([`spec_from_submission`]).
pub fn submit_model_spec_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_MODEL_SPEC_TOOL,
        "Report the 3D models this project needs, as structured data. Call this exactly once, \
         at the end.",
        json!({
            "type": "object",
            "properties": {
                "style": style_property(),
                "entries": {
                    "type": "array",
                    "description": "One entry per distinct model.",
                    "items": {
                        "type": "object",
                        "properties": entry_properties(),
                        "required": ["title", "description", "height_m"]
                    }
                }
            },
            "required": ["style", "entries"]
        }),
    )
}

/// Guided planning's models stage: the same entries, each with the id the
/// plan already uses.
pub fn submit_plan_model_spec_tool() -> ToolDefinition {
    let mut properties = Map::new();
    properties.insert(
        "id".into(),
        json!({
            "type": "string",
            "description": "The content id the plan uses for it, copied exactly: lowercase \
                letters, digits and underscores, e.g. \"goblin\"."
        }),
    );
    properties.extend(entry_properties());
    ToolDefinition::function(
        SUBMIT_PLAN_MODEL_SPEC_TOOL,
        "Report the 3D models this plan needs, as structured data. Call this exactly once, at \
         the end. Every id must be an id the plan already names.",
        json!({
            "type": "object",
            "properties": {
                "style": style_property(),
                "entries": {
                    "type": "array",
                    "description": "One entry per distinct model. Empty when the plan needs none.",
                    "items": {
                        "type": "object",
                        "properties": properties,
                        "required": ["id", "title", "description", "height_m"]
                    }
                }
            },
            "required": ["style", "entries"]
        }),
    )
}

/// How either tool's call reads in the timeline (`displayLabel`).
pub fn display_label(args: &Value) -> String {
    let count = match args.get("entries") {
        Some(Value::Array(items)) => items.len().to_string(),
        _ => "?".to_string(),
    };
    format!("models spec: {count} model(s)")
}

/// A string field trimmed, or `""` when it is not a string.
fn str_trim(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).map(js_trim).unwrap_or("")
}

/// The submitted payload as a spec (`specFromSubmission`). Ids and folders
/// are the runner's, never the model's: a slug of each title, made unique,
/// and the folder from the id. Whatever is still wrong is left for
/// `validate_model_spec` to name.
pub fn spec_from_submission(args: &Value) -> ModelSpec {
    let mut taken = HashSet::new();
    ModelSpec {
        style: str_trim(args.get("style")).to_string(),
        entries: objects(args.get("entries"))
            .into_iter()
            .map(|e| {
                let id = unique_id(str_trim(e.get("title")), &taken);
                taken.insert(id.clone());
                model_entry_of(e, id)
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::validate::validate_model_spec;

    #[test]
    fn gives_each_entry_a_unique_id_the_runner_chose() {
        let s = spec_from_submission(&json!({
            "style": " s ",
            "entries": [
                { "title": "Crate", "description": "one", "height_m": 0.6 },
                { "title": "Crate", "description": "two", "height_m": 0.8 },
                "not an entry",
                { "id": "ignored", "description": "three", "height_m": 1 }
            ]
        }));
        assert_eq!(s.style, "s");
        let ids: Vec<(&str, &str)> = s
            .entries
            .iter()
            .map(|e| (e.id.as_str(), e.dir.as_str()))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("crate", "assets/generated/model/crate/"),
                ("crate_2", "assets/generated/model/crate_2/"),
                ("asset", "assets/generated/model/asset/"),
            ]
        );
    }

    #[test]
    fn leaves_what_is_wrong_for_validation() {
        let s = spec_from_submission(&json!({
            "style": 3,
            "entries": [{
                "title": "Knight", "height_m": 1.8,
                "clips": [{ "name": "Walk", "seconds": 1, "action": "walks" }]
            }]
        }));
        assert_eq!(s.style, "");
        assert_eq!(
            validate_model_spec(&s),
            vec!["knight: has clips but no parts for them to move."]
        );
    }

    #[test]
    fn labels_the_call_by_its_entries() {
        assert_eq!(
            display_label(&json!({ "entries": [1, 2] })),
            "models spec: 2 model(s)"
        );
        assert_eq!(display_label(&json!({})), "models spec: ? model(s)");
    }

    #[test]
    fn the_plan_tool_wants_an_id_and_the_job_tool_does_not() {
        let plan = submit_plan_model_spec_tool();
        assert_eq!(plan.function.name, SUBMIT_PLAN_MODEL_SPEC_TOOL);
        let items = &plan.function.parameters["properties"]["entries"]["items"];
        assert_eq!(
            items["required"],
            json!(["id", "title", "description", "height_m"])
        );
        assert_eq!(
            items["properties"]["clips"]["items"]["required"][2],
            "action"
        );

        let job = submit_model_spec_tool();
        let items = &job.function.parameters["properties"]["entries"]["items"];
        assert_eq!(
            items["required"],
            json!(["title", "description", "height_m"])
        );
        assert!(items["properties"].get("id").is_none());
    }
}
