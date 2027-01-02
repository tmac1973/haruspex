//! Which way each model is made: as code, or from a reference picture that a
//! 3D server turns into a model.
//!
//! The job's setting ([`ModelsFrom`]) steers the spec the job writes itself.
//! The model proposes, and [`settle`] corrects it here, in one place. A spec
//! someone wrote decides for itself, whatever the setting: `validate` holds
//! it to the same rule.
//!
//! The rule: a model made from a picture is one skin with no pivots. It gets
//! a skeleton only when it is human-like, so without one it can't have clips.

use super::spec::{MadeFrom, ModelClip, ModelSpec};

/// What the job makes from pictures (`models_from`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelsFrom {
    /// Nothing: every model is code.
    #[default]
    Code,
    /// Human-like characters.
    Characters,
    /// Everything that can be.
    All,
}

impl ModelsFrom {
    /// Anything unrecognised is code: a malformed config must not send a run
    /// to servers nobody set up.
    pub fn parse(s: Option<&str>) -> Self {
        match s {
            Some("characters") => Self::Characters,
            Some("all") => Self::All,
            _ => Self::Code,
        }
    }
}

/// Correct a submitted spec's routes to what the setting allows and what can
/// be made.
pub fn settle(spec: &mut ModelSpec, from: ModelsFrom) {
    for e in &mut spec.entries {
        let picture = match from {
            ModelsFrom::Code => false,
            ModelsFrom::Characters => e.humanoid,
            ModelsFrom::All => e.made_from != MadeFrom::Code && (e.humanoid || e.clips.is_empty()),
        };
        if picture {
            e.made_from = MadeFrom::Picture;
            e.parts.clear();
        } else {
            e.made_from = MadeFrom::Code;
            e.humanoid = false;
        }
        if from == ModelsFrom::Code {
            e.held_by = None;
        }
    }
    add_idles(spec);
}

/// Give each animated model made from a picture an `Idle` when it has none.
/// Its one-shots start and end on Idle's first pose, and without one that is
/// the T-pose it was made in, which no attack or wave can start from.
pub fn add_idles(spec: &mut ModelSpec) {
    for e in &mut spec.entries {
        // As the checker finds it: a looping clip named so.
        let idle = |c: &ModelClip| c.looping && c.name.to_lowercase().contains("idle");
        if e.made_from != MadeFrom::Picture || e.clips.is_empty() || e.clips.iter().any(idle) {
            continue;
        }
        e.clips.insert(
            0,
            ModelClip {
                name: "Idle".into(),
                seconds: 3.0,
                looping: true,
                airborne: None,
                action: "stands at ease, arms hanging, breathing slowly".into(),
            },
        );
    }
}

/// The error for a spec with models this version can't make yet, or `None`.
/// The steps that make them come with the next phase of the plan in
/// `plan/picture-models-job`; without this, such a model would be built as
/// code, which the spec did not ask for.
pub fn not_ready(spec: &ModelSpec) -> Option<String> {
    let ids: Vec<&str> = spec
        .entries
        .iter()
        .filter(|e| e.made_from == MadeFrom::Picture)
        .map(|e| e.id.as_str())
        .collect();
    (!ids.is_empty()).then(|| {
        format!(
            "The 3D models job can't make models from pictures yet: {}. Set made_from to \
             \"code\", or leave it out.",
            ids.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::fixtures::{entry, prop, spec_of};
    use crate::jobs::pipelines::model_generation::spec::{HeldBy, ModelEntry};
    use crate::jobs::pipelines::model_generation::validate::validate_model_spec;

    /// A human-like ogre that walks, a fox that walks, a crate, and the
    /// ogre's hammer, as a model would submit them.
    fn submitted() -> ModelSpec {
        let ogre = ModelEntry {
            humanoid: true,
            ..entry("ogre")
        };
        let hammer = ModelEntry {
            held_by: Some(HeldBy {
                id: "ogre".into(),
                hand: "right".into(),
            }),
            ..prop("hammer", "Hammer")
        };
        let mut all = vec![ogre, entry("fox"), prop("crate", "Crate"), hammer];
        for e in &mut all {
            e.made_from = MadeFrom::Picture;
        }
        spec_of(all)
    }

    fn settled(from: ModelsFrom) -> ModelSpec {
        let mut s = submitted();
        settle(&mut s, from);
        assert_eq!(validate_model_spec(&s), Vec::<String>::new());
        s
    }

    fn pictures(s: &ModelSpec) -> Vec<&str> {
        s.entries
            .iter()
            .filter(|e| e.made_from == MadeFrom::Picture)
            .map(|e| e.id.as_str())
            .collect()
    }

    #[test]
    fn reads_the_setting_and_anything_else_as_code() {
        assert_eq!(
            ModelsFrom::parse(Some("characters")),
            ModelsFrom::Characters
        );
        assert_eq!(ModelsFrom::parse(Some("all")), ModelsFrom::All);
        for other in [None, Some("code"), Some("pictures")] {
            assert_eq!(ModelsFrom::parse(other), ModelsFrom::Code);
        }
    }

    #[test]
    fn code_makes_nothing_from_a_picture_whatever_was_submitted() {
        let s = settled(ModelsFrom::Code);
        assert!(pictures(&s).is_empty());
        assert!(s.entries.iter().all(|e| !e.humanoid && e.held_by.is_none()));
        assert_eq!(s.entries[0].parts, entry("ogre").parts);
    }

    #[test]
    fn characters_are_the_human_like_ones() {
        let mut s = submitted();
        // The setting decides for a character, not the submission.
        s.entries[0].made_from = MadeFrom::Code;
        settle(&mut s, ModelsFrom::Characters);
        assert_eq!(pictures(&s), ["ogre"]);
        assert!(s.entries[3].held_by.is_some());
    }

    #[test]
    fn all_leaves_out_what_moves_and_is_not_human_like() {
        let s = settled(ModelsFrom::All);
        assert_eq!(pictures(&s), ["ogre", "crate", "hammer"]);
        assert!(!s.entries[1].parts.is_empty());
    }

    #[test]
    fn all_keeps_a_model_submitted_as_code() {
        let mut s = submitted();
        s.entries[2].made_from = MadeFrom::Code;
        settle(&mut s, ModelsFrom::All);
        assert_eq!(pictures(&s), ["ogre", "hammer"]);
    }

    #[test]
    fn a_picture_made_character_has_no_parts_and_gets_an_idle() {
        let ogre = settled(ModelsFrom::Characters).entries.remove(0);
        assert!(ogre.parts.is_empty());
        let clips: Vec<&str> = ogre.clips.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(clips, ["Idle", "walk"]);

        // Its own stays the only one, and a prop gets none.
        let mut s = submitted();
        s.entries[0].clips[0].name = "Battle_idle".into();
        settle(&mut s, ModelsFrom::All);
        assert_eq!(s.entries[0].clips.len(), 1);
        assert!(s.entries[2].clips.is_empty());
    }

    #[test]
    fn names_the_models_it_cannot_make_yet() {
        assert_eq!(not_ready(&settled(ModelsFrom::Code)), None);
        let why = not_ready(&settled(ModelsFrom::Characters)).unwrap();
        assert!(why.contains("from pictures yet: ogre."), "{why}");
    }
}
