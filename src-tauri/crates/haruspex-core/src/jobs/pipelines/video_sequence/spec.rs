//! The Video sequence spec: one long video as plain data, written by the
//! model through a forced tool call and kept at `<episode>/sequence.json`.
//! Every stage of the job reads it; nothing in it depends on the run.
//!
//! Ports `src/lib/sequence/spec/types.ts`, `paths.ts` and `format.ts`. Keys
//! are snake_case, as the model writes them and the file keeps them.

use serde::{Deserialize, Serialize};

pub const SPEC_VERSION: u32 = 1;

/// The default for `reanchor_every`: an end picture every this many clips.
pub const DEFAULT_REANCHOR: u32 = 6;

/// Where a sequence run keeps its files, relative to the episode folder.
pub const SPEC_FILE: &str = "sequence.json";
pub const PROGRESS_FILE: &str = ".haruspex/sequence-progress.json";
pub const GENERATED_DIR: &str = "generated";
pub const KEYFRAMES_DIR: &str = "keyframes";
pub const REPORT_FILE: &str = "REPORT-sequence.md";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SequenceSpec {
    pub version: u32,
    pub title: String,
    /// One line every prompt and keyframe gets: subject, look, light.
    pub style: String,
    /// A Settings → Video editing format, when the spec wants one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub sections: Vec<Section>,
    /// One per gap between sections: `sections.len() - 1`.
    pub joins: Vec<Join>,
    pub sound: Sound,
    /// Every this-many clips of a section end on a re-anchor picture of the
    /// section, so a long run doesn't drift; 0 turns it off.
    pub reanchor_every: u32,
}

/// A stretch made by the video model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GeneratedSection {
    pub id: String,
    pub prompt: String,
    pub seconds: f64,
    /// A picture in the episode folder to start from, given by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_image: Option<String>,
    /// What the keyframe still shows, when it should differ from the prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframe_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
}

/// How a clip's picture fills the frame when its shape differs (the app's
/// `video::timeline::Fit`, as JSON).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "mode")]
pub enum Fit {
    Letterbox,
    Fill,
    Crop { x: f64, y: f64, w: f64, h: f64 },
}

/// A clip from the episode folder, used as it is.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExistingSection {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<Fit>,
}

/// One line a speaking section's person says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpokenLine {
    /// A short slug, unique in the spec: its WAV is named after it.
    pub id: String,
    pub text: String,
    /// A saved voice (Settings → Audio); the default voice when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
}

/// Between a speaking section's clips.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WindowJoin {
    Cut,
    Crossfade,
}

/// A person speaking to the camera (Wan2.2 S2V): one portrait and the lines
/// they say, spoken first and made into a clip per stretch of speech.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeakingSection {
    pub id: String,
    /// A picture of the person in the episode folder; a keyframe is drawn
    /// when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<String>,
    /// What the drawn portrait shows, when it should differ from the prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait_prompt: Option<String>,
    /// The setting and how they move.
    pub prompt: String,
    pub lines: Vec<SpokenLine>,
    /// A cut (default) or a 0.3 s crossfade.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_join: Option<WindowJoin>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Section {
    Generated(GeneratedSection),
    Existing(ExistingSection),
    Speaking(SpeakingSection),
}

impl Section {
    pub fn id(&self) -> &str {
        match self {
            Section::Generated(s) => &s.id,
            Section::Existing(s) => &s.id,
            Section::Speaking(s) => &s.id,
        }
    }

    /// `generated`, `existing` or `speaking`, as the file writes it.
    pub fn kind(&self) -> &'static str {
        match self {
            Section::Generated(_) => "generated",
            Section::Existing(_) => "existing",
            Section::Speaking(_) => "speaking",
        }
    }
}

/// A hard cut, a crossfade, or a generated clip from A's end to B's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JoinKind {
    Cut,
    Crossfade,
    Transition,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Join {
    pub kind: JoinKind,
    /// A crossfade's length; a transition's, when shorter than the model's
    /// longest clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secs: Option<f64>,
    /// What happens in a transition clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    /// Keep the sound the video model made with each clip.
    pub clip_sound: bool,
    pub music: Vec<MusicBed>,
    pub narration: Vec<Narration>,
}

/// One song under a run of sections.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MusicBed {
    /// A short slug, unique in the spec: its file is named after it.
    pub id: String,
    pub sections: Vec<String>,
    /// What the music sounds like, as the music model takes it.
    pub caption: String,
    /// How loud it sits; default -30 under speech, -14 alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lufs: Option<f64>,
}

