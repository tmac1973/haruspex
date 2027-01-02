//! The 3D models job in `haruspex-core`, end to end against a scripted model,
//! a scripted judge and a stand-in `check_3d`: the spec it reads or writes,
//! the rounds a model is built in, the review, the clips, the report and the
//! hand-off.

mod common;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine;
use image::{ImageEncoder, Rgba, RgbaImage};
use serde_json::{json, Value};

use haruspex_core::db::JobRunWithSteps;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{
    DrawingModel, ImageCapabilities, ImageError, ImageErrorKind, ImageRequest, ImageResult,
    JobImageHost,
};
use haruspex_core::job_model3d::{
    JobModel3dHost, Made3d, Model3dKind, Model3dRequest, OnPhase, RigRequest,
};
use haruspex_core::jobs::pipelines::model_generation::spec::{model_dir, ModelSpec};
use haruspex_core::jobs::pipelines::model_generation::write::render_model_spec;
use haruspex_core::model_judge::{
    JudgeError, ModelBend, ModelClip, ModelEntry, ModelFiles, ModelJudge, ModelJudgeHost,
    ModelSource, ModelStage, ModelVerdict,
};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, HostToolBridge, InteractionDelegate, QuestionImage,
    QuestionOptionDetail, ToolDefinition, ToolExecContext, ToolMeta, ToolOutput,
    UserQuestionRequest, CODE_HELPER_FAMILY,
};

use common::{harness_with, make_job, run_job, wait_for_run, Harness, Reply};

const SPEC_PATH: &str = "assets/haruspex-models.json";
const REPORT_PATH: &str = "assets/REPORT-models.md";

/// A PNG `width` × `height`, as a data URL, the way the judge's page sends
/// a sheet.
fn sheet(width: u32, height: u32) -> String {
    let img = RgbaImage::from_pixel(width, height, Rgba([200, 120, 40, 255]));
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(img.as_raw(), width, height, image::ExtendedColorType::Rgba8)
        .unwrap();
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

fn pass(glb: &[u8]) -> ModelVerdict {
    ModelVerdict {
        done: true,
        text: "Wrote the GLB.".into(),
        sheet_png: Some(sheet(4, 2)),
        glb: Some(glb.to_vec()),
        ..ModelVerdict::default()
    }
}

fn not_done(problem: &str, glb: &[u8]) -> ModelVerdict {
    ModelVerdict {
        done: false,
        problems: vec![problem.into()],
        ..pass(glb)
    }
}

/// A judge that gives verdicts from a script, and notes what it was asked.
#[derive(Default)]
struct Judge {
    verdicts: Mutex<VecDeque<ModelVerdict>>,
    calls: Mutex<Vec<(String, ModelStage)>>,
}

impl Judge {
    fn new(verdicts: Vec<ModelVerdict>) -> Arc<Self> {
        Arc::new(Self {
            verdicts: Mutex::new(verdicts.into()),
            calls: Mutex::default(),
        })
    }

    fn calls(&self) -> Vec<(String, ModelStage)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl ModelJudge for Judge {
    async fn judge(
        &self,
        entry: &ModelEntry,
        _files: &ModelFiles,
        stage: ModelStage,
        _: &ModelSource,
    ) -> Result<ModelVerdict, JudgeError> {
        self.calls.lock().unwrap().push((entry.id.clone(), stage));
        self.verdicts
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| JudgeError::Failed("no verdict scripted".into()))
    }
}

struct Judges(Arc<Judge>);

impl ModelJudgeHost for Judges {
    fn model_judge(
        &self,
        _workdir: &Path,
        _cancel: CancellationToken,
    ) -> Option<Arc<dyn ModelJudge>> {
        Some(self.0.clone())
    }
}

/// `check_3d` as the host offers it, saying only that it checked.
#[derive(Default)]
struct Check3d {
    calls: AtomicUsize,
}

#[async_trait]
impl HostToolBridge for Check3d {
    fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        vec![(
            ToolDefinition::function("check_3d", "Check a model.", json!({ "type": "object" })),
            ToolMeta {
                name: "check_3d".into(),
                family: CODE_HELPER_FAMILY.into(),
                deferred_on_lean: false,
                parallel_safe: false,
            },
        )]
    }

    async fn execute(&self, name: &str, _: Value, _: &ToolExecContext) -> Option<ToolOutput> {
        (name == "check_3d").then(|| {
            self.calls.fetch_add(1, Ordering::SeqCst);
            ToolOutput::ok("Checked.")
        })
    }
}

