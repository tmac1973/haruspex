//! The run's stages and the parts of each that run no turn: the constants,
//! the messages, the pure steps, and the stage titles of `definition.ts`.
//!
//! Stages, whose indices never move: Spec, Create, Animate, Report, Hand
//! off. The handoff goes last, so nothing before it renumbers.

use std::collections::HashSet;

use serde_json::{json, Map, Value};

use crate::inference::is_openrouter_url;
use crate::jobs::chain_model::ModelColumns;

use super::report::model_report_table;
use super::route::add_idles;
use super::spec::{parse_model_spec, ModelSpec};
use super::state::{EntryState, EntryStatus};
use super::validate::validate_model_spec;

pub const SPEC: usize = 0;
pub const CREATE: usize = 1;
pub const ANIMATE: usize = 2;
pub const REPORT: usize = 3;
pub const HANDOFF: usize = 4;

/// The stages' titles, in step order: the step rows a run starts with.
pub const STAGE_TITLES: [&str; 5] = ["Spec", "Create", "Animate", "Report", "Hand off"];

/// The step rows a run starts with.
pub fn plan_step_prompts() -> Vec<String> {
    STAGE_TITLES.iter().map(|t| t.to_string()).collect()
}

/// One retry with the problems quoted, then the stage fails honestly.
pub const MAX_DERIVE_ATTEMPTS: usize = 2;
/// Model steps for one spec-writing turn: room to read a plan, then submit.
pub const DERIVE_TURNS: u32 = 40;
/// The turn kind the spec stage's turn runs as.
pub const DERIVE_TURN_KIND: &str = "models.derive";

pub const NO_WORKDIR: &str = "No working directory — the job needs somewhere to write models.";
pub const NO_SPEC_NO_DESCRIPTION: &str = "No models.json and no description.";
/// The error when the host has no judge: every model is judged in a
/// headless browser (`check_3d`'s page), and the run builds nothing it
/// cannot judge. Worded as `check_3d` words its own missing browser.
pub const NO_JUDGE: &str = "The 3D models job needs a Chromium-family browser (Chrome, \
                            Chromium, Brave or Edge) installed to check its models.";

/// The error when an attended run has nobody to answer its review. Said
/// before any turn, not after every model was built.
pub const NOBODY_TO_REVIEW: &str = "The models need reviewing, and nobody can answer this run. \
                                    Start it from the Haruspex window, or run it unattended.";

/// What a stage turn's system prompt adds for its write root: the window's
/// `ambientContextNote` line for a `writeRoot`. Core adds no ambient note to
/// a job turn's own system prompt, so the stage says it.
pub fn write_root_note(root: &str) -> String {
    [
        String::new(),
        String::new(),
        format!("- You may only WRITE inside `{root}` (relative to the working directory)."),
        "  A write anywhere else is refused, and a write path must be relative —".into(),
        "  an absolute one is refused even if it points inside the working directory.".into(),
    ]
    .join("\n")
}

/// A stage's model as its step and the report name it (`modelFormSummary`
/// of `describeModel`): the Settings model, or the server kind and model.
pub fn stage_model_label(cols: &ModelColumns) -> String {
    let Some(url) = cols
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    else {
        return "Settings default".into();
    };
    let kind = if is_openrouter_url(url) {
        "OpenRouter"
    } else {
        "Remote"
    };
    let model = cols
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("no model picked");
    format!("{kind} · {model}")
}

/// The retry's problem when a turn ended without the tool call.
pub const NOT_SUBMITTED: &str = "No spec was submitted — call the tool.";

/// "4 model(s), 2 animated (Idle, Walk, Attack)" (`specSummary`).
pub fn spec_summary(spec: &ModelSpec) -> String {
    let animated: Vec<_> = spec
        .entries
        .iter()
        .filter(|e| !e.clips.is_empty())
        .collect();
    let mut seen = HashSet::new();
    let clips: Vec<&str> = animated
        .iter()
        .flat_map(|e| e.clips.iter().map(|c| c.name.as_str()))
        .filter(|n| seen.insert(*n))
        .collect();
    let names = if clips.is_empty() {
        String::new()
    } else {
        format!(" ({})", clips.join(", "))
    };
    format!(
        "{} model(s), {} animated{names}",
        spec.entries.len(),
        animated.len()
    )
}

