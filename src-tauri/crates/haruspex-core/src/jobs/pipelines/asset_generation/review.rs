//! Replacing assets a run accepted and a person did not. Ports
//! `src/lib/agent/jobs/types/asset-generation/review.ts`.
//!
//! A run's checks and judge pass things a person rejects at a glance: a
//! player sprite with a coin stuck to it. The fix is the mechanism re-runs
//! already have. An asset whose file is missing is generated again, and
//! nothing else is touched. So review only has to make the chosen files
//! missing, without destroying them, and carry the person's note into the
//! prompt, so the next attempt is not the same roll of the dice.
//!
//! The old file is moved into a `.history` folder beside it, never deleted:
//! a regeneration can come out worse, and the one before must be recoverable.

use std::collections::HashMap;
use std::path::Path;

use async_trait::async_trait;
use chrono::NaiveDateTime;

use crate::jobs::specs::assets::{is_js_whitespace, js_trim};
use crate::tools::native::fs::resolve_path;

use super::guards::escapes_workdir;
use super::spec::AssetSpec;
use super::types::{EntryOutcome, EntryStatus};
use crate::image_ops::texture::transition_map::transition_files;

/// One asset or transition set the person wants made again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewMark {
    pub id: String,
    /// Added to the asset's prompt, e.g. "no coin, hands empty". Optional.
    pub note: Option<String>,
}

/// Where a replaced file goes: beside it, in `.history`, stamped.
pub fn history_path(out: &str, stamp: &str) -> String {
    let (dir, file) = match out.rfind('/') {
        Some(slash) => out.split_at(slash + 1),
        None => ("", out),
    };
    let (base, ext) = match file.rfind('.') {
        Some(dot) if dot > 0 => file.split_at(dot),
        _ => (file, ""),
    };
    format!("{dir}.history/{base}-{stamp}{ext}")
}

/// A filesystem-safe timestamp in local time, e.g. `20261002-203011`.
pub fn stamp(date: NaiveDateTime) -> String {
    date.format("%Y%m%d-%H%M%S").to_string()
}

/// `s` without trailing stops and whitespace (`/[.\s]+$/`).
fn strip_stops(s: &str) -> &str {
    s.trim_end_matches(|c: char| c == '.' || is_js_whitespace(c))
}

/// The prompt with a note added. The note is kept in the spec, not used
/// once: a later re-run of the same asset should not bring the coin back.
pub fn amend_prompt(prompt: &str, note: Option<&str>) -> String {
    let n = strip_stops(js_trim(note.unwrap_or("")));
    if n.is_empty() {
        return prompt.to_string();
    }
    format!("{}, {n}", strip_stops(js_trim(prompt)))
}

/// The spec with these entries' recipes removed, so the next run writes new
/// ones.
pub fn drop_recipes(spec: &AssetSpec, ids: &[String]) -> AssetSpec {
    let mut out = spec.clone();
    for e in out.entries.iter_mut().filter(|e| ids.contains(&e.id)) {
        e.recipe = None;
        e.drawn = None;
    }
    out
}

/// Each mark's note by id; a later mark for the same id wins, as a `Map`
/// built from the list does.
fn notes_of(marks: &[ReviewMark]) -> HashMap<&str, Option<&str>> {
    marks
        .iter()
        .map(|m| (m.id.as_str(), m.note.as_deref()))
        .collect()
}

/// The spec with each marked asset's note folded into its prompt.
pub fn apply_notes(spec: &AssetSpec, marks: &[ReviewMark]) -> AssetSpec {
    let notes = notes_of(marks);
    let mut out = spec.clone();
    for e in out.entries.iter_mut() {
        if let Some(note) = notes.get(e.id.as_str()) {
            e.prompt = amend_prompt(&e.prompt, *note);
        }
    }
    out
}

