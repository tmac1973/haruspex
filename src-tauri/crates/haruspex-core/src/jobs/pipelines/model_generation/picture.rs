//! Making a model from a picture: the creation stage's other route.
//!
//! The runner does the steps, not an agent: write the picture's prompt, draw
//! it, look at it, have a 3D server make the model, let the judge set its
//! size, place and name, and look at the result. A model with clips then gets
//! a skeleton, and a bend test that it must pass. The creation model is asked
//! only for what needs judgement, each time through one forced tool. One that
//! can't see skips both looks, and the entry's warnings say so.
//!
//! One [`FromPicture::pass`] is one of the job's "Turns per model". A
//! rejected picture is redrawn inside the pass, since it costs seconds. A
//! rejected model first gets another seed, then a new picture. A server that
//! fails is no fault of the picture's, so the next pass keeps it, and the
//! finished model too when only the rigging failed.
//!
//! Every pass is an attempt under `attempts/create-NN/`, ranked as the code
//! route's are. These GLBs are large, so only the best one is kept, as the
//! entry's own file (and with its skeleton only, for the animation stage);
//! the rest leave their picture, sheets and seeds.

use std::cmp::Reverse;
use std::path::Path;

use serde_json::{json, Value};

use crate::inference::CancellationToken;
use crate::job_images::{ImageErrorKind, ImageRequest, ImageResult, JobImageHost};
use crate::job_model3d::{
    BoneNames, JobModel3dHost, Model3dKind, Model3dRequest, OnPhase, RigRequest, MAX_MODEL3D_SEED,
};
use crate::jobs::pipelines::asset_generation::deps::{AssetTurns, ForcedTurn, TurnError};
use crate::jobs::pipelines::CANCELLED;
use crate::tools::ToolDefinition;

use super::attempts::{
    attempt_dir, problems_text, verdict_or_problem, Attempt, BestAttempt, ModelJudge, ModelSource,
    ModelStage, ModelVerdict,
};
use super::io::{data_url_bytes, write_model_bytes, write_sheet_png};
use super::spec::{MadeFrom, ModelEntry, ModelFiles, ModelSpec};

pub const SUBMIT_PICTURE_PROMPT_TOOL: &str = "submit_picture_prompt";
pub const SUBMIT_LOOK_TOOL: &str = "submit_look";

/// The turn kinds these turns run as.
pub const PICTURE_TURN_KIND: &str = "models.picture";
pub const LOOK_TURN_KIND: &str = "models.look";

/// The picture's edge: square, so that stretched arms fit.
const PICTURE_EDGE: u32 = 1024;
/// How often one pass draws a rejected picture again.
const MAX_REDRAWS: usize = 2;
/// Models one picture may have turned down before it is drawn anew.
const MODELS_PER_PICTURE: u32 = 2;
/// The most triangles of a model that isn't a character.
const PROP_FACES: u64 = 5_000;

/// Skeletons one pass tries for a model, each with its own seed.
const RIGS_PER_MODEL: usize = 2;
/// The most edges that may stretch too far in a pose of the bend test. A few
/// do where clothes cross a joint: an ogre's long apron gave 18. Arms joined
/// to the chest gave 36 and more.
pub const BEND_LIMIT: u32 = 25;

/// The error when no image model can draw the pictures.
pub const NO_IMAGE_MODEL: &str = "Models made from pictures need an image model. Turn one on in \
                                  Settings → Image generation.";
/// The error when the host has no 3D servers at all.
pub const NO_MODEL3D_HOST: &str = "Models can't be made from pictures here.";

/// The warning on a model whose creation model can't see.
const NOBODY_LOOKED: &str = "Nobody looked at the picture or the model: the creation model can't \
                             see pictures.";

/// Whether any entry takes this route.
pub fn any_from_picture(spec: &ModelSpec) -> bool {
    spec.entries
        .iter()
        .any(|e| e.made_from == MadeFrom::Picture)
}

