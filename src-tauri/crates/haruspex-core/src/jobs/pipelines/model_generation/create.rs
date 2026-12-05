//! The creation stage's decisions. Ports the parts of
//! `src/lib/agent/jobs/types/model-generation/create.ts` that run no turn.
//!
//! The stage builds every spec entry on the creation model, one at a time in
//! spec order: the model writes `<id>.js` and checks it with `check_3d`,
//! then the judge decides in code whether it is done. Not done, the next
//! turn gets the problems; out of rounds, the entry is "needs work" with
//! them, and the run goes on. Each turn is a fresh conversation, so a repair
//! message names the file to read back. Every judged attempt is kept, and
//! the best one is what stays ([`super::attempts`]).
//!
//! The turns themselves are the run's. Per round it calls
//! [`record_create_attempt`] after each judge, and [`finish_build`] when the
//! rounds are over.

use std::future::Future;

use crate::events::ChecklistEntry;

use super::attempts::{Attempt, BestAttempt};
use super::config::ModelGenerationConfig;
use super::prompts::{ColourOptions, DRAW_TEXTURE_TOOL};
use super::spec::{ModelEntry, ModelSpec};
use super::state::{EntryState, EntryStatus};

/// What a creation turn may use: the model's files and the checker.
pub const CREATE_TOOLS: [&str; 5] = [
    "fs_read_text",
    "fs_list_dir",
    "fs_write_text",
    "fs_edit_text",
    "check_3d",
];

/// The turn kind a creation turn runs as.
pub const CREATE_TURN_KIND: &str = "models.create";

/// The creation turn's tools; the texture tool only with Allow textures on.
pub fn create_tool_allowlist(allow_textures: bool) -> Vec<String> {
    let mut tools: Vec<String> = CREATE_TOOLS.iter().map(|t| t.to_string()).collect();
    if allow_textures {
        tools.push(DRAW_TEXTURE_TOOL.to_string());
    }
    tools
}

/// What the creation model may colour with, from the job.
pub fn colour_options(cfg: &ModelGenerationConfig) -> ColourOptions {
    ColourOptions {
        textures: cfg.allow_textures,
        noise_colour: cfg.noise_colour,
    }
}

/// The step's description once the stage knows its model.
pub fn create_stage_description(model_label: &str) -> String {
    format!("Build every model · {model_label}")
}

fn line(label: &str, status: &str, detail: Option<String>) -> ChecklistEntry {
    ChecklistEntry {
        label: label.to_string(),
        status: status.to_string(),
        detail,
    }
}

/// One entry's line in the step's checklist.
fn checklist_entry(entry: &ModelEntry, state: &EntryState, rounds: u32) -> ChecklistEntry {
    match state.status {
        EntryStatus::Done => line(&entry.title, "done", None),
        EntryStatus::NeedsWork => line(&entry.title, "blocked", Some("needs work".into())),
        EntryStatus::Skipped => line(&entry.title, "blocked", Some("skipped".into())),
        EntryStatus::Pending if state.rounds > 0 => line(
            &entry.title,
            "running",
            Some(format!("turn {}/{rounds}", state.rounds + 1)),
        ),
        EntryStatus::Pending => line(&entry.title, "todo", None),
    }
}

/// The step's checklist: one line per model, `running` marking the one
/// being built (`entryChecklist`).
pub fn entry_checklist(
    spec: &ModelSpec,
    states: &[EntryState],
    rounds: u32,
    running: Option<&str>,
) -> Vec<ChecklistEntry> {
    spec.entries
        .iter()
        .zip(states)
        .map(|(entry, state)| {
            let mut l = checklist_entry(entry, state, rounds);
            if Some(entry.id.as_str()) == running && l.status == "todo" {
                l.status = "running".into();
            }
            l
        })
        .collect()
}

