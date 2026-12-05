//! The Video sequence job's `type_config`: plain JSON in the job row, so a
//! chat's `propose_job` can draft one and nothing in it depends on a run.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/config.ts`.

use serde::Serialize;
use serde_json::Value;

use super::spec::{DEFAULT_REANCHOR, SPEC_FILE};
use crate::jobs::specs::assets::js_trim;

/// Whether the run stops to ask: anything but `unattended` reads as attended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SequenceRunMode {
    #[default]
    Attended,
    Unattended,
}

/// The project's editor; `None` in the config is Settings → Video editing →
/// Editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SequenceEditor {
    Shotcut,
    Kdenlive,
}

/// How a generated section's first clip starts (`SectionStart`): `Still`
/// opens it on a keyframe from the image backend, `Prompt` makes it from its
/// prompt alone. Later clips of a section start from the last frame of the
/// one before either way, and a section's own start_image always wins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SectionStart {
    #[default]
    Still,
    Prompt,
}

/// The job's config (`VideoSequenceConfig`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoSequenceConfig {
    /// The episode folder, relative to the job's working folder; empty is
    /// the folder itself.
    pub episode_dir: String,
    /// What the video is, in a line or a paragraph.
    pub brief: String,
    pub run_mode: SequenceRunMode,
    /// A video model's id in Settings → Video generation; empty is
    /// Automatic, the first that can make the job's clips.
    pub video_model_id: String,
    /// A video model that makes someone speak (Wan2.2 S2V), for speaking
    /// sections: its id, empty for Automatic, or `none`
    /// ([`super::pick::NO_SPEAKER`]).
    pub speaking_model_id: String,
    pub section_start: SectionStart,
    /// Check each seam with a vision model, when the job's model can see.
    pub vision_checks: bool,
    /// What the spec turn writes into `reanchor_every`; the spec's own value
    /// wins.
    pub reanchor_every: u32,
    pub editor: Option<SequenceEditor>,
}

pub const MAX_REANCHOR: u32 = 30;

/// A new job's config (`configDefaults`).
pub fn config_defaults() -> VideoSequenceConfig {
    VideoSequenceConfig {
        episode_dir: String::new(),
        brief: String::new(),
        run_mode: SequenceRunMode::Attended,
        video_model_id: String::new(),
        speaking_model_id: String::new(),
        section_start: SectionStart::Still,
        vision_checks: true,
        reanchor_every: DEFAULT_REANCHOR,
        editor: None,
    }
}

/// A string trimmed, or empty for anything else (`text`).
fn text(v: Option<&Value>) -> String {
    v.and_then(Value::as_str)
        .map(|s| js_trim(s).to_string())
        .unwrap_or_default()
}

/// A model id, or one from a config saved before the video model list
/// (`modelId`): an instance id then, which is the llama-toolchest entry
/// running it, or kept as it is so the job shows it as missing.
fn model_id(
    saved: Option<&Value>,
    old_instance: Option<&Value>,
    entry_for_instance: &dyn Fn(&str) -> Option<String>,
) -> String {
    if let Some(s) = saved.and_then(Value::as_str) {
        return js_trim(s).to_string();
    }
    let instance = text(old_instance);
    if instance.is_empty() {
        return instance;
    }
    entry_for_instance(&instance).unwrap_or(instance)
}

/// `section_start`, or from `image_keyframes` in a config saved before it
/// (`sectionStart`).
fn section_start(raw: &Value) -> SectionStart {
    match raw.get("section_start").and_then(Value::as_str) {
        Some("still") => SectionStart::Still,
        Some("prompt") => SectionStart::Prompt,
        _ if raw.get("image_keyframes").and_then(Value::as_bool) == Some(false) => {
            SectionStart::Prompt
        }
        _ => SectionStart::Still,
    }
}

/// JavaScript's `Math.round`: halves go up.
fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

