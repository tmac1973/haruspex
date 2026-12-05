//! The Keyframes stage: the still each generated section opens on, the
//! re-anchor stills its clips end on, and the first frame of each existing
//! clip a transition ends on.
//!
//! One subject across sections: the first section's keyframe is drawn, and
//! each later one is an edit of it ("the same subject, in this place") when
//! the image backend can edit, so the summer fox is the snow fox. A backend
//! that can't edit draws each from the style and its prompt. A section with
//! the user's own start picture uses it as it is. With no image backend, or
//! a job whose sections start from the prompt, a section opens from its
//! prompt alone; speaking sections still get a drawn portrait when they can.
//!
//! Every still is cut and scaled to the video's size, since a video model's
//! start picture has to be. One already done, whose key still matches, is
//! kept: a rerun makes only what is missing or changed.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/keyframes.ts`. The stage
//! reaches outside itself through [`KeyframeDeps`].

use std::collections::BTreeMap;

use async_trait::async_trait;

use super::plan::{ClipPlan, EndRef, PlanItem};
use super::progress::{first_frame_id, reanchor_id, FileProgress, StepStatus};
use super::spec::{GeneratedSection, Section, SequenceSpec, SpeakingSection, KEYFRAMES_DIR};
use super::stage_error::StageError;
use crate::inference::CancellationToken;
use crate::job_images::{EditPicture, ImageError, ImageErrorKind, ImageRequest, ImageResult};

/// What the Keyframes stage reaches outside itself for (`KeyframeDeps`).
/// Paths are relative to the episode folder.
#[async_trait]
pub trait KeyframeDeps: Send + Sync {
    /// An image backend is set up: portraits can be drawn.
    fn draws(&self) -> bool;

    /// Generated sections open on a still (needs `draws`); else from their
    /// prompts.
    fn keyframes(&self) -> bool;

    /// It can edit a picture with a prompt.
    fn can_edit(&self) -> bool;

    async fn generate(&self, req: &ImageRequest) -> Result<ImageResult, ImageError>;

    /// The picture cut and scaled to exactly this size, as PNG.
    async fn fit(&self, bytes: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String>;

    async fn write(&self, rel: &str, bytes: &[u8]) -> Result<(), String>;

    /// The file's bytes; `None` when it can't be read.
    async fn read(&self, rel: &str) -> Option<Vec<u8>>;

    async fn exists(&self, rel: &str) -> bool;

    /// The frame of `clip` at `at_secs`, written to `out`.
    async fn first_frame(&self, clip: &str, at_secs: f64, out: &str) -> Result<(), String>;
}

/// How one still came to be (`StillHow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StillHow {
    Drawn,
    Edited,
    Kept,
    User,
    FirstFrame,
    Reused,
}

/// One still the run uses (`Still`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Still {
    /// The progress id: the section, `<section>-r<n>`, or `<section>-first`.
    pub id: String,
    pub section: String,
    /// Relative to the episode folder.
    pub file: String,
    pub how: StillHow,
    /// For a re-anchor, the clip number it ends.
    pub n: Option<u32>,
}

impl Still {
    fn new(id: &str, section: &str, file: &str, how: StillHow) -> Self {
        Self {
            id: id.to_string(),
            section: section.to_string(),
            file: file.to_string(),
            how,
            n: None,
        }
    }
}

/// A section to make again whatever is on disk, with a note for its prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyframeRedo {
    pub section: String,
    pub note: String,
}

/// What the Keyframes stage works on (`KeyframeRun`).
#[derive(Clone, Debug, PartialEq)]
pub struct KeyframeRun {
    pub spec: SequenceSpec,
    pub plan: ClipPlan,
    /// Each still's key, from `still_keys`.
    pub keys: BTreeMap<String, String>,
    /// What an earlier run left; updated as stills are made.
    pub done: BTreeMap<String, FileProgress>,
    pub redo: Option<KeyframeRedo>,
}

/// Where a still goes in the episode folder (`stillPath`).
pub fn still_path(id: &str) -> String {
    format!("{KEYFRAMES_DIR}/{id}.png")
}

const IMAGE_STEP: u32 = 16;

