//! The judge of the 3D models job, as the core reaches it from the host.
//!
//! Whether one model is done is decided in code (`judgeModel` in
//! `src/lib/models3d/verdict.ts`): build it with Three.js exactly as
//! `check_3d` does, check the GLB and hold it against its spec entry. That
//! needs a browser, which the host has and the core has not, so a core
//! pipeline asks the host for a [`ModelJudge`] through [`ModelJudgeHost`]
//! (set with `HaruspexCore::set_model_judges`).
//!
//! A leaf: `core` holds the host, and `jobs` (which names `core`) uses the
//! types here, so this module names neither. The models job's own modules
//! (`jobs::pipelines::model_generation::{spec, attempts}`) re-export them.
//!
//! The wire format the host's page speaks (`window.__hxJudgeModel` in
//! `src/lib/sandbox/check3dRunner.ts`) is here too: [`judge_input`] is what
//! it is called with, and [`verdict_of`] reads its answer.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

/// One clip of a model.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelClip {
    pub name: String,
    pub seconds: f64,
    /// Whether it cycles (`loop` in the file).
    pub looping: bool,
    /// Whether it may leave the floor. `None` goes by its name.
    pub airborne: Option<bool>,
    /// What happens in the clip, for the animation model.
    pub action: String,
}

/// Which way a model is made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MadeFrom {
    /// A build module the creation model writes. An entry that says nothing.
    #[default]
    Code,
    /// A reference picture, turned into a model by a 3D server.
    Picture,
    /// What a file says and the job doesn't know, for validation to name.
    Other(String),
}

impl MadeFrom {
    /// The name the file uses.
    pub fn name(&self) -> &str {
        match self {
            Self::Code => "code",
            Self::Picture => "picture",
            Self::Other(s) => s,
        }
    }
}

/// Who holds an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldBy {
    /// The holder's id.
    pub id: String,
    /// `left` or `right`; validation names anything else.
    pub hand: String,
}

/// One model of the spec.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelEntry {
    /// A slug, unique in the spec. The runner assigns it, never the model.
    pub id: String,
    pub title: String,
    /// What it looks like, for the creation model.
    pub description: String,
    /// Overall height, so a set of models comes out at one scale.
    pub height_m: f64,
    pub made_from: MadeFrom,
    /// Whether its body is human-like (`"body": "humanoid"`), so that one made
    /// from a picture can get a skeleton.
    pub humanoid: bool,
    /// Who holds it, for an item of its own such as a weapon.
    pub held_by: Option<HeldBy>,
    /// Pivot names the animator relies on. Empty for a static prop, and for a
    /// model made from a picture, which has none.
    pub parts: Vec<String>,
    /// Empty when the entry has no animation stage.
    pub clips: Vec<ModelClip>,
    /// Where the entry's files go: `assets/generated/model/<id>/`.
    pub dir: String,
}

/// Every file an entry owns, under its `dir`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelFiles {
    /// The entry's folder, with the trailing slash.
    pub dir: String,
    /// The build module the creation stage writes.
    pub build: String,
    /// The animation module the animate stage writes.
    pub anim: String,
    pub glb: String,
    /// The views the checker renders of the model.
    pub sheet: String,
}

/// Which stage an attempt belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelStage {
    Create,
    Animate,
}

impl ModelStage {
    /// The name the attempt folders and the judge use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Animate => "animate",
        }
    }
}

/// What a judge looks at (`ModelSource` in `verdict.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelSource {
    /// The entry's build module, and its animation module once animated.
    Module,
    /// A finished GLB, relative to the working folder, as a 3D server made or
    /// rigged it. The judge sets its size, its place and its names; the
    /// animation module's clips are added to it.
    Glb(String),
}

/// How a rigged model's skin took the bend test. It only reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelBend {
    /// Whether the bones' names make a human-like skeleton.
    pub humanoid: bool,
    /// Each bone's name, as an animation module finds it.
    pub bone_names: Vec<String>,
    /// Each pose with the edges that stretch too far in it.
    pub poses: Vec<(String, u32)>,
    /// What is wrong with the rig itself, whatever the pose.
    pub warnings: Vec<String>,
}

/// Whether one model is done, decided in code (`ModelVerdict`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelVerdict {
    pub done: bool,
    /// What keeps it from done, one sentence each.
    pub problems: Vec<String>,
    /// What the check reported that does not block.
    pub warnings: Vec<String>,
    /// What `check_3d` would say for the same files.
    pub text: String,
    /// The still render sheet as a PNG data URL, or `None` when it could not
    /// be drawn or nothing built.
    pub sheet_png: Option<String>,
    /// A motion sheet (PNG data URL) per spec clip the GLB has, by clip name.
    /// Animate stage only. From the page they come sorted by name, as
    /// `serde_json` keeps an object's keys.
    pub clip_sheets: Vec<(String, String)>,
    /// The bend test of a rigged [`ModelSource::Glb`]. Create stage only.
    pub bend: Option<ModelBend>,
    /// The rig in each of its poses (PNG data URL), when it could be drawn.
    pub bend_png: Option<String>,
    /// The GLB to write, or `None` when nothing passed the check.
    pub glb: Option<Vec<u8>>,
}

