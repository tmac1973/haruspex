//! Where each spec entry stands in a 3D models run. Ports
//! `src/lib/agent/jobs/types/model-generation/state.ts`.
//!
//! The creation stage fills these in, the review changes them, and animation
//! and the report read them.

use super::spec::ModelSpec;

/// Where one entry stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryStatus {
    Pending,
    Done,
    NeedsWork,
    Skipped,
}

/// Where an entry's clips stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipsStatus {
    Pending,
    Done,
    NeedsWork,
}

/// How an entry's clips went, once the animation stage has run on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipsState {
    pub status: ClipsStatus,
    /// What kept the clips from done at their last check.
    pub problems: Vec<String>,
    pub rounds: u32,
    /// The clips whose motion sheet was written.
    pub sheets: Vec<String>,
    /// Animation attempts judged, each kept under `attempts/animate-NN/`.
    pub attempts: u32,
    /// The attempt whose files are the main ones, or `None` before any.
    pub kept: Option<u32>,
}

impl ClipsState {
    /// The state the animation stage starts an entry with.
    pub fn pending() -> Self {
        Self {
            status: ClipsStatus::Pending,
            problems: Vec::new(),
            rounds: 0,
            sheets: Vec::new(),
            attempts: 0,
            kept: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryState {
    pub id: String,
    pub status: EntryStatus,
    /// What kept it from done at its last check; empty when done.
    pub problems: Vec<String>,
    /// Turns spent on it in the current build. A rebuild after review counts
    /// afresh.
    pub rounds: u32,
    /// The user's rebuild note from the review.
    pub note: Option<String>,
    /// The last render sheet, as a PNG data URL, or `None` when nothing
    /// built.
    pub sheet: Option<String>,
    /// Whether `<id>.glb` was written by this run.
    pub glb: bool,
    /// What the last check reported that does not block.
    pub warnings: Vec<String>,
    /// Creation attempts judged, each kept under `attempts/create-NN/`. A
    /// rebuild goes on counting.
    pub attempts: u32,
    /// The creation attempt whose files are the main ones, or `None` before
    /// any.
    pub kept: Option<u32>,
    /// The animation stage's result; `None` when it did not animate this
    /// entry.
    pub clips: Option<ClipsState>,
}

/// One pending state per entry, in spec order.
pub fn initial_entry_states(spec: &ModelSpec) -> Vec<EntryState> {
    spec.entries
        .iter()
        .map(|e| EntryState {
            id: e.id.clone(),
            status: EntryStatus::Pending,
            problems: Vec::new(),
            rounds: 0,
            note: None,
            sheet: None,
            glb: false,
            warnings: Vec::new(),
            attempts: 0,
            kept: None,
            clips: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::fixtures::spec;

    #[test]
    fn starts_every_entry_pending_in_spec_order() {
        let states = initial_entry_states(&spec());
        let ids: Vec<&str> = states.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["fox", "crate"]);
        assert!(states
            .iter()
            .all(|s| s.status == EntryStatus::Pending && s.clips.is_none() && !s.glb));
    }
}
