//! The models spec: what a 3D run makes. Guided planning writes it, the
//! models job reads it, and the report and the judge hold each model against
//! it. Ports `src/lib/models3d/spec/types.ts`, `paths.ts` and `parse.ts`, the
//! rigs, and the clip name rules of `3d_model_checker_core`'s `glb/clipNames.ts` and
//! `clipFlags` (`glb/motion.ts`).
//!
//! Like the 2D asset spec it lives in the user's project, so a re-run starts
//! from the same list and the same style line. Ids follow the asset spec's
//! rules, since both name files in one tree.

use serde_json::Value;

pub use crate::jobs::pipelines::asset_generation::derive::{is_id, slugify, unique_id};
pub use crate::model_judge::{HeldBy, MadeFrom, ModelClip, ModelEntry, ModelFiles};

/// Where the spec lives when the job names no path.
pub const DEFAULT_MODELS_SPEC_PATH: &str = "assets/haruspex-models.json";

/// The run's report, written beside the spec.
pub const REPORT_NAME: &str = "REPORT-models.md";

/// The shortest and tallest a model may be, in metres.
pub const MIN_HEIGHT_M: f64 = 0.05;
pub const MAX_HEIGHT_M: f64 = 50.0;

/// How many models one run may make.
pub const MAX_ENTRIES: usize = 24;

/// How long a clip may run, in seconds.
pub const MIN_CLIP_SECONDS: f64 = 0.2;
pub const MAX_CLIP_SECONDS: f64 = 10.0;

/// The whole spec. Its version is always 1.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSpec {
    /// One shared line (palette, low-poly level) every creation prompt gets.
    pub style: String,
    pub entries: Vec<ModelEntry>,
}

// ---------------------------------------------------------------------------
// Names (`PART_PATTERN`, `clipNames.ts`, `clipFlags`).
// ---------------------------------------------------------------------------

/// `PART_PATTERN`: a letter, then letters, digits or underscores. A pivot
/// name the animator can address.
pub fn is_part(p: &str) -> bool {
    let mut chars = p.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether `name` contains one of `words`, ignoring case.
fn names_any(name: &str, words: &[&str]) -> bool {
    let lower = name.to_lowercase();
    words.iter().any(|w| lower.contains(w))
}

/// `LOOPING_CLIP`: clip names that loop unless the spec says otherwise.
pub fn loops_by_name(name: &str) -> bool {
    names_any(
        name,
        &[
            "idle", "walk", "run", "fly", "hover", "glide", "soar", "swim",
        ],
    )
}

/// `AIRBORNE_CLIP`: clip names that may leave the floor unless the spec
/// says otherwise.
pub fn airborne_by_name(name: &str) -> bool {
    names_any(
        name,
        &[
            "run", "jog", "sprint", "gallop", "jump", "hop", "leap", "fly", "hover", "glide",
            "soar", "swim",
        ],
    )
}

/// A clip's flags, and which of them its name does not imply (`clipFlags`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipFlags {
    pub looping: bool,
    pub airborne: bool,
    /// `loops`, `plays once`, `airborne` or `grounded`, for each flag set
    /// against what the name implies.
    pub declared: Vec<&'static str>,
}

/// The flags a clip ends up with: what is set, else what its name implies.
pub fn clip_flags(name: &str, looping: Option<bool>, airborne: Option<bool>) -> ClipFlags {
    let (loop_by_name, air_by_name) = (loops_by_name(name), airborne_by_name(name));
    let looping = looping.unwrap_or(loop_by_name);
    let airborne = airborne.unwrap_or(air_by_name);
    let mut declared = Vec::new();
    if looping != loop_by_name {
        declared.push(if looping { "loops" } else { "plays once" });
    }
    if airborne != air_by_name {
        declared.push(if airborne { "airborne" } else { "grounded" });
    }
    ClipFlags {
        looping,
        airborne,
        declared,
    }
}

