//! What each stage hands the report. Ports
//! `src/lib/agent/jobs/types/asset-generation/types.ts`.
//!
//! Structures, not prose. The report needs to say whether the anchor was
//! reused or generated and whether a human approved it, and scraping that
//! back out of a stage's human-readable output is how a report comes to say
//! something the run did not do.
//!
//! Each serializes as the TypeScript's does (camelCase), so a run's result
//! reads the same whichever side ran it.

use serde::Serialize;
use serde_json::Value;

/// Where the run got its style anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AnchorSource {
    Reused,
    Generated,
}

/// Who accepted the anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AnchorApproval {
    Approved,
    /// An unattended run accepted the first one unseen.
    Auto,
}

/// How the run got its style anchor.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorOutcome {
    pub source: AnchorSource,
    pub approval: AnchorApproval,
    /// Generations spent. 0 when reused.
    pub attempts: u32,
    /// Anchors thrown away because their palette had collapsed onto one hue.
    ///
    /// Recorded rather than silent: a run that needed four attempts to get a
    /// usable palette is telling you the style prompt describes a scene.
    pub rejected: u32,
    pub palette_size: u32,
    /// Where the committed anchor lives, relative to the working directory.
    pub image_path: String,
    pub recipe_path: String,
}

/// What became of one asset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryStatus {
    Done,
    Skipped,
    Unresolved,
    Failed,
}

/// What happened to one asset. Filled in by the generation loop.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryOutcome {
    pub id: String,
    pub status: EntryStatus,
    pub attempts: u32,
    /// The seed the backend resolved. `None` when nothing was ever generated.
    pub seed: Option<u64>,
    pub duration_ms: u64,
    /// Coherence layers this entry had to do without, in plain words.
    pub degraded: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Unresolved, but its best rejected attempt was written to `out` so there
    /// is something to load. The spec marks it `rejected` for review.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<bool>,
    /// Drawn by code from a recipe rather than by the image model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_drawn: Option<bool>,
    /// A code-drawn texture's tile files, `out` first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variants: Option<Vec<String>>,
    /// The recipe, when the judge's no made the run revise it. Kept as the
    /// model wrote it, as the spec keeps recipes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipe: Option<Value>,
    /// What the revised recipe draws, for the spec.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drawn: Option<String>,
}

impl EntryOutcome {
    /// An outcome with only the required fields, for a stage to fill in.
    pub fn new(id: impl Into<String>, status: EntryStatus) -> Self {
        Self {
            id: id.into(),
            status,
            attempts: 0,
            seed: None,
            duration_ms: 0,
            degraded: Vec::new(),
            reason: None,
            kept: None,
            code_drawn: None,
            variants: None,
            recipe: None,
            drawn: None,
        }
    }
}

/// One generation of one sheet. A sheet whose cells failed is generated again
/// with only those subjects, so one sheet can have several of these.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetOutcome {
    pub id: String,
    /// 1 for the first generation of this sheet, 2 for its first retry.
    pub round: u32,
    /// The entries asked for, in order.
    pub subjects: Vec<String>,
    /// Every subject cut cleanly where it was asked for.
    pub exact: bool,
    /// The sheet came back opaque and its backdrop had to be keyed.
    pub keyed: bool,
    pub missing: u32,
    pub merged: u32,
    /// Cut, but rejected by the quality gate or the judge.
    pub rejected: u32,
    pub seed: Option<u64>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn outcomes_serialize_as_the_typescript_names_them() {
        let mut e = EntryOutcome::new("rat", EntryStatus::Unresolved);
        e.code_drawn = Some(true);
        e.duration_ms = 12;
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            json!({
                "id": "rat", "status": "unresolved", "attempts": 0, "seed": null,
                "durationMs": 12, "degraded": [], "codeDrawn": true
            })
        );
        let a = AnchorOutcome {
            source: AnchorSource::Reused,
            approval: AnchorApproval::Auto,
            attempts: 0,
            rejected: 0,
            palette_size: 16,
            image_path: "a.png".into(),
            recipe_path: "a.json".into(),
        };
        let v = serde_json::to_value(&a).unwrap();
        assert_eq!(v["source"], "reused");
        assert_eq!(v["approval"], "auto");
        assert_eq!(v["paletteSize"], 16);
        assert_eq!(v["imagePath"], "a.png");
    }
}