/// An image cache, the only part of an image host the review uses.
#[derive(Default)]
struct Cache {
    kept: AtomicUsize,
}

#[async_trait]
impl JobImageHost for Cache {
    fn drawing_model(&self) -> Option<DrawingModel> {
        None
    }

    async fn capabilities(&self) -> ImageCapabilities {
        ImageCapabilities::default()
    }

    async fn generate(
        &self,
        _: &ImageRequest,
        _: &CancellationToken,
    ) -> Result<ImageResult, ImageError> {
        Err(ImageError::new(ImageErrorKind::Rejected, "no drawing here"))
    }

    async fn store_image(&self, _png: &[u8], _width: u32, _height: u32) -> Option<String> {
        let n = self.kept.fetch_add(1, Ordering::SeqCst);
        Some(format!("kept-{n}"))
    }
}

async fn harness(script: Vec<Reply>, judge: Option<Arc<Judge>>) -> (Harness, Arc<Check3d>) {
    let h = harness_with(script, Reply::Text("unexpected request".into()), 0, |_| {}).await;
    if let Some(judge) = judge {
        h.core.set_model_judges(Arc::new(Judges(judge)));
    }
    let check = Arc::new(Check3d::default());
    h.core.tools.set_host_bridge(check.clone());
    (h, check)
}

fn call(name: &'static str, args: Value) -> Reply {
    Reply::ToolCall(name, args.to_string())
}

fn write(path: &str, content: &str) -> Reply {
    call("fs_write_text", json!({ "path": path, "content": content }))
}

fn check(id: &str) -> Reply {
    let dir = model_dir(id);
    call(
        "check_3d",
        json!({ "path": format!("{dir}{id}.js"), "out": format!("{dir}{id}.glb") }),
    )
}

fn build_path(id: &str) -> String {
    format!("{}{id}.js", model_dir(id))
}

fn crate_entry() -> ModelEntry {
    ModelEntry {
        id: "crate".into(),
        title: "Crate".into(),
        description: "a wooden crate".into(),
        height_m: 0.6,
        parts: Vec::new(),
        clips: Vec::new(),
        dir: model_dir("crate"),
        ..ModelEntry::default()
    }
}

fn fox_entry() -> ModelEntry {
    ModelEntry {
        id: "fox".into(),
        title: "Fox".into(),
        description: "a small orange fox".into(),
        height_m: 0.5,
        parts: vec!["Head".into(), "Tail".into()],
        clips: vec![ModelClip {
            name: "walk".into(),
            seconds: 1.0,
            looping: true,
            airborne: None,
            action: "trots forward".into(),
        }],
        dir: model_dir("fox"),
        ..ModelEntry::default()
    }
}

fn write_spec(ws: &Path, entries: Vec<ModelEntry>) {
    let spec = ModelSpec {
        style: "low-poly".into(),
        entries,
    };
    std::fs::create_dir_all(ws.join("assets")).unwrap();
    std::fs::write(ws.join(SPEC_PATH), render_model_spec(&spec)).unwrap();
}

fn config(extra: Value) -> Value {
    let mut c = json!({ "run_mode": "unattended" });
    for (k, v) in extra.as_object().unwrap() {
        c[k] = v.clone();
    }
    c
}

fn step_output(run: &JobRunWithSteps, ordering: usize) -> &str {
    run.steps[ordering].output.as_deref().unwrap_or_default()
}

fn sorted_tools(h: &Harness, request: usize) -> Vec<String> {
    let mut tools = h.llm.tool_names(request);
    tools.sort();
    tools
}

/// The content of every tool result request `index` carried.
fn tool_results(h: &Harness, index: usize) -> Vec<String> {
    h.llm.request(index)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["content"].as_str().map(String::from))
        .collect()
}

