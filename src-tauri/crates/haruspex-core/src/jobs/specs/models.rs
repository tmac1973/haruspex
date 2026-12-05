//! The 3D models spec that guided planning writes: what a plan's
//! `submit_plan_model_spec` call becomes, what is wrong with it, and the file
//! text. Ports `derivePlanModelSpec` (`src/lib/models3d/spec/derive.ts`),
//! `validateModelSpec` (`validate.ts`), `renderModelSpec` (`write.ts`) and the
//! plan tool's schema (`src/lib/agent/jobs/types/model-generation/tools.ts`).
//!
//! The rendered text must match the window's byte for byte, so it is written
//! by hand here: keys in the TS order, two-space indent and numbers as
//! JavaScript prints them.

use serde_json::{json, Value};

use crate::tools::ToolDefinition;

/// The forced tool guided planning's models stage offers.
pub const SUBMIT_PLAN_MODEL_SPEC_TOOL: &str = "submit_plan_model_spec";

/// How many models one run may make.
pub const MAX_ENTRIES: usize = 24;

/// The tallest and shortest a model may be, in metres.
const MIN_HEIGHT_M: f64 = 0.05;
const MAX_HEIGHT_M: f64 = 50.0;

/// How long a clip may run, in seconds.
const MIN_CLIP_SECONDS: f64 = 0.2;
const MAX_CLIP_SECONDS: f64 = 10.0;

/// The parts rule for a spec prompt, as indented lines under its parts item.
/// The two-legged and four-legged rigs list their pivots parent before child.
pub const RIG_PARTS_LINES: &[&str] = &[
    "     at its joints, written Side_Part. A two-legged model has at least",
    concat!(
        "     Pelvis, Spine, Neck, Shoulder_L, Elbow_L, Hand_L, Shoulder_R, Elbow_R, ",
        "Hand_R, Hip_L, Knee_L, Foot_L, Hip_R, Knee_R, Foot_R."
    ),
    "     A four-legged one has at least",
    concat!(
        "     Pelvis, Spine, Neck, Shoulder_FL, Knee_FL, Foot_FL, Shoulder_FR, Knee_FR, ",
        "Foot_FR, Hip_HL, Knee_HL, Foot_HL, Hip_HR, Knee_HR, Foot_HR."
    ),
    "     Add what else moves (Head, Jaw, Tail, Wing_L). Every pivot a clip moves",
    "     must be listed.",
];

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

/// One clip of a model.
#[derive(Debug, Clone, PartialEq)]
struct ModelClip {
    name: String,
    seconds: f64,
    loop_: bool,
    /// Whether it may leave the floor; `None` goes by its name.
    airborne: Option<bool>,
    action: String,
}

/// One model of the spec.
#[derive(Debug, Clone, PartialEq)]
struct ModelEntry {
    id: String,
    title: String,
    description: String,
    height_m: f64,
    /// Pivot names the animator relies on. Empty for a static prop.
    parts: Vec<String>,
    clips: Vec<ModelClip>,
    /// Where the entry's files go: `assets/generated/model/<id>/`.
    dir: String,
}

/// The whole spec. Its version is always 1.
#[derive(Debug, Clone, PartialEq)]
struct ModelSpec {
    style: String,
    entries: Vec<ModelEntry>,
}

/// The tool as the model is offered it.
pub fn submit_plan_model_spec_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_PLAN_MODEL_SPEC_TOOL,
        "Report the 3D models this plan needs, as structured data. Call this exactly once, at \
         the end. Every id must be an id the plan already names.",
        json!({
            "type": "object",
            "properties": {
                "style": {
                    "type": "string",
                    "description": "One line every model shares, e.g. \"low-poly, flat colours, \
                        chunky proportions\". No subject, no camera."
                },
                "entries": {
                    "type": "array",
                    "description": "One entry per distinct model. Empty when the plan needs none.",
                    "items": {
                        "type": "object",
                        "properties": entry_properties(),
                        "required": ["id", "title", "description", "height_m"]
                    }
                }
            },
            "required": ["style", "entries"]
        }),
    )
}

