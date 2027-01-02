//! The animation stage's decisions: the parts of the stage that run no turn.
//!
//! The stage writes clips for every built model that needs them, on the
//! animation model. The animator writes `<id>.anim.js` beside the build
//! module and checks each clip with `check_3d`; the judge decides in code
//! whether the clips are done. The build module is creation's: it is hashed
//! before the first turn ([`BuildGuard`]), and a turn that changes it has it
//! put back and is told so. Every judged attempt is kept, and the best one
//! is what stays ([`super::attempts`]).

use std::path::Path;

use crate::events::ChecklistEntry;
use crate::hash_util::sha256_bytes;

use super::attempts::{Attempt, BestAttempt};
use super::io::{read_model_bytes, write_model_bytes};
use super::spec::{ModelEntry, ModelSpec};
use super::state::{ClipsState, ClipsStatus, EntryState, EntryStatus};

/// What an animation turn may use: the model's files and the checker.
pub const ANIMATE_TOOLS: [&str; 5] = [
    "fs_read_text",
    "fs_list_dir",
    "fs_write_text",
    "fs_edit_text",
    "check_3d",
];

/// The turn kind an animation turn runs as.
pub const ANIMATE_TURN_KIND: &str = "models.animate";

/// The animation turn's tools.
pub fn animate_tool_allowlist() -> Vec<String> {
    ANIMATE_TOOLS.iter().map(|t| t.to_string()).collect()
}

/// The step's description once the stage knows its model.
pub fn animate_stage_description(model_label: &str) -> String {
    format!("Animate the models with clips · {model_label}")
}

/// What the report says of the clips of a model made from a picture, until
/// the job can give it a skeleton (phases 6 and 7 of `plan/picture-models-job`).
pub const NO_CLIPS_FROM_PICTURE: &str =
    "The job can't animate a model made from a picture yet, so it has no clips.";

/// Mark the clips of a model this stage can't animate yet.
pub fn leave_unanimated(state: &mut EntryState) {
    state.clips = Some(ClipsState {
        status: ClipsStatus::NeedsWork,
        problems: vec![NO_CLIPS_FROM_PICTURE.into()],
        ..ClipsState::pending()
    });
}

/// Whether the stage animates this entry: built, kept, and with clips to
/// make.
pub fn wants_clips(entry: &ModelEntry, state: &EntryState) -> bool {
    !entry.clips.is_empty() && state.status != EntryStatus::Skipped && state.glb
}

fn line(label: &str, status: &str, detail: Option<String>) -> ChecklistEntry {
    ChecklistEntry {
        label: label.to_string(),
        status: status.to_string(),
        detail,
    }
}

/// The animated entries' lines in the step's checklist (`clipsChecklist`).
pub fn clips_checklist(
    spec: &ModelSpec,
    states: &[EntryState],
    rounds: u32,
    running: Option<&str>,
) -> Vec<ChecklistEntry> {
    spec.entries
        .iter()
        .zip(states)
        .filter(|(entry, state)| wants_clips(entry, state))
        .map(|(entry, state)| {
            let clips = state.clips.as_ref();
            match clips.map(|c| c.status) {
                Some(ClipsStatus::Done) => line(&entry.title, "done", None),
                Some(ClipsStatus::NeedsWork) => {
                    line(&entry.title, "blocked", Some("needs work".into()))
                }
                _ if Some(entry.id.as_str()) != running => line(&entry.title, "todo", None),
                _ => {
                    let round = clips.map_or(0, |c| c.rounds) + 1;
                    line(
                        &entry.title,
                        "running",
                        Some(format!("turn {round}/{rounds}")),
                    )
                }
            }
        })
        .collect()
}

/// "2 of 2 animated model(s) done.", or why nothing was animated
/// (`clipsSummary`).
pub fn clips_summary(spec: &ModelSpec, states: &[EntryState]) -> String {
    let animated: Vec<&ClipsState> = states.iter().filter_map(|s| s.clips.as_ref()).collect();
    if animated.is_empty() {
        return "Skipped — no built model has clips.".into();
    }
    let done = animated
        .iter()
        .filter(|c| c.status == ClipsStatus::Done)
        .count();
    let mut lines = vec![
        format!("{done} of {} animated model(s) done.", animated.len()),
        String::new(),
    ];
    for (e, s) in spec.entries.iter().zip(states) {
        let Some(c) = &s.clips else {
            continue;
        };
        let open = match c.problems.first() {
            Some(p) if c.status == ClipsStatus::NeedsWork => format!(": {p}"),
            _ => String::new(),
        };
        let word = if c.status == ClipsStatus::Done {
            "done"
        } else {
            "needs work"
        };
        lines.push(format!("- {} — {word}{open}", e.id));
    }
    lines.join("\n")
}