#[tokio::test]
async fn a_run_from_a_written_spec_builds_until_the_judge_passes_and_hands_off_to_coding() {
    let judge = Judge::new(vec![
        not_done("Too short: 0.3 m of 0.6 m.", b"glb-1"),
        pass(b"glb-2"),
    ]);
    let script = vec![
        write(&build_path("crate"), "// one"),
        check("crate"),
        Reply::Text("Built it.".into()),
        write(&build_path("crate"), "// two"),
        check("crate"),
    ];
    let (h, check3d) = harness(script, Some(judge.clone())).await;
    let ws = h.workspace("ws");
    write_spec(&ws, vec![crate_entry()]);
    let cfg = config(json!({ "coding_run": { "plan_dir": "plan/" } }));
    let job_id = make_job(&h.user, "model_generation", Some(&ws), Some(cfg), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(run.result_json.is_none(), "the models are the files");
    let titles: Vec<&str> = run
        .steps
        .iter()
        .map(|s| s.prompt_rendered.as_str())
        .collect();
    assert_eq!(titles, ["Spec", "Create", "Animate", "Report", "Hand off"]);
    assert!(run.steps.iter().all(|s| s.status == "succeeded"));
    assert_eq!(
        step_output(&run, 0),
        "assets/haruspex-models.json — 1 model(s), 0 animated"
    );

    // Judged once per check_3d batch; a turn's end with the same source
    // gives back the same attempt.
    assert_eq!(
        judge.calls(),
        [
            ("crate".to_string(), ModelStage::Create),
            ("crate".to_string(), ModelStage::Create)
        ]
    );
    assert_eq!(check3d.calls.load(Ordering::SeqCst), 2);
    // The first turn went on after a failing check; the second ended on the
    // passing one, with no further call.
    assert_eq!(
        h.llm.prompt(3).lines().next().unwrap(),
        format!(
            "Crate ({}) is not done yet. The last check found:",
            build_path("crate")
        )
    );
    assert!(h.llm.prompt(3).contains("- Too short: 0.3 m of 0.6 m."));
    // Any request after the fifth is the coding run's.
    assert!(
        (5..h.llm.request_count())
            .all(|i| !h.llm.system_prompt(i).starts_with("You build one 3D model")),
        "no call after the passing batch"
    );
    // A creation turn: its folder only, the model's files and the checker.
    assert_eq!(
        sorted_tools(&h, 0),
        [
            "check_3d",
            "fs_edit_text",
            "fs_list_dir",
            "fs_read_text",
            "fs_write_text"
        ]
    );
    assert!(h.llm.system_prompt(0).contains(
        "- You may only WRITE inside `assets/generated/model/crate/` (relative to the working \
         directory)."
    ));
    assert!(h
        .llm
        .system_prompt(0)
        .contains("Style for every model in this set: low-poly"));

    let dir = ws.join(model_dir("crate"));
    assert_eq!(std::fs::read(dir.join("crate.glb")).unwrap(), b"glb-2");
    assert!(dir.join("sheet.png").is_file());
    assert_eq!(
        std::fs::read_to_string(dir.join("crate.js")).unwrap(),
        "// two"
    );
    assert!(dir.join("attempts/create-01/crate.js").is_file());
    assert!(dir.join("attempts/create-02/crate.glb").is_file());
    assert_eq!(
        step_output(&run, 1),
        "1 of 1 model(s) done.\n\n- crate — done"
    );
    assert_eq!(step_output(&run, 2), "Skipped — no built model has clips.");
    let report = std::fs::read_to_string(ws.join(REPORT_PATH)).unwrap();
    assert!(report.starts_with("# 3D models report"), "{report}");
    assert!(
        report.contains("Built on Settings default; animated on Settings default."),
        "{report}"
    );
    assert_eq!(
        step_output(&run, 3),
        "| Model | State | Height | Parts | Clips | Problems |\n|---|---|---|---|---|---|\n\
         | Crate | done | 0.6 m | — | — | — |\n\nReport: assets/REPORT-models.md"
    );

    // The coding run is made and started, told where the spec is.
    let coding = h
        .user
        .list_jobs()
        .unwrap()
        .into_iter()
        .find(|j| j.job_type == "autonomous_coding")
        .expect("a coding job");
    let coding_cfg: Value = serde_json::from_str(
        h.user
            .get_job(coding.id)
            .unwrap()
            .type_config
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(coding_cfg["plan_dir"], "plan/");
    assert_eq!(coding_cfg["models_spec_path"], SPEC_PATH);
    assert_eq!(coding_cfg["missing_models"], json!([]));
    let coding_runs = h.user.list_job_runs(coding.id).unwrap();
    assert!(
        step_output(&run, 4).starts_with(&format!(
            "Started coding job {} (run {}) against {SPEC_PATH}.",
            coding.id, coding_runs[0].id
        )),
        "{}",
        step_output(&run, 4)
    );
    h.runner.cancel_run(None, coding_runs[0].id);
    wait_for_run(&h.user, coding_runs[0].id).await;
}

#[tokio::test]
async fn a_run_with_no_spec_writes_one_from_the_description() {
    let submitted = json!({
        "style": "chunky, flat colours",
        "entries": [{ "title": "Crate", "description": "a wooden crate", "height_m": 0.6 }]
    });
    let script = vec![
        call("submit_model_spec", submitted),
        write(&build_path("crate"), "// crate"),
        check("crate"),
    ];
    let judge = Judge::new(vec![pass(b"glb")]);
    let (h, _) = harness(script, Some(judge)).await;
    let ws = h.workspace("ws");
    let cfg = config(json!({ "description": "A warehouse game" }));
    let job_id = make_job(&h.user, "model_generation", Some(&ws), Some(cfg), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        step_output(&run, 0),
        format!("Wrote {SPEC_PATH} — 1 model(s), 0 animated\n\nStyle: chunky, flat colours")
    );
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(ws.join(SPEC_PATH)).unwrap()).unwrap();
    assert_eq!(written["entries"][0]["id"], "crate");
    assert_eq!(
        written["entries"][0]["dir"],
        "assets/generated/model/crate/"
    );
    // The derivation could read the project, and nothing else.
    assert_eq!(
        sorted_tools(&h, 0),
        [
            "code_glob",
            "code_grep",
            "fs_list_dir",
            "fs_read_text",
            "recall_result",
            "submit_model_spec"
        ]
    );
    assert!(h.llm.system_prompt(0).contains("A warehouse game"));
    assert_eq!(
        h.llm.prompt(0),
        "List the 3D models this project needs, then call submit_model_spec."
    );
    assert!(ws.join(model_dir("crate")).join("crate.glb").is_file());
    assert_eq!(
        step_output(&run, 4),
        "Nothing chained — this run carried no coding configuration."
    );
}

/// An image model and a 3D server that always make the same things.
#[derive(Default)]
struct Studio {
    /// The 3D server is off.
    off: bool,
    made: AtomicUsize,
}

#[async_trait]
impl JobImageHost for Studio {
    fn drawing_model(&self) -> Option<DrawingModel> {
        Some(DrawingModel::default())
    }

    async fn capabilities(&self) -> ImageCapabilities {
        ImageCapabilities::default()
    }

    async fn generate(
        &self,
        _: &ImageRequest,
        _: &CancellationToken,
    ) -> Result<ImageResult, ImageError> {
        Ok(ImageResult {
            bytes: b"picture".to_vec(),
            ..ImageResult::default()
        })
    }
}

#[async_trait]
impl JobModel3dHost for Studio {
    async fn ready(&self, _: Model3dKind) -> Result<(), String> {
        if self.off {
            return Err("No 3D model answers. See Settings → 3D generation.".into());
        }
        Ok(())
    }

    async fn generate(
        &self,
        request: Model3dRequest,
        _: &CancellationToken,
        _: OnPhase<'_>,
    ) -> Result<Made3d, String> {
        assert_eq!(request.picture, b"picture");
        self.made.fetch_add(1, Ordering::SeqCst);
        Ok(Made3d {
            glb: b"raw".to_vec(),
            ..Made3d::default()
        })
    }

    async fn rig(
        &self,
        request: RigRequest,
        _: &CancellationToken,
        _: OnPhase<'_>,
    ) -> Result<Made3d, String> {
        assert_eq!(request.glb, b"ogre");
        Ok(Made3d {
            glb: b"raw rig".to_vec(),
            ..Made3d::default()
        })
    }
}

/// A character is made from a picture and its hammer in code, in one run from
/// a description.
#[tokio::test]
async fn a_job_makes_its_characters_from_pictures_and_the_rest_in_code() {
    let submitted = json!({
        "style": "sculpted",
        "entries": [
            { "title": "Ogre", "description": "a fat ogre", "height_m": 2.3, "body": "humanoid",
              "clips": [{ "name": "Walk", "seconds": 1.2, "action": "walks heavily" }] },
            { "title": "Hammer", "description": "a war hammer", "height_m": 1.4,
              "held_by": { "title": "Ogre", "hand": "right" } }
        ]
    });
    let rigged = ModelVerdict {
        bend: Some(ModelBend {
            humanoid: true,
            poses: vec![("Sitting".into(), 0)],
            ..ModelBend::default()
        }),
        ..pass(b"rigged ogre")
    };
    let judge = Judge::new(vec![pass(b"ogre"), rigged, pass(b"hammer")]);
    let script = vec![
        call("submit_model_spec", submitted),
        call(
            "submit_picture_prompt",
            json!({ "subject": "a fat green ogre" }),
        ),
        write(&build_path("hammer"), "// hammer"),
        check("hammer"),
    ];
    let (h, _) = harness(script, Some(judge.clone())).await;
    let studio = Arc::new(Studio::default());
    let images = studio.clone();
    h.core.set_job_images(Arc::new(move |_| images.clone()));
    h.core.set_job_model3d(studio.clone());
    let ws = h.workspace("ws");
    let cfg = config(json!({ "description": "An ogre", "models_from": "characters" }));
    let job_id = make_job(&h.user, "model_generation", Some(&ws), Some(cfg), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(h.llm.system_prompt(0).contains("made from a picture"));
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(ws.join(SPEC_PATH)).unwrap()).unwrap();
    let [ogre, hammer] = [&written["entries"][0], &written["entries"][1]];
    assert_eq!(ogre["made_from"], "picture");
    assert_eq!(ogre["clips"][0]["name"], "Idle");
    assert!(hammer.get("made_from").is_none());
    assert_eq!(hammer["held_by"], json!({ "id": "ogre", "hand": "right" }));

    assert_eq!(h.llm.tool_names(1), ["submit_picture_prompt"]);
    assert_eq!(studio.made.load(Ordering::SeqCst), 1);
    let dir = ws.join(model_dir("ogre"));
    for name in ["ogre.glb", "ogre.rigged.glb"] {
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), b"rigged ogre");
    }
    assert_eq!(std::fs::read(dir.join("picture.png")).unwrap(), b"picture");
    assert!(ws.join(model_dir("hammer")).join("hammer.glb").is_file());
    // No clips yet, and the report says so rather than leaving it out.
    let report = std::fs::read_to_string(ws.join(REPORT_PATH)).unwrap();
    assert!(
        report.contains("can't animate a model made from a picture yet"),
        "{report}"
    );
}

