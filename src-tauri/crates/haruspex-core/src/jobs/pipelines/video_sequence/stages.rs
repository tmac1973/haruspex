//! The Video sequence run's stages, by step index. Ports
//! `src/lib/agent/jobs/types/video-sequence/stages.ts` and the stage list of
//! `definition.ts` (`SEQUENCE_STAGES`).
//!
//! All ten are there from the start, so the stages that fill them in never
//! move an index.

pub const INTERVIEW: usize = 0;
pub const SPEC: usize = 1;
pub const SPEECH: usize = 2;
pub const KEYFRAMES: usize = 3;
pub const GENERATE: usize = 4;
pub const CHECK: usize = 5;
pub const SOUND: usize = 6;
pub const ASSEMBLE: usize = 7;
pub const RENDER: usize = 8;
pub const REPORT: usize = 9;

/// One display stage: its title and what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    pub title: &'static str,
    pub description: &'static str,
}

/// The stages in step-index order (`SEQUENCE_STAGES`).
pub const SEQUENCE_STAGES: [Stage; 10] = [
    Stage {
        title: "Interview",
        description:
            "Asking, one question at a time, what the brief leaves open. Attended runs only.",
    },
    Stage {
        title: "Spec",
        description: "Writing sequence.json from the brief: the sections, how they join, and \
                      the sound. Attended runs stop here to show it.",
    },
    Stage {
        title: "Speech",
        description: "Speaking the lines of speaking sections.",
    },
    Stage {
        title: "Keyframes",
        description: "Making an opening still for each generated section.",
    },
    Stage {
        title: "Generate",
        description: "Making the clips, each continuing from the one before.",
    },
    Stage {
        title: "Check",
        description: "Looking at each seam with a vision model.",
    },
    Stage {
        title: "Sound",
        description: "Making the music and the narration.",
    },
    Stage {
        title: "Assemble",
        description: "Cutting everything into one Shotcut or Kdenlive project.",
    },
    Stage {
        title: "Render",
        description: "Rendering the video.",
    },
    Stage {
        title: "Report",
        description: "Writing REPORT-sequence.md: what was made and what was not.",
    },
];

/// The step rows a run starts with: each stage's title (`planSequenceSteps`).
pub fn plan_step_prompts() -> Vec<String> {
    SEQUENCE_STAGES
        .iter()
        .map(|s| s.title.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stages_sit_where_the_pipeline_numbers_them() {
        assert_eq!(SEQUENCE_STAGES[SPEC].title, "Spec");
        assert_eq!(SEQUENCE_STAGES[REPORT].title, "Report");
        assert_eq!(SEQUENCE_STAGES[INTERVIEW].title, "Interview");
        assert_eq!(SEQUENCE_STAGES[ASSEMBLE].title, "Assemble");
        assert_eq!(plan_step_prompts().len(), 10);
    }
}