/// The video's size, rounded to what image models take (`drawSize`).
pub fn draw_size(plan: &ClipPlan) -> (u32, u32) {
    let r = |n: u32| {
        let steps = (f64::from(n) / f64::from(IMAGE_STEP) + 0.5).floor() as u32;
        (steps * IMAGE_STEP).max(IMAGE_STEP)
    };
    (r(plan.width), r(plan.height))
}

/// The subject first, so it stays in the image model's first 77 tokens; the
/// style after (`withStyle`).
fn with_style(text: &str, style: &str) -> String {
    if style.is_empty() {
        text.to_string()
    } else {
        format!("{text}. {style}")
    }
}

fn subject_of(s: &GeneratedSection, note: Option<&str>) -> String {
    let what = s.keyframe_prompt.as_deref().unwrap_or(&s.prompt);
    match note {
        Some(note) if !note.is_empty() => format!("{what}. {note}"),
        _ => what.to_string(),
    }
}

fn image_failure(e: ImageError) -> StageError {
    if e.kind == ImageErrorKind::Cancelled {
        StageError::Cancelled
    } else {
        StageError::Failed(e.message)
    }
}

/// A drawing of `prompt` at `size`, editing `edit` when there is one.
fn request(prompt: String, size: (u32, u32), edit: Vec<EditPicture>) -> ImageRequest {
    ImageRequest {
        prompt,
        width: size.0,
        height: size.1,
        seed: None,
        edit,
        ..ImageRequest::default()
    }
}

/// Whether still `id` is done under its key and on disk, and not asked for
/// again (`isDone`).
async fn is_done(run: &KeyframeRun, deps: &dyn KeyframeDeps, id: &str) -> bool {
    let Some(was) = run.done.get(id) else {
        return false;
    };
    if was.status != StepStatus::Done || Some(&was.key) != run.keys.get(id) {
        return false;
    }
    if let Some(redo) = &run.redo {
        if id == redo.section || id.starts_with(&format!("{}-r", redo.section)) {
            return false;
        }
    }
    deps.exists(&still_path(id)).await
}

/// Record still `id` as done (`record`).
fn record(run: &mut KeyframeRun, id: &str) {
    let entry = FileProgress {
        key: run.keys.get(id).cloned().unwrap_or_default(),
        status: StepStatus::Done,
        file: Some(still_path(id)),
    };
    run.done.insert(id.to_string(), entry);
}

/// Draw `req`, fit it to the video and write it as still `id` (`save`).
async fn draw(
    run: &mut KeyframeRun,
    deps: &dyn KeyframeDeps,
    id: &str,
    req: ImageRequest,
) -> Result<(), StageError> {
    let result = deps.generate(&req).await.map_err(image_failure)?;
    if result.bytes.is_empty() {
        return Err(StageError::Failed(format!(
            "The image backend gave no picture for {id}."
        )));
    }
    let fitted = deps
        .fit(&result.bytes, run.plan.width, run.plan.height)
        .await?;
    deps.write(&still_path(id), &fitted).await?;
    record(run, id);
    Ok(())
}

/// A speaking section's portrait (`portrait`): the user's picture as it is,
/// else one drawn of the person facing the camera. Drawn fresh, not edited
/// from the first keyframe, and without the spec's style, which names the
/// main subject: the speaker is someone else, and a fox in the style puts a
/// fox beside them.
async fn portrait(
    s: &SpeakingSection,
    size: (u32, u32),
    run: &mut KeyframeRun,
    deps: &dyn KeyframeDeps,
) -> Result<Option<Still>, StageError> {
    if let Some(file) = &s.portrait {
        return Ok(Some(Still::new(&s.id, &s.id, file, StillHow::User)));
    }
    if !deps.draws() {
        return Ok(None);
    }
    let file = still_path(&s.id);
    if is_done(run, deps, &s.id).await {
        return Ok(Some(Still::new(&s.id, &s.id, &file, StillHow::Kept)));
    }
    let who = s.portrait_prompt.as_deref().unwrap_or(&s.prompt);
    let prompt = format!("Portrait of {who}, facing the camera, head and shoulders");
    draw(run, deps, &s.id, request(prompt, size, Vec::new())).await?;
    Ok(Some(Still::new(&s.id, &s.id, &file, StillHow::Drawn)))
}

