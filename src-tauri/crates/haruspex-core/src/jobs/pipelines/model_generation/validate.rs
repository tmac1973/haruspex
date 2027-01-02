//! What is wrong with a models spec, as sentences naming the entry at fault.
//! Ports `src/lib/models3d/spec/validate.ts`.
//!
//! Every message carries the id, so the user can find the entry to fix.

use std::collections::HashSet;

use crate::jobs::specs::assets::{js_number_string, js_trim};

use super::spec::{
    is_id, is_part, MadeFrom, ModelEntry, ModelSpec, MAX_CLIP_SECONDS, MAX_ENTRIES, MAX_HEIGHT_M,
    MIN_CLIP_SECONDS, MIN_HEIGHT_M,
};

/// Every problem with the spec, in entry order. Empty when it is usable.
pub fn validate_model_spec(spec: &ModelSpec) -> Vec<String> {
    let mut problems = Vec::new();
    if spec.entries.is_empty() {
        problems.push("The spec lists no models to make.".to_string());
    } else if spec.entries.len() > MAX_ENTRIES {
        problems.push(format!(
            "The spec lists {} models; a run makes at most {MAX_ENTRIES}.",
            spec.entries.len()
        ));
    }
    let mut seen: HashSet<&str> = HashSet::new();
    for e in &spec.entries {
        let at = if e.id.is_empty() { "(no id)" } else { &e.id };
        if !is_id(&e.id) {
            problems.push(format!(
                "{at}: the id must start with a letter and use only lowercase letters, digits \
                 and underscores (2-48 characters)."
            ));
        }
        if !seen.insert(&e.id) {
            problems.push(format!("{at}: duplicate id."));
        }
        problems.extend(entry_problems(at, e));
        problems.extend(held_problems(at, e, spec));
    }
    problems
}

/// What is wrong with who holds an item.
fn held_problems(at: &str, e: &ModelEntry, spec: &ModelSpec) -> Vec<String> {
    let Some(held) = &e.held_by else {
        return Vec::new();
    };
    let mut problems = Vec::new();
    if held.id == e.id {
        problems.push(format!("{at}: held_by names the model itself."));
    } else if !spec.entries.iter().any(|o| o.id == held.id) {
        problems.push(format!(
            "{at}: held_by names \"{}\", which is not in the spec.",
            held.id
        ));
    }
    if !matches!(held.hand.as_str(), "left" | "right") {
        problems.push(format!(
            "{at}: held_by needs a hand, \"left\" or \"right\"."
        ));
    }
    problems
}

/// What is wrong with how a model is made, for the parts and clips it has.
fn route_problems(at: &str, e: &ModelEntry) -> Vec<String> {
    match &e.made_from {
        // The animator moves named pivots; with none there is nothing to move.
        MadeFrom::Code if !e.clips.is_empty() && e.parts.is_empty() => {
            vec![format!("{at}: has clips but no parts for them to move.")]
        }
        MadeFrom::Code => Vec::new(),
        MadeFrom::Picture => {
            let mut problems = Vec::new();
            if !e.parts.is_empty() {
                problems.push(format!(
                    "{at}: a model made from a picture has no parts to name. Leave parts empty."
                ));
            }
            // Only a human-like model gets bones an animator can address.
            if !e.clips.is_empty() && !e.humanoid {
                problems.push(format!(
                    "{at}: has clips, so it can only be made from a picture with \"body\": \
                     \"humanoid\". Make any other model that moves from code."
                ));
            }
            problems
        }
        MadeFrom::Other(s) => vec![format!(
            "{at}: made_from is \"{s}\"; it must be \"code\" or \"picture\"."
        )],
    }
}

