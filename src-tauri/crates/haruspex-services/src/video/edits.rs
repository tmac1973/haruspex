//! A clip's speech edit list, as the transcript viewer writes it
//! (`src/lib/video/edits.ts`), and the project changes one edit makes
//! (`applyEdits.ts`, `fitCut.ts`): for `video_speech_edits` with no window.
//!
//! The list is kept as the JSON object it was read as, so what this side
//! doesn't read survives a save; the edits are read from it for placing.

use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::format::SummaryItem;
use super::project::{HoldEnd, ProjectOp};
use super::silence::SilenceRange;
use super::transcribe::Transcript;

/// Where edit lists are kept, under an episode folder.
const MARK: &str = "/.haruspex/edits/";

/// How far a cut reaches past its words, so no breath or click is left.
pub const CUT_PAD_SECS: f64 = 0.03;

/// How far a cut can reach into the words beside it, on a clip playing at
/// `speed`: its padding and the whole frame its end is rounded out to, and at
/// another speed the clip's own frames, which are that many times as long.
fn edge_slack(speed: f64) -> f64 {
    // A frame at 24 fps, the slowest preset.
    const FRAME_SECS: f64 = 0.042;
    let warped = if speed == 1.0 { 0.0 } else { speed };
    CUT_PAD_SECS + FRAME_SECS * (1.0 + warped)
}

/// Within these, span ÷ take is close enough to fit by changing the pace.
pub const FIT_RANGE: (f64, f64) = (0.85, 1.25);

/// One edit: words struck out, or retyped to say something else.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Edit {
    Cut {
        id: String,
        from: f64,
        to: f64,
        /// The words cut, as said.
        #[serde(default)]
        words: String,
    },
    Replace {
        id: String,
        from: f64,
        to: f64,
        #[serde(default)]
        old: String,
        #[serde(default)]
        new: String,
        #[serde(default = "auto")]
        mode: String,
        #[serde(default)]
        voice: Option<String>,
    },
}

fn auto() -> String {
    "auto".into()
}

impl Edit {
    pub fn id(&self) -> &str {
        match self {
            Edit::Cut { id, .. } | Edit::Replace { id, .. } => id,
        }
    }

    fn span(&self) -> (f64, f64) {
        match self {
            Edit::Cut { from, to, .. } | Edit::Replace { from, to, .. } => (*from, *to),
        }
    }
}

/// An edit list: the object as read, and its edits.
#[derive(Clone, Debug)]
pub struct SpeechEdits {
    raw: Map<String, Value>,
    pub edits: Vec<Edit>,
}

impl SpeechEdits {
    /// The list in a file's text, or `None` when it isn't one (`parseEdits`).
    pub fn parse(text: &str) -> Option<SpeechEdits> {
        let raw: Map<String, Value> = serde_json::from_str(text).ok()?;
        if raw.get("version").and_then(Value::as_f64) != Some(1.0)
            || !raw.get("clip").is_some_and(Value::is_string)
        {
            return None;
        }
        let edits = raw
            .get("edits")?
            .as_array()?
            .iter()
            .filter_map(|e| serde_json::from_value(e.clone()).ok())
            .collect();
        Some(SpeechEdits { raw, edits })
    }

    /// The clip, relative to the episode folder.
    pub fn clip(&self) -> &str {
        self.raw.get("clip").and_then(Value::as_str).unwrap_or("")
    }