/// "knight — done", one line per entry, for the step's output
/// (`entrySummary`).
pub fn entry_summary(spec: &ModelSpec, states: &[EntryState]) -> String {
    let word = |s: EntryStatus| match s {
        EntryStatus::Pending => "not built",
        EntryStatus::Done => "done",
        EntryStatus::NeedsWork => "needs work",
        EntryStatus::Skipped => "skipped",
    };
    let lines = spec.entries.iter().zip(states).map(|(e, s)| {
        let open = match s.problems.first() {
            Some(p) if s.status == EntryStatus::NeedsWork => format!(": {p}"),
            _ => String::new(),
        };
        format!("- {} — {}{open}", e.id, word(s.status))
    });
    let done = states
        .iter()
        .filter(|s| s.status == EntryStatus::Done)
        .count();
    let mut out = vec![
        format!("{done} of {} model(s) done.", states.len()),
        String::new(),
    ];
    out.extend(lines);
    out.join("\n")
}

/// Whether a tool batch ran `check_3d`.
pub fn ran_check_3d<'a>(names: impl IntoIterator<Item = &'a str>) -> bool {
    names.into_iter().any(|n| n == "check_3d")
}

/// A stage turn's end-of-batch test (`endWhenPassing`): after a batch that
/// ran `check_3d`, judge the entry as the stage will once the turn ends, and
/// end the turn when it passes. Without it a model that has passed keeps
/// polishing until its iteration cap. A judge that fails (or a cancel) does
/// not end the turn here; the loop and the stage handle both.
pub async fn end_when_passing<'a, F, Fut>(
    names: impl IntoIterator<Item = &'a str>,
    passes: F,
) -> bool
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<bool, String>>,
{
    if !ran_check_3d(names) {
        return false;
    }
    passes().await.unwrap_or(false)
}

/// The problem when a round left no build module.
pub fn no_build_module(entry: &ModelEntry) -> String {
    format!("No {}.js was written.", entry.id)
}

/// Start (or restart, after review) an entry's build: its rounds count
/// afresh. Its attempts go on counting from `state.attempts`.
pub fn start_build(state: &mut EntryState) {
    state.status = EntryStatus::Pending;
    state.rounds = 0;
}

/// Note one judged attempt on the entry (the `judge` closure in
/// `buildEntry`). `count` is the attempts numbered so far
/// (`Attempts::count`). A kept attempt's GLB, sheet and warnings become the
/// entry's.
pub fn record_create_attempt(state: &mut EntryState, attempt: Option<&Attempt>, count: u32) {
    state.attempts = count;
    let Some(a) = attempt.filter(|a| a.kept) else {
        return;
    };
    state.kept = Some(a.n);
    state.glb = state.glb || a.verdict.glb.is_some();
    if let Some(sheet) = a.verdict.sheet_png.as_ref().filter(|s| !s.is_empty()) {
        state.sheet = Some(sheet.clone());
    }
    state.warnings = a.warnings.clone();
}

/// What the next round's repair message lists: what this round left.
pub fn round_problems(entry: &ModelEntry, last: Option<&Attempt>) -> Vec<String> {
    match last {
        Some(a) => a.problems.clone(),
        None => vec![no_build_module(entry)],
    }
}