/// Make the stills the plan needs (`makeKeyframes`); what each is, in plan
/// order.
pub async fn make_keyframes(
    run: &mut KeyframeRun,
    deps: &dyn KeyframeDeps,
    cancel: &CancellationToken,
) -> Result<Vec<Still>, StageError> {
    let mut stills: Vec<Still> = Vec::new();
    let size = draw_size(&run.plan);
    let mut first: Option<EditPicture> = None;
    let sections = run.spec.sections.clone();
    let style = run.spec.style.clone();

    for section in &sections {
        if cancel.is_cancelled() {
            return Err(StageError::Cancelled);
        }
        let s = match section {
            Section::Speaking(sp) => {
                stills.extend(portrait(sp, size, run, deps).await?);
                continue;
            }
            Section::Generated(g) => g,
            Section::Existing(_) => continue,
        };
        if let Some(file) = &s.start_image {
            stills.push(Still::new(&s.id, &s.id, file, StillHow::User));
            continue;
        }
        if !deps.keyframes() {
            continue;
        }
        let note = run
            .redo
            .as_ref()
            .filter(|r| r.section == s.id)
            .map(|r| r.note.clone());
        let id = s.id.as_str();
        let file = still_path(id);
        if is_done(run, deps, id).await {
            stills.push(Still::new(id, id, &file, StillHow::Kept));
        } else if let Some(base) = first.as_ref().filter(|_| deps.can_edit()) {
            let prompt = with_style(
                &format!(
                    "The same subject as in the picture, now: {}",
                    subject_of(s, note.as_deref())
                ),
                &style,
            );
            draw(run, deps, id, request(prompt, size, vec![base.clone()])).await?;
            stills.push(Still::new(id, id, &file, StillHow::Edited));
        } else {
            let prompt = with_style(&subject_of(s, note.as_deref()), &style);
            draw(run, deps, id, request(prompt, size, Vec::new())).await?;
            stills.push(Still::new(id, id, &file, StillHow::Drawn));
        }
        if first.is_none() {
            if let Some(bytes) = deps.read(&file).await {
                first = Some(EditPicture {
                    name: format!("{id}.png"),
                    bytes,
                });
            }
        }
    }
    let more = reanchors(run, deps, &stills, size).await?;
    stills.extend(more);
    stills.extend(first_frames(run, deps).await?);
    Ok(stills)
}

/// Re-anchor stills (`reanchors`): an edit of the section's keyframe, or the
/// keyframe itself.
async fn reanchors(
    run: &mut KeyframeRun,
    deps: &dyn KeyframeDeps,
    keyframes: &[Still],
    size: (u32, u32),
) -> Result<Vec<Still>, StageError> {
    let mut out = Vec::new();
    let items: Vec<_> = run.plan.generated().cloned().collect();
    for item in items {
        let Some(EndRef::Reanchor { section, n }) = &item.end else {
            continue;
        };
        let Some(base) = keyframes.iter().find(|k| &k.section == section) else {
            continue;
        };
        let id = reanchor_id(section, *n);
        let still = |file: &str, how| Still {
            n: Some(*n),
            ..Still::new(&id, section, file, how)
        };
        if !deps.can_edit() || base.how == StillHow::User {
            // Nothing to vary it with: the clip ends where its section began.
            out.push(still(&base.file, StillHow::Reused));
            continue;
        }
        if is_done(run, deps, &id).await {
            out.push(still(&still_path(&id), StillHow::Kept));
            continue;
        }
        let Some(bytes) = deps.read(&base.file).await else {
            return Err(StageError::Failed(format!(
                "The keyframe {} is missing.",
                base.file
            )));
        };
        let prompt = with_style(
            &format!(
                "The same subject and place as in the picture, a moment later: {}",
                item.prompt
            ),
            "",
        );
        let edit = vec![EditPicture {
            name: format!("{section}.png"),
            bytes,
        }];
        draw(run, deps, &id, request(prompt, size, edit)).await?;
        out.push(still(&still_path(&id), StillHow::Edited));
    }
    Ok(out)
}