    pub fn transcript_hash(&self) -> String {
        match self.raw.get("transcript_hash") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        }
    }

    pub fn voice(&self) -> Option<&str> {
        self.raw
            .get("voice")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
    }

    pub fn set_voice(&mut self, voice: &str) {
        self.raw.insert("voice".into(), Value::String(voice.into()));
    }

    /// Ids of edits already applied.
    pub fn done(&self) -> Vec<String> {
        self.raw
            .get("done")
            .and_then(Value::as_array)
            .map(|d| {
                d.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Mark `ids` done, keeping the order and each once.
    pub fn mark_done(&mut self, ids: &[String]) {
        let mut done = self.done();
        for id in ids {
            if !done.contains(id) {
                done.push(id.clone());
            }
        }
        self.raw.insert(
            "done".into(),
            Value::Array(done.into_iter().map(Value::String).collect()),
        );
    }

    /// The list as the viewer writes it: tab-indented JSON and a newline.
    pub fn to_text(&self) -> String {
        use serde::Serialize;
        let mut out = Vec::new();
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b"\t");
        let mut ser = serde_json::Serializer::with_formatter(&mut out, formatter);
        let _ = Value::Object(self.raw.clone()).serialize(&mut ser);
        let mut text = String::from_utf8(out).unwrap_or_default();
        text.push('\n');
        text
    }
}

/// The episode folder (relative to the working folder) whose list `path`
/// is, or `None` when it is not in one's `.haruspex/edits/` (`episodeOf`).
pub fn episode_of(path: &str) -> Option<String> {
    let p = format!("/{}", path.replace('\\', "/").trim_start_matches('/'));
    let at = p.find(MARK)?;
    Some(p.get(1..at).unwrap_or("").to_string())
}

/// A number as JavaScript's `JSON.stringify` writes it.
fn js_number(n: f64) -> String {
    if !n.is_finite() {
        return "null".into();
    }
    if n == n.trunc() && n.abs() < 1e21 {
        return format!("{}", n as i64);
    }
    let abs = n.abs();
    if abs >= 1e-6 {
        return format!("{n}");
    }
    // JavaScript writes tiny numbers with an exponent: 1e-7, 1.5e-7.
    let text = format!("{n:e}");
    match text.split_once('e') {
        Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
        _ => text,
    }
}

/// The SHA-256 of the transcript's words (text, start, end) as JSON, in hex
/// (`transcriptHash`): what an edit list says it was made on.
pub fn transcript_hash(t: &Transcript) -> String {
    let words: Vec<String> = t
        .segments
        .iter()
        .flat_map(|s| s.words.iter())
        .map(|w| {
            format!(
                "[{},{},{}]",
                serde_json::to_string(&w.text).unwrap_or_default(),
                js_number(w.start),
                js_number(w.end)
            )
        })
        .collect();
    let json = format!("[{}]", words.join(","));
    Sha256::digest(json.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Where an edit sits in the project now.
#[derive(Clone, Debug, PartialEq)]
pub enum Mapped {
    Placed(Placed),
    Problem { edit: Edit, problem: String },
}

impl Mapped {
    pub fn edit(&self) -> &Edit {
        match self {
            Mapped::Placed(p) => &p.edit,
            Mapped::Problem { edit, .. } => edit,
        }
    }
}

/// An edit on the main track.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub edit: Edit,
    /// The main-track clip that plays it, from 1.
    pub index: u32,
    /// In the clip's own time.
    pub clip_from: f64,
    pub clip_to: f64,
    /// In the cut's time.
    pub cut_from: f64,
    pub cut_to: f64,
    /// How long it lasts in the cut.
    pub secs: f64,
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.replace('\\', "/");
        s.strip_prefix("./").map(String::from).unwrap_or(s)
    };
    norm(a) == norm(b)
}

/// Each edit not done yet, on the project's main track: the clip of `clip`
/// (relative to the working folder) that plays all of it. One that two
/// pieces share, or that is cut out already, is a problem, said so
/// (`mapEdits`).
pub fn map_edits(edits: &SpeechEdits, clip: &str, items: &[SummaryItem]) -> Vec<Mapped> {
    let pieces: Vec<&SummaryItem> = items.iter().filter(|i| same_path(&i.path, clip)).collect();
    let done = edits.done();
    edits
        .edits
        .iter()
        .filter(|e| !done.iter().any(|d| d == e.id()))
        .map(|edit| {
            let (from, to) = edit.span();
            let holds = pieces.iter().find(|p| {
                let left = to.min(p.source_out_secs) - from.max(p.source_in_secs);
                let slack = edge_slack(p.speed);
                p.source_in_secs <= from + slack
                    && to <= p.source_out_secs + slack
                    // A word short enough to fit in the slack can be gone.
                    && left >= (to - from) / 2.0
            });
            if let Some(p) = holds {
                let clip_from = from.max(p.source_in_secs);
                let clip_to = to.min(p.source_out_secs);
                let cut = |t: f64| p.start_secs + (t - p.source_in_secs) / p.speed;
                return Mapped::Placed(Placed {
                    edit: edit.clone(),
                    index: p.index,
                    clip_from,
                    clip_to,
                    cut_from: cut(clip_from),
                    cut_to: cut(clip_to),
                    secs: (clip_to - clip_from) / p.speed,
                });
            }
            let touched: Vec<u32> = pieces
                .iter()
                .filter(|p| p.source_in_secs < to && from < p.source_out_secs)
                .map(|p| p.index)
                .collect();
            let problem = if pieces.is_empty() {
                format!("{clip} is not on the project's main track.")
            } else if touched.len() > 1 {
                let list: Vec<String> = touched.iter().map(u32::to_string).collect();
                format!(
                    "It spans clips {}; edit each part in the viewer apart.",
                    list.join(" and ")
                )
            } else if let Some(i) = touched.first() {
                format!("Part of it is cut out of clip {i} already.")
            } else {
                "Those words are cut out of the project already.".into()
            };
            Mapped::Problem {
                edit: edit.clone(),
                problem,
            }
        })
        .collect()
}

/// How a replacement take fills the gap left by the words it replaces
/// (`ReplacementPlan`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plan {
    /// Play the take this many times as fast.
    Fit { speed: f64 },
    /// Cut this much of the gap's spare tail out.
    Trim { secs: f64 },
    /// Hold the frame at the gap's end this long.
    Hold { secs: f64 },
}