/// The problem when a turn changed the build module.
pub fn build_changed(entry: &ModelEntry) -> String {
    format!(
        "{}.js was changed; it was put back. Change only {}.anim.js.",
        entry.id, entry.id
    )
}

/// The problem when a round left no animation module.
pub fn no_anim_module(entry: &ModelEntry) -> String {
    format!("No {}.anim.js was written.", entry.id)
}

/// The build module as creation left it, so a turn that changes it can be
/// caught and undone.
pub struct BuildGuard {
    /// The module's bytes before the first turn.
    pub original: Vec<u8>,
    hash: String,
}

impl BuildGuard {
    /// Read the entry's build module. `Err` when there is none: the stage
    /// animates only built entries.
    pub async fn read(workdir: &Path, entry: &ModelEntry) -> Result<Self, String> {
        let original = read_model_bytes(workdir, &entry.files().build).await?;
        Ok(Self {
            hash: sha256_bytes(&original),
            original,
        })
    }

    /// The module as text, for the first message. Decoded as `TextDecoder`
    /// does: a leading byte-order mark dropped, bad bytes replaced.
    pub fn source(&self) -> String {
        let bytes = self
            .original
            .strip_prefix(b"\xEF\xBB\xBF")
            .unwrap_or(&self.original);
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Whether the module is still what creation left. A missing one is not.
    pub async fn untouched(&self, workdir: &Path, entry: &ModelEntry) -> bool {
        match read_model_bytes(workdir, &entry.files().build).await {
            Ok(now) => sha256_bytes(&now) == self.hash,
            Err(_) => false,
        }
    }

    /// Put creation's module back.
    pub async fn restore(&self, workdir: &Path, entry: &ModelEntry) -> Result<(), String> {
        write_model_bytes(workdir, &entry.files().build, &self.original).await
    }
}

/// Start an entry's clips: a fresh [`ClipsState`].
pub fn start_clips(state: &mut EntryState) {
    state.clips = Some(ClipsState::pending());
}

/// Note one judged attempt on the entry's clips (the `judge` closure in
/// `animateEntry`). `count` is the attempts numbered so far. A kept
/// attempt's clip sheets and warnings become the entry's.
pub fn record_animate_attempt(state: &mut EntryState, attempt: Option<&Attempt>, count: u32) {
    let clips = state.clips.get_or_insert_with(ClipsState::pending);
    clips.attempts = count;
    let Some(a) = attempt.filter(|a| a.kept) else {
        return;
    };
    clips.kept = Some(a.n);
    clips.sheets = a
        .verdict
        .clip_sheets
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    state.warnings = a.warnings.clone();
}

/// What a round leaves for the next one's repair message: a changed build
/// module (already put back), then the last judge's problems, or that no
/// animation module was written. The run stores them as the clips'
/// `problems` each round.
pub fn round_problems(
    entry: &ModelEntry,
    build_was_changed: bool,
    last: Option<&Attempt>,
) -> Vec<String> {
    let mut problems = Vec::new();
    if build_was_changed {
        problems.push(build_changed(entry));
    }
    match last {
        Some(a) => problems.extend(a.problems.iter().cloned()),
        None => problems.push(no_anim_module(entry)),
    }
    problems
}

/// The rounds are over: the clips take their best attempt's problems, and
/// clips that are not done leave the entry needing work.
pub fn finish_clips(state: &mut EntryState, best: Option<&BestAttempt>) {
    let done = best.is_some_and(|b| b.done);
    let clips = state.clips.get_or_insert_with(ClipsState::pending);
    if let Some(b) = best {
        clips.problems = b.problems.clone();
    }
    clips.status = if done {
        ClipsStatus::Done
    } else {
        ClipsStatus::NeedsWork
    };
    if !done {
        state.status = EntryStatus::NeedsWork;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::attempts::fakes::{fail, pass, PNG};
    use crate::jobs::pipelines::model_generation::attempts::ModelVerdict;
    use crate::jobs::pipelines::model_generation::spec::fixtures::{entry, prop, spec_of};
    use crate::jobs::pipelines::model_generation::state::initial_entry_states;

    fn built(spec: &ModelSpec) -> Vec<EntryState> {
        let mut states = initial_entry_states(spec);
        for s in &mut states {
            s.status = EntryStatus::Done;
            s.glb = true;
        }
        states
    }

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
    fn animates_only_built_kept_entries_with_clips() {
        let spec = spec_of(vec![entry("knight"), prop("crate", "Crate")]);
        let mut states = built(&spec);
        assert!(wants_clips(&spec.entries[0], &states[0]));
        assert!(!wants_clips(&spec.entries[1], &states[1]));
        states[0].status = EntryStatus::Skipped;
        assert!(!wants_clips(&spec.entries[0], &states[0]));
        states[0].status = EntryStatus::NeedsWork;
        states[0].glb = false;
        assert!(!wants_clips(&spec.entries[0], &states[0]));
        assert_eq!(
            clips_summary(&spec, &states),
            "Skipped — no built model has clips."
        );
    }

    #[test]
    fn lists_the_animated_entries_in_the_checklist() {
        let spec = spec_of(vec![
            entry("knight"),
            prop("crate", "Crate"),
            entry("imp"),
            entry("fox"),
        ]);
        let mut states = built(&spec);
        start_clips(&mut states[0]);
        states[0].clips.as_mut().unwrap().rounds = 1;
        start_clips(&mut states[3]);
        states[3].clips.as_mut().unwrap().status = ClipsStatus::Done;
        let list = clips_checklist(&spec, &states, 3, Some("knight"));
        let got: Vec<(&str, Option<&str>)> = list
            .iter()
            .map(|l| (l.status.as_str(), l.detail.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("running", Some("turn 2/3")),
                ("todo", None),
                ("done", None)
            ]
        );
    }

    #[test]
    fn keeps_the_sheets_and_warnings_of_a_kept_attempt() {
        let spec = spec_of(vec![entry("knight")]);
        let mut states = built(&spec);
        start_clips(&mut states[0]);
        let walk = ModelVerdict {
            clip_sheets: vec![("Walk".into(), PNG.into())],
            warnings: vec!["Clip \"Walk\": slides.".into()],
            ..pass()
        };
        record_animate_attempt(&mut states[0], Some(&attempt(1, true, walk)), 1);
        let clips = states[0].clips.clone().unwrap();
        assert_eq!((clips.attempts, clips.kept), (1, Some(1)));
        assert_eq!(clips.sheets, vec!["Walk"]);
        assert_eq!(states[0].warnings, vec!["Clip \"Walk\": slides."]);

        record_animate_attempt(
            &mut states[0],
            Some(&attempt(2, false, fail(&["x"], false))),
            2,
        );
        let clips = states[0].clips.clone().unwrap();
        assert_eq!((clips.attempts, clips.kept), (2, Some(1)));
    }

    #[test]
    fn tells_the_next_round_what_this_one_left() {
        let e = entry("knight");
        assert_eq!(
            round_problems(&e, true, None),
            vec![
                "knight.js was changed; it was put back. Change only knight.anim.js.",
                "No knight.anim.js was written."
            ]
        );
        let last = attempt(1, true, fail(&["Missing clip \"Walk\"."], false));
        assert_eq!(
            round_problems(&e, false, Some(&last)),
            vec!["Missing clip \"Walk\"."]
        );
    }

    #[test]
    fn clips_not_done_leave_the_entry_needing_work() {
        let spec = spec_of(vec![entry("knight"), entry("imp")]);
        let mut states = built(&spec);
        start_clips(&mut states[0]);
        states[0].clips.as_mut().unwrap().problems = vec!["No knight.anim.js was written.".into()];
        finish_clips(&mut states[0], None);
        assert_eq!(states[0].status, EntryStatus::NeedsWork);
        let c = states[0].clips.clone().unwrap();
        assert_eq!(c.status, ClipsStatus::NeedsWork);
        assert_eq!(c.problems, vec!["No knight.anim.js was written."]);

        start_clips(&mut states[1]);
        let best = BestAttempt {
            n: 1,
            done: true,
            problems: vec![],
        };
        finish_clips(&mut states[1], Some(&best));
        assert_eq!(states[1].status, EntryStatus::Done);
        assert_eq!(
            clips_summary(&spec, &states),
            "1 of 2 animated model(s) done.\n\n- knight — needs work: No knight.anim.js was \
             written.\n- imp — done"
        );
    }

    #[tokio::test]
    async fn guards_the_build_module() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path();
        let e = entry("knight");
        assert!(BuildGuard::read(w, &e).await.is_err());
        write_model_bytes(w, &e.files().build, b"// Hip_L")
            .await
            .unwrap();
        let guard = BuildGuard::read(w, &e).await.unwrap();
        assert_eq!(guard.source(), "// Hip_L");
        assert!(guard.untouched(w, &e).await);
        write_model_bytes(w, &e.files().build, b"changed")
            .await
            .unwrap();
        assert!(!guard.untouched(w, &e).await);
        guard.restore(w, &e).await.unwrap();
        assert!(guard.untouched(w, &e).await);
        std::fs::remove_file(w.join(e.files().build)).unwrap();
        assert!(!guard.untouched(w, &e).await);
    }
}