/// Whether an entry made from a picture needs a skeleton. Only a human-like
/// one may have clips, which validation holds it to.
fn wants_rig(entry: &ModelEntry) -> bool {
    entry.made_from == MadeFrom::Picture && !entry.clips.is_empty()
}

/// Whether any entry needs the rigging server.
pub fn any_to_rig(spec: &ModelSpec) -> bool {
    spec.entries.iter().any(wants_rig)
}

/// The bone names the project's engine knows: Godot's in a Godot project.
pub fn bone_names(workdir: &Path) -> BoneNames {
    if workdir.join("project.godot").is_file() {
        BoneNames::Godot
    } else {
        BoneNames::Mixamo
    }
}

/// The model with its skeleton and no clips, for the animation stage.
pub fn rigged_path(entry: &ModelEntry) -> String {
    format!("{}{}.rigged.glb", entry.files().dir, entry.id)
}

/// Whether both kinds of server every picture needs are there, asked before
/// any work is done; or why not, naming the Settings page.
pub async fn servers_ready(
    images: &dyn JobImageHost,
    models: &dyn JobModel3dHost,
) -> Result<(), String> {
    if images.drawing_model().is_none() {
        return Err(NO_IMAGE_MODEL.into());
    }
    models.ready(Model3dKind::Generate).await
}

// ---------------------------------------------------------------------------
// What the creation model is asked.

/// The whole prompt the image model gets for `subject`. The pose, the framing
/// and the light are code's, since the 3D model depends on them.
pub fn picture_prompt(entry: &ModelEntry, style: &str, subject: &str) -> String {
    let subject = subject.trim().trim_end_matches('.');
    let mut text = if entry.humanoid {
        format!(
            "Full-body character reference of {subject}, standing straight in a T-pose facing \
             the viewer, both arms stretched out horizontally to the sides at shoulder height, \
             empty open hands, legs apart, whole figure in frame"
        )
    } else if entry.held_by.is_some() {
        format!(
            "Product reference of {subject}, a single object standing upright on its end, seen \
             straight from the front, whole object in frame"
        )
    } else {
        format!(
            "Product reference of {subject}, a single object, seen from the front and slightly \
             to one side, whole object in frame"
        )
    };
    text.push_str(", plain light grey background, soft even lighting, no shadow.");
    let style = style.trim();
    if !style.is_empty() {
        text.push_str(&format!(" Style: {style}"));
    }
    text
}

/// What a good picture shows, one line each: asked for, then looked for.
fn picture_rules(entry: &ModelEntry) -> Vec<&'static str> {
    let mut rules = if entry.humanoid {
        vec![
            "One character, the whole figure in view, facing the viewer.",
            "A T-pose: both arms stretched out level with the shoulders, apart from the body.",
            "Empty hands: no weapon, tool, shield or bag in them.",
            "The legs are apart, and no long cloak, robe or loose hair covers the limbs.",
        ]
    } else {
        vec![
            "One object, all of it in view, and nobody holding it.",
            "Nothing beside it that isn't part of it.",
        ]
    };
    rules.push("A plain, light background with no ground, scenery or text.");
    rules
}

