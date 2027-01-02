use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::*;
use crate::job_images::{DrawingModel, ImageCapabilities, ImageError};
use crate::job_model3d::{Made3d, RigRequest};
use crate::jobs::pipelines::asset_generation::deps::fake::FakeTurns;
use crate::jobs::pipelines::asset_generation::deps::fake_images::{drawn, FakeImages};
use crate::jobs::pipelines::model_generation::attempts::fakes::{fail, pass, ScriptedJudge, PNG};
use crate::jobs::pipelines::model_generation::spec::fixtures::{entry, prop};
use crate::model_judge::{HeldBy, ModelBend};

type Answers = Mutex<VecDeque<Result<Made3d, String>>>;

/// A 3D server that gives the queued answers, then a good one each time.
#[derive(Default)]
struct Models {
    queue: Answers,
    requests: Mutex<Vec<Model3dRequest>>,
    rigs: Answers,
    rig_requests: Mutex<Vec<RigRequest>>,
    off: bool,
}

fn made(seed: u64) -> Made3d {
    Made3d {
        glb: b"raw".to_vec(),
        seed: Some(seed),
        triangles: Some(4_900),
        model: "trellis".into(),
        served_by: "llama-toolchest at gpu:3000".into(),
        ..Made3d::default()
    }
}

#[async_trait]
impl JobModel3dHost for Models {
    async fn ready(&self, kind: Model3dKind) -> Result<(), String> {
        assert_eq!(kind, Model3dKind::Generate);
        if self.off {
            return Err("off".into());
        }
        Ok(())
    }

    async fn generate(
        &self,
        request: Model3dRequest,
        _: &CancellationToken,
        on: OnPhase<'_>,
    ) -> Result<Made3d, String> {
        on("Painting the texture");
        let seed = request.seed.unwrap_or(7);
        self.requests.lock().unwrap().push(request);
        let next = self.queue.lock().unwrap().pop_front();
        next.unwrap_or_else(|| Ok(made(seed)))
    }

    async fn rig(
        &self,
        request: RigRequest,
        _: &CancellationToken,
        on: OnPhase<'_>,
    ) -> Result<Made3d, String> {
        on("Finding the bones");
        let seed = request.seed.unwrap_or(50);
        self.rig_requests.lock().unwrap().push(request);
        let next = self.rigs.lock().unwrap().pop_front();
        next.unwrap_or_else(|| {
            Ok(Made3d {
                bones: Some(52),
                humanoid: true,
                ..made(seed)
            })
        })
    }
}

/// A verdict on a skeleton whose worst pose stretches `edges` edges.
fn bent(edges: u32, glb: u8) -> ModelVerdict {
    ModelVerdict {
        glb: Some(vec![glb]),
        bend: Some(ModelBend {
            humanoid: true,
            poses: vec![("Sitting".into(), 2), ("Arms forward".into(), edges)],
            ..ModelBend::default()
        }),
        bend_png: Some(PNG.into()),
        ..pass()
    }
}

/// The judge's answers, in order: each model, then each of its skeletons.
fn judged(verdicts: Vec<ModelVerdict>) -> Arc<ScriptedJudge> {
    ScriptedJudge::new(verdicts.into_iter().map(Ok).collect())
}

struct Bench {
    dir: tempfile::TempDir,
    turns: FakeTurns,
    images: FakeImages,
    models: Models,
    judge: Arc<ScriptedJudge>,
    cancel: CancellationToken,
    said: Mutex<Vec<String>>,
}

/// A picture with its number as its bytes, so a test can tell which was used.
fn numbered(n: usize, _: &ImageRequest) -> Result<ImageResult, ImageError> {
    Ok(ImageResult {
        bytes: vec![n as u8],
        ..drawn(n as u64)
    })
}