/// Why a judge gave no verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JudgeError {
    /// The run was cancelled.
    Cancelled,
    /// The check could not run; the message says why.
    Failed(String),
}

/// What decides whether one model is done (`judgeModel`): build it as
/// `check_3d` would (or read the GLB it is given), with the same loader and
/// check, then hold it against its spec entry (height, named parts and, once
/// animated, its clips). It writes nothing; the job writes what it returns.
#[async_trait]
pub trait ModelJudge: Send + Sync {
    async fn judge(
        &self,
        entry: &ModelEntry,
        files: &ModelFiles,
        stage: ModelStage,
        source: &ModelSource,
    ) -> Result<ModelVerdict, JudgeError>;
}

/// The host's judges: one for a run's working folder.
pub trait ModelJudgeHost: Send + Sync {
    /// A judge reading the files under `workdir`, stopped by `cancel`. It may
    /// keep what it starts (a browser) for the calls that follow, and lets it
    /// go when dropped. `None` when the host can't judge (no browser).
    fn model_judge(&self, workdir: &Path, cancel: CancellationToken)
        -> Option<Arc<dyn ModelJudge>>;
}

/// What `window.__hxJudgeModel` is called with: `{ entry, files, stage }`,
/// spelled as `src/lib/models3d/spec/types.ts` spells them, with a `source`
/// for a finished GLB.
pub fn judge_input(
    entry: &ModelEntry,
    files: &ModelFiles,
    stage: ModelStage,
    source: &ModelSource,
) -> Value {
    let clips: Vec<Value> = entry
        .clips
        .iter()
        .map(|c| {
            let mut clip = json!({
                "name": c.name,
                "seconds": c.seconds,
                "loop": c.looping,
                "action": c.action,
            });
            if let Some(airborne) = c.airborne {
                clip["airborne"] = Value::Bool(airborne);
            }
            clip
        })
        .collect();
    let mut input = json!({
        "entry": {
            "id": entry.id,
            "title": entry.title,
            "description": entry.description,
            "height_m": entry.height_m,
            "parts": entry.parts,
            "clips": clips,
            "dir": entry.dir,
        },
        "files": {
            "build": files.build,
            "anim": files.anim,
            "glb": files.glb,
            "sheet": files.sheet,
        },
        "stage": stage.name(),
    });
    if let ModelSource::Glb(path) = source {
        input["source"] = json!({ "glb": path });
    }
    input
}

