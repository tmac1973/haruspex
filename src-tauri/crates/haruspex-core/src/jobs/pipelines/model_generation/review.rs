//! The attended review's decisions. Ports the pure parts of
//! `src/lib/agent/jobs/types/model-generation/review.ts`.
//!
//! After creation, before animation, the user looks at each model's render
//! sheet and keeps it, skips it, or types a note to have it rebuilt. Every
//! answer is collected first, so the user is not kept waiting on a build
//! between questions; then the noted models are rebuilt and shown again,
//! until every answer is Keep or Skip it.
//!
//! The loop itself (ask, rebuild, ask again) runs turns, so it belongs to the
//! run: [`review_indices`] gives the first round's entries,
//! [`review_question`] each question, [`ReviewAnswer::from_reply`] and
//! [`verdict_of`] read each answer, and [`apply_verdicts`] gives the next
//! round's entries (the rebuilt ones).

use crate::jobs::specs::assets::js_trim;

use super::config::ModelRunMode;
use super::spec::ModelEntry;
use super::state::{EntryState, EntryStatus};

pub const KEEP: &str = "Keep";
pub const SKIP: &str = "Skip it";

/// Whether this run stops for the review: Attended, and started by a
/// person. A chained run has nobody waiting on it.
pub fn is_attended(trigger: &str, run_mode: ModelRunMode) -> bool {
    trigger != "chained" && run_mode == ModelRunMode::Attended
}

/// One option of a review question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewOption {
    pub label: &'static str,
    pub description: Option<&'static str>,
    pub recommended: bool,
}

/// The question for one model (`UserQuestionRequest` in the window).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewQuestion {
    pub question: String,
    /// The open problems, for a model that needs work.
    pub body: Option<String>,
    /// The render sheet as a PNG data URL, when it built.
    pub image_url: Option<String>,
    pub options: Vec<ReviewOption>,
}

/// The question for one model: its sheet, and its open problems when it
/// needs work (`reviewQuestion`).
pub fn review_question(entry: &ModelEntry, state: &EntryState) -> ReviewQuestion {
    let body = (state.status == EntryStatus::NeedsWork && !state.problems.is_empty()).then(|| {
        let mut lines = vec!["Open problems:".to_string(), String::new()];
        lines.extend(state.problems.iter().map(|p| format!("- {p}")));
        lines.join("\n")
    });
    ReviewQuestion {
        question: format!("{}: keep this model?", entry.title),
        body,
        image_url: state.sheet.clone().filter(|s| !s.is_empty()),
        options: vec![
            ReviewOption {
                label: KEEP,
                description: None,
                recommended: true,
            },
            ReviewOption {
                label: SKIP,
                description: Some("Leave it out of animation and the report marks it skipped."),
                recommended: false,
            },
        ],
    }
}

/// What the user answered (`UserAnswer`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewAnswer {
    /// The labels of the options they chose.
    Selected(Vec<String>),
    /// What they typed instead.
    FreeText(String),
}

impl ReviewAnswer {
    /// An answer as core's `ask_user` gives it, one string: an offered label
    /// is a choice, anything else is typed text. So a note that is exactly
    /// "Keep" reads as Keep.
    pub fn from_reply(reply: &str) -> Self {
        if reply == KEEP || reply == SKIP {
            Self::Selected(vec![reply.to_string()])
        } else {
            Self::FreeText(reply.to_string())
        }
    }
}

/// What one answer asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewVerdict {
    Keep,
    Skip,
    Rebuild { note: String },
}

/// What an answer asks for. A typed answer is a rebuild note; an empty one
/// keeps the model. `None` for a choice that was not offered: the run ends
/// then rather than guess.
pub fn verdict_of(answer: &ReviewAnswer) -> Option<ReviewVerdict> {
    match answer {
        ReviewAnswer::FreeText(text) => {
            let note = js_trim(text);
            Some(if note.is_empty() {
                ReviewVerdict::Keep
            } else {
                ReviewVerdict::Rebuild {
                    note: note.to_string(),
                }
            })
        }
        ReviewAnswer::Selected(labels) => match labels.first().map(String::as_str) {
            Some(KEEP) => Some(ReviewVerdict::Keep),
            Some(SKIP) => Some(ReviewVerdict::Skip),
            _ => None,
        },
    }
}

/// The entries the first round asks about: every one not skipped.
pub fn review_indices(states: &[EntryState]) -> Vec<usize> {
    states
        .iter()
        .enumerate()
        .filter(|(_, s)| s.status != EntryStatus::Skipped)
        .map(|(i, _)| i)
        .collect()
}