impl Bench {
    fn new(turns: FakeTurns) -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            turns,
            images: FakeImages::new(ImageCapabilities::default()).replying(numbered),
            models: Models::default(),
            judge: ScriptedJudge::new(vec![Ok(pass())]),
            cancel: CancellationToken::new(),
            said: Mutex::default(),
        }
    }

    /// `passes` passes at `entry`, with the best of them.
    async fn run(
        &self,
        entry: &ModelEntry,
        note: Option<&str>,
        passes: usize,
    ) -> Result<(Vec<Attempt>, BestAttempt), String> {
        let on = |p: &str| self.said.lock().unwrap().push(p.to_string());
        let deps = PictureDeps {
            turns: &self.turns,
            images: &self.images,
            models: &self.models,
            judge: self.judge.as_ref(),
            workdir: self.dir.path(),
            cancel: &self.cancel,
            on: &on,
        };
        let mut route = FromPicture::new(&deps, entry, "painted wood", note, 0);
        let mut attempts = Vec::new();
        for _ in 0..passes {
            attempts.push(route.pass().await?);
        }
        Ok((attempts, route.best().unwrap()))
    }

    fn read(&self, rel: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.path().join("assets/generated/model").join(rel)).ok()
    }

    fn seeds(&self) -> Vec<Option<u64>> {
        let seen = self.models.requests.lock().unwrap();
        seen.iter().map(|r| r.seed).collect()
    }

    fn rig_seeds(&self) -> Vec<Option<u64>> {
        let seen = self.models.rig_requests.lock().unwrap();
        seen.iter().map(|r| r.seed).collect()
    }

    /// Which picture each model was made from.
    fn pictures(&self) -> Vec<u8> {
        let seen = self.models.requests.lock().unwrap();
        seen.iter().map(|r| r.picture[0]).collect()
    }
}

fn subject(s: &str) -> Value {
    json!({ "subject": s })
}

fn ok() -> Value {
    json!({ "ok": true, "problems": [] })
}

fn no(problem: &str) -> Value {
    json!({ "ok": false, "problems": [problem] })
}

fn ogre() -> ModelEntry {
    ModelEntry {
        made_from: MadeFrom::Picture,
        humanoid: true,
        parts: Vec::new(),
        clips: Vec::new(),
        ..entry("ogre")
    }
}

/// The ogre with a clip, so that it needs a skeleton.
fn walker() -> ModelEntry {
    ModelEntry {
        clips: entry("ogre").clips,
        ..ogre()
    }
}

fn barrel() -> ModelEntry {
    ModelEntry {
        made_from: MadeFrom::Picture,
        ..prop("barrel", "Barrel")
    }
}

#[test]
fn the_picture_prompt_holds_the_pose_the_subject_and_the_style() {
    let p = picture_prompt(&ogre(), "painted wood", " a fat ogre. ");
    assert!(p.starts_with("Full-body character reference of a fat ogre, standing"));
    assert!(p.contains("T-pose") && p.ends_with("no shadow. Style: painted wood"));

    let p = picture_prompt(&barrel(), "", "a barrel");
    assert!(!p.contains("T-pose") && !p.contains("Style") && p.ends_with("no shadow."));

    let axe = ModelEntry {
        held_by: Some(HeldBy {
            id: "ogre".into(),
            hand: "left".into(),
        }),
        ..barrel()
    };
    assert!(picture_prompt(&axe, "", "an axe").contains("upright on its end"));
}

#[test]
fn reads_a_look_and_never_takes_a_silent_no_for_a_yes() {
    assert_eq!(parse_look(Some(&ok())), Some(Vec::new()));
    assert_eq!(
        parse_look(Some(&no(" two heads "))),
        Some(vec!["two heads".into()])
    );
    let bare = parse_look(Some(&json!({ "ok": false }))).unwrap();
    assert_eq!(bare, ["It was turned down without a reason."]);
    assert_eq!(parse_look(Some(&json!({ "problems": [] }))), None);
    assert_eq!(parse_look(None), None);
}

