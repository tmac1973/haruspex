//! A validated spec as the ordered list of what the run makes and places:
//! each generated section cut into clips of the instance's longest, chained
//! last frame to first, with re-anchors and transition clips between, and
//! existing clips as they are. Pure, so every stage plans the same way.
//!
//! On a model that continues clips (llama-toolchest's `continue`), a clip
//! instead carries on from the last second of the one before, picture and
//! sound together, so motion and speech cross the join. A clip that ends on a
//! picture (a re-anchor) can be neither continued nor a continuation, so it
//! joins by its last frame as before.
//!
//! Ports `src/lib/sequence/spec/plan.ts`. A plan item serializes as the TS
//! object does, since the progress file's keys are hashes of it.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::speaking::{speaking_format, window_file, windows_of, Speaking, WindowAudio};
use super::spec::{Fit, GeneratedSection, Join, Section, SequenceSpec, SpeakingSection};
use crate::job_video::{longest_clip, VideoCaps};

/// Where a generated clip starts (`StartRef`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StartRef {
    /// The section's keyframe still, made by the image backend.
    Keyframe { section: String },
    /// A picture the user gave, in the episode folder.
    UserImage { path: String },
    /// The true last frame of an earlier clip.
    LastFrameOf { id: String },
    /// Nothing: the prompt alone.
    Text,
    /// A speaking section's portrait: its own, or the keyframe drawn of it.
    Portrait { section: String },
}

/// What a generated clip ends on (`EndRef`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EndRef {
    /// A fresh still of the section, so a long run doesn't drift.
    Reanchor { section: String, n: u32 },
    /// The picture a section's first clip starts from.
    StartOf { start: StartRef },
    /// The first frame of a clip, generated or existing.
    FirstFrameOf { id: String },
}

/// A clip continued from the last `overlap_frames` of the clip `id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Continues {
    pub id: String,
    pub overlap_frames: u32,
}

/// A clip the video model makes (`GenerateItem`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GenerateItem {
    /// `<section>-NN`, or `join-K` for a transition.
    pub id: String,
    pub section: String,
    /// For a transition: the join it fills, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<usize>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<String>,
    pub frames: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    pub start: StartRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<EndRef>,
    /// It repeats the frame it starts from, so the cut drops its first.
    #[serde(rename = "trimFirstFrame")]
    pub trim_first_frame: bool,
    /// Continue the clip `id` from its last `overlap_frames`, rather than
    /// from its last frame (`start`, which stays the fallback). Either way
    /// the clip adds `frames - overlap_frames` new frames: by last frame it
    /// is asked for `fallback_frames(item)` and drops its first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<Continues>,
    /// A later clip continues this one: ask the server to keep it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep: bool,
    /// A speaking window's own frame rate, when it isn't the plan's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
    /// A speaking window's sound: its slices of the spoken lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<WindowAudio>,
    /// A speaking window planned from estimated line lengths, before the
    /// lines are spoken.
    #[serde(default, skip_serializing_if = "is_false")]
    pub estimated: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// An existing clip, placed as it is (`ExistingItem`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExistingItem {
    /// The section's id.
    pub id: String,
    pub section: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<Fit>,
}

/// One thing the run makes or places (`PlanItem`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum PlanItem {
    Generate(GenerateItem),
    Existing(ExistingItem),
}

impl PlanItem {
    pub fn id(&self) -> &str {
        match self {
            PlanItem::Generate(g) => &g.id,
            PlanItem::Existing(e) => &e.id,
        }
    }

    pub fn section(&self) -> &str {
        match self {
            PlanItem::Generate(g) => &g.section,
            PlanItem::Existing(e) => &e.section,
        }
    }

    pub fn as_generate(&self) -> Option<&GenerateItem> {
        match self {
            PlanItem::Generate(g) => Some(g),
            PlanItem::Existing(_) => None,
        }
    }
}

/// A width and height.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// The whole run's clips, in order (`ClipPlan`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipPlan {
    pub items: Vec<PlanItem>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The longest clip the instance makes, in frames.
    pub clip_frames: u32,
    /// The speaking instance's clip size, when the plan has speaking windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaking_size: Option<Size>,
}

