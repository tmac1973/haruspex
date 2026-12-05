//! The Assemble stage's arithmetic, pure: where every clip and section sits
//! in the cut, and the cut spec that the app's `video_project_cut` command
//! turns into a normal Shotcut or Kdenlive project.
//!
//! Generated clips that continue from the one before drop their first frame
//! (the one they share with it). A crossfade join overlaps the two sections;
//! a transition clip sits between them with hard cuts on both sides. A
//! clip's own sound is kept when the spec asks; otherwise a gain range mutes
//! it, so the editor still has it to bring back.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/assemble.ts`. Core cannot
//! see the app's `video::project` types, so [`CutSpec`] and its parts are
//! serde structs whose JSON is the app's (`CutSpec.ts`, `CutItemSpec.ts`,
//! `CutAudioSpec.ts`): camelCase keys, every field written, `null` for none.
//! The project format is [`super::spec::project_format`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::plan::{new_frames, ClipPlan, GenerateItem, PlanItem};
use super::sound::SoundMade;
use super::spec::{Fit, JoinKind, Section, SequenceSpec, WindowJoin};

/// What Assemble knows of a clip on disk (`ClipOnDisk`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipOnDisk {
    /// Relative to the episode folder.
    pub file: String,
    pub has_audio: bool,
    /// It continued the clip before it: the file is its new part alone.
    pub continued: bool,
}

/// An existing clip, as the episode probe saw it (`ExistingClip`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExistingClip {
    pub secs: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Where one plan item sits in the cut, in seconds (`Placed`).
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub id: String,
    pub section: String,
    pub start: f64,
    pub secs: f64,
    /// A crossfade into it.
    pub crossfade: f64,
}

/// Where a section starts and ends in the cut, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub start: f64,
    pub end: f64,
}

/// Every item's place in the cut, each section's span, and the cut's length.
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    pub items: Vec<Placed>,
    pub sections: BTreeMap<String, Span>,
    pub total: f64,
}

/// The editor a project is made for (the app's `Format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Shotcut,
    Kdenlive,
}

/// The intro or outro: `true` for the one in Settings → Video editing, or a
/// path (the app's `EndClip`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EndClip {
    Settings(bool),
    Path(String),
}

/// A gain over a stretch of a clip's sound, in seconds of its own time (the
/// app's `RangeSpec`). -60 dB or less mutes it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RangeSpec {
    pub from_secs: f64,
    pub to_secs: f64,
    pub gain_db: f64,
}

/// One clip on the main track (the app's `CutItemSpec`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CutItemSpec {
    /// 1-based: an item already on the main track.
    pub index: Option<u32>,
    /// A new clip, in the working folder.
    pub path: Option<String>,
    pub in_secs: Option<f64>,
    pub out_secs: Option<f64>,
    /// Exact frames at the project's rate, overriding the seconds: the
    /// first shown and the last shown.
    pub in_frame: Option<i64>,
    pub out_frame: Option<i64>,
    /// A crossfade into this clip, overriding the cut's.
    pub crossfade_secs: Option<f64>,
    pub fit: Option<Fit>,
    pub gain_ranges: Option<Vec<RangeSpec>>,
    pub hold_after_secs: Option<f64>,
    pub speed: Option<f64>,
}

/// A sound on an audio track under the picture (the app's `CutAudioSpec`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CutAudioSpec {
    pub index: Option<u32>,
    /// A new sound file, in the working folder.
    pub path: Option<String>,
    /// Where it starts in the video, in seconds.
    pub at_secs: Option<f64>,
    pub in_secs: Option<f64>,
    pub out_secs: Option<f64>,
    /// How loud to make it: -14 LUFS for speech, about -30 for music under
    /// speech.
    pub lufs: Option<f64>,
}

/// What `video_project_cut` takes as `spec` (the app's `CutSpec`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CutSpec {
    pub project: Option<String>,
    /// The format of a new project, overriding Settings → Video editing.
    pub editor: Option<Format>,
    pub preset: Option<String>,
    pub intro: Option<EndClip>,
    pub outro: Option<EndClip>,
    pub items: Vec<CutItemSpec>,
    /// Everything on the audio tracks, replacing what is there.
    pub audio: Option<Vec<CutAudioSpec>>,
    /// A crossfade at every join; none for hard cuts.
    pub crossfade_secs: Option<f64>,
    /// Even out the sound to -14 LUFS.
    pub normalize: Option<bool>,
}

