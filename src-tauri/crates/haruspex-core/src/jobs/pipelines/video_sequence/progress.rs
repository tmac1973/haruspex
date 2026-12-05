//! What a sequence run has done, kept in the episode folder
//! (`.haruspex/sequence-progress.json`) so a run that stopped carries on from
//! the next missing piece.
//!
//! Every entry keeps the key of what made it: a clip's key covers its plan
//! item and the key of what it starts from, so changing one clip's prompt
//! resets it and every clip chained after it, and nothing else. A keyframe's
//! key covers the style and its section's prompt.
//!
//! Ports `src/lib/sequence/spec/progress.ts`. The file is shared with the
//! window's job, so its keys are the TS object's, and every hash is the one
//! the TS computes: a run can stop in one and carry on in the other.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::plan::{ClipPlan, EndRef, PlanItem, StartRef};
use super::speaking::Silence;
use super::spec::{MusicBed, Section, SequenceSpec};
use crate::job_video::{HeldSpeech, VideoJobHandle};
use crate::jobs::specs::assets::js_number_string;

/// Where one piece of the run stands (`StepStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Failed,
}

/// What the clip check said of a clip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipCheck {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// One clip of the plan (`ClipProgress`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipProgress {
    pub key: String,
    pub status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<VideoJobHandle>,
    /// The clip, relative to the episode folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// The clip has a sound track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_audio: Option<bool>,
    /// How long it took to make, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<ClipCheck>,
    /// It continued the clip before it: the file is its new part alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continued: Option<bool>,
    /// The server keeps its latent for the clip that continues it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<VideoJobHandle>,
    /// What its last second says, when the server reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<HeldSpeech>,
}

impl ClipProgress {
    /// A clip at `status` under `key`, with nothing else known.
    pub fn new(key: impl Into<String>, status: StepStatus) -> Self {
        Self {
            key: key.into(),
            status,
            handle: None,
            file: None,
            seed: None,
            has_audio: None,
            secs: None,
            check: None,
            continued: None,
            kept: None,
            held: None,
        }
    }
}

/// A keyframe, music bed or narration line (`FileProgress`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileProgress {
    pub key: String,
    pub status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// A speaking section's line as spoken, kept so a re-run speaks it only when
/// it changed (`LineProgress`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LineProgress {
    /// Relative to the episode folder.
    pub file: String,
    pub secs: f64,
    /// The WAV's hash.
    pub hash: String,
    pub text: String,
    pub voice: String,
    /// Its pauses, in its own seconds.
    pub silences: Vec<Silence>,
}

/// A speaking window's WAV, and the key of the parts it was joined from
/// (`WindowProgress`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowProgress {
    pub file: String,
    pub parts_key: String,
}

/// The progress file (`SequenceProgress`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SequenceProgress {
    pub spec_hash: String,
    pub clips: BTreeMap<String, ClipProgress>,
    pub keyframes: BTreeMap<String, FileProgress>,
    pub music: BTreeMap<String, FileProgress>,
    pub narration: BTreeMap<String, FileProgress>,
    /// Speaking sections' lines, by line id; absent from files before them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech: Option<BTreeMap<String, LineProgress>>,
    /// Speaking windows' WAVs, by window id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<BTreeMap<String, WindowProgress>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<String>,
}

/// JSON with every object's keys in order, so equal values give equal text
/// (`stableJson`). Numbers are written as JavaScript writes them (`8`, not
/// `8.0`), so a hash of it is the TS hash.
pub fn stable_json(v: &Value) -> String {
    match v {
        Value::Array(items) => {
            let inner: Vec<String> = items.iter().map(stable_json).collect();
            format!("[{}]", inner.join(","))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            let inner: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", Value::String(k.clone()), stable_json(&map[k])))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() => js_number_string(f),
            _ => n.to_string(),
        },
        _ => v.to_string(),
    }
}

/// A short hash of `text`: two FNV-1a passes over its UTF-16 code units,
/// 16 hex digits (the inside of `hashOf`).
pub fn hash_text(text: &str) -> String {
    let mut a: u32 = 0x811c_9dc5;
    let mut b: u32 = 0x0100_0193 ^ 0x5bd1_e995;
    for c in text.encode_utf16() {
        let c = u32::from(c);
        a = (a ^ c).wrapping_mul(0x0100_0193);
        b = (b ^ c).wrapping_mul(0x5bd1_e995) ^ (b >> 15);
    }
    format!("{a:08x}{b:08x}")
}