// ---------------------------------------------------------------------------
// Paths (`paths.ts`).
// ---------------------------------------------------------------------------

/// Where an entry's files go, with the trailing slash.
pub fn model_dir(id: &str) -> String {
    format!("assets/generated/model/{id}/")
}

impl ModelFiles {
    /// The motion sheet for one clip.
    pub fn clip_sheet(&self, clip: &str) -> String {
        format!("{}clip-{}.png", self.dir, slugify(clip))
    }
}

/// A folder with its trailing slash. A dir written by hand may lack it, and
/// the paths must not run together.
pub fn with_slash(dir: &str) -> String {
    if dir.ends_with('/') {
        dir.to_string()
    } else {
        format!("{dir}/")
    }
}

/// Every file an entry owns (`modelFiles`).
pub fn model_files(id: &str, dir: &str) -> ModelFiles {
    let dir = with_slash(dir);
    ModelFiles {
        build: format!("{dir}{id}.js"),
        anim: format!("{dir}{id}.anim.js"),
        glb: format!("{dir}{id}.glb"),
        sheet: format!("{dir}sheet.png"),
        dir,
    }
}

impl ModelEntry {
    /// Every file this entry owns.
    pub fn files(&self) -> ModelFiles {
        model_files(&self.id, &self.dir)
    }
}

// ---------------------------------------------------------------------------
// Rigs.
// ---------------------------------------------------------------------------

/// A two-legged rig, parent before child. `Pelvis` moves as well as turns.
pub const HUMANOID_PARTS: [&str; 15] = [
    "Pelvis",
    "Spine",
    "Neck",
    "Shoulder_L",
    "Elbow_L",
    "Hand_L",
    "Shoulder_R",
    "Elbow_R",
    "Hand_R",
    "Hip_L",
    "Knee_L",
    "Foot_L",
    "Hip_R",
    "Knee_R",
    "Foot_R",
];

/// A four-legged rig: F and H for the front and hind legs. Each leg's middle
/// joint is a Knee, which folds back, as a bear's or a horse's front leg does.
pub const QUADRUPED_PARTS: [&str; 15] = [
    "Pelvis",
    "Spine",
    "Neck",
    "Shoulder_FL",
    "Knee_FL",
    "Foot_FL",
    "Shoulder_FR",
    "Knee_FR",
    "Foot_FR",
    "Hip_HL",
    "Knee_HL",
    "Foot_HL",
    "Hip_HR",
    "Knee_HR",
    "Foot_HR",
];

/// The parts rule for a spec prompt, as indented lines under its parts item.
/// The second and fourth lines are [`HUMANOID_PARTS`] and [`QUADRUPED_PARTS`]
/// joined; a test holds them together.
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

// ---------------------------------------------------------------------------
// Reading the file (`parse.ts`).
// ---------------------------------------------------------------------------

/// A string as it is, or `""` for anything else (`stringOr`).
fn string_or_empty(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or("").to_string()
}

/// `made_from` as the file says it; one that says nothing is code.
pub fn made_from_of(v: Option<&Value>) -> MadeFrom {
    match v.and_then(Value::as_str) {
        None | Some("" | "code") => MadeFrom::Code,
        Some("picture") => MadeFrom::Picture,
        Some(other) => MadeFrom::Other(other.to_string()),
    }
}

/// Whether `body` says the model is human-like.
pub fn humanoid_of(v: Option<&Value>) -> bool {
    v.and_then(Value::as_str) == Some("humanoid")
}

fn parse_held_by(v: Option<&Value>) -> Option<HeldBy> {
    let h = v?.as_object()?;
    Some(HeldBy {
        id: string_or_empty(h.get("id")),
        hand: string_or_empty(h.get("hand")),
    })
}

/// A number as it is, or NaN for anything else (`numberOrNaN`). NaN stands
/// for "absent", so validation reports it rather than a quiet zero.
fn number_or_nan(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(f64::NAN)
}