/// One model's fields in the tool schema, the plan's `id` included.
fn entry_properties() -> Value {
    json!({
        "id": {
            "type": "string",
            "description": "The content id the plan uses for it, copied exactly: lowercase \
                letters, digits and underscores, e.g. \"goblin\"."
        },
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
    })
}

/// A spec from guided planning's models stage, checked and rendered.
///
/// The ids are the plan's, so they are checked rather than slugified. A refused
/// id, or a second entry with the same id, goes to `rejected` instead.
pub fn derive_plan_model_spec(payload: &Value) -> DerivedModelSpec {
    let mut rejected = Vec::new();
    let mut entries: Vec<ModelEntry> = Vec::new();
    for raw in objects(payload.get("entries")) {
        let id = trimmed(raw.get("id"));
        if !is_id(&id) || entries.iter().any(|e| e.id == id) {
            rejected.push(if id.is_empty() {
                "(an entry with no id)".to_string()
            } else {
                id
            });
            continue;
        }
        entries.push(model_entry_of(raw, id));
    }
    let spec = ModelSpec {
        style: trimmed(payload.get("style")),
        entries,
    };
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
        rejected,
        problems,
        rendered: render_model_spec(&spec),
    }
}

/// The objects in a submitted list; anything else in it is dropped.
fn objects(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(items)) => items.iter().filter(|x| x.is_object()).collect(),
        _ => Vec::new(),
    }
}

/// A string trimmed as JavaScript's `trim` does, or empty when it is not a string.
fn trimmed(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => js_trim(s).to_string(),
        _ => String::new(),
    }
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// A number, or a string JavaScript's `Number` reads as a finite one; NaN otherwise.
fn parsed_or_nan(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => js_number_of(s),
        _ => f64::NAN,
    }
}

/// `Number(s)` for a string, NaN when it is not finite.
fn js_number_of(s: &str) -> f64 {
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

/// Clip names that loop unless the spec says otherwise (`LOOPING_CLIP`).
fn loops_by_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        "idle", "walk", "run", "fly", "hover", "glide", "soar", "swim",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

/// `ID_PATTERN`: a lowercase letter, then 1 to 47 lowercase letters, digits or underscores.
fn is_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && (2..=48).contains(&id.len())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `PART_PATTERN`: a letter, then letters, digits or underscores.
fn is_part(p: &str) -> bool {
    let mut chars = p.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn model_dir(id: &str) -> String {
    format!("assets/generated/model/{id}/")
}

fn clip_of(c: &Value) -> ModelClip {
    let name = trimmed(c.get("name"));
    ModelClip {
        seconds: parsed_or_nan(c.get("seconds")),
        loop_: c
            .get("loop")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| loops_by_name(&name)),
        airborne: c.get("airborne").and_then(Value::as_bool),
        action: trimmed(c.get("action")),
        name,
    }
}

/// One submitted entry under the id the caller chose. Whatever is still wrong
/// is left for `validate_model_spec` to name.
fn model_entry_of(e: &Value, id: String) -> ModelEntry {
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
        parts,
        clips: objects(e.get("clips")).into_iter().map(clip_of).collect(),
        dir: model_dir(&id),
        id,
    }
}

/// What is wrong with a models spec, as sentences naming the entry at fault.
fn validate_model_spec(spec: &ModelSpec) -> Vec<String> {
    let mut problems = Vec::new();
    if spec.entries.is_empty() {
        problems.push("The spec lists no models to make.".to_string());
    } else if spec.entries.len() > MAX_ENTRIES {
        problems.push(format!(
            "The spec lists {} models; a run makes at most {MAX_ENTRIES}.",
            spec.entries.len()
        ));
    }
    let mut seen: Vec<&str> = Vec::new();
    for e in &spec.entries {
        let at = if e.id.is_empty() { "(no id)" } else { &e.id };
        if !is_id(&e.id) {
            problems.push(format!(
                "{at}: the id must start with a letter and use only lowercase letters, digits \
                 and underscores (2-48 characters)."
            ));
        }
        if seen.contains(&e.id.as_str()) {
            problems.push(format!("{at}: duplicate id."));
        }
        seen.push(&e.id);
        problems.extend(entry_problems(at, e));
    }
    problems
}