/// The spec with these transition sets sent back: their edge settings
/// dropped, so the next run writes new ones, and the person's note kept as
/// the set's notes, which the recipe stage reads out.
pub fn redo_sets(spec: &AssetSpec, marks: &[ReviewMark]) -> AssetSpec {
    let notes = notes_of(marks);
    let mut out = spec.clone();
    for t in out.transitions.iter_mut().flatten() {
        let Some(note) = notes.get(t.id.as_str()) else {
            continue;
        };
        t.edge = None;
        let note = js_trim(note.unwrap_or(""));
        if !note.is_empty() {
            t.notes = Some(note.to_string());
        }
    }
    out
}

/// What review does to the project, and how it starts the run.
#[async_trait]
pub trait ReviewDeps: Send + Sync {
    async fn exists(&self, rel: &str) -> bool;
    /// Move a file aside. [`move_in_workdir`] is the real one.
    async fn move_file(&self, from_rel: &str, to_rel: &str) -> Result<(), String>;
    async fn write_spec(&self, spec: &AssetSpec) -> Result<(), String>;
    /// Starts the asset job; it regenerates whatever is missing. The run's
    /// id, or `None` when none was started.
    async fn run(&self) -> Result<Option<i64>, String>;
    /// Local wall-clock time, for the `.history` stamp.
    fn now(&self) -> NaiveDateTime {
        chrono::Local::now().naive_local()
    }
}

/// A file moved aside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    pub from: String,
    pub to: String,
}

/// What review did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewResult {
    pub moved: Vec<Moved>,
    /// Ids whose prompt, or set's notes, gained a note.
    pub amended: Vec<String>,
    pub run_id: Option<i64>,
}

/// Make the marked assets missing (moved to `.history`), save their notes
/// into the spec, and start the asset job (`regenerateMarked`). The spec is
/// written before anything is moved, so a failure part-way leaves the files
/// where they were.
pub async fn regenerate_marked(
    spec: &AssetSpec,
    marks: &[ReviewMark],
    deps: &dyn ReviewDeps,
) -> Result<ReviewResult, String> {
    let entry = |id: &str| spec.entries.iter().find(|e| e.id == id);
    let set = |id: &str| spec.transitions.iter().flatten().find(|t| t.id == id);
    let chosen: Vec<ReviewMark> = marks
        .iter()
        .filter(|m| entry(&m.id).is_some())
        .cloned()
        .collect();
    let sets: Vec<ReviewMark> = marks
        .iter()
        .filter(|m| set(&m.id).is_some())
        .cloned()
        .collect();
    let amended: Vec<String> = chosen
        .iter()
        .chain(&sets)
        .filter(|m| !js_trim(m.note.as_deref().unwrap_or("")).is_empty())
        .map(|m| m.id.clone())
        .collect();
    // A code-drawn texture is made again from a new recipe, never the same
    // one: the same recipe and seed draw the same pixels. A set likewise gets
    // new edge settings.
    let redraw: Vec<String> = chosen
        .iter()
        .filter(|m| entry(&m.id).is_some_and(|e| e.recipe.is_some()))
        .map(|m| m.id.clone())
        .collect();
    if !amended.is_empty() || !redraw.is_empty() || !sets.is_empty() {
        let next = redo_sets(&drop_recipes(&apply_notes(spec, &chosen), &redraw), &sets);
        deps.write_spec(&next).await?;
    }

    let when = stamp(deps.now());
    let mut moved = Vec::new();
    for m in chosen.iter().chain(&sets) {
        let files: Vec<String> = match (entry(&m.id), set(&m.id)) {
            (Some(e), _) => e.variants.clone().unwrap_or_else(|| vec![e.out.clone()]),
            (None, Some(t)) => {
                let (sheet, map) = transition_files(&t.out);
                vec![sheet, map]
            }
            (None, None) => Vec::new(),
        };
        for out in files {
            if !deps.exists(&out).await {
                continue;
            }
            let to = history_path(&out, &when);
            deps.move_file(&out, &to).await?;
            moved.push(Moved { from: out, to });
        }
    }
    Ok(ReviewResult {
        moved,
        amended,
        run_id: deps.run().await?,
    })
}

