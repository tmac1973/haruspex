//! The asset job in `haruspex-core`, end to end against a scripted model and
//! a scripted image backend: the spec it reads or writes, the files it makes,
//! the report, and the hand-off.
//!
//! The pipeline is a port in progress (#1541), so these runs opt in with
//! `set_allow_unported`. The cases are those of the TypeScript runner in
//! `src/lib/agent/jobs/types/asset-generation/pipeline.ts`.

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use image::{ImageEncoder, Rgba, RgbaImage};
use serde_json::{json, Value};

use haruspex_core::db::JobRunWithSteps;
use haruspex_core::image_ops::profile::NormalizeProfile;
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_images::{
    CatalogueModel, DrawingModel, ImageCapabilities, ImageError, ImageErrorKind, ImageRequest,
    ImageResult, JobImageHost,
};
use haruspex_core::tools::{
    ApprovalDecision, ApprovalRequest, InteractionDelegate, QuestionImage, QuestionOptionDetail,
    UserQuestionRequest,
};

use common::{harness_with, make_job, run_job, wait_for_run, Harness, Reply};

const SPEC_PATH: &str = "assets/haruspex-assets.json";
const REPORT_PATH: &str = "assets/REPORT-assets.md";

/// PNG bytes: a coloured disc with a ring on white, different for each `n`.
fn picture(n: usize, edge: u32) -> Vec<u8> {
    let c = edge as f32 / 2.0;
    let img = RgbaImage::from_fn(edge, edge, |x, y| {
        let (dx, dy) = (x as f32 - c, y as f32 - c);
        let d = (dx * dx + dy * dy).sqrt() / c;
        if d > 0.7 {
            Rgba([255, 255, 255, 255])
        } else if d > 0.6 {
            Rgba([20, 20, 30, 255])
        } else {
            let t = ((x + y) as usize + n * 40) % 256;
            Rgba([t as u8, (255 - t) as u8, ((t * 3) % 256) as u8, 255])
        }
    });
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(img.as_raw(), edge, edge, image::ExtendedColorType::Rgba8)
        .unwrap();
    out
}

/// An image backend that draws a picture for every request, bar those after
/// the first (the anchor) whose prompt mentions `refuse`.
#[derive(Default)]
struct Images {
    drawn: AtomicUsize,
    /// Pictures kept for the user to see.
    kept: AtomicUsize,
    refuse: Option<&'static str>,
}

#[async_trait]
impl JobImageHost for Images {
    fn drawing_model(&self) -> Option<DrawingModel> {
        Some(DrawingModel {
            name: "Test pictures".into(),
            backend: "comfyui".into(),
            model: "fake_xl.safetensors".into(),
        })
    }

    async fn capabilities(&self) -> ImageCapabilities {
        ImageCapabilities::default()
    }

    async fn generate(
        &self,
        request: &ImageRequest,
        _cancel: &CancellationToken,
    ) -> Result<ImageResult, ImageError> {
        let past_anchor = self.drawn.load(Ordering::SeqCst) > 0;
        if past_anchor
            && self
                .refuse
                .is_some_and(|word| request.prompt.contains(word))
        {
            return Err(ImageError::new(
                ImageErrorKind::Rejected,
                "The backend refused this prompt.",
            ));
        }
        let n = self.drawn.fetch_add(1, Ordering::SeqCst);
        // Drawn small: the run only needs a real picture, not a big one.
        let edge = request.width.clamp(64, 256);
        Ok(ImageResult {
            bytes: picture(n, edge),
            width: edge,
            height: edge,
            seed: 1000 + n as u64,
            model: request.model.clone(),
            backend: "comfyui".into(),
            ..ImageResult::default()
        })
    }

    async fn store_image(&self, _png: &[u8], _width: u32, _height: u32) -> Option<String> {
        let n = self.kept.fetch_add(1, Ordering::SeqCst);
        Some(format!("kept-{n}"))
    }

    fn catalogue(&self) -> Vec<CatalogueModel> {
        vec![CatalogueModel {
            id: "fake".into(),
            filename: "fake_xl.safetensors".into(),
            native_edge: 1024,
            license: "Test licence".into(),
            description: "Fake XL".into(),
        }]
    }
}