/// The config from a job's stored JSON, with defaults for what is missing
/// (`parseConfig`). Anything that is not an object reads as an empty one,
/// and anything but `unattended` reads as attended: a malformed config must
/// never make a run stop asking.
///
/// `entry_for_instance` finds the llama-toolchest entry in Settings → Video
/// generation that runs a model by its server name (`ltx-2.3`), for a config
/// saved before the video model list.
pub fn parse_config_value(
    raw: &Value,
    entry_for_instance: &dyn Fn(&str) -> Option<String>,
) -> VideoSequenceConfig {
    let d = config_defaults();
    let get = |key: &str| raw.as_object().and_then(|o| o.get(key));
    let reanchor = get("reanchor_every")
        .and_then(Value::as_f64)
        .map(js_round)
        .filter(|n| n.is_finite() && *n >= 0.0 && *n <= f64::from(MAX_REANCHOR));
    VideoSequenceConfig {
        episode_dir: normalize_episode_dir(&text(get("episode_dir"))),
        brief: text(get("brief")),
        run_mode: match get("run_mode").and_then(Value::as_str) {
            Some("unattended") => SequenceRunMode::Unattended,
            _ => SequenceRunMode::Attended,
        },
        video_model_id: model_id(
            get("video_model_id"),
            get("video_instance_id"),
            entry_for_instance,
        ),
        speaking_model_id: model_id(
            get("speaking_model_id"),
            get("speaking_instance_id"),
            entry_for_instance,
        ),
        section_start: section_start(raw),
        vision_checks: get("vision_checks")
            .and_then(Value::as_bool)
            .unwrap_or(d.vision_checks),
        reanchor_every: reanchor.map_or(d.reanchor_every, |n| n as u32),
        editor: match get("editor").and_then(Value::as_str) {
            Some("shotcut") => Some(SequenceEditor::Shotcut),
            Some("kdenlive") => Some(SequenceEditor::Kdenlive),
            _ => None,
        },
    }
}

/// [`parse_config_value`] from the job row's text: a config that is not
/// JSON gives the defaults.
pub fn parse_config(
    type_config: Option<&str>,
    entry_for_instance: &dyn Fn(&str) -> Option<String>,
) -> VideoSequenceConfig {
    let raw = type_config
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    parse_config_value(&raw, entry_for_instance)
}

/// The config as it is stored, keys in the TS order.
#[derive(Serialize)]
struct Stored<'a> {
    episode_dir: String,
    brief: &'a str,
    run_mode: SequenceRunMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    video_model_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speaking_model_id: Option<&'a str>,
    section_start: SectionStart,
    vision_checks: bool,
    reanchor_every: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    editor: Option<SequenceEditor>,
}

/// The config as the job row keeps it (`configToJson`).
pub fn config_to_json(c: &VideoSequenceConfig) -> String {
    let non_empty = |s: &str| -> Option<String> {
        let t = js_trim(s);
        (!t.is_empty()).then(|| t.to_string())
    };
    let video = non_empty(&c.video_model_id);
    let speaking = non_empty(&c.speaking_model_id);
    let stored = Stored {
        episode_dir: normalize_episode_dir(&c.episode_dir),
        brief: js_trim(&c.brief),
        run_mode: c.run_mode,
        video_model_id: video.as_deref(),
        speaking_model_id: speaking.as_deref(),
        section_start: c.section_start,
        vision_checks: c.vision_checks,
        reanchor_every: c.reanchor_every,
        editor: c.editor,
    };
    serde_json::to_string(&stored).unwrap_or_else(|_| "{}".to_string())
}

/// `ep1/`, `./ep1` and `ep1` are one folder, with forward slashes
/// (`normalizeEpisodeDir`).
pub fn normalize_episode_dir(dir: &str) -> String {
    let dir = js_trim(dir).replace('\\', "/");
    let dir = match dir.strip_prefix('.') {
        Some(rest) if rest.starts_with('/') => rest.trim_start_matches('/'),
        _ => dir.as_str(),
    };
    dir.trim_end_matches('/').to_string()
}

/// A path inside the episode folder, relative to the working folder
/// (`inEpisode`).
pub fn in_episode(episode_dir: &str, rel: &str) -> String {
    if episode_dir.is_empty() {
        rel.to_string()
    } else {
        format!("{episode_dir}/{rel}")
    }
}

/// Where the run's spec is, relative to the working folder (`specPathFor`).
pub fn spec_path_for(episode_dir: &str) -> String {
    in_episode(episode_dir, SPEC_FILE)
}

