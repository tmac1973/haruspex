//! The Keyframes stage in a run: `make_keyframes` with the image host and
//! the episode's files behind it, the progress file kept up to date, and,
//! in Attended runs, a stop to look at the stills before any video is made.
//! A still is minutes; a section of video is hours.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/keyframesStage.ts`.

use async_trait::async_trait;

use super::files::{read_progress, write_progress};
use super::io::{RunIo, StillAt};
use super::keyframes::{
    make_keyframes, stills_summary, KeyframeDeps, KeyframeRedo, KeyframeRun, Still, StillHow,
};
use super::plan::ClipPlan;
use super::progress::{merge_progress, still_keys, SequenceProgress};
use super::spec::{Section, SequenceSpec};
use super::stage_ask::{media_url, Question, QuestionOption, StageAsk, UserAnswer};
use super::stage_error::StageError;
use super::stages::KEYFRAMES;
use super::step_marks::StepMarks;
use crate::image_ops::ops::{image_contact_sheet, image_fit_cover};
use crate::job_images::{ImageError, ImageErrorKind, ImageRequest, ImageResult};
use crate::jobs::specs::assets::js_trim;
use crate::tools::delegates::QuestionImage;

/// How many sections the checkpoint lets the user remake before it stops
/// offering (`MAX_REDOS`).
const MAX_REDOS: usize = 5;

/// The edge of one still on the checkpoint's sheet.
const SHEET_CELL: u32 = 256;

const APPROVE: &str = "Approve";
const REDO_ONE: &str = "Redo one";
const STOP: &str = "Stop";

/// What the stage works on (`run` in `keyframesStage`).
#[derive(Clone, Debug, PartialEq)]
pub struct KeyframesStageRun {
    pub spec: SequenceSpec,
    pub plan: ClipPlan,
    /// Generated sections open on stills (portraits are drawn either way).
    pub draws: bool,
    pub attended: bool,
}

/// [`KeyframeDeps`] over the run's hosts and files (`depsFor`).
struct Deps<'a> {
    io: &'a RunIo,
    draws: bool,
    keyframes: bool,
    can_edit: bool,
}

#[async_trait]
impl KeyframeDeps for Deps<'_> {
    fn draws(&self) -> bool {
        self.draws
    }

    fn keyframes(&self) -> bool {
        self.draws && self.keyframes
    }

    fn can_edit(&self) -> bool {
        self.can_edit
    }

    async fn generate(&self, req: &ImageRequest) -> Result<ImageResult, ImageError> {
        let Some(images) = &self.io.images else {
            return Err(ImageError::new(
                ImageErrorKind::Unconfigured,
                "Image generation is not set up.",
            ));
        };
        images.generate(req, &self.io.cancel).await
    }

    async fn fit(&self, bytes: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
        let bytes = bytes.to_vec();
        tokio::task::spawn_blocking(move || image_fit_cover(bytes, width, height))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn write(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
        self.io.files.write_bytes(rel, bytes).await
    }

    async fn read(&self, rel: &str) -> Option<Vec<u8>> {
        self.io.files.read_bytes(rel).await
    }

    async fn exists(&self, rel: &str) -> bool {
        self.io.files.exists(rel).await
    }

    async fn first_frame(&self, clip: &str, at_secs: f64, out: &str) -> Result<(), String> {
        self.io.still(clip, out, StillAt::Secs(at_secs)).await
    }
}

/// How a still is named beside its picture.
fn label_of(s: &Still) -> String {
    match s.n {
        Some(n) => format!("{}, clip {n}", s.section),
        None => s.section.clone(),
    }
}

/// The stills a person looks at: a reused one is the keyframe again.
fn shown(stills: &[Still]) -> Vec<&Still> {
    stills
        .iter()
        .filter(|s| s.how != StillHow::Reused)
        .collect()
}

/// Each still as markdown the run view shows, kept in the image cache at
/// the video's size (`pictures`, `picturesMarkdown`). One that can't be read
/// or kept is left out.
async fn pictures_markdown(io: &RunIo, stills: &[&Still], plan: &ClipPlan) -> String {
    let Some(images) = &io.images else {
        return String::new();
    };
    let mut out = Vec::new();
    for s in stills {
        let Some(bytes) = io.files.read_bytes(&s.file).await else {
            continue;
        };
        let Some(hash) = images.store_image(&bytes, plan.width, plan.height).await else {
            continue;
        };
        if let Some(url) = media_url("haruspex-img", &hash) {
            out.push(format!("![{}]({url})", label_of(s)));
        }
    }
    out.join("\n\n")
}