#[tokio::test]
async fn a_job_that_needs_a_3d_server_says_it_is_off_before_any_turn() {
    let (h, _) = harness(Vec::new(), Some(Judge::new(Vec::new()))).await;
    let studio = Arc::new(Studio {
        off: true,
        ..Studio::default()
    });
    let images = studio.clone();
    h.core.set_job_images(Arc::new(move |_| images.clone()));
    h.core.set_job_model3d(studio);
    let ws = h.workspace("ws");
    let cfg = config(json!({ "description": "An ogre", "models_from": "characters" }));
    let job_id = make_job(&h.user, "model_generation", Some(&ws), Some(cfg), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert!(run.error.unwrap().contains("Settings → 3D generation"));
    assert_eq!(h.llm.request_count(), 0);
}

/// A person at the window who answers from a script.
struct Reviewer {
    answers: Mutex<VecDeque<String>>,
    asked: Mutex<Vec<UserQuestionRequest>>,
}

impl Reviewer {
    fn new(answers: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers.iter().map(|a| a.to_string()).collect()),
            asked: Mutex::default(),
        })
    }
}

#[async_trait]
impl InteractionDelegate for Reviewer {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        self.asked.lock().unwrap().push(req);
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| "The question was dismissed (aborted).".to_string())
    }

    async fn request_approval(
        &self,
        _: ApprovalRequest,
        _: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        Ok(ApprovalDecision::Approved)
    }
}