/// What is wrong with one entry's size, parts, clips and folder.
fn entry_problems(at: &str, e: &ModelEntry) -> Vec<String> {
    let mut problems = Vec::new();
    if !(e.height_m >= MIN_HEIGHT_M && e.height_m <= MAX_HEIGHT_M) {
        problems.push(format!(
            "{at}: height_m must be between {} and {} metres.",
            js_number(MIN_HEIGHT_M),
            js_number(MAX_HEIGHT_M)
        ));
    }

    let mut parts: Vec<&str> = Vec::new();
    for p in &e.parts {
        if !is_part(p) {
            problems.push(format!(
                "{at}: part \"{p}\" must start with a letter and use only letters, digits and \
                 underscores."
            ));
        }
        if parts.contains(&p.as_str()) {
            problems.push(format!("{at}: part \"{p}\" is listed twice."));
        }
        parts.push(p);
    }

    let mut clips: Vec<&str> = Vec::new();
    for c in &e.clips {
        if js_trim(&c.name).is_empty() {
            problems.push(format!("{at}: a clip has no name."));
        } else if clips.contains(&c.name.as_str()) {
            problems.push(format!("{at}: clip \"{}\" is listed twice.", c.name));
        }
        clips.push(&c.name);
        if !(c.seconds >= MIN_CLIP_SECONDS && c.seconds <= MAX_CLIP_SECONDS) {
            problems.push(format!(
                "{at}: clip \"{}\" must last between {} and {} seconds.",
                c.name,
                js_number(MIN_CLIP_SECONDS),
                js_number(MAX_CLIP_SECONDS)
            ));
        }
    }
    // The animator moves named pivots; with none there is nothing to move.
    if !e.clips.is_empty() && e.parts.is_empty() {
        problems.push(format!("{at}: has clips but no parts for them to move."));
    }

    let dir = e.dir.replace('\\', "/");
    if !dir.starts_with("assets/") {
        problems.push(format!(
            "{at}: the folder \"{}\" is not under assets/.",
            e.dir
        ));
    }
    if dir.contains("..") {
        problems.push(format!(
            "{at}: the folder \"{}\" must not contain \"..\".",
            e.dir
        ));
    }
    problems
}

/// A number as JavaScript's `JSON.stringify` writes it: `2` not `2.0`,
/// `null` for NaN and the infinities, an exponent below 1e-6 and from 1e21.
fn js_number(x: f64) -> String {
    if !x.is_finite() {
        return "null".to_string();
    }
    if x == 0.0 {
        // Covers -0, which JavaScript writes as 0.
        return "0".to_string();
    }
    let abs = x.abs();
    if abs >= 1e21 {
        // Rust writes `1e21`; JavaScript writes `1e+21`.
        format!("{x:e}").replacen('e', "e+", 1)
    } else if abs < 1e-6 {
        format!("{x:e}")
    } else {
        // Rust's Display is the shortest text that reads back as the same number,
        // with no exponent and no `.0` on a whole number, as JavaScript writes it.
        format!("{x}")
    }
}

/// A string as JSON text. `JSON.stringify` and `serde_json` escape the same
/// characters, in the same lowercase `\u00xx` form.
fn js_string(s: &str) -> String {
    Value::String(s.to_string()).to_string()
}

/// A list as `JSON.stringify(_, null, 2)` writes it at `indent`: `[]` when
/// empty, else one item a line.
fn js_array(items: Vec<String>, indent: &str) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let inner = format!("{indent}  ");
    let body: Vec<String> = items.iter().map(|i| format!("{inner}{i}")).collect();
    format!("[\n{}\n{indent}]", body.join(",\n"))
}