impl ClipPlan {
    /// The clips the video model makes, transitions included.
    pub fn generated(&self) -> impl Iterator<Item = &GenerateItem> {
        self.items.iter().filter_map(PlanItem::as_generate)
    }
}

/// The frames a continuation is asked for when it falls back to its
/// source's last frame (`fallbackFrames`).
pub fn fallback_frames(item: &GenerateItem) -> u32 {
    match &item.continues {
        Some(c) => item.frames - c.overlap_frames + 1,
        None => item.frames,
    }
}

/// The frames a generated clip adds to the cut (`newFrames`).
pub fn new_frames(item: &GenerateItem) -> u32 {
    match &item.continues {
        Some(c) => item.frames.saturating_sub(c.overlap_frames),
        None => item.frames - u32::from(item.trim_first_frame),
    }
}

/// `Math.round`: halves go up.
fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// The smallest frame count the model takes (`step × n + 1`) of at least `n`
/// (`atLeast`).
fn at_least(n: i64, step: u32) -> u32 {
    let step = f64::from(step.max(1));
    let f = ((n - 1) as f64 / step).ceil() * step + 1.0;
    f.clamp(1.0, f64::from(u32::MAX)) as u32
}

/// `style. prompt`, or the prompt alone (`withStyle`).
fn with_style(style: &str, prompt: &str) -> String {
    if style.is_empty() {
        prompt.to_string()
    } else {
        format!("{style}. {prompt}")
    }
}

/// The frame counts of one section's clips (`splitFrames`), each new frame
/// counted once, in the model's frame steps (`step`: 4 for Wan, 8 for LTX)
/// and none over `cap`. `held(i)` is how many frames clip `i` repeats of the
/// one before: one (its first frame is its predecessor's last), or a
/// continued clip's whole held second.
pub fn split_frames(
    total_frames: i64,
    cap: u32,
    step: u32,
    held: impl Fn(usize) -> u32,
) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::new();
    let mut left = total_frames.max(1);
    while left > 0 {
        let extra = if out.is_empty() {
            0
        } else {
            i64::from(held(out.len()))
        };
        let f = cap.min(at_least(left + extra, step));
        out.push(f);
        let added = i64::from(f) - extra;
        // A clip that adds nothing would loop for ever; the TS has no such guard.
        if added <= 0 {
            break;
        }
        left -= added;
    }
    out
}

/// [`split_frames`] with the default of one held frame per clip.
pub fn split_frames_by_last_frame(total_frames: i64, cap: u32, step: u32) -> Vec<u32> {
    split_frames(total_frames, cap, step, |_| 1)
}

/// Where a generated section's first clip starts (`sectionStart`).
fn section_start(s: &GeneratedSection, keyframes: bool) -> StartRef {
    if let Some(path) = &s.start_image {
        return StartRef::UserImage { path: path.clone() };
    }
    if keyframes {
        StartRef::Keyframe {
            section: s.id.clone(),
        }
    } else {
        StartRef::Text
    }
}

/// A speaking section's windows, each one S2V clip from its portrait
/// (`windowItems`). Its own prompt alone: the spec's style names the main
/// subject, who isn't the speaker.
fn window_items(s: &SpeakingSection, speaking: &Speaking) -> Vec<GenerateItem> {
    let f = speaking_format(&speaking.limits);
    windows_of(s, speaking, f.secs)
        .into_iter()
        .enumerate()
        .map(|(i, w)| GenerateItem {
            id: format!("{}-{:02}", s.id, i + 1),
            section: s.id.clone(),
            join: None,
            prompt: s.prompt.clone(),
            negative_prompt: None,
            frames: f
                .frames
                .min(at_least((w.secs * f64::from(f.fps)).ceil() as i64, 4)),
            seed: None,
            start: StartRef::Portrait {
                section: s.id.clone(),
            },
            end: None,
            trim_first_frame: false,
            continues: None,
            keep: false,
            fps: Some(f.fps),
            audio: Some(WindowAudio {
                parts: w.parts,
                out: window_file(&s.id, i + 1),
            }),
            estimated: speaking.speech.is_none(),
        })
        .collect()
}