/// The first frames of existing clips that a transition ends on
/// (`firstFrames`).
async fn first_frames(
    run: &mut KeyframeRun,
    deps: &dyn KeyframeDeps,
) -> Result<Vec<Still>, StageError> {
    let mut out = Vec::new();
    let items: Vec<_> = run.plan.generated().cloned().collect();
    for item in items {
        let Some(EndRef::FirstFrameOf { id: target }) = &item.end else {
            continue;
        };
        let Some(PlanItem::Existing(clip)) = run.plan.items.iter().find(|i| i.id() == target)
        else {
            continue;
        };
        let clip = clip.clone();
        let id = first_frame_id(&clip.section);
        if !is_done(run, deps, &id).await {
            deps.first_frame(&clip.path, clip.in_secs.unwrap_or(0.0), &still_path(&id))
                .await?;
            record(run, &id);
        }
        out.push(Still::new(
            &id,
            &clip.section,
            &still_path(&id),
            StillHow::FirstFrame,
        ));
    }
    Ok(out)
}

/// How a still came to be, for the summary (`HOW`).
fn how_words(how: StillHow) -> &'static str {
    match how {
        StillHow::Drawn => "drawn",
        StillHow::Edited => "an edit of the first keyframe",
        StillHow::Kept => "kept from the last run",
        StillHow::User => "your picture",
        StillHow::FirstFrame => "the clip's first frame",
        StillHow::Reused => "the section keyframe again",
    }
}