/// An object as `JSON.stringify(_, null, 2)` writes it at `indent`, keys in
/// the order given. The values are JSON text already.
fn js_object(fields: Vec<(&str, String)>, indent: &str) -> String {
    let inner = format!("{indent}  ");
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{inner}{}: {v}", js_string(k)))
        .collect();
    format!("{{\n{}\n{indent}}}", body.join(",\n"))
}

fn render_clip(c: &ModelClip, indent: &str) -> String {
    let mut fields = vec![
        ("name", js_string(&c.name)),
        ("seconds", js_number(c.seconds)),
        ("loop", c.loop_.to_string()),
    ];
    if let Some(airborne) = c.airborne {
        fields.push(("airborne", airborne.to_string()));
    }
    fields.push(("action", js_string(&c.action)));
    js_object(fields, indent)
}

fn render_entry(e: &ModelEntry, indent: &str) -> String {
    let inner = format!("{indent}  ");
    let clip_indent = format!("{inner}  ");
    js_object(
        vec![
            ("id", js_string(&e.id)),
            ("title", js_string(&e.title)),
            ("description", js_string(&e.description)),
            ("height_m", js_number(e.height_m)),
            (
                "parts",
                js_array(e.parts.iter().map(|p| js_string(p)).collect(), &inner),
            ),
            (
                "clips",
                js_array(
                    e.clips
                        .iter()
                        .map(|c| render_clip(c, &clip_indent))
                        .collect(),
                    &inner,
                ),
            ),
            ("dir", js_string(&e.dir)),
        ],
        indent,
    )
}