/// What is wrong with one entry's size, parts, clips and folder.
fn entry_problems(at: &str, e: &ModelEntry) -> Vec<String> {
    let mut problems = Vec::new();
    if !(e.height_m >= MIN_HEIGHT_M && e.height_m <= MAX_HEIGHT_M) {
        problems.push(format!(
            "{at}: height_m must be between {} and {} metres.",
            js_number_string(MIN_HEIGHT_M),
            js_number_string(MAX_HEIGHT_M)
        ));
    }

    let mut parts: HashSet<&str> = HashSet::new();
    for p in &e.parts {
        if !is_part(p) {
            problems.push(format!(
                "{at}: part \"{p}\" must start with a letter and use only letters, digits and \
                 underscores."
            ));
        }
        if !parts.insert(p) {
            problems.push(format!("{at}: part \"{p}\" is listed twice."));
        }
    }

    let mut clips: HashSet<&str> = HashSet::new();
    for c in &e.clips {
        if js_trim(&c.name).is_empty() {
            problems.push(format!("{at}: a clip has no name."));
        } else if clips.contains(c.name.as_str()) {
            problems.push(format!("{at}: clip \"{}\" is listed twice.", c.name));
        }
        clips.insert(&c.name);
        if !(c.seconds >= MIN_CLIP_SECONDS && c.seconds <= MAX_CLIP_SECONDS) {
            problems.push(format!(
                "{at}: clip \"{}\" must last between {} and {} seconds.",
                c.name,
                js_number_string(MIN_CLIP_SECONDS),
                js_number_string(MAX_CLIP_SECONDS)
            ));
        }
    }
    problems.extend(route_problems(at, e));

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::fixtures::{
        entry, prop, spec, spec_of, walk,
    };
    use crate::jobs::pipelines::model_generation::spec::{model_dir, HeldBy};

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
    fn passes_a_good_spec() {
        assert!(validate_model_spec(&spec()).is_empty());
    }

    #[test]
    fn wants_between_1_and_24_entries() {
        assert!(first(validate_model_spec(&spec_of(vec![]))).contains("no models"));
        let many = (0..25)
            .map(|i| {
                let mut e = entry(&format!("m_{i}"));
                e.dir = model_dir(&e.id);
                e
            })
            .collect();
        assert_eq!(
            first(validate_model_spec(&spec_of(many))),
            "The spec lists 25 models; a run makes at most 24."
        );
    }

    #[test]
    fn wants_slug_ids_each_used_once() {
        assert!(first(problems_for(|e| e.id = "Bad Id".into())).contains("the id must"));
        assert_eq!(
            validate_model_spec(&spec_of(vec![entry("fox"), entry("fox")])),
            vec!["fox: duplicate id."]
        );
    }

    #[test]
    fn wants_a_height_between_005_and_50_metres() {
        assert!(first(problems_for(|e| e.height_m = 0.01)).contains("height_m"));
        assert!(first(problems_for(|e| e.height_m = 51.0)).contains("height_m"));
        assert!(first(problems_for(|e| e.height_m = f64::NAN)).contains("height_m"));
        assert!(problems_for(|e| e.height_m = 50.0).is_empty());
        assert_eq!(
            first(problems_for(|e| e.height_m = 0.0)),
            "fox: height_m must be between 0.05 and 50 metres."
        );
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
        assert!(first(problems_for(|e| e.clips[0].name = " ".into())).contains("no name"));
        assert_eq!(
            first(problems_for(|e| e.clips[0].seconds = 0.1)),
            "fox: clip \"walk\" must last between 0.2 and 10 seconds."
        );
    }

    #[test]
    fn wants_a_part_for_clips_to_move() {
        assert!(first(problems_for(|e| e.parts.clear())).contains("no parts"));
    }

    #[test]
    fn a_picture_made_model_moves_only_with_a_human_like_body() {
        let made = |f: fn(&mut ModelEntry)| {
            problems_for(|e| {
                e.made_from = MadeFrom::Picture;
                e.parts.clear();
                f(e);
            })
        };
        assert!(made(|e| e.humanoid = true).is_empty());
        assert!(made(|e| e.clips.clear()).is_empty());
        assert!(first(made(|_| {})).contains("\"body\": \"humanoid\""));
        assert_eq!(
            made(|e| {
                e.humanoid = true;
                e.parts = vec!["Head".into()];
            }),
            ["fox: a model made from a picture has no parts to name. Leave parts empty."]
        );
        assert_eq!(
            problems_for(|e| e.made_from = MadeFrom::Other("clay".into())),
            ["fox: made_from is \"clay\"; it must be \"code\" or \"picture\"."]
        );
    }

    #[test]
    fn an_item_is_held_in_a_hand_of_another_model() {
        let held = |id: &str, hand: &str| {
            let mut axe = prop("axe", "Axe");
            axe.held_by = Some(HeldBy {
                id: id.into(),
                hand: hand.into(),
            });
            validate_model_spec(&spec_of(vec![axe, entry("fox")]))
        };
        assert!(held("fox", "left").is_empty());
        assert_eq!(
            held("axe", "left"),
            ["axe: held_by names the model itself."]
        );
        assert_eq!(
            held("ogre", "right"),
            ["axe: held_by names \"ogre\", which is not in the spec."]
        );
        assert_eq!(
            held("fox", "paw"),
            ["axe: held_by needs a hand, \"left\" or \"right\"."]
        );
    }

    #[test]
    fn keeps_the_folder_under_assets() {
        let dir = |d: &str| first(problems_for(|e| e.dir = d.into()));
        assert!(dir("src/fox/").contains("not under assets"));
        assert!(dir("/tmp/fox/").contains("not under assets"));
        assert!(dir("assets/../src/").contains(".."));
    }

    #[test]
    fn names_an_entry_with_no_id() {
        assert_eq!(
            first(problems_for(|e| e.id = String::new())),
            "(no id): the id must start with a letter and use only lowercase letters, digits \
             and underscores (2-48 characters)."
        );
    }
}