#[tokio::test]
async fn an_attended_review_shows_the_sheet_and_rebuilds_a_model_with_the_note() {
    let judge = Judge::new(vec![not_done("Too short.", b"glb-1"), pass(b"glb-2")]);
    let script = vec![
        // One round: the model stops short, and needs work.
        write(&build_path("crate"), "// short"),
        check("crate"),
        Reply::Text("Done, I think.".into()),
        // The rebuild with the note.
        write(&build_path("crate"), "// tall"),
        check("crate"),
    ];
    let (h, _) = harness(script, Some(judge.clone())).await;
    h.core.set_job_images(haruspex_core::same_for_all::<
        dyn haruspex_core::job_images::JobImageHost,
    >(Arc::new(Cache::default())));
    let ws = h.workspace("ws");
    write_spec(&ws, vec![crate_entry()]);
    let cfg = json!({ "run_mode": "attended", "rounds": 1 });
    let job_id = make_job(&h.user, "model_generation", Some(&ws), Some(cfg), &[]);
    let user = Reviewer::new(&["Make it twice as tall", "Keep"]);

    let run_id = h
        .runner
        .run_now_with_delegate(&h.scope(), job_id, "manual", user.clone())
        .unwrap();
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let asked = user.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2, "asked again only after the rebuild");
    assert_eq!(asked[0].question, "Crate: keep this model?");
    assert_eq!(
        asked[0].body.as_deref(),
        Some("Open problems:\n\n- Too short.")
    );
    assert_eq!(
        asked[0].image,
        Some(QuestionImage {
            hash: "kept-0".into(),
            mime: "image/png".into(),
            width: 4,
            height: 2,
        })
    );
    assert_eq!(asked[0].options, ["Keep", "Skip it"]);
    assert_eq!(
        asked[0].option_details,
        [
            QuestionOptionDetail {
                label: "Keep".into(),
                description: None,
                recommended: true,
            },
            QuestionOptionDetail {
                label: "Skip it".into(),
                description: Some(
                    "Leave it out of animation and the report marks it skipped.".into()
                ),
                recommended: false,
            },
        ]
    );
    // Done the second time, so no problems to show.
    assert_eq!(asked[1].body, None);
    assert_eq!(asked[1].image.as_ref().unwrap().hash, "kept-1");
    assert!(
        h.llm.prompt(3).starts_with(
            "The user reviewed this model and asked for a change: Make it twice as tall"
        ),
        "{}",
        h.llm.prompt(3)
    );
    assert_eq!(judge.calls().len(), 2);
    // A rebuild goes on counting attempts.
    let dir = ws.join(model_dir("crate"));
    assert!(dir.join("attempts/create-02/crate.glb").is_file());
    assert_eq!(std::fs::read(dir.join("crate.glb")).unwrap(), b"glb-2");
    assert_eq!(
        step_output(&run, 1),
        "1 of 1 model(s) done.\n\n- crate — done"
    );
}