/// One line per still, for the step output (`stillsSummary`).
pub fn stills_summary(stills: &[Still]) -> String {
    if stills.is_empty() {
        return "No keyframes: each generated section opens from its prompt alone.".to_string();
    }
    stills
        .iter()
        .map(|s| {
            let n = s.n.filter(|n| *n != 0);
            let what = match n {
                Some(n) => format!("{}, re-anchor at clip {n}", s.section),
                None => s.section.clone(),
            };
            let how = if s.how == StillHow::Edited && n.is_some() {
                "an edit of its keyframe"
            } else {
                how_words(s.how)
            };
            format!("- {what}: {} ({how})", s.file)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::plan::{plan_clips, StartRef};
    use super::super::progress::still_keys;
    use super::super::spec::{ExistingSection, Section};
    use super::super::test_specs::*;
    use super::*;
    use crate::sync_util::LockExt;

    /// What the fake saw.
    #[derive(Default)]
    struct Log {
        disk: BTreeMap<String, Vec<u8>>,
        requests: Vec<ImageRequest>,
        fitted: Vec<(u32, u32)>,
        first_frames: Vec<(String, f64, String)>,
    }

    /// An image backend and episode folder that record what they are asked.
    struct Fake {
        draws: bool,
        keyframes: bool,
        can_edit: bool,
        log: Mutex<Log>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                draws: true,
                keyframes: true,
                can_edit: true,
                log: Mutex::new(Log::default()),
            }
        }

        fn log(&self) -> std::sync::MutexGuard<'_, Log> {
            self.log.lock_or_recover()
        }
    }

    #[async_trait]
    impl KeyframeDeps for Fake {
        fn draws(&self) -> bool {
            self.draws
        }

        fn keyframes(&self) -> bool {
            self.keyframes
        }

        fn can_edit(&self) -> bool {
            self.can_edit
        }

        async fn generate(&self, req: &ImageRequest) -> Result<ImageResult, ImageError> {
            let mut log = self.log();
            log.requests.push(req.clone());
            Ok(ImageResult {
                bytes: vec![log.requests.len() as u8],
                width: 1,
                height: 1,
                ..ImageResult::default()
            })
        }

        async fn fit(&self, bytes: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
            self.log().fitted.push((width, height));
            Ok(bytes.to_vec())
        }

        async fn write(&self, rel: &str, bytes: &[u8]) -> Result<(), String> {
            self.log().disk.insert(rel.into(), bytes.to_vec());
            Ok(())
        }

        async fn read(&self, rel: &str) -> Option<Vec<u8>> {
            self.log().disk.get(rel).cloned()
        }

        async fn exists(&self, rel: &str) -> bool {
            self.log().disk.contains_key(rel)
        }

        async fn first_frame(&self, clip: &str, at_secs: f64, out: &str) -> Result<(), String> {
            let mut log = self.log();
            log.first_frames.push((clip.into(), at_secs, out.into()));
            log.disk.insert(out.into(), vec![9]);
            Ok(())
        }
    }

    fn run_of(spec: SequenceSpec, keyframes: bool) -> KeyframeRun {
        let plan = plan_clips(&spec, &ltx_model(), keyframes, None);
        KeyframeRun {
            keys: still_keys(&spec, &plan),
            spec,
            plan,
            done: BTreeMap::new(),
            redo: None,
        }
    }

    async fn make(run: &mut KeyframeRun, fake: &Fake) -> Vec<Still> {
        make_keyframes(run, fake, &CancellationToken::new())
            .await
            .unwrap()
    }

    fn ids_and_how(stills: &[Still]) -> Vec<(&str, StillHow)> {
        stills.iter().map(|s| (s.id.as_str(), s.how)).collect()
    }

    #[tokio::test]
    async fn draws_the_first_section_and_edits_the_second_from_it_then_the_reanchors() {
        let mut run = run_of(fox_spec(), true);
        let fake = Fake::new();
        let stills = make(&mut run, &fake).await;
        assert_eq!(
            ids_and_how(&stills),
            [
                ("snow", StillHow::Drawn),
                ("forest", StillHow::Edited),
                ("snow-r6", StillHow::Edited),
                ("snow-r12", StillHow::Edited),
                ("forest-r6", StillHow::Edited),
                ("forest-r12", StillHow::Edited),
            ]
        );
        let log = fake.log();
        assert!(log.requests[0].edit.is_empty());
        assert_eq!(
            log.requests[0].prompt,
            "a fox walking through deep snow. a red fox, natural light, documentary look"
        );
        assert!(log.requests[1]
            .prompt
            .starts_with("The same subject as in the picture, now: a fox in a sunny"));
        // The edit starts from the snow keyframe as it was saved.
        assert_eq!(
            log.requests[1].edit[0],
            EditPicture {
                name: "snow.png".into(),
                bytes: vec![1]
            }
        );
        assert_eq!((log.requests[0].width, log.requests[0].height), (1280, 704));
        assert!(log.fitted.iter().all(|f| *f == (1280, 704)));
        assert!(log.disk.contains_key(&still_path("forest")));
        assert_eq!(run.done["forest"].status, StepStatus::Done);
        assert_eq!(run.done["forest"].key, run.keys["forest"]);
        assert_eq!(run.done["snow-r6"].status, StepStatus::Done);
    }

    #[tokio::test]
    async fn draws_every_section_and_reuses_keyframes_as_reanchors_without_editing() {
        let mut run = run_of(fox_spec(), true);
        let fake = Fake {
            can_edit: false,
            ..Fake::new()
        };
        let stills = make(&mut run, &fake).await;
        let sections: Vec<StillHow> = stills
            .iter()
            .filter(|s| s.n.is_none())
            .map(|s| s.how)
            .collect();
        assert_eq!(sections, [StillHow::Drawn, StillHow::Drawn]);
        let log = fake.log();
        assert!(log.requests.iter().all(|r| r.edit.is_empty()));
        assert_eq!(log.requests.len(), 2);
        let r6 = stills.iter().find(|s| s.id == "snow-r6").unwrap();
        assert_eq!(r6.how, StillHow::Reused);
        assert_eq!(r6.file, still_path("snow"));
    }

    #[tokio::test]
    async fn makes_nothing_without_an_image_backend_sections_open_from_their_prompts() {
        let mut run = run_of(fox_spec(), false);
        let fake = Fake {
            draws: false,
            keyframes: false,
            can_edit: false,
            ..Fake::new()
        };
        let stills = make(&mut run, &fake).await;
        assert!(stills.is_empty());
        assert!(fake.log().requests.is_empty());
        let first = run.plan.items[0].as_generate().unwrap();
        assert_eq!(first.start, StartRef::Text);
        assert!(stills_summary(&stills).contains("opens from its prompt alone"));
    }

    #[tokio::test]
    async fn draws_only_portraits_when_sections_start_from_their_prompts() {
        let spec = presenter_spec();
        let style = spec.style.clone();
        let mut run = run_of(spec, false);
        let fake = Fake {
            keyframes: false,
            ..Fake::new()
        };
        let stills = make(&mut run, &fake).await;
        assert_eq!(ids_and_how(&stills), [("host", StillHow::Drawn)]);
        let log = fake.log();
        assert_eq!(log.requests.len(), 1);
        assert!(log.requests[0].prompt.starts_with("Portrait of"));
        // The style names the fox: the presenter's portrait mustn't get it.
        assert!(!log.requests[0].prompt.contains(&style));
    }

    #[tokio::test]
    async fn uses_the_users_start_picture_as_it_is() {
        let mut spec = fox_spec();
        if let Section::Generated(g) = &mut spec.sections[0] {
            g.start_image = Some("stills/fox.png".into());
        }
        let mut run = run_of(spec, true);
        let fake = Fake::new();
        let stills = make(&mut run, &fake).await;
        assert_eq!(
            stills[0],
            Still::new("snow", "snow", "stills/fox.png", StillHow::User)
        );
        // Nothing to edit from in the cache: the forest is drawn.
        assert_eq!(
            (stills[1].id.as_str(), stills[1].how),
            ("forest", StillHow::Drawn)
        );
        let r6 = stills.iter().find(|s| s.id == "snow-r6").unwrap();
        assert_eq!(
            (r6.how, r6.file.as_str()),
            (StillHow::Reused, "stills/fox.png")
        );
    }

    #[tokio::test]
    async fn skips_stills_a_rerun_finds_done_and_on_disk_and_remakes_one_asked_for() {
        let mut run = run_of(fox_spec(), true);
        let fake = Fake::new();
        make(&mut run, &fake).await;
        let made = fake.log().requests.len();
        let again = make(&mut run, &fake).await;
        assert_eq!(fake.log().requests.len(), made);
        assert!(again.iter().all(|s| s.how == StillHow::Kept));
        // A changed key, or a file gone from disk, is made again.
        fake.log().disk.remove(&still_path("forest"));
        make(&mut run, &fake).await;
        assert_eq!(fake.log().requests.len(), made + 1);
        // Redo the forest with a note: it and its re-anchors.
        run.redo = Some(KeyframeRedo {
            section: "forest".into(),
            note: "at dusk".into(),
        });
        let redo = make(&mut run, &fake).await;
        let edited: Vec<&str> = redo
            .iter()
            .filter(|s| s.how == StillHow::Edited)
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(edited, ["forest", "forest-r6", "forest-r12"]);
        assert!(fake.log().requests[made + 1].prompt.contains("at dusk"));
    }

    #[tokio::test]
    async fn takes_the_first_frame_of_an_existing_clip_a_transition_ends_on() {
        let mut spec = fox_spec();
        spec.sections = vec![
            Section::Generated(GeneratedSection {
                id: "snow".into(),
                prompt: "snow".into(),
                seconds: 4.0,
                ..Default::default()
            }),
            Section::Existing(ExistingSection {
                id: "phone".into(),
                path: "raw/phone.mp4".into(),
                in_secs: Some(2.0),
                ..Default::default()
            }),
        ];
        spec.reanchor_every = 0;
        spec.sound.music.clear();
        let mut run = run_of(spec, true);
        let fake = Fake::new();
        let stills = make(&mut run, &fake).await;
        assert_eq!(
            fake.log().first_frames,
            [("raw/phone.mp4".to_string(), 2.0, still_path("phone-first"))]
        );
        assert_eq!(
            ids_and_how(&stills),
            [
                ("snow", StillHow::Drawn),
                ("phone-first", StillHow::FirstFrame)
            ]
        );
    }

    #[test]
    fn says_how_each_still_came_to_be() {
        let reanchor = Still {
            n: Some(6),
            ..Still::new("snow-r6", "snow", "keyframes/snow-r6.png", StillHow::Edited)
        };
        let stills = [
            Still::new("snow", "snow", "keyframes/snow.png", StillHow::Drawn),
            Still::new("forest", "forest", "keyframes/forest.png", StillHow::Edited),
            reanchor,
        ];
        assert_eq!(
            stills_summary(&stills),
            "- snow: keyframes/snow.png (drawn)\n\
             - forest: keyframes/forest.png (an edit of the first keyframe)\n\
             - snow, re-anchor at clip 6: keyframes/snow-r6.png (an edit of its keyframe)"
        );
    }

    #[test]
    fn rounds_the_draw_size_to_sixteen() {
        let mut plan = plan_clips(&fox_spec(), &ltx_model(), true, None);
        (plan.width, plan.height) = (832, 470);
        assert_eq!(draw_size(&plan), (832, 464));
        (plan.width, plan.height) = (5, 8);
        assert_eq!(draw_size(&plan), (16, 16));
    }
}