fn parse_clip(raw: &Value) -> Option<ModelClip> {
    let c = raw.as_object()?;
    let name = string_or_empty(c.get("name"));
    Some(ModelClip {
        seconds: number_or_nan(c.get("seconds")),
        // Locomotion and idles cycle; a one-shot like "attack" does not.
        looping: c
            .get("loop")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| loops_by_name(&name)),
        airborne: c.get("airborne").and_then(Value::as_bool),
        action: string_or_empty(c.get("action")),
        name,
    })
}

fn parse_entry(raw: &Value) -> Option<ModelEntry> {
    let e = raw.as_object()?;
    let id = string_or_empty(e.get("id"));
    let parts = match e.get("parts") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    };
    let clips = match e.get("clips") {
        Some(Value::Array(items)) => items.iter().filter_map(parse_clip).collect(),
        _ => Vec::new(),
    };
    let dir = match e.get("dir").and_then(Value::as_str) {
        Some(d) if !d.is_empty() => d.to_string(),
        _ => model_dir(&id),
    };
    Some(ModelEntry {
        title: string_or_empty(e.get("title")),
        description: string_or_empty(e.get("description")),
        height_m: number_or_nan(e.get("height_m")),
        made_from: made_from_of(e.get("made_from")),
        humanoid: humanoid_of(e.get("body")),
        held_by: parse_held_by(e.get("held_by")),
        parts,
        clips,
        dir,
        id,
    })
}

/// Parse a models spec (`parseModelSpec`). Errors only when the file is not a
/// spec at all, so validation can report every problem in one pass. A
/// missing optional field takes its default.
///
/// The JSON error's wording is serde_json's, not `JSON.parse`'s.
pub fn parse_model_spec(json: &str) -> Result<ModelSpec, Vec<String>> {
    let raw: Value = serde_json::from_str(json)
        .map_err(|e| vec![format!("The spec is not valid JSON — {e}")])?;
    let Some(o) = raw.as_object() else {
        return Err(vec!["The spec must be a JSON object.".into()]);
    };
    let Some(entries) = o.get("entries").and_then(Value::as_array) else {
        return Err(vec!["The spec has no \"entries\" array.".into()]);
    };
    Ok(ModelSpec {
        style: string_or_empty(o.get("style")),
        entries: entries.iter().filter_map(parse_entry).collect(),
    })
}