#[tokio::test]
async fn a_good_pass_writes_the_picture_the_model_and_how_it_was_made() {
    let b = Bench::new(
        FakeTurns::new(true)
            .call(subject("a fat ogre"))
            .call(ok())
            .call(ok()),
    );
    let (attempts, best) = b.run(&ogre(), None, 1).await.unwrap();

    assert!(attempts[0].done && attempts[0].kept && best.done);
    assert_eq!(attempts[0].warnings, Vec::<String>::new());
    assert_eq!(b.read("ogre/picture.png").unwrap(), [1]);
    assert_eq!(b.read("ogre/ogre.glb"), pass().glb);
    assert!(b.read("ogre/sheet.png").is_some());
    let how = b.read("ogre/attempts/create-01/made.json").unwrap();
    let how: Value = serde_json::from_slice(&how).unwrap();
    assert!(how["picture"]["prompt"]
        .as_str()
        .unwrap()
        .contains("a fat ogre"));
    assert_eq!(
        (&how["picture"]["seed"], &how["model"]["seed"]),
        (&json!(1), &json!(7))
    );
    // Neither the server's GLB nor a second copy of the clean one stays.
    let left = std::fs::read_dir(
        b.dir
            .path()
            .join("assets/generated/model/ogre/attempts/create-01"),
    );
    let mut left: Vec<_> = left.unwrap().map(|f| f.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(
        left,
        ["made.json", "picture.png", "problems.txt", "sheet.png"]
    );

    // The last look compares the sheet with the picture.
    let seen = b.turns.seen();
    assert_eq!(seen[1].images, [vec![1]]);
    assert_eq!(seen[2].images, [vec![1], data_url_bytes(PNG).unwrap()]);
    let said = format!("{} · Painting the texture", ogre().title);
    assert!(b.said.lock().unwrap().contains(&said));
}

#[tokio::test]
async fn a_prop_gets_fewer_triangles_than_a_character() {
    for (e, faces) in [(ogre(), 15_000), (barrel(), PROP_FACES)] {
        let b = Bench::new(FakeTurns::new(false));
        b.run(&e, None, 1).await.unwrap();
        assert_eq!(b.models.requests.lock().unwrap()[0].faces, faces);
    }
}

#[tokio::test]
async fn a_rejected_picture_is_redrawn_before_any_model_is_made() {
    let turns = FakeTurns::new(true)
        .call(subject("an ogre"))
        .call(no("It holds a club."))
        .call(subject("a bare-handed ogre"))
        .call(ok())
        .call(ok());
    let b = Bench::new(turns);
    let (attempts, _) = b.run(&ogre(), None, 1).await.unwrap();
    assert!(attempts[0].done);
    assert_eq!(b.pictures(), [2]);
    // The second prompt is told what went wrong with the first.
    let again = &b.turns.seen()[2].prompt;
    assert!(again.contains("It holds a club.") && again.contains("reference of an ogre"));
}

#[tokio::test]
async fn a_picture_never_accepted_still_gives_a_model_that_needs_work() {
    let mut turns = FakeTurns::new(true);
    for _ in 0..3 {
        turns = turns.call(subject("an ogre")).call(no("It holds a club."));
    }
    let b = Bench::new(turns.call(ok()));
    let (attempts, best) = b.run(&ogre(), None, 1).await.unwrap();
    assert_eq!(b.images.requests().len(), 3);
    assert_eq!(b.pictures(), [3]);
    assert!(!attempts[0].done && attempts[0].verdict.glb.is_some());
    assert_eq!(best.problems, ["It holds a club."]);
}

#[tokio::test]
async fn a_rejected_model_gets_another_seed_and_then_another_picture() {
    let turns = FakeTurns::new(true)
        .call(subject("an ogre"))
        .call(ok())
        .call(no("One leg is missing."))
        .call(no("The head is melted."))
        .call(subject("a taller ogre"))
        .call(ok())
        .call(ok());
    let b = Bench::new(turns);
    let (attempts, best) = b.run(&ogre(), None, 3).await.unwrap();
    assert_eq!(b.pictures(), [1, 1, 2]);
    assert_eq!(b.seeds(), [None, Some(8), None]);
    assert!(b.turns.seen()[4].prompt.contains("The head is melted."));
    assert_eq!((attempts[2].n, best.n, best.done), (3, 3, true));
    assert_eq!(b.read("ogre/picture.png").unwrap(), [2]);
}

#[tokio::test]
async fn a_server_that_fails_is_a_problem_and_the_picture_is_kept() {
    let b = Bench::new(
        FakeTurns::new(true)
            .call(subject("an ogre"))
            .call(ok())
            .call(ok()),
    );
    b.models
        .queue
        .lock()
        .unwrap()
        .push_back(Err("The server is out of memory.".into()));
    let (attempts, best) = b.run(&ogre(), None, 2).await.unwrap();
    assert_eq!(
        attempts[0].problems,
        ["The model could not be made: The server is out of memory."]
    );
    assert!(!attempts[0].done && best.done);
    assert_eq!((b.images.requests().len(), b.pictures()), (1, vec![1, 1]));
}

#[tokio::test]
async fn a_picture_that_cannot_be_drawn_is_a_problem() {
    let mut b = Bench::new(FakeTurns::new(true));
    b.images = FakeImages::new(ImageCapabilities::default()).replying(|_, _| {
        Err(ImageError::new(
            ImageErrorKind::Unreachable,
            "gpu:3000 is off",
        ))
    });
    let (attempts, _) = b.run(&barrel(), None, 1).await.unwrap();
    assert_eq!(
        attempts[0].problems,
        ["The picture could not be drawn: gpu:3000 is off"]
    );
    assert!(b.pictures().is_empty());
    assert!(b.read("barrel/attempts/create-01/problems.txt").is_some());
    assert!(b.read("barrel/picture.png").is_none());
}

#[tokio::test]
async fn a_model_the_check_turns_down_is_not_looked_at() {
    let mut b = Bench::new(FakeTurns::new(true).call(subject("a barrel")).call(ok()));
    b.judge = ScriptedJudge::new(vec![Ok(fail(&["It is open."], true))]);
    let (_, best) = b.run(&barrel(), None, 1).await.unwrap();
    assert_eq!(best.problems, ["It is open."]);
    assert_eq!(b.turns.seen().len(), 2);
}

#[tokio::test]
async fn a_model_that_cannot_see_skips_both_looks_and_says_so() {
    let b = Bench::new(FakeTurns::new(false).call(subject("an ogre")));
    let (attempts, _) = b.run(&ogre(), None, 1).await.unwrap();
    assert!(attempts[0].done);
    assert_eq!(attempts[0].warnings, [NOBODY_LOOKED]);
    assert_eq!(b.turns.seen().len(), 1);
}

#[tokio::test]
async fn a_look_that_fails_is_no_opinion_and_no_prompt_is_the_description() {
    let turns = FakeTurns::new(true)
        .reply(Err(TurnError::Failed("loading".into())))
        .reply(Err(TurnError::Failed("loading.".into())))
        .reply(Ok(Vec::new()));
    let b = Bench::new(turns);
    let (attempts, _) = b.run(&barrel(), None, 1).await.unwrap();
    assert!(attempts[0].done);
    assert_eq!(
        attempts[0].warnings,
        [
            "Nobody looked at the picture: loading.",
            "Nobody looked at the model: the creation model gave no answer."
        ]
    );
    let description = barrel().description;
    assert!(b.images.requests()[0]
        .prompt
        .contains(description.trim_end_matches('.')));
}

#[test]
fn only_a_character_is_to_be_dressed_and_bare_handed() {
    let asked = |e: &ModelEntry| subject_question(e, None, None);
    for words in ["Say nothing about weapons", "what covers the legs"] {
        assert!(asked(&ogre()).contains(words), "{words}");
        assert!(!asked(&barrel()).contains(words), "{words}");
    }
}

#[tokio::test]
async fn the_users_note_goes_into_the_picture() {
    let b = Bench::new(FakeTurns::new(false));
    b.run(&ogre(), Some("make it green"), 1).await.unwrap();
    assert!(b.turns.seen()[0]
        .prompt
        .contains("The user asked for this change: make it green"));
}

#[tokio::test]
async fn a_cancelled_run_stops_at_once() {
    let b = Bench::new(FakeTurns::new(true).reply(Err(TurnError::Cancelled)));
    assert_eq!(b.run(&ogre(), None, 1).await.unwrap_err(), CANCELLED);

    let b = Bench::new(FakeTurns::new(false));
    b.cancel.cancel();
    assert_eq!(b.run(&ogre(), None, 1).await.unwrap_err(), CANCELLED);
    assert!(b.read("ogre/ogre.glb").is_none());
}

/// An image host with or without a model that draws.
struct Drawing(Option<DrawingModel>);

#[async_trait]
impl JobImageHost for Drawing {
    fn drawing_model(&self) -> Option<DrawingModel> {
        self.0.clone()
    }
    async fn capabilities(&self) -> ImageCapabilities {
        ImageCapabilities::default()
    }
    async fn generate(
        &self,
        _: &ImageRequest,
        _: &CancellationToken,
    ) -> Result<ImageResult, ImageError> {
        unreachable!()
    }
}

#[tokio::test]
async fn both_servers_must_be_there() {
    let on = Drawing(Some(DrawingModel::default()));
    let off = Models {
        off: true,
        ..Models::default()
    };
    assert_eq!(servers_ready(&on, &Models::default()).await, Ok(()));
    assert_eq!(servers_ready(&on, &off).await, Err("off".into()));
    let none = servers_ready(&Drawing(None), &Models::default()).await;
    assert_eq!(none, Err(NO_IMAGE_MODEL.into()));
}

#[tokio::test]
async fn a_model_with_clips_gets_a_skeleton_that_bends_well() {
    let mut b = Bench::new(FakeTurns::new(false));
    let mut rigged = bent(BEND_LIMIT, 5);
    rigged.bend.as_mut().unwrap().warnings = vec!["2 bones move nothing.".into()];
    b.judge = judged(vec![pass(), rigged]);
    let (attempts, best) = b.run(&walker(), None, 1).await.unwrap();
    assert!(attempts[0].done && best.done);
    assert!(attempts[0]
        .warnings
        .contains(&"2 bones move nothing.".to_string()));
    // The skeleton goes on the clean model, not on what the server made.
    let asked = b.models.rig_requests.lock().unwrap()[0].clone();
    assert_eq!(Some(asked.glb), pass().glb);
    assert_eq!(asked.bone_names, BoneNames::Mixamo);
    assert_eq!(b.read("ogre/ogre.glb").unwrap(), [5]);
    assert_eq!(b.read("ogre/ogre.rigged.glb").unwrap(), [5]);
    assert!(b.read("ogre/bend.png").is_some());
    assert!(b.read("ogre/attempts/create-01/bend.png").is_some());
    let how = b.read("ogre/attempts/create-01/made.json").unwrap();
    let how: Value = serde_json::from_slice(&how).unwrap();
    assert_eq!(how["rig"]["bones"], 52);
    assert_eq!(how["rig"]["stretched_edges"], BEND_LIMIT);
}

#[tokio::test]
async fn a_model_without_clips_gets_no_skeleton() {
    let b = Bench::new(FakeTurns::new(false));
    b.run(&ogre(), None, 1).await.unwrap();
    assert!(b.rig_seeds().is_empty());
    assert!(b.read("ogre/ogre.rigged.glb").is_none());
}

#[test]
fn a_godot_project_gets_godots_bone_names() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(bone_names(dir.path()), BoneNames::Mixamo);
    std::fs::write(dir.path().join("project.godot"), "").unwrap();
    assert_eq!(bone_names(dir.path()), BoneNames::Godot);
}