/// A short hash of a value's stable JSON (`hashOf`).
pub fn hash_of<T: Serialize + ?Sized>(v: &T) -> String {
    let value = serde_json::to_value(v).unwrap_or(Value::Null);
    hash_text(&stable_json(&value))
}

/// A fresh progress for the spec whose hash is `spec_hash`
/// (`emptyProgress`).
pub fn empty_progress(spec_hash: impl Into<String>) -> SequenceProgress {
    SequenceProgress {
        spec_hash: spec_hash.into(),
        clips: BTreeMap::new(),
        keyframes: BTreeMap::new(),
        music: BTreeMap::new(),
        narration: BTreeMap::new(),
        speech: None,
        windows: None,
        project: None,
        render: None,
    }
}

/// Each section's keyframe key, and each speaking section's portrait key
/// (its own picture's path, or the portrait drawn for it) (`keyframeKeys`).
fn keyframe_keys(spec: &SequenceSpec) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for s in &spec.sections {
        match s {
            Section::Speaking(sp) => {
                let key = match &sp.portrait {
                    Some(portrait) => hash_of(&json!({ "portrait": portrait })),
                    None => hash_of(&json!({
                        "style": spec.style,
                        "portrait": sp.portrait_prompt.as_deref().unwrap_or(&sp.prompt),
                    })),
                };
                out.insert(sp.id.clone(), key);
            }
            Section::Generated(g) if g.start_image.is_none() => {
                let key = hash_of(&json!({
                    "style": spec.style,
                    "prompt": g.keyframe_prompt.as_deref().unwrap_or(&g.prompt),
                }));
                out.insert(g.id.clone(), key);
            }
            _ => {}
        }
    }
    out
}

/// The key of a window's parts: which lines, which takes of them, which
/// stretches (`partsKey`).
pub fn parts_key<T: Serialize + ?Sized>(parts: &T) -> String {
    hash_of(parts)
}

/// A music bed's key (`musicKey`): the bed and how long the sections under
/// it are, so a section that gets longer or shorter makes its music again.
/// Only how long they are: a new prompt doesn't change the music.
fn music_key(spec: &SequenceSpec, bed: &MusicBed) -> String {
    // Written by hand: the TS hashes `[path, in_secs, out_secs]` with the
    // missing ends as `undefined`, which its stable JSON writes as nothing.
    let num = |n: Option<f64>| n.map(js_number_string).unwrap_or_default();
    let lengths: Vec<String> = bed
        .sections
        .iter()
        .map(|id| match spec.sections.iter().find(|s| s.id() == id) {
            None => "null".to_string(),
            Some(Section::Generated(g)) => js_number_string(g.seconds),
            Some(Section::Speaking(sp)) => {
                let texts: Vec<&str> = sp.lines.iter().map(|l| l.text.as_str()).collect();
                stable_json(&json!(texts))
            }
            Some(Section::Existing(e)) => format!(
                "[{},{},{}]",
                Value::String(e.path.clone()),
                num(e.in_secs),
                num(e.out_secs)
            ),
        })
        .collect();
    let bed = stable_json(&serde_json::to_value(bed).unwrap_or(Value::Null));
    hash_text(&format!(
        "{{\"bed\":{bed},\"lengths\":[{}]}}",
        lengths.join(",")
    ))
}

/// A re-anchor still's id in the progress file (`reanchorId`).
pub fn reanchor_id(section: &str, n: u32) -> String {
    format!("{section}-r{n}")
}

/// An existing clip's first-frame still's id in the progress file
/// (`firstFrameId`).
pub fn first_frame_id(section: &str) -> String {
    format!("{section}-first")
}