/// Test builders, as `spec.test.ts` makes them.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub fn walk() -> ModelClip {
        ModelClip {
            name: "walk".into(),
            seconds: 1.0,
            looping: true,
            airborne: None,
            action: "trots forward".into(),
        }
    }

    /// The fox, with a walk.
    pub fn entry(id: &str) -> ModelEntry {
        ModelEntry {
            id: id.into(),
            title: "Fox".into(),
            description: "a small orange fox".into(),
            height_m: 0.5,
            parts: vec!["head".into(), "tail".into()],
            clips: vec![walk()],
            dir: model_dir(id),
            ..ModelEntry::default()
        }
    }

    /// A static prop: no parts, no clips.
    pub fn prop(id: &str, title: &str) -> ModelEntry {
        ModelEntry {
            title: title.into(),
            parts: Vec::new(),
            clips: Vec::new(),
            ..entry(id)
        }
    }

    pub fn spec_of(entries: Vec<ModelEntry>) -> ModelSpec {
        ModelSpec {
            style: "low-poly, flat colours, warm palette".into(),
            entries,
        }
    }

    /// The fox and a crate.
    pub fn spec() -> ModelSpec {
        spec_of(vec![entry("fox"), prop("crate", "Crate")])
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;
    use crate::jobs::pipelines::model_generation::write::render_model_spec;

    fn ok(json: &str) -> ModelSpec {
        parse_model_spec(json).unwrap_or_else(|e| panic!("{}", e.join("; ")))
    }

    fn err(json: &str) -> String {
        parse_model_spec(json).unwrap_err().remove(0)
    }

    #[test]
    fn names_the_spec_the_report_and_an_entry_folder() {
        assert_eq!(DEFAULT_MODELS_SPEC_PATH, "assets/haruspex-models.json");
        assert_eq!(REPORT_NAME, "REPORT-models.md");
        assert_eq!(model_dir("fox"), "assets/generated/model/fox/");
    }

    #[test]
    fn puts_every_file_of_an_entry_under_its_folder() {
        let f = entry("fox").files();
        assert_eq!(f.build, "assets/generated/model/fox/fox.js");
        assert_eq!(f.anim, "assets/generated/model/fox/fox.anim.js");
        assert_eq!(f.glb, "assets/generated/model/fox/fox.glb");
        assert_eq!(f.sheet, "assets/generated/model/fox/sheet.png");
        assert_eq!(
            f.clip_sheet("Run Fast"),
            "assets/generated/model/fox/clip-run_fast.png"
        );
    }

    #[test]
    fn adds_the_slash_a_hand_written_folder_left_off() {
        let mut e = entry("fox");
        e.dir = "assets/m".into();
        assert_eq!(e.files().glb, "assets/m/fox.glb");
    }

    #[test]
    fn reports_malformed_json_rather_than_failing() {
        assert!(err("{ nope").contains("not valid JSON"));
    }

    #[test]
    fn reports_a_spec_that_is_not_an_object() {
        assert!(err("[]").contains("JSON object"));
    }

    #[test]
    fn reports_a_missing_entries_array() {
        assert!(err(r#"{"style":"x"}"#).contains("no \"entries\""));
    }

    #[test]
    fn fills_the_folder_parts_and_clips_when_the_file_omits_them() {
        let s = ok(r#"{"style":"s","entries":[{"id":"rock","title":"Rock","height_m":1}]}"#);
        assert_eq!(s.entries[0].dir, "assets/generated/model/rock/");
        assert!(s.entries[0].parts.is_empty());
        assert!(s.entries[0].clips.is_empty());
    }

    #[test]
    fn loops_locomotion_and_idle_clips_by_default_and_nothing_else() {
        let s = ok(
            r#"{"entries":[{"id":"bird","height_m":0.3,"parts":["wing_l"],"clips":[
            {"name":"Idle","seconds":2},
            {"name":"fly_loop","seconds":1},
            {"name":"Hover","seconds":1},
            {"name":"attack","seconds":1},
            {"name":"swim","seconds":1,"loop":false}
        ]}]}"#,
        );
        let loops: Vec<bool> = s.entries[0].clips.iter().map(|c| c.looping).collect();
        assert_eq!(loops, vec![true, true, true, false, false]);
    }

    #[test]
    fn keeps_airborne_only_when_the_spec_sets_it_and_writes_it_back() {
        let s = ok(
            r#"{"entries":[{"id":"imp","height_m":0.5,"parts":["wing_l"],"clips":[
            {"name":"Levitate","seconds":1,"airborne":true},
            {"name":"Idle","seconds":1}
        ]}]}"#,
        );
        let air = |s: &ModelSpec| {
            s.entries[0]
                .clips
                .iter()
                .map(|c| c.airborne)
                .collect::<Vec<_>>()
        };
        assert_eq!(air(&s), vec![Some(true), None]);
        assert_eq!(air(&ok(&render_model_spec(&s))), vec![Some(true), None]);
    }

    #[test]
    fn reads_how_a_model_is_made_and_who_holds_it_and_writes_it_back() {
        let s = ok(r#"{"entries":[
            {"id":"ogre","height_m":2.3,"made_from":"picture","body":"humanoid"},
            {"id":"hammer","height_m":1.4,"held_by":{"id":"ogre","hand":"right"}},
            {"id":"rock","height_m":1,"made_from":"clay","body":"blob","held_by":"ogre"}
        ]}"#);
        let [ogre, hammer, rock] = &s.entries[..] else {
            panic!("three entries");
        };
        assert_eq!((&ogre.made_from, ogre.humanoid), (&MadeFrom::Picture, true));
        assert_eq!(ogre.held_by, None);
        assert_eq!(hammer.made_from, MadeFrom::Code);
        assert_eq!(
            hammer.held_by,
            Some(HeldBy {
                id: "ogre".into(),
                hand: "right".into()
            })
        );
        assert_eq!(rock.made_from, MadeFrom::Other("clay".into()));
        assert_eq!((rock.humanoid, &rock.held_by), (false, &None));
        assert_eq!(ok(&render_model_spec(&s)).entries[..2], s.entries[..2]);
    }

    #[test]
    fn round_trips_through_render() {
        let once = ok(&render_model_spec(&spec()));
        assert_eq!(once, spec());
        assert_eq!(
            render_model_spec(&ok(&render_model_spec(&once))),
            render_model_spec(&spec())
        );
    }

    #[test]
    fn reads_wrong_types_as_absent() {
        let s = ok(
            r#"{"style":3,"entries":[1,{"id":"a","height_m":"2","parts":["x",4],
            "clips":[{"name":"Idle","seconds":"1"},"no"],"dir":""}]}"#,
        );
        assert_eq!(s.style, "");
        let e = &s.entries[0];
        assert!(e.height_m.is_nan());
        assert_eq!(e.parts, vec!["x"]);
        assert_eq!(e.clips.len(), 1);
        assert!(e.clips[0].seconds.is_nan());
        assert_eq!(e.dir, "assets/generated/model/a/");
    }

    #[test]
    fn the_planner_rigs_name_every_part_as_a_pivot_may_be_named_once() {
        for parts in [HUMANOID_PARTS, QUADRUPED_PARTS] {
            assert!(parts.iter().all(|p| is_part(p)));
            let unique: std::collections::HashSet<_> = parts.iter().collect();
            assert_eq!(unique.len(), parts.len());
        }
    }

    #[test]
    fn the_planner_rigs_give_the_hips_ankles_and_wrists_a_pivot_each() {
        for p in ["Pelvis", "Foot_L", "Foot_R", "Hand_L", "Hand_R"] {
            assert!(HUMANOID_PARTS.contains(&p));
        }
        for p in ["Pelvis", "Foot_FL", "Foot_FR", "Foot_HL", "Foot_HR"] {
            assert!(QUADRUPED_PARTS.contains(&p));
        }
    }

    #[test]
    fn the_prompt_lines_are_the_two_rigs() {
        assert_eq!(RIG_PARTS_LINES.len(), 6);
        assert_eq!(
            RIG_PARTS_LINES[1],
            format!("     {}.", HUMANOID_PARTS.join(", "))
        );
        assert_eq!(
            RIG_PARTS_LINES[3],
            format!("     {}.", QUADRUPED_PARTS.join(", "))
        );
    }

    #[test]
    fn a_part_is_a_letter_then_letters_digits_or_underscores() {
        assert!(is_part("Hip_L"));
        assert!(!is_part("1leg"));
        assert!(!is_part("left-leg"));
        assert!(!is_part(""));
    }

    #[test]
    fn clip_flags_name_what_the_spec_sets_against_the_name() {
        assert!(clip_flags("Walk", Some(true), None).declared.is_empty());
        assert_eq!(
            clip_flags("Levitate", Some(true), Some(true)).declared,
            vec!["loops", "airborne"]
        );
        assert_eq!(
            clip_flags("Run", Some(false), Some(false)).declared,
            vec!["plays once", "grounded"]
        );
        let f = clip_flags("Jump", None, None);
        assert!(!f.looping && f.airborne && f.declared.is_empty());
    }
}