/// The stills on one sheet for the question, and their names in order. A
/// question shows one picture; a long sequence has dozens of stills, which
/// as full-width pictures in the body would bury the options.
async fn sheet_of(io: &RunIo, stills: &[&Still]) -> (Option<QuestionImage>, Vec<String>) {
    let mut pngs = Vec::new();
    let mut names = Vec::new();
    for s in stills {
        let Some(bytes) = io.files.read_bytes(&s.file).await else {
            continue;
        };
        // Only pictures that decode go on the sheet.
        if image::load_from_memory(&bytes).is_err() {
            continue;
        }
        pngs.push(bytes);
        names.push(label_of(s));
    }
    let Some(images) = &io.images else {
        return (None, names);
    };
    if pngs.is_empty() {
        return (None, names);
    }
    let sheet = tokio::task::spawn_blocking(move || image_contact_sheet(pngs, SHEET_CELL)).await;
    let Ok(Ok(png)) = sheet else {
        return (None, names);
    };
    let Ok(size) = image::load_from_memory(&png).map(|i| (i.width(), i.height())) else {
        return (None, names);
    };
    let image = images
        .store_image(&png, size.0, size.1)
        .await
        .map(|hash| QuestionImage {
            hash,
            mime: "image/png".into(),
            width: size.0,
            height: size.1,
        });
    (image, names)
}

/// Make the stills, record them, and write the progress file, also after a
/// failure or a cancel: each still made is recorded as it is made, and the
/// next run keeps those (`make`).
async fn make(
    run: &mut KeyframeRun,
    progress: &mut SequenceProgress,
    deps: &Deps<'_>,
    redo: Option<KeyframeRedo>,
) -> Result<Vec<Still>, StageError> {
    run.redo = redo;
    let made = make_keyframes(run, deps, &deps.io.cancel).await;
    progress.keyframes = run.done.clone();
    let written = write_progress(&deps.io.files, progress).await;
    let stills = made.map_err(|e| deps.io.failed(e))?;
    written.map_err(|e| deps.io.failed(e))?;
    Ok(stills)
}

/// Make the run's stills (`keyframesStage`); returns them for the Generate
/// stage.
pub async fn keyframes_stage(
    marks: &dyn StepMarks,
    asks: &dyn StageAsk,
    io: &RunIo,
    run: &KeyframesStageRun,
) -> Result<Vec<Still>, StageError> {
    marks.start(KEYFRAMES);
    marks.abort_if_cancelled()?;
    let mut progress = merge_progress(read_progress(&io.files).await, &run.spec, &run.plan);
    let backend = io
        .images
        .as_ref()
        .is_some_and(|h| h.drawing_model().is_some());
    let can_edit = match &io.images {
        Some(h) if backend => h.can_edit().await,
        _ => false,
    };
    let deps = Deps {
        io,
        draws: backend,
        keyframes: run.draws,
        can_edit,
    };
    let mut kf = KeyframeRun {
        spec: run.spec.clone(),
        plan: run.plan.clone(),
        keys: still_keys(&run.spec, &run.plan),
        done: progress.keyframes.clone(),
        redo: None,
    };
    let mut stills = make(&mut kf, &mut progress, &deps, None).await?;
    if run.attended && shown(&stills).iter().any(|s| s.how != StillHow::User) {
        stills = checkpoint(asks, &mut kf, &mut progress, &deps, stills).await?;
    }
    let pics = pictures_markdown(io, &shown(&stills), &run.plan).await;
    let output: Vec<String> = [stills_summary(&stills), pics]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    marks.succeed(KEYFRAMES, &output.join("\n\n"));
    Ok(stills)
}