#[tokio::test]
async fn a_dismissed_review_stops_the_run() {
    let judge = Judge::new(vec![pass(b"glb")]);
    let script = vec![write(&build_path("crate"), "// crate"), check("crate")];
    let (h, _) = harness(script, Some(judge)).await;
    let ws = h.workspace("ws");
    write_spec(&ws, vec![crate_entry()]);
    let cfg = json!({ "run_mode": "attended" });
    let job_id = make_job(&h.user, "model_generation", Some(&ws), Some(cfg), &[]);
    let user = Reviewer::new(&[]);

    let run_id = h
        .runner
        .run_now_with_delegate(&h.scope(), job_id, "manual", user.clone())
        .unwrap();
    let run = wait_for_run(&h.user, run_id).await;

    assert_eq!(run.status, "cancelled", "{:?}", run.error);
    assert_eq!(user.asked.lock().unwrap().len(), 1);
    assert!(!ws.join(REPORT_PATH).exists());
}

#[tokio::test]
async fn an_attended_run_nobody_can_answer_fails_before_any_turn() {
    let (h, _) = harness(vec![], Some(Judge::new(vec![]))).await;
    let ws = h.workspace("ws");
    write_spec(&ws, vec![crate_entry()]);
    let job_id = make_job(&h.user, "model_generation", Some(&ws), None, &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some(
            "The models need reviewing, and nobody can answer this run. Start it from the \
             Haruspex window, or run it unattended."
        )
    );
    assert_eq!(h.llm.request_count(), 0);
}