/// Why the config can't be saved, or `None` (`configProblem`).
pub fn config_problem(c: &VideoSequenceConfig, working_dir: &str) -> Option<String> {
    if js_trim(working_dir).is_empty() {
        return Some(
            "A Video sequence job needs a working folder: the series or episode folder the \
             video goes in."
                .to_string(),
        );
    }
    let dir = normalize_episode_dir(&c.episode_dir);
    let b = dir.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    if dir.starts_with('/') || drive || dir.split('/').any(|p| p == "..") {
        return Some("The episode folder must be inside the working folder.".to_string());
    }
    if js_trim(&c.brief).is_empty() {
        return Some("Describe the video in the brief.".to_string());
    }
    if c.reanchor_every > MAX_REANCHOR {
        return Some(format!(
            "Re-anchor every must be a whole number from 0 (off) to {MAX_REANCHOR}."
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Settings → Video generation with one llama-toolchest entry running
    /// `ltx-2.3`.
    fn ltx_entry(instance: &str) -> Option<String> {
        (instance == "ltx-2.3").then(|| "entry-ltx".to_string())
    }

    fn parse(json: &str) -> VideoSequenceConfig {
        parse_config(Some(json), &ltx_entry)
    }

    #[test]
    fn round_trips_through_its_json() {
        let c = VideoSequenceConfig {
            episode_dir: "ep14/".into(),
            brief: "a fox in snow".into(),
            run_mode: SequenceRunMode::Unattended,
            video_model_id: "entry-ltx".into(),
            speaking_model_id: "none".into(),
            section_start: SectionStart::Prompt,
            reanchor_every: 4,
            editor: Some(SequenceEditor::Kdenlive),
            ..config_defaults()
        };
        assert_eq!(
            parse(&config_to_json(&c)),
            VideoSequenceConfig {
                episode_dir: "ep14".into(),
                ..c
            }
        );
    }

    #[test]
    fn writes_its_keys_in_order_and_leaves_out_the_empty_ones() {
        assert_eq!(
            config_to_json(&config_defaults()),
            r#"{"episode_dir":"","brief":"","run_mode":"attended","section_start":"still","vision_checks":true,"reanchor_every":6}"#
        );
    }

    #[test]
    fn reads_a_config_saved_before_the_video_model_list() {
        let old = json!({ "video_instance_id": "ltx-2.3", "speaking_instance_id": "s2v" });
        let c = parse(&old.to_string());
        assert_eq!(c.video_model_id, "entry-ltx");
        assert_eq!(c.speaking_model_id, "s2v");
        let c = parse("{}");
        assert_eq!(c.video_model_id, "");
        assert_eq!(c.speaking_model_id, "");
        let stored = config_to_json(&parse(r#"{"video_instance_id":"ltx-2.3"}"#));
        let json: Value = serde_json::from_str(&stored).unwrap();
        assert!(json.get("video_instance_id").is_none());
        assert_eq!(json["video_model_id"], "entry-ltx");
    }

    #[test]
    fn reads_the_keyframe_switch_a_config_saved_before_section_start() {
        let start = |json: &str| parse(json).section_start;
        assert_eq!(start(r#"{"image_keyframes":false}"#), SectionStart::Prompt);
        assert_eq!(start(r#"{"image_keyframes":true}"#), SectionStart::Still);
        assert_eq!(start("{}"), SectionStart::Still);
        assert_eq!(start(r#"{"section_start":"text"}"#), SectionStart::Still);
        let stored = config_to_json(&parse(r#"{"image_keyframes":false}"#));
        let json: Value = serde_json::from_str(&stored).unwrap();
        assert!(json.get("image_keyframes").is_none());
        assert_eq!(json["section_start"], "prompt");
    }

    #[test]
    fn reads_a_broken_or_odd_config_safely() {
        assert_eq!(parse("{nope"), config_defaults());
        assert_eq!(parse_config(None, &ltx_entry), config_defaults());
        assert_eq!(parse("[1]"), config_defaults());
        let c = parse(r#"{"run_mode":"UNATTENDED","reanchor_every":99}"#);
        assert_eq!(c.run_mode, SequenceRunMode::Attended);
        assert_eq!(c.reanchor_every, 6);
        assert_eq!(parse(r#"{"reanchor_every":3.5}"#).reanchor_every, 4);
        assert_eq!(parse(r#"{"reanchor_every":-1}"#).reanchor_every, 6);
    }

    #[test]
    fn keeps_the_episode_folder_inside_the_working_folder() {
        let c = VideoSequenceConfig {
            brief: "x".into(),
            ..config_defaults()
        };
        let with = |dir: &str| VideoSequenceConfig {
            episode_dir: dir.into(),
            ..c.clone()
        };
        let problem = |c: &VideoSequenceConfig| config_problem(c, "/v").unwrap_or_default();
        assert!(config_problem(&c, "")
            .unwrap()
            .contains("needs a working folder"));
        assert!(problem(&with("../other")).contains("inside the working"));
        assert!(problem(&with("/abs")).contains("inside the working"));
        assert!(problem(&with("C:/x")).contains("inside the working"));
        let blank = VideoSequenceConfig {
            brief: " ".into(),
            ..c.clone()
        };
        assert_eq!(problem(&blank), "Describe the video in the brief.");
        let far = VideoSequenceConfig {
            reanchor_every: 31,
            ..c.clone()
        };
        assert!(problem(&far).contains("whole number"));
        assert_eq!(config_problem(&with("./ep1"), "/v"), None);
    }

    #[test]
    fn puts_the_spec_in_the_episode_folder() {
        assert_eq!(spec_path_for(""), "sequence.json");
        assert_eq!(spec_path_for("ep14"), "ep14/sequence.json");
        assert_eq!(
            in_episode("ep14", "keyframes/a.png"),
            "ep14/keyframes/a.png"
        );
        assert_eq!(normalize_episode_dir(" .//ep1\\a// "), "ep1/a");
    }
}