/// The error when neither derive attempt gave a usable spec.
pub fn derive_failed(problems: &[String]) -> String {
    format!(
        "Could not write a usable models spec after {MAX_DERIVE_ATTEMPTS} attempts:\n{}",
        problems.join("\n")
    )
}

/// The spec someone wrote, read and checked, and the stage's output line.
/// A spec the user wrote is theirs: read and checked, never rewritten. A run
/// that "fixes" someone's file by replacing it has destroyed the thing it
/// was asked to work from.
pub fn existing_spec(spec_path: &str, json: &str) -> Result<(ModelSpec, String), String> {
    let mut spec = parse_model_spec(json).map_err(|errors| {
        format!(
            "The spec at {spec_path} could not be read:\n{}",
            errors.join("\n")
        )
    })?;
    let problems = validate_model_spec(&spec);
    if !problems.is_empty() {
        return Err(format!(
            "The spec at {spec_path} has problems:\n{}",
            problems.join("\n")
        ));
    }
    // For this run only: the file stays as its writer left it.
    add_idles(&mut spec);
    let output = format!("{spec_path} — {}", spec_summary(&spec));
    Ok((spec, output))
}

/// The spec stage's output after it wrote a spec from the description.
pub fn derived_spec_line(spec_path: &str, spec: &ModelSpec) -> String {
    let style = if spec.style.is_empty() {
        String::new()
    } else {
        format!("\n\nStyle: {}", spec.style)
    };
    format!("Wrote {spec_path} — {}{style}", spec_summary(spec))
}

/// The error when the run built nothing. The report is written first, so it
/// says why.
pub fn no_model_built(report_path: &str) -> String {
    format!("No model built. See {report_path}.")
}

/// The report stage's output. Needs work is not a failure: the report says
/// what is open.
pub fn report_output(spec: &ModelSpec, states: &[EntryState], report_path: &str) -> String {
    format!(
        "{}\n\nReport: {report_path}",
        model_report_table(spec, states)
    )
}

/// The models the code cannot load: none built, or skipped by the review. A
/// model marked needs work has its GLB on disk, so it is not missing.
pub fn missing_models(states: &[EntryState]) -> Vec<String> {
    states
        .iter()
        .filter(|s| !s.glb || s.status == EntryStatus::Skipped)
        .map(|s| s.id.clone())
        .collect()
}

/// What the handoff tells the coding run about the models: which are built
/// with open problems, and which are not on disk.
pub fn handoff_missing_note(states: &[EntryState]) -> String {
    let missing = missing_models(states);
    let open: Vec<&str> = states
        .iter()
        .filter(|s| s.glb && s.status == EntryStatus::NeedsWork)
        .map(|s| s.id.as_str())
        .collect();
    let mut note = String::new();
    if !open.is_empty() {
        note.push_str(&format!(" Built with open problems: {}.", open.join(", ")));
    }
    if !missing.is_empty() {
        note.push_str(&format!(
            " {} model(s) were not built and are NOT on disk: {}.",
            missing.len(),
            missing.join(", ")
        ));
    }
    note
}

/// The coding job's description, before the missing note.
pub fn handoff_description(run_id: i64, spec_path: &str) -> String {
    format!("Started automatically by 3D models run {run_id}. The models spec is at {spec_path}.")
}