/// Every still's key (`stillKeys`): each section's keyframe, each re-anchor
/// (which follows its section's keyframe), and the first frame of each
/// existing clip a transition ends on.
pub fn still_keys(spec: &SequenceSpec, plan: &ClipPlan) -> BTreeMap<String, String> {
    let mut out = keyframe_keys(spec);
    for item in plan.generated() {
        match &item.end {
            Some(EndRef::Reanchor { section, n }) => {
                if let Some(base) = out.get(section).cloned() {
                    out.insert(
                        reanchor_id(section, *n),
                        hash_of(&json!({ "base": base, "n": n, "prompt": item.prompt })),
                    );
                }
            }
            Some(EndRef::FirstFrameOf { id }) => {
                if let Some(PlanItem::Existing(clip)) = plan.items.iter().find(|i| i.id() == id) {
                    out.insert(
                        first_frame_id(&clip.section),
                        hash_of(&json!({ "path": clip.path, "in": clip.in_secs.unwrap_or(0.0) })),
                    );
                }
            }
            _ => {}
        }
    }
    out
}

/// What a start or end picture is keyed by (`refKey` in `itemKeys`).
enum Ref<'a> {
    Start(&'a StartRef),
    End(&'a EndRef),
}

fn ref_key(
    r: Option<Ref<'_>>,
    kf: &BTreeMap<String, String>,
    keys: &BTreeMap<String, String>,
) -> Option<String> {
    match r? {
        Ref::Start(StartRef::Keyframe { section } | StartRef::Portrait { section })
        | Ref::End(EndRef::Reanchor { section, .. }) => kf.get(section).cloned(),
        Ref::Start(StartRef::LastFrameOf { id }) | Ref::End(EndRef::FirstFrameOf { id }) => {
            keys.get(id).cloned()
        }
        Ref::End(EndRef::StartOf { start }) => ref_key(Some(Ref::Start(start)), kf, keys),
        Ref::Start(StartRef::UserImage { .. } | StartRef::Text) => None,
    }
}

/// Each plan item's key, chained through what it starts and ends on
/// (`itemKeys`).
pub fn item_keys(spec: &SequenceSpec, plan: &ClipPlan) -> BTreeMap<String, String> {
    let kf = keyframe_keys(spec);
    let mut keys: BTreeMap<String, String> = BTreeMap::new();
    let size = [plan.width, plan.height, plan.fps];
    let key_of = |item: &PlanItem, keys: &BTreeMap<String, String>| {
        let (from, to) = match item {
            PlanItem::Generate(g) => (
                ref_key(Some(Ref::Start(&g.start)), &kf, keys),
                ref_key(g.end.as_ref().map(Ref::End), &kf, keys),
            ),
            PlanItem::Existing(_) => (None, None),
        };
        hash_of(&json!({ "item": item, "size": size, "from": from, "to": to }))
    };
    // Items come in order, except a transition, which ends on the clip after it.
    let mut later: Vec<&PlanItem> = Vec::new();
    for item in &plan.items {
        if let PlanItem::Generate(g) = item {
            if matches!(g.end, Some(EndRef::FirstFrameOf { .. })) {
                later.push(item);
                continue;
            }
        }
        let key = key_of(item, &keys);
        keys.insert(item.id().to_string(), key);
    }
    for item in later {
        let key = key_of(item, &keys);
        keys.insert(item.id().to_string(), key);
    }
    keys
}

/// Done work in `old` whose key is still the one in `keys` (`keep`).
fn keep<T: Clone>(
    old: &BTreeMap<String, T>,
    keys: &BTreeMap<String, String>,
    done: impl Fn(&T, &str) -> bool,
) -> BTreeMap<String, T> {
    keys.iter()
        .filter_map(|(id, key)| {
            let was = old.get(id)?;
            done(was, key).then(|| (id.clone(), was.clone()))
        })
        .collect()
}

fn clip_done(c: &ClipProgress, key: &str) -> bool {
    c.key == key && c.status == StepStatus::Done
}

fn file_done(f: &FileProgress, key: &str) -> bool {
    f.key == key && f.status == StepStatus::Done
}

/// The key each piece of the run is made under, for a stage to record
/// (`progressKeys`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgressKeys {
    pub clips: BTreeMap<String, String>,
    pub keyframes: BTreeMap<String, String>,
    pub music: BTreeMap<String, String>,
    pub narration: BTreeMap<String, String>,
}

fn music_keys(spec: &SequenceSpec) -> BTreeMap<String, String> {
    spec.sound
        .music
        .iter()
        .map(|m| (m.id.clone(), music_key(spec, m)))
        .collect()
}