async fn harness(script: Vec<Reply>, images: Option<Arc<Images>>) -> Harness {
    let h = harness_with(script, Reply::Text("unexpected request".into()), 0, |_| {}).await;
    h.runner.set_allow_unported(true);
    if let Some(images) = images {
        h.core.set_job_images(images);
    }
    h
}

/// Unattended, judged by nobody, one attempt per asset.
fn config(extra: Value) -> Value {
    let mut c = json!({
        "run_mode": "unattended",
        "vision_judge": false,
        "max_attempts": 1,
        "anchor_attempts": 1,
    });
    for (k, v) in extra.as_object().unwrap() {
        c[k] = v.clone();
    }
    c
}

/// Two sprites and a texture, in the default profile.
fn spec_json() -> String {
    let entry = |id: &str, kind: &str, prompt: &str| json!({ "id": id, "kind": kind, "prompt": prompt, "out": format!("assets/{id}.png") });
    json!({
        "version": 1,
        "style": { "prompt": "chunky pixel art, thick outlines" },
        "anchor": { "image": "assets/anchor.png", "recipe": "assets/anchor.json" },
        "normalize": serde_json::to_value(NormalizeProfile::default()).unwrap(),
        "entries": [
            entry("hero", "sprite", "a knight with a sword"),
            entry("slime", "sprite", "a green slime"),
            entry("grass", "texture", "short grass"),
        ]
    })
    .to_string()
}

fn step_output(run: &JobRunWithSteps, ordering: usize) -> &str {
    run.steps[ordering].output.as_deref().unwrap_or_default()
}