/// The strings listed under `key`.
fn strings(value: &Value, key: &str) -> Vec<String> {
    let listed = value.get(key).and_then(Value::as_array);
    listed
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// The page's `BendReport`.
fn bend_of(report: &Value) -> ModelBend {
    let poses = report.get("poses").and_then(Value::as_array);
    ModelBend {
        humanoid: report.get("skeleton").and_then(Value::as_str) == Some("humanoid"),
        bone_names: strings(report, "boneNames"),
        poses: poses
            .into_iter()
            .flatten()
            .filter_map(|p| {
                let stretched = p.get("stretched")?.as_u64()?;
                Some((
                    p.get("name")?.as_str()?.to_string(),
                    u32::try_from(stretched).unwrap_or(u32::MAX),
                ))
            })
            .collect(),
        warnings: strings(report, "warnings"),
    }
}

/// The page's answer as a verdict: `{ error }` is a judge that could not
/// run; otherwise the verdict, its GLB in base64.
pub fn verdict_of(value: &Value) -> Result<ModelVerdict, JudgeError> {
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Err(JudgeError::Failed(error.to_string()));
    }
    let Some(done) = value.get("done").and_then(Value::as_bool) else {
        return Err(JudgeError::Failed("the 3D page gave no verdict.".into()));
    };
    let glb = match value.get("glb").and_then(Value::as_str) {
        Some(b64) => Some(
            base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| JudgeError::Failed(format!("the GLB is not base64: {e}")))?,
        ),
        None => None,
    };
    let clip_sheets = value
        .get("clipSheets")
        .and_then(Value::as_object)
        .map(|sheets| {
            sheets
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    Ok(ModelVerdict {
        done,
        problems: strings(value, "problems"),
        warnings: strings(value, "warnings"),
        text: value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        sheet_png: value
            .get("sheetPng")
            .and_then(Value::as_str)
            .map(str::to_string),
        clip_sheets,
        bend: value.get("bend").filter(|b| b.is_object()).map(bend_of),
        bend_png: value
            .get("bendPng")
            .and_then(Value::as_str)
            .map(str::to_string),
        glb,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> ModelEntry {
        ModelEntry {
            id: "fox".into(),
            title: "Fox".into(),
            description: "A fox.".into(),
            height_m: 0.5,
            parts: vec!["Head".into()],
            clips: vec![
                ModelClip {
                    name: "walk".into(),
                    seconds: 1.0,
                    looping: true,
                    airborne: None,
                    action: "Walks.".into(),
                },
                ModelClip {
                    name: "pounce".into(),
                    seconds: 0.8,
                    looping: false,
                    airborne: Some(true),
                    action: "Leaps.".into(),
                },
            ],
            dir: "assets/generated/model/fox/".into(),
            ..ModelEntry::default()
        }
    }

    fn files() -> ModelFiles {
        ModelFiles {
            dir: "d/".into(),
            build: "d/fox.js".into(),
            anim: "d/fox.anim.js".into(),
            glb: "d/fox.glb".into(),
            sheet: "d/sheet.png".into(),
        }
    }

    #[test]
    fn the_input_is_spelled_as_the_typescript_spells_it() {
        let input = judge_input(
            &entry(),
            &files(),
            ModelStage::Animate,
            &ModelSource::Module,
        );
        assert_eq!(input["stage"], "animate");
        assert_eq!(input["entry"]["height_m"], 0.5);
        assert_eq!(input["entry"]["parts"], json!(["Head"]));
        assert_eq!(input["entry"]["clips"][0]["loop"], true);
        assert!(input["entry"]["clips"][0].get("airborne").is_none());
        assert_eq!(input["entry"]["clips"][1]["airborne"], true);
        assert_eq!(input["files"]["glb"], "d/fox.glb");
        assert_eq!(input["files"]["build"], "d/fox.js");
        assert!(input.get("source").is_none());

        let made = ModelSource::Glb("d/fox.rigged.glb".into());
        let input = judge_input(&entry(), &files(), ModelStage::Create, &made);
        assert_eq!(input["source"], json!({ "glb": "d/fox.rigged.glb" }));
    }

    #[test]
    fn a_rigged_models_answer_has_its_bend_test() {
        let v = verdict_of(&json!({
            "done": true,
            "bendPng": "data:image/png;base64,CC",
            "bend": {
                "skeleton": "humanoid",
                "bones": 2,
                "boneNames": ["Hips", "Spine"],
                "poses": [
                    { "name": "arms raised", "view": "front", "stretched": 18, "worst": null },
                    { "name": "a deep squat", "view": "front", "stretched": 0, "worst": null }
                ],
                "warnings": ["w"]
            }
        }))
        .unwrap();
        assert_eq!(v.bend_png.as_deref(), Some("data:image/png;base64,CC"));
        assert_eq!(
            v.bend,
            Some(ModelBend {
                humanoid: true,
                bone_names: vec!["Hips".into(), "Spine".into()],
                poses: vec![("arms raised".into(), 18), ("a deep squat".into(), 0)],
                warnings: vec!["w".into()],
            })
        );
        let unrigged = verdict_of(&json!({ "done": true, "bend": null })).unwrap();
        assert_eq!((unrigged.bend, unrigged.bend_png), (None, None));
    }

    #[test]
    fn an_answer_reads_as_a_verdict() {
        let v = verdict_of(&json!({
            "done": false,
            "problems": ["Missing part \"Head\"."],
            "warnings": ["w"],
            "text": "Wrote d/fox.glb.",
            "sheetPng": "data:image/png;base64,AAAA",
            "clipSheets": { "walk": "data:image/png;base64,BB" },
            "glb": "Z2xURg=="
        }))
        .unwrap();
        assert!(!v.done);
        assert_eq!(v.problems, ["Missing part \"Head\"."]);
        assert_eq!(v.warnings, ["w"]);
        assert_eq!(v.text, "Wrote d/fox.glb.");
        assert_eq!(v.sheet_png.as_deref(), Some("data:image/png;base64,AAAA"));
        assert_eq!(
            v.clip_sheets,
            [("walk".to_string(), "data:image/png;base64,BB".to_string())]
        );
        assert_eq!(v.glb.as_deref(), Some(&b"glTF"[..]));

        let nothing = verdict_of(&json!({
            "done": false, "problems": ["x"], "warnings": [], "text": "t",
            "sheetPng": null, "clipSheets": {}, "glb": null
        }))
        .unwrap();
        assert_eq!(nothing.glb, None);
        assert_eq!(nothing.sheet_png, None);
    }

    #[test]
    fn an_error_or_a_bad_answer_is_a_failed_judge() {
        assert_eq!(
            verdict_of(&json!({ "error": "boom" })),
            Err(JudgeError::Failed("boom".into()))
        );
        assert!(matches!(
            verdict_of(&Value::Null),
            Err(JudgeError::Failed(_))
        ));
        assert!(matches!(
            verdict_of(&json!({ "done": true, "glb": "!!!" })),
            Err(JudgeError::Failed(_))
        ));
    }
}