fn bullets<S: AsRef<str>>(lines: &[S]) -> String {
    lines
        .iter()
        .map(|l| format!("- {}", l.as_ref()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Ask for the picture's subject. `before` is the last picture's prompt and
/// what was wrong with what came of it; `note` is the user's, from the review.
fn subject_question(
    entry: &ModelEntry,
    before: Option<(&str, &[String])>,
    note: Option<&str>,
) -> String {
    let mut parts = vec![
        format!(
            "An image model will draw one reference picture of \"{}\", and a 3D model will be \
             made from that picture.",
            entry.title
        ),
        format!("What it is: {}", entry.description),
        "Describe the subject for the image model, in at most 60 words: body or form, clothes \
         or parts, materials and colours. The pose, the background, the light and the style are \
         added for you, so leave them out."
            .to_string(),
    ];
    if entry.humanoid {
        parts.push(
            "Say nothing about weapons, tools or anything else the character holds or carries, \
             not even that it is missing: naming a thing gets it drawn."
                .into(),
        );
        parts.push(
            "Dress the whole body, also where the description is silent: name what covers the \
             legs and the back, such as trousers under an apron. What isn't named comes out \
             bare."
                .into(),
        );
    }
    if let Some((prompt, problems)) = before {
        parts.push(format!(
            "The last picture's prompt was:\n\n{prompt}\n\nIt went wrong:\n\n{}\n\nDescribe the \
             subject so that this doesn't happen again. Say what to draw, not what to avoid.",
            bullets(problems)
        ));
    }
    if let Some(note) = note {
        parts.push(format!("The user asked for this change: {note}"));
    }
    parts.push(format!("Call {SUBMIT_PICTURE_PROMPT_TOOL}."));
    parts.join("\n\n")
}

/// Ask whether the picture can be made into a model.
fn picture_question(entry: &ModelEntry) -> String {
    format!(
        "This picture is meant to show \"{}\": {}\n\nA 3D model will be made from it. Check \
         it:\n\n{}\n\nTaste is not a problem, nor is a small difference from the description. \
         Call {SUBMIT_LOOK_TOOL}.",
        entry.title,
        entry.description,
        bullets(&picture_rules(entry))
    )
}

/// Ask whether the model came out whole.
fn model_question(entry: &ModelEntry) -> String {
    let mut rules = vec![
        "Nothing large is missing, doubled or melted together.",
        "The back and the sides make sense.",
        "The view named front shows its front.",
    ];
    if entry.humanoid {
        rules.push("The arms are apart from the body, and the legs from each other.");
        rules.push("It is dressed at the back as at the front, unless its kind goes bare.");
    }
    format!(
        "The first picture is the reference for \"{}\". The second shows the 3D model made from \
         it, from several sides. Check the model:\n\n{}\n\nIt is a game model with few \
         triangles, so soft detail and a slightly blurred texture are fine. Call \
         {SUBMIT_LOOK_TOOL}.",
        entry.title,
        bullets(&rules)
    )
}

fn submit_picture_prompt_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_PICTURE_PROMPT_TOOL,
        "Give the subject of the reference picture. Call this exactly once.",
        json!({
            "type": "object",
            "properties": {
                "subject": {
                    "type": "string",
                    "description": "What the picture shows, e.g. \"a stocky dwarf blacksmith \
                        with a braided red beard, a brown leather apron over a grey wool shirt, \
                        and heavy black boots\"."
                }
            },
            "required": ["subject"]
        }),
    )
}

fn submit_look_tool() -> ToolDefinition {
    ToolDefinition::function(
        SUBMIT_LOOK_TOOL,
        "Report what you saw. Call this exactly once.",
        json!({
            "type": "object",
            "properties": {
                "ok": {
                    "type": "boolean",
                    "description": "True when every point on the list holds."
                },
                "problems": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Each point that doesn't hold, in one short sentence that \
                        says what you saw. Empty when ok is true."
                }
            },
            "required": ["ok", "problems"]
        }),
    )
}

/// A look's problems, empty when all is well; `None` when it gave no verdict.
fn parse_look(args: Option<&Value>) -> Option<Vec<String>> {
    let args = args?;
    if args.get("ok")?.as_bool()? {
        return Some(Vec::new());
    }
    let problems: Vec<String> = args
        .get("problems")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    Some(if problems.is_empty() {
        vec!["It was turned down without a reason.".into()]
    } else {
        problems
    })
}

// ---------------------------------------------------------------------------
// The passes.

/// What the route works with, for every entry of a run.
pub struct PictureDeps<'a> {
    pub turns: &'a dyn AssetTurns,
    pub images: &'a dyn JobImageHost,
    pub models: &'a dyn JobModel3dHost,
    pub judge: &'a dyn ModelJudge,
    pub workdir: &'a Path,
    pub cancel: &'a CancellationToken,
    /// Told what is going on, for the step's line.
    pub on: OnPhase<'a>,
}