#[tokio::test]
async fn a_run_from_a_written_spec_makes_the_assets_reports_and_hands_off_to_coding() {
    let images = Arc::new(Images::default());
    let h = harness(vec![], Some(images.clone())).await;
    let ws = h.workspace("ws");
    std::fs::create_dir_all(ws.join("assets")).unwrap();
    std::fs::write(ws.join(SPEC_PATH), spec_json()).unwrap();
    let cfg = config(json!({ "coding_run": { "plan_dir": "plan/" } }));
    let job_id = make_job(&h.db, "asset_generation", Some(&ws), Some(cfg), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert!(run.result_json.is_none(), "the assets are the files");
    let titles: Vec<&str> = run
        .steps
        .iter()
        .map(|s| s.prompt_rendered.as_str())
        .collect();
    assert_eq!(
        titles,
        ["Spec", "Style anchor", "Generate", "Report", "Handoff"]
    );
    assert!(run.steps.iter().all(|s| s.status == "succeeded"));
    assert_eq!(
        step_output(&run, 0),
        "assets/haruspex-assets.json — 3 asset(s): 2 sprite, 1 texture"
    );
    assert!(
        step_output(&run, 1).starts_with("Generated a style anchor in 1 attempt(s) → "),
        "{}",
        step_output(&run, 1)
    );
    assert!(step_output(&run, 1).ends_with("Accepted automatically — nobody saw it."));
    assert!(ws.join("assets/anchor.png").is_file());
    // The backend cannot tile, and the stage says so.
    assert_eq!(
        step_output(&run, 2),
        "3 generated, 0 already present, 0 failed of 3.\nDegraded: not seamless (1)."
    );
    // The anchor and one drawing per asset: nothing is drawn twice.
    assert_eq!(images.drawn.load(Ordering::SeqCst), 4);
    for id in ["hero", "slime", "grass"] {
        assert!(
            ws.join(format!("assets/{id}.png")).is_file(),
            "{id} is on disk"
        );
    }
    let report = std::fs::read_to_string(ws.join(REPORT_PATH)).unwrap();
    assert!(report.contains("Fake XL"), "{report}");
    assert!(report.contains("Test licence"), "{report}");
    assert_eq!(
        step_output(&run, 3),
        format!(
            "Every asset passed.\nReport: {REPORT_PATH}, contact sheet: assets/contact-sheet.png"
        )
    );
    assert!(ws.join("assets/contact-sheet.png").is_file());

    // The coding run is made and started, told where the spec is.
    let coding =
        h.db.list_jobs()
            .unwrap()
            .into_iter()
            .find(|j| j.job_type == "autonomous_coding")
            .expect("a coding job");
    let coding_cfg: Value = serde_json::from_str(
        h.db.get_job(coding.id)
            .unwrap()
            .type_config
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(coding_cfg["plan_dir"], "plan/");
    assert_eq!(coding_cfg["asset_spec_path"], SPEC_PATH);
    assert!(coding_cfg["missing_assets"].is_array());
    let coding_runs = h.db.list_job_runs(coding.id).unwrap();
    assert!(
        step_output(&run, 4).starts_with(&format!(
            "Started coding job {} (run {}) against {SPEC_PATH}.",
            coding.id, coding_runs[0].id
        )),
        "{}",
        step_output(&run, 4)
    );
    h.runner.cancel_run(coding_runs[0].id);
    wait_for_run(&h.db, coding_runs[0].id).await;
}

#[tokio::test]
async fn a_chained_run_starts_the_next_job_and_tells_its_coding_run_what_is_missing() {
    let images = Arc::new(Images {
        refuse: Some("slime"),
        ..Images::default()
    });
    let h = harness(vec![], Some(images)).await;
    let ws = h.workspace("ws");
    std::fs::create_dir_all(ws.join("assets")).unwrap();
    std::fs::write(ws.join(SPEC_PATH), spec_json()).unwrap();
    let next_id = make_job(
        &h.db,
        "model_generation",
        Some(&ws),
        Some(json!({ "coding_run": { "plan_dir": "plan/" } })),
        &[],
    );
    let cfg = config(json!({
        "coding_run": { "plan_dir": "plan/" },
        "chain_next_job_id": next_id,
    }));
    let job_id = make_job(&h.db, "asset_generation", Some(&ws), Some(cfg), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    // The refused sprite failed; the texture missed its checks and was kept.
    assert!(
        step_output(&run, 2).starts_with("1 generated, 0 already present, 1 failed of 3."),
        "{}",
        step_output(&run, 2)
    );
    assert!(!ws.join("assets/slime.png").exists());
    assert!(
        step_output(&run, 3).starts_with(&format!(
            "1 asset(s) could not be produced — see {REPORT_PATH}.\n1 kept despite failing"
        )),
        "{}",
        step_output(&run, 3)
    );
    let next_runs = h.db.list_job_runs(next_id).unwrap();
    assert_eq!(
        step_output(&run, 4),
        format!("Started job {next_id} (run {}).", next_runs[0].id)
    );
    let next_cfg: Value = serde_json::from_str(
        h.db.get_job(next_id)
            .unwrap()
            .type_config
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        next_cfg["coding_run"],
        json!({ "plan_dir": "plan/", "missing_assets": ["slime"] })
    );
    assert!(
        !h.db
            .list_jobs()
            .unwrap()
            .iter()
            .any(|j| j.job_type == "autonomous_coding"),
        "the next job starts the coding run"
    );
    wait_for_run(&h.db, next_runs[0].id).await;
}

#[tokio::test]
async fn a_run_with_no_spec_writes_one_from_the_description() {
    let submitted = json!({
        "style": { "prompt": "soft watercolour" },
        "entries": [
            { "title": "Gold coin", "kind": "sprite", "prompt": "a gold coin" },
            { "title": "Red gem", "kind": "sprite", "prompt": "a red gem" }
        ]
    });
    let script = vec![Reply::ToolCall("submit_asset_spec", submitted.to_string())];
    let h = harness(script, Some(Arc::new(Images::default()))).await;
    let ws = h.workspace("ws");
    let cfg = config(json!({ "description": "A tiny treasure game", "target_size": 32 }));
    let job_id = make_job(&h.db, "asset_generation", Some(&ws), Some(cfg), &[]);

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    assert_eq!(
        step_output(&run, 0),
        format!("Wrote {SPEC_PATH} — 2 asset(s): 2 sprite\n\nStyle: soft watercolour")
    );
    let written: Value =
        serde_json::from_str(&std::fs::read_to_string(ws.join(SPEC_PATH)).unwrap()).unwrap();
    let ids: Vec<&str> = written["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["gold_coin", "red_gem"]);
    // The upscale follows the model: 1024 / 32.
    assert_eq!(written["normalize"]["target_size"], 32);
    assert_eq!(written["normalize"]["upscale"], 32);
    // The derivation could read the project, and nothing else.
    let mut tools = h.llm.tool_names(0);
    tools.sort();
    assert_eq!(
        tools,
        [
            "code_glob",
            "code_grep",
            "fs_list_dir",
            "fs_read_text",
            "recall_result",
            "submit_asset_spec"
        ]
    );
    assert!(h
        .llm
        .system_prompt(0)
        .contains("You are listing the images a project needs"));
    assert!(ws.join(REPORT_PATH).is_file());
    assert_eq!(
        step_output(&run, 4),
        "Nothing chained — this run carried no coding configuration."
    );
}

#[tokio::test]
async fn a_run_with_no_spec_and_no_description_fails_honestly() {
    let h = harness(vec![], Some(Arc::new(Images::default()))).await;
    let ws = h.workspace("ws");
    let job_id = make_job(
        &h.db,
        "asset_generation",
        Some(&ws),
        Some(config(json!({}))),
        &[],
    );

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert!(
        run.error.as_deref().unwrap().starts_with(&format!(
            "No spec at {SPEC_PATH} and nothing to write one from"
        )),
        "{:?}",
        run.error
    );
    assert_eq!(run.steps[0].status, "failed");
    assert_eq!(h.llm.request_count(), 0);
}

#[tokio::test]
async fn a_run_with_no_image_backend_fails_before_it_starts() {
    let h = harness(vec![], None).await;
    let ws = h.workspace("ws");
    std::fs::create_dir_all(ws.join("assets")).unwrap();
    std::fs::write(ws.join(SPEC_PATH), spec_json()).unwrap();
    let job_id = make_job(
        &h.db,
        "asset_generation",
        Some(&ws),
        Some(config(json!({}))),
        &[],
    );

    let run = run_job(&h, job_id).await;

    assert_eq!(run.status, "failed");
    assert_eq!(
        run.error.as_deref(),
        Some("No image backend configured — Settings → Image generation.")
    );
    assert!(!ws.join(REPORT_PATH).exists());
}

/// A person at the window who approves whatever they are shown.
#[derive(Default)]
struct Approver {
    asked: Mutex<Vec<UserQuestionRequest>>,
}

#[async_trait]
impl InteractionDelegate for Approver {
    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        _: CancellationToken,
    ) -> Result<String, String> {
        self.asked.lock().unwrap().push(req);
        Ok("Approve".into())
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
async fn an_attended_run_shows_the_anchor_in_the_question_that_approves_it() {
    let images = Arc::new(Images::default());
    let h = harness(vec![], Some(images.clone())).await;
    let ws = h.workspace("ws");
    std::fs::create_dir_all(ws.join("assets")).unwrap();
    std::fs::write(ws.join(SPEC_PATH), spec_json()).unwrap();
    let cfg = config(json!({ "run_mode": "attended", "anchor_attempts": 2 }));
    let job_id = make_job(&h.db, "asset_generation", Some(&ws), Some(cfg), &[]);
    let user = Arc::new(Approver::default());

    let run_id = h
        .runner
        .run_now_with_delegate(job_id, "manual", user.clone())
        .unwrap();
    let run = wait_for_run(&h.db, run_id).await;

    assert_eq!(run.status, "succeeded", "{:?}", run.error);
    let asked = user.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 1);
    // The sheet the person approves is in the question, from the cache.
    let anchor_edge = 256;
    assert_eq!(
        asked[0].image,
        Some(QuestionImage {
            hash: "kept-0".into(),
            mime: "image/png".into(),
            width: anchor_edge,
            height: anchor_edge,
        })
    );
    assert_eq!(asked[0].options, ["Approve", "Regenerate", "Stop"]);
    assert_eq!(
        asked[0].option_details,
        [
            QuestionOptionDetail {
                label: "Approve".into(),
                description: Some("Use this style.".into()),
                recommended: true,
            },
            QuestionOptionDetail {
                label: "Regenerate".into(),
                description: Some("Try a different anchor.".into()),
                recommended: false,
            },
            QuestionOptionDetail {
                label: "Stop".into(),
                description: Some("End the run so I can edit the spec first.".into()),
                recommended: false,
            },
        ]
    );
    assert!(
        step_output(&run, 1).ends_with("\nApproved."),
        "{}",
        step_output(&run, 1)
    );
}