/// Attended: show the stills and go on, remake one section's, or stop
/// (`checkpoint`).
async fn checkpoint(
    asks: &dyn StageAsk,
    kf: &mut KeyframeRun,
    progress: &mut SequenceProgress,
    deps: &Deps<'_>,
    first: Vec<Still>,
) -> Result<Vec<Still>, StageError> {
    let mut stills = first;
    let remakeable: Vec<String> = kf
        .spec
        .sections
        .iter()
        .filter_map(|s| match s {
            Section::Generated(g) if g.start_image.is_none() => Some(g.id.clone()),
            _ => None,
        })
        .collect();
    let mut round = 0;
    loop {
        let more = round < MAX_REDOS && !remakeable.is_empty();
        round += 1;
        let (image, names) = sheet_of(deps.io, &shown(&stills)).await;
        let mut options =
            vec![QuestionOption::new(APPROVE, "Make the video from them.").recommended()];
        if more {
            options.push(QuestionOption::new(
                REDO_ONE,
                "Pick a section next, and say what to change.",
            ));
        }
        options.push(QuestionOption::new(STOP, "End the run."));
        let answer = asks
            .ask(Question {
                question: "Every clip starts from these stills. Approve them?".into(),
                body: Some(names.join(" · ")).filter(|b| !b.is_empty()),
                options,
                image,
            })
            .await?;
        let choice = answer.label().unwrap_or(REDO_ONE);
        if choice == APPROVE {
            return Ok(stills);
        }
        if choice != REDO_ONE || !more {
            return Err(StageError::Cancelled);
        }
        let first_note = match &answer {
            UserAnswer::FreeText(text) => text.clone(),
            UserAnswer::Selected { note, .. } => note.clone().unwrap_or_default(),
        };
        let which = asks
            .ask(Question {
                question: "Which section’s still should be made again?".into(),
                body: Some("Add what to change in the box, if anything.".into()),
                options: remakeable
                    .iter()
                    .map(|id| QuestionOption::new(id, ""))
                    .collect(),
                image: None,
            })
            .await?;
        let (section, second_note) = match &which {
            UserAnswer::Selected { label, note } => {
                (Some(label.clone()), note.clone().unwrap_or_default())
            }
            UserAnswer::FreeText(text) => (
                remakeable
                    .iter()
                    .find(|id| text.contains(id.as_str()))
                    .cloned(),
                text.clone(),
            ),
        };
        let Some(section) = section else {
            continue;
        };
        let note = [first_note, second_note]
            .iter()
            .map(|n| js_trim(n))
            .filter(|n| !n.is_empty() && *n != section)
            .collect::<Vec<_>>()
            .join(" ");
        stills = make(kf, progress, deps, Some(KeyframeRedo { section, note })).await?;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::io::fake::{run_io, FakeMedia, NoVideo};
    use super::super::plan::plan_clips;
    use super::super::stage_ask::fake::{noted, selected, typed, FakeAsk, FakePictures};
    use super::super::step_marks::fake::FakeSteps;
    use super::super::test_specs::{fox_spec, ltx_model, presenter_spec};
    use super::*;
    use crate::job_images::ImageCapabilities;
    use crate::jobs::pipelines::asset_generation::deps::fake_images::{png, FakeImages};

    struct Harness {
        dir: tempfile::TempDir,
        io: RunIo,
        images: Arc<FakePictures>,
        steps: FakeSteps,
        stage: FakeAsk,
    }

    fn harness(can_edit: bool, answers: Vec<UserAnswer>) -> Harness {
        harness_with(
            FakeImages::new(ImageCapabilities {
                edit: can_edit,
                max_edit_images: u32::from(can_edit),
                ..ImageCapabilities::default()
            }),
            answers,
        )
    }

    fn harness_with(images: FakeImages, answers: Vec<UserAnswer>) -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let images = Arc::new(FakePictures::new(images));
        let mut io = run_io(Arc::new(FakeMedia::default()), Arc::new(NoVideo));
        io.files = super::super::files::RunFiles::new(Some(dir.path()), "ep1");
        io.images = Some(images.clone());
        Harness {
            dir,
            io,
            images,
            steps: FakeSteps::default(),
            stage: FakeAsk::answering(answers),
        }
    }

    impl Harness {
        /// The same folder and image host, with new answers.
        fn again(&mut self, answers: Vec<UserAnswer>) {
            self.stage = FakeAsk::answering(answers);
            self.steps = FakeSteps::default();
        }

        async fn run(&self, spec: SequenceSpec, attended: bool) -> Result<Vec<Still>, StageError> {
            let plan = plan_clips(&spec, &ltx_model(), true, None);
            let run = KeyframesStageRun {
                spec,
                plan,
                draws: true,
                attended,
            };
            keyframes_stage(&self.steps, &self.stage, &self.io, &run).await
        }

        fn has(&self, rel: &str) -> bool {
            self.dir.path().join("ep1").join(rel).exists()
        }

        fn output(&self) -> String {
            self.steps.step(KEYFRAMES).output
        }

        fn prompts(&self) -> Vec<String> {
            self.images
                .inner
                .requests()
                .iter()
                .map(|r| r.prompt.clone())
                .collect()
        }

        async fn progress(&self) -> SequenceProgress {
            read_progress(&self.io.files).await.unwrap()
        }
    }

    fn how(stills: &[Still]) -> Vec<(String, StillHow)> {
        stills.iter().map(|s| (s.id.clone(), s.how)).collect()
    }

    #[tokio::test]
    async fn draws_the_first_keyframe_edits_the_rest_and_records_them() {
        let h = harness(true, vec![]);
        let stills = h.run(fox_spec(), false).await.unwrap();
        let e = StillHow::Edited;
        assert_eq!(
            how(&stills),
            [
                ("snow".into(), StillHow::Drawn),
                ("forest".into(), e),
                ("snow-r6".into(), e),
                ("snow-r12".into(), e),
                ("forest-r6".into(), e),
                ("forest-r12".into(), e),
            ]
        );
        let requests = h.images.inner.requests();
        assert!(requests[0].edit.is_empty());
        assert!(requests[1]
            .prompt
            .starts_with("The same subject as in the picture, now: a fox"));
        assert!(h.has("keyframes/snow.png") && h.has("keyframes/forest-r12.png"));
        let p = h.progress().await;
        assert_eq!(
            p.keyframes["forest"].file.as_deref(),
            Some("keyframes/forest.png")
        );
        let step = h.steps.step(KEYFRAMES);
        let out = step.output;
        assert_eq!(step.status, "succeeded");
        assert!(out.contains("- snow: keyframes/snow.png (drawn)"));
        assert!(out.contains(
            "- forest, re-anchor at clip 6: keyframes/forest-r6.png (an edit of its keyframe)"
        ));
        let url = media_url("haruspex-img", &"f".repeat(64)).unwrap();
        assert!(out.contains(&format!("![snow, clip 6]({url})")));
        assert!(h.stage.asked().is_empty());
    }

    #[tokio::test]
    async fn keeps_what_the_last_run_made_and_redraws_one_whose_file_is_gone() {
        let mut h = harness(true, vec![]);
        h.run(fox_spec(), false).await.unwrap();
        assert_eq!(h.images.inner.requests().len(), 6);
        h.again(vec![]);
        h.run(fox_spec(), false).await.unwrap();
        assert_eq!(h.images.inner.requests().len(), 6);
        assert!(h
            .output()
            .contains("- snow: keyframes/snow.png (kept from the last run)"));

        std::fs::remove_file(h.dir.path().join("ep1/keyframes/forest-r6.png")).unwrap();
        h.again(vec![]);
        let stills = h.run(fox_spec(), false).await.unwrap();
        assert_eq!(h.images.inner.requests().len(), 7);
        let redrawn = stills.iter().find(|s| s.id == "forest-r6").unwrap();
        assert_eq!(redrawn.how, StillHow::Edited);
        assert!(h.has("keyframes/forest-r6.png"));
    }

    #[tokio::test]
    async fn makes_no_stills_without_an_image_host_and_asks_nothing() {
        let mut h = harness(true, vec![]);
        h.io.images = None;
        let stills = h.run(fox_spec(), true).await.unwrap();
        assert!(stills.is_empty());
        assert!(h.images.inner.requests().is_empty() && h.stage.asked().is_empty());
        assert_eq!(
            h.output(),
            "No keyframes: each generated section opens from its prompt alone."
        );
    }

    #[tokio::test]
    async fn makes_no_stills_when_sections_start_from_their_prompts() {
        let h = harness(true, vec![]);
        let spec = fox_spec();
        let run = KeyframesStageRun {
            plan: plan_clips(&spec, &ltx_model(), false, None),
            spec,
            draws: false,
            attended: false,
        };
        let stills = keyframes_stage(&h.steps, &h.stage, &h.io, &run)
            .await
            .unwrap();
        assert!(stills.is_empty() && h.images.inner.requests().is_empty());
        assert_eq!(h.steps.step(KEYFRAMES).status, "succeeded");
    }

    #[tokio::test]
    async fn draws_each_section_afresh_and_reuses_it_when_nothing_can_edit() {
        let h = harness(false, vec![]);
        let stills = h.run(fox_spec(), false).await.unwrap();
        let requests = h.images.inner.requests();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|r| r.edit.is_empty()));
        let reused: Vec<&str> = stills
            .iter()
            .filter(|s| s.how == StillHow::Reused)
            .map(|s| s.file.as_str())
            .collect();
        assert_eq!(
            reused,
            [
                "keyframes/snow.png",
                "keyframes/snow.png",
                "keyframes/forest.png",
                "keyframes/forest.png"
            ]
        );
        let output = h.output();
        assert!(output.contains("(the section keyframe again)"));
        // A reused still is the keyframe again: it is shown once, not per clip.
        assert_eq!(output.matches("![").count(), 2);
    }

    #[tokio::test]
    async fn uses_the_user_s_pictures_as_they_are_and_does_not_ask_about_them() {
        let h = harness(true, vec![]);
        h.io.files.write_bytes("snow.png", &[3]).await.unwrap();
        let mut spec = fox_spec();
        for s in &mut spec.sections {
            if let Section::Generated(g) = s {
                g.start_image = Some(format!("{}.png", g.id));
            }
        }
        let stills = h.run(spec, true).await.unwrap();
        assert!(h.images.inner.requests().is_empty() && h.stage.asked().is_empty());
        assert_eq!(
            stills[..2],
            [
                Still {
                    id: "snow".into(),
                    section: "snow".into(),
                    file: "snow.png".into(),
                    how: StillHow::User,
                    n: None
                },
                Still {
                    id: "forest".into(),
                    section: "forest".into(),
                    file: "forest.png".into(),
                    how: StillHow::User,
                    n: None
                }
            ]
        );
        let output = h.output();
        assert!(output.contains("- forest: forest.png (your picture)"));
        // forest.png is not in the folder: it is listed, with no picture to show.
        assert!(output.contains("![snow]("));
        assert!(!output.contains("![forest]("));
    }

    #[tokio::test]
    async fn stops_at_the_stills_when_attended_and_goes_on_with_them_on_approve() {
        let h = harness(true, vec![selected(APPROVE)]);
        let stills = h.run(fox_spec(), true).await.unwrap();
        assert_eq!(stills.len(), 6);
        let asked = h.stage.asked();
        assert_eq!(asked.len(), 1);
        let q = &asked[0];
        assert_eq!(
            q.question,
            "Every clip starts from these stills. Approve them?"
        );
        assert_eq!(
            q.body.as_deref(),
            Some("snow · forest · snow, clip 6 · snow, clip 12 · forest, clip 6 · forest, clip 12")
        );
        let labels: Vec<&str> = q.options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, [APPROVE, REDO_ONE, STOP]);
        assert!(q.options[0].recommended);
        assert_eq!(h.steps.step(KEYFRAMES).status, "succeeded");
    }

    #[tokio::test]
    async fn ends_the_run_on_stop_with_the_stills_it_made_recorded() {
        let h = harness(true, vec![selected(STOP)]);
        assert_eq!(h.run(fox_spec(), true).await, Err(StageError::Cancelled));
        assert_eq!(h.steps.step(KEYFRAMES).status, "running");
        assert!(h.progress().await.keyframes.contains_key("snow"));
    }

    #[tokio::test]
    async fn remakes_the_section_picked_with_the_note_then_asks_again() {
        let h = harness(
            true,
            vec![
                selected(REDO_ONE),
                noted("forest", "at dusk"),
                selected(APPROVE),
            ],
        );
        h.run(fox_spec(), true).await.unwrap();
        let asked = h.stage.asked();
        assert_eq!(
            asked[1].question,
            "Which section’s still should be made again?"
        );
        let labels: Vec<&str> = asked[1].options.iter().map(|o| o.label.as_str()).collect();
        assert_eq!(labels, ["snow", "forest"]);
        let redone = &h.prompts()[6..];
        // forest and its two re-anchors; snow and its re-anchors are kept.
        assert_eq!(redone.len(), 3);
        assert!(redone[0].contains("a fox in a sunny summer forest. at dusk"));
        assert_eq!(asked.len(), 3);
        assert!(h
            .output()
            .contains("- snow: keyframes/snow.png (kept from the last run)"));
    }

    #[tokio::test]
    async fn takes_the_note_from_free_text_and_the_section_from_text_that_names_it() {
        let h = harness(
            true,
            vec![
                typed("warmer light"),
                typed("the snow one, at night"),
                selected(APPROVE),
            ],
        );
        h.run(fox_spec(), true).await.unwrap();
        let redone = &h.prompts()[6..];
        assert_eq!(redone.len(), 3);
        assert_eq!(
            redone[0],
            "a fox walking through deep snow. warmer light the snow one, at night. a red fox, natural light, documentary look"
        );
    }

    #[tokio::test]
    async fn asks_again_remaking_nothing_when_the_answer_names_no_section() {
        let h = harness(
            true,
            vec![
                selected(REDO_ONE),
                typed("the middle one"),
                selected(APPROVE),
            ],
        );
        h.run(fox_spec(), true).await.unwrap();
        assert_eq!(h.images.inner.requests().len(), 6);
        let questions: Vec<String> = h.stage.asked().into_iter().map(|q| q.question).collect();
        assert_eq!(
            questions,
            [
                "Every clip starts from these stills. Approve them?",
                "Which section’s still should be made again?",
                "Every clip starts from these stills. Approve them?"
            ]
        );
    }

    #[tokio::test]
    async fn stops_offering_a_redo_after_five_and_ends_the_run_on_one_asked_anyway() {
        let mut answers = Vec::new();
        for _ in 0..5 {
            answers.push(selected(REDO_ONE));
            answers.push(selected("snow"));
        }
        answers.push(typed("once more"));
        let h = harness(true, answers);
        assert_eq!(h.run(fox_spec(), true).await, Err(StageError::Cancelled));
        let approvals: Vec<Question> = h
            .stage
            .asked()
            .into_iter()
            .filter(|q| q.question.starts_with("Every clip"))
            .collect();
        assert_eq!(approvals.len(), 6);
        assert!(approvals[4].options.iter().any(|o| o.label == REDO_ONE));
        let last: Vec<&str> = approvals[5]
            .options
            .iter()
            .map(|o| o.label.as_str())
            .collect();
        assert_eq!(last, [APPROVE, STOP]);
    }

    #[tokio::test]
    async fn offers_no_redo_when_only_a_drawn_portrait_is_new() {
        let h = harness(true, vec![selected(APPROVE)]);
        let mut spec = presenter_spec();
        for s in &mut spec.sections {
            if let Section::Generated(g) = s {
                g.start_image = Some(format!("{}.png", g.id));
            }
        }
        let stills = h.run(spec, true).await.unwrap();
        let host = stills.iter().find(|s| s.id == "host").unwrap();
        assert_eq!(host.how, StillHow::Drawn);
        assert!(h.prompts()[0].starts_with("Portrait of a presenter in a winter coat"));
        let labels: Vec<String> = h.stage.asked()[0]
            .options
            .iter()
            .map(|o| o.label.clone())
            .collect();
        assert_eq!(labels, [APPROVE, STOP]);
    }

    #[tokio::test]
    async fn stops_before_any_picture_when_the_run_is_already_cancelled() {
        let h = harness(true, vec![]);
        h.steps.stop();
        assert_eq!(h.run(fox_spec(), false).await, Err(StageError::Cancelled));
        assert!(h.images.inner.requests().is_empty());
        assert_eq!(h.steps.step(KEYFRAMES).status, "running");
    }

    #[tokio::test]
    async fn keeps_the_stills_made_before_a_failure_for_the_next_run() {
        let caps = ImageCapabilities {
            edit: true,
            max_edit_images: 1,
            ..ImageCapabilities::default()
        };
        let failing = FakeImages::new(caps.clone()).replying(|n, _| {
            if n == 3 {
                Err(ImageError::new(ImageErrorKind::Rejected, "out of memory"))
            } else {
                Ok(ImageResult {
                    bytes: png(4, 4, |_, _| [9, 9, 9, 255]),
                    ..ImageResult::default()
                })
            }
        });
        let mut h = harness_with(failing, vec![]);
        assert_eq!(
            h.run(fox_spec(), false).await,
            Err(StageError::Failed("out of memory".into()))
        );
        h.images = Arc::new(FakePictures::new(FakeImages::new(caps)));
        h.io.images = Some(h.images.clone());
        h.again(vec![]);
        let stills = h.run(fox_spec(), false).await.unwrap();
        let kept = |id: &str| stills.iter().find(|s| s.id == id).unwrap().how;
        assert_eq!(kept("snow"), StillHow::Kept);
        assert_eq!(kept("forest"), StillHow::Kept);
        assert_eq!(h.images.inner.requests().len(), 4);
    }

    #[tokio::test]
    async fn fails_naming_the_still_when_the_backend_gives_no_picture() {
        let empty = FakeImages::new(ImageCapabilities::default())
            .replying(|_, _| Ok(ImageResult::default()));
        let h = harness_with(empty, vec![]);
        assert_eq!(
            h.run(fox_spec(), false).await,
            Err(StageError::Failed(
                "The image backend gave no picture for snow.".into()
            ))
        );
    }
}