/// Between a speaking section's windows, when it asks for a crossfade
/// (`WINDOW_CROSSFADE`).
pub const WINDOW_CROSSFADE: f64 = 0.3;

/// The gain that mutes a clip's own sound.
const MUTE_DB: f64 = -70.0;

/// JavaScript's `Math.round`: halves go up.
fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

/// A speaking window's speech, in seconds: its clip is cut to it
/// (`speechSecs`).
pub fn speech_secs(item: &GenerateItem) -> f64 {
    item.audio.as_ref().map_or(0.0, |a| {
        a.parts.iter().map(|p| p.to_secs - p.from_secs).sum()
    })
}

/// One plan item's length in the cut (`lengthOf`).
fn length_of(item: &PlanItem, fps: u32, existing: &BTreeMap<String, ExistingClip>) -> f64 {
    match item {
        PlanItem::Generate(g) if g.audio.is_some() => speech_secs(g),
        PlanItem::Generate(g) => f64::from(new_frames(g)) / f64::from(fps),
        PlanItem::Existing(e) => {
            let end = e
                .out_secs
                .or_else(|| existing.get(&e.path).map(|c| c.secs))
                .unwrap_or(0.0);
            (end - e.in_secs.unwrap_or(0.0)).max(0.0)
        }
    }
}

/// How long `item` crossfades from what comes before it (`crossfadeInto`):
/// a crossfade join into a new section, or a speaking section's windows
/// asking for one.
fn crossfade_into(
    item: &PlanItem,
    spec: &SequenceSpec,
    last_section: Option<&str>,
    secs: f64,
) -> f64 {
    let Some(last) = last_section else {
        return 0.0;
    };
    if item.section() != last {
        let k = spec.sections.iter().position(|s| s.id() == item.section());
        let join = k
            .and_then(|k| k.checked_sub(1))
            .and_then(|j| spec.joins.get(j));
        return match join {
            Some(j) if j.kind == JoinKind::Crossfade => j.secs.unwrap_or(1.0).min(secs / 2.0),
            _ => 0.0,
        };
    }
    let PlanItem::Generate(g) = item else {
        return 0.0;
    };
    if g.audio.is_none() {
        return 0.0;
    }
    let own = spec.sections.iter().find(|s| s.id() == item.section());
    match own {
        Some(Section::Speaking(s)) if s.window_join == Some(WindowJoin::Crossfade) => {
            WINDOW_CROSSFADE.min(secs / 2.0)
        }
        _ => 0.0,
    }
}

/// Every item's place in the cut, and each section's start and end
/// (`timeline`).
pub fn timeline(
    spec: &SequenceSpec,
    plan: &ClipPlan,
    existing: &BTreeMap<String, ExistingClip>,
) -> Timeline {
    let mut items = Vec::with_capacity(plan.items.len());
    let mut sections: BTreeMap<String, Span> = BTreeMap::new();
    let mut at = 0.0;
    let mut last_section: Option<&str> = None;
    for item in &plan.items {
        let secs = length_of(item, plan.fps, existing);
        let is_join = matches!(item, PlanItem::Generate(g) if g.join.is_some());
        let crossfade = if is_join {
            0.0
        } else {
            crossfade_into(item, spec, last_section, secs)
        };
        let start = (at - crossfade).max(0.0);
        items.push(Placed {
            id: item.id().to_string(),
            section: item.section().to_string(),
            start,
            secs,
            crossfade,
        });
        at = start + secs;
        if !is_join {
            sections
                .entry(item.section().to_string())
                .or_insert(Span { start, end: at })
                .end = at;
            last_section = Some(item.section());
        }
    }
    Timeline {
        items,
        sections,
        total: at,
    }
}

/// Fill when the picture's shape differs from the project's by more than
/// 1% (`fitFor`).
fn fit_for(width: Option<u32>, height: Option<u32>, project: &CutFormat) -> Option<Fit> {
    let (w, h) = (width.filter(|w| *w > 0)?, height.filter(|h| *h > 0)?);
    let aspect = |w: u32, h: u32| f64::from(w) / f64::from(h);
    let off = (aspect(w, h) / aspect(project.width, project.height) - 1.0).abs();
    (off > 0.01).then_some(Fit::Fill)
}