/// Added to the coding run's config after `coding_run`, so an
/// `asset_spec_path` a 2D run left there stays and the coding run knows both
/// specs.
pub fn handoff_extra_config(spec_path: &str, states: &[EntryState]) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("models_spec_path".into(), json!(spec_path));
    m.insert("missing_models".into(), json!(missing_models(states)));
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::fixtures::{entry, prop, spec, spec_of};
    use crate::jobs::pipelines::model_generation::state::initial_entry_states;
    use crate::jobs::pipelines::model_generation::write::render_model_spec;

    #[test]
    fn summarises_a_spec() {
        let mut imp = entry("imp");
        imp.clips[0].name = "Idle".into();
        let s = spec_of(vec![
            entry("fox"),
            prop("crate", "Crate"),
            imp,
            entry("owl"),
        ]);
        assert_eq!(spec_summary(&s), "4 model(s), 3 animated (walk, Idle)");
        assert_eq!(
            spec_summary(&spec_of(vec![prop("crate", "Crate")])),
            "1 model(s), 0 animated"
        );
    }

    #[test]
    fn reads_a_spec_someone_wrote_and_never_mends_it() {
        let path = "assets/haruspex-models.json";
        let (s, line) = existing_spec(path, &render_model_spec(&spec())).unwrap();
        assert_eq!(s, spec());
        assert_eq!(
            line,
            "assets/haruspex-models.json — 2 model(s), 1 animated (walk)"
        );

        let mut bad = spec();
        bad.entries[0].parts.clear();
        let e = existing_spec(path, &render_model_spec(&bad)).unwrap_err();
        assert_eq!(
            e,
            "The spec at assets/haruspex-models.json has problems:\nfox: has clips but no parts \
             for them to move."
        );
        let e = existing_spec(path, "[]").unwrap_err();
        assert_eq!(
            e,
            "The spec at assets/haruspex-models.json could not be read:\nThe spec must be a \
             JSON object."
        );
    }

    #[test]
    fn a_written_spec_keeps_its_routes_and_its_character_gets_an_idle() {
        let json = r#"{"entries":[{"id":"ogre","height_m":2.3,"made_from":"picture",
            "body":"humanoid","clips":[{"name":"Walk","seconds":1}]}]}"#;
        let (s, line) = existing_spec("m.json", json).unwrap();
        assert_eq!(s.entries[0].made_from.name(), "picture");
        assert_eq!(line, "m.json — 1 model(s), 1 animated (Idle, Walk)");
    }

    #[test]
    fn says_what_the_spec_stage_wrote() {
        assert_eq!(
            derived_spec_line("a.json", &spec()),
            "Wrote a.json — 2 model(s), 1 animated (walk)\n\nStyle: low-poly, flat colours, \
             warm palette"
        );
        assert_eq!(
            derive_failed(&["a".into(), "b".into()]),
            "Could not write a usable models spec after 2 attempts:\na\nb"
        );
    }

    #[test]
    fn hands_off_what_is_missing_and_what_is_open() {
        let s = spec_of(vec![
            entry("knight"),
            prop("crate", "Crate"),
            prop("tree", "Tree"),
            prop("rock", "Rock"),
        ]);
        let mut st = initial_entry_states(&s);
        st[0].glb = true;
        st[0].status = EntryStatus::Done;
        st[2].glb = true;
        st[2].status = EntryStatus::NeedsWork;
        st[3].glb = true;
        st[3].status = EntryStatus::Skipped;
        assert_eq!(missing_models(&st), vec!["crate", "rock"]);
        assert_eq!(
            handoff_missing_note(&st),
            " Built with open problems: tree. 2 model(s) were not built and are NOT on disk: \
             crate, rock."
        );
        assert_eq!(
            Value::Object(handoff_extra_config("m.json", &st)),
            json!({ "models_spec_path": "m.json", "missing_models": ["crate", "rock"] })
        );
        assert_eq!(
            handoff_description(7, "m.json"),
            "Started automatically by 3D models run 7. The models spec is at m.json."
        );
        st[1].glb = true;
        st[3].status = EntryStatus::Done;
        st[2].status = EntryStatus::Done;
        assert_eq!(handoff_missing_note(&st), "");
    }

    #[test]
    fn names_a_stage_model_as_the_job_form_does() {
        let cols = |url: Option<&str>, model: Option<&str>| ModelColumns {
            base_url: url.map(String::from),
            model_id: model.map(String::from),
            ..ModelColumns::default()
        };
        assert_eq!(
            stage_model_label(&cols(None, Some("x"))),
            "Settings default"
        );
        assert_eq!(
            stage_model_label(&cols(Some(" "), None)),
            "Settings default"
        );
        assert_eq!(
            stage_model_label(&cols(Some("https://openrouter.ai/api/v1"), Some("qwen"))),
            "OpenRouter · qwen"
        );
        assert_eq!(
            stage_model_label(&cols(Some("http://compute:3000"), None)),
            "Remote · no model picked"
        );
    }

    #[test]
    fn notes_the_write_root_as_the_window_does() {
        let note = write_root_note("assets/generated/model/fox/");
        assert!(note.starts_with(
            "\n\n- You may only WRITE inside `assets/generated/model/fox/` (relative to the \
             working directory).\n  A write anywhere else is refused"
        ));
    }

    #[test]
    fn plans_five_steps() {
        assert_eq!(
            plan_step_prompts(),
            vec!["Spec", "Create", "Animate", "Report", "Hand off"]
        );
        assert_eq!(STAGE_TITLES[HANDOFF], "Hand off");
    }
}