/// What a generated section's clips are cut to.
struct ClipModel {
    cap: u32,
    fps: u32,
    frame_step: u32,
    /// The overlap a continued clip holds; 0 when the model can't continue.
    held: u32,
}

/// A generated section's clips, each joined to the one before
/// (`sectionItems`): continued from its held last second where the model
/// can and neither ends on a picture, else by last frame.
fn section_items(
    spec: &SequenceSpec,
    s: &GeneratedSection,
    keyframes: bool,
    m: &ClipModel,
) -> Vec<GenerateItem> {
    let every = spec.reanchor_every as usize;
    let reanchors = |i: usize| every > 0 && (i + 1).is_multiple_of(every);
    // Only where a clip holds its overlap and still has new frames to add.
    let overlap = if m.held > 0 && m.held + m.frame_step <= m.cap {
        m.held
    } else {
        0
    };
    let continues = |i: usize| overlap > 0 && i > 0 && !reanchors(i) && !reanchors(i - 1);
    let total = js_round(s.seconds * f64::from(m.fps)) as i64;
    let frames = split_frames(total, m.cap, m.frame_step, |i| {
        if continues(i) {
            overlap
        } else {
            1
        }
    });
    let mut out: Vec<GenerateItem> = Vec::with_capacity(frames.len());
    for (i, f) in frames.into_iter().enumerate() {
        let prev_id = out.last().map(|p| p.id.clone());
        let mut item = GenerateItem {
            id: format!("{}-{:02}", s.id, i + 1),
            section: s.id.clone(),
            join: None,
            prompt: with_style(&spec.style, &s.prompt),
            negative_prompt: s.negative_prompt.clone().filter(|n| !n.is_empty()),
            frames: f,
            seed: s.seed.map(|seed| seed + i as u64),
            start: match &prev_id {
                Some(id) => StartRef::LastFrameOf { id: id.clone() },
                None => section_start(s, keyframes),
            },
            end: None,
            trim_first_frame: prev_id.is_some(),
            continues: None,
            keep: false,
            fps: None,
            audio: None,
            estimated: false,
        };
        if reanchors(i) {
            item.end = Some(EndRef::Reanchor {
                section: s.id.clone(),
                n: (i + 1) as u32,
            });
        }
        if let Some(id) = prev_id {
            if continues(i) {
                item.continues = Some(Continues {
                    id,
                    overlap_frames: overlap,
                });
                if let Some(prev) = out.last_mut() {
                    prev.keep = true;
                }
            }
        }
        out.push(item);
    }
    out
}