/// The file text: `JSON.stringify(spec, null, 2)` in a fixed key order, and a
/// newline, so a job that rewrites the file makes a minimal diff.
fn render_model_spec(spec: &ModelSpec) -> String {
    let entries = spec
        .entries
        .iter()
        .map(|e| render_entry(e, "    "))
        .collect();
    let text = js_object(
        vec![
            ("version", "1".to_string()),
            ("style", js_string(&spec.style)),
            ("entries", js_array(entries, "  ")),
        ],
        "",
    );
    format!("{text}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> ModelEntry {
        ModelEntry {
            id: id.to_string(),
            title: "Fox".to_string(),
            description: "a small orange fox".to_string(),
            height_m: 0.5,
            parts: vec!["head".to_string(), "tail".to_string()],
            clips: vec![walk()],
            dir: model_dir(id),
        }
    }

    fn walk() -> ModelClip {
        ModelClip {
            name: "walk".to_string(),
            seconds: 1.0,
            loop_: true,
            airborne: None,
            action: "trots forward".to_string(),
        }
    }

    fn spec_of(entries: Vec<ModelEntry>) -> ModelSpec {
        ModelSpec {
            style: "low-poly, flat colours, warm palette".to_string(),
            entries,
        }
    }

    /// The problems for a spec holding just this one entry.
    fn problems_for(f: impl FnOnce(&mut ModelEntry)) -> Vec<String> {
        let mut e = entry("fox");
        f(&mut e);
        validate_model_spec(&spec_of(vec![e]))
    }

    fn first(problems: Vec<String>) -> String {
        problems.into_iter().next().unwrap_or_default()
    }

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
    fn loops_locomotion_and_idle_clips_by_default_and_nothing_else() {
        let names = ["Idle", "fly_loop", "Hover", "attack"];
        let loops: Vec<bool> = names
            .iter()
            .map(|n| clip_of(&json!({ "name": n, "seconds": 1 })).loop_)
            .collect();
        assert_eq!(loops, vec![true, true, true, false]);
        assert!(!clip_of(&json!({ "name": "swim", "seconds": 1, "loop": false })).loop_);
    }

    #[test]
    fn keeps_airborne_only_when_set() {
        assert_eq!(
            clip_of(&json!({ "name": "Levitate", "airborne": true })).airborne,
            Some(true)
        );
        assert_eq!(clip_of(&json!({ "name": "Idle" })).airborne, None);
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
    fn passes_a_good_spec() {
        let mut crate_ = entry("crate");
        crate_.parts.clear();
        crate_.clips.clear();
        assert!(validate_model_spec(&spec_of(vec![entry("fox"), crate_])).is_empty());
    }

    #[test]
    fn wants_between_1_and_24_entries() {
        assert!(first(validate_model_spec(&spec_of(vec![]))).contains("no models"));
        let many = (0..25).map(|i| entry(&format!("m_{i}"))).collect();
        assert_eq!(
            first(validate_model_spec(&spec_of(many))),
            "The spec lists 25 models; a run makes at most 24."
        );
    }

    #[test]
    fn wants_slug_ids_each_used_once() {
        assert!(first(problems_for(|e| e.id = "Bad Id".to_string())).contains("the id must"));
        assert_eq!(
            validate_model_spec(&spec_of(vec![entry("fox"), entry("fox")])),
            vec!["fox: duplicate id."]
        );
        assert!(!is_id("a"));
        assert!(is_id("ab"));
        assert!(is_id(&"a".repeat(48)));
        assert!(!is_id(&"a".repeat(49)));
        assert!(!is_id("1a"));
    }

    #[test]
    fn wants_a_height_between_005_and_50_metres() {
        assert!(first(problems_for(|e| e.height_m = 0.01)).contains("height_m"));
        assert!(first(problems_for(|e| e.height_m = 51.0)).contains("height_m"));
        assert!(first(problems_for(|e| e.height_m = f64::NAN)).contains("height_m"));
        assert!(problems_for(|e| e.height_m = 50.0).is_empty());
    }

    #[test]
    fn wants_part_names_an_animator_can_address_each_once() {
        let parts = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(first(problems_for(|e| e.parts = parts(&["1leg"]))).contains("part \"1leg\""));
        assert!(
            first(problems_for(|e| e.parts = parts(&["left-leg"]))).contains("part \"left-leg\"")
        );
        assert!(
            first(problems_for(|e| e.parts = parts(&["head", "head"]))).contains("listed twice")
        );
    }

    #[test]
    fn wants_clip_names_once_each_and_a_length_of_02_to_10_seconds() {
        assert!(first(problems_for(|e| e.clips = vec![walk(), walk()]))
            .contains("clip \"walk\" is listed twice"));
        assert!(first(problems_for(|e| e.clips[0].seconds = 0.1)).contains("seconds"));
        assert!(first(problems_for(|e| e.clips[0].seconds = 11.0)).contains("seconds"));
        assert!(first(problems_for(|e| e.clips[0].name = " ".to_string())).contains("no name"));
    }

    #[test]
    fn wants_a_part_for_clips_to_move() {
        assert!(first(problems_for(|e| e.parts.clear())).contains("no parts"));
    }

    #[test]
    fn keeps_the_folder_under_assets() {
        let dir = |d: &str| first(problems_for(|e| e.dir = d.to_string()));
        assert!(dir("src/fox/").contains("not under assets"));
        assert!(dir("/tmp/fox/").contains("not under assets"));
        assert!(dir("assets/../src/").contains(".."));
    }

    #[test]
    fn writes_numbers_as_javascript_does() {
        assert_eq!(js_number(2.0), "2");
        assert_eq!(js_number(1.8), "1.8");
        assert_eq!(js_number(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(js_number(-0.0), "0");
        assert_eq!(js_number(f64::NAN), "null");
        assert_eq!(js_number(0.000001), "0.000001");
        assert_eq!(js_number(1.5e-7), "1.5e-7");
        assert_eq!(js_number(1e21), "1e+21");
        assert_eq!(js_number(123456789012345680000.0), "123456789012345680000");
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
        let tool = submit_plan_model_spec_tool();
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