/// Move a file inside the working folder, making the folder it goes to.
/// Refuses a path that leaves the folder; never deletes anything.
pub async fn move_in_workdir(workdir: &Path, from_rel: &str, to_rel: &str) -> Result<(), String> {
    if escapes_workdir(from_rel) || escapes_workdir(to_rel) {
        return Err(format!(
            "Not moving {from_rel} to {to_rel}: it is outside the working folder."
        ));
    }
    let from = resolve_path(from_rel, Some(workdir))?;
    let to = resolve_path(to_rel, Some(workdir))?;
    if let Some(dir) = to.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
    }
    tokio::fs::rename(&from, &to)
        .await
        .map_err(|e| format!("Could not move {from_rel} to {to_rel}: {e}"))
}

/// The spec after a run (`markRejections`): an entry whose best rejected
/// attempt was kept is marked `rejected` with why, and one generated and
/// accepted is unmarked. Entries the run skipped or could not make keep what
/// they had. `None` when nothing changed, so the file is not rewritten for
/// nothing.
pub fn mark_rejections(spec: &AssetSpec, outcomes: &[EntryOutcome]) -> Option<AssetSpec> {
    // The last outcome for an id wins, as a `Map` built from the list does.
    let by_id: HashMap<&str, &EntryOutcome> = outcomes.iter().map(|o| (o.id.as_str(), o)).collect();
    let mut changed = false;
    let mut out = spec.clone();
    for e in out.entries.iter_mut() {
        let Some(o) = by_id.get(e.id.as_str()) else {
            continue;
        };
        if o.kept == Some(true) {
            let rejected = js_trim(o.reason.as_deref().unwrap_or("rejected by the checks"));
            if e.rejected.as_deref() != Some(rejected) {
                changed = true;
                e.rejected = Some(rejected.to_string());
            }
        } else if o.status == EntryStatus::Done && e.rejected.is_some() {
            changed = true;
            e.rejected = None;
        }
    }
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::NaiveDate;
    use serde_json::json;

    use super::super::spec::fixtures::{entry, spec};
    use super::super::spec::TransitionEntry;
    use super::*;
    use crate::image_ops::profile::AssetKind;
    use crate::image_ops::texture::transition::TransitionView;
    use crate::sync_util::LockExt;

    fn the_spec() -> AssetSpec {
        let mut s = spec();
        let e = |id: &str, kind: AssetKind, prompt: &str| {
            let mut x = entry(id);
            x.kind = kind;
            x.prompt = prompt.into();
            x.out = format!(
                "assets/generated/{}/{id}.png",
                super::super::spec::kind_name(kind)
            );
            x
        };
        s.entries = vec![
            e("player", AssetKind::Sprite, "a hooded adventurer."),
            e("coin", AssetKind::Sprite, "a gold coin"),
            e("grass", AssetKind::Texture, "grass"),
        ];
        s
    }

    fn at(d: u32, h: u32, m: u32, sec: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 10, d)
            .unwrap()
            .and_hms_opt(h, m, sec)
            .unwrap()
    }

    fn mark(id: &str, note: Option<&str>) -> ReviewMark {
        ReviewMark {
            id: id.into(),
            note: note.map(String::from),
        }
    }

    #[test]
    fn history_keeps_the_file_beside_itself_stamped() {
        assert_eq!(
            history_path("assets/generated/sprite/player.png", "20261002-203011"),
            "assets/generated/sprite/.history/player-20261002-203011.png"
        );
        assert_eq!(history_path("player.png", "x"), ".history/player-x.png");
        assert_eq!(history_path("a/.env", "x"), "a/.history/.env-x");
        assert_eq!(stamp(at(2, 20, 30, 11)), "20261002-203011");
    }

    #[test]
    fn notes_are_appended_once_tidily_and_only_to_the_marked_assets() {
        assert_eq!(
            amend_prompt("a hooded adventurer.", Some("no coin, hands empty.")),
            "a hooded adventurer, no coin, hands empty"
        );
        assert_eq!(amend_prompt("a coin", Some("  ")), "a coin");
        assert_eq!(amend_prompt("a coin", None), "a coin");
        let out = apply_notes(&the_spec(), &[mark("player", Some("no coin"))]);
        let prompts: Vec<&str> = out.entries.iter().map(|e| e.prompt.as_str()).collect();
        assert_eq!(
            prompts,
            ["a hooded adventurer, no coin", "a gold coin", "grass"]
        );
    }

    /// Records what review did, in order.
    struct Deps {
        on_disk: Vec<String>,
        order: Mutex<Vec<String>>,
        written: Mutex<Vec<AssetSpec>>,
        fail_write: bool,
    }

    impl Deps {
        fn new(on_disk: &[&str]) -> Self {
            Deps {
                on_disk: on_disk.iter().map(|s| s.to_string()).collect(),
                order: Mutex::new(Vec::new()),
                written: Mutex::new(Vec::new()),
                fail_write: false,
            }
        }

        fn order(&self) -> Vec<String> {
            self.order.lock_or_recover().clone()
        }
    }

    #[async_trait]
    impl ReviewDeps for Deps {
        async fn exists(&self, rel: &str) -> bool {
            self.on_disk.iter().any(|f| f == rel)
        }
        async fn move_file(&self, from: &str, to: &str) -> Result<(), String> {
            self.order
                .lock_or_recover()
                .push(format!("move {from} -> {to}"));
            Ok(())
        }
        async fn write_spec(&self, spec: &AssetSpec) -> Result<(), String> {
            if self.fail_write {
                return Err("disk full".into());
            }
            self.order
                .lock_or_recover()
                .push(format!("spec {}", spec.entries[0].prompt));
            self.written.lock_or_recover().push(spec.clone());
            Ok(())
        }
        async fn run(&self) -> Result<Option<i64>, String> {
            self.order.lock_or_recover().push("run".into());
            Ok(Some(42))
        }
        fn now(&self) -> NaiveDateTime {
            at(2, 20, 30, 11)
        }
    }

    #[tokio::test]
    async fn saves_the_note_moves_the_file_aside_then_starts_the_run() {
        let d = Deps::new(&["assets/generated/sprite/player.png"]);
        let r = regenerate_marked(&the_spec(), &[mark("player", Some("no coin"))], &d)
            .await
            .unwrap();
        assert_eq!(
            d.order(),
            [
                "spec a hooded adventurer, no coin",
                "move assets/generated/sprite/player.png -> \
                 assets/generated/sprite/.history/player-20261002-203011.png",
                "run"
            ]
        );
        assert_eq!(r.amended, ["player"]);
        assert_eq!(r.run_id, Some(42));
    }

    #[tokio::test]
    async fn leaves_the_spec_alone_without_notes_and_skips_files_already_gone() {
        let d = Deps::new(&["assets/generated/sprite/coin.png"]);
        let marks = [mark("player", None), mark("coin", None), mark("nope", None)];
        let r = regenerate_marked(&the_spec(), &marks, &d).await.unwrap();
        assert!(d.written.lock_or_recover().is_empty());
        let from: Vec<&str> = r.moved.iter().map(|m| m.from.as_str()).collect();
        assert_eq!(from, ["assets/generated/sprite/coin.png"]);
        assert_eq!(d.order().iter().filter(|o| *o == "run").count(), 1);
    }

    #[tokio::test]
    async fn sends_a_set_back_with_both_files_aside_its_edge_dropped_and_the_note_kept() {
        let mut s = the_spec();
        s.transitions = Some(vec![TransitionEntry {
            id: "shore".into(),
            view: TransitionView::Top,
            a: "grass".into(),
            b: Some("grass".into()),
            cap: None,
            out: "assets/generated/transition/shore.png".into(),
            edge: Some(json!({ "wobble": 0.2 })),
            rejected: None,
            notes: None,
        }]);
        let d = Deps::new(&[
            "assets/generated/transition/shore.png",
            "assets/generated/transition/shore.json",
        ]);
        let r = regenerate_marked(&s, &[mark("shore", Some("a softer edge"))], &d)
            .await
            .unwrap();
        let to: Vec<&str> = r.moved.iter().map(|m| m.to.as_str()).collect();
        assert_eq!(
            to,
            [
                "assets/generated/transition/.history/shore-20261002-203011.png",
                "assets/generated/transition/.history/shore-20261002-203011.json"
            ]
        );
        let saved = &d.written.lock_or_recover()[0];
        let set = &saved.transitions.as_ref().unwrap()[0];
        assert_eq!(set.edge, None);
        assert_eq!(set.notes.as_deref(), Some("a softer edge"));
        assert_eq!(r.amended, ["shore"]);
    }

    #[tokio::test]
    async fn moves_nothing_when_saving_the_note_fails() {
        let mut d = Deps::new(&["assets/generated/sprite/player.png"]);
        d.fail_write = true;
        let r = regenerate_marked(&the_spec(), &[mark("player", Some("x"))], &d).await;
        assert_eq!(r, Err("disk full".into()));
        assert!(d.order().is_empty());
    }

    #[tokio::test]
    async fn a_code_drawn_texture_loses_its_recipe_and_every_tile_moves_aside() {
        let mut s = the_spec();
        s.entries[2].recipe = Some(json!({ "base": { "ramp": ["#000000", "#ffffff"] } }));
        s.entries[2].drawn = Some("grass".into());
        s.entries[2].variants = Some(vec![
            "assets/generated/texture/grass.png".into(),
            "assets/generated/texture/grass_1.png".into(),
        ]);
        let d = Deps::new(&[
            "assets/generated/texture/grass.png",
            "assets/generated/texture/grass_1.png",
        ]);
        let r = regenerate_marked(&s, &[mark("grass", Some("greener"))], &d)
            .await
            .unwrap();
        let grass = &d.written.lock_or_recover()[0].entries[2];
        assert_eq!(grass.recipe, None);
        assert_eq!(grass.drawn, None);
        assert_eq!(grass.prompt, "grass, greener");
        let from: Vec<&str> = r.moved.iter().map(|m| m.from.as_str()).collect();
        assert_eq!(
            from,
            [
                "assets/generated/texture/grass.png",
                "assets/generated/texture/grass_1.png"
            ]
        );
    }

    #[tokio::test]
    async fn moving_in_the_workdir_keeps_the_old_file_and_refuses_to_leave() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a")).unwrap();
        std::fs::write(dir.path().join("a/p.png"), b"old").unwrap();
        let to = history_path("a/p.png", "x");
        move_in_workdir(dir.path(), "a/p.png", &to).await.unwrap();
        assert!(!dir.path().join("a/p.png").exists());
        assert_eq!(std::fs::read(dir.path().join(&to)).unwrap(), b"old");
        assert!(move_in_workdir(dir.path(), &to, "../p.png").await.is_err());
        assert!(dir.path().join(&to).exists());
    }

    fn outcome(
        id: &str,
        status: EntryStatus,
        kept: Option<bool>,
        reason: Option<&str>,
    ) -> EntryOutcome {
        let mut o = EntryOutcome::new(id, status);
        o.kept = kept;
        o.reason = reason.map(String::from);
        o
    }

    #[test]
    fn marks_what_a_run_kept_despite_its_checks_with_why() {
        let next = mark_rejections(
            &the_spec(),
            &[outcome(
                "coin",
                EntryStatus::Unresolved,
                Some(true),
                Some("that is a hammer"),
            )],
        )
        .unwrap();
        assert_eq!(
            next.entries[1].rejected.as_deref(),
            Some("that is a hammer")
        );
        assert_eq!(next.entries[0].rejected, None);
    }

    #[test]
    fn unmarks_an_entry_accepted_this_time_and_leaves_the_rest() {
        let mut s = the_spec();
        s.entries[1].rejected = Some("old reason".into());
        let next = mark_rejections(&s, &[outcome("coin", EntryStatus::Done, None, None)]).unwrap();
        assert_eq!(next.entries[1].rejected, None);
        assert!(mark_rejections(
            &s,
            &[
                outcome("coin", EntryStatus::Skipped, None, None),
                outcome("player", EntryStatus::Failed, None, Some("engine down")),
            ]
        )
        .is_none());
        let same = [outcome(
            "coin",
            EntryStatus::Unresolved,
            Some(true),
            Some(" old reason "),
        )];
        assert!(mark_rejections(&s, &same).is_none());
    }
}