/// The picture passes work from.
struct Picture {
    prompt: String,
    drawn: ImageResult,
    /// What the look still held against it when its redraws ran out.
    problems: Vec<String>,
    /// Models made from it that were turned down, and why the last was.
    turned_down: u32,
    why: Vec<String>,
    /// The seed of the last model made from it.
    seed: Option<u64>,
}

/// What one pass came to, before it is ranked and written.
#[derive(Default)]
struct Outcome {
    /// Its problems are the model's own, without the picture's.
    verdict: ModelVerdict,
    /// How the model was made, for `made.json`.
    model: Option<Value>,
    /// The same for its skeleton; `None` while it has none.
    rig: Option<Value>,
}

/// What ranks a pass, best last: done, whether there is a model, whether it
/// has the skeleton it needs, and its problems.
type Score = (bool, bool, bool, Reverse<usize>);

/// One judged skeleton.
struct Rigged {
    /// Best last: its problems, then the edges its worst pose stretches.
    score: (Reverse<usize>, Reverse<u32>),
    verdict: ModelVerdict,
    /// How it was made, for `made.json`.
    how: Value,
}

/// The best pass so far.
struct Best {
    n: u32,
    score: Score,
    problems: Vec<String>,
}

/// One entry's passes from picture to clean model.
pub struct FromPicture<'a> {
    deps: &'a PictureDeps<'a>,
    entry: &'a ModelEntry,
    files: ModelFiles,
    style: &'a str,
    /// The user's note, on a rebuild after the review.
    note: Option<&'a str>,
    /// Attempts numbered so far.
    pub count: u32,
    best: Option<Best>,
    /// A model with nothing wrong but a rigging server that failed, for the
    /// next pass to go on from.
    unrigged: Option<Outcome>,
    /// The picture this pass works from; none when it could not be drawn.
    picture: Option<Picture>,
    /// The last prompt that went wrong, and how: what the next one is told.
    before: Option<(String, Vec<String>)>,
}

impl<'a> FromPicture<'a> {
    /// `start` is the attempts already numbered: a rebuild goes on from there.
    pub fn new(
        deps: &'a PictureDeps<'a>,
        entry: &'a ModelEntry,
        style: &'a str,
        note: Option<&'a str>,
        start: u32,
    ) -> Self {
        Self {
            deps,
            entry,
            files: entry.files(),
            style,
            note,
            count: start,
            best: None,
            unrigged: None,
            picture: None,
            before: None,
        }
    }

    /// The best pass so far, or `None` before any.
    pub fn best(&self) -> Option<BestAttempt> {
        self.best.as_ref().map(|b| BestAttempt {
            n: b.n,
            done: b.score.0,
            problems: b.problems.clone(),
        })
    }