fn narration_keys(spec: &SequenceSpec) -> BTreeMap<String, String> {
    spec.sound
        .narration
        .iter()
        .enumerate()
        .map(|(i, n)| (format!("{}-{}", n.section, i + 1), hash_of(n)))
        .collect()
}

/// The key each piece of the run is made under, for a stage to record
/// (`progressKeys`).
pub fn progress_keys(spec: &SequenceSpec, plan: &ClipPlan) -> ProgressKeys {
    ProgressKeys {
        clips: item_keys(spec, plan),
        keyframes: still_keys(spec, plan),
        music: music_keys(spec),
        narration: narration_keys(spec),
    }
}

/// The progress for `spec`, from what an earlier run left
/// (`mergeProgress`): done work whose key still matches is kept, everything
/// else starts again. A spec that is the same keeps everything as it was.
pub fn merge_progress(
    old: Option<SequenceProgress>,
    spec: &SequenceSpec,
    plan: &ClipPlan,
) -> SequenceProgress {
    let spec_hash = hash_of(spec);
    let Some(old) = old else {
        return empty_progress(spec_hash);
    };
    if old.spec_hash == spec_hash {
        return old;
    }
    let mut fresh = empty_progress(spec_hash);
    // Spoken lines and joined windows are checked against what they were made from when used.
    fresh.speech = old.speech;
    fresh.windows = old.windows;
    fresh.clips = keep(&old.clips, &item_keys(spec, plan), clip_done);
    fresh.keyframes = keep(&old.keyframes, &still_keys(spec, plan), file_done);
    fresh.music = keep(&old.music, &music_keys(spec), file_done);
    fresh.narration = keep(&old.narration, &narration_keys(spec), file_done);
    fresh
}

#[cfg(test)]
mod tests {
    use super::super::plan::plan_clips;
    use super::super::test_specs::{fox_spec, ltx_model};
    use super::*;

    fn generated(spec: &mut SequenceSpec, k: usize) -> &mut super::super::spec::GeneratedSection {
        match &mut spec.sections[k] {
            Section::Generated(g) => g,
            _ => panic!("not generated"),
        }
    }

    fn plan(spec: &SequenceSpec) -> ClipPlan {
        plan_clips(spec, &ltx_model(), true, None)
    }

    /// A run that finished everything for `spec`.
    fn finished(spec: &SequenceSpec) -> SequenceProgress {
        let keys = progress_keys(spec, &plan(spec));
        let done = |k: &BTreeMap<String, String>| -> BTreeMap<String, FileProgress> {
            k.iter()
                .map(|(id, key)| {
                    let f = FileProgress {
                        key: key.clone(),
                        status: StepStatus::Done,
                        file: Some(id.clone()),
                    };
                    (id.clone(), f)
                })
                .collect()
        };
        let clips = keys
            .clips
            .iter()
            .map(|(id, key)| {
                let mut c = ClipProgress::new(key.clone(), StepStatus::Done);
                c.file = Some(id.clone());
                (id.clone(), c)
            })
            .collect();
        SequenceProgress {
            clips,
            keyframes: done(&keys.keyframes),
            music: done(&keys.music),
            project: Some("ep1.mlt".into()),
            render: Some("renders/ep1.mp4".into()),
            ..empty_progress(hash_of(spec))
        }
    }

    #[test]
    fn keeps_everything_for_the_same_spec() {
        let old = finished(&fox_spec());
        let merged = merge_progress(Some(old.clone()), &fox_spec(), &plan(&fox_spec()));
        assert_eq!(merged, old);
    }

    #[test]
    fn keeps_section_1s_clips_when_section_2s_prompt_changes_and_resets_section_2() {
        let old = finished(&fox_spec());
        let mut spec = fox_spec();
        generated(&mut spec, 1).prompt = "a fox in an autumn forest".into();
        let merged = merge_progress(Some(old), &spec, &plan(&spec));
        let kept: Vec<&String> = merged.clips.keys().collect();
        assert_eq!(kept.iter().filter(|id| id.starts_with("snow-")).count(), 12);
        assert!(!kept.iter().any(|id| id.starts_with("forest-")));
        // The transition ends on the forest's keyframe, which changed too.
        assert!(!merged.clips.contains_key("join-1"));
        // The snow keyframe and its re-anchors stay; the forest's go.
        let stills: Vec<&str> = merged.keyframes.keys().map(String::as_str).collect();
        assert_eq!(stills, ["snow", "snow-r12", "snow-r6"]);
        assert!(merged.music.contains_key("piano"));
        assert_eq!(merged.project, None);
    }