/// `planReplacement`: close to the gap's length the take is fitted; further
/// off the picture changes instead.
pub fn plan_replacement(span_secs: f64, take_secs: f64, mode: &str) -> Plan {
    let ratio = span_secs / take_secs;
    let fits = ratio >= FIT_RANGE.0 - 1e-9 && ratio <= FIT_RANGE.1 + 1e-9;
    // A gap of no length can't be stretched to: the picture is held instead.
    if span_secs > 0.0 && (mode == "fit" || (mode == "auto" && fits)) {
        return Plan::Fit {
            speed: take_secs / span_secs,
        };
    }
    if take_secs < span_secs {
        Plan::Trim {
            secs: span_secs - take_secs,
        }
    } else {
        Plan::Hold {
            secs: take_secs - span_secs,
        }
    }
}

/// `t` on the frame grid of `fps`: down for a start, up for an end.
fn snap(t: f64, fps: f64, up: bool) -> f64 {
    let f = t * fps;
    let frames = if up {
        (f - 1e-6).ceil()
    } else {
        (f + 1e-6).floor()
    };
    (frames / fps).max(0.0)
}

/// The op that cuts a struck stretch out, in its clip's own time (`cutOp`).
pub fn cut_op(m: &Placed, fps: f64) -> ProjectOp {
    ProjectOp::RemoveRanges {
        index: m.index,
        ranges: vec![SilenceRange {
            start: snap(m.clip_from - CUT_PAD_SECS, fps, false),
            end: snap(m.clip_to + CUT_PAD_SECS, fps, true),
        }],
    }
}

/// What placing a take takes (`ReplacementSteps`).
#[derive(Clone, Debug)]
pub struct Steps {
    pub plan: Plan,
    /// Stretch the take to this file first, at this pace.
    pub stretch: Option<(f64, String)>,
    /// Then these, in order.
    pub ops: Vec<ProjectOp>,
}