    /// One pass, from a picture to a judged model. A server or a model that
    /// fails is a problem of this attempt; an `Err` is a cancelled run or a
    /// file that can't be written.
    pub async fn pass(&mut self) -> Result<Attempt, String> {
        let n = self.count + 1;
        let dir = attempt_dir(&self.entry.dir, ModelStage::Create, n);
        let mut warnings = Vec::new();
        if !self.deps.turns.vision_supported() {
            warnings.push(NOBODY_LOOKED.to_string());
        }
        let mut outcome = match self.unrigged.take() {
            Some(finished) => finished,
            None => match self.ready_picture(&mut warnings).await? {
                Ok(()) => self.make(&dir, &mut warnings).await?,
                Err(why) => failed(why),
            },
        };
        add_new(&mut outcome.verdict.warnings, warnings);
        if wants_rig(self.entry) && outcome.verdict.glb.is_some() {
            self.rig(&dir, &mut outcome).await?;
        }
        self.count = n;
        let Outcome {
            mut verdict,
            model,
            rig,
        } = outcome;
        if let Some(picture) = &mut self.picture {
            // A model that was made and turned down counts against its picture.
            if model.is_some() && self.unrigged.is_none() && !verdict.done {
                picture.turned_down += 1;
                picture.why = verdict.problems.clone();
            }
            verdict.problems.splice(0..0, picture.problems.clone());
        }
        verdict.done = verdict.done && verdict.problems.is_empty();
        let score = (
            verdict.done,
            verdict.glb.is_some(),
            rig.is_some(),
            Reverse(verdict.problems.len()),
        );
        // A tie keeps the earlier.
        let kept = self.best.as_ref().is_none_or(|b| score > b.score);
        self.save(&dir, &verdict, model, rig.as_ref()).await?;
        if kept {
            self.put_forward(&verdict, rig.is_some()).await?;
            self.best = Some(Best {
                n,
                score,
                problems: verdict.problems.clone(),
            });
        }
        Ok(Attempt {
            n,
            done: verdict.done,
            problems: verdict.problems.clone(),
            warnings: verdict.warnings.clone(),
            kept,
            verdict,
        })
    }

    fn say(&self, what: &str) {
        (self.deps.on)(&format!("{} · {what}", self.entry.title));
    }

    /// One forced turn's answer; the inner error is a turn that failed.
    async fn ask(
        &self,
        kind: &str,
        prompt: String,
        images: Vec<&[u8]>,
        tool: ToolDefinition,
    ) -> Result<Result<Option<Value>, String>, String> {
        let turn = ForcedTurn {
            kind,
            prompt,
            images,
            tool,
        };
        match self.deps.turns.forced_turn(turn).await {
            Ok(mut calls) => Ok(Ok(calls.pop())),
            Err(TurnError::Cancelled) => Err(CANCELLED.into()),
            Err(TurnError::Failed(why)) => Ok(Err(why)),
        }
    }