#[tokio::test]
async fn a_skeleton_that_tears_gets_one_more_seed() {
    let mut b = Bench::new(FakeTurns::new(false));
    b.judge = judged(vec![pass(), bent(40, 5), bent(3, 6)]);
    let (attempts, _) = b.run(&walker(), None, 1).await.unwrap();
    assert!(attempts[0].done);
    assert_eq!(b.rig_seeds(), [None, Some(51)]);
    assert_eq!(b.read("ogre/ogre.glb").unwrap(), [6]);
}

#[tokio::test]
async fn when_both_tear_the_better_one_is_kept_and_the_model_is_made_again() {
    let mut b = Bench::new(FakeTurns::new(false));
    b.judge = judged(vec![pass(), bent(30, 5), bent(47, 6), pass(), bent(0, 7)]);
    let (attempts, best) = b.run(&walker(), None, 2).await.unwrap();
    assert!(!attempts[0].done);
    let problem = &attempts[0].problems[0];
    assert!(problem.contains("30 edges") && problem.contains("\"Arms forward\""));
    assert_eq!(attempts[0].verdict.glb, Some(vec![5]));
    // The same picture, another model.
    assert_eq!((b.pictures(), b.seeds()), (vec![1, 1], vec![None, Some(8)]));
    assert_eq!((best.n, best.done), (2, true));
    assert_eq!(b.read("ogre/ogre.rigged.glb").unwrap(), [7]);
}