/// What placing a take of `take_secs` (at `take`, relative to the working
/// folder) over the gap `m` takes. `fitted` is where a stretched copy goes
/// (`replacementSteps`).
pub fn replacement_steps(
    m: &Placed,
    take_secs: f64,
    mode: &str,
    take: &str,
    fitted: &str,
    fps: f64,
) -> Steps {
    let plan = plan_replacement(m.secs, take_secs, mode);
    let mute = |to: f64| ProjectOp::GainRange {
        index: m.index,
        from_secs: m.clip_from,
        to_secs: to,
        gain_db: -70.0,
    };
    let place = |path: &str| ProjectOp::AddAudio {
        path: path.into(),
        at_secs: m.cut_from,
        lufs: None,
    };
    // The clip's own seconds per second of the cut.
    let pace = if m.secs > 0.0 {
        (m.clip_to - m.clip_from) / m.secs
    } else {
        1.0
    };
    match plan {
        Plan::Fit { speed } => Steps {
            plan,
            stretch: Some((speed, fitted.into())),
            ops: vec![mute(m.clip_to), place(fitted)],
        },
        Plan::Trim { secs } => {
            let keep_to = snap(m.clip_to - secs * pace, fps, true);
            let tail = ProjectOp::RemoveRanges {
                index: m.index,
                ranges: vec![SilenceRange {
                    start: keep_to,
                    end: snap(m.clip_to, fps, true),
                }],
            };
            Steps {
                plan,
                stretch: None,
                ops: vec![tail, mute(keep_to), place(take)],
            }
        }
        Plan::Hold { secs } => {
            let hold = ProjectOp::Hold {
                index: m.index,
                end: HoldEnd::Last,
                at_secs: Some(snap(m.clip_to, fps, true)),
                // Up to whole frames, with snap's slack: 1.1 − 1.0 is a hair over 0.1.
                secs: (secs * fps - 1e-6).ceil() / fps,
            };
            Steps {
                plan,
                stretch: None,
                ops: vec![mute(m.clip_to), hold, place(take)],
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! The window's cases, from `edits.test.ts`, `applyEdits.test.ts` and
    //! `fitCut.test.ts`.
    use super::*;
    use crate::whisper::{Segment, Word};
    use serde_json::json;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn the_hash_is_the_window_s() {
        let text = "so um I I think we should start again now";
        let words: Vec<Word> = text
            .split(' ')
            .enumerate()
            .map(|(i, t)| Word {
                start: i as f64,
                end: i as f64 + 0.8,
                text: t.into(),
            })
            .collect();
        let mut t = Transcript {
            path: "ep/raw/obs.mp4".into(),
            model: "m".into(),
            language: Some("en".into()),
            duration_secs: 10.0,
            segments: vec![Segment {
                start: 0.0,
                end: 10.0,
                text: text.into(),
                words,
            }],
        };
        // From node: JSON.stringify of [text, start, end] per word, SHA-256.
        assert_eq!(
            transcript_hash(&t),
            "c686b2b8e388cd2799cf2066e8588c111bbbd69a1ccbdfe0b9db258906d55229"
        );
        t.segments[0].words[1].end = 1.9;
        assert_ne!(
            transcript_hash(&t),
            "c686b2b8e388cd2799cf2066e8588c111bbbd69a1ccbdfe0b9db258906d55229"
        );
        assert_eq!(js_number(0.0), "0");
        assert_eq!(js_number(12.4), "12.4");
        assert_eq!(js_number(1.5e-7), "1.5e-7");
    }

    #[test]
    fn a_list_is_read_kept_and_written_back() {
        let text = json!({
            "version": 1, "clip": "raw/obs.mp4", "transcript_hash": "h",
            "edits": [{"id": "c1", "kind": "cut", "from": 1, "to": 2, "words": "um"}],
            "done": [], "extra": true
        })
        .to_string();
        let mut list = SpeechEdits::parse(&text).unwrap();
        assert_eq!(list.clip(), "raw/obs.mp4");
        assert_eq!(list.edits.len(), 1);
        list.set_voice("Tim");
        list.mark_done(&["c1".into(), "c1".into()]);
        let again = SpeechEdits::parse(&list.to_text()).unwrap();
        assert_eq!(again.done(), ["c1"]);
        assert_eq!(again.voice(), Some("Tim"));
        assert!(list.to_text().contains("\n\t\"extra\": true"));
        assert!(SpeechEdits::parse("{\"version\":2}").is_none());
        assert!(SpeechEdits::parse("not json").is_none());
    }

    #[test]
    fn the_episode_comes_from_the_list_s_path() {
        assert_eq!(
            episode_of("ep/.haruspex/edits/obs.edits.json").as_deref(),
            Some("ep")
        );
        assert_eq!(
            episode_of(".haruspex/edits/a.edits.json").as_deref(),
            Some("")
        );
        assert_eq!(episode_of("ep/a.json"), None);
    }

    fn item(
        index: u32,
        path: &str,
        (src_in, src_out): (f64, f64),
        start: f64,
        speed: f64,
    ) -> SummaryItem {
        SummaryItem {
            index,
            path: path.into(),
            source_in_secs: src_in,
            source_out_secs: src_out,
            start_secs: start,
            duration_secs: 0.0,
            effects: 0,
            has_video: true,
            has_audio: true,
            crossfade_in_secs: None,
            gain_db: None,
            limited: false,
            fit: None,
            gain_ranges: vec![],
            speed,
        }
    }

    fn edits(done: &[&str]) -> SpeechEdits {
        SpeechEdits::parse(
            &json!({
                "version": 1, "clip": "raw/obs.mp4", "transcript_hash": "h",
                "edits": [
                    {"id": "c1", "kind": "cut", "from": 12.4, "to": 12.9, "words": "um"},
                    {"id": "r1", "kind": "replace", "from": 40.1, "to": 41.6, "old": "the old way", "new": "the new way", "mode": "auto"},
                    {"id": "x1", "kind": "cut", "from": 29.5, "to": 30.5, "words": "and so"}
                ],
                "done": done
            })
            .to_string(),
        )
        .unwrap()
    }

    fn items() -> Vec<SummaryItem> {
        // The clip trimmed to start at 10 s, then split at 30 s (a silence cut 30–31 s).
        vec![
            item(1, "intro/intro.mp4", (0.0, 5.0), 0.0, 1.0),
            item(2, "ep/raw/obs.mp4", (10.0, 30.0), 5.0, 1.0),
            item(3, "ep/raw/obs.mp4", (31.0, 60.0), 25.0, 2.0),
        ]
    }

    #[test]
    fn a_word_beside_a_cut_word_is_still_found() {
        let list = |from: f64, to: f64| {
            SpeechEdits::parse(
                &json!({
                    "version": 1, "clip": "raw/obs.mp4", "transcript_hash": "h",
                    "edits": [{"id": "r", "kind": "replace", "from": from, "to": to}],
                    "done": []
                })
                .to_string(),
            )
            .unwrap()
        };
        let index = |from: f64, to: f64, items: &[SummaryItem]| match map_edits(
            &list(from, to),
            "ep/raw/obs.mp4",
            items,
        )
        .remove(0)
        {
            Mapped::Placed(p) => Some((p.index, p.clip_from, p.clip_to)),
            Mapped::Problem { .. } => None,
        };
        for fps in [24.0, 30.0, 60.0] {
            // The word at 1.0–1.4 s is cut out.
            let ProjectOp::RemoveRanges { ranges, .. } = cut_op(&placed(1.0, 1.4, 0.4), fps) else {
                panic!("a cut removes a range")
            };
            let (a, b) = (ranges[0].start, ranges[0].end);
            let items = [
                item(1, "ep/raw/obs.mp4", (0.0, a), 0.0, 1.0),
                item(2, "ep/raw/obs.mp4", (b, 10.0), a, 1.0),
            ];
            assert_eq!(index(1.4, 1.9, &items), Some((2, b, 1.9)), "{fps}");
            assert_eq!(index(0.6, 1.0, &items), Some((1, 0.6, a)), "{fps}");
            // The cut word itself is gone, and so is a very short one.
            assert_eq!(index(1.0, 1.4, &items), None);
            assert_eq!(index(a, a + 0.05, &items), None);
        }
    }

    #[test]
    fn each_edit_is_found_on_the_piece_that_plays_it() {
        let mapped = map_edits(&edits(&[]), "ep/raw/obs.mp4", &items());
        let Mapped::Placed(c) = &mapped[0] else {
            panic!("c1 is placed")
        };
        assert_eq!((c.index, c.clip_from), (2, 12.4));
        assert!(close(c.cut_from, 7.4) && close(c.cut_to, 7.9));
        let Mapped::Placed(r) = &mapped[1] else {
            panic!("r1 is placed")
        };
        assert_eq!(r.index, 3);
        assert!(close(r.cut_from, 25.0 + 9.1 / 2.0) && close(r.secs, 0.75));
        let Mapped::Problem { problem, .. } = &mapped[2] else {
            panic!("x1 is not placed")
        };
        assert!(problem.contains("Part of it is cut out of clip 2"));
        let gone = &map_edits(&edits(&[]), "ep/raw/obs.mp4", &items()[..2])[1];
        assert!(
            matches!(gone, Mapped::Problem { problem, .. } if problem.contains("cut out of the project already"))
        );
        let none = &map_edits(&edits(&[]), "other.mp4", &items())[0];
        assert!(
            matches!(none, Mapped::Problem { problem, .. } if problem.contains("not on the project"))
        );
        assert_eq!(
            map_edits(&edits(&["c1", "x1"]), "ep/raw/obs.mp4", &items()).len(),
            1
        );
    }

    #[test]
    fn a_take_close_to_the_gap_fits_and_others_change_the_picture() {
        assert_eq!(
            plan_replacement(1.7, 2.0, "auto"),
            Plan::Fit { speed: 2.0 / 1.7 }
        );
        assert_eq!(plan_replacement(2.5, 2.0, "auto"), Plan::Fit { speed: 0.8 });
        assert!(
            matches!(plan_replacement(1.6, 2.0, "auto"), Plan::Hold { secs } if close(secs, 0.4))
        );
        assert!(
            matches!(plan_replacement(2.6, 2.0, "auto"), Plan::Trim { secs } if close(secs, 0.6))
        );
        assert_eq!(plan_replacement(4.0, 2.0, "fit"), Plan::Fit { speed: 0.5 });
        assert!(matches!(
            plan_replacement(2.0, 2.2, "cut"),
            Plan::Hold { .. }
        ));
    }

    fn placed(clip_from: f64, clip_to: f64, secs: f64) -> Placed {
        Placed {
            edit: Edit::Cut {
                id: "r1".into(),
                from: 0.0,
                to: 0.0,
                words: String::new(),
            },
            index: 2,
            clip_from,
            clip_to,
            cut_from: 10.0,
            cut_to: 10.0 + (clip_to - clip_from),
            secs,
        }
    }

    fn range(m: &Placed, fps: f64) -> SilenceRange {
        match cut_op(m, fps) {
            ProjectOp::RemoveRanges { index, ranges } => {
                assert_eq!((index, ranges.len()), (2, 1));
                ranges[0]
            }
            other => panic!("expected removeRanges, got {other:?}"),
        }
    }

    #[test]
    fn a_cut_is_widened_onto_frames() {
        let r = range(&placed(CUT_PAD_SECS / 2.0, 0.5, 0.5), 30.0);
        assert_eq!(r.start, 0.0);
        assert!(close(r.end, 16.0 / 30.0));
        assert!(close(
            range(&placed(1.13, 2.0, 0.87), 30.0).start,
            33.0 / 30.0
        ));
        assert!(close(range(&placed(0.1, 0.27, 0.17), 30.0).end, 9.0 / 30.0));
        let r = range(&placed(0.7, 0.7, 0.0), 30.0);
        assert!(close(r.start, 20.0 / 30.0) && close(r.end, 22.0 / 30.0));
        let r = range(&placed(2.0, 3.0, 1.0), 29.97);
        assert!(close(r.start, 59.0 / 29.97) && close(r.end, 91.0 / 29.97));
    }

    fn ops_json(steps: &Steps) -> Value {
        serde_json::to_value(&steps.ops).unwrap()
    }

    #[test]
    fn a_short_take_trims_the_gap_s_tail() {
        let s = replacement_steps(
            &placed(4.0, 6.0, 2.0),
            1.0,
            "cut",
            "ep/r1.wav",
            "ep/r1-fit.wav",
            30.0,
        );
        assert_eq!(s.plan, Plan::Trim { secs: 1.0 });
        assert!(s.stretch.is_none());
        assert_eq!(
            ops_json(&s),
            json!([
                {"op": "removeRanges", "index": 2, "ranges": [{"start": 5.0, "end": 6.0}]},
                {"op": "gainRange", "index": 2, "fromSecs": 4.0, "toSecs": 5.0, "gainDb": -70.0},
                {"op": "addAudio", "path": "ep/r1.wav", "atSecs": 10.0, "lufs": null}
            ])
        );
        // Two clip seconds play in one cut second: a 0.5 s trim is 1 s of clip.
        let sped = replacement_steps(
            &placed(4.0, 6.0, 1.0),
            0.5,
            "cut",
            "take.wav",
            "fit.wav",
            25.0,
        );
        assert_eq!(
            ops_json(&sped)[0],
            json!({"op": "removeRanges", "index": 2, "ranges": [{"start": 5.0, "end": 6.0}]})
        );
    }

    #[test]
    fn a_long_take_holds_the_picture_on_whole_frames() {
        let s = replacement_steps(
            &placed(4.0, 5.0, 1.0),
            1.5,
            "cut",
            "take.wav",
            "fit.wav",
            30.0,
        );
        assert_eq!(s.plan, Plan::Hold { secs: 0.5 });
        assert_eq!(
            ops_json(&s),
            json!([
                {"op": "gainRange", "index": 2, "fromSecs": 4.0, "toSecs": 5.0, "gainDb": -70.0},
                {"op": "hold", "index": 2, "end": "last", "atSecs": 5.0, "secs": 0.5},
                {"op": "addAudio", "path": "take.wav", "atSecs": 10.0, "lufs": null}
            ])
        );
        let s = replacement_steps(
            &placed(4.0, 5.0, 1.0),
            1.1,
            "cut",
            "take.wav",
            "fit.wav",
            30.0,
        );
        assert!(close(ops_json(&s)[1]["secs"].as_f64().unwrap(), 3.0 / 30.0));
        let none = replacement_steps(
            &placed(4.0, 4.0, 0.0),
            0.9,
            "fit",
            "take.wav",
            "fit.wav",
            30.0,
        );
        assert!(none.stretch.is_none());
        assert_eq!(none.plan, Plan::Hold { secs: 0.9 });
    }

    #[test]
    fn a_fitted_take_is_stretched_and_the_picture_left_alone() {
        let s = replacement_steps(
            &placed(4.0, 5.013, 1.013),
            2.0,
            "fit",
            "take.wav",
            "fit.wav",
            29.97,
        );
        assert_eq!(s.plan, Plan::Fit { speed: 2.0 / 1.013 });
        assert_eq!(s.stretch, Some((2.0 / 1.013, "fit.wav".to_string())));
        assert_eq!(
            ops_json(&s),
            json!([
                {"op": "gainRange", "index": 2, "fromSecs": 4.0, "toSecs": 5.013, "gainDb": -70.0},
                {"op": "addAudio", "path": "fit.wav", "atSecs": 10.0, "lufs": null}
            ])
        );
    }
}
