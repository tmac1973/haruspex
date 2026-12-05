//! Specs and instance limits the sequence-spec tests share
//! (`src/lib/testing/sequenceSpecs.ts`).

use super::spec::{
    GeneratedSection, Join, JoinKind, MusicBed, Section, SequenceSpec, Sound, SpeakingSection,
    SpokenLine,
};
use crate::job_video::{VideoCaps, VideoContinue, VideoLimits};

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

/// That LTX-2.3 as a clip plan takes it: its limits and its frame counts, 8n + 1.
pub fn ltx_model() -> VideoCaps {
    VideoCaps {
        limits: ltx(),
        frame_step: 8,
        ..Default::default()
    }
}

/// The same model where it continues a clip from its last second.
pub fn ltx_continue_model() -> VideoCaps {
    VideoCaps {
        continues: Some(VideoContinue {
            overlap_frames: 25,
            overlap_step: 8,
        }),
        ..ltx_model()
    }
}

/// A fox in snow for a minute, then a summer forest, joined by a transition.
pub fn fox_spec() -> SequenceSpec {
    SequenceSpec {
        version: 1,
        title: "Fox seasons".into(),
        style: "a red fox, natural light, documentary look".into(),
        preset: None,
        sections: vec![
            Section::Generated(GeneratedSection {
                id: "snow".into(),
                prompt: "a fox walking through deep snow".into(),
                seconds: 60.0,
                ..Default::default()
            }),
            Section::Generated(GeneratedSection {
                id: "forest".into(),
                prompt: "a fox in a sunny summer forest".into(),
                seconds: 60.0,
                ..Default::default()
            }),
        ],
        joins: vec![Join {
            kind: JoinKind::Transition,
            secs: None,
            prompt: Some("the snow melts into green forest".into()),
        }],
        sound: Sound {
            clip_sound: true,
            music: vec![MusicBed {
                id: "piano".into(),
                sections: vec!["snow".into(), "forest".into()],
                caption: "gentle solo piano".into(),
                lufs: None,
            }],
            narration: vec![],
        },
        reanchor_every: 6,
    }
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

/// The fox spec with a presenter between the snow and the forest.
pub fn presenter_spec() -> SequenceSpec {
    let mut spec = fox_spec();
    let line = |id: &str, text: &str, voice: Option<&str>| SpokenLine {
        id: id.into(),
        text: text.into(),
        voice: voice.map(Into::into),
    };
    spec.sections.insert(
        1,
        Section::Speaking(SpeakingSection {
            id: "host".into(),
            prompt: "a presenter in a winter coat, talking to the camera".into(),
            lines: vec![
                line("l1", "Foxes hunt by sound.", None),
                line(
                    "l2",
                    "They hear a mouse under a metre of snow.",
                    Some("Tim"),
                ),
                line("l3", "Then they jump.", None),
            ],
            ..Default::default()
        }),
    );
    spec.joins.insert(
        1,
        Join {
            kind: JoinKind::Cut,
            secs: None,
            prompt: None,
        },
    );
    spec
}

/// What the LTX instance can do, as `capabilityWords` writes it.
pub const LTX_CAPS: [&str; 3] = ["text", "start_image", "end_image"];

/// What the S2V instance can do.
pub const S2V_CAPS: [&str; 2] = ["start_image", "audio"];