    /// Show the creation model some pictures. What it found wrong: nothing
    /// too when it can't see, or gave no answer, which a warning then says.
    async fn look(
        &self,
        what: &str,
        question: String,
        images: Vec<&[u8]>,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<String>, String> {
        if !self.deps.turns.vision_supported() {
            return Ok(Vec::new());
        }
        self.say(&format!("Looking at the {what}"));
        let answer = self
            .ask(LOOK_TURN_KIND, question, images, submit_look_tool())
            .await?;
        let why = match answer {
            Ok(args) => match parse_look(args.as_ref()) {
                Some(problems) => return Ok(problems),
                None => "the creation model gave no answer".to_string(),
            },
            Err(why) => why,
        };
        warnings.push(format!(
            "Nobody looked at the {what}: {}.",
            why.trim_end_matches('.')
        ));
        Ok(Vec::new())
    }

    /// Have a picture to make a model from: the last one, unless it is used
    /// up. The inner error is why there is none.
    async fn ready_picture(
        &mut self,
        warnings: &mut Vec<String>,
    ) -> Result<Result<(), String>, String> {
        let used_up = |p: &Picture| !p.problems.is_empty() || p.turned_down >= MODELS_PER_PICTURE;
        if self.picture.as_ref().is_some_and(|p| !used_up(p)) {
            return Ok(Ok(()));
        }
        if let Some(p) = self.picture.take() {
            self.before = Some((p.prompt, [p.problems, p.why].concat()));
        }
        for redraw in 0..=MAX_REDRAWS {
            let prompt = self.write_prompt().await?;
            self.say("Drawing the picture");
            let request = ImageRequest {
                prompt: prompt.clone(),
                width: PICTURE_EDGE,
                height: PICTURE_EDGE,
                ..ImageRequest::default()
            };
            let drawn = match self.deps.images.generate(&request, self.deps.cancel).await {
                Ok(drawn) => drawn,
                Err(e) => {
                    if e.kind == ImageErrorKind::Cancelled || self.deps.cancel.is_cancelled() {
                        return Err(CANCELLED.into());
                    }
                    return Ok(Err(format!("The picture could not be drawn: {e}")));
                }
            };
            let problems = self
                .look(
                    "picture",
                    picture_question(self.entry),
                    vec![&drawn.bytes],
                    warnings,
                )
                .await?;
            let accepted = problems.is_empty();
            if accepted || redraw == MAX_REDRAWS {
                // A picture still turned down is used all the same: a model
                // that needs work is more use than none.
                self.picture = Some(Picture {
                    prompt,
                    drawn,
                    problems,
                    turned_down: 0,
                    why: Vec::new(),
                    seed: None,
                });
                break;
            }
            self.before = Some((prompt, problems));
        }
        Ok(Ok(()))
    }

    /// The next picture's prompt. Without an answer, the spec's own
    /// description is the subject.
    async fn write_prompt(&self) -> Result<String, String> {
        self.say("Describing the picture");
        let before = self.before.as_ref();
        let before = before.map(|(prompt, problems)| (prompt.as_str(), &problems[..]));
        let answer = self
            .ask(
                PICTURE_TURN_KIND,
                subject_question(self.entry, before, self.note),
                Vec::new(),
                submit_picture_prompt_tool(),
            )
            .await?;
        let subject = answer
            .ok()
            .flatten()
            .and_then(|a| Some(a.get("subject")?.as_str()?.trim().to_string()))
            .filter(|s| !s.is_empty());
        let subject = subject.as_deref().unwrap_or(&self.entry.description);
        Ok(picture_prompt(self.entry, self.style, subject))
    }

    /// Make the model from the picture at hand, clean it and look at it.
    async fn make(&mut self, dir: &str, warnings: &mut Vec<String>) -> Result<Outcome, String> {
        let picture = self.picture.as_ref().expect("a picture was made ready");
        let mut request = Model3dRequest::new(picture.drawn.bytes.clone());
        if !self.entry.humanoid {
            request.faces = PROP_FACES;
        }
        // The same picture and seed would give the same model again.
        request.seed = next_seed(picture.seed);
        let faces = request.faces;
        self.say("Making the model");
        let phase = |p: &str| self.say(p);
        let made = self
            .deps
            .models
            .generate(request, self.deps.cancel, &phase)
            .await;
        if self.deps.cancel.is_cancelled() {
            return Err(CANCELLED.into());
        }
        let made = match made {
            Ok(made) => made,
            Err(why) => return Ok(failed(format!("The model could not be made: {why}"))),
        };

        self.say("Checking the model");
        let mut verdict = self.judge(dir, &made.glb).await?;
        // One the check turned down is not worth a look.
        let sheet = verdict.sheet_png.as_deref().and_then(data_url_bytes);
        if let Some(sheet) = sheet.filter(|_| verdict.done) {
            let pictures = vec![&picture.drawn.bytes[..], &sheet[..]];
            let seen = self
                .look("model", model_question(self.entry), pictures, warnings)
                .await?;
            verdict.done = seen.is_empty();
            verdict.problems.extend(seen);
        }

        let model = json!({
            "model": made.model,
            "server": made.served_by,
            "seed": made.seed,
            "faces": faces,
            "triangles": made.triangles,
        });
        self.picture.as_mut().expect("still at hand").seed = made.seed;
        Ok(Outcome {
            verdict,
            model: Some(model),
            rig: None,
        })
    }

    /// Give the model at hand a skeleton that bends well, with another seed
    /// when the first doesn't. The better of them is kept, whatever is wrong
    /// with it: clips on a poor skeleton are more use than none.
    async fn rig(&mut self, dir: &str, outcome: &mut Outcome) -> Result<(), String> {
        let clean = outcome.verdict.glb.clone().expect("only a built model");
        let names = bone_names(self.deps.workdir);
        let mut best: Option<Rigged> = None;
        let mut seed = None;
        for _ in 0..RIGS_PER_MODEL {
            self.say("Making the skeleton");
            let request = RigRequest {
                glb: clean.clone(),
                bone_names: names,
                seed,
            };
            let phase = |p: &str| self.say(p);
            let models = self.deps.models;
            let rigged = models.rig(request, self.deps.cancel, &phase).await;
            if self.deps.cancel.is_cancelled() {
                return Err(CANCELLED.into());
            }
            let rigged = match rigged {
                Ok(rigged) => rigged,
                // The skeleton made before it, if any, has to do.
                Err(_) if best.is_some() => break,
                Err(why) => {
                    if outcome.verdict.done {
                        self.unrigged = Some(Outcome {
                            verdict: outcome.verdict.clone(),
                            model: outcome.model.clone(),
                            rig: None,
                        });
                    }
                    outcome.verdict.done = false;
                    let problem = format!("The skeleton could not be made: {why}");
                    outcome.verdict.problems.push(problem);
                    return Ok(());
                }
            };
            self.say("Testing how it bends");
            let mut verdict = self.judge(dir, &rigged.glb).await?;
            let (problems, stretched) = rig_problems(&verdict);
            verdict.problems = problems;
            let how = json!({
                "model": rigged.model,
                "server": rigged.served_by,
                "seed": rigged.seed,
                "bones": rigged.bones,
                "bone_names": names.as_str(),
                "stretched_edges": (stretched != UNTESTED).then_some(stretched),
            });
            let good = verdict.problems.is_empty();
            let score = (Reverse(verdict.problems.len()), Reverse(stretched));
            if best.as_ref().is_none_or(|b| score > b.score) {
                best = Some(Rigged {
                    score,
                    verdict,
                    how,
                });
            }
            if good {
                break;
            }
            seed = next_seed(rigged.seed);
        }
        let Rigged {
            verdict: rigged,
            how,
            ..
        } = best.expect("one was made, or this returned");
        let v = &mut outcome.verdict;
        v.done = v.done && rigged.problems.is_empty();
        v.problems.extend(rigged.problems);
        add_new(&mut v.warnings, rigged.warnings);
        // One that can't be read back leaves the model as it was.
        if rigged.glb.is_some() {
            let of_the_rig = rigged.bend.as_ref().map(|b| b.warnings.clone());
            add_new(&mut v.warnings, of_the_rig.unwrap_or_default());
            v.glb = rigged.glb;
            v.bend = rigged.bend;
            v.bend_png = rigged.bend_png;
            outcome.rig = Some(how);
        }
        Ok(())
    }

    /// Judge a GLB as the server made it. The judge reads it from the working
    /// folder, so it is there for as long as that takes. It is not recorded
    /// as the run's, since it never stays.
    async fn judge(&self, dir: &str, glb: &[u8]) -> Result<ModelVerdict, String> {
        let rel = format!("{dir}{}.raw.glb", self.entry.id);
        let path = self.deps.workdir.join(&rel);
        let failed = |e: std::io::Error| format!("Could not write {rel}: {e}");
        tokio::fs::create_dir_all(self.deps.workdir.join(dir))
            .await
            .map_err(failed)?;
        tokio::fs::write(&path, glb).await.map_err(failed)?;
        let source = ModelSource::Glb(rel.clone());
        let judged = self
            .deps
            .judge
            .judge(self.entry, &self.files, ModelStage::Create, &source)
            .await;
        // Left behind, it is only a file too many.
        let _ = tokio::fs::remove_file(&path).await;
        verdict_or_problem(judged, self.deps.cancel)
    }

    /// Write one attempt's folder: what it takes to make it again, and what
    /// was wrong with it. Not its GLB.
    async fn save(
        &self,
        dir: &str,
        v: &ModelVerdict,
        model: Option<Value>,
        rig: Option<&Value>,
    ) -> Result<(), String> {
        let workdir = self.deps.workdir;
        if let Some(p) = &self.picture {
            write_model_bytes(workdir, &format!("{dir}picture.png"), &p.drawn.bytes).await?;
            let made = json!({
                "picture": {
                    "prompt": p.prompt,
                    "model": p.drawn.model,
                    "backend": p.drawn.backend,
                    "seed": p.drawn.seed,
                },
                "model": model,
                "rig": rig,
            });
            let text = format!("{made:#}\n");
            write_model_bytes(workdir, &format!("{dir}made.json"), text.as_bytes()).await?;
        }
        if let Some(png) = &v.sheet_png {
            write_sheet_png(workdir, &format!("{dir}sheet.png"), png).await?;
        }
        if let Some(png) = &v.bend_png {
            write_sheet_png(workdir, &format!("{dir}bend.png"), png).await?;
        }
        write_model_bytes(
            workdir,
            &format!("{dir}problems.txt"),
            problems_text(v).as_bytes(),
        )
        .await
    }

    /// Make this attempt's picture, GLB and sheets the entry's own. One with a
    /// skeleton is also kept apart from the file the clips will go into.
    async fn put_forward(&self, v: &ModelVerdict, rigged: bool) -> Result<(), String> {
        let workdir = self.deps.workdir;
        if let Some(p) = &self.picture {
            let path = format!("{}picture.png", self.files.dir);
            write_model_bytes(workdir, &path, &p.drawn.bytes).await?;
        }
        if let Some(glb) = &v.glb {
            write_model_bytes(workdir, &self.files.glb, glb).await?;
            let bend = format!("{}bend.png", self.files.dir);
            let skeleton = rigged_path(self.entry);
            // What an earlier best, or an earlier run, left is not this model's.
            for stale in [&bend, &skeleton] {
                let _ = tokio::fs::remove_file(workdir.join(stale)).await;
            }
            if rigged {
                write_model_bytes(workdir, &skeleton, glb).await?;
            }
            if let Some(png) = &v.bend_png {
                write_sheet_png(workdir, &bend, png).await?;
            }
        }
        if let Some(png) = &v.sheet_png {
            write_sheet_png(workdir, &self.files.sheet, png).await?;
        }
        Ok(())
    }
}

/// The seed after `last`: the same one would give the same thing again.
fn next_seed(last: Option<u64>) -> Option<u64> {
    last.map(|s| (s + 1) % (MAX_MODEL3D_SEED + 1))
}

/// Add the lines that aren't there yet.
fn add_new(lines: &mut Vec<String>, more: Vec<String>) {
    for line in more {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
}

/// The stretched edges of a skeleton no bend test ran on: worse than any.
const UNTESTED: u32 = u32::MAX;

/// What keeps a judged skeleton from use, and the edges that stretch too far
/// in its worst pose.
fn rig_problems(v: &ModelVerdict) -> (Vec<String>, u32) {
    let mut problems = v.problems.clone();
    let Some(bend) = &v.bend else {
        // The check's own problem says why, when there is one.
        if problems.is_empty() {
            problems.push("The skeleton could not be tested: the model has none.".into());
        }
        return (problems, UNTESTED);
    };
    if !bend.humanoid {
        problems.push("The skeleton is not human-like, so its bones have no names.".into());
    }
    let worst = bend.poses.iter().max_by_key(|(_, stretched)| *stretched);
    let stretched = worst.map_or(0, |(_, n)| *n);
    if let Some((pose, n)) = worst.filter(|(_, n)| *n > BEND_LIMIT) {
        problems.push(format!(
            "It tears in the bend test: {n} edges stretch too far in the pose \"{pose}\" (at \
             most {BEND_LIMIT} may). Parts that should be apart, such as an arm and the chest, \
             are joined."
        ));
    }
    (problems, stretched)
}

/// A pass that ended with no model, and why.
fn failed(why: String) -> Outcome {
    Outcome {
        verdict: ModelVerdict {
            problems: vec![why],
            ..ModelVerdict::default()
        },
        ..Outcome::default()
    }
}

#[cfg(test)]
mod tests;