#[tokio::test]
async fn the_animate_stage_writes_clips_and_puts_back_a_build_module_it_changed() {
    let animated = ModelVerdict {
        clip_sheets: vec![("walk".into(), sheet(4, 2))],
        ..pass(b"glb-animated")
    };
    let judge = Judge::new(vec![pass(b"glb-built"), animated]);
    let fox_anim = format!("{}fox.anim.js", model_dir("fox"));
    let script = vec![
        // Create.
        write(&build_path("fox"), "// the fox"),
        check("fox"),
        // Animate: the model also changes the build module, which is not
        // its to change, so the passing check does not end the turn.
        write(&build_path("fox"), "// my fox now"),
        write(&fox_anim, "// walk"),
        check("fox"),
        Reply::Text("Animated.".into()),
    ];
    let (h, _) = harness(script, Some(judge.clone())).await;
    let ws = h.workspace("ws");
    write_spec(&ws, vec![fox_entry()]);
    let job_id = make_job(
        &h.user,
        "model_generation",
        Some(&ws),
        Some(config(json!({}))),
        &[],
    );

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        judge.calls(),
        [
            ("fox".to_string(), ModelStage::Create),
            ("fox".to_string(), ModelStage::Animate)
        ]
    );
    // The animation turn saw creation's module, wrote only in its folder.
    assert!(
        h.llm.prompt(2).contains("// the fox"),
        "{}",
        h.llm.prompt(2)
    );
    assert!(h.llm.system_prompt(2).contains(
        "- You may only WRITE inside `assets/generated/model/fox/` (relative to the working \
         directory)."
    ));
    let dir = ws.join(model_dir("fox"));
    assert_eq!(
        std::fs::read_to_string(dir.join("fox.js")).unwrap(),
        "// the fox",
        "the build module is put back"
    );
    assert_eq!(std::fs::read(dir.join("fox.glb")).unwrap(), b"glb-animated");
    assert!(dir.join("clip-walk.png").is_file());
    assert!(dir.join("attempts/animate-01/fox.anim.js").is_file());
    assert_eq!(
        step_output(&run, 0),
        "assets/haruspex-models.json — 1 model(s), 1 animated (walk)"
    );
    assert_eq!(
        step_output(&run, 2),
        "1 of 1 animated model(s) done.\n\n- fox — done"
    );
}

#[tokio::test]
async fn a_run_with_no_judge_fails_before_any_turn() {
    let (h, _) = harness(vec![], None).await;
    let ws = h.workspace("ws");
    write_spec(&ws, vec![crate_entry()]);
    let job_id = make_job(
        &h.user,
        "model_generation",
        Some(&ws),
        Some(config(json!({}))),
        &[],
    );

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some(
            "The 3D models job needs a Chromium-family browser (Chrome, Chromium, Brave or \
             Edge) installed to check its models."
        )
    );
    assert_eq!(h.llm.request_count(), 0);
    assert!(!ws.join(REPORT_PATH).exists());
}

#[tokio::test]
async fn a_write_outside_the_models_folder_is_refused() {
    let judge = Judge::new(vec![pass(b"glb")]);
    let script = vec![
        write("src/evil.js", "// not a model"),
        write(&build_path("crate"), "// crate"),
        check("crate"),
    ];
    let (h, _) = harness(script, Some(judge)).await;
    let ws = h.workspace("ws");
    write_spec(&ws, vec![crate_entry()]);
    let job_id = make_job(
        &h.user,
        "model_generation",
        Some(&ws),
        Some(config(json!({}))),
        &[],
    );

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(!ws.join("src/evil.js").exists());
    let refusal = tool_results(&h, 1);
    assert!(
        refusal
            .iter()
            .any(|r| r.contains("src/evil.js") && r.contains("assets/generated/model/crate/")),
        "{refusal:?}"
    );
    assert!(ws.join(model_dir("crate")).join("crate.glb").is_file());
}

#[tokio::test]
async fn a_model_that_never_builds_fails_the_run_after_writing_the_report() {
    let nothing = ModelVerdict {
        done: false,
        problems: vec!["The module threw: boom.".into()],
        ..ModelVerdict::default()
    };
    let judge = Judge::new(vec![nothing]);
    let script = vec![
        write(&build_path("crate"), "// broken"),
        check("crate"),
        Reply::Text("Gave up.".into()),
    ];
    let (h, _) = harness(script, Some(judge)).await;
    let ws = h.workspace("ws");
    write_spec(&ws, vec![crate_entry()]);
    let cfg = config(json!({ "rounds": 1 }));
    let job_id = make_job(&h.user, "model_generation", Some(&ws), Some(cfg), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("No model built. See assets/REPORT-models.md.")
    );
    assert!(ws.join(REPORT_PATH).is_file());
    assert_eq!(
        step_output(&run, 1),
        "0 of 1 model(s) done.\n\n- crate — needs work: The module threw: boom."
    );
}