#[tokio::test]
async fn a_skeleton_that_is_not_human_like_is_a_problem() {
    let mut b = Bench::new(FakeTurns::new(false));
    let mut animal = bent(0, 5);
    animal.bend.as_mut().unwrap().humanoid = false;
    b.judge = judged(vec![pass(), animal]);
    let (_, best) = b.run(&walker(), None, 1).await.unwrap();
    assert!(!best.done);
    assert!(best.problems[0].contains("not human-like"));
}

#[tokio::test]
async fn a_rigging_server_that_fails_costs_no_new_model() {
    let mut b = Bench::new(FakeTurns::new(false));
    b.models
        .rigs
        .lock()
        .unwrap()
        .push_back(Err("It is restarting.".into()));
    b.judge = judged(vec![pass(), bent(0, 5)]);
    let (attempts, best) = b.run(&walker(), None, 2).await.unwrap();
    assert_eq!(
        attempts[0].problems,
        ["The skeleton could not be made: It is restarting."]
    );
    // Even so there is a model to load.
    assert_eq!(attempts[0].verdict.glb, pass().glb);
    assert_eq!(b.seeds().len(), 1);
    assert!(best.done && best.n == 2);
    assert_eq!(attempts[1].warnings, [NOBODY_LOOKED]);
}

#[tokio::test]
async fn a_skeleton_beats_none_and_a_better_model_leaves_no_old_one_behind() {
    // The first pass has one problem and no skeleton, the second one problem
    // and a skeleton: it is the better.
    let mut b = Bench::new(FakeTurns::new(false));
    b.models.rigs.lock().unwrap().push_back(Err("off".into()));
    b.judge = judged(vec![pass(), bent(40, 5), bent(41, 6)]);
    let (_, best) = b.run(&walker(), None, 2).await.unwrap();
    assert_eq!((best.n, best.done), (2, false));
    assert_eq!(b.read("ogre/ogre.rigged.glb").unwrap(), [5]);

    // A rebuild that makes no model leaves the old one whole.
    b.models.queue.lock().unwrap().push_back(Err("off".into()));
    b.run(&walker(), Some("taller"), 1).await.unwrap();
    assert_eq!(b.read("ogre/ogre.glb").unwrap(), [5]);
    assert_eq!(b.read("ogre/ogre.rigged.glb").unwrap(), [5]);

    // A rebuild in the same folder that gets no skeleton takes the old away.
    b.models.rigs.lock().unwrap().push_back(Err("off".into()));
    b.judge = judged(vec![pass()]);
    b.run(&walker(), Some("taller"), 1).await.unwrap();
    assert_eq!(b.read("ogre/ogre.glb"), pass().glb);
    assert!(b.read("ogre/ogre.rigged.glb").is_none() && b.read("ogre/bend.png").is_none());
}