/// Apply one round's answers, given by entry index in the order asked: mark
/// the skipped ones skipped and keep each note. The entries to rebuild, in
/// that order; they are the next round's questions.
pub fn apply_verdicts(
    states: &mut [EntryState],
    verdicts: &[(usize, ReviewVerdict)],
) -> Vec<usize> {
    let mut rebuild = Vec::new();
    for (i, v) in verdicts {
        match v {
            ReviewVerdict::Keep => {}
            ReviewVerdict::Skip => states[*i].status = EntryStatus::Skipped,
            ReviewVerdict::Rebuild { note } => {
                states[*i].note = Some(note.clone());
                rebuild.push(*i);
            }
        }
    }
    rebuild
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::fixtures::{prop, spec_of};
    use crate::jobs::pipelines::model_generation::state::initial_entry_states;

    const SHEET: &str = "data:image/png;base64,iVBORw0KGgo=";

    fn built() -> (
        crate::jobs::pipelines::model_generation::spec::ModelSpec,
        Vec<EntryState>,
    ) {
        let spec = spec_of(vec![prop("knight", "Knight"), prop("crate", "Crate")]);
        let mut states = initial_entry_states(&spec);
        for s in &mut states {
            s.status = EntryStatus::Done;
            s.rounds = 1;
            s.sheet = Some(SHEET.into());
        }
        (spec, states)
    }

    #[test]
    fn asks_with_the_sheet_and_keep_first() {
        let (spec, states) = built();
        let q = review_question(&spec.entries[0], &states[0]);
        assert_eq!(q.question, "Knight: keep this model?");
        assert_eq!(q.image_url.as_deref(), Some(SHEET));
        let labels: Vec<&str> = q.options.iter().map(|o| o.label).collect();
        assert_eq!(labels, vec!["Keep", "Skip it"]);
        assert!(q.options[0].recommended);
        assert_eq!(q.body, None);
    }

    #[test]
    fn lists_a_needs_work_models_open_problems_and_shows_no_image_when_nothing_built() {
        let (spec, mut states) = built();
        states[0].status = EntryStatus::NeedsWork;
        states[0].problems = vec!["No knight.js was written.".into()];
        states[0].sheet = None;
        let q = review_question(&spec.entries[0], &states[0]);
        assert_eq!(
            q.body.as_deref(),
            Some("Open problems:\n\n- No knight.js was written.")
        );
        assert_eq!(q.image_url, None);
    }

    #[test]
    fn reads_each_answer() {
        let v = |a: ReviewAnswer| verdict_of(&a);
        assert_eq!(
            v(ReviewAnswer::from_reply("Keep")),
            Some(ReviewVerdict::Keep)
        );
        assert_eq!(
            v(ReviewAnswer::from_reply("Skip it")),
            Some(ReviewVerdict::Skip)
        );
        assert_eq!(
            v(ReviewAnswer::from_reply(" Make the helmet taller. ")),
            Some(ReviewVerdict::Rebuild {
                note: "Make the helmet taller.".into()
            })
        );
        assert_eq!(v(ReviewAnswer::from_reply("  ")), Some(ReviewVerdict::Keep));
        assert_eq!(v(ReviewAnswer::Selected(vec!["Maybe".into()])), None);
        assert_eq!(v(ReviewAnswer::Selected(vec![])), None);
    }

    #[test]
    fn skips_and_notes_and_rebuilds_only_the_noted_ones() {
        let (_, mut states) = built();
        assert_eq!(review_indices(&states), vec![0, 1]);
        let rebuild = apply_verdicts(
            &mut states,
            &[
                (
                    0,
                    ReviewVerdict::Rebuild {
                        note: "Taller.".into(),
                    },
                ),
                (1, ReviewVerdict::Skip),
            ],
        );
        assert_eq!(rebuild, vec![0]);
        assert_eq!(states[0].note.as_deref(), Some("Taller."));
        assert_eq!(states[1].status, EntryStatus::Skipped);
        assert_eq!(review_indices(&states), vec![0]);
    }

    #[test]
    fn stops_only_an_attended_run_a_person_started() {
        assert!(is_attended("manual", ModelRunMode::Attended));
        assert!(!is_attended("chained", ModelRunMode::Attended));
        assert!(!is_attended("manual", ModelRunMode::Unattended));
    }
}