/// A line spoken over a section.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Narration {
    pub section: String,
    /// Seconds into the section.
    pub at_secs: f64,
    pub text: String,
    /// A saved voice; the default voice when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
}

/// A project format (`format.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFormat {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// The formats a project is made in, as the app's `mlt/profile.rs` has them.
const PRESETS: [(&str, u32, u32, u32); 5] = [
    ("720p24", 1280, 720, 24),
    ("1080p30", 1920, 1080, 30),
    ("1080p60", 1920, 1080, 60),
    ("1440p60", 2560, 1440, 60),
    ("2160p30", 3840, 2160, 30),
];

/// The ids a spec's `preset` can name, in order (`VIDEO_PRESETS`).
pub fn preset_ids() -> impl Iterator<Item = &'static str> {
    PRESETS.iter().map(|p| p.0)
}

/// The project format (`projectFormat`): the preset nearest the video
/// model's own size at its frame rate (720p24 for LTX-2.3's 1280×704), else
/// the spec's, else the one in Settings → Video editing when it has the
/// model's frame rate, else the first that does, else Settings'. A 24 fps
/// video in a 60 fps project only repeats frames.
pub fn project_format(
    (width, height, fps): (u32, u32, u32),
    spec_preset: Option<&str>,
    settings_preset: &str,
) -> ProjectFormat {
    let near = PRESETS
        .iter()
        .find(|p| p.3 == fps && p.1.abs_diff(width) <= 64 && p.2.abs_diff(height) <= 32);
    let same_rate = |id: &str| PRESETS.iter().find(|p| p.0 == id).map(|p| p.3) == Some(fps);
    let by_rate = if same_rate(settings_preset) {
        Some(settings_preset)
    } else {
        PRESETS.iter().find(|p| p.3 == fps).map(|p| p.0)
    };
    let id = near
        .map(|p| p.0)
        .or(spec_preset)
        .or(by_rate)
        .unwrap_or(settings_preset);
    let p = PRESETS.iter().find(|p| p.0 == id).unwrap_or(&PRESETS[2]);
    ProjectFormat {
        preset: p.0.to_string(),
        width: p.1,
        height: p.2,
        fps: p.3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_spec_reads_and_writes_as_the_file_has_it() {
        let file = json!({
            "version": 1, "title": "Fox", "style": "watercolour",
            "sections": [
                { "kind": "generated", "id": "snow", "prompt": "a fox in snow", "seconds": 8 },
                { "kind": "existing", "id": "intro", "path": "clips/a.mp4", "fit": { "mode": "crop", "x": 0, "y": 0, "w": 0.5, "h": 1 } },
                { "kind": "speaking", "id": "talk", "prompt": "a studio", "lines": [{ "id": "l1", "text": "Hello." }], "window_join": "crossfade" }
            ],
            "joins": [{ "kind": "cut" }, { "kind": "crossfade", "secs": 0.5 }],
            "sound": { "clip_sound": true, "music": [], "narration": [] },
            "reanchor_every": 6
        });
        let spec: SequenceSpec = serde_json::from_value(file.clone()).unwrap();
        assert_eq!(spec.sections[1].kind(), "existing");
        assert_eq!(spec.sections[2].id(), "talk");
        assert_eq!(
            serde_json::to_value(&spec).unwrap()["sections"][2]["window_join"],
            "crossfade"
        );
        let again: SequenceSpec =
            serde_json::from_value(serde_json::to_value(&spec).unwrap()).unwrap();
        assert_eq!(again, spec);
    }

    #[test]
    fn the_project_format_follows_the_model_then_the_spec_then_settings() {
        // LTX-2.3's 1280×704 at 24 fps is 720p24, whatever else says.
        assert_eq!(
            project_format((1280, 704, 24), Some("1080p60"), "1080p30").preset,
            "720p24"
        );
        // No near size: the spec's.
        assert_eq!(
            project_format((832, 480, 16), Some("1080p30"), "1080p30").preset,
            "1080p30"
        );
        // Settings' when it has the model's rate, else the first that does.
        assert_eq!(
            project_format((832, 480, 30), None, "2160p30").preset,
            "2160p30"
        );
        assert_eq!(
            project_format((832, 480, 24), None, "1080p60").preset,
            "720p24"
        );
        // Nothing fits: Settings', else 1080p60.
        assert_eq!(
            project_format((832, 480, 16), None, "1440p60").preset,
            "1440p60"
        );
        assert_eq!(
            project_format((832, 480, 16), None, "odd").preset,
            "1080p60"
        );
    }
}