/// A sound placed under the cut (`SoundPlaced`).
#[derive(Clone, Debug, PartialEq)]
pub struct SoundPlaced {
    /// Relative to the episode folder.
    pub file: String,
    pub at_secs: f64,
    pub lufs: f64,
}

/// The project's format, as Assemble needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutFormat {
    pub preset: String,
    pub width: u32,
    pub height: u32,
}

/// What the cut is built from (`CutInput`).
pub struct CutInput<'a> {
    pub spec: &'a SequenceSpec,
    pub plan: &'a ClipPlan,
    /// Each made clip, by its plan item's id.
    pub clips: &'a BTreeMap<String, ClipOnDisk>,
    /// Each existing clip, by its path in the episode folder.
    pub existing: &'a BTreeMap<String, ExistingClip>,
    /// Relative to the working folder: the path a file in the episode
    /// folder has.
    pub path: &'a dyn Fn(&str) -> String,
    pub format: CutFormat,
    pub editor: Option<Format>,
    pub sound: Vec<SoundPlaced>,
}

/// A speaking window on the main track (`windowItem`): cut to its speech,
/// with its own sound muted, since its speech goes on an audio track
/// ([`speech_placed`]).
fn window_item(
    item: &GenerateItem,
    file: String,
    crossfade: f64,
    plan: &ClipPlan,
    format: &CutFormat,
) -> CutItemSpec {
    let fps = f64::from(item.fps.unwrap_or(plan.fps));
    let (w, h) = plan
        .speaking_size
        .map_or((plan.width, plan.height), |s| (s.width, s.height));
    CutItemSpec {
        path: Some(file),
        out_frame: Some((js_round(speech_secs(item) * fps) as i64 - 1).max(0)),
        crossfade_secs: (crossfade != 0.0).then_some(crossfade),
        fit: fit_for(Some(w), Some(h), format),
        gain_ranges: Some(vec![RangeSpec {
            from_secs: 0.0,
            to_secs: f64::from(item.frames) / fps,
            gain_db: MUTE_DB,
        }]),
        ..Default::default()
    }
}

/// A generated clip on the main track, its own sound muted unless the spec
/// keeps it (`generatedItem`). `file` is relative to the working folder.
fn generated_item(
    item: &GenerateItem,
    clip: &ClipOnDisk,
    file: String,
    crossfade: f64,
    input: &CutInput,
) -> CutItemSpec {
    let mute = !input.spec.sound.clip_sound && clip.has_audio;
    let secs = f64::from(item.frames) / f64::from(input.plan.fps);
    CutItemSpec {
        path: Some(file),
        // A continuation's file holds only its new frames; by last frame it repeats one.
        in_frame: (item.trim_first_frame && !clip.continued).then_some(1),
        crossfade_secs: (crossfade != 0.0).then_some(crossfade),
        fit: fit_for(
            Some(input.plan.width),
            Some(input.plan.height),
            &input.format,
        ),
        gain_ranges: mute.then(|| {
            vec![RangeSpec {
                from_secs: 0.0,
                to_secs: secs,
                gain_db: MUTE_DB,
            }]
        }),
        ..Default::default()
    }
}

/// Where each sound goes, and how loud (`placeSound`): music under speech
/// (narration, or a speaking section) or under clip sound sits at -30 LUFS.
pub fn place_sound(spec: &SequenceSpec, sound: &SoundMade) -> Vec<SoundPlaced> {
    let speaks = spec
        .sections
        .iter()
        .any(|s| matches!(s, Section::Speaking(_)));
    let under = !spec.sound.narration.is_empty() || spec.sound.clip_sound || speaks;
    let beds = sound.beds.iter().map(|b| SoundPlaced {
        file: b.file.clone(),
        at_secs: b.start,
        lufs: spec
            .sound
            .music
            .iter()
            .find(|m| m.id == b.id)
            .and_then(|m| m.lufs)
            .unwrap_or(if under { -30.0 } else { -14.0 }),
    });
    let lines = sound.lines.iter().map(|l| SoundPlaced {
        file: l.file.clone(),
        at_secs: l.at,
        lufs: -14.0,
    });
    beds.chain(lines).collect()
}

/// Each speaking window's speech, at the window's time in the cut, at -14
/// LUFS as speech (`speechPlaced`).
pub fn speech_placed(
    spec: &SequenceSpec,
    plan: &ClipPlan,
    existing: &BTreeMap<String, ExistingClip>,
) -> Vec<SoundPlaced> {
    let placed = timeline(spec, plan, existing).items;
    plan.items
        .iter()
        .zip(&placed)
        .filter_map(|(item, at)| {
            let audio = item.as_generate()?.audio.as_ref()?;
            Some(SoundPlaced {
                file: audio.out.clone(),
                at_secs: at.start,
                lufs: -14.0,
            })
        })
        .collect()
}

