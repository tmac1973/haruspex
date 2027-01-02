//! A models spec from what a model submitted.
//!
//! Two sources, as for the 2D spec: the models job's own spec stage, which
//! has no plan and lets the runner make each id from a title
//! (`tools::spec_from_submission`), and guided planning's models stage, whose
//! ids come from the plan and are checked, never changed.

use std::collections::HashSet;

use serde_json::Value;

use crate::jobs::specs::assets::js_trim;

use super::route::{settle, ModelsFrom};
use super::spec::{
    humanoid_of, is_id, loops_by_name, made_from_of, model_dir, HeldBy, ModelClip, ModelEntry,
    ModelSpec,
};

/// The objects in a submitted list; anything else in it is dropped.
pub fn objects(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(items)) => items.iter().filter(|x| x.is_object()).collect(),
        _ => Vec::new(),
    }
}

/// A string trimmed as JavaScript's `trim` does, or empty when it is not a
/// string (`trimmed`).
pub fn trimmed(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => js_trim(s).to_string(),
        _ => String::new(),
    }
}

/// A number, or a string JavaScript's `Number` reads as a finite one; NaN
/// otherwise (`parsedOrNaN`).
pub fn parsed_or_nan(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => js_number_of(s),
        _ => f64::NAN,
    }
}

/// `Number(s)` for a string, NaN when it is not finite.
pub fn js_number_of(s: &str) -> f64 {
    let t = js_trim(s);
    if t.is_empty() {
        return 0.0;
    }
    let radix = match t.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    let n = match radix {
        Some(r) => {
            let digits = &t[2..];
            if digits.is_empty() || !digits.chars().all(|c| c.is_digit(r)) {
                f64::NAN
            } else {
                digits.chars().fold(0.0, |acc, c| {
                    acc * f64::from(r) + f64::from(c.to_digit(r).unwrap_or(0))
                })
            }
        }
        // Rust also reads "inf" and "nan"; the finite check below drops them.
        None => t.parse::<f64>().unwrap_or(f64::NAN),
    };
    if n.is_finite() {
        n
    } else {
        f64::NAN
    }
}

/// One submitted clip.
pub fn clip_of(c: &Value) -> ModelClip {
    let name = trimmed(c.get("name"));
    ModelClip {
        seconds: parsed_or_nan(c.get("seconds")),
        looping: c
            .get("loop")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| loops_by_name(&name)),
        airborne: c.get("airborne").and_then(Value::as_bool),
        action: trimmed(c.get("action")),
        name,
    }
}

/// Who a submitted item is held by. `name` is the id, or for the job's own
/// tool, which knows no ids, the holder's title.
fn held_by_of(v: Option<&Value>, name: &str) -> Option<HeldBy> {
    let h = v.filter(|h| h.is_object())?;
    Some(HeldBy {
        id: trimmed(h.get(name)),
        hand: trimmed(h.get("hand")).to_lowercase(),
    })
}

/// One submitted entry under the id the caller chose (`modelEntryOf`).
/// Its `held_by` names the holder by `holder`, `id` or `title`. Whatever is
/// still wrong is left for `validate_model_spec` to name.
pub fn model_entry_of(e: &Value, id: String, holder: &str) -> ModelEntry {
    let parts = match e.get("parts") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|p| trimmed(Some(p)))
            .filter(|p| !p.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    ModelEntry {
        title: trimmed(e.get("title")),
        description: trimmed(e.get("description")),
        height_m: parsed_or_nan(e.get("height_m")),
        made_from: made_from_of(e.get("made_from")),
        humanoid: humanoid_of(e.get("body")),
        held_by: held_by_of(e.get("held_by"), holder),
        parts,
        clips: objects(e.get("clips")).into_iter().map(clip_of).collect(),
        dir: model_dir(&id),
        id,
    }
}

/// What guided planning's submission makes.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanModelDeriveResult {
    pub spec: ModelSpec,
    /// Ids the shape rule refused, or duplicates, verbatim.
    pub rejected: Vec<String>,
}

