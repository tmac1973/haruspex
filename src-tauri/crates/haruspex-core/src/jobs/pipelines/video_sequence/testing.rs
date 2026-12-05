//! Specs and instance limits the sequence-spec tests share
//! (`src/lib/testing/sequenceSpecs.ts`).

use serde_json::json;

use super::spec::SequenceSpec;
use crate::job_video::VideoLimits;

/// LTX-2.3 as llama-toolchest lists it: 121 frames at 24 fps.
pub fn ltx() -> VideoLimits {
    VideoLimits {
        default_fps: 24,
        default_frames: 121,
        default_size: "1280x704".into(),
        max_frames: Some(121),
        max_size: Some("1280x704".into()),
        max_pixel_frames: None,
        fixed_fps: None,
        continues: None,
    }
}

pub const LTX_CAPS: [&str; 3] = ["text", "start_image", "end_image"];

/// A fox in snow for a minute, then a summer forest, joined by a transition.
pub fn fox_spec() -> SequenceSpec {
    serde_json::from_value(json!({
        "version": 1,
        "title": "Fox seasons",
        "style": "a red fox, natural light, documentary look",
        "sections": [
            { "kind": "generated", "id": "snow", "prompt": "a fox walking through deep snow", "seconds": 60 },
            { "kind": "generated", "id": "forest", "prompt": "a fox in a sunny summer forest", "seconds": 60 }
        ],
        "joins": [{ "kind": "transition", "prompt": "the snow melts into green forest" }],
        "sound": {
            "clip_sound": true,
            "music": [{ "id": "piano", "sections": ["snow", "forest"], "caption": "gentle solo piano" }],
            "narration": []
        },
        "reanchor_every": 6
    }))
    .unwrap()
}

/// A speaking instance whose longest clip is 10 s: 160 frames at 16 fps.
pub fn s2v_10s() -> VideoLimits {
    VideoLimits {
        default_fps: 16,
        default_frames: 33,
        default_size: "832x480".into(),
        max_frames: Some(160),
        max_size: Some("1280x720".into()),
        max_pixel_frames: None,
        fixed_fps: Some(16),
        continues: None,
    }
}

pub const S2V_CAPS: [&str; 2] = ["start_image", "audio"];

/// The fox spec with a presenter between the snow and the forest.
pub fn presenter_spec() -> SequenceSpec {
    let mut spec = fox_spec();
    let host = serde_json::from_value(json!({
        "kind": "speaking",
        "id": "host",
        "prompt": "a presenter in a winter coat, talking to the camera",
        "lines": [
            { "id": "l1", "text": "Foxes hunt by sound." },
            { "id": "l2", "text": "They hear a mouse under a metre of snow.", "voice": "Tim" },
            { "id": "l3", "text": "Then they jump." }
        ]
    }))
    .unwrap();
    spec.sections.insert(1, host);
    spec.joins
        .insert(1, serde_json::from_value(json!({ "kind": "cut" })).unwrap());
    spec
}