/// The rounds are over: the entry takes its best attempt's problems, or the
/// last round's when none was judged, and is done or needs work.
pub fn finish_build(
    state: &mut EntryState,
    best: Option<&BestAttempt>,
    last_problems: Vec<String>,
) {
    state.problems = best.map_or(last_problems, |b| b.problems.clone());
    state.status = if best.is_some_and(|b| b.done) {
        EntryStatus::Done
    } else {
        EntryStatus::NeedsWork
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::attempts::fakes::{fail, pass, PNG};
    use crate::jobs::pipelines::model_generation::attempts::ModelVerdict;
    use crate::jobs::pipelines::model_generation::spec::fixtures::{entry, prop, spec_of};
    use crate::jobs::pipelines::model_generation::state::initial_entry_states;

    fn attempt(n: u32, kept: bool, v: ModelVerdict) -> Attempt {
        Attempt {
            n,
            done: v.done,
            problems: v.problems.clone(),
            warnings: v.warnings.clone(),
            kept,
            verdict: v,
        }
    }

    #[test]
    fn is_the_file_tools_and_check_3d() {
        assert_eq!(
            create_tool_allowlist(false),
            vec![
                "fs_read_text",
                "fs_list_dir",
                "fs_write_text",
                "fs_edit_text",
                "check_3d"
            ]
        );
        assert!(create_tool_allowlist(true).contains(&"draw_texture".to_string()));
        assert!(!create_tool_allowlist(false).contains(&"draw_texture".to_string()));
    }

    #[test]
    fn lists_each_model_in_the_checklist() {
        let spec = spec_of(vec![
            prop("knight", "Knight"),
            prop("crate", "Crate"),
            prop("tree", "Tree"),
            prop("rock", "Rock"),
            prop("door", "Door"),
        ]);
        let mut states = initial_entry_states(&spec);
        states[0].status = EntryStatus::Done;
        states[1].status = EntryStatus::NeedsWork;
        states[2].status = EntryStatus::Skipped;
        states[3].rounds = 1;
        let list = entry_checklist(&spec, &states, 3, Some("door"));
        let got: Vec<(&str, &str, Option<&str>)> = list
            .iter()
            .map(|l| (l.label.as_str(), l.status.as_str(), l.detail.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Knight", "done", None),
                ("Crate", "blocked", Some("needs work")),
                ("Tree", "blocked", Some("skipped")),
                ("Rock", "running", Some("turn 2/3")),
                ("Door", "running", None),
            ]
        );
    }

    #[test]
    fn summarises_the_stage() {
        let spec = spec_of(vec![prop("knight", "Knight"), prop("crate", "Crate")]);
        let mut states = initial_entry_states(&spec);
        states[0].status = EntryStatus::Done;
        states[1].status = EntryStatus::NeedsWork;
        states[1].problems = vec!["Missing part \"Lid\".".into(), "second".into()];
        assert_eq!(
            entry_summary(&spec, &states),
            "1 of 2 model(s) done.\n\n- knight — done\n- crate — needs work: Missing part \"Lid\"."
        );
    }

    #[tokio::test]
    async fn ends_a_turn_once_its_build_passes_and_only_after_a_check() {
        let mut judged = false;
        assert!(!end_when_passing(["fs_edit_text"], || async { Ok(true) }).await);
        assert!(
            end_when_passing(["fs_write_text", "check_3d"], || {
                judged = true;
                async { Ok(true) }
            })
            .await
        );
        assert!(judged);
        assert!(!end_when_passing(["check_3d"], || async { Ok(false) }).await);
        assert!(!end_when_passing(["check_3d"], || async { Err("no WebGL".to_string()) }).await);
    }

    #[test]
    fn a_kept_attempt_gives_the_entry_its_glb_sheet_and_warnings() {
        let spec = spec_of(vec![entry("knight")]);
        let mut state = initial_entry_states(&spec).remove(0);
        let built = ModelVerdict {
            warnings: vec!["2 meshes have no name.".into()],
            ..fail(&["Missing part \"Hip_L\"."], true)
        };
        record_create_attempt(&mut state, Some(&attempt(1, true, built)), 1);
        assert_eq!(state.attempts, 1);
        assert_eq!(state.kept, Some(1));
        assert!(state.glb);
        assert_eq!(state.sheet.as_deref(), Some(PNG));
        assert_eq!(state.warnings, vec!["2 meshes have no name."]);

        // A worse attempt is counted but changes nothing else.
        record_create_attempt(&mut state, Some(&attempt(2, false, fail(&["x"], false))), 2);
        assert_eq!((state.attempts, state.kept, state.glb), (2, Some(1), true));

        // No source at all: only the count.
        record_create_attempt(&mut state, None, 2);
        assert_eq!(state.kept, Some(1));
    }

    #[test]
    fn finishes_done_or_needs_work() {
        let e = entry("knight");
        let spec = spec_of(vec![e.clone()]);
        let mut state = initial_entry_states(&spec).remove(0);
        state.rounds = 2;
        let problems = round_problems(&e, None);
        assert_eq!(problems, vec!["No knight.js was written."]);
        finish_build(&mut state, None, problems);
        assert_eq!(state.status, EntryStatus::NeedsWork);
        assert_eq!(state.problems, vec!["No knight.js was written."]);

        let best = BestAttempt {
            n: 1,
            done: true,
            problems: vec![],
        };
        let last = attempt(2, false, pass());
        finish_build(&mut state, Some(&best), round_problems(&e, Some(&last)));
        assert_eq!(state.status, EntryStatus::Done);
        assert!(state.problems.is_empty());

        start_build(&mut state);
        assert_eq!((state.status, state.rounds), (EntryStatus::Pending, 0));
    }
}