/// A spec from guided planning's models stage (`derivePlanModelSpec`).
///
/// The ids are the plan's, so they are checked rather than slugified: a
/// slugified id is one the plan does not use, and the code that loads the
/// GLB would disagree with the file. A refused id, or a second entry with the
/// same id, is reported instead.
/// `from` corrects how each is made.
pub fn derive_plan_model_spec(payload: &Value, from: ModelsFrom) -> PlanModelDeriveResult {
    let mut rejected = Vec::new();
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for raw in objects(payload.get("entries")) {
        let id = trimmed(raw.get("id"));
        if !is_id(&id) || seen.contains(&id) {
            rejected.push(if id.is_empty() {
                "(an entry with no id)".to_string()
            } else {
                id
            });
            continue;
        }
        seen.insert(id.clone());
        entries.push(model_entry_of(raw, id, "id"));
    }
    let mut spec = ModelSpec {
        style: trimmed(payload.get("style")),
        entries,
    };
    settle(&mut spec, from);
    PlanModelDeriveResult { spec, rejected }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::jobs::pipelines::model_generation::validate::validate_model_spec;

    fn derive(payload: &Value) -> PlanModelDeriveResult {
        derive_plan_model_spec(payload, ModelsFrom::Code)
    }

    #[test]
    fn keeps_the_plans_ids_and_gives_each_its_folder() {
        let d = derive(&json!({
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
        assert_eq!(d.spec.style, "low-poly");
        assert_eq!(d.spec.entries[0].id, "goblin");
        assert_eq!(d.spec.entries[0].dir, "assets/generated/model/goblin/");
        // A clip named Walk loops unless told otherwise.
        assert!(d.spec.entries[0].clips[0].looping);
        assert!(validate_model_spec(&d.spec).is_empty());
    }

    #[test]
    fn rejects_an_id_it_would_have_to_change_and_a_duplicate_rather_than_tidying() {
        let e = json!({ "title": "X", "description": "x", "height_m": 1 });
        let with = |id: &str| {
            let mut v = e.clone();
            v["id"] = json!(id);
            v
        };
        let d = derive(&json!({
            "entries": [with("Big Crate"), with("crate"), with("crate"), e]
        }));
        let ids: Vec<&str> = d.spec.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["crate"]);
        assert_eq!(
            d.rejected,
            vec!["Big Crate", "crate", "(an entry with no id)"]
        );
    }

    #[test]
    fn reads_anything_but_a_list_of_entries_as_none() {
        let d = derive(&json!({ "entries": "[{\"id\":\"a\"}]" }));
        assert!(d.spec.entries.is_empty());
    }

    #[test]
    fn drops_non_objects_and_blank_parts_and_reads_number_strings() {
        let d = derive(&json!({
            "style": "s",
            "entries": [1, null, {
                "id": "rock", "title": "Rock", "height_m": "2",
                "parts": [" ", "Lid", 3],
                "clips": [{ "name": "Open", "seconds": "0.5", "action": "opens" }, "x"]
            }]
        }));
        let e = &d.spec.entries[0];
        assert_eq!(e.height_m, 2.0);
        assert_eq!(e.parts, vec!["Lid"]);
        assert_eq!(e.clips.len(), 1);
        assert_eq!(e.clips[0].seconds, 0.5);
    }

    #[test]
    fn keeps_airborne_only_when_set() {
        assert_eq!(
            clip_of(&json!({ "name": "Levitate", "airborne": true })).airborne,
            Some(true)
        );
        assert_eq!(clip_of(&json!({ "name": "Idle" })).airborne, None);
        assert!(!clip_of(&json!({ "name": "swim", "seconds": 1, "loop": false })).looping);
    }

    #[test]
    fn reads_number_strings_as_javascript_does() {
        assert_eq!(js_number_of(" 1.5 "), 1.5);
        assert_eq!(js_number_of(""), 0.0);
        assert_eq!(js_number_of("0x10"), 16.0);
        assert!(js_number_of("1.5m").is_nan());
        assert!(js_number_of("Infinity").is_nan());
        assert!(parsed_or_nan(Some(&json!(true))).is_nan());
    }

    #[test]
    fn a_plans_item_is_held_by_an_id_the_plan_names() {
        let d = derive_plan_model_spec(
            &json!({ "entries": [
                { "id": "ogre", "height_m": 2.3, "body": "humanoid",
                  "clips": [{ "name": "Idle", "seconds": 2, "action": "breathes" }] },
                { "id": "hammer", "height_m": 1.4, "held_by": { "id": "ogre", "hand": "Right" } }
            ] }),
            ModelsFrom::Characters,
        );
        assert!(validate_model_spec(&d.spec).is_empty());
        let held = d.spec.entries[1].held_by.as_ref().unwrap();
        assert_eq!((held.id.as_str(), held.hand.as_str()), ("ogre", "right"));
    }
}