    #[test]
    fn resets_every_clip_chained_after_a_changed_one() {
        let old = finished(&fox_spec());
        let mut spec = fox_spec();
        generated(&mut spec, 0).seconds = 58.0;
        let merged = merge_progress(Some(old), &spec, &plan(&spec));
        let snow = merged
            .clips
            .keys()
            .filter(|id| id.starts_with("snow-"))
            .count();
        // Only the last snow clip got shorter; it and what continues from it start again.
        assert_eq!(snow, 11);
        assert!(!merged.clips.contains_key("join-1"));
        assert!(merged.clips.contains_key("forest-01"));
    }

    #[test]
    fn starts_afresh_with_nothing_to_go_on() {
        let spec = fox_spec();
        let merged = merge_progress(None, &spec, &plan(&spec));
        assert_eq!(merged, empty_progress(hash_of(&spec)));
        assert_eq!(
            serde_json::to_value(&merged).unwrap(),
            json!({
                "specHash": hash_of(&spec), "clips": {}, "keyframes": {},
                "music": {}, "narration": {}
            })
        );
    }

    #[test]
    fn ignores_key_order_and_missing_fields() {
        assert_eq!(
            stable_json(&json!({ "b": 1, "a": [2, { "c": 3 }] })),
            r#"{"a":[2,{"c":3}],"b":1}"#
        );
        assert_eq!(
            hash_of(&json!({ "a": 1, "b": 2 })),
            hash_of(&json!({ "b": 2, "a": 1 }))
        );
        assert_ne!(hash_of(&json!({ "a": 1 })), hash_of(&json!({ "a": 2 })));
        let h = hash_of("x");
        assert_eq!(h.len(), 16);
        assert!(h
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    }

    #[test]
    fn makes_the_music_again_when_a_section_under_it_changes_length_not_its_prompt() {
        let old = finished(&fox_spec());
        let mut longer = fox_spec();
        generated(&mut longer, 1).seconds = 90.0;
        let merged = merge_progress(Some(old.clone()), &longer, &plan(&longer));
        assert!(!merged.music.contains_key("piano"));
        let mut reworded = fox_spec();
        generated(&mut reworded, 1).prompt = "a fox among ferns".into();
        let merged = merge_progress(Some(old), &reworded, &plan(&reworded));
        assert!(merged.music.contains_key("piano"));
    }

    #[test]
    fn writes_numbers_as_javascript_does() {
        // Whole floats as integers, as `JSON.stringify` writes them.
        assert_eq!(
            stable_json(&json!({ "s": 60.0, "h": 0.5, "z": -0.0 })),
            r#"{"h":0.5,"s":60,"z":0}"#
        );
    }

    fn keys_json(k: &ProgressKeys) -> Value {
        json!({
            "clips": k.clips, "keyframes": k.keyframes,
            "music": k.music, "narration": k.narration,
        })
    }

    /// Every hash as the TS computes it, from `fixtures/ts-progress-keys.json`:
    /// the output of a script that ran these same cases through the TS
    /// `hashOf`, `planClips` and `progressKeys` in Node.
    #[test]
    fn hashes_and_keys_are_the_ts_ones() {
        use super::super::speaking::{LineSpeech, Silence, Speaking};
        use super::super::spec::{ExistingSection, Fit, Join, JoinKind, Narration};
        use super::super::test_specs::{ltx_continue_model, presenter_spec, s2v_10s};
        let ts: Value =
            serde_json::from_str(include_str!("fixtures/ts-progress-keys.json")).unwrap();
        assert_eq!(ts["empty"], hash_of(""));
        assert_eq!(ts["x"], hash_of("x"));
        let fox = fox_spec();
        assert_eq!(ts["fox"], hash_of(&fox));
        assert_eq!(ts["foxKeys"], keys_json(&progress_keys(&fox, &plan(&fox))));
        let cont = plan_clips(&fox, &ltx_continue_model(), false, None);
        assert_eq!(ts["foxContinue"], json!(item_keys(&fox, &cont)));

        let mut p = presenter_spec();
        p.joins[0] = Join {
            kind: JoinKind::Transition,
            secs: None,
            prompt: None,
        };
        generated(&mut p, 0).seed = Some(5);
        generated(&mut p, 0).negative_prompt = Some("blur".into());
        let line = |file: &str, secs: f64, hash: &str, silences: Vec<Silence>| LineSpeech {
            file: file.into(),
            secs,
            hash: hash.into(),
            silences,
        };
        let speech = BTreeMap::from([
            ("l1".to_string(), line("a.wav", 4.0, "ha", vec![])),
            (
                "l2".to_string(),
                line(
                    "b.wav",
                    6.5,
                    "hb",
                    vec![Silence {
                        start: 2.25,
                        end: 2.5,
                    }],
                ),
            ),
            (
                "l3".to_string(),
                line(
                    "c.wav",
                    14.0,
                    "hc",
                    vec![Silence {
                        start: 6.0,
                        end: 6.5,
                    }],
                ),
            ),
        ]);
        let pres = |speech: Option<BTreeMap<String, LineSpeech>>| {
            let speaking = Speaking {
                limits: s2v_10s(),
                speech,
            };
            keys_json(&progress_keys(
                &p,
                &plan_clips(&p, &ltx_model(), true, Some(&speaking)),
            ))
        };
        assert_eq!(ts["presSpoken"], pres(Some(speech)));
        assert_eq!(ts["presEst"], pres(None));
        assert_eq!(ts["presHash"], hash_of(&p));

        let mut e = fox_spec();
        e.sections.push(Section::Existing(ExistingSection {
            id: "phone".into(),
            path: "raw/phone.mp4".into(),
            in_secs: Some(2.5),
            out_secs: None,
            fit: Some(Fit::Crop {
                x: 0.0,
                y: 0.25,
                w: 0.5,
                h: 1.0,
            }),
        }));
        e.joins.push(Join {
            kind: JoinKind::Transition,
            secs: Some(1.5),
            prompt: None,
        });
        e.sound.music.push(MusicBed {
            id: "end".into(),
            sections: vec!["forest".into(), "phone".into(), "gone".into()],
            caption: "drums".into(),
            lufs: Some(-20.5),
        });
        e.sound.narration.push(Narration {
            section: "snow".into(),
            at_secs: 1.5,
            text: "Winter \u{201c}\u{e9}\u{201d} \n.".into(),
            voice: Some("Tim".into()),
        });
        let plan_e = plan_clips(&e, &ltx_model(), false, None);
        assert_eq!(ts["existing"], keys_json(&progress_keys(&e, &plan_e)));
        assert_eq!(ts["existingHash"], hash_of(&e));
    }

    #[test]
    fn the_progress_file_has_the_ts_keys() {
        let file = json!({
            "specHash": "abc",
            "clips": {
                "snow-01": {
                    "key": "k", "status": "done", "file": "generated/snow-01.mp4",
                    "seed": 7, "hasAudio": true, "secs": 41.5,
                    "check": { "ok": false, "problem": "frozen" },
                    "continued": true,
                    "handle": { "backend": "toolchest", "baseUrl": "http://x", "id": "j1",
                        "model": "ltx", "keyId": "", "entryId": "e1" },
                    "held": { "kind": "words", "text": "near the fountain." }
                }
            },
            "keyframes": { "snow": { "key": "k2", "status": "running" } },
            "music": {}, "narration": {},
            "speech": { "l1": { "file": "narration/host-line-01.wav", "secs": 2.5,
                "hash": "h", "text": "Hi.", "voice": "Tim",
                "silences": [{ "start": 1.5, "end": 1.75 }] } },
            "windows": { "host-01": { "file": "narration/host-win-01.wav", "parts_key": "p" } },
            "project": "ep1.mlt"
        });
        let progress: SequenceProgress = serde_json::from_value(file.clone()).unwrap();
        assert_eq!(progress.clips["snow-01"].has_audio, Some(true));
        assert_eq!(serde_json::to_value(&progress).unwrap(), file);
    }
}