/// The plan for `spec` on `video` (`planClips`): its limits, the frame
/// counts it takes (`frame_step`, 4 for Wan and 8 for LTX) and whether it
/// continues clips. `keyframes` says the run makes a keyframe for each
/// section without a start picture (an image backend is set up and the
/// instance starts from pictures). `speaking` is the speaking instance and
/// the lines spoken so far, for speaking sections.
pub fn plan_clips(
    spec: &SequenceSpec,
    video: &VideoCaps,
    keyframes: bool,
    speaking: Option<&Speaking>,
) -> ClipPlan {
    let frame_step = video.frame_step;
    let longest = longest_clip(video);
    let (width, height, fps) = (longest.width, longest.height, longest.fps);
    let cap = longest.frames;
    let model = ClipModel {
        cap,
        fps,
        frame_step,
        held: video.continues.as_ref().map_or(0, |c| c.overlap_frames),
    };
    let mut items: Vec<PlanItem> = Vec::new();
    // Each section's first item, by its index in `items` when it was placed.
    let mut firsts: HashMap<String, usize> = HashMap::new();
    let mut last_ids: HashMap<String, String> = HashMap::new();
    let mut pending: Vec<(usize, &Join)> = Vec::new();
    for (k, s) in spec.sections.iter().enumerate() {
        let at = items.len();
        let placed: Vec<PlanItem> = match s {
            Section::Existing(e) => vec![PlanItem::Existing(ExistingItem {
                id: e.id.clone(),
                section: e.id.clone(),
                path: e.path.clone(),
                in_secs: e.in_secs,
                out_secs: e.out_secs,
                fit: e.fit,
            })],
            Section::Speaking(sp) => speaking
                .map(|speaking| window_items(sp, speaking))
                .unwrap_or_default()
                .into_iter()
                .map(PlanItem::Generate)
                .collect(),
            Section::Generated(g) => section_items(spec, g, keyframes, &model)
                .into_iter()
                .map(PlanItem::Generate)
                .collect(),
        };
        if let Some(last) = placed.last() {
            firsts.insert(s.id().to_string(), at);
            last_ids.insert(s.id().to_string(), last.id().to_string());
        }
        items.extend(placed);
        // A transition into this section goes before it once both ends are known.
        let before = pending.iter().find(|(pk, _)| *pk == k);
        // A speaking section with no speaking instance plans nothing; validation says why.
        if let Some(&(_, join)) = before {
            let a = &spec.sections[k - 1];
            if let (Some(&first), Some(last_a)) = (firsts.get(s.id()), last_ids.get(a.id())) {
                let item = transition(spec, k, join, &items[first], last_a, (cap, fps, frame_step));
                items.insert(first, PlanItem::Generate(item));
            }
        }
        if let Some(join) = spec.joins.get(k) {
            if join.kind == super::spec::JoinKind::Transition {
                pending.push((k + 1, join));
            }
        }
    }
    let speaking_size = speaking.and_then(|speaking| {
        items
            .iter()
            .any(|i| i.as_generate().is_some_and(|g| g.audio.is_some()))
            .then(|| {
                let f = speaking_format(&speaking.limits);
                Size {
                    width: f.width,
                    height: f.height,
                }
            })
    });
    ClipPlan {
        items,
        width,
        height,
        fps,
        clip_frames: cap,
        speaking_size,
    }
}