/// The cut for `video_project_cut`, and notes for the report (`buildCut`).
/// Fails on a generated clip that was not made.
pub fn build_cut(input: &CutInput) -> Result<(CutSpec, Vec<String>), String> {
    let CutInput {
        spec,
        plan,
        clips,
        existing,
        path,
        format,
        ..
    } = input;
    let placed = timeline(spec, plan, existing).items;
    let mut notes = Vec::new();
    let mut items = Vec::with_capacity(plan.items.len());
    for (item, at) in plan.items.iter().zip(&placed) {
        let crossfade = at.crossfade;
        let crossfade_secs = (crossfade != 0.0).then_some(crossfade);
        match item {
            PlanItem::Existing(e) => {
                let probe = existing.get(&e.path);
                items.push(CutItemSpec {
                    path: Some(path(&e.path)),
                    in_secs: e.in_secs,
                    out_secs: e.out_secs,
                    crossfade_secs,
                    fit: e.fit.or_else(|| {
                        fit_for(
                            probe.and_then(|p| p.width),
                            probe.and_then(|p| p.height),
                            format,
                        )
                    }),
                    ..Default::default()
                });
            }
            PlanItem::Generate(g) => {
                let clip = clips.get(&g.id).ok_or_else(|| {
                    format!("Clip {} was not made; run the job again to make it.", g.id)
                })?;
                let file = path(&clip.file);
                items.push(if g.audio.is_some() {
                    window_item(g, file, crossfade, plan, format)
                } else {
                    generated_item(g, clip, file, crossfade, input)
                });
            }
        }
    }
    let any_sound = plan
        .generated()
        .any(|g| clips.get(&g.id).is_some_and(|c| c.has_audio));
    if spec.sound.clip_sound && !any_sound {
        notes.push(
            "The clips have no sound of their own: the video model made them silent.".to_string(),
        );
    }
    let audio: Vec<CutAudioSpec> = input
        .sound
        .iter()
        .map(|s| CutAudioSpec {
            index: None,
            path: Some(path(&s.file)),
            at_secs: Some(s.at_secs),
            in_secs: None,
            out_secs: None,
            lufs: Some(s.lufs),
        })
        .collect();
    let cut = CutSpec {
        project: None,
        editor: input.editor,
        preset: Some(format.preset.clone()),
        intro: None,
        outro: None,
        items,
        audio: (!audio.is_empty()).then_some(audio),
        crossfade_secs: None,
        normalize: Some(true),
    };
    Ok((cut, notes))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::plan::plan_clips;
    use super::super::sound::{BedMade, SoundMade};
    use super::super::speaking::{LineSpeech, Speaking};
    use super::super::spec::{ExistingSection, GeneratedSection, Join};
    use super::super::test_specs::{
        fox_spec, ltx_continue_model, ltx_model, presenter_spec, s2v_10s,
    };
    use super::*;

    fn path(rel: &str) -> String {
        format!("ep1/{rel}")
    }

    fn format() -> CutFormat {
        CutFormat {
            preset: "720p24".into(),
            width: 1280,
            height: 720,
        }
    }

    fn all_made(spec: &SequenceSpec, has_audio: bool) -> BTreeMap<String, ClipOnDisk> {
        plan_clips(spec, &ltx_model(), true, None)
            .generated()
            .map(|i| {
                (
                    i.id.clone(),
                    ClipOnDisk {
                        file: format!("generated/{}.webm", i.id),
                        has_audio,
                        continued: false,
                    },
                )
            })
            .collect()
    }

    fn input<'a>(
        spec: &'a SequenceSpec,
        plan: &'a ClipPlan,
        clips: &'a BTreeMap<String, ClipOnDisk>,
        existing: &'a BTreeMap<String, ExistingClip>,
        editor: Option<Format>,
        sound: Vec<SoundPlaced>,
    ) -> CutInput<'a> {
        CutInput {
            spec,
            plan,
            clips,
            existing,
            path: &path,
            format: format(),
            editor,
            sound,
        }
    }

    const NONE: BTreeMap<String, ExistingClip> = BTreeMap::new();

    #[test]
    fn lays_the_fox_out_as_25_clips_continuations_dropping_their_first_frame() {
        let spec = fox_spec();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let clips = all_made(&spec, true);
        let (cut, notes) = build_cut(&input(
            &spec,
            &plan,
            &clips,
            &NONE,
            Some(Format::Shotcut),
            vec![],
        ))
        .unwrap();
        assert_eq!(cut.items.len(), 25);
        assert_eq!(
            cut.items[0].path.as_deref(),
            Some("ep1/generated/snow-01.webm")
        );
        assert_eq!(cut.items[0].in_frame, None);
        assert_eq!(cut.items[1].in_frame, Some(1));
        assert_eq!(
            cut.items[12].path.as_deref(),
            Some("ep1/generated/join-1.webm")
        );
        assert!(cut.items.iter().all(|i| i.crossfade_secs.is_none()));
        // 1280×704 in a 1280×720 project: filled, not letterboxed.
        assert_eq!(cut.items[0].fit, Some(Fit::Fill));
        assert_eq!(cut.preset.as_deref(), Some("720p24"));
        assert_eq!(cut.editor, Some(Format::Shotcut));
        assert_eq!(cut.normalize, Some(true));
        assert!(cut.items.iter().all(|i| i.gain_ranges.is_none()));
        assert!(notes.is_empty());
    }

    #[test]
    fn places_a_continued_clip_whole_and_a_fallback_one_without_its_first_frame() {
        let spec = fox_spec();
        let plan = plan_clips(&spec, &ltx_continue_model(), true, None);
        let mut clips: BTreeMap<String, ClipOnDisk> = plan
            .generated()
            .map(|i| {
                (
                    i.id.clone(),
                    ClipOnDisk {
                        file: format!("generated/{}.webm", i.id),
                        has_audio: true,
                        continued: false,
                    },
                )
            })
            .collect();
        clips.get_mut("snow-02").unwrap().continued = true;
        let (cut, _) = build_cut(&input(
            &spec,
            &plan,
            &clips,
            &NONE,
            Some(Format::Shotcut),
            vec![],
        ))
        .unwrap();
        // snow-02 is the new part alone; snow-03 fell back to a last-frame start.
        assert_eq!(
            cut.items[1].path.as_deref(),
            Some("ep1/generated/snow-02.webm")
        );
        assert_eq!(cut.items[1].in_frame, None);
        assert_eq!(cut.items[2].in_frame, Some(1));
    }

    #[test]
    fn mutes_each_clips_own_sound_over_its_whole_length_when_the_spec_drops_it() {
        let mut spec = fox_spec();
        spec.sound.clip_sound = false;
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let clips = all_made(&spec, true);
        let (cut, _) = build_cut(&input(&spec, &plan, &clips, &NONE, None, vec![])).unwrap();
        assert_eq!(
            cut.items[0].gain_ranges,
            Some(vec![RangeSpec {
                from_secs: 0.0,
                to_secs: 121.0 / 24.0,
                gain_db: -70.0
            }])
        );
    }

    #[test]
    fn says_when_the_clips_the_spec_wanted_the_sound_of_are_silent() {
        let spec = fox_spec();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let clips = all_made(&spec, false);
        let (_, notes) = build_cut(&input(&spec, &plan, &clips, &NONE, None, vec![])).unwrap();
        assert!(notes[0].contains("no sound of their own"));
    }

    fn snow_then_phone() -> SequenceSpec {
        SequenceSpec {
            sections: vec![
                Section::Generated(GeneratedSection {
                    id: "snow".into(),
                    prompt: "snow".into(),
                    seconds: 5.0,
                    ..Default::default()
                }),
                Section::Existing(ExistingSection {
                    id: "phone".into(),
                    path: "raw/phone.mp4".into(),
                    in_secs: Some(1.0),
                    ..Default::default()
                }),
            ],
            joins: vec![Join {
                kind: JoinKind::Crossfade,
                secs: Some(1.0),
                prompt: None,
            }],
            ..fox_spec()
        }
    }

    #[test]
    fn crossfades_into_the_next_section_and_places_existing_clips_and_sound() {
        let spec = snow_then_phone();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let existing = BTreeMap::from([(
            "raw/phone.mp4".to_string(),
            ExistingClip {
                secs: 9.0,
                width: Some(1080),
                height: Some(1920),
            },
        )]);
        let t = timeline(&spec, &plan, &existing);
        assert_eq!(
            t.sections["snow"],
            Span {
                start: 0.0,
                end: 121.0 / 24.0
            }
        );
        assert!((t.sections["phone"].start - (121.0 / 24.0 - 1.0)).abs() < 1e-9);
        let clips = all_made(&spec, true);
        let sound = vec![SoundPlaced {
            file: "music/piano.mp3".into(),
            at_secs: 0.0,
            lufs: -30.0,
        }];
        let (cut, _) = build_cut(&input(&spec, &plan, &clips, &existing, None, sound)).unwrap();
        assert_eq!(cut.items[1].path.as_deref(), Some("ep1/raw/phone.mp4"));
        assert_eq!(cut.items[1].in_secs, Some(1.0));
        assert_eq!(cut.items[1].crossfade_secs, Some(1.0));
        assert_eq!(cut.items[1].fit, Some(Fit::Fill));
        assert_eq!(
            cut.audio,
            Some(vec![CutAudioSpec {
                index: None,
                path: Some("ep1/music/piano.mp3".into()),
                at_secs: Some(0.0),
                in_secs: None,
                out_secs: None,
                lufs: Some(-30.0),
            }])
        );
    }

    #[test]
    fn writes_the_json_video_project_cut_takes() {
        let spec = snow_then_phone();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let existing = BTreeMap::from([(
            "raw/phone.mp4".to_string(),
            ExistingClip {
                secs: 9.0,
                width: Some(1280),
                height: Some(720),
            },
        )]);
        let mut clips = all_made(&spec, true);
        clips.get_mut("snow-01").unwrap().has_audio = true;
        let sound = vec![SoundPlaced {
            file: "music/piano.mp3".into(),
            at_secs: 0.0,
            lufs: -30.0,
        }];
        let (cut, _) = build_cut(&input(
            &spec,
            &plan,
            &clips,
            &existing,
            Some(Format::Kdenlive),
            sound,
        ))
        .unwrap();
        let json = serde_json::to_value(&cut).unwrap();
        assert_eq!(
            json,
            json!({
                "project": null,
                "editor": "kdenlive",
                "preset": "720p24",
                "intro": null,
                "outro": null,
                "items": [
                    {
                        "index": null, "path": "ep1/generated/snow-01.webm",
                        "inSecs": null, "outSecs": null, "inFrame": null, "outFrame": null,
                        "crossfadeSecs": null, "fit": { "mode": "fill" }, "gainRanges": null,
                        "holdAfterSecs": null, "speed": null
                    },
                    {
                        "index": null, "path": "ep1/raw/phone.mp4",
                        "inSecs": 1.0, "outSecs": null, "inFrame": null, "outFrame": null,
                        "crossfadeSecs": 1.0, "fit": null, "gainRanges": null,
                        "holdAfterSecs": null, "speed": null
                    }
                ],
                "audio": [{
                    "index": null, "path": "ep1/music/piano.mp3", "atSecs": 0.0,
                    "inSecs": null, "outSecs": null, "lufs": -30.0
                }],
                "crossfadeSecs": null,
                "normalize": true
            })
        );
        // A muted clip's gain range, and a frame count, as the app reads them.
        let item = CutItemSpec {
            in_frame: Some(1),
            gain_ranges: Some(vec![RangeSpec {
                from_secs: 0.0,
                to_secs: 5.0,
                gain_db: -70.0,
            }]),
            ..Default::default()
        };
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["inFrame"], json!(1));
        assert_eq!(
            json["gainRanges"],
            json!([{ "fromSecs": 0.0, "toSecs": 5.0, "gainDb": -70.0 }])
        );
        // The intro and outro are `true` or a path.
        let ends = CutSpec {
            intro: Some(EndClip::Settings(true)),
            outro: Some(EndClip::Path("outro.mp4".into())),
            ..Default::default()
        };
        let json = serde_json::to_value(&ends).unwrap();
        assert_eq!(json["intro"], json!(true));
        assert_eq!(json["outro"], json!("outro.mp4"));
    }

    #[test]
    fn refuses_to_assemble_a_clip_that_was_not_made() {
        let spec = fox_spec();
        let plan = plan_clips(&spec, &ltx_model(), true, None);
        let clips = BTreeMap::new();
        let e = build_cut(&input(&spec, &plan, &clips, &NONE, None, vec![])).unwrap_err();
        assert!(e.contains("Clip snow-01 was not made"));
    }

    // Speaking sections (`assemble.speaking.test.ts`).

    fn spoken(n: u32, secs: f64) -> LineSpeech {
        LineSpeech {
            file: format!("narration/host-line-0{n}.wav"),
            secs,
            hash: format!("h{n}"),
            silences: vec![],
        }
    }

    fn set_up() -> (SequenceSpec, ClipPlan, BTreeMap<String, ClipOnDisk>) {
        let mut spec = presenter_spec();
        for k in [0, 2] {
            if let Section::Generated(g) = &mut spec.sections[k] {
                g.seconds = 5.0;
            }
        }
        let speaking = Speaking {
            limits: s2v_10s(),
            speech: Some(BTreeMap::from([
                ("l1".to_string(), spoken(1, 4.0)),
                ("l2".to_string(), spoken(2, 6.0)),
                ("l3".to_string(), spoken(3, 9.0)),
            ])),
        };
        let plan = plan_clips(&spec, &ltx_model(), true, Some(&speaking));
        let clips = plan
            .items
            .iter()
            .map(|i| {
                (
                    i.id().to_string(),
                    ClipOnDisk {
                        file: format!("generated/{}.webm", i.id()),
                        has_audio: true,
                        continued: false,
                    },
                )
            })
            .collect();
        (spec, plan, clips)
    }

    #[test]
    fn cuts_each_window_to_its_speech_mutes_its_own_sound_and_places_the_speech_under_it() {
        let (spec, plan, clips) = set_up();
        let placed = timeline(&spec, &plan, &NONE);
        let at = |id: &str| placed.items.iter().find(|i| i.id == id).unwrap().clone();
        // Snow is one 5 s clip at 24 fps; then the host's [4 + 6] and [9].
        assert_eq!(at("host-01").secs, 10.0);
        assert_eq!(at("host-01").crossfade, 0.0);
        assert!((at("host-02").start - (at("host-01").start + 10.0)).abs() < 1e-9);
        let sound = speech_placed(&spec, &plan, &NONE);
        assert_eq!(
            sound,
            vec![
                SoundPlaced {
                    file: "narration/host-win-01.wav".into(),
                    at_secs: at("host-01").start,
                    lufs: -14.0
                },
                SoundPlaced {
                    file: "narration/host-win-02.wav".into(),
                    at_secs: at("host-02").start,
                    lufs: -14.0
                },
            ]
        );
        let (cut, _) = build_cut(&input(&spec, &plan, &clips, &NONE, None, sound)).unwrap();
        let k = plan.items.iter().position(|i| i.id() == "host-02").unwrap();
        assert_eq!(
            cut.items[k].path.as_deref(),
            Some("ep1/generated/host-02.webm")
        );
        assert_eq!(cut.items[k].out_frame, Some(9 * 16 - 1));
        let gains = cut.items[k].gain_ranges.as_ref().unwrap();
        assert_eq!((gains[0].from_secs, gains[0].gain_db), (0.0, -70.0));
        assert!(cut
            .audio
            .unwrap()
            .iter()
            .any(|a| a.path.as_deref() == Some("ep1/narration/host-win-02.wav")));
    }

    #[test]
    fn crossfades_between_windows_when_the_section_asks() {
        let (mut spec, plan, _) = set_up();
        if let Section::Speaking(host) = &mut spec.sections[1] {
            host.window_join = Some(WindowJoin::Crossfade);
        }
        let placed = timeline(&spec, &plan, &NONE).items;
        let fade = |id: &str| placed.iter().find(|i| i.id == id).unwrap().crossfade;
        assert_eq!(fade("host-02"), 0.3);
        assert_eq!(fade("host-01"), 0.0);
    }

    #[test]
    fn puts_music_under_a_speaking_section_at_minus_30_lufs() {
        let (mut spec, _, _) = set_up();
        spec.sound.narration = vec![];
        spec.sound.clip_sound = false;
        let placed = place_sound(
            &spec,
            &SoundMade {
                beds: vec![BedMade {
                    id: "bed".into(),
                    file: "music/bed.mp3".into(),
                    start: 0.0,
                    secs: 30.0,
                }],
                lines: vec![],
                made: 1,
            },
        );
        assert_eq!(
            placed,
            vec![SoundPlaced {
                file: "music/bed.mp3".into(),
                at_secs: 0.0,
                lufs: -30.0
            }]
        );
    }
}