/// The transition clip for join `k`, from section `k - 1`'s last clip
/// (`last_a`) to `first`, section `k`'s first item (`transition`).
fn transition(
    spec: &SequenceSpec,
    k: usize,
    join: &Join,
    first: &PlanItem,
    last_a: &str,
    (cap, fps, step): (u32, u32, u32),
) -> GenerateItem {
    let a = &spec.sections[k - 1];
    let b = &spec.sections[k];
    let end = match first {
        PlanItem::Generate(g) if g.start != StartRef::Text => EndRef::StartOf {
            start: g.start.clone(),
        },
        _ => EndRef::FirstFrameOf {
            id: first.id().to_string(),
        },
    };
    let what = |s: &Section| match s {
        Section::Existing(_) => "the next clip".to_string(),
        Section::Generated(g) => g.prompt.clone(),
        Section::Speaking(sp) => sp.prompt.clone(),
    };
    let frames = match join.secs {
        Some(secs) if secs != 0.0 && !secs.is_nan() => {
            cap.min(at_least(js_round(secs * f64::from(fps)) as i64, step))
        }
        _ => cap,
    };
    let prompt = join
        .prompt
        .clone()
        .unwrap_or_else(|| format!("{}, turning into {}", what(a), what(b)));
    GenerateItem {
        id: format!("join-{k}"),
        section: a.id().to_string(),
        join: Some(k),
        prompt: with_style(&spec.style, &prompt),
        negative_prompt: None,
        frames,
        seed: None,
        start: StartRef::LastFrameOf {
            id: last_a.to_string(),
        },
        end: Some(end),
        trim_first_frame: true,
        continues: None,
        keep: false,
        fps: None,
        audio: None,
        estimated: false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::speaking::{estimate_line_secs, split_line, LineSpeech, Silence};
    use super::super::spec::{ExistingSection, JoinKind};
    use super::super::test_specs::*;
    use super::*;
    use std::collections::BTreeMap;

    fn gen(plan: &ClipPlan) -> Vec<GenerateItem> {
        plan.generated().cloned().collect()
    }

    fn generated(spec: &mut SequenceSpec, k: usize) -> &mut GeneratedSection {
        match &mut spec.sections[k] {
            Section::Generated(g) => g,
            _ => panic!("not generated"),
        }
    }

    #[test]
    fn cuts_the_fox_spec_into_12_and_12_clips_and_a_transition_on_ltx() {
        let plan = plan_clips(&fox_spec(), &ltx_model(), true, None);
        assert_eq!(
            (plan.width, plan.height, plan.fps, plan.clip_frames),
            (1280, 704, 24, 121)
        );
        let ids: Vec<&str> = plan.items.iter().map(PlanItem::id).collect();
        assert_eq!(ids.len(), 25);
        assert_eq!(ids[11], "snow-12");
        assert_eq!(ids[12], "join-1");
        assert_eq!(ids[13], "forest-01");
        let items = gen(&plan);
        let snow: Vec<&GenerateItem> = items
            .iter()
            .filter(|i| i.section == "snow" && i.join.is_none())
            .collect();
        assert_eq!(
            snow[0].start,
            StartRef::Keyframe {
                section: "snow".into()
            }
        );
        assert!(!snow[0].trim_first_frame);
        assert_eq!(
            snow[1].start,
            StartRef::LastFrameOf {
                id: "snow-01".into()
            }
        );
        assert!(snow[1..].iter().all(|i| i.trim_first_frame));
        let ends: Vec<&str> = snow
            .iter()
            .filter(|i| i.end.is_some())
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(ends, ["snow-06", "snow-12"]);
        assert_eq!(
            snow[0].prompt,
            "a red fox, natural light, documentary look. a fox walking through deep snow"
        );
        // 60 s at 24 fps is 1440 frames: 121 + 11 × 120 covers it.
        let shown: u32 = snow
            .iter()
            .map(|i| i.frames - u32::from(i.trim_first_frame))
            .sum();
        assert!((1440..1448).contains(&shown));
        let join = items.iter().find(|i| i.id == "join-1").unwrap();
        assert_eq!(join.join, Some(1));
        assert_eq!(
            join.start,
            StartRef::LastFrameOf {
                id: "snow-12".into()
            }
        );
        assert_eq!(
            join.end,
            Some(EndRef::StartOf {
                start: StartRef::Keyframe {
                    section: "forest".into()
                }
            })
        );
        assert_eq!(join.frames, 121);
    }

    #[test]
    fn opens_a_section_on_the_users_picture_and_chains_without_keyframes_from_text() {
        let mut spec = fox_spec();
        generated(&mut spec, 0).start_image = Some("stills/fox.png".into());
        let items = gen(&plan_clips(&spec, &ltx_model(), false, None));
        assert_eq!(
            items[0].start,
            StartRef::UserImage {
                path: "stills/fox.png".into()
            }
        );
        let forest = items.iter().find(|i| i.id == "forest-01").unwrap();
        assert_eq!(forest.start, StartRef::Text);
        // The transition can't end on a picture B has yet: it ends on B's first frame.
        assert_eq!(
            items.iter().find(|i| i.id == "join-1").unwrap().end,
            Some(EndRef::FirstFrameOf {
                id: "forest-01".into()
            })
        );
    }

    #[test]
    fn places_existing_clips_as_they_are_and_a_transition_into_one_ends_on_its_first_frame() {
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
                fit: Some(Fit::Fill),
                ..Default::default()
            }),
        ];
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let ids: Vec<&str> = plan.items.iter().map(PlanItem::id).collect();
        assert_eq!(ids, ["snow-01", "join-1", "phone"]);
        assert_eq!(
            serde_json::to_value(&plan.items[2]).unwrap(),
            serde_json::json!({
                "kind": "existing", "id": "phone", "section": "phone",
                "path": "raw/phone.mp4", "in_secs": 2.0, "fit": { "mode": "fill" }
            })
        );
        assert_eq!(
            plan.items[1].as_generate().unwrap().end,
            Some(EndRef::FirstFrameOf { id: "phone".into() })
        );
    }

    #[test]
    fn shortens_a_sections_last_clip_keeping_wan_frame_counts() {
        assert_eq!(split_frames_by_last_frame(96, 121, 4), [97]);
        assert_eq!(split_frames_by_last_frame(130, 121, 4), [121, 13]);
        assert_eq!(split_frames_by_last_frame(1, 121, 4), [1]);
        for f in split_frames_by_last_frame(1440, 81, 4) {
            assert_eq!((f - 1) % 4, 0);
        }
    }

    #[test]
    fn keeps_ltx_frame_counts_when_the_model_steps_by_8() {
        assert_eq!(split_frames_by_last_frame(130, 121, 8), [121, 17]);
        let mut spec = fox_spec();
        generated(&mut spec, 0).seconds = 7.0;
        spec.joins = vec![Join {
            kind: JoinKind::Transition,
            prompt: Some("melt".into()),
            secs: Some(1.5),
        }];
        let mut model = ltx_model();
        model.limits.max_frames = Some(241);
        let plan = plan_clips(&spec, &model, true, None);
        assert_eq!(plan.clip_frames, 241);
        let items = gen(&plan);
        for i in &items {
            assert_eq!((i.frames - 1) % 8, 0);
        }
        // 7 s at 24 fps is 168 frames: 169 is the smallest 8n + 1 that covers it.
        assert_eq!(
            items.iter().find(|i| i.id == "snow-01").unwrap().frames,
            169
        );
    }

    #[test]
    fn steps_the_seed_through_a_sections_clips() {
        let mut spec = fox_spec();
        generated(&mut spec, 0).seed = Some(100);
        let items = gen(&plan_clips(&spec, &ltx_model(), true, None));
        let seeds: Vec<Option<u64>> = items[..3].iter().map(|i| i.seed).collect();
        assert_eq!(seeds, [Some(100), Some(101), Some(102)]);
    }

    // plan.continue.test.ts

    fn snow_only(reanchor: u32) -> Vec<GenerateItem> {
        let mut spec = fox_spec();
        spec.reanchor_every = reanchor;
        gen(&plan_clips(&spec, &ltx_continue_model(), true, None))
            .into_iter()
            .filter(|i| i.section == "snow" && i.join.is_none())
            .collect()
    }

    #[test]
    fn continues_each_clip_from_the_one_before_and_keeps_all_but_the_last() {
        let snow = snow_only(0);
        assert_eq!(
            snow[0].start,
            StartRef::Keyframe {
                section: "snow".into()
            }
        );
        assert!(snow[0].keep);
        assert_eq!(snow[0].continues, None);
        for i in 1..snow.len() {
            assert_eq!(
                snow[i].continues,
                Some(Continues {
                    id: snow[i - 1].id.clone(),
                    overlap_frames: 25
                })
            );
            // The last frame stays the fallback.
            assert_eq!(
                snow[i].start,
                StartRef::LastFrameOf {
                    id: snow[i - 1].id.clone()
                }
            );
        }
        assert!(snow[..snow.len() - 1].iter().all(|i| i.keep));
        assert!(!snow[snow.len() - 1].keep);
        // 60 s at 24 fps: 121 + n × 96 new frames, so more clips than by last frame.
        let shown: u32 = snow.iter().map(new_frames).sum();
        assert!((1440..1448).contains(&shown));
        assert_eq!(snow.len(), 15);
    }

    #[test]
    fn asks_a_fallback_for_as_many_new_frames_in_ltx_frame_counts() {
        for item in &snow_only(0)[1..] {
            let f = fallback_frames(item);
            assert_eq!((f - 1) % 8, 0);
            // By last frame it repeats one frame, which the cut drops.
            assert_eq!(f - 1, new_frames(item));
        }
    }

    #[test]
    fn joins_a_reanchor_clip_by_last_frame_on_both_sides() {
        let snow = snow_only(6);
        let r = snow
            .iter()
            .position(|i| matches!(i.end, Some(EndRef::Reanchor { .. })))
            .unwrap();
        assert_eq!(r, 5);
        assert_eq!(snow[r].continues, None);
        assert!(!snow[r].keep);
        assert!(!snow[r - 1].keep);
        assert_eq!(snow[r + 1].continues, None);
        assert!(snow[r + 1].keep);
        assert_eq!(
            snow[r + 2].continues.as_ref().map(|c| c.id.as_str()),
            Some(snow[r + 1].id.as_str())
        );
    }

    #[test]
    fn plans_as_before_on_a_model_that_cannot_continue_or_whose_clips_are_too_short() {
        let before = gen(&plan_clips(&fox_spec(), &ltx_model(), true, None));
        assert!(!before.iter().any(|i| i.continues.is_some() || i.keep));
        let mut short = ltx_continue_model();
        short.limits.max_frames = Some(25);
        short.limits.default_frames = 25;
        let items = gen(&plan_clips(&fox_spec(), &short, true, None));
        assert!(!items.iter().any(|i| i.continues.is_some() || i.keep));
    }

    #[test]
    fn keeps_transitions_on_last_frames() {
        let items = gen(&plan_clips(&fox_spec(), &ltx_continue_model(), true, None));
        let join = items.iter().find(|i| i.join.is_some()).unwrap();
        assert_eq!(join.continues, None);
        assert!(matches!(join.start, StartRef::LastFrameOf { .. }));
    }

    // plan.speaking.test.ts

    fn spoken(file: &str, secs: f64, silences: Vec<Silence>) -> LineSpeech {
        LineSpeech {
            file: file.into(),
            secs,
            hash: format!("h-{file}-{secs}"),
            silences,
        }
    }

    fn windows(plan: &ClipPlan) -> Vec<GenerateItem> {
        gen(plan)
            .into_iter()
            .filter(|i| i.section == "host")
            .collect()
    }

    fn speech(a: LineSpeech, b: LineSpeech, c: LineSpeech) -> BTreeMap<String, LineSpeech> {
        BTreeMap::from([("l1".into(), a), ("l2".into(), b), ("l3".into(), c)])
    }

    fn s2v(speech: Option<BTreeMap<String, LineSpeech>>) -> Speaking {
        Speaking {
            limits: s2v_10s(),
            speech,
        }
    }

    #[test]
    fn packs_lines_of_4_6_and_9_s_into_two_windows_each_from_the_portrait() {
        let lines = speech(
            spoken("narration/host-line-01.wav", 4.0, vec![]),
            spoken("narration/host-line-02.wav", 6.0, vec![]),
            spoken("narration/host-line-03.wav", 9.0, vec![]),
        );
        let speaking = s2v(Some(lines.clone()));
        let plan = plan_clips(&presenter_spec(), &ltx_model(), true, Some(&speaking));
        let w = windows(&plan);
        let ids: Vec<&str> = w.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["host-01", "host-02"]);
        assert!(w.iter().all(|i| i.start
            == StartRef::Portrait {
                section: "host".into()
            }));
        assert!(w
            .iter()
            .all(|i| !i.trim_first_frame && i.fps == Some(16) && !i.estimated));
        // The style names the fox; the presenter's clips take their own prompt alone.
        let host = "a presenter in a winter coat, talking to the camera";
        assert!(w.iter().all(|i| i.prompt == host));
        assert_eq!(
            w[0].audio,
            Some(WindowAudio {
                parts: vec![
                    super::super::speaking::WindowPart {
                        file: "narration/host-line-01.wav".into(),
                        line_hash: lines["l1"].hash.clone(),
                        from_secs: 0.0,
                        to_secs: 4.0
                    },
                    super::super::speaking::WindowPart {
                        file: "narration/host-line-02.wav".into(),
                        line_hash: lines["l2"].hash.clone(),
                        from_secs: 0.0,
                        to_secs: 6.0
                    },
                ],
                out: "narration/host-win-01.wav".into()
            })
        );
        // 10 s at 16 fps is the instance's longest clip.
        assert_eq!(w[0].frames, 160);
        assert_eq!(w[1].audio.as_ref().unwrap().parts.len(), 1);
        assert_eq!(w[1].frames, 145);
        assert_eq!(
            plan.items
                .iter()
                .filter(|i| i.id().starts_with("host"))
                .count(),
            2
        );
        assert_eq!(
            plan.speaking_size,
            Some(Size {
                width: 832,
                height: 480
            })
        );
    }

    #[test]
    fn splits_a_25_s_line_at_its_pauses_into_pieces_of_10_s_or_less() {
        let pauses = [
            Silence {
                start: 7.8,
                end: 8.2,
            },
            Silence {
                start: 12.4,
                end: 12.8,
            },
            Silence {
                start: 18.9,
                end: 19.3,
            },
        ];
        let pieces = split_line(0.0, 25.0, &pauses, 10.0);
        assert!(pieces.iter().all(|(from, to)| to - from <= 10.0));
        assert_eq!(pieces[0].0, 0.0);
        assert_eq!(pieces[pieces.len() - 1].1, 25.0);
        let round2 = |x: f64| (x * 100.0).round() / 100.0;
        let ends: Vec<f64> = pieces[..pieces.len() - 1]
            .iter()
            .map(|p| round2(p.1))
            .collect();
        assert_eq!(ends, [8.0, 12.6, 19.1]);
        // No pause: the middle, again until it fits.
        let lens: Vec<f64> = split_line(0.0, 25.0, &[], 10.0)
            .iter()
            .map(|p| round2(p.1 - p.0))
            .collect();
        assert_eq!(lens, [6.25, 6.25, 6.25, 6.25]);
    }

    #[test]
    fn plans_from_estimates_before_the_lines_are_spoken_at_150_words_a_minute() {
        assert!(
            (estimate_line_secs("They hear a mouse under a metre of snow.") - 3.6).abs() < 0.005
        );
        assert_eq!(estimate_line_secs("Hi."), 1.0);
        let speaking = s2v(None);
        let w = windows(&plan_clips(
            &presenter_spec(),
            &ltx_model(),
            true,
            Some(&speaking),
        ));
        assert_eq!(w.len(), 1);
        assert!(w[0].estimated);
        let files: Vec<&str> = w[0]
            .audio
            .as_ref()
            .unwrap()
            .parts
            .iter()
            .map(|p| p.file.as_str())
            .collect();
        assert_eq!(
            files,
            [
                "narration/host-line-01.wav",
                "narration/host-line-02.wav",
                "narration/host-line-03.wav"
            ]
        );
    }

    #[test]
    fn changes_a_window_when_its_line_is_spoken_again_even_at_the_same_length() {
        let a = speech(
            spoken("a.wav", 4.0, vec![]),
            spoken("b.wav", 6.0, vec![]),
            spoken("c.wav", 9.0, vec![]),
        );
        let mut b = a.clone();
        b.get_mut("l2").unwrap().hash = "new".into();
        let pa = windows(&plan_clips(
            &presenter_spec(),
            &ltx_model(),
            true,
            Some(&s2v(Some(a))),
        ));
        let pb = windows(&plan_clips(
            &presenter_spec(),
            &ltx_model(),
            true,
            Some(&s2v(Some(b))),
        ));
        assert_ne!(pa[0], pb[0]);
        assert_eq!(pa[1], pb[1]);
    }

    #[test]
    fn ends_a_transition_into_a_speaking_section_on_its_portrait() {
        let mut spec = presenter_spec();
        spec.joins[0] = Join {
            kind: JoinKind::Transition,
            secs: None,
            prompt: None,
        };
        let plan = plan_clips(&spec, &ltx_model(), true, Some(&s2v(None)));
        let join = plan
            .items
            .iter()
            .find(|i| i.id() == "join-1")
            .and_then(PlanItem::as_generate)
            .unwrap();
        assert_eq!(
            join.end,
            Some(EndRef::StartOf {
                start: StartRef::Portrait {
                    section: "host".into()
                }
            })
        );
    }
}
